//! The virtual adapter, one backend per OS: open creates and configures it, close undoes what
//! does not vanish with it. Linux tap (or tun with --l3), Windows tap, macOS utun (IP only).

use std::io;
use std::net::Ipv4Addr;

#[cfg(target_os = "linux")]
pub use linux::{is_privileged, open};

#[cfg(target_os = "windows")]
pub use windows::{install_adapter, is_privileged, open, own_path, remove_adapter};

#[cfg(target_os = "macos")]
pub use macos::{is_privileged, open};

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
pub use other::{is_privileged, open};

#[cfg(not(target_os = "windows"))]
pub fn install_adapter(_name: &str) -> io::Result<String> {
    Err(io::Error::other("nothing to install on this system: the adapter is created when you join and removed when you leave"))
}

#[cfg(not(target_os = "windows"))]
pub fn remove_adapter(_name: &str) -> io::Result<String> {
    Err(io::Error::other("nothing to remove on this system: the adapter only exists while you are on the LAN"))
}

pub struct Adapter {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    file: std::fs::File,
    #[cfg(target_os = "windows")]
    tap: windows::Tap,
    name: String,
    discovery: bool,
    l3: bool,
    /// An Ethernet adapter's own MAC, when known; a tun has none.
    mac: Option<[u8; 6]>,
    /// Discovery routes this adapter holds: the route, the address that looks it up, and the
    /// interface it was taken from (None: added by us), to hand back on close.
    #[cfg(target_os = "macos")]
    taken: Vec<(Vec<&'static str>, &'static str, Option<String>)>,
    /// Discovery routing's copy of this Mac's limited broadcasts, taken once by the thread that reads it.
    #[cfg(target_os = "macos")]
    broadcasts: std::sync::Mutex<Option<macos::BroadcastTap>>,
    pub notes: Vec<String>,
}

impl Adapter {
    /// Discovery routing's broadcast copies (macOS), for one reader thread to take.
    #[cfg(target_os = "macos")]
    pub fn take_broadcasts(&self) -> Option<macos::BroadcastTap> {
        self.broadcasts.lock().ok()?.take()
    }

    pub fn is_l3(&self) -> bool {
        self.l3
    }

    pub fn mac(&self) -> Option<[u8; 6]> {
        self.mac
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    #[cfg(target_os = "linux")]
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        use std::io::Read;
        (&self.file).read(buf)
    }

    #[cfg(target_os = "linux")]
    pub fn write(&self, frame: &[u8]) -> io::Result<()> {
        use std::io::Write;
        (&self.file).write_all(frame)
    }

    /// utun packets carry a four-byte address family in front, stripped here.
    #[cfg(target_os = "macos")]
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        use std::io::Read;
        let mut raw = [0u8; 4 + 2048];
        let n = (&self.file).read(&mut raw)?;
        if n < 4 {
            return Ok(0);
        }
        let n = (n - 4).min(buf.len());
        buf[..n].copy_from_slice(&raw[4..4 + n]);
        Ok(n)
    }

    #[cfg(target_os = "macos")]
    pub fn write(&self, packet: &[u8]) -> io::Result<()> {
        use std::io::Write;
        let mut raw = Vec::with_capacity(4 + packet.len());
        raw.extend_from_slice(&(libc::AF_INET as u32).to_be_bytes());
        raw.extend_from_slice(packet);
        (&self.file).write_all(&raw)
    }

    #[cfg(target_os = "windows")]
    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        self.tap.read(buf)
    }

    #[cfg(target_os = "windows")]
    pub fn write(&self, frame: &[u8]) -> io::Result<()> {
        self.tap.write(frame)
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    pub fn read(&self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("no adapter on this OS yet"))
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    pub fn write(&self, _frame: &[u8]) -> io::Result<()> {
        Err(io::Error::other("no adapter on this OS yet"))
    }

    /// The adapter vanishes when its descriptor closes, so this only undoes the discovery routes; a
    /// crash leaves nothing behind but these and the firewall chain (which the next run replaces).
    #[cfg(target_os = "linux")]
    pub fn close(&self) {
        if self.discovery {
            sh("ip", &["route", "del", "255.255.255.255/32", "dev", &self.name]);
            sh("ip", &["route", "del", "224.0.0.0/4", "dev", &self.name]);
        }
    }

    /// The routes go with the interface when its descriptor closes; removed anyway so a
    /// lingering descriptor cannot keep them.
    #[cfg(target_os = "macos")]
    pub fn close(&self) {
        if !self.discovery {
            return;
        }
        for (dest, probe, previous) in &self.taken {
            // `route delete` ignores the interface it is given: a route someone else has taken
            // since (another LAN, the system) must be left alone.
            if macos::interface_of(probe).as_deref() != Some(self.name.as_str()) {
                continue;
            }
            let Some(previous) = previous else {
                sh_quiet("route", &[&["-q", "-n", "delete"][..], dest].concat());
                continue;
            };
            let back = [&dest[..], &["-interface", previous]].concat();
            if !sh_quiet("route", &[&["-q", "-n", "change"][..], &back].concat()) {
                sh_quiet("route", &[&["-q", "-n", "add"][..], &back].concat());
            }
        }
    }

    /// Undoes the discovery routes and unplugs the adapter, which stays installed (unplugged) for next
    /// time; a crash unplugs it too, since the driver drops the link when its handle closes.
    #[cfg(target_os = "windows")]
    pub fn close(&self) {
        if self.discovery {
            sh("netsh", &["interface", "ipv4", "set", "interface", &self.name, "metric=automatic"]);
        }
        let _ = self.tap.set_media_status(false);
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    pub fn close(&self) {
        let _ = (&self.name, self.discovery);
    }
}

pub(crate) fn sh(program: &str, args: &[&str]) -> bool {
    run_tool(program, args, true)
}

pub(crate) fn sh_quiet(program: &str, args: &[&str]) -> bool {
    run_tool(program, args, false)
}

fn tool(program: &str, args: &[&str]) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

fn run_tool(program: &str, args: &[&str], report: bool) -> bool {
    match tool(program, args).output() {
        Ok(out) if out.status.success() => true,
        Ok(out) => {
            if report {
                // netsh prints its errors to stdout.
                let said = if out.stderr.iter().all(u8::is_ascii_whitespace) { &out.stdout } else { &out.stderr };
                say!("porthole-lan: {program} {}: {}", args.join(" "), console_text(said).trim());
            }
            false
        }
        Err(e) => {
            if report {
                say!("porthole-lan: {program}: {e}");
            }
            false
        }
    }
}

/// netsh and other console tools write the OEM code page on Windows; PowerShell told to write
/// UTF-8 does, so valid UTF-8 is taken as it is.
fn console_text(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Globalization::{CP_OEMCP, MultiByteToWideChar};
        let len = bytes.len() as i32;
        // SAFETY: the input slice is valid for `len` bytes; the first call only measures.
        let needed = unsafe { MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0) };
        if needed > 0 {
            let mut wide = vec![0u16; needed as usize];
            // SAFETY: `wide` holds `needed` units, as the first call asked for.
            let got = unsafe { MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), needed) };
            return String::from_utf16_lossy(&wide[..got.max(0) as usize]);
        }
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// One line of the adapter's bindings, as `id|True|name`.
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, PartialEq)]
struct Binding {
    id: String,
    enabled: bool,
    name: String,
}

