//! Real `sc-network` transport for the two protocols declared in `lib.rs`:
//! `{id}/prism/blocks/1` (notifications, flood gossip) and
//! `{id}/prism/sync/1` (request/response, orphan/catch-up fetch), where `{id}`
//! is `/{genesis_hash_hex}/{consensus_params_hash_hex}` (D-5, see
//! `PrismProtocolNames`).
//!
//! Protocol *config* construction (`blocks_protocol_config`/`sync_protocol_config`)
//! must run before `sc_service::build_network` is called -- see
//! `sc_network::config::FullNetworkConfiguration::add_notification_protocol`/
//! `add_request_response_protocol`, which take these configs by value and are
//! consumed when the network object is actually built. This mirrors exactly how
//! `sc_consensus_grandpa::grandpa_peers_set_config` and
//! `sc_network_transactions::TransactionsHandlerPrototype::new` build their own
//! protocol configs, generic over `N: NetworkBackend` so it works with either
//! network backend (`NetworkWorker`/libp2p or `Litep2pNetworkBackend`) the node
//! is started with.
use crate::{handle_announcement, BlockAnnouncement, PrismProtocolNames, SeenCache, SyncRequest, SyncResponse};
use argonaut_primitives_prism::{block_hash, H256};
use argonaut_prism_chain::PrismChain;
use argonaut_prism_db::PrismDb;
use parity_scale_codec::{Decode, Encode};
use sc_network::{
    config::{
        IncomingRequest, NonReservedPeerMode, NotificationService, OutgoingResponse, SetConfig,
    },
    service::traits::{NetworkBackend, NetworkService as NetworkServiceTrait, NotificationEvent, ValidationResult},
    IfDisconnected, NetworkRequest, NotificationMetrics, PeerId, ProtocolName, ReputationChange,
    RequestFailure,
};
use futures::{future::BoxFuture, stream::FuturesUnordered, FutureExt};
use sp_runtime::traits::Block as BlockT;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;

/// N-2: max hashes honoured in one `GetBlocks`. Honest callers send at most 64
/// (`backfill`'s BATCH); a ~32k-hash request could otherwise make us
/// allocate ~1 GB of blocks.
pub const MAX_GET_BLOCKS_HASHES: usize = 128;
/// N-2: byte budget for one `Blocks` response (the protocol's response limit
/// is 16 MiB; leave headroom for the SCALE envelope).
pub const MAX_RESPONSE_BYTES: usize = 12 * 1024 * 1024;

/// N-2: reputation costs. Small relative to sc-network's ban threshold so a
/// single glitch doesn't ban a peer, but repeat offenders do.
const REP_BAD_REQUEST: ReputationChange =
    ReputationChange::new(-(1 << 12), "prism: malformed or oversized sync request");
const REP_INVALID_BLOCK: ReputationChange = ReputationChange::new(-(1 << 14), "prism: invalid block");
const REP_TIMEOUT: ReputationChange = ReputationChange::new(-(1 << 8), "prism: sync request timeout");

/// N-6: how long a hash a peer failed to serve stays in that peer's
/// "can't serve" negative cache, and the per-peer cap on the cache.
pub const CANT_SERVE_TTL: std::time::Duration = std::time::Duration::from_secs(600);
pub const CANT_SERVE_CAP_PER_PEER: usize = 20_000;

/// N-6: per-peer negative cache of hashes the peer was asked for and never
/// delivered (e.g. history a `--prism-prune` peer dropped). Orphan-ancestor
/// refs are not re-sent to a peer that recently failed to serve them, so a
/// pruning peer isn't asked for ~1.6k hashes every 30s resync; they keep
/// going to peers (e.g. the archive node) that haven't failed.
#[derive(Default)]
pub struct CantServe {
    by_peer: HashMap<PeerId, HashMap<H256, std::time::Instant>>,
}

impl CantServe {
    pub fn record(&mut self, peer: PeerId, h: H256, now: std::time::Instant) {
        let m = self.by_peer.entry(peer).or_default();
        if m.len() >= CANT_SERVE_CAP_PER_PEER && !m.contains_key(&h) {
            m.retain(|_, t| now.duration_since(*t) < CANT_SERVE_TTL);
            if m.len() >= CANT_SERVE_CAP_PER_PEER {
                return;
            }
        }
        m.insert(h, now);
    }

