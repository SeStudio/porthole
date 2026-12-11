//! Loopback socket between Porthole and an addon's native helper, guarded by a token in a
//! user-only-readable file. Frames: u32 big-endian length, one tag byte, payload. No serialization
//! library, so a helper in any language is easy.

use std::io::{self, Read, Write};
use std::path::Path;

pub const MAX_FRAME: usize = 64 * 1024;

const T_HELLO: u8 = 1;
const T_MEMBERS: u8 = 2;
const T_DGRAM: u8 = 3;
const T_LOG: u8 = 4;
const T_BYE: u8 = 5;
const T_CONTROL: u8 = 6;
const T_FAILED: u8 = 7;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    /// Helper -> Porthole, first frame: the rendezvous token.
    Hello { token: String },
    /// Porthole -> helper on each lobby change: every member's id, and the helper's own.
    Members { you: u64, ids: Vec<u64> },
    /// Helper -> Porthole: send data to member (0 = every other member). Porthole -> helper: data
    /// arrived from member.
    Dgram { member: u64, data: Vec<u8> },
    Log { line: String },
    Bye,
    /// Porthole -> helper: CLI-style arguments to apply while running (the LAN helper's firewall
    /// lists).
    Control { text: String },
    /// Helper -> Porthole, first frame in place of the hello: why it gave up before starting.
    Failed { token: String, reason: String },
}

impl Frame {
    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        if let Frame::Dgram { member, data } = self {
            return Self::write_dgram(w, *member, data);
        }
        let mut body = Vec::with_capacity(32);
        match self {
            Frame::Hello { token } => {
                body.push(T_HELLO);
                body.extend_from_slice(token.as_bytes());
            }
            Frame::Members { you, ids } => {
                body.push(T_MEMBERS);
                body.extend_from_slice(&you.to_be_bytes());
                for id in ids {
                    body.extend_from_slice(&id.to_be_bytes());
                }
            }
            Frame::Dgram { .. } => unreachable!("written above"),
            Frame::Log { line } => {
                body.push(T_LOG);
                body.extend_from_slice(line.as_bytes());
            }
            Frame::Bye => body.push(T_BYE),
            Frame::Control { text } => {
                body.push(T_CONTROL);
                body.extend_from_slice(text.as_bytes());
            }
            Frame::Failed { token, reason } => {
                body.push(T_FAILED);
                body.extend_from_slice(token.as_bytes());
                body.push(0);
                body.extend_from_slice(reason.as_bytes());
            }
        }
        if body.len() > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame too large"));
        }
        w.write_all(&(body.len() as u32).to_be_bytes())?;
        w.write_all(&body)
    }

    /// Writes a Dgram without copying the payload into a frame first (the hot path).
    pub fn write_dgram(w: &mut impl Write, member: u64, data: &[u8]) -> io::Result<()> {
        let len = 1 + 8 + data.len();
        if len > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame too large"));
        }
        let mut head = [0u8; 13];
        head[..4].copy_from_slice(&(len as u32).to_be_bytes());
        head[4] = T_DGRAM;
        head[5..].copy_from_slice(&member.to_be_bytes());
        w.write_all(&head)?;
        w.write_all(data)
    }

    pub fn read(r: &mut impl Read) -> io::Result<Frame> {
        let mut len = [0u8; 4];
        r.read_exact(&mut len)?;
        let len = u32::from_be_bytes(len) as usize;
        if len == 0 || len > MAX_FRAME {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad frame length"));
        }
        let mut body = vec![0u8; len];
        r.read_exact(&mut body)?;
        let payload = &body[1..];
        let bad = || io::Error::new(io::ErrorKind::InvalidData, "bad frame");
        let text = |b: &[u8]| String::from_utf8(b.to_vec()).map_err(|_| bad());
        Ok(match body[0] {
            T_HELLO => Frame::Hello { token: text(payload)? },
            T_MEMBERS => {
                if payload.len() < 8 || payload.len() % 8 != 0 {
                    return Err(bad());
                }
                let you = u64::from_be_bytes(payload[..8].try_into().unwrap());
                let ids = payload[8..].chunks(8).map(|c| u64::from_be_bytes(c.try_into().unwrap())).collect();
                Frame::Members { you, ids }
            }
            T_DGRAM => {
                if payload.len() < 8 {
                    return Err(bad());
                }
                let member = u64::from_be_bytes(payload[..8].try_into().unwrap());
                Frame::Dgram { member, data: payload[8..].to_vec() }
            }
            T_LOG => Frame::Log { line: text(payload)? },
            T_BYE => Frame::Bye,
            T_CONTROL => Frame::Control { text: text(payload)? },
            T_FAILED => {
                let split = payload.iter().position(|b| *b == 0).ok_or_else(bad)?;
                Frame::Failed { token: text(&payload[..split])?, reason: text(&payload[split + 1..])? }
            }
            _ => return Err(bad()),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rendezvous {
    pub port: u16,
    pub token: String,
}

impl Rendezvous {
    pub fn write(&self, path: &Path) -> io::Result<()> {
        std::fs::write(path, format!("{}\n{}\n", self.port, self.token))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    pub fn read(path: &Path) -> io::Result<Rendezvous> {
        let text = std::fs::read_to_string(path)?;
        let mut lines = text.lines();
        let port = lines.next().and_then(|p| p.trim().parse().ok());
        let token = lines.next().map(|t| t.trim().to_owned());
        match (port, token) {
            (Some(port), Some(token)) if !token.is_empty() => Ok(Rendezvous { port, token }),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "bad rendezvous file")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let frames = [
            Frame::Hello { token: "abc".into() },
            Frame::Members { you: 7, ids: vec![7, 9, u64::MAX] },
            Frame::Members { you: 1, ids: vec![] },
            Frame::Dgram { member: 0, data: vec![1, 2, 3] },
            Frame::Dgram { member: 42, data: vec![] },
            Frame::Log { line: "hi".into() },
            Frame::Bye,
            Frame::Control { text: "--allow udp:9987".into() },
            Frame::Failed { token: "abc".into(), reason: "could not assign the address".into() },
        ];
        let mut buf = Vec::new();
        for f in &frames {
            f.write(&mut buf).unwrap();
        }
        let mut cursor = &buf[..];
        for f in &frames {
            assert_eq!(&Frame::read(&mut cursor).unwrap(), f);
        }
        assert!(Frame::read(&mut cursor).is_err());

        let mut fast = Vec::new();
        Frame::write_dgram(&mut fast, 42, &[9, 8]).unwrap();
        assert_eq!(Frame::read(&mut &fast[..]).unwrap(), Frame::Dgram { member: 42, data: vec![9, 8] });
    }

    #[test]
    fn oversize_and_garbage_are_refused() {
        assert!(Frame::Dgram { member: 0, data: vec![0; MAX_FRAME] }.write(&mut Vec::new()).is_err());
        let mut junk: &[u8] = &[0, 0, 0, 2, 99, 1];
        assert!(Frame::read(&mut junk).is_err());
        let mut short: &[u8] = &[0, 0, 0, 3, T_MEMBERS, 1, 2];
        assert!(Frame::read(&mut short).is_err());
    }

    #[test]
    fn rendezvous_file_round_trips() {
        let dir = std::env::temp_dir().join(format!("porthole-sidecar-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sidecar.txt");
        let r = Rendezvous { port: 40001, token: "deadbeef".into() };
        r.write(&path).unwrap();
        assert_eq!(Rendezvous::read(&path).unwrap(), r);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
