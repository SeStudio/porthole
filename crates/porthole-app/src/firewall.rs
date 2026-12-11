//! Porthole-managed firewall rules: explicit, narrowly scoped, reversible, machine-local, never
//! without a user-driven elevation prompt.

use std::io::Write as _;
use std::path::PathBuf;
#[cfg(target_os = "macos")]
use std::process::Command;
use std::time::Duration;

use porthole_core::protocol::PortProto;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Proto {
    Tcp,
    Udp,
    Both,
}

impl Proto {
    fn parts(self) -> &'static [&'static str] {
        match self {
            Proto::Tcp => &["tcp"],
            Proto::Udp => &["udp"],
            Proto::Both => &["tcp", "udp"],
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Proto::Tcp => "tcp",
            Proto::Udp => "udp",
            Proto::Both => "tcp+udp",
        }
    }

    pub fn overlaps(self, other: Proto) -> bool {
        self.parts().iter().any(|p| other.parts().contains(p))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Backend {
    /// The privileged logic lives in an inspectable shipped script, not in the binary.
    Script,
    /// PER-APP, not per-port: allow-listing Porthole unblocks all of its incoming.
    Alf,
}

impl Backend {
    pub fn label(self) -> &'static str {
        match self {
            Backend::Script => "porthole-firewall.sh",
            Backend::Alf => "macOS firewall",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum ScriptBackend {
    #[default]
    Auto,
    Firewalld,
    Nftables,
    Iptables,
}

impl ScriptBackend {
    pub fn label(self) -> &'static str {
        match self {
            ScriptBackend::Auto => "Automatic",
            ScriptBackend::Firewalld => "firewalld",
            ScriptBackend::Nftables => "nftables",
            ScriptBackend::Iptables => "iptables",
        }
    }

    fn arg(self) -> Option<&'static str> {
        match self {
            ScriptBackend::Auto => None,
            ScriptBackend::Firewalld => Some("firewalld"),
            ScriptBackend::Nftables => Some("nft"),
            ScriptBackend::Iptables => Some("iptables"),
        }
    }

    pub fn all() -> [ScriptBackend; 4] {
        [ScriptBackend::Auto, ScriptBackend::Firewalld, ScriptBackend::Nftables, ScriptBackend::Iptables]
    }
}

/// No remove-on-exit: that needed an elevation prompt on every quit.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Rule {
    pub proto: Proto,
    pub port: u16,
    /// None = any source. Defaults to this machine's own address, the tightest useful scope.
    pub subnet: Option<String>,
    /// Insecure, so off by default and clearly labelled.
    #[serde(default)]
    pub all_ports: bool,
    /// Linux only, so removal targets the right firewall with mixed backends.
    #[serde(default)]
    pub via: ScriptBackend,
}

pub fn valid_subnet(s: &str) -> bool {
    // IPv4 only: every backend emits an IPv4 rule, so an IPv6 source would be the wrong family or
    // abort the whole apply. Reject it here until the backends learn ip6 rules.
    let s = s.trim();
    if s.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    match s.split_once('/') {
        Some((ip, pfx)) => {
            ip.parse::<std::net::Ipv4Addr>().is_ok() && pfx.parse::<u8>().is_ok_and(|p| p <= 32)
        }
        None => false,
    }
}

/// Several subnets let one discovery port be allowed from every local interface.
pub fn valid_sources(s: &str) -> bool {
    let mut any = false;
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if !valid_subnet(part) {
            return false;
        }
        any = true;
    }
    any
}

/// A direct argv, never a shell string, so a validated u16/subnet can never be reinterpreted.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct ElevatedCmd {
    pub argv: Vec<String>,
    pub stdin: Option<String>,
}

// ---- persisted state (machine-local) ----

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct State {
    pub backend: Option<Backend>,
    #[serde(default)]
    pub script_backend: ScriptBackend,
    /// Reading the live firewall needs root; a changed boot id means a non-persistent backend may have
    /// dropped the rules.
    #[serde(default)]
    pub applied_boot_id: Option<String>,
    pub rules: Vec<Rule>,
}

pub fn current_boot_id() -> Option<String> {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id").ok().map(|s| s.trim().to_string())
}

/// Conservative: an unknown boot id is not flagged.
pub fn rules_maybe_stale(state: &State) -> bool {
    if state.rules.is_empty() {
        return false;
    }
    match (state.applied_boot_id.as_deref(), current_boot_id()) {
        (Some(applied), Some(now)) => applied != now,
        _ => false,
    }
}

/// LOCAL data dir, never roaming, so a rule opened here can't follow the config to another PC.
fn state_path() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "porthole")?;
    Some(dirs.data_local_dir().join("firewall.json"))
}

