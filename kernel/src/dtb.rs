//! 最小 FDT（flattened device tree）walker——P4 余项 G-eco 入机侧第一刀。
//!
//! 用途：解析设备树。两个消费面——`/chosen` 的 initrd 物理区间
//!（`linux,initrd-start/end`，[`boot_probe`]）与取频补值（`/timer` 节点的
//! `clock-frequency`，[`root_child_prop`]；hal 总体设计频率契约：寄存器读零时
//! 先取设备树补值）。
//!
//! 递送两条通道：入口 x0 是**真机/Linux boot 协议**的递送形态（[`boot_slice`]）
//! ——QEMU 非 Linux ELF `-kernel` 直加载不走此协议（x0=0、RAM 无 DTB、`-initrd`
//! 不加载，2026-10 实证；`-dtb` 交回的设备树同样不给 x0，2026-11 实证）；QEMU
//! 路由 fw_cfg 具名文件 `opt/berry/dtb` 递送设备树字节（[`fwcfg_slice`]——
//! rootfs 同款通道，见 `arch/aarch64/src/fwcfg.rs`；在席时取频补值一路以它为准，
//! initrd 探测只认 x0）。本模块把区间解析出来——后续步包成只读 VMO 形对象交
//! svcmgr（cpio/ELF 解析全在用户态；内核只补「物理段变对象」原语，微内核原则）。
//!
//! **判定律单源（W3-Q18）**：rd32/cstr_at/prop_u64 界检读 + 迭代 walk 状态机
//!（token 推进律/根直接子节点深度判/4 对齐步进/畸形九态全 None 零 panic）在
//! `berry-dtbface`（host 可测钉板），`find_initrd` 与 `root_child_prop` 共用同一
//! 份走查器。本文件只保留物理臂——[`boot_slice`]（`from_raw_parts` 高半直映切片
//! + RAM 界检）与调它的 [`boot_probe`]，属内核侧「地址怎么解」，「字节怎么判」
//! 在 dtbface。
//!
//! 纪律（自外迁前逐字继承）：
//! - **纯函数、零 panic**——DTB 虽来自 QEMU（可信），畸形输入（坏魔数/
//!   越界偏移/截断/未知 token）一律 `None`，boot 侧降级为「无 initrd」
//!   存活（ABI §8.0「永不 panic」同源精神）。
//! - FDT 大端字段全 `from_be`；结构块偏移由推进逻辑保证 4 对齐。
//! - 迭代 walk 不递归——恶意深嵌套只耗 cycle 不炸栈，自然终止
//!   （每 token 至少前进 4 字节，越界即 `None` 出口）。

pub use berry_dtbface::find_initrd; // 单源 re-export（ktest M 段消费）
pub use berry_dtbface::find_memory_top; // 单源 re-export（无交接结构路 /memory 探测）
pub use berry_dtbface::{EarlyPlatformPlan, EarlyPsci, EarlyPsciMethod, EarlyUartKind, RegRegion};
pub use berry_dtbface::root_child_prop; // 单源 re-export（取频补值消费面）
use berry_dtbface::rd32;
use berry_hal_aarch64::fwcfg;
use berry_hal_aarch64::{RAM_BASE, RAM_TOP};
use berry_mm::va::phys_to_virt;

/// FDT 头固定 10 个 u32（magic/totalsize/off_dt_struct/off_dt_strings/off_mem_rsvmap/
/// version/last_comp/boot_cpuid/size_strings/size_struct——字段序同 berry-dtbface 的
/// 头偏移常量，外部锚是那边的 `DTC_SAMPLE_DTB`）。
const FDT_HEADER_LEN: usize = 40;

/// QEMU 路设备树的 fw_cfg 具名文件名（`tools/fwcfg-keys.toml` 同名键；注入方只有
/// `tools/boot-probes.sh dtbfreq`）。
pub const DTB_FWCFG_NAME: &str = "opt/berry/dtb";
/// fw_cfg 递送的设备树字节帽——QEMU virt 的设备树约 8KiB；超帽按缺席处理（boot 期
/// 不为一件探针载具做大分配）。
const DTB_FWCFG_MAX: usize = 64 * 1024;

