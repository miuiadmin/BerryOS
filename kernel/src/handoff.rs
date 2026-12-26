//! BerryHandoff——BerryBoot（引导装载器）→ 内核的交接协议结构（V-0b 刀 3
//! 冻结 v0）。x0 现认 DTB 指针/0；刀 4 起 BerryBoot 跳 entry 时 **x0 =
//! handoff 物理指针**，内核按 `magic` 判别（DTB 魔数 0xD00D_FEED 大端序，
//! 与 HANDOFF_MAGIC 互不碰撞）——QEMU `-kernel` 直加载路径 x0=0 照旧兼容。
//!
//! **双镜像纪律**（同 `docs/系统调用ABI设计-v1.0.md` §8 abi_gen.rs kernel/berry-sys
//! 双面镜像精神）：本结构与 `bootloader/berryboot/app/src/lib.rs` 的
//! `BerryHandoff` 逐字段同步——**改任一侧必须同步另一侧**，两侧各带同一张
//! const assert 偏移表（编译期炸响，漂移无法静默上线）。
//!
//! v0 字段语义（裁决 A/B，2026-10-24）：
//! - 刀 3 填：magic/version/entry/dram_base/dram_top；段装载几何不在结构内
//!   （内核 ELF 自描述，span 由装载器按 PT_LOAD 认领）。
//! - 刀 4 填：memmap_*（GetMemoryMap 快照，EBS 前最后一份）。
//! - 留位零值（裁决 B）：`gop_*` V-6a 起由 BerryBoot 填（banner 期
//!   QueryMode 事实快照——`docs/VM里程碑设计草案-v1.0.md` §4 V-6 fbcon 数据
//!   源，全零 = 无此物）+ `cmdline_*`（留位零值待 V-1d+）。
//!   零值 = 「无此物」：pa=0 且 len=0 双字段共同判定，禁只看 pa。
//!
//! v1 扩面（A1-3b，`docs/容量工程前置-A1设计草案-v1.0.md` §3.2.1）：init 递送从
//! 单 blob（`init_blob_*`）升级**分段描述符数组**——BerryBoot 按目标段
//! （8MiB）逐段 AllocatePages 页钉，绕开「固件给不出大连续段」的地形墙；
//! 描述符数组随 handoff **同页 @128**（32×16B+128B=640B < 4KiB 单页自含，
//! 无第二块分配）。版本语义：version=1 时 `init_blob_*`（@80/@88）置零
//! 不读——分段数组是唯一 init 事实源；version=0 恒旧 112B 形。**双向兼容**：
//! 内核认 version≤当前版（v0 走 `init_blob_*` 原路——旧装载器照跑）；旧内核见
//! 高版 → probe 拒 → ROOTFS absent 降级非炸（fail-safe 由版本门控天然保证）。
//! v2 扩面（V10 预埋，ADR #82 附录一——闸 E 结构冻结/真机烧录前留缝）：
//! 结构尾追加度量/签名槽三字段（`meas_root[32]` @128 + `sig_slot_off/len`
//! @160/@168），128B→176B 头；**预留位不启用**——BerryBoot 恒写全零
//! （meas 全零 = 未度量；sig off/len 双零 = 未占用，零值缺席语义同
//! `gop_*`/`cmdline_*`），v1 无消费者。init 分段数组基址随头迁移
//! @128→@176（32×16B+176B=688B < 4KiB 单页自含）；v1 旧装载器照跑——
//! [`init_segs`] 自相对契约按 version 分派（v1 数组仍认 @128）。
//! boot 协议是仓内版本化面，非 abi.toml 冻结面（不触保留门 C）。
//!
//! **P3 追记（boot 期验签启用——2026-11，不升版轻追记）**：V10 槽消费
//! 面启用最小闭环（`docs/设备侧验签与账本落盘设计-v1.0.md` §1.2/§4.1）：
//! BerryBoot 读镜像侧 `\TRUST-PK`+`\KERNEL.SIG` 验 KERNEL.ELF 签名——
//! 验过填 `meas_root`（SHA-512/256(KERNEL.ELF)）+ `sig_slot_off/len`
//! （指向 KERNEL.SIG 读入缓冲 PA/64B——off 语义 = PA 直递〔memmap_pa
//! 家族纪律，§1.2-1 偏移基立法随闸 E〕）；两件缺席/验败 = 恒全零
//! （QEMU 路降级 loud，真机拒跳语义随闸 E）。内核消费 = `main.rs`
//! VBS 打点行（v10_gate 判定单源 berry-hofface）；四态汇成下游随 P8。
//!
//! **判定律单源（W3-Q15）**：probe 的对齐/窗界/version 门、init_segs 的
//! 同页自相对/段几何门、gop_info 的四非零门已外迁 `berry-hofface`
//! （host 可测钉板——probe_gate/init_segs_gate/gop_gate 表驱动）。
//! 本文件保留：结构体与布局执法表（双镜像纪律）+ 高半直映 raw 解引用
//! 机械（SAFETY 注与 `'static` 生命周期）——「几何怎么判」在 hofface，
//! 「地址怎么解」在此。
#![allow(dead_code)] // V-1a 消费 magic/version；V-1b 消费 memmap_*；V-1c 消费 init_blob_*；V-6a 消费 gop_*；A1-3b 消费 init_segs_*；P3 起 meas_root/sig_slot_* 最小消费（main.rs VBS 打点——BerryBoot 验过才填，全零 = 未度量零扰动）；G0 消费 slot_active/ramoops_*/rng_seed；v4 开机双模式消费 boot_face/fb_flags/fb_hz/loader_log_*/logo_rect/loader_ms（main.rs 取 V4Info 快照）；v4 规划九字段 boot_state/boot_reason/early_uart_*/fdt_paddr/initrd_* 零消费在册（随其刀）；cmdline_* 留位零值待 V-1d+

