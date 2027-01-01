//! Process / Thread 最小内核对象（3-3；能力模型 §3）。
//!
//! v1 最小面：Process = **root Vmar 的壳**（地址空间 + ASID 的拥有者，自身不
//! 分配任务）+ **自己的 handle 表**（3-4a：per-process 表——EL0 syscall 经
//! 任务标签派发到所属进程的表；bootstrap/IPC 的 handle 迁移以此为载体）；
//! Thread = 挂在某 Process 下的可调度执行流**描述**（入口/栈在
//! `process_start` 给出——Zircon 同形的首线程启动路径），`started` 前不可运行。
//!
//! **对象间钉住（防悬空）**：Thread 存所属 Process 的 `NonNull<ObjRef>`、
//! Process 存 root Vmar 的 `NonNull<ObjRef>`，创建时 `retain()`、`Drop` 时
//! `release()`——即使持有者关光 handle，被引用对象仍存活到释放方 drop。
//! `process_start` 成功后再 `retain(Process)` 一次替**运行中的任务**钉住
//! （Plan B：Task `pinned` 字段持有——任务退出钩子 drain 子表后 release）。
//!
//! v1 裁剪：无 Job（process_create 的 job 参数恒 0——创建权未设防的已知豁口，
//! Job 落地 v2 后收紧）；boot 期手搭的用户进程（`UserProcess`）只有裸
//! `HandleTable`（leak 常驻）无 Process 对象——它们不经 syscall 创建。
//! **退出路径（Plan B v0.5）**：`process_exit`(0x33)/`thread_exit`(0x36) 经
//! sched 退出钩子把 `Process` 置 `Exited`（exit_code 落账）并唤醒
//! `SIGNAL_TERMINATED` 等待者（wait 面 = 内核派生低位，同 Channel READABLE
//! 口径）；任务体/内核栈由 REAPQ 回收；表随**最后被 drain 的引用**释放
//! （Process Drop 链：release root Vmar pin）。
//! **P2-2 退出异步化**：末线程钩子不再同步 `ht.drain()`（O(表) 清理 + VMO
//! Drop 帧回收链嵌在 IRQ 屏蔽的切换窗内 = 调度延迟尖峰）——钉住引用移交
//! 本模块 HT_DRAINQ（O(1)），drain 由 REAP 排水点异步完成（见该块头注）。

use crate::handle::{HandleTable, ObjRef};
use core::ptr::NonNull;
use core::sync::atomic::{AtomicUsize, Ordering};

/// 活进程帽（`sys_process_create` 门控）：创建权未设防（`job` 恒 0）——帽封
/// **并发**（同时活着的 Process 对象数）；帧的**累计面**（进程退出后的净
/// 回收）由帧归还刀（4b3a6afc，VMO 数据帧与对象 Box）加页表帧回收刀（K1a，
/// L1/L2/L3 表树帧与 ASID 随末持有者 Drop 归还——此前表树帧不回收，单 EL0
/// 循环 create/exit 每轮净漏约 8 页，可把全系统耗到 -ENOMEM 停摆）闭合。
/// 帽保留：无帽则一轮 churn 的在飞峰值仍无上界（表树帧在末持有者 Drop 前
/// 恒占用）；计数把无界封为有界——`vmo_create` 的 `VMO_MAX_SIZE` 帽同哲学。
/// per-caller 配额随 v2 Job 收口（届时按调用方分账）。
pub const PROCESS_MAX: usize = 64;

/// 活 Process 对象计数（`Process::new` 增、`Drop` 减）。单核顺序（对象仅在
/// IRQ 屏蔽路径创建/销毁）——Relaxed 足够，用原子只为免 unsafe static mut。
static PROCESS_LIVE: AtomicUsize = AtomicUsize::new(0);

/// 当前活进程数（帽门控与观测面）。
pub fn process_live() -> usize {
    PROCESS_LIVE.load(Ordering::Relaxed)
}

/// 已退出未销毁 Process 对象计数（`mark_exited` 首次置位增、`Drop` 减）
/// ——`process_live` 的分诊子集：`live - exited` = 真活（有线程或未 start）
/// ，`exited` = Exited 态但对象仍被引用钉住（父表未关柄 / HT_DRAINQ 未排水
/// / 他表迁入柄）。单核顺序同 `PROCESS_LIVE`。
static PROCESS_EXITED: AtomicUsize = AtomicUsize::new(0);

/// 当前 Exited-未-Drop 的 Process 对象数（`sys_process_create` 全局帽拒面
/// 分诊 klog 用——run22 实证：`PS ok n=12` 任务面与 `live=64` 相差 52，
/// 无此计数不可判「真活满」还是「死对象滞留」）。
pub fn process_exited_live() -> usize {
    PROCESS_EXITED.load(Ordering::Relaxed)
}

// ---- per-Process 对象配额帽（Medium 安全缺口收口：全局堆无配额）----
// 威胁面：单 EL0 进程循环 create 即可耗尽**共享堆**（slab 后备 = 全局帧池，
// 堆枯 = 全机枯）——`vmo_create(128MiB)` 每个仅记账就吃 ≈576KiB（pages +
// mapcnt 两 Vec 预储，见 `PageLedger::new_anon`）、`channel_create` 每端预储
// CHAN_DEPTH×Message ≈ 2.7KB、`thread_start` 每线 16KiB 内核栈 + TCB——其他
// 进程随后一切分配恒 -ENOMEM 停摆。计数把无界封为有界（`PROCESS_MAX` /
// `VMO_MAX_SIZE` 同哲学）；per-caller 分账随 v2 Job 收口。
//
// 记账面 = **调用方 handle 表在册数**（创建面 syscall 经 `count_type` 表扫描
// 执法——S5.12 SuspendToken 帽同款），**非** Process sidecar 计数器：sidecar
// 在 handle 跨表迁移（`channel_send` take / recv `insert_ref` / bootstrap
// 迁移）下增减结构性失配——close 面拿不到记账主（表无属主回指）、对象可
// 活过被记账的 Process（fetch_sub = UAF）；扫描派生随 close/take/drain/
// 迁移天然配平（`HandleTable::pager_load` 同口径论证）。已启动线程帽 =
// `live_threads`（增点三/减点唯一已精确维护，`thread_start` 执法）。
// EL1 内核侧表（ktest/常驻服务）同帽——合法用量远低于帽（smoke 实测面）。
//
/// 单进程（单表）在册 VMO handle 上限（含 dup 别名——按槽计）。
pub const MAX_VMO_PER_PROC: usize = 256;
/// 单进程（单表）在册 channel **端点**上限（`channel_create` 一次入 2 = 一对）。
pub const MAX_CHANNEL_PER_PROC: usize = 64;
/// 单进程**已启动**线程上限（`live_threads` 口径——首线程 + thread_start 造的
/// 非首线程；未启动 Thread 描述 ≈ 百字节级 box，被表满（65535 槽）结构性
/// 封顶，不另设帽）。
pub const MAX_THREADS_PER_PROC: usize = 16;

// 调度审计 S03 编译期钉板（2026-11-24 立、2026-12-04 随调度域小刀四把并线落地）：
// 调度器完整性走查的步数帽 `berry_sched::runqueue::RING_WALK_CAP` 须不低于线程
// 合法总量加内核任务余量——用户态经合法 API（process_create ×
// thread_create/thread_start）可造的已启动线程上限即 `PROCESS_MAX ×
// MAX_THREADS_PER_PROC`，走查帽低于它意味着合法规模的任务在同环或同睡眠队列上
// 凑够数目就会在下一次金丝雀拍点令 `integrity_check` 断言 panic 停机。+64 为
// 内核常驻任务（idle/演示面/dpg/svcmgr 自检等）留余量；本帽只挡断链死循环，不应
// 低于合法规模。两帽任一上调而走查帽未跟，此处在编译期即红。
const _: () = assert!(berry_sched::runqueue::RING_WALK_CAP >= PROCESS_MAX * MAX_THREADS_PER_PROC + 64);

