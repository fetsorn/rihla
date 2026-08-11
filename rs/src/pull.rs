//! Orchestration: `rihla pull <remote>`, per tablet.
//!
//! Snapshots are lazy trees; set merge distributes over tablets, so
//! each tablet is decided independently:
//!
//! - theirs unchanged (same state as base) → result = mine, no
//!   parse, no merge, no write, no flags: merge3(B, B, M) = M.
//! - otherwise → materialize the three states, merge3_pairs, write
//!   the diff to the working tree.
//!
//! Work is proportional to the tablets that actually changed.
//! refs/rihla advances on effective pulls (or when input-side
//! markers are missing/stale). Human commits the working tree;
//! rihla never commits on the default branch.

use crate::progress::{self, Event};
use crate::record::{TabletState, TreeSnapshot};
use crate::{apply, layout, merge, meta, Engine, Error, Flag, Result};
use std::collections::BTreeSet;
use std::path::Path;

pub struct PullReport {
    pub added: usize,
    pub removed: usize,
    pub flags: Vec<Flag>,
}

/// Shallow equality: oids compare by string, materialized pairs by
/// set; a mixed pair is treated as different (the merge loop then
/// materializes and finds out).
fn same_state(a: Option<&TabletState>, b: Option<&TabletState>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(TabletState::Oid(x)), Some(TabletState::Oid(y))) => x == y,
        (Some(TabletState::Lines(x)), Some(TabletState::Lines(y))) => x == y,
        _ => false,
    }
}

pub async fn pull(
    local: &Path,
    remote_name: &str,
    force: bool,
    engine: Engine,
) -> Result<PullReport> {
    // Refuse to overwrite uncommitted work in the dataset dir unless
    // forced. Only the dataset is guarded; the rest of the repo may
    // be dirty.
    if !force && layout::is_dirty(local)? {
        let dataset = layout::dataset_dir(local)?;

        return Err(Error::Dirty(dataset.display().to_string()));
    }

    let remote = meta::read_remote(local, remote_name)?;
    let base = meta::read_base_tree(local, remote_name)?;
    let old_flags = meta::read_flags(local, remote_name)?;
    let old_head = meta::read_head(local, remote_name)?;
    let old_view = meta::read_view_tree(local, remote_name)?;

    // A local path is queried in place; a scheme url is fetched into
    // refs/rihla-source/<name> and materialized under .rihla/<name>/.
    let source_dir = crate::source::resolve(local, &remote)?;
    let source = source_dir.as_path();

    progress::emit(Event::Phase(format!("querying remote {}", remote.url)));

    let theirs = engine
        .theirs(source, local, &remote.queries, &base, old_head.as_deref())
        .await?;

    progress::emit(Event::Phase("querying local".to_string()));

    let mine = engine
        .mine(local, &remote.queries, old_view.as_ref())
        .await?;

    let dataset = layout::dataset_dir(local)?;

    let mut tablets: BTreeSet<&String> = BTreeSet::new();
    tablets.extend(base.keys());
    tablets.extend(theirs.keys());
    tablets.extend(mine.keys());

    let mut result = TreeSnapshot::new();
    let mut flags: Vec<Flag> = Vec::new();
    let mut added = 0;
    let mut removed = 0;
    let mut theirs_changed = false;

    let total = tablets.len();

    for (index, tablet) in tablets.into_iter().enumerate() {
        progress::emit(Event::Tablet {
            name: tablet.clone(),
            index: index + 1,
            total,
        });

        let b = base.get(tablet);
        let t = theirs.get(tablet);
        let m = mine.get(tablet);

        // Their side untouched: merge3(B, B, M) = M. Skip.
        if same_state(t, b) {
            if let Some(state) = m {
                result.insert(tablet.clone(), state.clone());
            }

            continue;
        }

        let base_pairs = meta::materialize(local, b)?;
        let their_pairs = meta::materialize(local, t)?;

        // Mixed representations can still be equal in content.
        if base_pairs == their_pairs {
            if let Some(state) = m {
                result.insert(tablet.clone(), state.clone());
            }

            continue;
        }

        theirs_changed = true;

        let my_pairs = meta::materialize(local, m)?;

        let (merged, tablet_flags) = merge::merge3_pairs(tablet, &base_pairs, &their_pairs, &my_pairs);

        added += merged.difference(&my_pairs).count();
        removed += my_pairs.difference(&merged).count();

        apply::write_tablet(&dataset, tablet, &my_pairs, &merged).await?;

        result.insert(tablet.clone(), TabletState::Lines(merged));
        flags.extend(tablet_flags);
    }

    // Advance the state on effective pulls, and also when the
    // input-side markers (source head, local view) are missing or
    // stale — the requery engine needs them recorded even when the
    // scoped content did not change.
    let head = meta::head_of(source);

    if theirs_changed || head != old_head || old_view.is_none() {
        let mut all_flags = old_flags;
        all_flags.extend(flags.iter().cloned());

        meta::write_state(
            local,
            remote_name,
            &theirs,
            &all_flags,
            head.as_deref(),
            Some(&result),
            "rihla pull",
        )?;
    }

    progress::emit(Event::Done);

    Ok(PullReport {
        added,
        removed,
        flags,
    })
}
