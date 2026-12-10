//! fw_cfg MMIO 薄壳（B2 读启动配置、B10 ramfb 编程的 DMA 写）。
//!
//! 判定律单源在纯 crate `berry-fwcfgface`（`find_file_in` 目录行走、
//! `ramfb_cfg_ok` 域门）——本文件只是 MMIO 物理臂，形制照
//! `arch/aarch64/src/fwcfg.rs`：
//! - 寄存器：data@+0（u32 按序弹出）、selector@+8（收大端 u16 键）、dma@+16
//!   （收描述符 PA，**大端** u64）；基址 `0x0902_0000`（QEMU virt）。
//! - 目录项 `size`/`select` 大端、名字 56 字节项内字节序——全由 crate 侧解。
//! - ramfb 写只能走 DMA（QEMU 的 fw_cfg MMIO 写口是空函数）：描述符
//!   `{control le32 → 实为大端, length, address}` 与 28 字节配置都放在
//!   `AllocatePages` 的页里（PA 已知、固件页表恒等映射）；门铃后轮询描述符
//!   的 control 字（设备写回 0 = 完成、bit0 = 错误）。
//!
//! 纪律：全是 `const` 地址加栈缓冲，零全局；MMIO 读失败不设错误面（QEMU
//! 可信），但目录行走全界检、畸形一律 `None` 降级。寄存器口做成 trait
//! [`Regs`]：真机臂 [`Mmio`] 是 volatile 读写，宿主测试注入向量臂——读法
//! 与 `berry-fwcfgface` 的既有测试同一套判定律。
//!
//! 真机面：`0x0902_0000` 是 QEMU virt 的外设段；无 fw_cfg 的固件上探签名
//! 与内核 `fwcfg::present()` 是同一段 MMIO（内核每靴都读），暴露面不变。

use berry_fwcfgface::{FileEntry, WordStream};

/// fw_cfg MMIO 基址（QEMU virt）。
pub const FW_CFG_BASE: usize = 0x0902_0000;
/// data 口偏移。
pub const OFF_DATA: usize = 0x00;
/// selector 口偏移。
pub const OFF_SELECTOR: usize = 0x08;
/// DMA 地址寄存器偏移。
pub const OFF_DMA: usize = 0x10;

/// 签名项键。
const SEL_SIGNATURE: u16 = 0x00;
/// 文件目录项键。
const SEL_FILE_DIR: u16 = 0x19;

/// DMA control 字：bit0 错误（设备写回）。
pub const DMA_CTRL_ERROR: u32 = 1;
/// DMA control 字：bit3 SELECT（control 高 16 位是键）。
pub const DMA_CTRL_SELECT: u32 = 1 << 3;
/// DMA control 字：bit4 WRITE。
pub const DMA_CTRL_WRITE: u32 = 1 << 4;
/// DMA 完成后 control 读回 0；轮询帽（与内核 `dma_write` 同量级）。
pub const DMA_POLL_CAP: u32 = 1_000_000;

/// 描述符 `FWCfgDmaAccess` 长（control u32 + length u32 + address u64）。
pub const DMA_DESC_SZ: usize = 16;
/// ramfb 配置长（`berry_fwcfgface::RAMFB_CFG_LEN`）。
pub const RAMFB_CFG_SZ: usize = 28;
/// ramfb fourcc `XR24`（XRGB8888 小端——与本仓像素写法同字节序）。
pub const RAMFB_FOURCC_XR24: u32 = 0x3432_5258;

/// 寄存器口：三个访问宽度。真机臂 volatile；宿主测试向量臂。
pub trait Regs {
    /// selector 口写（调用方已转大端 u16）。
    fn wr16(&mut self, off: usize, v: u16);
    /// data 口读 u32。
    fn rd32(&mut self, off: usize) -> u32;
    /// DMA 地址寄存器写（调用方已转大端 u64）。
    fn wr64(&mut self, off: usize, v: u64);
}

