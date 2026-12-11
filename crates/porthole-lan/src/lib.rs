//! Virtual LAN helper: owns the adapter and carries frames to the other members over the sidecar
//! socket; Porthole relays them, there is no server. Touches nothing but the adapter (and, with
//! --discovery, broadcast/multicast routes into it). --l3 makes it a tun with an ARP framer. Ships as
//! a shared library the addon loads; the standalone binary runs the same code.

/// eprintln/println that never panic: a service helper's output is a socket that closes when
/// Porthole goes away, and a panic then would abort the helper before it cleans up.
macro_rules! say {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}
macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

mod adapter;
#[cfg(target_os = "linux")]
mod manual;
#[cfg(windows)]
mod announce;
#[cfg_attr(not(windows), allow(dead_code))]
mod outgoing;
pub mod firewall;
mod framer;
mod service;
mod switch;

use std::io::{self, BufReader, BufWriter, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use porthole_sidecar::{Frame, Rendezvous};

use crate::framer::Framer;
use crate::switch::{Switch, Target};

/// Exit code: already on the lobby's LAN through another Porthole's adapter.
pub const EXIT_SHARED: u8 = 6;
/// Exit code: the installed service is not this build's, or is gone; the addon checks again.
pub const EXIT_SERVICE_STALE: u8 = 7;
/// Exit code: the service is running another Porthole's LAN, which is left alone.
pub const EXIT_SERVICE_BUSY: u8 = 8;

const USAGE: &str = "usage: porthole-lan --sidecar <file> | --rendezvous <port:token> --addr <ip/prefix> [--name porthole0] [--mtu 1064] [--discovery] [--private-network] [--catch-announcements] [--turn-off-filters] [--l3]\n                    [--firewall protect|strict|open] [--block <ports>] [--allow <ports>]\n       porthole-lan --install-adapter | --remove-adapter [--name porthole0]\n       porthole-lan --install-service --user <uid or SID> | --remove-service\n       porthole-lan --whoami | --service-state | --via-service <the arguments above>\n       ports: 445, 137-139, tcp:22, udp:9987 (bare = both protocols)";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Run,
    InstallAdapter,
    RemoveAdapter,
}

#[derive(Clone)]
struct Options {
    mode: Mode,
    sidecar: String,
    /// The rendezvous itself instead of the file holding it, for the service, which must not
    /// read files on the user's say-so.
    rendezvous: Option<Rendezvous>,
    addr: String,
    name: String,
    mtu: u16,
    discovery: bool,
    /// Windows only.
    private_network: bool,
    /// Windows only.
    catch_announcements: bool,
    /// Windows only.
    turn_off_filters: bool,
    l3: bool,
    firewall: firewall::Mode,
    block: firewall::Ports,
    allow: firewall::Ports,
    /// The Windows service's relay; the run ends with it.
    parent_pid: Option<u32>,
}

impl Options {
    fn policy(&self) -> firewall::Policy {
        firewall::Policy::new(self.firewall, self.block.clone(), self.allow.clone())
    }

    fn with_control(&self, text: &str) -> Result<Options, String> {
        let words: Vec<String> = text.split_whitespace().map(str::to_owned).collect();
        let mut o = Options { block: firewall::Ports::default(), allow: firewall::Ports::default(), ..self.clone() };
        let mut i = 0;
        while i < words.len() {
            let value = words.get(i + 1).cloned().ok_or_else(|| format!("{} needs a value", words[i]))?;
            match words[i].as_str() {
                "--firewall" => o.firewall = firewall::Mode::parse(&value).ok_or_else(|| "bad --firewall".to_owned())?,
                "--block" => o.block = firewall::Ports::parse(&value).map_err(|e| format!("--block: {e}"))?,
                "--allow" => o.allow = firewall::Ports::parse(&value).map_err(|e| format!("--allow: {e}"))?,
                other => return Err(format!("unknown control {other}")),
            }
            i += 2;
        }
        Ok(o)
    }
}

