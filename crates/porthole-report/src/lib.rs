//! Crash and issue reporting.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

mod symbols;
#[cfg(feature = "dialogs")]
mod dialogs;
#[cfg(all(feature = "dialogs", target_os = "linux"))]
pub use dialogs::clipboard_hold;
#[cfg(feature = "dialogs")]
pub use dialogs::report;

// Set the report destination when building the official release.
const WEBHOOK: Option<&str> = option_env!("PORTHOLE_REPORT_URL");
// Short and split so a blocked network fails over fast instead of hanging, not staring for 10s.
#[cfg(feature = "https")]
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(6);
/// Raw-log cap before gzip. Chosen so the gzipped upload stays well under a heavy DPI throttle
/// (~20KB to blocked domains on some networks); text gzips ~5-10x. Keeps the head and crash tail.
const CLAMP: usize = 120 * 1024;

/// Caps the inline error excerpt to stay under Discord's 2000-char content limit after the
/// header, code fence and JSON escaping.
const EXCERPT_CAP: usize = 1500;

/// Hard ceiling on one request. The proxy (Cloudflare, 100 MB body, 128 MB worker memory) and Discord
/// (25 MiB per request) take far more, but a report is 10-30 KB gzipped and Steam logs add ~200 KB:
/// anything near this is a bug, not a report.
const MAX_REQUEST: usize = 1024 * 1024;
/// Where a log's header and sign-in line live; read with the tail so a gigabyte log is never loaded.
const HEAD: u64 = 64 * 1024;
const NOTE_CAP: usize = 4000;
/// Sends per install. A crash loop with automatic sending (a restarting service, say) would otherwise
/// post once per launch, and every user's reports share the proxy's daily request quota.
const PER_HOUR: usize = 6;
const PER_DAY: usize = 20;

static STATE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Where the send budget is kept. Unset (tests, a front end that never calls it), nothing is counted.
pub fn set_state_dir(dir: &Path) {
    let _ = STATE_DIR.set(dir.to_path_buf());
}

#[cfg(windows)]
pub fn attach_parent_console() {
    // SAFETY: attaching to the parent process console is a benign no-op when there is none.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
}

pub mod steamlogs;

pub fn send_only(log_path: &Path) -> Result<(), String> {
    send(log_path)
}

/// The line between a report's snapshot and its log. No log line can be it: each starts with
/// its time.
pub const LOG_MARK: &str = "[log]";
/// A snapshot is a few KB; past this its tail is cut so it never crowds out the log.
const SNAPSHOT_CAP: usize = 48 * 1024;

/// One file: what the program was doing on top, the log under it.
pub fn with_snapshot(snapshot: &str, log: &[u8]) -> Vec<u8> {
    let mut cut = snapshot.len().min(SNAPSHOT_CAP);
    while !snapshot.is_char_boundary(cut) {
        cut -= 1;
    }
    let mut out = Vec::with_capacity(cut + log.len() + 16);
    out.extend_from_slice(snapshot[..cut].trim_end().as_bytes());
    out.extend_from_slice(if cut < snapshot.len() { b"\n(snapshot cut)\n" } else { b"\n" });
    out.extend_from_slice(format!("\n{LOG_MARK}\n").as_bytes());
    out.extend_from_slice(log);
    out
}

/// Where the log starts in a file that opens with a snapshot.
fn log_start(raw: &[u8]) -> Option<usize> {
    let mark = format!("\n{LOG_MARK}\n");
    let scan = &raw[..raw.len().min(SNAPSHOT_CAP + 64)];
    scan.windows(mark.len()).position(|w| w == mark.as_bytes()).map(|at| at + mark.len())
}

/// Where a crashed run's last snapshot waits beside its log.
pub fn snapshot_beside(log_path: &Path) -> PathBuf {
    let mut name = log_path.as_os_str().to_owned();
    name.push(".state");
    PathBuf::from(name)
}

/// A log ready to send: under the snapshot kept beside it, when there is one.
pub fn read_report(log_path: &Path) -> std::io::Result<Vec<u8>> {
    let raw = read_log(log_path)?;
    match std::fs::read_to_string(snapshot_beside(log_path)) {
        Ok(snapshot) if log_start(&raw).is_none() && !snapshot.trim().is_empty() => Ok(with_snapshot(&snapshot, &raw)),
        _ => Ok(raw),
    }
}

