//! The evaluation engine seam: everything downstream (merge3, apply,
//! refs/rihla) is engine-agnostic by design. Engines must agree on
//! results; they differ only in cost. The rihla-test case suite is
//! the referee.
//!
//! - Naive: full recompute through csvs select. Correct, O(dataset).
//! - Requery: git-diff the input, requery only affected keys through
//!   csvs, patch base/view. Correct for flat queries, O(delta) csvs
//!   calls, falls back to Naive when unsure. No duplicated query
//!   semantics.
//! - Dbsp: incremental circuits (plan 0004); only warranted if
//!   queries grow joins/aggregates that don't partition by key.

use crate::record::{group_snapshot, TreeSnapshot};
use crate::{query, requery, Error, Result};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, clap::ValueEnum)]
pub enum Engine {
    /// Full recompute of Q per pull, via csvs select.
    #[default]
    Naive,
    /// Delta-driven: requery only keys the input diff touched.
    Requery,
    /// Incremental circuits (not implemented; plans/0004,
    /// tests/dbsp.rs).
    Dbsp,
}

impl Engine {
    /// `T = Q(source)` as a lazy tree, given the last synced base
    /// and the source commit it corresponded to. `local` is the repo
    /// whose object store resolves the base's blob oids.
    pub async fn theirs(
        &self,
        source: &Path,
        local: &Path,
        queries: &[serde_json::Value],
        base: &TreeSnapshot,
        old_head: Option<&str>,
    ) -> Result<TreeSnapshot> {
        match self {
            Engine::Naive => Ok(group_snapshot(&query::eval(source, queries).await?)),
            Engine::Requery => requery::theirs(source, local, queries, base, old_head).await,
            Engine::Dbsp => Err(Error::Unsupported(
                "dbsp engine is not implemented yet (plan 0004)".to_string(),
            )),
        }
    }

    /// `M = Q(local)` as a lazy tree, given the view written by the
    /// last pull.
    pub async fn mine(
        &self,
        local: &Path,
        queries: &[serde_json::Value],
        view: Option<&TreeSnapshot>,
    ) -> Result<TreeSnapshot> {
        match self {
            Engine::Naive => Ok(group_snapshot(&query::eval(local, queries).await?)),
            Engine::Requery => requery::mine(local, queries, view).await,
            Engine::Dbsp => Err(Error::Unsupported(
                "dbsp engine is not implemented yet (plan 0004)".to_string(),
            )),
        }
    }
}
