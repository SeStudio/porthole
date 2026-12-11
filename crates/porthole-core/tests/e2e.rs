use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use porthole_core::protocol::{PortProto, RejectReason};
use porthole_core::transport::memory::{LinkConfig, MemorySender, memory_pair};
use porthole_core::transport::{Delivery, TransportSender};
use porthole_core::{
    Backend, BindError, DeniedReason, HostConfig, HostCore, PeerConfig, PeerCore, StateEvent,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::broadcast;
use tokio::time::timeout;

struct Tunnel {
    host: porthole_core::HostHandle,
    peer: porthole_core::PeerHandle,
    host_events: broadcast::Receiver<StateEvent>,
    peer_events: broadcast::Receiver<StateEvent>,
    host_sender: Arc<MemorySender>,
    peer_sender: Arc<MemorySender>,
}

fn start(host_cfg: HostConfig, peer_cfg: PeerConfig, link: LinkConfig) -> Tunnel {
    // The id the peer's end of the pair knows the host by; the password proof names it.
    let host_cfg = HostConfig { own_id: if host_cfg.own_id == 0 { 1 } else { host_cfg.own_id }, ..host_cfg };
    let (a, b) = memory_pair(link);
    let host_sender = a.sender.clone();
    let peer_sender = b.sender.clone();
    let (host_core, host) = HostCore::new(a.sender, a.events, host_cfg);
    let (peer_core, peer) = PeerCore::new(b.sender, b.events, peer_cfg);
    let host_events = host.subscribe();
    let peer_events = peer.subscribe();
    tokio::spawn(host_core.run());
    tokio::spawn(peer_core.run());
    Tunnel { host, peer, host_events, peer_events, host_sender, peer_sender }
}

async fn wait_for(
    rx: &mut broadcast::Receiver<StateEvent>,
    what: &str,
    pred: impl Fn(&StateEvent) -> bool,
) -> StateEvent {
    timeout(Duration::from_secs(5), async {
        loop {
            let ev = rx.recv().await.expect("event stream ended");
            if pred(&ev) {
                return ev;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
}

async fn wait_port_ready(rx: &mut broadcast::Receiver<StateEvent>) -> SocketAddr {
    match wait_for(rx, "PortReady", |e| matches!(e, StateEvent::PortReady { .. })).await {
        StateEvent::PortReady { local, .. } => local,
        _ => unreachable!(),
    }
}

fn backend(proto: PortProto, port: u16, addr: SocketAddr) -> Backend {
    Backend {
        proto,
        host: addr.ip().to_string(),
        port: addr.port(),
        exposed_port: port,
        label: "test".into(),
    }
}

fn tcp_backend(port: u16, addr: SocketAddr) -> Backend {
    backend(PortProto::Tcp, port, addr)
}

fn udp_backend(port: u16, addr: SocketAddr) -> Backend {
    backend(PortProto::Udp, port, addr)
}

fn peer_cfg_ephemeral(exposed_port: u16) -> PeerConfig {
    PeerConfig {
        auto_approve: true,
        remap: [(exposed_port, 0)].into(),
        ..Default::default()
    }
}

async fn tcp_echo_server() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16384];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => {
                            if stream.write_all(&buf[..n]).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            });
        }
    });
    addr
}

/// A TCP server that answers any request with a single fixed identity byte, so a test can tell
/// which backend a forward currently reaches.
async fn tcp_ident_server(tag: u8) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let mut buf = [0u8; 64];
                loop {
                    match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(_) => {
                            if stream.write_all(&[tag]).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            });
        }
    });
    addr
}

async fn udp_echo_server() -> SocketAddr {
    let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = sock.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 65535];
        loop {
            let Ok((n, from)) = sock.recv_from(&mut buf).await else { return };
            let _ = sock.send_to(&buf[..n], from).await;
        }
    });
    addr
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

#[tokio::test]
async fn tcp_echo_roundtrip() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(40001, backend)],
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(2), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40001), link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let mut client = TcpStream::connect(local).await.unwrap();

    client.write_all(b"hello through the tunnel").await.unwrap();
    let mut reply = [0u8; 24];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"hello through the tunnel");

    drop(client);
    wait_for(&mut t.host_events, "host SessionClosed", |e| {
        matches!(e, StateEvent::SessionClosed { .. })
    })
    .await;
    wait_for(&mut t.peer_events, "peer SessionClosed", |e| {
        matches!(e, StateEvent::SessionClosed { .. })
    })
    .await;
}

#[tokio::test]
async fn repointing_a_backend_keeps_the_peer_approval() {
    // Repointing a forward's backend (e.g. toggling "Broadcast to LAN") must change where NEW
    // sessions go WITHOUT re-offering the port: the peer never sees the backend address, so a
    // withdraw + re-offer would needlessly reset its approval (and, with an ephemeral remap, move
    // the local port). This guards that regression.
    let a = tcp_ident_server(0xAA).await;
    let b = tcp_ident_server(0xBB).await;
    let host_cfg = HostConfig { backends: vec![tcp_backend(40010, a)], ..Default::default() };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40010), link);

    let local = wait_port_ready(&mut t.peer_events).await;
    // Sanity: the forward reaches backend A.
    {
        let mut c = TcpStream::connect(local).await.unwrap();
        c.write_all(b"?").await.unwrap();
        let mut r = [0u8; 1];
        c.read_exact(&mut r).await.unwrap();
        assert_eq!(r[0], 0xAA);
    }

    t.host.repoint_backend(tcp_backend(40010, b)).await;

    // No churn on the peer: repoint sends nothing over the wire, so no withdraw and no fresh
    // approval prompt should arrive.
    let churned = timeout(Duration::from_millis(300), async {
        loop {
            match t.peer_events.recv().await {
                Ok(StateEvent::PortWithdrawn { .. }) | Ok(StateEvent::ApprovalRequired { .. }) => {
                    return true;
                }
                Ok(_) => continue,
                Err(_) => return false,
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(!churned, "repoint must not withdraw or re-prompt the port");

    // The original local port still serves, and now forwards to backend B.
    let mut c = TcpStream::connect(local).await.unwrap();
    c.write_all(b"?").await.unwrap();
    let mut r = [0u8; 1];
    c.read_exact(&mut r).await.unwrap();
    assert_eq!(r[0], 0xBB, "new sessions must reach the repointed backend");
}

#[tokio::test]
async fn tcp_bulk_transfer_survives_tiny_transport_buffer() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(40002, backend)],
        ..Default::default()
    };
    let link = LinkConfig {
        latency: Duration::from_millis(1),
        reliable_capacity: 64 * 1024,
        ..Default::default()
    };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40002), link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let client = TcpStream::connect(local).await.unwrap();
    let (mut rd, mut wr) = client.into_split();

    const TOTAL: usize = 2 * 1024 * 1024;
    let sent = pattern(TOTAL);
    let writer = tokio::spawn(async move {
        wr.write_all(&sent).await.unwrap();
        wr.shutdown().await.unwrap();
    });

    let mut received = Vec::with_capacity(TOTAL);
    let mut buf = vec![0u8; 65536];
    while received.len() < TOTAL {
        let n = timeout(Duration::from_secs(30), rd.read(&mut buf))
            .await
            .expect("bulk transfer stalled")
            .unwrap();
        assert!(n > 0, "connection closed early at {} bytes", received.len());
        received.extend_from_slice(&buf[..n]);
    }
    writer.await.unwrap();
    assert_eq!(received, pattern(TOTAL));

    let host_stats = t.host.stats();
    let peer_stats = t.peer.stats();
    assert!(host_stats.bytes_up.load(std::sync::atomic::Ordering::Relaxed) >= TOTAL as u64);
    assert!(peer_stats.bytes_up.load(std::sync::atomic::Ordering::Relaxed) >= TOTAL as u64);
}

#[tokio::test]
async fn udp_echo_with_packet_loss() {
    let backend = udp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![udp_backend(40003, backend)],
        ..Default::default()
    };
    let link = LinkConfig {
        latency: Duration::from_millis(2),
        jitter: Duration::from_millis(3),
        drop_rate: 0.05,
        seed: 7,
        ..Default::default()
    };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40003), link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    client.connect(local).await.unwrap();

    const COUNT: u32 = 200;
    for i in 0..COUNT {
        client.send(&i.to_be_bytes()).await.unwrap();
    }

    let mut seen = HashSet::new();
    let mut buf = [0u8; 16];
    while let Ok(Ok(n)) = timeout(Duration::from_millis(500), client.recv(&mut buf)).await {
        assert_eq!(n, 4);
        let value = u32::from_be_bytes(buf[..4].try_into().unwrap());
        assert!(value < COUNT, "reply not among sent datagrams");
        seen.insert(value);
    }
    let received = seen.len() as u32;
    assert!(
        (COUNT / 2..COUNT).contains(&received),
        "expected lossy but working delivery, got {received}/{COUNT}"
    );
}

/// A TCP server that pours data at whoever connects, as a download would.
async fn tcp_firehose_server(bytes: usize) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let chunk = pattern(65536);
                let mut left = bytes;
                while left > 0 {
                    let n = left.min(chunk.len());
                    if stream.write_all(&chunk[..n]).await.is_err() {
                        return;
                    }
                    left -= n;
                }
            });
        }
    });
    addr
}

#[tokio::test]
async fn a_local_client_that_stops_reading_does_not_hold_up_datagrams() {
    let firehose = tcp_firehose_server(8 << 20).await;
    let echo = udp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(40020, firehose), udp_backend(40021, echo)],
        ..Default::default()
    };
    let peer_cfg = PeerConfig { auto_approve: true, remap: [(40020, 0), (40021, 0)].into(), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, LinkConfig::default());
    let (mut tcp_local, mut udp_local) = (None, None);
    while tcp_local.is_none() || udp_local.is_none() {
        match wait_for(&mut t.peer_events, "ports", |e| matches!(e, StateEvent::PortReady { .. })).await {
            StateEvent::PortReady { proto: PortProto::Tcp, local, .. } => tcp_local = Some(local),
            StateEvent::PortReady { local, .. } => udp_local = Some(local),
            _ => unreachable!(),
        }
    }

    // The download starts and nobody reads it: the peer's writer for it fills up and stalls.
    let mut download = TcpStream::connect(tcp_local.unwrap()).await.unwrap();
    download.write_all(b"go").await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    // Datagrams for another session keep flowing meanwhile.
    let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    client.connect(udp_local.unwrap()).await.unwrap();
    let mut buf = [0u8; 16];
    for i in 0..10u32 {
        client.send(&i.to_be_bytes()).await.unwrap();
        let n = timeout(Duration::from_secs(2), client.recv(&mut buf)).await.expect("echo held up by the stalled download").unwrap();
        assert_eq!(&buf[..n], &i.to_be_bytes());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // And the stalled data is still all there once the client reads again.
    let mut head = vec![0u8; 65536];
    timeout(Duration::from_secs(5), download.read_exact(&mut head)).await.unwrap().unwrap();
    assert_eq!(head, pattern(65536));
}

