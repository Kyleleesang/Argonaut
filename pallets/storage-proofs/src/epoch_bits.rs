//! `EpochBits`: a fixed-size ring bitmap of recent epochs.
//!
//! One `u64` plus a head epoch replaces an unbounded per-epoch map. Bit `d` of
//! `bits` means "epoch `head - d` is set". Epochs more than 63 behind `head`
//! fall off the end (callers only ever ask about epochs within a few epochs of
//! the current one, so this is a sliding window by construction).

use argonaut_primitives_storage::EpochIndex;
use parity_scale_codec::{Decode, Encode, MaxEncodedLen};
use scale_info::TypeInfo;

/// Number of epochs the bitmap can remember (`head` and the 63 before it).
pub const EPOCH_BITS_SPAN: u32 = 64;

#[derive(Encode, Decode, MaxEncodedLen, TypeInfo, Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct EpochBits {
    /// Newest epoch ever inserted.
    pub head: EpochIndex,
    /// Bit `d` set <=> epoch `head - d` is in the set.
    pub bits: u64,
}

impl EpochBits {
    /// Is `epoch` in the set? Epochs older than the span read as absent.
    pub fn contains(&self, epoch: EpochIndex) -> bool {
        if epoch > self.head {
            return false;
        }
        let d = self.head - epoch;
        d < EPOCH_BITS_SPAN && (self.bits >> d) & 1 == 1
    }

    /// Insert `epoch`. Returns `false` (and changes nothing) if it is already
    /// older than the span relative to `head`.
    pub fn insert(&mut self, epoch: EpochIndex) -> bool {
        if epoch > self.head {
            let d = epoch - self.head;
            self.bits = if d >= EPOCH_BITS_SPAN { 0 } else { self.bits << d };
            self.head = epoch;
            self.bits |= 1;
            true
        } else {
            let d = self.head - epoch;
            if d >= EPOCH_BITS_SPAN {
                return false;
            }
            self.bits |= 1u64 << d;
            true
        }
    }

    /// Number of set epochs in the `window` epochs ending at `current`, i.e. in
    /// `(current - window, current]`. `window` is clamped to `1..=64`.
    pub fn count_since(&self, current: EpochIndex, window: EpochIndex) -> u32 {
        let window = window.clamp(1, EPOCH_BITS_SPAN);
        let lo = current.saturating_sub(window - 1);
        if self.head < lo {
            return 0;
        }
        let keep = self.head - lo + 1; // bits 0..keep belong to the window
        let mask = if keep >= EPOCH_BITS_SPAN { u64::MAX } else { (1u64 << keep) - 1 };
        (self.bits & mask).count_ones()
    }
}
