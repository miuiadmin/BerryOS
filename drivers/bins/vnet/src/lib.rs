//! vnet lib —— netd 私有应答通道的服务端纯逻辑面：端点表、等待集、属主
//! 判定与常驻收循环核。
//!
//! 实施依据是计划 `.agents/plans/2026-11-24-netd私有应答通道.md` 的「端点
//! 模型与属主规则」「收循环与等待模型」两节及其不变量 I1、I2、I4、I10。
//! 计划落地前经裁决修订三处，以本文件为准，依据写在对应不变量处：等待
//! 集里属主项前置于来料端项（不变量 2）；未入集的属主由到点巡检兜底，
//! 不做 2 秒轮询（不变量 4）；回收延迟上界等于当前节拍（不变量 4，等
//! 待相内）。
//!
//! 双面 crate（gui-inputd 先例）：本 lib 零 I/O、零分配、零 unsafe，数据
//! 面零 panic——系统调用全部经 [`Port`] 缝。bin 面（main.rs）实现
//! [`Port`] 接 berry_sys 与设备泵；tcp.rs 仍只属 guest 面，只存取属主值。
//! 它的 RTO 挂臂取端与对账是这里的两个纯函数（[`arm_end`]、
//! [`arm_settled`]）——bin 里测不到的逻辑挪到测得到的地方。
//! 收窗由 [`run`] 持有、经 [`Port::recv`] 与 [`Port::dispatch`] 的入参传
//! 递——实现不拷贝请求、不为分派自持请求缓冲。host 测试用剧本 mock 逐
//! 调用回放，钉死 L 等于 0 时与基线 `serve()` 逐调用相同的 syscall 账
//! （`now()` 走 vDSO 不陷 SVC，按 [`Port`] 调用单列）；L 不少于 1 时每切
//! 一次端点多一次 EAGAIN recv、一次泵与一次 `wait_many`。
//!
//! # 不变量与依据
//!
//! 1. **粘性端点**（[`run`] 的 `cur`，计划 I10）。初值是共享端，只在
//!    `wait_many` 命中登记端点的 READABLE 时改写为该端点。同一客户端背
//!    靠背的请求落在同一端点上，每条恒是「收一条、分派含应答」直答，不
//!    穿插泵与等待——基线单端服务 `serve()` 的请求轮即此账；多端点下若
//!    每轮轮询全部端点，每条请求要多付 L 减 1 次 EAGAIN recv。切换代价
//!    只在「粘性端点已空、别的端点有请求」时付一次：一次 EAGAIN recv、
//!    一次泵、一次 `wait_many`（内核入睡前后重验，就绪即返）。`cur` 恒
//!    属共享端或活端点：它被任何路径回收（属主项命中、到点巡检、分派内
//!    的回收）后，循环头的活性闸（纯表读，不进调用序列）把它复位到共
//!    享端——否则下一次 `recv(cur)` 落在已关的句柄上，必走链断出口。
//! 2. **属主项前置于来料端项**。`sys_object_wait_many` 的重验循环按入
//!    参下标扫、首个命中即 `break`，`*idx` 就是数组下标。属主死亡时它
//!    的来料队列里可能滞留请求（READABLE 置位）：来料端项在前则
//!    `wait_many` 报它，vnet 照常派发（可能 OPEN 出会话）并把应答发进
//!    无人读的队列，滞留请求排空后属主项才浮出——每个死属主至少多派发
//!    一轮。属主项在前则 TERMINATED（`Process::mark_exited` 单调置位）
//!    先命中，回收先于滞留请求的派发。
//!    这条保证只对等待路径成立——[`run`] 以 `wait_many` 当仲裁者的那
//!    一路。循环头的粘性端点快路（不变量 1）不经 `wait_many`：vnet 正停
//!    在端点 e 上背靠背分派时属主中途死亡，e 的队列余量（至多通道队列
//!    深 8 条）会照常分派一次，随后才在回收里连同其会话一并撤销。回收
//!    对一切入口同一序：先排干其来料队列并逐个关闭滞留请求的随行句
//!    柄，再关 `cli`——内核不释放队列内消息携带的句柄令牌。
//! 3. **掩码不含 WRITABLE**。`wait_many` 的睡键是 `WAIT_ANY` 哨兵，睡
//!    脸掩码取各请求位的并集；全系统每次唤醒都按「键匹配且请求位与新
//!    置位集相交」判（`wqmatch::matches_wake`）。channel send 唤醒
//!    READABLE，成功的 recv 唤醒 WRITABLE，线程或进程退出唤醒
//!    TERMINATED。集内只放 READABLE 与 TERMINATED，vnet 就只被 send 与退
//!    出摘起；含 WRITABLE 则全系统每次成功 recv 都摘起 vnet 一轮。vnet
//!    自己的有界发送等待（WRITABLE）是另一条带帽的 `wait_one` 路，不经
//!    等待集。
//! 4. **回收延迟**。属主退出在同一次退出系统调用里置 TERMINATED
//!    （`Process::mark_exited`，单调）并同步唤醒等待者。属主项在集内
//!    的端点：vnet 睡在 `wait_many` 里时被摘起、重验命中即回收；vnet 正
//!    在分派或泵内时，下一次进 `wait_many` 的首次重验即命中——这一段由
//!    那次分派自身的帽界定（单线程服务，与基线同性质），不由节拍界
//!    定；等待相内的上界等于当次等待的节拍。属主项不在集内的端点（L
//!    不少于 8 时，排在第 `WAIT_MANY_MAX - 1 - L` 个活端点之后的）
//!    `wait_many` 永不报它，只在等待到点（[`WaitErr::TimedOut`]）时经
//!    [`Port::reap_dead`] 巡检回收：空闲拍 `SVC_IDLE_NS` 10 秒长于 bin
//!    侧的限速间隔，一到点就探，上界等于该次等待的节拍；忙拍
//!    `SVC_TICK_NS` 10 毫秒受限速（至多每 2 秒探一轮——每个节拍都探会让
//!    空闲而带挂起 op 的轮次多出与登记端点数相同的 syscall），两次巡检
//!    之间至多隔限速间隔加一个节拍；请求间隔恒短于节拍的稳态负载下
//!    `wait_many` 不到点、无上界——由 ATTACH 表满、LISTEN 表满、OPEN 在
//!    席三处臂内巡检兜底（bin 侧的强制形，不受限速）。上界不小于节拍，
//!    不承诺 2 秒。
//!
//! # 镜像常量
//!
//! [`WAIT_MANY_MAX`]、[`CHAN_MSG_MAX`]、[`CHAN_HND_MAX`]、
//! [`SIGNAL_READABLE`]、[`SIGNAL_TERMINATED`] 是内核与 berry-sys 的手抄
//! 镜像，本 lib 不依赖它们的家；host 测试对 berry-sys 与 berry-netdproto
//! 的同位值钉一次，bin 侧再以 `const` 断言对拍自己用的常量。收窗恒取满
//! 幅：内核对装不下的消息返 `-EINVAL` 并把它压回队首，窗小则一条带句柄
//! 的 ATTACH 毒化整个端点。

#![cfg_attr(not(test), no_std)]

/// 句柄（`berry_sys::Handle` 同为 u32——此处独立声明，本 lib 零依赖；两
/// 者是同一个类型的别名，bin 侧的实现不必转换）。
pub type Handle = u32;

/// 端点号：[`EP_SHARED`] 是共享匿名端点（legacy 属主），1 到 [`EP_MAX`]
/// 是登记端点，[`EP_NONE`] 是无属主。
pub type EpId = u8;

/// 共享匿名端点：表槽 0 恒 Live，是全部 legacy 客户端（含 svcmgr）的来
/// 料端与应答端。
pub const EP_SHARED: EpId = 0;
/// 无属主：会话属主位的清空值。它不是端点，[`owner_allows`] 对它恒假。
pub const EP_NONE: EpId = 0xFF;
/// 登记端点号上界（1 到 15）。
pub const EP_MAX: u8 = 15;
/// 表槽数（共享端加 [`EP_MAX`] 个登记端点）。
pub const EP_SLOTS: usize = 1 + EP_MAX as usize;
/// 内核 `object_wait_many` 的 n 上限：`kernel/src/syscall.rs` 的
/// `WAIT_MANY_MAX` 是私有常量，这里是它的手抄镜像，两侧字面量各钉。下
/// 方的编译期断言保证登记端点数不超过上限减一——等待集里来料段恒全
/// 入、只有属主段截断，且截断的算术不越界（见 [`WaitSet::build`]）。
pub const WAIT_MANY_MAX: usize = 16;
const _: () = assert!(EP_SLOTS <= WAIT_MANY_MAX);
// [`owner_allows`] 以「src 不超过 EP_MAX」排除 EP_NONE 的前提。
const _: () = assert!(EP_NONE > EP_MAX);
/// 内核单消息内联字节帽（`chanface::CHAN_MSG_MAX` 的手抄镜像）。收窗恒
/// 取满幅，见模块头注。
pub const CHAN_MSG_MAX: usize = 256;
/// 内核单消息随行句柄帽（`chanface::CHAN_HND_MAX` 的手抄镜像）。收窗恒
/// 取满幅，见模块头注。
pub const CHAN_HND_MAX: usize = 8;
/// 通道端点可读（本端队列非空）：`berry_sys::SIGNAL_READABLE` 位值的手
/// 抄镜像。
pub const SIGNAL_READABLE: u64 = 1;
/// Process 已退出（单调位）：`berry_sys::SIGNAL_TERMINATED` 位值的手抄镜
/// 像。
pub const SIGNAL_TERMINATED: u64 = 1 << 2;

/// 端点槽状态。不对外：bin 侧与 [`run`] 都经 [`EpTable::live`]、
/// [`EpTable::live_count`] 问在册与否，不点名本枚举。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum EpState {
    /// 空槽：`cli` 与 `proc` 皆零（计划 I4）。
    Free,
    /// 在册：登记端点的 `cli` 与 `proc` 皆非零；槽 0 恒 Live 而两句柄恒
    /// 零（共享端占位）。
    Live,
}

