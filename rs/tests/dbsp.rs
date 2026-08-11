//! Acceptance tests for the DBSP/DD milestone (plan 0004). Red
//! today by design — run with `cargo test --test dbsp -- --ignored`
//! to see exactly what the current stack cannot do. Remove the
//! `#[ignore]`s when the incremental engine lands.
//!
//! Two distinct gaps, one test each:
//!
//! 1. Semantic: flat-query enumeration cannot follow data-driven
//!    scope. "Ancestors of dad" is a transitive closure; when the
//!    data grows the ancestry, the enumerated queries go stale.
//!    DD's `iterate` computes the closure from the data.
//!
//! 2. Cost: full recompute makes delta-pull time grow with dataset
//!    size. Incremental evaluation makes it grow with delta size.

use rihla::{apply, merge, meta, pull, query, Remote, Snapshot};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
use rihla_test::{assert_dir, copy, read_query, read_testcase};
use serde::Deserialize;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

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

/// The cluster discovers greatgrandpa: the father edge arrives as a
/// leaf of grandpa (case 3 of pull.json already covers that), but
/// greatgrandpa's own birthdate never enters the shard, because no
/// flat query matches ^greatgrandpa$. The shard silently stops being
/// "ancestors of dad". A recursive query extends scope with the data.
#[tokio::test]
#[ignore = "red: needs recursive queries (DD iterate / transitive closure)"]
async fn ancestors_scope_extends_with_data() -> Result<()> {
    for case in read_testcase::<PullCase>("recursive") {
        println!("case: {}", case.name);

        let queries = read_query(&case.query);

        let cluster_dir = temp_dir::TempDir::new()?;
        copy(&case.cluster, cluster_dir.path())?;
        let theirs = query::eval(cluster_dir.path(), &queries).await?;

        let base: Snapshot = match &case.base {
            None => Snapshot::new(),
            Some(name) => {
                let base_dir = temp_dir::TempDir::new()?;
                copy(name, base_dir.path())?;
                query::eval(base_dir.path(), &queries).await?
            }
        };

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

/// Write a synthetic pedigree: a chain p0 <- p1 <- ... <- pN with
/// one birthdate each.
fn synth_dataset(dir: &Path, n: usize) -> std::io::Result<()> {
    fs::write(dir.join(".csvs.csv"), "csvs,0.0.4\n")?;
    fs::write(dir.join("_-_.csv"), "person,father\nperson,birthdate\n")?;

    let mut father = String::new();
    let mut birthdate = String::new();

    for i in 0..n {
        if i + 1 < n {
            father.push_str(&format!("p{:06},p{:06}\n", i, i + 1));
        }
        birthdate.push_str(&format!("p{:06},{}\n", i, 1900 + (i % 100)));
    }

    fs::write(dir.join("person-father.csv"), father)?;
    fs::write(dir.join("person-birthdate.csv"), birthdate)?;

    Ok(())
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "h")
        .env("GIT_AUTHOR_EMAIL", "h@l")
        .env("GIT_COMMITTER_NAME", "h")
        .env("GIT_COMMITTER_EMAIL", "h@l")
        .status()
        .expect("git should be available");

    assert!(status.success());
}

/// Seconds for a one-line delta pull against a dataset of n persons.
async fn delta_pull_seconds(n: usize, engine: rihla::Engine) -> Result<f64> {
    let queries = vec![serde_json::json!({ "_": "person", "person": "^p" })];

    let cluster = temp_dir::TempDir::new()?;
    synth_dataset(cluster.path(), n)?;
    git(cluster.path(), &["init", "-q"]);
    git(cluster.path(), &["add", "-A"]);
    git(cluster.path(), &["commit", "-qm", "seed"]);

    // shard starts in sync: same data, base = Q(shard)
    let shard = temp_dir::TempDir::new()?;
    synth_dataset(shard.path(), n)?;
    git(shard.path(), &["init", "-q"]);
    git(shard.path(), &["add", "-A"]);
    git(shard.path(), &["commit", "-qm", "seed"]);

    let base = apply::read_local(shard.path(), &queries).await?;

    meta::add_remote(
        shard.path(),
        &Remote {
            name: "cluster".into(),
            url: cluster.path().to_string_lossy().into(),
            queries: queries.clone(),
        },
        &base,
    )?;

    // untimed no-op pull records the input-side markers (source
    // head, local view) that delta engines resume from
    pull::pull(shard.path(), "cluster", false, engine).await?;

    // one line changes upstream
    let birthdate = fs::read_to_string(cluster.path().join("person-birthdate.csv"))?;
    let birthdate = birthdate.replacen(",1900\n", ",1899\n", 1);
    fs::write(cluster.path().join("person-birthdate.csv"), birthdate)?;
    git(cluster.path(), &["add", "-A"]);
    git(cluster.path(), &["commit", "-qm", "edit"]);

    let start = Instant::now();

    let report = pull::pull(shard.path(), "cluster", false, engine).await?;

    let elapsed = start.elapsed().as_secs_f64();

    assert_eq!((report.added, report.removed), (1, 1));

    Ok(elapsed)
}

/// A one-line delta should cost O(delta), not O(dataset): quadruple
/// the dataset, delta-pull time should stay roughly flat.
async fn assert_flat(engine: rihla::Engine) -> Result<()> {
    // warm up allocators, caches
    let _ = delta_pull_seconds(50, engine).await?;

    let small = delta_pull_seconds(400, engine).await?;
    let large = delta_pull_seconds(1600, engine).await?;

    println!(
        "delta pull ({engine:?}): n=400 {small:.3}s, n=1600 {large:.3}s, ratio {:.1}x",
        large / small
    );

    assert!(
        large < small * 2.0,
        "4x dataset made a one-line pull {:.1}x slower ({:.3}s -> {:.3}s): cost follows the dataset, not the delta",
        large / small,
        small,
        large
    );

    Ok(())
}

/// Requery: delta-driven over lazy tree snapshots. History of this
/// number (n=400→1600, one-line delta):
///   naive                 7.2s → 151.8s  (21.1x)
///   requery, flat json    0.118 → 0.687  ( 5.8x)
///   + alternation batch   0.121 → 0.559  ( 4.6x)
///   + tablet skipping     0.15  → 0.45   ( 3.0x)  [debug CLI]
/// Decomposition (2026-07-06): no-op pull = 0.01s flat — rihla's
/// state machinery is O(changed) now. The entire residual is ONE
/// csvs base-anchored select per pull (0.4s debug / 0.10s release at
/// n=1600), which scans. The last unlock is csvs-side: sorted-tablet
/// bisection / hexastore. Nothing left to fix in rihla.
#[tokio::test]
#[ignore = "red: residual is one csvs select per pull (scan); unlock = csvs sorted-tablet bisection, rihla side is flat"]
async fn delta_pull_cost_stays_flat_requery() -> Result<()> {
    assert_flat(rihla::Engine::Requery).await
}

/// Naive: full recompute, red by design — the gap the delta engines
/// close. Run with --ignored to see the measured ratio.
#[tokio::test]
#[ignore = "red: naive engine recomputes Q per pull; cost follows the dataset"]
async fn delta_pull_cost_stays_flat_naive() -> Result<()> {
    assert_flat(rihla::Engine::Naive).await
}
