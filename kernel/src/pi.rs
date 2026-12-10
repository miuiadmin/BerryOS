//! PI（优先级继承）捐赠——`IPC设计.md` §2.1「QNX 发送者语义」的 v1 落地
//! （4-3b，拆步表步 4-3 前半；intent 五件套随 4-3c 并入同一框架）。
//!
//! 微内核服务化后软实时的命门在 IPC：高优 client 阻塞在 channel、低优
//! server 拿不到 CPU，优先级反转经服务链放大（Mars Pathfinder 教科书案例）。
//! BerryOS 的有界队列（深度 8）把 QNX「send/recv 双方同睡一个 channel」的
//! 结构解耦了——**接收方持有 peer 端点 handle、可能阻塞在任何对象上**，故
//! 捐赠边不靠 channel 结构本身，而靠 handle 表反查：
//!
//! - **donor**（捐赠方）= SLEEPQ 上挂在**单一 channel 对象**（非 WAIT_ANY
//!   哨兵）且请求位含内核派生位（READABLE/WRITABLE）的睡眠者：
//!   等 WRITABLE（对端队列满，等腾位）→ 解锁动作 = 有人 **recv peer**；
//!   等 READABLE（本端队列空，等消息）→ 解锁动作 = 有人 **send peer**。
//! - **受捐方** = 持有 peer 端点且带对应解锁 right（RECV / SEND）的任务
//!   ——**SLEEPQ 在队者，或本核 RQ 在环且持有面可识别（`proc_tag != 0`）
//!   者**（形 B 前只扫 SLEEPQ = runnable 受捐盲区：高优 donor 阻塞时低优
//!   持有者已在 RUNQUEUE，boost 永远落不到持有者头上——教科书 Mars
//!   Pathfinder 无界反转；R3 实时分析定性为最大残留风险，本形收口）——
//!   多持有者全捐（任一可解锁）。共享表（`proc_tag==0`）runnable 者不作
//!   受捐方（「视作持有一切」粗粒度对环上是 4-5a 式喷洒——fa 对实证；
//!   睡眠者面 J7 语义不变）。Event 等待不构成边（无 peer 结构、signal 方
//!   多方——v2 再议）。
//!
//! **全图重推、零增量簿记**（对 QNX 式「链解除」的取舍）：每次 SLEEPQ 变更
//! （block 睡下后 / wake 真摘到人后 / 强杀臂经 `set_sleepq_hook` 注入——扫过
//! 队列没摘到人的唤醒不发；超时扫描每拍发一次，不论是否摘到人——它兼任睡眠
//! 者有效优先级的周期刷新）+ handle close / replace 之后、句柄随消息转出与
//! 收进之后、进程或线程启动入环之后，从零推导整张捐赠图——清零在队者与本核在环者的受捐额 → 不动点迭代
//! 传播（每轮一跳）→ 刷 effective。无解除遗漏、无 stale boost；代价是每次
//! 事件一遍全图重算——清零趟与尾趟走一遍睡眠者与在环者，建相趟按持有表
//! 去重后每张表对全部捐赠者键只扫一遍槽（[`build_edge_cache`]），再按
//! 捐赠者 × 候选者展开边序列。建相趟原是「每个捐赠者 × 每个候选者 × 该
//! 候选者整张表」的嵌套扫描：2026-11-25 开机自测实测每次重推四千拍、九成
//! 在建相趟（捐赠者 8.66 个 × 共享表睡眠者 13 个 × 共享表 196 槽），ping-pong
//! 一次往返三趟重推占去八成。增量簿记（只重算受影响的链）留待规模再扩时
//! 换。
//! **P2 门控**（常态免付）：重推要产生任何改动，必要条件 = 队上有 donor
//! 可能（等派生位者，[`recompute_locked`] 入口门）或有待清 boost——双零
//! 时整体跳过（计数维护/不变式见 `sched.rs` P2 块注释；真有捐赠边的场景
//! 计数必非零，门恒放行）。
//!
//! **冻结语义（形 B 后）**（「server 处理消息期间持有」的 v1 形态）：重推
//! 清/算 **SLEEPQ 在队者 + 本核 RQ 在环者**——受捐方被唤醒离队入环后由
//! 后续重推**继续重算**（资源已就绪的边自然消失、仍被等资源的边保真重
//! 推导）；环上 boost 只在 **P2 门闭窗**（双零跳过）内冻结随行，门开或
//! 任务自身入睡时清零回落（=「reply 即回退」的无 reply 等价物，见 §2.1
//! intent 五件套之 1）。长跑不睡且门常闭者 boost 挂着——QNX 语义本就
//! 如此，v1 接受。**SMP 残留**：RQ 扫描只罩本核环——对核环上的持有者
//! 收口需远核 RQ 锁（SQ→双 RQ 升序序合法，v2 议）。
//!
//! **链式有界**：不动点迭代轮帽 [`PI_MAX_HOPS`]（8）= 阻塞链深上限的执法点
//! ——每轮传播一跳，8 轮到不了的链尾按已达 boost 处理，**不 panic**（syscall
//! 边界纪律）。持有环（A 持 e1 睡 e2、B 持 e2 睡 e1）在 max 语义下单调有界
//! 不发散，轮帽兜底。
//!
//! **零分配纪律**：`recompute` 挂在 IRQ 屏蔽热路径（block/wake 尾）——全程
//! 只读指针、写字段，无任何分配（3-4c try 化批堵住的 OOM-panic 面不得从这里
//! 重开）。