/// 端点槽项（下标即端点号）。`state` 不对外，理由同 [`EpState`]；两个句
/// 柄对外：`cli` 是 bin 侧收请求的句柄，`proc` 是 [`WaitSet::build`] 的属
/// 主项句柄。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Ep {
    state: EpState,
    /// 来料端：登记时随行送来的私有通道服务端端。请求自它入、应答发它
    /// 上（通道一端一个队列，收发同句柄）。
    pub cli: Handle,
    /// 属主 Process 句柄（TRANSFER-only：可等 TERMINATED、可探退出码、可
    /// 关）。
    pub proc: Handle,
}

/// 空槽的字段零值——「Free 槽两句柄皆零」的唯一定义点，构造与回收共用。
const EP_FREE: Ep = Ep {
    state: EpState::Free,
    cli: 0,
    proc: 0,
};

/// 端点表（下标即端点号）。
///
/// 不变量（计划 I4）：Free 槽两句柄皆零；槽 0 恒 Live 且两句柄恒零——共
/// 享端占位，bin 侧不填，[`WaitSet::build`] 只认登记端点的属主项与来料
/// 端项；登记端点 Live 时两句柄皆非零（[`EpTable::alloc`] 拒零句柄）。
/// 可写面只开给登记端点：对槽 0、空槽与越界 id 的写操作一律无效且不
/// panic。
pub struct EpTable {
    slots: [Ep; EP_SLOTS],
}

impl EpTable {
    /// 空表：槽 0 恒 Live（共享端占位），其余 Free。
    pub const fn new() -> Self {
        let mut t = EpTable { slots: [EP_FREE; EP_SLOTS] };
        t.slots[EP_SHARED as usize].state = EpState::Live;
        t
    }

    /// 登记端点的槽段（段内下标加 1 即端点号）。
    fn registered(&self) -> &[Ep] {
        &self.slots[EP_SHARED as usize + 1..]
    }

    /// 登记端点 `id` 的可变槽引用：槽 0、空槽与越界 id 皆 `None`。
    fn live_mut(&mut self, id: EpId) -> Option<&mut Ep> {
        match self.slots.get_mut(id as usize) {
            Some(ep) if id != EP_SHARED && ep.state == EpState::Live => Some(ep),
            _ => None,
        }
    }

    /// 端点 `id` 是否 Live：槽 0 恒真；越界 id（含 [`EP_NONE`]）恒假。
    pub fn live(&self, id: EpId) -> bool {
        matches!(self.slots.get(id as usize), Some(Ep { state: EpState::Live, .. }))
    }

    /// 登记端点个数 L（1 到 [`EP_MAX`] 里的 Live，不含槽 0）——[`run`] 的
    /// 分路判据：L 等于 0 走基线的 `wait_one` 路。
    pub fn live_count(&self) -> usize {
        self.registered().iter().filter(|ep| ep.state == EpState::Live).count()
    }

    /// 槽项快照；越界 id（含 [`EP_NONE`]）返 `None`。
    pub fn get(&self, id: EpId) -> Option<Ep> {
        self.slots.get(id as usize).copied()
    }

    /// 登记一个端点：取最小编号的空槽，返回其端点号。`cli` 或 `proc` 为 0
    /// 返 `None`——零句柄不入表（内核 wait 面对 0 句柄整体返错，等待集
    /// 的「无零句柄」自表头保证）；表满返 `None`。
    pub fn alloc(&mut self, cli: Handle, proc: Handle) -> Option<EpId> {
        if cli == 0 || proc == 0 {
            return None;
        }
        let i = self.registered().iter().position(|ep| ep.state == EpState::Free)?;
        self.slots[EP_SHARED as usize + 1 + i] = Ep { state: EpState::Live, cli, proc };
        Some(i as EpId + 1)
    }

    /// 回收登记端点 `id`：槽置 Free（两句柄清零），返回被清掉的
    /// `(cli, proc)` 供 bin 侧关闭。槽 0、空槽与越界 id 返 `None`。
    pub fn reclaim(&mut self, id: EpId) -> Option<(Handle, Handle)> {
        let ep = self.live_mut(id)?;
        let pair = (ep.cli, ep.proc);
        *ep = EP_FREE;
        Some(pair)
    }
}

/// 属主判定：来料端点 `src` 能否引用属主为 `owner` 的会话。同端点为真
/// （含同为共享端——legacy 对 legacy 即现状）；其余一律假。[`EP_NONE`]
/// 不是端点：任一方为无属主即假——属主位的清空值不授权任何来料方（失败
/// 关闭）。
pub const fn owner_allows(src: EpId, owner: EpId) -> bool {
    src == owner && src <= EP_MAX
}

// 矩阵的三格关键组合编译期钉：legacy 对 legacy 放行（现状），交叉一律拒。
const _: () = assert!(owner_allows(EP_SHARED, EP_SHARED));
const _: () = assert!(!owner_allows(EP_SHARED, 1));
const _: () = assert!(!owner_allows(1, EP_SHARED));

/// 等待集项的种类：`wait_many` 的命中下标经它映射回端点。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitKind {
    /// 通道端点 READABLE——来料端有请求（共享端，或登记端点的 `cli`）。
    Chan(EpId),
    /// 属主 Process TERMINATED——该登记端点的 `proc` 已退出，须回收。
    Proc(EpId),
}

/// `wait_many` 的入参：句柄与信号位的平行数组加每项的种类，有效长度
/// [`WaitSet::len`] 不超过 [`WAIT_MANY_MAX`]。每轮等待前由
/// [`WaitSet::build`] 重建——端点集随登记与回收变化，数组不跨轮复用。
#[derive(Clone, Copy)]
pub struct WaitSet {
    handles: [Handle; WAIT_MANY_MAX],
    signals: [u64; WAIT_MANY_MAX],
    kinds: [WaitKind; WAIT_MANY_MAX],
    n: usize,
}

impl WaitSet {
    /// 由端点表构建等待集，`shared` 是共享端句柄。顺序恒为「共享端
    /// READABLE、各活端点属主的 TERMINATED、各活端点来料端的 READABLE」，
    /// 后两段各按端点号升序——属主段前置的依据见模块头注不变量 2。来料
    /// 段恒全入：每个登记端点的请求都要能唤醒 vnet，不入集就无人报它
    /// 的 READABLE；集满时让出的是属主段的尾部。于是 `shared` 非零时
    /// n = 1 + L + min(L, WAIT_MANY_MAX - 1 - L)：来料段占 L 项，属主段
    /// 只取前 min(L, WAIT_MANY_MAX - 1 - L) 个活端点（L 取 1 到 15 时 n
    /// 依次为 3、5、7、9、11、13、15、16、16、16、16、16、16、16、16）。
    /// 零句柄不入集（内核 wait 面的硬约束）。L 不少于 8 时未入集的属主
    /// 由 [`Port::reap_dead`] 兜底（不变量 4）。
    pub fn build(t: &EpTable, shared: Handle) -> WaitSet {
        let mut s = WaitSet {
            handles: [0; WAIT_MANY_MAX],
            signals: [0; WAIT_MANY_MAX],
            kinds: [WaitKind::Chan(EP_SHARED); WAIT_MANY_MAX],
            n: 0,
        };
        s.push(shared, SIGNAL_READABLE, WaitKind::Chan(EP_SHARED));
        let l = t.live_count();
        let n_proc = l.min(WAIT_MANY_MAX - 1 - l);
        // 属主段：升序数到第 n_proc 个活端点为止。
        let mut seen = 0;
        for (i, ep) in t.registered().iter().enumerate() {
            if ep.state == EpState::Live {
                if seen < n_proc {
                    s.push(ep.proc, SIGNAL_TERMINATED, WaitKind::Proc(i as EpId + 1));
                }
                seen += 1;
            }
        }
        // 来料段：全部活端点。
        for (i, ep) in t.registered().iter().enumerate() {
            if ep.state == EpState::Live {
                s.push(ep.cli, SIGNAL_READABLE, WaitKind::Chan(i as EpId + 1));
            }
        }
        s
    }

    /// 追加一项；零句柄与集满皆不入。
    fn push(&mut self, h: Handle, sig: u64, kind: WaitKind) {
        if h == 0 || self.n == WAIT_MANY_MAX {
            return;
        }
        self.handles[self.n] = h;
        self.signals[self.n] = sig;
        self.kinds[self.n] = kind;
        self.n += 1;
    }

    /// 有效长度 n。
    pub fn len(&self) -> usize {
        self.n
    }

    /// 句柄数组的有效前缀（`wait_many` 的 handles 入参）。
    pub fn handles(&self) -> &[Handle] {
        &self.handles[..self.n]
    }

    /// 信号位数组的有效前缀（`wait_many` 的 signals 入参）：每项只含
    /// [`SIGNAL_READABLE`]（通道项）或 [`SIGNAL_TERMINATED`]（属主项），
    /// 不含 WRITABLE（模块头注不变量 3）。
    pub fn signals(&self) -> &[u64] {
        &self.signals[..self.n]
    }

    /// 第 `idx` 项的种类。`idx` 须是 `wait_many` 返回的命中下标（小于
    /// [`WaitSet::len`]），越界 panic；[`run`] 在调用前先判界并走链断出口。
    pub fn kind(&self, idx: usize) -> WaitKind {
        self.kinds[idx]
    }
}

/// 序号域「a 不早于 b」（RFC 793 §3.3：b ≤ a < b + 2^31，半窗内循环单调）。
/// 与 berry-tcp 内部的同名函数同式；那边是私有面，这里自持一份。
fn seq_ge(a: u32, b: u32) -> bool {
    a.wrapping_sub(b) < 0x8000_0000
}

