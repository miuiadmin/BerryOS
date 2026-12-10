//! Channel 端点对（3-4b；`IPC设计.md` §2 同步端点、能力模型 §3）。
//!
//! v1 语义 = **非阻塞有界队列**（syscall 主体经段级 preempt_disable 包络维持不可抢占（G3 全抢占后非天然性质）→ 无阻塞路径）：
//! - `send`：门控 RIGHT_SEND，消息压**对端**队列；满 → -EBUSY；
//! - `recv`：门控 RIGHT_RECV，从**本端**队列弹；空 → -EAGAIN；
//!   ——send/recv 本身 v1 恒非阻塞；**阻塞等空/满走 `object_wait_one`**
//!   （4-2 起支持 Channel：READABLE=本端队列非空 / WRITABLE=对端队列未满，
//!   内核派生位——send 成功唤醒对端 READABLE 等待者、recv 成功唤醒对端
//!   WRITABLE 等待者，见 syscall.rs 两唤醒点）；
//! - 消息 = inline 字节（≤[`CHAN_MSG_MAX`]）+ handle 令牌（≤[`CHAN_HND_MAX`]，
//!   发送方 `take` 出表、接收方 `insert_ref` 入表——能力随消息迁移，能力模型 §4）。
//!
//! **对端互钉**：两端各持对端 `NonNull<ObjRef>` 且构造即 `retain`（不钉 = 对端
//! 先关后本端 send 走 peer = use-after-free）。互钉语义保留至终局（对端指针
//! 有效性仍由钉保到 DEAD 标记落定）。
//!
//! **终局态（last-one-out-frees——通道令牌永生根治刀，2026-11-23）**：v1 旧
//! 政策「互钉成环 → 两端 handle 全关也永不销毁 + 消息内未收割 handle 令牌
//! 随队列永不释放」使死通道滞留令牌 immortal（进程死亡每轮恰一枚 RELEASE
//! 回程别名滞留死通道队列 → 表面 VMO refs 永不归零 → ~469 页/轮泄漏的根因，
//! 侦查 wf_2b9c0e72 定谳）。新语义 = **表面归还是进程死亡的三级结构性后果**：
//! ①端点对外引用（表柄/睡眠钉/在途令牌——互钉之外的一切）归零 → 标 DEAD
//! （睡眠钉 = 等待与 pager 供给面上跨睡眠 retain 的那枚引用，醒来出口与群杀
//! 代放钩子都经 [`release_with_note`] 放它。对端 send 见 DEAD 得 -EBADSTATE
//! ——ABI §8.2 现役码复用，能复用就不添号；本模块头旧注预撰的「v3 DEAD
//! 检测」由此提前落地为 send 单面）；②第二端点
//! 也归零（或已 DEAD 端点的对端归零——对端是否归零**直接以 refcount 判**，
//! 不依赖对端恰好经过被钩递减面）→ **双队列排空**：逐消息 `ObjRef::release`
//! 其 handle 令牌（这正是令牌释放面——释放后 VMO refs 归零触发既有
//! `Vmo::Drop` 还帧，全链零手工路径；仍被映射或 demand 登记中的独体 VMO
//! 令牌例外——移交 `handle.rs` 孤儿表，其 Vmar 清账后由重扫放行，2026-11-24）；
//! ③拆环销毁两端。递减钩子四面：
//! [`HandleTable::close`] / [`HandleTable::drain`] phase-2 / 睡眠钉放钉
//! （等待与供给面的醒来出口、群杀两臂与自退尾的代放钩子——唯一调用方是
//! kernel 侧 `release_one_sleep_pin`）/ 在途令牌释放
//! （[`release_msg_tokens`]——排空逐枚 release 后 `before == 2` 即探终局；
//! 2026-12-07 补记，此前漏列）（[`note_refs_released`] /
//! [`release_with_note`]——全核 channel 端点 refs 递减面闭环，别的 release
//! 位只落 Process/Thread/Vmar/Vmo/Token）。级联收口是迭代的
//! （[`endgame_cascade`]：排空里赢到的下一对进待办栈，栈深恒定；此前
//! 「赢单即递归」，链深即内核栈深——2026-12-10）。
//! wait 面 `PEER_CLOSED`（ipc-core 首刀翻正，2026-12-07）：判定律已单源落
//! `berry_chanface::peerwait`——对端存活性证书 `peer_open_of`（refcount > 1，
//! 不读 `dead` 位）、位掩码投影 `chan_signals_of`（对端关 ⇒ `WRITABLE` 恒假 +
//! `PEER_CLOSED` 置位，`READABLE` 仍随残余消息）、终局满足判
//! `chan_wait_satisfied`（只等 `READABLE` 的也醒——零掩码守卫保纯睡形）、
//! `wait_many` 最前命中 `first_satisfied`、终局唤醒掩码 `PEER_CLOSED_WAKE_ALL`。
//! 内核尚无消费者：`syscall.rs` `signal_state` Channel 臂至今只报
//! READABLE|WRITABLE（死端仍报可写，与 send 的 -EBADSTATE 自相矛盾）、重验
//! 循环只认位相交、`endpoint_edge` 置 DEAD 后不唤醒幸存端等待者——对端 DEAD
//! 后等 READABLE 的等待者仍靠 deadline 自赎。接线（幸存端读面
//! `peer_open()` = `peer_open_of(peer.refcount())` + 三处消费点）随
//! PEER_CLOSED 入 `tools/abi.toml` 的 owner 裁决（[死通道错误码与对端关闭
//! 目标语义](../../.agents/notes/proposed/2026-11-24-死通道错误码与对端关闭目标语义.md)）。
//! **接线前置条件**（不得单落等待面）：终局位单调 + 等待 poll-first ⇒ 接线后
//! 死通道上既有 `recv → wait(READABLE)` 循环（`sys_channel_recv` 对空的死端
//! 仍返 -EAGAIN）立即且永远 `wait` 返 0——忙等、deadline 不可达；接线那一刀
//! 必须同刀落 `channel_recv` 环空且对端 DEAD 的死通道错误码（规格「环空后
//! 返回 DEAD」）或清偿全部 `SIGNAL_READABLE` 等待点（`berry_chanface::peerwait`
//! 模块注记档）。
//!
//! PI 捐赠（4-3b `kernel/src/pi.rs`）与 send 侧 fastpath/slowpath 分层（4-4
//! `sys_channel_send` 尾部 fork）已落地——本文件只做端点/消息本体，分层决策
//! 在调用方。

