//! Byte-compat pins against the real chain types: everything the wasm build
//! can't link (sp-core, the falcon primitives) is cross-checked here natively,
//! so the browser signer and the node can never silently disagree.

use super::*;
use crate::{keystore, ss58};
use argonaut_primitives_falcon::{
    blake3_hash, falcon_crypto, ArgonautSignature, FalconPublic, FalconSignature,
};
use parity_scale_codec::Decode;
use rand_core::SeedableRng;
use sp_core::bounded::BoundedVec;
use sp_core::crypto::{AccountId32, Ss58AddressFormat, Ss58Codec};
use sp_runtime::traits::Verify;

fn rng(seed: u8) -> rand_chacha::ChaCha20Rng {
    rand_chacha::ChaCha20Rng::from_seed([seed; 32])
}

#[test]
fn account_id_matches_primitives_blake3() {
    let kp = generate_keypair(&mut rng(1));
    assert_eq!(kp.verifying_key.len(), FALCON512_PK_LEN);
    assert_eq!(account_id(&kp.verifying_key), blake3_hash(&kp.verifying_key));
}

#[test]
fn ss58_matches_sp_core() {
    let kp = generate_keypair(&mut rng(2));
    let account = AccountId32::from(account_id(&kp.verifying_key));
    assert_eq!(
        ss58::ss58_address(&account_id(&kp.verifying_key)),
        account.to_ss58check()
    );
    // Two-byte prefix form too, in case the chain ever registers its own.
    assert_eq!(
        ss58::ss58_address_with_prefix(&account_id(&kp.verifying_key), 2254),
        account.to_ss58check_with_version(Ss58AddressFormat::custom(2254))
    );
}

#[test]
fn envelope_bytes_match_argonaut_signature() {
    use parity_scale_codec::Encode;

    let sig = vec![7u8; 666];
    let pk = vec![9u8; 897];

    let real = ArgonautSignature::FalconWithKey {
        sig: FalconSignature(BoundedVec::try_from(sig.clone()).unwrap()),
        pk: FalconPublic(BoundedVec::try_from(pk.clone()).unwrap()),
    };
    assert_eq!(bootstrap_envelope(sig.clone(), pk), real.encode());

    let real_registry = ArgonautSignature::Falcon {
        sig: FalconSignature(BoundedVec::try_from(sig.clone()).unwrap()),
    };
    assert_eq!(registry_envelope(sig), real_registry.encode());
}

/// End-to-end through the runtime's exact acceptance path: decode the envelope
/// as `ArgonautSignature`, then `Verify::verify` — which recomputes
/// `blake3(pk) == signer` and calls the `falcon_crypto::verify` host function.
#[test]
fn signed_envelope_passes_runtime_verification() {
    let kp = generate_keypair(&mut rng(3));
    let payload = b"scale-encoded call + extra";
    let envelope =
        sign_bootstrap(&kp.signing_key, &kp.verifying_key, payload, &mut rng(4)).unwrap();

    let decoded = ArgonautSignature::decode(&mut &envelope[..]).unwrap();
    let account = AccountId32::from(account_id(&kp.verifying_key));
    assert!(decoded.verify(&payload[..], &account));

    // Wrong account must fail.
    assert!(!decoded.verify(&payload[..], &AccountId32::from([0u8; 32])));
}

#[test]
fn raw_signature_passes_host_function_verify() {
    let kp = generate_keypair(&mut rng(5));
    let payload = b"registry-mode signing payload";
    let sig = sign_payload(&kp.signing_key, payload, &mut rng(6)).unwrap();

    assert!(falcon_crypto::verify(&sig, &blake3_hash(payload), &kp.verifying_key));
    assert!(!falcon_crypto::verify(&sig, &blake3_hash(b"other payload"), &kp.verifying_key));
}

#[test]
fn keystore_seal_open_round_trip_encrypted() {
    let kp = generate_keypair(&mut rng(7));
    let file = keystore::seal_with_params(&kp, Some("hunter2"), &mut rng(8), fast()).unwrap();
    assert!(file.encrypted);
    assert_eq!(file.open(Some("hunter2")).unwrap(), kp.signing_key);
    assert!(file.open(Some("wrong")).is_err());
    assert!(file.open(None).is_err());
}

#[test]
fn keystore_plaintext_round_trip() {
    let kp = generate_keypair(&mut rng(9));
    let file = keystore::seal(&kp, None, &mut rng(10)).unwrap();
    assert!(!file.encrypted);
    assert_eq!(file.open(None).unwrap(), kp.signing_key);
    assert_eq!(file.address, AccountId32::from(account_id(&kp.verifying_key)).to_ss58check());
}

/// Pin the JSON field set so browser- and CLI-written keystores stay
/// interchangeable.
#[test]
fn keystore_json_format_is_stable() {
    let kp = generate_keypair(&mut rng(11));
    let file = keystore::seal_with_params(&kp, Some("pw"), &mut rng(12), fast()).unwrap();
    let value: serde_json::Value =
        serde_json::from_str(&serde_json::to_string(&file).unwrap()).unwrap();
    let mut keys: Vec<&str> = value.as_object().unwrap().keys().map(|s| s.as_str()).collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["address", "encrypted", "kdf", "kdf_salt", "nonce", "public_key", "secret_key", "version"]
    );
}

fn fast() -> keystore::KdfParams {
    keystore::KdfParams::test_fast()
}

