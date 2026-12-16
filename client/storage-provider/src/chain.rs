//! D.9 `chain.rs`: typed wrapper over `argonaut-chain-client` for exactly the
//! calls/reads this daemon needs. Storage types are the pallets' own
//! `Encode`/`Decode` structs (`pallet-storage-deals`/`-proofs`/
//! `-provider-registry` depended on directly), not hand-mirrored copies --
//! decode correctness comes from reusing the real type, not restating it.

use argonaut_chain_client::extrinsic::SignMode;
use argonaut_chain_client::channels::ChannelInfo;
use argonaut_chain_client::keys::{double_map_key, map_key, storage_prefix, Hasher};
use argonaut_chain_client::{ChainClient, ClientError};
use argonaut_primitives_falcon::{FalconPublic, FalconSignature};
use argonaut_primitives_storage::{BlobRoot, ChannelId, DealId, EpochIndex, ShardIndex, Voucher};
use argonaut_runtime::{self as runtime, AccountId, Balance, RuntimeCall};
use pallet_provider_registry::ProviderInfo;
use pallet_storage_deals::{Assignment, Deal};
use pallet_storage_proofs::EpochBits;
use rand_core::{CryptoRng, RngCore};
use sp_core::bounded::BoundedVec;
use std::sync::Arc;

/// One shared, reconnecting connection. `ChainClient` itself isn't `Clone`
/// and a dead websocket fails every later request forever, so the handle
/// keeps the URL and swaps in a fresh client via [`Self::ensure_connected`].
/// Extrinsic submissions are serialised by `tx_lock`: every loop in the
/// daemon (proofs, claims, settles, reports) signs with the same account, and
/// two concurrent `system_accountNextIndex` reads would reuse a nonce.
pub struct ChainHandle {
    url: String,
    client: tokio::sync::RwLock<Arc<ChainClient>>,
    tx_lock: tokio::sync::Mutex<()>,
}

impl ChainHandle {
    pub async fn connect(url: &str) -> Result<Self, ClientError> {
        Ok(Self {
            url: url.to_string(),
            client: tokio::sync::RwLock::new(Arc::new(ChainClient::connect(url).await?)),
            tx_lock: tokio::sync::Mutex::new(()),
        })
    }

    async fn c(&self) -> Arc<ChainClient> {
        self.client.read().await.clone()
    }

    /// Re-open the websocket if the current one has died. Cheap when healthy.
    /// Callers invoke this at the top of a loop iteration / after an error.
    pub async fn ensure_connected(&self) -> Result<(), ClientError> {
        if self.c().await.is_connected() {
            return Ok(());
        }
        log::warn!("chain connection lost, reconnecting to {}", self.url);
        let fresh = Arc::new(ChainClient::connect(&self.url).await?);
        *self.client.write().await = fresh;
        Ok(())
    }

    // ── provider-registry ───────────────────────────────────────────────

