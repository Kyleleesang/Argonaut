//! S-2 (client part): a minimal watchtower. `storage-proofs::report_missed` is
//! permissionless and pays the reporter half of the slash, but nothing ran it.
//! This loop scans every shard assignment on chain, and for each epoch still
//! inside the report window decides -- from finalized chain state only --
//! whether a miss is provable, then reports it.
//!
//! The pallet's `report_missed` preconditions (pallets/storage-proofs, D.6.4),
//! mirrored by [`is_reportable`] so we never pay fees for a report that will
//! fail at dispatch:
//!   - the shard is `Activated` (`proof_context` exists) and `epoch <= end_epoch`
//!   - `current >= epoch + 2`                       (else `TooEarly`)
//!   - `epoch >= current - ReportWindowEpochs`      (else `ReportWindowClosed`)
//!   - `Beacons[epoch]` exists                      (else `BeaconUnavailable`)
//!   - the shard-epoch was selected                 (else `NotSelected`)
//!   - no `ProofRecord` and no `MissRecord` for it  (`WasProven`/`AlreadyReported`)
//!
//! TODO(S-2 pallet change): the miss/slash logic and its window are being
//! reworked by another change; revisit [`is_reportable`] and the
//! `report_missed` call signature once it lands.

use crate::chain::ChainHandle;
use crate::retry::ProofKey;
use argonaut_chain_client::extrinsic::SignMode;
use argonaut_primitives_storage::{is_selected, DealId, EpochIndex, ShardIndex};
use argonaut_runtime::AccountId;
use rand_core::OsRng;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Watchtower {
    pub chain: Arc<ChainHandle>,
    pub reporter_account: AccountId,
    pub signing_key: Vec<u8>,
    /// Public key, used for bootstrap-mode signing if the reporter isn't
    /// registered in the Falcon registry yet.
    pub reporter_pk: Vec<u8>,
    pub epoch_duration_blocks: u64,
    pub report_window_epochs: EpochIndex,
    pub poll_interval: Duration,
    /// Seconds before the same `(deal, shard, epoch)` report is resent.
    pub resubmit_after: u64,
}

/// Inputs to the pure precondition check; see the module doc for the source
/// of each rule.
#[derive(Clone, Copy, Debug)]
pub struct MissFacts {
    pub current: EpochIndex,
    pub epoch: EpochIndex,
    pub end_epoch: EpochIndex,
    pub report_window_epochs: EpochIndex,
    pub selected: bool,
    pub proven: bool,
    pub reported: bool,
}

pub fn is_reportable(f: &MissFacts) -> bool {
    f.epoch <= f.end_epoch
        && f.current >= f.epoch.saturating_add(2)
        && f.epoch >= f.current.saturating_sub(f.report_window_epochs)
        && f.selected
        && !f.proven
        && !f.reported
}

/// Epochs that can currently be reported: `[current - window, current - 2]`.
pub fn reportable_epochs(current: EpochIndex, window: EpochIndex) -> std::ops::RangeInclusive<EpochIndex> {
    let hi = current.saturating_sub(2);
    let lo = current.saturating_sub(window);
    if current < 2 {
        // Empty range.
        return 1..=0;
    }
    lo..=hi
}

/// Decode `(deal_id, shard_idx)` from a full `StorageDeals::ShardAssignments`
/// storage key: `twox128(pallet) ++ twox128(item)` (32 bytes), then
/// `blake2_128_concat(deal_id: u64)` (16 + 8), then `twox64_concat(shard_idx:
/// u16)` (8 + 2).
pub fn parse_assignment_key(key: &[u8]) -> Option<(DealId, ShardIndex)> {
    if key.len() != 32 + 16 + 8 + 8 + 2 {
        return None;
    }
    let deal = u64::from_le_bytes(key[48..56].try_into().ok()?);
    let shard = u16::from_le_bytes(key[64..66].try_into().ok()?);
    Some((deal, shard))
}

impl Watchtower {
    async fn mode(&self) -> anyhow::Result<SignMode> {
        if self.chain.falcon_key(&self.reporter_account).await?.is_some() {
            Ok(SignMode::Registry { account: self.reporter_account.clone() })
        } else {
            let pk = argonaut_primitives_falcon::FalconPublic(
                sp_core::bounded::BoundedVec::try_from(self.reporter_pk.clone())
                    .map_err(|_| anyhow::anyhow!("public key is the wrong length"))?,
            );
            Ok(SignMode::Bootstrap { pk })
        }
    }

    async fn all_assignments(&self) -> anyhow::Result<Vec<(DealId, ShardIndex)>> {
        const PAGE: u32 = 500;
        const MAX_TOTAL: usize = 20_000;
        let mut out = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        loop {
            let keys = self.chain.assignment_keys(after.as_deref(), PAGE).await?;
            if keys.is_empty() {
                break;
            }
            for k in &keys {
                if let Some(id) = parse_assignment_key(k) {
                    out.push(id);
                }
            }
            after = keys.last().cloned();
            if (keys.len() as u32) < PAGE || out.len() >= MAX_TOTAL {
                break;
            }
        }
        Ok(out)
    }