/// `steam_logs` is the scrubbed text from `steamlogs::collect`. `snapshot` is what Porthole was
/// doing when the report was asked for; it goes on top of the log, in the same file.
pub fn send_issue(message: &str, log_path: Option<&Path>, steam_logs: Option<Vec<u8>>, snapshot: Option<String>) -> Result<(), String> {
    let webhook = WEBHOOK.filter(|url| !url.is_empty()).ok_or("issue reporting is not configured")?;
    let message = &cap(message, NOTE_CAP);
    let content = build_issue_content(message, log_path.is_some(), steam_logs.is_some());
    let payload = format!("{{\"username\":\"Porthole Issue Reporter\",\"content\":\"{content}\"}}");
    let mut files = Vec::new();
    if let Some(p) = log_path {
        files.push(issue_file(p, snapshot.as_deref(), message)?);
    }
    if let Some(text) = steam_logs {
        files.push((format!("steam-logs-{}.txt.gz", now_stamp()), gzip(&text)));
    }
    if files.is_empty() {
        return post_json(webhook, &payload);
    }
    post_files(webhook, &payload, &files)
}

fn issue_file(log_path: &Path, snapshot: Option<&str>, message: &str) -> Result<(String, Vec<u8>), String> {
    let raw = match snapshot {
        Some(snapshot) => with_snapshot(snapshot, &read_log(log_path).map_err(|e| e.to_string())?),
        None => read_report(log_path).map_err(|e| e.to_string())?,
    };
    let name = attachment_name(&raw);
    let raw = steamlogs::scrub_own_log(symbols::annotate_log(raw));
    let (text, _) = clamp(raw);
    Ok((name, gzip(&with_note(text, message))))
}

/// The note also rides in the log itself: the message text stays behind when the file is downloaded.
fn with_note(mut log: Vec<u8>, message: &str) -> Vec<u8> {
    let note = message.trim();
    if !note.is_empty() {
        log.extend_from_slice(format!("\n---- user's note ----\n{note}\n").as_bytes());
    }
    log
}

fn build_issue_content(message: &str, has_log: bool, has_steam_logs: bool) -> String {
    let log_note = match (has_log, has_steam_logs) {
        (true, true) => " · Steam client logs attached",
        (true, false) => "",
        (false, true) => " · no log attached · Steam client logs attached",
        (false, false) => " · no log attached",
    };
    let msg = message.trim();
    let body = if msg.is_empty() {
        format!("Issue report{log_note}")
    } else {
        let safe: String = msg.chars().map(|c| if c == '`' { '\'' } else { c }).collect();
        format!("Issue report{log_note}\n```\n{}\n```", cap(&safe, EXCERPT_CAP))
    };
    json_escape(&body)
}



fn send(log_path: &Path) -> Result<(), String> {
    let webhook = WEBHOOK.filter(|w| !w.is_empty()).ok_or("crash reporting is not configured")?;
    let raw = read_report(log_path).map_err(|e| e.to_string())?;
    let name = attachment_name(&raw);
    let user = user_token(&raw);
    let raw = steamlogs::scrub_own_log(symbols::annotate_log(raw));
    let err = error_excerpt(&raw[log_start(&raw).unwrap_or(0)..]);
    let (text, truncated) = clamp(raw);
    // ALWAYS gzip, whatever the size: every genuine report is then the same shape (a
    // <stamp>.log.gz from the "Porthole Crash Reporter" user), so junk a troll POSTs to the
    // extracted webhook URL stands out and filters easily.
    let gz = gzip(&text);
    let content = build_content(user.as_deref(), err.as_deref(), truncated);
    let payload =
        format!("{{\"username\":\"Porthole Crash Reporter\",\"content\":\"{content}\"}}");
    let files = [(name, gz)];
    post_files(webhook, &payload, &files)
}

/// Builds the upload filename from the log's first line (porthole <ver> (<hash> <time>) on <os>)
/// as <os>-<ver>-<hash>-<buildtime>-<yyyymmdd-hhmmss>.log.gz; the send-time suffix keeps repeat
/// downloads from one build distinct. Falls back to a generic dated name without the stamp line.
fn attachment_name(raw: &[u8]) -> String {
    let stamp = stamp_from_log(raw).unwrap_or_else(|| "porthole".into());
    format!("{stamp}-{}.log.gz", now_stamp())
}

fn now_stamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let (y, mo, d, h, mi, s) = civil_utc(secs);
    format!("{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}")
}

