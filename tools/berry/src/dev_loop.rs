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
/// Fixed paths, never derived from user input or an untrusted run receipt.
pub const APP_RELOAD_GUEST_PATH: &str = "/etc/APPDEMO.BUI";
pub const APP_RELOAD_FIXTURE_NAME: &str = "reload-fixture.bui";
#[derive(Clone, Copy, Debug)]
pub(crate) struct ReloadSlot {
    pub guest: &'static str,
    pub fixture: &'static str,
    pub binding: &'static str,
}

pub(crate) const RELOAD_SLOTS: [ReloadSlot; 2] = [
    ReloadSlot {
        guest: APP_RELOAD_GUEST_PATH,
        fixture: APP_RELOAD_FIXTURE_NAME,
        binding: "reload_binding",
    },
    ReloadSlot {
        guest: "/etc/APPNEXT.BUI",
        fixture: "reload-next.bui",
        binding: "reload_next_binding",
    },
];

pub(crate) fn reload_slot(guest: &str) -> Option<ReloadSlot> {
    RELOAD_SLOTS.into_iter().find(|slot| slot.guest == guest)
}
pub const APP_RELOAD_INITRD_NAME: &str = "rootfs-reload-debug.cpio";
pub const APP_RELOAD_BINDING_SCHEMA: &str = "berry.reload-source-binding.v1";
pub const APP_RELOAD_TRANSPORT: &str = "rootfs-reemit";
pub const SERVICE_SLOT: &[u8] = b"warm-count";
pub const SERVICE_LAYER: &str = "native-service";
pub const SERVICE_TRANSPORT: &str = "rootfs-reemit";

