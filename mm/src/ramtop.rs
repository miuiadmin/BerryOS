//! EFI RAM 顶修正与帧源选择纯面（W3-Q35）。
//!
//! **动机**：`kernel/src/mm.rs` 的 `efi_ram_top` 折叠——handoff `dram_top`
//! 可能仍是 128MiB 模板，用 EFI 图里 Conventional 段最大 end 修正（cap 到
//! HAL `RAM_TOP`）——此前只活在 kernel crate 里（只 aarch64-unknown-none
//! 可编），其判定律 host 测不可达：
//! - Conventional 最大 end 的 max 折叠（非 Conventional 段不参与——
//!   firmware 拥有的段不能推高可分配顶）；
//! - 每段 `checked_mul/checked_add` 双回卷拒 + `min(RAM_TOP)` cap；
//! - 终值 `clamp(RAM_BASE, RAM_TOP)` 窗口卫。
//! 本模块把折叠律按值域抽成**纯投影**：BerryHandoff 不进本 crate（kernel
//! 结构），入参 = 纯 `RamTopInputs`（dram_top + 内存图描述符切片——W3-Q24
//! dpgface「Task 判据字段以纯结构投影入参」同款）；kernel 侧走图循环
//! （raw 指针 `desc_at` unsafe 留壳）把描述符投给本函数折叠。
//!
//! 抽离面（与 kernel 侧逐字对齐，改这里的语义 = 改 mm.rs 行为）：
//! - [`fold_conventional_end`]：单描述符 → Conventional 段 end 候选
//!   （`checked_mul(4096)` + `checked_add` 双回卷 None；非 Conventional
//!   None 不参与折叠）；
//! - [`efi_ram_top`]：dram_top 基线 + 描述符集 max 折叠 + `min(ram_top)`
//!   cap + 终值 `clamp(ram_base, ram_top)` 窗口卫；
//! - [`frame_window`]：帧源选择——`Some(handoff)` 路取修正后 ram_top、
//!   `None`（QEMU `-kernel` 直加载路）取 `ram_top_default`
//!   （`RAM_TOP_DEFAULT` 128MiB 常量的参数化镜像）。
//!
//! 与冻结面的关系：`map_ok` 整图形状门在 `berry_mm::memmap`（在册，本
//! 模块复用其 `EFI_CONVENTIONAL` 常量单源）；raw 指针走图（`desc_at`
//! unsafe 臂）留 kernel 壳——本面只钉「给定图形状，顶取多少」的数学。

use crate::memmap::EFI_CONVENTIONAL;

/// 单描述符的页大小视图（与 `memmap::PAGE_U64` 同值；不 re-export 私有常量，
/// 本模块自持镜像并 const assert 对拍——两处 4096 漂移编译期炸响）。
const PAGE_U64: u64 = 4096;
const _: () = assert!(PAGE_U64 == 4096);

/// 纯投影入参：一个内存图描述符的折叠相关字段（kind/physical_start/
/// number_of_pages——`EfiMemdesc` 的判据子集）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescProj {
    pub kind: u32,
    pub physical_start: u64,
    pub number_of_pages: u64,
}

impl DescProj {
    /// 从 `berry_mm::memmap::EfiMemdesc`（镜像 40B 布局）投影。
    #[inline]
    pub fn from_memdesc(d: &crate::memmap::EfiMemdesc) -> Self {
        Self {
            kind: d.kind,
            physical_start: d.physical_start,
            number_of_pages: d.number_of_pages,
        }
    }

    /// kernel 走图臂的逐描述符迭代投影（`(0..n).map(...)` 直喂
    /// [`efi_ram_top`]——raw `desc_at` 解引用留在 kernel 闭包里）。
    #[inline]
    pub fn project_raw(
        map_ok: Option<usize>,
        mut desc_at: impl FnMut(usize) -> crate::memmap::EfiMemdesc,
    ) -> impl Iterator<Item = DescProj> {
        let n = map_ok.unwrap_or(0);
        (0..n).map(move |i| DescProj::from_memdesc(&desc_at(i)))
    }
}

/// 单描述符 → Conventional end 候选。
///
/// - Conventional 段：`start + npages*4096` 的 checked 链——任一回卷
///   `None`（敌意/损坏值不得折叠成巨顶）；
/// - 非 Conventional 段：`None`（firmware/保留段不推高可分配顶——只有
///   真空闲段的最大 end 才是「物理 RAM 实际到这」的证据）。
#[inline]
pub fn fold_conventional_end(d: &DescProj) -> Option<u64> {
    if d.kind != EFI_CONVENTIONAL {
        return None;
    }
    let len = d.number_of_pages.checked_mul(PAGE_U64)?;
    d.physical_start.checked_add(len)
}

