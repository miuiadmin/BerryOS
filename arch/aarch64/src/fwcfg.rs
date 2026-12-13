//! QEMU virt fw_cfg（firmware configuration）读面——G-eco 入机侧。
//!
//! 背景（2026-10 实测 QEMU 11，QEMU 源 hw/arm/boot.c 同源）：非 Linux
//! `-kernel` ELF 直加载**不走 Linux boot 协议**——入口 x0=0、RAM 内无 DTB、
//! `-initrd` 整体不加载（initrd/cmdline/dtb 机制全在 is_linux 分支里）。
//! rootfs（initrd 角色）的递送通道改走 **fw_cfg 具名文件**：
//! `-fw_cfg name=opt/berry/rootfs,file=rootfs.cpio` —— 目录自描述（名字+
//! 大小，内核无需 cpio 步进定界）、无魔法地址（boot 期装进内核缓冲）、
//! 可扩展多 blob。真机/Linux boot 协议路径留 DTB 侧（`kernel/src/dtb.rs`，
//! 入口 x0 ≠ 0 时自然生效）。
//!
//! 协议（legacy 无 DMA 面，boot 一次性拷贝无热路径顾虑）：
//! - selector 口（base+8）收**大端** u16 键 → data 口（base+0）按序弹出项字节；
//! - u32 读出的低字节 = 项内**首个**字节（签名 "QEMU" 校验已证此序）——
//!   `to_le_bytes` 回写即保项内字节序，BE 数值字段 `swap_bytes` 还原；
//! - 文件目录（selector 0x19）：u32 count + N×72B 项
//!   `{u32 size, u16 select, u16 reserved, char name[56]}`，size/select 大端。
//!
//! 纪律：MMIO 读失败不设错误面（QEMU 可信），但目录行走全界检、畸形一律
//! `None` 降级（ABI §8.0「永不 panic」同源精神）。

use crate::mmio;
use crate::KERNEL_VA_BASE;

const FW_CFG_BASE: usize = KERNEL_VA_BASE + 0x0902_0000;
const DATA: usize = FW_CFG_BASE;
const SELECTOR: usize = FW_CFG_BASE + 0x8;

const FW_CFG_SIGNATURE: u16 = 0x00;
const FW_CFG_FILE_DIR: u16 = 0x19;

/// rootfs（initrd 角色）的 fw_cfg 具名——justfile `-fw_cfg name=…` 与此处
/// 的单一事实源（两侧对读维护）。
pub const ROOTFS_NAME: &str = "opt/berry/rootfs";

/// 多卷上限（A1-3b）：`opt/berry/rootfs0..9` —— 单数字后缀即够（10 卷 ×
/// 单卷帽 32MiB ≫ 总量帽 128MiB，帽先绑定；mkcpio `--split` 产链对口）。
pub const ROOTFS_VOLS: usize = 10;

/// 按序号查多卷具名项（`opt/berry/rootfs{i}`，i=0..ROOTFS_VOLS——
/// [`ROOTFS_NAME`] 的多卷同位扩面）。越界序号 = 恒 `None`。
pub fn rootfs_volume(i: usize) -> Option<FileEntry> {
    if i >= ROOTFS_VOLS {
        return None;
    }
    // 栈上定格名（17B 定长——HAL 无 alloc，格式化 = 末字节拼数字）。
    let mut name = *b"opt/berry/rootfs0";
    name[16] = b'0' + i as u8;
    let s = core::str::from_utf8(&name).ok()?;
    find_file(s)
}

/// #69 DTB 门：boot 侧按 handoff 的 `fdt_paddr` 走查 DTB（判定律单源
/// `berry_dtbface::has_fw_cfg`），明确无 fw_cfg 节点时调用本函数**关门**。
///
/// 关门后本模块一切公共入口不再触碰 `0x0902_0000`——无该设备的固件上
/// selector 写是 External abort（Parallels 实抓）。缺省开门（QEMU `-kernel`
/// 路 handoff 缺席 / EFI 路固件没递 DTB——`fdt_paddr` 0——都无法判定，
/// 沿旧行为保 QEMU 兼容）。一次性早置：boot 期一次写、之后只读。
static DTB_DENIED: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 关门（#69 门控的写臂——内核 boot 侧唯一调用点）。
pub fn dtb_deny() {
    DTB_DENIED.store(true, core::sync::atomic::Ordering::Relaxed);
}

