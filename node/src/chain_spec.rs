use argonaut_runtime::{AccountId, WASM_BINARY};
use sc_service::ChainType;
use sp_core::{Pair, Public};

pub type ChainSpec = sc_chain_spec::GenericChainSpec;

// ── B-16: Prism consensus params live in the chain spec, not hardcoded in
// node/src/service.rs. This is deliberately narrow: only the OPERATIONAL
// tuning knobs (voter-chain count, starting difficulty, target block
// interval, stage-1 confirmation depth) are chain-spec-driven. B-11's
// `retarget_enabled = false` stays hardcoded in service.rs -- that's a
// consensus-SAFETY choice (per-node difficulty retargeting can permanently
// split the chain, see `Params::retarget_enabled`'s doc comment), not an
// operational one, and shouldn't be casually reconfigurable via a JSON
// property. ──────────────────────────────────────────────────────────────

/// JSON property keys read by [`prism_params_from_properties`] / written by
/// [`with_prism_properties`]. Kept as named consts so the two stay in sync.
mod prism_property_keys {
    pub const M_VOTER_CHAINS: &str = "prismMVoterChains";
    /// `difficulty = U256::MAX >> shift`. Replaces the old two-step
    /// `Params::testnet()`'s implicit `>>20` followed by service.rs's
    /// additional `>>4` (B-11) with one configurable value; the default
    /// (24 = 20+4) reproduces exactly what those two steps used to compute.
    pub const DIFFICULTY_SHIFT: &str = "prismDifficultyShift";
    pub const TARGET_INTERVAL_MS: &str = "prismTargetIntervalMs";
    /// Stage-1's k-deep confirmation threshold
    /// (`argonaut_prism_ledger::K_DEEP_CONFIRMATION`'s runtime value).
    pub const K_DEEP_CONFIRMATION: &str = "prismKDeepConfirmation";
    /// B-15: stage-2's assumed adversary fraction (paper's `β`), as an
    /// integer percent (not a float -- see this module's own doc comment on
    /// why every other property here is an integer, for JSON robustness).
    /// Feeds `confirmation::MarginPolicy::SingleCheck`'s `beta`.
    pub const BETA_PERCENT: &str = "prismBetaPercent";
    /// B-15: stage-2's per-check target failure probability, as `10^-N` --
    /// i.e. this stores `N`, not `ε` itself, for the same integer-JSON reason
    /// as `BETA_PERCENT`. Feeds `confirmation::MarginPolicy::SingleCheck`'s
    /// `eps_target`. See `confirmation.rs`'s module doc for the ε sizing
    /// guidance (devnet: 6 :: mainnet-value: 9+).
    pub const EPS_EXPONENT: &str = "prismEpsExponent";
}

/// Devnet defaults -- byte-for-byte what this codebase hardcoded before B-16
/// (`Params::testnet()`'s `m=100`/`target_interval_ms=1000`, `service.rs`'s
/// old `difficulty >> 4` dev-calibration shift on top of `testnet()`'s own
/// `>>20`, and `argonaut_prism_ledger::K_DEEP_CONFIRMATION = 6`). Changing
/// these changes the devnet's mining/confirmation behavior for every chain
/// spec built with [`prism_properties`] -- not a decision to make lightly;
/// see B-16's entry in `docs/IMPLEMENTATION_AB_FIXPLAN.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrismChainSpecParams {
    pub m_voter_chains: u16,
    pub difficulty_shift: u32,
    pub target_interval_ms: u64,
    pub k_deep_confirmation: u64,
    /// B-15: `confirmation::MarginPolicy::SingleCheck`'s `beta`, as a percent
    /// (25 == 0.25).
    pub beta_percent: u64,
    /// B-15: `confirmation::MarginPolicy::SingleCheck`'s `eps_target`, as
    /// `10^-eps_exponent` (6 == `1e-6`).
    pub eps_exponent: u64,
}

