//! A polkit authentication agent for Porthole's own pkexec runs, for sessions with no agent of their
//! own (SteamOS Game Mode, bare window managers). It is registered for this process only, so polkit
//! sends it nothing but requests from our own pkexec. A user PAM passes without a password goes
//! straight through; otherwise the password comes from the elevation card, and polkit's helper
//! checks it, as with any desktop's own password window.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

use zbus::zvariant::{OwnedValue, Value};

const AUTHORITY: &str = "org.freedesktop.PolicyKit1";
const AUTHORITY_PATH: &str = "/org/freedesktop/PolicyKit1/Authority";
const AUTHORITY_IFACE: &str = "org.freedesktop.PolicyKit1.Authority";
const AGENT_PATH: &str = "/org/sestudio/porthole/PolkitAgent";
const HELPER_SOCKET: &str = "/run/polkit/agent-helper.socket";
const HELPERS: [&str; 3] = [
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
    "/usr/lib/policykit-1/polkit-agent-helper-1",
];
const HELPER_TIMEOUT: Duration = Duration::from_secs(30);
/// Wrong passwords before the request is given up, as desktop agents allow.
const TRIES: usize = 3;

/// What `run_for` writes on stderr for the Porthole that started it: a password request (then
/// "0" or "1" for "after a wrong one"), answered on stdin with `+password` or `-`; and a line
/// for its log.
pub const ASK_MARK: &str = "\u{1e}porthole-polkit-ask ";
pub const LOG_MARK: &str = "\u{1e}porthole-log ";

static RELAYED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn note(line: &str) {
    if RELAYED.load(std::sync::atomic::Ordering::Relaxed) {
        eprintln!("{LOG_MARK}{line}");
    } else {
        crate::logbook::line(line);
    }
}

/// `porthole --polkit-run <program> [args]`: pkexec with our agent, in a process on the host.
/// A Porthole inside a Steam Linux Runtime container cannot be the agent itself: polkit asks the
/// agent of pkexec's parent, and neither pkexec nor polkit's helper exist in there.
pub fn run_for(program: String, args: Vec<String>) -> u8 {
    RELAYED.store(true, std::sync::atomic::Ordering::Relaxed);
    let ask = |wrong: bool| -> Option<String> {
        eprintln!("{ASK_MARK}{}", u8::from(wrong));
        let mut answer = String::new();
        std::io::stdin().lock().read_line(&mut answer).ok()?;
        answer.trim_end_matches(['\n', '\r']).strip_prefix('+').map(str::to_owned)
    };
    let _agent = match PolkitAgent::register(program.clone(), Box::new(ask)) {
        Ok(agent) => agent,
        Err(e) => {
            note(&format!("polkit agent: not registered: {e}"));
            eprintln!("porthole: polkit agent unavailable");
            return 127;
        }
    };
    note("polkit agent: registered on the host for a contained Porthole");
    let status = std::process::Command::new("pkexec").arg(&program).args(&args).env_remove("LD_PRELOAD").stdin(std::process::Stdio::null()).status();
    match status {
        Ok(status) => status.code().map_or(1, |c| c.clamp(0, 255) as u8),
        Err(e) => {
            eprintln!("could not start pkexec: {e}");
            127
        }
    }
}

/// Asks the user for the password; `true` after a wrong one. None declines.
pub type Ask = Box<dyn Fn(bool) -> Option<String> + Send + Sync>;

/// Unregisters when dropped.
pub struct PolkitAgent {
    connection: zbus::blocking::Connection,
}

struct Agent {
    inner: std::sync::Arc<Inner>,
}

struct Inner {
    uid: u32,
    user: String,
    /// The program the card shows; a request for anything else is not ours to answer.
    program: String,
    busy: std::sync::atomic::AtomicBool,
    ask: Ask,
}

impl PolkitAgent {
    pub fn register(program: String, ask: Ask) -> zbus::Result<PolkitAgent> {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() };
        let user = user_name(uid).ok_or_else(|| zbus::Error::Failure("no user name".into()))?;
        let builder = match std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS") {
            // The spec's default goes through /var/run, which is not always reachable; /run is the same socket.
            None if std::path::Path::new("/run/dbus/system_bus_socket").exists() => {
                zbus::blocking::connection::Builder::address("unix:path=/run/dbus/system_bus_socket")?
            }
            _ => zbus::blocking::connection::Builder::system()?,
        };
        let connection = builder.serve_at(AGENT_PATH, Agent { inner: std::sync::Arc::new(Inner { uid, user, program, busy: Default::default(), ask }) })?.build()?;
        let options: HashMap<&str, Value> = HashMap::from([("fallback", Value::from(true))]);
        connection.call_method(
            Some(AUTHORITY),
            AUTHORITY_PATH,
            Some(AUTHORITY_IFACE),
            "RegisterAuthenticationAgentWithOptions",
            &(own_process()?, "en_US.UTF-8", AGENT_PATH, options),
        )?;
        Ok(PolkitAgent { connection })
    }
}

