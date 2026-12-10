//! S-4 TLB shootdown 回执协议（4-1 基建）——`SMP-S4实施设计草案.md` §2 4-1
//! + §3.2/§3.3。三件：收端 handler（SGI #2 → 本地全量失效 + 回执计数）、
//! 发端广播原语（广播即返、置 per-CPU 待等闩）、包络外等待点（dispatch 尾
//! `sched_exit_check`——`svc_exit_class` 之后零锁自旋）。
//!
//! ## 等待窗纪律（§3.2 立法）
//!
//! 发端等待时持锁集必须与他核一切 IRQ 屏蔽自旋段的交集为空——本模块等待
//! 恒在 ①PT 锁外 ②整个 SVC 类窗外（`svc_exit_class` 已放 KL+结构锁）③任何
//! 包络锁外。等待 = 自旋读**对核回执计数**（他核 IRQ handler 置位的内存字），
//! 不依赖本核 IRQ 开（SVC 语境 PSTATE.I=1 不构成阻塞）。他核 SVC 窗有限长
//! → 出窗即投递 pending SGI → 必然推进 → 无环（§A112 反例 = 等待落在包络
//! 锁内，此处结构性规避）。
//!
//! ## 回执形态（§3.3）：per-核单调计数
//!
//! 回执 = 每核 `ACKS[core]` 单调计数（收端 handler 本地失效完成后自增），
//! 发端广播前快照对核计数、等待「严格大于快照」。等价于位图清位，但兼作
//! 观测面（probe/ktest 可读）。双核阻塞式发送形态下的恰一归因（§3.3 裁决）：
//! 双核 Others 单发送者单在飞——对核计数只会因**本核发出**的 SGI #2 投递
//! 而增（他人不向我们发 Others 之外的形态），快照后首个增量 ⇔ 本轮失效完成。
//!
//! ## v1 粒度裁决
//!
//! 收端 = **本地全量失效**（`vmalle1` 非 IS，无请求槽）——任意并发/合并
//! 广播下恒正确（每次投递 ⇔ 一次全量清）。按号精确（请求槽 + 分代）= v2
//! 优化；发端 PT 锁窗内自己的 `tlbi aside1is` 已按号失效本核视角。
//!
//! ## S-4 4-3：ASID 回卷 quiesce（代数 + 锁外驱动）
//!
//! ASID 计数器回卷（`AsidAllocator::alloc` 返 `rolled`）时，上一轮同号映射
//! 可能仍驻他核 TLB——回卷方须**全核失效并等回执**（quiesce）后新轮才算
//! 可用。协议（aspace ASID 锁只护计数器推进，quiesce 恒在锁外）：
//! ①锁内 [`roll_gen_bump`]（代数 +1，与取号同临界区——代数序 = 取号序）；
//! ②锁外 [`roll_quiesce_arm`]：本核 `vmalle1is` + [`broadcast`]（置回执闩 +
//! SGI #2，广播即返）+ 置 per-CPU 待驱动闩；③驱动点 [`roll_quiesce_check`]
//! ——SVC 路由 dispatch 尾自动消费，内核任务路显式调用——循环
//! 「快照代数 → broadcast → 等回执 → `QUIESCED` 追平」至追上 `ROLL`
//!（等待期间他核又回卷则代数再进，循环再驱动一轮，全局单调收敛）。
//! 日常防线 = 激活路径按号失效（`activate_aspace` 无条件 `tlbi aside1`）；
//! 本 quiesce 是回卷兜底（`内存管理设计.md` §5.2 / 草案 §2 4-3）。
//!
//! **对飞面（F0-3 缓解已接线）**：两核同时广播+尾等待（并发 unmap /
//! 并发回卷）时各自 SVC 窗 PSTATE.I=1 自旋、互收不到对方 SGI #2 → 互等。
//! 帧归还刀（4b3a6afc，2026-11-22）审查抓出本节原注「本刀只记录不修」
//! 与实情不符——该刀令 Vmar::Drop 在 idle/yield flush 语境广播，对飞面
//! 扩大——同批把 F0-3 自解接线落在本文件：`broadcast` 置对核
//! `REQ_PENDING`，`wait_pending` 循环首见本核 `REQ_PENDING` 即当场本地
//! 全量失效并推进 `ACKS`（见两处行注）。残余 = 对核满载荷下的自服务
//! 延迟面；探针归 4-4。**注（验证场勘正，2026-11-24 遗漏审计清偿）**：
//! 原注「真验证场 = smoke-smp 相 6 双核 churn」指错相——相 5 为单发送者
//! 形态（master 独占 unmap，写者在 CPU1 不广播），相 6、7、8 不触广播；
//! 自然对飞只在相 1 与相 2 概率可达、无断言。确定性验证归相 9 的
//! TLDUEL（双核关中断互等，kernel/src/main.rs `task_tlduel`）与计数器观测
//!（[`self_resolve_counts`]——PAR/TLBS/ASIDR 行尾 `self=`/`duel=` 字段）；
//! 单核 boot 冒烟结构性零覆盖。
//!
//! ## 单核短路 / 自核排除（§2 4-1③④）
//!
//! `par_enabled()==false` → `broadcast()` 零发送零闩直返（调用方 PT 窗内
//! 本地 `tlbi_aside1` 已覆盖——单核无他核 stale 面）；发送形态恒
//! `SgiTarget::Others`（天然排自核，双核即对核）。发送计数 [`TX`] 单核
//! 恒 0（等价镜实证项）。

