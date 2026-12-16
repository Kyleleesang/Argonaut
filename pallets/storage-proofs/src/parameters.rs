//! Pure default constants for `pallet-storage-proofs` (D.1 rule 9 / D.6).
//! Balance defaults are ED multiples the runtime scales (spec D.8).

use argonaut_primitives_storage::EpochIndex;

/// Epoch length in blocks (dev default; lower it on a compressed devnet).
pub const EPOCH_DURATION_BLOCKS: u32 = 100;
/// How far back from the epoch boundary the beacon block hash is snapshotted.
/// Must stay `< BlockHashCount (2400)` so the hash is still retained.
pub const BEACON_DELAY_BLOCKS: u32 = 10;
/// Epochs of beacons retained. Must be `≥ ReportWindowEpochs + 2` (D.6.4).
pub const BEACON_RETENTION_EPOCHS: EpochIndex = 8;
/// How many epochs back a miss may still be reported.
pub const REPORT_WINDOW_EPOCHS: EpochIndex = 4;
/// Misses inside the sliding window before a shard is escalated to `Faulted`.
pub const MAX_MISSES_IN_WINDOW: u8 = 3;
/// Sliding window (epochs, max 64) over which misses are counted. Wide enough that
/// a provider that is truly gone still accumulates misses at low challenge rates.
pub const MISS_WINDOW_EPOCHS: EpochIndex = 32;
/// Share of the assignment's escrow slashed per miss (on top of that epoch's
/// price), in percent.
pub const MISS_ESCROW_SHARE_PERCENT: u32 = 5;
/// Percent of the escrow-proportional miss slash paid to the reporter.
pub const REPORTER_SHARE_PERCENT: u32 = 10;
/// Fault slash = this multiple of the assignment's escrow (its `StakeLocked` share).
pub const FAULT_SLASH_ESCROW_MULTIPLE: u32 = 1;

/// Per-miss slash FLOOR, in ED multiples (the proportional slash is usually larger).
pub const MISSED_PROOF_SLASH_ED_MULTIPLE: u128 = 50;
/// Fault-escalation slash FLOOR, in ED multiples (funds the deal's repair_pot).
pub const FAULT_SLASH_ED_MULTIPLE: u128 = 500;
