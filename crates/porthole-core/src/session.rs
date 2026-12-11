use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use bytes::Bytes;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::{TcpStream, UdpSocket};
use tokio::sync::{broadcast, mpsc, watch};
use tokio::time::{Instant, timeout};

use crate::events::{StateEvent, Stats};
use crate::protocol::{CloseReason, Message, PortProto};
use crate::transport::{Delivery, PeerId, SendError, TransportSender, send_reliable_on};

pub(crate) const TCP_CHUNK: usize = 16 * 1024;
/// Unacknowledged bytes one tunnelled connection may have in flight toward a side that sends
/// Message::TcpWindow. Without a bound, a far end faster than the local server filled the
/// receiver's buffer until the host dropped the player. 2 MB keeps a 250 ms path at 8 MB/s.
pub(crate) const TCP_WINDOW: u64 = 2 * 1024 * 1024;
const WINDOW_STEP: u64 = TCP_WINDOW / 4;
// Deep enough to absorb a burst; the real send-side backpressure lives in the transport buffer,
// not here.
pub(crate) const SESSION_QUEUE: usize = 64;

pub(crate) fn msg_bytes(msg: &SessionMsg) -> usize {
    match msg {
        // Never nothing: a flood of empty messages has to reach the stall limits too.
        SessionMsg::Data(d) => d.len().max(64),
        SessionMsg::Eof | SessionMsg::Close => 64,
    }
}
const UDP_BUFFER: usize = 65535;
// Cap on tracked client source addresses per UDP port, so a spray of spoofed sources
// (--bind 0.0.0.0) cannot grow the maps or the SessionOpened stream without bound.
const MAX_PEER_UDP_SUBSESSIONS: usize = 256;

#[derive(Debug)]
pub(crate) enum SessionMsg {
    Data(Bytes),
    Eof,
    Close,
}

pub(crate) enum CoreEvent {
    SessionClosed { peer: PeerId, session: u32 },
    TcpAccepted { port: u16, stream: TcpStream },
    BackendUnreachable { peer: PeerId, backend: String },
}

#[derive(Clone)]
pub(crate) struct SessionCtx {
    pub peer: PeerId,
    pub session: u32,
    pub sender: Arc<dyn TransportSender>,
    pub stats: Arc<Stats>,
    pub write_stall: Duration,
    /// The far side's TcpWindow count, when it sends one.
    pub window: Option<watch::Receiver<u64>>,
}

/// A connection's window toward a side with protocol::CAP_FLOW_CONTROL; the sender half takes
/// its TcpWindow updates.
pub(crate) fn flow_window(caps: u32) -> (Option<watch::Sender<u64>>, Option<watch::Receiver<u64>>) {
    if caps & crate::protocol::CAP_FLOW_CONTROL == 0 {
        return (None, None);
    }
    let (tx, rx) = watch::channel(0);
    (Some(tx), Some(rx))
}

pub(crate) fn window_consumed(window: &watch::Sender<u64>, consumed: u64) {
    window.send_if_modified(|seen| {
        let newer = consumed > *seen;
        if newer {
            *seen = consumed;
        }
        newer
    });
}

pub(crate) fn sweep_interval(timeout: Duration) -> Duration {
    (timeout / 2).clamp(Duration::from_millis(50), Duration::from_secs(30))
}

/// Bidirectional TCP with half-close: local EOF sends TcpEof and the other direction keeps
/// flowing; the session ends when both halves finish or on error (TcpClose).
pub(crate) async fn run_tcp_session(
    stream: TcpStream,
    inbound: mpsc::Receiver<SessionMsg>,
    ctx: SessionCtx,
) {
    let _ = stream.set_nodelay(true);
    let (rd, wr) = stream.into_split();
    let report_window = ctx.window.is_some();
    let mut reader = tokio::spawn(tcp_reader(rd, ctx.clone()));
    let mut writer = tokio::spawn(tcp_writer(wr, inbound, ctx.clone(), report_window));
    let mut reader_done = false;
    let mut writer_done = false;

    while !(reader_done && writer_done) {
        tokio::select! {
            r = &mut reader, if !reader_done => {
                reader_done = true;
                match r {
                    Ok(ReaderEnd::Eof) => {
                        send_msg(&ctx, Message::TcpEof { session: ctx.session }).await;
                    }
                    _ => {
                        send_close(&ctx, CloseReason::Error).await;
                        if !writer_done {
                            writer.abort();
                            writer_done = true;
                        }
                    }
                }
            }
            w = &mut writer, if !writer_done => {
                writer_done = true;
                match w {
                    Ok(WriterEnd::EofDone) => {}
                    Ok(WriterEnd::RemoteClosed) => {
                        if !reader_done {
                            reader.abort();
                            reader_done = true;
                        }
                    }
                    Ok(WriterEnd::ChannelClosed) => {
                        send_close(&ctx, CloseReason::Normal).await;
                        if !reader_done {
                            reader.abort();
                            reader_done = true;
                        }
                    }
                    _ => {
                        send_close(&ctx, CloseReason::Error).await;
                        if !reader_done {
                            reader.abort();
                            reader_done = true;
                        }
                    }
                }
            }
        }
    }
}

