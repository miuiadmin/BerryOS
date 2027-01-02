//! pump —— 帧循环骨架 embedder（波3-件⑦ 抽取自 berry-launcher
//! frameloop.rs 的通用半程；行为零变化——应用特化经 [`HostHooks`]
//! 回调注入，操作序逐字保真）。
//!
//! 帧循环体（launcher frameloop.rs 原序承袭）：
//!
//! ```text
//! present GETINFO 断言 → 跨代清账（RELEASE_WAIT，ST_BUSY 步进重试）→ 帧
//! 缓冲 VMO 三连
//! （create/commit/map）→ glyph scratch 堆置 → set_vsync + wake 起振
//! → loop {
//!   hooks.on_head（时钟续摆/armed 复位等应用特化）
//!   → input 泵（上轮 INPUT_POLL 应答收 + push_pointer/键盘帧 on_key
//!     分流；再挂下一轮；在途超 60s stale-reset 自愈；通道错退避重探
//!     ——1s/4s/16s 帽 60s 循环，永不永久断）
//!   → ui.pump_input_at（C′/A′ 合规：当前时钟自算重采样目标 + 内建
//!     wake 时序）→ hooks.on_msgs（Click/翻页分发）
//!   → hooks.on_tick（snap 动画步进）
//!   → render_frame（跳过帧不提交——damage 空集零 SUBMIT 零 RPC；B2
//!     高像素域 30Hz 落画节流拍整拍不进 render_frame，见渲染段注）
//!   → [drew] 光栅进帧 VMO → SUBMIT（FULL xor K；fresh READ dup 别名
//!     ——send 即 take）→ FRAME_CALLBACK（断 PRESENTED）→
//!     note_presented（credits 真值重同步）→ RELEASE（归还别名即关；
//!     ST_BUSY 步进重试——FRAME_TIMING/VOTE 同）
//!     → hooks.on_presented（首帧标记位——LAUNCH ok 类面归应用）
//!   → vote（票面变化才发）
//!   → hooks.on_frame（自测状态机/click-ready 谓词等）
//!   → wait_many [wm READABLE (+input READABLE) (+cfg.evt READABLE)] + deadline =
//!     min(next_wakeup, now+IDLE 帽, hooks.extra_deadline；B2 节流拍
//!     直接钉开窗沿——见等待段注）
//! }
//! ```
//!
//! **稳态 = 非燃 CPU 阻塞形**：Idle 相 next_wakeup=None → deadline 落
//! now+10s IDLE 帽，单次 wait_many 睡满——10s 一轮回零渲染零 RPC。
//!
//! **背压 = 结构性**：Credits 无公开读面 → embedder 义务形——
//! SUBMIT→FRAME_CALLBACK→RELEASE 严格内联串行，在途恒 ≤1 <
//! CREDITS_MAX=2；note_presented(credits_remaining) 以服务端应答为真值
//! 重同步引擎簿记。
//!
//! **帧 VMO 一次三连**（gfxdemo raw 形同源）：create→commit→map @
//! [`FRAME_VA`]——libc mmap 禁用：SUBMIT 随行须本 VMO 的 dup 别名；
//! 每帧 SUBMIT fresh READ dup（send 即 take——原 vmo handle 恒留本表）。
//!
//! host 测试面：damage 包络/整帧判据/等待帽推算三纯函数——帧循环本体
//! `cfg(not(test))`（berry-sys 符号宿主不存在，berry-fsclient 先例）。

#[cfg(not(test))]
use alloc::format;
#[cfg(not(test))]
use alloc::vec;
use berry_gfx::cmd::Rect as GfxRect;
#[cfg(not(test))]
use berry_gfx::cmd::{CommandEncoder, GlyphPos};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::PassDescriptor;
use berry_gfx::queue::Queue;
// 无条件：HostHooks::on_panel_caps 签名引用 gp::PanelCapsRep（纯 wire
// 类型——host 测试面可见；guiproto 本 host 安全零 syscall 面）。
use berry_guiproto as gp;
use berry_sys::Handle;
#[cfg(not(test))]
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_handle_duplicate, berry_object_wait_many,
    berry_object_wait_one, berry_thread_sleep, berry_vmar_map, berry_vmo_commit, berry_vmo_create,
    BERRY_ERR_AGAIN, BERRY_ERR_BUSY, BERRY_ERR_TIMEDOUT, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE,
    SIGNAL_READABLE, SIGNAL_WRITABLE,
};
use berry_ui::damage::DamageSet;
use berry_ui::desc::MsgBuf;
#[cfg(not(test))]
use berry_ui::frame::VoteBallot;
use berry_ui::frame::SOFT_RENDER_HEAVY_PX;
use berry_ui::swipe::SNAP_PAINT_MIN_NS;
#[cfg(not(test))]
use berry_ui::hit::PtrEvent;
use berry_ui::UiMain;
use berry_ui::TextScratch;

#[cfg(not(test))]
use crate::host::diag;
#[cfg(not(test))]
use crate::rpc::{close_h, enc_req, fail, now, rpc};

/// 帧缓冲映射 VA（gfxdemo 同位：mmap VA 窗 [0x5000_0000,0x6000_0000) 内
/// 固定位 +16MiB——与假想 first-fit 分配零交叠的防御位；页对齐）。
///
/// 用户态固定映射位占用表（[0x5000_0000, 0x6000_0000) 内每 16MiB 一格，新加固定位先对表再全仓搜）：
/// - `+0`    （0x5000_0000）：libc mmap first-fit 底段
/// - `+16MiB`（0x5100_0000）：应用帧缓冲 [`FRAME_VA`]
/// - `+32MiB`（0x5200_0000）：启动器壁纸缓存（`berry-launcher/src/wallcache.rs` `WALLCACHE_VA`）
/// - `+48MiB`（0x5300_0000）：空（旧字库位，留作间隔）
/// - `+64MiB`（0x5400_0000）：系统字库与符号包（`svcmgr/src/fontgift.rs` `FONT_VA`）
/// - `+80MiB`（0x5500_0000）：启动器多任务虚化底图（`berry-launcher/src/wallcache.rs` `BLURCACHE_VA`）
/// - `+96MiB`（0x5600_0000）：界面 SDK 透明系统墨面帧缓冲（[`INK_FRAME_VA`]）
/// - `+112MiB`（0x5700_0000）：启动器多任务卡片缩略图池（`berry-launcher/src/wallcache.rs` `THUMBCACHE_VA`）
pub const FRAME_VA: usize = 0x5100_0000;

/// 透明系统墨面帧缓冲映射 VA（mmap VA 窗 [0x5000_0000,0x6000_0000) 内的固定
/// 位 +96MiB——首次提交墨面时按需建 VMO，桌面态与无铺到边应用的靴零分配）。
///
/// 用户态固定位单源对照表见 [`FRAME_VA`]（0x50–0x57 全列）。
/// 2026-12-03 实抓：首版把墨面放在 0x5200_0000，与壁纸缓存同位，铺到边应用一开
/// 启动器 `ink vmar map` 失败即 `fail` 退出（监督重启后桌面在、应用窗留在表里）。
pub const INK_FRAME_VA: usize = 0x5600_0000;

/// 透明系统墨面的 SUBMIT `surface_id`（与 `guifbd::INK_SURFACE_ID` 同值互钉）。
pub const INK_SURFACE_ID: u32 = 0xFFFE;

/// 本帧 SUBMIT 的 `surface_id` 选路（纯函数）：`is_ink` 为真走 [`INK_SURFACE_ID`]，
/// 否则沿用 `default_id`。
pub const fn submit_surface_id(default_id: u32, is_ink: bool) -> u32 {
    if is_ink { INK_SURFACE_ID } else { default_id }
}

/// 高像素软渲染域的 30Hz 落画节流判据（纯函数）：透明系统墨面（`ink_surface == true`）不节流
/// ——墨面只画状态栏与导航带三小块，且启动器 `flush_band` 每拍会排空累积 damage；若在开应用
/// 放大动画结束 33ms 内进前台被本拍跳过，下一拍 `flush_band` 会把首张全带墨面 damage 排空吃掉，
/// 令右侧状态图标与导航键整帧缺席。
pub const fn should_pace_beat(
    input_beat: bool,
    ink_surface: bool,
    anim_active: bool,
    last_draw_ns: u64,
    t_now: u64,
    px: u64,
) -> bool {
    !input_beat
        && !ink_surface
        && !anim_active
        && last_draw_ns != 0
        && t_now.saturating_sub(last_draw_ns) < SNAP_PAINT_MIN_NS
        && px > SOFT_RENDER_HEAVY_PX
}

/// IDLE 稳态等待帽（Idle 相撤定时器 → 10s 周期兜底醒，醒后跳过帧零提交
/// 再睡——非燃 CPU 阻塞形的定长节拍）。
pub const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// 输入 poll 在途超时帽：60s = 两个服务端 30s 帽周期（inputd
/// POLL_BLOCK_CAP_NS = 30s——活着的服务端最迟一个帽周期必应答；取两个
/// 周期 = 留整整一个周期的到货余量，逾此仍无应答即判应答被互截/丢失，
/// 回环顶 stale-reset 复位重挂——单在途模型「无超时无自愈」死相的
/// 终结面）。
pub const INPUT_STALE_CAP_NS: u64 = 60 * 1_000_000_000;

/// 输入 poll 应答采样打印周期：每第 100 个应答打一行 events/EAGAIN
/// 诊断（一次性 input_logged 旗退役后的节拍；错误路径不受此门恒必打）。
pub const INPUT_LOG_EVERY: u64 = 100;

/// 输入通道断连退避步进表（P3 韧性刀）：recv 硬错/arm 失败后不再置
/// hi=0 永久断（「一条 diag 即终审」旧面退役），改按连续失败次数退避
/// 重探——1s/4s/16s；重探成功即复位步进表（下次失败从 1s 重新起算）。
pub const INPUT_REARM_BACKOFF_STEPS_NS: [u64; 3] =
    [1 * 1_000_000_000, 4 * 1_000_000_000, 16 * 1_000_000_000];

/// 退避封顶（第 4 次连续失败起恒取此值循环重探）：真死通道以 60s 周期
/// 恒探——永不放弃（瞬时抖动 1s 即愈）也永不自旋（60s 一发零 RPC）。
pub const INPUT_REARM_BACKOFF_CAP_NS: u64 = 60 * 1_000_000_000;

/// SUBMIT/FRAME_CALLBACK 1B ST_BUSY 拒答重试总帽（present 单飞仲裁面）：wmd presarb
///（gui-wmd 侧 ArbGate::Busy 分支）对他客户端事务在途的 SUBMIT 快答 ST_BUSY。帽取 8s >
/// 属主租约 PRESENT_LEASE_NS=5s——租约只管属主中途沉默的形；属主连续提交时每个事务都刷新
/// 租约，本端可以让位到帽（GUI 根修 D03 实抓：相机 10fps 在前，启动器连续 80 次快答）。到帽
/// 的处置按 op 分：SUBMIT 到帽 = 丢本帧不 fail（帧尚未入途，快答未转发、随行别名已关收，
/// guifbd 侧零残留）；FRAME_CALLBACK/RELEASE/FRAME_TIMING/VOTE 到帽 = fail（帧已在途或链路
/// 真断，交给宿主收口）。
pub const PRESENT_BUSY_RETRY_CAP_NS: u64 = 8 * 1_000_000_000;

/// ST_BUSY 步进重试步进（100ms——步进睡让出 CPU，醒即重验）。
pub const PRESENT_BUSY_RETRY_STEP_NS: u64 = 100 * 1_000_000;

