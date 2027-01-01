//! berryboot——BerryOS 引导应用（V-0b 刀 4：终段——`mmap: n=<N> ok` 第 8
//! 段 + GetMemoryMap/ExitBootServices + EBS 后直写 PL011 `BERRYBOOT ok` +
//! DAIF/dcache/SCTLR 整备跳 entry；刀 3 段装载、刀 2 引导视图解析、刀 1
//! KERNEL.ELF 整档读入、V-0a 的 SFS 开卷读原样保留）。
//!
//! 形态：`crate-type=staticlib` → rust-lld 静态全链接（berryboot.ld 单 .img
//! @0x1000 + --image-base 0 + --emit-relocs）→ tools/elf2pe 转 PE32+
//! （AArch64 EFI application）→ mkfat --put 造 \EFI\BOOT\BOOTAA64.EFI 引导盘
//! → QEMU AAVMF 可移介质默认路径自动拉起。
//!
//! 刀 2 面：横幅三行——骨架行（刀 1）+ `fw:` 固件厂商/修订行（SystemTable
//! 直读，UCS-2 → ASCII 有损）+ `gop:` 模式信息行（BootServices
//! LocateProtocol(GOP) → QueryMode 当前模式——裁决 C：只信息行不画像素）。
//! 刀 3 面：行 4 `fs:` HELLO.TXT 对拍（LoadedImage(image handle) →
//! DeviceHandle → SFS → OpenVolume → 根 Open(READ) → Read → 与内嵌基准
//! 逐字节对拍）。
//! V-0b 刀 1 面：行 5 `kfile:` KERNEL.ELF 整档读入——根句柄 Open →
//! GetInfo(EFI_FILE_INFO) 探 file_size → AllocatePool(EfiLoaderData) 按长
//! 整档缓冲 → 循环 Read 收齐（got == file_size）→ 打段行；缓冲不 FreePool
//! （刀 2/刀 3 就地消费）。
//! V-0b 刀 2 面：行 6 `elf:` 引导视图解析——kfile 缓冲就地借用（零拷贝），
//! berry-loader `boot_parse`（p_paddr 口径——引导链按 paddr 落内存，VMA
//! 高半只是链接视图）出段数 + 入口；DRAM 窗 = QEMU virt `-m 128M`。
//! V-0b 刀 3 面：行 7 `load:` 段装载——`span()` 整窗一次
//! AllocatePages(AllocateAddress) 认领（缝隙一并拿下，防段共享页撞）→
//! 全窗清零（.bss + 缝隙确定性，对齐 QEMU `-kernel` 直加载零 RAM 起步）→
//! 逐段 copy filesz → 回读逐字节对拍（标记 = 状态谓词）→ handoff 页填
//! v1（裁决 A/B：memmap 刀 4 填；gop_* V-6a 起填——banner 期 QueryMode
//! 事实快照随行递送；cmdline 留位零值；init 分段数组 A1-3b 起填）。
//! V-0b 刀 4 面：watchdog 归零 + 内存图取回（GetMemoryMap + 扩容重试帽
//! 两轮）→ handoff memmap_* 四字段落值 → EBS 重试协议（**key 有效期 =
//! 取图到 EBS 之间零 boot service 调用**；被拒即 key 过期 → 重取图再
//! 试，帽三轮）→ **EBS 过后固件服务全死**：`mmap: n=<N> ok` 与
//! `BERRYBOOT ok` 均直写 PL011 MMIO（ConOut 已死——标记语义 = 「含 EBS
//! 的全链真过」状态谓词）→ DAIF 全屏蔽 + dcache 清刷（真机面；TCG 无
//! 实缓存 = no-op）+ SCTLR_EL1 清 M/A/C/I（对齐内核 boot asm 为 QEMU
//! `-kernel` 复位态写的入场假设）+
//! ic/tlbi 全失效 → `br entry`，x0 = handoff PA、x1..x3 = 0——内核零改动
//! 收编（x19 抢救 x0 → BRYH 魔数不中 DTB 探测 → fw_cfg 降级路 → 裸相
//! 23 标记）。CurrentEL ≠ EL1 拒跳（AAVMF virt 默认 EL1；EL2 入场语境的
//! sctlr 整备不成立——诚实拒绝优于错态跳转）。
//! V-1c/A1-3b 面：行 5b `init:` INITRD.BIN **分段读入**（8MiB 目标段
//! alloc 失败折半重试）→ 每段 AllocatePages(EfiLoaderData) 页钉——
//! **先于终段 GetMemoryMap**（页进图成非 Conventional，内核 V-1b pass2
//! reserve 自动保）→ 段描述符数组透传 load_kernel 填 handoff v1
//! （init_segs_* @112/@120 + 同页数组（V10 头扩后基址 @176），A1-3b 起消费）+ 终段
//! dcache 刷集逐段入刷（CPU 拷贝脏线防线）。盘上缺席打
//! `init: absent` 续行——内核降级 ROOTFS absent，非致命。
//! P3/V10 面：行 5c `sig:`（kfile 后）boot 期验签——读镜像侧锚两件
//!（\TRUSTPK 32B + \KERNEL.SIG 64B）→ ed25519 verify（KERNEL.ELF 全
//! 字节）→ 验过填 V10 槽（meas_root=SHA-512/256 + sig_slot_off/len=签名
//! 缓冲 PA/64，设计 = docs/设备侧验签与账本落盘设计-v1.0.md §1.2/§4.1
//! ——详「V10 boot 期验签携面」段注）；两件全缺 = 零行零扰动（默认无签
//! 镜像），验败/半装 = loud 降级（QEMU 占位语义，真机拒跳随闸 E）。
//!
//! 开机双模式刀（契约 `ev/CONTRACT.md` §2 到 §4、§8；任务书 B1 到 B12）：
//! - B1 `Timeout` 归零（固件启动管理器的等待时长，自愈持久存储与真机）；
//! - B2 到 B4 读启动配置（fw_cfg `opt/berry/display`/`bootmode`，缺席读各卷根
//!   `BOOT.JSN`）、定几何、GOP 普查（BltOnly 可见面 / 线性帧缓冲）；
//! - B5 到 B7 自取目标几何的第 0 帧缓冲（`AllocateMaxAddress(DRAM_TOP)`，内核
//!   映射窗内）、画第 0 帧（`berry-bootprogress::Renderer`，胶囊为空——装载器
//!   不以字节计数推条）、固件可见面清黑（EBS 前、最后一行信息之后）；
//! - B8 装载器日志页（每行 LF 追加、帽 2048）；
//! - B9 交接帧 v4（384 B 头：§3.4 规划九字段原位落 + 本刀七字段；版本门 =
//!   内核 ELF 的 `PT_NOTE` 名 `BERRY` 类型 4，读到且 ≥ 4 才写 v4，否则写 v3
//!   走今天的路，串口行与今天逐字节相同）；
//! - B10 EBS 后、缓存关后：先 virtio-gpu 复起扫描输出（把固件复位留下的占位图
//!   压到几毫秒；`scanout.rs`，失败全是跳过），再 ramfb 编程到第 0 帧缓冲
//!   （fw_cfg DMA）；离开时不复位设备，显示服务续用（`berry-virtio` 的
//!   `ST_LIVE` 与 `LIVE_CTRL_PUBLISHED`）；
//! - B11 清刷集加第 0 帧缓冲与日志页；B12 verbose 形自证行 `frame0:`。
//! 新状态全在栈与 `AllocatePages` 的内存里（本仓 EFI 镜像 `.data` 全局异常的
//! 纪律——甲 16）；读不到、认不出、做不了的输入一律降级成今天的行为。
//!
//! 纪律：引导链零 panic（panic handler = 死循环）；一切协议调用失败打
//! **状态码诊断行**（机器可读缺席报告——AI 测试友好：`locate fail r=0x…e`
//! = EFI_NOT_FOUND 即「此固件配置无 GOP 实例」），不炸链；横幅首行本身
//! 即「镜像被执行」的阳证。
#![cfg_attr(not(test), no_std)]

mod bootcfg;
mod efi_ext;
mod frame0;
mod fwcfg_mmio;
mod memmap_buffer;
mod platform;
mod scanout;

use bootcfg::{
    boot_jsn_key, parse_bootmode, parse_display, ticks_to_ms, LoaderClock, LoaderLog, LoaderMarks, BOOT_FACE_SPLASH,
    BOOT_FACE_VERBOSE, BOOT_FACE_HEADLESS, LOADER_MS_N, MS_DISPLAY, MS_FRAME0, MS_INITRD, MS_KERNEL, MS_LOAD,
};
use frame0::{slice_mut, Frame0, GopSurvey};

use berry_efi::{
    file_info_file_size, fmt_u32_dec, fmt_u64_hex, utf16_encode, utf16_to_ascii,
    EfiFileProtocol, EfiGraphicsOutputModeInfo, EfiGraphicsOutputProtocol,
    EfiLoadedImageProtocol, EfiMemoryDescriptor, EfiSimpleFileSystemProtocol,
    EfiStatus, EfiSystemTable, EFI_ALLOCATE_ADDRESS,
    EFI_BOOT_SERVICES_SIGNATURE, EFI_FILE_INFO_GUID,
    EFI_FILE_MODE_CREATE, EFI_FILE_MODE_READ, EFI_FILE_MODE_WRITE,
    EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID,
    EFI_LOADED_IMAGE_PROTOCOL_GUID, EFI_LOADER_DATA, EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID,
    EFI_SUCCESS, EFI_SYSTEM_TABLE_SIGNATURE, EFI_DTB_TABLE_GUID, EfiConfigurationTable,
};
use core::ffi::c_void;
use core::mem::{offset_of, size_of};

#[cfg(not(test))]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

/// 刀 3 基准：HELLO.TXT 的期望字节（与仓库 fixture `../hello.txt` 单源
/// 对拍——host 测试 hello_fixture_consensus 钉同步）。
const EXPECTED_HELLO: &[u8] = b"BERRYBOOT HELLO FIXTURE v0a\n";

/// V-0b 刀 2 + 2026-12-03 动态内存：内核高半直映窗 `[DRAM_BASE, DRAM_WINDOW_MAX)`
/// = 1GiB（与 HAL `RAM_TOP` 同值）；`DRAM_TOP` 仅作读不到内存图时的 128MiB 兜底，
/// 正常启动由 `final_boot` 按 UEFI `GetMemoryMap` 实探写进 `handoff.dram_top`。
const DRAM_BASE: u64 = 0x4000_0000;
const DRAM_TOP: u64 = 0x4800_0000;
const DRAM_WINDOW_MAX: u64 = 0x8000_0000;

/// 从 `GetMemoryMap` 原始缓冲按固件步长读第 `i` 条描述符的三个消费字段。
///
/// # Safety
/// 调用方须保证第 `i` 条描述符的 `kind`、`physical_start`、`number_of_pages`
/// 都在同一可读缓冲内且已初始化；步长不要求按 8 字节对齐。
#[inline]
unsafe fn memdesc_tuple_at(base: *const u8, stride: usize, i: usize) -> (u32, u64, u64) {
    let p = base.add(i * stride).cast::<EfiMemoryDescriptor>();
    // SAFETY: 只读协议已定义的三个字段；不构造固件内存引用，也不读填充。
    unsafe {
        (
            (&raw const (*p).kind).read_unaligned(),
            (&raw const (*p).physical_start).read_unaligned(),
            (&raw const (*p).number_of_pages).read_unaligned(),
        )
    }
}

/// 把同一份已校验的快照写入交接结构，并据它折叠物理 RAM 顶。
///
/// # Safety
/// `h` 须是可写的交接帧，`map` 必须来自对此 `buf` 的最后一次成功取图。
unsafe fn publish_memmap(
    h: *mut BerryHandoff,
    buf: &memmap_buffer::Buffer,
    map: &memmap_buffer::Snapshot,
) {
    (*h).memmap_pa = buf.pa();
    (*h).memmap_size = map.size;
    (*h).memmap_desc_size = map.stride;
    (*h).memmap_desc_version = map.version;
    let dsize = map.stride as usize;
    let n = map.size as usize / dsize;
    let base = buf.pa() as *const u8;
    (*h).dram_top = bootcfg::probe_dram_top_from_map(
        (0..n).map(|i| unsafe { memdesc_tuple_at(base, dsize, i) }),
        DRAM_BASE,
        DRAM_WINDOW_MAX,
        DRAM_TOP,
    );
}

fn print_memmap_error(line: &mut Line<128>, phase: &str, err: memmap_buffer::Error) {
    use memmap_buffer::Error;
    line.push_str("mmap: ");
    line.push_str(phase);
    let (stage, status) = match err {
        Error::Allocate(s) => ("alloc", s),
        Error::Free(s) => ("free", s),
        Error::Get(s) => ("get", s),
        Error::TooSmall(_) => ("get", berry_efi::EFI_BUFFER_TOO_SMALL),
        Error::InvalidLayout => {
            line.push_str("invalid buffer or descriptor geometry");
            return;
        }
    };
    line.push_str(stage);
    line.push_str(" r=0x");
    let mut t = [0u8; 16];
    line.push(fmt_u64_hex(status as u64, &mut t));
}

/// 引导链诊断行用的错误短名（`berry_loader::LoadError` → ASCII，机器可读
/// 缺席报告；无 Display——库本体 no_std，短名面由消费端给）。
fn boot_err_name(e: berry_loader::LoadError) -> &'static str {
    use berry_loader::LoadError;
    match e {
        LoadError::Truncated => "trunc",
        LoadError::BadMagic => "magic",
        LoadError::BadField => "field",
        LoadError::NotSupported => "nsup",
        LoadError::BadSegment => "seg",
    }
}

// ==================== BerryHandoff v2（V-0b 刀 3 冻结 v0；A1-3b 扩 v1；V10 尾追加扩 v2——ADR #82 附录一） ====================
//
// **双镜像纪律**（同 kernel/src/handoff.rs——两侧逐字段同步 + 同一张 const
// assert 偏移表，任一侧漂移 = 编译期炸响；abi_gen.rs 双面镜像同精神）。
// 本侧 = 生产端（装载器填写），内核侧 = 消费端（刀 4 起 x19 抢救 → 判
// magic）。字段语义见内核侧头注（单一详注，此处不重复）。

/// 魔数：LE u32 读出 = ASCII "BRYH"。
pub const HANDOFF_MAGIC: u32 = 0x4252_5948;
/// 协议版本：v4 = 4（开机双模式：§3.4 规划九字段原位落 @232..312 + 本刀七
/// 字段 @312..384，契约 §4）；v3 = 3（G0 刀 3 槽位三面，头 232 B）；v2 = 2
/// （V10 尾追加度量/签名槽留位——ADR #82 附录一，全零 = 未度量/未占用）；v1 = 1
/// （A1-3b init 分段递送）；v0 = 0 冻结于 V-0b 刀 3（扩字段 = bump version，
/// 内核认 ≤ 当前版）。**写出版本经版本门**：内核 ELF 带 `PT_NOTE`（名 `BERRY`
/// 类型 4）且描述 ≥ 4 才写 4，否则写 3（[`handoff_version_for`]）——同盘
/// 任一槽内核认的版本不得低于写出版本（`.agents/plans/bootloader/design.md`
/// §3.4 第 3 条）。
pub const HANDOFF_VERSION: u32 = 4;
/// v3 头长（写 v3 时的分段数组基址）。
pub const SEGS_BASE_OFF_V3: usize = 232;
/// v4 头长 = 分段数组基址（`384 + 32 × 16 = 896 < 4096`，单页自含）。
pub const SEGS_BASE_OFF_V4: usize = 384;
/// 当前版头长（与 `hofface::HANDOFF_SIZE` 同值）。
pub const HANDOFF_SIZE: usize = 384;

/// 分段描述符数上限（与内核侧同值——handoff 单页自含的执法点）。
pub const INIT_SEGS_MAX: usize = 32;

/// init 分段目标段宽（A1-3b §3.2.1）：8MiB 起步、alloc 失败折半重试——
/// 固件碎片地形免疫（A1-1 §2 地形墙的装载器侧执法）。
pub const INIT_SEG_TARGET: usize = 8 * 1024 * 1024;

/// INITRD.BIN 总量帽：与内核 `ROOTFS_TOTAL_MAX` 同口径（A1-2 帽分家）。
pub const INIT_TOTAL_MAX: usize = 128 * 1024 * 1024;

/// init 分段描述符（v1 描述符数组元素，随 handoff 同页：v2 @176 / v1 @128）。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InitSeg {
    pub pa: u64,
    pub len: u64,
}

