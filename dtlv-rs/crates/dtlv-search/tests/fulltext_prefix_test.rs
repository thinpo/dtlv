use std::collections::BTreeSet;

use dtlv_kv::KvStore;
use dtlv_search::{FullTextIndex, Query};

fn hits(store: &KvStore, fts: &FullTextIndex, q: Query) -> BTreeSet<u64> {
    let r = store.read_txn().unwrap();
    fts.search_query(&r, &q, 10)
        .unwrap()
        .into_iter()
        .map(|(eid, _)| eid)
        .collect()
}

#[test]
fn fulltext_prefix_terms() {
    let store = KvStore::open_mem();
    let mut w = store.write_txn().unwrap();
    let fts = FullTextIndex::open(&store, &mut w).unwrap();
    fts.index_doc(&mut w, 1, "quick fox").unwrap();
    fts.index_doc(&mut w, 2, "quiet night").unwrap();
    fts.index_doc(&mut w, 3, "slow dog").unwrap();
    w.commit().unwrap();

    let set = |ids: &[u64]| ids.iter().copied().collect::<BTreeSet<u64>>();
    assert_eq!(
        hits(&store, &fts, Query::Prefix("qui".into())),
        set(&[1, 2])
    );
    assert_eq!(hits(&store, &fts, Query::Prefix("slo".into())), set(&[3]));
    assert!(hits(&store, &fts, Query::Prefix("zz".into())).is_empty());
    assert!(hits(&store, &fts, Query::Prefix(String::new())).is_empty());
    assert_eq!(
        hits(
            &store,
            &fts,
            Query::And(vec![Query::Prefix("qui".into()), Query::Term("fox".into())])
        ),
        set(&[1])
    );
}
