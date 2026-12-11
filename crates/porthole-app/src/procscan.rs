//! In-process on every platform (no lsof): /proc, IpHelper, libproc.

use porthole_core::protocol::PortProto;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortInfo {
    pub proto: PortProto,
    pub port: u16,
    pub ip: std::net::IpAddr,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcInfo {
    pub name: String,
    /// What Track follows: the program's path, then a tab and what a shared runtime runs (a jar, a
    /// script), so two programs with one name are told apart. Under Wine, the game's own exe. The
    /// name when the path cannot be read.
    pub track_key: String,
    pub rss_kb: u64,
    pub ports: Vec<PortInfo>,
}

/// Separates a runtime's path from the program it runs inside a track key; no path holds a tab.
pub const KEY_SEP: char = '\t';

impl ProcInfo {
    /// A full key matches exactly. A key without folders (a preset from another PC, or one saved
    /// before keys held paths) matches the program's file names, or its name.
    pub fn tracked_by(&self, key: &str) -> bool {
        // Windows keys no longer name the program a runtime runs; a key saved with one still
        // matches the runtime.
        let key = if cfg!(windows) { key.split(KEY_SEP).next().unwrap_or(key) } else { key };
        self.track_key == key || (!key.contains(['/', '\\']) && (portable_key(&self.track_key) == key || self.name == key))
    }
}

/// The key without its folders, the same on every PC the game is installed on.
pub fn portable_key(key: &str) -> String {
    let base = |part: &str| part.rsplit(['/', '\\']).next().unwrap_or(part).to_string();
    key.split(KEY_SEP).map(base).collect::<Vec<_>>().join(&KEY_SEP.to_string())
}

/// Runtimes that run many different programs; the program they run is what tells them apart.
#[cfg_attr(windows, allow(dead_code))]
fn is_shared_runtime(exe_base: &str) -> bool {
    let base = exe_base.to_ascii_lowercase();
    let base = base.trim_end_matches(".exe");
    matches!(base, "java" | "javaw" | "node" | "mono" | "dotnet" | "ruby" | "perl" | "php" | "bun" | "deno")
        || base.starts_with("python")
}

/// The first argument that is not an option: the jar, script or assembly a runtime was given.
#[cfg_attr(windows, allow(dead_code))]
fn program_argument(args: &[String]) -> Option<&str> {
    let mut rest = args.iter().skip(1);
    while let Some(a) = rest.next() {
        // Options that take the next argument as their value.
        if matches!(a.as_str(), "-cp" | "-classpath" | "--class-path") {
            rest.next();
            continue;
        }
        // The module or jar named after these is the program itself.
        if a == "-jar" || a == "-m" {
            return rest.next().map(String::as_str);
        }
        if !a.starts_with('-') {
            return Some(a);
        }
    }
    None
}

/// Labels only generic network/discovery/admin ports, never games: a wrong game guess is worse
/// than none. TCP only where the same number is a game's UDP data port (rcon/27015 vs Source).
pub fn port_hint(port: u16, proto: PortProto) -> Option<&'static str> {
    // (port, Some(proto) to restrict / None for either, hint)
    const TABLE: &[(u16, Option<PortProto>, &str)] = &[
        // LAN discovery / multicast service sockets.
        (1900, Some(PortProto::Udp), "SSDP discovery"),
        (3702, Some(PortProto::Udp), "WS-Discovery"),
        (5353, Some(PortProto::Udp), "mDNS"),
        (5355, Some(PortProto::Udp), "LLMNR"),
        // Remote-admin / management services: exposing these is a security risk, not a game.
        (22, Some(PortProto::Tcp), "SSH"),
        (23, Some(PortProto::Tcp), "Telnet"),
        (3389, Some(PortProto::Tcp), "RDP"),
        (5900, Some(PortProto::Tcp), "VNC"),
        (25575, Some(PortProto::Tcp), "RCON"),
        // Databases / caches: management access, never a game port.
        (3306, Some(PortProto::Tcp), "MySQL"),
        (5432, Some(PortProto::Tcp), "PostgreSQL"),
        (6379, Some(PortProto::Tcp), "Redis"),
        (27017, Some(PortProto::Tcp), "MongoDB"),
        (1433, Some(PortProto::Tcp), "SQL Server"),
        (9200, Some(PortProto::Tcp), "Elasticsearch"),
    ];
    TABLE
        .iter()
        .find(|(p, pr, _)| *p == port && pr.is_none_or(|pr| pr == proto))
        .map(|(_, _, hint)| *hint)
}

/// Floats a game above its ephemeral-socket noise; a risky port is still flagged by is_risky, which wins.
pub fn is_known_game_port(port: u16, proto: PortProto) -> bool {
    // Sorted (binary_search) default ports of popular dedicated servers; a dual-protocol game lists its port under both.
    const UDP: &[u16] = &[
        2302, 2303, 2304, 2305, 2306, 2456, 2457, 2458, 2757, 2759, 3978, 3979, 7707, 7708, 7717,
        7777, 7778, 7787, 7788, 8211, 8303, 9876, 9877, 10666, 10998, 10999, 12871, 12881, 15000,
        15636, 15637, 16261, 16262, 19132, 19133, 20560, 24642, 26000, 26900, 26901, 26902, 27005,
        27015, 27016, 27017, 27020, 27036, 27102, 27131, 27165, 27500, 27910, 27960, 28015, 28852,
        30000, 30120, 34197,
    ];
    const TCP: &[u16] = &[
        3977, 3979, 7240, 7777, 14159, 21025, 25565, 25575, 26900, 27015, 27020, 28016, 30120,
        42420,
    ];
    match proto {
        PortProto::Udp => UDP.binary_search(&port).is_ok(),
        PortProto::Tcp => TCP.binary_search(&port).is_ok(),
    }
}

