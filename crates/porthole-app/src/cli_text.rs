pub fn tr(key: &str) -> String {
    #[cfg(feature = "gui")]
    {
        crate::gui::i18n::tr_key(key)
    }
    #[cfg(not(feature = "gui"))]
    {
        en(key)
    }
}

/// The server build has no locale catalog; look the English up in the one embedded file.
#[cfg(not(feature = "gui"))]
fn en(key: &str) -> String {
    const EN: &str = include_str!("../locales/english.toml");
    for line in EN.lines() {
        if let Some(rest) = line.strip_prefix(key) {
            if let Some(v) = rest.trim_start().strip_prefix("= \"").and_then(|s| s.strip_suffix('"')) {
                return unescape(v);
            }
        }
    }
    key.to_string()
}

#[cfg(not(feature = "gui"))]
fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some(other) => {
                out.push('\\');
                out.push(other);
            }
            None => out.push('\\'),
        }
    }
    out
}