/// Unix seconds -> (year, month, day, hour, minute, second) UTC, via Howard Hinnant's
/// days-from-civil inverse (hence the 146097/719468 constants).
pub fn civil_utc(secs: u64) -> (i64, u32, u32, u32, u32, u32) {
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    let (h, mi, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d, h, mi, s)
}

fn stamp_from_log(raw: &[u8]) -> Option<String> {
    let end = raw.iter().position(|&b| b == b'\n').unwrap_or(raw.len());
    // trim_end drops a trailing CR (Windows-written logs) so `os` doesn't keep it.
    let line = std::str::from_utf8(raw.get(..end)?).ok()?.trim_end();
    // "[    0.000] porthole 1.0.0 (47fedbd 1785889264) on linux"
    let after = line.split("porthole ").nth(1)?;
    let version = after.split_whitespace().next()?;
    let inside = after.split('(').nth(1)?.split(')').next()?;
    let mut ids = inside.split_whitespace();
    let hash = ids.next()?;
    let time = ids.next()?;
    let os = line.rsplit(" on ").next()?;
    Some(sanitize(&format!("{os}-{version}-{hash}-{time}")))
}

/// Keeps a derived name safe as both a filename and a multipart header value (no header
/// injection): [A-Za-z0-9._-] only, everything else to -, and length-capped.
fn sanitize(s: &str) -> String {
    s.trim()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' })
        .take(80)
        .collect()
}

/// The already-redacted, non-reversible sender token the app logs for its own Steam id (the line
/// "steam id id#abcd"), so a report is attributable to one sender without exposing the id. None if
/// the app crashed before sign-in (no such line).
fn user_token(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let rest = text.lines().find_map(|l| l.split("steam id ").nth(1))?;
    let tok = rest.trim();
    (!tok.is_empty()).then(|| cap(tok, 24))
}

/// A multi-line excerpt around the fatal event for the caption, so the real error reads inline in
/// Discord without downloading the gzip. Backticks and control bytes are neutralized so the code
/// fence can't break, and the whole excerpt is capped under Discord's 2000-char content limit.
fn error_excerpt(raw: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(raw);
    let lines: Vec<&str> = text.lines().collect();
    const MARKERS: &[&str] = &[
        "panicked at", "PANIC:", "NATIVE CRASH", "fault_addr", "EXCEPTION", "SIGSEGV", "SIGABRT",
        "signal:", "error:",
    ];
    // Most specific marker, at its LAST occurrence (the fatal one; earlier ones may be blips).
    let idx = MARKERS.iter().find_map(|m| lines.iter().rposition(|l| l.contains(m)))?;
    // Panic message and backtrace / native stack FOLLOW the marker, so weight lines after it; a
    // few before give context.
    const BEFORE: usize = 6;
    const AFTER: usize = 40;
    let start = idx.saturating_sub(BEFORE);
    let end = (idx + 1 + AFTER).min(lines.len());
    let mut out = String::new();
    for l in &lines[start..end] {
        let body = l.split_once("] ").map_or(*l, |(_, rest)| rest);
        for c in body.chars() {
            out.push(if c == '`' {
                '\''
            } else if c.is_control() {
                ' '
            } else {
                c
            });
        }
        out.push('\n');
    }
    Some(cap(out.trim_end(), EXCERPT_CAP))
}

