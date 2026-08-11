//! Case-driven pull tests, csvs-test style: each case in
//! rihla-test/cases/pull.json names a cluster dataset, a shard
//! dataset, an optional base dataset (cluster at last sync), a
//! query, an expected shard dataset, and expected resolve flags.
//!
//! The harness drives the testable core directly — query::eval,
//! merge3, apply — bypassing refs/rihla plumbing (meta gets its own
//! tests once implemented).

use rihla::{apply, merge, query, Snapshot};
use rihla_test::{assert_dir, copy, read_query, read_testcase};
use serde::Deserialize;
use std::fs;

#[derive(Deserialize)]
struct FlagCase {
    tablet: String,
    key: String,
}

#[derive(Deserialize)]
struct PullCase {
    name: String,
    base: Option<String>,
    cluster: String,
    shard: String,
    query: String,
    expected: String,
    #[serde(default)]
    flags: Vec<FlagCase>,
}

#[tokio::test]
async fn pull_cases() -> Result<(), Box<dyn std::error::Error>> {
    for case in read_testcase::<PullCase>("pull") {
        println!("case: {}", case.name);

        let queries = read_query(&case.query);

        // theirs = Q(cluster now)
        let cluster_dir = temp_dir::TempDir::new()?;
        copy(&case.cluster, cluster_dir.path())?;
        let theirs = query::eval(cluster_dir.path(), &queries).await?;

        // base = Q(cluster at last sync); empty on first pull
        let base: Snapshot = match &case.base {
            None => Snapshot::new(),
            Some(name) => {
                let base_dir = temp_dir::TempDir::new()?;
                copy(name, base_dir.path())?;
                query::eval(base_dir.path(), &queries).await?
            }
        };

        // mine = the shard's current state within query scope
        let shard_dir = temp_dir::TempDir::new()?;
        copy(&case.shard, shard_dir.path())?;
        let mine = apply::read_local(shard_dir.path(), &queries).await?;

        let (result, flags) = merge::merge3(&base, &theirs, &mine);

        apply::write_local(shard_dir.path(), &mine, &result).await?;

        let expected_flags: Vec<(String, String)> = case
            .flags
            .iter()
            .map(|f| (f.tablet.clone(), f.key.clone()))
            .collect();
        let actual_flags: Vec<(String, String)> = flags
            .iter()
            .map(|f| (f.tablet.clone(), f.key.clone()))
            .collect();
        assert_eq!(actual_flags, expected_flags, "flags in case: {}", case.name);

        assert_dir!(&shard_dir, &case.expected);
    }

    Ok(())
}
