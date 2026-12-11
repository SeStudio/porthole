use std::sync::Arc;

use bytes::Bytes;
use tokio::sync::Notify;

pub mod memory;
pub mod mesh;

pub type PeerId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    Reliable,
    Unreliable,
}

/// The disconnect reason of a planned reconnect: the link comes straight back to the same peer.
pub const REDIAL: &str = "redial";
/// The disconnect reason of a host with no free place.
pub const FULL: &str = "lobby full";

#[derive(Debug)]
pub enum TransportEvent {
    PeerConnected(PeerId),
    PeerDisconnected(PeerId, String),
    Message(PeerId, Bytes),
    /// The transport found out who hosts the session being joined: the owner of the lobby a friend
    /// is in, when that friend was the one dialed. For whoever tells links apart; never for a core.
    Host(PeerId),
    /// Session-scoped transports emit this when a host/join session starts or stops; routers use
    /// it to discard events from the previous session.
    SessionBoundary,
    /// What we receive from `peer` right now and how much of its send reaches us (0..=1, below 0 =
    /// unknown), for the report back to it (see Message::ReceiveReport). `unacked_secs`: how long
    /// our reliable data to it has waited with nothing acknowledged, 0 while acks come.
    /// `undelivered_secs`: how long its reports have said it gets under a quarter of the packets we
    /// send, 0 while they arrive or we send little.
    Receiving { peer: PeerId, packets_per_sec: u32, bytes_per_sec: u32, quality: f32, out_packets_per_sec: u32, unacked_secs: u32, undelivered_secs: u32 },
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SendError {
    #[error("send buffer full")]
    Backpressure,
    #[error("peer not connected")]
    NotConnected,
    #[error("transport closed")]
    Closed,
}

/// Sending half of a transport; message boundaries are preserved. Reliable sends fail with
/// Backpressure when the buffer is full (await writable and retry); unreliable sends drop instead.
pub trait TransportSender: Send + Sync {
    fn send(&self, peer: PeerId, data: Bytes, delivery: Delivery) -> Result<(), SendError>;
    /// `send` with the tunnelled connection the bytes belong to (0 = the control stream), so a
    /// transport with lanes keeps one connection's transfer out of another's way.
    fn send_on(&self, peer: PeerId, data: Bytes, delivery: Delivery, _stream: u32) -> Result<(), SendError> {
        self.send(peer, data, delivery)
    }
    fn writable(&self, peer: PeerId) -> Arc<Notify>;
    fn disconnect(&self, peer: PeerId);
    /// `disconnect` with the reason in the close itself, where the transport can carry one: a
    /// message sent just before can lose the race with the close.
    fn refuse(&self, peer: PeerId, _why: &'static str) {
        self.disconnect(peer)
    }
    /// Drops the link to `peer` and dials it again through relays only, for the rest of the session.
    fn redial_relayed(&self, _peer: PeerId) {}
    /// The link to `peer` went silent: a second one is dialed beside it, and taken if it works
    /// while the first stays silent.
    fn standby(&self, _peer: PeerId) {}
    /// Member: the host stopped or resumed answering on a link that is still up.
    fn host_quiet(&self, _quiet: bool) {}
    /// Whether a move to a second link would go on where the first stopped, open connections
    /// and all, instead of being a reconnect.
    fn moves_keep_streams(&self, _peer: PeerId) -> bool {
        false
    }
    /// Host: someone it let in, who stays welcome past the lobby's own gate (visibility,
    /// invites) for the rest of the session, until kicked, banned or gone on purpose.
    fn remember_member(&self, _peer: PeerId, _keep: bool) {}
    /// Paces our own send toward peer to at most kbps kbit/s (0 = uncapped). A peer requests this
    /// to bound its download, since the far side's upload has no local GNS receive-rate knob.
    /// Transports without rate control ignore it.
    fn set_send_cap(&self, _peer: PeerId, _kbps: u32) {}
    /// The peer's own count of what it receives from us, from its ReceiveReport: the loss signal for
    /// our rate control when the transport's own lags. Transports without rate control ignore it.
    fn peer_received(&self, _peer: PeerId, _packets_per_sec: u32, _bytes_per_sec: u32, _quality: f32, _out_packets_per_sec: u32) {}
    /// Independently ordered lanes; a path marker on each tells the far side the old path drained.
    fn lanes(&self) -> usize {
        1
    }
    /// Reliable; `lane < lanes()`.
    fn send_on_lane(&self, peer: PeerId, data: Bytes, _lane: usize) -> Result<(), SendError> {
        self.send(peer, data, Delivery::Reliable)
    }
}

pub async fn send_reliable(
    sender: &dyn TransportSender,
    peer: PeerId,
    data: Bytes,
) -> Result<(), SendError> {
    send_reliable_on(sender, peer, data, 0).await
}

pub async fn send_reliable_on(
    sender: &dyn TransportSender,
    peer: PeerId,
    data: Bytes,
    stream: u32,
) -> Result<(), SendError> {
    loop {
        match sender.send_on(peer, data.clone(), Delivery::Reliable, stream) {
            Err(SendError::Backpressure) => sender.writable(peer).notified().await,
            other => return other,
        }
    }
}

/// A LAN frame: a TCP segment rides its flow's reliable lane, the rest goes as a datagram.
/// Never waits: a full lane drops the segment and TCP slows down, as it would on a real LAN.
pub fn send_frame(sender: &dyn TransportSender, peer: PeerId, data: Bytes, stream: Option<u32>) -> Result<(), SendError> {
    match stream {
        Some(stream) => sender.send_on(peer, data, Delivery::Reliable, stream),
        None => sender.send(peer, data, Delivery::Unreliable),
    }
}
