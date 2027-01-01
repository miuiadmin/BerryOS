//! 调度遥测环（3-4c；`可观测性设计.md` per-CPU 无锁环 + `AI调度设计.md` §4
//! 第一级观测量 / §9「v1 埋遥测 instrumentation」）。
//!
//! v1 形态 = **静态预储环形缓冲**（无堆、无锁）：写入点经 `berry_sched` 切换
//! 钩子（[`set_switch_hook`] 注册的 [`on_switch`]），三个切换位（yield/抢占/
//! exit）→ 写入路径**零分配**（try 化批的「IRQ 热路径零分配」纪律——
//! `heap.rs` 分配上下文纪律不得从这里重开）。
//!
//! 记录量（AI调度 §4 第一级，QEMU 可靠子集）：切换时刻 CNTVCT（相邻差 =
//! prev 运行时长 → 运行时长分布）、任务 id（名字 FNV-1a 稳定哈希）、切换
//! 原因分型、是否切入 idle（→ util）。**唤醒事件已随 4-0 落地**（唤醒环：
//! block→wake 延迟即「唤醒模式」分布数据，经 [`set_wake_hook`] 注册的
//! [`on_wake`]）。**消费路径**：`telemetry_open`(0x84) op 域在役五档——
//! klog 快照首域（berry_telemetry_klog_snapshot——bsh dmesg 消费）＋
//! memstat 定长快照第二档（遥测 v3 首件——[`memstat_snapshot`]，bsh free
//! 消费）＋环历史快照第三档（op=2 双族一体——per-CPU 切换环＋唤醒环四段
//! 导出，本文件 [`ring_snap_into`]/[`wake_ring_snap_into`]，berryctl trace
//! 消费）＋WakeSrc 槽表纯镜像第四档（op=3 槽表读口刀——40B 轻头＋
//! 128×64B 平数据全表，本文件 [`wsrc_table_snap_into`]，berryctl powertop
//! 消费）＋全体在役任务快照第五档（op=4 ProcStat——本文件
//! [`procstat_snap_into`]，berryctl ps --json 与 bsh ps 消费）；后续波次
//! 自 op=5 起按落地序取号（trace 服务/AI 策略服务）；
//! v1 读点 = watchdog 存活性断言（环在涨、vct 单调、延迟非负）。
//!
//! **S-3c B12/B13：per-CPU 双环 + seqlock（拆 KERN_LOCK 前置件）**。写方限
//! 本核（设计原案「per-CPU 环 + 写方限本核」兑现）：切换/唤醒钩子跑在发生
//! 切换/唤醒的核上，只写自己的环——写-写天然无竞态；跨核读者（watchdog/
//! BENCH 采集跑在任一核）经 **seqlock**（版本号奇偶 + Release/Acquire 对）
//! 取一致快照。KL 纪元（S-3b 前）写点仍全程 KL 窗内串行，seqlock 是零成本
//! 冗余；c-2 拆锁后它就是唯一保护。直方图五计数器原子化（fetch_add/
//! fetch_min/fetch_max——单核直写形态退役），写序 = 桶/极值在前、N 的
//! Release 递增**最后**，读者 N 的 Acquire 读**最先**——「桶和 ≥ n」与
//! 「n>0 ⇒ min≠哨兵」两条形状断言在无锁窗下仍立（读序纪律见 [`wake_hist`]）。
//!
//! **Wave 2BP：per-CPU 环全域 16 核**。内部 `NCPUS` 升 16（0..15 全槽；
//! 2026-12-10 起再升 `PERCPU_SLOTS`，见下段），
//! V1 op=2 ABI 冻结仍只导出前 2 环（旧消费方恒收 v1 前缀）；全域读口走
//! 新 op=7（V2——布局同形、`version=2`、`ring_cpus=16`，32 段：2 族 ×
//! 16 CPU）。
//!
//! **2026-12-10 全槽化（读侧跟上 `PERCPU_SLOTS = 32`）**。环槽数 `NCPUS`
//! 取 `berry_sched::PERCPU_SLOTS` 单源（原先另钉 16——16..31 号核经 `.min()`
//! 共写 15 号环，单写者环被多写会丢计数）。读侧不再只看 0、1 号环：
//! `total()` / `span()` / `wake_total()` / `wake_span()` 对全部槽求和，
//! `last()` / `wake_last()` 按 N 环归并（`berry_telface::ringmerge`——按写
//! 序号跟链，流数实参化）；`check` / `wake_check` / `wake_reason_mask` 改
//! 单遍走查（严格形——输出是全局真序的子序列，写方并发追加下不假红）。
//! G1.5「遥测环未跟上（total < switches_tt）」自此有全槽分子。导出面不动：
//! op=2 仍 2 环、op=7 仍 16 环（V2 ABI 冻结——16..31 号环只写不导，全域
//! 导出须另开 op 值）。热计数分片（`TEL_SHARD_CPUS`）与域计费槽
//! （`BILLING_CPUS`）同批取同一单源（16..31 号核原先折到 15 号槽，多核
//! 共写一槽）。
//!
//! **刀1（PM-17 §5）：per-source 唤醒记账**（[`WAKE_SRC_TABLE`]——归因 =
//! hal 语境 cell，见 `berry_hal_aarch64::wake`）。**不随 trace_off 关**
//! （计数器族先例——观测计数 ≠ 环记录面，双跑只切后者）；环条目随之带
//! `source` 字段（`WakeRec`），G1.5 出守恒/双路径/冻结断言 + `WAKESRC`
//! 单行。

use berry_hal_aarch64::smp::cpu_id;
use berry_hal_aarch64::wake_gen::{
    WAKE_SRC_NONE, WAKE_SRC_POWER_KEY, WAKE_SRC_SGI_RESCHED, WAKE_SRC_SGI_TLB, WAKE_SRC_UNKNOWN,
};
use berry_sched::{SwitchKind, Task, TaskState, WakeReason};
use berry_telface::{HIST_BUCKETS, MemstatRec};
use core::sync::atomic::{fence, AtomicBool, AtomicU16, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// 环容量（静态预储——boot 后永不增长；per-CPU 后总量 = 2 族 × `NCPUS` 环，
/// 32 槽下切换环约 49KB、唤醒环约 65KB，.bss 常驻）。
pub const RING_LEN: usize = 64;

/// per-CPU 环槽数：**单源 = `berry_sched::PERCPU_SLOTS`**（2026-12-10 全槽
/// 化——原先另钉 16，16..31 号核经 `.min()` 共写 15 号环）。V1 op=2 ABI
/// 冻结仍只导出 `RING_SNAP_CPUS_V1` 两环，V2 op=7 导出前
/// `TELEMETRY_RINGS_V2_CPUS` 环（其余槽只写不导）。
const NCPUS: usize = berry_sched::PERCPU_SLOTS;

/// V1 op=2 的导出环数（ABI 冻结——旧消费方按 2 环解段；内部其余槽
/// 只写不导，全域读口走 op=7）。
const RING_SNAP_CPUS_V1: usize = 2;

// M2 cross-const assert：本文件环几何与 berry-telface 快照几何同值钉死
//（V1 ABI 冻结面与 V2 全域面分别对拍——拓扑真化/扩容 = 几何 MAJOR 走
// 新 op 值纪律〔挂账 6〕，双改由本断言强制同批）。
const _: () = assert!(RING_LEN == berry_telface::TELEMETRY_RINGS_V1_RING_LEN);
const _: () = assert!(WAKE_RING_LEN == berry_telface::TELEMETRY_RINGS_V1_RING_LEN);
const _: () = assert!(RING_SNAP_CPUS_V1 == berry_telface::TELEMETRY_RINGS_V1_CPUS);
// V2 导出面是内部槽的前缀：槽数只许多、不许少于导出环数（少于即越界读）。
const _: () = assert!(NCPUS >= berry_telface::TELEMETRY_RINGS_V2_CPUS);

/// 单条切换/唤醒记录形状与唤醒原因常量**单源 = berry-telface**（op=2 环
/// 读口刀迁此——SwitchRec 补显式 `_pad` 尾垫数据域偏移零漂＋24B 断言
/// 〔挂账 1 明文项落点〕、WakeRec 32B 断言随迁、`kind` 域注滚 0..=3 全
/// 四值顺修；host 钉板在 telface）。本文件 re-export 保 crate 内路径
/// 稳定（ktest/user.rs 消费点零改——`WAKE_SRC_SLOTS` re-export 先例），
/// 构造点两处随 `_pad` 改写（数据内容不变）。
pub use berry_telface::{SwitchRec, WakeRec, REASON_SIGNALED, REASON_TIMEOUT};

/// 名字 → 稳定短 id：**单源 = berry-telface（W3-Q10 迁出）**——FNV-1a-32
/// 稳定哈希（offset basis/prime 是日志对照面的契约常量）；本文件 re-export
/// 保 crate 内路径稳定，host 钉板在 telface（已知向量/序判别/稳定性）。
pub use berry_telface::name_id;

/// `kind` 的 u8 编码（与 `SwitchKind` 一一对应；解码归消费方）。
fn kind_code(kind: SwitchKind) -> u8 {
    match kind {
        SwitchKind::Yield => 0,
        SwitchKind::Preempt => 1,
        SwitchKind::Exit => 2,
        SwitchKind::Block => 3,
    }
}

// ---- per-CPU 切换环（B12 / Wave 0 零 `static mut` 原子 seqlock 版）----

#[inline]
fn switch_to_words(r: SwitchRec) -> [u64; 3] {
    let w1 = (r.prev as u64) | ((r.next as u64) << 32);
    let w2 = (r.kind as u64)
        | ((r.idle_next as u64) << 8)
        | ((r._pad[0] as u64) << 16)
        | ((r._pad[1] as u64) << 24)
        | ((r._pad[2] as u64) << 32)
        | ((r._pad[3] as u64) << 40)
        | ((r._pad[4] as u64) << 48)
        | ((r._pad[5] as u64) << 56);
    [r.vct, w1, w2]
}

#[inline]
fn words_to_switch(w: [u64; 3]) -> SwitchRec {
    SwitchRec {
        vct: w[0],
        prev: w[1] as u32,
        next: (w[1] >> 32) as u32,
        kind: w[2] as u8,
        idle_next: ((w[2] >> 8) as u8) != 0,
        _pad: [
            (w[2] >> 16) as u8,
            (w[2] >> 24) as u8,
            (w[2] >> 32) as u8,
            (w[2] >> 40) as u8,
            (w[2] >> 48) as u8,
            (w[2] >> 56) as u8,
        ],
    }
}

/// 单核环本体（纯原子 seqlock 槽——写方限本核、读者任意核，零 `static mut`、
/// 零 `&mut`/`&` 别名与非原子数据竞争 UB）。
struct SwitchRing {
    seq: AtomicU64,
    head: AtomicUsize,
    total: AtomicU64,
    recs: [[AtomicU64; 3]; RING_LEN],
}

impl SwitchRing {
    const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            head: AtomicUsize::new(0),
            total: AtomicU64::new(0),
            recs: [const { [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)] }; RING_LEN],
        }
    }

    #[inline]
    fn write_slot(&self, idx: usize, rec: SwitchRec) {
        let w = switch_to_words(rec);
        self.recs[idx][0].store(w[0], Ordering::Relaxed);
        self.recs[idx][1].store(w[1], Ordering::Relaxed);
        self.recs[idx][2].store(w[2], Ordering::Relaxed);
    }

    #[inline]
    fn read_slot(&self, idx: usize) -> SwitchRec {
        words_to_switch([
            self.recs[idx][0].load(Ordering::Relaxed),
            self.recs[idx][1].load(Ordering::Relaxed),
            self.recs[idx][2].load(Ordering::Relaxed),
        ])
    }

    fn reset(&self) {
        self.seq.store(0, Ordering::Relaxed);
        self.head.store(0, Ordering::Relaxed);
        self.total.store(0, Ordering::Relaxed);
        for slot in &self.recs {
            slot[0].store(0, Ordering::Relaxed);
            slot[1].store(0, Ordering::Relaxed);
            slot[2].store(0, Ordering::Relaxed);
        }
    }
}

/// per-CPU 切换环（纯原子静态表——零 `static mut`、零 `unsafe`）。
static SWITCH_RINGS: [SwitchRing; NCPUS] = [const { SwitchRing::new() }; NCPUS];

/// 本核环写入一笔（seqlock 写方协议：odd 进 → 原子槽写 → Release even 出）。
fn ring_write(rec: SwitchRec) {
    let cpu = cpu_id().min(NCPUS - 1); // 拓扑槽外防御：收敛尾槽（boot 期 mp 不明）
    let r = &SWITCH_RINGS[cpu];
    let s = r.seq.load(Ordering::Relaxed);
    r.seq.store(s + 1, Ordering::Relaxed); // odd：写方进入
    fence(Ordering::Release); // 数据写不得前移出窗
    let head = r.head.load(Ordering::Relaxed);
    r.write_slot(head, rec);
    r.head.store((head + 1) % RING_LEN, Ordering::Relaxed);
    let total = r.total.load(Ordering::Relaxed);
    r.total.store(total.wrapping_add(1), Ordering::Relaxed);
    r.seq.store(s + 2, Ordering::Release); // even：数据先于版本号可见
}

/// 切换钩子本体（`init` 注册进 `berry_sched`）。**零分配**：只写本核静态环
/// + 计数。
fn on_switch(prev: &Task, next: &Task, kind: SwitchKind) {
    if trace_off() {
        return; // G3-4b 记录面关：rec 构造（cntvct + 双名字哈希）与环写整体让位。
    }
    let rec = SwitchRec {
        vct: berry_hal_aarch64::timer::cntvct(),
        prev: name_id(prev.name),
        next: name_id(next.name),
        kind: kind_code(kind),
        idle_next: next.kstack.is_none(),
        _pad: [0; 6],
    };
    ring_write(rec);
}