/// 真机臂：基址加偏移的 volatile 访问。
pub struct Mmio {
    pub base: usize,
}

impl Mmio {
    /// 默认基址。
    pub const fn at_default() -> Mmio {
        Mmio { base: FW_CFG_BASE }
    }
}

impl Regs for Mmio {
    #[inline]
    fn wr16(&mut self, off: usize, v: u16) {
        // SAFETY：外设段对齐 MMIO 口；selector 只写（QEMU 可信，无异常面）。
        unsafe { ((self.base + off) as *mut u16).write_volatile(v) }
    }
    #[inline]
    fn rd32(&mut self, off: usize) -> u32 {
        // SAFETY：data 口对齐只读。
        unsafe { ((self.base + off) as *const u32).read_volatile() }
    }
    #[inline]
    fn wr64(&mut self, off: usize, v: u64) {
        // SAFETY：DMA 地址寄存器对齐 8B 只写。
        unsafe { ((self.base + off) as *mut u64).write_volatile(v) }
    }
}

/// 选键。
pub fn select<R: Regs>(r: &mut R, key: u16) {
    r.wr16(OFF_SELECTOR, key.to_be());
}

/// fw_cfg 在位校验：签名项 = ASCII "QEMU"（data 口 u32 按序弹出 → "QEMU"）。
pub fn present<R: Regs>(r: &mut R) -> bool {
    select(r, SEL_SIGNATURE);
    r.rd32(OFF_DATA) == 0x554D_4551
}

/// data 口读臂：selector 已选定，按序弹 u32。
struct RegsStream<'a, R: Regs>(&'a mut R);

impl<R: Regs> WordStream for RegsStream<'_, R> {
    fn next_u32(&mut self) -> Option<u32> {
        Some(self.0.rd32(OFF_DATA))
    }
}

/// 在目录里按名查项（判定律单源 `berry_fwcfgface::find_file_in`）。
pub fn find_file<R: Regs>(r: &mut R, name: &str) -> Option<FileEntry> {
    select(r, SEL_FILE_DIR);
    berry_fwcfgface::find_file_in(name, &mut RegsStream(r))
}

/// 把 `entry` 的内容整读进 `buf`（`buf.len()` 须恰为 `entry.size`；尾字节不足 4
/// 的余数按前缀截取——与内核 `read_to` 同序）。长度不符返 `false`。
pub fn read_item<R: Regs>(r: &mut R, entry: &FileEntry, buf: &mut [u8]) -> bool {
    if buf.len() != entry.size as usize {
        return false;
    }
    select(r, entry.select);
    for chunk in buf.chunks_mut(4) {
        let w = r.rd32(OFF_DATA).to_le_bytes();
        chunk.copy_from_slice(&w[..chunk.len()]);
    }
    true
}

/// 读一个小项（≤ `cap` 字节）：缺席、超帽、读失败一律 `None`；返回实读字节。
pub fn read_small<R: Regs>(r: &mut R, name: &str, buf: &mut [u8]) -> Option<usize> {
    let e = find_file(r, name)?;
    if e.size == 0 || e.size as usize > buf.len() {
        return None;
    }
    let n = e.size as usize;
    read_item(r, &e, &mut buf[..n]).then_some(n)
}

// ==================== 纯编码面（宿主可测） ====================

#[inline]
pub fn put_be32(p: &mut [u8], v: u32) {
    p[..4].copy_from_slice(&v.to_be_bytes());
}

#[inline]
pub fn put_be64(p: &mut [u8], v: u64) {
    p[..8].copy_from_slice(&v.to_be_bytes());
}

#[inline]
pub fn get_be32(p: &[u8]) -> u32 {
    u32::from_be_bytes([p[0], p[1], p[2], p[3]])
}