fn parse(args: &[String]) -> Result<Options, String> {
    let mut o = Options {
        mode: Mode::Run,
        sidecar: String::new(),
        rendezvous: None,
        addr: String::new(),
        name: "porthole0".into(),
        mtu: 1064,
        discovery: false,
        private_network: false,
        catch_announcements: false,
        turn_off_filters: false,
        l3: false,
        firewall: firewall::Mode::Protect,
        block: firewall::Ports::default(),
        allow: firewall::Ports::default(),
        parent_pid: None,
    };
    let mut i = 0;
    while i < args.len() {
        let value = |i: usize| args.get(i + 1).cloned().ok_or_else(|| format!("{} needs a value", args[i]));
        match args[i].as_str() {
            "--sidecar" => {
                o.sidecar = value(i)?;
                i += 1;
            }
            "--rendezvous" => {
                let text = value(i)?;
                let (port, token) = text.split_once(':').ok_or_else(|| "--rendezvous must be port:token".to_owned())?;
                let port = port.parse().map_err(|_| "bad --rendezvous port".to_owned())?;
                if token.is_empty() {
                    return Err("--rendezvous needs a token".to_owned());
                }
                o.rendezvous = Some(Rendezvous { port, token: token.to_owned() });
                i += 1;
            }
            "--addr" => {
                o.addr = value(i)?;
                i += 1;
            }
            "--name" => {
                o.name = value(i)?;
                i += 1;
            }
            "--mtu" => {
                o.mtu = value(i)?.parse().map_err(|_| "bad --mtu".to_owned())?;
                i += 1;
            }
            "--discovery" | "--boost" => o.discovery = true,
            "--private-network" => o.private_network = true,
            "--catch-announcements" => o.catch_announcements = true,
            "--turn-off-filters" => o.turn_off_filters = true,
            "--l3" => o.l3 = true,
            "--firewall" => {
                o.firewall = firewall::Mode::parse(&value(i)?).ok_or_else(|| "--firewall must be protect, strict or open".to_owned())?;
                i += 1;
            }
            "--block" => {
                let (ports, bad) = firewall::Ports::parse_lenient(&value(i)?);
                for e in bad {
                    say!("porthole-lan: --block: {e}, left out");
                }
                o.block = ports;
                i += 1;
            }
            "--allow" => {
                let (ports, bad) = firewall::Ports::parse_lenient(&value(i)?);
                for e in bad {
                    say!("porthole-lan: --allow: {e}, left out");
                }
                o.allow = ports;
                i += 1;
            }
            "--parent-pid" => {
                o.parent_pid = Some(value(i)?.parse().map_err(|_| "bad --parent-pid".to_owned())?);
                i += 1;
            }
            "--install-adapter" => o.mode = Mode::InstallAdapter,
            "--remove-adapter" => o.mode = Mode::RemoveAdapter,
            other => return Err(format!("unknown argument {other}")),
        }
        i += 1;
    }
    if o.name.is_empty() || o.name.len() > 15 || !o.name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err("--name must be 1 to 15 letters, digits, - or _".to_owned());
    }
    if o.mode != Mode::Run {
        return Ok(o);
    }
    if (o.sidecar.is_empty() == o.rendezvous.is_none()) || o.addr.is_empty() {
        return Err(USAGE.to_owned());
    }
    let Some((ip, bits)) = adapter::split_cidr(&o.addr) else {
        return Err("--addr must be an IPv4 address with a prefix, like 10.99.0.7/24".to_owned());
    };
    // The address comes from the lobby's host; a public range or a bare network would reroute this PC.
    let host_part = u32::from(ip) & !u32::from(adapter::mask_of(bits));
    if !service::is_private(ip) || !(8..=30).contains(&bits) || host_part == 0 || host_part == !u32::from(adapter::mask_of(bits)) {
        return Err("--addr must be a host in a private network (10/8, 172.16/12, 192.168/16, 100.64/10), prefix 8 to 30".to_owned());
    }
    if !(576..=1500).contains(&o.mtu) {
        return Err("--mtu must be between 576 and 1500".to_owned());
    }
    Ok(o)
}

static STOP: AtomicBool = AtomicBool::new(false);

