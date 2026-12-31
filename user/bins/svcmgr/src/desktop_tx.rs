//! Desktop start transaction ledger（切片 4.3：ARM64 桌面部分启动失败逆序回滚）。
//!
//! 纯函数面：零句柄、零系统调用、零副作用。`svcmgr::main` 的 desktop
//! start/stop 事务按本账本逐步登记，失败时由账本给出**逆序撤销计划**；
//! 客机侧只执行计划，不自拟次序。单线程契约同 svcmgr 其余静态（serve 域
//! 独占——装配/撤销/监督不交叠）。

//!
//! 硬裁决（总纲方向 07 / 切片池 4.3）：
//! - 启动序固定 guifbd→inputd→wmd→launcher；登记必须按序，跳段即契约面破。
//! - 失败回到**事务前的已停止态**（实槽归零、模型 installed 保留——不是伪
//!   报卸载）；撤销严格逆序，launcher 的 wm 客户端须在 wmd 仍活时 DETACH，
//!   永不留孤儿 wm 客户端。
//! - 借用源（FRAME_SOURCE / FONT_VMO / 常驻 wm 控制端 / fs 别名 / wmd 常驻
//!   服务源）在撤销中**只借不关**：FONT_VMO 是 cache 所有，失败的借用者永
//!   不关共享源；stop 保留 FRAME_SOURCE。
//! - spawn 失败的礼物收口按 Fresh / Migrated 两形分治：Fresh（env send 前
//!   早退）礼物原值仍在调用方表 → 显式关；Migrated（env send 后退场）礼物
//!   已随消息迁走 → 零收口（再关 = -EBADF = 双关陷阱）。
//! - 一次性故障选择器只认精确哨兵，且只在非生产 steady 专用端点消费。

// 4.4 online layer ledgers live in berry-pkgtx so the package verifier and
// host receipt use one state machine; re-export them here as the svcmgr
// transaction surface required by the desktop service.
pub use berry_pkgtx::desktop::{InstallTxn, UninstallTxn};

/// 四个桌面基础子进程，按**启动序**排列（撤销 = 本序逆序）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Child {
    Guifbd = 0,
    Inputd = 1,
    Wmd = 2,
    Launcher = 3,
}

pub const START_ORDER: [Child; 4] = [Child::Guifbd, Child::Inputd, Child::Wmd, Child::Launcher];

/// The managed WM client must be detached after the launcher is gone and
/// before reaping wmd. Neither operation acknowledges the other one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManagedUndo {
    Detach(u32),
    Reap(Child),
}

impl Child {
    pub const fn idx(self) -> usize {
        self as usize
    }

    /// ps 账本名（`ps_exit` 入账用——与 svcmgr 现役登记名逐字同）。
    pub const fn ps_name(self) -> &'static [u8] {
        match self {
            Child::Guifbd => b"guifbd",
            Child::Inputd => b"inputd",
            Child::Wmd => b"gui-wmd",
            Child::Launcher => b"launcher",
        }
    }

    /// 串口标记用的短名。
    pub const fn tag(self) -> &'static [u8] {
        match self {
            Child::Guifbd => b"guifbd",
            Child::Inputd => b"inputd",
            Child::Wmd => b"wmd",
            Child::Launcher => b"launcher",
        }
    }

    /// 历史状态位序（`desktop status` 的 mask 位：guifbd=0x01、wmd=0x02、
    /// inputd=0x04、launcher=0x08——与启动序不同，是既有 wire 真值面）。
    pub const fn status_bit(self) -> u8 {
        match self {
            Child::Guifbd => 0x01,
            Child::Wmd => 0x02,
            Child::Inputd => 0x04,
            Child::Launcher => 0x08,
        }
    }

    /// 该子进程被撤销时须回收的通道源（**不含**任何借用源）。wmd 的两枚
    /// 常驻服务源留表（下次启动现 dup 重用）；FRAME_SOURCE 只借不关。
    pub const fn recycle(self) -> &'static [&'static str] {
        match self {
            Child::Launcher => &["wmcli", "appsvc"],
            Child::Wmd => &[],
            Child::Inputd => &["input"],
            Child::Guifbd => &["present", "hdi", "fbpipe"],
        }
    }
}

/// spawn 失败后的礼物所有权（berry-exec `SpawnNomem` 的纯镜像）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GiftState {
    /// env send 前早退：礼物原值仍在调用方表，显式关。
    Fresh,
    /// env send 后退场：礼物已随消息迁移，零收口。
    Migrated,
}

impl GiftState {
    /// 失败子进程自己的礼物是否仍由调用方收口。
    pub const fn close_gifts(self) -> bool {
        matches!(self, GiftState::Fresh)
    }
}

/// 事务内不可关闭的借用源（撤销计划的排除集）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Borrowed {
    /// 帧源端：start 只借、stop 保留；只有死亡监督才有权消费。
    FrameSource,
    /// 系统字库 VMO：cache 所有——失败的借用者永不关共享源。
    FontVmo,
    /// launcher 装配门 / attach·detach·subscribe 控制端常驻源。
    WmControl,
    /// fsmgr 请求端常驻别名（launcher 重装 fs gift 的现 dup 源）。
    FsAlias,
    /// wmd 两枚常驻服务源（wm_srv / push_srv）。
    WmdService,
}

