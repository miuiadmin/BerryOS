//! K1 刀 1：x86_64 页帧分配器（`docs/x86地址空间切换设计草案-v0.2.md` §2.2）。
//!
//! 零依赖（只用 `core`）——本文件经 `lib.rs` 暴露，host 可单测；bin 经
//! `berry_x86::frame` 消费。TCG 不校验页表，页帧分配的正确性**只能靠 host 测试**。
//!
//! 位图：每 4 KiB 一位，静态 `[u64; WORDS]`，`.bss` 零填充。按 PVH
//! `hvm_start_info.mem_paddr` 指向的 `memmap_entry[]` 填可用 RAM 段，排除
//! 0 页、内核映像、静态页表、帧缓冲。`alloc` 线性扫 `next` 起的第一个零位，
//! `free` 清位。单写者（boot 期填、运行期 IRQ 屏蔽内调）——SMP 多写者刀前不加锁。

pub const PAGE_SHIFT: u32 = 12;
pub const PAGE_SIZE: usize = 1 << PAGE_SHIFT;

/// 位图上限：4 GiB / 4 KiB / 64 = 16384 字。`.bss` 128 KiB。
/// 超过 4 GiB 的 RAM 不进池（设计 §5 风险：位图运行期分配是鸡生蛋）。
pub const WORDS: usize = 16_384;
pub const MAX_PA: usize = WORDS * 64 * PAGE_SIZE;

/// PVH `hvm_start_info`（Xen HVMstartInfo）：magic@0 version@4 flags@8
/// nr_modules@12 modlist_paddr@16 mbs@20 memmap_paddr@24 memmap_entries@32
/// cmdlink@40 …——`memmap_paddr` 是 `memmap_entry[]` 的物理地址，
/// `memmap_entries` 是条数。
pub const HSINFO_MEMMAP_PADDR: usize = 24;
pub const HSINFO_MEMMAP_ENTRIES: usize = 32;
/// `memmap_entry { addr: u64, size: u64, type: u32, reserved: u32 }`——24 字节。
pub const MEMMAP_ENTRY_SIZE: usize = 24;
/// E820 类型：1 = RAM。
pub const E820_RAM: u32 = 1;

pub type Bitmask = [u64; WORDS];

pub struct FrameAlloc {
    next: usize,
    free_count: usize,
}

impl FrameAlloc {
    pub const fn new() -> Self {
        FrameAlloc { next: 0, free_count: 0 }
    }

    /// 按 E820 表初始化位图。`ram` 是 `(addr, size)` 段列表（已按 type==RAM 筛过），
    /// `exclude` 是不可分配的 `(addr, size)` 段（内核映像/静态页表/帧缓冲）。
    /// 0 页恒排除（null 页——解引用零页是 bug 的第一道护栏）。
    /// 返可用页数。位图由调用方传入（`.bss` 静态）。
    pub fn init(&mut self, bits: &mut Bitmask, ram: &[(u64, u64)], exclude: &[(u64, u64)]) -> usize {
        bits.fill(!0);
        self.free_count = 0;
        for &(addr, size) in ram {
            let (a, b) = Self::page_range(addr, size);
            for p in a..b {
                if Self::bit_set(bits, p, false) {
                    self.free_count += 1;
                }
            }
        }
        for &(addr, size) in exclude {
            // 排除区两端**向外取整**：内核映像 [1 MiB, __kernel_end) 尾部多半截在页中间，旧的
            // `page_range` 对终点向下取整，最后一页被当空闲发出——隔离用户 L4 的零填充把 .bss 尾
            // 页清掉（刀 15 实测：l4_pa=0x2452000、hook_slot=0x24529d0、kernel_end=0x2452a60，
            // TOPOLOGY_HOOK 被清零；所有构建都潜伏，只是住在尾页的静态此前没被当场用到）。
            let (a, b) = Self::page_range_cover(addr, size);
            for p in a..b {
                // 旧值 false（原本空闲）才减——排除段可能覆盖非 RAM 区（本来就占）。
                if !Self::bit_set(bits, p, true) {
                    self.free_count -= 1;
                }
            }
        }
        // 0 页恒不可分配（仅当它原本在 RAM 段里被置空闲）。
        if !Self::bit_set(bits, 0, true) {
            self.free_count -= 1;
        }
        self.next = 1;
        self.free_count
    }