/// Exit code: 0 ok, 1 failed, 2 bad arguments, 3 not privileged.
pub fn run_args(args: &[String]) -> u8 {
    match args.first().map(String::as_str) {
        Some("--service") => return service::serve(&args[1..]),
        Some("--install-service") => return service::install(&args[1..]),
        Some("--remove-service") => return service::remove(),
        Some("--whoami") => return service::whoami(),
        #[cfg(target_os = "linux")]
        Some("--stage-service") => return service::stage(&args[1..]),
        Some("--service-state") => return service::print_state(),
        Some("--via-service") => return service::via_service(&args[1..]),
        _ => {}
    }
    #[cfg(target_os = "linux")]
    let (background, args) = match args.split_last() {
        Some((flag, rest)) if flag == "--background" => (true, rest),
        _ => (false, args),
    };
    let opts = match parse(args) {
        Ok(o) => o,
        Err(e) => {
            say!("porthole-lan: {e}");
            return 2;
        }
    };
    let mut opts = opts;
    #[cfg(target_os = "linux")]
    let startup = if opts.mode == Mode::Run && adapter::is_privileged() {
        match manual::launch(&opts.sidecar, &opts.addr, background) {
            Ok(manual::Launch::Run(startup)) => startup,
            Ok(manual::Launch::Exit) => return 0,
            Err(e) => {
                say!("porthole-lan: {e}");
                return 1;
            }
        }
    } else {
        manual::Startup::Direct
    };
    let ready = || {
        #[cfg(target_os = "linux")]
        startup.ready()?;
        Ok(())
    };
    if opts.mode == Mode::Run {
        // Two Portholes on one PC in the same lobby share one adapter.
        if let Some((iface, ip)) = settled_lan_holder(&opts.addr) {
            say!("porthole-lan: already on this LAN through {iface} ({ip})");
            if !(cfg!(target_os = "linux") && adapter::is_privileged()) {
                return EXIT_SHARED;
            }
            return match share(&opts, &iface, ready) {
                Ok(()) => 0,
                Err(e) => {
                    say!("porthole-lan: {e}");
                    1
                }
            };
        }
        if let Some((iface, ip)) = adapter::subnet_in_use(&opts.addr) {
            say!("porthole-lan: this PC already has {ip} on {iface}, in the LAN's subnet; the host needs to pick another subnet");
            return 1;
        }
        opts.name = adapter::free_name(&opts.name);
    }
    if !adapter::is_privileged() {
        say!("porthole-lan: needs administrator rights to create the adapter");
        return 3;
    }
    let result = match opts.mode {
        Mode::Run => run(opts, ready),
        Mode::InstallAdapter => adapter::install_adapter(&opts.name).map(|done| say!("porthole-lan: {done}")),
        Mode::RemoveAdapter => adapter::remove_adapter(&opts.name).map(|done| say!("porthole-lan: {done}")),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            say!("porthole-lan: {e}");
            1
        }
    }
}

/// # Safety
/// `argv` must point to `argc` valid NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn porthole_native_main(argc: std::ffi::c_int, argv: *const *const std::ffi::c_char) -> std::ffi::c_int {
    let mut args = Vec::with_capacity(argc.max(0) as usize);
    for i in 0..argc.max(0) as usize {
        let arg = unsafe { std::ffi::CStr::from_ptr(*argv.add(i)) };
        args.push(arg.to_string_lossy().into_owned());
    }
    run_args(&args) as std::ffi::c_int
}