/// Walk the page-padded rootfs with the guest's decoder and 512-byte window.
/// Do not stop at the first matching member: a duplicate is ambiguous.
pub fn reload_fixture_member<'a>(archive: &'a [u8], guest_path: &str) -> Option<&'a [u8]> {
    use berry_loader::{cpio_step, StepOutcome, CPIO_MODE_REG, CPIO_MODE_TYPE_MASK};
    let target = reload_slot(guest_path)?.guest.strip_prefix('/')?;
    let mut found = None;
    let mut pos = 0u64;
    while pos < archive.len() as u64 {
        let rest = &archive[pos as usize..];
        let window = &rest[..rest.len().min(512)];
        let StepOutcome::Entry(entry) = cpio_step(window, pos, archive.len() as u64).ok()? else {
            // mkcpio ends with a single page containing the empty TRAILER!!!.
            if rest.len() != mkapp::cpio::CPIO_PAD || rest.get(54..62)? != b"00000000" {
                return None;
            }
            return found;
        };
        if entry.name == target {
            if found.is_some() || entry.mode & CPIO_MODE_TYPE_MASK != CPIO_MODE_REG {
                return None;
            }
            let end = entry.data_off.checked_add(entry.data_len)?;
            found = Some(archive.get(entry.data_off as usize..end as usize)?);
        }
        pos = entry.next_off;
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

    /// Synthetic fixture model only. A caller-supplied label is not evidence
    /// of guest execution. Real files take the preflight-only CLI path below.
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
        if behaviour.trim().is_empty() || child_elf == self.active_elf
            || !child_elf.ends_with(format!("BERRY_SERVICE_BEHAVIOUR={behaviour}").as_bytes())
        {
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

/// Same first-page check as the guest. This is not a health observation.
pub fn valid_rust_static_elf(bytes: &[u8]) -> bool {
    berry_loader::elf_head_strict(&bytes[..bytes.len().min(4096)], bytes.len() as u64).is_ok()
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
    service: &[std::path::PathBuf],
) -> crate::error::Result<()> {
    if !service.is_empty() {
        if source.is_some() {
            return Err(crate::error::BerryError::new(2, "--source is BUI-only"));
        }
        return service_command(arch, iterations, self_test, output, service);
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

fn synthetic_service_elf(tag: &[u8]) -> Vec<u8> {
    // Non-running model fixture: one RX program header and a tagged sample.
    let mut out = vec![0u8; 120];
    out[..4].copy_from_slice(b"\x7fELF");
    out[4] = 2;
    out[5] = 1;
    out[6] = 1;
    out[16..18].copy_from_slice(&2u16.to_le_bytes());
    out[18..20].copy_from_slice(&0xb7u16.to_le_bytes());
    out[20] = 1;
    out[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
    out[32] = 64;
    out[52] = 64;
    out[54] = 56;
    out[56] = 1;
    out[64] = 1;
    out[68] = 5;
    out[80..88].copy_from_slice(&0x1000u64.to_le_bytes());
    out[96] = 120;
    out[104] = 120;
    out.extend_from_slice(b"BERRY_SERVICE_BEHAVIOUR=");
    out.extend_from_slice(tag);
    out
}

fn service_preflight(children: &[std::path::PathBuf]) -> crate::error::Result<serde_json::Value> {
    use std::io::Read;
    if !(1..=2).contains(&children.len()) {
        return Err(crate::error::BerryError::new(2, "expected one or two --service candidates"));
    }
    let mut previous = None;
    let mut candidates = Vec::new();
    for path in children {
        if !std::fs::symlink_metadata(path)?.is_file() {
            return Err(crate::error::BerryError::protocol(ServiceReject::BadElf.to_string()));
        }
        let file = std::fs::File::open(path)?;
        let cap = mkapp::cpio::BAP_MAX;
        let mut bytes = Vec::new();
        file.take(cap as u64 + 1).read_to_end(&mut bytes)?;
        if bytes.len() > cap || !valid_rust_static_elf(&bytes) {
            return Err(crate::error::BerryError::protocol(ServiceReject::BadElf.to_string()));
        }
        let digest = mkapp::cpio::sha256_hex(&bytes);
        if previous.as_ref() == Some(&digest) {
            return Err(crate::error::BerryError::protocol("unchanged service candidate"));
        }
        candidates.push(serde_json::json!({"sha256":digest, "bytes":bytes.len()}));
        previous = Some(digest);
    }
    Ok(serde_json::json!({
        "schema": "berry.dev-loop-service-preflight.v1",
        "status": "PREFLIGHT",
        "layer": SERVICE_LAYER,
        "transport": SERVICE_TRANSPORT,
        "arch": "aarch64",
        "service": String::from_utf8_lossy(SERVICE_SLOT),
        "candidates": candidates,
        "health": "NOT_RUN",
        "behavior_asserted": false,
        "behaviour_asserted": false,
        "guest_confirmed": false,
    }))
}

fn service_command(
    arch: &str,
    iterations: u32,
    self_test: bool,
    output: Option<&std::path::Path>,
    children: &[std::path::PathBuf],
) -> crate::error::Result<()> {
    if arch != "aarch64" || iterations as usize != children.len() || !(1..=2).contains(&iterations) {
        return Err(crate::error::BerryError::new(2, "native service needs aarch64 and one distinct --service ELF per iteration (1–2)"));
    }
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
            "berry dev-loop service selftest: PASS model_only=true layer={} transport={} generations={}->{} simulated_health={}",
            SERVICE_LAYER, SERVICE_TRANSPORT, r1.generation, r2.generation, r2.health
        );
        return Ok(());
    }
    let report = service_preflight(children)?;
    if let Some(path) = output {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        use std::io::Write;
        let mut file = std::fs::File::create_new(path)?;
        file.write_all(&serde_json::to_vec_pretty(&report)
            .map_err(|e| crate::error::BerryError::protocol(e.to_string()))?)?;
    }
    println!("{report}");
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
    fn native_service_preflight_binds_real_bytes_and_never_claims_health() {
        let dir = std::env::temp_dir().join(format!("berry-service-check-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let files = [dir.join("a"), dir.join("b")];
        let first = service_elf(b"one");
        let second = service_elf(b"two");
        for file in &files { std::fs::write(file, &first).unwrap(); }
        let one = service_preflight(&files[..1]).unwrap();
        assert_eq!(one["candidates"][0]["sha256"], mkapp::cpio::sha256_hex(&first));
        assert!(service_preflight(&files).is_err());
        assert!(service_command("x86_64", 1, false, None, &files[..1]).is_err());
        assert!(service_command("aarch64", 2, false, None, &files[..1]).is_err());
        std::fs::write(&files[1], &second).unwrap();
        let pair = service_preflight(&files).unwrap();
        assert_eq!(pair["candidates"][1]["sha256"], mkapp::cpio::sha256_hex(&second));
        assert_eq!(pair["health"], "NOT_RUN");
        assert_eq!(pair["guest_confirmed"], false);
        assert_eq!(pair["behaviour_asserted"], false);
        assert!(pair.get("receipts").is_none());
        assert!(service_command("aarch64", 2, false, Some(&files[0]), &files).is_err());
        assert_eq!(std::fs::read(&files[0]).unwrap(), first);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn native_service_duplicate_or_relabelled_elf_has_no_new_generation() {
        let mut session = ServiceDevLoopSession::new(SERVICE_SLOT, true, true);
        let first = service_elf(b"v1");
        let second = service_elf(b"v2");
        session.apply(1, 0, SERVICE_SLOT, &first, "v1").unwrap();
        for (i, (elf, label)) in [(&first, "v1"), (&first, "v2"), (&second, "v1")].into_iter().enumerate() {
            assert_eq!(session.apply(i as u64 + 2, 1, SERVICE_SLOT, elf, label), Err(ServiceReject::Behaviour));
            assert_eq!(session.active_elf(), first.as_slice());
            assert_eq!(session.generation(), 1);
        }
        assert!(!valid_rust_static_elf(&first[..20]));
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
        let member = (b"etc/APPDEMO.BUI".to_vec(), candidate.clone());
        let archive = mkcpio::build_archive(&[
            (b"bin/bsh".to_vec(), vec![42; 4097]), member.clone(),
        ]);
        assert_eq!(APP_RELOAD_GUEST_PATH, "/etc/APPDEMO.BUI");
        assert_eq!(APP_RELOAD_TRANSPORT, "rootfs-reemit");
        assert_eq!(reload_fixture_member(&archive, APP_RELOAD_GUEST_PATH), Some(candidate.as_slice()));
        assert!(reload_fixture_member(&archive, "/etc/OTHER.BUI").is_none());
        assert!(reload_fixture_member(&archive, "/etc/../APPDEMO.BUI").is_none());
        let partial = &archive[..archive.len() - mkcpio::CPIO_PAD];
        assert!(reload_fixture_member(partial, APP_RELOAD_GUEST_PATH).is_none());
        let duplicate = mkcpio::build_archive(&[member.clone(), member.clone()]);
        assert!(reload_fixture_member(&duplicate, APP_RELOAD_GUEST_PATH).is_none());
        let link = mkcpio::build_archive_with_modes(&[(member.0, member.1, 0o120777)]);
        assert!(reload_fixture_member(&link, APP_RELOAD_GUEST_PATH).is_none());
    }
}