    pub fn is_blocked(&self, peer: &PeerId, h: &H256, now: std::time::Instant) -> bool {
        self.by_peer
            .get(peer)
            .and_then(|m| m.get(h))
            .map_or(false, |t| now.duration_since(*t) < CANT_SERVE_TTL)
    }

    pub fn forget_peer(&mut self, peer: &PeerId) {
        self.by_peer.remove(peer);
    }
}

/// N-2: answer a `GetBlocks`. `Err(())` = bad request (too many hashes).
/// Dedups (order-preserving) and stops adding blocks once the encoded size
/// would exceed `MAX_RESPONSE_BYTES`.
pub fn serve_get_blocks(
    hashes: Vec<H256>,
    get: impl FnMut(&H256) -> Option<argonaut_primitives_prism::PrismBlock>,
) -> Result<Vec<argonaut_primitives_prism::PrismBlock>, ()> {
    serve_get_blocks_with_budget(hashes, get, MAX_RESPONSE_BYTES)
}

pub(crate) fn serve_get_blocks_with_budget(
    hashes: Vec<H256>,
    mut get: impl FnMut(&H256) -> Option<argonaut_primitives_prism::PrismBlock>,
    budget: usize,
) -> Result<Vec<argonaut_primitives_prism::PrismBlock>, ()> {
    if hashes.len() > MAX_GET_BLOCKS_HASHES {
        return Err(());
    }
    let mut uniq = HashSet::new();
    let mut out = Vec::new();
    let mut bytes = 0usize;
    for h in hashes {
        if !uniq.insert(h) {
            continue;
        }
        let Some(block) = get(&h) else { continue };
        bytes = bytes.saturating_add(parity_scale_codec::Encode::encoded_size(&block));
        if bytes > budget {
            break;
        }
        out.push(block);
    }
    Ok(out)
}
use std::sync::{Arc, Mutex};

/// N-1: at most this many sync requests in flight to any single peer.
const MAX_IN_FLIGHT_PER_PEER: usize = 2;
/// N-1: global cap on sync requests in flight across all peers.
const MAX_IN_FLIGHT_TOTAL: usize = 32;
/// Hashes asked for per backfill round (well under `MAX_GET_BLOCKS_HASHES`).
const BACKFILL_BATCH: usize = 64;
/// Rounds a hash may go undelivered by a peer before backfill drops it.
const BACKFILL_MAX_ROUNDS_MISSING: u32 = 5;

/// N-1: concurrency bookkeeping for outstanding requests, per key (peer) and
/// globally. Pure (no I/O) so it is unit-testable; `K` is `PeerId` in the
/// worker.
pub(crate) struct InFlightLimiter<K> {
    per_peer: HashMap<K, usize>,
    total: usize,
    max_per_peer: usize,
    max_total: usize,
}

impl<K: Hash + Eq + Copy> InFlightLimiter<K> {
    pub(crate) fn new(max_per_peer: usize, max_total: usize) -> Self {
        InFlightLimiter { per_peer: HashMap::new(), total: 0, max_per_peer, max_total }
    }

    /// Reserve a slot for `peer`; `false` (and no state change) if either the
    /// per-peer or the global cap is reached.
    pub(crate) fn try_acquire(&mut self, peer: K) -> bool {
        if self.total >= self.max_total {
            return false;
        }
        let held = self.per_peer.get(&peer).copied().unwrap_or(0);
        if held >= self.max_per_peer {
            return false;
        }
        self.per_peer.insert(peer, held + 1);
        self.total += 1;
        true
    }