#[tokio::test]
async fn a_backend_slower_than_the_player_slows_the_player_instead_of_dropping_it() {
    const TOTAL: usize = 40 << 20;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (got_tx, got_rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(3)).await;
        let mut got = Vec::with_capacity(TOTAL);
        let mut buf = vec![0u8; 65536];
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(n) => got.extend_from_slice(&buf[..n]),
            }
        }
        let _ = got_tx.send(got);
    });
    let host_cfg = HostConfig { backends: vec![tcp_backend(40030, addr)], ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40030), LinkConfig::default());
    let local = wait_port_ready(&mut t.peer_events).await;

    let mut client = TcpStream::connect(local).await.unwrap();
    let sent = pattern(TOTAL);
    timeout(Duration::from_secs(30), client.write_all(&sent)).await.expect("upload stuck").unwrap();
    client.shutdown().await.unwrap();
    let got = timeout(Duration::from_secs(30), got_rx).await.expect("backend never finished").unwrap();
    assert!(got == sent, "backend got {} of {} bytes", got.len(), sent.len());
    while let Ok(ev) = t.host_events.try_recv() {
        assert!(!matches!(ev, StateEvent::PeerDisconnected(..)), "{ev:?}");
    }
}

#[tokio::test]
async fn udp_multiple_clients_are_isolated() {
    let backend = udp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![udp_backend(40004, backend)],
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40004), link);

    let local = wait_port_ready(&mut t.peer_events).await;

    let mut tasks = Vec::new();
    for id in 0u8..3 {
        tasks.push(tokio::spawn(async move {
            let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
            client.connect(local).await.unwrap();
            let payload = [id; 32];
            let mut buf = [0u8; 64];
            let mut got = 0;
            for _ in 0..20 {
                client.send(&payload).await.unwrap();
                if let Ok(Ok(n)) =
                    timeout(Duration::from_millis(200), client.recv(&mut buf)).await
                {
                    assert_eq!(&buf[..n], payload, "client {id} got someone else's data");
                    got += 1;
                }
            }
            assert!(got >= 15, "client {id} received only {got}/20 echoes");
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
}

#[tokio::test]
async fn tcp_backend_down_closes_client_socket() {
    let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = unused.local_addr().unwrap();
    drop(unused);

    let host_cfg = HostConfig {
        backends: vec![tcp_backend(40005, dead_addr)],
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40005), link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let mut client = TcpStream::connect(local).await.unwrap();

    let mut buf = [0u8; 16];
    let n = timeout(Duration::from_secs(5), client.read(&mut buf))
        .await
        .expect("client socket not closed after backend connect failure")
        .unwrap_or(0);
    assert_eq!(n, 0);
    wait_for(&mut t.peer_events, "peer SessionClosed", |e| {
        matches!(e, StateEvent::SessionClosed { .. })
    })
    .await;
}

#[tokio::test]
async fn manual_approval_reject_and_accept() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(40006, backend), tcp_backend(40007, backend)],
        ..Default::default()
    };
    let peer_cfg = PeerConfig { auto_approve: false, ..Default::default() };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    wait_for(&mut t.peer_events, "first ApprovalRequired", |e| {
        matches!(e, StateEvent::ApprovalRequired { port: 40006, .. })
    })
    .await;
    wait_for(&mut t.peer_events, "second ApprovalRequired", |e| {
        matches!(e, StateEvent::ApprovalRequired { port: 40007, .. })
    })
    .await;

    t.peer.reject(PortProto::Tcp, 40006).await;
    let rejected = wait_for(&mut t.host_events, "PortRejected", |e| {
        matches!(e, StateEvent::PortRejected { .. })
    })
    .await;
    match rejected {
        StateEvent::PortRejected { port, reason, .. } => {
            assert_eq!(port, 40006);
            assert_eq!(reason, RejectReason::Declined);
        }
        _ => unreachable!(),
    }

    t.peer.approve(PortProto::Tcp, 40007, Some(0), None).await;
    let local = wait_port_ready(&mut t.peer_events).await;
    wait_for(&mut t.host_events, "PortAccepted", |e| {
        matches!(e, StateEvent::PortAccepted { port: 40007, .. })
    })
    .await;

    let mut client = TcpStream::connect(local).await.unwrap();
    client.write_all(b"ping").await.unwrap();
    let mut reply = [0u8; 4];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"ping");
}

#[tokio::test]
async fn auto_approve_toggle_applies_mid_session() {
    let backend = tcp_echo_server().await;
    let host_cfg =
        HostConfig { backends: vec![tcp_backend(40008, backend)], ..Default::default() };
    // Start with auto-approve OFF, so the offer lands awaiting approval.
    let peer_cfg = PeerConfig { auto_approve: false, ..Default::default() };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    wait_for(&mut t.peer_events, "ApprovalRequired", |e| {
        matches!(e, StateEvent::ApprovalRequired { port: 40008, .. })
    })
    .await;

    // Flipping auto-approve on mid-session must accept the already-pending offer, not
    // just future ones - the "auto-approve does nothing" complaint.
    t.peer.set_auto_approve(true, std::collections::HashSet::new()).await;
    let local = wait_port_ready(&mut t.peer_events).await;
    wait_for(&mut t.host_events, "PortAccepted", |e| {
        matches!(e, StateEvent::PortAccepted { port: 40008, .. })
    })
    .await;

    let mut client = TcpStream::connect(local).await.unwrap();
    client.write_all(b"ping").await.unwrap();
    let mut reply = [0u8; 4];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"ping");
}

#[tokio::test]
async fn udp_sessions_expire_after_timeout() {
    let backend = udp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![udp_backend(40008, backend)],
        udp_timeout: Duration::from_millis(200),
        ..Default::default()
    };
    let peer_cfg = PeerConfig {
        udp_timeout: Duration::from_millis(200),
        ..peer_cfg_ephemeral(40008)
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    client.connect(local).await.unwrap();
    client.send(b"knock").await.unwrap();
    let mut buf = [0u8; 16];
    let n = timeout(Duration::from_secs(2), client.recv(&mut buf)).await.unwrap().unwrap();
    assert_eq!(&buf[..n], b"knock");

    wait_for(&mut t.host_events, "host udp SessionClosed", |e| {
        matches!(e, StateEvent::SessionClosed { .. })
    })
    .await;
    wait_for(&mut t.peer_events, "peer udp SessionClosed", |e| {
        matches!(e, StateEvent::SessionClosed { .. })
    })
    .await;
}

#[tokio::test]
async fn transport_disconnect_cleans_up_sessions() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(40009, backend)],
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40009), link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let mut client = TcpStream::connect(local).await.unwrap();
    client.write_all(b"ping").await.unwrap();
    let mut reply = [0u8; 4];
    client.read_exact(&mut reply).await.unwrap();

    t.peer_sender.close();
    wait_for(&mut t.host_events, "host PeerDisconnected", |e| {
        matches!(e, StateEvent::PeerDisconnected(..))
    })
    .await;
    wait_for(&mut t.peer_events, "peer PeerDisconnected", |e| {
        matches!(e, StateEvent::PeerDisconnected(..))
    })
    .await;

    let n = timeout(Duration::from_secs(5), client.read(&mut reply))
        .await
        .expect("client socket left open after disconnect")
        .unwrap_or(0);
    assert_eq!(n, 0);
}

#[tokio::test]
async fn garbage_from_peer_gets_it_kicked() {
    let host_cfg = HostConfig::default();
    let link = LinkConfig::default();
    let mut t = start(host_cfg, PeerConfig::default(), link);

    wait_for(&mut t.host_events, "host PeerConnected", |e| {
        matches!(e, StateEvent::PeerConnected(_))
    })
    .await;

    t.peer_sender
        .send(1, Bytes::from_static(b"definitely not a protocol message"), Delivery::Reliable)
        .unwrap();

    wait_for(&mut t.host_events, "ProtocolViolation", |e| {
        matches!(e, StateEvent::ProtocolViolation { .. })
    })
    .await;
    wait_for(&mut t.peer_events, "peer PeerDisconnected", |e| {
        matches!(e, StateEvent::PeerDisconnected(..))
    })
    .await;
    let _ = &t.host_sender;
}

#[tokio::test]
async fn http_get_returns_full_response() {
    // real HTTP/1.0 backend: read request, write response, close (half-close path)
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let backend = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else { return };
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let body = "hello world";
                let resp = format!(
                    "HTTP/1.0 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = s.write_all(resp.as_bytes()).await;
                // HTTP/1.0: close after response
                let _ = s.shutdown().await;
            });
        }
    });

    let host_cfg = HostConfig {
        backends: vec![tcp_backend(48080, backend)],
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(48080), link);
    let local = wait_port_ready(&mut t.peer_events).await;

    for _ in 0..5 {
        let mut client = TcpStream::connect(local).await.unwrap();
        client.write_all(b"GET / HTTP/1.0\r\n\r\n").await.unwrap();
        let mut response = Vec::new();
        let n = timeout(Duration::from_secs(5), client.read_to_end(&mut response))
            .await
            .expect("response never completed")
            .unwrap();
        let text = String::from_utf8_lossy(&response[..n]);
        assert!(text.contains("200 OK"), "no status line, got {n} bytes: {text:?}");
        assert!(text.ends_with("hello world"), "truncated body: {text:?}");
    }
}

#[tokio::test]
async fn backend_unreachable_is_reported() {
    let unused = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead = unused.local_addr().unwrap();
    drop(unused);

    let host_cfg = HostConfig {
        backends: vec![tcp_backend(48090, dead)],
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(48090), link);
    let local = wait_port_ready(&mut t.peer_events).await;

    let _client = TcpStream::connect(local).await.unwrap();
    let ev = wait_for(&mut t.host_events, "BackendUnreachable", |e| {
        matches!(e, StateEvent::BackendUnreachable { .. })
    })
    .await;
    match ev {
        StateEvent::BackendUnreachable { backend, .. } => {
            assert_eq!(backend, format!("{}:{}", dead.ip(), dead.port()));
        }
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn many_concurrent_streams_do_not_stall() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(48100, backend)],
        ..Default::default()
    };
    // realistic-ish: small latency, 2MB reliable buffer like the steam config
    let link = LinkConfig {
        latency: Duration::from_millis(5),
        reliable_capacity: 2 * 1024 * 1024,
        ..Default::default()
    };
    let mut t = start(host_cfg, peer_cfg_ephemeral(48100), link);
    let local = wait_port_ready(&mut t.peer_events).await;

    const CONNS: usize = 32;
    const REQS: usize = 20;
    const SIZE: usize = 65536;

    let mut tasks = Vec::new();
    for _ in 0..CONNS {
        tasks.push(tokio::spawn(async move {
            let mut c = TcpStream::connect(local).await.unwrap();
            let payload = vec![7u8; SIZE];
            let mut buf = vec![0u8; SIZE];
            for _ in 0..REQS {
                c.write_all(&payload).await.unwrap();
                c.read_exact(&mut buf).await.unwrap();
            }
        }));
    }

    let start_t = std::time::Instant::now();
    let done = timeout(Duration::from_secs(30), async {
        for task in tasks {
            task.await.unwrap();
        }
    })
    .await;
    let elapsed = start_t.elapsed();
    assert!(done.is_ok(), "STALLED: did not finish {CONNS} streams in 30s");
    let mb = (CONNS * REQS * SIZE * 2) as f64 / 1e6;
    println!("32 streams x 20 reqs x 64KB in {:.2}s = {:.1} MB/s", elapsed.as_secs_f64(), mb / elapsed.as_secs_f64());
}