fn run(opts: Options, ready: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    // Porthole first: if it is not there, nothing on the machine is touched.
    let rv = match &opts.rendezvous {
        Some(rv) => rv.clone(),
        None => Rendezvous::read(std::path::Path::new(&opts.sidecar))?,
    };
    let mut socket = TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], rv.port)),
        Duration::from_secs(5),
    )?;
    // The data plane carries small, latency-sensitive LAN frames: no Nagle on the loopback hop.
    let _ = socket.set_nodelay(true);

    let adapter = match adapter::open(&opts.name, &opts.addr, opts.mtu, opts.discovery, opts.private_network, opts.turn_off_filters, opts.l3) {
        Ok(adapter) => adapter,
        Err(e) => {
            // Nobody can read an elevated helper's output on Windows, so the reason takes the socket.
            let _ = Frame::Failed { token: rv.token, reason: e.to_string() }.write(&mut socket);
            let _ = socket.flush();
            // Porthole closes once it has read it, so its exit event cannot overtake the reason.
            let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
            let _ = socket.read(&mut [0u8; 1]);
            return Err(e);
        }
    };
    let subnet = adapter::subnet_of(&opts.addr).unwrap_or_default();
    let policy_notes = match firewall::apply(adapter.name(), &subnet, &opts.policy()) {
        Ok(notes) => notes,
        Err(e) => {
            adapter.close();
            firewall::remove(adapter.name());
            let _ = Frame::Failed { token: rv.token, reason: e.to_string() }.write(&mut socket);
            return Err(e);
        }
    };
    if let Err(e) = (Frame::Hello { token: rv.token }).write(&mut socket).and_then(|()| socket.flush()) {
        adapter.close();
        firewall::remove(adapter.name());
        return Err(e);
    }
    let adapter = Arc::new(adapter);
    install_stop_handler();
    for note in adapter.notes.iter().chain(&policy_notes) {
        log(&socket, note);
    }
    if let Err(e) = ready() {
        adapter.close();
        firewall::remove(adapter.name());
        return Err(e);
    }
    let base = opts.clone();
    let switch = Arc::new(Mutex::new(Switch::default()));
    let framer = adapter.is_l3().then(|| {
        let (ip, bits) = adapter::split_cidr(&opts.addr).expect("checked by parse");
        Arc::new(Mutex::new(Framer::new(ip, bits, cfg!(target_os = "macos"))))
    });
    let kind = match (&framer, adapter.mac()) {
        (Some(f), _) => format!("ip packets, as {}", framer::mac_text(f.lock().unwrap().mac())),
        (None, Some(mac)) => format!("ethernet, as {}", framer::mac_text(mac)),
        (None, None) => "ethernet".to_owned(),
    };
    log(&socket, &format!("{} up at {} mtu {} ({kind})", adapter.name(), opts.addr, opts.mtu));
    // Announcing our address on arrival, and again as members come and go, fills the others'
    // ARP caches and switch tables before the first packet instead of after a lost one.
    let hello = match (&framer, adapter.mac()) {
        (Some(f), _) => Some(f.lock().unwrap().announce()),
        (None, Some(mac)) => Some(framer::announce(mac, adapter::split_cidr(&opts.addr).expect("checked by parse").0)),
        (None, None) => None,
    };
    if let Some(hello) = &hello {
        let _ = send_frame(&mut socket, &switch, hello);
    }
    let (done_tx, done_rx) = mpsc::channel::<&'static str>();
    // Every thread writes through this one lock: two writers on the socket could split a frame's
    // header from its body. Buffered so a frame is one write, not two.
    let out: Out = Arc::new(Mutex::new(BufWriter::with_capacity(8192, socket.try_clone()?)));

    // adapter -> Porthole
    {
        let adapter = adapter.clone();
        let switch = switch.clone();
        let framer = framer.clone();
        let out = out.clone();
        let done = done_tx.clone();
        std::thread::spawn(move || {
            let mut buf = vec![0u8; 1600];
            loop {
                let n = match adapter.read(&mut buf) {
                    Ok(n) => n,
                    Err(_) => break,
                };
                let frames = match &framer {
                    Some(f) if f.lock().unwrap().to_self(&buf[..n]) => {
                        let _ = adapter.write(&buf[..n]);
                        continue;
                    }
                    Some(f) => f.lock().unwrap().wrap(&buf[..n]),
                    None if n >= 14 && !switch::is_ipv6(&buf[..n]) => vec![buf[..n].to_vec()],
                    None => continue,
                };
                if send_frames(&out, &switch, &frames).is_err() {
                    break;
                }
            }
            let _ = done.send("adapter closed");
        });
    }

    // This Mac's own broadcasts -> the LAN (the discovery routing; see adapter::macos)
    #[cfg(target_os = "macos")]
    if let (Some(mut tap), Some(framer)) = (adapter.take_broadcasts(), framer.clone()) {
        let switch = switch.clone();
        let out = out.clone();
        std::thread::spawn(move || {
            while let Ok(packet) = tap.next() {
                let frames = framer.lock().unwrap().wrap(&packet);
                if send_frames(&out, &switch, &frames).is_err() {
                    break;
                }
            }
        });
    }

    // Game announcements routed onto another network -> the LAN (see announce)
    #[cfg(windows)]
    if opts.discovery
        && opts.catch_announcements
        && let Some(mac) = adapter.mac()
    {
        let (switch, out, log_out) = (switch.clone(), out.clone(), out.clone());
        let lan = adapter::split_cidr(&opts.addr).expect("checked by parse").0;
        std::thread::spawn(move || {
            announce::forward_local(lan, mac, |frame| send_frames(&out, &switch, &[frame]).is_ok(), |line| log_to(&log_out, &line))
        });
    }

    // Porthole -> adapter
    {
        let adapter = adapter.clone();
        let switch = switch.clone();
        let framer = framer.clone();
        let mut reader = BufReader::with_capacity(64 * 1024, socket.try_clone()?);
        let out = out.clone();
        let done = done_tx.clone();
        let (base, subnet) = (base.clone(), subnet.clone());
        let hello = hello.clone();
        #[cfg(unix)]
        let (own_ip, subnet_broadcast) = {
            let (ip, bits) = adapter::split_cidr(&opts.addr).expect("checked by parse");
            let host_bits = u32::MAX.checked_shr(u32::from(bits)).unwrap_or(0);
            (ip, std::net::Ipv4Addr::from(u32::from(ip) | host_bits))
        };
        std::thread::spawn(move || {
            let why = loop {
                match Frame::read(&mut reader) {
                    Ok(Frame::Dgram { member, data }) => {
                        if data.len() < 14 || switch::is_ipv6(&data) {
                            continue;
                        }
                        switch.lock().unwrap().learn(&data, member);
                        match &framer {
                            Some(f) => {
                                let (packet, replies) = f.lock().unwrap().unwrap(&data);
                                if let Some(packet) = packet {
                                    let _ = adapter.write(&packet);
                                    #[cfg(target_os = "macos")]
                                    if let Some(copy) = framer::multicast_copy_to_self(&packet, own_ip) {
                                        let _ = adapter.write(&copy);
                                    }
                                }
                                let _ = send_frames(&out, &switch, &replies);
                            }
                            None => {
                                #[cfg(unix)]
                                let data = {
                                    let mut data = data;
                                    if let Some(mac) = adapter.mac() {
                                        framer::broadcast_frame_to_self(&mut data, mac, own_ip, subnet_broadcast);
                                    }
                                    data
                                };
                                let _ = adapter.write(&data);
                            }
                        }
                    }
                    Ok(Frame::Members { ids, .. }) => {
                        switch.lock().unwrap().keep_only(&ids);
                        if let Some(hello) = &hello {
                            let _ = send_frames(&out, &switch, std::slice::from_ref(hello));
                        }
                    }
                    // New firewall lists while running: a game opened its ports, say. The rules
                    // are rebuilt from scratch, so this is safe to repeat.
                    Ok(Frame::Control { text }) => match base.with_control(&text) {
                        Ok(next) => {
                            match firewall::apply(adapter.name(), &subnet, &next.policy()) {
                                Ok(notes) => notes.iter().for_each(|note| log_to(&out, note)),
                                Err(e) => {
                                    log_to(&out, &e.to_string());
                                    break "firewall update failed";
                                }
                            }
                        }
                        Err(e) => log_to(&out, &format!("control ignored: {e}")),
                    },
                    Ok(Frame::Bye) => break "Porthole said goodbye",
                    Ok(_) => {}
                    Err(_) => break "Porthole went away",
                }
            };
            let _ = done.send(why);
        });
    }

    let why = loop {
        match done_rx.recv_timeout(Duration::from_millis(100)) {
            Ok(why) => break why,
            Err(mpsc::RecvTimeoutError::Timeout) if STOP.load(Ordering::Relaxed) => break "stopped",
            Err(mpsc::RecvTimeoutError::Timeout) => {
                // A lost question or answer is asked again on time, not when the next packet comes.
                if let Some(f) = &framer {
                    let asks = f.lock().unwrap().poll(std::time::Instant::now());
                    let _ = send_frames(&out, &switch, &asks);
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break "stopped",
        }
    };
    // Said on both: the connection may be what failed, and a service's own output is its log.
    {
        let mut out = out.lock().unwrap();
        let _ = Frame::Log { line: format!("shutting down: {why}") }.write(&mut *out).and_then(|()| out.flush());
    }
    say!("porthole-lan: shutting down: {why}");
    firewall::remove(adapter.name());
    adapter.close();
    Ok(())
}

type Out = Arc<Mutex<BufWriter<TcpStream>>>;

fn send_frame(out: &mut impl Write, switch: &Mutex<Switch>, frame: &[u8]) -> io::Result<()> {
    let member = match switch.lock().unwrap().target(frame) {
        Target::Member(id) => id,
        Target::Everyone => 0,
    };
    Frame::write_dgram(out, member, frame)
}

fn send_frames(out: &Out, switch: &Mutex<Switch>, frames: &[Vec<u8>]) -> io::Result<()> {
    if frames.is_empty() {
        return Ok(());
    }
    let mut out = out.lock().unwrap();
    frames.iter().try_for_each(|frame| send_frame(&mut *out, switch, frame))?;
    out.flush()
}

fn log_to(out: &Out, line: &str) {
    let mut out = out.lock().unwrap();
    let shown = Frame::Log { line: line.to_owned() }.write(&mut *out).and_then(|()| out.flush()).is_ok();
    if !shown {
        say!("porthole-lan: {line}");
    }
}

/// A holder still there after a moment: this Porthole's previous helper, closing its adapter
/// after a Leave, holds the address for a short while too.
fn settled_lan_holder(addr: &str) -> Option<(String, std::net::Ipv4Addr)> {
    adapter::lan_holder(addr)?;
    std::thread::sleep(Duration::from_millis(1500));
    adapter::lan_holder(addr)
}

fn share(opts: &Options, iface: &str, ready: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    let rv = match &opts.rendezvous {
        Some(rv) => rv.clone(),
        None => Rendezvous::read(std::path::Path::new(&opts.sidecar))?,
    };
    let mut socket = TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], rv.port)), Duration::from_secs(5))?;
    Frame::Hello { token: rv.token }.write(&mut socket)?;
    socket.flush()?;
    let (ip, _) = adapter::split_cidr(&opts.addr).expect("checked by parse");
    let own = format!("{ip}/32");
    // replace, not add: an address a killed helper left behind would make add fail.
    if !adapter::sh("ip", &["addr", "replace", &own, "dev", iface]) {
        return Err(io::Error::other(format!("could not add {ip} to {iface}")));
    }
    install_stop_handler();
    if let Err(e) = ready() {
        adapter::sh("ip", &["addr", "del", &own, "dev", iface]);
        return Err(e);
    }
    log(&socket, &format!("{ip} answers on {iface}"));
    // Our frames arrive on the other adapter; this socket only signals Porthole letting go.
    socket.set_read_timeout(Some(Duration::from_millis(500)))?;
    let mut sink = [0u8; 4096];
    let mut checked = std::time::Instant::now();
    let mut lost = false;
    while !STOP.load(Ordering::Relaxed) {
        match io::Read::read(&mut socket, &mut sink) {
            Ok(0) => break,
            Ok(_) => {}
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(_) => break,
        }
        // The adapter is the other Porthole's: when it remakes it, our address goes with it.
        if checked.elapsed() >= Duration::from_secs(2) {
            checked = std::time::Instant::now();
            if !address_on(iface, &own) {
                if iface_exists(iface) && adapter::sh("ip", &["addr", "replace", &own, "dev", iface]) {
                    log(&socket, &format!("{ip} answers on {iface} again"));
                } else {
                    lost = true;
                    break;
                }
            }
        }
    }
    if lost {
        return Err(io::Error::other(format!("{iface} went away")));
    }
    adapter::sh("ip", &["addr", "del", &own, "dev", iface]);
    Ok(())
}

