//! Prism gossip and sync protocols (wired over sc-network notifications + req/resp).
//!
//! Two protocols per §3.6 (D-5: the names are bound to the genesis hash and a
//! consensus-parameter hash, see [`PrismProtocolNames`]; `<id>` below stands
//! for `/{genesis_hash_hex}/{params_hash_hex}`):
//! - `<id>/prism/blocks/1` (notifications): push full PrismBlocks to peers.
//!   If tx blocks exceed notification size comfort, announce hash and serve via sync.
//! - `<id>/prism/sync/1` (request/response): `GetBlocks(Vec<H256>) → Vec<PrismBlock>`
//!   for orphan resolution and initial sync.
//!
//! On receive: validate_block → insert_block → re-gossip valid blocks (flood + seen-cache).
//! Missing refs from InsertOutcome drive sync requests.
use argonaut_primitives_prism::{validate_block, PrismBlock, Params, H256};
use parity_scale_codec::{Decode, Encode};

/// D-5: protocol-name suffixes. The full names are built by
/// [`PrismProtocolNames::new`], which prepends the network identity.
pub const PRISM_BLOCKS_PROTOCOL_SUFFIX: &str = "/prism/blocks/1";
pub const PRISM_SYNC_PROTOCOL_SUFFIX: &str = "/prism/sync/1";

/// D-5: hash of the consensus parameters that live in the chain spec's
/// `properties` (and therefore do not affect the Substrate genesis hash).
/// Two nodes whose parameters differ get different [`PrismProtocolNames`] and
/// so can never open a Prism substream or exchange sync requests.
///
/// Takes plain integers (not the node crate's `PrismChainSpecParams`) so this
/// crate stays independent of the node; the argument order is part of the
/// network identity, do not reorder.
pub fn consensus_params_hash(
    m_voter_chains: u16,
    difficulty_shift: u32,
    target_interval_ms: u64,
    k_deep_confirmation: u64,
    beta_percent: u64,
    eps_exponent: u64,
) -> H256 {
    let preimage = (
        b"argonaut/prism/consensus-params/1".to_vec(),
        m_voter_chains,
        difficulty_shift,
        target_interval_ms,
        k_deep_confirmation,
        beta_percent,
        eps_exponent,
    )
        .encode();
    H256::from(sp_core::hashing::blake2_256(&preimage))
}