/// ST_BUSY 步进抖动上限：每步在步进之上叠加 [0, 本值) 的伪随机抖动。固定 100ms 步进与取景器
/// 类应用的 100ms 帧周期同频——让位方每次醒来重试都落在属主事务收口前后的同一点上，可以无限
/// 期踩不进属主两次事务之间的空隙（GUI 根修 D03 实抓的锁相形）；抖动让重试相位每步随机走动，
/// 锁相在统计上不再成立。
pub const PRESENT_BUSY_RETRY_JITTER_NS: u64 = 32 * 1_000_000;

/// glyph scratch 容量（堆置；~30 短 label 富余——paint 对超容 run 截断
/// 尾字形，视觉面非正确性面）。
pub const SCRATCH_GLYPHS: usize = 1024;

/// K 矩形并集包络（增量 pass 的 dirty 域；纯函数，host 测试面）。
/// engine damage 恒 viewport 裁剪——u32 界内值；i32 折 try_from 饱和
/// 防御（gfx Rect 值域）。
pub fn damage_envelope(dmg: &DamageSet) -> GfxRect {
    let mut x0 = u32::MAX;
    let mut y0 = u32::MAX;
    let mut x1 = 0u32;
    let mut y1 = 0u32;
    for r in &dmg.rects[..dmg.count as usize] {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x.saturating_add(r.w));
        y1 = y1.max(r.y.saturating_add(r.h));
    }
    let (ew, eh) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    GfxRect::new(
        i32::try_from(x0).unwrap_or(0),
        i32::try_from(y0).unwrap_or(0),
        i32::try_from(ew).unwrap_or(0).max(0),
        i32::try_from(eh).unwrap_or(0).max(0),
    )
}

/// 整帧判据（纯函数，host 测试面）：FULL 旗或 count==0 非空集视同整帧
///（K>0 xor FULL 立法兜底——服务端「无 damage 不提交」双拒面）。
pub fn damage_is_full(dmg: &DamageSet) -> bool {
    dmg.full || dmg.count == 0
}

/// ST_BUSY 步进重试的分类（纯函数，host 测试面——[`busy_step`] 与
/// [`rpc_present_stable`] 的判定单源）：`cap_dl` = 调用点局部帽位，0 = 首次
/// 起算（就地写回 `now + PRESENT_BUSY_RETRY_CAP_NS`）。首次 BUSY 打一行诊断
/// 后睡一步；帽内睡一步（值 = 睡到的时刻）；帽到点 = CapReached（处置由调用
/// 点定：SUBMIT 丢帧，其余 fail）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BusyStep {
    FirstLog,
    Sleep(u64),
    CapReached,
}

/// ST_BUSY 步进重试判定（纯函数，host 测试面；见 [`BusyStep`]）。`jitter_ns` = 本步抖动
///（[`busy_jitter_ns`] 的产物，越界夹到上限内）。
pub fn busy_step_plan(cap_dl: &mut u64, now_ns: u64, jitter_ns: u64) -> BusyStep {
    if *cap_dl == 0 {
        *cap_dl = now_ns.saturating_add(PRESENT_BUSY_RETRY_CAP_NS);
        return BusyStep::FirstLog;
    }
    if now_ns >= *cap_dl {
        return BusyStep::CapReached;
    }
    BusyStep::Sleep(now_ns.saturating_add(PRESENT_BUSY_RETRY_STEP_NS)
        .saturating_add(jitter_ns.min(PRESENT_BUSY_RETRY_JITTER_NS - 1)))
}

/// 步进抖动（纯函数，host 测试面）：以调用点的单调钟读数做整数散列，取 [0,
/// [`PRESENT_BUSY_RETRY_JITTER_NS`]）。钟的低位随 RPC 往返抖动，足够当种子。
pub fn busy_jitter_ns(seed: u64) -> u64 {
    (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33) % PRESENT_BUSY_RETRY_JITTER_NS
}

/// SUBMIT 撞忙的诊断行帽（首忙行 `submit busy（present 单飞让位重试）` 与丢帧行 `submit busy: frame
/// dropped` 共用一顶；每进程合计至多打这么多行，之后静默）。
pub const SUBMIT_BUSY_LOG_MAX: u32 = 12;

/// SUBMIT 撞 ST_BUSY 之后怎么办（纯判定，host 测试面）：[`BusyVerdict::Retry`] = 睡一步重试；
/// [`BusyVerdict::Drop`] = 丢这一帧（见 [`busy_verdict`]）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BusyVerdict {
    Retry,
    Drop,
}

/// 可让位帧（前台态带内帧）撞忙后、丢帧前至少重试的次数：连续出帧的应用（相机 10 fps）帧间有约 93
/// 毫秒空隙，一步带抖动的重试（100 到 132 毫秒）落不进去就再试两步——首次撞忙即丢时每秒一帧的时钟
/// 带会每拍都落在同一个相位上，相机前台四分钟时钟不走字（f6-cam5-1 实抓）。最坏 3 步约 0.4 秒。
pub const PRESENT_BUSY_DROP_AFTER_TRIES: u32 = 3;

/// SUBMIT 撞忙的裁决：重试帽到点一律丢帧（帽 8 秒内他客户端事务在途、本端始终抢不到——连续出帧的
/// 应用在前台时的实测形；原先这里 `fail` 即 park，启动器进程活着却永不再响应输入）；宿主声明这一帧
/// 可让位时（前台态的带内帧——呼吸灯与时钟，丢了只是晚一拍）首次撞忙即丢，不进重试环，回环顶
/// 才能继续收发输入。丢帧无半在途：ST_BUSY 是快答，随行别名已被对端关收，本帧没进呈现链。丢帧
/// 之后睡一步（步进加抖动）再醒：立刻 wake 回环顶会立刻重画再撞——无退避的紧环。
/// `tries` = 本帧已经撞忙的次数（首次为 0）。
pub fn busy_verdict(plan: BusyStep, drop_on_busy: bool, tries: u32) -> BusyVerdict {
    match plan {
        BusyStep::CapReached => BusyVerdict::Drop,
        BusyStep::FirstLog | BusyStep::Sleep(_) => {
            if drop_on_busy && tries >= PRESENT_BUSY_DROP_AFTER_TRIES {
                BusyVerdict::Drop
            } else {
                BusyVerdict::Retry
            }
        }
    }
}

/// 稳态等待帽推算（纯函数，host 测试面）：min(引擎 next_wakeup, IDLE
/// 帽, 应用额外帽（armed 窗类）)——三者取最早，None 让位。
pub fn wait_deadline(next_wakeup: Option<u64>, t_now: u64, extra: Option<u64>) -> u64 {
    let cap = t_now.saturating_add(IDLE_CAP_NS);
    let mut d = next_wakeup.map_or(cap, |t| t.min(cap));
    if let Some(e) = extra {
        d = d.min(e);
    }
    d
}

/// 第 `consecutive_fails` 次连续失败后的下次重探延迟（纯函数，host
/// 测试面）：1/4/16s 步进表索引，越表封顶 60s 循环。0 视同 1（调用面
/// 恒传 ≥1，防御取首档）。改值须有意识地重估「瞬时抖动 1s 即愈 vs
/// 真死通道探频」契约。
pub fn input_rearm_backoff_ns(consecutive_fails: u64) -> u64 {
    let idx = usize::try_from(consecutive_fails.saturating_sub(1)).unwrap_or(usize::MAX);
    INPUT_REARM_BACKOFF_STEPS_NS
        .get(idx)
        .copied()
        .unwrap_or(INPUT_REARM_BACKOFF_CAP_NS)
}

/// 稳态等待集里宿主额外唤醒句柄的帽（[`HostHooks::extra_wake_handles`] 的写窗）。
/// 现役唯一的使用者是启动器：每个活应用的输入通道占一格（表帽
/// `berry-launcher` 的 `FEEDERS_MAX`，那边有编译期断言钉住不大于本帽）——
/// 2026-12-04 随活应用名额四提到六。
pub const EXTRA_WAKE_MAX: usize = 6;

/// 一帧 inputd 应答事件的去向（纯函数 [`input_dispatch`] 的结论）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputAction {
    /// 指针帧进引擎（`push_pointer`）。
    Push,
    /// 指针帧被宿主收下，不进引擎。
    HostPointer,
    /// 键盘帧交 `on_key`。
    OnKey,
    /// 键盘帧被宿主收下，不交 `on_key`。
    HostKey,
}

/// inputd 应答事件的去向判定（纯函数，host 测试面）：键盘帧（`device_id == DEV_KEYBOARD`）
/// 与指针帧各有「进引擎 / 交 on_key」的缺省去向，宿主截流钩子返回 true 才改道给宿主。
/// 两个钩子都取默认值时结论恒为 Push / OnKey——与加钩子之前逐字节一致。
pub fn input_dispatch(is_key: bool, host_takes: bool) -> InputAction {
    match (is_key, host_takes) {
        (false, false) => InputAction::Push,
        (false, true) => InputAction::HostPointer,
        (true, false) => InputAction::OnKey,
        (true, true) => InputAction::HostKey,
    }
}

/// 应用特化回调面（帧循环骨架的消费侧注入点——launcher 形态：
/// on_head = 关机 armed 复位 + 时钟续摆；on_msgs = 五键导航/tab/点击
/// 分发；on_tick = SwipePager 步进；on_presented = 首帧标记；on_frame
/// = 自测状态机 + click-ready 谓词；extra_deadline = armed 窗）。
pub trait HostHooks {
    /// 循环头（每迭代首拍——时钟续摆/armed 过期复位类「读钟改树」面）。
    fn on_head(&mut self, ui: &mut UiMain, t_now: u64);

    /// 引擎 Msg 分发（pump_input 产物逐条——Click/翻页/手势裁定）。
    fn on_msgs(&mut self, ui: &mut UiMain, msgs: &MsgBuf, t_now: u64);

    /// 帧前步进（snap 动画 tick 类）。
    fn on_tick(&mut self, ui: &mut UiMain, t_now: u64);

    /// 折叠动画的 WM 线：`ui` 在本帧提交前给出当前插值角度的
    /// `OP_WM_HINGE` 请求（9B 含 opcode）。默认空实现；Launcher 等有 WM
    /// 通道的宿主覆写并发送，普通应用不受影响。
    fn on_hinge_req(&mut self, _ui: &mut UiMain, _wire: &[u8; 9]) {}

    /// 帧呈现回执（`presented` = 本 pump 累计呈现数——首帧 == 1；标记
    /// 面归应用：LAUNCH ok 类恰一次语义在回调内自管）。
    fn on_presented(&mut self, ui: &mut UiMain, presented: u64);

    /// 帧尾回调（vote 后、wait 前——自测状态机/click-ready 谓词面）。
    fn on_frame(&mut self, ui: &mut UiMain, presented: u64, t_now: u64);

    /// 额外等待帽（Some(dl) = 准时醒面——关机 armed 窗过期复位类）。
    fn extra_deadline(&mut self) -> Option<u64>;

    /// hdi PANEL_CAPS 应答回调（refresh 刀1 率通路 §4-5——帧钟参数服务端
    /// 下发，服务端是率域唯一权威 R1 单源）。默认实现 = 有应答即注入
    /// `set_vsync`；None = 旧服务端无此面 → 不注入，留 berry-ui 回退缺省
    ///（[`UiMain`]( berry_ui::UiMain) 构造默认周期，lib.rs
    /// DEFAULT_VSYNC_PERIOD_NS 注释钉明）。证据行（`PANEL ok`）类应用面
    /// 策略归覆写侧。
    fn on_panel_caps(&mut self, ui: &mut UiMain, caps: Option<&gp::PanelCapsRep>) {
        if let Some(c) = caps {
            ui.set_vsync(c.current_period_ns as u64, c.current_phase_ns as u64);
        }
    }

