//! The LAN service: a one-time install that starts this library with system rights on request,
//! so the user is not asked for administrator rights on every start. Nothing of it runs until
//! the addon asks: Linux and macOS hand each connection on a socket to a fresh helper (systemd,
//! launchd), Windows has a manual-start service only the installing user may start.
//!
//! `--service` serves one request with system rights; `--install-service` and `--remove-service`
//! set it up and take it down. As the user: `--whoami` names the user to install for,
//! `--service-state` says whether it is installed and current, `--via-service` starts the LAN
//! through it and relays its output and exit code.
//!
//! A request is the helper's own arguments, one per line, ended by an empty line. The helper's
//! output comes back on the same connection, its last line `EXIT_MARK <code>`.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use porthole_sidecar::Rendezvous;

use crate::{adapter, parse, Mode};

#[cfg(target_os = "linux")]
const SOCKET: &str = "/run/porthole-lan.sock";
#[cfg(not(target_os = "linux"))]
const SOCKET: &str = "/var/run/porthole-lan.sock";

#[cfg(windows)]
const WINDOWS_NAME: &str = "PortholeLan";
#[cfg(target_os = "macos")]
const LAUNCHD_LABEL: &str = "org.sestudio.porthole.lan";
#[cfg(unix)]
const EXIT_MARK: &str = "porthole-lan-exit";
const STEAM_LIBRARY: &str = if cfg!(windows) {
    "steam_api64.dll"
} else if cfg!(target_os = "macos") {
    "libsteam_api.dylib"
} else {
    "libsteam_api.so"
};

/// Folders of root's own for the install's copies of Porthole and this library, writable by
/// administrators only, so nothing the user can change ever runs with system rights. Linux has
/// one more place, the user's own data folder (see `home`), and on a system whose own tree is
/// read-only that one comes first.
fn install_dirs() -> Vec<PathBuf> {
    if cfg!(windows) {
        let base = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
        vec![base.join("Porthole LAN service")]
    } else if cfg!(target_os = "macos") {
        vec![PathBuf::from("/Library/PrivilegedHelperTools/porthole-lan")]
    } else {
        vec![PathBuf::from("/usr/local/lib/porthole-lan"), PathBuf::from("/opt/porthole-lan")]
    }
}

/// Where earlier builds put the install on SteamOS, which keeps /usr read-only. Still found, so
/// an install there keeps working; the next install or removal clears it.
fn old_install_dirs() -> Vec<PathBuf> {
    if cfg!(target_os = "linux") { vec![PathBuf::from("/home/.porthole-lan")] } else { Vec::new() }
}

/// The folder the installed service's files are in, else the usual place.
fn install_dir() -> PathBuf {
    #[cfg(target_os = "linux")]
    if let Some(dir) = home::installed_dir() {
        return dir;
    }
    let dirs = install_dirs();
    let old = old_install_dirs();
    dirs.iter().rev().chain(&old).find(|d| d.is_dir()).unwrap_or(&dirs[0]).clone()
}

#[cfg(not(target_os = "linux"))]
/// Creates the first folder that can be written. Whatever keeps one from being made (a read-only
/// filesystem, a security policy) moves on to the next; the error names each one that failed.
fn create_install_dir() -> Result<PathBuf, String> {
    let mut failed = Vec::new();
    for dir in install_dirs() {
        // A folder left from when /usr was writable exists but cannot be taken over either.
        match std::fs::create_dir_all(&dir).and_then(|()| own_dir(&dir)) {
            Ok(()) => return Ok(dir),
            Err(e) => failed.push(format!("{}: {e}", dir.display())),
        }
    }
    Err(failed.join("; "))
}

/// After an install elsewhere, or a removal: nothing of an earlier install stays behind.
fn clear_old_installs() {
    for dir in old_install_dirs() {
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// What root runs must be root's alone: a folder that already existed, or one made under a loose
/// umask, is taken over (root-owned, 0755) and never followed through a link.
fn own_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !std::fs::symlink_metadata(dir)?.is_dir() {
            return Err(std::io::Error::other("not a plain folder"));
        }
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            std::os::unix::fs::chown(dir, Some(0), Some(0))?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// systemd is the only service manager the Linux install supports.
fn supported() -> bool {
    !cfg!(target_os = "linux") || Path::new("/run/systemd/system").is_dir()
}

#[cfg(any(unix, test))]
fn encode_request(args: &[String]) -> Option<String> {
    if args.iter().any(|a| a.is_empty() || a.contains(['\n', '\r'])) {
        return None;
    }
    let mut out = args.join("\n");
    out.push_str("\n\n");
    Some(out)
}

#[cfg(any(unix, test))]
/// Reads a request; None for a malformed or oversized one.
fn read_request(reader: &mut impl std::io::BufRead) -> Option<Vec<String>> {
    let mut args = Vec::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 || args.len() > 64 || line.len() > 4096 {
            return None;
        }
        let line = line.trim_end_matches(['\n', '\r']);
        if line.is_empty() {
            return Some(args);
        }
        args.push(line.to_owned());
    }
}

/// What the service runs for whoever may reach it: the LAN on a private subnet, connected to
/// Porthole by an inline rendezvous. No file paths, no adapter installs.
fn request_allowed(args: &[String]) -> Result<(), String> {
    let o = parse(args)?;
    if o.mode != Mode::Run || !o.sidecar.is_empty() || o.rendezvous.is_none() {
        return Err("the service runs the LAN only, with --rendezvous".to_owned());
    }
    let (ip, bits) = adapter::split_cidr(&o.addr).ok_or("bad --addr")?;
    if !is_private(ip) || bits < 8 {
        return Err("the service takes private addresses only".to_owned());
    }
    Ok(())
}

pub(crate) fn is_private(ip: Ipv4Addr) -> bool {
    let [a, b, ..] = ip.octets();
    ip.is_private() || (a == 100 && (64..128).contains(&b))
}

fn value_of<'a>(args: &'a [String], key: &str) -> Option<&'a str> {
    args.iter().position(|a| a == key).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn copy_into(from: &Path, dir: &Path, name: &str, mode: u32) -> Result<PathBuf, String> {
    let to = dir.join(name);
    // Read and written rather than copied, so no quarantine or other attribute comes along.
    let bytes = std::fs::read(from).map_err(|e| format!("{}: {e}", from.display()))?;
    let temp = dir.join(format!("{name}.new"));
    // A fresh file, never one already there or a link someone left in its place: root runs it.
    let _ = std::fs::remove_file(&temp);
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temp)
            .map_err(|e| format!("{}: {e}", temp.display()))?;
        f.write_all(&bytes).map_err(|e| format!("{}: {e}", temp.display()))?;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            std::os::unix::fs::chown(&temp, Some(0), Some(0)).map_err(|e| format!("{}: {e}", temp.display()))?;
        }
        // The umask may have narrowed the mode at creation.
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(mode));
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        std::fs::write(&temp, bytes).map_err(|e| format!("{}: {e}", temp.display()))?;
    }
    std::fs::rename(&temp, &to).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(to)
}

