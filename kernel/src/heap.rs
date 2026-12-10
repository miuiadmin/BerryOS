//! 内核 slab 堆：`#[global_allocator]` 实现，使能 `alloc` crate（Box/Vec/…）。
//!
//! 架构：
//!  - **小对象**（`max(size, align) <= 2048`）：按 2 的幂 size-class（8…2048）取自
//!    slab——每页 4KiB 切成若干等大槽，空槽用侵入式单链表（槽首存 next 指针）。
//!  - **大对象**（`> 2048`）：直接向帧分配器取 `2^order` 连续页，经
//!    `phys_to_virt` 映入内核 direct map（2b-1 起高半，非身份映射）。
//!
//! dealloc 据 `Layout` 重算同样判定（对称），无需元数据旁路。
//!
//! 后备帧来自内核全局帧分配器（buddy）的锁内取口（[`crate::mm::with_frames`] 与
//! [`crate::mm::frames_locked`]）。**G0 简化**：slab 页即使全槽空闲也不归还
//! buddy（内核堆小、128MiB RAM 充裕）；大对象页如实归还。
//!
//! **同步**：`freelists` 与底层帧分配器统一受第 5 层分配器锁（`crate::mm::alloc_lock`，
//! irqsave 自旋锁）互斥保护——本核任意语境的 Box/Vec 操作、对核的并发分配与回收
//! 排水的析构都经它串行。
//!
//! **分配上下文纪律**：IRQ 热路径零分配零释放（timer/GIC 异常路径不碰堆）；SVC
//! 同步异常上下文与内核任务语境允许分配与释放。分配器锁非重入：锁窗内
//! （`with_frames` 闭包内）触发堆分配或帧操作即同核重入，由 `alloc_lock` 入口的
//! 重入检查拦下（panic 而非挂死）；分配失败的 no-panic 纪律见 3b3 审查 H2 try 化。
//!
//! **单源纪律（W3-Q39）**：size-class 取整/align 修正/切页几何/整页 ceil 除与
//! buddy 阶算术唯一事实源在 [`berry_heapface`]（host 钉板 8 测）；本模块
//! 留物理臂——侵入式 freelist `push`/`pop`、帧源的锁内取口、`phys_to_virt`
//! 映射与 loud 报错。alloc/dealloc 路由对称律由 `route`/`dealloc_route`
//! 同一函数结构性保证。

use alloc::alloc::{GlobalAlloc, Layout};
use alloc::boxed::Box;
use berry_hal_aarch64::{uart_put_dec, uart_put_hex64, uart_puts};
use berry_heapface::{
    class_index, dealloc_route, mag_cap, mag_drain_batch, mag_refill_batch, needs_drain,
    realloc_inplace, route, Route, MAG_CPUS_MAX, PAGE_SIZE, SLAB_CLASSES,
};
use berry_mm::va::{phys_to_virt, virt_to_phys, PAGE_SHIFT};
use core::cell::UnsafeCell;
use core::ptr;

// 单源对拍：heapface 与 berry-mm 的页几何常量必须同值。
const _: () = assert!(PAGE_SIZE == berry_mm::va::PAGE_SIZE as usize);

/// Lock Model #62 Wave 2C：64B 缓存行对齐的每核本地 Slab 弹匣（9 档各一条本地侵入式单链表 + 计数）。
///
/// 同步不变量：
/// - `per_cpu[cpu]` 仅在 `berry_hal_aarch64::smp::smp_active() == true`、本核 `cpu_id() == cpu`
///   且 `DAIF.I` 屏蔽态（`irq_save() + disable_irq()`）下独占访问，绝不跨核共享、绝不抢全局
///   `ALLOC_LOCK`；
/// - `ktest` 单核阶段 `smp_active() == false`，全部走既有全局 `ALLOC_LOCK` 路径，完全保持
///   `knives::heap_alloc_lock` 的 `alloc_acquires() >= n0 + 8` 契约零回归。
#[repr(align(64))]
struct CpuMag {
    heads: [*mut u8; SLAB_CLASSES.len()],
    counts: [u16; SLAB_CLASSES.len()],
}

