//! malloc 族 —— 静态 `.bss` 堆 + first-fit 空闲链 + 按需动态 VMAR 扩堆
//!（`dynamic-heap-off` feature 把动态帽钳 0——watch-small 形态）。
//!
//! v1 口径（附录 A + T-1）：
//! - 堆 = 链接进 `.bss` 的静态数组（1MiB 缺省 / `heap-4m` 4MiB），
//!   静态耗尽后可按 `DYNAMIC_HEAP_MAX` 帽向内核申请 RW VMAR 块；
//! - first-fit + 地址序插入 + 相邻合并（无合并的碎片化在 Vec 增长模式下
//!   几轮就散架）；
//! - **多线程根基（T-1）**：全路径 futex 锁（`futex::mutex_lock`——CAS
//!   快路径无竞争零开销，慢路径真睡不烧片）；持锁者只做纯内存操作
//!   （inner_malloc/free_insert 不入内核），锁序无死锁面。堆 256KiB→1MiB
//!   （du/sort 3 线程 + std 线程栈外元数据（栈本体走 VMO））。
//!
//! 块布局：`[Block 头 16B | payload]`，`size` 记 payload 字节数。

use core::ptr;
use core::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use berry_sys::{
    berry_handle_close, berry_vmar_map, berry_vmo_commit, berry_vmo_create, RIGHT_READ,
    RIGHT_WRITE,
};

use crate::{c_int, c_void, size_t};

pub const HEAP_SIZE: usize = if cfg!(feature = "heap-4m") {
    // 波3-件⑦验收债：launcher 图标常驻（PX_CAP 879KiB）+ UiMain 87KiB
    // 挤爆 1MiB——重消费面提档 4MiB（feature 分档法，默认不动）。
    4 * 1024 * 1024
} else {
    1024 * 1024
};

/// 动态 VMAR 堆增长单次最小粒度（256 KiB）与单进程增长上限（32 MiB，防失控耗尽系统帧）。
const VMAR_CHUNK_MIN: usize = 256 * 1024;
const DYNAMIC_HEAP_MAX: usize = if cfg!(feature = "dynamic-heap-off") {
    0
} else {
    32 * 1024 * 1024
};
static DYNAMIC_BYTES: AtomicUsize = AtomicUsize::new(0);
static HEAP_USED: AtomicUsize = AtomicUsize::new(0);
static HEAP_PEAK: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn note_alloc(bytes: usize) {
    let used = HEAP_USED.fetch_add(bytes, Ordering::Relaxed) + bytes;
    let mut peak = HEAP_PEAK.load(Ordering::Relaxed);
    while used > peak {
        match HEAP_PEAK.compare_exchange_weak(peak, used, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(current) => peak = current,
        }
    }
}

/// 堆互斥（futex 化：0 = 空、1 = 持有）。**不可重入**——持锁路径只走
/// inner_* 私函数，public 面（malloc/free/…）不得嵌套互调。
static HEAP_LOCK: AtomicU32 = AtomicU32::new(0);

#[repr(align(16))]
struct Heap {
    _data: [u8; HEAP_SIZE],
}

static mut HEAP: Heap = Heap { _data: [0; HEAP_SIZE] };

#[repr(C)]
struct Block {
    size: usize,          // payload 字节数（不含头）
    next: *mut Block,     // 空闲链 next（分配态块复用为 0）
}

static mut FREE_HEAD: *mut Block = ptr::null_mut();

#[inline]
unsafe fn block_payload(b: *mut Block) -> *mut u8 {
    unsafe { b.add(1) as *mut u8 }
}

#[inline]
unsafe fn block_end(b: *mut Block) -> usize {
    unsafe { b as usize + core::mem::size_of::<Block>() + (*b).size }
}

/// 惰性初始化：整堆一枚大空闲块。
unsafe fn heap_init() {
    unsafe {
        let base = ptr::addr_of_mut!(HEAP) as *mut Block;
        (*base).size = HEAP_SIZE - core::mem::size_of::<Block>();
        (*base).next = ptr::null_mut();
        FREE_HEAD = base;
    }
}

/// 地址序插回 + 与前后相邻块合并（hole 合并是 first-fit 的命门）。
unsafe fn free_insert(b: *mut Block) {
    unsafe {
        let mut prev: *mut Block = ptr::null_mut();
        let mut cur = FREE_HEAD;
        while !cur.is_null() && (cur as usize) < b as usize {
            prev = cur;
            cur = (*cur).next;
        }
        // 合并后邻：b 尾 == cur 头
        if !cur.is_null() && block_end(b) == cur as usize {
            (*b).size += core::mem::size_of::<Block>() + (*cur).size;
            (*b).next = (*cur).next;
        } else {
            (*b).next = cur;
        }
        // 合并前邻：prev 尾 == b 头
        if !prev.is_null() && block_end(prev) == b as usize {
            (*prev).size += core::mem::size_of::<Block>() + (*b).size;
            (*prev).next = (*b).next;
        } else if prev.is_null() {
            FREE_HEAD = b;
        } else {
            (*prev).next = b;
        }
    }
}