use crate::handle::{ObjRef, Rights};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::Cell;
use core::ptr::NonNull;

// W3-Q9：界常量与队列资格判单源迁 berry-chanface（判据纯函数面，host
// 可测钉板）；本文件 re-export 保持 crate 内路径稳定（hdlface 同款纪律）。
// W3-Q49：冻结面配对判与队列序守卫单源迁 freeze 模块（mark/clear 资格 +
// push/pop/push_front 不变量）；物理 retain/release 与存储机械留壳。
// W3-Q95：定容环形机械单源迁 ring 模块（槽映射/步进/不变量判），本文件
// 消费同一函数组驱动 Box<[Message; DEPTH]> 存储（02 号机会三刀 a）。
pub use berry_chanface::{
    clear_frozen_ok, mark_frozen_ok, pop_ok, push_front_ok, push_ok,
    queue_full_of, queue_readable, ring_next_head, ring_ok, ring_slot_of,
    ring_tail_of, CHAN_DEPTH, CHAN_HND_MAX, CHAN_MSG_MAX,
};

/// 单条消息 inline 字节上限（IPC设计 §2：内联载荷 ≤256B；更大走共享 VMO）。
/// **单源 = berry-chanface（W3-Q9 迁出）**——本文件 re-export（上方 pub use）
/// 保 crate 内外路径稳定；沿革注记随源在 chanface。
/// 单条消息随行 handle 上限（ABI §8.3 send/recv 数组界）。T-1：4→6——
/// berry-exec env 块 gift 扩至 6 位；A2-3：6→8——bsh arm 三 extras
/// （rootfs/fs/netd 端）+ base 2 + T-1 自描述对 2 = env 块 7 位（首跑实抓：
/// nhandles=7 > 6 → send -EINVAL → spawn 链 trap 自陷 svcmgr）；libc
/// `io.rs` 收窗与 ktest H3 超限样本同步 8/9 口径。
/// 每端收件队列深度（有界性 = send -EBUSY 的来源）。

/// 一条消息：inline 字节 + 迁移中的 handle 令牌（`take` 出表、未入新表——
/// 引用计数随令牌走，`insert_ref` 不动 refs）。**定长内联**（3b3 审查 H2 try
/// 化）：曾为双 `Box`（bytes/handles 各一分配且在 take **之后**构造——EL0 可
/// 触发 OOM abort 于迁移中途）；内联后 send/recv 全链零分配（队列容量由
/// [`ChannelEnd::try_unpaired`] 预储，push/push_front 不再增长）。多余槽位以
/// dangling 占位，仅前 `nbytes`/`nhandles` 项有效。
pub struct Message {
    pub bytes: [u8; CHAN_MSG_MAX],
    pub nbytes: usize,
    pub handles: [(NonNull<ObjRef>, Rights); CHAN_HND_MAX],
    pub nhandles: usize,
    /// 4-3c intent 消息头（`IPC设计.md` §2：内核可见元数据槽，ADR #42）：
    /// send 侧快照发送者 `intent_effective`、recv 侧结算——用户不可见不传参，
    /// 纯内核随行数据（recv ABI 不回写）。
    pub meta: berry_sched::intent::MsgIntent,
    /// 1.1/S4：受益者付费记账头（`docs/调点调度-v1.1.md` §7.5）——
    /// send 侧快照发送者域 ID（= Process ObjRef 地址 = `Task.pinned`），
    /// recv 侧可读（S4 只记不罚）。`charged_ns` 预留（S5 消费）。
    pub billing: MsgBilling,
}

/// 1.1/S4：消息记账头（内核可见，用户不传参不回写——同 MsgIntent 模式）。
#[derive(Clone, Copy, Debug, Default)]
pub struct MsgBilling {
    /// 发送者域 ID（= Process ObjRef 地址；0 = 内核任务/无归属）。
    pub domain_id: u64,
    /// 本消息已记账 CPU 时长（ns；S5 起 server 侧填充——S4 恒 0）。
    #[allow(dead_code)] // S5 起消费（server 侧 CPU 时长记域）
    pub charged_ns: u64,
    /// v2 协议标签：0 = 未标注（默认——v1 全部计费，含 reply 误设已知局限）
    /// / 1 = 请求（recv 侧设计费区间）/ 2 = 回复（recv 侧**跳过**计费——
    /// 修 client recv reply 误设起点）。发送者经 `channel_send` flags 标注。
    pub msg_type: u8,
}

/// `MsgBilling.msg_type` 值。
pub const MSG_BILLING_UNSPECIFIED: u8 = 0;
pub const MSG_BILLING_REQUEST: u8 = 1;
pub const MSG_BILLING_REPLY: u8 = 2;

impl Message {
    /// 空消息（零分配）。
    pub fn new() -> Self {
        Self {
            bytes: [0; CHAN_MSG_MAX],
            nbytes: 0,
            handles: [(NonNull::dangling(), 0); CHAN_HND_MAX],
            nhandles: 0,
            meta: berry_sched::intent::MsgIntent::default(),
            billing: MsgBilling::default(),
        }
    }
}