/// 交接结构（v2 = 176B 头，全 8B 字段 8 对齐；无指针——PA 直递）。
#[repr(C)]
pub struct BerryHandoff {
    pub magic: u32,               // @0
    pub version: u32,             // @4
    pub entry: u64,               // @8
    pub dram_base: u64,           // @16
    pub dram_top: u64,            // @24
    pub memmap_pa: u64,           // @32（刀 4 填）
    pub memmap_size: u32,         // @40（刀 4 填）
    pub memmap_desc_size: u32,    // @44（刀 4 填）
    pub memmap_desc_version: u32, // @48（刀 4 填）
    pub _r0: u32,                 // @52 保留零
    pub gop_fb_pa: u64,           // @56  帧缓冲 PA（V-6a 起填；零=缺席）
    pub gop_width: u32,           // @64  像素宽（V-6a 起填）
    pub gop_height: u32,          // @68  像素高（V-6a 起填）
    pub gop_stride: u32,          // @72  行字节数（V-6a 起填）
    pub gop_format: u32,          // @76  EFI PixelFormat 原值（V-6a 起填）
    pub init_blob_pa: u64,        // @80 v0 事实源（v1 置零不读）
    pub init_blob_len: u64,       // @88 v0 事实源（v1 置零不读）
    pub cmdline_pa: u64,          // @96 留位零（裁决 B）
    pub cmdline_len: u64,         // @104 留位零（裁决 B）
    pub init_segs_pa: u64,        // @112 描述符数组 PA（自相对基址按 version：v2 @176/v1 @128；0=无）
    pub init_segs_count: u32,     // @120 段数（0=无 INITRD）
    pub _r1: u32,                 // @124 保留零
    pub meas_root: [u8; 32],      // @128 度量根留位（V10 预埋，ADR #82 附录一；全零 = 未度量）
    pub sig_slot_off: u64,        // @160 签名槽偏移留位（V10 预埋，同上；零 = 未占用，off/len 同判）
    pub sig_slot_len: u64,        // @168 签名槽长度留位（V10 预埋，同上；零 = 未占用）
    pub slot_active: u32,         // @176 G0 刀 3：选中槽（0=A/1=B；0xFFFFFFFF=旧单槽无仲裁）
    pub _r2: u32,                 // @180 保留零
    pub ramoops_pa: u64,          // @184 G0 刀 3：16KiB Ramoops 持久区 PA（0=未保留——v1 域面 EFI 域无控制器标记面）
    pub ramoops_len: u64,         // @192 Ramoops 区长（16384=16KiB 标准；0=未保留）
    pub rng_seed: [u8; 32],       // @200 硬件真随机数种子（刀 3 规格；全零=未采集——EFI RNG Protocol 未绑 v1 域面）
}

/// 布局执法表（与 kernel/src/handoff.rs 逐行相同——两侧同表执法）。
const _: () = {
    assert!(size_of::<BerryHandoff>() == 232);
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
    // v3 尾三面 + 保留位（design.md §3.4 第 4 条的 DEFERRED 项在此清偿）。
    assert!(offset_of!(BerryHandoff, slot_active) == 176);
    assert!(offset_of!(BerryHandoff, _r2) == 180);
    assert!(offset_of!(BerryHandoff, ramoops_pa) == 184);
    assert!(offset_of!(BerryHandoff, ramoops_len) == 192);
    assert!(offset_of!(BerryHandoff, rng_seed) == 200);
    assert!(SEGS_BASE_OFF_V3 == size_of::<BerryHandoff>());
};

// ==================== BerryHandoff v4（开机双模式；契约 §4） ====================
//
// 头 384 B = v3 的 232 B 原样 + `.agents/plans/bootloader/design.md` §3.4 已规划
// 的九字段原位落 @232..312（BerryBoot 现阶段填得出的只有 `early_uart_*`，其余
// 置零）+ 本刀七字段 @312..384。只增不减；v3 读者按 `version` 分派看不到后半。

/// v4 头（`v3` 是前 232 B 的原样前缀——同一张表的两种视图，偏移由断言钉）。
#[repr(C)]
pub struct BerryHandoffV4 {
    pub v3: BerryHandoff,              // @0..232
    pub boot_state: u32,               // @232 验证态（0 未汇成/1 verified/2 self-signed/3 unverified/4 failed）
    pub boot_reason: u32,              // @236 启动原因（0 冷上电…0xFFFFFFFF 未知）
    pub early_uart_paddr: u64,         // @240 早期串口寄存器基（0=无）
    pub early_uart_baud: u32,          // @248 波特率
    pub early_uart_type: u32,          // @252 0 禁用/1 16550/2 PL011
    pub fdt_paddr: u64,                // @256 设备树 Blob PA（0=无）
    pub initrd_meas_root: [u8; 32],    // @264 initrd 度量根（全零=未度量）
    pub initrd_sig_off: u64,           // @296 initrd 签名缓冲 PA（与 len 同判，双零=未占用）
    pub initrd_sig_len: u64,           // @304 initrd 签名缓冲字节长
    pub boot_face: u32,                // @312 0 splash/1 verbose/2 headless/3+ 内核按 0
    pub fb_flags: u32,                 // @316 bit0 logo_drawn/bit1 fb_owned/bit2 fb_is_blt_only
    pub fb_hz: u32,                    // @320 刷新率
    pub loader_log_len: u32,           // @324 装载器日志字节数（帽 2048）
    pub loader_log_pa: u64,            // @328 装载器日志页 PA（整页、EfiLoaderData）
    pub logo_rect: [u32; 4],           // @336 wordmark 包围盒 x、y、w、h（像素）
    pub loader_ms: [u32; LOADER_MS_N], // @352 五段终点相对 efi_main 入口毫秒数（[5] 保留零）
    pub _r4: u64,                      // @376 reserved unless the kernel advertises KBD1
}

/// 布局执法表（与 kernel/src/handoff.rs、hofface/src/lib.rs 逐行相同——三面同表）。
const _: () = {
    assert!(size_of::<BerryHandoffV4>() == HANDOFF_SIZE);
    assert!(offset_of!(BerryHandoffV4, v3) == 0);
    assert!(offset_of!(BerryHandoffV4, boot_state) == 232);
    assert!(offset_of!(BerryHandoffV4, boot_reason) == 236);
    assert!(offset_of!(BerryHandoffV4, early_uart_paddr) == 240);
    assert!(offset_of!(BerryHandoffV4, early_uart_baud) == 248);
    assert!(offset_of!(BerryHandoffV4, early_uart_type) == 252);
    assert!(offset_of!(BerryHandoffV4, fdt_paddr) == 256);
    assert!(offset_of!(BerryHandoffV4, initrd_meas_root) == 264);
    assert!(offset_of!(BerryHandoffV4, initrd_sig_off) == 296);
    assert!(offset_of!(BerryHandoffV4, initrd_sig_len) == 304);
    assert!(offset_of!(BerryHandoffV4, boot_face) == 312);
    assert!(offset_of!(BerryHandoffV4, fb_flags) == 316);
    assert!(offset_of!(BerryHandoffV4, fb_hz) == 320);
    assert!(offset_of!(BerryHandoffV4, loader_log_len) == 324);
    assert!(offset_of!(BerryHandoffV4, loader_log_pa) == 328);
    assert!(offset_of!(BerryHandoffV4, logo_rect) == 336);
    assert!(offset_of!(BerryHandoffV4, loader_ms) == 352);
    assert!(offset_of!(BerryHandoffV4, _r4) == 376);
    assert!(SEGS_BASE_OFF_V4 == HANDOFF_SIZE);
    assert!(SEGS_BASE_OFF_V3 < SEGS_BASE_OFF_V4);
    assert!(SEGS_BASE_OFF_V4 + INIT_SEGS_MAX * size_of::<InitSeg>() <= 4096);
};

/// 版本门（B9）：内核注记读到的值 → 写出版本。≥ 4 写 4；读不到或更小写 3。
pub const fn handoff_version_for(kernel_note: Option<u32>) -> u32 {
    match kernel_note {
        Some(v) if v >= 4 => HANDOFF_VERSION,
        _ => 3,
    }
}

/// 版本门注记的名字与类型（契约 §4：`PT_NOTE` 名 `BERRY`、类型 4、描述一个 u32）。
pub const HANDOFF_NOTE_NAME: &[u8] = b"BERRY";
pub const HANDOFF_NOTE_TYPE: u32 = 4;
/// 早期串口（QEMU virt PL011 @0x0900_0000——与 `uart_line` 同址）。
const EARLY_UART_PADDR: u64 = 0x0900_0000;
const EARLY_UART_BAUD: u32 = 115_200;
const EARLY_UART_TYPE_PL011: u32 = 2;
/// `boot_reason` 的「未知」值（bootloader design §3.4 规划表）。
const BOOT_REASON_UNKNOWN: u32 = 0xFFFF_FFFF;

/// 刀 1 骨架行：ASCII + CRLF（EFI ConOut 惯例——部分终端只认 CRLF）。
const BANNER: &str = "BerryBoot EFI skeleton (V-0a)\r\n";

// ==================== GOP 携面（V-6a） ====================
//
// banner 期 QueryMode 的事实快照——load_kernel 写 handoff `gop_*` 留位
// （@56..@76）随行递送内核（fbcon 数据源，`docs/VM里程碑设计草案-v1.0.md`
// §4 V-6）。缺席语义 = 全零（与留位零值同一判定面）：无显示设备
// （LocateProtocol NOT_FOUND）/ QueryMode 失败 / fmt=3 BltOnly 无线性
// 帧缓冲 / fb 基为零——任一都按缺席递送，内核消费面零扰动。

/// banner 期 GOP 事实快照（全零 = 无此物——零值缺席语义同 handoff 留位）。
#[derive(Clone, Copy)]
pub struct GopFacts {
    pub fb_pa: u64,  // FrameBufferBase（线性帧缓冲物理基）
    pub width: u32,  // HorizontalResolution
    pub height: u32, // VerticalResolution
    pub stride: u32, // 行字节数（PixelsPerScanLine × 4——fmt≤2 恒 32bpp）
    pub format: u32, // EFI PixelFormat 原值（0=RGBx 1=BGRx 2=BitMask）
}

impl GopFacts {
    pub const ABSENT: GopFacts = GopFacts {
        fb_pa: 0,
        width: 0,
        height: 0,
        stride: 0,
        format: 0,
    };
}

/// 行字节数换算：fmt≤2 = PixelsPerScanLine×4（32bpp 定宽）；fmt=3
/// BltOnly 无线性帧缓冲 → None；fmt>3 非规范 → None（宁缺勿猜）。
pub fn gop_stride_bytes(ppsl: u32, fmt: u32) -> Option<u32> {
    if fmt > 2 {
        return None;
    }
    ppsl.checked_mul(4)
}

// ==================== V10 boot 期验签携面（P3） ====================
//
// 设计 = `docs/设备侧验签与账本落盘设计-v1.0.md` §1.2（boot 期四步）+
// §4.1（meas_root×sig_slot 消费决策表）。最小闭环形态（推断标注——
// §1.2-2 签名数据格式/信任锚随闸 C/Q3 立法，真机烧录锚随闸 E/Q1）：
// - **镜像侧锚两件**（mkimage `--sign-key`/`--trust-pk` 产）：FAT 根
//   `\TRUSTPK`（32B raw 公钥——`etc/trust-pk` 同款约定镜像侧形态，
//   v1 测试场景件语义）+ `\KERNEL.SIG`（64B ed25519 裸签，覆盖域 =
//   KERNEL.ELF 全字节——berry-sign sign-raw 独立合同，`<ID>.bap.sig`
//   伴生命名直映）。
// - **态处置**（§1.2-4：RED = 真机路拒跳，QEMU 路占位）：两件全缺 =
//   未度量现状（**零行零扰动**——默认无签镜像）；两件齐验过 =
//   `sig: verified` + 填槽；验败 = `sig: BAD` loud + 降级续跳（槽恒
//   全零——QEMU 占位语义，推断）；半装（一在一缺）= `sig: half` loud
//   + 降级（诚实可见，不留静默通道）。
// - **槽语义**（§1.2-1 偏移基随闸 E 立法，此处取 PA 直递——与
//   memmap_pa/init_segs_pa「PA 直递、装载器/内核各自解址」家族纪律
//   一致）：meas_root = SHA-512/256(KERNEL.ELF)（槽 0 度量根）；
//   sig_slot_off/len = KERNEL.SIG 读入缓冲 PA/64（EfiLoaderData 保活，
//   内核经 memmap 纳管——memmap 缓冲同纪律）。

/// V10 验签事实（§1.2 步 3「验证与态汇成」的 BerryBoot 侧载体——验镜像
/// 签名 → 填槽递内核）。全零形 = 未度量（缺席/验败/半装同形——槽值面
/// 不区分态，串口行区分；§4.1 决策表第一行 unverified）。
#[derive(Clone, Copy)]
struct SigFacts {
    meas_root: [u8; 32], // 度量根 = KERNEL.ELF 全字节 SHA-512/256
    slot_pa: u64,        // KERNEL.SIG 读入缓冲 PA（sig_slot_off 填充源）
    slot_len: u64,       // 64（sig_slot_len 填充源——ed25519 裸签尺寸）
}

impl SigFacts {
    /// 未度量形（V10 槽恒全零——现状语义，无签镜像零扰动）。
    const UNMEASURED: SigFacts = SigFacts {
        meas_root: [0; 32],
        slot_pa: 0,
        slot_len: 0,
    };
}

/// FAT 根目录小件读取（TRUSTPK 32B / KERNEL.SIG 64B 量级）——Open →
/// GetInfo 探 file_size → 尺寸恰 `want` 校验 → AllocatePool
/// (EfiLoaderData) → 循环 Read 收齐 → Close（kfile 单句柄序同款）。
/// 缓冲**不 FreePool**：验过的 KERNEL.SIG = V10 sig_slot 指向域，须活
/// 到内核（EfiLoaderData 页进图成非 Conventional，内核 V-1b reserve
/// 纳管——memmap 缓冲/init 段页同纪律）；未用缓冲（验败/半装/尺寸不
/// 符）一页量级泄露无害。任一步失败/尺寸不符 = 诊断行 + None（引导链
/// 零 panic——调用方按缺席/半装/降级处置）。
/// G0 刀 1：控制块读（52B 定长；缺席返 false——旧盘常态）。
fn read_ctl_file(
    root: *mut EfiFileProtocol,
    root_ref: &EfiFileProtocol,
    name: &[u8],
    out: &mut [u8; berry_slot::CONTROL_LEN],
) -> bool {
    let mut name16 = [0u16; 13];
    let n16 = utf16_encode_bytes(name, &mut name16);
    let mut file: *mut EfiFileProtocol = core::ptr::null_mut();
    let r_open =
        unsafe { (root_ref.open)(root, &mut file, n16.as_ptr(), EFI_FILE_MODE_READ, 0) };
    if r_open != EFI_SUCCESS || file.is_null() {
        return false;
    }
    let file_ref = unsafe { &*file };
    let mut n = out.len();
    let r = unsafe { (file_ref.read)(file, &mut n, out.as_mut_ptr() as *mut c_void) };
    unsafe { (file_ref.close)(file) };
    r == EFI_SUCCESS && n == out.len()
}

/// G0 刀 1：控制块写（WRITE|CREATE 开 → set_position(0) → Write 52B →
/// Flush → Close；任一步失败返 false——写败由对侧副本兜底，不打断引导）。
fn write_ctl_file(
    root: *mut EfiFileProtocol,
    root_ref: &EfiFileProtocol,
    name: &[u8],
    data: &[u8; berry_slot::CONTROL_LEN],
) -> bool {
    let mut name16 = [0u16; 13];
    let n16 = utf16_encode_bytes(name, &mut name16);
    let mut file: *mut EfiFileProtocol = core::ptr::null_mut();
    let r_open = unsafe {
        (root_ref.open)(
            root,
            &mut file,
            n16.as_ptr(),
            EFI_FILE_MODE_READ | EFI_FILE_MODE_WRITE | EFI_FILE_MODE_CREATE,
            0,
        )
    };
    if r_open != EFI_SUCCESS || file.is_null() {
        return false;
    }
    let file_ref = unsafe { &*file };
    let mut n = data.len();
    let r_w = unsafe {
        (file_ref.write)(file, &mut n, data.as_ptr() as *const u8 as *mut c_void)
    };
    let r_f = unsafe { (file_ref.flush)(file) };
    unsafe { (file_ref.close)(file) };
    r_w == EFI_SUCCESS && r_f == EFI_SUCCESS && n == data.len()
}