unsafe fn inner_malloc(n: usize) -> *mut u8 {
    unsafe {
        if FREE_HEAD.is_null() {
            heap_init();
        }
        let need = (n + 15) & !15;
        let mut prev: *mut Block = ptr::null_mut();
        let mut cur = FREE_HEAD;
        while !cur.is_null() {
            let min_split = need + core::mem::size_of::<Block>() + 32; // 分裂残块 ≥ 头+32B 才值得
            if (*cur).size >= need {
                if (*cur).size >= min_split {
                    // 分裂：残块留在链上，前半分配
                    let rest = (block_payload(cur) as *mut Block).add(need / core::mem::size_of::<Block>());
                    (*rest).size = (*cur).size - need - core::mem::size_of::<Block>();
                    (*rest).next = (*cur).next;
                    if prev.is_null() {
                        FREE_HEAD = rest;
                    } else {
                        (*prev).next = rest;
                    }
                    (*cur).size = need;
                } else {
                    // 整块吃下（内部碎片记账在 size 里，free 原样归还）
                    if prev.is_null() {
                        FREE_HEAD = (*cur).next;
                    } else {
                        (*prev).next = (*cur).next;
                    }
                }
                (*cur).next = ptr::null_mut();
                return block_payload(cur);
            }
            prev = cur;
            cur = (*cur).next;
        }
        // 静态 .bss 堆耗尽时按需向内核申请严格 W^X（RW-only）的动态 VMAR 堆块。
        if grow_vmar_heap(need) {
            return inner_malloc_no_grow(need);
        }
        ptr::null_mut()
    }
}

/// 仅扫描既有空闲链表（不递归扩堆）。
unsafe fn inner_malloc_no_grow(need: usize) -> *mut u8 {
    unsafe {
        let mut prev: *mut Block = ptr::null_mut();
        let mut cur = FREE_HEAD;
        while !cur.is_null() {
            let min_split = need + core::mem::size_of::<Block>() + 32;
            if (*cur).size >= need {
                if (*cur).size >= min_split {
                    let rest = (block_payload(cur) as *mut Block).add(need / core::mem::size_of::<Block>());
                    (*rest).size = (*cur).size - need - core::mem::size_of::<Block>();
                    (*rest).next = (*cur).next;
                    if prev.is_null() {
                        FREE_HEAD = rest;
                    } else {
                        (*prev).next = rest;
                    }
                    (*cur).size = need;
                } else if prev.is_null() {
                    FREE_HEAD = (*cur).next;
                } else {
                    (*prev).next = (*cur).next;
                }
                (*cur).next = ptr::null_mut();
                return block_payload(cur);
            }
            prev = cur;
            cur = (*cur).next;
        }
        ptr::null_mut()
    }
}

/// 通过 `vmo_create` + `vmo_commit` + `vmar_map(RW)` 扩展动态堆块并插回空闲链。
/// `free_insert` 仅在 `block_end(prev) == b` 时合并，物理/虚拟不连续的扩展块不会误合并。
unsafe fn grow_vmar_heap(need: usize) -> bool {
    let hv = crate::io::self_vmar_h();
    if hv == 0 {
        return false;
    }
    let min_bytes = match need.checked_add(core::mem::size_of::<Block>()) {
        Some(v) => v,
        None => return false,
    };
    let aligned = (min_bytes + 4095) & !4095;
    let chunk = aligned.max(VMAR_CHUNK_MIN);
    let cur_dyn = DYNAMIC_BYTES.load(Ordering::Relaxed);
    if cur_dyn.saturating_add(chunk) > DYNAMIC_HEAP_MAX {
        return false;
    }
    let mut vmo: berry_sys::Handle = 0;
    if berry_vmo_create(chunk as u64, 0, &mut vmo) != 0 || vmo == 0 {
        return false;
    }
    if berry_vmo_commit(vmo, 0, chunk as u64) != 0 {
        let _ = berry_handle_close(vmo);
        return false;
    }
    let mut va: usize = 0;
    let mapped = berry_vmar_map(hv, 0, vmo, 0, &mut va, chunk, RIGHT_READ | RIGHT_WRITE);
    let _ = berry_handle_close(vmo);
    if mapped != 0 || va == 0 {
        return false;
    }
    DYNAMIC_BYTES.fetch_add(chunk, Ordering::Relaxed);
    unsafe {
        let blk = va as *mut Block;
        (*blk).size = chunk - core::mem::size_of::<Block>();
        (*blk).next = ptr::null_mut();
        free_insert(blk);
    }
    true
}

#[no_mangle]
pub extern "C" fn malloc(n: size_t) -> *mut c_void {
    crate::futex::mutex_lock(&HEAP_LOCK);
    let p = unsafe { inner_malloc(if n == 0 { 1 } else { n }) };
    if !p.is_null() {
        let size = unsafe { (*(p as *mut Block).sub(1)).size };
        note_alloc(size);
    }
    crate::futex::mutex_unlock(&HEAP_LOCK);
    if p.is_null() {
        crate::set_errno(crate::ENOMEM);
        return ptr::null_mut();
    }
    p as *mut c_void
}