/// 描述符类型是不是「RAM 类」——物理内存到哪的证据面。UEFI 类型值里
/// `Unusable`(8) / `MemoryMappedIO`(11) / `MemoryMappedIOPortSpace`(12) /
/// `PalCode`(13) 不是 DRAM（设备窗口与固件代码窗可能在 RAM 之上，拿它封顶
/// 等于没封）；其余（Reserved、Loader/BootServices/Runtime 代码与数据、
/// Conventional、ACPI 回收/保留、PersistentMemory、Unaccepted）都是内存。
#[inline]
pub const fn is_ram_kind(kind: u32) -> bool {
    !matches!(kind, 8 | 11 | 12 | 13)
}

/// 单描述符 → 物理段 end 候选（不分类型；checked 双回卷 `None`）。
#[inline]
pub fn fold_any_end(d: &DescProj) -> Option<u64> {
    let len = d.number_of_pages.checked_mul(PAGE_U64)?;
    d.physical_start.checked_add(len)
}

/// `[start, end)` 与 `[ram_base, ram_top)` 是否相交。
///
/// 高位不相交段（例如 4GiB 起的独立 bank）不能因为 `end.min(ram_top)`
/// 被折叠成 `ram_top`——那会把只插低窗内存的机器误判成满窗。
#[inline]
fn span_intersects_window(start: u64, end: u64, ram_base: u64, ram_top: u64) -> bool {
    end > ram_base && start < ram_top
}

/// EFI RAM 顶修正折叠（kernel `efi_ram_top` 单源）。
///
/// 判序（与 kernel 侧逐字对齐）：
/// 1. 逐描述符折两个 max（先过滤与 `[ram_base, ram_top)` 零交的段，再各自
///    `min(ram_top)` cap、checked 双拒）：
///    `conv` = Conventional 段最大 end（可分配内存到哪的证据）；
///    `phys` = RAM 类段最大 end（物理内存到哪的证据——`is_ram_kind`）；
/// 2. 候选顶 = `max(dram_top, conv)`（模板与可分配证据取高——2026-12-03 前的
///    终值）；
/// 3. **以 `phys` 封顶**（2026-12-03 小内存机修正）：handoff `dram_top` 是
///    装载器写死的 128MiB 模板，机器只插 64MiB 时旧律照样给出 128MiB 窗——
///    buddy 把不存在的页发出去，第一条命令就 EL1 异常（实测 56MiB 真内存 +
///    128MiB 假窗：开机到提示符，跑 `ls` 即崩）。图里一个 RAM 类段都没有
///    （空图/全设备窗）才不封——退旧律；
/// 4. 终值 `clamp(ram_base, ram_top)`——防御 handoff 越窗值（几何哨兵之外
///    的第二道卫；assert 在 kernel init 前置，这里 clamp 保返回值恒在窗内）。
///
/// 入参取迭代器（kernel 侧 no_std 无堆，`(0..n).map(projection)` 直喂——
/// 走图 raw 指针臂留 kernel，折叠数学全在本函数）。
pub fn efi_ram_top<I: IntoIterator<Item = DescProj>>(
    dram_top: u64,
    descs: I,
    ram_base: u64,
    ram_top: u64,
) -> u64 {
    let mut conv: Option<u64> = None;
    let mut phys: Option<u64> = None;
    for d in descs {
        let Some(end) = fold_any_end(&d) else { continue };
        if !span_intersects_window(d.physical_start, end, ram_base, ram_top) {
            continue;
        }
        let end = end.min(ram_top);
        if is_ram_kind(d.kind) {
            phys = Some(phys.map_or(end, |m| m.max(end)));
        }
        if d.kind == EFI_CONVENTIONAL {
            conv = Some(conv.map_or(end, |m| m.max(end)));
        }
    }
    let top = conv.map_or(dram_top, |c| c.max(dram_top));
    let top = phys.map_or(top, |p| top.min(p));
    top.clamp(ram_base, ram_top)
}

