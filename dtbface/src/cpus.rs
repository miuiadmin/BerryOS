//! cpu 节点与 `cpu-map` 的解析面——核数与异构拓扑的数据源。
//!
//! 设备树里跟核有关的事实有三样，本面只管「字节怎么判」，启动侧决定怎么用：
//!
//! - `/cpus` 下的 cpu 节点：`reg`（MPIDR）、`status`、`phandle`、`capacity-dmips-mhz`、
//!   `operating-points-v2`、`dynamic-power-coefficient`。绑定见 Linux 内核树的
//!   `Documentation/devicetree/bindings/arm/cpus.yaml`。
//! - `/cpus/cpu-map`：socket、cluster、core、thread 的嵌套，叶子上的 `cpu` 是指向 cpu 节点的
//!   phandle。绑定见同树的 `bindings/cpu/cpu-topology.txt`。
//! - 核号：启动核是 0 号，其余按文档序，见 [`parse_cpu_topo`]。
//!
//! 纪律同 crate 根：纯函数、零 panic、零分配；畸形输入一律 `None`，启动侧回落到「没有设备树」
//! 的路径。`CPUS_MAX` 与 HAL、调度器和 PM 位图在内核编译时互钉。

use crate::{
    align4, cstr_at, prop_u64, rd32, FDT_BEGIN_NODE, FDT_END, FDT_END_NODE, FDT_MAGIC, FDT_NOP,
    FDT_PROP, FDT_HEADER_LEN, OFF_DT_STRINGS, OFF_DT_STRUCT, OFF_TOTALSIZE,
};

pub mod idle;
pub mod opp;

#[cfg(test)]
mod qemu_smp8;
#[cfg(test)]
mod tests;

/// 核数上限。设备树里使能的 cpu 节点超过这个数，整棵树按解析不了处理。
pub const CPUS_MAX: usize = 32;

/// 32 个线程、核、簇、插槽分别计槽；留出树根和嵌套层。索引不与 NONE 混用。
pub const CPU_MAP_NODES_MAX: usize = CPUS_MAX * 4 + 8;
const _: () = assert!(CPU_MAP_NODES_MAX < NONE as usize && CPUS_MAX <= 32);

/// 子树走查的深度上限（含根）。真实的设备树不超过二十层；超了按畸形处理，走查不递归。
const DEPTH_MAX: usize = 32;

/// 下标里的「没有」。
pub const NONE: u8 = u8::MAX;

/// MPIDR 的亲和域部分：Aff0 到 Aff3 四个字节，与 Linux 的 `MPIDR_HWID_BITMASK`（`0xff00ffffff`，
/// 见其 `arch/arm64/include/asm/cputype.h`）同值。寄存器读出来的值带 M 位、U 位与 MT 位，设备树
/// `reg` 里只有亲和域，两头比之前都过这一道。
pub const fn mpidr_affinity(mpidr: u64) -> u64 {
    mpidr & 0x00FF_00FF_FFFF
}

/// 一个 cpu 节点。字段缺省值都是零或真：没给的属性读出来是 0，`status` 缺席算使能。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuNode {
    /// `reg`：PSCI `CPU_ON` 的目标号。
    pub mpidr: u64,
    /// `phandle`；没有属性或写了 0 都是 0。只认 `phandle`，旧式的 `linux,phandle` 不认——现行的
    /// 编译器缺省只产前者。
    pub phandle: u32,
    /// `capacity-dmips-mhz`；没给是 0。
    pub capacity_dmips_mhz: u32,
    /// `operating-points-v2` 指向的频点表；没给是 0。
    pub opp_table: u32,
    /// `dynamic-power-coefficient`；没给是 0。
    pub power_coef: u32,
    /// `status` 缺席、`okay`、`ok` 三种算使能，其余算不使能。
    pub enabled: bool,
}

impl CpuNode {
    const NONE_NODE: CpuNode = CpuNode {
        mpidr: 0,
        phandle: 0,
        capacity_dmips_mhz: 0,
        opp_table: 0,
        power_coef: 0,
        enabled: true,
    };
}

/// `/cpus` 下的 cpu 节点，按文档序。使能与不使能的都在表里。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuList {
    pub n: usize,
    pub cpus: [CpuNode; CPUS_MAX],
}

