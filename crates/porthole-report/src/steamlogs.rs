//! The Steam client's own logs, for a report about the client itself: when it withholds an
//! interface, Valve wants to see what kept it from updating. Identifiers are blanked here,
//! before anything leaves the machine.

use std::path::{Path, PathBuf};

/// Only the end of each log: the failure is recent, and a whole log runs to megabytes.
const TAIL: u64 = 192 * 1024;
const LOGS: [&str; 5] =
    ["bootstrap_log.txt", "connection_log.txt", "content_log.txt", "console_log.txt", "stderr.txt"];
/// steam.cfg can carry BootStrapperInhibitAll, the usual way a client is kept from updating.
const SMALL: [&str; 2] = ["steam.cfg", "package/beta"];
const SMALL_KEEP: u64 = 16 * 1024;

/// One text file: a header per source file, the tail of each, scrubbed. None when no Steam install
/// with logs was found.
pub fn collect() -> Option<Vec<u8>> {
    let dir = steam_dir()?;
    let scrubber = Scrubber::new();
    let mut out = format!(
        "Steam client logs: the last {} KB of each, identifiers blanked by Porthole before sending\n",
        TAIL / 1024
    );
    let mut any = false;
    for rel in SMALL {
        any |= append(&mut out, &dir, rel, SMALL_KEEP, &scrubber);
    }
    for name in LOGS {
        any |= append(&mut out, &dir, &format!("logs/{name}"), TAIL, &scrubber);
    }
    any.then(|| out.into_bytes())
}

fn append(out: &mut String, dir: &Path, rel: &str, keep: u64, scrubber: &Scrubber) -> bool {
    let Ok((raw, total)) = crate::read_tail(&dir.join(rel), keep) else {
        out.push_str(&format!("\n==== {rel}: not present ====\n"));
        return false;
    };
    let text = String::from_utf8_lossy(&raw);
    // From a line boundary, so the first line shown is not a torn one.
    let body: &str = if total > keep { text.find('\n').map_or("", |i| &text[i + 1..]) } else { &text };
    out.push_str(&format!("\n==== {rel} ({} of {total} bytes) ====\n", body.len()));
    out.push_str(&scrubber.scrub(body));
    if !body.ends_with('\n') {
        out.push('\n');
    }
    true
}

fn steam_dir() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = candidates()
        .into_iter()
        .filter(|d| d.join("logs").is_dir())
        .filter_map(|d| d.canonicalize().ok())
        .collect();
    // Several installs (native and Flatpak, say): the one writing its log now is the one Porthole talked to.
    dirs.sort_by_key(|d| std::cmp::Reverse(modified(&d.join("logs").join("bootstrap_log.txt"))));
    dirs.dedup();
    dirs.into_iter().next()
}

fn modified(p: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

#[cfg(target_os = "linux")]
fn candidates() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    [
        ".steam/steam",
        ".local/share/Steam",
        ".var/app/com.valvesoftware.Steam/.local/share/Steam",
        "snap/steam/common/.local/share/Steam",
    ]
    .into_iter()
    .map(|rel| home.join(rel))
    .collect()
}

#[cfg(target_os = "macos")]
fn candidates() -> Vec<PathBuf> {
    std::env::var_os("HOME")
        .map(|h| vec![PathBuf::from(h).join("Library/Application Support/Steam")])
        .unwrap_or_default()
}

#[cfg(windows)]
fn candidates() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = registry_steam_path().into_iter().collect();
    for var in ["ProgramFiles(x86)", "ProgramFiles"] {
        if let Some(p) = std::env::var_os(var) {
            dirs.push(PathBuf::from(p).join("Steam"));
        }
    }
    dirs
}

#[cfg(windows)]
fn registry_steam_path() -> Option<PathBuf> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let key = wide("Software\\Valve\\Steam");
    let value = wide("SteamPath");
    let mut buf = [0u16; 1024];
    let mut len = (buf.len() * 2) as u32;
    // SAFETY: the strings are NUL-terminated, the buffer outlives the call and `len` carries its
    // size in bytes, as RegGetValueW requires.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if rc != 0 {
        return None;
    }
    // The byte count includes the terminator.
    let chars = (len as usize / 2).saturating_sub(1);
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..chars])))
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn candidates() -> Vec<PathBuf> {
    Vec::new()
}

