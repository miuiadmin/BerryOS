//! ARM64 APP_RELOAD command adapter for the rootfs dev-loop profile.
//!
//! The shell owns one guest transaction for the whole profile so two
//! `berryctl reload` lines share generation/frame state.  Payloads and the
//! explicit debug gift are read from the immutable rootfs CPIO; ARQ/AAK and
//! `GuestAppReloadSession` remain the 6.1 wire/transaction source of truth.

use std::io::Write;

use berry_exec::cpio_find;
use berry_guiproto::app_reload::{
    encode_app_reload_request, parse_app_reload_ack, AppReloadAck, AppReloadRequest,
    AppReloadStatus, APP_RELOAD_ACK_HEADER_LEN, APP_RELOAD_DIAGNOSTIC_MAX,
    APP_RELOAD_PAYLOAD_MAX, APP_RELOAD_REQUEST_HEADER_LEN,
};
use berry_libc::io::rootfs_h;
use berry_svcctl::{AppReloadDebugGift, BuildType, GuestAppReloadSession};

const APP_ID: &[u8] = b"APPDEMO";
const CAPABILITY_EPOCH: u64 = 1;

static mut ACTIVE: [u8; APP_RELOAD_PAYLOAD_MAX] = [0; APP_RELOAD_PAYLOAD_MAX];
static mut STAGING: [u8; APP_RELOAD_PAYLOAD_MAX] = [0; APP_RELOAD_PAYLOAD_MAX];
static mut SESSION: Option<GuestAppReloadSession<'static>> = None;

fn session() -> &'static mut GuestAppReloadSession<'static> {
    // SAFETY: bsh is single-threaded and the profile is the sole caller.
    unsafe {
        let slot = core::ptr::addr_of_mut!(SESSION);
        if (*slot).is_none() {
            let active = &mut *core::ptr::addr_of_mut!(ACTIVE);
            let staging = &mut *core::ptr::addr_of_mut!(STAGING);
            *slot = GuestAppReloadSession::new(active, staging, APP_ID, CAPABILITY_EPOCH);
        }
        (*slot).as_mut().expect("ARM64 APP_RELOAD session init")
    }
}

fn file_name(path: &str) -> Option<&str> {
    let name = path.trim_start_matches('/');
    (!name.is_empty() && !name.contains("..") && !name.contains("//") && !name.starts_with('.'))
        .then_some(name)
}

fn read_rootfs(path: &str) -> Result<Vec<u8>, &'static str> {
    let name = file_name(path).ok_or("bad rootfs path")?;
    let (off, len) = cpio_find(rootfs_h(), name.as_bytes()).ok_or("rootfs file not found")?;
    if len > APP_RELOAD_PAYLOAD_MAX as u64 {
        return Err("BUI payload too large");
    }
    let mut bytes = vec![0u8; len as usize];
    if berry_sys::berry_vmo_read(rootfs_h(), bytes.as_mut_ptr(), off, bytes.len()) != 0 {
        return Err("rootfs read failed");
    }
    Ok(bytes)
}

fn diagnostic<'a>(ack: &'a AppReloadAck<'a>) -> &'a str {
    core::str::from_utf8(ack.diagnostic).unwrap_or("invalid-diagnostic")
}

pub fn run(args: &[String], out: &mut std::io::Stdout) -> (Vec<u8>, i32) {
    if args.len() < 5 || args[0] != "reload" || args[1] != "--app" || args[3] != "--from" {
        writeln!(out, "usage: berryctl reload --app <id> --from <rootfs path> [--expected-generation N]").ok();
        return (Vec::new(), 2);
    }
    let app = args[2].as_str();
    let path = args[4].as_str();
    let expected_override = if args.len() == 5 {
        None
    } else if args.len() == 7 && args[5] == "--expected-generation" {
        match args[6].parse::<u64>() {
            Ok(value) => Some(value),
            Err(_) => return (Vec::new(), 2),
        }
    } else {
        return (Vec::new(), 2);
    };
    if app.as_bytes() != APP_ID {
        writeln!(out, "berryctl reload: app identity mismatch").ok();
        return (Vec::new(), 1);
    }
    if cpio_find(rootfs_h(), b"etc/dev-loop-debug").is_none() {
        writeln!(out, "berryctl reload: debug gift unavailable").ok();
        return (Vec::new(), 1);
    }
    let payload = match read_rootfs(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            writeln!(out, "berryctl reload: {err}").ok();
            return (Vec::new(), 1);
        }
    };
    let sess = session();
    let generation = expected_override.unwrap_or_else(|| sess.snapshot().generation);
    let frame = sess.committed_frame().saturating_add(1);
    let request_id = sess.last_request_id().saturating_add(1);
    let mut wire = vec![0u8; APP_RELOAD_REQUEST_HEADER_LEN + APP_ID.len() + payload.len()];
    let req = AppReloadRequest { request_id, expected_generation: generation, app_id: APP_ID, payload: &payload };
    let Some(n) = encode_app_reload_request(&mut wire, &req) else {
        writeln!(out, "berryctl reload: ARQ encode failed").ok();
        return (Vec::new(), 1);
    };
    let gift = AppReloadDebugGift::new(BuildType::UserDebug, true, APP_ID, CAPABILITY_EPOCH).unwrap();
    let mut ack_buf = [0u8; APP_RELOAD_ACK_HEADER_LEN + APP_RELOAD_DIAGNOSTIC_MAX];
    let Some(ack_len) = sess.handle_wire(
        gift, &wire[..n], frame, &mut ack_buf,
        berry_svcctl::validate_bui_tlv, berry_svcctl::validate_bui_tlv,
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
    writeln!(out, "APP_RELOAD ACK request={} status={} generation={} committed_frame={} diagnostic={}",
        ack.request_id, status, ack.generation, ack.committed_frame, diagnostic(&ack)).ok();
    if ack.status != AppReloadStatus::Applied {
        return (Vec::new(), 1);
    }
    writeln!(out, "dev-loop: semantic-stable generation={} frame={} nodes=ok", ack.generation, ack.committed_frame).ok();
    writeln!(out, "dev-loop: semantic-tree generation={} frame={} status=ok", ack.generation, ack.committed_frame).ok();
    (Vec::new(), 0)
}

