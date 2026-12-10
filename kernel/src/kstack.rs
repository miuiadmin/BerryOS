//! Wave 0 W0-8b：带 4 KiB 硬件未映射守卫页的高半内核栈分配器（TTBR1 `L1[2]`）。
//!
//! 虚拟布局（起始于 `KSTACK_VA_BASE = 0xFFFF_FF80_8000_0000`，占用 TTBR1 尚未使用的
//! 1 GiB 槽 `L1[2]`）：
//! - 每槽步长 `KSTACK_STRIDE = 64 KiB`（16 页）：
//!   - 页 0..4（`slot_base + 0x0000 .. +0x4000`）：**16 KiB 未映射硬件守卫区（PTE = 0）**——
//!     即使大栈帧一次下减亦无法跨过守卫区，越界即刻触发硬件 EL1 Translation Fault；
//!   - 页 4..12（`slot_base + 0x4000 .. +0xC000`）：8 × 4 KiB `AP_EL1_RW | PXN | UXN`
//!     内核栈页（32 KiB，匹配 `berry_sched::STACK_SIZE`）；
//!   - 页 12..16：16 KiB 未映射顶红区。
//! - 总槽数 `KSTACK_MAX_SLOTS = 1024`（覆盖 64 MiB VA = 32 张 L3 表；`init()` 预建
//!   1 张 L2 表与前 2 张 L3 表覆盖前 64 并发任务，超 64 并发按需懒建 L3 表）。
//! - 并发与锁序：全部位图、L2/L3 页表项及帧分配/归还统一串行于 `crate::mm::with_frames`
//!   （`ALLOC_LOCK`，`CLASS_ALLOC`）——零新增锁类、零 `static mut`、与 `reap_drain` 和
//!   `lockdep` 七层全序天然兼容。

use berry_hal_aarch64 as hal;
use berry_mm::va::{phys_to_virt, PAGE_SHIFT, PAGE_SIZE};
use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// TTBR1 `L1[2]` 对应的高半起始 VA（`KERNEL_VA_BASE + 2 GiB`）。
pub const KSTACK_VA_BASE: usize = hal::KERNEL_VA_BASE + (2usize << 30);
/// 每槽步长 = 16 页（64 KiB）：4 守卫页（16 KiB）+ 8 栈页（32 KiB）+ 4 红区页。
const KSTACK_GUARD_PAGES: usize = 4;
const KSTACK_STRIDE_PAGES: usize = 16;
const KSTACK_STRIDE: usize = KSTACK_STRIDE_PAGES * PAGE_SIZE;
/// 有效栈页数 = 8（32 KiB，与 `berry_sched::STACK_SIZE` 严格一致）。
const KSTACK_DATA_PAGES: usize = 8;
const _: () = assert!(KSTACK_DATA_PAGES * PAGE_SIZE == berry_sched::STACK_SIZE);

/// L2 槽上限（32 张 L3 表 × 每表 32 槽 = 1024 并发守卫栈）。
const KSTACK_L3_COUNT: usize = 32;
const SLOTS_PER_L3: usize = 512 / KSTACK_STRIDE_PAGES; // 32
const KSTACK_MAX_SLOTS: usize = KSTACK_L3_COUNT * SLOTS_PER_L3; // 1024
const BITMAP_WORDS: usize = KSTACK_MAX_SLOTS / 64; // 16

/// L2 根页表物理地址（0 = 未初始化）。
static KSTACK_L2_PA: AtomicUsize = AtomicUsize::new(0);
/// 16 张 L3 页表物理地址（0 = 尚未懒分配）。
static KSTACK_L3_PA: [AtomicUsize; KSTACK_L3_COUNT] = [const { AtomicUsize::new(0) }; KSTACK_L3_COUNT];
/// 1024 槽占用位图（`ALLOC_LOCK` 保护下读写）。
static KSTACK_BITMAP: [AtomicU64; BITMAP_WORDS] = [const { AtomicU64::new(0) }; BITMAP_WORDS];