fn address_on(iface: &str, cidr: &str) -> bool {
    std::process::Command::new("ip")
        .args(["-o", "-4", "addr", "show", "dev", iface])
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains(&format!(" {cidr} ")))
}

fn iface_exists(iface: &str) -> bool {
    std::path::Path::new("/sys/class/net").join(iface).exists()
}

/// Porthole shows the line; stderr only when it cannot take it (it also reads our stderr, so
/// both would show it twice).
fn log(socket: &TcpStream, line: &str) {
    let shown = socket.try_clone().is_ok_and(|mut s| Frame::Log { line: line.to_owned() }.write(&mut s).is_ok());
    if !shown {
        say!("porthole-lan: {line}");
    }
}

#[cfg(unix)]
fn install_stop_handler() {
    extern "C" fn on_signal(_: libc::c_int) {
        STOP.store(true, Ordering::Relaxed);
    }
    let handler = on_signal as *const () as libc::sighandler_t;
    unsafe {
        libc::signal(libc::SIGTERM, handler);
        libc::signal(libc::SIGINT, handler);
        libc::signal(libc::SIGHUP, handler);
    }
}

#[cfg(windows)]
fn install_stop_handler() {
    unsafe extern "system" fn on_event(_: u32) -> i32 {
        STOP.store(true, Ordering::Relaxed);
        1
    }
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(Some(on_event), 1);
    }
}

