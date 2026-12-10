//! `Port` 完成队列纯状态机（W1-3 现代 IPC 四支柱之一）。
//!
//! **动机**：多路等待此前只有 `wait_many` 一条路——任务挂 `WAIT_ANY` 哨兵，
//! 任何对象置位都要扫一遍 `SLEEPQ`；常驻服务一在线，全系统 `channel_send`
//! 的直切就关停，用户态 `berry-poll` 翻越 16 路上限只能靠分段轮转，轮转片
//! 就是延迟。`Port` 换一条路：「谁在等什么」从睡眠队列搬进端口自己的
//! **绑定表**，对象置位时定向压一枚定长包进端口的环形**就绪队列**，收割者
//! 只等端口一个对象。设计契约见仓库 `.agents/plans/ipc/design.md` 第三节
//! 第 2 项（系统调用号位、错误码取值与 `ObserverList` 归那份设计，本模块
//! 只钉状态迁移）。
//!
//! **纯状态机的意思**：本模块只做状态迁移——不取锁、不碰原子、不碰指针、
//! 不分配。全部方法都是 `&mut self` 上的确定性迁移，宿主单测逐步对拍；
//! kernel 侧包一层对象锁（设计里的 `ObjStateLock`）就是它的串行化窗。
//! 零 `unsafe`（模块级 `forbid`）。
//!
//! 三层：
//! - [`PortPacket`]：32B 定长包，布局冻结，编译期偏移断言。
//! - [`PortQueue`]：定容环形就绪队列。入队、出队、窥视、作废、原地合并
//!   都是 O(1)——队首空洞的跳过是摊还 O(1)。
//! - [`Port`]：绑定表 + 就绪队列 + 背压闩 + 关闭态。
//!
//! # 五条律
//!
//! 1. **单赢家**。一枚绑定（一次 [`Port::bind`]）离开待发态的机会恰有一次。
//!    触发、取消、关闭、槽位复用，谁先到谁赢；其余拿着旧 [`BindingId`] 的
//!    一律见 `Stale` / `NotFound`（端口关闭后见 `Closed`），不留半截状态。
//!    绑定号 = 槽位 + 世代：槽位一释放世代就加一，旧号永远别名不到新绑定
//!    （句柄表槽位/代号同款）。
//! 2. **入环即定局**。包进了环就归收割者：单次绑定已入环的包，`cancel`
//!    追不回（返 `NotFound`）。还没入环的包——环满时闩在绑定上的那种——
//!    `cancel` 追得回。
//! 3. **边沿合并**。边沿绑定未读的包恒至多一枚，新触发并进这枚包：
//!    `signals` 取并（位信息不丢）、`status` 头一个非零值粘住（错误不被
//!    后来的良性触发盖掉）、`payload` 取最新。
//! 4. **满队列背压**。环满时触发不丢也不硬塞：包闩在绑定上、登记进闩
//!    队列，收割让出位置时按触发序补进环。环里的包恒早于闩着的包，总体
//!    先进先出。显式注入的用户包没有绑定可闩，满即拒（设计定的 `-EBUSY`）。
//! 5. **先看后取**。[`Port::front`] 只读，[`Port::pop`] 是唯一出队点；
//!    两者之间任何一步失败，队列原样——kernel 往用户内存拷出参失败时不
//!    丢包。
//!
//! 取消收敛：[`Port::cancel`] 返回 `Cancelled` 之后，这一枚绑定不会再有
//! 包出现在队列里。边沿绑定未读的包当场作废，环里留一个空洞，`pop` 跳过。
//!
//! # 域界
//!
//! 以下不在本模块：
//! - 「哪个对象挂着哪些绑定」的索引。kernel 侧是每个可等待对象内嵌的
//!   `ObserverList`；本模块的 [`Port::fire`] 按 [`BindingId`] 定点触发，
//!   不按对象扫表。
//! - 锁序、引用计数、唤醒与超时。
//! - `SIGNAL_PEER_CLOSED` 作为通道等待终局满足位的判定。本模块的命中判
//!   是通用的「请求位与观察位相交」（[`super::wait_hit`]）；观察位里带
//!   不带终局位，由触发方决定。

#![forbid(unsafe_code)]

use core::mem::offset_of;

use super::wait_hit;

// ---- 定长包 ----

/// 包种类：单次触发（`SIGNAL_ONE`）。
pub const PACKET_KIND_SIGNAL_ONE: u32 = 1;
/// 包种类：边沿持续投递（`SIGNAL_EDGE`）。
pub const PACKET_KIND_SIGNAL_EDGE: u32 = 2;
/// 包种类：用户显式注入（`USER_PACKET`）。
pub const PACKET_KIND_USER: u32 = 3;
/// 包种类：硬件中断（`INTERRUPT`——Wave 2 的 `Interrupt` 对象用；本模块
/// 只冻结取值）。
pub const PACKET_KIND_INTERRUPT: u32 = 4;

/// `object_wait_async` 的 `options`：单次，触发即自动摘除。
pub const WAIT_ASYNC_ONCE: u32 = 0;
/// `object_wait_async` 的 `options`：边沿，持续投递。
pub const WAIT_ASYNC_EDGE: u32 = 1;

/// 单端口未消费就绪包的硬上限（设计缺省值 1,024——无人收割的端口不得
/// 无界吃内核内存）。kernel 的端口类型以它作 [`PortQueue`] 容量。
pub const PORT_QUEUE_DEPTH: usize = 1024;

/// 单包字节数（[`PortPacket`] 的编译期断言钉死这个值）。
pub const PORT_PACKET_SIZE: usize = 32;

/// 端口就绪包：`port_wait` 交给调用方的 32B 定长结果。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortPacket {
    /// 调用方注册绑定或注入时给的不透明上下文键。
    pub key: u64,
    /// 触发时刻该对象的完整满足信号位掩码（用户注入包恒 0）。
    pub signals: u64,
    /// 包种类（`PACKET_KIND_*`；0 只作空槽占位，永不交付）。
    pub kind: u32,
    /// 0 = 成功；负值 = 状态码（例如对端关闭时的附加诊断）。
    pub status: i32,
    /// 附加字（中断时间戳、用户投递字……）。
    pub payload: u64,
}