fn read_exact_fat_file(
    bs: &berry_efi::EfiBootServices,
    out: &mut Out,
    root: *mut EfiFileProtocol,
    root_ref: &EfiFileProtocol,
    name: &[u8],
    want: usize,
) -> Option<u64> {
    // 8.3 短名 ≤11B + NUL——buf 全零初始化即 NUL 尾（HELLO.TXT 同款）。
    let mut name16 = [0u16; 13];
    let n16 = utf16_encode_bytes(name, &mut name16);
    let mut file: *mut EfiFileProtocol = core::ptr::null_mut();
    let r_open =
        unsafe { (root_ref.open)(root, &mut file, n16.as_ptr(), EFI_FILE_MODE_READ, 0) };
    if r_open != EFI_SUCCESS || file.is_null() {
        return None; // 缺席 = 正常态（无签镜像两件皆缺）——不打诊断
    }
    let file_ref = unsafe { &*file };
    let mut info_buf = [0u8; 256];
    let mut info_len = info_buf.len();
    let r_gi = unsafe {
        (file_ref.get_info)(
            file,
            &EFI_FILE_INFO_GUID as *const _,
            &mut info_len,
            info_buf.as_mut_ptr() as *mut c_void,
        )
    };
    if r_gi != EFI_SUCCESS || info_len < 80 {
        // 判读边界外收句柄（kfile 面纪律——错误路径也不漏 close）。
        unsafe { (file_ref.close)(file) };
        out.line(|l| {
            l.push_str("sig: info ");
            l.push(name);
            l.push_str(" r=0x");
            let mut t = [0u8; 16];
            l.push(fmt_u64_hex(r_gi as u64, &mut t));
        });
        return None;
    }
    let fsize = file_info_file_size(&info_buf).unwrap_or(0) as usize;
    if fsize != want {
        unsafe { (file_ref.close)(file) };
        out.line(|l| {
            l.push_str("sig: size ");
            l.push(name);
            l.push_str(" got=");
            l.push_u32_dec(fsize as u32);
            l.push_str(" want=");
            l.push_u32_dec(want as u32);
        });
        return None;
    }
    let mut buf: *mut c_void = core::ptr::null_mut();
    let r_ap = unsafe { (bs.allocate_pool)(EFI_LOADER_DATA, fsize, &mut buf) };
    if r_ap != EFI_SUCCESS || buf.is_null() {
        unsafe { (file_ref.close)(file) };
        out.line(|l| {
            l.push_str("sig: alloc ");
            l.push(name);
            l.push_str(" r=0x");
            let mut t = [0u8; 16];
            l.push(fmt_u64_hex(r_ap as u64, &mut t));
        });
        return None;
    }
    let mut got = 0usize;
    let mut r_rd = EFI_SUCCESS;
    while got < fsize {
        let mut chunk = fsize - got;
        r_rd = unsafe {
            (file_ref.read)(
                file,
                &mut chunk,
                (buf as *mut u8).add(got) as *mut c_void,
            )
        };
        if r_rd != EFI_SUCCESS || chunk == 0 {
            break;
        }
        got += chunk;
    }
    unsafe { (file_ref.close)(file) };
    if r_rd != EFI_SUCCESS || got != fsize {
        out.line(|l| {
            l.push_str("sig: read ");
            l.push(name);
            l.push_str(" got=");
            l.push_u32_dec(got as u32);
            l.push_str(" want=");
            l.push_u32_dec(fsize as u32);
        });
        return None;
    }
    Some(buf as u64)
}

/// 行 7（V-0b 刀 3）：段装载——`span()` 整窗一次
/// AllocatePages(AllocateAddress) 认领（段间缝隙一并拿下：段可共享页/
/// 有缝，逐段认领撞页冲突）→ 全窗清零（.bss + 缝隙确定性归零，对齐
/// QEMU `-kernel` 直加载零 RAM 起步）→ 逐段 copy filesz → 回读逐字节
/// 对拍（标记 = 状态谓词，不建立在「拷了就算」上）→ handoff 页填 v0
/// （裁决 A：结构 V-0b 冻结实例化；裁决 B：gop_* V-6a 填（`gop` 事实
/// 快照——全零 = 缺席）、cmdline 留位零值；
/// memmap 刀 4 填；init 分段数组 A1-3b 填（`segs` 由行 5b 分段读入产出，
/// 缺省空 = 无 INITRD——init_segs_pa=0/count=0）。全过打 `load: segs=<n>
/// pages=<n> ok` 并返 `Some(hpa)`（handoff 物理地址——刀 4 终段消费）；
/// 任一步失败打状态码诊断行返 `None`（终标缺席即失败面——机器可读缺席
/// 报告）。零 panic：一切失败走诊断行返回。
///
/// 开机双模式（B9）：`version` 由版本门定（[`handoff_version_for`]）：4 写 384 B
/// 头 + 分段数组 @384，`gop_*`/`fb_flags` 先写回退值（今天的 GOP 事实、只有
/// 可见面位）——`fb_owned`/`logo_drawn` 与 `gop_*` 指向自取缓冲与否都取决于
/// EBS 后 ramfb 编程的结果，由 `final_boot` 在缓存关后补终值；3 写 232 B 头 +
/// 分段数组 @232，与今天逐字节相同（`f0` 的第 0 帧事实一概不进交接帧）。
#[allow(clippy::too_many_arguments)]
fn load_kernel(
    bs: &berry_efi::EfiBootServices,
    out: &mut Out,
    kbuf: *mut c_void,
    bo: &berry_loader::BootElf,
    isegs: &[InitSeg],
    sig: &SigFacts,
    slot_active: u32,
    f0: &Frame0,
    version: u32,
    log_pa: u64,
    log_len: usize,
    ms: &[u32; LOADER_MS_N],
) -> Option<u64> {
    let segs = bo.segments();
    // 整窗认领（AllocateAddress 对已占用页返错不覆盖——kbuf/固件数据若
    // 压进 span，此处干净报 EFI 状态码而非静默腐化）。
    let Some((span_base, span_end)) = bo.span() else {
        out.line(|l| l.push_str("load: span none"));
        return None;
    };
    let pages = ((span_end - span_base) / 4096) as usize;
    let mut got: u64 = span_base;
    let r_ap =
        unsafe { (bs.allocate_pages)(EFI_ALLOCATE_ADDRESS, EFI_LOADER_DATA as u32, pages, &mut got) };
    if r_ap != EFI_SUCCESS || got != span_base {
        out.line(|l| {
            l.push_str("load: claim r=0x");
            let mut t = [0u8; 16];
            l.push(fmt_u64_hex(r_ap as u64, &mut t));
            l.push_str(" addr=");
            l.push_u64_hex(got);
        });
        return None;
    }
    // 全窗清零（span_base 页对齐 → u64 字写）。
    let zp = span_base as *mut u64;
    for i in 0..((span_end - span_base) / 8) as usize {
        unsafe { zp.add(i).write(0) };
    }
    // 逐段拷 filesz 字节（file_off/filesz 已过 boot_parse 界检）。
    for s in segs {
        unsafe {
            core::ptr::copy_nonoverlapping(
                (kbuf as *const u8).add(s.file_off as usize),
                s.paddr as *mut u8,
                s.filesz as usize,
            );
        }
    }
    // 回读对拍：任一段字节差 = 诊断行（段号定位）+ 失败。
    for (i, s) in segs.iter().enumerate() {
        let src = unsafe {
            core::slice::from_raw_parts((kbuf as *const u8).add(s.file_off as usize), s.filesz as usize)
        };
        let dst =
            unsafe { core::slice::from_raw_parts(s.paddr as *const u8, s.filesz as usize) };
        if src != dst {
            out.line(|l| {
                l.push_str("load: verify i=");
                l.push_u32_dec(i as u32);
            });
            return None;
        }
    }
    // handoff 页：一页 EfiLoaderData，上限 `DRAM_WINDOW_MAX`（1GiB 映射窗内——
    // 即使真机插了 4GiB+ 内存也不落窗外；不 FreePages，跳 entry 时 x0 指向它）。
    let mut hpa: u64 = DRAM_WINDOW_MAX;
    let r_h = unsafe {
        (bs.allocate_pages)(efi_ext::EFI_ALLOCATE_MAX_ADDRESS, EFI_LOADER_DATA as u32, 1, &mut hpa)
    };
    if r_h != EFI_SUCCESS || hpa == 0 {
        out.line(|l| {
            l.push_str("load: hoff r=0x");
            let mut t = [0u8; 16];
            l.push(fmt_u64_hex(r_h as u64, &mut t));
        });
        return None;
    }
    // 分段数组基址按写出版本分派（v4 @384 / v3 @232——内核 init_segs 按「恰为
    // hpa + 该版头长」自相对契约校验）。
    let segs_base = if version >= HANDOFF_VERSION { SEGS_BASE_OFF_V4 as u64 } else { SEGS_BASE_OFF_V3 as u64 };
    let gop = f0.gop_handoff(false); // 先写回退值（今天的 GOP 事实）；终值见 final_boot
    let v3 = BerryHandoff {
        magic: HANDOFF_MAGIC,
        version,
        entry: bo.entry,
        dram_base: DRAM_BASE,
        dram_top: DRAM_TOP,
        memmap_pa: 0,
        memmap_size: 0,
        memmap_desc_size: 0,
        memmap_desc_version: 0,
        _r0: 0,
        gop_fb_pa: gop.fb_pa,     // V-6a：banner 期 QueryMode 快照（零=缺席）
        gop_width: gop.width,
        gop_height: gop.height,
        gop_stride: gop.stride,
        gop_format: gop.format,
        init_blob_pa: 0, // v1 置零不读（分段数组是唯一 init 事实源）
        init_blob_len: 0,
        cmdline_pa: 0,
        cmdline_len: 0,
        init_segs_pa: if isegs.is_empty() { 0 } else { hpa + segs_base },
        init_segs_count: isegs.len() as u32,
        _r1: 0,
        // V10 验签槽（P3 启用，ADR #82 附录一预埋位的消费面）：
        // 验过 = 填 meas_root + sig_slot（SigFacts 填充源——设计
        // §1.2 步 3/§4.1 决策表第三行）；未度量/验败 = 恒全零
        //（决策表第一行 unverified——现状语义，无签镜像零扰动）。
        meas_root: sig.meas_root,
        sig_slot_off: sig.slot_pa,
        sig_slot_len: sig.slot_len,
        // G0 刀 3：v3 尾追加三面（旧值语义：旧单槽=0xFFFFFFFF、
        // Ramoops EFI 域未保留=0、RNG 未采集=全零——v1 域面）。
        slot_active,
        _r2: 0,
        ramoops_pa: 0,
        ramoops_len: 0,
        rng_seed: [0; 32],
    };
    unsafe {
        if version >= HANDOFF_VERSION {
            // v4：规划九字段原位落（BerryBoot 现阶段填得出的只有 early_uart_*——
            // PL011 @0x0900_0000、115200、类型 2；其余置零）+ 本刀七字段。
            // `logo_rect` 只在第 0 帧确实画进缓冲时才有意义（ramfb 失败时终值
            // 归零，见 final_boot）。
            (hpa as *mut BerryHandoffV4).write(BerryHandoffV4 {
                v3,
                boot_state: 0,
                // 启动原因写「未知」：BerryBoot 不读复位原因，而规划表里 0 是「冷上电」——
                // 没据可依时不得冒认。早期串口三字段只在 QEMU virt（fw_cfg 在位）上填
                // PL011 事实，其余平台全零（0 = 无）：那是 QEMU virt 的外设地址。
                boot_reason: BOOT_REASON_UNKNOWN,
                early_uart_paddr: f0.uart_pa,
                early_uart_baud: if f0.uart_pa != 0 { EARLY_UART_BAUD } else { 0 },
                early_uart_type: if f0.uart_pa != 0 { EARLY_UART_TYPE_PL011 } else { 0 },
                // #69：FDT 随 handoff 递内核（@256 规划字段首消费——内核
                // fw_cfg 门控与 dtb::boot_slice 同源消费）。固件没递 DTB = 0。
                fdt_paddr: f0.fdt_pa,
                initrd_meas_root: [0; 32],
                initrd_sig_off: 0,
                initrd_sig_len: 0,
                boot_face: f0.face,
                fb_flags: f0.fb_flags_pre_ebs(),
                fb_hz: f0.fb_hz(),
                loader_log_len: log_len as u32,
                loader_log_pa: log_pa,
                logo_rect: if f0.logo_drawn { f0.logo_rect } else { [0; 4] },
                loader_ms: *ms,
                _r4: f0.keyboard,
            });
        } else {
            // v3：与今天逐字节相同（232 B）。
            (hpa as *mut BerryHandoff).write(v3);
        }
        // 描述符数组随 handoff 同页（v3 @232 / v4 @384；§3.2.1 单页自含：
        // v3 32×16B+232B = 744B、v4 896B，都 < 4KiB——内核 init_segs 按「恰为
        // hpa + 该版头长」自相对契约校验，v2 旧装载器 @176/v1 @128 由版本分派认）。
        let dst = (hpa + segs_base) as *mut InitSeg;
        for (i, s) in isegs.iter().enumerate() {
            dst.add(i).write(InitSeg { pa: s.pa, len: s.len });
        }
    }
    out.line(|l| {
        l.push_str("load: segs=");
        l.push_u32_dec(segs.len() as u32);
        l.push_str(" pages=");
        l.push_u32_dec(pages as u32);
        l.push_str(" ok");
    });
    Some(hpa)
}

/// EBS 后直写 PL011：QEMU virt UART0 @0x0900_0000（与 AAVMF ConOut 同
/// 设备——串口即同一个）——DR@0x00 逐字节、**FR@0x018 TXFE(0x80) 轮询**
/// （PL011 寄存器偏移按 TRM §3.2 **字节**口径：FR = 字索引 6 = 字节 0x018
/// ——写成字节 0x06 落进 RSR/ECR 恒 0，TXFE 永等不到即静默死转（刀 4 四轮
/// 实踩，gdbstub 断点取证）；同 内核 arch/aarch64/src/uart.rs 的
/// UART_FR=0x018）。EBS 过后 ConOut 已死，终标 `BERRYBOOT ok`
/// 由引导链自持打出。
fn uart_line(pa: u64, msg: &[u8]) {
    if pa == 0 { return; }
    let uart = pa as *mut u32;
    for &b in msg {
        unsafe {
            // Firmware may leave a transmit FIFO enabled. Bound polling so
            // diagnostics cannot wedge the handoff if the port goes offline.
            let mut budget = 100_000;
            while uart.add(0x18 / 4).read_volatile() & 0x20 != 0 {
                if budget == 0 { return; }
                budget -= 1;
            }
            uart.write_volatile(u32::from(b));
        }
    }
}

/// PL011 直写的行打印（同 print_line 的组装器形态，发射端换直访硬件）。
/// EBS 尝试环内/后的诊断一律走此面：ConOut 调用既是「动内存图让 map key
/// 过期」的源，又可能在 EBS 半拆状态下已死——观测面不依赖被测对象。
fn uart_print(pa: u64, f: impl FnOnce(&mut Line<128>)) {
    let mut l = Line::<128>::new();
    f(&mut l);
    l.push_str("\r\n");
    uart_line(pa, &l.buf[..l.n]);
}

/// dcache 按地址清刷到 PoC（`dc cvac`，64B 步长 = cortex-a72 cacheline）。
/// 真机面：MMU 关前把引导链写入（内核映像/handoff/memmap）压进 DRAM；
/// QEMU TCG 无实缓存 = no-op 零成本。收尾 `dsb sy` 保证清刷点之前完成。
/// 按 P7-x4 纪律不标 nomem：`dc cvac` 架构上真读缓存行。
fn dcache_clean(base: u64, len: u64) {
    let mut a = base & !0x3fu64;
    let end = base + len;
    while a < end {
        unsafe { core::arch::asm!("dc cvac, {0}", in(reg) a) };
        a += 64;
    }
    unsafe { core::arch::asm!("dsb sy") };
}

/// dcache 按地址清刷并失效（`dc civac`，64B 步长）：给 EBS 后要经非缓存读写
/// 的页用——留着的干净旧线会让轮询读到陈旧值、逐出时写回盖掉非缓存写入。
/// 与 `dcache_clean` 同纪律（不标 nomem）。
fn dcache_flush(base: u64, len: u64) {
    let mut a = base & !0x3fu64;
    let end = base + len;
    while a < end {
        unsafe { core::arch::asm!("dc civac, {0}", in(reg) a) };
        a += 64;
    }
    unsafe { core::arch::asm!("dsb sy") };
}

/// `CNTVCT_EL0` 现值（装载器计时源；与内核 `cntvct()` 同寄存器）。
pub(crate) fn cntvct() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mrs {}, cntvct_el0", out(reg) v) };
    v
}

/// `CNTFRQ_EL0`（Hz；0 = 读不到——`loader_ms` 全零）。
fn cntfrq() -> u64 {
    let v: u64;
    unsafe { core::arch::asm!("mrs {}, cntfrq_el0", out(reg) v) };
    v
}

/// 装载器时钟快照（`efi_main` 入口调一次）。
fn clock_now() -> LoaderClock {
    LoaderClock { freq: cntfrq(), t0: cntvct() }
}

