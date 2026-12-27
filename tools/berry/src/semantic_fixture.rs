//! Host-only authoring of P0 test data. It never starts or contacts a guest.

use crate::semantic_snapshot::MAX_INPUT;
use berry::error::{BerryError, Result};
use berry_ui::sem::{encode_a11y_region, A11yRegion, A11Y_LABEL_MAX, A11Y_REGION_LEN};
use serde::Deserialize;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub(crate) const SCHEMA: &str = "berry.semantic-fixture.v1";
const MAX_JSON: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Fixture {
    schema: String,
    regions: Vec<Region>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Region {
    node_id: u32,
    parent_id: u32,
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    role: u8,
    actions: u8,
    state: u8,
    label: String,
}

pub(crate) fn encode(input: &[u8]) -> Result<Vec<u8>> {
    let fixture: Fixture = serde_json::from_slice(input)
        .map_err(|e| BerryError::protocol(format!("invalid semantic fixture JSON: {e}")))?;
    if fixture.schema != SCHEMA {
        return Err(BerryError::protocol("unsupported semantic fixture schema"));
    }
    let count = fixture.regions.len();
    if count > MAX_INPUT / A11Y_REGION_LEN {
        return Err(BerryError::protocol(
            "semantic fixture exceeds P0 wire budget",
        ));
    }
    let mut bytes = vec![0; count * A11Y_REGION_LEN];
    for (index, (slot, region)) in bytes
        .chunks_exact_mut(A11Y_REGION_LEN)
        .zip(fixture.regions)
        .enumerate()
    {
        let len = region.label.len();
        if len > A11Y_LABEL_MAX {
            return Err(BerryError::protocol(format!(
                "fixture record {} label exceeds {A11Y_LABEL_MAX} bytes",
                index + 1
            )));
        }
        let mut label = [0; A11Y_LABEL_MAX];
        label[..len].copy_from_slice(region.label.as_bytes());
        let raw = A11yRegion {
            node_id: region.node_id,
            parent_id: region.parent_id,
            x: region.x,
            y: region.y,
            w: region.w,
            h: region.h,
            role: region.role,
            actions: region.actions,
            state: region.state,
            label_len: len as u8,
            label,
        };
        encode_a11y_region(slot, &raw).ok_or_else(|| {
            BerryError::protocol(format!("invalid P0 fixture record {}", index + 1))
        })?;
    }
    Ok(bytes)
}

struct Stage(PathBuf);
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

pub fn run(input: &Path, output: &Path, json_mode: bool) -> Result<()> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(input)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(BerryError::device(
            "semantic fixture input must be a regular file",
        ));
    }
    let mut src = Vec::new();
    if metadata.len() <= MAX_JSON as u64 {
        file.take((MAX_JSON + 1) as u64).read_to_end(&mut src)?;
    }
    if metadata.len() > MAX_JSON as u64 || src.len() > MAX_JSON {
        return Err(BerryError::protocol("semantic fixture JSON exceeds 1 MiB"));
    }
    let wire = encode(&src)?;
    // Stage next to output; a hard link publishes a complete file without replacement.
    // If the filesystem cannot do this, fail rather than using an overwrite fallback.
    let parent = output.parent().unwrap_or_else(|| Path::new("."));
    let tmp = parent.join(format!(
        ".berry-semantic-fixture-{}.tmp",
        std::process::id()
    ));
    let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
    let stage = Stage(tmp);
    file.write_all(&wire)?;
    file.sync_all()?;
    drop(file);
    fs::hard_link(&stage.0, output)?;
    let records = wire.len() / A11Y_REGION_LEN;
    if json_mode {
        println!(
            "{}",
            serde_json::json!({"v": 1, "t": "semantic_fixture", "records": records, "bytes": wire.len()})
        );
    } else {
        println!(
            "wrote {records} semantic fixture records ({} bytes)",
            wire.len()
        );
    }
    Ok(())
}
