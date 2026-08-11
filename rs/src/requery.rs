//! Engine::Requery: delta-driven pulls with zero duplicated query
//! semantics and work proportional to the delta. csvs remains the
//! sole owner of Q; this engine only decides *which keys* to re-ask
//! it about — and, per tablet, whether anything needs touching at
//! all.
//!
//! Snapshots are lazy trees (tablet -> blob oid): untouched tablets
//! stay unparsed, keep their oid through merge and write_state, and
//! cost one string comparison.
//!
//! theirs: git-diff the source tablets from the recorded head to the
//! working tree, collect the trunk-side keys of every ± line
//! (deletions flag keys too), requery just those keys through csvs
//! (query anchored to `^(k1|k2)$`, one pass per pull), and patch
//! only the tablets the diff or the fresh lines touch.
//!
//! mine: hash worktree tablets (one git call), compare against the
//! view's blob oids, patch only mismatched tablets the same way.
//!
//! Sound for base-anchored queries because they partition by key AND
//! by tablet: a record's membership depends only on its key, so a
//! line can only change where its file changed. Queries with leaf
//! constraints break the tablet partition (an edit in one tablet can
//! move a record's *other* tablets in/out of scope), so they fall
//! back to full eval — correct, just not incremental yet.
//!
//! Other fallbacks to full eval: no recorded head, source not git,
//! unreadable diff, schema/version tablet changed.

use crate::progress::{self, Event};
use crate::record::{Pairs, Snapshot, TabletState, TreeSnapshot};
use crate::{layout, meta, query, Result};
use std::collections::BTreeSet;
use std::path::Path;

/// Base-anchored queries partition by key and tablet; anything with
/// leaf constraints does not, and takes the full-eval path.
fn partitions_by_tablet(queries: &[serde_json::Value]) -> bool {
    queries.iter().all(|q| {
        let Some(obj) = q.as_object() else {
            return false;
        };

        let Some(base_name) = obj.get("_").and_then(|v| v.as_str()) else {
            return false;
        };

        obj.keys().all(|k| k == "_" || k == base_name)
    })
}

async fn full_eval_tree(dir: &Path, queries: &[serde_json::Value]) -> Result<TreeSnapshot> {
    Ok(crate::record::group_snapshot(&query::eval(dir, queries).await?))
}

/// Prose does not partition by key: a prose-only edit touches no
/// tablet line (invisible to the key diff), and every fresh key can
/// pull an untouched, pre-existing blob into scope. Until prose gets
/// its own incremental path, its presence on a side means full eval.
fn has_prose(dir: &Path, tree: &TreeSnapshot) -> bool {
    tree.contains_key(crate::prose::TABLET)
        || layout::dataset_dir(dir)
            .map(|dataset| dataset.join(crate::prose::TABLET).is_dir())
            .unwrap_or(false)
}

/// `T = Q(source)` as a lazy tree patched from the base.
///
/// `local` is the repo whose object store holds the base blobs.
pub async fn theirs(
    source: &Path,
    local: &Path,
    queries: &[serde_json::Value],
    base: &TreeSnapshot,
    old_head: Option<&str>,
) -> Result<TreeSnapshot> {
    let Some(old_head) = old_head else {
        return full_eval_tree(source, queries).await;
    };

    if meta::head_of(source).is_none() || !partitions_by_tablet(queries) {
        return full_eval_tree(source, queries).await;
    }

    if has_prose(source, base) {
        return full_eval_tree(source, queries).await;
    }

    // Diff against the working tree, not HEAD: uncommitted source
    // edits must be visible, same as naive eval reading the tree.
    let Ok(diff) = meta::git(source, &["diff", old_head], None) else {
        return full_eval_tree(source, queries).await;
    };

    // None = schema or version tablet changed: recompute.
    let Some((keys, diff_tablets)) = affected(&diff) else {
        return full_eval_tree(source, queries).await;
    };

    if keys.is_empty() {
        return Ok(base.clone());
    }

    progress::emit(Event::Phase(format!(
        "requerying {} keys the source diff touched",
        keys.len()
    )));

    let fresh = requery_keys(source, queries, &keys).await?;

    // Tablets to rebuild: where the diff touched, plus where fresh
    // lines land (a record's lines span tablets).
    let mut changed = diff_tablets;

    for line in &fresh {
        changed.insert(line.tablet.clone());
    }

    let mut next = base.clone();

    for tablet in &changed {
        let mut pairs = meta::materialize(local, base.get(tablet))?;

        pairs.retain(|(key, _)| !keys.contains(key));

        for line in &fresh {
            if &line.tablet == tablet {
                pairs.insert((line.key.clone(), line.value.clone()));
            }
        }

        next.insert(tablet.clone(), TabletState::Lines(pairs));
    }

    Ok(next)
}