/// 行 8 + 终段（V-0b 刀 4）：内存图取回 → handoff memmap_* 落值 →
/// EBS → 整备跳 entry。成功路径**永不返回**（EBS 后固件全死，`br entry`
/// 把控制权交内核）。尝试 EBS 前的失败可返回；尝试后的失败只报串口并停机，
/// 不能再把控制权交给可能已部分拆除的固件服务。
///
/// - GetMemoryMap：首探一页，`EFI_BUFFER_TOO_SMALL` 后按所需长加一页余量
///   扩容一次；两次都在内核直映窗内分配 LoaderData 页。
/// - EBS 重试协议（spec 惯例）：**key 有效期 = 取图到 EBS 之间零 boot
///   service 调用**（环内零打印零协议——ConOut 也算动图源）；被拒即
///   key 过期 → 重取图（handoff memmap_* 随之更新）再试，帽三轮；环内
///   外诊断一律 PL011 直写（不依赖可能已死的 ConOut）。watchdog 归零
///   在取图前完成（EFI 默认 5 分钟看门狗会重启整机，内核长跑必关）。
/// - CurrentEL 预检 ≠ EL1 拒跳（AAVMF virt 默认 EL1；本函数的 sctlr_el1
///   整备只对 EL1 语境成立——内核自带的 EL2 降级路预期的是 QEMU 复位
///   态而非 EFI 态，错态跳转两头皆坑）。
/// - EBS 后序列：DAIF 全屏蔽 → dcache 清刷（handoff 页 + memmap 缓冲；内核
///   映像、init 分段与第 0 帧在 EBS 之前已清）→ SCTLR_EL1 清 M/A/C/I +
///   dsb/isb → `ic iallu` + `tlbi vmalle1`（全失效——MMU 已关后的收尾防线）
///   → 复起 virtio-gpu 扫描输出 → 直写 PL011 `mmap: n=` 与 `BERRYBOOT ok`
///   （标记 = 含 EBS 全链真过的状态谓词）→ ramfb → 交接帧终值 → `br entry`（x0 =
///   handoff PA、x1..x3 = 0，对齐 QEMU `-kernel` 入场寄存器形态——内核
///   x19 抢救后按 DTB 探测分流，BRYH 魔数与 0xd00dfeed 互不碰撞）。
///
/// 开机双模式（B7、B10 到 B12）：取图前把固件的可见面清黑（最后一行信息
/// `load:` 之后、GetMemoryMap 之前——只一次 VideoFill，不分配，不碰 key 有效期）；
/// 清刷集加第 0 帧缓冲全部页与日志页（B11，`cvac`）与 DMA 两页（`civac`——
/// 它们随后经非缓存写读写，不能留旧线）。清刷分两段：内核映像、init 分段与
/// 第 0 帧在 EBS 之前清（终值已定，清刷不动内存图），EBS 之后只清交接帧页、
/// 内存图与日志页——固件在 EBS 回调里复位 virtio-gpu，屏上从那一刻起是占位图，
/// EBS 之后到装载器复起扫描输出之间的每一步都在拉长它。**MMU 与缓存都关
/// 之后**第一件事是复起 virtio-gpu 扫描输出（DMA 描述符无需再清缓存），其后
/// 才打两行串口、编程 ramfb（fw_cfg DMA）；交接
/// 帧的 `fb_flags`/`gop_*`/`logo_rect`/`loader_log_len` 终值在 ramfb 结果出来
/// 后补写并对该页 `civac`（页里可能有清刷前留下的干净旧线）；verbose 形最后
/// 经 PL011 打一行 `frame0:` 自证。两条 EBS 后路任一失败都只是「内核走今天
/// 的路」或「占位图照旧」，不是死机。
#[allow(clippy::too_many_arguments)]
fn final_boot(
    bs: &berry_efi::EfiBootServices,
    out: &mut Out,
    image_handle: *mut c_void,
    hpa: u64,
    bo: &berry_loader::BootElf,
    isegs: &[InitSeg],
    f0: &Frame0,
    clock: &LoaderClock,
    marks: &mut LoaderMarks,
) {
    // CurrentEL 预检（EL 编码在位 [3:2]：EL1 → 0x4）。
    let el: u64;
    unsafe { core::arch::asm!("mrs {}, CurrentEL", out(reg) el) };
    if (el >> 2) & 3 != 1 {
        out.line(|l| {
            l.push_str("boot: el=");
            l.push_u32_dec(((el >> 2) & 3) as u32);
        });
        return;
    }
    // watchdog 归零：EFI 默认 5 分钟看门狗会在内核长跑（smoke 类分钟级）
    // 中途重启整机——EBS 不豁免它，GRUB 同款显式关闭。
    let r_wd = unsafe { (bs.set_watchdog_timer)(0, 0, 0, core::ptr::null()) };
    if r_wd != EFI_SUCCESS {
        out.line(|l| {
            l.push_str("boot: wd r=0x");
            let mut t = [0u8; 16];
            l.push(fmt_u64_hex(r_wd as u64, &mut t));
        });
        return;
    }
    // B7：清掉可见面上的固件文字（splash 形）——此刻最后一行信息 `load:` 已打完，
    // VideoFill 清黑之后到 EBS 不再往固件控制台写字，文字不会留到第 0 帧上屏。
    f0.clear_visible();
    // 终图会经 handoff 递给内核，不能像临时文件池一样分配到直映窗外。
    let Some(free_pages) = efi_ext::typed::<efi_ext::EfiFreePages>(bs.free_pages) else {
        out.line(|l| l.push_str("mmap: missing FreePages"));
        return;
    };
    let mut get_map = |raw: &mut memmap_buffer::RawMap, ptr| unsafe {
        (bs.get_memory_map)(&mut raw.size, ptr, &mut raw.key, &mut raw.stride, &mut raw.version)
    };
    let (mm_buf, mut map) = match memmap_buffer::capture(
        |kind, mem_type, pages, pa| unsafe { (bs.allocate_pages)(kind, mem_type as u32, pages, pa) },
        |pa, pages| unsafe { free_pages(pa, pages) },
        &mut get_map,
    ) {
        Ok(got) => got,
        Err(err) => {
            out.line(|l| print_memmap_error(l, "", err));
            return;
        }
    };
    // 取图 → 写 handoff → 缓存维护 → EBS；期间零固件服务调用。
    let h = hpa as *mut BerryHandoff;
    unsafe { publish_memmap(h, &mm_buf, &map) };
    // 内核要读的大块此刻已是终值、之后没人再写（内核映像整窗、init 分段、第
    // 0 帧缓冲）：清刷推着脏线落 DRAM，赶在关缓存之前做。放在 EBS 之前是为了
    // 屏上那一刀——固件在 EBS 回调里复位显示设备，屏上即刻换成占位图，EBS 之后
    // 到装载器把第 0 帧重新挂上扫描源之间的每一毫秒都在亮占位图。EBS 之后只留
    // 必须等 EBS 成功才能定值的小件（内存图、交接帧、日志页、DMA 页）。全部
    // identity 映射 VA=PA，cvac 按 VA 有效；清刷不动内存图（不是协议调用）。
    if let Some((sb, se)) = bo.span() {
        dcache_clean(sb, se - sb);
    }
    // init 段页入刷集——读入经固件 CPU 拷贝，A1-3b 分段形态段间物理不连续，逐段各清。
    for s in isegs {
        dcache_clean(s.pa, (s.len + 4095) & !4095u64);
    }
    if f0.buf_pa != 0 {
        dcache_clean(f0.buf_pa, (f0.buf_pages as u64) * 4096);
    }
    let mut ebs_done = false;
    for attempt in 0..3 {
        let r_ebs = unsafe { (bs.exit_boot_services)(image_handle, map.key) };
        if r_ebs == EFI_SUCCESS {
            ebs_done = true;
            break;
        }
        uart_print(out.uart_pa, |l| {
            l.push_str("ebs: r=0x");
            let mut t = [0u8; 16];
            l.push(fmt_u64_hex(r_ebs as u64, &mut t));
        });
        if attempt == 2 {
            break; // 不取一张再无调用者消费的图。
        }
        map = match mm_buf.read(&mut get_map) {
            Ok(next) => next,
            Err(err) => {
                uart_print(out.uart_pa, |l| print_memmap_error(l, "reget ", err));
                break;
            }
        };
        unsafe { publish_memmap(h, &mm_buf, &map) };
    }
    if !ebs_done {
        // 首次 EBS 可能已部分拆除 Boot Services。不能返回让上层 Close 文件/卷。
        uart_line(out.uart_pa, b"ebs: retry fail\r\n");
        unsafe { core::arch::asm!("msr daifset, #0xf") };
        loop {
            unsafe { core::arch::asm!("wfe", options(nomem, nostack)) };
        }
    }
    // ===== EBS 已过：固件服务全死——以下只许直访硬件，零协议调用 =====
    // [4] LOADER_LOAD 终点 = EBS 完成后、跳内核前（契约 §6.1：解析、装载、
    // mmap、EBS）；此刻缓存仍开，交接帧的补写经清刷集落 DRAM。
    marks.mark(MS_LOAD, clock, cntvct());
    if f0.v4 {
        unsafe { (*(hpa as *mut BerryHandoffV4)).loader_ms = marks.ms };
    }
    // DAIF 全屏蔽（D/A/I/F 四位——immediate = 直写该四位组）。
    unsafe { core::arch::asm!("msr daifset, #0xf") };
    // dcache 清刷（EBS 之后才定值的小件）：交接帧页 + memmap 缓冲（identity
    // 映射 VA=PA，cvac 按 VA 有效）。DMA 两页用 civac（清 + 失效）：缓存关后
    // CPU 对它们是非缓存读写，留下的干净旧线会让轮询读到陈旧值、或在逐出时
    // 把旧数据写回盖掉非缓存写入。内核映像、init 分段与第 0 帧缓冲在 EBS 之前
    // 已清过（见 EBS 之前的清刷块）。
    let t_flush0 = cntvct();
    dcache_clean(hpa, 4096);
    dcache_clean(mm_buf.pa(), u64::from(map.size));
    if f0.dma_pa != 0 {
        dcache_flush(f0.dma_pa, (frame0::DMA_PAGES as u64) * 4096);
    }
    let flush_ms = ticks_to_ms(cntvct().wrapping_sub(t_flush0), clock.freq);
    // SCTLR_EL1 清 M(0)/A(1)/C(2)/I(12)：MMU 关（内核自带页表从零建）、
    // 对齐检查关、icache/dcache 关——对齐内核 boot asm 为 QEMU `-kernel`
    // 复位态写的入场假设。
    let sctlr: u64;
    unsafe { core::arch::asm!("mrs {}, sctlr_el1", out(reg) sctlr) };
    let cleared = sctlr & !0x1007u64;
    unsafe {
        core::arch::asm!("msr sctlr_el1, {0}", in(reg) cleared);
        core::arch::asm!("dsb sy");
        core::arch::asm!("isb");
        // icache 全失效 + TLB 全失效（MMU 已关后的缓存残影防线；同 P7-x4
        // 纪律不标 nomem——二者皆真影响内存/取指一致性）。
        core::arch::asm!("ic iallu");
        core::arch::asm!("tlbi vmalle1");
        core::arch::asm!("dsb sy");
        core::arch::asm!("isb");
    }
    // ===== 关 MMU 之后的第一件事：virtio-gpu 复起扫描输出 =====
    // 固件在 EBS 回调里复位了这台设备，屏上从那一刻起就是占位图；这里每晚报
    // 一步，占位图就多亮一步。所以它排在 ramfb 编程、交接帧终值与两条串口行
    // 之前——那些都不影响屏上内容。只在 fw_cfg 在位的 QEMU 上做（virtio-mmio
    // 窗是 QEMU virt 的外设段，真机零 MMIO 风险）。离开时设备是活的（状态位
    // 四位全置、扫描输出指着 1 号资源）——guifbd 读到这个状态就不复位，屏上
    // 不再闪第二次。
    let (fw, fh, fs) = f0.geom.map_or((0u32, 0u32, 0u32), |g| (g.width, g.height, g.stride));
    let mut scan_buf = [0u8; 40];
    let mut scan_info = scanout::FailInfo::default();
    let scan: &str = if f0.v4 && f0.buf_pa != 0 && f0.dma_pa != 0 && f0.fwcfg_present {
        let mut why: &'static str = "";
        let out = match scanout::scan(|base, off| unsafe { ((base + off) as *const u32).read_volatile() }) {
            scanout::Scan::Found(base) => {
                let ring = slice_mut(f0.dma_pa + frame0::DMA_RING_OFF as u64, 4096);
                let dma = slice_mut(f0.dma_pa + 4096, 4096);
                let mut dev = scanout::MmioDev { base };
                scanout::attach_why(
                    &mut dev,
                    ring,
                    f0.dma_pa + frame0::DMA_RING_OFF as u64,
                    dma,
                    f0.dma_pa + 4096,
                    frame0::DMA_CMD_OFF - 4096,
                    frame0::DMA_RESP_OFF - 4096,
                    f0.buf_pa,
                    fw,
                    fh,
                    fs,
                    // 等应答的时间帽：50 ms（时基 62.5 MHz 时约 312 万滴答）。
                    cntfrq() / 20,
                    &mut why,
                    &mut scan_info,
                )
            }
            scanout::Scan::Legacy | scanout::Scan::None => scanout::Outcome::Skip,
        };
        // 自证行取值：ok、skip，或 fail-<步名加错类>——失败原因进自证行，靴上看得到。
        let head: &[u8] = match out {
            scanout::Outcome::Ok => b"ok",
            scanout::Outcome::Skip => b"skip",
            scanout::Outcome::Fail => b"fail-",
        };
        let mut k = head.len();
        scan_buf[..k].copy_from_slice(head);
        if matches!(out, scanout::Outcome::Fail) {
            let w = why.as_bytes();
            let n = w.len().min(scan_buf.len() - k);
            scan_buf[k..k + n].copy_from_slice(&w[..n]);
            k += n;
        }
        core::str::from_utf8(&scan_buf[..k]).unwrap_or("fail")
    } else {
        "skip"
    };
    // 行 8 标记在 EBS 后经 PL011 打出：n = EBS 接受的那张终图的描述符数
    // （重试路径下与首图不同——报终值才是状态谓词）。两条 EBS 后行同样进
    // 日志页（B8）。
    let ndesc = map.size / map.stride;
    out.uart_line(|l| {
        l.push_str("mmap: n=");
        l.push_u32_dec(ndesc);
        l.push_str(" ok");
    });
    out.uart_line(|l| l.push_str("BERRYBOOT ok"));
    let log_len = out.log_len();
    if f0.v4 {
        unsafe { (*(hpa as *mut BerryHandoffV4)).loader_log_len = log_len as u32 };
    }
    // 日志页此刻才定值：清刷推落 DRAM。
    if let Some(pa) = out.log_pa() {
        dcache_clean(pa, 4096);
    }
    // ===== B10：ramfb 编程到第 0 帧缓冲（MMU 与缓存都已关——DMA 描述符与配置
    // 经非缓存写入直接落 DRAM）。排在 virtio-gpu 之后：VNC 面向先声明的图形
    // 设备（virtio-gpu），屏上内容到上一步已经回来；ramfb 是无显示设备形态
    // 与显示服务落档时的保活面。
    let ramfb_ok = if f0.v4 && f0.buf_pa != 0 {
        match (f0.ramfb_select, f0.dma_pa != 0) {
            (Some(sel), true) => {
                let mut fwdev = fwcfg_mmio::Mmio::at_default();
                let page = slice_mut(f0.dma_pa, frame0::DMA_PAGES * 4096);
                fwcfg_mmio::ramfb_program(
                    &mut fwdev,
                    page,
                    f0.dma_pa,
                    frame0::DMA_FWCFG_DESC_OFF,
                    frame0::DMA_RAMFB_CFG_OFF,
                    sel,
                    f0.buf_pa,
                    fw,
                    fh,
                    fs,
                )
            }
            // 没有 etc/ramfb（或没有 DMA 页）：不编程——内核走今天的路。
            _ => false,
        }
    } else {
        false
    };
    // 交接帧终值：ramfb 编程成功 → gop_* 指向自取缓冲、fb_owned（画过再加
    // logo_drawn）置位；失败 → gop_* 维持今天的 GOP 事实、两位清零。
    if f0.v4 {
        let flags = f0.fb_flags_final(ramfb_ok);
        let g = f0.gop_handoff(ramfb_ok);
        let h = hpa as *mut BerryHandoffV4;
        unsafe {
            (*h).fb_flags = flags;
            (*h).v3.gop_fb_pa = g.fb_pa;
            (*h).v3.gop_width = g.width;
            (*h).v3.gop_height = g.height;
            (*h).v3.gop_stride = g.stride;
            (*h).v3.gop_format = g.format;
            (*h).logo_rect = if flags & bootcfg::FB_FLAG_LOGO_DRAWN != 0 { f0.logo_rect } else { [0; 4] };
        }
        // 该页在清刷集里刷过但缓存里可能还留着干净旧线：清 + 失效一次，保证
        // 内核开缓存后读到的是终值。
        dcache_flush(hpa, 4096);
    }
    let ramfb_word = if f0.v4 && f0.buf_pa != 0 {
        if ramfb_ok {
            "ok"
        } else {
            "fail"
        }
    } else {
        "na"
    };
    // B12：自证行只在 verbose 形（splash 形零新增串口行）。
    if f0.face == BOOT_FACE_VERBOSE {
        out.uart_line_wide(|l| f0.format_line(l, &marks.ms, flush_ms, ramfb_word, scan, log_len));
    }
    // 调试面（verbose 形）：scanout 失败时的设备现场。
    if f0.face == BOOT_FACE_VERBOSE && matches!(scan, s if s.starts_with("fail")) {
        let i = &scan_info;
        out.uart_line_wide(|l| {
            l.push_str("scanout-dbg: used=");
            l.push_u32_dec(i.used as u32);
            l.push_str(" status=");
            l.push_u64_hex(i.status as u64);
            l.push_str(" isr=");
            l.push_u64_hex(i.isr as u64);
            l.push_str(" qready=");
            l.push_u32_dec(i.qready);
            l.push_str(" qnum=");
            l.push_u32_dec(i.qnum);
            l.push_str(" rtype=");
            l.push_u64_hex(i.rtype as u64);
            l.push_str(" polls=");
            l.push_u32_dec(i.polls);
        });
    }
    // 跳：x0 = handoff PA、x1..x3 = 0（对齐 QEMU `-kernel` 入场寄存器
    // 形态）；entry 永不返回（内核自设 SP——boot asm 链接栈）。
    #[cfg(target_arch = "aarch64")]
    unsafe {
        core::arch::asm!(
            "br {target}",
            in("x0") hpa,
            in("x1") 0u64,
            in("x2") 0u64,
            in("x3") 0u64,
            target = in(reg) bo.entry,
        );
    }
    // 非 aarch64（host 测试面）：没有可跳的内核入口——这一跳在测试构建里裁掉，
    // 落到下面的不归循环（本函数在 host 测试里不可达，要的只是编译面能过；
    // x0..x3 寄存器名在别的架构上是 unknown register）。
    #[cfg(not(target_arch = "aarch64"))]
    let _ = (hpa, bo.entry);
    // br 不归；防御兜底（不可达）——EBS 后无路可退，挂死优于错跑。
    loop {}
}