use berry_hal_aarch64::{RAM_BASE, RAM_TOP};
use berry_hofface::SegRaw;
use berry_mm::va::phys_to_virt;
use core::mem::{offset_of, size_of};

// ---- 协议常量单源 re-export（berry-hofface——W3-Q15 迁移；字面值 host 钉板。
// HANDOFF_VERSION 供外部消费者与本 crate 文档面；本文件
// 内经 berry_hofface:: 全路径消费）----
pub use berry_hofface::{HANDOFF_SIZE, INIT_SEGS_MAX};
#[allow(unused_imports)]
pub use berry_hofface::HANDOFF_VERSION;

/// init 分段描述符（v1 描述符数组元素，随 handoff 同页：v2 @176 / v1 @128）。
/// pa = AllocatePages 出品（4KiB 对齐）；len = 段内实读字节数（≤ 段页容量，
/// 末段可页内截断）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InitSeg {
    pub pa: u64,
    pub len: u64,
}

// W3-Q15：init_segs_gate 泛型面的 kernel 侧实现（trait 本 crate、类型
// 本 crate——孤儿规则放行；零拷贝零转换消费）。
impl SegRaw for InitSeg {
    #[inline]
    fn seg_pa_len(&self) -> (u64, u64) {
        (self.pa, self.len)
    }
}