pub fn load_state() -> State {
    let Some(path) = state_path() else { return State::default() };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_state(state: &State) {
    let Some(path) = state_path() else { return };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(state) {
        let _ = std::fs::write(path, json);
    }
}

// ---- command generation (pure, tested) ----

pub fn uses_reconcile(backend: Backend) -> bool {
    matches!(backend, Backend::Script)
}

/// The script takes the set on stdin ("apply"); an empty set clears everything we own.
pub fn reconcile_cmds(backend: Backend, rules: &[Rule], fw: ScriptBackend) -> Vec<ElevatedCmd> {
    match backend {
        Backend::Script => {
            let mut argv = vec![script_path()];
            if let Some(b) = fw.arg() {
                argv.push(format!("--backend={b}"));
            }
            if rules.is_empty() {
                argv.push("clear".into());
                // Empty stdin (not None) so this routes through the same single-elevation path as
                // apply, which runs our compiled-in script rather than the on-disk file.
                vec![ElevatedCmd { argv, stdin: Some(String::new()) }]
            } else {
                argv.push("apply".into());
                vec![ElevatedCmd { argv, stdin: Some(serialize_rules(rules)) }]
            }
        }
        Backend::Alf => Vec::new(),
    }
}

pub fn reconcile(backend: Backend, rules: &[Rule], fw: ScriptBackend) -> Result<(), String> {
    run(&reconcile_cmds(backend, rules, fw))
}

/// Best-effort and NON-root: only firewalld answers without root.
pub fn externally_allowed(
    backend: Backend,
    ports: &[(PortProto, u16)],
    fw: ScriptBackend,
) -> std::collections::HashSet<(PortProto, u16)> {
    use std::collections::HashSet;
    use std::process::Stdio;
    if !uses_reconcile(backend) || ports.is_empty() {
        return HashSet::new();
    }
    let mut cmd = crate::hostside::command(script_path());
    if let Some(b) = fw.arg() {
        cmd.arg(format!("--backend={b}"));
    }
    cmd.arg("check").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let input: String = ports
        .iter()
        .map(|(p, port)| format!("{} {port} any\n", if *p == PortProto::Udp { "udp" } else { "tcp" }))
        .collect();
    let Ok(mut child) = cmd.spawn() else { return HashSet::new() };
    if let Some(mut si) = child.stdin.take() {
        let _ = si.write_all(input.as_bytes());
    }
    let Ok(out) = child.wait_with_output() else { return HashSet::new() };
    let mut allowed = HashSet::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut it = line.split_whitespace();
        if let (Some(pr), Some(po)) = (it.next(), it.next()) {
            if let Ok(port) = po.parse::<u16>() {
                allowed.insert((if pr == "udp" { PortProto::Udp } else { PortProto::Tcp }, port));
            }
        }
    }
    allowed
}

/// One concrete (single-proto) rule per line: `<tcp|udp> <port|all> <source|any>`.
fn serialize_rules(rules: &[Rule]) -> String {
    let mut s = String::new();
    let mut seen = std::collections::HashSet::new();
    for r in rules {
        // Skip a rule whose subnet is not a valid IP/CIDR list: valid_sources rejects newlines, so a
        // tampered firewall.json cannot smuggle a second attacker-chosen allow line into the stdin.
        if r.subnet.as_deref().is_some_and(|sub| !valid_sources(sub)) {
            continue;
        }
        let port = if r.all_ports { "all".to_string() } else { r.port.to_string() };
        // The source may be a comma-separated list of subnets (one allow per local interface); the
        // script takes ONE CIDR per line, so expand the list here. None/empty -> a single "any" line.
        let src = r.subnet.as_deref().unwrap_or("any");
        let sources: Vec<&str> = {
            let parts: Vec<&str> = src.split(',').map(str::trim).filter(|p| !p.is_empty()).collect();
            if parts.is_empty() { vec!["any"] } else { parts }
        };
        for proto in r.proto.parts() {
            for one in &sources {
                let line = format!("{proto} {port} {one}\n");
                // Dedup identical wire lines - e.g. a Both rule and a Tcp rule on the same port+source
                // both expand to the tcp line - so a backend never gets two copies of the same rule.
                if seen.insert(line.clone()) {
                    s.push_str(&line);
                }
            }
        }
    }
    s
}

/// So a stored rule records WHERE it went (the script's unprivileged `backend` subcommand).
pub fn resolve_backend(chosen: ScriptBackend) -> ScriptBackend {
    if chosen != ScriptBackend::Auto {
        return chosen;
    }
    let detected = crate::hostside::command(script_path())
        .arg("backend")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    match detected.as_deref() {
        Some("firewalld") => ScriptBackend::Firewalld,
        Some("nft") => ScriptBackend::Nftables,
        Some("iptables") => ScriptBackend::Iptables,
        _ => ScriptBackend::Auto,
    }
}

fn script_path() -> String {
    crate::exe::own_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| crate::exe::shared_dir(d).join("porthole-firewall.sh")))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "porthole-firewall.sh".into())
}

// ---- detection (unprivileged) ----

fn tool_present(name: &str) -> bool {
    crate::hostside::tool_path(name).is_some()
}

/// Linux only confirms a tool is installed; the script self-detects which.
pub fn available() -> Vec<Backend> {
    // Windows asks about a program that listens on all addresses itself, and a declined prompt
    // still passes the local connections a tunnel makes: there is nothing to manage.
    if cfg!(windows) {
        return Vec::new();
    }
    // macOS always has the Application Firewall (ships with the OS); availability is about the
    // backend existing, not whether it is currently on.
    if cfg!(target_os = "macos") {
        return vec![Backend::Alf];
    }
    if tool_present("firewall-cmd") || tool_present("nft") || tool_present("iptables") {
        vec![Backend::Script]
    } else {
        Vec::new()
    }
}