/// 故障点（`etc/desktop-fault` 哨兵正文，精确字节匹配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultPoint {
    /// inputd 启动之后、wmd 之前：wmd 段真实 spawn 失败。
    AfterInputd,
    /// wmd 接手四源并订阅之后、launcher 之前：launcher 段真实 spawn 失败。
    BeforeLauncher,
    /// 稳态监督窗：真实终止 guifbd，随后由完整集合监督器收割。
    KillGuifbd,
    /// 稳态监督窗：真实终止 inputd，随后由完整集合监督器收割。
    KillInputd,
    /// 稳态监督窗：真实终止 gui-wmd，随后由完整集合监督器收割。
    KillWmd,
    /// 稳态监督窗：真实终止 launcher，随后由完整集合监督器收割。
    KillLauncher,
    /// 稳态监督窗的有界耗尽腿：重复终止 guifbd 直到 retry cap。
    KillGuifbdExhaust,
}

impl FaultPoint {
    pub const AFTER_INPUTD: &'static [u8] = b"after-inputd";
    pub const BEFORE_LAUNCHER: &'static [u8] = b"before-launcher";
    pub const KILL_GUIFBD: &'static [u8] = b"kill-guifbd";
    pub const KILL_INPUTD: &'static [u8] = b"kill-gui-inputd";
    pub const KILL_WMD: &'static [u8] = b"kill-gui-wmd";
    pub const KILL_LAUNCHER: &'static [u8] = b"kill-launcher";
    pub const KILL_GUIFBD_EXHAUST: &'static [u8] = b"kill-guifbd-exhaust";

    /// 哨兵正文解析：恰等（不剥空白、不认大小写变体）。
    pub fn parse(body: &[u8]) -> Option<Self> {
        // Share one exact byte comparison across all lengths (pager budget).
        const POINTS: &[(&[u8], FaultPoint)] = &[
            (FaultPoint::AFTER_INPUTD, FaultPoint::AfterInputd),
            (FaultPoint::BEFORE_LAUNCHER, FaultPoint::BeforeLauncher),
            (FaultPoint::KILL_GUIFBD, FaultPoint::KillGuifbd),
            (FaultPoint::KILL_INPUTD, FaultPoint::KillInputd),
            (FaultPoint::KILL_WMD, FaultPoint::KillWmd),
            (FaultPoint::KILL_LAUNCHER, FaultPoint::KillLauncher),
            (FaultPoint::KILL_GUIFBD_EXHAUST, FaultPoint::KillGuifbdExhaust),
        ];
        POINTS.iter().find_map(|&(name, point)| (body == name).then_some(point))
    }

    /// 该故障点落在哪一段（= 真实 spawn 失败的子进程）。
    pub const fn stage(self) -> Child {
        match self {
            FaultPoint::AfterInputd => Child::Wmd,
            FaultPoint::BeforeLauncher => Child::Launcher,
            FaultPoint::KillGuifbd | FaultPoint::KillGuifbdExhaust => Child::Guifbd,
            FaultPoint::KillInputd => Child::Inputd,
            FaultPoint::KillWmd => Child::Wmd,
            FaultPoint::KillLauncher => Child::Launcher,
        }
    }

    /// Runtime supervisor injection (as opposed to partial-start spawn failure).
    pub const fn is_runtime_kill(self) -> bool {
        matches!(
            self,
            FaultPoint::KillGuifbd
                | FaultPoint::KillInputd
                | FaultPoint::KillWmd
                | FaultPoint::KillLauncher
                | FaultPoint::KillGuifbdExhaust
        )
    }

    /// The exhaustion selector keeps injecting the same real child failure
    /// until the supervisor's bounded retry budget is consumed.
    pub const fn is_exhaustion(self) -> bool {
        matches!(self, FaultPoint::KillGuifbdExhaust)
    }
}

/// Runtime kill selector for a given child.  The partial-start selector above
/// remains separate so `desktop_rt_start` cannot consume a runtime fault early.
pub const fn runtime_fault_point_of(stage: Child) -> Option<FaultPoint> {
    match stage {
        Child::Guifbd => Some(FaultPoint::KillGuifbd),
        Child::Inputd => Some(FaultPoint::KillInputd),
        Child::Wmd => Some(FaultPoint::KillWmd),
        Child::Launcher => Some(FaultPoint::KillLauncher),
    }
}

pub const fn runtime_exhaustion_point_of(stage: Child) -> Option<FaultPoint> {
    match stage {
        Child::Guifbd => Some(FaultPoint::KillGuifbdExhaust),
        _ => None,
    }
}

/// 某一段对应的一次性故障点（只有 wmd / launcher 两段可注入）。
pub const fn fault_point_of(stage: Child) -> Option<FaultPoint> {
    match stage {
        Child::Wmd => Some(FaultPoint::AfterInputd),
        Child::Launcher => Some(FaultPoint::BeforeLauncher),
        _ => None,
    }
}

/// 一次性选择器的消费律：只有落在该段的故障才被取走；别段的故障留在
/// 选择器里等它的段（`Some` = 命中并清，调用方随即注入）。
pub fn fault_take(selector: &mut Option<FaultPoint>, stage: Child) -> Option<FaultPoint> {
    match (*selector, fault_point_of(stage)) {
        (Some(f), Some(want)) if f == want => selector.take(),
        _ => None,
    }
}

