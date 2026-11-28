use std::io::Write;
use std::ops::Bound;

use dtlv_kv::durable::{append_unapplied, Durability, DurableKv, Op};
use dtlv_kv::{KvError, KvStore, ListDb};
use tempfile::tempdir;

fn all_stores(dir: &std::path::Path) -> Vec<KvStore> {
    vec![
        KvStore::open(dir.join("lmdb"), 8 * 1024 * 1024, 16).unwrap(),
        KvStore::open_sqlite(dir.join("db.sqlite")).unwrap(),
        KvStore::open_redb(dir.join("db.redb")).unwrap(),
        KvStore::open_mem(),
    ]
}

#[test]
fn invalid_table_names_rejected_on_sqlite() {
    let dir = tempdir().unwrap();
    let store = KvStore::open_sqlite(dir.path().join("s.sqlite")).unwrap();
    let mut w = store.write_txn().unwrap();
    for bad in ["", "a-b", "a.b", "x\"; DROP TABLE t;--"] {
        let err = store.open_db(&mut w, bad);
        assert!(matches!(err, Err(KvError::InvalidTableName(_))), "expected InvalidTableName for {bad:?}");
    }
}

#[test]
fn prefix_0xff_bounds_and_utilities_across_backends() {
    let dir = tempdir().unwrap();
    for store in all_stores(dir.path()) {
        let mut w = store.write_txn().unwrap();
        let db = store.open_db(&mut w, "edge").unwrap();
        db.put(&mut w, &[0xff, 0xff, 0x01], b"a").unwrap();
        db.put(&mut w, &[0xff, 0xff, 0x02], b"b").unwrap();
        db.put(&mut w, &[0x00, 0xff], b"zero").unwrap();
        w.commit().unwrap();

        let r = store.read_txn().unwrap();
        // Unbounded upper bound when prefix is all 0xff
        assert_eq!(db.prefix_count_capped(&r, &[0xff, 0xff], 10).unwrap(), 2);
        assert_eq!(
            db.first_by_prefix(&r, &[0xff, 0xff]).unwrap(),
            Some((vec![0xff, 0xff, 0x01], b"a".to_vec()))
        );
        assert_eq!(db.rank(&r, &[0xff, 0xff, 0x02]).unwrap(), 2);
        assert_eq!(
            db.by_rank(&r, 1).unwrap(),
            Some((vec![0xff, 0xff, 0x01], b"a".to_vec()))
        );
        assert_eq!(db.by_rank(&r, 99).unwrap(), None);
        assert_eq!(
            db.key_range_count(&r, Bound::Included(&[0xff, 0xff][..]), Bound::Unbounded).unwrap(),
            2
        );
        assert_eq!(db.first_n(&r, 2).unwrap().len(), 2);
        drop(r);

        let mut w = store.write_txn().unwrap();
        assert_eq!(db.clear(&mut w).unwrap(), 3);
        w.commit().unwrap();
        let r = store.read_txn().unwrap();
        assert!(db.is_empty(&r).unwrap());
    }
}

#[test]
fn uncommitted_write_txns_roll_back_and_mem_delta_merges_deletes() {
    let dir = tempdir().unwrap();
    for store in all_stores(dir.path()) {
        let mut w = store.write_txn().unwrap();
        let db = store.open_db(&mut w, "tx").unwrap();
        db.put(&mut w, b"k1", b"v1").unwrap();
        db.put(&mut w, b"k2", b"v2").unwrap();
        w.commit().unwrap();

        // Write and drop without commit -> must roll back on every backend.
        {
            let mut w = store.write_txn().unwrap();
            db.put(&mut w, b"k1", b"dirty").unwrap();
            db.put(&mut w, b"k3", b"v3").unwrap();
            db.delete(&mut w, b"k2").unwrap();
        }
        let r = store.read_txn().unwrap();
        assert_eq!(db.get(&r, b"k1").unwrap().as_deref(), Some(b"v1".as_slice()));
        assert_eq!(db.get(&r, b"k2").unwrap().as_deref(), Some(b"v2".as_slice()));
        assert_eq!(db.get(&r, b"k3").unwrap(), None);
        drop(r);

        // In-flight write txn sees its own delete of the first key.
        let mut w = store.write_txn().unwrap();
        assert!(db.delete(&mut w, b"k1").unwrap());
        assert!(!db.delete(&mut w, b"k1").unwrap());
        assert_eq!(
            db.first_by_prefix_rw(&w, b"k").unwrap(),
            Some((b"k2".to_vec(), b"v2".to_vec()))
        );
    }
}

#[test]
fn list_db_handles_embedded_nul_bytes_and_empty_clears() {
    let dir = tempdir().unwrap();
    for store in all_stores(dir.path()) {
        let mut w = store.write_txn().unwrap();
        let list = ListDb::open(&store, &mut w, "l").unwrap();
        list.put_item(&mut w, b"k\x00a", b"v1").unwrap();
        list.put_item(&mut w, b"k\x00a", b"v0").unwrap();
        list.put_item(&mut w, b"k\x00a\x00", b"v2").unwrap();
        w.commit().unwrap();

        let r = store.read_txn().unwrap();
        assert_eq!(list.values(&r, b"k\x00a").unwrap(), vec![b"v0".to_vec(), b"v1".to_vec()]);
        assert_eq!(list.count(&r, b"k\x00a").unwrap(), 2);
        assert_eq!(list.all(&r).unwrap().len(), 2);
        drop(r);

        let mut w = store.write_txn().unwrap();
        assert!(!list.del_item(&mut w, b"k\x00a", b"missing").unwrap());
        assert_eq!(list.clear_key(&mut w, b"missing").unwrap(), 0);
        assert_eq!(list.clear_key(&mut w, b"k\x00a").unwrap(), 2);
        w.commit().unwrap();
    }
}

#[test]
fn durable_kv_handles_corrupt_oversized_length_and_empty_batches() {
    let dir = tempdir().unwrap();
    let wal_dir = dir.path().join("wal");
    {
        let store = KvStore::open_sqlite(dir.path().join("s.sqlite")).unwrap();
        let d = DurableKv::open(store, &wal_dir, Durability::Relaxed).unwrap();
        let lsn1 = d.write(&[]).unwrap();
        assert_eq!(lsn1, 1);
        let lsn2 = d
            .write(&[Op::Put {
                table: "t".into(),
                key: b"k".to_vec(),
                val: b"v".to_vec(),
            }])
            .unwrap();
        assert_eq!(lsn2, 2);
    }

    // Append a corrupt header claiming u32::MAX payload bytes (must not OOM or panic)
    let log_path = wal_dir.join("wal.log");
    let valid_len = std::fs::metadata(&log_path).unwrap().len();
    {
        let mut f = std::fs::OpenOptions::new().append(true).open(&log_path).unwrap();
        f.write_all(&u32::MAX.to_le_bytes()).unwrap();
        f.write_all(&0x1234_5678u32.to_le_bytes()).unwrap();
    }

    append_unapplied(
        &wal_dir,
        3,
        &[Op::Delete {
            table: "t".into(),
            key: b"k".to_vec(),
        }],
    )
    .unwrap();

    // Corrupt oversized record truncated out the appended record too; valid prefix stays at valid_len.
    let store2 = KvStore::open_sqlite(dir.path().join("s.sqlite")).unwrap();
    let d2 = DurableKv::open(store2, &wal_dir, Durability::Strict).unwrap();
    assert_eq!(std::fs::metadata(&log_path).unwrap().len(), valid_len);
    assert_eq!(d2.applied_lsn().unwrap(), 2);
}