/// RTO 挂臂的臂端合取：取更晚的段尾序号（只进不退——重发队头不改尾、
/// 新段扩尾）。`prev` 是现臂的段尾（无臂为 `None`），`end` 是这一次出段
/// 的段尾。
///
/// 挂臂是 berry-tcp「RTO 到期由 vnet 侧定时驱动」的唯一定时器：环不空，
/// 臂就得在。臂端若停在更早那一段的尾上，那一段一被确认臂就清
/// （[`arm_settled`]），环里余下的段没人再为它们重传。
pub fn arm_end(prev: Option<u32>, end: u32) -> u32 {
    match prev {
        Some(a) if seq_ge(a, end) => a,
        _ => end,
    }
}

/// RTO 挂臂对账：`snd_una` 已覆盖臂端，或会话已 Closed（LastAck 的 ACK 不
/// 推进 snd_una，靠 Closed 兜），即清臂。
pub fn arm_settled(closed: bool, snd_una: u32, end: u32) -> bool {
    closed || seq_ge(snd_una, end)
}

/// 自端点收一条的结果。`Again` 是队空（往下走泵与等待）；`Dead` 是其余
/// 一切 recv 错码（链断——vnet 把非 EAGAIN 的 recv 错当链断 trap，只死自
/// 己）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RecvErr {
    Again,
    Dead,
}

/// `wait_many` 的结果。`TimedOut` 是到点（进 [`Port::reap_dead`]）；
/// `Dead` 是句柄坏等其余错码（链断）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WaitErr {
    TimedOut,
    Dead,
}

/// 收循环核的 I/O 缝：bin 侧真实现接 berry_sys 与设备泵，host 测试用剧本
/// mock。各方法在每轮里的位置见 [`run`]。
pub trait Port {
    /// 自端点 `ep` 收一条进 `(msg, hs)`，返回 `(字节数, 句柄数)`。`(msg, hs)`
    /// 是 [`run`] 持有、逐轮复用的收窗——收到的请求原样留在窗里，紧接着
    /// 的 [`Port::dispatch`] 经同两个窗看到它。`t` 只读：实现按 `ep` 查该
    /// 端点的句柄（共享端取实现自持的共享句柄，登记端点取表里的 `cli`），
    /// 零 syscall、零拷贝。[`run`] 只对共享端或表里 Live 的端点调本方法。
    fn recv(
        &mut self,
        t: &EpTable,
        ep: EpId,
        msg: &mut [u8; CHAN_MSG_MAX],
        hs: &mut [Handle; CHAN_HND_MAX],
    ) -> Result<(usize, usize), RecvErr>;

    /// 一步泵（bin 侧即 `tcp::pump_serve`）。
    fn pump(&mut self);

    /// 完成队列 → 应答（按完成项的来源端点路由）；返回是否弹出过完成项
    /// （弃置也算弹出——泵后的快路照走，不以是否发出论）。
    fn drain_done(&mut self) -> bool;

    /// 节拍判定的「忙」位（挂起 op、完成项、定时臂在席）。
    fn busy(&self) -> bool;

    /// 单调钟现值（ns）。
    fn now(&self) -> u64;

    /// 节拍纳秒：busy 真取 SVC_TICK_NS，假取 SVC_IDLE_NS（bin 侧常量）。
    fn tick_ns(&self, busy: bool) -> u64;

    /// L 等于 0 时的等待：wait_one(共享端, READABLE, dl)。
    fn wait_shared(&mut self, dl: u64);

    /// L 不少于 1 时的等待：wait_many(集, dl)，返回命中下标。
    fn wait_many(&mut self, set: &WaitSet, dl: u64) -> Result<usize, WaitErr>;

    /// 分派一条请求；应答（含「挂起不应答」）由 bin 侧在内部完成。
    ///
    /// 请求是 `(msg[..nb], hs[..nh])`——上一步 [`Port::recv`] 收进窗里的
    /// 原样内容（`nb`、`nh` 是它的返回值）；窗里 `nb`、`nh` 之后的字节与
    /// 句柄是上一轮的残值，实现不得读。`ep` 是来料端点，应答发回它
    /// （ATTACH 是唯一例外）。`t` 可写：分派会改表——ATTACH 登记新端
    /// 点；回收置 Free（被分派的端点自己：bin 侧的应答积压旗在席而属主
    /// 已死；臂内巡检探得的其他死属主端点）——此后 [`run`] 的循环头活
    /// 性闸把已回收的粘性端点复位。随行句柄 `hs[..nh]` 的关闭归实现。
    fn dispatch(
        &mut self,
        t: &mut EpTable,
        ep: EpId,
        msg: &[u8; CHAN_MSG_MAX],
        hs: &[Handle; CHAN_HND_MAX],
        nb: usize,
        nh: usize,
    );

    /// 回收端点 `id` 及其会话（bin 侧实现）。实现须把该端点在 `t` 里置
    /// Free——[`run`] 的粘性端点活性闸只看表；且须先排干它的来料队列、逐
    /// 个关闭滞留请求的随行句柄，再关来料端（内核不释放队列内令牌——模
    /// 块头注不变量 2）。
    fn reclaim(&mut self, t: &mut EpTable, id: EpId);

    /// 活性巡检：对每个活端点的 `proc` 做零超时退出码探测，已退即回收
    /// （同上，回收即置表）。[`run`] 只在等待到点时调它（到点形）；实现
    /// 可对到点形限速——间隔不足即返回不探（bin 侧策略，常量在 bin 侧）。
    /// 分派臂内需要的巡检不走本方法，由实现自备不限速的强制形。
    fn reap_dead(&mut self, t: &mut EpTable);

    /// 链断 loud 自陷，只死自己。
    fn trap(&mut self) -> !;
}

/// 常驻收循环核。bin 侧实现 [`Port`] 后调用；不返回。
///
/// 每轮的调用序列（host 测试逐项钉死；L 是表里登记端点的个数）：
///
/// 1. 循环头：[`Port::drain_done`]。返回值不分支——基线同款，完成应答
///    发出后照常收请求。
/// 2. [`Port::recv`] 自粘性端点 `cur`（模块头注不变量 1）收一条进收窗：得
///    消息 → [`Port::dispatch`]（同两个窗）→ 回循环头；队空 → 往下；其余
///    错码 → [`Port::trap`]。
/// 3. [`Port::pump`] 一步；[`Port::drain_done`] 返真 → 回循环头（「RPC
///    即泵化」——完成即答不经等待窗；有界性：通道静默则完成不可再
///    生）。
/// 4. [`Port::busy`] 取位，[`Port::tick_ns`] 取节拍。
/// 5. L 等于 0：[`Port::now`]、[`Port::wait_shared`]（now 加节拍）→ 回循
///    环头。以上与基线 `serve()` 的全闲轮逐调用相同。
/// 6. L 不少于 1：[`WaitSet::build`]（零 syscall）；[`Port::now`]；
///    [`Port::wait_many`]（now 加节拍）：
///    - 命中 [`WaitKind::Chan`]：粘性端点设为该端点，回循环头；
///    - 命中 [`WaitKind::Proc`]：[`Port::reclaim`] 该端点，回循环头（粘性
///      端点若是它，下一轮循环头的活性闸把它复位到共享端）；
///    - [`WaitErr::TimedOut`]：[`Port::reap_dead`]，回循环头；
///    - [`WaitErr::Dead`]，或命中下标越出集长（内核 `*idx` 恒为数组下
///      标，越界是契约面破缺）：[`Port::trap`]。
///
/// `shared` 是共享端的句柄。它为 0 是 boot 预拉链断，bin 侧须先 park（基
/// 线 `serve()` 同款），不进本循环。
pub fn run<P: Port>(p: &mut P, t: &mut EpTable, shared: Handle) -> ! {
    let mut msg = [0u8; CHAN_MSG_MAX];
    let mut hs = [0 as Handle; CHAN_HND_MAX];
    let mut cur = EP_SHARED;
    loop {
        p.drain_done();
        // 粘性端点活性闸：cur 被任何路径回收后复位到共享端（纯表读）。
        if !t.live(cur) {
            cur = EP_SHARED;
        }
        match p.recv(t, cur, &mut msg, &mut hs) {
            Ok((nb, nh)) => {
                p.dispatch(t, cur, &msg, &hs, nb, nh);
                continue;
            }
            Err(RecvErr::Again) => {}
            Err(RecvErr::Dead) => p.trap(),
        }
        p.pump();
        if p.drain_done() {
            continue;
        }
        let busy = p.busy();
        let tick = p.tick_ns(busy);
        if t.live_count() == 0 {
            p.wait_shared(p.now() + tick);
            continue;
        }
        let set = WaitSet::build(t, shared);
        let idx = match p.wait_many(&set, p.now() + tick) {
            Ok(idx) => idx,
            Err(WaitErr::TimedOut) => {
                p.reap_dead(t);
                continue;
            }
            Err(WaitErr::Dead) => p.trap(),
        };
        if idx >= set.len() {
            p.trap();
        }
        match set.kind(idx) {
            WaitKind::Chan(e) => cur = e,
            WaitKind::Proc(e) => p.reclaim(t, e),
        }
    }
}

#[cfg(test)]
mod tests {
    //! host 测试六组：镜像常量对拍、端点表、等待集、属主判定、收循环核
    //! （中间四组即契约清单）、RTO 挂臂。
    //!
    //! 收循环核用剧本 mock（[`MockPort`]）回放：剧本即期望调用序列——每
    //! 一步先核对调用的种类与实参、再回放它写的结果。剧本耗尽后的下一次
    //! 调用以 [`Exhausted`] panic 结束 `run`（`run` 是 `-> !`，这是 host
    //! 侧唯一的出口），[`Port::trap`] 以 [`MockTrap`] panic 代替。两种
    //! panic 都被接住；错序的调用在 mock 里当场 panic（带步号与期望）。

