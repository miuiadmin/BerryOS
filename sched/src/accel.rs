//! K4 刀 3：加速器 util 与驱动接缝——NPU/GPU/DSP/ISP 的"现在多忙"以及 job completion。
//!
//! 调度器视角是一张 [`AccelTable`]（balface 纯值）+ `TypedSpinLock`；驱动视角是
//! [`AcceleratorDriver`] / [`AccelDriverErased`] fn-table（submit/cancel/util）以及 16 槽
//! [`AccelCompletion`] ring。驱动/模拟器经 [`upsert_util`] 登记 util；完成 IRQ/工作线程经
//! [`publish_completion`] 投递事件；任务上下文经 [`poll_completion`] / [`poll_completions`] 取出。
//! 调度器不拥有 job，也不在 IRQ 中直接碰 waiter。
//!
//! **消费点**（刀 3c）：加速器 util 不是 CPU 的属性，不进 `place()` 的核选择——它进
//! ① `HardwareCaps.gpu_kind` 的运行期修正（tierface 刀）② Compute 任务的"本地跑 vs 卸载到
//! 加速器"决策（推理框架读 `max_util` 决定）。
//!
//! 锁纪律：`TypedSpinLock` 是纯 ticket 自旋**不关 IRQ**——`upsert_util`/`publish_completion` 会在
//! 驱动完成回调（IRQ 上下文）调，读面在任务上下文（IRQ 开）调：被打断的线程持锁 + IRQ 里再拿
//! 同锁 = 死锁。所有入口走 `with_irq_off` / `with_completion_irq_off`（`hal::irq_save/disable/restore`
//! ——`tier::control` 同律）：单核下 IRQ 关就够，多核下锁负责跨核互斥。

use berry_balface::{AccelTable, ACCEL_SLOTS};
use crate::spin::TypedSpinLock;
use core::sync::atomic::{AtomicPtr, Ordering};

pub use berry_balface::{
    ACCEL_BUSY_Q12, ACCEL_KIND_DSP, ACCEL_KIND_GPU, ACCEL_KIND_ISP, ACCEL_KIND_NONE, ACCEL_KIND_NPU,
    ACCEL_RELAXED_Q12, CPU_RELAXED_Q12, Offload,
};

static ACCEL: TypedSpinLock<AccelTable> = TypedSpinLock::new(AccelTable::EMPTY);

pub const ACCEL_COMPLETION_SLOTS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AccelCompletion {
    pub job: u64,
    pub status: i32,
}

struct CompletionRing {
    buf: [Option<AccelCompletion>; ACCEL_COMPLETION_SLOTS],
    head: usize,
    tail: usize,
    len: usize,
}

impl CompletionRing {
    const EMPTY: Self = Self {
        buf: [None; ACCEL_COMPLETION_SLOTS],
        head: 0,
        tail: 0,
        len: 0,
    };
}

static COMPLETIONS: TypedSpinLock<CompletionRing> = TypedSpinLock::new(CompletionRing::EMPTY);
static COMPLETION_DROPS: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

/// K4 刀 3b：驱动提交/取消/完成回调的最小 ABI。trait 只描述驱动动作；调度器不拥有 job，
/// `done(job, status)` 由驱动在完成 IRQ/工作线程里回调，框架再据 job 唤醒等待任务。
pub trait AcceleratorDriver: Sync {
    fn submit(kind: u8, job: u64, bytes: u32, done: fn(u64, i32)) -> bool;
    fn cancel(kind: u8, job: u64) -> bool;
    fn util(kind: u8) -> u32;
}

#[derive(Clone, Copy)]
pub struct AccelDriverErased {
    pub submit: fn(u8, u64, u32, fn(u64, i32)) -> bool,
    pub cancel: fn(u8, u64) -> bool,
    pub util: fn(u8) -> u32,
}

impl AccelDriverErased {
    pub const fn new<D: AcceleratorDriver>() -> Self {
        Self { submit: D::submit, cancel: D::cancel, util: D::util }
    }
}

static DRIVER: AtomicPtr<AccelDriverErased> = AtomicPtr::new(core::ptr::null_mut());

/// 注册一个静态驱动；只允许首个驱动占槽，`None` 卸载（热拔/测试）。不覆盖在场驱动。
pub fn register_accel_driver(driver: Option<&'static AccelDriverErased>) -> bool {
    let p: *mut AccelDriverErased =
        driver.map_or(core::ptr::null_mut(), |d| d as *const _ as *mut _);
    if p.is_null() {
        DRIVER.store(p, Ordering::Release);
        return true;
    }
    DRIVER.compare_exchange(core::ptr::null_mut(), p, Ordering::AcqRel, Ordering::Acquire).is_ok()
}

pub fn accel_driver_present() -> bool {
    !DRIVER.load(Ordering::Acquire).is_null()
}

/// 提交一个加速 job；驱动自行选择同步完成或异步调用 `done`。
pub fn submit(kind: u8, job: u64, bytes: u32, done: fn(u64, i32)) -> bool {
    let p = DRIVER.load(Ordering::Acquire);
    if p.is_null() { return false; }
    unsafe { ((*p).submit)(kind, job, bytes, done) }
}

pub fn cancel(kind: u8, job: u64) -> bool {
    let p = DRIVER.load(Ordering::Acquire);
    if p.is_null() { return false; }
    unsafe { ((*p).cancel)(kind, job) }
}