    /// 键事件回调（inputd 键盘帧出向覆载面——INPUT_POLL 批内 PointerEvent
    /// 帧 device_id = DEV_KEYBOARD 分流至此：`code` = 翻译后出向字节、
    /// `ts_ns` = CNTVCT 时间戳，口径见 guiproto DEV_KEYBOARD 分注）。v1
    /// 单订阅者模型：键随 INPUT_POLL 到唯一轮询壳应用（本 pump 即唯一
    /// 消费者）；inputd 不查 wmd 焦点表——焦点门控分发是波 3 后续挂账，
    /// 非本批面。默认空实现：launcher 形态不收键零改零警；GUI 终端类应用
    /// 覆写收键。
    fn on_key(&mut self, _ui: &mut UiMain, _code: u8, _ts_ns: u64) {}

    /// 指针帧进引擎之前的宿主截流（GUI 根修简报 S5：启动器代答路由——前台是应用时内容带的
    /// 指针帧投给应用的输入通道，不进启动器自己的引擎）：返回 true = 宿主收下了这一帧，泵
    /// 不 `push_pointer`；false = 照旧进引擎。帧是 inputd 应答里的原帧（屏幕坐标）。默认 false。
    fn on_pointer_frame(&mut self, _ev: &gp::PointerEvent) -> bool {
        false
    }

    /// 键盘帧的宿主截流（同上：前台是应用时键帧原样投给应用，不进启动器的 `on_key`）：
    /// 返回 true = 宿主收下，泵不调 [`Self::on_key`]；false = 照旧。默认 false。
    fn on_key_frame(&mut self, _ev: &gp::PointerEvent) -> bool {
        false
    }

    /// 宿主的额外唤醒句柄（并进稳态等待集：任一 READABLE 即醒，泵不读它们——消费归
    /// `on_head`；启动器的各应用输入通道端：应用一发 INPUT_POLL 就醒，不等空闲帽）。写进
    /// `out`，返回写了几个（≤ [`EXTRA_WAKE_MAX`]）。默认 0 个。
    fn extra_wake_handles(&mut self, _out: &mut [Handle; EXTRA_WAKE_MAX]) -> usize {
        0
    }

    /// 动态事件唤醒句柄；宿主在通道硬错后返回 0，使等待集立即降级为表查拍。
    fn event_wake_handle(&mut self) -> Handle { 0 }

    /// 渲染让位（GUI lane 债修 2026-11-20：launcher 侧 render_hold 实现的
    /// trait 声明——默认 false（非 launcher 实现者零改），launcher spawn
    /// 守卫窗内 true 避让 guifbd present 域单飞窗）。
    fn render_hold(&mut self) -> bool {
        false
    }

    /// 这一帧撞上 present 让位（SUBMIT 得 ST_BUSY）要不要直接丢掉而不重试：true = 丢帧（前台态下
    /// 启动器只画带内帧——呼吸灯与时钟——丢了只是晚一拍，换来回环顶继续收发输入）；false = 步进
    /// 重试到帽（缺省；整帧不能丢）。默认 false。
    fn drop_frame_on_busy(&mut self) -> bool {
        false
    }

    /// 矢量文字的字形存储区：字形蒙版跨帧留在这里，帧循环每帧递同一块、不清它。默认
    /// 空片——没有存储区的宿主，文字走整段并图（暂存区是 `berry-ui::vector::scratch`）。
    fn text_arena(&mut self) -> &'static mut [u8] {
        &mut []
    }

    /// 文字引擎在位却退回点阵的段数变了（`fallbacks` 是进程开工以来的累计值）。默认
    /// 不出声。
    fn on_text_fallback(&mut self, _ui: &UiMain, _fallbacks: u64) {}

    /// 本帧是否作为透明系统墨面（[`INK_SURFACE_ID`]）提交：true 时泵使用按需建立的
    /// 独立 alpha 目标面、先透明清屏脏区再光栅回放，并以 [`INK_SURFACE_ID`] 提交；
    /// false 沿用既有不透明帧缓冲与 `cfg.surface_id`。默认 false。
    fn ink_surface(&mut self) -> bool {
        false
    }
}

/// pump 装配参数。
pub struct PumpCfg {
    /// wm/present 客户端端柄（同端混流，ADR #61 中继）。
    pub hw: Handle,
    /// input 客户端端柄（0 = 无 input gift——输入面静默）。
    pub hi: Handle,
    /// self VMAR gift（帧 VMO 映射；0 = fail loud "no self vmar gift"）。
    pub vmar: Handle,
    /// SUBMIT surface_id（应用窗 id 或系统面豁免标记——guifbd 波3-件②
    /// 带裁剪分档位）。
    pub surface_id: u32,
    /// 整帧清屏底色（FULL 帧先铺底再回放 DisplayList）。
    pub clear_bg: (u8, u8, u8),
}

/// 旧页或未来布局不应解除最后一份有效限制。缓存原字而非新开定时器或请求。
#[inline]
fn apply_motion_word<const N: usize>(ui: &mut berry_ui::Ui<N>, last: &mut u32, word: u32) {
    if word == *last { return; }
    if let Some(limit) = berry_gfx::tier::MotionCeiling::from_word(word) {
        ui.set_system_motion_ceiling(Some(limit));
    }
    *last = word;
}

