//! 开机事件环（开机双模式契约 2026-11-30 §6）——内核里程碑与用户态投递的
//! 真值源：静态环 256 条 `BootRec`（一页内），读口 `0x84 telemetry_open`
//! op=6，写口 [`post`]（内核）与 `boot_event(0, id, arg)` 系统调用（持角色的
//! 用户态服务）。
//!
//! 写法同 klog 环：`fetch_add` 分槽 + 普通 store，任何上下文可写（boot 单线程
//! 窗、任务态 SVC、IRQ）、不取打印锁。每槽两字：`t_ns` 先落、`id_arg`（低 32
//! 位 id、高 32 位 arg）Release 后落——读者 Acquire 读 `id_arg` 见非零即整条
//! 落定（id 恒 ≥ 1，零 = 槽未写），不会读到半条。全原子静态、无 `static mut`
//! （writable-globals 门禁零新增）。号不在词表里的记录丢弃并计数
//! （[`dropped`]）。`t_ns` 取 `ticks_to_ns(cntvct())`（零频靴按 0）。
//!
//! 装载器五条按契约锚式**转录**：第 i 条时间 = t(KERNEL_ENTRY) −
//! (loader_ms[4] − loader_ms[i]) 毫秒；`loader_ms` 全零（读不到频率、`-kernel`
//! 直靴的老交接帧）五条与 KERNEL_ENTRY 同刻。它们在环里的位次在 KERNEL_ENTRY
//! 之后（时间却更早），**投递次序取时刻升序**（[`loader_records`]）：装载器的
//! 实际取样序是 DISPLAY、KERNEL、INITRD、FRAME0、LOAD——第 0 帧在两个文件读完
//! 后才画，`loader_ms` 在词表序上是倒挂的（实测 0、75、14、73、78）；消费方的
//! 整形者按到达序推段指针，倒着喂会让段时间曲线的起点来回跳。时戳并钳成单调
//! 不减、不晚于 KERNEL_ENTRY。
//!
//! 零串口输出；零分配；ktest 经 [`ktest_save`]/[`ktest_restore`] 隔离污染。

use berry_telface::{BootRec, BOOT_EV_REC, BOOT_EV_RING, STAGE_LOADER_ALL};
use core::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// 单槽 16B（`#[repr(C)]`，与 `BootRec` 同宽）。原子字无 Clone/Copy——静态初始化
/// 走 `[const { … }; N]`。
#[repr(C)]
struct Slot {
    /// 发布字：低 32 位 id、高 32 位 arg（Release 写 / Acquire 读；0 = 未写）。
    id_arg: AtomicU64,
    /// 时戳纳秒（先于发布字落笔）。
    t_ns: AtomicU64,
}

const fn slot_zero() -> Slot {
    Slot { id_arg: AtomicU64::new(0), t_ns: AtomicU64::new(0) }
}

/// 环本体（一页内：256 × 16 = 4096 字节）。
static RING: [Slot; BOOT_EV_RING] = [const { slot_zero() }; BOOT_EV_RING];
/// 累计写入条数（单调；槽位 = pos % RING）。
static POS: AtomicU32 = AtomicU32::new(0);
/// 号不在词表里被丢弃的条数。
static DROPPED: AtomicU32 = AtomicU32::new(0);
/// 最近一条**有千分率值**的内核侧阶段号（装载器加内核纪元；fbinfo 第 11 域
/// 的「当前阶段」与「内核纪元末真值」据此取）。
static LAST_STAGE: AtomicU32 = AtomicU32::new(0);

const _: () = {
    assert!(core::mem::size_of::<Slot>() == BOOT_EV_REC);
    assert!(core::mem::size_of::<[Slot; BOOT_EV_RING]>() == 4096);
    assert!(core::mem::offset_of!(Slot, id_arg) == 0);
    assert!(core::mem::offset_of!(Slot, t_ns) == 8);
};

/// 当前时刻纳秒（`ticks_to_ns(cntvct())`；取频为零的探针靴按 0——`ns_slow_path`
/// 对零频是除零 panic，boot 期无 panic 纪律）。`rust_main` 入口取一次作
/// KERNEL_ENTRY 的时戳与装载器转录的锚。
pub fn now_ns() -> u64 {
    if berry_hal_aarch64::timer::cntfrq() == 0 {
        return 0;
    }
    berry_hal_aarch64::timer::ticks_to_ns(berry_hal_aarch64::timer::cntvct())
}

/// 写一条（任何上下文；号不在词表里丢弃并计数）。
pub fn post(id: u32, arg: u32) {
    post_at(id, arg, now_ns());
}