/// 撤销一步：先做什么、再做什么的纯描述（客机侧逐字执行）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UndoStep {
    pub child: Child,
    /// launcher：客户端先停（terminate/reap），wm 客户端 DETACH 必须在
    /// wmd 仍活时发——逆序天然保证 wmd 此刻在席。
    pub detach_on_live_wmd: bool,
    /// 本步回收的通道源名（串口 `rc <name>` 行逐名一枚 = 双关检测面）。
    pub recycle: &'static [&'static str],
}

/// 单线程启动事务账本。按代（generation）记录：已启动的子进程、失败段、
/// 失败子进程的礼物所有权、订阅投递结果与撤销进度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartTxn {
    generation: u32,
    /// 已启动并通过验证的子进程（启动序位图，bit = `Child::idx`）。
    started: u8,
    /// 失败段（含「已启动但活体验证不过」的段）。
    failed: Option<Child>,
    /// 失败子进程的礼物所有权（仅 spawn 失败时有意义）。
    gifts: Option<GiftState>,
    /// wm 订阅投递是否已验证（`Some(delivered)`）。
    wmsub: Option<bool>,
    /// 下一步待撤销的子进程（None = 撤销计划未开或已走完）。
    undo_next: Option<Child>,
    /// 已撤销的子进程（启动序位图）。
    undone: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxnError {
    /// 登记次序违背启动序（跳段 / 重登）。
    OutOfOrder,
    /// 事务已失败后再登记启动。
    AlreadyFailed,
    /// 撤销步与账本期望不符（客机执行偏离计划）。
    UndoMismatch,
}

impl StartTxn {
    /// 开启一代事务（代数由调用方递增供给；重试 = 新代）。
    pub const fn begin(generation: u32) -> Self {
        Self {
            generation,
            started: 0,
            failed: None,
            gifts: None,
            wmsub: None,
            undo_next: None,
            undone: 0,
        }
    }

    pub const fn generation(&self) -> u32 {
        self.generation
    }

    pub const fn failed(&self) -> Option<Child> {
        self.failed
    }

    pub const fn gift_state(&self) -> Option<GiftState> {
        self.gifts
    }

    pub const fn wmsub_delivered(&self) -> Option<bool> {
        self.wmsub
    }

    /// 已启动子进程的历史状态位序掩码（`desktop status` mask 的真值面：
    /// guifbd→0x01、+inputd→0x05、+wmd→0x07、+launcher→0x0f）。
    pub fn live_mask(&self) -> u8 {
        START_ORDER
            .iter()
            .filter(|c| self.started & (1 << c.idx()) != 0)
            .fold(0u8, |m, c| m | c.status_bit())
    }

    /// 四段全部启动并通过验证。
    pub const fn complete(&self) -> bool {
        self.failed.is_none() && self.started == 0b1111
    }

    /// 撤销是否已走完（实槽归零的账本面）。
    pub const fn undo_finished(&self) -> bool {
        self.failed.is_some() && self.undo_next.is_none() && self.undone == self.started
    }

    /// 登记一段启动成功。必须按启动序的下一段；事务已失败即拒。
    pub fn note_started(&mut self, child: Child) -> Result<(), TxnError> {
        if self.failed.is_some() {
            return Err(TxnError::AlreadyFailed);
        }
        let expected = START_ORDER[self.started.count_ones() as usize];
        if expected != child || self.started & (1 << child.idx()) != 0 {
            return Err(TxnError::OutOfOrder);
        }
        self.started |= 1 << child.idx();
        Ok(())
    }

    /// 登记订阅投递结果（wmd 段之后、launcher 段之前的可验证面）。
    pub fn note_wmsub(&mut self, delivered: bool) {
        self.wmsub = Some(delivered);
    }

    /// 登记某段 spawn 失败。失败段须是启动序的下一段（尚未启动）；礼物
    /// 所有权按 Fresh / Migrated 分治。返回逆序撤销计划。
    pub fn note_spawn_failed(&mut self, stage: Child, gifts: GiftState) -> Result<[Option<UndoStep>; 4], TxnError> {
        if self.failed.is_some() {
            return Err(TxnError::AlreadyFailed);
        }
        let expected = START_ORDER[self.started.count_ones() as usize];
        if expected != stage {
            return Err(TxnError::OutOfOrder);
        }
        self.failed = Some(stage);
        self.gifts = Some(gifts);
        self.undo_next = self.next_undo_child();
        Ok(self.undo_plan())
    }

    /// 登记某段「已启动但活体验证不过」（如 launcher 起后即死）：该段计入
    /// 撤销集。失败段须是启动序的最后一段已登记者。
    pub fn note_live_failed(&mut self, stage: Child) -> Result<[Option<UndoStep>; 4], TxnError> {
        if self.failed.is_some() || self.started & (1 << stage.idx()) == 0 {
            return Err(TxnError::AlreadyFailed);
        }
        if START_ORDER[self.started.count_ones() as usize - 1] != stage {
            return Err(TxnError::OutOfOrder);
        }
        self.failed = Some(stage);
        self.gifts = None;
        self.undo_next = self.next_undo_child();
        Ok(self.undo_plan())
    }

