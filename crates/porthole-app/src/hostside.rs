//! Inside a Steam Linux Runtime container the host's tools, its /run and other programs' open
//! files are out of reach, and setuid programs cannot run. A Flatpak Steam keeps its files and
//! processes apart from the host's as well. Both leave a door: Steam's launcher service and
//! Flatpak's session helper run a command on the host as the same user. Everything that has to
//! see the real system (helpers, elevation, the port scan) starts through here; outside a
//! container it is a plain `Command`.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub enum Kind {
    /// pressure-vessel, the Steam Linux Runtime's container.
    Runtime,
    /// Flatpak Steam, or a runtime container it started: that one is a Flatpak sub-sandbox.
    Flatpak,
}

/// `PORTHOLE_CONTAINER=flatpak` pretends to be in a Flatpak Steam, `flatpak-sealed` one with no
/// way out, `runtime` a Steam Linux Runtime container: for trying the window without one.
const PRETEND: &str = "PORTHOLE_CONTAINER";

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn pretend() -> Option<String> {
    std::env::var(PRETEND).ok().filter(|v| !v.is_empty())
}

pub fn kind() -> Option<Kind> {
    #[cfg(target_os = "linux")]
    {
        static KIND: std::sync::OnceLock<Option<Kind>> = std::sync::OnceLock::new();
        *KIND.get_or_init(|| {
            match pretend().as_deref() {
                Some("flatpak" | "flatpak-sealed") => return Some(Kind::Flatpak),
                Some("runtime") => return Some(Kind::Runtime),
                _ => {}
            }
            let container = std::env::var_os("container");
            if container.as_deref().is_some_and(|c| c == "flatpak") || Path::new("/.flatpak-info").exists() {
                Some(Kind::Flatpak)
            } else if container.as_deref().is_some_and(|c| c == "pressure-vessel") {
                Some(Kind::Runtime)
            } else {
                None
            }
        })
    }
    #[cfg(not(target_os = "linux"))]
    None
}

pub fn contained() -> bool {
    kind().is_some()
}

pub fn standalone_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").as_deref() == Some(std::ffi::OsStr::new("org.sestudio.porthole"))
}

/// What a Flatpak Steam needs once to let us out: Flathub's Steam does not talk to Flatpak's
/// session helper by itself.
pub const FLATPAK_OVERRIDE: &str = "flatpak override --user --talk-name=org.freedesktop.Flatpak com.valvesoftware.Steam";

/// A Flatpak sandbox that turned out to have no way to the host.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn sealed() -> bool {
    #[cfg(target_os = "linux")]
    {
        kind() == Some(Kind::Flatpak) && linux::absent()
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// Whether the host answers, looking for it if nobody has yet: None while that is still open.
/// Blocking for up to a couple of seconds; not for the thread that draws the window.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn reachable() -> Option<bool> {
    #[cfg(target_os = "linux")]
    {
        if kind().is_none() {
            return Some(true);
        }
        linux::route().map(|_| true).or_else(|| linux::absent().then_some(false))
    }
    #[cfg(not(target_os = "linux"))]
    Some(true)
}

/// The host's name for `path`, for a command the user runs there by hand.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn host_name(path: &Path) -> PathBuf {
    #[cfg(target_os = "linux")]
    if kind() == Some(Kind::Flatpak) {
        return linux::host_path(linux::Way::Flatpak, path);
    }
    path.to_path_buf()
}

/// `program` on the host when we are contained and the host answers, else right here.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn command(program: impl AsRef<std::ffi::OsStr>) -> Command {
    rehome(Command::new(program))
}

/// The same command started on the host. Stdio is not carried over: set it on the result.
pub fn rehome(command: Command) -> Command {
    #[cfg(target_os = "linux")]
    if let Some(way) = linux::route() {
        return linux::through(way, &command);
    }
    command
}

