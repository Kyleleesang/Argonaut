use crate::bridge::{run_prism_bridge, PrismBridgeVerifier};
use futures::FutureExt;
use argonaut_primitives_prism::Params as PrismParams;
use argonaut_prism_chain::PrismChain;
use argonaut_prism_db::PrismDb;
use argonaut_prism_miner::{build_template, PrismMiner};
use argonaut_prism_network::wire::{blocks_protocol_config, sync_protocol_config, PrismNetworkWorker};
use argonaut_prism_network::{consensus_params_hash, PrismProtocolNames};
use argonaut_runtime::{self, opaque::Block, RuntimeApi};
use parity_scale_codec::Encode;
use rand_core::{OsRng, RngCore};
use sc_client_api::Backend;
use sc_consensus::import_queue::{BasicQueue, BoxBlockImport};
use sc_service::{error::Error as ServiceError, Configuration, TaskManager};
use sc_telemetry::{Telemetry, TelemetryWorker};
use sp_blockchain::HeaderBackend;
use sc_transaction_pool_api::{InPoolTransaction, OffchainTransactionPoolFactory, TransactionPool};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

/// Host function set for the wasm executor.
type HostFunctions = (
    sp_io::SubstrateHostFunctions,
    argonaut_primitives_falcon::falcon_crypto::HostFunctions,
    // Implementation D: native bao-tree slice verification (D.3.3).
    argonaut_primitives_storage::bao_proof::HostFunctions,
);

pub type FullClient =
    sc_service::TFullClient<Block, RuntimeApi, sc_executor::WasmExecutor<HostFunctions>>;
type FullBackend = sc_service::TFullBackend<Block>;
type FullSelectChain = sc_consensus::LongestChain<FullBackend, Block>;


pub type Service = sc_service::PartialComponents<
    FullClient,
    FullBackend,
    FullSelectChain,
    sc_consensus::DefaultImportQueue<Block>,
    sc_transaction_pool::TransactionPoolHandle<Block, FullClient>,
    Option<Telemetry>,
>;

pub fn new_partial(config: &Configuration) -> Result<Service, ServiceError> {
    let telemetry = config
        .telemetry_endpoints
        .clone()
        .filter(|x| !x.is_empty())
        .map(|endpoints| -> Result<_, sc_telemetry::Error> {
            let worker = TelemetryWorker::new(16)?;
            let telemetry = worker.handle().new_telemetry(endpoints);
            Ok((worker, telemetry))
        })
        .transpose()?;

    let executor = sc_service::new_wasm_executor::<HostFunctions>(&config.executor);
    let (client, backend, keystore_container, task_manager) =
        sc_service::new_full_parts::<Block, RuntimeApi, _>(
            config,
            telemetry.as_ref().map(|(_, telemetry)| telemetry.handle()),
            executor,
        )?;
    let client = Arc::new(client);

    let telemetry = telemetry.map(|(worker, telemetry)| {
        task_manager.spawn_handle().spawn("telemetry", None, worker.run());
        telemetry
    });

    let select_chain = sc_consensus::LongestChain::new(backend.clone());

    let transaction_pool = Arc::from(
        sc_transaction_pool::Builder::new(
            task_manager.spawn_essential_handle(),
            client.clone(),
            config.role.is_authority().into(),
        )
        .with_options(config.transaction_pool.clone())
        .with_prometheus(config.prometheus_registry())
        .build(),
    );

    // B3: the Prism bridge (`node/src/bridge.rs`) is the only block author --
    // it derives one Substrate block per confirmed Prism leader level and
    // imports it directly (bypassing this queue entirely). This queue only
    // ever sees blocks arriving over the network via ordinary Substrate block
    // sync (e.g. a node catching up after being offline). `PrismBridgeVerifier`
    // marks every such block finalized/always-best, matching how the bridge
    // itself imports self-authored blocks -- the real safety check is the
    // default `StateAction::Execute` re-executing the block against the
    // runtime, same as any other Substrate import.
    let block_import: BoxBlockImport<Block> = Box::new(client.clone());
    let import_queue = BasicQueue::new(
        PrismBridgeVerifier,
        block_import,
        None,
        &task_manager.spawn_essential_handle(),
        config.prometheus_registry(),
    );

    Ok(sc_service::PartialComponents {
        client,
        backend,
        task_manager,
        import_queue,
        keystore_container,
        select_chain,
        transaction_pool,
        other: telemetry,
    })
}

