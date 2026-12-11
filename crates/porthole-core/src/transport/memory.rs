//! In-process transport for tests: two endpoints over a conditioned link (latency, jitter, drops,
//! bounded reliable buffer with backpressure), deterministic via a seeded rng.

use std::collections::BinaryHeap;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use super::{Delivery, PeerId, SendError, TransportEvent, TransportSender};

#[derive(Debug, Clone)]
pub struct LinkConfig {
    pub latency: Duration,
    pub jitter: Duration,
    pub drop_rate: f64,
    pub reliable_capacity: usize,
    pub seed: u64,
}

impl Default for LinkConfig {
    fn default() -> Self {
        Self {
            latency: Duration::ZERO,
            jitter: Duration::ZERO,
            drop_rate: 0.0,
            reliable_capacity: 1 << 20,
            seed: 1,
        }
    }
}

pub struct MemoryEndpoint {
    pub sender: Arc<MemorySender>,
    pub events: mpsc::Receiver<TransportEvent>,
}

impl MemoryEndpoint {
    pub fn close(&self) {
        self.sender.close();
    }
}

pub fn memory_pair(cfg: LinkConfig) -> (MemoryEndpoint, MemoryEndpoint) {
    memory_pair_ids(cfg, 1, 2)
}

pub fn memory_pair_ids(cfg: LinkConfig, id_a: PeerId, id_b: PeerId) -> (MemoryEndpoint, MemoryEndpoint) {
    let shared = Arc::new(Shared { closed: AtomicBool::new(false) });
    let (events_a_tx, events_a_rx) = mpsc::channel(1024);
    let (events_b_tx, events_b_rx) = mpsc::channel(1024);

    let link_ab = Link::spawn(&cfg, cfg.seed, id_a, events_b_tx.clone());
    let link_ba = Link::spawn(&cfg, cfg.seed ^ 0x9E3779B97F4A7C15, id_b, events_a_tx.clone());

    let _ = events_a_tx.try_send(TransportEvent::PeerConnected(id_b));
    let _ = events_b_tx.try_send(TransportEvent::PeerConnected(id_a));

    let sender_a = Arc::new(MemorySender {
        shared: shared.clone(),
        link: link_ab.clone(),
        reverse_link: link_ba.clone(),
        remote: id_b,
    });
    let sender_b = Arc::new(MemorySender {
        shared,
        link: link_ba,
        reverse_link: link_ab,
        remote: id_a,
    });

    (
        MemoryEndpoint { sender: sender_a, events: events_a_rx },
        MemoryEndpoint { sender: sender_b, events: events_b_rx },
    )
}

pub struct MemorySender {
    shared: Arc<Shared>,
    link: Arc<Link>,
    reverse_link: Arc<Link>,
    remote: PeerId,
}

impl MemorySender {
    pub fn close(&self) {
        if !self.shared.closed.swap(true, Ordering::SeqCst) {
            self.link.enqueue_close();
            self.reverse_link.enqueue_close();
        }
    }
}

impl TransportSender for MemorySender {
    fn send(&self, peer: PeerId, data: Bytes, delivery: Delivery) -> Result<(), SendError> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return Err(SendError::Closed);
        }
        if peer != self.remote {
            return Err(SendError::NotConnected);
        }
        self.link.enqueue(data, delivery)
    }

    fn writable(&self, _peer: PeerId) -> Arc<Notify> {
        self.link.writable.clone()
    }

    fn disconnect(&self, _peer: PeerId) {
        self.close();
    }
}

struct Shared {
    closed: AtomicBool,
}

enum Payload {
    Data(Bytes, Delivery),
    Close,
}

struct Item {
    deliver_at: Instant,
    seq: u64,
    payload: Payload,
}

impl PartialEq for Item {
    fn eq(&self, other: &Self) -> bool {
        self.deliver_at == other.deliver_at && self.seq == other.seq
    }
}
impl Eq for Item {}
impl PartialOrd for Item {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Item {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // reversed: BinaryHeap is a max-heap, we want earliest first
        other
            .deliver_at
            .cmp(&self.deliver_at)
            .then(other.seq.cmp(&self.seq))
    }
}

