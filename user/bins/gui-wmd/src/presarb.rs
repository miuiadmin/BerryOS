//! presarb —— present 域单飞仲裁（云桌面反复卡死根治刀 · 架构面 A；
//! 2026-11-21 重做——8a0065f10 原样取回 + HEAD 嫁接，差异见文末注记）。
//!
//! **缺陷本体**：guifbd 的 present 域是单客户端时代几何——`held` 别名表
//! 全局单表（CREDITS=2）、pending/cb_park/rel_park 全单槽、新 P2 SUBMIT
//! 无条件压弃在途帧。K1 per-app wm 通道后 present 域多客户端并存（各
//! 客户端经 wmd 中继同端到达 guifbd），三个结构性断裂随之激活：
//!
//! 1. **跨代 RELEASE 排空**：任一客户端的 RELEASE_WAIT（含新客户端 boot
//!    跨代清账）应答 = held 全量迁给请求者——他人在途别名被迁走（被迁方
//!    count=0）；
//! 2. **跨客户端 squash**：客户端 B 的 P2 SUBMIT 压弃客户端 A 的在途帧 →
//!    A 的 FRAME_CALLBACK 得 DISCARDED → A 侧 `frame status=2 → fail→park`
//!    永死（app 冻结 / launcher park = 桌面全灭实抓形态）；
//! 3. **credits 全局耗尽**：held 全局计 2——并发在途 + 死客户端孤儿别名
//!    永占 → 一切 SUBMIT ST_FULL → 全桌面连坐死。
//!
//! **为什么修在 wmd 不修在 guifbd**：guifbd 只见一条 present 通道（wmd
//! 中继换手件），wire 无会话标识——RELEASE_WAIT 无身份域，guifbd 结构性
//! 不可能知道「该客户端自己的别名」是哪些。客户端身份（来源通道）只存在
//! 于 wmd 分发层。本模块在 wmd 把 present 域还原成**单飞事务**：
//!
//! - **事务 = SUBMIT..RELEASE_WAIT**（客户端帧尾序：SUBMIT → FRAME_
//!   CALLBACK → FRAME_TIMING → RELEASE_WAIT）。SUBMIT/RELEASE 是事务
//!   边界 op；其余 present op（GETINFO/CALLBACK/TIMING/VOTE/POWER/PULSE）
//!   无事务副作用（即答或只 park 在属主自己的帧上），恒放行。
//! - **owner 单槽**：`SUBMIT` 从 owner=None 起（或 owner=self 续）获事务；
//!   他客户端事务在途 → 不转发：SUBMIT 进 [`WaitQueue`] 让位队列（应答推迟
//!   到属主事务收口——serve 顶按到达序先于一切新到请求转发，GUI 根修 D03），
//!   队满与非 SUBMIT 的边界 op 退回 **ST_BUSY 快答**（随行别名关收——alias
//!   未达 guifbd，零孤儿面；客户端 pump 侧步进重试）。
//! - **RELEASE_WAIT 恒为终界**：属主 RELEASE = 事务收口（owner=None + 在
//!   wmd 侧视角 held 清账）；非属主 RELEASE（boot 跨代清账）在属主活跃
//!   窗内同样 BUSY 让位，属主空闲/帽外 = 抢占清场（先 [`DrainForward`]
//!   排空 guifbd held/park 残留再放行）。
//! - **租约（[`PRESENT_LEASE_NS`]）**：属主 last-activity 起 5s。合法事务
//!   （render+blit+3 RPC，TCG 重载实测 100-400ms/帧）远短于租约；属主
//!   mid-transaction 挂死（pump fail→park 非死、通道无错码——wmd 无死亡
//!   信号面）时租约到点 = 下一个 SUBMIT 抢占（drain 清场后放行），桌面
//!   最迟 5s 自愈而非永死。租约只救属主沉默的形：连续提交的属主每个事务
//!   都刷新租约，快答形里让位方要自己踩进两次事务之间的空隙——与属主帧
//!   周期同频的固定步进重试可以无限期踩不进去（GUI 根修 D03 实抓：相机
//!   10fps 在前，启动器的带内小帧连续 80 次快答后到帽），让位队列是这形
//!   的结构性解：等待者的上界 = 属主当前事务的剩余时长（挂死形 = 租约）。
//! - **死亡收口**：app 通道 recv 错码摘表 / DETACH 时（main 侧
//!   apps 表在册对账），owner 属主失踪 → wmd 代发 RELEASE_WAIT
//!   排空孤儿（[`drain_orphans`]）——「死 app 永占 credits」面就此
//!   结构性消失。
//!
//! 不变量（仲裁成立后 guifbd 侧自然成立）：owner=None ⇒ guifbd 无在途
//! 事务（pending 已 latch、held 只剩孤儿）⇒ drain 恰好只回收孤儿。
//!
//! 纯逻辑面（Port/RelayIo 缝外零 I/O）：host 单测全盖（真值表见 tests）。
//!
//! **重做嫁接注记（2026-11-21，相对 8a0065f10 的差异，勿照抄原刀）**：
//! - 原刀随全量回退退役的近因 = svcmgr per-app input channel_pair() trap
//!   杀 init——本刀**不动 svcmgr**（inputfeeder 归后续 B-infra 刀），只做
//!   wmd 单侧。
//! - [`drain_orphans`] 原住 relay.rs（8a0065f10），本刀纪律限三文件
//!   （lib/main/presarb）迁入本模块；其清场帽到点的陈旧记账原置
//!   RelayState 毒化标记（HEAD 的 `slot` 私有，跨模块无法置位），改挂
//!   [`PresentArb`] 的 stale_release 位——效果面等价：present 域中继
//!   一律快答封锁 + serve 顶 [`PresentArb::sweep_stale`] 非阻塞回收清位。
//! - 死亡对账的在册查询原为 table::app_alive（随回退退役），main 侧改走
//!   `apps_handles` 现有面（纪律不动 table.rs）。

use berry_guiproto as gp;
use berry_sys::Handle;
use crate::relay::{ChRecv, ChSend, Domain, RelayIo, RelayState};