use crate::handle::{HandleTable, KernelObj, ObjRef, Rights};
use berry_sched::{Task, WAIT_ANY, PERCPU_SLOTS};
use berry_wqmatch::WaitKey;
use core::cell::Cell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};

// ---- W3-Q5 单源外迁（berry-piface 纯函数面）----
// donor 资格判（五拒 + 配对律）与轮帽常量的唯一事实源在
// `berry_piface`（host 可测钉板，18 测）；本模块保留锁窗/SLEEPQ 反查/
// retain 钉住的机械面，资格判定逐字消费 crate 函数——零第二实现。
pub use berry_piface::PI_MAX_HOPS;
use berry_piface::ObjKind;

/// 注册 PI 重推钩子（boot 期、首个切换发生前调用——`telemetry::init` 同位）。
/// 此后每次 SLEEPQ 变更（block 睡下后 / wake 摘队后）自动全图重推。
/// c-2b slice 4 起注册**持窗版** [`recompute_locked`]（发射点 SQ 已持——
/// 钩子体不自取 SQ，F-L2 不可重入立法）。
pub fn init() {
    berry_sched::set_sleepq_hook(Some(recompute_locked));
}

/// 全图重推捐赠图（零增量簿记；见模块注释）——**自持窗版**（c-2b slice 4
/// 起拆层）：SQ 窗自包 body，手动调用面（ktest PI 直调）用本版。表读随
/// SQ→表 冻结序正嵌套（复核 C1）。
pub fn recompute() {
    let sq_phys = berry_sched::sq_lock(); // 位感知退化形（c-2c slice 2a）
    recompute_locked();
    berry_sched::sq_unlock(sq_phys);
}