/// Build a legacy v1 file exactly as the old `seal` did.
fn legacy_v1_file(kp: &Keypair, passphrase: &str) -> keystore::FalconKeystoreFile {
    use chacha20poly1305::{aead::{Aead, KeyInit}, ChaCha20Poly1305, Nonce};
    let salt = [3u8; 16];
    let nonce = [4u8; 12];
    let mut material = salt.to_vec();
    material.extend_from_slice(passphrase.as_bytes());
    let key = blake3::derive_key(keystore::KDF_CONTEXT, &material);
    let ct = ChaCha20Poly1305::new((&key).into())
        .encrypt(Nonce::from_slice(&nonce), kp.signing_key.as_ref())
        .unwrap();
    let json = serde_json::json!({
        "address": ss58::ss58_address(&account_id(&kp.verifying_key)),
        "public_key": hex::encode(&kp.verifying_key),
        "encrypted": true,
        "secret_key": hex::encode(ct),
        "kdf_salt": hex::encode(salt),
        "nonce": hex::encode(nonce),
    });
    serde_json::from_value(json).unwrap()
}

#[test]
fn keystore_v1_still_opens_and_v2_is_written() {
    let kp = generate_keypair(&mut rng(13));
    let old = legacy_v1_file(&kp, "pw");
    assert_eq!(old.version, 1);
    assert_eq!(old.open(Some("pw")).unwrap(), kp.signing_key);
    assert!(old.open(Some("nope")).is_err());

    let new = keystore::seal_with_params(&kp, Some("pw"), &mut rng(14), fast()).unwrap();
    assert_eq!(new.version, keystore::KEYSTORE_VERSION);
    assert_eq!(new.kdf, Some(fast()));
    assert_eq!(new.open(Some("pw")).unwrap(), kp.signing_key);
}

#[test]
fn keystore_default_params_meet_floor() {
    let p = keystore::DEFAULT_KDF_PARAMS;
    assert!(p.m_kib >= 64 * 1024 && p.t >= 3 && p.p == 1);
}

#[test]
fn keystore_rejects_address_mismatch() {
    let kp = generate_keypair(&mut rng(15));
    let other = generate_keypair(&mut rng(16));
    let mut file = keystore::seal_with_params(&kp, Some("pw"), &mut rng(17), fast()).unwrap();
    file.address = ss58::ss58_address(&account_id(&other.verifying_key));
    assert!(file.open(Some("pw")).is_err());

    let mut plain = keystore::seal(&kp, None, &mut rng(18)).unwrap();
    plain.address = file.address.clone();
    assert!(plain.open(None).is_err());
}

#[test]
fn keystore_v2_binds_public_key_as_aad() {
    let kp = generate_keypair(&mut rng(19));
    let other = generate_keypair(&mut rng(20));
    let mut file = keystore::seal_with_params(&kp, Some("pw"), &mut rng(21), fast()).unwrap();
    // Swap in a different pk and a matching address: only the AAD can catch it.
    file.public_key = other.verifying_key.clone();
    file.address = ss58::ss58_address(&account_id(&other.verifying_key));
    assert!(file.open(Some("pw")).is_err());
}

#[test]
fn keystore_rejects_unknown_version_and_hostile_params() {
    let kp = generate_keypair(&mut rng(22));
    let mut file = keystore::seal_with_params(&kp, Some("pw"), &mut rng(23), fast()).unwrap();
    file.kdf = Some(keystore::KdfParams { m_kib: u32::MAX, t: 1, p: 1 });
    assert!(file.open(Some("pw")).is_err());
    file.kdf = Some(fast());
    file.version = 99;
    assert!(file.open(Some("pw")).is_err());
}

/// Golden vectors: pin fn-dsa 0.2.0's key/signature byte behavior
/// (FRONTEND_DAPP_SPEC §4.4). If a dependency bump changes these, existing
/// keys/signatures are no longer byte-compatible — that's the planned FN-DSA
/// pre-standard migration event (fn-dsa README: no backward compatibility
/// before 1.0), not a test to quietly "fix".
#[test]
fn golden_vectors_pin_fn_dsa_behavior() {
    let kp = generate_keypair(&mut rng(42));
    let payload = b"argonaut golden vector payload v1";
    let envelope =
        sign_bootstrap(&kp.signing_key, &kp.verifying_key, payload, &mut rng(43)).unwrap();

    assert_eq!(
        [
            hex::encode(blake3_hash(&kp.verifying_key)),
            hex::encode(blake3_hash(&kp.signing_key)),
            hex::encode(blake3_hash(&envelope)),
        ],
        [
            "86b666a601501c7f90055e87deedbfdf81ba722b6ac48e523722898b22ea0b09",
            "8cdb2c86c1d8d4e054108d19b801ba2ffcbc3414b5337d5480e8e254395d3c14",
            "b4305eab3acdfa7f77db0bb94d6562e8b66860c1d556f2644abea232cea21b3f",
        ]
    );
}

#[test]
fn dev_keypair_is_deterministic_and_case_insensitive() {
    let a = dev_keypair("Alice");
    let b = dev_keypair("alice");
    let bob = dev_keypair("Bob");
    assert_eq!(a.verifying_key, b.verifying_key);
    assert_eq!(a.signing_key, b.signing_key);
    assert_ne!(a.verifying_key, bob.verifying_key);
    assert_eq!(a.verifying_key.len(), FALCON512_PK_LEN);
}

/// Dev keys must produce signatures the runtime accepts.
#[test]
fn dev_keypair_signs_for_runtime() {
    let kp = dev_keypair("Alice");
    let payload = b"dev payload";
    let envelope =
        sign_bootstrap(&kp.signing_key, &kp.verifying_key, payload, &mut rng(30)).unwrap();
    let decoded = ArgonautSignature::decode(&mut &envelope[..]).unwrap();
    assert!(decoded.verify(&payload[..], &AccountId32::from(account_id(&kp.verifying_key))));
}
