//! 卡住看得见（stuck 面）——「谁在等谁」的常驻串口面。
//!
//! 动机：生产形启动偶尔停在 svcmgr 启动链两枚标记之间（`EXIT ok` 之后 `U1 ok` 不出，等三分钟不动），串口只剩调度统计行在爬——任务都在睡、没有 panic、没有异常块，从外面看不出「谁在等谁」。本面在定时器 tick 入口周期巡一遍睡眠队列与本核环，把两类卡住点成名。
//!
//! - **高龄等待者**：入睡满 [`balface::STUCK_AGE_SECS`] 秒还没醒的任务。截止已过仍睡着的按「任务 + 本段入睡时刻」每段点一次；截止未到或无截止的按「任务 + 等待对象」每靴点一次（[`balface::stuck_dedup_key`]）。对象等待（命名器给出类型与地址）、裸键等待（`key=0x…`——分页供给键、缺页键、只等内核私有位或用户位的等待，键不是对象地址）与纯睡（`obj=sleep`）都点；截止相对现在的秒数随行（`dl=-N s` = 已过期 N 秒仍睡着，`dl=inf` = 无限等）。
//! - **全系统静默**：任务↔任务切换数满 [`balface::STUCK_QUIET_SECS`] 秒没变，而本核环上仍有就绪任务（有人该跑却没人被换上来）。
//!
//! 轮询点在 `on_irq_tick` 入口、切片判定之前：系统没有任务在烧切片时（全员在睡、idle 热旋）slice 燃尽支永不到达，挂在那里本面对「全静」是瞎的。定时器被 mask 的深停泊（无就绪、无带截止的睡眠者）没有 tick，本面照旧看不见——不改停泊策略。
//!
//! 判定律单源 [`berry_balface`] 的 stuck 族（host 钉板）；本模块只留物理臂：SLEEPQ 走查（SQ 窗内采集并在窗内解析对象名——窗与窗之间对象可被对核释放，窗外不许再碰 `wait_obj`）、环就绪计数（本核 RQ try 窗，拿不到锁本轮不判静默）、行拼装与分拍打印。
//!
//! 帽与开关：每十秒探一次；每拍至多 [`balface::STUCK_LINES_PER_POLL`] 行（一份报告分几拍打完）；单份至多 [`balface::STUCK_MAX`] 条；每靴至多 [`balface::STUCK_REPORT_CAP`] 份报告，打满后只再打一行 `STUCK muted` 即永久静默；fw_cfg `opt/berry/nostuck` 在席即关（内核 main 早期读键调 [`set_enabled`]）。健康靴的常态输出：启动后第一份报告点到那时刚满三十秒没醒的常驻服务（六行上下）；此后常驻服务在同一个对象上再睡不再点名，只有新对象上的长等、逐段过期的等待与全系统静默才会再出报告。

use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use berry_balface as balface;
use berry_hal_aarch64 as hal;

use crate::sched::{for_each_sleeper, switches_tt, try_rq_lock, try_rq_unlock, WAIT_ANY};
use crate::spin::SpinLock;
use crate::task::{Task, TaskState};

// 判定律再导出（ktest 同源钉板用——`berry_sched::stuck::stuck_aged` 等）。
pub use berry_balface::{
    stuck_aged, stuck_dedup_key, stuck_key_is_obj, stuck_lines_this_poll, stuck_poll_due, stuck_quiet,
    stuck_report_allowed, StuckSeen, STUCK_AGE_SECS, STUCK_LINES_PER_POLL, STUCK_MAX, STUCK_POLL_SECS,
    STUCK_QUIET_SECS, STUCK_REPORT_CAP, STUCK_SEEN,
};

/// 命名前置门用的派生位掩码：READABLE（1<<0）与 WRITABLE（1<<1），与 `berry-evface` 同值（sched crate 不依赖 evface，ktest 钉板两处同值）。只有等这两个位的睡眠者，等待键才保证是内核对象地址。
pub const DERIVED_BITS: u64 = 0b11;

/// 等待对象命名器：对过了 [`stuck_key_is_obj`] 门的键返一个类型名（`Process`/`Channel`/`Event`…）；门没过返空。内核 crate 在 boot 期注册（`syscall::install`）。
pub type Namer = fn(obj: usize, signals: u64) -> &'static [u8];

