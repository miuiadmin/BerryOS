//! `TicketLock`（在役取锁原语）的宿主钉板：互斥与票数配平、入锁次序 = 票号次序
//! （FIFO）、`try_acquire` 只在空闲时成功且失败不领票、领票 / 等票两半、`u32`
//! 票号回绕、`is_locked` 盖住「持有」与「排队」两种占用，以及两份在役副本与本
//! 类型的对拍（HAL 是 re-export，编译期同一类型；`sched/src/spin.rs` 按零依赖
//! 纪律留着同算法副本，以函数体逐字对拍守漂移）。
//!
//! 期望值都手推。内存序的突变（把 `Acquire` / `Release` 换成 `Relaxed`）宿主压测
//! 抓不住——宿主是强序硬件，这一类由读码保证，不假装测过。

use core::cell::Cell;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::TicketLock;

/// 布局：恰一条 64B 缓存行，对齐 64B——锁体不与邻接静态量共享缓存行。
#[test]
fn layout_is_one_cacheline() {
    assert_eq!(core::mem::size_of::<TicketLock>(), 64);
    assert_eq!(core::mem::align_of::<TicketLock>(), 64);
    // const 构造：两张票都从 0 起，空闲。
    let lock = TicketLock::new();
    assert_eq!(lock.tickets(), (0, 0));
    assert!(!lock.is_locked());
    assert_eq!(TicketLock::default().tickets(), (0, 0));
}

