use std::sync::Arc;
use std::thread;

use dtlv_kv::{KvError, KvStore};
use dtlv_search::{FtsConfig, FullTextIndex, Metric, Query, VectorIndex, analyze};
use tempfile::tempdir;

#[test]
fn vector_index_zero_k_zero_norm_metrics_and_concurrent_reads() {
    let dir = tempdir().unwrap();
    for metric in [Metric::Cosine, Metric::Euclidean, Metric::DotProduct] {
        let store = KvStore::open_mem();
        let mut w = store.write_txn().unwrap();
        let idx = VectorIndex::open(&store, &mut w, "v", metric).unwrap();
        idx.add_vec(&mut w, 1, &[0.0, 0.0, 0.0]).unwrap();
        idx.add_vec(&mut w, 2, &[1.0, 0.0, 0.0]).unwrap();
        w.commit().unwrap();

        let r = store.read_txn().unwrap();
        assert!(idx.search_vec(&r, &[1.0, 0.0, 0.0], 0).unwrap().is_empty());
        let hits = idx.search_vec(&r, &[0.0, 0.0, 0.0], 2).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|(_, d)| d.is_finite()));
    }

    // Build HNSW (> 512 vectors) and verify concurrent searches + tombstone compaction.
    let store = Arc::new(KvStore::open(dir.path().join("lmdb"), 32 * 1024 * 1024, 16).unwrap());
    let mut w = store.write_txn().unwrap();
    let idx = Arc::new(VectorIndex::open(&store, &mut w, "vec", Metric::Euclidean).unwrap());
    for i in 1..=600u64 {
        idx.add_vec(&mut w, i, &[i as f32, (i % 7) as f32]).unwrap();
    }
    w.commit().unwrap();

    // Prime HNSW graph once
    {
        let r = store.read_txn().unwrap();
        assert_eq!(idx.search_vec(&r, &[100.0, 2.0], 5).unwrap().len(), 5);
    }

    // Concurrent read searches share the RwLock read path cleanly.
    let mut handles = Vec::new();
    for t in 0..4 {
        let store = Arc::clone(&store);
        let idx = Arc::clone(&idx);
        handles.push(thread::spawn(move || {
            let r = store.read_txn().unwrap();
            let hits = idx.search_vec(&r, &[(t * 50 + 10) as f32, 1.0], 3).unwrap();
            assert_eq!(hits.len(), 3);
        }));
    }
    for h in handles {
        h.join().unwrap();
    }

    // Trigger > 1000 tombstones with dead > live_len to exercise needs_compaction() rebuild.
    let mut w = store.write_txn().unwrap();
    for round in 0..2 {
        for i in 1..=550u64 {
            idx.add_vec(&mut w, i, &[(i + round) as f32, 0.0]).unwrap();
        }
    }
    w.commit().unwrap();
    let r = store.read_txn().unwrap();
    let before = idx.stats().rebuilds;
    let hits = idx.search_vec(&r, &[10.0, 0.0], 3).unwrap();
    assert_eq!(hits.len(), 3);
    assert!(idx.stats().rebuilds > before, "expected compaction rebuild");
}

#[test]
fn fulltext_edge_cases_stopwords_positions_empty_and_config() {
    let store = KvStore::open_mem();
    let mut w = store.write_txn().unwrap();
    let mut fts = FullTextIndex::open(&store, &mut w).unwrap();

    // Phrase query without positions enabled is rejected.
    w.commit().unwrap();
    {
        let r = store.read_txn().unwrap();
        assert!(matches!(
            fts.search_query(&r, &Query::Phrase("quick fox".into()), 10),
            Err(KvError::Config(_))
        ));
    }

    let mut w = store.write_txn().unwrap();
    fts.set_config(
        &mut w,
        FtsConfig {
            index_positions: true,
            ..FtsConfig::default()
        },
    )
    .unwrap();
    // Empty & stopwords-only documents do not add doc count, and replace clears old entry.
    fts.index_doc(&mut w, 1, "the quick and the fox fox")
        .unwrap();
    fts.index_doc(&mut w, 2, "the and of").unwrap();
    fts.index_doc(&mut w, 3, "fox quick").unwrap();
    w.commit().unwrap();

    // Changing config after indexing is rejected; setting identical config succeeds.
    let mut w = store.write_txn().unwrap();
    assert!(matches!(
        fts.set_config(&mut w, FtsConfig::default()),
        Err(KvError::Config(_))
    ));
    assert!(
        fts.set_config(
            &mut w,
            FtsConfig {
                index_positions: true,
                ..FtsConfig::default()
            }
        )
        .is_ok()
    );
    w.commit().unwrap();

    let r = store.read_txn().unwrap();
    // Phrase with stopword gap matches doc 1 ("the quick and the fox") and not doc 3 ("fox quick").
    let phrase_hits = fts
        .search_query(&r, &Query::Phrase("quick and the fox".into()), 10)
        .unwrap();
    assert_eq!(phrase_hits.len(), 1);
    assert_eq!(phrase_hits[0].0, 1);

    // Repeated adjacent term matches doc 1 ("fox fox").
    let rep_hits = fts
        .search_query(&r, &Query::Phrase("fox fox".into()), 10)
        .unwrap();
    assert_eq!(rep_hits.len(), 1);
    assert_eq!(rep_hits[0].0, 1);

    // Empty And, limit=0, Not
    assert!(
        fts.search_query(&r, &Query::And(vec![]), 10)
            .unwrap()
            .is_empty()
    );
    assert!(fts.search(&r, "fox", 0).unwrap().is_empty());
    let not_hits = fts
        .search_query(&r, &Query::Not(Box::new(Query::Term("quick".into()))), 10)
        .unwrap();
    assert!(not_hits.is_empty());
    drop(r);

    // Replacing doc 1 with stopwords-only removes it from the index.
    let mut w = store.write_txn().unwrap();
    fts.index_doc(&mut w, 1, "the and").unwrap();
    w.commit().unwrap();
    let r = store.read_txn().unwrap();
    let fox: Vec<_> = fts
        .search(&r, "fox", 10)
        .unwrap()
        .into_iter()
        .map(|(e, _)| e)
        .collect();
    assert_eq!(fox, vec![3], "doc 1 gone, doc 3 still matches");
    assert!(analyze("the and of", FtsConfig::default()).is_empty());
}