fn cap(s: &str, n: usize) -> String {
    let mut out: String = s.chars().take(n).collect();
    if s.chars().nth(n).is_some() {
        out.push('\u{2026}');
    }
    out
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn build_content(user: Option<&str>, err: Option<&str>, truncated: bool) -> String {
    let who = user.unwrap_or("unknown (before sign-in)");
    let trunc = if truncated { " · truncated" } else { "" };
    let head = format!("Crash report · `{who}`{trunc}");
    let body = match err {
        Some(e) => format!("{head}\n```\n{e}\n```"),
        None => head,
    };
    json_escape(&body)
}


/// Cuts the log to its first line and its end. A snapshot above it stays whole.
fn clamp(raw: Vec<u8>) -> (Vec<u8>, bool) {
    let log_at = log_start(&raw).unwrap_or(0);
    if raw.len() - log_at <= CLAMP {
        return (raw, false);
    }
    let head_end = log_at + raw[log_at..].iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
    let mut out = Vec::with_capacity(head_end + CLAMP + 32);
    out.extend_from_slice(&raw[..head_end]);
    out.extend_from_slice(b"[... earlier log truncated ...]\n");
    out.extend_from_slice(&raw[raw.len() - CLAMP..]);
    (out, true)
}

/// The start and the last CLAMP bytes of a log, never the whole file: a long session's log can run to
/// gigabytes.
pub fn read_log(path: &Path) -> std::io::Result<Vec<u8>> {
    head_and_tail(path, HEAD, CLAMP as u64)
}

/// A log as text, all of it up to `max` bytes and otherwise its start and mostly its end, where a crash
/// is. Bytes that are not text cannot lose the rest.
pub fn read_log_text(path: &Path, max: u64) -> std::io::Result<String> {
    let bytes = head_and_tail(path, max / 4, max - max / 4)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn head_and_tail(path: &Path, head: u64, tail: u64) -> std::io::Result<Vec<u8>> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let mut out = Vec::new();
    if len <= head + tail {
        file.take(head + tail).read_to_end(&mut out)?;
        return Ok(out);
    }
    (&mut file).take(head).read_to_end(&mut out)?;
    out.extend_from_slice(format!("\n[... {} bytes skipped ...]\n", len - head - tail).as_bytes());
    out.extend_from_slice(&read_tail(path, tail)?.0);
    Ok(out)
}

/// The last `keep` bytes of a file and its whole length.
pub fn read_tail(path: &Path, keep: u64) -> std::io::Result<(Vec<u8>, u64)> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(keep)))?;
    let mut out = Vec::new();
    file.take(keep).read_to_end(&mut out)?;
    Ok((out, len))
}

fn spend_budget() -> Result<(), String> {
    let Some(dir) = STATE_DIR.get() else { return Ok(()) };
    let path = dir.join("report-sends");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (text, _) = read_tail(&path, 4096).unwrap_or_default();
    let mut sent: Vec<u64> = String::from_utf8_lossy(&text)
        .lines()
        .filter_map(|l| l.trim().parse().ok())
        .filter(|&t| t <= now && now - t < 86_400)
        .collect();
    check_budget(&sent, now)?;
    sent.push(now);
    let _ = std::fs::write(&path, sent.iter().map(|t| format!("{t}\n")).collect::<String>());
    Ok(())
}

fn check_budget(sent: &[u64], now: u64) -> Result<(), String> {
    if sent.iter().filter(|&&t| now - t < 3600).count() >= PER_HOUR {
        return Err("too many reports sent in the last hour, try again later".into());
    }
    if sent.len() >= PER_DAY {
        return Err("too many reports sent today, try again tomorrow".into());
    }
    Ok(())
}

fn gzip(data: &[u8]) -> Vec<u8> {
    use flate2::{Compression, write::GzEncoder};
    use std::io::Write;
    let mut enc = GzEncoder::new(Vec::new(), Compression::best());
    let _ = enc.write_all(data);
    enc.finish().unwrap_or_default()
}

/// Two independent transports so one blocked TLS stack doesn't sink the report: bundled
/// ureq/rustls first (short timeouts, fails over fast), then system curl, whose different TLS
/// fingerprint often passes a filter that resets rustls. Without the bundled one, curl alone.
/// A server that answered (a 413 or 429 among the answers) gets no second copy over curl.
fn post_files(webhook: &str, payload: &str, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    let size = payload.len() + files.iter().map(|(name, data)| name.len() + data.len()).sum::<usize>();
    if size > MAX_REQUEST {
        return Err(format!("report too large to send ({} KB)", size / 1024));
    }
    spend_budget()?;
    #[cfg(feature = "https")]
    return match send_ureq(webhook, payload, files) {
        Ok(answer) => answer,
        Err(first) => send_curl(webhook, payload, files).map_err(|second| format!("{first}; curl fallback: {second}")),
    };
    #[cfg(not(feature = "https"))]
    send_curl(webhook, payload, files)
}

fn post_json(webhook: &str, payload: &str) -> Result<(), String> {
    spend_budget()?;
    #[cfg(feature = "https")]
    return match send_ureq_json(webhook, payload) {
        Ok(answer) => answer,
        Err(first) => send_curl_json(webhook, payload).map_err(|second| format!("{first}; curl fallback: {second}")),
    };
    #[cfg(not(feature = "https"))]
    send_curl_json(webhook, payload)
}