/// `cpu-map` 的一层：socket、cluster、core、thread 之一，或别的名字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopoKind {
    Socket,
    Cluster,
    Core,
    Thread,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopoNode {
    /// 上一层节点的下标；`cpu-map` 自己是 [`NONE`]。
    pub parent: u8,
    pub kind: TopoKind,
    /// 这个节点挂的 cpu（[`CpuList`] 的下标）；没挂是 -1。
    pub cpu: i8,
}

/// `cpu-map` 的树，按深度优先的文档序平铺。核挂在 core 或 thread 节点上。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuMap {
    pub n: usize,
    pub nodes: [TopoNode; CPU_MAP_NODES_MAX],
}

/// 一台机器的核表，按核号排。核号 0 是启动核，其余按文档序；不使能的 cpu 节点不占核号。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuTopo {
    /// 核数。
    pub nr: usize,
    /// 核号到 cpu 节点下标。
    pub node: [u8; CPUS_MAX],
    pub mpidr: [u64; CPUS_MAX],
    pub capacity_dmips_mhz: [u32; CPUS_MAX],
    pub opp_table: [u32; CPUS_MAX],
    pub power_coef: [u32; CPUS_MAX],
    /// 核号到所在簇（离它最近的一层 cluster，[`CpuMap`] 的下标）；没有簇层是 [`NONE`]。
    pub cluster: [u8; CPUS_MAX],
    /// 文档序的 cpu 节点。
    pub list: CpuList,
    /// `cpu-map`；树里没有、或树坏了读不出，是空的。
    pub map: CpuMap,
}

// ---------------------------------------------------------------------------
// 子树走查器
// ---------------------------------------------------------------------------

