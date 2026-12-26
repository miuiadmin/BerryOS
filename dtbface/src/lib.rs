//! berry-dtbface——最小 FDT（flattened device tree）walker 纯函数面
//!（W3-Q18，自 `kernel/src/dtb.rs` 外迁）。
//!
//! 单源纪律（同 berry-hofface/vslotface）：**判定律唯一事实源在此**，
//! `kernel/src/dtb.rs` 机械壳消费（`boot_probe` 物理臂——`from_raw_parts`
//! 直映切片 + RAM 界检——留内核侧）。
//!
//! 两个消费面共用一份内部走查器：[`find_initrd`]（`/chosen` 的 initrd 区间）与
//! [`root_child_prop`]（根的直接子节点属性读——取频补值 `/timer` 的
//! `clock-frequency`）。
//!
//! 纪律（自 dtb.rs 逐字继承）：
//! - **纯函数、零 panic**——畸形输入（坏魔数/越界偏移/截断/未知 token）
//!   一律 `None`，boot 侧降级为「无 initrd」存活（ABI §8.0「永不 panic」
//!   同源精神）。所有指针算术走 `checked_add`——溢出即畸形。
//! - FDT 大端字段全 `from_be`；结构块偏移由推进逻辑保证 4 对齐。
//! - 迭代 walk 不递归——恶意深嵌套只耗 cycle 不炸栈，自然终止
//!   （每 token 至少前进 4 字节，越界即 `None` 出口）。

#![cfg_attr(not(test), no_std)]

pub mod board;
pub mod cpus;

const FDT_MAGIC: u32 = 0xD00D_FEED;
const FDT_BEGIN_NODE: u32 = 0x1;
const FDT_END_NODE: u32 = 0x2;
const FDT_PROP: u32 = 0x3;
const FDT_NOP: u32 = 0x4;
const FDT_END: u32 = 0x9;
/// FDT 头固定 10 个 u32，字节偏移依 FDT 规范 §5.1 的字段序：magic@0、totalsize@4、
/// off_dt_struct@8、off_dt_strings@12、off_mem_rsvmap@16、version@20、
/// last_comp_version@24、boot_cpuid_phys@28、size_dt_strings@32、size_dt_struct@36。
/// 字段序的外部锚是 [`DTC_SAMPLE_DTB`]（标准编译器产出的样件——不经过本 crate 的手搓夹具）。
const FDT_HEADER_LEN: usize = 40;
const OFF_TOTALSIZE: usize = 4;
const OFF_DT_STRUCT: usize = 8;
const OFF_DT_STRINGS: usize = 12;
const OFF_MEM_RSVMAP: usize = 16;
/// 保留区终止项长（全零 16 字节；夹具里夹在头与结构块之间——规范布局）。
#[cfg(test)]
const RSV_TERM_LEN: usize = 16;

/// 界检大端 u32 读取（`off + 4` 越界即 `None`）。
pub fn rd32(b: &[u8], off: usize) -> Option<u32> {
    let end = off.checked_add(4)?;
    if end > b.len() { return None; }
    Some(u32::from_be_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]]))
}

/// NUL 结尾字符串定位（返回字节串与**含 NUL** 的长度；越界无 NUL 即 `None`）。
pub fn cstr_at(b: &[u8], off: usize) -> Option<(&[u8], usize)> {
    if off >= b.len() { return None; }
    let rest = &b[off..];
    let nul = rest.iter().position(|&c| c == 0)?;
    Some((&rest[..nul], nul + 1))
}

/// 属性值按 cell 数转 u64（1 cell = u32 / 2 cell = u64，大端；其他长度畸形）。
pub fn prop_u64(dt: &[u8], off: usize, len: usize) -> Option<u64> {
    match len {
        4 => Some(rd32(dt, off)? as u64),
        8 => Some(((rd32(dt, off)? as u64) << 32) | rd32(dt, off.checked_add(4)?)? as u64),
        _ => None,
    }
}

/// 4 对齐步进（FDT 名字/属性值段长度向上取整到 4 的幂次边界）。
const fn align4(len: usize) -> usize {
    (len + 3) & !3
}

/// 结构块走查器——[`find_initrd`] 与 [`root_child_prop`] 共用的唯一一份解析。
///
/// 校验头、取结构块与字符串块，迭代到 `FDT_END`，把**根的直接子节点 `node`**
/// （深度 2）内的每个属性交给 `visit(属性名, 结构块, 值偏移, 值长)`；`visit`
/// 返回 `None` 即整次走查 `None`。节点之外的属性只推进偏移、不解析属性名。
/// 畸形输入（坏魔数、越界偏移、截断、未知 token、深度下溢、节点内属性名偏移
/// 无效）一律 `None`。
///
/// `node` 为空切片 = **不按名筛**：根的全部直接子节点的属性都交 `visit`
/// （[`root_child_has_compatible`] 的遍历形态——与按名走查同一份解析器，
/// 判定律单源不分裂）。
fn walk_root_child<F>(dtb: &[u8], node: &[u8], mut visit: F) -> Option<()>
where
    F: FnMut(&[u8], &[u8], usize, usize) -> Option<()>,
{
    if rd32(dtb, 0)? != FDT_MAGIC { return None; }
    let totalsize = rd32(dtb, OFF_TOTALSIZE)? as usize;
    let off_struct = rd32(dtb, OFF_DT_STRUCT)? as usize;
    let off_strings = rd32(dtb, OFF_DT_STRINGS)? as usize;
    // 声明超实给 = 截断，视畸形（不悄悄缩水解析）。
    if totalsize < FDT_HEADER_LEN || totalsize > dtb.len() { return None; }
    let dt = &dtb[..totalsize];
    if off_struct >= dt.len() || off_strings >= dt.len() { return None; }
    let strings = &dt[off_strings..];

    let mut off = off_struct;
    let mut depth = 0usize; // 根 BEGIN 后为 1；根的直接子节点为 2
    let mut in_node = false;
    loop {
        match rd32(dt, off)? {
            FDT_BEGIN_NODE => {
                off = off.checked_add(4)?;
                let (name, len) = cstr_at(dt, off)?;
                // 名字段（含 NUL）向上 4 对齐。
                off = off.checked_add(align4(len))?;
                depth += 1;
                in_node = depth == 2 && (node.is_empty() || name == node);
            }
            FDT_PROP => {
                let len = rd32(dt, off.checked_add(4)?)? as usize;
                let nameoff = rd32(dt, off.checked_add(8)?)? as usize;
                let data_off = off.checked_add(12)?;
                off = data_off.checked_add(align4(len))?;
                if in_node {
                    let (pname, _) = cstr_at(strings, nameoff)?;
                    visit(pname, dt, data_off, len)?;
                }
            }
            FDT_END_NODE => {
                off = off.checked_add(4)?;
                depth = depth.checked_sub(1)?;
                if depth <= 1 { in_node = false; }
            }
            FDT_NOP => { off = off.checked_add(4)?; }
            FDT_END => break,
            _ => return None, // 未知 token = 畸形
        }
    }
    Some(())
}

/// 在合法 FDT 里找 `/chosen`（**根的直接子节点**）的 initrd 区间。
///
/// 返回 `(start, end)` 物理地址（`end > start`；start==0 视无效——QEMU 不会
/// 把 initrd 放 0，0 用作「无」哨兵）。走查经 [`walk_root_child`]（与
/// [`root_child_prop`] 同一份解析）。
pub fn find_initrd(dtb: &[u8]) -> Option<(u64, u64)> {
    let mut start: Option<u64> = None;
    let mut end: Option<u64> = None;
    walk_root_child(dtb, b"chosen", |name, dt, data_off, len| {
        if name == b"linux,initrd-start" {
            start = Some(prop_u64(dt, data_off, len)?);
        } else if name == b"linux,initrd-end" {
            end = Some(prop_u64(dt, data_off, len)?);
        }
        Some(())
    })?;
    match (start, end) {
        (Some(s), Some(e)) if s != 0 && e > s => Some((s, e)),
        _ => None,
    }
}

/// 读**根的直接子节点** `node` 的属性 `prop`（属性值取 4 或 8 字节大端，经
/// [`prop_u64`]）。只认深度 2——同名节点或同名属性挂在更深一层、兄弟节点、
/// 根节点自身都不命中。节点缺席、属性缺席、值长不是 4 或 8 字节、魔数坏、越界、
/// 截断一律 `None`（走查经 [`walk_root_child`]）。取频补值（DTB `/timer` 的
/// `clock-frequency`）是现行消费面。
pub fn root_child_prop(dtb: &[u8], node: &[u8], prop: &[u8]) -> Option<u64> {
    let mut got: Option<u64> = None;
    walk_root_child(dtb, node, |name, dt, data_off, len| {
        if name == prop {
            got = Some(prop_u64(dt, data_off, len)?);
        }
        Some(())
    })?;
    got
}

/// 根直接子节点的 `compatible` 属性值里是否含 `want`（NUL 分隔串列表的
/// 逐串精确比对——子串命中不算，`"qemu,fw-cfg-foo"` ≠ `"qemu,fw-cfg"`）。
///
/// 兼判定律单源（issue #69 门控的读臂）：QEMU virt 把 fw_cfg 挂在根下
/// （`/fw-cfg@9020000`，`compatible = "qemu,fw-cfg-mmio"`）；商品固件的 DTB
/// 无该节点 = 该机器无 fw_cfg、不得触碰其 MMIO 的判定依据。根节点自身的
/// `compatible`（深度 1）不计——只认根的直接子节点（设备节点层）。
/// 畸形 DTB 一律 `None`（与走查器同语义，消费侧按「无法判定」处理）。
pub fn root_child_has_compatible(dtb: &[u8], want: &[u8]) -> Option<bool> {
    let mut found = false;
    walk_root_child(dtb, b"", |pname, dt, off, len| {
        if pname == b"compatible" {
            if let Some(end) = off.checked_add(len) {
                if end <= dt.len() {
                    for s in dt[off..end].split(|&b| b == 0) {
                        if s == want {
                            found = true;
                        }
                    }
                }
            }
        }
        Some(())
    })?;
    Some(found)
}

/// QEMU virt fw_cfg 节点的 `compatible` 串（`hw/arm/virt.c` 定值——MMIO
/// 传输形态的声明串）。
pub const FW_CFG_COMPATIBLE: &[u8] = b"qemu,fw-cfg-mmio";

/// DTB 是否声明 fw_cfg（根直接子节点 `compatible` 列表含 [`FW_CFG_COMPATIBLE`]）。
pub fn has_fw_cfg(dtb: &[u8]) -> Option<bool> {
    // 只接收 QEMU virt 的固定 MMIO 设备元组。reg、status 与 compatible
    // 必须来自同一子节点；仅在别处搜到一个兼容串不构成寄存器访问许可。
    let (mut compatible, mut reg, mut enabled) = (None, None, None);
    walk_root_child(dtb, b"fw-cfg@9020000", |pname, dt, off, len| {
        let value = dt.get(off..off.checked_add(len)?)?;
        match pname {
            b"compatible" if compatible.is_none() => {
                compatible = Some(value.ends_with(&[0]) && value.split(|&b| b == 0).any(|c| c == FW_CFG_COMPATIBLE));
            }
            b"reg" if reg.is_none() => {
                reg = Some(len == 16 && prop_u64(dt, off, 8)? == 0x0902_0000 && prop_u64(dt, off+8, 8)? == 24);
            }
            b"status" if enabled.is_none() => enabled = Some(matches!(value, b"okay\0" | b"ok\0")),
            b"compatible" | b"reg" | b"status" => return None,
            _ => {}
        }
        Some(())
    })?;
    Some(compatible == Some(true) && reg == Some(true) && enabled != Some(false))
}

