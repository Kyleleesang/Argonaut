//! Pure default constants for `pallet-payment-channels` (D.1 rule 9 / D.7).

/// Minimum channel deposit, in existential-deposit multiples (spec D.8).
pub const MIN_DEPOSIT_ED_MULTIPLE: u128 = 10;

/// Blocks a channel stays settle-able between `initiate_close` and
/// `finalize_close` (one storage epoch at the dev epoch length).
pub const SETTLE_GRACE_BLOCKS: u32 = 100;
