use porthole_steam::transport::{DEFAULT_APP_ID, SUPPORTER_DLC, set_steam_app_env};
use steamworks::{AppId, Client};

fn main() {
    set_steam_app_env(DEFAULT_APP_ID);

    let client = match Client::init_app(DEFAULT_APP_ID) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("steam init failed (is the Steam client running?): {e}");
            std::process::exit(1);
        }
    };

    let apps = client.apps();
    let dlc = AppId(SUPPORTER_DLC);

    let owned = apps.is_subscribed_app(dlc);
    let installed = apps.is_dlc_installed(dlc);

    println!("account: {}", client.user().steam_id().raw());
    println!("dlc {SUPPORTER_DLC}: owned={owned} installed={installed}");
    println!(
        "{}",
        if owned || installed {
            "=> you OWN this DLC"
        } else {
            "=> you do NOT own this DLC"
        }
    );
}
