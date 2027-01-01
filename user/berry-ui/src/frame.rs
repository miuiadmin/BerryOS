//! berry-ui 帧循环态（GUI-3——`docs/GUI-3实施设计草案-v1.0.md` §3.8：验收②
//! 主体 + 软 vsync；ADR #53 三态停帧 RUN/SETTLE/IDLE + FPS
//! expected/actual 双轨）。
//!
//! - **三态纯函数状态机**（[`next_phase`]）：任一工作信号 → Run；全假
//!   但在途帧回调未清 → Settle；全假无在途 → Idle；静默超
//!   [`crate::IDLE_AFTER_MS`]（OH 常量 2000ms）**强降 Idle 兜底**——
//!   Run 与卡死的 Settle 同裁（信号在先：有工作即 Run，强降只裁静默）。
//! - **IDLE = [`next_wakeup`] == None**（撤软 vsync 定时器、睡事件——
//!   R3 反面清单对策）；引擎不持定时器（request-driven——GUI-10 ⑤
//!   形态的最薄实现）：算出下一应醒**绝对 ns** 交 embedder 睡/等。
//! - **vsync 拍沿含沿不欠拍**（[`next_vsync_tick`]）：now 恰在拍上 =
//!   本拍即返——wake 后立即渲不欠拍（§3.8）。
//! - **credits 背压簿记**（[`Credits`]）：≤ `CREDITS_MAX`（guiproto 单
//!   源）——帽满不提交不轰炸（对齐条 8）。
//! - **vote 产票不仲裁**（[`ballot_for`]）：仲裁在显示服务（对齐条 12）；
//!   v1 票值定值表（scene 取 guiproto 单源）+ B2b 像素预算感知封顶
//!   （高像素域 preferred/max 钳 60——[`SOFT_RENDER_HEAVY_PX`]）。
//! - 零 panic / 零分配：period 0（vsync 未协商）退化即时，不除零。
//!
//! - **集成接缝（已收敛）**：next_vsync_tick / next_wakeup / Credits /
//!   ballot_for 均为单源——lib.rs 的 Ui 内联面（next_tick_at / credits
//!   u8 记账 / vote_hint 派生票 / next_wakeup 内联）已迁本模块消费
//!   （`#[allow(dead_code)]` 全摘）；语义以 §6+§5 wire 语义对齐为准
//!   （credits：显示服务报的**剩余信用**是真值源，outstanding =
//!   MAX − remaining 互为补码）。

use crate::damage::DamageSet;

/// 帧循环三态（§6 冻结；Debug+Clone+Copy+PartialEq+Eq）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePhase {
    /// 有工作（damage/anim/input 任一）——持续渲。
    Run,
    /// 工作已空但在途帧回调未清——等 settle 收口。
    Settle,
    /// 停帧：零 SUBMIT 零 FRAME_CALLBACK（对齐条 6）——撤定时器睡事件。
    Idle,
}

/// 帧循环输入信号（§6 冻结字段）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSignals {
    pub damage: bool,
    pub anim: bool,
    pub input: bool,
    /// 在途帧回调未清（present_pending——Settle 态的判定源）。
    pub present_pending: bool,
}

/// 三态转移纯函数（§6 冻结签名；验收②）。`idle_ms_since_work` = 自上
/// 次工作以来的静默毫秒数。真值表（§3.8）：
///
/// | 条件 | 次态 |
/// |------|------|
/// | damage ∨ anim ∨ input | Run |
/// | 静默 > IDLE_AFTER_MS | Idle（强降——Run/卡死 Settle 同裁兜底） |
/// | present_pending | Settle |
/// | 其余 | Idle |
///
/// `cur` 逻辑上被上表覆盖（每行结论与 cur 无关）——保留在签名里是 §6
/// 冻结面（调用方调试打印用），真值不读它。
pub fn next_phase(cur: FramePhase, sig: FrameSignals, idle_ms_since_work: u64) -> FramePhase {
    let _ = cur; // 见上：真值表与现态无关（§3.8「保持/升级」由信号自证）
    if sig.damage || sig.anim || sig.input {
        return FramePhase::Run;
    }
    if idle_ms_since_work > crate::IDLE_AFTER_MS {
        return FramePhase::Idle;
    }
    if sig.present_pending {
        return FramePhase::Settle;
    }
    FramePhase::Idle
}

/// 下一个 vsync 拍点（绝对 ns）。period 0（未协商/无效）→ now（退化即
/// 时——不除零）；**now 恰在拍沿 → 返 now 本拍**（含沿不欠拍：wake 后
/// 立即渲不欠拍——§3.8）。phase 以 mod 归一（敌意 phase ≥ period 容忍）。
pub(crate) fn next_vsync_tick(now_ns: u64, period_ns: u64, phase_ns: u64) -> u64 {
    if period_ns == 0 {
        return now_ns;
    }
    let phase = phase_ns % period_ns;
    let now_phase = now_ns % period_ns;
    if now_phase == phase {
        return now_ns;
    }
    let delta = if now_phase < phase {
        phase - now_phase
    } else {
        period_ns - (now_phase - phase)
    };
    now_ns.saturating_add(delta)
}