#[cfg(feature = "https")]
/// Ok(answer) once the server answered; Err only when it was never reached.
fn send_ureq(webhook: &str, payload: &str, files: &[(String, Vec<u8>)]) -> Result<Result<(), String>, String> {
    let boundary = "porthole7c3b2a1f9d8e4b6a";
    let body = multipart(boundary, payload.as_bytes(), files);
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(CONNECT_TIMEOUT)
        .timeout(TOTAL_TIMEOUT)
        .build();
    match agent
        .post(webhook)
        .set("Content-Type", &format!("multipart/form-data; boundary={boundary}"))
        .send_bytes(&body)
    {
        Ok(r) if (200..300).contains(&r.status()) => Ok(Ok(())),
        Ok(r) => Ok(Err(format!("HTTP {}", r.status()))),
        Err(ureq::Error::Status(code, _)) => Ok(Err(format!("HTTP {code}"))),
        Err(e) => Err(e.to_string()),
    }
}

fn send_curl(webhook: &str, payload: &str, files: &[(String, Vec<u8>)]) -> Result<(), String> {
    // The temp files' on-disk names are generic; curl's filename= is what Discord shows, so that
    // carries the build stamp. --fail makes HTTP >= 400 a non-zero exit.
    let mut cmd = std::process::Command::new("curl");
    // --form-string: with -F, a ';' in the text would start curl's type= and filename= options.
    cmd.args(["--fail", "-sS", "-m", &(TOTAL_TIMEOUT.as_secs() + 2).to_string(), "--form-string"])
        .arg(format!("payload_json={payload}"));
    let mut tmps = Vec::new();
    for (i, (name, gz)) in files.iter().enumerate() {
        // Unique and created fresh: the temp folder is shared with other users and other Portholes.
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let tmp = std::env::temp_dir().join(format!("porthole-report-{}-{stamp}-{i}.gz", std::process::id()));
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&tmp).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut file, gz).map_err(|e| e.to_string())?;
        cmd.arg("-F").arg(format!("files[{i}]=@{};filename={name};type=application/gzip", tmp.display()));
        tmps.push(tmp);
    }
    cmd.arg(webhook).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // curl is a console app; from our windowed process it would flash a cmd window for the whole
    // timeout. CREATE_NO_WINDOW runs it with no console.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let status = cmd.status();
    for tmp in tmps {
        let _ = std::fs::remove_file(tmp);
    }
    match status.map_err(|e| format!("curl unavailable: {e}"))? {
        s if s.success() => Ok(()),
        s => Err(format!("curl exit {:?}", s.code())),
    }
}

#[cfg(feature = "https")]
fn send_ureq_json(webhook: &str, payload: &str) -> Result<Result<(), String>, String> {
    let agent =
        ureq::AgentBuilder::new().timeout_connect(CONNECT_TIMEOUT).timeout(TOTAL_TIMEOUT).build();
    match agent.post(webhook).set("Content-Type", "application/json").send_string(payload) {
        Ok(r) if (200..300).contains(&r.status()) => Ok(Ok(())),
        Ok(r) => Ok(Err(format!("HTTP {}", r.status()))),
        Err(ureq::Error::Status(code, _)) => Ok(Err(format!("HTTP {code}"))),
        Err(e) => Err(e.to_string()),
    }
}

fn send_curl_json(webhook: &str, payload: &str) -> Result<(), String> {
    let mut cmd = std::process::Command::new("curl");
    cmd.args([
        "--fail",
        "-sS",
        "-m",
        &(TOTAL_TIMEOUT.as_secs() + 2).to_string(),
        "-H",
        "Content-Type: application/json",
        "-d",
    ])
    .arg(payload)
    .arg(webhook)
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.status().map_err(|e| format!("curl unavailable: {e}"))? {
        s if s.success() => Ok(()),
        s => Err(format!("curl exit {:?}", s.code())),
    }
}

/// Discord webhook multipart body: a payload_json field then a files[0] gzipped file field, the
/// exact shape the live webhook wants. filename is caller-sanitized (see sanitize), so it is safe
/// to interpolate into the header.
#[cfg(any(feature = "https", test))]
fn multipart(boundary: &str, payload_json: &[u8], files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut b = Vec::with_capacity(files.iter().map(|(_, gz)| gz.len() + 256).sum::<usize>() + 256);
    b.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\
             Content-Type: application/json\r\n\r\n"
        )
        .as_bytes(),
    );
    b.extend_from_slice(payload_json);
    b.extend_from_slice(b"\r\n");
    for (i, (filename, gz)) in files.iter().enumerate() {
        b.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files[{i}]\"; \
                 filename=\"{filename}\"\r\nContent-Type: application/gzip\r\n\r\n"
            )
            .as_bytes(),
        );
        b.extend_from_slice(gz);
        b.extend_from_slice(b"\r\n");
    }
    b.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    b
}

