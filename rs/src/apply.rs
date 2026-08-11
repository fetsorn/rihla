//! Write merged tablets back to the csvs working tree.
//!
//! The working tree is a materialized cache of current state: apply
//! rewrites only the affected tablet lines. Records outside query
//! scope — lines present in the file but not in `current` — are
//! never touched.

use crate::record::{group_snapshot, Pairs, Snapshot, TabletState};
use crate::{prose, query, Result};
use std::collections::BTreeSet;
use std::path::Path;

/// Read the local dataset's current state within query scope: the
/// same evaluation as the remote side, pointed at the local dir.
pub async fn read_local(dir: &Path, queries: &[serde_json::Value]) -> Result<Snapshot> {
    query::eval(dir, queries).await
}

/// Apply one tablet's merge result to the dataset at `dataset`:
/// insert `result − current`, delete `current − result`, keep every
/// other line in the file (shard-private, out-of-scope records).
/// Deletes the file when it empties; creates it when needed.
pub async fn write_tablet(
    dataset: &Path,
    tablet: &str,
    current: &Pairs,
    result: &Pairs,
) -> Result<()> {
    if current == result {
        return Ok(());
    }

    // The prose store is many files of one content, not one file of
    // many lines; the pseudo-tablet gets its own writer.
    if tablet == prose::TABLET {
        return prose::write(dataset, current, result);
    }

    let path = dataset.join(format!("{}.csv", tablet));

    // Existing lines, out-of-scope ones included.
    let mut lines: Pairs = Pairs::new();

    if path.exists() {
        let mut reader = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .from_path(&path)?;

        for record in reader.records() {
            let record = record.map_err(std::io::Error::other)?;

            lines.insert((
                record.get(0).unwrap_or_default().to_string(),
                record.get(1).unwrap_or_default().to_string(),
            ));
        }
    }

    for pair in current.difference(result) {
        lines.remove(pair);
    }

    for pair in result.difference(current) {
        lines.insert(pair.clone());
    }

    if lines.is_empty() {
        if path.exists() {
            std::fs::remove_file(&path)?;
        }

        return Ok(());
    }

    let mut writer = csv::WriterBuilder::new()
        .has_headers(false)
        .from_path(&path)?;

    for (key, value) in &lines {
        writer
            .write_record([key, value])
            .map_err(std::io::Error::other)?;
    }

    writer.flush()?;

    Ok(())
}

/// Apply a whole flat result against a flat current state; the
/// per-tablet writer does the work. `dir` may be the repo root
/// (bare or nested layout) or the dataset dir itself.
pub async fn write_local(dir: &Path, current: &Snapshot, result: &Snapshot) -> Result<()> {
    let dataset = crate::layout::dataset_dir(dir)?;

    let current_tree = group_snapshot(current);
    let result_tree = group_snapshot(result);

    let mut tablets: BTreeSet<&String> = BTreeSet::new();
    tablets.extend(current_tree.keys());
    tablets.extend(result_tree.keys());

    let empty = Pairs::new();

    for tablet in tablets {
        let current_pairs = match current_tree.get(tablet) {
            Some(TabletState::Lines(pairs)) => pairs,
            _ => &empty,
        };

        let result_pairs = match result_tree.get(tablet) {
            Some(TabletState::Lines(pairs)) => pairs,
            _ => &empty,
        };

        write_tablet(&dataset, tablet, current_pairs, result_pairs).await?;
    }

    Ok(())
}