/// N-9: where the PrismDb lives. Next to the Substrate database (sibling of
/// its `full` dir, i.e. `<base>/chains/<id>/db/prism`), because
/// `PurgeChainCmd` removes `database.path().parent()` -- so purge-chain takes
/// the PrismDb with it. Falls back to `<chain config dir>/db/prism` for a
/// database source with no on-disk path.
pub fn prism_db_path(database: &sc_service::DatabaseSource, chain_config_dir: PathBuf) -> PathBuf {
    database
        .path()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| chain_config_dir.join("db"))
        .join("prism")
}

/// N-9/D-5: refuse to start, with an actionable message, when an existing
/// PrismDb was created for a different genesis, or (retargeting is off) holds
/// a persisted difficulty that differs from this chain spec's. Runs before
/// `PrismChain::with_db`, which would otherwise panic on the genesis
/// `assert_eq!` or silently let the persisted target override the spec's.
pub fn check_prism_db_matches(
    db: &PrismDb,
    params: &PrismParams,
    db_path: &Path,
) -> Result<(), String> {
    use argonaut_prism_db::columns;
    if let Ok(Some(stored)) = db.get_h256(columns::CHAIN_SPEC_GENESIS, b"current") {
        if stored != params.chain_spec_genesis {
            return Err(format!(
                "PrismDb at {db_path:?} was created for a different chain (genesis {stored:?}, \
                 this node's genesis is {:?}). Run `purge-chain` for this chain, or pass the \
                 matching `--chain` / a different `--base-path`.",
                params.chain_spec_genesis,
            ));
        }
    }
    if !params.retarget_enabled {
        if let Ok(Some(stored)) = db.get_u256(columns::CURRENT_DIFFICULTY_TARGET, b"current") {
            if stored != params.difficulty {
                return Err(format!(
                    "PrismDb at {db_path:?} holds difficulty target {stored} but the chain spec \
                     (prismDifficultyShift) gives {}; retargeting is off, so this would silently \
                     override the spec. Run `purge-chain` or restore the original chain spec.",
                    params.difficulty,
                ));
            }
        }
    }
    Ok(())
}