#[cfg(test)]
mod tests {
    use super::{
        CLAMP, HEAD, MAX_REQUEST, PER_DAY, PER_HOUR, attachment_name, build_content, check_budget, clamp,
        error_excerpt, gzip, json_escape, multipart, post_files, read_log_text, read_log, with_note, user_token,
        SNAPSHOT_CAP, issue_file, log_start, read_report, snapshot_beside, with_snapshot,
    };

    #[test]
    fn user_token_reads_the_redacted_id_or_none() {
        let log = "[ 0.0] porthole 1.1.2 (a 1) on linux\n[ 1.2] steam id id#4f2a\n[ 2.0] lobby ready\n";
        assert_eq!(user_token(log.as_bytes()).as_deref(), Some("id#4f2a"));
        assert_eq!(user_token(b"[ 0.0] porthole 1.1.2 (a 1) on linux\n[ 0.1] error: boom\n"), None);
    }

    #[test]
    fn error_excerpt_windows_around_the_crash() {
        let log = "[ 0.0] start\n[ 1.0] error: a recoverable blip\n\
                   [ 9.9] thread 'main' panicked at src/x.rs:1:2: called `Option::unwrap()` on a `None`\n";
        let s = error_excerpt(log.as_bytes()).unwrap();
        assert!(s.contains("panicked at src/x.rs:1:2"), "{s}");
        assert!(s.contains("start"), "{s}");
        assert!(!s.contains('`'), "{s}");
        assert!(!s.contains("[ 9.9]"), "{s}");
    }

    #[test]
    fn json_escape_survives_a_hostile_panic_message() {
        let nasty = "panic: \"quoted\" \\ path\nsecond line\ttab";
        let e = json_escape(nasty);
        assert!(!e.contains('\n') && !e.contains('\t'));
        assert!(e.contains("\\\"quoted\\\"") && e.contains("\\\\ path") && e.contains("\\n"));
        let payload =
            format!("{{\"content\":\"{}\"}}", build_content(Some("id#1"), Some(nasty), true));
        assert!(payload.matches('"').count() % 2 == 0);
    }

    #[test]
    fn content_names_the_sender_and_fences_the_error() {
        let c = build_content(Some("id#4f2a"), Some("boom at x.rs:1"), true);
        assert!(c.contains("id#4f2a") && c.contains("truncated") && c.contains("boom at x.rs:1"));
        let c2 = build_content(None, None, false);
        assert!(c2.contains("before sign-in") && !c2.contains("```"));
    }

    #[test]
    fn multipart_shape_matches_discord() {
        let files = [
            ("linux-1.0.0-47fedbd-123.log.gz".to_string(), b"\x1f\x8bGZIP".to_vec()),
            ("steam-logs-1.txt.gz".to_string(), b"\x1f\x8bMORE".to_vec()),
        ];
        let body = multipart("BND", b"{\"content\":\"x\"}", &files);
        let s = String::from_utf8_lossy(&body);
        assert!(s.contains("name=\"payload_json\""));
        assert!(s.contains("name=\"files[0]\"; filename=\"linux-1.0.0-47fedbd-123.log.gz\""));
        assert!(s.contains("name=\"files[1]\"; filename=\"steam-logs-1.txt.gz\""));
        assert!(s.contains("application/gzip"));
        assert!(s.trim_end().ends_with("--BND--"));
        assert_eq!(s.matches("--BND").count(), 4);
    }

    #[test]
    fn attachment_name_from_the_build_stamp() {
        let log = "[    0.000] porthole 1.0.0 (47fedbd 1785889264) on linux\nmore\n";
        let n = attachment_name(log.as_bytes());
        assert!(n.starts_with("linux-1.0.0-47fedbd-1785889264-"), "{n}");
        assert!(n.ends_with(".log.gz"), "{n}");
        let win = "[    0.000] porthole 1.0.0 (deadbee 1700000000) on windows\r\n";
        let w = attachment_name(win.as_bytes());
        assert!(w.starts_with("windows-1.0.0-deadbee-1700000000-"), "{w}");
        assert!(w.ends_with(".log.gz"), "{w}");
    }

