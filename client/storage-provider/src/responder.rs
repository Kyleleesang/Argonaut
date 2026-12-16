//! D.9 `responder.rs`: the epoch-driven challenge-response loop. For every
//! shard this daemon holds, tracks the proofs owed for epochs `e-1` and `e`
//! (the only epochs `submit_proof` accepts), submits them, and retries until
//! the window closes. Also handles `activate_shard` for freshly accepted
//! assignments once their activation window opens, and periodically pulls
//! vested pay with `claim_earnings`.
//!
//! S-9: the loop never exits on a transient error. Every pass has its own
//! error handling with backoff and a reconnect, each `(deal, shard, epoch)`
//! proof is driven by `retry::RetryTracker` until its window closes, and a
//! periodic claim pass collects earnings.
//!
//! Polls `finalized_head()` on an interval rather than using
//! `chain-client`'s `subscribe::finalized_heads` -- the daemon only needs to
//! notice epoch *boundaries* (granularity of `EpochDuration` blocks, not
//! every block), so a plain poll avoids the subscription stream's borrowed
//! lifetime on the underlying `WsClient` for no behavioral gain here. The
//! subscription capability stays available in chain-client for a caller that
//! genuinely needs per-block reactivity (e.g. a future block-height UI).

use crate::blobs::BlobStore;
use crate::chain::ChainHandle;
use crate::retry::{backoff, ProofKey, RetryPolicy, RetryTracker};
use argonaut_chain_client::extrinsic::SignMode;
use argonaut_primitives_storage::{challenged_chunk, is_selected, DealId, EpochIndex, ShardIndex};
use argonaut_runtime::AccountId;
use rand_core::OsRng;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A shard this daemon is (or is trying to become) responsible for. Held
/// assignments are configured, not auto-discovered -- see the module doc in
/// `main.rs` for why D3's scope stops short of full deal-negotiation
/// automation (that's D4/the client-side wizard's job, spec §7.2).
#[derive(Clone, Debug)]
pub struct HeldAssignment {
    pub deal_id: DealId,
    pub shard_idx: ShardIndex,
}

pub struct Responder {
    pub chain: Arc<ChainHandle>,
    pub blobs: Arc<dyn BlobStore>,
    pub held: Vec<HeldAssignment>,
    pub signer_account: AccountId,
    pub signing_key: Vec<u8>,
    pub epoch_duration_blocks: u64,
    pub poll_interval: Duration,
    pub retry: RetryPolicy,
}

/// Result of one attempt at one `(deal, shard, epoch)` proof.
#[derive(Debug, PartialEq, Eq)]
enum Attempt {
    /// `ProofRecord` already holds the proof.
    Proven,
    /// No proof owed (not challenged, not ours, faulted, past deal end).
    NotRequired,
    /// A submission was accepted by the pool.
    Submitted,
    /// Not possible yet (beacon missing, shard not yet activated): retry.
    NotYet,
}

/// Highest epoch (inclusive) a shard may be paid through. Mirrors
/// `pallet_storage_deals::Pallet::vesting_upper` exactly.
pub fn claimable_upper(
    current: EpochIndex,
    end_epoch: EpochIndex,
    lost_epoch: Option<EpochIndex>,
    faulted: bool,
    fault_epoch: EpochIndex,
) -> EpochIndex {
    let mut upper = current.saturating_sub(1).min(end_epoch);
    // A `Lost` deal stops vesting at `lost_epoch - 1` (no challenges possible after).
    if let Some(lost) = lost_epoch.filter(|l| *l > 0) {
        upper = upper.min(lost.saturating_sub(1));
    }
    if faulted {
        upper = upper.min(fault_epoch.saturating_sub(1));
    }
    upper
}

impl Responder {
    /// Registry-mode is always used here: by the time a provider has an
    /// assignment at all it must already be registered (accept_shard's
    /// `Providers::is_active` check), and registration itself is a one-time
    /// bootstrap-mode call the caller makes before constructing a
    /// `Responder` (see `main.rs`).
    fn mode(&self) -> SignMode {
        SignMode::Registry { account: self.signer_account.clone() }
    }

