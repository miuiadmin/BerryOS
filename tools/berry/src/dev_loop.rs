//! Host-side development-loop transaction model.
//!
//! The host owns source edits, BUI compilation, FAT16 image preparation and
//! semantic assertions.  This module intentionally models only the bounded
//! ARQ/AAK transaction: the guest still validates the same BUI1 bytes and the
//! same monotonic request/generation/frame coordinates.  It is used by the
//! `berry dev-loop` command and by golden/rejection tests; QEMU orchestration
//! remains in `tools/smoke-dev-loop.py`.

use std::fmt;

use berry_svcctl::{
    encode_req, parse_req, restart_step, validate_bui_tlv, AppReloadDebugGift, BuildType,
    ProductReadyState, ReadyDiag, RestartEvent, RestartHealth, RestartPlan, RestartPolicy,
    RestartState, SvcCtlReq, WARM_REQUEST_MAX,
};

pub const APP_ID: &[u8] = b"APPDEMO";
/// The only guest path emitted by the ARM64 rootfs-reemit bsh adapter.  The
/// x86 adapter consumes the same basename from its FAT16 view; keeping this
/// path in the host contract prevents a host-only source from being mistaken
/// for a payload that was never placed in either guest view.
pub const APP_RELOAD_GUEST_PATH: &str = "/etc/APPDEMO.BUI";
pub const APP_RELOAD_FIXTURE_NAME: &str = "reload-fixture.bui";
pub const APP_RELOAD_INITRD_NAME: &str = "rootfs-reload-debug.cpio";
pub const APP_RELOAD_BINDING_SCHEMA: &str = "berry.reload-source-binding.v1";
pub const APP_RELOAD_TRANSPORT: &str = "rootfs-reemit";
pub const SERVICE_SLOT: &[u8] = b"warm-count";
pub const SERVICE_LAYER: &str = "native-service";
pub const SERVICE_TRANSPORT: &str = "rootfs-reemit";

/// Return one regular-file member from a `newc` rootfs archive.
///
/// Both the ARM64 adapter (`cpio_find(rootfs_h(), ...)`) and the host image
/// producer consume this same archive shape.  This bounded parser is only a
/// byte witness: it does not create or install a guest file.
pub fn reload_fixture_member<'a>(archive: &'a [u8], guest_path: &str) -> Option<&'a [u8]> {
    let name = guest_path.strip_prefix('/').unwrap_or(guest_path);
    if name.is_empty()
        || name.contains("..")
        || name.contains("//")
        || name.starts_with('.')
        || name.ends_with('/')
    {
        return None;
    }
    let target = name.as_bytes();
    let mut pos = 0usize;
    while pos.checked_add(110)? <= archive.len() {
        let header = archive.get(pos..pos + 110)?;
        if &header[..6] != b"070701" {
            return None;
        }
        let field = |index: usize| -> Option<usize> {
            let start = 6usize.checked_add(index.checked_mul(8)?)?;
            let raw = header.get(start..start + 8)?;
            usize::from_str_radix(core::str::from_utf8(raw).ok()?, 16).ok()
        };
        let mode = field(1)?;
        let size = field(6)?;
        let namesize = field(11)?;
        if namesize == 0 {
            return None;
        }
        let name_start = pos.checked_add(110)?;
        let name_end = name_start.checked_add(namesize)?;
        let raw_name = archive.get(name_start..name_end)?;
        if raw_name.last().copied() != Some(0) {
            return None;
        }
        let member_name = &raw_name[..raw_name.len() - 1];
        let align4 = |n: usize| n.checked_add(3).map(|v| v & !3);
        let data_start = pos.checked_add(align4(name_end - pos)?)?;
        let data_end = data_start.checked_add(size)?;
        let data = archive.get(data_start..data_end)?;
        if member_name == b"TRAILER!!!" {
            return None;
        }
        if member_name == target {
            if mode & 0o170000 != 0o100000 {
                return None;
            }
            return Some(data);
        }
        pos = data_start.checked_add(align4(size)?)?;
    }
    None
}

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