/// 命名器槽（`None` = 一律按裸键打）。仅 boot 期写（单核、IRQ 屏蔽、首个 tick 前）。
static mut NAMER: Option<Namer> = None;

/// 注册等待对象命名器（内核 crate boot 期调用一次）。
pub fn set_namer(namer: Namer) {
    // SAFETY: 写点仅 boot 期（单核、IRQ 屏蔽、tick 未起）。
    unsafe { NAMER = Some(namer) };
}

/// 面开关（缺省开）。fw_cfg `opt/berry/nostuck` 在席 → 内核调 [`set_enabled`]`(false)`。
static ENABLED: AtomicBool = AtomicBool::new(true);

/// 关/开本面。关 = 轮询早退零输出；再开从下一次轮询起效（已点过名的段不重点的去重环原样保留）。
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Release);
}

/// 本面是否开着。
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

/// 实机轮询；ktest 用独立实例，合成时钟和报告状态不污染运行中的 tick。
static POLL: Poll = Poll::new();

struct Poll {
    in_flight: SpinLock,
    // 0 起点 = boot 后首个满周期即探。原子读供门外预筛，只有持门者提交新锚。
    last: AtomicU64,
    state: UnsafeCell<PollState>,
}

// SAFETY: state 只在 try_after_prefilter 持有 in_flight 时借用，且借用不离开该作用域。
unsafe impl Sync for Poll {}

struct PollGuard<'a>(&'a SpinLock);

impl Drop for PollGuard<'_> {
    fn drop(&mut self) {
        self.0.release();
    }
}

impl Poll {
    const fn new() -> Self {
        Self {
            in_flight: SpinLock::new(),
            last: AtomicU64::new(0),
            state: UnsafeCell::new(PollState::new()),
        }
    }

    fn try_with_due<T>(
        &self,
        now: u64,
        freq: u64,
        run: impl FnOnce(&mut PollState) -> T,
    ) -> Option<T> {
        if !balface::stuck_poll_due(now, self.last.load(Ordering::Relaxed), freq) {
            return None;
        }
        self.try_after_prefilter(now, freq, run)
    }

    fn try_after_prefilter<T>(
        &self,
        now: u64,
        freq: u64,
        run: impl FnOnce(&mut PollState) -> T,
    ) -> Option<T> {
        if !self.in_flight.try_acquire() {
            return None;
        }
        let _guard = PollGuard(&self.in_flight);
        // 门外预筛可能已经过时；在 Acquire 窗内重判，忙失败不吞下一周期。
        if !balface::stuck_poll_due(now, self.last.load(Ordering::Relaxed), freq) {
            return None;
        }
        self.last.store(now, Ordering::Relaxed);
        // SAFETY: 独占门覆盖借用直到 run 返回，Drop 时 Release。T 不借用 state。
        Some(run(unsafe { &mut *self.state.get() }))
    }
}

/// 一条睡眠者记录（SQ 窗内采到的只读快照：名字与对象类型名都是 `&'static [u8]`，任务离队也不悬垂）。
#[derive(Clone, Copy, Debug)]
pub struct SleeperHit {
    pub task: &'static [u8],
    /// 等待键的归类：纯睡 / 对象（带类型名）/ 裸键。
    pub key: WaitKey,
    /// 原始 `wait_obj`。
    pub obj: usize,
    pub signals: u64,
    pub age_s: u64,
    /// 截止相对现在的秒数：`None` = 无限等；`Some(d)`，d < 0 = 已过期这么多个秒还没被摘醒（超时扫描没摘到它——排期/超时面的线索），d >= 0 = 还要等这么多个秒。
    pub dl_rel_s: Option<i64>,
    /// 有无地址空间（`ttbr0 != 0`；带地址空间的内核任务如 dpg_flt 也为真，不是「用户或内核」）。
    pub has_as: bool,
}

/// 等待键的归类（见 [`SleeperHit::key`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitKey {
    /// `wait_obj == 0`：纯睡（无对象键）。
    Sleep,
    /// 过了 [`stuck_key_is_obj`] 门：对象地址，附类型名。
    Obj(&'static [u8]),
    /// 没过门：任意裸键（`u8` 静态地址、哨兵、只等用户位的等待键），只打原值。
    Key,
}