/// 帧循环入口（永不返回）。启动半程 = present GETINFO 能力断言 + 跨代
/// 清账（RELEASE_WAIT）+ 帧缓冲 VMO 三连 + scratch 堆置 + vsync 起振；
/// 随后进 [`HostHooks`] 驱动的常驻循环。
#[cfg(not(test))]
pub fn run(cfg: PumpCfg, ui: &'static mut UiMain, hooks: &mut dyn HostHooks) -> ! {
    let mut req = [0u8; 256];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];

    // —— present GETINFO（wmd 中继同端）：能力面轻断言（gfxdemo 同面）
    //    + 几何真值源（present 权威；与 wm 缓存一致性 = 内部不变量，
    //    失配 fail loud）。——
    let m = enc_req(gp::encode_present_req(&mut req, &gp::PresentReq::Getinfo));
    let (n, nh) = rpc(cfg.hw, &req[..m], &[], &mut rep, &mut rhs);
    for h in rhs.iter().take(nh) { close_h(*h); }
    let pinfo = match gp::parse_getinfo_rep(&rep[..n]) {
        Some(i) => i,
        None => fail(&format!("present getinfo bad st={}", rep[0])),
    };
    if pinfo.version_present != gp::VER_PRESENT
        || pinfo.format_bits & gp::FMT_XRGB8888 == 0
        || pinfo.max_credits != gp::CREDITS_MAX
    {
        fail(&format!(
            "present getinfo vp={} fmt={:#x} credits={}",
            pinfo.version_present, pinfo.format_bits, pinfo.max_credits
        ));
    }
    // GETINFO 是整帧缓冲的尺寸；刘海、侧边缺口及键盘只裁内容布局。
    let (vp_w, vp_h) = ui.frame_size();
    if pinfo.display_w != vp_w || pinfo.display_h != vp_h {
        fail(&format!(
            "disp mismatch wm {}x{} present {}x{}",
            vp_w, vp_h, pinfo.display_w, pinfo.display_h
        ));
    }

    // —— hdi PANEL_CAPS（refresh 刀1 率通路 §4-5）：帧钟参数服务端下发
    //    注入——服务端是率域唯一权威（R1 单源），客户端禁本地默认顶替
    //    真值。version_hdi < 2 = 旧 guifbd 无此面 → None 形回调（留
    //    berry-ui 回退缺省）；有面而应答畸形 = 协议违例 fail loud
    //    （GETINFO 同款）。hdi 域编码器 usize 直返（present 域 Option 形
    //    不同）——不过 enc_req。
    let mut caps: Option<gp::PanelCapsRep> = None;
    if pinfo.version_hdi >= 2 {
        let m = gp::encode_panel_caps_req(&mut req);
        let (n, nh) = rpc(cfg.hw, &req[..m], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) { close_h(*h); }
        match gp::parse_panel_caps_rep(&rep[..n]) {
            Some(c) if c.current_hz > 0 && c.current_period_ns > 0 => caps = Some(c),
            _ => fail(&format!("panel caps bad st={}", rep[0])),
        }
    }
    hooks.on_panel_caps(ui, caps.as_ref());

    // —— 跨代清账（对抗审查 R2 修）：前代实例若死于 SUBMIT ack→RELEASE
    //    close 窗，其 VMO 别名成孤儿永占 guifbd held 槽（RELEASE_WAIT 应答
    //    = held 全量排空，含他源/前代）；监督重启路纯 spawn 无 present 域
    //    清账——重启实例首帧 RELEASE 得 count=2 断言炸 → park 活死
    //    （TERMINATED 永不落，重启帽已耗）。boot 与重启两路都经本清账
    //    （wmd 启动序② relay::boot_release_all 同款）。
    let m = enc_req(gp::encode_present_req(&mut req, &gp::PresentReq::ReleaseWait));
    // **ST_BUSY 步进重试**（2026-11-27 根修第一轮，四应用三雷修复同形）：
    // 他客户端事务在途时 wmd presarb 对 RELEASE 快答 ST_BUSY——单趟即 fail
    // 会把本端 park 成活死（启动器起机期 gfxdemo 帧事务在途、应用拉起时
    // 与本端事务撞车两形）。
    let (n, nh) = rpc_present_stable(
        cfg.hw,
        &req[..m],
        &mut rep,
        &mut rhs,
        "boot release busy（present 单飞让位重试）",
    );
    if gp::parse_release_rep(&rep[..n]).is_none() {
        fail(&format!("boot release bad st={}", rep[0]));
    }
    for h in &rhs[..nh] {
        close_h(*h);
    }

    // —— 帧缓冲 VMO 三连（gfxdemo raw 形同源）：stride = w*4 tight
    //    packing；len 页取整（vmar_map 页倍执法；尾页零无害）。
    let (w, h) = (pinfo.display_w as usize, pinfo.display_h as usize);
    let stride = w.checked_mul(4).unwrap_or_else(|| fail("stride overflow"));
    let frame_bytes = stride.checked_mul(h).unwrap_or_else(|| fail("frame overflow"));
    let len = frame_bytes
        .checked_add(0xFFF)
        .map(|v| v & !0xFFF)
        .unwrap_or_else(|| fail("page round overflow"));
    let mut vmo: Handle = 0;
    if berry_vmo_create(len as u64, 0, &mut vmo) != 0 || vmo == 0 {
        fail("vmo create");
    }
    if berry_vmo_commit(vmo, 0, len as u64) != 0 {
        fail("vmo commit");
    }
    if cfg.vmar == 0 {
        fail("no self vmar gift");
    }
    let mut va = FRAME_VA;
    if berry_vmar_map(cfg.vmar, 0, vmo, 0, &mut va, len, RIGHT_READ | RIGHT_WRITE) != 0
        || va != FRAME_VA
    {
        fail("vmar map");
    }
    let desc = match TextureDesc::new(w, h, stride, TextureFormat::Rgbx) {
        Ok(d) => d,
        Err(e) => fail(&format!("texture desc {e:?}")),
    };
    // SAFETY: [FRAME_VA, FRAME_VA+len) 刚由 vmar_map 落位且整段已 commit
    //（gfxdemo 同形）；run 永不返回——fb 终身持有。
    let fb: &mut [u8] = unsafe { core::slice::from_raw_parts_mut(va as *mut u8, len) };
    // 透明墨面缓冲：按需首建（桌面态与只跑旧窗的靴零开销）；与 fb 同尺寸同行距，
    // alpha 目标面由 `TextureDesc::new_alpha` 启用。
    let mut ink_slot: Option<(Handle, &'static mut [u8], TextureDesc)> = None;

    // —— glyph scratch 堆置（DisplayList 'a 钉调用方 scratch + 'static
    //    图集/像素面——paint.rs 头注契约；堆置免栈穿）。
    let scratch: &'static mut [GlyphPos] =
        alloc::boxed::Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; SCRATCH_GLYPHS].into_boxed_slice());
    // —— 矢量文字的字形存储区与落笔清单：字形蒙版跨帧留在存储区里（宿主给的那一块
    // 静态区），文字再多也不退点阵。宿主没给存储区时退回整段并图的作画暂存区；
    // 文字引擎没装时是空片，文字走点阵。
    let mut text_bytes: &'static mut [u8] = hooks.text_arena();
    if text_bytes.is_empty() {
        text_bytes = berry_ui::vector::scratch(ui);
    }
    let text_records: &'static mut [berry_gfx::cmd::MaskRef] = berry_ui::vector::records();
    let mut text_fb = 0u64; // 已经报给宿主的「退回点阵」累计数

    // —— vsync 起振（Idle→Run + 条件 FULL——首帧整帧 damage）。周期/相位
    //    已由上方 PANEL_CAPS 下发注入（on_panel_caps 默认实现）；旧服务端
    //    None 形 = berry-ui 回退缺省（本地 VSYNC_NS 常量废除——全仓周期
    //    单源在 guifbd 档位表，规范 §3.4）。
    ui.wake(now());

    let mut last_draw_ns: u64 = 0; // B2 落画节流窗锚（最近一次 drew 帧时刻；0 = 未画过）
    let mut last_vote: Option<VoteBallot> = None; // 票面变化才发
    let mut presented: u64 = 0; // FRAME_CALLBACK 过链计数（应用基线）
    let mut buf_id: u32 = 1; // SUBMIT buffer 代际（RELEASE echo 非断言面）
    let mut busy_log_n: u32 = 0; // SUBMIT 撞忙（首忙 + 丢帧）的诊断行计数（帽 SUBMIT_BUSY_LOG_MAX）
    // 段④形态：真实输入（inputd INPUT_POLL 阻塞批拉；hi==0 = 静默）。
    let mut hi = cfg.hi;
    let mut input_pending = false;
    let mut input_arm_ns: u64 = 0; // 最近一次 input_arm 成功时刻（在途超时基准）
    let mut input_polls: u64 = 0; // INPUT_POLL 应答计数（采样打印节拍）
    let mut input_stale_resets: u64 = 0; // stale-reset 复位计数（diag n= 面）
    // —— 通道韧性面（P3）：hi 永不置 0，硬错/挂败进退避态到期重探 ——
    let mut input_down = false; // 退避态旗（真 = 本拍不收不挂，到期重探）
    let mut input_down_fails: u64 = 0; // 连续失败计数（退避步进表驱动；成功复位）
    let mut input_down_total: u64 = 0; // 累计进退避次数（采样行计数面）
    let mut input_rearm_oks: u64 = 0; // 退避后重探成功计数（恢复证据行/采样面）
    let mut input_soft_errs: u64 = 0; // recv BUSY/TIMEOUT 软错计数（不进退避面）
    let mut input_rearm_at: u64 = 0; // 下次重探时刻（input_down 时有效）
    let mut input_buf = [0u8; gp::INPUT_REP_MAX];
    let mut input_hs = [0 as Handle; 8];

    let mut motion_word = 0;
    loop {
        let t_now = now();
        // 系统压力只发布适用于所有窗口的上限；宿主计划、用户偏好和呈现历史仍独立。
        // 只搭已有的事件/帧唤醒，不为读取预算增加 RPC、SVC 或闲置刷新。
        apply_motion_word(ui, &mut motion_word, berry_sys::vdso_motion_word());
        // 本迭代收到真实输入应答（B2 落画节流让位旗——输入响应优先，
        // 有新输入的拍不节流；键盘帧同计——on_key 消费面的树变更同样
        // 需要即刻落画）。
        let mut input_beat = false;

        // —— 输入 poll 在途超时自愈（stale-reset）：单在途 INPUT_POLL 的
        //    死相 = 应答被互截/丢失 → input_pending 永真、永不再挂、无
        //    超时无自愈——输入静默永死而循环其余面全活。在途逾
        //    INPUT_STALE_CAP_NS 即判死：非阻塞排空 hi 通道吞掉一切滞留
        //    应答（不解析不注入，随行 handle 照关），复位后照常走下方
        //    既有 input_arm 重挂；复位只翻 input_pending，不清其他输入
        //    状态。残余竞态两向：①排空与重挂之间服务端仍可能投下一条
        //    迟到的旧应答——下一轮 recv 按新 poll 应答照常消费（至多
        //    一条，自纠不楔死），属预期；②若 60s 静默的真因是服务端
        //    被饿而非应答丢，恰越阈落地的那条应答内是收割即新鲜的
        //    事件，同被排空无差别丢弃（一批 ≤INPUT_EVENTS_MAX，一次性，
        //    下一轮重挂自愈；手势 down/up 跨批分裂会留孤立 up）——归因
        //    以 inputd tally 行佐证。age 取 wrapping 减：时钟回拨折大值
        //    → 复位一次重挂自愈，不 panic。
        let input_age_ns = t_now.wrapping_sub(input_arm_ns);
        if hi != 0 && input_pending && input_age_ns > INPUT_STALE_CAP_NS {
            let mut drained = 0usize;
            loop {
                let mut nb = input_buf.len();
                let mut nh = input_hs.len();
                let s = berry_channel_recv(
                    hi,
                    input_buf.as_mut_ptr(),
                    &mut nb,
                    input_hs.as_mut_ptr(),
                    &mut nh,
                );
                if s != 0 {
                    // AGAIN = 已排空即止；其他错 = 队首滞留或通道死——
                    // recv 向与 send 向是同一通道的两条独立 FIFO：滞留
                    // 消息由下一轮主收路径的 recv err 分支进退避重探，
                    // 通道死由 arm send 失败同面（可能多挂一条必死 poll
                    // 进服务端队列，一轮内收口）。
                    break;
                }
                for h in &input_hs[..nh] {
                    close_h(*h);
                }
                drained += 1;
            }
            input_pending = false;
            input_stale_resets += 1;
            diag(&format!(
                "input poll stale-reset n={} drained={} age_ns={}",
                input_stale_resets, drained, input_age_ns
            ));
        }

        hooks.on_head(ui, t_now);

        // —— 真实输入：先收上一轮 INPUT_POLL 应答，再挂下一轮 poll。
        //    非阻塞排空（-EAGAIN = 事件尚未到，poll 仍在服务端阻塞）；事件
        //    逐条 push 进引擎，与合成注入共用 push_pointer 口。
        if hi != 0 && input_pending {
            let mut nb = input_buf.len();
            let mut nh = input_hs.len();
            let s = berry_channel_recv(
                hi,
                input_buf.as_mut_ptr(),
                &mut nb,
                input_hs.as_mut_ptr(),
                &mut nh,
            );
            if s == 0 {
                input_pending = false;
                for h in &input_hs[..nh] {
                    close_h(*h);
                }
                // 采样打印：一次性 input_logged 旗已退役——旗先被 armed/
                //    EAGAIN 行消费后 events 行结构性假阴性（events 行缺席
                //    不可为证），改为每第 INPUT_LOG_EVERY 个应答打一行；
                //    错误路径（st=/rep bad/recv err）不受采样门恒必打。
                input_polls += 1;
                let sampled = input_polls % INPUT_LOG_EVERY == 0;
                match gp::parse_input_events_rep(&input_buf[..nb]) {
                    Some(Ok(view)) => {
                        if sampled {
                            // 计数面升级（P3 可观测）：重探/软错/stale 计数
                            // 并入既有采样行——现场「画面活着点不动」类
                            // 形态零猜面（前缀锚 input events n= 不动）。
                            diag(&format!(
                                "input events n={} polls={} stale={} down={} rearms={} soft={}",
                                view.count(),
                                input_polls,
                                input_stale_resets,
                                input_down_total,
                                input_rearm_oks,
                                input_soft_errs
                            ));
                        }
                        let mut ui_pointer_pushed = false;
                        let mut ui_key_seen = false;
                        for i in 0..view.count() {
                            if let Some(ev) = view.event(i) {
                                // —— 键盘帧覆载分流（guiproto DEV_KEYBOARD
                                //    出向分注）：device_id = 键盘 = 键事件
                                //    （x = 翻译后字节），交 hooks.on_key 跳过
                                //    指针路径（否则读成 (x=keycode, y=0)
                                //    幻影按下）。宿主截流钩子（启动器代答
                                //    路由，简报 S5）先问：true = 这一帧归宿主，
                                //    不进引擎也不过 on_key；缺省钩子恒 false。
                                let is_key = ev.device_id == gp::DEV_KEYBOARD;
                                let host_takes = if is_key {
                                    hooks.on_key_frame(&ev)
                                } else {
                                    hooks.on_pointer_frame(&ev)
                                };
                                match input_dispatch(is_key, host_takes) {
                                    InputAction::HostKey | InputAction::HostPointer => continue,
                                    InputAction::OnKey => {
                                        hooks.on_key(ui, ev.x as u8, ev.timestamp_ns);
                                        ui_key_seen = true;
                                        continue;
                                    }
                                    InputAction::Push => {}
                                }
                                let pe = PtrEvent::from_wire(
                                    ev.phase,
                                    ev.pointer_id,
                                    ev.x,
                                    ev.y,
                                    ev.timestamp_ns,
                                    ev.buttons,
                                    ev.pressure,
                                );
                                if let Err(e) = ui.push_pointer(pe) {
                                    diag(&format!("input push err={e:?}"));
                                } else {
                                    ui_pointer_pushed = true;
                                }
                            }
                        }
                        // 指针入队后由 pump_input_at 的 A′ 内建 wake 在
                        // pump_input 分发完、精确 damage 已落下后再起振。
                        // 这里若抢在 pump_input 之前无条件 wake，空 damage
                        // 会被置 FULL：每次触摸/滑动都整屏重画（TCG 下是
                        // 卡顿主因）。仅纯键盘路径在本拍立即起振。
                        if ui_key_seen && !ui_pointer_pushed {
                            ui.wake(now());
                        }
                        if ui_pointer_pushed || ui_key_seen {
                            input_beat = true;
                        }
                    }
                    Some(Err(gp::ST_EAGAIN)) => {
                        if sampled {
                            // 稳态落点行（无事件常态）——计数面与 events
                            // 行同套（前缀锚 input poll EAGAIN 不动）。
                            diag(&format!(
                                "input poll EAGAIN polls={} stale={} down={} rearms={} soft={}",
                                input_polls,
                                input_stale_resets,
                                input_down_total,
                                input_rearm_oks,
                                input_soft_errs
                            ));
                        }
                    }
                    Some(Err(st)) => diag(&format!("input poll st={st}")),
                    None => diag(&format!("input poll rep bad len={nb}")),
                }
            } else if s == BERRY_ERR_BUSY || s == BERRY_ERR_TIMEDOUT {
                // 可重试错误类（BUSY/TIMEOUT）不进退避：保持 in 途，
                // 下一轮照常收；真楔死由 60s stale-reset 排空复位兜底
                //（软错计数入采样行——首错与每第 INPUT_LOG_EVERY 错必打，
                // 持续软错不刷屏）。
                input_soft_errs += 1;
                if input_soft_errs == 1 || input_soft_errs % INPUT_LOG_EVERY == 0 {
                    diag(&format!("input recv soft err={s} n={}", input_soft_errs));
                }
            } else if s != BERRY_ERR_AGAIN {
                // 硬错：进退避重探态（P3 韧性——hi 不置 0，「一条 diag
                // 即终审」的永久断退役；瞬时抖动 1s 即愈，真死通道 60s
                // 周期恒探）。残余竞态同 stale-reset 注①：排空与重探间
                // 迟到的旧应答由下一轮 recv 按新 poll 应答照常消费（至多
                // 一条，自纠不楔死）。
                input_pending = false;
                input_down = true;
                input_down_fails += 1;
                input_down_total += 1;
                let delay_ns = input_rearm_backoff_ns(input_down_fails);
                input_rearm_at = now().saturating_add(delay_ns);
                diag(&format!(
                    "input recv err={s} -- backoff fails={} retry_in_ms={} rearms={}",
                    input_down_fails,
                    delay_ns / 1_000_000,
                    input_rearm_oks
                ));
            }
        }
        if hi != 0 && !input_pending {
            if input_down {
                // —— 退避重探（P3 韧性）：到期才试（窗内零 send 零 RPC）；
                //    成功复位步进表并恒打恢复行（退避窗内自动恢复的
                //    gate 证据——错误路径不受采样门），失败按表续退。
                if now() >= input_rearm_at {
                    if input_arm(hi) {
                        input_down = false;
                        input_down_fails = 0; // 成功复位步进表（下次失败从 1s 起算）
                        input_rearm_oks += 1;
                        input_pending = true;
                        input_arm_ns = now();
                        diag(&format!(
                            "input rearm ok n={} polls={}",
                            input_rearm_oks, input_polls
                        ));
                    } else {
                        input_down_fails += 1;
                        let delay_ns = input_rearm_backoff_ns(input_down_fails);
                        input_rearm_at = now().saturating_add(delay_ns);
                        diag(&format!(
                            "input rearm fail fails={} retry_in_ms={}",
                            input_down_fails,
                            delay_ns / 1_000_000
                        ));
                    }
                }
            } else if input_arm(hi) {
                input_pending = true;
                input_arm_ns = now();
                // armed 行同走采样门（旗退役后无独立一次性节拍——与应答
                //    行共用 input_polls 计数；input_polls==0 的首挂恒打
                //    一行 = 启动活性证据）。
                if input_polls % INPUT_LOG_EVERY == 0 {
                    diag(&format!("input poll armed h={hi}"));
                }
            } else {
                // 首败进退避（与 recv 硬错同面；BUSY 类瞬时拒已由
                // input_arm 内部 WRITABLE 等待消化，至此即非瞬时面——
                // 统一退避，无可重试类单独放行面）。
                input_down = true;
                input_down_fails = 1;
                input_down_total += 1;
                let delay_ns = input_rearm_backoff_ns(input_down_fails);
                input_rearm_at = now().saturating_add(delay_ns);
                diag(&format!(
                    "input poll arm failed -- backoff fails=1 retry_in_ms={}",
                    delay_ns / 1_000_000
                ));
            }
        }

        // —— 输入泵 + Msg 分发（合成注入与真实输入同口）——
        // C′/A′ 合规（案卷 F5）：生产消费面唯一入口 pump_input_at——以
        // 本拍 t_now 自算重采样目标（与 render_frame 内部自算 expected
        // 同式同拍，µs 级相邻），禁传上一帧 expected（稳态陈旧一个
        // period、idle 长睡后是远古值——拖跟预测整体静默失效；旧裸面
        // pump_input 仅供 host 测试确定性缝）。
        let msgs = ui.pump_input_at(t_now);
        hooks.on_msgs(ui, &msgs, t_now);
        hooks.on_tick(ui, t_now);

        // —— 渲染（跳过帧不提交——damage 空集零 SUBMIT 零 RPC）——
        let mut enc = CommandEncoder::new();
        // —— B2 落画节流拍（30Hz 帽，高像素软渲染域专用）：距上次 drew
        //    帧 <SNAP_PAINT_MIN_NS 且本拍无新输入、引擎动画表空时，整拍
        //    不进 render_frame（不是进了不画——相位/票面/last_now 时戳
        //    全保持：防 Idle 翻转引发 sticky 票 churn 与停帧震荡、防
        //    next_wakeup 按陈旧 last_now 算出过点 vsync 拍照取即自旋）。
        //    pager snap 的 set_offset（swipe 侧同窗节流——高像素域内节流
        //    拍根本不发）damage 留待开窗拍一并消费，新旧包络并集自吸收
        //    中间态。预算账：1080P（w*h ≥ SOFT_RENDER_HEAVY_PX）软渲染
        //    帧实需 15-18ms，30Hz 窗 33.3ms 给足 2× 余量——240ms 吸附
        //    动画从 29 帧（120Hz 档）降到 8-15 帧，动画期渲染 CPU 与每帧
        //    present 中继占空比同步减半以上。低像素域恒 false——行为
        //    逐字节现状。skipped(0)：节流拍零提交零 target 消费，expected
        //    域无读者（构造器单源语义见 frame.rs）。
        let is_ink = hooks.ink_surface();
        let (vw, vh) = ui.frame_size();
        let pace_beat = should_pace_beat(
            input_beat,
            is_ink,
            ui.anim_active(),
            last_draw_ns,
            t_now,
            vw as u64 * vh as u64,
        );
        // 空应答与其它通道可以先于下一动效采样到达。仍处理消息，但不要
        // 采一帧再把下一次闹钟往后推；等待仍按引擎原期限与应用闹钟取小。
        let defer_motion = !input_beat && !is_ink && ui.can_defer_motion_frame(t_now);
        // 先按本拍时刻取值、再决定是否提交：终点帧在 sink 被 render tick
        // 出槽前仍会被捕获；pace/defer 跳帧则不发送，保持像素与 WM 几何同拍。
        let hinge_wire = if pace_beat || defer_motion {
            None
        } else {
            let mut wire = [0u8; 9];
            ui.wm_hinge_req(t_now, &mut wire).map(|_| wire)
        };
        let out = if pace_beat || defer_motion {
            berry_ui::frame::FrameOutcome::skipped(0)
        } else {
            ui.render_text_frame(
                t_now,
                scratch,
                TextScratch { bytes: text_bytes, glyphs: text_records },
                &mut enc,
            )
        };
        if let Some(wire) = hinge_wire.as_ref() {
            // Open/Closed 平台和短面板可能在最后一次像素变化之后才到终点。
            // sink 已在本次 tick 出槽时仍交付最后一个角，不为它强制提交空帧。
            if out.drew || ui.wm_hinge_req(t_now, &mut [0; 9]).is_none() {
                hooks.on_hinge_req(ui, wire);
            }
        }
        // 文字引擎在位却退回点阵的段数变了就报给宿主（现役恒为零）。
        if ui.text_tally().fallbacks != text_fb {
            text_fb = ui.text_tally().fallbacks;
            hooks.on_text_fallback(ui, text_fb);
        }
        if out.drew {
            last_draw_ns = t_now;
            let dmg = out.damage;
            // K>0 xor FULL 立法兜底：count==0 非空集视同整帧。
            let full = damage_is_full(&dmg);
            let dl = enc.finish();
            let submit_vmo = if is_ink {
                let (ivmo, ifb, idesc) = match ink_slot.as_mut() {
                    Some(slot) => slot,
                    None => {
                        let mut iv: Handle = 0;
                        if berry_vmo_create(len as u64, 0, &mut iv) != 0 || iv == 0 {
                            fail("ink vmo create");
                        }
                        if berry_vmo_commit(iv, 0, len as u64) != 0 {
                            fail("ink vmo commit");
                        }
                        let mut iva = INK_FRAME_VA;
                        if berry_vmar_map(cfg.vmar, 0, iv, 0, &mut iva, len, RIGHT_READ | RIGHT_WRITE) != 0
                            || iva != INK_FRAME_VA
                        {
                            fail("ink vmar map");
                        }
                        let idesc = match TextureDesc::new_alpha(w, h, stride, TextureFormat::Rgbx) {
                            Ok(d) => d,
                            Err(e) => fail(&format!("ink texture desc {e:?}")),
                        };
                        // SAFETY: [INK_FRAME_VA, INK_FRAME_VA+len) 刚由 vmar_map 落位且已 commit；
                        // run 永不返回，该切片终身只归本循环持有。
                        let ifb: &'static mut [u8] =
                            unsafe { core::slice::from_raw_parts_mut(iva as *mut u8, len) };
                        ink_slot.insert((iv, ifb, idesc))
                    }
                };
                // 墨面每帧先把本次脏区清成全零透明（旧字形覆盖率不残留），再回放。
                // 增量帧按各个 damage 矩形逐片清，避免顶带+底带同拍时把中间 1668 行也清一遍。
                if full {
                    if let Err(e) = Queue::new().submit_clear_transparent(&dl, ifb, idesc, None) {
                        fail(&format!("ink raster submit {e:?}"));
                    }
                } else if let Err(e) = dmg.raster_incremental(&dl, ifb, idesc, true) {
                    fail(&format!("ink raster submit {e:?}"));
                }
                *ivmo
            } else {
                let result = if full {
                    let pass = PassDescriptor::clear(cfg.clear_bg.0, cfg.clear_bg.1, cfg.clear_bg.2);
                    Queue::new().submit(&dl, fb, &desc, &pass)
                } else {
                    dmg.raster_incremental(&dl, fb, &desc, false)
                };
                if let Err(e) = result { fail(&format!("raster submit {e:?}")); }
                vmo
            };

            // SUBMIT：fresh READ dup 别名随行（send 即 take——原 vmo 留表；
            // TRANSFER 保位——随行预检执法，dup 只紧不松须显式保位）。
            // **ST_BUSY 步进重试**（present 单飞仲裁面）：wmd 对他客户端
            // 事务在途的 SUBMIT 快答 ST_BUSY（随行别名已被关收——快答未
            // 转发零孤儿）——每轮 fresh dup 重试至帽（8s > 属主租约 5s，
            // 到帽前必过）。
            let (flags, rects, k) = if full {
                (
                    gp::SUBMIT_F_DAMAGE_FULL,
                    [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX],
                    0usize,
                )
            } else {
                (0u8, dmg.rects, dmg.count as usize)
            };
            let sreq = gp::PresentReq::Submit {
                buffer_id: buf_id,
                surface_id: submit_surface_id(cfg.surface_id, is_ink),
                flags,
                rate_hint: out.rate_hint_hz,
                target_present_ns: out.expected_present_ns,
                rects,
                rect_count: k,
            };
            let m = enc_req(gp::encode_present_req(&mut req, &sreq));
            // SUBMIT 撞忙的裁决见 [`busy_verdict`]：丢帧 = 不进呈现链、空集 wake 置 FULL 让
            // 下一拍重画（前台态由 flush_band 收成带内帧）；帽到点不再 `fail`（park = 进程活着
            // 却永不再响应输入——连续出帧的应用在前台时实测 8 秒内始终抢不到仲裁）。
            let mut busy_dl = 0u64;
            let drop_on_busy = hooks.drop_frame_on_busy();
            let mut busy_tries: u32 = 0;
            let mut dropped = false;
            let token = loop {
                let mut alias: Handle = 0;
                if berry_handle_duplicate(submit_vmo, RIGHT_READ | RIGHT_TRANSFER, &mut alias) != 0
                    || alias == 0
                {
                    fail("dup alias");
                }
                let (n, nh) = rpc(cfg.hw, &req[..m], &[alias], &mut rep, &mut rhs);
                if let Some(t) = gp::parse_submit_ack(&rep[..n]) {
                    break t;
                }
                if n == 1 && rep[0] == gp::ST_BUSY {
                    for h in rhs.iter().take(nh) { close_h(*h); }
                    let t = now();
                    let plan = busy_step_plan(&mut busy_dl, t, busy_jitter_ns(t));
                    match busy_verdict(plan, drop_on_busy, busy_tries) {
                        BusyVerdict::Drop => {
                            dropped = true;
                            break 0;
                        }
                        BusyVerdict::Retry => {
                            busy_tries += 1;
                            if let BusyStep::FirstLog = plan {
                                if busy_log_n < SUBMIT_BUSY_LOG_MAX {
                                    busy_log_n += 1;
                                    diag("submit busy（present 单飞让位重试）");
                                }
                            }
                            // 睡到 plan 给的时刻（步进 + 抖动）。
                            let until = match plan {
                                BusyStep::Sleep(u) => u,
                                _ => t.saturating_add(PRESENT_BUSY_RETRY_STEP_NS),
                            };
                            if berry_thread_sleep(until) != 0 {
                                fail("busy retry sleep");
                            }
                        }
                    }
                    continue;
                }
                fail(&format!("submit ack bad st={}", rep[0]));
            };
            'chain: {
            if dropped {
                if busy_log_n < SUBMIT_BUSY_LOG_MAX {
                    busy_log_n += 1;
                    diag("submit busy: frame dropped");
                }
                // 丢帧后睡一步（步进 + 抖动）再醒：前台态带内帧 1 Hz 一帧，撞忙即丢若立刻 wake
                // 回环顶会立刻重画再撞——每秒几百次 RPC 加几百行诊断的紧环；睡一步让让位也有节拍。
                let t = now();
                if berry_thread_sleep(t.saturating_add(PRESENT_BUSY_RETRY_STEP_NS).saturating_add(busy_jitter_ns(t))) != 0 {
                    fail("busy retry sleep");
                }
                ui.wake(now());
                break 'chain;
            }
            ui.note_submitted();

            // FRAME_CALLBACK：blit-at-SUBMIT 形下帧已呈现（token 校验即
            // 答）——断 PRESENTED（DISCARDED = 呈现链破相 fail loud）。
            // status/credits 单源仍在本应答（P3 回执无 credits 域）。ST_BUSY
            // 步进重试同 SUBMIT（wmd stale 清场封锁/中继毒化瞬态的快答
            // ——本端帧已在途，重试无副作用）。
            let m = enc_req(gp::encode_present_req(
                &mut req,
                &gp::PresentReq::FrameCallback { frame_token: token },
            ));
            let mut cb_dl = 0u64;
            let done = loop {
                let (n, nh) = rpc(cfg.hw, &req[..m], &[], &mut rep, &mut rhs);
                if let Some(d) = gp::parse_frame_done_rep(&rep[..n]) {
                    break d;
                }
                if n == 1 && rep[0] == gp::ST_BUSY {
                    for h in rhs.iter().take(nh) { close_h(*h); }
                    busy_step("frame callback busy（present 单飞让位重试）", &mut cb_dl);
                    continue;
                }
                fail(&format!("frame done bad st={}", rep[0]));
            };
            if done.status != gp::FRAME_PRESENTED {
                fail(&format!("frame status={}", done.status));
            }

            // P3 呈现回执（refresh 刀4——遥测第一个读者）：presented_ns/
            // refresh_ns 服务端单源真相接入（actual 轨 + jank 周期基——
            // LTPO 切档后静态 estimate 过期即纠）；seq = 本帧引擎序
            //（render 后帧计数 -1 = last_seq）；credits 以 FRAME_CALLBACK
            // 应答为真值。
            let m = enc_req(gp::encode_present_req(
                &mut req,
                &gp::PresentReq::FrameTiming { frame_token: token },
            ));
            // ST_BUSY 步进重试：presarb 不闸本 op，但中继收发帽到点的快答
            // 与 stale 清场封锁对一切 present op 一律 ST_BUSY（瞬态）——单趟
            // 即 fail 会把泵 park 成活死。查询幂等，重发安全。
            let (n, nh) = rpc_present_stable(
                cfg.hw,
                &req[..m],
                &mut rep,
                &mut rhs,
                "frame timing busy（present 单飞让位重试）",
            );
            for h in &rhs[..nh] { close_h(*h); }
            let rec = match gp::parse_frame_timing_rep(&rep[..n]) {
                Some(r) => r,
                None => fail(&format!("frame timing bad st={}", rep[0])),
            };
            ui.note_frame_timing(
                (ui.telemetry().frames() - 1) as u32,
                rec.presented_ns,
                rec.refresh_ns,
                done.status,
                done.credits,
            );

            // RELEASE（归还别名即关——在途 ≤1 结构性背压，见头注）。
            // RETURN-ALL 语义（对抗审查 R2 修）：应答 = held 全量排空——
            // 稳态恒 count==1（单 present 客户端 + 在途≤1），但可含前代
            // 孤儿别名（boot 清账同刀兜底）；count≥1 时随行 handle 全量
            // close 归还。
            let m = enc_req(gp::encode_present_req(&mut req, &gp::PresentReq::ReleaseWait));
            // **ST_BUSY 步进重试**（2026-11-27 根修第一轮）：稳态 RELEASE 是
            // 事务收口 op，受 presarb 闸——应用首帧 SUBMIT 事务在途时本端的
            // RELEASE 拿 BUSY 快答；单趟即 park = 三雷笔记并线补记的「泵的
            // 稳态 RELEASE 拿到 BUSY 即 park」隐患。零随行，重发安全。
            let (n, nh) = rpc_present_stable(
                cfg.hw,
                &req[..m],
                &mut rep,
                &mut rhs,
                "release busy（present 单飞让位重试）",
            );
            let rel = match gp::parse_release_rep(&rep[..n]) {
                Some(r) => r,
                None => fail(&format!("release rep bad st={}", rep[0])),
            };
            // 宽容 RELEASE（全冻刀 fix 复原——随架构刀全量回退复活的
            // count<1→fail 断言，2026-11-20 真机场「进应用即 launcher
            // park 永死」二次实抓：serial 实拍 release count=0 nh=0 +
            // inputd tally 计数冻结 + 泵队列 32 满 + stale-reset 零）：
            // count==0 = 他客户端跨代清账已排空本端在途别名（别名=本端
            // VMO 的 READ|TRANSFER dup，原柄在本表，对方 close=纯引用
            // 计数下降）；本帧 PRESENTED 已先断言——早归还良性。随行
            // handle 不论归属全量 close；count≥1 时保持 nh==count 契约。
            if rel.count != 0 && nh != rel.count {
                fail(&format!("release count={} nh={}", rel.count, nh));
            }
            for h in &rhs[..nh] {
                close_h(*h);
            }

            presented += 1;
            buf_id = buf_id.wrapping_add(1);
            if buf_id == 0 {
                buf_id = 1;
            }
            hooks.on_presented(ui, presented);
            }
        }

        // —— vote（S2 食谱：票面变化才发——省流；幂等面在服务端）。
        let ballot = ui.vote_hint();
        if last_vote != Some(ballot) {
            let vreq = gp::PresentReq::Vote {
                sticky: ballot.sticky,
                scene: ballot.scene,
                min_hz: ballot.min_hz,
                max_hz: ballot.max_hz,
                preferred_hz: ballot.preferred_hz,
            };
            let m = enc_req(gp::encode_present_req(&mut req, &vreq));
            // ST_BUSY 步进重试（幂等票面，重发安全；口径同 FRAME_TIMING）。
            let (n, nh) = rpc_present_stable(
                cfg.hw,
                &req[..m],
                &mut rep,
                &mut rhs,
                "vote busy（present 单飞让位重试）",
            );
            for h in &rhs[..nh] { close_h(*h); }
            match gp::parse_status_rep(&rep[..n]) {
                Some(gp::ST_OK) => {}
                Some(st) => fail(&format!("vote st={st}")),
                None => fail(&format!("vote rep bad len={n}")),
            }
            last_vote = Some(ballot);
        }

        hooks.on_frame(ui, presented, t_now);

        // —— 稳态等待：wait_many [wm READABLE (+input READABLE)] +
        //    deadline = min(next_wakeup, now+IDLE 帽, extra)；TIMEDOUT =
        //    期限到正常醒——渲染下一拍 / Idle 空转睡回。
        // B2 节流拍：render 未跑 → 引擎 last_now 未推进 → next_wakeup 的
        // vsync 拍对真实 now 可能已过点（照取即 deadline 在过去 = wait
        // 立即醒自旋），本拍等待直接钉开窗沿（最近 drew + 节流窗——与
        // swipe tick 常量同源锚各异（snap_paint_ns vs last_draw_ns），
        // 开窗拍可差 ≤一窗——单帧 ≤33ms 附加迟滞、自重对齐无冻结
        // （对抗审查 P3 勘正））；
        // 应用额外帽（armed 窗类）仍取更早者；事件（wm/input READABLE）
        // 照常即醒不受帽。
        let deadline = if pace_beat {
            let win = last_draw_ns.saturating_add(SNAP_PAINT_MIN_NS);
            hooks.extra_deadline().map_or(win, |e| win.min(e))
        } else {
            wait_deadline(ui.next_wakeup(), now(), hooks.extra_deadline())
        };
        // 退避到期准时醒（P3 韧性）：重探拍不迟滞——否则 Idle 相靠 10s
        // IDLE 帽兜底醒，最大拖后一个整帽（60s 档最坏 +10s）。到期点已
        // 过时 wait 立即 TIMEDOUT 醒，下一拍重探收口（无自旋：重探后
        // pending 真 = 等 hi READABLE，假 = 新退避点在未来）。
        let deadline = if input_down { deadline.min(input_rearm_at) } else { deadline };
        // 等待集：wm READABLE + 在途输入 READABLE + 额外唤醒通道（表变更订阅端）
        // + 宿主的额外唤醒句柄（启动器各应用输入通道端——有 poll 到达即醒）。
        let mut hs = [0 as Handle; 3 + EXTRA_WAKE_MAX];
        hs[0] = cfg.hw;
        let ss = [SIGNAL_READABLE; 3 + EXTRA_WAKE_MAX];
        let mut n = 1usize;
        if hi != 0 && input_pending {
            hs[n] = hi;
            n += 1;
        }
        let evt = hooks.event_wake_handle();
        if evt != 0 {
            hs[n] = evt; // 额外唤醒通道——醒后归 on_head 消费
            n += 1;
        }
        let mut extra = [0 as Handle; EXTRA_WAKE_MAX];
        let k = hooks.extra_wake_handles(&mut extra).min(EXTRA_WAKE_MAX);
        for h in extra[..k].iter().filter(|h| **h != 0) {
            hs[n] = *h;
            n += 1;
        }
        let mut idx = 0usize;
        let mut obs = 0u64;
        let wst = berry_object_wait_many(hs.as_ptr(), ss.as_ptr(), n, deadline, &mut idx, &mut obs);
        if wst != 0 && wst != BERRY_ERR_TIMEDOUT {
            fail(&format!("wait err={wst}"));
        }
    }
}