    use crate::{
        arm_end, arm_settled, owner_allows, run, Ep, EpId, EpState, EpTable, Handle, Port,
        RecvErr, WaitErr, WaitKind, WaitSet, CHAN_HND_MAX, CHAN_MSG_MAX, EP_FREE, EP_MAX, EP_NONE,
        EP_SHARED, EP_SLOTS, SIGNAL_READABLE, SIGNAL_TERMINATED, WAIT_MANY_MAX,
    };
    use berry_sys::SIGNAL_WRITABLE;
    use berry_tcp as bt;
    use std::cell::RefCell;
    use std::vec::Vec;

    // —— 夹具 ——

    /// mock 共享端句柄。
    const SHARED: Handle = 7;
    /// 节拍镜像（基线 main.rs 的 SVC_TICK_NS 10 毫秒与 SVC_IDLE_NS 10 秒）。
    const TICK_NS: u64 = 10_000_000;
    const IDLE_NS: u64 = 10_000_000_000;
    const T0: u64 = 1_000_000_000;
    const T1: u64 = T0 + IDLE_NS;
    const T2: u64 = T1 + IDLE_NS;
    /// 分派副作用「登记」写进表的端点句柄。
    const NEW_CLI: Handle = 41;
    const NEW_PROC: Handle = 51;

    /// 端点 `id` 的来料端句柄（与属主句柄取不同百位——集内句柄互异可核）。
    const fn cli_h(id: EpId) -> Handle {
        100 + id as Handle
    }

    /// 端点 `id` 的属主 Process 句柄。
    const fn proc_h(id: EpId) -> Handle {
        200 + id as Handle
    }

    /// 在册槽项的期望值。
    const fn live(cli: Handle, proc: Handle) -> Ep {
        Ep { state: EpState::Live, cli, proc }
    }

    /// 带 L 个登记端点（id 1 到 L）的表。
    fn table_with(l: usize) -> EpTable {
        let mut t = EpTable::new();
        for i in 1..=l {
            assert_eq!(t.alloc(cli_h(i as EpId), proc_h(i as EpId)), Some(i as EpId));
        }
        t
    }

    /// 在册端点号的升序表（逐号问 [`EpTable::live`]——外部只这样枚举）。
    fn live_list(t: &EpTable) -> Vec<EpId> {
        (1..=EP_MAX).filter(|&id| t.live(id)).collect()
    }

    /// `Port` 调用的种类（记录面：按段核调用序列、按种类计数）。
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Kind {
        Drain,
        Recv,
        Dispatch,
        Pump,
        Busy,
        Now,
        WaitShared,
        WaitMany,
        Reclaim,
        ReapDead,
        Trap,
    }

    /// 分派步的副作用——bin 侧分派里会改表的两条路。
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum Effect {
        None,
        /// ATTACH 受理：登记一个新端点。
        Alloc,
        /// bin 侧的应答积压旗在席而属主已死：回收被分派的端点自己。
        ReclaimSelf,
    }

    /// 一步剧本：期望的 `Port` 调用（种类加实参）与它回放的结果。
    #[derive(Clone, Copy, Debug)]
    enum Step {
        /// `drain_done` 返回给定值。
        Drain(bool),
        /// 自给定端点收，回放给定结果（`Ok` 时往收窗填可辨识的字节与句柄
        /// ——紧接着的 `dispatch` 须经自己的入参看到同一份）。
        Recv(EpId, Result<(usize, usize), RecvErr>),
        /// 分派给定端点上的请求，带表副作用（mock 另核分派看到的收窗恰是
        /// 上一步 `recv` 填入的字节与句柄）。
        Dispatch(EpId, Effect),
        Pump,
        /// `busy` 返回给定值。
        Busy(bool),
        /// `now` 返回给定值。
        Now(u64),
        /// `wait_shared` 收到给定 deadline。
        WaitShared(u64),
        /// `wait_many` 收到给定长度与 deadline 的集，回放给定结果。
        WaitMany { len: usize, dl: u64, hit: Result<usize, WaitErr> },
        /// `reclaim` 给定端点（mock 照真实现把表里的槽置 Free）。
        Reclaim(EpId),
        /// `reap_dead`（mock 只回收列出的端点——其余活端点视为仍活）。
        ReapDead(&'static [EpId]),
        /// `trap`。
        Trap,
    }

    impl Step {
        fn kind(&self) -> Kind {
            match self {
                Step::Drain(_) => Kind::Drain,
                Step::Recv(..) => Kind::Recv,
                Step::Dispatch(..) => Kind::Dispatch,
                Step::Pump => Kind::Pump,
                Step::Busy(_) => Kind::Busy,
                Step::Now(_) => Kind::Now,
                Step::WaitShared(_) => Kind::WaitShared,
                Step::WaitMany { .. } => Kind::WaitMany,
                Step::Reclaim(_) => Kind::Reclaim,
                Step::ReapDead(_) => Kind::ReapDead,
                Step::Trap => Kind::Trap,
            }
        }
    }

    /// 剧本耗尽的 panic 载荷：`run` 不返回，剧本走完即以此为 host 侧出口。
    #[derive(Debug)]
    struct Exhausted;

    /// mock `trap` 的 panic 载荷。
    #[derive(Debug)]
    struct MockTrap;

    /// `run` 的退出形。
    #[derive(Debug, PartialEq, Eq)]
    enum Exit {
        Exhausted,
        Trap,
    }

    /// 剧本 mock 的记录面。
    struct Log {
        script: Vec<Step>,
        pos: usize,
        /// 逐调用的种类。
        kinds: Vec<Kind>,
        /// `tick_ns` 收到的 busy 实参。`tick_ns` 是常量选择、不入剧本——
        /// 取值经等待步的 deadline 核。
        ticks: Vec<bool>,
        /// 每次 `wait_many` 收到的集。
        sets: Vec<WaitSet>,
        /// 每次 `dispatch` 收到的 `(端点, 字节数, 句柄数)`。
        dispatches: Vec<(EpId, usize, usize)>,
        /// 每次 `dispatch` 经入参看到的收窗前缀（`(字节, 句柄)` 各取有效
        /// 段）——核「分派看到的恰是上一步 `recv` 收进窗里的内容」。
        windows: Vec<(Vec<u8>, Vec<Handle>)>,
    }

    impl Log {
        /// 取下一步剧本并核种类；剧本耗尽即 `run` 的 host 侧出口。
        fn step(&mut self, got: Kind) -> Step {
            let want = match self.script.get(self.pos) {
                Some(s) => *s,
                None => std::panic::panic_any(Exhausted),
            };
            assert_eq!(want.kind(), got, "剧本第 {} 步：期望 {:?}，实到 {:?}", self.pos, want, got);
            self.pos += 1;
            self.kinds.push(got);
            want
        }

        fn count(&self, k: Kind) -> usize {
            self.kinds.iter().filter(|&&g| g == k).count()
        }
    }

    /// 剧本 mock。`busy`、`now`、`tick_ns` 按 [`Port`] 契约取 `&self`，记
    /// 录面经 `RefCell` 写。
    struct MockPort {
        log: RefCell<Log>,
    }

    impl MockPort {
        fn new(script: &[Step]) -> Self {
            MockPort {
                log: RefCell::new(Log {
                    script: script.to_vec(),
                    pos: 0,
                    kinds: Vec::new(),
                    ticks: Vec::new(),
                    sets: Vec::new(),
                    dispatches: Vec::new(),
                    windows: Vec::new(),
                }),
            }
        }
    }

    impl Port for MockPort {
        fn recv(
            &mut self,
            t: &EpTable,
            ep: EpId,
            msg: &mut [u8; CHAN_MSG_MAX],
            hs: &mut [Handle; CHAN_HND_MAX],
        ) -> Result<(usize, usize), RecvErr> {
            // `run` 的粘性端点活性闸：收只落在共享端或表里 Live 的端点上
            // （落在已回收的端点上即对着已关的句柄收——真实现必走链断出口）。
            assert!(t.live(ep), "recv 的端点 {ep} 须在册");
            let mut log = self.log.borrow_mut();
            let pos = log.pos;
            match log.step(Kind::Recv) {
                Step::Recv(want, r) => {
                    assert_eq!(ep, want, "recv 的来料端点（剧本第 {pos} 步）");
                    if let Ok((nb, nh)) = r {
                        for (i, b) in msg[..nb].iter_mut().enumerate() {
                            *b = i as u8 + 1;
                        }
                        for (i, h) in hs[..nh].iter_mut().enumerate() {
                            *h = 0x1000 + i as Handle;
                        }
                    }
                    r
                }
                other => unreachable!("{other:?}"),
            }
        }

        fn pump(&mut self) {
            match self.log.borrow_mut().step(Kind::Pump) {
                Step::Pump => {}
                other => unreachable!("{other:?}"),
            }
        }

        fn drain_done(&mut self) -> bool {
            match self.log.borrow_mut().step(Kind::Drain) {
                Step::Drain(had) => had,
                other => unreachable!("{other:?}"),
            }
        }

        fn busy(&self) -> bool {
            match self.log.borrow_mut().step(Kind::Busy) {
                Step::Busy(b) => b,
                other => unreachable!("{other:?}"),
            }
        }

        fn now(&self) -> u64 {
            match self.log.borrow_mut().step(Kind::Now) {
                Step::Now(t) => t,
                other => unreachable!("{other:?}"),
            }
        }

        fn tick_ns(&self, busy: bool) -> u64 {
            self.log.borrow_mut().ticks.push(busy);
            if busy {
                TICK_NS
            } else {
                IDLE_NS
            }
        }

        fn wait_shared(&mut self, dl: u64) {
            let mut log = self.log.borrow_mut();
            let pos = log.pos;
            match log.step(Kind::WaitShared) {
                Step::WaitShared(want) => assert_eq!(dl, want, "wait_shared 的 deadline（剧本第 {pos} 步）"),
                other => unreachable!("{other:?}"),
            }
        }

