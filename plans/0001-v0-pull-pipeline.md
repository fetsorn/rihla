---
status: done
---

# v0 pull pipeline

Done 2026-07-05. Deviation from plan: eval goes through
`select_record`, not `query_record` — csvs query planning panics on
base-value-only queries (empty strategy indexed at [0]); select
routes those through option scan + build. Upstream csvs-rs bug
candidate. write_local reads/writes tablets directly with the csv
crate rather than csvs insert/delete APIs.

Make `cargo test --test pull` pass 8/8 without `#[ignore]`. No git
plumbing in this plan — the harness drives eval/merge/apply directly.

## 1. query::eval — Q(dataset) -> Snapshot

- Open `csvs::Dataset`, run each flat query (`Entry` from the query
  JSON) through `query_record_stream`, union results.
- Flatten each matched `Entry` into `Line`s: for every leaf value
  under base value `k`, emit `(trunk-leaf tablet, k, v)`. Recurse
  into nested subrecords; the `Snapshot` set dedupes overlap between
  query results.
- Tablet naming needs the schema (`Dataset::build_schema`) to orient
  trunk-leaf pairs into filenames.
- Watch case 3 ("their addition arrives"): `grandpa,greatgrandpa` is
  a leaf line of grandpa's record and must survive flattening.

## 2. apply::read_local

Same function as query::eval pointed at the shard dir. If it is
literally the same call, collapse both into one and delete the
duplicate (query.rs and apply.rs noted this).

## 3. apply::write_local — diff and rewrite

- Inserts = `result − current`, deletes = `current − result`.
- Per affected tablet: rewrite the file as
  `(existing lines − deletes) ∪ inserts`, sorted, LF, trailing newline.
- Must be line-level: `person-birthdate.csv` in shard_with_mom holds
  both scoped lines and mom's out-of-scope line in the same file
  (case 8 exists to catch clobbering).
- CSV escaping: serialize through the csv crate (or csvs internals),
  never raw string concat — fixture with quoted/newline values can be
  added later, csvs-test has `newline` datasets to crib from.

## 4. Green the suite

- Remove `#[ignore]` from tests/pull.rs.
- Expected dirs assume sorted lines; if actual ordering differs,
  `assert_dir!` prints the string diff — adjust fixtures, not
  semantics.
- Watch the flag rule on case 3 (no flag: their-side-only add) vs
  case 7 (flag: both sides replaced grandma's birthdate).

## Exit

All merge unit tests + 8 pull cases green. `pull::pull` still stubbed
on meta — that is plan 0002.