pub fn driver_util(kind: u8) -> u32 {
    let p = DRIVER.load(Ordering::Acquire);
    if p.is_null() { return 0; }
    unsafe { ((*p).util)(kind) }
}

#[inline]
fn with_irq_off<R>(f: impl FnOnce(&mut AccelTable) -> R) -> R {
    let saved = hal::irq_save();
    hal::disable_irq();
    let r = f(&mut ACCEL.lock());
    hal::irq_restore(saved);
    r
}

#[inline]
fn with_completion_irq_off<R>(f: impl FnOnce(&mut CompletionRing) -> R) -> R {
    let saved = hal::irq_save();
    hal::disable_irq();
    let r = f(&mut COMPLETIONS.lock());
    hal::irq_restore(saved);
    r
}

/// IRQ-safe、有界完成队列。真实驱动的 completion 回调可直接调用；满时返回 false，
/// 由驱动保留 job 并稍后重试，调度器不在 IRQ 中分配内存或唤醒任意任务。
pub fn publish_completion(job: u64, status: i32) -> bool {
    with_completion_irq_off(|r| {
        if r.len == ACCEL_COMPLETION_SLOTS {
            COMPLETION_DROPS.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        r.buf[r.tail] = Some(AccelCompletion { job, status });
        r.tail = (r.tail + 1) % ACCEL_COMPLETION_SLOTS;
        r.len += 1;
        true
    })
}

/// 完成队列因满而拒收的累计次数（诊断/遥测）；不会清除 job，驱动应据 false 重试。
pub fn completion_drops() -> u64 {
    COMPLETION_DROPS.load(Ordering::Acquire)
}

/// 任务上下文批量取完成事件；返回实际取出的数量。`out` 为空时只返回 0。
pub fn poll_completions(out: &mut [AccelCompletion]) -> usize {
    with_completion_irq_off(|r| {
        let mut n = 0;
        while n < out.len() && r.len != 0 {
            out[n] = r.buf[r.head].take().unwrap();
            r.head = (r.head + 1) % ACCEL_COMPLETION_SLOTS;
            r.len -= 1;
            n += 1;
        }
        n
    })
}

/// 按 job 取一个完成事件，保留其它 job 的 FIFO 顺序；适合 waiter 在不消费别人的 completion
/// 时做定向收口。ring 只有 16 槽，线性扫描成本固定且不触发分配。
pub fn poll_completion(job: u64) -> Option<AccelCompletion> {
    with_completion_irq_off(|r| {
        let mut found = None;
        for i in 0..r.len {
            let idx = (r.head + i) % ACCEL_COMPLETION_SLOTS;
            if r.buf[idx].is_some_and(|e| e.job == job) {
                found = Some((i, idx));
                break;
            }
        }
        let (offset, idx) = found?;
        let result = r.buf[idx].take();
        for i in offset..r.len.saturating_sub(1) {
            let dst = (r.head + i) % ACCEL_COMPLETION_SLOTS;
            let src = (r.head + i + 1) % ACCEL_COMPLETION_SLOTS;
            r.buf[dst] = r.buf[src].take();
        }
        r.tail = (r.tail + ACCEL_COMPLETION_SLOTS - 1) % ACCEL_COMPLETION_SLOTS;
        r.buf[r.tail] = None;
        r.len -= 1;
        result
    })
}

/// 登记/更新一槽加速器 util（q12：0..=4096）。kind=NONE / util 超界 / 满表 → false。
/// IRQ 上下文可调（completion 回调）。
pub fn upsert_util(kind: u8, util_q12: u32) -> bool {
    with_irq_off(|t| t.upsert(kind, util_q12))
}

/// 最忙加速器的 util（q12）——"最忙的那块"，不被空闲稀释。
pub fn max_util() -> u32 {
    with_irq_off(|t| t.max_util())
}

/// 某 kind 的 util（不存在 → 0）。
pub fn kind_util(kind: u8) -> u32 {
    with_irq_off(|t| t.util_of(kind))
}

/// 登记槽数（诊断）。
pub fn slots() -> usize {
    with_irq_off(|t| t.n)
}

/// K4 刀 3c：当前"本地跑 vs 卸载"建议——`offload_decision(total_util_q12, max_util, slots > 0)`。
/// 推理框架在 `sched_phase(Compute)` 前调一次；`Offload` 则提交到加速器并把任务转 IoBound
/// 等完成；`Contended` 默认本地（框架可按自己的优先级翻）。
pub fn suggest_offload() -> berry_balface::Offload {
    let cpu = crate::band::total_util_q12().min(4096) as u32;
    let (m, n) = with_irq_off(|t| (t.max_util(), t.n));
    berry_balface::offload_decision(cpu, m, n > 0)
}

/// 遥测快照（`pm_sample_v3` 用）——一次锁读 `(max_util, n)`。
pub fn snapshot_telemetry() -> (u32, usize) {
    with_irq_off(|t| (t.max_util(), t.n))
}

/// 清表（ktest/热拔）。
pub fn reset() {
    with_irq_off(|t| *t = AccelTable::EMPTY);
    with_completion_irq_off(|r| *r = CompletionRing::EMPTY);
    COMPLETION_DROPS.store(0, Ordering::Release);
}

const _: () = assert!(ACCEL_SLOTS <= 8, "加速器槽上限——表嵌在锁里，保持单缓存行量级");