/// channel 端点（`channel_create` 一次建一对，两端的 `peer` 互指）。
pub struct ChannelEnd {
    /// 对端对象（`pair` 配对时置 `Some` 并互钉 retain；出生 = `None`——**Drop 只
    /// 在 Some 时 release**，未配对端点可安全销毁：create 第二端入表失败的回滚
    /// close 走 None 分支，不碰任何指针）。
    peer: Option<NonNull<ObjRef>>,
    /// 本端收件队列（对端 send 压这里；本端 recv 从这里弹）。
    ///
    /// W3-Q95（02 号机会三刀 a）：`Vec<Message>` → 定容环形
    /// `Box<[Message; CHAN_DEPTH]>` + head/len。旧形 pop `remove(0)`/
    /// 回滚 `insert(0)` 是队首 O(n) memmove——3b3 H2 定长内联后 Message
    /// ≈440B，满队 recv 一次搬 ~3.1KB；环形化后三机械全 O(1) 槽步进。
    /// **序语义逐位等价**（chanface ring 模块 Vec 对拍钉板）：pop 头出、
    /// push 尾进、push_front 复原名。容量/READABLE 判据（W3-Q9）与序
    /// 守卫（W3-Q49）全吃 len，消费面零改动。tail 不另存（经
    /// `ring_tail_of(head, len)` 导出）——可漂移状态少一份。
    queue: Box<[Message; CHAN_DEPTH]>,
    /// 环形头槽（pop 端；`ring_ok` 不变量：恒 < DEPTH）。
    head: usize,
    /// 在队元素数（容量门/READABLE/序守卫的单源计数）。
    qlen: usize,
    /// 4-3c opt-out（五件套之 4，QNX `_NTO_CHF_FIXED_PRIORITY` 等价）：
    /// `channel_create` options bit0——置位端 recv **不结算 intent**（固定优先级
    /// server 逃生门）。对称建对 API 下「通道级」语义 = 两端同置、双向皆不传播。
    no_intent: bool,
    /// AM-1.5 wake-pending 冻结属主标：持有本端（接收侧）handle 的进程被
    /// `process_suspend` 全冻时指向该 Process ObjRef（**retain 配平**——freeze
    /// 枚举打标时 +1，thaw 清标/端点 Drop 防御面 -1）。设计意图（AM 设计
    /// 「IPC × 冻结」Q1 裁决）：send 热路径免**反查属主**——非冻结态恒 None，
    /// send 只加一次本位测试分支（非冻结零额外成本）；置位后 send 照常入队
    /// （消息不丢弃），另触发 wake-pending 通知（`sys_channel_send` 尾）。
    /// 冻进程任务全冻 ⇒ 表不可变 ⇒ 冻端点不可能先于 thaw 销毁（Drop 防御面
    /// 仅为 retain 配平纪律）。共享端点（dup/迁移跨表）归**首冻结主**——
    /// v1 单主形，多冻结主共享端点的次主通知面是已知保守缺口（消息仍排队，
    /// 只是次主 token 持有者不被这一跳唤醒）。
    frozen_owner: Option<NonNull<ObjRef>>,
    /// Lock Model #62 Wave 2A：无全局锁通道双端终局原子仲裁器（单源 `berry_chanface::EndgameCoord`），
    /// 替代普通 `dead: bool`——通过 `SeqCst` 栅栏与规范低址端单点 CAS，确保 BKL 拆解后双核并发
    /// 关闭同一通道对零 double-free、零泄漏。
    endgame: berry_chanface::EndgameCoord,
    /// 在途令牌数：**本端点的**令牌有几枚正压在收件队列里（任意端点的队列，
    /// 含本端自己的——对端把本端的句柄发回来，令牌就落进本端队列）。进出队列
    /// 的加减全在本类型的四个队列方法里（[`Self::push`] / [`Self::push_front`]
    /// 入、[`Self::pop`] 出、[`Self::push_tail_commit`] 入），调用方不用动。
    ///
    /// 不变量：每枚在途令牌恒占本端 1 引用 ⇒ `refs ≥ 1 + inflight`（互钉另
    /// 算）；推论「refs==1 ⟹ inflight==0」，由 [`claim_edge`] 的 debug 断言
    /// 钉住。本刀只记账不判决——判决（外部引用数 = refs − 互钉 − 在途）是
    /// 成环回收落地的那一刀。
    ///
    /// 取 `Cell`：令牌可能就是队列主人自己，计数只经共享引用改，不另起
    /// `&mut`（本类型带裸指针本就 `!Sync`，`Cell` 不改 Send/Sync 面）。
    inflight: Cell<usize>,
}

impl ChannelEnd {
    pub fn try_unpaired(no_intent: bool) -> Option<Self> {
        let queue = crate::heap::try_box(core::array::from_fn(|_| Message::new()))?;
        Some(Self {
            peer: None,
            queue,
            head: 0,
            qlen: 0,
            no_intent,
            frozen_owner: None,
            endgame: berry_chanface::EndgameCoord::new(),
            inflight: Cell::new(0),
        })
    }

    /// 消息随行的通道端点令牌记入 / 记出在途数（`up`：入队 +1，出队 −1）；
    /// 非通道令牌（VMO/Event/…）不计。
    ///
    /// # Safety
    /// `msg` 里的通道令牌须是活对象：入队时随 `take` 带着引用，出队后仍归
    /// 消息独占（收进表或压回队列才放手）。令牌可能就是调用它的那个端点
    /// 自己（对端把本端句柄发回来）——这里只经共享引用改 `Cell`，调用点把
    /// 对 `self` 字段的本征读写先做完再调，两边不撞独占。
    unsafe fn note_tokens(msg: &Message, up: bool) {
        for h in msg.handles[..msg.nhandles].iter() {
            // SAFETY: 见函数契约（令牌活）。
            if let Some(end) = unsafe { (*h.0.as_ptr()).obj.as_channel() } {
                let n = end.inflight.get();
                debug_assert!(up || n > 0, "channel: 在途令牌出队下溢");
                end.inflight.set(if up { n + 1 } else { n - 1 });
            }
        }
    }