/// 同时只有一个执行流在临界区；每次取锁恰发一张票；收尾两张票相等、锁空闲。
/// 8 线程各至多 20000 轮真争用。
///
/// **限时**：轮数是上限，不是配额。票号锁每次交接都得等下一个持票人被调度上台，这条
/// 测试的墙钟量的是宿主的调度延迟，不是锁——合龙火车 2026-12-09 10:58 那趟宿主过载，
/// 它跑了 177.6 秒（平时 0.0～4.3 秒），整趟 `just-test-host` 跟着从 6 秒拖到 178 秒。
/// 所以每轮之间看一眼表，过了 20 秒就收工，断言按实际完成的轮数算（互斥每轮都查、
/// 票数按实际配平——不变量一条不少）。只留一条下限：每个线程至少进出一轮——限时里
/// 有线程一轮都没轮上，是宿主慢到压测没跑成，当场红、报的是宿主。（头一版把下限定成
/// 每线程 256 轮，注入「每次交接约 10 毫秒」时 20 秒只跑了两千轮上下，差一点假红：
/// 下限只该管「空跑」，不该替宿主的快慢定档。）
///
/// **硬上限**：另有 30 秒的看门狗——到点还有线程没走出取锁放锁，是锁没放或没叫号（协议
/// 挂死），或线程压根没被调度。主线程带时限地等、当场红，不把一条挂死的测试留给合龙
/// 火车的墙钟去兜（那一道是两小时）。
#[test]
fn mutual_exclusion_and_ticket_accounting_under_contention() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 20_000;
    const CONTEND_BUDGET: Duration = Duration::from_secs(20);
    const CONTEND_WATCHDOG: Duration = Duration::from_secs(30);
    static INSIDE: AtomicUsize = AtomicUsize::new(0);
    static TOTAL: AtomicUsize = AtomicUsize::new(0);
    static EXITED: AtomicUsize = AtomicUsize::new(0);
    static ROUNDS_DONE: [AtomicUsize; THREADS] = [const { AtomicUsize::new(0) }; THREADS];

    /// 工人收尾：正常返回还是 panic 收卷，都记下轮数、报一声退出——主线程据此带时限地等，
    /// 不等一个卡在取锁里出不来的人。
    struct WorkerExit<'a> {
        slot: &'a AtomicUsize,
        mine: &'a Cell<usize>,
    }
    impl Drop for WorkerExit<'_> {
        fn drop(&mut self) {
            self.slot.store(self.mine.get(), Ordering::SeqCst);
            EXITED.fetch_add(1, Ordering::SeqCst);
        }
    }

    let lock = Arc::new(TicketLock::new());
    let start = Arc::new(Barrier::new(THREADS));
    let deadline = Instant::now() + CONTEND_BUDGET;
    let watchdog = Instant::now() + CONTEND_WATCHDOG;
    let handles: Vec<_> = (0..THREADS)
        .map(|i| {
            let lock = Arc::clone(&lock);
            let start = Arc::clone(&start);
            thread::spawn(move || {
                let mine = Cell::new(0usize);
                let _exit = WorkerExit {
                    slot: &ROUNDS_DONE[i],
                    mine: &mine,
                };
                start.wait();
                while mine.get() < ROUNDS && Instant::now() < deadline {
                    lock.acquire();
                    let prev = INSIDE.swap(1, Ordering::SeqCst);
                    assert_eq!(prev, 0, "两个执行流同时进了临界区");
                    // 临界区里做点活，给别的核留出抢进来的机会。
                    for k in 0..16u32 {
                        std::hint::black_box(k.wrapping_mul(2654435761));
                    }
                    INSIDE.store(0, Ordering::SeqCst);
                    TOTAL.fetch_add(1, Ordering::SeqCst);
                    lock.release();
                    mine.set(mine.get() + 1);
                }
            })
        })
        .collect();
    while EXITED.load(Ordering::SeqCst) < THREADS {
        assert!(
            Instant::now() < watchdog,
            "限时 {CONTEND_WATCHDOG:?} 里只有 {}/8 个线程走出取锁放锁——锁没放或没叫号（协议挂死），或线程没被调度（宿主过载）",
            EXITED.load(Ordering::SeqCst)
        );
        thread::sleep(Duration::from_millis(1));
    }
    for h in handles {
        h.join().expect("持锁线程不得 panic");
    }
    let total = TOTAL.load(Ordering::SeqCst);
    let per_thread: Vec<usize> = ROUNDS_DONE
        .iter()
        .map(|s| s.load(Ordering::SeqCst))
        .collect();
    let full = THREADS * ROUNDS;
    assert!(
        per_thread.iter().all(|&n| n >= 1),
        "限时 {CONTEND_BUDGET:?} 里有线程一轮都没轮上（各线程轮数：{per_thread:?}）——宿主过载，压测没跑成"
    );
    assert_eq!(
        per_thread.iter().sum::<usize>(),
        total,
        "各线程轮数之和须等于临界区进出总数"
    );
    assert_eq!(INSIDE.load(Ordering::SeqCst), 0);
    assert!(!lock.is_locked());
    // 每次取锁恰发一张票；全部放完后叫号追平发票。
    assert_eq!(lock.tickets(), (total as u32, total as u32));
    if total < full {
        eprintln!("ticket-mutex: 限时收工，{total}/{full} 轮");
    }
}