/// [`recompute`] 的持窗版 body：**SQ 已持**契约——全部发射点（block 双切
/// 点 / `wake_matching_locked` / `fast_wake_locked` / `expire_timeouts` /
/// kill SLEEPQ 臂）一律在 SQ 窗内发射本钩子，钩子体不再自取 SQ（同锁重入
/// = 同核自锁）。拆层前本函数体即钩子体且零自取 = KL 在场时段纯结构等价。
/// 表读（`holder_table`）3-1b 起收 **KL 子窗**（SQ→表 正序嵌套 = 终态
/// 七层冻结序——KL 归表锁本职、最内层；C20 后表读必经 KL 的常驻面之一）。
fn recompute_locked() {
    // P2 门控：等派生位睡眠者（donor 面必要条件）与 pi≠0 睡眠者（冻结
    // boost 清零面）双零 ⇒ 清零趟 / 传播趟 / 尾刷全程空转——整体跳过
    // （省 KL 取放 + 双趟全扫；常态 IPC 无捐赠边即此路）。计数由 sched
    // 侧在 SLEEPQ 两机械面精确维护（不变式与安全性论证 → sched.rs P2
    // 块注释）；本入口恒在 SQ 窗内发射（五发射点 + 自持窗手动面），读
    // 写点同窗无竞态。门常开方向的劣化 = 性能损失非正确性损失。
    // **门对形 B 的覆盖**：环上受捐的必要条件仍是「队上有 donor 可能」
    //（①非零 ⇒ 传播趟能到环上持有者）；②只数睡眠者 = 环上 stale boost
    // 的冻结面（门闭 ⇒ 冻结随行，任务入睡时经 pi_count_add 重开——
    // 语义见模块注「冻结语义（形 B 后）」）。
    if !berry_sched::pi_recompute_needed() {
        return;
    }
    PI_RECOMPUTES[pi_cpu()].fetch_add(1, Ordering::Relaxed);
    // 形 B：RQ 窗先行——受捐盲区收口（runnable 持有者进重推全域）。锁序
    // = 终态七层冻结序升序前缀 SQ（已持）→ RQ →（KL 子窗）；KL 子窗必须
    // 晚开早闭（KL 取用点一律结构先取 KL 后取）。SVC 窗入口已预取结构位
    // 的发射面（wait/send 族 / thread_sleep / kill 全谱）位感知退化免物理
    // 取放——热路径零新增锁活动；IRQ/tick 与 ktest/boot 窗真取（无同核
    // 重入，论证 → sched.rs `pi_rq_lock` 注）。
    let rq_phys = berry_sched::pi_rq_lock();
    // 第一趟：清零**在队者 + 本核在环者**的受捐额（形 B 前 runnable 者
    // 只能冻结尾趟值——盲区半边即此）；Wave 3+4 同步清零 `pi_uclamp_min`
    // 容量下限继承额。纯 Task 字段写，不触表——KL 窗外合法。
    berry_sched::for_each_sleeper(|t| {
        t.pi_inherited = 0;
        t.pi_uclamp_min = 0;
    });
    berry_sched::for_each_runnable(|t| {
        t.pi_inherited = 0;
        t.pi_uclamp_min = 0;
    });

    // 不动点迭代：每轮沿边传播一跳。`Cell` 规避嵌套闭包的可变捕获冲突。
    // 3-1b：整段包 KL 子窗——内层 `holder_table` 反查读 bootstrap 表，
    // 表读必经 KL（终态锁序 SQ→KL 正序嵌套；粗窗 = 重推期间表变更被
    // KL 串行，与发射点 SQ 串行叠成一致快照）。**位感知退化（判据 =
    // HAL 持有者镜像非任务位）**：SVC TABLE 类主体（KL 已持）内经
    // wake/block/close 发射本钩 → 跳物理取放防同核重入自旋死锁——
    // 任务位不够（ktest/boot 窗 CURRENT=null 位记账不存在，而 HAL 直取
    // 的 KL 物理持有态真实，sys_handle_close 直调面即此形态）；IRQ/tick
    // 语境镜像**g3-1c-2 起非恒 0**——解蔽窗内 tick/SGI 打断持 KL 的 send/recv
    // 主体时走同款退化跳过支（持有者被断未并跑，判据问锁本身故两语境同正）；
    // 窗外语境镜像仍恒 0 照常真取（`kern_lock::kl_held` 判据注）。
    // 未持臂经 irqsave 守卫取（雷 2 纪律：屏蔽先于取锁；出口只放所取之锁并
    // 恢复入口 DAIF——现役发射点都在屏蔽态，行为不变）；在身臂不另取。
    let kl_phys = !berry_hal_aarch64::kern_lock::kl_held();
    let kl_sub_guard = if kl_phys {
        Some(berry_hal_aarch64::kern_lock::kern_acquire_irqsave_reentrant())
    } else {
        None
    };
    // W3-Q99（02 号机会二刀 b）：传播相静态边缓存。三窗（SQ 已持 → RQ →
    // KL 子窗）冻结下，边资格的判据面——donor 的 wait_obj/wait_signals/
    // peer 指针、cand 的 proc_tag 与表内容——跨全部 8 跳静态（传播只写
    // pi_inherited 与 changed 标志，不触任何边资格字段）。故首跳建相时把
    // 命中的 (donor → cand) 真边收入 [`PI_EDGE_CACHE`] 有界数组，余跳只
    // 迭代边对（免每跳每 donor 的 donor_edge 解引用 + 每 cand 的
    // holder_table 反查与 holder_has 全槽扫——原最贵项 O(donor×候选×槽)
    // 降为 O(真边)）。**溢出全回退**：真边数超 [`PI_EDGE_CAP`] 时本趟
    // 置 `cached = false`，8 跳全走下方原路径（语义兜底，v1 睡眠者
    // 个位数下不可达；host 钉板 piface::propagate_cached 对拍两形终态
    // 逐位一致）。边的应用序 = 建相发现序 = 原「外 donor 链序、内 cand
    // SLEEPQ→RQ 序」的同序展开——同轮实时可见律的中间态亦逐位保持。
    let cached = Cell::new(true);
    build_edge_cache(&cached);
    if cached.get() {
        // 缓存形：每跳只迭代真边对。建相趟纯收集零应用——溢出回退侧由此
        // 保持「从同一初始态起跳」的逐位等价（host 钉板
        // `piface::propagate_cached` 对拍两形终态）。
        for _ in 0..PI_MAX_HOPS {
            if !propagate_edges_cached() {
                break; // 不动点：再无传播
            }
        }
    } else {
        for _ in 0..PI_MAX_HOPS {
            if !propagate_full() {
                break; // 不动点：再无传播
            }
        }
    }
    drop(kl_sub_guard);

    // 尾趟：刷在队者 + 本核在环者 effective。环上者同刷——boost 只有落进
    // prio_effective 才被 pick/try_preempt 消费（形 B 的行为出口即此；公式
    // 与 pick 侧 policy::apply 同一：max(base + 策略权重, pi_inherited)，
    // weight_of 免锁读——RQ 窗内合法）。纯字段算术不触表。顺带重数回写
    // 两门控计数（P2 第三收口点**双扩展**——W3-Q94 刀 a）：② pi≠0 在队者
    // 个数（重推是在队者 pi_inherited 唯一写者，写尾即精确对账）与
    // ① donor 判据命中数（入队同款判据 keyroute 单源——d_eff 此刻含本
    // 轮传播终值，入队 d_eff=0 睡眠中被抬 pi 者在此补登；**环上受捐者不
    // 进两计数**——计数语义 = 睡眠者面，环上 boost 的清零由「donor 在队
    // ⇒ ①非零 ⇒ 门开」罩住，门闭冻结随行经 pi_count_add 于入睡时重新
    // 入账，口径闭环）。
    let boosted = Cell::new(0u32);
    let donors = Cell::new(0u32);
    berry_sched::for_each_sleeper(|t| {
        berry_sched::refresh_effective(t);
        if t.pi_inherited != 0 || t.pi_uclamp_min != 0 {
            boosted.set(boosted.get() + 1);
        }
        // W3-Q94 + Wave 2AR 判定单源（入队同款三合判据 + uclamp 地板扩展）。
        if berry_wqmatch::keyroute::pi_donor_candidate_uclamp(
            t.wait_obj,
            t.wait_signals,
            t.prio_effective.max(t.pi_inherited),
            t.donor_uclamp_floor(),
        ) {
            donors.set(donors.get() + 1);
        }
    });
    berry_sched::for_each_runnable(|t| berry_sched::refresh_effective(t));
    berry_sched::pi_boost_recount(boosted.get());
    berry_sched::pi_derived_recount(donors.get());
    // RQ 窗闭（后于 KL 子窗——开窗序的严格逆）。
    berry_sched::pi_rq_unlock(rq_phys);
}

