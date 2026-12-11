//! Discord Rich Presence over the local Discord client's IPC endpoint: a handshake, then
//! SET_ACTIVITY frames. No SDK: a Unix socket on Linux and macOS, a named pipe on Windows.

use std::io::{Read, Write};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// The Discord application this presence belongs to (Developer Portal > Applications > General
/// Information > Application ID). Empty keeps the feature off and its setting greyed.
pub const CLIENT_ID: &str = "1535327330032160948";

/// Discord drops updates that come faster than one per 15 s, so the worker coalesces to that.
const MIN_INTERVAL: Duration = Duration::from_secs(15);
const RETRY: Duration = Duration::from_secs(15);
/// A resend now and then also finds out that Discord went away and came back.
const KEEPALIVE: Duration = Duration::from_secs(60);
/// Discord's limit for the two text lines.
const TEXT_MAX: usize = 128;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Activity {
    pub details: String,
    pub state: String,
    /// Unix seconds the session began, for Discord's elapsed clock.
    pub start: Option<u64>,
}

pub struct Presence {
    tx: Sender<Option<Activity>>,
}

impl Presence {
    /// Spawns the worker; it connects once there is something to show and retries quietly.
    pub fn start() -> Presence {
        let (tx, rx) = mpsc::channel();
        let _ = std::thread::Builder::new().name("discord-presence".into()).spawn(move || worker(rx));
        Presence { tx }
    }

    /// `None` clears the presence and disconnects, so "Playing Porthole" leaves the profile.
    pub fn set(&self, activity: Option<Activity>) {
        let _ = self.tx.send(activity);
    }
}

fn worker(rx: mpsc::Receiver<Option<Activity>>) {
    let mut wanted: Option<Activity> = None;
    let mut shown: Option<Activity> = None;
    let mut conn: Option<Connection> = None;
    let mut last_send = Instant::now() - MIN_INTERVAL;
    let mut last_try = Instant::now() - RETRY;
    let mut said_missing = false;
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(activity) => wanted = activity,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if wanted.is_none() {
            if let Some(mut c) = conn.take() {
                let _ = c.set_activity(None);
                crate::logbook::line("discord presence cleared");
            }
            shown = None;
            continue;
        }
        if conn.is_none() {
            if last_try.elapsed() < RETRY {
                continue;
            }
            last_try = Instant::now();
            match Connection::open() {
                Some(c) => {
                    conn = Some(c);
                    shown = None;
                    said_missing = false;
                    crate::logbook::line("discord presence connected");
                }
                None => {
                    if !said_missing {
                        crate::logbook::line("discord presence: no Discord client found, retrying quietly");
                        said_missing = true;
                    }
                    continue;
                }
            }
        }
        let due = wanted != shown || last_send.elapsed() >= KEEPALIVE;
        if due && last_send.elapsed() >= MIN_INTERVAL {
            let sent = conn.as_mut().is_some_and(|c| c.set_activity(wanted.as_ref()).is_ok());
            if sent {
                shown = wanted.clone();
                last_send = Instant::now();
            } else {
                conn = None;
                shown = None;
                crate::logbook::line("discord presence lost, will reconnect");
            }
        }
    }
}

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::fs::File;

struct Connection {
    stream: Stream,
    nonce: u64,
}

impl Connection {
    fn open() -> Option<Connection> {
        let mut c = Connection { stream: connect()?, nonce: 0 };
        c.send(0, &serde_json::json!({ "v": 1, "client_id": CLIENT_ID })).ok()?;
        let (op, reply) = c.recv().ok()?;
        // READY comes as a DISPATCH; an unknown application id gets a CLOSE instead.
        (op == 1 && reply.get("evt").and_then(|e| e.as_str()) == Some("READY")).then_some(c)
    }