/// 清零一张 4KiB 物理页（走高半直映）。
#[inline]
unsafe fn zero_page(pa: usize) {
    let ptr = phys_to_virt(pa) as *mut u64;
    for i in 0..(PAGE_SIZE / 8) {
        ptr.add(i).write_volatile(0);
    }
}

/// 初始化高半内核栈守卫区并向 `berry_sched` 注册分配/释放钩子。
///
/// 须在 `mm::init` 之后、首个 `Task` 创建之前调用一次（单线程 boot 窗）。
pub fn init() {
    let ok = crate::mm::with_frames(|fa| {
        let Ok(l2_pfn) = fa.alloc() else {
            return false;
        };
        let l2_pa = l2_pfn << PAGE_SHIFT;
        // SAFETY: 新分配独占 4KiB 页表帧。
        unsafe { zero_page(l2_pa) };

        // 预建首张 L3 表（覆盖 0..64 并发栈，保证 PTCHURN 等稳态水位零页表帧涨落）。
        let Ok(l3_pfn) = fa.alloc() else {
            let _ = fa.free(l2_pfn, 0);
            return false;
        };
        let l3_pa = l3_pfn << PAGE_SHIFT;
        // SAFETY: 新分配独占 4KiB 页表帧。
        unsafe {
            zero_page(l3_pa);
            let l2 = phys_to_virt(l2_pa) as *mut u64;
            l2.add(0).write_volatile(hal::table_descriptor(l3_pa));
            hal::ttbr1_install_l2(2, l2_pa);
        }
        KSTACK_L3_PA[0].store(l3_pa, Ordering::Release);
        KSTACK_L2_PA.store(l2_pa, Ordering::Release);
        true
    });
    if ok {
        berry_sched::set_kstack_ops(alloc_guarded_kstack, free_guarded_kstack);
    }
}

/// 分配一枚带 4 KiB 硬件未映射守卫页的 16 KiB 内核栈，返回栈顶 VA（16 字节对齐）。
fn alloc_guarded_kstack() -> Option<usize> {
    let l2_pa = KSTACK_L2_PA.load(Ordering::Acquire);
    if l2_pa == 0 {
        return None;
    }
    crate::mm::with_frames(|fa| {
        // 1. 寻找首个空闲槽位
        let mut chosen: Option<usize> = None;
        for (wi, word) in KSTACK_BITMAP.iter().enumerate() {
            let bits = word.load(Ordering::Relaxed);
            if bits != u64::MAX {
                let bit = (!bits).trailing_zeros() as usize;
                word.store(bits | (1u64 << bit), Ordering::Relaxed);
                chosen = Some(wi * 64 + bit);
                break;
            }
        }
        let slot = chosen?;

        // 2. 确保目标 L3 页表存在
        let l3_idx = slot / SLOTS_PER_L3;
        let mut l3_pa = KSTACK_L3_PA[l3_idx].load(Ordering::Relaxed);
        if l3_pa == 0 {
            let Ok(pfn) = fa.alloc() else {
                release_slot_bit(slot);
                return None;
            };
            l3_pa = pfn << PAGE_SHIFT;
            // SAFETY: 新分配独占 L3 帧，挂入 L2[l3_idx] 前已清零。
            unsafe {
                zero_page(l3_pa);
                core::arch::asm!("dsb ishst", options(nostack, preserves_flags));
                let l2 = phys_to_virt(l2_pa) as *mut u64;
                l2.add(l3_idx).write_volatile(hal::table_descriptor(l3_pa));
                core::arch::asm!("dsb ish", options(nostack, preserves_flags));
            }
            KSTACK_L3_PA[l3_idx].store(l3_pa, Ordering::Relaxed);
        }

        // 3. 分配 4 张物理页（任一失败全量回滚）
        let mut pfns = [0usize; KSTACK_DATA_PAGES];
        for i in 0..KSTACK_DATA_PAGES {
            match fa.alloc() {
                Ok(pfn) => pfns[i] = pfn,
                Err(_) => {
                    for &p in &pfns[..i] {
                        let _ = fa.free(p, 0);
                    }
                    release_slot_bit(slot);
                    return None;
                }
            }
        }

        // 4. 清零并装入 8 张 RW+PXN+UXN 页表叶（前 4 页 16 KiB 保持 PTE=0 作为硬件守卫区）
        let l3_base_slot = (slot % SLOTS_PER_L3) * KSTACK_STRIDE_PAGES;
        let l3 = phys_to_virt(l3_pa) as *mut u64;
        // SAFETY: 槽位已独占；`l3_base_slot + KSTACK_GUARD_PAGES + i < 512`。
        unsafe {
            for g in 0..KSTACK_GUARD_PAGES {
                l3.add(l3_base_slot + g).write_volatile(0); // 显式钉死 16 KiB 守卫区未映射
            }
            for (i, &pfn) in pfns.iter().enumerate() {
                let pa = pfn << PAGE_SHIFT;
                zero_page(pa);
                l3.add(l3_base_slot + KSTACK_GUARD_PAGES + i)
                    .write_volatile(hal::page_descriptor_kernel_rw_xn(pa));
            }
            core::arch::asm!("dsb ish", options(nostack, preserves_flags));
        }

        let slot_base = KSTACK_VA_BASE + slot * KSTACK_STRIDE;
        let top_va = slot_base + (KSTACK_GUARD_PAGES + KSTACK_DATA_PAGES) * PAGE_SIZE;
        Some(top_va)
    })
}