impl Drop for PolkitAgent {
    fn drop(&mut self) {
        if let Ok(subject) = own_process() {
            let _ = self.connection.call_method(
                Some(AUTHORITY),
                AUTHORITY_PATH,
                Some(AUTHORITY_IFACE),
                "UnregisterAuthenticationAgent",
                &(subject, AGENT_PATH),
            );
        }
    }
}

enum Session {
    Passed,
    Failed,
    Declined,
}

#[zbus::interface(name = "org.freedesktop.PolicyKit1.AuthenticationAgent")]
impl Agent {
    async fn begin_authentication(
        &self,
        action_id: String,
        _message: String,
        _icon_name: String,
        details: HashMap<String, String>,
        cookie: String,
        identities: Vec<(String, HashMap<String, OwnedValue>)>,
    ) -> zbus::fdo::Result<()> {
        let me = identities.iter().any(|(kind, fields)| {
            kind == "unix-user" && fields.get("uid").and_then(|v| u32::try_from(v).ok()) == Some(self.inner.uid)
        });
        // pkexec is the only action we start; and only ever as ourselves.
        let program = details.get("program").cloned().or_else(|| started_by_us(details.get("polkit.caller-pid")));
        let ours = self.inner.shows(program.as_ref());
        if action_id != "org.freedesktop.policykit.exec" || !me || !ours {
            let kinds: Vec<&str> = identities.iter().map(|(kind, _)| kind.as_str()).collect();
            let mut keys: Vec<&str> = details.keys().map(String::as_str).collect();
            keys.sort_unstable();
            note(&format!(
                "polkit agent: request left unanswered: action {action_id}, as us {me} (identities {kinds:?}), our program {ours} (details {keys:?})"
            ));
            return Err(zbus::fdo::Error::Failed("not ours".into()));
        }
        // One at a time: the card answers for one command.
        if self.inner.busy.swap(true, std::sync::atomic::Ordering::SeqCst) {
            note("polkit agent: request left unanswered: still on an earlier one");
            return Err(zbus::fdo::Error::Failed("busy".into()));
        }
        note("polkit agent: asked to authenticate");
        // The password wait blocks; on its own thread the connection stays free, so unregistering
        // from the UI thread never waits on it.
        let inner = self.inner.clone();
        let (tx, rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let outcome = inner.authenticate(&cookie);
            let _ = tx.send(outcome);
        });
        rx.await.unwrap_or_else(|_| Err(zbus::fdo::Error::Failed("agent stopped".into())))
    }

    async fn cancel_authentication(&self, _cookie: String) {}
}

impl Inner {
    /// pkexec reports the program as an absolute path; the request may name it bare.
    fn shows(&self, program: Option<&String>) -> bool {
        let name = |p: &str| std::path::Path::new(p).file_name().map(|n| n.to_owned());
        // Through a link or a relative path the two spellings differ; the file on disk is the same.
        let same_file = |p: &str| {
            matches!((std::fs::canonicalize(p), std::fs::canonicalize(&self.program)), (Ok(a), Ok(b)) if a == b)
        };
        program.is_some_and(|p| {
            *p == self.program || (!self.program.contains('/') && name(p) == name(&self.program)) || (self.program.contains('/') && same_file(p))
        })
    }

    fn authenticate(&self, cookie: &str) -> zbus::fdo::Result<()> {
        // The helper reports the outcome to polkit itself; ours only decides whether to try again.
        for attempt in 0..TRIES {
            let (outcome, said) = self.session(cookie, attempt > 0);
            let what = match outcome {
                Session::Passed => "passed",
                Session::Failed => "failed",
                Session::Declined => "declined",
            };
            note(&format!("polkit agent: attempt {} {what} (helper: {})", attempt + 1, said.join(" | ")));
            match outcome {
                Session::Passed => return Ok(()),
                Session::Declined => return Err(zbus::fdo::Error::Failed("declined".into())),
                Session::Failed => {}
            }
        }
        Ok(())
    }

    /// One run of polkit's helper. Its prompts and messages are logged; the answers never are.
    fn session(&self, cookie: &str, after_wrong: bool) -> (Session, Vec<String>) {
        if let Ok(socket) = std::os::unix::net::UnixStream::connect(HELPER_SOCKET) {
            let _ = socket.set_read_timeout(Some(HELPER_TIMEOUT));
            let Ok(mut writer) = socket.try_clone() else { return (Session::Failed, vec!["socket".into()]) };
            if writer.write_all(format!("{}\n{cookie}\n", self.user).as_bytes()).is_err() {
                return (Session::Failed, vec!["socket write failed".into()]);
            }
            let (outcome, mut said) = self.converse(BufReader::new(socket), writer, after_wrong);
            said.insert(0, "via socket".into());
            return (outcome, said);
        }
        let Some(helper) = HELPERS.iter().find(|p| std::path::Path::new(p).exists()) else {
            return (Session::Failed, vec!["no helper found".into()]);
        };
        let Ok(mut child) = std::process::Command::new(helper)
            .arg(&self.user)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
        else {
            return (Session::Failed, vec![format!("{helper} did not start")]);
        };
        let mut stdin = child.stdin.take();
        let sent = stdin.as_mut().is_some_and(|s| s.write_all(format!("{cookie}\n").as_bytes()).is_ok());
        let result = match (stdin, child.stdout.take()) {
            (Some(stdin), Some(stdout)) if sent => self.converse(BufReader::new(stdout), stdin, after_wrong),
            _ => (Session::Failed, vec!["cookie not sent".into()]),
        };
        let _ = child.kill();
        let _ = child.wait();
        result
    }