async fn send_msg(ctx: &SessionCtx, msg: Message) {
    if let Ok(encoded) = msg.encode() {
        let _ = send_reliable_on(ctx.sender.as_ref(), ctx.peer, encoded, ctx.session).await;
    }
}

async fn send_close(ctx: &SessionCtx, reason: CloseReason) {
    send_msg(ctx, Message::TcpClose { session: ctx.session, reason }).await;
}

enum ReaderEnd {
    Eof,
    Error,
}

async fn tcp_reader(mut rd: OwnedReadHalf, mut ctx: SessionCtx) -> ReaderEnd {
    let mut buf = vec![0u8; TCP_CHUNK];
    let mut sent: u64 = 0;
    loop {
        if let Some(window) = ctx.window.as_mut()
            && window.wait_for(|consumed| sent.saturating_sub(*consumed) < TCP_WINDOW).await.is_err()
        {
            return ReaderEnd::Error;
        }
        match rd.read(&mut buf).await {
            Ok(0) => return ReaderEnd::Eof,
            Ok(n) => {
                let msg = Message::TcpData {
                    session: ctx.session,
                    data: Bytes::copy_from_slice(&buf[..n]),
                };
                let Ok(encoded) = msg.encode() else {
                    return ReaderEnd::Error;
                };
                if send_reliable_on(ctx.sender.as_ref(), ctx.peer, encoded, ctx.session).await.is_err() {
                    return ReaderEnd::Error;
                }
                sent += n as u64;
                ctx.stats.bytes_up.fetch_add(n as u64, Ordering::Relaxed);
            }
            Err(_) => return ReaderEnd::Error,
        }
    }
}

enum WriterEnd {
    RemoteClosed,
    EofDone,
    ChannelClosed,
    Error,
}

async fn tcp_writer(
    mut wr: OwnedWriteHalf,
    mut inbound: mpsc::Receiver<SessionMsg>,
    ctx: SessionCtx,
    report_window: bool,
) -> WriterEnd {
    let (mut consumed, mut reported) = (0u64, 0u64);
    while let Some(msg) = inbound.recv().await {
        match msg {
            SessionMsg::Data(data) => {
                match timeout(ctx.write_stall, wr.write_all(&data)).await {
                    Ok(Ok(())) => {
                        ctx.stats.bytes_down.fetch_add(data.len() as u64, Ordering::Relaxed);
                    }
                    _ => return WriterEnd::Error,
                }
                consumed += data.len() as u64;
                // On the control stream: behind this connection's own data in the other
                // direction, the update would wait out a whole window.
                if report_window && consumed - reported >= WINDOW_STEP {
                    reported = consumed;
                    if let Ok(update) = (Message::TcpWindow { session: ctx.session, consumed }).encode() {
                        let _ = send_reliable_on(ctx.sender.as_ref(), ctx.peer, update, 0).await;
                    }
                }
            }
            SessionMsg::Eof => {
                let _ = wr.shutdown().await;
                return WriterEnd::EofDone;
            }
            SessionMsg::Close => return WriterEnd::RemoteClosed,
        }
    }
    WriterEnd::ChannelClosed
}

/// Returns false when the transport is gone (end the session). Backpressure drops the datagram,
/// as UDP would.
fn send_udp(
    sender: &dyn TransportSender,
    peer: PeerId,
    session: u32,
    port: u16,
    payload: &[u8],
    stats: &Stats,
) -> bool {
    let msg = Message::UdpData { session, port, data: Bytes::copy_from_slice(payload) };
    let Ok(encoded) = msg.encode() else { return true };
    match sender.send(peer, encoded, Delivery::Unreliable) {
        Ok(()) => {
            stats.bytes_up.fetch_add(payload.len() as u64, Ordering::Relaxed);
            true
        }
        Err(SendError::Backpressure) => true,
        Err(_) => false,
    }
}

/// After this long with no reply from the primary backend, retry via the fallback (the "LAN IP
/// silently firewalled -> try loopback" recovery). Short so discovery still feels instant.
const UDP_PROBE: Duration = Duration::from_secs(2);

/// How long a dropped player's UDP sockets wait for it on both ends. A game server knows its
/// client by address, so the same socket after a reconnect is the same client to it, and the
/// game's own port never closes under it.
pub const UDP_HOLD: Duration = Duration::from_secs(60);

