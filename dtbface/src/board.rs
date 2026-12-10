//! 板级平台与早期串口抽象单源（`#![no_std]`，零依赖）。
//!
//! 对齐四层单向板级解耦契约（硬裁决 #1）：
//! - `arch/aarch64` 与各 `soc/*` crate 共享 [`BoardDesc`]、[`EarlyConsole`] 与 [`MmioBus`]；
//! - `MmioBus` 注入把真实 `unsafe` 物理访问收敛在 `arch/aarch64`，使各 SoC crate 在宿主机零 `unsafe` 可测。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PsciConduit {
    Hvc,
    Smc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GicVersion {
    V2,
    V3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardDesc {
    pub id: &'static str,
    pub soc: &'static str,
    pub uart_base: usize,
    pub gic_dist_base: usize,
    pub gic_redist_base: usize,
    pub psci: PsciConduit,
    pub gic: GicVersion,
    pub dma_coherent: bool,
    pub cache_line_bytes: usize,
    pub timer_freq_fallback_hz: u64,
}

pub trait EarlyConsole {
    fn putc(&self, byte: u8);
    fn puts(&self, bytes: &[u8]) {
        for &b in bytes {
            self.putc(b);
        }
    }
    fn flush(&self) {}
}

pub trait MmioBus {
    fn read32(&self, off: usize) -> u32;
    fn write32(&self, off: usize, val: u32);
}

pub const QEMU_VIRT_BOARD: BoardDesc = BoardDesc {
    id: "qemu-virt",
    soc: "qemu-virt",
    uart_base: 0x0900_0000,
    gic_dist_base: 0x0800_0000,
    gic_redist_base: 0x080A_0000,
    psci: PsciConduit::Hvc,
    gic: GicVersion::V2,
    dma_coherent: true,
    cache_line_bytes: 64,
    timer_freq_fallback_hz: 62_500_000,
};