/// 无交接结构路（QEMU `-kernel` 直加载 / Linux boot 协议直入）的帧窗顶
/// 折叠：三源取先到的——设备树 `/memory` 折出的 `dtb_top`、fw_cfg
/// `opt/berry/ram-mib` 折出的 `fwcfg_top`、都缺席退 `ram_top_default`
/// （`RAM_TOP_DEFAULT` 128MiB）。三值一律 `clamp(ram_base, ram_top)`。
/// 2026-12-03 前此路只有缺省一值（给少了越界崩、给多了用不上）。
pub fn direct_ram_top(dtb_top: Option<u64>, fwcfg_top: Option<u64>, ram_base: u64, ram_top: u64, ram_top_default: u64) -> u64 {
    dtb_top
        .or(fwcfg_top)
        .unwrap_or(ram_top_default)
        .clamp(ram_base, ram_top)
}

/// 解析 fw_cfg `opt/berry/ram-mib` 字符串（十进制 MiB 整数，允许前导零，前后允许空白与 NUL）→
/// `ram_base + mib * 1 MiB`（夹在 `[ram_base + 16 MiB, ram_top]`）。非数字、零、
/// 小于 16 MiB、溢出均返 `None`（调用方退缺省，绝不把内存压到开不了机）。
pub fn parse_ram_mib(raw: &[u8], ram_base: u64, ram_top: u64) -> Option<u64> {
    let is_pad = |c: u8| c == 0 || c == b' ' || c == b'\t' || c == b'\r' || c == b'\n';
    let mut a = 0;
    let mut b = raw.len();
    while a < b && is_pad(raw[a]) { a += 1; }
    while b > a && is_pad(raw[b - 1]) { b -= 1; }
    let s = &raw[a..b];
    if s.is_empty() {
        return None;
    }
    let mut mib: u64 = 0;
    for &c in s {
        if !c.is_ascii_digit() {
            return None;
        }
        mib = mib.checked_mul(10)?.checked_add((c - b'0') as u64)?;
    }
    if mib < 16 {
        return None;
    }
    let bytes = mib.checked_mul(1024 * 1024)?;
    let end = ram_base.checked_add(bytes)?;
    Some(end.min(ram_top))
}