/// P3-3：单表（单父）在册 **Process** handle 上限 = per-parent spawn 配额
/// ——防进程炸弹（单 EL0 循环 `process_create` 占满全局 `PROCESS_MAX` 表、
/// 阻止其他服务拉起；全局 64 帽是**系统级**总账，本帽是**单父**分账）。
/// 记账面同族前帽：`count_type(Process)` 表扫描（`sys_process_create` 执法
/// ——非 Process sidecar 计数器，否决理由见上块〔迁移失配/UAF/EL1 无宿主〕
/// ——故**无退出递减面**：扫描派生随 close/take/drain/迁移天然配平）。
/// 「子」的口径 = 本表在册 Process handle：含自进程柄（berry-exec env 块
/// dup 入表）与经 channel 迁入的他人进程柄——同 VMO/Channel 帽的在册语义，
/// 换取零新增记账状态。svcmgr 正当多子：诊断实测稳态仅 ≈5-7（自柄 1 +
/// echo×2/talker 泄漏柄 3 + 瞬态；app 批 9 子串行 spawn→reap 即关柄），
/// dpgf 满配 15 子并发（dpgsoak 变体面）叠加后峰值 ≈20-22——16 会在波中
/// 途拒造，帽定 24（24 < 64 全局帽仍留 2.6× 反垄断余量：单父至多吃系统
/// 进程表的 3/8）。
pub const MAX_CHILDREN_PER_PROC: usize = 24;

/// 进程生命周期（Plan B v0.5）：Alive → Exited 单向；Exited 后 wait 面
/// `SIGNAL_TERMINATED` 置位、句柄仍可 wait/close（对象钉住纪律保活）。
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProcState {
    Alive,
    Exited,
}

/// Wave 0 W0-7b：全局单调不透明策略键分配器（1 起步，0 保留为内核哨兵键）。
/// 彻底取代将原始 EL1 `HandleTable` 堆地址经 `policy_bind op=2` 暴露给 EL0 的信息泄露面。
static NEXT_POLICY_KEY: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(1);

/// 进程 = 地址空间容器：root Vmar（页表树 + ASID）+ 供调度器用的表根快照。
pub struct Process {
    /// 地址空间根（ObjRef 钉住——父进程的 vmar handle 关光后子空间仍存活）。
    /// **Option 形（帧归还刀件 B）**：HT_DRAINQ flush 的 vmar 钉**预放**（
    /// [`Self::release_vmar_pin_early`]）take 置 None——drain phase-1 才能
    /// 把表内 root Vmar 递减到零触发 `Vmar::Drop` 清账（mapcnt 归零 →
    /// phase-2 VMO 还帧）；`Drop` 对 None 不再二次 release（防双放）。
    vmar: Option<NonNull<ObjRef>>,
    /// L1 表 PA 快照（spawn 用；与 `vmar` 指向的 Vmar 一致）。
    pub ttbr0_pa: usize,
    /// ASID 快照。
    pub asid: u16,
    /// **本进程的 handle 表**（3-4a per-process 拆分；出生为空——一切能力由
    /// 父进程经 `process_start` bootstrap / channel 迁移授入，能力模型 §4/§5）。
    pub ht: HandleTable,
    /// 生命周期（Plan B：退出钩子置 Exited + 唤醒 TERMINATED 等待者）。
    pub state: ProcState,
    /// 已启动（对抗审查修，Plan B）：`process_start` **每进程至多一次**——
    /// v1 单线程契约的内核执法（Zircon `zx_process_start` 同形 -EBADSTATE）。
    /// 只查 per-Thread `started` 时 thread_create×2 + start×2 可造共享同一
    /// `ht` 的双任务：首任务退出即 drain 活兄弟的表 + 提前置 TERMINATED，
    /// 父侧 reap 把地址空间从运行中任务脚下抽走。
    pub started: bool,
    /// 终止已发起（多核延杀窗；延杀刀 2026-12-05）：`process_terminate` 与
    /// `process_exit` 在群杀**之前**置位，之后永不清。消费点 =
    /// `thread_start` 的准入检查——见位拒 `-EBADSTATE`，封「群杀扫描之后
    /// 新线程入环」的逃逸：对核环上的线程只被标记、由对核异步消费，窗口
    /// 里造出来的新线程不在任何一次扫描里。串行依据：写点与读点都在 SQ
    /// 与 KL 同持的锁类里（全谱类 / SQ+双 RQ+KL 类），入环方在 SQ 上排在
    /// 群杀之后、必见此位。进程已退之后本位无读者（`state != Alive` 先拒）。
    /// 终止一旦发起不撤回：等到帽仍活而返 `-EBUSY` 时本位也不清——半死的进程
    /// 不该再长线程，这是有意的，不是漏清。
    /// plain bool——SVC 锁类窗口内跨核串行（同 `started`）。
    pub terminating: bool,
    /// 活线程计数（T-1 多线程）：增点三（new 置 0 / process_start 成功尾置 1
    /// ——首线程 / thread_start 成功尾 +=1）；减点唯一 = 任务退出钩子（一切
    /// 退出路径汇经钩子）。减到 0 = 末线程 → Process 收口（mark_exited + 码 +
    /// TERMINATED + drain）；**非末线程绝不收口**（K1 教训线程版——共享表上
    /// 活兄弟的 handle 不能被先退线程扬掉）。plain usize——单核 IRQ 屏蔽路径
    /// 专用无原子（同 started/state）。
    pub live_threads: usize,
    /// 退出码（`process_get_exit_code` 读回；fault 杀路径置
    /// `berry_sched::FAULT_EXIT_CODE`——负故障码 -14，与正常 `process_exit(0)` 严格区分）。
    /// 负码只在被杀线程是末线程时落在这里：非末线程故障只做 Thread 簿记，
    /// 末线程正常退出仍按它的码收口（多线程粒度的裁决见内核与设计补全计划
    /// 第一组的 DEFERRED 行）。
    pub exit_code: i32,
    /// 待投递信号位图（A7-4 段②，0x86/0x87）：u64 一位一号（信号 n = 位
    /// n-1，覆盖 1..=64）；`signal_send` 置位（幂等 = POSIX 标准信号合并）、
    /// `signal_take` 原子取走（swap(0)）。plain u64——单核 IRQ 屏蔽路径专用
    /// S-3c C21 起原子（fetch_or 置 / swap(0) 取走 + 失败 fetch_or 回滚——
    /// 0x87 syscall 侧协议）；序归锁窗（Relaxed）。投递执行全在用户态 libc
    /// （协同式，A7-4 §2 方案 B——内核不存 handler 表、不唤醒目标）。
    pub pending_signals: core::sync::atomic::AtomicU64,
    /// 1.1/S1：本进程线程的调度属性默认值（Thread 覆盖前的 base）。
    pub sched_attr: SchedAttr,
    /// 1.1/S3-b：进程级冻结嵌套深度（最后一个 token close 才 thaw）。
    pub freeze_depth: u32,
    /// 1.1/S3-b：当前持有单线程冻结 token 的 Thread 数（非 token 数）。
    /// 用于拒绝「进程全冻 × 单线程冻」重叠：HELD_FROZEN 目前只有一位，
    /// 两种粒度交叉 close 会提前解冻。
    pub thread_freezes: u32,
    /// v1.2/S6-e：进程 band 成员号（0 = 未编带——扁平 fair 默认；1..=4 =
    /// class_fair ×4 带实例〔`调点调度-v1.2.md` §7〕）。**内核侧记账字段**
    /// ——ABI `sched_attr` 不加 band 字段（§11「intent 即带键」；本字段与
    /// ABI 零关联，35+ 号零漂移）。消费面 = `sched::band` 预算包络：spawn
    /// 时随任务带键（intent 档）映射，quota 0 全关 = 与接口缺席逐位等价。
    /// plain u8——单核 IRQ 屏蔽路径专用（同 freeze_depth）。
    #[allow(dead_code)] // S6-e band 执法刀消费（spawn 映射点 + sched::band）
    pub band_id: u8,
    /// AM-1.5 wake-pending：冻结期间有 send 命中本进程端点（Q1 裁决「唤醒
    /// 即解冻」的内核机制面）。**一次语义**——首命中置位 + 通知 SuspendTok
    /// 持有者，后续 send 见位不再重复通知（防风暴；S5.12 token 上限 64 已
    /// 是 DoS 帽）；**全解冻**（freeze_depth 归零的最后一枚 token close）才
    /// 清零——嵌套中间层不解冻不清。消费 = `SuspendTok` wait 面派生信号位
    /// `SIGNAL_WAKE_PENDING`（syscall.rs `signal_state`）。plain bool——单核
    /// IRQ 屏蔽路径专用（同 freeze_depth）。
    pub wake_pending: bool,
    /// 开机事件投递角色（开机双模式契约 2026-11-30 §6.2）：置位的进程才许经
    /// `boot_event(0, id, arg)` 往开机事件环投递（防伪造——显式授予，不靠
    /// 名字/父进程/时间窗）。授予 = 拉起方在 process_create 到 process_start 之间调
    /// `boot_event(hproc, 0, 0)`，认创建者身份：`hproc` 是 Thread 句柄时要
    /// `RIGHT_SET_POLICY`、是 Process 句柄时要 `RIGHT_MANAGE`（berry-exec 传的是
    /// process_create 给出的 Process 句柄，只带后者）。**进程级旗标，不继承**子进程
    /// （process_create 的子进程 `boot_role` 恒 false）。plain bool——写点与读点都在
    /// 本号入口的内核锁窗内（登记类 `SVC_CLASS_TABLE`，见 `syscall.rs` 登记表）。
    pub boot_role: bool,
    /// Wave 0 W0-7b：进程级不透明单调策略键（与内核堆指针 `ht` 地址无关，全线程共享）。
    pub policy_key: u64,
    /// Wave 0 W0-7b：全局策略操作资格（闭合 Ambient Authority 提权闭环）：
    /// 仅内核根上下文（EL1/ktest 与根服务 `svcmgr`，`current_pinned() == 0`）创建的
    /// 进程才具备；任意非根 EL0 进程经 `sys_process_create(0, 0)` 自造的子进程恒为
    /// `false`，不可凭自造句柄调 `sys_policy_bind` 劫持全局调度策略。
    pub can_grant_policy: bool,
    /// API 1 防绕过底座：进程级系统调用允许位图（256 位，覆盖 0x00..=0xFF）。
    /// 默认全 1（向后兼容）；经 `0x44 process_pledge` 只缩不扩，子进程继承父位图。
    pub syscall_mask: [core::sync::atomic::AtomicU64; 4],
    /// API 1 防绕过底座：EL0 `svc #0` 合法 PC 区间 `[start, end)`（0..0 = 未锁定；
    /// 一旦经 `0x44 process_pledge(op=4)` 武装不可逆，区间外私发 `svc #0` 拒 -EACCES）。
    pub svc_trampoline_start: core::sync::atomic::AtomicUsize,
    pub svc_trampoline_end: core::sync::atomic::AtomicUsize,
}

