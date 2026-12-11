//! Windows: tunnels can route LAN announcements off the virtual LAN; copy them back in.

use std::collections::HashMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::os::windows::io::FromRawSocket;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::CloseHandle;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedUdpTable, GetIpAddrTable, MIB_IPADDRTABLE, MIB_UDPTABLE_OWNER_PID, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Networking::WinSock::{
    AF_INET, INVALID_SOCKET, IPPROTO_IP, RCVALL_IPLEVEL, SIO_RCVALL, SOCK_RAW, SOCKADDR, SOCKADDR_IN, WSADATA, WSAIoctl, WSAStartup,
    bind, closesocket, socket,
};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};

use crate::outgoing::{Announcement, HOLD, Hold, announcement, sent_by_a_program};

const RESCAN: Duration = Duration::from_secs(10);
/// Caps logged announcements so a chatty game cannot flood the log.
const LOGGED: usize = 8;
/// Minimum gap between socket table reads.
const TABLE_EVERY: Duration = Duration::from_millis(5);
const RECHECK_MAX: usize = 256;

enum Seen {
    Lan(Announcement),
    Elsewhere(Announcement, Ipv4Addr, Instant),
    Gone(Ipv4Addr),
}

pub(crate) fn forward_local(lan: Ipv4Addr, mac: [u8; 6], mut send: impl FnMut(Vec<u8>) -> bool, mut note: impl FnMut(String)) {
    let (tx, rx) = mpsc::channel();
    let mut watched: HashMap<Ipv4Addr, ()> = HashMap::new();
    let mut scanned: Option<Instant> = None;
    let mut hold = Hold::default();
    let mut logged = Vec::new();
    let mut failed = false;
    let mut sockets = Vec::new();
    let mut read_at: Option<Instant> = None;
    let mut recheck: Vec<(Announcement, Ipv4Addr, Instant)> = Vec::new();
    let mut system: HashMap<u32, bool> = HashMap::new();
    loop {
        if scanned.is_none_or(|at| at.elapsed() > RESCAN) {
            scanned = Some(Instant::now());
            system.clear();
            for (addr, mask) in local_addresses() {
                if addr.is_loopback() || watched.contains_key(&addr) {
                    continue;
                }
                match capture(addr) {
                    Ok(sock) => {
                        watched.insert(addr, ());
                        let tx = tx.clone();
                        std::thread::spawn(move || watch(sock, addr, mask, addr == lan, tx));
                    }
                    Err(e) if !failed => {
                        failed = true;
                        note(format!("porthole-lan: cannot watch {addr} for game announcements: {e}"));
                    }
                    Err(_) => {}
                }
            }
        }
        let now = Instant::now();
        match rx.recv_timeout(if recheck.is_empty() { HOLD / 3 } else { TABLE_EVERY }) {
            Ok(Seen::Lan(a)) => hold.on_lan(a, now),
            Ok(Seen::Gone(addr)) => {
                watched.remove(&addr);
            }
            Ok(Seen::Elsewhere(a, from, at)) if recheck.len() < RECHECK_MAX => recheck.push((a, from, at)),
            Ok(Seen::Elsewhere(..)) => {}
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        // The sending socket may be newer than the last table read.
        if recheck.iter().any(|(_, _, at)| read_at.is_none_or(|r| r < *at)) && read_at.is_none_or(|r| r.elapsed() >= TABLE_EVERY) {
            sockets = udp_sockets();
            read_at = Some(Instant::now());
        }
        let checkable = |(_, _, at): &(Announcement, Ipv4Addr, Instant)| read_at.is_some_and(|r| r >= *at);
        let (ready, later): (Vec<_>, Vec<_>) = recheck.drain(..).partition(checkable);
        recheck = later;
        for (a, from, _) in ready {
            let ok = sent_by_a_program(from, a.src_port, &sockets, |pid| *system.entry(pid).or_insert_with(|| windows_own(pid)));
            if !ok {
                continue;
            }
            if logged.len() < LOGGED && !logged.contains(&(a.dst, a.dst_port)) {
                logged.push((a.dst, a.dst_port));
                note(format!(
                    "porthole-lan: a game's LAN announcement to {}:{} left on another network ({from}); passing it into the virtual LAN",
                    a.dst, a.dst_port
                ));
            }
            hold.elsewhere(a, now);
        }
        for a in hold.due(Instant::now()) {
            let frame = crate::framer::udp_frame(mac, SocketAddrV4::new(lan, a.src_port), SocketAddrV4::new(a.dst, a.dst_port), &a.payload);
            if !send(frame) {
                return;
            }
        }
    }
}

fn watch(sock: UdpSocket, addr: Ipv4Addr, mask: Ipv4Addr, is_lan: bool, tx: mpsc::Sender<Seen>) {
    let mut buf = vec![0u8; 65536];
    loop {
        let Ok(n) = sock.recv(&mut buf) else {
            let _ = tx.send(Seen::Gone(addr));
            return;
        };
        let Some(a) = announcement(&buf[..n], addr, mask) else { continue };
        let seen = if is_lan { Seen::Lan(a) } else { Seen::Elsewhere(a, addr, Instant::now()) };
        if tx.send(seen).is_err() {
            return;
        }
    }
}

/// RCVALL_IPLEVEL sees only this PC's own traffic; the card is not made promiscuous.
fn capture(addr: Ipv4Addr) -> io::Result<UdpSocket> {
    // SAFETY: WSAStartup counts its callers; these sockets live as long as the process.
    let mut data: WSADATA = unsafe { std::mem::zeroed() };
    unsafe { WSAStartup(0x0202, &mut data) };
    // SAFETY: plain socket calls on a socket we own until it is handed to UdpSocket.
    unsafe {
        let s = socket(AF_INET as i32, SOCK_RAW, IPPROTO_IP);
        if s == INVALID_SOCKET {
            return Err(io::Error::last_os_error());
        }
        let mut sa: SOCKADDR_IN = std::mem::zeroed();
        sa.sin_family = AF_INET;
        sa.sin_addr.S_un.S_addr = u32::from_ne_bytes(addr.octets());
        let on: u32 = RCVALL_IPLEVEL as u32;
        let mut returned = 0u32;
        let ok = bind(s, &sa as *const SOCKADDR_IN as *const SOCKADDR, std::mem::size_of::<SOCKADDR_IN>() as i32) == 0
            && WSAIoctl(s, SIO_RCVALL, &on as *const u32 as *const _, 4, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut(), None) == 0;
        if !ok {
            let e = io::Error::last_os_error();
            closesocket(s);
            return Err(e);
        }
        Ok(UdpSocket::from_raw_socket(s as u64))
    }
}

/// (address, netmask) pairs.
fn local_addresses() -> Vec<(Ipv4Addr, Ipv4Addr)> {
    let mut size = 0u32;
    // SAFETY: the first call only reports the size the table needs.
    unsafe { GetIpAddrTable(std::ptr::null_mut(), &mut size, 0) };
    let mut buf = vec![0u64; (size as usize).div_ceil(8).max(1)];
    let table = buf.as_mut_ptr() as *mut MIB_IPADDRTABLE;
    // SAFETY: buf holds `size` bytes, 8-aligned, as GetIpAddrTable asked for.
    if unsafe { GetIpAddrTable(table, &mut size, 0) } != 0 {
        return Vec::new();
    }
    // SAFETY: on success the table holds dwNumEntries rows.
    unsafe {
        let rows = std::slice::from_raw_parts((*table).table.as_ptr(), (*table).dwNumEntries as usize);
        rows.iter()
            .map(|r| (Ipv4Addr::from(r.dwAddr.to_ne_bytes()), Ipv4Addr::from(r.dwMask.to_ne_bytes())))
            .filter(|(a, _)| !a.is_unspecified())
            .collect()
    }
}

/// (address, port, owning pid) per IPv4 UDP socket.
fn udp_sockets() -> Vec<(Ipv4Addr, u16, u32)> {
    let mut size = 0u32;
    // SAFETY: the first call only reports the size the table needs.
    unsafe { GetExtendedUdpTable(std::ptr::null_mut(), &mut size, 0, AF_INET as u32, UDP_TABLE_OWNER_PID, 0) };
    let mut buf = vec![0u64; (size as usize).div_ceil(8).max(1)];
    let table = buf.as_mut_ptr() as *mut MIB_UDPTABLE_OWNER_PID;
    // SAFETY: buf holds `size` bytes, 8-aligned, as GetExtendedUdpTable asked for.
    if unsafe { GetExtendedUdpTable(table as *mut _, &mut size, 0, AF_INET as u32, UDP_TABLE_OWNER_PID, 0) } != 0 {
        return Vec::new();
    }
    // SAFETY: on success the table holds dwNumEntries rows.
    unsafe {
        let rows = std::slice::from_raw_parts((*table).table.as_ptr(), (*table).dwNumEntries as usize);
        rows.iter()
            .map(|r| (Ipv4Addr::from(r.dwLocalAddr.to_ne_bytes()), u16::from_be(r.dwLocalPort as u16), r.dwOwningPid))
            .collect()
    }
}

/// The kernel or anything under the Windows folder; a process we cannot open counts too.
fn windows_own(pid: u32) -> bool {
    if pid <= 4 {
        return true;
    }
    // SAFETY: a query-only handle, closed below; the name fits the buffer or the call fails.
    let path = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return true;
        }
        let mut name = [0u16; 1024];
        let mut len = name.len() as u32;
        let ok = QueryFullProcessImageNameW(h, 0, name.as_mut_ptr(), &mut len) != 0;
        CloseHandle(h);
        if !ok {
            return true;
        }
        String::from_utf16_lossy(&name[..len as usize])
    };
    let windows = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_owned());
    path.to_lowercase().starts_with(&format!("{}\\", windows.to_lowercase().trim_end_matches('\\')))
}
