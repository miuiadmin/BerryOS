//! Host-side development-loop transaction model.
//!
//! The host owns source edits, BUI compilation, FAT16 image preparation and
//! semantic assertions.  This module intentionally models only the bounded
//! ARQ/AAK transaction: the guest still validates the same BUI1 bytes and the
//! same monotonic request/generation/frame coordinates.  It is used by the
//! `berry dev-loop` command and by golden/rejection tests; QEMU orchestration
//! remains in `tools/smoke-dev-loop.py`.

use std::fmt;

use berry_svcctl::{validate_bui_tlv, AppReloadDebugGift, BuildType};

pub const APP_ID: &[u8] = b"APPDEMO";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reject {
    NoDebugGift,
    WrongBuild,
    NotDebuggable,
    WrongApp,
    StaleRequest,
    StaleGeneration,
    FrameOutOfOrder,
    BadBui,
    Render,
    Semantic,
}

impl fmt::Display for Reject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NoDebugGift => "debug gift unavailable",
            Self::WrongBuild => "production build",
            Self::NotDebuggable => "debuggable=false",
            Self::WrongApp => "app identity mismatch",
            Self::StaleRequest => "stale request id",
            Self::StaleGeneration => "stale generation",
            Self::FrameOutOfOrder => "frame out of order",
            Self::BadBui => "malformed BUI1",
            Self::Render => "render rejected",
            Self::Semantic => "semantic assertion rejected",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Receipt {
    pub request_id: u64,
    pub generation: u64,
    pub committed_frame: u64,
    pub changed: bool,
}

#[derive(Debug, Clone)]
pub struct DevLoopSession {
    app_id: Vec<u8>,
    active: Vec<u8>,
    generation: u64,
    committed_frame: u64,
    last_request_id: u64,
    capability_epoch: u64,
    explicit_gift: bool,
    build: BuildType,
    debuggable: bool,
}

impl DevLoopSession {
    pub fn new(app_id: &[u8], build: BuildType, debuggable: bool, explicit_gift: bool) -> Self {
        Self {
            app_id: app_id.to_vec(),
            active: Vec::new(),
            generation: 0,
            committed_frame: 0,
            last_request_id: 0,
            capability_epoch: 1,
            explicit_gift,
            build,
            debuggable,
        }
    }

    pub fn snapshot(&self) -> &[u8] { &self.active }
    pub const fn generation(&self) -> u64 { self.generation }
    pub const fn committed_frame(&self) -> u64 { self.committed_frame }
    pub const fn last_request_id(&self) -> u64 { self.last_request_id }
    pub const fn capability_epoch(&self) -> u64 { self.capability_epoch }

    /// Apply one host iteration.  A rejected validation leaves the active BUI,
    /// generation, frame and capability epoch unchanged; request ids are still
    /// consumed so a lost ACK cannot be replayed.
    pub fn apply<F, G>(
        &mut self,
        request_id: u64,
        expected_generation: u64,
        frame: u64,
        app_id: &[u8],
        payload: &[u8],
        render: F,
        semantic: G,
    ) -> Result<Receipt, Reject>
    where
        F: FnOnce(&[u8]) -> bool,
        G: FnOnce(&[u8]) -> bool,
    {
        if !self.explicit_gift { return Err(Reject::NoDebugGift); }
        if !matches!(self.build, BuildType::UserDebug | BuildType::Eng) {
            return Err(Reject::WrongBuild);
        }
        if !self.debuggable { return Err(Reject::NotDebuggable); }
        if app_id != self.app_id { return Err(Reject::WrongApp); }
        if request_id == 0 || request_id <= self.last_request_id {
            return Err(Reject::StaleRequest);
        }
        self.last_request_id = request_id;
        if expected_generation != self.generation { return Err(Reject::StaleGeneration); }
        let changed = payload != self.active;
        if changed && frame != self.committed_frame.saturating_add(1) {
            return Err(Reject::FrameOutOfOrder);
        }
        if !validate_bui_tlv(payload) { return Err(Reject::BadBui); }
        if !render(payload) { return Err(Reject::Render); }
        if !semantic(payload) { return Err(Reject::Semantic); }
        if changed {
            self.generation = self.generation.checked_add(1).ok_or(Reject::StaleGeneration)?;
            self.committed_frame = frame;
            self.active.clear();
            self.active.extend_from_slice(payload);
        }
        Ok(Receipt { request_id, generation: self.generation,
                     committed_frame: self.committed_frame, changed })
    }

    pub fn gift(&self) -> Option<AppReloadDebugGift> {
        AppReloadDebugGift::new(self.build, self.debuggable, &self.app_id, self.capability_epoch)
    }
}

/// A tiny BUI1 golden used by host command/tests.  It has one root and one
/// text node and is byte-identical to `mkbui.py`'s encoder.
pub fn golden_bui(label: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + 3 + 4 + 3 + label.len());
    out.extend_from_slice(b"BUI1\x01\x00\x02\x00");
    out.extend_from_slice(&[0x01, 0, 0]);
    out.extend_from_slice(&[0x04, label.len() as u8, (label.len() >> 8) as u8]);
    out.extend_from_slice(label);
    out
}