impl Process {
    /// 建空进程（无任何映射；代码/栈由父进程经返回的 vmar handle 映入）。
    /// `vmar_ref` 须为刚入表的 root Vmar 对象（本构造即钉住它）。
    ///
    /// # Safety
    /// `vmar_ref` 须为在表、类型 Vmar 的活对象；调用后本 Process 存活期间
    /// 其不可被销毁（已 retain 保证）。
    pub unsafe fn new(vmar_ref: NonNull<ObjRef>, ttbr0_pa: usize, asid: u16) -> Self {
        (*vmar_ref.as_ptr()).retain();
        PROCESS_LIVE.fetch_add(1, Ordering::Relaxed);
        Self {
            vmar: Some(vmar_ref),
            ttbr0_pa,
            asid,
            ht: HandleTable::new(),
            state: ProcState::Alive,
            started: false,
            terminating: false,
            live_threads: 0,
            exit_code: 0,
            pending_signals: core::sync::atomic::AtomicU64::new(0),
            sched_attr: SchedAttr::default(),
            freeze_depth: 0,
            thread_freezes: 0,
            band_id: 0,
            wake_pending: false,
            boot_role: false,
            policy_key: NEXT_POLICY_KEY.fetch_add(1, Ordering::Relaxed),
            can_grant_policy: false,
            syscall_mask: [
                core::sync::atomic::AtomicU64::new(u64::MAX),
                core::sync::atomic::AtomicU64::new(u64::MAX),
                core::sync::atomic::AtomicU64::new(u64::MAX),
                core::sync::atomic::AtomicU64::new(u64::MAX),
            ],
            svc_trampoline_start: core::sync::atomic::AtomicUsize::new(0),
            svc_trampoline_end: core::sync::atomic::AtomicUsize::new(0),
        }
    }

    /// HT_DRAINQ flush 专用：**提前释放** root Vmar 钉住引用（帧归还刀件 B
    /// ——drain 双相的配套序）。为什么必须预放：flush 语境表内 root Vmar
    /// 的 refs = 表槽 1 + Process 钉 1；不预放则 drain phase-1 只递减表槽
    /// （refs 1→0 差一脚）→ Vmar 不 Drop 不清账 → phase-2 的映射中 VMO
    /// 全额走泄漏兜底 → 迟到的 `Process::Drop` → `Vmar::Drop` 清账后 VMO
    /// 已是孤儿（令牌随死表泄漏）→ 帧永不还（A 线主罪在已 start 链的残形
    /// ）。预放后 refs = 表槽 1 → phase-1 归零 Drop（清账 mapcnt 归零）→
    /// phase-2 VMO 真销毁还帧——全链一个 drain 内闭合（**条件**：末柄在
    /// 垂死进程自己表内）。跨表长持 root Vmar 柄的形态（父留 hv 到 reap）
    /// 下 root Vmar 此刻不 Drop：phase-2 把仍被映射的私有 VMO 令牌移交
    /// `handle.rs` 孤儿表（2026-11-24 起，取代「整对象随死表泄漏」的旧残
    /// 形），父 close(hv) 触发 `Vmar::Drop`，清账后的重扫放行 `Vmo::Drop`
    /// 还帧——闭合点从「本 drain」推迟到「末持有者的 Drop」，不再永久泄漏。
    ///
    /// 安全性：调用语境 = 进程已死（Exited、任务全杀，HT_DRAINQ flush /
    /// 溢出同步回退两路同构）——无任何执行流再触其 AS。常见形态：vmar 对象
    /// 仍被表槽持有（refs ≥1，预放只减钉不减活）。**末持有者形态**（父已关
    /// 己柄、子生存期内关掉 self-vmar 柄：refs = 钉 1）预放即归零——就地
    /// drop Vmar（清账先于 drain phase-2，安全性论证同构成立，审查 P2 修正
    /// 回写 2026-11-22）。跨表持有形态（vmar handle 经 channel 迁给活进程
    /// ）：refs = 子表 + 钉 + 他表 ≥3 → 预放+phase-1 后仍 ≥1 → 不 Drop
    /// 不清账——活持有者的映射无恙（保守正确）。
    pub(crate) fn release_vmar_pin_early(&mut self) {
        if let Some(v) = self.vmar.take() {
            // SAFETY: 构造时 retain 过；末持有者形态下可归零就地 Drop
            //（清账先于 phase-2，见方法注）；单核顺序（IRQ 屏蔽路径）。
            unsafe { ObjRef::release(v) };
        }
    }

    /// 置 Exited（幂等：重复退出/双重标记不叠加）。返回是否**首次**——首次
    /// 调用方随后负责落 `exit_code` + `wake_matching(TERMINATED)`；非首次
    /// （fault 杀先到、exit 后到等）保首因。
    pub fn mark_exited(&mut self) -> bool {
        if self.state == ProcState::Exited {
            return false;
        }
        self.state = ProcState::Exited;
        PROCESS_EXITED.fetch_add(1, Ordering::Relaxed);
        true
    }

}

impl Drop for Process {
    fn drop(&mut self) {
        // Option 形（帧归还刀件 B）：flush 侧预放过的 vmar 钉为 None——不
        // 二次 release（双放即堆腐化，drain 槽状态机同一防线）。
        // SAFETY: 构造时 retain 过（Some 臂）；单核顺序（对象仅在 IRQ 屏蔽
        // 路径销毁）。
        if let Some(v) = self.vmar {
            unsafe { ObjRef::release(v) };
        }
        if self.state == ProcState::Exited {
            PROCESS_EXITED.fetch_sub(1, Ordering::Relaxed);
        }
        PROCESS_LIVE.fetch_sub(1, Ordering::Relaxed);
    }
}