/// Porthole's own log before it leaves the machine: the account's name, its home folder and any
/// e-mail address go; addresses and ids stay, a crash is read by them.
pub(crate) fn scrub_own_log(raw: Vec<u8>) -> Vec<u8> {
    let scrubber = Scrubber::new();
    let mut s = blank_emails(&String::from_utf8_lossy(&raw));
    s = blank_home_paths(&s);
    for name in &scrubber.names {
        s = blank_word(&s, name);
    }
    s.into_bytes()
}

struct Scrubber {
    /// Names that identify this machine or account, matched as whole words, case-insensitively.
    names: Vec<String>,
}

impl Scrubber {
    fn new() -> Self {
        let mut names: Vec<String> = ["USER", "USERNAME", "LOGNAME", "HOSTNAME", "COMPUTERNAME"]
            .into_iter()
            .filter_map(|v| std::env::var(v).ok())
            .collect();
        names.extend(std::fs::read_to_string("/etc/hostname").ok());
        let names = names.into_iter().map(|n| n.trim().to_ascii_lowercase()).filter(|n| n.len() >= 3).collect();
        Self { names }
    }

    fn scrub(&self, text: &str) -> String {
        let mut s = blank_emails(text);
        s = blank_home_paths(&s);
        for name in &self.names {
            s = blank_word(&s, name);
        }
        s = blank_ids(&s);
        s = blank_addresses(&s);
        blank_tokens(&s)
    }
}

// Every pass below scans bytes for ASCII patterns and only ever cuts the text at ASCII bytes, so
// the slices stay on char boundaries.