impl Default for PrismChainSpecParams {
    fn default() -> Self {
        // Derive from the existing sources of truth rather than re-hardcoding
        // matching literals here (that would just be a second, silently
        // driftable copy of the same numbers): `m_voter_chains`/
        // `target_interval_ms` from `Params::testnet()`, `k_deep_confirmation`
        // from `argonaut_prism_ledger::K_DEEP_CONFIRMATION`, `beta_percent`
        // from `confirmation::ASSUMED_ADVERSARY_FRACTION` (B-15). Only
        // `difficulty_shift`/`eps_exponent` have no prior single source of
        // truth (`difficulty_shift` replaces the old two-step `testnet()`'s
        // `>>20` + service.rs's `>>4`; `eps_exponent` is B-15's own new
        // devnet-appropriate pick -- see `confirmation.rs`'s module doc for
        // why `6` (`1e-6`/check) is fine for a devnet but not for real value),
        // so those two are plain literals.
        let testnet = argonaut_primitives_prism::Params::testnet();
        PrismChainSpecParams {
            m_voter_chains: testnet.m_voter_chains,
            difficulty_shift: 24, // == 20 (old Params::testnet() shift) + 4 (old B-11 service.rs shift)
            target_interval_ms: testnet.target_interval_ms,
            k_deep_confirmation: argonaut_prism_ledger::K_DEEP_CONFIRMATION,
            beta_percent: (argonaut_prism_ledger::confirmation::ASSUMED_ADVERSARY_FRACTION * 100.0)
                as u64,
            eps_exponent: 6, // 1e-6 per check -- devnet-appropriate, see doc above
        }
    }
}

/// Build the `properties` JSON object for [`PrismChainSpecParams::default`],
/// to pass to `.with_properties(...)` in the `ChainSpec::builder(...)` chain.
pub fn prism_properties() -> sc_chain_spec::Properties {
    use prism_property_keys::*;
    let params = PrismChainSpecParams::default();
    let mut properties = sc_chain_spec::Properties::new();
    properties.insert(M_VOTER_CHAINS.into(), (params.m_voter_chains as u64).into());
    properties.insert(DIFFICULTY_SHIFT.into(), (params.difficulty_shift as u64).into());
    properties.insert(TARGET_INTERVAL_MS.into(), params.target_interval_ms.into());
    properties.insert(K_DEEP_CONFIRMATION.into(), params.k_deep_confirmation.into());
    properties.insert(BETA_PERCENT.into(), params.beta_percent.into());
    properties.insert(EPS_EXPONENT.into(), params.eps_exponent.into());
    properties
}

/// Read Prism params back out of a chain spec's `properties`. Missing or
/// malformed individual fields fall back to [`PrismChainSpecParams::default`]'s
/// corresponding value (e.g. for a hand-edited/imported raw chain-spec JSON
/// file that predates B-16) -- never hard-errors, since these are operational
/// tuning knobs, not something a malformed value should crash node startup
/// over.
pub fn prism_params_from_properties(properties: &sc_chain_spec::Properties) -> PrismChainSpecParams {
    use prism_property_keys::*;
    let defaults = PrismChainSpecParams::default();
    PrismChainSpecParams {
        m_voter_chains: properties
            .get(M_VOTER_CHAINS)
            .and_then(|v| v.as_u64())
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(defaults.m_voter_chains),
        difficulty_shift: properties
            .get(DIFFICULTY_SHIFT)
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok())
            .unwrap_or(defaults.difficulty_shift),
        target_interval_ms: properties
            .get(TARGET_INTERVAL_MS)
            .and_then(|v| v.as_u64())
            .unwrap_or(defaults.target_interval_ms),
        k_deep_confirmation: properties
            .get(K_DEEP_CONFIRMATION)
            .and_then(|v| v.as_u64())
            .unwrap_or(defaults.k_deep_confirmation),
        beta_percent: properties
            .get(BETA_PERCENT)
            .and_then(|v| v.as_u64())
            .unwrap_or(defaults.beta_percent),
        eps_exponent: properties
            .get(EPS_EXPONENT)
            .and_then(|v| v.as_u64())
            .unwrap_or(defaults.eps_exponent),
    }
}

