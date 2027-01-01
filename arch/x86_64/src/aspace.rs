//! K1 刀 3（host 可测部分）：每任务地址空间的 L4 构造。
//!
//! 一个用户任务的 L4 = 内核高位（PML4[256..512]，恒等映射——进内核后能寻址）+
//! 低位全零（用户区按需 map）。`pagetab::map` 负责往低位挂用户页。
//!
//! 本模块零依赖（`core` + `pagetab`），host 可单编；接线到 `main.rs` 的四处
//! `spawn_user` 与 EFI 路径是刀 3+4 的 QEMU 验证部分（见设计 §2.4 补充核查）。

use crate::pagetab::{self, Prot, TableSource, PAGE_SIZE};

/// 一张 L4 表的项数。
pub const L4_ENTRIES: usize = 512;
/// x86_64 canonical 高半从项 256 起——**但本内核不用高半**：恒等映射下内核在
/// PML4[0]（低 512 GiB），用户区（2–4 MiB）也在 PML4[0] 内。所以用户 L4 =
/// **整张**内核 L4 拷贝（含 `sysret_init` 开的 U 位）+ 自己的用户页。隔离靠
/// PTE_U（用户态访问 supervisor 页 #PF）和"别人的栈页没映"，不靠半区。
/// `KERNEL_L4_START` 留给 v2（若内核搬高半）。
pub const KERNEL_L4_START: usize = 256;

/// 页表页帧来源——复用 `pagetab::TableSource`。
pub use pagetab::TableSource as TableFrames;

/// 构造一个新的用户任务 L4：分配一张 L4，**整张**拷贝 `kernel_l4_pa`（512 项——
/// 见 `KERNEL_L4_START` 注：本内核不用高半）。返新 L4 的 PA。
///
/// v1 隔离度：用户 L4 之间**共享内核 L4 里的全部映射**（含 `pd[1]` 那张 2 MiB
/// RWX 用户大页——四任务互见）。每任务 L4 的意义是**有了独立的页表根**——
/// 刀 3 v2 收紧 `pd[1]`（拆成 4K 页表、各自只映自己栈页）后隔离才生效。
///
/// # Safety
/// `kernel_l4_pa` 须指向有效的、4K 对齐的 L4 表（现役内核页表）；恒等映射下直接读。
/// `src.alloc_table()` 返的页已清零（`TableSource` 契约）。
pub fn new_user_aspace(kernel_l4_pa: usize, src: &mut dyn TableSource) -> Option<usize> {
    let l4 = src.alloc_table()?;
    if kernel_l4_pa % PAGE_SIZE != 0 {
        return None;
    }
    // SAFETY: 调用方契约——kernel_l4_pa 是有效 L4；l4 是刚分配的零页。
    // 只拷 L4 的 512 项——中间表（PDPT/PD/PT）与内核**共享**，不深拷。
    unsafe {
        let src_t = &*(kernel_l4_pa as *const [u64; L4_ENTRIES]);
        let dst_t = &mut *(l4 as *mut [u64; L4_ENTRIES]);
        dst_t.copy_from_slice(src_t);
    }
    Some(l4)
}

/// 隔离形态的页表链（v2）：本内核恒等映射是 `pml4[0] → pdpt(1 项) → pd(512 项全
/// 2 MiB 大页，覆盖 1 GiB)`。用户区 2–4 MiB = `pd[1]`。隔离 = 每用户 L4 分自己的
/// `pdpt'` 和 `pd'`（`pd'` 拷内核 `pd` 512 项），再把 `pd'[1]` 从大页改成指向自己的
/// 4K 页表 `pt'`——`pt'` 里只映该任务该看的页。其余 511 个大页保持 supervisor-only
/// 恒等映射——用户态访问 ≥4 MiB 或 <2 MiB 的内核区 #PF。
///
/// 这是**深拷两级**（PDPT + PD），不是只拷 L4——中间表共享的话改 `pd'[1]` 就是改
/// 内核的 `pd[1]`。
pub const PDPT_ENTRIES: usize = 512;
pub const PD_ENTRIES: usize = 512;
/// 用户区在 PD 里的项号（2–4 MiB）。
pub const USER_PD_INDEX: usize = 1;
/// 用户区在 PDPT 里的项号（0–1 GiB）和 PML4 里的项号（0–512 GiB）。
pub const USER_PDPT_INDEX: usize = 0;
pub const USER_L4_INDEX: usize = 0;
/// LAPIC 页所在的 PDPT 项（3–4 GiB，`fee00000`）：SMP 开启后内核在用户 CR3 下
/// 仍要能写 EOI/ICR，所以隔离 L4 必须把这一项从内核 PDPT 原样带过去
/// （supervisor-only，用户态不可见）。非 SMP 构建此项为 0，照样拷贝无害。
pub const LAPIC_PDPT_INDEX: usize = 3;

