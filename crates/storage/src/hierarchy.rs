use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::error::Error;

/// A parent edge whose active revisions must remain acyclic.
#[derive(Debug, Clone)]
pub struct HierarchyParent {
    /// Taxonomy vocabulary type key.
    pub vocabulary: String,
    /// Schema field name holding the parent reference (typically `"parent"`).
    pub field: &'static str,
    /// Referenced parent term record identifier.
    pub target_id: String,
}

/// Error raised when a taxonomy parent assignment would introduce a cycle.
#[derive(Debug)]
pub struct HierarchyCycle;

impl std::fmt::Display for HierarchyCycle {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The parent would create a cycle in the vocabulary.")
    }
}

impl Error for HierarchyCycle {}

pub(crate) const ACTIVE_EDGES: &str = "
    SELECT r.id, r.data, p.data, s.data
    FROM records r
    LEFT JOIN record_revisions p ON p.record_id = r.id AND p.revision = r.published_revision
    LEFT JOIN record_revisions s ON s.record_id = r.id AND s.revision = r.scheduled_revision
        AND r.publish_at IS NOT NULL AND r.schedule_error IS NULL
    WHERE r.deleted_at IS NULL AND r.type = ";

pub(crate) fn add_edges(
    graph: &mut HashMap<String, Vec<String>>,
    id: String,
    snapshots: [Option<&str>; 3],
    field: &str,
) -> Result<(), serde_json::Error> {
    let mut parents = Vec::new();
    for snapshot in snapshots.into_iter().flatten() {
        let data: Value = serde_json::from_str(snapshot)?;
        if let Some(parent) = data.get(field).and_then(Value::as_str) {
            parents.push(parent.to_owned());
        }
    }
    graph.insert(id, parents);
    Ok(())
}

pub(crate) fn check_cycle(
    graph: &HashMap<String, Vec<String>>,
    source: &str,
    parent: &str,
) -> Result<(), HierarchyCycle> {
    let mut pending = vec![parent];
    let mut visited = HashSet::new();
    while let Some(node) = pending.pop() {
        if node == source {
            return Err(HierarchyCycle);
        }
        if visited.insert(node) {
            if let Some(parents) = graph.get(node) {
                pending.extend(parents.iter().map(String::as_str));
            }
        }
    }
    Ok(())
}

pub(crate) fn check_vocabulary(graph: &HashMap<String, Vec<String>>) -> Result<(), HierarchyCycle> {
    let mut incoming = HashMap::<&str, usize>::new();
    for (term, parents) in graph {
        incoming.entry(term).or_default();
        for parent in parents {
            *incoming.entry(parent).or_default() += 1;
        }
    }
    let mut pending: Vec<_> = incoming
        .iter()
        .filter_map(|(&term, &count)| (count == 0).then_some(term))
        .collect();
    let mut visited = 0;
    while let Some(term) = pending.pop() {
        visited += 1;
        if let Some(parents) = graph.get(term) {
            for parent in parents {
                if let Some(count) = incoming.get_mut(parent.as_str()) {
                    *count -= 1;
                    if *count == 0 {
                        pending.push(parent);
                    }
                }
            }
        }
    }
    if visited == incoming.len() {
        Ok(())
    } else {
        Err(HierarchyCycle)
    }
}