    /// Submit `activate_shard` if the assignment is `Accepted` and its
    /// activation beacon exists. `Ok(true)` iff an extrinsic was submitted.
    async fn try_activate(&self, h: &HeldAssignment) -> anyhow::Result<bool> {
        let Some(assignment) = self.chain.assignment(h.deal_id, h.shard_idx).await? else {
            return Ok(false);
        };
        if assignment.state != pallet_storage_deals::ShardState::Accepted {
            return Ok(false); // already activated, or not ours to activate
        }
        let Some(deal) = self.chain.deal(h.deal_id).await? else { return Ok(false) };
        let shard = deal
            .params
            .shards
            .get(h.shard_idx as usize)
            .ok_or_else(|| anyhow::anyhow!("shard_idx {} out of range for deal {}", h.shard_idx, h.deal_id))?;
        // Activation is keyed to accepted_epoch+1's beacon (D.5.3) -- the
        // deals pallet computes the chunk itself from the same beacon; the
        // daemon must match exactly, so it reads the same beacon storage.
        let activation_epoch = assignment.accepted_epoch.saturating_add(1);
        let Some(beacon) = self.chain.beacon(activation_epoch).await? else { return Ok(false) };
        let chunk = argonaut_primitives_storage::activation_chunk(&beacon, h.deal_id, h.shard_idx, shard.size);
        let slice = self.blobs.bao_slice(&shard.root, chunk).await?;

        let mut rng = OsRng;
        self.chain
            .activate_shard(h.deal_id, h.shard_idx, slice, self.mode(), &self.signing_key, &self.signer_account, &mut rng)
            .await?;
        log::info!("activated shard: deal={} shard={}", h.deal_id, h.shard_idx);
        Ok(true)
    }

    async fn attempt_proof(&self, key: ProofKey) -> anyhow::Result<Attempt> {
        let ProofKey { deal_id, shard_idx, epoch } = key;
        if self.chain.proof_recorded(deal_id, shard_idx, epoch).await? {
            return Ok(Attempt::Proven);
        }
        let Some(beacon) = self.chain.beacon(epoch).await? else {
            return Ok(Attempt::NotYet);
        };
        let Some(assignment) = self.chain.assignment(deal_id, shard_idx).await? else {
            return Ok(Attempt::NotRequired);
        };
        if assignment.provider != self.signer_account {
            return Ok(Attempt::NotRequired);
        }
        match assignment.state {
            pallet_storage_deals::ShardState::Activated => {}
            pallet_storage_deals::ShardState::Accepted => return Ok(Attempt::NotYet),
            _ => return Ok(Attempt::NotRequired),
        }
        let Some(deal) = self.chain.deal(deal_id).await? else { return Ok(Attempt::NotRequired) };
        if deal.end_epoch != 0 && epoch > deal.end_epoch {
            return Ok(Attempt::NotRequired);
        }
        if !is_selected(&beacon, deal_id, shard_idx, deal.params.challenge_rate_ppm) {
            return Ok(Attempt::NotRequired);
        }
        let shard = deal
            .params
            .shards
            .get(shard_idx as usize)
            .ok_or_else(|| anyhow::anyhow!("shard_idx {shard_idx} out of range for deal {deal_id}"))?;
        let chunk = challenged_chunk(&beacon, deal_id, shard_idx, shard.size);
        let slice = self.blobs.bao_slice(&shard.root, chunk).await?;

        let mut rng = OsRng;
        self.chain
            .submit_proof(
                deal_id,
                shard_idx,
                epoch,
                slice,
                self.mode(),
                &self.signing_key,
                &self.signer_account,
                &mut rng,
            )
            .await?;
        log::info!("submitted proof: deal={deal_id} shard={shard_idx} epoch={epoch}");
        Ok(Attempt::Submitted)
    }

    /// Collect vested earnings for every held shard that has some. Gated by
    /// `claim_next` (seconds) so a persistent failure doesn't hammer the node.
    async fn claim_pass(
        &self,
        now: u64,
        current: EpochIndex,
        claim_next: &mut HashMap<(DealId, ShardIndex), u64>,
    ) {
        for h in &self.held {
            let k = (h.deal_id, h.shard_idx);
            if claim_next.get(&k).is_some_and(|t| *t > now) {
                continue;
            }
            match self.try_claim(h, current).await {
                Ok(true) => {
                    claim_next.insert(k, now.saturating_add(self.retry.confirm_after));
                }
                Ok(false) => {
                    claim_next.insert(k, now.saturating_add(self.poll_interval.as_secs().max(1) * 6));
                }
                Err(e) => {
                    log::warn!("claim_earnings({}, {}) failed: {e:#}", h.deal_id, h.shard_idx);
                    claim_next.insert(k, now.saturating_add(self.retry.max_backoff));
                }
            }
        }
    }

    async fn try_claim(&self, h: &HeldAssignment, current: EpochIndex) -> anyhow::Result<bool> {
        let Some(a) = self.chain.assignment(h.deal_id, h.shard_idx).await? else { return Ok(false) };
        if a.provider != self.signer_account {
            return Ok(false);
        }
        let faulted = match a.state {
            pallet_storage_deals::ShardState::Activated => false,
            pallet_storage_deals::ShardState::Faulted => true,
            _ => return Ok(false),
        };
        let Some(deal) = self.chain.deal(h.deal_id).await? else { return Ok(false) };
        let lost_epoch = (deal.state == pallet_storage_deals::DealState::Lost).then_some(deal.lost_epoch);
        let upper = claimable_upper(current, deal.end_epoch, lost_epoch, faulted, a.fault_epoch);
        if upper <= a.claimed_through {
            return Ok(false);
        }
        let mut rng = OsRng;
        self.chain
            .claim_earnings(h.deal_id, h.shard_idx, self.mode(), &self.signing_key, &self.signer_account, &mut rng)
            .await?;
        log::info!(
            "claimed earnings: deal={} shard={} through epoch {upper} (was {})",
            h.deal_id,
            h.shard_idx,
            a.claimed_through
        );
        Ok(true)
    }

