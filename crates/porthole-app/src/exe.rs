//! Porthole's own path, for starting helpers of its own.

use std::path::{Path, PathBuf};

/// Both Linux executables share the files at the launcher's root.
pub fn shared_dir(bin_dir: &Path) -> &Path {
    if cfg!(target_os = "linux") && matches!(bin_dir.file_name().and_then(|s| s.to_str()), Some("linux-x86_64" | "linux-aarch64")) {
        if let Some(root) = bin_dir.parent().filter(|p| p.join("porthole").is_file()) {
            return root;
        }
    }
    bin_dir
}

/// The binary itself, never a link to it: macOS reports the path a launch came through, and the
/// macOS depot starts Porthole through a link at its root, away from the bundle's files.
/// Linux names a binary replaced while it runs (an update, a rebuild) "<path> (deleted)"; the
/// new file at the plain path is the one to start.
pub fn own_exe() -> std::io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let exe = if exe.exists() {
        exe
    } else {
        let shown = exe.to_string_lossy();
        match shown.strip_suffix(" (deleted)").map(PathBuf::from) {
            Some(fresh) if fresh.exists() => fresh,
            _ => return Ok(exe),
        }
    };
    // Windows would turn it into a \\?\ path, which some tools it is handed to refuse.
    if cfg!(unix) {
        return Ok(exe.canonicalize().unwrap_or(exe));
    }
    Ok(exe)
}