    fn set_activity(&mut self, activity: Option<&Activity>) -> std::io::Result<()> {
        self.nonce += 1;
        let activity = activity.map(|a| {
            let mut v = serde_json::json!({ "assets": { "large_image": "porthole", "large_text": "Porthole" } });
            // Discord rejects a text field shorter than two characters, so an empty one is left out.
            if a.details.chars().count() >= 2 {
                v["details"] = a.details.chars().take(TEXT_MAX).collect::<String>().into();
            }
            if a.state.chars().count() >= 2 {
                v["state"] = a.state.chars().take(TEXT_MAX).collect::<String>().into();
            }
            if let Some(start) = a.start {
                v["timestamps"] = serde_json::json!({ "start": start });
            }
            v
        });
        let frame = serde_json::json!({
            "cmd": "SET_ACTIVITY",
            "args": { "pid": std::process::id(), "activity": activity },
            "nonce": self.nonce.to_string(),
        });
        self.send(1, &frame)?;
        let (_, reply) = self.recv()?;
        if reply.get("evt").and_then(|e| e.as_str()) == Some("ERROR") {
            let why = reply["data"]["message"].as_str().unwrap_or("unknown error");
            crate::logbook::line(&format!("discord presence rejected: {why}"));
        }
        Ok(())
    }

    fn send(&mut self, op: u32, payload: &serde_json::Value) -> std::io::Result<()> {
        self.stream.write_all(&encode_frame(op, &payload.to_string()))?;
        self.stream.flush()
    }

    fn recv(&mut self) -> std::io::Result<(u32, serde_json::Value)> {
        let mut head = [0u8; 8];
        self.stream.read_exact(&mut head)?;
        let (op, len) = decode_head(head);
        if len > 1 << 20 {
            return Err(std::io::Error::other("frame too large"));
        }
        let mut body = vec![0u8; len];
        self.stream.read_exact(&mut body)?;
        let value = serde_json::from_slice(&body).map_err(std::io::Error::other)?;
        Ok((op, value))
    }
}

/// Discord's frame: little-endian opcode and length, then the JSON.
fn encode_frame(op: u32, body: &str) -> Vec<u8> {
    let mut frame = Vec::with_capacity(8 + body.len());
    frame.extend_from_slice(&op.to_le_bytes());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(body.as_bytes());
    frame
}

fn decode_head(head: [u8; 8]) -> (u32, usize) {
    let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    (op, len as usize)
}

/// Discord listens on the first free of ten numbered sockets; the sandboxed builds keep theirs
/// in a subdirectory of the runtime dir, and macOS uses the per-user temp dir.
#[cfg(unix)]
fn connect() -> Option<Stream> {
    use std::path::PathBuf;
    let mut dirs = Vec::new();
    if let Some(runtime) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        dirs.push(runtime.join("app/com.discordapp.Discord"));
        dirs.push(runtime.join("snap.discord"));
        dirs.push(runtime);
    }
    let temp = ["TMPDIR", "TMP", "TEMP"].iter().find_map(std::env::var_os).map(PathBuf::from);
    dirs.push(temp.unwrap_or_else(|| PathBuf::from("/tmp")));
    for dir in dirs {
        for i in 0..10 {
            if let Ok(stream) = Stream::connect(dir.join(format!("discord-ipc-{i}"))) {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
                return Some(stream);
            }
        }
    }
    None
}

#[cfg(windows)]
fn connect() -> Option<Stream> {
    (0..10).find_map(|i| std::fs::OpenOptions::new().read(true).write(true).open(format!(r"\\.\pipe\discord-ipc-{i}")).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let frame = encode_frame(1, r#"{"cmd":"SET_ACTIVITY"}"#);
        assert_eq!(&frame[..8], &[1, 0, 0, 0, 22, 0, 0, 0]);
        assert_eq!(decode_head(frame[..8].try_into().unwrap()), (1, 22));
        assert_eq!(&frame[8..], br#"{"cmd":"SET_ACTIVITY"}"#);
    }
}
