# base advancement is a surface policy, say so

`pull` is mechanical and always advances `B := T` (ADR-0001). that
means remove-wins deletions apply to untouched local records
automatically — the operator never sees them, they just ran `pull`.

that's a fine choice for a CLI, but it's a *policy*, not a law of the
merge. a different surface might want "base advances only on a
decision" (see deferred-base). the merge function is pure; when to
advance base is the surface's call.

todo: document that advancing base is the caller's decision, not
part of merge3. right now it's baked into the pull path and reads
like semantics.
