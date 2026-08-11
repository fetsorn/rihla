//! Three-way set merge: the semantic core, fully pure.
//!
//! ```text
//! result = (mine − (base − theirs)) ∪ (theirs − base)
//! ```
//!
//! | in B | in T | in M | result                                  |
//! |------|------|------|-----------------------------------------|
//! |  ✓   |  ✓   |  ✓   | keep                                    |
//! |  ✗   |  ✓   |  ✗   | add (their new)                         |
//! |  ✗   |  ✗   |  ✓   | keep (my new)                           |
//! |  ✓   |  ✗   |  ✓   | remove (they deleted, I didn't touch)   |
//! |  ✓   |  ✓   |  ✗   | stays removed (I deleted)               |
//! |  ✗   |  ✓   |  ✓   | keep (both added, idempotent)           |
//! |  ✓   |  ✗   |  ✗   | agreed removal                          |
//!
//! Merge is total: concurrent replacement of the same `(tablet, key)`
//! yields both values — a legal csvs multi-value — and a `Flag` for
//! `rihla resolve`.

use crate::record::Snapshot;
use serde::{Deserialize, Serialize};

/// A `(tablet, key)` group where both sides added differing values:
/// legal after merge, but likely a semantic conflict for
/// single-valued attributes. Input to `rihla resolve`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Flag {
    pub tablet: String,
    pub key: String,
}

/// Merge one tablet's pairs: the per-tablet core. Set merge
/// distributes over tablets, so the whole-snapshot merge is the
/// union of these.
pub fn merge3_pairs(
    tablet: &str,
    base: &crate::record::Pairs,
    theirs: &crate::record::Pairs,
    mine: &crate::record::Pairs,
) -> (crate::record::Pairs, Vec<Flag>) {
    let their_adds: crate::record::Pairs = theirs.difference(base).cloned().collect();
    let their_dels: crate::record::Pairs = base.difference(theirs).cloned().collect();
    let my_adds: crate::record::Pairs = mine.difference(base).cloned().collect();

    let mut result: crate::record::Pairs = mine.difference(&their_dels).cloned().collect();
    result.extend(their_adds.iter().cloned());

    // Flag keys where both sides contributed new, differing values.
    // Naive v0 rule; refine with tests as we go.
    let mut flags: Vec<Flag> = their_adds
        .iter()
        .filter(|(key, value)| {
            my_adds
                .iter()
                .any(|(my_key, my_value)| my_key == key && my_value != value)
        })
        .map(|(key, _)| Flag {
            tablet: tablet.to_string(),
            key: key.clone(),
        })
        .collect();
    flags.dedup();

    (result, flags)
}

/// Merge `theirs` into `mine` given the last-synced `base`.
///
/// Never fails; returns the merged snapshot and flags for resolve.
/// Implemented per tablet over `merge3_pairs`.
pub fn merge3(base: &Snapshot, theirs: &Snapshot, mine: &Snapshot) -> (Snapshot, Vec<Flag>) {
    use crate::record::{group_snapshot, Pairs, TabletState};

    let base_tree = group_snapshot(base);
    let theirs_tree = group_snapshot(theirs);
    let mine_tree = group_snapshot(mine);

    let mut tablets: std::collections::BTreeSet<&String> = std::collections::BTreeSet::new();
    tablets.extend(base_tree.keys());
    tablets.extend(theirs_tree.keys());
    tablets.extend(mine_tree.keys());

    fn pairs_of(tree: &crate::record::TreeSnapshot, tablet: &String) -> Pairs {
        match tree.get(tablet) {
            Some(TabletState::Lines(pairs)) => pairs.clone(),
            _ => Pairs::new(),
        }
    }

    let mut result = Snapshot::new();
    let mut flags = Vec::new();

    for tablet in tablets {
        let (pairs, tablet_flags) = merge3_pairs(
            tablet,
            &pairs_of(&base_tree, tablet),
            &pairs_of(&theirs_tree, tablet),
            &pairs_of(&mine_tree, tablet),
        );

        for (key, value) in &pairs {
            result.insert(crate::record::Line::new(tablet, key, value));
        }

        flags.extend(tablet_flags);
    }

    (result, flags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::Line;

    fn snap(lines: &[(&str, &str, &str)]) -> Snapshot {
        lines
            .iter()
            .map(|(t, k, v)| Line::new(t, k, v))
            .collect()
    }

    #[test]
    fn their_addition_arrives() {
        let base = snap(&[]);
        let theirs = snap(&[("name-age", "john", "35")]);
        let mine = snap(&[]);
        let (result, flags) = merge3(&base, &theirs, &mine);
        assert_eq!(result, theirs);
        assert!(flags.is_empty());
    }

    #[test]
    fn my_edit_survives_pull() {
        let base = snap(&[("name-age", "john", "35")]);
        let theirs = snap(&[("name-age", "john", "35")]);
        let mine = snap(&[("name-age", "john", "36")]);
        let (result, flags) = merge3(&base, &theirs, &mine);
        assert_eq!(result, mine);
        assert!(flags.is_empty());
    }

    #[test]
    fn their_deletion_removes_untouched() {
        let base = snap(&[("name-age", "john", "35")]);
        let theirs = snap(&[]);
        let mine = snap(&[("name-age", "john", "35")]);
        let (result, flags) = merge3(&base, &theirs, &mine);
        assert!(result.is_empty());
        assert!(flags.is_empty());
    }

    #[test]
    fn my_deletion_is_not_undone() {
        let base = snap(&[("name-age", "john", "35")]);
        let theirs = snap(&[("name-age", "john", "35")]);
        let mine = snap(&[]);
        let (result, flags) = merge3(&base, &theirs, &mine);
        assert!(result.is_empty());
        assert!(flags.is_empty());
    }

    #[test]
    fn concurrent_replacement_keeps_both_and_flags() {
        let base = snap(&[("name-age", "john", "35")]);
        let theirs = snap(&[("name-age", "john", "36")]);
        let mine = snap(&[("name-age", "john", "37")]);
        let (result, flags) = merge3(&base, &theirs, &mine);
        assert_eq!(
            result,
            snap(&[("name-age", "john", "36"), ("name-age", "john", "37")])
        );
        assert_eq!(
            flags,
            vec![Flag {
                tablet: "name-age".to_string(),
                key: "john".to_string()
            }]
        );
    }

    #[test]
    fn echo_does_not_conflict() {
        // What I pulled from them is in base, so it never counts as
        // my edit when they pull back.
        let base = snap(&[("name-age", "john", "36")]);
        let theirs = snap(&[("name-age", "john", "36")]);
        let mine = snap(&[("name-age", "john", "36")]);
        let (result, flags) = merge3(&base, &theirs, &mine);
        assert_eq!(result, base);
        assert!(flags.is_empty());
    }
}
