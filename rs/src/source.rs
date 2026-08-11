//! Resolve a remote's `url` into a local directory csvs can query.
//!
//! A local path is queried in place, exactly as before. A url with a
//! scheme (`://`) is fetched into `refs/rihla-source/<name>` and kept
//! materialized as a detached `git worktree` under `.rihla/<name>/`,
//! reset to the fetched tip. The worktree shares this repo's object
//! store, so the Requery engine can diff the source's history between
//! pulls, and nothing is re-cloned.
//!
//! `.rihla/` sits beside `csvs/`, is added to the repo-local
//! `info/exclude`, and is therefore never staged, never queried as
//! local state (`theirs` is pointed at it explicitly), and never
//! carried into a copy of the dataset.
//!
//! The source ref lives under `refs/rihla-source/`, not `refs/rihla/`:
//! `refs/rihla/<name>` is already a commit ref, so a child ref would
//! be a git D/F conflict, and `list_remotes` scans `refs/rihla/`.

use crate::meta::{self, Remote};
use crate::Result;
use std::path::{Path, PathBuf};

/// A url names a git remote when it carries a scheme; otherwise it is
/// a filesystem path read in place. Dumb and total: no stat-probing.
fn is_remote_url(url: &str) -> bool {
    url.contains("://")
}

fn source_ref(name: &str) -> String {
    format!("refs/rihla-source/{name}")
}

/// The directory to query as `theirs`: the remote's materialized
/// worktree for a scheme url, or the url itself for a local path.
pub fn resolve(local: &Path, remote: &Remote) -> Result<PathBuf> {
    if !is_remote_url(&remote.url) {
        return Ok(PathBuf::from(&remote.url));
    }

    fetch_worktree(local, &remote.name, &remote.url)
}

/// Fetch the remote's HEAD into `refs/rihla-source/<name>` and reset
/// the `.rihla/<name>/` worktree to it. Returns the worktree path.
fn fetch_worktree(local: &Path, name: &str, url: &str) -> Result<PathBuf> {
    let srcref = source_ref(name);

    // Bring the remote tip (and its ancestors) into our object store.
    meta::git(local, &["fetch", "--force", url, &format!("HEAD:{srcref}")], None)?;

    ensure_excluded(local)?;

    let rihla_dir = local.join(".rihla");
    std::fs::create_dir_all(&rihla_dir)?;

    let worktree = rihla_dir.join(name);
    let worktree_str = worktree.to_string_lossy().to_string();

    // A worktree keeps a `.git` file pointing back at the main repo.
    if worktree.join(".git").exists() {
        // Move the existing worktree to the freshly fetched tip.
        meta::git(&worktree, &["reset", "--hard", &srcref], None)?;
    } else {
        // Clear any stale registration (dir deleted out from under us)
        // before adding a detached worktree at the source ref.
        meta::git(local, &["worktree", "prune"], None)?;
        meta::git(
            local,
            &["worktree", "add", "--detach", "--force", &worktree_str, &srcref],
            None,
        )?;
    }

    Ok(worktree)
}

/// Add `.rihla/` to the repo-local `info/exclude` once, so the human's
/// own `git add -A` never stages materialized remote data. Uses the
/// common git dir, so it is correct even when `local` is itself a
/// linked worktree.
fn ensure_excluded(local: &Path) -> Result<()> {
    let common = meta::git(local, &["rev-parse", "--git-common-dir"], None)?;

    let common_dir = if Path::new(&common).is_absolute() {
        PathBuf::from(common)
    } else {
        local.join(common)
    };

    let info = common_dir.join("info");
    std::fs::create_dir_all(&info)?;

    let exclude = info.join("exclude");
    let entry = ".rihla/";

    let current = std::fs::read_to_string(&exclude).unwrap_or_default();

    if current.lines().any(|line| line.trim() == entry) {
        return Ok(());
    }

    let mut next = current;

    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }

    next.push_str(entry);
    next.push('\n');

    std::fs::write(&exclude, next)?;

    Ok(())
}
