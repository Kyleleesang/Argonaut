//! W-8: where a keystore passphrase comes from. Passing it as `--passphrase
//! <value>` leaks it into the process list and shell history, so the preferred
//! sources are an environment variable (`--passphrase-env VAR`), a file
//! (`--passphrase-file PATH`) or an interactive prompt (`--passphrase-prompt`,
//! also the default when opening an encrypted keystore). The old argv form
//! still works but prints a deprecation warning.

use clap::Args;
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Args)]
pub struct PassphraseArgs {
    /// DEPRECATED: passphrase on the command line (visible in `ps` and shell
    /// history). Use --passphrase-env, --passphrase-file or --passphrase-prompt.
    #[arg(
        long,
        conflicts_with_all = ["passphrase_env", "passphrase_file", "passphrase_prompt"]
    )]
    pub passphrase: Option<String>,

    /// Read the passphrase from this environment variable.
    #[arg(long, value_name = "VAR", conflicts_with_all = ["passphrase_file", "passphrase_prompt"])]
    pub passphrase_env: Option<String>,

    /// Read the passphrase from this file (first line; trailing newline stripped).
    #[arg(long, value_name = "PATH", conflicts_with = "passphrase_prompt")]
    pub passphrase_file: Option<PathBuf>,

    /// Prompt for the passphrase on the terminal (no echo).
    #[arg(long)]
    pub passphrase_prompt: bool,
}

impl PassphraseArgs {
    /// Whether any source was selected explicitly.
    pub fn is_set(&self) -> bool {
        self.passphrase.is_some()
            || self.passphrase_env.is_some()
            || self.passphrase_file.is_some()
            || self.passphrase_prompt
    }

    /// Resolve the passphrase from the selected source. `Ok(None)` means no
    /// source was selected. `confirm` asks twice when prompting (new keystores).
    pub fn resolve(&self, confirm: bool) -> Result<Option<String>, String> {
        let value = if let Some(p) = &self.passphrase {
            eprintln!(
                "warning: --passphrase on the command line is deprecated (it leaks via the \
                 process list and shell history); use --passphrase-env, --passphrase-file or \
                 --passphrase-prompt."
            );
            p.clone()
        } else if let Some(var) = &self.passphrase_env {
            std::env::var(var).map_err(|_| format!("environment variable {var} is not set"))?
        } else if let Some(path) = &self.passphrase_file {
            let raw = std::fs::read_to_string(path)
                .map_err(|e| format!("cannot read passphrase file {}: {e}", path.display()))?;
            raw.lines().next().unwrap_or("").to_string()
        } else if self.passphrase_prompt {
            return prompt(confirm).map(Some);
        } else {
            return Ok(None);
        };
        if value.is_empty() {
            return Err("passphrase must not be empty".to_string());
        }
        Ok(Some(value))
    }

    /// For opening an existing keystore: an explicit source wins; otherwise an
    /// encrypted keystore triggers a prompt and a plaintext one needs nothing.
    pub fn resolve_for_open(&self, keystore_encrypted: bool) -> Result<Option<String>, String> {
        match self.resolve(false)? {
            Some(p) => Ok(Some(p)),
            None if keystore_encrypted => prompt(false).map(Some),
            None => Ok(None),
        }
    }
}

fn prompt(confirm: bool) -> Result<String, String> {
    let first = rpassword::prompt_password("Passphrase: ").map_err(|e| e.to_string())?;
    if first.is_empty() {
        return Err("passphrase must not be empty".to_string());
    }
    if confirm {
        let second =
            rpassword::prompt_password("Repeat passphrase: ").map_err(|e| e.to_string())?;
        if first != second {
            return Err("passphrases do not match".to_string());
        }
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct Wrapper {
        #[command(flatten)]
        pass: PassphraseArgs,
    }

    #[test]
    fn no_source_resolves_to_none() {
        let w = Wrapper::parse_from(["x"]);
        assert!(!w.pass.is_set());
        assert_eq!(w.pass.resolve(false).unwrap(), None);
        assert_eq!(w.pass.resolve_for_open(false).unwrap(), None);
    }

    #[test]
    fn env_source() {
        std::env::set_var("ARGONAUT_TEST_PASSPHRASE_ENV", "from-env");
        let w = Wrapper::parse_from(["x", "--passphrase-env", "ARGONAUT_TEST_PASSPHRASE_ENV"]);
        assert_eq!(w.pass.resolve(false).unwrap().as_deref(), Some("from-env"));
        let missing = Wrapper::parse_from(["x", "--passphrase-env", "ARGONAUT_TEST_UNSET_VAR_XYZ"]);
        assert!(missing.pass.resolve(false).is_err());
    }

    #[test]
    fn file_source_strips_newline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pw");
        std::fs::write(&path, "from-file\r\nsecond line ignored\n").unwrap();
        let w = Wrapper::parse_from(["x", "--passphrase-file", path.to_str().unwrap()]);
        assert_eq!(w.pass.resolve(false).unwrap().as_deref(), Some("from-file"));
        std::fs::write(&path, "\n").unwrap();
        assert!(w.pass.resolve(false).is_err(), "empty passphrase is rejected");
    }

    #[test]
    fn legacy_argv_still_works() {
        let w = Wrapper::parse_from(["x", "--passphrase", "legacy"]);
        assert_eq!(w.pass.resolve(false).unwrap().as_deref(), Some("legacy"));
    }

    #[test]
    fn sources_are_mutually_exclusive() {
        assert!(Wrapper::try_parse_from(["x", "--passphrase", "a", "--passphrase-env", "B"]).is_err());
        assert!(Wrapper::try_parse_from(["x", "--passphrase-env", "A", "--passphrase-file", "f"]).is_err());
        assert!(Wrapper::try_parse_from(["x", "--passphrase-file", "f", "--passphrase-prompt"]).is_err());
    }
}
