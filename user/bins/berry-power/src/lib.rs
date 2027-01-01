//! berry-power —— 电源中枢服务纯函数核。
//!
//! `svcmgr` 预拉起 `src/main.rs` 常驻循环：拉取调度器 util 快照，计算
//! [`PowerCore::freq_plan`]，经 [`commit::PowerCommits`] 逐槽提交 PM 帽和
//! UClamp 下限。设备帧通道尚未接入；起机 loopback 仅在独立探针中运行。
//!
//! 四件核心面：
//!
//! 1. [`cap`]——**频率帽聚合点**：多源帽（thermal/调度 hint/低电）→ 取
//!    min → 唯一输出。**帽不新开通道**执法锚 ADR #66 ②（频率帽汇入
//!    berry-power 同一内核聚合点取 min = 唯一合法帽书写面；对调度器 =
//!    系统态叠加票 #42 只叠加）。
//! 2. [`charge`]——**充电限流票仲裁**：JEITA 票 + 低电票 + 用户帽 → min
//!    （chargerd 契约位；ADR #68 `CHG_OP_VOTE_LIMIT{limit_pct, reason:u8}`
//!    最少者赢/断线自动撤票/chargerd 持有；JEITA 出票方 = berry-thermal，
//!    ADR #66 ⑤）。**票面单位 = mA（F1 终裁，04 号复核 §6-3：#66 电流版
//!    为终态形态；#68 pct 面 = 冻结快照，经设计容量桥兼容读写——
//!    `charge::{pct_of_ma, ma_of_pct}`，升版改口）**。
//! 3. [`util`]——**util EWMA 消费位**：输入口 + 衰减算式（折叠数学单源
//!    `berry-emface::ewma_fold`，零第二实现）+ schedutil 同构
//!    `f ≈ util × fmax / capacity`（CP-08 验收线原文）。
//! 4. [`session`]——**berry-pwproto 帧接收/应答**（loopback 可测；协议
//!    单源 user/berry-pwproto，ADR #68 ③ 零新 syscall 载体）。
//!
//! [`PowerCore`] 把四件组装成可驱动的裁决机：sim 快照字节 → 会话/策略
//! （battery 喂低电策略；thermal/modem 只进遥测——**本服务不养第二套热
//! 表**，热帽/JEITA 票归 berry-thermal，ADR #66 边界）+ util 窗账 →
//! [`PowerCore::decide`] 出统一裁决（帽/票/频率）。策略参数 =
//! [`PolicyParams`]（推断标注见字段注）。
//!
//! 纯函数纪律（berry-pwproto/berry-emface 同款）：零分配、零 unsafe、
//! 零 panic 路径（坏输入一律 Result/Option 拒面）；no_std（test 例外）。

#![cfg_attr(not(test), no_std)]

pub mod cap;
pub mod charge;
pub mod commit;
pub mod feedback;
pub mod hint;
pub mod plan;
pub mod session;
pub mod util;

pub use berry_pwproto::{BatterySnapshot, Snapshot};

pub use cap::{CapDecision, CapErr, FreqCapAgg, CAP_SOURCES, CAP_SRC_LOWBATT, CAP_SRC_SCHEDHINT, CAP_SRC_THERMAL};
pub use charge::{
    ma_of_pct, pct_of_ma, ChgArbiter, ChgDecision, ChgErr, CHG_LIMIT_UNLIMITED_MA,
    CHG_LIMIT_UNLIMITED_PCT, CHG_REASON_JEITA, CHG_REASON_LOWBATT, CHG_REASON_NONE,
    CHG_REASON_USER, CHG_SLOT_JEITA, CHG_SLOT_LOWBATT, CHG_SLOT_USER, CHG_SLOTS,
};
pub use session::{SessEvent, PwSession};
pub use util::{
    dsu_target_freq_khz, jank_boost_uclamp, schedutil_freq_khz, schedutil_freq_khz_headroom,
    UtilTrack, DSU_MEM_STALL_THRESH_Q10,
};
// 4 簇频点计划面（常驻事件循环任务 1）：per-CPU util → 簇目标频 + Uncore
// DSU + Jank 闭环同拍产出（纯函数，`plan` 模块注）。
pub use plan::{
    plan_freqs, single_domain_topology, ClusterSpec, DsuParams, FreqPlan, CLUSTERS,
    CLUSTER_FMIN_KHZ,
};
// v3 四动作 hint 产面（本刀）：①placement/②frequency/③weight/④EPP 一次
// 读全——①③④经 policy_bind 表条目字段注入、②PM 域自家裁决（`hint`
// 模块注定谳）。
pub use hint::{
    action_hints, epp_flags, weight_delta, ActionHints, THERMAL_EFF_LEVEL, UTIL_HI, UTIL_LO,
    WEIGHT_STEP,
};

/// 亮屏活跃态基准轮询间隔（50 ms）。
pub const POLL_ACTIVE_NS: u64 = 50_000_000;
/// 静置一级退避轮询间隔（200 ms）。
pub const POLL_BACKOFF_L1_NS: u64 = 200_000_000;
/// 静置二级退避轮询间隔（1000 ms）。
pub const POLL_BACKOFF_L2_NS: u64 = 1_000_000_000;

/// 供电与产品形态档（对齐《手表低功耗与多形态电源管理规范》§4.1 `PowerTier` P0–P3）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerFormTier {
    /// P0 市电持续供电（无头服务器/市电台式机，无电池）。
    MainsServer,
    /// P1 微型电池（智能手表/穿戴，退避最快，熄屏零周期唤醒）。
    MicroWatch,
    /// P2 移动电池（智能手机，亮屏逐级退避，熄屏零周期唤醒）。
    MobilePhone,
    /// P3 大容量电池（平板/笔记本，亮屏温和退避，电池熄屏零周期唤醒）。
    LargeBattery,
}

/// 低功耗阻断 B1 自适应轮询策略纯状态机：决定下一次 util 采样周期（ns），
/// `None` 表示撤除定时轮询、进入纯事件驱动无限阻塞（对应 `wait_many(u64::MAX)`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdaptivePollPolicy {
    pub tier: PowerFormTier,
}

impl AdaptivePollPolicy {
    /// 构造指定形态档的自适应轮询策略。
    pub const fn new(tier: PowerFormTier) -> Self {
        AdaptivePollPolicy { tier }
    }

