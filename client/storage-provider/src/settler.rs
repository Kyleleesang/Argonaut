//! S-6: periodic settlement. Retrieval revenue only exists once the freshest
//! voucher of each channel is swept on-chain with `payment-channels::settle`;
//! this loop reads the persisted best voucher per channel (`vouchers.rs`),
//! compares it with the channel's on-chain `claimed`, and submits `settle`
//! when there is something to collect.
//!
//! `settle` pays `min(cumulative, deposit) - claimed`, works after `expiry` and
//! through the close grace period (until the channel is removed), and advances
//! `claimed` only by what was actually paid, so the same voucher is re-sent
//! until `claimed` catches up. The payer closes via `initiate_close` +
//! `finalize_close`; the payee never needs to `close` (it would only refund the
//! payer early), so this loop has no close step.
//!
//! Backoff: this loop only submits, it never sees the dispatch result, so a
//! settle that fails on-chain (e.g. `NothingPaid`: payer reserve short) shows
//! up only as `claimed` not moving. Once `claimed` has stayed put for
//! `resubmit_after` seconds since our first unconfirmed submission, the channel
//! is *stalled*: further submissions (even for a higher voucher) are spaced
//! `resubmit_after * 2^stalls`, capped at [`MAX_BACKOFF_SECS`], so a stuck
//! channel can't drain fees once per pass. Any advance of `claimed` resets it.

use crate::chain::ChainHandle;
use crate::vouchers::VoucherStore;
use argonaut_chain_client::extrinsic::SignMode;
use argonaut_primitives_storage::ChannelId;
use argonaut_runtime::AccountId;
use rand_core::OsRng;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Settler {
    pub chain: Arc<ChainHandle>,
    pub vouchers: Arc<VoucherStore>,
    pub signer_account: AccountId,
    pub signing_key: Vec<u8>,
    pub interval: Duration,
    /// Seconds to wait before resubmitting the same cumulative amount
    /// (a pool-accepted `settle` may take a few blocks to be included).
    pub resubmit_after: u64,
}

/// Upper bound on the backoff between submissions for a stalled channel.
pub const MAX_BACKOFF_SECS: u64 = 3_600;

/// This process's submission history for one channel since its on-chain
/// `claimed` last advanced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubmitState {
    /// On-chain `claimed` when this run of submissions started.
    pub claimed_seen: u128,
    /// Time of the first submission since `claimed` last advanced.
    pub pending_since: u64,
    pub last_cumulative: u128,
    pub last_at: u64,
    /// Submissions made while stalled (drives the exponential backoff).
    pub stalls: u32,
}

impl SubmitState {
    fn is_stalled(&self, now: u64, resubmit_after: u64) -> bool {
        now >= self.pending_since.saturating_add(resubmit_after)
    }
}

/// Wait between submissions after `stalls` stalled attempts.
pub fn backoff_secs(resubmit_after: u64, stalls: u32) -> u64 {
    resubmit_after
        .saturating_mul(1u64 << stalls.min(32))
        .min(MAX_BACKOFF_SECS.max(resubmit_after))
}

/// Pure decision: is there anything worth settling now?
pub fn should_settle(
    best_cumulative: u128,
    claimed: u128,
    deposit: u128,
    state: Option<SubmitState>,
    now: u64,
    resubmit_after: u64,
) -> bool {
    // The pallet pays min(cumulative, deposit) - claimed; skip when that is zero
    // (`NothingToSettle` / `BadVoucher`) rather than pay a fee for a failing tx.
    if best_cumulative <= claimed || best_cumulative.min(deposit) <= claimed {
        return false;
    }
    let Some(s) = state else { return true };
    if claimed > s.claimed_seen {
        return true; // progress since our last run of submissions: start fresh
    }
    if !s.is_stalled(now, resubmit_after) {
        // Still waiting for inclusion: only a higher voucher goes out now.
        return best_cumulative > s.last_cumulative;
    }
    now >= s.last_at.saturating_add(backoff_secs(resubmit_after, s.stalls))
}

/// State after submitting `cumulative` at `now` with on-chain `claimed`.
pub fn record_submit(
    prev: Option<SubmitState>,
    claimed: u128,
    cumulative: u128,
    now: u64,
    resubmit_after: u64,
) -> SubmitState {
    match prev {
        Some(s) if claimed <= s.claimed_seen => SubmitState {
            last_cumulative: cumulative,
            last_at: now,
            stalls: if s.is_stalled(now, resubmit_after) { s.stalls.saturating_add(1) } else { s.stalls },
            ..s
        },
        _ => SubmitState {
            claimed_seen: claimed,
            pending_since: now,
            last_cumulative: cumulative,
            last_at: now,
            stalls: 0,
        },
    }
}