/// 注册切换钩子（`rust_main` 在 `berry_sched::init` 后、首个切换前调用一次）。
pub fn init() {
    // G3-4b trace 开/关双跑门（草案 §4）：fw_cfg 具名项 `opt/berry/trace` 值
    // "0"（恰 1 字节）= 记录面关；缺席/他值 = 开（默认面零漂移——run/smoke
    // 不递送该键，全部既有通道行为不变；rt/lat 同形具名门先例）。一次定值
    // 在此（init 早于首个钩子发射；boot 串行窗无竞速面），此后只读。
    if let Some(e) = berry_hal_aarch64::fwcfg::find_file("opt/berry/trace") {
        if e.size == 1 {
            let mut v = [0u8; 1];
            if berry_hal_aarch64::fwcfg::read_to(&e, &mut v) && v[0] == b'0' {
                // Release/Acquire〔f4 F11〕：今日跨核可见性由 boot 序结构
                // 承重（本 init 早于副核出生 + PSCI CPU_ON 串行边界，副核
                // 首次读即见终值）；显式边为真机移植/bring-up 提前的形态
                // 兜底——钩子槽写与读本标志间不再依赖位置巧合。
                TRACE_OFF.store(true, Ordering::Release);
            }
        }
    }
    berry_sched::set_switch_hook(Some(on_switch));
    berry_sched::set_wake_hook(Some(on_wake));
}

/// 遥测记录面关标志（G3-4b 双跑通道的 off 臂）。关 = 两个钩子整体让位
/// （环写 seqlock + 24/32B 拷贝 + 栅栏 + 直方图五计数器）——被测的就是
/// 这笔热路径足迹。**计数器族（intent/IPC fastpath）与 `note_wake` 戳不
/// 随关**：前者是 boot 断言面（intent_borrows 等在册执法），后者是
/// bench-lat 测量基座（G3-4a）——观测计数 ≠ 环记录面，双跑只切后者。
static TRACE_OFF: AtomicBool = AtomicBool::new(false);

/// 记录面是否关（true = 环/直方图写让位；watchdog 的 G1.5 环断言与
/// BENCHWAKE 打印同让位——断言对象不在场还执法即错杀，`user.rs` 同步门）。
pub fn trace_off() -> bool {
    TRACE_OFF.load(Ordering::Acquire) // 与置位 Release 配对〔f4 F11〕
}

/// 切换环读面——[`berry_telface::ringmerge::RingStream`] 契约的 kernel
/// 实现：一条流 = 一个核的环（单写者追加日志；写序号 = 该环累计写入数的
/// 第几笔）。全原子槽读，零 `unsafe`、零 UB。
struct SwitchRings;

impl berry_telface::ringmerge::RingStream<SwitchRec> for SwitchRings {
    /// 该流最新一笔的写序号（空环 → `None`）。`total` 直接读：写方在
    /// seqlock 窗内才递增 `total`，读到窗前值只是没看见最新一笔——对齐到
    /// 稍旧的一笔，`read_at` 仍自洽。
    fn newest(&mut self, stream: usize) -> Option<u64> {
        SWITCH_RINGS[stream].total.load(Ordering::Relaxed).checked_sub(1)
    }

    /// seqlock 读者：按写序号取一笔（版本变化重试；已被顶掉 / 还没写 →
    /// `None`）。定位律单源 [`berry_telface::ringmerge::pos_of_write`]——按
    /// 写序号定位，不按「倒数第 k 新」的位置（位置在写方追加时会漂）。
    fn read_at(&mut self, stream: usize, write_no: u64) -> Option<SwitchRec> {
        let r = &SWITCH_RINGS[stream];
        loop {
            let s1 = r.seq.load(Ordering::Acquire);
            if s1 & 1 == 1 {
                continue; // 写方在窗内
            }
            let total = r.total.load(Ordering::Relaxed);
            let rec = berry_telface::ringmerge::pos_of_write(write_no, total, RING_LEN).map(|k| {
                let head = r.head.load(Ordering::Relaxed);
                r.read_slot((head + RING_LEN - 1 - k) % RING_LEN)
            });
            fence(Ordering::Acquire); // 槽读不得后移过复检
            if s1 == r.seq.load(Ordering::Relaxed) {
                return rec; // 有/无都在同一版本窗内定案
            }
        }
    }
}

/// `cpu` 环内有效条数（min(total, RING_LEN)）。帽律单源
/// `berry_telface::ringmerge::span_cap`（W3-Q81——环形缓冲「写了 N 条
/// 只留最近 RING_LEN 条」的几何，host 钉板）。
fn ring_span(cpu: usize) -> usize {
    let t = SWITCH_RINGS[cpu].total.load(Ordering::Relaxed);
    berry_telface::ringmerge::span_cap(t, RING_LEN)
}

/// `cpu` 环累计写入数。
fn ring_total(cpu: usize) -> u64 {
    SWITCH_RINGS[cpu].total.load(Ordering::Relaxed)
}

/// 累计写入数（**全槽求和**——每环单调不减，和单调；遥测存活断言用：须 ≥
/// `berry_sched::switches_tt()`——环只记任务↔任务切换，S-6 ① 起分母同口径
/// 双计数器；SWITCHES 13 位全计含 park 语境〔2026-11-17 机会三勘正〕，非本断言
/// 比较面）。2026-12-10 前只加 0、1 号环——分母 `switches_tt()` 是全核计数，
/// 2 号及以上核的切换进了分母不进分子，4 核起 G1.5 假红（「遥测环未跟上
/// （total=479 < switches_tt=486）」）。
pub fn total() -> u64 {
    (0..NCPUS).map(ring_total).sum()
}

/// 全环合并有效条数（各环 min(total, RING_LEN) 之和，帽 `NCPUS × RING_LEN`）。
pub fn span() -> usize {
    (0..NCPUS).map(ring_span).sum()
}

/// 按新→旧序取合并第 `i` 条（0 = 最新；`NCPUS` 环按 vct 归并——锁序=时序=vct
/// 序三位一体（义务⑨），vct 归并序 = 全局真序；越界 None）。归并判定律
/// 单源 `berry_telface::ringmerge::merged_at`（W3-Q81——vct 大者胜/平局取
/// 低号环/流尽 None，host 钉板；本壳只注入环读面 [`SwitchRings`]）。
/// 追新写形单次查询：调用之前读到的 [`span`] 之内恒 `Some`（写方并发追加
/// 时对齐到更新的写接着走，不出重复条；条间不保证严格新→旧——要判单调走
/// [`check`] 的单遍走查）。
pub fn last(i: usize) -> Option<SwitchRec> {
    berry_telface::ringmerge::merged_at::<_, _, _, NCPUS>(NCPUS, i, &mut SwitchRings, |r: &SwitchRec| r.vct)
}

/// 严格形单遍走查：按新→旧序逐条喂 `f`（回 false 即止），返回到访条数。
/// 各流从开走那一刻的最新一笔起跟链——前一笔被顶掉即流尽，不追开走之后
/// 的新写。输出是全局真序的子序列（单调、不重复、各流写序号连续递减），
/// 所以「新→旧 vct 单调不增」的断言在写方并发追加下不会假红；到访条数
/// 可以少于 [`span`]（判单调不看条数）。栈上游标 ≈ 2KB（`NCPUS` 个头槽）。
fn walk_merged<T, S: berry_telface::ringmerge::RingStream<T>>(
    streams: usize,
    src: &mut S,
    mut f: impl FnMut(&T) -> bool,
    vct_of: fn(&T) -> u64,
) -> usize {
    let mut walk = berry_telface::ringmerge::MergeWalk::<T, NCPUS>::new(streams, false, src);
    let mut n = 0usize;
    while let Some(rec) = walk.next(src, &vct_of) {
        n += 1;
        if !f(&rec) {
            break;
        }
    }
    n
}

/// 环健康自检（watchdog 周期断言）：①有货；②vct 从旧到新单调不减（CNTVCT
/// 只前进——各环各自单调（单写者），严格形归并的输出是全局真序的子序列，
/// 不破单调）。单遍走查，首条逆序即止。
///
/// 原先是逐对 `last(i)` 重走（O(s²) 次环读），且每对是两趟各自独立的
/// 位置读——写方并发追加时位置是移动靶，旧位置律在同一趟里就会重出/跳条
/// （host 钉板 `legacy_positional_cursor_skips_write_between_reads`），两趟
/// 受扰不等即假红。
pub fn check() -> bool {
    let mut prev = u64::MAX;
    let mut mono = true;
    let n = walk_merged(
        NCPUS,
        &mut SwitchRings,
        |rec| {
            mono = rec.vct <= prev;
            prev = rec.vct;
            mono
        },
        |rec: &SwitchRec| rec.vct,
    );
    n > 0 && mono
}

// ---- 唤醒环（4-0 配套；block→wake 延迟 = AI调度 §4 第一级「唤醒模式」）----

/// 唤醒环容量（与切换环同规格——静态预储）。
pub const WAKE_RING_LEN: usize = 64;

/// `WakeReason` → 环内 u8 编码（`Pending` 到不了这里——`note_wake` 只在
/// 置因之后发射；常量 [`REASON_SIGNALED`]/[`REASON_TIMEOUT`] 单源
/// berry-telface）。
fn reason_code(reason: WakeReason) -> u8 {
    match reason {
        WakeReason::Pending => 0, // 不可达；显式映射防新变体漏网
        WakeReason::Signaled => REASON_SIGNALED,
        WakeReason::Timeout => REASON_TIMEOUT,
    }
}

#[inline]
fn wake_to_words(r: WakeRec) -> [u64; 4] {
    let w3 = (r.task_id as u64)
        | ((r.reason as u64) << 32)
        | ((r.source as u64) << 40)
        | ((r._pad[0] as u64) << 48)
        | ((r._pad[1] as u64) << 56);
    [r.vct, r.since_vct, r.wait_obj, w3]
}

#[inline]
fn words_to_wake(w: [u64; 4]) -> WakeRec {
    WakeRec {
        vct: w[0],
        since_vct: w[1],
        wait_obj: w[2],
        task_id: w[3] as u32,
        reason: (w[3] >> 32) as u8,
        source: (w[3] >> 40) as u8,
        _pad: [(w[3] >> 48) as u8, (w[3] >> 56) as u8],
    }
}

/// 单核唤醒环（同 [`SwitchRing`] 协议：纯原子 seqlock 槽，零 `static mut`、零 UB）。
struct WakeRing {
    seq: AtomicU64,
    head: AtomicUsize,
    total: AtomicU64,
    recs: [[AtomicU64; 4]; WAKE_RING_LEN],
}

impl WakeRing {
    const fn new() -> Self {
        Self {
            seq: AtomicU64::new(0),
            head: AtomicUsize::new(0),
            total: AtomicU64::new(0),
            recs: [const {
                [
                    AtomicU64::new(0),
                    AtomicU64::new(0),
                    AtomicU64::new(0),
                    AtomicU64::new(0),
                ]
            }; WAKE_RING_LEN],
        }
    }

    #[inline]
    fn write_slot(&self, idx: usize, rec: WakeRec) {
        let w = wake_to_words(rec);
        self.recs[idx][0].store(w[0], Ordering::Relaxed);
        self.recs[idx][1].store(w[1], Ordering::Relaxed);
        self.recs[idx][2].store(w[2], Ordering::Relaxed);
        self.recs[idx][3].store(w[3], Ordering::Relaxed);
    }

    #[inline]
    fn read_slot(&self, idx: usize) -> WakeRec {
        words_to_wake([
            self.recs[idx][0].load(Ordering::Relaxed),
            self.recs[idx][1].load(Ordering::Relaxed),
            self.recs[idx][2].load(Ordering::Relaxed),
            self.recs[idx][3].load(Ordering::Relaxed),
        ])
    }

    fn reset(&self) {
        self.seq.store(0, Ordering::Relaxed);
        self.head.store(0, Ordering::Relaxed);
        self.total.store(0, Ordering::Relaxed);
        for slot in &self.recs {
            slot[0].store(0, Ordering::Relaxed);
            slot[1].store(0, Ordering::Relaxed);
            slot[2].store(0, Ordering::Relaxed);
            slot[3].store(0, Ordering::Relaxed);
        }
    }
}

static WAKE_RINGS: [WakeRing; NCPUS] = [const { WakeRing::new() }; NCPUS];

/// 本核唤醒环写入一笔（seqlock 写方协议同 [`ring_write`]）。
fn wake_ring_write(rec: WakeRec) {
    let cpu = cpu_id().min(NCPUS - 1);
    let r = &WAKE_RINGS[cpu];
    let s = r.seq.load(Ordering::Relaxed);
    r.seq.store(s + 1, Ordering::Relaxed);
    fence(Ordering::Release);
    let head = r.head.load(Ordering::Relaxed);
    r.write_slot(head, rec);
    r.head.store((head + 1) % WAKE_RING_LEN, Ordering::Relaxed);
    let total = r.total.load(Ordering::Relaxed);
    r.total.store(total.wrapping_add(1), Ordering::Relaxed);
    r.seq.store(s + 2, Ordering::Release);
}

