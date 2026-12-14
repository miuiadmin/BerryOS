//! Offline P0 bytes only: this command has no session or device access.

use crate::bounded_file::read as read_bounded;
use crate::error::{BerryError, Result};
use berry_ui::sem::{parse_a11y_region, A11yRegion, A11Y_REGION_LEN};
use serde_json::{json, Value};
use std::path::Path;

pub const MAX_INPUT: usize = 64 * 1024;

// Encoded JSON is larger than the wire data; cap it independently before parsing.
const MAX_EXPECT: usize = 1024 * 1024;

/// Keep the decoded records that produced the checked report; never reopen the input.
pub(crate) fn load(path: &Path, expect: Option<&Path>) -> Result<(Vec<A11yRegion>, Value)> {
    let bytes = read_bounded(path, MAX_INPUT, "semantic snapshot")?;
    let (records, report) = decode(&bytes)?;
    if let Some(path) = expect {
        check(&report, &expectation(path)?)?;
    }
    Ok((records, report))
}

fn decode(bytes: &[u8]) -> Result<(Vec<A11yRegion>, Value)> {
    let records = decode_records(bytes)?;
    let mut regions = Vec::with_capacity(records.len());
    for region in &records {
        regions.push(region_json(region)?);
    }
    let report = json!({
        "v": 1, "t": "semantic_snapshot", "schema": "berry.semantic-snapshot.v1",
        "source": "offline-file", "regions": regions,
    });
    Ok((records, report))
}

pub(crate) fn decode_records(bytes: &[u8]) -> Result<Vec<A11yRegion>> {
    if bytes.len() % A11Y_REGION_LEN != 0 {
        return Err(BerryError::protocol(
            "semantic snapshot has a partial P0 record",
        ));
    }
    let count = bytes.len() / A11Y_REGION_LEN;
    let mut records = Vec::with_capacity(count);
    for (index, chunk) in bytes.chunks_exact(A11Y_REGION_LEN).enumerate() {
        let region = parse_a11y_region(chunk).ok_or_else(|| {
            BerryError::protocol(format!("invalid P0 region at record {}", index + 1))
        })?;
        records.push(region);
    }
    Ok(records)
}

pub(crate) fn region_json(region: &A11yRegion) -> Result<Value> {
    let label = std::str::from_utf8(&region.label[..usize::from(region.label_len)])
        .map_err(|_| BerryError::protocol("invalid P0 label"))?;
    Ok(json!({
        "node_id": region.node_id, "parent_id": region.parent_id,
        "x": region.x, "y": region.y, "w": region.w, "h": region.h,
        "role": region.role, "actions": region.actions, "state": region.state, "label": label,
    }))
}

pub(crate) fn expectation(path: &Path) -> Result<Value> {
    let bytes = read_bounded(path, MAX_EXPECT, "semantic expectation")?;
    serde_json::from_slice(&bytes)
        .map_err(|_| BerryError::protocol("invalid semantic expectation JSON"))
}

fn check(report: &Value, expected: &Value) -> Result<()> {
    if report != expected {
        return Err(BerryError::protocol(
            "semantic snapshot differs from expectation",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub enum Projection {
    Snapshot,
    Tree { whole_tree: bool },
}

/// Host-only capture envelope: positive LE u64 presentation number + raw P0.
/// The number travels with the data, so renaming or copying a frame cannot
/// create another sample. This checks ordering, not capture authenticity.
fn check_frame(
    path: &Path,
    previous: u64,
    expected: &Value,
    projection: Projection,
) -> Result<u64> {
    let bytes = read_bounded(path, 8 + MAX_INPUT, "semantic frame")?;
    let (header, payload) = bytes
        .split_first_chunk::<8>()
        .ok_or_else(|| BerryError::protocol("missing frame number"))?;
    let id = u64::from_le_bytes(*header);
    if id <= previous {
        return Err(BerryError::protocol(
            "expected strictly increasing positive frame numbers",
        ));
    }
    if previous != 0 && previous.checked_add(1) != Some(id) {
        return Err(BerryError::protocol("gap in presentation frame sequence"));
    }
    if payload.is_empty() {
        return Err(BerryError::protocol("empty semantic frame"));
    }
    match projection {
        Projection::Snapshot => check(&decode(payload)?.1, expected)?,
        Projection::Tree { whole_tree } => {
            let report = crate::semantic_tree::decode(payload, whole_tree)?;
            crate::semantic_tree::check(&report, expected)?;
        }
    }
    Ok(id)
}

pub fn stable(frames: &[std::path::PathBuf], expect: &Path, json_mode: bool) -> Result<()> {
    stable_with_projection(frames, expect, Projection::Snapshot, json_mode)
}

pub fn stable_with_projection(
    frames: &[std::path::PathBuf],
    expect: &Path,
    projection: Projection,
    json_mode: bool,
) -> Result<()> {
    if !(2..=32).contains(&frames.len()) {
        return Err(BerryError::protocol("expected 2 to 32 semantic frames"));
    }
    let expected = expectation(expect)?;
    let mut previous = 0;
    let mut ids = Vec::with_capacity(frames.len());
    for (index, path) in frames.iter().enumerate() {
        previous = check_frame(path, previous, &expected, projection).map_err(|mut e| {
            e.message = format!("sample {}: {}", index + 1, e.message);
            e
        })?;
        ids.push(previous);
    }
    let report = json!({
        "v": 1, "t": "semantic_stable", "schema": "berry.semantic-stable.v1",
        "source": "offline-file", "status": "stable", "frame_ids": ids,
        "frames": frames.len(), "guest_confirmed": false,
    });
    print_report(report, json_mode)
}

pub fn run(path: &Path, expect: Option<&Path>, json_mode: bool) -> Result<()> {
    let (_, report) = load(path, expect)?;
    print_report(report, json_mode)
}

pub(crate) fn print_report(report: Value, json_mode: bool) -> Result<()> {
    println!(
        "{}",
        if json_mode {
            report.to_string()
        } else {
            serde_json::to_string_pretty(&report)?
        }
    );
    Ok(())
}
