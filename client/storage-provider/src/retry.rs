//! S-9: the pure retry state machine behind the responder's proof loop. One
//! entry per `(deal, shard, epoch)`; the responder asks which entries are due,
//! tries them, and reports the outcome back here. No I/O, no clock of its own
//! (callers pass `now` in seconds), so every transition is unit-testable.
//!
//! Why a state machine and not "submit once per epoch": `submit_proof` is only
//! accepted for `epoch in {current-1, current}` (storage-proofs D.6.3), and
//! its dispatch errors surface at inclusion, not at `author_submitExtrinsic`.
//! A pool-accepted extrinsic may still be dropped or fail, so a `Submitted`
//! entry is re-checked against `ProofRecord` after `confirm_after` seconds and
//! resubmitted if it never landed -- until the window closes.

use argonaut_primitives_storage::{DealId, EpochIndex, ShardIndex};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProofKey {
    pub deal_id: DealId,
    pub shard_idx: ShardIndex,
    pub epoch: EpochIndex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Nothing submitted yet, or the last attempt failed.
    Todo,
    /// A submission was accepted by the pool; confirm via `ProofRecord`.
    Submitted,
    /// `ProofRecord` shows the proof on-chain.
    Done,
    /// The shard-epoch was not challenged / shard not activated: no proof owed.
    NotRequired,
    /// The window closed while still `Todo`/`Submitted`: a likely miss.
    Expired,
}

impl Phase {
    fn is_open(self) -> bool {
        matches!(self, Phase::Todo | Phase::Submitted)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    /// First retry delay after a failure, seconds.
    pub base_backoff: u64,
    /// Cap on the retry delay, seconds.
    pub max_backoff: u64,
    /// How long to wait after a pool-accepted submission before checking
    /// `ProofRecord` (and resubmitting if absent), seconds.
    pub confirm_after: u64,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self { base_backoff: 2, max_backoff: 60, confirm_after: 30 }
    }
}

/// Exponential backoff: `base * 2^(attempts-1)`, capped at `max`.
pub fn backoff(policy: &RetryPolicy, attempts: u32) -> u64 {
    let shift = attempts.saturating_sub(1).min(20);
    policy.base_backoff.saturating_mul(1u64 << shift).min(policy.max_backoff)
}

/// Whether `submit_proof` for `epoch` is still acceptable at `current`
/// (`EpochOutOfWindow` otherwise).
pub fn window_open(epoch: EpochIndex, current: EpochIndex) -> bool {
    epoch <= current && current <= epoch.saturating_add(1)
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    pub phase: Phase,
    pub attempts: u32,
    pub next_at: u64,
}

pub struct RetryTracker {
    policy: RetryPolicy,
    entries: HashMap<ProofKey, Entry>,
}

impl RetryTracker {
    pub fn new(policy: RetryPolicy) -> Self {
        Self { policy, entries: HashMap::new() }
    }

    pub fn get(&self, key: &ProofKey) -> Option<&Entry> {
        self.entries.get(key)
    }

    /// Start tracking `key` (due immediately) if it isn't tracked already.
    pub fn ensure(&mut self, key: ProofKey, now: u64) {
        self.entries.entry(key).or_insert(Entry { phase: Phase::Todo, attempts: 0, next_at: now });
    }

    /// Open entries whose retry time has come and whose window is still open
    /// at `current`, in a deterministic order.
    pub fn due(&self, now: u64, current: EpochIndex) -> Vec<ProofKey> {
        let mut out: Vec<ProofKey> = self
            .entries
            .iter()
            .filter(|(k, e)| e.phase.is_open() && e.next_at <= now && window_open(k.epoch, current))
            .map(|(k, _)| *k)
            .collect();
        out.sort();
        out
    }

    /// An attempt failed (RPC error, beacon not yet available, ...): back off.
    pub fn on_failure(&mut self, key: ProofKey, now: u64) {
        if let Some(e) = self.entries.get_mut(&key) {
            if e.phase.is_open() {
                e.attempts = e.attempts.saturating_add(1);
                e.phase = Phase::Todo;
                e.next_at = now.saturating_add(backoff(&self.policy, e.attempts));
            }
        }
    }

    /// The pool accepted a submission: re-check after `confirm_after`.
    pub fn on_submitted(&mut self, key: ProofKey, now: u64) {
        if let Some(e) = self.entries.get_mut(&key) {
            if e.phase.is_open() {
                e.attempts = e.attempts.saturating_add(1);
                e.phase = Phase::Submitted;
                e.next_at = now.saturating_add(self.policy.confirm_after);
            }
        }
    }

    pub fn on_proven(&mut self, key: ProofKey) {
        self.set_terminal(key, Phase::Done);
    }

    pub fn on_not_required(&mut self, key: ProofKey) {
        self.set_terminal(key, Phase::NotRequired);
    }

