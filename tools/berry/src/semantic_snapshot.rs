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
    if bytes.len() % A11Y_REGION_LEN != 0 {
        return Err(BerryError::protocol(
            "semantic snapshot has a partial P0 record",
        ));
    }
    let count = bytes.len() / A11Y_REGION_LEN;
    let mut records = Vec::with_capacity(count);
    let mut regions = Vec::with_capacity(count);
    for (index, chunk) in bytes.chunks_exact(A11Y_REGION_LEN).enumerate() {
        let region = parse_a11y_region(chunk).ok_or_else(|| {
            BerryError::protocol(format!("invalid P0 region at record {}", index + 1))
        })?;
        let label = std::str::from_utf8(&region.label[..usize::from(region.label_len)])
            .map_err(|_| BerryError::protocol("invalid P0 label"))?;
        regions.push(json!({
            "node_id": region.node_id, "parent_id": region.parent_id,
            "x": region.x, "y": region.y, "w": region.w, "h": region.h,
            "role": region.role, "actions": region.actions, "state": region.state, "label": label,
        }));
        records.push(region);
    }
    let report = json!({
        "v": 1, "t": "semantic_snapshot", "schema": "berry.semantic-snapshot.v1",
        "source": "offline-file", "regions": regions,
    });
    if let Some(path) = expect {
        let expected = read_bounded(path, MAX_EXPECT, "semantic expectation")?;
        let expected: Value = serde_json::from_slice(&expected)
            .map_err(|_| BerryError::protocol("invalid semantic expectation JSON"))?;
        if expected != report {
            return Err(BerryError::protocol(
                "semantic snapshot differs from expectation",
            ));
        }
    }
    Ok((records, report))
}

pub fn run(path: &Path, expect: Option<&Path>, json_mode: bool) -> Result<()> {
    let (_, report) = load(path, expect)?;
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
