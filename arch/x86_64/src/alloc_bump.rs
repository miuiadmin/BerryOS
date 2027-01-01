//! P7-x12：x86 内核 bin 的全局分配器——**bump 分配**（.bss 静态堆，只增不减）。
//!
//! 接线 berry-sched 的前提：`extern crate alloc`（`Box<Task>` 等）要求链接一个
//! `#[global_allocator]`。v1 单核单地址空间、无页框分配器：bump 是最小真实现——
//! 每次分配按 `align` 向前推一格，`dealloc` 空操作（内存不回收；溢出 → 返回 null
//! → `alloc` crate 按合约 `handle_alloc_error` → panic → bin 的 panic 桩 dump+park）。
//! 堆 2 MiB（.bss 零填充，不占镜像体积）；bump 指针 AtomicUsize——多核 SMP 刀前
//! 单写者，原子只为与 `GlobalAlloc` 的 `Sync` 合同对齐。
//!
//! 对位 aarch64 主线 `mm::SlabHeap`（slab + 整页）：那是多任务/用户态/VMO 的全功能
//! 分配器；x86 刀走到那里再换，本模块不假装是它。

use core::alloc::{GlobalAlloc, Layout};
use core::sync::atomic::{AtomicUsize, Ordering};

/// 堆大小（2 MiB）。
pub const HEAP_SIZE: usize = 2 << 20;
/// 堆对齐（最大常规对齐 16；更大对齐的申请由头部填充满足）。
const HEAP_ALIGN: usize = 16;

/// 静态堆本体（.bss）。
#[repr(C, align(16))]
struct Heap([u8; HEAP_SIZE]);
static mut HEAP: Heap = Heap([0; HEAP_SIZE]);

/// bump 指针（相对堆基的偏移）。
static BUMP: AtomicUsize = AtomicUsize::new(0);

/// 全局分配器（零大小标记类型）。
pub struct BumpHeap;

impl BumpHeap {
    /// 指针相对偏移（诊断/自检）。
    pub fn used() -> usize {
        BUMP.load(Ordering::Acquire)
    }

    /// 指针相对偏移上限（诊断/自检）。
    pub fn capacity() -> usize {
        HEAP_SIZE
    }
}

unsafe impl GlobalAlloc for BumpHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let size = layout.size().max(1);
        // 最小对齐 16（P7-x16 实踩）：sched 的 kstack 走 `Vec<u8>`（align 1），bump 偏移
        // 被前序 Box 推到非 16 倍数时 kstack_top 即错位 → `TaskContext::new_kernel`
        // 的 SysV 16 对齐断言在真机 panic。分配器统一拔到 16——与 aarch64 SlabHeap
        // 的小对象槽对齐同口径，调用方零改动。
        let align = layout.align().max(HEAP_ALIGN);
        loop {
            let cur = BUMP.load(Ordering::Acquire);
            // HEAP 只保证 16 字节对齐，大于 16 的 Layout 必须连同真实基址取整。
            let base = core::ptr::addr_of!(HEAP) as usize;
            let padding = base.wrapping_add(cur).wrapping_neg() & (align - 1);
            let Some(start) = cur.checked_add(padding) else {
                return core::ptr::null_mut();
            };
            let Some(end) = start.checked_add(size) else {
                return core::ptr::null_mut();
            };
            if end > HEAP_SIZE {
                return core::ptr::null_mut();
            }
            if BUMP
                .compare_exchange_weak(cur, end, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                // SAFETY: start+size ≤ HEAP_SIZE；堆基 16 对齐；偏移 start 已按 align 对齐。
                return unsafe { core::ptr::addr_of_mut!(HEAP.0).cast::<u8>().add(start) };
            }
            // CAS 失败 = 有并发分配者重试（单核 v1 结构上不发生；保持无锁正确形）。
        }
    }

    /// 空操作——bump 不回收。
    unsafe fn dealloc(&self, _ptr: *mut u8, _layout: Layout) {}

    /// .bss 零填充且 bump 从不重用——分配到的内存天然全零；仍显式清零防
    /// 「未来换分配器」时静默漂移。
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { self.alloc(layout) };
        if !p.is_null() {
            // SAFETY: p 指向刚分配的 layout.size() 字节。
            unsafe { core::ptr::write_bytes(p, 0, layout.size()) };
        }
        p
    }

    // 默认 realloc（alloc + copy）足够：bump 无原地扩展。
}

/// 常量钉板：堆对齐 ≥ 分配器最小对齐。
const _: () = assert!(core::mem::align_of::<Heap>() >= HEAP_ALIGN);