// ---- P2-2 退出异步化：pending ht-drain 队列（REAPQ 的 Process-表姊妹面）----
//
// 问题：末线程退出钩子（IRQ 屏蔽 + KL 在身的上下文切换窗内）同步
// `ht.drain()`——O(句柄表) 清理（逐槽 release + 归零 drop Box → VMO Drop
// 还帧 / Vmar Drop 注销 demand / ChannelEnd Drop 放互钉）阻塞下一个任务
// 上 CPU；句柄表大（per-Process 型帽：VMO 256 + channel 端点 64 + …，页
// 级 VMO 的 Drop 链还帧可达千帧）时是调度延迟尖峰，churn 负载（rootfs 相
// spawn/退出风暴）放大。
//
// 形态：钩子只做 O(1) 簿记（mark_exited + 唤醒 join/TERMINATED 等待者 +
// Process 运行钉住引用**移交**本队列）；drain 移到 REAP 排水点（sched
// `reap_drain` 尾钩子 → [`ht_drain_flush`]——CPU0 idle/yield 语境，永不在
// 退出者自身上下文，与 Task Box 回收同一批排水点）异步完成。
//
// 安全不变量：
// - **drain 先于 Process Drop（防 ht UAF）**：移交的钉住引用（process_start
//   的 retain）由队列独占持有——Process 在 flush 侧 drain→release 序完成前
//   结构性存活；release 仍恒在 drain 后（旧钩子语义序原样，只是迟到）。
// - **唤醒序**：join（thread_key TERMINATED）与 Process TERMINATED 唤醒仍
//   在钩子内同步（mark_exited 之后——不变）；drain 的 Drop 链**仍无任务
//   唤醒面**（`Vmo::Drop` 只还帧、`ChannelEnd::Drop` 只放互钉引用、
//   `Vmar::Drop` 帧归还刀起含 clear_leaves + `tlbshoot::broadcast`——
//   广播是 SGI #2 失效通知**非 wake_matching**，不唤醒任何等待者，drain
//   迟到不改变任何等待者的可见序；广播闩的回执收割见下方「TLB 回执」）。
// - **互斥（SMP 参与态）**：push 点（退出钩子）恒 KL 在身（SVC 退出链 /
//   EL0 fault kill 链 SVC_CLASS_ALL / kill_all 的 SVC 主体）；flush 点经
//   [`ht_drain_flush`] 的 `kl_held` 门取 KL——队列访问与 Drop 链全在 KL
//   窗内，跨核 push/flush 由 KL 串行，无需第二把锁（REAPQ_LOCK 的等价物
//   由既有 KL 承担；flush 不持任何结构锁取 KL，无锁序倒置面）。
// - **VMO Drop 链 / demand 注销**：drain 在 KL 窗内执行（同同步时代语境
//   ——S-4 D23「分配器锁内」纪律维持；`Vmar::Drop` 的 TableIrqSaveGuard 自然退化（KL 在身即不取不放），
//   其 PT 锁嵌 KL 正序〔vmar.rs unmap 先例〕，clear_leaves 与
//   他核供给/映射写者互斥）。
// - **TLB 回执（帧归还刀件 A ⑤）**：`Vmar::Drop` 的 broadcast 置本核
//   待等闩；本 flush 语境（idle/yield）**无 SVC 派发尾可等**——flush 尾
//   KL 释放后显式调 `tlbshoot::sched_exit_check`（零锁自旋，§3.2 等待窗
//   纪律满足：KL 已放、无结构锁）；yield 续行臂（KL 在身，flush 尾不放）
//   闩留给返回后的 dispatch 尾 `exit_checks` 收割（既有面）。溢出同步
//   回退（钩子内）同理——闩由本核下一个 dispatch 尾收割，挂闩期安全 =
//   死 AS 无执行流 + ASID 复用的硬防线在根 Vmar Drop（整树清零加 IS 域
//   `tlbi aside1is`；激活面的按号失效在 keep_tlb 档命中时不发生——同号
//   复用的依据见 mmu.rs 同号复用注，回卷 quiesce 只是回卷路径的兜底），
//   vmar.rs `Drop` 方法注「回执收割面」逐语境点名）。
// - **表树帧延迟归还扫描（页表帧回收刀 K1a）**：`Vmar::Drop` 起还表树帧
//   （L1 加账本内 L2/L3）并放 ASID——本路径（退出尾段持 KL 到切走之后，
//   flush 取 KL 必在其后）垂死任务的 TTBR0 已换，Drop 内就地归还。偶发的
//   「某核 TTBR0 仍钉着本树 ASID」形态入 `vmar::PT_DEAD_TREES` 延迟队列；
//   flush 在 KL 窗开头调 `vmar::pt_dead_trees_sweep` 重判（排水点之一——
//   idle 臂永不等来别的排水点时由本拍兜底，滞后上界 = 一个 flush 拍）。
//   扫描零等待零分配，仍在 KL 窗内、drain 之前。
// - **vmar 钉预放（帧归还刀件 B）**：flush 对已死进程先
//   `release_vmar_pin_early`（见方法注）再 drain——表内 root Vmar 在
//   phase-1 可归零 Drop（清账 mapcnt 归零），phase-2 VMO 真销毁还帧；
//   未 start 链（terminate 的 `p.ht.drain()`，表出生为空）与父表 close
//   链不预放——Process 对象仍活，vmar 钉由 `Process::Drop` 终放。
// - **观测滞后（有界）**：PROCESS_LIVE 减点、帧回收水位与通道端点 DEAD
//   都随 flush 滞后到下一排水点。排水点四处：`reap_drain` 的尾钩子（CPU0
//   的 idle 环顶与 `yield_now` 切回点、副核的 park 环顶与 `yield_now` 切回点
//   ——回收排水刀起副核也排本核 REAPQ 槽，尾钩子随之在两核到达；每拍至多
//   [`HT_DRAINQ_CHUNK`] 条）、**tick 入口**（W3-KL4-b
//   ——前两点的「wait TERMINATED 必经 idle」前提在 RQ 恒非空时破缺，run24b/24d
//   实证队列自 push 起零 flush；tick 每拍一排）与 **SVC 派发尾**
//   （[`ht_drain_svc_tail`]——CPU0 每次系统调用返回边界，每拍至多
//   [`HT_DRAINQ_SVC_CHUNK`] 条）。前两处只在核空下来或任务让出时到达：常驻
//   忙核（CPU 密集舰队占核，其余任务只经 `block_current` 睡醒）永远到不了。
//   tick 与派发尾在忙核上照常到达（`-> !` 号与故障杀链不经过派发尾；tick
//   按锁序前提让位的拍没有硬上界）；两处都不到的窗（CPU0 上没有任务发系统
//   调用、中断又长时屏蔽）里仍等 idle。派发尾的滞后按「CPU0 派发尾次数」
//   计：上界 = 队列深度除以 [`HT_DRAINQ_SVC_CHUNK`]；只靠 tick 时上界 = 一个
//   tick。churn 循环每轮至少一次排水，滞后上界 = 一个收割周期；
//   `PROCESS_MAX` 帽在最坏瞬态多计已退出未排水进程（帽余量 ≥2.6×，见
//   [`MAX_CHILDREN_PER_PROC`] 注；soak pages 断言以 5 周期潜伏首拍为基线，
//   本滞后 µs-ms 级不触面）。
// - **派发尾排水为什么承重**：通道 DEAD 面挂在 drain 上——端点 DEAD 的判据
//   是对外引用归零，末持有者进程退出后要等它的表被 drain 才放引用。对满队
//   对端短轮询的喂入器（berry-exec `feed_all`）等的就是这个 DEAD：子进程不
//   读 stdin 即退、宿主同时有常驻忙任务时，idle 与 yield 两处都到不了，
//   对端永不 DEAD，喂入器的无帽 BUSY 环把 spawner（svcmgr）永久卡死在
//   boot 链上（2026-11-24 九刀收口实测：`BC ok` 之后 `THR ok` 起的标记全
//   缺，基线同相齐全）。
//   按机制，tick 入口排水（W3-KL4-b，2026-11-25）在忙核上每拍到达，盖的是
//   同一形态；派发尾与之并存——它在每一次系统调用返回处确定到达，不因
//   tick 落进解蔽持锁窗而让位。
// - **创建侧助推排水**（内核第二段件 2，2026-11-24）：`sys_process_create`
//   在帽检查之前先调 [`ht_drain_assist_below`]：顶帽且有积压就地在 SVC 的
//   KL 窗内排到帽下（drain→release 序与 flush 同，单拍至多
//   HT_DRAINQ_CHUNK 条可放行的——父还钉着句柄的死进程跳过不排），不让
//   创建方等下一个派发尾；队列里再无可放行条目而仍顶帽 = 名额被活进程或
//   已退出未关柄的进程占着。ktest DA1 到 DA5 以它为直调面钉住帽语义、挑排、
//   自表自引用的死进程与满队列边界。
// - **溢出面（宁慢勿错）**：cap 256（REAPQ 同容量哲学——SMP churn 实测峰
//   值 33-60 的 4-8× 余量，8B/槽 = 2KiB BSS）；满则退回**同步 drain**
//   （旧路径原样：钩子内 drain + release——延迟尖峰但语义零漂，绝不泄漏
//   钉住引用）+ loud ≤4 次（`reapq overflow` 同款防风暴）。
/// Lock Model #62 Wave 2D：消灭三枚原始 `static mut`（`HT_DRAINQ`/`HT_DRAINQ_LEN`/`HT_DRAINQ_WARNED`），
/// 全面原子化以消除诊断读点的数据竞争并缩减 `writable_globals` 登记数（104 → 101）。
static HT_DRAINQ: [AtomicUsize; HT_DRAINQ_CAP] = [const { AtomicUsize::new(0) }; HT_DRAINQ_CAP];
static HT_DRAINQ_LEN: AtomicUsize = AtomicUsize::new(0);
static HT_DRAINQ_WARNED: AtomicUsize = AtomicUsize::new(0);
// ---- HT_DRAINQ 观测位（回收排水刀，调度域遗漏审计 S06；2026-11-25 立、
// 2026-12-04 随 H2 并线落地）----
//
// `HT_DRAINQ_LEN` 是普通 `static mut usize`，互斥全靠 KL——中断语境的读者
// （tick 片燃尽拍的回收让点判据）读不得它。另立两个原子量给中断上下文与
// 探针读：
// - 待办位：队列「入队置真、冲空清假」的粘滞位，是 `on_irq_tick` 回收让点
//   判据的「句柄排水待办」一参（经 sched 的 REAP 待办钩子问过来）。写点
//   三处，都在 KL 窗内：[`defer_ht_drain`] 入队后置真；[`ht_drain_flush_bounded`]
//   排水后见到 `HT_DRAINQ_LEN == 0` 才清假；[`ht_drain_assist_below`] 摘空后
//   同。清假必须与置真同在 KL 窗内、且晚于见到队列为空，否则与对核的入队
//   交错会丢一次置真（先清、对核后入队却以为位还在）。不变式：位在窗外为
//   真 ⇒ 队列非空或对核正持 KL 在排（位为假时队列必空）；位为真时每次
//   flush 在 KL 窗内至少弹一条（CHUNK 帽只限多弹），故至多
//   `ceil(LEN / HT_DRAINQ_CHUNK)` 次排水必清——回收让点不会退化成每拍一次
//   的空转让点。
// - 溢出累计：满队同步回退支原只打四次告警、零计数；现在同时计数。
// 两件都是原子 static（非 static mut），PROCESS_LIVE 同款口径，免入册
// writable_globals。
static HT_DRAIN_PENDING: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
static HT_DRAINQ_OVERFLOW: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
// W3-Q141：容量/分块帽单源迁 berry_reapface（host 钉板——与 sched
// REAPQ_CAP 同容量哲学自此机器对拍）；`pub` = ktest 直调面读得到。
pub const HT_DRAINQ_CAP: usize = berry_reapface::HT_DRAINQ_CAP;

