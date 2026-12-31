use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

/// How long consecutive output deltas for a running tool are gathered before resending it.
pub const OUTPUT_BEAT: Duration = Duration::from_millis(50);

struct Slot {
    sent: Instant,
    due: Option<Instant>,
}

/// Coalesces repeated output updates per tool call: the first piece goes at once, later pieces
/// wait until `beat` after the last send, and finishing reports any unsent tail.
pub struct OutputBeat<K> {
    beat: Duration,
    slots: HashMap<K, Slot>,
}

impl<K: Eq + Hash + Clone> Default for OutputBeat<K> {
    fn default() -> Self {
        Self::new(OUTPUT_BEAT)
    }
}

impl<K: Eq + Hash + Clone> OutputBeat<K> {
    pub fn new(beat: Duration) -> Self {
        Self {
            beat,
            slots: HashMap::new(),
        }
    }

    /// Records a piece of output at `now`; returns true when the caller should send at once.
    pub fn push(&mut self, key: K, now: Instant) -> bool {
        match self.slots.get_mut(&key) {
            Some(slot) if now.saturating_duration_since(slot.sent) < self.beat => {
                slot.due.get_or_insert(slot.sent + self.beat);
                false
            }
            Some(slot) => {
                slot.sent = now;
                slot.due = None;
                true
            }
            None => {
                self.slots.insert(
                    key,
                    Slot {
                        sent: now,
                        due: None,
                    },
                );
                true
            }
        }
    }

    /// Earliest instant a buffered key becomes due to send.
    pub fn next_due(&self) -> Option<Instant> {
        self.slots.values().filter_map(|s| s.due).min()
    }

    /// Keys whose beat has elapsed by `now`, marking each as sent now.
    pub fn take_due(&mut self, now: Instant) -> Vec<K> {
        let mut ready = Vec::new();
        for (key, slot) in &mut self.slots {
            if slot.due.is_some_and(|at| at <= now) {
                slot.sent = now;
                slot.due = None;
                ready.push(key.clone());
            }
        }
        ready
    }

    /// Marks `key` sent at `now` and reports whether it had buffered output.
    pub fn flush<Q>(&mut self, key: &Q, now: Instant) -> bool
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        let Some(slot) = self.slots.get_mut(key) else {
            return false;
        };
        let dirty = slot.due.take().is_some();
        if dirty {
            slot.sent = now;
        }
        dirty
    }

    /// Removes `key` and reports whether it still had buffered output.
    pub fn finish<Q>(&mut self, key: &Q) -> bool
    where
        K: Borrow<Q>,
        Q: Eq + Hash + ?Sized,
    {
        self.slots
            .remove(key)
            .is_some_and(|slot| slot.due.is_some())
    }

    /// Removes entries matching `pred` and returns those that still had buffered output.
    pub fn finish_where(&mut self, mut pred: impl FnMut(&K) -> bool) -> Vec<K> {
        let mut dirty = Vec::new();
        self.slots.retain(|key, slot| {
            if !pred(key) {
                return true;
            }
            if slot.due.is_some() {
                dirty.push(key.clone());
            }
            false
        });
        dirty
    }

    pub fn clear(&mut self) {
        self.slots.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_piece_goes_at_once_bursts_coalesce_and_finish_flushes_tail() {
        let mut beat = OutputBeat::default();
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);

        assert!(beat.push("a", t0));
        assert_eq!(beat.next_due(), None);

        assert!(!beat.push("a", ms(5)));
        assert!(!beat.push("a", ms(20)));
        assert_eq!(beat.next_due(), Some(ms(50)));
        assert!(beat.take_due(ms(49)).is_empty());

        // Another call sends its own first piece immediately without disturbing "a".
        assert!(beat.push("b", ms(10)));
        assert!(!beat.push("b", ms(15)));
        assert_eq!(beat.next_due(), Some(ms(50)));

        assert_eq!(beat.take_due(ms(50)), vec!["a"]);
        assert_eq!(beat.next_due(), Some(ms(60)));
        assert_eq!(beat.take_due(ms(60)), vec!["b"]);
        assert_eq!(beat.next_due(), None);

        // A piece arriving after a full beat goes immediately.
        assert!(beat.push("a", ms(100)));
        assert!(!beat.push("a", ms(110)));
        assert!(beat.finish(&"a"));
        assert!(!beat.finish(&"a"));
        assert_eq!(beat.next_due(), None);

        assert!(beat.push("b", ms(120)));
        assert!(!beat.finish(&"b"));
    }

    #[test]
    fn flush_and_finish_where_report_only_buffered_entries() {
        let mut beat = OutputBeat::new(Duration::from_millis(50));
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);

        assert!(beat.push(("s1", "c1"), t0));
        assert!(!beat.push(("s1", "c1"), ms(10)));
        assert!(beat.push(("s1", "c2"), t0));
        assert!(beat.push(("s2", "c1"), t0));
        assert!(!beat.push(("s2", "c1"), ms(10)));

        assert!(beat.flush(&("s1", "c1"), ms(20)));
        assert!(!beat.flush(&("s1", "c1"), ms(25)));
        assert!(!beat.push(("s1", "c1"), ms(30)));
        assert_eq!(beat.next_due(), Some(ms(50)));

        let mut dirty = beat.finish_where(|(s, _)| *s == "s1");
        dirty.sort();
        assert_eq!(dirty, vec![("s1", "c1")]);
        assert_eq!(beat.take_due(ms(50)), vec![("s2", "c1")]);
    }
}