    /// Record a crash in an already complete desktop set.  Unlike
    /// [`note_live_failed`], the crashed child need not be the last start
    /// stage: the supervisor has already reaped it and must roll back every
    /// dependent sibling through the same reverse ledger.  Marking the failed
    /// slot undone up front keeps the plan honest (the reap already happened)
    /// and prevents a second terminate/reap or handle close.
    pub fn note_crashed(&mut self, stage: Child) -> Result<[Option<UndoStep>; 4], TxnError> {
        if self.failed.is_some() || self.started & (1 << stage.idx()) == 0 {
            return Err(TxnError::AlreadyFailed);
        }
        self.failed = Some(stage);
        self.gifts = None;
        self.undone |= 1 << stage.idx();
        self.undo_next = self.next_undo_child();
        Ok(self.undo_plan())
    }

    fn next_undo_child(&self) -> Option<Child> {
        self.undo_order()[0]
    }

    /// 逆序撤销计划（逆启动序；未启动的不在列，左对齐——`plan[0]` 恒为第一
    /// 步撤销，尾部补 None）。借用源永不在任何一步的回收清单里。
    pub fn undo_plan(&self) -> [Option<UndoStep>; 4] {
        let mut plan = [None; 4];
        for (dst, child) in plan.iter_mut().zip(self.undo_order().into_iter().flatten()) {
            *dst = Some(UndoStep {
                child,
                detach_on_live_wmd: child == Child::Launcher,
                recycle: child.recycle(),
            });
        }
        plan
    }

    /// 待撤销子进程的逆序清单（已撤销的不再出现——撤销进行中的剩余步；
    /// 左对齐，`[0]` = 下一步）。
    pub fn undo_order(&self) -> [Option<Child>; 4] {
        let mut order = [None; 4];
        let pending = START_ORDER.iter().rev().copied().filter(|c| {
            self.started & (1 << c.idx()) != 0 && self.undone & (1 << c.idx()) == 0
        });
        for (dst, child) in order.iter_mut().zip(pending) {
            *dst = Some(child);
        }
        order
    }

    /// 取下一步撤销（None = 无可撤销 / 已走完）。
    pub const fn peek_undo(&self) -> Option<Child> {
        self.undo_next
    }

    /// 客机报告「已撤销 `child`」。必须是账本期望的那一步（逆序执法）。
    pub fn note_undone(&mut self, child: Child) -> Result<(), TxnError> {
        match self.undo_next {
            Some(c) if c == child => {}
            _ => return Err(TxnError::UndoMismatch),
        }
        self.undone |= 1 << child.idx();
        self.undo_next = self.next_undo_child();
        Ok(())
    }

    /// Complete an in-progress rollback, returning the first protocol error.
    /// A missing DETACH ACK denies a new generation but must not prevent
    /// reaping the remaining children. A failed reap leaves its step pending
    /// for init-exit revocation. An empty replay is not a new successful stop.
    pub fn rollback_managed(
        &mut self,
        shell: &mut Option<u32>,
        mut perform: impl FnMut(ManagedUndo) -> Result<(), i32>,
    ) -> Result<(), i32> {
        if self.failed.is_none() || self.undo_next.is_none() {
            return Err(-22);
        }
        let mut detached = Ok(());
        while let Some(child) = self.peek_undo() {
            if child == Child::Wmd {
                if let Some(server_id) = shell.take() {
                    detached = perform(ManagedUndo::Detach(server_id));
                } else if self.started & (1 << Child::Launcher.idx()) != 0 {
                    detached = Err(-22);
                }
            }
            if let Err(rc) = perform(ManagedUndo::Reap(child)) {
                return detached.and(Err(rc));
            }
            self.note_undone(child).map_err(|_| -22)?;
        }
        detached
    }

    /// 撤销后应观测到的实槽（恒 0——事务回到已停止态）。
    pub const fn expected_mask_after_undo(&self) -> u8 {
        0
    }
}

/// 撤销 / 停机路径对借用源的处置：恒 `Keep`。任何把借用源列入回收的
/// 改动都会让本函数的单测与源码契约锁双红。
pub const fn borrowed_disposition(_b: Borrowed) -> bool {
    // true = 保留（不关）。本函数对四个借用源恒真——无分支即无漂移。
    true
}

/// 检查一份撤销计划是否违法地回收了借用源（防御面：客机把回收名映射
/// 回源时用）。借用源的标记名（串口 `rc <name>` 行用）在此单源列出。
pub const BORROWED_TAGS: [&str; 5] = ["framesrc", "fontvmo", "wmctl", "fs", "wmsrv"];

pub fn plan_touches_borrowed(plan: &[Option<UndoStep>; 4]) -> bool {
    let mut hit = false;
    for step in plan.iter().flatten() {
        for name in step.recycle.iter() {
            if BORROWED_TAGS.contains(name) {
                hit = true;
            }
        }
    }
    hit
}

// ---- 串口诊断行（纯格式面：定长缓冲、零 panic——行长由本模块单测钉死）----

pub const TX_LINE_MAX: usize = 64;
const TX_PREFIX: &[u8] = b"eco: steady: tx gen=";

fn push_dec(out: &mut [u8], n: &mut usize, v: u64) {
    let mut digits = [0u8; 10];
    let mut d = digits.len();
    let mut v = v.max(1);
    while v > 0 {
        d -= 1;
        digits[d] = b'0' + (v % 10) as u8;
        v /= 10;
    }
    let g = &digits[d..];
    out[*n..*n + g.len()].copy_from_slice(g);
    *n += g.len();
}