/// SLEEPQ 走查结果（只读快照）。
#[derive(Clone, Copy, Debug)]
pub struct SleepProbe {
    /// 睡眠队列成员总数（某任务既不在环上也不在这里 = 丢了）。
    pub sleepers: usize,
    /// 高龄等待者总数（含已点过名的与超帽没采的）。
    pub aged: usize,
    /// 采到的条目（有效前 `n` 条）。
    pub hits: [SleeperHit; balface::STUCK_MAX],
    /// `hits` 里的有效条数。
    pub n: usize,
}

/// 走查 SLEEPQ（`now`/`freq` = CNTVCT/CNTFRQ）。IRQ 屏蔽窗内调用；SQ 锁窗内只读字段并解析对象名。`seen` 给去重环时本段已点过名的不采（tick 路径）；给 `None` 时高龄者全采到帽为止（ktest 面）。超帽者计入 `aged` 不采。
pub fn probe_sleepers(now: u64, freq: u64, mut seen: Option<&mut balface::StuckSeen>) -> SleepProbe {
    let mut p = SleepProbe {
        sleepers: 0,
        aged: 0,
        hits: [SleeperHit::EMPTY; balface::STUCK_MAX],
        n: 0,
    };
    let phys = crate::sched::sq_lock();
    // SAFETY: 读点在 boot 之后（注册先于首个 tick），只读。
    let namer = unsafe { core::ptr::addr_of!(NAMER).read() };
    // 契约如 for_each_sleeper：SQ 窗内、IRQ 屏蔽；回调只读字段、不改链接、不 block/wake。
    for_each_sleeper(|t: &mut Task| {
        if t.state != TaskState::Blocked {
            return;
        }
        p.sleepers += 1;
        // 对象等待、裸键等待与纯睡都点：卡在内核内部等待面（无对象键）的任务只有纯睡这一种可见形。
        let age = now.saturating_sub(t.wait_since);
        if !balface::stuck_aged(age, freq) {
            return;
        }
        p.aged += 1;
        if p.n >= balface::STUCK_MAX {
            return; // 超帽：计入总数，不再采（头行带总数）
        }
        // 去重键（判定律单源 balface `stuck_dedup_key`）：截止已过仍睡着的按段逐段记，截止未到或无截止的按「任务 + 等待对象」每靴记一次。
        let dl_rel_s = if t.wait_deadline == u64::MAX || freq == 0 {
            None
        } else {
            Some(((t.wait_deadline as i128 - now as i128) / freq as i128) as i64)
        };
        let expired = matches!(dl_rel_s, Some(d) if d < 0);
        let ep = balface::stuck_dedup_key(t as *const Task as usize, t.wait_obj, t.wait_since, expired);
        if let Some(s) = seen.as_mut() {
            if !s.fresh(ep) {
                return; // 本段（或本任务在本对象上的空闲等待）已点过名
            }
        }
        // 命名门 + 窗内解析：睡眠者全程被自己的句柄钉住等待对象（4-1 钉住纪律），SQ 窗内解引用安全；窗外不再碰 wait_obj。
        let key = if t.wait_obj == 0 {
            WaitKey::Sleep
        } else if balface::stuck_key_is_obj(t.wait_obj, WAIT_ANY, t.wait_signals, DERIVED_BITS) {
            match namer {
                Some(f) => {
                    let name = f(t.wait_obj, t.wait_signals);
                    if name.is_empty() {
                        WaitKey::Key
                    } else {
                        WaitKey::Obj(name)
                    }
                }
                None => WaitKey::Key,
            }
        } else {
            WaitKey::Key
        };
        p.hits[p.n] = SleeperHit {
            task: t.name,
            key,
            obj: t.wait_obj,
            signals: t.wait_signals,
            age_s: age / freq,
            dl_rel_s,
            has_as: t.ttbr0 != 0,
        };
        p.n += 1;
    });
    crate::sched::sq_unlock(phys);
    p
}

impl SleeperHit {
    /// 空记录（定长数组初值）。
    pub const EMPTY: SleeperHit = SleeperHit {
        task: b"",
        key: WaitKey::Sleep,
        obj: 0,
        signals: 0,
        age_s: 0,
        dl_rel_s: None,
        has_as: false,
    };
}