/// 写一条、时戳由调用方给（装载器转录用）。
pub fn post_at(id: u32, arg: u32, t_ns: u64) {
    if !berry_telface::stage_known(id) {
        DROPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let i = POS.fetch_add(1, Ordering::Release);
    let s = &RING[(i % BOOT_EV_RING as u32) as usize];
    s.t_ns.store(t_ns, Ordering::Relaxed);
    s.id_arg.store(id as u64 | (arg as u64) << 32, Ordering::Release);
    if berry_telface::stage_end_permille(id).is_some() {
        LAST_STAGE.store(id, Ordering::Relaxed);
    }
}

/// 装载器五条的（阶段号、时戳）对，按时刻升序（同刻按词表序）；时戳钳成单调不减且
/// 不晚于 `entry_t_ns`。纯函数（无环、无分配）：[`transcribe_loader`] 与 ktest 同吃。
pub fn loader_records(loader_ms: &[u32; 6], entry_t_ns: u64) -> [(u32, u64); STAGE_LOADER_ALL.len()] {
    let all_zero = loader_ms.iter().all(|&m| m == 0);
    let mut out = [(0u32, 0u64); STAGE_LOADER_ALL.len()];
    for (i, &id) in STAGE_LOADER_ALL.iter().enumerate() {
        let t = if all_zero {
            entry_t_ns
        } else {
            let back_ms = loader_ms[4].saturating_sub(loader_ms[i]);
            entry_t_ns.saturating_sub(back_ms as u64 * 1_000_000)
        };
        out[i] = (id, t.min(entry_t_ns));
    }
    // 五项插入排序：键（时刻, 阶段号）。
    for i in 1..out.len() {
        let mut j = i;
        while j > 0 && (out[j].1, out[j].0) < (out[j - 1].1, out[j - 1].0) {
            out.swap(j, j - 1);
            j -= 1;
        }
    }
    // 单调不减：取样换算取整后相邻两项可能倒挂不到一毫秒。
    let mut last = 0u64;
    for r in out.iter_mut() {
        if r.1 < last {
            r.1 = last;
        }
        last = r.1;
    }
    out
}

/// 装载器五条转录（契约 §6.1 规则）：`entry_t_ns` = KERNEL_ENTRY 记录的时戳；
/// 次序与时戳取 [`loader_records`]。
pub fn transcribe_loader(loader_ms: &[u32; 6], entry_t_ns: u64) {
    for &(id, t) in loader_records(loader_ms, entry_t_ns).iter() {
        post_at(id, 0, t);
    }
}

/// 累计写入条数（读口快照用）。
#[inline]
pub fn pos() -> usize {
    POS.load(Ordering::Acquire) as usize
}

/// 被丢弃的域外号条数。
#[inline]
pub fn dropped() -> u32 {
    DROPPED.load(Ordering::Relaxed)
}

/// fbinfo 第 11 域的数据：`(内核纪元末真值千分率, 当前阶段号)`——按缺省跨度表
/// （`berry_telface::stage_end_permille`）取最近一条内核侧阶段的段末值。
pub fn kernel_truth() -> (u16, u8) {
    let id = LAST_STAGE.load(Ordering::Relaxed);
    (berry_telface::stage_end_permille(id).unwrap_or(0), id as u8)
}

/// 把环里 `[start, start + n)` 条编进 `out`（每条 16B，`BootRec` LE 编码），
/// 返回实编条数。`start + n ≤ pos()` 由调用方保证（op=6 臂按快照取区间）。
/// Acquire 读发布字；读到零（写者已分槽未发布）就停在这一槽，返回此前的条数，
/// 调用方的游标只前进到这里——下一拍再读这一槽。
pub fn encode_range(start: usize, n: usize, out: &mut [u8]) -> usize {
    let mut raw = [0u8; BOOT_EV_REC];
    let mut done = 0usize;
    for k in 0..n {
        let s = &RING[(start + k) % BOOT_EV_RING];
        let ia = s.id_arg.load(Ordering::Acquire);
        if ia == 0 {
            // 已分槽未发布（写者在 fetch_add 与 id_arg.store 之间）：到此为止，游标不越过
            // 这一槽——越过的话落下来的真记录这个读者永远读不到。下一拍再读。
            break;
        }
        let t = s.t_ns.load(Ordering::Relaxed);
        let rec = BootRec { id: ia as u32, arg: (ia >> 32) as u32, t_ns: t };
        berry_telface::boot_rec_write(&rec, &mut raw);
        let o = k * BOOT_EV_REC;
        if o + BOOT_EV_REC > out.len() {
            break;
        }
        out[o..o + BOOT_EV_REC].copy_from_slice(&raw);
        done += 1;
    }
    done
}

/// ktest 污染隔离快照（计数器三元 + 整环 4KiB，按槽位序）。
pub struct KtestSnap {
    pos: u32,
    dropped: u32,
    last_stage: u32,
    ring: [u8; BOOT_EV_RING * BOOT_EV_REC],
}

/// 存快照（逐槽读发布字与时间戳，按槽位序落 4KiB）。
pub fn ktest_save() -> KtestSnap {
    let mut ring = [0u8; BOOT_EV_RING * BOOT_EV_REC];
    for k in 0..BOOT_EV_RING {
        let ia = RING[k].id_arg.load(Ordering::Acquire);
        let t = RING[k].t_ns.load(Ordering::Relaxed);
        let rec = BootRec { id: ia as u32, arg: (ia >> 32) as u32, t_ns: t };
        let o = k * BOOT_EV_REC;
        let mut raw = [0u8; BOOT_EV_REC];
        berry_telface::boot_rec_write(&rec, &mut raw);
        ring[o..o + BOOT_EV_REC].copy_from_slice(&raw);
    }
    KtestSnap {
        pos: POS.load(Ordering::Acquire),
        dropped: DROPPED.load(Ordering::Relaxed),
        last_stage: LAST_STAGE.load(Ordering::Relaxed),
        ring,
    }
}

/// 还快照（整环逐槽回写 + 计数器三元）。
pub fn ktest_restore(s: &KtestSnap) {
    for k in 0..BOOT_EV_RING {
        let rec = berry_telface::boot_rec_read(s.ring[k * BOOT_EV_REC..(k + 1) * BOOT_EV_REC].try_into().unwrap());
        RING[k].t_ns.store(rec.t_ns, Ordering::Relaxed);
        RING[k].id_arg.store(rec.id as u64 | (rec.arg as u64) << 32, Ordering::Relaxed);
    }
    POS.store(s.pos, Ordering::Release);
    DROPPED.store(s.dropped, Ordering::Relaxed);
    LAST_STAGE.store(s.last_stage, Ordering::Relaxed);
}