/// A tool's path on the host, from PATH and the admin folders a user's PATH may leave out.
pub fn tool_path(name: &str) -> Option<PathBuf> {
    const USUAL: [&str; 8] =
        ["/usr/local/sbin", "/usr/local/bin", "/usr/sbin", "/usr/bin", "/sbin", "/bin", "/run/wrappers/bin", "/run/current-system/sw/bin"];
    let mut dirs: Vec<PathBuf> = if contained() {
        Vec::new()
    } else {
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default()
    };
    dirs.extend(USUAL.iter().map(PathBuf::from));
    #[cfg(target_os = "linux")]
    if kind() == Some(Kind::Flatpak) {
        return linux::host_find(name, &dirs);
    }
    dirs.into_iter().map(|d| d.join(name)).find(|p| has_file(p))
}

/// Whether the host has a file at `path`.
pub fn has_file(path: &Path) -> bool {
    match kind() {
        None => path.is_file(),
        Some(Kind::Runtime) => seen(path).symlink_metadata().is_ok_and(|m| !m.is_dir()),
        #[cfg(target_os = "linux")]
        Some(Kind::Flatpak) => linux::host_has_file(path),
        #[cfg(not(target_os = "linux"))]
        Some(Kind::Flatpak) => false,
    }
}

/// Where a runtime container shows the host's `path`: its /usr and /etc sit under /run/host. A
/// link there counts unread: an absolute one points into the host's tree, not the one we see.
fn seen(path: &Path) -> PathBuf {
    const MOVED: [&str; 6] = ["/usr", "/etc", "/bin", "/sbin", "/lib", "/lib64"];
    if MOVED.iter().any(|root| path.starts_with(root)) {
        return Path::new("/run/host").join(path.strip_prefix("/").unwrap_or(path));
    }
    path.to_path_buf()
}