    #[test]
    fn the_note_ends_up_in_the_log_file() {
        let log = with_note(b"[    0.000] porthole 3.0.1\n".to_vec(), "  cannot join my friend \n");
        let text = String::from_utf8(log).unwrap();
        assert!(text.ends_with("---- user's note ----\ncannot join my friend\n"), "{text}");
        assert_eq!(with_note(b"log\n".to_vec(), "   "), b"log\n", "no note, no section");
    }

    #[test]
    fn attachment_name_falls_back_without_a_stamp() {
        assert!(attachment_name(b"no stamp here\n").starts_with("porthole-"));
        assert!(attachment_name(b"").ends_with(".log.gz"));
    }

    #[test]
    fn civil_utc_known_epoch() {
        assert_eq!(super::civil_utc(1_700_000_000), (2023, 11, 14, 22, 13, 20));
    }

    #[test]
    fn gzip_shrinks_and_has_magic() {
        let log = "porthole 1.0 crash trace line\n".repeat(4000);
        let gz = gzip(log.as_bytes());
        assert_eq!(&gz[..2], &[0x1f, 0x8b]);
        assert!(gz.len() < log.len() / 10);
    }

    #[test]
    fn clamp_keeps_head_and_crash_tail() {
        let mut raw = Vec::new();
        raw.extend_from_slice(b"BUILD porthole 1.0\n");
        raw.extend(std::iter::repeat_n(b'x', CLAMP));
        raw.extend_from_slice(b"\nPANIC: boom at the end\n");
        let (out, truncated) = clamp(raw);
        assert!(truncated);
        let s = String::from_utf8_lossy(&out);
        assert!(s.starts_with("BUILD porthole 1.0\n"));
        assert!(s.contains("earlier log truncated"));
        assert!(s.contains("PANIC: boom at the end"));
    }