/// 走查的收件人。三个方法都在畸形输入上返回 `None`，整次走查随之 `None`。
pub(crate) trait Visit {
    /// 进入一个节点。`depth` 是到目标节点的距离，0 是目标节点自身。返回真，它的属性才会
    /// 逐个交给 [`Visit::prop`]；子节点总会走到，与这里的返回值无关。
    fn node(&mut self, depth: usize, name: &[u8]) -> Option<bool>;
    /// 目标子树里某个收属性的节点的一个属性。
    fn prop(&mut self, depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()>;
    /// 收属性的节点离开时调一次。
    fn node_end(&mut self, _depth: usize) -> Option<()> {
        Some(())
    }
}

/// 从 `path` 指向的节点起走它的整棵子树（含它自己），深度优先、文档序。路径不存在、坏魔数、
/// 越界、截断、未知 token、层数超限一律 `None`。不递归：深度记在计数器里。
pub(crate) fn walk_tree<V: Visit>(dtb: &[u8], path: &[&[u8]], v: &mut V) -> Option<()> {
    if path.is_empty() { return None; }
    walk_from(dtb, path, v)
}

// 空路径仅在内部用于按 phandle 解析 OPP（表名与位置均非固定）。
pub(crate) fn walk_from<V: Visit>(dtb: &[u8], path: &[&[u8]], v: &mut V) -> Option<()> {
    if path.len() >= DEPTH_MAX - 1 {
        return None;
    }
    if rd32(dtb, 0)? != FDT_MAGIC {
        return None;
    }
    let totalsize = rd32(dtb, OFF_TOTALSIZE)? as usize;
    let off_struct = rd32(dtb, OFF_DT_STRUCT)? as usize;
    let off_strings = rd32(dtb, OFF_DT_STRINGS)? as usize;
    // 声明超实给 = 截断，视畸形（不悄悄缩水解析）。
    if totalsize < FDT_HEADER_LEN || totalsize > dtb.len() {
        return None;
    }
    let blob = &dtb[..totalsize];
    if off_struct < FDT_HEADER_LEN || off_struct % 4 != 0 || off_strings < FDT_HEADER_LEN { return None; }
    // v17 限制结构/字符串各自的读取边界，不能把后续填充当成缺失的属性或终止符。
    // 老版及无 size 的小型夹具按块边界截断。
    let struct_size = if rd32(blob, 20)? >= 17 { rd32(blob, 36)? as usize } else { 0 };
    let string_size = rd32(blob, 32)? as usize;
    let end = if struct_size == 0 { off_strings } else { off_struct.checked_add(struct_size)? };
    let send = if string_size == 0 { totalsize } else { off_strings.checked_add(string_size)? };
    if end <= off_struct || (off_struct < send && off_strings < end) { return None; }
    let strings = blob.get(off_strings..send)?;
    let dt = blob.get(..end)?;

    let mut off = off_struct;
    let mut depth = 0usize; // 根的 BEGIN 后为 1
    let mut base = 0usize; // 目标节点的深度；0 = 还没走到
    let mut on_prefix = [true; DEPTH_MAX]; // 各层的节点是否还落在路径上
    let mut streaming = [false; DEPTH_MAX]; // 各层的节点是否在收属性
    loop {
        match rd32(dt, off)? {
            FDT_BEGIN_NODE => {
                off = off.checked_add(4)?;
                let (name, len) = cstr_at(dt, off)?;
                off = off.checked_add(align4(len))?;
                depth += 1;
                if depth >= DEPTH_MAX {
                    return None;
                }
                if base == 0 {
                    // 根节点（第 1 层）总在路径上；第 d 层的节点对应路径的第 d-2 项。
                    let ok = depth == 1
                        || (on_prefix[depth - 1] && path.get(depth - 2) == Some(&name));
                    on_prefix[depth] = ok;
                    if ok && depth == path.len() + 1 {
                        base = depth;
                    }
                }
                streaming[depth] = base != 0 && v.node(depth - base, name)?;
            }
            FDT_PROP => {
                let len = rd32(dt, off.checked_add(4)?)? as usize;
                let nameoff = rd32(dt, off.checked_add(8)?)? as usize;
                let data_off = off.checked_add(12)?;
                off = data_off.checked_add(align4(len))?;
                if off > dt.len() {
                    return None; // 属性值被截断——收不收属性的节点都当场检出，免得错位走到别的 token 上
                }
                if base != 0 && streaming[depth] {
                    let (pname, _) = cstr_at(strings, nameoff)?;
                    v.prop(depth - base, pname, dt, data_off, len)?;
                }
            }
            FDT_END_NODE => {
                off = off.checked_add(4)?;
                if depth == 0 {
                    return None; // 深度下溢
                }
                if base != 0 {
                    if streaming[depth] {
                        v.node_end(depth - base)?;
                        streaming[depth] = false;
                    }
                    depth -= 1;
                    if depth < base {
                        if path.is_empty() {
                            while rd32(dt, off)? == FDT_NOP { off = off.checked_add(4)?; }
                            if rd32(dt, off)? != FDT_END { return None; }
                        }
                        return Some(()); // 目标子树走完
                    }
                } else {
                    depth -= 1;
                }
            }
            FDT_NOP => {
                off = off.checked_add(4)?;
            }
            FDT_END => {
                if depth != 0 {
                    return None; // 节点没关完就到了结尾
                }
                break;
            }
            _ => return None, // 未知 token = 畸形
        }
    }
    if base == 0 {
        return None; // 路径不存在
    }
    Some(())
}

fn u32_of(dt: &[u8], off: usize, len: usize) -> Option<u32> {
    if len != 4 {
        return None;
    }
    rd32(dt, off)
}

/// 去掉结尾的 NUL（属性里的字符串有的带结尾、有的不带）。
fn trim_nul(mut v: &[u8]) -> &[u8] {
    while let Some((&0, rest)) = v.split_last() {
        v = rest;
    }
    v
}

// ---------------------------------------------------------------------------
// cpu 节点
// ---------------------------------------------------------------------------

struct CpuScan {
    /// `/cpus` 的 `#address-cells`。规范缺省是 2，只收 1 或 2。
    addr_cells: usize,
    out: CpuList,
    cur: CpuNode,
    cur_is_cpu: bool,
    cur_reg_ok: bool,
}

impl Visit for CpuScan {
    fn node(&mut self, depth: usize, _name: &[u8]) -> Option<bool> {
        match depth {
            0 => Some(true),
            1 => {
                self.cur = CpuNode::NONE_NODE;
                self.cur_is_cpu = false;
                self.cur_reg_ok = false;
                Some(true)
            }
            _ => Some(false),
        }
    }