/// 帧源选择（kernel `mm.rs::init` 的 `ram_top` 装配序单源）。
///
/// - `Some(top)`：EFI 路（handoff 命中且 `efi_ram_top` 已折叠）——用修正顶；
/// - `None`：QEMU `-kernel` 直加载路（无 handoff）——退 `ram_top_default`。
#[inline]
pub fn frame_window(top: Option<u64>, ram_top_default: u64) -> u64 {
    top.unwrap_or(ram_top_default)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memmap::EfiMemdesc;

    // HAL 真值锚（QEMU virt 1GiB 窗 + 128MiB 模板顶——与
    // berry_hal_aarch64 常量同值；host 面不链 HAL，值域镜像钉板）。
    const RAM_BASE: u64 = 0x4000_0000;
    const RAM_TOP: u64 = 0x8000_0000;
    const RAM_TOP_DEFAULT: u64 = 0x4800_0000;

    fn proj(kind: u32, start: u64, npages: u64) -> DescProj {
        DescProj {
            kind,
            physical_start: start,
            number_of_pages: npages,
        }
    }

    fn memdesc(kind: u32, start: u64, npages: u64) -> EfiMemdesc {
        EfiMemdesc {
            kind,
            _pad: 0,
            physical_start: start,
            virtual_start: 0,
            number_of_pages: npages,
            attribute: 0,
        }
    }

    // ---- T1. fold_conventional_end：类型分流 + checked 双拒 ----

    #[test]
    fn t1_fold_by_kind_and_checked() {
        // Conventional 段：end = start + npages*4096。
        assert_eq!(fold_conventional_end(&proj(7, 0x4000_0000, 16)), Some(0x4001_0000));
        // 非 Conventional（firmware/loader/保留）不参与——None。
        for kind in [0u32, 2, 4, 5, 6, 10, 11] {
            assert_eq!(
                fold_conventional_end(&proj(kind, 0x4700_0000, 1024)),
                None,
                "kind={kind} 非 Conventional 不折叠"
            );
        }
        // checked 双拒：npages*4096 回卷 / start+len 回卷 → None（不折叠巨顶）。
        assert_eq!(fold_conventional_end(&proj(7, 0, u64::MAX / 4096 + 1)), None);
        assert_eq!(fold_conventional_end(&proj(7, u64::MAX - 4096, 2)), None);
        // 零页 Conventional：end = start（合法零长段，折叠值即 start）。
        assert_eq!(fold_conventional_end(&proj(7, 0x4200_0000, 0)), Some(0x4200_0000));
    }

    // ---- T2. efi_ram_top：max 折叠 + cap + clamp ----

    #[test]
    fn t2_template_top_upgraded_by_conventional_max() {
        // 128MiB 模板 + 图里 Conventional 到 0x4F80_0000 → 顶修正到 248MiB。
        let descs = [
            proj(4, 0x4000_0000, 0x600), // LoaderData 6MiB——不推 conv
            proj(7, 0x4060_0000, 0xF200), // Conventional 到 0x4F80_0000
            proj(7, 0x4100_0000, 0x100),  // 小 Conventional——max 不退
        ];
        let top = efi_ram_top(RAM_TOP_DEFAULT, descs, RAM_BASE, RAM_TOP);
        assert_eq!(top, 0x4F80_0000);
        // 顶上的 RAM 全被LoaderData 占着（自取帧缓冲贴着模板顶）：conv 低于模板，
        // 但物理内存到模板顶——取高 = 模板不退（2026-12-03 前的旧律原样保留）。
        let loader_on_top = [
            proj(7, 0x4000_0000, 0x1000), // Conventional 只到 16MiB
            proj(4, 0x4100_0000, 0x7000), // LoaderData 顶到 128MiB
        ];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, loader_on_top, RAM_BASE, RAM_TOP), RAM_TOP_DEFAULT);
    }

    #[test]
    fn t2_small_ram_machine_clamped_by_phys() {
        // 小内存机（2026-12-03）：机器只插 64MiB，模板仍是 128MiB——旧律给 128MiB 窗、
        // buddy 发出 nonexistent 页；新律以 RAM 类段最大 end 封顶。
        let small = [
            proj(4, 0x4000_0000, 0x600),
            proj(7, 0x4060_0000, 0x3900), // Conventional 到 0x43F0_0000
            proj(6, 0x43F0_0000, 0x100),  // RuntimeServicesData 顶到 64MiB
        ];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, small, RAM_BASE, RAM_TOP), 0x4400_0000);
        // 设备窗在 RAM 之上不是物理内存证据：MMIO / 端口 / PalCode / Unusable 既不
        // 拉高 phys（64MiB 机上即使高址有设备窗也仍封在 64MiB），纯设备图也退旧律。
        for kind in [8u32, 11, 12, 13] {
            assert!(!is_ram_kind(kind));
            let ram64_plus_mmio = [proj(7, 0x4000_0000, 0x4000), proj(kind, 0x4E00_0000, 0x1000)];
            assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, ram64_plus_mmio, RAM_BASE, RAM_TOP), 0x4400_0000, "kind={kind}");
            let mmio_only = [proj(kind, 0x4000_0000, 0x800)];
            assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, mmio_only, RAM_BASE, RAM_TOP), RAM_TOP_DEFAULT, "kind={kind}");
        }
        for kind in [0u32, 1, 2, 3, 4, 5, 6, 7, 9, 10, 14, 15] {
            assert!(is_ram_kind(kind), "kind={kind} 是 RAM 类");
        }
        // 顶上的固件保留段（Reserved=0）也是「物理内存到这」的证据。
        let reserved_top = [proj(7, 0x4000_0000, 0x800), proj(0, 0x4080_0000, 0x800)];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, reserved_top, RAM_BASE, RAM_TOP), 0x4100_0000);
        // 真内存 512MiB / 1GiB（2026-12-03 窗扩至 1GiB）：封顶不生效、Conventional 全收。
        let ram512 = [proj(7, 0x4000_0000, 0x2_0000)]; // 512MiB → 0x6000_0000
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, ram512, RAM_BASE, RAM_TOP), 0x6000_0000);
        let ram1g = [proj(7, 0x4000_0000, 0x4_0000)]; // 1GiB → 0x8000_0000
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, ram1g, RAM_BASE, RAM_TOP), RAM_TOP);
    }

    #[test]
    fn t2_high_bank_outside_window_ignored() {
        // 低窗只有 64MiB，另有一个 4GiB 起的独立高位 bank——旧律把高位段
        // end min(ram_top) 折成 1GiB，误把满窗当物理内存证据。
        let low = [
            proj(7, 0x4000_0000, 0x3F00),
            proj(6, 0x43F0_0000, 0x100),
        ];
        let high = [
            proj(7, 0x1_0000_0000, 0x4000),
            proj(6, 0x1_0400_0000, 0x100),
        ];
        let descs = low.into_iter().chain(high);
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, descs, RAM_BASE, RAM_TOP), 0x4400_0000);
        // 恰触窗基（end == ram_base）与恰触窗顶（start == ram_top）都零交，
        // 不得折叠；跨窗基进入窗内的段照常参与。
        let touch_base = [proj(7, 0x3F00_0000, 0x1000)];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, touch_base, RAM_BASE, RAM_TOP), RAM_TOP_DEFAULT);
        let touch_top = [proj(7, RAM_TOP, 1)];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, touch_top, RAM_BASE, RAM_TOP), RAM_TOP_DEFAULT);
        let cross_base = [proj(7, 0x3FFF_F000, 0x2000)];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, cross_base, RAM_BASE, RAM_TOP), 0x41FF_F000);
    }

    #[test]
    fn t2_non_conventional_never_raises_conv() {
        // firmware 段 end 越模板——非 Conventional 不推高（只认真空闲证据）；
        // 但它是 RAM 类段，若在模板之上只做封顶证据、不抬顶。
        let descs = [proj(5, 0x4C00_0000, 0x3FFF)];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, descs, RAM_BASE, RAM_TOP), RAM_TOP_DEFAULT);
        // 空图：模板原样。
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, [], RAM_BASE, RAM_TOP), RAM_TOP_DEFAULT);
    }

    #[test]
    fn t2_cap_and_clamp() {
        // Conventional end 越窗顶（敌意图）：min(ram_top) cap 后折叠。
        let descs = [proj(7, 0x7F00_0000, 0x1_0000)];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, descs, RAM_BASE, RAM_TOP), RAM_TOP);
        // handoff dram_top 越窗（几何哨兵前的防御面）：clamp 回窗内。
        assert_eq!(efi_ram_top(u64::MAX, [], RAM_BASE, RAM_TOP), RAM_TOP);
        assert_eq!(efi_ram_top(0, [], RAM_BASE, RAM_TOP), RAM_BASE);
        // 回卷候选被 checked 拒：不折叠、模板保持。
        let evil = [proj(7, 0, u64::MAX / 4096 + 1)];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, evil, RAM_BASE, RAM_TOP), RAM_TOP_DEFAULT);
        // 回卷的 RAM 类段同样不参与封顶（不然会把顶压到 0）。
        let evil2 = [proj(4, u64::MAX - 4096, 2)];
        assert_eq!(efi_ram_top(RAM_TOP_DEFAULT, evil2, RAM_BASE, RAM_TOP), RAM_TOP_DEFAULT);
    }

    // ---- T3. 全图形状：map_ok 门 + 折叠的组合合同 ----

    #[test]
    fn t3_map_gate_then_fold() {
        // 组合合同：整图先过 map_ok 形状门（memmap 在册面），过的图才折叠。
        // 合成 3 描述符图（3×40B，窗内 8 对齐）。
        let descs = [
            memdesc(4, 0x4000_0000, 0x600),
            memdesc(7, 0x4060_0000, 0xF200),
            memdesc(7, 0x4100_0000, 0x100),
        ];
        let n = crate::memmap::map_ok(RAM_BASE + 0x1000, 120, 40, 1, RAM_BASE, RAM_TOP);
        assert_eq!(n, Some(3));
        let projs: Vec<DescProj> = descs.iter().map(DescProj::from_memdesc).collect();
        // 投影往返：from_memdesc 字段逐位对齐。
        assert_eq!(projs[1], proj(7, 0x4060_0000, 0xF200));
        assert_eq!(
            efi_ram_top(RAM_TOP_DEFAULT, projs, RAM_BASE, RAM_TOP),
            0x4F80_0000
        );
    }

    // ---- T4. frame_window：帧源两路 ----

    #[test]
    fn t4_frame_window_two_paths() {
        // EFI 路：修正顶直达。
        assert_eq!(frame_window(Some(0x4F80_0000), RAM_TOP_DEFAULT), 0x4F80_0000);
        // QEMU -kernel 直加载路：无 handoff → 模板顶。
        assert_eq!(frame_window(None, RAM_TOP_DEFAULT), RAM_TOP_DEFAULT);
        // 修正顶低于模板（不退化合同：取 Some 本身，不与模板再 max）。
        assert_eq!(frame_window(Some(0x4200_0000), RAM_TOP_DEFAULT), 0x4200_0000);
    }

    #[test]
    fn t4_direct_ram_top_three_sources() {
        // 无交接结构路（2026-12-03）：设备树 > fw_cfg ram-mib > 缺省；一律夹在窗内。
        // 都缺席：缺省 128MiB（既有 -kernel 靴零漂移）。
        assert_eq!(direct_ram_top(None, None, RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT), RAM_TOP_DEFAULT);
        // 只给 fw_cfg（QEMU -m 64M 注 64）。
        assert_eq!(direct_ram_top(None, Some(0x4400_0000), RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT), 0x4400_0000);
        // 只给设备树（真机 /memory 256MiB）。
        assert_eq!(direct_ram_top(Some(0x4A00_0000), None, RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT), 0x4A00_0000);
        // 两个都在：设备树是真硬件事实源，压过 fw_cfg。
        assert_eq!(direct_ram_top(Some(0x4200_0000), Some(0x4400_0000), RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT), 0x4200_0000);
        // 越窗/零值夹回窗内（窗外发页 = 崩，零 = 开不了机；取窗内最近端）。
        assert_eq!(direct_ram_top(Some(0x9000_0000), None, RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT), RAM_TOP);
        assert_eq!(direct_ram_top(Some(0x3000_0000), None, RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT), RAM_BASE);
        // parse_ram_mib：正常档（48/64/512/1024）、超窗夹顶、空白容错、非法/过小拒。
        assert_eq!(parse_ram_mib(b"48\n", RAM_BASE, RAM_TOP), Some(0x4300_0000));
        assert_eq!(parse_ram_mib(b" 64\0", RAM_BASE, RAM_TOP), Some(0x4400_0000));
        assert_eq!(parse_ram_mib(b"512", RAM_BASE, RAM_TOP), Some(0x6000_0000));
        assert_eq!(parse_ram_mib(b"1024", RAM_BASE, RAM_TOP), Some(0x8000_0000));
        assert_eq!(parse_ram_mib(b"2048", RAM_BASE, RAM_TOP), Some(RAM_TOP));
        assert_eq!(parse_ram_mib(b"0", RAM_BASE, RAM_TOP), None);
        assert_eq!(parse_ram_mib(b"15", RAM_BASE, RAM_TOP), None);
        assert_eq!(parse_ram_mib(b"64M", RAM_BASE, RAM_TOP), None);
        assert_eq!(parse_ram_mib(b"", RAM_BASE, RAM_TOP), None);
    }

    #[test]
    fn ram_mib_leading_zeroes_preserve_frame_window() {
        let expected = 0x4400_0000;
        for raw in [
            b"64".as_slice(),
            b"00000064",
            b" \t00000064\0\r\n",
            b"000000000000064\0", // 含末尾 NUL，恰占满内核的 16 字节输入窗。
        ] {
            let fw_top = parse_ram_mib(raw, RAM_BASE, RAM_TOP);
            assert_eq!(fw_top, Some(expected), "raw={raw:?}");
            let top = direct_ram_top(None, fw_top, RAM_BASE, RAM_TOP, RAM_TOP_DEFAULT);
            assert_eq!(top, expected, "无 DTB 时不得误退到 128 MiB");
            assert_eq!((top - RAM_BASE) / PAGE_U64, 16_384);
        }
    }

    #[test]
    fn ram_mib_value_checks_still_apply() {
        assert_eq!(parse_ram_mib(b"00000016", RAM_BASE, RAM_TOP), Some(0x4100_0000));
        assert_eq!(parse_ram_mib(b"0000002048", RAM_BASE, RAM_TOP), Some(RAM_TOP));
        assert_eq!(parse_ram_mib(b"1000000", RAM_BASE, RAM_TOP), Some(RAM_TOP));
        for raw in [
            b" \0\t".as_slice(),
            b"00000015",
            b"0000\x0064", // 内部 NUL 不是补白。
            b"00000x64",
            b"17592186044416",       // MiB 转字节溢出。
            b"17592186044415",       // 字节数可表示，加 RAM_BASE 溢出。
            b"18446744073709551616", // 十进制解码溢出。
        ] {
            assert_eq!(parse_ram_mib(raw, RAM_BASE, RAM_TOP), None, "raw={raw:?}");
        }
    }

    // ---- T5. HAL 锚钉板（漂移即红——改 HAL 常量须同步本测试锚）----

    #[test]
    fn t5_hal_anchor_values() {
        // QEMU virt 1GiB 窗 + 128MiB 模板（arch/aarch64/src/lib.rs 同值）。
        assert_eq!(RAM_BASE, 0x4000_0000);
        assert_eq!(RAM_TOP, 0x8000_0000);
        assert_eq!(RAM_TOP_DEFAULT, 0x4800_0000);
        // EFI_CONVENTIONAL 单源对拍（本模块经 memmap 引用，值域 7）。
        assert_eq!(EFI_CONVENTIONAL, 7);
    }

    // ---- T6. project_raw：kernel 走图臂的迭代投影合同 ----

    #[test]
    fn t6_project_raw_iterator_contract() {
        // 合成图经 memdesc 数组承载（模拟 kernel desc_at 的按索引取件）。
        let table = [
            memdesc(4, 0x4000_0000, 0x600),
            memdesc(7, 0x4060_0000, 0xF200),
            memdesc(7, 0x4100_0000, 0x100),
        ];
        let projs: Vec<DescProj> = DescProj::project_raw(Some(3), |i| {
            let d = &table[i];
            EfiMemdesc { kind: d.kind, _pad: 0, physical_start: d.physical_start, virtual_start: 0, number_of_pages: d.number_of_pages, attribute: 0 }
        }).collect();
        // 逐位对齐 from_memdesc。
        assert_eq!(projs.len(), 3);
        assert_eq!(projs[0], proj(4, 0x4000_0000, 0x600));
        assert_eq!(projs[2], proj(7, 0x4100_0000, 0x100));
        // None（坏图降级路）→ 空迭代：折叠退模板。
        assert_eq!(DescProj::project_raw(None, |i| {
            let d = &table[i];
            EfiMemdesc { kind: d.kind, _pad: 0, physical_start: d.physical_start, virtual_start: 0, number_of_pages: d.number_of_pages, attribute: 0 }
        }).count(), 0);
        // 端到端：kernel 同款装配（map_ok 门 → project_raw → efi_ram_top）。
        let top = efi_ram_top(
            RAM_TOP_DEFAULT,
            DescProj::project_raw(Some(3), |i| {
                let d = &table[i];
                EfiMemdesc { kind: d.kind, _pad: 0, physical_start: d.physical_start, virtual_start: 0, number_of_pages: d.number_of_pages, attribute: 0 }
            }),
            RAM_BASE,
            RAM_TOP,
        );
        assert_eq!(top, 0x4F80_0000);
        let degraded = efi_ram_top(
            RAM_TOP_DEFAULT,
            DescProj::project_raw(None, |i| {
                let d = &table[i];
                EfiMemdesc { kind: d.kind, _pad: 0, physical_start: d.physical_start, virtual_start: 0, number_of_pages: d.number_of_pages, attribute: 0 }
            }),
            RAM_BASE,
            RAM_TOP,
        );
        assert_eq!(degraded, RAM_TOP_DEFAULT, "坏图降级退模板");
    }

    // ---- 2026-12-08 Wave 3 巡检补钉板 ----

    // 敌意图零 panic、终值恒在窗内：模板越窗、全设备图（没有物理证据，不封）、回卷段被
    // 跳过、单段超出 ram_top（封到 ram_top）都要走到。
    #[test]
    fn hostile_maps_fold_to_a_top_inside_the_window() {
        let (win_base, win_top) = (0x4000_0000u64, 0x4000_0000 + (512u64 << 20));
        let mut rng = 0x5EED_0002u64;
        let mut next = move || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };
        for dram_top in [0u64, win_base, win_base + (64 << 20), win_top, u64::MAX] {
            for _ in 0..4000 {
                let n = (next() % 8) as usize;
                let descs: Vec<DescProj> = (0..n)
                    .map(|_| DescProj { kind: (next() >> 32) as u32, physical_start: next(), number_of_pages: next() })
                    .collect();
                let top = efi_ram_top(dram_top, descs, win_base, win_top);
                assert!(win_base <= top && top <= win_top, "dram_top={dram_top:#x} → {top:#x}");
            }
        }
        // 全是设备类（8 / 11 / 12 / 13）：没有物理证据就不封，退回模板
        let devs = [8u32, 11, 12, 13].map(|kind| DescProj { kind, physical_start: 0, number_of_pages: 1 << 30 });
        assert_eq!(efi_ram_top(0, devs, win_base, win_top), win_base);
        assert_eq!(efi_ram_top(win_base + (100 << 20), devs, win_base, win_top), win_base + (100 << 20));
        // 回卷段被跳过，不参与任何折叠
        let wrap = DescProj { kind: EFI_CONVENTIONAL, physical_start: u64::MAX - 4095, number_of_pages: 1 };
        assert_eq!(fold_any_end(&wrap), None);
        assert_eq!(fold_conventional_end(&wrap), None);
        assert_eq!(efi_ram_top(win_base, [wrap], win_base, win_top), win_base);
        // 一条 Conventional 超出 ram_top：封到 ram_top
        let big = DescProj { kind: EFI_CONVENTIONAL, physical_start: 0, number_of_pages: 1 << 30 };
        assert_eq!(efi_ram_top(win_base, [big], win_base, win_top), win_top);
        // 设备类的巨段不推高也不封顶
        let mmio = DescProj { kind: 11, physical_start: 0, number_of_pages: 1 << 30 };
        assert_eq!(efi_ram_top(win_base + (100 << 20), [mmio], win_base, win_top), win_base + (100 << 20));
    }

    // RAM 容量字符串的敌意输入：超长数字串、回卷值、夹着符号的串都返 None、不 panic；
    // 二十位以上的串只有恰好落在 u64 内才可能被解析，随后仍过不了字节换算。
    #[test]
    fn parse_ram_mib_survives_hostile_digit_strings() {
        let (win_base, win_top) = (0x4000_0000u64, 0x8000_0000u64);
        // 全 9 串逐长度过：期望值用 u128 另算一遍（不借被测函数的 checked 链）——
        // 一位的低于 16 MiB；装得下的封到 ram_top；十四位起字节换算或基址相加回卷。
        for digits in 1..=38usize {
            let s = vec![b'9'; digits];
            let mib = 10u128.pow(digits as u32) - 1;
            let bytes = mib << 20;
            let want = if mib < 16 || bytes >= 1 << 64 || win_base as u128 + bytes >= 1 << 64 {
                None
            } else {
                Some(((win_base as u128 + bytes).min(win_top as u128)) as u64)
            };
            assert_eq!(parse_ram_mib(&s, win_base, win_top), want, "{digits} 个 9");
        }
        // 更长的串远超 u128 能表示的范围，更超 u64：一律 None
        for digits in 39..=80usize {
            assert_eq!(parse_ram_mib(&vec![b'9'; digits], win_base, win_top), None, "{digits} 个 9");
        }
        // 三种结局都走到了
        assert_eq!(parse_ram_mib(b"99", win_base, win_top), Some(win_base + (99 << 20)));
        assert_eq!(parse_ram_mib(b"999", win_base, win_top), Some(win_base + (999 << 20)), "窗内原值");
        assert_eq!(parse_ram_mib(b"999999", win_base, win_top), Some(win_top), "超窗封到 ram_top");
        assert_eq!(parse_ram_mib(b"99999999999999", win_base, win_top), None);
        assert_eq!(parse_ram_mib(b"18446744073709551615", win_base, win_top), None, "u64 顶值：字节换算回卷");
        assert_eq!(parse_ram_mib(b"18446744073709551616", win_base, win_top), None, "超 u64 一位");
        assert_eq!(parse_ram_mib(b"17592186044415", win_base, win_top), None, "2^44 − 1 MiB：换算溢出");
        assert_eq!(parse_ram_mib(b"00000000128", win_base, win_top), Some(win_base + (128 << 20)), "前导零");
        assert_eq!(parse_ram_mib(b"\0\0 64 \t\r\n\0", win_base, win_top), Some(win_base + (64 << 20)));
        assert_eq!(parse_ram_mib(b"+64", win_base, win_top), None);
        assert_eq!(parse_ram_mib(b"-64", win_base, win_top), None);
        assert_eq!(parse_ram_mib(b"6 4", win_base, win_top), None, "中间的空白不是数字");
        assert_eq!(parse_ram_mib(b"0x40", win_base, win_top), None);
        assert_eq!(parse_ram_mib(b"", win_base, win_top), None);
        assert_eq!(parse_ram_mib(b"\0", win_base, win_top), None);
        assert_eq!(parse_ram_mib(b"15", win_base, win_top), None, "低于 16 MiB");
        assert_eq!(parse_ram_mib(b"16", win_base, win_top), Some(win_base + (16 << 20)));
    }
}
