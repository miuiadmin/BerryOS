//! `cpu-idle-states` → ARM `arm,idle-state` 节点（K3 刀 2b：DT 描述的 C-state 阶梯进注册表）。
//!
//! 绑定（`Documentation/devicetree/bindings/cpu/idle-states.yaml` + `arm,idle-state.yaml`）：每颗
//! cpu 节点带 `cpu-idle-states = <&phandle …>`，按**浅→深**列；每个状态节点 `compatible =
//! "arm,idle-state"`、`arm,psci-suspend-param`、`entry-latency-us`、`exit-latency-us`（或旧式
//! `wakeup-latency-us` = 含进入的总唤醒延迟）、`min-residency-us`、可选 `status`。
//!
//! 纪律同 `opp.rs`：**不把半张表交给 governor**——引用的状态节点任一缺席/畸形/`disabled`
//! 整表 `None`（消费侧用缺省表）；只有启动核（必使能）的列表被读——同簇同表是绑定前提。

use super::{mpidr_affinity, walk_from as walk_all, Visit, CPUS_MAX};
use crate::rd32;

/// DT 状态数上限（+ 隐式 WFI = `CSTATES_MAX` 8）。
pub const IDLE_STATES_MAX: usize = 7;

/// 一个 DT 空闲状态（纯值域）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleState {
    /// 唤醒退出延迟（µs）：`exit-latency-us`，或 `wakeup-latency-us − entry-latency-us`。
    pub exit_lat_us: u32,
    /// 最短驻留（µs）：`min-residency-us`。
    pub min_residency_us: u32,
    /// `arm,psci-suspend-param`（原样透传给 `cpu_suspend`）。
    pub psci_param: u32,
}

/// 启动核的 C-state 列表，按退出延迟升序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleStates {
    pub count: usize,
    pub states: [IdleState; IDLE_STATES_MAX],
    /// 其余使能 cpu 的 `cpu-idle-states` 与启动核**不同**的颗数（真 big.LITTLE 常按簇给不同表；
    /// 本内核空闲表全局单份、按启动核——>0 = 该板有簇在用别族的表，日志提醒、per-cluster 表是后续）。
    pub divergent_cpus: usize,
}

const EMPTY_STATE: IdleState = IdleState { exit_lat_us: 0, min_residency_us: 0, psci_param: 0 };

impl IdleStates {
    /// 空表。
    pub const EMPTY: Self = Self { count: 0, states: [EMPTY_STATE; IDLE_STATES_MAX], divergent_cpus: 0 };
    /// 切片视图。
    pub fn as_slice(&self) -> &[IdleState] {
        &self.states[..self.count]
    }
}

fn u32_prop(dt: &[u8], off: usize, len: usize) -> Option<u32> {
    if len != 4 { return None; }
    rd32(dt, off)
}

fn u64_prop(dt: &[u8], off: usize, len: usize) -> Option<u64> {
    match len {
        4 | 8 => crate::prop_u64(dt, off, len),
        _ => None,
    }
}

fn str_is(value: &[u8], want: &[u8]) -> bool {
    value.strip_suffix(b"\0") == Some(want)
}

/// 第一遍：启动核（`device_type = "cpu"` 且 `reg == boot_mpidr`）的 `cpu-idle-states` 列表。
#[derive(Default)]
struct Refs {
    /// 启动核亲和域（[`mpidr_affinity`]——寄存器的 MT/RES1 位不算）。
    boot_aff: u64,
    reg: Option<u64>,
    is_cpu: bool,
    disabled: bool,
    list: [u32; IDLE_STATES_MAX],
    len: usize,
    bad: bool,
    found: Option<([u32; IDLE_STATES_MAX], usize)>,
    /// 每颗带表的使能 cpu 的列表指纹（len·131 + Σphandle），启动核指纹另存——走查后数不同者。
    fps: [u64; 8],
    fp_n: usize,
    boot_fp: Option<u64>,
    /// 每颗带表的使能 cpu 的（亲和域, 列表, 长度）——按簇分组（per-cluster 空闲表）用。
    cpus: [(u64, [u32; IDLE_STATES_MAX], usize); CPUS_MAX],
    cpus_n: usize,
}

impl Visit for Refs {
    fn node(&mut self, _depth: usize, _name: &[u8]) -> Option<bool> {
        (self.reg, self.is_cpu, self.disabled, self.len) = (None, false, false, 0);
        self.bad = false;
        Some(true)
    }

