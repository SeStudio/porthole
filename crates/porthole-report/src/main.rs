// Windowed (not console) subsystem app, so no console flashes when porthole spawns it. All logic
// lives in the porthole-report library, shared with porthole's own `--crash-report <log>` path.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;

fn main() {
    // So --send-only output shows when run from a terminal; a no-op when spawned with no console.
    #[cfg(windows)]
    porthole_report::attach_parent_console();

    let mut args = std::env::args().skip(1);
    let first = args.next().unwrap_or_default();

    if first == "--send-only" {
        let Some(path) = args.next().map(PathBuf::from) else { std::process::exit(2) };
        match porthole_report::send_only(&path) {
            Ok(()) => println!("sent"),
            Err(e) => {
                eprintln!("send failed: {e}");
                std::process::exit(1);
            }
        }
        return;
    }

    #[cfg(target_os = "linux")]
    if first == "--clipboard-hold" {
        if let Some(path) = args.next() {
            porthole_report::clipboard_hold(&PathBuf::from(path));
        }
        return;
    }

    let log_path = PathBuf::from(first);
    if log_path.is_file() {
        porthole_report::report(&log_path);
    }
}