/// 在合法 FDT 里找根的直接子节点 `/memory` 或 `/memory@*` 的 `reg` 属性，返回
/// 覆盖 `ram_base` 的物理内存区间末址（`addr + size`；多段时取覆盖 `ram_base`
/// 者的最大末址）。遵守根节点的 `#address-cells` / `#size-cells`（缺省各 2，
/// 只收 1 或 2）。畸形、越界、无匹配区间一律 `None`（零 panic）。
pub fn find_memory_top(dtb: &[u8], ram_base: u64) -> Option<u64> {
    if rd32(dtb, 0)? != FDT_MAGIC { return None; }
    let totalsize = rd32(dtb, OFF_TOTALSIZE)? as usize;
    let off_struct = rd32(dtb, OFF_DT_STRUCT)? as usize;
    let off_strings = rd32(dtb, OFF_DT_STRINGS)? as usize;
    if totalsize < FDT_HEADER_LEN || totalsize > dtb.len() { return None; }
    let dt = &dtb[..totalsize];
    if off_struct >= dt.len() || off_strings >= dt.len() { return None; }
    let strings = &dt[off_strings..];

    let mut addr_cells: usize = 2;
    let mut size_cells: usize = 2;
    let mut best: Option<u64> = None;
    let mut off = off_struct;
    let mut depth = 0usize;
    let mut in_mem = false;
    loop {
        match rd32(dt, off)? {
            FDT_BEGIN_NODE => {
                off = off.checked_add(4)?;
                let (name, len) = cstr_at(dt, off)?;
                off = off.checked_add(align4(len))?;
                depth += 1;
                in_mem = depth == 2 && (name == b"memory" || name.starts_with(b"memory@"));
            }
            FDT_PROP => {
                let len = rd32(dt, off.checked_add(4)?)? as usize;
                let nameoff = rd32(dt, off.checked_add(8)?)? as usize;
                let data_off = off.checked_add(12)?;
                off = data_off.checked_add(align4(len))?;
                if depth == 1 {
                    let (pname, _) = cstr_at(strings, nameoff)?;
                    if pname == b"#address-cells" {
                        let v = prop_u64(dt, data_off, len)? as usize;
                        if v != 1 && v != 2 { return None; }
                        addr_cells = v;
                    } else if pname == b"#size-cells" {
                        let v = prop_u64(dt, data_off, len)? as usize;
                        if v != 1 && v != 2 { return None; }
                        size_cells = v;
                    }
                } else if in_mem {
                    let (pname, _) = cstr_at(strings, nameoff)?;
                    if pname == b"reg" {
                        let ab = addr_cells * 4;
                        let sb = size_cells * 4;
                        let stride = ab + sb;
                        if len == 0 || len % stride != 0 { return None; }
                        let mut p = data_off;
                        let end = data_off.checked_add(len)?;
                        while p < end {
                            let base = prop_u64(dt, p, ab)?;
                            let sz = prop_u64(dt, p + ab, sb)?;
                            if sz > 0 {
                                if let Some(hi) = base.checked_add(sz) {
                                    if base <= ram_base && hi > ram_base {
                                        best = Some(best.map_or(hi, |m| m.max(hi)));
                                    }
                                }
                            }
                            p += stride;
                        }
                    }
                }
            }
            FDT_END_NODE => {
                off = off.checked_add(4)?;
                depth = depth.checked_sub(1)?;
                if depth <= 1 { in_mem = false; }
            }
            FDT_NOP => { off = off.checked_add(4)?; }
            FDT_END => break,
            _ => return None,
        }
    }
    best
}

/// 物理内存区段（多段 DRAM 与 `/reserved-memory` `no-map` 扣减公共原语）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemRegion {
    pub base: u64,
    pub size: u64,
}

impl MemRegion {
    pub const fn end(self) -> Option<u64> {
        self.base.checked_add(self.size)
    }
}

pub const MAX_DRAM_REGIONS: usize = 16;

/// 解析全部根子节点 `/memory` 或 `/memory@*` 的 `reg` 物理内存段，写入 `out` 并返回条数。
pub fn parse_dram_regions(dtb: &[u8], out: &mut [MemRegion]) -> Option<usize> {
    if rd32(dtb, 0)? != FDT_MAGIC { return None; }
    let totalsize = rd32(dtb, OFF_TOTALSIZE)? as usize;
    let off_struct = rd32(dtb, OFF_DT_STRUCT)? as usize;
    let off_strings = rd32(dtb, OFF_DT_STRINGS)? as usize;
    if totalsize < FDT_HEADER_LEN || totalsize > dtb.len() { return None; }
    let dt = &dtb[..totalsize];
    if off_struct >= dt.len() || off_strings >= dt.len() { return None; }
    let strings = &dt[off_strings..];

    let mut addr_cells: usize = 2;
    let mut size_cells: usize = 2;
    let mut count = 0usize;
    let mut off = off_struct;
    let mut depth = 0usize;
    let mut in_mem = false;
    loop {
        match rd32(dt, off)? {
            FDT_BEGIN_NODE => {
                off = off.checked_add(4)?;
                let (name, len) = cstr_at(dt, off)?;
                off = off.checked_add(align4(len))?;
                depth += 1;
                in_mem = depth == 2 && (name == b"memory" || name.starts_with(b"memory@"));
            }
            FDT_PROP => {
                let len = rd32(dt, off.checked_add(4)?)? as usize;
                let nameoff = rd32(dt, off.checked_add(8)?)? as usize;
                let data_off = off.checked_add(12)?;
                off = data_off.checked_add(align4(len))?;
                if depth == 1 {
                    let (pname, _) = cstr_at(strings, nameoff)?;
                    if pname == b"#address-cells" {
                        let v = prop_u64(dt, data_off, len)? as usize;
                        if v != 1 && v != 2 { return None; }
                        addr_cells = v;
                    } else if pname == b"#size-cells" {
                        let v = prop_u64(dt, data_off, len)? as usize;
                        if v != 1 && v != 2 { return None; }
                        size_cells = v;
                    }
                } else if in_mem {
                    let (pname, _) = cstr_at(strings, nameoff)?;
                    if pname == b"reg" {
                        let ab = addr_cells * 4;
                        let sb = size_cells * 4;
                        let stride = ab + sb;
                        if len == 0 || len % stride != 0 { return None; }
                        let mut p = data_off;
                        let end = data_off.checked_add(len)?;
                        while p < end {
                            let base = prop_u64(dt, p, ab)?;
                            let size = prop_u64(dt, p + ab, sb)?;
                            if size > 0 && base.checked_add(size).is_some() && count < out.len() {
                                out[count] = MemRegion { base, size };
                                count += 1;
                            }
                            p += stride;
                        }
                    }
                }
            }
            FDT_END_NODE => {
                off = off.checked_add(4)?;
                depth = depth.checked_sub(1)?;
                if depth <= 1 { in_mem = false; }
            }
            FDT_NOP => { off = off.checked_add(4)?; }
            FDT_END => break,
            _ => return None,
        }
    }
    Some(count)
}

/// 解析 `/reserved-memory/*` 中所有带 `no-map` 属性的禁映区间。
pub fn parse_nomap_regions(dtb: &[u8], out: &mut [MemRegion]) -> Option<usize> {
    parse_reserved_children(dtb, out, false)
}

/// 解析 `/reserved-memory/*` 中 `compatible` 含 `ramoops` 的黑匣子区间。
pub fn parse_ramoops_region(dtb: &[u8]) -> Option<MemRegion> {
    let mut one = [MemRegion { base: 0, size: 0 }; 1];
    let n = parse_reserved_children(dtb, &mut one, true)?;
    if n > 0 { Some(one[0]) } else { None }
}

fn bytes_contains(hay: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || hay.len() < needle.len() {
        return false;
    }
    hay.windows(needle.len()).any(|w| w == needle)
}

fn parse_reserved_children(
    dtb: &[u8],
    out: &mut [MemRegion],
    want_ramoops: bool,
) -> Option<usize> {
    if rd32(dtb, 0)? != FDT_MAGIC { return None; }
    let totalsize = rd32(dtb, OFF_TOTALSIZE)? as usize;
    let off_struct = rd32(dtb, OFF_DT_STRUCT)? as usize;
    let off_strings = rd32(dtb, OFF_DT_STRINGS)? as usize;
    if totalsize < FDT_HEADER_LEN || totalsize > dtb.len() { return None; }
    let dt = &dtb[..totalsize];
    if off_struct >= dt.len() || off_strings >= dt.len() { return None; }
    let strings = &dt[off_strings..];

    let mut addr_cells: usize = 2;
    let mut size_cells: usize = 2;
    let mut rsv_addr_cells: Option<usize> = None;
    let mut rsv_size_cells: Option<usize> = None;
    let mut count = 0usize;
    let mut off = off_struct;
    let mut depth = 0usize;
    let mut in_rsv = false;
    let mut in_child = false;
    let mut child_has_nomap = false;
    let mut child_has_ramoops = false;
    let mut child_regs = [MemRegion { base: 0, size: 0 }; 4];
    let mut child_reg_n = 0usize;

    loop {
        match rd32(dt, off)? {
            FDT_BEGIN_NODE => {
                off = off.checked_add(4)?;
                let (name, len) = cstr_at(dt, off)?;
                off = off.checked_add(align4(len))?;
                depth += 1;
                if depth == 2 {
                    in_rsv = name == b"reserved-memory" || name.starts_with(b"reserved-memory@");
                    if in_rsv {
                        rsv_addr_cells = None;
                        rsv_size_cells = None;
                    }
                } else if depth == 3 && in_rsv {
                    in_child = true;
                    child_has_nomap = false;
                    child_has_ramoops = false;
                    child_reg_n = 0;
                }
            }
            FDT_PROP => {
                let len = rd32(dt, off.checked_add(4)?)? as usize;
                let nameoff = rd32(dt, off.checked_add(8)?)? as usize;
                let data_off = off.checked_add(12)?;
                off = data_off.checked_add(align4(len))?;
                let (pname, _) = cstr_at(strings, nameoff)?;
                if depth == 1 {
                    if pname == b"#address-cells" {
                        let v = prop_u64(dt, data_off, len)? as usize;
                        if v != 1 && v != 2 { return None; }
                        addr_cells = v;
                    } else if pname == b"#size-cells" {
                        let v = prop_u64(dt, data_off, len)? as usize;
                        if v != 1 && v != 2 { return None; }
                        size_cells = v;
                    }
                } else if depth == 2 && in_rsv {
                    if pname == b"#address-cells" {
                        let v = prop_u64(dt, data_off, len)? as usize;
                        if v != 1 && v != 2 { return None; }
                        rsv_addr_cells = Some(v);
                    } else if pname == b"#size-cells" {
                        let v = prop_u64(dt, data_off, len)? as usize;
                        if v != 1 && v != 2 { return None; }
                        rsv_size_cells = Some(v);
                    }
                } else if depth == 3 && in_child {
                    if pname == b"no-map" {
                        child_has_nomap = true;
                    } else if pname == b"compatible" {
                        let end = data_off.checked_add(len)?;
                        if bytes_contains(&dt[data_off..end], b"ramoops") {
                            child_has_ramoops = true;
                        }
                    } else if pname == b"reg" {
                        let ab = rsv_addr_cells.unwrap_or(addr_cells) * 4;
                        let sb = rsv_size_cells.unwrap_or(size_cells) * 4;
                        let stride = ab + sb;
                        if len == 0 || len % stride != 0 { return None; }
                        let mut p = data_off;
                        let end = data_off.checked_add(len)?;
                        while p < end && child_reg_n < child_regs.len() {
                            let base = prop_u64(dt, p, ab)?;
                            let size = prop_u64(dt, p + ab, sb)?;
                            if size > 0 && base.checked_add(size).is_some() {
                                child_regs[child_reg_n] = MemRegion { base, size };
                                child_reg_n += 1;
                            }
                            p += stride;
                        }
                    }
                }
            }
            FDT_END_NODE => {
                off = off.checked_add(4)?;
                if depth == 3 && in_child {
                    let keep = if want_ramoops { child_has_ramoops } else { child_has_nomap };
                    if keep {
                        for r in &child_regs[..child_reg_n] {
                            if count < out.len() {
                                out[count] = *r;
                                count += 1;
                            }
                        }
                    }
                    in_child = false;
                } else if depth == 2 && in_rsv {
                    in_rsv = false;
                }
                depth = depth.checked_sub(1)?;
            }
            FDT_NOP => { off = off.checked_add(4)?; }
            FDT_END => break,
            _ => return None,
        }
    }
    Some(count)
}