fn hex_lower(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// D-5: the two Prism protocol names, bound to this network's identity the
/// same way Substrate names its own protocols (`/{genesis_hash_hex}/...`),
/// with the [`consensus_params_hash`] in the position Substrate uses for the
/// fork id: `/{genesis_hex}/{params_hash_hex}/prism/blocks/1`.
#[derive(Clone, Debug)]
pub struct PrismProtocolNames {
    pub blocks: sc_network::ProtocolName,
    pub sync: sc_network::ProtocolName,
}

impl PrismProtocolNames {
    pub fn new(genesis_hash: impl AsRef<[u8]>, params_hash: &H256) -> Self {
        let (blocks, sync) = Self::name_strings(genesis_hash.as_ref(), params_hash);
        PrismProtocolNames { blocks: blocks.into(), sync: sync.into() }
    }

    fn name_strings(genesis_hash: &[u8], params_hash: &H256) -> (String, String) {
        let id = format!("/{}/{}", hex_lower(genesis_hash), hex_lower(params_hash.as_bytes()));
        (
            format!("{id}{PRISM_BLOCKS_PROTOCOL_SUFFIX}"),
            format!("{id}{PRISM_SYNC_PROTOCOL_SUFFIX}"),
        )
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn params_hash_changes_with_every_field() {
        let base = consensus_params_hash(100, 4, 1_000, 6, 25, 6);
        assert_eq!(base, consensus_params_hash(100, 4, 1_000, 6, 25, 6));
        assert_ne!(base, consensus_params_hash(101, 4, 1_000, 6, 25, 6));
        assert_ne!(base, consensus_params_hash(100, 5, 1_000, 6, 25, 6));
        assert_ne!(base, consensus_params_hash(100, 4, 1_001, 6, 25, 6));
        assert_ne!(base, consensus_params_hash(100, 4, 1_000, 7, 25, 6));
        assert_ne!(base, consensus_params_hash(100, 4, 1_000, 6, 26, 6));
        assert_ne!(base, consensus_params_hash(100, 4, 1_000, 6, 25, 7));
    }

    #[test]
    fn protocol_names_bind_genesis_and_params() {
        let g1 = H256::repeat_byte(0xab);
        let g2 = H256::repeat_byte(0xcd);
        let p1 = consensus_params_hash(100, 4, 1_000, 6, 25, 6);
        let p2 = consensus_params_hash(100, 5, 1_000, 6, 25, 6);
        let (b, s) = PrismProtocolNames::name_strings(g1.as_bytes(), &p1);
        assert_eq!(b, format!("/{}/{}/prism/blocks/1", "ab".repeat(32), hex_lower(p1.as_bytes())));
        assert!(s.ends_with("/prism/sync/1"));
        assert_ne!(b, PrismProtocolNames::name_strings(g2.as_bytes(), &p1).0);
        assert_ne!(b, PrismProtocolNames::name_strings(g1.as_bytes(), &p2).0);
        let names = PrismProtocolNames::new(g1, &p1);
        assert_eq!(&*names.blocks, b.as_str());
        assert_eq!(&*names.sync, s.as_str());
    }
}

/// N-3: capacity of the gossip seen-cache. Bounded so a flood of distinct
/// valid blocks can't grow it for the life of the process.
pub const SEEN_CACHE_CAP: usize = 50_000;

/// N-3: bounded FIFO-evicting set of block hashes already processed. Only
/// hashes of blocks that passed `validate_block` go in (a corrupt-proof relay
/// must not censor the genuine block), and hashes of orphans the chain
/// evicted are removed again so they can be re-fetched/re-gossiped.
#[derive(Debug)]
pub struct SeenCache {
    set: std::collections::HashSet<H256>,
    order: std::collections::VecDeque<H256>,
    cap: usize,
}

impl Default for SeenCache {
    fn default() -> Self {
        Self::new()
    }
}

impl SeenCache {
    pub fn new() -> Self {
        Self::with_capacity(SEEN_CACHE_CAP)
    }

    pub fn with_capacity(cap: usize) -> Self {
        SeenCache { set: Default::default(), order: Default::default(), cap: cap.max(1) }
    }

    pub fn contains(&self, h: &H256) -> bool {
        self.set.contains(h)
    }

    pub fn insert(&mut self, h: H256) {
        if !self.set.insert(h) {
            return;
        }
        self.order.push_back(h);
        while self.order.len() > self.cap {
            if let Some(old) = self.order.pop_front() {
                self.set.remove(&old);
            }
        }
    }

    pub fn remove(&mut self, h: &H256) {
        if self.set.remove(h) {
            self.order.retain(|x| x != h);
        }
    }

    pub fn len(&self) -> usize {
        self.set.len()
    }

    pub fn is_empty(&self) -> bool {
        self.set.is_empty()
    }
}

/// Request message on the sync protocol.
#[derive(Encode, Decode, Clone, Debug)]
pub enum SyncRequest {
    GetBlocks(Vec<H256>),
    /// B-6: ask a peer for a snapshot of its DAG frontier, to discover
    /// whether it's ahead of us and seed a backfill. SCALE enums decode by
    /// variant index, so this is safe to append after `GetBlocks` -- an
    /// older peer that doesn't know this variant simply fails to decode the
    /// request and returns an error, which the requester already handles.
    GetStatus,
}

/// Response message on the sync protocol.
#[derive(Encode, Decode, Clone, Debug)]
pub enum SyncResponse {
    Blocks(Vec<PrismBlock>),
    /// Answer to `SyncRequest::GetStatus`: read straight off `PrismChain`'s
    /// public fields, no dedicated DB index needed (B-7 already keeps the
    /// in-memory DAG complete). `voter_tips` is one hash per voter chain
    /// (chain id = index); `unreferenced_proposers`/`unreferenced_tx_blocks`
    /// are exactly the DAG frontier a backfilling peer needs to walk
    /// backward from.
    Status {
        proposer_best_level: u64,
        voter_tips: Vec<H256>,
        unreferenced_proposers: Vec<H256>,
        unreferenced_tx_blocks: Vec<H256>,
    },
}

/// Announcement on the blocks notification protocol.
#[derive(Encode, Decode, Clone, Debug)]
pub enum BlockAnnouncement {
    /// Full block (used when it fits in the notification budget).
    Full(PrismBlock),
    /// Hash-only announcement; peer can fetch via sync if they want it.
    Hash(H256),
}

/// Outcome of processing a received block announcement.
pub struct ReceiveOutcome {
    /// Blocks to re-gossip to connected peers.
    pub to_gossip: Vec<PrismBlock>,
    /// Hashes to request from the announcing peer (missing refs).
    pub to_fetch: Vec<H256>,
    /// AF-1: threaded straight from `InsertOutcome::may_confirm` -- true if
    /// this block's acceptance might have advanced confirmation for some
    /// level, so the caller should wake the bridge rather than let it wait
    /// out its poll interval.
    pub may_confirm: bool,
    /// N-2: the announced block failed `validate_block`; the caller should
    /// penalise whoever sent it.
    pub invalid: bool,
}

/// Process an incoming PrismBlock announcement.
/// Validates structurally, then delegates to the chain state machine.
pub fn handle_announcement(
    announcement: BlockAnnouncement,
    params: &Params,
    seen: &mut SeenCache,
    chain: &mut argonaut_prism_chain::PrismChain,
) -> ReceiveOutcome {
    let block = match announcement {
        BlockAnnouncement::Full(b) => b,
        BlockAnnouncement::Hash(_) => {
            // Hash-only: caller should issue a sync request; nothing to do here.
            return ReceiveOutcome { to_gossip: vec![], to_fetch: vec![], may_confirm: false, invalid: false };
        }
    };

    let hash = argonaut_primitives_prism::block_hash(&block.header);
    if seen.contains(&hash) {
        return ReceiveOutcome { to_gossip: vec![], to_fetch: vec![], may_confirm: false, invalid: false };
    }

    // N-3: insert into `seen` only once the block validates. The hash covers
    // the header only, so a relayed header with a corrupt proof would
    // otherwise mark the genuine block as seen and censor it.
    if validate_block(&block, params).is_err() {
        return ReceiveOutcome { to_gossip: vec![], to_fetch: vec![], may_confirm: false, invalid: true };
    }
    seen.insert(hash);

    let outcome = chain.insert_block(block.clone());
    // N-3: an orphan the chain evicted can never resolve; forget it so a
    // later re-gossip is processed instead of dropped as a duplicate.
    for evicted in chain.take_evicted_orphans() {
        seen.remove(&evicted);
    }
    ReceiveOutcome {
        to_gossip: vec![block],
        to_fetch: outcome.missing,
        may_confirm: outcome.may_confirm,
        invalid: false,
    }
}

pub mod wire;

#[cfg(test)]
mod tests;
