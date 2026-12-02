# elle-rs — Rust reimplementation of the elle core

This crate is a **faithful core reimplementation** of the kdb+/q-dialect
interpreter `elle`: the tagged value model, parser, evaluator, standard
library, allocator model, formatter and JSON codec are rebuilt in safe Rust
(edition 2021, no external crates). It is **not** a byte-for-byte clone of the
native binary and does **not** reproduce all of its ~4,873 recovered native
functions. Where the native runtime uses raw tagged pointers, `mmap` arenas,
hardware atomics and dynamically loaded `.so` backends, this crate substitutes
explicit safe data structures and documents the difference.

Requirement IDs below refer to `elle/docs/elle_requirements_spec_en.md`.

## Build and run

```sh
# from this directory (elle-rs)
cargo build --release
target/release/elle -q < expr.q          # quiet mode: evaluate a q script from stdin
```

`-q` suppresses the banner; without it the REPL prints a prompt. The binary
reads q source from stdin and prints each top-level result using the same
show/format rules as the native interpreter.

## Architecture

| Module | Responsibility | Key types / entry points |
|---|---|---|
| `value` | Tagged-object model (58-bit payload + 6-bit type tag), 19+ atom types, vectors, dicts, tables, functions | `Value`, `Type`, `tag`/`untag`, `PAYLOAD_MASK`, `TYPE_SHIFT` |
| `ast` | Parsed-expression tree and its `-6!`-style tree encoding | `Expr`, `Expr::to_tree` |
| `parser` | Tokeniser/parser for q expressions, including q-SQL `select`/`by`/`from` | `parse` (FR-LANG-01) |
| `eval` | Evaluator: verbs, adverbs,lambda projection, error trapping | `Engine`, `EngineApi` (FR-LANG-02..05) |
| `qlib` | Standard library written in q / builtin registry (`.q.*`, `.Q.*`, `.h.*`, `.j.*`, `.pq.*`) | builtin registration tables |
| `memory` | Safe model of the segregated-fit allocator, CRC32C symbol interning and atomic refcounts | `Arena`, `AllocRef`, `AllocStats`, `RefCount`, `SIZE_TABLE`, `bucket_for`, `is_refcounted` |
| `format` | q `show` / string rendering for every `Value` | `show` |
| `json` | Strict JSON encode/decode (`.j.c` / `.j.k` semantics) | `encode`, `decode` |
| `cli` | Argument parsing (`-q`, script files), stdin loop, exit codes | `main` / `run` |

`value`, `ast`, `error`, `eval`, `cli` and the binary entry point already exist
in `src/`; `memory` is the safe allocator mirror described in this document.
The remaining modules are the intended shape of the rewrite and are added as
their functionality is ported.

## Requirement coverage

### Addressed by this crate

| ID | Requirement | Module(s) |
|---|---|---|
| FR-OBJ-01 | 58-bit payload + 6-bit type tag | `value` |
| FR-OBJ-02 | Constructors for the atomic/vector types | `value` |
| FR-OBJ-03 | Header semantics (type/count/flags) | `value`, `memory` |
| FR-MEM-01 | Bucket allocation `bin = 0x3c - clz(...)` | `memory` (`bucket_for`, `Arena::alloc`) |
| FR-MEM-02 | 76-entry element-size table, else 8 | `memory` (`SIZE_TABLE`, `elem_size`) |
| FR-MEM-03 | Generic-list zero-init intent | `memory` (`Arena::alloc`) |
| FR-MEM-04 | Large-block accounting / free | `memory` (`AllocStats::large`, `Arena::free`) — *modelled, no real mmap* |
| FR-MEM-06 | Dual-path refcount mask `0x19284` | `memory` (`is_refcounted`, `RefCount`) |
| FR-MEM-07 | Bin and teardown statistics | `memory` (`AllocStats`, `Arena::stats`) |
| FR-MEM-09 | CRC32C + 64-bucket interning | `memory` (`Arena::intern`) |
| FR-LANG-01..03 | Parse, evaluate, vectors/tables/dicts | `parser`, `eval`, `value`, `qlib` |
| FR-LANG-05 | Trapped errors as `(err;msg)` | `error`, `eval`, `cli` |
| FR-IF-06 | Strict JSON encode/decode | `json` |
| NFR-01 | Validate tag mask on object access | `value` |
| NFR-02 | Atomic refcount updates | `memory` (`RefCount`, `AtomicI32`) |
| NFR-05 | `INT32_MIN`/-1 statics never freed | `memory` (`RefCount::new_static`) |
| NFR-07 | Errors do not corrupt state | `error`, `cli` |

### Intentionally out of scope

| ID / feature | Why it is not reproduced here |
|---|---|
| FR-MEM-05 / NFR-06 — real mmap arena reserve/trim | The 128 GiB→64 GiB reservation is an address-space optimisation; the safe `Arena` models accounting only and never maps memory. |
| FR-MEM-08 — OOM `wsfull` / teardown path | No raw allocation means no real out-of-memory condition; error reporting is handled by `error`. |
| External `.so` backends (`pq-lib`/`pqnone`, FFI bridge) | Their internals are not present in the artifact and cannot be recovered or linked portably. |
| Parquet / `.pq` native codecs (FR-DATA-04..07) | Depends on the unavailable external Parquet library; exposed honestly as an unsupported backend (NFR-08). |
| FR-PERF-03/04 — NEON kernels, hardware CRC32C, JIT | Architecture-specific and unsafe; CRC32C is reproduced in deterministic software form instead. |
| FR-IF-03 — HTTP `.z.ph` server / REPL | The rewrite is a batch interpreter; no network server is implemented. |
| FR-IF-01/02 — IPC sockets and `/elr.<pid>.<n>` shared memory | Requires OS-level IPC and shared-memory syscalls outside the safe core. |
| Full 4,873 native function set | Only the documented core semantics are ported; the remainder are explicitly `nyi` rather than silently approximated. |

## Validation

```sh
cargo test
```

The reference corpus is `elle/tests/elle_validation_full.in` (the q expression
suite used to validate the native runtime). Run it through the built binary
with `target/release/elle -q < elle/tests/elle_validation_full.in` and compare
the output with the reference results in `elle/docs/VALIDATION_RESULTS.md`.

The memory module is deliberately deterministic: `bucket_for`, `elem_size`,
`is_refcounted`, CRC32C interning and the atomic refcount sentinel can all be
unit-tested without a live interpreter or any host-specific memory layout.