/// 单次 flush（与单次创建侧助推 [`ht_drain_assist_below`]）的 drain 条数帽：
/// 摊平 KL 持有窗（SMP 下对核等锁面）——每拍 32 条在 churn
/// 峰值（33-60）下 ≤2 拍清空；单源 [`berry_reapface::HT_DRAINQ_CHUNK`]。
/// `pub` = ktest DA2 对拍单拍条数。
pub const HT_DRAINQ_CHUNK: usize = berry_reapface::HT_DRAINQ_CHUNK;

/// 单次 SVC 派发尾排水（[`ht_drain_svc_tail`]）的 drain 条数帽：这一拍记在
/// 任意一次系统调用返回的延迟里（IRQ 屏蔽、不可抢占），取比 idle/yield 的
/// [`HT_DRAINQ_CHUNK`] 小一个量级；系统调用密度远高于退出速率，满队列
///（[`HT_DRAINQ_CAP`] 条）也在数十次返回内清空。`pub` = ktest ST1 对拍。
pub const HT_DRAINQ_SVC_CHUNK: usize = 4;

/// 单次 SVC 派发尾回收（[`exit_reclaim_svc_tail`]）弹出 REAPQ 的条数帽：丢
/// 一个 Task 连带归还 16KiB 内核栈，是纯释放；这一拍记在任意一次系统调用
/// 返回的延迟里（IRQ 屏蔽、不可抢占），故设帽而不整条排空——`reap_drain`
/// 的整条排空连同其尾钩子的大拍只属于它在 idle、yield 与 tick 三处的调用
/// 点。`pub` = ktest ST4
/// 对拍（两条队列同时有积压时，一次 `exit_reclaim_svc_tail` 恰弹这么多）。
pub const REAPQ_SVC_CHUNK: usize = 32;

/// 派发尾排水慢路的进入次数（[`ht_drain_svc_tail`] 真正排了一拍才加一）
/// ——只读口：ktest 用它钉「空队列不进慢路」与「有积压每拍恰进一次」。
static SVC_TAIL_FLUSHES: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// [`SVC_TAIL_FLUSHES`] 的读口（ktest 对拍）。
pub fn ht_drain_svc_tail_flushes() -> u32 {
    SVC_TAIL_FLUSHES.load(Ordering::Relaxed)
}

/// drain 一个钉住的 Process 表（帧归还刀起三步序——vmar 钉预放 → drain →
/// release；flush 异步路与溢出同步回退共用）。
///
/// # Safety
/// `pinned` 须为调用方独占持有的有效 Process ObjRef 引用（本函数消费它，
/// 返回后不得再触）；IRQ 屏蔽 + KL 窗内调用（Drop 链纪律同
/// [`HandleTable::drain`]：对象释放窗口内不可被切走）。
unsafe fn drain_pinned_process(pinned: NonNull<ObjRef>) {
    unsafe {
        let r = &mut *pinned.as_ptr();
        if let Some(proc) = r.obj.as_process_mut() {
            // ① vmar 钉预放（帧归还刀件 B，见 Process::release_vmar_pin_early
            //    方法注）：表内 root Vmar 由此可在 drain phase-1 归零 Drop。
            proc.release_vmar_pin_early();
            // ② 双相 drain：phase-1 Vmar Drop 清账（mapcnt 归零）→ phase-2
            //    VMO 真销毁还帧（不显式 unmap——死进程的映射整表收割）。
            proc.ht.drain();
        }
        // ③ 消费钉住引用（drain 后原语义序）。类型不符 = 不可达防御面
        //（移交面恒 Process ObjRef）——引用仍须放（本函数契约 = 消费），
        // 不放即泄漏。
        // SAFETY: 调用方契约（独占引用，此后不再使用）。
        ObjRef::release(pinned);
    }
}

