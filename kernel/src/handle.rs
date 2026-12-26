//! handle 表 + rights + 内核对象壳（`能力模型设计.md` §2/§4；决策 #28 位域）。
//!
//! Phase 3-0：纯内核层——尚无 syscall 接线（3-1 起 v1 27 号经此门控），本步
//! ktest `HANDLE ok` 验证语义，外部行为零变化（语义用例见 `ktest::test_handle`；
//! 内核 bin 是 no_std 无 host test 入口，berry-mm 式 host 单测不适用）。
//!
//! - handle = **槽位号[15:0] | 代号 gen[29:16]**（bit31 预留类型编码，v2 可选，
//!   `docs/系统调用ABI设计-v1.0.md` §8.1）。`0` = 非法（槽 0 恒空）。
//! - **代号 v1 预留**：gen 从 1 起、槽位重用单调 +1；旧 gen 值查表 →
//!   [`ERR_BAD_HANDLE`]。v3 启用 DEAD 检测后，对象死亡主动作废代号 → 改返
//!   `ERR_DEAD`（「死活感知」与「权限派生」分工见能力模型 §2）。
//! - **权限在 handle 不在对象**：每槽自带 rights；对象本体由 [`ObjRef`] 共享
//!   （引用计数 = 持有它的 handle 数，最后 close 释放）。
//! - 权限只能收紧：`duplicate` 要求新 rights ⊆ 原（防提权，永不增权）。
//!
//! 页表帧随地址空间末持有者的 Drop 归还（页表帧回收刀，`vmar.rs` 模块头）；
//! `RIGHT_DUPLICATE` 位自 P3-1 起执法——syscall 面（`sys_handle_duplicate` 经
//! [`HandleTable::rights_of`] 探针）源 handle 缺位即 -EACCES，内核内部直调
//! [`HandleTable::duplicate`]（boot 插表/ktest 表 API 的授能语境）不设此门。
//! 3-2 起 Vmo 销毁回收未映射物理页（`Vmo::Drop`），映射未解除的 VMO 拒 close
//! （悬空 PTE 防线，见 [`HandleTable::close`]）；表主已死时的同类 VMO 令牌
//! 移交孤儿表（本模块「孤儿表」节），由 [`orphan_rescan`] 在无 Region 再指
//! 着它时放行销毁。

use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::UnsafeCell;
use core::ptr::NonNull;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

/// ktest 故障注入位：非零 = 接下来第 N 次**入表取目的地槽**（[`HandleTable::insert_ref`] / [`HandleTable::replace`]，任一表）返 [`ERR_NO_MEMORY`]，造「调用方句柄表恰在第 i 枚令牌入表时满」的形——表满的两条真路（65536 槽、堆耗尽）在靴里造不起。生产语境恒零，一次 relaxed 读即过。
pub static KT_INSERT_REF_FAIL_AT: AtomicU32 = AtomicU32::new(0);

/// 故障注入位记一次：落在「1 → 0」的那一次返真。
#[inline]
fn kt_insert_ref_fail_tick() -> bool {
    KT_INSERT_REF_FAIL_AT.load(Ordering::Relaxed) != 0
        && KT_INSERT_REF_FAIL_AT.fetch_sub(1, Ordering::Relaxed) == 1
}

/// handle（`berry_handle_t`，u32；位域见模块注释）。
pub type Handle = u32;
/// rights（`berry_rights_t`，u64 位掩码）。
pub type Rights = u64;

// ---- rights / 错误码 / 信号位（ABI §8.2 数值冻结）——单源生成 ----
// 常量本体在 `crate::abi_gen`（`tools/abi.toml` 生成文件）；此处 re-export
// 维持既有路径（`crate::handle::RIGHT_*`/`ERR_*`/`SIGNAL_*` 被 syscall/ktest
// 直接引用）。位表是 ABI 冻结值、未消费位全量在册（dead_code 由 main.rs 的
// `mod abi_gen` 整体豁免）。改值/加位先改 abi.toml 再 `just abi-gen`。
// `mod abi_gen` 的 dead_code 豁免盖常量本体；`pub use` 转发的未消费冻结位
// （EXECUTE/INSPECT/TRANSFER 等）另触发 unused_imports——同样整体豁免。
#[allow(unused_imports)]
pub use crate::abi_gen::{
    ERR_ACCESS_DENIED, ERR_AGAIN, ERR_BAD_HANDLE, ERR_BAD_STATE, ERR_BUSY, ERR_FAULT,
    ERR_INVALID_ARG, ERR_NOT_FOUND, ERR_NOT_SUPPORTED, ERR_NO_MEMORY, ERR_OUT_OF_RANGE,
    ERR_TIMEDOUT, RIGHT_DUPLICATE, RIGHT_EXECUTE, RIGHT_INSPECT, RIGHT_MANAGE, RIGHT_MAP,
    RIGHT_READ, RIGHT_RECV, RIGHT_SEND, RIGHT_SET_POLICY, RIGHT_SIGNAL, RIGHTS_SAME,
    RIGHT_TRANSFER, RIGHT_WRITE, SIGNAL_READABLE, SIGNAL_TERMINATED, SIGNAL_USER_MASK,
    SIGNAL_WAKE_PENDING,
    SIGNAL_WRITABLE,
};

// ---- handle 位域（决策 #28：低位槽位、中位代号、高位可选类型）----
// 常量与 encode/decode 单源在 berry-hdlface（W3-Q8 host 钉板——位域编码
// 律/别名拒/发行域门表驱动在册）；此处 re-export 维持 kernel 内路径。
pub use berry_hdlface::{
    decode_gen, decode_slot, encode, gen_in_issue_domain, has_reserved_bits,
    slot_index_valid, GEN_MASK,
};

/// 对象类型（镜像 `berry_obj_type` 枚举值，ABI §8.2 冻结）。
/// Process/Channel 等暂无构造点——3-3/3-4 增补对象时启用，全表先冻结在册。
#[allow(dead_code)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum ObjType {
    Process = 1,
    Thread = 2,
    Vmo = 3,
    Vmar = 4,
    Channel = 5,
    Event = 6,
    EventPair = 7,
    Interrupt = 8,
    Resource = 9,
    Timer = 10,
    Job = 11,
    SuspendToken = 12,
}

/// 内核对象壳（Zircon 务实派，ADR #4：对象在内核、用户态只见整数 handle）。
/// 3-3 起 Process/Thread 入壳（`process.rs`；对象间钉住见 [`ObjRef::retain`]）。
pub enum KernelObj {
    Vmo(crate::vmo::Vmo),
    Vmar(crate::vmar::Vmar),
    Process(crate::process::Process),
    Thread(crate::process::Thread),
    Channel(crate::channel::ChannelEnd),
    Event(crate::event::Event),
    #[allow(dead_code)] // Drop 即语义（thaw_by_pinned）——field 不被直接读
    SuspendToken(crate::suspend::SuspendTok),
}

impl KernelObj {
    pub fn obj_type(&self) -> ObjType {
        match self {
            KernelObj::Vmo(_) => ObjType::Vmo,
            KernelObj::Vmar(_) => ObjType::Vmar,
            KernelObj::Process(_) => ObjType::Process,
            KernelObj::Thread(_) => ObjType::Thread,
            KernelObj::Channel(_) => ObjType::Channel,
            KernelObj::Event(_) => ObjType::Event,
            KernelObj::SuspendToken(_) => ObjType::SuspendToken,
        }
    }

    /// 只读取 Vmo 本体（类型门控后的防御性解包——不符返 None，调用方折错误码
    /// 而非 panic，守 syscall 边界无 panic 纪律）。
    pub fn as_vmo(&self) -> Option<&crate::vmo::Vmo> {
        match self {
            KernelObj::Vmo(v) => Some(v),
            _ => None,
        }
    }

    /// 可变取 Vmo 本体（syscall 写路径；同上防御性）。
    pub fn as_vmo_mut(&mut self) -> Option<&mut crate::vmo::Vmo> {
        match self {
            KernelObj::Vmo(v) => Some(v),
            _ => None,
        }
    }

    /// 可变取 Vmar 本体（vmar_* syscall；同上防御性）。
    pub fn as_vmar_mut(&mut self) -> Option<&mut crate::vmar::Vmar> {
        match self {
            KernelObj::Vmar(v) => Some(v),
            _ => None,
        }
    }

    /// 只读取 Process 本体（process_start 校验归属等）。
    pub fn as_process(&self) -> Option<&crate::process::Process> {
        match self {
            KernelObj::Process(p) => Some(p),
            _ => None,
        }
    }

    /// 可变取 Process 本体（process_start 写子进程 handle 表 / spawn 派发标签）。
    pub fn as_process_mut(&mut self) -> Option<&mut crate::process::Process> {
        match self {
            KernelObj::Process(p) => Some(p),
            _ => None,
        }
    }

    /// 可变取 Thread 本体（process_start 写 started/entry/sp）。
    pub fn as_thread_mut(&mut self) -> Option<&mut crate::process::Thread> {
        match self {
            KernelObj::Thread(t) => Some(t),
            _ => None,
        }
    }