// 布局冻结（设计里的 32B 表）：改字段序或宽度在这里先红。
const _: () = {
    assert!(core::mem::size_of::<PortPacket>() == PORT_PACKET_SIZE);
    assert!(offset_of!(PortPacket, key) == 0);
    assert!(offset_of!(PortPacket, signals) == 8);
    assert!(offset_of!(PortPacket, kind) == 16);
    assert!(offset_of!(PortPacket, status) == 20);
    assert!(offset_of!(PortPacket, payload) == 24);
};

impl PortPacket {
    /// 全零空槽占位（`kind == 0`——不是任何可交付的种类）。
    pub const EMPTY: PortPacket = PortPacket { key: 0, signals: 0, kind: 0, status: 0, payload: 0 };

    /// 用户注入包：只有键与投递字是调用方的，其余字段归零。
    #[inline]
    pub const fn user(key: u64, payload: u64) -> PortPacket {
        PortPacket { key, signals: 0, kind: PACKET_KIND_USER, status: 0, payload }
    }
}

// ---- 绑定模式与绑定号 ----

/// 绑定模式（`object_wait_async` 的 `options`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WaitMode {
    /// 单次：触发一次，包入环后绑定自动摘除。
    Once,
    /// 边沿：持续投递，未读包至多一枚（合并律）。
    Edge,
}

impl WaitMode {
    /// `options` 字 → 模式；域外值 `None`（调用方折 `-EINVAL`）。
    #[inline]
    pub const fn from_option(options: u32) -> Option<Self> {
        match options {
            WAIT_ASYNC_ONCE => Some(WaitMode::Once),
            WAIT_ASYNC_EDGE => Some(WaitMode::Edge),
            _ => None,
        }
    }

    /// 该模式的绑定触发时打的包种类。
    #[inline]
    pub const fn packet_kind(self) -> u32 {
        match self {
            WaitMode::Once => PACKET_KIND_SIGNAL_ONE,
            WaitMode::Edge => PACKET_KIND_SIGNAL_EDGE,
        }
    }
}

/// 可发行的最后一个世代号；挂到它的绑定释放时槽位退役，不再发行
/// （防回卷复活旧号——句柄表代号耗尽即拒，同款）。
pub const BINDING_GEN_MAX: u32 = u32::MAX - 1;

/// 绑定号：槽位 + 世代。世代 0 不发行，所以全零号恒别名不到任何绑定。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BindingId {
    slot: u32,
    gen: u32,
}

impl BindingId {
    /// 非法号。
    pub const INVALID: BindingId = BindingId { slot: 0, gen: 0 };

    /// 世代非零即可能是真号（是否仍在世由 [`Port::is_live`] 判）。
    #[inline]
    pub const fn is_valid(self) -> bool {
        self.gen != 0
    }

    /// 槽位下标。
    #[inline]
    pub const fn slot(self) -> u32 {
        self.slot
    }

    /// 世代号。
    #[inline]
    pub const fn gen(self) -> u32 {
        self.gen
    }
}

// ---- 触发与各操作的回执 ----

/// 一次触发的快照：对象此刻的观察位，加触发方给的附加诊断。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trigger {
    /// 对象此刻的信号状态（kernel `signal_state` 那一面的观察位）。
    pub observed: u64,
    /// 附加诊断：0 或负状态码（例如对端关闭）。
    pub status: i32,
    /// 附加字（例如中断时间戳）。
    pub payload: u64,
}

impl Trigger {
    /// 只有观察位的触发。
    #[inline]
    pub const fn new(observed: u64) -> Self {
        Self { observed, status: 0, payload: 0 }
    }

    /// 带诊断与附加字的触发。
    #[inline]
    pub const fn with(observed: u64, status: i32, payload: u64) -> Self {
        Self { observed, status, payload }
    }
}

/// [`Port::fire`] 的回执。各结果互斥，合起来覆盖一次触发的全部去向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "the outcome says whether this binding is still armed"]
pub enum FireOutcome {
    /// 新包入环（单次绑定就此摘除；边沿绑定挂上这枚未读包）。
    Delivered,
    /// 环满：包闩在绑定上，等收割让位后按序补进环（背压律）。
    Latched,
    /// 并进了这一枚绑定尚未读走的包（合并律）。
    Merged,
    /// 观察位与请求位不相交，不动。
    NoHit,
    /// 号已失效：这一枚绑定已被触发过、已取消或槽位已易主（单赢家律）。
    Stale,
    /// 端口已关闭。
    Closed,
}

/// [`Port::bind`] 的回执：新分配的绑定，还是就地重挂的既有绑定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum BindOutcome {
    /// 新绑定（kernel 侧据此往目标对象的观察者链上挂一个节点）。
    New(BindingId),
    /// 同一 `(对象, 键)` 已在世：只更新了请求位，号不变（观察者节点不用动）。
    Reused(BindingId),
}

impl BindOutcome {
    /// 回执里的绑定号。
    #[inline]
    pub const fn id(self) -> BindingId {
        match self {
            BindOutcome::New(id) | BindOutcome::Reused(id) => id,
        }
    }
}

/// [`Port::bind`] 的拒因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BindError {
    /// 对象键为 0 或请求位为 0（永不命中的绑定白占槽）。
    Invalid,
    /// 同一 `(对象, 键)` 已按另一种模式在世——先取消再重挂，不猜意图。
    ModeConflict,
    /// 绑定表满。
    NoFreeBinding,
    /// 端口已关闭。
    Closed,
}

/// [`Port::cancel`] 的回执。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use = "only Cancelled guarantees the binding went quiet"]
pub enum CancelOutcome {
    /// 取消赢了：这一枚绑定从此安静（未读的包已作废或追回）。
    Cancelled,
    /// 没有这一枚绑定：从未有过、已触发入环、已取消或槽位已易主。
    NotFound,
    /// 端口已关闭。
    Closed,
}

