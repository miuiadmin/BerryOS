//! `berry-trapface::debug` —— AArch64 硬件/软件断点、单步、观察点解码与 104B 调试停止帧。
//!
//! 对齐十维整顿方向 6（极速热重载与断点调试链路）：
//! - 在不改变 `crate::EcKind` 十三类内态与既有分类合同的前提下，补齐 ARMv8
//!   调试异常 EC 族（`0x30..=0x35` 与 `0x3C BRK`）与 `ISS[15:0]` 立即数解码；
//! - 提供固定 104B `DebugStopRecord`（对齐 `berry-cbox` 单条槽位字节幅），零分配、
//!   零 `unsafe`，可直接由内核异常路径序列化上报异常调试通道或黑匣子。

pub const EC_HW_BP_LOWER: u32 = 0x30;
pub const EC_HW_BP_CUR: u32 = 0x31;
pub const EC_SW_STEP_LOWER: u32 = 0x32;
pub const EC_SW_STEP_CUR: u32 = 0x33;
pub const EC_WATCHPT_LOWER: u32 = 0x34;
pub const EC_WATCHPT_CUR: u32 = 0x35;
pub const EC_BRK_AARCH64: u32 = 0x3c;

/// AArch64 `BRK #imm16` 在 `ESR_EL1.ISS[15:0]` 的立即数提取（`0..=65535`）。
#[inline]
pub const fn brk_imm(esr: u64) -> u16 {
    (esr & 0xffff) as u16
}

/// 判断是否属于 AArch64 调试控制面 EC（断点/单步/观察点/BRK）。
#[inline]
pub const fn is_debug_ec(ec: u32) -> bool {
    matches!(
        ec,
        EC_HW_BP_LOWER
            | EC_HW_BP_CUR
            | EC_SW_STEP_LOWER
            | EC_SW_STEP_CUR
            | EC_WATCHPT_LOWER
            | EC_WATCHPT_CUR
            | EC_BRK_AARCH64
    )
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DebugStopKind {
    SoftwareBreakpoint = 1,
    HardwareBreakpoint = 2,
    SingleStep = 3,
    Watchpoint = 4,
    Fault = 5,
}

impl DebugStopKind {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::SoftwareBreakpoint),
            2 => Some(Self::HardwareBreakpoint),
            3 => Some(Self::SingleStep),
            4 => Some(Self::Watchpoint),
            5 => Some(Self::Fault),
            _ => None,
        }
    }
}

#[inline]
pub const fn classify_debug_stop(esr: u64) -> DebugStopKind {
    match crate::ec_of(esr) {
        EC_BRK_AARCH64 => DebugStopKind::SoftwareBreakpoint,
        EC_HW_BP_LOWER | EC_HW_BP_CUR => DebugStopKind::HardwareBreakpoint,
        EC_SW_STEP_LOWER | EC_SW_STEP_CUR => DebugStopKind::SingleStep,
        EC_WATCHPT_LOWER | EC_WATCHPT_CUR => DebugStopKind::Watchpoint,
        _ => DebugStopKind::Fault,
    }
}

/// 104B 调试停止记录（对齐 `berry-cbox` 104B 槽位宽度）：
/// `[magic=0x44535450 "DSTP" 4B][kind 1B][from_el0 1B][brk_imm 2B]`
/// `[pc 8B][sp 8B][esr 8B][far 8B][x0..x7 64B]` = 104B。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DebugStopRecord {
    pub kind: DebugStopKind,
    pub from_el0: bool,
    pub brk_imm: u16,
    pub pc: u64,
    pub sp: u64,
    pub esr: u64,
    pub far: u64,
    pub x: [u64; 8],
}

impl DebugStopRecord {
    pub const WIRE_MAGIC: [u8; 4] = *b"DSTP";
    pub const WIRE_LEN: usize = 104;

    pub fn from_trap(pc: u64, sp: u64, esr: u64, far: u64, from_el0: bool, x: [u64; 8]) -> Self {
        let kind = classify_debug_stop(esr);
        let imm = if kind == DebugStopKind::SoftwareBreakpoint {
            brk_imm(esr)
        } else {
            0
        };
        Self {
            kind,
            from_el0,
            brk_imm: imm,
            pc,
            sp,
            esr,
            far,
            x,
        }
    }

    pub fn encode(&self, out: &mut [u8; Self::WIRE_LEN]) {
        out[0..4].copy_from_slice(&Self::WIRE_MAGIC);
        out[4] = self.kind as u8;
        out[5] = u8::from(self.from_el0);
        out[6..8].copy_from_slice(&self.brk_imm.to_le_bytes());
        out[8..16].copy_from_slice(&self.pc.to_le_bytes());
        out[16..24].copy_from_slice(&self.sp.to_le_bytes());
        out[24..32].copy_from_slice(&self.esr.to_le_bytes());
        out[32..40].copy_from_slice(&self.far.to_le_bytes());
        for (i, reg) in self.x.iter().enumerate() {
            let s = 40 + i * 8;
            out[s..s + 8].copy_from_slice(&reg.to_le_bytes());
        }
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() != Self::WIRE_LEN || buf[0..4] != Self::WIRE_MAGIC {
            return None;
        }
        let kind = DebugStopKind::from_u8(buf[4])?;
        let from_el0 = match buf[5] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let brk_imm = u16::from_le_bytes([buf[6], buf[7]]);
        let u64_at = |o: usize| {
            u64::from_le_bytes([
                buf[o],
                buf[o + 1],
                buf[o + 2],
                buf[o + 3],
                buf[o + 4],
                buf[o + 5],
                buf[o + 6],
                buf[o + 7],
            ])
        };
        let mut x = [0u64; 8];
        for (i, dst) in x.iter_mut().enumerate() {
            *dst = u64_at(40 + i * 8);
        }
        Some(Self {
            kind,
            from_el0,
            brk_imm,
            pc: u64_at(8),
            sp: u64_at(16),
            esr: u64_at(24),
            far: u64_at(32),
            x,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_ec_classify_and_104b_wire_roundtrip() {
        let esr_brk = ((EC_BRK_AARCH64 as u64) << crate::EC_SHIFT) | 0xCAFE;
        assert!(is_debug_ec(EC_BRK_AARCH64));
        assert!(is_debug_ec(EC_SW_STEP_LOWER));
        assert!(is_debug_ec(EC_WATCHPT_LOWER));
        assert!(!is_debug_ec(crate::EC_SVC));
        assert_eq!(classify_debug_stop(esr_brk), DebugStopKind::SoftwareBreakpoint);
        assert_eq!(brk_imm(esr_brk), 0xCAFE);

        let esr_step = (EC_SW_STEP_LOWER as u64) << crate::EC_SHIFT;
        assert_eq!(classify_debug_stop(esr_step), DebugStopKind::SingleStep);

        let esr_wp = (EC_WATCHPT_LOWER as u64) << crate::EC_SHIFT;
        assert_eq!(classify_debug_stop(esr_wp), DebugStopKind::Watchpoint);

        let rec = DebugStopRecord::from_trap(
            0x4010_0080,
            0x7FFF_F000,
            esr_brk,
            0,
            true,
            [1, 2, 3, 4, 5, 6, 7, 8],
        );
        let mut wire = [0u8; DebugStopRecord::WIRE_LEN];
        rec.encode(&mut wire);
        assert_eq!(DebugStopRecord::decode(&wire), Some(rec));

        // 坏魔数 / 非法 bool / 截断全拒绝
        wire[5] = 2;
        assert_eq!(DebugStopRecord::decode(&wire), None);
        assert_eq!(DebugStopRecord::decode(&wire[..103]), None);
    }
}