/// 属主租约：last-activity 起 5s——合法事务上界（TCG 慢帧数百 ms）的
/// 一个量级余量；帽外 = 挂死属主可被抢占（桌面自愈上界 = 本值 + 一帧）。
pub const PRESENT_LEASE_NS: u64 = 5 * 1_000_000_000;

/// 运行期孤儿清场帽（[`drain_orphans`]）：send/recv 两相各 35s——recv 相
/// 容忍 pending 在途 park 至 latch（合法上界一个帧周期）+ TCG/vgpu 余量
/// （RELAY_RECV_CAP_NS 30s 同源再放宽）；帽到点 = false 降级不 fail。
/// （8a0065f10 原名迁入——值与两相语义原样。）
pub const RELAY_DRAIN_CAP_NS: u64 = 35 * 1_000_000_000;

/// 事务边界 op 分类（main 分发层按 op 字节折此三值；非边界 op 恒放行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresentOp {
    /// OP_SUBMIT：事务起点（占用 owner）。
    Submit,
    /// OP_RELEASE：事务终点（释放 owner；非属主形 = 清账/抢占面）。
    Release,
    /// 其余 present op：无事务副作用（属主活跃度刷新面）。
    Other,
}

/// 单飞闸门裁决。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArbGate {
    /// 放行转发（guifbd 侧事务状态由 [`PresentArb::on_sent`] 记账）。
    Forward,
    /// 他客户端事务在途（租约窗内）——ST_BUSY 快答不转发（随行关收）。
    Busy,
    /// 属主挂死/空闲帽外——先代发 RELEASE_WAIT 清场再放行本请求
    /// （清场即抢占：guifbd held/park 残留全量回收后 owner=None）。
    DrainForward,
}

/// present 域单飞仲裁器（serve 循环单例——单线程独占，无锁面）。
pub struct PresentArb {
    /// 事务属主（客户端来源通道句柄；None = 无在途事务）。
    owner: Option<Handle>,
    /// 属主最近活跃时刻（任意已放行 present op 的 on_sent 拍；租约起算点）。
    owner_last_ns: u64,
    /// 陈旧清场应答在席（嫁接面）：drain_orphans recv 相帽到点置位——
    /// 代发的 RELEASE_WAIT 应答在途未归，present 域中继一律快答封锁
    /// （配对红线），serve 顶 [`PresentArb::sweep_stale`] 回收清位。
    stale_release: bool,
}

impl PresentArb {
    /// 全清初始态（boot 后健康期）。
    pub const fn new() -> Self {
        PresentArb { owner: None, owner_last_ns: 0, stale_release: false }
    }

    /// 事务属主查询（main 死亡对账面）。
    pub fn owner(&self) -> Option<Handle> {
        self.owner
    }

    /// 陈旧清场应答在席查询（main present 域中继前置闸——嫁接面）。
    pub fn stale_release(&self) -> bool {
        self.stale_release
    }

    /// 请求闸门（转发前裁决）。`now` = 单调钟现值；`ch` = 请求来源通道；
    /// `op` = 事务边界分类。真值表：
    ///
    /// | op | owner | 裁决 |
    /// |----|-------|------|
    /// | Other | 任意 | Forward |
    /// | Submit/Release | None | Forward |
    /// | Submit/Release | Some(ch) | Forward（属主自续/自收） |
    /// | Submit/Release | Some(他) ∧ 活跃 | Busy |
    /// | Submit/Release | Some(他) ∧ 帽外 | DrainForward |
    pub fn gate(&self, now: u64, ch: Handle, op: PresentOp) -> ArbGate {
        match op {
            PresentOp::Other => ArbGate::Forward,
            PresentOp::Submit | PresentOp::Release => match self.owner {
                None => ArbGate::Forward,
                Some(o) if o == ch => ArbGate::Forward,
                Some(_) => {
                    if now.saturating_sub(self.owner_last_ns) > PRESENT_LEASE_NS {
                        ArbGate::DrainForward
                    } else {
                        ArbGate::Busy
                    }
                }
            },
        }
    }

    /// 已放行请求的记账（guifbd 消费请求后调用——main 以 RelayOutcome 区分
    /// 「已到达 guifbd」与「快答未转发」：未到达面不记账，owner 不动）。
    /// Release（无论属主是谁——DrainForward 清场后的非属主清账同拍）= 事务
    /// 终界：owner 清空。
    pub fn on_sent(&mut self, now: u64, ch: Handle, op: PresentOp) {
        match op {
            PresentOp::Submit => {
                self.owner = Some(ch);
                self.owner_last_ns = now;
            }
            PresentOp::Release => {
                self.owner = None;
            }
            PresentOp::Other => {
                if self.owner == Some(ch) {
                    self.owner_last_ns = now;
                }
            }
        }
    }

    /// 属主租约到期时刻（有在途事务时有效——让位队列的等帽面：到点闸门
    /// 即判 DrainForward，serve 顶的队首转发抢占挂死属主）。
    pub fn lease_expiry_ns(&self) -> Option<u64> {
        self.owner.map(|_| self.owner_last_ns + PRESENT_LEASE_NS)
    }

    /// 通道拆除/死亡对账：owner 属主失踪 → true（调用方触发 drain_orphans
    /// 清场；owner 随之清空）。非属主通道失踪 = 无事务面，false。
    pub fn forget(&mut self, ch: Handle) -> bool {
        if self.owner == Some(ch) {
            self.owner = None;
            true
        } else {
            false
        }
    }

    /// serve 顶陈旧清场应答非阻塞回收（嫁接面）：drain_orphans 帽到点遗留
    /// 的迟到 RELEASE_WAIT 应答——非阻塞收帧（单飞下至多 1 条，belt 逐条
    /// drain 到空）→ 随行关收 + 清位。返回 true = 本拍回收（present 域
    /// 恢复放行）。guifbd 永不补发则永不清位 = 呈现面降级快失败（与
    /// RelayState 毒化面同哲）。
    pub fn sweep_stale<R: RelayIo>(&mut self, io: &mut R, cli: Handle) -> bool {
        if !self.stale_release {
            return false;
        }
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let mut stale = 0usize;
        loop {
            match io.recv_try(cli, &mut rep, &mut rhs) {
                ChRecv::Frame(_, nh) => {
                    io.close_all(&rhs[..nh.min(rhs.len())]);
                    stale += 1;
                }
                ChRecv::Empty => break,
                ChRecv::Err(s) => {
                    io.diag("gui-wmd: presarb sweep 失败", s);
                    io.fail();
                }
            }
        }
        if stale > 0 {
            self.stale_release = false;
            true
        } else {
            false
        }
    }
}