// ---- W3-Q99（02 号机会二刀 b）：传播相静态边缓存 ----
//
// 结构与容量：真边 (donor, cand) 对的收入数组。`NonNull<Task>` 指针在
// 三窗冻结下跨全 8 跳有效（retain 钉住纪律 + 钩子发射点任务集不变），
// 故边只存指针对——零分配纪律不破（const 数组，无运行期分配）。容量
// 64 = 真边子上界估算（v1 睡眠者个位数、每 donor 真受捐者个位数——64
// 已是宽松帽；超过即整体回退原路径，语义零损失）。static mut 形态与
// SLEEPQ/KEY_HEADS 同款（单核 IRQ 屏蔽窗内访问；writable_globals
// 在册登记——auto_group 判 kernel/src/pi.rs 归 other）。
const PI_EDGE_CAP: usize = 64;

/// 单条真边：donor → cand 指针对（身份键，跨 8 跳不解引用语义）。
#[derive(Clone, Copy)]
struct EdgeSlot {
    donor: NonNull<Task>,
    cand: NonNull<Task>,
}

static mut PI_EDGE_CACHE: [EdgeSlot; PI_EDGE_CAP] =
    [EdgeSlot { donor: NonNull::dangling(), cand: NonNull::dangling() }; PI_EDGE_CAP];
/// 缓存内有效边数（0 = 空；建相趟入口重置——每趟重建无陈旧边）。
static mut PI_EDGE_LEN: usize = 0;

// ---- 建相趟表主序一遍扫（2026-11-25）的工作区 ----
//
// 入册容量：捐赠者 / 受捐候选者 / 候选者的持有表。任一入册数超现行容量
// （生产面恒为各上限）即整趟回退原路径 [`propagate_full`]——语义零损失，
// 只是慢。static mut 形态与 [`PI_EDGE_CACHE`] 同款（单核 IRQ 屏蔽窗内访问）。
const PI_DONOR_MAX: usize = PI_EDGE_CAP;
const PI_CAND_MAX: usize = 512;
const PI_TABLE_MAX: usize = 64;

/// 建相趟工作区（零分配纪律——const 数组，无运行期分配；每趟入口计数清零）。
struct PiBuild {
    /// 捐赠者（SLEEPQ 序 = 原外层序）。
    donors: [NonNull<Task>; PI_DONOR_MAX],
    n_donors: usize,
    /// 捐赠者键（与 donors 同下标）：(peer 端点地址, 解锁所需 right 集)。
    keys: [(usize, Rights); PI_DONOR_MAX],
    /// 受捐候选者（睡眠者序 → 本核在环的非共享表者序 = 原内层序）。
    cands: [NonNull<Task>; PI_CAND_MAX],
    /// 候选者的持有表下标（与 cands 同下标）。
    cand_tbl: [u8; PI_CAND_MAX],
    n_cands: usize,
    /// 候选者的持有表（去重；下标 = cand_tbl 的值）。
    tables: [Option<NonNull<HandleTable>>; PI_TABLE_MAX],
    n_tables: usize,
    /// 各表对键集的命中位图（第 d 位 = 该表持有第 d 个捐赠者的 peer 且带
    /// 其所需 right）。
    hits: [u64; PI_TABLE_MAX],
    /// 边序列展开的暂存 (捐赠者下标, 候选者下标)——下标即边序。
    edges: [(u8, u16); PI_EDGE_CAP],
}

impl PiBuild {
    const fn new() -> Self {
        Self {
            donors: [NonNull::dangling(); PI_DONOR_MAX],
            n_donors: 0,
            keys: [(0, 0); PI_DONOR_MAX],
            cands: [NonNull::dangling(); PI_CAND_MAX],
            cand_tbl: [0; PI_CAND_MAX],
            n_cands: 0,
            tables: [None; PI_TABLE_MAX],
            n_tables: 0,
            hits: [0; PI_TABLE_MAX],
            edges: [(0, 0); PI_EDGE_CAP],
        }
    }
}

static mut PI_BUILD: PiBuild = PiBuild::new();

/// 建相趟的现行入册容量（下标 0 捐赠者 / 1 候选者 / 2 持有表）：生产面恒为
/// 各上限；ktest 调小以钉溢出回退分支。
static PI_BUILD_CAPS: [AtomicUsize; 3] =
    [AtomicUsize::new(PI_DONOR_MAX), AtomicUsize::new(PI_CAND_MAX), AtomicUsize::new(PI_TABLE_MAX)];

/// 建相趟回退原路径的累计次数（诊断计数——ktest 对拍「确实走了回退分支」）。
static PI_FALLBACKS: AtomicU32 = AtomicU32::new(0);

