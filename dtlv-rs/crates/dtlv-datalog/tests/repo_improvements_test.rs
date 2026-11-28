use dtlv_codec::{Value, crc32};
use dtlv_datalog::parser::parse_edn;
use dtlv_datalog::{
    Access, AttrSpec, Conn, DatalogError, Durability, FulltextConfig, QueryInput, QueryResult,
    TxItem, idoc_value, like_match,
};
use dtlv_kv::KvStore;
use tempfile::tempdir;

fn s(x: &str) -> Value {
    Value::Str(x.into())
}

#[test]
fn update_schema_persists_flags_across_reopen_and_cleans_idoc_on_delete() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("db");
    {
        let mut conn = Conn::open(
            &db,
            vec![
                AttrSpec::new(":item/id").unique_identity(),
                AttrSpec::new(":item/color"),
                AttrSpec::new(":item/doc").idoc(),
            ],
        )
        .unwrap();
        let e = conn
            .transact(&[TxItem::Assert(
                None,
                vec![
                    (":item/id".into(), Value::I64(1)),
                    (":item/color".into(), s("blue")),
                    (":item/doc".into(), idoc_value(r#"{"k":"v"}"#).unwrap()),
                ],
            )])
            .unwrap()[0];
        assert_eq!(e, 1);

        // Add many+indexed, rename, upgrade index, then delete idoc attribute.
        conn.update_schema(
            vec![AttrSpec::new(":item/tags").many().indexed()],
            &[":item/doc"],
            &[(":item/color", ":item/colour")],
        )
        .unwrap();
        conn.update_schema(vec![AttrSpec::new(":item/colour").indexed()], &[], &[])
            .unwrap();
        conn.transact(&[TxItem::Assert(
            Some(e),
            vec![(":item/tags".into(), s("a")), (":item/tags".into(), s("b"))],
        )])
        .unwrap();
    }

    // Reopen with empty schema: persisted AttrSpecs must survive.
    let conn2 = Conn::open(&db, vec![]).unwrap();
    let rtxn = conn2.read_txn().unwrap();
    assert_eq!(
        conn2
            .lookup_entity_by_av(&rtxn, ":item/colour", &s("blue"))
            .unwrap(),
        Some(1)
    );
    assert_eq!(
        conn2.get_attr_many(&rtxn, 1, ":item/tags").unwrap().len(),
        2
    );
    assert!(conn2.attr_id(":item/doc").is_err());

    // Unique identity still enforces uniqueness after reopen without repeating schema.
    drop(rtxn);
    let err = conn2
        .transact(&[TxItem::Assert(
            Some(99),
            vec![(":item/id".into(), Value::I64(1))],
        )])
        .unwrap_err();
    assert!(
        matches!(err, DatalogError::UniqueViolation { .. }),
        "got {err:?}"
    );
}

#[test]
fn attr_spec_noindex_builder_order_and_schema_upgrade() {
    // .noindex().indexed() clears noindex so queries by value work.
    let mut conn = Conn::open_mem(vec![
        AttrSpec::new(":a/upgraded").noindex().indexed(),
        AttrSpec::new(":a/raw").noindex(),
        AttrSpec::new(":a/uniq").noindex().unique_identity(),
    ])
    .unwrap();
    conn.transact(&[TxItem::Assert(
        None,
        vec![
            (":a/upgraded".into(), s("u")),
            (":a/raw".into(), s("r")),
            (":a/uniq".into(), s("k")),
        ],
    )])
    .unwrap();
    let rtxn = conn.read_txn().unwrap();
    assert_eq!(
        conn.q_str(&rtxn, r#"[:find ?e :where [?e :a/upgraded "u"]]"#, &[])
            .unwrap(),
        QueryResult::Rel(vec![vec![Value::Ref(1)]])
    );
    assert_eq!(
        conn.q_str(&rtxn, r#"[:find ?e :where [?e :a/uniq "k"]]"#, &[])
            .unwrap(),
        QueryResult::Rel(vec![vec![Value::Ref(1)]])
    );
    assert!(matches!(
        conn.q_str(&rtxn, r#"[:find ?e :where [?e :a/raw "r"]]"#, &[]),
        Err(DatalogError::Type(_))
    ));
    drop(rtxn);

    // Upgrading a noindex attribute to indexed backfills AVE and allows value queries.
    conn.update_schema(vec![AttrSpec::new(":a/raw").indexed()], &[], &[])
        .unwrap();
    let rtxn2 = conn.read_txn().unwrap();
    assert_eq!(
        conn.q_str(&rtxn2, r#"[:find ?e :where [?e :a/raw "r"]]"#, &[])
            .unwrap(),
        QueryResult::Rel(vec![vec![Value::Ref(1)]])
    );
}

#[test]
fn retract_entity_recomputes_incoming_ref_tuples_and_handles_component_cycles() {
    let conn = Conn::open_mem(vec![
        AttrSpec::new(":node/name"),
        AttrSpec::new(":node/target").indexed(),
        AttrSpec::new(":node/pair")
            .tuple_of(&[":node/name", ":node/target"])
            .indexed(),
        AttrSpec::new(":node/child").component(),
    ])
    .unwrap();
    let ids = conn
        .transact(&[
            TxItem::Assert(None, vec![(":node/name".into(), s("child"))]),
            TxItem::Assert(None, vec![(":node/name".into(), s("parent"))]),
        ])
        .unwrap();
    let child = ids[0];
    let parent = ids[1];

    conn.transact(&[TxItem::Assert(
        Some(parent),
        vec![(":node/target".into(), Value::Ref(child))],
    )])
    .unwrap();
    {
        let rtxn = conn.read_txn().unwrap();
        assert!(
            conn.get_attr(&rtxn, parent, ":node/pair")
                .unwrap()
                .is_some()
        );
    }

    // Retracting child drops parent's :node/target and must also clear parent's derived :node/pair tuple.
    conn.transact(&[TxItem::RetractEntity(child)]).unwrap();
    let rtxn = conn.read_txn().unwrap();
    assert_eq!(conn.get_attr(&rtxn, parent, ":node/target").unwrap(), None);
    assert_eq!(conn.get_attr(&rtxn, parent, ":node/pair").unwrap(), None);
    drop(rtxn);

    // Cyclic is_component graph retracts cleanly without infinite recursion.
    let cyc = conn
        .transact(&[
            TxItem::Assert(None, vec![(":node/name".into(), s("c1"))]),
            TxItem::Assert(None, vec![(":node/name".into(), s("c2"))]),
        ])
        .unwrap();
    conn.transact(&[
        TxItem::Assert(
            Some(cyc[0]),
            vec![(":node/child".into(), Value::Ref(cyc[1]))],
        ),
        TxItem::Assert(
            Some(cyc[1]),
            vec![(":node/child".into(), Value::Ref(cyc[0]))],
        ),
    ])
    .unwrap();
    conn.transact(&[TxItem::RetractEntity(cyc[0])]).unwrap();
    let rtxn = conn.read_txn().unwrap();
    assert_eq!(conn.get_attr(&rtxn, cyc[0], ":node/name").unwrap(), None);
    assert_eq!(conn.get_attr(&rtxn, cyc[1], ":node/name").unwrap(), None);
}

#[test]
fn magic_sets_rule_arity_mismatch_does_not_panic() {
    let conn = Conn::open_mem(vec![AttrSpec::new(":e/v")]).unwrap();
    conn.transact(&[TxItem::Assert(None, vec![(":e/v".into(), Value::I64(1))])])
        .unwrap();
    let rules = r#"[[(pair ?a ?b) [?e :e/v ?a] [?e :e/v ?b]]]"#;
    let rtxn = conn.read_txn().unwrap();
    // Call with 1 arg instead of 2: must not panic inside magic::rewrite.
    let res = conn
        .q_str_with_rules(&rtxn, "[:find ?x :where (pair 1)]", &[], rules)
        .unwrap();
    assert_eq!(res, QueryResult::Rel(vec![]));
}

#[test]
fn parser_rejects_malformed_queries_and_handles_escapes_and_comments() {
    // Escapes and inline comments
    let edn = parse_edn(
        r#"["line1\nline2\t\"ok\"" foo;comment
        bar]"#,
    )
    .unwrap();
    let debug = format!("{edn:?}");
    assert!(debug.contains("line1\\nline2\\t\\\"ok\\\""));
    assert!(debug.contains("Symbol(\"foo\")"));
    assert!(debug.contains("Symbol(\"bar\")"));
    assert!(!debug.contains("comment"));

    // Trailing tokens rejected
    assert!(parse_edn("[1 2] 3").is_err());

    let conn = Conn::open_mem(vec![AttrSpec::new(":p/name")]).unwrap();
    let rtxn = conn.read_txn().unwrap();

    // Mixed pull + var in :find is rejected rather than silently dropping pull.
    assert!(matches!(
        conn.q_str(
            &rtxn,
            "[:find ?n (pull ?e [:p/name]) :where [?e :p/name ?n]]",
            &[]
        ),
        Err(DatalogError::Parse(_))
    ));
    // Mismatched :keys length is rejected.
    assert!(matches!(
        conn.q_str(
            &rtxn,
            "{:find [?n] :keys [a b] :where [[?e :p/name ?n]]}",
            &[]
        ),
        Err(DatalogError::Parse(_))
    ));
    // Negative :limit or unknown query map key is rejected.
    assert!(matches!(
        conn.q_str(
            &rtxn,
            "{:find [?n] :limit -1 :where [[?e :p/name ?n]]}",
            &[]
        ),
        Err(DatalogError::Parse(_))
    ));
    assert!(matches!(
        conn.q_str(&rtxn, "{:find [?n] :bogus 1 :where [[?e :p/name ?n]]}", &[]),
        Err(DatalogError::Parse(_))
    ));
}

#[test]
fn aggregates_reject_non_numeric_and_nan_inputs() {
    let conn = Conn::open_mem(vec![AttrSpec::new(":m/v")]).unwrap();
    conn.transact(&[
        TxItem::Assert(None, vec![(":m/v".into(), Value::F64(1.0))]),
        TxItem::Assert(None, vec![(":m/v".into(), s("bad"))]),
    ])
    .unwrap();
    let rtxn = conn.read_txn().unwrap();
    assert!(matches!(
        conn.q_str(&rtxn, "[:find (sum ?v) :where [?e :m/v ?v]]", &[]),
        Err(DatalogError::Function(_))
    ));
    assert!(matches!(
        conn.q_str(&rtxn, "[:find (avg ?v) :where [?e :m/v ?v]]", &[]),
        Err(DatalogError::Function(_))
    ));
    assert!(matches!(
        conn.q_str(&rtxn, "[:find (min ?v) :where [?e :m/v ?v]]", &[]),
        Err(DatalogError::Function(_))
    ));

    let conn_nan = Conn::open_mem(vec![AttrSpec::new(":m/v")]).unwrap();
    conn_nan
        .transact(&[
            TxItem::Assert(None, vec![(":m/v".into(), Value::F64(1.0))]),
            TxItem::Assert(None, vec![(":m/v".into(), Value::F64(f64::NAN))]),
        ])
        .unwrap();
    let rtxn_nan = conn_nan.read_txn().unwrap();
    assert!(matches!(
        conn_nan.q_str(&rtxn_nan, "[:find (max ?v) :where [?e :m/v ?v]]", &[]),
        Err(DatalogError::Function(_))
    ));
}

#[test]
fn prepared_query_plans_clauses_and_custom_store_wal_works() {
    let dir = tempdir().unwrap();
    let sqlite_path = dir.path().join("db.sqlite");
    let wal_dir = dir.path().join("wal");

    let store = KvStore::open_sqlite(&sqlite_path).unwrap();
    let conn = Conn::open_wal_from_store(
        store,
        &wal_dir,
        vec![
            AttrSpec::new(":p/id").unique_identity(),
            AttrSpec::new(":p/kind").indexed(),
            AttrSpec::new(":p/name"),
        ],
        Durability::Strict,
    )
    .unwrap();

    let mut items = Vec::new();
    for i in 0..200i64 {
        items.push(TxItem::Assert(
            None,
            vec![
                (":p/id".into(), Value::I64(i)),
                (":p/kind".into(), s(if i == 42 { "rare" } else { "common" })),
                (":p/name".into(), s(&format!("name-{i}"))),
            ],
        ));
    }
    conn.transact(&items).unwrap();

    // PreparedQuery plans unselective-first query cleanly even while an LMDB ReadTxn is open on the thread.
    let lmdb_dir = dir.path().join("lmdb_pq");
    let lmdb_conn = Conn::open(
        &lmdb_dir,
        vec![AttrSpec::new(":p/kind").indexed(), AttrSpec::new(":p/name")],
    )
    .unwrap();
    lmdb_conn
        .transact(&[TxItem::Assert(
            None,
            vec![(":p/kind".into(), s("k")), (":p/name".into(), s("n"))],
        )])
        .unwrap();
    let lrtxn = lmdb_conn.read_txn().unwrap();
    let lpq = lmdb_conn
        .prepare_query(
            r#"[:find ?n . :in $ ?k :where [?e :p/name ?n] [?e :p/kind ?k]]"#,
            "[]",
        )
        .unwrap();
    assert_eq!(
        lpq.execute(&lrtxn, &[s("k")]).unwrap(),
        QueryResult::Scalar(Some(s("n")))
    );
    drop(lrtxn);

    let pq = conn
        .prepare_query(
            r#"[:find [?n ...] :in $ ?k :where [?e :p/name ?n] [?e :p/kind ?k]]"#,
            "[]",
        )
        .unwrap();
    let rtxn = conn.read_txn().unwrap();
    assert_eq!(
        pq.execute_inputs(&rtxn, &[QueryInput::Scalar(s("rare"))])
            .unwrap(),
        QueryResult::Coll(vec![s("name-42")])
    );
    assert_eq!(conn.cardinality(&rtxn, ":p/kind").unwrap(), 2);

    // Explain shows Not/Or branches planned without marking Not-local vars as bound.
    let steps = conn
        .explain(
            &rtxn,
            r#"[:find ?n :where (not [?e :p/kind "x"]) [?e :p/kind "rare"] [?e :p/name ?n]]"#,
            &[],
        )
        .unwrap();
    assert_eq!(steps[0].access, Access::Other);
    assert_eq!(steps[1].access, Access::AveRange);
    assert_eq!(steps[2].access, Access::EavPrefix);
    drop(rtxn);
    drop(conn);

    // Reopen SQLite + WAL store and verify WAL LSN survived.
    let conn2 = Conn::open_wal_from_store(
        KvStore::open_sqlite(&sqlite_path).unwrap(),
        &wal_dir,
        vec![],
        Durability::Strict,
    )
    .unwrap();
    assert_eq!(conn2.applied_lsn().unwrap(), 1);
}

#[test]
fn like_fts_phrase_crc32_and_kv_prefix_helpers() {
    assert!(like_match("αβγ_100%", "α_γ!_100!%"));
    assert!(!like_match("αβγX100%", "α_γ!_100!%"));
    assert_eq!(crc32(b"123456789"), 0xCBF4_3926);

    // FTS phrase scoring only scores matching docs
    let mut conn = Conn::open_mem(vec![AttrSpec::new(":d/text").fulltext()]).unwrap();
    conn.set_fulltext_config(FulltextConfig {
        index_positions: true,
        ..FulltextConfig::default()
    })
    .unwrap();
    conn.transact(&[
        TxItem::Assert(None, vec![(":d/text".into(), s("quick brown fox"))]),
        TxItem::Assert(None, vec![(":d/text".into(), s("fox quick brown"))]),
    ])
    .unwrap();
    let rtxn = conn.read_txn().unwrap();
    assert_eq!(
        conn.q_str(
            &rtxn,
            r#"[:find [?e ...] :where [(fulltext $ {:phrase "brown fox"}) [[?e _ _]]]]"#,
            &[]
        )
        .unwrap(),
        QueryResult::Coll(vec![Value::Ref(1)])
    );

    // KV first_by_prefix / is_empty / prefix_count_capped across backends
    let dir = tempdir().unwrap();
    let stores = [
        KvStore::open(dir.path().join("lmdb"), 8 * 1024 * 1024, 8).unwrap(),
        KvStore::open_sqlite(dir.path().join("db.sqlite")).unwrap(),
        KvStore::open_redb(dir.path().join("db.redb")).unwrap(),
        KvStore::open_mem(),
    ];
    for store in stores {
        let mut w = store.write_txn().unwrap();
        let db = store.open_db(&mut w, "t").unwrap();
        w.commit().unwrap();
        {
            let r = store.read_txn().unwrap();
            assert!(db.is_empty(&r).unwrap());
            assert_eq!(db.first_by_prefix(&r, b"a").unwrap(), None);
            assert_eq!(db.prefix_count_capped(&r, b"a", 5).unwrap(), 0);
        }
        let mut w = store.write_txn().unwrap();
        db.put(&mut w, b"a1", b"1").unwrap();
        db.put(&mut w, b"a2", b"2").unwrap();
        db.put(&mut w, b"a3", b"3").unwrap();
        db.put(&mut w, b"b1", b"4").unwrap();
        assert_eq!(
            db.first_by_prefix_rw(&w, b"a").unwrap(),
            Some((b"a1".to_vec(), b"1".to_vec()))
        );
        w.commit().unwrap();

        let r = store.read_txn().unwrap();
        assert!(!db.is_empty(&r).unwrap());
        assert_eq!(
            db.first_by_prefix(&r, b"a").unwrap(),
            Some((b"a1".to_vec(), b"1".to_vec()))
        );
        assert_eq!(db.prefix_count_capped(&r, b"a", 2).unwrap(), 2);
        assert_eq!(db.prefix_count_capped(&r, b"a", 10).unwrap(), 3);
    }
}
