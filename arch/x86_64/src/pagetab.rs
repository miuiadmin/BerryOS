//! K1 刀 2：x86_64 四级页表操作（`docs/x86地址空间切换设计草案-v0.2.md` §2.3）。
//!
//! 零依赖（`core` + 刀 1 的 `frame`）——host 可单测；TCG 不校验页表，**host 是唯一
//! 验证点**。PTE 格式与现有 `efi_install_user_pages`（`main.rs:3041`）一致：
//! P=bit0 RW=bit1 US=bit2 NX=bit63；中间表项无 PS。页表是**物理地址**——恒等映射
//! 下 PA==VA 直接解引用；每任务 L4 切换后内核高位仍恒等（刀 3 拷贝高位），页表 PA
//! 仍可达。
//!
//! 单写者（IRQ 屏蔽内调）；SMP 多写者刀前不加锁。

/// 页大小——与 `frame::PAGE_SIZE` 同值；本模块不依赖 `frame`（零依赖，host 可单编）。
pub const PAGE_SIZE: usize = 4096;

pub const PTE_P: u64 = 1 << 0;
pub const PTE_W: u64 = 1 << 1;
pub const PTE_U: u64 = 1 << 2;
pub const PTE_PWT: u64 = 1 << 3;
pub const PTE_PCD: u64 = 1 << 4;
pub const PTE_A: u64 = 1 << 5;
pub const PTE_D: u64 = 1 << 6;
pub const PTE_PS: u64 = 1 << 7; // 仅 L2（2 MiB）项
pub const PTE_NX: u64 = 1 << 63;
/// 地址位掩码（位 12..51）。
pub const PTE_PA_MASK: u64 = 0x000F_FFFF_FFFF_F000;

/// 权限组合——调用方只该用这三个。
pub const KERNEL_RX: u64 = PTE_P;
pub const KERNEL_RW: u64 = PTE_P | PTE_W;
pub const USER_RX: u64 = PTE_P | PTE_U;
pub const USER_RW: u64 = PTE_P | PTE_W | PTE_U;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapErr {
    NotAligned,
    OutOfRange,
    NoFrames,
    AlreadyMapped,
    NotMapped,
    /// 中间表项的大页位——本刀只做 4K 页。
    HugePage,
}

/// 页权限。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Prot {
    pub w: bool,
    pub x: bool,
    pub user: bool,
}

pub const PROT_KERNEL_RX: Prot = Prot { w: false, x: true, user: false };
pub const PROT_KERNEL_RW: Prot = Prot { w: true, x: false, user: false };
pub const PROT_USER_RX: Prot = Prot { w: false, x: true, user: true };
pub const PROT_USER_RW: Prot = Prot { w: true, x: false, user: true };

impl Prot {
    pub fn pte_flags(self) -> u64 {
        let mut f = PTE_P;
        if self.w {
            f |= PTE_W;
        }
        if self.user {
            f |= PTE_U;
        }
        // 不可执行 = NX（NXE 已由 efi_install_user_pages 开）。
        if !self.x {
            f |= PTE_NX;
        }
        f
    }
}

/// 页表页帧来源——刀 1 的 `FrameAlloc` 的 impl 在 `lib.rs`（本模块零依赖）。
/// 实现者契约：返 4K 对齐、**已清零**的页 PA。
pub trait TableSource {
    fn alloc_table(&mut self) -> Option<usize /* PA */>;
}

/// VA 的四级索引（L4, L3, L2, L1）。
#[inline]
pub const fn indices(va: usize) -> [usize; 4] {
    [(va >> 39) & 511, (va >> 30) & 511, (va >> 21) & 511, (va >> 12) & 511]
}

/// 四级走查的共同部分：沿 L4→L3→L2 走，返 L1 表的可变引用。
/// 中间表缺：`src` 为 `Some` 时分配挂上，为 `None` 时返 `NotMapped`。
/// 返回引用的生命周期只系于 `l4_pa` 指向的页表内存——不系于 `src`。
fn walk_l1<'a>(
    l4_pa: usize,
    va: usize,
    mut src: Option<&mut dyn TableSource>,
) -> Result<&'a mut [u64; 512], MapErr> {
    if l4_pa % PAGE_SIZE != 0 || va % PAGE_SIZE != 0 {
        return Err(MapErr::NotAligned);
    }
    let [i4, i3, i2, _] = indices(va);
    // SAFETY: 页表是 PA，恒等映射下直接解引用；l4_pa 由调用方保证有效 4K 对齐。
    // 返回的引用指向页表内存本身（不随 src 走），生命周期由调用方按页表存活期约束。
    let l4: &'a mut [u64; 512] = unsafe { &mut *(l4_pa as *mut [u64; 512]) };
    let mut table: &'a mut [u64; 512] = l4;
    for (lvl, idx) in [(4usize, i4), (3, i3), (2, i2)] {
        let e = &mut table[idx];
        let pa = (*e & PTE_PA_MASK) as usize;
        if *e & PTE_P == 0 || pa == 0 {
            let Some(src) = src.as_deref_mut() else { return Err(MapErr::NotMapped) };
            let new = src.alloc_table().ok_or(MapErr::NoFrames)?;
            // 中间表项：P | W | U（U 位让用户态走遍历——真正的权限在 L1 项收口；
            // 与 efi_install_user_pages 的 `l4 | 4` / `l3 | 4` 同形）。
            *e = new as u64 | PTE_P | PTE_W | PTE_U;
            table = unsafe { &mut *(new as *mut [u64; 512]) };
            let _ = lvl;
            continue;
        }
        if lvl == 2 && *e & PTE_PS != 0 {
            return Err(MapErr::HugePage);
        }
        table = unsafe { &mut *(pa as *mut [u64; 512]) };
    }
    Ok(table)
}