/// 交接结构（v2 = 176B 头，全 8B 字段 8 对齐；无指针——PA 直递，装载器/
/// 内核各自解址，杜绝跨边界引用生命周期假设——本仓 ABI 通行纪律）。
/// v0 读者按 version 分派只读前 112B；描述符数组 v1 在 @128 / v2 在 @176
/// （随头迁移，按 version 分派），仅 version≥1 读者消费。
#[repr(C)]
pub struct BerryHandoff {
    pub magic: u32,               // @0   "BRYH"
    pub version: u32,             // @4   1
    pub entry: u64,               // @8   内核入口 PA
    pub dram_base: u64,           // @16  装载窗基（QEMU virt = 0x4000_0000）
    pub dram_top: u64,            // @24  装载窗顶（半开；-m 128M = 0x4800_0000）
    pub memmap_pa: u64,           // @32  内存图快照 PA（刀 4 填）
    pub memmap_size: u32,         // @40  字节长（刀 4 填）
    pub memmap_desc_size: u32,    // @44  描述符步长（刀 4 填）
    pub memmap_desc_version: u32, // @48  EFI_MEMORY_DESCRIPTOR 版本（刀 4 填）
    pub _r0: u32,                 // @52  保留零（对齐）
    pub gop_fb_pa: u64,           // @56  帧缓冲 PA（V-6a 起 BerryBoot 填；零=缺席）
    pub gop_width: u32,           // @64  像素宽（V-6a 起 BerryBoot 填）
    pub gop_height: u32,          // @68  像素高（V-6a 起 BerryBoot 填）
    pub gop_stride: u32,          // @72  行字节数（V-6a 起 BerryBoot 填）
    pub gop_format: u32,          // @76  EFI PixelFormat 原值（V-6a 起 BerryBoot 填）
    pub init_blob_pa: u64,        // @80  init blob PA（v0 事实源；v1 置零不读）
    pub init_blob_len: u64,       // @88  init blob 字节长（v0 事实源；v1 置零不读）
    pub cmdline_pa: u64,          // @96  命令行 PA（留位零——裁决 B）
    pub cmdline_len: u64,         // @104 命令行字节长（留位零——裁决 B）
    pub init_segs_pa: u64,        // @112 描述符数组 PA（自相对基址按 version：v2 @176/v1 @128；0=无）
    pub init_segs_count: u32,     // @120 段数（v1；0=无 INITRD；1..=32 合法）
    pub _r1: u32,                 // @124 保留零（对齐）
    pub meas_root: [u8; 32],      // @128 度量根留位（V10 预埋，ADR #82 附录一；全零 = 未度量）
    pub sig_slot_off: u64,        // @160 签名槽偏移留位（V10 预埋，同上；零 = 未占用，off/len 同判）
    pub sig_slot_len: u64,        // @168 签名槽长度留位（V10 预埋，同上；零 = 未占用）
    pub slot_active: u32,         // @176 G0 刀 3：选中槽（0=A/1=B；0xFFFFFFFF=旧单槽）
    pub _r2: u32,                 // @180 保留零
    pub ramoops_pa: u64,          // @184 Ramoops 持久区 PA（0=未保留）
    pub ramoops_len: u64,         // @192 Ramoops 区长（0=未保留）
    pub rng_seed: [u8; 32],       // @200 硬件随机种子（全零=未采集）
    // ---- v4（开机双模式 2026-11-30）：bootloader/design.md §3.4 规划九字段
    //      原位落 @232..312（BerryBoot 现阶段能填的只有 early_uart_*，其余
    //      置零；内核暂不消费）----
    pub boot_state: u32,          // @232 验证态（0 未汇成/1 verified/2 self-signed/3 unverified/4 failed）
    pub boot_reason: u32,         // @236 启动原因（0 冷上电…0xFFFFFFFF 未知）
    pub early_uart_paddr: u64,    // @240 早期串口寄存器基（0=无）
    pub early_uart_baud: u32,     // @248 波特率
    pub early_uart_type: u32,     // @252 0 禁用/1 16550/2 PL011
    pub fdt_paddr: u64,           // @256 设备树 Blob PA（0=无）
    pub initrd_meas_root: [u8; 32], // @264 initrd 度量根（全零=未度量）
    pub initrd_sig_off: u64,      // @296 initrd 签名缓冲 PA（与 len 同判，双零=未占用）
    pub initrd_sig_len: u64,      // @304 initrd 签名缓冲字节长
    // ---- v4 本刀七字段 @312..384（契约 2026-11-30 §4）----
    pub boot_face: u32,           // @312 0 splash/1 verbose/2 headless/3+ 按 0
    pub fb_flags: u32,            // @316 bit0 logo_drawn/bit1 fb_owned/bit2 fb_is_blt_only
    pub fb_hz: u32,               // @320 刷新率
    pub loader_log_len: u32,      // @324 装载器日志字节数（帽 2048）
    pub loader_log_pa: u64,       // @328 装载器日志页 PA（整页、EfiLoaderData）
    pub logo_rect: [u32; 4],      // @336 wordmark 包围盒 x、y、w、h（像素）
    pub loader_ms: [u32; 6],      // @352 五段终点相对 efi_main 入口毫秒数（[5] 保留零）
    pub _r4: u64,                 // @376 negotiated KBD1 capability; otherwise reserved zero
}

