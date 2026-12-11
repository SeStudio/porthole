use std::time::Duration;

use steamworks::Client;

use crate::apps::Apps;
use crate::transport::{HALLOWEEN_DLC, NEON_DLC, WINTER_DLC, SUPPORTER_DLC, SteamTransportError, set_steam_app_env, steam_interfaces_ready};

pub fn selftest(app_id: u32) -> Result<String, SteamTransportError> {
    set_steam_app_env(app_id);
    let client =
        Client::init_app(app_id).map_err(|e| SteamTransportError::Init(e.to_string()))?;
    // The same check the transport runs: a withheld interface is reported here instead of
    // crashing inside steam_api when the wrappers below touch it.
    if let Err(iface) = steam_interfaces_ready() {
        return Ok(format!("interfaces: MISSING {iface}\n"));
    }
    let utils = client.networking_utils();
    utils.init_relay_network_access();

    let mut report = format!(
        "steam id:   {}\npersona:    {}\n",
        client.user().steam_id().raw(),
        client.friends().name()
    );
    if let Some(apps) = Apps::find() {
        report += &format!(
            "apps:       ISteamApps v{:03}{}; beta {}; build {}; supporter dlc {}: owned {}, installed {}; halloween dlc {}: owned {}, installed {}; neon dlc {}: owned {}, installed {}; winter dlc {}: owned {}, installed {}\n",
            apps.version,
            if apps.fallback() { " (009 withheld, 008 fallback)" } else { "" },
            apps.current_beta_name().unwrap_or_else(|| "none".into()),
            apps.app_build_id(),
            SUPPORTER_DLC,
            apps.is_subscribed_app(SUPPORTER_DLC),
            apps.is_dlc_installed(SUPPORTER_DLC),
            HALLOWEEN_DLC,
            apps.is_subscribed_app(HALLOWEEN_DLC),
            apps.is_dlc_installed(HALLOWEEN_DLC),
            NEON_DLC,
            apps.is_subscribed_app(NEON_DLC),
            apps.is_dlc_installed(NEON_DLC),
            WINTER_DLC,
            apps.is_subscribed_app(WINTER_DLC),
            apps.is_dlc_installed(WINTER_DLC),
        );
    }
    for _ in 0..60 {
        client.run_callbacks();
        if utils.relay_network_status().is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    report += &format!("relay:      {:?}\n", utils.relay_network_status());
    Ok(report)
}