    /// 终局态读面（原子 `Acquire` 读，send 目的端探针——对端 DEAD → -EBADSTATE）。
    #[inline]
    pub fn dead(&self) -> bool {
        self.endgame.is_dead()
    }

    /// AM-1.5 冻结属主标（send 热路径唯一新增分支的测试位；`None` = 未冻结）。
    pub fn frozen_owner(&self) -> Option<NonNull<ObjRef>> {
        self.frozen_owner
    }

    /// AM-1.5：打冻结属主标。**幂等**——已标（他主或同主）返 `false` 不重复
    /// retain（同表 duplicate 别名 / 跨进程共享端点归首冻结主，见字段注）。
    /// 判据单源 = [`berry_chanface::mark_frozen_ok`]（W3-Q49——owner 以
    /// 指针值投影，幂等/异主拒同臂钉板）。retain 配平点：[`Self::clear_frozen`]
    /// 与本类型 Drop 防御面。
    pub fn mark_frozen(&mut self, owner: NonNull<ObjRef>) -> bool {
        if !mark_frozen_ok(self.frozen_owner.map(|o| o.as_ptr() as u64)) {
            return false;
        }
        self.frozen_owner = Some(owner);
        // SAFETY: owner = 调用方（freeze 枚举）持有的在表 Process ObjRef，
        // 对象活；单核 IRQ 屏蔽串行。retain 本身是安全方法。
        unsafe { (*owner.as_ptr()).retain() };
        true
    }

    /// AM-1.5：清由 `owner` 打的冻标（属主不符/未标返 `false` 不动——跨主
    /// 安全）。真清时 release 配平 mark 的 retain。判据单源 =
    /// [`berry_chanface::clear_frozen_ok`]（W3-Q49——属主精确匹配钉板）。
    /// **调用方契约**：枚举清标场景（thaw 走查全表）须保证 `owner` 在整轮
    /// 枚举期间存活（token Drop / suspend 回滚序此刻必持 ≥1 引用——release
    /// 只退 mark 份额，归零销毁不落在枚举中途）。
    pub fn clear_frozen(&mut self, owner: NonNull<ObjRef>) -> bool {
        if !clear_frozen_ok(self.frozen_owner.map(|o| o.as_ptr() as u64), owner.as_ptr() as u64) {
            return false;
        }
        self.frozen_owner = None;
        // SAFETY: 配平 mark_frozen 的 retain；此后本端点不再触 owner。
        unsafe { ObjRef::release(owner) };
        true
    }

    /// opt-out 标志（recv 结算侧查询）。
    pub fn no_intent(&self) -> bool {
        self.no_intent
    }

    /// 把两个已入表的端点互指互钉（`channel_create` 的收尾步骤）。
    ///
    /// # Safety
    /// `a`/`b` 须为**在表**且类型门控为 Channel 的两个端点对象（get_raw 过）；
    /// 本调用即完成互钉 retain，此后两端方可使用。
    pub unsafe fn pair(a: NonNull<ObjRef>, b: NonNull<ObjRef>) {
        // SAFETY: 调用方契约：两指针各指在表的 ChannelEnd；互钉各 +1。
        // unwrap 只在内核自违反契约时可达（用户不可达——get_raw 类型门控在前）。
        unsafe {
            (*a.as_ptr()).obj.as_channel_mut().unwrap().peer = Some(b);
            (*b.as_ptr()).obj.as_channel_mut().unwrap().peer = Some(a);
            (*a.as_ptr()).retain();
            (*b.as_ptr()).retain();
        }
    }

    /// 对端对象指针（send 的目的端；`None` = 未配对——v1 唯一调用方 create 即
    /// 配对，运行期不可达的防御面）。
    pub fn peer(&self) -> Option<NonNull<ObjRef>> {
        self.peer
    }

    /// 队列是否已满（send 前置检查 → -EBUSY）。
    pub fn queue_full(&self) -> bool {
        queue_full_of(self.qlen)
    }

    /// 队列是否有消息（wait 面 READABLE 信号状态——4-2 内核派生位）。
    pub fn has_message(&self) -> bool {
        queue_readable(self.qlen)
    }

    /// 在队元素数（W3-Q95：环形计数单源——判据/守卫/遍历全吃它）。
    pub fn qlen(&self) -> usize {
        self.qlen
    }

    /// 压一条消息进**本端**队列（send 侧实际调的是对端的这个方法）。
    /// 守卫判据单源 = [`berry_chanface::push_ok`]（W3-Q49——容量不变量
    /// 钉板；W3-Q95 环形化后同判据执法：满拒前置 `queue_full` 已挡，
    /// 此处为不变量防御面）。机械 = tail 槽写入 + len +1（O(1)——旧
    /// Vec push 同为 O(1)，本刀收益面在 pop/push_front 两条）。
    pub fn push(&mut self, msg: Message) {
        debug_assert!(push_ok(self.qlen) && ring_ok(self.head, self.qlen));
        let tail = ring_tail_of(self.head, self.qlen);
        self.queue[tail] = msg;
        self.qlen += 1;
        // SAFETY: 调用方契约——消息里的通道令牌是活的（见 `note_tokens`）。
        unsafe { Self::note_tokens(&self.queue[tail], true) };
    }

    /// 窥视队首消息（recv 先看后取：所有失败路径不破坏消息）。
    /// W3-Q95：`Vec::first()` → 环形槽寻址（`ring_slot_of(head, 0)`）。
    pub fn front(&self) -> Option<&Message> {
        if pop_ok(self.qlen) {
            Some(&self.queue[ring_slot_of(self.head, 0)])
        } else {
            None
        }
    }