/// 释放带守卫页的内核栈：清叶、全局失效 VA TLB、归还 8 张物理帧并回收槽位。
fn free_guarded_kstack(top_va: usize) {
    let data_offset = (KSTACK_GUARD_PAGES + KSTACK_DATA_PAGES) * PAGE_SIZE;
    if top_va < KSTACK_VA_BASE + data_offset {
        return;
    }
    let rel = top_va - data_offset - KSTACK_VA_BASE;
    if rel % KSTACK_STRIDE != 0 {
        return;
    }
    let slot = rel / KSTACK_STRIDE;
    if slot >= KSTACK_MAX_SLOTS {
        return;
    }
    let l3_idx = slot / SLOTS_PER_L3;
    let l3_pa = KSTACK_L3_PA[l3_idx].load(Ordering::Acquire);
    if l3_pa == 0 {
        return;
    }
    let slot_base = KSTACK_VA_BASE + slot * KSTACK_STRIDE;
    let l3_base_slot = (slot % SLOTS_PER_L3) * KSTACK_STRIDE_PAGES;
    let l3 = phys_to_virt(l3_pa) as *mut u64;

    crate::mm::with_frames(|fa| {
        let mut pas = [0usize; KSTACK_DATA_PAGES];
        // SAFETY: 栈已离队不再被任何 CPU 使用；先摘叶再失效 TLB 后还帧。
        unsafe {
            for i in 0..KSTACK_DATA_PAGES {
                let pte = l3.add(l3_base_slot + KSTACK_GUARD_PAGES + i).read_volatile();
                if pte & 1 != 0 {
                    pas[i] = (pte & 0x0000_FFFF_FFFF_F000) as usize;
                    l3.add(l3_base_slot + KSTACK_GUARD_PAGES + i).write_volatile(0);
                }
            }
        }
        for i in 0..KSTACK_DATA_PAGES {
            hal::tlbi_vaae1is(slot_base + (KSTACK_GUARD_PAGES + i) * PAGE_SIZE);
        }
        for &pa in &pas {
            if pa != 0 {
                let _ = fa.free(pa >> PAGE_SHIFT, 0);
            }
        }
        release_slot_bit(slot);
    });
}

#[inline]
fn release_slot_bit(slot: usize) {
    let wi = slot / 64;
    let bit = slot % 64;
    let cur = KSTACK_BITMAP[wi].load(Ordering::Relaxed);
    KSTACK_BITMAP[wi].store(cur & !(1u64 << bit), Ordering::Relaxed);
}
