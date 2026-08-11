//! Evaluate a remote's query against a csvs dataset, yielding a
//! snapshot: `T = Q(source)`.
//!
//! v0 is a full recompute per pull (DBSP later, same semantics):
//! run each flat query through csvs, then decompose the resulting
//! entries into `(tablet, key, value)` lines.

use crate::progress::{self, Event};
use crate::record::{Line, Snapshot};
use crate::{Error, Result};
use csvs::{Dataset, Entry};
use futures_util::{pin_mut, StreamExt};
use std::path::Path;

/// Parse the text of a query file: a single flat SON query (object)
/// or an array of them. A bare object reads as a one-query array.
pub fn parse_queries(text: &str) -> Result<Vec<serde_json::Value>> {
    let value: serde_json::Value = serde_json::from_str(text)?;

    match value {
        serde_json::Value::Array(queries) => Ok(queries),
        object @ serde_json::Value::Object(_) => Ok(vec![object]),
        other => Err(Error::Unsupported(format!(
            "query must be a JSON object or an array of objects, got: {other}"
        ))),
    }
}

/// Run the queries against the dataset at `dir`, flatten matched
/// entries into lines, union the results. Matched records stream out
/// of csvs one by one; a progress counter ticks as they land.
pub async fn eval(dir: &Path, queries: &[serde_json::Value]) -> Result<Snapshot> {
    let dataset = Dataset::open(&dir.to_path_buf()).await?.with_schema().await?;

    let mut snapshot = Snapshot::new();

    for (index, query) in queries.iter().enumerate() {
        let entry = Entry::try_from(query)?;

        progress::emit(Event::Eval {
            query: index + 1,
            queries: queries.len(),
        });

        // select handles both base-value-only queries (option scan +
        // build) and leaf-constrained queries (query planning).
        let stream = dataset.clone().select_record_stream(vec![entry], false);

        pin_mut!(stream);

        let mut count = 0;

        while let Some(matched) = stream.next().await {
            count += 1;
            progress::emit(Event::Matched { count });

            flatten_into(&matched?, &mut snapshot);
        }
    }

    // Prose rides along: blobs for the values the lines mention
    // become pairs under the pseudo-tablet `@`.
    crate::prose::collect(&crate::layout::dataset_dir(dir)?, &mut snapshot)?;

    Ok(snapshot)
}

/// Decompose an entry into tablet lines: each leaf value `v` under
/// base value `k` is a line `({base}-{leaf}, k, v)`. Recurses into
/// nested subrecords; the set dedupes overlap between query results.
fn flatten_into(entry: &Entry, out: &mut Snapshot) {
    let Some(key) = &entry.base_value else {
        return;
    };

    for (leaf, items) in &entry.leaves {
        let tablet = format!("{}-{}", entry.base, leaf);

        for item in items {
            if let Some(value) = &item.base_value {
                out.insert(Line::new(&tablet, key, value));
            }

            flatten_into(item, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::parse_queries;

    #[test]
    fn array_of_queries() {
        let queries = parse_queries(r#"[{ "_": "name" }, { "_": "event" }]"#).unwrap();

        assert_eq!(queries.len(), 2);
    }

    #[test]
    fn bare_object_reads_as_one_query_array() {
        let queries = parse_queries(r#"{ "_": "name", "name": "john" }"#).unwrap();

        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0]["_"], "name");
    }

    #[test]
    fn scalar_is_rejected() {
        assert!(parse_queries(r#""john""#).is_err());
    }
}
