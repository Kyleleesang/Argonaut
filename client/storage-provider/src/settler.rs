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

/// Pure decision: is there anything worth settling now?
/// `last_submitted` is `(cumulative, time)` of this process's previous
/// submission for the channel.
pub fn should_settle(
    best_cumulative: u128,
    claimed: u128,
    deposit: u128,
    last_submitted: Option<(u128, u64)>,
    now: u64,
    resubmit_after: u64,
) -> bool {
    // The pallet pays min(cumulative, deposit) - claimed; skip when that is zero
    // (`NothingToSettle` / `BadVoucher`) rather than pay a fee for a failing tx.
    if best_cumulative <= claimed || best_cumulative.min(deposit) <= claimed {
        return false;
    }
    match last_submitted {
        Some((c, at)) if c >= best_cumulative && now < at.saturating_add(resubmit_after) => false,
        _ => true,
    }
}

impl Settler {
    async fn settle_pass(&self, now: u64, submitted: &mut HashMap<ChannelId, (u128, u64)>) -> anyhow::Result<()> {
        for sv in self.vouchers.all() {
            let id = sv.voucher.channel_id;
            let Some(ch) = self.chain.channel(id).await? else { continue };
            if ch.to != self.signer_account {
                continue;
            }
            if !should_settle(sv.voucher.cumulative, ch.claimed, ch.deposit, submitted.get(&id).copied(), now, self.resubmit_after)
            {
                continue;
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
            submitted.insert(id, (sv.voucher.cumulative, now));
            log::info!("settle submitted: channel={id} cumulative={} claimed={} tx={hash:?}", sv.voucher.cumulative, ch.claimed);
        }
        Ok(())
    }

    /// Run forever; a failed pass is logged and retried next interval after a
    /// reconnect attempt.
    pub async fn run_forever(&self) {
        let started = Instant::now();
        let mut submitted: HashMap<ChannelId, (u128, u64)> = HashMap::new();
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

    #[test]
    fn does_not_resubmit_same_amount_until_the_wait_elapses() {
        assert!(!should_settle(150, 100, 1_000, Some((150, 10)), 20, 60));
        assert!(should_settle(150, 100, 1_000, Some((150, 10)), 70, 60));
    }

    #[test]
    fn a_higher_voucher_is_submitted_immediately() {
        assert!(should_settle(200, 100, 1_000, Some((150, 10)), 20, 60));
    }
}