/// D-5: strict variant of [`prism_params_from_properties`] for node startup.
/// Every consensus param must be present, a JSON unsigned integer, and fit its
/// field type; a missing or malformed key is a hard error naming the key
/// rather than a silent fall back to the default (which would let two nodes
/// with differently-written specs disagree on consensus without any warning).
/// Range checks stay in [`validate_prism_params`].
pub fn prism_params_from_properties_strict(
    properties: &sc_chain_spec::Properties,
) -> Result<PrismChainSpecParams, String> {
    use prism_property_keys::*;
    fn get(properties: &sc_chain_spec::Properties, key: &str) -> Result<u64, String> {
        let v = properties.get(key).ok_or_else(|| {
            format!("chain spec is missing required consensus property `{key}`; regenerate it with `build-spec`")
        })?;
        v.as_u64().ok_or_else(|| {
            format!("chain spec property `{key}` must be an unsigned integer, got {v}")
        })
    }
    fn narrow<T: TryFrom<u64>>(key: &str, v: u64) -> Result<T, String> {
        T::try_from(v).map_err(|_| format!("chain spec property `{key}`={v} is out of range for its type"))
    }
    Ok(PrismChainSpecParams {
        m_voter_chains: narrow(M_VOTER_CHAINS, get(properties, M_VOTER_CHAINS)?)?,
        difficulty_shift: narrow(DIFFICULTY_SHIFT, get(properties, DIFFICULTY_SHIFT)?)?,
        target_interval_ms: get(properties, TARGET_INTERVAL_MS)?,
        k_deep_confirmation: get(properties, K_DEEP_CONFIRMATION)?,
        beta_percent: get(properties, BETA_PERCENT)?,
        eps_exponent: get(properties, EPS_EXPONENT)?,
    })
}

/// D-5: sane ranges for the chain-spec consensus params. Out-of-range values
/// silently break consensus (m=0 underflows sortition, k=0 confirms at zero
/// depth, shift >= 256 yields zero difficulty), so startup hard-errors on them
/// instead of running a neutered node.
pub const MAX_M_VOTER_CHAINS: u16 = 1024;
pub const MAX_DIFFICULTY_SHIFT: u32 = 250;
pub const MAX_TARGET_INTERVAL_MS: u64 = 3_600_000;
pub const MAX_K_DEEP_CONFIRMATION: u64 = 100_000;

pub fn validate_prism_params(p: &PrismChainSpecParams) -> Result<(), String> {
    fn range<T: PartialOrd + std::fmt::Display>(name: &str, v: T, lo: T, hi: T) -> Result<(), String> {
        if v < lo || v > hi {
            return Err(format!("chain spec property {name}={v} out of range [{lo}, {hi}]"));
        }
        Ok(())
    }
    use prism_property_keys::*;
    range(M_VOTER_CHAINS, p.m_voter_chains, 1, MAX_M_VOTER_CHAINS)?;
    range(DIFFICULTY_SHIFT, p.difficulty_shift, 0, MAX_DIFFICULTY_SHIFT)?;
    range(TARGET_INTERVAL_MS, p.target_interval_ms, 1, MAX_TARGET_INTERVAL_MS)?;
    range(K_DEEP_CONFIRMATION, p.k_deep_confirmation, 1, MAX_K_DEEP_CONFIRMATION)?;
    // beta must stay below the paper's 0.5 safety limit.
    range(BETA_PERCENT, p.beta_percent, 0, 49)?;
    range(EPS_EXPONENT, p.eps_exponent, 1, 300)?;
    Ok(())
}

/// D-5: pruning must keep at least `k_deep` levels of history, else confirmed
/// state needed by the confirmation rule is dropped.
pub fn validate_k_prune(k_prune: u64, p: &PrismChainSpecParams) -> Result<(), String> {
    if k_prune < p.k_deep_confirmation {
        return Err(format!(
            "--prism-k-prune={k_prune} must be >= k_deep_confirmation={}",
            p.k_deep_confirmation
        ));
    }
    Ok(())
}