fn push_hex8(out: &mut [u8], n: &mut usize, v: u8) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out[*n] = b'0';
    out[*n + 1] = b'x';
    out[*n + 2] = HEX[usize::from(v >> 4)];
    out[*n + 3] = HEX[usize::from(v & 0xf)];
    *n += 4;
}

/// `eco: steady: tx gen=<gen> <body>\n`；正文超长即截断（永不越界）。
pub fn format_tx_line(out: &mut [u8; TX_LINE_MAX], gen: u32, body: &[u8]) -> usize {
    let mut n = TX_PREFIX.len();
    out[..n].copy_from_slice(TX_PREFIX);
    push_dec(out, &mut n, u64::from(gen));
    out[n] = b' ';
    n += 1;
    let m = body.len().min(out.len() - n - 1);
    out[n..n + m].copy_from_slice(&body[..m]);
    out[n + m] = b'\n';
    n + m + 1
}

/// `fault stage=<tag> mask=0xNN`（故障时的实槽 + 失败段）。
pub fn format_fault_body(out: &mut [u8; 32], stage: Child, mask: u8) -> usize {
    const HEAD: &[u8] = b"fault stage=";
    const TAIL: &[u8] = b" mask=";
    let mut n = HEAD.len();
    out[..n].copy_from_slice(HEAD);
    out[n..n + stage.tag().len()].copy_from_slice(stage.tag());
    n += stage.tag().len();
    out[n..n + TAIL.len()].copy_from_slice(TAIL);
    n += TAIL.len();
    push_hex8(out, &mut n, mask);
    n
}

/// `<label> mask=0xNN`（事务终态：stop / undone / ok）。
pub fn format_end_body(out: &mut [u8; 24], label: &[u8], mask: u8) -> usize {
    const TAIL: &[u8] = b" mask=";
    let mut n = label.len();
    out[..n].copy_from_slice(label);
    out[n..n + TAIL.len()].copy_from_slice(TAIL);
    n += TAIL.len();
    push_hex8(out, &mut n, mask);
    n
}

/// `undo <tag>` / `rc <name>`（撤销步与通道源回收行）。
pub fn format_step_body(out: &mut [u8; 24], kind: &[u8], name: &[u8]) -> usize {
    out[..kind.len()].copy_from_slice(kind);
    out[kind.len()] = b' ';
    out[kind.len() + 1..kind.len() + 1 + name.len()].copy_from_slice(name);
    kind.len() + 1 + name.len()
}

// Runtime self-heal receipt.  The line is deliberately bounded to one channel
// frame and is built in the caller's stack buffer; it does not add a permanent
// supervisor window or an ABI field.  `tree_ready`/`tree_ok` stay explicit
// NOT_PROVEN because process recovery is not a semantic-tree observation.
pub const SELFHEAL_RECEIPT_MAX: usize = 256;