    fn prop(&mut self, _depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()> {
        match name {
            b"reg" => self.reg = u64_prop(dt, off, len),
            b"device_type" => self.is_cpu = str_is(dt.get(off..off.checked_add(len)?)?, b"cpu"),
            b"status" => self.disabled = !matches!(dt.get(off..off.checked_add(len)?), Some(b"okay\0" | b"ok\0")),
            b"cpu-idle-states" => {
                if len == 0 || len % 4 != 0 || len / 4 > IDLE_STATES_MAX {
                    self.bad = true;
                } else {
                    for i in 0..len / 4 {
                        self.list[i] = rd32(dt, off + i * 4)?;
                    }
                    self.len = len / 4;
                }
            }
            _ => {}
        }
        Some(())
    }

    fn node_end(&mut self, _depth: usize) -> Option<()> {
        if self.is_cpu && !self.disabled && self.len > 0 && !self.bad {
            let fp = self.len as u64 * 131 + self.list[..self.len].iter().map(|&p| u64::from(p)).sum::<u64>();
            if self.fp_n < self.fps.len() {
                self.fps[self.fp_n] = fp;
                self.fp_n += 1;
            }
            if let Some(aff) = self.reg.map(mpidr_affinity) {
                if self.cpus_n < self.cpus.len() {
                    self.cpus[self.cpus_n] = (aff, self.list, self.len);
                    self.cpus_n += 1;
                }
            }
            if self.found.is_none() && self.reg.is_some_and(|r| mpidr_affinity(r) == self.boot_aff) {
                self.found = Some((self.list, self.len));
                self.boot_fp = Some(fp);
            }
        }
        Some(())
    }
}

/// 第二遍：全树按 phandle 找状态节点。
struct Nodes {
    wanted: [u32; IDLE_STATES_MAX],
    wanted_len: usize,
    row: Row,
    out: IdleStates,
    missing: bool,
}

#[derive(Default, Clone, Copy)]
struct Row {
    phandle: Option<u32>,
    compatible: bool,
    disabled: bool,
    entry: Option<u32>,
    exit: Option<u32>,
    wakeup: Option<u32>,
    residency: Option<u32>,
    psci: Option<u32>,
}

impl Visit for Nodes {
    fn node(&mut self, _depth: usize, _name: &[u8]) -> Option<bool> {
        self.row = Row::default();
        Some(true)
    }

