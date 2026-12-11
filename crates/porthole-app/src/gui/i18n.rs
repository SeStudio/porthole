//! UI translations. Strings live in locales/<code>.toml as flat `key = "value"` pairs. A missing
//! key falls back to English; a language with no locale file falls back to English wholesale.

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    English,
    Arabic,
    Bulgarian,
    Schinese,
    Tchinese,
    Czech,
    Danish,
    Dutch,
    Finnish,
    French,
    German,
    Greek,
    Hungarian,
    Indonesian,
    Italian,
    Japanese,
    Koreana,
    Norwegian,
    Polish,
    Portuguese,
    Brazilian,
    Romanian,
    Russian,
    Spanish,
    Latam,
    Swedish,
    Thai,
    Turkish,
    Ukrainian,
    Vietnamese,
}

impl Lang {
    /// English first so it is the default; the rest follow Steam's code order.
    pub const ALL: [Lang; 30] = [
        Lang::English,
        Lang::Arabic,
        Lang::Bulgarian,
        Lang::Schinese,
        Lang::Tchinese,
        Lang::Czech,
        Lang::Danish,
        Lang::Dutch,
        Lang::Finnish,
        Lang::French,
        Lang::German,
        Lang::Greek,
        Lang::Hungarian,
        Lang::Indonesian,
        Lang::Italian,
        Lang::Japanese,
        Lang::Koreana,
        Lang::Norwegian,
        Lang::Polish,
        Lang::Portuguese,
        Lang::Brazilian,
        Lang::Romanian,
        Lang::Russian,
        Lang::Spanish,
        Lang::Latam,
        Lang::Swedish,
        Lang::Thai,
        Lang::Turkish,
        Lang::Ukrainian,
        Lang::Vietnamese,
    ];

    /// Steam's API language code, also the locale file stem.
    pub fn code(self) -> &'static str {
        match self {
            Lang::English => "english",
            Lang::Arabic => "arabic",
            Lang::Bulgarian => "bulgarian",
            Lang::Schinese => "schinese",
            Lang::Tchinese => "tchinese",
            Lang::Czech => "czech",
            Lang::Danish => "danish",
            Lang::Dutch => "dutch",
            Lang::Finnish => "finnish",
            Lang::French => "french",
            Lang::German => "german",
            Lang::Greek => "greek",
            Lang::Hungarian => "hungarian",
            Lang::Indonesian => "indonesian",
            Lang::Italian => "italian",
            Lang::Japanese => "japanese",
            Lang::Koreana => "koreana",
            Lang::Norwegian => "norwegian",
            Lang::Polish => "polish",
            Lang::Portuguese => "portuguese",
            Lang::Brazilian => "brazilian",
            Lang::Romanian => "romanian",
            Lang::Russian => "russian",
            Lang::Spanish => "spanish",
            Lang::Latam => "latam",
            Lang::Swedish => "swedish",
            Lang::Thai => "thai",
            Lang::Turkish => "turkish",
            Lang::Ukrainian => "ukrainian",
            Lang::Vietnamese => "vietnamese",
        }
    }

    pub fn native_name(self) -> &'static str {
        match self {
            Lang::English => "English",
            Lang::Arabic => "العربية",
            Lang::Bulgarian => "Български",
            Lang::Schinese => "简体中文",
            Lang::Tchinese => "繁體中文",
            Lang::Czech => "Čeština",
            Lang::Danish => "Dansk",
            Lang::Dutch => "Nederlands",
            Lang::Finnish => "Suomi",
            Lang::French => "Français",
            Lang::German => "Deutsch",
            Lang::Greek => "Ελληνικά",
            Lang::Hungarian => "Magyar",
            Lang::Indonesian => "Bahasa Indonesia",
            Lang::Italian => "Italiano",
            Lang::Japanese => "日本語",
            Lang::Koreana => "한국어",
            Lang::Norwegian => "Norsk",
            Lang::Polish => "Polski",
            Lang::Portuguese => "Português",
            Lang::Brazilian => "Português (Brasil)",
            Lang::Romanian => "Română",
            Lang::Russian => "Русский",
            Lang::Spanish => "Español",
            Lang::Latam => "Español (Latinoamérica)",
            Lang::Swedish => "Svenska",
            Lang::Thai => "ไทย",
            Lang::Turkish => "Türkçe",
            Lang::Ukrainian => "Українська",
            Lang::Vietnamese => "Tiếng Việt",
        }
    }

    pub fn from_steam(code: &str) -> Lang {
        let code = code.trim().to_ascii_lowercase();
        Lang::ALL.into_iter().find(|l| l.code() == code).unwrap_or(Lang::English)
    }

    /// A Steam code / locale stem (russian, schinese) or a POSIX locale (ru, ru_RU, pt_BR); None if unshipped.
    pub fn parse(s: &str) -> Option<Lang> {
        let s = s.trim();
        Lang::ALL
            .into_iter()
            .find(|l| l.code().eq_ignore_ascii_case(s))
            .or_else(|| Lang::from_locale(s))
    }

    pub fn from_locale(locale: &str) -> Option<Lang> {
        // Strip the encoding/modifier, then split language and region: "pt_BR.UTF-8@x" -> "pt","br".
        let base = locale.trim().split(['.', '@']).next().unwrap_or("").to_ascii_lowercase();
        let base = base.replace('-', "_");
        let (lang, region) = base.split_once('_').unwrap_or((base.as_str(), ""));
        Some(match (lang, region) {
            ("pt", "br") => Lang::Brazilian,
            ("pt", _) => Lang::Portuguese,
            ("zh", "tw" | "hk" | "mo" | "hant") => Lang::Tchinese,
            ("zh", _) => Lang::Schinese,
            ("es", "419" | "mx" | "ar" | "co" | "cl" | "pe" | "ve" | "us") => Lang::Latam,
            ("es", _) => Lang::Spanish,
            ("ar", _) => Lang::Arabic,
            ("bg", _) => Lang::Bulgarian,
            ("cs", _) => Lang::Czech,
            ("da", _) => Lang::Danish,
            ("nl", _) => Lang::Dutch,
            ("en", _) => Lang::English,
            ("fi", _) => Lang::Finnish,
            ("fr", _) => Lang::French,
            ("de", _) => Lang::German,
            ("el", _) => Lang::Greek,
            ("hu", _) => Lang::Hungarian,
            ("id" | "in", _) => Lang::Indonesian,
            ("it", _) => Lang::Italian,
            ("ja", _) => Lang::Japanese,
            ("ko", _) => Lang::Koreana,
            ("nb" | "nn" | "no", _) => Lang::Norwegian,
            ("pl", _) => Lang::Polish,
            ("ro", _) => Lang::Romanian,
            ("ru", _) => Lang::Russian,
            ("sv", _) => Lang::Swedish,
            ("th", _) => Lang::Thai,
            ("tr", _) => Lang::Turkish,
            ("uk", _) => Lang::Ukrainian,
            ("vi", _) => Lang::Vietnamese,
            _ => return None,
        })
    }

    fn index(self) -> u8 {
        Lang::ALL.iter().position(|&l| l == self).unwrap_or(0) as u8
    }

    fn from_index(index: u8) -> Lang {
        Lang::ALL.get(index as usize).copied().unwrap_or(Lang::English)
    }
}