/// 装配 DMA 描述符（`at` 起 16 字节）：control = 键 << 16 | SELECT | WRITE，
/// length，address——三个域全大端。返回 control 原值（轮询时与读回值比较）。
pub fn encode_dma_desc(page: &mut [u8], at: usize, select: u16, len: u32, addr: u64) -> u32 {
    let ctrl = ((select as u32) << 16) | DMA_CTRL_SELECT | DMA_CTRL_WRITE;
    put_be32(&mut page[at..], ctrl);
    put_be32(&mut page[at + 4..], len);
    put_be64(&mut page[at + 8..], addr);
    ctrl
}

/// 装配 ramfb 28 字节配置（`at` 起）：`{addr u64, fourcc u32, flags u32,
/// width u32, height u32, stride u32}` 全大端（内核 `ramfb_set` 同形）。
pub fn encode_ramfb_cfg(page: &mut [u8], at: usize, addr: u64, width: u32, height: u32, stride: u32) {
    put_be64(&mut page[at..], addr);
    put_be32(&mut page[at + 8..], RAMFB_FOURCC_XR24);
    put_be32(&mut page[at + 12..], 0);
    put_be32(&mut page[at + 16..], width);
    put_be32(&mut page[at + 20..], height);
    put_be32(&mut page[at + 24..], stride);
}

/// DMA 轮询判读：读回的 control 字 → 完成 / 出错 / 仍在进行。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DmaPoll {
    Done,
    Error,
    Busy,
}

/// control 读回值判读（错误位优先于「等于 0」）。
#[inline]
pub fn dma_poll(v: u32) -> DmaPoll {
    if v & DMA_CTRL_ERROR != 0 {
        DmaPoll::Error
    } else if v == 0 {
        DmaPoll::Done
    } else {
        DmaPoll::Busy
    }
}

/// ramfb 编程第一步（纯编码）：域门 + 装 28 字节配置 + 装描述符；返回描述符
/// PA（门铃值）。域门（项长 28、几何三值非零）与内核同用
/// `berry_fwcfgface::ramfb_cfg_ok`；偏移越页、地址为零都 `None`。
pub fn ramfb_prepare(
    page: &mut [u8],
    dma_pa: u64,
    desc_at: usize,
    cfg_at: usize,
    select: u16,
    fb_pa: u64,
    width: u32,
    height: u32,
    stride: u32,
) -> Option<u64> {
    if desc_at + DMA_DESC_SZ > page.len() || cfg_at + RAMFB_CFG_SZ > page.len() || dma_pa == 0 || fb_pa == 0 {
        return None;
    }
    if !berry_fwcfgface::ramfb_cfg_ok(berry_fwcfgface::RAMFB_CFG_LEN, width, height, stride) {
        return None;
    }
    encode_ramfb_cfg(page, cfg_at, fb_pa, width, height, stride);
    encode_dma_desc(page, desc_at, select, berry_fwcfgface::RAMFB_CFG_LEN, dma_pa + cfg_at as u64);
    Some(dma_pa + desc_at as u64)
}

/// 第二步：敲门铃——描述符 PA 以**大端**写进 dma@+16。调用前描述符与配置
/// 必须已在 DRAM（EBS 后 MMU 与缓存都已关：非缓存写入直接落内存；EFI 语境
/// 复用须先 `dcache_clean`）。
pub fn dma_kick<R: Regs>(r: &mut R, desc_pa: u64) {
    core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    r.wr64(OFF_DMA, desc_pa.to_be());
}

/// 第三步：轮询描述符 control 字（设备写回 0 = 完成、bit0 = 错误），帽 `cap`
/// 次；超帽 `false`。
pub fn dma_wait(page: &[u8], desc_at: usize, cap: u32) -> bool {
    for _ in 0..cap {
        match dma_poll(get_be32(&page[desc_at..])) {
            DmaPoll::Done => return true,
            DmaPoll::Error => return false,
            DmaPoll::Busy => {}
        }
    }
    false
}

