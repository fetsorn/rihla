---
status: done
---

# refs/rihla plumbing and CLI end-to-end

Done 2026-07-05. Beyond plan: `remote add --synced` starts the base
at Q(local) so an already-carved shard doesn't read as concurrent
additions on first backpull; `layout.rs` resolves repo root (`git
rev-parse --show-toplevel`, works from inside project/csvs) and
dataset dir (bare or nested, mirroring csvs-rs open); bare `rihla
pull` defaults to the sole remote. Both open questions answered:
dirty dataset dir refuses pull without `--force` (guard scoped to
the dataset dir only), and base history is kept full — one commit
per effective pull, no-op pulls don't advance the ref.

Depends on plan 0001. After this, the manual workflow
(`panrec -i source -q query -o target` + memory) is fully replaced:

```
rihla remote add bob ../cluster -q query.json
rihla pull bob
```

## 1. meta.rs via git subprocess

v0 shells out to the git binary (gitoxide is plan 0004):

- `refs/rihla/<name>` -> commit -> tree { `remote.json`, `base.json` }.
- remote.json: `{ name, url, queries }`. base.json: JSON array of
  `Line`s (serde already derives this).
- write path: `git hash-object -w` x2, `git mktree`, `git
  commit-tree` (parent = previous ref value: the history of csvs
  changes, not git commits), `git update-ref`.
- read path: `git cat-file blob refs/rihla/<name>:base.json`.
- Errors surface as `Error::Git(stderr)`.

## 2. CLI commands

- `init`: verify git repo + csvs dataset (`.csvs.csv` exists), no-op
  otherwise. Do not create refs eagerly.
- `remote add` / `remote list`: wired to meta.
- `pull`: pull::pull already orchestrates; prints `+n -m` and flag
  lines. rihla never commits the working tree — human commits
  (crater convention holds here too).

## 3. End-to-end tests

New case file or plain integration test with temp git repos:

- pull twice: second pull is a no-op AND base advanced (assert
  refs/rihla moved once per effective pull).
- backpull: cluster adds the shard as a remote with its own query
  ("dad's brother's family" in the fixture world = uncle/cousin
  scope), shard edits flow back, echo does not conflict — the
  round-trip that motivated rihla.
- remote url is a local path in v0; fetching real urls is plan 0004.

## Open questions

- Does `pull` refuse to run on a dirty working tree (uncommitted
  csvs changes could be lost by write_local)? Probably yes: warn and
  require `--force`.
- Base snapshots are one blob per pull; git dedupes content, but
  decide whether to keep full ref history or squash periodically.