struct Link {
    cfg: LinkConfig,
    tx: mpsc::UnboundedSender<Item>,
    inflight: AtomicUsize,
    writable: Arc<Notify>,
    seq: AtomicU64,
    state: Mutex<LinkState>,
}

struct LinkState {
    rng: Rng,
    last_reliable_at: Instant,
}

impl Link {
    fn spawn(
        cfg: &LinkConfig,
        seed: u64,
        from_peer: PeerId,
        events: mpsc::Sender<TransportEvent>,
    ) -> Arc<Link> {
        let (tx, rx) = mpsc::unbounded_channel();
        let link = Arc::new(Link {
            cfg: cfg.clone(),
            tx,
            inflight: AtomicUsize::new(0),
            writable: Arc::new(Notify::new()),
            seq: AtomicU64::new(0),
            state: Mutex::new(LinkState {
                rng: Rng::new(seed),
                last_reliable_at: Instant::now(),
            }),
        });
        tokio::spawn(deliver(rx, events, from_peer, link.clone()));
        link
    }

    fn enqueue(&self, data: Bytes, delivery: Delivery) -> Result<(), SendError> {
        let len = data.len();
        let deliver_at = match delivery {
            Delivery::Reliable => {
                let cap = self.cfg.reliable_capacity;
                let mut cur = self.inflight.load(Ordering::SeqCst);
                loop {
                    // admit an oversized message into an empty buffer, so one send larger than
                    // the capacity cannot stall forever
                    if cur + len > cap && cur > 0 {
                        return Err(SendError::Backpressure);
                    }
                    match self.inflight.compare_exchange(
                        cur,
                        cur + len,
                        Ordering::SeqCst,
                        Ordering::SeqCst,
                    ) {
                        Ok(_) => break,
                        Err(actual) => cur = actual,
                    }
                }
                self.reliable_deliver_at()
            }
            Delivery::Unreliable => {
                let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
                if state.rng.next_f64() < self.cfg.drop_rate {
                    return Ok(());
                }
                let jitter = self.cfg.jitter.mul_f64(state.rng.next_f64());
                Instant::now() + self.cfg.latency + jitter
            }
        };
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        self.tx
            .send(Item { deliver_at, seq, payload: Payload::Data(data, delivery) })
            .map_err(|_| SendError::Closed)
    }

    fn enqueue_close(&self) {
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let _ = self.tx.send(Item {
            deliver_at: self.reliable_deliver_at(),
            seq,
            payload: Payload::Close,
        });
    }

    fn reliable_deliver_at(&self) -> Instant {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let at = (Instant::now() + self.cfg.latency).max(state.last_reliable_at);
        state.last_reliable_at = at;
        at
    }
}