/// 退出钩子侧入队（O(1)）：`pinned` = Process 运行钉住引用（process_start
/// 的 retain）——**所有权移交队列**（钩子不再 release；flush 侧 drain 后
/// release 成对）。满队 = 同步回退（[`drain_pinned_process`]——旧路径原样）
/// + 计数 + loud。
///
/// 调用语境：任务退出钩子（IRQ 屏蔽 + KL 在身——SVC 退出链 / EL0 fault
/// kill 链 / kill_all 的 SVC 主体，三路临界区同构）；队列互斥全靠 KL（见
/// 块头注「互斥」）。入队后置待办位（[`HT_DRAIN_PENDING`]——置真在 KL 窗内、
/// 晚于入队；tick 的回收让点判据经 [`ht_drain_pending`] 读它）。
pub(crate) unsafe fn defer_ht_drain(pinned: NonNull<ObjRef>) {
    let cur_len = HT_DRAINQ_LEN.load(Ordering::Relaxed);
    let cur_warned = HT_DRAINQ_WARNED.load(Ordering::Relaxed);
    let (verdict, warned) = berry_reapface::bounded_push_ht(cur_len, HT_DRAINQ_CAP, cur_warned);
    HT_DRAINQ_WARNED.store(warned, Ordering::Relaxed);
    match verdict {
        berry_reapface::PushVerdict::Push => {
            HT_DRAINQ[cur_len].store(pinned.as_ptr() as usize, Ordering::Relaxed);
            HT_DRAINQ_LEN.store(cur_len + 1, Ordering::Release);
            HT_DRAIN_PENDING.store(true, Ordering::Release);
        }
        berry_reapface::PushVerdict::Overflow { loud, .. } => {
            // SAFETY: 调用方移交的独占引用；钩子语境 IRQ 屏蔽 + KL 在身。
            unsafe { drain_pinned_process(pinned) };
            HT_DRAINQ_OVERFLOW.fetch_add(1, Ordering::Relaxed);
            if loud {
                berry_hal_aarch64::uart_puts(b"ht_drainq overflow (sync fallback)\n");
            }
        }
    }
}

/// REAP 后处理（P2-2 异步半场）：排空 pending 队列——sched `reap_drain` 尾
/// 钩子调用（CPU0 idle/yield/tick 与副核 park/yield 语境，IRQ 屏蔽；KL 或在身〔SVC 0x3F 续行窗〕
/// 或不在——在身不重取、未持则经 `TableIrqSaveGuard`（`kern_acquire_irqsave_reentrant`，
/// `Vmar::Drop` 同款守卫）屏蔽后物理取，出口恢复入口 DAIF）。逐项 drain → release，
/// 每拍 ≤32 条（`berry_reapface::HT_DRAINQ_CHUNK`——摊平 KL 窗）；LIFO 弹出（O(1)，条目间无序
/// 依赖——各自独立 drain）。
pub fn ht_drain_flush() {
    ht_drain_flush_bounded(HT_DRAINQ_CHUNK);
}

/// [`ht_drain_flush`] 的带拍形：本拍至多 `max` 条，其余语义与调用合同逐条
/// 同上（SVC 派发尾排水 [`ht_drain_svc_tail`] 以 [`HT_DRAINQ_SVC_CHUNK`]
/// 调入）。
pub fn ht_drain_flush_bounded(max: usize) {
    // KL 门：push 侧恒 KL 在身，队列互斥 + Drop 链（分配器/表/demand 面）
    // 都要求 KL 窗。分臂只看进钩子时 KL 在不在身，在身锁集随调用点走：
    // - 不在身：idle 环顶、tick 打断 EL0、SVC 派发尾小拍（[`ht_drain_svc_tail`]）
    //   ——三臂都零锁，经 irqsave 守卫物理取放 KL（雷 2：屏蔽先于取锁；守卫
    //   出块即放锁并恢复入口 DAIF，下面的回执收割仍在零锁下执行）。
    //   「不在身」不等于「零锁」：还握着结构锁的调用者落进这一臂就会在下面
    //   的钩尾自旋里带着锁等对核回执（雷册 §A154 撤掉的第一版修法即此），
    //   reap_drain 已按此把打印窗的 tick 臂整拍挡在外面。
    // - 在身：SVC 0x3F 续行尾（在身 RQ0、RQ1、KL）或 tick 打断 0x2E 拷贝窗
    //  （在身被断流的 SQ、RQ0、RQ1、KL）——退化跳过，不取不放。
    // 持锁者零阻塞零切换（IRQ 屏蔽窗 + 纯释放零分配）。
    let held = berry_hal_aarch64::kern_lock::kl_held();
    // 在身的臂不另取（外层结构窗照旧）——本块对它只是一层作用域。
    let kl_guard = if held {
        None
    } else {
        Some(berry_hal_aarch64::kern_lock::kern_acquire_irqsave_reentrant())
    };
    // 表树帧延迟归还扫描（页表帧回收刀 K1a 排水点之一）：先于本拍 drain——
    // 上一拍入队的死树若已无核钉着，此刻还帧放号；本拍 drain 新入队的由
    // 各 Vmar 的 Drop 尾自扫。已持 KL 直入（未持臂上方刚取）。
    crate::vmar::pt_dead_trees_sweep();
    let mut len = HT_DRAINQ_LEN.load(Ordering::Relaxed);
    let budget = core::cmp::min(berry_reapface::chunk_pop(len), max);
    let mut n = 0;
    while n < budget {
        len -= 1;
        let p = HT_DRAINQ[len].swap(0, Ordering::Relaxed);
        HT_DRAINQ_LEN.store(len, Ordering::Release);
        if p != 0 {
            // SAFETY: 退出钩子移交的独占 Process 钉住引用（队列独占）；KL 窗内。
            unsafe { drain_pinned_process(NonNull::new_unchecked(p as *mut ObjRef)) };
        }
        n += 1;
    }
    if len == 0 {
        HT_DRAIN_PENDING.store(false, Ordering::Release);
    }
    drop(kl_guard); // 守卫在此放锁并恢复入口 DAIF（未持臂）；回执收割在零锁下进行。
    // TLB 回执收割（帧归还刀件 A ⑤）：idle 臂（KL 刚放）无 SVC 派发尾可等
    // ——`Vmar::Drop` 的 broadcast 闩在此显式收割。只在 KL 不在身的臂执行：
    // 那三臂（idle 环顶、tick 打断 EL0、SVC 派发尾）此刻零锁，§3.2 的「调用点必须零锁
    // 持有」成立；KL 在身的臂（SVC 0x3F 续行尾，在身 RQ0、RQ1、KL；tick 打断
    // 拷贝窗）不经此处——闩留给返回后的 dispatch 尾 `exit_checks`（既有面）。
    // 单核闩恒 0 零扰动。
    if !held {
        berry_hal_aarch64::tlbshoot::sched_exit_check();
    }
}

/// HT_DRAINQ 当前深度（只读口——ktest 对拍、`sys_process_create` 拒面分诊
/// klog 与派发尾的慢路门用）。`HT_DRAINQ_LEN` 由 KL 窗内的入队/出队维护；
/// 此处只做一次单字拷贝读（不建引用）：KL 在身时与 push、flush 同一互斥面，
/// KL 不在身时容忍一拍偏差——读者只用于断言与诊断，不为快照一致性。
pub fn ht_drainq_len() -> usize {
    HT_DRAINQ_LEN.load(Ordering::Acquire)
}

/// HT_DRAINQ 是否有积压——SVC 派发尾排水 [`ht_drain_svc_tail`] 的免锁慢路
/// 门（每次系统调用返回只付这一次原子读，零积压不进排水慢路），也是 tick
/// 片燃尽拍回收让点判据的「句柄排水待办」一参（经 sched 的 REAP 待办钩子，
/// 中断语境可达）。读的是粘滞位 [`HT_DRAIN_PENDING`]：置真在入队的 KL 窗内、
/// 清假在排水见到队列为空的 KL 窗内（见其块注）。偏差方向有界——位真而
/// 队列已空只在对核正持 KL 排水的那一窗（进慢路后发现队列已空，零动作）；
/// 位假则队列必空，不漏拍。
pub fn ht_drain_pending() -> bool {
    HT_DRAIN_PENDING.load(Ordering::Relaxed)
}