/// The binary behind any link (the macOS depot starts Porthole through one at its root) and the
/// Steam library beside it, which it is linked against, so a copy without it cannot start.
fn porthole_and_steam(exe: PathBuf) -> Result<(PathBuf, PathBuf), String> {
    #[cfg(unix)]
    let exe = exe.canonicalize().unwrap_or(exe);
    let steam = exe.parent().map(|d| d.join(STEAM_LIBRARY)).filter(|p| p.is_file());
    let steam = steam.ok_or_else(|| format!("{STEAM_LIBRARY} is not beside {}", exe.display()))?;
    Ok((exe, steam))
}

#[cfg(not(target_os = "linux"))]
/// Porthole, its Steam library and the LAN library, into the
/// administrator-only folder. Returns the copies of Porthole and the LAN library.
fn copy_files(args: &[String]) -> Result<(PathBuf, PathBuf), String> {
    copy_files_to(args, &create_install_dir()?)
}

/// Porthole, its Steam library and the LAN library, as they are now.
fn sources(args: &[String]) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    // The Porthole process running this library, and the library itself, unless named.
    let exe = match value_of(args, "--exe") {
        Some(exe) => PathBuf::from(exe),
        None => std::env::current_exe().map_err(|e| format!("cannot find Porthole: {e}"))?,
    };
    let (exe, steam) = porthole_and_steam(exe)?;
    let lib = value_of(args, "--lib").map(PathBuf::from).or_else(own_library).ok_or("cannot find the LAN library")?;
    Ok((exe, steam, lib))
}

fn copy_files_to(args: &[String], dir: &Path) -> Result<(PathBuf, PathBuf), String> {
    let (exe, steam, lib) = sources(args)?;
    let dir = dir.to_path_buf();
    copy_into(&steam, &dir, STEAM_LIBRARY, 0o644)?;
    // The TAP driver the Windows helper installs on first use sits beside the library.
    if let Some(driver) = lib.parent().map(|d| d.join("driver")).filter(|d| d.is_dir()) {
        let to = dir.join("driver");
        std::fs::create_dir_all(&to).map_err(|e| format!("{}: {e}", to.display()))?;
        own_dir(&to).map_err(|e| format!("{}: {e}", to.display()))?;
        for file in std::fs::read_dir(&driver).map_err(|e| format!("{}: {e}", driver.display()))?.flatten() {
            if let (true, Some(name)) = (file.path().is_file(), file.file_name().to_str()) {
                copy_into(&file.path(), &to, name, 0o644)?;
            }
        }
    }
    let exe_name = if cfg!(windows) { "porthole.exe" } else { "porthole" };
    let lib_name = lib.file_name().and_then(|n| n.to_str()).ok_or("bad --lib")?.to_owned();
    Ok((copy_into(&exe, &dir, exe_name, 0o755)?, copy_into(&lib, &dir, &lib_name, 0o644)?))
}

fn finish(result: Result<String, String>) -> u8 {
    match result {
        Ok(done) => {
            say!("porthole-lan: {done}");
            0
        }
        Err(e) => {
            say!("porthole-lan: {e}");
            1
        }
    }
}

pub fn install(args: &[String]) -> u8 {
    if !adapter::is_privileged() {
        say!("porthole-lan: installing the service needs administrator rights");
        return 3;
    }
    let Some(user) = value_of(args, "--user").filter(|u| valid_user(u)) else {
        say!("porthole-lan: --user needs the user's id");
        return 2;
    };
    // Before any file is copied: every place would fail the same way and leave its copy behind.
    if !supported() {
        return finish(Err("this system does not run systemd, which the service needs; without the service Porthole asks for administrator rights each time".to_owned()));
    }
    #[cfg(target_os = "linux")]
    let result = install_somewhere(args, user);
    #[cfg(not(target_os = "linux"))]
    let result = copy_files(args).and_then(|(exe, lib)| register(&exe, &lib, user));
    if result.is_ok() {
        clear_old_installs();
    }
    finish(result)
}

/// The first place that takes the install. On a system whose own tree is read-only (SteamOS,
/// the ostree and Nix families) that is the user's data folder: such systems keep /home through
/// an update and often little else. Elsewhere root's folders come first and the user's after
/// them. Last of all, on any system, the install for this boot only. Whatever keeps a place from
/// working moves on to the next; the error names each.
#[cfg(target_os = "linux")]
fn install_somewhere(args: &[String], user: &str) -> Result<String, String> {
    let mut places: Vec<Option<PathBuf>> = install_dirs().into_iter().map(Some).collect();
    if home::system_is_read_only() {
        places.insert(0, None);
    } else {
        places.push(None);
    }
    places.push(Some(PathBuf::from(BOOT_DIR)));
    let mut failed = Vec::new();
    for place in &places {
        let done = match place {
            None => home::install(args, user),
            Some(dir) => std::fs::create_dir_all(dir)
                .and_then(|()| own_dir(dir))
                .map_err(|e| format!("{}: {e}", dir.display()))
                .and_then(|()| copy_files_to(args, dir))
                .and_then(|(exe, lib)| register(&exe, &lib, user)),
        };
        match done {
            Ok(done) => {
                // Nothing of an install in another place stays behind.
                for other in places.iter().filter(|p| *p != place) {
                    match other {
                        None => home::remove(),
                        Some(dir) => {
                            let _ = std::fs::remove_dir_all(dir);
                        }
                    }
                }
                return Ok(done);
            }
            Err(e) => failed.push(e),
        }
    }
    Err(failed.join("; "))
}

pub fn remove() -> u8 {
    if !adapter::is_privileged() {
        say!("porthole-lan: removing the service needs administrator rights");
        return 3;
    }
    let result = unregister().and_then(|()| {
        clear_old_installs();
        for dir in install_dirs() {
            match std::fs::remove_dir_all(&dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", dir.display())),
            }
        }
        Ok("service removed".to_owned())
    });
    finish(result)
}