impl CpuMag {
    const fn new() -> Self {
        Self {
            heads: [ptr::null_mut(); SLAB_CLASSES.len()],
            counts: [0u16; SLAB_CLASSES.len()],
        }
    }
}

pub struct SlabHeap {
    /// 全局中央后备 freelist（每类一条侵入式单链表，由 `ALLOC_LOCK` 保护）。
    freelists: UnsafeCell<[*mut u8; SLAB_CLASSES.len()]>,
    /// 每核 64B 缓存行隔离本地 Slab 弹匣（SMP 激活后零锁快路径，单核最坏滞留 14 KiB）。
    per_cpu: [UnsafeCell<CpuMag>; MAG_CPUS_MAX],
}

impl SlabHeap {
    pub const fn new() -> Self {
        SlabHeap {
            freelists: UnsafeCell::new([ptr::null_mut(); SLAB_CLASSES.len()]),
            per_cpu: [const { UnsafeCell::new(CpuMag::new()) }; MAG_CPUS_MAX],
        }
    }
}

// SAFETY:
// 1. `freelists` 的一切读写均在 `crate::mm::alloc_lock` 互斥锁窗内；
// 2. `per_cpu[cpu]` 仅由 CPU `cpu` 在 `irq_save + disable_irq` 关中断窗内独占访问（IRQ 路径零堆分配）。
unsafe impl Sync for SlabHeap {}

