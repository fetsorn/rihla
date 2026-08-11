//! Fixtures for rihla: filtered replication over csvs datasets.
//!
//! Mirrors csvs-test: JSON cases in `cases/` reference dataset
//! directories in `datasets/` and query files in `queries/`. Cases
//! are language-neutral; consumed by rihla-rs and rihla-js.
//!
//! The pedigree fixture family:
//!
//! ```text
//! greatgrandpa (cluster_added only)
//!   └─ grandpa ─┬─ grandma
//!        ┌──────┴──────┐
//!       dad          uncle ── cousin
//! ```
//!
//! The shard query is "ancestors of dad" enumerated as flat SON
//! queries (dad, grandpa, grandma). `mom` in shard_with_mom and
//! uncle/cousin in the cluster are out of scope on their sides.

extern crate include_dir;
extern crate serde_json;
extern crate temp_dir;
use include_dir::{include_dir, Dir};
use serde_json::Value;
use std::fs;
use std::io::prelude::*;
use std::path::Path;

pub static CASES_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/cases");
pub static QUERIES_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/queries");
pub static DATASETS_DIR: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/datasets");

/// Read a query file: an array of flat SON queries, ORed together.
pub fn read_query(loadname: &str) -> Vec<Value> {
    let filename = format!("{}.json", loadname);

    let file = QUERIES_DIR
        .get_file(filename)
        .expect("should be a json file");

    serde_json::from_reader(file.contents()).expect("file should be proper JSON")
}

pub fn read_testcase<R: serde::de::DeserializeOwned>(loadname: &str) -> Vec<R> {
    let filename = format!("{}.json", loadname);

    let file = CASES_DIR.get_file(filename).expect("should be a json file");

    serde_json::from_reader(file.contents()).expect("file should be proper JSON")
}

pub fn copy(loadname: &str, temp_path: &Path) -> Result<(), std::io::Error> {
    let dataset = DATASETS_DIR.get_dir(loadname).unwrap();

    copy_dir_recursive(dataset, temp_path, loadname)
}

fn copy_dir_recursive(dir: &Dir<'_>, temp_path: &Path, prefix: &str) -> Result<(), std::io::Error> {
    for file_entry in dir.files() {
        let relative = file_entry
            .path()
            .strip_prefix(prefix)
            .unwrap_or(file_entry.path());

        let dest = temp_path.join(relative);

        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }

        let mut file = fs::File::create(&dest)?;

        file.write_all(file_entry.contents())?;
    }

    for subdir in dir.dirs() {
        copy_dir_recursive(subdir, temp_path, prefix)?;
    }

    Ok(())
}

#[macro_export]
macro_rules! assert_dir {
    ($temp_path:expr, $expected_path:expr) => {
        let check_path = temp_dir::TempDir::new()?;

        copy($expected_path, check_path.path())?;

        if dir_diff::is_different($temp_path.path(), check_path.path())? {
            for file_entry in fs::read_dir($temp_path.path())? {
                let file_entry = file_entry?;

                let file_type = file_entry.file_type()?;

                if file_type.is_dir() {
                } else {
                    let received = fs::read_to_string(file_entry.path())?;

                    let expected =
                        fs::read_to_string(check_path.path().join(file_entry.file_name()))?;

                    assert_eq!(received, expected);
                }
            }
        }

        assert!(!dir_diff::is_different(
            $temp_path.path(),
            check_path.path()
        )?);
    };
}
