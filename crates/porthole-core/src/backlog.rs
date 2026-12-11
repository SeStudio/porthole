//! A byte limit for what waits in a channel that must stay unbounded for its control messages.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// LAN frames are datagrams: past this, dropping them is what a busy network does anyway, and a
/// stalled session loop cannot turn them into memory.
const FRAMES: usize = 16 * 1024 * 1024;

#[derive(Clone)]
pub struct Backlog {
    waiting: Arc<AtomicUsize>,
    dropped: Arc<AtomicUsize>,
    limit: usize,
}

/// Counts its bytes as waiting until it is dropped, wherever that happens.
#[derive(Debug)]
pub struct Held {
    waiting: Arc<AtomicUsize>,
    bytes: usize,
}

impl Clone for Held {
    fn clone(&self) -> Self {
        self.waiting.fetch_add(self.bytes, Ordering::Relaxed);
        Self { waiting: self.waiting.clone(), bytes: self.bytes }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.waiting.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

impl Backlog {
    pub fn frames() -> Self {
        Self::new(FRAMES)
    }

    fn new(limit: usize) -> Self {
        Self { waiting: Arc::default(), dropped: Arc::default(), limit }
    }

    pub fn admit(&self, bytes: usize) -> Option<Held> {
        if self.waiting.fetch_add(bytes, Ordering::Relaxed) + bytes > self.limit {
            self.waiting.fetch_sub(bytes, Ordering::Relaxed);
            let dropped = self.dropped.fetch_add(1, Ordering::Relaxed) + 1;
            crate::census::publish(&[("addon.frames_dropped", dropped)]);
            return None;
        }
        Some(Held { waiting: self.waiting.clone(), bytes })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_past_the_limit_are_refused_until_earlier_ones_leave() {
        let backlog = Backlog::new(1000);
        let first = backlog.admit(600).unwrap();
        let second = backlog.admit(400).unwrap();
        assert!(backlog.admit(1).is_none());
        assert_eq!(backlog.waiting.load(Ordering::Relaxed), 1000, "a refused frame leaves no trace");
        drop(first);
        let third = backlog.admit(600);
        assert!(third.is_some(), "room again once one has been sent");
        drop(second);
        assert_eq!(backlog.waiting.load(Ordering::Relaxed), 600);
        assert_eq!(backlog.dropped.load(Ordering::Relaxed), 1);
        let held = backlog.admit(10).unwrap();
        let copy = held.clone();
        drop(held);
        assert_eq!(backlog.waiting.load(Ordering::Relaxed), 610, "a copy counts until it goes too");
        drop(copy);
    }
}