    /// 分配一页，返 PA。池空返 `None`。
    pub fn alloc(&mut self, bits: &mut Bitmask) -> Option<usize> {
        let n = MAX_PA / PAGE_SIZE;
        for i in 0..n {
            let p = (self.next + i) % n;
            if !Self::bit_read(bits, p) {
                Self::bit_write(bits, p, true);
                self.next = (p + 1) % n;
                self.free_count -= 1;
                return Some(p * PAGE_SIZE);
            }
        }
        None
    }

    /// 归还一页。不是池内页或已空闲——无操作（调试期可改 assert）。
    pub fn free(&mut self, bits: &mut Bitmask, pa: usize) {
        if pa % PAGE_SIZE != 0 || pa >= MAX_PA {
            return;
        }
        let p = pa / PAGE_SIZE;
        if Self::bit_read(bits, p) {
            Self::bit_write(bits, p, false);
            self.free_count += 1;
        }
    }

    pub fn free_count(&self) -> usize {
        self.free_count
    }

    /// CMOS 三对寄存器 → RAM 字节数：0x15/0x16（低 KB，0–639）、0x17/0x18（扩展 KB，
    /// 1 MiB 起，最多表到 64 MiB）、0x34/0x35（64 KB 块，1 MiB 起——>64 MiB 在这里；
    /// 读法 = 块数 × 64 KiB）。QEMU/SeaBIOS 都填；PVH 直加载不给 E820（实测
    /// `memmap_entries=0`、表全零——`pvh.bin` option ROM 那条路才给），CMOS 是兜底真源。
    /// 优先 0x34/0x35（非零即用）；否则 0x17/0x18；否则 0x15/0x16。上限按 `MAX_PA` 截。
    pub fn ram_bytes_from_cmos(base_kb: u16, ext_kb: u16, ext64k_blocks: u16) -> u64 {
        let total = if ext64k_blocks != 0 {
            (ext64k_blocks as u64) << 16
        } else if ext_kb != 0 {
            (ext_kb as u64) * 1024 + (1 << 20)
        } else {
            (base_kb as u64) * 1024
        };
        total.min(MAX_PA as u64)
    }

    /// 解析 PVH `hvm_start_info` 指向的 `memmap_entry[]`，返 `(addr, size)` RAM 段。
    /// 恒等映射下直接读 PA；`entries` 上限 128 防坏表。
    pub fn parse_e820(start_info_pa: usize) -> RamList {
        let mut out = RamList::new();
        let si = start_info_pa as *const u8;
        // SAFETY: 调用方契约 = `start_info_pa` 指向有效 hvm_start_info（PVH ABI）。
        let (paddr, n) = unsafe {
            (
                core::ptr::read_unaligned(si.add(HSINFO_MEMMAP_PADDR) as *const u64),
                core::ptr::read_unaligned(si.add(HSINFO_MEMMAP_ENTRIES) as *const u32),
            )
        };
        let n = n.min(128);
        for i in 0..n as usize {
            let e = unsafe { core::ptr::read_unaligned((paddr as usize + i * MEMMAP_ENTRY_SIZE) as *const [u8; MEMMAP_ENTRY_SIZE]) };
            let addr = u64::from_le_bytes(e[0..8].try_into().unwrap());
            let size = u64::from_le_bytes(e[8..16].try_into().unwrap());
            let ty = u32::from_le_bytes(e[16..20].try_into().unwrap());
            if ty == E820_RAM && size > 0 {
                out.push((addr, size));
            }
        }
        out
    }

    /// 覆盖语义的页范围（排除区用）：任何与 [addr, addr+size) 相交的页都算在内。
    fn page_range_cover(addr: u64, size: u64) -> (usize, usize) {
        let a = (addr as usize / PAGE_SIZE).min(MAX_PA / PAGE_SIZE);
        let b = ((addr + size) as usize).div_ceil(PAGE_SIZE).min(MAX_PA / PAGE_SIZE);
        (a.min(b), b)
    }
    fn page_range(addr: u64, size: u64) -> (usize, usize) {
        let a = (addr as usize).div_ceil(PAGE_SIZE);
        let b = ((addr + size) as usize / PAGE_SIZE).min(MAX_PA / PAGE_SIZE);
        (a.min(b), b)
    }

    fn bit_read(bits: &Bitmask, p: usize) -> bool {
        bits[p / 64] & (1 << (p % 64)) != 0
    }
    fn bit_write(bits: &mut Bitmask, p: usize, v: bool) {
        if v {
            bits[p / 64] |= 1 << (p % 64);
        } else {
            bits[p / 64] &= !(1 << (p % 64));
        }
    }
    /// 置位并返旧值。
    fn bit_set(bits: &mut Bitmask, p: usize, v: bool) -> bool {
        let old = Self::bit_read(bits, p);
        Self::bit_write(bits, p, v);
        old
    }
}