    fn prop(&mut self, depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()> {
        if depth == 0 {
            if name == b"#address-cells" {
                let n = u32_of(dt, off, len)?;
                if n != 1 && n != 2 {
                    return None;
                }
                self.addr_cells = n as usize;
            }
            return Some(());
        }
        if name == b"device_type" {
            self.cur_is_cpu = trim_nul(&dt[off..off + len]) == b"cpu";
        } else if name == b"reg" {
            // `/cpus` 下还有不带 reg 的兄弟节点，长度先记下，到节点收尾时才判。
            self.cur_reg_ok = match (self.addr_cells, len) {
                (1, 4) => true,
                (2, 8) => true,
                _ => false,
            };
            if self.cur_reg_ok {
                self.cur.mpidr = prop_u64(dt, off, len)?;
            }
        } else if name == b"phandle" {
            self.cur.phandle = u32_of(dt, off, len)?;
        } else if name == b"status" {
            let s = trim_nul(&dt[off..off + len]);
            self.cur.enabled = s == b"okay" || s == b"ok";
        } else if name == b"capacity-dmips-mhz" {
            self.cur.capacity_dmips_mhz = u32_of(dt, off, len)?;
        } else if name == b"operating-points-v2" {
            self.cur.opp_table = u32_of(dt, off, len)?;
        } else if name == b"dynamic-power-coefficient" {
            self.cur.power_coef = u32_of(dt, off, len)?;
        }
        Some(())
    }

    fn node_end(&mut self, depth: usize) -> Option<()> {
        if depth == 1 && self.cur_is_cpu {
            if !self.cur_reg_ok {
                return None; // cpu 节点没有可读的 reg 就没法拉起
            }
            if self.out.n >= CPUS_MAX {
                return None;
            }
            if self.cur.phandle != 0 && (self.cur.phandle == u32::MAX || self.out.cpus[..self.out.n]
                .iter().any(|c| c.phandle == self.cur.phandle)) { return None; }
            self.out.cpus[self.out.n] = self.cur;
            self.out.n += 1;
        }
        Some(())
    }
}

/// 读 `/cpus` 下的 cpu 节点，文档序。`/cpus` 不在、cpu 节点的 `reg` 长度不对、`#address-cells`
/// 不是 1 或 2、cpu 节点多于 [`CPUS_MAX`]，一律 `None`。`#address-cells` 只读 `/cpus` 自己的，不沿
/// 树继承；它写在子节点之后时，排在它前面的子节点按缺省的 2 解。
pub fn parse_cpus(dtb: &[u8]) -> Option<CpuList> {
    let mut scan = CpuScan {
        addr_cells: 2,
        out: CpuList { n: 0, cpus: [CpuNode::NONE_NODE; CPUS_MAX] },
        cur: CpuNode::NONE_NODE,
        cur_is_cpu: false,
        cur_reg_ok: false,
    };
    walk_tree(dtb, &[b"cpus" as &[u8]], &mut scan)?;
    Some(scan.out)
}

// ---------------------------------------------------------------------------
// cpu-map
// ---------------------------------------------------------------------------

struct MapScan<'a> {
    cpus: &'a CpuList,
    map: CpuMap,
    /// 各层的节点下标。
    stack: [u8; DEPTH_MAX],
}

fn starts_with(name: &[u8], prefix: &[u8]) -> bool {
    name.len() >= prefix.len() && name[..prefix.len()].iter().zip(prefix).all(|(a, b)| a == b)
}

impl TopoKind {
    /// 按名字的前缀认层：`socket0`、`cluster1`、`core0`、`thread1`。别的名字是 [`TopoKind::Other`]
    /// （`cpu-map` 自己也在其中）。Linux 按带编号的精确名连号往下找、遇断号即停；这里不要求连号，
    /// 合规的树上两种读法一样。
    pub fn of(name: &[u8]) -> TopoKind {
        if starts_with(name, b"socket") {
            TopoKind::Socket
        } else if starts_with(name, b"cluster") {
            TopoKind::Cluster
        } else if starts_with(name, b"core") {
            TopoKind::Core
        } else if starts_with(name, b"thread") {
            TopoKind::Thread
        } else {
            TopoKind::Other
        }
    }
}

impl Visit for MapScan<'_> {
    fn node(&mut self, depth: usize, name: &[u8]) -> Option<bool> {
        if self.map.n >= CPU_MAP_NODES_MAX {
            return None;
        }
        let idx = self.map.n;
        let parent = if depth == 0 { NONE } else { self.stack[depth - 1] };
        self.map.nodes[idx] = TopoNode { parent, kind: TopoKind::of(name), cpu: -1 };
        self.stack[depth] = idx as u8;
        self.map.n += 1;
        Some(true)
    }