#[tokio::test]
async fn wrong_password_prompts_for_password() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(48200, backend)],
        password: "secret".into(),
        ..Default::default()
    };
    let peer_cfg = PeerConfig {
        auto_approve: true,
        remap: [(48200u16, 0u16)].into(),
        password: "wrong".into(),
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    let ev = wait_for(&mut t.peer_events, "PasswordRequired", |e| {
        matches!(e, StateEvent::PasswordRequired { .. })
    })
    .await;
    // the peer did send a password, so this counts as a wrong-password retry
    assert!(matches!(ev, StateEvent::PasswordRequired { retry: true }));
}

#[tokio::test]
async fn correct_password_connects() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(48201, backend)],
        password: "secret".into(),
        ..Default::default()
    };
    let peer_cfg = PeerConfig {
        auto_approve: true,
        remap: [(48201u16, 0u16)].into(),
        password: "secret".into(),
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let mut client = TcpStream::connect(local).await.unwrap();
    client.write_all(b"hi").await.unwrap();
    let mut reply = [0u8; 2];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"hi");
}

// A "temporary share code" carries an access token, NOT the real password. A peer presenting the
// token (as its password) must connect, while the real password still stays secret and also works.
#[tokio::test]
async fn access_token_connects_without_the_password() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(48210, backend)],
        password: "the-real-password".into(),
        access_token: "TMP7TOKEN".into(),
        ..Default::default()
    };
    let peer_cfg = PeerConfig {
        auto_approve: true,
        remap: [(48210u16, 0u16)].into(),
        // The peer knows only the token (extracted from a temporary share code), never the password.
        password: "TMP7TOKEN".into(),
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let mut client = TcpStream::connect(local).await.unwrap();
    client.write_all(b"hi").await.unwrap();
    let mut reply = [0u8; 2];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"hi");
}

// A wrong token (neither the password nor the current access token) is still rejected.
#[tokio::test]
async fn wrong_token_is_rejected() {
    let backend = tcp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(48211, backend)],
        password: "the-real-password".into(),
        access_token: "GOODTOKEN".into(),
        ..Default::default()
    };
    let peer_cfg = PeerConfig {
        auto_approve: true,
        remap: [(48211u16, 0u16)].into(),
        password: "BADTOKEN".into(),
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    let ev = wait_for(&mut t.peer_events, "PasswordRequired", |e| {
        matches!(e, StateEvent::PasswordRequired { .. })
    })
    .await;
    assert!(matches!(ev, StateEvent::PasswordRequired { retry: true }));
}

#[tokio::test]
async fn kicked_peer_is_denied() {
    let backend = tcp_echo_server().await;
    let host_cfg =
        HostConfig { backends: vec![tcp_backend(48202, backend)], ..Default::default() };
    let peer_cfg = PeerConfig {
        auto_approve: true,
        remap: [(48202u16, 0u16)].into(),
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    let ready = wait_for(&mut t.host_events, "Ready", |e| matches!(e, StateEvent::Ready(_))).await;
    let peer = match ready {
        StateEvent::Ready(peer) => peer,
        _ => unreachable!(),
    };

    t.host.kick(peer).await;

    let ev = wait_for(&mut t.peer_events, "Denied", |e| matches!(e, StateEvent::Denied { .. })).await;
    match ev {
        StateEvent::Denied { reason } => assert_eq!(reason, DeniedReason::Kicked),
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn port_bind_failure_can_be_retried() {
    // hold a local port so the peer's first bind onto it fails
    let blocker = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let taken = blocker.local_addr().unwrap().port();

    let backend = tcp_echo_server().await;
    let host_cfg =
        HostConfig { backends: vec![tcp_backend(48203, backend)], ..Default::default() };
    let peer_cfg = PeerConfig { auto_approve: false, ..Default::default() };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    wait_for(&mut t.peer_events, "ApprovalRequired", |e| {
        matches!(e, StateEvent::ApprovalRequired { .. })
    })
    .await;

    // approving onto the taken port fails, but the offer stays open
    t.peer.approve(PortProto::Tcp, 48203, Some(taken), None).await;
    let ev = wait_for(&mut t.peer_events, "PortBindFailed", |e| {
        matches!(e, StateEvent::PortBindFailed { .. })
    })
    .await;
    match ev {
        StateEvent::PortBindFailed { reason, .. } => assert_eq!(reason, BindError::PortInUse),
        _ => unreachable!(),
    }

    // retrying on a free port succeeds and forwards traffic
    t.peer.approve(PortProto::Tcp, 48203, Some(0), None).await;
    let local = wait_port_ready(&mut t.peer_events).await;
    let mut client = TcpStream::connect(local).await.unwrap();
    client.write_all(b"yo").await.unwrap();
    let mut reply = [0u8; 2];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"yo");
}

#[tokio::test]
async fn duplicate_backends_do_not_kick_peer() {
    let backend = tcp_echo_server().await;
    // two identical backends must not produce two offers (which the peer would
    // reject as a protocol violation and disconnect)
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(48204, backend), tcp_backend(48204, backend)],
        ..Default::default()
    };
    let peer_cfg = PeerConfig {
        auto_approve: true,
        remap: [(48204u16, 0u16)].into(),
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    let local = wait_port_ready(&mut t.peer_events).await;
    let mut client = TcpStream::connect(local).await.unwrap();
    client.write_all(b"ok").await.unwrap();
    let mut reply = [0u8; 2];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"ok");
}

#[tokio::test]
async fn ready_port_can_be_remapped_at_will() {
    let backend = tcp_echo_server().await;
    let host_cfg =
        HostConfig { backends: vec![tcp_backend(48205, backend)], ..Default::default() };
    let peer_cfg = PeerConfig {
        auto_approve: true,
        remap: [(48205u16, 0u16)].into(),
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(1), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg, link);

    let first = wait_port_ready(&mut t.peer_events).await;
    let mut client = TcpStream::connect(first).await.unwrap();
    client.write_all(b"one").await.unwrap();
    let mut reply = [0u8; 3];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"one");

    // pick a free port and remap the already-ready port onto it
    let free = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let p = l.local_addr().unwrap().port();
        drop(l);
        p
    };
    t.peer.approve(PortProto::Tcp, 48205, Some(free), None).await;
    let second = wait_port_ready(&mut t.peer_events).await;
    assert_eq!(second.port(), free);
    assert_ne!(second.port(), first.port());

    let mut client = TcpStream::connect(second).await.unwrap();
    client.write_all(b"two").await.unwrap();
    let mut reply = [0u8; 3];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"two");
}

#[tokio::test]
async fn same_number_on_tcp_and_udp_do_not_conflict() {
    // Regression: a host exposing the same number on TCP and UDP (common for
    // games) must not make the peer treat the second offer as a duplicate. The
    // peer used to key its offer guard on the port alone, so the udp offer tripped
    // a "duplicate port offer" violation that dropped the host and kicked the
    // client. Both protocols must offer, bind, and carry traffic independently.
    let tcp = tcp_echo_server().await;
    let udp = udp_echo_server().await;
    let host_cfg = HostConfig {
        backends: vec![tcp_backend(40077, tcp), udp_backend(40077, udp)],
        ..Default::default()
    };
    let link = LinkConfig { latency: Duration::from_millis(2), ..Default::default() };
    let mut t = start(host_cfg, peer_cfg_ephemeral(40077), link);

    // Both protocols must reach PortReady on the same exposed number; a Denied or
    // ProtocolViolation here is the regression.
    let mut locals: std::collections::HashMap<PortProto, SocketAddr> = Default::default();
    while locals.len() < 2 {
        let ev = wait_for(&mut t.peer_events, "PortReady on both protos", |e| {
            matches!(
                e,
                StateEvent::PortReady { .. }
                    | StateEvent::Denied { .. }
                    | StateEvent::ProtocolViolation { .. }
            )
        })
        .await;
        match ev {
            StateEvent::PortReady { proto, port, local } => {
                assert_eq!(port, 40077);
                locals.insert(proto, local);
            }
            other => panic!("peer rejected the second same-number offer: {other:?}"),
        }
    }

    // Each tunnel carries traffic on its own protocol, on the shared number.
    let mut c = TcpStream::connect(locals[&PortProto::Tcp]).await.unwrap();
    c.write_all(b"tcp same-port").await.unwrap();
    let mut tbuf = [0u8; 13];
    c.read_exact(&mut tbuf).await.unwrap();
    assert_eq!(&tbuf, b"tcp same-port");

    let u = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    u.send_to(b"udp same-port", locals[&PortProto::Udp]).await.unwrap();
    let mut ubuf = [0u8; 13];
    let (n, _) = timeout(Duration::from_secs(5), u.recv_from(&mut ubuf))
        .await
        .expect("udp reply timed out")
        .unwrap();
    assert_eq!(&ubuf[..n], b"udp same-port");
}

// The memory transport tags the peer as id 2 from the host's side and the host as id 1 from the
// peer's side; the tunnel-lobby tests below rely on those fixed ids.

#[tokio::test]
async fn chat_relays_over_the_tunnel() {
    let host_cfg =
        HostConfig { own_id: 999, own_name: "HostName".into(), ..HostConfig::default() };
    let peer_cfg = PeerConfig { own_name: "PeerName".into(), ..PeerConfig::default() };
    let mut t = start(host_cfg, peer_cfg, LinkConfig::default());
    wait_for(&mut t.peer_events, "peer Ready", |e| matches!(e, StateEvent::Ready(_))).await;

    // Peer -> host: the host stamps the real sender (the peer is id 2) and relays it back to
    // everyone, so the host's UI and the peer both see the same line.
    t.peer.send_chat("hello".into()).await;
    let ev = wait_for(&mut t.host_events, "host sees chat", |e| matches!(e, StateEvent::Chat { .. })).await;
    assert!(matches!(ev, StateEvent::Chat { from: 2, text } if text == "hello"));
    let ev = wait_for(&mut t.peer_events, "peer echo", |e| matches!(e, StateEvent::Chat { .. })).await;
    assert!(matches!(ev, StateEvent::Chat { from: 2, text } if text == "hello"));

    // Host -> peers: carries the host's own id.
    t.host.send_chat("hi".into()).await;
    let ev =
        wait_for(&mut t.peer_events, "peer sees host chat", |e| matches!(e, StateEvent::Chat { from: 999, .. })).await;
    assert!(matches!(ev, StateEvent::Chat { from: 999, text } if text == "hi"));
}

