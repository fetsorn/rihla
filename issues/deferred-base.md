# deferred base / hold-unmerged

`pull` is eager: it three-way merges and immediately sets `B := T`
(ADR-0001). there's no way to fetch a remote's state, look at it, and
decide to merge later.

want a mode where the pulled state sits unmerged and doesn't advance
base until the human accepts it. "base advances only on a decision."

open:
- where does the pulled-but-unmerged state live? a second ref
  alongside `refs/rihla/<remote>`, or a namespaced worktree the merge
  can later read as `theirs` without having touched `B`.
- if you hold it indefinitely, base never advances, so every re-pull
  re-diffs the whole state against a stale `B`. idempotent, but the
  progress/estimation copy has to cover every pull, not just the first.
- alternative: the held corner gets its own base, and "merge later"
  is just a pull from that corner. then holding is a second cheap
  remote rather than a special state. pick one.