/// All TCP, so the same number over UDP is not flagged.
pub fn is_risky(port: &PortInfo) -> bool {
    port.proto == PortProto::Tcp
        && matches!(
            port.port,
            22        // ssh
            | 23      // telnet
            | 3389    // rdp
            | 5900..=5910 // vnc
            | 25575   // minecraft rcon
            | 27015   // srcds/GoldSrc rcon (shares the number with the udp game port)
            | 3306    // mysql
            | 5432    // postgres
            | 6379    // redis
            | 27017   // mongodb
            | 1433    // mssql
            | 9200    // elasticsearch
            | 8123    // dynmap / clickhouse
            | 5005    // java debugger (jdwp)
            | 5678    // python debugger (debugpy)
            | 9222    // chromium devtools
            | 9229    // node inspector
            | 2375 | 2376 // docker api
            | 5985 | 5986 // winrm
            | 135 | 445   // windows rpc, smb
        )
}

/// KEEPS ephemeral-range UDP: a game may pick a high dynamic port, and dropping it is worse than a stray socket.
pub fn is_shareable(port: &PortInfo) -> bool {
    !is_risky(port) && !is_system_port(port.port)
}

/// The lower of 32768 (Linux) / 49152 (Windows) covers both.
const EPHEMERAL_PORT_START: u16 = 32768;

/// UDP has no listen state, so the scan also picks up outbound sockets (a DNS query, a LAN-announce sender).
pub fn is_ephemeral_udp(port: &PortInfo) -> bool {
    port.proto == PortProto::Udp && port.port >= EPHEMERAL_PORT_START
}

/// For cards that hold a (proto, port), not a PortInfo. Only these fold into the per-process collapse.
pub fn is_ephemeral(port: u16, proto: PortProto) -> bool {
    proto == PortProto::Udp && port >= EPHEMERAL_PORT_START && !is_known_game_port(port, proto)
}

pub fn is_background_port(port: &PortInfo) -> bool {
    is_system_port(port.port) || is_ephemeral_udp(port)
}

/// Lowercase substring of the process name; hidden by default.
const KNOWN_APPS: &[&str] = &[
    "chrome", "chromium", "firefox", "mozilla", "librewolf", "msedge", "brave", "opera",
    "vivaldi", "webkit", "epiphany",
    "discord", "slack", "telegram", "signal", "whatsapp", "element-", "teams", "zoom", "skype",
    "spotify", "deezer", "rhythmbox", "clementine", "vlc",
    "clash", "verge", "mihomo", "wireguard", "openvpn", "tailscale", "nordvpn", "warp-svc",
    "v2ray", "xray", "sing-box", "hysteria",
    "dropbox", "onedrive", "megasync", "syncthing", "nextcloud", "obs",
    // "steam" also covers steamwebhelper/steamservice, which always run beside Porthole and would otherwise clutter the list.
    "steam", "epicgames", "battle.net", "easyanticheat", "nvidia", "geforce",
    "systemd", "dbus", "pipewire", "pulseaudio", "wireplumber", "networkmanager", "avahi",
    "cups", "sshd", "chronyd", "rpcbind", "colord", "bluetooth", "gvfsd", "kdeconnect",
    "svchost", "services.exe", "lsass", "spoolsv", "searchindexer", "wininit",
    // Porthole holds tunnel sockets whenever connected; seeing your own proxy in the list is just confusing.
    "porthole",
];

pub fn is_known_app(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    KNOWN_APPS.iter().any(|k| lower.contains(k))
}

pub fn is_system_port(port: u16) -> bool {
    matches!(port, 1900 | 3702 | 5353 | 5355)
}

#[cfg(target_os = "linux")]
pub fn scan() -> Vec<ProcInfo> {
    if crate::hostside::contained()
        && let Some(procs) = remote::scan()
    {
        return procs;
    }
    linux::scan(std::process::id(), None)
}

/// `porthole --scan-ports <pid>`: one scan per line read, until the input closes. `pid` is the
/// Porthole that asks, whose own sockets are left out; so are those of whatever else holds our
/// input pipe, which names it where its pid means nothing to us (a Flatpak sandbox).
#[cfg(target_os = "linux")]
pub fn serve(asker: Option<u32>) -> u8 {
    use std::io::{BufRead, Write};
    let asker = asker.unwrap_or_else(std::process::id);
    let pipe = std::fs::read_link("/proc/self/fd/0").ok().and_then(|link| linux::pipe_inode(&link));
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        if line.is_err() || writeln!(out, "{}", remote::encode(&linux::scan(asker, pipe))).and_then(|()| out.flush()).is_err() {
            break;
        }
    }
    0
}

#[cfg(windows)]
pub fn scan() -> Vec<ProcInfo> {
    windows::scan()
}