/// PI 全图重推的累计次数（诊断计数：门开后本核每重推一次加一，门闭跳过不计
/// ——ktest 对拍「零命中唤醒不重推」）。**按核分计**：对核每拍的超时扫描也
/// 重推，全局计数在多核靴里对不上精确值。Wave 2AV 起槽宽随
/// `berry_balface::PERCPU_SLOTS`（经 `berry_sched` 单源 re-export）泛化。
static PI_RECOMPUTES: [AtomicU64; PERCPU_SLOTS] =
    [const { AtomicU64::new(0) }; PERCPU_SLOTS];
/// 其中由「句柄随消息转移」的显式重推点发出的次数（按核分计——验收臂判
/// 「显式点恰发一次」用）。
static PI_TRANSFER_RECOMPUTES: [AtomicU64; PERCPU_SLOTS] =
    [const { AtomicU64::new(0) }; PERCPU_SLOTS];

#[inline]
fn pi_cpu() -> usize {
    berry_hal_aarch64::smp::cpu_id().min(PERCPU_SLOTS - 1)
}

/// 本核 PI 全图重推的累计次数（门开后的每一次）。
pub fn recompute_count() -> u64 {
    PI_RECOMPUTES[pi_cpu()].load(Ordering::Relaxed)
}

/// 本核由句柄随消息转移的显式重推点发出的次数。
pub fn transfer_recompute_count() -> u64 {
    PI_TRANSFER_RECOMPUTES[pi_cpu()].load(Ordering::Relaxed)
}

/// 句柄随消息转移之后的全图重推（发送者表交出、接收者表收进）——与
/// [`recompute`] 同一重推，另记一次显式点。
pub fn recompute_transfer() {
    PI_TRANSFER_RECOMPUTES[pi_cpu()].fetch_add(1, Ordering::Relaxed);
    recompute();
}

/// ktest 注入面：调小建相趟的现行入册容量（各自夹到上限；取 0 即恒回退）
/// ——钉「任一入册数超限整趟回退原路径」的三条分支；边帽分支另由真边数
/// 超 [`PI_EDGE_CAP`] 钉。生产面不调。
pub fn ktest_set_build_caps(donors: usize, cands: usize, tables: usize) {
    PI_BUILD_CAPS[0].store(donors.min(PI_DONOR_MAX), Ordering::Relaxed);
    PI_BUILD_CAPS[1].store(cands.min(PI_CAND_MAX), Ordering::Relaxed);
    PI_BUILD_CAPS[2].store(tables.min(PI_TABLE_MAX), Ordering::Relaxed);
}

/// ktest 注入面：入册容量复位到各上限。
pub fn ktest_reset_build_caps() {
    ktest_set_build_caps(usize::MAX, usize::MAX, usize::MAX);
}

/// 建相趟回退原路径的累计次数。
pub fn fallback_count() -> u32 {
    PI_FALLBACKS.load(Ordering::Relaxed)
}

/// ktest 对拍面：最近一趟建相（缓存形）的边序列——`(donor, cand)` 任务地址
/// 对按边序抄进 `out`（容量不足只抄前缀），返回边数。须在 [`recompute`]
/// 之后、IRQ 屏蔽的直调语境里调（ktest 直调段）。
pub fn ktest_last_edges(out: &mut [(usize, usize)]) -> usize {
    // SAFETY: ktest 直调段单核顺序访问；只读最近一趟建相写定的边缓存。
    let n = unsafe { PI_EDGE_LEN };
    for (i, slot) in out.iter_mut().enumerate().take(n) {
        // SAFETY: 同上；下标在 PI_EDGE_LEN 内的槽有效。
        let e = unsafe { PI_EDGE_CACHE[i] };
        *slot = (e.donor.as_ptr() as usize, e.cand.as_ptr() as usize);
    }
    n
}

