//! Pallet: proof-of-possession challenge game (Implementation D, spec §D.6).
//!
//! This pallet owns epoch math and the per-epoch **beacon** (§D.6.1): at each
//! epoch boundary `on_initialize` snapshots a delayed `frame_system` block hash.
//! That block hash commits to the Prism leader digest (the digest is in the
//! header and the chain never reorgs), so other parties can't predict it in
//! advance — and it works identically on an Aura devnet, needing no bridge
//! changes (deviation D.13.1 from §9.5's post-digest beacon, which the runtime
//! cannot read).
//!
//! S-11: it is **not** un-grindable. The leader miner knows the digest (and so
//! the beacon) before publishing and can withhold or re-mine a level to pick a
//! favourable seed. That is acceptable for challenge sampling at current deal
//! values, but the beacon must never be used as general-purpose randomness.
//! If deal value grows, replace it with an unbiasable beacon (VDF or drand).
//!
//! Providers `submit_proof` for challenged shard-epochs; anyone may
//! `report_missed` a lapsed challenge. Slashes are proportional to the assignment:
//! a miss costs the provider that epoch's price (to the client) plus a share of
//! the assignment's escrow (mostly to the client, a small cut to the reporter);
//! `MaxMissesInWindow` misses inside a sliding `MissWindowEpochs` window (a
//! passing proof does NOT reset the count) escalate the shard to `Faulted` via the
//! `DealFaultHandler` callback into `storage-deals`, slashing a multiple of the
//! assignment's escrow share into the deal's repair pot.
//!
//! All work is O(1): the beacon snapshot is the only `on_initialize` write and
//! it touches a constant number of storage items (D.1 rule 2).
#![cfg_attr(not(feature = "std"), no_std)]

pub use pallet::*;

#[cfg(feature = "runtime-benchmarks")]
mod benchmarking;
#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

pub mod parameters;

mod epoch_bits;
pub use epoch_bits::{EpochBits, EPOCH_BITS_SPAN};

#[frame_support::pallet]
pub mod pallet {
    use crate::{EpochBits, EPOCH_BITS_SPAN};
    use argonaut_primitives_storage::{
        bao_proof, challenged_chunk,
        interfaces::{
            DealFaultHandler, DealInspector, EpochProvider, ProofContext, ProofPruner,
            ProviderInterface,
        },
        is_selected, DealId, EpochIndex, ShardIndex, MAX_PROOF_BYTES,
    };
    use frame_support::{pallet_prelude::*, traits::Currency};
    use frame_system::pallet_prelude::*;
    use sp_runtime::{
        traits::{Saturating, UniqueSaturatedInto, Zero},
        Perbill,
    };

    pub type BalanceOf<T> =
        <<T as Config>::Currency as Currency<<T as frame_system::Config>::AccountId>>::Balance;

    /// Proof payload. `Aggregated` is the v2 STARK-bundle hook (§9.5), rejected
    /// for now (`Unsupported`) — additive later without a storage migration.
    #[derive(Encode, Decode, MaxEncodedLen, TypeInfo, Clone, PartialEq, Eq, Debug)]
    pub enum ProofPayload {
        Single(BoundedVec<u8, ConstU32<MAX_PROOF_BYTES>>),
        Aggregated(sp_core::H256),
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    #[pallet::config]
    pub trait Config: frame_system::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
        type Currency: Currency<Self::AccountId>;
        /// Deal read side + fault callback (`pallet-storage-deals`).
        type Deals: DealInspector<Self::AccountId, BalanceOf<Self>>
            + DealFaultHandler<Self::AccountId, BalanceOf<Self>>;
        /// Provider slashing/fault accounting (`pallet-provider-registry`).
        type Providers: ProviderInterface<Self::AccountId, BalanceOf<Self>>;
        #[pallet::constant]
        type EpochDuration: Get<BlockNumberFor<Self>>;
        #[pallet::constant]
        type BeaconDelay: Get<BlockNumberFor<Self>>;
        #[pallet::constant]
        type BeaconRetention: Get<EpochIndex>;
        #[pallet::constant]
        type ReportWindowEpochs: Get<EpochIndex>;
        /// Minimum total slash for one reported miss (floor under the proportional
        /// amount, so a tiny-price deal still has a non-trivial penalty).
        #[pallet::constant]
        type MissedProofSlash: Get<BalanceOf<Self>>;
        /// Minimum slash on fault escalation (floor under the proportional amount).
        #[pallet::constant]
        type FaultSlash: Get<BalanceOf<Self>>;
        /// Share of the assignment's escrow slashed per reported miss, on top of
        /// that epoch's price.
        #[pallet::constant]
        type MissEscrowShare: Get<Perbill>;
        /// Share of the escrow-proportional part of a miss slash paid to the
        /// reporter; the rest (and the whole price part) goes to the client.
        #[pallet::constant]
        type ReporterShare: Get<Perbill>;
        /// Fault escalation slashes `FaultSlashEscrowMultiple × escrow_per_shard`
        /// (the assignment's `StakeLocked` share) into the deal's repair pot.
        #[pallet::constant]
        type FaultSlashEscrowMultiple: Get<u32>;
        /// Sliding window (in epochs, clamped to `1..=EPOCH_BITS_SPAN`) over which
        /// misses are counted.
        #[pallet::constant]
        type MissWindowEpochs: Get<EpochIndex>;
        /// Misses within the window that escalate a shard to `Faulted`.
        #[pallet::constant]
        type MaxMissesInWindow: Get<u8>;
    }