/// HT_DRAINQ 溢出累计读口（满队同步回退的总次数——调度审计 S06：此前只打
/// 四次告警、零计数）。`pub(crate)`：ktest 与探针读。
pub(crate) fn ht_drainq_overflow_total() -> usize {
    HT_DRAINQ_OVERFLOW.load(Ordering::Relaxed)
}

/// SVC 派发尾排水（忙核回收驱动点，2026-11-24）：由
/// [`exit_reclaim_svc_tail`] 在 CPU0 每次系统调用返回边界调一次（语境合同见
/// 那里）：HT_DRAINQ 有积压就排至多 [`HT_DRAINQ_SVC_CHUNK`] 张表，无积压
/// 只付一次单字读、不进慢路（慢路进入次数见 [`ht_drain_svc_tail_flushes`]）。
///
/// 为什么要有这一处排水点：idle 环与 `yield_now` 切回点只在核空下来或任务
/// 让出时到达，常驻忙核上到不了——退出进程的表（帧、`PROCESS_LIVE`、通道
/// 端点 DEAD）滞留（块头注「观测滞后」）。tick 入口排水（W3-KL4-b）每拍
/// 到达，但 tick 落进解蔽持锁窗时按锁序前提让位；派发尾在 CPU0 每一次经
/// 派发返回的系统调用处确定到达。只挂 CPU0：派发尾小拍的语境合同按 CPU0
/// 的系统调用返回边界立；副核上 HT_DRAINQ 的排水由 `reap_drain` 的尾钩子
/// 承接（park 环顶与 yield 切回点——回收排水刀起副核也排本核 REAPQ 槽），
/// 不设派发尾小拍；CPU0 空闲时 idle 环照常大拍排水，忙时由本点小拍推进。
///
/// 语境合同与 idle 臂同形（KL 不在身——[`ht_drain_flush_bounded`] 自取自
/// 放；它排 `Vmar::Drop` 落下的 TLB 回执闩由其尾部显式收割）。当前任务不
/// 可能是队列里的进程（入队 ⟹ 末线程已退 ⟹ 无任务在跑），drain 不触当前
/// 任务的表与地址空间。
pub fn ht_drain_svc_tail() {
    if berry_hal_aarch64::smp::cpu_id() != 0 || !ht_drain_pending() {
        return;
    }
    SVC_TAIL_FLUSHES.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    ht_drain_flush_bounded(HT_DRAINQ_SVC_CHUNK);
}

/// SVC 派发尾回收驱动点（忙核回收，2026-11-24）：kernel boot 期注册为 HAL
/// 的派发尾回收钩子（`berry_hal_aarch64::set_svc_tail_reap`），CPU0 每次经
/// 派发返回的系统调用边界调一次，推进退出回收的两条延迟队列——
///
/// - REAPQ（退出任务的 Task 与内核栈）有积压：经调度器的
///   `berry_sched::reap_drain_bounded` 弹出至多 [`REAPQ_SVC_CHUNK`] 条（丢
///   Task Box 归还内核栈）。不走 `reap_drain`：那条路整条排空 REAPQ，并在
///   尾部经后处理钩子大拍排至多 [`HT_DRAINQ_CHUNK`] 张句柄表——这个量级
///   只该出现在它在 idle、yield 与 tick 三处的调用点，不该记在任意一次系统
///   调用返回的延迟里；
/// - HT_DRAINQ 有积压：[`ht_drain_svc_tail`] 小拍推进，至多
///   [`HT_DRAINQ_SVC_CHUNK`] 张表。
///
/// 单次返回的工作上界因此是 [`REAPQ_SVC_CHUNK`] 个 Task 加
/// [`HT_DRAINQ_SVC_CHUNK`] 张表；零积压时只付 REAPQ_LEN 的一次 Relaxed
/// 原子读与 HT_DRAINQ_LEN 的一次单字读（外加两次 `cpu_id()` 读）。
///
/// 两条队列同病同治：它们的推进原先只靠 idle 环与 `yield_now` 切回点，
/// 常驻忙核（CPU 密集舰队占核，其余任务只经 `block_current` 睡醒）上两处
/// 都到不了——REAPQ 涨到容量后按溢出处置泄漏 Task 与 16KiB 内核栈、
/// HT_DRAINQ 的滞留面见 [`ht_drain_svc_tail`] 头注。tick 入口排水（W3-KL4-b）
/// 与派发尾是同一病的两处收口：派发尾在 CPU0 每一次经派发返回的系统调用处
/// 确定到达，两条队列的推进不再只系于 idle、tick 与用户态让出；
/// 盖不到的两种形态见块头注「观测滞后」。
///
/// 语境合同：KL 与结构锁全放、IRQ 屏蔽（`reap_drain_bounded` 自持 REAPQ
/// 锁窗弹出、取 KL 窗 drop，两锁不嵌套；HT 排水自取 KL）。当前任务不在
/// 任何一条队列里：HT_DRAINQ 的条目入队即末线程已退；REAPQ 的条目在队即
/// 任务已离栈——自退任务先存进本核离场槽，切走后的恢复点才压队（群杀的
/// 条目自 Ready / Blocked 态摘下，从未在执行）。`-> !` 号与故障杀链不经
/// 过这里。
pub fn exit_reclaim_svc_tail() {
    // REAPQ 一侧（回收排水刀起每核一份）：各核都弹**本核槽**——副核上
    // 「忙任务发系统调用、idle/park 环顶与 yield 尾都到不了」的形态由这里
    // 推进；HT_DRAINQ 一侧的派发尾小拍仍只挂 CPU0（[`ht_drain_svc_tail`]
    // 自带 CPU0 门）——副核上的句柄表回收经 `reap_drain` 的尾钩子（park
    // 环顶与 yield 切回点）。
    if berry_sched::reapq_pending() {
        berry_sched::reap_drain_bounded(REAPQ_SVC_CHUNK);
    }
    ht_drain_svc_tail();
}

/// 挑排判据「排了会归零」（[`ht_drain_assist_below`] 的放行条件）：Process 的
/// 现有引用数等于队列钉那一枚，加上它的表经 [`HandleTable::drain`] 会放掉
/// 的自身引用数（[`HandleTable::drain_release_count`]——自指的 Process 句柄、
/// 别处不留句柄的 Thread 槽、冻结通道端的属主标；该数是下界，不数的几类
/// 见其函数文档）。只看「引用数为 1」会漏掉自表自引用的死进程：berry-exec 带 stdin 面
/// 拉起的子进程在自己的表里持一枚指向自身的 Process 句柄，父关柄后引用数
/// 是 2 而排了确能归零，旧的等一判据对它恒不命中。
///
/// # Safety
/// `p` 为 HT_DRAINQ 在队条目（队列独占持有的 Process ObjRef）；IRQ 屏蔽 +
/// KL 窗内调用（读 `refs` 与死进程的表）。
unsafe fn drains_to_zero(p: usize) -> bool {
    let r = &*(p as *const ObjRef);
    let own = match r.obj.as_process() {
        Some(proc) => proc.ht.drain_release_count(NonNull::new_unchecked(p as *mut ObjRef)),
        None => 0, // 类型不符的不可达防御面（移交面恒 Process）——按无自身引用处理
    };
    // `own == usize::MAX` = 表里须全表扫描才能定夺的槽超过帽（未知）——按不
    // 可放行处置，条目留给后台 flush。
    own != usize::MAX && r.refcount() == 1 + own
}