    /// 可变取 Channel 端点本体（channel_send/recv 队列操作；同上防御性）。
    pub fn as_channel_mut(&mut self) -> Option<&mut crate::channel::ChannelEnd> {
        match self {
            KernelObj::Channel(c) => Some(c),
            _ => None,
        }
    }

    /// 只读取 Channel 端点本体（wait 面信号状态查询——4-2）。
    pub fn as_channel(&self) -> Option<&crate::channel::ChannelEnd> {
        match self {
            KernelObj::Channel(c) => Some(c),
            _ => None,
        }
    }

    /// 可变取 Event 本体（object_signal 置/清位；同上防御性——wait 面统一走
    /// syscall.rs `signal_state`，Event 只读路径不再单独取本体）。
    pub fn as_event_mut(&mut self) -> Option<&mut crate::event::Event> {
        match self {
            KernelObj::Event(e) => Some(e),
            _ => None,
        }
    }
}

/// 共享对象体：原子引用计数 + 对象本体（Lock Model #62 Wave 2A 拆 `KERN_LOCK` 地基）。
///
/// `refs` 升级为 `AtomicUsize`（标准 Rust `Arc` `Relaxed`/`Release`+`Acquire` 栅栏协议），
/// 彻底解除对象生命周期计数对全局 `KERN_LOCK` 的强绑定，为后续 per-Process `HandleTable`
/// 细粒度锁与免 KL IPC 热路径奠定并发安全地基。
pub struct ObjRef {
    /// 持有本对象的原子引用数（handle 计 + 内部钉住计）。
    refs: AtomicUsize,
    pub obj: KernelObj,
}

impl ObjRef {
    /// 内部钉住（`Arc::clone` 同款序：`Relaxed` 自增 + 溢出守卫）。
    #[inline]
    pub fn retain(&self) {
        let prev = self.refs.fetch_add(1, Ordering::Relaxed);
        assert!(prev < usize::MAX / 2, "ObjRef::retain: 引用计数接近溢出");
    }

    /// 原子递减引用并返回**递减后**的引用数；归零时插入 `Acquire` 栅栏确保全部前序
    /// 读写对销毁核可见（标准 `Arc::drop` 协议）。
    #[inline]
    pub(crate) fn dec_ref(&self) -> usize {
        let prev = self.refs.fetch_sub(1, Ordering::Release);
        debug_assert!(prev >= 1, "ObjRef::dec_ref: 引用计数下溢");
        if prev == 1 {
            core::sync::atomic::fence(Ordering::Acquire);
        }
        prev - 1
    }

    /// 钉住释放：原子 -1，归零则插入 `Acquire` 栅栏并销毁。
    ///
    /// **已配对的通道端点不走本函数**：放后恰剩对端的互钉（refs==1）时，终局
    /// 仲裁（标 DEAD、赢单拆对）必须跟着这一次释放走，而本函数不带钩子——两端
    /// 都从这种角落放掉最后一枚对外引用，就谁也不仲裁，一对端点连队列预储永生
    /// （各占整页）。带钩子的放钉面：表柄（`HandleTable::close` / `drain`，直接
    /// 走 `dec_ref`）、睡眠钉（`channel::release_with_note`）与在途令牌（通道
    /// 排空面 `release_msg_tokens`），后两处走 [`Self::release_unchecked`]。调试
    /// 构建钉住这一条：放后仍剩引用而对象是已配对的端点即红，红点就是漏钩的
    /// 那一处（放后归零的不在此列——未配对端点的常规销毁）。
    ///
    /// # Safety
    /// `ptr` 须来自一次成功的 `retain`（活对象），且此后不再使用。
    pub unsafe fn release(ptr: NonNull<Self>) {
        // SAFETY: 调用方契约（retain 过）；`dec_ref` 归零时自带 Acquire 栅栏。
        let remain = unsafe { (*ptr.as_ptr()).dec_ref() };
        if remain == 0 {
            // SAFETY: 引用归零、无别名——收回 Box，随后独占销毁。
            unsafe { drop(Box::from_raw(ptr.as_ptr())) };
            return;
        }
        // SAFETY: 递减后仍剩引用、对象活；只读类型与 peer 位。
        debug_assert!(
            !unsafe { crate::channel::is_paired_end(ptr) },
            "ObjRef::release: 已配对的通道端点须经带终局钩子的放钉面（channel::release_with_note 或通道排空面），不走裸 release"
        );
    }

    /// [`ObjRef::release`] 的无断言形——**只给自带通道终局钩子的放钉面用**
    /// （`channel::release_with_note` 与通道排空面 `release_msg_tokens`：先读
    /// 放前的引用数，放完再按它补钩）。别的调用点一律走 [`ObjRef::release`]。
    ///
    /// # Safety
    /// 同 [`ObjRef::release`]（活对象、此后不再使用）；调用方须自带通道终局钩子。
    pub(crate) unsafe fn release_unchecked(ptr: NonNull<Self>) {
        // SAFETY: 调用方契约（retain 过）；`dec_ref` 归零时自带 Acquire 栅栏。
        let remain = unsafe { (*ptr.as_ptr()).dec_ref() };
        if remain == 0 {
            // SAFETY: 引用归零、无别名——收回 Box，随后独占销毁。
            unsafe { drop(Box::from_raw(ptr.as_ptr())) };
        }
    }

    /// 引用计数原子读探针（`Acquire` 序，供 channel 终局仲裁与 VMO 独体检查消费）。
    #[inline]
    pub fn refcount(&self) -> usize {
        self.refs.load(Ordering::Acquire)
    }
}

// ---- 孤儿表（跨表生命周期倒挂的零泄漏闭合，2026-11-24）----
//
// 形态：子进程的私有 VMO（mmap 窗、线程栈）映在本进程空间，而 root Vmar 的
// 句柄副本还在父表里（berry-exec 把 root Vmar 的 dup 作 gift 交给子进程、父
// 留 hv 到 reap）。子退出 drain 时 root Vmar 不 Drop，私有 VMO 仍被映射——旧
// 处置是「令牌随死表泄漏」：refs 不动、槽置 Free，此后无人 release；父随后
// close(hv) 使 mapcnt 归零，帧却永不还。父先于子退出是同病反向（映像与栈
// VMO 的句柄在父表、映射在子空间）。
//
// 新处置：两处泄漏臂（[`HandleTable::drain`] phase-2、
// `channel::release_msg_tokens`）把本槽持有的**那一枚引用令牌移交本表**——不
// 丢令牌、不改 refs，对象照旧存活（`Region.vmo` 裸指针恒活）。
// [`orphan_rescan`] 逐槽重判：VMO「未被映射且未 demand 登记」且 refs==1 ⟺
// 已无 Region 指着它、也无任何表持有它 ⟺ 放行 `ObjRef::release`（refs 归零
// → `Vmo::Drop` 还帧）并清槽。重扫点三处：`Vmar::Drop` 清账步之后（全部
// Region 的 untrack 做完再扫）、`Vmar::unmap` 的 untrack 之后、`drain` 收尾。
//
// 为什么判据带 refs==1：SMP 下 VMO 若仍被某张表持有（refs≥2），该表所属核
// 可以随时经它发起新的 map/map_demand——「此刻未映射」不是稳定态；refs==1
// 时全系统只剩本表这一枚引用，无任何句柄可达它，新的映射在结构上发不起来。
//
// 互斥：入队与重扫全在 KL 窗内（drain / 通道终局 / Vmar Drop / unmap 的 SVC
// 窗）——跨核由 KL 串行，无第二把锁；槽体的读写因此独占，`used` 位原子只为
// 只读口 [`orphan_len`] 的锁外读。ktest 的 sched::init 前直调是单核屏蔽窗，
// 等价满足。
//
// 容量：定长 128 槽（每槽一枚 VMO 令牌，16B/槽）加堆上续接链。每个退出进程
// 通常留 0 到个位数枚（mmap 窗与线程栈），父 reap 时 close(hv) 即触发重扫
// 清空；但一张表可持 256 枚 VMO（`process::MAX_VMO_PER_PROC`），定长槽单独
// 兜不住「单进程持满私有 VMO 后退出」——槽满之后由续接链收下（一枚令牌一个
// 节点，可失败装箱）。只有内核堆分配失败才回落到旧的泄漏处置（令牌随死表
// 滞留，对象不先于区间死的安全方向）并计数（[`orphan_overflow`]），不 panic
// ——drain 与终局排空都在 Drop 链纪律之内。

/// 孤儿槽数（定长；`pub` = ktest 溢出臂按容量造形，零第二处魔数）。
pub const ORPHAN_SLOTS_CAP: usize = 128;

/// 孤儿槽：`used` 在位 = `obj` 为 `Some`（一枚移交来的引用令牌）。
struct OrphanSlot {
    used: AtomicBool,
    obj: UnsafeCell<Option<NonNull<ObjRef>>>,
}