/// 唤醒钩子本体（`init` 注册进 `berry_sched`）。**零分配**：只写本核静态环
/// + 原子计数 + R-0 增量直方图（同窗 O(1) 算术，与环写同量级——热路径纪律
/// 不破）。
fn on_wake(task: &Task, reason: WakeReason) {
    // 刀1 per-source 记账（**不随 trace_off 关**——计数器族先例，见
    // [`TRACE_OFF`] 注：观测计数 ≠ 环记录面）。归因读 hal cell：任务语境
    // 基线 IPC / IRQ 臂源（TIMER/UART_RX/SGI）/ boot 期 KERNEL_BOOT。
    // NONE 到场 = cell 未接线语境（写点漏路由）、UNKNOWN 到场 = 未知 IRQ
    // 有唤醒路径（src_of 漏臂）——皆写路径 bug，写点 panic（L0 执法，盖
    // 全历史——负延迟同族）。
    let src = berry_hal_aarch64::wake::wake_src_current();
    assert!(
        src != WAKE_SRC_NONE,
        "WAKE: 源=NONE 到达记账（cell 未接线语境——note_switch/exception_irq 写点漏路由）"
    );
    assert!(
        src != WAKE_SRC_UNKNOWN,
        "WAKE: 源=UNKNOWN 到达记账（未知 IRQ 不该有唤醒路径——src_of 漏臂或 cell 直写）"
    );
    // sim-S2 A4②：POWER_KEY 同 NONE/UNKNOWN 写点纪律——v1 电源键恒无持有者
    //（无 Event/wake_matching 面，通知槽回报恒 false），到达只许 IRQ 级计数；
    // 此处到场 = 无主 IRQ 长出了唤醒路径（v2 电源服务面违约前置），L0 执行
    // 在写点炸响（环侧 wake_check ⑤ 是事后审计面）。
    assert!(
        src != WAKE_SRC_POWER_KEY,
        "WAKE: 源=POWER_KEY 到达记账（v1 电源键恒无唤醒路径——通知槽契约违约）"
    );
    let now = berry_hal_aarch64::timer::cntvct();
    {
        let slot = &WAKE_SRC_TABLE[berry_wsrcface::slot_index(src)];
        slot.wakes.fetch_add(1, Ordering::Relaxed);
        slot.first_ts.fetch_min(now, Ordering::Relaxed);
        slot.last_ts.fetch_max(now, Ordering::Relaxed);
        slot.last_woken_id.store(name_id(task.name), Ordering::Relaxed);
        let cls = wake_src_class(src);
        if cls != 0 {
            slot.flags.fetch_or(cls, Ordering::Relaxed);
        }
    }
    // 独立总账（守恒断言的右侧：Σ 槽 wakes == 本值——漏记/双记执法）。
    // Release 末位与 wake_hist N 同纪律：读者先 Acquire 总账，则凡已计入
    // N 的样本槽写已可见；并发瞬态只保证 Σ≥N。
    WAKE_ACCT_N.fetch_add(1, Ordering::Release);
    if WOKEN_HIST_ON.load(Ordering::Relaxed) {
        // 诊断直方图（窗内按被唤醒任务名 id 计数；默认关——bench-lat 测量基座零足迹）。
        let id = name_id(task.name);
        let mut counted = false;
        for e in WOKEN_HIST.iter() {
            match e.0.load(Ordering::Relaxed) {
                0 => {
                    if e.0.compare_exchange(0, id, Ordering::Relaxed, Ordering::Relaxed).is_ok() {
                        e.1.fetch_add(1, Ordering::Relaxed);
                        counted = true;
                        break;
                    }
                }
                v if v == id => {
                    e.1.fetch_add(1, Ordering::Relaxed);
                    counted = true;
                    break;
                }
                _ => {}
            }
        }
        if !counted {
            WOKEN_HIST_OTHER.fetch_add(1, Ordering::Relaxed);
        }
    }
    if trace_off() {
        return; // 环/直方图记录面关（上方 per-source 计数不随关）
    }
    let rec = WakeRec {
        vct: now,
        since_vct: task.wait_since,
        wait_obj: task.wait_obj as u64,
        task_id: name_id(task.name),
        reason: reason_code(reason),
        source: src,
        _pad: [0; 2],
    };
    wake_ring_write(rec);
    // R-0 增量直方图：延迟 = 唤醒时刻 − 入睡时刻（原始周期数——公约 5，
    // 不走 ns 换算）。负延迟 = 时钟倒走 = 睡眠戳/写点 bug → 严格断言
    // panic（写点执法盖**全历史**，比 wake_check 的环内条目更全；设计
    // §9 门禁授权的 L0 路径）。log2 桶：lat=0（同刻醒）归桶 0；否则
    // idx = 63 − leading_zeros（lat ≥ 1 ⇒ lz ≤ 63，lat ≥ 2^63 恰归桶
    // 63——无下溢无溢出）。
    let lat = match rec.vct.checked_sub(rec.since_vct) {
        Some(l) => l,
        None => {
            panic!("WAKE: 负延迟（vct={} < since={}）= 睡眠戳/写点 bug", rec.vct, rec.since_vct)
        }
    };
    // 桶律单源 = berry-telface::latency_bucket（W3-Q10——host 钉板全域
    // 边界；此处消费同函数，零第二实现）。
    let idx = berry_telface::latency_bucket(lat);
    // Lock Model #62 Wave 2D：64B 每核分片直方图（零跨核 RMW 缓存行乒乓）；
    // 单核写序纪律与旧全局版逐位等价：桶/极值/分计在前，分片 `n` 末位 Release 递增。
    let shard = &CPU_TEL_SHARDS[tel_cpu_shard()];
    shard.wake_buckets[idx].fetch_add(1, Ordering::Relaxed);
    shard.wake_min.fetch_min(lat, Ordering::Relaxed);
    shard.wake_max.fetch_max(lat, Ordering::Relaxed);
    if rec.reason == REASON_SIGNALED {
        shard.wake_sig.fetch_add(1, Ordering::Relaxed);
    } else {
        shard.wake_tmo.fetch_add(1, Ordering::Relaxed);
    }
    shard.wake_n.fetch_add(1, Ordering::Release);
}

// ---- 刀1 per-source 唤醒记账（PM-17 终审 §5；不随 trace_off 关）----
//
// 形状决策（vs 裁决原案的两处记录在案偏差，详见 docs/内核唤醒记账设计）：
// 槽表 128 槽**值直索引**（裁决案 32 槽计数枚举——值直索引让 UNKNOWN 0x7F
// 有真槽可落到达计数，槽表 .bss 8KB 同量级）；`last_woken_id` 记名字哈希
//（Process 无 pid 面，id 稳定性名字承重——演进节）。

/// 槽表槽数 = 值域上界 + 1（源值 ≤ 0x7F；值直索引——`table[src]`）。
/// **槽数与钳位单源 = berry-wsrcface（W3-Q28）**——本常量 re-export。
pub const WAKE_SRC_SLOTS: usize = berry_wsrcface::SLOTS;

/// 源分类位（add-only 位面；未定义源恒 0——未知位 mask 语义归消费方）。
/// **位面单源 = berry-wsrcface（W3-Q28）**——五常量 re-export（静态数组
/// 与 ktest 引用面承重）。
pub use berry_wsrcface::{
    WSRC_F_HAD_NO_WAITER, WSRC_F_IRQ_LINE, WSRC_F_SGI_INTERNAL, WSRC_F_SLEPT,
    WSRC_F_TIMER_CLASS,
};

/// 单源记账槽（`#[repr(C)]` 64B 整——`telemetry_open` 快照面的 ABI 形状
/// day-one 定型；字段全定宽原子——多写者 = 本核 on_wake / IRQ 臂计数点 /
/// G1.5 合并，全原子无锁。原子字段 !Copy !Clone ⇒ 槽表初始化走 inline
/// const 数组（`[const { new() }; 128]`）。
#[repr(C)]
pub struct WakeSrcRec {
    /// 本源唤醒事件数（on_wake 记）。
    pub wakes: AtomicU64,
    /// 本源 IRQ 到达数（TIMER/UART 计数点直入；SGI×2/UNKNOWN = G1.5 快照
    /// 合并——HAL 侧臂计数无内核回调槽）。
    pub irq_count: AtomicU64,
    /// 到达而无等待者（UART：醒-再睡窗内到达的良性竞态——位已置、
    /// poll-first 必命中，无丢唤醒；只出数不设门禁）。
    pub no_waiter: AtomicU64,
    /// 首次唤醒时刻 CNTVCT（哨兵 `u64::MAX`，fetch_min——未触槽可判）。
    pub first_ts: AtomicU64,
    /// 最近唤醒时刻（fetch_max）。
    pub last_ts: AtomicU64,
    /// 最近 IRQ 到达/ack 戳（v1 = 到达戳：TIMER 槽派发点、UART rx_notify
    /// pre-EOI；post-EOI ack 接力精化归 v2——设计文档演进节）。
    pub last_ack_ts: AtomicU64,
    /// 最近被唤醒任务 id（名字 FNV-1a-32）。
    pub last_woken_id: AtomicU32,
    /// 分类/sticky 位（上方 [`WSRC_F_*`]）。
    pub flags: AtomicU16,
    /// 时戳域（v1 恒 0 = CNTVCT 单域；v2 SLEPT 域引入后区分——G1.5 断言
    /// v1 活动槽恒 0）。
    pub ts_domain: u8,
    pub _pad: [u8; 5],
}
const _: () = assert!(core::mem::size_of::<WakeSrcRec>() == 64);

// M1 cross-const assert（槽表读口刀）：本文件原子壳 `WakeSrcRec` 与
// berry-telface op=3 平数据镜像 `WakeSrcRecV1` 十字段逐偏移同位钉死＋
// size 同值＋槽域 WAKE_SRC_SLOTS == WSRC_TABLE_V1_SLOTS（op=2 环几何
// cross-const 判例同构——插字段/错序/槽域单改即编译红）。壳不可替换为
// 平数据（原子面留 kernel——wsrcface「布局留 kernel 壳」纪律）；镜像由
// 本断言锁步。
const _: () = assert!(
    core::mem::size_of::<WakeSrcRec>() == core::mem::size_of::<berry_telface::WakeSrcRecV1>()
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, wakes)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, wakes)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, irq_count)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, irq_count)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, no_waiter)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, no_waiter)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, first_ts)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, first_ts)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, last_ts)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, last_ts)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, last_ack_ts)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, last_ack_ts)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, last_woken_id)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, last_woken_id)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, flags)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, flags)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, ts_domain)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, ts_domain)
);
const _: () = assert!(
    core::mem::offset_of!(WakeSrcRec, _pad)
        == core::mem::offset_of!(berry_telface::WakeSrcRecV1, _pad)
);
const _: () = assert!(WAKE_SRC_SLOTS == berry_telface::WSRC_TABLE_V1_SLOTS);

impl WakeSrcRec {
    const fn new() -> Self {
        Self {
            wakes: AtomicU64::new(0),
            irq_count: AtomicU64::new(0),
            no_waiter: AtomicU64::new(0),
            first_ts: AtomicU64::new(u64::MAX),
            last_ts: AtomicU64::new(0),
            last_ack_ts: AtomicU64::new(0),
            last_woken_id: AtomicU32::new(0),
            flags: AtomicU16::new(0),
            ts_domain: 0,
            _pad: [0; 5],
        }
    }
}

/// per-source 记账槽表（值直索引；.bss 8KB 静态预储——boot 后永不增长。
/// `WakeSrcRec` 原子字段 !Copy ⇒ inline const 数组初始化）。
pub static WAKE_SRC_TABLE: [WakeSrcRec; WAKE_SRC_SLOTS] =
    [const { WakeSrcRec::new() }; WAKE_SRC_SLOTS];

/// 唤醒记账独立总账（守恒断言右侧：Σ 全槽 wakes == 本值）。
static WAKE_ACCT_N: AtomicU64 = AtomicU64::new(0);

/// 读独立总账（WAKESRC 打印面；守恒断言走 [`wake_acct_conserved`]）。
pub fn wake_acct_n() -> u64 {
    WAKE_ACCT_N.load(Ordering::Acquire)
}

/// 稳定窗守恒检查：双读总账与槽和，两对读数均无变化且相等才真。写序为
/// 槽先、N 末位 Release；并发瞬态 Σ≥N，一次广播可醒任意多任务，因此不
/// 用固定差值帽。64 次仍不稳定 = 高频写流中的读窗失败，由调用方 loud。
pub fn wake_acct_conserved() -> bool {
    for _ in 0..64 {
        let n1 = WAKE_ACCT_N.load(Ordering::Acquire);
        let s1 = wake_src_total_wakes();
        let n2 = WAKE_ACCT_N.load(Ordering::Acquire);
        let s2 = wake_src_total_wakes();
        if n1 == n2 && s1 == s2 {
            return n1 == s1;
        }
        core::hint::spin_loop();
    }
    false
}

/// 源值 → 分类位（纯函数；ktest 面）。未定义源 = 0。
/// **单源 = berry-wsrcface::class_of（W3-Q28）**——本函数薄壳转发
/// （ktest `telemetry::wake_src_class` 引用面保持）。
pub fn wake_src_class(src: u8) -> u16 {
    berry_wsrcface::class_of(src)
}

/// 源值是否「可进环」的已定义唤醒源（NONE 哨兵 / UNKNOWN / POWER_KEY
/// 只进 IRQ 级到达计数、永不进环——写点 panic 在前，本谓词是环条目事后
/// 审计面；ktest 面）。未定义值（0x08–0x7E 预留段——0x07 自 sim-S2 起为
/// POWER_KEY 到达-only 占用）恒 false。POWER_KEY 有意不在白名单：v1 无主
/// 到达恒无唤醒，若进环 = 写路径违约，wake_check ⑤ 在此收口。
/// **单源 = berry-wsrcface::valid（W3-Q28）**——薄壳转发同理。
pub fn wake_src_valid(src: u8) -> bool {
    berry_wsrcface::valid(src)
}