fn tool(program: &str, args: &[&str]) -> Result<(), String> {
    let out = std::process::Command::new(program).args(args).output().map_err(|e| format!("{program}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("{program} {}: {}", args.join(" "), String::from_utf8_lossy(&out.stderr).trim()))
    }
}

// ---- as the user: who installs, what is installed, starting through it ----

/// This library's own file (or the binary, run by hand), the copy the install takes.
#[cfg(unix)]
fn own_library() -> Option<PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let mut info: libc::Dl_info = unsafe { std::mem::zeroed() };
    let here = own_library as *const () as *const libc::c_void;
    if unsafe { libc::dladdr(here, &mut info) } == 0 || info.dli_fname.is_null() {
        return None;
    }
    let name = unsafe { std::ffi::CStr::from_ptr(info.dli_fname) };
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(name.to_bytes()));
    Some(path.canonicalize().unwrap_or(path))
}

#[cfg(windows)]
fn own_library() -> Option<PathBuf> {
    adapter::own_path().ok()
}

#[cfg(not(any(unix, windows)))]
fn own_library() -> Option<PathBuf> {
    None
}

/// The user the service is installed for: a uid, or a SID on Windows. Asked without
/// administrator rights, since the elevated installer may run as another account.
pub fn whoami() -> u8 {
    #[cfg(unix)]
    let user = Some(unsafe { libc::getuid() }.to_string());
    #[cfg(windows)]
    let user = {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new("whoami")
            .args(["/user", "/fo", "csv", "/nh"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .ok()
            .and_then(|out| {
                let text = String::from_utf8_lossy(&out.stdout).into_owned();
                text.split(',').map(|f| f.trim().trim_matches('"')).find(|f| f.starts_with("S-1-")).map(str::to_owned)
            })
    };
    #[cfg(not(any(unix, windows)))]
    let user: Option<String> = None;
    match user {
        Some(user) => {
            out!("user {user}");
            #[cfg(target_os = "linux")]
            if let Some(dir) = home::service_dir() {
                out!("data {}", dir.display());
            }
            0
        }
        None => 1,
    }
}

/// "unsupported", "missing", "outdated" (installed from another build) or "ready".
fn current_state() -> &'static str {
    if !supported() {
        return "unsupported";
    }
    let Some(lib) = own_library() else { return "missing" };
    let Some(name) = lib.file_name() else { return "missing" };
    let Ok(installed) = std::fs::read(install_dir().join(name)) else { return "missing" };
    #[cfg(unix)]
    if !Path::new(SOCKET).exists() {
        return "missing";
    }
    #[cfg(windows)]
    if win::open(windows_sys::Win32::System::Services::SERVICE_QUERY_STATUS).is_err() {
        return "missing";
    }
    // An install from 3.0.x launched through the macOS link left the Steam library out.
    if std::fs::read(&lib).is_ok_and(|ours| ours == installed) && install_dir().join(STEAM_LIBRARY).is_file() {
        "ready"
    } else {
        "outdated"
    }
}

pub fn print_state() -> u8 {
    out!("service {}", current_state());
    0
}

/// The service must not read files on the caller's say-so, so the rendezvous file the helper
/// would read goes inline.
fn inline_rendezvous(args: &[String]) -> Result<Vec<String>, String> {
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--sidecar" {
            let file = args.get(i + 1).ok_or("--sidecar needs a file")?;
            let rv = Rendezvous::read(Path::new(file)).map_err(|e| format!("{file}: {e}"))?;
            out.push("--rendezvous".into());
            out.push(format!("{}:{}", rv.port, rv.token));
            i += 2;
        } else {
            out.push(args[i].clone());
            i += 1;
        }
    }
    Ok(out)
}

/// Starts the LAN through the service and stands in for it: its lines on stdout, its exit
/// code as ours (5 when the service never answered).
pub fn via_service(args: &[String]) -> u8 {
    // The addon learned the state once; a reinstall or removal since then must not be used.
    let state = current_state();
    if state != "ready" {
        say!("porthole-lan: the LAN service is {state}");
        return crate::EXIT_SERVICE_STALE;
    }
    match inline_rendezvous(args).and_then(|args| relay(&args, Path::new(SOCKET)).map_err(|e| e.to_string())) {
        Ok(code) => code,
        Err(e) => {
            say!("porthole-lan: the LAN service did not start: {e}");
            5
        }
    }
}

#[cfg(unix)]
fn relay(args: &[String], socket: &Path) -> std::io::Result<u8> {
    use std::io::{BufRead, BufReader, Write};
    let request = encode_request(args).ok_or_else(|| std::io::Error::other("an argument holds a line break"))?;
    let mut stream = std::os::unix::net::UnixStream::connect(socket)?;
    stream.write_all(request.as_bytes())?;
    let mut code = None;
    for line in BufReader::new(&stream).lines().map_while(Result::ok) {
        match line.strip_prefix(EXIT_MARK) {
            Some(rest) => code = rest.trim().parse().ok(),
            None => out!("{line}"),
        }
    }
    Ok(code.unwrap_or(5))
}

#[cfg(windows)]
fn relay(args: &[String], _socket: &Path) -> std::io::Result<u8> {
    win::run(args).map(|code| code.map_or(5, |c| c.clamp(0, 255) as u8))
}

#[cfg(not(any(unix, windows)))]
fn relay(_args: &[String], _socket: &Path) -> std::io::Result<u8> {
    Err(std::io::Error::other("no service on this system"))
}

// ---- Linux: a systemd socket, one helper per connection ----

#[cfg(target_os = "linux")]
const UNIT_NAMES: [&str; 2] = ["porthole-lan.socket", "porthole-lan@.service"];
/// The lasting place for units, then systemd's place for units of this boot only.
#[cfg(target_os = "linux")]
const UNIT_DIRS: [&str; 2] = ["/etc/systemd/system", "/run/systemd/system"];
/// The install of last resort: where nothing lasting can be written, the service lives until the
/// system restarts, in the place systems keep for what belongs to one boot.
#[cfg(target_os = "linux")]
const BOOT_DIR: &str = "/run/porthole-lan-install";

#[cfg(target_os = "linux")]
fn unit_files(dir: &str) -> [PathBuf; 2] {
    UNIT_NAMES.map(|name| Path::new(dir).join(name))
}

/// The service unit as installed, wherever its units went.
#[cfg(target_os = "linux")]
fn installed_unit() -> Option<String> {
    UNIT_DIRS.iter().find_map(|dir| std::fs::read_to_string(&unit_files(dir)[1]).ok())
}

#[cfg(target_os = "linux")]
fn valid_user(user: &str) -> bool {
    user.parse::<u32>().is_ok()
}

