//! Sanitizing untrusted display text (Steam persona names, chat, rich presence): these are
//! attacker-controlled and can carry bidi overrides, zero-width formatters, control codes, or
//! unbounded Zalgo combining-mark stacks that corrupt layout or blow up text shaping.

/// Steam caps personas at 32, but names also arrive via lobby member data and rich presence, so
/// clamp defensively.
pub const NAME_MAX: usize = 48;
pub const CHAT_MAX: usize = 2000;

/// Max combining marks kept on one base glyph; the rest of a run is dropped (Zalgo defense).
const MAX_COMBINING_RUN: u32 = 2;

/// Invisible formatters that reorder, hide, or spoof text. ZWNJ (U+200C), ZWJ (U+200D) and
/// LRM/RLM (U+200E/200F) are deliberately NOT here: they carry real meaning in Arabic/Indic
/// scripts and emoji sequences.
fn is_invisible_format(u: u32) -> bool {
    matches!(u,
        0x00AD                  // soft hyphen
        | 0x200B                // zero-width space
        | 0x202A..=0x202E       // bidi embeddings and overrides (LRO/RLO spoofing)
        | 0x2060..=0x2064       // word joiner and invisible math operators
        | 0x2066..=0x206F       // bidi isolates and deprecated format controls
        | 0xFEFF                // zero-width no-break space / BOM
        | 0xFFF9..=0xFFFB       // interlinear annotation anchors
    )
}

/// Combining-mark ranges, including those Zalgo abuses.
fn is_combining(u: u32) -> bool {
    matches!(u,
        0x0300..=0x036F
        | 0x0483..=0x0489
        | 0x1AB0..=0x1AFF
        | 0x1DC0..=0x1DFF
        | 0x20D0..=0x20FF
        | 0xFE20..=0xFE2F
    )
}

fn clean(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut combining_run = 0u32;
    let mut pending_space = false;
    let mut started = false;
    let mut count = 0usize;
    for ch in input.chars() {
        if count >= max_chars {
            break;
        }
        let u = ch as u32;
        if is_invisible_format(u) {
            continue;
        }
        if ch.is_control() || ch.is_whitespace() {
            if started {
                pending_space = true;
            }
            combining_run = 0;
            continue;
        }
        if is_combining(u) {
            if !started {
                continue;
            }
            combining_run += 1;
            if combining_run > MAX_COMBINING_RUN {
                continue;
            }
        } else {
            combining_run = 0;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
            count += 1;
            if count >= max_chars {
                break;
            }
        }
        out.push(ch);
        started = true;
        count += 1;
    }
    out
}

/// Sanitizes an untrusted display name. May return empty if the input was entirely unsafe;
/// callers then fall back to a stable id.
pub fn sanitize_name(input: &str) -> String {
    clean(input, NAME_MAX)
}

/// Sanitizes an untrusted chat message to a single clamped line.
pub fn sanitize_chat(input: &str) -> String {
    clean(input, CHAT_MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_unicode_names_survive() {
        assert_eq!(sanitize_name("Alice"), "Alice");
        assert_eq!(sanitize_name("José"), "José");
        assert_eq!(sanitize_name("Ｇａｍｅｒ"), "Ｇａｍｅｒ");
        assert_eq!(sanitize_name("玩家一号"), "玩家一号");
        assert_eq!(sanitize_name("مرحبا"), "مرحبا");
    }

    #[test]
    fn strips_bidi_overrides_and_zero_width() {
        let dirty = "ad\u{202E}min\u{200B}\u{FEFF}";
        assert_eq!(sanitize_name(dirty), "admin");
    }

    #[test]
    fn control_chars_collapse_to_single_space() {
        assert_eq!(sanitize_name("a\n\r\tb"), "a b");
        assert_eq!(sanitize_name("a\0b"), "a b");
        assert_eq!(sanitize_name("  lead \u{2028}trail  "), "lead trail");
    }

    #[test]
    fn zalgo_is_defanged() {
        let zalgo: String = std::iter::once('e').chain(std::iter::repeat('\u{0301}').take(40)).collect();
        let out = sanitize_name(&zalgo);
        let marks = out.chars().filter(|c| *c == '\u{0301}').count();
        assert_eq!(marks, MAX_COMBINING_RUN as usize);
        assert!(out.starts_with('e'));
    }

    #[test]
    fn keeps_zwj_and_zwnj() {
        assert!(sanitize_name("می‌خواهم").contains('\u{200C}'));
        assert!(sanitize_name("👨‍👩‍👧").contains('\u{200D}'));
    }

    #[test]
    fn clamps_length() {
        let long = "x".repeat(500);
        assert_eq!(sanitize_name(&long).chars().count(), NAME_MAX);
        assert_eq!(sanitize_chat(&"y".repeat(5000)).chars().count(), CHAT_MAX);
    }

    #[test]
    fn all_unsafe_yields_empty() {
        assert_eq!(sanitize_name("\u{202E}\u{200B}\u{0301}\0"), "");
    }
}