impl Default for PresentArb {
    fn default() -> Self {
        Self::new()
    }
}

/// 让位队列深度：每个客户端严格串行（至多一条在途），现役 = 启动器加至多
/// 七个应用；队满的新 SUBMIT 退回快答 ST_BUSY（客户端步进重试的既有面）。
/// 条目约 300 字节、队列驻留 serve 栈（wmd 栈 8 页），深度取 2 够用且省栈。
pub const WAITQ_MAX: usize = 2;

/// 让位队列条目：被闸门判 Busy 的 SUBMIT 原帧与随行别名（alias 已随 send 迁入
/// 本服务——转发时随原帧走，弃置时关收）。
#[derive(Clone, Copy, Debug)]
pub struct WaitEntry {
    pub ch: Handle,
    pub len: usize,
    pub msg: [u8; 256],
    pub hs: [Handle; 8],
    pub nh: usize,
    pub enq_ns: u64,
}

/// SUBMIT 让位队列（FIFO，serve 循环单例）。闸门 Busy 的 SUBMIT 入队不快答：
/// 客户端阻塞在自己的 RPC 收侧等应答（收侧帽 300s 远大于任何合法等待），
/// serve 顶在属主事务收口（Release 的 on_sent 拍）、属主通道失踪或租约到点时
/// 把队首按到达序先于一切新到请求转发——快答形里「重试总踩不进空隙」的锁相
/// 不再可能。纯逻辑面，host 单测全盖。
pub struct WaitQueue {
    q: [Option<WaitEntry>; WAITQ_MAX],
}

impl WaitQueue {
    pub const fn new() -> Self {
        WaitQueue { q: [None; WAITQ_MAX] }
    }

    pub fn len(&self) -> usize {
        self.q.iter().flatten().count()
    }

    pub fn is_empty(&self) -> bool {
        self.q.iter().all(Option::is_none)
    }

    /// 入队：同通道已有在队条目（严格串行下不可达的防御面）或队满 → false
    /// （调用方退回快答 ST_BUSY；随行仍归调用方关收）。`msg` 超过 256 字节
    /// = 不可达（通道帧上限），同样 false。
    pub fn push(&mut self, enq_ns: u64, ch: Handle, msg: &[u8], hs: &[Handle]) -> bool {
        if msg.len() > 256 || hs.len() > 8 {
            return false;
        }
        if self.q.iter().flatten().any(|e| e.ch == ch) {
            return false;
        }
        let slot = match self.q.iter_mut().find(|e| e.is_none()) {
            Some(s) => s,
            None => return false,
        };
        let mut entry = WaitEntry { ch, len: msg.len(), msg: [0; 256], hs: [0; 8], nh: hs.len(), enq_ns };
        entry.msg[..msg.len()].copy_from_slice(msg);
        entry.hs[..hs.len()].copy_from_slice(hs);
        *slot = Some(entry);
        true
    }

    /// 队首通道（serve 顶判闸门用）。
    pub fn front_ch(&self) -> Option<Handle> {
        self.q.iter().flatten().map(|e| e.ch).next()
    }

    /// 最早入队时刻（等待上界的记账面）。
    pub fn oldest_enq_ns(&self) -> Option<u64> {
        self.q.iter().flatten().map(|e| e.enq_ns).min()
    }

    /// 出队（条目所有权移交调用方——随行 alias 随条目走）；余下条目保序前移。
    pub fn pop_front(&mut self) -> Option<WaitEntry> {
        let mut out = None;
        for i in 0..self.q.len() {
            match self.q[i].take() {
                Some(e) if out.is_none() => out = Some(e),
                Some(e) => self.q[i - 1] = Some(e),
                None => {}
            }
        }
        out
    }

    /// 弃置某通道的条目（通道摘表/死亡对账面）：随行 alias 交调用方关收。
    pub fn remove_ch(&mut self, ch: Handle) -> Option<WaitEntry> {
        let mut out = None;
        let mut w = 0;
        for i in 0..self.q.len() {
            match self.q[i].take() {
                Some(e) if e.ch == ch && out.is_none() => out = Some(e),
                Some(e) => {
                    self.q[w] = Some(e);
                    w += 1;
                }
                None => {}
            }
        }
        out
    }
}

impl Default for WaitQueue {
    fn default() -> Self {
        Self::new()
    }
}

/// Busy 的 SUBMIT 的处置（闸门判 Busy 之后的入队判定，纯逻辑——main 的
/// `present_gate` 只按它动作）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusyAction {
    /// 进让位队列等属主事务收口、不快答（队满/同通道重复致入队失败时调用方
    /// 退回快答）。
    Enqueue,
    /// 快答 ST_BUSY 不转发：非 SUBMIT 的边界 op（boot 跨代清账的非属主
    /// RELEASE），或 present 域毒化在席（毒化期入队的条目要等清淤才能转发，
    /// 不如让客户端步进重试）。
    FastReply,
}

/// 入队判定：只有 Busy 的 SUBMIT 且域干净才入队；其余快答。快答形里让位方要
/// 自己踩进两次事务之间的空隙——与属主帧周期同频的固定步进重试可以无限期
/// 踩不进去（D03），所以 Busy 的 SUBMIT 不入队 = 饿死回归。
pub fn busy_action(op: PresentOp, poisoned: bool) -> BusyAction {
    if op == PresentOp::Submit && !poisoned {
        BusyAction::Enqueue
    } else {
        BusyAction::FastReply
    }
}