        fn wait_many(&mut self, set: &WaitSet, dl: u64) -> Result<usize, WaitErr> {
            let mut log = self.log.borrow_mut();
            let pos = log.pos;
            match log.step(Kind::WaitMany) {
                Step::WaitMany { len, dl: want, hit } => {
                    assert_eq!(set.len(), len, "wait_many 的集长（剧本第 {pos} 步）");
                    assert_eq!(dl, want, "wait_many 的 deadline（剧本第 {pos} 步）");
                    log.sets.push(*set);
                    hit
                }
                other => unreachable!("{other:?}"),
            }
        }

        fn dispatch(
            &mut self,
            t: &mut EpTable,
            ep: EpId,
            msg: &[u8; CHAN_MSG_MAX],
            hs: &[Handle; CHAN_HND_MAX],
            nb: usize,
            nh: usize,
        ) {
            let mut log = self.log.borrow_mut();
            let pos = log.pos;
            let effect = match log.step(Kind::Dispatch) {
                Step::Dispatch(want, effect) => {
                    assert_eq!(ep, want, "dispatch 的来料端点（剧本第 {pos} 步）");
                    effect
                }
                other => unreachable!("{other:?}"),
            };
            // 分派经入参看到的收窗恰是上一步 recv 填入的有效段（字节 i+1、
            // 句柄 0x1000+i）——`run` 把同一个窗交给两步，不拷贝、不换窗。
            assert!(
                t.live(ep),
                "dispatch 的端点 {ep} 须在册（剧本第 {pos} 步）"
            );
            for i in 0..nb {
                assert_eq!(msg[i], i as u8 + 1, "dispatch 的收窗字节 {i}（剧本第 {pos} 步）");
            }
            for i in 0..nh {
                assert_eq!(hs[i], 0x1000 + i as Handle, "dispatch 的收窗句柄 {i}（剧本第 {pos} 步）");
            }
            log.dispatches.push((ep, nb, nh));
            log.windows.push((msg[..nb].to_vec(), hs[..nh].to_vec()));
            match effect {
                Effect::None => {}
                Effect::Alloc => {
                    let id = t.alloc(NEW_CLI, NEW_PROC).expect("分派副作用：还有空槽");
                    assert_eq!(t.get(id).map(|e| (e.cli, e.proc)), Some((NEW_CLI, NEW_PROC)));
                }
                Effect::ReclaimSelf => {
                    assert!(t.reclaim(ep).is_some(), "分派副作用：被分派的端点在册");
                }
            }
        }

        fn reclaim(&mut self, t: &mut EpTable, id: EpId) {
            let mut log = self.log.borrow_mut();
            let pos = log.pos;
            match log.step(Kind::Reclaim) {
                Step::Reclaim(want) => {
                    assert_eq!(id, want, "reclaim 的端点（剧本第 {pos} 步）");
                    assert!(t.reclaim(id).is_some(), "reclaim 的端点须在册");
                }
                other => unreachable!("{other:?}"),
            }
        }

        fn reap_dead(&mut self, t: &mut EpTable) {
            let mut log = self.log.borrow_mut();
            match log.step(Kind::ReapDead) {
                Step::ReapDead(ids) => {
                    for id in ids {
                        assert!(t.reclaim(*id).is_some(), "reap_dead 回收的端点 {id} 须在册");
                    }
                }
                other => unreachable!("{other:?}"),
            }
        }

        fn trap(&mut self) -> ! {
            match self.log.borrow_mut().step(Kind::Trap) {
                Step::Trap => std::panic::panic_any(MockTrap),
                other => unreachable!("{other:?}"),
            }
        }
    }

    /// 回放一段剧本：断言它被逐格消费到末、`run` 以 `exit` 形退出，返回
    /// 记录面。`run` 只经 `&mut` 触碰 mock 与表，两者回放前后都归本测试
    /// 独占——unwind 安全由 `AssertUnwindSafe` 代证。
    fn played(script: &[Step], t: &mut EpTable, exit: Exit) -> Log {
        let mut p = MockPort::new(script);
        let run_it = std::panic::AssertUnwindSafe(|| run(&mut p, t, SHARED));
        let got = match std::panic::catch_unwind(run_it) {
            Ok(()) => unreachable!("run 是 `-> !`，正常返回即契约破缺"),
            Err(e) if e.is::<Exhausted>() => Exit::Exhausted,
            Err(e) if e.is::<MockTrap>() => Exit::Trap,
            Err(e) => std::panic::resume_unwind(e),
        };
        assert_eq!(got, exit);
        let log = p.log.into_inner();
        assert_eq!(log.pos, script.len(), "剧本未消费到末");
        log
    }

    // —— 组 0：镜像常量对拍 ——

    // Handle 与 berry_sys 的别名同型（类型级钉——不同型即编译不过）。
    const _: fn(Handle) -> berry_sys::Handle = |h| h;

    /// 手抄镜像对 berry-sys 与 berry-netdproto 的同位值：那头改值而这边漏
    /// 改时先红。
    #[test]
    fn mirrors_match_berry_sys_and_netdproto() {
        assert_eq!(SIGNAL_READABLE, berry_sys::SIGNAL_READABLE);
        assert_eq!(SIGNAL_TERMINATED, berry_sys::SIGNAL_TERMINATED);
        assert_eq!(CHAN_MSG_MAX, berry_netdproto::CHAN_MSG_MAX);
        assert_eq!(WAIT_MANY_MAX, 16);
        assert_eq!(CHAN_HND_MAX, 8);
        assert_eq!(EP_SLOTS, 16);
        assert_eq!(EP_MAX, 15);
        assert_eq!(EP_SHARED, 0);
        assert_eq!(EP_NONE, 0xFF);
    }

    // —— 组 1：端点表 ——

    /// 空表：槽 0 恒 Live 且两句柄为零，其余槽 Free 且两句柄皆零；越界
    /// id（含 EP_NONE）不 Live、`get` 返 None。
    #[test]
    fn ep_new_has_shared_slot_live_and_others_free() {
        let t = EpTable::new();
        assert!(t.live(EP_SHARED));
        assert_eq!(t.get(EP_SHARED), Some(live(0, 0)));
        assert_eq!(t.live_count(), 0);
        assert!(live_list(&t).is_empty());
        for id in 1..=EP_MAX {
            assert!(!t.live(id));
            assert_eq!(t.get(id), Some(EP_FREE));
        }
        assert!(!t.live(EP_NONE));
        assert!(!t.live(EP_MAX + 1));
        assert_eq!(t.get(EP_NONE), None);
        assert_eq!(t.get(EP_MAX + 1), None);
    }

    /// 分配取最小编号的空槽；回收后同槽复用，字段是新端点的值。
    #[test]
    fn ep_alloc_takes_lowest_free_and_reuses_reclaimed() {
        let mut t = EpTable::new();
        assert_eq!(t.alloc(11, 21), Some(1));
        assert_eq!(t.alloc(12, 22), Some(2));
        assert_eq!(t.alloc(13, 23), Some(3));
        assert_eq!(t.get(2), Some(live(12, 22)));
        assert_eq!(t.reclaim(2), Some((12, 22)));
        assert_eq!(t.get(2), Some(EP_FREE));
        assert_eq!(t.alloc(14, 24), Some(2), "最小编号的空槽优先");
        assert_eq!(t.get(2), Some(live(14, 24)));
        assert_eq!(live_list(&t), [1, 2, 3]);
        assert_eq!(t.live_count(), 3);
    }

    /// `cli` 或 `proc` 为 0 不分配，且不占槽。
    #[test]
    fn ep_alloc_rejects_zero_handles_without_taking_slot() {
        let mut t = EpTable::new();
        assert_eq!(t.alloc(0, 21), None);
        assert_eq!(t.alloc(11, 0), None);
        assert_eq!(t.alloc(0, 0), None);
        assert_eq!(t.live_count(), 0);
        assert_eq!(t.alloc(11, 21), Some(1), "被拒的分配不占槽");
    }

    /// 槽满返 None；回收任一槽后恢复，仍取最小编号。
    #[test]
    fn ep_alloc_full_returns_none_until_reclaimed() {
        let mut t = EpTable::new();
        for i in 1..=EP_MAX as usize {
            assert_eq!(t.alloc(10 + i as Handle, 20 + i as Handle), Some(i as EpId));
        }
        assert_eq!(t.live_count(), EP_MAX as usize);
        assert_eq!(t.alloc(99, 99), None, "表满");
        assert_eq!(t.live_count(), EP_MAX as usize, "表满的分配不留痕");
        assert_eq!(t.get(EP_MAX), Some(live(10 + EP_MAX as Handle, 20 + EP_MAX as Handle)));
        assert_eq!(t.reclaim(EP_MAX), Some((10 + EP_MAX as Handle, 20 + EP_MAX as Handle)));
        assert_eq!(t.alloc(99, 99), Some(EP_MAX));
        assert_eq!(t.reclaim(9), Some((19, 29)));
        assert_eq!(t.reclaim(3), Some((13, 23)));
        assert_eq!(t.alloc(97, 97), Some(3), "多个空槽取最小");
        assert_eq!(t.alloc(98, 98), Some(9));
        assert_eq!(t.alloc(96, 96), None, "又满");
    }

    /// 回收对空槽、槽 0 与越界 id 返 None，且表不受影响；在册端点恰回收
    /// 一次。
    #[test]
    fn ep_reclaim_free_shared_and_out_of_range_return_none() {
        let mut t = EpTable::new();
        assert_eq!(t.alloc(11, 21), Some(1));
        assert_eq!(t.reclaim(EP_SHARED), None, "槽 0 是共享端占位，不可回收");
        assert_eq!(t.get(EP_SHARED), Some(live(0, 0)));
        assert_eq!(t.reclaim(2), None, "空槽");
        assert_eq!(t.reclaim(EP_MAX + 1), None, "越界");
        assert_eq!(t.reclaim(EP_NONE), None);
        assert_eq!(t.live_count(), 1, "无效回收不动表");
        assert_eq!(t.reclaim(1), Some((11, 21)));
        assert_eq!(t.reclaim(1), None, "二次回收");
        assert_eq!(t.live_count(), 0);
    }