/// FIFO：入锁次序 = 票号次序。每轮主线程先持锁、八个线程排队（真等票），主线程
/// 记下自己的票再放；逐轮核对九次入锁按先后排起来，票号恰好一张比一张大一。后来者
/// 插队、叫号跳票、同票重入都会在这里露头。
///
/// **限时**：至多 300 轮、至多 20 秒，理由同上一条（那一趟这条跑了 56.9 秒，平时
/// 1.8～4.2 秒）——每轮一道九方收尾栏，墙钟量的也是调度延迟。每轮的次序断言不变，
/// 总账按实际轮数算；头一轮总会走完（它自带看门狗），不存在空跑。同设 30 秒看门狗：主线程自己那一把改用
/// 带时限的 `try_acquire`（锁永远不放时不能让主线程也跟着挂进去），等八个线程记完
/// 这一轮也带时限。
#[test]
fn entry_order_equals_ticket_order_under_contention() {
    const THREADS: usize = 8;
    const ROUNDS: usize = 300;
    const ORDER_BUDGET: Duration = Duration::from_secs(20);
    const ORDER_WATCHDOG: Duration = Duration::from_secs(30);
    let lock = Arc::new(TicketLock::new());
    let start = Arc::new(Barrier::new(THREADS));
    let done = Arc::new(Barrier::new(THREADS + 1));
    let order = Arc::new(AtomicUsize::new(0));
    let arrived = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(Mutex::new(Vec::<(u32, usize)>::new()));
    let quit = Arc::new(AtomicBool::new(false));
    let deadline = Instant::now() + ORDER_BUDGET;
    let watchdog = Instant::now() + ORDER_WATCHDOG;
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let lock = Arc::clone(&lock);
            let start = Arc::clone(&start);
            let done = Arc::clone(&done);
            let order = Arc::clone(&order);
            let arrived = Arc::clone(&arrived);
            let seen = Arc::clone(&seen);
            let quit = Arc::clone(&quit);
            thread::spawn(move || {
                loop {
                    start.wait();
                    if quit.load(Ordering::Acquire) {
                        break; // 主线程收工了：这道起跑栏只为放我们出来退出。
                    }
                    lock.acquire();
                    // 持锁期间 serving 就是自己的票。
                    let ticket = lock.tickets().1;
                    let seq = order.fetch_add(1, Ordering::SeqCst);
                    seen.lock().unwrap().push((ticket, seq));
                    arrived.fetch_add(1, Ordering::SeqCst);
                    lock.release();
                    done.wait();
                }
            })
        })
        .collect();
    let mut round_no = 0usize;
    loop {
        round_no += 1;
        while !lock.try_acquire() {
            assert!(
                Instant::now() < watchdog,
                "限时 {ORDER_WATCHDOG:?} 里主线程没等到锁空出来——锁没放（协议挂死），或线程没被调度（宿主过载）"
            );
            thread::yield_now();
        }
        // 让八个线程都排上队（真等票），再记自己的票。
        std::thread::sleep(Duration::from_micros(300));
        let ticket = lock.tickets().1;
        let seq = order.fetch_add(1, Ordering::SeqCst);
        seen.lock().unwrap().push((ticket, seq));
        lock.release();
        // 先等八个线程都记完本轮，再看账：它们记完之前不会离开 `done` 栏，所以此刻
        // 向量里恰是到本轮为止的 9 × 轮数 条，尾巴九条就是这一轮。
        while arrived.load(Ordering::SeqCst) != THREADS * round_no {
            assert!(
                Instant::now() < watchdog,
                "限时 {ORDER_WATCHDOG:?} 里八个排队线程没都记完第 {round_no} 轮——锁没放或没叫号（协议挂死），或线程没被调度（宿主过载）"
            );
            thread::yield_now();
        }
        let round: Vec<(u32, usize)> = {
            let g = seen.lock().unwrap();
            assert_eq!(g.len(), 9 * round_no, "每轮恰九次入锁");
            g[g.len() - 9..].to_vec()
        };
        let mut by_seq = round.clone();
        by_seq.sort_by_key(|&(_, s)| s);
        for w in by_seq.windows(2) {
            assert_eq!(
                w[1].0.wrapping_sub(w[0].0),
                1,
                "入锁次序与票号次序不一致：{:?}",
                by_seq
            );
        }
        // 收不收工在收尾栏**之前**定、并先公布：工人们出了这道栏、再过下一道起跑栏，
        // 看到的已是定论——不会有人进了下一轮的取锁却等不到主线程。
        let quit_now = round_no >= ROUNDS || Instant::now() >= deadline;
        if quit_now {
            quit.store(true, Ordering::Release);
        }
        done.wait();
        if quit_now {
            break;
        }
    }
    for h in handles {
        h.join().expect("排队线程不得 panic");
    }
    assert!(!lock.is_locked());
    // 全部轮次：每轮九条，按入锁先后排，票号一张比一张大一。
    let all: Vec<(u32, usize)> = Arc::try_unwrap(seen).ok().unwrap().into_inner().unwrap();
    assert_eq!(all.len(), 9 * round_no);
    let mut sorted = all.clone();
    sorted.sort_by_key(|&(_, s)| s);
    let seqs: Vec<usize> = sorted.iter().map(|&(_, s)| s).collect();
    let want: Vec<usize> = (0..9 * round_no).collect();
    assert_eq!(seqs, want, "入锁序号须恰为 0..9×轮数");
    for w in sorted.windows(2) {
        assert_eq!(
            w[1].0.wrapping_sub(w[0].0),
            1,
            "入锁次序与票号次序不一致（本轮或跨轮有插队 / 跳票）"
        );
    }
    if round_no < ROUNDS {
        eprintln!("ticket-order: 限时收工，{round_no}/{ROUNDS} 轮");
    }
}