/// 建相趟（表主序一遍扫，2026-11-25）：单遍全扫收集真边（`donor_edge` 判过
/// + 两域受捐判定命中），**纯收集零应用**——pi_inherited 清零后起跑的传播
/// 语义与原路径逐位一致（建相不改任何 pi 字段，两形同初始态）。
///
/// 四步：① 受捐候选者入册（睡眠者全体 → 本核在环的非共享表者——共享表
/// runnable 不捐的喷洒护栏与原路径同款）并按持有表去重；② 捐赠者入册
/// （SLEEPQ 序）；③ 每张表对全部捐赠者键只扫一遍槽（[`HandleTable::
/// holder_hits`]）；④ 按原嵌套序（外捐赠者、内候选者）展开边序列
/// （`berry_piface::edge_build_table_major`）。原形对每个捐赠者 × 每个候选
/// 者各扫一遍该候选者整张表——候选者共享表时（内核任务的内核侧共享表、
/// 同进程线程的进程表）是重复劳动。
///
/// 溢出（任一入册数超现行容量，或真边 > [`PI_EDGE_CAP`]）置
/// `cached = false`，调用方整趟回退原路径——语义零损失。
fn build_edge_cache(cached: &Cell<bool>) {
    // SAFETY: SLEEPQ 同款单核顺序访问契约（recompute_locked 的 SQ 窗内
    // 调用；IRQ 屏蔽窗内无并发写者）。
    let b = unsafe { &mut *core::ptr::addr_of_mut!(PI_BUILD) };
    b.n_donors = 0;
    b.n_cands = 0;
    b.n_tables = 0;
    // SAFETY: 同上。
    unsafe {
        PI_EDGE_LEN = 0;
    }
    let (cap_d, cap_c, cap_t) = (
        PI_BUILD_CAPS[0].load(Ordering::Relaxed),
        PI_BUILD_CAPS[1].load(Ordering::Relaxed),
        PI_BUILD_CAPS[2].load(Ordering::Relaxed),
    );
    let over = Cell::new(false);
    // ① 受捐候选者入册 + 按持有表去重。两域序 = 原内层序（SLEEPQ 先、RQ
    // 后）——边应用序与原路径逐条同序，同轮实时可见律的中间态亦保持。
    let mut add_cand = |cand: &Task| {
        if b.n_cands >= cap_c {
            over.set(true);
            return;
        }
        let tbl = holder_table_of(cand);
        let mut idx = b.n_tables;
        for (t, slot) in b.tables[..b.n_tables].iter().enumerate() {
            if *slot == Some(tbl) {
                idx = t;
                break;
            }
        }
        if idx == b.n_tables {
            if b.n_tables >= cap_t {
                over.set(true);
                return;
            }
            b.tables[idx] = Some(tbl);
            b.n_tables += 1;
        }
        b.cands[b.n_cands] = NonNull::from(cand);
        b.cand_tbl[b.n_cands] = idx as u8;
        b.n_cands += 1;
    };
    berry_sched::for_each_sleeper(|c| add_cand(c));
    berry_sched::for_each_runnable(|c| {
        if c.proc_tag != 0 {
            add_cand(c);
        }
    });
    // ② 捐赠者入册（SLEEPQ 序 = 原外层序）。
    berry_sched::for_each_sleeper(|d| {
        let Some((peer, need)) = donor_edge(d) else { return };
        if b.n_donors >= cap_d {
            over.set(true);
            return;
        }
        b.donors[b.n_donors] = NonNull::from(d);
        b.keys[b.n_donors] = (peer.as_ptr() as usize, need);
        b.n_donors += 1;
    });
    if over.get() {
        PI_FALLBACKS.fetch_add(1, Ordering::Relaxed);
        cached.set(false);
        return;
    }
    // ③ 表主序一遍扫：三窗冻结下表内容跨全 8 跳静态，每表扫一遍即得全部键
    //    的持有判定。
    for t in 0..b.n_tables {
        let tbl = b.tables[t].expect("PI：候选者的持有表下标在册");
        // SAFETY: 表指针来自 holder_table_of——三窗冻结下无并发销毁。
        // Lock Model #62 Wave 2A：无通道句柄的表 O(1) 跳过，免全槽扫描。
        let ht = unsafe { tbl.as_ref() };
        b.hits[t] = if ht.has_channels() {
            ht.holder_hits(&b.keys[..b.n_donors])
        } else {
            0
        };
    }
    // ④ 展开边序列（外捐赠者、内候选者——与原嵌套扫描逐条同序）。
    let built = berry_piface::edge_build_table_major(
        &b.cand_tbl[..b.n_cands],
        &b.hits[..b.n_tables],
        b.n_donors,
        &mut b.edges,
    );
    match built {
        Ok(0) => {}
        Ok(n) => {
            for i in 0..n {
                let (d, c) = b.edges[i];
                // SAFETY: 任务指针来自 for_each_* 迭代器——三窗冻结下跨全 8 跳
                // 钉住（retain 纪律），存裸指针对仅作边身份；PI_EDGE_CACHE
                // 写窗 = recompute_locked 的三窗内，与 SLEEPQ 访问同契约。
                unsafe {
                    PI_EDGE_CACHE[i] = EdgeSlot {
                        donor: b.donors[d as usize],
                        cand: b.cands[c as usize],
                    };
                }
            }
            // SAFETY: 写方限本函数（SQ 窗内串行）。
            unsafe {
                PI_EDGE_LEN = n;
            }
        }
        Err(_) => {
            PI_FALLBACKS.fetch_add(1, Ordering::Relaxed);
            cached.set(false);
        }
    }
}

/// Scheduler v2.0 Wave 3+4：计算捐赠者的容量下限捐赠额（Q10，0..=1024）。
///
/// 单源实现 = [`Task::donor_uclamp_floor`]（sched crate）：
/// 1. 任务自身的 `effective_uclamp_min()` 与本轮实时传播的
///    `pi_uclamp_min` 取大；
/// 2. INTERACTIVE / LATENCY_CRITICAL / `d_eff > 0` 各自给地板；
/// 3. 三路取 max 后钳到 1024。
///
/// Wave 2AR 起该地板也进 PI 重推门（`pi_donor_candidate_uclamp`），
/// clamp-only donor 不再被 prio-only 计数关在门外。
#[inline]
fn donor_uclamp_floor(donor: &Task) -> u32 {
    donor.donor_uclamp_floor()
}

