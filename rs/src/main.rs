//! rihla is how lines arrive
//! rihla is how lines argue
//! rihla is how lines agree

use clap::{Parser, Subcommand};
use rihla::{meta, pull, Result};
use std::path::PathBuf;

#[derive(Parser)]
#[command(name = "rihla", version, about = "Filtered replication for csvs datasets")]
struct Cli {
    /// Path to the local dataset (a git repo with a csvs directory).
    #[arg(short = 'C', long, default_value = ".")]
    dir: PathBuf,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Prepare refs/rihla in an existing git+csvs repo.
    Init,
    /// Manage filtered remotes.
    Remote {
        #[command(subcommand)]
        command: RemoteCommand,
    },
    /// Pull filtered changes from a remote: total three-way merge.
    /// Defaults to the only remote when just one is configured.
    Pull {
        remote: Option<String>,
        /// Pull even if the dataset dir has uncommitted changes.
        #[arg(long)]
        force: bool,
        /// Query evaluation engine. Engines are interchangeable in
        /// results; they differ in cost (naive = full recompute).
        #[arg(long, value_enum, default_value_t)]
        engine: rihla::Engine,
    },
    /// List flagged (tablet, key) groups, or mark them resolved.
    /// Edit the tablet with your own tools first (like fixing git
    /// conflict markers), then: rihla resolve <tablet> <key>.
    Resolve {
        tablet: Option<String>,
        key: Option<String>,
        /// Which remote's flags (defaults to the only remote).
        #[arg(short, long)]
        remote: Option<String>,
        /// Mark every outstanding flag as resolved.
        #[arg(long)]
        all: bool,
    },
    /// Remotes, base sizes, outstanding flags, dataset dirtiness.
    Status,
}

#[derive(Subcommand)]
enum RemoteCommand {
    /// rihla remote add bob <url> -q query.json
    Add {
        name: String,
        url: String,
        /// Path to a JSON file with a flat SON query (object) or an
        /// array of them, ORed together.
        #[arg(short, long)]
        query: PathBuf,
        /// Start the base at Q(local): the remote and this dataset
        /// are already in sync (one was just carved from the other).
        /// Without this, overlapping data reads as concurrent
        /// additions on first pull.
        #[arg(long)]
        synced: bool,
    },
    List,
}

/// `rihla pull` without a name works when exactly one remote is
/// configured; otherwise ask for a name.
fn resolve_remote_name(root: &std::path::Path, name: Option<String>) -> Result<String> {
    if let Some(name) = name {
        return Ok(name);
    }

    let remotes = meta::list_remotes(root)?;

    match remotes.len() {
        1 => Ok(remotes[0].name.clone()),
        0 => Err(rihla::Error::NoRemote(
            "(none configured, use: rihla remote add)".to_string(),
        )),
        _ => Err(rihla::Error::Git(format!(
            "several remotes, specify one: {}",
            remotes
                .iter()
                .map(|r| r.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

/// Report progress on stderr: in-place `\r` counters on a tty,
/// throttled plain lines when piped.
fn install_progress() {
    use rihla::progress::Event;
    use std::io::IsTerminal;

    let tty = std::io::stderr().is_terminal();

    rihla::progress::install(move |event| match event {
        Event::Phase(name) => {
            if tty { eprint!("\r\x1b[K"); }
            eprintln!("{name}");
        }
        Event::Eval { query, queries } if queries > 1 => {
            if tty { eprint!("\r\x1b[K"); }
            eprintln!("query {query}/{queries}");
        }
        Event::Matched { count } if tty => eprint!("\r{count} records\x1b[K"),
        Event::Matched { count } if count % 1000 == 0 => eprintln!("{count} records"),
        Event::Tablet { name, index, total } if tty => {
            eprint!("\rmerging {index}/{total} {name}\x1b[K");
        }
        Event::Tablet { name, index, total } => eprintln!("merging {index}/{total} {name}"),
        Event::Done if tty => eprint!("\r\x1b[K"),
        _ => {}
    });
}

#[tokio::main]
async fn main() {
    install_progress();

    if let Err(e) = run().await {
        eprintln!("rihla: {e}");
        std::process::exit(1);
    }
}

async fn run() -> Result<()> {
    let cli = Cli::parse();

    // Everything keys off the repo root: works when invoked from the
    // root, from inside project/csvs, or any other subdirectory.
    let root = rihla::layout::repo_root(&cli.dir)?;

    match cli.command {
        Command::Init => {
            let dataset = rihla::layout::dataset_dir(&root)?;

            println!(
                "ok: repo {} + dataset {}, remotes go under refs/rihla",
                root.display(),
                dataset.display()
            );
            Ok(())
        }
        Command::Remote { command } => match command {
            RemoteCommand::Add {
                name,
                url,
                query,
                synced,
            } => {
                let text = std::fs::read_to_string(query)?;
                let queries = rihla::query::parse_queries(&text)?;

                let base = if synced {
                    rihla::apply::read_local(&root, &queries).await?
                } else {
                    rihla::Snapshot::new()
                };

                meta::add_remote(&root, &meta::Remote { name, url, queries }, &base)
            }
            RemoteCommand::List => {
                for remote in meta::list_remotes(&root)? {
                    println!(
                        "{}\t{}\t{}",
                        remote.name,
                        remote.url,
                        serde_json::to_string(&remote.queries)?
                    );
                }
                Ok(())
            }
        },
        Command::Pull {
            remote,
            force,
            engine,
        } => {
            let remote = resolve_remote_name(&root, remote)?;

            let report = pull::pull(&root, &remote, force, engine).await?;
            println!("+{} -{}", report.added, report.removed);
            for flag in &report.flags {
                println!("resolve: {} {}", flag.tablet, flag.key);
            }
            Ok(())
        }
        Command::Resolve {
            tablet,
            key,
            remote,
            all,
        } => {
            let remote = resolve_remote_name(&root, remote)?;

            if all {
                rihla::resolve::mark_all(&root, &remote)?;
                return Ok(());
            }

            match (tablet, key) {
                (Some(tablet), Some(key)) => rihla::resolve::mark(&root, &remote, &tablet, &key),
                (None, None) => {
                    let groups = rihla::resolve::list(&root, &remote)?;

                    if groups.is_empty() {
                        println!("nothing to resolve");
                    }

                    for group in groups {
                        println!(
                            "{} {}: {}",
                            group.flag.tablet,
                            group.flag.key,
                            group.values.join(" | ")
                        );
                    }

                    Ok(())
                }
                _ => Err(rihla::Error::NoFlag(
                    "specify both tablet and key: rihla resolve <tablet> <key>".to_string(),
                )),
            }
        }
        Command::Status => {
            let dataset = rihla::layout::dataset_dir(&root)?;

            println!(
                "repo {} dataset {}{}",
                root.display(),
                dataset.display(),
                if rihla::layout::is_dirty(&root)? {
                    " (dirty)"
                } else {
                    ""
                }
            );

            for remote in meta::list_remotes(&root)? {
                let base = meta::read_base(&root, &remote.name)?;
                let flags = meta::read_flags(&root, &remote.name)?;

                println!(
                    "remote {} {} — base {} lines, {} unresolved",
                    remote.name,
                    remote.url,
                    base.len(),
                    flags.len()
                );

                for flag in &flags {
                    println!("  resolve: {} {}", flag.tablet, flag.key);
                }
            }

            Ok(())
        }
    }
}