/// 门态（true = 允许触碰 fw_cfg MMIO）。
fn allowed() -> bool {
    !DTB_DENIED.load(core::sync::atomic::Ordering::Relaxed)
}

/// fw_cfg 在位校验：SIGNATURE 项 = ASCII "QEMU"（低字节 'Q' = 0x51）。
/// #69 门关门时恒 false（不碰 MMIO）。
pub fn present() -> bool {
    if !allowed() {
        return false;
    }
    // SAFETY: selector/data 是对齐 MMIO 口；只读路径无副作用。selector 收
    // BE u16——先 to_be 再整字写（MMIO 总线宽度敏感，不作 u32 拼接）。
    unsafe {
        mmio::write_u16(SELECTOR, FW_CFG_SIGNATURE.to_be());
        mmio::read(DATA) == 0x554D_4551
    }
}

/// 顺序读一个 u32（selector 已设好），按项内字节序解释。
unsafe fn stream_le32() -> u32 {
    mmio::read(DATA)
}

/// fw_cfg 文件目录项。
#[derive(Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub select: u16,
    pub size: u32,
}

/// 在 fw_cfg 文件目录里按名查项；不在位/目录畸形/名字超 55 字节一律 `None`。
///
/// W3-Q86：判定律单源在 berry-fwcfgface（find_file_in）——本函数是它的
/// MMIO 物理臂（selector/data 口读流注入）；count 帽/名帽/无 NUL 项跳过
/// 等判定面与本文件旧内联形逐字同律，语义变更须改 crate 侧单源。
pub fn find_file(name: &str) -> Option<FileEntry> {
    if !allowed() {
        return None; // #69 门：DTB 明确无 fw_cfg——零 MMIO 触碰。
    }
    // SAFETY: 只读 MMIO 流；目录行走全界检在 berry_fwcfgface::find_file_in
    // （count 上限 1024 项防畸形大数——DIR_MAX_ENTRIES 单源）。
    unsafe {
        mmio::write_u16(SELECTOR, FW_CFG_FILE_DIR.to_be());
        let e = berry_fwcfgface::find_file_in(name, &mut MmioStream)?;
        Some(FileEntry { select: e.select, size: e.size })
    }
}

/// MMIO 读臂（berry_fwcfgface::WordStream 的物理实现）：data 口按序弹 u32
/// （项内字节序）。越流不存在（QEMU 目录可信）——臂上恒 Some。
struct MmioStream;

impl berry_fwcfgface::WordStream for MmioStream {
    fn next_u32(&mut self) -> Option<u32> {
        // SAFETY: data 口对齐 MMIO 只读；selector 已由调用方选定。
        Some(unsafe { stream_le32() })
    }
}

/// 把 `entry` 的文件内容整读进 `buf`（`buf.len()` 须恰为 `entry.size`——
/// 由调用方保证；尾字节不足 4 的余数按前缀截取）。
///
/// 返回 false = 项不在位/长度不符（零填充不写入）。
pub fn read_to(entry: &FileEntry, buf: &mut [u8]) -> bool {
    if !allowed() {
        return false; // #69 门。
    }
    if buf.len() != entry.size as usize {
        return false;
    }
    // SAFETY: 只读 MMIO 流；恰读 size 字节后停（不越过项尾）。
    unsafe {
        mmio::write_u16(SELECTOR, entry.select.to_be());
        for chunk in buf.chunks_mut(4) {
            let w = stream_le32().to_le_bytes();
            chunk.copy_from_slice(&w[..chunk.len()]);
        }
    }
    true
}