impl BerryHandoff {
    /// Runtime FDT physical address carried by v4+ handoff frames.  Stage 1
    /// still treats the non-QEMU Image x0 value as the topology authority; this
    /// accessor only makes the later handoff/DTB VMO bridge explicit and does
    /// not turn a static board DTS into runtime evidence.
    pub fn runtime_fdt_pa(&self) -> Option<usize> {
        if self.version < 4 || self.fdt_paddr == 0 || self.fdt_paddr & 0x3 != 0 {
            None
        } else {
            Some(self.fdt_paddr as usize)
        }
    }
}

/// 布局执法表（与 berryboot 侧逐行相同——两侧同表，任一侧漂移编译期炸响）。
const _: () = {
    assert!(size_of::<BerryHandoff>() == 384);
    assert!(size_of::<InitSeg>() == 16);
    assert!(offset_of!(InitSeg, pa) == 0);
    assert!(offset_of!(InitSeg, len) == 8);
    assert!(offset_of!(BerryHandoff, magic) == 0);
    assert!(offset_of!(BerryHandoff, version) == 4);
    assert!(offset_of!(BerryHandoff, entry) == 8);
    assert!(offset_of!(BerryHandoff, dram_base) == 16);
    assert!(offset_of!(BerryHandoff, dram_top) == 24);
    assert!(offset_of!(BerryHandoff, memmap_pa) == 32);
    assert!(offset_of!(BerryHandoff, memmap_size) == 40);
    assert!(offset_of!(BerryHandoff, memmap_desc_size) == 44);
    assert!(offset_of!(BerryHandoff, memmap_desc_version) == 48);
    assert!(offset_of!(BerryHandoff, _r0) == 52);
    assert!(offset_of!(BerryHandoff, gop_fb_pa) == 56);
    assert!(offset_of!(BerryHandoff, gop_width) == 64);
    assert!(offset_of!(BerryHandoff, gop_height) == 68);
    assert!(offset_of!(BerryHandoff, gop_stride) == 72);
    assert!(offset_of!(BerryHandoff, gop_format) == 76);
    assert!(offset_of!(BerryHandoff, init_blob_pa) == 80);
    assert!(offset_of!(BerryHandoff, init_blob_len) == 88);
    assert!(offset_of!(BerryHandoff, cmdline_pa) == 96);
    assert!(offset_of!(BerryHandoff, cmdline_len) == 104);
    assert!(offset_of!(BerryHandoff, init_segs_pa) == 112);
    assert!(offset_of!(BerryHandoff, init_segs_count) == 120);
    assert!(offset_of!(BerryHandoff, _r1) == 124);
    assert!(offset_of!(BerryHandoff, meas_root) == 128);
    assert!(offset_of!(BerryHandoff, sig_slot_off) == 160);
    assert!(offset_of!(BerryHandoff, sig_slot_len) == 168);
    assert!(offset_of!(BerryHandoff, slot_active) == 176);
    assert!(offset_of!(BerryHandoff, ramoops_pa) == 184);
    assert!(offset_of!(BerryHandoff, ramoops_len) == 192);
    assert!(offset_of!(BerryHandoff, rng_seed) == 200);
    // v4：与 berry-hofface 偏移表（OFF_*）逐行同值——三面同表。
    assert!(offset_of!(BerryHandoff, boot_state) == berry_hofface::OFF_BOOT_STATE);
    assert!(offset_of!(BerryHandoff, boot_reason) == berry_hofface::OFF_BOOT_REASON);
    assert!(offset_of!(BerryHandoff, early_uart_paddr) == berry_hofface::OFF_EARLY_UART_PADDR);
    assert!(offset_of!(BerryHandoff, early_uart_baud) == berry_hofface::OFF_EARLY_UART_BAUD);
    assert!(offset_of!(BerryHandoff, early_uart_type) == berry_hofface::OFF_EARLY_UART_TYPE);
    assert!(offset_of!(BerryHandoff, fdt_paddr) == berry_hofface::OFF_FDT_PADDR);
    assert!(offset_of!(BerryHandoff, initrd_meas_root) == berry_hofface::OFF_INITRD_MEAS_ROOT);
    assert!(offset_of!(BerryHandoff, initrd_sig_off) == berry_hofface::OFF_INITRD_SIG_OFF);
    assert!(offset_of!(BerryHandoff, initrd_sig_len) == berry_hofface::OFF_INITRD_SIG_LEN);
    assert!(offset_of!(BerryHandoff, boot_face) == berry_hofface::OFF_BOOT_FACE);
    assert!(offset_of!(BerryHandoff, fb_flags) == berry_hofface::OFF_FB_FLAGS);
    assert!(offset_of!(BerryHandoff, fb_hz) == berry_hofface::OFF_FB_HZ);
    assert!(offset_of!(BerryHandoff, loader_log_len) == berry_hofface::OFF_LOADER_LOG_LEN);
    assert!(offset_of!(BerryHandoff, loader_log_pa) == berry_hofface::OFF_LOADER_LOG_PA);
    assert!(offset_of!(BerryHandoff, logo_rect) == berry_hofface::OFF_LOGO_RECT);
    assert!(offset_of!(BerryHandoff, loader_ms) == berry_hofface::OFF_LOADER_MS);
    assert!(offset_of!(BerryHandoff, _r4) == berry_hofface::OFF_R4);
    assert!(offset_of!(BerryHandoff, _r4) + size_of::<u64>() == 384);
    // W3-Q15：布局与 hofface 协议常量互检（尺寸单源不漂移）。
    assert!(HANDOFF_SIZE == 384);
    assert!(INIT_SEGS_MAX == 32);
    assert!(berry_hofface::SEGS_BASE_OFF_V4 == 384);
};

