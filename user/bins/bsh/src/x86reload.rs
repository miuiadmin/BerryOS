//! x86 headless APP_RELOAD driver used by the dev-loop profile.
//!
//! The product shell has no desktop service graph, but the development loop
//! still consumes the exact 6.1 ARQ/AAK codec and the `GuestAppReloadSession`
//! transaction.  The explicit `etc/dev-loop-debug` archive entry is the gift
//! boundary: a normal product profile has no entry and therefore never emits a
//! reload marker.  BUI bytes are read from the FAT16 data disk through the
//! existing 12.4 driver; no second transport or syscall is introduced.

use std::io::Write;

use berry_guiproto::app_reload::{
    encode_app_reload_request, parse_app_reload_ack, AppReloadAck, AppReloadRequest,
    AppReloadStatus, APP_RELOAD_ACK_HEADER_LEN, APP_RELOAD_DIAGNOSTIC_MAX,
    APP_RELOAD_PAYLOAD_MAX, APP_RELOAD_REQUEST_HEADER_LEN,
};
use berry_svcctl::{AppReloadDebugGift, BuildType, GuestAppReloadSession};

use bsh::x86fat16;

const APP_ID: &[u8] = b"APPDEMO";
const CAPABILITY_EPOCH: u64 = 1;

// The shell is single threaded.  These buffers live for the process and are
// borrowed by the session exactly once; use raw pointers to avoid creating a
// shared reference to a `static mut` while the session is idle.
static mut ACTIVE: [u8; APP_RELOAD_PAYLOAD_MAX] = [0; APP_RELOAD_PAYLOAD_MAX];
static mut STAGING: [u8; APP_RELOAD_PAYLOAD_MAX] = [0; APP_RELOAD_PAYLOAD_MAX];
static mut SESSION: Option<GuestAppReloadSession<'static>> = None;

fn session() -> &'static mut GuestAppReloadSession<'static> {
    // SAFETY: bsh is a single-threaded guest shell.  The only caller is the
    // command dispatcher, and the buffers are exclusively owned by SESSION.
    unsafe {
        let slot = core::ptr::addr_of_mut!(SESSION);
        if (*slot).is_none() {
            let active = &mut *core::ptr::addr_of_mut!(ACTIVE);
            let staging = &mut *core::ptr::addr_of_mut!(STAGING);
            *slot = GuestAppReloadSession::new(active, staging, APP_ID, CAPABILITY_EPOCH);
        }
        (*slot).as_mut().expect("APP_RELOAD session init")
    }
}

fn debug_gift_present() -> bool {
    // `etc/dev-loop-debug` is injected only by the explicit dev-loop product
    // profile.  Production images have no entry and therefore no marker.
    bsh::x86archive::read("etc/dev-loop-debug").is_ok()
}

fn file_name(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    (!name.is_empty() && !name.contains('/')).then_some(name)
}

fn diagnostic<'a>(ack: &'a AppReloadAck<'a>) -> &'a str {
    core::str::from_utf8(ack.diagnostic).unwrap_or("invalid-diagnostic")
}