unsafe impl GlobalAlloc for SlabHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        match route(layout.size(), layout.align()) {
            Some(Route::Slab { class, slots }) => {
                let ci = class_index(class).expect("Slab 路由 class 必在表内");
                // SMP 激活后优先走零锁每核本地弹匣快路径（~10 cycles，免夺全局 ALLOC_LOCK）。
                if berry_hal_aarch64::smp::smp_active() {
                    let cpu = berry_hal_aarch64::smp::cpu_id();
                    if cpu < MAG_CPUS_MAX {
                        let daif = berry_hal_aarch64::irq_save();
                        berry_hal_aarch64::disable_irq();
                        let mag = &mut *self.per_cpu[cpu].get();
                        if let Some(slot) = pop_list(&mut mag.heads[ci]) {
                            mag.counts[ci] -= 1;
                            berry_hal_aarch64::irq_restore(daif);
                            return slot;
                        }
                        // 本地弹匣空：一次 `ALLOC_LOCK` 批量进货 `mag_refill_batch(ci)` 枚。
                        let batch_n = mag_refill_batch(ci);
                        let mut stash_head: *mut u8 = ptr::null_mut();
                        let mut stash_cnt: u16 = 0;
                        let mut ret: *mut u8 = ptr::null_mut();
                        {
                            let mut g = crate::mm::alloc_lock();
                            let fl = &mut *self.freelists.get();
                            for k in 0..batch_n {
                                let p = match pop(fl, ci) {
                                    Some(s) => s,
                                    None => {
                                        let frame = match crate::mm::frames_locked(&mut g).alloc() {
                                            Ok(pfn) => pfn,
                                            Err(_) => break,
                                        };
                                        let base = phys_to_virt(frame << PAGE_SHIFT) as *mut u8;
                                        for i in 1..slots {
                                            push(fl, ci, base.add(i * class));
                                        }
                                        base
                                    }
                                };
                                if k == 0 {
                                    ret = p;
                                } else {
                                    push_list(&mut stash_head, p);
                                    stash_cnt += 1;
                                }
                            }
                        }
                        if stash_cnt > 0 {
                            // 挂入当前空本地弹匣（关中断期间本核独占）。
                            mag.heads[ci] = stash_head;
                            mag.counts[ci] = stash_cnt;
                        }
                        berry_hal_aarch64::irq_restore(daif);
                        return ret;
                    }
                }
                // 单核 boot / ktest 路径：直走全局 `ALLOC_LOCK`（保 `heap_alloc_lock` 断言）。
                let mut g = crate::mm::alloc_lock();
                let fl = &mut *self.freelists.get();
                if let Some(slot) = pop(fl, ci) {
                    return slot;
                }
                let frame = match crate::mm::frames_locked(&mut g).alloc() {
                    Ok(pfn) => pfn,
                    Err(_) => return ptr::null_mut(),
                };
                let base = phys_to_virt(frame << PAGE_SHIFT) as *mut u8;
                for i in 1..slots {
                    push(fl, ci, base.add(i * class));
                }
                base
            }
            // 整页路径
            Some(Route::Pages { order, .. }) => {
                match crate::mm::with_frames(|fa| fa.alloc_order(order)) {
                    Ok(pfn) => phys_to_virt(pfn << PAGE_SHIFT) as *mut u8,
                    Err(_) => ptr::null_mut(),
                }
            }
            // 零大小（Layout 非零不变量外的防御面）：拒分配，不 panic。
            None => ptr::null_mut(),
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        match dealloc_route(layout.size(), layout.align()) {
            Some(Route::Slab { class, .. }) => {
                let ci = class_index(class).expect("Slab 路由 class 必在表内");
                if berry_hal_aarch64::smp::smp_active() {
                    let cpu = berry_hal_aarch64::smp::cpu_id();
                    if cpu < MAG_CPUS_MAX {
                        let daif = berry_hal_aarch64::irq_save();
                        berry_hal_aarch64::disable_irq();
                        let mag = &mut *self.per_cpu[cpu].get();
                        if !needs_drain(mag.counts[ci] as usize, ci) {
                            push_list(&mut mag.heads[ci], ptr);
                            mag.counts[ci] += 1;
                            berry_hal_aarch64::irq_restore(daif);
                            return;
                        }
                        // 本地弹匣满：先在无锁态拆出 `mag_drain_batch(ci)` 枚半满批量，再一次 `ALLOC_LOCK` 归还。
                        let drain_n = mag_drain_batch(ci).min(mag_cap(ci));
                        let mut batch_head: *mut u8 = ptr;
                        (ptr as *mut *mut u8).write(ptr::null_mut());
                        for _ in 1..drain_n {
                            if let Some(s) = pop_list(&mut mag.heads[ci]) {
                                mag.counts[ci] -= 1;
                                push_list(&mut batch_head, s);
                            } else {
                                break;
                            }
                        }
                        {
                            let _g = crate::mm::alloc_lock();
                            let fl = &mut *self.freelists.get();
                            let mut cur = batch_head;
                            while !cur.is_null() {
                                let next = *(cur as *const *mut u8);
                                push(fl, ci, cur);
                                cur = next;
                            }
                        }
                        berry_hal_aarch64::irq_restore(daif);
                        return;
                    }
                }
                let _g = crate::mm::alloc_lock();
                push(&mut *self.freelists.get(), ci, ptr)
            }
            Some(Route::Pages { order, .. }) => {
                // 2b-1 起高半 direct map：alloc 侧返回的是 phys_to_virt(pfn<<SHIFT)，
                // 还帧前必须折回 PA——旧「VA==PA」是 2b-1 之前的过时前提，照抄会把
                // 高半 VA 当 PFN 还帧必 Err，被吞错后每块静默漏帧（S-2 vmo_cap 踩亮）。
                let pfn = virt_to_phys(ptr as usize) >> PAGE_SHIFT;
                let free_res = crate::mm::with_frames(|fa| fa.free(pfn, order));
                if free_res.is_err() {
                    // loud-not-silent：坏块不静默吞（吞错正是上雷存活至今的原因）。
                    // 锁外告警打印（ALLOC 在 PRINT 之外——锁序正序）。
                    uart_puts(b"heap: large dealloc free failed pfn=0x");
                    uart_put_hex64(pfn as u64);
                    uart_puts(b" order=");
                    uart_put_dec(order as u64);
                    uart_puts(b"\n");
                }
            }
            // 零大小 dealloc：无账可还（Layout 非零不变量下不到达；loud 不吞）。
            None => uart_puts(b"heap: dealloc zero-size layout\n"),
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // 原位快路径（内核深度进化审计 01 号机会 4）：新旧布局路由到同一
        // slab class / 同一 buddy 阶时块自足，原指针直返——省「新分配＋
        // memcpy＋释放」整链（Rust 默认 realloc 走该链）。Vec push 增长
        // （24B→32B/600B→1024B 同 class）是全系统热面；判定律单源
        // berry_heapface::realloc_inplace（host 钉板），本臂只做物理分派。
        // SAFETY: ptr 必须来自本分配器先前的 alloc/realloc（GlobalAlloc
        // 合同）；判定只读 layout 数值，不触 *ptr。接口无 new_align——
        // 新块沿用旧块对齐（alloc crate 合同），判据同源无第二实现。
        match realloc_inplace(layout.size(), layout.align(), new_size, layout.align()) {
            // 同 class/阶：块自足（容量 ≥ new_size 且对齐覆盖），零拷贝直返。
            Some(true) => ptr,
            // 需搬移或防御面（new_size == 0）：落「新分配＋拷贝＋释放」
            // 默认链——与 std 默认 realloc 语义一致。
            _ => {
                // Layout 构造失败（new_size 溢出 isize）按 OOM 返 null 不
                // panic（3b3 H2 同纪律；调用方合同下不到达）。
                let new_layout = match Layout::from_size_align(new_size, layout.align()) {
                    Ok(nl) => nl,
                    Err(_) => return core::ptr::null_mut(),
                };
                let new_ptr = unsafe { self.alloc(new_layout) };
                if new_ptr.is_null() {
                    return core::ptr::null_mut();
                }
                // SAFETY: 两块均来自本分配器且不同块（非重叠）；收缩取
                // min 截断、增长拷旧块全长——realloc 合同。
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        ptr,
                        new_ptr,
                        core::cmp::min(layout.size(), new_size),
                    );
                    self.dealloc(ptr, layout);
                }
                new_ptr
            }
        }
    }
}