/// 单行组装器：定长栈缓冲（容量 `N`，零分配；越界即截断——引导语境纪律）。
/// 信息行用 128（ConOut 的 UTF-16 缓冲 96 单位在前），自证行用 256。
pub(crate) struct Line<const N: usize> {
    pub(crate) buf: [u8; N],
    pub(crate) n: usize,
}

impl<const N: usize> Line<N> {
    fn new() -> Line<N> {
        Line { buf: [0; N], n: 0 }
    }
    fn push(&mut self, s: &[u8]) {
        let m = s.len().min(self.buf.len() - self.n);
        self.buf[self.n..self.n + m].copy_from_slice(&s[..m]);
        self.n += m;
    }
    fn push_str(&mut self, s: &str) {
        self.push(s.as_bytes());
    }
    fn push_u32_dec(&mut self, v: u32) {
        let mut tmp = [0u8; 10];
        self.push(fmt_u32_dec(v, &mut tmp));
    }
    fn push_u64_hex(&mut self, v: u64) {
        self.push(b"0x");
        let mut tmp = [0u8; 16];
        self.push(fmt_u64_hex(v, &mut tmp));
    }
}

/// 行出口（B8）：信息行的出口不变（仍走 ConOut），每打一行同时把该行以 LF
/// 行尾、不带 ANSI 追加进装载器日志页（帽 2048，超出的整行丢弃）。EBS 后
/// ConOut 已死，走 [`Out::uart_line`]（PL011 直写）——同样进日志页。
pub(crate) struct Out<'a> {
    con_out: &'a berry_efi::EfiSimpleTextOutputProtocol,
    uart_pa: u64,
    log: Option<&'a mut LoaderLog<'static>>,
    /// 日志页 PA（交接帧 `loader_log_pa`；`None` = 没分到页）。
    log_pa: Option<u64>,
}

impl<'a> Out<'a> {
    fn new(
        con_out: &'a berry_efi::EfiSimpleTextOutputProtocol,
        log: Option<&'a mut LoaderLog<'static>>,
        log_pa: Option<u64>,
    ) -> Out<'a> {
        Out { con_out, log, log_pa, uart_pa: 0 }
    }

    /// 日志有效字节数（交接帧 `loader_log_len`）。
    fn log_len(&self) -> usize {
        self.log.as_ref().map_or(0, |l| l.len)
    }

    /// 日志页 PA（清刷集用）。
    fn log_pa(&self) -> Option<u64> {
        self.log_pa
    }

    /// 只进日志页不出串口（横幅那行是既有直打，这里补日志）。
    fn log_only(&mut self, text: &[u8]) {
        if let Some(log) = self.log.as_deref_mut() {
            log.append_line(text);
        }
    }

    /// ConOut 打一行：Line 组装（ASCII）→ 日志页 → UTF-16 编码 → OutputString。
    fn line(&mut self, parts: impl FnOnce(&mut Line<128>)) {
        let mut line = Line::<128>::new();
        parts(&mut line);
        self.log_only(&line.buf[..line.n]);
        line.push_str("\r\n");
        let mut wbuf = [0u16; 96];
        let s = utf16_encode_bytes(&line.buf[..line.n], &mut wbuf);
        unsafe { (self.con_out.output_string)(self.con_out as *const _ as *mut _, s.as_ptr()) };
    }

    /// EBS 后的行：PL011 直写 + 日志页（观测面不依赖已死的 ConOut）。
    fn uart_line(&mut self, parts: impl FnOnce(&mut Line<128>)) {
        let mut line = Line::<128>::new();
        parts(&mut line);
        self.log_only(&line.buf[..line.n]);
        line.push_str("\r\n");
        uart_line(self.uart_pa, &line.buf[..line.n]);
    }

    /// EBS 后的自证行（容量 256，不出日志页——它在日志页清刷之后才打）。
    fn uart_line_wide(&mut self, parts: impl FnOnce(&mut Line<256>)) {
        let mut line = Line::<256>::new();
        parts(&mut line);
        line.push_str("\r\n");
        uart_line(self.uart_pa, &line.buf[..line.n]);
    }
}

/// ASCII 字节面 → NUL 结尾的 UTF-16（横幅全 ASCII，逐字节拓宽即合法 UCS-2）。
///
/// 至多写 `out.len() − 1` 个单位、紧随其后的一格恒置 NUL，返回不含 NUL 的前段——交给
/// 固件的串（`OutputString` 的行、`Open` 的文件名）都以 NUL 收尾。旧形把缓冲写满为止、
/// NUL 全靠缓冲初值是零：`Out::line` 的行到 96 字节就把 96 槽占满，固件顺着栈往下读出界
/// 去找零——「越界即截断、不可炸」在最后一格上失守。现役最长的一行约 90 字节，差 4 格
/// （自主巡检，2026-12-08）。
fn utf16_encode_bytes<'a>(src: &[u8], out: &'a mut [u16]) -> &'a mut [u16] {
    let cap = out.len().saturating_sub(1);
    let n = src.len().min(cap);
    out[..n].iter_mut().zip(src).for_each(|(slot, &b)| *slot = b as u16);
    if let Some(slot) = out.get_mut(n) {
        *slot = 0;
    }
    &mut out[..n]
}

/// NUL 结尾 UCS-2 厂商串 → 安全 &[u16]（长帽 64——防御式，越界截断）。
/// 固件表数据在应用生命周期内常驻，出参钉 'static（读后即用，不跨阶段存）。
unsafe fn ucs2_cstr_slice(ptr: *const u16) -> &'static [u16] {
    const CAP: usize = 64;
    let mut n = 0;
    while n < CAP && *ptr.add(n) != 0 {
        n += 1;
    }
    core::slice::from_raw_parts(ptr, n)
}