/// Execute `berryctl reload --app APPDEMO --from <8.3>` in the x86 shell.
/// Returns data bytes for redirection and a shell status code.
pub fn run(args: &[String], out: &mut std::io::Stdout) -> (Vec<u8>, i32) {
    if args.len() < 5 || args[0] != "reload" || args[1] != "--app" || args[3] != "--from" {
        writeln!(out, "usage: berryctl reload --app <id> --from <8.3> [--expected-generation N]").ok();
        return (Vec::new(), 2);
    }
    let (app, path) = (args[2].as_str(), args[4].as_str());
    let expected_override = if args.len() == 5 {
        None
    } else if args.len() == 7 && args[5] == "--expected-generation" {
        match args[6].parse::<u64>() {
            Ok(value) => Some(value),
            Err(_) => {
                writeln!(out, "usage: berryctl reload --app <id> --from <8.3> [--expected-generation N]").ok();
                return (Vec::new(), 2);
            }
        }
    } else {
        writeln!(out, "usage: berryctl reload --app <id> --from <8.3> [--expected-generation N]").ok();
        return (Vec::new(), 2);
    };
    if app.as_bytes() != APP_ID {
        writeln!(out, "berryctl reload: app identity mismatch").ok();
        return (Vec::new(), 1);
    }
    if !debug_gift_present() {
        // A normal boot must be silent with respect to APP_RELOAD.  Report the
        // refusal only as the command's ordinary diagnostic, never an ACK or a
        // debug marker that a smoke can mistake for a successful loop.
        writeln!(out, "berryctl reload: debug gift unavailable").ok();
        return (Vec::new(), 1);
    }
    let Some(name) = file_name(path) else {
        writeln!(out, "berryctl reload: bad FAT16 path").ok();
        return (Vec::new(), 1);
    };
    let payload = match x86fat16::read(name) {
        Ok(bytes) => bytes,
        Err(err) => {
            writeln!(out, "berryctl reload: {}", err.text()).ok();
            return (Vec::new(), 1);
        }
    };
    if payload.len() > APP_RELOAD_PAYLOAD_MAX {
        writeln!(out, "berryctl reload: BUI payload too large").ok();
        return (Vec::new(), 1);
    }
    let sess = session();
    let generation = expected_override.unwrap_or_else(|| sess.snapshot().generation);
    let frame = sess.committed_frame().saturating_add(1);
    let request_id = sess.last_request_id().saturating_add(1);
    if request_id == 0 || frame == 0 {
        writeln!(out, "berryctl reload: monotonic counter exhausted").ok();
        return (Vec::new(), 1);
    }
    let mut wire = vec![0u8; APP_RELOAD_REQUEST_HEADER_LEN + APP_ID.len() + payload.len()];
    let req = AppReloadRequest {
        request_id,
        expected_generation: generation,
        app_id: APP_ID,
        payload: &payload,
    };
    let Some(n) = encode_app_reload_request(&mut wire, &req) else {
        writeln!(out, "berryctl reload: ARQ encode failed").ok();
        return (Vec::new(), 1);
    };
    let gift = AppReloadDebugGift::new(BuildType::UserDebug, true, APP_ID, CAPABILITY_EPOCH)
        .expect("static APPDEMO debug gift");
    let mut ack_buf = [0u8; APP_RELOAD_ACK_HEADER_LEN + APP_RELOAD_DIAGNOSTIC_MAX];
    let Some(ack_len) = sess.handle_wire(
        gift,
        &wire[..n],
        frame,
        &mut ack_buf,
        |bytes| berry_svcctl::validate_bui_tlv(bytes),
        |bytes| berry_svcctl::validate_bui_tlv(bytes),
    ) else {
        writeln!(out, "berryctl reload: AAK encode failed").ok();
        return (Vec::new(), 1);
    };
    let Some(ack) = parse_app_reload_ack(&ack_buf[..ack_len]) else {
        writeln!(out, "berryctl reload: malformed AAK").ok();
        return (Vec::new(), 1);
    };
    let status = match ack.status {
        AppReloadStatus::Applied => "applied",
        AppReloadStatus::BadFrame => "bad-frame",
        AppReloadStatus::Unauthorized => "unauthorized",
        AppReloadStatus::Stale => "stale",
        AppReloadStatus::Duplicate => "duplicate",
        AppReloadStatus::Busy => "busy",
        AppReloadStatus::Rejected => "rejected",
        AppReloadStatus::Internal => "internal",
    };
    writeln!(
        out,
        "APP_RELOAD ACK request={} status={} generation={} committed_frame={} diagnostic={}",
        ack.request_id,
        status,
        ack.generation,
        ack.committed_frame,
        diagnostic(&ack)
    )
    .ok();
    if ack.status != AppReloadStatus::Applied {
        return (Vec::new(), 1);
    }
    // This is the semantic assertion input consumed by smoke-dev-loop.  It is
    // deliberately metadata-only: labels remain in host-side expectations and
    // the guest never executes bytes from the BUI payload.
    writeln!(
        out,
        "dev-loop: semantic-stable generation={} frame={} nodes=ok",
        ack.generation, ack.committed_frame
    )
    .ok();
    (Vec::new(), 0)
}
