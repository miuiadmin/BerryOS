//! `berry-lifecycle::warm` —— 热重启状态 VMO 校验封包（不修改已冻结的 32B `BTMB` v1 头）。
//!
//! 对齐硬裁决 #5：Rust 代码热更新走「编成合规静态 ELF → `svcmgr` 温重启 →
//! `berry-lifecycle` 状态 VMO 恢复」；跨版本/跨结构体布局变更时以 `abi_revision`
//! 与 `schema_epoch` 强校验，防止误把旧版内存布局强塞进新编译 ELF。

use crate::crc32;

pub const WARM_MAGIC: [u8; 4] = *b"BWRM";
pub const WARM_HEAD_LEN: usize = 16;
pub const WARM_FLAG_DEBUGGABLE: u16 = 1 << 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarmReloadMeta {
    pub abi_revision: u16,
    pub flags: u16,
    pub schema_epoch: u32,
    pub payload_crc32: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WarmHandoffVerdict<'a> {
    RestoreOk(&'a [u8]),
    ColdResetAbiMismatch { found: u16, expected: u16 },
    ColdResetSchemaDrift { found: u32, expected: u32 },
    ColdResetCorrupt,
}

pub fn encode_warm_handoff(
    out: &mut [u8],
    abi_revision: u16,
    flags: u16,
    schema_epoch: u32,
    payload: &[u8],
) -> Option<usize> {
    let total = WARM_HEAD_LEN.checked_add(payload.len())?;
    if out.len() < total {
        return None;
    }
    let crc = crc32(payload);
    out[0..4].copy_from_slice(&WARM_MAGIC);
    out[4..6].copy_from_slice(&abi_revision.to_le_bytes());
    out[6..8].copy_from_slice(&flags.to_le_bytes());
    out[8..12].copy_from_slice(&schema_epoch.to_le_bytes());
    out[12..16].copy_from_slice(&crc.to_le_bytes());
    out[WARM_HEAD_LEN..total].copy_from_slice(payload);
    Some(total)
}

pub fn verify_warm_handoff(
    blob: &[u8],
    expected_abi: u16,
    expected_epoch: u32,
) -> WarmHandoffVerdict<'_> {
    if blob.len() < WARM_HEAD_LEN || blob[0..4] != WARM_MAGIC {
        return WarmHandoffVerdict::ColdResetCorrupt;
    }
    let abi = u16::from_le_bytes([blob[4], blob[5]]);
    let epoch = u32::from_le_bytes([blob[8], blob[9], blob[10], blob[11]]);
    let want_crc = u32::from_le_bytes([blob[12], blob[13], blob[14], blob[15]]);
    let payload = &blob[WARM_HEAD_LEN..];
    if crc32(payload) != want_crc {
        return WarmHandoffVerdict::ColdResetCorrupt;
    }
    if abi != expected_abi {
        return WarmHandoffVerdict::ColdResetAbiMismatch {
            found: abi,
            expected: expected_abi,
        };
    }
    if epoch != expected_epoch {
        return WarmHandoffVerdict::ColdResetSchemaDrift {
            found: epoch,
            expected: expected_epoch,
        };
    }
    WarmHandoffVerdict::RestoreOk(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_handoff_roundtrip_and_drift_guards() {
        let mut buf = [0u8; 64];
        let payload = b"cursor=42;scroll=120";
        let n = encode_warm_handoff(&mut buf, 1, WARM_FLAG_DEBUGGABLE, 7, payload).unwrap();

        assert_eq!(
            verify_warm_handoff(&buf[..n], 1, 7),
            WarmHandoffVerdict::RestoreOk(payload)
        );
        assert_eq!(
            verify_warm_handoff(&buf[..n], 2, 7),
            WarmHandoffVerdict::ColdResetAbiMismatch {
                found: 1,
                expected: 2
            }
        );
        assert_eq!(
            verify_warm_handoff(&buf[..n], 1, 8),
            WarmHandoffVerdict::ColdResetSchemaDrift {
                found: 7,
                expected: 8
            }
        );
        buf[n - 1] ^= 0x01;
        assert_eq!(
            verify_warm_handoff(&buf[..n], 1, 7),
            WarmHandoffVerdict::ColdResetCorrupt
        );
        assert_eq!(
            verify_warm_handoff(&buf[..8], 1, 7),
            WarmHandoffVerdict::ColdResetCorrupt
        );
    }
}