/// `try_acquire` 只在空闲时成功；锁被持有时（同线程、他线程皆然）立即返回 `false`
/// 且不领票——失败不留任何状态。
#[test]
fn try_acquire_only_when_free_and_never_takes_a_ticket_on_failure() {
    let lock = TicketLock::new();
    assert!(lock.try_acquire(), "空闲态须领到票");
    assert!(lock.is_locked());
    assert_eq!(lock.tickets(), (1, 0), "领到的是 0 号票，下一张是 1");
    assert!(!lock.try_acquire(), "已持有（同线程再试）须失败");
    assert_eq!(lock.tickets(), (1, 0), "失败不得领票");
    thread::scope(|s| {
        let l = &lock;
        s.spawn(move || {
            assert!(!l.try_acquire(), "已持有（他线程试）须失败");
        });
    });
    assert_eq!(lock.tickets(), (1, 0), "他线程失败也不得领票");
    lock.release();
    assert!(!lock.is_locked());
    assert_eq!(lock.tickets(), (1, 1));
    // 放锁后，排队者不存在——下一个 try 直接成功，票号接着往上走。
    assert!(lock.try_acquire());
    assert_eq!(lock.tickets(), (2, 1));
    lock.release();
    assert_eq!(lock.tickets(), (2, 2));
}

/// 领票 / 等票两半：`take_ticket` 的「要不要等」只在已有持锁者或排队者时为真；
/// `wait_ticket` 在叫到时立即返回。放一次锁叫一张票，按票号次序。
#[test]
fn take_ticket_reports_contention_and_wait_ticket_serves_in_order() {
    let lock = TicketLock::new();
    let (t0, c0) = lock.take_ticket();
    assert_eq!((t0, c0), (0, false), "空闲：不必等");
    assert!(lock.is_locked());
    let (t1, c1) = lock.take_ticket();
    assert_eq!((t1, c1), (1, true), "已有人持：要等");
    let (t2, c2) = lock.take_ticket();
    assert_eq!((t2, c2), (2, true), "已有人持且有人排：要等");
    assert_eq!(lock.tickets(), (3, 0));
    lock.release();
    assert_eq!(lock.tickets().1, t1, "放一次锁，叫到 1 号");
    lock.wait_ticket(t1);
    assert!(lock.is_locked(), "1 号持锁、2 号还在排");
    lock.release();
    lock.wait_ticket(t2);
    assert!(lock.is_locked(), "2 号独自持锁");
    lock.release();
    assert!(!lock.is_locked());
    assert_eq!(lock.tickets(), (3, 3));
}