async fn deliver(
    mut rx: mpsc::UnboundedReceiver<Item>,
    events: mpsc::Sender<TransportEvent>,
    from_peer: PeerId,
    link: Arc<Link>,
) {
    let mut heap = BinaryHeap::new();
    loop {
        let deadline = heap.peek().map(|item: &Item| item.deliver_at);
        let due = async {
            match deadline {
                Some(at) => tokio::time::sleep_until(at).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            incoming = rx.recv() => match incoming {
                Some(item) => heap.push(item),
                None => {
                    let _ = events
                        .send(TransportEvent::PeerDisconnected(from_peer, "dropped".into()))
                        .await;
                    return;
                }
            },
            _ = due => {
                let item = match heap.pop() {
                    Some(item) => item,
                    None => continue,
                };
                match item.payload {
                    Payload::Data(data, delivery) => {
                        if delivery == Delivery::Reliable {
                            link.inflight.fetch_sub(data.len(), Ordering::SeqCst);
                            link.writable.notify_one();
                        }
                        if events.send(TransportEvent::Message(from_peer, data)).await.is_err() {
                            return;
                        }
                    }
                    Payload::Close => {
                        let _ = events
                            .send(TransportEvent::PeerDisconnected(from_peer, "closed".into()))
                            .await;
                        return;
                    }
                }
            }
        }
    }
}

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.max(1))
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn next_event(ep: &mut MemoryEndpoint) -> TransportEvent {
        ep.events.recv().await.expect("event stream ended")
    }

    #[tokio::test(start_paused = true)]
    async fn emits_connected_events() {
        let (mut a, mut b) = memory_pair(LinkConfig::default());
        assert!(matches!(next_event(&mut a).await, TransportEvent::PeerConnected(2)));
        assert!(matches!(next_event(&mut b).await, TransportEvent::PeerConnected(1)));
    }

    #[tokio::test(start_paused = true)]
    async fn reliable_preserves_order_under_latency() {
        let cfg = LinkConfig {
            latency: Duration::from_millis(20),
            jitter: Duration::from_millis(15),
            ..Default::default()
        };
        let (a, mut b) = memory_pair(cfg);
        next_event(&mut b).await;

        for i in 0..500u32 {
            a.sender
                .send(2, Bytes::copy_from_slice(&i.to_be_bytes()), Delivery::Reliable)
                .unwrap();
        }
        for i in 0..500u32 {
            match next_event(&mut b).await {
                TransportEvent::Message(1, data) => {
                    assert_eq!(data.as_ref(), i.to_be_bytes());
                }
                other => panic!("unexpected event {other:?}"),
            }
        }
    }

    #[tokio::test(start_paused = true)]
    async fn unreliable_drops_deterministically() {
        let count_received = |seed: u64| async move {
            let cfg = LinkConfig { drop_rate: 0.3, seed, ..Default::default() };
            let (a, mut b) = memory_pair(cfg);
            next_event(&mut b).await;
            for _ in 0..1000 {
                a.sender
                    .send(2, Bytes::from_static(b"dgram"), Delivery::Unreliable)
                    .unwrap();
            }
            a.close();
            let mut received = 0;
            loop {
                match next_event(&mut b).await {
                    TransportEvent::Message(..) => received += 1,
                    TransportEvent::PeerDisconnected(..) => break,
                    _ => {}
                }
            }
            received
        };

        let first = count_received(42).await;
        let second = count_received(42).await;
        assert!(first > 500 && first < 900, "got {first}");
        assert_eq!(first, second);
    }

    #[tokio::test(start_paused = true)]
    async fn reliable_backpressure_recovers() {
        let msg = Bytes::from_static(&[0; 100]);
        let cfg = LinkConfig {
            latency: Duration::from_millis(5),
            reliable_capacity: 250,
            ..Default::default()
        };
        let (a, mut b) = memory_pair(cfg);
        next_event(&mut b).await;

        a.sender.send(2, msg.clone(), Delivery::Reliable).unwrap();
        a.sender.send(2, msg.clone(), Delivery::Reliable).unwrap();
        assert_eq!(
            a.sender.send(2, msg.clone(), Delivery::Reliable),
            Err(SendError::Backpressure)
        );

        assert!(matches!(next_event(&mut b).await, TransportEvent::Message(..)));
        a.sender.writable(2).notified().await;
        a.sender.send(2, msg, Delivery::Reliable).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn close_disconnects_both_sides() {
        let (a, mut b) = memory_pair(LinkConfig::default());
        next_event(&mut b).await;

        a.close();
        loop {
            if let TransportEvent::PeerDisconnected(1, reason) = next_event(&mut b).await {
                assert_eq!(reason, "closed");
                break;
            }
        }
        assert_eq!(
            a.sender.send(2, Bytes::from_static(b"x"), Delivery::Reliable),
            Err(SendError::Closed)
        );
        assert_eq!(
            b.sender.send(1, Bytes::from_static(b"x"), Delivery::Reliable),
            Err(SendError::Closed)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn rejects_unknown_peer() {
        let (a, _b) = memory_pair(LinkConfig::default());
        assert_eq!(
            a.sender.send(99, Bytes::from_static(b"x"), Delivery::Reliable),
            Err(SendError::NotConnected)
        );
    }
}