pub fn detect() -> Option<Backend> {
    available().into_iter().next()
}

/// Functional: sends a subnet-directed broadcast to ourselves and sees whether it loops back, so
/// a tool-present-but-inactive box doesn't read as filtering.
#[cfg(not(windows))]
pub fn probe_filtering() -> Option<bool> {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

    let bcast = lan_broadcast()?;
    let rx = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    rx.set_read_timeout(Some(Duration::from_millis(120))).ok()?;
    let port = rx.local_addr().ok()?.port();
    let tx = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    tx.set_broadcast(true).ok()?;

    let mut token = *b"porthole-fw-probe\0\0";
    token[17..].copy_from_slice(&port.to_be_bytes());
    let dst = SocketAddr::from((bcast, port));
    let mut buf = [0u8; 64];
    for _ in 0..3 {
        // A broadcast that cannot even leave the host is not the question this asks; report unknown
        // and let the caller fall back rather than claim the firewall is filtering.
        if tx.send_to(&token, dst).is_err() {
            return None;
        }
        // The port was just assigned, so anything arriving on it is our own looped-back probe.
        if rx.recv_from(&mut buf).is_ok() {
            return Some(false);
        }
    }
    Some(true)
}

#[cfg(windows)]
pub fn probe_filtering() -> Option<bool> {
    None
}

/// Tests BOTH transports: a broadcast port may be UDP or TCP.
pub fn broadcast_works() -> bool {
    udp_broadcast_works() && tcp_lan_reachable()
}

/// A subnet-directed broadcast to a port we bound must come back to our own 0.0.0.0 socket.
fn udp_broadcast_works() -> bool {
    let Some(bcast) = lan_broadcast() else { return false };
    let mut rng = probe_seed();
    let mut ran = 0u32;
    let mut ok = 0u32;
    let mut tries = 0u32;
    // Aim for 5 real probes; stop early if too many chosen ports are in use (bind collisions).
    while ran < 5 && tries < 12 {
        tries += 1;
        // 1025..60000: skip privileged ports and the very top of the range.
        let port = (1025 + (next_rand(&mut rng) % 58975)) as u16;
        // None = port in use or a socket error: a collision, not a verdict, so it does not count.
        if let Some(hit) = broadcast_probe(bcast, port) {
            ran += 1;
            ok += u32::from(hit);
        }
    }
    ran > 0 && ok * 2 > ran
}

/// Connect to our OWN LAN IP (not loopback) on a listener bound to all interfaces.
fn tcp_lan_reachable() -> bool {
    let Some(lan) = local_ipv4().and_then(|s| s.parse::<std::net::Ipv4Addr>().ok()) else {
        return false;
    };
    // A different seed than the UDP pass, so the two do not march through the same ports in lockstep.
    let mut rng = probe_seed() ^ 0xA5A5_A5A5_A5A5_A5A5;
    let mut ran = 0u32;
    let mut ok = 0u32;
    let mut tries = 0u32;
    while ran < 5 && tries < 12 {
        tries += 1;
        let port = (1025 + (next_rand(&mut rng) % 58975)) as u16;
        if let Some(hit) = tcp_probe(lan, port) {
            ran += 1;
            ok += u32::from(hit);
        }
    }
    ran > 0 && ok * 2 > ran
}

/// None if the probe itself could not run.
fn broadcast_probe(bcast: std::net::Ipv4Addr, port: u16) -> Option<bool> {
    use std::net::{Ipv4Addr, SocketAddr, UdpSocket};

    let rx = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port)).ok()?;
    rx.set_read_timeout(Some(Duration::from_millis(80))).ok()?;
    let tx = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    tx.set_broadcast(true).ok()?;

    let mut token = *b"porthole-bcast-test\0\0";
    token[19..].copy_from_slice(&port.to_be_bytes());
    if tx.send_to(&token, SocketAddr::from((bcast, port))).is_err() {
        return Some(false);
    }
    // Match our exact token: on a game-like port some real broadcaster could be sending too, and it
    // must not read as a pass. A miss (timeout or a stray packet) just fails this one probe.
    let mut buf = [0u8; 64];
    let looped_back = matches!(rx.recv_from(&mut buf), Ok((n, _)) if buf.get(..n) == Some(&token[..]));
    Some(looped_back)
}

/// None if the probe itself could not run.
fn tcp_probe(lan: std::net::Ipv4Addr, port: u16) -> Option<bool> {
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};

    let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).ok()?;
    let _ = listener.set_nonblocking(true);
    let ok = TcpStream::connect_timeout(
        &SocketAddr::from((lan, port)),
        Duration::from_millis(200),
    )
    .is_ok();
    Some(ok)
}

/// A tiny xorshift so the probes spread across the port range without an RNG crate.
fn probe_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0x9E37_79B9_7F4A_7C15)
        | 1
}

fn next_rand(state: &mut u64) -> u64 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *state = x;
    x
}

