//! berry-hofface —— BerryBoot→内核 handoff 交接协议纯函数面（W3-Q15）。
//!
//! **动机**：交接协议的几何与界检判定律（probe 的 x0 对齐/窗界/version
//! 门、init_segs 的同页自相对/段几何、gop_info 的四非零门与 fmt≤2）此前
//! 只活在 `kernel/src/handoff.rs` 的裸表达式里——host 测不可达（kernel
//! 依赖 HAL global_asm，只 aarch64-unknown-none 可编），ktest 只覆盖 boot
//! 相。交接几何的回归面（DTB 魔数不误吞、自相对契约按 version 分派、
//! 回卷拒、越窗拒）需要一张 host 可测的**钉板**：本 crate 把常量与判定
//! 按值域抽成纯函数 + 表驱动测试，`kernel` 侧消费同一函数（零第二实现
//! ——抽离即唯一事实源，非镜像）。
//!
//! 抽离面（与 kernel 侧逐字对齐，改这里的语义 = 改 kernel 行为）：
//! - [`HANDOFF_MAGIC`]/[`HANDOFF_VERSION`]/[`INIT_SEGS_MAX`]/
//!   [`HANDOFF_SIZE`]/[`INIT_SEG_SIZE`]：协议常量与布局尺寸单源
//! （双镜像纪律——bootloader/berryboot/app/src/lib.rs 同表逐行对齐，
//! 两侧编译期 const assert；本 crate 再钉字面值防漂移）。
//! - [`probe_gate`]:x0 分流门——对齐（8B）+ [`HANDOFF_SIZE`] 结构落 [RAM_BASE,
//!   RAM_TOP)（checked 防加法回卷）+ magic/version 认定。命中 →
//!   Some(())；kernel 侧再加 phys_to_virt 解引用（raw 机械留壳）。
//! - [`init_segs_gate`]:分段数组几何门——count ≤ 32、同页自相对契约
//!   （基址 = hpa + 384(v4)/232(v3)/176(v2)/128(v1)，按 version 分派）、每段 pa 4KiB
//!   对齐 + len>0 + 段区落窗（checked）。任一违约 → None（降级存活，
//!   boot 期无 panic 纪律）。
//! - [`gop_gate`]:GOP 事实四非零门 + fmt≤2（3 = BltOnly 无线性帧缓冲，
//!   装载器已按缺席递送，双保险）。
//! - [`v10_gate`]:V10 验签槽占用门（P3）——meas_root 非全零 ∧ sig_slot
//!   off/len 双非零同判 ∧ 槽区落窗（meas×slot 消费决策表
//!   `docs/设备侧验签与账本落盘设计-v1.0.md` §4.1 的判定段投影）。
//!
//! 与冻结面的关系：boot 协议是**仓内版本化面**，非 abi.toml 冻结面
//! （handoff.rs 头注——不触保留门 C）。`probe`/`init_segs` 的高半直映
//! raw 解引用（SAFETY 注与生命周期）不在此 crate——本面只钉「几何怎么
//! 判」，不钉「地址怎么解」。
//!
//! 值域注：kernel 侧 x0/hpa 为 usize（boot 寄存器宽）；本面统一 u64
//! 值域（ARM64 全宽覆盖 usize，`as usize` 收窄在 kernel 壳内）。

#![cfg_attr(not(test), no_std)]

// ---- 协议常量（kernel/src/handoff.rs 单源迁此；字面值钉板见 tests）----

/// 魔数：LE u32 读出 = ASCII "BRYH"（BerryOS Handoff）。
pub const HANDOFF_MAGIC: u32 = 0x4252_5948;

/// 协议版本：v2 = 2（V10 度量/签名槽留位）；v1 = 1（A1-3b init 分段）；
/// v0 = 0（V-0b 刀 3 冻结）。probe 认 ≤ 当前版（双向兼容）。
/// v3 = 3（G0 刀 3：slot_active/ramoops_pa/len/rng_seed 尾追加 56B→232B）。
/// v4 = 4（开机双模式：bootloader/design.md §3.4 规划的 232..312 九字段原位
/// 落 + 本刀七字段 312..384 尾追加——232B→384B 头；描述符数组基址随迁
/// @384；版本门 = 内核 ELF 的 `PT_NOTE`（名 `BERRY` 类型 4，描述一个 u32
/// = 本常量），BerryBoot 取 min(自家上限, 内核注)）。**一个版本一张偏移表，
/// 只增不减**——不再有 v5 尾追加（契约 2026-11-30 §4）。
pub const HANDOFF_VERSION: u32 = 4;

/// 分段描述符数上限（A1-3b §3.2.1）：32×16B + 176B 头 = 688B < 4KiB——
/// handoff 单页自含的执法点；越顶 = 递送面违约。
pub const INIT_SEGS_MAX: usize = 32;

/// 交接结构尺寸（v4 = 384B 头；kernel 侧 const assert 同值；v3 曾为 232B、
/// v2 176B、v1 128B）。probe 界检按本值量 [x0, x0+SIZE)——旧版页同样是
/// AllocatePages 整页，量 384 不越页。
pub const HANDOFF_SIZE: u64 = 384;

/// 分段描述符尺寸（16B：pa + len 双 u64）。
pub const INIT_SEG_SIZE: u64 = 16;

// ---- 布局常量（自相对契约按 version 分派用）----

/// v4 头长：描述符数组基址偏移（本刀七字段尾追加后；384 + 32×16 = 896 < 4096）。
pub const SEGS_BASE_OFF_V4: u64 = 384;
/// v3 头长：描述符数组基址偏移（slot_active/ramoops/rng_seed 尾追加后）。
pub const SEGS_BASE_OFF_V3: u64 = 232;
/// v2 头长：描述符数组基址偏移（meas_root/sig_slot 尾追加后）。
pub const SEGS_BASE_OFF_V2: u64 = 176;
/// v1 头长：描述符数组基址偏移（旧装载器照跑——双向兼容的版本门控）。
pub const SEGS_BASE_OFF_V1: u64 = 128;

/// 按 version 取描述符数组基址偏移（kernel `init_segs` 与本 crate
/// [`init_segs_gate`] 的同一分派）。
#[inline]
pub const fn segs_base_off(version: u32) -> u64 {
    if version >= 4 {
        SEGS_BASE_OFF_V4
    } else if version == 3 {
        SEGS_BASE_OFF_V3
    } else if version == 2 {
        SEGS_BASE_OFF_V2
    } else {
        SEGS_BASE_OFF_V1
    }
}

// ---- v4 字段偏移表（232..312 = bootloader/design.md §3.4 规划九字段原位；
// 312..384 = 开机双模式七字段尾追加。一个版本一张表，只增不减——
// kernel/src/handoff.rs 的 `offset_of!` 执法表与本表逐行同值）----

/// `boot_state`：验证态（0 未汇成 / 1 verified / 2 self-signed / 3 unverified / 4 failed）。
pub const OFF_BOOT_STATE: usize = 232;
/// `boot_reason`：启动原因（0 冷上电 … 0xFFFFFFFF 未知）。
pub const OFF_BOOT_REASON: usize = 236;
/// `early_uart_paddr`：早期串口寄存器基（0 = 无）。
pub const OFF_EARLY_UART_PADDR: usize = 240;
/// `early_uart_baud`：波特率。
pub const OFF_EARLY_UART_BAUD: usize = 248;
/// `early_uart_type`：0 禁用 / 1 16550 / 2 PL011。
pub const OFF_EARLY_UART_TYPE: usize = 252;
/// `fdt_paddr`：设备树 Blob 物理地址（0 = 无）。
pub const OFF_FDT_PADDR: usize = 256;
/// `initrd_meas_root[32]`：initrd 度量根（全零 = 未度量）。
pub const OFF_INITRD_MEAS_ROOT: usize = 264;
/// `initrd_sig_off`：initrd 签名缓冲 PA（与 len 同判，双零 = 未占用）。
pub const OFF_INITRD_SIG_OFF: usize = 296;
/// `initrd_sig_len`：initrd 签名缓冲字节长。
pub const OFF_INITRD_SIG_LEN: usize = 304;
/// `boot_face`：0 splash（含未指定）；1 verbose；2 headless；3 及以上内核按 0。
pub const OFF_BOOT_FACE: usize = 312;
/// `fb_flags`：bit0 logo_drawn / bit1 fb_owned / bit2 fb_is_blt_only / bit3 起零。
pub const OFF_FB_FLAGS: usize = 316;
/// `fb_hz`：刷新率（display 键的 @Hz，无键 60）。
pub const OFF_FB_HZ: usize = 320;
/// `loader_log_len`：装载器日志字节数（帽 2048，LF 行尾、无 ANSI）。
pub const OFF_LOADER_LOG_LEN: usize = 324;
/// `loader_log_pa`：装载器日志页 PA（AllocatePages 整页、EfiLoaderData）。
pub const OFF_LOADER_LOG_PA: usize = 328;
/// `logo_rect[4]`：wordmark 包围盒 x、y、w、h（像素）。
pub const OFF_LOGO_RECT: usize = 336;
/// `loader_ms[6]`：五段终点相对 efi_main 入口的毫秒数（[5] 保留零）。
pub const OFF_LOADER_MS: usize = 352;
/// `_r4`：保留零。
pub const OFF_R4: usize = 376;

/// `fb_flags` 位：第 0 帧已在 `gop_*` 指的缓冲里。
pub const FB_FLAG_LOGO_DRAWN: u32 = 1 << 0;
/// `fb_flags` 位：缓冲由 BerryBoot 分配、几何即目标几何、ramfb 已编程——
/// 内核不得另取块、不得重编程。
pub const FB_FLAG_FB_OWNED: u32 = 1 << 1;
/// `fb_flags` 位：可见面是 BltOnly GOP（写缓冲不自动上屏，只有 guifbd 的
/// TRANSFER 能上屏）。
pub const FB_FLAG_FB_IS_BLT_ONLY: u32 = 1 << 2;
/// `fb_flags` 位（v4.1，add-only）：`fb_hz` 来自 **显示键**（`opt/berry/display` 的 `@Hz`），
/// 是面板节拍真值；**未置位 = bootloader 回落 60**（无键时 `fb_hz()` 的默认——GOP 不报刷新率），
/// 内核不得把它当真值压制 form 声明的面板能力。老 BerryBoot 不写此位（=回落语义，零漂）。
pub const FB_FLAG_FB_HZ_FROM_KEY: u32 = 1 << 3;