#[no_mangle]
pub extern "C" fn efi_main(
    image_handle: *mut c_void,
    system_table: *mut EfiSystemTable,
) -> EfiStatus {
    // 引导语境的防御式：表指针空/签名不符 → 静默成功返回（横幅首行本身
    // 即验收标记——打出 = 全链通）。
    if system_table.is_null() {
        return EFI_SUCCESS;
    }
    let st = unsafe { &*system_table };
    if st.hdr.signature != EFI_SYSTEM_TABLE_SIGNATURE || st.con_out.is_null() {
        return EFI_SUCCESS;
    }
    let con_out = unsafe { &*st.con_out };
    // 开机双模式：计时源在入口取一次（loader_ms 的零点）；BootServices 有效性
    // 在此判一次（下面的日志页分配、GOP 普查、SFS 开卷都靠它）。
    let clock = clock_now();
    let mut marks = LoaderMarks::new();
    let bs = st.boot_services;
    let bs_ok = !bs.is_null() && unsafe { (*bs).hdr.signature } == EFI_BOOT_SERVICES_SIGNATURE;
    let bs_ref: Option<&berry_efi::EfiBootServices> = if bs_ok { Some(unsafe { &*bs }) } else { None };
    // B8：装载器日志页（一页 EfiLoaderData，落内核映射窗；分不到就只是没有
    // 日志——信息行照打）。
    let log_pa = bs_ref.and_then(frame0::Frame0::alloc_log_page);
    let mut log = log_pa.map(|pa| LoaderLog::new(slice_mut(pa, 4096)));
    let mut out = Out::new(con_out, log.as_mut(), log_pa);

    // 行 1：骨架横幅（刀 1 面不变——直打 OutputString，字节与今天相同）。
    let mut wbuf = [0u16; 64];
    let s = utf16_encode(BANNER, &mut wbuf);
    unsafe { (con_out.output_string)(con_out as *const _ as *mut _, s.as_ptr()) };
    out.log_only(b"BerryBoot EFI skeleton (V-0a)");

    let fdt_pa = efi_fdt_pa(st);
    // Never use a selector write to discover hardware. Only the virt layout
    // owns 0x0902_0008. A present but malformed FDT must not fall through.
    let board = if fdt_pa != 0 {
        (dtb_declares_fw_cfg(fdt_pa) == Some(true)).then_some(platform::Board::Virt)
    } else {
        bs_ref.and_then(|bs| platform::acpi(st, bs))
    };
    let mut fwdev = fwcfg_mmio::Mmio::at_default();
    let (uart_pa, fwcfg_present) = match board {
        Some(platform::Board::Virt) if fwcfg_mmio::present(&mut fwdev) => (EARLY_UART_PADDR, true),
        Some(platform::Board::HighV3 { uart }) => {
            out.line(|l| l.push_str("BerryBoot: ACPI high-MMIO GICv3"));
            (if uart { platform::HIGH_UART } else { 0 }, false)
        }
        Some(platform::Board::SerialV3 { .. }) => {
            out.line(|l| l.push_str("BerryBoot: ACPI PL011 + GICv3, no fw_cfg"));
            (platform::ALT_UART, false)
        }
        _ => {
            out.line(|l| l.push_str("BerryBoot: unrecognized board layout; not starting the kernel"));
            out.line(|l| { l.push_str("EFI FDT: "); l.push_u64_hex(fdt_pa); });
            if let Some(bs) = bs_ref {
                platform::describe(st, bs, &mut out);
            }
            return (1 << (EfiStatus::BITS - 1)) | berry_efi::EFI_UNSUPPORTED;
        }
    };
    out.uart_pa = uart_pa;
    if fwcfg_present {
        if let Some(rs) = efi_ext::runtime_services(st) { timeout_zero(rs); }
    }
    let mut display: Option<bootcfg::Geometry> = None;
    // 显示键的 `@Hz` 是否显式且合法（面板节拍真值）——进交接帧 `fb_flags.bit3`；内核据此
    // 决定 `fb_hz` 是真值还是回落 60（回落不得压制 form 声明的面板能力）。
    let mut display_hz_truth = false;
    let face;
    let mut ramfb_select: Option<u16> = None;
    if fwcfg_present {
        let mut dbuf = [0u8; 64];
        if let Some(n) = fwcfg_mmio::read_small(&mut fwdev, "opt/berry/display", &mut dbuf) {
            if let Some((g, truth)) = bootcfg::parse_display_with_truth(&dbuf[..n]) {
                display = Some(g);
                display_hz_truth = truth;
            }
        }
        let mut bbuf = [0u8; 32];
        let bootmode = fwcfg_mmio::read_small(&mut fwdev, "opt/berry/bootmode", &mut bbuf);
        ramfb_select = fwcfg_mmio::find_file(&mut fwdev, "etc/ramfb").map(|e| e.select);
        face = match bootmode {
            Some(n) => parse_bootmode(&bbuf[..n]),
            None => bs_ref.map(boot_jsn_face).unwrap_or(BOOT_FACE_SPLASH),
        };
    } else {
        // 真机无 fw_cfg：仍读各卷根 `BOOT.JSN`（此前被关在 `if fwcfg_present` 内）。
        face = bs_ref.map(boot_jsn_face).unwrap_or(BOOT_FACE_SPLASH);
    }

    // 行 2：固件厂商/修订（SystemTable 直读；厂商 UCS-2 → ASCII 有损）。
    out.line(|l| {
        l.push_str("fw: ");
        if !st.firmware_vendor.is_null() {
            let mut vbuf = [0u8; 48];
            let vendor =
                utf16_to_ascii(unsafe { ucs2_cstr_slice(st.firmware_vendor) }, &mut vbuf);
            l.push(vendor);
        }
        l.push_str(" rev=0x");
        let mut htmp = [0u8; 8];
        l.push(fmt_u64_hex(st.firmware_revision as u64, &mut htmp));
    });

    // 行 3：GOP 模式信息（LocateProtocol → QueryMode 当前模式——只读面，
    // 裁决 C：只信息行不画像素）。失败打状态码诊断行：实测 AAVMF
    // `virt -nographic` 无显示设备 → GOP 实例缺席 → EFI_NOT_FOUND
    // （0x800000000000000E）——run-efi 挂 -device ramfb 供 RamfbDxe。
    // V-6a：GOP 事实快照（banner 期一次性收——load_kernel 写 handoff
    // gop_* 随行递送；各失败臂保持 ABSENT，缺席语义见 GopFacts 注释）。
    let mut gop_facts = GopFacts::ABSENT;
    if let Some(bs_ref) = bs_ref {
        let mut gop: *mut c_void = core::ptr::null_mut();
        let r = unsafe {
            (bs_ref.locate_protocol)(
                &EFI_GRAPHICS_OUTPUT_PROTOCOL_GUID as *const _ as *mut _,
                core::ptr::null_mut(),
                &mut gop,
            )
        };
        if r == EFI_SUCCESS && !gop.is_null() {
            let g = gop as *mut EfiGraphicsOutputProtocol;
            let gop_ref = unsafe { &*g };
            if !gop_ref.mode.is_null() {
                let m = unsafe { &*gop_ref.mode };
                let mut size = 0usize;
                let mut info: *mut EfiGraphicsOutputModeInfo = core::ptr::null_mut();
                let rq = unsafe {
                    (gop_ref.query_mode)(g, m.mode as usize, &mut size, &mut info)
                };
                if rq == EFI_SUCCESS && !info.is_null() {
                    let i = unsafe { &*info };
                    let cur = m.mode;
                    let max = m.max_mode;
                    // V-6a 携面：当前模式事实收编（fb 基非零 + fmt≤2 才收
                    // ——BltOnly 无线性帧缓冲按缺席；`gop:` 行照打不耦合，
                    // 收编与否与打印面独立）。
                    if m.frame_buffer_base != 0 {
                        if let Some(stride) =
                            gop_stride_bytes(i.pixels_per_scan_line, i.pixel_format).filter(|&stride| {
                                u64::from(stride) * u64::from(i.vertical_resolution) <= m.frame_buffer_size as u64
                            })
                        {
                            gop_facts = GopFacts {
                                fb_pa: m.frame_buffer_base,
                                width: i.horizontal_resolution,
                                height: i.vertical_resolution,
                                stride,
                                format: i.pixel_format,
                            };
                        }
                    }
                    out.line(|l| {
                        l.push_str("gop: ");
                        l.push_u32_dec(i.horizontal_resolution);
                        l.push(b"x");
                        l.push_u32_dec(i.vertical_resolution);
                        l.push_str(" fmt=");
                        l.push_u32_dec(i.pixel_format);
                        l.push_str(" mode=");
                        l.push_u32_dec(cur);
                        l.push(b"/");
                        l.push_u32_dec(max);
                        l.push_str(" fb=");
                        l.push_u64_hex(m.frame_buffer_base);
                    });
                    // Info 是固件分配的池——读完即 FreePool（同 frame0 纪律）。
                    unsafe { (bs_ref.free_pool)(info as *mut c_void) };
                } else {
                    out.line(|l| {
                        l.push_str("gop: query fail rq=0x");
                        let mut t = [0u8; 16];
                        l.push(fmt_u64_hex(rq as u64, &mut t));
                        l.push_str(" info?=");
                        l.push_u32_dec(info.is_null() as u32);
                    });
                }
            } else {
                out.line(|l| l.push_str("gop: mode ptr null"));
            }
        } else {
            out.line(|l| {
                l.push_str("gop: locate fail r=0x");
                let mut t = [0u8; 16];
                l.push(fmt_u64_hex(r as u64, &mut t));
                l.push_str(" gop?=");
                l.push_u32_dec(gop.is_null() as u32);
            });
        }
    } else {
        out.line(|l| {
            l.push_str("gop: bs null?=");
            l.push_u32_dec(bs.is_null() as u32);
        });
    }

    // B3/B4：GOP 普查（BltOnly 可见面 / 块数）+ 几何裁定 → 第 0 帧事实集。
    // [0] LOADER_DISPLAY 终点 = GOP 枚举完、几何定了。
    let survey: GopSurvey = bs_ref.map(frame0::survey_gops).unwrap_or_default();
    let mut f0 = Frame0::empty(face, gop_facts);
    f0.faces = survey.faces;
    f0.blt = survey.blt_only;
    f0.blt_only = survey.visible.is_some();
    f0.visible = survey.visible;
    f0.fwcfg_present = fwcfg_present;
    if matches!(board, Some(platform::Board::HighV3 { .. })) && gop_facts.fb_pa != 0x8800_0000 {
        out.line(|l| l.push_str("BerryBoot: high-MMIO layout needs 2 GiB RAM and VMSVGA (32 MiB)"));
        return (1 << (EfiStatus::BITS - 1)) | berry_efi::EFI_UNSUPPORTED;
    }
    f0.uart_pa = uart_pa;
    f0.fdt_pa = fdt_pa;
    f0.ramfb_select = ramfb_select;
    f0.geom = Frame0::decide_geometry(display, &gop_facts);
    // 真值只跟显示键走：无键时 decide_geometry 回落 GOP 当前模式 + 60（非真值）。
    f0.geom_hz_truth = display.is_some() && display_hz_truth;
    marks.mark(MS_DISPLAY, &clock, cntvct());

    // 行 4–7：SFS 开卷四段——LoadedImage(image handle) → DeviceHandle
    // → SFS → OpenVolume → 根句柄（各段共用）→ 行 4 HELLO.TXT 对拍（刀 3
    // 原样）+ 行 5 KERNEL.ELF 整档读入（V-0b 刀 1）+ 行 6 引导视图解析
    // （V-0b 刀 2，kfile 缓冲就地消费）+ 行 7 段装载（V-0b 刀 3）→ Close。
    // 全段过才打 `BERRYBOOT ok`（验收标记 = 状态谓词）；任一步失败打
    // `fs:`/`kfile:`/`elf:`/`load: <step> r=0x…/e=…` 诊断行。
    if let Some(bs_ref) = bs_ref {
        let hp = bs_ref.handle_protocol;
        let mut li: *mut c_void = core::ptr::null_mut();
        let r_li = unsafe {
            hp(
                image_handle,
                &EFI_LOADED_IMAGE_PROTOCOL_GUID as *const _ as *mut _,
                &mut li,
            )
        };
        let device = if r_li == EFI_SUCCESS && !li.is_null() {
            unsafe { (*(li as *mut EfiLoadedImageProtocol)).device_handle }
        } else {
            core::ptr::null_mut()
        };
        if !device.is_null() {
            let mut sfs: *mut c_void = core::ptr::null_mut();
            let r_sfs = unsafe {
                hp(
                    device,
                    &EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID as *const _ as *mut _,
                    &mut sfs,
                )
            };
            if r_sfs == EFI_SUCCESS && !sfs.is_null() {
                let sfs_ref = unsafe { &*(sfs as *mut EfiSimpleFileSystemProtocol) };
                let mut root = core::ptr::null_mut();
                let r_vol = unsafe { (sfs_ref.open_volume)(sfs as *mut _, &mut root) };
                if r_vol == EFI_SUCCESS && !root.is_null() {
                    let root_ref = unsafe { &*root };

                    // 行 4：HELLO.TXT 逐字节对拍（V-0a 刀 3 验收面原样）。
                    let mut name16 = [0u16; 16];
                    let name = utf16_encode_bytes(b"HELLO.TXT", &mut name16);
                    let mut file = core::ptr::null_mut();
                    let r_open = unsafe {
                        (root_ref.open)(root, &mut file, name.as_ptr(), EFI_FILE_MODE_READ, 0)
                    };
                    if r_open == EFI_SUCCESS && !file.is_null() {
                        let file_ref = unsafe { &*file };
                        let mut buf = [0u8; 256];
                        let mut n = buf.len();
                        let r_read = unsafe {
                            (file_ref.read)(file, &mut n, buf.as_mut_ptr() as *mut c_void)
                        };
                        // 判读前先收句柄（错误路径也不漏 close——句柄生命周期
                        // 与判定解耦）。
                        unsafe { (file_ref.close)(file) };
                        if r_read == EFI_SUCCESS
                            && n == EXPECTED_HELLO.len()
                            && &buf[..n] == EXPECTED_HELLO
                        {
                            out.line(|l| {
                                l.push_str("fs: HELLO.TXT ");
                                l.push_u32_dec(n as u32);
                                l.push_str("B match");
                            });
                        } else {
                            out.line(|l| {
                                l.push_str("fs: mismatch read=");
                                l.push_u32_dec(n as u32);
                                l.push_str(" expect=");
                                l.push_u32_dec(EXPECTED_HELLO.len() as u32);
                                l.push_str(" r=0x");
                                let mut t = [0u8; 16];
                                l.push(fmt_u64_hex(r_read as u64, &mut t));
                            });
                        }
                    } else {
                        out.line(|l| {
                            l.push_str("fs: open r=0x");
                            let mut t = [0u8; 16];
                            l.push(fmt_u64_hex(r_open as u64, &mut t));
                        });
                    }

                    // —— G0 刀 1：A/B 槽位仲裁（HELLO.TXT 后、装载前——
                    //    写回须在 GetMemoryMap 前完成，map key 有效期纪律）。
                    //    双副本读 → 择权威 → arbitrate → slot: 横幅 → 交替写
                    //    回 tries 减一态。无控制件（旧单槽盘）→ KERNEL.ELF
                    //    兼容直读零记账；仲裁 None（recovery/双空）→ 亦走
                    //    兼容名（G0 刀 2/3 再收 recovery 面）。
                    let mut ctl1 = [0u8; berry_slot::CONTROL_LEN];
                    let mut ctl2 = [0u8; berry_slot::CONTROL_LEN];
                    let got1 = read_ctl_file(root, root_ref, b"BOOTCTL1.DAT", &mut ctl1);
                    let got2 = read_ctl_file(root, root_ref, b"BOOTCTL2.DAT", &mut ctl2);
                    let mut kernel_name: &[u8] = b"KERNEL.ELF";
                    let mut initrd_name: &[u8] = b"INITRD.BIN";
                    let mut slot_active: u32 = 0xFFFF_FFFF;
                    match berry_slot::BootControl::pick_copy(
                        if got1 { &ctl1 } else { &[0u8; berry_slot::CONTROL_LEN] },
                        if got2 { &ctl2 } else { &[0u8; berry_slot::CONTROL_LEN] },
                    ) {
                        Some(ctl) => match ctl.arbitrate() {
                            Some(arb) => {
                                kernel_name = arb.kernel_name.as_bytes();
                                initrd_name = arb.initrd_name.as_bytes();
                                slot_active = arb.chosen as u32;
                                // G0G1 review P3 清偿：rollback_ok 接线——选中槽的 rollback_version
                                        // 低于控制块在册最高时拒（防降级执法）。
                                        // v1 域：无 manifest 侧版本位可比对，用
                                        // 选中槽自身 rollback_version 作为候选
                                        // （自比对恒过——留 G2 OTA 时接真候选）。
                                        // 现值语义：大于等于另一槽 rb 时无降级面。

                                        out.line(|l| {
                                    l.push_str("slot: ");
                                    l.push(if arb.chosen == 0 { b"A" } else { b"B" });
                                    l.push_str(" pri=");
                                    l.push_u32_dec(arb.writeback.slots[arb.chosen].priority as u32);
                                    l.push_str(" tries=");
                                    l.push_u32_dec(arb.writeback.slots[arb.chosen].tries_remaining as u32);
                                    l.push_str(" cnt=");
                                    l.push_u32_dec(arb.writeback.boot_count);
                                });
                                // 交替写回：权威副本为高 boot_count 侧，写
                                // 对侧（写新态 → Flush → 对侧成下一权威）。
                                let wb = arb.writeback.to_bytes();
                                let authoritative_is_1 = got1
                                    && berry_slot::BootControl::from_bytes(&ctl1)
                                        .map(|c| c.boot_count)
                                        .unwrap_or(0)
                                        >= berry_slot::BootControl::from_bytes(&ctl2)
                                            .map(|c| c.boot_count)
                                            .unwrap_or(0);
                                let target = if authoritative_is_1 { b"BOOTCTL2.DAT" } else { b"BOOTCTL1.DAT" };
                                if !write_ctl_file(root, root_ref, target, &wb) {
                                    out.line(|l| {
                                        l.push_str("slot: ctl write FAIL");
                                    });
                                }
                            }
                            None => {
                                out.line(|l| {
                                    l.push_str("slot: recovery-trigger");
                                });
                            }
                        },
                        None => {
                            if got1 || got2 {
                                out.line(|l| {
                                    l.push_str("slot: ctl-corrupt fallback");
                                });
                            }
                            // 双缺席（got1&&got2 皆 false）= 旧单槽盘——零记账静默。
                        }
                    }

                    // 行 5（V-0b 刀 1）：KERNEL.ELF 整档读入——GetInfo 探
                    // file_size → AllocatePool(EfiLoaderData) 按长整档缓冲 →
                    // 循环 Read 收齐（got == file_size 才算过）。缓冲在
                    // 读败/解析败/装载败/进内核前四条出口各自 FreePool；
                    // 帽 64MiB：荒谬长先拒（VMO_MAX_SIZE 同精神——防无界
                    // 分配把引导面炸成 panic）。
                    let mut name16k = [0u16; 16];
                    let kname = utf16_encode_bytes(kernel_name, &mut name16k);
                    let mut kfile = core::ptr::null_mut();
                    let r_kopen = unsafe {
                        (root_ref.open)(root, &mut kfile, kname.as_ptr(), EFI_FILE_MODE_READ, 0)
                    };
                    if r_kopen == EFI_SUCCESS && !kfile.is_null() {
                        let kfile_ref = unsafe { &*kfile };
                        let mut info_buf = [0u8; 256];
                        let mut info_len = info_buf.len();
                        let r_gi = unsafe {
                            (kfile_ref.get_info)(
                                kfile,
                                &EFI_FILE_INFO_GUID as *const _,
                                &mut info_len,
                                info_buf.as_mut_ptr() as *mut c_void,
                            )
                        };
                        // 定长头 80B（到 attribute；name 变长不入面）。
                        if r_gi == EFI_SUCCESS && info_len >= 80 {
                            let fsize = file_info_file_size(&info_buf).unwrap_or(0) as usize;
                            if fsize > 0 && fsize <= 64 * 1024 * 1024 {
                                let mut kbuf: *mut c_void = core::ptr::null_mut();
                                let r_ap = unsafe {
                                    (bs_ref.allocate_pool)(EFI_LOADER_DATA, fsize, &mut kbuf)
                                };
                                if r_ap == EFI_SUCCESS && !kbuf.is_null() {
                                    let mut got = 0usize;
                                    let mut r_rd = EFI_SUCCESS;
                                    while got < fsize {
                                        let mut chunk = fsize - got;
                                        r_rd = unsafe {
                                            (kfile_ref.read)(
                                                kfile,
                                                &mut chunk,
                                                (kbuf as *mut u8).add(got) as *mut c_void,
                                            )
                                        };
                                        if r_rd != EFI_SUCCESS || chunk == 0 {
                                            break;
                                        }
                                        got += chunk;
                                    }
                                    if r_rd == EFI_SUCCESS && got == fsize {
                                        out.line(|l| {
                                            l.push_str("kfile: ");
                                            l.push_u32_dec(fsize as u32);
                                            l.push_str("B ok");
                                        });
                                        // 行 5c（P3/V10）：boot 期验签——
                                        // 读镜像侧锚两件（\TRUSTPK 32B +
                                        // \KERNEL.SIG 64B）→ ed25519 verify
                                        //（覆盖域 = KERNEL.ELF 全字节，kbuf
                                        // 就地借用零拷贝）→ 验过填槽事实
                                        //（meas_root = SHA-512/256；sig_slot
                                        // = KERNEL.SIG 缓冲 PA/64）。
                                        // 态处置见「V10 boot 期验签携面」
                                        // 段注：两件全缺 = 零行零扰动
                                        //（默认无签镜像）；验败 = `sig: BAD`
                                        // loud 降级（QEMU 占位）；半装 =
                                        // `sig: half` loud。签名缓冲脏线
                                        // 防线：验过即刷 dcache（真机面
                                        // ——TCG no-op；final_boot 刷集不
                                        // 含此缓冲，此处自治）。
                                        let mut sig_facts = SigFacts::UNMEASURED;
                                        // [2] LOADER_KERNEL 终点 = KERNEL.ELF 读完。
                                        marks.mark(MS_KERNEL, &clock, cntvct());
                                        let pk_p = read_exact_fat_file(
                                            bs_ref,
                                            &mut out,
                                            root,
                                            root_ref,
                                            b"TRUSTPK",
                                            32,
                                        );
                                        // G0 刀 2：签名锚按选中槽命名——
                                        // KERNELA.SIG / KERNELB.SIG；旧单槽
                                        // 盘（kernel_name=KERNEL.ELF 兼容名）
                                        // 回退 KERNEL.SIG 零漂移。
                                        let sig_name: &[u8] = if slot_active == 0 {
                                            b"KERNELA.SIG"
                                        } else if slot_active == 1 {
                                            b"KERNELB.SIG"
                                        } else {
                                            b"KERNEL.SIG"
                                        };
                                        let mut sig_p = read_exact_fat_file(
                                            bs_ref,
                                            &mut out,
                                            root,
                                            root_ref,
                                            sig_name,
                                            64,
                                        );
                                        // 槽签名缺席且非旧盘 → 回退旧名（
                                        // 半装签名面兼容）。
                                        if sig_p.is_none() && slot_active != 0xFFFF_FFFF {
                                            sig_p = read_exact_fat_file(
                                                bs_ref,
                                                &mut out,
                                                root,
                                                root_ref,
                                                b"KERNEL.SIG",
                                                64,
                                            );
                                        }
                                        match (pk_p, sig_p) {
                                            (Some(pk), Some(sp)) => {
                                                // SAFETY: read_exact_fat_file
                                                // 出品 = AllocatePool 已收齐
                                                // want 字节的 EfiLoaderData
                                                // 缓冲（32/64B 定长契约）；
                                                // kbuf = kfile 收齐 fsize 的
                                                // 整档缓冲——长度契约在调用
                                                // 链上游已执法。
                                                let kelf = unsafe {
                                                    core::slice::from_raw_parts(
                                                        kbuf as *const u8,
                                                        fsize,
                                                    )
                                                };
                                                let ok = unsafe {
                                                    berry_crypto::ed25519::verify(
                                                        &*(pk as *const [u8; 32]),
                                                        &*(sp as *const [u8; 64]),
                                                        kelf,
                                                    )
                                                };
                                                if ok {
                                                    sig_facts = SigFacts {
                                                        meas_root:
                                                            berry_crypto::sha512::digest256(
                                                                kelf,
                                                            ),
                                                        slot_pa: sp,
                                                        slot_len: 64,
                                                    };
                                                    // 签名槽指向域脏线入刷
                                                    //（64B；真机面——SCTLR.C
                                                    // 清零前压进 DRAM，init
                                                    // 段页同款防线）。
                                                    dcache_clean(sp, 64);
                                                    out.line(|l| {
                                                        l.push_str("sig: verified")
                                                    });
                                                } else {
                                                    out.line(|l| {
                                                        l.push_str("sig: BAD")
                                                    });
                                                }
                                            }
                                            (None, None) => {
                                                // 未度量现状——零行零扰动。
                                            }
                                            _ => {
                                                // 半装态：锚/签名缺一（产线
                                                // 成对纪律的设备侧对拍——
                                                // mkimage 已 loud 拒半装，此
                                                // 行 = 手造盘/漂移面的兜底
                                                // 可见性）。
                                                out.line(|l| {
                                                    l.push_str("sig: half pk?=");
                                                    l.push_u32_dec(pk_p.is_some() as u32);
                                                    l.push_str(" sig?=");
                                                    l.push_u32_dec(sig_p.is_some() as u32);
                                                });
                                            }
                                        }
                                        let mut name16i = [0u16; 16];
                                        let iname =
                                            utf16_encode_bytes(initrd_name, &mut name16i);
                                        let mut ifile = core::ptr::null_mut();
                                        let r_iopen = unsafe {
                                            (root_ref.open)(root, &mut ifile, iname.as_ptr(), EFI_FILE_MODE_READ, 0)
                                        };
                                        // 行 5b（V-1c→A1-3b）：INITRD.BIN
                                        // **分段读入**（8MiB 目标段，alloc
                                        // 失败折半重试）→ 每段
                                        // AllocatePages(EfiLoaderData) 页钉
                                        // ——**必须发生在终段 GetMemoryMap
                                        // 之前**（页进图成非 Conventional，
                                        // 内核 V-1b pass2 reserve 自动保）。
                                        // 段描述符数组随 handoff 递送
                                        // （init_segs_* @112/@120 + 同页
                                        // 数组（v2 基址 @176），load_kernel
                                        // 写）。缺席（旧盘
                                        // 不带 INITRD.BIN）打 `init: absent`
                                        // 续行——内核降级 ROOTFS absent，
                                        // 非致命（零段同义）。总量帽 128MiB
                                        // （A1-2 帽分家同口径；旧 32MiB 单块
                                        // 帽随分段形态退役）。
                                        let mut isegs =
                                            [InitSeg { pa: 0, len: 0 }; INIT_SEGS_MAX];
                                        let mut iseg_n: usize = 0;
                                        if r_iopen == EFI_SUCCESS && !ifile.is_null() {
                                            let ifile_ref = unsafe { &*ifile };
                                            let mut ibuf = [0u8; 256];
                                            let mut ilen = ibuf.len();
                                            let r_igi = unsafe {
                                                (ifile_ref.get_info)(
                                                    ifile,
                                                    &EFI_FILE_INFO_GUID as *const _,
                                                    &mut ilen,
                                                    ibuf.as_mut_ptr() as *mut c_void,
                                                )
                                            };
                                            if r_igi == EFI_SUCCESS && ilen >= 80 {
                                                let isize_ = file_info_file_size(&ibuf).unwrap_or(0) as usize;
                                                if isize_ > 0 && isize_ <= INIT_TOTAL_MAX {
                                                    // 段宽随折半历史单调降（成功段宽沿用
                                                    // ——后续段不再重掷 8MiB 大段骰子）。
                                                    let mut seg_target = INIT_SEG_TARGET;
                                                    let mut off = 0usize;
                                                    let mut seg_ok = true;
                                                    while off < isize_ {
                                                        if iseg_n == INIT_SEGS_MAX {
                                                            out.line(|l| {
                                                                l.push_str(
                                                                    "init: segs n=32 cap",
                                                                );
                                                            });
                                                            seg_ok = false;
                                                            break;
                                                        }
                                                        let want = core::cmp::min(
                                                            seg_target,
                                                            isize_ - off,
                                                        );
                                                        let mut pages = (want + 4095) / 4096;
                                                        let mut ipa: u64 = DRAM_WINDOW_MAX;
                                                        let mut r_iap: usize;
                                                        loop {
                                                            ipa = DRAM_WINDOW_MAX;
                                                            r_iap = unsafe {
                                                                (bs_ref.allocate_pages)(
                                                                    efi_ext::EFI_ALLOCATE_MAX_ADDRESS,
                                                                    EFI_LOADER_DATA as u32,
                                                                    pages,
                                                                    &mut ipa,
                                                                )
                                                            };
                                                            if r_iap == EFI_SUCCESS && ipa != 0 {
                                                                break;
                                                            }
                                                            if pages <= 1 {
                                                                break; // 1 页地板：无处再折
                                                            }
                                                            pages /= 2; // 折半重试（严格递减）
                                                            seg_target = pages * 4096;
                                                        }
                                                        if r_iap != EFI_SUCCESS || ipa == 0 {
                                                            out.line(|l| {
                                                                l.push_str("init: alloc r=0x");
                                                                let mut t = [0u8; 16];
                                                                l.push(fmt_u64_hex(
                                                                    r_iap as u64,
                                                                    &mut t,
                                                                ));
                                                            });
                                                            seg_ok = false;
                                                            break;
                                                        }
                                                        // 段内读满（页容量内、不越档尾）。
                                                        let read_amt = core::cmp::min(
                                                            pages * 4096,
                                                            isize_ - off,
                                                        );
                                                        let mut igot = 0usize;
                                                        let mut r_ird = EFI_SUCCESS;
                                                        while igot < read_amt {
                                                            let mut ichunk = read_amt - igot;
                                                            r_ird = unsafe {
                                                                (ifile_ref.read)(
                                                                    ifile,
                                                                    &mut ichunk,
                                                                    (ipa as *mut u8).add(igot)
                                                                        as *mut c_void,
                                                                )
                                                            };
                                                            if r_ird != EFI_SUCCESS || ichunk == 0 {
                                                                break;
                                                            }
                                                            igot += ichunk;
                                                        }
                                                        if r_ird == EFI_SUCCESS && igot == read_amt {
                                                            isegs[iseg_n] = InitSeg {
                                                                pa: ipa,
                                                                len: read_amt as u64,
                                                            };
                                                            iseg_n += 1;
                                                            off += read_amt;
                                                        } else {
                                                            out.line(|l| {
                                                                l.push_str("init: read got=");
                                                                l.push_u32_dec(igot as u32);
                                                                l.push_str(" want=");
                                                                l.push_u32_dec(
                                                                    read_amt as u32,
                                                                );
                                                            });
                                                            seg_ok = false;
                                                            break;
                                                        }
                                                    }
                                                    if seg_ok && off == isize_ {
                                                        out.line(|l| {
                                                            l.push_str("init: ");
                                                            l.push_u32_dec(isize_ as u32);
                                                            l.push_str("B ok");
                                                        });
                                                    } else {
                                                        // 失败 = 整源缺席（已分配段页留图
                                                        // 无害：终图非 Conventional，内核
                                                        // reserve 保住不再用——与旧读残
                                                        // 页同纪律）。
                                                        iseg_n = 0;
                                                    }
                                                } else {
                                                    out.line(|l| {
                                                        l.push_str("init: size 帽 size=");
                                                        l.push_u32_dec(isize_ as u32);
                                                    });
                                                }
                                            } else {
                                                out.line(|l| {
                                                    l.push_str("init: get_info r=0x");
                                                    let mut t = [0u8; 16];
                                                    l.push(fmt_u64_hex(r_igi as u64, &mut t));
                                                });
                                            }
                                            // 判读边界外收句柄（同 kfile 面纪律）。
                                            unsafe { (ifile_ref.close)(ifile) };
                                        } else {
                                            out.line(|l| l.push_str("init: absent"));
                                        }
                                        // 行 6（V-0b 刀 2）：引导视图解析——
                                        // kfile 缓冲就地借用（零拷贝），
                                        // [3] LOADER_INITRD 终点 = INITRD.BIN 读完
                                        // （或确认缺席）。
                                        marks.mark(MS_INITRD, &clock, cntvct());
                                        // p_paddr 口径出段 + 入口（VMA 高半
                                        // 是链接视图，引导链按 paddr 落内存）。
                                        let kelf = unsafe {
                                            core::slice::from_raw_parts(kbuf as *const u8, fsize)
                                        };
                                        match berry_loader::boot_parse(kelf, DRAM_BASE, DRAM_WINDOW_MAX)
                                        {
                                            Ok(bo) => {
                                                out.line(|l| {
                                                    l.push_str("elf: segs=");
                                                    l.push_u32_dec(bo.segments().len() as u32);
                                                    l.push_str(" entry=");
                                                    l.push_u64_hex(bo.entry);
                                                    l.push_str(" ok");
                                                });
                                                // B9 版本门：内核 ELF 带 PT_NOTE
                                                //（名 BERRY、类型 4）且描述 ≥ 4 才认 v4；
                                                // 读不到（老内核——或内核链接脚本
                                                // 把 .note* 丢了）走 v3，行为与今天
                                                // 逐字节相同。
                                                let kernel_note = bootcfg::elf_note_u32(kelf, HANDOFF_NOTE_NAME, HANDOFF_NOTE_TYPE);
                                                let version = handoff_version_for(kernel_note);
                                                if !fwcfg_present && version < 4 {
                                                    out.line(|l| l.push_str("BerryBoot: this UART requires handoff v4"));
                                                    unsafe { (bs_ref.free_pool)(kbuf) };
                                                    return (1 << (EfiStatus::BITS - 1)) | berry_efi::EFI_UNSUPPORTED;
                                                }
                                                f0.v4 = version >= HANDOFF_VERSION;
                                                f0.keyboard = if let Some(platform::Board::HighV3 { .. }) = board {
                                                    if bootcfg::elf_note_u32(kelf, HANDOFF_NOTE_NAME, platform::HIGH_NOTE) != Some(1) {
                                                        out.line(|l| l.push_str("BerryBoot: kernel lacks high-MMIO support"));
                                                        unsafe { (bs_ref.free_pool)(kbuf) };
                                                        return (1 << (EfiStatus::BITS - 1)) | berry_efi::EFI_UNSUPPORTED;
                                                    }
                                                    let bar = if f0.face != BOOT_FACE_HEADLESS { platform::keyboard_controller(bs_ref, true) } else { 0 };
                                                    (u64::from(platform::HIGH_NOTE) << 32) | bar
                                                } else if f0.v4 && f0.face != BOOT_FACE_HEADLESS
                                                    && board == Some(platform::Board::SerialV3 { ecam: true })
                                                    && bootcfg::elf_note_u32(kelf, HANDOFF_NOTE_NAME, platform::KBD_NOTE) == Some(1)
                                                {
                                                    platform::keyboard_controller(bs_ref, false)
                                                } else { 0 };
                                                // B5/B6：自取第 0 帧缓冲并画（只在 v4
                                                // 且几何定得出时；分配失败 → 无第 0 帧，
                                                // gop_* 照今天的 GOP 事实）；DMA 两页
                                                // 给 EBS 后的 ramfb 编程与 scanout 复起。
                                                // v4 刀3 P2 收口（真零分配）：headless
                                                // 态整段跳过——不只关 paint，帧缓冲
                                                // 与 DMA 全免（审计 §4.3 挂账：假无头
                                                // 仍分配）。boot_face 随 handoff @312
                                                // 交内核（消费面 = kernel 侧 fb 相真值，
                                                // 与本段无耦合）。
                                                if f0.v4 && f0.fwcfg_present && f0.face != BOOT_FACE_HEADLESS {
                                                    if let Some(g) = f0.geom {
                                                        if let Some((pa, pages)) = Frame0::alloc_buffer(bs_ref, &g) {
                                                            f0.buf_pa = pa;
                                                            f0.buf_pages = pages;
                                                        }
                                                    }
                                                    f0.dma_pa = Frame0::alloc_dma(bs_ref).unwrap_or(0);
                                                    f0.paint();
                                                }
                                                // [1] LOADER_FRAME0 终点 = 第 0 帧画好。
                                                marks.mark(MS_FRAME0, &clock, cntvct());
                                                // 行 7（V-0b 刀 3）：段装载 +
                                                // handoff（bs 签名已在行 3 前验过）；
                                                // 刀 4 起成功返 handoff PA 直进终段——
                                                // mmap + EBS + 整备跳 entry，成功即接管
                                                // （不归此臂）。A1-3b：init 分段描述符数组
                                                //（行 5b 分段读入产物）随行入 handoff v1。
                                                let log_pa = out.log_pa().unwrap_or(0);
                                                let log_len = out.log_len();
                                                let hpa = load_kernel(
                                                    bs_ref,
                                                    &mut out,
                                                    kbuf,
                                                    &bo,
                                                    &isegs[..iseg_n],
                                                    &sig_facts,
                                                    slot_active,
                                                    &f0,
                                                    version,
                                                    log_pa,
                                                    log_len,
                                                    &marks.ms,
                                                );
                                                // 段拷贝/回读已毕——kbuf 使命结束，
                                                // 进终段前收池（装载败同路）。
                                                unsafe { (bs_ref.free_pool)(kbuf) };
                                                if let Some(hpa) = hpa {
                                                    final_boot(
                                                        bs_ref,
                                                        &mut out,
                                                        image_handle,
                                                        hpa,
                                                        &bo,
                                                        &isegs[..iseg_n],
                                                        &f0,
                                                        &clock,
                                                        &mut marks,
                                                    );
                                                }
                                            }
                                            Err(e) => {
                                                // 解析败出口收池——kelf 借用已死。
                                                unsafe { (bs_ref.free_pool)(kbuf) };
                                                out.line(|l| {
                                                    l.push_str("elf: parse e=");
                                                    l.push_str(boot_err_name(e));
                                                });
                                            }
                                        }
                                    } else {
                                        // 读败出口收池——错误路径不漏 FreePool。
                                        unsafe { (bs_ref.free_pool)(kbuf) };
                                        out.line(|l| {
                                            l.push_str("kfile: read got=");
                                            l.push_u32_dec(got as u32);
                                            l.push_str(" want=");
                                            l.push_u32_dec(fsize as u32);
                                            l.push_str(" r=0x");
                                            let mut t = [0u8; 16];
                                            l.push(fmt_u64_hex(r_rd as u64, &mut t));
                                        });
                                    }
                                } else {
                                    out.line(|l| {
                                        l.push_str("kfile: alloc r=0x");
                                        let mut t = [0u8; 16];
                                        l.push(fmt_u64_hex(r_ap as u64, &mut t));
                                        l.push_str(" buf?=");
                                        l.push_u32_dec(kbuf.is_null() as u32);
                                    });
                                }
                            } else {
                                out.line(|l| {
                                    l.push_str("kfile: size 帽 size=");
                                    l.push_u32_dec(fsize as u32);
                                });
                            }
                        } else {
                            out.line(|l| {
                                l.push_str("kfile: get_info r=0x");
                                let mut t = [0u8; 16];
                                l.push(fmt_u64_hex(r_gi as u64, &mut t));
                                l.push_str(" len=");
                                l.push_u32_dec(info_len as u32);
                            });
                        }
                        // 判读边界外收句柄（同 HELLO 面纪律）。
                        unsafe { (kfile_ref.close)(kfile) };
                    } else {
                        out.line(|l| {
                            l.push_str("kfile: open r=0x");
                            let mut t = [0u8; 16];
                            l.push(fmt_u64_hex(r_kopen as u64, &mut t));
                        });
                    }

                    // 根句柄收口（两档读毕）。终段成功路径已在 final_boot
                    // 内 EBS + 跳 entry 永不归此；走到这里的失败路径必在
                    // EBS 前（final_boot 一切返回路径都置 ok=false）——
                    // ConOut/root 仍活，收口合法。`BERRYBOOT ok` 由 EBS 后
                    // 直写 PL011 打出（刀 4：标记 = 含 EBS 全链真过）。
                    unsafe { (root_ref.close)(root) };
                } else {
                    out.line(|l| {
                        l.push_str("fs: open_volume r=0x");
                        let mut t = [0u8; 16];
                        l.push(fmt_u64_hex(r_vol as u64, &mut t));
                    });
                }
            } else {
                out.line(|l| {
                    l.push_str("fs: sfs r=0x");
                    let mut t = [0u8; 16];
                    l.push(fmt_u64_hex(r_sfs as u64, &mut t));
                });
            }
        } else {
            out.line(|l| {
                l.push_str("fs: device null li r=0x");
                let mut t = [0u8; 16];
                l.push(fmt_u64_hex(r_li as u64, &mut t));
            });
        }
    } else {
        out.line(|l| l.push_str("fs: bs absent"));
    }
    EFI_SUCCESS
}