pub fn get_from_seed<TPublic: Public>(seed: &str) -> <TPublic::Pair as Pair>::Public {
    TPublic::Pair::from_string(&format!("//{}", seed), None)
        .expect("static values are valid; qed")
        .public()
}

/// Legacy sr25519 helper, no longer used for genesis (W-2: the default wasm
/// cannot verify sr25519, so sr25519-only endowments were unspendable). Kept
/// for `dev-signatures` tooling. Derives a dev account's `AccountId` via `sp_core`'s own
/// `AccountId32: From<sr25519::Public>` conversion -- deliberately NOT
/// through `ArgonautSigner`/`ArgonautSignature::Sr25519`, which requires the
/// `dev-signatures` Cargo feature. Chain-spec account derivation doesn't
/// need that feature at all; routing it through `ArgonautSigner` anyway was
/// what forced every node build (including the production wasm blob) to
/// activate `dev-signatures`, since `substrate-wasm-builder` mirrors
/// whatever features are active on `argonaut-runtime`'s own native build
/// into the separate wasm build it spawns -- found live, 2026-07-07 (fix
/// plan A-1: the production-wasm-rejects-sr25519 claim had never actually
/// been verified). Produces byte-identical `AccountId`s to the old
/// `ArgonautSigner::Sr25519(pk).into_account()` path, since that path just
/// called this same `sp_core` conversion under the hood.
pub fn get_account_id_from_seed<TPublic: Public>(seed: &str) -> AccountId
where
    AccountId: From<<TPublic::Pair as Pair>::Public>,
{
    AccountId::from(get_from_seed::<TPublic>(seed))
}

/// W-2: genesis accounts are deterministic dev *Falcon* accounts
/// (`argonaut_signer_core::dev_keypair`), so the default production-shaped wasm
/// -- which rejects sr25519 -- can actually spend the endowments and use sudo.
/// Same derivation the runtime uses: `AccountId = blake3(falcon public key)`.
/// The secrets are public (`argonaut-node falcon-key generate --dev-seed
/// alice` reproduces the keystore); devnet only.
pub fn dev_account(name: &str) -> AccountId {
    AccountId::from(argonaut_signer_core::account_id(
        &argonaut_signer_core::dev_keypair(name).verifying_key,
    ))
}

pub fn development_config() -> Result<ChainSpec, String> {
    Ok(ChainSpec::builder(
        WASM_BINARY.ok_or_else(|| "Development wasm not available".to_string())?,
        Default::default(),
    )
    .with_name("Argonaut Development")
    .with_id("dev")
    .with_chain_type(ChainType::Development)
    .with_properties(prism_properties())
    .with_genesis_config_patch(testnet_genesis(
        dev_account("Alice"),
        vec![
            dev_account("Alice"),
            dev_account("Bob"),
            dev_account("Alice//stash"),
            dev_account("Bob//stash"),
        ],
    ))
    .build())
}

pub fn local_testnet_config() -> Result<ChainSpec, String> {
    Ok(ChainSpec::builder(
        WASM_BINARY.ok_or_else(|| "Local testnet wasm not available".to_string())?,
        Default::default(),
    )
    .with_name("Argonaut Local Testnet")
    .with_id("local_testnet")
    .with_chain_type(ChainType::Local)
    .with_properties(prism_properties())
    .with_genesis_config_patch(testnet_genesis(
        dev_account("Alice"),
        vec![
            dev_account("Alice"),
            dev_account("Bob"),
            dev_account("Charlie"),
            dev_account("Dave"),
            dev_account("Eve"),
            dev_account("Ferdie"),
            dev_account("Alice//stash"),
            dev_account("Bob//stash"),
            dev_account("Charlie//stash"),
            dev_account("Dave//stash"),
            dev_account("Eve//stash"),
            dev_account("Ferdie//stash"),
        ],
    ))
    .build())
}