/// Emit the machine receipt from observed supervisor transitions only.
/// `tree_ready` and `tree_ok` are intentionally not derived from any process
/// bit; callers must keep them NOT_PROVEN until a separate semantic-tree probe
/// supplies evidence.
pub fn format_selfheal_receipt(
    out: &mut [u8; SELFHEAL_RECEIPT_MAX],
    child: Child,
    restarted: bool,
) -> usize {
    let mut n = 0;
    let head = b"berry.desktop-selfheal.v1 child=";
    out[..head.len()].copy_from_slice(head);
    n += head.len();
    out[n..n + child.tag().len()].copy_from_slice(child.tag());
    n += child.tag().len();
    // The caller reaches this formatter only after a real TERMINATED poll,
    // reap and reverse undo.  Keeping the transition fields literal avoids a
    // second state machine and leaves tree readiness independent.
    let tail = b" detected=1 reaped=1 rolled_back=1 restarted=0 tree_ready=NOT_PROVEN\n";
    out[n..n + tail.len()].copy_from_slice(tail);
    if restarted {
        // The two flags are adjacent fixed-width values in the bounded tail.
        out[n + 45] = b'1';
    }
    n += tail.len();
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn children(plan: &[Option<UndoStep>; 4]) -> Vec<Child> {
        plan.iter().flatten().map(|s| s.child).collect()
    }

    #[test]
    fn start_order_projects_historical_status_mask() {
        let mut tx = StartTxn::begin(1);
        assert_eq!(tx.live_mask(), 0);
        tx.note_started(Child::Guifbd).unwrap();
        assert_eq!(tx.live_mask(), 0x01);
        tx.note_started(Child::Inputd).unwrap();
        // 历史位序：inputd 的位（0x04）在 wmd（0x02）之后——after-inputd 故障
        // 面观测到的实槽恰为 0x05。
        assert_eq!(tx.live_mask(), 0x05);
        tx.note_started(Child::Wmd).unwrap();
        assert_eq!(tx.live_mask(), 0x07);
        tx.note_wmsub(true);
        tx.note_started(Child::Launcher).unwrap();
        assert_eq!(tx.live_mask(), 0x0f);
        assert!(tx.complete());
        assert_eq!(tx.wmsub_delivered(), Some(true));
    }

    #[test]
    fn staged_start_rejects_skips_repeats_and_post_failure() {
        let mut tx = StartTxn::begin(1);
        assert_eq!(tx.note_started(Child::Wmd), Err(TxnError::OutOfOrder));
        tx.note_started(Child::Guifbd).unwrap();
        assert_eq!(tx.note_started(Child::Guifbd), Err(TxnError::OutOfOrder));
        assert_eq!(tx.note_started(Child::Launcher), Err(TxnError::OutOfOrder));
        tx.note_started(Child::Inputd).unwrap();
        let _ = tx.note_spawn_failed(Child::Wmd, GiftState::Fresh).unwrap();
        assert_eq!(tx.note_started(Child::Wmd), Err(TxnError::AlreadyFailed));
        assert_eq!(tx.note_spawn_failed(Child::Wmd, GiftState::Fresh), Err(TxnError::AlreadyFailed));
        assert!(!tx.complete());
    }

    #[test]
    fn after_inputd_fault_undoes_two_children_in_reverse_order() {
        let mut tx = StartTxn::begin(1);
        tx.note_started(Child::Guifbd).unwrap();
        tx.note_started(Child::Inputd).unwrap();
        let plan = tx.note_spawn_failed(Child::Wmd, GiftState::Fresh).unwrap();
        assert_eq!(tx.failed(), Some(Child::Wmd));
        assert_eq!(tx.live_mask(), 0x05, "fault keeps the real slots at the failing stage");
        assert_eq!(children(&plan), vec![Child::Inputd, Child::Guifbd]);
        assert_eq!(plan[0].unwrap().recycle, &["input"]);
        assert_eq!(plan[1].unwrap().recycle, &["present", "hdi", "fbpipe"]);
        assert!(!plan.iter().flatten().any(|s| s.detach_on_live_wmd));
        assert!(!plan_touches_borrowed(&plan));
        assert_eq!(tx.gift_state(), Some(GiftState::Fresh));
        assert!(tx.gift_state().unwrap().close_gifts());
        assert_eq!(tx.peek_undo(), Some(Child::Inputd));
        assert_eq!(tx.note_undone(Child::Guifbd), Err(TxnError::UndoMismatch), "forward-order undo is rejected");
        tx.note_undone(Child::Inputd).unwrap();
        tx.note_undone(Child::Guifbd).unwrap();
        assert!(tx.undo_finished());
        assert_eq!(tx.expected_mask_after_undo(), 0);
        // 账本是回执面：故障时的实槽记录保留（撤销后实槽归零由客机实测
        // `desktop_real_mask()` 印在 `undone mask=` 行，不回写账本）。
        assert_eq!(tx.live_mask(), 0x05);
    }

    #[test]
    fn before_launcher_fault_undoes_three_children_and_keeps_wmd_sources() {
        let mut tx = StartTxn::begin(1);
        for c in START_ORDER[..3].iter().copied() {
            tx.note_started(c).unwrap();
        }
        let plan = tx.note_spawn_failed(Child::Launcher, GiftState::Fresh).unwrap();
        assert_eq!(tx.live_mask(), 0x07);
        assert_eq!(children(&plan), vec![Child::Wmd, Child::Inputd, Child::Guifbd]);
        // wmd 段：无回收（wm_srv/push_srv 常驻源留表重用，present/hdi 归 guifbd）。
        assert_eq!(plan[0].unwrap().recycle, &[] as &[&str]);
        assert!(!plan_touches_borrowed(&plan));
        for c in [Child::Wmd, Child::Inputd, Child::Guifbd] {
            tx.note_undone(c).unwrap();
        }
        assert!(tx.undo_finished());
        assert_eq!(tx.peek_undo(), None);
    }

    #[test]
    fn launcher_live_failure_detaches_while_wmd_still_alive() {
        let mut tx = StartTxn::begin(1);
        for c in START_ORDER {
            tx.note_started(c).unwrap();
        }
        let plan = tx.note_live_failed(Child::Launcher).unwrap();
        let order = children(&plan);
        assert_eq!(order, vec![Child::Launcher, Child::Wmd, Child::Inputd, Child::Guifbd]);
        assert!(plan[0].unwrap().detach_on_live_wmd, "launcher DETACH precedes wmd teardown");
        assert!(plan[1..].iter().flatten().all(|s| !s.detach_on_live_wmd));
        assert!(!plan_touches_borrowed(&plan));
        assert_eq!(tx.gift_state(), None);
        for c in order {
            tx.note_undone(c).unwrap();
        }
        assert!(tx.undo_finished());
    }

    #[test]
    fn live_failure_requires_the_stage_to_have_started() {
        let mut tx = StartTxn::begin(1);
        assert_eq!(tx.note_live_failed(Child::Guifbd), Err(TxnError::AlreadyFailed));
        tx.note_started(Child::Guifbd).unwrap();
        tx.note_started(Child::Inputd).unwrap();
        assert_eq!(tx.note_live_failed(Child::Guifbd), Err(TxnError::OutOfOrder), "only the last started stage may fail its live check");
        // guifbd 起后交接验证不过：它已启动，计入撤销集。
        let mut early = StartTxn::begin(2);
        early.note_started(Child::Guifbd).unwrap();
        let plan = early.note_live_failed(Child::Guifbd).unwrap();
        assert_eq!(children(&plan), vec![Child::Guifbd]);
    }

    #[test]
    fn managed_detach_failure_drains_without_authorizing_restart() {
        use ManagedUndo::{Detach, Reap};
        for status in [Ok(()), Err(-110), Err(-9)] {
            let mut tx = StartTxn::begin(7);
            for child in START_ORDER {
                tx.note_started(child).unwrap();
            }
            tx.note_live_failed(Child::Launcher).unwrap();
            let mut steps = Vec::new();
            let mut shell = Some(71);
            let stop = tx.rollback_managed(&mut shell, |op| {
                steps.push(op);
                if matches!(op, Detach(_)) { status } else { Ok(()) }
            });
            assert_eq!(steps, [Reap(Child::Launcher), Detach(71), Reap(Child::Wmd),
                               Reap(Child::Inputd), Reap(Child::Guifbd)]);
            assert_eq!(stop, status);
            assert_eq!(shell, None);
            assert!(tx.undo_finished());
            assert!(tx.rollback_managed(&mut shell, |_| panic!("reap twice")).is_err());
        }
    }

    #[test]
    fn managed_reap_failure_is_not_erased_or_marked_done() {
        for ack in [Ok(()), Err(-110)] {
            let mut tx = StartTxn::begin(7);
            for child in START_ORDER { tx.note_started(child).unwrap(); }
            tx.note_live_failed(Child::Launcher).unwrap();
            let result = tx.rollback_managed(&mut Some(1), |op| match op {
                ManagedUndo::Detach(_) => ack,
                ManagedUndo::Reap(Child::Wmd) => Err(-9),
                _ => Ok(()),
            });
            assert_eq!(result, ack.and(Err(-9)));
            assert_eq!(tx.peek_undo(), Some(Child::Wmd));
            assert!(!tx.undo_finished());
        }
    }

    #[test]
    fn crashed_child_is_reaped_once_and_siblings_undo_in_reverse_order() {
        let mut tx = StartTxn::begin(9);
        for c in START_ORDER {
            tx.note_started(c).unwrap();
        }
        let plan = tx.note_crashed(Child::Inputd).unwrap();
        assert_eq!(children(&plan), vec![Child::Launcher, Child::Wmd, Child::Guifbd]);
        assert_eq!(tx.peek_undo(), Some(Child::Launcher));
        for c in [Child::Launcher, Child::Wmd, Child::Guifbd] {
            tx.note_undone(c).unwrap();
        }
        assert!(tx.undo_finished());
        assert_eq!(tx.expected_mask_after_undo(), 0);
    }

    #[test]
    fn gift_state_distinguishes_fresh_from_migrated() {
        assert!(GiftState::Fresh.close_gifts());
        assert!(!GiftState::Migrated.close_gifts(), "migrated gifts are already gone: closing again is a double close");
        let mut tx = StartTxn::begin(7);
        tx.note_started(Child::Guifbd).unwrap();
        tx.note_started(Child::Inputd).unwrap();
        tx.note_started(Child::Wmd).unwrap();
        let _ = tx.note_spawn_failed(Child::Launcher, GiftState::Migrated).unwrap();
        assert_eq!(tx.gift_state(), Some(GiftState::Migrated));
        assert_eq!(tx.generation(), 7);
    }

    #[test]
    fn one_shot_selector_is_consumed_only_by_its_own_stage() {
        // before-launcher：wmd 段的探测不得吞掉 launcher 故障（实靴抓到的
        // 先 swap 后比较缺陷——别段命中即清 = 注入缺席）。
        let mut sel = Some(FaultPoint::BeforeLauncher);
        assert_eq!(fault_take(&mut sel, Child::Guifbd), None);
        assert_eq!(fault_take(&mut sel, Child::Inputd), None);
        assert_eq!(fault_take(&mut sel, Child::Wmd), None);
        assert_eq!(sel, Some(FaultPoint::BeforeLauncher), "a foreign stage must not clear the selector");
        assert_eq!(fault_take(&mut sel, Child::Launcher), Some(FaultPoint::BeforeLauncher));
        assert_eq!(sel, None, "one fault per boot: the retry finds no selector");
        assert_eq!(fault_take(&mut sel, Child::Launcher), None);
        // after-inputd：inputd 之后的 wmd 段命中即清；同靴重试不再命中。
        let mut sel = Some(FaultPoint::AfterInputd);
        assert_eq!(fault_take(&mut sel, Child::Launcher), None);
        assert_eq!(sel, Some(FaultPoint::AfterInputd));
        assert_eq!(fault_take(&mut sel, Child::Wmd), Some(FaultPoint::AfterInputd));
        assert_eq!(fault_take(&mut sel, Child::Wmd), None);
        assert_eq!(fault_point_of(Child::Guifbd), None);
        assert_eq!(fault_point_of(Child::Inputd), None);
    }

    #[test]
    fn fault_point_parses_exactly_and_maps_to_stage() {
        assert_eq!(FaultPoint::parse(b"after-inputd"), Some(FaultPoint::AfterInputd));
        assert_eq!(FaultPoint::parse(b"before-launcher"), Some(FaultPoint::BeforeLauncher));
        assert_eq!(FaultPoint::parse(b"kill-guifbd"), Some(FaultPoint::KillGuifbd));
        assert_eq!(FaultPoint::parse(b"kill-gui-inputd"), Some(FaultPoint::KillInputd));
        assert_eq!(FaultPoint::parse(b"kill-gui-wmd"), Some(FaultPoint::KillWmd));
        assert_eq!(FaultPoint::parse(b"kill-launcher"), Some(FaultPoint::KillLauncher));
        assert_eq!(FaultPoint::parse(b"kill-guifbd-exhaust"), Some(FaultPoint::KillGuifbdExhaust));
        for bad in [&b"after-inputd\n"[..], b"after-Inputd", b" before-launcher", b"before-launcher\n", b"", b"after-launcher", b"kill-guifbd\n"] {
            assert_eq!(FaultPoint::parse(bad), None, "{bad:?}");
        }
        assert_eq!(FaultPoint::AfterInputd.stage(), Child::Wmd);
        assert_eq!(FaultPoint::BeforeLauncher.stage(), Child::Launcher);
        assert_eq!(FaultPoint::KillGuifbd.stage(), Child::Guifbd);
        assert_eq!(FaultPoint::KillInputd.stage(), Child::Inputd);
        assert_eq!(FaultPoint::KillWmd.stage(), Child::Wmd);
        assert_eq!(FaultPoint::KillLauncher.stage(), Child::Launcher);
        assert!(FaultPoint::KillGuifbd.is_runtime_kill());
        assert!(FaultPoint::KillGuifbdExhaust.is_exhaustion());
        assert_eq!(runtime_fault_point_of(Child::Launcher), Some(FaultPoint::KillLauncher));
        assert_eq!(runtime_exhaustion_point_of(Child::Guifbd), Some(FaultPoint::KillGuifbdExhaust));
    }

    #[test]
    fn borrowed_sources_are_never_recycled() {
        for b in [Borrowed::FrameSource, Borrowed::FontVmo, Borrowed::WmControl, Borrowed::FsAlias, Borrowed::WmdService] {
            assert!(borrowed_disposition(b));
        }
        let mut tx = StartTxn::begin(1);
        for c in START_ORDER {
            tx.note_started(c).unwrap();
        }
        let plan = tx.note_live_failed(Child::Launcher).unwrap();
        assert!(!plan_touches_borrowed(&plan));
        // 变异面：任一步回收清单里混进借用源即红。
        let mut poisoned = plan;
        poisoned[1] = Some(UndoStep { child: Child::Wmd, detach_on_live_wmd: false, recycle: &["fontvmo"] });
        assert!(plan_touches_borrowed(&poisoned));
        let mut poisoned2 = plan;
        poisoned2[3] = Some(UndoStep { child: Child::Guifbd, detach_on_live_wmd: false, recycle: &["present", "framesrc"] });
        assert!(plan_touches_borrowed(&poisoned2));
    }

    #[test]
    fn ps_names_and_tags_match_svcmgr_ledger() {
        assert_eq!(Child::Wmd.ps_name(), b"gui-wmd");
        assert_eq!(Child::Inputd.ps_name(), b"inputd");
        assert_eq!(Child::Guifbd.ps_name(), b"guifbd");
        assert_eq!(Child::Launcher.ps_name(), b"launcher");
        assert_eq!(Child::Wmd.tag(), b"wmd");
    }

    #[test]
    fn diagnostic_lines_are_exact_and_bounded() {
        let mut line = [0u8; TX_LINE_MAX];
        let n = format_tx_line(&mut line, 2, b"fault stage=launcher mask=0x07");
        assert_eq!(&line[..n], b"eco: steady: tx gen=2 fault stage=launcher mask=0x07\n");
        let n = format_tx_line(&mut line, 12, b"rc input");
        assert_eq!(&line[..n], b"eco: steady: tx gen=12 rc input\n");
        // Overlong body truncates instead of panicking (no_std panic = abort).
        let n = format_tx_line(&mut line, 1, &[b'x'; 200]);
        assert_eq!(n, TX_LINE_MAX);
        assert_eq!(line[TX_LINE_MAX - 1], b'\n');
        let mut body = [0u8; 32];
        let n = format_fault_body(&mut body, Child::Wmd, 0x05);
        assert_eq!(&body[..n], b"fault stage=wmd mask=0x05");
        let n = format_fault_body(&mut body, Child::Launcher, 0x07);
        assert_eq!(&body[..n], b"fault stage=launcher mask=0x07");
        assert!(n <= body.len());
        let mut end = [0u8; 24];
        for label in [b"stop".as_slice(), b"undone", b"ok"] {
            let n = format_end_body(&mut end, label, 0);
            assert_eq!(&end[..n], [label, b" mask=0x00"].concat());
        }
        let mut step = [0u8; 24];
        let n = format_step_body(&mut step, b"undo", Child::Guifbd.tag());
        assert_eq!(&step[..n], b"undo guifbd");
        let n = format_step_body(&mut step, b"rc", Child::Guifbd.recycle()[1].as_bytes());
        assert_eq!(&step[..n], b"rc hdi");
        // Every (kind, name) pair the guest can emit fits its buffer.
        for c in START_ORDER {
            assert!(format_step_body(&mut step, b"undo", c.tag()) <= step.len());
            for name in c.recycle() {
                assert!(format_step_body(&mut step, b"rc", name.as_bytes()) <= step.len());
            }
        }
    }
}