    /// Free a slot previously taken with `try_acquire`. Releasing a peer with
    /// no slots held is a no-op.
    pub(crate) fn release(&mut self, peer: &K) {
        if let Some(n) = self.per_peer.get_mut(peer) {
            *n -= 1;
            self.total -= 1;
            if *n == 0 {
                self.per_peer.remove(peer);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn total(&self) -> usize {
        self.total
    }
}

/// N-1: the state of one peer's iterative backfill, advanced one request at a
/// time by the worker loop instead of by a blocking `while` loop. Pure.
pub(crate) struct BackfillState {
    /// hash -> number of rounds it was requested but not delivered.
    pending: HashMap<H256, u32>,
    /// The batch currently in flight.
    batch: Vec<H256>,
}

impl BackfillState {
    pub(crate) fn new(seed: Vec<H256>) -> Self {
        BackfillState { pending: seed.into_iter().map(|h| (h, 0)).collect(), batch: Vec::new() }
    }

    /// Pick the next batch to request (and remember it as in flight), or
    /// `None` when nothing is pending.
    pub(crate) fn next_batch(&mut self) -> Option<Vec<H256>> {
        if self.pending.is_empty() {
            return None;
        }
        let batch: Vec<H256> = self.pending.keys().take(BACKFILL_BATCH).copied().collect();
        self.batch = batch.clone();
        Some(batch)
    }

    /// Peer unreachable this round: drop the batch rather than spin on a dead
    /// peer; a live peer re-advertises via the next periodic status check.
    pub(crate) fn drop_batch(&mut self) {
        for h in self.batch.drain(..) {
            self.pending.remove(&h);
        }
    }

    /// A requested block arrived.
    pub(crate) fn deliver(&mut self, hash: &H256) {
        self.pending.remove(hash);
    }

    /// A delivered block is itself missing `hash`.
    pub(crate) fn add_missing(&mut self, hash: H256) {
        self.pending.entry(hash).or_insert(0);
    }

    /// End of round: every batch hash the peer did not return gets a retry
    /// strike and is dropped after `BACKFILL_MAX_ROUNDS_MISSING`. Returns the
    /// hashes dropped this round (the caller records them in the N-6
    /// `CantServe` cache).
    pub(crate) fn finish_round(&mut self, returned: &HashSet<H256>) -> Vec<H256> {
        let mut dropped = Vec::new();
        for h in self.batch.drain(..) {
            if !returned.contains(&h) {
                let retries = self.pending.entry(h).or_insert(0);
                *retries += 1;
                if *retries > BACKFILL_MAX_ROUNDS_MISSING {
                    self.pending.remove(&h);
                    dropped.push(h);
                }
            }
        }
        dropped
    }

    pub(crate) fn is_done(&self) -> bool {
        self.pending.is_empty()
    }
}

/// What an in-flight sync request was for.
enum JobKind {
    /// `GetBlocks` for these missing refs of a just-received block.
    Fetch(Vec<H256>),
    /// `GetStatus`, to seed a backfill.
    Status,
    /// One `GetBlocks` round of the peer's `BackfillState`.
    Backfill,
}

/// Completion of one sync request; `response` is `None` on any failure.
struct JobDone {
    peer: PeerId,
    kind: JobKind,
    response: Option<Vec<u8>>,
}

/// Build the blocks notification protocol config + its
/// `NotificationService` handle.
///
/// GRANDPA and the transactions protocol both register with zero dedicated
/// peer slots (`in_peers`/`out_peers` = 0, `Deny` non-reserved) and instead
/// mirror whichever peers the *default* sync protocol is already connected to,
/// by calling `NetworkPeers::add_peers_to_reserved_set` as sync peers come and
/// go. Replicating that mirroring is out of scope for this rehearsal, so this
/// protocol manages its own independent peer slots instead (`Accept` mode, a
/// generous slot budget) -- simpler, and sufficient for gossiping between the
/// small number of peers a devnet actually has.
pub fn blocks_protocol_config<B, N>(
    names: &PrismProtocolNames,
    metrics: NotificationMetrics,
    peer_store_handle: Arc<dyn sc_network::config::PeerStoreProvider>,
) -> (N::NotificationProtocolConfig, Box<dyn NotificationService>)
where
    B: BlockT + 'static,
    N: NetworkBackend<B, <B as BlockT>::Hash>,
{
    N::notification_config(
        names.blocks.clone(),
        Vec::new(),
        1024 * 1024,
        None,
        SetConfig {
            in_peers: 25,
            out_peers: 25,
            reserved_nodes: Vec::new(),
            non_reserved_mode: NonReservedPeerMode::Accept,
        },
        metrics,
        peer_store_handle,
    )
}

/// Build the sync request/response protocol config. The
/// caller keeps the returned `IncomingRequest` receiver to answer requests
/// (see `PrismNetworkWorker::run`'s handling below).
pub fn sync_protocol_config<B, N>(
    names: &PrismProtocolNames,
    inbound_queue: async_channel::Sender<IncomingRequest>,
) -> N::RequestResponseProtocolConfig
where
    B: BlockT + 'static,
    N: NetworkBackend<B, <B as BlockT>::Hash>,
{
    N::request_response_config(
        names.sync.clone(),
        Vec::new(),
        1024 * 1024,
        16 * 1024 * 1024,
        std::time::Duration::from_secs(20),
        Some(inbound_queue),
    )
}

/// Drives both protocols for a running node: gossips/validates/inserts blocks
/// received over the blocks protocol, answers the sync protocol
/// requests from `db`, and floods newly-mined blocks (received over
/// `mined_blocks`) to connected peers.
pub struct PrismNetworkWorker {
    notification_service: Box<dyn NotificationService>,
    sync_requests: async_channel::Receiver<IncomingRequest>,
    mined_blocks: futures::channel::mpsc::UnboundedReceiver<argonaut_primitives_prism::PrismBlock>,
    network: Arc<dyn NetworkServiceTrait>,
    chain: Arc<Mutex<PrismChain>>,
    db: Arc<PrismDb>,
    /// AF-1: signaled whenever an accepted block's `may_confirm` comes back
    /// true, so `node/src/bridge.rs`'s bridge task can wake immediately
    /// instead of waiting out a fixed poll interval. Shared with (constructed
    /// by) the caller, which also hands the same `Arc` to the bridge.
    confirmation_notify: Arc<tokio::sync::Notify>,
    seen: SeenCache,
    peers: HashSet<PeerId>,
    /// N-6: see `CantServe`.
    cant_serve: CantServe,
    /// D-5: the genesis/params-bound sync protocol name outbound requests use.
    sync_protocol: ProtocolName,
    /// N-1: outstanding outbound sync requests, polled concurrently with the
    /// rest of the loop (they borrow nothing from the worker) so a slow peer
    /// only delays its own request, never gossip or request serving.
    jobs: FuturesUnordered<BoxFuture<'static, JobDone>>,
    limiter: InFlightLimiter<PeerId>,
    /// Hashes with a `Fetch` request in flight (avoids duplicate requests).
    fetching: HashSet<H256>,
    /// Peers with a `GetStatus` request in flight.
    status_in_flight: HashSet<PeerId>,
    /// At most one iterative backfill per peer.
    backfills: HashMap<PeerId, BackfillState>,
}

impl PrismNetworkWorker {
    pub fn new(
        protocol_names: &PrismProtocolNames,
        notification_service: Box<dyn NotificationService>,
        sync_requests: async_channel::Receiver<IncomingRequest>,
        network: Arc<dyn NetworkServiceTrait>,
        chain: Arc<Mutex<PrismChain>>,
        db: Arc<PrismDb>,
        confirmation_notify: Arc<tokio::sync::Notify>,
    ) -> (Self, futures::channel::mpsc::UnboundedSender<argonaut_primitives_prism::PrismBlock>) {
        let (mined_tx, mined_blocks) = futures::channel::mpsc::unbounded();
        (
            PrismNetworkWorker {
                notification_service,
                sync_requests,
                mined_blocks,
                network,
                chain,
                db,
                confirmation_notify,
                seen: SeenCache::new(),
                peers: HashSet::new(),
                cant_serve: CantServe::default(),
                sync_protocol: protocol_names.sync.clone(),
                jobs: FuturesUnordered::new(),
                limiter: InFlightLimiter::new(MAX_IN_FLIGHT_PER_PEER, MAX_IN_FLIGHT_TOTAL),
                fetching: HashSet::new(),
                status_in_flight: HashSet::new(),
                backfills: HashMap::new(),
            },
            mined_tx,
        )
    }

    /// Flood `block` to every currently-connected peer. Harmless if it echoes
    /// back to whoever sent it to us -- their own `seen` cache (via
    /// `handle_announcement`) drops the duplicate silently.
    fn gossip(&mut self, block: &argonaut_primitives_prism::PrismBlock) {
        let bytes = BlockAnnouncement::Full(block.clone()).encode();
        for peer in self.peers.iter().copied().collect::<Vec<_>>() {
            self.notification_service.send_sync_notification(&peer, bytes.clone());
        }
    }

    /// Ask `from` (the peer who announced something we're missing refs for)
    /// to send us the missing blocks, and insert whatever comes back.
    ///
    /// N-1: this only *starts* the request (subject to the in-flight limits);
    /// the response is handled by `handle_job_done` when it completes. A
    /// refused or failed fetch is not retried here: the periodic resync
    /// re-requests anything still missing (`orphan_missing_refs`).
    fn start_fetch(&mut self, from: PeerId, missing: Vec<H256>) {
        // N-2: stay under the server's per-request hash cap. `insert` returns
        // false for hashes already being fetched (or duplicated in `missing`).
        let wanted: Vec<H256> = missing
            .into_iter()
            .take(MAX_GET_BLOCKS_HASHES)
            .filter(|h| self.fetching.insert(*h))
            .collect();
        if wanted.is_empty() {
            return;
        }
        let request = SyncRequest::GetBlocks(wanted.clone()).encode();
        if !self.spawn_request(from, JobKind::Fetch(wanted.clone()), request) {
            for h in &wanted {
                self.fetching.remove(h);
            }
            log::debug!(target: "prism", "fetch from {from} deferred: in-flight limit reached");
        }
    }

    /// N-1: start one sync request to `peer` as a concurrently polled job.
    /// Returns `false` (nothing started) if the per-peer or global in-flight
    /// limit is reached. The future owns everything it needs, so it is
    /// `'static` and `Send`.
    fn spawn_request(&mut self, peer: PeerId, kind: JobKind, request: Vec<u8>) -> bool {
        if !self.limiter.try_acquire(peer) {
            return false;
        }
        let network = self.network.clone();
        let protocol = self.sync_protocol.clone();
        self.jobs.push(
            async move {
                let response = sync_request(&network, protocol, peer, request).await;
                JobDone { peer, kind, response }
            }
            .boxed(),
        );
        true
    }

    /// N-1: apply the result of a finished request (all the state mutation
    /// the old inline `.await`s used to do after each round-trip).
    fn handle_job_done(&mut self, done: JobDone) {
        let JobDone { peer, kind, response } = done;
        self.limiter.release(&peer);
        match kind {
            JobKind::Fetch(hashes) => {
                for h in &hashes {
                    self.fetching.remove(h);
                }
                let Some(response) = response else { return };
                let Ok(SyncResponse::Blocks(blocks)) = SyncResponse::decode(&mut response.as_slice()) else {
                    return;
                };
                for block in blocks {
                    self.process(BlockAnnouncement::Full(block), Some(peer));
                }
            }
            JobKind::Status => {
                self.status_in_flight.remove(&peer);
                let Some(response) = response else { return };
                self.begin_backfill(peer, response);
            }
            JobKind::Backfill => self.continue_backfill(peer, response),
        }
    }

    /// Shared path for both self-mined and network-received blocks: validate,
    /// insert, gossip onward, and chase any refs it's still missing.
    fn process(&mut self, announcement: BlockAnnouncement, source: Option<PeerId>) {
        let outcome = {
            let mut chain = self.chain.lock().expect("PrismChain mutex poisoned");
            // B-2: read the *live* (possibly retargeted) params straight off
            // `chain` rather than this worker's own frozen copy -- otherwise,
            // once `DifficultyRetarget` moves `f_v`/`f_t`/`f_p`, this
            // validation path would keep checking incoming blocks' sortition
            // consistency against stale thresholds, either rejecting validly
            // mined blocks or misclassifying their content type.
            let params = chain.params.clone();
            handle_announcement(announcement, &params, &mut self.seen, &mut chain)
        };
        if outcome.invalid {
            if let Some(peer) = source {
                self.network.report_peer(peer, REP_INVALID_BLOCK);
            }
        }
        if outcome.may_confirm {
            // AF-1: wake the bridge immediately rather than making it wait
            // out its own poll interval -- `notify_one` stores a permit if
            // nothing is waiting yet, so this is safe regardless of which
            // task reaches its side of the handshake first.
            self.confirmation_notify.notify_one();
        }
        for block in &outcome.to_gossip {
            log::info!(
                target: "prism",
                "accepted block {:?} (source: {})",
                block_hash(&block.header),
                source.map(|p| p.to_string()).unwrap_or_else(|| "self-mined".into()),
            );
            self.gossip(block);
        }
        if let Some(peer) = source {
            self.start_fetch(peer, outcome.to_fetch);
        }
    }

    /// N-2: also returns the reputation changes to apply to the requester.
    fn answer_sync_request(&self, payload: &[u8]) -> (Result<Vec<u8>, ()>, Vec<ReputationChange>) {
        let Ok(request) = SyncRequest::decode(&mut &payload[..]) else {
            return (Err(()), vec![REP_BAD_REQUEST]);
        };
        match request {
            SyncRequest::GetBlocks(hashes) => {
                match serve_get_blocks(hashes, |h| self.db.get_block(h).ok().flatten()) {
                    Ok(blocks) => (Ok(SyncResponse::Blocks(blocks).encode()), Vec::new()),
                    Err(()) => (Err(()), vec![REP_BAD_REQUEST]),
                }
            }
            SyncRequest::GetStatus => {
                let chain = self.chain.lock().expect("PrismChain mutex poisoned");
                (Ok(SyncResponse::Status {
                    proposer_best_level: chain.proposer_best_level,
                    voter_tips: chain.voter_tips.iter().map(|(h, _)| *h).collect(),
                    unreferenced_proposers: chain.unreferenced_proposers.iter().copied().collect(),
                    unreferenced_tx_blocks: chain.unreferenced_tx_blocks.iter().copied().collect(),
                }
                .encode()), Vec::new())
            }
        }
    }

    /// B-6: ask `peer` for its DAG frontier and, for anything in it we don't
    /// already have, kick off `backfill`. Filtering against
    /// `PrismChain::has_block` (rather than e.g. this worker's own `seen`
    /// cache) is what makes this safe across restarts: `seen` starts empty
    /// on every new `PrismNetworkWorker`, but `has_block` reads the
    /// replay-restored chain state directly, so a restarted node doesn't
    /// re-request blocks it already recovered via `PrismChain::with_db`.
    ///
    /// B-18: the frontier-derived seed alone is not enough -- `has_block` is
    /// true for orphans, so once gossip has delivered the tips the seed is
    /// empty forever while the orphans' ancestors are still missing. The seed
    /// is therefore also extended with `PrismChain::orphan_missing_refs`.
    /// Because this runs on every 30s resync tick for every peer, an ancestor
    /// is re-requested until it resolves -- but N-6: a ref a peer failed to
    /// serve (`backfill` dropped it after `MAX_ROUNDS_MISSING`) goes into that
    /// peer's `cant_serve` negative cache and is not re-sent to it for
    /// `CANT_SERVE_TTL`, while peers that haven't failed (e.g. the archive
    /// node) still get it every tick.
    ///
    /// N-1: only starts the `GetStatus` request; `begin_backfill` runs when
    /// it completes. Skipped if this peer already has a status request or a
    /// backfill in progress (the 30s resync would otherwise stack them).
    fn start_status(&mut self, peer: PeerId) {
        if self.status_in_flight.contains(&peer) || self.backfills.contains_key(&peer) {
            return;
        }
        if self.spawn_request(peer, JobKind::Status, SyncRequest::GetStatus.encode()) {
            self.status_in_flight.insert(peer);
        }
    }

    /// Second half of the B-6 status check: `response` is `peer`'s answer to
    /// `GetStatus`. Build the seed and start a `BackfillState` for `peer`.
    fn begin_backfill(&mut self, peer: PeerId, response: Vec<u8>) {
        let Ok(SyncResponse::Status { voter_tips, unreferenced_proposers, unreferenced_tx_blocks, .. }) =
            SyncResponse::decode(&mut response.as_slice())
        else {
            return;
        };

        let (seed, frontier_n, orphan_n): (Vec<H256>, usize, usize) = {
            let chain = self.chain.lock().expect("PrismChain mutex poisoned");
            let mut seed: Vec<H256> = voter_tips
                .iter()
                .chain(unreferenced_proposers.iter())
                .chain(unreferenced_tx_blocks.iter())
                .filter(|h| !chain.has_block(h))
                .copied()
                .collect();
            let frontier_n = seed.len();
            let mut in_seed: HashSet<H256> = seed.iter().copied().collect();
            let now = std::time::Instant::now();
            for h in chain.orphan_missing_refs() {
                // N-6: skip refs this peer already failed to serve.
                if self.cant_serve.is_blocked(&peer, &h, now) {
                    continue;
                }
                if in_seed.insert(h) {
                    seed.push(h);
                }
            }
            let orphan_n = seed.len() - frontier_n;
            (seed, frontier_n, orphan_n)
        };
        if seed.is_empty() {
            return;
        }
        log::info!(
            target: "prism",
            "backfill: {frontier_n} unknown hash(es) + {orphan_n} orphan ancestor(s) from {peer}"
        );
        self.backfills.insert(peer, BackfillState::new(seed));
        self.advance_backfill(peer);
    }

    /// Iteratively resolve the seed and everything it transitively depends on
    /// from `peer`, in batches of `BACKFILL_BATCH`, retrying a bounded number
    /// of rounds (`BACKFILL_MAX_ROUNDS_MISSING`) before dropping a hash a peer
    /// never actually delivers. Each returned block is inserted via
    /// `insert_backfill_block`, which -- unlike `process` -- never re-gossips
    /// (a fresh/long-offline node backfilling years of history shouldn't
    /// flood it back out to everyone else).
    ///
    /// N-1: the old `while` loop is now a state machine: this sends the next
    /// batch of the peer's `BackfillState` as a job, and `continue_backfill`
    /// calls it again when the response arrives.
    fn advance_backfill(&mut self, peer: PeerId) {
        let Some(state) = self.backfills.get_mut(&peer) else { return };
        let Some(batch) = state.next_batch() else {
            self.backfills.remove(&peer);
            return;
        };
        let request = SyncRequest::GetBlocks(batch).encode();
        if !self.spawn_request(peer, JobKind::Backfill, request) {
            // Can't happen in practice (the slot the finished job released is
            // free) -- but if it does, drop the session; the next resync tick
            // restarts it.
            self.backfills.remove(&peer);
        }
    }

    /// One backfill round finished: `response` is `None` if the peer was
    /// unreachable (batch dropped), else the raw `GetBlocks` response.
    fn continue_backfill(&mut self, peer: PeerId, response: Option<Vec<u8>>) {
        // Taken out of the map while blocks are inserted (`insert_backfill_block`
        // needs `&mut self`); put back below if work remains.
        let Some(mut state) = self.backfills.remove(&peer) else { return };
        match response {
            None => state.drop_batch(),
            Some(response) => {
                let blocks = match SyncResponse::decode(&mut response.as_slice()) {
                    Ok(SyncResponse::Blocks(blocks)) => blocks,
                    _ => Vec::new(),
                };
                let mut returned = HashSet::new();
                for block in blocks {
                    let hash = block_hash(&block.header);
                    returned.insert(hash);
                    state.deliver(&hash);
                    for missing in self.insert_backfill_block(block) {
                        state.add_missing(missing);
                    }
                }
                let now = std::time::Instant::now();
                for h in state.finish_round(&returned) {
                    // N-6: this peer answered but never delivered `h`.
                    self.cant_serve.record(peer, h, now);
                }
            }
        }
        if state.is_done() {
            return;
        }
        self.backfills.insert(peer, state);
        self.advance_backfill(peer);
    }

    /// Validate+insert a single backfilled block without gossiping it.
    /// Returns any refs it's still missing, so the caller can fold them
    /// back into its own pending queue -- this is the iterative-work-queue
    /// analogue of `process`'s recursive `fetch`.
    fn insert_backfill_block(&mut self, block: argonaut_primitives_prism::PrismBlock) -> Vec<H256> {
        let outcome = {
            let mut chain = self.chain.lock().expect("PrismChain mutex poisoned");
            let params = chain.params.clone();
            handle_announcement(BlockAnnouncement::Full(block), &params, &mut self.seen, &mut chain)
        };
        if outcome.may_confirm {
            self.confirmation_notify.notify_one();
        }
        for block in &outcome.to_gossip {
            log::info!(target: "prism", "backfilled block {:?}", block_hash(&block.header));
        }
        outcome.to_fetch
    }

    pub async fn run(mut self) {
        // B-6: slow periodic re-check so a node that's long-offline (or that
        // missed backfilling everything on first connect, e.g. a peer that
        // was itself still catching up) eventually converges without
        // needing a fresh `NotificationStreamOpened` event.
        let mut resync = tokio::time::interval(std::time::Duration::from_secs(30));
        resync.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            futures::select! {
                event = self.notification_service.next_event().fuse() => {
                    let Some(event) = event else { return };
                    match event {
                        NotificationEvent::ValidateInboundSubstream { peer, result_tx, .. } => {
                            log::info!(target: "prism", "validating inbound substream from {peer}");
                            let _ = result_tx.send(ValidationResult::Accept);
                        }
                        NotificationEvent::NotificationStreamOpened { peer, .. } => {
                            log::info!(target: "prism", "substream opened with {peer}");
                            self.peers.insert(peer);
                            self.start_status(peer);
                        }
                        NotificationEvent::NotificationStreamClosed { peer } => {
                            log::info!(target: "prism", "substream closed with {peer}");
                            self.peers.remove(&peer);
                            self.cant_serve.forget_peer(&peer);
                            // N-1: abandon any backfill session; in-flight
                            // requests still complete and release their slots.
                            self.backfills.remove(&peer);
                        }
                        NotificationEvent::NotificationReceived { peer, notification } => {
                            if let Ok(announcement) = BlockAnnouncement::decode(&mut notification.as_slice()) {
                                self.process(announcement, Some(peer));
                            }
                        }
                    }
                }
                request = self.sync_requests.recv().fuse() => {
                    let Ok(IncomingRequest { payload, pending_response, .. }) = request else { return };
                    let (result, reputation_changes) = self.answer_sync_request(&payload);
                    let _ = pending_response.send(OutgoingResponse {
                        result,
                        reputation_changes,
                        sent_feedback: None,
                    });
                }
                mined = futures::stream::StreamExt::next(&mut self.mined_blocks).fuse() => {
                    let Some(block) = mined else { continue };
                    self.process(BlockAnnouncement::Full(block), None);
                }
                // N-1: completed outbound requests. `select_next_some` makes
                // this branch inert while `jobs` is empty (a `next()` on an
                // empty `FuturesUnordered` would resolve to `None` forever).
                done = futures::stream::StreamExt::select_next_some(&mut self.jobs) => {
                    self.handle_job_done(done);
                }
                _ = resync.tick().fuse() => {
                    for peer in self.peers.iter().copied().collect::<Vec<_>>() {
                        self.start_status(peer);
                    }
                }
            }
        }
    }
}

/// B-8: send a sync-protocol request via `start_request`
/// (callback-based) rather than the trait's async `request` wrapper --
/// `Litep2pNetworkService::request` is a bare `unimplemented!()` (see
/// `sc-network`'s litep2p backend source), so every call site that used it
/// only worked under `--network-backend libp2p`. `start_request` is
/// implemented identically by both backends (the libp2p backend's own
/// `request` is itself just `start_request` + awaiting the same kind of
/// oneshot), so routing through it here makes both backends interchangeable.
///
/// Deliberately a free function taking `&Arc<dyn NetworkServiceTrait>`
/// rather than a `&self` method on `PrismNetworkWorker`: an `async fn(&self)`
/// held across its own internal `.await` requires `PrismNetworkWorker: Sync`
/// for the *caller's* future to stay `Send` (needed for
/// `SpawnTaskHandle::spawn`), and `PrismNetworkWorker` isn't `Sync` --
/// `notification_service: Box<dyn NotificationService>` isn't. `network`
/// alone is `Arc<dyn NetworkServiceTrait>`, which is `Send + Sync` (it's
/// already shared across many independently-spawned tasks in
/// `node/src/service.rs`), so borrowing only that field avoids dragging the
/// non-`Sync` field into the borrow.
///
/// Returns `None` uniformly for every failure mode (unreachable peer,
/// protocol mismatch, dropped channel) -- callers already treat "no
/// response" as "nothing to do this round," not an error worth
/// distinguishing.
async fn sync_request(
    network: &Arc<dyn NetworkServiceTrait>,
    protocol: ProtocolName,
    peer: PeerId,
    payload: Vec<u8>,
) -> Option<Vec<u8>> {
    let (tx, rx) = futures::channel::oneshot::channel();
    network.start_request(
        peer,
        protocol,
        payload,
        None,
        tx,
        IfDisconnected::ImmediateError,
    );
    match rx.await {
        Ok(Ok((response, _))) => Some(response),
        // N-2: only a timeout is the peer's fault; unreachable/refused isn't.
        Ok(Err(RequestFailure::Network(sc_network::request_responses::OutboundFailure::Timeout))) => {
            network.report_peer(peer, REP_TIMEOUT);
            None
        }
        _ => None,
    }
}