// No Aura/GRANDPA authority set to seed: Prism (client-side consensus, see
// architecture guide §3) determines block content, and the B3 bridge
// (node/src/bridge.rs) imports every Substrate block already finalized --
// there's no separate finality gadget to configure.
fn testnet_genesis(root_key: AccountId, endowed_accounts: Vec<AccountId>) -> serde_json::Value {
    // W-2 follow-up: a `dev-signatures` build also verifies sr25519, and its
    // tooling (`examples/submit_transfer.rs`) signs as sr25519 //Alice, so
    // fund the sr25519 Alice/Bob accounts as well in that build only. The
    // default (Falcon-only) build never endows an account it can't verify.
    #[cfg(feature = "dev-signatures")]
    let endowed_accounts = {
        let mut a = endowed_accounts;
        a.push(get_account_id_from_seed::<sp_core::sr25519::Public>("Alice"));
        a.push(get_account_id_from_seed::<sp_core::sr25519::Public>("Bob"));
        a
    };
    serde_json::json!({
        "balances": {
            "balances": endowed_accounts.iter()
                .cloned()
                .map(|k| (k, 1u64 << 60))
                .collect::<Vec<_>>()
        },
        "sudo": { "key": Some(root_key) }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// W-2: genesis endows and sudoes dev Falcon accounts, not sr25519 ones.
    #[test]
    fn genesis_uses_dev_falcon_accounts() {
        let alice = dev_account("Alice");
        let pk = argonaut_signer_core::dev_keypair("Alice").verifying_key;
        assert_eq!(<[u8; 32]>::from(alice.clone()), argonaut_primitives_falcon::blake3_hash(&pk));
        assert_ne!(alice, get_account_id_from_seed::<sp_core::sr25519::Public>("Alice"));

        let patch = testnet_genesis(alice.clone(), vec![alice.clone(), dev_account("Bob")]);
        assert_eq!(patch["sudo"]["key"], serde_json::to_value(Some(alice.clone())).unwrap());
        let balances = patch["balances"]["balances"].as_array().unwrap();
        assert_eq!(balances.len(), if cfg!(feature = "dev-signatures") { 4 } else { 2 });
        assert_eq!(balances[0][0], serde_json::to_value(&alice).unwrap());
    }

    /// B-16: writing the default params into `properties` and reading them
    /// back must reproduce the exact same struct -- the whole point of this
    /// refactor is that `service.rs` sees byte-identical values to what was
    /// hardcoded before, when a chain spec doesn't override anything.
    #[test]
    fn properties_round_trip_the_defaults() {
        let written = PrismChainSpecParams::default();
        let properties = prism_properties();
        let read_back = prism_params_from_properties(&properties);
        assert_eq!(written, read_back);
    }

    /// A chain spec built before B-16 (or any hand-written one missing these
    /// keys) must fall back to the defaults, not panic or silently zero
    /// things out.
    #[test]
    fn missing_properties_fall_back_to_defaults() {
        let empty = sc_chain_spec::Properties::new();
        assert_eq!(prism_params_from_properties(&empty), PrismChainSpecParams::default());
    }

    /// A malformed value (wrong JSON type) for one key falls back to just
    /// that key's default, not a hard error -- these are operational tuning
    /// knobs, not something a typo should crash node startup over.
    #[test]
    fn malformed_single_field_falls_back_only_for_that_field() {
        let mut properties = prism_properties();
        properties.insert(
            prism_property_keys::M_VOTER_CHAINS.into(),
            serde_json::Value::String("not a number".into()),
        );
        let read_back = prism_params_from_properties(&properties);
        let defaults = PrismChainSpecParams::default();
        assert_eq!(read_back.m_voter_chains, defaults.m_voter_chains, "malformed field falls back");
        assert_eq!(read_back.difficulty_shift, defaults.difficulty_shift, "other fields unaffected");
        assert_eq!(read_back.target_interval_ms, defaults.target_interval_ms);
        assert_eq!(read_back.k_deep_confirmation, defaults.k_deep_confirmation);
        assert_eq!(read_back.beta_percent, defaults.beta_percent);
        assert_eq!(read_back.eps_exponent, defaults.eps_exponent);
    }

    // D-5: out-of-range params are rejected.
    #[test]
    fn out_of_range_params_are_rejected() {
        assert!(validate_prism_params(&PrismChainSpecParams::default()).is_ok());
        let d = PrismChainSpecParams::default();
        for bad in [
            PrismChainSpecParams { m_voter_chains: 0, ..d.clone() },
            PrismChainSpecParams { m_voter_chains: u16::MAX, ..d.clone() },
            PrismChainSpecParams { difficulty_shift: 256, ..d.clone() },
            PrismChainSpecParams { target_interval_ms: 0, ..d.clone() },
            PrismChainSpecParams { k_deep_confirmation: 0, ..d.clone() },
            PrismChainSpecParams { beta_percent: 50, ..d.clone() },
            PrismChainSpecParams { eps_exponent: 0, ..d.clone() },
            PrismChainSpecParams { eps_exponent: 301, ..d.clone() },
        ] {
            let e = validate_prism_params(&bad).unwrap_err();
            assert!(e.contains("out of range"), "{e}");
        }
    }

    // D-5: strict parsing hard-errors on a missing or malformed key.
    #[test]
    fn strict_parse_accepts_full_properties_and_rejects_missing_or_malformed() {
        let full = prism_properties();
        assert_eq!(
            prism_params_from_properties_strict(&full).unwrap(),
            PrismChainSpecParams::default()
        );
        // Every key, removed in turn, is an error that names the key.
        for key in [
            prism_property_keys::M_VOTER_CHAINS,
            prism_property_keys::DIFFICULTY_SHIFT,
            prism_property_keys::TARGET_INTERVAL_MS,
            prism_property_keys::K_DEEP_CONFIRMATION,
            prism_property_keys::BETA_PERCENT,
            prism_property_keys::EPS_EXPONENT,
        ] {
            let mut p = prism_properties();
            p.remove(key);
            let e = prism_params_from_properties_strict(&p).unwrap_err();
            assert!(e.contains(key), "{e}");
        }
        let mut p = prism_properties();
        p.insert(
            prism_property_keys::DIFFICULTY_SHIFT.into(),
            serde_json::Value::String("20".into()),
        );
        assert!(prism_params_from_properties_strict(&p).is_err());
        let mut p = prism_properties();
        p.insert(prism_property_keys::M_VOTER_CHAINS.into(), 70_000u64.into());
        assert!(prism_params_from_properties_strict(&p).is_err());
        assert!(prism_params_from_properties_strict(&sc_chain_spec::Properties::new()).is_err());
    }

    #[test]
    fn k_prune_must_cover_k_deep() {
        let d = PrismChainSpecParams::default();
        assert!(validate_k_prune(d.k_deep_confirmation, &d).is_ok());
        assert!(validate_k_prune(d.k_deep_confirmation - 1, &d).is_err());
    }

    /// An explicit override actually takes effect (not just "defaults always
    /// win") -- the entire point of moving this to the chain spec.
    #[test]
    fn explicit_override_is_honored() {
        let mut properties = prism_properties();
        properties.insert(prism_property_keys::M_VOTER_CHAINS.into(), 4u64.into());
        let read_back = prism_params_from_properties(&properties);
        assert_eq!(read_back.m_voter_chains, 4);
        // Untouched fields still come from the written defaults.
        assert_eq!(read_back.target_interval_ms, PrismChainSpecParams::default().target_interval_ms);
    }

    /// B-15: `prismBetaPercent`/`prismEpsExponent` round-trip and override the
    /// same way the pre-existing four properties do.
    #[test]
    fn beta_and_eps_properties_round_trip_and_override() {
        let mut properties = prism_properties();
        properties.insert(prism_property_keys::BETA_PERCENT.into(), 30u64.into());
        properties.insert(prism_property_keys::EPS_EXPONENT.into(), 9u64.into());
        let read_back = prism_params_from_properties(&properties);
        assert_eq!(read_back.beta_percent, 30);
        assert_eq!(read_back.eps_exponent, 9);
        // Untouched fields still come from the written defaults.
        assert_eq!(read_back.m_voter_chains, PrismChainSpecParams::default().m_voter_chains);
    }
}
