//! `falcon-key` CLI subcommand (architecture guide §2.4).
//!
//! Generates a Falcon-512 keypair, derives its AccountId (`blake3(pk)`), and writes a
//! keystore file `{address}.falcon.json`. Substrate's stock `sc-cli key generate` is
//! hardcoded to ed25519/sr25519/ecdsa (`CryptoScheme` is a closed enum in
//! `sc-cli`) and cannot be extended, so this is a bespoke subcommand rather than a
//! plugin into the stock one.
//!
//! Keygen, keystore sealing (ChaCha20-Poly1305 under an Argon2id-derived
//! key when a passphrase is given), and address derivation live in
//! `argonaut-signer-core` (`wallet/signer-core`), shared byte-for-byte with the
//! browser signer (`wallet/signer-wasm`); this module is the clap shell + file I/O.

use argonaut_signer_core::{dev_keypair, generate_keypair, keystore};
use crate::passphrase::PassphraseArgs;
use clap::Parser;
use rand_core::{OsRng, RngCore, SeedableRng};
use std::path::PathBuf;

pub use argonaut_signer_core::keystore::FalconKeystoreFile;

#[derive(Debug, clap::Subcommand)]
pub enum FalconKeySubcommand {
    /// Generate a new Falcon-512 keypair and write a keystore file.
    Generate(FalconKeyGenerateCmd),
    /// Print the address encoded in an existing keystore file, without decrypting it.
    Inspect(FalconKeyInspectCmd),
}

impl FalconKeySubcommand {
    pub fn run(&self) -> Result<(), String> {
        match self {
            Self::Generate(cmd) => cmd.run(),
            Self::Inspect(cmd) => cmd.run(),
        }
    }
}

#[derive(Debug, Parser)]
pub struct FalconKeyGenerateCmd {
    /// Directory to write the keystore file into.
    #[arg(long, default_value = ".")]
    pub output_dir: PathBuf,

    /// Encrypt the signing key with a passphrase (env var / file / prompt; the
    /// old `--passphrase <value>` still works but is deprecated). Without any
    /// source, the keystore file is written in the clear (fine for throwaway
    /// devnet accounts only).
    #[command(flatten)]
    pub passphrase: PassphraseArgs,

    /// W-2: write the well-known, publicly reproducible DEV key with this name
    /// (e.g. `alice`, `bob`, `alice//stash`) -- the same Falcon keys the dev
    /// chain specs endow and use for sudo. Never use for value.
    #[arg(long, value_name = "NAME")]
    pub dev_seed: Option<String>,
}

#[derive(Debug, Parser)]
pub struct FalconKeyInspectCmd {
    /// Path to a `.falcon.json` keystore file.
    pub keystore_path: PathBuf,
}

impl FalconKeyGenerateCmd {
    pub fn run(&self) -> Result<(), String> {
        let keypair = match &self.dev_seed {
            Some(name) => {
                eprintln!(
                    "warning: --dev-seed {name} derives a PUBLIC, well-known key. \
                     Devnet use only."
                );
                dev_keypair(name)
            },
            None => {
                let mut seed = [0u8; 32];
                OsRng.fill_bytes(&mut seed);
                let mut rng = rand_chacha::ChaCha20Rng::from_seed(seed);
                generate_keypair(&mut rng)
            },
        };

        let passphrase = self.passphrase.resolve(self.passphrase.passphrase_prompt)?;
        if passphrase.is_none() {
            eprintln!(
                "warning: no --passphrase given; writing the signing key UNENCRYPTED. \
                 Only use this for throwaway devnet accounts."
            );
        }
        let file = keystore::seal(&keypair, passphrase.as_deref(), &mut OsRng)?;
        let address = file.address.clone();

        std::fs::create_dir_all(&self.output_dir).map_err(|e| e.to_string())?;
        let path = self.output_dir.join(format!("{address}.falcon.json"));
        let json = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
        write_private_file(&path, json.as_bytes()).map_err(|e| e.to_string())?;

        println!("Generated Falcon-512 keypair");
        println!("  Address:  {address}");
        println!("  Keystore: {}", path.display());
        Ok(())
    }
}

/// W-8: write `bytes` to `path` readable/writable by the owner only (0o600 on
/// unix). The mode is applied at creation, so the secret is never briefly
/// world-readable; an existing file is tightened too.
pub fn write_private_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    file.write_all(bytes)
}

impl FalconKeyInspectCmd {
    pub fn run(&self) -> Result<(), String> {
        let json = std::fs::read_to_string(&self.keystore_path).map_err(|e| e.to_string())?;
        let file: FalconKeystoreFile = serde_json::from_str(&json).map_err(|e| e.to_string())?;
        println!("Address:    {}", file.address);
        println!("Public key: {}", hex::encode(&file.public_key));
        println!("Encrypted:  {}", file.encrypted);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn keystore_files_are_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("k.falcon.json");
        // Pre-existing permissive file gets tightened too.
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private_file(&path, b"secret").unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");

        let fresh = dir.path().join("fresh.falcon.json");
        write_private_file(&fresh, b"x").unwrap();
        assert_eq!(std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn dev_seed_writes_the_chain_spec_account() {
        let dir = tempfile::tempdir().unwrap();
        let cmd = FalconKeyGenerateCmd {
            output_dir: dir.path().to_path_buf(),
            passphrase: PassphraseArgs::default(),
            dev_seed: Some("Alice".into()),
        };
        cmd.run().unwrap();
        let entry = std::fs::read_dir(dir.path()).unwrap().next().unwrap().unwrap();
        let file: FalconKeystoreFile =
            serde_json::from_str(&std::fs::read_to_string(entry.path()).unwrap()).unwrap();
        assert_eq!(file.public_key, dev_keypair("alice").verifying_key);
        assert_eq!(file.open(None).unwrap(), dev_keypair("alice").signing_key);
    }
}
