//! Remote metadata under `refs/rihla/<name>`.
//!
//! What the operator used to keep in mind for `panrec -i <url> -q
//! <query> -o .`: the url and the query, plus the base snapshot `B =
//! Q(source)` from the last sync.
//!
//! Layout: `refs/rihla/<name>` points to a commit whose tree holds
//! `remote.json` (url, query), `base.json` (the snapshot), and
//! `flags.json` (outstanding resolve flags). Each state advance is a
//! child commit: the history of csvs changes, not git commits.
//! Invisible in the working tree, travels with the repo.
//!
//! v0 shells out to the `git` binary; replace with gitoxide later.

use crate::merge::Flag;
use crate::record::{group_snapshot, Line, Pairs, Snapshot, TabletState, TreeSnapshot};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::Path;
use std::process::{Command, Stdio};

/// Outstanding resolve flags, deduped and ordered.
pub type Flags = BTreeSet<Flag>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Remote {
    pub name: String,
    pub url: String,
    /// An array of flat SON queries, ORed together.
    pub queries: Vec<serde_json::Value>,
}

fn refname(name: &str) -> String {
    format!("refs/rihla/{}", name)
}

/// Run git in `repo`, feeding `stdin` if given; return trimmed stdout.
pub(crate) fn git(repo: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<String> {
    let mut child = Command::new("git")
        .args(args)
        .current_dir(repo)
        // rihla commits under its own ident so repos without
        // user.name/user.email configured still work.
        .env("GIT_AUTHOR_NAME", "rihla")
        .env("GIT_AUTHOR_EMAIL", "rihla@localhost")
        .env("GIT_COMMITTER_NAME", "rihla")
        .env("GIT_COMMITTER_EMAIL", "rihla@localhost")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::Git(format!("failed to run git: {e}")))?;

    if let Some(bytes) = stdin {
        use std::io::Write;

        child
            .stdin
            .as_mut()
            .expect("stdin was piped")
            .write_all(bytes)?;
    }

    let output = child
        .wait_with_output()
        .map_err(|e| Error::Git(format!("git did not finish: {e}")))?;

    if !output.status.success() {
        return Err(Error::Git(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn ref_exists(repo: &Path, name: &str) -> bool {
    git(repo, &["rev-parse", "-q", "--verify", &refname(name)], None).is_ok()
}

fn hash_object(repo: &Path, content: &[u8]) -> Result<String> {
    git(repo, &["hash-object", "-w", "--stdin"], Some(content))
}

/// Serialize pairs as sorted CSV — byte-identical to working
/// tablets, so git's content addressing dedupes them against the
/// human's own commits and across pulls.
fn pairs_to_csv(pairs: &Pairs) -> Result<Vec<u8>> {
    let mut buf = Vec::new();

    {
        let mut writer = csv::WriterBuilder::new()
            .has_headers(false)
            .from_writer(&mut buf);

        for (key, value) in pairs {
            writer
                .write_record([key.as_str(), value.as_str()])
                .map_err(std::io::Error::other)?;
        }

        writer.flush()?;
    }

    Ok(buf)
}

/// Parse CSV content into pairs.
pub fn csv_to_pairs(content: &str) -> Result<Pairs> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(content.as_bytes());

    let mut pairs = Pairs::new();

    for record in reader.records() {
        let record = record.map_err(std::io::Error::other)?;

        pairs.insert((
            record.get(0).unwrap_or_default().to_string(),
            record.get(1).unwrap_or_default().to_string(),
        ));
    }

    Ok(pairs)
}

/// Materialize a tablet state into pairs: parse the blob, or clone
/// the lines already in memory. Absent tablets are empty.
pub fn materialize(repo: &Path, state: Option<&TabletState>) -> Result<Pairs> {
    match state {
        None => Ok(Pairs::new()),
        Some(TabletState::Lines(pairs)) => Ok(pairs.clone()),
        Some(TabletState::Oid(oid)) => {
            let content = git(repo, &["cat-file", "-p", oid], None)?;

            csv_to_pairs(&content)
        }
    }
}

/// Write a tree snapshot as a dataset-shaped git tree: unchanged
/// tablets reuse their blob oid without touching the content; only
/// materialized tablets are serialized and hashed. Empty tablets are
/// omitted.
fn snapshot_tree(repo: &Path, tree: &TreeSnapshot) -> Result<String> {
    let mut listing = String::new();

    for (tablet, state) in tree {
        let oid = match state {
            TabletState::Oid(oid) => oid.clone(),
            TabletState::Lines(pairs) => {
                if pairs.is_empty() {
                    continue;
                }

                hash_object(repo, &pairs_to_csv(pairs)?)?
            }
        };

        listing.push_str(&format!("100644 blob {}\t{}.csv\n", oid, tablet));
    }

    git(repo, &["mktree"], Some(listing.as_bytes()))
}

/// Read a dataset-shaped tree as a lazy snapshot: one ls-tree call,
/// no blob reads. Materialize per tablet on demand.
fn tree_lazy(repo: &Path, spec: &str) -> Result<TreeSnapshot> {
    let out = git(repo, &["ls-tree", spec], None)?;

    let mut tree = TreeSnapshot::new();

    for entry in out.lines() {
        // <mode> SP <type> SP <oid> TAB <name>
        let Some((mode_type_oid, name)) = entry.split_once('\t') else {
            continue;
        };

        let Some(oid) = mode_type_oid.split_whitespace().nth(2) else {
            continue;
        };

        let Some(tablet) = name.strip_suffix(".csv") else {
            continue;
        };

        tree.insert(tablet.to_string(), TabletState::Oid(oid.to_string()));
    }

    Ok(tree)
}

/// Materialize a whole lazy snapshot into flat lines.
pub fn flatten(repo: &Path, tree: &TreeSnapshot) -> Result<Snapshot> {
    let mut snap = Snapshot::new();

    for (tablet, state) in tree {
        for (key, value) in materialize(repo, Some(state))? {
            snap.insert(Line::new(tablet, &key, &value));
        }
    }

    Ok(snap)
}

/// Write remote.json + base.json + flags.json as a commit on
/// refs/rihla/<name>.
fn commit_meta(
    repo: &Path,
    remote: &Remote,
    base: &TreeSnapshot,
    flags: &Flags,
    head: Option<&str>,
    view: Option<&TreeSnapshot>,
    message: &str,
) -> Result<()> {
    let remote_blob = hash_object(repo, &serde_json::to_vec_pretty(remote)?)?;
    let flags_blob = hash_object(repo, &serde_json::to_vec_pretty(flags)?)?;
    let base_tree = snapshot_tree(repo, base)?;

    // Entries must be pre-sorted for mktree (directories sort as
    // name + "/"): base/ < flags.json < head < remote.json < view/.
    let mut listing = format!(
        "040000 tree {}\tbase\n100644 blob {}\tflags.json\n",
        base_tree, flags_blob
    );

    // The source commit last synced from, when the source is a git
    // repo. The incremental engine diffs source tablets from here;
    // base/ only remembers the output side.
    if let Some(head) = head {
        let head_blob = hash_object(repo, head.as_bytes())?;

        listing.push_str(&format!("100644 blob {}\thead\n", head_blob));
    }

    listing.push_str(&format!("100644 blob {}\tremote.json\n", remote_blob));

    // The last written local view Q(local): the mine-side reference
    // for the requery engine, as base/ is the theirs-side one.
    if let Some(view) = view {
        let view_tree = snapshot_tree(repo, view)?;

        listing.push_str(&format!("040000 tree {}\tview\n", view_tree));
    }

    let tree = git(repo, &["mktree"], Some(listing.as_bytes()))?;

    let parent = git(
        repo,
        &["rev-parse", "-q", "--verify", &refname(&remote.name)],
        None,
    )
    .ok();

    let commit = match &parent {
        None => git(repo, &["commit-tree", &tree, "-m", message], None)?,
        Some(parent) => git(
            repo,
            &["commit-tree", &tree, "-p", parent, "-m", message],
            None,
        )?,
    };

    git(repo, &["update-ref", &refname(&remote.name), &commit], None)?;

    Ok(())
}

/// Create `refs/rihla/<name>`. `base` is empty for a cold add; pass
/// `Q(local)` when the remote is already in sync (e.g. the shard was
/// just carved from this dataset, or vice versa) so overlapping data
/// doesn't read as concurrent additions on first pull.
pub fn add_remote(repo: &Path, remote: &Remote, base: &Snapshot) -> Result<()> {
    if ref_exists(repo, &remote.name) {
        return Err(Error::Git(format!(
            "remote {:?} already exists under refs/rihla",
            remote.name
        )));
    }

    commit_meta(
        repo,
        remote,
        &group_snapshot(base),
        &Flags::new(),
        None,
        None,
        "rihla remote add",
    )
}

/// List remotes under `refs/rihla/`.
pub fn list_remotes(repo: &Path) -> Result<Vec<Remote>> {
    let out = git(
        repo,
        &["for-each-ref", "--format=%(refname)", "refs/rihla/"],
        None,
    )?;

    out.lines()
        .filter_map(|line| line.strip_prefix("refs/rihla/"))
        .map(|name| read_remote(repo, name))
        .collect()
}

/// Read the remote config from `refs/rihla/<name>`.
pub fn read_remote(repo: &Path, name: &str) -> Result<Remote> {
    if !ref_exists(repo, name) {
        return Err(Error::NoRemote(name.to_string()));
    }

    let spec = format!("{}:remote.json", refname(name));
    let text = git(repo, &["cat-file", "-p", &spec], None)?;

    Ok(serde_json::from_str(&text)?)
}

/// Read a dataset-shaped subtree (base or view) from refs/rihla,
/// falling back to a legacy monolithic .json blob.
fn read_subtree(repo: &Path, name: &str, entry: &str) -> Result<Option<TreeSnapshot>> {
    let tree_spec = format!("{}:{}", refname(name), entry);

    if git(repo, &["cat-file", "-t", &tree_spec], None)
        .map(|t| t == "tree")
        .unwrap_or(false)
    {
        return Ok(Some(tree_lazy(repo, &tree_spec)?));
    }

    let json_spec = format!("{}:{}.json", refname(name), entry);

    match git(repo, &["cat-file", "-p", &json_spec], None) {
        Ok(text) => {
            let snap: Snapshot = serde_json::from_str(&text)?;
            Ok(Some(group_snapshot(&snap)))
        }
        Err(_) => Ok(None),
    }
}

/// Read the base as a lazy tree snapshot from `refs/rihla/<name>`.
pub fn read_base_tree(repo: &Path, name: &str) -> Result<TreeSnapshot> {
    if !ref_exists(repo, name) {
        return Err(Error::NoRemote(name.to_string()));
    }

    read_subtree(repo, name, "base")?
        .ok_or_else(|| Error::Git(format!("no base in refs/rihla/{name}")))
}

/// The base as flat lines (materializes everything).
pub fn read_base(repo: &Path, name: &str) -> Result<Snapshot> {
    flatten(repo, &read_base_tree(repo, name)?)
}

/// Read outstanding resolve flags from `refs/rihla/<name>`.
pub fn read_flags(repo: &Path, name: &str) -> Result<Flags> {
    if !ref_exists(repo, name) {
        return Err(Error::NoRemote(name.to_string()));
    }

    let spec = format!("{}:flags.json", refname(name));

    // Refs written before flags existed have no flags.json.
    match git(repo, &["cat-file", "-p", &spec], None) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(_) => Ok(Flags::new()),
    }
}

/// The source commit last synced from, if recorded.
pub fn read_head(repo: &Path, name: &str) -> Result<Option<String>> {
    if !ref_exists(repo, name) {
        return Err(Error::NoRemote(name.to_string()));
    }

    let spec = format!("{}:head", refname(name));

    Ok(git(repo, &["cat-file", "-p", &spec], None).ok())
}

/// The view as a lazy tree snapshot, if recorded.
pub fn read_view_tree(repo: &Path, name: &str) -> Result<Option<TreeSnapshot>> {
    if !ref_exists(repo, name) {
        return Err(Error::NoRemote(name.to_string()));
    }

    read_subtree(repo, name, "view")
}

/// The view as flat lines (materializes everything).
pub fn read_view(repo: &Path, name: &str) -> Result<Option<Snapshot>> {
    match read_view_tree(repo, name)? {
        None => Ok(None),
        Some(tree) => Ok(Some(flatten(repo, &tree)?)),
    }
}

/// Advance the state after a pull or resolve: base snapshot (B := T),
/// outstanding flags, the source head this state corresponds to, and
/// the local view that was written. Tablets left as Oid states are
/// reused without serialization or hashing.
pub fn write_state(
    repo: &Path,
    name: &str,
    base: &TreeSnapshot,
    flags: &Flags,
    head: Option<&str>,
    view: Option<&TreeSnapshot>,
    message: &str,
) -> Result<()> {
    let remote = read_remote(repo, name)?;

    commit_meta(repo, &remote, base, flags, head, view, message)
}

/// HEAD of the repo at `dir`, if it is a git repo with commits.
pub fn head_of(dir: &Path) -> Option<String> {
    git(dir, &["rev-parse", "HEAD"], None).ok()
}