/// 下一应醒时刻（绝对 ns；§3.8 request-driven——引擎不持定时器，本值
/// 交 embedder 睡/等事件）。**Idle → None = 撤软 vsync 定时器、睡事
/// 件**（R3 反面清单对策）。Run = min(vsync 拍点, 动画期限, 强降闹钟)；
/// Settle = 强降闹钟（在途回调迟到的兜底醒）。所有期限取 max(now)——
/// 过点期限 = 立即醒（不回拨等待）。
pub(crate) fn next_wakeup(
    phase: FramePhase,
    now_ns: u64,
    last_work_ns: u64,
    period_ns: u64,
    phase_ns: u64,
    anim_deadline_ns: Option<u64>,
) -> Option<u64> {
    if phase == FramePhase::Idle {
        return None;
    }
    // 静默强降闹钟（Run/卡死 Settle 共用兜底）
    let idle_at = last_work_ns.saturating_add(crate::IDLE_AFTER_MS * 1_000_000);
    // Settle 在恰好 IDLE_AFTER_MS 仍有效。过了首个检查点但整数毫秒数
    // 尚未跨界时，重约下一毫秒而非反复返回当前时间。
    let mut t = if phase == FramePhase::Settle && now_ns >= idle_at {
        idle_at.saturating_add(1_000_000).max(now_ns)
    } else {
        idle_at.max(now_ns)
    };
    if phase == FramePhase::Run {
        let vs = next_vsync_tick(now_ns, period_ns, phase_ns);
        if vs < t {
            t = vs;
        }
        if let Some(d) = anim_deadline_ns {
            let d = d.max(now_ns); // 过点动画期限 → 立即
            if d < t {
                t = d;
            }
        }
    }
    Some(t)
}

/// credits 背压簿记（§3.8：≤ `CREDITS_MAX`——guiproto 单源；对齐条 8
/// 「不轰炸」：帽满即不提交）。outstanding = 已提交未应答数。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Credits {
    outstanding: u8,
}

impl Credits {
    pub(crate) const fn new() -> Self {
        Self { outstanding: 0 }
    }

    /// 试图占一信用：true = 可提交；false = 帽满（调用方不提交——
    /// backpressure 是义务不是建议）。
    pub(crate) fn submit(&mut self) -> bool {
        if self.outstanding >= berry_guiproto::CREDITS_MAX {
            return false;
        }
        self.outstanding += 1;
        true
    }

    /// present 应答回填：显示服务报的**剩余信用**是真值源
    /// （outstanding = MAX − remaining；未知应答不猜测）。
    pub(crate) fn on_presented(&mut self, credits_remaining: u8) {
        let remaining = credits_remaining.min(berry_guiproto::CREDITS_MAX);
        self.outstanding = berry_guiproto::CREDITS_MAX - remaining;
    }
}

/// 软渲染高像素阈（渲染域像素数 w*h，B2/B2b 两帽共用单源）：超此值的
/// 域里 120Hz 档对单 vCPU 软光栅 + CPU blit 管线结构性不可达——1080P
/// 实测 snap 帧实需 15-18ms（壁纸 SmoothArgb 全幅重双线性 ≈11.5ms 主导
/// + 图标/标签 + guifbd 逐行读拷贝 2-4ms），120Hz 预算 8.3ms 恒被击穿
/// 2×、60Hz 预算 16.7ms 贴线（PANELARB sw hz=120 src=vote 实锤即此链）。
/// 两处立法引本阈：① [`ballot_for`] 像素预算感知封顶（preferred/max 钳
/// 60——防「票投 120 又喂不动 120」的自我饱和）；② swipe snap 的 30Hz
/// 落画节流门（`swipe::SNAP_PAINT_MIN_NS` 窗的域判定）。在域示例：
/// 1088×1920 = 2.09M px、1080×1920 = 2.07M px；不在域：480×1000 =
/// 0.48M px、720×1280 = 0.92M px——低像素域 60Hz 预算内付得起，观感
/// 不降档、行为零变化。
pub const SOFT_RENDER_HEAVY_PX: u64 = 1_500_000;