/// 一页要映到用户 L4 的描述。
#[derive(Debug, Clone, Copy)]
pub struct UserPage {
    pub va: usize,
    pub pa: usize,
    pub prot: Prot,
}

/// 构造隔离的用户 L4：
/// 1. 整张拷内核 L4（`new_user_aspace`）；
/// 2. 分 `pdpt'`，拷内核 `pdpt[USER_PDPT_INDEX]` 项以外的……不——PDPT 只有 1 项有意义，
///    直接写 `pdpt'[0] = pd' | P|W`（supervisor——用户态不该走这级，但 CPU 走表项要 P）；
/// 3. 分 `pd'`，拷内核 `pd` 512 项；
/// 4. 分 `pt'`（4K 页表），按 `pages` 填；
/// 5. `pd'[USER_PD_INDEX] = pt' | P|W|U`（U 位让用户态走遍历；权限在 `pt'` 收口）；
/// 6. `l4'[USER_L4_INDEX] = pdpt' | P|W`。
///
/// 中间级（PDPT/PD）**不开 U 位**——用户态走 L4→PDPT→PD→PT 四级，x86 要求每一级
/// 都有 U 才让用户访问；但本内核的内核区在同一个 PDPT/PD 下……**矛盾**：若 PDPT/PD
/// 不开 U，用户态访问 2–4 MiB 也 #PF（CPU 在 PDPT 级就拒）；若开 U，用户态能"走
/// 过"但 PT 里没映的页仍 #PF——保护由 PT 收口。所以 **PDPT/PD 开 U**（与 `sysret_init`
/// 三级开 U 同形），隔离靠 PT 的项。
///
/// # Safety
/// `kernel_l4_pa` 须指向有效 L4；`pages` 的 `va` 须在 2–4 MiB 内且 4K 对齐（否则
/// `Err`）；`src.alloc_table()` 返已清零页。
pub fn new_user_aspace_isolated(
    kernel_l4_pa: usize,
    pages: &[UserPage],
    src: &mut dyn TableSource,
) -> Result<usize, pagetab::MapErr> {
    use pagetab::{PTE_P, PTE_PA_MASK};
    let l4 = new_user_aspace(kernel_l4_pa, src).ok_or(pagetab::MapErr::NoFrames)?;
    // 读内核链：l4[0] → pdpt_pa，pdpt[0] → pd_pa，pd[1] 现值（大页 | U，丢掉）
    // SAFETY: 调用方契约——kernel_l4_pa 有效。
    let (kpdpt_pa, kpd_pa) = unsafe {
        let l4t = &*(kernel_l4_pa as *const [u64; L4_ENTRIES]);
        let pdpt_pa = (l4t[USER_L4_INDEX] & PTE_PA_MASK) as usize;
        let pdpt = &*(pdpt_pa as *const [u64; PDPT_ENTRIES]);
        let pd_pa = (pdpt[USER_PDPT_INDEX] & PTE_PA_MASK) as usize;
        (pdpt_pa, pd_pa)
    };
    if kpdpt_pa == 0 || kpd_pa == 0 {
        return Err(pagetab::MapErr::NotMapped);
    }
    let pdpt_n = src.alloc_table().ok_or(pagetab::MapErr::NoFrames)?;
    let pd_n = src.alloc_table().ok_or(pagetab::MapErr::NoFrames)?;
    let pt_n = src.alloc_table().ok_or(pagetab::MapErr::NoFrames)?;
    // SAFETY: 三张都是刚分配的零页；kpd_pa 是内核 PD。
    unsafe {
        // pd' = 内核 pd 的拷贝
        let kpd = &*(kpd_pa as *const [u64; PD_ENTRIES]);
        let pd = &mut *(pd_n as *mut [u64; PD_ENTRIES]);
        pd.copy_from_slice(kpd);
        // pt' 先按 pages 填用户页（零页上做范围/对齐/重复校验，语义不变）
        let pt = &mut *(pt_n as *mut [u64; 512]);
        for pg in pages {
            if pg.va % PAGE_SIZE != 0 || pg.pa % PAGE_SIZE != 0 {
                return Err(pagetab::MapErr::NotAligned);
            }
            // 先判范围再算下标——`va < 2 MiB` 时减法在 usize 下溢。
            let user_lo = USER_PD_INDEX << 21;
            if pg.va < user_lo || pg.va >= user_lo + (512 << 12) {
                return Err(pagetab::MapErr::OutOfRange);
            }
            let idx = (pg.va - user_lo) >> 12;
            if pt[idx] & PTE_P != 0 {
                return Err(pagetab::MapErr::AlreadyMapped);
            }
            pt[idx] = pg.pa as u64 | pg.prot.pte_flags();
        }
        // 再把 pt' 中仍未映射的项铺成 supervisor 恒等映射——继承内核 PD[1] 大页
        // 在该 2 MiB 的身份。此前 pt' 只含用户页：内核在 2–4 MiB 的内存（FRAME_ALLOC
        // 分配的 kstack/页表帧一旦越过 2 MiB 边界）在用户 CR3 下不可达——用户态
        // syscall 进内核后按 TSS.rsp0 压帧到不可写的 kstack → #DF（切片 9 实抓：
        // rsp0=0x21ac3d0 在 PD[1] 区间、AP 用户 CR3 下无映射）。NX/W 位按大页继承。
        let kpd1 = kpd[USER_PD_INDEX];
        let big_nx = kpd1 & pagetab::PTE_NX;
        let big_w = kpd1 & pagetab::PTE_W;
        for (i, e) in pt.iter_mut().enumerate() {
            if *e & PTE_P == 0 {
                let pa = (USER_PD_INDEX << 21) + (i << 12);
                *e = pa as u64 | PTE_P | big_w | big_nx;
            }
        }
        // pd'[1] = pt' | P|W|U（U 让用户态走到 PT；PT 项收口权限）
        pd[USER_PD_INDEX] = pt_n as u64 | PTE_P | pagetab::PTE_W | pagetab::PTE_U;
        // pdpt'[0] = pd' | P|W|U
        let pdpt = &mut *(pdpt_n as *mut [u64; PDPT_ENTRIES]);
        pdpt[USER_PDPT_INDEX] = pd_n as u64 | PTE_P | pagetab::PTE_W | pagetab::PTE_U;
        // 继承内核的 LAPIC 映射（若已建立）：仅 supervisor，用户态走不到。
        let kpdpt = &*(kpdpt_pa as *const [u64; PDPT_ENTRIES]);
        pdpt[LAPIC_PDPT_INDEX] = kpdpt[LAPIC_PDPT_INDEX];
        // l4'[0] = pdpt' | P|W|U
        let l4t = &mut *(l4 as *mut [u64; L4_ENTRIES]);
        l4t[USER_L4_INDEX] = pdpt_n as u64 | PTE_P | pagetab::PTE_W | pagetab::PTE_U;
    }
    Ok(l4)
}