/// [`Port::inject`] 的拒因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InjectError {
    /// 就绪队列满（调用方折 `-EBUSY`）。
    Full,
    /// 端口已关闭。
    Closed,
}

/// [`Port::close`] 的回执：清场时丢弃了什么。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CloseReport {
    /// 摘掉的在世绑定数（kernel 侧据此从各目标对象的观察者链上摘节点）。
    pub bindings_detached: u32,
    /// 其中闩着未入环的包的绑定数。
    pub latched_dropped: u32,
    /// 环里丢弃的就绪包数。
    pub packets_discarded: u32,
}

/// 计数面。守恒式恒成立：
/// `fired + injected == popped + voided + discarded + 环内包数`。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PortStats {
    /// 绑定触发的包入环的次数（含背压闩的补进）。
    pub fired: u64,
    /// 用户注入入环的次数。
    pub injected: u64,
    /// 收割出队的次数。
    pub popped: u64,
    /// 取消/关闭作废的未读包数。
    pub voided: u64,
    /// 关闭时从环里丢弃的包数。
    pub discarded: u64,
    /// 并进未读包的触发次数。
    pub merged: u64,
    /// 环满改闩的触发次数。
    pub latched: u64,
    /// 闩着的包被取消或关闭追回的次数。
    pub latched_dropped: u64,
}

/// 在世绑定的只读快照（[`Port::live_bindings`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BindingInfo {
    /// 绑定号。
    pub id: BindingId,
    /// 被观察对象的键。
    pub obj: u64,
    /// 调用方的上下文键。
    pub key: u64,
    /// 当前请求位。
    pub signals: u64,
    /// 模式。
    pub mode: WaitMode,
    /// 有包闩在绑定上、尚未入环。
    pub latched: bool,
    /// 在环里有一枚自己的未读包。
    pub queued: bool,
}

// ---- 环形就绪队列 ----

/// 环形槽句柄：物理下标 + 这一次占用的世代号。
///
/// 下标会被反复复用。句柄带着该下标**这一次**占用的世代号，包一出队
/// （或被作废、清空）句柄即过期——拿着旧句柄去读写，命中的会是别家的包，
/// 这种错位 [`PortQueue`] 一律拒（`get` / `get_mut` 返 `None`、`void` 返
/// `false`）。世代号回卷要同一个下标占满 2^32 次，而句柄的持有期只覆盖
/// 「它那枚包还在环里」这一段：这是防错位的防线，不是安全边界。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortSlot {
    index: u32,
    seq: u32,
}

/// 环满，入队被拒（状态不变）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueFull;

/// 定容环形就绪队列。`N` 须为 2 的幂（编译期断言）。
///
/// - 入队 [`push`](Self::push)、出队 [`pop`](Self::pop)、窥视
///   [`front`](Self::front)、作废 [`void`](Self::void)、原地改写
///   [`get_mut`](Self::get_mut) 全 O(1)；队首空洞的跳过是摊还 O(1)。
/// - 作废在环里留一个**空洞**，不搬动别的包：出队撞到空洞跳过，序不变。
///   物理占满时入队先把队首连续的空洞收回来；队首是活包而空洞在它后面
///   时入队仍拒——要等收割走过那段（闩在绑定上的包不会丢，见 [`Port`]）。
/// - 先看后取：`front` 只读，`pop` 是唯一出队点。
#[derive(Clone, Debug)]
pub struct PortQueue<const N: usize> {
    packets: [PortPacket; N],
    seq: [u32; N],
    live: [bool; N],
    /// 队首下标（出队端；恒 `< N`）。
    head: u32,
    /// 物理占用数（活包 + 空洞；恒 `<= N`）。
    len: u32,
    /// 物理占用里的空洞数（恒 `<= len`）。
    holes: u32,
}

impl<const N: usize> PortQueue<N> {
    /// 容量。
    pub const CAPACITY: usize = N;

    /// 空队列。
    pub const fn new() -> Self {
        const {
            assert!(N >= 1, "PortQueue capacity must be at least 1");
            assert!(N.is_power_of_two(), "PortQueue capacity must be a power of two");
        }
        Self { packets: [PortPacket::EMPTY; N], seq: [0; N], live: [false; N], head: 0, len: 0, holes: 0 }
    }

    #[inline]
    const fn mask() -> u32 {
        (N - 1) as u32
    }

    /// 容量。
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// 环里的包数（不含空洞）。
    #[inline]
    pub const fn len(&self) -> usize {
        (self.len - self.holes) as usize
    }