    /// 弹出队首（recv 全部成功路径的收尾；令牌已被调用方收割）。
    /// 守卫判据单源 = [`berry_chanface::pop_ok`]（W3-Q49——空拒律钉板；
    /// 调用方契约已窥视非空）。W3-Q95：`Vec::remove(0)`（O(n) memmove，
    /// 满队 ~3.1KB）→ 队首槽读出 + 置空 + head 步进（O(1) 槽步进——
    /// 02 号机会三刀 a 的主收益点）；槽内置空防旧令牌 alias。
    pub fn pop(&mut self) -> Message {
        debug_assert!(pop_ok(self.qlen) && ring_ok(self.head, self.qlen));
        let slot = ring_slot_of(self.head, 0);
        let msg = core::mem::replace(&mut self.queue[slot], Message::new());
        self.head = ring_next_head(self.head);
        self.qlen -= 1;
        // SAFETY: 同 `push`——出队的令牌仍归这条消息独占（活）。
        unsafe { Self::note_tokens(&msg, false) };
        msg
    }

    /// 消息压回**队首**（recv 失败回滚专用——消费路径的任一中途失败须保序
    /// 复原，FIFO 语义下不能从队尾补回）。守卫判据单源 =
    /// [`berry_chanface::push_front_ok`]（W3-Q49——回滚容量不变量钉板：刚
    /// 弹出一条必腾一空位，压回不越界）。W3-Q95：`Vec::insert(0)`
    /// （O(n) memmove）→ head 环形退一 + 槽写入（O(1)——回滚路径的
    /// 同款收益）。
    pub fn push_front(&mut self, msg: Message) {
        debug_assert!(push_front_ok(self.qlen) && ring_ok(self.head, self.qlen));
        self.head = (self.head + CHAN_DEPTH - 1) % CHAN_DEPTH; // 环形退一（head>0 保）
        self.queue[ring_slot_of(self.head, 0)] = msg;
        self.qlen += 1;
        // SAFETY: 同 `push`——压回的消息原样带着它出队时的那些令牌。
        unsafe { Self::note_tokens(&self.queue[ring_slot_of(self.head, 0)], true) };
    }

    /// W3-Q98（02 号机会三刀 b）：**预占尾槽**——满检过后的 send 侧专用面。
    /// 返回尾槽的可变借用，调用方在其上直拷构造（user→槽位 bytes 单拷贝
    /// 直达，bbuf 中转消）；失败路径不 commit 即自然回滚（槽内容丢弃、
    /// qlen 不动 = 队列零变化——与旧形「bbuf 局部变量被丢」逐位等价）。
    /// 守卫判据/槽寻址单源 = [`berry_chanface`] ring 模块（W3-Q95 同款）。
    /// 调用方契约：成功路径须接 [`Self::push_tail_commit`]（len +1 收口）；
    /// 预占与 commit 之间不得重入本端点任何队列方法（单核 IRQ 屏蔽窗内
    /// 结构性成立——sys_channel_send 的 PreemptSpan 全程在持）。
    pub fn tail_slot(&mut self) -> &mut Message {
        debug_assert!(push_ok(self.qlen) && ring_ok(self.head, self.qlen));
        &mut self.queue[ring_tail_of(self.head, self.qlen)]
    }

    /// W3-Q98：预占尾槽的**收尾提交**——len +1（槽内容已由调用方写入），再把
    /// 槽里的通道令牌记入在途数。
    /// 守卫 = [`berry_chanface::push_ok`]（不变量防御面——满检前置已挡）。
    pub fn push_tail_commit(&mut self) {
        debug_assert!(push_ok(self.qlen) && ring_ok(self.head, self.qlen));
        let tail = ring_tail_of(self.head, self.qlen);
        self.qlen += 1;
        // SAFETY: 调用方契约——尾槽已填完，通道令牌是 `take` 出表、带着引用的
        // 活对象。
        unsafe { Self::note_tokens(&self.queue[tail], true) };
    }
}

impl Drop for ChannelEnd {
    fn drop(&mut self) {
        // 互钉 release（终局态拆环后 peer 已置 None 走不到本臂——本臂是
        // 防御配平面：未配对端点恒 None；配对端点销毁唯一合法序 =
        // [`endgame_pair`] 先拆环后双 release。直接归零销毁配对端点在
        // 结构上不可达（互钉保 refs ≥ 1）。
        // SAFETY: pair 时 retain 过；单核顺序（对象仅在 IRQ 屏蔽路径销毁）。
        if let Some(peer) = self.peer {
            unsafe { ObjRef::release(peer) };
        }
        // AM-1.5 冻结属主标配平：正常序 thaw 清标先于端点销毁（冻进程任务
        // 全冻 ⇒ 表不可变 ⇒ 此分支不可达）；万一到达（防御面）也保 retain
        // 配平不泄漏。SAFETY: freeze 枚举打标时 retain 过；单核顺序同上。
        if let Some(owner) = self.frozen_owner {
            unsafe { ObjRef::release(owner) };
        }
    }
}

// ---- 终局态机械（last-one-out-frees——环破与队列排空，模块头全文） ----

/// 表引用递减点探针（[`HandleTable::close`] / [`HandleTable::drain`] phase-2
/// 递减后调用，`refs_after` 为递减后的值）。channel 端点 + 已配对 + 仅剩互钉
/// （refs==1）→ 终局态迁移（标 DEAD；对端也仅剩互钉 → 全终局拆环销毁）。
///
/// **终局可能当场销毁 `ptr` 及其对端**（双双 refs 归零）——返回后 `ptr` 可能
/// 悬空，调用方不得再解引用（close/drain 点随后的表槽写不穿指针，契约安全；
/// 同 [`ObjRef::release`] 的调用方契约）。
///
/// 锁/IRQ 纪律：与 [`ObjRef::release`] 同面——SVC 入口 KL 结构锁窗
/// （close）/ 退出路径 IRQ 屏蔽窗（drain，`Vmo::Drop` 还帧同语境）；单核
/// 串行成立。SMP 论证：refs 本身是非原子 usize（全核既有假设——KL 窗内
/// 串行才成立），本面全部新增读写（dead 位、队列排空、双 release）不越出
/// 该窗，无新增竞态暴露面；跨核 handler 由 SVC 入口结构锁窗串行（g3-1c-2
/// 同源论证）。在途令牌面（F0-3 同族）：take/insert_ref 不动 refs——在途
/// 令牌恒占 1 引用，refs==1 判据天然把「消息里还压着本端令牌」排除在终局
/// 之外（令牌未释放前本端不可能销毁——结构性防悬空）；在途枚数由
/// `ChannelEnd::inflight` 记账，这条推论在 [`claim_edge`] 有 debug 断言。
///
/// # Safety
/// `ptr` 指递减后仍活的 ObjRef（refs==1 时本函数可能消费它）；IRQ 屏蔽 +
/// KL 窗内调用。
pub unsafe fn note_refs_released(ptr: NonNull<ObjRef>, refs_after: usize) {
    if refs_after != 1 {
        // 0 = 未配对/非 channel 对象已由调用方常规销毁；≥2 = 对外引用仍在。
        return;
    }
    unsafe { endpoint_edge(ptr) };
}