/// `boot_face` 取值。
pub const BOOT_FACE_SPLASH: u32 = 0;
pub const BOOT_FACE_VERBOSE: u32 = 1;
pub const BOOT_FACE_HEADLESS: u32 = 2;

/// 装载器日志页内帽（fbinfo 页 512..2560 同值）。
pub const LOADER_LOG_CAP: u32 = 2048;

/// 描述符数组之后不越页的执法点（单页自含）。
pub const V4_SEG_END: u64 = SEGS_BASE_OFF_V4 + INIT_SEGS_MAX as u64 * INIT_SEG_SIZE;

const _: () = {
    assert!(V4_SEG_END == 896);
    assert!(V4_SEG_END < 4096);
    // 规划九字段与七字段尾追加按 8 对齐首尾相接、总长恰 384。
    assert!(OFF_BOOT_STATE == 232 && OFF_BOOT_REASON == 236);
    assert!(OFF_EARLY_UART_PADDR == 240 && OFF_EARLY_UART_BAUD == 248 && OFF_EARLY_UART_TYPE == 252);
    assert!(OFF_FDT_PADDR == 256 && OFF_INITRD_MEAS_ROOT == 264);
    assert!(OFF_INITRD_SIG_OFF == 296 && OFF_INITRD_SIG_LEN == 304);
    assert!(OFF_BOOT_FACE == 312 && OFF_FB_FLAGS == 316 && OFF_FB_HZ == 320);
    assert!(OFF_LOADER_LOG_LEN == 324 && OFF_LOADER_LOG_PA == 328);
    assert!(OFF_LOGO_RECT == 336 && OFF_LOGO_RECT + 16 == OFF_LOADER_MS);
    assert!(OFF_LOADER_MS == 352 && OFF_LOADER_MS + 24 == OFF_R4);
    assert!(OFF_R4 == 376 && OFF_R4 + 8 == HANDOFF_SIZE as usize);
    assert!(SEGS_BASE_OFF_V4 == HANDOFF_SIZE);
    // 只增不减：各版基址严格递增。
    assert!(SEGS_BASE_OFF_V1 < SEGS_BASE_OFF_V2 && SEGS_BASE_OFF_V2 < SEGS_BASE_OFF_V3);
    assert!(SEGS_BASE_OFF_V3 < SEGS_BASE_OFF_V4);
};

// ---- v4 字段访问纯函数（页字节切片 → 值；LE）----

/// 页内定长窗末（`off + n`，checked 防回卷 ∧ ≤ 页长）——[`rd32`]/[`rd64`]/
/// [`bootinfo::rd64`]/[`bootinfo::wr64`] 共用的界检单点：`None` = 越界或回卷。
///
/// 为什么单点：四个读写面旧形各写一遍 `page.get(off..off + n)`——`off + n` 是**裸
/// 加**，`off` 落 `(usize::MAX - n, usize::MAX]` 时 debug 面 panic（overflow）、
/// release 面回卷成倒序区间（碰巧 `get` 返 None）——与头注「越界读按零降级不
/// panic」不合。仓内调用方偏移全是常量（kernel main.rs / guifbd bootface.rs），
/// 实际不可达；本面是 pub API，契约由本函数兑现（P0 巡检 URG-20261207-040514）。
#[inline]
fn win_end(page_len: usize, off: usize, n: usize) -> Option<usize> {
    let end = off.checked_add(n)?;
    if end > page_len {
        None
    } else {
        Some(end)
    }
}

/// 页内 32 位小端读（`off + 4 ≤ page.len()` 否则 0——越界读按零降级不 panic）。
#[inline]
pub fn rd32(page: &[u8], off: usize) -> u32 {
    match win_end(page.len(), off, 4).and_then(|end| page.get(off..end)) {
        Some(b) => u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        None => 0,
    }
}

/// 页内 64 位小端读（越界按零）。
#[inline]
pub fn rd64(page: &[u8], off: usize) -> u64 {
    match win_end(page.len(), off, 8).and_then(|end| page.get(off..end)) {
        Some(b) => u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
        None => 0,
    }
}

/// `boot_face` 原值（调用方按 version 门控：version < 4 时本字段不存在）。
#[inline]
pub fn boot_face(page: &[u8]) -> u32 {
    rd32(page, OFF_BOOT_FACE)
}

/// `boot_face` 归一：3 及以上（认不出）按 0 splash——降级成今天的行为。
#[inline]
pub fn boot_face_norm(face: u32) -> u32 {
    if face <= BOOT_FACE_HEADLESS {
        face
    } else {
        BOOT_FACE_SPLASH
    }
}

/// `fb_flags` 原值。
#[inline]
pub fn fb_flags(page: &[u8]) -> u32 {
    rd32(page, OFF_FB_FLAGS)
}

/// `fb_hz` 原值（0 = 未递）。
#[inline]
pub fn fb_hz(page: &[u8]) -> u32 {
    rd32(page, OFF_FB_HZ)
}

/// `loader_log_len` 原值。
#[inline]
pub fn loader_log_len(page: &[u8]) -> u32 {
    rd32(page, OFF_LOADER_LOG_LEN)
}

/// `loader_log_pa` 原值。
#[inline]
pub fn loader_log_pa(page: &[u8]) -> u64 {
    rd64(page, OFF_LOADER_LOG_PA)
}

/// `logo_rect`（x、y、w、h）。
#[inline]
pub fn logo_rect(page: &[u8]) -> [u32; 4] {
    [
        rd32(page, OFF_LOGO_RECT),
        rd32(page, OFF_LOGO_RECT + 4),
        rd32(page, OFF_LOGO_RECT + 8),
        rd32(page, OFF_LOGO_RECT + 12),
    ]
}

/// `loader_ms` 六元（[5] 保留）。
#[inline]
pub fn loader_ms(page: &[u8]) -> [u32; 6] {
    let mut a = [0u32; 6];
    for (i, v) in a.iter_mut().enumerate() {
        *v = rd32(page, OFF_LOADER_MS + 4 * i);
    }
    a
}

/// `boot_state` 原值。
#[inline]
pub fn boot_state(page: &[u8]) -> u32 {
    rd32(page, OFF_BOOT_STATE)
}

/// `boot_reason` 原值。
#[inline]
pub fn boot_reason(page: &[u8]) -> u32 {
    rd32(page, OFF_BOOT_REASON)
}

/// `early_uart_*` 三元（paddr、baud、type）。
#[inline]
pub fn early_uart(page: &[u8]) -> (u64, u32, u32) {
    (
        rd64(page, OFF_EARLY_UART_PADDR),
        rd32(page, OFF_EARLY_UART_BAUD),
        rd32(page, OFF_EARLY_UART_TYPE),
    )
}

/// `fdt_paddr` 原值。
#[inline]
pub fn fdt_paddr(page: &[u8]) -> u64 {
    rd64(page, OFF_FDT_PADDR)
}

/// 装载器日志页门：`pa` 4KiB 对齐非零 ∧ `len` 非零 ∧ `len ≤ cap` ∧
/// `[pa, pa+len)` 落 `[ram_base, ram_top)`（checked 防回卷）→ `Some((pa,
/// len))`；任一不过 → `None`（内核按「无日志」处理，不 panic——契约 §4
/// 「越界与不对齐一律当零」）。`len` 帽由调用方递（内核侧 = fbinfo 页内
/// 帽 [`LOADER_LOG_CAP`]）。
pub fn loader_log_gate(pa: u64, len: u32, cap: u32, ram_base: u64, ram_top: u64) -> Option<(u64, u32)> {
    if pa == 0 || len == 0 || len > cap || pa & 0xfff != 0 {
        return None;
    }
    let end = pa.checked_add(len as u64)?;
    if pa < ram_base || end > ram_top {
        return None;
    }
    Some((pa, len))
}

/// 段域提取（`init_segs_gate` 泛型面）：kernel 侧 `InitSeg`（repr(C)
/// pa/len 双 u64）与本 crate 测试元组 `(u64, u64)` 共用一门——kernel 在
/// `handoff.rs` 为 `InitSeg` 实现（孤儿规则放行：trait 本crate、类型
/// kernel crate），零拷贝零转换消费。
pub trait SegRaw {
    /// (pa, len) 值域投影。
    fn seg_pa_len(&self) -> (u64, u64);
}

impl SegRaw for (u64, u64) {
    #[inline]
    fn seg_pa_len(&self) -> (u64, u64) {
        *self
    }
}

// ---- 几何门（kernel probe/init_segs/gop_info 的判定律单源）----

/// probe 界检前置门（解引用**前**调用——raw 读须界检先行，旧实现判序）：
/// x0 8 对齐 + [x0, x0+HANDOFF_SIZE) 落 [ram_base, ram_top)（checked 防回卷）。
/// [`probe_gate`] 内含本门（全判单入口）；kernel 壳在 raw 解引用前单独
/// 调本函数（先界检后解引用的 SAFETY 前置），再走 gate 终判。
#[inline]
pub fn probe_bounds_ok(x0: u64, ram_base: u64, ram_top: u64) -> bool {
    if x0 & 7 != 0 {
        return false;
    }
    let end = match x0.checked_add(HANDOFF_SIZE) {
        Some(e) => e,
        None => return false,
    };
    x0 >= ram_base && end <= ram_top
}

/// probe x0 分流门（`kernel/src/handoff.rs::probe` 判定段的纯投影）：
/// - x0 8 对齐（结构 u64 字段自身对齐要求；x0=0 QEMU `-kernel` 实测
///   过此关走 magic 不中）；
/// - [x0, x0+HANDOFF_SIZE) 落 [ram_base, ram_top)（checked_add 防回卷——u64
///   全域无回卷，语义与 kernel 侧 usize checked 同形）；
/// - magic 命中 + version ≤ 当前版（>v2 同 None——fail-safe 降级既有
///   DTB/fw_cfg 路；DTB 魔数 0xD00D_FEED 与 BRYH 互不碰撞）。
///
/// kernel 壳职责：ram_base/ram_top 传 berry_hal_aarch64::{RAM_BASE,
/// RAM_TOP}；**解引用前先调 [`probe_bounds_ok`]**（界检先行，raw 读后
/// 置），命中后 phys_to_virt raw 解引用 + `&'static` 生命周期。
#[inline]
pub fn probe_gate(x0: u64, magic: u32, version: u32, ram_base: u64, ram_top: u64) -> bool {
    probe_bounds_ok(x0, ram_base, ram_top) && magic == HANDOFF_MAGIC && version <= HANDOFF_VERSION
}