    /// 环里没有包。
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == self.holes
    }

    /// 物理占满：没有空洞可收时入队即拒（队首是空洞的话入队仍可能成）。
    #[inline]
    pub const fn is_full(&self) -> bool {
        self.len as usize == N
    }

    /// 环里的空洞数（被作废、尚未被出队走过的槽）。
    #[inline]
    pub const fn holes(&self) -> usize {
        self.holes as usize
    }

    /// 入队，返回这枚包的槽句柄。满则拒，队列不变。
    pub fn push(&mut self, packet: PortPacket) -> Result<PortSlot, QueueFull> {
        if self.len as usize == N {
            self.reclaim_leading_holes();
        }
        if self.len as usize == N {
            return Err(QueueFull);
        }
        let index = (self.head + self.len) & Self::mask();
        let i = index as usize;
        let seq = next_seq(self.seq[i]);
        self.seq[i] = seq;
        self.packets[i] = packet;
        self.live[i] = true;
        self.len += 1;
        debug_assert!(self.invariants_hold());
        Ok(PortSlot { index, seq })
    }

    /// 物理占满时把队首连续的空洞收回来（每个空洞一生只被收一次）。
    fn reclaim_leading_holes(&mut self) {
        debug_assert_eq!(self.len as usize, N);
        while self.len > 0 && !self.live[self.head as usize] {
            self.head = (self.head + 1) & Self::mask();
            self.len -= 1;
            self.holes -= 1;
        }
    }

    /// 队首第一枚活包的下标（跳过空洞，不推进 `head`）。
    fn first_live(&self) -> Option<u32> {
        let mut i = 0;
        while i < self.len {
            let index = (self.head + i) & Self::mask();
            if self.live[index as usize] {
                return Some(index);
            }
            i += 1;
        }
        None
    }

    /// 窥视队首（只读——先看后取的「看」）。
    pub fn front(&self) -> Option<&PortPacket> {
        Some(&self.packets[self.first_live()? as usize])
    }

    /// 队首活包的槽句柄。
    pub fn front_slot(&self) -> Option<PortSlot> {
        let index = self.first_live()?;
        Some(PortSlot { index, seq: self.seq[index as usize] })
    }

    /// 出队（先看后取的「取」），返回包与它生前的槽句柄。空则 `None`。
    pub fn pop(&mut self) -> Option<(PortPacket, PortSlot)> {
        loop {
            if self.len == 0 {
                debug_assert!(self.invariants_hold());
                return None;
            }
            let i = self.head as usize;
            let slot = PortSlot { index: self.head, seq: self.seq[i] };
            self.head = (self.head + 1) & Self::mask();
            self.len -= 1;
            if self.live[i] {
                self.live[i] = false;
                let packet = core::mem::replace(&mut self.packets[i], PortPacket::EMPTY);
                debug_assert!(self.invariants_hold());
                return Some((packet, slot));
            }
            self.holes -= 1;
        }
    }

    /// 句柄是否仍指着环里的一枚活包。
    #[inline]
    pub fn holds(&self, slot: PortSlot) -> bool {
        (slot.index as usize) < N && self.live[slot.index as usize] && self.seq[slot.index as usize] == slot.seq
    }

    /// 物理下标上若是一枚活包，返回它的句柄。
    #[inline]
    pub fn slot_at(&self, index: u32) -> Option<PortSlot> {
        if (index as usize) < N && self.live[index as usize] {
            Some(PortSlot { index, seq: self.seq[index as usize] })
        } else {
            None
        }
    }

    /// 按句柄读包；句柄过期返 `None`。
    pub fn get(&self, slot: PortSlot) -> Option<&PortPacket> {
        if self.holds(slot) {
            Some(&self.packets[slot.index as usize])
        } else {
            None
        }
    }

    /// 按句柄原地改写包（并进环里的未读包用）；句柄过期返 `None`。
    pub fn get_mut(&mut self, slot: PortSlot) -> Option<&mut PortPacket> {
        if self.holds(slot) {
            Some(&mut self.packets[slot.index as usize])
        } else {
            None
        }
    }

    /// 按句柄作废包（环里留空洞，不动别的包）。句柄过期返 `false`。
    pub fn void(&mut self, slot: PortSlot) -> bool {
        if !self.holds(slot) {
            return false;
        }
        let i = slot.index as usize;
        self.live[i] = false;
        self.packets[i] = PortPacket::EMPTY;
        self.holes += 1;
        debug_assert!(self.invariants_hold());
        true
    }

    /// 全部丢弃，返回丢弃的包数。此前发出的句柄全部过期。
    pub fn clear(&mut self) -> usize {
        let discarded = (self.len - self.holes) as usize;
        self.head = 0;
        self.len = 0;
        self.holes = 0;
        self.live = [false; N];
        discarded
    }

    /// 结构不变量：`head < N`、`len <= N`、`holes <= len`。
    #[inline]
    pub const fn invariants_hold(&self) -> bool {
        (self.head as usize) < N && (self.len as usize) <= N && self.holes <= self.len
    }
}

impl<const N: usize> Default for PortQueue<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn next_seq(cur: u32) -> u32 {
    let next = cur.wrapping_add(1);
    if next == 0 {
        1
    } else {
        next
    }
}

// ---- 端口状态机 ----

const NONE: u32 = u32::MAX;

/// 一枚绑定（私有：状态机的可变状态都在这里与 [`Port`] 的数组里）。
#[derive(Clone, Copy, Debug)]
struct Binding {
    /// 在世世代号（≥ 1）；0 = 空闲槽。
    gen: u32,
    /// 空闲槽：下一次发行的世代号。
    next_gen: u32,
    obj: u64,
    key: u64,
    signals: u64,
    mode: WaitMode,
    /// 环满时闩在绑定上的包（尚未入环）。
    pending: Option<PortPacket>,
    /// 边沿绑定在环里那枚未读包的句柄。
    inflight: Option<PortSlot>,
    /// 同一哈希桶的双向链（空闲时 `chain_next` 兼作空闲链）。
    chain_prev: u32,
    chain_next: u32,
    /// 背压闩队列的双向链：闩着包的绑定按触发序串起。
    latch_prev: u32,
    latch_next: u32,
}

/// `(对象, 键)` → 身份哈希桶号。`buckets` 须为 2 的幂（`Port` 的绑定表
/// 容量，编译期断言钉住）。
///
/// 同一身份恒同桶；不同身份尽量散开——桶数等于绑定表容量，链长期望
/// 不超过 1，重挂与按键取消因此是期望 O(1)。
#[inline]
pub fn identity_bucket(obj: u64, key: u64, buckets: usize) -> usize {
    debug_assert!(buckets.is_power_of_two() && buckets >= 1);
    let mut h = obj.wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ key.wrapping_mul(0xD6E8_FEB8_6659_FD93).rotate_left(29);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    (h as usize) & (buckets - 1)
}

/// 合并律（边沿合并）：并进一枚未读的包。`key` 与 `kind` 不动。
#[inline]
fn merge_into(packet: &mut PortPacket, trig: Trigger) {
    packet.signals |= trig.observed;
    if packet.status == 0 {
        packet.status = trig.status;
    }
    packet.payload = trig.payload;
}