/// 本核环就绪数（try 窗——拿不到锁，本轮不判静默）。IRQ 屏蔽窗内调用。
fn probe_ring() -> Option<(usize, usize)> {
    let mut ring = 0usize;
    let mut ready = 0usize;
    let p = try_rq_lock()?;
    // 本核 RQ try 窗内环结构稳定；回调只读 state（for_each_runnable 契约）。
    crate::sched::for_each_runnable(|t: &mut Task| {
        ring += 1;
        if t.state == TaskState::Ready {
            ready += 1;
        }
    });
    try_rq_unlock(p);
    Some((ring, ready))
}

/// 一拍巡检及跨拍续打的全部记账，只经 Poll 的独占门访问。
struct PollState {
    seen: balface::StuckSeen,
    // 已打报告份数；CAP + 1 表示静默行已出。
    reports: u32,
    printed: u32,
    tt_last: u64,
    tt_since: u64,
    pending: [SleeperHit; balface::STUCK_MAX],
    pending_n: usize,
    head: Option<ReportHead>,
}

impl PollState {
    const fn new() -> Self {
        Self {
            seen: balface::StuckSeen::new(),
            reports: 0,
            printed: 0,
            tt_last: 0,
            tt_since: 0,
            pending: [SleeperHit::EMPTY; balface::STUCK_MAX],
            pending_n: 0,
            head: None,
        }
    }

    /// 切换数变了即刷新锚；没变且自上次变化起满窗、有人就绪 → 静默。
    fn probe_quiet(&mut self, now: u64, freq: u64) -> (bool, bool, usize) {
        let Some((ring, ready)) = probe_ring() else {
            return (false, false, 0);
        };
        let tt_now = switches_tt();
        let quiet = if tt_now != self.tt_last {
            self.tt_last = tt_now;
            self.tt_since = now;
            false
        } else {
            balface::stuck_quiet(tt_now, self.tt_last, self.tt_since, now, ready, freq)
        };
        (quiet, true, ring)
    }

    fn pending_lines(&self) -> usize {
        self.pending_n + usize::from(self.head.is_some())
    }

    /// 本拍按预算打行（头行优先）。PRINT_LOCK 保行原子，实机 tick 已放 SQ/RQ；
    /// ktest 在夹具 SQ 窗内用独立 Poll，锁序仍为 SQ → PRINT。
    fn print_some(&mut self) {
        let budget = balface::stuck_lines_this_poll(self.pending_lines());
        if budget == 0 {
            return;
        }
        hal::kern_lock::with_print_lock(|| {
            let mut used = 0;
            if let Some(head) = self.head.take() {
                put_head(&head);
                used += 1;
            }
            while used < budget && self.pending_n > 0 {
                put_hit(&self.pending[0]);
                self.pending.copy_within(1..self.pending_n, 0);
                self.pending_n -= 1;
                used += 1;
            }
            self.printed += used as u32;
        });
    }

    fn poll(&mut self, now: u64, freq: u64) {
        if self.pending_lines() != 0 {
            self.print_some();
            return;
        }
        if self.reports > balface::STUCK_REPORT_CAP {
            return; // 静默行已出，不再扫 SLEEPQ，也不再递增报告数。
        }
        let sp = probe_sleepers(now, freq, Some(&mut self.seen));
        let (quiet, ring_known, ring) = self.probe_quiet(now, freq);
        if sp.n == 0 && !quiet {
            return;
        }
        let reps = self.reports;
        self.reports += 1;
        if !balface::stuck_report_allowed(reps) {
            hal::kern_lock::with_print_lock(|| {
                hal::uart_puts(b"STUCK muted: report cap reached\n");
            });
            return;
        }
        self.pending[..sp.n].copy_from_slice(&sp.hits[..sp.n]);
        self.pending_n = sp.n;
        self.head = Some(ReportHead {
            aged: sp.aged,
            sleepers: sp.sleepers,
            quiet,
            ring_known,
            ring,
            tt: switches_tt(),
        });
        self.print_some();
    }
}

/// 报告头行的读数。
struct ReportHead {
    aged: usize,
    sleepers: usize,
    quiet: bool,
    ring_known: bool,
    ring: usize,
    tt: u64,
}