/// init_segs 几何门（`kernel/src/handoff.rs::init_segs` 判定段的纯
/// 投影，**含段表内容**——数组切片由 kernel 壳解引用后传入）：
/// - count > 32 → None（递送面违约）；
/// - count == 0 → init_segs_pa 必须为 0（零值缺席语义，禁只看 count）
///   → Some(空)；
/// - 同页自相对契约：init_segs_pa == hpa + 384(v4)/232(v3)/176(v2)/128(v1)（按
///   handoff.version 分派——描述符数组随头迁移的双向兼容门）；
/// - 每段：pa 4KiB 对齐（AllocatePages 出品）+ pa≠0 + len≠0 + 段区
///   [pa, pa+len) 落 [ram_base, ram_top)（checked 防回卷）。
///
/// kernel 壳职责：base 传 phys_to_virt(init_segs_pa) 后 from_raw_parts
/// 出切片再入本门；Σlen 总量帽不在本面（消费侧 ROOTFS_TOTAL_MAX 口径）。
pub fn init_segs_gate<S: SegRaw>(
    version: u32,
    hpa: u64,
    init_segs_pa: u64,
    count: u32,
    segs: &[S],
    ram_base: u64,
    ram_top: u64,
) -> Option<()> {
    let n = count as usize;
    if n > INIT_SEGS_MAX {
        return None;
    }
    if n == 0 {
        // 空段（无 INITRD）：pa 也须为零（零值缺席语义）。
        return if init_segs_pa == 0 { Some(()) } else { None };
    }
    // 同页自相对契约：数组基址随头按 version 分派（v4 @384 / v3 @232 /
    // v2 @176 / v1 @128——[`segs_base_off`] 单源）。
    let base_off: u64 = segs_base_off(version);
    let expect = hpa.checked_add(base_off)?;
    if init_segs_pa != expect {
        return None;
    }
    // 段数与切片一致（kernel 壳 from_raw_parts(count) 恒成立；host 直测
    // 面显式拒不一致——防御错配调用）。
    if segs.len() != n {
        return None;
    }
    for s in segs {
        let (pa, len) = s.seg_pa_len();
        if pa == 0 || len == 0 || pa & 0xfff != 0 {
            return None;
        }
        let end = pa.checked_add(len)?;
        if pa < ram_base || end > ram_top {
            return None;
        }
    }
    Some(())
}

/// gop 事实门（`kernel/src/handoff.rs::gop_info` 判定段的纯投影）：
/// fb/宽/高/stride 四非零 + format ≤ 2（0=RGBx 1=BGRx 2=BitMask；
/// 3 = BltOnly 无线性帧缓冲——装载器按缺席递送，此处双保险）。
#[inline]
pub fn gop_gate(fb_pa: u64, width: u32, height: u32, stride: u32, format: u32) -> bool {
    fb_pa != 0 && width != 0 && height != 0 && stride != 0 && format <= 2
}

/// V10 验签槽占用门（P3 boot 期验签消费面的判定段投影；设计 =
/// `docs/设备侧验签与账本落盘设计-v1.0.md` §4.1 meas_root×sig_slot 消费
/// 决策表）：
/// - `meas_root` 全零 → false（**未度量**——决策表第一行 unverified/
///   ORANGE：BerryBoot 未验或验败都不填槽，QEMU 默认无签镜像恒落此行，
///   消费面零扰动）；
/// - `sig_slot_off`/`sig_slot_len` 双非零同判（零值缺席语义家族——
///   `gop_*`/`cmdline_*` 同律，禁只看 off：半装态 = 递送面违约）；
/// - 槽区 `[off, off+len)` 落 `[ram_base, ram_top)`（checked 防回卷）。
///
/// 全过 → true（决策表第三行「非零×非零 = 四态全判定可用」）——kernel
/// 侧最小消费 = 打点证明 BerryBoot→handoff→kernel 链通（深度消费
/// keystored/盘加密绑定随 P8）。meas 与 off/len 的同判（单看 meas 非零
/// 不构成「验过」）是 BerryBoot 填槽纪律的另一侧：两槽恒成对写。
pub fn v10_gate(meas: &[u8; 32], off: u64, len: u64, ram_base: u64, ram_top: u64) -> bool {
    if meas.iter().all(|&b| b == 0) {
        return false;
    }
    if off == 0 || len == 0 {
        return false;
    }
    let end = match off.checked_add(len) {
        Some(e) => e,
        None => return false,
    };
    off >= ram_base && end <= ram_top
}

/// fbinfo 页（内核 → 用户态，一页 4096 字节，只增不减）的域偏移与位布局
/// 单源——内核（`main.rs` 建页）、svcmgr（`GUIFBD_FBINFO_SNAP` 快照）、
/// guifbd（读第 6 域三态与第 10 到 14 域）三方同引（契约 2026-11-30 §5）。
/// 每域 8 字节小端；读长从 72 改成 4096（旧读者读前 72B 无扰动）。
pub mod bootinfo {
    /// 页尺寸（匿名 VMO 一页）。
    pub const PAGE: usize = 4096;

    /// 域 1 到 5（现役）：fb_pa / w / h / stride / fmt。
    pub const OFF_FB_PA: usize = 0;
    pub const OFF_W: usize = 8;
    pub const OFF_H: usize = 16;
    pub const OFF_STRIDE: usize = 24;
    pub const OFF_FMT: usize = 32;
    /// 域 6：三态 0 非 GUI / 1 GUI 加 splash / 2 GUI 加 verbose。
    pub const OFF_GUI_MODE: usize = 40;
    /// 域 7：率（现役）。
    pub const OFF_HZ: usize = 48;
    /// 域 8、9：软面板 cfg 两域（现役）。
    pub const OFF_PANEL_D7: usize = 56;
    pub const OFF_PANEL_D8: usize = 64;
    /// 域 10：bits 0 到 7 `boot_face` 原值；bit 8 生产形旗（`noktest` 在席）；
    /// bit 9 `logo_drawn`；bit 10 `fb_is_blt_only`；bit 11 硬件加速键在席。
    pub const OFF_FLAGS: usize = 72;
    /// 域 11：低 16 位内核纪元末真值（千分率）；次 8 位当前阶段号；
    /// bit 24 内核画过条区（只有 ktest 形会置）。
    pub const OFF_KERNEL_TRUTH: usize = 80;
    /// 域 12：低 32 位 `loader_log_len`。
    pub const OFF_LOADER_LOG_LEN: usize = 88;
    /// 域 13：`logo_rect` 压成四个 u16（x、y、w、h）。
    pub const OFF_LOGO_RECT: usize = 96;
    /// 域 14：零（保留）。
    pub const OFF_R14: usize = 104;
    /// 页内装载器日志起点（512..2560，帽 2048，LF 行尾）；有效长度见域 12。
    pub const OFF_LOADER_LOG: usize = 512;
    /// 装载器日志页内帽。
    pub const LOADER_LOG_CAP: usize = 2048;
    /// 域区末（域 15 起到日志起点前保留零）。
    pub const OFF_DOMAINS_END: usize = 112;

    /// 域 6 三态。
    pub const GUI_NON: u64 = 0;
    pub const GUI_SPLASH: u64 = 1;
    pub const GUI_VERBOSE: u64 = 2;

    /// 域 10 位。
    pub const FLAG_PROD_FORM: u64 = 1 << 8;
    pub const FLAG_LOGO_DRAWN: u64 = 1 << 9;
    pub const FLAG_FB_IS_BLT_ONLY: u64 = 1 << 10;
    /// bit 11：硬件加速键（`opt/berry/accel`）在席——开机面的形态分桶据此选 hvf 还是 tcg 的剖面。
    pub const FLAG_ACCEL_HW: u64 = 1 << 11;
    /// `boot_face` 在域 10 的掩码。
    pub const FLAG_FACE_MASK: u64 = 0xFF;

    /// 域 11：阶段号移位（次 8 位 = bits 16..24）。
    pub const TRUTH_STAGE_SHIFT: u32 = 16;
    pub const TRUTH_STAGE_MASK: u64 = 0xFF << TRUTH_STAGE_SHIFT;
    /// 域 11：内核画过条区。
    pub const TRUTH_BAR_DRAWN: u64 = 1 << 24;
    /// 域 11：千分率掩码。
    pub const TRUTH_PERMILLE_MASK: u64 = 0xFFFF;

    const _: () = {
        assert!(OFF_DOMAINS_END == OFF_R14 + 8);
        assert!(OFF_LOADER_LOG == 512);
        assert!(OFF_LOADER_LOG + LOADER_LOG_CAP == 2560);
        assert!(OFF_LOADER_LOG + LOADER_LOG_CAP <= PAGE);
    };

    /// 域 10 装配（`face` 取低 8 位）。
    #[inline]
    pub fn flags_pack(face: u32, prod_form: bool, logo_drawn: bool, blt_only: bool) -> u64 {
        let mut v = (face as u64) & FLAG_FACE_MASK;
        if prod_form {
            v |= FLAG_PROD_FORM;
        }
        if logo_drawn {
            v |= FLAG_LOGO_DRAWN;
        }
        if blt_only {
            v |= FLAG_FB_IS_BLT_ONLY;
        }
        v
    }

    /// 域 10 拆解（face、prod_form、logo_drawn、blt_only）。
    #[inline]
    pub fn flags_unpack(v: u64) -> (u32, bool, bool, bool) {
        (
            (v & FLAG_FACE_MASK) as u32,
            v & FLAG_PROD_FORM != 0,
            v & FLAG_LOGO_DRAWN != 0,
            v & FLAG_FB_IS_BLT_ONLY != 0,
        )
    }

    /// 域 11 装配（千分率夹 16 位、阶段号夹 8 位）。
    #[inline]
    pub fn truth_pack(permille: u32, stage: u32, bar_drawn: bool) -> u64 {
        let mut v = (permille as u64) & TRUTH_PERMILLE_MASK;
        v |= ((stage as u64) & 0xFF) << TRUTH_STAGE_SHIFT;
        if bar_drawn {
            v |= TRUTH_BAR_DRAWN;
        }
        v
    }