/// `Port` 纯状态机：绑定表（`B` 枚）+ 环形就绪队列（`Q` 深）+ 背压闩 +
/// 关闭态。`Q`、`B` 须为 2 的幂（编译期断言）。
///
/// 未读包至多 `Q + B` 枚——环里 `Q` 枚，外加每枚在世绑定至多闩一枚。绑定
/// 表容量由 kernel 的端口类型定（设计只定了队列上限
/// [`PORT_QUEUE_DEPTH`]）。
#[derive(Clone, Debug)]
pub struct Port<const Q: usize, const B: usize> {
    queue: PortQueue<Q>,
    /// 环槽下标 → 拥有这枚未读包的绑定槽（`NONE` = 无主：单次包或用户包）。
    owners: [u32; Q],
    bindings: [Binding; B],
    /// 身份哈希桶 → 链首绑定槽。
    heads: [u32; B],
    free_head: u32,
    free_count: u32,
    retired_count: u32,
    live_count: u32,
    /// 背压闩队列：闩着包的绑定按触发序串成的链（链节是绑定槽自己的
    /// `latch_prev` / `latch_next`）。每枚在世绑定至多闩一枚包，链长恒不
    /// 超过在世绑定数；入链、出链都是 O(1)。
    latch_head: u32,
    latch_tail: u32,
    latch_len: u32,
    closed: bool,
    stats: PortStats,
}

impl<const Q: usize, const B: usize> Port<Q, B> {
    /// 就绪队列容量。
    pub const QUEUE_CAPACITY: usize = Q;
    /// 绑定表容量。
    pub const BINDING_CAPACITY: usize = B;

    /// 空端口（未关闭、无绑定、队列空）。
    pub fn new() -> Self {
        const {
            assert!(Q >= 1 && Q.is_power_of_two(), "Port queue capacity must be a power of two");
            assert!(B >= 1 && B.is_power_of_two(), "Port binding capacity must be a power of two");
        }
        Self {
            queue: PortQueue::new(),
            owners: [NONE; Q],
            bindings: core::array::from_fn(|i| Binding {
                gen: 0,
                next_gen: 1,
                obj: 0,
                key: 0,
                signals: 0,
                mode: WaitMode::Once,
                pending: None,
                inflight: None,
                chain_prev: NONE,
                chain_next: if i + 1 < B { (i + 1) as u32 } else { NONE },
                latch_prev: NONE,
                latch_next: NONE,
            }),
            heads: [NONE; B],
            free_head: 0,
            free_count: B as u32,
            retired_count: 0,
            live_count: 0,
            latch_head: NONE,
            latch_tail: NONE,
            latch_len: 0,
            closed: false,
            stats: PortStats::default(),
        }
    }

    // ---- 读面 ----

    /// 端口已关闭（此后的写操作一律拒）。
    #[inline]
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// 环里的就绪包数（不含闩着的）。
    #[inline]
    pub fn queue_len(&self) -> usize {
        self.queue.len()
    }

    /// 闩在绑定上、尚未入环的包数。
    #[inline]
    pub fn latched_len(&self) -> usize {
        self.latch_len as usize
    }

    /// 在世绑定数。
    #[inline]
    pub fn bindings_len(&self) -> u32 {
        self.live_count
    }

    /// 计数面。
    #[inline]
    pub fn stats(&self) -> PortStats {
        self.stats
    }

    /// 窥视队首（只读；先看后取的「看」）。
    #[inline]
    pub fn front(&self) -> Option<&PortPacket> {
        self.queue.front()
    }

    /// 这个号是否仍指一枚在世绑定。
    pub fn is_live(&self, id: BindingId) -> bool {
        self.live_index(id).is_some()
    }

    /// 按身份找在世绑定。
    pub fn find(&self, obj: u64, key: u64) -> Option<BindingId> {
        self.find_index(obj, key).map(|i| self.id_of(i))
    }

