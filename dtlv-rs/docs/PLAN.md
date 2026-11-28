# `dtlv-rs` implementation plan

Status as of `1b10d96`. Matrix of what exists versus the Clojure original: `PARITY.md`. This file covers what is
still open, how I would build each item, the order, and defects found on the way.

Goal being tracked: scope 1 (the embedded engine: Datalog, KV, search, vector, idoc, WAL) fully implemented, with
correctness and performance tests. Server, HA, MCP, pod, CLI, and bindings are out of scope.

## 1. Open scope-1 items

### 1.1 Join shapes beyond the hash probe (optimizer)

Today a datom clause in `eval_clauses` is one of: entity bound (one EAV lookup or prefix scan per binding); value
bound and indexed (one AVE prefix per binding); value bound and unindexed (hash probe, built once per clause); or
neither bound (attribute scan, shared once per clause, then a nested loop over bindings x rows).

Status: done. A datom clause's only variables are `e` and `v`, so "neither side bound" shares nothing with the
bindings and the cross product is the correct result; a value bound by an earlier clause takes the hash probe; indexed
and entity-bound lookups are memoized per distinct key. `explain` now reports the path evaluation uses (`HashProbe`
for a bound value on an unindexed attribute, `AevScan` for a free clause). Not done: a scan counter for asserting
probe counts in tests (guards are time-based).

Original notes:

- **Neither side bound, shared variables with the bindings.** Example: `[?a :l/x ?v] [?b :r/x ?v]` where `?v` is bound
  only by the first clause and the second clause's value is free. Plan: a general hash join. Build a table over the
  clause's rows keyed by the values of the variables the clause shares with the bindings (for a datom: `e`, `v`, or
  both), then probe it once per binding. Equality uses the canonical key from `probe_key` (zero and NaN as already
  handled). Shapes with no shared variable stay a cross product, which is the correct semantics.
- **Indexed lookup per binding: partly done.** Index scans are now memoized per clause by their bound key (entity or
  encoded value), so bindings that share a key share one scan. `indexed_lookup_test` checks correctness and a cost
  bound; the memo's own saving is not isolated by those tests (result building dominates at that size).
  Remaining: the general case in the original description below.
- **Indexed lookup per binding (original description).** Example: `[?a :p/grp ?g] [?b :p/grp ?g]` with `:p/grp` indexed. Each binding does its
  own AVE prefix scan, so n bindings cost n index scans, with repeated `?g` values scanned repeatedly. Plan: group
  bindings by their bound key, run one AVE scan per distinct key, and fan the results back out. Bounded by the number
  of distinct keys, not bindings.
- **Entity-bound lookups repeated across bindings.** Same idea for `(Some(eid), None)`: group by entity id.

Tests to write first:
- Correctness against a nested-loop oracle (same question with the join variable moved into a filter) on: duplicate
  keys on both sides, empty sides, no shared variable (cross product), zero and NaN keys, and joins through three
  clauses.
- Cost guards: 20k x 20k joins on an indexed and on an unindexed attribute, with the probe count asserted (not only
  the time): an indexed join with `d` distinct keys should perform `d` index scans, not `n`.

Done when: all shapes above pass, the existing planner, magic-set, and join tests still pass, and `explain` reports
the access path actually used.

### 1.2 Magic sets on prepared queries

Status: done. `execute_inputs` substitutes scalar `:in` values into top-level rule calls and runs the same
`demand_rules` rewrite as `q_str_inputs`, once per execution. Not done: the per-adornment cache (rewriting is linear in
rules) and collection/relation inputs (they still evaluate rules in full). Tests: `magic_sets_test` (`prepared_*`).

Original notes:

`PreparedQuery` parses the template once. Its inputs are variables at prepare time, so `demand_rules` sees no
constants and never rewrites them. Two parts:

- Make the rewrite take the set of variables bound by the inputs as well as constants. The adornment then marks
  input-bound positions `b`, and the seed rule takes the input values as its parameters instead of literals.
- Cache rewritten rule sets per adornment (the constant or input-bound pattern), so repeated executions with
  different input values reuse the rewritten program. Only the seed changes per execution.

Tests to write first: a prepared `(reach ?src ?b)` executed with several sources returns the same rows as
`q_str_inputs`; the cache is hit on repeated executions (count rewrites); and a demand-driven execution is much
cheaper than the full closure, as the non-prepared guard already checks.

Known limits to keep: rules with `or`, `not`, or nested queries still fall back to full evaluation.

### 1.3 Smaller open items (in `PARITY.md`)

- Vector index: persisted graph done (`persist_graph`, saved by `Conn::checkpoint`), quantization,
  and `vec-neighbors` as a query function.
- Idoc: array values inside patterns (today patterns may not contain arrays).
- Transactions: `with` simulation and `:db/ensure`.
- Schema: changing cardinality or uniqueness of an existing attribute in place.
- Durability: segmented txlog, automatic checkpoints and retention, env flags for no-sync writes, group commit.
- Search: fuzzy terms, doc filters and paging (prefix terms and custom analyzers done).

These are independent of 1.1 and 1.2 and can be taken in any order after them.

## 2. Defects found, not yet fixed

- **Float equality in attribute-value indexes and EAV keys: fixed.** EAV, AEV, AVE keys, idoc path keys, and the aggregate dedupe key all route through `encode_value_indexed` (which canonicalizes `-0.0` to `+0.0`). Tests: `float_index_test`.
- **Live WAL abort path: tested.** A test-only switch makes the next store commit fail after its log record is
  appended. The test checks the failed transaction is invisible, the log holds an abort marker, the connection keeps
  working, and the aborted record is not replayed after restart (`wal_abort_tests` in `lib.rs`).
- **Vector graph after restart** was rebuilt from scratch on the first large search (about 49 s debug for 20k
  vectors). Fixed once a checkpoint has saved the graph (`persist_graph`, see 1.3); without a checkpoint the rebuild still happens.

## 3. Order of work

1. Decide the EAV zero question (section 2). The AVE part is done.
2. Join shapes (1.1): done.
3. Magic sets on prepared queries (1.2): done.
5. Smaller items in 1.3, by value to users.

Each step is a separate branch, a test-first change, a workspace run, and a commit to `master`, per the standing
instruction for this repo.

## 4. Known limits (accepted, documented)

- Magic-set rewriting declines bodies with `or`, `not`, or nested queries; they evaluate in full.
- Datalevin's Clojure nested queries are not all supported (no UDF `query-apply`, no derived-relation `:having`).
- LMDB drop empties a DBI but cannot remove its name (the pinned `heed` cannot delete named databases). Copy is not
  supported on redb or the in-memory store.
- Idoc async indexing is explicit: `process_idoc_jobs` must be called; there is no worker thread.
- Markdown input reads plain text: inline formatting is not interpreted and setext headers are not recognized.
- Debug-build timings in the guard tests are for regression detection, not benchmarks.