#[no_mangle]
pub extern "C" fn free(p: *mut c_void) {
    if p.is_null() {
        return;
    }
    crate::futex::mutex_lock(&HEAP_LOCK);
    unsafe {
        let b = (p as *mut Block).sub(1);
        HEAP_USED.fetch_sub((*b).size, Ordering::Relaxed);
        free_insert(b);
    }
    crate::futex::mutex_unlock(&HEAP_LOCK);
}

#[no_mangle]
pub extern "C" fn realloc(p: *mut c_void, n: size_t) -> *mut c_void {
    if p.is_null() {
        return malloc(n);
    }
    if n == 0 {
        free(p);
        return ptr::null_mut();
    }
    // 单锁包整操作（拷贝 + 旧块归还原子化；锁不可重入——内部走
    // inner_malloc/free_insert，不经 public 面）。
    crate::futex::mutex_lock(&HEAP_LOCK);
    unsafe {
        let old = (*(p as *mut Block).sub(1)).size;
        let newp = inner_malloc(n);
        if newp.is_null() {
            crate::futex::mutex_unlock(&HEAP_LOCK);
            crate::set_errno(crate::ENOMEM);
            return ptr::null_mut();
        }
        let new_size = (*(newp as *mut Block).sub(1)).size;
        note_alloc(new_size);
        let copy = if old < n { old } else { n };
        crate::strmem::memcpy_volatile(newp, p as *const u8, copy);
        let old_hdr = (p as *mut Block).sub(1);
        HEAP_USED.fetch_sub((*old_hdr).size, Ordering::Relaxed);
        free_insert(old_hdr);
        crate::futex::mutex_unlock(&HEAP_LOCK);
        newp as *mut c_void
    }
}

#[no_mangle]
pub extern "C" fn calloc(n: size_t, sz: size_t) -> *mut c_void {
    let bytes = match n.checked_mul(sz) {
        Some(b) if b <= HEAP_SIZE + DYNAMIC_HEAP_MAX => b,
        _ => {
            crate::set_errno(crate::ENOMEM);
            return ptr::null_mut();
        }
    };
    let p = malloc(bytes);
    if !p.is_null() {
        unsafe { crate::strmem::memset_volatile(p as *mut u8, 0, bytes) };
    }
    p
}

#[no_mangle]
pub extern "C" fn posix_memalign(out: *mut *mut c_void, align: size_t, n: size_t) -> c_int {
    if align == 0 || (align & (align - 1)) != 0 {
        return crate::EINVAL;
    }
    if align <= 16 {
        unsafe { *out = malloc(n) };
        return if unsafe { *out }.is_null() { crate::ENOMEM } else { 0 };
    }
    // 超对齐：过量分配 + 对齐落位；前缀 [原块, 对齐点) 永久泄漏（罕见路径，
    // memalign 语义可接受——free 走对齐点上的假头，size 记到原块尾）。
    crate::futex::mutex_lock(&HEAP_LOCK);
    unsafe {
        let base = inner_malloc(n + align + core::mem::size_of::<Block>());
        if base.is_null() {
            crate::futex::mutex_unlock(&HEAP_LOCK);
            *out = ptr::null_mut();
            return crate::ENOMEM;
        }
        let orig_hdr = (base as *mut Block).sub(1);
        let end = block_end(orig_hdr);
        let p = (base as usize + align - 1) & !(align - 1);
        let hdr = (p as *mut Block).sub(1);
        (*hdr).size = end - p - core::mem::size_of::<Block>();
        (*hdr).next = ptr::null_mut();
        note_alloc((*hdr).size);
        *out = p as *mut c_void;
    }
    crate::futex::mutex_unlock(&HEAP_LOCK);
    0
}

/// 堆历史峰值（payload + 块内部足迹）。
pub fn heap_peak_bytes() -> usize {
    HEAP_PEAK.load(Ordering::Relaxed)
}

/// 动态 VMAR 已提交字节（watch-small 应恒为 0）。
pub fn dynamic_heap_bytes() -> usize {
    DYNAMIC_BYTES.load(Ordering::Relaxed)
}

/// 堆余量（调试/`STD ok` 自检面可读；锁保链走查不被并发分配撕裂）。
pub fn heap_free_bytes() -> usize {
    crate::futex::mutex_lock(&HEAP_LOCK);
    unsafe {
        if FREE_HEAD.is_null() {
            crate::futex::mutex_unlock(&HEAP_LOCK);
            return HEAP_SIZE - core::mem::size_of::<Block>();
        }
        let mut cur = FREE_HEAD;
        let mut sum = 0usize;
        while !cur.is_null() {
            sum += (*cur).size;
            cur = (*cur).next;
        }
        crate::futex::mutex_unlock(&HEAP_LOCK);
        sum
    }
}

/// 堆占用字节数（T-1：只读导出——pthread 自检/容量观测面）。
pub fn used() -> usize {
    let total = HEAP_SIZE + DYNAMIC_BYTES.load(Ordering::Relaxed);
    total.saturating_sub(heap_free_bytes())
}