/// ramfb 编程合成（B10；EBS 后、缓存关后调用——描述符与配置经非缓存写入直接
/// 落 DRAM，无需清缓存）。`page` 是 DMA 页（`dma_pa` 是它的物理基址），
/// `desc_at`/`cfg_at` 是页内偏移。返回 `false` = 域门拒、DMA 拒或超时（调用方
/// `fb_owned` 清零走今天的路）。
pub fn ramfb_program<R: Regs>(
    r: &mut R,
    page: &mut [u8],
    dma_pa: u64,
    desc_at: usize,
    cfg_at: usize,
    select: u16,
    fb_pa: u64,
    width: u32,
    height: u32,
    stride: u32,
) -> bool {
    let Some(desc_pa) = ramfb_prepare(page, dma_pa, desc_at, cfg_at, select, fb_pa, width, height, stride) else {
        return false;
    };
    dma_kick(r, desc_pa);
    dma_wait(page, desc_at, DMA_POLL_CAP)
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_fwcfgface::NAME_LEN;

    /// 向量臂：selector/data/dma 三口的 QEMU 语义（目录按 fwcfgface 测试的
    /// 编码器造；DMA 门铃只记录 PA——设备写回面由 `dma_wait` 的直接测试盖）。
    struct Fake {
        dir: Vec<u8>,
        items: Vec<(u16, Vec<u8>)>,
        sel: u16,
        pos: usize,
        cur: Vec<u8>,
        dma_writes: Vec<u64>,
    }

    fn entry(select: u16, size: u32, name: &str) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&size.to_be_bytes());
        v.extend_from_slice(&((select as u32) << 16).to_be_bytes());
        let mut nbuf = [0u8; NAME_LEN];
        nbuf[..name.len()].copy_from_slice(name.as_bytes());
        v.extend_from_slice(&nbuf);
        v
    }

    fn fake() -> Fake {
        let mut f = Fake { dir: Vec::new(), items: vec![], sel: 0, pos: 0, cur: vec![], dma_writes: vec![] };
        // 签名项 "QEMU"：data 口 u32 读出 0x554D4551（'Q' 在低字节）。
        f.items.push((0x00, b"QEMU".to_vec()));
        f
    }

    impl Regs for Fake {
        fn wr16(&mut self, off: usize, v: u16) {
            assert_eq!(off, OFF_SELECTOR, "selector 口");
            self.sel = u16::from_be(v);
            self.pos = 0;
            self.cur = if self.sel == SEL_FILE_DIR {
                self.dir.clone()
            } else {
                self.items.iter().find(|(k, _)| *k == self.sel).map(|(_, v)| v.clone()).unwrap_or_default()
            };
        }
        fn rd32(&mut self, off: usize) -> u32 {
            assert_eq!(off, OFF_DATA, "data 口");
            // 越过项尾读 0（QEMU 对超读的行为：补零）。
            let mut w = [0u8; 4];
            for (i, b) in w.iter_mut().enumerate() {
                *b = self.cur.get(self.pos + i).copied().unwrap_or(0);
            }
            self.pos += 4;
            u32::from_le_bytes(w)
        }
        fn wr64(&mut self, off: usize, v: u64) {
            assert_eq!(off, OFF_DMA, "dma 口");
            self.dma_writes.push(u64::from_be(v));
        }
    }

    #[test]
    fn present_reads_signature() {
        let mut f = fake();
        assert!(present(&mut f));
        let mut f = fake();
        f.items[0].1 = b"EDK2".to_vec();
        assert!(!present(&mut f));
    }

    #[test]
    fn find_file_wires_fwcfgface_with_the_mmio_arm() {
        let mut f = fake();
        f.dir = Vec::new();
        f.dir.extend_from_slice(&3u32.to_be_bytes());
        f.dir.extend(entry(0x20, 17, "opt/berry/display"));
        f.dir.extend(entry(0x21, 28, "etc/ramfb"));
        f.dir.extend(entry(0x22, 7, "opt/berry/bootmode"));
        let e = find_file(&mut f, "etc/ramfb").expect("命中");
        assert_eq!((e.select, e.size), (0x21, 28));
        let e = find_file(&mut f, "opt/berry/display").unwrap();
        assert_eq!((e.select, e.size), (0x20, 17));
        // 假键名不取 opt/berry/ 前缀：tools/fwcfg-check.sh 把源码里的 opt/berry/<name> 当在用键对拍键表。
        assert!(find_file(&mut f, "etc/nope").is_none());
        assert!(find_file(&mut f, "etc/ramfbx").is_none());
        assert!(find_file(&mut f, "etc/ramf").is_none(), "前缀不等值");
        // 每次查项都重选目录键（selector 单向流——不重选就读到上次的残流）。
        assert!(find_file(&mut f, "etc/ramfb").is_some());
    }

    #[test]
    fn read_item_exact_and_padded_tail() {
        let mut f = fake();
        f.items.push((0x20, b"1080x1920@60\n".to_vec())); // 13 字节：尾 1 字节余 3 补零
        let mut buf = [0xAAu8; 13];
        let e = FileEntry { select: 0x20, size: 13 };
        assert!(read_item(&mut f, &e, &mut buf));
        assert_eq!(&buf[..12], b"1080x1920@60");
        assert_eq!(buf[12], b'\n', "第 13 字节来自第 4 个 u32 的低字节");
        // 长度不符拒。
        assert!(!read_item(&mut f, &e, &mut [0u8; 12]));
        // read_small：缺席 None、超帽 None。
        let mut small = [0u8; 16];
        assert_eq!(read_small(&mut f, "etc/ramfb", &mut small), None);
        f.dir = Vec::new();
        f.dir.extend_from_slice(&1u32.to_be_bytes());
        f.dir.extend(entry(0x20, 13, "opt/berry/display"));
        assert_eq!(read_small(&mut f, "opt/berry/display", &mut small), Some(13));
        assert_eq!(&small[..13], b"1080x1920@60\n");
        assert_eq!(crate::bootcfg::parse_display(&small[..13]).unwrap().width, 1088, "读出的字节直接可解析");
        assert_eq!(read_small(&mut f, "opt/berry/display", &mut [0u8; 8]), None, "超帽");
    }

    #[test]
    fn dma_descriptor_and_ramfb_cfg_bytes() {
        let mut page = [0u8; 8192];
        let ctrl = encode_dma_desc(&mut page, 4224, 0x21, 28, 0x4770_1090);
        assert_eq!(ctrl, (0x21 << 16) | DMA_CTRL_SELECT | DMA_CTRL_WRITE);
        assert_eq!(&page[4224..4228], &ctrl.to_be_bytes());
        assert_eq!(&page[4228..4232], &28u32.to_be_bytes());
        assert_eq!(&page[4232..4240], &0x4770_1090u64.to_be_bytes());
        encode_ramfb_cfg(&mut page, 4240, 0x4780_8000, 1088, 1920, 4352);
        let c = &page[4240..4268];
        assert_eq!(&c[0..8], &0x4780_8000u64.to_be_bytes());
        assert_eq!(&c[8..12], &RAMFB_FOURCC_XR24.to_be_bytes(), "fourcc 大端上线：QEMU ldl_be_p 读回 DRM_FORMAT_XRGB8888");
        assert_eq!(&c[12..16], &[0; 4]);
        assert_eq!(&c[16..20], &1088u32.to_be_bytes());
        assert_eq!(&c[20..24], &1920u32.to_be_bytes());
        assert_eq!(&c[24..28], &4352u32.to_be_bytes());
    }

    #[test]
    fn dma_poll_reading() {
        assert_eq!(dma_poll(0), DmaPoll::Done);
        assert_eq!(dma_poll(1), DmaPoll::Error);
        assert_eq!(dma_poll(0x0021_0018), DmaPoll::Busy);
        assert_eq!(dma_poll(0x8000_0001), DmaPoll::Error, "错误位优先");
    }

    #[test]
    fn ramfb_program_composes_prepare_kick_wait() {
        const DMA_PA: u64 = 0x4770_0000;
        // 成功：页内描述符与配置字节正确、门铃值 = 描述符 PA、等待看到设备写回 0。
        let mut page = [0u8; 8192];
        let desc_pa = ramfb_prepare(&mut page, DMA_PA, 4224, 4240, 0x21, 0x4780_8000, 1088, 1920, 4352).unwrap();
        assert_eq!(desc_pa, DMA_PA + 4224);
        assert_eq!(&page[4224..4228], &((0x21u32 << 16) | DMA_CTRL_SELECT | DMA_CTRL_WRITE).to_be_bytes());
        assert_eq!(&page[4228..4232], &28u32.to_be_bytes());
        assert_eq!(&page[4232..4240], &(DMA_PA + 4240).to_be_bytes());
        assert_eq!(&page[4240..4248], &0x4780_8000u64.to_be_bytes());
        assert_eq!(&page[4248..4252], &RAMFB_FOURCC_XR24.to_be_bytes());
        assert_eq!(&page[4256..4268], &[1088u32.to_be_bytes(), 1920u32.to_be_bytes(), 4352u32.to_be_bytes()].concat());
        let mut f = fake();
        dma_kick(&mut f, desc_pa);
        assert_eq!(f.dma_writes, vec![DMA_PA + 4224], "门铃值 = 描述符 PA（臂内收大端）");
        assert!(!dma_wait(&page, 4224, 8), "设备未写回（control 仍非零）→ 超帽 false");
        put_be32(&mut page[4224..], 0);
        assert!(dma_wait(&page, 4224, 8), "写回 0 → true");
        put_be32(&mut page[4224..], DMA_CTRL_ERROR);
        assert!(!dma_wait(&page, 4224, 8), "错误位 → false");
        put_be32(&mut page[4224..], 0x8000_0000);
        assert!(!dma_wait(&page, 4224, 0), "零帽恒 false");
        // 合成函数：域门拒在门铃前（零几何 / 偏移越页 / 零地址）。
        let mut f = fake();
        let mut page = [0u8; 8192];
        assert!(!ramfb_program(&mut f, &mut page, DMA_PA, 4224, 4240, 0x21, 0x4780_8000, 0, 1920, 4352));
        assert!(!ramfb_program(&mut f, &mut page, DMA_PA, 8180, 4240, 0x21, 0x4780_8000, 1088, 1920, 4352));
        assert!(!ramfb_program(&mut f, &mut page, 0, 4224, 4240, 0x21, 0x4780_8000, 1088, 1920, 4352));
        assert!(!ramfb_program(&mut f, &mut page, DMA_PA, 4224, 4240, 0x21, 0, 1088, 1920, 4352));
        assert!(f.dma_writes.is_empty(), "四处域门都在门铃前拒");
        // 合成函数走通：假设备不写回 → 门铃敲了、等满帽 false（设备坏了的降级面）。
        let mut f = fake();
        let mut page = [0u8; 8192];
        assert!(!ramfb_program(&mut f, &mut page, DMA_PA, 4224, 4240, 0x21, 0x4780_8000, 1088, 1920, 4352));
        assert_eq!(f.dma_writes, vec![DMA_PA + 4224]);
    }

    #[test]
    fn constants_frozen() {
        assert_eq!(FW_CFG_BASE, 0x0902_0000);
        assert_eq!((OFF_DATA, OFF_SELECTOR, OFF_DMA), (0x00, 0x08, 0x10));
        assert_eq!((SEL_SIGNATURE, SEL_FILE_DIR), (0x00, 0x19));
        assert_eq!((DMA_CTRL_ERROR, DMA_CTRL_SELECT, DMA_CTRL_WRITE), (1, 8, 16));
        assert_eq!(RAMFB_FOURCC_XR24, 0x3432_5258);
        assert_eq!(DMA_DESC_SZ, 16);
        assert_eq!(RAMFB_CFG_SZ, berry_fwcfgface::RAMFB_CFG_LEN as usize);
    }

    // ---- 对拍存活分诊补钉（2026-12-09）：真机臂的地址式、帽与域门的恰等边界 ----
    //
    // 期望值手算（宿主是小端 aarch64，与真机臂同一字节序）。

    /// 真机臂的寄存器访问：基址加字节偏移，位宽各按口（16/32/64），没写过的格不动。
    #[test]
    fn mmio_arm_addresses_are_base_plus_byte_offset() {
        let mut win = [0u8; 24];
        let mut m = Mmio { base: win.as_mut_ptr() as usize };
        m.wr16(8, 0x1919);
        win[..4].copy_from_slice(&0x554D_4551u32.to_le_bytes());
        m.wr64(16, 0x0102_0304_0506_0708);
        assert_eq!(&win[..4], &0x554D_4551u32.to_le_bytes());
        assert_eq!(&win[4..8], &[0; 4], "没写过的格不动");
        assert_eq!(&win[8..10], &0x1919u16.to_le_bytes());
        assert_eq!(&win[10..16], &[0; 6]);
        assert_eq!(&win[16..24], &0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(m.rd32(0), 0x554D_4551);
        assert_eq!(m.rd32(4), 0);
    }

    /// read_small 的帽含等号：缓冲恰等项长照读；项长为零拒。
    #[test]
    fn read_small_accepts_a_buffer_exactly_as_long_as_the_item() {
        let mut f = fake();
        f.dir = Vec::new();
        f.dir.extend_from_slice(&2u32.to_be_bytes());
        f.dir.extend(entry(0x20, 13, "opt/berry/display"));
        f.dir.extend(entry(0x23, 0, "etc/zero"));
        f.items.push((0x20, b"1080x1920@60\n".to_vec()));
        let mut buf = [0u8; 13];
        assert_eq!(read_small(&mut f, "opt/berry/display", &mut buf), Some(13), "恰等项长");
        assert_eq!(&buf[..13], b"1080x1920@60\n");
        let mut buf = [0u8; 14];
        assert_eq!(read_small(&mut f, "opt/berry/display", &mut buf), Some(13), "多一格照读 13");
        assert_eq!(read_small(&mut f, "etc/zero", &mut [0u8; 16]), None, "项长为零");
    }

    /// ramfb 配置的 flags 域显式写零（页里原先是脏的也清），配置之外的字节不动；
    /// 装配的域门含等号：描述符/配置恰抵页尾照收，越一字节拒。
    #[test]
    fn ramfb_prepare_exact_fits_and_zeroes_the_flags_field() {
        const DMA_PA: u64 = 0x4770_0000;
        // 页先用 0xFF 弄脏。
        let mut page = [0xFFu8; 8192];
        encode_ramfb_cfg(&mut page, 4240, 0x4780_8000, 1088, 1920, 4352);
        assert_eq!(&page[4252..4256], &[0; 4], "flags 域写零");
        assert_eq!(&page[4228..4240], &[0xFF; 12], "配置之前的字节不动");
        assert_eq!(&page[4268..4276], &[0xFF; 8], "配置之后的字节不动");
        // 域门：8192 − 16 = 8176 是描述符最后一个合法起点，8192 − 28 = 8164 是配置的。
        let mut page = [0u8; 8192];
        let full = |page: &mut [u8], desc_at: usize, cfg_at: usize| {
            ramfb_prepare(page, DMA_PA, desc_at, cfg_at, 0x21, 0x4780_8000, 1088, 1920, 4352)
        };
        assert_eq!(full(&mut page, 8176, 4240), Some(DMA_PA + 8176), "描述符恰抵页尾");
        assert_eq!(full(&mut page, 4224, 8164), Some(DMA_PA + 4224), "配置恰抵页尾");
        assert_eq!(full(&mut page, 8177, 4240), None, "描述符越一字节");
        assert_eq!(full(&mut page, 4224, 8165), None, "配置越一字节");
        assert_eq!(full(&mut page, 4224, 4240), Some(DMA_PA + 4224), "对照：常规偏移");
    }
}