/// Host: backend sockets of players who dropped, by player and exposed port.
pub(crate) type HeldBackends = Arc<std::sync::Mutex<HashMap<(PeerId, u16), Vec<(Instant, UdpSocket)>>>>;

/// The one socket held for this player's port. Several would be several game clients, and nothing
/// says which was whose, so then each starts fresh.
fn take_held_backend(held: &HeldBackends, peer: PeerId, port: u16) -> Option<UdpSocket> {
    let mut held = held.lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|_, socks| {
        socks.retain(|(at, _)| at.elapsed() < UDP_HOLD);
        !socks.is_empty()
    });
    let mut socks = held.remove(&(peer, port))?;
    let (_, sock) = socks.pop()?;
    socks.is_empty().then_some(sock)
}

/// What queued while nobody listened is old news to the game.
fn discard_queued(sock: &UdpSocket, buf: &mut [u8]) {
    for _ in 0..4096 {
        if sock.try_recv_from(buf).is_err() {
            break;
        }
    }
}

/// Host side of a UDP session: one socket relaying to and from the backend until the inactivity
/// timeout. fallback is a second backend (loopback) tried if the primary stays silent for
/// UDP_PROBE; None disables it. Returns false (unreachable) only after the fallback was actually
/// tried and still heard nothing, so a one-shot discovery probe to an empty port never raises a
/// false alarm.
pub(crate) async fn run_host_udp_session(
    backend: (String, u16),
    fallback: Option<(String, u16)>,
    exposed_port: u16,
    mut inbound: mpsc::Receiver<SessionMsg>,
    ctx: SessionCtx,
    udp_timeout: Duration,
    held: HeldBackends,
) -> bool {
    // send_to/recv_from, not connect(): a connected UDP socket only accepts datagrams from the
    // exact address it sent to, but some servers reply from a different source (Source listen
    // servers route a 127.0.0.1 reply through an in-memory loop buffer; some games reply from a
    // different port).
    let Some(primary) = tokio::net::lookup_host(backend).await.ok().and_then(|mut it| it.next())
    else {
        return true;
    };
    let fallback_addr = match fallback {
        Some(fb) => tokio::net::lookup_host(fb).await.ok().and_then(|mut it| it.next()),
        None => None,
    };
    let mut buf = vec![0u8; UDP_BUFFER];
    let sock = match take_held_backend(&held, ctx.peer, exposed_port) {
        Some(sock) => {
            discard_queued(&sock, &mut buf);
            sock
        }
        None => match UdpSocket::bind(("0.0.0.0", 0)).await {
            Ok(sock) => sock,
            Err(_) => return true,
        },
    };
    // Set when the player's link went, not when the session ended by itself.
    let mut player_gone = false;
    let mut last_activity = Instant::now();
    let mut target = primary;
    let mut got_reply = false;
    let mut sent_to_fallback = false;
    // Armed on first send to primary; on expiry with no reply, switch to the fallback once.
    let mut switch_at: Option<Instant> = None;
    let mut sweep = tokio::time::interval(sweep_interval(udp_timeout).min(UDP_PROBE));
    loop {
        tokio::select! {
            received = sock.recv_from(&mut buf) => {
                let (n, from) = match received {
                    Ok(v) => v,
                    // Per-datagram recv error (e.g. Windows ICMP port-unreachable as
                    // ConnectionReset), not a reason to end the port; yield so a persistently
                    // erroring socket cannot tight-spin a core.
                    Err(_) => {
                        tokio::task::yield_now().await;
                        continue;
                    }
                };
                // Accept a reply from either candidate (any source port), or any loopback source
                // when a candidate is loopback (the Source loop-buffer case).
                let from_ip = from.ip();
                let ok = from_ip == primary.ip()
                    || fallback_addr.is_some_and(|f| from_ip == f.ip())
                    || (from_ip.is_loopback()
                        && (primary.ip().is_loopback()
                            || fallback_addr.is_some_and(|f| f.ip().is_loopback())));
                if !ok {
                    continue;
                }
                got_reply = true;
                if let Some(f) = fallback_addr.filter(|f| from_ip == f.ip()) {
                    target = f;
                } else {
                    target = primary;
                }
                last_activity = Instant::now();
                if !send_udp(
                    ctx.sender.as_ref(),
                    ctx.peer,
                    ctx.session,
                    exposed_port,
                    &buf[..n],
                    &ctx.stats,
                ) {
                    player_gone = true;
                    break;
                }
            }
            msg = inbound.recv() => {
                match msg {
                    Some(SessionMsg::Data(data)) => {
                        last_activity = Instant::now();
                        if switch_at.is_none() && !got_reply && fallback_addr.is_some() {
                            switch_at = Some(Instant::now() + UDP_PROBE);
                        }
                        if sock.send_to(&data, target).await.is_ok() {
                            if fallback_addr.is_some_and(|f| target == f) {
                                sent_to_fallback = true;
                            }
                            ctx.stats.bytes_down.fetch_add(data.len() as u64, Ordering::Relaxed);
                        }
                    }
                    Some(SessionMsg::Eof) => {}
                    Some(SessionMsg::Close) => break,
                    None => {
                        player_gone = true;
                        break;
                    }
                }
            }
            _ = sweep.tick() => {
                if !got_reply
                    && let Some(deadline) = switch_at
                    && Instant::now() >= deadline
                    && let Some(f) = fallback_addr
                {
                    target = f;
                    switch_at = None;
                }
                if last_activity.elapsed() > udp_timeout {
                    break;
                }
            }
        }
    }
    if player_gone && got_reply {
        held.lock().unwrap_or_else(|e| e.into_inner()).entry((ctx.peer, exposed_port)).or_default().push((Instant::now(), sock));
    }
    // Unreachable only if we actually retried the fallback and still heard nothing (not a probe to
    // an intentionally-empty port).
    got_reply || !sent_to_fallback
}