/// 报告头行：`STUCK aged=<n> sleepers=<n> quiet=<0|1> tt=<n> rq=<n|?>`（`rq=?` = 本拍没拿到 RQ 锁，环成员数没数过）。
fn put_head(h: &ReportHead) {
    hal::uart_puts(b"STUCK aged=");
    hal::uart_put_dec(h.aged as u64);
    hal::uart_puts(b" sleepers=");
    hal::uart_put_dec(h.sleepers as u64);
    hal::uart_puts(b" quiet=");
    hal::uart_put_dec(h.quiet as u64);
    hal::uart_puts(b" tt=");
    hal::uart_put_dec(h.tt);
    hal::uart_puts(b" rq=");
    if h.ring_known {
        hal::uart_put_dec(h.ring as u64);
    } else {
        hal::uart_puts(b"?");
    }
    hal::uart_puts(b"\n");
}

/// 一条点名行：`STUCK-W '<任务>' as=<0|1> obj=<类型>:0x<地址>|key=0x<键>|sleep sig=0x<位> age=<n>s dl=<inf|+n s|-n s>`。
fn put_hit(h: &SleeperHit) {
    hal::uart_puts(b"STUCK-W '");
    hal::uart_puts(h.task);
    hal::uart_puts(b"' as=");
    hal::uart_put_dec(h.has_as as u64);
    hal::uart_puts(b" obj=");
    match h.key {
        WaitKey::Sleep => hal::uart_puts(b"sleep"),
        WaitKey::Obj(name) => {
            hal::uart_puts(name);
            hal::uart_puts(b":0x");
            hal::uart_put_hex64(h.obj as u64);
        }
        WaitKey::Key => {
            hal::uart_puts(b"key=0x");
            hal::uart_put_hex64(h.obj as u64);
        }
    }
    hal::uart_puts(b" sig=0x");
    hal::uart_put_hex64(h.signals);
    hal::uart_puts(b" age=");
    hal::uart_put_dec(h.age_s);
    hal::uart_puts(b"s dl=");
    match h.dl_rel_s {
        None => hal::uart_puts(b"inf"),
        Some(d) => {
            if d < 0 {
                hal::uart_puts(b"-"); // 已过期仍睡着：排期/超时面线索
            } else {
                hal::uart_puts(b"+");
            }
            hal::uart_put_dec(d.unsigned_abs());
            hal::uart_puts(b"s");
        }
    }
    hal::uart_puts(b"\n");
}

/// tick 轮询入口（`on_irq_tick` 入口、切片判定之前、`preempt_count == 0` 门内调——被 PRINT_LOCK 持窗任务打断的 tick 不进本区，与 `stats::sched_line_poll` 同防线）。IRQ 屏蔽；不分配、不切换；窗内只采集、窗外打印。先续打上一份没打完的行，这一拍就不采集。
pub(crate) fn stuck_poll() {
    if !enabled() {
        return;
    }
    let now = hal::timer::cntvct();
    let freq = hal::timer::cntfrq();
    let _ = POLL.try_with_due(now, freq, |state| state.poll(now, freq));
}

/// ktest 专用：复用实机的门算法与物理巡检，但用独立实例，不改实机的时钟锚、开关或队列。
/// 在夹具 SQ 窗内调用，`now` 已过高龄门。返回报告数、去重数、待打行数和本拍已打行数。
pub fn ktest_poll_at(now: u64) -> (u32, usize, usize, u32) {
    let poll = Poll::new();
    let freq = hal::timer::cntfrq();
    let next = now + balface::STUCK_POLL_SECS * freq;
    let snapshot = poll
        .try_with_due(now, freq, |state| {
            assert!(
                poll.try_with_due(next, freq, |_| ()).is_none(),
                "stuck_kt：忙门不允许重入"
            );
            state.poll(now, freq);
            (
                state.reports,
                state.seen.count(),
                state.pending_lines(),
                state.printed,
            )
        })
        .expect("stuck_kt：首拍须到点");
    assert!(
        poll.try_with_due(next - 1, freq, |_| ()).is_none(),
        "stuck_kt：周期内不探"
    );
    assert_eq!(
        poll.try_with_due(next, freq, |_| ()),
        Some(()),
        "stuck_kt：忙失败不消费下一拍"
    );
    // 模拟另一核早已通过门外预筛，但等它尝试取门时该拍已被赢走。
    assert!(
        poll.try_after_prefilter(next, freq, |_| ()).is_none(),
        "stuck_kt：过时的预筛不能重复轮询"
    );
    snapshot
}