    /// 域 11 拆解（千分率、阶段号、内核画过条区）。
    #[inline]
    pub fn truth_unpack(v: u64) -> (u16, u8, bool) {
        (
            (v & TRUTH_PERMILLE_MASK) as u16,
            ((v & TRUTH_STAGE_MASK) >> TRUTH_STAGE_SHIFT) as u8,
            v & TRUTH_BAR_DRAWN != 0,
        )
    }

    /// 域 13 装配：`logo_rect` 四个 u32 各夹 16 位压成一个 u64（x 最低位）。
    #[inline]
    pub fn logo_rect_pack(r: [u32; 4]) -> u64 {
        (r[0] as u64 & 0xFFFF)
            | ((r[1] as u64 & 0xFFFF) << 16)
            | ((r[2] as u64 & 0xFFFF) << 32)
            | ((r[3] as u64 & 0xFFFF) << 48)
    }

    /// 域 13 拆解。
    #[inline]
    pub fn logo_rect_unpack(v: u64) -> [u16; 4] {
        [
            (v & 0xFFFF) as u16,
            ((v >> 16) & 0xFFFF) as u16,
            ((v >> 32) & 0xFFFF) as u16,
            ((v >> 48) & 0xFFFF) as u16,
        ]
    }

    /// 页内 u64 小端写（`off + 8 ≤ page.len()` 否则 no-op）。
    #[inline]
    pub fn wr64(page: &mut [u8], off: usize, v: u64) {
        if let Some(end) = super::win_end(page.len(), off, 8) {
            page[off..end].copy_from_slice(&v.to_le_bytes());
        }
    }

    /// 页内 u64 小端读（越界按零）。
    #[inline]
    pub fn rd64(page: &[u8], off: usize) -> u64 {
        match super::win_end(page.len(), off, 8).and_then(|end| page.get(off..end)) {
            Some(b) => u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]),
            None => 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // QEMU virt 装载窗（berry_hal_aarch64 RAM_BASE/RAM_TOP 同源；probe
    // 用 [RAM_BASE, RAM_TOP) 全窗 = 0x4000_0000..0x5000_0000）。
    const RB: u64 = 0x4000_0000;
    const RT: u64 = 0x5000_0000;

    // ---- 常量字面值钉板（双镜像纪律：kernel + berryboot 两侧 const
    // assert 钉布局，本 crate 钉协议常量不漂移——改值须三处同动）----

    #[test]
    fn test_protocol_constants_frozen() {
        assert_eq!(HANDOFF_MAGIC, 0x4252_5948); // LE 读出 ASCII "BRYH"
        assert_eq!(HANDOFF_VERSION, 4);
        assert_eq!(INIT_SEGS_MAX, 32);
        assert_eq!(HANDOFF_SIZE, 384);
        assert_eq!(INIT_SEG_SIZE, 16);
        // 单页自含执法点：32×16 + 384 = 896 < 4096。
        assert_eq!(
            INIT_SEGS_MAX as u64 * INIT_SEG_SIZE + HANDOFF_SIZE,
            896
        );
        assert!(INIT_SEGS_MAX as u64 * INIT_SEG_SIZE + HANDOFF_SIZE < 4096);
        assert_eq!(SEGS_BASE_OFF_V4, 384);
        assert_eq!(SEGS_BASE_OFF_V3, 232);
        assert_eq!(SEGS_BASE_OFF_V2, 176);
        assert_eq!(SEGS_BASE_OFF_V1, 128);
        // v3 布局同自含（232B 头 + 512 = 744 < 4KiB）。
        assert!(INIT_SEGS_MAX as u64 * INIT_SEG_SIZE + SEGS_BASE_OFF_V3 < 4096);
        // v1 布局同自含（128B 头 + 512 = 640 < 4KiB）。
        assert!(INIT_SEGS_MAX as u64 * INIT_SEG_SIZE + SEGS_BASE_OFF_V1 < 4096);
        // DTB 魔数（BE 0xD00D_FEED）与 HANDOFF_MAGIC 互不碰撞——按 BRYH
        // 认领不会误吞 DTB（probe 头注契约）。
        assert_ne!(HANDOFF_MAGIC, 0xD00D_FEED);
        assert_ne!(HANDOFF_MAGIC, 0xFEED_D00D);
        // 偏移分派表：头只增不迁移回。
        assert!(SEGS_BASE_OFF_V1 < SEGS_BASE_OFF_V2);
        assert!(SEGS_BASE_OFF_V2 < SEGS_BASE_OFF_V3);
        assert!(SEGS_BASE_OFF_V3 < SEGS_BASE_OFF_V4);
        // 分派函数逐版钉板（v0 按 v1 基址判——kernel 侧仅 version≥1 消费）。
        assert_eq!(segs_base_off(0), SEGS_BASE_OFF_V1);
        assert_eq!(segs_base_off(1), SEGS_BASE_OFF_V1);
        assert_eq!(segs_base_off(2), SEGS_BASE_OFF_V2);
        assert_eq!(segs_base_off(3), SEGS_BASE_OFF_V3);
        assert_eq!(segs_base_off(4), SEGS_BASE_OFF_V4);
        assert_eq!(segs_base_off(u32::MAX), SEGS_BASE_OFF_V4);
    }

    // ---- v4 字段访问纯函数：偏移表钉板 + 越界读零 + 门函数 ----

    #[test]
    fn test_v4_field_offsets_pinned() {
        // 规划九字段（232..312）+ 本刀七字段（312..384）逐偏移钉板——与
        // kernel/src/handoff.rs `offset_of!` 执法表同值（双镜像纪律）。
        let want: &[(usize, &str)] = &[
            (OFF_BOOT_STATE, "boot_state"),
            (OFF_BOOT_REASON, "boot_reason"),
            (OFF_EARLY_UART_PADDR, "early_uart_paddr"),
            (OFF_EARLY_UART_BAUD, "early_uart_baud"),
            (OFF_EARLY_UART_TYPE, "early_uart_type"),
            (OFF_FDT_PADDR, "fdt_paddr"),
            (OFF_INITRD_MEAS_ROOT, "initrd_meas_root"),
            (OFF_INITRD_SIG_OFF, "initrd_sig_off"),
            (OFF_INITRD_SIG_LEN, "initrd_sig_len"),
            (OFF_BOOT_FACE, "boot_face"),
            (OFF_FB_FLAGS, "fb_flags"),
            (OFF_FB_HZ, "fb_hz"),
            (OFF_LOADER_LOG_LEN, "loader_log_len"),
            (OFF_LOADER_LOG_PA, "loader_log_pa"),
            (OFF_LOGO_RECT, "logo_rect"),
            (OFF_LOADER_MS, "loader_ms"),
            (OFF_R4, "_r4"),
        ];
        let got: Vec<(usize, &str)> = want.to_vec();
        let mut sorted = got.clone();
        sorted.sort();
        assert_eq!(got, sorted, "偏移表须严格递增（无重叠）");
        assert_eq!(want.first().unwrap().0, 232);
        assert_eq!(want.last().unwrap().0, 376);
        assert_eq!(OFF_LOGO_RECT + 16, OFF_LOADER_MS);
        assert_eq!(OFF_LOADER_MS + 24, OFF_R4);
    }

