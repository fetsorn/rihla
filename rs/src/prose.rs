//! The prose store as a pseudo-tablet.
//!
//! csvs keeps large text descriptions in
//! `{dataset}/@/{encoded_value}[.lang]` — a parallel layer, never
//! indexed in tablets (see the csvs spec). rihla replicates it by
//! riding the existing machinery: each prose file whose value
//! appears in a snapshot's lines becomes a pair
//! `(filename, content)` under the pseudo-tablet `@`. The name
//! cannot collide: data tablets are always `{trunk}-{branch}`, and
//! `@` has no hyphen.
//!
//! From there everything is uniform. merge3 gives prose the same
//! three-way semantics as tablet lines: remove wins over untouched,
//! concurrent edits of one filename yield two pairs and a flag. The
//! base stores prose as an `@.csv` blob (multiline contents are
//! RFC 4180-quoted), oid-skippable like any tablet. The one seam
//! that branches is apply: a tablet is one file of many lines, the
//! prose store is many files of one content, and a file cannot hold
//! two contents — a flagged filename gets git-style conflict markers
//! as its resolve surface.

use crate::record::{Line, Pairs, Snapshot};
use crate::Result;
use csvs::ProseAddress;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// The pseudo-tablet name for the prose store; also the directory
/// name csvs gives it.
pub const TABLET: &str = "@";

/// Collect prose for every value that appears in the snapshot's
/// lines — keys and values both address blobs — as lines under the
/// pseudo-tablet.
///
/// One directory scan: a file is in scope when its filename prefix
/// up to the first dot equals the encoded form of an in-scope value.
/// The split is unambiguous because csvs percent-encodes dots, so
/// the first dot always starts the language tag.
pub fn collect(dataset: &Path, snapshot: &mut Snapshot) -> Result<()> {
    let prose_dir = dataset.join(TABLET);

    if !prose_dir.is_dir() {
        return Ok(());
    }

    let store = ProseAddress::default();

    // Encoded forms of in-scope values: the filename prefixes to keep.
    let mut scope: BTreeSet<String> = BTreeSet::new();

    for line in snapshot.iter() {
        for value in [&line.key, &line.value] {
            // An empty value never addresses a blob; its "path" would
            // be the prose dir itself.
            if value.is_empty() {
                continue;
            }

            if let Some(name) = store.path(dataset, value, None).file_name() {
                scope.insert(name.to_string_lossy().to_string());
            }
        }
    }

    let mut lines = Vec::new();

    for entry in std::fs::read_dir(&prose_dir)? {
        let entry = entry?;

        if !entry.file_type()?.is_file() {
            continue;
        }

        let name = entry.file_name();
        let name = name.to_string_lossy();

        let prefix = name.split('.').next().unwrap_or(&name);

        if !scope.contains(prefix) {
            continue;
        }

        let content = std::fs::read_to_string(entry.path())?;

        lines.push(Line::new(TABLET, &name, &content));
    }

    snapshot.extend(lines);

    Ok(())
}

/// A prose pair's key must stay a plain filename inside the prose
/// dir. Keys normally come from our own directory scan, but the base
/// travels through git and the remote is not ours — refuse anything
/// that could escape.
fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
}

/// Apply one merge result to the prose dir: write `result − current`,
/// remove filenames whose pairs all disappeared, and never touch
/// files outside `current ∪ result` — out-of-scope, shard-private
/// prose stays put, mirroring write_tablet's out-of-scope lines.
///
/// A filename with several contents after merge is a concurrent
/// edit: the file gets git-style conflict markers, and its flag
/// (`@`, filename) points the human here.
pub fn write(dataset: &Path, current: &Pairs, result: &Pairs) -> Result<()> {
    let prose_dir = dataset.join(TABLET);

    let mut files: BTreeMap<&String, Vec<&String>> = BTreeMap::new();

    for (name, content) in result {
        files.entry(name).or_default().push(content);
    }

    for (name, _) in current {
        if !is_safe_name(name) || files.contains_key(name) {
            continue;
        }

        let path = prose_dir.join(name);

        if path.exists() {
            std::fs::remove_file(path)?;
        }
    }

    for (name, contents) in files {
        if !is_safe_name(name) {
            continue;
        }

        let content = match contents.as_slice() {
            [one] => {
                // Unchanged blob: leave the file alone.
                if current.contains(&(name.clone(), (*one).clone())) {
                    continue;
                }

                (*one).clone()
            }
            many => conflict_markers(many),
        };

        std::fs::create_dir_all(&prose_dir)?;
        std::fs::write(prose_dir.join(name), content)?;
    }

    Ok(())
}