/// present 域 1B ST_BUSY 拒答的步进重试共尾（SUBMIT/FRAME_CALLBACK 面）：
/// 100ms 步进让出 CPU，总帽 [`PRESENT_BUSY_RETRY_CAP_NS`]（`cap_dl` = 各
/// 调用点局部帽位，0 = 首次起算）；到帽 fail（真死链面）。兑现 gui-wmd
/// 侧 ArbGate::Busy 分支「客户端 pump 侧步进重试」的宣称——快答未转发 +
/// 随行已关收，重发即安全（SUBMIT 面重发前须 fresh dup 别名）。
#[cfg(not(test))]
fn busy_step(what: &str, cap_dl: &mut u64) {
    let t = now();
    match busy_step_plan(cap_dl, t, busy_jitter_ns(t)) {
        BusyStep::FirstLog => diag(what),
        BusyStep::CapReached => fail(&format!("{what}: 帽到点")),
        BusyStep::Sleep(until) => {
            if berry_thread_sleep(until) != 0 {
                fail("busy retry sleep");
            }
        }
    }
}

/// present 域零随行单趟 RPC 的 ST_BUSY 步进重试环（RELEASE_WAIT /
/// FRAME_TIMING / VOTE 面；SUBMIT 面随行 fresh dup 别名、FRAME_CALLBACK 面
/// 须按 token 重发，各自内联同形不共用本环）：应答恰 1B ST_BUSY →
/// [`busy_step`] 后原样重发（零随行，重发即安全；快答未转发无副作用），
/// 其余应答即返 `(应答长, 随行 handle 数)`，由调用面解析。帽与步进见
/// [`PRESENT_BUSY_RETRY_CAP_NS`] / [`PRESENT_BUSY_RETRY_STEP_NS`]。
#[cfg(not(test))]
fn rpc_present_stable(
    hw: Handle,
    req: &[u8],
    rep: &mut [u8; 256],
    rhs: &mut [Handle; 8],
    what: &str,
) -> (usize, usize) {
    let mut cap_dl = 0u64;
    loop {
        let (n, nh) = rpc(hw, req, &[], rep, rhs);
        if !(n == 1 && rep[0] == gp::ST_BUSY) {
            return (n, nh);
        }
        for h in rhs.iter().take(nh) {
            close_h(*h);
        }
        busy_step(what, &mut cap_dl);
    }
}

