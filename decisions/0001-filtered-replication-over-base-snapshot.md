# Filtered replication as three-way set merge over a base snapshot

- Status: proposed (pending working prototype)
- Date: 2026-07-05

## Context and Problem Statement

A large csvs dataset (e.g. pedigrees) needs to be sharded: each shard
holds the subset of records under a query ("ancestors of dad"), is
edited independently by its owner, and changes flow both ways — shard
pulls updates from the cluster, cluster pulls contributions back from
the shard.

Today this is done by hand: `panrec -i source -q <query> -o target`,
with the remote and query kept in the operator's head. It does not
work because the sync semantics are unset and every step is manual. A
two-way comparison of `Q(source)` against the shard cannot
distinguish "they added" from "I deleted".

## Decision Drivers

- Semantics must be testable before they are approved; prototype first.
- Shard and source have unrelated git histories; what rihla tracks is
  the history of csvs changes, not git commits.
- Relatives do delete records; deletion must round-trip.
- A shard's query is fixed for its lifetime.

## Decision Outcome

rihla replicates a filtered subset of a csvs dataset and remembers
what the operator used to keep in mind.

### Data model

- A record is a line in a data tablet: `(tablet, key, value)`.
- A dataset state is a set of records.
- A query is a filter over states (v0: an array of flat SON queries,
  evaluated by csvs; recursion is a future query-language concern and
  does not affect rihla).

### Metadata in `refs/rihla`

Per remote, rihla stores under `refs/rihla/<remote>`:

- the remote url and the query (what used to be `-i` and `-q`),
- the **base snapshot** `B`: the value of `Q(source)` at last sync.

The base is the one ingredient the manual process lacked. With it,
pull is a three-way merge, not a two-way guess.

### Pull = three-way set merge

Given base `B`, theirs `T = Q(source_now)`, mine `M` (local state):

```
result = (M − (B − T)) ∪ (T − B)
```

i.e. apply their deletions to records I did not touch, add their
additions, keep my local edits. Merge is **total** — it never fails —
because csvs is natively multi-valued: concurrent replacement of the
same `(tablet, key)` yields both values, a legal csvs state, flagged
for later.

Policy choice: **remove wins over untouched** — a deletion on one
side removes a record the other side did not modify. (A retracted
wrong birthdate stays retracted.)

After merge: write result to the working tree, set `B := T`.

- `rihla pull` is mechanical and always succeeds.
- `rihla resolve` is a separate, human-facing pass over flagged
  `(tablet, key)` groups. Not part of merge.

### v0 scope

- Full recompute of `Q(source)` per pull. DBSP/differential dataflow
  is a later optimization with identical semantics (deltas in, deltas
  out); d2ts on the TS side likewise.
- Shell out to the `git` binary for refs/blob plumbing; replace with
  gitoxide (gix) later.
- Source is a local path or a fetchable git url.
- Merge semantics are pinned by integration tests written as we go,
  not by this document.

### CLI

```
rihla init
rihla remote add bob <url> -q query.json
rihla pull [bob]
rihla resolve [bob]
```

## Consequences

- Good: echo prevention falls out of the base — records pulled from a
  remote are in `B` and never count as local edits when pulling back.
- Good: git+csvs is one backend of an event-sourced database whose
  working tree is a materialized cache; parquet+deltalog or
  csvs+pijul fit the same seams (query eval, snapshot store, set
  merge, apply).
- Bad: "deleted at source" and "fell out of query scope" are
  indistinguishable to the shard. Accepted: queries are fixed, so
  scope changes only when data changes.
- Bad: base snapshots grow with `|Q(source)|`; fine for pedigree
  scale, revisit with DBSP.

## Older decisions

Supersedes the crater's draft `decisions/0029-filtered-replication.md`
(rejected: predates the base-snapshot framing).
