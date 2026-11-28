use dtlv_kv::KvStore;
use dtlv_search::{Metric, VectorIndex};
use tempfile::tempdir;

const SIZE: usize = 64 * 1024 * 1024;

fn point(e: u64) -> Vec<f32> {
    vec![
        (e as f32 * 0.37).sin() * 10.0,
        (e as f32 * 0.11).cos() * 10.0,
    ]
}

fn open_index(store: &KvStore) -> VectorIndex {
    let mut w = store.write_txn().unwrap();
    let idx = VectorIndex::open(store, &mut w, "v", Metric::Euclidean).unwrap();
    w.commit().unwrap();
    idx
}

#[test]
fn saved_graph_is_loaded_after_restart() {
    let dir = tempdir().unwrap();
    let queries = [[0.5_f32, 0.5], [-4.0, 9.0], [7.0, -3.0]];
    let before: Vec<_>;
    {
        let store = KvStore::open(dir.path(), SIZE, 8).unwrap();
        let idx = open_index(&store);
        let mut w = store.write_txn().unwrap();
        for e in 1..=600u64 {
            idx.add_vec(&mut w, e, &point(e)).unwrap();
        }
        w.commit().unwrap();
        let r = store.read_txn().unwrap();
        before = queries
            .iter()
            .map(|q| idx.search_vec(&r, q, 5).unwrap())
            .collect();
        drop(r);
        assert_eq!(idx.stats().rebuilds, 1);

        let mut w = store.write_txn().unwrap();
        assert!(idx.persist_graph(&mut w).unwrap());
        w.commit().unwrap();
    }

    let store = KvStore::open(dir.path(), SIZE, 8).unwrap();
    let idx = open_index(&store);
    let r = store.read_txn().unwrap();
    for (q, expected) in queries.iter().zip(&before) {
        assert_eq!(&idx.search_vec(&r, q, 5).unwrap(), expected);
    }
    let stats = idx.stats();
    assert_eq!(stats.rebuilds, 0);
    assert_eq!(stats.loaded, 1);
}

#[test]
fn stale_saved_graph_replays_newer_writes() {
    let dir = tempdir().unwrap();
    {
        let store = KvStore::open(dir.path(), SIZE, 8).unwrap();
        let idx = open_index(&store);
        let mut w = store.write_txn().unwrap();
        for e in 1..=600u64 {
            idx.add_vec(&mut w, e, &point(e)).unwrap();
        }
        w.commit().unwrap();
        let r = store.read_txn().unwrap();
        idx.search_vec(&r, &[0.0, 0.0], 5).unwrap();
        drop(r);
        let mut w = store.write_txn().unwrap();
        assert!(idx.persist_graph(&mut w).unwrap());
        w.commit().unwrap();

        let mut w = store.write_txn().unwrap();
        for e in 601..=605u64 {
            idx.add_vec(&mut w, e, &[100.0 + e as f32, -50.0 - e as f32])
                .unwrap();
        }
        w.commit().unwrap();
    }

    let store = KvStore::open(dir.path(), SIZE, 8).unwrap();
    let idx = open_index(&store);
    let r = store.read_txn().unwrap();
    let hits = idx
        .search_vec(&r, &[100.0 + 603.0, -50.0 - 603.0], 3)
        .unwrap();
    assert_eq!(hits[0].0, 603);
    let stats = idx.stats();
    assert_eq!(stats.loaded, 1);
    assert_eq!(stats.rebuilds, 0);
    assert!(stats.incremental_updates >= 1);
}