/// Host CLI entry point.  Source watching/OVMF driving is deliberately kept in
/// the Python smoke harness; this command provides the deterministic host
/// transaction face and is useful for a quick local preflight.
pub fn command(
    arch: &str,
    iterations: u32,
    self_test: bool,
    output: Option<&std::path::Path>,
    source: Option<&std::path::Path>,
) -> crate::error::Result<()> {
    if !matches!(arch, "x86_64" | "aarch64") {
        return Err(crate::error::BerryError::new(2, "--arch must be x86_64 or aarch64"));
    }
    if self_test {
        let mut s = DevLoopSession::new(APP_ID, BuildType::UserDebug, true, true);
        let a = golden_bui(b"dev-loop");
        let r = s.apply(1, 0, 1, APP_ID, &a, |_| true, |_| true)
            .map_err(|e| crate::error::BerryError::protocol(e.to_string()))?;
        println!(
            "berry dev-loop selftest: PASS arch={} transport={} generation={} frame={}",
            arch,
            if arch == "aarch64" { "rootfs-reemit" } else { "fat16" },
            r.generation,
            r.committed_frame
        );
        return Ok(());
    }
    let iterations = if let Some(dir) = source {
        let mut count = 0u32;
        let entries = std::fs::read_dir(dir)
            .map_err(|e| crate::error::BerryError::device(format!("dev-loop source: {e}")))?;
        for entry in entries {
            let entry = entry.map_err(|e| crate::error::BerryError::device(format!("dev-loop source: {e}")))?;
            if entry.file_type().map(|t| t.is_file()).unwrap_or(false)
                && entry.path().extension().and_then(|s| s.to_str()) == Some("toml")
            {
                count = count.saturating_add(1);
            }
        }
        count.max(1).min(32)
    } else {
        iterations
    };
    if !(1..=32).contains(&iterations) {
        return Err(crate::error::BerryError::new(2, "--iterations must be 1..=32"));
    }
    let mut s = DevLoopSession::new(APP_ID, BuildType::UserDebug, true, true);
    let mut receipts = Vec::new();
    for n in 0..iterations {
        let label = format!("iteration-{}", n + 1);
        let payload = golden_bui(label.as_bytes());
        let receipt = s.apply(n as u64 + 1, n as u64, n as u64 + 1, APP_ID, &payload, |_| true, |_| true)
            .map_err(|e| crate::error::BerryError::protocol(e.to_string()))?;
        receipts.push(receipt);
    }
    let report = serde_json::json!({
        "schema": "berry.dev-loop.v1",
        "arch": arch,
        "transport": if arch == "aarch64" { "rootfs-reemit" } else { "fat16" },
        "iterations": iterations,
        "generation": s.generation(),
        "committed_frame": s.committed_frame(),
        "receipts": receipts.iter().map(|r| serde_json::json!({"request_id":r.request_id,"generation":r.generation,"committed_frame":r.committed_frame,"changed":r.changed})).collect::<Vec<_>>(),
        "guest_confirmed": false,
    });
    if let Some(path) = output {
        std::fs::write(path, serde_json::to_vec_pretty(&report).map_err(|e| crate::error::BerryError::protocol(e.to_string()))?)
            .map_err(|e| crate::error::BerryError::device(format!("dev-loop report: {e}")))?;
    }
    println!("{}", report);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn golden_two_iterations_and_duplicate_rejection() {
        let mut s = DevLoopSession::new(APP_ID, BuildType::UserDebug, true, true);
        let a = golden_bui(b"first");
        let b = golden_bui(b"second");
        let r1 = s.apply(1, 0, 1, APP_ID, &a, |_| true, |_| true).unwrap();
        assert_eq!((r1.generation, r1.committed_frame), (1, 1));
        let r2 = s.apply(2, 1, 2, APP_ID, &b, |_| true, |_| true).unwrap();
        assert_eq!((r2.generation, r2.committed_frame), (2, 2));
        let before = s.snapshot().to_vec();
        assert_eq!(s.apply(2, 2, 3, APP_ID, &a, |_| true, |_| true), Err(Reject::StaleRequest));
        assert_eq!(s.snapshot(), before.as_slice());
    }

    #[test]
    fn rejection_matrix_preserves_tree_and_capability() {
        let good = golden_bui(b"ok");
        let mut s = DevLoopSession::new(APP_ID, BuildType::UserDebug, true, true);
        s.apply(1, 0, 1, APP_ID, &good, |_| true, |_| true).unwrap();
        let old = (s.snapshot().to_vec(), s.generation(), s.committed_frame(), s.capability_epoch());
        assert_eq!(s.apply(2, 99, 2, APP_ID, &good, |_| true, |_| true), Err(Reject::StaleGeneration));
        assert_eq!((s.snapshot().to_vec(), s.generation(), s.committed_frame(), s.capability_epoch()), old);
        assert_eq!(s.apply(3, 1, 2, APP_ID, b"bad", |_| true, |_| true), Err(Reject::BadBui));
        assert_eq!(s.snapshot(), old.0.as_slice());
        let mut prod = DevLoopSession::new(APP_ID, BuildType::User, true, true);
        assert_eq!(prod.apply(1, 0, 1, APP_ID, &good, |_| true, |_| true), Err(Reject::WrongBuild));
        let mut no_gift = DevLoopSession::new(APP_ID, BuildType::UserDebug, true, false);
        assert_eq!(no_gift.apply(1, 0, 1, APP_ID, &good, |_| true, |_| true), Err(Reject::NoDebugGift));
    }

    #[test]
    fn render_and_semantic_red_paths_are_loud() {
        let good = golden_bui(b"ok");
        let mut s = DevLoopSession::new(APP_ID, BuildType::UserDebug, true, true);
        assert_eq!(s.apply(1, 0, 1, APP_ID, &good, |_| false, |_| true), Err(Reject::Render));
        assert_eq!(s.apply(2, 0, 1, APP_ID, &good, |_| true, |_| false), Err(Reject::Semantic));
        assert_eq!(s.generation(), 0);
    }
}
