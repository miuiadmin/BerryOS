//! One explicit host tap, not guest semantic dispatch. P0 is surface-local:
//! only use test surfaces with the same origin and pixel scale as RFB.

use crate::commands::{find_run, send_tap, vnc_endpoint};
use crate::display::vnc::{VncInput, MAX_DIM};
use crate::error::{BerryError, Result};
use crate::{profile, semantic_snapshot};
use berry_ui::sem::{A11yRegion, A11Y_ACTION_ACTIVATE, A11Y_STATE_DISABLED, A11Y_STATE_VISIBLE};
use serde::Deserialize;
use serde_json::json;
use std::collections::HashSet;
use std::path::Path;

/// Use the run's configured render size, never the host window or panel size.
pub(crate) fn configured_screen(run: &Path) -> Result<(u32, u32)> {
    #[derive(Deserialize)]
    struct Meta {
        display_mode: Option<String>,
        profile: Option<String>,
    }
    let bytes = crate::bounded_file::read(&run.join("meta.json"), 64 * 1024, "run metadata")?;
    let meta: Meta = serde_json::from_slice(&bytes)?;
    let (w, h) = if let Some(mode) = meta.display_mode {
        berry_dmface::parse_display_mode(mode.as_bytes())
            .ok_or_else(|| BerryError::protocol("invalid run display_mode"))?
    } else {
        let id = meta
            .profile
            .ok_or_else(|| BerryError::protocol("missing run display geometry"))?;
        let p = profile::get(&id)?;
        (p.render_w, p.render_h)
    };
    if !(1..=MAX_DIM).contains(&w) || !(1..=MAX_DIM).contains(&h) {
        return Err(BerryError::protocol(format!("invalid run screen {w}x{h}")));
    }
    Ok((w, h))
}

pub(crate) fn plan(records: &[A11yRegion], node_id: u32, (w, h): (u32, u32)) -> Result<(u16, u16)> {
    let mut ids = HashSet::with_capacity(records.len());
    let mut target = None;
    for r in records {
        if !ids.insert(r.node_id) {
            return Err(BerryError::protocol(format!(
                "duplicate P0 node {}",
                r.node_id
            )));
        }
        // Check the whole half-open rectangle, including records after the target.
        let (Some(right), Some(bottom)) = (r.x.checked_add(r.w), r.y.checked_add(r.h)) else {
            return Err(BerryError::protocol(format!(
                "P0 geometry overflow at node {}",
                r.node_id
            )));
        };
        if u32::from(right) > w || u32::from(bottom) > h {
            return Err(BerryError::protocol(format!(
                "P0 node {} outside screen {w}x{h}",
                r.node_id
            )));
        }
        if r.node_id == node_id {
            target = Some(r);
        }
    }
    let r = target.ok_or_else(|| BerryError::protocol(format!("P0 node {node_id} not found")))?;
    if r.actions & A11Y_ACTION_ACTIVATE == 0
        || r.state & A11Y_STATE_VISIBLE == 0
        || r.state & A11Y_STATE_DISABLED != 0
    {
        return Err(BerryError::protocol(format!(
            "P0 node {node_id} is not activatable"
        )));
    }
    // The codec already rejects zero extents; the checked edges bound both sums.
    Ok((r.x + r.w / 2, r.y + r.h / 2))
}

pub fn run(
    id: &str,
    input: &Path,
    expect: &Path,
    node_id: u32,
    dry_run: bool,
    json_mode: bool,
) -> Result<()> {
    let run = find_run(Some(id))?;
    let (records, _) = semantic_snapshot::load(input, Some(expect))?;
    let screen = configured_screen(&run)?;
    let (x, y) = plan(&records, node_id, screen)?;
    let status = if dry_run {
        "planned"
    } else {
        let mut vnc = VncInput::connect(&vnc_endpoint(&run)?)?;
        let actual = vnc.size();
        if actual != screen {
            return Err(BerryError::protocol(format!(
                "RFB size {}x{} differs from run screen {}x{}",
                actual.0, actual.1, screen.0, screen.1
            )));
        }
        // Never reconnect or pass through the coordinate CLI's clamp.
        send_tap(&mut vnc, x, y).map_err(|e| {
            e.with_hint("RFB write failed; partial input is possible, check before retrying")
        })?;
        "sent"
    };
    if json_mode {
        println!(
            "{}",
            json!({
                "v": 1, "t": "semantic_tap", "schema": "berry.semantic-tap.v1",
                "source": "offline-file", "run": run, "node_id": node_id,
                "x": x, "y": y, "screen": screen, "status": status,
                "guest_confirmed": false, "frame_confirmed": false,
            })
        );
    } else {
        println!(
            "RFB tap {status}: run={} node={node_id} x={x} y={y}",
            run.display()
        );
    }
    Ok(())
}
