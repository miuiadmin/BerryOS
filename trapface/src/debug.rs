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

/// `BRK #imm16` immediate used by the BerryOS software-breakpoint target.
///
/// The kernel trap path only consumes an EL0 `BRK` carrying exactly this
/// immediate; every other BRK (kernel `brk #0x42` self-tests, userland traps)
/// keeps its historical policy.  `0xF000` is outside the immediates the
/// in-tree ktest/asm templates use.
pub const SOFTWARE_BREAKPOINT_IMM: u16 = 0xf000;

/// AArch64 PSTATE.SS bit as it appears in an exception frame's SPSR.
///
/// The kernel only sets this bit after the explicit debug gift has opened the
/// RSP channel.  Keeping the bit definition in trapface prevents the trap
/// handler and the host-facing target from inventing different single-step
/// encodings.
pub const PSTATE_SS: u64 = 1 << 21;

/// The architectural instruction emitted for `BRK #imm16`.
#[inline]
pub const fn brk_instruction(imm: u16) -> u32 {
    0xd420_0000 | ((imm as u32) << 5)
}

/// A tiny, allocation-free software-breakpoint table.  It records the word
/// replaced at each address so the kernel can restore it before a continue or
/// single-step.  Hardware breakpoints/watchpoints deliberately have no write
/// path here; they remain decode-only in v1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoftwareBreakpoint {
    pub addr: u64,
    pub original: u32,
    pub imm: u16,
    pub enabled: bool,
}

impl SoftwareBreakpoint {
    pub const EMPTY: Self = Self { addr: 0, original: 0, imm: 0, enabled: false };
}

pub const SOFTWARE_BREAKPOINTS: usize = 8;

/// The word the target plants for a software breakpoint (`BRK #0xF000`).
pub const SOFTWARE_BREAKPOINT_WORD: u32 = brk_instruction(SOFTWARE_BREAKPOINT_IMM);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SoftwareBreakpointTable {
    slots: [SoftwareBreakpoint; SOFTWARE_BREAKPOINTS],
}

impl Default for SoftwareBreakpointTable {
    fn default() -> Self {
        Self { slots: [SoftwareBreakpoint::EMPTY; SOFTWARE_BREAKPOINTS] }
    }
}

impl SoftwareBreakpointTable {
    pub const fn new() -> Self {
        Self { slots: [SoftwareBreakpoint::EMPTY; SOFTWARE_BREAKPOINTS] }
    }

    pub const fn slots(&self) -> &[SoftwareBreakpoint; SOFTWARE_BREAKPOINTS] {
        &self.slots
    }

    /// Reserve an address and remember the instruction that will be replaced.
    /// The caller performs the actual user-page write and cache maintenance.
    pub fn insert(&mut self, addr: u64, original: u32, imm: u16) -> bool {
        if addr & 3 != 0 || self.slots.iter().any(|s| s.enabled && s.addr == addr) {
            return false;
        }
        let Some(slot) = self.slots.iter_mut().find(|s| !s.enabled && s.addr == 0) else {
            return false;
        };
        *slot = SoftwareBreakpoint { addr, original, imm, enabled: true };
        true
    }

    /// Mark a breakpoint as temporarily restored for a step/continue.  It is
    /// retained so the trap handler can re-arm it after a single-step stop.
    pub fn suspend(&mut self, addr: u64) -> Option<u32> {
        let slot = self.slots.iter_mut().find(|s| s.enabled && s.addr == addr)?;
        slot.enabled = false;
        Some(slot.original)
    }

    pub fn rearm(&mut self, addr: u64) -> Option<u32> {
        let slot = self.slots.iter_mut().find(|s| !s.enabled && s.addr == addr)?;
        slot.enabled = true;
        Some(brk_instruction(slot.imm))
    }

    /// Remove a breakpoint permanently, returning the saved instruction.
    pub fn remove(&mut self, addr: u64) -> Option<u32> {
        let i = self.slots.iter().position(|s| s.addr == addr && s.addr != 0)?;
        let original = self.slots[i].original;
        self.slots[i] = SoftwareBreakpoint::EMPTY;
        Some(original)
    }

    pub fn find(&self, addr: u64) -> Option<SoftwareBreakpoint> {
        self.slots.iter().copied().find(|s| s.addr == addr && s.addr != 0)
    }

    /// Is there an armed breakpoint exactly at `addr`?  A suspended entry
    /// (restored for a step-over) does not count.
    pub fn active_at(&self, addr: u64) -> bool {
        self.slots.iter().any(|s| s.enabled && s.addr == addr)
    }
}

#[inline]
pub const fn enable_single_step(spsr: u64) -> u64 {
    spsr | PSTATE_SS
}

#[inline]
pub const fn disable_single_step(spsr: u64) -> u64 {
    spsr & !PSTATE_SS
}

#[inline]
pub const fn single_step_enabled(spsr: u64) -> bool {
    spsr & PSTATE_SS != 0
}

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

    #[test]
    fn software_breakpoint_table_and_single_step_bits() {
        let mut table = SoftwareBreakpointTable::new();
        assert!(table.insert(0x4000, 0xd503_201f, 7));
        assert_eq!(table.find(0x4000).unwrap().original, 0xd503_201f);
        assert!(table.active_at(0x4000) && !table.active_at(0x4004));
        assert_eq!(table.suspend(0x4000), Some(0xd503_201f));
        assert!(!table.find(0x4000).unwrap().enabled);
        assert!(!table.active_at(0x4000), "a suspended entry is not armed");
        assert_eq!(table.rearm(0x4000), Some(brk_instruction(7)));
        assert!(table.active_at(0x4000));
        assert_eq!(table.remove(0x4000), Some(0xd503_201f));
        assert!(table.find(0x4000).is_none());
        assert_eq!(brk_instruction(0x1234), 0xd422_4680);
        assert_eq!(SOFTWARE_BREAKPOINT_WORD, 0xd43e_0000);
        assert!(!table.insert(0x4002, 0, 0), "unaligned address refused");
        assert!(single_step_enabled(enable_single_step(0)));
        assert!(!single_step_enabled(disable_single_step(PSTATE_SS)));
    }
}