use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// Lock Model #62 Wave 2L：升级为 16 核 64B 缓存行对齐的全核 TLB shootdown 协议，
/// 彻底消除：①原 `MAX_CORES=2` 在 >=4 核 SMP 上的越界 panic 与漏刷 CPU 2..15 严重安全隐患；
/// ②原 10 张紧凑数组间的跨核伪共享；③原 `ack > snap` 在 `2^32` 次回绕后的永久楔死缺陷。
const MAX_CORES: usize = crate::smp::MAX_CPUS_V2;

/// 64B 缓存行对齐的单核 TLB shootdown 控制块（每核独占独立缓存行，零跨核伪共享）。
#[repr(C, align(64))]
struct CoreTlbSlot {
    acks: AtomicU32,
    pending: AtomicBool,
    req_pending: AtomicBool,
    waiting: AtomicBool,
    roll_pending: AtomicBool,
    duel_ctx: AtomicBool,
    duel_epoch: AtomicU32,
    self_resolve: AtomicU32,
    self_resolve_duel: AtomicU32,
    pend_mask: AtomicU32,
}

impl CoreTlbSlot {
    const fn new() -> Self {
        Self {
            acks: AtomicU32::new(0),
            pending: AtomicBool::new(false),
            req_pending: AtomicBool::new(false),
            waiting: AtomicBool::new(false),
            roll_pending: AtomicBool::new(false),
            duel_ctx: AtomicBool::new(false),
            duel_epoch: AtomicU32::new(0),
            self_resolve: AtomicU32::new(0),
            self_resolve_duel: AtomicU32::new(0),
            pend_mask: AtomicU32::new(0),
        }
    }
}

const _: () = assert!(core::mem::align_of::<CoreTlbSlot>() == 64);

static CORES: [CoreTlbSlot; MAX_CORES] = [const { CoreTlbSlot::new() }; MAX_CORES];

/// 每发起核对各目标核的回执快照矩阵（独立 64B 缓存行对齐行，支持 16 核并发广播）。
#[repr(C, align(64))]
struct SnapRow([AtomicU32; MAX_CORES]);

impl SnapRow {
    const fn new() -> Self {
        Self([const { AtomicU32::new(0) }; MAX_CORES])
    }
}

static PEND_SNAPS: [SnapRow; MAX_CORES] = [const { SnapRow::new() }; MAX_CORES];

