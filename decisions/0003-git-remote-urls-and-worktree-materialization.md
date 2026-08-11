# Remote urls are git remotes, materialized into a gitignored worktree

- Status: proposed (pending working prototype)
- Date: 2026-07-18

## Context and Problem Statement

ADR-0001 says "source is a local path or a fetchable git url", but the
implementation only does the first: `pull` sets `source =
Path::new(&remote.url)` and the engine queries that path through csvs.
csvs reads a checked-out directory; it cannot query a git tree by oid.
So a `remote.url` that is not already a directory on disk does not
work, and cross-machine replication — the whole point of a remote — is
absent.

We want a `remote.url` that can name any git remote without changing
rihla's UX or its engine. A local path is just the degenerate case of
a url that happens to be already checked out.

## Decision Drivers

- UX must not change: a path is one kind of url; `rihla remote add`
  and `rihla pull` keep their signatures.
- The engine's assumption stands: csvs queries a directory, never a
  tree or an oid. Whatever we fetch must land as files on disk.
- Materialized remote state is private and must never leak into the
  dataset's own commits, its published copies, or its own queries.
- The Requery engine diffs the source's history between pulls; the
  materialization must preserve that history, not present a detached
  snapshot.
- Freshness keys off the source's git HEAD (ADR-0001); keep it that
  way — no new snapshot-digest machinery.

## Decision Outcome

`remote.url` is any git-fetchable url. `pull` gains one step ahead of
the engine: bring the remote's state onto disk as a directory csvs can
query, then merge exactly as before.

### url discriminator

A url containing a scheme (`://`) is fetched. Anything else is a
filesystem path, read in place — the current behaviour, preserved as
the degenerate case. `file:///path` is therefore fetched (it is a git
transport); a bare `/path` or `../rel` is read directly. The test is
dumb and total: no stat-probing to decide which kind a url is.

Whatever schemes the local git understands are understood here; a
remote helper on `PATH` extends the set without rihla knowing how.

### materialization

For a scheme url, per remote:

1. `git fetch <url>` into `refs/rihla/<remote>/source`.
2. Maintain a `git worktree` at `.rihla/<remote>/`, reset to the
   fetched tip. Because it is a worktree of this repo, it shares the
   object store rihla already writes to.
3. The engine's `theirs` queries `.rihla/<remote>/`; `mine` queries
   the dataset root, unchanged.

The worktree is **persistent**, not a per-pull throwaway: fetch
advances the ref, the worktree resets to the new tip, and the Requery
engine diffs `old_head -> tip` over history that is present in the
shared object store. No re-clone per pull; no forced Naive fallback.

For a local path url, none of this runs — the path is queried
directly, as today.

### layout and isolation

```
<dataset repo>/
  csvs/              # the dataset, queried as "mine"
  .rihla/<remote>/   # worktree at refs/rihla/<remote>/source, queried as "theirs"
  .git/…/refs/rihla/<remote>/source
```

`.rihla/` sits beside `csvs/`, never under it, and is gitignored.
Consequences of that placement:

- It is never staged into the dataset's own commits.
- It is never carried into any copy made by pushing the dataset
  elsewhere.
- It is never read as local state: `mine` is pointed at the dataset
  root, `theirs` at `.rihla/<remote>/` explicitly, and csvs reads a
  named directory rather than recursing, so the peer's `csvs/` inside
  `.rihla/` is invisible to a local query.

Its permissions are the repo's own — private by inheritance, unlike a
world-adjacent temp directory.

### unchanged

- CLI: `rihla remote add <name> <url> -q query.json`, `rihla pull
  [name]`, `rihla resolve`, `rihla status`.
- Merge, `refs/rihla` state, engines, flags, resolve — untouched. The
  fetch+worktree step produces a directory; everything downstream of
  "here is a directory to query" is identical for local and remote.
- Freshness: `head_of(source)` reads the worktree's HEAD, which is the
  fetched tip. No content digest.

## Consequences

- Good: UX is unchanged; a remote is a url with a query, and a local
  path is the same thing that needs no fetch.
- Good: Requery survives remote pulls, because the worktree keeps the
  source history in the shared object store.
- Good: echo prevention (ADR-0001) is untouched — the base still comes
  from `refs/rihla`, independent of how `theirs` was materialized.
- Good: private-by-inheritance, and structurally excluded from the
  dataset's commits and copies.
- Bad: one persistent checkout per remote, sized `O(|Q(source)|)` of
  state; the first fetch of a large remote is heavy. Accepted: it is
  the puller's own cold copy, and it is what makes incremental pulls
  cheap.
- Bad: a worktree nested inside the repo's own tree relies on the
  gitignore discipline above; a mis-placed `.rihla/` would leak peer
  data into commits. Pinned by a test that a fresh pull leaves the
  dataset's tracked files unchanged.

## Older decisions

Realizes the "or a fetchable git url" clause of ADR-0001, which the v0
implementation left unbuilt.