    /// 在世绑定的一览（槽位序；kernel 关闭端口时据此摘观察者节点）。
    pub fn live_bindings(&self) -> impl Iterator<Item = BindingInfo> + '_ {
        self.bindings.iter().enumerate().filter_map(|(i, b)| {
            if b.gen == 0 {
                return None;
            }
            Some(BindingInfo {
                id: BindingId { slot: i as u32, gen: b.gen },
                obj: b.obj,
                key: b.key,
                signals: b.signals,
                mode: b.mode,
                latched: b.pending.is_some(),
                queued: b.inflight.is_some(),
            })
        })
    }

    // ---- 写面 ----

    /// 挂一枚绑定：等 `obj` 的 `signals` 位，按 `mode` 投递。
    ///
    /// - 同一 `(obj, key)` 已在世且模式相同 → 只更新请求位，号不变
    ///   （[`BindOutcome::Reused`]）；模式不同 → [`BindError::ModeConflict`]。
    /// - `obj == 0` 或 `signals == 0` → [`BindError::Invalid`]。
    pub fn bind(&mut self, obj: u64, key: u64, signals: u64, mode: WaitMode) -> Result<BindOutcome, BindError> {
        if self.closed {
            return Err(BindError::Closed);
        }
        if obj == 0 || signals == 0 {
            return Err(BindError::Invalid);
        }
        if let Some(idx) = self.find_index(obj, key) {
            if self.bindings[idx].mode != mode {
                return Err(BindError::ModeConflict);
            }
            self.bindings[idx].signals = signals;
            return Ok(BindOutcome::Reused(self.id_of(idx)));
        }
        if self.free_head == NONE {
            return Err(BindError::NoFreeBinding);
        }
        let idx = self.free_head as usize;
        self.free_head = self.bindings[idx].chain_next;
        self.free_count -= 1;
        let gen = self.bindings[idx].next_gen;
        debug_assert!((1..=BINDING_GEN_MAX).contains(&gen));
        {
            let b = &mut self.bindings[idx];
            b.gen = gen;
            b.obj = obj;
            b.key = key;
            b.signals = signals;
            b.mode = mode;
            b.pending = None;
            b.inflight = None;
        }
        self.link_head(identity_bucket(obj, key, B), idx);
        self.live_count += 1;
        self.check();
        Ok(BindOutcome::New(self.id_of(idx)))
    }

    /// 取消一枚绑定（单赢家律：赢了返 `Cancelled`，之后这一枚绑定不再
    /// 产生任何包；输了返 `NotFound`，说明它已触发入环、已被取消或槽位
    /// 已易主）。
    pub fn cancel(&mut self, id: BindingId) -> CancelOutcome {
        if self.closed {
            return CancelOutcome::Closed;
        }
        let Some(idx) = self.live_index(id) else {
            return CancelOutcome::NotFound;
        };
        self.detach(idx);
        self.check();
        CancelOutcome::Cancelled
    }

    /// 按身份取消（找得到就是 `cancel` 的 O(1) 合一形）。
    pub fn cancel_key(&mut self, obj: u64, key: u64) -> CancelOutcome {
        if self.closed {
            return CancelOutcome::Closed;
        }
        match self.find_index(obj, key) {
            Some(idx) => {
                self.detach(idx);
                self.check();
                CancelOutcome::Cancelled
            }
            None => CancelOutcome::NotFound,
        }
    }

    /// 对象信号跃迁时对一枚绑定定点投递（kernel 侧遍历目标对象的观察者
    /// 链逐枚调）。
    pub fn fire(&mut self, id: BindingId, trig: Trigger) -> FireOutcome {
        if self.closed {
            return FireOutcome::Closed;
        }
        let Some(idx) = self.live_index(id) else {
            return FireOutcome::Stale;
        };
        if !wait_hit(trig.observed, self.bindings[idx].signals) {
            return FireOutcome::NoHit;
        }
        let mode = self.bindings[idx].mode;
        // 1) 闩着的包：并进去。
        if let Some(p) = self.bindings[idx].pending.as_mut() {
            merge_into(p, trig);
            self.stats.merged += 1;
            self.check();
            return FireOutcome::Merged;
        }
        // 2) 边沿绑定在环里的未读包：原地并。句柄对不上是防御面——当作
        //    没有未读包，走新包一支。
        if let Some(slot) = self.bindings[idx].inflight {
            match self.queue.get_mut(slot) {
                Some(p) => {
                    merge_into(p, trig);
                    self.stats.merged += 1;
                    self.check();
                    return FireOutcome::Merged;
                }
                None => {
                    self.bindings[idx].inflight = None;
                    if self.owners[slot.index as usize] == idx as u32 {
                        self.owners[slot.index as usize] = NONE;
                    }
                }
            }
        }
        // 3) 新包：压自己；没位置就闩在自己身上。这里不先补进——闩着的包
        //    存在时环必是满的（补进点只有出队与取消两处，见 `refill`）。
        let packet = PortPacket {
            key: self.bindings[idx].key,
            signals: trig.observed,
            kind: mode.packet_kind(),
            status: trig.status,
            payload: trig.payload,
        };
        match self.queue.push(packet) {
            Ok(slot) => {
                self.stats.fired += 1;
                match mode {
                    WaitMode::Once => self.consume(idx),
                    WaitMode::Edge => {
                        self.owners[slot.index as usize] = idx as u32;
                        self.bindings[idx].inflight = Some(slot);
                    }
                }
                self.check();
                FireOutcome::Delivered
            }
            Err(QueueFull) => {
                self.bindings[idx].pending = Some(packet);
                self.latch_push(idx);
                self.stats.latched += 1;
                self.check();
                FireOutcome::Latched
            }
        }
    }

    /// 注入一枚用户包（[`PortPacket::user`]）。环满即拒——没有绑定可闩。
    pub fn inject(&mut self, key: u64, payload: u64) -> Result<(), InjectError> {
        if self.closed {
            return Err(InjectError::Closed);
        }
        // 不先补进：闩着的包存在时环必是满的，这一压本来就会拒。
        match self.queue.push(PortPacket::user(key, payload)) {
            Ok(_) => {
                self.stats.injected += 1;
                self.check();
                Ok(())
            }
            Err(QueueFull) => Err(InjectError::Full),
        }
    }

    /// 收割一枚包（先看后取的「取」）。闩着的包在让出的位置上按序补进环。
    pub fn pop(&mut self) -> Option<PortPacket> {
        let (packet, slot) = self.queue.pop()?;
        let owner = core::mem::replace(&mut self.owners[slot.index as usize], NONE);
        if owner != NONE && self.bindings[owner as usize].inflight == Some(slot) {
            self.bindings[owner as usize].inflight = None;
        }
        self.stats.popped += 1;
        self.refill();
        self.check();
        Some(packet)
    }

    /// 关闭：摘掉全部绑定、丢弃全部包，此后一切写操作拒、读面皆空。
    /// 重复关闭返全零回执。
    pub fn close(&mut self) -> CloseReport {
        let mut report = CloseReport::default();
        if self.closed {
            return report;
        }
        for idx in 0..B {
            if self.bindings[idx].gen != 0 {
                if self.bindings[idx].pending.is_some() {
                    report.latched_dropped += 1;
                }
                self.detach_inner(idx);
                report.bindings_detached += 1;
            }
        }
        let discarded = self.queue.clear();
        self.stats.discarded += discarded as u64;
        report.packets_discarded = discarded as u32;
        self.owners = [NONE; Q];
        debug_assert_eq!((self.latch_head, self.latch_tail, self.latch_len), (NONE, NONE, 0));
        self.closed = true;
        self.check();
        report
    }

    /// 深度自检：把本模块的不变量逐条走一遍（O(`Q + B`)，给 ktest 与宿主
    /// 随机对拍用；热路径上只有常数项断言 `check`）。
    pub fn audit(&self) -> Result<(), &'static str> {
        if !self.cheap_invariants_hold() {
            return Err("cheap invariants");
        }
        // ① 身份链：每枚在世绑定从自己的桶出发恰可达一次，双向链接自洽。
        let mut seen = [false; B];
        for h in 0..B {
            let mut cur = self.heads[h];
            let mut prev = NONE;
            let mut hops = 0usize;
            while cur != NONE {
                let i = cur as usize;
                if i >= B || hops > B {
                    return Err("identity chain out of range");
                }
                let b = self.bindings[i];
                if b.gen == 0 {
                    return Err("free slot on identity chain");
                }
                if identity_bucket(b.obj, b.key, B) != h {
                    return Err("binding on wrong bucket");
                }
                if b.chain_prev != prev {
                    return Err("identity chain prev mismatch");
                }
                if seen[i] {
                    return Err("binding reachable twice");
                }
                seen[i] = true;
                prev = cur;
                cur = b.chain_next;
                hops += 1;
            }
        }
        let mut live = 0usize;
        for i in 0..B {
            let b = &self.bindings[i];
            if seen[i] != (b.gen != 0) {
                return Err("live binding not on its chain");
            }
            if b.gen != 0 {
                live += 1;
                if b.obj == 0 || b.signals == 0 {
                    return Err("live binding with zero obj or signals");
                }
                if b.pending.is_some() && b.inflight.is_some() {
                    return Err("binding both latched and in flight");
                }
            }
        }
        if live != self.live_count as usize {
            return Err("live count");
        }
        // ② 空闲链。
        let mut cur = self.free_head;
        let mut free = 0usize;
        while cur != NONE {
            if cur as usize >= B || free > B {
                return Err("free list out of range");
            }
            if self.bindings[cur as usize].gen != 0 {
                return Err("live slot on free list");
            }
            free += 1;
            cur = self.bindings[cur as usize].chain_next;
        }
        if free != self.free_count as usize {
            return Err("free count");
        }
        if live + free + self.retired_count as usize != B {
            return Err("slot accounting");
        }
        // ③ 环槽主属：有主的活包，主人是边沿绑定且未读句柄恰指回它。
        for i in 0..Q {
            let owner = self.owners[i];
            if owner == NONE {
                continue;
            }
            let Some(slot) = self.queue.slot_at(i as u32) else {
                return Err("owner on a dead ring slot");
            };
            let o = owner as usize;
            if o >= B
                || self.bindings[o].gen == 0
                || self.bindings[o].mode != WaitMode::Edge
                || self.bindings[o].inflight != Some(slot)
            {
                return Err("owner does not point back");
            }
        }
        // ④ 边沿绑定的未读包都在环里，且主属指回自己。
        for i in 0..B {
            if let Some(slot) = self.bindings[i].inflight {
                if !self.queue.holds(slot) {
                    return Err("in-flight handle expired");
                }
                if self.owners[slot.index as usize] != i as u32 {
                    return Err("in-flight packet not owned by its binding");
                }
            }
        }
        // ⑤ 闩队列：闩着包的在世绑定按触发序串成一条链，每枚恰在链上一次。
        let mut marks = [false; B];
        let mut cur = self.latch_head;
        let mut prev = NONE;
        let mut hops = 0usize;
        while cur != NONE {
            let i = cur as usize;
            if i >= B || hops > B {
                return Err("latch chain out of range");
            }
            let b = &self.bindings[i];
            if b.gen == 0 || b.pending.is_none() {
                return Err("latch chain node without a latched packet");
            }
            if b.latch_prev != prev || marks[i] {
                return Err("latch chain link mismatch or duplicate");
            }
            marks[i] = true;
            prev = cur;
            cur = b.latch_next;
            hops += 1;
        }
        if prev != self.latch_tail {
            return Err("latch tail mismatch");
        }
        let mut latched = 0usize;
        for i in 0..B {
            let is_latched = self.bindings[i].gen != 0 && self.bindings[i].pending.is_some();
            if is_latched != marks[i] {
                return Err("latched binding missing from the latch chain");
            }
            latched += is_latched as usize;
        }
        if latched != self.latch_len as usize {
            return Err("latch length");
        }
        // ⑥ 有包闩着 ⟹ 环收不下新包，且队首有活包可收割。
        if self.latched_len() > 0 {
            let mut probe = self.queue.clone();
            if probe.push(PortPacket::EMPTY).is_ok() {
                return Err("latched packets while the ring can still take one");
            }
            if self.queue.len() == 0 {
                return Err("latched packets but nothing to harvest");
            }
        }
        // ⑦ 关闭态清场。
        if self.closed
            && (self.live_count != 0 || !self.queue.is_empty() || self.latch_len != 0 || self.owners.iter().any(|&o| o != NONE))
        {
            return Err("closed port not empty");
        }
        Ok(())
    }

    // ---- 内部机械 ----

    /// 常数项不变量（每次写操作后 `debug_assert`）：环结构、槽位记账、
    /// 守恒式。
    #[inline]
    fn cheap_invariants_hold(&self) -> bool {
        if !self.queue.invariants_hold() {
            return false;
        }
        if self.live_count + self.free_count + self.retired_count != B as u32 {
            return false;
        }
        if self.latch_len > B as u32 {
            return false;
        }
        let s = &self.stats;
        s.fired + s.injected == s.popped + s.voided + s.discarded + self.queue.len() as u64
    }

    #[inline]
    fn check(&self) {
        debug_assert!(self.cheap_invariants_hold());
    }

    #[inline]
    fn live_index(&self, id: BindingId) -> Option<usize> {
        let idx = id.slot as usize;
        if id.gen != 0 && idx < B && self.bindings[idx].gen == id.gen {
            Some(idx)
        } else {
            None
        }
    }

    #[inline]
    fn id_of(&self, idx: usize) -> BindingId {
        BindingId { slot: idx as u32, gen: self.bindings[idx].gen }
    }

    /// 按身份找在世绑定的槽。跳数封顶是防御面：链坏了也不死循环。
    fn find_index(&self, obj: u64, key: u64) -> Option<usize> {
        let mut cur = self.heads[identity_bucket(obj, key, B)];
        let mut hops = 0usize;
        while cur != NONE && hops <= B {
            let i = cur as usize;
            if i >= B {
                break;
            }
            if self.bindings[i].obj == obj && self.bindings[i].key == key {
                debug_assert_ne!(self.bindings[i].gen, 0);
                return Some(i);
            }
            cur = self.bindings[i].chain_next;
            hops += 1;
        }
        None
    }

    /// 挂到桶 `h` 的链首。
    fn link_head(&mut self, h: usize, idx: usize) {
        let first = self.heads[h];
        self.bindings[idx].chain_prev = NONE;
        self.bindings[idx].chain_next = first;
        if first != NONE {
            self.bindings[first as usize].chain_prev = idx as u32;
        }
        self.heads[h] = idx as u32;
    }

    /// 从身份链上摘下。
    fn unlink_chain(&mut self, idx: usize) {
        let (prev, next) = (self.bindings[idx].chain_prev, self.bindings[idx].chain_next);
        if prev == NONE {
            self.heads[identity_bucket(self.bindings[idx].obj, self.bindings[idx].key, B)] = next;
        } else {
            self.bindings[prev as usize].chain_next = next;
        }
        if next != NONE {
            self.bindings[next as usize].chain_prev = prev;
        }
        self.bindings[idx].chain_prev = NONE;
        self.bindings[idx].chain_next = NONE;
    }

    /// 释放槽：世代加一后回空闲链；世代耗尽的槽退役，永不再发行。
    fn release_slot(&mut self, idx: usize) {
        let b = &mut self.bindings[idx];
        debug_assert_ne!(b.gen, 0);
        if b.gen >= BINDING_GEN_MAX {
            b.gen = 0;
            b.next_gen = 0;
            b.obj = 0;
            b.key = 0;
            b.signals = 0;
            b.chain_prev = NONE;
            b.chain_next = NONE;
            b.latch_prev = NONE;
            b.latch_next = NONE;
            self.retired_count += 1;
        } else {
            b.gen = 0;
            b.next_gen += 1;
            b.obj = 0;
            b.key = 0;
            b.signals = 0;
            b.chain_prev = NONE;
            b.chain_next = self.free_head;
            b.latch_prev = NONE;
            b.latch_next = NONE;
            self.free_head = idx as u32;
            self.free_count += 1;
        }
        self.live_count -= 1;
    }

    /// 单次绑定入环即摘除（入环即定局）。
    fn consume(&mut self, idx: usize) {
        self.bindings[idx].pending = None;
        self.bindings[idx].inflight = None;
        self.unlink_chain(idx);
        self.release_slot(idx);
    }

    /// 摘掉一枚绑定：追回闩着的包、作废环里的未读包、出链、释放槽。
    fn detach_inner(&mut self, idx: usize) {
        if self.bindings[idx].pending.take().is_some() {
            self.latch_unlink(idx);
            self.stats.latched_dropped += 1;
        }
        if let Some(slot) = self.bindings[idx].inflight.take() {
            self.owners[slot.index as usize] = NONE;
            if self.queue.void(slot) {
                self.stats.voided += 1;
            }
        }
        self.unlink_chain(idx);
        self.release_slot(idx);
    }

    /// 取消路径：摘掉之后补进——作废可能刚让出队首的位置。
    fn detach(&mut self, idx: usize) {
        self.detach_inner(idx);
        self.refill();
    }

    /// 把闩着的包按触发序补进环，直到闩队列空或环收不下。
    ///
    /// 补进点只有两处——出队之后（[`Self::pop`]）与取消之后
    /// （[`Self::detach`]）：只有它们会让出位置。补完即是不动点：闩着的
    /// 包存在 ⟹ 环收不下新包（[`Self::audit`] 第 ⑥ 条钉板），所以触发
    /// 与注入直接压，新包永远排在闩着的包后面。
    fn refill(&mut self) {
        while self.latch_len > 0 {
            let head = self.latch_head;
            if head == NONE {
                debug_assert!(false, "latch chain length without a head");
                break;
            }
            let idx = head as usize;
            let packet = match self.bindings[idx].pending {
                Some(p) => p,
                None => break, // 链节必带包（audit 钉板）；防御面不越界
            };
            let mode = self.bindings[idx].mode;
            match self.queue.push(packet) {
                Ok(slot) => {
                    self.latch_unlink(idx);
                    self.stats.fired += 1;
                    match mode {
                        WaitMode::Once => self.consume(idx),
                        WaitMode::Edge => {
                            self.bindings[idx].pending = None;
                            self.owners[slot.index as usize] = idx as u32;
                            self.bindings[idx].inflight = Some(slot);
                        }
                    }
                }
                Err(QueueFull) => break,
            }
        }
    }

    /// 接到闩队列尾（触发序）。
    #[inline]
    fn latch_push(&mut self, idx: usize) {
        debug_assert_eq!((self.bindings[idx].latch_prev, self.bindings[idx].latch_next), (NONE, NONE));
        self.bindings[idx].latch_prev = self.latch_tail;
        self.bindings[idx].latch_next = NONE;
        if self.latch_tail != NONE {
            self.bindings[self.latch_tail as usize].latch_next = idx as u32;
        } else {
            self.latch_head = idx as u32;
        }
        self.latch_tail = idx as u32;
        self.latch_len += 1;
    }

    /// 从闩队列摘下（取消追回，或补进环之后）。
    #[inline]
    fn latch_unlink(&mut self, idx: usize) {
        let (prev, next) = (self.bindings[idx].latch_prev, self.bindings[idx].latch_next);
        if prev != NONE {
            self.bindings[prev as usize].latch_next = next;
        } else {
            debug_assert_eq!(self.latch_head, idx as u32);
            self.latch_head = next;
        }
        if next != NONE {
            self.bindings[next as usize].latch_prev = prev;
        } else {
            debug_assert_eq!(self.latch_tail, idx as u32);
            self.latch_tail = prev;
        }
        self.bindings[idx].latch_prev = NONE;
        self.bindings[idx].latch_next = NONE;
        self.latch_len -= 1;
    }
}

impl<const Q: usize, const B: usize> Default for Port<Q, B> {
    fn default() -> Self {
        Self::new()
    }
}

// host 钉板分文件（wqmatch 的 keyroute_tests 同款）：状态机与它的对拍模型
// 各留一件。
#[cfg(test)]
#[path = "port_tests.rs"]
mod port_tests;