/// 在线核位图（缺省 `0b11` 对齐双核 QEMU 零漂移；CPU 2..15 上线或参战时自动置位）。
static ONLINE_MASK: AtomicU32 = AtomicU32::new(0b11);

/// 注册逻辑核 `cpu` 上线参与全核 TLB shootdown（支持 0..16）。
#[inline]
pub fn register_cpu_online(cpu: usize) {
    if cpu < MAX_CORES {
        ONLINE_MASK.fetch_or(1u32 << cpu, Ordering::Release);
    }
}

/// SGI #2 实发送计数（等价镜：单核相恒 0——短路路径不增）。
static TX: AtomicU32 = AtomicU32::new(0);

/// 会合超时次数（对核在 `DUEL_SYNC_SPINS` 圈内未入环）。
static DUEL_SYNC_TIMEOUTS: AtomicU32 = AtomicU32::new(0);

/// 会合自旋上限（与回执探针同量级——TCG 下秒级，远超正常入环间隔）。
const DUEL_SYNC_SPINS: u32 = 400_000_000;

/// 回卷代数（aspace ASID 锁窗内 bump——每回卷 +1；代数序 = 取号序）。
static ROLL_GEN: AtomicU32 = AtomicU32::new(0);

/// 已 quiesce（全核回执等毕）的最高代数（单调只升——fetch_max）。
static QUIESCED_GEN: AtomicU32 = AtomicU32::new(0);

/// W3-Q108（03 号机会一 1b/5a）：dispatch 尾合并闩位常量与分诊读——
/// bit0 = TLB shootdown 待等闩、bit1 = ASID 回卷 quiesce 待驱动闩。
pub(crate) const LATCH_TLB: u8 = 1 << 0;
pub(crate) const LATCH_ROLL: u8 = 1 << 1;

/// 合并闩置位（本核；Release——与镜像 PENDING/ROLL_PENDING 同序双写）。
fn latch_set(bits: u8) {
    if let Some(latch) = crate::smp::exit_latch_slot() {
        latch.fetch_or(bits, Ordering::Release);
    }
}

/// 合并闩清位（本核；Release——等待/驱动毕与镜像同步清）。
fn latch_clear(bits: u8) {
    if let Some(latch) = crate::smp::exit_latch_slot() {
        latch.fetch_and(!bits, Ordering::Release);
    }
}

/// dispatch 尾分诊读（一次 TPIDR → 单 load 全零直返；任一位置位走对应慢
/// 查）。None（TPIDR 未装防御窗）= 无闩可等，返回 0。
pub(crate) fn exit_latch_read() -> u8 {
    crate::smp::exit_latch_slot().map_or(0, |l| l.load(Ordering::Acquire))
}

/// 收端半边（trap.rs SGI #2 臂调）：本地全量失效照旧无条件做；回执只认在席的
/// 请求——请求位在，回执计数才自增（支持 16 核，零越界）。
///
/// 回执绑请求（2026-12-08 smp-sched 道巡检）：原先无条件失效再回执。对飞自解
/// （[`wait_pending`] 里自己刷、自己回执）之后，那一发 SGI 还残留在 GIC 里，解蔽后
/// 被取到时会多发一次回执——而等待方只判「acks 动过」。同源同号的下一发 SGI 又会并进
/// 这一发：新的拆页请求被旧回执销账，发起方以为对核已经失效，对核却还没针对那一笔写
/// 失效过，可能已经重新缓存了旧映射。请求位由发起方先于发送置起、只在这里或自解处
/// 消费，所以「取到 SGI 而请求位不在」只可能是已经清过的那一发。
///
/// 失效为什么不跟着请求位走：并进来的那一发 SGI 说不清是替谁来的——多个发起方
/// （三核以上）的请求共用这一位请求，后到的请求位被先到的那次处理顺手清掉，它的
/// 那一笔写还要靠这次失效盖住。多发一次失效无害，少发一次有窗。
pub(crate) fn irq_ack() {
    let me = crate::smp::cpu_id();
    if me >= MAX_CORES {
        unsafe { crate::mmu::flush_local_all() };
        return;
    }
    register_cpu_online(me);
    let had_request = CORES[me].req_pending.swap(false, Ordering::AcqRel);
    // SAFETY: 本核 TLB 失效——IRQ 上下文，无共享结构触达。
    unsafe { crate::mmu::flush_local_all() };
    if had_request {
        CORES[me].acks.fetch_add(1, Ordering::Release);
    }
}