/// 顺序续读会话（A1-3b）：大 blob 逐 chunk 拼装用——selector **一次选定**，
/// data 口 offset 随每次读自然推进（无 seek；discard 前进 O(n²) 禁）。
/// [`read_to`] 是恰全长整读（单卷小 blob 一次成），本面是它的分块版：
/// 语义约束 = **会话存续期内不得有其他 fw_cfg 访问**（selector 是全局单
/// 活动流——boot 单线程按序使用，无抢占窗）。
pub struct SeqRead {
    /// 判定面单源（W3-Q86）：berry_fwcfgface::SeqState——remaining 守卫 + plan
    /// 4 字节粒度推进律；本结构只持会话状态，判定全走 crate。
    st: berry_fwcfgface::SeqState,
}

impl SeqRead {
    /// 选定 `entry` 开始顺序读（selector 写一次）。空项（size==0）→ `None`。
    pub fn open(entry: &FileEntry) -> Option<SeqRead> {
        if !allowed() {
            return None; // #69 门。
        }
        // SAFETY: 只写 selector 口（选定后 data 口从项首起流）。
        unsafe { mmio::write_u16(SELECTOR, entry.select.to_be()) };
        Some(SeqRead { st: berry_fwcfgface::SeqState::open(entry.size)? })
    }

    /// 顺序读 ≤`buf.len()` 字节（项尾截断），返回实读数（0 = 本项读完）。
    ///
    /// 4 字节粒度约束：data 口按 u32 弹出、尾字节不足 4 的余数按**前缀截取**
    /// （与 [`read_to`] 同序——被截掉的尾 1-3 字节已从流中消费）。因此**非
    /// 末段读**（本步没读到项尾）的实读数向下取整到 4 的倍数——调用方 chunk
    /// 缓冲取 4 的倍数（A1-3b 内核侧 = 4MiB）即天然无截损。判定律（want =
    /// min(buf, remaining)；非末段 `&= !3`）单源在 berry_fwcfgface::SeqState::plan。
    pub fn read(&mut self, buf: &mut [u8]) -> usize {
        let want = self.st.plan(buf.len());
        if want == 0 {
            return 0;
        }
        // SAFETY: 只读 MMIO 流；remaining 守卫（SeqState）保证不越过项尾。
        unsafe {
            for chunk in buf[..want].chunks_mut(4) {
                let w = stream_le32().to_le_bytes();
                chunk.copy_from_slice(&w[..chunk.len()]);
            }
        }
        self.st.advance(want);
        want
    }
}

// ---- GUI P2：ramfb 模式设置（一次性 boot 提交；每帧呈现走共享 RAM 面） ----
//
// QEMU ramfb 的配置项 `etc/ramfb` 是**可写** fw_cfg 文件：28B 大端
// { addr u64, fourcc u32, flags u32, width u32, height u32, stride u32 }。
// 写入必须走 DMA 口（legacy PIO 只读）——这也是本文件从「只读」扩到
// 「一次性写」的全部原因。写成功后 QEMU 立刻替换 scanout surface，VNC
// 与宿主共享 RAM 两侧同时看到新几何；此后客机只画像素，不需要每帧
// commit（宿主 `berry shell` 直接读 `memory-backend-file` 的 RAM 镜）。
//
// 约束：DMA 源缓冲必须在客机物理 RAM 且 PA 正确。这里用 HAL `.bss` 的
// 64B 对齐静态块——内核镜像 VMA = KERNEL_VA_BASE + LMA，故 PA = VA -
// KERNEL_VA_BASE；不依赖分配器，可在 `mm::init` 前调用。

const DMA_REG: usize = FW_CFG_BASE + 0x10;
const DMA_CTRL_ERROR: u32 = 1;
const DMA_CTRL_SELECT: u32 = 1 << 3;
const DMA_CTRL_WRITE: u32 = 1 << 4;

/// 64B 对齐静态块：前 16B = FWCfgDmaAccess 描述符，后 28B = ramfb 配置。
/// 描述符在**客机 RAM**里（fw_cfg DMA 寄存器只收它的 PA），所以数据与
/// 描述符同一块，PA = VA - KERNEL_VA_BASE。
#[repr(align(64))]
struct Align64([u8; 64]);

static mut RAMFB_CFG: Align64 = Align64([0; 64]);

#[inline]
unsafe fn put_be32(p: *mut u8, v: u32) {
    core::ptr::copy_nonoverlapping(v.to_be_bytes().as_ptr(), p, 4);
}