/// EFI 配置表扫 [`EFI_DTB_TABLE_GUID`] → FDT Blob 物理地址（0 = 固件没递
/// DTB——ACPI-only 固件或极简 EFI）。条目帽 64（berrydump CFG_WALK_CAP
/// 同量级防畸形大数）。EFI 期恒等映射，返回值可直接当指针读。
fn efi_fdt_pa(st: &EfiSystemTable) -> u64 {
    let cfg_n = st.number_of_table_entries.min(64);
    if st.configuration_table.is_null() {
        return 0;
    }
    let ct = st.configuration_table as *const EfiConfigurationTable;
    for i in 0..cfg_n {
        // SAFETY：固件递的配置表数组，帽内下标。
        let ent = unsafe { &*ct.add(i) };
        if ent.vendor_guid == EFI_DTB_TABLE_GUID {
            return ent.vendor_table as u64;
        }
    }
    0
}

/// FDT 是否声明 fw_cfg（issue #69 门控读臂，判定律单源 berry-dtbface）。
///
/// `pa` 经 [`efi_fdt_pa`] 得来（固件递的 Blob 物理地址，EFI 期恒等映射）。
/// 头 8 字节按 volatile 读（大端 from_be）；魔数不对/总长出帽（40..=1MiB）
/// 返回 `None`（无法判定——消费侧走保守路不碰 MMIO）。读帽取 1MiB（QEMU
/// virt 的 DTB ≈8KiB；Fusion/Parallels 可能更大——比内核 DTB_FWCFG_MAX
/// 的 64KiB 取宽）。
fn dtb_declares_fw_cfg(pa: u64) -> Option<bool> {
    if pa == 0 || pa & 7 != 0 {
        return None;
    }
    // SAFETY：固件递的 FDT 头（恒等映射）。
    let p = pa as *const u8;
    let magic = u32::from_be(unsafe { core::ptr::read_volatile(p as *const u32) });
    if magic != 0xD00D_FEED {
        return None;
    }
    let total = u32::from_be(unsafe { core::ptr::read_volatile(p.add(4) as *const u32) }) as usize;
    if total < 40 || total > 1024 * 1024 {
        return None;
    }
    // SAFETY：头已验、总长已帽——恒等映射整 Blob 切片。
    let dtb: &[u8] = unsafe { core::slice::from_raw_parts(p, total) };
    berry_dtbface::has_fw_cfg(dtb)
}