/// 单帧产物（§6 冻结字段；render_frame 返回值）。`drew=false`（damage
/// 空）= **不提交**（「无 damage 不提交」+ IDLE 零 SUBMIT 零
/// FRAME_CALLBACK，对齐条 6）。
#[derive(Debug, Clone)]
pub struct FrameOutcome {
    pub drew: bool,
    pub damage: DamageSet,
    /// 期望呈现时刻（未来拍点 = expected 轨数据源，对齐条 7）。
    pub expected_present_ns: u64,
    /// 本帧 SUBMIT 截止（AP4——P2 latch 面下 = 预期呈现拍点：SUBMIT 迟
    /// 于该点即顺延一帧；deadline_miss 遥测以此为判）。skipped 帧 = 0
    /// （无提交无截止——与 rate_hint 0 同诚实口径）。
    pub deadline_ns: u64,
    /// 每帧必填的帧率提示（对齐条 12；drew=false 的跳过帧诚实填 0）。
    pub rate_hint_hz: u8,
}

impl FrameOutcome {
    /// 跳过帧（damage 空——无提交）：damage 空集、rate_hint 0（不提交
    /// 的帧无帧率话语权）。lib.rs `render_frame` 的 `drew=false` 出口走
    /// 此构造器——跳过帧语义单源（字段注「诚实填 0」的执法点）；embedder
    /// 侧落画节流拍（B2——整拍不进 render_frame，见 berry-appshell pump）
    /// 亦经此构造零提交产物。pub：跨 crate 消费面（pump 形 embedder）。
    pub fn skipped(expected_present_ns: u64) -> Self {
        Self {
            drew: false,
            damage: crate::damage::DamageSet::new(),
            expected_present_ns,
            deadline_ns: 0,
            rate_hint_hz: 0,
        }
    }
}

/// 帧率协商票面（§6 冻结——**引擎只产票不仲裁**，仲裁在显示服务，
/// 对齐条 12）。全字段 pub（§6 逐字——sticky 为粘性场景位，v1 票源恒
/// 0 除 IDLE 场景置 1 停帧粘滞）；`scene` 携 berry_intent 六档值
/// （GUI-8 §4 段①/ADR #58 收官——SCENE 词表退役，见 `ballot_for`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoteBallot {
    pub min_hz: u16,
    pub max_hz: u16,
    pub preferred_hz: u16,
    pub scene: u8,
    pub sticky: u8,
}

/// 场景票面定值表（v1）：idle（**可全停**——min/max/preferred 全 0 +
/// sticky=1 停帧粘滞）/ 交互进行中（120 档）/ 动画（60 档）/ 常态
/// （60 档上限）。scene 携 berry_intent 六档值（GUI-8 §4 段①/ADR #58
/// 收官：帧率 ballot = berry_intent 的图形场景特化——hz 三元组仍按图形
/// 相位分档，档位字节折进六档语义域：交互谱系三相位 → INTERACTIVE、
/// idle → BACKGROUND）。sticky 唯置位点 = idle（停帧粘滞——显示服务
/// 收到 sticky 票后不再唤醒引擎，§3.8）。
///
/// `render_px` = 渲染域像素数（w*h）：超 [`SOFT_RENDER_HEAVY_PX`] 时
/// B2b 像素预算感知封顶——preferred/max 钳 60（120 档在高像素软渲染下
/// 结构性不可达，立法防自我饱和；max 钳后仲裁器 g_range 的 G_max 同步
/// 收口，A6 boost 的 min(BOOST_HZ, G_max) 一并被压——票面是唯一钳点）。
pub(crate) fn ballot_for(
    anim_active: bool,
    interacting: bool,
    idle: bool,
    render_px: u64,
) -> VoteBallot {
    let mut ballot = if idle {
        VoteBallot {
            min_hz: 0,
            max_hz: 0,
            preferred_hz: 0,
            scene: berry_guiproto::Intent::Background as u8,
            sticky: 1,
        }
    } else if interacting {
        VoteBallot {
            min_hz: 60,
            max_hz: 120,
            preferred_hz: 120,
            scene: berry_guiproto::Intent::Interactive as u8,
            sticky: 0,
        }
    } else if anim_active {
        VoteBallot {
            min_hz: 30,
            max_hz: 120,
            preferred_hz: 60,
            scene: berry_guiproto::Intent::Interactive as u8,
            sticky: 0,
        }
    } else {
        VoteBallot {
            min_hz: 0,
            max_hz: 60,
            preferred_hz: 60,
            scene: berry_guiproto::Intent::Interactive as u8,
            sticky: 0,
        }
    };
    // B2b 封顶执法：纯下钳（min()）零上抬——interacting 档 {60,120,120} →
    // {60,60,60}、anim 档 {30,120,60} → {30,60,60}；常态 {0,60,60} 与
    // idle 全 0 不受影响（min_hz 不动：interacting 的 60 保底原样——
    // 拖拽跟手下限不因高像素降档）。
    if render_px > SOFT_RENDER_HEAVY_PX {
        ballot.max_hz = ballot.max_hz.min(60);
        ballot.preferred_hz = ballot.preferred_hz.min(60);
    }
    ballot
}
