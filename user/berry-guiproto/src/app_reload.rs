//! APP_RELOAD v1 on the dedicated svcctl debug channel.
//!
//! The frame is deliberately independent from `berry-psproto`: it carries only
//! an application identity, monotonic transaction coordinates and a BUI1 byte
//! payload.  Handles/capabilities are transported by the channel gift itself,
//! never encoded in this data frame.  All parsing is bounded, little-endian and
//! exact-length; malformed or trailing bytes are rejected rather than
//! truncated.

#![allow(clippy::len_without_is_empty)]

pub const APP_RELOAD_VERSION: u8 = 1;
pub const APP_RELOAD_REQUEST_MAGIC: [u8; 4] = *b"ARQ1";
pub const APP_RELOAD_ACK_MAGIC: [u8; 4] = *b"AAK1";

/// Wire capacity, not an extension of the registry's application id domain.
pub const APP_RELOAD_APP_ID_MAX: usize = 32;
/// Maximum diagnostic text in an ACK.
pub const APP_RELOAD_DIAGNOSTIC_MAX: usize = 96;
/// Maximum BUI payload accepted by one transaction frame.
pub const APP_RELOAD_PAYLOAD_MAX: usize = 64 * 1024;

pub const APP_RELOAD_REQUEST_HEADER_LEN: usize = 28;
pub const APP_RELOAD_ACK_HEADER_LEN: usize = 32;

/// APP_RELOAD status values.  Values are intentionally independent from
/// errno/ST_* domains in the other GUI protocols.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppReloadStatus {
    Applied = 0,
    BadFrame = 1,
    Unauthorized = 2,
    Stale = 3,
    Duplicate = 4,
    Busy = 5,
    Rejected = 6,
    Internal = 7,
}

impl AppReloadStatus {
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => Self::Applied,
            1 => Self::BadFrame,
            2 => Self::Unauthorized,
            3 => Self::Stale,
            4 => Self::Duplicate,
            5 => Self::Busy,
            6 => Self::Rejected,
            7 => Self::Internal,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppReloadRequest<'a> {
    pub request_id: u64,
    pub expected_generation: u64,
    pub app_id: &'a [u8],
    pub payload: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppReloadAck<'a> {
    pub request_id: u64,
    pub status: AppReloadStatus,
    pub generation: u64,
    /// Monotonic frame/present sequence committed with this transaction;
    /// rejected transactions report the previous committed frame.
    pub committed_frame: u64,
    pub diagnostic: &'a [u8],
}

pub use berry_manifest::valid_app_id;
const _: () = assert!(berry_manifest::ID_MAX <= APP_RELOAD_APP_ID_MAX);

fn le16(buf: &[u8], off: usize) -> Option<u16> {
    Some(u16::from_le_bytes(buf.get(off..off + 2)?.try_into().ok()?))
}
fn le32(buf: &[u8], off: usize) -> Option<u32> {
    Some(u32::from_le_bytes(buf.get(off..off + 4)?.try_into().ok()?))
}
fn le64(buf: &[u8], off: usize) -> Option<u64> {
    Some(u64::from_le_bytes(buf.get(off..off + 8)?.try_into().ok()?))
}

/// Encode a request into `out`; returns `None` for invalid identity/payload or
/// insufficient output space.  Header layout:
/// `[magic4][version][flags=0][app_len u16][request_id u64]
/// [expected_generation u64][payload_len u32][app_id][payload]`.
pub fn encode_app_reload_request(out: &mut [u8], req: &AppReloadRequest<'_>) -> Option<usize> {
    if !valid_app_id(req.app_id)
        || req.payload.len() > APP_RELOAD_PAYLOAD_MAX
        || req.request_id == 0
        || req.expected_generation > u64::MAX
    {
        return None;
    }
    let total = APP_RELOAD_REQUEST_HEADER_LEN
        .checked_add(req.app_id.len())?
        .checked_add(req.payload.len())?;
    let dst = out.get_mut(..total)?;
    dst[..4].copy_from_slice(&APP_RELOAD_REQUEST_MAGIC);
    dst[4] = APP_RELOAD_VERSION;
    dst[5] = 0;
    dst[6..8].copy_from_slice(&(req.app_id.len() as u16).to_le_bytes());
    dst[8..16].copy_from_slice(&req.request_id.to_le_bytes());
    dst[16..24].copy_from_slice(&req.expected_generation.to_le_bytes());
    dst[24..28].copy_from_slice(&(req.payload.len() as u32).to_le_bytes());
    let app_end = APP_RELOAD_REQUEST_HEADER_LEN + req.app_id.len();
    dst[APP_RELOAD_REQUEST_HEADER_LEN..app_end].copy_from_slice(req.app_id);
    dst[app_end..total].copy_from_slice(req.payload);
    Some(total)
}

/// Parse a request, borrowing its identity and payload from `buf`.
pub fn parse_app_reload_request(buf: &[u8]) -> Option<AppReloadRequest<'_>> {
    if buf.len() < APP_RELOAD_REQUEST_HEADER_LEN
        || buf[..4] != APP_RELOAD_REQUEST_MAGIC
        || buf[4] != APP_RELOAD_VERSION
        || buf[5] != 0
    {
        return None;
    }
    let app_len = usize::from(le16(buf, 6)?);
    let request_id = le64(buf, 8)?;
    let expected_generation = le64(buf, 16)?;
    let payload_len = usize::try_from(le32(buf, 24)?).ok()?;
    if request_id == 0
        || app_len == 0
        || app_len > APP_RELOAD_APP_ID_MAX
        || payload_len > APP_RELOAD_PAYLOAD_MAX
    {
        return None;
    }
    let app_start = APP_RELOAD_REQUEST_HEADER_LEN;
    let app_end = app_start.checked_add(app_len)?;
    let payload_end = app_end.checked_add(payload_len)?;
    if payload_end != buf.len() {
        return None;
    }
    let app_id = buf.get(app_start..app_end)?;
    if !valid_app_id(app_id) {
        return None;
    }
    Some(AppReloadRequest {
        request_id,
        expected_generation,
        app_id,
        payload: buf.get(app_end..payload_end)?,
    })
}