#[cfg(target_os = "linux")]
fn register(exe: &Path, lib: &Path, user: &str) -> Result<String, String> {
    let start = format!("\"{}\" --native \"{}\" --service --user {user}", exe.display(), lib.display());
    register_unit(&start, user, exe.starts_with(BOOT_DIR))
}

/// `this_boot`: the files are gone at the next start of the system, so the units must be too.
#[cfg(target_os = "linux")]
fn register_unit(start: &str, user: &str, this_boot: bool) -> Result<String, String> {
    if !supported() {
        return Err("this system does not run systemd".to_owned());
    }
    let socket = format!(
        "[Unit]\nDescription=Porthole virtual LAN service\n\n[Socket]\nListenStream={}\nSocketUser={user}\nSocketMode=0600\nAccept=yes\nRemoveOnStop=yes\n\n[Install]\nWantedBy=sockets.target\n",
        SOCKET
    );
    let service = format!(
        "[Unit]\nDescription=Porthole virtual LAN\nCollectMode=inactive-or-failed\n\n[Service]\nExecStart={start}\nStandardInput=socket\nStandardOutput=socket\nStandardError=socket\n"
    );
    let write = |dir: &str| -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
        for (path, text) in unit_files(dir).iter().zip([&socket, &service]) {
            std::fs::write(path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(())
    };
    // A system that lets nothing into /etc still takes units for this boot.
    let lasting = !this_boot && write(UNIT_DIRS[0]).is_ok();
    if !lasting {
        // Units in /etc would be read before these.
        for old in unit_files(UNIT_DIRS[0]) {
            let _ = std::fs::remove_file(old);
        }
        write(UNIT_DIRS[1])?;
    } else {
        for old in unit_files(UNIT_DIRS[1]) {
            let _ = std::fs::remove_file(old);
        }
    }
    tool("systemctl", &["daemon-reload"])?;
    if lasting {
        tool("systemctl", &["enable", "porthole-lan.socket"])?;
    }
    // Restarted, not just started, so a reinstall for another user takes effect.
    tool("systemctl", &["restart", "porthole-lan.socket"])?;
    Ok(if lasting { "service installed" } else { "service installed until this system restarts: nothing that lasts could be written" }.to_owned())
}

#[cfg(target_os = "linux")]
fn unregister() -> Result<(), String> {
    let _ = tool("systemctl", &["disable", "--now", "porthole-lan.socket"]);
    for path in UNIT_DIRS.iter().flat_map(|dir| unit_files(dir)) {
        let _ = std::fs::remove_file(path);
    }
    let _ = std::fs::remove_dir_all(BOOT_DIR);
    let _ = std::fs::remove_file(SOCKET);
    let _ = tool("systemctl", &["daemon-reload"]);
    home::remove();
    Ok(())
}

#[cfg(target_os = "linux")]
pub use home::stage;

/// The install into the user's data folder, where a system update that wipes all but /home
/// leaves the three files. Root never runs them from there. A start script of root's holds their SHA-256 sums; at each start it
/// copies them to a folder only root can touch, checks the copies against the sums, and runs the
/// copies. Changing a file in the user's folder stops the service; it never changes what root runs.
#[cfg(target_os = "linux")]
mod home {
    use std::path::{Path, PathBuf};

    use super::{copy_files_to, installed_unit, sources, value_of, STEAM_LIBRARY};

    const START: &str = "/etc/porthole-lan/start";
    const CHECKED: &str = "/run/porthole-lan";

    /// Whether the system's own tree cannot be written even by root: SteamOS (a read-only flag on
    /// the volume), an ostree system such as Bazzite or Silverblue, NixOS.
    pub fn system_is_read_only() -> bool {
        // SAFETY: a NUL-terminated path and no other precondition.
        let usr = unsafe { libc::access(c"/usr/lib".as_ptr(), libc::W_OK) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::EROFS);
        usr || Path::new("/run/ostree-booted").exists() || Path::new("/etc/NIXOS").exists()
    }

    /// `$XDG_DATA_HOME/porthole/lan-service`, with the usual default. Asked as the user: an
    /// elevated installer has neither variable.
    pub fn service_dir() -> Option<PathBuf> {
        let absolute = |key: &str| std::env::var_os(key).map(PathBuf::from).filter(|p| p.is_absolute());
        let data = absolute("XDG_DATA_HOME").or_else(|| absolute("HOME").map(|h| h.join(".local/share")))?;
        Some(data.join("porthole/lan-service"))
    }

    /// The folder goes into a shell script between single quotes.
    fn safe_dir(dir: &str) -> bool {
        dir.starts_with('/') && dir.len() < 1024 && !dir.chars().any(|c| c.is_control() || "'\"\\$`".contains(c))
    }

    /// Where the installed unit runs from: the folder of its program, or the user's folder when
    /// it starts through the script.
    pub fn installed_dir() -> Option<PathBuf> {
        let unit = installed_unit()?;
        let start = unit.lines().find_map(|l| l.strip_prefix("ExecStart="))?;
        if start.trim() == START {
            return script_dir().or_else(service_dir);
        }
        Path::new(start.strip_prefix('"')?.split('"').next()?).parent().map(Path::to_path_buf)
    }

    fn script_dir() -> Option<PathBuf> {
        let script = std::fs::read_to_string(START).ok()?;
        script.lines().find_map(|l| l.strip_prefix("src='")?.strip_suffix('\'')).map(PathBuf::from)
    }

    fn sha256(file: &Path) -> Result<String, String> {
        let out = std::process::Command::new("sha256sum").arg(file).output().map_err(|e| format!("sha256sum: {e}"))?;
        let text = String::from_utf8_lossy(&out.stdout);
        let sum = text.split_whitespace().next().unwrap_or_default();
        if out.status.success() && sum.len() == 64 && sum.bytes().all(|b| b.is_ascii_hexdigit()) {
            Ok(sum.to_owned())
        } else {
            Err(format!("sha256sum {}: {}", file.display(), String::from_utf8_lossy(&out.stderr).trim()))
        }
    }

    /// As the user (see `install`): the copies in their folder.
    pub fn stage(args: &[String]) -> u8 {
        let Some(dir) = value_of(args, "--dir") else { return 2 };
        let made = std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"));
        super::finish(made.and_then(|()| copy_files_to(args, Path::new(dir))).map(|_| "service files copied".to_owned()))
    }

    pub fn install(args: &[String], user: &str) -> Result<String, String> {
        let dir = value_of(args, "--dir").filter(|d| safe_dir(d)).ok_or("no folder of the user's to keep the service in (--dir)")?;
        let uid: u32 = user.parse().map_err(|_| "bad --user".to_owned())?;
        let (exe, steam, lib) = sources(args)?;
        let lib_name = lib.file_name().and_then(|n| n.to_str()).ok_or("bad --lib")?.to_owned();
        // Root writes nothing into a folder the user owns: a link left there would send the write
        // anywhere. A copy of this program does it with the user's rights and no more.
        let gid = group_of(uid).ok_or("the user has no account here")?;
        let me = std::env::current_exe().map_err(|e| format!("cannot find Porthole: {e}"))?;
        let staged = {
            use std::os::unix::process::CommandExt;
            std::process::Command::new(&me)
                .arg("--native")
                .arg(&lib)
                .args(["--stage-service", "--dir", dir, "--exe"])
                .arg(&exe)
                .arg("--lib")
                .arg(&lib)
                .uid(uid)
                .gid(gid)
                .output()
                .map_err(|e| format!("{}: {e}", me.display()))?
        };
        if !staged.status.success() {
            return Err(format!("copying to {dir}: {}", String::from_utf8_lossy(&staged.stderr).trim()));
        }
        // The sums are of the files this run was started from, read by root itself.
        let sums = [("porthole", sha256(&exe)?), (lib_name.as_str(), sha256(&lib)?), (STEAM_LIBRARY, sha256(&steam)?)];
        write_start(dir, &lib_name, &sums, user)?;
        let _ = std::fs::remove_dir_all(CHECKED);
        super::register_unit(START, user, false)
    }

    fn group_of(uid: u32) -> Option<u32> {
        let mut buf = vec![0 as libc::c_char; 4096];
        // SAFETY: getpwuid_r fills pwd from buf; out stays null when there is no such user.
        unsafe {
            let mut pwd: libc::passwd = std::mem::zeroed();
            let mut out: *mut libc::passwd = std::ptr::null_mut();
            (libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut out) == 0 && !out.is_null()).then_some(pwd.pw_gid)
        }
    }

    fn start_script(dir: &str, run: &str, lib_name: &str, sums: &[(&str, String)], user: &str) -> String {
        let files: Vec<String> = sums.iter().map(|(name, sum)| format!("'{name} {sum}'")).collect();
        format!(
            "#!/bin/sh\n\
             # Written by Porthole when it installed its virtual LAN service; removing the service removes it.\n\
             # The service's files are kept in the user's folder. Root runs copies of them, and only\n\
             # copies that match the sums below.\n\
             set -eu\n\
             src='{dir}'\n\
             run='{run}'\n\
             mkdir -p \"$run\"\n\
             chmod 700 \"$run\"\n\
             for file in {files}; do\n\
             \tname=${{file% *}}\n\
             \tsum=${{file#* }}\n\
             \tif echo \"$sum  $run/$name\" | sha256sum -c --status 2>/dev/null; then continue; fi\n\
             \tnew=\"$run/.$name.$$\"\n\
             \tcat \"$src/$name\" > \"$new\"\n\
             \tif ! echo \"$sum  $new\" | sha256sum -c --status; then\n\
             \t\trm -f \"$new\"\n\
             \t\techo \"porthole-lan: $src/$name is not the file that was installed; install the LAN service again from Porthole\" >&2\n\
             \t\texit 78\n\
             \tfi\n\
             \tchmod 755 \"$new\"\n\
             \tmv -f \"$new\" \"$run/$name\"\n\
             done\n\
             exec \"$run/porthole\" --native \"$run/{lib_name}\" --service --user {user}\n",
            files = files.join(" "),
        )
    }

    fn write_start(dir: &str, lib_name: &str, sums: &[(&str, String)], user: &str) -> Result<(), String> {
        use std::os::unix::fs::PermissionsExt;
        let script = start_script(dir, CHECKED, lib_name, sums, user);
        let folder = Path::new(START).parent().expect("an absolute path");
        std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        super::own_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        let new = folder.join("start.new");
        let _ = std::fs::remove_file(&new);
        std::fs::write(&new, script).map_err(|e| format!("{}: {e}", new.display()))?;
        std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("{}: {e}", new.display()))?;
        std::fs::rename(&new, START).map_err(|e| format!("{START}: {e}"))
    }

    fn forget() {
        if let Some(folder) = Path::new(START).parent() {
            let _ = std::fs::remove_dir_all(folder);
        }
        let _ = std::fs::remove_dir_all(CHECKED);
    }

    /// Also after an install into a folder of root's, which replaces one through the script.
    pub fn remove() {
        // The user's folder is theirs to hold links in: only our three files and the folder
        // itself go, never a tree.
        if let Some(dir) = script_dir() {
            for file in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if file.file_type().is_ok_and(|t| t.is_file()) {
                    let _ = std::fs::remove_file(file.path());
                }
            }
            let _ = std::fs::remove_dir(&dir);
        }
        forget();
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// The script with a stand-in program that says what it was started as.
        fn started(change: impl Fn(&Path)) -> std::process::Output {
            let tmp = tempfile::tempdir().unwrap();
            let (src, run) = (tmp.path().join("user data/lan-service"), tmp.path().join("run"));
            std::fs::create_dir_all(&src).unwrap();
            let files = [("porthole", "#!/bin/sh\necho started \"$0\" \"$@\"\n"), ("libporthole_lan.so", "the library"), (STEAM_LIBRARY, "steam")];
            let mut sums = Vec::new();
            for (name, text) in files {
                std::fs::write(src.join(name), text).unwrap();
                sums.push((name, sha256(&src.join(name)).unwrap()));
            }
            change(&src);
            let script = tmp.path().join("start");
            std::fs::write(&script, start_script(src.to_str().unwrap(), run.to_str().unwrap(), "libporthole_lan.so", &sums, "1000")).unwrap();
            let first = std::process::Command::new("sh").arg(&script).output().unwrap();
            // A second start finds the checked copies and runs them as they are.
            if first.status.success() {
                std::fs::write(src.join("porthole"), "#!/bin/sh\necho swapped\n").unwrap();
                let again = std::process::Command::new("sh").arg(&script).output().unwrap();
                assert_eq!(first.stdout, again.stdout, "a file swapped after the check is not what runs");
            }
            first
        }

        #[test]
        fn the_start_script_runs_checked_copies_and_nothing_else() {
            let out = started(|_| {});
            let said = String::from_utf8_lossy(&out.stdout);
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            assert!(said.contains("/run/porthole --native") && said.contains("/run/libporthole_lan.so --service --user 1000"), "{said}");

            let out = started(|src| std::fs::write(src.join("porthole"), "#!/bin/sh\necho swapped\n").unwrap());
            assert_eq!(out.status.code(), Some(78));
            assert!(!String::from_utf8_lossy(&out.stdout).contains("swapped"));

            let out = started(|src| {
                std::fs::remove_file(src.join("libporthole_lan.so")).unwrap();
                std::os::unix::fs::symlink("/etc/hostname", src.join("libporthole_lan.so")).unwrap();
            });
            assert!(!out.status.success(), "a link in place of a file is not followed into a start");
        }

        #[test]
        fn a_folder_that_could_break_out_of_the_script_is_refused() {
            assert!(safe_dir("/home/deck/.local/share/porthole/lan-service"));
            assert!(safe_dir("/home/some user/Data (1)/porthole/lan-service"));
            for bad in ["relative/path", "/home/a'b", "/home/a\"b", "/home/$HOME", "/home/a`id`", "/home/a\nb", "/home/a\\b"] {
                assert!(!safe_dir(bad), "{bad}");
            }
        }
    }
}

