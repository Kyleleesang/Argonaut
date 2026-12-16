//! S-10: handling of secret material. Key files are created owner-only
//! (0o600) from the first byte written, and the keystore passphrase no longer
//! has to appear on the command line (where `ps` and shell history expose it).

use std::io::Write;
use std::path::Path;

/// Env var consulted for the keystore passphrase.
pub const PASSPHRASE_ENV: &str = "ARGONAUT_PASSPHRASE";

/// Write `bytes` to `path`, creating it with mode 0o600 on unix (and
/// tightening an existing file's mode), then fsync.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    set_private(path)?;
    f.write_all(bytes)?;
    f.sync_all()
}

/// chmod 0o600 (no-op off unix). Used for key files that already exist.
pub fn set_private(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// Pick the passphrase from, in order: a file's contents, the environment,
/// then the (deprecated) command-line value. Returns the passphrase and
/// whether the deprecated argv value was the one used. A single trailing
/// newline in file/env input is stripped; an empty result counts as absent.
pub fn resolve_passphrase(
    file_contents: Option<&str>,
    env_value: Option<&str>,
    argv_value: Option<&str>,
) -> (Option<String>, bool) {
    let clean = |s: &str| {
        let t = s.strip_suffix('\n').unwrap_or(s);
        let t = t.strip_suffix('\r').unwrap_or(t);
        (!t.is_empty()).then(|| t.to_string())
    };
    if let Some(p) = file_contents.and_then(clean) {
        return (Some(p), false);
    }
    if let Some(p) = env_value.and_then(clean) {
        return (Some(p), false);
    }
    match argv_value.filter(|s| !s.is_empty()) {
        Some(p) => (Some(p.to_string()), true),
        None => (None, false),
    }
}

/// Resolve the passphrase from `--passphrase-file`, `ARGONAUT_PASSPHRASE`, or
/// the deprecated `--passphrase`, warning in the last case.
pub fn load_passphrase(passphrase_file: Option<&Path>, argv: Option<&str>) -> anyhow::Result<Option<String>> {
    let file_contents = match passphrase_file {
        Some(p) => Some(std::fs::read_to_string(p).map_err(|e| anyhow::anyhow!("reading {}: {e}", p.display()))?),
        None => None,
    };
    let env_value = std::env::var(PASSPHRASE_ENV).ok();
    let (pass, used_argv) = resolve_passphrase(file_contents.as_deref(), env_value.as_deref(), argv);
    if used_argv {
        log::warn!(
            "--passphrase on the command line is deprecated (visible in `ps` and shell history); \
             use --passphrase-file or the {PASSPHRASE_ENV} environment variable"
        );
    }
    Ok(pass)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn precedence_is_file_then_env_then_argv() {
        assert_eq!(resolve_passphrase(Some("f\n"), Some("e"), Some("a")), (Some("f".into()), false));
        assert_eq!(resolve_passphrase(None, Some("e\r\n"), Some("a")), (Some("e".into()), false));
        assert_eq!(resolve_passphrase(None, None, Some("a")), (Some("a".into()), true));
        assert_eq!(resolve_passphrase(None, None, None), (None, false));
    }

    #[test]
    fn empty_sources_are_skipped() {
        assert_eq!(resolve_passphrase(Some("\n"), Some(""), Some("a")), (Some("a".into()), true));
        assert_eq!(resolve_passphrase(Some(""), None, Some("")), (None, false));
    }

    #[test]
    fn only_one_trailing_newline_is_stripped() {
        assert_eq!(resolve_passphrase(Some("pass word\n\n"), None, None).0, Some("pass word\n".into()));
    }

    #[cfg(unix)]
    #[test]
    fn write_private_creates_0600_and_tightens_existing() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("k");
        write_private(&p, b"secret").unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read(&p).unwrap(), b"secret");

        let q = dir.path().join("loose");
        std::fs::write(&q, b"x").unwrap();
        std::fs::set_permissions(&q, std::fs::Permissions::from_mode(0o644)).unwrap();
        write_private(&q, b"y").unwrap();
        assert_eq!(std::fs::metadata(&q).unwrap().permissions().mode() & 0o777, 0o600);
    }
}