    fn prop(&mut self, _depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()> {
        match name {
            b"phandle" | b"linux,phandle" => self.row.phandle = u32_prop(dt, off, len),
            b"compatible" => {
                if let Some(v) = dt.get(off..off.checked_add(len)?) {
                    self.row.compatible |= v.split(|&b| b == 0).any(|s| s == b"arm,idle-state");
                }
            }
            b"status" => self.row.disabled = !matches!(dt.get(off..off.checked_add(len)?), Some(b"okay\0" | b"ok\0")),
            b"entry-latency-us" => self.row.entry = u32_prop(dt, off, len),
            b"exit-latency-us" => self.row.exit = u32_prop(dt, off, len),
            b"wakeup-latency-us" => self.row.wakeup = u32_prop(dt, off, len),
            b"min-residency-us" => self.row.residency = u32_prop(dt, off, len),
            b"arm,psci-suspend-param" => self.row.psci = u32_prop(dt, off, len),
            _ => {}
        }
        Some(())
    }

    fn node_end(&mut self, _depth: usize) -> Option<()> {
        let r = self.row;
        let Some(ph) = r.phandle else { return Some(()) };
        let Some(slot) = self.wanted[..self.wanted_len].iter().position(|&w| w == ph) else { return Some(()) };
        let filled = self.out.states[slot] != EMPTY_STATE;
        if filled {
            return Some(()); // 同 phandle 重复引用：首个胜
        }
        if !r.compatible || r.disabled {
            return Some(());
        }
        // 退出延迟：exit-latency-us 优先；否则 wakeup（含进入）− entry。
        let exit = match (r.exit, r.wakeup, r.entry) {
            (Some(e), _, _) => Some(e),
            (None, Some(w), Some(en)) => w.checked_sub(en),
            _ => None,
        };
        // entry-latency-us 是绑定的必给项（旧式 wakeup 形也要它做减数）——缺即作废。
        let (Some(exit), Some(res), Some(psci), Some(_entry)) = (exit, r.residency, r.psci, r.entry) else {
            self.missing = true; // 引用的状态缺必需属性——整表作废（不交半张表）
            return Some(());
        };
        self.out.states[slot] = IdleState { exit_lat_us: exit, min_residency_us: res, psci_param: psci };
        Some(())
    }
}

/// 解析启动核的 `cpu-idle-states` → 按退出延迟升序的状态表。
///
/// 返回 `None`：DTB 畸形 / 没有 cpu 节点带 `cpu-idle-states` / 引用的节点缺席、畸形、`disabled`
/// / 退出延迟不严格升序可排（重复值）——消费侧用缺省表。WFI 不在表里（隐式 C0 由消费侧补）。
/// `boot_mpidr` 取 `MPIDR_EL1` 原值——比对只看亲和域字节（[`mpidr_affinity`]，寄存器的 MT/RES1 位不算）。
pub fn parse(dtb: &[u8], boot_mpidr: u64) -> Option<IdleStates> {
    let mut refs = Refs { boot_aff: mpidr_affinity(boot_mpidr), ..Refs::default() };
    walk_all(dtb, &[], &mut refs)?;
    let (wanted, wanted_len) = refs.found?;
    let mut out = resolve_group(dtb, wanted, wanted_len)?;
    out.divergent_cpus = match refs.boot_fp {
        Some(b) => refs.fps[..refs.fp_n].iter().filter(|&&f| f != b).count(),
        None => 0,
    };
    Some(out)
}

/// 一份 phandle 列表 → 升序状态表（第二遍走查 + 插入排序；≤7 项；相等 = 不可严格单调 → None）。
fn resolve_group(dtb: &[u8], wanted: [u32; IDLE_STATES_MAX], wanted_len: usize) -> Option<IdleStates> {
    let mut nodes = Nodes { wanted, wanted_len, row: Row::default(), out: IdleStates::EMPTY, missing: false };
    walk_all(dtb, &[], &mut nodes)?;
    if nodes.missing {
        return None;
    }
    let mut out = IdleStates::EMPTY;
    for slot in 0..wanted_len {
        if nodes.out.states[slot] == EMPTY_STATE {
            return None; // 引用未命中
        }
    }
    for slot in 0..wanted_len {
        let s = nodes.out.states[slot];
        let mut at = 0;
        while at < out.count && out.states[at].exit_lat_us < s.exit_lat_us {
            at += 1;
        }
        if at < out.count && out.states[at].exit_lat_us == s.exit_lat_us {
            return None;
        }
        out.states.copy_within(at..out.count, at + 1);
        out.states[at] = s;
        out.count += 1;
    }
    Some(out)
}

/// 一簇（同表的 cpu 组）：成员按 MPIDR 亲和域列，状态表升序。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleGroup {
    pub affs: [u64; CPUS_MAX],
    pub cpus: usize,
    pub states: IdleStates,
    /// 本组的 phandle 列表（分组键）。
    pub wanted: [u32; IDLE_STATES_MAX],
    pub wanted_len: usize,
}

/// 最多 [`IDLE_GROUPS_MAX`] 簇——超过 = 平台表太碎，整表 `None`（调用方落回单表）。
pub const IDLE_GROUPS_MAX: usize = 4;

/// 按簇分组的空闲表（per-cluster）：组按首次出现序，启动核所在组通常就是第 0 组。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IdleGroups {
    pub count: usize,
    pub groups: [IdleGroup; IDLE_GROUPS_MAX],
}

impl IdleGroups {
    /// 空集。
    pub const EMPTY: Self = Self {
        count: 0,
        groups: [IdleGroup { affs: [0; CPUS_MAX], cpus: 0, states: IdleStates::EMPTY, wanted: [0; IDLE_STATES_MAX], wanted_len: 0 }; IDLE_GROUPS_MAX],
    };

    /// 含启动核（亲和域比对）的组下标。
    pub fn group_of(&self, boot_aff: u64) -> Option<usize> {
        (0..self.count).find(|&g| self.groups[g].affs[..self.groups[g].cpus].contains(&boot_aff))
    }
}