// SAFETY: `obj` 的一切读写都在 KL 窗内（入队 = drain / 通道终局排空，出队 =
// 重扫），跨核互斥由 KL 承担；锁外读者只读 `used` 原子位。
unsafe impl Sync for OrphanSlot {}

static ORPHANS: [OrphanSlot; ORPHAN_SLOTS_CAP] =
    [const { OrphanSlot { used: AtomicBool::new(false), obj: UnsafeCell::new(None) } }; ORPHAN_SLOTS_CAP];

/// 溢出链节点：定长槽满之后的续接位（一枚令牌一个节点）。重扫逐节点先摘
/// `next` 再处置——链的拆解不递归（链长上界是全系统独体 VMO 数，递归析构会
/// 撞内核栈）。
struct OrphanNode {
    obj: NonNull<ObjRef>,
    next: Option<Box<OrphanNode>>,
}

/// 溢出链头（KL 窗内独占；锁外读者只读 [`ORPHAN_CHAIN_LEN`] 原子计数）。
struct OrphanChain(UnsafeCell<Option<Box<OrphanNode>>>);

// SAFETY: 链的一切读写都在 KL 窗内（入队 = 定长槽满时的 drain / 通道终局
// 排空，出队 = 重扫），跨核互斥由 KL 承担。
unsafe impl Sync for OrphanChain {}

static ORPHAN_CHAIN: OrphanChain = OrphanChain(UnsafeCell::new(None));

/// 溢出链在册枚数（KL 窗内增减，Relaxed——只供锁外只读口，不作同步边）。
static ORPHAN_CHAIN_LEN: AtomicUsize = AtomicUsize::new(0);

/// 孤儿表溢出累计（单调只增）：每次溢出 = 一枚仍被映射的 VMO 令牌按旧处置
/// 随死表滞留（其帧在 root Vmar 清账后仍不还）。恒 0 为期望态；非 0 只可能
/// 来自内核堆分配失败。
static ORPHAN_OVERFLOW: AtomicUsize = AtomicUsize::new(0);

/// 测试注入（ktest 孤儿表溢出臂专用；生产路径恒 false）：置位后定长槽满时
/// 堆上续接一律按分配失败处理，走回落泄漏臂并计数——真实的内核堆耗尽在
/// 自测里无法稳定造形，回落臂的牙齿靠它。
static ORPHAN_TEST_FORCE_OOM: AtomicBool = AtomicBool::new(false);

/// 测试注入开关（见 [`ORPHAN_TEST_FORCE_OOM`]）。
pub fn orphan_test_force_oom(on: bool) {
    ORPHAN_TEST_FORCE_OOM.store(on, Ordering::Relaxed);
}

/// 把一枚引用令牌移交孤儿表（先定长槽，满则溢出链）。返回 `false` = 续接
/// 链的节点分配失败：令牌未入表，调用方按旧泄漏处置（不得再 release——对象
/// 仍被某 Vmar 的 Region 指着，release 即悬空），溢出计数已加。
///
/// # Safety
/// `ptr` 须为活对象的独占引用令牌（调用方此后不再触它——所有权移交）；KL
/// 窗 + IRQ 屏蔽内调用（drain / 终局排空的既有契约）。
pub(crate) unsafe fn orphan_put(ptr: NonNull<ObjRef>) -> bool {
    for slot in ORPHANS.iter() {
        if slot.used.load(Ordering::Relaxed) {
            continue;
        }
        // SAFETY: 空槽——KL 窗内唯一访问者（入队/重扫同在 KL 窗）；先写槽体
        // 后 Release 置位，锁外的 len 读者见位即见完整槽。
        unsafe { *slot.obj.get() = Some(ptr) };
        slot.used.store(true, Ordering::Release);
        return true;
    }
    // 定长槽满：堆上续接（`heap::try_box` 与建树同一可失败装箱口——堆 OOM
    // 折回落臂，不在 Drop 链里 panic）。
    if !ORPHAN_TEST_FORCE_OOM.load(Ordering::Relaxed) {
        if let Some(mut node) = crate::heap::try_box(OrphanNode { obj: ptr, next: None }) {
            // SAFETY: KL 窗内唯一访问者——取旧头接在新节点之后，再发布新头。
            unsafe {
                node.next = (*ORPHAN_CHAIN.0.get()).take();
                *ORPHAN_CHAIN.0.get() = Some(node);
            }
            ORPHAN_CHAIN_LEN.fetch_add(1, Ordering::Relaxed);
            return true;
        }
    }
    ORPHAN_OVERFLOW.fetch_add(1, Ordering::Relaxed);
    false
}

/// 重扫孤儿表（三个重扫点共用的公开入口）：逐槽重判，可放的 release 并清
/// 槽，仍被映射的原位留待下一重扫点。经 irqsave 守卫取 KL
/// （`vmar::pt_dead_trees_sweep` 同款）：先屏蔽中断再物理取（雷 2 纪律），已在
/// 身则不重取，出口只放所取之锁并恢复入口 DAIF——调用者在解蔽态直调也安全，
/// 现役调用点都在屏蔽态、行为不变。重扫只做 release，零等待零分配
/// （`Vmo::Drop` 还帧在 `ALLOC_LOCK` 窗内，KL 之内）。
pub(crate) fn orphan_rescan() {
    let _kl = berry_hal_aarch64::kern_lock::kern_acquire_irqsave_reentrant();
    // SAFETY: KL 窗内（守卫保证）——槽表唯一访问窗。
    unsafe { orphan_rescan_locked() };
}

/// 一枚孤儿令牌是否可放行：refs==1（全系统只剩孤儿表这一枚引用）且 VMO
/// 未 demand 登记且未映射。三个分量按代价升序短路——`demand_mapped` 是
/// O(1)，`any_mapped` 要线性扫页账（滞留的大 demand 孤儿若先扫它，每次重扫
/// 都白付一遍全表读，而重扫挂在每一次 unmap 与 Vmar Drop 上）。
///
/// # Safety
/// `ptr` 活（入队携一枚引用，除 [`orphan_rescan_locked`] 外无人放）；KL 窗内
/// 只读探测。
unsafe fn orphan_freeable(ptr: NonNull<ObjRef>) -> bool {
    // SAFETY: 调用方契约——令牌活；只读原子探测。
    let r = unsafe { &*ptr.as_ptr() };
    r.refcount() == 1
        && match &r.obj {
            KernelObj::Vmo(v) => !v.demand_mapped() && !v.any_mapped(),
            _ => true,
        }
}

/// 重判本体（调用方须已在 KL 窗内）。槽内 `used` 在位而 `obj` 为 `None` 是
/// 构造上不可达态（入队先写体后置位、重扫先清体后清位）——遇之只跳过，
/// 不替它清位（位在而体空的槽若被清位，等于凭空放行一枚去向不明的令牌）。
unsafe fn orphan_rescan_locked() {
    for slot in ORPHANS.iter() {
        if !slot.used.load(Ordering::Acquire) {
            continue;
        }
        // SAFETY: `used` 在位 ⇒ 槽体已发布；KL 窗内唯一访问者是本函数。
        let cell = slot.obj.get();
        // SAFETY: 同上；`Option<NonNull>` 是 Copy，读出不改槽。
        let Some(ptr) = (unsafe { *cell }) else {
            continue;
        };
        // SAFETY: 判据见函数注——与 drain phase-2 的入队判据同源双分量，再加
        // refs==1（见块头注）。
        if !unsafe { orphan_freeable(ptr) } {
            continue; // 仍被映射：原位留给下一重扫点
        }
        // SAFETY: 同上；先清槽体后清位——位清之后槽体不再被读。
        unsafe { *cell = None };
        slot.used.store(false, Ordering::Release);
        // SAFETY: refs==1 ⇒ 孤儿表是唯一持有者；release 归零即 drop Box
        //（Vmo::Drop 还帧）。此后 ptr 悬空，本函数不再触。
        unsafe { ObjRef::release(ptr) };
    }
    // 溢出链：整链摘下，逐节点先摘后继再处置（链的拆解不递归）；仍被映射的
    // 节点接回保留链，末了把保留链挂回原位。
    // SAFETY: KL 窗内——链的唯一访问窗。
    let mut chain = unsafe { (*ORPHAN_CHAIN.0.get()).take() };
    let mut keep: Option<Box<OrphanNode>> = None;
    while let Some(mut node) = chain {
        chain = node.next.take();
        // SAFETY: node 是本函数独占的活节点，其令牌入队时携一枚引用。
        if unsafe { orphan_freeable(node.obj) } {
            ORPHAN_CHAIN_LEN.fetch_sub(1, Ordering::Relaxed);
            let ptr = node.obj;
            drop(node); // 节点先走（next 已摘空，析构不递归）
            // SAFETY: refs==1 ⇒ 孤儿表是唯一持有者；release 归零即 drop Box
            //（Vmo::Drop 还帧）。此后 ptr 悬空。
            unsafe { ObjRef::release(ptr) };
        } else {
            node.next = keep;
            keep = Some(node);
        }
    }
    // SAFETY: 同上——KL 窗内发布保留链。
    unsafe { *ORPHAN_CHAIN.0.get() = keep };
}