/// boot 侧 DTB 直映切片：入口 x0 的 DTB 物理地址 → 高半直映字节切片
///（[`boot_probe`] 与取频补值共用）。
///
/// 界是本靴的帧窗 `[RAM_BASE, mm::ram_top())`（[`mm::init`](crate::mm::init) 定下的
/// 实际 RAM 顶——`-kernel` 路 128MiB、EFI 路按内存图修正），不是 HAL 的 256MiB
/// 最大窗：窗内才有 RAM，窗外盲读是外部中止。`dtb_pa` 落在窗外、或离窗顶不足 8
/// 字节（读不到头里的 `totalsize`）、`mm::init` 之前调用、`totalsize` 不足头长，
/// 一律 `None`；`totalsize` 以「到帧窗顶」为上限截（界检是纪律不是不信任）。
pub fn boot_slice(dtb_pa: usize) -> Option<&'static [u8]> {
    boot_slice_with_top(dtb_pa, crate::mm::ram_top())
}

/// Same physical DTB view with an explicit frame-window top.  `mm::init`
/// uses this before publishing `RAM_TOP_ACTUAL`, so the runtime FDT remains
/// the first source used for no-map and device-resource reservation.
pub fn boot_slice_with_top(dtb_pa: usize, top: usize) -> Option<&'static [u8]> {
    if top == 0 {
        return None;
    }
    if dtb_pa < RAM_BASE || dtb_pa >= top || top - dtb_pa < 8 { return None; }
    // 先只读头 8 字节拿 totalsize（u8 读无对齐要求）。
    // SAFETY: boot 单线程；pa 已界检在 [RAM_BASE, top - 8]，帧窗内才有 RAM、
    // 高半直映 L2 覆盖整个最大窗——8 字节读落在已映射的 RAM 块内。
    let hdr = unsafe { core::slice::from_raw_parts(phys_to_virt(dtb_pa) as *const u8, 8) };
    let total = rd32(hdr, 4)? as usize;
    if total < FDT_HEADER_LEN { return None; }
    let limit = (top - dtb_pa).min(total);
    // SAFETY: 同上；长度取 totalsize 与帧窗顶的最小值，界内必映。
    Some(unsafe { core::slice::from_raw_parts(phys_to_virt(dtb_pa) as *const u8, limit) })
}

/// Parse the non-QEMU x0 DTB into the same bounded plan captured by the HAL's
/// low-half boot path.  The HAL snapshot wins when present; reparsing is a
/// host/design fallback for callers that enter after MMU setup.
pub fn early_platform_plan(dtb_pa: usize, top: usize) -> Option<EarlyPlatformPlan> {
    berry_dtbface::parse_early_platform_plan(boot_slice_with_top(dtb_pa, top)?)
}

/// QEMU 路的设备树字节：fw_cfg 具名文件 [`DTB_FWCFG_NAME`] 整读进堆缓冲（须在堆
/// 可用之后调用——`rust_main` 的取频块在 `mm::init` 之后）。键缺席、空件、超帽
/// [`DTB_FWCFG_MAX`] 或读失败一律 `None`，按设备树缺席降级。
pub fn fwcfg_slice() -> Option<alloc::vec::Vec<u8>> {
    let entry = fwcfg::find_file(DTB_FWCFG_NAME)?;
    if entry.size == 0 || entry.size as usize > DTB_FWCFG_MAX {
        return None;
    }
    let len = entry.size as usize;
    // Wave 2J 加固：fallible 预分配替代可 abort 的 `vec![0; len]`（ABI §8.0 永不 OOM panic）。
    let mut buf = alloc::vec::Vec::new();
    if buf.try_reserve_exact(len).is_err() {
        return None;
    }
    buf.resize(len, 0);
    if !fwcfg::read_to(&entry, &mut buf) {
        return None;
    }
    Some(buf)
}

/// boot 侧探测：入口 x0 的 DTB 物理地址 → 高半直映切片 → `/chosen` 区间。
pub fn boot_probe(dtb_pa: usize) -> Option<(u64, u64)> {
    find_initrd(boot_slice(dtb_pa)?)
}

