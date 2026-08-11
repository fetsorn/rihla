//! End-to-end over real git repos and refs/rihla: the pedigree
//! round-trip that motivated rihla.
//!
//! cluster and shard are temp git repos seeded from rihla-test
//! fixtures. The shard pulls "ancestors of dad" from the cluster;
//! the cluster pulls the same scope back from the shard (added
//! --synced, since the shard was carved from it).

use rihla::{apply, layout, meta, pull, Remote, Result, Snapshot};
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

/// What the human does after seeding or editing: commit the dataset.
fn git_commit(dir: &Path, message: &str) {
    for args in [
        vec!["add", "-A"],
        vec!["commit", "-qm", message],
    ] {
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

fn ref_count(dir: &Path, name: &str) -> usize {
    let out = Command::new("git")
        .args(["rev-list", "--count", &format!("refs/rihla/{}", name)])
        .current_dir(dir)
        .output()
        .expect("git should be available");

    assert!(out.status.success());

    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

fn tablet(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap_or_default()
}

#[tokio::test]
async fn pedigree_round_trip() -> Result<()> {
    let queries = read_query("ancestors_of_dad");

    let cluster = temp_dir::TempDir::new()?;
    copy("cluster", cluster.path())?;
    git_init(cluster.path());
    git_commit(cluster.path(), "seed cluster");

    let shard = temp_dir::TempDir::new()?;
    copy("shard_empty", shard.path())?;
    git_init(shard.path());
    git_commit(shard.path(), "seed shard");

    // --- shard: remote add (cold base) + first pull seeds
    meta::add_remote(
        shard.path(),
        &Remote {
            name: "cluster".into(),
            url: cluster.path().to_string_lossy().into(),
            queries: queries.clone(),
        },
        &Snapshot::new(),
    )?;

    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;

    assert_eq!(report.added, 5, "dad's record + grandparents' birthdates");
    assert_eq!(report.removed, 0);
    assert!(report.flags.is_empty());
    assert_eq!(
        tablet(shard.path(), "person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1932-02-02\ngrandpa,1930-01-01\n"
    );
    assert_eq!(ref_count(shard.path(), "cluster"), 2, "remote add + pull");

    // the source commit synced from is recorded (input-side marker
    // for the future incremental engine)
    let cluster_head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(cluster.path())
        .output()
        .expect("git should be available");
    assert_eq!(
        meta::read_head(shard.path(), "cluster")?.as_deref(),
        Some(String::from_utf8_lossy(&cluster_head.stdout).trim()),
        "head of source at sync time"
    );

    git_commit(shard.path(), "pull ancestors of dad");

    // --- second pull is a no-op and does not advance the base
    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;

    assert_eq!((report.added, report.removed), (0, 0));
    assert_eq!(ref_count(shard.path(), "cluster"), 2, "base did not move");

    // --- shard corrects grandma's birthdate locally
    fs::write(
        shard.path().join("person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1934-02-02\ngrandpa,1930-01-01\n",
    )?;
    git_commit(shard.path(), "correct grandma's birthdate");

    // --- cluster adds the shard as a remote, --synced: base starts
    //     at Q(cluster), so overlap is not concurrent addition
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

    // --- backpull: the correction arrives as an edit, not a conflict
    let report = pull::pull(cluster.path(), "shard", false, rihla::Engine::Naive).await?;

    assert_eq!((report.added, report.removed), (1, 1), "1934 in, 1932 out");
    assert!(report.flags.is_empty(), "synced base prevents false flags");
    assert_eq!(
        tablet(cluster.path(), "person-birthdate.csv"),
        "cousin,1990-04-04\ndad,1960-01-01\ngrandma,1934-02-02\ngrandpa,1930-01-01\nuncle,1962-03-03\n",
        "correction applied, out-of-scope relatives untouched"
    );

    // --- echo: shard pulls the cluster again, its own edit comes
    //     back silently and only the base advances
    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;

    assert_eq!((report.added, report.removed), (0, 0));
    assert!(report.flags.is_empty());
    assert_eq!(ref_count(shard.path(), "cluster"), 3, "base caught up");

    // --- remote bookkeeping
    let remotes = meta::list_remotes(shard.path())?;
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].name, "cluster");

    assert!(matches!(
        meta::read_remote(shard.path(), "nonexistent"),
        Err(rihla::Error::NoRemote(_))
    ));

    Ok(())
}

/// A scheme url (here `file://`, standing in for any git transport)
/// is fetched into refs/rihla-source and materialized as a gitignored
/// `.rihla/<name>/` worktree, then merged like a local path. Proves:
/// the fetch+worktree seam, that the incremental engine survives it,
/// and that materialized remote data never leaks into the dataset.
#[tokio::test]
async fn scheme_url_pull_via_fetch_and_worktree() -> Result<()> {
    use rihla::Engine::Requery;

    let queries = read_query("ancestors_of_dad");

    let cluster = temp_dir::TempDir::new()?;
    copy("cluster", cluster.path())?;
    git_init(cluster.path());
    git_commit(cluster.path(), "seed cluster");

    let shard = temp_dir::TempDir::new()?;
    copy("shard_empty", shard.path())?;
    git_init(shard.path());
    git_commit(shard.path(), "seed shard");

    // the remote url carries a scheme: fetched, not read in place.
    let url = format!("file://{}", cluster.path().to_string_lossy());

    meta::add_remote(
        shard.path(),
        &Remote {
            name: "cluster".into(),
            url,
            queries: queries.clone(),
        },
        &Snapshot::new(),
    )?;

    // first pull: fetch cluster HEAD, stand up the worktree, merge.
    let report = pull::pull(shard.path(), "cluster", false, Requery).await?;
    assert_eq!((report.added, report.removed), (5, 0));
    assert_eq!(
        tablet(shard.path(), "person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1932-02-02\ngrandpa,1930-01-01\n"
    );

    // the materialization landed where the ADR says, and nowhere else.
    assert!(
        shard.path().join(".rihla/cluster/csvs/_-_.csv").exists()
            || shard.path().join(".rihla/cluster/_-_.csv").exists(),
        "remote is materialized under .rihla/<name>/"
    );
    assert!(
        Command::new("git")
            .args(["rev-parse", "-q", "--verify", "refs/rihla-source/cluster"])
            .current_dir(shard.path())
            .status()
            .unwrap()
            .success(),
        "source ref lives outside refs/rihla/ (no D/F clash, no list pollution)"
    );
    assert_eq!(meta::list_remotes(shard.path())?.len(), 1, "still one remote");

    // .rihla must be excluded: the human's own status never sees it.
    let status = Command::new("git")
        .args(["status", "--porcelain"])
        .current_dir(shard.path())
        .output()
        .unwrap();
    let status = String::from_utf8_lossy(&status.stdout);
    assert!(
        !status.contains(".rihla"),
        "materialized remote data must not appear in git status, got: {status:?}"
    );

    git_commit(shard.path(), "pull ancestors of dad");

    // cluster advances on its own HEAD; incremental pull resets the
    // worktree in place and requeries the touched keys.
    fs::write(
        cluster.path().join("person-birthdate.csv"),
        "cousin,1990-04-04\ndad,1960-01-01\ngrandma,1933-02-02\ngrandpa,1930-01-01\nuncle,1962-03-03\n",
    )?;
    git_commit(cluster.path(), "correct grandma");

    let report = pull::pull(shard.path(), "cluster", false, Requery).await?;
    assert_eq!((report.added, report.removed), (1, 1), "correction arrives");
    assert_eq!(
        tablet(shard.path(), "person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1933-02-02\ngrandpa,1930-01-01\n"
    );

    Ok(())
}

/// The requery engine over the full life of a shard, including the
/// transition that must never be lost: a deletion at the source.
/// Every step asserts the same outcomes the naive engine gives.
#[tokio::test]
async fn requery_round_trip_with_deletion() -> Result<()> {
    use rihla::Engine::Requery;

    let queries = read_query("ancestors_of_dad");

    let cluster = temp_dir::TempDir::new()?;
    copy("cluster", cluster.path())?;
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

    // pull#1: no head/view yet — requery falls back to full eval,
    // then records both markers
    let report = pull::pull(shard.path(), "cluster", false, Requery).await?;
    assert_eq!((report.added, report.removed), (5, 0));
    assert!(meta::read_head(shard.path(), "cluster")?.is_some());
    assert!(meta::read_view(shard.path(), "cluster")?.is_some());
    git_commit(shard.path(), "pull");

    // pull#2: no-op down the fast path (empty diff, view match)
    let report = pull::pull(shard.path(), "cluster", false, Requery).await?;
    assert_eq!((report.added, report.removed), (0, 0));

    // upstream edit: grandma corrected — arrives via requery
    fs::write(
        cluster.path().join("person-birthdate.csv"),
        "cousin,1990-04-04\ndad,1960-01-01\ngrandma,1933-02-02\ngrandpa,1930-01-01\nuncle,1962-03-03\n",
    )?;
    git_commit(cluster.path(), "correct grandma");

    let report = pull::pull(shard.path(), "cluster", false, Requery).await?;
    assert_eq!((report.added, report.removed), (1, 1));
    assert!(report.flags.is_empty());
    assert_eq!(
        tablet(shard.path(), "person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1933-02-02\ngrandpa,1930-01-01\n"
    );
    git_commit(shard.path(), "pull correction");

    // local edit: dad's birthdate — exercises mine's view-diff path,
    // the edit must survive a pull
    fs::write(
        shard.path().join("person-birthdate.csv"),
        "dad,1961-01-01\ngrandma,1933-02-02\ngrandpa,1930-01-01\n",
    )?;
    git_commit(shard.path(), "correct dad locally");

    let report = pull::pull(shard.path(), "cluster", false, Requery).await?;
    assert_eq!((report.added, report.removed), (0, 0));
    assert_eq!(
        tablet(shard.path(), "person-birthdate.csv"),
        "dad,1961-01-01\ngrandma,1933-02-02\ngrandpa,1930-01-01\n",
        "local edit survives a requery pull"
    );

    // THE deletion transition: source retracts grandpa's birthdate.
    // The diff's removed line must flag the key, the requery must
    // return his record without it, and the merge must remove it.
    fs::write(
        cluster.path().join("person-birthdate.csv"),
        "cousin,1990-04-04\ndad,1960-01-01\ngrandma,1933-02-02\nuncle,1962-03-03\n",
    )?;
    git_commit(cluster.path(), "retract grandpa's birthdate");

    let report = pull::pull(shard.path(), "cluster", false, Requery).await?;
    assert_eq!((report.added, report.removed), (0, 1), "deletion arrives");
    assert!(report.flags.is_empty());
    assert_eq!(
        tablet(shard.path(), "person-birthdate.csv"),
        "dad,1961-01-01\ngrandma,1933-02-02\n",
        "grandpa's birthdate removed, local edit still intact"
    );

    // parity: a naive pull right after sees nothing left to do
    git_commit(shard.path(), "pull deletion");
    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;
    assert_eq!((report.added, report.removed), (0, 0), "engines agree");

    Ok(())
}

/// Pull refuses to run over uncommitted dataset changes unless forced.
#[tokio::test]
async fn dirty_dataset_guards_pull() -> Result<()> {
    let queries = read_query("ancestors_of_dad");

    let cluster = temp_dir::TempDir::new()?;
    copy("cluster_edited", cluster.path())?;
    git_init(cluster.path());
    git_commit(cluster.path(), "seed cluster");

    let shard = temp_dir::TempDir::new()?;
    copy("shard", shard.path())?;
    git_init(shard.path());
    git_commit(shard.path(), "seed shard");

    let synced_base = apply::read_local(shard.path(), &queries).await?;

    meta::add_remote(
        shard.path(),
        &Remote {
            name: "cluster".into(),
            url: cluster.path().to_string_lossy().into(),
            queries: queries.clone(),
        },
        &synced_base,
    )?;

    // uncommitted local correction
    fs::write(
        shard.path().join("person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1934-02-02\ngrandpa,1930-01-01\n",
    )?;

    // guarded: refuse rather than merge over uncommitted work
    assert!(matches!(
        pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await,
        Err(rihla::Error::Dirty(_))
    ));

    // forced: proceeds, and merge semantics still protect the edit
    // (both corrections land as a flagged multi-value)
    let report = pull::pull(shard.path(), "cluster", true, rihla::Engine::Naive).await?;

    assert_eq!(report.flags.len(), 1);
    assert_eq!(
        tablet(shard.path(), "person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1933-02-02\ngrandma,1934-02-02\ngrandpa,1930-01-01\n",
        "forced pull merges, does not clobber"
    );

    Ok(())
}

/// Git-style conflict flow: merge lands both values, the human edits
/// the tablet with external tools, resolve only marks the flag done.
#[tokio::test]
async fn resolve_marks_after_external_edit() -> Result<()> {
    let queries = read_query("ancestors_of_dad");

    // the carve point: base = Q(cluster before either side edited)
    let carve = temp_dir::TempDir::new()?;
    copy("cluster", carve.path())?;
    let base = {
        let dir = carve.path().to_path_buf();
        rihla::query::eval(&dir, &queries).await?
    };

    // both sides corrected grandma's birthdate differently
    let cluster = temp_dir::TempDir::new()?;
    copy("cluster_edited", cluster.path())?;
    git_init(cluster.path());
    git_commit(cluster.path(), "seed cluster");

    let shard = temp_dir::TempDir::new()?;
    copy("shard_edited", shard.path())?;
    git_init(shard.path());
    git_commit(shard.path(), "seed shard");

    meta::add_remote(
        shard.path(),
        &Remote {
            name: "cluster".into(),
            url: cluster.path().to_string_lossy().into(),
            queries: queries.clone(),
        },
        &base,
    )?;

    // pull: both values land, flag recorded in refs/rihla
    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;
    assert_eq!(report.flags.len(), 1);
    assert_eq!(meta::read_flags(shard.path(), "cluster")?.len(), 1);

    git_commit(shard.path(), "pull with conflict");

    // flag survives a no-op pull
    pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;
    assert_eq!(meta::read_flags(shard.path(), "cluster")?.len(), 1);

    // list shows the group with both values, in tablet order
    let groups = rihla::resolve::list(shard.path(), "cluster")?;
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].values, vec!["1933-02-02", "1934-02-02"]);

    // the human picks a value with their own editor and commits
    fs::write(
        shard.path().join("person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1934-02-02\ngrandpa,1930-01-01\n",
    )?;
    git_commit(shard.path(), "resolve grandma's birthdate by hand");

    // mark resolved: flag cleared, values untouched
    rihla::resolve::mark(shard.path(), "cluster", "person-birthdate", "grandma")?;
    assert!(meta::read_flags(shard.path(), "cluster")?.is_empty());
    assert_eq!(
        tablet(shard.path(), "person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1934-02-02\ngrandpa,1930-01-01\n",
        "resolve does not edit the working tree"
    );

    // marking twice is an error, not a shrug
    assert!(matches!(
        rihla::resolve::mark(shard.path(), "cluster", "person-birthdate", "grandma"),
        Err(rihla::Error::NoFlag(_))
    ));

    Ok(())
}

/// The usual layout: `project/.git` + `project/csvs/_-_.csv`.
/// refs/rihla live at the repo root, tablets under csvs/.
#[tokio::test]
async fn nested_layout_round_trip() -> Result<()> {
    let queries = read_query("ancestors_of_dad");

    // bare cluster, nested shard
    let cluster = temp_dir::TempDir::new()?;
    copy("cluster", cluster.path())?;
    git_init(cluster.path());
    git_commit(cluster.path(), "seed cluster");

    let shard = temp_dir::TempDir::new()?;
    fs::create_dir(shard.path().join("csvs"))?;
    copy("shard_empty", &shard.path().join("csvs"))?;
    git_init(shard.path());
    git_commit(shard.path(), "seed shard");

    // root resolution works from inside project/csvs
    let root = layout::repo_root(&shard.path().join("csvs"))?;
    assert_eq!(root.canonicalize()?, shard.path().canonicalize()?);

    // dataset resolution finds the nested dir
    let dataset = layout::dataset_dir(shard.path())?;
    assert_eq!(dataset, shard.path().join("csvs"));

    meta::add_remote(
        shard.path(),
        &Remote {
            name: "cluster".into(),
            url: cluster.path().to_string_lossy().into(),
            queries: queries.clone(),
        },
        &Snapshot::new(),
    )?;

    let report = pull::pull(shard.path(), "cluster", false, rihla::Engine::Naive).await?;

    assert_eq!((report.added, report.removed), (5, 0));
    assert_eq!(
        tablet(shard.path(), "csvs/person-birthdate.csv"),
        "dad,1960-01-01\ngrandma,1932-02-02\ngrandpa,1930-01-01\n",
        "tablets land under csvs/, not the repo root"
    );
    assert!(
        !shard.path().join("person-birthdate.csv").exists(),
        "nothing written at the repo root"
    );

    Ok(())
}