/// 探针专用（smp.rs S-4 4-1 probe ④）：给其余在线核置起请求，再裸发——不置闩、
/// 本核不留等待。收端只认在席的请求，裸发不置请求的话对核只收不回执。
pub(crate) fn probe_shoot_others() {
    let me = crate::smp::cpu_id();
    if me >= MAX_CORES {
        return;
    }
    register_cpu_online(me);
    let targets = ONLINE_MASK.load(Ordering::Acquire) & !(1u32 << me);
    let mut m = targets;
    while m != 0 {
        let t = m.trailing_zeros() as usize;
        m &= m - 1;
        if t < MAX_CORES {
            CORES[t].req_pending.store(true, Ordering::Release);
        }
    }
    // 置请求 → 发送不可重排（同 broadcast）。
    core::sync::atomic::fence(Ordering::SeqCst);
    send_others();
}

/// 裸发送（SGI #2 Others + 计数）——broadcast 的无闩内核件。
pub(crate) fn send_others() {
    // SAFETY: MMIO 写（SGI 生成寄存器，整字写钉板）；调用语境 IRQ 屏蔽。
    unsafe {
        crate::gic::send_sgi(crate::gic::SGI_TLB_SHOOTDOWN, crate::gic::SgiTarget::Others)
    };
    TX.fetch_add(1, Ordering::Relaxed);
}

/// 发端广播原语（支持 2..16 核全在线核位图快照 + 通知；单核短路零开销）。
pub fn broadcast() {
    if !crate::smp::par_enabled() {
        return;
    }
    let me = crate::smp::cpu_id();
    if me >= MAX_CORES {
        return;
    }
    register_cpu_online(me);
    let targets = ONLINE_MASK.load(Ordering::Acquire) & !(1u32 << me);
    if targets == 0 {
        return;
    }
    let mut m = targets;
    while m != 0 {
        let t = m.trailing_zeros() as usize;
        m &= m - 1;
        if t < MAX_CORES {
            let snap = CORES[t].acks.load(Ordering::Acquire);
            PEND_SNAPS[me].0[t].store(snap, Ordering::Relaxed);
            CORES[t].req_pending.store(true, Ordering::Release);
        }
    }
    CORES[me].pend_mask.store(targets, Ordering::Relaxed);
    CORES[me].pending.store(true, Ordering::Release);
    latch_set(LATCH_TLB);
    // 快照/置位 → 发送不可重排（SeqCst 栅）。
    core::sync::atomic::fence(Ordering::SeqCst);
    send_others();
}