#[inline]
unsafe fn put_be64(p: *mut u8, v: u64) {
    core::ptr::copy_nonoverlapping(v.to_be_bytes().as_ptr(), p, 8);
}

#[inline]
unsafe fn get_be32_volatile(p: *const u8) -> u32 {
    // SAFETY: 调用方传入 64B 对齐的 `RAMFB_CFG` 起始地址，按对齐 u32 volatile 读，
    // 防止 LLVM 在优化/LTO 剖面将 DMA 完成轮询提升出循环导致永久超时。
    u32::from_be((p as *const u32).read_volatile())
}

/// 写 ramfb 配置项：descriptor {control,length,address} + 28B cfg 同块。
/// `data_pa` 指向 cfg 本体；descriptor 在静态块首。返回 false = DMA 拒/超时。
unsafe fn dma_write(select: u16, data_pa: u64, len: u32) -> bool {
    let base = core::ptr::addr_of_mut!(RAMFB_CFG.0) as *mut u8;
    let ctrl = ((select as u32) << 16) | DMA_CTRL_SELECT | DMA_CTRL_WRITE;
    put_be32(base, ctrl);
    put_be32(base.add(4), len);
    put_be64(base.add(8), data_pa);
    // Wave 2K 修复：外设 DMA 门铃前升级为全系统 `dsb sy`（非仅核间 `dsb ish`），
    // 确保描述符与 cfg 载荷对外部 DMA 主设备绝对可见。
    core::arch::asm!("dsb sy", options(nostack, preserves_flags));
    let desc_pa = base as usize - KERNEL_VA_BASE;
    mmio::write_u64(DMA_REG, (desc_pa as u64).to_be());
    for _ in 0..1_000_000 {
        let v = get_be32_volatile(base);
        if v & DMA_CTRL_ERROR != 0 {
            return false;
        }
        if v == 0 {
            core::arch::asm!("dsb sy", options(nostack, preserves_flags));
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// 把 GOP 缓冲切成 `width × height`（stride = width×4）并通知 QEMU。
/// 返回 false = 无 `etc/ramfb` 项/项长非 28/DMA 拒——调用方保持原几何。
pub fn ramfb_set(fb_pa: u64, width: u32, height: u32, stride: u32) -> bool {
    if !allowed() {
        return false; // #69 门（ramfb 走 fw_cfg DMA——同门）。
    }
    let Some(entry) = find_file("etc/ramfb") else {
        crate::uart_puts(b"ramfb: item absent\n");
        return false;
    };
    crate::uart_puts(b"ramfb: select=");
    crate::uart_put_dec(entry.select as u64);
    crate::uart_puts(b" size=");
    crate::uart_put_dec(entry.size as u64);
    crate::uart_puts(b"\n");
    if !berry_fwcfgface::ramfb_cfg_ok(entry.size, width, height, stride) {
        return false;
    }
    // SAFETY: 静态块独占；boot 单线程、任何 EL0 读取之前。
    unsafe {
        let base = core::ptr::addr_of_mut!(RAMFB_CFG.0) as *mut u8;
        let cfg = base.add(16);
        put_be64(cfg, fb_pa);
        put_be32(cfg.add(8), 0x3432_5258); // 'XR24'
        put_be32(cfg.add(12), 0);
        put_be32(cfg.add(16), width);
        put_be32(cfg.add(20), height);
        put_be32(cfg.add(24), stride);
        let cfg_pa = cfg as usize - KERNEL_VA_BASE;
        let ok = dma_write(entry.select, cfg_pa as u64, 28);
        if !ok {
            let base = core::ptr::addr_of_mut!(RAMFB_CFG.0) as *mut u8;
            crate::uart_puts(b"ramfb: dma fail ctrl=");
            crate::uart_put_hex64(get_be32_volatile(base) as u64);
            crate::uart_puts(b" desc_pa=");
            crate::uart_put_hex64((base as usize - KERNEL_VA_BASE) as u64);
            crate::uart_puts(b" cfg_pa=");
            crate::uart_put_hex64(cfg_pa as u64);
            crate::uart_puts(b"\n");
        }
        ok
    }
}