#[inline]
fn l1_index(va: usize) -> usize {
    (va >> 12) & 511
}

/// 映射一页 4K：`va` → `pa`，权限 `prot`。中间表缺就分配。已映射返 `AlreadyMapped`。
pub fn map(
    l4_pa: usize,
    va: usize,
    pa: usize,
    prot: Prot,
    src: &mut dyn TableSource,
) -> Result<(), MapErr> {
    if pa % PAGE_SIZE != 0 || va % PAGE_SIZE != 0 {
        return Err(MapErr::NotAligned);
    }
    // PA 只认位 12..51；VA 要 canonical：位 48..63 全 0（低半）或全 1（高半）。
    if pa & !PTE_PA_MASK as usize != 0 {
        return Err(MapErr::OutOfRange);
    }
    let hi = (va as u64 >> 48) as u16;
    if hi != 0 && hi != 0xFFFF {
        return Err(MapErr::OutOfRange);
    }
    let table = walk_l1(l4_pa, va, Some(src))?;
    let e = &mut table[l1_index(va)];
    if *e & PTE_P != 0 {
        return Err(MapErr::AlreadyMapped);
    }
    *e = pa as u64 | prot.pte_flags();
    Ok(())
}

/// 解除一页映射。返被解的 PA（未映射返 `NotMapped`）。不释放中间表（保守）。
pub fn unmap(l4_pa: usize, va: usize) -> Result<usize, MapErr> {
    let table = walk_l1(l4_pa, va, None)?;
    let e = &mut table[l1_index(va)];
    if *e & PTE_P == 0 {
        return Err(MapErr::NotMapped);
    }
    let pa = (*e & PTE_PA_MASK) as usize;
    *e = 0;
    Ok(pa)
}

/// 查一页：返 (PA, flags)。未映射/中间表缺返 `None`。
pub fn lookup(l4_pa: usize, va: usize) -> Option<(usize, u64)> {
    if l4_pa % PAGE_SIZE != 0 || va % PAGE_SIZE != 0 {
        return None;
    }
    let table = walk_l1(l4_pa, va, None).ok()?;
    let e = &table[l1_index(va)];
    if *e & PTE_P == 0 {
        return None;
    }
    Some(((*e & PTE_PA_MASK) as usize, *e))
}

#[cfg(test)]
mod tests {
    use super::*;
    /// host 侧假物理内存：一块 Vec 切成页，按序分发。零依赖——不引 frame.rs。
    struct HostMem {
        buf: std::boxed::Box<[u8]>,
        base: usize,
        next: usize,
        pages: usize,
    }

    impl HostMem {
        fn new(pages: usize) -> Self {
            let buf = std::vec![0u8; pages * PAGE_SIZE].into_boxed_slice();
            let base = buf.as_ptr() as usize;
            HostMem { buf, base, next: 1, pages } // 第 0 页当 null 页不分
        }
        fn alloc(&mut self) -> Option<usize> {
            if self.next >= self.pages {
                return None;
            }
            let abs = self.base + self.next * PAGE_SIZE;
            self.next += 1;
            // SAFETY: abs 指向 buf 内的 4K 页。
            unsafe { core::ptr::write_bytes(abs as *mut u64, 0, 512) };
            Some(abs)
        }
        fn remaining(&self) -> usize {
            self.pages - self.next
        }
    }

    impl TableSource for HostMem {
        fn alloc_table(&mut self) -> Option<usize> {
            self.alloc()
        }
    }

    fn user_page_va(i: usize) -> usize {
        0x1000_0000 + i * PAGE_SIZE // 用户区低 256 MiB 内
    }