/// 从 `dram` 多段物理内存区间中精确扣减所有 `nomap` 禁映洞，结果写入 `usable`。
pub fn subtract_nomap(dram: &[MemRegion], nomap: &[MemRegion], usable: &mut [MemRegion]) -> usize {
    let mut n = 0usize;
    for d in dram {
        if d.size > 0 && d.end().is_some() && n < usable.len() {
            usable[n] = *d;
            n += 1;
        }
    }
    for hole in nomap {
        let Some(h_end) = hole.end() else { continue };
        if hole.size == 0 {
            continue;
        }
        let h_start = hole.base;
        let mut idx = 0usize;
        while idx < n {
            let cur = usable[idx];
            let cur_end = match cur.end() {
                Some(e) => e,
                None => {
                    idx += 1;
                    continue;
                }
            };
            if h_end <= cur.base || h_start >= cur_end {
                idx += 1;
                continue;
            }
            if h_start <= cur.base && h_end >= cur_end {
                // 完全覆盖：删除本段
                usable[idx] = usable[n - 1];
                n -= 1;
                continue;
            }
            if h_start <= cur.base {
                // 截断左前缀
                usable[idx] = MemRegion {
                    base: h_end,
                    size: cur_end - h_end,
                };
                idx += 1;
                continue;
            }
            if h_end >= cur_end {
                // 截断右后缀
                usable[idx] = MemRegion {
                    base: cur.base,
                    size: h_start - cur.base,
                };
                idx += 1;
                continue;
            }
            // 中段洞：拆分为左右两段
            usable[idx] = MemRegion {
                base: cur.base,
                size: h_start - cur.base,
            };
            if n < usable.len() {
                usable[n] = MemRegion {
                    base: h_end,
                    size: cur_end - h_end,
                };
                n += 1;
            }
            idx += 1;
        }
    }
    // 升序按 base 整理，确保下游决定性消耗。
    for i in 1..n {
        let mut j = i;
        while j > 0 && usable[j - 1].base > usable[j].base {
            usable.swap(j - 1, j);
            j -= 1;
        }
    }
    n
}

// ---- Stage 1 runtime platform plan ---------------------------------------
//
// This is deliberately a small, allocation-free view.  The ABL hand-off is
// allowed to describe a different memory map and different MMIO bases on every
// boot, so the architecture crate consumes this plan instead of importing a
// board's marketing-model constants.  The fixed arrays also make the early
// boot failure mode explicit: a tree that exceeds the bounded plan is rejected
// rather than silently truncated.

pub const EARLY_MAX_DRAM_BANKS: usize = 16;
pub const EARLY_MAX_NOMAP_HOLES: usize = 32;
pub const EARLY_MAX_USABLE_BANKS: usize = 64;
pub const EARLY_MAX_PATH: usize = 160;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RegRegion {
    pub base: u64,
    pub size: u64,
}