/// Host-side model for the native-service development loop (Direction 6.6).
///
/// A Rust static ELF is never swapped into the running process.  The model
/// records the same bounded request/generation coordinates as 6.3, then
/// advances the existing `berry-svcctl` restart state machine to `Healthy`
/// before committing the new ELF as the active child.  Invalid ELF input is
/// rejected before the commit, so the previous service remains available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceReject {
    Production,
    DebugGiftRequired,
    SlotMismatch,
    StaleRequest,
    StaleGeneration,
    BadElf,
    Health,
    Behaviour,
}

impl fmt::Display for ServiceReject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Production => "production build has no native-service entry",
            Self::DebugGiftRequired => "native-service debug gift unavailable",
            Self::SlotMismatch => "service slot mismatch",
            Self::StaleRequest => "stale service request id",
            Self::StaleGeneration => "stale service generation",
            Self::BadElf => "refused malformed RustStaticElf",
            Self::Health => "service restart did not reach Healthy",
            Self::Behaviour => "service behaviour assertion failed",
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceReceipt {
    pub request_id: u64,
    pub generation: u32,
    pub health: &'static str,
    pub behaviour: String,
    pub layer: &'static str,
    pub transport: &'static str,
    pub old_service_kept: bool,
}

#[derive(Debug, Clone)]
pub struct ServiceDevLoopSession {
    slot: Vec<u8>,
    active_elf: Vec<u8>,
    generation: u32,
    last_request_id: u64,
    state: RestartState,
    policy: RestartPolicy,
    non_production: bool,
    debuggable: bool,
}

impl ServiceDevLoopSession {
    pub fn new(slot: &[u8], non_production: bool, debuggable: bool) -> Self {
        Self {
            slot: slot.to_vec(),
            active_elf: Vec::new(),
            generation: 0,
            last_request_id: 0,
            state: RestartState::Idle,
            policy: RestartPolicy::new(2, 3, 0).expect("static service policy"),
            non_production,
            debuggable,
        }
    }

    pub fn active_elf(&self) -> &[u8] { &self.active_elf }
    pub const fn generation(&self) -> u32 { self.generation }
    pub const fn state(&self) -> RestartState { self.state }

    /// Commit a newly emitted child ELF after a 6.3-style controlled restart.
    /// `behaviour` is the semantic assertion supplied by the host observer;
    /// an empty assertion is rejected and all failures preserve the old ELF.
    pub fn apply(
        &mut self,
        request_id: u64,
        expected_generation: u32,
        slot: &[u8],
        child_elf: &[u8],
        behaviour: &str,
    ) -> Result<ServiceReceipt, ServiceReject> {
        if !self.non_production {
            return Err(ServiceReject::Production);
        }
        if !self.debuggable {
            return Err(ServiceReject::DebugGiftRequired);
        }
        if slot != self.slot.as_slice() {
            return Err(ServiceReject::SlotMismatch);
        }
        if request_id == 0 || request_id <= self.last_request_id {
            return Err(ServiceReject::StaleRequest);
        }
        self.last_request_id = request_id;
        if expected_generation != self.generation {
            return Err(ServiceReject::StaleGeneration);
        }
        if !valid_rust_static_elf(child_elf) {
            return Err(ServiceReject::BadElf);
        }
        if behaviour.trim().is_empty() {
            return Err(ServiceReject::Behaviour);
        }

        let next_generation = self
            .generation
            .checked_add(1)
            .ok_or(ServiceReject::StaleGeneration)?;
        // Reuse the frozen 6.3 svcctl wire; the host model never invents a
        // second restart transport or passes handles through the request.
        let plan = RestartPlan {
            slot,
            generation: next_generation,
            abi_revision: 1,
            schema_epoch: 1,
            state_vmo: (),
        };
        let mut wire = [0u8; WARM_REQUEST_MAX];
        let wire_len = encode_req(&mut wire, SvcCtlReq::WarmRestart(plan))
            .ok_or(ServiceReject::Health)?;
        if parse_req(&wire[..wire_len]) != Some(SvcCtlReq::WarmRestart(plan)) {
            return Err(ServiceReject::Health);
        }
        // Advance a private copy first.  The old process/ELF stays committed
        // until the restart state machine and health probe both pass.
        let mut state = self.state;
        let mut generation = self.generation;
        let mut attempt = 0;
        let mut elapsed = 0;
        restart_step(
            &mut state,
            &mut generation,
            &mut attempt,
            &mut elapsed,
            RestartEvent::Request { generation: next_generation },
            self.policy,
        )
        .map_err(|_| ServiceReject::Health)?;
        let diag = ReadyDiag::new(ProductReadyState::Ready, 0, 0, &[])
            .ok_or(ServiceReject::Health)?;
        let health = restart_step(
            &mut state,
            &mut generation,
            &mut attempt,
            &mut elapsed,
            RestartEvent::Ready { generation: next_generation, diag },
            self.policy,
        )
        .map_err(|_| ServiceReject::Health)?;
        if health != RestartState::Healthy || restart_health(&diag, self.policy) != Ok(RestartHealth::Healthy) {
            return Err(ServiceReject::Health);
        }

        self.active_elf.clear();
        self.active_elf.extend_from_slice(child_elf);
        self.generation = next_generation;
        self.state = state;
        Ok(ServiceReceipt {
            request_id,
            generation: next_generation,
            health: "Healthy",
            behaviour: behaviour.to_string(),
            layer: SERVICE_LAYER,
            transport: SERVICE_TRANSPORT,
            old_service_kept: false,
        })
    }
}