/// 孤儿表在册枚数（只读口——诊断与 ktest；定长槽读 `used` 位、续接链读原子
/// 计数，不为快照一致性）。
pub fn orphan_len() -> usize {
    ORPHANS
        .iter()
        .filter(|s| s.used.load(Ordering::Acquire))
        .count()
        + orphan_chain_len()
}

/// 溢出链在册枚数（只读口；定长槽满之后的续接部分）。
pub fn orphan_chain_len() -> usize {
    ORPHAN_CHAIN_LEN.load(Ordering::Relaxed)
}

/// 孤儿表溢出累计（只读口；恒 0 为期望态，非 0 = 续接链节点分配失败，有
/// 映射中 VMO 的帧随死表滞留到其 root Vmar 清账之后）。
pub fn orphan_overflow() -> usize {
    ORPHAN_OVERFLOW.load(Ordering::Relaxed)
}

/// 槽状态：空槽记住 `next_gen`（重用时代号单调 +1——旧 handle 值自然作废）。
enum SlotState {
    Free { next_gen: u32 },
    Used { gen: u32, obj: NonNull<ObjRef>, rights: Rights },
}

/// handle 表（能力模型 §4：每进程一张——3-4a 起真拆分：Process 拥有自己的表，
/// EL0 syscall 经任务标签派发到所属进程表；本类型另作内核侧表供 ktest/boot）。
///
/// 单核顺序访问（v1 无 SMP；IRQ 上下文不碰表——syscall 均同步异常路径）。
pub struct HandleTable {
    /// 槽 0 恒 `Free`（handle 0 = `BERRY_HANDLE_INVALID`）。
    slots: Vec<SlotState>,
    /// Lock Model #62 Wave 2A：本表当前在册 Channel 句柄数（O(1) 供 `pi.rs` 跳过无通道表）。
    channel_count: usize,
    /// Lock Model #62 Wave 2A：每进程 64B 对齐公平 FIFO 表锁（供 Wave 3 `PerProcessHandleTable`
    /// 细粒度拆 `KERN_LOCK` 消费；跨表操作经 `lock_table_pair` 规范升序防 AB-BA 死锁）。
    table_lock: berry_hdlface::TableTicketLock,
}

