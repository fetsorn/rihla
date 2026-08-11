//! Progress events, emitted as work happens.
//!
//! The `log`-crate pattern: a process-wide reporter facade, silent
//! until the binary installs one. The library never prints; tests
//! and programmatic callers stay quiet.
//!
//! Emission is observational — pull and the engines report what they
//! actually do. The naive engine streams eval counters for the whole
//! dataset; requery's fast path stays near-silent because it does
//! less work: a tablet that emits nothing is a tablet where nothing
//! happened. Line-streaming the merge *result* is deliberately not
//! an event: merge3 needs complete base/theirs/mine per tablet, and
//! forcing unchanged tablets to materialize just to stream them
//! would defeat the lazy snapshots.

use std::sync::OnceLock;

/// One observable step of a pull.
#[derive(Debug, Clone)]
pub enum Event {
    /// A named phase begins ("querying remote", "querying local", …).
    Phase(String),
    /// Query `query` of `queries` begins evaluation.
    Eval { query: usize, queries: usize },
    /// Running count of records matched by the current evaluation.
    Matched { count: usize },
    /// Tablet `index` of `total` is being decided by the merge loop.
    Tablet {
        name: String,
        index: usize,
        total: usize,
    },
    /// Work finished; transient counters can be cleared.
    Done,
}

type Reporter = Box<dyn Fn(Event) + Send + Sync>;

static REPORTER: OnceLock<Reporter> = OnceLock::new();

/// Install the process-wide reporter. First call wins; later calls
/// are ignored — right for a CLI that installs exactly one.
pub fn install<F: Fn(Event) + Send + Sync + 'static>(reporter: F) {
    let _ = REPORTER.set(Box::new(reporter));
}

/// Emit an event to the installed reporter, if any.
pub fn emit(event: Event) {
    if let Some(reporter) = REPORTER.get() {
        reporter(event);
    }
}