/// 源 wakes 计数读点（G1.5 断言/打印）。
/// 窗内"被唤醒任务"直方图（诊断，默认关）：`woken_hist_reset` 清零并开启，`woken_hist_stop` 关闭。
const WOKEN_HIST_N: usize = 16;
static WOKEN_HIST: [(AtomicU32, AtomicU32); WOKEN_HIST_N] =
    [const { (AtomicU32::new(0), AtomicU32::new(0)) }; WOKEN_HIST_N];
static WOKEN_HIST_ON: AtomicBool = AtomicBool::new(false);
static WOKEN_HIST_OTHER: AtomicU32 = AtomicU32::new(0);
pub fn woken_hist_reset() {
    for e in WOKEN_HIST.iter() {
        e.0.store(0, Ordering::Relaxed);
        e.1.store(0, Ordering::Relaxed);
    }
    WOKEN_HIST_OTHER.store(0, Ordering::Relaxed);
    WOKEN_HIST_ON.store(true, Ordering::Relaxed);
}
pub fn woken_hist_stop() {
    WOKEN_HIST_ON.store(false, Ordering::Relaxed);
}
/// 第 i 项（按计数降序未排序；表满时溢出项并入 `other`）。
pub fn woken_hist(i: usize) -> Option<(u32, u32)> {
    if i >= WOKEN_HIST_N {
        return None;
    }
    let id = WOKEN_HIST[i].0.load(Ordering::Relaxed);
    let n = WOKEN_HIST[i].1.load(Ordering::Relaxed);
    if id == 0 {
        None
    } else {
        Some((id, n))
    }
}
pub fn woken_hist_other() -> u32 {
    WOKEN_HIST_OTHER.load(Ordering::Relaxed)
}
pub fn wake_src_wakes(src: u8) -> u64 {
    WAKE_SRC_TABLE[berry_wsrcface::slot_index(src)].wakes.load(Ordering::Relaxed)
}

/// Σ 全槽 wakes（守恒断言左侧——只有已定义源可递增，NONE/UNKNOWN 写点
/// panic 先拦；POWER_KEY 槽到达-only 不计 wakes，0x08–0x7E 未触）。
pub fn wake_src_total_wakes() -> u64 {
    let mut sum = 0u64;
    for s in &WAKE_SRC_TABLE {
        sum = sum.wrapping_add(s.wakes.load(Ordering::Relaxed));
    }
    sum
}

/// per-source 记账快照（G1.5 消费；各字段独立原子读，非一致快照——计数族
/// 只增不减，撕裂只在读窗内自差，断言面不承重）。
#[derive(Debug, Clone, Copy)]
pub struct WakeSrcSnapshot {
    pub src: u8,
    pub wakes: u64,
    pub irq: u64,
    pub no_waiter: u64,
    pub first_ts: u64,
    pub last_ts: u64,
    pub last_ack_ts: u64,
    pub last_woken_id: u32,
    pub flags: u16,
    pub ts_domain: u8,
}

/// 取 `src` 槽快照（未触槽：first_ts = `u64::MAX`、计数全 0——ktest 面）。
pub fn wake_src_snapshot(src: u8) -> WakeSrcSnapshot {
    let s = &WAKE_SRC_TABLE[berry_wsrcface::slot_index(src)];
    WakeSrcSnapshot {
        src,
        wakes: s.wakes.load(Ordering::Relaxed),
        irq: s.irq_count.load(Ordering::Relaxed),
        no_waiter: s.no_waiter.load(Ordering::Relaxed),
        first_ts: s.first_ts.load(Ordering::Relaxed),
        last_ts: s.last_ts.load(Ordering::Relaxed),
        last_ack_ts: s.last_ack_ts.load(Ordering::Relaxed),
        last_woken_id: s.last_woken_id.load(Ordering::Relaxed),
        flags: s.flags.load(Ordering::Relaxed),
        ts_domain: s.ts_domain,
    }
}

/// IRQ 到达记账（内核侧计数点：TIMER tick 槽包装 / UART rx_notify）。
/// `stamp` = 到达/派发戳（`last_ack_ts` 语义见 [`WakeSrcRec`]）。IRQ 语境
/// 纪律同 rx_irq_notify：零分配、纯原子。
pub fn note_irq_arrival(src: u8, stamp: u64) {
    let slot = &WAKE_SRC_TABLE[berry_wsrcface::slot_index(src)];
    slot.irq_count.fetch_add(1, Ordering::Relaxed);
    slot.last_ack_ts.store(stamp, Ordering::Relaxed);
    let cls = wake_src_class(src);
    if cls != 0 {
        slot.flags.fetch_or(cls, Ordering::Relaxed);
    }
}

/// 「到达而无等待者」记账（UART rx_notify n==0 臂——良性竞态，见
/// [`WSRC_F_HAD_NO_WAITER`]；计数 + sticky，不设门禁）。
pub fn note_irq_no_waiter(src: u8) {
    let slot = &WAKE_SRC_TABLE[berry_wsrcface::slot_index(src)];
    slot.no_waiter.fetch_add(1, Ordering::Relaxed);
    slot.flags.fetch_or(WSRC_F_HAD_NO_WAITER, Ordering::Relaxed);
}

/// HAL 侧到达计数快照合并（G1.5 boot 尾一次）：SGI×2 / 未知臂计数在 HAL
/// （无内核回调槽），此处并入槽表——store 单调值幂等，可重入。
pub fn wake_src_merge_hal() {
    let r = berry_hal_aarch64::wake::sgi_resched_arrivals() as u64;
    WAKE_SRC_TABLE[berry_wsrcface::slot_index(WAKE_SRC_SGI_RESCHED)]
        .irq_count
        .store(r, Ordering::Relaxed);
    WAKE_SRC_TABLE[berry_wsrcface::slot_index(WAKE_SRC_SGI_RESCHED)]
        .flags
        .fetch_or(WSRC_F_SGI_INTERNAL, Ordering::Relaxed);
    let t = berry_hal_aarch64::wake::sgi_tlb_arrivals() as u64;
    WAKE_SRC_TABLE[berry_wsrcface::slot_index(WAKE_SRC_SGI_TLB)]
        .irq_count
        .store(t, Ordering::Relaxed);
    WAKE_SRC_TABLE[berry_wsrcface::slot_index(WAKE_SRC_SGI_TLB)]
        .flags
        .fetch_or(WSRC_F_SGI_INTERNAL, Ordering::Relaxed);
    let u = berry_hal_aarch64::wake::unknown_arrivals() as u64;
    WAKE_SRC_TABLE[berry_wsrcface::slot_index(WAKE_SRC_UNKNOWN)]
        .irq_count
        .store(u, Ordering::Relaxed);
}

/// 唤醒环读面——[`berry_telface::ringmerge::RingStream`] 契约的 kernel
/// 实现（同 [`SwitchRings`] 协议，全原子槽读）。
struct WakeRings;

impl berry_telface::ringmerge::RingStream<WakeRec> for WakeRings {
    /// 该流最新一笔的写序号（空环 → `None`）。
    fn newest(&mut self, stream: usize) -> Option<u64> {
        WAKE_RINGS[stream].total.load(Ordering::Relaxed).checked_sub(1)
    }

    /// seqlock 读者：按写序号取一笔（版本变化重试；已被顶掉 / 还没写 →
    /// `None`）。
    fn read_at(&mut self, stream: usize, write_no: u64) -> Option<WakeRec> {
        let r = &WAKE_RINGS[stream];
        loop {
            let s1 = r.seq.load(Ordering::Acquire);
            if s1 & 1 == 1 {
                continue; // 写方在窗内
            }
            let total = r.total.load(Ordering::Relaxed);
            let rec =
                berry_telface::ringmerge::pos_of_write(write_no, total, WAKE_RING_LEN).map(|k| {
                    let head = r.head.load(Ordering::Relaxed);
                    r.read_slot((head + WAKE_RING_LEN - 1 - k) % WAKE_RING_LEN)
                });
            fence(Ordering::Acquire); // 槽读不得后移过复检
            if s1 == r.seq.load(Ordering::Relaxed) {
                return rec; // 有/无都在同一版本窗内定案
            }
        }
    }
}

fn wake_ring_span(cpu: usize) -> usize {
    let t = WAKE_RINGS[cpu].total.load(Ordering::Relaxed);
    // 帽律单源 ringmerge::span_cap（W3-Q81——与切换环 ring_span 同一具）。
    berry_telface::ringmerge::span_cap(t, WAKE_RING_LEN)
}

fn wake_ring_total(cpu: usize) -> u64 {
    WAKE_RINGS[cpu].total.load(Ordering::Relaxed)
}

/// 唤醒环累计写入数（**全槽求和**；watchdog 断言用——boot sleeper 双路径后
/// 必 ≥ 2。2026-12-10 前只加 0、1 号环，与直方图样本数 `wake_hist().n`
/// 全核计数不同口径）。
pub fn wake_total() -> u64 {
    (0..NCPUS).map(wake_ring_total).sum()
}

/// 唤醒环合并有效条数（各环 min 之和，帽 `NCPUS × WAKE_RING_LEN`）。
pub fn wake_span() -> usize {
    (0..NCPUS).map(wake_ring_span).sum()
}

/// 按新→旧序取合并第 `i` 条（0 = 最新；vct 归并同 [`last`]——`NCPUS` 环，
/// 追新写形；越界 None）。归并判定律单源 `ringmerge::merged_at`（W3-Q81
/// ——与切换环 last 同一具，仅环读面与 vct 访问器不同）。
pub fn wake_last(i: usize) -> Option<WakeRec> {
    berry_telface::ringmerge::merged_at::<_, _, _, NCPUS>(NCPUS, i, &mut WakeRings, |r: &WakeRec| r.vct)
}

/// 环内出现过的唤醒原因掩码（bit0=Signaled、bit1=Timeout）。watchdog 断言
/// boot 双路径覆盖用——**仅环未淘汰时有效**（boot 记录被新条目顶掉后，
/// 掩码只反映环内现状，不再断言；boot 期单核 → 记录全在环 0，per-CPU 化
/// 不改此断言面）。单遍严格形走查（全部槽）。
pub fn wake_reason_mask() -> u8 {
    let mut m = 0u8;
    walk_merged(
        NCPUS,
        &mut WakeRings,
        |r| {
            if r.reason == REASON_SIGNALED {
                m |= 1;
            } else if r.reason == REASON_TIMEOUT {
                m |= 2;
            }
            true
        },
        |r: &WakeRec| r.vct,
    );
    m
}

/// 环健康自检（watchdog 周期断言）：①有货；②每条原因合法（∈
/// Signaled/Timeout——出现 0 = Pending 漏进环 = 写路径 bug）；③延迟非负
///（`vct ≥ since_vct`——唤醒时刻早于入睡 = 戳或环有 bug）；④vct 从旧到新
/// 单调不减（各环各单调（单写者）+ 严格形归并的输出是全局真序的子序列，
/// 不破单调）；⑤刀1：归因源合法（∈ 6 真源——NONE/UNKNOWN/未定义值进环 =
/// on_wake 断言被绕过或环撕写）。单遍走查（全部槽），首条违例即止。
pub fn wake_check() -> bool {
    let mut prev = u64::MAX;
    let mut ok = true;
    let n = walk_merged(
        NCPUS,
        &mut WakeRings,
        |r| {
            ok = (r.reason == REASON_SIGNALED || r.reason == REASON_TIMEOUT)
                && wake_src_valid(r.source)
                && r.vct >= r.since_vct
                && r.vct <= prev;
            prev = r.vct;
            ok
        },
        |r: &WakeRec| r.vct,
    );
    n > 0 && ok
}

// ---- R-0 唤醒延迟增量直方图（`docs/基准与压力测试设计-v1.0.md` §9；与唤醒环**并存**：
// 环 = 最近条目明细（wrap 丢头），桶 = 全程覆盖的 O(1) 增量统计——看形状
// 靠桶、看明细靠环；精确分位归 R-1 采样集全排序，桶只给保守上界）----

/// log2 延迟桶数：桶 i 计延迟 ∈ [2^i, 2^(i+1)) 的唤醒次数；延迟 0（同刻醒）
/// 归桶 0，延迟 ≥ 2^63 归桶 63（打印端上界给 u64::MAX——2^64 溢出防）。
/// **桶数与桶律单源 = berry-telface（W3-Q10）**——本常量 re-export（静态
/// 数组长度承重），桶函数 `latency_bucket` 在 telface。
pub const WAKE_HIST_BUCKETS: usize = HIST_BUCKETS;

/// 直方图快照（打印端一次取走；[u64;64] ≈ 512B 栈副本，boot 尾一次，非热路径）。
pub struct WakeHist {
    /// log2 延迟桶计数（下标 i ⇔ 延迟 ∈ [2^i, 2^(i+1)) 周期数）。
    pub buckets: [u64; WAKE_HIST_BUCKETS],
    /// 样本总数（与 [`wake_total`] 同函数同窗递增，恒相等）。
    pub n: u64,
    /// 精确最小延迟（u64::MAX 哨兵 ⇔ 零样本——打印端 n>0 门控后必真值）。
    pub min: u64,
    /// 精确最大延迟（0 ⇔ 零样本）。
    pub max: u64,
    /// Signaled 唤醒分计数。
    pub sig: u64,
    /// Timeout 唤醒分计数。
    pub tmo: u64,
}

/// Lock Model #62 Wave 2D：per-CPU 64B 缓存行对齐遥测热计数分片（每核独占
/// 独立缓存行，消除每次唤醒与每次 IPC 的跨核原子 RMW 缓存行乒乓）。槽数
/// 单源 `PERCPU_SLOTS`（2026-12-10 全槽化——原先另钉 16，16..31 号核折到
/// 15 号分片共写：直方图样本数与 [`wake_total`] 的「恒相等」会错账）。
const TEL_SHARD_CPUS: usize = berry_sched::PERCPU_SLOTS;

