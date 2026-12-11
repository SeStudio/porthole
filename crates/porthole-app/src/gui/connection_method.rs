use super::{Config, ConnectionMethod, RelayMode};
use porthole_steam::ice::IceConfig;

#[derive(Clone, Copy, Debug)]
pub enum TurnField {
    Address,
    Username,
    Password,
}

#[derive(Default)]
pub(super) struct TurnRow {
    pub address: String,
    pub username: String,
    pub password: String,
}

pub(super) struct ConnectionDraft {
    pub method: ConnectionMethod,
    method_selected: bool,
    ice: IceConfig,
    pub stun_servers: Vec<String>,
    pub servers: Vec<TurnRow>,
    pub error: Option<String>,
}

impl ConnectionDraft {
    pub fn new(config: &Config) -> Self {
        let ice = &config.ice;
        let addresses: Vec<_> = ice.turn_servers.split(',').collect();
        let usernames: Vec<_> = ice.turn_users.split(',').collect();
        let passwords: Vec<_> = ice.turn_passwords.split(',').collect();
        let servers = (0..addresses.len().max(usernames.len()).max(passwords.len()))
            .map(|i| TurnRow {
                address: addresses.get(i).copied().unwrap_or_default().into(),
                username: usernames.get(i).copied().unwrap_or_default().into(),
                password: passwords.get(i).copied().unwrap_or_default().into(),
            })
            .collect();
        Self {
            method: ConnectionMethod::from_config(config),
            method_selected: false,
            ice: ice.clone(),
            stun_servers: ice.stun_servers.split(',').map(str::to_owned).collect(),
            servers,
            error: None,
        }
    }

    pub fn select(&mut self, method: ConnectionMethod) {
        self.method = method;
        self.method_selected = true;
        self.error = None;
    }

    pub fn settings(&self, config: &Config) -> Option<(RelayMode, IceConfig)> {
        let mut ice = self.ice.clone();
        let mut relay = config.relay_mode;
        if self.method_selected {
            (relay, ice.mode) = self.method.modes();
        } else {
            self.method.apply(&mut relay, &mut ice);
        }
        if self.method == ConnectionMethod::CustomStun {
            if self.stun_servers.iter().any(|server| server.contains(',')) {
                return None;
            }
            ice.stun_servers = self
                .stun_servers
                .iter()
                .map(|s| s.trim())
                .collect::<Vec<_>>()
                .join(",");
        }
        if self.method == ConnectionMethod::CustomTurn {
            if self.servers.iter().any(|row| {
                [&row.address, &row.username, &row.password]
                    .iter()
                    .any(|s| s.contains(','))
            }) {
                return None;
            }
            ice.turn_servers = self
                .servers
                .iter()
                .map(|s| s.address.trim())
                .collect::<Vec<_>>()
                .join(",");
            ice.turn_users = self
                .servers
                .iter()
                .map(|s| s.username.as_str())
                .collect::<Vec<_>>()
                .join(",");
            ice.turn_passwords = self
                .servers
                .iter()
                .map(|s| s.password.as_str())
                .collect::<Vec<_>>()
                .join(",");
        }
        ice.validate().ok()?;
        Some((relay, ice))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use porthole_steam::ice::IceMode;

    #[test]
    fn changing_method_preserves_turn_credentials() {
        let mut config = Config::default();
        config.ice.mode = IceMode::Turn;
        config.ice.turn_servers = "turn:first,turn:second".into();
        config.ice.turn_users = "one,two".into();
        config.ice.turn_passwords = "pass, spaced ".into();
        let mut draft = ConnectionDraft::new(&config);
        assert_eq!(draft.settings(&config).unwrap().1, config.ice);
        draft.method = ConnectionMethod::SteamRelay;
        let (relay, steam) = draft.settings(&config).unwrap();
        assert_eq!(relay, RelayMode::ForceRelay);
        assert_eq!(steam.mode, IceMode::Automatic);
        assert_eq!(steam.turn_passwords, config.ice.turn_passwords);
    }

    #[test]
    fn explicitly_selecting_automatic_resets_a_legacy_preference() {
        let mut config = Config::default();
        config.relay_mode = RelayMode::PreferDirect;
        let mut draft = ConnectionDraft::new(&config);
        assert_eq!(draft.settings(&config).unwrap().0, RelayMode::PreferDirect);
        draft.select(ConnectionMethod::SteamAutomatic);
        assert_eq!(draft.settings(&config).unwrap().0, RelayMode::Default);
    }

    #[test]
    fn stun_rows_preserve_order_and_reject_empty_entries() {
        let config = Config::default();
        let mut draft = ConnectionDraft::new(&config);
        draft.method = ConnectionMethod::CustomStun;
        draft.stun_servers = vec![" first.example:3478 ".into(), "second.example:3478".into()];
        let (relay, ice) = draft.settings(&config).unwrap();
        assert_eq!(relay, RelayMode::PreferDirect);
        assert_eq!(ice.stun_servers, "first.example:3478,second.example:3478");
        draft.stun_servers.push(String::new());
        assert!(draft.settings(&config).is_none());
    }

    #[test]
    fn turn_fields_stay_paired_and_cannot_inject_another_entry() {
        let config = Config::default();
        let mut draft = ConnectionDraft::new(&config);
        draft.method = ConnectionMethod::CustomTurn;
        assert!(draft.settings(&config).is_none());
        draft.servers[0] = TurnRow {
            address: "turn:relay".into(),
            username: "user".into(),
            password: "pass,word".into(),
        };
        assert!(draft.settings(&config).is_none());
        draft.servers[0].password = "OK".into();
        assert_eq!(draft.settings(&config).unwrap().1.mode, IceMode::Turn);
        assert_eq!(config.ice.mode, IceMode::Automatic);
    }
}
