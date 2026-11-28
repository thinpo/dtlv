//! SQLite snapshot export and LMDB restore helpers for `Conn`.

use std::path::Path;

use dtlv_kv::{KvError, KvStore, ReadTxn};

use crate::{AttrSpec, Conn, DatalogError, IndexKind, fts_key};

/// Removes the given suffixed variants of a SQLite path (e.g. `""`, `"-wal"`, `"-shm"`);
/// missing files are fine.
fn remove_sqlite_files(path: &Path, suffixes: &[&str]) -> Result<(), DatalogError> {
    for suffix in suffixes {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        match std::fs::remove_file(&p) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(KvError::from(e).into()),
        }
    }
    Ok(())
}

fn sibling_tmp_path(path: &Path) -> std::path::PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".tmp");
    p.into()
}

impl Conn {
    /// Persist a consistent snapshot of `meta`, `eav`, `aev`, `ave`, `vae`, and `vec_idx`
    /// from this connection into a portable SQLite file at `sqlite_path`.
    pub fn save_to_sqlite<P: AsRef<Path>>(
        &self,
        rtxn: &ReadTxn<'_>,
        sqlite_path: P,
    ) -> Result<(), DatalogError> {
        // Write to a sibling temp file and rename over the destination on success,
        // so a failed save never leaves a half-written or stale snapshot behind.
        let path = sqlite_path.as_ref();
        let tmp = sibling_tmp_path(path);
        if let Err(e) = self.write_sqlite_snapshot(rtxn, &tmp) {
            let _ = remove_sqlite_files(&tmp, &["", "-wal", "-shm"]);
            return Err(e);
        }
        // Stale sidecars of the old destination would be replayed onto the new file, so
        // drop them first. The old main file is left intact until rename replaces it
        // atomically, so any failure before this point keeps the previous snapshot.
        remove_sqlite_files(path, &["-wal", "-shm"])?;
        if let Err(e) = std::fs::rename(&tmp, path) {
            let _ = remove_sqlite_files(&tmp, &["", "-wal", "-shm"]);
            return Err(KvError::from(e).into());
        }
        Ok(())
    }

    fn write_sqlite_snapshot(&self, rtxn: &ReadTxn<'_>, tmp: &Path) -> Result<(), DatalogError> {
        remove_sqlite_files(tmp, &["", "-wal", "-shm"])?;
        let dst = KvStore::open_sqlite(tmp)?;
        let mut wtxn = dst.write_txn()?;
        for (dbi_name, s_db) in [
            ("meta", &self.meta),
            ("eav", &self.eav),
            ("aev", &self.aev),
            ("ave", &self.ave),
            ("vae", &self.vae),
        ] {
            let dst_db = dst.open_db(&mut wtxn, dbi_name)?;
            for item in s_db.iter(rtxn)? {
                let (k, v) = item?;
                dst_db.put(&mut wtxn, k.as_ref(), v.as_ref())?;
            }
        }
        let dst_vec = dst.open_db(&mut wtxn, "vec_idx")?;
        for (eid, vec) in self.vec_idx.dump_vecs(rtxn)? {
            let mut bytes = Vec::with_capacity(vec.len() * 4);
            for f in vec {
                bytes.extend_from_slice(&f.to_le_bytes());
            }
            dst_vec.put(&mut wtxn, &eid.to_be_bytes(), &bytes)?;
        }
        wtxn.commit()?;
        dst.sync()?;
        drop(dst); // closing the last connection checkpoints and removes the tmp WAL
        Ok(())
    }

    /// Restore an LMDB-backed `Conn` at `lmdb_dir` from a SQLite snapshot at `sqlite_path`.
    pub fn load_from_sqlite<P: AsRef<Path>, Q: AsRef<Path>>(
        lmdb_dir: P,
        sqlite_path: Q,
        schema: Vec<AttrSpec>,
    ) -> Result<Self, DatalogError> {
        let src = Self::open_sqlite(sqlite_path, schema.clone())?;
        let srtxn = src.read_txn()?;
        let dst = Self::open(lmdb_dir, schema)?;
        let mut wtxn = dst.store.write_txn()?;
        for (src_db, dst_db) in [
            (&src.meta, &dst.meta),
            (&src.eav, &dst.eav),
            (&src.aev, &dst.aev),
            (&src.ave, &dst.ave),
            (&src.vae, &dst.vae),
        ] {
            for item in src_db.iter(&srtxn)? {
                let (k, v) = item?;
                dst_db.put(&mut wtxn, k.as_ref(), v.as_ref())?;
            }
        }
        wtxn.commit()?;
        for (eid, vec) in src.vec_idx.dump_vecs(&srtxn)? {
            dst.add_vec(eid, &vec)?;
        }
        // Rebuild FTS index from EAV for all fulltext attributes
        let datoms = dst.datoms(&dst.read_txn()?, IndexKind::Eavt)?;
        let mut fwtxn = dst.store.write_txn()?;
        for (eid, attr_name, val) in datoms {
            if let Ok(aid) = dst.attr_id(&attr_name)
                && dst.attrs[&aid].fulltext
                && let Some(txt) = val.as_str()
            {
                dst.fts
                    .index_entry(&mut fwtxn, &fts_key(eid, aid, &val), txt)?;
            }
        }
        fwtxn.commit()?;
        Ok(dst)
    }
}