    /// 计算下一次轮询间隔（ns）；`None` = 事件驱动零周期唤醒（`wait_many(u64::MAX)`）。
    ///
    /// - 电池设备（`MicroWatch` / `MobilePhone` / `LargeBattery`）在 `screen_off == true` 时恒返 `None`；
    /// - `MainsServer` 无屏态仍按负载驱动（活跃 50 ms，静置逐级退避至 `None`）；
    /// - 亮屏活跃态 50 ms（`MicroWatch` 低电时收紧至 200 ms），静置按 `idle_ticks` 逐级退避
    ///   `200 ms → 1000 ms → None`，`MicroWatch` 退避最快，电池设备低电时进一步加速退避。
    pub const fn next_poll_interval_ns(
        &self,
        screen_off: bool,
        active_load: bool,
        low_batt: bool,
        idle_ticks: u32,
    ) -> Option<u64> {
        if screen_off {
            match self.tier {
                PowerFormTier::MicroWatch
                | PowerFormTier::MobilePhone
                | PowerFormTier::LargeBattery => return None,
                PowerFormTier::MainsServer => {}
            }
        }

        if active_load {
            return match (self.tier, low_batt) {
                (PowerFormTier::MicroWatch, true) => Some(POLL_BACKOFF_L1_NS),
                _ => Some(POLL_ACTIVE_NS),
            };
        }

        // 静置逐级退避门槛：(进入 1000ms 的 tick 门槛, 进入 None 无限阻塞的 tick 门槛)。
        let (l2_ticks, park_ticks) = match (self.tier, low_batt) {
            (PowerFormTier::MicroWatch, true) => (1, 2),
            (PowerFormTier::MicroWatch, false) => (2, 4),
            (PowerFormTier::MobilePhone, true) => (2, 4),
            (PowerFormTier::MobilePhone, false) => (4, 8),
            (PowerFormTier::LargeBattery, true) => (4, 8),
            (PowerFormTier::LargeBattery, false) => (8, 16),
            (PowerFormTier::MainsServer, _) => (10, 30),
        };

        if idle_ticks < l2_ticks {
            Some(POLL_BACKOFF_L1_NS)
        } else if idle_ticks < park_ticks {
            Some(POLL_BACKOFF_L2_NS)
        } else {
            None
        }
    }

    /// 转为 `wait_many` 相对等待时长：`None` 映射 `u64::MAX`（零周期唤醒）。
    pub const fn wait_timeout_ns(
        &self,
        screen_off: bool,
        active_load: bool,
        low_batt: bool,
        idle_ticks: u32,
    ) -> u64 {
        match self.next_poll_interval_ns(screen_off, active_load, low_batt, idle_ticks) {
            Some(ns) => ns,
            None => u64::MAX,
        }
    }
}

/// 策略参数（**全部推断标注**——初值 + 真机/KC 循环定标窗，ADR #68 ⑥
/// 「初值+策略表项可调+遥测导出」口径）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyParams {
    /// 低电帽阈值：`capacity_pct ≤ 此值` → 低电频率帽生效。
    /// 推断标注：15 = Android 低电警告档（PowerManager）同档位初值。
    pub lowbatt_cap_pct: u8,
    /// 低电频率帽（kHz）。推断标注：fmax 之半初值（保关机储备 + 摊薄
    /// 峰值功耗）；**0 = 禁用该源**（帽面 `Some(0)` 拒 = 拒面一致）。
    pub lowbatt_cap_khz: u32,
    /// 深亏电预充阈值：`capacity_pct ≤ 此值` → 低电票生效（锂电深亏
    /// 预充限流）。推断标注：10% 初值。
    pub precharge_pct: u8,
    /// 深亏电预充票面（mA，F1 终裁单位）。推断标注：2400 初值 = 0.5C
    /// 预充惯例（设计容量 sim 基准 4800 mAh 的 C 率换算——原 50% 快照值
    /// 的 mA 终裁形；真机设计容量定标随策略表可调窗，ADR #68 ⑥）。
    pub precharge_limit_ma: u32,
    /// 频率域顶（kHz）。推断标注：QEMU 期虚拟基准 1GHz（virt 无 DVFS
    /// 真表——真机 EM/OPP 随 CP-09/CP-18 落）。
    pub fmax_khz: u32,
    /// 域容量（0..=1024 尺度，schedutil 分母）。推断标注：1024 满格
    /// （无大小核拓扑的 QEMU 期口径）。
    pub capacity: u32,
}

impl PolicyParams {
    /// QEMU/sim 期默认参数（各值推断标注见字段注）。
    pub const fn default_sim() -> Self {
        PolicyParams {
            lowbatt_cap_pct: 15,
            lowbatt_cap_khz: 500_000,
            precharge_pct: 10,
            precharge_limit_ma: 2_400,
            fmax_khz: 1_000_000,
            capacity: util::UTIL_FULL,
        }
    }
}

/// 会话裁决：帽前请求与帽后频率（eff = min(req, 生效帽)；无帽 = req）。
/// 常驻循环使用同一聚合帽限制带裕度的 [`PowerCore::freq_plan`]，不直接写 req。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FreqVerdict {
    pub req_khz: u32,
    pub eff_khz: u32,
}

/// 统一裁决快照（帽 + 票 + 频率——每帧应用后/每 util 窗后的全量态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    pub cap: Option<CapDecision>,
    pub chg: ChgDecision,
    pub freq: FreqVerdict,
}

/// 会话帧级事件（bin 壳循环的驱动事件——ACK 回写 + 裁决快照一次交付）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreEvent {
    /// 帧未收齐（通道静默——常驻循环里即继续收）。
    Idle,
    /// 帧应用：策略面已更新，携带新裁决（ACK = `ST_OK`）。
    Applied { dev: u8, seq: u16, verdict: Verdict },
    /// 帧拒（BAD/STALE——策略面零改动；ACK 照发诊断）。
    Rejected { dev: u8, seq: u16, st: u8 },
}