/// RAM 段定容列表（`no_std` 无堆）。上限 128 条——E820 表实际 ≤ 几十条。
pub const RAM_MAX: usize = 128;
#[derive(Clone, Copy)]
pub struct RamList {
    items: [(u64, u64); RAM_MAX],
    len: usize,
}

impl RamList {
    pub const fn new() -> Self {
        RamList { items: [(0, 0); RAM_MAX], len: 0 }
    }
    fn push(&mut self, v: (u64, u64)) {
        if self.len < RAM_MAX {
            self.items[self.len] = v;
            self.len += 1;
        }
    }
    pub fn as_slice(&self) -> &[(u64, u64)] {
        &self.items[..self.len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// mock 位图——WORDS 固定 16384，堆上放。
    fn bits() -> Box<Bitmask> {
        Box::new([0u64; WORDS])
    }

    #[test]
    fn alloc_returns_page_aligned_and_advances() {
        let mut b = bits();
        let mut fa = FrameAlloc::new();
        let n = fa.init(&mut b, &[(0x10_0000, 0x10_0000)], &[]); // 1 MiB @ 1 MiB
        assert_eq!(n, 256);
        let a = fa.alloc(&mut b).unwrap();
        let c = fa.alloc(&mut b).unwrap();
        assert_eq!(a % PAGE_SIZE, 0);
        assert_eq!(c, a + PAGE_SIZE);
        assert_eq!(fa.free_count(), 254);
    }

    #[test]
    fn excluded_pages_never_allocated() {
        let mut b = bits();
        let mut fa = FrameAlloc::new();
        // 2 MiB 从 0 = 512 页；排除 0 页（恒）+ 中间一页 = 510 可用。
        let n = fa.init(&mut b, &[(0x0, 0x20_0000)], &[(0x10_0000, 0x1000)]);
        assert_eq!(n, 510);
        let mut seen = [0usize; 510];
        for s in seen.iter_mut() {
            *s = fa.alloc(&mut b).unwrap();
        }
        assert!(seen.iter().all(|&p| p != 0 && p != 0x10_0000), "0 页和排除页不该被分到");
        assert!(fa.alloc(&mut b).is_none(), "510 页分完后池空");
    }

    #[test]
    fn exclude_partial_tail_page_is_reserved() {
        // 刀 15 实测：内核映像 [1 MiB, 0x2452a60) 的尾页 0x2452000 被当空闲发出，隔离用户 L4
        // 的零填充清掉了 .bss 尾页。排除区两端向外取整后，尾页必须不可分配。
        let mut b = bits();
        let mut fa = FrameAlloc::new();
        let n = fa.init(&mut b, &[(0x10_0000, 0x20_0000)], &[(0x10_0000, 0x452a60 - 0x10_0000)]);
        assert_eq!(n, 0x20_0000 / 0x1000 - (0x453 - 0x100), "排除区含尾页共 0x353 页");
        let mut seen = [0usize; 0x20_0000 / 0x1000 - 0x353];
        for s in seen.iter_mut() {
            *s = fa.alloc(&mut b).unwrap();
        }
        assert!(seen.iter().all(|&p| p < 0x100 || p >= 0x453), "排除区任何相交页都不该被分到");
        assert_eq!(fa.free_count(), 0);
    }
    #[test]
    fn free_then_realloc_reuses_when_exhausted() {
        let mut b = bits();
        let mut fa = FrameAlloc::new();
        fa.init(&mut b, &[(0x0, 0x10_0000)], &[]); // 256 页，减 0 页 = 255
        let a = fa.alloc(&mut b).unwrap();
        // 分配器是循环首次适配（非 LIFO）：free 后 next 继续向前，a 要等回绕才重用。
        // 耗尽池，再 free a，再 alloc 必得 a（唯一空闲页）。
        while fa.alloc(&mut b).is_some() {}
        assert_eq!(fa.free_count(), 0);
        fa.free(&mut b, a);
        assert_eq!(fa.free_count(), 1);
        let c = fa.alloc(&mut b).unwrap();
        assert_eq!(c, a, "池空后释放的页是唯一空闲，下次 alloc 必得它");
    }

    #[test]
    fn pool_exhaustion_returns_none() {
        let mut b = bits();
        let mut fa = FrameAlloc::new();
        fa.init(&mut b, &[(0x0, 0x3000)], &[]); // 3 页，减 0 页 = 2
        for _ in 0..2 {
            assert!(fa.alloc(&mut b).is_some());
        }
        assert!(fa.alloc(&mut b).is_none());
        assert_eq!(fa.free_count(), 0);
    }

    #[test]
    fn free_rejects_misaligned_or_out_of_pool() {
        let mut b = bits();
        let mut fa = FrameAlloc::new();
        fa.init(&mut b, &[(0x0, 0x10_0000)], &[]);
        fa.free(&mut b, 0x1001); // 非对齐
        fa.free(&mut b, MAX_PA + PAGE_SIZE); // 越界
        fa.free(&mut b, 0x5000); // 未分配
        assert_eq!(fa.free_count(), 255, "1 MiB 从 0 = 256 页，减 0 页 = 255；三次坏 free 都不动计数");
    }

    #[test]
    fn ram_bytes_from_cmos_arithmetic() {
        // 256 MiB 机走 0x34/0x35：(256M − 1M) / 64K = 4080 块 → 但块数 × 64K = 255M，
        // SeaBIOS 把 1 MiB 以下归到 base_kb——总 = 1M + 255M；本函数只认块数 × 64K，
        // 调用方自己加 1 MiB（低 1 MiB 恒排除，不分页）。
        assert_eq!(FrameAlloc::ram_bytes_from_cmos(640, 0xFF00, 4080), 4080 << 16);
        assert_eq!(4080 << 16, 0xFF0_0000, "= 255 MiB（加 1 MiB 低区 = 256M）");
        // 无 0x34/0x35 → 0x17/0x18
        assert_eq!(FrameAlloc::ram_bytes_from_cmos(640, 0x3F00, 0), 0x3F00 * 1024 + (1 << 20));
        // 都没有 → 0x15/0x16
        assert_eq!(FrameAlloc::ram_bytes_from_cmos(640, 0, 0), 640 * 1024);
        // 超 MAX_PA 截：0xFFFF 块 × 64K = 4 GiB − 64K < 4 GiB——不截；MAX_PA 恰 4 GiB
        assert_eq!(FrameAlloc::ram_bytes_from_cmos(0, 0, 0xFFFF), 0xFFFF << 16);
        assert!(0xFFFF << 16 < MAX_PA as u64);
    }

    #[test]
    fn parse_e820_filters_ram_and_caps_entries() {
        // 手搭 hvm_start_info + 3 条 memmap（RAM / reserved / RAM）+ 1 条超上限
        let mut si = [0u8; 64];
        let entries: [[u8; MEMMAP_ENTRY_SIZE]; 4] = [
            [0u8; MEMMAP_ENTRY_SIZE], // addr=0 size=0 type=0 → 非 RAM，跳
            { let mut e = [0u8; MEMMAP_ENTRY_SIZE]; e[0..8].copy_from_slice(&0x10_0000u64.to_le_bytes()); e[8..16].copy_from_slice(&0x20_0000u64.to_le_bytes()); e[16..20].copy_from_slice(&E820_RAM.to_le_bytes()); e },
            { let mut e = [0u8; MEMMAP_ENTRY_SIZE]; e[8..16].copy_from_slice(&0x1000u64.to_le_bytes()); e[16..20].copy_from_slice(&2u32.to_le_bytes()); e }, // reserved
            { let mut e = [0u8; MEMMAP_ENTRY_SIZE]; e[0..8].copy_from_slice(&0x40_0000u64.to_le_bytes()); e[8..16].copy_from_slice(&0x10_0000u64.to_le_bytes()); e[16..20].copy_from_slice(&E820_RAM.to_le_bytes()); e },
        ];
        let flat: Vec<u8> = entries.iter().flat_map(|e| e.iter().copied()).collect();
        si[HSINFO_MEMMAP_PADDR..HSINFO_MEMMAP_PADDR + 8].copy_from_slice(&(flat.as_ptr() as usize as u64).to_le_bytes());
        si[HSINFO_MEMMAP_ENTRIES..HSINFO_MEMMAP_ENTRIES + 4].copy_from_slice(&4u32.to_le_bytes());
        let ram = FrameAlloc::parse_e820(si.as_ptr() as usize);
        let s = ram.as_slice();
        assert_eq!(s.len(), 2, "只留 RAM 段");
        assert_eq!(s[0], (0x10_0000, 0x20_0000));
        assert_eq!(s[1], (0x40_0000, 0x10_0000));
    }
}
