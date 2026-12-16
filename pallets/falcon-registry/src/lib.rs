//! Pallet: on-chain Falcon-512 public-key registry.
//!
//! # Bootstrap vs Registry mode
//! - Bootstrap: tx carries (signature + full public key); runtime checks
//!   `blake3(pk) == signer` then verifies. ~1.7 KB per tx.
//! - Registry: tx carries only (signature); this pallet provides the pk lookup.
//!   ~897 bytes saved per tx.
//!
//! Registration requires a storage deposit (`KeyDeposit`) to deter state spam,
//! taken as a `HoldReason::FalconKey` hold. The amount actually held is stored
//! (`KeyDeposits`) and that stored amount is what deregistration releases, so a
//! later change of `KeyDeposit` can never release the wrong amount.
//!
//! The `KeyProvider` trait is consumed by `CheckFalconSignature` TransactionExtension.
#![cfg_attr(not(feature = "std"), no_std)]

pub use pallet::*;

#[cfg(feature = "runtime-benchmarks")]
mod benchmarking;
#[cfg(test)]
mod mock;
#[cfg(test)]
mod tests;

use argonaut_primitives_falcon::FalconPublic;

/// Public-key lookup consumed by the `CheckFalconSignature` TransactionExtension
/// (runtime crate) to resolve registry-mode signatures, which carry no inline key.
pub trait KeyProvider<AccountId> {
    fn key_of(who: &AccountId) -> Option<FalconPublic>;
}

impl<T: pallet::Config> KeyProvider<T::AccountId> for pallet::Pallet<T> {
    fn key_of(who: &T::AccountId) -> Option<FalconPublic> {
        pallet::Pallet::<T>::key_of(who)
    }
}

#[frame_support::pallet]
pub mod pallet {
    use argonaut_primitives_falcon::{falcon_crypto, FalconPublic};
    use frame_support::{
        pallet_prelude::*,
        traits::{
            fungible::{hold::Mutate as HoldMutate, Inspect},
            tokens::Precision,
        },
    };
    use frame_system::pallet_prelude::*;

    pub type BalanceOf<T> =
        <<T as Config>::Currency as Inspect<<T as frame_system::Config>::AccountId>>::Balance;

    /// Reasons this pallet places a hold on funds (aggregated into `RuntimeHoldReason`).
    #[pallet::composite_enum]
    pub enum HoldReason {
        /// Storage deposit for a registered Falcon public key.
        #[codec(index = 0)]
        FalconKey,
    }

    #[pallet::pallet]
    pub struct Pallet<T>(_);

    #[pallet::config]
    pub trait Config: frame_system::Config {
        type RuntimeEvent: From<Event<Self>> + IsType<<Self as frame_system::Config>::RuntimeEvent>;
        /// The overarching hold reason.
        type RuntimeHoldReason: From<HoldReason>;
        type Currency: HoldMutate<Self::AccountId, Reason = Self::RuntimeHoldReason>;
        /// Storage deposit for registering a Falcon public key (~900 bytes of on-chain state).
        /// Refundable on deregistration.
        #[pallet::constant]
        type KeyDeposit: Get<BalanceOf<Self>>;
    }

    /// Maps AccountId → registered Falcon-512 public key.
    #[pallet::storage]
    #[pallet::getter(fn keys)]
    pub type Keys<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, FalconPublic, OptionQuery>;

    /// The deposit actually held for each registered key (W-5): released
    /// verbatim on deregistration, regardless of the current `KeyDeposit`.
    #[pallet::storage]
    #[pallet::getter(fn key_deposit_of)]
    pub type KeyDeposits<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, BalanceOf<T>, OptionQuery>;

    /// Accounts that deliberately called `deregister_key`. Auto-registration
    /// (bootstrap-mode transactions) skips them until they call `register_key`
    /// explicitly again (W-3).
    #[pallet::storage]
    pub type AutoRegisterOptOut<T: Config> =
        StorageMap<_, Blake2_128Concat, T::AccountId, (), OptionQuery>;

    #[pallet::event]
    #[pallet::generate_deposit(pub(super) fn deposit_event)]
    pub enum Event<T: Config> {
        KeyRegistered { who: T::AccountId },
        KeyDeregistered { who: T::AccountId },
    }

