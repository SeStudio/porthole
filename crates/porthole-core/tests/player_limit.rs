use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use porthole_core::protocol::{ByeReason, CAP_TUNNEL_LOBBY, Message, with_compat_gen};
use porthole_core::transport::{Delivery, PeerId, SendError, TransportEvent, TransportSender};
use porthole_core::{HostConfig, HostCore, HostHandle, StateEvent};
use tokio::sync::{Notify, broadcast, mpsc};
use tokio::time::timeout;

#[derive(Default)]
struct Recorder {
    told_full: Mutex<Vec<PeerId>>,
    dropped: Mutex<Vec<PeerId>>,
}

impl TransportSender for Recorder {
    fn send(&self, peer: PeerId, data: Bytes, _delivery: Delivery) -> Result<(), SendError> {
        if let Ok(Message::Bye { reason: ByeReason::Full }) = Message::decode(data) {
            self.told_full.lock().unwrap().push(peer);
        }
        Ok(())
    }
    fn writable(&self, _peer: PeerId) -> Arc<Notify> {
        Arc::new(Notify::new())
    }
    fn disconnect(&self, peer: PeerId) {
        self.dropped.lock().unwrap().push(peer);
    }
}

struct Lobby {
    host: HostHandle,
    events: broadcast::Receiver<StateEvent>,
    transport: mpsc::Sender<TransportEvent>,
    sender: Arc<Recorder>,
}

impl Lobby {
    fn start(max_peers: usize) -> Lobby {
        let sender = Arc::new(Recorder::default());
        let (transport, rx) = mpsc::channel(64);
        let cfg = HostConfig { own_id: 1, max_peers, ..HostConfig::default() };
        let (core, host) = HostCore::new(sender.clone(), rx, cfg);
        let events = host.subscribe();
        tokio::spawn(core.run());
        Lobby { host, events, transport, sender }
    }

    /// Whether the host let `peer` in: it either reports the peer or drops it.
    async fn joins(&mut self, peer: PeerId) -> bool {
        let before = self.sender.dropped.lock().unwrap().len();
        self.transport.send(TransportEvent::PeerConnected(peer)).await.unwrap();
        timeout(Duration::from_secs(2), async {
            loop {
                if self.sender.dropped.lock().unwrap()[before..].contains(&peer) {
                    return false;
                }
                match timeout(Duration::from_millis(20), self.events.recv()).await {
                    Ok(Ok(StateEvent::PeerConnected(p))) if p == peer => return true,
                    _ => {}
                }
            }
        })
        .await
        .expect("the host neither let the peer in nor dropped it")
    }

    /// Joins and finishes the handshake, as a real player does.
    async fn plays(&mut self, peer: PeerId) {
        assert!(self.joins(peer).await);
        let hello = Message::Hello { capabilities: with_compat_gen(CAP_TUNNEL_LOBBY) };
        self.transport.send(TransportEvent::Message(peer, hello.encode().unwrap())).await.unwrap();
        timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(StateEvent::Ready(p)) = self.events.recv().await
                    && p == peer
                {
                    return;
                }
            }
        })
        .await
        .expect("the host did not admit the player");
    }

    async fn leaves(&mut self, peer: PeerId) {
        self.transport.send(TransportEvent::PeerDisconnected(peer, "gone".into())).await.unwrap();
        timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(StateEvent::PeerDisconnected(p, _)) = self.events.recv().await
                    && p == peer
                {
                    return;
                }
            }
        })
        .await
        .expect("the host did not see the peer leave");
    }

    async fn limit(&self, max_peers: usize) {
        self.host.set_max_peers(max_peers).await;
        // Commands and transport events arrive on separate channels.
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn the_host_lets_in_up_to_the_limit_and_tells_the_next_one_it_is_full() {
    let mut lobby = Lobby::start(2);
    assert!(lobby.joins(2).await);
    assert!(lobby.joins(3).await);
    assert!(!lobby.joins(4).await);
    assert_eq!(*lobby.sender.told_full.lock().unwrap(), vec![4]);
    lobby.leaves(2).await;
    assert!(lobby.joins(5).await, "a place freed by a leaver is taken again");
}

#[tokio::test]
async fn a_player_who_drops_comes_back_only_to_a_free_place() {
    let mut lobby = Lobby::start(2);
    lobby.plays(2).await;
    lobby.plays(3).await;
    lobby.limit(1).await;
    lobby.leaves(2).await;
    assert!(!lobby.joins(2).await, "the lobby is full without them");
    assert_eq!(*lobby.sender.told_full.lock().unwrap(), vec![2]);
    lobby.leaves(3).await;
    assert!(lobby.joins(2).await, "a place is free again");
}

#[tokio::test]
async fn no_places_lets_nobody_in() {
    let mut lobby = Lobby::start(0);
    assert!(!lobby.joins(2).await);
    assert!(!lobby.joins(3).await);
}

#[tokio::test]
async fn a_lowered_limit_keeps_the_players_in_and_refuses_new_ones() {
    let mut lobby = Lobby::start(4);
    for peer in 2..=5 {
        assert!(lobby.joins(peer).await);
    }
    lobby.limit(1).await;
    assert!(!lobby.joins(6).await);
    assert!(lobby.sender.dropped.lock().unwrap().iter().all(|p| *p == 6), "nobody already in was dropped");
    for peer in 2..=4 {
        lobby.leaves(peer).await;
    }
    assert!(!lobby.joins(7).await, "still one in, the one place is taken");
    lobby.leaves(5).await;
    assert!(lobby.joins(8).await);
}

#[tokio::test]
async fn a_raised_limit_lets_more_in_at_once() {
    let mut lobby = Lobby::start(1);
    assert!(lobby.joins(2).await);
    assert!(!lobby.joins(3).await);
    lobby.limit(249).await;
    for peer in 10..=60 {
        assert!(lobby.joins(peer).await);
    }
    lobby.limit(0).await;
    assert!(!lobby.joins(61).await);
}

/// What a player hears when the host turns them away for a full lobby.
async fn refusals(bye_arrives: bool) -> Vec<porthole_core::DeniedReason> {
    use porthole_core::{PeerConfig, PeerCore};
    let (tx, rx) = mpsc::channel(16);
    let (core, peer) = PeerCore::new(Arc::new(Recorder::default()), rx, PeerConfig::default());
    let mut events = peer.subscribe();
    tokio::spawn(core.run());
    tx.send(TransportEvent::PeerConnected(1)).await.unwrap();
    if bye_arrives {
        let bye = Message::Bye { reason: ByeReason::Full }.encode().unwrap();
        tx.send(TransportEvent::Message(1, bye)).await.unwrap();
    }
    tx.send(TransportEvent::PeerDisconnected(1, porthole_core::transport::FULL.into())).await.unwrap();
    let mut heard = Vec::new();
    while let Ok(Ok(ev)) = timeout(Duration::from_millis(300), events.recv()).await {
        if let StateEvent::Denied { reason } = ev {
            heard.push(reason);
        }
    }
    heard
}

#[tokio::test]
async fn a_refused_player_hears_the_lobby_is_full_once_with_or_without_the_goodbye() {
    use porthole_core::DeniedReason;
    assert!(matches!(refusals(false).await.as_slice(), [DeniedReason::Full]), "the close alone");
    assert!(matches!(refusals(true).await.as_slice(), [DeniedReason::Full]), "the goodbye and the close");
}