    fn prop(&mut self, depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()> {
        if name != b"cpu" {
            return Some(());
        }
        let ph = u32_of(dt, off, len)?;
        let node = self.stack[depth] as usize;
        if self.map.nodes[node].cpu != -1 {
            return None; // 一个节点挂了两个 cpu
        }
        // 指不到任何 cpu 节点（没有这个 phandle、或 phandle 是 0）= 悬空引用。
        let cpu = (0..self.cpus.n).find(|&i| ph != 0 && self.cpus.cpus[i].phandle == ph)?;
        if self.map.nodes[..self.map.n].iter().any(|n| n.cpu == cpu as i8) {
            return None; // 一个 cpu 挂了两处
        }
        self.map.nodes[node].cpu = cpu as i8;
        Some(())
    }
}

/// 读 `/cpus/cpu-map`。`cpu-map` 不在是空树。`cpu` 指向不存在的 phandle、一个节点挂两个 cpu、
/// 一个 cpu 挂两处、节点多于 [`CPU_MAP_NODES_MAX`]，一律 `None`。
pub fn parse_cpu_map(dtb: &[u8], cpus: &CpuList) -> Option<CpuMap> {
    let mut scan = MapScan { cpus, map: CpuMap::EMPTY, stack: [NONE; DEPTH_MAX] };
    walk_tree(dtb, &[b"cpus" as &[u8], b"cpu-map"], &mut scan)?;
    Some(scan.map)
}

impl CpuMap {
    /// 空树。
    pub const EMPTY: CpuMap = CpuMap {
        n: 0,
        nodes: [TopoNode { parent: NONE, kind: TopoKind::Other, cpu: -1 }; CPU_MAP_NODES_MAX],
    };

    /// cpu 节点 `cpu`（[`CpuList`] 的下标）挂在哪个节点上；没挂是 `None`。
    pub fn node_of(&self, cpu: usize) -> Option<usize> {
        if cpu >= CPUS_MAX {
            return None; // 下标是 i8 存的，255 折成 -1 会撞上「没挂 cpu」
        }
        self.nodes.get(..self.n)?.iter().position(|n| n.cpu == cpu as i8)
    }

    fn ancestor(&self, mut node: usize, kind: TopoKind) -> Option<usize> {
        while node != NONE as usize {
            let entry = self.nodes.get(node)?;
            if entry.kind == kind { return Some(node); }
            let parent = entry.parent as usize;
            if parent >= node { return None; }
            node = parent;
        }
        None
    }

    /// cpu 节点 `cpu` 所在的簇：离它最近的一层 cluster。树里没有簇层、或它没挂上，是 `None`。
    pub fn cluster_of(&self, cpu: usize) -> Option<usize> {
        self.ancestor(self.node_of(cpu)?, TopoKind::Cluster)
    }

    /// cpu 节点 `cpu` 所在的核：离它最近的一层 core。没有超线程时核上直接挂 cpu。
    pub fn core_of(&self, cpu: usize) -> Option<usize> {
        self.ancestor(self.node_of(cpu)?, TopoKind::Core)
    }

    /// 位 i 为**文档序** CPU 节点，含被禁用者。调度时必须转为启动核优先的逻辑序。
    pub fn cluster_members(&self, cluster: usize) -> u32 {
        let mut m = 0u32;
        for (i, n) in self.nodes.iter().take(self.n).enumerate() {
            if (n.cpu as usize) < CPUS_MAX && self.ancestor(i, TopoKind::Cluster) == Some(cluster) {
                m |= 1 << n.cpu as usize;
            }
        }
        m
    }