/// Three nodes, two links: host <-> A and A <-> B. B has no link to the host and joins through
/// A; the host sees B as a member of its own, sessions work through the relay, and losing A
/// takes B with it.
struct RelayTrio {
    h_id: u64,
    a_id: u64,
    b_id: u64,
    host: porthole_core::HostHandle,
    _a: porthole_core::PeerHandle,
    b: porthole_core::PeerHandle,
    host_events: tokio::sync::broadcast::Receiver<StateEvent>,
    a_events: tokio::sync::broadcast::Receiver<StateEvent>,
    b_events: tokio::sync::broadcast::Receiver<StateEvent>,
    mesh_h: Arc<porthole_core::transport::mesh::Mesh>,
    mesh_b: Arc<porthole_core::transport::mesh::Mesh>,
    b_ticket_tx: tokio::sync::mpsc::Sender<porthole_core::transport::TransportEvent>,
    h_sender: Arc<MemorySender>,
}

/// Host H with password "pw", member A joined directly, and B routing through A with `b_password`.
/// The host's gate (Steam's verdict on the proof, the ban list, the lobby rules) lets B in only when
/// `b_admitted`. B proves itself once the test hands it its ticket.
fn relay_trio(b_password: &str, b_admitted: bool) -> RelayTrio {
    use porthole_core::transport::memory::memory_pair_ids;
    use porthole_core::transport::mesh::Mesh;
    use porthole_core::transport::TransportEvent;
    use tokio::sync::mpsc;

    fn pump(
        mut raw: mpsc::Receiver<TransportEvent>,
        mesh: Arc<Mesh>,
        link: Arc<dyn TransportSender>,
        core: mpsc::Sender<TransportEvent>,
    ) {
        tokio::spawn(async move {
            while let Some(ev) = raw.recv().await {
                for out in mesh.filter(ev, &link) {
                    if core.send(out).await.is_err() {
                        return;
                    }
                }
            }
        });
    }

    let (h_id, a_id, b_id) = (999u64, 200u64, 300u64);
    let (h_to_a, a_to_h) = memory_pair_ids(LinkConfig::default(), h_id, a_id);
    let (a_to_b, b_to_a) = memory_pair_ids(LinkConfig::default(), a_id, b_id);

    let mesh_h = Mesh::for_host(h_id);
    let mesh_a = Mesh::new(a_id, Some(h_id));
    let mesh_b = Mesh::new(b_id, Some(h_id));
    // The lobby has a password, so everything B and the host say through A is sealed from A.
    mesh_h.set_password("pw");
    mesh_b.set_password("pw");
    // B decides to reach the host through A before A's link is even up, and will prove who it is.
    mesh_b.expect_ticket();
    assert!(mesh_b.set_route(h_id, a_id).is_empty());

    let (h_tx, h_rx) = mpsc::channel(1024);
    // The host checks proofs "with Steam": a stand-in task answers after a moment, the way the
    // real verdict arrives from a callback, and its answer reaches the core like any event.
    let (verdict_tx, mut verdict_rx) = mpsc::unbounded_channel::<(u64, bool)>();
    mesh_h.set_admission(Arc::new(move |member, _via, ticket: &[u8]| {
        let _ = verdict_tx.send((member, ticket == b"ticket-B" && (member != 300 || b_admitted)));
        porthole_core::transport::mesh::Verdict::Pending
    }));
    {
        let mesh_h = mesh_h.clone();
        let h_tx = h_tx.clone();
        tokio::spawn(async move {
            while let Some((member, ok)) = verdict_rx.recv().await {
                tokio::time::sleep(Duration::from_millis(20)).await;
                // An admitted member gets the host's own proof first, as Steam would hand one out.
                if ok {
                    mesh_h.introduce_to(member, Bytes::from_static(b"ticket-H"));
                }
                for ev in mesh_h.admit(member, ok) {
                    let _ = h_tx.send(ev).await;
                }
            }
        });
    }
    // B checks the host's proof the same way, with its own stand-in for Steam.
    let (host_verdict_tx, mut host_verdict_rx) = mpsc::unbounded_channel::<bool>();
    mesh_b.set_verify(Arc::new(move |host, _via, ticket: &[u8]| {
        let _ = host_verdict_tx.send(host == h_id && ticket == b"ticket-H");
        porthole_core::transport::mesh::Verdict::Pending
    }));
    let (a_tx, a_rx) = mpsc::channel(1024);
    let (b_tx, b_rx) = mpsc::channel(1024);
    let b_tx_for_ticket = b_tx.clone();
    {
        let mesh_b = mesh_b.clone();
        let b_tx = b_tx.clone();
        tokio::spawn(async move {
            while let Some(ok) = host_verdict_rx.recv().await {
                tokio::time::sleep(Duration::from_millis(20)).await;
                for ev in mesh_b.admit_host(ok) {
                    let _ = b_tx.send(ev).await;
                }
            }
        });
    }
    let h_sender = h_to_a.sender.clone();
    pump(h_to_a.events, mesh_h.clone(), h_to_a.sender.clone(), h_tx);
    pump(a_to_h.events, mesh_a.clone(), a_to_h.sender.clone(), a_tx.clone());
    pump(a_to_b.events, mesh_a.clone(), a_to_b.sender.clone(), a_tx);
    pump(b_to_a.events, mesh_b.clone(), b_to_a.sender.clone(), b_tx);

    let host_cfg = HostConfig { own_id: h_id, own_name: "Host".into(), password: "pw".into(), ..HostConfig::default() };
    let (host_core, host) = HostCore::new(mesh_h.clone(), h_rx, host_cfg);
    let (a_core, a) = PeerCore::new(mesh_a.clone(), a_rx, PeerConfig { own_name: "A".into(), password: "pw".into(), ..PeerConfig::default() });
    let (b_core, b) = PeerCore::new(mesh_b.clone(), b_rx, PeerConfig { own_name: "B".into(), password: b_password.into(), ..peer_cfg_ephemeral(7000) });
    let host_events = host.subscribe();
    let a_events = a.subscribe();
    let b_events = b.subscribe();
    tokio::spawn(host_core.run());
    tokio::spawn(a_core.run());
    tokio::spawn(b_core.run());

    RelayTrio {
        h_id,
        a_id,
        b_id,
        host,
        _a: a,
        b,
        host_events,
        a_events,
        b_events,
        mesh_h,
        mesh_b,
        b_ticket_tx: b_tx_for_ticket,
        h_sender,
    }
}

#[tokio::test]
async fn a_member_joins_and_talks_through_another_member() {
    let RelayTrio { h_id, a_id, b_id, host, _a, b, mut host_events, mut a_events, mut b_events, mesh_h, mesh_b, b_ticket_tx: b_tx_for_ticket, h_sender } =
        relay_trio("pw", true);
    wait_for(&mut a_events, "A Ready", |e| matches!(e, StateEvent::Ready(_))).await;
    // Nothing happens for B until its proof arrives; then it is introduced and admitted.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(mesh_h.relay_of(b_id), None);
    for ev in mesh_b.set_ticket(Bytes::from_static(b"ticket-B")) {
        b_tx_for_ticket.send(ev).await.unwrap();
    }
    wait_for(&mut b_events, "B Ready through A", |e| matches!(e, StateEvent::Ready(_))).await;
    assert_eq!(mesh_h.relay_of(b_id), Some(a_id));
    assert_eq!(mesh_h.relay_of(a_id), None);
    wait_for(&mut host_events, "roster with both", |e| {
        matches!(e, StateEvent::Roster { members } if members.iter().any(|m| m.0 == a_id) && members.iter().any(|m| m.0 == b_id))
    })
    .await;

    // Chat from B arrives stamped with B's id, so the relay never becomes the speaker.
    b.send_chat("via a".into()).await;
    let ev = wait_for(&mut host_events, "chat from B", |e| matches!(e, StateEvent::Chat { .. })).await;
    assert!(matches!(ev, StateEvent::Chat { from, text } if from == b_id && text == "via a"));
    let ev = wait_for(&mut a_events, "A sees B's chat", |e| matches!(e, StateEvent::Chat { .. })).await;
    assert!(matches!(ev, StateEvent::Chat { from, .. } if from == b_id));

    // A TCP session from B to a backend on the host, every byte of it through A.
    let echo = tcp_echo_server().await;
    host.add_backend(tcp_backend(7000, echo)).await;
    let local = wait_port_ready(&mut b_events).await;
    let mut client = TcpStream::connect(local).await.unwrap();
    let payload = pattern(200_000);
    client.write_all(&payload).await.unwrap();
    let mut back = vec![0u8; payload.len()];
    timeout(Duration::from_secs(10), client.read_exact(&mut back)).await.unwrap().unwrap();
    assert_eq!(back, payload);

    // Losing the host's link to A takes B down with it, on both sides.
    h_sender.close();
    wait_for(&mut host_events, "A gone", |e| matches!(e, StateEvent::PeerDisconnected(id, _) if *id == a_id)).await;
    wait_for(&mut host_events, "B gone with A", |e| matches!(e, StateEvent::PeerDisconnected(id, _) if *id == b_id)).await;
    wait_for(&mut b_events, "B lost the host", |e| matches!(e, StateEvent::PeerDisconnected(id, _) if *id == h_id)).await;
}

#[tokio::test]
async fn a_wrong_password_through_a_member_is_asked_again() {
    let mut t = relay_trio("wrong", true);
    wait_for(&mut t.a_events, "A Ready", |e| matches!(e, StateEvent::Ready(_))).await;
    for ev in t.mesh_b.set_ticket(Bytes::from_static(b"ticket-B")) {
        t.b_ticket_tx.send(ev).await.unwrap();
    }
    let ev = wait_for(&mut t.b_events, "B told the password is wrong", |e| matches!(e, StateEvent::PasswordRequired { .. } | StateEvent::Ready(_))).await;
    assert!(matches!(ev, StateEvent::PasswordRequired { retry: true }), "{ev:?}");
    let b_id = t.b_id;
    let rostered = timeout(Duration::from_millis(500), wait_for(&mut t.host_events, "B rostered", |e| {
        matches!(e, StateEvent::Roster { members } if members.iter().any(|m| m.0 == b_id))
    }))
    .await;
    assert!(rostered.is_err(), "a player with the wrong password is never rostered");
}