/// 版本门注记（契约 §4）：内核 ELF 带一条 `PT_NOTE`——节 `.note.berry.handoff`，
/// 名 `BERRY`、类型 4、描述里一个 u32 = [`HANDOFF_VERSION`]。BerryBoot 在
/// `load_kernel` 解 ELF 时读这条注：读到且不小于 4 才写 v4 并做第 0 帧交接；
/// 读不到（老内核）写 v3 走今天的路。`#[used]` 防编译器丢弃；链接脚本
/// `tools/linker-aarch64.ld` 给本节单列一条 `.note.berry.handoff`（`KEEP`，排在
/// `/DISCARD/` 之前），随 `.rodata` 同段只读装入，lld 据此生成 `PT_NOTE`；装载器
/// 侧另有读节头的回退。
///
/// ELF note 布局（小端）：namesz=5、descsz=4、type=4、name `BERRY\0`（补齐到
/// 8 字节）、desc = HANDOFF_VERSION。六个 u32 = 24 字节。
#[used]
#[link_section = ".note.berry.handoff"]
static HANDOFF_NOTE: [u32; 6] = [
    5,
    4,
    4,
    u32::from_le_bytes(*b"BERR"),
    u32::from_le_bytes(*b"Y\0\0\0"),
    HANDOFF_VERSION,
];

/// v4 opt-in: permit the loader to use the last reserved word only for the
/// KBD1 layout. Old firmware leaves it zero; no version or segment offset moves.
#[used]
#[link_section = ".note.berry.handoff"]
static KEYBOARD_NOTE: [u32; 6] = [
    5, 4, u32::from_le_bytes(*b"KBD1"),
    u32::from_le_bytes(*b"BERR"), u32::from_le_bytes(*b"Y\0\0\0"), 1,
];

