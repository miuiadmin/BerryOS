//! Linux DT `operating-points-v2` 的 CPU 子集。仅用受引用的物理域；
//! 支持显式微瓦，或单电源电压与 dynamic-power-coefficient。无传感器推断。
use super::{trim_nul, u32_of, walk_from, CpuTopo, Visit, CPUS_MAX, DEPTH_MAX};
use crate::{prop_u64, rd32};

pub const TABLES: usize = 4;
pub const POINTS: usize = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Point {
    pub khz: u32,
    pub mw: u32,
    pub capacity: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Domain {
    pub mask: u32,
    pub count: usize,
    pub points: [Point; POINTS],
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Model {
    pub count: usize,
    pub domains: [Domain; TABLES],
    pub capacities: [u32; CPUS_MAX],
}

#[derive(Default)]
struct Row {
    disabled: bool,
    turbo: bool,
    hw_specific: bool,
    hz: Option<u64>,
    uv: Option<u32>,
    uw: Option<u32>,
    malformed: bool,
}

#[derive(Default, Clone, Copy)]
struct Header {
    phandle: Option<u32>,
    compatible: bool,
    shared: bool,
    disabled: bool,
    sealed: bool,
}

struct Scan {
    wanted: u32,
    coefficient: u32,
    parents: [Header; DEPTH_MAX],
    depth: Option<usize>,
    found: bool,
    shared: bool,
    row: Row,
    domain: Domain,
}

impl Scan {
    fn seal(&mut self, i: usize) -> Option<()> {
        let h = &mut self.parents[i];
        if h.sealed {
            return Some(());
        }
        h.sealed = true;
        if h.phandle != Some(self.wanted) {
            return Some(());
        }
        if self.found || !h.compatible || h.disabled {
            return None;
        }
        self.found = true;
        self.depth = Some(i);
        self.shared = h.shared;
        Some(())
    }

    fn finish_row(&mut self) -> Option<()> {
        let row = &self.row;
        if row.disabled || row.turbo {
            return Some(());
        }
        if row.hw_specific || row.malformed || self.domain.count == POINTS {
            return None;
        }
        let hz = row.hz?;
        // 频率向下取整，不向更高 OPP 借容量；归一到 kHz 后的冲突整表拒绝。
        let khz = u32::try_from(hz / 1000).ok()?;
        if khz == 0 {
            return None;
        }
        let mw = if let Some(uw) = row.uw {
            uw.div_ceil(1000)
        } else {
            // C [µW/MHz/V²] × f [kHz] × V [µV]² / 10^18 = mW。
            let uv = u128::from(row.uv?);
            let numerator = u128::from(self.coefficient) * u128::from(khz) * uv * uv;
            u32::try_from(numerator.div_ceil(1_000_000_000_000_000_000)).ok()?
        };
        if mw == 0 {
            return None;
        }
        let d = &mut self.domain;
        let at = d.points[..d.count]
            .binary_search_by_key(&khz, |p| p.khz)
            .err()?;
        d.points.copy_within(at..d.count, at + 1);
        d.points[at] = Point {
            khz,
            mw,
            capacity: 0,
        };
        d.count += 1;
        Some(())
    }
}

impl Visit for Scan {
    fn node(&mut self, depth: usize, _: &[u8]) -> Option<bool> {
        if depth != 0 {
            self.seal(depth - 1)?;
        }
        self.parents[depth] = Header {
            disabled: depth != 0 && self.parents[depth - 1].disabled,
            ..Header::default()
        };
        if self.depth.is_some_and(|base| depth == base + 1) {
            self.row = Row::default();
        }
        Some(true)
    }

    fn prop(&mut self, depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()> {
        let h = &mut self.parents[depth];
        if h.sealed {
            return None;
        } // DT 属性必须先于子节点
        let data = &dt[off..off + len];
        match name {
            b"phandle" | b"linux,phandle" => {
                let ph = u32_of(dt, off, len)?;
                if h.phandle.replace(ph).is_some_and(|old| old != ph) {
                    return None;
                }
            }
            b"compatible" => {
                h.compatible = data.split(|b| *b == 0).any(|c| c == b"operating-points-v2")
            }
            b"status" => h.disabled |= !matches!(trim_nul(data), b"ok" | b"okay"),
            b"opp-shared" => h.shared = len == 0,
            _ => {}
        }
        if self.depth.is_none_or(|base| depth != base + 1) {
            return Some(());
        }
        let r = &mut self.row;
        match name {
            b"status" => r.disabled = h.disabled,
            b"turbo-mode" => r.turbo = true,
            b"opp-supported-hw" => r.hw_specific = true, // 没有硬件 bin 选择器时不猜
            b"opp-hz" => {
                if len != 8 || r.hz.is_some() {
                    r.malformed = true;
                }
                r.hz = prop_u64(dt, off, len);
            }
            b"opp-microwatt" => {
                if len != 4 || r.uw.is_some() {
                    r.malformed = true;
                }
                r.uw = u32_of(dt, off, len);
            }
            b"opp-microvolt" => {
                if !matches!(len, 4 | 12) || r.uv.is_some() {
                    r.malformed = true;
                }
                if len == 4 || len == 12 {
                    let target = rd32(dt, off)?;
                    if target == 0
                        || len == 12 && !(rd32(dt, off + 4)?..=rd32(dt, off + 8)?).contains(&target)
                    {
                        r.malformed = true;
                    }
                    r.uv = Some(target);
                }
            }
            _ => {}
        }
        Some(())
    }

    fn node_end(&mut self, depth: usize) -> Option<()> {
        self.seal(depth)?;
        if let Some(base) = self.depth {
            if depth == base + 1 {
                self.finish_row()?;
            }
            if depth == base {
                self.depth = None;
            }
        }
        Some(())
    }
}

/// 启动期最多四趟有界 FDT 扫描，无堆分配。先在本地验证完整拓扑，缺项、
/// 不支持的 bin、非单调功率、重复频点、域超限一律不发布半张表。
pub fn parse(dtb: &[u8], cpus: &CpuTopo) -> Option<Model> {
    if !(1..=CPUS_MAX).contains(&cpus.nr) {
        return None;
    }
    let mut out = Model::default();
    let mut fmax = [0u32; CPUS_MAX];
    for cpu in 0..cpus.nr {
        if fmax[cpu] != 0 {
            continue;
        }
        let wanted = cpus.opp_table[cpu];
        if wanted == 0 || wanted == u32::MAX || out.count == TABLES {
            return None;
        }
        let mut scan = Scan {
            wanted,
            coefficient: cpus.power_coef[cpu],
            parents: [Header::default(); DEPTH_MAX],
            depth: None,
            found: false,
            shared: false,
            row: Row::default(),
            domain: Domain::default(),
        };
        walk_from(dtb, &[], &mut scan)?;
        let mut domain = scan.domain;
        let points = &domain.points[..domain.count];
        if !scan.found || points.windows(2).any(|p| p[1].mw < p[0].mw) {
            return None;
        }
        let max = points.last()?.khz;
        for (i, f) in fmax.iter_mut().enumerate().take(cpus.nr) {
            // 复用同一张 OPP 表不等于共用时钟，只有 opp-shared 才合并。
            if cpu == i || (scan.shared && cpus.opp_table[i] == wanted) {
                if *f != 0
                    || cpus.capacity_dmips_mhz[i] != cpus.capacity_dmips_mhz[cpu]
                    || cpus.power_coef[i] != cpus.power_coef[cpu]
                {
                    return None;
                }
                domain.mask |= 1 << i;
                *f = max;
            }
        }
        out.domains[out.count] = domain;
        out.count += 1;
    }
    out.capacities = cpus.capacities(Some(&fmax))?;
    for d in &mut out.domains[..out.count] {
        let first = d.mask.trailing_zeros() as usize;
        for p in &mut d.points[..d.count] {
            let scaled =
                u64::from(out.capacities[first]) * u64::from(p.khz) / u64::from(fmax[first]);
            p.capacity = (scaled as u32).max(1);
        }
    }
    Some(out)
}
