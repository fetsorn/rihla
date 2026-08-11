---
status: active
---

# Later stack: gitoxide, DBSP, TS, remote fetch, prose

Parking lot, roughly ordered. Each item keeps the semantics pinned by
rihla-test cases — engines change, cases do not.

## Remote urls

v0 remote url is a local path. Add `git fetch` of the source repo
into a hidden worktree/clone, then eval as local. Prerequisite for
actually mailing shards to relatives.

## gitoxide

Replace git-subprocess meta.rs with gix: hash/tree/commit/ref APIs.
Pure refactor behind the meta interface; e2e tests from plan 0002
must pass unchanged.

## DBSP / incremental eval

Full recompute of Q(source) per pull becomes delta-driven: diff
source tablets between last-synced and current commit into Line
deltas, feed through a DBSP circuit implementing the queries, output
delta patches theirs/base directly. Same merge, same cases.

Acceptance tests exist and are red by design — `cargo test --test
dbsp -- --ignored`:

- `ancestors_scope_extends_with_data` (cases/recursive.json): flat
  query enumeration goes stale when data grows the ancestry;
  greatgrandpa's own birthdate must enter the shard. Needs recursive
  queries — DD `iterate` / transitive closure. This is the semantic
  gap, not just cost.
- `delta_pull_cost_stays_flat`: 4x dataset must not make a one-line
  pull materially slower. This is the cost gap.

Remove the `#[ignore]`s when the engine lands; the milestone is done
when both pass alongside the whole existing suite.

The seam exists (2026-07-05): `engine::Engine` enum, `--engine
naive|requery|dbsp` on pull, everything downstream engine-agnostic.
Pull records two input-side markers in refs/rihla: the source HEAD
(`head`) and the written local view (`view.json`) — base.json only
remembers the output side.

**Requery engine (implemented 2026-07-05)** — the middle rung, no
duplicated query semantics: git-diff source tablets from recorded
head to working tree, collect trunk-side keys of ± lines (deletions
flag keys too — deletion transition is tested), requery only those
keys through csvs with the query anchored to the key, patch the
base. mine side: compare tablet lines against the persisted view,
requery differing keys, patch the view. Sound for flat queries (they
partition by key). Falls back to full eval when unsure: no markers,
source not git, schema/version tablet changed. Known costs: one csvs
process-of-query per affected key (csvs's key-anchored lookup is
still a scan — a csvs index/hexastore would make this truly
O(delta)); out-of-scope local keys are re-flagged each pull but
skipped by a base-regex precheck before any csvs call.

Measured (delta pull, one line changed, n=400→1600): naive
7.2s→151.8s (21.1x); requery 0.118s→0.687s (5.8x); requery with
alternation batching (all affected keys in one anchored query,
`^(k1|k2)$` — one csvs pass per pull) 0.121s→0.559s (4.6x). 270x
faster than naive absolute; dbsp only re-enters if queries stop
partitioning by key.

Tree-shaped snapshots + tablet skipping landed 2026-07-06: snapshots
are lazy trees (tablet -> blob oid) under refs/rihla, byte-identical
to working tablets (dedup verified: view blob == worktree hash);
merge is per-tablet (merge3_pairs) with a skip rule — theirs
unchanged means result = mine, no parse; requery patches only
tablets the diff or fresh lines touch; mine compares worktree
hashes against view oids in one git call; resolve is a pure
passthrough (no blob reads). Sound for base-anchored queries (they
partition by key and tablet); leaf-constrained queries fall back to
full eval — correct, not yet incremental.

Final decomposition (n=1600, one-line delta): no-op pull 0.01s flat
— rihla's machinery is O(changed). Delta pull 0.45s debug / 0.11s
release, and the residual is ONE csvs base-anchored select per pull,
which scans. Ledger: nothing left to fix in rihla; the last unlock
is csvs-side — tablets are already sorted, so key-anchored lookups
can byte-bisect (Node too via positional read; browser floor is
O(tablet) per IDB get, still delta-shaped). Reverse direction via
sorted permuted tablets — the spec's hexastore, in text. Engines do
not fork per platform: lookup tactics live inside csvs, below the
seam. At pedigree scale release numbers are already fine (~0.1s per
delta pull at 1600 persons; ~linear in dataset until csvs bisects).

Parquet-shaped tech rejected: access pattern is point lookups and
small diffs, not columnar scans; any opaque structure, if ever
needed, must be a disposable gitignored cache rebuildable from
tablets, never a second source of truth.

**Dbsp variant** — only warranted if queries grow joins/aggregates
that don't partition by key:

1. Input deltas: same git diff, as ±Line Z-set entries. Mechanical.
2. The circuit: reimplement query semantics as dataflow (filter keys
   by regex → semijoin lines on key; `~` recursion = iterate). This
   duplicates csvs's query semantics — parity enforced by running
   the whole case suite under both engines.
3. Circuit state: v1 re-ingests the old input from git and applies
   the delta; persisted checkpoints only if re-ingest ever hurts.

## TS implementation

d2ts + isomorphic-git, consuming rihla-test cases verbatim (the
fixture crate is language-neutral by design, mirroring csvs-test).
Needed for the GUI layer.

## Prose store replication

Values replicate; their prose blobs currently do not. Pull should
copy blobs for values in scope (addressing is value-derived, so the
line set determines the blob set). Descriptions are never indexed,
so merge semantics are per-blob last-write or flag — decide when it
hurts.

## Schema changes

Queries are fixed per remote, but the source schema can grow. v0
assumes shard schema ⊇ query scope and never syncs `_-_.csv`.
Decide: schema lines as ordinary replicated lines (tablet `_-_`), or
manual. Leaning: replicate them like any line — same merge table
applies.

## Other backends

The seams (query eval, snapshot store, set merge, apply) are the
event-sourced-database shape; parquet+deltalog or csvs+pijul slot in
behind the same four functions. Not planned, just protected: don't
let git leak into merge.rs or record.rs.