impl HandleTable {
    /// 建空表（槽 0 保留）。
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            channel_count: 0,
            table_lock: berry_hdlface::TableTicketLock::new(),
        }
    }

    /// 取本进程句柄表 64B 公平队列锁（Wave 3 `PerProcessHandleTable` 细粒度入口）。
    #[inline]
    #[allow(dead_code)]
    pub fn lock_table(&self) -> berry_hdlface::TableLockGuard<'_> {
        self.table_lock.lock()
    }

    /// 按规范地址升序同时锁定两张进程句柄表（同表自动去重防自死锁，跨表杜绝 AB-BA 死锁）。
    #[inline]
    #[allow(dead_code)]
    pub fn lock_table_pair<'a>(a: &'a Self, b: &'a Self) -> berry_hdlface::DualTableGuard<'a> {
        berry_hdlface::lock_table_pair(&a.table_lock, &b.table_lock)
    }

    /// 本表是否在册任意 Channel 句柄（O(1) 供 `pi.rs` 快速跳过无通道进程表）。
    #[inline]
    pub const fn has_channels(&self) -> bool {
        self.channel_count != 0
    }

    /// 放入对象并授予 rights，返回新 handle（取最低可用空槽）。
    pub fn insert(&mut self, obj: KernelObj, rights: Rights) -> Result<Handle, i32> {
        let slot = self.alloc_slot()?;
        let gen = self.take_gen(slot)?;
        let is_chan = matches!(obj, KernelObj::Channel(_));
        let Some(boxed) = crate::heap::try_box(ObjRef { refs: AtomicUsize::new(1), obj }) else {
            return Err(ERR_NO_MEMORY);
        };
        // SAFETY: 刚 into_raw 的裸指针，非空。
        let obj = unsafe { NonNull::new_unchecked(Box::into_raw(boxed)) };
        self.slots[slot] = SlotState::Used { gen, obj, rights };
        if is_chan {
            self.channel_count += 1;
        }
        Ok(encode(slot as u32, gen))
    }

    /// 复制 handle（永不增权；同对象原子引用 +1）。
    pub fn duplicate(&mut self, h: Handle, rights: Rights) -> Result<Handle, i32> {
        let (obj, orig_rights) = self.lookup(h)?;
        let new_rights = if rights == RIGHTS_SAME { orig_rights } else { rights };
        if new_rights == 0 || new_rights & !orig_rights != 0 {
            return Err(ERR_ACCESS_DENIED);
        }
        let slot = self.alloc_slot()?;
        let gen = self.take_gen(slot)?;
        // SAFETY: lookup 已验指针在表且 refs ≥ 1；原子 retain。
        let is_chan = unsafe {
            let r = &*obj.as_ptr();
            r.retain();
            matches!(r.obj, KernelObj::Channel(_))
        };
        self.slots[slot] = SlotState::Used { gen, obj, rights: new_rights };
        if is_chan {
            self.channel_count += 1;
        }
        Ok(encode(slot as u32, gen))
    }

    /// 关闭 handle：引用 -1，归零则释放对象。旧 handle 值此后必
    /// [`ERR_BAD_HANDLE`]（槽 `next_gen` 已 +1）。
    ///
    /// 3-2/G4-2 拒绝面：**本次 close 会销毁独体（refs==1）且 VMO 映射未解除
    /// 或 demand 区间仍登记 → 拒**（-EBUSY，判据 `any_mapped() ||
    /// demand_mapped()`）——归零销毁 Vmo 有两个后患：Vmar Region 存着该对象
    /// 裸指针（unmap 回调映射计数/供给链解引用）→ 悬空（demand 分量 = G4-2
    /// 修批 P0-1 面 a/c：未供给页 mapcnt 恒 0 而指针已活，独立钉）；仍被映射
    /// 的物理页若归还 → PA 复用经残留 PTE 静默腐败。**别名 close（refs≥2）
    /// 放行**——对象不死，存活句柄继续钉住它；先 unmap（或先 close 别名）
    /// 再 close 最后一个。Vmar 带 live 映射时 close 不拒（v1 政策维持——
    /// G4-2 修批起由 `Vmar::Drop` 收口：注销 demand 登记槽 + 放 demand 钉，
    /// 不产悬垂）。
    pub fn close(&mut self, h: Handle) -> Result<(), i32> {
        let (slot, gen, obj, _) = self.lookup_at(h)?;
        // SAFETY: 指针在表、refs ≥ 1；只读原子探测（close 拒绝面——只拦销毁性 close）。
        let is_chan = unsafe {
            let r = &*obj.as_ptr();
            if r.refcount() == 1 {
                if let KernelObj::Vmo(v) = &r.obj {
                    if v.any_mapped() || v.demand_mapped() {
                        return Err(ERR_BUSY);
                    }
                }
            }
            matches!(r.obj, KernelObj::Channel(_))
        };
        if is_chan {
            self.channel_count = self.channel_count.saturating_sub(1);
        }
        // SAFETY: 指针在表、refs ≥ 1；原子 dec_ref（归零自带 Acquire 栅栏）。
        let refs = unsafe { (*obj.as_ptr()).dec_ref() };
        if refs == 0 {
            unsafe { drop(Box::from_raw(obj.as_ptr())) };
        } else if refs == 1 {
            // SAFETY: 递减后指针仍活（refs==1）；`EndgameCoord` 保证并发双关闭恰一胜者。
            unsafe { crate::channel::note_refs_released(obj, refs) };
        }
        self.slots[slot] = SlotState::Free { next_gen: gen + 1 };
        Ok(())
    }

    /// 原子换槽：关掉 `h`，把 `repl` 的对象令牌与权利搬进一个新槽，新 handle
    /// 回给调用者（两旧值均失效）。**任一步失败则表不动、两旧值原样有效**
    /// （3b3 审查 M5 定下的原子承诺）：可失败步全排在第一次动表之前——查表、
    /// 取目的地槽（表满 65536 槽 / 堆耗尽 → [`ERR_NO_MEMORY`]）、关 `h` 的
    /// 独体映射拒（下方预判）。
    ///
    /// 取目的地槽必须排在腾 `repl` 槽**之前**：`repl` 落在代号已用满的槽上时，
    /// 腾出来的空槽不可再用，取槽失败即返 [`ERR_NO_MEMORY`]——旧序先腾槽后取槽，
    /// 此刻 `repl` 的槽已置空：调用者收了错误码却丢了合法能力，它那枚对象令牌
    /// 随槽蒸发、对象永不释放。副作用：新 handle 不再回落 `repl` 的原槽（取槽
    /// 时该槽仍在用），落最低的其余空槽或尾槽；位域律不变。
    pub fn replace(&mut self, h: Handle, repl: Handle) -> Result<Handle, i32> {
        if h == repl {
            return Err(ERR_INVALID_ARG);
        }
        let (_, _, hobj, _) = self.lookup_at(h)?;
        let (r_slot, r_gen, obj, rights) = self.lookup_at(repl)?;
        // SAFETY: 指针在表（lookup_at 过）；只读原子探测。
        unsafe {
            let r = &*hobj.as_ptr();
            if r.refcount() == 1 {
                if let KernelObj::Vmo(v) = &r.obj {
                    if v.any_mapped() || v.demand_mapped() {
                        return Err(ERR_BUSY);
                    }
                }
            }
        }
        let slot = self.alloc_slot_for_insert()?;
        let gen = self.take_gen(slot)?;
        // 自此无失败出口：收尾 [`Self::close`] 的两个拒源（查表、独体 VMO 映射拒）
        // 已在上面对同一对象、同一引用数判过；下面两步只搬令牌，不增减引用。
        self.slots[r_slot] = SlotState::Free { next_gen: r_gen + 1 };
        self.slots[slot] = SlotState::Used { gen, obj, rights };
        self.close(h)?;
        Ok(encode(slot as u32, gen))
    }

    pub fn take(&mut self, h: Handle) -> Result<(NonNull<ObjRef>, Rights), i32> {
        let (slot, gen, obj, rights) = self.lookup_at(h)?;
        // SAFETY: 槽内活对象，只读判类型维护 channel_count。
        if unsafe { matches!((*obj.as_ptr()).obj, KernelObj::Channel(_)) } {
            self.channel_count = self.channel_count.saturating_sub(1);
        }
        self.slots[slot] = SlotState::Free { next_gen: gen + 1 };
        Ok((obj, rights))
    }

    pub fn insert_ref(&mut self, obj: NonNull<ObjRef>, rights: Rights) -> Result<Handle, i32> {
        let slot = self.alloc_slot_for_insert()?;
        let gen = self.take_gen(slot)?;
        // SAFETY: 移交的活对象，只读判类型维护 channel_count。
        if unsafe { matches!((*obj.as_ptr()).obj, KernelObj::Channel(_)) } {
            self.channel_count += 1;
        }
        self.slots[slot] = SlotState::Used { gen, obj, rights };
        Ok(encode(slot as u32, gen))
    }

    /// **清空整表**（Plan B v0.5：进程退出钩子 drain 死亡进程的表）。逐槽走
    /// [`Self::close`] 的释放语义（引用 -1、归零 drop Box、槽代号 +1），但
    /// **不做销毁性拒检**——close 的 -EBUSY 拒面保护的是**活进程**的映射
    /// 一致性；表主已死，映射清账由 `Vmar::Drop` 兜底（帧归还刀件 A：残留
    /// Region 的 clear_leaves + untrack——mapcnt 归零后 VMO 可还帧）。
    ///
    /// **双相序（帧归还刀件 B）**：phase-1 先落全部 Vmar → phase-2 落其余
    /// 对象。为什么必须分相：`Vmar::Drop` 清账要解引用 `Region.vmo`（untrack
    /// 回调）——**要求表内 VMO 仍活**；`Vmo::Drop` 还帧要求 mapcnt==0——
    /// **要求 Vmar 已清账**。单相遍历槽序不定（VMO 槽可能先于 Vmar 槽），
    /// 双相强制「Vmar 全落 → VMO 才落」的因果序。
    ///
    /// **槽状态机（先审后写）**：phase-1 对 Vmar 槽递减 refs，归零即
    /// `Box::from_raw` drop；**槽同步置 Free**——from_raw 已消费 Box 所有权
    /// ，槽若仍持 Used 态指针，phase-2/后续遍历再 from_raw 同一指针 = 双
    /// drop 堆腐化（前次实施 boot 崩二级候选①「drain 双相双放」即此形）
    /// 。每槽处理点单出口统一置 Free，无中间态。
    ///
    /// phase-1 的 Vmar 递减后仍 ≥1（被 Process 钉住或跨表持有）= 不 drop
    /// 不清账（对象活、属主另有其人——保守：flush 侧由
    /// `drain_pinned_process` 的 vmar 钉预放保证表内 root Vmar 恒可归零，
    /// 见 process.rs；跨表持有者〔channel 迁移〕的映射无恙）。
    ///
    /// **映射中 VMO 的令牌去向（孤儿表移交）**：`Region.vmo` 裸指针有效性
    /// 依托「close 拒 -EBUSY 保对象存活」（vmar.rs Region 注释）——phase-2 对
    /// refs 将归零且仍被映射 **或 demand 登记中** 的 VMO 不递减，把本槽持有
    /// 的那一枚引用令牌移交孤儿表（[`orphan_put`]；表满回落到旧的泄漏处置
    /// 并计数）：对象保活，迟到或跨表的 `Vmar::Drop` 清账解引用仍安全；其
    /// `untrack` 做完后 [`orphan_rescan`] 判得「无 Region 指着它」即 release
    /// （`Vmo::Drop` 还帧）。旧处置是令牌随死表滞留、帧永不还（跨表长持
    /// root Vmar 句柄的形态每次进程退出都触发）。判据两分量并集 = 「有
    /// Region 指着它」，精确。
    ///
    /// **调用契约：KL 窗 + IRQ 屏蔽**（退出尾段 / flush / 溢出同步回退三路
    /// 同构；ktest 的 sched::init 前直调是单核屏蔽窗）——对象释放窗口内不可
    /// 被切走，孤儿表入队与收尾重扫的互斥全靠 KL。
    pub fn drain(&mut self) {
        // phase-1：先落全部 Vmar（mapcnt 归零）。槽审（类型判别）→ refs
        // 递减 → 归零 from_raw drop → 槽置 Free（防双 drop，见方法注）。
        for slot in self.slots.iter_mut() {
            if let SlotState::Used { gen, obj, .. } = *slot {
                // SAFETY: 指针在表；只读类型判别零解引用深度（match 对
                // KernelObj 判 tag）。
                let is_vmar =
                    unsafe { matches!((*obj.as_ptr()).obj, KernelObj::Vmar(_)) };
                if is_vmar {
                    // SAFETY: 指针在表、refs ≥ 1；原子 dec_ref。
                    let refs = unsafe { (*obj.as_ptr()).dec_ref() };
                    if refs == 0 {
                        // SAFETY: 引用归零、无别名——归还 Box（Vmar::Drop 清账）。
                        unsafe { drop(Box::from_raw(obj.as_ptr())) };
                    }
                    *slot = SlotState::Free { next_gen: gen + 1 };
                }
            }
        }
        // phase-2：其余对象真正递减 + 触发 Vmo::Drop 还帧。
        for slot in self.slots.iter_mut() {
            if let SlotState::Used { gen, obj, .. } = *slot {
                // SAFETY: 指针在表；只读原子探测。
                let orphan = unsafe {
                    let r = &*obj.as_ptr();
                    r.refcount() == 1
                        && match &r.obj {
                            KernelObj::Vmo(v) => v.demand_mapped() || v.any_mapped(),
                            _ => false,
                        }
                };
                if orphan {
                    unsafe { orphan_put(obj) };
                } else {
                    // SAFETY: 指针在表、refs ≥ 1；原子 dec_ref。
                    let refs = unsafe { (*obj.as_ptr()).dec_ref() };
                    if refs == 0 {
                        unsafe { drop(Box::from_raw(obj.as_ptr())) };
                    } else if refs == 1 {
                        unsafe { crate::channel::note_refs_released(obj, refs) };
                    }
                }
                *slot = SlotState::Free { next_gen: gen + 1 };
            }
        }
        self.channel_count = 0;
        // 收尾重扫（孤儿表的三个重扫点之一，纵深防御）：按构造本扫应恒
        // 空——本表 phase-2 新入表的孤儿此刻仍被某个活 Vmar 的 Region 指着，
        // 而一切 untrack 点（`Vmar::Drop`、`Vmar::unmap`）各自紧跟一次重扫。
        // 留此扫是为了「重扫点漏接」时延迟一拍自愈，而非主路径；本扫不得
        // 早放（仍被映射的孤儿必须原位留待其 Vmar 清账）——ktest OR1 的
        // 「子表 drain 后帧未还、孤儿表在册 1」断言钉住这一侧。生产语境 KL
        // 在身直入。
        orphan_rescan();
    }

    /// 查表取对象（syscall 门控入口：查表 → 类型 → 权限，能力模型 §7）。
    /// `need` = 本次操作要求的权利位（0 = 不要求）。
    pub fn get(
        &self,
        h: Handle,
        ty: ObjType,
        need: Rights,
    ) -> Result<(&KernelObj, Rights), i32> {
        let (obj, rights) = self.get_raw(h, ty, need)?;
        // SAFETY: 槽在表、gen 匹配 → 指针有效；`&self` 下只读借用。
        Ok((&unsafe { &*obj.as_ptr() }.obj, rights))
    }

    /// 1.1/S3-b：本表在册 pager 义务数——`Used` 槽持 demand VMO 且带
    /// `RIGHT_SET_POLICY` 的计数（0x21 门权与 demand 属性合取 = 真 pager 面）。
    /// `process_suspend` 消费（D6：冻 pager = 缺页者卡到看门狗到时被杀）。扫描派生而非
    /// sidecar 计数：close/take/drain/handle 迁移天然随表走，无漏减/UAF。
    pub fn pager_load(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| match s {
                SlotState::Used { obj, rights, .. } => {
                    *rights & RIGHT_SET_POLICY != 0
                        && unsafe {
                            (*obj.as_ptr()).obj.as_vmo().map_or(false, |v| v.is_demand())
                        }
                }
                SlotState::Free { .. } => false,
            })
            .count()
    }

    /// 本表是否持有 `obj`（ObjRef 指针相等）且 rights 含 `any` 中**任一位**
    /// （4-3b PI 图推导：受捐者 = 持有 channel peer 端点且带解锁 right 的阻塞
    /// 任务——等 WRITABLE 找带 RECV 者、等 READABLE 找带 SEND 者，任一解锁
    /// 动作可用即构成捐赠边）。遍历全部槽，v1 表个位数槽——O(槽) 可忽略；
    /// 多键同表（PI 建相趟的全部捐赠者）用 [`Self::holder_hits`] 一遍扫算齐。
    pub fn holder_has(&self, obj: NonNull<ObjRef>, any: Rights) -> bool {
        if any == 0 || self.slots.is_empty() {
            return false;
        }
        self.slots.iter().any(|s| match s {
            SlotState::Used { obj: o, rights, .. } => o == &obj && rights & any != 0,
            SlotState::Free { .. } => false,
        })
    }

    /// 本表对 `keys` 各键的持有判定一遍扫算齐：返回位掩码——第 i 位 = 本表
    /// 持有 `keys[i].0`（ObjRef 地址）且 rights 含 `keys[i].1` 中任一位，逐键
    /// 语义同 [`Self::holder_has`]（需求位为零的键恒不中）。判定单源
    /// `berry_piface::holder_hits_scan`；键数上限 64（位图容量，超限返回 0
    /// ——PI 建相趟的捐赠者帽同值，超帽整趟回退原路径）。
    pub fn holder_hits(&self, keys: &[(usize, Rights)]) -> u64 {
        berry_piface::holder_hits_scan(
            self.slots.iter().filter_map(|s| match s {
                SlotState::Used { obj: o, rights, .. } => Some((o.as_ptr() as usize, *rights)),
                SlotState::Free { .. } => None,
            }),
            keys,
        )
    }

    /// AM-1.5 wake-pending 冻结面：枚举本表全部 Channel 端点打「属主冻结」
    /// 标（`ChannelEnd.frozen_owner` = `owner` + retain——配平在
    /// [`Self::thaw_channel_ends`] / 端点 Drop 防御面）。**幂等**：已标端点
    /// 不动——同表 duplicate 别名（多槽共对象）不重复 retain。调用点 =
    /// `process_suspend` 首枚 token 冻结生效后（首层才标，嵌套层不重复）；
    /// 冻进程任务全冻 ⇒ 本表此后不可变 ⇒ 标集到 thaw 恒稳定。send 命中
    /// 冻端点 → 属主 wake-pending + token 持有者通知（`sys_channel_send` 尾）。
    pub fn freeze_channel_ends(&mut self, owner: NonNull<ObjRef>) {
        for slot in self.slots.iter_mut() {
            if let SlotState::Used { obj, .. } = *slot {
                // SAFETY: Used 槽持引用（对象活）；单核 SVC 串行（调用点
                // IRQ 屏蔽）；mark 幂等（同对象多槽别名不重复 retain）。
                unsafe {
                    if let Some(end) = (*obj.as_ptr()).obj.as_channel_mut() {
                        end.mark_frozen(owner);
                    }
                }
            }
        }
    }

    /// AM-1.5 wake-pending 清面（thaw 侧）：清全部由 `owner` 打的端点冻标
    ///（release 与 [`Self::freeze_channel_ends`] 的 retain 配平——mark 幂等 ⇒
    /// 同表 duplicate 别名只有首槽见 Some，恰一次配对）。调用点 =
    /// `SuspendTok::drop` **全解冻**（freeze_depth 归零）+ `process_suspend`
    /// 插表失败回滚（首层撤冻同点）。枚举期间属主 ObjRef 恒活：调用方
    ///（token Drop / 回滚序）此刻仍持 ≥1 引用——本面内的 release 只是退还
    /// mark 时的份额，归零销毁不可能发生在枚举中途。
    pub fn thaw_channel_ends(&mut self, owner: NonNull<ObjRef>) {
        for slot in self.slots.iter_mut() {
            if let SlotState::Used { obj, .. } = *slot {
                // SAFETY: 同 freeze_channel_ends（在表活对象 + 单核串行）；
                // clear 的 release 配平与属主存活论证见函数注释。
                unsafe {
                    if let Some(end) = (*obj.as_ptr()).obj.as_channel_mut() {
                        end.clear_frozen(owner);
                    }
                }
            }
        }
    }

    /// 在用（Used 态）槽计数（B-0 churn 金丝雀：全关光后必须归零——确定性
    /// 严格断言的判据，非热路径）。
    pub fn used_count(&self) -> usize {
        self.slots
            .iter()
            .filter(|s| matches!(s, SlotState::Used { .. }))
            .count()
    }

    /// [`Self::drain_release_count`] 的定夺帽：须全表扫描才能定夺的槽数上限，
    /// 超过即回「未知」。取 16——常驻面的死进程自表里这类槽是个位数，而 16
    /// 乘表满 65536 槽约一百万次槽访问，是 IRQ 屏蔽加 KL 窗内可接受的上限。
    pub const DRAIN_RELEASE_SCAN_CAP: usize = 16;

    /// 数本表 [`Self::drain`] 会放掉的、指向 `proc` 的引用枚数（只读遍历）。
    /// 消费点 = `process::ht_drain_assist_below` 的可放行判据「排了会归零」：
    /// Process 现有引用数等于队列钉那一枚加本数。本数是 drain 会放的引用
    /// 的下界：三类来源逐条对应 drain phase-2 的一个释放点——
    /// - Process 槽且对象即 `proc`：每槽 phase-2 递减一枚；
    /// - Thread 槽且其属主为 `proc`：drain 把该 Thread 对象在本表的槽逐一
    ///   递减，归零即 `Thread::drop` 放属主钉——故仅当该 Thread 的现有引用
    ///   数等于它在表内的槽数（别处没留句柄）才计一枚，每个 Thread 对象只
    ///   计一次；
    /// - Channel 槽：端点的冻结属主标（`ChannelEnd::frozen_owner`，打标时
    ///   retain）随端点销毁才放。仅当端点会被本次 drain 销毁才计——未配对
    ///   端点递减到零；配对端点递减到只剩互钉（`note_refs_released` 的终局
    ///   探针）且对端此后也只剩互钉（全终局拆环双销毁），此时对端的冻结
    ///   属主标若是 `proc` 同计。每个端点对象只计一次。
    /// 不计的三类（保守少计，后果只是该条目被判不可放行而留在队列里，由
    /// 后台大拍 flush 收口——drain 自身是线性的）：全终局排空消息队列时放
    /// 掉的令牌（消息里若压着指向 `proc` 的句柄，它随端点销毁才放）；本表
    /// 里的 `SuspendTok` 槽——drain phase-2 放掉令牌，令牌析构释放其目标
    /// （`proc` 的 Thread，或经迁移进来的 `proc` 自身），目标归零再经
    /// `Thread` 析构放属主钉，这一类既不数也不在上面三类里；以及下面的
    /// 定夺面超过 [`Self::DRAIN_RELEASE_SCAN_CAP`] 时的全部。
    ///
    /// 工作量上限：本函数跑在 IRQ 屏蔽加 KL 窗内（调用契约），而 Thread 槽
    /// 的「引用数等于表内槽数」与 Channel 槽的「端点会被本次 drain 销毁」
    /// 都要全表扫描才能定夺，Thread 句柄数又没有每进程帽（未启动线程只受
    /// 表满封顶）。故先做一遍线性预扫：Process 槽与引用数为 1 的 Thread 槽
    /// （本表这一槽就是它的全部引用，无须查重数）当场计数；其余须全表扫描
    /// 才能定夺的槽（引用数不为 1 的 Thread 槽与 Channel 槽）超过
    /// [`Self::DRAIN_RELEASE_SCAN_CAP`] 个即返回 `usize::MAX`——含义是
    /// 「未知」，调用方按不可放行处置，长扫描让给后台 flush。最坏工作量
    /// 因此是帽乘表长。
    ///
    /// 调用契约：KL 窗 + IRQ 屏蔽（`refs` 非原子，与 drain 同窗读）。
    pub fn drain_release_count(&self, proc: NonNull<ObjRef>) -> usize {
        let mut n = 0usize;
        let mut scan = 0usize;
        for s in self.slots.iter() {
            let SlotState::Used { obj, .. } = s else { continue };
            if *obj == proc {
                n += 1;
                continue;
            }
            // SAFETY: Used 槽持引用（对象活）；只读；调用契约 KL 窗 + IRQ 屏蔽。
            let r = unsafe { &*obj.as_ptr() };
            match &r.obj {
                KernelObj::Thread(t) if t.owner() == proc => {
                    if r.refcount() == 1 {
                        n += 1; // 本表的这一槽就是它的全部引用（槽数不超过引用数）
                    } else {
                        scan += 1;
                    }
                }
                KernelObj::Channel(_) => scan += 1,
                _ => {}
            }
        }
        if scan > Self::DRAIN_RELEASE_SCAN_CAP {
            return usize::MAX;
        }
        // 本表 Used 槽里指向 `o` 的槽数。
        let multiplicity = |o: NonNull<ObjRef>| {
            self.slots
                .iter()
                .filter(|s| matches!(s, SlotState::Used { obj, .. } if *obj == o))
                .count()
        };
        // `o` 在表内的首个 Used 槽是否就是第 `i` 槽（每个对象只计一次）。
        let first_at = |o: NonNull<ObjRef>, i: usize| {
            !self.slots[..i]
                .iter()
                .any(|s| matches!(s, SlotState::Used { obj, .. } if *obj == o))
        };
        for (i, s) in self.slots.iter().enumerate() {
            let SlotState::Used { obj, .. } = s else { continue };
            let o = *obj;
            if o == proc {
                continue; // 预扫已计
            }
            // SAFETY: Used 槽持引用（对象活）；只读；调用契约 KL 窗 + IRQ 屏蔽。
            let r = unsafe { &*o.as_ptr() };
            match &r.obj {
                KernelObj::Thread(t) if t.owner() == proc && r.refcount() != 1 => {
                    let m = multiplicity(o);
                    if first_at(o, i) && r.refcount() == m {
                        n += 1;
                    }
                }
                KernelObj::Channel(c) => {
                    if !first_at(o, i) {
                        continue;
                    }
                    let m = multiplicity(o);
                    // 端点销毁判据：未配对——本表递减到零；配对——递减到只剩
                    // 互钉、且对端在本次 drain 后也只剩互钉（对端在本表 =
                    // 引用数减其槽数为 1；不在本表 = 此刻就是 1）。两端各
                    // 自的终局探针谁后到谁触发，与槽序无关。
                    let destroyed = match c.peer() {
                        None => r.refcount() == m,
                        Some(peer) => {
                            // SAFETY: peer 由互钉保活（本端未销毁、钉未放）；只读。
                            let pr = unsafe { &*peer.as_ptr() };
                            r.refcount() == m + 1
                                && pr.refcount().checked_sub(multiplicity(peer)) == Some(1)
                        }
                    };
                    if !destroyed {
                        continue;
                    }
                    if c.frozen_owner() == Some(proc) {
                        n += 1;
                    }
                    // 对端不在本表时，它的销毁只由本端的终局触发——它的冻结
                    // 属主标在此计；对端在本表则由它自己的首个槽计（同一对
                    // 端点同生同亡，两端各计自己一次）。
                    if let Some(peer) = c.peer() {
                        if multiplicity(peer) == 0 {
                            // SAFETY: 同上（全终局双销毁，对端与本端同亡）。
                            let pr = unsafe { &*peer.as_ptr() };
                            if pr.obj.as_channel().is_some_and(|pe| pe.frozen_owner() == Some(proc)) {
                                n += 1;
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        n
    }

    /// **完整性走查**（S-5 相 7 HT 风暴终账 + 任意静默点可用）：全表扫描验证
    /// 结构不变量，违规返 `Err`（定位描述）——**零分配、panic-free**：调用方
    /// 打专用 FAIL 行（`with_print_lock` 整段包络）+ 受控停机，**不裸 panic**
    /// （SMP 下 panic handler 无锁打印 + halt 本核，对核仍在跑 = 撕行风险）。
    ///
    /// 不变量（违反即表已腐败——并发竞态的真病灶面）：
    /// 1. 槽 0 恒 `Free`（handle 0 = `BERRY_HANDLE_INVALID` 保留位）；
    /// 2. `Free.next_gen ≥ 1`（出生即 1，close/take/drain 只增不减；0 = 写坏。
    ///    `> GEN_MASK` 合法——gen 耗尽槽由 [`Self::alloc_slot`] 跳过驻留）；
    /// 3. `Used.gen ∈ [1, GEN_MASK]`（[`Self::take_gen`] 只发行此域值）；
    /// 4. `Used` 槽指向的 `ObjRef.refs ≥ 1`（0 = 引用归零对象已释放但槽仍
    ///    Used = UAF——并发 close/drain 竞态在此暴露）。
    ///
    /// 调用契约：与表的其他访问同序——syscall 表类临界窗内，或 IRQ 屏蔽静默
    /// 点（风暴前基线 / fleet join 后终账）。返回 `Ok(在用槽数)` 供调用方
    /// 对账（走查计数独立累计，不复用 [`Self::used_count`] 的遍历）。
    pub fn integrity_check(&self) -> Result<usize, &'static str> {
        // 零分配出生态：无槽可查（槽 0 尚未惰性铺出）。
        let Some(first) = self.slots.first() else {
            return Ok(0);
        };
        if !matches!(first, SlotState::Free { .. }) {
            return Err("HT integrity: slot 0 not Free");
        }
        let mut used = 0usize;
        for s in &self.slots {
            match s {
                SlotState::Free { next_gen } => {
                    if *next_gen == 0 {
                        return Err("HT integrity: Free next_gen=0");
                    }
                }
                SlotState::Used { gen, obj, .. } => {
                    if !gen_in_issue_domain(*gen) {
                        return Err("HT integrity: Used gen out of range");
                    }
                    // SAFETY: 槽在表且 gen 在发行域内 → 按表不变量指针有效；
                    // 本走查职责恰是探测不变量破缺（refs==0 即 UAF 信号），
                    // 读面止于诊断取值（usize），无派生解引用。
                    if unsafe { (*obj.as_ptr()).refcount() } == 0 {
                        return Err("HT integrity: Used refs=0 (UAF)");
                    }
                    used += 1;
                }
            }
        }
        Ok(used)
    }

    /// [`Self::get`] 的裸指针底层：查表 → 类型 → 权限后返回对象引用指针 + 权利。
    /// **可变访问的正规入口**（syscall 写路径 `as_*_mut`）与**双对象同借**
    /// （`vmar_map` 的 vmar + vmo）用——两个 `get_raw` 指针类型门控互异 ⇒ 必指
    /// 不同对象 ⇒ `&mut` 无别名（同 handle 值不可能既是 Vmar 又是 Vmo；
    /// duplicate 不跨类型）。
    pub fn get_raw(
        &self,
        h: Handle,
        ty: ObjType,
        need: Rights,
    ) -> Result<(NonNull<ObjRef>, Rights), i32> {
        let (obj, rights) = self.lookup(h)?;
        // SAFETY: 槽在表、gen 匹配 → 指针有效；类型/权限只读探测。
        let r = unsafe { &*obj.as_ptr() };
        if r.obj.obj_type() != ty {
            return Err(ERR_BAD_HANDLE); // 类型不符按坏 handle（ABI §8.2 注）
        }
        if need != 0 && rights & need != need {
            return Err(ERR_ACCESS_DENIED);
        }
        Ok((obj, rights))
    }

    /// **类型无关权利探针**（P3-1 `handle_duplicate` 执法面）：查表 + 代号
    /// 校验后返回该 handle 的权利全集。不验类型、不验 need 位——
    /// `handle_duplicate` 对一切对象类型开放，`get_raw` 的具体 `ObjType`
    /// 门在此不适配；need 位判定归调用方（syscall 入口查
    /// [`RIGHT_DUPLICATE`]）。执法边界 = syscall 面（不受信面）：内核内部
    /// 直调 [`Self::duplicate`]（boot 插表 / ktest 表 API）是授能语境，
    /// 不经此门。
    pub fn rights_of(&self, h: Handle) -> Result<Rights, i32> {
        Ok(self.lookup(h)?.1)
    }

    /// **wait 面取对象**（W3-Q91——`wait_get` 五类型链折叠为单查）：查表 +
    /// 代号校验出对象槽，一次 `obj_type()` 判 waitable（词表单源
    /// `berry_hdlface::probe::waitable`，host 钉板）。词表外类型 →
    /// [`ERR_BAD_HANDLE`]（与旧五链「全拒回首个（Event 的）错误」语义逐位
    /// 一致——need=0 下旧链的拒源只有 -EBADF 一种，类型不符即该码）。
    /// 旧形态每枚 2-5 次完整查表（每个类型一次 lookup + ObjRef 解引用 +
    /// 类型比对），本面 1 次（02 号 IPC 审计机会四）。
    pub fn get_waitable(&self, h: Handle) -> Result<NonNull<ObjRef>, i32> {
        let (obj, _) = self.lookup(h)?;
        // SAFETY: 槽在表、gen 匹配 → 指针有效；类型只读探测。
        let r = unsafe { &*obj.as_ptr() };
        if !berry_hdlface::probe::waitable(r.obj.obj_type() as u8) {
            return Err(ERR_BAD_HANDLE); // 词表外 = 类型不符按坏 handle（ABI §8.2 注）
        }
        Ok(obj)
    }

    /// 查表（gen 校验）：槽空 / 越界 / 代号不符 / **预留位非零** →
    /// [`ERR_BAD_HANDLE`]。
    fn lookup(&self, h: Handle) -> Result<(NonNull<ObjRef>, Rights), i32> {
        if has_reserved_bits(h) {
            return Err(ERR_BAD_HANDLE); // 预留位非零 = 非法值（v1 从不发行）
        }
        let slot = decode_slot(h) as usize;
        match self.slots.get(slot) {
            Some(SlotState::Used { gen, obj, rights }) if *gen == decode_gen(h) => {
                Ok((*obj, *rights))
            }
            _ => Err(ERR_BAD_HANDLE),
        }
    }

    /// 探活（3-4b `channel_send` 预检）：handle 在表且代号匹配即活——不验类型/
    /// 权限（随行迁移的是对象令牌本身，资格随槽走）。供「先验全部、后 take」
    /// 的原子序：任一预检失败时调用者表零变化。
    pub fn alive(&self, h: Handle) -> bool {
        self.lookup(h).is_ok()
    }

    /// 1.1/S5.12：按类型计数在册活 handle（token 上限执法面）。
    /// O(n) 只扫 Used 槽——64 槽小表，SVC 路径可接受。
    pub fn count_type(&self, ty: ObjType) -> usize {
        let mut n = 0;
        for slot in &self.slots {
            if let SlotState::Used { obj, .. } = slot {
                // SAFETY: Used 槽持有引用，obj_type 只读。
                if unsafe { (*obj.as_ptr()).obj.obj_type() == ty } {
                    n += 1;
                }
            }
        }
        n
    }

    /// UserDebug-only metadata walk used by the runtime-isolation evidence
    /// gift.  The caller supplies an opaque object reference already resolved
    /// in its own table; this routine compares object identity without exposing
    /// kernel addresses or physical memory.  The bounded output is deliberately
    /// add-only and contains only slot/type/rights plus the match bit.
    pub fn debug_dump(&self, reference: Option<NonNull<ObjRef>>, out: &mut berry_telface::HandleDumpV1) {
        *out = berry_telface::HandleDumpV1::ZERO;
        let mut count = 0usize;
        let mut total = 0usize;
        for (slot, state) in self.slots.iter().enumerate() {
            let SlotState::Used { obj, rights, .. } = state else { continue };
            total = total.saturating_add(1);
            let is_match = reference.is_some_and(|r| r == *obj);
            if is_match {
                out.contains_reference = 1;
            }
            if count >= berry_telface::HANDLE_DUMP_MAX {
                continue;
            }
            // SAFETY: a Used slot holds a live ObjRef reference.
            let obj_type = unsafe { (*obj.as_ptr()).obj.obj_type() as u32 };
            out.entries[count] = berry_telface::HandleDumpEntryV1 {
                slot: slot as u32,
                obj_type,
                rights: *rights,
                matches_reference: u32::from(is_match),
            };
            count += 1;
        }
        out.count = count as u32;
        out.total = total as u32;
    }

    /// CP-14 `ProcessStatsV1::mem_bytes` 聚合面：本表在册 VMO 的
    /// **去重后已提交字节和**（`Vmo::committed_bytes`——MMIO 窗口恒全量
    /// 已提交；匿名/连续账按 `slot_pfn != 0` 计）。
    ///
    /// - **去重语义**：duplicate/别名槽共享同一 `ObjRef` 裸指针——按指针
    ///   地址去重（同一 VMO 多柄只计一次）；
    /// - **O(表 + 去重回扫)**：`MAX_VMO_PER_PROC = 256` 帽内小表，SVC
    ///   路径可接受；去重缓冲 = 栈上 256×usize（2KiB）；
    /// - **只读面**：不取锁不写账（调用点在 `process_stats` 的
    ///   `SVC_CLASS_SQ_RQ_TABLE` 窗内——表门控已由 `caller_table` 持有）。
    pub fn vmo_committed_bytes(&self) -> u64 {
        let mut seen: [usize; crate::process::MAX_VMO_PER_PROC] =
            [0; crate::process::MAX_VMO_PER_PROC];
        let mut n = 0usize;
        let mut total: u64 = 0;
        for slot in &self.slots {
            let SlotState::Used { obj, .. } = slot else { continue };
            // SAFETY: Used 槽持引用；obj_type/as_vmo 只读探测（同 count_type）。
            let r = unsafe { &*obj.as_ptr() };
            let Some(v) = r.obj.as_vmo() else { continue };
            let key = obj.as_ptr() as usize;
            if seen[..n].contains(&key) {
                continue; // 别名槽：同一 ObjRef 去重
            }
            seen[n] = key;
            n += 1;
            total = total.saturating_add(v.committed_bytes() as u64);
        }
        total
    }

    /// 同 [`Self::lookup`]，另带 (槽位下标, gen)（close/replace 改槽用）。
    fn lookup_at(
        &self,
        h: Handle,
    ) -> Result<(usize, u32, NonNull<ObjRef>, Rights), i32> {
        if has_reserved_bits(h) {
            return Err(ERR_BAD_HANDLE); // 预留位非零 = 非法值（v1 从不发行）
        }
        let slot = decode_slot(h) as usize;
        match self.slots.get(slot) {
            Some(SlotState::Used { gen, obj, rights }) if *gen == decode_gen(h) => {
                Ok((slot, *gen, *obj, *rights))
            }
            _ => Err(ERR_BAD_HANDLE),
        }
    }

    /// 取最低可用空槽下标（槽 0 永久保留给 `BERRY_HANDLE_INVALID`，从 1 起找；
    /// **跳过代号耗尽的槽**——`next_gen > GEN_MASK` 的空槽过不了 `take_gen`，
    /// 选中即白堵一个插入位，3b3 审查 H3；无可用槽且未满则尾插）。
    fn alloc_slot(&mut self) -> Result<usize, i32> {
        // 惰性铺保留槽 0（表出生零分配——首插才落 0 号 Free 槽，3b3 H2）。
        if self.slots.is_empty() {
            self.slots.try_reserve(1).map_err(|_| ERR_NO_MEMORY)?;
            self.slots.push(SlotState::Free { next_gen: 1 }); // 槽 0 恒空 = INVALID
        }
        if let Some(off) = self
            .slots
            .iter()
            .skip(1)
            .position(|s| matches!(s, SlotState::Free { next_gen } if *next_gen <= GEN_MASK))
        {
            return Ok(off + 1);
        }
        if !slot_index_valid(self.slots.len()) {
            return Err(ERR_NO_MEMORY); // 表满（65536 槽）
        }
        // 尾插前预留（3b3 H2 try 化：push 增长的 OOM 曾是 abort 点）。
        self.slots.try_reserve(1).map_err(|_| ERR_NO_MEMORY)?;
        self.slots.push(SlotState::Free { next_gen: 1 });
        Ok(self.slots.len() - 1)
    }

    /// 入表取目的地槽（[`Self::insert_ref`] / [`Self::replace`] 共用的可失败步）：
    /// ktest 故障注入位紧贴真 [`Self::alloc_slot`] 之前、与之同位——注入命中即
    /// 「这一次取槽失败」，与表满 / 堆耗尽同码，调用方走同一条回滚路。
    fn alloc_slot_for_insert(&mut self) -> Result<usize, i32> {
        if kt_insert_ref_fail_tick() {
            return Err(ERR_NO_MEMORY);
        }
        self.alloc_slot()
    }

    /// 空槽取出 `next_gen` 作本槽代号。gen 耗尽（> [`GEN_MASK`]）拒绝——
    /// 防回卷复活旧 handle（14 位 ≈ 1.6 万次重用；EL0 循环 create/close 可打满
    /// 单槽，耗尽槽由 [`Self::alloc_slot`] 跳过、不再堵插入——3b3 审查 H3）。
    fn take_gen(&mut self, slot: usize) -> Result<u32, i32> {
        match self.slots[slot] {
            SlotState::Free { next_gen } => {
                debug_assert!(next_gen >= 1);
                if !gen_in_issue_domain(next_gen) {
                    return Err(ERR_NO_MEMORY);
                }
                Ok(next_gen)
            }
            SlotState::Used { .. } => unreachable!("take_gen on used slot"),
        }
    }
}
