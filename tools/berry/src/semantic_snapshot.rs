//! Offline P0 bytes only: this command has no session or device access.

use berry::error::{BerryError, Result};
use berry_ui::sem::{parse_a11y_region, A11Y_REGION_LEN};
use serde_json::json;
use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

pub(crate) const MAX_INPUT: usize = 64 * 1024;

// Encoded JSON is larger than the wire data; cap it independently before parsing.
const MAX_EXPECT: usize = 1024 * 1024;

fn read_bounded(path: &Path, bound: usize, kind: &str) -> Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Err(BerryError::device(format!(
            "{kind} input must be a regular file"
        )));
    }
    let too_large = || BerryError::protocol(format!("{kind} exceeds {bound} bytes"));
    if meta.len() > bound as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take((bound + 1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > bound {
        return Err(too_large());
    }
    Ok(bytes)
}

pub fn run(path: &Path, expect: Option<&Path>, json_mode: bool) -> Result<()> {
    let bytes = read_bounded(path, MAX_INPUT, "semantic snapshot")?;
    if bytes.len() % A11Y_REGION_LEN != 0 {
        return Err(BerryError::protocol(
            "semantic snapshot has a partial P0 record",
        ));
    }
    let mut regions = Vec::with_capacity(bytes.len() / A11Y_REGION_LEN);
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
    }
    let report = json!({
        "v": 1, "t": "semantic_snapshot", "schema": "berry.semantic-snapshot.v1",
        "source": "offline-file", "regions": regions,
    });
    if let Some(path) = expect {
        let expected = read_bounded(path, MAX_EXPECT, "semantic expectation")?;
        let expected: serde_json::Value = serde_json::from_slice(&expected)
            .map_err(|_| BerryError::protocol("invalid semantic expectation JSON"))?;
        if expected != report {
            return Err(BerryError::protocol(
                "semantic snapshot differs from expectation",
            ));
        }
    }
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