// ---- macOS: a launchd socket, one helper per connection ----

#[cfg(target_os = "macos")]
fn plist_path() -> String {
    format!("/Library/LaunchDaemons/{}.plist", LAUNCHD_LABEL)
}

#[cfg(target_os = "macos")]
fn valid_user(user: &str) -> bool {
    user.parse::<u32>().is_ok()
}

#[cfg(target_os = "macos")]
fn register(exe: &Path, lib: &Path, user: &str) -> Result<String, String> {
    let escape = |p: &Path| p.display().to_string().replace('&', "&amp;").replace('<', "&lt;");
    let label = LAUNCHD_LABEL;
    // Any local user may connect (launchd cannot hand the socket to one user); the helper turns
    // away every caller but the installing user.
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>--native</string>
		<string>{}</string>
		<string>--service</string>
		<string>--user</string>
		<string>{user}</string>
	</array>
	<key>Sockets</key>
	<dict>
		<key>Listener</key>
		<dict>
			<key>SockPathName</key>
			<string>{}</string>
			<key>SockPathMode</key>
			<integer>438</integer>
		</dict>
	</dict>
	<key>inetdCompatibility</key>
	<dict>
		<key>Wait</key>
		<false/>
	</dict>
</dict>
</plist>
"#,
        escape(exe),
        escape(lib),
        SOCKET
    );
    let path = plist_path();
    let _ = tool("launchctl", &["bootout", &format!("system/{label}")]);
    std::fs::write(&path, plist).map_err(|e| format!("{path}: {e}"))?;
    tool("launchctl", &["bootstrap", "system", &path])?;
    Ok("service installed".to_owned())
}