/// 裸放钉的判据（`ObjRef::release` 的调试断言用）：`ptr` 是不是**已配对**的
/// 通道端点——它的每一枚引用都可能是最后一枚对外引用，放掉时终局仲裁必须
/// 跟着走（与 [`claim_edge`] 的入口判据同源）。未配对的端点不在此列：它的
/// 引用全是外部的，归零即常规销毁。
///
/// # Safety
/// `ptr` 指活对象（调用方刚递减过它、仍剩引用）；只读类型与 `peer` 位。
#[cfg_attr(not(debug_assertions), allow(dead_code))]
pub(crate) unsafe fn is_paired_end(ptr: NonNull<ObjRef>) -> bool {
    // SAFETY: 调用方契约——对象活；只读，不解引用 peer。
    matches!(unsafe { (*ptr.as_ptr()).obj.as_channel() }, Some(c) if c.peer.is_some())
}

/// 睡眠钉放钉包装（等待与 pager 供给面的醒来出口、群杀两臂与自退尾的代放
/// 钩子共用的放钉面；唯一调用方 = kernel 侧 `release_one_sleep_pin`）：先放
/// 一引再探终局（非 channel 类型在类型门零成本返回——等待面放的常见是
/// Event/VMO）。**必须经此面而非裸 `ObjRef::release`**：端点表柄全关后睡眠
/// 钉是最后的对外引用，漏钩 = 该端 DEAD 永不落定（醒来出口与代放两处同样
/// 复发；钉板见 ktest `test_sleep_pin_release` 的「钉是最后对外引用」两臂）。
/// 这一条由 `ObjRef::release` 的调试断言钉着：本函数放钉走
/// `ObjRef::release_unchecked`，改回裸 `release` 即红。
///
/// # Safety
/// 同 [`ObjRef::release`]（活对象、此后不再使用）；SVC 屏蔽窗内。
pub unsafe fn release_with_note(ptr: NonNull<ObjRef>) {
    // SAFETY: 调用方持活引用；单核屏蔽窗读，无竞态。
    let before = unsafe { (*ptr.as_ptr()).refcount() };
    // SAFETY: 与 wait 入口的 retain 成对；终局钩子在下面按 `before` 补，故走无断言形。
    unsafe { ObjRef::release_unchecked(ptr) };
    if before == 2 {
        // before==2 ⇒ 放后恰剩 1——终局迁移候选。
        // SAFETY: ptr 仍活（refs==1）；屏蔽窗内。
        unsafe { endpoint_edge(ptr) };
    }
}

/// 赢单的一对端点：`(本端, 对端)`——已赢得唯一销毁权、尚待 [`endgame_pair`]
/// 拆的通道对。此刻两端各 refs==1、由互钉互相保活。
type WonPair = (NonNull<ObjRef>, NonNull<ObjRef>);

/// 终局仲裁核：`ptr` refs==1（仅剩互钉）→ 标 DEAD；对端也仅剩互钉 →
/// 全终局。单源判据 = refcount（不依赖 dead 位链式传递——对端可能经未被
/// 钩的角落归零，位没置但计数已说真话）。
///
/// 返回 `Some((本端, 对端))` ⟺ 本核赢得唯一销毁权。**赢与拆之间可以隔着
/// 任意长的排队**（[`endgame_cascade`] 的待办栈）：赢单的两端各 refs==1
/// （refs==1 是完整证书——系统内不存在任何指向二者的表槽/睡眠钉/在途令牌），
/// 由互钉互相保活，除胜者外没有谁还握着能触到它们的引用；败者按协议立即
/// 退出、不再触两指针。故待办不需额外 retain。
///
/// # Safety
/// `ptr` 活（refs ≥ 1）；IRQ 屏蔽 + KL 窗。本函数只迁移状态、不销毁对象——
/// 返回后 `ptr` 与其对端仍活（拆不拆由调用方定）。
unsafe fn claim_edge(ptr: NonNull<ObjRef>) -> Option<WonPair> {
    // Wave 0：严格收缩 `&mut ObjRef` / `&mut ChannelEnd` 借用作用域，确保返回
    // （调用方随后进入 `endgame_pair` 与 `ObjRef::release`——`Box::from_raw`）
    // 时不再持有任何活跃 `&mut` 引用，彻底消除 LLVM `noalias`/`dereferenceable`
    // 悬垂释放 UB。
    let peer = {
        // SAFETY: 调用方契约活对象；只读 refs 与 obj tag，并在块尾释放借用。
        let r = unsafe { &mut *ptr.as_ptr() };
        if r.refcount() != 1 {
            return None; // 防御复检（≥2 = 对外仍在——非终局面）
        }
        let end = match r.obj.as_channel() {
            Some(e) => e,
            None => return None, // 非 channel（release_with_note 常见路径）——零成本返
        };
        // 不变量钉板：每枚在途令牌恒占本端 1 引用 ⇒ 只剩互钉时在途数必为 0。
        debug_assert!(end.inflight.get() == 0, "channel: refs==1 的端点仍有在途令牌");
        let Some(peer) = end.peer else {
            return None; // 未配对（create 失败回滚形/配对前——refs==外部引用，非本面）
        };
        peer
    };
    // Lock Model #62 Wave 2A：单源 `EndgameCoord::arrive_and_try_claim` 原子仲裁——
    // 经 `SeqCst` Dekker 栅栏与低址规范端单点 `DEAD → CLAIMED` CAS 保证多核并发关闭
    // 同一通道对时**恰有一核**胜出执行 `endgame_pair`（零 double-free、零泄漏）。
    let won = unsafe {
        let self_end = match (*ptr.as_ptr()).obj.as_channel() {
            Some(e) => e,
            None => return None,
        };
        let peer_ref = &*peer.as_ptr();
        let peer_refs = peer_ref.refcount();
        let peer_end = match peer_ref.obj.as_channel() {
            Some(e) => e,
            None => return None,
        };
        self_end.endgame.arrive_and_try_claim(
            ptr.as_ptr() as usize,
            &peer_end.endgame,
            peer.as_ptr() as usize,
            peer_refs,
        )
    };
    // 未赢：对端仍活或对核已赢得唯一终局权——本核立刻退出不再触两指针。
    won.then_some((ptr, peer))
}

