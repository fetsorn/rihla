//! `rihla resolve`: mark flagged `(tablet, key)` groups as resolved.
//!
//! Follows git's conflict model. Merge is total: a concurrent
//! replacement lands as a multi-value in the tablet — the working
//! tree itself is the conflict surface. The human edits it with any
//! external tool (ediff, a text editor, a GUI), commits, and
//! `rihla resolve <tablet> <key>` clears the flag — the analogue of
//! `git add` after fixing conflict markers. rihla never edits values
//! on the human's behalf, and there is no interactive session.

use crate::merge::Flag;
use crate::{layout, meta, Error, Result};
use std::path::Path;

/// A flagged group with its current values in the working tree.
pub struct Group {
    pub flag: Flag,
    pub values: Vec<String>,
}

/// Outstanding flags with the current tablet values for each: what
/// the human still has to look at.
pub fn list(repo: &Path, remote_name: &str) -> Result<Vec<Group>> {
    let flags = meta::read_flags(repo, remote_name)?;
    let dataset = layout::dataset_dir(repo)?;

    flags
        .into_iter()
        .map(|flag| {
            let values = tablet_values(&dataset, &flag.tablet, &flag.key)?;

            Ok(Group { flag, values })
        })
        .collect()
}

/// Mark one flagged group as resolved. The values in the tablet stay
/// exactly as the human edited them.
pub fn mark(repo: &Path, remote_name: &str, tablet: &str, key: &str) -> Result<()> {
    let mut flags = meta::read_flags(repo, remote_name)?;

    let flag = Flag {
        tablet: tablet.to_string(),
        key: key.to_string(),
    };

    if !flags.remove(&flag) {
        return Err(Error::NoFlag(format!("{} {}", tablet, key)));
    }

    // Pure passthrough: base and view stay as lazy trees, no blob is
    // ever read.
    let base = meta::read_base_tree(repo, remote_name)?;
    let head = meta::read_head(repo, remote_name)?;
    let view = meta::read_view_tree(repo, remote_name)?;

    meta::write_state(
        repo,
        remote_name,
        &base,
        &flags,
        head.as_deref(),
        view.as_ref(),
        "rihla resolve",
    )
}

/// Mark every outstanding flag as resolved.
pub fn mark_all(repo: &Path, remote_name: &str) -> Result<()> {
    let base = meta::read_base_tree(repo, remote_name)?;
    let head = meta::read_head(repo, remote_name)?;
    let view = meta::read_view_tree(repo, remote_name)?;

    meta::write_state(
        repo,
        remote_name,
        &base,
        &meta::Flags::new(),
        head.as_deref(),
        view.as_ref(),
        "rihla resolve",
    )
}

/// Current values under `key` in the tablet. For the prose
/// pseudo-tablet the key is a filename and the file (conflict
/// markers included) is the value.
fn tablet_values(dataset: &Path, tablet: &str, key: &str) -> Result<Vec<String>> {
    if tablet == crate::prose::TABLET {
        let path = dataset.join(crate::prose::TABLET).join(key);

        return Ok(if path.is_file() {
            vec![std::fs::read_to_string(path)?]
        } else {
            vec![]
        });
    }

    let path = dataset.join(format!("{}.csv", tablet));

    if !path.exists() {
        return Ok(vec![]);
    }

    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_path(&path)?;

    let mut values = vec![];

    for record in reader.records() {
        let record = record?;

        if record.get(0) == Some(key) {
            values.push(record.get(1).unwrap_or_default().to_string());
        }
    }

    Ok(values)
}
