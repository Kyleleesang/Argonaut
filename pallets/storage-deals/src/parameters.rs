//! Pure default constants for `pallet-storage-deals` (D.1 rule 9 / D.5).
//! Epoch-denominated; no balance scaling needed. The runtime may override.

use argonaut_primitives_storage::EpochIndex;

/// Epochs after creation within which shards may still be assigned (D.5.3).
pub const ASSIGN_TIMEOUT_EPOCHS: EpochIndex = 4;
/// Epochs after the accept-beacon within which an accepted shard must activate.
pub const ACTIVATION_TIMEOUT_EPOCHS: EpochIndex = 2;
/// Grace epochs past `end_epoch` before a deal may be permissionlessly closed.
pub const CLOSE_GRACE_EPOCHS: EpochIndex = 8;
/// Bond reserved when a provider accepts a slot (returned on activation,
/// forfeited to the client on expiry/abandon), in ED multiples.
pub const ACCEPT_BOND_ED_MULTIPLE: u128 = 2;
/// Minimum price per shard-epoch (raw balance units; must be > 0). Devnet-low;
/// raise it before a value-bearing network.
pub const MIN_PRICE_PER_SHARD_EPOCH: u128 = 1;
/// A repair provider earns the repair pot over this many accepted proofs.
pub const REPAIR_BOUNTY_PROOFS: u32 = 4;
/// Early-termination fee, in epochs of price, per still-Activated shard.
pub const CANCEL_FEE_EPOCHS: EpochIndex = 2;
