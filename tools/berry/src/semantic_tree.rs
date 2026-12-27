//! Offline P0 records projected as a deterministic semantic forest. This
//! command has no session or device access, like `semantic-snapshot`.
//!
//! P0 `parent_id` is the raw BerryUI tree parent, and a parent container may
//! carry no semantic record of its own: such external parent references are
//! kept as-is, never resolved into fabricated parent nodes. `parent_id: 0`
//! is a root, and a snapshot may legitimately contain several roots plus
//! records whose parents live outside the input.

use crate::bounded_file::read as read_bounded;
use crate::error::{BerryError, Result};
use crate::semantic_snapshot::{decode_records, expectation, print_report, region_json, MAX_INPUT};
use berry_ui::sem::A11yRegion;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

pub fn run(path: &Path, whole_tree: bool, expect: Option<&Path>, json_mode: bool) -> Result<()> {
    let bytes = read_bounded(path, MAX_INPUT, "semantic tree")?;
    let report = decode(&bytes, whole_tree)?;
    if let Some(path) = expect {
        check(&report, &expectation(path)?)?;
    }
    print_report(report, json_mode)
}

pub(crate) fn check(report: &Value, expected: &Value) -> Result<()> {
    if report != expected {
        return Err(BerryError::protocol(
            "semantic tree differs from expectation",
        ));
    }
    Ok(())
}

pub(crate) fn decode(bytes: &[u8], whole_tree: bool) -> Result<Value> {
    project(&decode_records(bytes)?, whole_tree)
}

/// Flat, bounded, iterative projection: no recursion while walking parents,
/// no nested tree JSON in the report (nodes carry `children` id lists).
pub(crate) fn project(records: &[A11yRegion], whole_tree: bool) -> Result<Value> {
    let mut index = HashMap::with_capacity(records.len());
    for (position, record) in records.iter().enumerate() {
        if index.insert(record.node_id, position).is_some() {
            return Err(BerryError::protocol(format!(
                "duplicate P0 node {}",
                record.node_id
            )));
        }
    }
    let mut children: Vec<Vec<u32>> = vec![Vec::new(); records.len()];
    let mut roots = Vec::new();
    let mut missing = Vec::new();
    let mut seen_missing = HashSet::new();
    for record in records {
        if record.parent_id == 0 {
            roots.push(record.node_id);
        } else if let Some(&parent) = index.get(&record.parent_id) {
            children[parent].push(record.node_id);
        } else if whole_tree {
            return Err(BerryError::protocol(format!(
                "semantic tree is missing parent {} of node {}",
                record.parent_id, record.node_id
            )));
        } else if seen_missing.insert(record.parent_id) {
            // First-appearance order, deduplicated; no invented parent node.
            missing.push(record.parent_id);
        }
    }
    // Cycle check by iterated parent walks: each record is visited once, so
    // the whole projection stays bounded for the full 64 KiB input.
    let mut state = vec![0u8; records.len()]; // 0 new, 1 on the current walk, 2 settled
    let mut walk = Vec::new();
    for start in 0..records.len() {
        if state[start] != 0 {
            continue;
        }
        let mut current = start;
        loop {
            if state[current] == 1 {
                return Err(BerryError::protocol(format!(
                    "semantic tree has a parent cycle at node {}",
                    records[current].node_id
                )));
            }
            if state[current] == 2 {
                break; // merges into settled, proven-acyclic ground
            }
            state[current] = 1;
            walk.push(current);
            let parent = records[current].parent_id;
            if parent == 0 {
                break;
            }
            match index.get(&parent) {
                Some(&next) => current = next,
                None => break, // external parent ends this walk
            }
        }
        for &visited in &walk {
            state[visited] = 2;
        }
        walk.clear();
    }
    let mode = if whole_tree { "whole-tree" } else { "partial" };
    let mut nodes = Vec::with_capacity(records.len());
    for (record, node_children) in records.iter().zip(children) {
        let mut node = region_json(record)?;
        node["children"] = json!(node_children);
        nodes.push(node);
    }
    let mut report = json!({
        "v": 1, "t": "semantic_tree", "schema": "berry.semantic-tree.v1",
        "source": "offline-file", "mode": mode,
        "roots": roots, "missing_parents": missing,
    });
    report["nodes"] = Value::Array(nodes);
    Ok(report)
}
