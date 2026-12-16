//! S-6: durable voucher storage. The provider keeps only the HIGHEST valid
//! voucher per channel (vouchers are monotone-cumulative, D.7, so the freshest
//! one supersedes every earlier one) and writes it atomically: temp file ->
//! fsync -> rename -> fsync of the directory. A crash therefore leaves either
//! the previous voucher or the new one on disk, never a torn file, and a
//! voucher that was acknowledged to the client (data served against it) is
//! never lost.
//!
//! One file per channel: `<dir>/<channel_id>.voucher`, SCALE-encoded
//! [`StoredVoucher`].

use argonaut_primitives_falcon::FalconSignature;
use argonaut_primitives_storage::{ChannelId, Voucher};
use parity_scale_codec::{Decode, Encode};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

#[derive(Encode, Decode, Clone, Debug, PartialEq, Eq)]
pub struct StoredVoucher {
    pub voucher: Voucher,
    pub sig: FalconSignature,
}

pub struct VoucherStore {
    dir: PathBuf,
    best: Mutex<HashMap<ChannelId, StoredVoucher>>,
}

impl VoucherStore {
    /// Open (creating if needed) the store at `dir`, loading every voucher
    /// already on disk. Unreadable or corrupt files are skipped with a
    /// warning rather than failing startup (a stray temp file must not stop
    /// the daemon); a leftover `*.tmp` from a crash mid-write is deleted.
    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let mut best = HashMap::new();
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            match path.extension().and_then(|e| e.to_str()) {
                Some("tmp") => {
                    let _ = std::fs::remove_file(&path);
                }
                Some("voucher") => match Self::load_file(&path) {
                    Ok(sv) => {
                        let id = sv.voucher.channel_id;
                        if path.file_stem().and_then(|s| s.to_str()) != Some(&id.to_string()) {
                            log::warn!("voucher file {} does not match its channel id {id}; skipping", path.display());
                            continue;
                        }
                        best.insert(id, sv);
                    }
                    Err(e) => log::warn!("skipping unreadable voucher file {}: {e}", path.display()),
                },
                _ => {}
            }
        }
        Ok(Self { dir, best: Mutex::new(best) })
    }

    fn load_file(path: &Path) -> Result<StoredVoucher, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        StoredVoucher::decode(&mut &bytes[..]).map_err(|e| e.to_string())
    }

    fn path_for(&self, id: ChannelId) -> PathBuf {
        self.dir.join(format!("{id}.voucher"))
    }

    /// Persist `voucher` if it is strictly higher than the best known for its
    /// channel. Returns `Ok(true)` if it was stored (and is durable on return),
    /// `Ok(false)` if an equal-or-higher voucher already exists. The caller
    /// must have validated the signature already.
    ///
    /// Blocking file I/O under a std mutex: a voucher write is a few hundred
    /// bytes and one fsync per served stride (1 MiB), so this is cheap
    /// relative to the transfer it gates; the lock also keeps in-memory and
    /// on-disk state strictly ordered.
    pub fn record(&self, voucher: Voucher, sig: FalconSignature) -> std::io::Result<bool> {
        let mut best = self.best.lock().expect("voucher store lock poisoned");
        if best.get(&voucher.channel_id).is_some_and(|b| b.voucher.cumulative >= voucher.cumulative) {
            return Ok(false);
        }
        let sv = StoredVoucher { voucher, sig };
        write_atomic(&self.path_for(sv.voucher.channel_id), &sv.encode())?;
        best.insert(sv.voucher.channel_id, sv);
        Ok(true)
    }

    pub fn best(&self, id: ChannelId) -> Option<StoredVoucher> {
        self.best.lock().expect("voucher store lock poisoned").get(&id).cloned()
    }

    /// Snapshot of the best voucher of every channel, ordered by channel id.
    pub fn all(&self) -> Vec<StoredVoucher> {
        let mut v: Vec<StoredVoucher> =
            self.best.lock().expect("voucher store lock poisoned").values().cloned().collect();
        v.sort_by_key(|s| s.voucher.channel_id);
        v
    }
}

/// temp file in the same directory -> write -> fsync -> rename over `path` ->
/// fsync the directory so the rename itself is durable.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut tmp_name = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    tmp_name.push(".tmp");
    let tmp = dir.join(tmp_name);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    std::fs::File::open(dir)?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sp_core::bounded::BoundedVec;

    fn sig(b: u8) -> FalconSignature {
        FalconSignature(BoundedVec::try_from(vec![b; 8]).unwrap())
    }

    fn v(channel_id: ChannelId, cumulative: u128) -> Voucher {
        Voucher { channel_id, cumulative }
    }

    #[test]
    fn keeps_only_the_highest_voucher_per_channel() {
        let dir = tempfile::tempdir().unwrap();
        let store = VoucherStore::open(dir.path().to_path_buf()).unwrap();
        assert!(store.record(v(1, 100), sig(1)).unwrap());
        assert!(store.record(v(1, 300), sig(3)).unwrap());
        // Lower and equal vouchers are ignored.
        assert!(!store.record(v(1, 200), sig(2)).unwrap());
        assert!(!store.record(v(1, 300), sig(9)).unwrap());
        let best = store.best(1).unwrap();
        assert_eq!(best.voucher.cumulative, 300);
        assert_eq!(best.sig, sig(3));
    }

    #[test]
    fn channels_are_independent() {
        let dir = tempfile::tempdir().unwrap();
        let store = VoucherStore::open(dir.path().to_path_buf()).unwrap();
        store.record(v(1, 100), sig(1)).unwrap();
        store.record(v(2, 50), sig(2)).unwrap();
        let all = store.all();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].voucher.channel_id, 1);
        assert_eq!(all[1].voucher.cumulative, 50);
    }

    #[test]
    fn survives_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = VoucherStore::open(dir.path().to_path_buf()).unwrap();
            store.record(v(7, 10), sig(1)).unwrap();
            store.record(v(7, 25), sig(2)).unwrap();
        }
        let reopened = VoucherStore::open(dir.path().to_path_buf()).unwrap();
        let best = reopened.best(7).unwrap();
        assert_eq!(best.voucher.cumulative, 25);
        assert_eq!(best.sig, sig(2));
        // And it still refuses to go backwards.
        assert!(!reopened.record(v(7, 20), sig(3)).unwrap());
    }

    #[test]
    fn write_leaves_no_temp_file_and_open_cleans_stale_ones() {
        let dir = tempfile::tempdir().unwrap();
        let store = VoucherStore::open(dir.path().to_path_buf()).unwrap();
        store.record(v(3, 5), sig(1)).unwrap();
        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["3.voucher".to_string()]);

        // A torn write from a crash: a stale temp file plus a garbage voucher.
        std::fs::write(dir.path().join("9.voucher.tmp"), b"partial").unwrap();
        std::fs::write(dir.path().join("8.voucher"), b"garbage").unwrap();
        let reopened = VoucherStore::open(dir.path().to_path_buf()).unwrap();
        assert!(!dir.path().join("9.voucher.tmp").exists());
        assert!(reopened.best(8).is_none());
        assert_eq!(reopened.best(3).unwrap().voucher.cumulative, 5);
    }
}