/// 缓存形传播一跳：只迭代真边对（免 donor_edge 解引用 + holder_table
/// 反查 + holder_has 全槽扫——原每跳最贵项 O(donor×候选×槽) 降为
/// O(真边)）。同步传播 `pi_inherited` 与 `pi_uclamp_min`（Wave 3+4 容量下限
/// 继承）。返回本轮是否有变化。
fn propagate_edges_cached() -> bool {
    let changed = Cell::new(false);
    // SAFETY: 读 len 与边数组同窗（recompute_locked 三窗内调用）。
    let n = unsafe { PI_EDGE_LEN };
    for i in 0..n {
        // SAFETY: 建相趟存入的指针在三窗冻结 + retain 钉住下有效；本函数
        // 只在 recompute_locked 的 KL 子窗内调用（与建相同窗）。
        let mut slot = unsafe { PI_EDGE_CACHE[i] };
        // SAFETY: 同上——donor 只读；先结束共享借用再取 cand 可变借用，避免自环别名。
        let (d_eff, d_uclamp) = {
            let donor = unsafe { slot.donor.as_ref() };
            (
                donor.prio_effective.max(donor.pi_inherited),
                donor_uclamp_floor(donor),
            )
        };
        // SAFETY: 同上——cand 需写 pi_inherited / pi_uclamp_min（本传播唯一写点，
        // 与原路径同一 Task 字段，KL 窗内合法）。
        let cand = unsafe { slot.cand.as_mut() };
        if d_eff > cand.pi_inherited {
            cand.pi_inherited = d_eff;
            changed.set(true);
        }
        if d_uclamp > cand.pi_uclamp_min {
            cand.pi_uclamp_min = d_uclamp;
            changed.set(true);
        }
    }
    changed.get()
}

/// 原路径传播一跳（溢出回退面）：与缓存形逐字等价的原始扫描（同步传播
/// `pi_inherited` 与 `pi_uclamp_min`）。
fn propagate_full() -> bool {
    let changed = Cell::new(false);
    // 外层走裸指针形 `for_each_sleeper_ptr`（2026-12-09 smp-sched 道）：读完 donor 的
    // 四个 Copy 标量即结束短 `&Task` 借用，再进内层 `for_each_sleeper` 构造 `&mut Task`，
    // 消除原先嵌套 `for_each_sleeper` 在 `cand == donor` 时同时持有两枚 `&mut Task` 的
    // Rust 别名 UB（与 `propagate_edges_cached` 避免自环别名同律）。
    berry_sched::for_each_sleeper_ptr(|donor_ptr| {
        let (peer, need, d_eff, d_uclamp) = {
            // SAFETY: SQ + RQ + KL 三窗冻结下指针有效且此刻无对该节点的可变借用。
            let donor = unsafe { donor_ptr.as_ref() };
            let Some((peer, need)) = donor_edge(donor) else { return };
            // donor 的有效优先级 = max(尾趟才刷的 prio_effective, 本轮**实时**的
            // pi_inherited)——后者是链式传播的命门。
            (
                peer,
                need,
                donor.prio_effective.max(donor.pi_inherited),
                donor_uclamp_floor(donor),
            )
        };
        berry_sched::for_each_sleeper(|cand| {
            let Some(ht) = holder_table(cand) else { return };
            if ht.has_channels() && ht.holder_has(peer, need) {
                if d_eff > cand.pi_inherited {
                    cand.pi_inherited = d_eff;
                    changed.set(true);
                }
                if d_uclamp > cand.pi_uclamp_min {
                    cand.pi_uclamp_min = d_uclamp;
                    changed.set(true);
                }
            }
        });
        // 形 B：本核 RQ 受捐扫描（与 SLEEPQ 受捐同形——判定同一
        // `holder_has`）。donor 所等资源的 peer 端点持有者可能正
        // runnable（高优 client 阻塞、低优 server 在环等 CPU——
        // Mars Pathfinder 形态）：boost 只有写进环上持有者的
        // pi_inherited 并经尾趟刷进 prio_effective，pick 才看得见。
        // 钩子发射点与入睡摘环序保证 SLEEPQ/RQ 任务集此刻不相交
        //（block 先摘环后发钩 / wake 先入环后发钩）——无双访。
        // **共享表护栏（形 B 边界）**：`proc_tag==0`（内核侧共享表——
        // 「视作持有表内一切」的 v1 粗粒度）的 runnable 者不作受捐方
        // ——粗粒度对睡眠者无害（J7 面，4-3b 起语义不变），对环上是
        // 4-5a 式 boost 喷洒：任一 donor 入睡即全环抬升（fa 对实证
        // ——pong(32) 一睡、共享表全环任务喷到 32：矩阵优先级塌平
        // G1.5 超时 + ping 升 32 塌掉 32>16 直切契约）。受捐方须
        // 真实可识别（proc_tag≠0 = EL0 进程表/spawn_with_tag 私有表
        // ——生产 client/server 拓扑即此形）。
        berry_sched::for_each_runnable(|cand| {
            if cand.proc_tag == 0 {
                return; // 共享表 runnable：不可识别持有面——不捐（喷洒护栏）
            }
            let Some(ht) = holder_table(cand) else { return };
            if ht.has_channels() && ht.holder_has(peer, need) {
                if d_eff > cand.pi_inherited {
                    cand.pi_inherited = d_eff;
                    changed.set(true);
                }
                if d_uclamp > cand.pi_uclamp_min {
                    cand.pi_uclamp_min = d_uclamp;
                    changed.set(true);
                }
            }
        });
    });
    changed.get()
}