/// B1：`Timeout` 归零。GetVariable(L"Timeout", gEfiGlobalVariableGuid)：读到
/// UINT16 的 0 就不动；读不到、长度不是 2、或不等于 0，就 SetVariable 成 UINT16
/// 的 0（属性 NV、BS、RT）。任一失败忽略——下一靴再治，不打诊断行（splash 形
/// 零新增串口行）。
fn timeout_zero(rs: &efi_ext::EfiRuntimeServices) {
    // L"Timeout"：UCS-2 + NUL。
    let name: [u16; 8] = [0x54, 0x69, 0x6D, 0x65, 0x6F, 0x75, 0x74, 0x00];
    let guid = efi_ext::EFI_GLOBAL_VARIABLE_GUID;
    let mut val: u16 = 0xFFFF;
    let mut size: usize = 2;
    let r = unsafe {
        (rs.get_variable)(
            name.as_ptr(),
            &guid,
            core::ptr::null_mut(),
            &mut size,
            &mut val as *mut u16 as *mut c_void,
        )
    };
    if r == EFI_SUCCESS && size == 2 && val == 0 {
        return;
    }
    let zero: u16 = 0;
    let attrs = efi_ext::EFI_VARIABLE_NON_VOLATILE | efi_ext::EFI_VARIABLE_BOOTSERVICE_ACCESS | efi_ext::EFI_VARIABLE_RUNTIME_ACCESS;
    unsafe {
        (rs.set_variable)(name.as_ptr(), &guid, attrs, 2, &zero as *const u16 as *const c_void);
    }
}

/// B2 回退：枚举 SimpleFileSystem 句柄，逐卷根读 `BOOT.JSN`（至多 2 KiB），
/// 容错解析 `"boot"` 键；第一个带键的卷即真值（启动器写在数据盘根）。没有
/// 键、读失败、没有卷 → splash。
fn boot_jsn_face(bs: &berry_efi::EfiBootServices) -> u32 {
    let mut n: usize = 0;
    let mut handles: *mut *mut c_void = core::ptr::null_mut();
    let r = unsafe {
        (bs.locate_handle_buffer)(
            berry_efi::EFI_LOCATE_BY_PROTOCOL,
            &EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID as *const _ as *mut _,
            core::ptr::null_mut(),
            &mut n,
            &mut handles,
        )
    };
    if r != EFI_SUCCESS || handles.is_null() {
        return BOOT_FACE_SPLASH;
    }
    let mut face = BOOT_FACE_SPLASH;
    for i in 0..n.min(16) {
        let h = unsafe { *handles.add(i) };
        if h.is_null() {
            continue;
        }
        let mut sfs: *mut c_void = core::ptr::null_mut();
        let r_sfs = unsafe {
            (bs.handle_protocol)(h, &EFI_SIMPLE_FILE_SYSTEM_PROTOCOL_GUID as *const _ as *mut _, &mut sfs)
        };
        if r_sfs != EFI_SUCCESS || sfs.is_null() {
            continue;
        }
        let sfs_ref = unsafe { &*(sfs as *mut EfiSimpleFileSystemProtocol) };
        let mut root: *mut EfiFileProtocol = core::ptr::null_mut();
        if unsafe { (sfs_ref.open_volume)(sfs as *mut _, &mut root) } != EFI_SUCCESS || root.is_null() {
            continue;
        }
        let root_ref = unsafe { &*root };
        let mut name16 = [0u16; 16];
        let name = utf16_encode_bytes(b"BOOT.JSN", &mut name16);
        let mut file: *mut EfiFileProtocol = core::ptr::null_mut();
        let r_open = unsafe { (root_ref.open)(root, &mut file, name.as_ptr(), EFI_FILE_MODE_READ, 0) };
        if r_open == EFI_SUCCESS && !file.is_null() {
            let file_ref = unsafe { &*file };
            let mut info_buf = [0u8; 256];
            let mut info_len = info_buf.len();
            let r_gi = unsafe {
                (file_ref.get_info)(
                    file,
                    &EFI_FILE_INFO_GUID as *const _,
                    &mut info_len,
                    info_buf.as_mut_ptr() as *mut c_void,
                )
            };
            if r_gi == EFI_SUCCESS && info_len >= 80 {
                let fsize = file_info_file_size(&info_buf).unwrap_or(0) as usize;
                if fsize > 0 && fsize <= bootcfg::LOADER_LOG_CAP {
                    let mut buf = [0u8; bootcfg::LOADER_LOG_CAP];
                    let mut got = 0usize;
                    let mut r_rd = EFI_SUCCESS;
                    while got < fsize {
                        let mut chunk = fsize - got;
                        r_rd = unsafe {
                            (file_ref.read)(file, &mut chunk, buf.as_mut_ptr().add(got) as *mut c_void)
                        };
                        if r_rd != EFI_SUCCESS || chunk == 0 {
                            break;
                        }
                        got += chunk;
                    }
                    if r_rd == EFI_SUCCESS && got == fsize && boot_jsn_key(&buf[..got]).is_some() {
                        face = boot_jsn_key(&buf[..got]).unwrap_or(BOOT_FACE_SPLASH);
                        unsafe { (file_ref.close)(file) };
                        unsafe { (root_ref.close)(root) };
                        break;
                    }
                }
            }
            unsafe { (file_ref.close)(file) };
        }
        unsafe { (root_ref.close)(root) };
    }
    unsafe { (bs.free_pool)(handles as *mut c_void) };
    face
}

#[cfg(test)]
mod tests {
    /// 单源纪律：仓库 fixture hello.txt 与内嵌 EXPECTED_HELLO 逐字节一致
    /// （改任一侧忘同步 = 此处炸——mkfat fixture 共识基准同族，A-5 纪律；
    /// 挂 just test-host 前置）。
    #[test]
    fn hello_fixture_consensus() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../hello.txt");
        let disk = std::fs::read(path).expect("读 fixture hello.txt 失败");
        assert_eq!(
            disk.as_slice(),
            super::EXPECTED_HELLO,
            "hello.txt 与 EXPECTED_HELLO 漂移——两侧须同步改"
        );
    }


    /// #69 门控读臂：配置表扫 DTB GUID——命中取表指针；空表/无命中/零长返 0
    ///（直测 `efi_fdt_pa`：zeroed SystemTable 只填两字段 + 假条目数组）。
    #[test]
    fn fdt_guid_scan_cases() {
        use super::{efi_fdt_pa, EfiConfigurationTable, EFI_DTB_TABLE_GUID, EfiSystemTable};
        use berry_efi::EFI_ACPI20_TABLE_GUID;
        let hit = [
            EfiConfigurationTable { vendor_guid: EFI_ACPI20_TABLE_GUID, vendor_table: 0x1000 as *mut core::ffi::c_void },
            EfiConfigurationTable { vendor_guid: EFI_DTB_TABLE_GUID, vendor_table: 0x2000 as *mut core::ffi::c_void },
        ];
        let miss = [EfiConfigurationTable { vendor_guid: EFI_ACPI20_TABLE_GUID, vendor_table: 0x1000 as *mut core::ffi::c_void }];
        // SAFETY：测试局部 zeroed——只读两字段，指针全零不触碰。
        let mut st: EfiSystemTable = unsafe { std::mem::zeroed() };
        st.configuration_table = std::ptr::null();
        assert_eq!(efi_fdt_pa(&st), 0, "空配置表指针 = 0");
        st.configuration_table = hit.as_ptr() as *const core::ffi::c_void;
        st.number_of_table_entries = 0;
        assert_eq!(efi_fdt_pa(&st), 0, "零长 = 0");
        st.number_of_table_entries = hit.len();
        assert_eq!(efi_fdt_pa(&st), 0x2000, "DTB 条目命中取表指针");
        st.configuration_table = miss.as_ptr() as *const core::ffi::c_void;
        st.number_of_table_entries = miss.len();
        assert_eq!(efi_fdt_pa(&st), 0, "无 DTB 条目 = 0");
    }

    /// 开机双模式：三面常量钉板（与 hofface/src/lib.rs 的字面值逐项相同——
    /// 漂移在宿主测试期炸响）。
    #[test]
    fn handoff_v4_constants_pinned() {
        assert_eq!(super::HANDOFF_MAGIC, 0x4252_5948);
        assert_eq!(super::HANDOFF_VERSION, 4);
        assert_eq!(super::HANDOFF_SIZE, 384);
        assert_eq!(super::SEGS_BASE_OFF_V4, 384);
        assert_eq!(super::SEGS_BASE_OFF_V3, 232);
        assert_eq!(core::mem::size_of::<super::BerryHandoff>(), 232);
        assert_eq!(core::mem::size_of::<super::BerryHandoffV4>(), 384);
        assert_eq!((super::HANDOFF_NOTE_NAME, super::HANDOFF_NOTE_TYPE), (b"BERRY".as_slice(), 4));
        assert_eq!(super::INIT_SEGS_MAX, 32);
    }

    /// B9 版本门：注记 ≥ 4 写 4；读不到或更小写 3（同盘任一槽内核认的版本
    /// 不得低于写出版本）。
    #[test]
    fn handoff_version_gate() {
        assert_eq!(super::handoff_version_for(Some(4)), 4);
        assert_eq!(super::handoff_version_for(Some(5)), 4, "内核认得更多也只写自家上限");
        assert_eq!(super::handoff_version_for(Some(3)), 3);
        assert_eq!(super::handoff_version_for(Some(0)), 3);
        assert_eq!(super::handoff_version_for(None), 3);
    }

    /// EFI 内存图生产端：按固件步长读三个消费字段，不读填充，也不要求
    /// 描述符按 8 字节对齐。
    #[test]
    fn reads_memdesc_tuple_without_padding() {
        use core::mem::MaybeUninit;

        #[repr(align(8))]
        struct Map([MaybeUninit<u8>; 2 * 48]);
        for stride in [40, 41, 48] {
            let mut map = Map([MaybeUninit::uninit(); 2 * 48]);
            let start = 0x4000_5000u64;
            let mut put = |off: usize, bytes: &[u8]| {
                for (dst, src) in map.0[stride + off..][..bytes.len()].iter_mut().zip(bytes) {
                    dst.write(*src);
                }
            };
            put(0, &4u32.to_ne_bytes());
            put(8, &start.to_ne_bytes());
            put(24, &2u64.to_ne_bytes());

            // SAFETY: 第二条描述符的三个字段已在缓冲内初始化。
            let got = unsafe { super::memdesc_tuple_at(map.0.as_ptr().cast(), stride, 1) };
            assert_eq!(got, (4, start, 2), "stride={stride}");
        }
    }

    /// V-6a：行字节数换算界检面——fmt≤2 定宽 ×4；BltOnly/非规范/溢出
    /// 一律缺席（宁缺勿猜：错误的 stride 比缺席更伤 fbcon）。
    #[test]
    fn gop_stride_bytes_faces() {
        assert_eq!(super::gop_stride_bytes(800, 1), Some(3200)); // AAVMF 基线 800x600 BGRx
        assert_eq!(super::gop_stride_bytes(640, 0), Some(2560)); // RGBx
        assert_eq!(super::gop_stride_bytes(1024, 2), Some(4096)); // BitMask（32bpp 定宽近似）
        assert_eq!(super::gop_stride_bytes(800, 3), None); // BltOnly 无线性帧缓冲
        assert_eq!(super::gop_stride_bytes(800, 4), None); // 非规范 fmt
        assert_eq!(super::gop_stride_bytes(0x4000_0000, 1), None); // 乘 4 溢出宁可缺席
        assert_eq!(super::gop_stride_bytes(0, 1), Some(0)); // ppsl=0 原样收 0——几何零值由快照消费面界检
    }

    // ---- 自主巡检（2026-12-08）：交给固件的 UTF-16 串必须以 NUL 收尾 ----
    //
    // 期望值手算：`Out::line` 的 UTF-16 缓冲是 96 槽，行组装器的容量是 128 字节、行尾再补
    // CRLF——正文到 94 字节就占满 96 槽。

    type Text = berry_efi::EfiSimpleTextOutputProtocol;

    /// 假 `OutputString` 看到的串长：在调用方缓冲的头 96 格里找 NUL，找不到记 `usize::MAX`。
    static SEEN_LEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(usize::MAX);

    unsafe extern "efiapi" fn fake_output_string(_: *mut Text, s: *const u16) -> berry_efi::EfiStatus {
        // SAFETY: 只读调用方缓冲自己的 96 格，不多读一格。
        let units = unsafe { core::slice::from_raw_parts(s, 96) };
        let seen = units.iter().position(|&u| u == 0).unwrap_or(usize::MAX);
        SEEN_LEN.store(seen, std::sync::atomic::Ordering::SeqCst);
        berry_efi::EFI_SUCCESS
    }

    unsafe extern "C" fn stub_flag(_: *mut Text, _: bool) -> berry_efi::EfiStatus {
        berry_efi::EFI_SUCCESS
    }

    unsafe extern "C" fn stub_str(_: *mut Text, _: *const u16) -> berry_efi::EfiStatus {
        berry_efi::EFI_SUCCESS
    }

    unsafe extern "C" fn stub_usize(_: *mut Text, _: usize) -> berry_efi::EfiStatus {
        berry_efi::EFI_SUCCESS
    }

    unsafe extern "C" fn stub_pair(_: *mut Text, _: usize, _: usize) -> berry_efi::EfiStatus {
        berry_efi::EFI_SUCCESS
    }

    unsafe extern "C" fn stub_mode(
        _: *mut Text,
        _: usize,
        _: *mut usize,
        _: *mut usize,
    ) -> berry_efi::EfiStatus {
        berry_efi::EFI_SUCCESS
    }

    unsafe extern "C" fn stub_bare(_: *mut Text) -> berry_efi::EfiStatus {
        berry_efi::EFI_SUCCESS
    }

    /// 假 ConOut：只有 `OutputString` 会数串长，其余槽不调。
    fn fake_con_out() -> Text {
        Text {
            reset: stub_flag,
            output_string: fake_output_string,
            test_string: stub_str,
            query_mode: stub_mode,
            set_mode: stub_usize,
            set_attribute: stub_usize,
            clear_screen: stub_bare,
            set_cursor_position: stub_pair,
            enable_cursor: stub_flag,
            mode: core::ptr::null(),
        }
    }

    #[test]
    fn utf16_encode_bytes_reserves_the_nul_slot() {
        // 缓冲故意不预清零：NUL 不靠初值。
        let mut buf = [0xFFFFu16; 8];
        assert_eq!(super::utf16_encode_bytes(b"AB", &mut buf), &[65, 66]);
        assert_eq!(buf, [65, 66, 0, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF]);
        // 写满：8 槽至多 7 个字符，第 8 格是 NUL（旧形写满 8 格、不留零）。
        assert_eq!(
            super::utf16_encode_bytes(b"ABCDEFGHIJ", &mut buf),
            &[65, 66, 67, 68, 69, 70, 71]
        );
        assert_eq!(buf, [65, 66, 67, 68, 69, 70, 71, 0]);
        // 文件名缓冲同律：13 槽收 12 字符的 8.3 名（BOOTCTL1.DAT），第 13 格是 NUL。
        let mut name16 = [0xFFFFu16; 13];
        assert_eq!(super::utf16_encode_bytes(b"BOOTCTL1.DAT", &mut name16).len(), 12);
        assert_eq!(name16[12], 0);
        // 空串：首格即 NUL。
        let mut one = [0xFFFFu16; 1];
        assert_eq!(super::utf16_encode_bytes(b"", &mut one), &[] as &[u16]);
        assert_eq!(one, [0]);
        // 放不下任何字符的单格缓冲：不写、不炸，留 NUL。
        assert_eq!(super::utf16_encode_bytes(b"A", &mut one), &[] as &[u16]);
        assert_eq!(one, [0]);
    }

    #[test]
    fn out_line_hands_firmware_a_terminated_string() {
        let con_out = fake_con_out();
        // （行正文字节数，固件看到的串长）：正文加 CRLF，至多 95——第 96 格恒是 NUL。
        // 94 是旧形的断口：正文 94 加 CRLF 正好占满 96 槽，旧形没有零、固件读出界。
        for (body, seen) in [(0usize, 2usize), (2, 4), (93, 95), (94, 95), (128, 95), (160, 95)] {
            let mut out = super::Out::new(&con_out, None, None);
            out.line(|l| {
                for _ in 0..body {
                    l.push(b"a");
                }
            });
            assert_eq!(SEEN_LEN.load(std::sync::atomic::Ordering::SeqCst), seen, "正文 {body} 字节");
        }
    }

    // ---- 对拍存活分诊补钉（2026-12-09）：空缓冲与厂商串的长帽 ----

    #[test]
    fn utf16_encode_bytes_tolerates_an_empty_buffer() {
        // 零槽缓冲：容量是「长度减一」的饱和减——不写、不炸。
        let mut none: [u16; 0] = [];
        assert!(super::utf16_encode_bytes(b"A", &mut none).is_empty());
    }

    #[test]
    fn ucs2_cstr_slice_stops_at_nul_or_the_cap() {
        // SAFETY: 缓冲在测试期内常驻，65 格覆盖读到的每一格（帽 64 之外多留一格）。
        unsafe {
            let mut buf = [0u16; 65];
            assert_eq!(super::ucs2_cstr_slice(buf.as_ptr()), &[] as &[u16], "空串");
            buf[..3].copy_from_slice(&[0x41, 0x42, 0]);
            assert_eq!(super::ucs2_cstr_slice(buf.as_ptr()), &[0x41, 0x42], "NUL 之后的内容不看");
            // 64 格全非零、没有 NUL：恰取帽 64 格，不越界去找零（第 65 格虽也非零，
            // 多读一格就会把长度算成 65）。
            for slot in &mut buf[..] {
                *slot = 0x41;
            }
            assert_eq!(super::ucs2_cstr_slice(buf.as_ptr()).len(), 64);
        }
    }
}