#[cfg(any(target_os = "windows", test))]
impl Binding {
    fn parse(line: &str) -> Option<Binding> {
        let mut parts = line.trim().splitn(3, '|');
        let id = parts.next().filter(|id| !id.is_empty())?.to_owned();
        let enabled = parts.next()?.eq_ignore_ascii_case("true");
        Some(Binding { id, enabled, name: parts.next().unwrap_or_default().to_owned() })
    }

    /// Microsoft's own components are ms_* and, for the Hyper-V switch, vms_*.
    fn is_third_party(&self) -> bool {
        let id = self.id.to_ascii_lowercase();
        !id.starts_with("ms_") && !id.starts_with("vms_")
    }
}

pub fn split_cidr(addr: &str) -> Option<(Ipv4Addr, u8)> {
    let (ip, bits) = addr.split_once('/')?;
    let bits: u8 = bits.parse().ok()?;
    if bits > 32 {
        return None;
    }
    ip.parse().ok().map(|ip| (ip, bits))
}

pub(crate) fn mask_of(bits: u8) -> Ipv4Addr {
    Ipv4Addr::from(if bits == 0 { 0 } else { u32::MAX << (32 - bits) })
}

pub fn subnet_of(addr: &str) -> Option<String> {
    let (ip, bits) = split_cidr(addr)?;
    Some(format!("{}/{bits}", network_of(ip, bits)))
}

/// Another Porthole here in the same lobby already put this machine on that LAN.
pub fn lan_holder(addr: &str) -> Option<(String, Ipv4Addr)> {
    on_subnet(addr).into_iter().find(|(name, _)| is_tunnel(name))
}

/// A real network of this machine already on the LAN's subnet: joining would fight it for the route.
pub fn subnet_in_use(addr: &str) -> Option<(String, Ipv4Addr)> {
    on_subnet(addr).into_iter().find(|(name, _)| !is_tunnel(name))
}

fn on_subnet(addr: &str) -> Vec<(String, Ipv4Addr)> {
    let Some((ip, bits)) = split_cidr(addr) else { return Vec::new() };
    let net = network_of(ip, bits);
    local_v4().into_iter().filter(|(_, a)| network_of(*a, bits) == net).collect()
}

/// Porthole's adapter is a tap or tun on Linux and a utun on macOS; a NIC or bridge never is.
fn is_tunnel(name: &str) -> bool {
    if cfg!(target_os = "linux") {
        std::path::Path::new("/sys/class/net").join(name).join("tun_flags").exists()
    } else {
        cfg!(target_os = "macos") && name.starts_with("utun")
    }
}

/// Empty on Windows: a second Porthole there cannot open the named adapter at all.
fn local_v4() -> Vec<(String, Ipv4Addr)> {
    let tool = if cfg!(target_os = "linux") {
        std::process::Command::new("ip").args(["-4", "-o", "addr", "show"]).output()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("ifconfig").output()
    } else {
        return Vec::new();
    };
    let Ok(out) = tool else { return Vec::new() };
    parse_v4(&String::from_utf8_lossy(&out.stdout))
}

/// Reads `ip -4 -o addr show` lines or `ifconfig` blocks.
fn parse_v4(text: &str) -> Vec<(String, Ipv4Addr)> {
    let mut found = Vec::new();
    let mut iface = String::new();
    for line in text.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if !line.starts_with(char::is_whitespace) {
            if let Some(first) = words.first() {
                iface = first.trim_end_matches(':').to_owned();
            }
        }
        if let Some(at) = words.iter().position(|w| *w == "inet") {
            // `ip -o` puts the name second ("3: eth0 inet ...").
            let name = if words.first().is_some_and(|w| w.ends_with(':') && w[..w.len() - 1].bytes().all(|b| b.is_ascii_digit())) {
                words.get(1).map(|w| w.to_string()).unwrap_or_default()
            } else {
                iface.clone()
            };
            if let Some(ip) = words.get(at + 1).and_then(|w| w.split('/').next()?.parse().ok()) {
                found.push((name, ip));
            }
        }
    }
    found
}

/// Skips names another Porthole here holds for another lobby.
pub fn free_name(wanted: &str) -> String {
    if !cfg!(target_os = "linux") {
        return wanted.to_owned();
    }
    let taken = |name: &str| std::path::Path::new("/sys/class/net").join(name).exists();
    if !taken(wanted) {
        return wanted.to_owned();
    }
    let stem = wanted.trim_end_matches(|c: char| c.is_ascii_digit());
    (1..8).map(|n| format!("{stem}{n}")).find(|n| !taken(n)).unwrap_or_else(|| wanted.to_owned())
}

