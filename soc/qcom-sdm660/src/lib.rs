//! `soc/qcom-sdm660` —— 高通 SDM660（OPPO R11s）Stage 0–2 板级底座（`#![no_std]`，零 `unsafe`）。
//!
//! 对齐 `tools/boards/qcom-sdm660-r11s.toml`：
//! - `entry_el = "el1"`（QHEE 独占 EL2），`psci_conduit = Smc`，`gic_version = V3`；
//! - `dma_coherent = false`，`cache_line_bytes = 64`，`timer_freq_fallback_hz = 19_200_000`；
//! - 物理基址标注为参考引导坐标，真机启动期一切 DRAM 与 `/reserved-memory` `no-map`
//!   均经 [`sanitize_sdm660_dram`] 从运行时 ABL DTB 实采解析。

#![cfg_attr(not(test), no_std)]

use berry_dtbface::board::{BoardDesc, EarlyConsole, GicVersion, MmioBus, PsciConduit};
use berry_dtbface::{
    parse_dram_regions, parse_nomap_regions, subtract_nomap, EarlyPlatformPlan, EarlyPsciMethod,
    EarlyUartKind, MemRegion, MAX_DRAM_REGIONS,
};

/// OPPO R11s (Qualcomm SDM660) 板级描述符（与 `tools/boards/qcom-sdm660-r11s.toml` 同步）。
pub const SDM660_R11S_BOARD: BoardDesc = BoardDesc {
    id: "qcom-sdm660-r11s",
    soc: "qcom-sdm660",
    uart_base: 0x0c1b_0000,
    gic_dist_base: 0x17a0_0000,
    gic_redist_base: 0x17a6_0000,
    psci: PsciConduit::Smc,
    gic: GicVersion::V3,
    dma_coherent: false,
    cache_line_bytes: 64,
    timer_freq_fallback_hz: 19_200_000,
};

// ---- QUP UARTDM 早期串口（Stage 1 盲测或焊点调试） ----
pub const UARTDM_NCF_TX: usize = 0x040;
pub const UARTDM_SR: usize = 0x0A4;
pub const UARTDM_TF: usize = 0x100;
pub const UARTDM_SR_TXRDY: u32 = 1 << 2;
pub const UARTDM_SR_TXEMT: u32 = 1 << 3;
const TX_SPIN_CAP: usize = 65_536;

/// Runtime SDM660 resources selected from the ABL DTB.  The static board
/// descriptor above remains a packaging fallback; this value is the only one
/// accepted by the Stage 1 runtime path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sdm660Runtime {
    pub uart_base: u64,
    pub gicd_base: u64,
    pub gicr_base: u64,
    pub timer_frequency_hz: Option<u64>,
    pub psci: Option<PsciConduit>,
}

pub fn select_runtime_resources(plan: &EarlyPlatformPlan) -> Option<Sdm660Runtime> {
    let uart = plan.uart?;
    if plan.uart_kind != Some(EarlyUartKind::UartDm) {
        return None;
    }
    let gicd = plan.gicd?;
    let gicr = plan.gicr?;
    Some(Sdm660Runtime {
        uart_base: uart.base,
        gicd_base: gicd.base,
        gicr_base: gicr.base,
        timer_frequency_hz: (plan.timer_frequency_hz != 0).then_some(plan.timer_frequency_hz),
        psci: plan.psci.map(|p| match p.method {
            EarlyPsciMethod::Smc => PsciConduit::Smc,
            EarlyPsciMethod::Hvc => PsciConduit::Hvc,
        }),
    })
}

/// 高通 QUP UARTDM 早期控制台（MMIO 经 [`MmioBus`] 注入，零 `unsafe` 可宿主机单测）。
pub struct QcomUartDm<'a, B: MmioBus> {
    bus: &'a B,
    base: usize,
}

impl<'a, B: MmioBus> QcomUartDm<'a, B> {
    pub const fn new(bus: &'a B) -> Self {
        Self { bus, base: 0 }
    }

