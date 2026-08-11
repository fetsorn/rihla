//! End-to-end prose replication: `@/` blobs travel with the records
//! that mention them, merge three-way, and conflict into markers.
//!
//! Same pedigree fixtures as e2e.rs, with prose files layered on
//! top: grandpa has an untagged and a ru description (in scope),
//! uncle has one too (out of scope on the shard's query).

use rihla::{apply, meta, pull, resolve, Remote, Result, Snapshot};
use rihla_test::{copy, read_query};
use std::fs;
use std::path::Path;
use std::process::Command;

fn git_init(dir: &Path) {
    let status = Command::new("git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .expect("git should be available");

    assert!(status.success());
}

fn git_commit(dir: &Path, message: &str) {
    for args in [vec!["add", "-A"], vec!["commit", "-qm", message]] {
        let status = Command::new("git")
            .args(&args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "human")
            .env("GIT_AUTHOR_EMAIL", "human@localhost")
            .env("GIT_COMMITTER_NAME", "human")
            .env("GIT_COMMITTER_EMAIL", "human@localhost")
            .status()
            .expect("git should be available");

        assert!(status.success(), "git {:?} failed", args);
    }
}

fn write_prose(dataset: &Path, name: &str, content: &str) {
    fs::create_dir_all(dataset.join("@")).unwrap();
    fs::write(dataset.join("@").join(name), content).unwrap();
}

fn prose(dataset: &Path, name: &str) -> Option<String> {
    fs::read_to_string(dataset.join("@").join(name)).ok()
}

#[tokio::test]
async fn prose_round_trip() -> Result<()> {
    let queries = read_query("ancestors_of_dad");

    let cluster = temp_dir::TempDir::new()?;
    copy("cluster", cluster.path())?;
    write_prose(cluster.path(), "grandpa", "war stories\n");
    write_prose(cluster.path(), "grandpa.ru", "истории\n");
    write_prose(cluster.path(), "uncle", "out of scope\n");
    git_init(cluster.path());
    git_commit(cluster.path(), "seed cluster with prose");

    let shard = temp_dir::TempDir::new()?;
    copy("shard_empty", shard.path())?;
    git_init(shard.path());
    git_commit(shard.path(), "seed shard");

    meta::add_remote(
        shard.path(),
        &Remote {
            name: "cluster".into(),
            url: cluster.path().to_string_lossy().into(),
            queries: queries.clone(),
        },
        &Snapshot::new(),
    )?;

    // --- first pull: records + in-scope prose arrive, uncle's stays
    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;

    assert_eq!(report.added, 7, "5 tablet lines + 2 grandpa blobs");
    assert!(report.flags.is_empty());
    assert_eq!(prose(shard.path(), "grandpa").as_deref(), Some("war stories\n"));
    assert_eq!(prose(shard.path(), "grandpa.ru").as_deref(), Some("истории\n"));
    assert_eq!(prose(shard.path(), "uncle"), None, "out of scope");

    git_commit(shard.path(), "pull ancestors of dad");

    // --- second pull is still a no-op with prose in the base
    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;

    assert_eq!((report.added, report.removed), (0, 0));

    // --- shard revises grandpa's story and describes dad
    write_prose(shard.path(), "grandpa", "war stories, revised\n");
    write_prose(shard.path(), "dad", "my father\n");
    git_commit(shard.path(), "revise grandpa, describe dad");

    // --- cluster backpulls (--synced base carved from itself)
    let synced_base = apply::read_local(cluster.path(), &queries).await?;

    meta::add_remote(
        cluster.path(),
        &Remote {
            name: "shard".into(),
            url: shard.path().to_string_lossy().into(),
            queries: queries.clone(),
        },
        &synced_base,
    )?;

    let report = pull::pull(cluster.path(), "shard", false, rihla::Engine::Naive).await?;

    assert!(report.flags.is_empty(), "an edit, not a conflict");
    assert_eq!(
        prose(cluster.path(), "grandpa").as_deref(),
        Some("war stories, revised\n"),
        "shard's revision lands as an edit"
    );
    assert_eq!(prose(cluster.path(), "dad").as_deref(), Some("my father\n"));
    assert_eq!(
        prose(cluster.path(), "uncle").as_deref(),
        Some("out of scope\n"),
        "out-of-scope prose untouched by pull"
    );

    git_commit(cluster.path(), "backpull shard's prose");

    // --- their deletion removes untouched prose
    fs::remove_file(cluster.path().join("@").join("grandpa.ru"))?;
    git_commit(cluster.path(), "retract the ru description");

    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;

    assert_eq!(report.removed, 1, "the ru blob");
    assert_eq!(prose(shard.path(), "grandpa.ru"), None, "deletion round-trips");
    assert_eq!(
        prose(shard.path(), "dad").as_deref(),
        Some("my father\n"),
        "echo of my own blob is not a removal"
    );

    Ok(())
}

#[tokio::test]
async fn prose_conflict_flags_and_resolves() -> Result<()> {
    let queries = read_query("ancestors_of_dad");

    let cluster = temp_dir::TempDir::new()?;
    copy("cluster", cluster.path())?;
    write_prose(cluster.path(), "grandpa", "original\n");
    git_init(cluster.path());
    git_commit(cluster.path(), "seed cluster");

    let shard = temp_dir::TempDir::new()?;
    copy("shard_empty", shard.path())?;
    git_init(shard.path());
    git_commit(shard.path(), "seed shard");

    meta::add_remote(
        shard.path(),
        &Remote {
            name: "cluster".into(),
            url: cluster.path().to_string_lossy().into(),
            queries: queries.clone(),
        },
        &Snapshot::new(),
    )?;

    pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;
    git_commit(shard.path(), "pull");

    // --- both sides replace the same blob
    write_prose(cluster.path(), "grandpa", "their story\n");
    git_commit(cluster.path(), "cluster edit");
    write_prose(shard.path(), "grandpa", "my story\n");
    git_commit(shard.path(), "shard edit");

    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;

    assert_eq!(report.flags.len(), 1);
    assert_eq!(report.flags[0].tablet, "@");
    assert_eq!(report.flags[0].key, "grandpa");
    assert_eq!(
        prose(shard.path(), "grandpa").as_deref(),
        Some("<<<<<<<\nmy story\n=======\ntheir story\n>>>>>>>\n"),
        "the file is the conflict surface"
    );

    // --- the human fixes the file, then marks the flag resolved
    let groups = resolve::list(shard.path(), "cluster")?;

    assert_eq!(groups.len(), 1);
    assert!(groups[0].values[0].contains("======="));

    write_prose(shard.path(), "grandpa", "our story\n");
    git_commit(shard.path(), "resolve grandpa's story");

    resolve::mark(shard.path(), "cluster", "@", "grandpa")?;

    assert!(resolve::list(shard.path(), "cluster")?.is_empty());

    Ok(())
}