    /// `live_count` 只数登记端点：回收即减、再登记即增，与逐号问出的在册
    /// 端点个数恒一致。
    #[test]
    fn ep_live_count_tracks_registered_endpoints() {
        let mut t = table_with(5);
        assert_eq!(t.live_count(), 5);
        assert_eq!(live_list(&t).len(), 5);
        t.reclaim(2);
        t.reclaim(4);
        assert_eq!(t.live_count(), 3);
        assert_eq!(live_list(&t), [1, 3, 5]);
        assert_eq!(t.alloc(12, 22), Some(2));
        assert_eq!(t.live_count(), 4);
        assert_eq!(live_list(&t), [1, 2, 3, 5]);
    }

    // —— 组 2：等待集 ——

    /// n 的公式：L 取 0 到 15 逐值核对（L 取 1 到 15 依次是契约所列的
    /// 3、5、7、9、11、13、15、16、16、16、16、16、16、16、16），且不超过
    /// `WAIT_MANY_MAX`。
    #[test]
    fn waitset_len_follows_formula_for_l0_to_l15() {
        let expect_n = [1, 3, 5, 7, 9, 11, 13, 15, 16, 16, 16, 16, 16, 16, 16, 16];
        for l in 0..=EP_MAX as usize {
            let s = WaitSet::build(&table_with(l), SHARED);
            assert_eq!(s.len(), 1 + l + l.min(WAIT_MANY_MAX - 1 - l), "L={l}");
            assert_eq!(s.len(), expect_n[l], "L={l}");
            assert!(s.len() >= 1 && s.len() <= WAIT_MANY_MAX, "L={l}");
            assert_eq!(s.handles().len(), s.len(), "L={l}");
            assert_eq!(s.signals().len(), s.len(), "L={l}");
        }
    }

    /// 次序与掩码（L 取 0 到 15 逐值）：共享端恒第 0 位；属主段在前、来料
    /// 段在后，两段各按端点号升序；属主段只含前 `WAIT_MANY_MAX - 1 - L`
    /// 个端点、来料段含全部活端点；每项信号位恰是对应的一种，不含
    /// WRITABLE；无零句柄。
    #[test]
    fn waitset_order_masks_and_no_zero_handles_for_l0_to_l15() {
        for l in 0..=EP_MAX as usize {
            let s = WaitSet::build(&table_with(l), SHARED);
            assert_eq!(s.kind(0), WaitKind::Chan(EP_SHARED), "L={l}");
            assert_eq!(s.handles()[0], SHARED, "L={l}");
            assert_eq!(s.signals()[0], SIGNAL_READABLE, "L={l}");
            let n_proc = l.min(WAIT_MANY_MAX - 1 - l);
            for k in 0..n_proc {
                let idx = 1 + k;
                assert_eq!(s.kind(idx), WaitKind::Proc(k as EpId + 1), "L={l}");
                assert_eq!(s.handles()[idx], proc_h(k as EpId + 1), "L={l}");
                assert_eq!(s.signals()[idx], SIGNAL_TERMINATED, "L={l}");
            }
            for k in 0..l {
                let idx = 1 + n_proc + k;
                assert_eq!(s.kind(idx), WaitKind::Chan(k as EpId + 1), "L={l}");
                assert_eq!(s.handles()[idx], cli_h(k as EpId + 1), "L={l}");
                assert_eq!(s.signals()[idx], SIGNAL_READABLE, "L={l}");
            }
            for idx in 0..s.len() {
                assert_ne!(s.handles()[idx], 0, "L={l} 第 {idx} 项");
                assert_eq!(s.signals()[idx] & SIGNAL_WRITABLE, 0, "L={l} 第 {idx} 项");
                assert_ne!(
                    s.signals()[idx] & (SIGNAL_READABLE | SIGNAL_TERMINATED),
                    0,
                    "L={l} 第 {idx} 项"
                );
            }
        }
    }

    /// 句柄无重复；每个活端点的属主项至多一次、来料项恰一次——带空洞的
    /// 表（回收过中间槽）同核，属主段的截断按活端点的序数而不是端点号。
    #[test]
    fn waitset_no_duplicate_handles_each_endpoint_once_per_kind() {
        let mut t = table_with(9);
        t.reclaim(4);
        t.reclaim(7);
        // L 等于 7：属主段全入；活端点是 1、2、3、5、6、8、9。
        let s = WaitSet::build(&t, SHARED);
        assert_eq!(s.len(), 1 + 7 + 7);
        let mut sorted = s.handles().to_vec();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(sorted.len(), s.len(), "集内句柄互异");
        let want = [
            SHARED,
            proc_h(1),
            proc_h(2),
            proc_h(3),
            proc_h(5),
            proc_h(6),
            proc_h(8),
            proc_h(9),
            cli_h(1),
            cli_h(2),
            cli_h(3),
            cli_h(5),
            cli_h(6),
            cli_h(8),
            cli_h(9),
        ];
        assert_eq!(s.handles(), want);

        // L 等于 15：属主段一个都入不了，来料段恰 15。
        let s = WaitSet::build(&table_with(EP_MAX as usize), SHARED);
        assert_eq!(s.len(), WAIT_MANY_MAX);
        assert_eq!(s.handles()[0], SHARED);
        for k in 0..EP_MAX as usize {
            assert_eq!(s.kind(1 + k), WaitKind::Chan(k as EpId + 1));
        }

        // L 等于 8 而活端点是 2、4、5、6、7、8、9、10：属主段取前 7 个活端
        // 点（端点 10 的属主不入集，由到点巡检兜底），来料段 8 个全入。
        let mut t = table_with(10);
        t.reclaim(1);
        t.reclaim(3);
        let s = WaitSet::build(&t, SHARED);
        assert_eq!(s.len(), WAIT_MANY_MAX);
        assert_eq!(s.kind(7), WaitKind::Proc(9));
        assert_eq!(s.kind(8), WaitKind::Chan(2));
        let procs = [SHARED, proc_h(2), proc_h(4), proc_h(5), proc_h(6), proc_h(7), proc_h(8), proc_h(9)];
        let clis = [cli_h(2), cli_h(4), cli_h(5), cli_h(6), cli_h(7), cli_h(8), cli_h(9), cli_h(10)];
        assert_eq!(s.handles()[..8], procs);
        assert_eq!(s.handles()[8..], clis);
    }

    /// 零句柄不入集且次序不乱：属主句柄为 0 的活槽只出来料项，来料句柄
    /// 为 0 的活槽只出属主项；共享端句柄为 0 则第 0 位也让出。真实表经
    /// `alloc` 造不出零句柄的活槽（验形不过不占槽），这里直写槽项只钉
    /// 入集规则。
    #[test]
    fn waitset_skips_zero_handles_keeping_order() {
        let mut t = table_with(3);
        t.slots[1].proc = 0;
        t.slots[3].cli = 0;
        let s = WaitSet::build(&t, SHARED);
        assert_eq!(s.len(), 5);
        assert_eq!(s.handles(), [SHARED, proc_h(2), proc_h(3), cli_h(1), cli_h(2)]);
        assert_eq!(s.kind(3), WaitKind::Chan(1));
        assert_eq!(s.kind(4), WaitKind::Chan(2));
        let s = WaitSet::build(&table_with(2), 0);
        assert_eq!(s.len(), 4);
        assert_eq!(s.handles(), [proc_h(1), proc_h(2), cli_h(1), cli_h(2)]);
        assert_eq!(s.kind(0), WaitKind::Proc(1));
        // 共享端句柄为 0 且表空：空集（run 对 L 等于 0 不建集）。
        assert_eq!(WaitSet::build(&EpTable::new(), 0).len(), 0);
    }

    // —— 组 3：属主判定 ——

    /// 矩阵：`(src, owner)` 取遍 {共享端, 1, 2, EP_NONE}——对角线为真，
    /// EP_NONE 一格除外；上界两侧 EP_MAX 是端点、EP_MAX 加 1 不是。
    #[test]
    fn owner_allows_matrix_over_shared_1_2_none() {
        let ids = [EP_SHARED, 1, 2, EP_NONE];
        for src in ids {
            for owner in ids {
                let want = src == owner && src != EP_NONE;
                assert_eq!(owner_allows(src, owner), want, "src={src} owner={owner}");
            }
        }
        assert!(owner_allows(EP_MAX, EP_MAX));
        assert!(!owner_allows(EP_MAX + 1, EP_MAX + 1));
        assert!(!owner_allows(EP_MAX, EP_MAX + 1));
    }

    // —— 组 4：收循环核 ——