/// berry-power 裁决机：四件纯面的组装（策略应用 + 裁决读出）。
#[derive(Debug, Clone)]
pub struct PowerCore {
    /// 策略参数（推断标注——PolicyParams 字段注）。
    pub policy: PolicyParams,
    /// 面①：频率帽聚合点（唯一书写面）。
    pub caps: FreqCapAgg,
    /// 面②：充电限流票仲裁（chargerd 契约位）。
    pub votes: ChgArbiter,
    /// 面③：util EWMA 消费位（per-CPU）。
    pub util: UtilTrack,
    // 只有受权且完整验过的样本才能安装；错误保留前次计划但不续租。
    pm_sample: Option<berry_emface::pm::Sample>,
    // None = 尚未协商。已接受 BPM2 后不因失败偷偷改用无停顿率的旧版本。
    pm_v2: Option<bool>,
    /// 面④：pwproto 帧会话机。
    pub sess: PwSession,
    // ---- 遥测摘要（决策不消费的温度/尾能只进遥测——不进契约，ADR #66 ④ 同向纪律）----
    /// 最近电池快照（低电策略已折叠进 caps/votes，原值留遥测）。
    pub last_batt: Option<BatterySnapshot>,
    /// 最近热档提示（遥测 only——热帽/JEITA 归 berry-thermal，窗注释见
    /// `apply_snapshot`）。
    pub thermal_level: Option<u8>,
    /// 最近 modem 尾能窗（遥测 only——PM-05 尾能面，消费随维护窗刀）。
    pub modem_tail_ms: Option<u32>,
    /// 连续掉帧数（Jank 闭环输入——仅新鲜私有显示反馈有效，见 [`plan`]
    /// 模块留窗注）。
    pub jank_misses: u32,
    /// 可调度核峰值访存停顿率（Q10）；旧报文无停顿率，使用零加速。
    pub mem_stall_q10: u32,
    /// Jank 基线 uclamp 下限（无掉帧时的落点；0 = 无提频）。
    pub jank_base_uclamp: u32,
}

impl PowerCore {
    /// 新建（给定策略；全源无帽/无票/EWMA 0）。
    pub fn new(policy: PolicyParams) -> Self {
        PowerCore {
            policy,
            caps: FreqCapAgg::new(),
            votes: ChgArbiter::new(),
            util: UtilTrack::new(),
            pm_sample: None,
            pm_v2: None,
            sess: PwSession::new(),
            last_batt: None,
            thermal_level: None,
            modem_tail_ms: None,
            jank_misses: 0,
            mem_stall_q10: 0,
            jank_base_uclamp: 0,
        }
    }

    /// sim 通道字节输入口（面④入口 + 策略应用 + 裁决快照一次走完）。
    /// 运行期设备帧尚未接入，见 main.rs 窗 1。
    pub fn push_byte(&mut self, b: u8) -> CoreEvent {
        match self.sess.push(b) {
            SessEvent::NeedMore => CoreEvent::Idle,
            SessEvent::Applied { dev, seq, snap } => {
                self.apply_snapshot(&snap);
                CoreEvent::Applied { dev, seq, verdict: self.decide() }
            }
            SessEvent::Rejected { dev, seq, st } => CoreEvent::Rejected { dev, seq, st },
        }
    }

    /// util 原始窗账输入口；常驻 0x40 读面走 [`Self::ingest_util_snapshot_direct`]。
    /// 拒面同 [`UtilTrack::ingest_window`]（cpu 越界/elapsed=0 → None）。
    pub fn ingest_util_window(&mut self, cpu: usize, accum: u64, elapsed: u64) -> Option<u32> {
        self.util.ingest_window(cpu, accum, elapsed)
    }

    /// v3 四动作 hint 读出（①placement/②frequency/③weight/④EPP 一次
    /// 读全——纯读、零副作用）：`thermal_level` = sim 热帧遥测折叠
    /// （`apply_snapshot` 落位；None = 尚无热帧 → ④ 无意见），util/policy
    /// 参数同 [`Self::decide`] 消费面。bin 壳据此组 `policy_bind` 表条目
    /// （①③④字段）与 PM 域频率裁决（②——`hint` 模块注入形态定谳）。
    pub fn action_hints(&self) -> hint::ActionHints {
        hint::action_hints(
            &self.util,
            self.thermal_level,
            self.policy.fmax_khz,
            self.policy.capacity,
        )
    }

    /// 裸 util 样本输入口（单核直投面——快照载荷的逐核分解形态；
    /// 拒面同 [`UtilTrack::ingest_sample`]）。
    pub fn ingest_util_sample(&mut self, cpu: usize, util: u32) -> Option<u32> {
        self.util.ingest_sample(cpu, util)
    }

    /// 全核 util 快照输入口（面③通道载荷面——CP-08 首环已裁：快照
    /// syscall `sched_util_snapshot` 0x40 pull 读，拒面全或无同
    /// [`UtilTrack::ingest_snapshot`]）。
    pub fn ingest_util_snapshot(&mut self, util: &[u32]) -> Option<()> {
        self.util.ingest_snapshot(util)?;
        self.pm_sample = None;
        Some(())
    }

    /// 全核 util 直通快照输入口（修复 G-06 二次 EWMA 滞后——直接摄入内核
    /// 已平滑的 per-CPU EWMA，不再二次折叠；同
    /// [`UtilTrack::ingest_snapshot_direct`]）。
    pub fn ingest_util_snapshot_direct(&mut self, snap: &[u32]) {
        self.util.ingest_snapshot_direct(snap);
        self.pm_sample = None;
        self.mem_stall_q10 = 0;
    }

    /// 每次正常采样只有一次 SVC。旧内核只探测一次；临时错误和缺权不降级。
    pub fn poll_util_v2(
        &mut self, auth: berry_sys::Handle,
        mut v2: impl FnMut(berry_sys::Handle, &mut [u8]) -> berry_sys::Status,
        v1: impl FnMut(berry_sys::Handle, &mut [u8]) -> berry_sys::Status,
        legacy: impl FnMut(&mut [u32]) -> i32,
    ) -> bool {
        if auth == 0 && self.pm_v2 == Some(true) { return false; }
        if auth != 0 && self.pm_v2 != Some(false) {
            let mut raw = [0; berry_emface::pm::SAMPLE_V2_BYTES];
            match v2(auth, &mut raw) {
                0 => {
                    let Some(v) = berry_emface::pm::SampleV2::decode(&raw) else { return false };
                    self.util.ingest_snapshot_direct(&v.base.duty);
                    self.pm_sample = Some(v.base);
                    self.mem_stall_q10 = v.stall_q10;
                    self.pm_v2 = Some(true);
                    return true;
                }
                berry_sys::BERRY_ERR_NOT_SUPPORTED if self.pm_v2.is_none() => self.pm_v2 = Some(false),
                _ => return false,
            }
        }
        self.poll_util(auth, v1, legacy)
    }