#[tokio::test]
async fn a_player_the_host_refuses_cannot_get_in_through_a_member() {
    let mut t = relay_trio("pw", false);
    wait_for(&mut t.a_events, "A Ready", |e| matches!(e, StateEvent::Ready(_))).await;
    for ev in t.mesh_b.set_ticket(Bytes::from_static(b"ticket-B")) {
        t.b_ticket_tx.send(ev).await.unwrap();
    }
    let ready = timeout(Duration::from_millis(800), wait_for(&mut t.b_events, "B Ready", |e| matches!(e, StateEvent::Ready(_)))).await;
    assert!(ready.is_err(), "a refused player never gets through");
    assert_eq!(t.mesh_h.relay_of(t.b_id), None, "nor is it carried");
    let _ = (t.h_id, &t.host, &t.b, &t.h_sender);
}

#[tokio::test]
async fn an_addon_message_sent_while_joining_still_arrives() {
    use bytes::Bytes;

    let host_cfg = HostConfig { own_id: 999, own_name: "HostName".into(), ..HostConfig::default() };
    let peer_cfg = PeerConfig { own_name: "PeerName".into(), ..PeerConfig::default() };
    let mut t = start(host_cfg, peer_cfg, LinkConfig::default());
    // Sent before the hello is through.
    t.peer.send_addon_msg("lan".into(), 0, Bytes::from_static(b"hi")).await;
    let ev = wait_for(&mut t.host_events, "early addon msg", |e| matches!(e, StateEvent::AddonMsg { .. })).await;
    assert!(matches!(ev, StateEvent::AddonMsg { addon, data, .. } if addon == "lan" && &data[..] == b"hi"));
}

#[tokio::test]
async fn addon_messages_route_through_the_host() {
    use bytes::Bytes;
    use porthole_core::protocol::MAX_ADDON_MSG;

    let host_cfg = HostConfig { own_id: 999, own_name: "HostName".into(), ..HostConfig::default() };
    let peer_cfg = PeerConfig { own_name: "PeerName".into(), ..PeerConfig::default() };
    let mut t = start(host_cfg, peer_cfg, LinkConfig::default());
    wait_for(&mut t.peer_events, "peer Ready", |e| matches!(e, StateEvent::Ready(_))).await;

    // Peer -> everyone: the host stamps the sender (the peer is id 2) and, with no other peer, only
    // the host's own addon receives it. The sender never gets its own message back.
    t.peer.send_addon_msg("lan".into(), 0, Bytes::from_static(b"\x01hello")).await;
    let ev = wait_for(&mut t.host_events, "host addon msg", |e| matches!(e, StateEvent::AddonMsg { .. })).await;
    assert!(matches!(ev, StateEvent::AddonMsg { addon, from: 2, data } if addon == "lan" && &data[..] == b"\x01hello"));

    // Host -> one member, then host -> everyone: both reach the peer with the host's id.
    t.host.send_addon_msg("lan".into(), 2, Bytes::from_static(b"one")).await;
    let ev = wait_for(&mut t.peer_events, "peer direct msg", |e| matches!(e, StateEvent::AddonMsg { .. })).await;
    assert!(matches!(ev, StateEvent::AddonMsg { from: 999, data, .. } if &data[..] == b"one"));
    t.host.send_addon_msg("lan".into(), 0, Bytes::from(vec![7u8; MAX_ADDON_MSG])).await;
    let ev = wait_for(&mut t.peer_events, "peer broadcast msg", |e| matches!(e, StateEvent::AddonMsg { .. })).await;
    assert!(matches!(ev, StateEvent::AddonMsg { from: 999, data, .. } if data.len() == MAX_ADDON_MSG));

    // Datagrams take their own stream with the same addressing: a full frame from the peer
    // reaches the host's addon, one from the host reaches the peer.
    let mut host_dgrams = t.host.subscribe_dgrams();
    let mut peer_dgrams = t.peer.subscribe_dgrams();
    let frame = Bytes::from(vec![0xEE; porthole_core::protocol::MAX_ADDON_DGRAM]);
    t.peer.send_addon_dgram("lan".into(), 0, frame.clone());
    let d = timeout(Duration::from_secs(5), host_dgrams.recv()).await.unwrap().unwrap();
    assert_eq!((d.addon.as_str(), d.from, d.data), ("lan", 2, frame));
    t.host.send_addon_dgram("lan".into(), 2, Bytes::from_static(b"down"));
    let d = timeout(Duration::from_secs(5), peer_dgrams.recv()).await.unwrap().unwrap();
    assert_eq!((d.from, &d.data[..]), (999, &b"down"[..]));

    // A flooding peer is capped at 30 per second, counted before the id check so junk counts too:
    // in a fresh window, one bad id plus 31 sends followed by a chat line show exactly 29 addon
    // messages before the chat arrives.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    t.peer.send_addon_msg("../evil".into(), 0, Bytes::from_static(b"x")).await;
    for _ in 0..31 {
        t.peer.send_addon_msg("lan".into(), 0, Bytes::from_static(b"flood")).await;
    }
    t.peer.send_chat("done".into()).await;
    let mut seen = 0;
    loop {
        match t.host_events.recv().await.expect("events") {
            StateEvent::AddonMsg { data, .. } => {
                assert_eq!(&data[..], b"flood");
                seen += 1;
            }
            StateEvent::Chat { .. } => break,
            _ => {}
        }
    }
    assert_eq!(seen, 29);

    // Frames for everyone fan out to every member, so a peer gets 200 of them a second through;
    // one for the host alone is not counted and marks the end.
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    for _ in 0..230 {
        t.peer.send_addon_dgram("lan".into(), 0, Bytes::from_static(b"all"));
    }
    t.peer.send_addon_dgram("lan".into(), 999, Bytes::from_static(b"host"));
    let mut flooded = 0;
    loop {
        let d = timeout(Duration::from_secs(5), host_dgrams.recv()).await.unwrap().unwrap();
        if &d.data[..] == b"host" {
            break;
        }
        flooded += 1;
    }
    assert_eq!(flooded, 200);
}

#[tokio::test]
async fn cosmetics_changed_after_the_join_reach_the_roster() {
    let host_cfg = HostConfig { own_id: 999, own_name: "HostName".into(), ..HostConfig::default() };
    let peer_cfg = PeerConfig { own_name: "PeerName".into(), ..PeerConfig::default() };
    let mut t = start(host_cfg, peer_cfg, LinkConfig::default());
    wait_for(&mut t.peer_events, "first roster", |e| {
        matches!(e, StateEvent::Roster { members } if members.iter().any(|(_, n, _)| n == "PeerName"))
    })
    .await;
    use porthole_core::protocol::Cosmetics;
    for changed in [
        Cosmetics { flags: 1, since: 77, banner: 2, frame: 1, name: 3, badge: 2, tint: 9 },
        Cosmetics { flags: 11, since: 0, banner: 6, frame: 6, name: 0, badge: 4, tint: 0 },
    ] {
        t.peer.set_own_cosmetics(changed).await;
        // The roster carries the badge bits and date; the designs ride the CosmeticStyles that follows it.
        wait_for(&mut t.peer_events, "roster with the changed badge", |e| {
            matches!(e, StateEvent::Roster { members } if members.iter().any(|(id, _, c)| *id == 2 && c.flags == changed.flags && c.since == changed.since))
        })
        .await;
        wait_for(&mut t.peer_events, "styles with the changed designs", |e| {
            matches!(e, StateEvent::CosmeticStyles { members } if members.contains(&(2, changed.banner, changed.frame, changed.name)))
        })
        .await;
        wait_for(&mut t.peer_events, "badges with the changed design", |e| {
            matches!(e, StateEvent::BadgeStyles { members } if members.contains(&(2, changed.badge)))
        })
        .await;
        wait_for(&mut t.peer_events, "tints with the changed banner tint", |e| {
            matches!(e, StateEvent::BannerTints { members } if members.contains(&(2, changed.tint)))
        })
        .await;
    }
}

#[tokio::test]
async fn renames_after_the_join_reach_the_roster() {
    let host_cfg = HostConfig { own_id: 999, own_name: "HostName".into(), ..HostConfig::default() };
    let peer_cfg = PeerConfig { own_name: "PeerName".into(), ..PeerConfig::default() };
    let mut t = start(host_cfg, peer_cfg, LinkConfig::default());
    wait_for(&mut t.peer_events, "first roster", |e| {
        matches!(e, StateEvent::Roster { members } if members.iter().any(|(_, n, _)| n == "PeerName"))
    })
    .await;
    t.peer.set_own_name("Renamed peer".into()).await;
    t.host.set_own_name("Renamed host".into()).await;
    wait_for(&mut t.peer_events, "roster with both new names", |e| {
        matches!(e, StateEvent::Roster { members }
            if members.iter().any(|(id, n, _)| *id == 2 && n == "Renamed peer")
                && members.iter().any(|(id, n, _)| *id == 999 && n == "Renamed host"))
    })
    .await;
}

#[tokio::test]
async fn roster_carries_members_over_the_tunnel() {
    let host_cfg =
        HostConfig { own_id: 999, own_name: "HostName".into(), ..HostConfig::default() };
    // The peer carries its Supporter cosmetics (flags 5, since 1234) over the tunnel; the host must
    // fold them into the roster so every member's badge propagates without a shared Steam lobby.
    let peer_cfg = PeerConfig {
        own_name: "PeerName".into(),
        own_cosmetics: porthole_core::protocol::Cosmetics { flags: 5, since: 1234, banner: 0, frame: 0, name: 0, badge: 0, tint: 0 },
        ..PeerConfig::default()
    };
    let mut t = start(host_cfg, peer_cfg, LinkConfig::default());

    // Once the peer identifies AND sends its cosmetics, the host republishes the roster with the
    // peer's name and cosmetics filled in.
    let ev = wait_for(&mut t.peer_events, "roster with the peer's cosmetics", |e| {
        matches!(e, StateEvent::Roster { members } if members.iter().any(|(_, n, c)| n == "PeerName" && c.flags == 5))
    })
    .await;
    let StateEvent::Roster { members } = ev else { unreachable!() };
    assert!(members.iter().any(|(id, n, ..)| *id == 999 && n == "HostName"), "host in roster: {members:?}");
    assert!(
        members.iter().any(|(id, n, c)| *id == 2 && n == "PeerName" && c.flags == 5 && c.since == 1234),
        "peer name + cosmetics in roster: {members:?}"
    );
}

#[tokio::test]
async fn the_host_passes_member_avatars_on() {
    let host_cfg = HostConfig { own_id: 999, own_name: "HostName".into(), ..HostConfig::default() };
    let mut t = start(host_cfg, PeerConfig::default(), LinkConfig::default());
    wait_for(&mut t.peer_events, "the roster", |e| matches!(e, StateEvent::Roster { .. })).await;
    let face = vec![7u8; 32 * 32 * 4];
    t.host.set_avatar(999, face.clone()).await;
    let ev = wait_for(&mut t.peer_events, "the host's avatar", |e| matches!(e, StateEvent::Avatar { member: 999, .. })).await;
    let StateEvent::Avatar { rgba, .. } = ev else { unreachable!() };
    assert_eq!(rgba, face);
}