    async fn pass(&self, now: u64, sent: &mut HashMap<ProofKey, u64>) -> anyhow::Result<()> {
        let current = self.chain.current_epoch(self.epoch_duration_blocks).await?;
        let epochs = reportable_epochs(current, self.report_window_epochs);
        if epochs.is_empty() {
            return Ok(());
        }
        sent.retain(|k, _| k.epoch >= *epochs.start());

        for (deal_id, shard_idx) in self.all_assignments().await? {
            let Some(a) = self.chain.assignment(deal_id, shard_idx).await? else { continue };
            if a.state != pallet_storage_deals::ShardState::Activated || a.provider == self.reporter_account {
                continue;
            }
            let Some(deal) = self.chain.deal(deal_id).await? else { continue };
            for epoch in epochs.clone() {
                let key = ProofKey { deal_id, shard_idx, epoch };
                if sent.get(&key).is_some_and(|t| now < t.saturating_add(self.resubmit_after)) {
                    continue;
                }
                let Some(beacon) = self.chain.beacon(epoch).await? else { continue };
                let selected = is_selected(&beacon, deal_id, shard_idx, deal.params.challenge_rate_ppm);
                if !selected {
                    continue;
                }
                let facts = MissFacts {
                    current,
                    epoch,
                    end_epoch: deal.end_epoch,
                    report_window_epochs: self.report_window_epochs,
                    selected,
                    proven: self.chain.proof_recorded(deal_id, shard_idx, epoch).await?,
                    reported: self.chain.miss_recorded(deal_id, shard_idx, epoch).await?,
                };
                if !is_reportable(&facts) {
                    continue;
                }
                let mut rng = OsRng;
                let mode = self.mode().await?;
                match self
                    .chain
                    .report_missed(deal_id, shard_idx, epoch, mode, &self.signing_key, &self.reporter_account, &mut rng)
                    .await
                {
                    Ok(hash) => {
                        log::info!("report_missed submitted: deal={deal_id} shard={shard_idx} epoch={epoch} tx={hash:?}");
                        sent.insert(key, now);
                    }
                    Err(e) => log::warn!("report_missed({deal_id}, {shard_idx}, {epoch}) failed: {e:#}"),
                }
            }
        }
        Ok(())
    }

    /// Run forever; a failed pass is logged and retried after a reconnect.
    pub async fn run_forever(&self) {
        let started = Instant::now();
        let mut sent: HashMap<ProofKey, u64> = HashMap::new();
        loop {
            if let Err(e) = self.chain.ensure_connected().await {
                log::warn!("watchtower reconnect failed: {e:#}");
            }
            if let Err(e) = self.pass(started.elapsed().as_secs(), &mut sent).await {
                log::warn!("watchtower pass failed: {e:#}");
            }
            tokio::time::sleep(self.poll_interval).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> MissFacts {
        MissFacts {
            current: 10,
            epoch: 7,
            end_epoch: 100,
            report_window_epochs: 4,
            selected: true,
            proven: false,
            reported: false,
        }
    }

    #[test]
    fn selected_unproven_unreported_epoch_in_window_is_reportable() {
        assert!(is_reportable(&facts()));
    }

    #[test]
    fn too_early_until_two_epochs_have_passed() {
        assert!(!is_reportable(&MissFacts { epoch: 9, ..facts() }));
        assert!(!is_reportable(&MissFacts { epoch: 8, current: 9, ..facts() }));
        assert!(is_reportable(&MissFacts { epoch: 8, ..facts() }));
    }

    #[test]
    fn report_window_closes() {
        assert!(is_reportable(&MissFacts { epoch: 6, ..facts() })); // exactly current - 4
        assert!(!is_reportable(&MissFacts { epoch: 5, ..facts() }));
    }

    #[test]
    fn not_reportable_when_proven_reported_unselected_or_after_end() {
        assert!(!is_reportable(&MissFacts { proven: true, ..facts() }));
        assert!(!is_reportable(&MissFacts { reported: true, ..facts() }));
        assert!(!is_reportable(&MissFacts { selected: false, ..facts() }));
        assert!(!is_reportable(&MissFacts { end_epoch: 6, ..facts() }));
    }

    #[test]
    fn reportable_epoch_range() {
        assert_eq!(reportable_epochs(10, 4).collect::<Vec<_>>(), vec![6, 7, 8]);
        assert_eq!(reportable_epochs(3, 4).collect::<Vec<_>>(), vec![0, 1]);
        assert!(reportable_epochs(1, 4).is_empty());
        assert!(reportable_epochs(0, 4).is_empty());
    }

    #[test]
    fn assignment_key_round_trip() {
        use argonaut_chain_client::keys::{double_map_key, Hasher};
        let key = double_map_key(
            "StorageDeals",
            "ShardAssignments",
            Hasher::Blake2_128Concat,
            &123_456u64,
            Hasher::Twox64Concat,
            &7u16,
        );
        assert_eq!(parse_assignment_key(&key), Some((123_456, 7)));
        assert_eq!(parse_assignment_key(&key[..key.len() - 1]), None);
    }
}