/// 按簇分组解析（per-cluster 空闲表）：每颗带表的使能 cpu 按 `cpu-idle-states` 列表内容分组（≤ 4 组），
/// 每组解析成升序表；任一组坏 → 整表 `None`。启动核必须带表（与 [`parse`] 同前提）。
pub fn parse_groups(dtb: &[u8], boot_mpidr: u64) -> Option<IdleGroups> {
    let boot_aff = mpidr_affinity(boot_mpidr);
    let mut refs = Refs { boot_aff, ..Refs::default() };
    walk_all(dtb, &[], &mut refs)?;
    refs.found?;
    let mut out = IdleGroups::EMPTY;
    for &(aff, list, len) in refs.cpus[..refs.cpus_n].iter() {
        let g = (0..out.count).find(|&g| {
            let gr = &out.groups[g];
            gr.wanted_len == len && gr.wanted[..len] == list[..len]
        });
        let g = match g {
            Some(g) => g,
            None => {
                if out.count == IDLE_GROUPS_MAX {
                    return None; // 平台表太碎（>4 簇）：整表放弃
                }
                let states = resolve_group(dtb, list, len)?;
                out.groups[out.count] = IdleGroup {
                    affs: [0; CPUS_MAX],
                    cpus: 0,
                    states,
                    wanted: list,
                    wanted_len: len,
                };
                out.count += 1;
                out.count - 1
            }
        };
        let gr = &mut out.groups[g];
        gr.affs[gr.cpus] = aff;
        gr.cpus += 1;
    }
    (out.count > 0).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{be32, build_fdt};

    type Props = Vec<(&'static str, Vec<u8>)>;

    fn cpu_props(reg: u32, idle: &[u32]) -> Props {
        let list: Vec<u8> = idle.iter().flat_map(|p| be32(*p)).collect();
        let mut p: Props = vec![("device_type", b"cpu\0".to_vec()), ("reg", be32(reg).to_vec())];
        if !idle.is_empty() {
            p.push(("cpu-idle-states", list));
        }
        p
    }

    fn state_props(ph: u32, entry: u32, exit: u32, res: u32, psci: u32) -> Props {
        vec![
            ("phandle", be32(ph).to_vec()),
            ("compatible", b"arm,idle-state\0".to_vec()),
            ("arm,psci-suspend-param", be32(psci).to_vec()),
            ("entry-latency-us", be32(entry).to_vec()),
            ("exit-latency-us", be32(exit).to_vec()),
            ("min-residency-us", be32(res).to_vec()),
        ]
    }

    #[test]
    fn idle_states_sorted_by_exit_latency() {
        // 列表按浅→深给，但解析结果只按退出延迟排序（文档序不是契约）。
        let (c, s1, s2) = (cpu_props(0, &[2, 1]), state_props(1, 50, 100, 300, 0x0010_0000), state_props(2, 300, 400, 1500, 0x4000_0001));
        let dtb = build_fdt(&[], &[("cpu@0", c.as_slice()), ("a", s1.as_slice()), ("b", s2.as_slice())]);
        let s = parse(&dtb, 0).unwrap();
        assert_eq!(s.count, 2);
        assert_eq!(s.states[0], IdleState { exit_lat_us: 100, min_residency_us: 300, psci_param: 0x0010_0000 });
        assert_eq!(s.states[1], IdleState { exit_lat_us: 400, min_residency_us: 1500, psci_param: 0x4000_0001 });
        // 启动核不是这颗（reg=7）→ 列表不读 → None。
        assert_eq!(parse(&dtb, 7), None);
        // MPIDR_EL1 原值带 MT/RES1 位（virt 真靴 0x8000_0000）——只比亲和域字节（probe 第一轮因此空手）。
        assert_eq!(parse(&dtb, 0x8000_0000).unwrap().count, 2);
        assert_eq!(parse(&dtb, 0xC000_0000).unwrap().count, 2);
        assert_eq!(parse(&dtb, 0).unwrap().divergent_cpus, 0, "单核无分歧");
        // 另一颗 cpu 用不同的表（真 big.LITTLE 常见）→ 计数 1；与启动核同表 → 0。
        let (c0, s1, s2) = (cpu_props(0, &[1]), state_props(1, 50, 100, 300, 1), state_props(2, 300, 400, 1500, 2));
        let (c7_same, c7_diff) = (cpu_props(7, &[1]), cpu_props(7, &[2]));
        let dtb_same = build_fdt(&[], &[("cpu@0", c0.as_slice()), ("cpu@7", c7_same.as_slice()), ("a", s1.as_slice()), ("b", s2.as_slice())]);
        assert_eq!(parse(&dtb_same, 0).unwrap().divergent_cpus, 0, "同表 = 无分歧");
        let c0 = cpu_props(0, &[1]);
        let dtb_diff = build_fdt(&[], &[("cpu@0", c0.as_slice()), ("cpu@7", c7_diff.as_slice()), ("a", s1.as_slice()), ("b", s2.as_slice())]);
        assert_eq!(parse(&dtb_diff, 0).unwrap().divergent_cpus, 1, "不同表 = 计 1");
        // 文档序：另一颗排在启动核之前也能比。
        let (c0, c7) = (cpu_props(0, &[1]), cpu_props(7, &[2]));
        let dtb_order = build_fdt(&[], &[("cpu@7", c7.as_slice()), ("cpu@0", c0.as_slice()), ("a", s1.as_slice()), ("b", s2.as_slice())]);
        assert_eq!(parse(&dtb_order, 0).unwrap().divergent_cpus, 1, "顺序无关");
    }

    #[test]
    fn idle_states_legacy_wakeup_latency_and_rejects() {
        // 旧式 wakeup-latency-us（含进入）：exit = wakeup − entry。
        let (c, legacy) = (cpu_props(0, &[5]), vec![
            ("phandle", be32(5).to_vec()), ("compatible", b"arm,idle-state\0".to_vec()),
            ("entry-latency-us", be32(20).to_vec()), ("wakeup-latency-us", be32(120).to_vec()),
            ("min-residency-us", be32(200).to_vec()), ("arm,psci-suspend-param", be32(1).to_vec()),
        ]);
        let dtb = build_fdt(&[], &[("cpu@0", c.as_slice()), ("r", legacy.as_slice())]);
        assert_eq!(parse(&dtb, 0).unwrap().states[0].exit_lat_us, 100);
        // 引用的节点 disabled → 整表 None。
        let (c, off) = (cpu_props(0, &[6]), vec![
            ("phandle", be32(6).to_vec()), ("status", b"disabled\0".to_vec()),
            ("compatible", b"arm,idle-state\0".to_vec()), ("entry-latency-us", be32(1).to_vec()),
            ("exit-latency-us", be32(2).to_vec()), ("min-residency-us", be32(3).to_vec()),
            ("arm,psci-suspend-param", be32(1).to_vec()),
        ]);
        assert_eq!(parse(&build_fdt(&[], &[("cpu@0", c.as_slice()), ("o", off.as_slice())]), 0), None);
        // 引用缺席 → None。
        let c = cpu_props(0, &[9]);
        assert_eq!(parse(&build_fdt(&[], &[("cpu@0", c.as_slice())]), 0), None);
        // 缺 min-residency → None（不交半张表）。
        let (c, nores) = (cpu_props(0, &[7]), vec![
            ("phandle", be32(7).to_vec()), ("compatible", b"arm,idle-state\0".to_vec()),
            ("entry-latency-us", be32(1).to_vec()), ("exit-latency-us", be32(2).to_vec()),
            ("arm,psci-suspend-param", be32(1).to_vec()),
        ]);
        assert_eq!(parse(&build_fdt(&[], &[("cpu@0", c.as_slice()), ("n", nores.as_slice())]), 0), None);
        // 退出延迟重复 → 不可严格单调 → None。
        let (c, a, b) = (cpu_props(0, &[3, 4]), state_props(3, 1, 100, 10, 1), state_props(4, 50, 100, 20, 2));
        assert_eq!(parse(&build_fdt(&[], &[("cpu@0", c.as_slice()), ("a", a.as_slice()), ("b", b.as_slice())]), 0), None);
        // 没有 cpu 节点带 cpu-idle-states → None；畸形 DTB → None。
        let c = cpu_props(0, &[]);
        assert_eq!(parse(&build_fdt(&[], &[("cpu@0", c.as_slice())]), 0), None);
        assert_eq!(parse(&[0u8; 64], 0), None);
        // 多串 compatible 命中；子串不命中。
        let (c, multi) = (cpu_props(0, &[8]), vec![
            ("phandle", be32(8).to_vec()), ("compatible", b"vendor,x\0arm,idle-state\0".to_vec()),
            ("entry-latency-us", be32(1).to_vec()), ("exit-latency-us", be32(9).to_vec()),
            ("min-residency-us", be32(30).to_vec()), ("arm,psci-suspend-param", be32(4).to_vec()),
        ]);
        assert_eq!(parse(&build_fdt(&[], &[("cpu@0", c.as_slice()), ("m", multi.as_slice())]), 0).unwrap().count, 1);
        let sub: Props = vec![("phandle", be32(8).to_vec()), ("compatible", b"arm,idle-state-foo\0".to_vec())];
        let c = cpu_props(0, &[8]);
        assert_eq!(parse(&build_fdt(&[], &[("cpu@0", c.as_slice()), ("s", sub.as_slice())]), 0), None);
    }
}

#[cfg(test)]
mod groups_tests {
    use super::*;
    use crate::tests::{be32, build_fdt};

    type Props = Vec<(&'static str, Vec<u8>)>;

    fn cpu(reg: u32, idle: &[u32]) -> Props {
        let list: Vec<u8> = idle.iter().flat_map(|p| be32(*p)).collect();
        vec![
            ("device_type", b"cpu\0".to_vec()),
            ("reg", be32(reg).to_vec()),
            ("cpu-idle-states", list),
        ]
    }

    fn state(ph: u32, exit: u32, res: u32) -> Props {
        vec![
            ("phandle", be32(ph).to_vec()),
            ("compatible", b"arm,idle-state\0".to_vec()),
            ("arm,psci-suspend-param", be32(ph).to_vec()),
            ("entry-latency-us", be32(10).to_vec()),
            ("exit-latency-us", be32(exit).to_vec()),
            ("min-residency-us", be32(res).to_vec()),
        ]
    }

    #[test]
    fn idle_groups_split_by_list_and_boot_group() {
        // 小核簇（reg 0/1）两态表，大核簇（reg 2/3）单态表——真 big.LITTLE 的常见写法。
        let (c0, c1, c2, c3) = (cpu(0, &[1, 2]), cpu(1, &[1, 2]), cpu(2, &[3]), cpu(3, &[3]));
        let (s1, s2, s3) = (state(1, 100, 300), state(2, 400, 1500), state(3, 300, 1000));
        let dtb = build_fdt(&[], &[
            ("cpu@0", c0.as_slice()), ("cpu@1", c1.as_slice()), ("cpu@2", c2.as_slice()), ("cpu@3", c3.as_slice()),
            ("a", s1.as_slice()), ("b", s2.as_slice()), ("c", s3.as_slice()),
        ]);
        let g = parse_groups(&dtb, 0x8000_0000).unwrap();
        assert_eq!(g.count, 2, "按列表内容分两簇");
        assert_eq!(g.groups[0].cpus, 2);
        assert_eq!(&g.groups[0].affs[..2], &[0, 1]);
        assert_eq!(g.groups[0].states.count, 2, "两态表升序解析");
        assert_eq!(g.groups[1].cpus, 2);
        assert_eq!(&g.groups[1].affs[..2], &[2, 3]);
        assert_eq!(g.groups[1].states.count, 1);
        assert_eq!(g.group_of(0), Some(0), "启动核（亲和域 0）在第 0 组");
        assert_eq!(g.group_of(3), Some(1));
        assert_eq!(g.group_of(9), None);
        // 同表 → 一组全员。
        let (c0, c1) = (cpu(0, &[1]), cpu(1, &[1]));
        let dtb_same = build_fdt(&[], &[("cpu@0", c0.as_slice()), ("cpu@1", c1.as_slice()), ("a", s1.as_slice())]);
        let g = parse_groups(&dtb_same, 0).unwrap();
        assert_eq!((g.count, g.groups[0].cpus), (1, 2));
        // 任一组坏（引用缺席）→ 整表 None。
        let cbad = cpu(1, &[9]);
        let dtb_bad = build_fdt(&[], &[("cpu@0", cpu(0, &[1]).as_slice()), ("cpu@1", cbad.as_slice()), ("a", s1.as_slice())]);
        assert_eq!(parse_groups(&dtb_bad, 0), None);
        // 无启动核表 → None；畸形 → None。
        let dtb_noboot = build_fdt(&[], &[("cpu@7", cpu(7, &[1]).as_slice()), ("a", s1.as_slice())]);
        assert_eq!(parse_groups(&dtb_noboot, 0), None);
        assert_eq!(parse_groups(&[0u8; 64], 0), None);
    }
}