/// For the log's header. Whether the host can be reached is logged when first needed: asking
/// here would hold up the start.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn describe() -> Option<&'static str> {
    match kind()? {
        Kind::Runtime => Some("Steam Linux Runtime container"),
        Kind::Flatpak => Some("Flatpak sandbox"),
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::ffi::{OsStr, OsString};
    use std::hash::Hash;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use super::Kind;

    const CLIENT: &str = "steam-runtime-launch-client";
    const SPAWN: &str = "flatpak-spawn";
    /// Steam's service is not up for the first moments after Steam starts. Flatpak's helper is
    /// started on demand, so a sandbox that cannot talk to it is known much sooner.
    const SETTLE: Duration = Duration::from_secs(20);
    const SETTLE_FLATPAK: Duration = Duration::from_secs(5);
    const RETRY: Duration = Duration::from_secs(1);
    const PROBE: Duration = Duration::from_secs(2);
    /// What a helper started right here would have inherited from us. The rest of its environment
    /// is the host side's own: ours carries the container's library paths.
    const CARRIED: [&str; 5] = ["HOME", "LANG", "LANGUAGE", "SteamAppId", "SteamGameId"];
    const CARRIED_LIKE: [&str; 3] = ["XDG_*_HOME", "LC_*", "PORTHOLE_*"];
    /// A file lookup on the host is a process; what it said is kept this long.
    const REMEMBER: Duration = Duration::from_secs(30);

    #[derive(Clone, Copy)]
    pub enum Way {
        /// The launch client's option that names Steam's service.
        Launcher(&'static str),
        Flatpak,
    }

    enum Route {
        Unknown { started: Instant, tried: Option<Instant> },
        Found(Way),
        Absent,
    }

    static ROUTE: Mutex<Option<Route>> = Mutex::new(None);

    pub fn route() -> Option<Way> {
        let kind = super::kind()?;
        let mut state = ROUTE.lock().unwrap_or_else(|e| e.into_inner());
        let route = state.get_or_insert_with(|| Route::Unknown { started: Instant::now(), tried: None });
        match route {
            Route::Found(way) => return Some(*way),
            Route::Absent => return None,
            Route::Unknown { tried: Some(at), .. } if at.elapsed() < RETRY => return None,
            Route::Unknown { .. } => {}
        }
        let Route::Unknown { started, .. } = *route else { return None };
        let started = if super::pretend().as_deref() == Some("flatpak-sealed") { started.checked_sub(SETTLE).unwrap_or(started) } else { started };
        let found = match kind {
            Kind::Flatpak if super::pretend().as_deref() == Some("flatpak-sealed") => None,
            Kind::Flatpak => bounded(&mut through(Way::Flatpak, &Command::new("true"))).is_some_and(|out| out.status.success()).then_some(Way::Flatpak),
            Kind::Runtime => named()
                .into_iter()
                .chain(listed())
                .chain(std::iter::once_with(|| "--host".to_owned()))
                .find(|s| answers(s))
                .map(|s| Way::Launcher(s.leak())),
        };
        if let Some(way) = found {
            let door = match way {
                Way::Launcher(service) => format!("Steam's launcher ({service})"),
                Way::Flatpak => "Flatpak's session helper".to_owned(),
            };
            crate::logbook::line(&format!("container: host reached through {door}"));
            *route = Route::Found(way);
            return Some(way);
        }
        let settle = match kind {
            Kind::Flatpak => SETTLE_FLATPAK,
            Kind::Runtime => SETTLE,
        };
        if started.elapsed() > settle {
            let hint = match kind {
                Kind::Flatpak if super::standalone_flatpak() => "; use the portable Linux build for host tools".to_owned(),
                Kind::Flatpak => format!(
                    "; `{}` and a Steam restart give the Flatpak Steam sandbox the right to start programs outside it, which lowers its security",
                    super::FLATPAK_OVERRIDE
                ),
                Kind::Runtime => String::new(),
            };
            crate::logbook::line(&format!("container: the host does not answer, its tools stay out of reach{hint}"));
            eprintln!("porthole: the host does not answer from this container{hint}");
            *route = Route::Absent;
        } else {
            *route = Route::Unknown { started, tried: Some(Instant::now()) };
        }
        None
    }

    /// Whether the host was looked for and not found. Never looks itself.
    pub fn absent() -> bool {
        matches!(ROUTE.lock().unwrap_or_else(|e| e.into_inner()).as_ref(), Some(Route::Absent))
    }

    fn client() -> Command {
        let mut command = Command::new(CLIENT);
        // Steam's overlay hooks whatever it is loaded into and writes on its stderr.
        command.env_remove("LD_PRELOAD");
        command
    }

    /// Steam names its service to the games it starts.
    fn named() -> Option<String> {
        std::env::var_os("SRT_LAUNCHER_SERVICE_ALONGSIDE_STEAM").map(|_| "--alongside-steam".to_owned())
    }

    /// A container started by hand has to look the service up, which takes a moment.
    fn listed() -> impl Iterator<Item = String> {
        let mut found = None;
        std::iter::from_fn(move || {
            found
                .get_or_insert_with(|| {
                    let out = bounded(client().arg("--list")).map(|o| o.stdout).unwrap_or_default();
                    let listed = String::from_utf8_lossy(&out);
                    let names: Vec<String> =
                        listed.lines().map(str::trim).filter(|l| l.starts_with("--bus-name=") && l.contains("LaunchAlongsideSteam")).map(str::to_owned).collect();
                    names.into_iter()
                })
                .next()
        })
    }

    fn answers(service: &str) -> bool {
        bounded(client().args([service, "--", "true"])).is_some_and(|out| out.status.success())
    }

    /// Bounded: this can run on the thread that draws the window.
    fn bounded(command: &mut Command) -> Option<std::process::Output> {
        let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let asked = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(_)) => return child.wait_with_output().ok(),
                Ok(None) if asked.elapsed() < PROBE => std::thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    pub fn through(way: Way, command: &Command) -> Command {
        let mut out = match way {
            Way::Launcher(service) => {
                let mut out = client();
                out.arg(service);
                out.args(CARRIED.iter().map(|name| format!("--pass-env={name}")));
                out.args(CARRIED_LIKE.iter().map(|names| format!("--pass-env-matching={names}")));
                out.arg("--unset-env=LD_PRELOAD");
                out
            }
            Way::Flatpak => {
                let mut out = Command::new(SPAWN);
                // The command ends with its client, as one through Steam's launcher does.
                out.args(["--watch-bus", "--host"]);
                for (name, value) in std::env::vars_os().filter(|(name, _)| carried(name)) {
                    out.arg(format!("--env={}={}", name.to_string_lossy(), host_arg(way, &value).to_string_lossy()));
                }
                out
            }
        };
        // Flatpak's helper starts the command in our working folder, by the name we see; the
        // sandbox's names for its own folders mean nothing to the host.
        let dir = command.get_current_dir().map(Path::to_path_buf).or_else(|| matches!(way, Way::Flatpak).then(|| host_cwd()).flatten());
        if let Some(dir) = dir {
            out.arg(format!("--directory={}", host_path(way, &dir).display()));
        }
        for (name, value) in command.get_envs() {
            let name = name.to_string_lossy();
            out.arg(match value {
                Some(value) => format!("--env={name}={}", host_arg(way, value).to_string_lossy()),
                None => format!("--unset-env={name}"),
            });
        }
        out.arg("--").arg(host_path(way, Path::new(command.get_program())));
        out.args(command.get_args().map(|arg| host_arg(way, arg)));
        out
    }

    /// Our working folder as the host can find it: under the home folder it is either the app's
    /// own (renamed below) or one shared with the host; anywhere else is the runtime's.
    fn host_cwd() -> Option<PathBuf> {
        let cwd = std::env::current_dir().ok()?;
        let home = std::env::var_os("HOME")?;
        Some(if cwd.starts_with(&home) { cwd } else { PathBuf::from("/") })
    }

    fn carried(name: &OsStr) -> bool {
        let Some(name) = name.to_str() else { return false };
        CARRIED.contains(&name)
            || CARRIED_LIKE.iter().any(|pattern| {
                let (head, tail) = pattern.split_once('*').unwrap_or((pattern, ""));
                name.len() >= head.len() + tail.len() && name.starts_with(head) && name.ends_with(tail)
            })
    }

    /// Arguments and variables that are a path get the host's name for it too.
    fn host_arg(way: Way, arg: &OsStr) -> OsString {
        if Path::new(arg).is_absolute() { host_path(way, Path::new(arg)).into_os_string() } else { arg.to_owned() }
    }

    /// The host's name for `path`. Flatpak shows the app's own folder, ~/.var/app/<id>, as the
    /// home folder in here; the host knows it by the long name alone.
    pub fn host_path(way: Way, path: &Path) -> PathBuf {
        if matches!(way, Way::Flatpak)
            && let Some(home) = std::env::var_os("HOME")
            && let Ok(rest) = path.strip_prefix(&home)
            && let Some(instance) = instance_path()
        {
            return persisted(path, rest, instance);
        }
        path.to_path_buf()
    }

    pub(super) fn persisted(path: &Path, rest: &Path, instance: &Path) -> PathBuf {
        use std::os::unix::fs::MetadataExt;
        let same = |a: &Path, b: &Path| match (a.metadata(), b.metadata()) {
            (Ok(a), Ok(b)) => a.dev() == b.dev() && a.ino() == b.ino(),
            _ => false,
        };
        let long = instance.join(rest);
        if !path.starts_with(instance) && same(path, &long) { long } else { path.to_path_buf() }
    }

    /// `instance-path` of /.flatpak-info: the app's folder as the host names it.
    fn instance_path() -> Option<&'static Path> {
        static INSTANCE: OnceLock<Option<PathBuf>> = OnceLock::new();
        INSTANCE
            .get_or_init(|| {
                let info = std::fs::read_to_string("/.flatpak-info").ok()?;
                info.lines().find_map(|l| l.strip_prefix("instance-path=")).map(|p| PathBuf::from(p.trim()))
            })
            .as_deref()
    }

    /// Whether the host has a file at `path`, from a Flatpak sandbox. Its own folders are the
    /// host's too; the rest is asked, once in a while.
    pub fn host_has_file(path: &Path) -> bool {
        static ASKED: Mutex<Option<HashMap<PathBuf, (Instant, bool)>>> = Mutex::new(None);
        if std::env::var_os("HOME").is_some_and(|home| path.starts_with(home)) {
            return path.is_file();
        }
        if Path::new("/run/host/usr").is_dir() {
            return super::seen(path).symlink_metadata().is_ok_and(|m| !m.is_dir());
        }
        remembered(&ASKED, path.to_path_buf(), || {
            let mut test = Command::new("test");
            test.arg("-f").arg(path);
            bounded(&mut through(route()?, &test)).map(|out| out.status.success())
        })
        .unwrap_or(false)
    }

    /// `name` in the first of `dirs` that has it, on the host, in one go.
    pub fn host_find(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
        static FOUND: Mutex<Option<HashMap<String, (Instant, Option<PathBuf>)>>> = Mutex::new(None);
        remembered(&FOUND, name.to_owned(), || {
            let mut sh = Command::new("sh");
            sh.args(["-c", r#"for d; do [ -f "$d/$0" ] && { printf %s "$d/$0"; exit 0; }; done; exit 1"#, name]).args(dirs);
            let out = bounded(&mut through(route()?, &sh))?;
            Some(out.status.success().then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())))
        })
        .flatten()
    }

    /// `ask` answers None when the host could not be asked; that is not kept.
    fn remembered<K: Hash + Eq, V: Clone>(known: &Mutex<Option<HashMap<K, (Instant, V)>>>, key: K, ask: impl FnOnce() -> Option<V>) -> Option<V> {
        let mut known = known.lock().unwrap_or_else(|e| e.into_inner());
        let known = known.get_or_insert_with(HashMap::new);
        if let Some((when, answer)) = known.get(&key)
            && when.elapsed() < REMEMBER
        {
            return Some(answer.clone());
        }
        let answer = ask()?;
        known.insert(key, (Instant::now(), answer.clone()));
        Some(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outside_a_container_nothing_changes() {
        if contained() {
            return;
        }
        let command = command("ip");
        assert_eq!(command.get_program(), "ip");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_command_keeps_its_arguments_folder_and_variables_on_the_way_out() {
        let mut inner = Command::new("/opt/x/helper");
        inner.args(["--install", "two words"]).current_dir("/tmp").env("A", "1").env_remove("B");
        let out = linux::through(linux::Way::Launcher("--alongside-steam"), &inner);
        let args: Vec<String> = out.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(out.get_program(), "steam-runtime-launch-client");
        assert_eq!(
            args,
            [
                "--alongside-steam",
                "--pass-env=HOME",
                "--pass-env=LANG",
                "--pass-env=LANGUAGE",
                "--pass-env=SteamAppId",
                "--pass-env=SteamGameId",
                "--pass-env-matching=XDG_*_HOME",
                "--pass-env-matching=LC_*",
                "--pass-env-matching=PORTHOLE_*",
                "--unset-env=LD_PRELOAD",
                "--directory=/tmp",
                "--env=A=1",
                "--unset-env=B",
                "--",
                "/opt/x/helper",
                "--install",
                "two words"
            ]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_flatpak_command_carries_our_variables_and_ends_with_its_client() {
        let mut inner = Command::new("/opt/x/helper");
        inner.arg("--install").env("A", "1");
        let out = linux::through(linux::Way::Flatpak, &inner);
        let args: Vec<String> = out.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(out.get_program(), "flatpak-spawn");
        assert_eq!(&args[..2], ["--watch-bus", "--host"]);
        let home = std::env::var("HOME").unwrap_or_default();
        assert!(args.contains(&format!("--env=HOME={home}")));
        assert!(args.iter().all(|a| !a.starts_with("--env=PATH=")));
        assert!(args.iter().any(|a| a.starts_with("--directory=/")), "{args:?}");
        assert_eq!(&args[args.len() - 4..], ["--env=A=1", "--", "/opt/x/helper", "--install"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_path_in_a_persisted_folder_gets_its_long_name_only_when_it_is_the_same_file() {
        let root = std::env::temp_dir().join(format!("porthole-hostside-{}", std::process::id()));
        let instance = root.join("instance");
        std::fs::create_dir_all(instance.join("games")).unwrap();
        std::fs::write(instance.join("games/helper"), b"x").unwrap();
        std::fs::write(root.join("elsewhere"), b"y").unwrap();
        let home = root.join("home");
        std::os::unix::fs::symlink(&instance, &home).unwrap();
        let short = home.join("games/helper");
        assert_eq!(linux::persisted(&short, Path::new("games/helper"), &instance), instance.join("games/helper"));
        // Already the long name, or a file the host has where we see it: left alone.
        assert_eq!(linux::persisted(&instance.join("games/helper"), Path::new("games/helper"), &instance), instance.join("games/helper"));
        let other = root.join("elsewhere");
        assert_eq!(linux::persisted(&other, Path::new("elsewhere"), &instance), other);
        let _ = std::fs::remove_dir_all(&root);
    }
}