/// 终局态迁移入口：`ptr` 刚降到 refs==1 → [`claim_edge`] 仲裁；赢了即跑
/// 终局级联（[`endgame_cascade`]——本对连带连锁到的死通道对一并拆净）。
///
/// # Safety
/// `ptr` 活（refs ≥ 1）；IRQ 屏蔽 + KL 窗；函数可能销毁 `ptr` 及其对端
/// （调用方契约）。
unsafe fn endpoint_edge(ptr: NonNull<ObjRef>) {
    // SAFETY: 调用方契约——ptr 刚降到 refs==1（非终局面在 claim_edge 防御复检拒）。
    if let Some(won) = unsafe { claim_edge(ptr) } {
        // SAFETY: won 是赢单（两端活、各 refs==1）；屏蔽窗内。
        unsafe { endgame_cascade(won) };
    }
}

/// 终局级联（迭代形，栈深恒定）：拆 `first`；排空双队列时赢到的下一对**不
/// 当场递归**，压进本地待办栈，本对拆完（双放互钉）后再从栈顶取下一对拆，
/// 循环到栈空。
///
/// 旧形是「赢单即递归 `endgame_pair`」：每个连锁的死通道对多压一层
/// `endgame_pair` + `release_msg_tokens` 栈帧，链深即栈深。链 EL0 用普通
/// 系统调用就造得出：`channel_create` ×N，`handle_duplicate` +
/// `channel_send` 把第 k+1 对的端点句柄送进第 k 对的队列，再把第 2..N 对
/// 的句柄全关、最后关第 1 对——最后一次 `handle_close` 里嵌套 N-1 层。
/// 实量（2026-12-10，aarch64 序言）：旧形每层 1088 B（release）/ 1024 B
/// （debug），三十层上下就吃满 32 KiB 内核栈。
///
/// 待办栈里的每一对都是已赢单（见 [`claim_edge`] 的保活论证），不需要额外
/// retain。栈的增长走 `try_reserve`：堆耗尽扩不了栈时才回落当场递归（= 旧形，
/// 终态相同；只有这一情形栈深随对象图走）。栈长上界 = 本次级联连锁到的死
/// 通道对数（每对 16B，而每对通道自身占数 KiB）。
///
/// 级联全程留在调用方的 IRQ 屏蔽 + KL 窗内（返回前收口）。
///
/// # Safety
/// `first` 是赢单：两端活、各 refs==1（互钉保活）；IRQ 屏蔽 + KL 窗；返回后
/// `first` 两端悬空。
unsafe fn endgame_cascade(first: WonPair) {
    let mut pending: Vec<WonPair> = Vec::new();
    let mut next = Some(first);
    while let Some((self_ptr, peer)) = next.take() {
        // SAFETY: 首对由 claim_edge 保证、待办对各在入栈时保证——两端活、各
        // refs==1；屏蔽窗内。
        unsafe { endgame_pair(self_ptr, peer, &mut pending) };
        next = pending.pop();
    }
}

/// 排空时赢到的下一对入待办栈。`Vec::push` 在堆耗尽时 abort，而这条路由 EL0
/// 可达——先 `try_reserve`：扩不了就当场递归级联（旧形行为，终态相同）。
///
/// # Safety
/// `won` 是赢单（两端活、各 refs==1）；IRQ 屏蔽 + KL 窗；调用后 `won` 两端悬空。
unsafe fn defer_pair(won: WonPair, pending: &mut Vec<WonPair>) {
    if pending.try_reserve(1).is_err() {
        // SAFETY: 同 endgame_cascade 的调用方契约；屏蔽窗内。
        unsafe { endgame_cascade(won) };
    } else {
        pending.push(won);
    }
}