    fn set_terminal(&mut self, key: ProofKey, phase: Phase) {
        if let Some(e) = self.entries.get_mut(&key) {
            if e.phase.is_open() {
                e.phase = phase;
            }
        }
    }

    /// Mark every still-open entry whose window has closed at `current` as
    /// `Expired`, returning them (the caller logs these loudly: each is a
    /// proof that may have been missed).
    pub fn expire(&mut self, current: EpochIndex) -> Vec<ProofKey> {
        let mut out = Vec::new();
        for (k, e) in self.entries.iter_mut() {
            if e.phase.is_open() && !window_open(k.epoch, current) {
                e.phase = Phase::Expired;
                out.push(*k);
            }
        }
        out.sort();
        out
    }

    /// Drop terminal entries that are comfortably behind `current`.
    pub fn gc(&mut self, current: EpochIndex) {
        self.entries.retain(|k, e| e.phase.is_open() || k.epoch.saturating_add(4) >= current);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(epoch: EpochIndex) -> ProofKey {
        ProofKey { deal_id: 1, shard_idx: 0, epoch }
    }

    #[test]
    fn backoff_doubles_then_caps() {
        let p = RetryPolicy { base_backoff: 2, max_backoff: 60, confirm_after: 30 };
        assert_eq!(backoff(&p, 1), 2);
        assert_eq!(backoff(&p, 2), 4);
        assert_eq!(backoff(&p, 3), 8);
        assert_eq!(backoff(&p, 6), 60);
        assert_eq!(backoff(&p, 1_000), 60);
    }

    #[test]
    fn window_is_current_and_previous_epoch_only() {
        assert!(window_open(5, 5));
        assert!(window_open(5, 6));
        assert!(!window_open(5, 7));
        assert!(!window_open(6, 5));
    }

    #[test]
    fn new_entry_is_due_immediately() {
        let mut t = RetryTracker::new(RetryPolicy::default());
        t.ensure(key(5), 100);
        assert_eq!(t.due(100, 5), vec![key(5)]);
    }

    #[test]
    fn failure_backs_off_and_keeps_retrying_until_window_closes() {
        let mut t = RetryTracker::new(RetryPolicy { base_backoff: 2, max_backoff: 60, confirm_after: 30 });
        t.ensure(key(5), 0);
        t.on_failure(key(5), 0);
        assert!(t.due(1, 5).is_empty());
        assert_eq!(t.due(2, 5), vec![key(5)]);
        t.on_failure(key(5), 2);
        assert!(t.due(5, 5).is_empty());
        assert_eq!(t.due(6, 6), vec![key(5)]); // still e+1: window open
        // e+2: the window is closed, never due again, and it expires.
        assert!(t.due(1_000, 7).is_empty());
        assert_eq!(t.expire(7), vec![key(5)]);
        assert_eq!(t.get(&key(5)).unwrap().phase, Phase::Expired);
    }

    #[test]
    fn submitted_waits_then_retries_if_not_confirmed() {
        let mut t = RetryTracker::new(RetryPolicy { base_backoff: 2, max_backoff: 60, confirm_after: 30 });
        t.ensure(key(5), 0);
        t.on_submitted(key(5), 0);
        assert!(t.due(29, 5).is_empty());
        assert_eq!(t.due(30, 5), vec![key(5)]);
        assert_eq!(t.get(&key(5)).unwrap().phase, Phase::Submitted);
    }

    #[test]
    fn proven_and_not_required_are_terminal() {
        let mut t = RetryTracker::new(RetryPolicy::default());
        t.ensure(key(5), 0);
        t.ensure(key(6), 0);
        t.on_proven(key(5));
        t.on_not_required(key(6));
        assert!(t.due(1_000, 6).is_empty());
        // A terminal entry is not resurrected by later events or expiry.
        t.on_failure(key(5), 10);
        assert_eq!(t.get(&key(5)).unwrap().phase, Phase::Done);
        assert!(t.expire(100).is_empty());
    }

    #[test]
    fn ensure_does_not_reset_existing_entry() {
        let mut t = RetryTracker::new(RetryPolicy::default());
        t.ensure(key(5), 0);
        t.on_failure(key(5), 0);
        let before = *t.get(&key(5)).unwrap();
        t.ensure(key(5), 50);
        let after = *t.get(&key(5)).unwrap();
        assert_eq!(before.attempts, after.attempts);
        assert_eq!(before.next_at, after.next_at);
    }

    #[test]
    fn gc_drops_old_terminal_entries_but_keeps_open_ones() {
        let mut t = RetryTracker::new(RetryPolicy::default());
        t.ensure(key(1), 0);
        t.on_proven(key(1));
        t.ensure(key(2), 0); // open
        t.gc(20);
        assert!(t.get(&key(1)).is_none());
        assert!(t.get(&key(2)).is_some());
    }
}