    /// Epoch-snapshotted challenge beacons (D.6.1). Pruned to `BeaconRetention`.
    #[pallet::storage]
    #[pallet::getter(fn beacon_of)]
    pub type Beacons<T: Config> = StorageMap<_, Twox64Concat, EpochIndex, [u8; 32], OptionQuery>;

    /// Proofs accepted, per `(deal, shard)`, as a ring bitmap of the most recent
    /// [`EPOCH_BITS_SPAN`] epochs: one fixed-size entry per shard regardless of deal
    /// length (a scalar last-proven-epoch would mask a gap, an unbounded per-epoch
    /// map made pruning unbounded). Only epochs within the proof/report windows are
    /// ever queried, and those are far younger than the span.
    #[pallet::storage]
    pub type ProofRecord<T: Config> =
        StorageMap<_, Blake2_128Concat, (DealId, ShardIndex), EpochBits, ValueQuery>;

    /// Successful miss reports (prevents double-slashing the same miss); same ring
    /// bitmap layout as [`ProofRecord`].
    #[pallet::storage]
    pub type MissRecord<T: Config> =
        StorageMap<_, Blake2_128Concat, (DealId, ShardIndex), EpochBits, ValueQuery>;

    /// Misses charged to the *current* provider of `(deal, shard)`, as a ring
    /// bitmap of epochs. Counted over a sliding window (a proof never resets it);
    /// cleared on fault escalation so a repair provider starts clean.
    #[pallet::storage]
    pub type Misses<T: Config> =
        StorageMap<_, Blake2_128Concat, (DealId, ShardIndex), EpochBits, ValueQuery>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        ProofAccepted { deal_id: DealId, shard_idx: ShardIndex, epoch: EpochIndex },
        MissReported { deal_id: DealId, shard_idx: ShardIndex, epoch: EpochIndex },
        ShardFaultEscalated { deal_id: DealId, shard_idx: ShardIndex },
    }

    #[pallet::error]
    pub enum Error<T> {
        /// No `Activated` assignment / deal not chargeable.
        NotActivated,
        NotProvider,
        /// Proof epoch not in `{current-1, current}`.
        EpochOutOfWindow,
        /// Challenge epoch is past the deal's end.
        AfterEnd,
        BeaconUnavailable,
        /// This shard-epoch was not challenged.
        NotSelected,
        AlreadyProven,
        BadProof,
        /// `Aggregated` payloads are not yet supported.
        Unsupported,
        /// Report before the miss deadline (`current < epoch + 2`).
        TooEarly,
        /// Report past the retained report window.
        ReportWindowClosed,
        /// The reporter is the provider being reported.
        SelfReport,
        /// The epoch is not after the assignment's activation epoch.
        BeforeActivation,
        /// The shard-epoch was actually proven — nothing to report.
        WasProven,
        AlreadyReported,
    }

    #[pallet::hooks]
    impl<T: Config> Hooks<BlockNumberFor<T>> for Pallet<T> {
        /// Epoch-boundary beacon snapshot (D.6.1). O(1): one insert + one prune.
        fn on_initialize(n: BlockNumberFor<T>) -> Weight {
            let dur = T::EpochDuration::get();
            if dur.is_zero() || !(n % dur).is_zero() {
                return T::DbWeight::get().reads(1);
            }
            let e: EpochIndex = (n / dur).unique_saturated_into();
            let target = n.saturating_sub(T::BeaconDelay::get());
            let hash = <frame_system::Pallet<T>>::block_hash(target);
            let mut beacon = [0u8; 32];
            let bytes = hash.as_ref();
            if bytes.len() == 32 {
                beacon.copy_from_slice(bytes);
            }
            Beacons::<T>::insert(e, beacon);
            Beacons::<T>::remove(e.saturating_sub(T::BeaconRetention::get()));
            T::DbWeight::get().reads_writes(2, 2)
        }
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        /// Submit a bao proof for a challenged shard-epoch (D.6.3). Check order is
        /// exactly the spec's; the `BoundedVec` payload is `≤ MAX_PROOF_BYTES` by
        /// construction.
        #[pallet::call_index(0)]
        #[pallet::weight(Weight::from_parts(10_000, 0))]
        pub fn submit_proof(
            origin: OriginFor<T>,
            deal_id: DealId,
            shard_idx: ShardIndex,
            epoch: EpochIndex,
            payload: ProofPayload,
        ) -> DispatchResult {
            let who = ensure_signed(origin)?;
            let slice = match payload {
                ProofPayload::Single(s) => s,
                ProofPayload::Aggregated(_) => return Err(Error::<T>::Unsupported.into()),
            };
            let ctx = T::Deals::proof_context(deal_id, shard_idx)
                .ok_or(Error::<T>::NotActivated)?;
            ensure!(ctx.provider == who, Error::<T>::NotProvider);
            let current = Self::epoch_now();
            ensure!(
                epoch <= current && epoch >= current.saturating_sub(1),
                Error::<T>::EpochOutOfWindow
            );
            ensure!(epoch <= ctx.end_epoch, Error::<T>::AfterEnd);
            let beacon = Beacons::<T>::get(epoch).ok_or(Error::<T>::BeaconUnavailable)?;
            ensure!(
                is_selected(&beacon, deal_id, shard_idx, ctx.challenge_rate_ppm),
                Error::<T>::NotSelected
            );
            ensure!(
                !ProofRecord::<T>::get((deal_id, shard_idx)).contains(epoch),
                Error::<T>::AlreadyProven
            );
            let chunk = challenged_chunk(&beacon, deal_id, shard_idx, ctx.shard_size);
            ensure!(
                bao_proof::verify_slice(&ctx.shard_root, ctx.shard_size, chunk, 1, slice.as_ref()),
                Error::<T>::BadProof
            );

            ProofRecord::<T>::mutate((deal_id, shard_idx), |bits| {
                bits.insert(epoch);
            });
            // Lets storage-deals vest a repair bounty to a repair provider.
            T::Deals::on_proof_accepted(deal_id, shard_idx);
            Self::deposit_event(Event::ProofAccepted { deal_id, shard_idx, epoch });
            Ok(())
        }

        /// Report a missed challenge (D.6.4). Permissionless, no bond; an invalid
        /// report fails synchronously and costs only fees (deviation D.13.4).
        ///
        /// # Call semantics (what a watchtower may rely on)
        /// A report for `(deal_id, shard_idx, epoch)` succeeds iff ALL hold:
        /// - the shard is currently `Activated` in a chargeable deal
        ///   (`NotActivated` otherwise, including after it was faulted/closed);
        /// - `activated_epoch < epoch <= end_epoch` (a provider is never charged
        ///   for epochs before it started serving: `BeforeActivation`/`AfterEnd`);
        /// - `epoch + 2 <= current <= epoch + ReportWindowEpochs`
        ///   (`TooEarly` / `ReportWindowClosed`): the proof deadline is the end of
        ///   epoch `epoch + 1`, and a miss can only be reported inside the window;
        /// - the shard was selected for `epoch` (`NotSelected`), no proof was
        ///   recorded (`WasProven`), and it was not already reported
        ///   (`AlreadyReported`: each miss is slashed at most once);
        /// - the reporter is not the provider itself (`SelfReport`).
        ///
        /// Failed calls are no-ops, so polling every `(deal, shard, epoch)` is safe
        /// and idempotent. `Pallet::is_reportable` evaluates the same checks as a
        /// read-only query. The reporter keeps `ReporterShare` of the
        /// escrow-proportional slash; the rest compensates the client.
        #[pallet::call_index(1)]
        #[pallet::weight(Weight::from_parts(10_000, 0))]
        pub fn report_missed(
            origin: OriginFor<T>,
            deal_id: DealId,
            shard_idx: ShardIndex,
            epoch: EpochIndex,
        ) -> DispatchResult {
            let reporter = ensure_signed(origin)?;
            let ctx = Self::check_reportable(deal_id, shard_idx, epoch)?;
            // A provider reporting itself would just launder the reporter cut.
            ensure!(reporter != ctx.provider, Error::<T>::SelfReport);
            let current = Self::epoch_now();

            MissRecord::<T>::mutate((deal_id, shard_idx), |bits| {
                bits.insert(epoch);
            });
            let provider = ctx.provider.clone();

            // Proportional slash: that epoch's price (forfeited vesting) plus a
            // share of the assignment's escrow, never below the configured floor.
            let price = ctx.price_per_shard_epoch;
            let escrow_part = T::MissEscrowShare::get() * ctx.escrow_per_shard;
            let total = price.saturating_add(escrow_part).max(T::MissedProofSlash::get());
            let reporter_cut = T::ReporterShare::get() * total.saturating_sub(price);
            let client_cut = total.saturating_sub(reporter_cut);
            // Client first: if stake runs short, compensation outranks the bounty.
            let _ = T::Providers::slash(&provider, client_cut, &ctx.client);
            let _ = T::Providers::slash(&provider, reporter_cut, &reporter);
            T::Providers::note_fault(&provider);

            let misses = Misses::<T>::mutate((deal_id, shard_idx), |bits| {
                bits.insert(epoch);
                bits.count_since(current, T::MissWindowEpochs::get())
            });
            Self::deposit_event(Event::MissReported { deal_id, shard_idx, epoch });

            if misses >= T::MaxMissesInWindow::get() as u32 {
                let fault = ctx
                    .escrow_per_shard
                    .saturating_mul(T::FaultSlashEscrowMultiple::get().into())
                    .max(T::FaultSlash::get());
                let bounty = T::Providers::slash(&provider, fault, &T::Deals::deals_account());
                T::Deals::on_shard_faulted(deal_id, shard_idx, &provider, bounty);
                Misses::<T>::remove((deal_id, shard_idx)); // repair provider starts clean
                Self::deposit_event(Event::ShardFaultEscalated { deal_id, shard_idx });
            }
            Ok(())
        }
    }

    impl<T: Config> Pallet<T> {
        /// All `report_missed` preconditions, returning the deal context. Shared by
        /// the extrinsic and [`Self::is_reportable`] so they cannot diverge.
        fn check_reportable(
            deal_id: DealId,
            shard_idx: ShardIndex,
            epoch: EpochIndex,
        ) -> Result<ProofContext<T::AccountId, BalanceOf<T>>, DispatchError> {
            let ctx = T::Deals::proof_context(deal_id, shard_idx)
                .ok_or(Error::<T>::NotActivated)?;
            let current = Self::epoch_now();
            ensure!(epoch > ctx.activated_epoch, Error::<T>::BeforeActivation);
            ensure!(epoch <= ctx.end_epoch, Error::<T>::AfterEnd);
            ensure!(current >= epoch.saturating_add(2), Error::<T>::TooEarly);
            // The ring bitmaps remember `EPOCH_BITS_SPAN` epochs, so the effective
            // report window can never exceed that.
            let report_window = T::ReportWindowEpochs::get().min(EPOCH_BITS_SPAN - 1);
            ensure!(
                epoch >= current.saturating_sub(report_window),
                Error::<T>::ReportWindowClosed
            );
            let beacon = Beacons::<T>::get(epoch).ok_or(Error::<T>::BeaconUnavailable)?;
            ensure!(
                is_selected(&beacon, deal_id, shard_idx, ctx.challenge_rate_ppm),
                Error::<T>::NotSelected
            );
            ensure!(
                !ProofRecord::<T>::get((deal_id, shard_idx)).contains(epoch),
                Error::<T>::WasProven
            );
            ensure!(
                !MissRecord::<T>::get((deal_id, shard_idx)).contains(epoch),
                Error::<T>::AlreadyReported
            );
            Ok(ctx)
        }

        /// Read-only: would `report_missed(deal_id, shard_idx, epoch)` succeed now?
        /// For watchtowers (and a future runtime API).
        pub fn is_reportable(deal_id: DealId, shard_idx: ShardIndex, epoch: EpochIndex) -> bool {
            Self::check_reportable(deal_id, shard_idx, epoch).is_ok()
        }

        /// Misses currently counted against the shard's provider inside the window.
        pub fn misses_in_window(deal_id: DealId, shard_idx: ShardIndex) -> u32 {
            Misses::<T>::get((deal_id, shard_idx))
                .count_since(Self::epoch_now(), T::MissWindowEpochs::get())
        }

        /// `block_number / EpochDuration`, saturating into `EpochIndex`.
        pub fn epoch_now() -> EpochIndex {
            let dur = T::EpochDuration::get();
            if dur.is_zero() {
                return 0;
            }
            (<frame_system::Pallet<T>>::block_number() / dur).unique_saturated_into()
        }
    }

    // ── EpochProvider (consumed by storage-deals) ───────────────────────────
    impl<T: Config> EpochProvider for Pallet<T> {
        fn current_epoch() -> EpochIndex {
            Self::epoch_now()
        }
        fn beacon(epoch: EpochIndex) -> Option<[u8; 32]> {
            Beacons::<T>::get(epoch)
        }
    }

    // ── ProofPruner (consumed by storage-deals close_deal / terminate) ──────
    impl<T: Config> ProofPruner for Pallet<T> {
        fn on_deal_closed(deal: DealId, n: ShardIndex) {
            for idx in 0..n {
                ProofRecord::<T>::remove((deal, idx));
                MissRecord::<T>::remove((deal, idx));
                Misses::<T>::remove((deal, idx));
            }
        }
    }
}
