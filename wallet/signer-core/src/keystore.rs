//! The `.falcon.json` keystore, shared by the node CLI and the browser signer
//! (browser-generated and CLI-generated keystores are interchangeable).
//!
//! Formats:
//! * v1 (legacy, read-only): `blake3::derive_key(salt || passphrase)` as the
//!   ChaCha20-Poly1305 key, no associated data. That KDF is GPU-crackable, so
//!   v1 files can still be opened but `seal` never writes them.
//! * v2: Argon2id (parameters stored in the file) -> ChaCha20-Poly1305 with the
//!   public key bound as associated data. On load the address is recomputed
//!   from the public key and a mismatch is rejected (v1 and v2 alike).

use crate::{account_id, ss58::ss58_address, Keypair};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    ChaCha20Poly1305, Nonce,
};
use rand_core::{CryptoRng, RngCore};
use serde::{Deserialize, Serialize};

/// v1 KDF domain separator (legacy blake3 derivation).
pub const KDF_CONTEXT: &str = "argonaut-falcon-keystore-v1";
/// v2 AEAD associated-data prefix; the full AAD is this followed by the public key.
pub const AAD_CONTEXT: &[u8] = b"argonaut-falcon-keystore-v2";

/// Current on-disk version written by `seal`.
pub const KEYSTORE_VERSION: u32 = 2;

/// Argon2id parameters written by `seal` (OWASP-class: 64 MiB, 3 passes, 1 lane).
pub const DEFAULT_KDF_PARAMS: KdfParams = KdfParams { m_kib: 64 * 1024, t: 3, p: 1 };

/// Upper bounds accepted when *reading* a file, so a hostile keystore cannot
/// make a wallet allocate gigabytes or spin for minutes.
const MAX_M_KIB: u32 = 1024 * 1024;
const MAX_T: u32 = 64;
const MAX_P: u32 = 16;

/// Argon2id cost parameters, stored in the keystore file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct KdfParams {
    /// Memory cost in KiB.
    pub m_kib: u32,
    /// Time cost (passes).
    pub t: u32,
    /// Parallelism (lanes).
    pub p: u32,
}

impl KdfParams {
    /// Deliberately weak parameters so unit tests stay fast. Never write
    /// these to a real keystore.
    #[cfg(test)]
    pub const fn test_fast() -> Self {
        Self { m_kib: 8, t: 1, p: 1 }
    }
}

fn default_version() -> u32 {
    1
}

#[derive(Clone, Serialize, Deserialize)]
pub struct FalconKeystoreFile {
    /// Absent (= 1) in legacy files; `seal` writes `KEYSTORE_VERSION`.
    #[serde(default = "default_version")]
    pub version: u32,
    /// SS58-encoded AccountId (`blake3(public_key)`).
    pub address: String,
    #[serde(with = "hex::serde")]
    pub public_key: Vec<u8>,
    /// `true` if `secret_key` is ChaCha20-Poly1305-encrypted (see `kdf_salt`/`nonce`),
    /// `false` if it's the raw signing key.
    pub encrypted: bool,
    #[serde(with = "hex::serde")]
    pub secret_key: Vec<u8>,
    /// Argon2id parameters (v2, encrypted files only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kdf: Option<KdfParams>,
    #[serde(with = "hex::serde")]
    pub kdf_salt: Vec<u8>,
    #[serde(with = "hex::serde")]
    pub nonce: Vec<u8>,
}

fn derive_key_v1(kdf_salt: &[u8], passphrase: &str) -> [u8; 32] {
    let mut key_material = kdf_salt.to_vec();
    key_material.extend_from_slice(passphrase.as_bytes());
    blake3::derive_key(KDF_CONTEXT, &key_material)
}

fn derive_key_v2(
    kdf_salt: &[u8],
    passphrase: &str,
    params: &KdfParams,
) -> Result<[u8; 32], String> {
    if params.m_kib > MAX_M_KIB || params.t > MAX_T || params.p > MAX_P {
        return Err("keystore KDF parameters exceed the accepted maximum".to_string());
    }
    let argon_params = Params::new(params.m_kib, params.t, params.p, Some(32))
        .map_err(|e| format!("invalid keystore KDF parameters: {e}"))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params);
    let mut out = [0u8; 32];
    argon
        .hash_password_into(passphrase.as_bytes(), kdf_salt, &mut out)
        .map_err(|e| format!("keystore KDF failed: {e}"))?;
    Ok(out)
}