/// Builds a new service for a full client.
///
/// `prism_prune`/`prism_k_prune` are `--prism-prune`/`--prism-k-prune` off
/// `node/src/cli.rs`, threaded down to `run_prism_bridge` (see B5 pruning,
/// `docs/IMPLEMENTATION_AB_FIXPLAN.md`'s "Then: B5 (pruning)"). `prism_no_stage2`
/// is `--prism-no-stage2` (B-15) -- stage-2 is on by default, using the
/// chain spec's `prismBetaPercent`/`prismEpsExponent`; this flag opts back
/// out to stage-1 alone. See its doc comment in `node/src/cli.rs`.
pub fn new_full<N: sc_network::NetworkBackend<Block, <Block as sp_runtime::traits::Block>::Hash>>(
    config: Configuration,
    prism_prune: bool,
    prism_k_prune: u64,
    prism_no_stage2: bool,
) -> Result<TaskManager, ServiceError> {
    let sc_service::PartialComponents {
        client,
        backend,
        mut task_manager,
        import_queue,
        keystore_container,
        select_chain: _,
        transaction_pool,
        other: mut telemetry,
    } = new_partial(&config)?;

    let mut net_config = sc_network::config::FullNetworkConfiguration::<
        Block,
        <Block as sp_runtime::traits::Block>::Hash,
        N,
    >::new(&config.network, config.prometheus_registry().cloned());
    let metrics = N::register_notification_metrics(config.prometheus_registry());

    // B2: Prism's own gossip (blocks) and sync (orphan/catch-up fetch) protocols,
    // registered alongside the main chain's sync protocol. Config construction
    // must happen before `build_network` consumes `net_config` by value below.
    //
    // D-5: strict parse -- a missing or malformed consensus property is a
    // hard error here, not a silent fall back to the default.
    let prism_chain_spec_params =
        crate::chain_spec::prism_params_from_properties_strict(&config.chain_spec.properties())
            .map_err(ServiceError::Other)?;
    // D-5: fail fast on out-of-range consensus params (see
    // `chain_spec::validate_prism_params`).
    crate::chain_spec::validate_prism_params(&prism_chain_spec_params).map_err(ServiceError::Other)?;
    if prism_prune {
        crate::chain_spec::validate_k_prune(prism_k_prune, &prism_chain_spec_params)
            .map_err(ServiceError::Other)?;
    }

    // D-5: protocol names carry the genesis hash and a hash of the chain-spec
    // consensus params, so nodes with a different spec/params can't connect.
    // Uses the same strictly-parsed, validated params as the rest of the node.
    let prism_protocol_names = {
        let p = &prism_chain_spec_params;
        PrismProtocolNames::new(
            client.info().genesis_hash,
            &consensus_params_hash(
                p.m_voter_chains,
                p.difficulty_shift,
                p.target_interval_ms,
                p.k_deep_confirmation,
                p.beta_percent,
                p.eps_exponent,
            ),
        )
    };
    let (prism_blocks_config, prism_notification_service) = blocks_protocol_config::<Block, N>(
        &prism_protocol_names,
        metrics.clone(),
        net_config.peer_store_handle(),
    );
    net_config.add_notification_protocol(prism_blocks_config);

    let (prism_sync_tx, prism_sync_rx) = async_channel::bounded(64);
    let prism_sync_config = sync_protocol_config::<Block, N>(&prism_protocol_names, prism_sync_tx);
    net_config.add_request_response_protocol(prism_sync_config);

    let (network, system_rpc_tx, tx_handler_controller, network_starter, sync_service) =
        sc_service::build_network(sc_service::BuildNetworkParams {
            config: &config,
            net_config,
            client: client.clone(),
            transaction_pool: transaction_pool.clone(),
            spawn_handle: task_manager.spawn_handle(),
            import_queue,
            block_announce_validator_builder: None,
            // No warp sync: that mechanism piggybacks on GRANDPA's authority-set
            // proofs, which this chain doesn't have (Prism is ε-final; see B3's
            // bridge in `node/src/bridge.rs`). Full sync is fine for a devnet.
            warp_sync_config: None,
            block_relay: None,
            metrics,
        })?;

    // B1-B3: Prism runs entirely client-side (architecture guide §3.1) -- its
    // own DAG state machine, gossip/sync protocols, miner, and (B3) the bridge
    // that derives the actual Substrate chain from confirmed leader levels.
    //
    // B-16: `m_voter_chains`/starting `difficulty`/`target_interval_ms` are
    // read from the chain spec's `properties` (`node/src/chain_spec.rs`),
    // not hardcoded here -- lets a chain spec tune these per-deployment
    // without a rebuild. `retarget_enabled` stays hardcoded `false` below,
    // deliberately NOT chain-spec-driven: it's a consensus-SAFETY choice
    // (per-node difficulty retargeting can permanently split the chain --
    // see `Params::retarget_enabled`'s doc comment, B-11), not an
    // operational tuning knob a chain-spec author should be able to flip.
    //
    // The starting difficulty is inherently a one-machine calibration best-
    // guess (see `PrismChainSpecParams::default`'s doc comment for the
    // empirical anchor points this repo's default was set from) -- since
    // retargeting is off, it's the *permanent* difficulty for the chain's
    // life, so a deployment with different hardware should override
    // `prismDifficultyShift` in its own chain spec rather than editing code.
    //
    // B-5: `chain_spec_genesis` domain-separates this network's Prism DAG
    // from every other's -- every stored block's ancestry ultimately derives
    // from this value via `genesis_hash`. The Substrate chain's own genesis
    // hash is a natural per-network-unique anchor already agreed on by
    // every node (it's baked into the chain spec), so no separate
    // Prism-specific genesis config is needed.
    // D-5: the strict parse and range validation now run before protocol
    // registration (above), so `prism_chain_spec_params` is already validated.
    let prism_params = {
        let mut p = PrismParams::testnet();
        p.m_voter_chains = prism_chain_spec_params.m_voter_chains;
        p.target_interval_ms = prism_chain_spec_params.target_interval_ms;
        p.retarget_enabled = false; // B-11: hardcoded, see comment above
        p.set_combined_target(sp_core::U256::max_value() >> prism_chain_spec_params.difficulty_shift);
        p.chain_spec_genesis = client.info().genesis_hash;
        p
    };
    // N-9: PrismDb lives next to the Substrate database, under the chain-specific
    // directory (`<base>/chains/<id>/db/prism`), so `purge-chain` -- which
    // removes the parent of the Substrate DB path -- deletes both together,
    // and two chains on one base path no longer share a PrismDb.
    let prism_db_path = prism_db_path(&config.database, config.base_path.config_dir(config.chain_spec.id()));
    let legacy_prism_db_path = config.base_path.path().join("prism");
    if legacy_prism_db_path.exists() {
        log::warn!(
            target: "prism",
            "ignoring legacy PrismDb at {legacy_prism_db_path:?} (PrismDb now lives at \
             {prism_db_path:?}); delete the old directory once you no longer need it",
        );
    }
    let prism_db = Arc::new(
        PrismDb::open(&prism_db_path)
            .map_err(|e| ServiceError::Other(format!("failed to open PrismDb at {prism_db_path:?}: {e:?}")))?,
    );
    // N-9/D-5: clean errors (instead of a panic in `PrismChain::with_db`) when
    // the stored PrismDb doesn't match this node's genesis or difficulty.
    check_prism_db_matches(&prism_db, &prism_params, &prism_db_path).map_err(ServiceError::Other)?;
    let prism_chain = Arc::new(Mutex::new(PrismChain::with_db(prism_params.clone(), prism_db.clone())));

    // B-15: chain-spec-driven β/ε (`prismBetaPercent`/`prismEpsExponent`)
    // feed stage-2's real derived margin; `stage2_enabled` is on unless
    // `--prism-no-stage2` opts back out to stage-1 alone.
    //
    // Both are clamped, because both are raw `u64`s straight off a JSON
    // chain spec (`prism_params_from_properties` deliberately falls back
    // rather than erroring, so an out-of-range value arrives here intact) and
    // both feed a formula that is *not* monotone outside its intended domain:
    // - β: `gamma()` is `(1/36)(1-2β)²`, so β past `0.5` starts *growing*
    //   again -- β=2.0 would yield a larger γ than β=0.25 and thus a
    //   tighter-looking margin, exactly inverted from the truth. The paper's
    //   own safety limit is `β < 0.5`; clamp just below it (49%) so a
    //   fat-fingered property can only ever make stage-2 more conservative.
    // - ε exponent: `as i32` on a `u64` truncates (a value ≥ 2³¹ could wrap
    //   to a *positive* exponent, i.e. `eps_target` ≥ 1 and a vacuously
    //   permissive margin). Cap at 300, far past the ≥9 the module doc
    //   recommends for real value and still finite in `f64`.
    let beta_percent = prism_chain_spec_params.beta_percent.min(49);
    let eps_exponent = prism_chain_spec_params.eps_exponent.clamp(1, 300);
    if beta_percent != prism_chain_spec_params.beta_percent
        || eps_exponent != prism_chain_spec_params.eps_exponent
    {
        log::warn!(
            target: "prism",
            "chain spec's prismBetaPercent={}/prismEpsExponent={} out of range; clamped to {}/{}",
            prism_chain_spec_params.beta_percent,
            prism_chain_spec_params.eps_exponent,
            beta_percent,
            eps_exponent,
        );
    }
    let confirmation_params = argonaut_prism_ledger::confirmation::ConfirmationParams {
        margin: argonaut_prism_ledger::confirmation::MarginPolicy::SingleCheck {
            beta: beta_percent as f64 / 100.0,
            eps_target: 10f64.powi(-(eps_exponent as i32)),
        },
        stage2_enabled: !prism_no_stage2,
        ..Default::default()
    };
    log::info!(
        target: "prism",
        "confirmation: stage-2 {} (beta={}%, eps=1e-{})",
        if prism_no_stage2 { "disabled" } else { "enabled" },
        beta_percent,
        eps_exponent,
    );

    // AF-1: shared between the network worker (signals it whenever an
    // accepted block's `may_confirm` comes back true) and the bridge task
    // (wakes on it instead of polling on a fixed timer).
    let confirmation_notify = Arc::new(tokio::sync::Notify::new());

    let (prism_worker, prism_mined_tx) = PrismNetworkWorker::new(
        &prism_protocol_names,
        prism_notification_service,
        prism_sync_rx,
        network.clone(),
        prism_chain.clone(),
        prism_db.clone(),
        confirmation_notify.clone(),
    );
    task_manager.spawn_handle().spawn("prism-network", Some("prism"), prism_worker.run());

    // B3: every full node -- authority or not -- runs the bridge. Prism
    // confirmation is a deterministic function of the DAG every node already
    // observes via gossip above, so every honest node derives byte-identical
    // Substrate blocks independently; this isn't gated on being a block
    // author the way PoW/PoA authorship would be.
    // R-6: essential, not plain `spawn`. The bridge now returns (stops) on any
    // build/import failure rather than skipping the level; a plain task would
    // just end silently while the node kept running with Substrate frozen
    // behind Prism. An essential task ending shuts the whole node down loudly,
    // and a restart re-derives from Substrate's best via `PrismLedger::recover`.
    task_manager.spawn_essential_handle().spawn(
        "prism-bridge",
        Some("prism"),
        run_prism_bridge(
            client.clone(),
            client.clone(),
            prism_chain.clone(),
            prism_db,
            prism_chain_spec_params.k_deep_confirmation,
            confirmation_notify,
            prism_prune,
            prism_k_prune,
            confirmation_params,
        ),
    );

    if config.offchain_worker.enabled {
        let offchain_workers =
            sc_offchain::OffchainWorkers::new(sc_offchain::OffchainWorkerOptions {
                runtime_api_provider: client.clone(),
                is_validator: config.role.is_authority(),
                keystore: Some(keystore_container.keystore()),
                offchain_db: backend.offchain_storage(),
                transaction_pool: Some(OffchainTransactionPoolFactory::new(
                    transaction_pool.clone(),
                )),
                network_provider: Arc::new(network.clone()),
                enable_http_requests: true,
                custom_extensions: |_| vec![],
            })?;
        task_manager.spawn_handle().spawn(
            "offchain-workers-runner",
            "offchain-worker",
            offchain_workers.run(client.clone(), task_manager.spawn_handle()).boxed(),
        );
    }

    let role = config.role;

    let rpc_extensions_builder = {
        let client = client.clone();
        let pool = transaction_pool.clone();
        Box::new(move |_| {
            let deps = crate::rpc::FullDeps { client: client.clone(), pool: pool.clone() };
            crate::rpc::create_full(deps).map_err(Into::into)
        })
    };

    let _rpc_handlers = sc_service::spawn_tasks(sc_service::SpawnTasksParams {
        network: Arc::new(network.clone()),
        client: client.clone(),
        keystore: keystore_container.keystore(),
        task_manager: &mut task_manager,
        transaction_pool: transaction_pool.clone(),
        rpc_builder: rpc_extensions_builder,
        backend,
        system_rpc_tx,
        tx_handler_controller,
        sync_service: sync_service.clone(),
        config,
        telemetry: telemetry.as_mut(),
    })?;

    if role.is_authority() {
        // B2/B3: Prism mining -- unrelated to Substrate block authorship
        // (that's the bridge above). Mined blocks go to `prism_mined_tx`,
        // which `PrismNetworkWorker::run` (spawned above) picks up, inserts
        // into `prism_chain`, and gossips to peers.
        let prism_miner = Arc::new(PrismMiner::new(prism_params.clone()));
        // N-10: random starting nonce per miner (the argument seeds the
        // nonce), so miners don't all grind the same 0,1,2,... sequence.
        prism_miner.clone().spawn_mining_thread(OsRng.next_u64(), move |block| {
            let _ = prism_mined_tx.unbounded_send(block);
        });

        // Keeps the miner's template in sync with the DAG and the live tx
        // pool. B3: pulls ready extrinsics' encoded bytes from the pool on
        // every refresh -- previously this was always `&[]` (no mempool
        // wired up at all), which meant no user-submitted transaction could
        // ever reach a Prism tx block. `.data().encode()` reproduces the
        // exact SCALE bytes the bridge later decodes back via
        // `OpaqueExtrinsic::from_bytes` (both sides agree on the same wire
        // format because they're the same bytes, just round-tripped).
        let mempool_pool = transaction_pool.clone();
        std::thread::spawn(move || {
            // N-10: random starting queue (paper §4.4 intends randomized
            // queues); rotation then proceeds from that offset, so miners are
            // no longer phase-correlated.
            let mut queue: u64 = OsRng.next_u64() % 8;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let mempool: Vec<Vec<u8>> =
                    mempool_pool.ready().map(|tx| tx.data().encode()).collect();
                let (tmpl, live_params) = {
                    let chain = prism_chain.lock().expect("PrismChain mutex poisoned");
                    // B-2: read `chain.params` (live, retargeted), not the
                    // frozen `prism_params` this thread closed over -- both
                    // the template's difficulty and the miner's own gating
                    // params must come from the same snapshot, or a
                    // retargeted `header.difficulty` can end up stamped on a
                    // block that was actually accepted under stale sortition
                    // thresholds (see `PrismMiner::refresh`'s doc comment).
                    let tmpl = build_template(&chain, &mempool, queue, 8, &chain.params);
                    (tmpl, chain.params.clone())
                };
                prism_miner.refresh(tmpl, live_params);
                queue = (queue + 1) % 8;
            }
        });
    }

    network_starter.start_network();
    Ok(task_manager)
}

