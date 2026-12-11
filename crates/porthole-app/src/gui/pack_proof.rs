//! Which packs Steam last confirmed, and for which account, kept so anonymous mode can still wear
//! them: it runs on the settings of the account that signed in last. A copied config
//! does not carry them to another PC: they are signed with a key made from this machine's and this
//! user's ids. Anyone on this machine can read those, so it stops copying, not forging. Cosmetic only: a patched build can always lie.

use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Steam must have confirmed the packs this recently; a refund shows on the next Steam run.
const VALID_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const FILE: &str = "packs.bin";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Proof {
    account: u64,
    pub supporter: bool,
    pub supporter_since: Option<u64>,
    pub halloween: bool,
    pub neon: bool,
    pub winter: bool,
    verified_at: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn path() -> Option<PathBuf> {
    crate::config::Config::path().and_then(|p| p.parent().map(|d| d.join(FILE)))
}

/// Records what Steam just confirmed; owning nothing removes the proof.
pub fn save(account: u64, supporter: bool, supporter_since: Option<u64>, halloween: bool, neon: bool, winter: bool) {
    let Some(path) = path() else { return };
    if !supporter && !halloween && !neon && !winter {
        let _ = std::fs::remove_file(path);
        return;
    }
    let proof = Proof { account, supporter, supporter_since, halloween, neon, winter, verified_at: now() };
    if let Some(sealed) = seal(encode(&proof).as_bytes()) {
        let _ = std::fs::write(path, sealed);
    }
}

/// Another account's packs are not this one's to wear.
pub fn load(account: u64) -> Option<Proof> {
    let sealed = std::fs::read(path()?).ok()?;
    let proof = decode(&String::from_utf8(unseal(&sealed)?).ok()?)?;
    let age = now().checked_sub(proof.verified_at)?;
    (age <= VALID_FOR.as_secs() && proof.account == account).then_some(proof)
}

fn encode(p: &Proof) -> String {
    // Older readers stop at the verification time and keep recognizing their packs.
    let mut body = format!("v2;{};{};{};{};{}", p.account, u8::from(p.supporter), p.supporter_since.unwrap_or(0), u8::from(p.halloween), p.verified_at);
    if p.neon {
        body.push_str(";neon");
    }
    if p.winter {
        body.push_str(";winter");
    }
    body
}

fn decode(text: &str) -> Option<Proof> {
    let mut parts = text.split(';');
    // A proof from before accounts were told apart counts only until one signs in.
    let version = parts.next()?;
    let account = match version {
        "v1" => 0,
        "v2" => parts.next()?.parse().ok()?,
        _ => return None,
    };
    let supporter = parts.next()? == "1";
    let since: u64 = parts.next()?.parse().ok()?;
    let halloween = parts.next()? == "1";
    let verified_at = parts.next()?.parse().ok()?;
    let neon = version == "v2" && parts.clone().any(|pack| pack == "neon");
    let winter = version == "v2" && parts.any(|pack| pack == "winter");
    Some(Proof { account, supporter, supporter_since: (since != 0).then_some(since), halloween, neon, winter, verified_at })
}

fn seal(data: &[u8]) -> Option<Vec<u8>> {
    let tag = ring::hmac::sign(&machine_key()?, data);
    let mut out = data.to_vec();
    out.push(b'\n');
    out.extend(tag.as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>().into_bytes());
    Some(out)
}

fn unseal(data: &[u8]) -> Option<Vec<u8>> {
    let at = data.iter().rposition(|b| *b == b'\n')?;
    let (body, hex) = (&data[..at], std::str::from_utf8(&data[at + 1..]).ok()?);
    let tag: Vec<u8> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect::<Option<_>>()?;
    ring::hmac::verify(&machine_key()?, body, &tag).ok()?;
    Some(body.to_vec())
}

/// This machine and this user: a proof signed here does not verify on a copy elsewhere.
fn machine_key() -> Option<ring::hmac::Key> {
    let machine = machine_id()?;
    let seed = format!("porthole-packs-v1;{machine};{}", user_id());
    let digest = ring::digest::digest(&ring::digest::SHA256, seed.as_bytes());
    Some(ring::hmac::Key::new(ring::hmac::HMAC_SHA256, digest.as_ref()))
}

#[cfg(not(windows))]
fn user_id() -> String {
    // SAFETY: getuid has no preconditions.
    unsafe { libc::getuid() }.to_string()
}

#[cfg(windows)]
fn user_id() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

#[cfg(windows)]
fn machine_id() -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, name) = (wide(r"SOFTWARE\Microsoft\Cryptography"), wide("MachineGuid"));
    let (mut buf, mut len) = ([0u16; 64], 128u32);
    // SAFETY: a string read into a buffer of the byte length passed.
    let read = unsafe {
        RegGetValueW(HKEY_LOCAL_MACHINE, key.as_ptr(), name.as_ptr(), RRF_RT_REG_SZ, std::ptr::null_mut(), buf.as_mut_ptr().cast(), &mut len)
    };
    let chars = (len as usize / 2).min(buf.len());
    let id = String::from_utf16_lossy(&buf[..chars]).trim_end_matches('\0').to_owned();
    (read == 0 && !id.is_empty()).then_some(id)
}

#[cfg(target_os = "linux")]
fn machine_id() -> Option<String> {
    ["/etc/machine-id", "/var/lib/dbus/machine-id"]
        .iter()
        .find_map(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

#[cfg(target_os = "macos")]
fn machine_id() -> Option<String> {
    let out = std::process::Command::new("ioreg").args(["-rd1", "-c", "IOPlatformExpertDevice"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().find(|l| l.contains("IOPlatformUUID"))?;
    line.rsplit('"').nth(1).map(str::to_owned).filter(|s| !s.is_empty())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn machine_id() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_reads_back_and_a_tampered_one_does_not() {
        let p = Proof { account: 76_561_198_000_000_001, supporter: true, supporter_since: Some(1_754_000_000), halloween: false, neon: true, winter: true, verified_at: 1_790_000_000 };
        assert_eq!(decode(&encode(&p)), Some(p));
        let older = decode("v1;1;0;1;1790000000").expect("a proof from before accounts reads");
        assert_eq!((older.account, older.supporter, older.halloween), (0, true, true));
        let v2 = decode("v2;76561198000000001;1;0;1;1790000000").unwrap();
        assert!(v2.supporter && v2.halloween && !v2.neon && !older.neon);
        assert_eq!(v2.account, p.account);
        let encoded = encode(&p);
        let legacy_fields: Vec<_> = encoded.split(';').take(6).collect();
        assert_eq!(decode(&legacy_fields.join(";")), Some(Proof { neon: false, winter: false, ..p }));
        let Some(sealed) = seal(encoded.as_bytes()) else { return };
        assert_eq!(unseal(&sealed).as_deref(), Some(encode(&p).as_bytes()));
        let mut forged = sealed.clone();
        forged[3] ^= 1;
        assert!(unseal(&forged).is_none(), "an edited proof fails");
    }

    #[cfg(windows)]
    #[test]
    fn windows_gives_a_machine_id() {
        assert!(machine_id().is_some_and(|id| id.len() >= 32), "{:?}", machine_id());
    }
}