/// Both contents, marked — deterministic because pairs arrive
/// sorted. The resolve surface for concurrently edited prose.
fn conflict_markers(contents: &[&String]) -> String {
    let mut out = String::from("<<<<<<<\n");

    for (index, content) in contents.iter().enumerate() {
        if index > 0 {
            out.push_str("=======\n");
        }

        out.push_str(content);

        if !content.ends_with('\n') {
            out.push('\n');
        }
    }

    out.push_str(">>>>>>>\n");

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::record::Line;

    #[test]
    fn collect_keeps_scope_and_skips_the_rest() -> Result<()> {
        let tmp = temp_dir::TempDir::new()?;
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("@"))?;
        std::fs::write(dir.join("@").join("grandpa"), "war stories")?;
        std::fs::write(dir.join("@").join("grandpa.ru"), "истории")?;
        std::fs::write(dir.join("@").join("uncle"), "out of scope")?;

        let mut snapshot = Snapshot::new();
        snapshot.insert(Line::new("person-birthdate", "grandpa", "1930-01-01"));

        collect(dir, &mut snapshot)?;

        let prose: Vec<_> = snapshot.iter().filter(|l| l.tablet == TABLET).collect();

        assert_eq!(prose.len(), 2, "untagged + ru, no uncle");
        assert!(prose.iter().any(|l| l.key == "grandpa" && l.value == "war stories"));
        assert!(prose.iter().any(|l| l.key == "grandpa.ru"));

        Ok(())
    }

    #[test]
    fn write_applies_diff_and_leaves_out_of_scope() -> Result<()> {
        let tmp = temp_dir::TempDir::new()?;
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("@"))?;
        std::fs::write(dir.join("@").join("gone"), "old")?;
        std::fs::write(dir.join("@").join("private"), "mine alone")?;

        let current: Pairs = [("gone".to_string(), "old".to_string())].into();
        let result: Pairs = [("fresh".to_string(), "new".to_string())].into();

        write(dir, &current, &result)?;

        assert!(!dir.join("@").join("gone").exists(), "their deletion lands");
        assert_eq!(std::fs::read_to_string(dir.join("@").join("fresh"))?, "new");
        assert_eq!(
            std::fs::read_to_string(dir.join("@").join("private"))?,
            "mine alone",
            "out-of-scope prose untouched"
        );

        Ok(())
    }

    #[test]
    fn concurrent_contents_get_markers() -> Result<()> {
        let tmp = temp_dir::TempDir::new()?;
        let dir = tmp.path();

        let current = Pairs::new();
        let result: Pairs = [
            ("grandpa".to_string(), "their story".to_string()),
            ("grandpa".to_string(), "my story".to_string()),
        ]
        .into();

        write(dir, &current, &result)?;

        let content = std::fs::read_to_string(dir.join("@").join("grandpa"))?;

        assert_eq!(
            content,
            "<<<<<<<\nmy story\n=======\ntheir story\n>>>>>>>\n"
        );

        Ok(())
    }

    #[test]
    fn unsafe_names_never_leave_the_store() -> Result<()> {
        let tmp = temp_dir::TempDir::new()?;
        let dir = tmp.path();

        let result: Pairs = [("../escape".to_string(), "pwned".to_string())].into();

        write(dir, &Pairs::new(), &result)?;

        assert!(!dir.join("escape").exists());
        assert!(!dir.join("@").join("..").join("escape").exists());

        Ok(())
    }
}