impl RegRegion {
    pub const EMPTY: Self = Self { base: 0, size: 0 };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarlyUartKind {
    UartDm,
    Pl011,
    Ns16550,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EarlyPsciMethod {
    Smc,
    Hvc,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlyPsci {
    pub method: EarlyPsciMethod,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EarlyPlatformPlan {
    pub dram_banks: [MemRegion; EARLY_MAX_DRAM_BANKS],
    pub dram_bank_count: usize,
    pub no_map_holes: [MemRegion; EARLY_MAX_NOMAP_HOLES],
    pub no_map_count: usize,
    pub usable_banks: [MemRegion; EARLY_MAX_USABLE_BANKS],
    pub usable_bank_count: usize,
    pub ramoops: Option<MemRegion>,
    /// Resolved `/chosen/stdout-path` (the baud suffix is intentionally
    /// omitted).  `path_len == 0` means the DTB did not nominate a console.
    pub stdout_path: [u8; EARLY_MAX_PATH],
    pub stdout_path_len: usize,
    pub uart: Option<RegRegion>,
    pub uart_kind: Option<EarlyUartKind>,
    pub gicd: Option<RegRegion>,
    pub gicr: Option<RegRegion>,
    pub timer_frequency_hz: u64,
    pub psci: Option<EarlyPsci>,
}

impl EarlyPlatformPlan {
    pub const fn empty() -> Self {
        Self {
            dram_banks: [MemRegion { base: 0, size: 0 }; EARLY_MAX_DRAM_BANKS],
            dram_bank_count: 0,
            no_map_holes: [MemRegion { base: 0, size: 0 }; EARLY_MAX_NOMAP_HOLES],
            no_map_count: 0,
            usable_banks: [MemRegion { base: 0, size: 0 }; EARLY_MAX_USABLE_BANKS],
            usable_bank_count: 0,
            ramoops: None,
            stdout_path: [0; EARLY_MAX_PATH],
            stdout_path_len: 0,
            uart: None,
            uart_kind: None,
            gicd: None,
            gicr: None,
            timer_frequency_hz: 0,
            psci: None,
        }
    }

    pub fn stdout(&self) -> Option<&[u8]> {
        if self.stdout_path_len == 0 {
            None
        } else {
            Some(&self.stdout_path[..self.stdout_path_len])
        }
    }
}

#[derive(Clone, Copy)]
struct EarlyNode {
    path: [u8; EARLY_MAX_PATH],
    path_len: usize,
    name: [u8; 64],
    name_len: usize,
    addr_cells: usize,
    size_cells: usize,
    regs: [RegRegion; 4],
    reg_count: usize,
    compat_uart: Option<EarlyUartKind>,
    compat_gic: bool,
    compat_timer: bool,
    compat_ramoops: bool,
    status_disabled: bool,
    no_map: bool,
    clock_frequency: u64,
    psci_method: Option<EarlyPsciMethod>,
}

impl EarlyNode {
    const fn empty() -> Self {
        Self {
            path: [0; EARLY_MAX_PATH],
            path_len: 0,
            name: [0; 64],
            name_len: 0,
            addr_cells: 2,
            size_cells: 2,
            regs: [RegRegion::EMPTY; 4],
            reg_count: 0,
            compat_uart: None,
            compat_gic: false,
            compat_timer: false,
            compat_ramoops: false,
            status_disabled: false,
            no_map: false,
            clock_frequency: 0,
            psci_method: None,
        }
    }
}

#[derive(Clone, Copy)]
struct EarlyCandidate {
    path: [u8; EARLY_MAX_PATH],
    path_len: usize,
    region: RegRegion,
    kind: EarlyUartKind,
}

impl EarlyCandidate {
    const fn empty() -> Self {
        Self {
            path: [0; EARLY_MAX_PATH],
            path_len: 0,
            region: RegRegion::EMPTY,
            kind: EarlyUartKind::UartDm,
        }
    }
}

#[derive(Clone, Copy)]
struct EarlyAlias {
    name: [u8; 32],
    name_len: usize,
    path: [u8; EARLY_MAX_PATH],
    path_len: usize,
}

impl EarlyAlias {
    const fn empty() -> Self {
        Self {
            name: [0; 32],
            name_len: 0,
            path: [0; EARLY_MAX_PATH],
            path_len: 0,
        }
    }
}

fn has_compat(value: &[u8], want: &[u8]) -> bool {
    value.split(|&b| b == 0).any(|s| s == want)
}

fn copy_path(dst: &mut [u8; EARLY_MAX_PATH], src: &[u8]) -> Option<usize> {
    let n = src.iter().position(|&b| b == 0).unwrap_or(src.len());
    if n == 0 || n > dst.len() {
        return None;
    }
    dst[..n].copy_from_slice(&src[..n]);
    Some(n)
}

fn append_region(out: &mut [MemRegion], count: &mut usize, region: MemRegion) -> Option<()> {
    if region.size == 0 || region.end().is_none() || *count >= out.len() {
        return None;
    }
    out[*count] = region;
    *count += 1;
    Some(())
}

fn node_is(path: &[u8], want: &[u8]) -> bool {
    path == want
}

/// Parse the runtime FDT into the bounded Stage 1 plan.  This parser is strict:
/// malformed headers, unbalanced nodes, unknown structure tokens, over-capacity
/// arrays and truncated properties all return `None`.
pub fn parse_early_platform_plan(dtb: &[u8]) -> Option<EarlyPlatformPlan> {
    if rd32(dtb, 0)? != FDT_MAGIC {
        return None;
    }
    let total = rd32(dtb, OFF_TOTALSIZE)? as usize;
    let off_struct = rd32(dtb, OFF_DT_STRUCT)? as usize;
    let off_strings = rd32(dtb, OFF_DT_STRINGS)? as usize;
    let off_rsv = rd32(dtb, OFF_MEM_RSVMAP)? as usize;
    if total < FDT_HEADER_LEN || total > dtb.len() || off_struct < FDT_HEADER_LEN || off_struct >= total
        || off_strings >= total || off_rsv.checked_add(16)? > total
    {
        return None;
    }
    let dt = &dtb[..total];
    let strings = &dt[off_strings..];
    let mut plan = EarlyPlatformPlan::empty();
    let mut stack = [EarlyNode::empty(); 16];
    let mut depth = 0usize;
    let mut aliases = [EarlyAlias::empty(); 8];
    let mut alias_count = 0usize;
    let mut uart_candidates = [EarlyCandidate::empty(); 8];
    let mut uart_count = 0usize;
    let mut off = off_struct;
    let mut saw_end = false;

    while off < total {
        let token = rd32(dt, off)?;
        match token {
            FDT_BEGIN_NODE => {
                if depth >= stack.len() {
                    return None;
                }
                let name_off = off.checked_add(4)?;
                let (name, name_len_nul) = cstr_at(dt, name_off)?;
                let next = name_off.checked_add(align4(name_len_nul))?;
                if next > total || name.len() > 63 {
                    return None;
                }
                let mut node = EarlyNode::empty();
                node.name[..name.len()].copy_from_slice(name);
                node.name_len = name.len();
                if depth > 0 {
                    let parent = &stack[depth - 1];
                    node.addr_cells = parent.addr_cells;
                    node.size_cells = parent.size_cells;
                    node.path[..parent.path_len].copy_from_slice(&parent.path[..parent.path_len]);
                    node.path_len = parent.path_len;
                    if node.path_len == 0 {
                        node.path[0] = b'/';
                        node.path_len = 1;
                    }
                    if node.path_len > 1 {
                        if node.path_len >= node.path.len() { return None; }
                    }
                    if name.len() + node.path_len + usize::from(node.path_len > 1) > node.path.len() {
                        return None;
                    }
                    if node.path_len > 1 || node.path[0] != b'/' {
                        // root is represented as "/"; all children append one slash.
                    }
                    if node.path_len == 1 && node.path[0] == b'/' {
                        // already has the separator
                    } else {
                        node.path[node.path_len] = b'/';
                        node.path_len += 1;
                    }
                    node.path[node.path_len..node.path_len + name.len()].copy_from_slice(name);
                    node.path_len += name.len();
                } else {
                    node.path[0] = b'/';
                    node.path_len = 1;
                }
                stack[depth] = node;
                depth += 1;
                off = next;
            }
            FDT_PROP => {
                if depth == 0 { return None; }
                let len = rd32(dt, off.checked_add(4)?)? as usize;
                let nameoff = rd32(dt, off.checked_add(8)?)? as usize;
                let data_off = off.checked_add(12)?;
                let data_end = data_off.checked_add(len)?;
                let next = data_off.checked_add(align4(len))?;
                if data_end > total || next > total { return None; }
                let (pname, _) = cstr_at(strings, nameoff)?;
                let node = &mut stack[depth - 1];
                if pname == b"#address-cells" {
                    let v = prop_u64(dt, data_off, len)? as usize;
                    if v != 1 && v != 2 { return None; }
                    node.addr_cells = v;
                } else if pname == b"#size-cells" {
                    let v = prop_u64(dt, data_off, len)? as usize;
                    if v != 1 && v != 2 { return None; }
                    node.size_cells = v;
                } else if pname == b"compatible" {
                    let value = &dt[data_off..data_end];
                    if has_compat(value, b"qcom,qup-uart")
                        || has_compat(value, b"qcom,msm-uartdm-v1.2")
                        || has_compat(value, b"qcom,uartdm")
                        || has_compat(value, b"qcom,geni-uart")
                    {
                        node.compat_uart = Some(EarlyUartKind::UartDm);
                    } else if has_compat(value, b"arm,pl011") || has_compat(value, b"arm,primecell") {
                        node.compat_uart = Some(EarlyUartKind::Pl011);
                    } else if has_compat(value, b"ns16550a") || has_compat(value, b"ns16550") {
                        node.compat_uart = Some(EarlyUartKind::Ns16550);
                    }
                    node.compat_gic = has_compat(value, b"arm,gic-v3") || has_compat(value, b"arm,gic-400");
                    node.compat_timer = has_compat(value, b"arm,armv8-timer");
                    node.compat_ramoops = has_compat(value, b"ramoops");
                } else if pname == b"reg" {
                    let stride = (node.addr_cells + node.size_cells).checked_mul(4)?;
                    if stride == 0 || len == 0 || len % stride != 0 { return None; }
                    let mut p = data_off;
                    let end = data_end;
                    while p < end {
                        if node.reg_count >= node.regs.len() { return None; }
                        let base = prop_u64(dt, p, node.addr_cells * 4)?;
                        let size = prop_u64(dt, p.checked_add(node.addr_cells * 4)?, node.size_cells * 4)?;
                        if size == 0 || base.checked_add(size).is_none() { return None; }
                        node.regs[node.reg_count] = RegRegion { base, size };
                        node.reg_count += 1;
                        p = p.checked_add(stride)?;
                    }
                } else if pname == b"no-map" {
                    node.no_map = true;
                } else if pname == b"status" {
                    node.status_disabled = value_is_disabled(&dt[data_off..data_end]);
                } else if pname == b"clock-frequency" && node.compat_timer {
                    node.clock_frequency = prop_u64(dt, data_off, len)?;
                } else if pname == b"method" && node_is(&node.path[..node.path_len], b"/psci") {
                    let value = &dt[data_off..data_end];
                    node.psci_method = if value.starts_with(b"smc") { Some(EarlyPsciMethod::Smc) }
                        else if value.starts_with(b"hvc") { Some(EarlyPsciMethod::Hvc) }
                        else { None };
                } else if node_is(&node.path[..node.path_len], b"/chosen") && pname == b"stdout-path" {
                    let n = copy_path(&mut plan.stdout_path, &dt[data_off..data_end])?;
                    plan.stdout_path_len = n;
                } else if node.path_len >= 9 && &node.path[..9] == b"/aliases/" {
                    if alias_count >= aliases.len() || pname.len() > aliases[alias_count].name.len() {
                        return None;
                    }
                    let value = &dt[data_off..data_end];
                    let a = &mut aliases[alias_count];
                    a.name[..pname.len()].copy_from_slice(pname);
                    a.name_len = pname.len();
                    a.path_len = copy_path(&mut a.path, value)?;
                    alias_count += 1;
                }
                off = next;
            }
            FDT_END_NODE => {
                if depth == 0 { return None; }
                let node = stack[depth - 1];
                depth -= 1;
                if node.status_disabled {
                    off = off.checked_add(4)?;
                    continue;
                }
                let path = &node.path[..node.path_len];
                if depth == 1 && (node.name[..node.name_len] == *b"memory" || node.name[..node.name_len].starts_with(b"memory@")) {
                    for r in &node.regs[..node.reg_count] {
                        append_region(&mut plan.dram_banks, &mut plan.dram_bank_count, MemRegion { base: r.base, size: r.size })?;
                    }
                }
                if path.starts_with(b"/reserved-memory/") && depth == 2 {
                    if node.no_map {
                        for r in &node.regs[..node.reg_count] {
                            append_region(&mut plan.no_map_holes, &mut plan.no_map_count, MemRegion { base: r.base, size: r.size })?;
                        }
                    }
                    if node.compat_ramoops && node.reg_count > 0 {
                        plan.ramoops = Some(MemRegion { base: node.regs[0].base, size: node.regs[0].size });
                    }
                }
                if node.compat_uart.is_some() && node.reg_count > 0 && uart_count < uart_candidates.len() {
                    let c = &mut uart_candidates[uart_count];
                    c.path[..node.path_len].copy_from_slice(path);
                    c.path_len = node.path_len;
                    c.region = node.regs[0];
                    c.kind = node.compat_uart.unwrap();
                    uart_count += 1;
                }
                if node.compat_gic && node.reg_count >= 2 {
                    plan.gicd = Some(node.regs[0]);
                    plan.gicr = Some(node.regs[1]);
                }
                if node.compat_timer && node.clock_frequency != 0 {
                    plan.timer_frequency_hz = node.clock_frequency;
                }
                if node_is(path, b"/psci") {
                    if let Some(method) = node.psci_method { plan.psci = Some(EarlyPsci { method }); }
                }
                off = off.checked_add(4)?;
            }
            FDT_NOP => off = off.checked_add(4)?,
            FDT_END => {
                if depth != 0 { return None; }
                saw_end = true;
                break;
            }
            _ => return None,
        }
    }
    if !saw_end || depth != 0 || plan.dram_bank_count == 0 {
        return None;
    }

    // Resolve aliases and select the stdout-compatible UART.  The path may
    // carry a baud suffix (`serial0:115200n8`), which is not a node name.
    let mut wanted = [0u8; EARLY_MAX_PATH];
    let mut wanted_len = 0usize;
    if let Some(path) = plan.stdout() {
        let token_len = path.iter().position(|&b| b == b':').unwrap_or(path.len());
        if token_len > 0 && path[0] == b'/' {
            wanted[..token_len].copy_from_slice(&path[..token_len]);
            wanted_len = token_len;
        } else if token_len > 0 {
            for a in &aliases[..alias_count] {
                if a.name_len == token_len && a.name[..a.name_len] == path[..token_len] {
                    wanted[..a.path_len].copy_from_slice(&a.path[..a.path_len]);
                    wanted_len = a.path_len;
                    break;
                }
            }
        }
    }
    let selected = if wanted_len != 0 {
        uart_candidates[..uart_count].iter().find(|c| c.path_len == wanted_len && c.path[..c.path_len] == wanted[..wanted_len])
    } else {
        uart_candidates[..uart_count].first()
    };
    if let Some(c) = selected {
        plan.uart = Some(c.region);
        plan.uart_kind = Some(c.kind);
    }
    plan.usable_bank_count = subtract_nomap(
        &plan.dram_banks[..plan.dram_bank_count],
        &plan.no_map_holes[..plan.no_map_count],
        &mut plan.usable_banks,
    );
    Some(plan)
}

/// Short alias used by early boot consumers.
pub fn parse_early_plan(dtb: &[u8]) -> Option<EarlyPlatformPlan> {
    parse_early_platform_plan(dtb)
}

fn value_is_disabled(value: &[u8]) -> bool {
    value == b"disabled\0" || value == b"fail\0"
}

// ---- 外部样件：标准编译器 dtc 产出的设备树（头字段序与走查的回归锚）----

/// dtc 1.8.1（`dtc -I dts -O dtb`）对下面这份源文产出的设备树字节，原样入库。
/// 夹具与走查器同源手搓时，头字段序一旦同错，用例照绿而真设备树读不出；这份
/// 样件是唯一不经过手搓的输入。宿主机用例与 ktest 样本 `timer_freq_guard`、
/// `test_dtb` 都以它为锚。源文（重产须逐字节相同）：
/// ```text
/// /dts-v1/;
///
/// /memreserve/ 0x40000000 0x00100000;
///
/// / {
///     #address-cells = <0x02>;
///     #size-cells = <0x02>;
///     compatible = "example,virt-sample";
///     model = "Sample Board";
///
///     chosen {
///         bootargs = "console=ttyAMA0";
///         linux,initrd-start = <0x00 0x42800000>;
///         linux,initrd-end = <0x00 0x42c00000>;
///     };
///
///     timer {
///         compatible = "arm,armv8-timer";
///         always-on;
///         clock-frequency = <0x03b9aca0>;
///     };
///
///     soc {
///         timer {
///             clock-frequency = <0xdeadbeef>;
///         };
///     };
/// };
/// ```
pub const DTC_SAMPLE_DTB: &[u8] = &[
    0xd0, 0x0d, 0xfe, 0xed, 0x00, 0x00, 0x01, 0xef, 0x00, 0x00, 0x00, 0x48, 0x00, 0x00, 0x01, 0x7c,
    0x00, 0x00, 0x00, 0x28, 0x00, 0x00, 0x00, 0x11, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x73, 0x00, 0x00, 0x01, 0x34, 0x00, 0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02,
    0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x0f, 0x00, 0x00, 0x00, 0x02,
    0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x14, 0x00, 0x00, 0x00, 0x1b, 0x65, 0x78, 0x61, 0x6d,
    0x70, 0x6c, 0x65, 0x2c, 0x76, 0x69, 0x72, 0x74, 0x2d, 0x73, 0x61, 0x6d, 0x70, 0x6c, 0x65, 0x00,
    0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x0d, 0x00, 0x00, 0x00, 0x26, 0x53, 0x61, 0x6d, 0x70,
    0x6c, 0x65, 0x20, 0x42, 0x6f, 0x61, 0x72, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    0x63, 0x68, 0x6f, 0x73, 0x65, 0x6e, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x10,
    0x00, 0x00, 0x00, 0x2c, 0x63, 0x6f, 0x6e, 0x73, 0x6f, 0x6c, 0x65, 0x3d, 0x74, 0x74, 0x79, 0x41,
    0x4d, 0x41, 0x30, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x35,
    0x00, 0x00, 0x00, 0x00, 0x42, 0x80, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x08,
    0x00, 0x00, 0x00, 0x48, 0x00, 0x00, 0x00, 0x00, 0x42, 0xc0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02,
    0x00, 0x00, 0x00, 0x01, 0x74, 0x69, 0x6d, 0x65, 0x72, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03,
    0x00, 0x00, 0x00, 0x10, 0x00, 0x00, 0x00, 0x1b, 0x61, 0x72, 0x6d, 0x2c, 0x61, 0x72, 0x6d, 0x76,
    0x38, 0x2d, 0x74, 0x69, 0x6d, 0x65, 0x72, 0x00, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x59, 0x00, 0x00, 0x00, 0x03, 0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x63,
    0x03, 0xb9, 0xac, 0xa0, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x01, 0x73, 0x6f, 0x63, 0x00,
    0x00, 0x00, 0x00, 0x01, 0x74, 0x69, 0x6d, 0x65, 0x72, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03,
    0x00, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x63, 0xde, 0xad, 0xbe, 0xef, 0x00, 0x00, 0x00, 0x02,
    0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x09, 0x23, 0x61, 0x64, 0x64,
    0x72, 0x65, 0x73, 0x73, 0x2d, 0x63, 0x65, 0x6c, 0x6c, 0x73, 0x00, 0x23, 0x73, 0x69, 0x7a, 0x65,
    0x2d, 0x63, 0x65, 0x6c, 0x6c, 0x73, 0x00, 0x63, 0x6f, 0x6d, 0x70, 0x61, 0x74, 0x69, 0x62, 0x6c,
    0x65, 0x00, 0x6d, 0x6f, 0x64, 0x65, 0x6c, 0x00, 0x62, 0x6f, 0x6f, 0x74, 0x61, 0x72, 0x67, 0x73,
    0x00, 0x6c, 0x69, 0x6e, 0x75, 0x78, 0x2c, 0x69, 0x6e, 0x69, 0x74, 0x72, 0x64, 0x2d, 0x73, 0x74,
    0x61, 0x72, 0x74, 0x00, 0x6c, 0x69, 0x6e, 0x75, 0x78, 0x2c, 0x69, 0x6e, 0x69, 0x74, 0x72, 0x64,
    0x2d, 0x65, 0x6e, 0x64, 0x00, 0x61, 0x6c, 0x77, 0x61, 0x79, 0x73, 0x2d, 0x6f, 0x6e, 0x00, 0x63,
    0x6c, 0x6f, 0x63, 0x6b, 0x2d, 0x66, 0x72, 0x65, 0x71, 0x75, 0x65, 0x6e, 0x63, 0x79, 0x00,
];

/// [`DTC_SAMPLE_DTB`] 根下 `/timer` 的 `clock-frequency`（深层 `soc/timer` 的同名属性
/// 不得命中）。
pub const DTC_SAMPLE_TIMER_HZ: u64 = 62_500_000;

/// [`DTC_SAMPLE_DTB`] `/chosen` 的 initrd 区间。
pub const DTC_SAMPLE_INITRD: (u64, u64) = (0x4280_0000, 0x42C0_0000);

#[cfg(test)]
mod tests {
    use super::*;

    // ---- 测试脚手架：手工构 DTB（大端头 10×u32 + 结构块 + 字符串块）----

    fn be32(v: u32) -> [u8; 4] {
        v.to_be_bytes()
    }

    fn be64(v: u64) -> [u8; 8] {
        v.to_be_bytes()
    }

    /// 构一个最小合法 FDT：根节点含子节点 `chosen`（带 start/end 属性）。
    /// `props` = chosen 内属性序列（name, 值字节）。
    fn build_dtb(chosen_props: &[(&str, Vec<u8>)], extra_strings: &[&str]) -> Vec<u8> {
        let mut strings: Vec<u8> = Vec::new();
        let mut name_off = std::collections::HashMap::<&str, usize>::new();
        for (name, _) in chosen_props {
            if !name_off.contains_key(name) {
                name_off.insert(name, strings.len());
                strings.extend_from_slice(name.as_bytes());
                strings.push(0);
            }
        }
        for name in extra_strings {
            if !name_off.contains_key(name) {
                name_off.insert(name, strings.len());
                strings.extend_from_slice(name.as_bytes());
                strings.push(0);
            }
        }

        let mut dt = Vec::new();
        // 头 10 字段先占位（最后回填）；字段序依规范（OFF_DT_STRUCT 一族的偏移）。
        dt.extend_from_slice(&be32(0)); // magic
        dt.extend_from_slice(&be32(0)); // totalsize
        let off_struct_pos = dt.len();
        dt.extend_from_slice(&be32(0)); // off_dt_struct
        let off_strings_pos = dt.len();
        dt.extend_from_slice(&be32(0)); // off_dt_strings
        dt.extend_from_slice(&be32(0)); // off_mem_rsvmap
        dt.extend_from_slice(&be32(17)); // version
        dt.extend_from_slice(&be32(16)); // last_comp_version
        dt.extend_from_slice(&be32(0)); // boot_cpuid_phys
        dt.extend_from_slice(&be32(0)); // size_dt_strings（本走查器不读）
        dt.extend_from_slice(&be32(0)); // size_dt_struct
        assert_eq!(dt.len(), FDT_HEADER_LEN);
        // 保留区终止项（全零 16 字节）——规范布局夹在头与结构块之间。
        dt.extend_from_slice(&[0u8; RSV_TERM_LEN]);

        // 结构块。
        let off_struct = dt.len();
        dt.extend_from_slice(&be32(FDT_BEGIN_NODE));
        dt.push(0); // 根名 = 空（只有 NUL）
        dt.extend_from_slice(&[0; 3]); // 对齐补齐（1→4）

        dt.extend_from_slice(&be32(FDT_BEGIN_NODE));
        dt.extend_from_slice(b"chosen\0");
        dt.extend_from_slice(&[0; 1]); // 7→8 对齐

        for (name, val) in chosen_props {
            dt.extend_from_slice(&be32(FDT_PROP));
            dt.extend_from_slice(&be32(val.len() as u32));
            dt.extend_from_slice(&be32(name_off[name] as u32));
            dt.extend_from_slice(val);
            let pad = (4 - (val.len() & 3)) & 3;
            dt.extend(std::iter::repeat(0u8).take(pad));
        }

        dt.extend_from_slice(&be32(FDT_END_NODE)); // /chosen
        dt.extend_from_slice(&be32(FDT_END_NODE)); // /
        dt.extend_from_slice(&be32(FDT_END));
        // 结构块 4 对齐（凑到 4 倍数再放 strings）。
        while dt.len() & 3 != 0 {
            dt.push(0);
        }
        let off_strings = dt.len();
        dt.extend_from_slice(&strings);

        // 回填头。
        dt[0..4].copy_from_slice(&be32(FDT_MAGIC));
        let total = dt.len() as u32;
        dt[4..8].copy_from_slice(&be32(total));
        dt[off_struct_pos..off_struct_pos + 4].copy_from_slice(&be32(off_struct as u32));
        dt[off_strings_pos..off_strings_pos + 4].copy_from_slice(&be32(off_strings as u32));
        dt[OFF_MEM_RSVMAP..OFF_MEM_RSVMAP + 4].copy_from_slice(&be32(FDT_HEADER_LEN as u32));
        dt
    }

    /// 夹具里结构块的起点：头 + 保留区终止项。
    const STRUCT_OFF: usize = FDT_HEADER_LEN + RSV_TERM_LEN;


    /// 手搓含 `fw-cfg@9020000` 根子节点的 FDT（issue #69 门控读臂的命中夹具）。
    fn build_dtb_with_fwcfg(compatible: &[u8]) -> Vec<u8> {
        let reg = [be64(0x0902_0000).to_vec(), be64(24).to_vec()].concat();
        build_fdt(&[], &[("fw-cfg@9020000", &[("reg", reg), ("compatible", compatible.to_vec())])])
    }

    #[test]
    fn compatible_is_not_sufficient_for_an_mmio_write() {
        for (base, size, status) in [(0x0902_0000, 24, "disabled"), (0x0903_0000, 24, "okay"), (0x0902_0000, 16, "okay")] {
            let props = [("reg", [be64(base).to_vec(), be64(size).to_vec()].concat()),
                         ("compatible", b"qemu,fw-cfg-mmio\0".to_vec()), ("status", [status.as_bytes(), &[0]].concat())];
            assert_eq!(has_fw_cfg(&build_fdt(&[], &[("fw-cfg@9020000", &props)])), Some(false));
        }
        let no_reg = [("compatible", b"qemu,fw-cfg-mmio\0".to_vec())];
        assert_eq!(has_fw_cfg(&build_fdt(&[], &[("fw-cfg@9020000", &no_reg)])), Some(false));
    }

    #[test]
    fn has_fw_cfg_sample_absent() {
        // DTC 样件：根的 compatible 是深度 1（不计）；/timer 的 compatible 是
        // "arm,armv8-timer"——不命中。整机无 fw_cfg 声明。
        assert_eq!(has_fw_cfg(DTC_SAMPLE_DTB), Some(false));
    }

    #[test]
    fn has_fw_cfg_node_present() {
        // 命中：根子节点 fw-cfg@9020000 带 compatible = "qemu,fw-cfg-mmio"。
        let dtb = build_dtb_with_fwcfg(b"qemu,fw-cfg-mmio\0");
        assert_eq!(has_fw_cfg(&dtb), Some(true));
        // 兼容列表多串（首串不中、次串中）——逐串精确比对。
        let dtb2 = build_dtb_with_fwcfg(b"vendor,board\0qemu,fw-cfg-mmio\0");
        assert_eq!(has_fw_cfg(&dtb2), Some(true));
    }

    #[test]
    fn has_fw_cfg_no_substr_false_positive() {
        // 子串不算：`qemu,fw-cfg-foo` ≠ `qemu,fw-cfg`。
        let dtb = build_dtb_with_fwcfg(b"qemu,fw-cfg-foo\0");
        assert_eq!(has_fw_cfg(&dtb), Some(false));
    }

    #[test]
    fn has_fw_cfg_malformed_none() {
        // 畸形（坏魔数）= None——消费侧按「无法判定」走保守路径。
        let mut dtb = build_dtb_with_fwcfg(b"qemu,fw-cfg-mmio\0");
        dtb[0] = 0x00;
        assert_eq!(has_fw_cfg(&dtb), None);
    }

    fn good_dtb() -> Vec<u8> {
        build_dtb(
            &[
                ("linux,initrd-start", be32(0x4200_0000).to_vec()),
                ("linux,initrd-end", be32(0x4280_0000).to_vec()),
            ],
            &[],
        )
    }

    // ---- rd32 ----

    #[test]
    fn rd32_be_and_bounds() {
        let b = [0x12, 0x34, 0x56, 0x78, 0x9a];
        assert_eq!(rd32(&b, 0), Some(0x1234_5678)); // 大端
        assert_eq!(rd32(&b, 1), Some(0x3456_789a)); // 非对齐偏移可读
        assert_eq!(rd32(&b, 2), None); // 越界（2+4 > 5）
        assert_eq!(rd32(&b, 5), None); // 恰端点
        assert_eq!(rd32(&b, usize::MAX), None); // checked_add 溢出 None（零 panic）
        assert_eq!(rd32(&[], 0), None); // 空切片
    }

    // ---- cstr_at ----

    #[test]
    fn cstr_at_finds_nul_and_len_includes_it() {
        let b = b"chosen\0other\0";
        let (s, len) = cstr_at(b, 0).unwrap();
        assert_eq!(s, b"chosen");
        assert_eq!(len, 7); // 含 NUL
        let (s2, len2) = cstr_at(b, 7).unwrap();
        assert_eq!(s2, b"other");
        assert_eq!(len2, 6);
        assert_eq!(cstr_at(b, 12), Some((&b""[..], 1))); // 末位 NUL = 空串合法
        assert_eq!(cstr_at(b, 13), None); // 恰端点（越界）
        assert_eq!(cstr_at(b"no-nul", 0), None); // 无 NUL = 畸形
    }

    // ---- prop_u64 ----

    #[test]
    fn prop_u64_cell_kinds() {
        let b4 = be32(0x0102_0304);
        assert_eq!(prop_u64(&b4, 0, 4), Some(0x0102_0304)); // 1 cell
        let b8 = be64(0x0102_0304_0506_0708);
        assert_eq!(prop_u64(&b8, 0, 8), Some(0x0102_0304_0506_0708)); // 2 cell
        assert_eq!(prop_u64(&b8, 0, 0), None); // 空
        assert_eq!(prop_u64(&b8, 0, 1), None); // 1 字节畸形
        assert_eq!(prop_u64(&b8, 0, 16), None); // 4 cell 畸形
        assert_eq!(prop_u64(&b8, 6, 4), None); // 8 字节缓冲读尾 4 越界
    }

    // ---- find_initrd：正路 ----

    #[test]
    fn find_initrd_happy_path() {
        let dtb = good_dtb();
        assert_eq!(find_initrd(&dtb), Some((0x4200_0000, 0x4280_0000)));
    }

    #[test]
    fn find_initrd_two_cell_addrs() {
        let dtb = build_dtb(
            &[
                ("linux,initrd-start", be64(0x0000_0004_2000_0000).to_vec()),
                ("linux,initrd-end", be64(0x0000_0004_2800_0000).to_vec()),
            ],
            &[],
        );
        assert_eq!(find_initrd(&dtb), Some((0x4_2000_0000, 0x4_2800_0000)));
    }

    #[test]
    fn find_initrd_ignores_siblings_and_nested() {
        // chosen 的兄弟节点带同款属性——不误收（深度 ≠ 2 的直接子节点）。
        let mut dtb = good_dtb();
        // 尾部追加没意义（结构块长度由 totalsize 钉）；改法 = 重建带杂项字符串。
        let dtb2 = build_dtb(
            &[
                ("linux,initrd-start", be32(0x4200_0000).to_vec()),
                ("linux,initrd-end", be32(0x4280_0000).to_vec()),
                ("bootargs", b"console=ttyAMA0\0".to_vec()),
            ],
            &["some-other-prop"],
        );
        assert_eq!(find_initrd(&dtb), Some((0x4200_0000, 0x4280_0000)));
        assert_eq!(find_initrd(&dtb2), Some((0x4200_0000, 0x4280_0000)));
    }

    // ---- find_initrd：畸形全 None ----

    #[test]
    fn find_initrd_rejects_bad_magic() {
        let mut dtb = good_dtb();
        dtb[0..4].copy_from_slice(&be32(0xDEAD_BEEF));
        assert_eq!(find_initrd(&dtb), None);
    }

    #[test]
    fn find_initrd_rejects_truncated_totalsize() {
        let mut dtb = good_dtb();
        let total = u32::from_be_bytes([dtb[4], dtb[5], dtb[6], dtb[7]]);
        // 声明超实给 = 畸形（不悄悄缩水解析）。
        dtb[4..8].copy_from_slice(&be32(total + 4));
        assert_eq!(find_initrd(&dtb), None);
        // 头长以下同拒。
        dtb[4..8].copy_from_slice(&be32(FDT_HEADER_LEN as u32 - 4));
        assert_eq!(find_initrd(&dtb), None);
    }

    #[test]
    fn find_initrd_rejects_oob_struct_or_strings_off() {
        let mut dtb = good_dtb();
        // off_dt_struct 越界（≥ totalsize）。
        let oob = dtb.len() as u32;
        dtb[OFF_DT_STRUCT..OFF_DT_STRUCT + 4].copy_from_slice(&be32(oob));
        assert_eq!(find_initrd(&dtb), None);
        let mut dtb2 = good_dtb();
        // off_dt_strings 越界。
        let oob2 = dtb2.len() as u32;
        dtb2[OFF_DT_STRINGS..OFF_DT_STRINGS + 4].copy_from_slice(&be32(oob2));
        assert_eq!(find_initrd(&dtb2), None);
    }

    #[test]
    fn find_initrd_rejects_missing_or_bad_props() {
        // 只有 start 无 end → None。
        let only_start = build_dtb(&[("linux,initrd-start", be32(0x4200_0000).to_vec())], &[]);
        assert_eq!(find_initrd(&only_start), None);
        // end ≤ start → None。
        let inverted = build_dtb(
            &[
                ("linux,initrd-start", be32(0x4280_0000).to_vec()),
                ("linux,initrd-end", be32(0x4200_0000).to_vec()),
            ],
            &[],
        );
        assert_eq!(find_initrd(&inverted), None);
        // start == 0（哨兵「无」）→ None——即使 end > 0。
        let zero = build_dtb(
            &[
                ("linux,initrd-start", be32(0).to_vec()),
                ("linux,initrd-end", be32(0x1000).to_vec()),
            ],
            &[],
        );
        assert_eq!(find_initrd(&zero), None);
    }

    #[test]
    fn find_initrd_rejects_unknown_token() {
        let mut dtb = good_dtb();
        let off_struct = u32::from_be_bytes([dtb[12], dtb[13], dtb[14], dtb[15]]) as usize;
        // 首 token 换成未知值（如 0x7）。
        dtb[off_struct..off_struct + 4].copy_from_slice(&be32(0x7));
        assert_eq!(find_initrd(&dtb), None);
    }

    #[test]
    fn find_initrd_rejects_truncation_mid_walk() {
        // 把 totalsize 截到结构块中间——walk 中 rd32 越界即 None。
        let mut dtb = good_dtb();
        let off_struct = u32::from_be_bytes([dtb[12], dtb[13], dtb[14], dtb[15]]) as usize;
        let cut = off_struct + 20; // 根 BEGIN+名 之后、属性序列中途
        dtb.truncate(cut);
        dtb[4..8].copy_from_slice(&be32(cut as u32));
        assert_eq!(find_initrd(&dtb), None);
    }

    #[test]
    fn find_initrd_handles_nop_padding() {
        // NOP token = 4 字节直进——插在结构块头不破坏解析。
        let mut dtb = good_dtb();
        let off_struct = u32::from_be_bytes([
            dtb[OFF_DT_STRUCT],
            dtb[OFF_DT_STRUCT + 1],
            dtb[OFF_DT_STRUCT + 2],
            dtb[OFF_DT_STRUCT + 3],
        ]) as usize;
        let mut padded = dtb.clone();
        // 在结构块前插 2 个 NOP（重排 = 复制旧块内容前移）。
        let mut out = padded[..off_struct].to_vec();
        out.extend_from_slice(&be32(FDT_NOP));
        out.extend_from_slice(&be32(FDT_NOP));
        out.extend_from_slice(&padded[off_struct..]);
        // off_dt_struct 不变（NOP 插在指向位置）——但 off_dt_strings 平移 +8。
        let off_strings = u32::from_be_bytes([
            out[OFF_DT_STRINGS],
            out[OFF_DT_STRINGS + 1],
            out[OFF_DT_STRINGS + 2],
            out[OFF_DT_STRINGS + 3],
        ]) as usize
            + 8;
        out[OFF_DT_STRINGS..OFF_DT_STRINGS + 4].copy_from_slice(&be32(off_strings as u32));
        let total = out.len() as u32;
        out[4..8].copy_from_slice(&be32(total));
        assert_eq!(find_initrd(&out), Some((0x4200_0000, 0x4280_0000)));
    }

    #[test]
    fn find_initrd_empty_and_tiny_inputs() {
        assert_eq!(find_initrd(&[]), None);
        assert_eq!(find_initrd(&[0; 8]), None); // 不足头长
        let mut hdr_only = vec![0u8; FDT_HEADER_LEN];
        hdr_only[0..4].copy_from_slice(&be32(FDT_MAGIC));
        hdr_only[4..8].copy_from_slice(&be32(FDT_HEADER_LEN as u32));
        hdr_only[OFF_DT_STRUCT..OFF_DT_STRUCT + 4].copy_from_slice(&be32(FDT_HEADER_LEN as u32)); // off_struct = 恰 totalsize → 拒
        assert_eq!(find_initrd(&hdr_only), None);
    }

    // ---- root_child_prop：根的直接子节点属性读（取频补值消费面）----

    /// 夹具节点：名、属性序列 `(名, 值字节)`、子节点。
    struct Node<'a> {
        name: &'a str,
        props: &'a [(&'a str, &'a [u8])],
        children: &'a [Node<'a>],
    }

    /// 通用夹具：根下挂 `children`（任意嵌套）。字符串块按名去重；头 10 字段与
    /// `build_dtb` 同款。
    fn build_tree(children: &[Node<'_>]) -> Vec<u8> {
        fn node_begin(v: &mut Vec<u8>, name: &str) {
            v.extend_from_slice(&be32(1));
            v.extend_from_slice(name.as_bytes());
            v.push(0);
            while v.len() & 3 != 0 {
                v.push(0);
            }
        }
        fn emit(
            st: &mut Vec<u8>,
            strings: &mut Vec<u8>,
            name_off: &mut std::collections::HashMap<String, u32>,
            n: &Node<'_>,
        ) {
            node_begin(st, n.name);
            for (pname, val) in n.props {
                let off = match name_off.get(*pname) {
                    Some(&o) => o,
                    None => {
                        let o = strings.len() as u32;
                        strings.extend_from_slice(pname.as_bytes());
                        strings.push(0);
                        name_off.insert(pname.to_string(), o);
                        o
                    }
                };
                st.extend_from_slice(&be32(3));
                st.extend_from_slice(&(val.len() as u32).to_be_bytes());
                st.extend_from_slice(&off.to_be_bytes());
                st.extend_from_slice(val);
                while st.len() & 3 != 0 {
                    st.push(0);
                }
            }
            for c in n.children {
                emit(st, strings, name_off, c);
            }
            st.extend_from_slice(&be32(2)); // END_NODE
        }
        let mut strings: Vec<u8> = Vec::new();
        let mut name_off = std::collections::HashMap::<String, u32>::new();
        let mut st: Vec<u8> = Vec::new();
        let root = Node { name: "", props: &[], children };
        emit(&mut st, &mut strings, &mut name_off, &root);
        st.extend_from_slice(&be32(9)); // FDT_END
        let mut dtb = Vec::new();
        dtb.extend_from_slice(&be32(FDT_MAGIC));
        dtb.extend_from_slice(&((STRUCT_OFF + st.len() + strings.len()) as u32).to_be_bytes()); // totalsize
        dtb.extend_from_slice(&(STRUCT_OFF as u32).to_be_bytes()); // off_dt_struct
        dtb.extend_from_slice(&((STRUCT_OFF + st.len()) as u32).to_be_bytes()); // off_dt_strings
        dtb.extend_from_slice(&(FDT_HEADER_LEN as u32).to_be_bytes()); // off_mem_rsvmap
        dtb.extend_from_slice(&be32(17)); // version
        dtb.extend_from_slice(&be32(16)); // last_comp_version
        dtb.extend_from_slice(&be32(0)); // boot_cpuid_phys
        dtb.extend_from_slice(&(strings.len() as u32).to_be_bytes());
        dtb.extend_from_slice(&(st.len() as u32).to_be_bytes());
        dtb.extend_from_slice(&[0u8; RSV_TERM_LEN]); // 保留区终止项
        dtb.extend_from_slice(&st);
        dtb.extend_from_slice(&strings);
        dtb
    }

    /// `/timer` 节点夹具：`compatible` 之后跟给定值的 `clock-frequency`。
    fn timer_with(cf: &[u8]) -> Vec<u8> {
        build_tree(&[Node {
            name: "timer",
            props: &[("compatible", b"arm,armv8-timer\0"), ("clock-frequency", cf)],
            children: &[],
        }])
    }

    #[test]
    fn root_child_prop_four_byte_value() {
        // 四字节值：大端取数。
        let dtb = timer_with(&0x0102_0304u32.to_be_bytes());
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock-frequency"), Some(0x0102_0304));
        let dtb = timer_with(&24_000_000u32.to_be_bytes());
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock-frequency"), Some(24_000_000));
    }

    #[test]
    fn root_child_prop_eight_byte_value() {
        // 八字节值：高 32 位不丢。
        let dtb = timer_with(&0x0000_0001_0000_0000u64.to_be_bytes());
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock-frequency"), Some(0x1_0000_0000));
    }

    #[test]
    fn root_child_prop_node_or_prop_absent() {
        // 节点缺席：只有兄弟节点带同名属性 → None。
        let cf24 = 24_000_000u32.to_be_bytes();
        let dtb = build_tree(&[Node {
            name: "chosen",
            props: &[("clock-frequency", &cf24[..])],
            children: &[],
        }]);
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock-frequency"), None);
        // 节点在、属性缺席 → None。
        let dtb = build_tree(&[Node {
            name: "timer",
            props: &[("compatible", b"arm,armv8-timer\0")],
            children: &[],
        }]);
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock-frequency"), None);
        // 属性名差一个后缀、或只给前缀：都不命中。
        let dtb = timer_with(&cf24);
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock-frequenc"), None);
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock"), None);
    }

    #[test]
    fn root_child_prop_ignores_deeper_layer() {
        let cf24 = 24_000_000u32.to_be_bytes();
        let cf62 = 62_500_000u32.to_be_bytes();
        // 同名节点挂得更深（/soc/timer，深度 3）：根下无别的 timer → None。
        let dtb = build_tree(&[Node {
            name: "soc",
            props: &[],
            children: &[Node {
                name: "timer",
                props: &[("clock-frequency", &cf24[..])],
                children: &[],
            }],
        }]);
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock-frequency"), None);
        // 更深一层夹着同名属性、`timer` 自己还有子节点：只取深度 2 节点自己的属性。
        let dtb = build_tree(&[Node {
            name: "timer",
            props: &[("clock-frequency", &cf62[..])],
            children: &[Node {
                name: "timer",
                props: &[("clock-frequency", &cf24[..])],
                children: &[],
            }],
        }]);
        assert_eq!(root_child_prop(&dtb, b"timer", b"clock-frequency"), Some(62_500_000));
    }

    #[test]
    fn root_child_prop_rejects_bad_value_len() {
        // 值长不是 4 或 8 字节（0、3、5、12）→ None。
        for bad in [&b""[..], &[0u8; 3][..], &[0u8; 5][..], &[0u8; 12][..]] {
            let dtb = timer_with(bad);
            assert_eq!(
                root_child_prop(&dtb, b"timer", b"clock-frequency"),
                None,
                "值长 {} 须拒",
                bad.len()
            );
        }
    }

    #[test]
    fn root_child_prop_rejects_bad_magic_and_truncation() {
        let good = timer_with(&24_000_000u32.to_be_bytes());
        assert_eq!(root_child_prop(&good, b"timer", b"clock-frequency"), Some(24_000_000));
        // 坏魔数。
        let mut bad = good.clone();
        bad[0] ^= 0xFF;
        assert_eq!(root_child_prop(&bad, b"timer", b"clock-frequency"), None);
        // 截断一：totalsize 声明超实长。
        let mut over = good.clone();
        over.truncate(over.len() - 4);
        assert_eq!(root_child_prop(&over, b"timer", b"clock-frequency"), None);
        // 截断二：结构块中途断（属性头只余一半）——totalsize 改实长、字符串块
        // 偏移挪到界内，头检全过、走查中越界 → None。
        let mut cut = good.clone();
        let cut_at = STRUCT_OFF + 8 + 12 + 6; // 根 BEGIN+名（8）→ timer BEGIN+名（12）→ 属性头第 6 字节
        cut.truncate(cut_at);
        cut[4..8].copy_from_slice(&(cut_at as u32).to_be_bytes());
        cut[OFF_DT_STRINGS..OFF_DT_STRINGS + 4].copy_from_slice(&(FDT_HEADER_LEN as u32).to_be_bytes());
        assert_eq!(root_child_prop(&cut, b"timer", b"clock-frequency"), None);
        // 头都不足。
        assert_eq!(root_child_prop(&[], b"timer", b"clock-frequency"), None);
        assert_eq!(root_child_prop(&[0; 8], b"timer", b"clock-frequency"), None);
    }

    #[test]
    fn early_plan_selects_runtime_uart_gic_and_subtracts_split_nomap() {
        fn reg(mut pairs: Vec<(u64, u64)>) -> Vec<u8> {
            let mut out = Vec::new();
            for (base, size) in pairs.drain(..) {
                out.extend_from_slice(&be64(base));
                out.extend_from_slice(&be64(size));
            }
            out
        }
        let dram = reg(vec![(0x4000_0000, 0x1000_0000), (0x8000_0000, 0x0800_0000)]);
        let tz = reg(vec![(0x4580_0000, 0x0080_0000)]);
        let pil = reg(vec![(0x8200_0000, 0x0100_0000)]);
        let ramoops = reg(vec![(0x47f0_0000, 0x0010_0000)]);
        let serial_reg = reg(vec![(0x0c1f_0000, 0x1000)]);
        let gic_reg = reg(vec![(0x17a0_0000, 0x10000), (0x17a6_0000, 0x200000)]);
        let memory_props = [("reg", dram.as_slice())];
        let tz_props = [("reg", tz.as_slice()), ("no-map", &[][..])];
        let pil_props = [("reg", pil.as_slice()), ("no-map", &[][..])];
        let ramoops_props = [("reg", ramoops.as_slice()), ("compatible", b"ramoops\0" as &[u8])];
        let serial_props = [("reg", serial_reg.as_slice()), ("compatible", b"qcom,qup-uart\0" as &[u8])];
        let gic_props = [("reg", gic_reg.as_slice()), ("compatible", b"arm,gic-v3\0" as &[u8])];
        let timer_props = [("compatible", b"arm,armv8-timer\0" as &[u8]), ("clock-frequency", &19_200_000u32.to_be_bytes()[..])];
        let chosen_props = [("stdout-path", b"/soc/serial@c1f0000:115200n8\0" as &[u8])];
        let psci_props = [("method", b"smc\0" as &[u8])];
        let memory = Node { name: "memory@40000000", props: &memory_props, children: &[] };
        let tz_node = Node { name: "tz@45800000", props: &tz_props, children: &[] };
        let pil_node = Node { name: "pil@82000000", props: &pil_props, children: &[] };
        let ramoops_node = Node { name: "ramoops@47f00000", props: &ramoops_props, children: &[] };
        let reserved_children = [tz_node, pil_node, ramoops_node];
        let reserved = Node { name: "reserved-memory", props: &[], children: &reserved_children };
        let serial = Node { name: "serial@c1f0000", props: &serial_props, children: &[] };
        let gic = Node { name: "interrupt-controller@17a00000", props: &gic_props, children: &[] };
        let soc_children = [serial, gic];
        let soc = Node { name: "soc", props: &[], children: &soc_children };
        let chosen = Node { name: "chosen", props: &chosen_props, children: &[] };
        let timer = Node { name: "timer", props: &timer_props, children: &[] };
        let psci = Node { name: "psci", props: &psci_props, children: &[] };
        let children = [memory, reserved, chosen, soc, timer, psci];
        let dtb = build_tree(&children);
        let plan = parse_early_plan(&dtb).expect("valid runtime fixture");
        assert_eq!(plan.dram_bank_count, 2);
        assert_eq!(plan.no_map_count, 2);
        assert_eq!(plan.ramoops.unwrap().base, 0x47f0_0000);
        assert_eq!(plan.uart.unwrap().base, 0x0c1f_0000);
        assert_eq!(plan.uart_kind, Some(EarlyUartKind::UartDm));
        assert_eq!(plan.gicd.unwrap().base, 0x17a0_0000);
        assert_eq!(plan.gicr.unwrap().base, 0x17a6_0000);
        assert_eq!(plan.timer_frequency_hz, 19_200_000);
        assert_eq!(plan.psci.unwrap().method, EarlyPsciMethod::Smc);
        assert!(plan.usable_bank_count >= 3);
        let mut truncated = dtb.clone();
        truncated.truncate(truncated.len() - 4);
        assert!(parse_early_plan(&truncated).is_none());
        let mut bad_magic = dtb;
        bad_magic[0] ^= 0xff;
        assert!(parse_early_plan(&bad_magic).is_none());
    }
    // ---- 外部样件：dtc 产出的设备树（头字段序以规范为准；走查器与手搓夹具同错时这里红）----

    #[test]
    fn parses_dtc_produced_blob() {
        // 头按规范的偏移读得通：结构块与字符串块各自落界内。
        let off_struct = rd32(DTC_SAMPLE_DTB, OFF_DT_STRUCT).unwrap() as usize;
        let off_strings = rd32(DTC_SAMPLE_DTB, OFF_DT_STRINGS).unwrap() as usize;
        assert!(off_struct < DTC_SAMPLE_DTB.len());
        assert!(off_strings < DTC_SAMPLE_DTB.len());
        assert_eq!(
            rd32(DTC_SAMPLE_DTB, 4).unwrap() as usize,
            DTC_SAMPLE_DTB.len(),
            "样件 totalsize 须等于实长"
        );
        assert_eq!(
            root_child_prop(DTC_SAMPLE_DTB, b"timer", b"clock-frequency"),
            Some(DTC_SAMPLE_TIMER_HZ),
            "dtc 样件的 /timer clock-frequency 须读出"
        );
        assert_eq!(
            find_initrd(DTC_SAMPLE_DTB),
            Some(DTC_SAMPLE_INITRD),
            "dtc 样件的 /chosen initrd 区间须读出"
        );
        // 深层同名节点不是根的直接子节点：样件里没有第二个根下 timer，换成只存在于深层的名字应 None。
        assert_eq!(root_child_prop(DTC_SAMPLE_DTB, b"soc", b"clock-frequency"), None);
    }

    // ---- find_memory_top（2026-12-03 小内存机：设备树 /memory 是无交接结构路的帧窗真值源）----

    /// 构一棵带根属性与多个根直接子节点（各带属性）的最小合法 FDT。
    fn build_fdt<'a>(
        root_props: &[(&'a str, Vec<u8>)],
        children: &[(&'a str, &[(&'a str, Vec<u8>)])],
    ) -> Vec<u8> {
        fn intern<'x>(
            strings: &mut Vec<u8>,
            map: &mut std::collections::HashMap<&'x str, usize>,
            name: &'x str,
        ) {
            use std::collections::hash_map::Entry;
            if let Entry::Vacant(e) = map.entry(name) {
                e.insert(strings.len());
                strings.extend_from_slice(name.as_bytes());
                strings.push(0);
            }
        }
        fn push_prop(
            dt: &mut Vec<u8>,
            name_off: &std::collections::HashMap<&str, usize>,
            name: &str,
            val: &[u8],
        ) {
            dt.extend_from_slice(&be32(FDT_PROP));
            dt.extend_from_slice(&be32(val.len() as u32));
            dt.extend_from_slice(&be32(name_off[name] as u32));
            dt.extend_from_slice(val);
            let pad = (4 - (val.len() & 3)) & 3;
            dt.extend(std::iter::repeat(0u8).take(pad));
        }
        let mut strings: Vec<u8> = Vec::new();
        let mut name_off = std::collections::HashMap::<&str, usize>::new();
        for (n, _) in root_props {
            intern(&mut strings, &mut name_off, n);
        }
        for (_, props) in children {
            for (n, _) in props.iter() {
                intern(&mut strings, &mut name_off, n);
            }
        }
        let mut dt = Vec::new();
        for v in [0u32, 0, 0, 0, 0, 17, 16, 0, 0, 0] {
            dt.extend_from_slice(&be32(v));
        }
        dt.extend_from_slice(&[0u8; RSV_TERM_LEN]);
        let off_struct = dt.len();
        dt.extend_from_slice(&be32(FDT_BEGIN_NODE));
        dt.push(0);
        dt.extend_from_slice(&[0; 3]);
        for (n, v) in root_props {
            push_prop(&mut dt, &name_off, n, v);
        }
        for (name, props) in children {
            dt.extend_from_slice(&be32(FDT_BEGIN_NODE));
            dt.extend_from_slice(name.as_bytes());
            dt.push(0);
            while dt.len() & 3 != 0 {
                dt.push(0);
            }
            for (n, v) in props.iter() {
                push_prop(&mut dt, &name_off, n, v);
            }
            dt.extend_from_slice(&be32(FDT_END_NODE));
        }
        dt.extend_from_slice(&be32(FDT_END_NODE));
        dt.extend_from_slice(&be32(FDT_END));
        while dt.len() & 3 != 0 {
            dt.push(0);
        }
        let off_strings = dt.len();
        dt.extend_from_slice(&strings);
        let total = dt.len() as u32;
        dt[0..4].copy_from_slice(&be32(FDT_MAGIC));
        dt[4..8].copy_from_slice(&be32(total));
        dt[8..12].copy_from_slice(&be32(off_struct as u32));
        dt[12..16].copy_from_slice(&be32(off_strings as u32));
        dt[16..20].copy_from_slice(&be32(FDT_HEADER_LEN as u32));
        dt
    }

    const RB: u64 = 0x4000_0000;

    #[test]
    fn find_memory_top_qemu_virt_two_cells() {
        // QEMU virt 形：根 #address-cells=2 / #size-cells=2，memory@40000000 一段。
        let dtb = build_fdt(
            &[("#address-cells", be32(2).to_vec()), ("#size-cells", be32(2).to_vec())],
            &[("memory@40000000", &[("reg", [be64(RB).to_vec(), be64(64 << 20).to_vec()].concat())])],
        );
        assert_eq!(find_memory_top(&dtb, RB), Some(0x4400_0000));
        // 两段 bank（512MiB 机的高半在 0x100000000 上——不覆盖 RAM_BASE 的不参与）。
        let two = build_fdt(
            &[("#address-cells", be32(2).to_vec()), ("#size-cells", be32(2).to_vec())],
            &[("memory@40000000", &[("reg", [
                be64(RB).to_vec(), be64(0x7_8000_0000u64).to_vec(),
                be64(0x1_0000_0000u64).to_vec(), be64(0x8000_0000u64).to_vec(),
            ].concat())])],
        );
        assert_eq!(find_memory_top(&two, RB), Some(0x7_8000_0000 + RB));
    }

    #[test]
    fn find_memory_top_cells_default_and_one_cell() {
        // 根没写 cells：按规范缺省 2/2。
        let d2 = build_fdt(&[], &[("memory", &[("reg", [be64(RB).to_vec(), be64(128 << 20).to_vec()].concat())])]);
        assert_eq!(find_memory_top(&d2, RB), Some(0x4800_0000));
        // 1/1 cells（32 位地址 / u32 长度）。
        let d1 = build_fdt(
            &[("#address-cells", be32(1).to_vec()), ("#size-cells", be32(1).to_vec())],
            &[("memory@40000000", &[("reg", [be32(RB as u32).to_vec(), be32(32 << 20).to_vec()].concat())])],
        );
        assert_eq!(find_memory_top(&d1, RB), Some(0x4200_0000));
        // cells 写 3：畸形，None。
        let bad = build_fdt(
            &[("#address-cells", be32(3).to_vec())],
            &[("memory@40000000", &[("reg", [be64(RB).to_vec(), be64(1 << 20).to_vec()].concat())])],
        );
        assert_eq!(find_memory_top(&bad, RB), None);
    }

    #[test]
    fn find_memory_top_reject_faces() {
        // 无 /memory 节点。
        let none = build_fdt(&[], &[("chosen", &[("bootargs", b"x\0".to_vec())])]);
        assert_eq!(find_memory_top(&none, RB), None);
        // 名字只是前缀相似（memorycard 不是 memory 节点）。
        let sim = build_fdt(&[], &[("memorycard", &[("reg", [be64(RB).to_vec(), be64(1 << 20).to_vec()].concat())])]);
        assert_eq!(find_memory_top(&sim, RB), None);
        // 区间不覆盖 RAM_BASE（别的设备的内存）。
        let elsewhere = build_fdt(&[], &[("memory@90000000", &[("reg", [be64(0x9000_0000u64).to_vec(), be64(1 << 20).to_vec()].concat())])]);
        assert_eq!(find_memory_top(&elsewhere, RB), None);
        // reg 长度不是整对、空 reg、魔数坏：全 None 零 panic。
        let odd = build_fdt(&[], &[("memory@40000000", &[("reg", be64(RB).to_vec())])]);
        assert_eq!(find_memory_top(&odd, RB), None);
        let empty = build_fdt(&[], &[("memory@40000000", &[("reg", Vec::new())])]);
        assert_eq!(find_memory_top(&empty, RB), None);
        let mut broken = build_fdt(&[], &[("memory@40000000", &[("reg", [be64(RB).to_vec(), be64(1 << 20).to_vec()].concat())])]);
        broken[0] = 0;
        assert_eq!(find_memory_top(&broken, RB), None);
        assert_eq!(find_memory_top(&[], RB), None);
        assert_eq!(find_memory_top(&[0; 64], RB), None);
        // 深层的 memory 节点不算根的直接子节点。
        let deep = build_fdt(&[], &[("soc", &[("reg", [be64(RB).to_vec(), be64(1 << 20).to_vec()].concat())])]);
        assert_eq!(find_memory_top(&deep, RB), None);
        // 零长 bank 忽略；地址加长度回卷按 None（checked 拒）。
        let zero = build_fdt(&[], &[("memory@40000000", &[("reg", [be64(RB).to_vec(), be64(0).to_vec()].concat())])]);
        assert_eq!(find_memory_top(&zero, RB), None);
    }

    /// dtc 真产的 QEMU virt 形设备树（根 2/2 cells、memory@40000000、多一个无关子节点）——
    /// 与手搓夹具同错的防线。源：
    /// ```text
    /// /dts-v1/;
    /// / { #address-cells = <0x02>; #size-cells = <0x02>;
    ///      memory@40000000 { reg = <0x00 0x40000000 0x00 0x10000000>; };
    ///      timer { clock-frequency = <0x03b9aca0>; }; };
    /// ```
    #[test]
    fn find_memory_top_on_dtc_sample() {
        if std::process::Command::new("dtc").arg("-v").output().is_err() {
            eprintln!("dtbface: dtc 缺席——真样件腿 skip（手搓夹具腿兜底）");
            return;
        }
        let src = "/dts-v1/;\n/ { #address-cells = <0x02>; #size-cells = <0x02>;\n  memory@40000000 { reg = <0x00 0x40000000 0x00 0x10000000>; };\n  timer { clock-frequency = <0x03b9aca0>; };\n};\n";
        let out = std::process::Command::new("dtc")
            .arg("-I").arg("dts").arg("-O").arg("dtb")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .and_then(|mut c| {
                use std::io::Write;
                c.stdin.take().unwrap().write_all(src.as_bytes())?;
                c.wait_with_output()
            })
            .expect("dtc 跑挂");
        assert!(out.status.success(), "dtc 编译失败");
        assert_eq!(find_memory_top(&out.stdout, RB), Some(0x5000_0000));
        assert_eq!(root_child_prop(&out.stdout, b"timer", b"clock-frequency"), Some(62_500_000));
    }

    #[test]
    fn multi_dram_nomap_and_ramoops_on_dtc_sample() {
        if std::process::Command::new("dtc").arg("-v").output().is_err() {
            return;
        }
        let src = r#"/dts-v1/;
/ {
    #address-cells = <0x02>;
    #size-cells = <0x02>;
    memory@80000000 {
        reg = <0x00 0x80000000 0x00 0x40000000
               0x00 0xC0000000 0x00 0x40000000>;
    };
    reserved-memory {
        #address-cells = <0x02>;
        #size-cells = <0x02>;
        tz@85800000 {
            no-map;
            reg = <0x00 0x85800000 0x00 0x02000000>;
        };
        ramoops@8b000000 {
            compatible = "ramoops";
            no-map;
            reg = <0x00 0x8B000000 0x00 0x00100000>;
        };
    };
};
"#;
        let out = std::process::Command::new("dtc")
            .arg("-I").arg("dts").arg("-O").arg("dtb")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .and_then(|mut c| {
                use std::io::Write;
                c.stdin.take().unwrap().write_all(src.as_bytes())?;
                c.wait_with_output()
            })
            .expect("dtc 跑挂");
        assert!(out.status.success(), "dtc 编译失败");

        let mut dram = [MemRegion { base: 0, size: 0 }; MAX_DRAM_REGIONS];
        let n_dram = parse_dram_regions(&out.stdout, &mut dram).unwrap();
        assert_eq!(n_dram, 2);

        let mut nomap = [MemRegion { base: 0, size: 0 }; MAX_DRAM_REGIONS];
        let n_nomap = parse_nomap_regions(&out.stdout, &mut nomap).unwrap();
        assert_eq!(n_nomap, 2);

        let ramoops = parse_ramoops_region(&out.stdout).unwrap();
        assert_eq!(ramoops, MemRegion { base: 0x8B00_0000, size: 0x0010_0000 });

        let mut usable = [MemRegion { base: 0, size: 0 }; MAX_DRAM_REGIONS];
        let n_usable = subtract_nomap(&dram[..n_dram], &nomap[..n_nomap], &mut usable);
        assert_eq!(n_usable, 4);
        assert_eq!(usable[0], MemRegion { base: 0x8000_0000, size: 0x0580_0000 });
        assert_eq!(usable[1], MemRegion { base: 0x8780_0000, size: 0x0380_0000 });
        assert_eq!(usable[2], MemRegion { base: 0x8B10_0000, size: 0x34F0_0000 });
        assert_eq!(usable[3], MemRegion { base: 0xC000_0000, size: 0x4000_0000 });
    }
}