#[inline]
fn tel_cpu_shard() -> usize {
    cpu_id().min(TEL_SHARD_CPUS - 1)
}

#[repr(align(64))]
struct CpuTelShard {
    wake_n: AtomicU64,
    wake_min: AtomicU64,
    wake_max: AtomicU64,
    wake_sig: AtomicU64,
    wake_tmo: AtomicU64,
    ipc_fast_hits: AtomicU64,
    ipc_fast_misses: AtomicU64,
    ipc_direct: AtomicU64,
    wake_buckets: [AtomicU64; WAKE_HIST_BUCKETS],
}

impl CpuTelShard {
    const fn new() -> Self {
        Self {
            wake_n: AtomicU64::new(0),
            wake_min: AtomicU64::new(u64::MAX),
            wake_max: AtomicU64::new(0),
            wake_sig: AtomicU64::new(0),
            wake_tmo: AtomicU64::new(0),
            ipc_fast_hits: AtomicU64::new(0),
            ipc_fast_misses: AtomicU64::new(0),
            ipc_direct: AtomicU64::new(0),
            wake_buckets: [const { AtomicU64::new(0) }; WAKE_HIST_BUCKETS],
        }
    }
}

static CPU_TEL_SHARDS: [CpuTelShard; TEL_SHARD_CPUS] =
    [const { CpuTelShard::new() }; TEL_SHARD_CPUS];

/// 直方图快照（只读聚合全槽分片）：逐核先 Acquire 读 `wake_n`，再读桶/极值/分计，
/// 严格保持 `sum(buckets) >= n` 与 `n > 0 => min <= max && min != u64::MAX`。
pub fn wake_hist() -> WakeHist {
    let mut n = 0u64;
    let mut buckets = [0u64; WAKE_HIST_BUCKETS];
    let mut min = u64::MAX;
    let mut max = 0u64;
    let mut sig = 0u64;
    let mut tmo = 0u64;
    for shard in CPU_TEL_SHARDS.iter() {
        let sn = shard.wake_n.load(Ordering::Acquire);
        if sn == 0 {
            continue;
        }
        n += sn;
        for i in 0..WAKE_HIST_BUCKETS {
            buckets[i] += shard.wake_buckets[i].load(Ordering::Relaxed);
        }
        let smin = shard.wake_min.load(Ordering::Relaxed);
        if smin < min {
            min = smin;
        }
        let smax = shard.wake_max.load(Ordering::Relaxed);
        if smax > max {
            max = smax;
        }
        sig += shard.wake_sig.load(Ordering::Relaxed);
        tmo += shard.wake_tmo.load(Ordering::Relaxed);
    }
    WakeHist { buckets, n, min, max, sig, tmo }
}

// ---- 4-3c intent 传播计数器（`IPC设计.md` §2.1 五件套之 5；IRQ 屏蔽路径
// 静态计数，零分配零拷贝——「值通胀」的可观测信号）。S-2 I50 起原子化
//（fetch_add/load Relaxed）：写点仍在锁窗内单写者，读点（watchdog/断言/
// 采集）可在锁窗外安全读——S-2b 副核 PAR 金丝雀的消费面。----

/// 借入生效次数（msg_intent 抬升 server 档位的每次结算；高频公共服务被
/// 高档客户端触达即此数飙升 = 「一切皆顶带 = 没有 band」的早期信号）。
static INTENT_BORROWS: AtomicU64 = AtomicU64::new(0);
/// 消息链跳数帽拒绝传播次数（`intent::INTENT_HOP_MAX`）。
static INTENT_HOP_CAPPED: AtomicU64 = AtomicU64::new(0);
/// 时间帽拒绝传播次数（每跳预算 + 链累计封顶两路合计）。
static INTENT_BUDGET_CAPPED: AtomicU64 = AtomicU64::new(0);

/// 记一次借入生效（recv 结算 slowpath）。
pub fn intent_borrowed() {
    INTENT_BORROWS.fetch_add(1, Ordering::Relaxed);
}

/// 1.1/S4：记一次跨域消息（recv 侧 billing.domain_id != 0——受益者付费
/// 的观测面；S5 起从此计数升级为 per-domain CPU 时长账户）。
pub fn billing_cross_domain() {
    BILLING_CROSS_DOMAIN.fetch_add(1, Ordering::Relaxed);
}

/// S4 跨域消息累计。
#[allow(dead_code)] // S5-b 起遥测环消费
pub fn billing_cross_domain_total() -> u64 {
    BILLING_CROSS_DOMAIN.load(Ordering::Relaxed)
}

// ---- 1.1/S5.11 freeze 遥测（进现有环——不建第二数据库 #45）----

/// S5.11：freeze 成功计数（process_suspend 成功尾）。
pub fn freeze_ok() {
    FREEZE_OK.fetch_add(1, Ordering::Relaxed);
}

/// S5.11：freeze 拒绝计数（谓词不过/token 上限/pager 拒）。
pub fn freeze_busy() {
    FREEZE_BUSY.fetch_add(1, Ordering::Relaxed);
}

/// S5.11：auto-thaw 计数（SuspendToken Drop → thaw）。
pub fn auto_thaw() {
    AUTO_THAW.fetch_add(1, Ordering::Relaxed);
}

pub fn freeze_ok_total() -> u64 { FREEZE_OK.load(Ordering::Relaxed) }
pub fn freeze_busy_total() -> u64 { FREEZE_BUSY.load(Ordering::Relaxed) }
pub fn auto_thaw_total() -> u64 { AUTO_THAW.load(Ordering::Relaxed) }

/// sim-S3（PM-16 §4.4 步3）：深睡降级计数（request_deep_sleep 落 freeze
/// 原语降级路径——PWRDEG `d=` 判据载体，进 freeze 族现有环）。
pub fn note_degrade_freeze() {
    DEGRADE_FREEZE.fetch_add(1, Ordering::Relaxed);
}

/// sim-S3：深睡降级累计（ktest PWRDEG 标记行直读台账）。
pub fn degrade_freeze_total() -> u64 { DEGRADE_FREEZE.load(Ordering::Relaxed) }

static FREEZE_OK: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static FREEZE_BUSY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static AUTO_THAW: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static DEGRADE_FREEZE: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

// ---- am/AM-2 等页停顿遥测（plans/am/design.md §压力信号；进现有环——
// 不建第二数据库 #45。口径 = CNTVCT 原始周期数，同 bench.rs 纪律：TCG 下
// CNTV tick ≈ SLICE_HZ/2 频偏——只作相对/单调判据，绝对阈值定标挂 HDR
// 实测（design AM-2【推】，lmkd 70/700ms 量级仅参考不落码）。记哪三处：
// probe(EL1) FAULT_KEY 睡眠段 / probe_el0 EFAULT_KEYS[slot] 睡眠段 /
// probe_el0 池满 EOVERFLOW_KEY convoy 等待段——AM-01「等页时间 = PSI 等
// 价」判据的 BerryOS 落点，v1 消费者 = 查询面（ktest/faulter 自证）；阈值
// 事件带内出口 = AM-2b 压力 Event 用户位（2026-11-08 提案候选①拍板——
// 见下窗口聚合块）。----

/// AM-2：等页停顿记账（睡前提快照、醒后差值——调用点在 dpg 两臂探针）。
/// max 饱和更新竞态下可能瞬时低估——遥测面可接受（非断言面）。
/// AM-2b 裁决④：+1 窗口累计原子（同窗 fetch_add——判阈/翻卷在 note 点
/// fold 惰性付费，见下窗口聚合块；非压力态零翻卷成本）。
pub fn dpg_stall_note(cyc: u64) {
    DPG_STALL_CYC.fetch_add(cyc, Ordering::Relaxed);
    DPG_STALL_N.fetch_add(1, Ordering::Relaxed);
    DPG_WIN_CYC.fetch_add(cyc, Ordering::Relaxed);
    let mut cur = DPG_STALL_MAX.load(Ordering::Relaxed);
    while cyc > cur {
        match DPG_STALL_MAX.compare_exchange_weak(cur, cyc, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(c) => cur = c,
        }
    }
}

pub fn dpg_stall_cyc_total() -> u64 { DPG_STALL_CYC.load(Ordering::Relaxed) }
pub fn dpg_stall_n_total() -> u64 { DPG_STALL_N.load(Ordering::Relaxed) }
pub fn dpg_stall_max() -> u64 { DPG_STALL_MAX.load(Ordering::Relaxed) }

static DPG_STALL_CYC: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static DPG_STALL_N: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static DPG_STALL_MAX: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

// ---- AM-2b 压力窗口聚合（2026-11-08 提案 §二·候选①主会话裁决）：
// partial 占比判据 Σcyc/W ≥ θ_p（PSI some 等价；θ_p 初值 10%【推，实测
// 定标】），跨阈经 boot 注册的出口回调置系统压力 Event 用户位 1<<40
//（main.rs `pressure_partial_cross`——rx_irq_notify 形写位+SQ 窗唤醒，
// 裁决⑤）；complete（700ms）位登记预留不置位（waiter 深度跟踪后置，
// 裁决②）。翻卷 = note 点惰性（dpg 三计值点已有 cntvct，跨窗才付费）；
// 写者保持内核任务语境（dpg 探针路径），免 event.rs 非 SVC 写者修约
//（裁决④）。窗口长 boot 期按 CNTFRQ 换算周期数（TCG 频偏——禁编译期
// 常量，裁决②）。----

/// 当前窗口长（周期数；0 = boot 接线前——dpg 计值点全在 init 后，fold 快退）。
static DPG_WIN_LEN: AtomicU64 = AtomicU64::new(0);
/// 当前窗口起点（CNTVCT；翻卷时 CAS 推进——胜者折卷）。
static DPG_WIN_START: AtomicU64 = AtomicU64::new(0);
/// 当前窗口 Σcyc（`dpg_stall_note` 同窗 fetch_add——共享单累计、双观察窗
/// 双阈值的省原子形，提案 §二；complete 窗启用后同源续判）。
static DPG_WIN_CYC: AtomicU64 = AtomicU64::new(0);
/// 跨阈出口回调（boot 单线程注册后不变——RX_EV_REF 同款纪律；None 承载
/// 「未接线」态而非伪装 fn）。
static mut PRESSURE_OUTLET: Option<fn()> = None;

/// θ_p 初值 = 10%（裁决②【推，实测定标】；判据式 Σcyc×100 ≥ W×θ_p——
/// 乘法实现免除法，翻卷点才付）。值单源 `berry_billface::THETA_P_PERCENT`
///（W3-Q76——本常量保留为历史注记位，判式已单源外迁）。
const DPG_WIN_THETA_P_PERCENT: u64 = berry_billface::THETA_P_PERCENT;

/// AM-2b：boot 接线——窗口长按 CNTFRQ 换算 + 起点钉当前 + 出口注册
///（main 单线程调，先于 ktest::run 与一切 dpg 计值点）。窗长换算单源
/// `berry_billface::win_len_of`（W3-Q76——`freq×ms/1000` 饱和防溢出）。
pub(crate) fn dpg_win_init(win_ms: u64, freq: u64, now: u64, outlet: fn()) {
    DPG_WIN_LEN.store(berry_billface::win_len_of(freq, win_ms), Ordering::Relaxed);
    DPG_WIN_START.store(now, Ordering::Relaxed);
    // SAFETY: boot 单线程写、先于一切读者（RX_EV_H 口径）。
    unsafe { *core::ptr::addr_of_mut!(PRESSURE_OUTLET) = Some(outlet); }
}

/// 读当前窗口长（ktest 测毕还原 boot 换算值用——换算公式单源在本模块）。
#[inline]
pub(crate) fn dpg_win_len() -> u64 {
    DPG_WIN_LEN.load(Ordering::Relaxed)
}

/// AM-2b：note 点惰性翻卷（dpg 三计值点 note 后调，`now` = 该点 cntvct）。
/// 未跨窗快退（非压力态零翻卷成本）；跨窗以起点 CAS 收敛并发折卷（败者
/// 即返——Σ 由胜者 swap 清零、判阈由胜者独占）。边界诚实近似：翻卷前夜
/// note 进本的 cyc 记旧窗账（telemetry 级可接受，同 DPG_STALL 族 Relaxed
/// 口径）；静默窗推迟到下一 note 才折卷 = 只在压力持续（note 不断流）时
/// 通知及时（提案 §二迟滞论证）。
pub(crate) fn dpg_stall_fold(now: u64) {
    let len = DPG_WIN_LEN.load(Ordering::Relaxed);
    if len == 0 {
        return; // boot 接线前（不可达——计值点全在 init 后，防御快退）
    }
    let start = DPG_WIN_START.load(Ordering::Relaxed);
    if now.wrapping_sub(start) < len {
        return; // 未跨窗——非压力态快退
    }
    if DPG_WIN_START
        .compare_exchange(start, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return; // 并发折卷败者（单核抢占点下面——胜者已清 Σ/判阈）
    }
    let sum = DPG_WIN_CYC.swap(0, Ordering::Relaxed);
    // θ_p 占比判据（×100 免除法；saturating_mul 防多 waiter Σ>W 病态面
    //——提案 §二「全局 Σ 分不清并发 waiter 数」同源）。折卷判定单源
    // `berry_billface::fold_step`（W3-Q76 外迁——快退/跨窗/θ_p 纯投影，
    // host 钉板）；CAS 胜者独占判阈执行。
    let w = berry_billface::WinState { len, start, sum };
    if let berry_billface::FoldStep::Roll { fire: true, .. } =
        berry_billface::fold_step(now, w)
    {
        // SAFETY: boot 注册后不变（只读）；未注册 = 未接线（不可达——
        // ktest 与 dpg 计值点均在 boot 接线后，防御跳过）。
        if let Some(f) = unsafe { *core::ptr::addr_of!(PRESSURE_OUTLET) } {
            f();
        }
    }
}