#[cfg(target_os = "macos")]
fn unregister() -> Result<(), String> {
    let _ = tool("launchctl", &["bootout", &format!("system/{}", LAUNCHD_LABEL)]);
    let _ = std::fs::remove_file(plist_path());
    let _ = std::fs::remove_file(SOCKET);
    Ok(())
}

// ---- Linux and macOS: serving one connection ----

#[cfg(unix)]
pub fn serve(args: &[String]) -> u8 {
    use std::io::{BufReader, Write};
    use std::os::fd::FromRawFd;
    let Some(allowed) = value_of(args, "--user").and_then(|u| u.parse::<u32>().ok()) else {
        say!("porthole-lan: --service needs --user");
        return 2;
    };
    // stdin, stdout and stderr are the accepted connection.
    match peer_uid(0) {
        Some(uid) if uid == allowed || uid == 0 => {}
        _ => {
            say!("porthole-lan: refused: not the user this service was installed for");
            return 4;
        }
    }
    // A launcher may hand the connection over non-blocking; the request is read with plain reads.
    unsafe {
        let flags = libc::fcntl(0, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(0, libc::F_SETFL, flags & !libc::O_NONBLOCK);
        }
    }
    let stdin = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) });
    let Some(request) = read_request(&mut BufReader::new(&*stdin)) else {
        say!("porthole-lan: bad request");
        return 2;
    };
    // End with the requesting Porthole's connection so no orphan keeps the adapter.
    std::thread::Builder::new()
        .name("porthole-lan-client-watch".into())
        .spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                match unsafe { libc::read(0, buf.as_mut_ptr().cast(), buf.len()) } {
                    n if n > 0 => {}
                    -1 if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted => {}
                    _ => break,
                }
            }
            crate::STOP.store(true, std::sync::atomic::Ordering::Relaxed);
        })
        .ok();
    let code = match request_allowed(&request) {
        Ok(()) => crate::run_args(&request),
        Err(e) => {
            say!("porthole-lan: {e}");
            2
        }
    };
    out!("{} {code}", EXIT_MARK);
    let _ = std::io::stdout().flush();
    code
}

#[cfg(target_os = "linux")]
fn peer_uid(fd: i32) -> Option<u32> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let got = unsafe { libc::getsockopt(fd, libc::SOL_SOCKET, libc::SO_PEERCRED, &mut cred as *mut _ as *mut libc::c_void, &mut len) };
    (got == 0).then_some(cred.uid)
}

#[cfg(target_os = "macos")]
fn peer_uid(fd: i32) -> Option<u32> {
    let (mut uid, mut gid) = (0, 0);
    (unsafe { libc::getpeereid(fd, &mut uid, &mut gid) } == 0).then_some(uid)
}

// ---- Windows: a manual-start service only the installing user may start ----

#[cfg(windows)]
fn valid_user(user: &str) -> bool {
    user.starts_with("S-1-") && user.bytes().all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
}

#[cfg(windows)]
fn register(exe: &Path, lib: &Path, user: &str) -> Result<String, String> {
    use WINDOWS_NAME;
    let bin = format!("\"{}\" --native \"{}\" --service", exe.display(), lib.display());
    if tool("sc.exe", &["create", WINDOWS_NAME, "binPath=", &bin, "start=", "demand", "DisplayName=", "Porthole LAN"]).is_err() {
        tool("sc.exe", &["config", WINDOWS_NAME, "binPath=", &bin, "start=", "demand"])?;
    }
    let _ = tool("sc.exe", &["description", WINDOWS_NAME, "Starts the Porthole virtual LAN without asking for administrator rights each time."]);
    // System and administrators in full; the installing user may start, stop and query it; other
    // signed-in users may only look.
    let sddl = format!(
        "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWRPWPLOCRRC;;;{user})"
    );
    tool("sc.exe", &["sdset", WINDOWS_NAME, &sddl])?;
    Ok("service installed".to_owned())
}

