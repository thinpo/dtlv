use std::io::Write;

use dtlv_codec::Value;
use dtlv_datalog::parser::{parse_edn, parse_iso8601_utc_ms};
use dtlv_datalog::{
    AttrSpec, Conn, DatalogError, Durability, EntityRef, PatchOp, PathSeg, QueryInput, QueryResult,
    TxItem, TxVal, idoc_get, idoc_value, idoc_value_edn, idoc_value_markdown, like_match,
    read_wal_records,
};
use tempfile::tempdir;

fn s(x: &str) -> Value {
    Value::Str(x.into())
}

#[test]
fn iso8601_and_parser_edge_cases() {
    assert_eq!(parse_iso8601_utc_ms("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_iso8601_utc_ms("1969-12-31T23:59:59Z"), Some(-1000));
    assert!(parse_iso8601_utc_ms("2024-02-29T00:00:00Z").is_some()); // leap year
    assert_eq!(parse_iso8601_utc_ms("2025-02-29T00:00:00Z"), None); // non-leap Feb 29
    assert_eq!(parse_iso8601_utc_ms("2024-13-01T00:00:00Z"), None);
    assert_eq!(parse_iso8601_utc_ms("2024-04-31T00:00:00Z"), None);
    assert_eq!(parse_iso8601_utc_ms("2024-01-01T24:00:00Z"), None);
    assert_eq!(parse_iso8601_utc_ms("2024-01-01T00:60:00Z"), None);
    assert_eq!(parse_iso8601_utc_ms("2024-01-01-01T00:00:00Z"), None);
    assert_eq!(parse_iso8601_utc_ms("2024-01-01T00:00:00"), None);

    assert!(parse_edn("\"\"").is_ok());
    assert!(parse_edn("\"unclosed").is_err());
    assert!(parse_edn("[:find ?a :where").is_err());
    assert!(parse_edn("]").is_err());
}

#[test]
fn empty_db_and_slice_bounds_return_empty_shapes() {
    let conn = Conn::open_mem(vec![AttrSpec::new(":a/x").indexed()]).unwrap();
    let rtxn = conn.read_txn().unwrap();

    assert_eq!(
        conn.q_str(&rtxn, "[:find ?e :where [?e :a/x ?v]]", &[])
            .unwrap(),
        QueryResult::Rel(vec![])
    );
    assert_eq!(
        conn.q_str(&rtxn, "[:find ?e . :where [?e :a/x ?v]]", &[])
            .unwrap(),
        QueryResult::Scalar(None)
    );
    assert_eq!(
        conn.q_str(&rtxn, "[:find [?e ...] :where [?e :a/x ?v]]", &[])
            .unwrap(),
        QueryResult::Coll(vec![])
    );
    assert_eq!(
        conn.q_str(&rtxn, "[:find [?e ?v] :where [?e :a/x ?v]]", &[])
            .unwrap(),
        QueryResult::Tuple(None)
    );
    assert_eq!(
        conn.q_str(&rtxn, "[:find (count ?e) :where [?e :a/x ?v]]", &[])
            .unwrap(),
        QueryResult::Rel(vec![])
    );
    assert_eq!(
        conn.q_str(&rtxn, "{:find [?e] :where [[?e :a/x ?v]] :limit 0}", &[])
            .unwrap(),
        QueryResult::Rel(vec![])
    );
    assert_eq!(
        conn.q_str(&rtxn, "{:find [?e] :where [[?e :a/x ?v]] :offset 10}", &[])
            .unwrap(),
        QueryResult::Rel(vec![])
    );
}

#[test]
fn transaction_atomicity_tempids_cas_and_call_edges() {
    let mut conn = Conn::open_mem(vec![
        AttrSpec::new(":u/id").unique_value(),
        AttrSpec::new(":u/name"),
        AttrSpec::new(":u/ref").indexed(),
        AttrSpec::new(":u/num"),
        AttrSpec::new(":u/pair").tuple_of(&[":u/name", ":u/num"]),
    ])
    .unwrap();

    // Forward TempRef + self-referential TempId in one transaction
    let ids = conn
        .transact(&[
            TxItem::AssertRef(
                EntityRef::TempId("a".into()),
                vec![
                    (":u/id".into(), TxVal::Val(Value::I64(1))),
                    (":u/ref".into(), TxVal::TempRef("b".into())),
                ],
            ),
            TxItem::AssertRef(
                EntityRef::TempId("b".into()),
                vec![
                    (":u/id".into(), TxVal::Val(Value::I64(2))),
                    (":u/ref".into(), TxVal::TempRef("b".into())),
                ],
            ),
        ])
        .unwrap();
    {
        let rtxn = conn.read_txn().unwrap();
        assert_eq!(
            conn.get_attr(&rtxn, ids[0], ":u/ref").unwrap(),
            Some(Value::Ref(ids[1]))
        );
        assert_eq!(
            conn.get_attr(&rtxn, ids[1], ":u/ref").unwrap(),
            Some(Value::Ref(ids[1]))
        );
    }

    // UniqueViolation mid-batch rolls back earlier writes in the same transaction.
    let err = conn.transact(&[
        TxItem::Assert(
            None,
            vec![
                (":u/id".into(), Value::I64(99)),
                (":u/name".into(), s("ghost")),
            ],
        ),
        TxItem::Assert(Some(ids[0]), vec![(":u/id".into(), Value::I64(2))]),
    ]);
    assert!(matches!(err, Err(DatalogError::UniqueViolation { .. })));
    {
        let rtxn = conn.read_txn().unwrap();
        assert_eq!(
            conn.lookup_entity_by_av(&rtxn, ":u/id", &Value::I64(99))
                .unwrap(),
            None
        );
    }

    // CAS on missing attribute fails; CAS on -0.0 == 0.0 succeeds.
    assert!(matches!(
        conn.transact(&[TxItem::Cas(
            ids[0],
            ":u/num".into(),
            Value::F64(0.0),
            Value::F64(1.0)
        )]),
        Err(DatalogError::CasFailed { .. })
    ));
    conn.transact(&[TxItem::Assert(
        Some(ids[0]),
        vec![(":u/num".into(), Value::F64(-0.0))],
    )])
    .unwrap();
    conn.transact(&[TxItem::Cas(
        ids[0],
        ":u/num".into(),
        Value::F64(0.0),
        Value::F64(5.0),
    )])
    .unwrap();

    // Direct writes/retracts/cas to derived tuple attribute are rejected.
    for item in [
        TxItem::Assert(Some(ids[0]), vec![(":u/pair".into(), Value::Tuple(vec![]))]),
        TxItem::Retract(ids[0], ":u/pair".into(), Value::Tuple(vec![])),
        TxItem::RetractAttribute(ids[0], ":u/pair".into()),
        TxItem::Cas(ids[0], ":u/pair".into(), Value::I64(0), Value::I64(1)),
    ] {
        assert!(matches!(
            conn.transact(&[item]),
            Err(DatalogError::TupleWrite(_))
        ));
    }

    // TxFn returning a nested TxItem::Call is rejected and rolls back earlier items.
    conn.register_tx_fn(":bad/recurse", |_view, _args| {
        Ok(vec![TxItem::Call(":bad/recurse".into(), vec![])])
    });
    let err = conn.transact(&[
        TxItem::Assert(None, vec![(":u/id".into(), Value::I64(123))]),
        TxItem::Call(":bad/recurse".into(), vec![]),
    ]);
    assert!(matches!(err, Err(DatalogError::Function(_))));
    let rtxn = conn.read_txn().unwrap();
    assert_eq!(
        conn.lookup_entity_by_av(&rtxn, ":u/id", &Value::I64(123))
            .unwrap(),
        None
    );
    drop(rtxn);

    // RetractEntity on non-existent entity is a no-op.
    conn.transact(&[TxItem::RetractEntity(999_999)]).unwrap();
}

#[test]
fn builtins_predicates_in_joins_and_nested_queries_edges() {
    let conn = Conn::open_mem(vec![
        AttrSpec::new(":p/id").unique_identity(),
        AttrSpec::new(":p/ts").indexed(),
        AttrSpec::new(":p/val"),
        AttrSpec::new(":p/tag"),
    ])
    .unwrap();
    conn.transact(&[
        TxItem::Assert(
            None,
            vec![
                (":p/id".into(), Value::I64(1)),
                (":p/ts".into(), Value::Instant(1000)),
                (":p/val".into(), Value::F64(f64::NAN)),
                (":p/tag".into(), s("αβ")),
            ],
        ),
        TxItem::Assert(
            None,
            vec![
                (":p/id".into(), Value::I64(2)),
                (":p/ts".into(), Value::Instant(2000)),
                (":p/val".into(), Value::F64(2.5)),
            ],
        ),
    ])
    .unwrap();
    let rtxn = conn.read_txn().unwrap();

    // i64::MIN / -1 overflow and division by zero
    assert!(matches!(
        conn.q_str(
            &rtxn,
            &format!("[:find ?x :where [(/ {} -1) ?x]]", i64::MIN),
            &[]
        ),
        Err(DatalogError::Function(_))
    ));
    assert!(matches!(
        conn.q_str(&rtxn, "[:find ?x :where [(quot 1 0) ?x]]", &[]),
        Err(DatalogError::Function(_))
    ));
    assert!(matches!(
        conn.q_str(&rtxn, "[:find ?x :where [(mod 1 0) ?x]]", &[]),
        Err(DatalogError::Function(_))
    ));

    // Unification [= 42 ?x] and [= ?x 42], and NaN predicate semantics
    assert_eq!(
        conn.q_str(&rtxn, "[:find ?x ?y :where [(= 42 ?x)] [(= ?y ?x)]]", &[])
            .unwrap(),
        QueryResult::Rel(vec![vec![Value::I64(42), Value::I64(42)]])
    );
    assert_eq!(
        conn.q_str(
            &rtxn,
            "[:find ?id :where [?e :p/id ?id] [?e :p/val ?v] [(= ?v ?v)]]",
            &[]
        )
        .unwrap(),
        QueryResult::Rel(vec![vec![Value::I64(2)]])
    );
    assert_eq!(
        conn.q_str(
            &rtxn,
            "[:find ?id :where [?e :p/id ?id] [?e :p/val ?v] [(!= ?v ?v)]]",
            &[]
        )
        .unwrap(),
        QueryResult::Rel(vec![vec![Value::I64(1)]])
    );

    // Instant vs I64 cross-type comparison
    assert_eq!(
        conn.q_str(
            &rtxn,
            "[:find ?id :where [?e :p/id ?id] [?e :p/ts ?t] [(> ?t 1500)]]",
            &[]
        )
        .unwrap(),
        QueryResult::Rel(vec![vec![Value::I64(2)]])
    );

    // LIKE edge cases: empty, trailing !, multi-byte UTF-8 single-char _
    assert!(like_match("", ""));
    assert!(like_match("", "%"));
    assert!(like_match("a", "a!"));
    assert!(like_match("αβ", "__"));
    assert!(!like_match("αβ", "_"));
    assert!(!like_match("abc", "a!b"));

    // get-else / missing? on unknown attr fails; get-some-else returns [:nil default]
    assert!(matches!(
        conn.q_str(
            &rtxn,
            r#"[:find ?x :where [?e :p/id 1] [(get-else $ ?e :nope 0) ?x]]"#,
            &[]
        ),
        Err(DatalogError::UnknownAttr(_))
    ));
    assert_eq!(
        conn.q_str(
            &rtxn,
            r#"[:find ?a ?v :where [?e :p/id 2] [(get-some-else $ ?e "dflt" :p/tag) [?a ?v]]]"#,
            &[]
        )
        .unwrap(),
        QueryResult::Rel(vec![vec![Value::Keyword(":nil".into()), s("dflt")]])
    );

    // Repeated :in variable across two bindings must agree
    assert_eq!(
        conn.q_str_inputs(
            &rtxn,
            "[:find [?x ...] :in ?x [?x ...] :where [(ground 1) ?z]]",
            &[
                QueryInput::Scalar(Value::I64(2)),
                QueryInput::Coll(vec![Value::I64(1), Value::I64(2), Value::I64(3)])
            ],
            "[]"
        )
        .unwrap(),
        QueryResult::Coll(vec![Value::I64(2)])
    );

    // Nested query with ignored `_` column and column-count mismatch error
    assert_eq!(
        conn.q_str(
            &rtxn,
            "[:find ?id :where [(q [:find ?e ?i :where [?e :p/id ?i]] $) [[_ ?id]]]]",
            &[]
        )
        .unwrap(),
        QueryResult::Rel(vec![vec![Value::I64(1)], vec![Value::I64(2)]])
    );
    assert!(matches!(
        conn.q_str(
            &rtxn,
            "[:find ?id :where [(q [:find ?e :where [?e :p/id ?i]] $) [[?a ?b]]]]",
            &[]
        ),
        Err(DatalogError::Parse(_))
    ));
}

#[test]
fn cyclic_rules_repeated_vars_and_mutual_recursion() {
    let conn = Conn::open_mem(vec![
        AttrSpec::new(":g/id").unique_identity(),
        AttrSpec::new(":g/to").many(),
    ])
    .unwrap();
    conn.transact(&[
        TxItem::Assert(
            None,
            vec![
                (":g/id".into(), Value::I64(1)),
                (":g/to".into(), Value::I64(2)),
            ],
        ),
        TxItem::Assert(
            None,
            vec![
                (":g/id".into(), Value::I64(2)),
                (":g/to".into(), Value::I64(3)),
            ],
        ),
        TxItem::Assert(
            None,
            vec![
                (":g/id".into(), Value::I64(3)),
                (":g/to".into(), Value::I64(1)),
            ],
        ),
    ])
    .unwrap();

    let rules = r#"[
        [(reach ?a ?b) [?e :g/id ?a] [?e :g/to ?b]]
        [(reach ?a ?c) [?e :g/id ?a] [?e :g/to ?b] (reach ?b ?c)]
        [(even ?a ?b) [?e :g/id ?a] [?e :g/to ?m] (odd ?m ?b)]
        [(odd ?a ?b) [?e :g/id ?a] [?e :g/to ?b]]
        [(odd ?a ?b) [?e :g/id ?a] [?e :g/to ?m] (even ?m ?b)]
    ]"#;
    let rtxn = conn.read_txn().unwrap();
    // Repeated variable `(reach ?x ?x)` on a 3-cycle
    let self_reach = conn
        .q_str_with_rules(&rtxn, "[:find [?x ...] :where (reach ?x ?x)]", &[], rules)
        .unwrap();
    match self_reach {
        QueryResult::Coll(mut xs) => {
            xs.sort_by_key(|v| v.as_i64().unwrap());
            assert_eq!(xs, vec![Value::I64(1), Value::I64(2), Value::I64(3)]);
        }
        other => panic!("{other:?}"),
    }
    // Mutually recursive demand-driven query
    let mut_res = conn
        .q_str_with_rules(&rtxn, "[:find [?b ...] :where (even 1 ?b)]", &[], rules)
        .unwrap();
    match mut_res {
        QueryResult::Coll(mut xs) => {
            xs.sort_by_key(|v| v.as_i64().unwrap());
            assert_eq!(xs, vec![Value::I64(1), Value::I64(2), Value::I64(3)]);
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn idoc_patch_async_and_markdown_edge_cases() {
    let conn = Conn::open_mem(vec![
        AttrSpec::new(":d/doc").idoc(),
        AttrSpec::new(":d/many").idoc().many(),
        AttrSpec::new(":d/async").idoc().idoc_async(),
    ])
    .unwrap();

    // Empty object & empty array allowed; scalar root rejected
    assert!(idoc_value("{}").is_ok());
    assert!(idoc_value("[]").is_ok());
    assert!(idoc_value("42").is_err());
    assert!(idoc_value("null").is_err());
    assert!(idoc_value_edn("{:a :kw}").is_err());
    assert!(idoc_value_edn("(1 2)").is_err());
    assert!(
        idoc_get(
            r#"{"a":[1]}"#,
            &[PathSeg::Key("a".into()), PathSeg::Index(5)]
        )
        .is_none()
    );

    // Markdown errors
    assert!(idoc_value_markdown("text before header").is_err());
    assert!(idoc_value_markdown("# !!!").is_err());
    assert!(idoc_value_markdown("# A\n## B\ntext\n# A\nother").is_err());
    assert!(idoc_value_markdown("# A\ntext\n## B\nsub").is_err());
    assert!(idoc_value_markdown("# A\n## B\nok\n### C\ndeep").is_err());
    assert!(idoc_value_markdown("# A\n## B\n### C\ndeep").is_ok());

    let e = conn
        .transact(&[TxItem::Assert(
            None,
            vec![
                (":d/doc".into(), idoc_value(r#"{"n":1}"#).unwrap()),
                (
                    ":d/async".into(),
                    idoc_value(r#"{"tag":"pending"}"#).unwrap(),
                ),
            ],
        )])
        .unwrap()[0];

    // PatchIdoc replacing root with scalar is rejected; Inc overflow rejected.
    assert!(
        conn.transact(&[TxItem::PatchIdoc(
            e,
            ":d/doc".into(),
            vec![PatchOp::Set(vec![], serde_json::json!(42))]
        )])
        .is_err()
    );
    assert!(
        conn.transact(&[TxItem::PatchIdoc(
            e,
            ":d/doc".into(),
            vec![PatchOp::Dec(vec![PathSeg::Key("n".into())], i64::MIN)]
        )])
        .is_err()
    );

    // Async idoc entity retracted BEFORE process_idoc_jobs leaves no stale index entry after processing.
    assert_eq!(conn.idoc_jobs_pending().unwrap(), 1);
    conn.transact(&[TxItem::RetractEntity(e)]).unwrap();
    assert_eq!(conn.idoc_jobs_pending().unwrap(), 2);
    assert_eq!(conn.process_idoc_jobs().unwrap(), 2);
    assert_eq!(conn.idoc_jobs_pending().unwrap(), 0);
    let rtxn = conn.read_txn().unwrap();
    assert!(
        conn.idoc_match(
            &rtxn,
            Some(":d/async"),
            &[(vec![PathSeg::Key("tag".into())], s("pending"))]
        )
        .unwrap()
        .is_empty()
    );
}

#[test]
fn wal_corrupt_length_partial_header_and_empty_file() {
    let dir = tempdir().unwrap();
    let db = dir.path().join("db");
    let wal_path = dir.path().join("wal.log");

    {
        let conn = Conn::open_wal(
            &db,
            dir.path(),
            vec![AttrSpec::new(":w/n")],
            Durability::Relaxed,
        )
        .unwrap();
        assert!(wal_path.exists());
        assert_eq!(read_wal_records(&wal_path).unwrap().len(), 0);
        conn.transact(&[TxItem::Assert(None, vec![(":w/n".into(), Value::I64(1))])])
            .unwrap();
        conn.sync_wal().unwrap();
    }

    // Append partial 3-byte header + corrupt u32::MAX frame; open_wal must truncate back cleanly.
    let valid_len = std::fs::metadata(&wal_path).unwrap().len();
    {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(&wal_path)
            .unwrap();
        f.write_all(&u32::MAX.to_le_bytes()).unwrap();
        f.write_all(&[1, 2, 3, 4]).unwrap();
    }
    let conn2 = Conn::open_wal(
        &db,
        dir.path(),
        vec![AttrSpec::new(":w/n")],
        Durability::Strict,
    )
    .unwrap();
    assert_eq!(std::fs::metadata(&wal_path).unwrap().len(), valid_len);
    let rtxn = conn2.read_txn().unwrap();
    assert_eq!(
        conn2.get_attr(&rtxn, 1, ":w/n").unwrap(),
        Some(Value::I64(1))
    );
}