    #[test]
    fn test_v4_accessors_roundtrip() {
        // 合成一页：写入各字段再经访问函数读回（LE）。
        let mut page = [0u8; 4096];
        page[OFF_BOOT_STATE..OFF_BOOT_STATE + 4].copy_from_slice(&4u32.to_le_bytes());
        page[OFF_BOOT_REASON..OFF_BOOT_REASON + 4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        page[OFF_EARLY_UART_PADDR..OFF_EARLY_UART_PADDR + 8].copy_from_slice(&0x0900_0000u64.to_le_bytes());
        page[OFF_EARLY_UART_BAUD..OFF_EARLY_UART_BAUD + 4].copy_from_slice(&115200u32.to_le_bytes());
        page[OFF_EARLY_UART_TYPE..OFF_EARLY_UART_TYPE + 4].copy_from_slice(&2u32.to_le_bytes());
        page[OFF_FDT_PADDR..OFF_FDT_PADDR + 8].copy_from_slice(&0x4000_0000u64.to_le_bytes());
        page[OFF_BOOT_FACE..OFF_BOOT_FACE + 4].copy_from_slice(&1u32.to_le_bytes());
        page[OFF_FB_FLAGS..OFF_FB_FLAGS + 4].copy_from_slice(&(FB_FLAG_LOGO_DRAWN | FB_FLAG_FB_OWNED).to_le_bytes());
        page[OFF_FB_HZ..OFF_FB_HZ + 4].copy_from_slice(&60u32.to_le_bytes());
        page[OFF_LOADER_LOG_LEN..OFF_LOADER_LOG_LEN + 4].copy_from_slice(&777u32.to_le_bytes());
        page[OFF_LOADER_LOG_PA..OFF_LOADER_LOG_PA + 8].copy_from_slice(&0x4000_1000u64.to_le_bytes());
        for (i, v) in [11u32, 22, 33, 44].iter().enumerate() {
            let o = OFF_LOGO_RECT + 4 * i;
            page[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        for (i, v) in [5u32, 50, 120, 300, 411, 0].iter().enumerate() {
            let o = OFF_LOADER_MS + 4 * i;
            page[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        assert_eq!(boot_state(&page), 4);
        assert_eq!(boot_reason(&page), 0xFFFF_FFFF);
        assert_eq!(early_uart(&page), (0x0900_0000, 115200, 2));
        assert_eq!(fdt_paddr(&page), 0x4000_0000);
        assert_eq!(boot_face(&page), 1);
        assert_eq!(fb_flags(&page), FB_FLAG_LOGO_DRAWN | FB_FLAG_FB_OWNED);
        assert_eq!(fb_hz(&page), 60);
        assert_eq!(loader_log_len(&page), 777);
        assert_eq!(loader_log_pa(&page), 0x4000_1000);
        assert_eq!(logo_rect(&page), [11, 22, 33, 44]);
        assert_eq!(loader_ms(&page), [5, 50, 120, 300, 411, 0]);
        // 位常量冻结值。
        assert_eq!(FB_FLAG_LOGO_DRAWN, 1);
        assert_eq!(FB_FLAG_FB_OWNED, 2);
        assert_eq!(FB_FLAG_FB_IS_BLT_ONLY, 4);
        assert_eq!((BOOT_FACE_SPLASH, BOOT_FACE_VERBOSE, BOOT_FACE_HEADLESS), (0, 1, 2));
        assert_eq!(LOADER_LOG_CAP, 2048);
        // 短切片越界读按零（不 panic）。
        let short = [0u8; 320];
        assert_eq!(boot_face(&short), 0);
        assert_eq!(loader_log_pa(&short), 0);
        assert_eq!(logo_rect(&short), [0; 4]);
        assert_eq!(loader_ms(&short), [0; 6]);
        assert_eq!(rd32(&short, 317), 0);
        assert_eq!(rd64(&short, 312), 0);
    }

    #[test]
    fn test_boot_face_norm() {
        assert_eq!(boot_face_norm(0), 0);
        assert_eq!(boot_face_norm(1), 1);
        assert_eq!(boot_face_norm(2), 2);
        assert_eq!(boot_face_norm(3), 0);
        assert_eq!(boot_face_norm(u32::MAX), 0);
    }

    #[test]
    fn test_loader_log_gate_table() {
        let pa = RB + 0x1000;
        // 合法：页对齐、len 在帽内、落窗。
        assert_eq!(loader_log_gate(pa, 1, 2048, RB, RT), Some((pa, 1)));
        assert_eq!(loader_log_gate(pa, 2048, 2048, RB, RT), Some((pa, 2048)));
        assert_eq!(loader_log_gate(RT - 0x1000, 0x800, 2048, RB, RT), Some((RT - 0x1000, 0x800)));
        // 缺席语义：pa=0 或 len=0 → None（双字段同判）。
        assert_eq!(loader_log_gate(0, 0, 2048, RB, RT), None);
        assert_eq!(loader_log_gate(0, 10, 2048, RB, RT), None);
        assert_eq!(loader_log_gate(pa, 0, 2048, RB, RT), None);
        // 帽：len > cap → None。
        assert_eq!(loader_log_gate(pa, 2049, 2048, RB, RT), None);
        assert_eq!(loader_log_gate(pa, u32::MAX, 2048, RB, RT), None);
        // 不对齐 → None。
        assert_eq!(loader_log_gate(pa + 4, 10, 2048, RB, RT), None);
        assert_eq!(loader_log_gate(pa + 0x800, 10, 2048, RB, RT), None);
        // 窗界：pa < RB / end > RT → None；回卷 → None。
        assert_eq!(loader_log_gate(RB - 0x1000, 10, 2048, RB, RT), None);
        assert_eq!(loader_log_gate(RT - 0x1000, 0x1001, 4096, RB, RT), None);
        assert_eq!(loader_log_gate(u64::MAX - 0xFFF, 16, 2048, RB, RT), None);
    }

    // ---- bootinfo：域偏移与位布局钉板 ----

    #[test]
    fn test_bootinfo_offsets_pinned() {
        use bootinfo::*;
        assert_eq!(PAGE, 4096);
        assert_eq!(OFF_FB_PA, 0);
        assert_eq!(OFF_W, 8);
        assert_eq!(OFF_H, 16);
        assert_eq!(OFF_STRIDE, 24);
        assert_eq!(OFF_FMT, 32);
        assert_eq!(OFF_GUI_MODE, 40);
        assert_eq!(OFF_HZ, 48);
        assert_eq!((OFF_PANEL_D7, OFF_PANEL_D8), (56, 64));
        assert_eq!(OFF_FLAGS, 72);
        assert_eq!(OFF_KERNEL_TRUTH, 80);
        assert_eq!(OFF_LOADER_LOG_LEN, 88);
        assert_eq!(OFF_LOGO_RECT, 96);
        assert_eq!(OFF_R14, 104);
        assert_eq!(OFF_LOADER_LOG, 512);
        assert_eq!(LOADER_LOG_CAP, 2048);
        assert_eq!((GUI_NON, GUI_SPLASH, GUI_VERBOSE), (0, 1, 2));
        assert_eq!(FLAG_PROD_FORM, 1 << 8);
        assert_eq!(FLAG_LOGO_DRAWN, 1 << 9);
        assert_eq!(FLAG_FB_IS_BLT_ONLY, 1 << 10);
        assert_eq!(TRUTH_STAGE_SHIFT, 16);
        assert_eq!(TRUTH_BAR_DRAWN, 1 << 24);
    }

    #[test]
    fn test_bootinfo_pack_unpack() {
        use bootinfo::*;
        // 域 10：face 低 8 位、三旗各一位，高位零。
        let v = flags_pack(2, true, true, false);
        assert_eq!(v, 2 | FLAG_PROD_FORM | FLAG_LOGO_DRAWN);
        assert_eq!(flags_unpack(v), (2, true, true, false));
        assert_eq!(flags_unpack(0), (0, false, false, false));
        // face 超 8 位夹取。
        assert_eq!(flags_unpack(flags_pack(0x1FF, false, false, false)).0, 0xFF);
        // 域 11：千分率 1000、阶段 28、条区旗。
        let t = truth_pack(1000, 28, true);
        assert_eq!(truth_unpack(t), (1000, 28, true));
        assert_eq!(truth_unpack(truth_pack(990, 14, false)), (990, 14, false));
        assert_eq!(truth_unpack(0), (0, 0, false));
        // 夹取：千分率 16 位、阶段 8 位。
        assert_eq!(truth_unpack(truth_pack(0x1_0005, 0x1FF, false)), (5, 0xFF, false));
        // 域 13：四 u16 压一 u64。
        let r = logo_rect_pack([1, 2, 3, 4]);
        assert_eq!(r, 0x0004_0003_0002_0001);
        assert_eq!(logo_rect_unpack(r), [1, 2, 3, 4]);
        assert_eq!(logo_rect_unpack(logo_rect_pack([0x1_0009, 0, 0, 0])), [9, 0, 0, 0]);
        // 页内写读往返与越界 no-op。
        let mut page = [0u8; PAGE];
        wr64(&mut page, OFF_FLAGS, v);
        wr64(&mut page, OFF_KERNEL_TRUTH, t);
        wr64(&mut page, OFF_LOADER_LOG_LEN, 777);
        wr64(&mut page, OFF_LOGO_RECT, r);
        assert_eq!(rd64(&page, OFF_FLAGS), v);
        assert_eq!(rd64(&page, OFF_KERNEL_TRUTH), t);
        assert_eq!(rd64(&page, OFF_LOADER_LOG_LEN), 777);
        assert_eq!(rd64(&page, OFF_LOGO_RECT), r);
        assert_eq!(rd64(&page, OFF_R14), 0);
        let mut tiny = [0u8; 8];
        wr64(&mut tiny, 40, 1); // 越界 no-op 不 panic
        assert_eq!(tiny, [0u8; 8]);
        assert_eq!(rd64(&tiny, 40), 0);
    }

    // ---- probe_gate：对齐/窗界/magic/version 表驱动 ----

    #[test]
    fn test_probe_gate_table() {
        // (x0, magic, version, expect)——合法基址取窗内 8 对齐点。
        let ok_pa: u64 = RB + 0x1000;
        let cases: &[(u64, u32, u32, bool)] = &[
            // 命中四形：v0/v1/v2/v3/v4 全认（probe 认 ≤ 当前版）。
            (ok_pa, HANDOFF_MAGIC, 0, true),
            (ok_pa, HANDOFF_MAGIC, 1, true),
            (ok_pa, HANDOFF_MAGIC, 2, true),
            (ok_pa, HANDOFF_MAGIC, 3, true),
            (ok_pa, HANDOFF_MAGIC, 4, true),
            // magic 不中：DTB 指针（0xD00D_FEED BE 读出 LE 形）/任意值。
            (ok_pa, 0xD00D_FEED, 2, false),
            (ok_pa, 0xFEED_D00D, 1, false),
            (ok_pa, 0, 0, false),
            // 版本不识别（>v4）→ None：fail-safe 降级既有路。
            (ok_pa, HANDOFF_MAGIC, 5, false),
            (ok_pa, HANDOFF_MAGIC, u32::MAX, false),
            // 对齐拒：x0 非 8 对齐（页对齐但差 4——最易混形）。
            (ok_pa + 4, HANDOFF_MAGIC, 2, false),
            (ok_pa + 1, HANDOFF_MAGIC, 2, false),
            // x0=0（QEMU -kernel 实测首参）：过对齐、窗外（< RB）→ None。
            (0, HANDOFF_MAGIC, 2, false),
            // 窗界：基址 = RB 恰入（边界含）；基址 < RB 拒。
            (RB, HANDOFF_MAGIC, 2, true),
            (RB - 8, HANDOFF_MAGIC, 2, false),
            // 顶界：end = x0+384 恰 ≤ RT 过；end > RT 拒（半开窗）。
            (RT - HANDOFF_SIZE, HANDOFF_MAGIC, 2, true),
            (RT - HANDOFF_SIZE + 8, HANDOFF_MAGIC, 5, false),
        ];
        for &(x0, m, v, want) in cases {
            assert_eq!(probe_gate(x0, m, v, RB, RT), want, "x0={:#x}", x0);
        }
    }

    #[test]
    fn test_probe_gate_wraparound_reject() {
        // 回卷拒：u64::MAX 附近 checked_add 溢出 → false（kernel 侧
        // usize checked_add 同形——地址环绕不得误判窗内）。
        assert!(!probe_gate(u64::MAX, HANDOFF_MAGIC, 2, RB, RT));
        assert!(!probe_gate(u64::MAX - 100, HANDOFF_MAGIC, 2, RB, RT));
        // 溢出点恰在界外也是拒（checked 语义 = 回卷不算窗内）。
        assert!(!probe_gate(u64::MAX - 175, HANDOFF_MAGIC, 2, 0, u64::MAX));
        // 对照：全域窗 [0, u64::MAX) 内 8 对齐低址 + 命中形过（checked
        // 只拒回卷，不拒低址）。
        assert!(probe_gate(0x1000, HANDOFF_MAGIC, 2, 0, u64::MAX));
        // 全域窗顶（对齐顶 top = ...FF0）：end = x0+176 恰 = top 过（半开
        // 含顶前）；再 +8 越顶拒。u64::MAX 本身非 8 对齐——对齐门先拒。
        let top = 0xFFFF_FFFF_FFFF_FFF0u64;
        assert!(!probe_gate(u64::MAX, HANDOFF_MAGIC, 2, 0, top));
        assert!(probe_gate(top - HANDOFF_SIZE, HANDOFF_MAGIC, 2, 0, top));
        assert!(!probe_gate(top - HANDOFF_SIZE + 8, HANDOFF_MAGIC, 2, 0, top));
    }

    #[test]
    fn test_probe_gate_dtb_pointer_shape() {
        // QEMU -kernel 路 x0 = DTB PA（窗内 8 对齐真形）——magic 不中
        // 走原路零扰动（probe 头注：未中 → None，DTB/fw_cfg 原路）。
        // DTB 常落窗内中部（QEMU virt 默认 high DTB 区），取窗内中点对齐。
        let dtb_pa = RB + 0x0800_0000;
        assert!(dtb_pa < RT && dtb_pa & 7 == 0);
        assert!(!probe_gate(dtb_pa, 0xFEED_D00D, 0, RB, RT));
        // x0=0 形（无 DTB）：窗外拒在前，magic 无从读——None。
        assert!(!probe_gate(0, 0, 0, RB, RT));
    }

    // ---- init_segs_gate：count/自相对/段几何 表驱动 ----

    #[test]
    fn test_init_segs_gate_count_zero_absence_semantics() {
        // count=0 双形：pa=0 → Some（无 INITRD 合法缺席）；pa≠0 → None
        // （零值缺席语义——禁只看 count，handoff.rs 头注裁决 B）。
        let empty: &[(u64, u64)] = &[];
        assert_eq!(init_segs_gate(2, RB, 0, 0, empty, RB, RT), Some(()));
        assert_eq!(init_segs_gate(1, RB, 0, 0, empty, RB, RT), Some(()));
        assert_eq!(init_segs_gate(2, RB, RB + 176, 0, empty, RB, RT), None);
        assert_eq!(init_segs_gate(2, RB, 0xDEAD_BEEF, 0, empty, RB, RT), None);
    }

    #[test]
    fn test_init_segs_gate_count_cap() {
        // 越顶拒：count > 32 = 递送面违约（单页自含执法点）。
        let hpa = RB;
        let segs32 = vec![(RB + 0x1000, 0x1000u64); 32];
        // 32 段全合法形：自相对 + 每段几何过 → Some。
        assert_eq!(
            init_segs_gate(2, hpa, hpa + 176, 32, &segs32, RB, RT),
            Some(())
        );
        // 33 段：count 越顶拒（切片内容无所谓——count 门在前）。
        let segs33 = vec![(RB + 0x1000, 0x1000u64); 33];
        assert_eq!(
            init_segs_gate(2, hpa, hpa + 176, 33, &segs33, RB, RT),
            None
        );
        // u32 极端值同样拒（截断/垃圾不进段循环）。
        assert_eq!(
            init_segs_gate(2, hpa, hpa + 176, u32::MAX, &segs33, RB, RT),
            None
        );
    }

    #[test]
    fn test_init_segs_gate_self_relative_dispatch() {
        // 同页自相对契约按 version 分派：v2 基址 @176 / v1 @128。
        let hpa = RB;
        let one = [(RB + 0x2000, 0x1000u64)];
        // v2：hpa+176 命中；hpa+128（v1 形）→ 拒（版本分派不互通）。
        assert_eq!(
            init_segs_gate(2, hpa, hpa + 176, 1, &one, RB, RT),
            Some(())
        );
        assert_eq!(init_segs_gate(2, hpa, hpa + 128, 1, &one, RB, RT), None);
        // v1：hpa+128 命中；hpa+176 → 拒（旧装载器头形互斥）。
        assert_eq!(
            init_segs_gate(1, hpa, hpa + 128, 1, &one, RB, RT),
            Some(())
        );
        assert_eq!(init_segs_gate(1, hpa, hpa + 176, 1, &one, RB, RT), None);
        // v0：version<1 走 init_blob_* 原路，分段门按 v1 基址判（kernel
        // 侧仅 version≥1 消费者调用——此处钉 v0 不落 v2 基址形）。
        assert_eq!(
            init_segs_gate(0, hpa, hpa + 128, 1, &one, RB, RT),
            Some(())
        );
        // v3：基址 @232 命中；@176（v2 形）→ 拒。
        assert_eq!(
            init_segs_gate(3, hpa, hpa + 232, 1, &one, RB, RT),
            Some(())
        );
        assert_eq!(init_segs_gate(3, hpa, hpa + 176, 1, &one, RB, RT), None);
        // v4：基址 @384 命中；@232（v3 形）→ 拒（版本分派不互通）。
        assert_eq!(
            init_segs_gate(4, hpa, hpa + 384, 1, &one, RB, RT),
            Some(())
        );
        assert_eq!(init_segs_gate(4, hpa, hpa + 232, 1, &one, RB, RT), None);
        assert_eq!(init_segs_gate(4, hpa, hpa + 312, 1, &one, RB, RT), None);
        // 全零基址 + 非零 count → 拒（自相对门拒 0 基址段形）。
        assert_eq!(init_segs_gate(2, hpa, 0, 1, &one, RB, RT), None);
        // 回卷拒：hpa 近 u64 顶 + 176 溢出 → None（checked_add）。
        // （期望基址参数用 wrapping 形——测的就是 gate 内 checked 拒。）
        let wrap_hpa = u64::MAX - 100;
        assert_eq!(
            init_segs_gate(2, wrap_hpa, wrap_hpa.wrapping_add(176), 1, &one, RB, RT),
            None
        );
    }

    #[test]
    fn test_init_segs_gate_segment_geometry_table() {
        let hpa = RB;
        let base = hpa + 176;
        // (pa, len, expect)——单段形，其余参数恒合法。
        let cases: &[(u64, u64, bool)] = &[
            // 合法：窗内页对齐非零段（页倍/页内截断末段均可）。
            (RB + 0x1000, 0x1000, true),
            (RB + 0x1000, 1, true),        // len=1 末段页内截断
            (RB + 0x1000, 0xfff, true),    // 页内非页倍
            (RT - 0x1000, 0x1000, true),   // 顶界恰贴
            // pa 违法：零 / 非 4KiB 对齐（页对齐差 1/差 0x800）。
            (0, 0x1000, false),
            (RB + 0x1001, 0x1000, false),
            (RB + 0x1800, 0x1000, false),
            // len 违法：零。
            (RB + 0x1000, 0, false),
            // 窗界：pa < RB 拒（含回卷后落窗下的伪合法形）。
            (RB - 0x1000, 0x1000, false),
            (0x1000, 0x1000, false),
            // end 越顶拒：pa 窗内但 pa+len > RT。
            (RT - 0x1000, 0x1001, false),
            (RT - 0x800, 0x1000, false),
            (RB + 0x1000, u64::MAX, false), // len 极值回卷后越顶
        ];
        for &(pa, len, want) in cases {
            let segs = [(pa, len)];
            assert_eq!(
                init_segs_gate(2, hpa, base, 1, &segs, RB, RT),
                if want { Some(()) } else { None },
                "pa={:#x} len={:#x}",
                pa,
                len
            );
        }
    }

    #[test]
    fn test_init_segs_gate_slice_count_mismatch() {
        // 切片长度与 count 不一致 → None（kernel 壳 from_raw_parts(count)
        // 恒等长；host 显式钉错配调用防御）。
        let hpa = RB;
        let one = [(RB + 0x1000, 0x1000u64)];
        assert_eq!(init_segs_gate(2, hpa, hpa + 176, 2, &one, RB, RT), None);
        let two = [(RB + 0x1000, 0x1000u64), (RB + 0x2000, 0x800u64)];
        assert_eq!(init_segs_gate(2, hpa, hpa + 176, 1, &two, RB, RT), None);
    }

    #[test]
    fn test_init_segs_gate_multi_segment_mixed_reject() {
        // 多段混合形：任一段违约整体拒（一票否决——整源降级「无 rootfs」
        // 存活，boot 期无 panic 纪律）。合法 32 段中埋一段毒段。
        let hpa = RB;
        let mut segs: Vec<(u64, u64)> = (0..32)
            .map(|i| (RB + 0x1000 + (i as u64) * 0x1000, 0x1000))
            .collect();
        assert_eq!(
            init_segs_gate(2, hpa, hpa + 176, 32, &segs, RB, RT),
            Some(())
        );
        segs[17] = (0xBEEF, 0x1000); // 毒段：非对齐 + 窗外
        assert_eq!(
            init_segs_gate(2, hpa, hpa + 176, 32, &segs, RB, RT),
            None
        );
        // 段区重叠不在本面（BerryBoot 逐段 AllocatePages 出品互斥；
        // 消费侧按序拼装无重叠假设——handoff.rs 同口径，不越权加律）。
    }

    // ---- gop_gate：四非零 + fmt≤2 表驱动 ----

    #[test]
    fn test_probe_bounds_ok_mirror() {
        // 前置门与全门界检面逐形一致（probe_gate 的界检子集——kernel 壳
        // 解引用前单独调用的面）。
        let ok_pa: u64 = RB + 0x1000;
        assert!(probe_bounds_ok(ok_pa, RB, RT));
        assert!(probe_bounds_ok(RB, RB, RT));
        assert!(probe_bounds_ok(RT - HANDOFF_SIZE, RB, RT));
        assert!(!probe_bounds_ok(0, RB, RT));
        assert!(!probe_bounds_ok(RB - 8, RB, RT));
        assert!(!probe_bounds_ok(RT - HANDOFF_SIZE + 8, RB, RT));
        assert!(!probe_bounds_ok(ok_pa + 4, RB, RT));
        assert!(!probe_bounds_ok(u64::MAX, RB, RT));
    }

    #[test]
    fn test_gop_gate_table() {
        // (fb, w, h, stride, fmt, expect)。
        let cases: &[(u64, u32, u32, u32, u32, bool)] = &[
            // 合法三 fmt（0=RGBx 1=BGRx 2=BitMask）。
            (0x4000_0000, 800, 600, 3200, 0, true),
            (0x4000_0000, 800, 600, 3200, 1, true),
            (0x4000_0000, 800, 600, 3200, 2, true),
            // 全零缺席形（QEMU -kernel 路/无显示 EFI 路）：拒。
            (0, 0, 0, 0, 0, false),
            // 四非零门逐位：任一为零拒。
            (0, 800, 600, 3200, 0, false),
            (0x4000_0000, 0, 600, 3200, 0, false),
            (0x4000_0000, 800, 0, 3200, 0, false),
            (0x4000_0000, 800, 600, 0, 0, false),
            // fmt=3 BltOnly：无线性帧缓冲拒（装载器已按缺席递送，双保险）。
            (0x4000_0000, 800, 600, 3200, 3, false),
            // fmt 垃圾极值拒。
            (0x4000_0000, 800, 600, 3200, u32::MAX, false),
            // 几何极小合法形（1×1 最小线性缓冲）。
            (0x4000_0000, 1, 1, 4, 0, true),
        ];
        for &(fb, w, h, s, f, want) in cases {
            assert_eq!(gop_gate(fb, w, h, s, f), want, "fb={:#x} f={}", fb, f);
        }
    }

    // ---- v10_gate：meas 全零/off-len 双非零同判/槽区落窗 表驱动（P3）----

    #[test]
    fn test_v10_gate_table() {
        let meas = [0x5au8; 32]; // 已度量形（BerryBoot 验过填值）
        let zero = [0u8; 32]; // 未度量形（现状/验败降级——决策表第一行）
        // (meas, off, len, expect)——合法槽取窗内点。
        let slot_pa: u64 = RB + 0x3000;
        let cases: &[([u8; 32], u64, u64, bool)] = &[
            // 决策表第三行：非零×双非零×窗内 → true（四态全判定可用）。
            (meas, slot_pa, 64, true),
            (meas, RB, 64, true),        // 基址恰 = ram_base（边界含）
            (meas, RT - 64, 64, true),   // end 恰 = ram_top（半开含顶前）
            // 决策表第一行：meas 全零 = 未度量 → 恒 false（off/len 无关
            // ——单看槽占用不构成「验过」）。
            (zero, slot_pa, 64, false),
            (zero, 0, 0, false),
            (zero, 0, 64, false),
            (zero, slot_pa, 0, false),
            // 半装态：meas 非零但 off/len 任一为零 → false（双非零同判
            // ——BerryBoot 填槽纪律恒成对写，禁只看 off）。
            (meas, 0, 0, false),
            (meas, 0, 64, false),
            (meas, slot_pa, 0, false),
            // 窗界：off < ram_base 拒；end > ram_top 拒。
            (meas, RB - 8, 64, false),
            (meas, 0x1000, 64, false),
            (meas, RT - 63, 64, false),
            (meas, RT - 0x1000, 0x2000, false),
            // len 极值回卷后越顶拒（checked_add）。
            (meas, slot_pa, u64::MAX, false),
            (meas, slot_pa, u64::MAX - slot_pa + 1, false),
            // 64B 签名槽现役形（KERNEL.SIG 裸签尺寸——P3 最小闭环）。
            (meas, slot_pa, 64, true),
        ];
        for &(m, off, len, want) in cases {
            assert_eq!(v10_gate(&m, off, len, RB, RT), want, "off={:#x} len={:#x}", off, len);
        }
    }

    #[test]
    fn test_v10_gate_wraparound_reject() {
        // 回卷拒：off 近 u64 顶 + len 溢出 → false（checked_add 同
        // probe_bounds_ok/init_segs_gate 族语义——地址环绕不得误判窗内）。
        let meas = [1u8; 32];
        assert!(!v10_gate(&meas, u64::MAX, 1, RB, RT));
        assert!(!v10_gate(&meas, u64::MAX - 32, 64, RB, RT));
        // 对照：恰好不溢出的顶界形（全域窗）过。
        assert!(v10_gate(&meas, u64::MAX - 64, 64, 0, u64::MAX));
        // 全零 meas 在全域窗同样 false（meas 门先于窗界——决策表第一行
        // 恒静默，与窗参数无关）。
        assert!(!v10_gate(&[0u8; 32], u64::MAX - 64, 64, 0, u64::MAX));
    }

    // ---- P0 巡检（URG-20261207-040514）：不可信输入的对抗边界 ----
    //
    // 三族缺口补钉：① 页读写面的回卷点（`off + n` 裸加——旧形 debug panic）；
    // ② 五门的退化窗（ram_base == ram_top / 倒序窗）须 fail-closed；③ 值域
    // 极值与单字节激励（one-hot）——防「全零判」与「夹取」被切片范围突变体
    // 走私。期望值全部手算（不从被测物反推）。

    #[test]
    fn test_page_rw_overflow_point_no_panic() {
        // 回卷点：off 落 (usize::MAX - 8, usize::MAX]——n=4 与 n=8 两窗各自
        // 的溢出前一位到顶。契约：读按零、写 no-op（页逐字节不动）。
        let page = [0xA5u8; 64];
        for off in [
            usize::MAX - 7,
            usize::MAX - 4,
            usize::MAX - 3,
            usize::MAX - 1,
            usize::MAX,
        ] {
            assert_eq!(rd32(&page, off), 0, "rd32 off={:#x}", off);
            assert_eq!(rd64(&page, off), 0, "rd64 off={:#x}", off);
            assert_eq!(bootinfo::rd64(&page, off), 0, "bootinfo::rd64 off={:#x}", off);
            let mut m = page;
            bootinfo::wr64(&mut m, off, u64::MAX);
            assert_eq!(m, page, "wr64 回卷点 no-op off={:#x}", off);
        }
        // 恰界（页长 64）：末窗 [60,64)/[56,64) 恰读全 A5；差 1 起越界读零。
        assert_eq!(rd32(&page, 60), 0xA5A5_A5A5);
        assert_eq!(rd32(&page, 61), 0);
        assert_eq!(rd32(&page, 64), 0);
        assert_eq!(rd64(&page, 56), 0xA5A5_A5A5_A5A5_A5A5);
        assert_eq!(rd64(&page, 57), 0);
        assert_eq!(bootinfo::rd64(&page, 56), 0xA5A5_A5A5_A5A5_A5A5);
        assert_eq!(bootinfo::rd64(&page, 57), 0);
        // 末窗恰写：LE 落 [56,64)、前 56 字节不动；差 1 起整窗 no-op（无半写）。
        let mut m = page;
        bootinfo::wr64(&mut m, 56, 0x0102_0304_0506_0708);
        assert_eq!(&m[56..], &[0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01]);
        assert!(m[..56].iter().all(|&b| b == 0xA5));
        let mut m = page;
        bootinfo::wr64(&mut m, 57, u64::MAX);
        assert_eq!(m, page, "差 1 越界整窗 no-op");
        // 空页与首窗：任何偏移读零、写 no-op。
        let empty: [u8; 0] = [];
        assert_eq!((rd32(&empty, 0), rd64(&empty, 0), bootinfo::rd64(&empty, 0)), (0, 0, 0));
        let mut e = empty;
        bootinfo::wr64(&mut e, 0, 7);
        assert!(e.is_empty());
    }

    #[test]
    fn test_gates_degenerate_windows_fail_closed() {
        // 退化窗 ram_base == ram_top：任何非空区间都放不下 → 五门全拒。
        let ok_pa: u64 = RB + 0x1000;
        let one = [(RB + 0x1000, 0x1000u64)];
        let meas = [1u8; 32];
        assert!(!probe_bounds_ok(ok_pa, RB, RB));
        assert!(!probe_bounds_ok(RB, RB, RB));
        assert!(!probe_bounds_ok(0, 0, 0));
        assert!(!probe_gate(ok_pa, HANDOFF_MAGIC, 4, RB, RB));
        assert!(!probe_gate(RB, HANDOFF_MAGIC, 4, RB, RB));
        assert_eq!(init_segs_gate(4, RB, RB + 384, 1, &one, RB, RB), None);
        assert_eq!(loader_log_gate(ok_pa, 16, 2048, RB, RB), None);
        assert!(!v10_gate(&meas, ok_pa, 64, RB, RB));
        // 倒序窗 ram_base > ram_top：同样无解 → 全拒（不因比较方向反走私）。
        assert!(!probe_gate(RB + 0x1000, HANDOFF_MAGIC, 4, RT, RB));
        assert!(!probe_gate(RT, HANDOFF_MAGIC, 4, RT, RB));
        assert_eq!(init_segs_gate(4, RB, RB + 384, 1, &one, RT, RB), None);
        assert_eq!(init_segs_gate(4, RB, RB + 384, 1, &[(RT, 0x1000u64)], RT, RB), None);
        assert_eq!(loader_log_gate(RT, 16, 2048, RT, RB), None);
        assert!(!v10_gate(&meas, RT, 64, RT, RB));
        // 缺席臂不看窗：count=0 ∧ pa=0 恒 Some（零值缺席语义先于窗界）。
        let empty: &[(u64, u64)] = &[];
        assert_eq!(init_segs_gate(4, RB, 0, 0, empty, RB, RB), Some(()));
        assert_eq!(init_segs_gate(4, RB, 0, 0, empty, RT, RB), Some(()));
    }

    #[test]
    fn test_v10_gate_meas_one_hot_sweep() {
        // 单字节激励：32 字节里任一位置 standalone 非零（首/尾/中）即「已
        // 度量」——防 all-zero 判被切片范围突变体（漏看首尾字节）走私。
        let slot_pa: u64 = RB + 0x3000;
        for i in 0..32 {
            for bit in [1u8, 0x80] {
                let mut meas = [0u8; 32];
                meas[i] = bit;
                assert!(v10_gate(&meas, slot_pa, 64, RB, RT), "byte {} = {:#x}", i, bit);
            }
        }
        // 对照：全零拒（同槽同窗——变的只有 meas）。
        assert!(!v10_gate(&[0u8; 32], slot_pa, 64, RB, RT));
    }

    #[test]
    fn test_init_segs_gate_v4_base_and_window_edges() {
        let hpa = RB;
        let base = hpa + 384;
        // (pa, len, expect)——v4 基址形；其余参数恒合法。
        let cases: &[(u64, u64, bool)] = &[
            // 基址恰 = ram_base（页对齐下界，边界含）。
            (RB, 0x1000, true),
            (RB, 1, true),
            // 顶界：end 恰 = ram_top 过；多 1 字节拒。
            (RT - 0x1000, 0x1000, true),
            (RT - 0x1000, 0x1001, false),
            (RT, 0x1000, false),
            // 回卷点：pa + len 恰不溢出（end = u64::MAX）但越顶 → 拒；溢出同拒。
            (RB, u64::MAX - RB, false),
            (RB, u64::MAX, false),
            // 对齐差 1 / 差半页。
            (RB + 1, 0x1000, false),
            (RB + 0x800, 0x1000, false),
        ];
        for &(pa, len, want) in cases {
            let segs = [(pa, len)];
            assert_eq!(
                init_segs_gate(4, hpa, base, 1, &segs, RB, RT),
                if want { Some(()) } else { None },
                "pa={:#x} len={:#x}",
                pa,
                len
            );
        }
        // 32 段首段贴基址、末段贴顶界：全过（单页自含的满表形）。
        let full: Vec<(u64, u64)> = (0..32).map(|i| (RB + (i as u64) * 0x1000, 0x1000)).collect();
        assert_eq!(init_segs_gate(4, hpa, base, 32, &full, RB, RT), Some(()));
        // 毒段在末位（循环末次迭代）同样一票否决——防循环上界突变体。
        let mut poisoned = full.clone();
        poisoned[31] = (0xBEEF, 0x1000);
        assert_eq!(init_segs_gate(4, hpa, base, 32, &poisoned, RB, RT), None);
        // 切片短于 count → None（空切片 + count=1）。
        let none: &[(u64, u64)] = &[];
        assert_eq!(init_segs_gate(4, hpa, base, 1, none, RB, RT), None);
        // 未来版本按 v4 表判（一个版本一张偏移表、不再尾追加）。
        assert_eq!(segs_base_off(5), SEGS_BASE_OFF_V4);
        assert_eq!(init_segs_gate(5, hpa, base, 1, &[(RB, 0x1000u64)], RB, RT), Some(()));
    }

    #[test]
    fn test_loader_log_gate_cap_and_address_space_edges() {
        // cap=0：任何非零 len 都越帽（len=0 又落缺席）→ 恒 None。
        assert_eq!(loader_log_gate(RB + 0x1000, 1, 0, RB, RT), None);
        assert_eq!(loader_log_gate(RB + 0x1000, 0, 0, RB, RT), None);
        // pa 恰 = ram_base（页对齐下界，边界含）。
        assert_eq!(loader_log_gate(RB, 1, 2048, RB, RT), Some((RB, 1)));
        // len 恰 = cap 过（cap 非缺省值同样执法）。
        assert_eq!(loader_log_gate(RB, 4096, 4096, RB, RT), Some((RB, 4096)));
        // 地址空间顶（全域窗）：回卷点两侧——pa = u64::MAX - 0xFFF 时
        // len=4095 恰不回卷（end = u64::MAX）过；len=4096 回卷拒。
        let top_pa = u64::MAX - 0xFFF;
        assert_eq!(loader_log_gate(top_pa, 4095, 4096, 0, u64::MAX), Some((top_pa, 4095)));
        assert_eq!(loader_log_gate(top_pa, 4096, 4096, 0, u64::MAX), None);
        // 窗顶恰贴：end == ram_top 过；cap = u32::MAX 不放宽窗界。
        assert_eq!(loader_log_gate(RT - 0x1000, 0x1000, u32::MAX, RB, RT), Some((RT - 0x1000, 0x1000)));
        assert_eq!(loader_log_gate(RT - 0x1000, 0x1001, u32::MAX, RB, RT), None);
    }

    #[test]
    fn test_gop_gate_extremes_are_not_this_faces_law() {
        // 四非零门的值域极值：宽/高/stride 取 u32::MAX 仍过门——几何上界
        // （宽×高×像素字节溢出等）不在本面，由 kernel 壳裁决；fmt 门照常。
        assert!(gop_gate(u64::MAX, u32::MAX, u32::MAX, u32::MAX, 2));
        assert!(!gop_gate(u64::MAX, u32::MAX, u32::MAX, u32::MAX, 3));
        // 单字节激励：四非零门逐字段取 1（最小非零）过。
        assert!(gop_gate(1, 1, 1, 1, 0));
    }

    #[test]
    fn test_accessors_window_isolation_on_soup_pages() {
        // 窗隔离律：每个访问函数只读自己的字段窗 [a,b)——窗外字节全清零
        // 后读数不变；384B 前缀读数与整页相同（不越 384 读）。
        type Acc = fn(&[u8]) -> u64;
        let table: &[(Acc, usize, usize)] = &[
            (|p| boot_state(p) as u64, OFF_BOOT_STATE, OFF_BOOT_STATE + 4),
            (|p| boot_reason(p) as u64, OFF_BOOT_REASON, OFF_BOOT_REASON + 4),
            (|p| early_uart(p).0, OFF_EARLY_UART_PADDR, OFF_EARLY_UART_PADDR + 8),
            (|p| early_uart(p).1 as u64, OFF_EARLY_UART_BAUD, OFF_EARLY_UART_BAUD + 4),
            (|p| early_uart(p).2 as u64, OFF_EARLY_UART_TYPE, OFF_EARLY_UART_TYPE + 4),
            (|p| fdt_paddr(p), OFF_FDT_PADDR, OFF_FDT_PADDR + 8),
            (|p| boot_face(p) as u64, OFF_BOOT_FACE, OFF_BOOT_FACE + 4),
            (|p| fb_flags(p) as u64, OFF_FB_FLAGS, OFF_FB_FLAGS + 4),
            (|p| fb_hz(p) as u64, OFF_FB_HZ, OFF_FB_HZ + 4),
            (|p| loader_log_len(p) as u64, OFF_LOADER_LOG_LEN, OFF_LOADER_LOG_LEN + 4),
            (|p| loader_log_pa(p), OFF_LOADER_LOG_PA, OFF_LOADER_LOG_PA + 8),
            (|p| logo_rect(p)[0] as u64, OFF_LOGO_RECT, OFF_LOGO_RECT + 4),
            (|p| logo_rect(p)[1] as u64, OFF_LOGO_RECT + 4, OFF_LOGO_RECT + 8),
            (|p| logo_rect(p)[2] as u64, OFF_LOGO_RECT + 8, OFF_LOGO_RECT + 12),
            (|p| logo_rect(p)[3] as u64, OFF_LOGO_RECT + 12, OFF_LOGO_RECT + 16),
            (|p| loader_ms(p)[0] as u64, OFF_LOADER_MS, OFF_LOADER_MS + 4),
            (|p| loader_ms(p)[1] as u64, OFF_LOADER_MS + 4, OFF_LOADER_MS + 8),
            (|p| loader_ms(p)[2] as u64, OFF_LOADER_MS + 8, OFF_LOADER_MS + 12),
            (|p| loader_ms(p)[3] as u64, OFF_LOADER_MS + 12, OFF_LOADER_MS + 16),
            (|p| loader_ms(p)[4] as u64, OFF_LOADER_MS + 16, OFF_LOADER_MS + 20),
            (|p| loader_ms(p)[5] as u64, OFF_LOADER_MS + 20, OFF_LOADER_MS + 24),
        ];
        // 确定性字节汤（LCG 高位）：非周期、非全零。
        let soup = |len: usize| -> Vec<u8> {
            let mut s = 0x2545_F491_4F6C_DD1Du64;
            (0..len)
                .map(|_| {
                    s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    (s >> 33) as u8
                })
                .collect()
        };
        let full = soup(4096);
        assert!(full.iter().any(|&b| b != 0));
        for &(acc, a, b) in table {
            let want = acc(&full);
            assert_eq!(acc(&full[..384]), want, "窗 [{},{}) 384B 前缀同读", a, b);
            let mut masked = full.clone();
            for (i, byte) in masked.iter_mut().enumerate() {
                if i < a || i >= b {
                    *byte = 0;
                }
            }
            assert_eq!(acc(&masked), want, "窗 [{},{}) 窗外清零读数不变", a, b);
        }
        // 任意短度的汤页（含 0 与各字段窗的半截）零 panic：访问函数与
        // 「页内原值直喂门」的敌意形都不越界、不 unwind。
        for len in (0..=400usize).chain([4095, 4096]) {
            let p = soup(len);
            let _ = boot_state(&p);
            let _ = boot_reason(&p);
            let _ = early_uart(&p);
            let _ = fdt_paddr(&p);
            let _ = boot_face(&p);
            let _ = fb_flags(&p);
            let _ = fb_hz(&p);
            let _ = logo_rect(&p);
            assert_eq!(loader_ms(&p).len(), 6);
            let _ = loader_log_gate(loader_log_pa(&p), loader_log_len(&p), LOADER_LOG_CAP, RB, RT);
        }
    }

    #[test]
    fn test_bootinfo_pack_extremes_and_bit_isolation() {
        use bootinfo::*;
        // 夹取极值：全 1 输入 → 各域取满、互不串位。
        assert_eq!(truth_unpack(u64::MAX), (0xFFFF, 0xFF, true));
        assert_eq!(logo_rect_unpack(u64::MAX), [0xFFFF; 4]);
        assert_eq!(logo_rect_pack([u32::MAX; 4]), u64::MAX);
        // flags_pack 只产 face 低 8 位 + 三旗；其余位（含 bit 11 硬件加速键
        // ——由 kernel 侧另或入）恒零。
        for face in [0u32, 1, 2, 3, 0x100, u32::MAX] {
            for bits in 0..8u32 {
                let v = flags_pack(face, bits & 1 != 0, bits & 2 != 0, bits & 4 != 0);
                assert_eq!(v & !(FLAG_FACE_MASK | FLAG_PROD_FORM | FLAG_LOGO_DRAWN | FLAG_FB_IS_BLT_ONLY), 0, "face={:#x} bits={}", face, bits);
                assert_eq!(flags_unpack(v), (face & 0xFF, bits & 1 != 0, bits & 2 != 0, bits & 4 != 0));
            }
        }
        // 单旗隔离：unpack 对未知位（含 FLAG_ACCEL_HW 与高位）不误认。
        let (face, prod, logo, blt) = flags_unpack(FLAG_ACCEL_HW | (1 << 12) | (u64::MAX << 32));
        assert_eq!((face, prod, logo, blt), (0, false, false, false));
        assert_eq!(flags_unpack(FLAG_PROD_FORM).1, true);
        assert_eq!(flags_unpack(FLAG_LOGO_DRAWN).2, true);
        assert_eq!(flags_unpack(FLAG_FB_IS_BLT_ONLY).3, true);
        // truth 单分量夹取互不串位。
        assert_eq!(truth_unpack(truth_pack(0x1_0005, 0x1FF, true)), (5, 0xFF, true));
        assert_eq!(truth_unpack(truth_pack(0xFFFF, 0x100, false)), (0xFFFF, 0, false));
    }
}