fn blank_emails(s: &str) -> String {
    let b = s.as_bytes();
    let local = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'%' | b'+' | b'-');
    let domain = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-');
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'@' {
            // Never back into what an earlier match already replaced ("a@b.co@c.de").
            let start = (0..i).rev().take_while(|&j| local(b[j])).last().unwrap_or(i).max(last);
            let mut end = (i + 1..b.len()).take_while(|&j| domain(b[j])).last().map_or(i + 1, |j| j + 1);
            while end > i + 1 && b[end - 1] == b'.' {
                end -= 1;
            }
            let tld = s[i + 1..end].rsplit('.').next().unwrap_or("");
            let tld_ok = tld.len() >= 2 && tld.bytes().all(|c| c.is_ascii_alphabetic()) && s[i + 1..end].contains('.');
            if start < i && tld_ok {
                out.push_str(&s[last..start]);
                out.push_str("[email]");
                last = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

/// `/home/<name>`, `/Users/<name>` and `<drive>:\Users\<name>`, with the separators escaped or not.
fn blank_home_paths(s: &str) -> String {
    let b = s.as_bytes();
    let sep = |c: u8| c == b'/' || c == b'\\';
    let stop = |c: u8| sep(c) || c.is_ascii_whitespace() || matches!(c, b'"' | b'\'' | b',' | b';' | b')' | b']');
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < b.len() {
        let rest = &b[i..];
        let key = if rest.len() > 5 && sep(rest[0]) && rest[1..5].eq_ignore_ascii_case(b"home") && sep(rest[5]) {
            Some(6)
        } else if rest.len() > 6 && sep(rest[0]) && rest[1..6].eq_ignore_ascii_case(b"users") && sep(rest[6]) {
            Some(7)
        } else {
            None
        };
        if let Some(k) = key {
            let mut j = i + k;
            while j < b.len() && sep(b[j]) {
                j += 1;
            }
            let name = j;
            while j < b.len() && !stop(b[j]) {
                j += 1;
            }
            if j > name {
                out.push_str(&s[last..name]);
                out.push_str("user");
                last = j;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

fn blank_word(s: &str, name: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let (b, n) = (lower.as_bytes(), name.as_bytes());
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i + n.len() <= b.len() {
        let before = i > 0 && b[i - 1].is_ascii_alphanumeric();
        let after = i + n.len() < b.len() && b[i + n.len()].is_ascii_alphanumeric();
        if &b[i..i + n.len()] == n && !before && !after {
            out.push_str(&s[last..i]);
            out.push_str("user");
            i += n.len();
            last = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&s[last..]);
    out
}

/// `[U:1:123456]` style ids and 64-bit Steam ids.
fn blank_ids(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'[' && i + 5 < b.len() && b[i + 1].is_ascii_alphabetic() && &b[i + 2..i + 5] == b":1:" {
            let mut j = i + 5;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b':') {
                j += 1;
            }
            if j > i + 5 && j < b.len() && b[j] == b']' {
                out.push_str(&s[last..i]);
                out.push_str(&format!("[{}:1:N]", b[i + 1] as char));
                last = j + 1;
                i = j + 1;
                continue;
            }
        }
        if b[i].is_ascii_digit() && !(i > 0 && b[i - 1].is_ascii_alphanumeric()) {
            let mut j = i;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            let bounded = !(j < b.len() && b[j].is_ascii_alphanumeric());
            if j - i == 17 && s[i..j].starts_with("7656119") && bounded {
                out.push_str(&s[last..i]);
                out.push_str("[steamid]");
                last = j;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

fn blank_addresses(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < b.len() {
        let joined = i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b':' || b[i - 1] == b'.');
        if (b[i].is_ascii_hexdigit() || b[i] == b':') && !joined {
            if let Some(end) = ipv4_end(b, i).or_else(|| ipv6_end(b, i)) {
                out.push_str(&s[last..i]);
                out.push_str("[ip]");
                last = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

fn ipv4_end(b: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    for k in 0..4 {
        let start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j == start || j - start > 3 {
            return None;
        }
        if k < 3 {
            if j < b.len() && b[j] == b'.' {
                j += 1;
            } else {
                return None;
            }
        }
    }
    if j < b.len() && (b[j].is_ascii_alphanumeric() || (b[j] == b'.' && j + 1 < b.len() && b[j + 1].is_ascii_digit())) {
        return None;
    }
    if j < b.len() && b[j] == b':' {
        let mut p = j + 1;
        while p < b.len() && b[p].is_ascii_digit() {
            p += 1;
        }
        if p > j + 1 && p - j - 1 <= 5 {
            j = p;
        }
    }
    Some(j)
}

/// Colon-separated hex groups: an IPv6 address or a MAC. A clock time (digits only, three groups)
/// does not qualify.
fn ipv6_end(b: &[u8], i: usize) -> Option<usize> {
    let (mut j, mut groups, mut letters, mut double) = (i, 0, false, false);
    loop {
        let start = j;
        while j < b.len() && b[j].is_ascii_hexdigit() && j - start < 4 {
            letters |= b[j].is_ascii_alphabetic();
            j += 1;
        }
        if j > start {
            groups += 1;
        }
        if j < b.len() && b[j] == b':' {
            if j + 1 < b.len() && b[j + 1] == b':' {
                double = true;
                j += 2;
            } else {
                j += 1;
            }
            if j < b.len() && b[j].is_ascii_hexdigit() {
                continue;
            }
            if !double {
                return None;
            }
        }
        break;
    }
    if j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b':') {
        return None;
    }
    ((groups >= 3 && letters) || double || groups >= 5).then_some(j)
}

/// Long hex runs and base64-looking runs: tickets, keys, machine ids.
fn blank_tokens(s: &str) -> String {
    let b = s.as_bytes();
    let tok = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'=' | b'_' | b'-');
    let mut out = String::with_capacity(s.len());
    let (mut last, mut i) = (0, 0);
    while i < b.len() {
        if tok(b[i]) && !(i > 0 && tok(b[i - 1])) {
            let mut j = i;
            let (mut letters, mut digits, mut hex) = (false, false, true);
            while j < b.len() && tok(b[j]) {
                letters |= b[j].is_ascii_alphabetic();
                digits |= b[j].is_ascii_digit();
                hex &= b[j].is_ascii_hexdigit();
                j += 1;
            }
            let len = j - i;
            let hex_id = len >= 14 && s[i..j].starts_with("0x") && b[i + 2..j].iter().all(u8::is_ascii_hexdigit);
            if (hex && len >= 32) || hex_id {
                out.push_str(&s[last..i]);
                out.push_str("[hex]");
                last = j;
            } else if letters && digits && len >= 48 {
                out.push_str(&s[last..i]);
                out.push_str("[token]");
                last = j;
            }
            i = j;
            continue;
        }
        i += 1;
    }
    out.push_str(&s[last..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_are_blanked() {
        assert_eq!(blank_emails("mail someone.x+1@mail.example.org."), "mail [email].");
        assert_eq!(blank_emails("user@host no tld"), "user@host no tld");
        assert!(!blank_emails("a@b.co@c.de").contains("b.co"), "two addresses run together");
    }

    #[test]
    fn home_paths_lose_the_user_name() {
        assert_eq!(blank_home_paths("/home/alice/.steam/x"), "/home/user/.steam/x");
        assert_eq!(blank_home_paths("/Users/alice/Library"), "/Users/user/Library");
        assert_eq!(blank_home_paths("C:\\Users\\alice\\AppData"), "C:\\Users\\user\\AppData");
        assert_eq!(blank_home_paths("\"C:\\\\Users\\\\alice\\\\x\""), "\"C:\\\\Users\\\\user\\\\x\"");
        assert_eq!(blank_home_paths("c:/users/alice"), "c:/users/user");
    }

    #[test]
    fn names_are_whole_words_in_any_case() {
        assert_eq!(blank_word("Alice logged in (alice)", "alice"), "user logged in (user)");
        assert_eq!(blank_word("malice", "alice"), "malice");
    }

    #[test]
    fn steam_ids_are_blanked_but_ordinary_numbers_stay() {
        assert_eq!(blank_ids("[Logged On, 4, 7] [U:1:12345678] ok"), "[Logged On, 4, 7] [U:1:N] ok");
        assert_eq!(blank_ids("[A:1:123:456] [G:1:7]"), "[A:1:N] [G:1:N]");
        assert_eq!(blank_ids("steamid 76561198012345678,"), "steamid [steamid],");
        assert_eq!(blank_ids("build 1759000000 size 12345678901234567"), "build 1759000000 size 12345678901234567");
    }

    #[test]
    fn addresses_are_blanked_but_clock_times_stay() {
        assert_eq!(blank_addresses("to 192.168.1.20:27015 at 12:48:05"), "to [ip] at 12:48:05");
        assert_eq!(blank_addresses("fe80::1 and 2001:db8:85a3::8a2e:370:7334 end"), "[ip] and [ip] end");
        assert_eq!(blank_addresses("mac 00:1a:2b:3c:4d:5e"), "mac [ip]");
        assert_eq!(blank_addresses("std::fs::read v1.2"), "std::fs::read v1.2");
        assert_eq!(blank_addresses("1.2.3.4.5"), "1.2.3.4.5");
    }

    #[test]
    fn long_tokens_are_blanked() {
        let hex = "0123456789abcdef0123456789abcdef0123456789";
        assert_eq!(blank_tokens(&format!("ticket {hex} x")), "ticket [hex] x");
        assert_eq!(blank_tokens("id 0x1100001abcdef01"), "id [hex]");
        let b64 = "QWxhZGRpbjpvcGVuIHNlc2FtZQ1234567890abcdefghijklmnopqrstuv==";
        assert_eq!(blank_tokens(&format!("key {b64}")), "key [token]");
        assert_eq!(blank_tokens("steam_client_ubuntu12 manifest 1759"), "steam_client_ubuntu12 manifest 1759");
    }

    #[test]
    fn append_keeps_the_tail_from_a_line_boundary() {
        let dir = std::env::temp_dir().join(format!("porthole-steamlogs-{}", std::process::id()));
        let _ = std::fs::create_dir_all(dir.join("logs"));
        let _ = std::fs::write(dir.join("logs").join("x.txt"), "first line\nsecond line\nthird 10.0.0.1\n");
        let mut out = String::new();
        let scrubber = Scrubber { names: Vec::new() };
        assert!(append(&mut out, &dir, "logs/x.txt", 30, &scrubber));
        assert!(!append(&mut out, &dir, "steam.cfg", SMALL_KEEP, &scrubber));
        assert!(out.contains("==== logs/x.txt (27 of 38 bytes) ====\nsecond line\nthird [ip]\n"), "{out}");
        assert!(out.contains("==== steam.cfg: not present ===="), "{out}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