// ---- AM-2b ktest 注入口（#[cfg] 不适用——ktest 与本体同 crate 直调；
// pub(crate) + 调用点仅 ktest = 非测试面零成本。注入走 DPG_WIN_CYC 专用
// 累计、不经 `dpg_stall_note`——E3g 台账零态不变量不污染）----

/// 合成窗口：钉窗长/起点并清 Σ（测毕以 boot 换算值还原——`dpg_win_len`
/// 存底）。
#[inline]
pub(crate) fn dpg_win_ktest_setup(len: u64, start: u64) {
    DPG_WIN_LEN.store(len, Ordering::Relaxed);
    DPG_WIN_START.store(start, Ordering::Relaxed);
    DPG_WIN_CYC.store(0, Ordering::Relaxed);
}

/// 注入窗口累计（合成序列——真路径由 `dpg_stall_note` 的 fetch_add 走
/// 同一槽位）。
#[inline]
pub(crate) fn dpg_win_ktest_inject(cyc: u64) {
    DPG_WIN_CYC.fetch_add(cyc, Ordering::Relaxed);
}

static BILLING_CROSS_DOMAIN: core::sync::atomic::AtomicU64 =
    core::sync::atomic::AtomicU64::new(0);

// ---- 1.1/S4-b：per-domain CPU 时长账户（区间计费法）----

/// S4-b / Wave 2D 修复：原 2 核定容 + `cpu_id() & 1` 在 >=4 核 SMP 上 CPU 2/3 会静默覆写
/// CPU 0/1 的域计费时间戳；Wave 2D 扩至 16 核并按 `min(15)` 钳位；2026-12-10
/// 全槽化起槽数单源 `PERCPU_SLOTS`（`.min()` 留作野核号护栏——32 槽下不再
/// 有核共写一槽）。
pub const BILLING_CPUS: usize = berry_sched::PERCPU_SLOTS;
pub static BILLING_RECV_DOMAIN: [core::sync::atomic::AtomicU64; BILLING_CPUS] = [
    const { core::sync::atomic::AtomicU64::new(0) }; BILLING_CPUS];
pub static BILLING_RECV_VCT: [core::sync::atomic::AtomicU64; BILLING_CPUS] = [
    const { core::sync::atomic::AtomicU64::new(0) }; BILLING_CPUS];

/// 当前 CPU 的计费槽索引（全槽，零跨核槽覆写）。
#[inline]
pub fn billing_slot() -> usize {
    (berry_hal_aarch64::smp::cpu_id() as usize).min(BILLING_CPUS - 1)
}

/// 账户表容量（v1 目标 ≤4 deadline 进程 + fair 域——8 槽余量）。值单源
/// `berry_billface::BILLING_SLOTS`（W3-Q76；ktest BL-OVF 仍钉 8 值执法）。
pub const BILLING_SLOTS: usize = berry_billface::BILLING_SLOTS;

/// 账户槽：`(domain_id, cpu_ns)` 对——domain_id=0 = 空槽。
static BILLING_DOMAINS: [core::sync::atomic::AtomicU64; BILLING_SLOTS] = [
    const { core::sync::atomic::AtomicU64::new(0) }; BILLING_SLOTS];
static BILLING_CPU_NS: [core::sync::atomic::AtomicU64; BILLING_SLOTS] = [
    const { core::sync::atomic::AtomicU64::new(0) }; BILLING_SLOTS];

/// S4-b：向域账户充 CPU 时长（ns）。域不存在 → 新槽；表满 → 最小槽覆写
///（v1 诚实取舍：满表时牺牲最冷域，不静默丢账）。分派判序单源
/// `berry_billface::charge_step`（W3-Q76 外迁——槽查找/抢占/覆写三态纯
/// 投影，host 钉板）；本面只留原子执行臂。
pub fn billing_charge(domain_id: u64, ns: u64) {
    use core::sync::atomic::Ordering;
    use berry_billface::{charge_step, ChargeStep};
    // CAS 竞态收敛循环：Claim 败者（他人先占）以新快照重走分派——收敛
    // 三态（Accrue/新 Claim/Overwrite），界 = 表容量（快照有限域）。
    loop {
        // 原子表快照（分派纯函数入参——W3-Q24 纯结构投影同款）。
        let mut ds = [0u64; BILLING_SLOTS];
        let mut cs = [0u64; BILLING_SLOTS];
        for i in 0..BILLING_SLOTS {
            ds[i] = BILLING_DOMAINS[i].load(Ordering::Relaxed);
            cs[i] = BILLING_CPU_NS[i].load(Ordering::Relaxed);
        }
        match charge_step(domain_id, ns, &ds, &cs) {
            ChargeStep::SkipZero => return,
            ChargeStep::Accrue { slot } => {
                BILLING_CPU_NS[slot].fetch_add(ns, Ordering::Relaxed);
                return;
            }
            ChargeStep::Claim { slot } => {
                // 空槽 → 抢占（CAS 防双占；败者重走分派）。
                if BILLING_DOMAINS[slot]
                    .compare_exchange(0, domain_id, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
                {
                    BILLING_CPU_NS[slot].fetch_add(ns, Ordering::Relaxed);
                    return;
                }
                // 败者：快照已变，重走。
            }
            ChargeStep::Overwrite { slot } => {
                // 表满 → 覆写最小账户（诚实取舍，防静默丢账）。
                BILLING_DOMAINS[slot].store(domain_id, Ordering::Relaxed);
                BILLING_CPU_NS[slot].store(ns, Ordering::Relaxed);
                return;
            }
        }
    }
}

/// S4-b：查询域账户（`Some(ns)` / None = 无账户）。查表律单源
/// `berry_billface::domain_total`（W3-Q76——首命中槽投影）。
pub fn billing_domain_total(domain_id: u64) -> Option<u64> {
    use core::sync::atomic::Ordering;
    let mut ds = [0u64; BILLING_SLOTS];
    let mut cs = [0u64; BILLING_SLOTS];
    for i in 0..BILLING_SLOTS {
        ds[i] = BILLING_DOMAINS[i].load(Ordering::Relaxed);
        cs[i] = BILLING_CPU_NS[i].load(Ordering::Relaxed);
    }
    berry_billface::domain_total(domain_id, &ds, &cs)
}

/// S4-b：按槽索引查询（telemetry 打印面——非零槽遍历）。
pub fn billing_slot_at(i: usize) -> (u64, u64) {
    use core::sync::atomic::Ordering;
    (
        BILLING_DOMAINS[i].load(Ordering::Relaxed),
        BILLING_CPU_NS[i].load(Ordering::Relaxed),
    )
}

/// 记一次跳数帽拒绝（recv 结算 slowpath）。
pub fn intent_hop_capped_inc() {
    INTENT_HOP_CAPPED.fetch_add(1, Ordering::Relaxed);
}

/// 记一次时间帽拒绝（send 快照降级 / recv 结算拒传播）。
pub fn intent_budget_capped() {
    INTENT_BUDGET_CAPPED.fetch_add(1, Ordering::Relaxed);
}

/// 借入生效累计。
pub fn intent_borrows() -> u64 {
    INTENT_BORROWS.load(Ordering::Relaxed)
}

/// 跳数帽累计。
pub fn intent_hop_capped_total() -> u64 {
    INTENT_HOP_CAPPED.load(Ordering::Relaxed)
}

/// 时间帽累计。
pub fn intent_budget_capped_total() -> u64 {
    INTENT_BUDGET_CAPPED.load(Ordering::Relaxed)
}

// ---- W3-Q6：intent 档位计数/通胀计数（`berry-itally` 单源——档位直方 +
// inflate 数学的语义面在 crate，此处只装静态表与写点；advisor.py F6 摘要
// 行族的消费面 = main.rs tele_dump 的 `tele: intent_tally` 行）----

/// 档位计数静态表（六槽值直索引；写点 recv 结算 slowpath 单写者，读点
/// tele_dump 锁窗外安全——计数器族先例同款）。
static INTENT_TALLY: berry_itally::IntentTally = berry_itally::IntentTally::NEW;

/// 记一次 recv 结算（Own/Borrowed 皆记档位分布；借入另累通胀——写点在
/// `syscall.rs` 结算 slowpath，`berry_itally::record` 纯投影后打原子）。
pub fn intent_settle_note(declared: u8, effective: u8) {
    INTENT_TALLY.note_settle(declared, effective);
}

/// 档位计数表只读引用（tele_dump 行装配用——`tally_line` 快照在锁窗内
/// 一次取走，非热路径）。
pub fn intent_tally() -> &'static berry_itally::IntentTally {
    &INTENT_TALLY
}


// ---- 4-4 IPC fastpath/slowpath 计数器（`IPC设计.md` §7——快/慢路配比的
// 可观测信号；IRQ 屏蔽路径静态计数，零分配）。S-2 I50 起原子化（同上：
// 写点锁窗内单写者，读点锁窗外安全）----

/// 记一次 fastpath 命中（64B 本核分片，零跨核缓存行乒乓）。
pub fn ipc_fast_hit() {
    CPU_TEL_SHARDS[tel_cpu_shard()]
        .ipc_fast_hits
        .fetch_add(1, Ordering::Relaxed);
}

/// 记一次 slowpath（64B 本核分片）。
pub fn ipc_fast_miss() {
    CPU_TEL_SHARDS[tel_cpu_shard()]
        .ipc_fast_misses
        .fetch_add(1, Ordering::Relaxed);
}

/// 记一次直切（64B 本核分片）。
pub fn ipc_direct_switch() {
    CPU_TEL_SHARDS[tel_cpu_shard()]
        .ipc_direct
        .fetch_add(1, Ordering::Relaxed);
}

/// fastpath 命中累计（聚合全槽分片）。
pub fn ipc_fast_hits() -> u64 {
    CPU_TEL_SHARDS
        .iter()
        .map(|s| s.ipc_fast_hits.load(Ordering::Relaxed))
        .sum()
}

/// slowpath 累计（聚合全槽分片）。
pub fn ipc_fast_misses() -> u64 {
    CPU_TEL_SHARDS
        .iter()
        .map(|s| s.ipc_fast_misses.load(Ordering::Relaxed))
        .sum()
}

/// 直切累计（聚合全槽分片）。
pub fn ipc_direct_total() -> u64 {
    CPU_TEL_SHARDS
        .iter()
        .map(|s| s.ipc_direct.load(Ordering::Relaxed))
        .sum()
}

// ---- consent 审批事件词汇预留（`AI同意面设计-v1.0.md` §2 审计层事件词汇
// + §5 先落件一；trace `consent` 类别 = 可观测性 §2 类别表 add-only 扩一，
// 现有七类不动）。**v1 词汇预留无消费者**——纯 u8 常量先行定型（ABI 形状
// day-one 纪律），环与消费面按可观测性 §7 阶段走；事件面 v2 随
// berry-launcher 审批 UI（钩子一 SET_POLICY 委托面）落地，同意面计数组
//（P1-a 四计数同形）届时同刀，不随本次词汇先行。设计事件名小写蛇形
//（request/approve/decline/expire/ran_anyway），按仓内常量惯例（大写蛇形
// + 域前缀，对齐 [`REASON_SIGNALED`]/[`WAKE_SRC_*`]）适配为
// `CONSENT_EV_*`，逐常量 doc 注释映射回设计名；0 留哨兵（0 不进环，同
// [`REASON_SIGNALED`] 起值惯例）。----

/// 审批请求（设计名 `request`，§2 钩子二拦截步）：越档动作进 Pending
///（绝不先跑），审批单达 UI。
#[allow(dead_code)] // v1 词汇预留无消费者——v2 随 berry-launcher 审批 UI 落地
pub const CONSENT_EV_REQUEST: u8 = 1;
/// 审批通过（设计名 `approve`，§2 执行段）：批准后以原参数重放执行。
#[allow(dead_code)] // 同上——v1 词汇预留无消费者
pub const CONSENT_EV_APPROVE: u8 = 2;
/// 审批拒绝（设计名 `decline`，§2 执行段）：不执行 + notice 补达。
#[allow(dead_code)] // 同上——v1 词汇预留无消费者
pub const CONSENT_EV_DECLINE: u8 = 3;
/// 审批过期（设计名 `expire`，§2 审批异步段）：Pending TTL 失效（Veda
/// 180s 只借「有时效」语义，定值随实施裁定）。
#[allow(dead_code)] // 同上——v1 词汇预留无消费者
pub const CONSENT_EV_EXPIRE: u8 = 4;
/// 事后告知（设计名 `ran_anyway`，§2 执行段）：已启动动作被打断后跑完
/// 不假装没发生（RanAnyway 语义）。
#[allow(dead_code)] // 同上——v1 词汇预留无消费者
pub const CONSENT_EV_RAN_ANYWAY: u8 = 5;

// ---- 0x84 op=1：memstat 定长快照装配（遥测 v3 首件——`docs/可观测性设计-v1.3.md`
// §3；RAM 五域读点，bsh free 消费。形状与 op 常量单源 = berry-telface
// [`MemstatRec`]/`TELEMETRY_OP_MEMSTAT`；双族环快照 op=2 已落地——见文件尾
// 环快照装配段）----