/// Peer side of an exposed UDP port: one shared socket, sub-sessions keyed by client source
/// address so multiple local clients work independently.
pub(crate) struct PeerUdpPort {
    pub sock: Arc<UdpSocket>,
    pub host: PeerId,
    pub port: u16,
    pub sender: Arc<dyn TransportSender>,
    pub sid_alloc: Arc<AtomicU32>,
    pub inbound: mpsc::Receiver<(u32, Bytes)>,
    pub state: broadcast::Sender<StateEvent>,
    pub stats: Arc<Stats>,
    pub udp_timeout: Duration,
}

pub(crate) async fn run_peer_udp_port(mut p: PeerUdpPort) {
    let mut by_addr: HashMap<SocketAddr, u32> = HashMap::new();
    let mut by_sid: HashMap<u32, (SocketAddr, Instant)> = HashMap::new();
    let mut buf = vec![0u8; UDP_BUFFER];
    discard_queued(&p.sock, &mut buf);
    let mut sweep = tokio::time::interval(sweep_interval(p.udp_timeout));
    loop {
        tokio::select! {
            received = p.sock.recv_from(&mut buf) => {
                let (n, from) = match received {
                    Ok(v) => v,
                    // Per-datagram error (e.g. Windows ICMP ConnectionReset); yield so a persistently
                    // erroring socket cannot tight-spin a core rather than ending the port.
                    Err(_) => {
                        tokio::task::yield_now().await;
                        continue;
                    }
                };
                let sid = match by_addr.get(&from) {
                    Some(sid) => {
                        by_sid.entry(*sid).and_modify(|(_, at)| *at = Instant::now());
                        *sid
                    }
                    None => {
                        if by_addr.len() >= MAX_PEER_UDP_SUBSESSIONS {
                            continue;
                        }
                        let sid = p.sid_alloc.fetch_add(1, Ordering::Relaxed);
                        by_addr.insert(from, sid);
                        by_sid.insert(sid, (from, Instant::now()));
                        let _ = p.state.send(StateEvent::SessionOpened {
                            peer: p.host,
                            session: sid,
                            proto: PortProto::Udp,
                            port: p.port,
                        });
                        sid
                    }
                };
                if !send_udp(p.sender.as_ref(), p.host, sid, p.port, &buf[..n], &p.stats) {
                    break;
                }
            }
            msg = p.inbound.recv() => {
                let Some((sid, data)) = msg else { break };
                if let Some((addr, at)) = by_sid.get_mut(&sid) {
                    *at = Instant::now();
                    if p.sock.send_to(&data, *addr).await.is_ok() {
                        p.stats.bytes_down.fetch_add(data.len() as u64, Ordering::Relaxed);
                    }
                }
            }
            _ = sweep.tick() => {
                let now = Instant::now();
                by_sid.retain(|sid, (addr, at)| {
                    if now.duration_since(*at) > p.udp_timeout {
                        by_addr.remove(addr);
                        let _ = p.state.send(StateEvent::SessionClosed {
                            peer: p.host,
                            session: *sid,
                        });
                        false
                    } else {
                        true
                    }
                });
            }
        }
    }
    // On exit, close every still-open sub-session so no SessionOpened is left without a matching
    // SessionClosed.
    for sid in by_sid.into_keys() {
        let _ = p.state.send(StateEvent::SessionClosed { peer: p.host, session: sid });
    }
}