/// 闩等待（per-CPU，支持 2..16 核与 `u32` 回绕安全回执校验；调用点必须零锁持有）。
fn wait_pending(me: usize) {
    if me >= MAX_CORES {
        return;
    }
    let mut remaining = CORES[me].pend_mask.load(Ordering::Relaxed);
    CORES[me].waiting.store(true, Ordering::Release);
    let mut spins: u32 = 0;
    let mut duel_self = false;
    if CORES[me].duel_ctx.load(Ordering::Acquire) {
        duel_self = CORES[me].req_pending.load(Ordering::Acquire);
        let t = if me < 2 { 1 - me } else { 0 };
        duel_rendezvous(me, t);
    }
    loop {
        // F0-3 多核对飞自解：若任一远端核同时向本核发起 shootdown，当场刷新本地 TLB 并推进 acks[me]。
        let pending = CORES[me].req_pending.swap(false, Ordering::AcqRel) || duel_self;
        duel_self = false;
        if pending {
            // SAFETY: 零锁上下文刷新本核本地 TLB。
            unsafe { crate::mmu::flush_local_all() };
            CORES[me].self_resolve.fetch_add(1, Ordering::Relaxed);
            // 若任一待等目标核亦在等待环内，归类为对飞自解。
            let mut wm = remaining;
            while wm != 0 {
                let t = wm.trailing_zeros() as usize;
                wm &= wm - 1;
                if t < MAX_CORES && CORES[t].waiting.load(Ordering::Acquire) {
                    CORES[me].self_resolve_duel.fetch_add(1, Ordering::Relaxed);
                    break;
                }
            }
            CORES[me].acks.fetch_add(1, Ordering::Release);
        }
        // 逐位清除已回执的目标核（Wave 2L：`wrapping_sub(snap) != 0` 免疫 `u32` 回绕）。
        let mut check = remaining;
        while check != 0 {
            let t = check.trailing_zeros() as usize;
            check &= check - 1;
            if t < MAX_CORES {
                let snap = PEND_SNAPS[me].0[t].load(Ordering::Relaxed);
                let cur = CORES[t].acks.load(Ordering::Acquire);
                if cur.wrapping_sub(snap) != 0 {
                    remaining &= !(1u32 << t);
                }
            } else {
                remaining &= !(1u32 << t);
            }
        }
        if remaining == 0 {
            break;
        }
        spins = spins.wrapping_add(1);
        if spins >= 400_000_000 {
            let t0 = remaining.trailing_zeros() as usize;
            let snap0 = if t0 < MAX_CORES {
                PEND_SNAPS[me].0[t0].load(Ordering::Relaxed)
            } else {
                0
            };
            panic!(
                "tlbshoot: 核{me} 回执等待楔死 rem={remaining:#x} t={t0} snap={snap0} ack={} tx={} pend=({},{})",
                ack_count(t0),
                tx_count(),
                CORES[0].pending.load(Ordering::Acquire),
                CORES[1].pending.load(Ordering::Acquire)
            );
        }
        core::hint::spin_loop();
    }
    CORES[me].waiting.store(false, Ordering::Release);
    CORES[me].pend_mask.store(0, Ordering::Relaxed);
    CORES[me].pending.store(false, Ordering::Release);
    latch_clear(LATCH_TLB);
}

/// TLDUEL 入环会合（双核验证臂专用）。
fn duel_rendezvous(me: usize, t: usize) {
    if me >= MAX_CORES || t >= MAX_CORES {
        return;
    }
    let k = CORES[me].duel_epoch.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
    let mut spins: u32 = 0;
    while CORES[t].duel_epoch.load(Ordering::Acquire) < k {
        spins = spins.wrapping_add(1);
        if spins >= DUEL_SYNC_SPINS {
            DUEL_SYNC_TIMEOUTS.fetch_add(1, Ordering::Relaxed);
            return;
        }
        core::hint::spin_loop();
    }
}

/// dispatch 尾等待点（零锁持有）。
pub fn sched_exit_check() {
    let me = crate::smp::cpu_id();
    if me < MAX_CORES
        && (CORES[me].pending.load(Ordering::Acquire) || exit_latch_read() & LATCH_TLB != 0)
    {
        wait_pending(me);
    }
}

/// F0-3 ktest 白盒探针：验证内联自解。
pub fn test_inline_consume_once() -> bool {
    let me = crate::smp::cpu_id();
    if me >= MAX_CORES {
        return false;
    }
    let before = CORES[me].acks.load(Ordering::Acquire);
    CORES[me].req_pending.store(true, Ordering::Release);
    if CORES[me].req_pending.swap(false, Ordering::AcqRel) {
        // SAFETY: 本核本地 TLB 刷新。
        unsafe { crate::mmu::flush_local_all() };
        CORES[me].acks.fetch_add(1, Ordering::Release);
    }
    CORES[me].acks.load(Ordering::Acquire) == before.wrapping_add(1)
        && !CORES[me].req_pending.load(Ordering::Acquire)
}

