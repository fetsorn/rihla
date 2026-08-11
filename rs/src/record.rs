use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// One line of one data tablet: the unit of replication.
///
/// `name-age.csv` containing `john,35` is
/// `Line { tablet: "name-age", key: "john", value: "35" }`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Line {
    pub tablet: String,
    pub key: String,
    pub value: String,
}

impl Line {
    pub fn new(tablet: &str, key: &str, value: &str) -> Self {
        Line {
            tablet: tablet.to_string(),
            key: key.to_string(),
            value: value.to_string(),
        }
    }
}

/// A dataset state (or a filtered view of one) as a set of lines.
///
/// Tablets are unordered multisets in csvs; after deduplication a
/// state is exactly a set, so set arithmetic is the whole merge.
pub type Snapshot = BTreeSet<Line>;

/// The `(key, value)` pairs of a single tablet.
pub type Pairs = BTreeSet<(String, String)>;

/// A tablet within a lazy snapshot: either an unparsed git blob
/// (skippable by oid equality) or materialized pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabletState {
    Oid(String),
    Lines(Pairs),
}

/// A snapshot as a map of tablets, materialized lazily: work is
/// proportional to the tablets actually touched, not the dataset.
pub type TreeSnapshot = std::collections::BTreeMap<String, TabletState>;

/// Group a flat snapshot into an all-materialized tree snapshot.
pub fn group_snapshot(snap: &Snapshot) -> TreeSnapshot {
    let mut tree = TreeSnapshot::new();

    for line in snap {
        match tree
            .entry(line.tablet.clone())
            .or_insert_with(|| TabletState::Lines(Pairs::new()))
        {
            TabletState::Lines(pairs) => {
                pairs.insert((line.key.clone(), line.value.clone()));
            }
            TabletState::Oid(_) => unreachable!("group_snapshot only inserts Lines"),
        }
    }

    tree
}