/// `direct_boot_spans` 的结果：DTB 本体与 `/chosen` initrd 的已验证区间。
#[derive(Debug, Default)]
pub struct DirectBootSpans {
    /// DTB 本体 `[pa, pa+len)`；`None` = 无效或缺席。
    pub dtb: Option<(usize, usize)>,
    /// initrd `[start, end)`；`None` = 无效或缺席。
    pub initrd: Option<(u64, u64)>,
}

/// `mm::init` 构造帧分配器后、发出第一页前调用的 DTB 直入路保留区间解析。
///
/// 与 [`direct_memory_top`] 不同，本函数使用**实际帧窗顶** `ram_top`：
/// DTB 本体必须完整落在窗内且不与内核镜像重叠；`/chosen` initrd
/// 同样须完整落窗、不与内核重叠且不越 rootfs 总量帽。两个区间都只做
/// 值域校验，不读 initrd 内容——内容读取仍归 rootfs 装载链。
pub fn direct_boot_spans(dtb_pa: usize, ram_top: usize, kernel_end: usize) -> DirectBootSpans {
    let mut spans = DirectBootSpans::default();
    if dtb_pa < RAM_BASE || dtb_pa >= ram_top || ram_top - dtb_pa < 8 {
        return spans;
    }
    // SAFETY: boot 单线程；pa 已界检在 [RAM_BASE, ram_top - 8]，高半直映
    // L2 覆盖整个 HAL 最大窗——8 字节读落在已映射的 RAM 块内。
    let hdr = unsafe { core::slice::from_raw_parts(phys_to_virt(dtb_pa) as *const u8, 8) };
    let Some(total_u32) = rd32(hdr, 4) else {
        return spans;
    };
    let total = total_u32 as usize;
    if total < FDT_HEADER_LEN || total > DTB_FWCFG_MAX || total > ram_top - dtb_pa {
        return spans;
    }
    if !berry_rootface::dtb_span_ok(
        dtb_pa as u64,
        total as u64,
        RAM_BASE as u64,
        ram_top as u64,
        kernel_end as u64,
    ) {
        return spans;
    }
    spans.dtb = Some((dtb_pa, total));
    // SAFETY: total 已界检在 [FDT_HEADER_LEN, ram_top - dtb_pa] 且 ≤ 64KiB。
    let slice = unsafe { core::slice::from_raw_parts(phys_to_virt(dtb_pa) as *const u8, total) };
    if let Some((start, end)) = find_initrd(slice) {
        let overlaps_dtb = spans
            .dtb
            .is_some_and(|(pa, len)| {
                start < (pa + len) as u64 && end > pa as u64
            });
        if !overlaps_dtb
            && berry_rootface::initrd_span_ok(
                start,
                end,
                RAM_BASE as u64,
                ram_top as u64,
                kernel_end as u64,
            )
        {
            spans.initrd = Some((start, end));
        }
    }
    spans
}

/// `mm::init` 之前从入口 x0 设备树读 `/memory` 区间末址（Linux boot 协议直入路）：
/// 此时尚未定帧窗，界同 `handoff::probe` 取 HAL 最大窗 `[RAM_BASE, RAM_TOP)`
/// 且整树截在 [`DTB_FWCFG_MAX`] 内；x0=0（QEMU `-kernel` ELF）直接 `None`，零盲读风险。
pub fn direct_memory_top(dtb_pa: usize) -> Option<u64> {
    if dtb_pa < RAM_BASE || dtb_pa >= RAM_TOP || RAM_TOP - dtb_pa < 8 {
        return None;
    }
    // SAFETY: boot 单线程；pa 已界检在 HAL 直映窗 [RAM_BASE, RAM_TOP - 8]
    // 且高半直映 L2 已覆盖全窗；仅在 Linux boot 协议传了非零 x0 时到达。
    let hdr = unsafe { core::slice::from_raw_parts(phys_to_virt(dtb_pa) as *const u8, 8) };
    let total = rd32(hdr, 4)? as usize;
    if total < FDT_HEADER_LEN || total > DTB_FWCFG_MAX || total > RAM_TOP - dtb_pa {
        return None;
    }
    // SAFETY: 同上，total 已界检在窗内且 ≤ 64KiB。
    let slice = unsafe { core::slice::from_raw_parts(phys_to_virt(dtb_pa) as *const u8, total) };
    find_memory_top(slice, RAM_BASE as u64)
}