/// memstat 快照装配（0x84 op=1——`syscall.rs` 派发臂唯一消费方）：mm 三元组
/// 经 [`crate::mm::memstat_frame_counts`] 单闭包一致窗背靠背取（total/
/// reserved/alloc 同一分配器借用窗），`free` 读点派生 total − reserved −
/// alloc——恒等式按构造闭合（零第二记账源）；`committed` 独立窗取
/// [`crate::vmo::committed_pages`] 聚合原子（与 alloc 分窗读，运行窗两者
/// 无恒等式——静止窗恒 committed ≤ alloc）。
pub(crate) fn memstat_snapshot() -> MemstatRec {
    let (total, reserved, alloc) = crate::mm::memstat_frame_counts();
    MemstatRec {
        total_pages: total as u64,
        reserved_pages: reserved as u64,
        alloc_pages: alloc as u64,
        // saturating 纯防御：结构不变量（total ≥ reserved+alloc）下不触发。
        free_pages: (total as u64)
            .saturating_sub(reserved as u64)
            .saturating_sub(alloc as u64),
        committed_pages: crate::vmo::committed_pages() as u64,
    }
}

// ---- 0x84 op=2：双族环历史快照装配（环读口刀——`syscall.rs` 派发臂唯一
// 消费方；形状/常量单源 berry-telface `RingsHdrV1`/`RingSegV1`；一致性
// 语义 = 逐环一致＋尽力一致〔G6〕）----

/// 切换环快照读窗：`cpu` 环整段旧→新逐条 LE 编码拷入 `out`，返回
/// `(实拷条数, 该环 total)`。
///
/// seqlock **单版本窗整块拷**（裁决 5）：每轮 Acquire 读 seq（odd 计一次
/// 重试）→ 读 total/head → [`fill_span`] 定 `(count, start)` → count 条按
/// `recs[(start+i)%RING_LEN]` 旧→新拷入（cap = `out.len()/24` **整条粒度
/// 截尾**）→ fence(Acquire) → 复检 seq 不变即成立；重试上界 64 次
/// （`wake_acct_conserved` 同数先例——仓内稳定窗纪律单一数），超界**段级
/// 诚实降级** `(0, 末轮 best-effort total)`——klog 臂「读窗不稳跳环」
/// 同款不占锁死等：保证前进（免 EAGAIN 重试风暴），降级可由
/// `total>0 ∧ count==0` 判、环安静由 `total==0` 判。
///
/// 协议逐行镜像 [`SwitchRings::read_at`] 的 fence/复检序（S-3c seqlock 纪律
/// ——窗内 fence 序漂移 = 撕裂数据进 ABI）。与它的域界：`read_at` 是按写序号
/// 取单条的读者（watchdog 现役面）；本函数是带上界整段读者
/// （op=2 快照专用）。活锁数学：写方限本核，读者 syscall 期间本核切换环
/// 结构性静止（切换写点在切换路径），竞态面 = 对侧核环＋本核唤醒环 IRQ
/// 语境两处，单次撞窗概率 p 下 64 连撞 = p^64——上界使活锁结构性不存在。
pub(crate) fn ring_snap_into(cpu: usize, out: &mut [u8]) -> (u32, u64) {
    let r = &SWITCH_RINGS[cpu];
    let rec_size = core::mem::size_of::<SwitchRec>();
    let cap = out.len() / rec_size;
    // 64 轮全见 odd 的溢出形态也保住 total>0 降级签名（G6 三态可区分不塌缩成空态）。
    let mut last_total = r.total.load(Ordering::Relaxed);
    for _ in 0..64 {
        let s1 = r.seq.load(Ordering::Acquire);
        if s1 & 1 == 1 {
            continue; // 写方在窗内——计一次重试
        }
        let total = r.total.load(Ordering::Relaxed);
        let head = r.head.load(Ordering::Relaxed);
        last_total = total;
        let (count, start) = berry_telface::ringmerge::fill_span(total, head, RING_LEN);
        let n = count.min(cap); // 整条粒度截尾（余量尽——返回值自证）
        for i in 0..n {
            let rec = r.read_slot((start + i) % RING_LEN);
            let off = i * rec_size;
            out[off..off + 8].copy_from_slice(&rec.vct.to_le_bytes());
            out[off + 8..off + 12].copy_from_slice(&rec.prev.to_le_bytes());
            out[off + 12..off + 16].copy_from_slice(&rec.next.to_le_bytes());
            out[off + 16] = rec.kind;
            out[off + 17] = rec.idle_next as u8;
            out[off + 18..off + 24].copy_from_slice(&rec._pad);
        }
        fence(Ordering::Acquire); // 槽读不得后移过复检
        let s2 = r.seq.load(Ordering::Relaxed);
        if s1 == s2 {
            return (n as u32, total);
        }
    }
    (0, last_total) // 降级：count=0 而 total 照出（段级诚实弃）
}

/// 唤醒环快照读窗（同 [`ring_snap_into`] 协议——rec 32B 七域）。
pub(crate) fn wake_ring_snap_into(cpu: usize, out: &mut [u8]) -> (u32, u64) {
    let r = &WAKE_RINGS[cpu];
    let rec_size = core::mem::size_of::<WakeRec>();
    let cap = out.len() / rec_size;
    let mut last_total = r.total.load(Ordering::Relaxed);
    for _ in 0..64 {
        let s1 = r.seq.load(Ordering::Acquire);
        if s1 & 1 == 1 {
            continue; // 写方在窗内——计一次重试
        }
        let total = r.total.load(Ordering::Relaxed);
        let head = r.head.load(Ordering::Relaxed);
        last_total = total;
        let (count, start) = berry_telface::ringmerge::fill_span(total, head, WAKE_RING_LEN);
        let n = count.min(cap); // 整条粒度截尾（余量尽——返回值自证）
        for i in 0..n {
            let rec = r.read_slot((start + i) % WAKE_RING_LEN);
            let off = i * rec_size;
            out[off..off + 8].copy_from_slice(&rec.vct.to_le_bytes());
            out[off + 8..off + 16].copy_from_slice(&rec.since_vct.to_le_bytes());
            out[off + 16..off + 24].copy_from_slice(&rec.wait_obj.to_le_bytes());
            out[off + 24..off + 28].copy_from_slice(&rec.task_id.to_le_bytes());
            out[off + 28] = rec.reason;
            out[off + 29] = rec.source;
            out[off + 30..off + 32].copy_from_slice(&rec._pad);
        }
        fence(Ordering::Acquire); // 槽读不得后移过复检
        let s2 = r.seq.load(Ordering::Relaxed);
        if s1 == s2 {
            return (n as u32, total);
        }
    }
    (0, last_total) // 降级：count=0 而 total 照出（段级诚实弃）
}

/// op=2 快照头装配（v1 轻头——version/hdr_bytes/cntfrq/几何三元组；零
/// static 状态〔generation 已砍，裁决 3 记档〕）。cntfrq 是消费方 vct→ns
/// 换算唯一源（公约 5 归消费方但因子内核给——防硬编码伪 ABI）。
/// Wave 2BP 起 `ring_cpus` 恒写 V1 ABI 冻结值 2（内部其余槽只写不导，
/// 全域读口走 op=7 / [`rings_hdr_v2`]）。
pub(crate) fn rings_hdr() -> berry_telface::RingsHdrV1 {
    berry_telface::RingsHdrV1 {
        version: berry_telface::RINGS_SNAP_VER,
        hdr_bytes: core::mem::size_of::<berry_telface::RingsHdrV1>() as u32,
        cntfrq: berry_hal_aarch64::timer::cntfrq(),
        ring_len: RING_LEN as u64,
        ring_cpus: RING_SNAP_CPUS_V1 as u64,
    }
}

/// op=7 快照头装配（V2——布局与 V1 同形、`version=2`、`ring_cpus=16`；
/// 导出前 16 环——V2 ABI 冻结，`ring_cpus` 写 `TELEMETRY_RINGS_V2_CPUS`
/// 而非内部槽数 `NCPUS`：2026-12-10 全槽化后内部 32 槽，16..31 号环只写
/// 不导，全域导出须另开 op 值）。cntfrq 语义同 [`rings_hdr`]。
pub(crate) fn rings_hdr_v2() -> berry_telface::RingsHdrV1 {
    berry_telface::RingsHdrV1 {
        version: berry_telface::RINGS_SNAP_VER_V2,
        hdr_bytes: core::mem::size_of::<berry_telface::RingsHdrV1>() as u32,
        cntfrq: berry_hal_aarch64::timer::cntfrq(),
        ring_len: RING_LEN as u64,
        ring_cpus: berry_telface::TELEMETRY_RINGS_V2_CPUS as u64,
    }
}

// ---- ktest 种子口（op=2 环快照对拍专用——**仅 ktest 静止窗合法**
// （`ktest::run` 先于 `telemetry::init`〔main.rs :1007 < :1140〕：钩子未
// 注册、各环零写者零并发——test_loadgen 手驱先例族）；生产路径禁调。
// 种子直写补齐「空窗 ktest 只能测头」的结构性缺口（裁决 8）；用毕必须
// [`ktest_reset_rings`] 清零——封堵种子对 G1.5 双形态断言（off 臂
// total()==0 真空执法/on 臂断言基线）的污染（K4）。----

/// 种子直写：`cpu` 切换环按写入序灌 `recs`（`recs.len()` 可 > RING_LEN
/// ——模拟顺序覆写 wrap），同步 head/total。seq 保持 even 不动——静止窗
/// 无写者，种子即稳定版本（无需开写窗）。
pub(crate) fn ktest_seed_switch(cpu: usize, recs: &[SwitchRec]) {
    let r = &SWITCH_RINGS[cpu];
    for (i, rec) in recs.iter().enumerate() {
        r.write_slot(i % RING_LEN, *rec);
    }
    r.head.store(recs.len() % RING_LEN, Ordering::Relaxed);
    r.total.store(recs.len() as u64, Ordering::Release);
}

/// 种子直写：`cpu` 唤醒环（同 [`ktest_seed_switch`] 协议）。
pub(crate) fn ktest_seed_wake(cpu: usize, recs: &[WakeRec]) {
    let r = &WAKE_RINGS[cpu];
    for (i, rec) in recs.iter().enumerate() {
        r.write_slot(i % WAKE_RING_LEN, *rec);
    }
    r.head.store(recs.len() % WAKE_RING_LEN, Ordering::Relaxed);
    r.total.store(recs.len() as u64, Ordering::Release);
}

/// 种子清零：各环（全部 `NCPUS` 槽 × 2 族）恢复 `new()` 初值（recs 清零/
/// head=0/total=0/seq 归 0）
/// ——种子用毕即清（K4）；清零后 boot 真数据从初值累计，语义零漂移。
pub(crate) fn ktest_reset_rings() {
    for r in &SWITCH_RINGS {
        r.reset();
    }
    for r in &WAKE_RINGS {
        r.reset();
    }
}

// ---- 0x84 op=3：WakeSrc 槽表纯镜像快照装配（槽表读口刀——`syscall.rs`
// 派发臂唯一消费方；形状/常量单源 berry-telface `WsrcHdrV1`/`WakeSrcRecV1`
//（M1 cross-const assert 与本文件原子壳锁步）；一致性语义 = 逐槽逐字段
// 独立原子读、非一致快照〔G6——wake_src_snapshot 先例扩全表〕）----

/// WakeSrc 槽表全表纯镜像快照装配（0x84 op=3）。`stage` 装配缓冲、
/// `limit` = 用户 len 与满载容量的 min（syscall 侧传入）；返回实写字节
/// 数 = 40 头 ＋ 行数×64（≥40 头自证）。
///
/// **装配序双不变式**（裁决 4——序漂移即破，注释执法）：
/// ① N 先读（`WAKE_ACCT_N` Acquire——`wake_acct_conserved` 读序同款）：
///    写序「槽先、N 末位 Release」的读者侧对偶 ⇒ 瞬态恒 **Σ行wakes ≥
///    acct_n**（一次广播可醒任意多任务，不做固定差值帽）。
/// ② 逐槽 0..行数 字段独立 Relaxed 读（`wake_src_snapshot` 逐槽先例扩
///    全表）→ 平数据镜像行 LE 落 stage 行区。行数 = min(128,
///    (limit−40)/64)——**整行粒度截尾**（半行结构性写不出，返回值自证）。
/// ③ `now_vct` 行读毕后取（CNTVCT 单调律 ⇒ 头锚 **≥ 任一行内时戳**——
///    消费方区间分母可安全夹上界）。
/// ④ 头最后装配落笔 offset 0（op=2 头最后落笔判例）。
///
/// **一致性契约（G6——诚实非一致快照）**：单调族（wakes/irq_count/
/// no_waiter fetch_add、first_ts fetch_min、last_ts fetch_max、flags
/// fetch_or、merge_hal 单调 store）中途读恒得某个真实持过的值，无回退
/// 无撕裂；非单调族（last_woken_id/last_ack_ts 定宽 store）可旧可新不
/// 撕；**跨字段错位可能**（wakes 新于 last_ts 等）——差分只许用单调族。
/// 全记录一致窗不承诺（挂账维持）。读口零写：不并账不重试不设窗
///（`wake_src_merge_hal` 不进装配——G1.5 语义零漂移）。trace_off 无
/// 特判表照出：on_wake 槽写与 N 递增都在 trace_off 早退之前（计数器族
/// 不随关），双 trace 态皆真数据无空头形。
pub(crate) fn wsrc_table_snap_into(stage: &mut [u8], limit: usize) -> usize {
    let hdr_len = core::mem::size_of::<berry_telface::WsrcHdrV1>();
    let rec_len = core::mem::size_of::<berry_telface::WakeSrcRecV1>();
    // ① 独立总账 N 先读（Acquire——写序槽先、N 末位 Release 的读者侧
    //    对偶：瞬态恒 Σ行wakes ≥ N）。
    let acct_n = WAKE_ACCT_N.load(Ordering::Acquire);
    // ② 逐槽逐字段独立 Relaxed 读 → 平数据镜像行；行数整行粒度截尾。
    let rows = WAKE_SRC_SLOTS.min(limit.saturating_sub(hdr_len) / rec_len);
    for src in 0..rows {
        let s = &WAKE_SRC_TABLE[src];
        let row = berry_telface::WakeSrcRecV1 {
            wakes: s.wakes.load(Ordering::Relaxed),
            irq_count: s.irq_count.load(Ordering::Relaxed),
            no_waiter: s.no_waiter.load(Ordering::Relaxed),
            first_ts: s.first_ts.load(Ordering::Relaxed),
            last_ts: s.last_ts.load(Ordering::Relaxed),
            last_ack_ts: s.last_ack_ts.load(Ordering::Relaxed),
            last_woken_id: s.last_woken_id.load(Ordering::Relaxed),
            flags: s.flags.load(Ordering::Relaxed),
            // 冻结保留域恒 0（普通字节非原子、无写点——编解码垫区写零）。
            ts_domain: s.ts_domain,
            _pad: [0; 5],
        };
        let mut rbuf = [0u8; core::mem::size_of::<berry_telface::WakeSrcRecV1>()];
        berry_telface::wsrc_row_write(&row, &mut rbuf);
        let off = hdr_len + src * rec_len;
        stage[off..off + rec_len].copy_from_slice(&rbuf);
    }
    // ③ now_vct 行读毕后取（CNTVCT 单调律 ⇒ 头锚 ≥ 任一行内时戳）。
    let now_vct = berry_hal_aarch64::timer::cntvct();
    // ④ 头最后装配落笔 offset 0。
    let h = berry_telface::WsrcHdrV1 {
        version: berry_telface::WSRC_SNAP_VER,
        hdr_bytes: hdr_len as u32,
        slots: WAKE_SRC_SLOTS as u32,
        rec_size: rec_len as u32,
        // cntfrq 同刻读：vct→ns 换算唯一源（rings 头同款）。
        cntfrq: berry_hal_aarch64::timer::cntfrq(),
        now_vct,
        wake_acct_n: acct_n,
    };
    let mut hbuf = [0u8; core::mem::size_of::<berry_telface::WsrcHdrV1>()];
    berry_telface::wsrc_hdr_write(&h, &mut hbuf);
    stage[..hdr_len].copy_from_slice(&hbuf);
    hdr_len + rows * rec_len
}

