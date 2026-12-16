# Batch 2026-12: build-machine handoff

**Status: WRITTEN, NOT COMPILED (2026-12-16).** Everything in this batch was written on a 16 GB laptop that can't run Substrate builds without being OOM-killed, so **none of it has been compiled or tested**. This file tells the bigger machine (or a cloud Claude session) what to do with it.

**Branch to build: `integration/batch-2026-12`.** It is `dev` (4f5f85d) plus every branch below, merged, with the cross-branch conflicts resolved. The individual feature branches are also on GitHub, for bisecting.

## What's in it

| Branch | Review items | Notes |
|---|---|---|
| `docs/phase2-decision-brief` | — | [PHASE2_DECISIONS.md](./PHASE2_DECISIONS.md) (owner questions); R-1..R-6 marked DONE |
| `feat/docs-ci` | O-4, S-11 (docs), O-2 | new CI jobs `signer-wasm` and `web` |
| `fix/node-runtime-benchmarks-feature` | — | PR #1 (CI benchmark step) |
| `feat/prism-core-perf` | N-4, N-5 (partial), N-7 (partial), N-8 | heavy tests (5k/10k/20k blocks): check their runtime |
| `feat/network-worker` | N-1, D-5 (protocol names) | **wire break**: Prism protocol names are now `/{genesis}/{params_hash}/prism/*/1` |
| `feat/node-hardening` | N-9, N-10, D-5 (strict parse, difficulty refusal), O-3 | `scripts/devnet-acceptance.sh`; PrismDb moved to `<base>/chains/<id>/db/prism` |
| `feat/wallet-runtime-signing` | W-1, W-2, W-3, W-5, W-6, W-8 | new deps `argon2 0.5` and `rpassword 7`; keystore v2; **genesis accounts change** |
| `feat/storage-pallets` | S-2..S-8 | many storage-layout changes, no migrations (devnet) |
| `feat/provider-daemon` | S-9, S-6 (daemon), S-10, S-2 (watchtower) | new `watchtower` subcommand |
| `feat/offchain-pallet-reconcile` | — | aligns the daemon, chain-client and argonaut-store with the new pallet shapes (merged last) |
| integration commit 00d6042 | — | strict params feed the protocol names; dev-signatures builds also fund sr25519 Alice/Bob; `spec_version` 101 (both cfg copies of `VERSION`); S-11 code doc; guide §3.7 note |

## Steps on the build machine

Run one cargo command at a time.

1. `git fetch && git switch integration/batch-2026-12`
2. `cargo build --release --workspace`. Expect compile errors. Fix them and commit each fix as `fix(compile): …`. The likeliest spots are listed below.
3. `cargo test --workspace 2>&1 | tee test.log`, then read the summary lines. Don't trust a piped exit code (fixplan ground rule).
4. `cargo check -p argonaut-node --features=runtime-benchmarks --release`, then `cargo build -p argonaut-signer-wasm --target wasm32-unknown-unknown --release`.
5. `scripts/ci-fndsa-differential.sh` (W-6).
6. Live run: `TIMEOUT_MIN=40 scripts/devnet-acceptance.sh target/release/argonaut-node`. PASS means all three nodes log `confirmed via stage-1` and agree on the finalized hash. This run also closes Phase 1's open live check: B-18, backfill from a pruning peer. If node3 never confirms, the cause is B-18, not this batch.
7. Push, open a PR `integration/batch-2026-12 → dev`, let CI go green, and merge. Promote `dev → main` only with the owner's go-ahead.

Use fresh base paths for every node: the checkpoint format is now v2, PrismDb has moved, and genesis has changed.

## Likeliest compile problems (as reported by the authors)

- **FRAME holds:** `#[pallet::composite_enum] HoldReason` in provider-registry and falcon-registry, `RuntimeHoldReason` in their Configs and mocks, inference in `T::Currency::hold(&HoldReason::X.into(), ..)`, and the `Mutate` bound inside benchmark `where` clauses.
- **argon2 0.5:** the code follows the crate's documentation; the crate wasn't in the local registry to check against. It uses `default-features = false, features = ["alloc"]` on wasm32.
- **Two `#[sp_version::runtime_version]` consts** behind `cfg(feature = "dev-signatures")`.
- **prism-network N-1:** `select_next_some(&mut self.jobs)` inside `select!`, whether the worker stays `Send`, and the borrow in `start_fetch`'s filter closure.
- **prism-chain N-4/N-7:** the borrows in `drain_orphans_from` and in the index rebuild in `load_checkpoint`.
- **node:** `narrow<T: TryFrom<u64>>` in `prism_params_from_properties_strict`, `database.path().and_then(Path::parent)`, and clap `flatten` + `conflicts_with_all` in `passphrase.rs`.
- **storage pallets:** `Perbill * BalanceOf<T>` and `UniqueSaturatedInto<u32>`.
- **provider daemon:** `Send` bounds on the spawned settler and the protocol handlers, and `read_storage` of the new `EpochBits` maps.

## Behaviour changes to know about

- Genesis endowments and sudo moved from sr25519 `//Alice` to dev Falcon keys. `falcon-key generate --dev-seed alice` recreates them.
- Keystores are written as v2 (Argon2id). v1 files still open.
- Passphrases on argv still work but print a deprecation warning. Use `--passphrase-file`, `--passphrase-env` / `ARGONAUT_PASSPHRASE`, or the prompt instead.
- The compose devnet's `PRISM_K_PRUNE` went from 3 to 6, because D-5 rejects anything below `k_deep`.
- Finished storage deals are deleted from chain state, and closing a payment channel is two-phase.

## After this batch

Every item left in the design review is an owner decision. See [PHASE2_DECISIONS.md](./PHASE2_DECISIONS.md).