/// Index into `Lang::ALL` of the active language.
static ACTIVE: AtomicU8 = AtomicU8::new(0);

/// Tests that switch the global language take this, so they do not switch it under each other.
#[cfg(test)]
pub(crate) fn test_language_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn set_active(lang: Lang) {
    ACTIVE.store(lang.index(), Ordering::Relaxed);
}

pub fn active() -> Lang {
    Lang::from_index(ACTIVE.load(Ordering::Relaxed))
}

macro_rules! locales {
    ($($lang:ident => $file:literal),* $(,)?) => {
        const SOURCES: &[(Lang, &str)] =
            &[$((Lang::$lang, include_str!(concat!("../../locales/", $file)))),*];
    };
}

locales! {
    English => "english.toml",
    Arabic => "arabic.toml",
    Bulgarian => "bulgarian.toml",
    Schinese => "schinese.toml",
    Tchinese => "tchinese.toml",
    Czech => "czech.toml",
    Danish => "danish.toml",
    Dutch => "dutch.toml",
    Finnish => "finnish.toml",
    French => "french.toml",
    German => "german.toml",
    Greek => "greek.toml",
    Hungarian => "hungarian.toml",
    Indonesian => "indonesian.toml",
    Italian => "italian.toml",
    Japanese => "japanese.toml",
    Koreana => "koreana.toml",
    Norwegian => "norwegian.toml",
    Polish => "polish.toml",
    Portuguese => "portuguese.toml",
    Brazilian => "brazilian.toml",
    Romanian => "romanian.toml",
    Russian => "russian.toml",
    Spanish => "spanish.toml",
    Latam => "latam.toml",
    Swedish => "swedish.toml",
    Thai => "thai.toml",
    Turkish => "turkish.toml",
    Ukrainian => "ukrainian.toml",
    Vietnamese => "vietnamese.toml",
}

type Catalog = HashMap<Lang, HashMap<String, String>>;

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        SOURCES
            .iter()
            .map(|(lang, src)| {
                let table = toml::from_str(src).unwrap_or_default();
                (*lang, table)
            })
            .collect()
    })
}