    pub const fn with_base(bus: &'a B, base: usize) -> Self {
        Self { bus, base }
    }
}

impl<B: MmioBus> EarlyConsole for QcomUartDm<'_, B> {
    fn putc(&self, byte: u8) {
        if (self.bus.read32(self.base + UARTDM_SR) & UARTDM_SR_TXEMT) == 0 {
            let mut spins = 0usize;
            while (self.bus.read32(self.base + UARTDM_SR) & UARTDM_SR_TXRDY) == 0 {
                spins += 1;
                if spins >= TX_SPIN_CAP {
                    break;
                }
            }
        }
        self.bus.write32(self.base + UARTDM_NCF_TX, 1);
        self.bus.write32(self.base + UARTDM_TF, u32::from(byte));
    }

    fn flush(&self) {
        let mut spins = 0usize;
        while (self.bus.read32(self.base + UARTDM_SR) & UARTDM_SR_TXEMT) == 0 {
            spins += 1;
            if spins >= TX_SPIN_CAP {
                break;
            }
        }
    }
}

// ---- Stage 1 Ramoops 黑匣子环形缓冲 ----

pub const RAMOOPS_MAGIC: u32 = 0x4442_4742; // "DBGB"

/// Stage 1 跨热重启无串口黑匣子日志环（定长零分配，按写指针顺序回读）。
pub struct RamoopsRing<const CAP: usize> {
    magic: u32,
    head: usize,
    total_written: u64,
    buf: [u8; CAP],
}

impl<const CAP: usize> RamoopsRing<CAP> {
    pub const fn new() -> Self {
        Self {
            magic: RAMOOPS_MAGIC,
            head: 0,
            total_written: 0,
            buf: [0u8; CAP],
        }
    }

    pub const fn magic_ok(&self) -> bool {
        self.magic == RAMOOPS_MAGIC
    }

    pub const fn total_written(&self) -> u64 {
        self.total_written
    }

    pub fn write_bytes(&mut self, data: &[u8]) {
        if CAP == 0 {
            return;
        }
        for &b in data {
            self.buf[self.head] = b;
            self.head = (self.head + 1) % CAP;
            self.total_written = self.total_written.saturating_add(1);
        }
    }

    /// 按从旧到新顺序读取当前留存字节，返回写入 `out` 的长度。
    pub fn read_ordered(&self, out: &mut [u8]) -> usize {
        if CAP == 0 || !self.magic_ok() {
            return 0;
        }
        let avail = (self.total_written.min(CAP as u64)) as usize;
        let start = if self.total_written < CAP as u64 {
            0
        } else {
            self.head
        };
        let n = avail.min(out.len());
        for (i, dst) in out[..n].iter_mut().enumerate() {
            *dst = self.buf[(start + i) % CAP];
        }
        n
    }
}