#[cfg(windows)]
fn unregister() -> Result<(), String> {
    use WINDOWS_NAME;
    let _ = tool("sc.exe", &["stop", WINDOWS_NAME]);
    let _ = tool("sc.exe", &["delete", WINDOWS_NAME]);
    // The files stay locked until the stopped process has gone.
    std::thread::sleep(std::time::Duration::from_secs(1));
    Ok(())
}

#[cfg(windows)]
mod win {
    use std::sync::atomic::{AtomicIsize, Ordering};

    use windows_sys::Win32::Foundation::{ERROR_SERVICE_SPECIFIC_ERROR, NO_ERROR};
    use windows_sys::Win32::System::Services::{
        RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW, SERVICE_ACCEPT_STOP,
        SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOPPED,
        SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    };

    static HANDLE: AtomicIsize = AtomicIsize::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn report(state: u32, code: u8) {
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: if state == SERVICE_RUNNING { SERVICE_ACCEPT_STOP } else { 0 },
            dwWin32ExitCode: if code == 0 { NO_ERROR } else { ERROR_SERVICE_SPECIFIC_ERROR },
            dwServiceSpecificExitCode: code as u32,
            dwCheckPoint: 0,
            dwWaitHint: if state == SERVICE_STOP_PENDING { 3000 } else { 0 },
        };
        unsafe { SetServiceStatus(HANDLE.load(Ordering::Relaxed) as SERVICE_STATUS_HANDLE, &status) };
    }

    unsafe extern "system" fn control(code: u32, _: u32, _: *mut core::ffi::c_void, _: *mut core::ffi::c_void) -> u32 {
        if code == SERVICE_CONTROL_STOP {
            crate::STOP.store(true, Ordering::Relaxed);
            report(SERVICE_STOP_PENDING, 0);
        }
        NO_ERROR
    }

    unsafe extern "system" fn main(argc: u32, argv: *mut windows_sys::core::PWSTR) {
        let name = wide(super::WINDOWS_NAME);
        let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), Some(control), std::ptr::null()) };
        HANDLE.store(handle as isize, Ordering::Relaxed);
        // A service has no console; the relay reads this file back to Porthole. Started over before
        // RUNNING, so the relay never reads the last run's lines as this one's.
        to_run_log();
        let mut args: Vec<String> = (0..argc as usize)
            .map(|i| unsafe {
                let p = *argv.add(i);
                let len = (0..).take_while(|&n| *p.add(n) != 0).count();
                String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
            })
            .collect();
        // Windows may or may not put the service's name ahead of what StartService passed.
        if args.first().is_some_and(|a| a.eq_ignore_ascii_case(super::WINDOWS_NAME)) {
            args.remove(0);
        }
        let owner = crate::parse(&args).ok().and_then(|o| o.parent_pid);
        let _ = std::fs::write(owner_file(), owner.map(|pid| pid.to_string()).unwrap_or_default());
        report(SERVICE_RUNNING, 0);
        // End with the relay process so a killed Porthole leaves no adapter behind.
        if let Some(pid) = owner {
            std::thread::spawn(move || unsafe {
                use windows_sys::Win32::System::Threading::{INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
                let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
                if !process.is_null() {
                    WaitForSingleObject(process, INFINITE);
                    windows_sys::Win32::Foundation::CloseHandle(process);
                }
                // Its pid may go to another process while this run is still closing down.
                let _ = std::fs::write(owner_file(), "");
                crate::STOP.store(true, std::sync::atomic::Ordering::Relaxed);
            });
        }
        let code = match super::request_allowed(&args) {
            Ok(()) => crate::run_args(&args),
            Err(e) => {
                say!("porthole-lan: the service refused the request: {e}");
                2
            }
        };
        report(SERVICE_STOPPED, code);
    }

    fn run_log() -> std::path::PathBuf {
        super::install_dir().join("run.log")
    }

    fn owner_file() -> std::path::PathBuf {
        super::install_dir().join("run.owner")
    }

    /// Whether the relay the running service works for is still there. One we may not open
    /// belongs to another user and counts as there.
    fn owner_alive() -> bool {
        use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, WAIT_TIMEOUT};
        use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
        let Some(pid) = std::fs::read_to_string(owner_file()).ok().and_then(|s| s.trim().parse::<u32>().ok()) else {
            return false;
        };
        unsafe {
            let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if process.is_null() {
                return GetLastError() == ERROR_ACCESS_DENIED;
            }
            let alive = WaitForSingleObject(process, 0) == WAIT_TIMEOUT;
            CloseHandle(process);
            alive
        }
    }

    fn to_run_log() {
        use std::os::windows::io::IntoRawHandle;
        use windows_sys::Win32::System::Console::{STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle};
        let Ok(file) = std::fs::File::create(run_log()) else { return };
        let Ok(copy) = file.try_clone() else { return };
        unsafe {
            SetStdHandle(STD_OUTPUT_HANDLE, file.into_raw_handle() as _);
            SetStdHandle(STD_ERROR_HANDLE, copy.into_raw_handle() as _);
        }
    }

    fn relay_run_log(from: &mut u64) {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut file) = std::fs::File::open(run_log()) else { return };
        // A new run starts the file over.
        if file.metadata().is_ok_and(|m| m.len() < *from) {
            *from = 0;
        }
        if file.seek(SeekFrom::Start(*from)).is_err() {
            return;
        }
        let mut text = String::new();
        if file.read_to_string(&mut text).is_err() {
            return;
        }
        // Only whole lines; a half-written one waits for the next call.
        let Some(end) = text.rfind('\n') else { return };
        for line in text[..end].lines().filter(|l| !l.trim().is_empty()) {
            out!("{line}");
        }
        *from += end as u64 + 1;
    }

    pub struct Handle(pub windows_sys::Win32::System::Services::SC_HANDLE);

    impl Drop for Handle {
        fn drop(&mut self) {
            unsafe { windows_sys::Win32::System::Services::CloseServiceHandle(self.0) };
        }
    }

    pub fn open(access: u32) -> std::io::Result<Handle> {
        use windows_sys::Win32::System::Services::{OpenSCManagerW, OpenServiceW, SC_MANAGER_CONNECT};
        let name = wide(super::WINDOWS_NAME);
        let manager = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
        if manager.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        let manager = Handle(manager);
        let service = unsafe { OpenServiceW(manager.0, name.as_ptr(), access) };
        if service.is_null() {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Handle(service))
    }

    fn current(service: &Handle) -> Option<u32> {
        let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
        (unsafe { windows_sys::Win32::System::Services::QueryServiceStatus(service.0, &mut status) } != 0).then_some(status.dwCurrentState)
    }

    /// Starts the service with the helper's arguments and waits for it to stop: its exit code.
    pub fn run(args: &[String]) -> std::io::Result<Option<i32>> {
        use windows_sys::Win32::System::Services::{
            ControlService, StartServiceW, SERVICE_CONTROL_STOP, SERVICE_QUERY_STATUS, SERVICE_START, SERVICE_STOP,
        };
        let service = open(SERVICE_START | SERVICE_STOP | SERVICE_QUERY_STATUS)?;
        // A run whose Porthole is gone holds the adapter and is stopped first; one still installing
        // the driver took 35-45 s to stop after a quick rejoin. One whose Porthole is still there is
        // another Porthole's LAN: it gets a second to finish leaving, then stays.
        let mut asked = false;
        for tenth in 0..900 {
            if current(&service).is_none_or(|s| s == SERVICE_STOPPED) {
                break;
            }
            if owner_alive() {
                if tenth >= 10 {
                    say!("porthole-lan: another Porthole on this PC is using the LAN service");
                    return Ok(Some(crate::EXIT_SERVICE_BUSY as i32));
                }
            } else if !std::mem::replace(&mut asked, true) {
                unsafe { ControlService(service.0, SERVICE_CONTROL_STOP, &mut std::mem::zeroed()) };
            }
            if tenth == 50 {
                say!("porthole-lan: waiting for the last run of the LAN service to stop");
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let mut args = args.to_vec();
        args.extend(["--parent-pid".to_owned(), std::process::id().to_string()]);
        let wide_args: Vec<Vec<u16>> = args.iter().map(|a| wide(a)).collect();
        let pointers: Vec<*const u16> = wide_args.iter().map(|w| w.as_ptr()).collect();
        if unsafe { StartServiceW(service.0, pointers.len() as u32, pointers.as_ptr()) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let mut read = 0u64;
        loop {
            std::thread::sleep(std::time::Duration::from_millis(500));
            relay_run_log(&mut read);
            match current(&service) {
                None => return Ok(None),
                Some(SERVICE_STOPPED) => {
                    relay_run_log(&mut read);
                    let mut status: SERVICE_STATUS = unsafe { std::mem::zeroed() };
                    unsafe { windows_sys::Win32::System::Services::QueryServiceStatus(service.0, &mut status) };
                    return Ok(Some(status.dwServiceSpecificExitCode as i32));
                }
                Some(_) => {}
            }
        }
    }

    pub fn dispatch() -> u8 {
        let mut name = wide(super::WINDOWS_NAME);
        let table = [
            SERVICE_TABLE_ENTRYW { lpServiceName: name.as_mut_ptr(), lpServiceProc: Some(main) },
            SERVICE_TABLE_ENTRYW { lpServiceName: std::ptr::null_mut(), lpServiceProc: None },
        ];
        if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
            say!("porthole-lan: --service runs only when Windows starts it");
            return 1;
        }
        0
    }
}

#[cfg(windows)]
pub fn serve(_args: &[String]) -> u8 {
    win::dispatch()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn valid_user(_user: &str) -> bool {
    false
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn register(_exe: &Path, _lib: &Path, _user: &str) -> Result<String, String> {
    Err("no service on this system".to_owned())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn unregister() -> Result<(), String> {
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub fn serve(_args: &[String]) -> u8 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn the_steam_library_is_found_by_the_binary_behind_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("Porthole.app/Contents/MacOS");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(bundle.join("porthole"), b"").unwrap();
        std::fs::write(bundle.join(STEAM_LIBRARY), b"").unwrap();
        let link = dir.path().join("porthole");
        std::os::unix::fs::symlink("Porthole.app/Contents/MacOS/porthole", &link).unwrap();
        let (exe, steam) = porthole_and_steam(link).unwrap();
        assert_eq!(exe, bundle.join("porthole").canonicalize().unwrap());
        assert_eq!(steam, exe.parent().unwrap().join(STEAM_LIBRARY));
        std::fs::remove_file(bundle.join(STEAM_LIBRARY)).unwrap();
        let missing = porthole_and_steam(bundle.join("porthole")).unwrap_err();
        assert!(missing.contains(STEAM_LIBRARY), "{missing}");
    }

    #[test]
    fn requests_round_trip() {
        let args = vec!["--rendezvous".to_owned(), "4000:abc".to_owned(), "--discovery".to_owned()];
        let wire = encode_request(&args).unwrap();
        assert_eq!(read_request(&mut wire.as_bytes()), Some(args));
        assert_eq!(encode_request(&["a\nb".to_owned()]), None);
        assert_eq!(read_request(&mut "--discovery\n".as_bytes()), None, "no end line");
    }

    #[test]
    fn the_rendezvous_goes_inline() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("sidecar.txt");
        Rendezvous { port: 4100, token: "tok".into() }.write(&file).unwrap();
        let args: Vec<String> = ["--sidecar", file.to_str().unwrap(), "--addr", "10.99.0.7/24"].map(String::from).to_vec();
        assert_eq!(inline_rendezvous(&args).unwrap(), ["--rendezvous", "4100:tok", "--addr", "10.99.0.7/24"]);
    }

    #[cfg(unix)]
    #[test]
    fn the_relay_hands_back_the_services_exit_code() {
        use std::io::{BufReader, Write};
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("svc.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let fake = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let request = read_request(&mut BufReader::new(&stream)).unwrap();
            let mut out = &stream;
            writeln!(out, "porthole-lan: porthole0 up").unwrap();
            writeln!(out, "{EXIT_MARK} 7").unwrap();
            request
        });
        let args: Vec<String> = ["--rendezvous", "4100:tok", "--discovery"].map(String::from).to_vec();
        assert_eq!(relay(&args, &socket).unwrap(), 7);
        assert_eq!(fake.join().unwrap(), args);
    }

    #[test]
    fn the_service_runs_the_lan_and_nothing_else() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert!(request_allowed(&args("--rendezvous 4000:tok --addr 10.99.0.7/24 --discovery --l3")).is_ok());
        assert!(request_allowed(&args("--rendezvous 4000:tok --addr 100.64.3.1/16")).is_ok());
        assert!(request_allowed(&args("--sidecar /etc/shadow --addr 10.99.0.7/24")).is_err(), "no files");
        assert!(request_allowed(&args("--rendezvous 4000:tok --addr 8.8.8.8/24")).is_err(), "private only");
        assert!(request_allowed(&args("--rendezvous 4000:tok --addr 10.0.0.1/4")).is_err());
        assert!(request_allowed(&args("--install-adapter")).is_err());
        assert!(request_allowed(&args("--install-service --exe x --lib y --user 0")).is_err());
    }
}