    /// 每次采样一次系统调用。旧内核明确返回不支持才退回 0x40；换核中的
    /// EAGAIN、坏报文或缺权不得悄悄退为另一套单簇策略。无自描述时只取公开负载。
    pub fn poll_util(
        &mut self,
        auth: berry_sys::Handle,
        mut domains: impl FnMut(berry_sys::Handle, &mut [u8]) -> berry_sys::Status,
        mut legacy: impl FnMut(&mut [u32]) -> i32,
    ) -> bool {
        if auth != 0 {
            let mut bytes = [0u8; berry_emface::pm::SAMPLE_BYTES];
            match domains(auth, &mut bytes) {
                0 => {
                    let Some(snapshot) = berry_emface::pm::Sample::decode(&bytes) else { return false };
                    self.util.ingest_snapshot_direct(&snapshot.duty);
                    self.pm_sample = Some(snapshot);
                    self.mem_stall_q10 = 0;
                    return true;
                }
                berry_sys::BERRY_ERR_NOT_SUPPORTED if self.pm_sample.is_none() => {}
                _ => return false,
            }
        }
        let mut snap = [0u32; util::UTIL_NR_CPU];
        if legacy(&mut snap) != util::UTIL_NR_CPU as i32 || snap.iter().any(|&u| u > 1024) {
            return false;
        }
        self.ingest_util_snapshot_direct(&snap);
        true
    }

    /// per-CPU util 现态快照（`UTIL_NR_CPU` 定长——频点计划输入口；
    /// 读面宽容越界核 0，见 [`UtilTrack::est`]）。
    pub fn util_snapshot(&self) -> [u32; util::UTIL_NR_CPU] {
        let mut s = [0u32; util::UTIL_NR_CPU];
        for (cpu, slot) in s.iter_mut().enumerate() {
            *slot = self.util.est(cpu);
        }
        s
    }

    /// 新内核按实际在线 EM 域规划，只有旧协议才取兼容的单频域输入。
    /// DSU 缺设备参数时仍沿用 QEMU 口径，仅作遥测，不写设备。
    pub fn freq_plan(&self) -> plan::FreqPlan {
        let cap_khz = self.caps.aggregate().map(|c| c.cap_khz);
        if let Some(sample) = &self.pm_sample {
            // 仅 poll_util 成功解码后可写入；失败不会更换拓扑和负载。
            if let Some(result) = plan::plan_sample(sample, cap_khz, plan::DsuParams::QEMU_VIRT,
                    self.mem_stall_q10, self.jank_misses, self.jank_base_uclamp) {
                return result;
            }
        }
        let topo = plan::single_domain_topology(self.policy.capacity, self.policy.fmax_khz);
        plan::plan_freqs(
            &self.util_snapshot(),
            &topo,
            cap_khz,
            plan::DsuParams::QEMU_VIRT,
            self.mem_stall_q10,
            self.jank_misses,
            self.jank_base_uclamp,
        )
    }

    /// 统一裁决读出（帽/票/频率——纯读、零副作用、幂等）。
    ///
    /// 频率侧：域内最大 EWMA（v1 单频域保守侧——util 模块注）→ schedutil
    /// 请求 → 生效帽 min。`capacity == 0`（EM 未注册形态）→ 请求 0 =
    /// 无据不求频（保守静默——真机 EM 随 CP-09）。
    pub fn decide(&self) -> Verdict {
        let cap = self.caps.aggregate();
        let chg = self.votes.arbitrate();
        let req =
            schedutil_freq_khz(self.util.max_est(), self.policy.fmax_khz, self.policy.capacity)
                .unwrap_or(0);
        let eff = match cap {
            Some(c) => req.min(c.cap_khz),
            None => req,
        };
        Verdict { cap, chg, freq: FreqVerdict { req_khz: req, eff_khz: eff } }
    }