#[used]
#[link_section = ".note.berry.handoff"]
static HIGH_MMIO_NOTE: [u32; 6] = [
    5, 4, u32::from_le_bytes(*b"HIV3"),
    u32::from_le_bytes(*b"BERR"), u32::from_le_bytes(*b"Y\0\0\0"), 1,
];

/// V-1a：入口 x0 分流判别——EFI 路首参 = handoff PA（BerryBoot `br entry`），
/// QEMU `-kernel` 路首参 = DTB PA/0。界检 [RAM_BASE, RAM_TOP) + 高半直映读
/// magic/version；未中 → `None`（DTB/fw_cfg 原路零扰动）。DTB 魔数
/// 0xD00D_FEED（BE）与 HANDOFF_MAGIC 互不碰撞——按 BRYH 认领不会误吞 DTB；
/// 版本不识别（>v4）同样 `None`：handoff 不消费、fail-safe 降级既有路
/// （V10 起 v2 在册，A1-3b 起 v1 在册，G0 起 v3 在册，开机双模式起 v4 在册；
/// 更旧内核见高版同样不认领——双向兼容的版本门控）。
///
/// 返回引用按 boot 期静态处理：handoff 页由 BerryBoot AllocatePages 认领
/// （EFI 图内非 Conventional——V-1b reserve 后内核不再分配它），boot 后只读。
///
/// 已知暴露（在案）：这里的界是 HAL `RAM_TOP`（1GiB 最大窗），不是实际 RAM 顶——
/// 本函数是入口 x0 的首个读者、先于 `mm::init`，拿不到帧窗顶。x0 落在实际 DRAM
/// 之外的最大窗里时盲读是外部中止而非 `None`；BerryBoot 递送的 x0 恒在实际 RAM
/// 内（且上限夹在 `DRAM_WINDOW_MAX`），`-kernel` 路 x0 恒 0。
/// `dtb::boot_slice` 在 `mm::init` 之后调用，界已是帧窗顶。
pub fn probe(x0: usize) -> Option<&'static BerryHandoff> {
    // 判定律单源 berry-hofface（W3-Q15——对齐 + 176B 界检 + magic/version
    // 门 host 钉板）。判序 = 旧实现：界检前置（probe_bounds_ok）**先于**
    // raw 解引用——窗外/未对齐 x0 不读未映射内存即返 None。
    if !berry_hofface::probe_bounds_ok(x0 as u64, RAM_BASE as u64, RAM_TOP as u64) {
        return None;
    }
    // SAFETY: 界检已过（bounds 门 checked 防回卷 + [RAM_BASE, RAM_TOP) 窗）
    // + set_kernel_va_base 已注入（rust_main 首行先于本函数）——高半直映
    // L2 全覆盖 RAM 窗，384B 读必落已映射块（handoff 页是 AllocatePages 整页）；boot 单线程、此后只读
    // （BerryBoot 写完才 br entry，无并发写者）。
    let h = unsafe { &*(phys_to_virt(x0) as *const BerryHandoff) };
    if berry_hofface::probe_gate(
        x0 as u64,
        h.magic,
        h.version,
        RAM_BASE as u64,
        RAM_TOP as u64,
    ) {
        Some(h)
    } else {
        None
    }
}