#[tokio::test]
async fn whom_each_member_carries_reaches_everyone() {
    use porthole_core::protocol::{RELAY_ANYONE, RELAY_FRIENDS};
    let host_cfg = HostConfig { own_id: 999, ..HostConfig::default() };
    let peer_cfg = PeerConfig { relay_rule: RELAY_ANYONE, ..PeerConfig::default() };
    let mut t = start(host_cfg, peer_cfg, LinkConfig::default());
    let ev = wait_for(&mut t.host_events, "the member's rule", |e| {
        matches!(e, StateEvent::RelayRules { members } if members.iter().any(|(id, r)| *id != 999 && *r == RELAY_ANYONE))
    })
    .await;
    assert!(matches!(ev, StateEvent::RelayRules { .. }));
    t.host.set_relay_rule(RELAY_FRIENDS).await;
    wait_for(&mut t.peer_events, "the host's rule", |e| {
        matches!(e, StateEvent::RelayRules { members } if members.contains(&(999, RELAY_FRIENDS)))
    })
    .await;
}

/// Records what a host sends, so a test can play any number of members by hand.
#[derive(Default)]
struct Recorder {
    sent: std::sync::Mutex<Vec<(u64, Bytes)>>,
    writable: Arc<tokio::sync::Notify>,
    redials: std::sync::Mutex<Vec<u64>>,
    standbys: std::sync::Mutex<Vec<u64>>,
    disconnects: std::sync::Mutex<Vec<u64>>,
}

impl Recorder {
    fn take(&self) -> Vec<(u64, porthole_core::protocol::Message)> {
        let sent = std::mem::take(&mut *self.sent.lock().unwrap());
        sent.into_iter().filter_map(|(peer, data)| porthole_core::protocol::Message::decode(data).ok().map(|m| (peer, m))).collect()
    }
}

impl TransportSender for Recorder {
    fn send(&self, peer: u64, data: Bytes, _delivery: Delivery) -> Result<(), porthole_core::transport::SendError> {
        self.sent.lock().unwrap().push((peer, data));
        Ok(())
    }

    fn writable(&self, _peer: u64) -> Arc<tokio::sync::Notify> {
        self.writable.clone()
    }

    fn disconnect(&self, peer: u64) {
        self.disconnects.lock().unwrap().push(peer);
    }

    fn redial_relayed(&self, peer: u64) {
        self.redials.lock().unwrap().push(peer);
    }

    fn standby(&self, peer: u64) {
        self.standbys.lock().unwrap().push(peer);
    }
}

async fn join_by_hand(tx: &tokio::sync::mpsc::Sender<porthole_core::transport::TransportEvent>, peer: u64) {
    use porthole_core::protocol::{CAP_ADDON_LIST, CAP_AVATARS, CAP_TUNNEL_LOBBY, Message};
    use porthole_core::transport::TransportEvent;
    tx.send(TransportEvent::PeerConnected(peer)).await.unwrap();
    let hello = Message::Hello { capabilities: porthole_core::protocol::with_compat_gen(CAP_TUNNEL_LOBBY | CAP_AVATARS | CAP_ADDON_LIST) };
    tx.send(TransportEvent::Message(peer, hello.encode().unwrap())).await.unwrap();
}

