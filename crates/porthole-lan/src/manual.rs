//! The manual Linux command can stay with the terminal or start a detached helper.
use std::ffi::OsStr;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::{self, IsTerminal, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::{SocketAddr, UnixDatagram, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use porthole_sidecar::Rendezvous;

const READY_FD: &str = "PORTHOLE_MANUAL_LAN_READY_FD";

pub enum Startup {
    Direct,
    Foreground(UnixDatagram),
    Detached(UnixStream),
}

impl Startup {
    pub fn ready(self) -> io::Result<()> {
        match self {
            Self::Direct => {}
            Self::Foreground(guard) => drop(guard),
            Self::Detached(mut socket) => socket.write_all(b"1")?,
        }
        Ok(())
    }
}

pub enum Launch {
    Run(Startup),
    Exit,
}

fn confirm(question: &str) -> io::Result<bool> {
    eprint!("{question} [Y/n, defaults to yes in 8 seconds] ");
    io::stderr().flush()?;
    let mut fd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // poll only borrows this single descriptor for the duration of the call.
    match unsafe { libc::poll(&mut fd, 1, 8000) } {
        -1 => Err(io::Error::last_os_error()),
        0 => {
            eprintln!("yes");
            Ok(true)
        }
        _ => {
            let mut line = String::new();
            if io::stdin().read_line(&mut line)? == 0 {
                return Err(io::Error::other("terminal closed before confirmation"));
            }
            Ok(matches!(
                line.trim().to_ascii_lowercase().as_str(),
                "" | "y" | "yes"
            ))
        }
    }
}

// Match the executable, sidecar and TAP before signalling. The pidfd guards against PID reuse.
fn helper_owner(sidecar: &str, iface: &str) -> io::Result<Option<OwnedFd>> {
    let own_exe = std::env::current_exe()?;
    let sidecar = fs::canonicalize(sidecar)?;
    let field = format!("iff:\t{iface}");
    for entry in fs::read_dir("/proc")?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<i32>().ok())
        else {
            continue;
        };
        let dir = entry.path();
        let matches_exe = || {
            fs::read_link(dir.join("exe")).is_ok_and(|exe| {
                exe.as_os_str()
                    .as_bytes()
                    .strip_suffix(b" (deleted)")
                    .unwrap_or(exe.as_os_str().as_bytes())
                    == own_exe.as_os_str().as_bytes()
            })
        };
        if !matches_exe() {
            continue;
        }
        let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
        if fd < 0 {
            continue;
        }
        let pidfd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        if !matches_exe() {
            continue;
        }
        let Ok(cmdline) = fs::read(dir.join("cmdline")) else {
            continue;
        };
        let args = cmdline.split(|b| *b == 0).collect::<Vec<_>>();
        if !args.windows(2).any(|a| {
            a[0] == b"--sidecar"
                && fs::canonicalize(dir.join("cwd").join(OsStr::from_bytes(a[1])))
                    .ok()
                    .as_ref()
                    == Some(&sidecar)
        }) {
            continue;
        }
        let Ok(fds) = fs::read_dir(dir.join("fdinfo")) else {
            continue;
        };
        if fds.flatten().any(|f| {
            fs::read_to_string(f.path()).is_ok_and(|s| s.lines().any(|line| line == field))
        }) {
            return Ok(Some(pidfd));
        }
    }
    Ok(None)
}

fn stop_helper(fd: OwnedFd) -> io::Result<()> {
    if unsafe {
        libc::syscall(
            libc::SYS_pidfd_send_signal,
            fd.as_raw_fd(),
            libc::SIGTERM,
            std::ptr::null::<libc::siginfo_t>(),
            0,
        )
    } < 0
    {
        let e = io::Error::last_os_error();
        if e.raw_os_error() != Some(libc::ESRCH) {
            return Err(e);
        }
    }
    let mut poll = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    match unsafe { libc::poll(&mut poll, 1, 15000) } {
        1 => Ok(()),
        -1 => Err(io::Error::last_os_error()),
        _ => Err(io::Error::other(
            "previous Virtual LAN helper is still shutting down",
        )),
    }
}

pub fn launch(sidecar: &str, addr: &str, background: bool) -> io::Result<Launch> {
    if let Some(fd) = std::env::var_os(READY_FD) {
        let fd = fd
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|fd| *fd > libc::STDERR_FILENO)
            .ok_or_else(|| io::Error::other("invalid Virtual LAN readiness descriptor"))?;
        // Do not pass the startup socket to commands used to configure the network.
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
            return Err(io::Error::last_os_error());
        }
        return Ok(Launch::Run(Startup::Detached(unsafe {
            UnixStream::from_raw_fd(fd)
        })));
    }

    let tty = io::stdin().is_terminal() && io::stderr().is_terminal();
    if sidecar.is_empty() || !(tty || background) {
        return Ok(Launch::Run(Startup::Direct));
    }
    let rv = Rendezvous::read(Path::new(sidecar))?;
    let mut key = std::collections::hash_map::DefaultHasher::new();
    rv.token.hash(&mut key);
    let name = format!("porthole-manual-lan-{}-{:016x}", rv.port, key.finish());
    // Serialize manual starts and replacements until the helper is ready.
    let guard = UnixDatagram::bind_addr(&SocketAddr::from_abstract_name(name.as_bytes())?)
        .map_err(|e| {
            if e.kind() == io::ErrorKind::AddrInUse {
                io::Error::other("a Virtual LAN helper is already starting for this session")
            } else {
                e
            }
        })?;
    let old = if let Some((iface, ip)) = crate::adapter::lan_holder(addr)
        && crate::adapter::split_cidr(addr).is_some_and(|(wanted, _)| wanted == ip)
    {
        Some(helper_owner(sidecar, &iface)?.ok_or_else(|| {
            io::Error::other(format!(
                "{ip} is already in use on {iface} by a different session"
            ))
        })?)
    } else {
        None
    };
    if old.is_some()
        && tty
        && !confirm("Replace the Virtual LAN helper for this Porthole session?")?
    {
        eprintln!("Keeping the current helper.");
        return Ok(Launch::Exit);
    }
    let detach = background || confirm("Run Virtual LAN in the background?")?;
    if let Some(fd) = old {
        stop_helper(fd)?;
    }
    if !detach {
        return Ok(Launch::Run(Startup::Foreground(guard)));
    }

    let (mut parent, child) = UnixStream::pair()?;
    parent.set_read_timeout(Some(Duration::from_secs(180)))?;
    let fd = child.as_raw_fd();
    let mut command = Command::new(std::env::current_exe()?);
    command
        .args(std::env::args_os().skip(1))
        .env(READY_FD, fd.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The child needs a new session and just its end of the startup socket across exec.
    unsafe {
        command.pre_exec(move || {
            if libc::setsid() == -1 || libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut process = command.spawn()?;
    drop(child);
    match parent.read_exact(&mut [0]) {
        Ok(()) => {
            eprintln!(
                "Virtual LAN is ready. You can close this terminal. The helper stops when Porthole disconnects."
            );
            Ok(Launch::Exit)
        }
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
            let status = process.wait()?;
            Err(io::Error::other(format!(
                "Virtual LAN helper exited before it was ready ({status}). Run it in the terminal for details."
            )))
        }
        Err(e) => Err(io::Error::other(format!(
            "Virtual LAN helper did not report readiness ({e}). Run it in the terminal for details."
        ))),
    }
}