    #[pallet::error]
    pub enum Error<T> {
        /// Provided pk's blake3 hash does not equal the caller's AccountId.
        KeyMismatch,
        /// Caller already has a registered key.
        AlreadyRegistered,
        /// Caller has no registered key to deregister.
        NotRegistered,
        /// Insufficient balance to cover the storage deposit.
        InsufficientBalance,
    }

    #[pallet::call]
    impl<T: Config> Pallet<T> {
        /// Shared registration path: checks the key matches the account, holds
        /// the current `KeyDeposit` and records the amount held.
        fn do_register(who: T::AccountId, pk: FalconPublic) -> DispatchResult {
            ensure!(!Keys::<T>::contains_key(&who), Error::<T>::AlreadyRegistered);

            // Verify the pk's hash matches the signer's account id.
            let pk_hash = falcon_crypto::pk_hash(&pk.0);
            let account_bytes = who.encode();
            ensure!(pk_hash.as_slice() == account_bytes.as_slice(), Error::<T>::KeyMismatch);

            let deposit = T::KeyDeposit::get();
            T::Currency::hold(&HoldReason::FalconKey.into(), &who, deposit)
                .map_err(|_| Error::<T>::InsufficientBalance)?;

            Keys::<T>::insert(&who, pk);
            KeyDeposits::<T>::insert(&who, deposit);
            Self::deposit_event(Event::KeyRegistered { who });
            Ok(())
        }

        /// Whether `who` may be auto-registered by a bootstrap-mode transaction:
        /// not yet registered and has not deliberately deregistered (W-3).
        pub fn can_auto_register(who: &T::AccountId) -> bool {
            !Keys::<T>::contains_key(who) && !AutoRegisterOptOut::<T>::contains_key(who)
        }

        /// Best-effort registration used by the runtime's `CheckFalconSignature`
        /// extension. Does not clear the opt-out flag; refuses opted-out accounts.
        pub fn auto_register(who: T::AccountId, pk: FalconPublic) -> DispatchResult {
            ensure!(Self::can_auto_register(&who), Error::<T>::AlreadyRegistered);
            Self::do_register(who, pk)
        }

        /// Register the caller's Falcon-512 public key.
        ///
        /// Origin must be signed in bootstrap mode (the enclosing tx signature already
        /// proved key ownership via `blake3(pk) == account_id` check).
        #[pallet::call_index(0)]
        #[pallet::weight(Weight::from_parts(10_000, 0))]
        pub fn register_key(origin: OriginFor<T>, pk: FalconPublic) -> DispatchResult {
            let who = ensure_signed(origin)?;
            Self::do_register(who.clone(), pk)?;
            // An explicit registration re-enables auto-registration.
            AutoRegisterOptOut::<T>::remove(&who);
            Ok(())
        }

        /// Deregister the caller's key and refund the storage deposit.
        #[pallet::call_index(1)]
        #[pallet::weight(Weight::from_parts(10_000, 0))]
        pub fn deregister_key(origin: OriginFor<T>) -> DispatchResult {
            let who = ensure_signed(origin)?;
            ensure!(Keys::<T>::contains_key(&who), Error::<T>::NotRegistered);

            Keys::<T>::remove(&who);
            if let Some(deposit) = KeyDeposits::<T>::take(&who) {
                // BestEffort: a deposit that was slashed must not make the key undeletable.
                let _ = T::Currency::release(
                    &HoldReason::FalconKey.into(),
                    &who,
                    deposit,
                    Precision::BestEffort,
                );
            }
            AutoRegisterOptOut::<T>::insert(&who, ());
            Self::deposit_event(Event::KeyDeregistered { who });
            Ok(())
        }
    }

    impl<T: Config> Pallet<T> {
        /// Look up a registered public key by account id.
        ///
        /// Called by `CheckFalconSignature` TransactionExtension to resolve
        /// registry-mode signatures (`ArgonautSignature::Falcon { sig }`).
        pub fn key_of(who: &T::AccountId) -> Option<FalconPublic> {
            Keys::<T>::get(who)
        }
    }
}