// ---- S-4 4-3：ASID 回卷 quiesce ----

pub fn roll_gen_bump() {
    ROLL_GEN.fetch_add(1, Ordering::Release);
}

pub fn roll_quiesce_arm() {
    crate::flush_all_asid();
    if !crate::smp::par_enabled() {
        QUIESCED_GEN.fetch_max(ROLL_GEN.load(Ordering::Acquire), Ordering::Release);
        return;
    }
    let me = crate::smp::cpu_id();
    if me < MAX_CORES {
        CORES[me].roll_pending.store(true, Ordering::Release);
    }
    latch_set(LATCH_ROLL);
    broadcast();
}

pub fn roll_quiesce_check() {
    let me = crate::smp::cpu_id();
    if me >= MAX_CORES {
        return;
    }
    if exit_latch_read() & LATCH_ROLL == 0 && !CORES[me].roll_pending.load(Ordering::Acquire) {
        return;
    }
    while QUIESCED_GEN.load(Ordering::Acquire) < ROLL_GEN.load(Ordering::Acquire) {
        let g = ROLL_GEN.load(Ordering::Acquire);
        broadcast();
        sched_exit_check();
        QUIESCED_GEN.fetch_max(g, Ordering::Release);
    }
    CORES[me].roll_pending.store(false, Ordering::Release);
    latch_clear(LATCH_ROLL);
}

// ---- 观测面 ----

pub(crate) fn exit_checks() {
    let l = exit_latch_read();
    if l & LATCH_TLB != 0 {
        let me = crate::smp::cpu_id();
        wait_pending(me);
    }
    if l & LATCH_ROLL != 0 {
        roll_quiesce_check();
    }
}

/// 指定核回执计数（支持 16 核，越界返 0）。
pub fn ack_count(core: usize) -> u32 {
    CORES.get(core).map_or(0, |c| c.acks.load(Ordering::Acquire))
}

/// SGI #2 实发送计数（等价镜实证项：单核相恒 0）。
pub fn tx_count() -> u32 {
    TX.load(Ordering::Relaxed)
}

/// 指定核 `(自解次数, 对飞自解次数)`（支持 16 核，越界返 `(0, 0)`）。
pub fn self_resolve_count(core: usize) -> (u32, u32) {
    CORES.get(core).map_or((0, 0), |c| {
        (
            c.self_resolve.load(Ordering::Relaxed),
            c.self_resolve_duel.load(Ordering::Relaxed),
        )
    })
}

/// F0-3 观测取数口（CPU0/CPU1 向后兼容接口）。
pub fn self_resolve_counts() -> [(u32, u32); 2] {
    [self_resolve_count(0), self_resolve_count(1)]
}

/// TLDUEL 会合语境进入。
pub fn duel_ctx_enter() {
    let me = crate::smp::cpu_id();
    if me < MAX_CORES {
        CORES[me].duel_ctx.store(true, Ordering::Release);
    }
}

/// TLDUEL 会合语境退出。
pub fn duel_ctx_exit() {
    let me = crate::smp::cpu_id();
    if me < MAX_CORES {
        CORES[me].duel_ctx.store(false, Ordering::Release);
    }
}

/// TLDUEL 会合超时次数（验证臂断言为 0——非零即对飞计数不可信）。
pub fn duel_sync_timeouts() -> u32 {
    DUEL_SYNC_TIMEOUTS.load(Ordering::Relaxed)
}

/// 回卷代数（4-3 相 4 断言面：force_near_roll 后须 ≥1）。
pub fn roll_gen() -> u32 {
    ROLL_GEN.load(Ordering::Acquire)
}

/// 已 quiesce 最高代数（4-3 相 4 断言面：驱动毕须追平 roll_gen）。
pub fn quiesced_gen() -> u32 {
    QUIESCED_GEN.load(Ordering::Acquire)
}