/// v1 init 分段视图（A1-3b）：结构校验后返回描述符数组切片。校验件：
/// - `hpa` = handoff 页基（调用方入口 x0）——`init_segs_pa` 必须恰为
///   `hpa + 176`（v2 头；v1 装载器 = `hpa + 128`——按 version 分派，
///   描述符数组随 handoff 同页的自相对契约，§3.2.1）；
/// - count 0..=[`INIT_SEGS_MAX`]（0 = 无 INITRD，返回空切片——调用方按
///   源缺席回落；越顶 = 递送面违约）；
/// - 每段：pa 4KiB 对齐（AllocatePages 出品）+ len>0 + 段区落
///   [RAM_BASE, RAM_TOP)（checked 防回卷）。
/// 任一不过 → `None`（调用方整源降级为「无 rootfs」存活，boot 期无 panic
/// 纪律）。Σlen 总量帽不在本面（消费侧 [`berry_rootface::TOTAL_MAX`] 口径）。
/// boot 期只读面——与 `probe` 同一生命周期（BerryBoot 写完才 br entry）。
pub fn init_segs<'a>(h: &'a BerryHandoff, hpa: usize) -> Option<&'a [InitSeg]> {
    // 判定律单源 berry-hofface::init_segs_gate（W3-Q15——count 帽/同页
    // 自相对按 version 分派/段几何 host 钉板）；本壳只做切片解引用。
    let count = h.init_segs_count;
    if count == 0 {
        // 快路免解引用：空段缺席语义在 gate 内（pa 须为零），此处先判
        // count 再走 gate——与旧实现判序一致（零 count 不读 init_segs_pa
        // 所指内存）。
        return if h.init_segs_pa == 0 {
            Some(&[])
        } else {
            None
        };
    }
    let n = count as usize;
    if n > INIT_SEGS_MAX {
        return None;
    }
    // 同页自相对基址（gate 内 expect 比对）：按 version 分派 v4 @384/v3
    // @232/v2 @176/v1 @128——描述符数组随 handoff 同页（单页自含），基址即
    // 头后（分派单源 berry_hofface::segs_base_off）。
    let base_off: u64 = berry_hofface::segs_base_off(h.version);
    let base_pa = (hpa as u64).checked_add(base_off)?;
    if h.init_segs_pa != base_pa {
        return None;
    }
    // SAFETY: 同页自相对已验（init_segs_pa = hpa + base_off 落 handoff
    // 页内，probe 已界检该页在 [RAM_BASE, RAM_TOP)）——高半直映 L2 全
    // 覆盖 RAM 窗，from_raw_parts 必落已映射块；boot 单线程、boot 后只读
    // （与 probe 同一生命周期）。
    let base = phys_to_virt(h.init_segs_pa as usize) as *const InitSeg;
    let segs = unsafe { core::slice::from_raw_parts(base, n) };
    // 段几何门（含切片长度一致自检）：违约 → None（整源降级存活）。
    berry_hofface::init_segs_gate(
        h.version,
        hpa as u64,
        h.init_segs_pa,
        count,
        segs,
        RAM_BASE as u64,
        RAM_TOP as u64,
    )?;
    Some(segs)
}

/// V-6a：GOP 携面消费视图——BerryBoot banner 期 QueryMode 事实
/// （handoff @56..@76，fbcon 数据源）。界检四件：fb/几何/stride 非零 +
/// fmt≤2（0=RGBx 1=BGRx 2=BitMask——3 BltOnly 无线性帧缓冲，装载器已
/// 按缺席递送，此处双保险）。`None` = 无可用线性帧缓冲（无显示设备
/// EFI 路 / QEMU `-kernel` 路恒缺席）——消费面零扰动。
pub struct GopInfo {
    pub fb_pa: u64,  // 线性帧缓冲物理基
    pub width: u32,  // HorizontalResolution
    pub height: u32, // VerticalResolution
    pub stride: u32, // 行字节数（PixelsPerScanLine × 4）
    pub format: u32, // EFI PixelFormat 原值
}

/// GOP 事实提取（含界检）。boot 期只读面——与 `probe` 同一生命周期
/// （handoff 页 BerryBoot 写完才 `br entry`，无并发写者）。
pub fn gop_info(h: &BerryHandoff) -> Option<GopInfo> {
    // 判定律单源 berry-hofface::gop_gate（W3-Q15——四非零 + fmt≤2 门
    // host 钉板）。
    if !berry_hofface::gop_gate(
        h.gop_fb_pa,
        h.gop_width,
        h.gop_height,
        h.gop_stride,
        h.gop_format,
    ) {
        return None;
    }
    Some(GopInfo {
        fb_pa: h.gop_fb_pa,
        width: h.gop_width,
        height: h.gop_height,
        stride: h.gop_stride,
        format: h.gop_format,
    })
}

