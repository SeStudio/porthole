//! What each part of the program holds and is doing, for a snapshot. Each owner publishes its
//! own on its own schedule: sizes of the collections that grow with players and traffic, so a
//! leak shows which one holds it, and a few lines of state under a section name. A snapshot
//! reads them all without reaching into any owner, and a section's age shows an owner that
//! stopped ticking.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

static GAUGES: Mutex<BTreeMap<&'static str, usize>> = Mutex::new(BTreeMap::new());

static NOTES: Mutex<BTreeMap<String, (String, Instant)>> = Mutex::new(BTreeMap::new());

pub const EVERY: Duration = Duration::from_secs(5);

/// A section is cut here: one owner's mistake cannot fill a report.
pub const NOTE_MAX: usize = 8 * 1024;

/// Replaces the section's text. Ids and names in it are the caller's to leave out.
pub fn describe(section: &str, text: String) {
    let mut text = text;
    if text.len() > NOTE_MAX {
        let mut cut = NOTE_MAX;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n(cut)");
    }
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).insert(section.to_owned(), (text, Instant::now()));
}

/// Every section with its text and how long ago it was written.
pub fn sections() -> Vec<(String, String, Duration)> {
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, (text, at))| (k.clone(), text.clone(), at.elapsed())).collect()
}

pub fn publish(values: &[(&'static str, usize)]) {
    let mut gauges = GAUGES.lock().unwrap_or_else(|e| e.into_inner());
    for (name, value) in values {
        gauges.insert(name, *value);
    }
}

/// Drops an owner's gauges and sections once it is gone, so a report never shows an ended
/// session's.
pub fn clear(prefix: &str) {
    GAUGES.lock().unwrap_or_else(|e| e.into_inner()).retain(|name, _| !name.starts_with(prefix));
    NOTES.lock().unwrap_or_else(|e| e.into_inner()).retain(|name, _| !name.starts_with(prefix));
}

pub fn read() -> Vec<(&'static str, usize)> {
    GAUGES.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|(k, v)| (*k, *v)).collect()
}

/// True at most once per five seconds, for an owner publishing from a faster tick of its own.
pub fn due(last: &mut Instant) -> bool {
    if last.elapsed() < EVERY {
        return false;
    }
    *last = Instant::now();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_read_and_clear_by_owner() {
        publish(&[("test.a.x", 3), ("test.a.y", 4), ("test.b.x", 5)]);
        let got = read();
        assert!(got.contains(&("test.a.x", 3)) && got.contains(&("test.b.x", 5)));
        clear("test.a.");
        let got = read();
        assert!(!got.iter().any(|(k, _)| k.starts_with("test.a.")));
        assert!(got.contains(&("test.b.x", 5)));
    }

    #[test]
    fn a_section_is_replaced_cut_and_cleared_with_its_owner() {
        describe("note.a.links", "one".into());
        describe("note.a.links", "é".repeat(NOTE_MAX));
        describe("note.b", "kept".into());
        let got = sections();
        let links = &got.iter().find(|(k, _, _)| k == "note.a.links").unwrap().1;
        assert!(links.len() <= NOTE_MAX + 8 && links.ends_with("(cut)"));
        clear("note.a.");
        let got = sections();
        assert!(!got.iter().any(|(k, _, _)| k.starts_with("note.a.")));
        assert!(got.iter().any(|(k, text, _)| k == "note.b" && text == "kept"));
    }
}