/// UI string for the active language; falls back to English, then to the key itself so a gap shows.
pub fn tr(key: &'static str) -> &'static str {
    let cat = catalog();
    if let Some(text) = cat.get(&active()).and_then(|m| m.get(key)) {
        return text;
    }
    cat.get(&Lang::English).and_then(|m| m.get(key)).map(String::as_str).unwrap_or(key)
}

/// Like tr but for a key built at run time; a missing key comes back as itself so the gap shows.
/// Fills `{name}`-style placeholders in one pass, so a value that itself reads like `{by}` (a
/// player's chosen name) stays text instead of being filled in turn.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open..];
        match values.iter().find(|(key, _)| after.strip_prefix('{').and_then(|a| a.strip_prefix(*key)).is_some_and(|a| a.starts_with('}'))) {
            Some((key, value)) => {
                out.push_str(value);
                rest = &after[key.len() + 2..];
            }
            None => {
                out.push('{');
                rest = &after[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

pub fn tr_key(key: &str) -> String {
    let cat = catalog();
    cat.get(&active())
        .and_then(|m| m.get(key))
        .or_else(|| cat.get(&Lang::English).and_then(|m| m.get(key)))
        .cloned()
        .unwrap_or_else(|| key.to_owned())
}

/// Like tr_key but returns None for a missing key instead of the key itself, so a caller can tell
/// absent from present (the CLI help layer skips arguments with no help text).
pub fn opt(key: &str) -> Option<String> {
    let cat = catalog();
    cat.get(&active())
        .and_then(|m| m.get(key))
        .or_else(|| cat.get(&Lang::English).and_then(|m| m.get(key)))
        .cloned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LangChoice {
    System,
    Fixed(Lang),
}

impl LangChoice {
    pub fn all() -> Vec<LangChoice> {
        std::iter::once(LangChoice::System)
            .chain(Lang::ALL.into_iter().map(LangChoice::Fixed))
            .collect()
    }

    pub fn to_config(self) -> Option<Lang> {
        match self {
            LangChoice::System => None,
            LangChoice::Fixed(lang) => Some(lang),
        }
    }

    pub fn from_config(value: Option<Lang>) -> LangChoice {
        match value {
            Some(lang) => LangChoice::Fixed(lang),
            None => LangChoice::System,
        }
    }
}

impl std::fmt::Display for LangChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LangChoice::System => f.write_str(tr("settings_language_auto")),
            LangChoice::Fixed(lang) => f.write_str(lang.native_name()),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_value_that_looks_like_a_placeholder_stays_text() {
        assert_eq!(super::fill("{name}, invited by {by}", &[("name", "{by}"), ("by", "Ann")]), "{by}, invited by Ann");
        assert_eq!(super::fill("{a} {missing} {", &[("a", "1")]), "1 {missing} {");
    }


    #[test]
    fn every_key_the_code_asks_for_is_in_english() {
        let english = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/locales/english.toml")).unwrap();
        let keys: std::collections::HashSet<&str> = english.lines().filter_map(|l| l.split_once(" = ").map(|(k, _)| k.trim())).collect();
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/src/gui");
        let mut missing = Vec::new();
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            let code = std::fs::read_to_string(&path).unwrap();
            for part in code.split("tr(\"").skip(1) {
                let Some(key) = part.split('"').next() else { continue };
                if key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_') && !key.is_empty() && !keys.contains(key) {
                    missing.push(format!("{}: {key}", path.file_name().unwrap().to_string_lossy()));
                }
            }
        }
        assert!(missing.is_empty(), "not in english.toml: {missing:?}");
    }

    use super::*;

    #[test]
    fn every_language_has_a_locale_file() {
        let cat = catalog();
        for lang in Lang::ALL {
            assert!(cat.contains_key(&lang), "missing locale for {}", lang.code());
        }
    }

    #[test]
    fn every_locale_covers_the_english_keys() {
        let cat = catalog();
        let english = &cat[&Lang::English];
        for lang in Lang::ALL {
            let table = &cat[&lang];
            for key in english.keys() {
                assert!(table.contains_key(key), "{} is missing key {key}", lang.code());
            }
        }
    }

    #[test]
    fn steam_codes_round_trip() {
        for lang in Lang::ALL {
            assert_eq!(Lang::from_steam(lang.code()), lang);
        }
        assert_eq!(Lang::from_steam("SCHINESE"), Lang::Schinese);
        assert_eq!(Lang::from_steam("nonsense"), Lang::English);
    }

    #[test]
    fn active_language_switches_lookups() {
        let _lock = test_language_lock();
        set_active(Lang::English);
        assert_eq!(tr("action_stop"), "Stop");
        set_active(Lang::German);
        assert_eq!(tr("action_stop"), catalog()[&Lang::German]["action_stop"]);
        set_active(Lang::English);
    }
}