#[cfg(not(any(unix, windows)))]
fn install_stop_handler() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked() {
        let args = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        let o = parse(&args("--sidecar f --addr 10.99.0.7/24 --mtu 1400 --discovery --l3")).unwrap();
        assert!(o.discovery && o.l3 && o.mtu == 1400 && o.name == "porthole0");
        assert!(!o.catch_announcements && !o.private_network && !o.turn_off_filters, "these are asked for, never assumed");
        let o = parse(&args("--sidecar f --addr 10.99.0.7/24 --catch-announcements --private-network --turn-off-filters")).unwrap();
        assert!(o.catch_announcements && o.private_network && o.turn_off_filters);
        assert!(parse(&args("--sidecar f")).is_err());
        assert!(parse(&args("--sidecar f --addr 10.99.0.7")).is_err());
        assert!(parse(&args("--sidecar f --addr 10.99.0.7/24 --mtu 9000")).is_err());
        assert!(parse(&args("--sidecar f --addr 10.99.0.7/24 --name bad/name")).is_err());
        assert!(parse(&args("--sidecar f --addr 10.99.0.7/24 --what")).is_err());
        for from_a_host in ["1.1.1.7/24", "8.8.8.8/24", "10.99.0.0/24", "10.99.0.255/24", "10.99.0.7/4", "10.99.0.7/31"] {
            assert!(parse(&args(&format!("--sidecar f --addr {from_a_host}"))).is_err(), "{from_a_host}");
        }
        for fine in ["192.168.40.2/24", "172.20.1.9/16", "100.64.3.4/24"] {
            assert!(parse(&args(&format!("--sidecar f --addr {fine}"))).is_ok(), "{fine}");
        }
        let o = parse(&args("--sidecar f --addr 10.99.0.7/24 --firewall strict --allow 27015-27030 --block 445")).unwrap();
        assert_eq!(o.policy().mode, firewall::Mode::Strict);
        assert_eq!(o.policy().allow.udp, [(27015, 27030)]);
        assert!(parse(&args("--sidecar f --addr 10.99.0.7/24 --firewall loose")).is_err());
        assert!(parse(&args("--sidecar f --addr 10.99.0.7/24 --block 70000")).is_ok_and(|o| o.block.is_empty()));
        let live = o.with_control("--allow udp:9987 --block 445").unwrap();
        assert_eq!((live.policy().mode, live.policy().allow.udp.clone(), live.policy().block.tcp.clone()), (firewall::Mode::Strict, vec![(9987, 9987)], vec![(445, 445)]));
        assert!(o.with_control("--mtu 9").is_err() && o.with_control("--allow").is_err());
        assert!(parse(&args("--install-adapter")).is_ok_and(|o| o.mode == Mode::InstallAdapter));
        assert!(parse(&args("--remove-adapter --name bad/name")).is_err());
        assert!(parse(&args("--rendezvous 4000:tok --addr 10.99.0.7/24")).is_ok_and(|o| o.rendezvous.is_some_and(|r| r.port == 4000)));
        assert!(parse(&args("--rendezvous 4000:tok --sidecar f --addr 10.99.0.7/24")).is_err(), "one or the other");
        assert!(parse(&args("--rendezvous 4000: --addr 10.99.0.7/24")).is_err());
    }
}
