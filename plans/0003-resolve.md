---
status: done
---

# rihla resolve

Done 2026-07-05, with a design change from the sketch below: no
`--keep` — rihla never edits values on the human's behalf. Git's
conflict model instead: merge lands both values in the tablet (the
working tree is the conflict surface), the human edits with external
tools (ediff, editor, GUI) and commits, then `rihla resolve <tablet>
<key>` only clears the flag — the analogue of `git add` after fixing
conflict markers. `rihla resolve` lists groups with current values;
`--all` clears everything. Flags persist in flags.json next to
base.json under refs/rihla/<name>, accumulate across pulls, survive
no-op pulls. `rihla status` shows repo/dataset paths, dirtiness,
per-remote base size and unresolved flags. Open question on flag-rule
refinement still stands — decide from real pedigree usage.

Depends on plan 0001 (flags exist) and 0002 (somewhere to persist
them). Merge is total; resolve is the optional human pass over
flagged `(tablet, key)` groups.

## 1. Persist flags

Pull currently returns flags and forgets them. Store `flags.json`
next to base.json in the `refs/rihla/<name>` tree; resolve reads
them, clears entries as they are handled.

## 2. UX

Non-interactive first (scriptable, testable):

```
rihla resolve bob                    # list flagged groups with values
rihla resolve bob person-birthdate grandma --keep 1934-02-02
rihla resolve bob person-birthdate grandma --keep-all
```

`--keep <value>` deletes the other values in the group from the
working tree; `--keep-all` just clears the flag (multi-value was
intended). Interactive picker later, if ever — the GUI layer may own
that instead.

## 3. Semantics to pin with cases

- Resolving locally is a local edit: on next pull it must not
  re-conflict (kept value is in base after the next base advance —
  verify, don't assume).
- Resolution flows back on backpull like any other edit: the other
  side sees a deletion of its value. That is remove-wins working as
  designed; write the test so it is a decision, not a surprise.
- cases/resolve.json in rihla-test, same style: initial shard (=
  shard_after_conflict), flags, command, expected dir.

## Open question

Flag rule refinement: current rule flags any same-key differing adds
from both sides. For genuinely multi-valued attributes (two people
adding different cities) this over-flags. Options: schema-level
single-value annotation (csvs has none today), or flag only when both
sides also removed a shared base value (replacement, not addition).
Decide from real pedigree usage, not in advance.