pub fn lan_broadcast() -> Option<std::net::Ipv4Addr> {
    let ip: std::net::Ipv4Addr = local_ipv4()?.parse().ok()?;
    if let Ok(ifaces) = if_addrs::get_if_addrs() {
        for iface in ifaces {
            if let if_addrs::IfAddr::V4(v4) = iface.addr {
                if v4.ip == ip {
                    if let Some(b) = v4.broadcast {
                        return Some(b);
                    }
                    return Some(std::net::Ipv4Addr::from(u32::from(v4.ip) | !u32::from(v4.netmask)));
                }
            }
        }
    }
    // local_ipv4 came from the default route but no matching interface address was enumerable;
    // assume the common /24 so the probe still has a target.
    let o = ip.octets();
    Some(std::net::Ipv4Addr::new(o[0], o[1], o[2], 255))
}

/// Linux needs pkexec AND a polkit agent to render the prompt; minimal WMs and headless have none.
pub fn elevation_available() -> bool {
    if cfg!(windows) {
        return true;
    }
    // macOS: Authorization Services (see run_admin) is the pkexec/UAC analogue and is always
    // available in a GUI login session, so no agent probe is needed.
    if cfg!(target_os = "macos") {
        return true;
    }
    tool_present("pkexec") && polkit_agent_running()
}

#[cfg(target_os = "linux")]
fn polkit_agent_running() -> bool {
    // Heuristic: look for a well-known polkit agent process, to avoid firing pkexec into a void on a
    // bare tiling-WM session that never started one.
    let agents = [
        "polkit-gnome-authentication-agent",
        "polkit-kde-authentication-agent",
        "lxpolkit",
        "polkit-mate-authentication-agent",
        "hyprpolkitagent",
        "mate-polkit",
        "xfce-polkit",
        "lxqt-policykit-agent",
        // GNOME Shell and COSMIC are their own agents.
        "gnome-shell",
        "cosmic-osd",
    ];
    // Only this user's: a login screen's own shell, still running as its user, is no agent for us.
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() }.to_string();
    crate::hostside::command("pgrep")
        .args(["-u", &uid, "-f", &agents.join("|")])
        .output()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
fn polkit_agent_running() -> bool {
    false
}

/// ONE admin prompt; per-app, so this unblocks ALL of Porthole's incoming.
#[cfg(target_os = "macos")]
pub fn allow_app() -> Result<(), String> {
    const FW: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";
    let q = sh_single_quote(&alf_target()?);
    // Both under one shell, one prompt. `--add` is idempotent, so use `;` not `&&` so we always reach `--unblockapp`.
    run_admin(&format!("{FW} --add {q} ; {FW} --unblockapp {q}"))
}

/// Linux is per-port and Windows has nothing managed; this only exists so the shared GUI handler compiles.
#[cfg(not(target_os = "macos"))]
pub fn allow_app() -> Result<(), String> {
    Err("per-app firewall allow-listing is not used on this platform".into())
}

/// Read-only, no elevation; None if undetermined.
#[cfg(target_os = "macos")]
pub fn app_allowed() -> Option<bool> {
    let target = alf_target().ok()?;
    let out = Command::new("/usr/libexec/ApplicationFirewall/socketfilterfw")
        .arg("--listapps")
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    // --listapps prints "<n> : <path>" then the state on the NEXT line. Find our path; allowed only
    // if the next line says "Allow" (not "Block"). Absent entirely => false.
    let lines: Vec<&str> = text.lines().collect();
    for (i, l) in lines.iter().enumerate() {
        if l.contains(&target) {
            let state = lines.get(i + 1).copied().unwrap_or("");
            return Some(state.contains("Allow") && !state.contains("Block"));
        }
    }
    Some(false)
}
#[cfg(not(target_os = "macos"))]
pub fn app_allowed() -> Option<bool> {
    None
}

#[cfg(target_os = "macos")]
pub fn disallow_app() -> Result<(), String> {
    const FW: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";
    run_admin(&format!("{FW} --remove {}", sh_single_quote(&alf_target()?)))
}
#[cfg(not(target_os = "macos"))]
pub fn disallow_app() -> Result<(), String> {
    Err("per-app firewall allow-listing is not used on this platform".into())
}

/// Shown in the UI so the elevation is transparent and the user can run it by hand.
#[cfg(target_os = "macos")]
pub fn allow_app_command(remove: bool) -> Option<String> {
    const FW: &str = "/usr/libexec/ApplicationFirewall/socketfilterfw";
    let q = sh_single_quote(&alf_target().ok()?);
    Some(if remove {
        format!("sudo {FW} --remove {q}")
    } else {
        format!("sudo {FW} --add {q} && sudo {FW} --unblockapp {q}")
    })
}
#[cfg(not(target_os = "macos"))]
pub fn allow_app_command(_remove: bool) -> Option<String> {
    None
}

/// The ALF keys on the bundle, so the enclosing .app when we run from one.
#[cfg(target_os = "macos")]
fn alf_target() -> Result<String, String> {
    let exe = crate::exe::own_exe().map_err(|e| format!("cannot find own path: {e}"))?;
    if let Some(app) = exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")) {
        return Ok(app.to_string_lossy().into_owned());
    }
    Ok(exe.to_string_lossy().into_owned())
}

