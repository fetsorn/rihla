# Prose replicates as a pseudo-tablet with the same three-way merge

- Status: accepted
- Date: 2026-07-07

## Context and Problem Statement

csvs keeps large text descriptions in a prose store:
`{dataset}/@/{uri_encode(value)}[.lang]`, a parallel layer that is
never indexed in tablets. rihla replicated only `(tablet, key,
value)` lines, so pulls left descriptions behind
(`issues/prose.md`).

How should prose blobs travel, and what happens when both sides edit
the same one?

## Considered Options

- Copy-if-missing after merge: never overwrites, but local prose
  edits never flow back cleanly.
- Theirs-wins overwrite: silently clobbers local edits.
- Track prose in the base snapshot and reuse the three-way set merge.

## Decision Outcome

Track prose in the base: each prose file whose value appears in a
snapshot's lines (keys and values both address blobs) becomes a pair
`(filename, content)` under the pseudo-tablet `@`. The name cannot
collide with a data tablet — those are always `{trunk}-{branch}`,
and `@` has no hyphen.

Everything downstream is then uniform:

- merge3 gives prose ADR-0001 semantics: remove wins over untouched,
  echo prevention falls out of the base, concurrent edits of one
  filename yield two pairs and a flag.
- The base stores prose as an `@.csv` blob (multiline contents are
  RFC 4180-quoted), lazy and oid-skippable like any tablet.
- Scope is decided per snapshot: a blob travels iff its value is
  mentioned by the lines of the same filtered view. Out-of-scope
  prose (shard-private descriptions) is never touched by apply.

The one seam that branches is apply: a tablet is one file of many
lines, the prose store is many files of one content, and a file
cannot hold two contents. A flagged filename gets git-style conflict
markers; the file itself is the resolve surface, `rihla resolve @
<filename>` clears the flag — same workflow as tablets.

Filename mechanics: csvs percent-encodes dots in values, so the
first dot in a filename always starts the BCP 47 language tag; the
prefix up to it identifies the value. Filenames arriving through
refs from a remote are refused if they could escape the prose dir.

### Requery engine

Prose does not partition by key: a prose-only edit touches no tablet
line (invisible to the key diff), and every fresh key can pull an
untouched, pre-existing blob into scope. The requery engine falls
back to full eval whenever a side has prose (a `@/` dir or `@` in
its base/view). Prose-incremental is future work; datasets without
prose keep the fast path.

## Consequences

- Good: deletions and edits round-trip; conflicts are flagged, never
  silently resolved; no second replication mechanism to maintain.
- Good: `--synced` remote add and status line counts include prose
  for free.
- Bad: prose contents live inside snapshots in memory; fine at
  pedigree scale, revisit alongside the DBSP work (plans/0004).
- Bad: requery degrades to naive on prose-bearing datasets until
  prose gets an incremental path.
