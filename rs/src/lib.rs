//! Filtered replication for csvs datasets.
//!
//! Semantics (see decisions/0001): a dataset state is a set of
//! `(tablet, key, value)` records; a remote is a url plus a fixed
//! query; `refs/rihla/<remote>` stores the base snapshot `B =
//! Q(source)` at last sync; pull is a total three-way set merge.

pub mod apply;
pub mod engine;
pub mod error;
pub mod layout;
pub mod merge;
pub mod meta;
pub mod progress;
pub mod prose;
pub mod pull;
pub mod query;
pub mod record;
pub mod requery;
pub mod resolve;
pub mod source;

pub use engine::Engine;
pub use error::{Error, Result};
pub use merge::{merge3, Flag};
pub use meta::Remote;
pub use record::{Line, Snapshot};