fn network_of(ip: Ipv4Addr, bits: u8) -> Ipv4Addr {
    Ipv4Addr::from(u32::from(ip) & u32::from(mask_of(bits)))
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{sh, Adapter};
    use std::io;
    use std::os::fd::FromRawFd;

    const TUNSETIFF: libc::c_ulong = 0x4004_54ca;

    pub fn is_privileged() -> bool {
        unsafe { libc::geteuid() == 0 }
    }

    pub fn open(name: &str, addr: &str, mtu: u16, discovery: bool, _private_network: bool, _turn_off_filters: bool, l3: bool) -> io::Result<Adapter> {
        let path = std::ffi::CString::new("/dev/net/tun").unwrap();
        let fd = unsafe { libc::open(path.as_ptr(), libc::O_RDWR | libc::O_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { std::fs::File::from_raw_fd(fd) };

        let mut ifr: libc::ifreq = unsafe { std::mem::zeroed() };
        for (dst, src) in ifr.ifr_name.iter_mut().zip(name.bytes()) {
            *dst = src as libc::c_char;
        }
        let kind = if l3 { libc::IFF_TUN } else { libc::IFF_TAP };
        ifr.ifr_ifru.ifru_flags = (kind | libc::IFF_NO_PI) as libc::c_short;
        if unsafe { libc::ioctl(fd, TUNSETIFF as _, &ifr) } < 0 {
            return Err(io::Error::last_os_error());
        }

        let mut notes = Vec::new();
        // The address decides the MAC, so the other members' ARP caches and switch tables stay
        // right across a rejoin.
        let mut mac = None;
        if !l3 {
            let (ip, _) = super::split_cidr(addr).ok_or_else(|| io::Error::other("--addr must be ip/prefix"))?;
            let wanted = crate::framer::mac_for(ip);
            if sh("ip", &["link", "set", "dev", name, "address", &crate::framer::mac_text(wanted)]) {
                mac = Some(wanted);
            } else {
                notes.push("could not set the adapter's MAC address; it keeps a random one".to_owned());
            }
        }
        let mtu_s = mtu.to_string();
        if !sh("ip", &["link", "set", "dev", name, "mtu", &mtu_s, "up"]) {
            return Err(io::Error::other("could not bring the adapter up"));
        }
        if !sh("ip", &["addr", "replace", addr, "dev", name]) {
            return Err(io::Error::other("could not assign the address"));
        }
        if discovery {
            sh("ip", &["route", "replace", "255.255.255.255/32", "dev", name]);
            sh("ip", &["route", "replace", "224.0.0.0/4", "dev", name]);
        }
        Ok(Adapter { file, name: name.to_owned(), discovery, l3, mac, notes })
    }
}

/// macOS utun: IP only (no tap without a kernel extension), so a Mac is always an L3 member.
/// The system picks the name (utunN); --name is not honoured.
#[cfg(target_os = "macos")]
pub(crate) mod macos {
    use super::{mask_of, network_of, sh, split_cidr, Adapter};
    use std::ffi::c_void;
    use std::io;
    use std::os::fd::FromRawFd;

    pub fn is_privileged() -> bool {
        unsafe { libc::geteuid() == 0 }
    }

    pub fn open(_name: &str, addr: &str, mtu: u16, discovery: bool, _private_network: bool, _turn_off_filters: bool, l3: bool) -> io::Result<Adapter> {
        if !l3 {
            return Err(io::Error::other("macOS has no Ethernet (tap) adapter; run with --l3"));
        }
        let (ip, bits) = split_cidr(addr).ok_or_else(|| io::Error::other("--addr must be ip/prefix"))?;
        let fd = unsafe { libc::socket(libc::PF_SYSTEM, libc::SOCK_DGRAM, libc::SYSPROTO_CONTROL) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { std::fs::File::from_raw_fd(fd) };
        let mut info: libc::ctl_info = unsafe { std::mem::zeroed() };
        for (dst, src) in info.ctl_name.iter_mut().zip(b"com.apple.net.utun_control".iter()) {
            *dst = *src as libc::c_char;
        }
        if unsafe { libc::ioctl(fd, libc::CTLIOCGINFO, &mut info) } < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut control: libc::sockaddr_ctl = unsafe { std::mem::zeroed() };
        control.sc_len = std::mem::size_of::<libc::sockaddr_ctl>() as u8;
        control.sc_family = libc::AF_SYSTEM as u8;
        control.ss_sysaddr = libc::AF_SYS_CONTROL as u16;
        control.sc_id = info.ctl_id;
        // Unit 0: the next free utun.
        control.sc_unit = 0;
        let connected = unsafe {
            libc::connect(
                fd,
                &control as *const libc::sockaddr_ctl as *const libc::sockaddr,
                std::mem::size_of::<libc::sockaddr_ctl>() as libc::socklen_t,
            )
        };
        if connected < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut raw_name = [0u8; 32];
        let mut len = raw_name.len() as libc::socklen_t;
        let got = unsafe {
            libc::getsockopt(fd, libc::SYSPROTO_CONTROL, libc::UTUN_OPT_IFNAME, raw_name.as_mut_ptr() as *mut c_void, &mut len)
        };
        if got < 0 {
            return Err(io::Error::last_os_error());
        }
        let end = raw_name.iter().position(|&b| b == 0).unwrap_or(raw_name.len());
        let name = String::from_utf8_lossy(&raw_name[..end]).into_owned();

        let ip_s = ip.to_string();
        let mask = mask_of(bits).to_string();
        if !sh("ifconfig", &[&name, &ip_s, &ip_s, "netmask", &mask, "mtu", &mtu.to_string(), "up"]) {
            return Err(io::Error::other("could not assign the address"));
        }
        let subnet = format!("{}/{bits}", network_of(ip, bits));
        if !sh("route", &["-q", "-n", "add", "-net", &subnet, "-interface", &name]) {
            return Err(io::Error::other("could not route the subnet to the adapter"));
        }
        let mut notes = Vec::new();
        let mut taken = Vec::new();
        let mut broadcasts = None;
        if discovery {
            // Multicast can be routed into the tun. A broadcast cannot: macOS marks a route to
            // 255.255.255.255 as a broadcast route and then refuses to send on a utun (no
            // IFF_BROADCAST), which breaks broadcast for every program. So broadcasts keep going
            // out the real interface, and a copy of each is taken off it for the LAN.
            let dest = vec!["-net", "224.0.0.0/4"];
            if let Some(previous) = take_route(&dest, "224.0.0.251", &name, &mut notes) {
                taken.push((dest, "224.0.0.251", previous));
            }
            broadcasts = BroadcastTap::open(ip, &mut notes);
        }
        Ok(Adapter { file, name, discovery, l3: true, mac: None, notes, taken, broadcasts: std::sync::Mutex::new(broadcasts) })
    }

    /// A BPF reader on the interface broadcasts leave by: it sees the UDP broadcasts this Mac
    /// sends (to 255.255.255.255 or that network's own broadcast address) and hands each one
    /// back as from our LAN address, to everyone on the LAN.
    pub struct BroadcastTap {
        file: std::fs::File,
        lan: std::net::Ipv4Addr,
        buf: Vec<u8>,
        ready: std::collections::VecDeque<Vec<u8>>,
    }

    #[repr(C)]
    struct BpfInsn {
        code: u16,
        jt: u8,
        jf: u8,
        k: u32,
    }

    #[repr(C)]
    struct BpfProgram {
        len: libc::c_uint,
        insns: *const BpfInsn,
    }

    const BPF_BUFFER: usize = 65536;

    impl BroadcastTap {
        pub fn open(lan: std::net::Ipv4Addr, notes: &mut Vec<String>) -> Option<BroadcastTap> {
            let Some(iface) = interface_of("255.255.255.255") else {
                notes.push("discovery routing: no interface for broadcasts".into());
                return None;
            };
            let Some((local, directed)) = address_of(&iface) else {
                notes.push(format!("discovery routing: {iface} has no IPv4 address"));
                return None;
            };
            match Self::attach(&iface, local, directed) {
                Ok(file) => {
                    notes.push(format!("discovery routing: broadcasts from {iface} go to the LAN too"));
                    Some(BroadcastTap { file, lan, buf: vec![0; BPF_BUFFER], ready: Default::default() })
                }
                Err(e) => {
                    notes.push(format!("discovery routing: cannot watch {iface} for broadcasts: {e}"));
                    None
                }
            }
        }

        fn attach(iface: &str, local: std::net::Ipv4Addr, directed: std::net::Ipv4Addr) -> io::Result<std::fs::File> {
            use std::os::fd::AsRawFd;
            let file = (0..256)
                .find_map(|n| std::fs::OpenOptions::new().read(true).open(format!("/dev/bpf{n}")).ok())
                .ok_or_else(|| io::Error::other("no free /dev/bpf device"))?;
            let fd = file.as_raw_fd();
            let mut len: libc::c_uint = BPF_BUFFER as libc::c_uint;
            let one: libc::c_uint = 1;
            let mut req: libc::ifreq = unsafe { std::mem::zeroed() };
            for (dst, src) in req.ifr_name.iter_mut().zip(iface.bytes()) {
                *dst = src as libc::c_char;
            }
            let mut dlt: libc::c_uint = 0;
            // Only Ethernet framing is parsed below; Wi-Fi shows as Ethernet on macOS.
            unsafe {
                if libc::ioctl(fd, libc::BIOCSBLEN, &mut len) < 0
                    || libc::ioctl(fd, libc::BIOCSETIF, &req) < 0
                    || libc::ioctl(fd, libc::BIOCIMMEDIATE, &one) < 0
                    || libc::ioctl(fd, libc::BIOCSSEESENT, &one) < 0
                    || libc::ioctl(fd, libc::BIOCGDLT, &mut dlt) < 0
                {
                    return Err(io::Error::last_os_error());
                }
            }
            if dlt != libc::DLT_EN10MB {
                return Err(io::Error::other(format!("{iface} is not Ethernet")));
            }
            // IPv4, UDP, from this machine, to 255.255.255.255 or the network's broadcast address.
            let insns = [
                BpfInsn { code: 0x28, jt: 0, jf: 0, k: 12 },
                BpfInsn { code: 0x15, jt: 0, jf: 8, k: 0x0800 },
                BpfInsn { code: 0x30, jt: 0, jf: 0, k: 23 },
                BpfInsn { code: 0x15, jt: 0, jf: 6, k: 17 },
                BpfInsn { code: 0x20, jt: 0, jf: 0, k: 26 },
                BpfInsn { code: 0x15, jt: 0, jf: 4, k: u32::from(local) },
                BpfInsn { code: 0x20, jt: 0, jf: 0, k: 30 },
                BpfInsn { code: 0x15, jt: 1, jf: 0, k: u32::MAX },
                BpfInsn { code: 0x15, jt: 0, jf: 1, k: u32::from(directed) },
                BpfInsn { code: 0x06, jt: 0, jf: 0, k: 65535 },
                BpfInsn { code: 0x06, jt: 0, jf: 0, k: 0 },
            ];
            let program = BpfProgram { len: insns.len() as libc::c_uint, insns: insns.as_ptr() };
            if unsafe { libc::ioctl(fd, libc::BIOCSETF, &program) } < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(file)
        }

        /// The next broadcast as an IP packet from our LAN address to 255.255.255.255.
        pub fn next(&mut self) -> io::Result<Vec<u8>> {
            use std::io::Read;
            loop {
                if let Some(packet) = self.ready.pop_front() {
                    return Ok(packet);
                }
                let n = (&self.file).read(&mut self.buf)?;
                let mut at = 0;
                // Records: a bpf_hdr (caplen at 8, hdrlen at 16), the frame, padding to 4 bytes.
                while at + 18 <= n {
                    let caplen = u32::from_ne_bytes(self.buf[at + 8..at + 12].try_into().unwrap()) as usize;
                    let hdrlen = u16::from_ne_bytes(self.buf[at + 16..at + 18].try_into().unwrap()) as usize;
                    if let Some(frame) = self.buf.get(at + hdrlen..at + hdrlen + caplen) {
                        if let Some(packet) = crate::framer::rebroadcast(frame, self.lan) {
                            self.ready.push_back(packet);
                        }
                    }
                    at += (hdrlen + caplen + 3) & !3;
                }
            }
        }
    }

    /// An interface's IPv4 address and its network's broadcast address.
    fn address_of(iface: &str) -> Option<(std::net::Ipv4Addr, std::net::Ipv4Addr)> {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if unsafe { libc::getifaddrs(&mut list) } != 0 {
            return None;
        }
        let mut found = None;
        let mut at = list;
        while !at.is_null() {
            let entry = unsafe { &*at };
            let name = unsafe { std::ffi::CStr::from_ptr(entry.ifa_name) };
            if name.to_bytes() == iface.as_bytes()
                && !entry.ifa_addr.is_null()
                && i32::from(unsafe { (*entry.ifa_addr).sa_family }) == libc::AF_INET
            {
                let v4 = |sa: *const libc::sockaddr| -> Option<std::net::Ipv4Addr> {
                    (!sa.is_null()).then(|| std::net::Ipv4Addr::from(u32::from_be(unsafe { (*(sa as *const libc::sockaddr_in)).sin_addr.s_addr })))
                };
                if let (Some(local), Some(directed)) = (v4(entry.ifa_addr), v4(entry.ifa_dstaddr)) {
                    found = Some((local, directed));
                    break;
                }
            }
            at = entry.ifa_next;
        }
        unsafe { libc::freeifaddrs(list) };
        found
    }

    /// Points a discovery route at the adapter. macOS ships 224.0.0.0/4 on the primary interface, and
    /// `route add` exits 0 even when that route already exists, so what counts is where the
    /// lookup lands afterwards (a group inside the range: a lookup of 224.0.0.0 itself answers
    /// from en0's scoped route): still elsewhere, the route is changed instead. Returns what to
    /// undo: Some(None) for an added route, Some(Some(interface)) for one taken from one.
    fn take_route(dest: &[&'static str], probe: &str, name: &str, notes: &mut Vec<String>) -> Option<Option<String>> {
        let to_us = [dest, &["-interface", name]].concat();
        let previous = interface_of(probe);
        let _ = run(&[&["-q", "-n", "add"][..], &to_us].concat());
        if interface_of(probe).as_deref() == Some(name) {
            return Some(None);
        }
        let changed = run(&[&["-q", "-n", "change"][..], &to_us].concat());
        if interface_of(probe).as_deref() == Some(name) {
            return Some(previous);
        }
        let why = changed.err().unwrap_or_else(|| "the route still points elsewhere".to_owned());
        notes.push(format!("discovery routing: could not route {probe} to {name}: {why}"));
        None
    }

    fn run(args: &[&str]) -> Result<(), String> {
        let out = std::process::Command::new("route").args(args).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_owned())
        }
    }

    pub(super) fn interface_of(dest: &str) -> Option<String> {
        let out = std::process::Command::new("route").args(["-n", "get", dest]).output().ok()?;
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|l| l.trim().strip_prefix("interface:").map(|i| i.trim().to_owned()))
    }
}

/// tap-windows6, the TAP driver OpenVPN ships. An adapter is a device the driver exposes as
/// `\\.\Global\{guid}.tap`; it is persistent, so the first run installs the driver from the
/// files next to the helper and creates one adapter, named after `--name`, and every later run
/// finds it by that name. Adapters with other names belong to other programs and are left alone.
#[cfg(target_os = "windows")]
mod windows {
    use super::{mask_of, sh, sh_quiet, split_cidr, Adapter, Binding};
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::io;
    use std::path::Path;
    use std::ptr::{null, null_mut};
    use std::time::{Duration, Instant};
    use windows_sys::core::GUID;
    use windows_sys::Win32::Devices::DeviceAndDriverInstallation::{
        DiInstallDevice, SetupCopyOEMInfW, SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList, SetupDiCreateDeviceInfoW,
        SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInfo, SetupDiGetClassDevsW, SetupDiGetINFClassW, SetupDiOpenDevRegKey,
        SetupDiRemoveDevice, SetupDiSetDeviceRegistryPropertyW, DICD_GENERATE_ID, DICS_FLAG_GLOBAL, DIF_REGISTERDEVICE,
        DIGCF_PRESENT, DIREG_DRV, SPDRP_HARDWAREID, SPOST_PATH, SP_DEVINFO_DATA,
    };
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_IO_PENDING, ERROR_SUCCESS, GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_SYSTEM, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::System::IO::{DeviceIoControl, GetOverlappedResult, OVERLAPPED};

    /// The network adapters class; the driver's adapters sit under it with ComponentId tap0901.
    const NET_CLASS: &str = "{4D36E972-E325-11CE-BFC1-08002BE10318}";
    const NET_CLASS_GUID: GUID = GUID {
        data1: 0x4D36_E972,
        data2: 0xE325,
        data3: 0x11CE,
        data4: [0xBF, 0xC1, 0x08, 0x00, 0x2B, 0xE1, 0x03, 0x18],
    };
    const COMPONENT_ID: &str = "tap0901";
    /// CTL_CODE(FILE_DEVICE_UNKNOWN, 6, METHOD_BUFFERED, FILE_ANY_ACCESS): plug or unplug the link.
    const TAP_IOCTL_SET_MEDIA_STATUS: u32 = 0x0022_0018;
    /// CTL_CODE(FILE_DEVICE_UNKNOWN, 1, METHOD_BUFFERED, FILE_ANY_ACCESS): the adapter's MAC.
    const TAP_IOCTL_GET_MAC: u32 = 0x0022_0004;

    pub struct Tap {
        handle: HANDLE,
        read_event: HANDLE,
        write_event: HANDLE,
    }

    // The handle is used from one reading and one writing thread, each with its own event.
    unsafe impl Send for Tap {}
    unsafe impl Sync for Tap {}

    impl Drop for Tap {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.handle);
                CloseHandle(self.read_event);
                CloseHandle(self.write_event);
            }
        }
    }

    impl Tap {
        fn open(guid: &str) -> io::Result<Tap> {
            let path = wide(&format!("\\\\.\\Global\\{guid}.tap"));
            let handle = unsafe {
                CreateFileW(
                    path.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_SYSTEM | FILE_FLAG_OVERLAPPED,
                    null_mut(),
                )
            };
            if handle == INVALID_HANDLE_VALUE {
                return Err(io::Error::last_os_error());
            }
            let event = || unsafe { CreateEventW(null(), 1, 0, null()) };
            let (read_event, write_event) = (event(), event());
            if read_event.is_null() || write_event.is_null() {
                let e = io::Error::last_os_error();
                unsafe { CloseHandle(handle) };
                return Err(e);
            }
            Ok(Tap { handle, read_event, write_event })
        }

        fn finish(&self, ok: i32, ov: &OVERLAPPED, moved: &mut u32) -> io::Result<()> {
            if ok != 0 {
                return Ok(());
            }
            if unsafe { GetLastError() } != ERROR_IO_PENDING {
                return Err(io::Error::last_os_error());
            }
            if unsafe { GetOverlappedResult(self.handle, ov, moved, 1) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        }

        pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = self.read_event;
            let mut n = 0u32;
            let ok = unsafe { ReadFile(self.handle, buf.as_mut_ptr(), buf.len() as u32, &mut n, &mut ov) };
            self.finish(ok, &ov, &mut n)?;
            Ok(n as usize)
        }

        pub fn write(&self, frame: &[u8]) -> io::Result<()> {
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = self.write_event;
            let mut n = 0u32;
            let ok = unsafe { WriteFile(self.handle, frame.as_ptr(), frame.len() as u32, &mut n, &mut ov) };
            self.finish(ok, &ov, &mut n)
        }

        pub fn mac(&self) -> io::Result<[u8; 6]> {
            let mut mac = [0u8; 6];
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = self.write_event;
            let mut n = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    self.handle,
                    TAP_IOCTL_GET_MAC,
                    std::ptr::null(),
                    0,
                    mac.as_mut_ptr() as *mut c_void,
                    6,
                    &mut n,
                    &mut ov,
                )
            };
            self.finish(ok, &ov, &mut n)?;
            Ok(mac)
        }

        pub fn set_media_status(&self, connected: bool) -> io::Result<()> {
            let mut status: u32 = connected as u32;
            let mut ov: OVERLAPPED = unsafe { std::mem::zeroed() };
            ov.hEvent = self.write_event;
            let mut n = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    self.handle,
                    TAP_IOCTL_SET_MEDIA_STATUS,
                    &status as *const u32 as *const c_void,
                    4,
                    &mut status as *mut u32 as *mut c_void,
                    4,
                    &mut n,
                    &mut ov,
                )
            };
            self.finish(ok, &ov, &mut n)
        }
    }

    pub fn is_privileged() -> bool {
        let mut token: HANDLE = null_mut();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return false;
        }
        let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                &mut elevation as *mut TOKEN_ELEVATION as *mut c_void,
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
        };
        unsafe { CloseHandle(token) };
        ok != 0 && elevation.TokenIsElevated != 0
    }

    pub fn open(name: &str, addr: &str, mtu: u16, discovery: bool, private_network: bool, turn_off_filters: bool, l3: bool) -> io::Result<Adapter> {
        if l3 {
            return Err(io::Error::other("the Windows adapter is Ethernet only; leave --l3 off"));
        }
        let (ip, bits) = split_cidr(addr).ok_or_else(|| io::Error::other("--addr must be ip/prefix"))?;
        let mut notes = Vec::new();
        let device = find_or_install(name, &mut notes)?;
        let plug_in = || -> io::Result<Tap> {
            let tap = Tap::open(&device.guid)
                .map_err(|e| io::Error::other(format!("could not open adapter {}: {e} (is another program using it?)", device.name)))?;
            tap.set_media_status(true)?;
            Ok(tap)
        };
        let mut tap = plug_in()?;
        let iface = name_device(&device, name, &mut notes);
        let mask = mask_of(bits).to_string();
        let ip_s = ip.to_string();
        let target = format!("name={iface}");
        let assign = ["interface", "ipv4", "set", "address", &target, "static", &ip_s, &mask];
        if !sh("netsh", &assign) {
            if !ipv4_ready(&iface, IPV4_START) {
                // A binding change restarts the adapter, which must not happen under an open handle.
                drop(tap);
                free_ipv4(&iface, turn_off_filters, &mut notes)?;
                tap = plug_in()?;
            }
            if !sh("netsh", &assign) {
                // Windows refuses an address another adapter holds ("The object already exists"): an
                // earlier Virtual LAN's adapter, left with it after its id was lost, or another network.
                match holder_of(&ip_s).filter(|h| !h.guid.eq_ignore_ascii_case(&device.guid)) {
                    Some(holder) if take_address(&holder, &ip_s) && sh("netsh", &assign) => {
                        notes.push(format!("took {ip_s} off the adapter {}, which an earlier virtual LAN left it on", holder.name));
                    }
                    Some(holder) => {
                        return Err(io::Error::other(format!(
                            "could not assign the address: {ip_s} is already on the adapter {}; remove it there or remove that adapter",
                            holder.name
                        )));
                    }
                    None => return Err(io::Error::other("could not assign the address")),
                }
            }
        }
        sh("netsh", &["interface", "ipv4", "set", "subinterface", &iface, &format!("mtu={mtu}"), "store=active"]);
        if discovery {
            // Every adapter has its own on-link routes to 255.255.255.255 and 224.0.0.0/4 and the
            // lowest metric decides which one a broadcast takes, so the discovery lowers the metric.
            // The adapter's two routes are made sure of (an earlier build deleted them on leaving)
            // and never removed: `route add` with the adapter's address as the gateway went out
            // the real network card instead, resolved while the new address was settling.
            // Route metric 0: at 256, a tunnel at interface metric 0 still wins (0+256 vs 1+256).
            sh("netsh", &["interface", "ipv4", "set", "interface", &iface, "metric=1"]);
            for prefix in ["255.255.255.255/32", "224.0.0.0/4"] {
                let route = [format!("prefix={prefix}"), format!("interface={iface}"), "nexthop=0.0.0.0".into(), "metric=0".into(), "store=active".into()];
                let route: Vec<&str> = route.iter().map(String::as_str).collect();
                if !sh_quiet("netsh", &[&["interface", "ipv4", "add", "route"][..], &route].concat()) {
                    sh_quiet("netsh", &[&["interface", "ipv4", "set", "route"][..], &route].concat());
                }
            }
        }
        {
            let iface = iface.clone();
            std::thread::spawn(move || set_category(&iface, private_network));
        }
        let mac = tap.mac().ok();
        Ok(Adapter { tap, name: iface, discovery, l3: false, mac, notes })
    }

    /// How long an adapter gets to show IPv4 on its own, and again after each binding change.
    const IPV4_START: Duration = Duration::from_secs(8);
    const IPV4_RESTART: Duration = Duration::from_secs(6);
    const TCPIP: &str = "ms_tcpip";

    fn ipv4_ready(iface: &str, wait: Duration) -> bool {
        let started = Instant::now();
        loop {
            if sh_quiet("netsh", &["interface", "ipv4", "show", "interfaces", iface]) {
                return true;
            }
            if started.elapsed() >= wait {
                return false;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    /// A filter driver that is installed but does not attach holds an adapter's protocols back,
    /// for 90 s if optional and for good if mandatory (KB2019184), and netsh then answers "Element
    /// not found". This adapter is ours and is useless until then, so its IPv4 is turned back on
    /// and, if the user allows it, other vendors' filters are turned off here, one at a time,
    /// until IPv4 shows up.
    fn free_ipv4(iface: &str, turn_off_filters: bool, notes: &mut Vec<String>) -> io::Result<()> {
        let bindings = adapter_bindings(iface);
        say!(
            "porthole-lan: no IPv4 on {iface} yet; its bindings: {}",
            bindings.iter().map(|b| format!("{}={}", b.id, if b.enabled { "on" } else { "off" })).collect::<Vec<_>>().join(", ")
        );
        if bindings.iter().any(|b| b.id.eq_ignore_ascii_case(TCPIP) && !b.enabled) && set_binding(iface, TCPIP, true) && ipv4_ready(iface, IPV4_RESTART) {
            notes.push(format!("IPv4 was turned off on {iface}; turned it back on"));
            return Ok(());
        }
        let filters: Vec<&Binding> = bindings.iter().filter(|b| b.enabled && b.is_third_party()).collect();
        let names = |list: &[&Binding]| list.iter().map(|b| format!("{} ({})", b.name, b.id)).collect::<Vec<_>>().join(", ");
        if !turn_off_filters && !filters.is_empty() {
            return Err(io::Error::other(format!(
                "could not assign the address: Windows did not start IPv4 on {iface}; other programs' network filters on it: {}",
                names(&filters)
            )));
        }
        let mut turned_off: Vec<&Binding> = Vec::new();
        for filter in filters {
            if !set_binding(iface, &filter.id, false) {
                continue;
            }
            turned_off.push(filter);
            if ipv4_ready(iface, IPV4_RESTART) {
                notes.push(format!("turned off {} on {iface}, which kept IPv4 from starting on this adapter", names(&turned_off)));
                return Ok(());
            }
        }
        for filter in turned_off {
            set_binding(iface, &filter.id, true);
        }
        Err(io::Error::other(format!("could not assign the address: Windows did not start IPv4 on {iface}")))
    }

    fn adapter_bindings(iface: &str) -> Vec<Binding> {
        let command = format!(
            "Get-NetAdapterBinding -Name '{}' -AllBindings -ErrorAction Stop | ForEach-Object {{ $_.ComponentID + '|' + $_.Enabled + '|' + $_.DisplayName }}",
            iface.replace('\'', "''")
        );
        match super::tool("powershell", &["-NoProfile", "-NonInteractive", "-Command", &utf8_out(&command)]).output() {
            Ok(out) => String::from_utf8_lossy(&out.stdout).lines().filter_map(Binding::parse).collect(),
            Err(_) => Vec::new(),
        }
    }

    struct Holder {
        index: u32,
        guid: String,
        name: String,
    }

    /// The adapter an IPv4 address sits on.
    fn holder_of(ip: &str) -> Option<Holder> {
        let command = format!(
            "$a = Get-NetIPAddress -IPAddress '{ip}' -AddressFamily IPv4 -ErrorAction Stop | Select-Object -First 1; \
             $n = Get-NetAdapter -InterfaceIndex $a.InterfaceIndex -ErrorAction Stop; \
             \"$($a.InterfaceIndex)|$($n.InterfaceGuid)|$($a.InterfaceAlias)\""
        );
        let out = super::tool("powershell", &["-NoProfile", "-NonInteractive", "-Command", &utf8_out(&command)]).output().ok()?;
        let text = String::from_utf8_lossy(&out.stdout);
        let mut parts = text.trim().splitn(3, '|');
        let index = parts.next()?.trim().parse().ok()?;
        let guid = parts.next()?.trim().to_owned();
        let name = parts.next().unwrap_or_default().trim().to_owned();
        Some(Holder { index, guid, name })
    }

    /// Only from a TAP adapter nobody has open, which is what an earlier Virtual LAN leaves: a VPN
    /// using its adapter holds it exclusively, and any other kind of adapter keeps its address.
    fn take_address(holder: &Holder, ip: &str) -> bool {
        let tap = tap_devices().iter().any(|d| d.guid.eq_ignore_ascii_case(&holder.guid));
        if !tap || Tap::open(&holder.guid).is_err() {
            return false;
        }
        let command = format!("Remove-NetIPAddress -InterfaceIndex {} -IPAddress '{ip}' -Confirm:$false -ErrorAction Stop", holder.index);
        sh("powershell", &["-NoProfile", "-NonInteractive", "-Command", &utf8_out(&command)])
    }

    fn set_binding(iface: &str, id: &str, on: bool) -> bool {
        let verb = if on { "Enable" } else { "Disable" };
        let command = format!(
            "{verb}-NetAdapterBinding -Name '{}' -ComponentID '{}' -AllBindings -Confirm:$false -ErrorAction Stop",
            iface.replace('\'', "''"),
            id.replace('\'', "''")
        );
        sh("powershell", &["-NoProfile", "-NonInteractive", "-Command", &utf8_out(&command)])
    }

    /// powershell.exe writes a redirected stdout in the console's OEM code page unless told
    /// otherwise, which garbled a Chinese or Russian adapter name read back from it.
    fn utf8_out(command: &str) -> String {
        format!("[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; {command}")
    }

    /// Games' first-run firewall prompts allow Private only; Windows files the adapter as Public.
    /// With the setting off the category is only read: the user or a policy may have made it Private.
    fn set_category(iface: &str, private: bool) {
        let alias = iface.replace('\'', "''");
        let command = if private {
            format!("Set-NetConnectionProfile -InterfaceAlias '{alias}' -NetworkCategory Private -ErrorAction Stop")
        } else {
            format!("(Get-NetConnectionProfile -InterfaceAlias '{alias}' -ErrorAction Stop).NetworkCategory")
        };
        // Until Windows has filed the new network there is no profile to read or set.
        for _ in 0..20 {
            if let Ok(out) = super::tool("powershell", &["-NoProfile", "-NonInteractive", "-Command", &utf8_out(&command)]).output()
                && out.status.success()
            {
                let category = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                if private {
                    say!("porthole-lan: {iface} is a private network now, so games' firewall rules let LAN traffic in");
                } else if category.eq_ignore_ascii_case("public") {
                    say!("porthole-lan: {iface} is a public network, so a game Windows Firewall allows on private networks only cannot take connections from the others; the Virtual LAN setting \"private network\" changes that");
                } else {
                    say!("porthole-lan: {iface} is a {category} network");
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
        if private {
            say!("porthole-lan: could not make {iface} a private network; games allowed on private networks only may not see LAN games");
        }
    }

    #[derive(Clone)]
    struct Device {
        guid: String,
        name: String,
    }

    fn name_device(device: &Device, name: &str, notes: &mut Vec<String>) -> String {
        if device.name == name {
            return name.to_owned();
        }
        if sh("netsh", &["interface", "set", "interface", &format!("name={}", device.name), &format!("newname={name}")]) {
            name.to_owned()
        } else {
            notes.push(format!("could not rename the adapter to {name}; it stays {}", device.name));
            device.name.clone()
        }
    }

    pub fn install_adapter(name: &str) -> io::Result<String> {
        let mut notes = Vec::new();
        let device = find_or_install(name, &mut notes)?;
        let iface = name_device(&device, name, &mut notes);
        for note in &notes {
            say!("porthole-lan: {note}");
        }
        Ok(format!("adapter {iface} is ready"))
    }

    pub fn remove_adapter(name: &str) -> io::Result<String> {
        let mine = remembered();
        let Some(device) = tap_devices().into_iter().find(|d| d.name == name || mine.as_deref() == Some(d.guid.as_str())) else {
            return Err(io::Error::other(format!("there is no adapter named {name}")));
        };
        let devices = unsafe { SetupDiGetClassDevsW(&NET_CLASS_GUID, null(), null_mut(), DIGCF_PRESENT) };
        if devices == INVALID_HANDLE_VALUE as isize {
            return Err(failed("listing the network adapters"));
        }
        let mut result = Err(io::Error::other(format!("adapter {name} is not among the devices")));
        let mut index = 0;
        loop {
            let mut dev: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
            dev.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if unsafe { SetupDiEnumDeviceInfo(devices, index, &mut dev) } == 0 {
                break;
            }
            index += 1;
            let key = unsafe { SetupDiOpenDevRegKey(devices, &dev, DICS_FLAG_GLOBAL, 0, DIREG_DRV, KEY_READ) };
            if key == INVALID_HANDLE_VALUE {
                continue;
            }
            let guid = reg_string(key, "NetCfgInstanceId");
            unsafe { RegCloseKey(key) };
            if guid.as_deref() != Some(device.guid.as_str()) {
                continue;
            }
            result = if unsafe { SetupDiRemoveDevice(devices, &mut dev) } == 0 {
                Err(failed("removing the adapter"))
            } else {
                Ok(format!("adapter {name} removed; the driver stays for the next join"))
            };
            break;
        }
        unsafe { SetupDiDestroyDeviceInfoList(devices) };
        result
    }

    fn own_dir() -> io::Result<std::path::PathBuf> {
        let path = own_path()?;
        path.parent().map(Into::into).ok_or_else(|| io::Error::other("module path has no folder"))
    }

    /// This loaded module (the addon's library, or the binary run by hand); the driver ships
    /// beside it. GetModuleHandleEx by address gives the library's own path.
    pub fn own_path() -> io::Result<std::path::PathBuf> {
        use windows_sys::Win32::System::LibraryLoader::{
            GetModuleFileNameW, GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
            GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
        };
        let mut module = std::ptr::null_mut();
        let ok = unsafe {
            GetModuleHandleExW(
                GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                own_path as *const () as *const u16,
                &mut module,
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u16; 32768];
        let len = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
        if len == 0 || len >= buf.len() {
            return Err(io::Error::last_os_error());
        }
        Ok(std::path::PathBuf::from(String::from_utf16_lossy(&buf[..len])))
    }

    /// One id for service and manual runs, so a moved install reuses the same adapter. Under HKLM,
    /// which only administrators write: ProgramData let any user plant the file 3.0.x kept it in.
    const REMEMBERED_KEY: &str = "SOFTWARE\\Porthole";
    const REMEMBERED_VALUE: &str = "LanAdapter";

    fn remember(guid: &str) {
        let path = wide(REMEMBERED_KEY);
        let mut key: HKEY = null_mut();
        // SAFETY: the path is NUL-terminated and `key` is written only on success.
        let made = unsafe { RegCreateKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, null(), &mut key, null_mut()) };
        if made != ERROR_SUCCESS {
            return;
        }
        let (name, value) = (wide(REMEMBERED_VALUE), wide(guid));
        // SAFETY: `value` is NUL-terminated UTF-16 of the length given in bytes.
        unsafe {
            RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, value.as_ptr() as *const u8, (value.len() * 2) as u32);
            RegCloseKey(key);
        }
    }

    fn remembered() -> Option<String> {
        let key = reg_open(REMEMBERED_KEY)?;
        let guid = reg_string(key, REMEMBERED_VALUE);
        // SAFETY: the key came from reg_open.
        unsafe { RegCloseKey(key) };
        guid.map(|g| g.trim().to_owned()).filter(|g| !g.is_empty())
    }

    fn find_or_install(name: &str, notes: &mut Vec<String>) -> io::Result<Device> {
        let before = tap_devices();
        let mine = remembered();
        if let Some(d) = before.iter().find(|d| d.name == name || mine.as_deref() == Some(d.guid.as_str())) {
            remember(&d.guid);
            return Ok(d.clone());
        }
        let inf = own_dir()?.join("driver").join("OemVista.inf");
        if !inf.is_file() {
            return Err(io::Error::other(format!(
                "no TAP adapter named {name}, and no driver folder next to the library to make one"
            )));
        }
        notes.push(format!("installing the TAP-Windows driver from {}", inf.display()));
        install_driver(&inf)?;
        let known: HashSet<String> = before.into_iter().map(|d| d.guid).collect();
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(20) {
            if let Some(d) = tap_devices().into_iter().find(|d| !known.contains(&d.guid)) {
                remember(&d.guid);
                return Ok(d);
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Err(io::Error::other("the driver installed, but no adapter appeared"))
    }

    /// The Win32 equivalent of devcon install: register a root-enumerated device with the driver's
    /// hardware id, then let Plug and Play install the driver on it from the INF.
    fn install_driver(inf: &Path) -> io::Result<()> {
        let inf = wide(&inf.to_string_lossy());
        let mut class = GUID { data1: 0, data2: 0, data3: 0, data4: [0; 8] };
        let mut class_name = [0u16; 64];
        if unsafe { SetupDiGetINFClassW(inf.as_ptr(), &mut class, class_name.as_mut_ptr(), class_name.len() as u32, null_mut()) } == 0 {
            return Err(failed("reading the driver's INF"));
        }
        let devices = unsafe { SetupDiCreateDeviceInfoList(&class, null_mut()) };
        if devices == INVALID_HANDLE_VALUE as isize {
            return Err(failed("creating the device list"));
        }
        let result = (|| {
            let mut device: SP_DEVINFO_DATA = unsafe { std::mem::zeroed() };
            device.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
            if unsafe { SetupDiCreateDeviceInfoW(devices, class_name.as_ptr(), &class, null(), null_mut(), DICD_GENERATE_ID, &mut device) } == 0 {
                return Err(failed("creating the device"));
            }
            let hardware_ids: Vec<u16> = COMPONENT_ID.encode_utf16().chain([0, 0]).collect();
            let ok = unsafe {
                SetupDiSetDeviceRegistryPropertyW(
                    devices,
                    &mut device,
                    SPDRP_HARDWAREID,
                    hardware_ids.as_ptr() as *const u8,
                    (hardware_ids.len() * 2) as u32,
                )
            };
            if ok == 0 {
                return Err(failed("naming the device's hardware id"));
            }
            if unsafe { SetupDiCallClassInstaller(DIF_REGISTERDEVICE, devices, &device) } == 0 {
                return Err(failed("registering the device"));
            }
            // Into the driver store, then onto this device only: another program's TAP adapters keep
            // their driver, which may be newer, and are not restarted.
            if unsafe { SetupCopyOEMInfW(inf.as_ptr(), null(), SPOST_PATH, 0, null_mut(), 0, null_mut(), null_mut()) } == 0 {
                return Err(failed("adding the driver to the driver store"));
            }
            let mut reboot = 0;
            if unsafe { DiInstallDevice(null_mut(), devices, &device, null(), 0, &mut reboot) } == 0 {
                return Err(failed("installing the driver"));
            }
            Ok(())
        })();
        unsafe { SetupDiDestroyDeviceInfoList(devices) };
        result
    }

    fn failed(what: &str) -> io::Error {
        io::Error::other(format!("{what}: {}", io::Error::last_os_error()))
    }

    fn tap_devices() -> Vec<Device> {
        let mut out = Vec::new();
        let class_path = format!("SYSTEM\\CurrentControlSet\\Control\\Class\\{NET_CLASS}");
        let Some(class) = reg_open(&class_path) else { return out };
        for sub in reg_subkeys(class) {
            let Some(key) = reg_open(&format!("{class_path}\\{sub}")) else { continue };
            let component = reg_string(key, "ComponentId");
            let guid = reg_string(key, "NetCfgInstanceId");
            unsafe { RegCloseKey(key) };
            if !component.is_some_and(|c| c.eq_ignore_ascii_case(COMPONENT_ID)) {
                continue;
            }
            let Some(guid) = guid else { continue };
            let name = reg_open(&format!("SYSTEM\\CurrentControlSet\\Control\\Network\\{NET_CLASS}\\{guid}\\Connection"))
                .and_then(|key| {
                    let name = reg_string(key, "Name");
                    unsafe { RegCloseKey(key) };
                    name
                })
                .unwrap_or_default();
            out.push(Device { guid, name });
        }
        unsafe { RegCloseKey(class) };
        out
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }

    fn reg_open(path: &str) -> Option<HKEY> {
        let path = wide(path);
        let mut key: HKEY = null_mut();
        (unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path.as_ptr(), 0, KEY_READ, &mut key) } == ERROR_SUCCESS).then_some(key)
    }

    fn reg_string(key: HKEY, name: &str) -> Option<String> {
        let name = wide(name);
        let mut kind = 0u32;
        let mut len = 0u32;
        if unsafe { RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, null_mut(), &mut len) } != ERROR_SUCCESS {
            return None;
        }
        let mut buf = vec![0u16; len as usize / 2 + 1];
        if unsafe { RegQueryValueExW(key, name.as_ptr(), null(), &mut kind, buf.as_mut_ptr() as *mut u8, &mut len) } != ERROR_SUCCESS {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    fn reg_subkeys(key: HKEY) -> Vec<String> {
        let mut out = Vec::new();
        for index in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let r = unsafe { RegEnumKeyExW(key, index, name.as_mut_ptr(), &mut len, null(), null_mut(), null_mut(), null_mut()) };
            if r != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        out
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
mod other {
    use super::Adapter;
    use std::io;

    pub fn is_privileged() -> bool {
        true
    }

    pub fn open(_name: &str, _addr: &str, _mtu: u16, _boost: bool, _private_network: bool, _turn_off_filters: bool, _l3: bool) -> io::Result<Adapter> {
        Err(io::Error::other("this build of porthole-lan has no adapter for this OS yet"))
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn finds_addresses_in_both_tools_output() {
        let ip = "1: lo    inet 127.0.0.1/8 scope host lo\n3: porthole0    inet 10.99.5.7/24 brd 10.99.5.255 scope global porthole0\n";
        assert!(parse_v4(ip).contains(&("porthole0".to_owned(), "10.99.5.7".parse().unwrap())));
        let ifconfig = "lo0: flags=8049<UP>\n\tinet 127.0.0.1 netmask 0xff000000\nutun4: flags=8051<UP>\n\tinet 10.99.5.9 --> 10.99.5.9 netmask 0xffffff00\n";
        assert!(parse_v4(ifconfig).contains(&("utun4".to_owned(), "10.99.5.9".parse().unwrap())));
    }

    use super::*;

    #[test]
    fn reads_an_adapters_bindings_and_spots_other_vendors_filters() {
        let line = "net_ndisfilter|True|Network LightWeight Filter\r";
        let filter = Binding::parse(line).unwrap();
        assert_eq!(filter, Binding { id: "net_ndisfilter".into(), enabled: true, name: "Network LightWeight Filter".into() });
        assert!(filter.is_third_party());
        assert!(!Binding::parse("ms_tcpip|False|Internet Protocol Version 4 (TCP/IPv4)").unwrap().enabled);
        assert!(!Binding::parse("MS_wfplwf_upper|True|WFP Native MAC Layer LightWeight Filter").unwrap().is_third_party());
        assert!(!Binding::parse("vms_pp|False|Hyper-V Extensible Virtual Switch").unwrap().is_third_party());
        assert_eq!(Binding::parse(""), None);
        assert_eq!(Binding::parse("no separator"), None);
    }

    #[test]
    fn cidr_is_split() {
        assert_eq!(split_cidr("10.99.0.7/24"), Some((Ipv4Addr::new(10, 99, 0, 7), 24)));
        assert_eq!(split_cidr("10.99.0.7"), None);
        assert_eq!(split_cidr("10.99.0.7/33"), None);
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn subnet_math() {
        assert_eq!(mask_of(24), Ipv4Addr::new(255, 255, 255, 0));
        assert_eq!(network_of(Ipv4Addr::new(10, 99, 0, 7), 24), Ipv4Addr::new(10, 99, 0, 0));
        assert_eq!(mask_of(0), Ipv4Addr::new(0, 0, 0, 0));
    }
}