/// 从真机 ABL DTB 解析多段 DRAM 并扣减所有 `/reserved-memory` `no-map` 保留区。
pub fn sanitize_sdm660_dram(dtb: &[u8], usable_out: &mut [MemRegion]) -> Option<usize> {
    let mut dram = [MemRegion { base: 0, size: 0 }; MAX_DRAM_REGIONS];
    let n_dram = parse_dram_regions(dtb, &mut dram)?;
    let mut nomap = [MemRegion { base: 0, size: 0 }; MAX_DRAM_REGIONS];
    let n_nomap = parse_nomap_regions(dtb, &mut nomap)?;
    Some(subtract_nomap(
        &dram[..n_dram],
        &nomap[..n_nomap],
        usable_out,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::RefCell;

    extern crate std;
    use std::vec::Vec;

    struct MockUartBus {
        writes: RefCell<Vec<(usize, u32)>>,
    }

    impl MmioBus for MockUartBus {
        fn read32(&self, off: usize) -> u32 {
            if off == UARTDM_SR {
                UARTDM_SR_TXRDY | UARTDM_SR_TXEMT
            } else {
                0
            }
        }

        fn write32(&self, off: usize, val: u32) {
            self.writes.borrow_mut().push((off, val));
        }
    }

    #[test]
    fn board_desc_matches_r11s_contract() {
        assert_eq!(SDM660_R11S_BOARD.id, "qcom-sdm660-r11s");
        assert_eq!(SDM660_R11S_BOARD.psci, PsciConduit::Smc);
        assert_eq!(SDM660_R11S_BOARD.gic, GicVersion::V3);
        assert!(!SDM660_R11S_BOARD.dma_coherent);
        assert_eq!(SDM660_R11S_BOARD.timer_freq_fallback_hz, 19_200_000);
    }

    #[test]
    fn qcom_uartdm_writes_ncf_tx_before_tf() {
        let bus = MockUartBus {
            writes: RefCell::new(Vec::new()),
        };
        let uart = QcomUartDm::new(&bus);
        uart.puts(b"OK");
        let w = bus.writes.borrow();
        assert_eq!(
            &*w,
            &[
                (UARTDM_NCF_TX, 1),
                (UARTDM_TF, b'O' as u32),
                (UARTDM_NCF_TX, 1),
                (UARTDM_TF, b'K' as u32),
            ]
        );
    }

    #[test]
    fn ramoops_ring_wraps_cleanly() {
        let mut ring = RamoopsRing::<8>::new();
        assert!(ring.magic_ok());
        ring.write_bytes(b"BOOT1");
        ring.write_bytes(b"23456");
        let mut out = [0u8; 8];
        let n = ring.read_ordered(&mut out);
        assert_eq!(n, 8);
        assert_eq!(&out[..n], b"OT123456");
    }

    #[test]
    fn sdm660_dram_subtracts_nomap_holes() {
        let dram = [MemRegion {
            base: 0x8000_0000,
            size: 0x8000_0000,
        }];
        let nomap = [
            MemRegion {
                base: 0x8580_0000,
                size: 0x0200_0000,
            }, // QHEE/TZ
            MemRegion {
                base: 0x8B00_0000,
                size: 0x0500_0000,
            }, // Modem PIL
        ];
        let mut out = [MemRegion { base: 0, size: 0 }; 8];
        let n = subtract_nomap(&dram, &nomap, &mut out);
        assert_eq!(n, 3);
        assert_eq!(
            out[0],
            MemRegion {
                base: 0x8000_0000,
                size: 0x0580_0000
            }
        );
        assert_eq!(
            out[1],
            MemRegion {
                base: 0x8780_0000,
                size: 0x0380_0000
            }
        );
        assert_eq!(
            out[2],
            MemRegion {
                base: 0x9000_0000,
                size: 0x7000_0000
            }
        );
    }

    #[test]
    fn runtime_resources_are_selected_from_dtb_plan() {
        let mut plan = EarlyPlatformPlan::empty();
        plan.uart = Some(berry_dtbface::RegRegion { base: 0x0c1f_0000, size: 0x1000 });
        plan.uart_kind = Some(EarlyUartKind::UartDm);
        plan.gicd = Some(berry_dtbface::RegRegion { base: 0x17a0_0000, size: 0x10000 });
        plan.gicr = Some(berry_dtbface::RegRegion { base: 0x17a6_0000, size: 0x200000 });
        plan.timer_frequency_hz = 19_200_000;
        plan.psci = Some(berry_dtbface::EarlyPsci { method: EarlyPsciMethod::Smc });
        let runtime = select_runtime_resources(&plan).expect("runtime DTB resources");
        assert_eq!(runtime.uart_base, 0x0c1f_0000);
        assert_eq!(runtime.gicd_base, 0x17a0_0000);
        assert_eq!(runtime.gicr_base, 0x17a6_0000);
        assert_eq!(runtime.timer_frequency_hz, Some(19_200_000));
        assert_eq!(runtime.psci, Some(PsciConduit::Smc));
    }
}