fn aad_v2(public_key: &[u8]) -> Vec<u8> {
    let mut aad = AAD_CONTEXT.to_vec();
    aad.extend_from_slice(public_key);
    aad
}

/// Seal a keypair into a v2 keystore file. With a passphrase the signing key
/// is encrypted at rest (ChaCha20-Poly1305, key from Argon2id with
/// `DEFAULT_KDF_PARAMS`, public key bound as AAD); without one it is stored in
/// the clear -- callers decide whether to warn.
pub fn seal(
    keypair: &Keypair,
    passphrase: Option<&str>,
    rng: &mut (impl RngCore + CryptoRng),
) -> Result<FalconKeystoreFile, String> {
    seal_with_params(keypair, passphrase, rng, DEFAULT_KDF_PARAMS)
}

/// `seal` with explicit Argon2id parameters (tests use cheap ones).
pub fn seal_with_params(
    keypair: &Keypair,
    passphrase: Option<&str>,
    rng: &mut (impl RngCore + CryptoRng),
    params: KdfParams,
) -> Result<FalconKeystoreFile, String> {
    let address = ss58_address(&account_id(&keypair.verifying_key));

    let (secret_key, kdf_salt, nonce, encrypted, kdf) = match passphrase {
        Some(passphrase) => {
            let mut salt = [0u8; 16];
            rng.fill_bytes(&mut salt);
            let mut nonce_bytes = [0u8; 12];
            rng.fill_bytes(&mut nonce_bytes);

            let derived_key = derive_key_v2(&salt, passphrase, &params)?;
            let cipher = ChaCha20Poly1305::new((&derived_key).into());
            let aad = aad_v2(&keypair.verifying_key);
            let ciphertext = cipher
                .encrypt(
                    Nonce::from_slice(&nonce_bytes),
                    Payload { msg: keypair.signing_key.as_ref(), aad: &aad },
                )
                .map_err(|_| "failed to encrypt signing key".to_string())?;

            (ciphertext, salt.to_vec(), nonce_bytes.to_vec(), true, Some(params))
        },
        None => (keypair.signing_key.clone(), Vec::new(), Vec::new(), false, None),
    };

    Ok(FalconKeystoreFile {
        version: KEYSTORE_VERSION,
        address,
        public_key: keypair.verifying_key.clone(),
        encrypted,
        secret_key,
        kdf,
        kdf_salt,
        nonce,
    })
}

impl FalconKeystoreFile {
    /// The address recomputed from `public_key` (`address` itself is just a
    /// label in the file and is not trusted).
    pub fn derived_address(&self) -> String {
        ss58_address(&account_id(&self.public_key))
    }

    /// Reject files whose displayed address does not match their public key.
    pub fn check_address(&self) -> Result<(), String> {
        if self.address != self.derived_address() {
            return Err("keystore address does not match its public key".to_string());
        }
        Ok(())
    }

    /// Recover the raw signing key, decrypting with `passphrase` if the file
    /// is encrypted. Verifies the address-vs-public-key binding first.
    pub fn open(&self, passphrase: Option<&str>) -> Result<Vec<u8>, String> {
        self.check_address()?;
        if !self.encrypted {
            return Ok(self.secret_key.clone());
        }
        let passphrase =
            passphrase.ok_or_else(|| "keystore is encrypted; a passphrase is required".to_string())?;
        if self.nonce.len() != 12 {
            return Err("keystore nonce has the wrong length".to_string());
        }
        let wrong = || "failed to decrypt signing key: wrong passphrase?".to_string();
        match self.version {
            1 => {
                let derived_key = derive_key_v1(&self.kdf_salt, passphrase);
                let cipher = ChaCha20Poly1305::new((&derived_key).into());
                cipher
                    .decrypt(Nonce::from_slice(&self.nonce), self.secret_key.as_ref())
                    .map_err(|_| wrong())
            },
            2 => {
                let params = self
                    .kdf
                    .as_ref()
                    .ok_or_else(|| "v2 keystore is missing its KDF parameters".to_string())?;
                let derived_key = derive_key_v2(&self.kdf_salt, passphrase, params)?;
                let cipher = ChaCha20Poly1305::new((&derived_key).into());
                let aad = aad_v2(&self.public_key);
                cipher
                    .decrypt(
                        Nonce::from_slice(&self.nonce),
                        Payload { msg: self.secret_key.as_ref(), aad: &aad },
                    )
                    .map_err(|_| wrong())
            },
            v => Err(format!("unsupported keystore version {v}")),
        }
    }
}
