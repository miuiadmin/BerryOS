//! Serial evidence for the existing UserDebug adapters, not an IPC protocol.
//! Read the committed session, never the request buffer or a host-side file.
use berry_guiproto::app_reload::{AppReloadAck, AppReloadStatus};
use berry_svcctl::GuestAppReloadSession;
use std::io::{self, Write};

pub(super) fn emit(
    out: &mut impl Write,
    session: &GuestAppReloadSession<'_>,
    ack: &AppReloadAck<'_>,
) -> io::Result<bool> {
    use AppReloadStatus::*;
    let status = match ack.status {
        Applied => "applied",
        BadFrame => "bad-frame",
        Unauthorized => "unauthorized",
        Stale => "stale",
        Duplicate => "duplicate",
        Busy => "busy",
        Rejected => "rejected",
        Internal => "internal",
    };
    writeln!(out, "APP_RELOAD ACK request={} status={} generation={} committed_frame={} diagnostic={}",
        ack.request_id, status, ack.generation, ack.committed_frame,
        core::str::from_utf8(ack.diagnostic).unwrap_or("invalid-diagnostic"))?;
    if !matches!(ack.status, Applied | Stale | Rejected) {
        return Ok(false);
    }
    let active = session.snapshot();
    if session.last_request_id() != ack.request_id || active.generation != ack.generation
        || session.committed_frame() != ack.committed_frame || !berry_svcctl::validate_bui_tlv(active.bytes)
    {
        return Ok(false);
    }
    let nodes = u16::from_le_bytes([active.bytes[6], active.bytes[7]]);
    let digest = berry_crypto::sha256::digest(active.bytes);
    let mut hex = [0u8; 64];
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    for (pair, byte) in hex.chunks_exact_mut(2).zip(digest) {
        pair[0] = DIGITS[(byte >> 4) as usize];
        pair[1] = DIGITS[(byte & 15) as usize];
    }
    writeln!(out, "dev-loop: active request={} generation={} frame={} nodes={} bytes={} sha256={}",
        ack.request_id, active.generation, session.committed_frame(), nodes, active.bytes.len(),
        core::str::from_utf8(&hex).expect("hex digits"))?;
    if ack.status != Applied {
        return Ok(false);
    }
    writeln!(out, "dev-loop: semantic-stable generation={} frame={} nodes=ok",
        active.generation, session.committed_frame())?;
    Ok(true)
}