    /// L 等于 0 全闲轮：恰为基线 `serve()` 的七步，节拍取空闲 10 秒。
    #[test]
    fn run_idle_round_l0_is_baseline_sequence() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitShared(T0 + IDLE_NS),
        ];
        let log = played(&script, &mut EpTable::new(), Exit::Exhausted);
        assert_eq!(log.ticks, [false]);
        assert!(log.sets.is_empty(), "L 等于 0 不建等待集");
    }

    /// L 等于 0 忙拍：只换节拍（SVC_TICK_NS），序列不变。
    #[test]
    fn run_idle_round_l0_busy_takes_short_tick() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(true),
            Step::Now(T0),
            Step::WaitShared(T0 + TICK_NS),
        ];
        let log = played(&script, &mut EpTable::new(), Exit::Exhausted);
        assert_eq!(log.ticks, [true]);
    }

    /// L 等于 0 请求轮：恰三步——循环头排完成（返回值为真也不分支）、
    /// 收、分派（应答在其内），无泵无等待；字节数、句柄数与收窗内容原样
    /// 交给分派（mock 在分派步逐字节核过，这里再核记录面的有效段）。
    #[test]
    fn run_request_round_l0_is_baseline_sequence() {
        let script = [
            Step::Drain(true),
            Step::Recv(EP_SHARED, Ok((5, 2))),
            Step::Dispatch(EP_SHARED, Effect::None),
        ];
        let log = played(&script, &mut EpTable::new(), Exit::Exhausted);
        assert_eq!(log.dispatches, [(EP_SHARED, 5, 2)]);
        assert_eq!(log.windows, [(vec![1, 2, 3, 4, 5], vec![0x1000, 0x1001])]);
        assert_eq!(log.count(Kind::Pump), 0);
        assert_eq!(log.count(Kind::WaitShared), 0);
        assert_eq!(log.count(Kind::WaitMany), 0);
    }

    /// 泵后有完成：直回循环头——上一步是返真的 `drain_done`、下一步是循
    /// 环头的 `drain_done`，中间无等待；其后才是新一轮。
    #[test]
    fn run_done_after_pump_returns_to_head_without_wait() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(true),
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitShared(T0 + IDLE_NS),
        ];
        let log = played(&script, &mut EpTable::new(), Exit::Exhausted);
        assert_eq!(log.kinds[..5], [Kind::Drain, Kind::Recv, Kind::Pump, Kind::Drain, Kind::Drain]);
        assert_eq!(log.count(Kind::WaitShared), 1, "唯一的一次等待在第二轮全闲之后");
    }

    /// L 等于 1 全闲轮：前五步与基线全闲轮相同，等待换成集长 3 的
    /// `wait_many`；到点调 `reap_dead` 后回循环头。
    #[test]
    fn run_idle_round_l1_waits_many_then_reaps_on_timeout() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Err(WaitErr::TimedOut) },
            Step::ReapDead(&[]),
            Step::Drain(false),
        ];
        let log = played(&script, &mut table_with(1), Exit::Exhausted);
        assert_eq!(log.kinds[6..9], [Kind::WaitMany, Kind::ReapDead, Kind::Drain]);
        assert_eq!(log.count(Kind::WaitShared), 0, "L 不少于 1 不走 wait_one");
        // 集形：[共享端 READABLE][端点 1 属主 TERMINATED][端点 1 来料端 READABLE]。
        let s = &log.sets[0];
        assert_eq!(s.handles(), [SHARED, proc_h(1), cli_h(1)]);
        assert_eq!(s.signals(), [SIGNAL_READABLE, SIGNAL_TERMINATED, SIGNAL_READABLE]);
        assert_eq!(s.kind(0), WaitKind::Chan(EP_SHARED));
        assert_eq!(s.kind(1), WaitKind::Proc(1));
        assert_eq!(s.kind(2), WaitKind::Chan(1));
    }

    /// `wait_many` 命中 Chan(1)：下一轮自端点 1 收；端点 1 上背靠背两条
    /// 请求各是「收、分派」直答；第三轮队空才回泵与等待。
    #[test]
    fn run_chan_hit_moves_sticky_and_back_to_back_requests_answer_directly() {
        let script = [
            // 全闲轮：wait_many 报端点 1 就绪（集 [共享, 属主 1, 来料 1] 的第 2 项）。
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Ok(2) },
            // 粘性端点已是 1：两条请求背靠背直答。
            Step::Drain(false),
            Step::Recv(1, Ok((4, 0))),
            Step::Dispatch(1, Effect::None),
            Step::Drain(false),
            Step::Recv(1, Ok((1, 2))),
            Step::Dispatch(1, Effect::None),
            // 第三轮端点 1 队空：一次 EAGAIN recv、泵、wait_many 报共享端。
            Step::Drain(false),
            Step::Recv(1, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T1),
            Step::WaitMany { len: 3, dl: T1 + IDLE_NS, hit: Ok(0) },
            Step::Drain(false),
            Step::Recv(EP_SHARED, Ok((2, 0))),
            Step::Dispatch(EP_SHARED, Effect::None),
        ];
        let log = played(&script, &mut table_with(1), Exit::Exhausted);
        assert_eq!(log.dispatches, [(1, 4, 0), (1, 1, 2), (EP_SHARED, 2, 0)]);
        let direct = [Kind::Drain, Kind::Recv, Kind::Dispatch];
        assert_eq!(log.kinds[7..10], direct, "第一条请求直答");
        assert_eq!(log.kinds[10..13], direct, "第二条请求直答");
        assert_eq!(log.count(Kind::WaitShared), 0);
    }

    /// `wait_many` 命中 Proc(1)：调 `reclaim(1)`；粘性端点本是共享端则不
    /// 动；下一轮等待集重建（不再含端点 1）。
    #[test]
    fn run_proc_hit_reclaims_and_keeps_shared_sticky() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            // 集 [共享, 属主 1, 属主 2, 来料 1, 来料 2]：Proc(1) 是第 1 项。
            Step::WaitMany { len: 5, dl: T0 + IDLE_NS, hit: Ok(1) },
            Step::Reclaim(1),
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T1),
            Step::WaitMany { len: 3, dl: T1 + IDLE_NS, hit: Ok(0) },
            Step::Drain(false),
            Step::Recv(EP_SHARED, Ok((1, 0))),
        ];
        let mut t = table_with(2);
        let log = played(&script, &mut t, Exit::Exhausted);
        assert_eq!(t.live_count(), 1);
        assert_eq!(live_list(&t), [2]);
        assert_eq!(log.sets[0].handles(), [SHARED, proc_h(1), proc_h(2), cli_h(1), cli_h(2)]);
        assert_eq!(log.sets[1].handles(), [SHARED, proc_h(2), cli_h(2)], "回收后的下一集不含端点 1");
        assert_eq!(log.count(Kind::ReapDead), 0, "属主项命中直接回收，不走巡检");
    }

    /// 粘性端点本就是被回收的端点：Proc 命中后复位，下一轮自共享端收；
    /// L 回 0 后等待回到 `wait_one`。
    #[test]
    fn run_proc_hit_resets_sticky_endpoint() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Ok(2) },
            Step::Drain(false),
            Step::Recv(1, Ok((3, 0))),
            Step::Dispatch(1, Effect::None),
            // 粘性端点 1 的属主死亡：下一轮 wait_many 报 Proc(1)。
            Step::Drain(false),
            Step::Recv(1, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T1),
            Step::WaitMany { len: 3, dl: T1 + IDLE_NS, hit: Ok(1) },
            Step::Reclaim(1),
            // 粘性端点复位：自共享端收；L 等于 0 走 wait_one。
            Step::Drain(false),
            Step::Recv(EP_SHARED, Ok((1, 0))),
            Step::Dispatch(EP_SHARED, Effect::None),
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T2),
            Step::WaitShared(T2 + IDLE_NS),
        ];
        let mut t = table_with(1);
        played(&script, &mut t, Exit::Exhausted);
        assert_eq!(t.live_count(), 0);
    }

    /// 到点巡检回收了粘性端点：循环头活性闸把它复位到共享端，不落在已
    /// 关的句柄上收。
    #[test]
    fn run_sticky_reclaimed_by_reap_dead_resets_to_shared() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Ok(2) },
            Step::Drain(false),
            Step::Recv(1, Ok((3, 0))),
            Step::Dispatch(1, Effect::None),
            Step::Drain(false),
            Step::Recv(1, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T1),
            Step::WaitMany { len: 3, dl: T1 + IDLE_NS, hit: Err(WaitErr::TimedOut) },
            Step::ReapDead(&[1]),
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T2),
            Step::WaitShared(T2 + IDLE_NS),
        ];
        let mut t = table_with(1);
        played(&script, &mut t, Exit::Exhausted);
        assert_eq!(t.live_count(), 0);
    }

    /// 分派内回收了粘性端点自己：同上。
    #[test]
    fn run_sticky_reclaimed_inside_dispatch_resets_to_shared() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Ok(2) },
            Step::Drain(false),
            Step::Recv(1, Ok((3, 0))),
            Step::Dispatch(1, Effect::ReclaimSelf),
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T1),
            Step::WaitShared(T1 + IDLE_NS),
        ];
        let mut t = table_with(1);
        played(&script, &mut t, Exit::Exhausted);
        assert_eq!(t.live_count(), 0);
    }

    /// 跨端点切换：粘性端点 1 已空而共享端有请求——切换那一轮恰多一次
    /// EAGAIN recv、一次泵、一次 `wait_many`（七个调用），两侧的直答轮各
    /// 三个调用；全程无 `wait_shared`。
    #[test]
    fn run_endpoint_switch_costs_one_idle_round_without_wait_shared() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Ok(2) },
            // 端点 1 上的请求直答。
            Step::Drain(false),
            Step::Recv(1, Ok((2, 0))),
            Step::Dispatch(1, Effect::None),
            // 切换轮：端点 1 已空，wait_many 报共享端。
            Step::Drain(false),
            Step::Recv(1, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T1),
            Step::WaitMany { len: 3, dl: T1 + IDLE_NS, hit: Ok(0) },
            // 共享端上的请求直答。
            Step::Drain(false),
            Step::Recv(EP_SHARED, Ok((2, 0))),
            Step::Dispatch(EP_SHARED, Effect::None),
        ];
        let log = played(&script, &mut table_with(1), Exit::Exhausted);
        let direct = [Kind::Drain, Kind::Recv, Kind::Dispatch];
        let switch = [Kind::Drain, Kind::Recv, Kind::Pump, Kind::Drain, Kind::Busy, Kind::Now, Kind::WaitMany];
        assert_eq!(log.kinds[7..10], direct, "端点 1 上的请求直答");
        assert_eq!(log.kinds[10..17], switch, "切换轮恰这七个调用");
        assert_eq!(log.kinds[17..20], direct, "共享端上的请求直答");
        assert_eq!(log.count(Kind::WaitShared), 0);
        assert_eq!(log.dispatches, [(1, 2, 0), (EP_SHARED, 2, 0)]);
    }

    /// 集满 16 项（L 等于 8）时末项是端点 8 的来料端：命中即把粘性端点设
    /// 为 8。
    #[test]
    fn run_full_set_routes_last_index_to_its_endpoint() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: WAIT_MANY_MAX, dl: T0 + IDLE_NS, hit: Ok(WAIT_MANY_MAX - 1) },
            Step::Drain(false),
            Step::Recv(8, Ok((1, 0))),
        ];
        let log = played(&script, &mut table_with(8), Exit::Exhausted);
        assert_eq!(log.sets[0].handles()[WAIT_MANY_MAX - 1], cli_h(8));
        assert_eq!(log.sets[0].kind(WAIT_MANY_MAX - 1), WaitKind::Chan(8));
    }

    /// 分派里新登记端点：下一轮 L 等于 1，等待即换成 `wait_many`，集含
    /// 新端点的属主项与来料项。
    #[test]
    fn run_l_growth_after_dispatch_switches_to_wait_many() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Ok((1, 2))),
            Step::Dispatch(EP_SHARED, Effect::Alloc),
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Ok(2) },
            Step::Drain(false),
            Step::Recv(1, Ok((1, 0))),
            Step::Dispatch(1, Effect::None),
        ];
        let mut t = EpTable::new();
        let log = played(&script, &mut t, Exit::Exhausted);
        assert_eq!(live_list(&t), [1]);
        assert_eq!(log.sets[0].handles(), [SHARED, NEW_PROC, NEW_CLI]);
        assert_eq!(log.dispatches, [(EP_SHARED, 1, 2), (1, 1, 0)]);
    }

    /// recv 的 Dead（共享端与登记端点各一例）与 wait_many 的 Dead 都调
    /// `trap`，且是其后的唯一调用。
    #[test]
    fn run_dead_results_trap() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Dead)),
            Step::Trap,
        ];
        let log = played(&script, &mut EpTable::new(), Exit::Trap);
        assert_eq!(log.kinds, [Kind::Drain, Kind::Recv, Kind::Trap]);

        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Ok(2) },
            Step::Drain(false),
            Step::Recv(1, Err(RecvErr::Dead)),
            Step::Trap,
        ];
        let log = played(&script, &mut table_with(1), Exit::Trap);
        assert_eq!(log.kinds[7..], [Kind::Drain, Kind::Recv, Kind::Trap]);

        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Err(WaitErr::Dead) },
            Step::Trap,
        ];
        let log = played(&script, &mut table_with(1), Exit::Trap);
        assert_eq!(log.kinds[6..], [Kind::WaitMany, Kind::Trap]);
        assert_eq!(log.count(Kind::ReapDead), 0);
    }

    /// `wait_many` 返回越出集长的下标（内核 `*idx` 恒为数组下标——越界
    /// 是契约面破缺）：走 `trap`，不落 panic、不按坏下标取种类。
    #[test]
    fn run_wait_many_index_out_of_range_traps() {
        let script = [
            Step::Drain(false),
            Step::Recv(EP_SHARED, Err(RecvErr::Again)),
            Step::Pump,
            Step::Drain(false),
            Step::Busy(false),
            Step::Now(T0),
            Step::WaitMany { len: 3, dl: T0 + IDLE_NS, hit: Ok(3) },
            Step::Trap,
        ];
        let log = played(&script, &mut table_with(1), Exit::Trap);
        assert_eq!(log.kinds[6..], [Kind::WaitMany, Kind::Trap]);
        assert_eq!(log.count(Kind::Reclaim), 0);
    }

    // ---- RTO 挂臂（2026-12-08 巡检：臂端合取写反，多段在途时臂只罩最老
    // 一段）。期望值手算：ISS 1000，握手后首字节序号 1001；三段各 250
    // 字节，段尾 1251 / 1501 / 1751。

    /// 一个纯 ACK / SYN|ACK 段（无载荷，窗 4096）。
    fn seg(seq: u32, ack: u32, syn: bool, ackf: bool) -> bt::TcpSeg<'static> {
        bt::TcpSeg {
            seq,
            ack,
            flags: bt::SegFlags { syn, ack: ackf, fin: false, rst: false },
            window: 4096,
            mss: None,
            payload: &[],
        }
    }

    /// 臂端合取：取更晚者。
    #[test]
    fn arm_end_takes_the_later_end() {
        assert_eq!(arm_end(None, 7), 7, "无前臂即新端");
        assert_eq!(arm_end(Some(1000), 2000), 2000, "新段扩尾");
        assert_eq!(arm_end(Some(2000), 1000), 2000, "重发队头不改尾");
        assert_eq!(arm_end(Some(1000), 1000), 1000, "等值不动");
        // 跨 2^32：0xFFFF_FC18 是 −1000。
        assert_eq!(arm_end(Some(0xFFFF_FC18), 1000), 1000, "回绕后新端更晚");
        assert_eq!(arm_end(Some(1000), 0xFFFF_FC18), 1000, "回绕后前臂更晚");
    }

    /// 臂端合取的汤：前向距离落在开半窗 (0, 2^31) 里，两个入参序都取更晚者。
    #[test]
    fn arm_end_soup_takes_the_later_of_the_two() {
        struct Soup(u64);
        impl Soup {
            fn next(&mut self) -> u32 {
                self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (self.0 >> 33) as u32
            }
        }
        let mut soup = Soup(0x2026_1208_be55_a012);
        let mut wrapped = 0usize;
        for _ in 0..20_000 {
            // a 取满 32 位（高半区也得走到——a 恒小于 2^31 的话这一对永远
            // 回绕不了，回绕那一支就是空测）。
            let a = (soup.next() << 1) | (soup.next() & 1);
            let later = a.wrapping_add(soup.next().min(0x7FFF_FFFE) + 1);
            if later < a {
                wrapped += 1; // 这一对跨了 2^32
            }
            assert_eq!(arm_end(Some(a), later), later, "a={a:#x} later={later:#x}");
            assert_eq!(arm_end(Some(later), a), later, "a={a:#x} later={later:#x}");
        }
        assert!(wrapped >= 100, "跨 2^32 的对数 {wrapped}——回绕那一支也得走到");
    }

    /// 挂臂对账：覆盖到臂端，或会话已 Closed，才算清。
    #[test]
    fn arm_settled_only_when_covered_or_closed() {
        assert!(!arm_settled(false, 1250, 1251), "差一个字节：未覆盖");
        assert!(arm_settled(false, 1251, 1251), "恰到臂端");
        assert!(arm_settled(false, 1751, 1251), "越过臂端");
        // 回绕：臂端 100，snd_una 在它之前 5 个序号。
        assert!(!arm_settled(false, 0xFFFF_FFFC, 100));
        assert!(arm_settled(false, 101, 100), "回绕后越过");
        assert!(arm_settled(true, 0, 1751), "会话已 Closed：臂随会话清");
    }

    /// 真 berry-tcp 状态机上的三段在途：只确认队头时臂必须在（部分 ACK
    /// 不清臂）；RTO 重发的是环头、臂端不退；一次累计 ACK 后环空、臂清。
    #[test]
    fn partial_ack_keeps_the_arm_until_the_tail_is_covered() {
        const ISS: u32 = 1000;
        const PEER: u32 = 5000;
        let (mut conn, first) = bt::Conn::open(ISS);
        assert!(matches!(first.action, bt::Action::Syn { seq: ISS }));
        conn.on_seg(&seg(PEER, ISS + 1, true, true));
        assert_eq!(conn.state, bt::State::Established);
        assert_eq!(conn.snd_nxt, ISS + 1);
        let mut end = None;
        for tail in [1251u32, 1501, 1751] {
            let bt::Action::Data { seq, len } = conn.send(250).action else {
                panic!("send 被拒，段尾应为 {tail}");
            };
            assert_eq!((seq, len), (tail - 250, 250));
            end = Some(arm_end(end, seq + len));
            assert_eq!(end, Some(tail), "臂端须扩到最新一段的段尾");
        }
        assert_eq!(conn.tx_inflight(), 3);
        // 只确认第一段：还剩两段在途，臂必须在。
        conn.on_seg(&seg(PEER + 1, 1251, false, true));
        assert_eq!((conn.snd_una, conn.tx_inflight()), (1251, 2));
        assert!(!arm_settled(false, conn.snd_una, end.unwrap()), "部分 ACK 不清臂");
        // RTO 到：重发的是环头（第二段），臂端不退。
        let bt::Action::Data { seq, len } = conn.on_rto().action else {
            panic!("环不空，on_rto 须重发环头");
        };
        assert_eq!((seq, len), (1251, 250));
        end = Some(arm_end(end, seq + len));
        assert_eq!(end, Some(1751), "重发队头不改尾");
        assert!(!arm_settled(false, conn.snd_una, end.unwrap()));
        // 一次累计 ACK 覆盖余下两段：环空、臂清。
        conn.on_seg(&seg(PEER + 1, 1751, false, true));
        assert_eq!((conn.snd_una, conn.tx_inflight()), (1751, 0));
        assert!(arm_settled(false, conn.snd_una, end.unwrap()));
    }

    /// 对拍存活分诊补钉（2026-12-09）：序号域「不早于」的半窗是开区间——差恰 2^31 是
    /// 歧义点，按头注的 `b ≤ a < b + 2^31` 算「早于」。期望值手算。
    #[test]
    fn seq_ge_half_window_is_half_open() {
        let seq_ge = super::seq_ge;
        assert!(seq_ge(5, 5), "相等算不早于");
        assert!(seq_ge(5, 4));
        assert!(!seq_ge(4, 5));
        assert!(!seq_ge(0, 1), "回卷：0 早于 1");
        assert!(seq_ge(1, 0));
        assert!(!seq_ge(0x8000_0000, 0), "差恰 2^31：开区间之外");
        assert!(seq_ge(0x7FFF_FFFF, 0), "差 2^31 − 1：仍在窗内");
        assert!(seq_ge(0, 0x8000_0001), "回卷侧对称：模 2^32 的差是 2^31 − 1");
        assert!(!seq_ge(0, 0x8000_0000), "回卷侧的歧义点");
    }
}