/// `u32` 票号回绕：`u32::MAX` 之后回到 0。取放、`try_acquire`、跨回绕的排队票
/// 都照常；`is_locked` 用等式比较，跨回绕不会把「占用」误判成空闲。
#[test]
fn wraparound_u32_max_to_zero() {
    let lock = TicketLock::new();
    lock.set_tickets(u32::MAX - 1, u32::MAX - 1);
    assert!(!lock.is_locked());
    assert!(lock.try_acquire(), "回绕前：领 MAX-1 号");
    assert_eq!(lock.tickets(), (u32::MAX, u32::MAX - 1));
    assert!(lock.is_locked());
    lock.release();
    assert!(!lock.is_locked());
    assert!(lock.try_acquire(), "回绕点：领 MAX 号，下一张绕到 0");
    assert_eq!(lock.tickets(), (0, u32::MAX));
    assert!(lock.is_locked(), "serving = MAX、next = 0：仍占着");
    lock.release();
    assert_eq!(lock.tickets(), (0, 0));
    assert!(!lock.is_locked());

    // 排队票跨回绕：四张票 MAX-1、MAX、0、1，按次序叫号。
    let q = TicketLock::new();
    q.set_tickets(u32::MAX - 1, u32::MAX - 1);
    assert_eq!(q.take_ticket(), (u32::MAX - 1, false));
    assert_eq!(q.take_ticket(), (u32::MAX, true));
    assert_eq!(q.take_ticket(), (0, true));
    assert_eq!(q.take_ticket(), (1, true));
    assert!(q.is_locked(), "四张票在飞");
    q.release();
    q.wait_ticket(u32::MAX);
    q.release();
    q.wait_ticket(0);
    q.release();
    q.wait_ticket(1);
    q.release();
    assert_eq!(q.tickets(), (2, 2));
    assert!(!q.is_locked());
    // 未完成票数 = next.wrapping_sub(serving)，跨回绕仍是 4 张（放完之前）。
    assert_eq!(2u32.wrapping_sub(u32::MAX - 1), 4);
}

/// `is_locked` 盖住两种占用：有人持、有人排。只看「有人持」的实现会在持有者放锁、
/// 排队者还没被叫到的瞬间误报空闲。
#[test]
fn is_locked_covers_held_and_queued() {
    let lock = TicketLock::new();
    assert!(!lock.is_locked());
    let (t0, _) = lock.take_ticket();
    assert!(lock.is_locked(), "有人持");
    let (t1, _) = lock.take_ticket();
    assert!(lock.is_locked(), "有人持且有人排");
    lock.release();
    assert!(lock.is_locked(), "0 号放了、1 号持：仍占用");
    lock.release();
    assert!(!lock.is_locked());
    let _ = (t0, t1);
}

/// 两份在役副本与本类型不得漂移：
/// - HAL：`kern_lock::TicketSpinLock` 必须是本类型的 re-export（编译期同一类型），
///   不得另起一份结构体；
/// - `sched/src/spin.rs`：按零依赖纪律留着的同算法副本，`acquire` / `try_acquire` /
///   `release` 三个函数体去注释、压空白后与这里逐字相同。
#[test]
fn in_service_copies_match_the_canonical_ticket_lock() {
    const CANON: &str = include_str!("lib.rs");
    const SCHED: &str = include_str!("../../sched/src/spin.rs");
    const HAL: &str = include_str!("../../arch/aarch64/src/kern_lock.rs");

    assert!(
        HAL.contains("pub use berry_lkface::TicketLock as TicketSpinLock;"),
        "HAL 的 TicketSpinLock 必须是 lkface::TicketLock 的 re-export"
    );
    assert!(
        !HAL.contains("struct TicketSpinLock {"),
        "HAL 不得另留一份票号锁结构体"
    );

    fn body_of(src: &str, sig: &str) -> String {
        let at = src
            .find(sig)
            .unwrap_or_else(|| panic!("源码里找不到 `{sig}`"));
        let open = at + src[at..].find('{').expect("签名后须有函数体");
        let mut depth = 0usize;
        let mut end = None;
        for (k, ch) in src[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(open + k);
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &src[open + 1..end.expect("花括号须配平")];
        // 去 `//` 行注释、压空白。
        let no_comments: Vec<&str> = body
            .lines()
            .map(|l| match l.find("//") {
                Some(p) => &l[..p],
                None => l,
            })
            .collect();
        no_comments
            .join("\n")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    }

    for (name, sig) in [
        ("acquire", "pub fn acquire(&self) {"),
        ("try_acquire", "pub fn try_acquire(&self) -> bool {"),
        ("release", "pub fn release(&self) {"),
    ] {
        assert_eq!(
            body_of(CANON, sig),
            body_of(SCHED, sig),
            "sched/src/spin.rs 的 `{name}` 与 lkface::TicketLock 的函数体不同——两份票号锁实现漂移了"
        );
    }
}
