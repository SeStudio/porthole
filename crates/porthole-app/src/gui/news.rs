//! Porthole's own Steam events (announcements, updates) for the home panel, in the app's language.

use porthole_steam::transport::PORTHOLE_STORE_APP_ID;

#[derive(Debug, Clone, PartialEq)]
pub struct NewsItem {
    pub title: String,
    /// The event's own short summary, not the post body.
    pub summary: String,
    /// Unix seconds.
    pub date: u64,
    pub url: String,
    /// A major update, the release or a DLC release.
    pub major: bool,
}

const FETCHED: usize = 20;

/// Every post, not only those fetched.
pub fn all_news_url() -> String {
    format!("https://store.steampowered.com/news/app/{PORTHOLE_STORE_APP_ID}")
}

/// Resolves names only while Steam is not starting: see porthole_steam::transport::init_lock.
pub struct AfterSteamInit;

impl ureq::Resolver for AfterSteamInit {
    fn resolve(&self, netloc: &str) -> std::io::Result<Vec<std::net::SocketAddr>> {
        let _guard = porthole_steam::transport::init_lock();
        std::net::ToSocketAddrs::to_socket_addrs(netloc).map(Iterator::collect)
    }
}

/// Empty on any failure: the home panel then leaves the column out.
pub fn fetch(lang: &'static str) -> Vec<NewsItem> {
    let url = format!(
        "https://store.steampowered.com/events/ajaxgetpartnereventspageable/?clan_accountid=0&appid={PORTHOLE_STORE_APP_ID}&offset=0&count={FETCHED}&l={lang}"
    );
    let body = ureq::AgentBuilder::new()
        .resolver(AfterSteamInit)
        .timeout(std::time::Duration::from_secs(10))
        .build()
        .get(&url)
        .call()
        .ok()
        .and_then(|r| r.into_string().ok());
    body.map(|b| parse(&b, lang)).unwrap_or_default()
}

/// Steam's ELanguage order, which indexes the per-language arrays in an event's jsondata.
const LANGUAGE_ORDER: [&str; 31] = [
    "english", "german", "french", "italian", "koreana", "spanish", "schinese", "tchinese", "russian", "thai",
    "japanese", "portuguese", "polish", "danish", "dutch", "finnish", "norwegian", "swedish", "hungarian", "czech",
    "romanian", "turkish", "brazilian", "bulgarian", "greek", "arabic", "ukrainian", "latam", "vietnamese",
    "sc_schinese", "indonesian",
];

fn parse(body: &str, lang: &str) -> Vec<NewsItem> {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(body) else { return Vec::new() };
    let Some(events) = json["events"].as_array() else { return Vec::new() };
    let slot = LANGUAGE_ORDER.iter().position(|l| *l == lang).unwrap_or(0);
    events
        .iter()
        .filter_map(|event| {
            let post = &event["announcement_body"];
            let gid = post["gid"].as_str()?;
            if !gid.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let nonempty = |value: &serde_json::Value| value.as_str().map(clean).filter(|s| !s.is_empty());
            let title = nonempty(&post["headline"]).or_else(|| nonempty(&event["event_name"]))?;
            let extra: serde_json::Value =
                event["jsondata"].as_str().and_then(|j| serde_json::from_str(j).ok()).unwrap_or_default();
            let localized = |key: &str| {
                let list = extra[key].as_array()?;
                list.get(slot).and_then(nonempty).or_else(|| list.first().and_then(nonempty))
            };
            Some(NewsItem {
                title,
                summary: localized("localized_summary").or_else(|| localized("localized_subtitle")).unwrap_or_default(),
                date: event["rtime32_start_time"].as_u64().unwrap_or(0),
                url: format!("https://store.steampowered.com/news/app/{PORTHOLE_STORE_APP_ID}/view/{gid}"),
                major: matches!(event["event_type"].as_u64(), Some(10 | 14 | 15)),
            })
        })
        .collect()
}

fn clean(raw: &str) -> String {
    raw.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_events_in_the_asked_language() {
        let extra = r#"{\"localized_summary\":[\"Now on macOS.\",\"Jetzt auf macOS.\"]}"#;
        let body = format!(
            r#"{{"events":[
                {{"event_type":14,"event_name":"Porthole 2.0.0","rtime32_start_time":1788396900,"jsondata":"{extra}",
                  "announcement_body":{{"gid":"680760490643685721","headline":"Porthole 2.0.0: macOS"}}}},
                {{"event_type":12,"event_name":"Patch","rtime32_start_time":1,"jsondata":"",
                  "announcement_body":{{"gid":"../evil","headline":"Bad"}}}}
            ]}}"#
        );
        let news = parse(&body, "german");
        assert_eq!(news.len(), 1);
        assert_eq!(news[0].summary, "Jetzt auf macOS.");
        assert!(news[0].major);
        assert_eq!(news[0].url, format!("https://store.steampowered.com/news/app/{PORTHOLE_STORE_APP_ID}/view/680760490643685721"));
        assert_eq!(parse(&body, "thai")[0].summary, "Now on macOS.");
        let mut blank: serde_json::Value = serde_json::from_str(&body).unwrap();
        blank["events"][0]["announcement_body"]["headline"] = "  ".into();
        blank["events"][0]["jsondata"] = r#"{"localized_summary":["Now on macOS.", "  "]}"#.into();
        let fallback = parse(&blank.to_string(), "german");
        assert_eq!(fallback[0].title, "Porthole 2.0.0");
        assert_eq!(fallback[0].summary, "Now on macOS.");
        assert!(parse("not json", "english").is_empty());
    }
}