    /// One pass of the loop. Per-shard/per-epoch errors are recorded in the
    /// retry tracker (never propagated); only a failure to learn the current
    /// epoch -- which makes every other step meaningless -- is returned, for
    /// `run_forever` to back off and reconnect.
    async fn tick(
        &self,
        now: u64,
        tracker: &mut RetryTracker,
        activation_next: &mut HashMap<(DealId, ShardIndex), u64>,
        claim_next: &mut HashMap<(DealId, ShardIndex), u64>,
    ) -> anyhow::Result<()> {
        let current = self.chain.current_epoch(self.epoch_duration_blocks).await?;

        for h in &self.held {
            let k = (h.deal_id, h.shard_idx);
            if activation_next.get(&k).is_some_and(|t| *t > now) {
                continue;
            }
            match self.try_activate(h).await {
                Ok(true) => {
                    activation_next.insert(k, now.saturating_add(self.retry.confirm_after));
                }
                Ok(false) => {}
                Err(e) => {
                    log::warn!("activate_shard({}, {}) failed: {e:#}", h.deal_id, h.shard_idx);
                    activation_next.insert(k, now.saturating_add(self.retry.base_backoff));
                }
            }
        }

        for epoch in current.saturating_sub(1)..=current {
            for h in &self.held {
                tracker.ensure(ProofKey { deal_id: h.deal_id, shard_idx: h.shard_idx, epoch }, now);
            }
        }
        for k in tracker.expire(current) {
            log::warn!(
                "proof window closed without a confirmed proof: deal={} shard={} epoch={} (may be a miss)",
                k.deal_id,
                k.shard_idx,
                k.epoch
            );
        }
        for k in tracker.due(now, current) {
            match self.attempt_proof(k).await {
                Ok(Attempt::Proven) => tracker.on_proven(k),
                Ok(Attempt::NotRequired) => tracker.on_not_required(k),
                Ok(Attempt::Submitted) => tracker.on_submitted(k, now),
                Ok(Attempt::NotYet) => tracker.on_failure(k, now),
                Err(e) => {
                    log::warn!(
                        "proof attempt failed (deal={} shard={} epoch={}): {e:#}",
                        k.deal_id,
                        k.shard_idx,
                        k.epoch
                    );
                    tracker.on_failure(k, now);
                }
            }
        }
        tracker.gc(current);

        self.claim_pass(now, current, claim_next).await;
        Ok(())
    }

    /// Run forever. Never returns on an RPC error: a failed pass backs off
    /// (exponentially, capped) and reconnects the websocket if it died. A
    /// crash-and-restart simply re-derives obligations from chain state
    /// (`ProofRecord` is the source of truth for "already proven").
    pub async fn run_forever(&self) -> anyhow::Result<()> {
        let started = Instant::now();
        let mut tracker = RetryTracker::new(self.retry);
        let mut activation_next: HashMap<(DealId, ShardIndex), u64> = HashMap::new();
        let mut claim_next: HashMap<(DealId, ShardIndex), u64> = HashMap::new();
        let mut consecutive_errors: u32 = 0;
        loop {
            if let Err(e) = self.chain.ensure_connected().await {
                log::warn!("reconnect failed: {e:#}");
            }
            let now = started.elapsed().as_secs();
            let delay = match self.tick(now, &mut tracker, &mut activation_next, &mut claim_next).await {
                Ok(()) => {
                    consecutive_errors = 0;
                    self.poll_interval
                }
                Err(e) => {
                    consecutive_errors = consecutive_errors.saturating_add(1);
                    log::warn!("responder pass failed ({consecutive_errors} in a row): {e:#}");
                    Duration::from_secs(backoff(&self.retry, consecutive_errors).max(1))
                }
            };
            tokio::time::sleep(delay).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claimable_upper_matches_the_pallet_vesting_rule() {
        // Normal: paid through the previous epoch, capped at deal end.
        assert_eq!(claimable_upper(10, 100, None, false, 0), 9);
        assert_eq!(claimable_upper(200, 100, None, false, 0), 100);
        // Faulted: cut off before the fault epoch.
        assert_eq!(claimable_upper(50, 100, None, true, 20), 19);
        // Lost deal: cut off before the lost epoch.
        assert_eq!(claimable_upper(50, 100, Some(30), false, 0), 29);
        assert_eq!(claimable_upper(50, 100, Some(0), false, 0), 49);
        // Epoch 0 / not-yet-active deal: nothing to claim.
        assert_eq!(claimable_upper(0, 0, None, false, 0), 0);
        assert_eq!(claimable_upper(5, 0, None, false, 0), 0);
    }
}