/// 让位队列服务的一步裁决（serve 顶、每次 on_wm 返回后的回环顶；纯逻辑——
/// 调用方按裁决做 I/O 后再问下一步，直到 [`WaitStep::Hold`]）。
#[derive(Debug, Clone, Copy)]
pub enum WaitStep {
    /// 队首条目的通道已摘表（客户端 DETACH 或 recv 错码摘表）：弃置——调用方
    /// 关收随行别名、打一行诊断。
    Discard(WaitEntry),
    /// 闸口放行（Forward/DrainForward）的队首：出队转发，先于一切新到请求
    /// （调用方走 `present_gate`——DrainForward 在那里清场抢占）。
    Release(WaitEntry),
    /// 留队等下一拍：队空；闸口仍 Busy（属主事务在途）；陈旧清场应答或域毒化
    /// 在席。
    Hold,
}

/// 让位队列服务的一步（纯逻辑）。`alive` = 通道是否仍在 apps 表——`wm_srv`
/// 是 boot 定值柄不在表里，恒视为活。次序：①队首通道已摘表 → 弃置（不转发
/// 死客户端的帧，随行别名交调用方关收——不弃置则队首永远等不到放行、活着的
/// 等待者被它挡死）；②陈旧清场应答在席或域毒化 → 留队（配对红线：此刻转发
/// 的应答会与陈旧帧错配）；③闸口对队首仍 Busy（属主事务在途、租约内）→
/// 留队，等待帽由调用方夹到属主租约到期（[`clamp_to_lease`]）；④闸口放行
/// （属主已收口，或租约到点 = DrainForward 抢占挂死属主）→ 队首出队转发。
/// 不做④（回环顶不让位）= 退回快答形的饿死面；不做① = 死通道挡队。
pub fn wait_serve_step(
    arb: &PresentArb,
    wq: &mut WaitQueue,
    poisoned: bool,
    wm_srv: Handle,
    alive: impl Fn(Handle) -> bool,
    now: u64,
) -> WaitStep {
    let Some(front) = wq.front_ch() else { return WaitStep::Hold };
    if front != wm_srv && !alive(front) {
        return wq.remove_ch(front).map_or(WaitStep::Hold, WaitStep::Discard);
    }
    if arb.stale_release() || poisoned {
        return WaitStep::Hold;
    }
    if arb.gate(now, front, PresentOp::Submit) == ArbGate::Busy {
        return WaitStep::Hold;
    }
    wq.pop_front().map_or(WaitStep::Hold, WaitStep::Release)
}

/// 等待帽的租约夹取（纯逻辑）：让位队列在席且属主事务在途（有租约到期时刻）
/// 时，等待帽夹到租约到期——挂死属主不被等成永久（到点回环顶，闸门对队首判
/// DrainForward，队首抢占清场后放行）；无等待者或无在途事务 → 原帽不动。
/// 到期时刻已过 → 现值（立即回环）。不夹 = 队首要等满空闲帽（10 秒）才回到
/// 闸门，挂死属主的恢复从「租约到点的下一拍」拖成「空闲帽到点」。
pub fn clamp_to_lease(deadline: u64, now: u64, oldest_enq: Option<u64>, lease_expiry: Option<u64>) -> u64 {
    match (oldest_enq, lease_expiry) {
        (Some(_), Some(exp)) => deadline.min(exp.max(now)),
        _ => deadline,
    }
}