/// Encode an ACK.  Diagnostic is UTF-8/text policy for the caller; the codec
/// only enforces the bounded byte length and exact frame shape.
pub fn encode_app_reload_ack(out: &mut [u8], ack: &AppReloadAck<'_>) -> Option<usize> {
    if ack.request_id == 0 || ack.diagnostic.len() > APP_RELOAD_DIAGNOSTIC_MAX {
        return None;
    }
    let total = APP_RELOAD_ACK_HEADER_LEN.checked_add(ack.diagnostic.len())?;
    let dst = out.get_mut(..total)?;
    dst[..4].copy_from_slice(&APP_RELOAD_ACK_MAGIC);
    dst[4] = APP_RELOAD_VERSION;
    dst[5] = ack.status as u8;
    dst[6..8].copy_from_slice(&(ack.diagnostic.len() as u16).to_le_bytes());
    dst[8..16].copy_from_slice(&ack.request_id.to_le_bytes());
    dst[16..24].copy_from_slice(&ack.generation.to_le_bytes());
    dst[24..32].copy_from_slice(&ack.committed_frame.to_le_bytes());
    dst[APP_RELOAD_ACK_HEADER_LEN..total].copy_from_slice(ack.diagnostic);
    Some(total)
}

pub fn parse_app_reload_ack(buf: &[u8]) -> Option<AppReloadAck<'_>> {
    if buf.len() < APP_RELOAD_ACK_HEADER_LEN
        || buf[..4] != APP_RELOAD_ACK_MAGIC
        || buf[4] != APP_RELOAD_VERSION
    {
        return None;
    }
    let status = AppReloadStatus::from_u8(buf[5])?;
    let diag_len = usize::from(le16(buf, 6)?);
    let request_id = le64(buf, 8)?;
    let generation = le64(buf, 16)?;
    let committed_frame = le64(buf, 24)?;
    if request_id == 0 || diag_len > APP_RELOAD_DIAGNOSTIC_MAX {
        return None;
    }
    let end = APP_RELOAD_ACK_HEADER_LEN.checked_add(diag_len)?;
    if end != buf.len() {
        return None;
    }
    Some(AppReloadAck {
        request_id,
        status,
        generation,
        committed_frame,
        diagnostic: buf.get(APP_RELOAD_ACK_HEADER_LEN..end)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_golden_and_roundtrip() {
        let req = AppReloadRequest {
            request_id: 0x0102_0304_0506_0708,
            expected_generation: 0x1112_1314_1516_1718,
            app_id: b"APPDEMO",
            payload: b"BUI1\x01\x00\x01\x00\x01\x02\x00ok",
        };
        let mut out = [0u8; 128];
        let n = encode_app_reload_request(&mut out, &req).unwrap();
        assert_eq!(&out[..4], b"ARQ1");
        assert_eq!(out[4], 1);
        assert_eq!(&out[8..16], &0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(parse_app_reload_request(&out[..n]), Some(req));
    }

    #[test]
    fn request_rejection_matrix() {
        let req = AppReloadRequest {
            request_id: 1,
            expected_generation: 0,
            app_id: b"APP",
            payload: b"BUI1",
        };
        let mut out = [0u8; 64];
        let n = encode_app_reload_request(&mut out, &req).unwrap();
        for cut in 0..n {
            assert!(parse_app_reload_request(&out[..cut]).is_none());
        }
        assert!(parse_app_reload_request(&out[..n + 1]).is_none());
        let mut alias = out;
        alias[APP_RELOAD_REQUEST_HEADER_LEN + req.app_id.len() - 1] = b'.';
        assert!(parse_app_reload_request(&alias[..n]).is_none());
        for app_id in [b"APP.".as_slice(), b"a..", b".APP", b"APP TEST", &[b'A'; 25]] {
            assert!(encode_app_reload_request(&mut out, &AppReloadRequest { app_id, ..req }).is_none());
        }
        let mut bad = out;
        bad[5] = 1;
        assert!(parse_app_reload_request(&bad[..n]).is_none());
        let mut bad = out;
        bad[6] = 0;
        bad[7] = 0;
        assert!(parse_app_reload_request(&bad[..n]).is_none());
        assert!(
            encode_app_reload_request(&mut out, &AppReloadRequest { app_id: b"", ..req }).is_none()
        );
        assert!(encode_app_reload_request(
            &mut out,
            &AppReloadRequest {
                app_id: b"A/B",
                ..req
            }
        )
        .is_none());
    }

    #[test]
    fn ack_golden_and_rejection_matrix() {
        let ack = AppReloadAck {
            request_id: 7,
            status: AppReloadStatus::Applied,
            generation: 3,
            committed_frame: 9,
            diagnostic: b"committed",
        };
        let mut out = [0u8; 128];
        let n = encode_app_reload_ack(&mut out, &ack).unwrap();
        assert_eq!(&out[..4], b"AAK1");
        assert_eq!(parse_app_reload_ack(&out[..n]), Some(ack));
        for cut in 0..n {
            assert!(parse_app_reload_ack(&out[..cut]).is_none());
        }
        let mut bad = out;
        bad[5] = 0xff;
        assert!(parse_app_reload_ack(&bad[..n]).is_none());
        let mut bad = out;
        bad[6] = 0xff;
        bad[7] = 0xff;
        assert!(parse_app_reload_ack(&bad[..n]).is_none());
    }
}