/// Fallible 装箱（3b3 审查 H2 try 化基础件）：`Box::new` 在分配失败时 abort
/// （= 内核停机）——EL0 可经 vmo_create/process_start/channel_create 触发，违
/// ABI §8.0「永不 panic」。syscall 可达路径的装箱一律走本助手，失败折
/// -ENOMEM；boot/ktest 可信语境仍可用 `Box::new`/`expect`。
pub fn try_box<T>(val: T) -> Option<Box<T>> {
    let layout = core::alloc::Layout::for_value(&val);
    // SAFETY: layout 非零（T 至少 1 字节）；走本模块的全局分配器。
    let ptr = unsafe { alloc::alloc::alloc(layout) } as *mut T;
    if ptr.is_null() {
        return None; // OOM：不 abort（Box::new 走 handle_alloc_error 即 abort）
    }
    // SAFETY: ptr 有效未初始化——write 转移所有权。
    unsafe { ptr.write(val) };
    // SAFETY: 该块按全局分配器 + for_value 布局分配，from_raw 收回构成合法 Box
    // （std `Box::try_new` 内部实现同构；try_new 本体仍锁 allocator_api）。
    Some(unsafe { Box::from_raw(ptr) })
}

// ---- freelist（侵入式：槽首存 next 指针）----

#[inline]
unsafe fn pop_list(head: &mut *mut u8) -> Option<*mut u8> {
    let slot = *head;
    if slot.is_null() {
        return None;
    }
    *head = *(slot as *const *mut u8);
    Some(slot)
}

#[inline]
unsafe fn push_list(head: &mut *mut u8, slot: *mut u8) {
    *(slot as *mut *mut u8) = *head;
    *head = slot;
}

unsafe fn pop(fl: &mut [*mut u8; SLAB_CLASSES.len()], ci: usize) -> Option<*mut u8> {
    let slot = fl[ci];
    if slot.is_null() {
        return None;
    }
    fl[ci] = *(slot as *const *mut u8); // 头 = next
    Some(slot)
}

unsafe fn push(fl: &mut [*mut u8; SLAB_CLASSES.len()], ci: usize, slot: *mut u8) {
    *(slot as *mut *mut u8) = fl[ci]; // next = 旧头
    fl[ci] = slot;
}

// ---- class / order 算术：单源外迁 berry-heapface（W3-Q39，host 钉板）----
// 本地仅保留消费面（alloc/dealloc 两臂同源路由 route/dealloc_route）；
// class_index/effective_size/div_round_up/order_for/slots_per_page 的语义
// 钉板见 heapface/tests/heap_tests.rs（经 kernel 公开 re-export 面为零——
// 内核无外部消费者，纯函数族直接消费 berry-heapface crate 即可）。