    #[test]
    fn map_then_lookup_roundtrip() {
        let mut hm = HostMem::new(64);
        let (l4, data) = (hm.alloc().unwrap(), hm.alloc().unwrap());
        map(l4, user_page_va(0), data, PROT_USER_RW, &mut hm).unwrap();
        let (pa, fl) = lookup(l4, user_page_va(0)).unwrap();
        assert_eq!(pa, data);
        assert_eq!(fl & (PTE_P | PTE_W | PTE_U), PTE_P | PTE_W | PTE_U);
        assert_ne!(fl & PTE_NX, 0, "RW 页必 NX");
    }

    #[test]
    fn map_creates_intermediate_tables_and_marks_them_user_walkable() {
        let mut hm = HostMem::new(64);
        let l4 = hm.alloc().unwrap();
        let data = hm.alloc().unwrap();
        let va = user_page_va(5);
        map(l4, va, data, PROT_USER_RX, &mut hm).unwrap();
        // 中间表三项（L4→L3→L2）都该 Present 且带 U 位（与 efi_install_user_pages 同形）。
        let [i4, i3, i2, _] = indices(va);
        let l4t = unsafe { &*(l4 as *const [u64; 512]) };
        let e4 = l4t[i4];
        assert_eq!(e4 & (PTE_P | PTE_U), PTE_P | PTE_U, "L4 项 P|U");
        let l3t = unsafe { &*((e4 & PTE_PA_MASK) as usize as *const [u64; 512]) };
        assert_eq!(l3t[i3] & (PTE_P | PTE_U), PTE_P | PTE_U, "L3 项 P|U");
        let l2t = unsafe { &*((l3t[i3] & PTE_PA_MASK) as usize as *const [u64; 512]) };
        assert_eq!(l2t[i2] & (PTE_P | PTE_U), PTE_P | PTE_U, "L2 项 P|U（4K 页无 PS）");
        assert_eq!(l2t[i2] & PTE_PS, 0);
        // 同一 L2 下第二页复用中间表——不该再分 3 张表。
        let before = hm.remaining();
        let d2 = hm.alloc().unwrap();
        map(l4, va + PAGE_SIZE, d2, PROT_USER_RW, &mut hm).unwrap();
        assert_eq!(before - hm.remaining(), 1, "第二页只分数据页，中间表复用");
    }

    #[test]
    fn map_rejects_double_map_and_misaligned() {
        let mut hm = HostMem::new(32);
        let l4 = hm.alloc().unwrap();
        let d = hm.alloc().unwrap();
        map(l4, user_page_va(0), d, PROT_USER_RW, &mut hm).unwrap();
        let d2 = hm.alloc().unwrap();
        assert_eq!(map(l4, user_page_va(0), d2, PROT_USER_RW, &mut hm), Err(MapErr::AlreadyMapped));
        assert_eq!(map(l4, user_page_va(1) + 8, d2, PROT_USER_RW, &mut hm), Err(MapErr::NotAligned));
        assert_eq!(map(l4, user_page_va(1), d2 + 1, PROT_USER_RW, &mut hm), Err(MapErr::NotAligned));
    }

    #[test]
    fn unmap_clears_and_returns_pa_then_lookup_none() {
        let mut hm = HostMem::new(32);
        let l4 = hm.alloc().unwrap();
        let d = hm.alloc().unwrap();
        map(l4, user_page_va(0), d, PROT_USER_RW, &mut hm).unwrap();
        assert_eq!(unmap(l4, user_page_va(0)), Ok(d));
        assert!(lookup(l4, user_page_va(0)).is_none());
        assert_eq!(unmap(l4, user_page_va(0)), Err(MapErr::NotMapped));
        // 中间表未映射的 VA
        assert_eq!(unmap(l4, user_page_va(1000)), Err(MapErr::NotMapped));
    }

    #[test]
    fn kernel_page_has_no_user_bit() {
        let mut hm = HostMem::new(32);
        let l4 = hm.alloc().unwrap();
        let d = hm.alloc().unwrap();
        let va = 0xFFFF_FFFF_8000_0000usize.wrapping_add(0x1000) & !0xFFF; // 高半 canonical
        map(l4, va, d, PROT_KERNEL_RX, &mut hm).unwrap();
        let (_, fl) = lookup(l4, va).unwrap();
        assert_eq!(fl & PTE_U, 0, "内核页无 U 位");
        assert_eq!(fl & PTE_W, 0, "RX 页无 W 位");
        assert_eq!(fl & PTE_NX, 0, "可执行页无 NX");
    }

    #[test]
    fn no_frames_propagates() {
        let mut hm = HostMem::new(4); // 第 0 页保留，L4+data+1 用掉 3——L3 就没了
        let l4 = hm.alloc().unwrap();
        let d = hm.alloc().unwrap();
        // 用掉剩余
        let _ = hm.alloc().unwrap();
        assert_eq!(map(l4, user_page_va(0), d, PROT_USER_RW, &mut hm), Err(MapErr::NoFrames));
    }
}