/// `M = Q(local)` as a lazy tree patched from the view.
pub async fn mine(
    local: &Path,
    queries: &[serde_json::Value],
    view: Option<&TreeSnapshot>,
) -> Result<TreeSnapshot> {
    let Some(view) = view else {
        return full_eval_tree(local, queries).await;
    };

    if !partitions_by_tablet(queries) {
        return full_eval_tree(local, queries).await;
    }

    if has_prose(local, view) {
        return full_eval_tree(local, queries).await;
    }

    let dataset = layout::dataset_dir(local)?;

    // One git call hashes every worktree tablet.
    let worktree = worktree_oids(local, &dataset)?;

    // Mismatched in either direction: edited, new, or deleted files.
    let mut changed: BTreeSet<String> = BTreeSet::new();

    for (tablet, oid) in &worktree {
        match view.get(tablet) {
            Some(TabletState::Oid(view_oid)) if view_oid == oid => {}
            _ => {
                changed.insert(tablet.clone());
            }
        }
    }

    for tablet in view.keys() {
        if !worktree.contains_key(tablet) {
            changed.insert(tablet.clone());
        }
    }

    if changed.is_empty() {
        return Ok(view.clone());
    }

    // Affected keys: symmetric difference of the changed tablets.
    let mut keys: BTreeSet<String> = BTreeSet::new();

    for tablet in &changed {
        let current = match std::fs::read_to_string(dataset.join(format!("{}.csv", tablet))) {
            Ok(content) => meta::csv_to_pairs(&content)?,
            Err(_) => Pairs::new(),
        };

        let seen = meta::materialize(local, view.get(tablet))?;

        for (key, _) in current.symmetric_difference(&seen) {
            keys.insert(key.clone());
        }
    }

    progress::emit(Event::Phase(format!(
        "requerying {} keys the local edits touched",
        keys.len()
    )));

    let fresh = requery_keys(local, queries, &keys).await?;

    for line in &fresh {
        changed.insert(line.tablet.clone());
    }

    let mut next = view.clone();

    for tablet in &changed {
        let mut pairs = meta::materialize(local, view.get(tablet))?;

        pairs.retain(|(key, _)| !keys.contains(key));

        for line in &fresh {
            if &line.tablet == tablet {
                pairs.insert((line.key.clone(), line.value.clone()));
            }
        }

        next.insert(tablet.clone(), TabletState::Lines(pairs));
    }

    Ok(next)
}

/// Blob oids of every data tablet in the working tree, in one git
/// invocation.
fn worktree_oids(
    repo: &Path,
    dataset: &Path,
) -> Result<std::collections::BTreeMap<String, String>> {
    let mut tablets: Vec<String> = Vec::new();

    for entry in std::fs::read_dir(dataset)? {
        let path = entry?.path();

        if !path.is_file() {
            continue;
        }

        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };

        if !name.ends_with(".csv") || name == "_-_.csv" || name == ".csvs.csv" {
            continue;
        }

        tablets.push(name.trim_end_matches(".csv").to_string());
    }

    let mut map = std::collections::BTreeMap::new();

    if tablets.is_empty() {
        return Ok(map);
    }

    let paths: Vec<String> = tablets
        .iter()
        .map(|t| dataset.join(format!("{}.csv", t)).display().to_string())
        .collect();

    let mut args: Vec<&str> = vec!["hash-object"];
    args.extend(paths.iter().map(|s| s.as_str()));

    let out = meta::git(repo, &args, None)?;

    for (tablet, oid) in tablets.into_iter().zip(out.lines()) {
        map.insert(tablet, oid.trim().to_string());
    }

    Ok(map)
}

/// Trunk-side keys and tablet names of every ± line in the diff.
/// `None` means a schema or version tablet changed.
fn affected(diff: &str) -> Option<(BTreeSet<String>, BTreeSet<String>)> {
    let mut keys = BTreeSet::new();
    let mut tablets = BTreeSet::new();
    let mut current: Option<String> = None;

    for line in diff.lines() {
        if let Some(path) = line
            .strip_prefix("+++ b/")
            .or_else(|| line.strip_prefix("--- a/"))
        {
            let name = path.rsplit('/').next().unwrap_or(path);

            if name == "_-_.csv" || name == ".csvs.csv" {
                return None;
            }

            current = name
                .strip_suffix(".csv")
                .map(|tablet| tablet.to_string());
        } else if line.starts_with("+++") || line.starts_with("---") {
            // /dev/null side of a create/delete: keep the state set
            // by the real side of the header pair.
        } else if line.starts_with('+') || line.starts_with('-') {
            if let Some(tablet) = &current {
                if let Some(key) = first_field(&line[1..]) {
                    keys.insert(key);
                    tablets.insert(tablet.clone());
                }
            }
        }
    }

    Some((keys, tablets))
}

/// First CSV field of a tablet line, quote-aware.
fn first_field(line: &str) -> Option<String> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(line.as_bytes());

    reader
        .records()
        .next()
        .and_then(|record| record.ok())
        .and_then(|record| record.get(0).map(|s| s.to_string()))
}

/// Re-ask csvs about specific keys, batched: for each query,
/// precheck the keys against the query's base-value regex (cheap
/// membership test, no csvs call for definite misses), then run the
/// query once, anchored to an alternation of all passing keys —
/// one csvs pass per pull, not per key.
async fn requery_keys(
    dir: &Path,
    queries: &[serde_json::Value],
    keys: &BTreeSet<String>,
) -> Result<Snapshot> {
    let mut out = Snapshot::new();

    for q in queries {
        let Some(base_name) = q.get("_").and_then(|v| v.as_str()) else {
            continue;
        };

        let passing: Vec<&String> = match q.get(base_name).and_then(|v| v.as_str()) {
            Some(constraint) => match regex::Regex::new(constraint) {
                // csvs matching is substring is_match; mirror it.
                Ok(re) => keys.iter().filter(|key| re.is_match(key)).collect(),
                // csvs: malformed regex matches nothing.
                Err(_) => continue,
            },
            None => keys.iter().collect(),
        };

        if passing.is_empty() {
            continue;
        }

        let alternation = passing
            .iter()
            .map(|key| regex::escape(key))
            .collect::<Vec<_>>()
            .join("|");

        let mut anchored = q.clone();

        anchored[base_name] = serde_json::Value::String(format!("^({})$", alternation));

        out.extend(query::eval(dir, &[anchored]).await?);
    }

    Ok(out)
}