    /// 快照策略应用：battery → 低电帽/低电票（电源域自有策略）；thermal/
    /// modem → 遥测 only。
    ///
    /// **窗注释（热策略边界，ADR #66）**：sim 热快照不旁路出热帽/JEITA
    /// 票——真实环境 berry-thermal 订阅热驱动自报面出票、经聚合点/票席
    /// 投递（「sim-thermal = 普通热驱动走同一自报接口，脚本注入不旁路」
    /// #66 ⑥；本服务不养第二套热表）。modem 尾能消费（维护窗判定用
    /// SLEPT 连续钟，ADR #67 ②）挂维护窗刀。
    fn apply_snapshot(&mut self, snap: &Snapshot) {
        match snap {
            Snapshot::Battery(b) => {
                self.last_batt = Some(*b);
                let lowbatt = b.capacity_pct <= self.policy.lowbatt_cap_pct;
                // 源席/票面常量构造性合法（set/vote 拒面零触发——lowbatt
                // _cap_khz = 0 形态 = 显式禁用该源，字段注口径）。
                let _ = self.caps.set(
                    CAP_SRC_LOWBATT,
                    if lowbatt { Some(self.policy.lowbatt_cap_khz) } else { None },
                );
                if b.capacity_pct <= self.policy.precharge_pct {
                    let _ = self.votes.vote(
                        CHG_SLOT_LOWBATT,
                        self.policy.precharge_limit_ma,
                        CHG_REASON_LOWBATT,
                    );
                } else {
                    let _ = self.votes.withdraw(CHG_SLOT_LOWBATT);
                }
            }
            Snapshot::Thermal(t) => {
                self.thermal_level = Some(t.level_hint);
            }
            Snapshot::Modem(m) => {
                self.modem_tail_ms = Some(m.tail_ms);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_pwproto::{
        encode_battery, encode_modem, encode_thermal, BatterySnapshot, ModemSnapshot, ThermalSensor,
        ThermalSnapshot, ThermalTrip, THERMAL_SENSORS_MAX, THERMAL_TRIPS_MAX, DEV_BATTERY,
        DEV_MODEM, DEV_THERMAL, ST_BAD, ST_OK, ST_STALE,
    };

    fn battery(pct: u8) -> BatterySnapshot {
        BatterySnapshot {
            present: 1,
            ac_online: 1,
            status: 2,
            health: 3,
            capacity_pct: pct,
            voltage_mv: 3990,
            temp_mc: 28_500,
            current_now_ua: 412_000,
            current_avg_ua: 395_000,
            charge_full_uah: 4_800_000,
            charge_counter_uah: 3_696_000,
            cycle_count: 143,
            timestamp_ns: 42,
            measured: 1,
        }
    }

    fn thermal(level: u8) -> ThermalSnapshot {
        let sen = ThermalSensor {
            kind: berry_pwproto::THERMAL_KIND_REAL,
            temp_mc: 31_200,
            trip_count: 0,
            trips: [ThermalTrip { level: 0, threshold_mc: 0, clr_mc: 0 }; THERMAL_TRIPS_MAX],
        };
        ThermalSnapshot { sensor_count: 1, sensors: [sen; THERMAL_SENSORS_MAX], level_hint: level }
    }

    fn modem() -> ModemSnapshot {
        ModemSnapshot { rrc_state: 5, tail_ms: 8_000, signal_tier: 2, in_maint_window: 0 }
    }

    /// 喂一帧（编码器产线——会话/策略/裁决全链）。
    fn feed_frame(core: &mut PowerCore, bytes: &[u8]) -> Vec<CoreEvent> {
        let mut evs = Vec::new();
        for &b in bytes {
            let ev = core.push_byte(b);
            if !matches!(ev, CoreEvent::Idle) {
                evs.push(ev);
            }
        }
        evs
    }

    /// 低电策略主链：健康电池（77%）→ 无低电帽/无票；深亏电（8%）→
    /// 低电帽 500kHz 生效 + 低电票 2400mA 生效（< 低电帽阈值 15 与预充阈值
    /// 10 双触发）；回升（40%）→ 帽/票双撤。
    #[test]
    fn battery_policy_lifecycle() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        let mut buf = [0u8; 128];

        let n = encode_battery(&mut buf, 1, &battery(77), 0).unwrap();
        let evs = feed_frame(&mut core, &buf[..n]);
        match &evs[0] {
            CoreEvent::Applied { dev, verdict, .. } => {
                assert_eq!(*dev, DEV_BATTERY);
                assert_eq!(verdict.cap, None, "健康电池无低电帽");
                assert_eq!(verdict.chg.reason, CHG_REASON_NONE, "无票不限");
            }
            e => panic!("{e:?}"),
        }

        let n = encode_battery(&mut buf, 2, &battery(8), 0).unwrap();
        let evs = feed_frame(&mut core, &buf[..n]);
        match &evs[0] {
            CoreEvent::Applied { verdict, .. } => {
                assert_eq!(
                    verdict.cap,
                    Some(CapDecision { cap_khz: 500_000, src: CAP_SRC_LOWBATT })
                );
                assert_eq!(
                    verdict.chg,
                    ChgDecision { limit_ma: 2_400, reason: CHG_REASON_LOWBATT }
                );
            }
            e => panic!("{e:?}"),
        }
        assert_eq!(core.last_batt.unwrap().capacity_pct, 8);

        let n = encode_battery(&mut buf, 3, &battery(40), 0).unwrap();
        let evs = feed_frame(&mut core, &buf[..n]);
        match &evs[0] {
            CoreEvent::Applied { verdict, .. } => {
                assert_eq!(verdict.cap, None, "回升撤帽");
                assert_eq!(verdict.chg.reason, CHG_REASON_NONE, "回升撤票");
            }
            e => panic!("{e:?}"),
        }
    }

    /// 边界档：恰在阈值上（15%）触发低电帽（≤ 语义）；16% 不触发；恰在
    /// 预充阈值（10%）双触发。
    #[test]
    fn battery_policy_threshold_edges() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        let mut buf = [0u8; 128];
        let mut seq = 0u16;

        for (pct, want_cap, want_vote) in
            [(16u8, false, false), (15, true, false), (11, true, false), (10, true, true)]
        {
            seq += 1;
            let n = encode_battery(&mut buf, seq, &battery(pct), 0).unwrap();
            let evs = feed_frame(&mut core, &buf[..n]);
            match &evs[0] {
                CoreEvent::Applied { verdict, .. } => {
                    assert_eq!(verdict.cap.is_some(), want_cap, "pct={pct} 帽");
                    let voted = verdict.chg.reason == CHG_REASON_LOWBATT;
                    assert_eq!(voted, want_vote, "pct={pct} 票");
                }
                e => panic!("{e:?}"),
            }
        }
    }

    /// 帽-频率联合：thermal 帽（模拟 berry-thermal 经聚合点投递——测试直
    /// set 源席）压过 schedutil 请求 → eff = min；帽撤 → eff 回 req。
    #[test]
    fn cap_clamps_schedutil_request() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        // 铺 util：满忙样本 → EWMA 128（1024>>3）→ req = 128×1e6/1024 = 125000。
        core.ingest_util_sample(0, 1024).unwrap();
        let v = core.decide();
        assert_eq!(v.freq.req_khz, 125_000);
        assert_eq!(v.freq.eff_khz, 125_000, "无帽 = req");
        // 热帽 100kHz 更严 → eff = 100kHz（帽聚合点压过 governor 请求）。
        core.caps.set(CAP_SRC_THERMAL, Some(100_000)).unwrap();
        assert_eq!(core.decide().freq.eff_khz, 100_000);
        assert_eq!(core.decide().cap.unwrap().src, CAP_SRC_THERMAL);
        // 调度 hint 帽 60kHz 更严 → min 生效源换席。
        core.caps.set(CAP_SRC_SCHEDHINT, Some(60_000)).unwrap();
        let v = core.decide();
        assert_eq!((v.freq.eff_khz, v.cap.unwrap().src), (60_000, CAP_SRC_SCHEDHINT));
        // 双撤 → eff 回 req。
        core.caps.set(CAP_SRC_THERMAL, None).unwrap();
        core.caps.set(CAP_SRC_SCHEDHINT, None).unwrap();
        assert_eq!(core.decide().freq.eff_khz, 125_000);
    }