    #[test]
    fn read_log_takes_the_head_and_tail_of_a_big_file() {
        let path = std::env::temp_dir().join(format!("porthole-readlog-{}.log", std::process::id()));
        let mut raw = b"porthole 3.1.0 (a 1) on linux\n[ 1.0] steam id id#4f2a\n".to_vec();
        raw.extend(std::iter::repeat_n(b'x', 4 * 1024 * 1024));
        raw.extend_from_slice(b"\nPANIC: boom at the end\n");
        std::fs::write(&path, &raw).unwrap();
        let out = read_log(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert!(out.len() < (HEAD as usize) + CLAMP + 64, "{}", out.len());
        let s = String::from_utf8_lossy(&out);
        assert!(s.starts_with("porthole 3.1.0") && s.contains("id#4f2a") && s.contains("bytes skipped"));
        assert!(s.ends_with("PANIC: boom at the end\n"));
    }

    #[test]
    fn a_log_as_text_stays_under_its_limit_and_survives_bad_bytes() {
        let path = std::env::temp_dir().join(format!("porthole-log-text-{}.log", std::process::id()));
        let mut big = b"START\n".to_vec();
        big.extend(std::iter::repeat_n(b'x', 1 << 20));
        big.extend_from_slice(b"\xff\xfe\nPANIC: at the end\n");
        std::fs::write(&path, &big).unwrap();
        let text = read_log_text(&path, 8 * 1024).unwrap();
        assert!(text.len() < 9 * 1024, "{} bytes", text.len());
        assert!(text.starts_with("START"));
        assert!(text.contains("bytes skipped"));
        assert!(text.ends_with("PANIC: at the end\n"));
        std::fs::write(&path, b"short\xff\nPANIC: here\n").unwrap();
        let text = read_log_text(&path, 8 * 1024).unwrap();
        assert!(text.starts_with("short") && text.contains("PANIC: here") && !text.contains("skipped"));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn budget_caps_sends_per_hour_and_day() {
        let now = 1_000_000;
        assert!(check_budget(&[], now).is_ok());
        assert!(check_budget(&vec![now - 10; PER_HOUR], now).is_err());
        assert!(check_budget(&vec![now - 4000; PER_HOUR], now).is_ok());
        assert!(check_budget(&vec![now - 4000; PER_DAY], now).is_err());
    }

    #[test]
    fn budget_is_kept_on_disk() {
        let dir = std::env::temp_dir().join(format!("porthole-budget-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        super::set_state_dir(&dir);
        for _ in 0..PER_HOUR {
            super::spend_budget().unwrap();
        }
        assert!(super::spend_budget().is_err());
        assert_eq!(std::fs::read_to_string(dir.join("report-sends")).unwrap().lines().count(), PER_HOUR);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn oversized_request_is_refused_before_any_network() {
        let files = [("big.gz".to_string(), vec![0u8; MAX_REQUEST + 1])];
        let err = post_files("http://127.0.0.1:9/", "{}", &files).unwrap_err();
        assert!(err.contains("too large"), "{err}");
    }

    #[test]
    fn a_snapshot_stays_whole_above_a_cut_log() {
        let snapshot = "porthole 3.1.0 (a 1) on linux\nsnapshot 2: an issue report\n[state]\nwindow: idle\n";
        let mut log = b"[ 0.0] porthole 3.1.0 (a 1) on linux\n".to_vec();
        log.extend(std::iter::repeat_n(b'x', CLAMP * 2));
        log.extend_from_slice(b"\n[ 9.9] the end\n");
        let (out, truncated) = clamp(with_snapshot(snapshot, &log));
        let text = String::from_utf8_lossy(&out);
        assert!(truncated);
        assert!(text.starts_with(snapshot.trim_end()), "the snapshot leads");
        assert!(text.contains("\n[log]\n[ 0.0] porthole 3.1.0 (a 1) on linux\n[... earlier log truncated ...]\n"));
        assert!(text.ends_with("[ 9.9] the end\n") && out.len() < CLAMP + 1024);
        assert_eq!(attachment_name(&out).split('-').next(), Some("linux"));
    }

    #[test]
    fn an_issue_file_is_the_snapshot_the_log_and_the_note_in_one() {
        use std::io::Read;
        let dir = std::env::temp_dir().join(format!("porthole-issue-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("porthole.log");
        std::fs::write(&log, "[ 0.0] porthole 3.1.0 (a 1) on linux\n[ 1.0] lobby ready\n").unwrap();
        let (name, gz) = issue_file(&log, Some("porthole 3.1.0 (a 1) on linux\nsnapshot 2: an issue report\n"), "it broke").unwrap();
        let mut text = String::new();
        flate2::read::GzDecoder::new(&gz[..]).read_to_string(&mut text).unwrap();
        assert!(name.starts_with("linux-3.1.0-a-1-") && name.ends_with(".log.gz"), "{name}");
        assert_eq!(
            text,
            "porthole 3.1.0 (a 1) on linux\nsnapshot 2: an issue report\n\n[log]\n\
             [ 0.0] porthole 3.1.0 (a 1) on linux\n[ 1.0] lobby ready\n\n---- user's note ----\nit broke\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_long_snapshot_is_cut_and_a_small_file_is_left_alone() {
        let out = with_snapshot(&"é".repeat(SNAPSHOT_CAP), b"[ 0.0] log\n");
        let text = String::from_utf8_lossy(&out);
        assert!(text.contains("(snapshot cut)\n\n[log]\n[ 0.0] log\n") && out.len() < SNAPSHOT_CAP + 64);
        assert_eq!(log_start(&out).map(|at| &out[at..]), Some(&b"[ 0.0] log\n"[..]));
        let small = with_snapshot("head\n", b"[ 0.0] log\n");
        assert_eq!(clamp(small.clone()), (small, false));
        assert_eq!(log_start(b"[ 0.0] a log that only mentions [log]\n"), None);
    }

    #[test]
    fn a_crashed_runs_snapshot_beside_its_log_goes_on_top_once() {
        let dir = std::env::temp_dir().join(format!("porthole-report-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("porthole.log.crash");
        std::fs::write(&log, "[ 0.0] porthole\n[ 1.0] PANIC: boom\n").unwrap();
        assert_eq!(read_report(&log).unwrap(), b"[ 0.0] porthole\n[ 1.0] PANIC: boom\n");
        std::fs::write(snapshot_beside(&log), "porthole\nsnapshot 2: kept\n").unwrap();
        let joined = read_report(&log).unwrap();
        assert_eq!(joined, b"porthole\nsnapshot 2: kept\n\n[log]\n[ 0.0] porthole\n[ 1.0] PANIC: boom\n");
        std::fs::write(&log, &joined).unwrap();
        assert_eq!(read_report(&log).unwrap(), joined, "a file that already opens with one is left alone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clamp_leaves_small_logs_untouched() {
        let (out, truncated) = clamp(b"tiny log".to_vec());
        assert!(!truncated);
        assert_eq!(out, b"tiny log");
    }
}