/// 运行期孤儿清场（presarb 配对面——DrainForward 抢占与属主通道死亡对账
/// 共用）：代发一趟 RELEASE_WAIT，guifbd 应答 = held 全量 + parked 槽清空
/// （pending 在途时 park 至 latch——合法上界一个帧周期；帽值
/// [`RELAY_DRAIN_CAP_NS`]）。应答随行全量关收（孤儿别名/属主残留别名都
/// 只是各客户端帧 VMO 的 dup——关 = 引用计数下降，原柄恒在各客户端）。
///
/// **毒化门（协议配对红线）双腿**：`rstate` 该域 poisoned（上一趟中继
/// 应答未归）或 [`PresentArb`] 陈旧清场应答在席（上一趟清场帽到点遗留）
/// 时**禁发**——本趟应答会与陈旧帧错配（reply mismatch = 协议腐化）；
/// 返回 false 由 serve 顶既有 [`RelayState::drain`]/[`PresentArb::sweep_stale`]
/// 清淤路自愈（guifbd 对 parked op 恒最终应答）。返回 false = 毒化在席/
/// 帽到点（陈旧标记防后续错配）/发送失败——**不 fail 服务**，调用方
/// loud 一行 + ST_BUSY 快答降级。
pub fn drain_orphans<R: RelayIo>(
    rstate: &mut RelayState,
    arb: &mut PresentArb,
    io: &mut R,
    dom: Domain,
    cli: Handle,
) -> bool {
    if rstate.poisoned(dom) || arb.stale_release {
        return false;
    }
    let mut req = [0u8; 256];
    let n = match gp::encode_present_req(&mut req, &gp::PresentReq::ReleaseWait) {
        Some(n) => n,
        None => return false, // 256B 窗恒容 4B 帧——防御面
    };
    let deadline = io.now_ns() + RELAY_DRAIN_CAP_NS;
    loop {
        match io.send_try(cli, &req[..n], &[]) {
            ChSend::Sent => break,
            ChSend::Busy => {
                if !io.wait_writable(cli, deadline) {
                    return false;
                }
            }
            // guifbd 端终局（通道刀 DEAD 面）：清场不可达——false 降级
            // （与毒化面同哲：不为死通道炸服务）。
            ChSend::Dead => return false,
            ChSend::Err(_) => return false, // 链断面归毒化/relay 既有防线
        }
    }
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let deadline = io.now_ns() + RELAY_DRAIN_CAP_NS;
    loop {
        match io.recv_try(cli, &mut rep, &mut rhs) {
            ChRecv::Frame(nb, nh) => {
                // 先守出参窗边界，再解析 RETURN-ALL；异常回执保持陈旧位，
                // 让 serve 的清淤/降级路径接管，绝不把未知帧当作清场完成。
                if nb > rep.len() || nh > rhs.len() {
                    io.close_all(&rhs[..nh.min(rhs.len())]);
                    arb.stale_release = true;
                    return false;
                }
                let valid = gp::parse_release_rep(&rep[..nb])
                    .map(|rel| rel.count == nh)
                    .unwrap_or(false);
                io.close_all(&rhs[..nh]);
                if !valid {
                    arb.stale_release = true;
                    return false;
                }
                return true;
            }
            ChRecv::Empty => {
                if !io.wait_readable(cli, deadline) {
                    // 帽到点：本趟请求已交付 guifbd、应答未归——与中继
                    // RecvCapPoisoned 同形，陈旧标记防后续错配（嫁接面：
                    // 原刀此位置 RelayState 毒化位，效果等价）。
                    arb.stale_release = true;
                    return false;
                }
            }
            ChRecv::Err(_) => return false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relay::mock::{RelayIoMock, CH_WM, CLI};
    use crate::relay::Domain;

    const A: Handle = 11;
    const B: Handle = 22;
    const T0: u64 = 1_000_000_000;

    /// 真值表主形：None/self 放行；他属主活跃 Busy；租约帽外 DrainForward。
    #[test]
    fn gate_ownership_truth_table() {
        let mut arb = PresentArb::new();
        // 空闲：一切放行。
        assert_eq!(arb.gate(T0, A, PresentOp::Submit), ArbGate::Forward);
        assert_eq!(arb.gate(T0, A, PresentOp::Release), ArbGate::Forward);
        assert_eq!(arb.gate(T0, B, PresentOp::Other), ArbGate::Forward);

        // A 占事务：B 的边界 op 在租约内 Busy、Other 放行。
        arb.on_sent(T0, A, PresentOp::Submit);
        assert_eq!(arb.gate(T0 + 1, B, PresentOp::Submit), ArbGate::Busy);
        assert_eq!(arb.gate(T0 + 1, B, PresentOp::Release), ArbGate::Busy);
        assert_eq!(arb.gate(T0 + 1, B, PresentOp::Other), ArbGate::Forward);
        // A 自续/自收恒放行。
        assert_eq!(arb.gate(T0 + 1, A, PresentOp::Submit), ArbGate::Forward);
        assert_eq!(arb.gate(T0 + 1, A, PresentOp::Release), ArbGate::Forward);

        // 租约帽外（>5s 无活跃）：B 抢占清场。
        assert_eq!(
            arb.gate(T0 + PRESENT_LEASE_NS + 1, B, PresentOp::Submit),
            ArbGate::DrainForward
        );
        // 恰在帽上（==LEASE）不算帽外——严格 > 语义。
        assert_eq!(arb.gate(T0 + PRESENT_LEASE_NS, B, PresentOp::Submit), ArbGate::Busy);
    }

    /// 属主活跃度刷新：事务中途的 Other op（CALLBACK/TIMING）推租约——
    /// 慢而活的客户端不被误判挂死。
    #[test]
    fn other_ops_refresh_owner_lease() {
        let mut arb = PresentArb::new();
        arb.on_sent(T0, A, PresentOp::Submit);
        // 3s 处 A 的 CALLBACK 到达（活跃刷新）→ 5s 租约从新拍起算。
        arb.on_sent(T0 + 3 * 1_000_000_000, A, PresentOp::Other);
        assert_eq!(
            arb.gate(T0 + 3 * 1_000_000_000 + PRESENT_LEASE_NS, B, PresentOp::Submit),
            ArbGate::Busy
        );
        assert_eq!(
            arb.gate(T0 + 3 * 1_000_000_000 + PRESENT_LEASE_NS + 1, B, PresentOp::Submit),
            ArbGate::DrainForward
        );
        // 非属主的 Other 不刷新 A 的租约。
        let mut arb2 = PresentArb::new();
        arb2.on_sent(T0, A, PresentOp::Submit);
        arb2.on_sent(T0 + 4 * 1_000_000_000, B, PresentOp::Other);
        assert_eq!(
            arb2.gate(T0 + PRESENT_LEASE_NS + 1, B, PresentOp::Submit),
            ArbGate::DrainForward
        );
    }

    /// Release 终界 + 事务循环：A 收口后 B 立即可入——稳态无饿死。
    #[test]
    fn release_ends_transaction_next_client_proceeds() {
        let mut arb = PresentArb::new();
        arb.on_sent(T0, A, PresentOp::Submit);
        arb.on_sent(T0 + 1, A, PresentOp::Other);
        arb.on_sent(T0 + 2, A, PresentOp::Release);
        assert_eq!(arb.owner(), None);
        assert_eq!(arb.gate(T0 + 3, B, PresentOp::Submit), ArbGate::Forward);
        // 非属主 Release 放行后（清账/DrainForward 面）同样清空 owner。
        arb.on_sent(T0 + 4, B, PresentOp::Submit);
        arb.on_sent(T0 + 5, B, PresentOp::Release);
        assert_eq!(arb.owner(), None);
    }

    /// 死亡对账：属主通道拆除 → forget true（触发 drain）；非属主 false；
    /// forget 后空闲。
    #[test]
    fn forget_owner_on_channel_death() {
        let mut arb = PresentArb::new();
        assert!(!arb.forget(A)); // 空闲面
        arb.on_sent(T0, A, PresentOp::Submit);
        assert!(!arb.forget(B)); // 非属主
        assert!(arb.forget(A)); // 属主失踪
        assert_eq!(arb.owner(), None);
        assert_eq!(arb.gate(T0 + 1, B, PresentOp::Submit), ArbGate::Forward);
    }

    /// 让位队列：先进先出、队满退回、同通道不重复、保序出队与按通道弃置。
    #[test]
    fn wait_queue_fifo_overflow_and_removal() {
        let mut q = WaitQueue::new();
        assert!(q.is_empty());
        let m1 = [1u8; 64];
        let m2 = [2u8; 32];
        assert!(q.push(10, A, &m1, &[7]));
        assert!(q.push(20, B, &m2, &[8, 9]), "第二位入队");
        assert!(!q.push(30, A, &m2, &[]), "同通道不重复");
        let c = 33;
        assert!(!q.push(40, c, &m2, &[1]), "队满退回");
        assert_eq!(q.len(), 2);
        assert_eq!(q.front_ch(), Some(A));
        assert_eq!(q.oldest_enq_ns(), Some(10));
        let e = q.pop_front().unwrap();
        assert_eq!((e.ch, e.enq_ns, e.len, e.nh), (A, 10, 64, 1));
        assert_eq!(&e.msg[..4], &[1, 1, 1, 1]);
        assert_eq!(e.hs[..1], [7]);
        assert_eq!(q.front_ch(), Some(B), "保序：B 接任队首");
        assert!(q.push(50, c, &m1, &[]), "出队后有空位");
        assert_eq!(q.remove_ch(B).map(|e| e.ch), Some(B));
        assert_eq!(q.front_ch(), Some(c));
        assert!(q.remove_ch(B).is_none());
        assert_eq!(q.pop_front().map(|e| e.ch), Some(c));
        assert!(q.is_empty());
        // 超长帧拒收（通道帧上限之外的防御面）。
        let big = [0u8; 257];
        assert!(!q.push(60, A, &big, &[]));
    }

    /// 租约到期面：无在途事务 None；在途 = 活跃拍 + 租约。
    #[test]
    fn lease_expiry_tracks_owner_activity() {
        let mut arb = PresentArb::new();
        assert_eq!(arb.lease_expiry_ns(), None);
        arb.on_sent(T0, A, PresentOp::Submit);
        assert_eq!(arb.lease_expiry_ns(), Some(T0 + PRESENT_LEASE_NS));
        arb.on_sent(T0 + 1_000_000_000, A, PresentOp::Other);
        assert_eq!(arb.lease_expiry_ns(), Some(T0 + 1_000_000_000 + PRESENT_LEASE_NS));
        arb.on_sent(T0 + 2_000_000_000, A, PresentOp::Release);
        assert_eq!(arb.lease_expiry_ns(), None);
    }

    /// 孤儿清场毒化门/帽（8a0065f10 relay.rs 同名测迁入，断言面按嫁接
    /// 差异改陈旧位）：健康态清场 = 代发 RELEASE_WAIT + 应答随行关收 +
    /// true；RelayState 毒化在席 = 禁发（零 send）+ false；清场帽到点 =
    /// arb 陈旧标记 + false + 后续 drain 同禁发；迟到应答由 sweep_stale
    /// 非阻塞回收清位。
    #[test]
    fn drain_orphans_poison_gate_and_cap() {
        // 健康态：应答（随行 2 别名）5ms 后到达 → 关收 + true
        //（`inflight_at` 首参 = 毫秒——mock 契约）。
        let mut st = RelayState::new();
        let mut arb = PresentArb::new();
        let mut io = RelayIoMock::new(CLI);
        let mut release = [0u8; 256];
        let release_n = gp::encode_release_rep(&mut release, &[1, 2]).unwrap();
        io.inflight_at(5, &release[..release_n], &[7, 8]);
        assert!(drain_orphans(&mut st, &mut arb, &mut io, Domain::Present, CLI));
        assert_eq!(io.sent.len(), 1, "代发恰一趟 RELEASE_WAIT");
        assert!(io.closed.contains(&7) && io.closed.contains(&8), "应答随行关收");
        assert!(!arb.stale_release(), "成功清场零陈旧遗留");

        // 非 ReleaseRep、数量失配和 ST_BUSY 都不能清掉闸门。
        for (frame, handles) in [
            (vec![gp::ST_OK, 0, 0], vec![7, 8]),
            (vec![gp::ST_BUSY], vec![]),
        ] {
            let mut bad_st = RelayState::new();
            let mut bad_arb = PresentArb::new();
            let mut bad_io = RelayIoMock::new(CLI);
            bad_io.inflight_at(1, &frame, &handles);
            assert!(!drain_orphans(&mut bad_st, &mut bad_arb, &mut bad_io, Domain::Present, CLI));
            assert!(bad_arb.stale_release(), "坏清场回执必须保留陈旧位");
            for handle in handles {
                assert!(bad_io.closed.contains(&handle), "坏回执随行也必须关收");
            }
        }
        let mut mismatch_st = RelayState::new();
        let mut mismatch_arb = PresentArb::new();
        let mut mismatch_io = RelayIoMock::new(CLI);
        let mut mismatch = [0u8; 256];
        let mismatch_n = gp::encode_release_rep(&mut mismatch, &[1]).unwrap();
        mismatch_io.inflight_at(1, &mismatch[..mismatch_n], &[7, 8]);
        assert!(!drain_orphans(&mut mismatch_st, &mut mismatch_arb, &mut mismatch_io, Domain::Present, CLI));
        assert!(mismatch_arb.stale_release());
        assert_eq!(mismatch_io.closed, vec![7, 8]);

        // 毒化在席（RelayState 面）：禁发（零 send）+ false。
        let mut st2 = RelayState::new();
        let mut io2 = RelayIoMock::new(CLI);
        let _ = st2.relay(&mut io2, Domain::Present, CH_WM, CLI, &[gp::OP_GETINFO], &[]);
        assert!(st2.poisoned(Domain::Present));
        let mut arb2 = PresentArb::new();
        let mut io3 = RelayIoMock::new(CLI);
        assert!(!drain_orphans(&mut st2, &mut arb2, &mut io3, Domain::Present, CLI));
        assert!(io3.sent.is_empty(), "毒化禁发");
        assert!(!arb2.stale_release(), "毒化拒发不涉陈旧标记");

        // 清场帽到点：本趟请求已交付、应答未归 → arb 陈旧标记 + false；
        // 陈旧在席（第二道门）= 后续 drain 同禁发（零 send）。
        let mut st3 = RelayState::new();
        let mut arb3 = PresentArb::new();
        let mut io4 = RelayIoMock::new(CLI);
        assert!(!drain_orphans(&mut st3, &mut arb3, &mut io4, Domain::Present, CLI));
        assert_eq!(io4.sent.len(), 1, "请求已交付");
        assert!(arb3.stale_release(), "帽到点陈旧标记");
        let mut io5 = RelayIoMock::new(CLI);
        io5.inflight_at(1, &[gp::ST_OK], &[]);
        assert!(!drain_orphans(&mut st3, &mut arb3, &mut io5, Domain::Present, CLI));
        assert!(io5.sent.is_empty(), "陈旧在席禁发");

        // 迟到应答回收：FIFO 空时 sweep 保持；到达后清位 + 随行关收。
        assert!(!arb3.sweep_stale(&mut io4, CLI), "应答未归保持陈旧");
        io4.arrive(&[gp::ST_OK, 1, 2], &[9]);
        assert!(arb3.sweep_stale(&mut io4, CLI), "迟到应答回收");
        assert!(io4.closed.contains(&9), "迟到应答随行关收");
        assert!(!arb3.stale_release(), "回收清位");
    }

    // ---- 让位队列的集成逻辑（第二轮后半补刀：判定从 main.rs 抽进本模块，单测与突变体盖住）----

    /// Busy 的 SUBMIT 入队不快答；非 SUBMIT 的边界 op 与毒化在席快答。
    #[test]
    fn busy_submit_enqueues_and_others_fast_reply() {
        assert_eq!(busy_action(PresentOp::Submit, false), BusyAction::Enqueue);
        assert_eq!(busy_action(PresentOp::Release, false), BusyAction::FastReply);
        assert_eq!(busy_action(PresentOp::Other, false), BusyAction::FastReply);
        assert_eq!(busy_action(PresentOp::Submit, true), BusyAction::FastReply);
    }

    /// 让位服务的一步：属主事务在途留队；属主收口后的下一拍队首出队（帧与随行
    /// 原样交回）；队空留队。
    #[test]
    fn serve_step_releases_front_once_owner_closes() {
        let mut arb = PresentArb::new();
        let mut q = WaitQueue::new();
        arb.on_sent(T0, A, PresentOp::Submit);
        let m = [7u8; 16];
        assert!(q.push(T0 + 1, B, &m, &[3, 4]));
        assert!(matches!(wait_serve_step(&arb, &mut q, false, 99, |_| true, T0 + 2), WaitStep::Hold));
        assert_eq!(q.len(), 1, "属主在途：留队");
        arb.on_sent(T0 + 3, A, PresentOp::Release);
        match wait_serve_step(&arb, &mut q, false, 99, |_| true, T0 + 4) {
            WaitStep::Release(e) => {
                assert_eq!((e.ch, e.enq_ns, e.len, e.nh), (B, T0 + 1, 16, 2));
                assert_eq!(&e.msg[..4], &[7, 7, 7, 7]);
                assert_eq!(&e.hs[..2], &[3, 4]);
            }
            other => panic!("应放行，得到 {:?}", other),
        }
        assert!(q.is_empty());
        assert!(matches!(wait_serve_step(&arb, &mut q, false, 99, |_| true, T0 + 5), WaitStep::Hold), "队空");
    }

    /// 队首通道已摘表 → 弃置（条目连同随行别名交调用方关收），后面在队的条目
    /// 接任队首；在表的队首不弃；wm_srv 不在 apps 表也视为活。
    #[test]
    fn serve_step_discards_entry_whose_channel_left_table() {
        let mut arb = PresentArb::new();
        let mut q = WaitQueue::new();
        let m = [1u8; 8];
        let c = 33;
        assert!(q.push(T0, B, &m, &[5]));
        assert!(q.push(T0 + 1, c, &m, &[]));
        let alive = |h: Handle| h != B;
        match wait_serve_step(&arb, &mut q, false, 99, alive, T0 + 2) {
            WaitStep::Discard(e) => assert_eq!((e.ch, e.nh, e.hs[0]), (B, 1, 5)),
            other => panic!("应弃置，得到 {:?}", other),
        }
        assert_eq!(q.front_ch(), Some(c), "后位接任队首");
        // 在表的队首走放行路（闸口空闲）。
        assert!(matches!(wait_serve_step(&arb, &mut q, false, 99, alive, T0 + 2), WaitStep::Release(_)));
        // wm_srv 端：alive 恒 false 也不弃——boot 定值柄不在表里。
        assert!(q.push(T0, 99, &m, &[]));
        assert!(matches!(wait_serve_step(&arb, &mut q, false, 99, |_| false, T0 + 2), WaitStep::Release(_)));
        assert!(q.is_empty());
    }

    /// 裁决次序：队首通道已摘表 → 弃置，先于陈旧清场/毒化在席 → 留队（补刀轮
    /// 复核的存活突变体 P4：次序对调后毒化在席时死队首挡住后位的活等待者，
    /// 清淤不来就永远挡着）。毒化与陈旧两个变体都钉：死队首照样弃置，接任的
    /// 活队首在两种在席态下留队。
    #[test]
    fn serve_step_discards_dead_front_even_while_stale_or_poisoned() {
        let m = [1u8; 8];
        let c = 33;
        let alive = |h: Handle| h != B;
        // 毒化在席。
        let mut arb = PresentArb::new();
        let mut q = WaitQueue::new();
        assert!(q.push(T0, B, &m, &[5]));
        assert!(q.push(T0 + 1, c, &m, &[]));
        match wait_serve_step(&arb, &mut q, true, 99, alive, T0 + 2) {
            WaitStep::Discard(e) => assert_eq!((e.ch, e.hs[0]), (B, 5)),
            other => panic!("毒化在席也应弃置死队首，得到 {:?}", other),
        }
        assert_eq!(q.front_ch(), Some(c), "后位接任队首");
        assert!(matches!(wait_serve_step(&arb, &mut q, true, 99, alive, T0 + 2), WaitStep::Hold), "活队首在毒化期留队");
        assert_eq!(q.len(), 1, "活队首不丢");
        // 陈旧清场应答在席（drain_orphans 清场帽到点置位）。
        let mut arb = PresentArb::new();
        let mut st = RelayState::new();
        let mut io = RelayIoMock::new(CLI);
        assert!(!drain_orphans(&mut st, &mut arb, &mut io, Domain::Present, CLI));
        assert!(arb.stale_release());
        let mut q = WaitQueue::new();
        assert!(q.push(T0, B, &m, &[6]));
        assert!(q.push(T0 + 1, c, &m, &[]));
        match wait_serve_step(&arb, &mut q, false, 99, alive, T0 + 2) {
            WaitStep::Discard(e) => assert_eq!((e.ch, e.hs[0]), (B, 6)),
            other => panic!("陈旧在席也应弃置死队首，得到 {:?}", other),
        }
        assert!(matches!(wait_serve_step(&arb, &mut q, false, 99, alive, T0 + 2), WaitStep::Hold), "活队首在陈旧期留队");
        assert_eq!(q.front_ch(), Some(c));
        assert_eq!(q.len(), 1);
    }

    /// 陈旧清场应答在席或域毒化在席：闸口开着也留队（配对红线），条目不丢。
    #[test]
    fn serve_step_holds_while_stale_or_poisoned() {
        let mut arb = PresentArb::new();
        let mut q = WaitQueue::new();
        let m = [1u8; 8];
        assert!(q.push(T0, B, &m, &[]));
        assert!(matches!(wait_serve_step(&arb, &mut q, true, 99, |_| true, T0 + 1), WaitStep::Hold), "毒化在席");
        assert_eq!(q.len(), 1, "条目不丢");
        // 陈旧位：drain_orphans 清场帽到点置位。
        let mut st = RelayState::new();
        let mut io = RelayIoMock::new(CLI);
        assert!(!drain_orphans(&mut st, &mut arb, &mut io, Domain::Present, CLI));
        assert!(arb.stale_release());
        assert!(matches!(wait_serve_step(&arb, &mut q, false, 99, |_| true, T0 + 1), WaitStep::Hold), "陈旧在席");
        assert_eq!(q.len(), 1, "条目不丢");
    }

    /// 属主挂死：租约内留队；租约到点闸口判 DrainForward，队首出队（调用方的
    /// present_gate 走清场抢占）。
    #[test]
    fn serve_step_lease_expiry_lets_front_preempt_dead_owner() {
        let mut arb = PresentArb::new();
        let mut q = WaitQueue::new();
        let m = [1u8; 8];
        arb.on_sent(T0, A, PresentOp::Submit);
        assert!(q.push(T0 + 1, B, &m, &[]));
        assert!(matches!(wait_serve_step(&arb, &mut q, false, 99, |_| true, T0 + PRESENT_LEASE_NS), WaitStep::Hold), "恰在帽上仍留队");
        assert!(matches!(wait_serve_step(&arb, &mut q, false, 99, |_| true, T0 + PRESENT_LEASE_NS + 1), WaitStep::Release(_)));
        assert!(q.is_empty());
    }

    /// 等待帽的租约夹取：队在席且有在途事务 → 夹到租约到期；队空或无事务 →
    /// 原帽；到期已过 → 现值；别的帽更短时不被夹长。
    #[test]
    fn clamp_to_lease_caps_wait_deadline() {
        let idle = T0 + 10_000_000_000;
        let lease = T0 + PRESENT_LEASE_NS;
        assert_eq!(clamp_to_lease(idle, T0, Some(T0), Some(lease)), lease);
        assert_eq!(clamp_to_lease(idle, T0, None, Some(lease)), idle, "队空不夹");
        assert_eq!(clamp_to_lease(idle, T0, Some(T0), None), idle, "无在途事务不夹");
        assert_eq!(clamp_to_lease(idle, T0, None, None), idle);
        assert_eq!(clamp_to_lease(idle, lease + 1, Some(T0), Some(lease)), lease + 1, "到期已过夹到现值");
        assert_eq!(clamp_to_lease(T0 + 1_000_000_000, T0, Some(T0), Some(lease)), T0 + 1_000_000_000, "更短的帽不被夹长");
    }

    /// serve 回环的模型（纯逻辑面）：属主 A 事务在途时 B 的 SUBMIT 判 Busy →
    /// 入队不快答；A 收口的那一拍，回环顶先把队首 B 放行、再收同一拍新到的 C
    /// （C 判 Busy 入队）；B 收口后 C 放行。转发序 = [A, B, C]——main.rs 的回环
    /// 就是这个次序（serve_waiters 在 poll 之前），这里把它钉成可测的。
    #[test]
    fn serve_model_front_goes_before_new_arrivals() {
        const C: Handle = 33;
        fn arrive(arb: &mut PresentArb, q: &mut WaitQueue, order: &mut Vec<Handle>, ch: Handle, now: u64) {
            match arb.gate(now, ch, PresentOp::Submit) {
                ArbGate::Busy => {
                    assert_eq!(busy_action(PresentOp::Submit, false), BusyAction::Enqueue, "Busy 的 SUBMIT 要入队");
                    assert!(q.push(now, ch, &[9u8; 4], &[]), "入队");
                }
                _ => {
                    order.push(ch);
                    arb.on_sent(now, ch, PresentOp::Submit);
                }
            }
        }
        fn round_top(arb: &mut PresentArb, q: &mut WaitQueue, order: &mut Vec<Handle>, now: u64) {
            loop {
                match wait_serve_step(arb, q, false, 99, |_| true, now) {
                    WaitStep::Release(e) => {
                        order.push(e.ch);
                        arb.on_sent(now, e.ch, PresentOp::Submit);
                    }
                    WaitStep::Discard(_) => panic!("没有死通道"),
                    WaitStep::Hold => break,
                }
            }
        }
        let mut arb = PresentArb::new();
        let mut q = WaitQueue::new();
        let mut order = Vec::new();
        let mut now = T0;
        arrive(&mut arb, &mut q, &mut order, A, now); // A 占事务
        now += 1;
        arrive(&mut arb, &mut q, &mut order, B, now); // B 判 Busy → 入队
        assert_eq!(order, vec![A]);
        assert_eq!(q.len(), 1);
        now += 1;
        arb.on_sent(now, A, PresentOp::Release); // A 收口
        round_top(&mut arb, &mut q, &mut order, now); // 回环顶：B 先放行
        arrive(&mut arb, &mut q, &mut order, C, now); // 同一拍新到的 C：B 已占事务 → 入队
        assert_eq!(order, vec![A, B]);
        assert_eq!(q.front_ch(), Some(C));
        now += 1;
        arb.on_sent(now, B, PresentOp::Release);
        round_top(&mut arb, &mut q, &mut order, now);
        assert_eq!(order, vec![A, B, C]);
        assert!(q.is_empty());
    }
}