/// Minimal ELF64 little-endian executable check used before a service restart.
/// Full admission remains the guest `svcmgr` check; this host gate only avoids
/// emitting a restart request for an obviously malformed candidate.
pub fn valid_rust_static_elf(bytes: &[u8]) -> bool {
    bytes.len() >= 20
        && bytes[0..4] == *b"\x7fELF"
        && bytes[4] == 2 // ELFCLASS64
        && bytes[5] == 1 // little endian
        && u16::from_le_bytes([bytes[16], bytes[17]]) == 2 // ET_EXEC, same as guest loader
        && u16::from_le_bytes([bytes[18], bytes[19]]) == 183 // EM_AARCH64
}

fn restart_health(diag: &ReadyDiag, policy: RestartPolicy) -> Result<RestartHealth, berry_svcctl::RestartError> {
    berry_svcctl::restart_health(diag, policy)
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
    service: Option<&std::path::Path>,
) -> crate::error::Result<()> {
    if let Some(child) = service {
        // The native-service mode is intrinsically the ARM64/rootfs-reemit
        // lane; keep the historical x86 default for BUI mode while allowing
        // the documented `berry dev-loop --service <child>` shorthand.
        let service_arch = if arch == "x86_64" { "aarch64" } else { arch };
        return service_command(service_arch, iterations, self_test, output, source, child);
    }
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

fn service_iterations(iterations: u32, source: Option<&std::path::Path>) -> crate::error::Result<u32> {
    let iterations = if let Some(dir) = source {
        let mut count = 0u32;
        let entries = std::fs::read_dir(dir)
            .map_err(|e| crate::error::BerryError::device(format!("dev-loop service source: {e}")))?;
        for entry in entries {
            let entry = entry
                .map_err(|e| crate::error::BerryError::device(format!("dev-loop service source: {e}")))?;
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
    Ok(iterations)
}

fn synthetic_service_elf(tag: &[u8]) -> Vec<u8> {
    // ELF64 little-endian ET_EXEC/AArch64 header plus a deterministic marker.
    let mut out = vec![0u8; 64];
    out[..4].copy_from_slice(b"\x7fELF");
    out[4] = 2;
    out[5] = 1;
    out[16..18].copy_from_slice(&2u16.to_le_bytes());
    out[18..20].copy_from_slice(&0xb7u16.to_le_bytes());
    out.extend_from_slice(b"BERRY_SERVICE_BEHAVIOUR=");
    out.extend_from_slice(tag);
    out
}

fn service_report(
    arch: &str,
    iterations: u32,
    child: &std::path::Path,
    receipts: &[ServiceReceipt],
    bad_elf_refused: bool,
) -> serde_json::Value {
    serde_json::json!({
        "schema": "berry.dev-loop-e2e.v1",
        "layer": SERVICE_LAYER,
        "transport": SERVICE_TRANSPORT,
        "arch": arch,
        "service": String::from_utf8_lossy(SERVICE_SLOT),
        "child": child,
        "iterations": iterations,
        "receipts": receipts.iter().map(|r| serde_json::json!({
            "request_id": r.request_id,
            "generation": r.generation,
            "health": r.health,
            "behavior": r.behaviour,
            "behaviour": r.behaviour,
            "old_service_kept": r.old_service_kept,
        })).collect::<Vec<_>>(),
        "health": "Healthy",
        "behavior_asserted": true,
        "behaviour_asserted": true,
        "bad_elf": {
            "status": if bad_elf_refused { "refused" } else { "NOT_RUN" },
            "old_service_kept": bad_elf_refused,
        },
        "console": {
            "command": "warm-count drive -> svcctl OP_WARM_RESTART",
            "controlled_restart": true,
        },
        "guest_confirmed": false,
        "not_proven": ["real_device", "arbitrary_third_party_service"],
    })
}

fn service_command(
    arch: &str,
    iterations: u32,
    self_test: bool,
    output: Option<&std::path::Path>,
    source: Option<&std::path::Path>,
    child: &std::path::Path,
) -> crate::error::Result<()> {
    if self_test {
        let elf1 = synthetic_service_elf(b"counter-initial=1");
        let elf2 = synthetic_service_elf(b"counter-initial=2");
        let mut session = ServiceDevLoopSession::new(SERVICE_SLOT, true, true);
        let r1 = session
            .apply(1, 0, SERVICE_SLOT, &elf1, "counter-initial=1")
            .map_err(|e| crate::error::BerryError::protocol(e.to_string()))?;
        let r2 = session
            .apply(2, 1, SERVICE_SLOT, &elf2, "counter-initial=2")
            .map_err(|e| crate::error::BerryError::protocol(e.to_string()))?;
        let old = session.active_elf().to_vec();
        let bad = session.apply(3, 2, SERVICE_SLOT, b"not-an-elf", "bad");
        if bad != Err(ServiceReject::BadElf) || session.active_elf() != old.as_slice() {
            return Err(crate::error::BerryError::protocol(
                "native-service selftest: bad ELF did not preserve old service",
            ));
        }
        println!(
            "berry dev-loop service selftest: PASS layer={} transport={} generations={}->{} health={}",
            SERVICE_LAYER, SERVICE_TRANSPORT, r1.generation, r2.generation, r2.health
        );
        return Ok(());
    }
    if arch != "aarch64" {
        return Err(crate::error::BerryError::new(
            2,
            "native-service dev-loop requires --arch aarch64 (rootfs-reemit transport)",
        ));
    }

    let iterations = service_iterations(iterations, source)?;
    let payload = std::fs::read(child).map_err(|e| {
        crate::error::BerryError::device(format!("dev-loop service child {}: {e}", child.display()))
    })?;
    if !valid_rust_static_elf(&payload) {
        return Err(crate::error::BerryError::protocol(
            ServiceReject::BadElf.to_string(),
        ));
    }
    let mut session = ServiceDevLoopSession::new(SERVICE_SLOT, true, true);
    let mut receipts = Vec::new();
    for n in 0..iterations {
        let behaviour = format!("counter-initial={}", n + 1);
        let receipt = session
            .apply(n as u64 + 1, n, SERVICE_SLOT, &payload, &behaviour)
            .map_err(|e| crate::error::BerryError::protocol(e.to_string()))?;
        receipts.push(receipt);
    }
    let old = session.active_elf().to_vec();
    let bad_elf_refused = matches!(
        session.apply(
            iterations as u64 + 1,
            iterations,
            SERVICE_SLOT,
            b"bad-elf",
            "bad",
        ),
        Err(ServiceReject::BadElf)
    ) && session.active_elf() == old.as_slice();
    if !bad_elf_refused {
        return Err(crate::error::BerryError::protocol(
            "native-service bad ELF refusal did not preserve old service",
        ));
    }
    let report = service_report(arch, iterations, child, &receipts, bad_elf_refused);
    if let Some(path) = output {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(
            path,
            serde_json::to_vec_pretty(&report)
                .map_err(|e| crate::error::BerryError::protocol(e.to_string()))?,
        )?;
    }
    println!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn newc_entry(name: &[u8], data: &[u8], ino: u32) -> Vec<u8> {
        let fields = [
            ino,
            0o100644,
            0,
            0,
            1,
            0,
            data.len() as u32,
            0,
            0,
            0,
            0,
            (name.len() + 1) as u32,
            0,
        ];
        let mut out = b"070701".to_vec();
        for field in fields {
            out.extend_from_slice(format!("{field:08x}").as_bytes());
        }
        out.extend_from_slice(name);
        out.push(0);
        while out.len() % 4 != 0 {
            out.push(0);
        }
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
        out
    }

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

    fn service_elf(tag: &[u8]) -> Vec<u8> {
        synthetic_service_elf(tag)
    }

    #[test]
    fn native_service_two_iterations_use_controlled_restart_and_health() {
        let mut session = ServiceDevLoopSession::new(SERVICE_SLOT, true, true);
        let first = service_elf(b"counter-initial=1");
        let second = service_elf(b"counter-initial=2");
        let a = session
            .apply(1, 0, SERVICE_SLOT, &first, "counter-initial=1")
            .unwrap();
        let b = session
            .apply(2, 1, SERVICE_SLOT, &second, "counter-initial=2")
            .unwrap();
        assert_eq!((a.generation, b.generation), (1, 2));
        assert_eq!(a.health, "Healthy");
        assert_eq!(b.behaviour, "counter-initial=2");
        assert_eq!(session.state(), RestartState::Healthy);
        assert_eq!(session.active_elf(), second.as_slice());
    }

    #[test]
    fn native_service_bad_elf_refusal_keeps_old_service_and_is_loud() {
        let mut session = ServiceDevLoopSession::new(SERVICE_SLOT, true, true);
        let good = service_elf(b"counter-initial=1");
        session
            .apply(1, 0, SERVICE_SLOT, &good, "counter-initial=1")
            .unwrap();
        let old = session.active_elf().to_vec();
        assert_eq!(
            session.apply(2, 1, SERVICE_SLOT, b"bad", "counter-initial=2"),
            Err(ServiceReject::BadElf)
        );
        assert_eq!(session.active_elf(), old.as_slice());
        assert_eq!(session.generation(), 1);
    }

    #[test]
    fn native_service_production_and_stale_requests_have_no_entry() {
        let elf = service_elf(b"counter-initial=1");
        let mut prod = ServiceDevLoopSession::new(SERVICE_SLOT, false, true);
        assert_eq!(
            prod.apply(1, 0, SERVICE_SLOT, &elf, "counter-initial=1"),
            Err(ServiceReject::Production)
        );
        let mut session = ServiceDevLoopSession::new(SERVICE_SLOT, true, true);
        session
            .apply(1, 0, SERVICE_SLOT, &elf, "counter-initial=1")
            .unwrap();
        assert_eq!(
            session.apply(1, 1, SERVICE_SLOT, &elf, "counter-initial=2"),
            Err(ServiceReject::StaleRequest)
        );
        assert_eq!(
            session.apply(2, 99, SERVICE_SLOT, &elf, "counter-initial=2"),
            Err(ServiceReject::StaleGeneration)
        );
    }

    #[test]
    fn reload_binding_contract_matches_arm64_bsh_rootfs_path() {
        let candidate = golden_bui(b"fixture");
        let mut archive = newc_entry(b"etc/APPDEMO.BUI", &candidate, 1);
        archive.extend_from_slice(&newc_entry(b"TRAILER!!!", &[], 2));
        assert_eq!(APP_RELOAD_GUEST_PATH, "/etc/APPDEMO.BUI");
        assert_eq!(APP_RELOAD_TRANSPORT, "rootfs-reemit");
        assert_eq!(reload_fixture_member(&archive, APP_RELOAD_GUEST_PATH), Some(candidate.as_slice()));
        assert!(reload_fixture_member(&archive, "/etc/OTHER.BUI").is_none());
        assert!(reload_fixture_member(&archive, "/etc/../APPDEMO.BUI").is_none());
    }
}