// AuthorizationExecuteWithPrivileges is deprecated but still works, and its prompt is branded with
// the calling app, unlike osascript's. It is a PASSWORD prompt: system.privilege.admin is
// password-class (no biometric mechanism). Touch ID needs a code-signed SMAppService helper, which
// needs a Developer ID we don't have.
#[cfg(target_os = "macos")]
#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    fn AuthorizationCreate(
        rights: *const core::ffi::c_void,
        environment: *const core::ffi::c_void,
        flags: u32,
        authorization: *mut *mut core::ffi::c_void,
    ) -> i32;
    fn AuthorizationExecuteWithPrivileges(
        authorization: *mut core::ffi::c_void,
        path_to_tool: *const core::ffi::c_char,
        options: u32,
        arguments: *const *const core::ffi::c_char,
        communications_pipe: *mut *mut core::ffi::c_void,
    ) -> i32;
    fn AuthorizationFree(authorization: *mut core::ffi::c_void, flags: u32) -> i32;
}

/// ONE branded prompt via Authorization Services. Err("cancelled") if dismissed.
#[cfg(target_os = "macos")]
fn run_admin(cmd: &str) -> Result<(), String> {
    use core::ffi::{c_char, c_void};
    use std::ffi::CString;
    // SAFETY: textbook Authorization Services usage; every pointer passed outlives the call.
    unsafe {
        let mut auth: *mut c_void = std::ptr::null_mut();
        if AuthorizationCreate(std::ptr::null(), std::ptr::null(), 0, &mut auth) != 0 {
            return Err("could not create authorization".into());
        }
        let sh = CString::new("/bin/sh").unwrap();
        let dash_c = CString::new("-c").unwrap();
        let script = CString::new(cmd).map_err(|_| "command contains a NUL byte")?;
        let argv: [*const c_char; 3] = [dash_c.as_ptr(), script.as_ptr(), std::ptr::null()];
        let mut pipe: *mut c_void = std::ptr::null_mut();
        let st = AuthorizationExecuteWithPrivileges(auth, sh.as_ptr(), 0, argv.as_ptr(), &mut pipe);
        // AEWP returns as soon as the tool LAUNCHES; drain its pipe to EOF so we return only once socketfilterfw has finished.
        if st == 0 && !pipe.is_null() {
            let f = pipe as *mut libc::FILE;
            let mut buf = [0u8; 256];
            while libc::fread(buf.as_mut_ptr().cast(), 1, buf.len(), f) > 0 {}
            libc::fclose(f);
        }
        AuthorizationFree(auth, 0);
        match st {
            0 => Ok(()),
            -60006 => Err("cancelled".into()), // errAuthorizationCanceled
            other => Err(format!("firewall change was not authorized ({other})")),
        }
    }
}

#[cfg(target_os = "macos")]
fn sh_single_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// gamescope sessions have no polkit agent, so a firewall change must be done from Desktop Mode.
pub fn is_gaming_mode() -> bool {
    let env = |k: &str| std::env::var(k).unwrap_or_default();
    if env("XDG_CURRENT_DESKTOP").eq_ignore_ascii_case("gamescope")
        || !env("GAMESCOPE_WAYLAND_DISPLAY").is_empty()
        || env("WAYLAND_DISPLAY").contains("gamescope")
        || env("SteamDeck") == "1"
        || env("SteamGamepadUI") == "1"
    {
        return true;
    }
    // Fallback: a Steam Deck by DMI even if the env is missing (Jupiter = LCD, Galileo = OLED).
    std::fs::read_to_string("/sys/devices/virtual/dmi/id/product_name")
        .map(|s| matches!(s.trim(), "Jupiter" | "Galileo"))
        .unwrap_or(false)
}

// ---- source scope ----

/// Looped-back LAN-discovery traffic carries this address, so it is the tightest useful scope.
pub fn local_ipv4() -> Option<String> {
    // Prefer the default route's source address: on a box with docker0/virbr0/a VM bridge, "the
    // first private address" can be a virtual subnet no LAN client is on, so a rule scoped to its
    // /24 silently matches nothing. The default-route source is the real LAN NIC.
    #[cfg(target_os = "linux")]
    if let Some(ip) = default_route_src() {
        return Some(ip);
    }
    let ifaces = if_addrs::get_if_addrs().ok()?;
    ifaces.into_iter().find_map(|iface| match iface.addr {
        if_addrs::IfAddr::V4(v4) if !iface.is_loopback() && v4.ip.is_private() => {
            Some(v4.ip.to_string())
        }
        _ => None,
    })
}

/// None over a tunnel/virtual device, so local_ipv4 falls back to the physical NIC.
#[cfg(target_os = "linux")]
fn default_route_src() -> Option<String> {
    let out = crate::hostside::command("ip").args(["-4", "route", "show", "default"]).output().ok()?;
    parse_default_src(&String::from_utf8_lossy(&out.stdout))
}