impl Settler {
    async fn settle_pass(&self, now: u64, submitted: &mut HashMap<ChannelId, SubmitState>) -> anyhow::Result<()> {
        for sv in self.vouchers.all() {
            let id = sv.voucher.channel_id;
            let Some(ch) = self.chain.channel(id).await? else { continue };
            if ch.to != self.signer_account {
                continue;
            }
            let prev = submitted.get(&id).copied();
            if !should_settle(sv.voucher.cumulative, ch.claimed, ch.deposit, prev, now, self.resubmit_after)
            {
                continue;
            }
            if let Some(s) = prev.filter(|s| ch.claimed <= s.claimed_seen && s.is_stalled(now, self.resubmit_after)) {
                log::warn!(
                    "channel {id}: claimed={} has not advanced for {}s of settle attempts \
                     (likely NothingPaid: payer reserve short of what is owed); \
                     retrying, next wait {}s",
                    ch.claimed,
                    now.saturating_sub(s.pending_since),
                    backoff_secs(self.resubmit_after, s.stalls.saturating_add(1)),
                );
            }
            // The payer's key is resolved from the registry by the pallet
            // (`pk: None`); a payer with no registered key can't be settled
            // without an inline key we don't have.
            if self.chain.falcon_key(&ch.from).await?.is_none() {
                log::warn!("channel {id}: payer has no registered Falcon key, cannot settle");
                continue;
            }
            let mut rng = OsRng;
            let hash = self
                .chain
                .settle_channel(
                    id,
                    sv.voucher.clone(),
                    sv.sig.clone(),
                    None,
                    SignMode::Registry { account: self.signer_account.clone() },
                    &self.signing_key,
                    &self.signer_account,
                    &mut rng,
                )
                .await?;
            submitted.insert(
                id,
                record_submit(prev, ch.claimed, sv.voucher.cumulative, now, self.resubmit_after),
            );
            log::info!("settle submitted: channel={id} cumulative={} claimed={} tx={hash:?}", sv.voucher.cumulative, ch.claimed);
        }
        Ok(())
    }

    /// Run forever; a failed pass is logged and retried next interval after a
    /// reconnect attempt.
    pub async fn run_forever(&self) {
        let started = Instant::now();
        let mut submitted: HashMap<ChannelId, SubmitState> = HashMap::new();
        loop {
            if let Err(e) = self.chain.ensure_connected().await {
                log::warn!("settler reconnect failed: {e:#}");
            }
            let now = started.elapsed().as_secs();
            if let Err(e) = self.settle_pass(now, &mut submitted).await {
                log::warn!("settle pass failed: {e:#}");
            }
            tokio::time::sleep(self.interval).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_to_settle_when_claimed_already_covers_it() {
        assert!(!should_settle(100, 100, 1_000, None, 0, 60));
        assert!(!should_settle(90, 100, 1_000, None, 0, 60));
    }

    #[test]
    fn settles_when_voucher_exceeds_claimed() {
        assert!(should_settle(150, 100, 1_000, None, 0, 60));
    }

    #[test]
    fn voucher_above_deposit_settles_the_remaining_deposit() {
        assert!(should_settle(1_001, 0, 1_000, None, 0, 60));
        assert!(should_settle(5_000, 900, 1_000, None, 0, 60));
        assert!(should_settle(1_000, 0, 1_000, None, 0, 60));
    }

    #[test]
    fn nothing_to_settle_once_the_deposit_is_fully_paid() {
        assert!(!should_settle(5_000, 1_000, 1_000, None, 0, 60));
    }

    /// One submission of `cum` at `at` while on-chain claimed was 100.
    fn sent(cum: u128, at: u64) -> Option<SubmitState> {
        Some(record_submit(None, 100, cum, at, 60))
    }

    #[test]
    fn does_not_resubmit_same_amount_until_the_wait_elapses() {
        assert!(!should_settle(150, 100, 1_000, sent(150, 10), 20, 60));
        assert!(should_settle(150, 100, 1_000, sent(150, 10), 70, 60));
    }

    #[test]
    fn a_higher_voucher_is_submitted_immediately() {
        assert!(should_settle(200, 100, 1_000, sent(150, 10), 20, 60));
    }

    #[test]
    fn progress_on_chain_resets_the_state() {
        // claimed moved 100 -> 150 since we submitted: a new voucher goes out at once.
        assert!(should_settle(300, 150, 1_000, sent(150, 10), 11, 60));
        let s = record_submit(sent(150, 10), 150, 300, 11, 60);
        assert_eq!((s.claimed_seen, s.pending_since, s.stalls), (150, 11, 0));
    }

    #[test]
    fn stalled_channel_backs_off_exponentially_even_for_higher_vouchers() {
        // First submit at t=0; claimed never moves.
        let s0 = record_submit(None, 100, 150, 0, 60);
        // t=60: stalled, first retry allowed (backoff 60 << 0 = 60).
        assert!(should_settle(150, 100, 1_000, Some(s0), 60, 60));
        let s1 = record_submit(Some(s0), 100, 150, 60, 60);
        assert_eq!(s1.stalls, 1);
        // A higher voucher no longer bypasses the wait once stalled.
        assert!(!should_settle(400, 100, 1_000, Some(s1), 100, 60));
        // Next wait is 120s.
        assert!(!should_settle(400, 100, 1_000, Some(s1), 179, 60));
        assert!(should_settle(400, 100, 1_000, Some(s1), 180, 60));
        let s2 = record_submit(Some(s1), 100, 400, 180, 60);
        assert_eq!(s2.stalls, 2);
        assert!(!should_settle(400, 100, 1_000, Some(s2), 419, 60));
        assert!(should_settle(400, 100, 1_000, Some(s2), 420, 60));
    }

    #[test]
    fn backoff_is_capped() {
        assert_eq!(backoff_secs(60, 0), 60);
        assert_eq!(backoff_secs(60, 3), 480);
        assert_eq!(backoff_secs(60, 10), MAX_BACKOFF_SECS);
        assert_eq!(backoff_secs(60, 200), MAX_BACKOFF_SECS);
        // A resubmit interval above the cap is never shortened.
        assert_eq!(backoff_secs(7_200, 0), 7_200);
    }

    #[test]
    fn early_higher_vouchers_before_stall_do_not_count_as_stalls() {
        let s0 = record_submit(None, 100, 150, 0, 60);
        let s1 = record_submit(Some(s0), 100, 200, 20, 60);
        assert_eq!((s1.stalls, s1.pending_since, s1.last_cumulative), (0, 0, 200));
    }
}