#[cfg(target_os = "macos")]
pub fn scan() -> Vec<ProcInfo> {
    macos::scan()
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
pub fn scan() -> Vec<ProcInfo> {
    Vec::new()
}

/// In a Steam Linux Runtime container the kernel names no owner for a socket of a program outside
/// it, so the scan runs in a helper on the host, kept for the next one.
#[cfg(target_os = "linux")]
mod remote {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, ChildStdin, Stdio};
    use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
    use std::sync::Mutex;
    use std::time::Duration;

    use super::{PortInfo, PortProto, ProcInfo};

    struct Helper {
        child: Child,
        ask: ChildStdin,
        answers: Receiver<String>,
    }

    static HELPER: Mutex<Option<Helper>> = Mutex::new(None);
    /// The last answer, for a caller that finds a scan still under way.
    static LAST: Mutex<Vec<ProcInfo>> = Mutex::new(Vec::new());
    /// A helper silent for this long is given up; the next scan starts a new one.
    const STUCK: Duration = Duration::from_secs(15);

    pub fn scan() -> Option<Vec<ProcInfo>> {
        let Ok(mut slot) = HELPER.try_lock() else {
            return Some(LAST.lock().unwrap_or_else(|e| e.into_inner()).clone());
        };
        if slot.is_none() {
            *slot = start();
        }
        let helper = slot.as_mut()?;
        let asked = helper.ask.write_all(b"\n").and_then(|()| helper.ask.flush()).is_ok();
        let answer = asked.then(|| helper.answers.recv_timeout(STUCK));
        let procs = match &answer {
            Some(Ok(line)) => decode(line),
            _ => None,
        };
        match &procs {
            Some(procs) => LAST.lock().unwrap_or_else(|e| e.into_inner()).clone_from(procs),
            None => {
                if let Some(mut helper) = slot.take() {
                    let why = if matches!(answer, Some(Err(RecvTimeoutError::Timeout))) { "is stuck" } else { "stopped answering" };
                    crate::logbook::line(&format!("container: the port scan helper on the host {why}, ending it"));
                    // Its input closes with the handle dropped here, which ends a helper that a
                    // signal to the launcher's client would not reach.
                    let _ = helper.child.kill();
                    let _ = helper.child.wait();
                }
            }
        }
        procs
    }

    fn start() -> Option<Helper> {
        let exe = crate::exe::own_exe().ok()?;
        let mut command = crate::hostside::command(&exe);
        // Without a way out the same binary would only scan from in here again.
        if command.get_program() == exe.as_os_str() {
            return None;
        }
        // A Flatpak sandbox numbers its processes on its own: the helper knows us by the pipe.
        let asker = if crate::hostside::kind() == Some(crate::hostside::Kind::Flatpak) { 0 } else { std::process::id() };
        let mut child = command
            .args(["--scan-ports", &asker.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let ask = child.stdin.take()?;
        let out = BufReader::new(child.stdout.take()?);
        let (send, answers) = mpsc::channel();
        std::thread::Builder::new()
            .name("port-scan-helper".into())
            .spawn(move || {
                for line in out.lines() {
                    if line.is_err() || send.send(line.unwrap_or_default()).is_err() {
                        break;
                    }
                }
            })
            .ok()?;
        crate::logbook::line("container: the port scan runs in a helper on the host");
        Some(Helper { child, ask, answers })
    }

    pub fn encode(procs: &[ProcInfo]) -> String {
        let procs: Vec<serde_json::Value> = procs
            .iter()
            .map(|p| {
                let ports: Vec<serde_json::Value> =
                    p.ports.iter().map(|port| serde_json::json!([port.proto == PortProto::Udp, port.port, port.ip.to_string()])).collect();
                serde_json::json!({ "name": p.name, "key": p.track_key, "rss": p.rss_kb, "ports": ports })
            })
            .collect();
        serde_json::Value::Array(procs).to_string()
    }

    pub fn decode(line: &str) -> Option<Vec<ProcInfo>> {
        let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
        value
            .as_array()?
            .iter()
            .map(|p| {
                let ports = p["ports"]
                    .as_array()?
                    .iter()
                    .map(|port| {
                        Some(PortInfo {
                            proto: if port[0].as_bool()? { PortProto::Udp } else { PortProto::Tcp },
                            port: u16::try_from(port[1].as_u64()?).ok()?,
                            ip: port[2].as_str()?.parse().ok()?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?;
                Some(ProcInfo { name: p["name"].as_str()?.to_owned(), track_key: p["key"].as_str()?.to_owned(), rss_kb: p["rss"].as_u64()?, ports })
            })
            .collect()
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::fs;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    use super::{PortInfo, PortProto, ProcInfo};

    pub fn scan(own_pid: u32, shared_pipe: Option<u64>) -> Vec<ProcInfo> {
        // inode -> port info, from the kernel's socket tables
        let mut sockets: HashMap<u64, PortInfo> = HashMap::new();
        for (path, proto, listening_only) in [
            ("/proc/net/tcp", PortProto::Tcp, true),
            ("/proc/net/tcp6", PortProto::Tcp, true),
            ("/proc/net/udp", PortProto::Udp, false),
            ("/proc/net/udp6", PortProto::Udp, false),
        ] {
            parse_net(path, proto, listening_only, &mut sockets);
        }
        if sockets.is_empty() {
            return Vec::new();
        }

        // pid -> its listening ports, by matching socket inodes to open fds.
        let mut per_pid: HashMap<u32, Vec<PortInfo>> = HashMap::new();
        let mut ours = vec![own_pid];
        if let Ok(entries) = fs::read_dir("/proc") {
            for entry in entries.flatten() {
                let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok())
                else {
                    continue;
                };
                let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
                for fd in fds.flatten() {
                    let Ok(target) = fs::read_link(fd.path()) else { continue };
                    if let Some(inode) = socket_inode(&target)
                        && let Some(info) = sockets.get(&inode)
                    {
                        let ports = per_pid.entry(pid).or_default();
                        if !ports.contains(info) {
                            ports.push(*info);
                        }
                    }
                    if shared_pipe.is_some() && pipe_inode(&target) == shared_pipe {
                        ours.push(pid);
                    }
                }
            }
        }

        // Never offer Porthole's own transport sockets.
        for pid in ours {
            per_pid.remove(&pid);
        }

        // Only ports tied to a readable process are shown; one we cannot attribute (a root service,
        // or another PID namespace under a containerized Steam runtime) is dropped, not shown nameless.
        let mut procs: Vec<ProcInfo> = per_pid
            .into_iter()
            .map(|(pid, mut ports)| {
                ports.sort_by_key(|p| (p.proto == PortProto::Udp, p.port));
                let name = proc_display_name(pid);
                let track_key = track_key(pid).unwrap_or_else(|| name.clone());
                ProcInfo { name, track_key, rss_kb: proc_rss_kb(pid), ports }
            })
            .collect();
        procs.sort_by(|a, b| b.rss_kb.cmp(&a.rss_kb).then(a.name.cmp(&b.name)));
        procs
    }

    fn socket_inode(target: &std::path::Path) -> Option<u64> {
        target.to_str()?.strip_prefix("socket:[")?.strip_suffix(']')?.parse().ok()
    }

    pub fn pipe_inode(target: &std::path::Path) -> Option<u64> {
        target.to_str()?.strip_prefix("pipe:[")?.strip_suffix(']')?.parse().ok()
    }

    fn parse_net(path: &str, proto: PortProto, listening_only: bool, out: &mut HashMap<u64, PortInfo>) {
        let Ok(text) = fs::read_to_string(path) else { return };
        for line in text.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 10 {
                continue;
            }
            // local_address is hex "IP:PORT"; st is the socket state (hex)
            let Some((addr_hex, port_hex)) = f[1].split_once(':') else { continue };
            let Ok(port) = u16::from_str_radix(port_hex, 16) else { continue };
            if port == 0 {
                continue;
            }
            if listening_only && f[3] != "0A" {
                continue; // TCP: only LISTEN
            }
            let Ok(inode) = f[9].parse::<u64>() else { continue };
            if inode == 0 {
                continue;
            }
            let ip = parse_hex_ip(addr_hex);
            out.entry(inode).or_insert(PortInfo { proto, port, ip });
        }
    }

    /// /proc/net hex: IPv4 is 8 little-endian hex chars, IPv6 four little-endian 32-bit words.
    pub(super) fn parse_hex_ip(hex: &str) -> IpAddr {
        match hex.len() {
            8 => match u32::from_str_radix(hex, 16) {
                Ok(raw) => IpAddr::V4(Ipv4Addr::from(raw.swap_bytes())),
                Err(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            },
            32 => {
                let mut octets = [0u8; 16];
                for word in 0..4 {
                    let Ok(raw) = u32::from_str_radix(&hex[word * 8..word * 8 + 8], 16) else {
                        return IpAddr::V4(Ipv4Addr::UNSPECIFIED);
                    };
                    octets[word * 4..word * 4 + 4].copy_from_slice(&raw.to_le_bytes());
                }
                let v6 = Ipv6Addr::from(octets);
                // A dual-stack socket reports an IPv4 bind as ::ffff:a.b.c.d; fold it back so it dials over IPv4, which some stacks (Windows) refuse for a v4-mapped target.
                match v6.to_ipv4_mapped() {
                    Some(v4) => IpAddr::V4(v4),
                    None => IpAddr::V6(v6),
                }
            }
            _ => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        }
    }

    fn proc_name(pid: u32) -> String {
        fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| format!("pid {pid}"))
    }

    /// Browser children get generic comms like "Isolated Web Content"; the exe base groups them under
    /// the parent, so they hide with it.
    fn proc_display_name(pid: u32) -> String {
        let comm = proc_name(pid);
        if super::is_known_app(&comm) {
            return comm;
        }
        match exe_base(pid) {
            Some(exe) if super::is_known_app(&exe) => exe,
            _ => comm,
        }
    }

    /// Wine's loader runs every Windows game, so under Wine the key is the game's own exe.
    fn track_key(pid: u32) -> Option<String> {
        let exe = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        let exe = exe.to_string_lossy().trim_end_matches(" (deleted)").to_string();
        let base = exe.rsplit('/').next().unwrap_or(&exe).to_ascii_lowercase();
        let args: Vec<String> = fs::read(format!("/proc/{pid}/cmdline"))
            .map(|raw| raw.split(|&b| b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect())
            .unwrap_or_default();
        if base.starts_with("wine") {
            return Some(args.first().cloned().unwrap_or(exe));
        }
        Some(match super::is_shared_runtime(&base).then(|| super::program_argument(&args)).flatten() {
            Some(program) => format!("{exe}{}{program}", super::KEY_SEP),
            None => exe,
        })
    }

    fn exe_base(pid: u32) -> Option<String> {
        let target = fs::read_link(format!("/proc/{pid}/exe")).ok()?;
        let base = target.file_name()?.to_str()?;
        // A binary replaced on disk while running links to "<path> (deleted)".
        Some(base.trim_end_matches(" (deleted)").to_string())
    }

    fn proc_rss_kb(pid: u32) -> u64 {
        let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) else { return 0 };
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                return rest.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
            }
        }
        0
    }
}

#[cfg(windows)]
mod windows {
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr};
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM};
    use windows_sys::Win32::NetworkManagement::IpHelper::{
        GetExtendedTcpTable, GetExtendedUdpTable, MIB_TCPROW_OWNER_PID, MIB_TCPTABLE_OWNER_PID,
        MIB_UDPROW_OWNER_PID, MIB_UDPTABLE_OWNER_PID, TCP_TABLE_OWNER_PID_LISTENER,
        UDP_TABLE_OWNER_PID,
    };
    use windows_sys::Win32::Networking::WinSock::AF_INET;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible,
    };

    use super::{PortInfo, PortProto, ProcInfo};

    pub fn scan() -> Vec<ProcInfo> {
        let mut per_pid: HashMap<u32, Vec<PortInfo>> = HashMap::new();
        collect(true, &mut per_pid);
        collect(false, &mut per_pid);
        if per_pid.is_empty() {
            return Vec::new();
        }
        let titles = window_titles();
        let mut procs: Vec<ProcInfo> = per_pid
            .into_iter()
            .map(|(pid, mut ports)| {
                ports.sort_by_key(|p| (p.proto == PortProto::Udp, p.port));
                ports.dedup();
                let (exe, path, rss_kb) = process_info(pid);
                // A generic runtime exe (javaw.exe, python.exe) is uninformative, so prefer the window caption, often the actual game.
                let name = if is_generic_exe(&exe) {
                    titles.get(&pid).cloned().unwrap_or(exe)
                } else {
                    exe
                };
                // Not the program a runtime runs, as on Linux and macOS: that takes reading another
                // process's command line, which Windows' reputation check holds against us.
                let track_key = path.unwrap_or_else(|| name.clone());
                ProcInfo { name, track_key, rss_kb, ports }
            })
            .collect();
        procs.sort_by(|a, b| b.rss_kb.cmp(&a.rss_kb).then(a.name.cmp(&b.name)));
        procs
    }

    /// A count followed by a variable-length row array.
    fn collect(is_tcp: bool, out: &mut HashMap<u32, Vec<PortInfo>>) {
        let mut size: u32 = 0;
        unsafe {
            if is_tcp {
                GetExtendedTcpTable(
                    std::ptr::null_mut(),
                    &mut size,
                    0,
                    AF_INET as u32,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                );
            } else {
                GetExtendedUdpTable(
                    std::ptr::null_mut(),
                    &mut size,
                    0,
                    AF_INET as u32,
                    UDP_TABLE_OWNER_PID,
                    0,
                );
            }
        }
        if size == 0 {
            return;
        }
        let mut buf = vec![0u8; size as usize];
        let ret = unsafe {
            if is_tcp {
                GetExtendedTcpTable(
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    AF_INET as u32,
                    TCP_TABLE_OWNER_PID_LISTENER,
                    0,
                )
            } else {
                GetExtendedUdpTable(
                    buf.as_mut_ptr().cast(),
                    &mut size,
                    0,
                    AF_INET as u32,
                    UDP_TABLE_OWNER_PID,
                    0,
                )
            }
        };
        if ret != 0 {
            return;
        }

        unsafe {
            let (proto, count, rows_ptr): (PortProto, usize, *const ()) = if is_tcp {
                let table = buf.as_ptr() as *const MIB_TCPTABLE_OWNER_PID;
                (PortProto::Tcp, (*table).dwNumEntries as usize, std::ptr::addr_of!((*table).table).cast())
            } else {
                let table = buf.as_ptr() as *const MIB_UDPTABLE_OWNER_PID;
                (PortProto::Udp, (*table).dwNumEntries as usize, std::ptr::addr_of!((*table).table).cast())
            };
            for i in 0..count {
                let (port_raw, addr_raw, pid) = if is_tcp {
                    let row = &*(rows_ptr as *const MIB_TCPROW_OWNER_PID).add(i);
                    (row.dwLocalPort, row.dwLocalAddr, row.dwOwningPid)
                } else {
                    let row = &*(rows_ptr as *const MIB_UDPROW_OWNER_PID).add(i);
                    (row.dwLocalPort, row.dwLocalAddr, row.dwOwningPid)
                };
                // dwLocalPort holds the port in network byte order in its low word
                let port = u16::from_be(port_raw as u16);
                // dwLocalAddr holds the IPv4 address in network byte order
                let ip = IpAddr::V4(Ipv4Addr::from(u32::from_be(addr_raw)));
                if port != 0 {
                    out.entry(pid).or_default().push(PortInfo { proto, port, ip });
                }
            }
        }
    }

    /// Base name, full path, resident memory.
    fn process_info(pid: u32) -> (String, Option<String>, u64) {
        let fallback = format!("pid {pid}");
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return (fallback, None, 0);
            }
            let mut buf = [0u16; 260];
            let mut len = buf.len() as u32;
            let full = (QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0)
                .then(|| std::ffi::OsString::from_wide(&buf[..len as usize]).to_string_lossy().into_owned());
            let name = match &full {
                Some(path) => path.rsplit(['\\', '/']).next().unwrap_or(path).to_string(),
                None => fallback,
            };
            let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
            counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            let rss_kb = if K32GetProcessMemoryInfo(handle, &mut counters, counters.cb) != 0 {
                (counters.WorkingSetSize / 1024) as u64
            } else {
                0
            };
            CloseHandle(handle);
            (name, full, rss_kb)
        }
    }

    fn window_titles() -> HashMap<u32, String> {
        let mut map: HashMap<u32, String> = HashMap::new();
        unsafe {
            EnumWindows(Some(enum_proc), &mut map as *mut HashMap<u32, String> as LPARAM);
        }
        map
    }

    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            let map = &mut *(lparam as *mut HashMap<u32, String>);
            // Only real top-level app windows: visible and without an owner window.
            if IsWindowVisible(hwnd) == 0 || !GetWindow(hwnd, GW_OWNER).is_null() {
                return 1;
            }
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return 1;
            }
            let mut buf = vec![0u16; len as usize + 1];
            let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if got <= 0 {
                return 1;
            }
            let title = String::from_utf16_lossy(&buf[..got as usize]).trim().to_string();
            if title.is_empty() {
                return 1;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != 0 {
                // Keep the longest caption when a pid owns several windows (the main window usually has the fuller title).
                map.entry(pid)
                    .and_modify(|t| {
                        if title.len() > t.len() {
                            *t = title.clone();
                        }
                    })
                    .or_insert(title);
            }
            1
        }
    }

    fn is_generic_exe(name: &str) -> bool {
        matches!(
            name.to_ascii_lowercase().as_str(),
            "javaw.exe"
                | "java.exe"
                | "python.exe"
                | "pythonw.exe"
                | "python3.exe"
                | "node.exe"
                | "ruby.exe"
                | "perl.exe"
                | "mono.exe"
                | "dotnet.exe"
                | "love.exe"
                | "electron.exe"
                | "cmd.exe"
                | "conhost.exe"
        )
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    #[test]
    fn a_scan_survives_the_trip_from_the_host_helper() {
        let procs = vec![ProcInfo {
            name: "java \"x\"".into(),
            track_key: format!("/opt/jdk/bin/java{KEY_SEP}/srv/mc/server.jar"),
            rss_kb: 1 << 22,
            ports: vec![
                PortInfo { proto: PortProto::Tcp, port: 25565, ip: "0.0.0.0".parse().unwrap() },
                PortInfo { proto: PortProto::Udp, port: 19132, ip: "::".parse().unwrap() },
            ],
        }];
        assert_eq!(remote::decode(&remote::encode(&procs)), Some(procs));
        assert_eq!(remote::decode("[]"), Some(Vec::new()));
        assert_eq!(remote::decode("not a scan"), None);
    }

    use super::*;

    #[test]
    fn port_hints_label_only_generic_services_not_games() {
        assert_eq!(port_hint(5353, PortProto::Udp), Some("mDNS"));
        assert_eq!(port_hint(1900, PortProto::Udp), Some("SSDP discovery"));
        assert_eq!(port_hint(22, PortProto::Tcp), Some("SSH"));
        assert_eq!(port_hint(5432, PortProto::Tcp), Some("PostgreSQL"));
        assert_eq!(port_hint(25575, PortProto::Tcp), Some("RCON"));
        assert_eq!(port_hint(27017, PortProto::Udp), None); // mongodb is tcp only
        // Games are not guessed by port; the process name identifies the app.
        assert_eq!(port_hint(25565, PortProto::Tcp), None);
        assert_eq!(port_hint(7777, PortProto::Tcp), None);
        assert_eq!(port_hint(27036, PortProto::Udp), None);
        assert_eq!(port_hint(57621, PortProto::Udp), None);
        assert_eq!(port_hint(53272, PortProto::Udp), None);
    }

    #[test]
    fn known_game_ports_are_classified_and_sorted() {
        assert!(is_known_game_port(25565, PortProto::Tcp)); // Minecraft Java
        assert!(is_known_game_port(27015, PortProto::Udp)); // Source game
        assert!(is_known_game_port(34197, PortProto::Udp)); // Factorio
        assert!(is_known_game_port(3979, PortProto::Tcp)); // OpenTTD
        assert!(!is_known_game_port(25565, PortProto::Udp)); // MC Java is tcp
        assert!(!is_known_game_port(80, PortProto::Tcp)); // not a game
        assert!(!is_known_game_port(443, PortProto::Udp));
        // Ends of each table also guard the sort order: binary_search silently misses a port if the table is left unsorted.
        assert!(is_known_game_port(2302, PortProto::Udp)); // first udp
        assert!(is_known_game_port(34197, PortProto::Udp)); // last udp
        assert!(is_known_game_port(3977, PortProto::Tcp)); // first tcp
        assert!(is_known_game_port(42420, PortProto::Tcp)); // last tcp
    }

    #[test]
    fn known_app_new_markers() {
        assert!(is_known_app("librewolf"));
        assert!(is_known_app("WebKitWebProcess"));
        assert!(is_known_app("steam")); // the Steam client always runs beside Porthole
        assert!(is_known_app("steamwebhelper"));
        assert!(!is_known_app("Isolated Web Content")); // caught only via exe path
        assert!(!is_known_app("minecraft-server"));
    }

    #[test]
    fn a_runtimes_program_is_its_first_plain_argument() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(program_argument(&args(&["java", "-Xmx4G", "-jar", "server.jar", "nogui"])), Some("server.jar"));
        assert_eq!(program_argument(&args(&["java", "-cp", "lib/*", "net.Main"])), Some("net.Main"));
        assert_eq!(program_argument(&args(&["python3", "-u", "bot.py"])), Some("bot.py"));
        assert_eq!(program_argument(&args(&["python3", "-m", "http.server", "8000"])), Some("http.server"));
        assert_eq!(portable_key("/home/a/My Games/java\t/srv/mc/server.jar"), "java\tserver.jar");
        assert_eq!(portable_key("C:\\Games\\srcds.exe"), "srcds.exe");
        assert_eq!(program_argument(&args(&["node"])), None);
        assert!(is_shared_runtime("javaw.exe") && is_shared_runtime("python3.12") && !is_shared_runtime("srcds_linux"));
    }

    #[test]
        fn risky_ports_flagged() {
        use std::net::{IpAddr, Ipv4Addr};
        let tcp = |port| PortInfo { proto: PortProto::Tcp, port, ip: IpAddr::V4(Ipv4Addr::LOCALHOST) };
        let udp = |port| PortInfo { proto: PortProto::Udp, port, ip: IpAddr::V4(Ipv4Addr::LOCALHOST) };
        assert!(is_risky(&tcp(25575))); // minecraft rcon
        assert!(is_risky(&tcp(5432))); // postgres
        assert!(is_risky(&tcp(22))); // ssh
        assert!(is_risky(&tcp(27015))); // srcds rcon
        assert!(is_risky(&tcp(5005)) && is_risky(&tcp(9229)) && is_risky(&tcp(2375))); // debuggers, docker
        // The GoldSrc/Source game port shares 27015 over UDP and must stay clean.
        assert!(!is_risky(&udp(27015)));
        assert!(!is_risky(&tcp(25565))); // minecraft game
        assert!(!is_risky(&tcp(27016)));
    }

    #[test]
    fn background_ports_demoted() {
        use std::net::{IpAddr, Ipv4Addr};
        let udp = |port| PortInfo { proto: PortProto::Udp, port, ip: IpAddr::V4(Ipv4Addr::LOCALHOST) };
        let tcp = |port| PortInfo { proto: PortProto::Tcp, port, ip: IpAddr::V4(Ipv4Addr::LOCALHOST) };
        // An ephemeral UDP socket is still grouped under background in the display...
        assert!(is_background_port(&udp(56983)));
        assert!(is_ephemeral_udp(&udp(56983)));
        assert!(is_background_port(&udp(5353)));
        // Real game ports and TCP high ports: foreground.
        assert!(!is_background_port(&udp(19132))); // bedrock
        assert!(!is_background_port(&udp(27016)));
        assert!(!is_ephemeral_udp(&tcp(56983)));
        assert!(!is_background_port(&tcp(25565)));
        // ...but bulk "share all" KEEPS ephemeral UDP (it may be the game), and only skips
        // pure discovery sockets and risky admin ports.
        assert!(is_shareable(&udp(56983)));
        assert!(is_shareable(&udp(19132)));
        assert!(!is_shareable(&udp(5353))); // mDNS discovery
        assert!(!is_shareable(&tcp(22))); // ssh (risky)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn parse_hex_ip_decodes_bind_addresses() {
        use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
        assert_eq!(linux::parse_hex_ip("0100007F"), IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)));
        assert_eq!(linux::parse_hex_ip("00000000"), IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        assert_eq!(
            linux::parse_hex_ip("00000000000000000000000001000000"),
            IpAddr::V6(Ipv6Addr::LOCALHOST)
        );
        // A v4-mapped v6 bind (::ffff:127.0.0.1, as a dual-stack socket reports it) folds to IPv4.
        assert_eq!(
            linux::parse_hex_ip("0000000000000000FFFF00000100007F"),
            IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn scan_runs_and_is_sorted_by_ram() {
        let procs = scan();
        for w in procs.windows(2) {
            assert!(w[0].rss_kb >= w[1].rss_kb, "not sorted by RAM");
        }
    }
}

/// libproc, no lsof. As non-root it reveals only our own uid's sockets, like the Linux path.
/// 
/// The socket structs are transcribed byte-exact from <sys/proc_info.h>, which libc doesn't expose.
/// `soi_proto` is a trailing union whose pad is over-sized so our socket_fdinfo is never smaller
/// than the kernel's (biggest arm ~528 B), keeping the fixed-offset prefix correctly placed.
#[cfg(target_os = "macos")]
#[allow(non_camel_case_types, dead_code)]
mod macos {
    use std::collections::HashMap;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::os::raw::{c_int, c_void};

    use super::{PortInfo, PortProto, ProcInfo};

    // Constants from <sys/proc_info.h> that libc does not re-export.
    const PROC_ALL_PIDS: u32 = 1;
    const PROC_PIDFDSOCKETINFO: c_int = 3;
    const SOCKINFO_IN: c_int = 1;
    const SOCKINFO_TCP: c_int = 2;
    const TSI_S_LISTEN: c_int = 1;
    const INI_IPV4: u8 = 0x1;
    const INI_IPV6: u8 = 0x2;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct vinfo_stat {
        vst_dev: u32,
        vst_mode: u16,
        vst_nlink: u16,
        vst_ino: u64,
        vst_uid: u32,
        vst_gid: u32,
        vst_atime: i64,
        vst_atimensec: i64,
        vst_mtime: i64,
        vst_mtimensec: i64,
        vst_ctime: i64,
        vst_ctimensec: i64,
        vst_birthtime: i64,
        vst_birthtimensec: i64,
        vst_size: i64,
        vst_blocks: i64,
        vst_blksize: i32,
        vst_flags: u32,
        vst_gen: u32,
        vst_rdev: u32,
        vst_qspare: [i64; 2],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct sockbuf_info {
        sbi_cc: u32,
        sbi_hiwat: u32,
        sbi_mbcnt: u32,
        sbi_mbmax: u32,
        sbi_lowat: u32,
        sbi_flags: i16,
        sbi_timeo: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct in4in6_v4 {
        in4_tos: u8,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct in6_extra {
        in6_hlim: u8,
        in6_cksum: c_int,
        in6_ifindex: u16,
        in6_hops: i16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct in_sockinfo {
        insi_fport: c_int,
        insi_lport: c_int,
        insi_gencnt: u64,
        insi_flags: u32,
        insi_flow: u32,
        insi_vflag: u8,
        insi_ip_ttl: u8,
        rfu_1: u32,
        // union { in4in6_addr; in6_addr } - 16 bytes either way (foreign then local address).
        insi_faddr: [u8; 16],
        insi_laddr: [u8; 16],
        insi_v4: in4in6_v4,
        insi_v6: in6_extra,
    }

    // Only the fields we read; the trailing tcp members live inside the padded union below.
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct tcp_sockinfo {
        tcpsi_ini: in_sockinfo,
        tcpsi_state: c_int,
    }

    // `_pad` keeps this union at least as large as the kernel's (largest arm ~528 B) so the buffer
    // is never under-sized; the u64 in `in_sockinfo` gives it the C union's 8-byte alignment.
    #[repr(C)]
    #[derive(Clone, Copy)]
    union soi_proto {
        pri_in: in_sockinfo,
        pri_tcp: tcp_sockinfo,
        _pad: [u8; 640],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct socket_info {
        soi_stat: vinfo_stat,
        soi_so: u64,
        soi_pcb: u64,
        soi_type: c_int,
        soi_protocol: c_int,
        soi_family: c_int,
        soi_options: i16,
        soi_linger: i16,
        soi_state: i16,
        soi_qlen: i16,
        soi_incqlen: i16,
        soi_qlimit: i16,
        soi_timeo: i16,
        soi_error: u16,
        soi_oobmark: u32,
        soi_rcv: sockbuf_info,
        soi_snd: sockbuf_info,
        soi_kind: c_int,
        rfu_1: u32,
        soi_proto: soi_proto,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct proc_fileinfo {
        fi_openflags: u32,
        fi_status: u32,
        fi_offset: i64,
        fi_type: i32,
        fi_guardflags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct socket_fdinfo {
        pfi: proc_fileinfo,
        psi: socket_info,
    }

    pub fn scan() -> Vec<ProcInfo> {
        let own_pid = std::process::id() as c_int;
        let mut per_pid: HashMap<c_int, Vec<PortInfo>> = HashMap::new();
        for pid in list_pids() {
            if pid <= 0 || pid == own_pid {
                continue; // never offer Porthole's own transport sockets
            }
            let ports = ports_for_pid(pid);
            if !ports.is_empty() {
                per_pid.insert(pid, ports);
            }
        }

        let mut procs: Vec<ProcInfo> = per_pid
            .into_iter()
            .map(|(pid, ports)| {
                let name = proc_display_name(pid);
                let track_key = match exe_path(pid) {
                    Some(path) => {
                        let base = path.rsplit('/').next().unwrap_or(&path).to_string();
                        let args = command_line(pid);
                        match super::is_shared_runtime(&base).then(|| super::program_argument(&args)).flatten() {
                            Some(program) => format!("{path}{}{program}", super::KEY_SEP),
                            None => path,
                        }
                    }
                    None => name.clone(),
                };
                ProcInfo { name, track_key, rss_kb: proc_rss_kb(pid), ports }
            })
            .collect();
        procs.sort_by(|a, b| b.rss_kb.cmp(&a.rss_kb).then(a.name.cmp(&b.name)));
        procs
    }

    fn list_pids() -> Vec<c_int> {
        let each = std::mem::size_of::<c_int>() as c_int;
        let need = unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
        if need <= 0 {
            return Vec::new();
        }
        let mut pids = vec![0 as c_int; (need / each) as usize + 32];
        let got =
            unsafe { libc::proc_listpids(PROC_ALL_PIDS, 0, pids.as_mut_ptr().cast(), (pids.len() as c_int) * each) };
        if got <= 0 {
            return Vec::new();
        }
        pids.truncate(((got / each) as usize).min(pids.len()));
        pids
    }

    fn ports_for_pid(pid: c_int) -> Vec<PortInfo> {
        let each = std::mem::size_of::<libc::proc_fdinfo>() as c_int;
        let need = unsafe { libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        if need <= 0 {
            return Vec::new(); // no fds, or a process we cannot inspect (another uid / root daemon)
        }
        let mut fds = vec![libc::proc_fdinfo { proc_fd: 0, proc_fdtype: 0 }; (need / each) as usize + 16];
        let got = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDLISTFDS, 0, fds.as_mut_ptr().cast(), (fds.len() as c_int) * each)
        };
        if got <= 0 {
            return Vec::new();
        }
        let mut ports: Vec<PortInfo> = Vec::new();
        for fd in &fds[..((got / each) as usize).min(fds.len())] {
            if fd.proc_fdtype != libc::PROX_FDTYPE_SOCKET as u32 {
                continue;
            }
            if let Some(info) = socket_port(pid, fd.proc_fd) {
                if !ports.contains(&info) {
                    ports.push(info);
                }
            }
        }
        // TCP before UDP, then by port - same ordering the Linux path presents.
        ports.sort_by_key(|p| (p.proto == PortProto::Udp, p.port));
        ports
    }

    fn socket_port(pid: c_int, fd: c_int) -> Option<PortInfo> {
        let mut si: socket_fdinfo = unsafe { std::mem::zeroed() };
        let ret = unsafe {
            libc::proc_pidfdinfo(
                pid,
                fd,
                PROC_PIDFDSOCKETINFO,
                (&mut si as *mut socket_fdinfo).cast::<c_void>(),
                std::mem::size_of::<socket_fdinfo>() as c_int,
            )
        };
        if ret <= 0 {
            return None; // not a socket we can read (kernel returns the filled size, <= 0 on failure)
        }
        let psi = &si.psi;
        // SAFETY: the union arm is selected by soi_kind, exactly the tag the kernel wrote.
        let (proto, ini) = unsafe {
            match psi.soi_kind {
                SOCKINFO_TCP => {
                    if psi.soi_proto.pri_tcp.tcpsi_state != TSI_S_LISTEN {
                        return None; // only listening TCP sockets, like /proc st==0A
                    }
                    (PortProto::Tcp, psi.soi_proto.pri_tcp.tcpsi_ini)
                }
                SOCKINFO_IN if psi.soi_protocol == libc::IPPROTO_UDP => {
                    (PortProto::Udp, psi.soi_proto.pri_in)
                }
                _ => return None,
            }
        };
        // insi_lport holds the port in network byte order in its low 16 bits (ntohs).
        let port = u16::from_be(ini.insi_lport as u16);
        if port == 0 {
            return None;
        }
        Some(PortInfo { proto, port, ip: laddr_ip(&ini) })
    }

    fn laddr_ip(ini: &in_sockinfo) -> IpAddr {
        let b = ini.insi_laddr;
        if ini.insi_vflag & INI_IPV6 != 0 && ini.insi_vflag & INI_IPV4 == 0 {
            let v6 = Ipv6Addr::from(b);
            // Fold a v4-mapped v6 bind (::ffff:a.b.c.d) back to plain IPv4, matching the Linux path.
            match v6.to_ipv4_mapped() {
                Some(v4) => IpAddr::V4(v4),
                None => IpAddr::V6(v6),
            }
        } else {
            // IPv4 sits in the low 4 bytes of the in4in6_addr (i46a_addr4), network order = a.b.c.d.
            IpAddr::V4(Ipv4Addr::new(b[12], b[13], b[14], b[15]))
        }
    }

    /// The exe base when the accounting name hides a known app (browser/helper children).
    fn proc_display_name(pid: c_int) -> String {
        let comm = short_name(pid);
        if super::is_known_app(&comm) {
            return comm;
        }
        match exe_base(pid) {
            Some(exe) if super::is_known_app(&exe) => exe,
            Some(exe) if comm.is_empty() => exe,
            _ if comm.is_empty() => format!("pid {pid}"),
            _ => comm,
        }
    }

    fn short_name(pid: c_int) -> String {
        let mut buf = [0u8; 256];
        let n = unsafe { libc::proc_name(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n <= 0 {
            return String::new();
        }
        String::from_utf8_lossy(&buf[..n as usize]).into_owned()
    }

    /// KERN_PROCARGS2: argc, the exec path, padding, then argc NUL-terminated arguments. Empty
    /// for a process of another user, which macOS will not show.
    fn command_line(pid: c_int) -> Vec<String> {
        let mut argmax: c_int = 0;
        let mut size = std::mem::size_of::<c_int>();
        let mut mib = [libc::CTL_KERN, libc::KERN_ARGMAX];
        // SAFETY: sysctl writes at most `size` bytes into the buffers passed with their lengths.
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 2, (&mut argmax as *mut c_int).cast(), &mut size, std::ptr::null_mut(), 0) } != 0
            || argmax <= 0
        {
            return Vec::new();
        }
        let mut buf = vec![0u8; argmax as usize];
        let mut size = buf.len();
        let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
        // SAFETY: as above.
        if unsafe { libc::sysctl(mib.as_mut_ptr(), 3, buf.as_mut_ptr().cast(), &mut size, std::ptr::null_mut(), 0) } != 0
            || size < 4
        {
            return Vec::new();
        }
        let buf = &buf[..size];
        let argc = i32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]).max(0) as usize;
        let mut parts = buf[4..].split(|&b| b == 0).filter(|p| !p.is_empty());
        parts.next();
        parts.take(argc).map(|p| String::from_utf8_lossy(p).into_owned()).collect()
    }

    fn exe_path(pid: c_int) -> Option<String> {
        let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        (n > 0).then(|| String::from_utf8_lossy(&buf[..n as usize]).into_owned())
    }

    fn exe_base(pid: c_int) -> Option<String> {
        let mut buf = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
        if n <= 0 {
            return None;
        }
        let path = String::from_utf8_lossy(&buf[..n as usize]).into_owned();
        std::path::Path::new(&path).file_name()?.to_str().map(str::to_string)
    }

    fn proc_rss_kb(pid: c_int) -> u64 {
        let mut ti: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
        let sz = std::mem::size_of::<libc::proc_taskinfo>() as c_int;
        let r = unsafe {
            libc::proc_pidinfo(pid, libc::PROC_PIDTASKINFO, 0, (&mut ti as *mut libc::proc_taskinfo).cast::<c_void>(), sz)
        };
        if r >= sz {
            ti.pti_resident_size / 1024
        } else {
            0
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn scan_runs_and_is_sorted_by_ram() {
            let procs = super::scan();
            for w in procs.windows(2) {
                assert!(w[0].rss_kb >= w[1].rss_kb, "not sorted by RAM");
            }
        }
    }
}