/// 挂一轮 INPUT_POLL：inputd 阻塞批拉 ≤3 事件；-EBUSY = 通道满（前一轮
/// 未收），等 WRITABLE 后重试；其余错 = 输入面失效，返回 false。
#[cfg(not(test))]
fn input_arm(h: Handle) -> bool {
    let mut req = [0u8; 4];
    let n = gp::encode_input_poll_req(&mut req, gp::INPUT_EVENTS_MAX as u8);
    let mut deadline = 0u64;
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, core::ptr::null(), 0);
        if s == 0 {
            return true;
        }
        if s != BERRY_ERR_BUSY {
            diag(&format!("input send err={s}"));
            return false;
        }
        if deadline == 0 {
            deadline = now().saturating_add(10_000_000_000);
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_WRITABLE, deadline, &mut obs) != 0 {
            diag("input send wait timeout");
            return false;
        }
        deadline = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_guiproto::Rect;

    #[test]
    fn motion_publication_old_or_damaged_page_never_reopens_budget() {
        use berry_gfx::tier::{EffectsTier, MotionCeiling};
        let mut ui = berry_ui::Ui::<8>::new(320, 480);
        let mut word = 0;
        let before = ui.motion_budget();
        apply_motion_word(&mut ui, &mut word, 0);
        assert_eq!(ui.motion_budget(), before);
        let off = MotionCeiling { tier: EffectsTier::E0None, fps_cap: 0, blur: false };
        for v in [off.to_word(), 0, 0, 2 << 24, (1 << 24) | 0x1000, u32::MAX] {
            apply_motion_word(&mut ui, &mut word, v);
            assert_eq!(ui.vote_hint().max_hz, 0);
            assert!(!ui.motion_budget().enabled && !ui.motion_budget().blur);
        }
        let dim = MotionCeiling { tier: EffectsTier::E2SimpleFadeSlide, fps_cap: 30, blur: false };
        apply_motion_word(&mut ui, &mut word, dim.to_word());
        assert_eq!(ui.motion_budget().fps_cap, 30);
        assert!(ui.motion_budget().enabled && !ui.motion_budget().springs);
        ui.set_motion_policy(berry_ui::MotionPolicy { reduce_motion: true, ..ui.motion_policy() });
        let normal = MotionCeiling { tier: EffectsTier::E4LiquidGlassOptical, fps_cap: 240, blur: true };
        apply_motion_word(&mut ui, &mut word, normal.to_word());
        assert_eq!(ui.motion_budget().fps_cap, 240);
        assert!(!ui.motion_budget().enabled);
    }

    fn dmg(rects: &[(u32, u32, u32, u32)], full: bool) -> DamageSet {
        let mut d = DamageSet {
            rects: [Rect { x: 0, y: 0, w: 0, h: 0 }; berry_guiproto::DAMAGE_MAX],
            count: rects.len() as u8,
            adds: 0,
            full,
        };
        for (i, &(x, y, w, h)) in rects.iter().enumerate() {
            d.rects[i] = Rect { x, y, w, h };
        }
        d
    }

    #[test]
    fn sparse_bands_keep_hinge_gap_and_padding_unchanged() {
        use berry_gfx::cmd::{Color, CommandEncoder};
        let mut enc = CommandEncoder::new();
        enc.set_alpha(128).unwrap();
        enc.fill_rect(GfxRect::new(0, 0, 64, 96), Color { r: 255, g: 64, b: 32 }).unwrap();
        let dl = enc.finish();
        for ink in [false, true] {
            let desc = if ink { TextureDesc::new_alpha(64, 96, 272, TextureFormat::Rgbx) }
                else { TextureDesc::new(64, 96, 272, TextureFormat::Rgbx) }.unwrap();
            for regions in [[(0, 0, 64, 4), (0, 92, 64, 4)], [(0, 0, 6, 96), (58, 0, 6, 96)]] {
                let d = dmg(&regions, false);
                let mut fb = [0x31u8; 272 * 96];
                let mut reference = fb;
                if ink { Queue::new().submit_clear_transparent(&dl, &mut reference, &desc, None).unwrap(); }
                else { Queue::new().submit(&dl, &mut reference, &desc, &PassDescriptor::load()).unwrap(); }
                d.raster_incremental(&dl, &mut fb, &desc, ink).unwrap();
                for y in 0..96u32 {
                    for x in 0..68u32 {
                        let at = (y * 272 + x * 4) as usize;
                        let dirty = regions.iter().any(|&(a,b,w,h)| x>=a && x<a+w && y>=b && y<b+h);
                        let expected = if dirty { &reference[at..at+4] } else { &[0x31;4][..] };
                        assert_eq!(&fb[at..at+4], expected, "{x},{y} ink={ink}");
                    }
                }
            }
        }
    }

    #[test]
    fn overlapping_damage_blends_only_once() {
        use berry_gfx::cmd::{Color, CommandEncoder};
        let desc = TextureDesc::new(64, 96, 256, TextureFormat::Rgbx).unwrap();
        let mut fb = [0u8; 256 * 96];
        let mut enc = CommandEncoder::new();
        enc.set_alpha(128).unwrap();
        enc.fill_rect(GfxRect::new(0, 0, 64, 96), Color { r: 255, g: 255, b: 255 }).unwrap();
        let d = dmg(&[(0,0,64,3), (0,0,4,96)], false);
        d.raster_incremental(&enc.finish(), &mut fb, &desc, false).unwrap();
        assert_eq!(fb[0], 128);
    }

    /// 包络 = K 矩形并集外接（含分离带）；饱和加法（u32 界右下角不回卷：
    /// w/h 在 u32 域饱和后折 i32）。
    #[test]
    fn damage_envelope_is_union_bounding_box() {
        let d = dmg(&[(10, 20, 5, 5), (100, 200, 10, 10)], false);
        let e = damage_envelope(&d);
        assert_eq!((e.x, e.y, e.w, e.h), (10, 20, 100, 190));
        // 单 rect 恒等。
        let d1 = dmg(&[(0, 0, 800, 600)], false);
        let e1 = damage_envelope(&d1);
        assert_eq!((e1.x, e1.y, e1.w, e1.h), (0, 0, 800, 600));
        // 饱和（w/h 在 u32 域先饱和再折 i32）。
        let ds = dmg(&[(u32::MAX - 3, u32::MAX - 3, 4, 4)], false);
        let es = damage_envelope(&ds);
        assert_eq!((es.w, es.h), (3, 3));
    }

    /// 整帧判据：FULL 旗或 count==0；K>0 且无 FULL = 增量帧。
    #[test]
    fn damage_full_predicate() {
        assert!(damage_is_full(&dmg(&[], true)));
        assert!(damage_is_full(&dmg(&[], false))); // 空集视同整帧（立法兜底）
        assert!(!damage_is_full(&dmg(&[(1, 2, 3, 4)], false)));
        assert!(damage_is_full(&dmg(&[(1, 2, 3, 4)], true)));
    }

    /// 等待帽：min(next_wakeup, now+IDLE, extra)；None 让位；next_wakeup
    /// 晚于 IDLE 帽时收帽；额外帽（armed 窗类 3s 准时醒）最早者胜。
    #[test]
    fn wait_deadline_takes_earliest() {
        let mut limit = 0;
        assert_eq!(busy_step_plan(&mut limit, u64::MAX - 3, 0), BusyStep::FirstLog);
        assert_eq!(busy_step_plan(&mut limit, u64::MAX - 1, u64::MAX), BusyStep::Sleep(u64::MAX));
        assert_eq!(busy_step_plan(&mut limit, u64::MAX, 0), BusyStep::CapReached);
        assert_eq!(wait_deadline(None, u64::MAX - 3, Some(u64::MAX - 1)), u64::MAX - 1);
        let now = 1_000_000_000;
        // 无定时无额外 = IDLE 帽。
        assert_eq!(wait_deadline(None, now, None), now + IDLE_CAP_NS);
        // 定时早于帽 = 定时。
        assert_eq!(wait_deadline(Some(now + 1_000), now, None), now + 1_000);
        // 定时晚于帽 = 帽。
        assert_eq!(wait_deadline(Some(now + IDLE_CAP_NS * 2), now, None), now + IDLE_CAP_NS);
        // 额外帽最早。
        assert_eq!(wait_deadline(None, now, Some(now + 3_000_000_000)), now + 3_000_000_000);
        assert_eq!(
            wait_deadline(Some(now + 1_000), now, Some(now + 500)),
            now + 500
        );
    }

    /// 在途帽契约：恰等于两个服务端 30s 帽周期（inputd
    /// POLL_BLOCK_CAP_NS——一个周期必应答 + 一个周期到货余量）；改此值
    /// 须有意识地重估「客户端复位不误杀慢而活的服务端」契约。
    #[test]
    fn input_stale_cap_is_two_server_caps() {
        assert_eq!(INPUT_STALE_CAP_NS, 2 * 30_000_000_000);
    }

    /// ST_BUSY 重试帽契约：8s > presarb 属主租约 5s（gui-wmd 侧
    /// PRESENT_LEASE_NS——到帽前属主事务必已收口或被租约抢占，本端重试
    /// 必过）；步进 100ms。改值须有意识地重估「帽盖住租约窗」契约。
    #[test]
    fn present_busy_retry_cap_covers_presarb_lease() {
        const PRESENT_LEASE_NS: u64 = 5 * 1_000_000_000;
        assert_eq!(PRESENT_BUSY_RETRY_CAP_NS, 8 * 1_000_000_000);
        assert!(PRESENT_BUSY_RETRY_CAP_NS > PRESENT_LEASE_NS);
        assert_eq!(PRESENT_BUSY_RETRY_STEP_NS, 100 * 1_000_000);
        assert_eq!(PRESENT_BUSY_RETRY_JITTER_NS, 32 * 1_000_000);
        assert!(PRESENT_BUSY_RETRY_JITTER_NS < PRESENT_BUSY_RETRY_STEP_NS);
    }

    /// ST_BUSY 步进重试判定真值表（RELEASE_WAIT/RELEASE/FRAME_TIMING/VOTE
    /// 单趟点与 SUBMIT 内联环的判定单源）：首次 BUSY 起算帽位并要求打一行
    /// 诊断；帽内每步睡 100ms；帽到点（含恰在帽上）= fail 面；帽位一经起算
    /// 不再改写（第二次 BUSY 不重置帽——否则持续 BUSY 永不到帽）。
    #[test]
    fn busy_step_plan_truth_table() {
        const T: u64 = 5_000_000_000;
        let mut cap = 0u64;
        // 首次：起算帽位 = now + 帽，打诊断行（抖动不进首支）。
        assert_eq!(busy_step_plan(&mut cap, T, 7_000_000), BusyStep::FirstLog);
        assert_eq!(cap, T + PRESENT_BUSY_RETRY_CAP_NS);
        // 帽内：睡一步（值 = now + 步进 + 抖动），帽位不动。
        assert_eq!(busy_step_plan(&mut cap, T + 200_000_000, 0), BusyStep::Sleep(T + 200_000_000 + PRESENT_BUSY_RETRY_STEP_NS));
        assert_eq!(
            busy_step_plan(&mut cap, T + 200_000_000, 5_000_000),
            BusyStep::Sleep(T + 200_000_000 + PRESENT_BUSY_RETRY_STEP_NS + 5_000_000)
        );
        // 抖动夹到上限内（越界值不放大步进）。
        assert_eq!(
            busy_step_plan(&mut cap, T + 200_000_000, PRESENT_BUSY_RETRY_JITTER_NS + 123),
            BusyStep::Sleep(T + 200_000_000 + PRESENT_BUSY_RETRY_STEP_NS + PRESENT_BUSY_RETRY_JITTER_NS - 1)
        );
        assert_eq!(cap, T + PRESENT_BUSY_RETRY_CAP_NS);
        // 持续 BUSY 不重置帽：帽前最后一拍仍是睡。
        let cap_at = cap;
        assert_eq!(busy_step_plan(&mut cap, cap_at - 1, 0), BusyStep::Sleep(cap_at - 1 + PRESENT_BUSY_RETRY_STEP_NS));
        // 帽到点（恰在帽上与帽后）= fail 面。
        assert_eq!(busy_step_plan(&mut cap, cap_at, 0), BusyStep::CapReached);
        assert_eq!(busy_step_plan(&mut cap, cap_at + 1, 0), BusyStep::CapReached);
        // 帽内步数下界：帽 8s、步进加抖动至多 132ms，到帽前至少 60 步。
        assert!(PRESENT_BUSY_RETRY_CAP_NS / (PRESENT_BUSY_RETRY_STEP_NS + PRESENT_BUSY_RETRY_JITTER_NS) >= 60);
    }

    /// 步进抖动：恒在 [0, 上限) 内；不同种子散得开（锁相破除面——固定步进与 100ms 帧周期同频时
    /// 重试相位不动，抖动让相位每步走动）。
    #[test]
    fn busy_jitter_spreads_within_bound() {
        let mut distinct = alloc::collections::BTreeSet::new();
        for k in 0..64u64 {
            let j = busy_jitter_ns(5_000_000_000 + k * 1_003_733);
            assert!(j < PRESENT_BUSY_RETRY_JITTER_NS);
            distinct.insert(j / 1_000_000);
        }
        assert!(distinct.len() >= 16, "64 个种子只散出 {} 个毫秒档", distinct.len());
    }

    /// 退避真值表（P3 韧性）：1s/4s/16s 步进，越表封顶 60s 循环——瞬时
    /// 抖动 1s 即愈、真死通道 60s 周期恒探永不放弃；单调不降。
    #[test]
    fn input_rearm_backoff_truth_table() {
        assert_eq!(input_rearm_backoff_ns(1), 1 * 1_000_000_000);
        assert_eq!(input_rearm_backoff_ns(2), 4 * 1_000_000_000);
        assert_eq!(input_rearm_backoff_ns(3), 16 * 1_000_000_000);
        assert_eq!(input_rearm_backoff_ns(4), 60 * 1_000_000_000);
        assert_eq!(input_rearm_backoff_ns(5), 60 * 1_000_000_000);
        assert_eq!(input_rearm_backoff_ns(u64::MAX), 60 * 1_000_000_000);
        let mut prev = 0u64;
        for f in 1..=8u64 {
            let d = input_rearm_backoff_ns(f);
            assert!(d >= prev, "backoff must be non-decreasing: fails={f} d={d} prev={prev}");
            prev = d;
        }
    }

    /// 步进几何契约：每档 ×4、帽 60s、表与纯函数单源对齐（表内逐档 ==
    /// fn(i+1)，越表恒帽；0 防御取首档）。改值须有意识地重估契约。
    #[test]
    fn input_rearm_backoff_geometry() {
        assert_eq!(INPUT_REARM_BACKOFF_STEPS_NS.len(), 3);
        assert_eq!(INPUT_REARM_BACKOFF_STEPS_NS[0], 1_000_000_000);
        for w in INPUT_REARM_BACKOFF_STEPS_NS.windows(2) {
            assert_eq!(w[1], w[0] * 4);
        }
        assert_eq!(INPUT_REARM_BACKOFF_CAP_NS, 60 * 1_000_000_000);
        for (i, &v) in INPUT_REARM_BACKOFF_STEPS_NS.iter().enumerate() {
            assert_eq!(input_rearm_backoff_ns(i as u64 + 1), v);
        }
        let past = INPUT_REARM_BACKOFF_STEPS_NS.len() as u64 + 1;
        assert_eq!(input_rearm_backoff_ns(past), INPUT_REARM_BACKOFF_CAP_NS);
        assert_eq!(input_rearm_backoff_ns(0), INPUT_REARM_BACKOFF_STEPS_NS[0]);
    }

    /// 事件去向判定真值表：宿主截流钩子取默认值（false）时指针帧进引擎、键盘帧交 on_key——
    /// 与加钩子之前逐字节一致；宿主截流为 true 时改道给宿主；指针帧与键盘帧互不串道。
    #[test]
    fn input_dispatch_defaults_match_pre_hook_behavior() {
        assert_eq!(input_dispatch(false, false), InputAction::Push);
        assert_eq!(input_dispatch(true, false), InputAction::OnKey);
        assert_eq!(input_dispatch(false, true), InputAction::HostPointer);
        assert_eq!(input_dispatch(true, true), InputAction::HostKey);
        // 四格互异：没有一格结论落在另一格上。
        let all = [
            input_dispatch(false, false),
            input_dispatch(true, false),
            input_dispatch(false, true),
            input_dispatch(true, true),
        ];
        for i in 0..all.len() {
            for j in i + 1..all.len() {
                assert_ne!(all[i], all[j]);
            }
        }
    }

    /// SUBMIT 撞忙裁决真值表：帽到点一律丢帧（宿主不声明也让不掉重试——原先这里是 fail）；
    /// 帽内：宿主声明可让位即丢、否则重试；首忙与步进两拍同判。
    #[test]
    fn busy_verdict_truth_table() {
        assert_eq!(busy_verdict(BusyStep::CapReached, false, 0), BusyVerdict::Drop);
        assert_eq!(busy_verdict(BusyStep::CapReached, true, 0), BusyVerdict::Drop);
        assert_eq!(busy_verdict(BusyStep::FirstLog, false, 0), BusyVerdict::Retry);
        assert_eq!(busy_verdict(BusyStep::Sleep(7), false, 99), BusyVerdict::Retry);
        // 可让位帧：撞忙不足 PRESENT_BUSY_DROP_AFTER_TRIES 次仍重试（每步带抖动，拆锁相），够了才丢。
        assert_eq!(busy_verdict(BusyStep::FirstLog, true, 0), BusyVerdict::Retry);
        assert_eq!(busy_verdict(BusyStep::Sleep(7), true, PRESENT_BUSY_DROP_AFTER_TRIES - 1), BusyVerdict::Retry);
        assert_eq!(busy_verdict(BusyStep::Sleep(7), true, PRESENT_BUSY_DROP_AFTER_TRIES), BusyVerdict::Drop);
        assert_eq!(PRESENT_BUSY_DROP_AFTER_TRIES, 3);
    }

    /// 截流钩子与额外唤醒钩子的默认实现是空操作：截流恒 false、额外句柄 0 个且不写窗——
    /// 全部取默认实现的宿主，输入去向与等待集与加钩子之前相同（应用不走任何新路径）。
    #[test]
    fn default_input_hooks_are_no_ops() {
        struct DefaultHost;
        impl HostHooks for DefaultHost {
            fn on_head(&mut self, _ui: &mut UiMain, _t_now: u64) {}
            fn on_msgs(&mut self, _ui: &mut UiMain, _msgs: &MsgBuf, _t_now: u64) {}
            fn on_tick(&mut self, _ui: &mut UiMain, _t_now: u64) {}
            fn on_presented(&mut self, _ui: &mut UiMain, _presented: u64) {}
            fn on_frame(&mut self, _ui: &mut UiMain, _presented: u64, _t_now: u64) {}
            fn extra_deadline(&mut self) -> Option<u64> {
                None
            }
        }
        let mut h = DefaultHost;
        let ev = gp::PointerEvent {
            phase: gp::PHASE_DOWN,
            device_id: gp::DEV_POINTER,
            buttons: 0,
            flags: 0,
            pointer_id: 0,
            timestamp_ns: 0,
            x: 10,
            y: 20,
            pressure: 0,
            contact_major: 0,
            contact_minor: 0,
            history: [gp::Sample { timestamp_ns: 0, x: 0, y: 0 }; gp::INPUT_SAMPLES_MAX - 1],
            history_len: 0,
        };
        assert!(!h.on_pointer_frame(&ev));
        assert!(!h.on_key_frame(&ev));
        assert!(!h.drop_frame_on_busy(), "缺省不丢帧：步进重试到帽的旧口径");
        assert!(!h.ink_surface(), "default hook submits opaque surface");
        assert_eq!(submit_surface_id(0xFFFF, false), 0xFFFF);
        assert_eq!(submit_surface_id(0xFFFF, true), INK_SURFACE_ID);
        assert_eq!(INK_SURFACE_ID, 0xFFFE);
        // 30Hz pace beat skips opaque heavy frames inside the 33ms window, never SysInk band frames.
        let px_1080 = 1920u64 * 1080;
        let last = 1_000_000_000u64;
        assert!(should_pace_beat(false, false, false, last, last + 5_000_000, px_1080));
        assert!(!should_pace_beat(false, true, false, last, last + 5_000_000, px_1080));
        assert!(!should_pace_beat(true, false, false, last, last + 5_000_000, px_1080));
        assert!(!should_pace_beat(false, false, true, last, last + 5_000_000, px_1080));
        assert!(!should_pace_beat(false, false, false, last, last + SNAP_PAINT_MIN_NS, px_1080));
        assert!(!should_pace_beat(false, false, false, last, last + 5_000_000, 800 * 600));
        // 用户态固定位互不重叠（mmap VA 窗 [0x5000_0000,0x6000_0000) 内每 16MiB 一格——
        // 撞位的实抓见 INK_FRAME_VA 文档）：帧缓冲 +16MiB、壁纸缓存 +32MiB、字库 +64MiB、墨面 +96MiB。
        assert_eq!(INK_FRAME_VA, 0x5600_0000);
        assert_eq!(FRAME_VA, 0x5100_0000);
        assert_ne!(INK_FRAME_VA, FRAME_VA);
        assert_ne!(INK_FRAME_VA, 0x5200_0000, "ink VA must not overlap launcher wallcache");
        assert_ne!(INK_FRAME_VA, 0x5300_0000);
        assert_ne!(INK_FRAME_VA, 0x5400_0000, "ink VA must not overlap the system font gift");
        assert_ne!(INK_FRAME_VA, 0x5500_0000, "ink VA must not overlap launcher blur cache");
        assert_ne!(INK_FRAME_VA, 0x5700_0000, "ink VA must not overlap launcher thumb cache");
        assert!(INK_FRAME_VA % 0x0100_0000 == 0 && INK_FRAME_VA < 0x6000_0000);
        let mut out = [7 as Handle; EXTRA_WAKE_MAX];
        assert_eq!(h.extra_wake_handles(&mut out), 0);
        assert_eq!(out, [7 as Handle; EXTRA_WAKE_MAX], "默认实现不写窗");
        // 缺省钩子下的去向：指针 Push、键盘 OnKey。
        assert_eq!(input_dispatch(ev.device_id == gp::DEV_KEYBOARD, h.on_pointer_frame(&ev)), InputAction::Push);
        let mut key = ev;
        key.device_id = gp::DEV_KEYBOARD;
        assert_eq!(input_dispatch(key.device_id == gp::DEV_KEYBOARD, h.on_key_frame(&key)), InputAction::OnKey);
        // 等待集容量：固定三项 + 额外帽 ≤ 内核 wait_many 的 16 项上限。
        assert!(3 + EXTRA_WAKE_MAX <= 16);
        // 写窗与活应用名额同值（启动器 feeder 表帽 6）——写窗小于名额时多出的应用进不了并等集。
        assert_eq!(EXTRA_WAKE_MAX, 6);
    }
}