#[tokio::test]
async fn a_member_who_comes_back_gets_their_avatar_and_addons_shown_again() {
    use porthole_core::protocol::Message;
    use porthole_core::transport::TransportEvent;
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let host_cfg = HostConfig { own_id: 999, ..HostConfig::default() };
    let (core, host) = HostCore::new(recorder.clone(), rx, host_cfg);
    tokio::spawn(core.run());
    let (x, other) = (2u64, 3u64);
    join_by_hand(&tx, x).await;
    join_by_hand(&tx, other).await;
    let lan = Message::Addons { list: "virtual-lan@1.4.0".into() };
    tx.send(TransportEvent::Message(x, lan.encode().unwrap())).await.unwrap();
    let face = vec![7u8; 32 * 32 * 4];
    host.set_avatar(x, face.clone()).await;
    tokio::time::sleep(Duration::from_millis(100)).await;

    let shown = |sent: &[(u64, Message)]| {
        let avatar = sent.iter().any(|(to, m)| *to == other && matches!(m, Message::Avatar { member, rgba } if *member == x && rgba[..] == face[..]));
        let addons = sent.iter().any(|(to, m)| {
            *to == other && matches!(m, Message::MemberAddons { members } if members.iter().any(|(id, l)| *id == x && l == "virtual-lan@1.4.0"))
        });
        (avatar, addons)
    };
    assert_eq!(shown(&recorder.take()), (true, true), "the other member sees both");

    tx.send(TransportEvent::PeerDisconnected(x, "lost".into())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    recorder.take();
    join_by_hand(&tx, x).await;
    tx.send(TransportEvent::Message(x, lan.encode().unwrap())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(shown(&recorder.take()), (true, true), "and again after the member came back");
}

/// One join by hand that answers the host's challenge with `secret`; what the host said back.
async fn try_password(
    recorder: &Recorder,
    tx: &tokio::sync::mpsc::Sender<porthole_core::transport::TransportEvent>,
    peer: u64,
    secret: &str,
) -> Vec<porthole_core::protocol::Message> {
    use porthole_core::protocol::Message;
    use porthole_core::transport::TransportEvent;
    recorder.take();
    join_by_hand(tx, peer).await;
    tokio::time::sleep(Duration::from_millis(30)).await;
    let nonce = recorder.take().into_iter().find_map(|(_, m)| match m {
        Message::Challenge { nonce } => Some(nonce),
        _ => None,
    });
    let nonce = nonce.expect("a host with a password challenges");
    let response = porthole_core::protocol::auth_proof(secret, nonce, 999);
    tx.send(TransportEvent::Message(peer, Message::AuthResponse { response }.encode().unwrap())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    let said = recorder.take().into_iter().filter(|(to, _)| *to == peer).map(|(_, m)| m).collect();
    tx.send(TransportEvent::PeerDisconnected(peer, "closed".into())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(10)).await;
    said
}

#[tokio::test]
async fn wrong_passwords_make_a_player_wait_but_a_share_code_still_gets_in() {
    use porthole_core::protocol::{ByeReason, Message};
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let host_cfg = HostConfig { own_id: 999, password: "opensesame".into(), access_token: "TOKEN7".into(), ..HostConfig::default() };
    let (core, _host) = HostCore::new(recorder.clone(), rx, host_cfg);
    tokio::spawn(core.run());
    let refused = |said: &[Message], why: ByeReason| said.iter().any(|m| matches!(m, Message::Bye { reason } if *reason == why));
    let guesser = 7u64;
    for _ in 0..6 {
        let said = try_password(&recorder, &tx, guesser, "").await;
        assert!(refused(&said, ByeReason::BadPassword), "a join with no password is asked for one, and that is no guess: {said:?}");
    }
    for guess in ["000000", "000001", "000002"] {
        assert!(refused(&try_password(&recorder, &tx, guesser, guess).await, ByeReason::BadPassword), "{guess} is told it is wrong");
    }
    let said = try_password(&recorder, &tx, guesser, "opensesame").await;
    assert!(refused(&said, ByeReason::TooManyTries), "the right password is not looked at while the player waits: {said:?}");
    let said = try_password(&recorder, &tx, guesser, "TOKEN7").await;
    assert!(said.iter().any(|m| matches!(m, Message::HelloAck { .. })), "a share code's token gets in all the same: {said:?}");
    let said = try_password(&recorder, &tx, 8, "opensesame").await;
    assert!(said.iter().any(|m| matches!(m, Message::HelloAck { .. })), "another player is not held up: {said:?}");
}

/// Caps a 2.0.0 or 2.1.0 build sends in its Hello and HelloAck.
const PRE_3_CAPS: u32 = porthole_core::protocol::CAP_TUNNEL_LOBBY
    | porthole_core::protocol::CAP_HOST_NOTICE
    | porthole_core::protocol::CAP_HOST_COSMETICS;

fn hand_peer() -> (Arc<Recorder>, tokio::sync::mpsc::Sender<porthole_core::transport::TransportEvent>, porthole_core::PeerHandle) {
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, peer) = PeerCore::new(recorder.clone(), rx, PeerConfig::default());
    tokio::spawn(core.run());
    (recorder, tx, peer)
}

#[tokio::test]
async fn a_peer_refuses_a_host_from_before_3_0() {
    use porthole_core::protocol::Message;
    use porthole_core::transport::TransportEvent;
    let (recorder, tx, peer) = hand_peer();
    let mut events = peer.subscribe();
    tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
    let ack = Message::HelloAck { capabilities: PRE_3_CAPS };
    tx.send(TransportEvent::Message(9, ack.encode().unwrap())).await.unwrap();
    let ev = wait_for(&mut events, "the refusal", |e| matches!(e, StateEvent::Denied { .. } | StateEvent::Ready(_))).await;
    assert!(matches!(ev, StateEvent::Denied { reason: porthole_core::DeniedReason::HostOutdated }), "{ev:?}");
    peer.report_links(Vec::new()).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let sent = recorder.take();
    assert!(sent.iter().all(|(_, m)| matches!(m, Message::Hello { .. })), "nothing past our hello: {sent:?}");
}

#[tokio::test]
async fn a_redirect_says_whether_the_member_reaches_its_host() {
    use porthole_core::protocol::Message;
    use porthole_core::transport::TransportEvent;
    for lost in [false, true] {
        let (_recorder, tx, peer) = hand_peer();
        let mut events = peer.subscribe();
        tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
        let said = if lost { Message::HostAway { host: 5 } } else { Message::Redirect { host: 5 } };
        tx.send(TransportEvent::Message(9, said.encode().unwrap())).await.unwrap();
        let ev = wait_for(&mut events, "the redirect", |e| matches!(e, StateEvent::Redirect { .. })).await;
        assert!(matches!(ev, StateEvent::Redirect { host: 5, via: 9, linked } if linked != lost), "{ev:?}");
    }
}

#[tokio::test]
async fn a_peer_told_it_is_outdated_says_so() {
    use porthole_core::protocol::{ByeReason, Message};
    use porthole_core::transport::TransportEvent;
    let (_recorder, tx, peer) = hand_peer();
    let mut events = peer.subscribe();
    tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
    let bye = Message::Bye { reason: ByeReason::Outdated };
    tx.send(TransportEvent::Message(9, bye.encode().unwrap())).await.unwrap();
    let ev = wait_for(&mut events, "the refusal", |e| matches!(e, StateEvent::Denied { .. })).await;
    assert!(matches!(ev, StateEvent::Denied { reason: porthole_core::DeniedReason::Outdated }), "{ev:?}");
}

#[tokio::test]
async fn a_host_turns_away_a_peer_from_before_3_0() {
    use porthole_core::protocol::{ByeReason, Message};
    use porthole_core::transport::TransportEvent;
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, host) = HostCore::new(recorder.clone(), rx, HostConfig { own_id: 999, ..HostConfig::default() });
    let mut events = host.subscribe();
    tokio::spawn(core.run());
    tx.send(TransportEvent::PeerConnected(2)).await.unwrap();
    let hello = Message::Hello { capabilities: PRE_3_CAPS };
    tx.send(TransportEvent::Message(2, hello.encode().unwrap())).await.unwrap();
    let ev = wait_for(&mut events, "the refusal", |e| matches!(e, StateEvent::PeerOutdated { .. } | StateEvent::Ready(_))).await;
    assert!(matches!(ev, StateEvent::PeerOutdated { peer: 2, newer: false }), "{ev:?}");
    let sent = recorder.take();
    assert!(sent.iter().any(|(to, m)| *to == 2 && matches!(m, Message::Bye { reason: ByeReason::Outdated })), "{sent:?}");
    assert!(!sent.iter().any(|(_, m)| matches!(m, Message::HelloAck { .. })), "never admitted");
}

#[tokio::test]
async fn the_host_tells_capable_players_about_the_lobby_at_the_handshake_and_on_a_change() {
    use porthole_core::protocol::{CAP_LOBBY_INFO, CAP_TUNNEL_LOBBY, LobbyInfo, Message, VIS_FRIENDS, VIS_PRIVATE, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, host) = HostCore::new(recorder.clone(), rx, HostConfig { own_id: 999, ..HostConfig::default() });
    let mut events = host.subscribe();
    tokio::spawn(core.run());
    let first = LobbyInfo { visibility: VIS_FRIENDS, members_may_invite: true, lobby: 77, addons: String::new() };
    host.set_lobby_info(first.clone()).await;
    for (peer, caps) in [(2, CAP_TUNNEL_LOBBY | CAP_LOBBY_INFO), (3, CAP_TUNNEL_LOBBY)] {
        tx.send(TransportEvent::PeerConnected(peer)).await.unwrap();
        let hello = Message::Hello { capabilities: with_compat_gen(caps) };
        tx.send(TransportEvent::Message(peer, hello.encode().unwrap())).await.unwrap();
        wait_for(&mut events, "the player", |e| matches!(e, StateEvent::Ready(p) if *p == peer)).await;
    }
    let second = LobbyInfo { visibility: VIS_PRIVATE, ..first.clone() };
    host.set_lobby_info(second.clone()).await;
    host.set_lobby_info(second.clone()).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let told: Vec<(u64, LobbyInfo)> = recorder.take().into_iter().filter_map(|(to, m)| if let Message::LobbyInfo(i) = m { Some((to, i)) } else { None }).collect();
    assert_eq!(told, vec![(2, first), (2, second)], "once each, and never to a player that would not know the message");
}

#[tokio::test]
async fn a_members_vouch_reaches_the_host_marked_as_not_asked_in_person() {
    use porthole_core::protocol::{CAP_TUNNEL_LOBBY, Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, host) = HostCore::new(recorder.clone(), rx, HostConfig { own_id: 999, ..HostConfig::default() });
    let mut events = host.subscribe();
    tokio::spawn(core.run());
    tx.send(TransportEvent::PeerConnected(2)).await.unwrap();
    let hello = Message::Hello { capabilities: with_compat_gen(CAP_TUNNEL_LOBBY) };
    tx.send(TransportEvent::Message(2, hello.encode().unwrap())).await.unwrap();
    use porthole_core::Asked;
    let cases = [
        (Message::Vouch { member: 7, in_lobby: false }, Asked::Dialed),
        (Message::Vouch { member: 7, in_lobby: true }, Asked::InLobby),
        (Message::Invite { member: 7 }, Asked::InPerson),
    ];
    for (said, asked) in cases {
        tx.send(TransportEvent::Message(2, said.encode().unwrap())).await.unwrap();
        let ev = wait_for(&mut events, "the request", |e| matches!(e, StateEvent::InviteRequested { .. })).await;
        assert!(matches!(ev, StateEvent::InviteRequested { from: 2, member: 7, how } if how == asked), "{ev:?}");
    }
}

#[tokio::test]
async fn a_player_back_on_a_new_link_is_no_longer_shown_as_not_answering() {
    use porthole_core::protocol::{CAP_RECEIVE_REPORT, CAP_TUNNEL_LOBBY, Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, host) = HostCore::new(recorder.clone(), rx, HostConfig { own_id: 999, ..HostConfig::default() });
    let mut events = host.subscribe();
    tokio::spawn(core.run());
    tx.send(TransportEvent::PeerConnected(2)).await.unwrap();
    let hello = Message::Hello { capabilities: with_compat_gen(CAP_TUNNEL_LOBBY | CAP_RECEIVE_REPORT) };
    tx.send(TransportEvent::Message(2, hello.encode().unwrap())).await.unwrap();
    let deaf = TransportEvent::Receiving {
        peer: 2,
        packets_per_sec: 0,
        bytes_per_sec: 0,
        quality: 1.0,
        out_packets_per_sec: 0,
        unacked_secs: 12,
        undelivered_secs: 0,
    };
    tx.send(deaf).await.unwrap();
    wait_for(&mut events, "the count", |e| matches!(e, StateEvent::PeerSilent { peer: 2, secs: 12 })).await;
    tx.send(TransportEvent::PeerDisconnected(2, "reconnected".into())).await.unwrap();
    tx.send(TransportEvent::PeerConnected(2)).await.unwrap();
    let ev = wait_for(&mut events, "the new link", |e| matches!(e, StateEvent::PeerSilent { .. } | StateEvent::PeerConnected(2))).await;
    assert!(matches!(ev, StateEvent::PeerSilent { peer: 2, secs: 0 }), "cleared before the new link shows: {ev:?}");
}

#[tokio::test]
async fn data_from_the_last_link_ahead_of_a_new_hello_does_not_cut_the_player_off() {
    use porthole_core::protocol::{CAP_RECEIVE_REPORT, CAP_TUNNEL_LOBBY, Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, host) = HostCore::new(recorder.clone(), rx, HostConfig { own_id: 999, ..HostConfig::default() });
    let mut events = host.subscribe();
    tokio::spawn(core.run());
    let hello = Message::Hello { capabilities: with_compat_gen(CAP_TUNNEL_LOBBY | CAP_RECEIVE_REPORT) };
    tx.send(TransportEvent::PeerConnected(2)).await.unwrap();
    tx.send(TransportEvent::Message(2, hello.encode().unwrap())).await.unwrap();
    tx.send(TransportEvent::PeerDisconnected(2, "reconnected".into())).await.unwrap();
    tx.send(TransportEvent::PeerConnected(2)).await.unwrap();
    let stray = Message::UdpData { session: 1, port: 27015, data: Bytes::from_static(b"tick") };
    tx.send(TransportEvent::Message(2, stray.encode().unwrap())).await.unwrap();
    tx.send(TransportEvent::Message(2, hello.encode().unwrap())).await.unwrap();
    for _ in 0..100 {
        if recorder.take().iter().filter(|(peer, m)| *peer == 2 && matches!(m, Message::HelloAck { .. })).count() > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    while let Ok(ev) = events.try_recv() {
        assert!(!matches!(ev, StateEvent::ProtocolViolation { .. }), "{ev:?}");
    }
    assert!(recorder.disconnects.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_host_silent_for_three_seconds_gets_a_second_link_dialed_once() {
    use porthole_core::protocol::{CAP_RECEIVE_REPORT, CAP_TUNNEL_LOBBY, Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let (recorder, tx, _peer) = hand_peer();
    tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
    let ack = Message::HelloAck { capabilities: with_compat_gen(CAP_TUNNEL_LOBBY | CAP_RECEIVE_REPORT) };
    tx.send(TransportEvent::Message(9, ack.encode().unwrap())).await.unwrap();
    let sample = || TransportEvent::Receiving {
        peer: 9,
        packets_per_sec: 0,
        bytes_per_sec: 0,
        quality: 1.0,
        out_packets_per_sec: 0,
        unacked_secs: 0,
        undelivered_secs: 0,
    };
    // Samples keep coming, as from a transport that runs; only the host says nothing.
    let quiet_for = |ms: u64| {
        let tx = tx.clone();
        async move {
            for _ in 0..ms / 250 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                tx.send(sample()).await.unwrap();
            }
        }
    };
    quiet_for(2000).await;
    assert!(recorder.standbys.lock().unwrap().is_empty(), "two seconds is a hiccup");
    quiet_for(1500).await;
    assert_eq!(*recorder.standbys.lock().unwrap(), vec![9]);
    quiet_for(1000).await;
    assert_eq!(*recorder.standbys.lock().unwrap(), vec![9], "asked once per silence");
    let report = Message::ReceiveReport { in_pps: 4, in_bps: 400, quality: 255, out_pps: 300 };
    tx.send(TransportEvent::Message(9, report.encode().unwrap())).await.unwrap();
    quiet_for(3500).await;
    assert_eq!(*recorder.standbys.lock().unwrap(), vec![9, 9], "a new silence asks again");
    assert!(recorder.redials.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_peer_whose_packets_stop_reaching_the_host_redials_through_a_relay() {
    use porthole_core::protocol::{CAP_RECEIVE_REPORT, CAP_TUNNEL_LOBBY, Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let (recorder, tx, _peer) = hand_peer();
    tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
    let ack = Message::HelloAck { capabilities: with_compat_gen(CAP_TUNNEL_LOBBY | CAP_RECEIVE_REPORT) };
    tx.send(TransportEvent::Message(9, ack.encode().unwrap())).await.unwrap();
    let receiving = |unacked_secs, undelivered_secs| TransportEvent::Receiving {
        peer: 9,
        packets_per_sec: 300,
        bytes_per_sec: 300_000,
        quality: 1.0,
        out_packets_per_sec: 300,
        unacked_secs,
        undelivered_secs,
    };
    let report = Message::ReceiveReport { in_pps: 4, in_bps: 400, quality: 255, out_pps: 300 };
    for (unacked, undelivered) in [(3, 3), (9, 0), (0, 9)] {
        tx.send(TransportEvent::Message(9, report.encode().unwrap())).await.unwrap();
        tx.send(receiving(unacked, undelivered)).await.unwrap();
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(recorder.redials.lock().unwrap().is_empty(), "the host is heard and 9 s is not long enough");
    tx.send(TransportEvent::Message(9, report.encode().unwrap())).await.unwrap();
    tx.send(receiving(10, 0)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(*recorder.redials.lock().unwrap(), vec![9], "data in flight with no ack for 10 s");
    tx.send(TransportEvent::Message(9, report.encode().unwrap())).await.unwrap();
    tx.send(receiving(0, 10)).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(*recorder.redials.lock().unwrap(), vec![9, 9], "datagrams that do not arrive, asked again (the transport redials once)");
}

#[tokio::test(start_paused = true)]
async fn a_host_that_never_answers_the_hello_is_tried_through_a_relay_then_dropped() {
    use porthole_core::transport::TransportEvent;
    let (recorder, tx, _peer) = hand_peer();
    tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(9)).await;
    assert!(recorder.redials.lock().unwrap().is_empty());
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(*recorder.redials.lock().unwrap(), vec![9], "a route that keeps the hello from the host");
    assert!(recorder.disconnects.lock().unwrap().is_empty());
    tokio::time::sleep(Duration::from_secs(20)).await;
    assert_eq!(*recorder.disconnects.lock().unwrap(), vec![9], "given up, so the player's reconnect takes over");
    tokio::time::sleep(Duration::from_secs(30)).await;
    assert_eq!(recorder.disconnects.lock().unwrap().len(), 1, "once");
}

#[tokio::test(start_paused = true)]
async fn a_host_that_answers_the_hello_is_not_dropped() {
    use porthole_core::protocol::{CAP_TUNNEL_LOBBY, Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let (recorder, tx, _peer) = hand_peer();
    tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(5)).await;
    let ack = Message::HelloAck { capabilities: with_compat_gen(CAP_TUNNEL_LOBBY) };
    tx.send(TransportEvent::Message(9, ack.encode().unwrap())).await.unwrap();
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(recorder.redials.lock().unwrap().is_empty());
    assert!(recorder.disconnects.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_member_back_after_a_drop_skips_a_password_set_since_but_not_after_a_kick_or_leaving() {
    use porthole_core::protocol::{Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, host) = HostCore::new(recorder.clone(), rx, HostConfig::default());
    tokio::spawn(core.run());
    let hello = Message::Hello { capabilities: with_compat_gen(0) }.encode().unwrap();
    let answer = |recorder: &Recorder| {
        recorder.take().into_iter().find_map(|(_, m)| match m {
            Message::HelloAck { .. } => Some("in"),
            Message::Challenge { .. } => Some("asked"),
            _ => None,
        })
    };
    let join = |id: u64| {
        let (tx, hello) = (tx.clone(), hello.clone());
        async move {
            tx.send(TransportEvent::PeerConnected(id)).await.unwrap();
            tx.send(TransportEvent::Message(id, hello)).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let drop_link = |id: u64| {
        let tx = tx.clone();
        async move {
            tx.send(TransportEvent::PeerDisconnected(id, "connection problem".into())).await.unwrap();
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };

    // Commands and link events come in on two channels: the password must be in before the next hello.
    let set_password = |password: String| {
        let host = &host;
        async move {
            host.set_password(password).await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };

    join(7).await;
    assert_eq!(answer(&recorder), Some("in"), "no password yet");
    drop_link(7).await;
    join(7).await;
    assert_eq!(answer(&recorder), Some("in"), "a member back after a drop is not asked");
    set_password("secret".into()).await;
    drop_link(7).await;
    join(7).await;
    assert_eq!(answer(&recorder), Some("asked"), "a changed password is asked of everyone, players seen before too");
    join(8).await;
    assert_eq!(answer(&recorder), Some("asked"), "a newcomer is");

    host.kick(7).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    join(7).await;
    assert_eq!(answer(&recorder), Some("asked"), "a kick forgets");

    set_password(String::new()).await;
    join(9).await;
    assert_eq!(answer(&recorder), Some("in"));
    set_password("secret".into()).await;
    tx.send(TransportEvent::Message(9, Message::Bye { reason: porthole_core::protocol::ByeReason::Normal }.encode().unwrap())).await.unwrap();
    drop_link(9).await;
    join(9).await;
    assert_eq!(answer(&recorder), Some("asked"), "leaving on purpose forgets");
}

#[tokio::test]
async fn a_game_server_sees_the_same_client_address_after_the_player_reconnects() {
    use porthole_core::protocol::{Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    // Answers each datagram with the port it came from: what a game server knows its client by.
    let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let backend = server.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 64];
        while let Ok((_, from)) = server.recv_from(&mut buf).await {
            let _ = server.send_to(&from.port().to_be_bytes(), from).await;
        }
    });
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, _host) = HostCore::new(recorder.clone(), rx, HostConfig { backends: vec![udp_backend(48300, backend)], ..Default::default() });
    tokio::spawn(core.run());
    let join = |id: u64| {
        let tx = tx.clone();
        async move {
            tx.send(TransportEvent::PeerConnected(id)).await.unwrap();
            tx.send(TransportEvent::Message(id, Message::Hello { capabilities: with_compat_gen(0) }.encode().unwrap())).await.unwrap();
        }
    };
    let seen_as = |id: u64, session: u32| {
        let (tx, recorder) = (tx.clone(), recorder.clone());
        async move {
            let data = Message::UdpData { session, port: 48300, data: Bytes::from_static(b"hi") }.encode().unwrap();
            tx.send(TransportEvent::Message(id, data)).await.unwrap();
            for _ in 0..50 {
                tokio::time::sleep(Duration::from_millis(20)).await;
                let port = recorder.take().into_iter().find_map(|(_, m)| match m {
                    Message::UdpData { session: s, data, .. } if s == session => Some(u16::from_be_bytes([data[0], data[1]])),
                    _ => None,
                });
                if port.is_some() {
                    return port;
                }
            }
            None
        }
    };
    join(7).await;
    let before = seen_as(7, 1).await.expect("an answer");
    tx.send(TransportEvent::PeerDisconnected(7, "connection problem".into())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    join(7).await;
    assert_eq!(seen_as(7, 9).await, Some(before), "the server still sees the address it knew");
    join(8).await;
    assert_ne!(seen_as(8, 1).await, Some(before), "another player is another client");
}

#[tokio::test]
async fn a_dropped_player_keeps_its_game_port_until_it_is_back_or_leaves() {
    use porthole_core::protocol::{Message, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    let player = |local: u16| {
        let recorder = Arc::new(Recorder::default());
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let cfg = PeerConfig { auto_approve: true, remap: [(48301u16, local)].into(), ..Default::default() };
        let (core, peer) = PeerCore::new(recorder, rx, cfg);
        tokio::spawn(core.run());
        (tx, peer)
    };
    let offered = |tx: tokio::sync::mpsc::Sender<TransportEvent>, mut events: broadcast::Receiver<StateEvent>| async move {
        tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
        tx.send(TransportEvent::Message(9, Message::HelloAck { capabilities: with_compat_gen(porthole_core::protocol::CAP_TUNNEL_LOBBY) }.encode().unwrap())).await.unwrap();
        let offer = Message::PortOffer { proto: PortProto::Udp, port: 48301, label: String::new() };
        tx.send(TransportEvent::Message(9, offer.encode().unwrap())).await.unwrap();
        wait_port_ready(&mut events).await
    };

    let (tx, peer) = player(0);
    let local = offered(tx.clone(), peer.subscribe()).await;
    tx.send(TransportEvent::PeerDisconnected(9, "connection problem".into())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(std::net::UdpSocket::bind(local).is_err(), "the port stays taken while the player is away");
    peer.shutdown().await;

    let (tx, peer) = player(local.port());
    // The sender stays: a closed transport would end the core before the Leave does.
    assert_eq!(offered(tx.clone(), peer.subscribe()).await, local, "the session that comes back gets the same port");
    peer.leave().await;
    let mut free = false;
    for _ in 0..40 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        free = std::net::UdpSocket::bind(local).is_ok();
        if free {
            break;
        }
    }
    assert!(free, "leaving gives it back");
}

#[tokio::test]
async fn a_password_answer_is_only_good_for_the_host_it_names_and_an_old_hosts_challenge_says_update() {
    use porthole_core::protocol::{Message, auth_proof, with_compat_gen};
    use porthole_core::transport::TransportEvent;
    // A fake host (id 9 to the player) passes on the real host's nonce: the answer names 9, not 77.
    let (recorder, tx, peer) = {
        let recorder = Arc::new(Recorder::default());
        let (tx, rx) = tokio::sync::mpsc::channel(64);
        let (core, peer) = PeerCore::new(recorder.clone(), rx, PeerConfig { password: "secret".into(), ..Default::default() });
        tokio::spawn(core.run());
        (recorder, tx, peer)
    };
    let mut events = peer.subscribe();
    tx.send(TransportEvent::PeerConnected(9)).await.unwrap();
    tx.send(TransportEvent::Message(9, Message::Challenge { nonce: 5 }.encode().unwrap())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let answer = recorder.take().into_iter().find_map(|(_, m)| if let Message::AuthResponse { response } = m { Some(response) } else { None }).expect("an answer");
    assert_eq!(answer, auth_proof("secret", 5, 9));
    assert_ne!(answer, auth_proof("secret", 5, 77), "the real host would not take it");

    let old = Message::OldChallenge.encode().unwrap();
    assert!(matches!(Message::decode(old.clone()), Ok(Message::OldChallenge)));
    tx.send(TransportEvent::Message(9, old)).await.unwrap();
    let ev = wait_for(&mut events, "the refusal", |e| matches!(e, StateEvent::Denied { .. })).await;
    assert!(matches!(ev, StateEvent::Denied { reason: DeniedReason::HostOutdated }), "{ev:?}");
    let _ = with_compat_gen(0);
}

#[tokio::test]
async fn a_newer_player_is_told_the_host_has_to_update_and_the_host_hears_it_too() {
    use porthole_core::protocol::{COMPAT_GEN, Message};
    use porthole_core::transport::TransportEvent;
    let recorder = Arc::new(Recorder::default());
    let (tx, rx) = tokio::sync::mpsc::channel(64);
    let (core, host) = HostCore::new(recorder.clone(), rx, HostConfig::default());
    let mut events = host.subscribe();
    tokio::spawn(core.run());
    tx.send(TransportEvent::PeerConnected(7)).await.unwrap();
    let next_minor = (COMPAT_GEN + 1) << 24;
    tx.send(TransportEvent::Message(7, Message::Hello { capabilities: next_minor }.encode().unwrap())).await.unwrap();
    let ev = wait_for(&mut events, "the refusal", |e| matches!(e, StateEvent::PeerOutdated { .. })).await;
    assert!(matches!(ev, StateEvent::PeerOutdated { peer: 7, newer: true }), "{ev:?}");
    let said = recorder.take();
    assert!(said.iter().any(|(_, m)| matches!(m, Message::Bye { reason: porthole_core::protocol::ByeReason::HostOutdated })), "{said:?}");
}