    /// 两个 cpu 节点是否在同一个簇里。两个都没有簇层时是假——「都不知道」不等于「一样」。
    pub fn same_cluster(&self, a: usize, b: usize) -> bool {
        match (self.cluster_of(a), self.cluster_of(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        }
    }
}

// ---------------------------------------------------------------------------
// 核表
// ---------------------------------------------------------------------------

/// 从设备树出核表。`boot_mpidr` 是启动核读到的 `MPIDR_EL1` 原值，两头都只比亲和域。
///
/// 返回 `None` 的情形：设备树读不出 cpu 节点、启动核不在表里或没使能、两个使能的 cpu 亲和域
/// 相同。`cpu-map` 坏了不返回 `None`，只把簇信息丢掉（`map` 为空）——拉起核用不着它。
pub fn parse_cpu_topo(dtb: &[u8], boot_mpidr: u64) -> Option<CpuTopo> {
    let list = parse_cpus(dtb)?;
    let boot_aff = mpidr_affinity(boot_mpidr);
    let boot = (0..list.n).find(|&i| list.cpus[i].enabled && mpidr_affinity(list.cpus[i].mpidr) == boot_aff)?;
    let map = parse_cpu_map(dtb, &list).unwrap_or(CpuMap::EMPTY);
    let mut t = CpuTopo {
        nr: 1,
        node: [NONE; CPUS_MAX],
        mpidr: [0; CPUS_MAX],
        capacity_dmips_mhz: [0; CPUS_MAX],
        opp_table: [0; CPUS_MAX],
        power_coef: [0; CPUS_MAX],
        cluster: [NONE; CPUS_MAX],
        list,
        map,
    };
    t.node[0] = boot as u8;
    for i in 0..t.list.n {
        if i == boot || !t.list.cpus[i].enabled {
            continue;
        }
        let aff = mpidr_affinity(t.list.cpus[i].mpidr);
        let dup = (0..t.nr).any(|k| mpidr_affinity(t.list.cpus[t.node[k] as usize].mpidr) == aff);
        if dup {
            return None;
        }
        t.node[t.nr] = i as u8;
        t.nr += 1;
    }
    for k in 0..t.nr {
        let c = &t.list.cpus[t.node[k] as usize];
        t.mpidr[k] = c.mpidr;
        t.capacity_dmips_mhz[k] = c.capacity_dmips_mhz;
        t.opp_table[k] = c.opp_table;
        t.power_coef[k] = c.power_coef;
        t.cluster[k] = t.map.cluster_of(t.node[k] as usize).map_or(NONE, |c| c as u8);
    }
    Some(t)
}

impl CpuTopo {
    /// 核号 `cpu` 的 cpu 节点；核号超出核数是 `None`。
    pub fn cpu(&self, cpu: usize) -> Option<&CpuNode> {
        let node = *self.node.get(cpu)?;
        self.list.cpus.get(node as usize)
    }

    /// 仅报告同一个 core 的其它启用线程。嵌套簇、文档顺序和相邻核号均不能证明 SMT。
    pub fn siblings(&self, cpu: usize) -> u32 {
        let Some(&index) = self.node.get(cpu) else { return 0 };
        let Some(core) = self.map.core_of(index as usize) else { return 0 };
        let mut mask = 0;
        for (other, &idx) in self.node.iter().take(self.nr).enumerate() {
            if other != cpu && self.map.core_of(idx as usize) == Some(core) { mask |= 1 << other; }
        }
        mask
    }

    /// 归一化架构算力。缺一核的 DMIPS 时保持未知，不把缺值核隐式当作最快核。
    /// 有完整频段时按每 MHz 算力 × 最高 kHz 计算；无频段时只比较单位频率算力。
    pub fn capacities(&self, fmax: Option<&[u32]>) -> Option<[u32; CPUS_MAX]> {
        if self.nr == 0 || self.nr > CPUS_MAX { return None; }
        let mut score = [0u64; CPUS_MAX];
        let mut peak = 0;
        for (i, v) in score.iter_mut().enumerate().take(self.nr) {
            let freq = match fmax { Some(freqs) => *freqs.get(i)?, None => 1 };
            *v = u64::from(freq) * u64::from(self.capacity_dmips_mhz[i]);
            if *v == 0 { return None; }
            peak = peak.max(*v);
        }
        let mut out = [0; CPUS_MAX];
        for i in 0..self.nr {
            out[i] = ((u128::from(score[i]) * 1024 / u128::from(peak)) as u32).max(1);
        }
        Some(out)
    }

    /// 两个核是否同簇（[`CpuMap::same_cluster`] 按核号说）。任一核号超出核数是假。
    pub fn same_cluster(&self, a: usize, b: usize) -> bool {
        match (self.node.get(a), self.node.get(b)) {
            (Some(&x), Some(&y)) if x != NONE && y != NONE => self.map.same_cluster(x as usize, y as usize),
            _ => false,
        }
    }
}