#[cfg(test)]
mod tests {
    use super::*;
    use argonaut_prism_db::columns;
    use sp_core::{H256, U256};

    fn params(genesis: H256, shift: u32) -> PrismParams {
        let mut p = PrismParams::testnet();
        p.retarget_enabled = false;
        p.set_combined_target(U256::max_value() >> shift);
        p.chain_spec_genesis = genesis;
        p
    }

    // N-9: the PrismDb sits inside the directory purge-chain removes.
    #[test]
    fn prism_db_path_is_under_the_purged_directory() {
        let src = sc_service::DatabaseSource::ParityDb {
            path: PathBuf::from("/base/chains/local_testnet/db/full"),
        };
        let p = prism_db_path(&src, PathBuf::from("/base/chains/local_testnet"));
        assert_eq!(p, PathBuf::from("/base/chains/local_testnet/db/prism"));
        // purge-chain removes `database.path().parent()`.
        assert!(p.starts_with(src.path().unwrap().parent().unwrap()));
    }

    // N-9: a genesis mismatch is a clean error, not a panic.
    #[test]
    fn genesis_mismatch_is_an_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let db = PrismDb::open(dir.path()).unwrap();
        db.put_h256(columns::CHAIN_SPEC_GENESIS, b"current", &H256::repeat_byte(1)).unwrap();
        assert!(check_prism_db_matches(&db, &params(H256::repeat_byte(1), 20), dir.path()).is_ok());
        let e = check_prism_db_matches(&db, &params(H256::repeat_byte(2), 20), dir.path())
            .unwrap_err();
        assert!(e.contains("purge-chain"), "{e}");
    }

    // D-5: a persisted difficulty differing from the spec's is refused while
    // retargeting is off.
    #[test]
    fn difficulty_mismatch_is_refused_when_retarget_off() {
        let dir = tempfile::tempdir().unwrap();
        let db = PrismDb::open(dir.path()).unwrap();
        let g = H256::repeat_byte(7);
        let spec = params(g, 20);
        // Fresh DB: nothing stored, fine.
        assert!(check_prism_db_matches(&db, &spec, dir.path()).is_ok());
        // Stored target equal to the spec's: fine.
        db.put_u256(columns::CURRENT_DIFFICULTY_TARGET, b"current", &spec.difficulty).unwrap();
        assert!(check_prism_db_matches(&db, &spec, dir.path()).is_ok());
        // Stored target from a different shift: refused.
        db.put_u256(
            columns::CURRENT_DIFFICULTY_TARGET,
            b"current",
            &(U256::max_value() >> 24),
        )
        .unwrap();
        let e = check_prism_db_matches(&db, &spec, dir.path()).unwrap_err();
        assert!(e.contains("difficulty"), "{e}");
        // With retargeting on, a persisted target is legitimately different.
        let mut live = spec.clone();
        live.retarget_enabled = true;
        assert!(check_prism_db_matches(&db, &live, dir.path()).is_ok());
    }
}