/// 往用户 L4 挂一页：`va` → `pa`，权限 `prot`。中间表缺就分配。
pub fn map_user(
    l4_pa: usize,
    va: usize,
    pa: usize,
    prot: Prot,
    src: &mut dyn TableSource,
) -> Result<(), pagetab::MapErr> {
    pagetab::map(l4_pa, va, pa, prot, src)
}

#[cfg(test)]
mod tests {
    use super::*;
    use pagetab::{PTE_P, PTE_PA_MASK, PTE_PS, PTE_U};

    /// 与 pagetab 测试同形的假物理内存。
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
            HostMem { buf, base, next: 1, pages }
        }
        fn alloc(&mut self) -> Option<usize> {
            if self.next >= self.pages {
                return None;
            }
            let abs = self.base + self.next * PAGE_SIZE;
            self.next += 1;
            unsafe { core::ptr::write_bytes(abs as *mut u64, 0, 512) };
            Some(abs)
        }
    }

    impl TableSource for HostMem {
        fn alloc_table(&mut self) -> Option<usize> {
            self.alloc()
        }
    }

    /// 造一张"内核 L4"：高位 [256..512) 每项指向一个假 PA（|P），低位零。
    fn fake_kernel_l4(hm: &mut HostMem) -> usize {
        let l4 = hm.alloc().unwrap();
        let t = unsafe { &mut *(l4 as *mut [u64; L4_ENTRIES]) };
        for (i, e) in t[KERNEL_L4_START..].iter_mut().enumerate() {
            *e = ((0x10_0000 + i * PAGE_SIZE) as u64) | PTE_P;
        }
        l4
    }

    #[test]
    fn new_aspace_copies_whole_kernel_l4() {
        let mut hm = HostMem::new(8);
        let kl4 = fake_kernel_l4(&mut hm);
        // 低位也放一项——模拟 pd[1] 那种"内核区里的用户页"
        unsafe { (*(kl4 as *mut [u64; L4_ENTRIES]))[0] = (0x99_0000u64) | PTE_P | PTE_U };
        let ul4 = new_user_aspace(kl4, &mut hm).unwrap();
        let k = unsafe { &*(kl4 as *const [u64; L4_ENTRIES]) };
        let u = unsafe { &*(ul4 as *const [u64; L4_ENTRIES]) };
        assert_eq!(u, k, "整张 L4 逐项相同（含低位）");
    }

    #[test]
    fn two_aspaces_are_independent() {
        let mut hm = HostMem::new(8);
        let kl4 = fake_kernel_l4(&mut hm);
        let a = new_user_aspace(kl4, &mut hm).unwrap();
        let b = new_user_aspace(kl4, &mut hm).unwrap();
        let data = hm.alloc().unwrap();
        map_user(a, 0x1000_0000, data, pagetab::PROT_USER_RW, &mut hm).unwrap();
        assert!(pagetab::lookup(a, 0x1000_0000).is_some());
        assert!(pagetab::lookup(b, 0x1000_0000).is_none(), "b 的低位是独立的零页，看不到 a 的映射");
    }

    #[test]
    fn map_user_marks_intermediate_user_walkable() {
        let mut hm = HostMem::new(16);
        let kl4 = fake_kernel_l4(&mut hm);
        let a = new_user_aspace(kl4, &mut hm).unwrap();
        let data = hm.alloc().unwrap();
        map_user(a, 0x2000_0000, data, pagetab::PROT_USER_RX, &mut hm).unwrap();
        let t = unsafe { &*(a as *const [u64; L4_ENTRIES]) };
        let e4 = t[0]; // 0x2000_0000 的 L4 索引 = 0
        assert_eq!(e4 & (PTE_P | PTE_U), PTE_P | PTE_U);
        let l3 = unsafe { &*((e4 & PTE_PA_MASK) as usize as *const [u64; 512]) };
        assert_eq!(l3[0] & (PTE_P | PTE_U), PTE_P | PTE_U);
        let (_, fl) = pagetab::lookup(a, 0x2000_0000).unwrap();
        assert_eq!(fl & PTE_U, PTE_U, "用户页带 U");
        assert_eq!(fl & (1 << 1), 0, "RX 无 W");
    }

    /// 造一张完整的"内核页表链"：L4 → PDPT → PD(512 大页) → 1 GiB。
    /// `pd[1]` 置 `|U`（模拟 sysret_init）。
    fn fake_kernel_chain(hm: &mut HostMem) -> usize {
        use pagetab::{PTE_PS, PTE_W};
        let l4 = hm.alloc().unwrap();
        let pdpt = hm.alloc().unwrap();
        let pd = hm.alloc().unwrap();
        unsafe {
            let l4t = &mut *(l4 as *mut [u64; 512]);
            l4t[0] = pdpt as u64 | PTE_P | PTE_W;
            let pdptt = &mut *(pdpt as *mut [u64; 512]);
            pdptt[0] = pd as u64 | PTE_P | PTE_W;
            let pdt = &mut *(pd as *mut [u64; 512]);
            for i in 0..512 {
                let mut e = ((i as u64) << 21) | PTE_P | PTE_W | PTE_PS;
                if i == 1 {
                    e |= PTE_U;
                }
                pdt[i] = e;
            }
        }
        l4
    }

    #[test]
    fn isolated_aspace_has_own_pd_and_pt() {
        let mut hm = HostMem::new(64);
        let kl4 = fake_kernel_chain(&mut hm);
        let code = hm.alloc().unwrap();
        let stack_a = hm.alloc().unwrap();
        let a = new_user_aspace_isolated(
            kl4,
            &[
                UserPage { va: 0x20_0000, pa: code, prot: pagetab::PROT_USER_RX },
                UserPage { va: 0x3F_F000, pa: stack_a, prot: pagetab::PROT_USER_RW },
            ],
            &mut hm,
        )
        .unwrap();
        // a 的 pd[1] 应是 4K 页表指针（无 PS 位），不是大页
        let (pdpt, pd) = chain_pd(a);
        assert_eq!(pd[1] & PTE_PS, 0, "pd[1] 不再是大页");
        assert_ne!((pd[1] & PTE_PA_MASK) as usize, 0);
        // 其他大页保持（pd[2] 仍是 4–6 MiB 大页，无 U）
        assert_ne!(pd[2] & PTE_PS, 0, "pd[2] 仍是大页");
        assert_eq!(pd[2] & PTE_U, 0, "内核大页不开 U");
        let _ = pdpt;
        // a 内可查
        let (pa, fl) = pagetab::lookup(a, 0x20_0000).unwrap();
        assert_eq!(pa, code);
        assert_eq!(fl & PTE_U, PTE_U);
        let (_, fl) = pagetab::lookup(a, 0x3F_F000).unwrap();
        assert_ne!(fl & (1 << 1), 0, "栈 RW");
        assert_ne!(fl & (1 << 63), 0, "栈 NX（PROT_USER_RW 的 x=false）");
    }

    /// SMP 开启后内核在用户 CR3 下仍要能写 LAPIC EOI/ICR：隔离 L4 必须把内核
    /// PDPT[3]（LAPIC 页，supervisor-only）原样带过去，而 PDPT 的其他项保持独立。
    #[test]
    fn isolated_aspace_inherits_kernel_lapic_pdpt_entry() {
        let mut hm = HostMem::new(64);
        let kl4 = fake_kernel_chain(&mut hm);
        // 模拟 pvh_smp::map_lapic：内核 PDPT[3] → 一张 supervisor 页表。
        let kpdpt_pa = (unsafe { (*(kl4 as *const [u64; 512]))[0] } & PTE_PA_MASK) as usize;
        let lapic_dir = hm.alloc().unwrap();
        unsafe {
            (*(kpdpt_pa as *mut [u64; 512]))[LAPIC_PDPT_INDEX] = lapic_dir as u64 | PTE_P;
        }
        let code = hm.alloc().unwrap();
        let stack_a = hm.alloc().unwrap();
        let a = new_user_aspace_isolated(
            kl4,
            &[
                UserPage { va: 0x20_0000, pa: code, prot: pagetab::PROT_USER_RX },
                UserPage { va: 0x3F_F000, pa: stack_a, prot: pagetab::PROT_USER_RW },
            ],
            &mut hm,
        )
        .unwrap();
        let updpt_pa = (unsafe { (*(a as *const [u64; 512]))[0] } & PTE_PA_MASK) as usize;
        assert_ne!(updpt_pa, kpdpt_pa, "用户 PDPT 与内核 PDPT 独立");
        let updpt = unsafe { &*(updpt_pa as *const [u64; 512]) };
        let kpdpt = unsafe { &*(kpdpt_pa as *const [u64; 512]) };
        assert_eq!(
            updpt[LAPIC_PDPT_INDEX],
            lapic_dir as u64 | PTE_P,
            "LAPIC 页目录指针从内核 PDPT[3] 原样继承"
        );
        assert_eq!(updpt[LAPIC_PDPT_INDEX] & PTE_U, 0, "继承项 supervisor-only，用户态走不到");
        assert_eq!(updpt[5], kpdpt[5], "其余 PDPT 项与内核一致（这里都是零）");
        assert_ne!(updpt[0], kpdpt[0], "PDPT[0] 仍指向用户自己的 PD'");
    }

    #[test]
    fn isolated_aspaces_do_not_see_each_others_stack() {
        let mut hm = HostMem::new(64);
        let kl4 = fake_kernel_chain(&mut hm);
        let code = hm.alloc().unwrap();
        let sa = hm.alloc().unwrap();
        let sb = hm.alloc().unwrap();
        let a = new_user_aspace_isolated(
            kl4,
            &[UserPage { va: 0x20_0000, pa: code, prot: pagetab::PROT_USER_RX }, UserPage { va: 0x3F_F000, pa: sa, prot: pagetab::PROT_USER_RW }],
            &mut hm,
        )
        .unwrap();
        let b = new_user_aspace_isolated(
            kl4,
            &[UserPage { va: 0x20_0000, pa: code, prot: pagetab::PROT_USER_RX }, UserPage { va: 0x30_0000, pa: sb, prot: pagetab::PROT_USER_RW }],
            &mut hm,
        )
        .unwrap();
        // 共享代码页两边都见
        assert!(pagetab::lookup(a, 0x20_0000).is_some());
        assert!(pagetab::lookup(b, 0x20_0000).is_some());
        // 各自栈自己见
        assert!(pagetab::lookup(a, 0x3F_F000).is_some());
        assert!(pagetab::lookup(b, 0x30_0000).is_some());
        // **对方栈不可达**——隔离。pt' 现在把 2–4 MiB 铺成 supervisor 恒等映射
        // （内核 kstack/页表帧落在该区间时用户 CR3 下仍可达），所以 b 的栈 VA
        // 在 a 里"存在"但是 supervisor 恒等（指向物理同址，不是 b 的栈帧），U=0。
        let a_at_b = pagetab::lookup(a, 0x30_0000).expect("supervisor identity fill");
        assert_eq!(a_at_b.1 & PTE_U, 0, "a 里 0x30_0000 是 supervisor 页，用户态走不到");
        assert_eq!(a_at_b.0, 0x30_0000, "恒等映射，不是 b 的栈帧");
        let b_at_a = pagetab::lookup(b, 0x3F_F000).expect("supervisor identity fill");
        assert_eq!(b_at_a.1 & PTE_U, 0, "b 里 0x3F_F000 是 supervisor 页");
        assert_eq!(b_at_a.0, 0x3F_F000);
        // 用户自己的栈仍是用户页
        let (_, sa_flags) = pagetab::lookup(a, 0x3F_F000).unwrap();
        assert_ne!(sa_flags & PTE_U, 0);
        // 内核区（≥4 MiB）用户不可见——lookup 走得到但 U 位零；pagetab::lookup 不判 U，
        // 这里直接查 pd[2] 的 U 位
        let (_, pd) = chain_pd(a);
        assert_eq!(pd[2] & PTE_U, 0);
    }

    #[test]
    fn isolated_aspace_does_not_touch_kernel_chain() {
        let mut hm = HostMem::new(64);
        let kl4 = fake_kernel_chain(&mut hm);
        let k_pd1_before = unsafe {
            let l4t = &*(kl4 as *const [u64; 512]);
            let pdpt = &*((l4t[0] & PTE_PA_MASK) as usize as *const [u64; 512]);
            let pd = &*((pdpt[0] & PTE_PA_MASK) as usize as *const [u64; 512]);
            pd[1]
        };
        let _ = new_user_aspace_isolated(
            kl4,
            &[UserPage { va: 0x20_0000, pa: hm.alloc().unwrap(), prot: pagetab::PROT_USER_RX }],
            &mut hm,
        )
        .unwrap();
        let k_pd1_after = unsafe {
            let l4t = &*(kl4 as *const [u64; 512]);
            let pdpt = &*((l4t[0] & PTE_PA_MASK) as usize as *const [u64; 512]);
            let pd = &*((pdpt[0] & PTE_PA_MASK) as usize as *const [u64; 512]);
            pd[1]
        };
        assert_eq!(k_pd1_before, k_pd1_after, "内核 pd[1] 不该被改——深拷两级的意义");
    }

    #[test]
    fn isolated_rejects_va_outside_user_region() {
        let mut hm = HostMem::new(64);
        let kl4 = fake_kernel_chain(&mut hm);
        let pa = hm.alloc().unwrap();
        assert_eq!(
            new_user_aspace_isolated(kl4, &[UserPage { va: 0x10_0000, pa, prot: pagetab::PROT_USER_RX }], &mut hm),
            Err(pagetab::MapErr::OutOfRange),
            "<2 MiB 是内核区"
        );
        assert_eq!(
            new_user_aspace_isolated(kl4, &[UserPage { va: 0x40_0000, pa, prot: pagetab::PROT_USER_RX }], &mut hm),
            Err(pagetab::MapErr::OutOfRange),
            "≥4 MiB 是内核区"
        );
    }

    fn chain_pd(l4_pa: usize) -> (usize, [u64; 512]) {
        unsafe {
            let l4t = &*(l4_pa as *const [u64; 512]);
            let pdpt = &*((l4t[0] & PTE_PA_MASK) as usize as *const [u64; 512]);
            let pd = &*((pdpt[0] & PTE_PA_MASK) as usize as *const [u64; 512]);
            (pdpt as *const _ as usize, *pd)
        }
    }

    #[test]
    fn rejects_misaligned_kernel_l4() {
        let mut hm = HostMem::new(4);
        let kl4 = fake_kernel_l4(&mut hm);
        assert!(new_user_aspace(kl4 + 8, &mut hm).is_none());
    }

    #[test]
    fn no_frame_returns_none() {
        let mut hm = HostMem::new(2);
        let kl4 = fake_kernel_l4(&mut hm); // 占 1，剩 0（第 0 页保留）
        assert!(new_user_aspace(kl4, &mut hm).is_none());
    }
}