    fn converse(&self, reader: impl BufRead, mut writer: impl Write, after_wrong: bool) -> (Session, Vec<String>) {
        let mut said = Vec::new();
        let mut wrong = after_wrong;
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let line = line.trim_end().to_owned();
            said.push(line.chars().take(120).collect());
            match line.as_str() {
                "SUCCESS" => return (Session::Passed, said),
                "FAILURE" => return (Session::Failed, said),
                l if l.starts_with("PAM_PROMPT_ECHO") => {
                    let Some(password) = (self.ask)(wrong) else { return (Session::Declined, said) };
                    wrong = false;
                    if writer.write_all(format!("{password}\n").as_bytes()).is_err() {
                        break;
                    }
                }
                _ => {}
            }
        }
        (Session::Failed, said)
    }
}

/// The program a pkexec of ours was started for, from its command line: polkit 127 no longer
/// names it in the request, only the pid of the pkexec that asks. None unless that pid is a
/// pkexec this process started.
fn started_by_us(caller: Option<&String>) -> Option<String> {
    let pid: u32 = caller?.parse().ok()?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let parent: u32 = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()?;
    if parent != std::process::id() {
        return None;
    }
    pkexec_program(&std::fs::read(format!("/proc/{pid}/cmdline")).ok()?)
}

/// `pkexec <program> ...` as /proc spells a command line; pkexec's own options are none of ours.
fn pkexec_program(cmdline: &[u8]) -> Option<String> {
    let mut args = cmdline.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned());
    let tool = args.next()?;
    let program = args.next().filter(|a| !a.is_empty() && !a.starts_with('-'))?;
    (std::path::Path::new(&tool).file_name()? == "pkexec").then_some(program)
}

/// polkit's unix-process subject for this process: pid plus its start time from /proc.
fn own_process() -> zbus::Result<(&'static str, HashMap<&'static str, Value<'static>>)> {
    let stat = std::fs::read_to_string("/proc/self/stat").map_err(|e| zbus::Error::Failure(e.to_string()))?;
    // Field 22; the command name in parentheses may hold spaces, so count from after it.
    let start: u64 = stat
        .rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(19))
        .and_then(|v| v.parse().ok())
        .ok_or_else(|| zbus::Error::Failure("no start time".into()))?;
    let pid = std::process::id();
    Ok(("unix-process", HashMap::from([("pid", Value::from(pid)), ("start-time", Value::from(start))])))
}

fn user_name(uid: u32) -> Option<String> {
    let mut buf = vec![0 as libc::c_char; 4096];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut out: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: getpwuid_r fills pwd from buf; out is null on failure.
    let found = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut out) } == 0 && !out.is_null();
    // SAFETY: on success pw_name points into buf, which is still alive.
    found.then(|| unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) }.to_string_lossy().into_owned())
}


#[cfg(test)]
mod tests {
    use super::*;

    fn inner(program: &str) -> Inner {
        Inner { uid: 1000, user: "u".into(), program: program.into(), busy: Default::default(), ask: Box::new(|_| None) }
    }

    #[test]
    fn the_program_is_read_from_a_pkexec_command_line() {
        assert_eq!(pkexec_program(b"pkexec\0/opt/x/helper\0--install\0").as_deref(), Some("/opt/x/helper"));
        assert_eq!(pkexec_program(b"/usr/bin/pkexec\0helper\0").as_deref(), Some("helper"));
        assert_eq!(pkexec_program(b"/usr/bin/pkexec\0--user\0root\0/bin/sh\0"), None, "an option of pkexec's is not a program of ours");
        assert_eq!(pkexec_program(b"sudo\0/opt/x/helper\0"), None);
        assert_eq!(pkexec_program(b"pkexec\0"), None);
        assert_eq!(started_by_us(Some(&"1".to_string())), None, "not a process of ours");
    }

    #[test]
    fn only_the_program_on_the_card_is_answered() {
        let bare = inner("porthole-lan");
        assert!(bare.shows(Some(&"/usr/local/lib/porthole-lan/porthole-lan".to_string())));
        assert!(!bare.shows(Some(&"/bin/sh".to_string())));
        assert!(!bare.shows(None));
        let full = inner("/opt/x/helper");
        assert!(full.shows(Some(&"/opt/x/helper".to_string())));
        assert!(!full.shows(Some(&"/tmp/helper".to_string())), "a full path must match exactly");
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("helper");
        std::fs::write(&real, b"").unwrap();
        std::os::unix::fs::symlink(&real, dir.path().join("link")).unwrap();
        let linked = inner(&dir.path().join("link").to_string_lossy());
        assert!(linked.shows(Some(&real.to_string_lossy().into_owned())), "a link to the same file is the same program");
    }
}
