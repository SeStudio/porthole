use std::ffi::OsString;
use std::fs;
use std::io::{self, BufRead};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const PRESERVE: &str = include_str!("../../../../packaging/windows-preserve.ps1");
const MARKER: &str = ".porthole-installer";

const UPDATE: &str = include_str!("../../../../packaging/windows-update.ps1");

fn installation() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if !matches!(
        exe.file_name()?.to_str()?,
        "porthole.exe" | "porthole-gnu.exe"
    ) {
        return None;
    }
    if dir.join(".fingerprint").is_dir() {
        #[cfg(debug_assertions)]
        if let Some(package) = std::env::var_os("PORTHOLE_TEST_UPDATE").map(PathBuf::from)
            && package.is_file()
            && package
                .file_name()?
                .to_str()?
                .ends_with("-windows-x86_64.zip")
        {
            let dirs = directories::ProjectDirs::from("", "", "porthole")?;
            return Some(dirs.cache_dir().join("update-test").join("porthole.exe"));
        }
        return None;
    }
    match fs::read_to_string(dir.join(MARKER)) {
        Ok(marker) if marker.trim() == "org.sestudio.porthole" => (),
        Err(e)
            if e.kind() == io::ErrorKind::NotFound
                && [
                    "porthole.exe",
                    "porthole-gnu.exe",
                    "steam_api64.dll",
                    "LICENSE-ASSETS",
                ]
                .iter()
                .all(|file| dir.join(file).is_file()) =>
        {
            ()
        }
        _ => return None,
    };
    Some(exe)
}

// ProcessStartInfo on Windows PowerShell takes one command line. Backslashes before
// quotes (and before the closing quote) must be doubled for the Windows argv parser.
fn restart_args(args: impl Iterator<Item = OsString>) -> OsString {
    let mut line = Vec::new();
    for arg in args {
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        line.push(b'"' as u16);
        let mut slashes = 0;
        for c in arg.encode_wide() {
            if c == b'\\' as u16 {
                slashes += 1;
                continue;
            }
            if c == b'"' as u16 {
                slashes = slashes * 2 + 1;
            }
            line.extend(std::iter::repeat_n(b'\\' as u16, slashes));
            slashes = 0;
            line.push(c);
        }
        line.extend(std::iter::repeat_n(b'\\' as u16, slashes * 2));
        line.push(b'"' as u16);
    }
    OsString::from_wide(&line)
}

pub(super) fn can_install() -> bool {
    installation().is_some()
}

pub(super) fn install(path: &Path, version: &str) -> io::Result<()> {
    let exe =
        installation().ok_or_else(|| io::Error::other("Unrecognized Windows installation"))?;
    if path.file_name().and_then(|name| name.to_str())
        != Some(&format!("porthole-{version}-windows-x86_64.zip"))
    {
        return Err(io::Error::other("Unexpected Windows update package"));
    }
    let stage = tempfile::Builder::new()
        .prefix("porthole-update-")
        .tempdir()?;
    let setup = stage.path().join("release.zip");
    fs::write(stage.path().join("preserve.ps1"), PRESERVE)?;
    fs::copy(path, &setup)?;
    let system =
        std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot is missing"))?;
    let mut child =
        Command::new(Path::new(&system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "RemoteSigned",
                "-Command",
                UPDATE,
            ])
            .env_remove("PORTHOLE_TEST_UPDATE")
            .env("PORTHOLE_UPDATE_CWD", std::env::current_dir()?)
            .env(
                "PORTHOLE_UPDATE_ARGS",
                restart_args(std::env::args_os().skip(1)),
            )
            .env("PORTHOLE_UPDATE_ORIGINAL", std::env::current_exe()?)
            .env("PORTHOLE_UPDATE_APP", exe)
            .env("PORTHOLE_UPDATE_SETUP", setup)
            .env("PORTHOLE_UPDATE_PARENT", std::process::id().to_string())
            .env("PORTHOLE_UPDATE_VERSION", version)
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .current_dir(std::env::temp_dir())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
    let mut reply = String::new();
    io::BufReader::new(child.stdout.take().unwrap()).read_line(&mut reply)?;
    if reply.trim_end() != "ready" {
        let _ = child.wait();
        let message = reply.trim();
        return Err(io::Error::other(if message.is_empty() {
            "Could not start Windows update"
        } else {
            message
        }));
    }
    let _ = stage.keep();
    Ok(())
}
