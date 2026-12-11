// No console window on Windows: started elevated in the background, reports through the socket.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    ExitCode::from(porthole_lan::run_args(&args))
}