    pub async fn provider_info(&self, who: &AccountId) -> Result<Option<ProviderInfo<Balance>>, ClientError> {
        let key = map_key("ProviderRegistry", "Providers", Hasher::Blake2_128Concat, who);
        self.c().await.read_storage(&key).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn register_provider(
        &self,
        stake: Balance,
        iroh_node_id: [u8; 32],
        relay_hint: Vec<u8>,
        price_per_shard_epoch: Balance,
        mode: SignMode,
        signing_key: &[u8],
        signer_account: &AccountId,
        rng: &mut (impl RngCore + CryptoRng),
    ) -> Result<sp_core::H256, ClientError> {
        let call: RuntimeCall = runtime::ProviderRegistryCall::register {
            stake,
            iroh_node_id,
            relay_hint: BoundedVec::try_from(relay_hint)
                .map_err(|_| ClientError::Extrinsic("relay_hint exceeds 256 bytes".into()))?,
            price_per_shard_epoch,
        }
        .into();
        let _guard = self.tx_lock.lock().await;
        self.c().await.submit_call(call, mode, signing_key, signer_account, rng).await
    }

    // ── storage-deals ───────────────────────────────────────────────────

    /// `None` means the deal is finished or never existed: the pallet DELETES
    /// a deal on cancel/abandon/terminate/close.
    pub async fn deal(&self, deal_id: DealId) -> Result<Option<Deal<AccountId, Balance>>, ClientError> {
        let key = map_key("StorageDeals", "Deals", Hasher::Blake2_128Concat, &deal_id);
        self.c().await.read_storage(&key).await
    }

    pub async fn assignment(
        &self,
        deal_id: DealId,
        shard_idx: ShardIndex,
    ) -> Result<Option<Assignment<AccountId>>, ClientError> {
        let key = double_map_key(
            "StorageDeals",
            "ShardAssignments",
            Hasher::Blake2_128Concat,
            &deal_id,
            Hasher::Twox64Concat,
            &shard_idx,
        );
        self.c().await.read_storage(&key).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn accept_shard(
        &self,
        deal_id: DealId,
        shard_idx: ShardIndex,
        mode: SignMode,
        signing_key: &[u8],
        signer_account: &AccountId,
        rng: &mut (impl RngCore + CryptoRng),
    ) -> Result<sp_core::H256, ClientError> {
        let call: RuntimeCall =
            runtime::StorageDealsCall::accept_shard { deal_id, shard_idx }.into();
        let _guard = self.tx_lock.lock().await;
        self.c().await.submit_call(call, mode, signing_key, signer_account, rng).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn activate_shard(
        &self,
        deal_id: DealId,
        shard_idx: ShardIndex,
        slice: Vec<u8>,
        mode: SignMode,
        signing_key: &[u8],
        signer_account: &AccountId,
        rng: &mut (impl RngCore + CryptoRng),
    ) -> Result<sp_core::H256, ClientError> {
        let call: RuntimeCall = runtime::StorageDealsCall::activate_shard {
            deal_id,
            shard_idx,
            slice: BoundedVec::try_from(slice)
                .map_err(|_| ClientError::Extrinsic("activation slice exceeds MAX_PROOF_BYTES".into()))?,
        }
        .into();
        let _guard = self.tx_lock.lock().await;
        self.c().await.submit_call(call, mode, signing_key, signer_account, rng).await
    }

    // ── storage-proofs ──────────────────────────────────────────────────

    pub async fn beacon(&self, epoch: EpochIndex) -> Result<Option<[u8; 32]>, ClientError> {
        let key = map_key("StorageProofs", "Beacons", Hasher::Twox64Concat, &epoch);
        self.c().await.read_storage(&key).await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn submit_proof(
        &self,
        deal_id: DealId,
        shard_idx: ShardIndex,
        epoch: EpochIndex,
        slice: Vec<u8>,
        mode: SignMode,
        signing_key: &[u8],
        signer_account: &AccountId,
        rng: &mut (impl RngCore + CryptoRng),
    ) -> Result<sp_core::H256, ClientError> {
        let payload = pallet_storage_proofs::ProofPayload::Single(
            BoundedVec::try_from(slice)
                .map_err(|_| ClientError::Extrinsic("proof slice exceeds MAX_PROOF_BYTES".into()))?,
        );
        let call: RuntimeCall =
            runtime::StorageProofsCall::submit_proof { deal_id, shard_idx, epoch, payload }.into();
        let _guard = self.tx_lock.lock().await;
        self.c().await.submit_call(call, mode, signing_key, signer_account, rng).await
    }

    /// The `EpochBits` ring bitmap stored under `item` (`ProofRecord`,
    /// `MissRecord` or `Misses`) for `(deal, shard)`. These are `ValueQuery`
    /// maps keyed by the tuple `(DealId, ShardIndex)` (Blake2_128Concat), so a
    /// missing entry is the default (empty) bitmap.
    async fn epoch_bits(
        &self,
        item: &str,
        deal_id: DealId,
        shard_idx: ShardIndex,
    ) -> Result<EpochBits, ClientError> {
        let key = map_key("StorageProofs", item, Hasher::Blake2_128Concat, &(deal_id, shard_idx));
        Ok(self.c().await.read_storage::<EpochBits>(&key).await?.unwrap_or_default())
    }

    /// Epochs with an accepted proof for `(deal, shard)` (ring bitmap of the
    /// last `EPOCH_BITS_SPAN` epochs; older epochs read as absent).
    pub async fn proof_bits(&self, deal_id: DealId, shard_idx: ShardIndex) -> Result<EpochBits, ClientError> {
        self.epoch_bits("ProofRecord", deal_id, shard_idx).await
    }

    /// Epochs with an already-reported miss for `(deal, shard)`.
    pub async fn miss_bits(&self, deal_id: DealId, shard_idx: ShardIndex) -> Result<EpochBits, ClientError> {
        self.epoch_bits("MissRecord", deal_id, shard_idx).await
    }

    /// `true` iff a proof for `(deal, shard, epoch)` is already recorded
    /// on-chain. `submit_proof`'s dispatch errors (`AlreadyProven`,
    /// `EpochOutOfWindow`, ...) surface only at inclusion, never from
    /// `author_submitExtrinsic`, so this read is the only way to learn whether
    /// a submission actually landed.
    pub async fn proof_recorded(
        &self,
        deal_id: DealId,
        shard_idx: ShardIndex,
        epoch: EpochIndex,
    ) -> Result<bool, ClientError> {
        Ok(self.proof_bits(deal_id, shard_idx).await?.contains(epoch))
    }

    /// One page of raw `StorageDeals::ShardAssignments` keys after
    /// `start_after` (decode with `watchtower::parse_assignment_key`).
    pub async fn assignment_keys(
        &self,
        start_after: Option<&[u8]>,
        count: u32,
    ) -> Result<Vec<Vec<u8>>, ClientError> {
        let prefix = storage_prefix("StorageDeals", "ShardAssignments");
        self.c().await.storage_keys_paged(&prefix, count, start_after).await
    }

    /// `true` iff a miss for `(deal, shard, epoch)` was already reported.
    pub async fn miss_recorded(
        &self,
        deal_id: DealId,
        shard_idx: ShardIndex,
        epoch: EpochIndex,
    ) -> Result<bool, ClientError> {
        Ok(self.miss_bits(deal_id, shard_idx).await?.contains(epoch))
    }

    /// Permissionless `report_missed` (storage-proofs D.6.4). Preconditions
    /// are enforced at dispatch, not at submit; see `watchtower.rs` for the
    /// off-chain pre-checks that mirror them.
    #[allow(clippy::too_many_arguments)]
    pub async fn report_missed(
        &self,
        deal_id: DealId,
        shard_idx: ShardIndex,
        epoch: EpochIndex,
        mode: SignMode,
        signing_key: &[u8],
        signer_account: &AccountId,
        rng: &mut (impl RngCore + CryptoRng),
    ) -> Result<sp_core::H256, ClientError> {
        let call: RuntimeCall =
            runtime::StorageProofsCall::report_missed { deal_id, shard_idx, epoch }.into();
        let _guard = self.tx_lock.lock().await;
        self.c().await.submit_call(call, mode, signing_key, signer_account, rng).await
    }

    /// Pull vested earnings for one shard (`storage-deals::claim_earnings`).
    #[allow(clippy::too_many_arguments)]
    pub async fn claim_earnings(
        &self,
        deal_id: DealId,
        shard_idx: ShardIndex,
        mode: SignMode,
        signing_key: &[u8],
        signer_account: &AccountId,
        rng: &mut (impl RngCore + CryptoRng),
    ) -> Result<sp_core::H256, ClientError> {
        let call: RuntimeCall = runtime::StorageDealsCall::claim_earnings { deal_id, shard_idx }.into();
        let _guard = self.tx_lock.lock().await;
        self.c().await.submit_call(call, mode, signing_key, signer_account, rng).await
    }

    // ── payment-channels / falcon-registry ──────────────────────────────

    pub async fn channel(&self, channel_id: ChannelId) -> Result<Option<ChannelInfo>, ClientError> {
        self.c().await.channel(channel_id).await
    }

    /// Registry-mode Falcon public key of `who`, if registered
    /// (`pallet_falcon_registry::Keys`).
    pub async fn falcon_key(&self, who: &AccountId) -> Result<Option<FalconPublic>, ClientError> {
        let key = map_key("FalconRegistry", "Keys", Hasher::Blake2_128Concat, who);
        self.c().await.read_storage(&key).await
    }

    /// Settle the freshest voucher for `channel_id`. The pallet pays
    /// `min(cumulative, deposit) - claimed` (a voucher above the deposit is
    /// fine; `NothingToSettle` once the deposit is exhausted).
    #[allow(clippy::too_many_arguments)]
    pub async fn settle_channel(
        &self,
        channel_id: ChannelId,
        voucher: Voucher,
        sig: FalconSignature,
        pk: Option<FalconPublic>,
        mode: SignMode,
        signing_key: &[u8],
        signer_account: &AccountId,
        rng: &mut (impl RngCore + CryptoRng),
    ) -> Result<sp_core::H256, ClientError> {
        let _guard = self.tx_lock.lock().await;
        self.c()
            .await
            .settle_channel(channel_id, voucher, sig, pk, mode, signing_key, signer_account, rng)
            .await
    }

    /// Current epoch, derived from the finalized head's block number --
    /// mirrors `pallet_storage_proofs::Pallet::epoch_now` exactly
    /// (`number / EpochDuration`), computed client-side so the daemon
    /// doesn't need a runtime API call for it.
    pub async fn current_epoch(&self, epoch_duration_blocks: u64) -> Result<EpochIndex, ClientError> {
        let (_, number) = self.c().await.finalized_head().await?;
        Ok((number / epoch_duration_blocks) as EpochIndex)
    }

    /// Finalized head's block number.
    pub async fn finalized_number(&self) -> Result<u64, ClientError> {
        Ok(self.c().await.finalized_head().await?.1)
    }

    pub async fn account_nonce(&self, account: &AccountId) -> Result<u32, ClientError> {
        self.c().await.account_nonce(account).await
    }
}

/// A blake3-hashed blob root is exactly what `argonaut_primitives_storage`
/// calls it -- re-exported here so callers of this module never need to
/// import the primitives crate themselves just for the type name.
pub type Root = BlobRoot;
