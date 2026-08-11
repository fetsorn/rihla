//! Repo and dataset layout resolution.
//!
//! The usual layout is `project/.git` + `project/csvs/_-_.csv`
//! (csvs-rs "nested"); a bare dataset has `.csvs.csv` at the repo
//! root. Git operations (refs/rihla) key off the repo root; csvs
//! operations key off the dataset dir. This module resolves both
//! from wherever rihla is invoked, including inside `project/csvs`.

use crate::{meta, Error, Result};
use std::path::{Path, PathBuf};

/// Resolve the git repo root from any directory inside the repo.
pub fn repo_root(dir: &Path) -> Result<PathBuf> {
    let out = meta::git(dir, &["rev-parse", "--show-toplevel"], None)?;

    Ok(PathBuf::from(out))
}

/// Resolve the dataset dir from the repo root, mirroring csvs-rs
/// open: `.csvs.csv` at the root (bare) or under `csvs/` (nested).
pub fn dataset_dir(repo: &Path) -> Result<PathBuf> {
    if repo.join(".csvs.csv").exists() {
        return Ok(repo.to_path_buf());
    }

    let nested = repo.join("csvs");

    if nested.join(".csvs.csv").exists() {
        return Ok(nested);
    }

    Err(Error::NoDataset(repo.display().to_string()))
}

/// Whether the dataset dir has uncommitted changes (modified or
/// untracked tablets). Only the dataset is inspected; the rest of
/// the repo may be dirty.
pub fn is_dirty(repo: &Path) -> Result<bool> {
    let dataset = dataset_dir(repo)?;
    let dataset_str = dataset.to_string_lossy().to_string();

    let status = meta::git(repo, &["status", "--porcelain", "--", &dataset_str], None)?;

    Ok(!status.is_empty())
}