/// v4 开机双模式携面（契约 2026-11-30 §4）——`main.rs` 在 `mm::init` 把
/// handoff move 走之前取走的快照（`gop_saved`/`efi_boot` 同款先例）。
///
/// 降级律（读不到、认不出一律当今天的行为，不 panic）：`version < 4` 的
/// 老交接帧整面缺席——`boot_face` 回 0、旗全清、`fb_hz = 0`（调用方按
/// 「未递」取 display 键或 60）、`logo_drawn = false`（调用方整屏清黑一次，
/// 与今天 `splash::init` 的清屏等价）、日志与计时全零。`boot_face` 值 3
/// 及以上按 0 归一（[`berry_hofface::boot_face_norm`]）。装载器日志页经
/// [`berry_hofface::loader_log_gate`]：pa 须 4KiB 对齐非零、len 非零且 ≤ 帽、
/// 区间落 [RAM_BASE, RAM_TOP)——任一不过整面当零（页不读）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct V4Info {
    /// 开机模式（已归一：0 splash / 1 verbose / 2 headless）。
    pub boot_face: u32,
    /// 第 0 帧已在 `gop_*` 指的缓冲里（`fb_flags.bit0`）。
    pub logo_drawn: bool,
    /// 缓冲由 BerryBoot 分配、几何即目标几何、ramfb 已编程——内核不得另取
    /// 块、不得重编程（`fb_flags.bit1`）。
    pub fb_owned: bool,
    /// 可见面是 BltOnly GOP（`fb_flags.bit2`）。
    pub fb_is_blt_only: bool,
    /// 刷新率（0 = 未递，调用方取 display 键或 60）。
    pub fb_hz: u32,
    /// 装载器日志 `(pa, len)`——门不过或未递即 `None`。
    pub loader_log: Option<(u64, u32)>,
    /// wordmark 包围盒 x、y、w、h（像素；全零 = 未递）。
    pub logo_rect: [u32; 4],
    /// 五段终点相对 `efi_main` 入口的毫秒数（[5] 保留）——全零 = 读不到频率。
    pub loader_ms: [u32; 6],
}

impl V4Info {
    /// 全缺席形（version < 4 老交接帧、`-kernel` 路）。
    pub const ABSENT: V4Info = V4Info {
        boot_face: berry_hofface::BOOT_FACE_SPLASH,
        logo_drawn: false,
        fb_owned: false,
        fb_is_blt_only: false,
        fb_hz: 0,
        loader_log: None,
        logo_rect: [0; 4],
        loader_ms: [0; 6],
    };
}

/// v4 携面提取（含版本门与日志页门）。boot 期只读面——与 `probe` 同一
/// 生命周期（handoff 页 BerryBoot 写完才 `br entry`，无并发写者）。
pub fn v4_info(h: &BerryHandoff) -> V4Info {
    if h.version < 4 {
        return V4Info::ABSENT;
    }
    let flags = h.fb_flags;
    V4Info {
        boot_face: berry_hofface::boot_face_norm(h.boot_face),
        logo_drawn: flags & berry_hofface::FB_FLAG_LOGO_DRAWN != 0,
        fb_owned: flags & berry_hofface::FB_FLAG_FB_OWNED != 0,
        fb_is_blt_only: flags & berry_hofface::FB_FLAG_FB_IS_BLT_ONLY != 0,
        fb_hz: h.fb_hz,
        loader_log: berry_hofface::loader_log_gate(
            h.loader_log_pa,
            h.loader_log_len,
            berry_hofface::LOADER_LOG_CAP,
            RAM_BASE as u64,
            RAM_TOP as u64,
        ),
        logo_rect: h.logo_rect,
        loader_ms: h.loader_ms,
    }
}
