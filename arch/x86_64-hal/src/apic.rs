//! x86 固定投递 IPI 的物理路由。构造时验证固件映射，派发时只遍历目标核。
//! 本模块生成 ICR 字，不做 MMIO/MSR 写，也不假设 IDT 或本地 APIC 已经上线。
use crate::{gic, smp::MAX_CPUS};

pub mod madt;

/// 设备臂必须先安装这两扇 IDT 门。避开异常、PIC IRQ 和 spurious 0xff。
pub const RESCHEDULE_VECTOR: u8 = 0xe1;
pub const TLB_SHOOTDOWN_VECTOR: u8 = 0xe2;
const LEVEL_ASSERT: u32 = 1 << 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    XApic,
    X2Apic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteError {
    InvalidCpu(usize),
    DuplicateCpu(usize),
    DuplicateDestination(u32),
    InvalidDestination(u32),
    MissingCpus(u32),
    UnknownSgi(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icr {
    /// 必须在同一个不可被本地 ICR 写入打断的窗口内先 high 后 low。
    XApic { high: u32, low: u32 },
    X2Apic(u64),
}

#[derive(Debug)]
pub struct ApicMap {
    mode: Mode,
    mapped: u32,
    ids: [u32; MAX_CPUS],
}

impl ApicMap {
    /// 物理目的地址不是 CPU 下标；未知或未映射的核不返回广播地址。
    pub fn physical_id(&self, cpu: usize) -> Option<u32> {
        self.ids.get(cpu).copied().filter(|id| *id != u32::MAX)
    }
    /// `(logical_cpu, physical_apic_id)`。逻辑核号可稀疏；ID 0 是有效目标，不是空槽。
    /// 禁止广播地址。xAPIC 遇到 8 位以上的地址必须显式改用 x2APIC，不能截位。
    pub fn new(mode: Mode, entries: &[(usize, u32)]) -> Result<Self, RouteError> {
        let mut map = Self { mode, mapped: 0, ids: [u32::MAX; MAX_CPUS] };
        for &(cpu, id) in entries {
            if cpu >= MAX_CPUS {
                return Err(RouteError::InvalidCpu(cpu));
            }
            if map.mapped & (1 << cpu) != 0 {
                return Err(RouteError::DuplicateCpu(cpu));
            }
            if id == u32::MAX || (mode == Mode::XApic && id >= 0xff) {
                return Err(RouteError::InvalidDestination(id));
            }
            if map.ids.contains(&id) {
                return Err(RouteError::DuplicateDestination(id));
            }
            map.ids[cpu] = id;
            map.mapped |= 1 << cpu;
        }
        Ok(map)
    }

    /// 先检查整批目标再产生第一条命令，避免对一半的 TLB 目标发出 IPI 才发现缺表。
    /// 迭代顺序按逻辑核号升序，与回执位图一一对应。空路由不产生硬件写。
    pub fn commands(&self, route: gic::IpiRoute) -> Result<impl Iterator<Item = (usize, Icr)> + '_, RouteError> {
        let vector = match route.sgi {
            gic::SGI_RESCHEDULE => RESCHEDULE_VECTOR,
            gic::SGI_TLB_SHOOTDOWN => TLB_SHOOTDOWN_VECTOR,
            other => return Err(RouteError::UnknownSgi(other)),
        };
        let mut mask = route.destinations;
        let missing = mask & !self.mapped;
        if missing != 0 {
            return Err(RouteError::MissingCpus(missing));
        }
        // Delivery=Fixed，Destination=Physical，Trigger=Edge，Shorthand=None。
        let low = LEVEL_ASSERT | u32::from(vector);
        Ok(core::iter::from_fn(move || {
            if mask == 0 {
                return None;
            }
            let cpu = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            let id = self.ids[cpu];
            let cmd = match self.mode {
                Mode::XApic => Icr::XApic { high: id << 24, low },
                Mode::X2Apic => Icr::X2Apic((u64::from(id) << 32) | u64::from(low)),
            };
            Some((cpu, cmd))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gic::{route, SgiTarget};

    #[test]
    fn sparse_others_uses_firmware_ids_and_full_vectors() {
        let map = ApicMap::new(Mode::XApic, &[(31, 0), (4, 0x6a), (0, 0xfe)]).unwrap();
        let mask = 0x8000_0011;
        let mut cmds = map.commands(route(1, SgiTarget::Others, mask, 4)).unwrap();
        assert_eq!(cmds.next(), Some((0, Icr::XApic { high: 0xfe00_0000, low: 0x40e1 })));
        assert_eq!(cmds.next(), Some((31, Icr::XApic { high: 0, low: 0x40e1 })));
        assert_eq!(cmds.next(), None);
        let one = map.commands(route(2, SgiTarget::List(0x12), mask, 0)).unwrap().next();
        assert_eq!(one, Some((4, Icr::XApic { high: 0x6a00_0000, low: 0x40e2 })));
        assert_eq!(map.commands(route(2, SgiTarget::Others, 1, 0)).unwrap().count(), 0);
    }

    #[test]
    fn x2apic_preserves_full_id_and_distinguishes_low_byte_aliases() {
        let map = ApicMap::new(Mode::X2Apic, &[(1, 0xff), (7, 0xf000_01ff)]).unwrap();
        let mut cmds = map.commands(route(0x12, SgiTarget::List(u32::MAX), 0x82, 7)).unwrap();
        assert_eq!(cmds.next(), Some((1, Icr::X2Apic(0x0000_00ff_0000_40e2))));
        assert_eq!(cmds.next(), Some((7, Icr::X2Apic(0xf000_01ff_0000_40e2))));
        assert_eq!(cmds.next(), None);
    }

    #[test]
    fn malformed_or_partial_routes_never_start_delivery() {
        for (mode, id) in [(Mode::XApic, 0xff), (Mode::XApic, 0x101), (Mode::X2Apic, u32::MAX)] {
            assert_eq!(ApicMap::new(mode, &[(0, id)]).unwrap_err(), RouteError::InvalidDestination(id));
        }
        assert_eq!(ApicMap::new(Mode::XApic, &[(32, 0)]).unwrap_err(), RouteError::InvalidCpu(32));
        assert_eq!(ApicMap::new(Mode::XApic, &[(0, 1), (0, 2)]).unwrap_err(), RouteError::DuplicateCpu(0));
        assert_eq!(ApicMap::new(Mode::XApic, &[(0, 1), (1, 1)]).unwrap_err(), RouteError::DuplicateDestination(1));
        let map = ApicMap::new(Mode::XApic, &[(0, 2)]).unwrap();
        assert!(matches!(map.commands(route(1, SgiTarget::List(9), 9, 0)), Err(RouteError::MissingCpus(8))));
        assert!(matches!(map.commands(route(3, SgiTarget::Self_, 1, 0)), Err(RouteError::UnknownSgi(3))));
    }
}