/// 创建侧排水助推（内核第二段件 2——F1 `ht_drain_assist_below` 的增量形）。
///
/// 根因（助推刀落地时）：排水点只有 idle 与 CPU0 的 yield 尾——忙核永不进
/// idle 时，退出尾段入队的死进程一直排在 HT_DRAINQ 里：帧不还、
/// `PROCESS_LIVE` 不减，`sys_process_create` 的帽检查把「已退出未排水」
/// 当成「活进程」而假性 -ENOMEM。派发尾驱动点（[`exit_reclaim_svc_tail`]）
/// 落地后助推保留：创建方顶帽的那一刻不必等下一次派发尾，积压就地由这张
/// 小拍即走。本函数让创建侧在顶帽时自己把队列排到帽下：只排**排了就能放
/// 行**的条目——判据「排了会归零」（[`drains_to_zero`]）：drain 放掉死进程
/// 自表里的自身引用之后，队列钉是最后一枚，release 即 Drop、`PROCESS_LIVE`
/// 减一。父还持有 process 或 thread 句柄的死进程（放完自身引用仍有外部的
/// 引用在身）排了活数也不减：跳过不排，留在队列里由后台 flush 处置。自栈
/// 顶向下扫找下一条可放行的，摘除后其上各条整体下移一格（保序），再走
/// [`drain_pinned_process`]（与 flush 同一 vmar 钉预放 → drain → release
/// 序）。循环条件「`process_live() >= limit` 且本拍未满
/// [`HT_DRAINQ_CHUNK`] 条可放行的」；队列里再无可放行条目而仍顶帽 = 名额
/// 确实被占着（活进程真满，或父还钉着的死进程），调用方照常拒 -ENOMEM。
/// 按栈顶盲弹会把可放行的条目压在一串父钉着的死进程下面而排不到——排满
/// 一拍即假性 -ENOMEM。单拍条数帽与 flush 同值：一次 `process_create` 不
/// 在 IRQ 屏蔽加 KL 窗内把整条队列清完（对核等 KL 的 SVC 不被一次创建拖
/// 住）；活数不超帽，故降一即达——生产调用点每拍实排一条。扫描是队列
/// 长度（至多 [`HT_DRAINQ_CAP`]）量级的只读遍历，每个候选条目另付一次
/// [`HandleTable::drain_release_count`]——一遍表长的预扫，须全表扫描才能
/// 定夺的槽在 [`HandleTable::DRAIN_RELEASE_SCAN_CAP`] 个以内才继续（最坏
/// 帽乘表长），超过即按不可放行跳过。
///
/// 窗口：`kern_acquire_irqsave_reentrant`——未持 KL 则取（ktest 直调面），
/// 已持（`sys_process_create` 的 SVC_CLASS_ALL 结构锁窗）则只保存/恢复
/// DAIF、不重入（`kern_acquire` 非计数锁，同核重取自旋死锁）。循环体因此
/// 恒在 IRQ 屏蔽 + KL 窗内（[`drain_pinned_process`] 契约）。
///
/// 语境差异（相对 [`ht_drain_flush`]）：SVC 语境里 drain 落下的
/// `Vmar::Drop` 会 `broadcast()`——闩置本核，由本核 **dispatch 尾**
/// `exit_checks` 收割（SVC 派发尾的零锁等待点）；本函数不在 KL 窗内等回
/// 执（§3.2 等待点必须零锁），与溢出同步回退 [`defer_ht_drain`] 同构。
/// `Vmar::Drop` 的本核脱离步自带，不依赖调用语境。
pub fn ht_drain_assist_below(limit: usize) {
    let _kl = berry_hal_aarch64::kern_lock::kern_acquire_irqsave_reentrant();
    let mut n = 0;
    while process_live() >= limit && n < HT_DRAINQ_CHUNK {
        let len = HT_DRAINQ_LEN.load(Ordering::Relaxed);
        let mut i = len;
        while i > 0 {
            let p = HT_DRAINQ[i - 1].load(Ordering::Relaxed);
            // SAFETY: KL 窗内只读探测。
            if p != 0 && unsafe { drains_to_zero(p) } {
                break;
            }
            i -= 1;
        }
        if i == 0 {
            break;
        }
        let idx = i - 1;
        let p = HT_DRAINQ[idx].load(Ordering::Relaxed);
        // 摘除中段一条：其上各条逐格下移，栈顶清零（纯原子无 unsafe ptr::copy）。
        for k in idx..(len - 1) {
            let v = HT_DRAINQ[k + 1].load(Ordering::Relaxed);
            HT_DRAINQ[k].store(v, Ordering::Relaxed);
        }
        HT_DRAINQ[len - 1].store(0, Ordering::Relaxed);
        HT_DRAINQ_LEN.store(len - 1, Ordering::Release);
        n += 1;
        // SAFETY: 退出钩子移交的独占 Process 钉住引用（队列独占）；KL 窗内。
        unsafe { drain_pinned_process(NonNull::new_unchecked(p as *mut ObjRef)) };
    }
    if HT_DRAINQ_LEN.load(Ordering::Relaxed) == 0 {
        HT_DRAIN_PENDING.store(false, Ordering::Release);
    }
}

// ---- 1.1/S1 调度属性声明：位选律单源已迁 `berry-polface`（W3-Q20，
// host 可测钉板——八位全表/flags=0 回默认/FREEZE_READY 特判/ktest 向量
// 4 测）；此处 re-export 消费（`crate::process::SchedAttr` 既有引用路径
// 零改动）。布局字段见 `调点调度-v1.1.md` §7.2；`flags=0` = 清除覆盖/
// 回继承。`Process` 持默认值、`Thread` 持覆盖值，S2/S5 消费侧从
// effective（默认 ∪ 覆盖）读取——S1 只存不执法。----
pub use berry_polface::SchedAttr;
// SA_FLAG_* 逐名 re-export（不全引 import——FREEZE_CLOCK/RESERVE 在本
// crate 无消费点，全引成 unused import 告警）。
pub use berry_polface::{SA_FLAG_WEIGHT, SA_FLAG_INTENT, SA_FLAG_POLICY,
    SA_FLAG_FREEZE_READY, SA_FLAG_DEADLINE, SA_FLAG_BUDGET, SA_FLAG_AFFINITY, SA_FLAG_PHASE};

/// 线程 = 挂在某 Process 下的执行流描述。`process_start` 前不进调度器。
pub struct Thread {
    /// 所属 Process（ObjRef 钉住——父进程的 process handle 关光后仍可 start）。
    proc: NonNull<ObjRef>,
    /// 入口 VA（process_start 时校验使用）。
    pub entry: usize,
    /// 栈顶 VA（sp0，16 对齐由 process_start 校验）。
    pub sp: usize,
    /// 已启动（true = 已 spawn，再 start → -EBADSTATE）。
    pub started: bool,
    /// 1.1/S1：`sched_setattr` 写入的线程覆盖属性（flags=0 = 回 Process 默认）。
    pub sched_attr: SchedAttr,
    /// 1.1/S3-b：单线程冻结嵌套深度（最后一个 token close 才 thaw）。
    pub freeze_depth: u32,
    /// ——`signal_state` 映射为 Thread `SIGNAL_TERMINATED`（join 等待者由
    /// `object_wait_one(th, TERMINATED, …)` 收割，裁决二：内核侧 join 的
    /// 死透保证）。与 started 并存两 bool 不上 enum——最小扰动 process_start
    /// 既有消费点。
    pub exited: bool,
    /// S23：本线程当前已入账 `DL_TOTAL_UTIL_Q12` 的 deadline 利用率（Q12 定点，
    /// 1.0 = 4096；0 = 未占账）。由退出钩子与 `Drop` 幂等归还，防账本泄漏。
    pub dl_util_q12: u64,
}

impl Thread {
    /// 建未启动线程（入口/栈先置 0，`process_start` 填）。构造即钉住 `proc_ref`。
    ///
    /// # Safety
    /// `proc_ref` 须为在表、类型 Process 的活对象。
    pub unsafe fn new(proc_ref: NonNull<ObjRef>) -> Self {
        (*proc_ref.as_ptr()).retain();
        Self { proc: proc_ref, entry: 0, sp: 0, started: false, exited: false,
               sched_attr: SchedAttr::default(), freeze_depth: 0, dl_util_q12: 0 }
    }

    /// 所属 Process 对象标识（process_start 校验 thread↔process 归属）。
    pub fn owner(&self) -> NonNull<ObjRef> {
        self.proc
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        // S23：兜底归还 deadline 利用率账本（未启动即销毁或未走退出钩子的对象；
        // 若 task_exit_hook 已归还则 dl_util_q12 == 0 幂等无操作）。
        let u = core::mem::take(&mut self.dl_util_q12);
        if u > 0 {
            crate::syscall::dl_util_release(u);
        }
        // SAFETY: 构造时 retain 过；单核顺序。
        unsafe { ObjRef::release(self.proc) };
    }
}