/// Split from the subprocess call so it is unit-testable.
#[cfg(target_os = "linux")]
fn parse_default_src(text: &str) -> Option<String> {
    for line in text.lines() {
        let (mut dev, mut src) = (None, None);
        let mut it = line.split_whitespace();
        while let Some(tok) = it.next() {
            match tok {
                "dev" => dev = it.next(),
                "src" => src = it.next(),
                _ => {}
            }
        }
        if is_virtual_iface(dev.unwrap_or("")) {
            continue;
        }
        if let Some(s) = src {
            if s.parse::<std::net::Ipv4Addr>().map(|a| a.is_private()).unwrap_or(false) {
                return Some(s.to_string());
            }
        }
    }
    None
}

/// A default route over one of these must not scope a LAN discovery rule.
#[cfg(target_os = "linux")]
fn is_virtual_iface(name: &str) -> bool {
    const PREFIXES: [&str; 9] =
        ["docker", "veth", "virbr", "br-", "tun", "tap", "wg", "zt", "tailscale"];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

/// A /24, not exact-IP: the query comes from an unpredictable LAN client.
pub fn lan_subnet() -> Option<String> {
    let a: std::net::Ipv4Addr = local_ipv4()?.parse().ok()?;
    let o = a.octets();
    Some(format!("{}.{}.{}.0/24", o[0], o[1], o[2]))
}

fn v4_cidr(ip: std::net::Ipv4Addr, netmask: std::net::Ipv4Addr) -> String {
    let net = u32::from(ip) & u32::from(netmask);
    let prefix = u32::from(netmask).count_ones();
    format!("{}/{}", std::net::Ipv4Addr::from(net), prefix)
}

/// Default-route interface first. A discovery query can arrive on ANY interface (a VPN especially).
pub fn lan_subnets() -> Vec<String> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else { return Vec::new() };
    #[cfg(target_os = "linux")]
    let default_src = default_route_src();
    #[cfg(not(target_os = "linux"))]
    let default_src: Option<String> = None;
    let mut cidrs: Vec<(bool, String)> = Vec::new();
    for iface in ifaces {
        if iface.is_loopback() {
            continue;
        }
        if let if_addrs::IfAddr::V4(v4) = iface.addr {
            let cidr = v4_cidr(v4.ip, v4.netmask);
            if cidrs.iter().any(|(_, c)| c == &cidr) {
                continue;
            }
            let is_default = default_src.as_deref() == Some(v4.ip.to_string().as_str());
            cidrs.push((is_default, cidr));
        }
    }
    // Stable sort: the default-route subnet first, every other local subnet after in discovery order.
    cidrs.sort_by(|a, b| b.0.cmp(&a.0));
    cidrs.into_iter().map(|(_, c)| c).collect()
}

// ---- elevated execution ----

/// Nothing privileged runs before the user has seen the exact command: `run` refuses with
/// NEEDS_APPROVAL while the gate Asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gate {
    Ask,
    Approved,
    Manual,
}

static GATE: std::sync::Mutex<Gate> = std::sync::Mutex::new(Gate::Ask);
static PENDING: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
static PENDING_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);
pub const NEEDS_APPROVAL: &str = "needs approval";

pub fn set_gate(gate: Gate) {
    *GATE.lock().unwrap_or_else(|p| p.into_inner()) = gate;
}

