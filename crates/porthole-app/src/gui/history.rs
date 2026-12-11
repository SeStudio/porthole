//! Per-member link history for the diagnostics window.

use std::collections::{HashMap, VecDeque};

pub const KEEP_SECS: f64 = 3600.0;
/// Sample interval while the diagnostics window is closed.
const COARSE_SECS: f64 = 10.0;
const FIRST_KEPT: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    /// Unix seconds.
    pub at: f64,
    pub ping_ms: i32,
    /// Percent; None when we only know a ping, not the link.
    pub loss_up: Option<f32>,
    pub loss_down: Option<f32>,
    pub up_bps: Option<u64>,
    pub down_bps: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Joined,
    Left,
}

#[derive(Debug, Default)]
pub struct History {
    series: HashMap<u64, VecDeque<Sample>>,
    marks: VecDeque<(f64, Mark)>,
}

pub fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

impl History {
    /// `fine` keeps every sample; otherwise one per COARSE_SECS.
    pub fn record(&mut self, member: u64, sample: Sample, fine: bool) {
        let series = self.series.entry(member).or_default();
        // Keep the first samples so a new graph shows a line at once.
        if !fine && series.len() >= FIRST_KEPT && series.back().is_some_and(|last| sample.at - last.at < COARSE_SECS) {
            return;
        }
        series.push_back(sample);
        while series.front().is_some_and(|s| sample.at - s.at > KEEP_SECS) {
            series.pop_front();
        }
    }

    /// A member who left gets no new samples, so their old ones would otherwise stay for good.
    pub fn prune(&mut self, now: f64) {
        self.series.retain(|_, series| {
            while series.front().is_some_and(|s| now - s.at > KEEP_SECS) {
                series.pop_front();
            }
            !series.is_empty()
        });
        while self.marks.front().is_some_and(|(t, _)| now - t > KEEP_SECS) {
            self.marks.pop_front();
        }
    }

    pub fn mark(&mut self, mark: Mark) {
        self.mark_at(now(), mark);
    }

    pub fn mark_at(&mut self, at: f64, mark: Mark) {
        if self.marks.back().is_some_and(|(_, last)| *last == mark) {
            return;
        }
        self.marks.push_back((at, mark));
        while self.marks.front().is_some_and(|(t, _)| at - t > KEEP_SECS) {
            self.marks.pop_front();
        }
    }

    pub fn series(&self, member: u64) -> Option<&VecDeque<Sample>> {
        self.series.get(&member)
    }

    pub fn marks(&self) -> impl Iterator<Item = &(f64, Mark)> {
        self.marks.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(t: f64) -> Sample {
        Sample { at: t, ping_ms: 20, loss_up: None, loss_down: None, up_bps: None, down_bps: None }
    }

    #[test]
    fn coarse_unless_inspecting_and_an_hour_at_most() {
        let mut h = History::default();
        for t in 0..FIRST_KEPT {
            h.record(1, at(t as f64), false);
        }
        assert_eq!(h.series(1).unwrap().len(), FIRST_KEPT, "the first ones are all kept");
        h.record(1, at(FIRST_KEPT as f64 + 0.5), false);
        assert_eq!(h.series(1).unwrap().len(), FIRST_KEPT, "then one inside the coarse step is dropped");
        h.record(1, at(FIRST_KEPT as f64 + 1.0), true);
        assert_eq!(h.series(1).unwrap().len(), FIRST_KEPT + 1, "kept while the window is open");
        h.record(1, at(4000.0), false);
        assert_eq!(h.series(1).unwrap().len(), 1, "older than an hour goes");
    }

    #[test]
    fn a_member_who_left_is_pruned_after_an_hour() {
        let mut h = History::default();
        h.record(1, at(0.0), true);
        h.record(1, at(100.0), true);
        h.record(2, at(3000.0), true);
        h.prune(3650.0);
        assert_eq!(h.series(1).unwrap().len(), 1, "only the sample inside the hour stays");
        h.prune(3800.0);
        assert!(h.series(1).is_none(), "an emptied series goes");
        assert_eq!(h.series(2).unwrap().len(), 1);
    }

    #[test]
    fn a_mark_is_not_repeated() {
        let mut h = History::default();
        h.mark(Mark::Joined);
        h.mark(Mark::Joined);
        h.mark(Mark::Left);
        assert_eq!(h.marks().count(), 2);
    }
}