/// donor 的捐赠边（机械壳——资格判定单源 `berry_piface::donor_edge`）：
/// 等 channel 派生位的单一对象等待者 → (peer 端点, 解锁需的 right 集)。
/// 不是 channel donor（纯 sleep / WAIT_ANY / Event / 只等用户位）→ `None`。
///
/// W3-Q5：五拒 + 配对律（等 WRITABLE → RECV peer、等 READABLE →
/// SEND peer、双位并集）全部在 crate 钉板；本壳只做 raw 指针 → 值域的
/// 投影（wait_obj 解引用判 KernelObj 形 + peer 反查），语义零复制。
fn donor_edge(t: &Task) -> Option<(NonNull<ObjRef>, Rights)> {
    // 派生位门前置（§A40 判序还原）：只等用户位的睡眠者不解引用 wait_obj
    // ——它的 wait_obj 可以是任意裸键（dpg.rs FAULT_KEY/PAGER_KEY 零大小
    // 静态地址、ktest 手搭睡眠者的非对象值——4-2a「用户位永不来自 channel」
    // 下无解锁语义，dereference 前必须拒。#77 外迁时此门从壳挪进 crate
    // 参数门，但壳仍需解引用才能填 ObjKind → 裸键漏进 deref，QEMU smoke
    // RX 相 panic（pi.rs:140 misaligned）。还原判序：信号门在解引用前）。
    if t.wait_signals & (berry_evface::SIGNAL_READABLE | berry_evface::SIGNAL_WRITABLE) == 0 {
        return None;
    }
    let (obj_kind, peer) = match t.wait_obj {
        0 | WAIT_ANY => (ObjKind::Other, None), // 纯睡/哨兵：crate 侧键门拒
        raw => {
            // SAFETY: 睡眠者全程 retain 钉住其等待对象（4-1 钉住纪律）——
            // 在队期间 wait_obj 指针有效；本函数只在屏蔽窗内的重推里调用，
            // 无并发销毁。
            let obj: &ObjRef = unsafe { &*(raw as *const ObjRef) };
            match &obj.obj {
                KernelObj::Channel(end) => {
                    (ObjKind::Channel, end.peer().map(|p| p.as_ptr() as usize))
                }
                _ => (ObjKind::Other, None), // Event 等：无 peer 结构
            }
        }
    };
    let edge = berry_piface::donor_edge(
        WaitKey::from_raw(t.wait_obj),
        t.wait_signals,
        obj_kind,
        peer,
    )?;
    // SAFETY: peer 值源自 `ChannelEnd::peer()` 返回的 NonNull（端点存活
    // 期间常驻——睡眠者 retain 钉住等待对象、channel 双端互钉）；本函数
    // 只在屏蔽窗内的重推里调用，无并发销毁。重建 NonNull 不解引用、
    // 仅作 holder_has 的指针相等键。
    let peer = unsafe { NonNull::new_unchecked(edge.0 as *mut ObjRef) };
    Some((peer, edge.1))
}

/// 任务 `t` 的 handle 表（受捐判定的持有面）。`proc_tag != 0`（EL0 所属进程表
/// 或 `spawn_with_tag` 常驻内核服务的私有表）→ 指向的 leak 常驻表（3-4a）；
/// 内核任务（`proc_tag == 0`，ktest/共享表短命任务）→ 内核侧表
/// `BOOTSTRAP_HT`（与 `caller_table` 的 tag 优先派发同源）——共享表睡眠者被
/// 视作持有表内一切 handle（v1 粒度，短命 bench 任务无害；常驻服务勿用）。
fn holder_table(t: &Task) -> Option<&'static HandleTable> {
    if t.proc_tag != 0 {
        // SAFETY: proc_tag 由 spawn_user/process 语义层填入——非 0 即指向该
        // 进程的 leak 常驻 HandleTable（3-4a 三不变量）；任务活着（在 SLEEPQ
        // 上）→ 其表活着（Task 钉 Process、Process 拥有表）。屏蔽窗内无并发。
        Some(unsafe { &*(t.proc_tag as *const HandleTable) })
    } else {
        Some(crate::syscall::bootstrap_table())
    }
}

/// [`holder_table`] 的指针形（建相趟入册用——表只做身份比较与一遍扫，不取
/// 引用）：`proc_tag != 0` → 该进程的 leak 常驻表；否则内核侧共享表。
fn holder_table_of(t: &Task) -> NonNull<HandleTable> {
    if t.proc_tag != 0 {
        // SAFETY: 同 holder_table（3-4a 三不变量；睡眠者/在环者活着则其表
        // 活着，屏蔽窗内无并发销毁）。
        unsafe { NonNull::new_unchecked(t.proc_tag as *mut HandleTable) }
    } else {
        NonNull::from(crate::syscall::bootstrap_table())
    }
}