pub fn pending_command() -> String {
    PENDING.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// A SINGLE elevation prompt for all of them.
pub fn run(cmds: &[ElevatedCmd]) -> Result<(), String> {
    if cmds.is_empty() {
        return Ok(());
    }
    match *GATE.lock().unwrap_or_else(|p| p.into_inner()) {
        Gate::Ask => {
            // Several refused in one round (remove all, two backends) are all shown, not only the last.
            let mut pending = PENDING.lock().unwrap_or_else(|p| p.into_inner());
            let mut round = PENDING_AT.lock().unwrap_or_else(|p| p.into_inner());
            if round.is_none_or(|at| at.elapsed() > std::time::Duration::from_secs(2)) {
                pending.clear();
            }
            *round = Some(std::time::Instant::now());
            let what = describe(cmds);
            if !pending.contains(&what) {
                if !pending.is_empty() {
                    pending.push('\n');
                }
                pending.push_str(&what);
            }
            return Err(NEEDS_APPROVAL.into());
        }
        Gate::Manual => return Ok(()),
        Gate::Approved => {}
    }
    match cmds {
        [only] if only.stdin.is_some() => run_single(only),
        _ => run_batch(cmds),
    }
}

/// `sudo` in front, the script by its path, rules fed with a heredoc.
#[cfg(unix)]
pub fn describe(cmds: &[ElevatedCmd]) -> String {
    let script = script_path();
    let plain = |s: &str| {
        s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=,+".contains(c)) && !s.is_empty()
    };
    cmds.iter()
        .filter_map(|c| {
            let (prog, args) = c.argv.split_first()?;
            let prog = if is_our_script(prog) { script.clone() } else { resolve_tool(prog) };
            let mut line = String::from("sudo");
            for token in std::iter::once(&prog).chain(args) {
                line.push(' ');
                line.push_str(&if plain(token) { token.clone() } else { shell_quote(token) });
            }
            if let Some(input) = &c.stdin {
                line = format!("{line} <<'EOF'\n{}\nEOF", input.trim_end());
            }
            Some(line)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(windows)]
pub fn describe(_cmds: &[ElevatedCmd]) -> String {
    String::new()
}

/// Tokens are already validated; this is belt-and-suspenders.
#[cfg(unix)]
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Compiled in, so the privileged path never reads the on-disk copy (a user-writable dir).
#[cfg(unix)]
const FIREWALL_SCRIPT: &str = include_str!("../scripts/porthole-firewall.sh");

#[cfg(unix)]
fn is_our_script(program: &str) -> bool {
    program.ends_with("porthole-firewall.sh")
}

#[cfg(unix)]
fn run_single(cmd: &ElevatedCmd) -> Result<(), String> {
    use std::process::Stdio;
    let (program, args) = cmd.argv.split_first().ok_or("empty command")?;
    let mut c = crate::hostside::command("pkexec");
    if is_our_script(program) {
        // Run the COMPILED-IN script as root, never the file at `program`: it sits in a
        // user-writable dir, so pkexec-ing that path would let a same-user process swap in a payload
        // that runs as root. Passing our own bytes via `sh -c` removes the swappable file; $0 = a
        // stable name, args follow as $1..
        c.arg(resolve_tool("sh")).arg("-c").arg(FIREWALL_SCRIPT).arg("porthole-firewall").args(args);
    } else {
        c.arg(resolve_tool(program)).args(args);
    }
    c.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
    let mut child = c.spawn().map_err(|e| format!("could not start pkexec: {e}"))?;
    if let (Some(input), Some(mut stdin)) = (&cmd.stdin, child.stdin.take()) {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    check_status(program, out.status.code(), &out.stderr)
}

/// ONE `pkexec sh -c`, every token absolute-pathed and shell-quoted; `&&` stops at the first failure.
#[cfg(unix)]
fn run_batch(cmds: &[ElevatedCmd]) -> Result<(), String> {
    use std::process::Stdio;
    let script = cmds
        .iter()
        .filter_map(|c| {
            let (prog, args) = c.argv.split_first()?;
            let mut parts = vec![shell_quote(&resolve_tool(prog))];
            parts.extend(args.iter().map(|a| shell_quote(a)));
            Some(parts.join(" "))
        })
        .collect::<Vec<_>>()
        .join(" && ");
    let out = crate::hostside::command("pkexec")
        .arg(resolve_tool("sh"))
        .arg("-c")
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("could not start pkexec: {e}"))?;
    check_status("firewall", out.status.code(), &out.stderr)
}

#[cfg(unix)]
fn check_status(what: &str, code: Option<i32>, stderr: &[u8]) -> Result<(), String> {
    match code {
        Some(0) => Ok(()),
        // 126/127 from pkexec mean the prompt was dismissed / not authorized.
        other => Err(format!(
            "{what} failed (exit {}): {}",
            other.unwrap_or(-1),
            String::from_utf8_lossy(stderr).trim()
        )),
    }
}

#[cfg(unix)]
fn resolve_tool(name: &str) -> String {
    for dir in ["/usr/sbin", "/sbin", "/usr/bin", "/bin", "/usr/local/sbin", "/usr/local/bin"] {
        let p = PathBuf::from(dir).join(name);
        if crate::hostside::has_file(&p) {
            return p.to_string_lossy().into_owned();
        }
    }
    name.to_string()
}

#[cfg(windows)]
fn run_single(_cmd: &ElevatedCmd) -> Result<(), String> {
    Err("Porthole leaves Windows Firewall to Windows".into())
}

#[cfg(windows)]
fn run_batch(_cmds: &[ElevatedCmd]) -> Result<(), String> {
    Err("Porthole leaves Windows Firewall to Windows".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn udp(port: u16) -> Rule {
        Rule {
            proto: Proto::Udp,
            port,
            subnet: Some("192.168.1.10".into()),
            all_ports: false,
            via: ScriptBackend::Auto,
        }
    }


    #[test]
    fn valid_subnet_accepts_ip_and_cidr() {
        assert!(valid_subnet("192.168.1.10"));
        assert!(valid_subnet("192.168.2.0/24"));
        assert!(!valid_subnet("not-an-ip"));
        assert!(!valid_subnet("192.168.2.0/99"));
        // IPv6 is rejected: the backends only emit IPv4 rules today.
        assert!(!valid_subnet("fd00::1"));
        assert!(!valid_subnet("fd00::/64"));
    }

    #[test]
    fn multi_source_expands_to_one_script_line_per_subnet() {
        assert!(valid_sources("192.168.2.0/24,198.18.0.0/30"));
        assert!(valid_sources("10.0.0.5"));
        assert!(!valid_sources(""));
        assert!(!valid_sources("192.168.2.0/24,nope"));
        assert_eq!(
            v4_cidr("192.168.2.217".parse().unwrap(), "255.255.255.0".parse().unwrap()),
            "192.168.2.0/24"
        );
        assert_eq!(
            v4_cidr("198.18.0.1".parse().unwrap(), "255.255.255.252".parse().unwrap()),
            "198.18.0.0/30"
        );
        let r = Rule {
            proto: Proto::Udp,
            port: 27015,
            subnet: Some("192.168.2.0/24,198.18.0.0/30".into()),
            all_ports: false,
            via: ScriptBackend::Auto,
        };
        let stdin = reconcile_cmds(Backend::Script, &[r], ScriptBackend::Auto)[0]
            .stdin
            .clone()
            .unwrap();
        assert_eq!(stdin, "udp 27015 192.168.2.0/24\nudp 27015 198.18.0.0/30\n");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn default_route_src_prefers_physical_lan_over_virtual() {
        // The real LAN NIC's src is chosen even when a docker default route sorts first.
        let text = "default via 172.17.0.1 dev docker0 src 172.17.0.5 metric 50\n\
                    default via 192.168.2.1 dev enp4s0 proto dhcp src 192.168.2.217 metric 100\n";
        assert_eq!(parse_default_src(text).as_deref(), Some("192.168.2.217"));
        // A full-tunnel VPN default route is skipped, so local_ipv4 falls back to the physical NIC.
        let vpn = "default dev tun0 scope link src 10.8.0.2\n";
        assert_eq!(parse_default_src(vpn), None);
        // A public src on the default route is not a LAN scope.
        let pub_src = "default via 203.0.113.1 dev eth0 src 203.0.113.9\n";
        assert_eq!(parse_default_src(pub_src), None);
        assert!(is_virtual_iface("docker0"));
        assert!(is_virtual_iface("virbr0"));
        assert!(!is_virtual_iface("enp4s0"));
    }

    #[test]
    fn linux_reconciles_through_the_script() {
        // Linux never adds per-rule; it hands the whole set to the shipped script.
        assert!(uses_reconcile(Backend::Script));
        let cmd = &reconcile_cmds(Backend::Script, &[udp(27015)], ScriptBackend::Auto)[0];
        assert_eq!(cmd.argv.last().unwrap(), "apply");
        assert!(cmd.argv[0].ends_with("porthole-firewall.sh"));
        // Auto adds no --backend override.
        assert!(!cmd.argv.iter().any(|a| a.starts_with("--backend")));
        assert_eq!(cmd.stdin.as_deref(), Some("udp 27015 192.168.1.10\n"));
    }

    #[test]
    fn chosen_backend_is_passed_to_the_script() {
        let cmd = &reconcile_cmds(Backend::Script, &[udp(27015)], ScriptBackend::Nftables)[0];
        assert!(cmd.argv.contains(&"--backend=nft".to_string()));
        assert_eq!(cmd.argv.last().unwrap(), "apply");
    }

    #[test]
    fn empty_set_clears_via_the_script() {
        let cmds = reconcile_cmds(Backend::Script, &[], ScriptBackend::Auto);
        assert_eq!(cmds[0].argv.last().unwrap(), "clear");
        // Empty (not None) stdin so clear takes the single-elevation path that runs our compiled-in
        // script rather than the swappable on-disk file.
        assert_eq!(cmds[0].stdin.as_deref(), Some(""));
    }

    #[test]
    fn serialize_expands_both_and_all_ports_and_any_source() {
        let both_all =
            Rule { proto: Proto::Both, port: 0, subnet: None, all_ports: true, via: ScriptBackend::Auto };
        assert_eq!(serialize_rules(&[both_all]), "tcp all any\nudp all any\n");
        let one = Rule {
            proto: Proto::Tcp,
            port: 25565,
            subnet: Some("10.0.0.5".into()),
            all_ports: false,
            via: ScriptBackend::Auto,
        };
        assert_eq!(serialize_rules(&[one]), "tcp 25565 10.0.0.5\n");
    }

    #[test]
    fn serialize_skips_a_rule_with_an_injected_subnet() {
        // A tampered firewall.json could carry a newline plus a well-formed rule line in the subnet;
        // serialize_rules must drop the whole rule rather than emit a second, attacker-chosen line.
        let bad = Rule {
            proto: Proto::Tcp,
            port: 5,
            subnet: Some("1.1.1.1\nudp 22 any".into()),
            all_ports: false,
            via: ScriptBackend::Auto,
        };
        assert_eq!(serialize_rules(&[bad]), "");
    }

    #[test]
    fn proto_overlaps_shared_concrete_protocol() {
        assert!(Proto::Both.overlaps(Proto::Tcp));
        assert!(Proto::Tcp.overlaps(Proto::Both));
        assert!(Proto::Both.overlaps(Proto::Both));
        assert!(Proto::Tcp.overlaps(Proto::Tcp));
        assert!(!Proto::Tcp.overlaps(Proto::Udp));
    }

    #[test]
    fn serialize_dedups_overlapping_both_and_single_proto() {
        let r_both = Rule { proto: Proto::Both, port: 27015, subnet: None, all_ports: false, via: ScriptBackend::Auto };
        let r_tcp = Rule { proto: Proto::Tcp, port: 27015, subnet: None, all_ports: false, via: ScriptBackend::Auto };
        // Both expands to tcp+udp; the extra Tcp rule's tcp line is a duplicate and is dropped.
        assert_eq!(serialize_rules(&[r_both, r_tcp]), "tcp 27015 any\nudp 27015 any\n");
    }

}