// ---- ktest 助手（op=3 槽表对拍专用——**仅 ktest 静止窗合法**（`ktest::run`
// 先于 `berry_sched::init`/`telemetry::init`：on_wake 钩子未注册＋boot
// DAIF 屏蔽到达点结构性不可达——main.rs 时序 :1007 < :1128 < :1140）；
// 生产路径禁调。槽播种零新口：`WAKE_SRC_TABLE` pub static 字段全 pub 直
// 原子 store 即可达——与 op=2 环种子口的差异：表已 pub、唯 N 私有，故
// 助手只有 N 播种与全表清零两件）----

/// 独立总账播种（ktest 自算 Σ 播种对拍——`WAKE_ACCT_N` 私有故立此口）。
/// Release 与生产写序同纪律（N 末位 Release）。
pub(crate) fn ktest_wake_acct_set(n: u64) {
    WAKE_ACCT_N.store(n, Ordering::Release);
}

/// 全表清零：128 槽逐原子字段恢复 `WakeSrcRec::new()` 初值＋N 归 0（种子
/// 用毕即清——K4；封堵种子对 G1.5 双形态断言面与 WSRC-K 的污染，清零后
/// boot 真数据从初值累计，语义零漂移）。ts_domain/`_pad` 是 v1 冻结恒 0
/// 普通字节（无写点、经非 mut static 无合法写路径）——结构性恒初值，清零
/// 面如实不含。
pub(crate) fn ktest_reset_wsrc() {
    for slot in WAKE_SRC_TABLE.iter() {
        slot.wakes.store(0, Ordering::Relaxed);
        slot.irq_count.store(0, Ordering::Relaxed);
        slot.no_waiter.store(0, Ordering::Relaxed);
        slot.first_ts.store(u64::MAX, Ordering::Relaxed);
        slot.last_ts.store(0, Ordering::Relaxed);
        slot.last_ack_ts.store(0, Ordering::Relaxed);
        slot.last_woken_id.store(0, Ordering::Relaxed);
        slot.flags.store(0, Ordering::Relaxed);
    }
    WAKE_ACCT_N.store(0, Ordering::Release);
}

// ---- op=4 全体在役任务快照装配（进程账读口 op4 刀）----

/// [`ProcStatRecV1`] 的 `state` 序数（0=Ready/1=Running/2=Blocked/3=Exited
/// ——Exited 瞬态在 REAPQ 不在三并集面，保留枚举完备）。
fn procstat_state_code(s: TaskState) -> u8 {
    match s {
        TaskState::Ready => 0,
        TaskState::Running => 1,
        TaskState::Blocked => 2,
        TaskState::Exited => 3,
    }
}

/// op=4 快照装配（[`berry_telface::ProcStatHdrV1`] 40B 头＋定宽 40B
/// [`berry_telface::ProcStatRecV1`] 行×行数动态）：[`berry_sched::
/// for_each_inflight_task`] 任务集三并集遍历（SLEEPQ→RQ0→RQ1→… 全部 RQ 槽，
/// 确定性序）
/// →行落 stage → `now_vct` 行读毕后取 → 头最后装配落笔 offset 0 → 返回
/// 40+rows×40（≥40 头自证）。
///
/// **装配序**（M1）：① 逐任务 seen 全计；行落条件 = 已落行数 <
/// [`berry_telface::PROCSTAT_ROWS_CAP`] ∧ limit 余量整行（整行粒度截尾
/// ——半行结构性写不出）；rows=min(seen, (limit−40)/40, 128)。②
/// `now_vct` 行读毕后取（头锚时序——wsrc 判例）。③ 头最后落笔（op=2 头
/// 最后落笔判例）。④ 返回 40+rows×40。不重试不设窗（读口零写、包络窗
/// 内全冻结）。
///
/// **一致性契约（G6——同窗一致快照，0x84 族首例）**：调用契约 = SQ＋全部
/// 在线 RQ 环＋KL 的包络窗（0x84 SVC 入口 SQ_RQ_TABLE 类终态正序预取——
/// 件二十二起在线环升序全取）内行集
/// 与行内字段同窗定型——强于 op=2 逐环一致/op=3 逐字段非一致。计数器族
/// Relaxed 读（统计信号无序角色——四锁窗内无并发写者，值即冻结真值）。
/// **在跑段未结算 = cpu_ticks 诚实上界**：对核 EL0 在跑任务的本段时长
/// 未入账（切出侧才结算——差分消费单调自愈，同 op=3 now_vct≥行时戳
/// 家族的诚实语义）。trace_off 双态同值（计数器族常开——无空头形无数
/// 值差）。Exited（REAPQ 瞬态）与 idle/park 语境（无 TCB）不在面。
/// 截尾契约 = 余量整 40B 行分、不足一行即止，头 rows=实发行数、
/// seen=遍历命中数——**seen>rows 即截断**（帽 128 满载 5160B；「截断的
/// 表是谎言表」对冲 = seen 恒真）。
pub(crate) fn procstat_snap_into(stage: &mut [u8], limit: usize) -> usize {
    let hdr_len = core::mem::size_of::<berry_telface::ProcStatHdrV1>();
    let rec_len = core::mem::size_of::<berry_telface::ProcStatRecV1>();
    // 行帽 = 常量帽 ∧ limit 余量整行（stage 容量 = TELEMETRY_PROCSTAT_MAX
    // 恰容满载——调用方 limit 已夹）。
    let row_cap =
        berry_telface::PROCSTAT_ROWS_CAP.min(limit.saturating_sub(hdr_len) / rec_len);
    let mut seen: usize = 0;
    let mut rows: usize = 0;
    // ① 三并集遍历装配（回调只读——for_each_inflight_task 契约面）。
    berry_sched::for_each_inflight_task(|t| {
        seen += 1;
        if rows < row_cap {
            let mut comm = [0u8; 8]; // 零垫截 8（psproto NAME_MAX=8 同帽）
            let n = t.name.len().min(8);
            comm[..n].copy_from_slice(&t.name[..n]);
            let row = berry_telface::ProcStatRecV1 {
                comm,
                name_id: name_id(t.name),
                state: procstat_state_code(t.state),
                // kern = 内核任务判定（proc_tag==0 ∧ pinned==0——语义归
                // 内核 crate，此处只按可观测设计 §3 的既定判据镜像）。
                kern: (t.proc_tag == 0 && t.pinned == 0) as u8,
                home_cpu: t.home_cpu,
                intent: t.intent_effective,
                cpu_ticks: t.cpu_ticks.load(Ordering::Relaxed),
                switches: t.switches.load(Ordering::Relaxed),
                wakes: t.wakes.load(Ordering::Relaxed),
            };
            let mut rbuf = [0u8; core::mem::size_of::<berry_telface::ProcStatRecV1>()];
            berry_telface::procstat_row_write(&row, &mut rbuf);
            let off = hdr_len + rows * rec_len;
            stage[off..off + rec_len].copy_from_slice(&rbuf);
            rows += 1;
        }
    });
    // ②③ 头最后装配落笔 offset 0（now_vct 行读毕后取；cntfrq 同刻读——
    // vct→ns 换算唯一源）。
    let h = berry_telface::ProcStatHdrV1 {
        version: berry_telface::PROCSTAT_SNAP_VER,
        hdr_bytes: hdr_len as u32,
        rec_size: rec_len as u32,
        rows: rows as u32,
        seen: seen as u32,
        cntfrq: berry_hal_aarch64::timer::cntfrq(),
        now_vct: berry_hal_aarch64::timer::cntvct(),
    };
    let mut hbuf = [0u8; core::mem::size_of::<berry_telface::ProcStatHdrV1>()];
    berry_telface::procstat_hdr_write(&h, &mut hbuf);
    stage[..hdr_len].copy_from_slice(&hbuf);
    // ④ 40+rows×40。
    hdr_len + rows * rec_len
}

// ---------------------------------------------------------------------------
// —— HOTPLUG owner-ACK 遥测（ktest「HOTPLUG：ACK遥测」面；用户态 op=9 读 `CpuAckRecV1` 40B）。
// 每次 `note_cpu_owner_ack(cpu)` 取 sched 的双采样稳定 ACK：block_code==0 记稳定，否则记阻塞；
// 末次核号/阻塞码/摘要随之更新。计数器族——不随 trace_off 关。
// （2026-11 勘误：本段曾被一次误操作的 `git checkout -- telemetry.rs` 连同整文件还原，按 ktest /
// syscall / telface 三面契约重建；行为由 ktest「恰 +1 / +8 / 末次」断言钉死。）
// ---------------------------------------------------------------------------
static CPU_ACK_OK: AtomicU64 = AtomicU64::new(0);
static CPU_ACK_BLOCKED: AtomicU64 = AtomicU64::new(0);
static CPU_ACK_LAST_CPU: AtomicUsize = AtomicUsize::new(usize::MAX);
static CPU_ACK_LAST_BLOCK: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static CPU_ACK_LAST_SUMMARY: AtomicU32 = AtomicU32::new(0);

/// 取一次 owner ACK 并记账；原样返回（字段由 sched 决定：cpu/phase/quiescent/block_code…）。
pub fn note_cpu_owner_ack(cpu: usize) -> berry_sched::CpuOwnerAck {
    let ack = berry_sched::cpu_owner_ack(cpu);
    if ack.block_code == 0 {
        CPU_ACK_OK.fetch_add(1, Ordering::Relaxed);
    } else {
        CPU_ACK_BLOCKED.fetch_add(1, Ordering::Relaxed);
    }
    CPU_ACK_LAST_CPU.store(ack.cpu, Ordering::Relaxed);
    CPU_ACK_LAST_BLOCK.store(ack.block_code, Ordering::Relaxed);
    CPU_ACK_LAST_SUMMARY.store(berry_sched::cpu_owner_ack_summary(ack), Ordering::Relaxed);
    ack
}
pub fn cpu_ack_ok_total() -> u64 {
    CPU_ACK_OK.load(Ordering::Relaxed)
}
pub fn cpu_ack_blocked_total() -> u64 {
    CPU_ACK_BLOCKED.load(Ordering::Relaxed)
}
/// 末次 ACK 的核号（从未记账 = usize::MAX）。
pub fn cpu_ack_last_cpu() -> usize {
    CPU_ACK_LAST_CPU.load(Ordering::Relaxed)
}
/// 末次 ACK 的阻塞码（0 = 稳定 quiescent）。
pub fn cpu_ack_last_block() -> u8 {
    CPU_ACK_LAST_BLOCK.load(Ordering::Relaxed)
}
/// 末次 ACK 的摘要（`cpu_owner_ack_summary` 位序：block | phase<<8 | quiescent<<16 | …）。
pub fn cpu_ack_last_summary() -> u32 {
    CPU_ACK_LAST_SUMMARY.load(Ordering::Relaxed)
}
/// op=9 快照（LE 40B 编码由 telface 负责）。
pub fn cpu_ack_snapshot() -> berry_telface::CpuAckRecV1 {
    berry_telface::CpuAckRecV1 {
        ok_total: cpu_ack_ok_total(),
        blocked_total: cpu_ack_blocked_total(),
        last_cpu: cpu_ack_last_cpu() as u64,
        last_block: u64::from(cpu_ack_last_block()),
        last_summary: u64::from(cpu_ack_last_summary()),
    }
}