/// 全终局（last-one-out-frees）：双队列排空（逐消息释放 handle 令牌——令牌
/// 释放面）→ 拆环 → 双销毁。此即「表面归还 = 进程死亡三级结构性后果」的
/// 收口点：排空释放的 VMO 令牌使 refs 归零 → 既有 `Vmo::Drop` 还帧
/// （F0-3 ALLOC_LOCK 面同 drain phase-2 语境——IRQ 屏蔽窗内纯释放）。
///
/// 再入安全：本对两端此刻各 refs==1——系统内不存在任何指向二者的表槽/
/// 睡眠钉/在途令牌（refs==1 是完整证书），故排空释放触发的连锁终局
/// （[`release_msg_tokens`] → 他端点 [`claim_edge`]）不可能再触回本对。
///
/// 连锁收口不嵌套本函数：排空里赢到的下一对经 `pending` 交给
/// [`endgame_cascade`]，本对拆完后由它逐对取回再拆——同时活跃的本函数帧
/// 恒为一（2026-12-10；此前「赢单即递归」，每个连锁的死通道对多压一层本
/// 函数 + `release_msg_tokens` 栈帧，链深即栈深，见该函数注）。
///
/// Wave 0 别名安全：不携带 `&mut ChannelEnd` 参数；每次队列弹出与拆环字段写入
/// 都在独立短作用域内完成并即刻释放借用，在 `ObjRef::release` 释放宿主前零活跃
/// `&mut` 引用。
///
/// # Safety
/// 两端各 refs==1（各仅剩对方互钉）；IRQ 屏蔽 + KL 窗；返回后 `self_ptr`/
/// `peer` 均悬空；`pending` 里可能多出待拆的赢单（由 `endgame_cascade`
/// 拆净）。
unsafe fn endgame_pair(
    self_ptr: NonNull<ObjRef>,
    peer: NonNull<ObjRef>,
    pending: &mut Vec<WonPair>,
) {
    // ① 排空己方队列（每弹出一条即刻结束 `&mut` 借用后再释放消息令牌）。
    loop {
        let next = unsafe {
            (*self_ptr.as_ptr())
                .obj
                .as_channel_mut()
                .and_then(|e| if e.has_message() { Some(e.pop()) } else { None })
        };
        let Some(msg) = next else { break };
        // SAFETY: 屏蔽窗内纯释放；消息令牌皆活（入队时 take 携引用）。
        unsafe { release_msg_tokens(msg, pending) };
    }
    // ①' 排空对端队列（对端由本端互钉保活——release 前不可死）。
    loop {
        let next = unsafe {
            (*peer.as_ptr())
                .obj
                .as_channel_mut()
                .and_then(|e| if e.has_message() { Some(e.pop()) } else { None })
        };
        let Some(msg) = next else { break };
        // SAFETY: 同上。
        unsafe { release_msg_tokens(msg, pending) };
    }
    // ② 拆环先行（Drop 走 None 臂，互钉双 release 恰在这一对——防双放）；
    //    两处短借用在块尾即刻释放，确保进入 release 时零活跃 `&mut`。
    if let Some(peer_end) = unsafe { (*peer.as_ptr()).obj.as_channel_mut() } {
        peer_end.peer = None;
    }
    if let Some(self_end) = unsafe { (*self_ptr.as_ptr()).obj.as_channel_mut() } {
        self_end.peer = None;
    }
    // ③ 双放互钉 → refs 双 1→0 → 对象销毁（ChannelEnd::Drop 收 frozen_owner
    // 遗留 retain + 队列 Box 归堆；队列预储 >2048B 走整页路径，页如实还）。
    // SAFETY: pair 的 retain 与此成对；此前已无任何指向两对象的活跃借用；
    // 此后两指针悬空（调用方契约）。
    unsafe { ObjRef::release(peer) };
    // SAFETY: 同上——最后一步，返回即悬空。
    unsafe { ObjRef::release(self_ptr) };
}

/// 在队消息的 handle 令牌释放（排空逐枚面）。映射/demand 登记 VMO 的独体
/// 令牌走**孤儿表移交**（判据与 `HandleTable::drain` phase-2 同源：直接
/// release 会把仍被 Region 指着的 VMO 送 `Vmo::Drop` → 悬垂 + PA 复用经残留
/// PTE 静默腐败）——令牌所有权移交 `handle::orphan_put`（refs 不动、对象
/// 保活），由 `handle::orphan_rescan` 在其 Vmar 清账后放行；续接链节点分配
/// 失败才令牌随死消息滞留（旧泄漏处置，安全方向）并计数。释放使**他 channel 端点**
/// refs 恰剩互钉 → 当场仲裁终局（[`claim_edge`]）；赢到的死通道对经 `pending`
/// 交给 [`endgame_cascade`] 排队拆（他死通道对的连锁收口——不递归）。
///
/// # Safety
/// `msg` 已从队列摘出（调用方独占）；令牌皆活；IRQ 屏蔽 + KL 窗。
unsafe fn release_msg_tokens(msg: Message, pending: &mut Vec<WonPair>) {
    for i in 0..msg.nhandles {
        let tok = msg.handles[i].0;
        // SAFETY: 令牌活（入队 take 携引用、队列未释放过）；只读探测。
        let before = unsafe { (*tok.as_ptr()).refcount() };
        if before == 1 {
            // SAFETY: 只读探测映射面（drain phase-2 同判据同源）。
            let orphan = unsafe {
                matches!(&(*tok.as_ptr()).obj, crate::handle::KernelObj::Vmo(v)
                    if v.demand_mapped() || v.any_mapped())
            };
            if orphan {
                // 孤儿表移交：所有权自此归孤儿表，本函数此后不再触 tok
                //（定长槽满走堆上续接链；仅续接节点分配失败才未入表——令牌
                // 随死消息滞留，同样不再触）。
                // SAFETY: 终局排空的 KL 窗内；令牌活、独占引用。
                unsafe { crate::handle::orphan_put(tok) };
                continue;
            }
        }
        // SAFETY: 令牌活；可能当场销毁（refs→0）——此后 msg 槽内值不再触；
        // 通道端点的终局钩子在下面按 `before` 补，故走无断言形。
        unsafe { ObjRef::release_unchecked(tok) };
        if before == 2 {
            // 本释放恰使其剩 1——若 channel 端点则仲裁终局；赢了不当场拆，
            // 入待办栈（栈扩不了才当场级联）。
            // SAFETY: tok 仍活（refs==1）；屏蔽窗内。
            if let Some(won) = unsafe { claim_edge(tok) } {
                // SAFETY: won 是赢单；屏蔽窗内。
                unsafe { defer_pair(won, pending) };
            }
        }
    }
    // msg 定长内联自然 drop：无堆动作、不解引用槽内残留值。
}
