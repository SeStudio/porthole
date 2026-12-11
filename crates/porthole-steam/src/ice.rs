use crate::transport::{RelayMode, SteamTransportError};
use serde::{Deserialize, Serialize};
use steamworks::networking_types::{NetworkingConfigEntry, NetworkingConfigValue as Key};
use steamworks_sys as sys;

// Replace a native TURN link before its relay permission expires.
pub(crate) const TURN_ROTATE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(180);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum IceMode {
    #[default]
    Automatic,
    Stun,
    Turn,
}

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IceConfig {
    pub mode: IceMode,
    pub stun_servers: String,
    pub turn_servers: String,
    pub turn_users: String,
    pub turn_passwords: String,
}

impl std::fmt::Debug for IceConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IceConfig")
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl IceMode {
    pub(crate) fn mask(self, route: RelayMode) -> Option<i32> {
        match self {
            Self::Automatic => None,
            Self::Stun if matches!(route, RelayMode::PreferRelay | RelayMode::ForceRelay) => {
                Some(0)
            }
            Self::Stun => Some(
                sys::k_nSteamNetworkingConfig_P2P_Transport_ICE_Enable_Private
                    | sys::k_nSteamNetworkingConfig_P2P_Transport_ICE_Enable_Public,
            ),
            Self::Turn => Some(sys::k_nSteamNetworkingConfig_P2P_Transport_ICE_Enable_Relay),
        }
    }
}

type IceSetting = (Key, Option<String>);

fn list(value: &str, name: &str, server: bool) -> Result<(String, usize), SteamTransportError> {
    let mut entries = Vec::new();
    for (index, entry) in value.split(',').enumerate() {
        let entry = if server { entry.trim() } else { entry };
        if entry.is_empty()
            || entry.contains('\0')
            || (server && (entry.contains('@') || entry.chars().any(char::is_whitespace)))
        {
            return Err(SteamTransportError::Setup(format!(
                "Invalid {name} entry {}",
                index + 1
            )));
        }
        entries.push(entry);
    }
    Ok((entries.join(","), entries.len()))
}

impl IceConfig {
    fn strings(&self) -> Result<[IceSetting; 4], SteamTransportError> {
        let mut settings = [
            (Key::P2PSTUNServerList, None),
            (Key::P2PTURNServerList, None),
            (Key::P2PTURNUserList, None),
            (Key::P2PTURNPassList, None),
        ];
        match self.mode {
            IceMode::Automatic => {}
            IceMode::Stun => settings[0].1 = Some(list(&self.stun_servers, "STUN server", true)?.0),
            IceMode::Turn => {
                let (servers, count) = list(&self.turn_servers, "TURN server", true)?;
                let (users, n_users) = list(&self.turn_users, "TURN username", false)?;
                let (passwords, n_passwords) = list(&self.turn_passwords, "TURN password", false)?;
                if count != n_users || count != n_passwords {
                    return Err(SteamTransportError::Setup(
                        "Each TURN server needs a username and password in the same position"
                            .into(),
                    ));
                }
                settings[1].1 = Some(servers);
                settings[2].1 = Some(users);
                settings[3].1 = Some(passwords);
            }
        }
        Ok(settings)
    }

    pub fn validate(&self) -> Result<(), SteamTransportError> {
        self.strings().map(|_| ())
    }

    pub(crate) fn retune(&self, socket: &steamworks::networking_sockets::ListenSocket) -> bool {
        let mut applied = true;
        for (key, value) in self.strings().expect("validated ICE configuration") {
            let text = value.map(|s| std::ffi::CString::new(s).expect("validated ICE string"));
            // Steam copies a string before returning. A null value restores inheritance.
            applied &= unsafe {
                let utils = sys::SteamAPI_SteamNetworkingUtils_SteamAPI_v004();
                !utils.is_null()
                    && sys::SteamAPI_ISteamNetworkingUtils_SetConfigValue(
                        utils,
                        key.into(),
                        sys::ESteamNetworkingConfigScope::k_ESteamNetworkingConfig_ListenSocket,
                        socket.raw_handle() as isize,
                        sys::ESteamNetworkingConfigDataType::k_ESteamNetworkingConfig_String,
                        text.as_ref()
                            .map_or(std::ptr::null(), |s| s.as_ptr().cast()),
                    )
            };
        }
        let custom = self.mode != IceMode::Automatic;
        applied &= socket.set_config_int32(Key::P2PTransportICEImplementation, custom.then_some(1));
        applied &= socket.set_config_int32(Key::TimeoutInitial, custom.then_some(60_000));
        applied
    }

    pub(crate) fn add_options(&self, options: &mut Vec<NetworkingConfigEntry>) {
        if self.mode == IceMode::Automatic {
            return;
        }
        // Both startup and runtime changes validate the settings before use.
        let strings = self.strings().expect("validated ICE configuration");
        for (key, value) in strings {
            if let Some(text) = value {
                options.push(NetworkingConfigEntry::new_string(key, &text));
            }
        }
        options.push(NetworkingConfigEntry::new_int32(
            Key::P2PTransportICEImplementation,
            1,
        ));
        options.push(NetworkingConfigEntry::new_int32(
            Key::TimeoutInitial,
            60_000,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_lists_stay_paired_and_private() {
        let mut ice = IceConfig {
            mode: IceMode::Turn,
            turn_servers: "turn:one.example, turn:two.example".into(),
            turn_users: "one,two".into(),
            turn_passwords: " a ,b".into(),
            ..Default::default()
        };
        let settings = ice.strings().unwrap();
        assert_eq!(
            settings[1].1.as_ref().unwrap().as_bytes(),
            b"turn:one.example,turn:two.example"
        );
        assert_eq!(settings[3].1.as_ref().unwrap().as_bytes(), b" a ,b");
        assert!(!format!("{ice:?}").contains(" a "));
        ice.turn_passwords = "private".into();
        assert!(!ice.validate().unwrap_err().to_string().contains("private"));
        ice.turn_passwords = "one,".into();
        assert!(ice.validate().is_err());
    }

    #[test]
    fn stun_respects_relay_only_connections() {
        assert_eq!(IceMode::Stun.mask(RelayMode::ForceRelay), Some(0));
        assert_eq!(IceMode::Automatic.mask(RelayMode::Default), None);
        assert!(
            IceConfig::default()
                .strings()
                .unwrap()
                .iter()
                .all(|(_, v)| v.is_none())
        );
    }
}
