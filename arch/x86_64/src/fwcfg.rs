//! x86 PVH 的 fw_cfg **legacy I/O 端口**读面（aarch64 `fwcfg.rs` 的同协议移植：那边走 virt
//! MMIO 臂，这边走 0x510/0x511 端口臂）。目录判定律单源在 `berry_fwcfgface::find_file_in`
//! ——本文件只提供 `WordStream` 的端口物理实现，不复制任何判定。
//!
//! 只读、boot 期一次性消费（显示参数等），无热路径；selector 是全局单例，
//! 会话存续期内不得有其他 fw_cfg 访问（与 aarch64 侧同一纪律）。
//!
//! QEMU 对 PVH guest 把 fw_cfg 的 I/O 端口与 MMIO（DMA）两臂同时挂出；legacy 端口读
//! 不需要 DMA 地址协商，是最小面。
//!
//! **踩点留档（2026-12）**：首版按规范 §4.1 字面把 selector 写成两次 `outb`（高字节先、
//! 低字节后）——QEMU 下 `-trace fw_cfg_*` 显示 `inb(0x511)` 到达、`outb(0x510)` 零 select
//! 事件、data 恒 0；一度误判为"QEMU 对 PVH guest 的 PIO 写路由"问题。核 QEMU 源码
//! `hw/nvram/fw_cfg.c`：PIO 臂是 `fw_cfg_comb_mem_ops` **合并口**——`fw_cfg_comb_write`
//! `case 2 → fw_cfg_select`、`case 1 → fw_cfg_write`（v2.4+ 空操作）；两次 1 字节写被当成
//! 两次 data 写。"两字节 BE 写"是 **MMIO ctl 臂**（`fw_cfg_ctl_mem_write`，`size==2`）的
//! 字节序语义，不是 PIO 的宽度语义。修：selector 一次 `outw`。实证：`-fw_cfg
//! name=opt/berry/display,string=800x600@90` → `X86 FWCFG display hz=90 boost_window_us=44444`。

use berry_fwcfgface::{FileEntry, WordStream};

/// legacy I/O 臂：**合并口**（QEMU `fw_cfg_comb_mem_ops`：区域 0x510..0x511 两个字节重叠成
/// 一个 16 位 control 寄存器）——selector 必须 **一次 `outw` 2 字节写**（`fw_cfg_comb_write`
/// `case 2 → fw_cfg_select`）；两次 `outb` 会被当成两次 1 字节 data 写（`case 1 → fw_cfg_write`，
/// v2.4+ 空操作）。规范 §4.1 "big-endian order using two 8-bit writes" 说的是 MMIO ctl 臂的
/// 字节序，不是 PIO 合并口的宽度语义。data 口 0x511 读 = 8 位读（`max_access_size=1`）。
const FW_CFG_SELECTOR: u16 = 0x510;
const FW_CFG_DATA: u16 = 0x511;
const FW_CFG_SIGNATURE: u16 = 0x0000;
/// 文件目录选择子（fw_cfg 规范 `FW_CFG_FILE_DIR`）。
const FW_CFG_FILE_DIR: u16 = 0x19;

/// selector 写：合并口一次 16 位写（x86 PIO 小端 → 低字节落 0x510、高字节落 0x511，QEMU
/// `comb_iomem` 以 `DEVICE_LITTLE_ENDIAN` 解释成 `value = key`）。
///
/// # Safety
/// 只写 selector 口，无副作用。
unsafe fn select(sel: u16) {
    super::outw(FW_CFG_SELECTOR, sel);
}

/// fw_cfg 在位校验：SIGNATURE 项读出 ASCII "QEMU"（与 aarch64 `present()` 同判据）。
pub fn present() -> bool {
    // SAFETY: 只写 selector、只读 data。
    unsafe {
        select(FW_CFG_SIGNATURE);
        let mut s = PortStream;
        s.next_u32() == Some(0x554D_4551)
    }
}

/// 目录项里的名字在 wire 上是**项内字节序**的 u32 流，经 LE 解释后逐字节取；
/// 端口臂按序弹 u32 = 4 次 `inb(data)` 低字节先行。
struct PortStream;

impl WordStream for PortStream {
    fn next_u32(&mut self) -> Option<u32> {
        // SAFETY: 只读 data 口；selector 已由调用方选定。IO 端口读无副作用。
        unsafe {
            let b0 = super::inb(FW_CFG_DATA) as u32;
            let b1 = super::inb(FW_CFG_DATA) as u32;
            let b2 = super::inb(FW_CFG_DATA) as u32;
            let b3 = super::inb(FW_CFG_DATA) as u32;
            Some(b0 | (b1 << 8) | (b2 << 16) | (b3 << 24))
        }
    }
}

/// 按名查目录项；fw_cfg 不在位 / 目录畸形 / 项不存在 → `None`。
pub fn find_file(name: &str) -> Option<FileEntry> {
    // SAFETY: 只写 selector 口、只读 data 口。
    unsafe {
        select(FW_CFG_FILE_DIR);
    }
    berry_fwcfgface::find_file_in(name, &mut PortStream)
}

/// 把 `entry` 整读进 `buf`（`buf.len()` 须恰等于 `entry.size`）。
pub fn read_to(entry: &FileEntry, buf: &mut [u8]) -> bool {
    if buf.len() != entry.size as usize {
        return false;
    }
    // SAFETY: 只写 selector 口、只读 data 口；恰读 size 字节后停。
    unsafe {
        select(entry.select);
        for b in buf.iter_mut() {
            *b = super::inb(FW_CFG_DATA);
        }
    }
    true
}

/// 读 `opt/berry/<key>` 字符串项（NUL/空白剥壳）；不在位/超长 → `None`。
/// 与 aarch64 `display_mode_req` 同款读法，供显示参数与平台小配置消费。
pub fn read_opt_string(key: &str, buf: &mut [u8]) -> Option<usize> {
    // 栈上拼 "opt/berry/<key>"，不分配；`name` 的生命周期收在 find_file 调用内。
    let mut tmp = [0u8; 64];
    let pre = b"opt/berry/";
    if pre.len() + key.len() >= tmp.len() {
        return None;
    }
    tmp[..pre.len()].copy_from_slice(pre);
    tmp[pre.len()..pre.len() + key.len()].copy_from_slice(key.as_bytes());
    let name = core::str::from_utf8(&tmp[..pre.len() + key.len()]).ok()?;
    let e = find_file(name)?;
    if e.size == 0 || e.size as usize > buf.len() {
        return None;
    }
    if !read_to(&e, &mut buf[..e.size as usize]) {
        return None;
    }
    let s = core::str::from_utf8(&buf[..e.size as usize]).ok()?;
    let s = s.trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace());
    let n = s.len();
    buf.copy_within(..n, 0);
    Some(n)
}