    /// EM 缺席形态：capacity=0 → 频率请求 0（无据不求频——保守静默）；
    /// 帽/票裁决不受影响。
    #[test]
    fn em_absent_zero_request() {
        let mut p = PolicyParams::default_sim();
        p.capacity = 0;
        let mut core = PowerCore::new(p);
        core.ingest_util_sample(0, 1024).unwrap();
        let v = core.decide();
        assert_eq!(v.freq, FreqVerdict { req_khz: 0, eff_khz: 0 });
        assert_eq!(v.chg.limit_ma, CHG_LIMIT_UNLIMITED_MA);
    }

    /// 会话拒帧不触策略：STALE 重放帧（同 seq battery）与 BAD 帧后，低电
    /// 帽/票保持旧值（坏输入拒面在组装层的钉板）。
    #[test]
    fn rejected_frames_leave_policy_untouched() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        let mut buf = [0u8; 128];
        let n = encode_battery(&mut buf, 5, &battery(8), 0).unwrap();
        feed_frame(&mut core, &buf[..n]);
        assert_eq!(core.decide().chg.reason, CHG_REASON_LOWBATT);
        // STALE 重放（seq=5 不推进）。
        let evs = feed_frame(&mut core, &buf[..n]);
        assert_eq!(evs, vec![CoreEvent::Rejected { dev: DEV_BATTERY, seq: 5, st: ST_STALE }]);
        assert_eq!(core.decide().chg.reason, CHG_REASON_LOWBATT, "拒帧零策略改动");
        // 手写 BAD 帧（capacity=101）。
        let mut bad = [0u8; 64];
        bad[..4].copy_from_slice(&berry_pwproto::MAGIC.to_le_bytes());
        bad[4] = DEV_BATTERY;
        bad[5] = berry_pwproto::VER;
        bad[6..8].copy_from_slice(&6u16.to_le_bytes());
        bad[berry_pwproto::HEADER_LEN] = 1;
        bad[berry_pwproto::HEADER_LEN + 4] = 101;
        let total = berry_pwproto::HEADER_LEN + berry_pwproto::BATTERY_PAYLOAD_LEN + 4;
        let evs = feed_frame(&mut core, &bad[..total]);
        assert_eq!(evs, vec![CoreEvent::Rejected { dev: DEV_BATTERY, seq: 6, st: ST_BAD }]);
        assert_eq!(core.last_batt.unwrap().capacity_pct, 8, "BAD 不入遥测");
        assert_eq!(core.decide().cap.unwrap().cap_khz, 500_000);
    }

    /// thermal/modem 帧只进遥测（不出热帽/不出 JEITA 票——ADR #66 边界的
    /// 组装层钉板：sim 快照不旁路出票）。
    #[test]
    fn thermal_modem_telemetry_only() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        let mut buf = [0u8; 128];
        let n = encode_thermal(&mut buf, 1, &thermal(3), 1).unwrap();
        let evs = feed_frame(&mut core, &buf[..n]);
        assert!(matches!(evs[0], CoreEvent::Applied { dev: DEV_THERMAL, .. }));
        let n = encode_modem(&mut buf, 1, &modem(), 0).unwrap();
        let evs = feed_frame(&mut core, &buf[..n]);
        assert!(matches!(evs[0], CoreEvent::Applied { dev: DEV_MODEM, .. }));
        assert_eq!(core.thermal_level, Some(3));
        assert_eq!(core.modem_tail_ms, Some(8_000));
        let v = core.decide();
        assert_eq!(v.cap, None, "热档不旁路出帽");
        assert_eq!(v.chg.reason, CHG_REASON_NONE, "热档不旁路出 JEITA 票");
    }

    /// util 输入口 + ACK 面联合小钉：ST_OK 事件经 session 面 ack_of 可回
    /// （CoreEvent → SessEvent 语义一致——Applied ⇒ OK、Rejected ⇒ 坏码）。
    #[test]
    fn core_events_map_to_ack_states() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        let mut buf = [0u8; 128];
        let n = encode_battery(&mut buf, 9, &battery(50), 0).unwrap();
        let evs = feed_frame(&mut core, &buf[..n]);
        let mut ack = [0u8; 9];
        match evs[0] {
            CoreEvent::Applied { dev, seq, .. } => {
                let m = PwSession::ack_of(
                    &mut ack,
                    &SessEvent::Applied { dev, seq, snap: Snapshot::Battery(battery(50)) },
                )
                .unwrap();
                assert_eq!(m, 9);
                assert_eq!(berry_pwproto::decode_ack(&ack), Some((dev, seq, ST_OK)));
            }
            ref e => panic!("{e:?}"),
        }
    }

    /// 组装层 util 拒面透传：cpu 越界/elapsed=0 → None 且裁决不受污染。
    #[test]
    fn core_util_rejects_passthrough() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        assert_eq!(core.ingest_util_window(99, 1, 1), None);
        assert_eq!(core.ingest_util_window(0, 1, 0), None);
        assert_eq!(core.ingest_util_sample(0, 1025), None);
        assert_eq!(core.decide().freq.req_khz, 0);
    }

    /// 组装层 Wave 3+4 联动：直通快照消除二阶滞后、1.25x 裕度、DSU 策略与 Jank 提频导出可用。
    #[test]
    fn core_direct_snapshot_and_v2_policy_exports() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        // 内核已平滑好的 50% 负载快照 → 一拍直接落 500MHz（不再滞后在 62.5MHz）。
        core.ingest_util_snapshot_direct(&[512, 128]);
        assert_eq!(core.decide().freq.req_khz, 500_000);
        assert_eq!(core.util.placement_hint(), 2);

        // 1.25x headroom 与 DSU/Jank 导出面在根 crate 可直接消费。
        let f_hr = schedutil_freq_khz_headroom(
            core.util.max_est(),
            core.policy.capacity,
            core.policy.fmax_khz,
            200_000,
        );
        assert_eq!(f_hr, 625_000);
        assert_eq!(dsu_target_freq_khz(2_000_000, 100, 400_000, 1_800_000), 1_000_000);
        assert_eq!(dsu_target_freq_khz(2_000_000, 1024, 400_000, 1_800_000), 1_800_000);
        assert_eq!(jank_boost_uclamp(1, 256), 384);
        assert_eq!(jank_boost_uclamp(0, 256), 256);
    }

    /// 物理域顺序不同于性能档，且两域同为 Big 时，验真实读入路径与失采状态。
    #[test]
    fn governor_uses_present_domains_and_never_reinterprets_a_failed_sample() {
        use berry_emface::pm::{Domain, Sample};
        let mut core = PowerCore::new(PolicyParams::default_sim());
        // 旧服务只在已知不支持时使用原快照。
        assert!(core.poll_util(123, |_, _| berry_sys::BERRY_ERR_NOT_SUPPORTED, |u| {
            u[0] = 1024; u.len() as i32
        }));
        assert_eq!(core.freq_plan().clusters_khz, [0, 0, 0, 1_000_000]);
        let mut s = Sample { online: 0x8000_0041, ..Sample::default() };
        let big = Domain { tier: 2, mask: 1, min_khz: 250_000, max_khz: 1_000_000, capacity: 850 };
        s.domains[0] = big;
        s.domains[1] = Domain { tier: 0, mask: 1 << 6, capacity: 320, min_khz: 125_000, ..big };
        s.domains[3] = Domain { mask: 1 << 31, max_khz: 2_000_000, ..big };
        s.duty[0] = 1024;
        s.duty[6] = 512;
        s.duty[31] = 640;
        let install = |core: &mut PowerCore, s: &Sample| core.poll_util(123, |h, raw| {
            assert_eq!(h, 123);
            raw.copy_from_slice(&s.encode().unwrap()); 0
        }, |_| panic!("direct sample must not issue a second syscall"));
        assert!(install(&mut core, &s));
        let accepted = core.freq_plan();
        assert_eq!(accepted.clusters_khz, [625_000, 0, 1_562_500, 0]);
        for status in [-11, berry_sys::BERRY_ERR_NOT_SUPPORTED, berry_sys::BERRY_ERR_ACCESS_DENIED, 0] {
            assert!(!core.poll_util(123, |_, _| status, |_| panic!("no downgrade on error")));
            assert_eq!(core.freq_plan(), accepted);
        }
        s.domains[3] = Domain::default();
        s.duty[31] = 0;
        s.online &= !(1 << 31);
        assert!(install(&mut core, &s));
        assert_eq!(core.freq_plan().clusters_khz, [625_000, 0, 1_000_000, 0]);
        assert_eq!(core.util.est(31), 0);
    }

    #[test]
    fn pm_stall_reaches_governor_without_protocol_downgrade_or_stale_boost() {
        use berry_emface::pm::{Sample, SampleV2, Domain};
        let mut base = Sample { online: 1 << 31, ..Sample::default() };
        base.domains[0] = Domain { tier: 2, mask: base.online, min_khz: 250_000, max_khz: 1_000_000, capacity: 850 };
        base.duty[31] = 800;
        let mut pm = PowerCore::new(PolicyParams::default_sim());
        let read = |p: &mut PowerCore, stall_q10| p.poll_util_v2(12, |_, raw| {
            raw.copy_from_slice(&SampleV2 { base, stall_q10 }.encode().unwrap()); 0
        }, |_, _| panic!("unexpected v1"), |_| panic!("unexpected legacy"));
        assert!(read(&mut pm, 0));
        let baseline = pm.freq_plan();
        assert!(read(&mut pm, 1024));
        let high = pm.freq_plan();
        assert!(high.dsu_khz > baseline.dsu_khz);
        assert_eq!(high.clusters_khz, baseline.clusters_khz);
        for status in [0, -11, berry_sys::BERRY_ERR_ACCESS_DENIED, berry_sys::BERRY_ERR_NOT_SUPPORTED] {
            assert!(!pm.poll_util_v2(12, |_, _| status, |_, _| panic!(), |_| panic!()));
            assert_eq!(pm.freq_plan(), high);
        }
        assert!(read(&mut pm, 0));
        assert_eq!(pm.freq_plan(), baseline);
        let mut old = PowerCore::new(PolicyParams::default_sim());
        let mut probes = 0;
        for _ in 0..2 {
            assert!(old.poll_util_v2(12, |_, _| { probes += 1; berry_sys::BERRY_ERR_NOT_SUPPORTED },
                |_, raw| { raw.copy_from_slice(&base.encode().unwrap()); 0 }, |_| panic!()));
        }
        assert_eq!(probes, 1);
        assert_eq!(old.freq_plan(), baseline);
    }

    #[test]
    fn core_freq_plan_single_domain() {
        let mut core = PowerCore::new(PolicyParams::default_sim());
        // 直通快照 [512, 128]：单域 max = 512 → 625 MHz（1.25x headroom）。
        core.ingest_util_snapshot_direct(&[512, 128]);
        let p = core.freq_plan();
        assert_eq!(p.clusters_khz, [0, 0, 0, 625_000], "单频域：仅 Prime，余缺席");
        assert_eq!(p.dsu_khz, 312_500, "DSU 半频跟随（625000/2）");
        assert_eq!(p.jank_uclamp, 0, "无掉帧无提频");
        // 低电帽 500 MHz 压顶，DSU 跟随钳后。
        core.caps.set(CAP_SRC_LOWBATT, Some(500_000)).unwrap();
        let p = core.freq_plan();
        assert_eq!(p.clusters_khz[berry_emface::ClusterTier::Prime as usize], 500_000);
        assert_eq!(p.dsu_khz, 250_000, "500k/2=250k = dsu_min");
        // Jank 输入口：连续 2 掉帧 + 基线 200 → 456（与 util 面同律）。
        core.jank_misses = 2;
        core.jank_base_uclamp = 200;
        assert_eq!(core.freq_plan().jank_uclamp, 456);
    }

    // ---- B1 自适应轮询策略纯状态机单测 ----

    /// 电池设备（MicroWatch / MobilePhone / LargeBattery）熄屏恒返 None（零周期唤醒）。
    #[test]
    fn adaptive_poll_screen_off_zero_wake_on_battery() {
        for tier in [
            PowerFormTier::MicroWatch,
            PowerFormTier::MobilePhone,
            PowerFormTier::LargeBattery,
        ] {
            let p = AdaptivePollPolicy::new(tier);
            for active in [false, true] {
                for low_batt in [false, true] {
                    for ticks in [0u32, 1, 5, 100, u32::MAX] {
                        assert_eq!(
                            p.next_poll_interval_ns(true, active, low_batt, ticks),
                            None,
                            "{tier:?} screen_off 必须零周期唤醒"
                        );
                        assert_eq!(p.wait_timeout_ns(true, active, low_batt, ticks), u64::MAX);
                    }
                }
            }
        }
    }

    /// 亮屏活跃态（非低电）全形态档均为 50 ms。
    #[test]
    fn adaptive_poll_active_load_is_50ms() {
        for tier in [
            PowerFormTier::MainsServer,
            PowerFormTier::MicroWatch,
            PowerFormTier::MobilePhone,
            PowerFormTier::LargeBattery,
        ] {
            let p = AdaptivePollPolicy::new(tier);
            for ticks in [0u32, 3, 20] {
                assert_eq!(
                    p.next_poll_interval_ns(false, true, false, ticks),
                    Some(POLL_ACTIVE_NS),
                    "{tier:?} 亮屏活跃应为 50ms"
                );
            }
        }
    }

    /// 亮屏静置逐级退避 200 ms → 1000 ms → None，且 MicroWatch 退避最快。
    #[test]
    fn adaptive_poll_idle_backoff_ladder_and_watch_fastest() {
        let watch = AdaptivePollPolicy::new(PowerFormTier::MicroWatch);
        let phone = AdaptivePollPolicy::new(PowerFormTier::MobilePhone);
        let large = AdaptivePollPolicy::new(PowerFormTier::LargeBattery);

        // MicroWatch：0..2 → 200ms，2..4 → 1000ms，4+ → None。
        assert_eq!(watch.next_poll_interval_ns(false, false, false, 0), Some(POLL_BACKOFF_L1_NS));
        assert_eq!(watch.next_poll_interval_ns(false, false, false, 1), Some(POLL_BACKOFF_L1_NS));
        assert_eq!(watch.next_poll_interval_ns(false, false, false, 2), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(watch.next_poll_interval_ns(false, false, false, 3), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(watch.next_poll_interval_ns(false, false, false, 4), None);

        // MobilePhone：0..4 → 200ms，4..8 → 1000ms，8+ → None。
        assert_eq!(phone.next_poll_interval_ns(false, false, false, 3), Some(POLL_BACKOFF_L1_NS));
        assert_eq!(phone.next_poll_interval_ns(false, false, false, 4), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(phone.next_poll_interval_ns(false, false, false, 7), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(phone.next_poll_interval_ns(false, false, false, 8), None);

        // LargeBattery：0..8 → 200ms，8..16 → 1000ms，16+ → None。
        assert_eq!(large.next_poll_interval_ns(false, false, false, 7), Some(POLL_BACKOFF_L1_NS));
        assert_eq!(large.next_poll_interval_ns(false, false, false, 8), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(large.next_poll_interval_ns(false, false, false, 15), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(large.next_poll_interval_ns(false, false, false, 16), None);

        // 同 tick 下 MicroWatch 率先进入 1000ms 与 None。
        assert_eq!(watch.next_poll_interval_ns(false, false, false, 2), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(phone.next_poll_interval_ns(false, false, false, 2), Some(POLL_BACKOFF_L1_NS));
        assert_eq!(watch.next_poll_interval_ns(false, false, false, 4), None);
        assert!(phone.next_poll_interval_ns(false, false, false, 4).is_some());
    }

    /// 低电态加速电池设备退避（MicroWatch 活跃态同步收紧至 200 ms），MainsServer 不受低电标志影响。
    #[test]
    fn adaptive_poll_low_batt_accelerates_battery_backoff() {
        let watch = AdaptivePollPolicy::new(PowerFormTier::MicroWatch);
        assert_eq!(watch.next_poll_interval_ns(false, true, true, 0), Some(POLL_BACKOFF_L1_NS));
        assert_eq!(watch.next_poll_interval_ns(false, false, true, 0), Some(POLL_BACKOFF_L1_NS));
        assert_eq!(watch.next_poll_interval_ns(false, false, true, 1), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(watch.next_poll_interval_ns(false, false, true, 2), None);

        let phone = AdaptivePollPolicy::new(PowerFormTier::MobilePhone);
        assert_eq!(phone.next_poll_interval_ns(false, false, true, 2), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(phone.next_poll_interval_ns(false, false, true, 4), None);

        let large = AdaptivePollPolicy::new(PowerFormTier::LargeBattery);
        assert_eq!(large.next_poll_interval_ns(false, false, true, 4), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(large.next_poll_interval_ns(false, false, true, 8), None);

        let srv = AdaptivePollPolicy::new(PowerFormTier::MainsServer);
        assert_eq!(srv.next_poll_interval_ns(false, true, true, 0), Some(POLL_ACTIVE_NS));
        assert_eq!(
            srv.next_poll_interval_ns(false, false, true, 5),
            srv.next_poll_interval_ns(false, false, false, 5)
        );
    }

    /// MainsServer 无头服务器形态：screen_off == true 下有负载仍维持 50 ms，空载逐级退避至 None。
    #[test]
    fn adaptive_poll_mains_server_screen_off_stays_responsive() {
        let srv = AdaptivePollPolicy::new(PowerFormTier::MainsServer);
        assert_eq!(srv.next_poll_interval_ns(true, true, false, 0), Some(POLL_ACTIVE_NS));
        assert_eq!(srv.next_poll_interval_ns(true, false, false, 0), Some(POLL_BACKOFF_L1_NS));
        assert_eq!(srv.next_poll_interval_ns(true, false, false, 10), Some(POLL_BACKOFF_L2_NS));
        assert_eq!(srv.next_poll_interval_ns(true, false, false, 30), None);
    }

    /// 单调性钉板：全形态 × 低电两态下，随 idle_ticks 增长轮询间隔单调不降（None 视为 u64::MAX）。
    #[test]
    fn adaptive_poll_monotonic_over_idle_ticks() {
        for tier in [
            PowerFormTier::MainsServer,
            PowerFormTier::MicroWatch,
            PowerFormTier::MobilePhone,
            PowerFormTier::LargeBattery,
        ] {
            let p = AdaptivePollPolicy::new(tier);
            for low_batt in [false, true] {
                let mut prev = p.wait_timeout_ns(false, true, low_batt, 0);
                for ticks in 0..=40u32 {
                    let cur = p.wait_timeout_ns(false, false, low_batt, ticks);
                    assert!(cur >= prev, "{tier:?} low_batt={low_batt} ticks={ticks}: {cur} < {prev}");
                    prev = cur;
                }
                assert_eq!(prev, u64::MAX, "{tier:?} 长时间静置终态必落事件驱动无限阻塞");
            }
        }
    }
}
