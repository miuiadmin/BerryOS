//! berry-tierface —— BerryOS 六维正交能力分级与运行期弹性伸缩纯函数面。
//!
//! 严格对齐《能力分级与弹性伸缩架构规范-v1.0》与《跨形态GUI与窗口输入基座标准-v1.0》，
//! 作为内核（`sched`、`mm`、电源钩子）与用户态（`berry-power`、`berry-thermal`、`appd`、
//! `guifbd`/`vgpud`/`berry-compositor`、`berry-ui`、各形态外壳）全栈共用的单一事实源。
//!
//! **核心契约**：
//! - `#![no_std]`、`#![forbid(unsafe_code)]`、零堆分配、零外部 crate 依赖、零全局可变状态；
//! - 全部枚举 `#[repr(u8)]`、全部跨边界结构体 `#[repr(C)]`，由编译期 `const _` 断言锁定
//!   判别值、尺寸、对齐与关键字段偏移；
//! - [`classify`] 从硬件实测能力 [`HardwareCaps`] 确定性计算静态基线 [`TierProfile`]；
//! - [`apply_runtime_pressure`] 对任意压力快照 [`RuntimePressure`] 严格满足**单调不增律**
//!   与**幂等律**，绝不超越硬件基线升档，且保持物理供电身份 [`TierProfile::power`] 不变；
//! - [`derive_compute_coupling`] 推导 CPU × GPU 四象限 + 无头协同模式 [`ComputeCoupling`]；
//! - [`derive_policies`] 将有效画像与运行期压力投影为调度、内存、计算、电源、屏幕、特效六域
//!   具体策略 [`EffectivePolicies`]。

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

use core::mem::{align_of, offset_of, size_of};

// ============================================================================
// 标志位与跨子系统契约常量
// ============================================================================

/// 特效标志位 `bit0`：无障碍「减弱动态效果」（钳制弹簧/视差/共享元素形变）。
pub const EFFECTS_FLAG_REDUCE_MOTION: u8 = 1 << 0;
/// 特效标志位 `bit1`：无障碍「降低透明度」（全部浮层退化为高对比实心语义底 + 明确边框）。
pub const EFFECTS_FLAG_REDUCE_TRANSPARENCY: u8 = 1 << 1;
/// 特效标志位 `bit2`：禁用实时背景模糊与多遍折射着色。
pub const EFFECTS_FLAG_NO_BLUR: u8 = 1 << 2;

/// 屏幕电源态 `POWER_MODE`：正常亮屏。
pub const POWER_MODE_NORMAL: u8 = 0;
/// 屏幕电源态 `POWER_MODE`：降亮省电（`<= 30 Hz`）。
pub const POWER_MODE_DIM: u8 = 1;
/// 屏幕电源态 `POWER_MODE`：息屏常显 AOD（`1 Hz` 冻结帧）。
pub const POWER_MODE_AOD: u8 = 2;
/// 屏幕电源态 `POWER_MODE`：熄屏关闭（`0 Hz` 撤拍、拒后台重绘、零周期轮询）。
pub const POWER_MODE_OFF: u8 = 3;

/// 六级温控 `ThermalLevelV2`：常态无压帽。
pub const THERMAL_NOMINAL: u8 = 0;
/// 六级温控 `ThermalLevelV2`：轻度（延后闲时维护与降快充）。
pub const THERMAL_LIGHT: u8 = 1;
/// 六级温控 `ThermalLevelV2`：中度（特效 `<= E3`，高刷收敛至基准档）。
pub const THERMAL_MODERATE: u8 = 2;
/// 六级温控 `ThermalLevelV2`：重度（特效 `<= E2`，刷新率 `<= 60 Hz`，手表 41°C 关高耗电射频/后台）。
pub const THERMAL_SEVERE: u8 = 3;
/// 六级温控 `ThermalLevelV2`：临界（特效 `<= E1`，冻结全部后台，零豁免）。
pub const THERMAL_CRITICAL: u8 = 4;
/// 六级温控 `ThermalLevelV2`：紧急（内核短链兜底 `<= 1.0 s` 优雅关机）。
pub const THERMAL_EMERGENCY: u8 = 5;

/// 内存压力档位：无压力。
pub const MEM_PRESSURE_NONE: u8 = 0;
/// 内存压力档位：轻度压力。
pub const MEM_PRESSURE_LOW: u8 = 1;
/// 内存压力档位：中度压力（`amgrad` 切紧缺防抖）。
pub const MEM_PRESSURE_MED: u8 = 2;
/// 内存压力档位：重度压力（立即回收、紧缩常驻缓存与特效）。
pub const MEM_PRESSURE_HIGH: u8 = 3;

/// 穿戴贴腕壳温硬红线（41 °C，单位毫摄氏度 m°C）。
pub const WATCH_SKIN_TEMP_LIMIT_MC: u32 = 41_000;
/// 手机/平板/电脑通用壳温红线（43 °C，单位毫摄氏度 m°C）。
pub const GENERAL_SKIN_TEMP_LIMIT_MC: u32 = 43_000;
/// 手表 `watch-shell` 静态堆硬上限（`<= 1024 KiB` = 1 MiB）。
pub const WATCH_SHELL_HEAP_LIMIT_KIB: u32 = 1024;
/// GPU 硬件看门狗超时阈值（50 ms TDR）。
pub const GPU_TDR_TIMEOUT_MS: u16 = 50;
/// GPU 故障热切至 NEON 软光栅的端到端死线（`< 60 ms`）。
pub const GPU_FALLBACK_DEADLINE_MS: u16 = 60;
/// 手表切入 Power Reserve 纯表盘保底档的电量门槛（`<= 5%`）。
pub const POWER_RESERVE_PCT_WATCH: u8 = 5;
/// 手机电池态储备阈值（%）：低于即 `in_power_reserve`——slack 收紧、缓存上限降、动效档封顶。
/// 平板/笔记本（P3）电池容量大、续航长，阈值略低；市电（P0）永不触发。
pub const POWER_RESERVE_PCT_PHONE: u8 = 15;
pub const POWER_RESERVE_PCT_LARGE: u8 = 10;

/// 电源储备派生（K3 电源闭环——"该省电时省电"的内核侧自动面）：显式 `power_reserve`
/// 优先；否则按物理供电身份 + 电量：手表 ≤5%（`POWER_RESERVE_PCT_WATCH`）/ 手机 ≤15% /
/// 大电池 ≤10% / 市电不触发。**未插电才看电量**——边充边用到 10% 不该进储备（插着电就是
/// 不缺电）。`apply_runtime_pressure` 与 `motion_ceiling` 同源——之前两处各自写手表律，
/// 手机/平板的电量对 SchedPolicy 零影响（拔线 10% 策略不变，直到有人手置 `power_reserve`）。
pub const fn derive_power_reserve(power: PowerTier, pressure: &RuntimePressure) -> bool {
    if pressure.power_reserve {
        return true;
    }
    if pressure.on_ac_power {
        return false;
    }
    let pct = if pressure.battery_pct > 100 { 100 } else { pressure.battery_pct };
    match power {
        PowerTier::P1MicroBattery => pct <= POWER_RESERVE_PCT_WATCH,
        PowerTier::P2MobileBattery => pct <= POWER_RESERVE_PCT_PHONE,
        PowerTier::P3LargeBattery => pct <= POWER_RESERVE_PCT_LARGE,
        PowerTier::P0MainsServer => false,
    }
}
/// 手机低电省电门槛（`<= 15%`）。
pub const LOW_BATTERY_PCT_MOBILE: u8 = 15;
/// 平板/笔记本低电省电门槛（`<= 20%`）。
pub const LOW_BATTERY_PCT_LARGE: u8 = 20;
/// 触发五阶段 `<= 1.0 s` 优雅关机的极低电量门槛（`<= 2%`）。
pub const CRITICAL_SHUTDOWN_PCT: u8 = 2;
/// `berry-amgrad` 常态退后台宽限防抖窗（3000 ms）。
pub const MEM_DEBOUNCE_NORMAL_MS: u16 = 3000;
/// `berry-amgrad` 内存紧缺直切防抖窗（0 ms）。
pub const MEM_DEBOUNCE_TIGHT_MS: u16 = 0;
/// `berry-wakeflood` 标准每分钟被动解冻熔断阈值（12 次/分钟）。
pub const WAKE_FLOOD_THRESHOLD_PER_MIN: u16 = 12;
/// `berry-wakeflood` 穿戴收紧阈值（6 次/分钟）。
pub const WAKE_FLOOD_THRESHOLD_WATCH_PER_MIN: u16 = 6;
/// `berry-wakeflood` 熔断冷却时长（5 分钟）。
pub const WAKE_FLOOD_COOLDOWN_MIN: u16 = 5;
/// 触摸升刷加速窗（500 ms）。
pub const TOUCH_BOOST_MS: u16 = 500;
/// 刷新率降档驻留防抖窗（1000 ms）。
pub const REFRESH_DOWN_DWELL_MS: u16 = 1000;

/// 桌面自由多窗无 4 窗上限标记（`u16::MAX` 表示无硬窗数上限）。
pub const DESKTOP_WINDOWS_UNLIMITED: u16 = u16::MAX;

// ============================================================================
// 六维正交能力枚举 + 协同/外壳/动效/模糊/窗口/断点枚举（全部 #[repr(u8)]）
// ============================================================================

/// 轴 1：CPU 调度分级（`C0`–`C4`）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CpuSchedTier {
    /// 单核弱机 / 低频单核 / 极简仿真单核。
    C0LowSingle = 0,
    /// 小核穿戴（1–2 核低功耗小核，典型 `capacity <= 512`）。
    C1EfficiencySmall = 1,
    /// 4–8 核移动异构（big.LITTLE / 三簇，如骁龙 660+）。
    C2MobileHetero = 2,
    /// 8–16 核对称高主频桌面与高端平板。
    C3HighMulti = 3,
    /// `> 16` 核服务器对称众核。
    C4ServerManycore = 4,
}

/// 轴 2：内存管理分级（`M0`–`M4`）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MemoryTier {
    /// `< 256 MiB`（64–255 MiB，智能手表、受限无头边缘节点）。
    M0Constrained = 0,
    /// `256 MiB–1 GiB`（256..=1024 MiB，入门终端、轻量仿真与低配机）。
    M1Compact = 1,
    /// `1–4 GiB`（1025..=4096 MiB，主流移动手机，如骁龙 660 3–4 GiB）。
    M2Standard = 2,
    /// `4–16 GiB`（4097..=16384 MiB，中高端手机、平板、主流桌面）。
    M3Large = 3,
    /// `> 16 GiB`（`> 16384 MiB`，旗舰工作站、高配电脑、服务器）。
    M4Massive = 4,
}

/// 轴 3：GPU 渲染能力分级（`G0`–`G4`）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GpuTier {
    /// 无显示无头（`server-headless`，零图形与输入栈）。
    G0None = 0,
    /// 纯软光栅（NEON 16×16 瓦片软光栅 + `ramfb` / `virtio-gpu 2D` 仅搬运）。
    G1SwRaster = 1,
    /// 穿戴低功耗 / 入门 2D 或轻 3D GPU（硬件图层混合，窄显存带宽）。
    G2EntryGpu = 2,
    /// 中端移动 TBDR GPU（如骁龙 660 Adreno 512）或 Virtio-GPU 1.2 BLOB + Venus。
    G3MidGpu = 3,
    /// 旗舰移动 / 桌面独显原生 Vulkan 队列，或模拟器 `berry-paravirt-gfx` 宿主 wgpu 直通。
    G4FlagshipGpu = 4,
}

/// 轴 4：电源与电池物理供电分级（`P0`–`P3`，表达物理供电身份，无单调强弱序）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PowerTier {
    /// 市电持续供电，无电池（服务器、台式电脑）。
    P0MainsServer = 0,
    /// 微型电池（`< 2 Wh`，百 mAh 级智能手表与穿戴设备）。
    P1MicroBattery = 1,
    /// 移动电池（`2–25 Wh`，数千 mAh 级智能手机）。
    P2MobileBattery = 2,
    /// 大容量电池（`> 25 Wh`，25–100 Wh+ 平板与笔记本，支持 AC/电池双态瞬切）。
    P3LargeBattery = 3,
}

/// 轴 5：屏幕视口分级（`S0`–`S4`）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ScreenTier {
    /// 无显示输出（`server-headless`）。
    S0Headless = 0,
    /// 仅 `shell_kind == Watch`（独立 `watch-shell`）。
    S1MicroWearable = 1,
    /// 非穿戴外壳且 `< 600vp`（手机竖屏 / 折叠外屏 / 窄分屏）。
    S2CompactHandheld = 2,
    /// `600..840vp` 或 `tablet-shell` 自适应（`600..840vp <-> >= 840vp`）。
    S3MediumTablet = 3,
    /// `>= 840vp` 桌面宽屏与外接多显多窗（`desktop-shell`）。
    S4LargeDesktop = 4,
}

/// 轴 6：特效与动画分级（`E0`–`E4`）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EffectsTier {
    /// 无图形 / 零动效（无头服务器、熄屏或极端低电保底）。
    E0None = 0,
    /// 极速瞬切（0 ms 直切，零模糊、零阴影、实心高对比底）。
    E1InstantCut = 1,
    /// 轻量淡入滑移（120–180 ms 淡入/单轴位移，无实时背景模糊）。
    E2SimpleFadeSlide = 2,
    /// 弹簧流体 + 单遍缓存模糊（`C^1` 可打断二阶弹簧 + 静态/低频单遍缓存模糊）。
    E3SpringFluid = 3,
    /// 液态玻璃多遍折射光场（完整六阶光学着色、8pt 边缘折射、触控光场涟漪与一镜到底）。
    E4LiquidGlassOptical = 4,
}

/// CPU × GPU 二维协同调度矩阵（四象限 + 无头态）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComputeCoupling {
    /// `G0None`：零图形管线。
    Headless = 0,
    /// 弱 CPU（`C0`/`C1`）+ 弱/软 GPU（`G1`/`G2`）。
    WeakCpuWeakGpu = 1,
    /// 弱 CPU（`C0`/`C1`）+ 中强 GPU（`G3`/`G4`）。
    WeakCpuStrongGpu = 2,
    /// 强 CPU（`C2`/`C3`/`C4`）+ 弱/软 GPU（`G1`/`G2`）。
    StrongCpuWeakGpu = 3,
    /// 强 CPU（`C2`/`C3`/`C4`）+ 中强 GPU（`G3`/`G4`）。
    StrongCpuStrongGpu = 4,
}

/// 产品装配外壳槽位标识（与 `HardwareCaps::shell_kind` 同值域）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellKind {
    /// 无外壳（`server-headless`）。
    None = 0,
    /// 独立穿戴外壳（`watch-shell`）。
    Watch = 1,
    /// 手机外壳（`phone-shell`）。
    Phone = 2,
    /// 平板外壳（`tablet-shell`）。
    Tablet = 3,
    /// 桌面外壳（`desktop-shell`）。
    Desktop = 4,
}

impl ShellKind {
    /// G5 刀 3：从硬件推形态（规格里的 `FormFactor`——`ShellKind` 本体就是它，不另造枚举）。
    ///
    /// 规则：
    /// 1. 无显示 / vp 宽 0 → `None`（headless 没有形态）；
    /// 2. 壳**已声明**（`caps.shell_kind` 非 `None`）→ 直接信——手表壳、平板横屏 1280vp
    ///    这类靠 vp 宽分不出来的，壳最清楚；
    /// 3. 未声明 → 按 vp 宽分桶（与 [`classify_breakpoint`] 同阈值）：<600 Phone、<840 Tablet、
    ///    ≥840 看 power——市电（P0MainsServer）→ Desktop，电池 → Tablet（大屏平板/笔记本——
    ///    笔记本和桌面靠电源分不开时归 Tablet，它更接近"大触摸屏"的交互模型）。
    ///
    /// 和 `classify_screen` 的关系：那个推 `ScreenTier`（渲染分级），这个推形态（交互
    /// 模型——决定默认布局/任务栏/窗口装饰）。大部分时候一一对应，`Expanded + Tablet`
    /// 那行是同一个"壳声明优先"律。
    pub const fn infer(caps: &HardwareCaps) -> Self {
        let declared = ShellKind::from_u8(caps.shell_kind);
        if !caps.has_display || caps.primary_width_vp == 0 {
            return ShellKind::None;
        }
        if !matches!(declared, ShellKind::None) {
            return declared;
        }
        if caps.primary_width_vp < 600 {
            ShellKind::Phone
        } else if caps.primary_width_vp < 840 {
            ShellKind::Tablet
        } else if matches!(caps.power_kind, PowerTier::P0MainsServer) {
            ShellKind::Desktop
        } else {
            ShellKind::Tablet
        }
    }

    /// 从原始 `u8` 解码，越界值保守回落为 [`ShellKind::None`]。
    #[inline]
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            1 => ShellKind::Watch,
            2 => ShellKind::Phone,
            3 => ShellKind::Tablet,
            4 => ShellKind::Desktop,
            _ => ShellKind::None,
        }
    }
}

/// 动效表现档位（覆盖应用打开、应用退出、页面转场、多任务卡片四类高频场景）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AnimStyle {
    /// 无显示 / 无动画（`E0`）。
    None = 0,
    /// 0 ms 瞬间切换 / 静态扁平切换（`E1` 或 `ReduceMotion`）。
    InstantCut = 1,
    /// 120–160 ms 轻量淡入/单轴滑移，无共享元素与实时模糊（`E2`）。
    SimpleFadeSlide = 2,
    /// `C^1` 可打断二阶弹簧流体 + 30% 轻视差 + 静态单遍缓存壁纸（`E3`）。
    SpringFluid = 3,
    /// 液态玻璃一镜到底 `geometryTransition` + 3D 纵深叠卡 + 触控光场扰动（`E4`）。
    LiquidGlassOptical = 4,
}

/// 浮层与背景模糊材质模式。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BlurMode {
    /// 零模糊、不透明实心语义底 + 1px 清晰边框（`E0`/`E1` 或 `ReduceTransparency`）。
    None = 0,
    /// 无实时背景模糊：92%–96% 高不透明度纯色纱幕 + 1px 边框（`E2`）。
    TranslucentScrim = 1,
    /// 单遍降采样缓存模糊（仅系统关键浮层在内容变动时重算，`E3`）。
    SinglePassCached = 2,
    /// 1/4 分辨率实时 Dual-Kawase 多遍模糊 + 8pt 边缘凸透镜折射（`E4`）。
    DualKawaseOptical = 3,
}

/// 窗口管理策略模式（与五形态壳槽一一对应）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WindowMode {
    /// 无头服务器：无窗口管理。
    Headless = 0,
    /// 穿戴单焦点：表盘常驻 + 单任务微窗。
    SingleFocusWearable = 1,
    /// 手机全屏铺到边主任务流。
    FullscreenHandheld = 2,
    /// 平板自适应：全屏 + 分屏 + 悬浮小窗连续变形。
    AdaptiveSplitTablet = 3,
    /// 桌面自由多窗：任意移缩、动态 Z 序、无 4 窗上限、无 55pt 圆角遮罩。
    FreeformMultiWindow = 4,
}

/// 全平台统一响应式宽度断点类（对齐《跨形态GUI与窗口输入基座标准-v1.0》§3.1）。
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BreakpointClass {
    /// 无显示输出。
    Headless = 0,
    /// 仅显式穿戴外壳。
    Watch = 1,
    /// 非穿戴且 `< 600vp`。
    Compact = 2,
    /// `600vp <= w < 840vp`。
    Medium = 3,
    /// `w >= 840vp`。
    Expanded = 4,
}

// ============================================================================
// 跨边界 C-ABI 输入/输出结构体与六域策略结构体（全部 #[repr(C)]）
// ============================================================================

/// 启动期硬件实测能力快照（`classify` 的唯一输入）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardwareCaps {
    /// 在线 CPU 核心数。
    pub nr_cpus: u16,
    /// 最快核归一化算力（`0..=1024`，对齐 `berry-emface` / `berry-peltface`）。
    pub max_cpu_capacity: u16,
    /// 性能域是否对称（来自 `berry_emface::is_symmetric_domains`）。
    pub is_symmetric_domains: bool,
    /// 启动期实测 GPU 档位（`virtio-gpu 2D` 须诚实报 `G1SwRaster`）。
    pub gpu_kind: GpuTier,
    /// 启动期实测物理供电形态（当 `battery_energy_mwh == 0` 时作为权威输入）。
    pub power_kind: PowerTier,
    /// 是否存在真实显示输出。
    pub has_display: bool,
    /// 外壳槽位原始编码（`0=None, 1=Watch, 2=Phone, 3=Tablet, 4=Desktop`）。
    pub shell_kind: u8,
    /// 显式保留填充字节（恒填 0）。
    pub _pad0: u8,
    /// 扣除 `/reserved-memory` 与 `no-map` 保留区后的真实可用物理 DRAM（MiB）。
    pub ram_mib: u32,
    /// 主屏/主窗逻辑宽（vp，无显示为 0）。
    pub primary_width_vp: u32,
    /// 电池额定能量（mWh，无电池市电设备为 0）。
    pub battery_energy_mwh: u32,
    /// 面板宣告最高刷新率（来自 `OP_PANEL_CAPS`，无屏为 0）。
    pub panel_max_hz: u16,
    /// 是否支持连续 FreeRange VRR（`false` = Tiered 离散档）。
    pub panel_free_range: bool,
    /// 显式保留填充字节（恒填 0）。
    pub _pad1: u8,
}

impl HardwareCaps {
    /// 全零保守基线（等价于无头极简占位输入）。
    pub const fn zeroed() -> Self {
        HardwareCaps {
            nr_cpus: 0,
            max_cpu_capacity: 0,
            is_symmetric_domains: true,
            gpu_kind: GpuTier::G0None,
            power_kind: PowerTier::P0MainsServer,
            has_display: false,
            shell_kind: ShellKind::None as u8,
            _pad0: 0,
            ram_mib: 0,
            primary_width_vp: 0,
            battery_energy_mwh: 0,
            panel_max_hz: 0,
            panel_free_range: false,
            _pad1: 0,
        }
    }

    /// fw_cfg `opt/berry/form` 字符串的纯解析半——**两架构单源**（aarch64 `form_from_fwcfg`
    /// 与 x86 的 fw_cfg 读面共用；ktest 钉板在 kernel 侧与 host 侧各一份同律）。
    ///
    /// 格式：`<kind>:<W>x<H>:<hz>[:<gpu>[:<power>]]`——`kind ∈ {watch,phone,tablet,desktop}`
    /// → `ShellKind`；`WxH` 像素（`primary_width_vp` 取短边——竖向持握；横屏形态由 Launcher
    /// 自己转）；`hz ∈ 1..=1000`；可选 `gpu ∈ 0..=4`、`power ∈ 0..=3`（0 = 不覆盖）。多余字段
    /// 拒；任何一段畸形 → `None`（调用方回"无覆盖"，零漂）。尾换行/NUL/空白剥壳。
    pub fn parse_form_str(s: &str) -> Option<HardwareCaps> {
        let mut it = s.trim_end_matches(['\n', '\0', ' ']).split(':');
        let kind = it.next()?;
        let dims = it.next()?;
        let hz: u16 = it.next()?.trim().parse().ok()?;
        let gpu: u8 = match it.next() {
            None => 0,
            Some(g) => g.trim().parse().ok()?,
        };
        let power: u8 = match it.next() {
            None => 0,
            Some(p) => p.trim().parse().ok()?,
        };
        if it.next().is_some() {
            return None; // 多余字段拒
        }
        if gpu > 4 || power > 3 {
            return None;
        }
        let (w, h) = dims.split_once('x')?;
        let w: u32 = w.trim().parse().ok()?;
        let h: u32 = h.trim().parse().ok()?;
        if w == 0 || h == 0 || w > 8192 || h > 8192 || hz == 0 || hz > 1000 {
            return None;
        }
        let shell = match kind {
            "watch" => ShellKind::Watch as u8,
            "phone" => ShellKind::Phone as u8,
            "tablet" => ShellKind::Tablet as u8,
            "desktop" => ShellKind::Desktop as u8,
            _ => return None,
        };
        let mut ov = HardwareCaps::zeroed();
        ov.has_display = true;
        ov.shell_kind = shell;
        ov.primary_width_vp = w.min(h);
        ov.panel_max_hz = hz;
        if gpu != 0 {
            ov.gpu_kind = GpuTier::from_u8(gpu)?;
        }
        if power != 0 {
            ov.power_kind = PowerTier::from_u8(power)?;
        }
        Some(ov)
    }
}

impl GpuTier {
    /// 序数还原（`0..=4`；越界 → `None`——`parse_form_str` 的畸形拒面）。
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => GpuTier::G0None,
            1 => GpuTier::G1SwRaster,
            2 => GpuTier::G2EntryGpu,
            3 => GpuTier::G3MidGpu,
            4 => GpuTier::G4FlagshipGpu,
            _ => return None,
        })
    }
}

impl PowerTier {
    /// 序数还原（`0..=3`；越界 → `None`）。
    pub const fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0 => PowerTier::P0MainsServer,
            1 => PowerTier::P1MicroBattery,
            2 => PowerTier::P2MobileBattery,
            3 => PowerTier::P3LargeBattery,
            _ => return None,
        })
    }
}

/// 运行期滤波稳定后的压力与无障碍输入快照（`apply_runtime_pressure` 的压力参数）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimePressure {
    /// 六级温控档位（`0..=5`，`ThermalLevelV2`，已过 `clr_mc` 滞回滤波）。
    pub thermal_level: u8,
    /// 电池剩余电量百分比（`0..=100`，无电池填 `100`）。
    pub battery_pct: u8,
    /// 是否处于外接 AC 供电态。
    pub on_ac_power: bool,
    /// 是否已激活 Power Reserve 纯表盘保底档（手表 `<= 5%` 或显式触发）。
    pub power_reserve: bool,
    /// 屏幕电源态（`0=NORMAL, 1=DIM, 2=AOD, 3=OFF`）。
    pub power_mode: u8,
    /// 内存压力档位（`0=None, 1=Low, 2=Med, 3=High`，已过 `3000ms/0ms` 防抖）。
    pub mem_pressure: u8,
    /// `berry-wakeflood` 5 分钟冷却期是否激活。
    pub wake_flood_active: bool,
    /// 50 ms GPU TDR 触发后已热切 NEON 软光栅标记。
    pub gpu_fault_fallback: bool,
    /// 无障碍：减弱动态效果（`Reduce Motion`）。
    pub reduce_motion: bool,
    /// 无障碍：降低透明度（`Reduce Transparency`）。
    pub reduce_transparency: bool,
    /// 显式保留填充字节（恒填 0）。
    pub _pad: [u8; 2],
}

impl RuntimePressure {
    /// 常态无压力快照（室温、满电、亮屏、无内存/唤醒/GPU 故障、无障碍未开启）。
    pub const fn nominal() -> Self {
        RuntimePressure {
            thermal_level: THERMAL_NOMINAL,
            battery_pct: 100,
            on_ac_power: false,
            power_reserve: false,
            power_mode: POWER_MODE_NORMAL,
            mem_pressure: MEM_PRESSURE_NONE,
            wake_flood_active: false,
            gpu_fault_fallback: false,
            reduce_motion: false,
            reduce_transparency: false,
            _pad: [0; 2],
        }
    }
}

impl Default for RuntimePressure {
    fn default() -> Self {
        Self::nominal()
    }
}

/// 系统允许的动效上限，不代表本窗口后端具备相应能力。只携带三项执行限制；
/// 不向 UI 发布电量、温度、任务、设备标识、时间戳或策略世代。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MotionCeiling {
    pub tier: EffectsTier,
    pub fps_cap: u16,
    pub blur: bool,
}

impl MotionCeiling {
    /// v1: [31:24] 格式号，[23:12] 保留零，[11] 可模糊，[10:8] E0..E4，[7:0] 0..240 Hz。
    /// 页内全零表示没有发布过；它不同于已经发布的零动效 / 屏幕关闭。
    pub const fn to_word(self) -> u32 {
        (1 << 24) | ((self.blur as u32) << 11) | ((self.tier as u32) << 8)
            | min_u16(self.fps_cap, 240) as u32
    }

    pub const fn from_word(word: u32) -> Option<Self> {
        if (word >> 12) != (1 << 12) || (word & 0xff) > 240 { return None; }
        let tier = match (word >> 8) & 7 {
            0 => EffectsTier::E0None,
            1 => EffectsTier::E1InstantCut,
            2 => EffectsTier::E2SimpleFadeSlide,
            3 => EffectsTier::E3SpringFluid,
            4 => EffectsTier::E4LiquidGlassOptical,
            _ => return None,
        };
        Some(Self { tier, fps_cap: (word & 255) as u16, blur: word & (1 << 11) != 0 })
    }
}
/// 转场时间上限由系统和各渲染后端共用。
pub const fn transition_cap_ms(tier: EffectsTier) -> u16 {
    match tier {
        EffectsTier::E0None | EffectsTier::E1InstantCut => 0,
        EffectsTier::E2SimpleFadeSlide => 150,
        EffectsTier::E3SpringFluid | EffectsTier::E4LiquidGlassOptical => 380,
    }
}

/// 六端执行回执（0x83 op=10 TIER_RECEIPT 的出参结构；24B）。
///
/// 一次 `PRESSURE_COMMIT`（op=8）在内核完成「同代 HardwareCaps × RuntimePressure
/// 投影 + 分发」后原子落账的紧凑快照：世代号 + 压力输入回显 + 六端生效值
/// （CPU/内存/GPU/电源/屏幕为静态画像轴；特效档、刷新率帽、帧率帽、严格后台、
/// 激进深睡为压力作用后的投影值）。读写两侧共用本结构（`#[repr(C)]` +
/// 尾部 add-only 预留），字段语义与 [`EffectivePolicies`] 同源。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierReceipt {
    /// 压力世代（每次 op=8 提交 +1；0 = boot 期 nominal 基线，从未提交）。
    pub gen: u32,
    /// 压力输入回显：热档（0..=5）。
    pub thermal_level: u8,
    /// 压力输入回显：电量百分比（0..=100）。
    pub battery_pct: u8,
    /// 压力输入回显：内存压力档（0..=3）。
    pub mem_pressure: u8,
    /// CPU 调度轴：`C0`–`C4`（静态画像）。
    pub cpu_tier: u8,
    /// 内存轴：`M0`–`M4`（静态画像）。
    pub mem_tier: u8,
    /// GPU 轴：`G0`–`G4`（静态画像）。
    pub gpu_tier: u8,
    /// 电源轴：`P0`–`P3`（静态画像）。
    pub power_tier: u8,
    /// 屏幕轴：`S0`–`S4`（静态画像）。
    pub screen_tier: u8,
    /// 特效档：`E0`–`E4`（压力作用后——降档即见）。
    pub effects_tier: u8,
    /// 压力作用后最高允许刷新率（Hz；无屏/熄屏 0）。
    pub max_refresh_hz: u16,
    /// 压力作用后目标渲染帧率帽（Hz）。
    pub target_fps_cap: u16,
    /// 压力作用后是否严格后台冻结。
    pub freeze_bg_strict: u8,
    /// 压力作用后是否激进深睡。
    pub sched_deep_idle: u8,
    /// 低字节 = **形态**（`ShellKind` 1 Watch / 2 Phone / 3 Tablet / 4 Desktop；0 = 未声明）——
    /// 内核→壳的形态通道（G5"形态决定默认布局/任务栏/窗口装饰"据此）。高字节仍保留恒 0。
    /// v1 时整字段恒 0 → 老消费方读 0 = 未声明，语义不变。
    pub _rsv: u16,
}

impl TierReceipt {
    /// 形态（`_rsv` 低字节）。
    pub const fn shell_kind(&self) -> u8 {
        (self._rsv & 0xFF) as u8
    }
}

impl TierReceipt {
    /// 全零保守基线（`gen` = 0；字段由投影方填）。
    pub const fn zeroed() -> Self {
        TierReceipt {
            gen: 0,
            thermal_level: 0,
            battery_pct: 0,
            mem_pressure: 0,
            cpu_tier: 0,
            mem_tier: 0,
            gpu_tier: 0,
            power_tier: 0,
            screen_tier: 0,
            effects_tier: 0,
            max_refresh_hz: 0,
            target_fps_cap: 0,
            freeze_bg_strict: 0,
            sched_deep_idle: 0,
            _rsv: 0,
        }
    }
}

/// 六维正交能力分级画像（`classify` 与 `apply_runtime_pressure` 的稳定 C-ABI 输出）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierProfile {
    pub cpu: CpuSchedTier,
    pub memory: MemoryTier,
    pub gpu: GpuTier,
    pub coupling: ComputeCoupling,
    pub power: PowerTier,
    pub screen: ScreenTier,
    pub effects: EffectsTier,
    /// `bit0=REDUCE_MOTION, bit1=REDUCE_TRANSPARENCY, bit2=NO_BLUR`。
    pub effects_flags: u8,
    /// 经温控/电源/屏幕/GPU 故障钳制后的刷新率天花板（Hz，无屏或熄屏为 0）。
    pub max_refresh_hz: u16,
    /// 当前生效的最大常驻后台缓存应用数。
    pub max_cached_apps: u16,
    /// 建议调度时间片频率（Hz）。
    pub slice_hz: u16,
    /// 尾部保留字段（add-only 兼容预留，恒为 0）。
    pub _rsv: u16,
}

/// CPU 调度策略投影（对齐规范 §2.2）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SchedPolicy {
    /// `UTILITY` 意图的 `timer_slack` 聚合上限（微秒；`LC`/`Interactive` 恒 0）。
    pub timer_slack_utility_us: u32,
    /// `BACKGROUND` 意图的 `timer_slack` 聚合上限（微秒）。
    pub timer_slack_bg_us: u32,
    /// 调度时间片频率（Hz）。
    pub slice_hz: u16,
    /// 是否开启完整异构 EAS（`emface` 多域 + `peltface` 不变利用率 + misfit 迁移）。
    pub eas_hetero_enabled: bool,
    /// 是否允许 `0x83 policy_bind` AI advisor（`C0`/`C1` 与高压临界态永禁用）。
    pub ai_advisor_enabled: bool,
    /// 是否启用严格的 `BACKGROUND` 带包络与冻结联动。
    pub fair_band_strict_bg: bool,
    /// `TeoIdleGovernor` 是否偏向激进深 C-state。
    pub aggressive_deep_idle: bool,
    /// 是否启用服务器众核浅/中 C-state 尾延迟守卫。
    pub prefer_tail_latency_guard: bool,
    pub _pad: u8,
}

/// 内存管理与缓存预算策略投影（对齐规范 §3.2）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemPolicy {
    /// 外壳静态/常规堆上限（KiB；手表恒 `<= 1024 KiB`，无头为 `0`）。
    pub shell_heap_limit_kib: u32,
    /// 纹理/图集/离屏缓存上限（KiB；无头为 `0`，手表 `<= 2048 KiB`）。
    pub texture_cache_limit_kib: u32,
    /// 当前生效的最大后台常驻缓存应用数。
    pub max_cached_apps: u16,
    /// 持久恢复墓碑记录槽上限。
    pub max_tombstones: u16,
    /// `berry-amgrad` 退后台防抖窗（常态 `3000 ms`，紧缺直切 `0 ms`）。
    pub amgrad_debounce_ms: u16,
    /// 压缩换出池（zram/L1）占总 RAM 上限百分比（0..=25）。
    pub zram_cap_pct: u8,
    /// 是否对 `VMO_OPT_DISCARDABLE` L0 干净页实施激进逐出。
    pub aggressive_discardable: bool,
    /// 是否禁止多任务壁纸预模糊大缓存（`M0` / 手表 / 无头 / GPU 故障回落恒 `true`）。
    pub forbid_wallpaper_preblur_cache: bool,
    /// 是否采取「非冻结优先 QoS 节流」（平板/电脑/服务器工作集保护）。
    pub prefer_qos_throttle_over_freeze: bool,
    /// 是否启用动态多段物理元数据切分（超 1 GiB `M2+`）。
    pub dynamic_multibank_meta: bool,
    pub _pad: u8,
}

/// CPU × GPU 二维协同与故障自愈策略投影（对齐规范 §4.2–§4.3）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComputePolicy {
    /// 当前生效的 CPU × GPU 协同象限。
    pub coupling: ComputeCoupling,
    /// NEON 16×16 瓦片软光栅并行工作线程数（`WeakCpuWeakGpu = 1`，`StrongCpuWeakGpu = 4`，硬件 GPU/无头为 `0`）。
    pub tile_raster_workers: u8,
    /// 图形 EDF CBS 预算池占总带宽百分比上限（弱机 `<= 20%`，强机 `<= 35%`）。
    pub edf_gfx_budget_pct: u8,
    /// 单帧脏区矩形数裁剪上限（弱机 `<= 8`）。
    pub damage_rect_limit: u8,
    /// GPU 看门狗 Fence 超时阈值（硬件 GPU 档恒 `50 ms`，软光栅/无头为 `0`）。
    pub gpu_tdr_timeout_ms: u16,
    /// 故障热切至软光栅的端到端死线（有图形时恒 `60 ms`，无头为 `0`）。
    pub fallback_deadline_ms: u16,
    /// CPU 单帧录制/光栅预算上限（微秒）。
    pub cpu_record_budget_us: u16,
    /// 是否处于 NEON 16×16 瓦片软光栅路径（`G1SwRaster` 或 TDR 回落激活）。
    pub use_neon_sw_raster: bool,
    /// 是否将 SDF/模糊/阴影卸载至硬件 GPU 管线。
    pub gpu_offload_blur_sdf: bool,
    /// 是否启用完整端到端 `FrameToken` EDF 锁相链。
    pub frame_token_edf_chain: bool,
    /// 是否启用 CPU + GPU 双域联合 ADPF 闭环。
    pub dual_domain_adpf: bool,
    /// 当前是否处于 50 ms TDR 故障回落压帽态。
    pub gpu_fault_fallback_active: bool,
    pub _pad: u8,
}

/// 电源、电池与温控策略投影（对齐规范 §5.2–§5.3）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerPolicy {
    /// 壳温硬红线（m°C；穿戴贴腕恒 `<= 41_000`，其余形态 `43_000`）。
    pub skin_temp_limit_mc: u32,
    /// 熄屏后进入整机 S3（`0x8A`）延迟（ms；手表 `0`，市电服务器 `u32::MAX`）。
    pub s3_delay_ms: u32,
    /// `berry-wakeflood` 每分钟被动解冻熔断阈值（手表 `6`，移动/平板 `12`，市电 `0`）。
    pub wake_flood_limit_per_min: u16,
    /// 旁路供电（Bypass Charging）目标 SOC 百分比（手机/平板/笔记本 `80`，其余 `0`）。
    pub bypass_charge_soc_pct: u8,
    /// 是否处于手表/低电 Power Reserve 纯表盘保底档。
    pub power_reserve_active: bool,
    /// 熄屏 `POWER_OFF` 态周期轮询是否严格归零。
    pub screen_off_zero_poll: bool,
    /// 是否允许整机 S3 深度休眠。
    pub allow_s3_deep_sleep: bool,
    /// 是否启用 JEITA 五温区电芯安全限流表。
    pub jeita_enabled: bool,
    /// 是否执行严格后台冻结（手表/高压临界态 `true`；桌面与服务器常态 `false`）。
    pub freeze_bg_strict: bool,
}

/// 屏幕视口、壳槽与刷新率策略投影（对齐规范 §6.2）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenPolicy {
    pub tier: ScreenTier,
    pub shell: ShellKind,
    pub window_mode: WindowMode,
    pub breakpoint: BreakpointClass,
    /// 经压力压帽后的最高允许刷新率（Hz，无屏/熄屏为 0）。
    pub max_refresh_hz: u16,
    /// 最低允许刷新率（Hz；AOD 可下探 1 Hz，无屏/熄屏为 0）。
    pub min_refresh_hz: u16,
    /// 最大并发应用窗口数（无头 `0`，手表/手机 `1`，平板 `4`，桌面 [`DESKTOP_WINDOWS_UNLIMITED`]）。
    pub max_windows: u16,
    /// 是否优先采用连续 FreeRange VRR 率域。
    pub free_range_vrr: bool,
    /// 是否支持 `POWER_AOD` 1 Hz 冻结帧。
    pub aod_supported: bool,
    /// 是否禁止强制施加手机 `55pt` 物理圆角遮罩（手表/桌面/无头恒 `true`）。
    pub forbid_phone_55pt_mask: bool,
    /// 普通带装饰窗口 `safe_insets` 是否恒为 0（桌面形态 `true`）。
    pub zero_safe_insets_decorated: bool,
    /// 熄屏 `POWER_OFF` 是否撤拍并拒绝后台重绘（所有图形形态恒 `true`）。
    pub suspend_bg_redraw_on_off: bool,
    pub _pad: u8,
}

/// 特效与动画策略投影（对齐规范 §7.2–§7.3）。
///
/// 覆盖应用打开、应用退出、页面转场、多任务卡片、模糊模式、阴影、弹簧物理、
/// 玻璃着色遍数与目标帧率帽全部视觉与动画决策。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectsPolicy {
    /// 有效特效分级。
    pub tier: EffectsTier,
    /// 应用打开（App Launch）动效档位。
    pub app_launch: AnimStyle,
    /// 应用退出（App Exit）动效档位。
    pub app_exit: AnimStyle,
    /// 页面转场（Page Transition）动效档位。
    pub page_transition: AnimStyle,
    /// 多任务卡片（Recents Cards）动效档位。
    pub recents_cards: AnimStyle,
    /// 背景与浮层模糊模式。
    pub blur_mode: BlurMode,
    /// 投影层数（`0`=零阴影，`1`=单层静态轻量投影，`2`=双层柔和投影）。
    pub shadow_layers: u8,
    /// 玻璃着色管线遍数（`0`=无模糊，`1`=单遍降采样缓存，`6`=六阶液态玻璃光学管线）。
    pub glass_passes: u8,
    /// 是否启用 `C^1` 可打断二阶弹簧物理引擎。
    pub spring_physics: bool,
    /// 是否启用 8pt 边缘凸透镜折射位移（`E4` 且未开启 `ReduceTransparency`）。
    pub edge_refraction: bool,
    /// 是否启用触控落点光场涟漪（`E4` 且未开启 `ReduceMotion` 与 `ReduceTransparency`）。
    pub light_field_ripple: bool,
    /// 当前生效的无障碍与材质覆盖位（`EFFECTS_FLAG_*`）。
    pub flags: u8,
    /// 目标渲染与合成帧率帽（Hz）。
    pub target_fps_cap: u16,
    /// 基准转场参考时长（ms；`E0`/`E1`=0，`E2`=150，`E3`/`E4`=380）。
    pub transition_duration_ms: u16,
}

/// 六域策略总集合（`derive_policies` 的唯一输出）。
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectivePolicies {
    pub profile: TierProfile,
    pub sched: SchedPolicy,
    pub mem: MemPolicy,
    pub compute: ComputePolicy,
    pub power: PowerPolicy,
    pub screen: ScreenPolicy,
    pub effects: EffectsPolicy,
}

// ============================================================================
// 编译期 ABI 与判别值钉板（const_assert）
// ============================================================================

const _: () = {
    // 六维 + 辅助枚举判别值钉板
    assert!(CpuSchedTier::C0LowSingle as u8 == 0);
    assert!(CpuSchedTier::C1EfficiencySmall as u8 == 1);
    assert!(CpuSchedTier::C2MobileHetero as u8 == 2);
    assert!(CpuSchedTier::C3HighMulti as u8 == 3);
    assert!(CpuSchedTier::C4ServerManycore as u8 == 4);

    assert!(MemoryTier::M0Constrained as u8 == 0);
    assert!(MemoryTier::M1Compact as u8 == 1);
    assert!(MemoryTier::M2Standard as u8 == 2);
    assert!(MemoryTier::M3Large as u8 == 3);
    assert!(MemoryTier::M4Massive as u8 == 4);

    assert!(GpuTier::G0None as u8 == 0);
    assert!(GpuTier::G1SwRaster as u8 == 1);
    assert!(GpuTier::G2EntryGpu as u8 == 2);
    assert!(GpuTier::G3MidGpu as u8 == 3);
    assert!(GpuTier::G4FlagshipGpu as u8 == 4);

    assert!(PowerTier::P0MainsServer as u8 == 0);
    assert!(PowerTier::P1MicroBattery as u8 == 1);
    assert!(PowerTier::P2MobileBattery as u8 == 2);
    assert!(PowerTier::P3LargeBattery as u8 == 3);

    assert!(ScreenTier::S0Headless as u8 == 0);
    assert!(ScreenTier::S1MicroWearable as u8 == 1);
    assert!(ScreenTier::S2CompactHandheld as u8 == 2);
    assert!(ScreenTier::S3MediumTablet as u8 == 3);
    assert!(ScreenTier::S4LargeDesktop as u8 == 4);

    assert!(EffectsTier::E0None as u8 == 0);
    assert!(EffectsTier::E1InstantCut as u8 == 1);
    assert!(EffectsTier::E2SimpleFadeSlide as u8 == 2);
    assert!(EffectsTier::E3SpringFluid as u8 == 3);
    assert!(EffectsTier::E4LiquidGlassOptical as u8 == 4);

    assert!(ComputeCoupling::Headless as u8 == 0);
    assert!(ComputeCoupling::WeakCpuWeakGpu as u8 == 1);
    assert!(ComputeCoupling::WeakCpuStrongGpu as u8 == 2);
    assert!(ComputeCoupling::StrongCpuWeakGpu as u8 == 3);
    assert!(ComputeCoupling::StrongCpuStrongGpu as u8 == 4);

    assert!(ShellKind::None as u8 == 0);
    assert!(ShellKind::Watch as u8 == 1);
    assert!(ShellKind::Phone as u8 == 2);
    assert!(ShellKind::Tablet as u8 == 3);
    assert!(ShellKind::Desktop as u8 == 4);

    assert!(AnimStyle::None as u8 == 0);
    assert!(AnimStyle::InstantCut as u8 == 1);
    assert!(AnimStyle::SimpleFadeSlide as u8 == 2);
    assert!(AnimStyle::SpringFluid as u8 == 3);
    assert!(AnimStyle::LiquidGlassOptical as u8 == 4);

    assert!(BlurMode::None as u8 == 0);
    assert!(BlurMode::TranslucentScrim as u8 == 1);
    assert!(BlurMode::SinglePassCached as u8 == 2);
    assert!(BlurMode::DualKawaseOptical as u8 == 3);

    assert!(WindowMode::Headless as u8 == 0);
    assert!(WindowMode::SingleFocusWearable as u8 == 1);
    assert!(WindowMode::FullscreenHandheld as u8 == 2);
    assert!(WindowMode::AdaptiveSplitTablet as u8 == 3);
    assert!(WindowMode::FreeformMultiWindow as u8 == 4);

    assert!(BreakpointClass::Headless as u8 == 0);
    assert!(BreakpointClass::Watch as u8 == 1);
    assert!(BreakpointClass::Compact as u8 == 2);
    assert!(BreakpointClass::Medium as u8 == 3);
    assert!(BreakpointClass::Expanded as u8 == 4);

    // 全部 #[repr(u8)] 枚举尺寸与对齐恒为 1 字节
    assert!(size_of::<CpuSchedTier>() == 1 && align_of::<CpuSchedTier>() == 1);
    assert!(size_of::<MemoryTier>() == 1 && align_of::<MemoryTier>() == 1);
    assert!(size_of::<GpuTier>() == 1 && align_of::<GpuTier>() == 1);
    assert!(size_of::<PowerTier>() == 1 && align_of::<PowerTier>() == 1);
    assert!(size_of::<ScreenTier>() == 1 && align_of::<ScreenTier>() == 1);
    assert!(size_of::<EffectsTier>() == 1 && align_of::<EffectsTier>() == 1);
    assert!(size_of::<ComputeCoupling>() == 1 && align_of::<ComputeCoupling>() == 1);
    assert!(size_of::<ShellKind>() == 1 && align_of::<ShellKind>() == 1);
    assert!(size_of::<AnimStyle>() == 1 && align_of::<AnimStyle>() == 1);
    assert!(size_of::<BlurMode>() == 1 && align_of::<BlurMode>() == 1);
    assert!(size_of::<WindowMode>() == 1 && align_of::<WindowMode>() == 1);
    assert!(size_of::<BreakpointClass>() == 1 && align_of::<BreakpointClass>() == 1);

    // 核心 C-ABI 输入输出结构体尺寸、对齐与偏移钉板
    assert!(size_of::<HardwareCaps>() == 28 && align_of::<HardwareCaps>() == 4);
    assert!(offset_of!(HardwareCaps, nr_cpus) == 0);
    assert!(offset_of!(HardwareCaps, max_cpu_capacity) == 2);
    assert!(offset_of!(HardwareCaps, is_symmetric_domains) == 4);
    assert!(offset_of!(HardwareCaps, gpu_kind) == 5);
    assert!(offset_of!(HardwareCaps, power_kind) == 6);
    assert!(offset_of!(HardwareCaps, has_display) == 7);
    assert!(offset_of!(HardwareCaps, shell_kind) == 8);
    assert!(offset_of!(HardwareCaps, ram_mib) == 12);
    assert!(offset_of!(HardwareCaps, primary_width_vp) == 16);
    assert!(offset_of!(HardwareCaps, battery_energy_mwh) == 20);
    assert!(offset_of!(HardwareCaps, panel_max_hz) == 24);
    assert!(offset_of!(HardwareCaps, panel_free_range) == 26);

    assert!(size_of::<RuntimePressure>() == 12 && align_of::<RuntimePressure>() == 1);
    assert!(offset_of!(RuntimePressure, thermal_level) == 0);
    assert!(offset_of!(RuntimePressure, battery_pct) == 1);
    assert!(offset_of!(RuntimePressure, on_ac_power) == 2);
    assert!(offset_of!(RuntimePressure, power_reserve) == 3);
    assert!(offset_of!(RuntimePressure, power_mode) == 4);
    assert!(offset_of!(RuntimePressure, mem_pressure) == 5);
    assert!(offset_of!(RuntimePressure, wake_flood_active) == 6);
    assert!(offset_of!(RuntimePressure, gpu_fault_fallback) == 7);
    assert!(offset_of!(RuntimePressure, reduce_motion) == 8);
    assert!(offset_of!(RuntimePressure, reduce_transparency) == 9);

    assert!(size_of::<TierProfile>() == 16 && align_of::<TierProfile>() == 2);
    assert!(offset_of!(TierProfile, cpu) == 0);
    assert!(offset_of!(TierProfile, memory) == 1);
    assert!(offset_of!(TierProfile, gpu) == 2);
    assert!(offset_of!(TierProfile, coupling) == 3);
    assert!(offset_of!(TierProfile, power) == 4);
    assert!(offset_of!(TierProfile, screen) == 5);
    assert!(offset_of!(TierProfile, effects) == 6);
    assert!(offset_of!(TierProfile, effects_flags) == 7);
    assert!(offset_of!(TierProfile, max_refresh_hz) == 8);
    assert!(offset_of!(TierProfile, max_cached_apps) == 10);
    assert!(offset_of!(TierProfile, slice_hz) == 12);
    assert!(offset_of!(TierProfile, _rsv) == 14);

    // 六域策略与总集合结构体尺寸与对齐钉板
    assert!(size_of::<SchedPolicy>() == 16 && align_of::<SchedPolicy>() == 4);
    assert!(size_of::<MemPolicy>() == 20 && align_of::<MemPolicy>() == 4);
    assert!(size_of::<ComputePolicy>() == 16 && align_of::<ComputePolicy>() == 2);
    assert!(size_of::<PowerPolicy>() == 16 && align_of::<PowerPolicy>() == 4);
    assert!(size_of::<ScreenPolicy>() == 16 && align_of::<ScreenPolicy>() == 2);
    assert!(size_of::<EffectsPolicy>() == 16 && align_of::<EffectsPolicy>() == 2);
    assert!(size_of::<EffectivePolicies>() == 116 && align_of::<EffectivePolicies>() == 4);
    assert!(size_of::<TierReceipt>() == 24 && align_of::<TierReceipt>() == 4);

    // 硬红线常量钉板
    assert!(WATCH_SKIN_TEMP_LIMIT_MC == 41_000);
    assert!(GENERAL_SKIN_TEMP_LIMIT_MC == 43_000);
    assert!(WATCH_SHELL_HEAP_LIMIT_KIB == 1024);
    assert!(GPU_TDR_TIMEOUT_MS == 50);
    assert!(GPU_FALLBACK_DEADLINE_MS == 60);
};

// ============================================================================
// 内部 const 辅助函数（零浮点、零 panic、全整数）
// ============================================================================

#[inline]
const fn min_u16(a: u16, b: u16) -> u16 {
    if a < b { a } else { b }
}

#[inline]
const fn min_cpu(a: CpuSchedTier, b: CpuSchedTier) -> CpuSchedTier {
    if (a as u8) < (b as u8) { a } else { b }
}

#[inline]
const fn min_mem(a: MemoryTier, b: MemoryTier) -> MemoryTier {
    if (a as u8) < (b as u8) { a } else { b }
}

#[inline]
const fn min_gpu(a: GpuTier, b: GpuTier) -> GpuTier {
    if (a as u8) < (b as u8) { a } else { b }
}

#[inline]
const fn min_effects(a: EffectsTier, b: EffectsTier) -> EffectsTier {
    if (a as u8) < (b as u8) { a } else { b }
}

#[inline]
const fn classify_power_from_energy(energy_mwh: u32) -> PowerTier {
    if energy_mwh == 0 {
        PowerTier::P0MainsServer
    } else if energy_mwh < 2_000 {
        PowerTier::P1MicroBattery
    } else if energy_mwh <= 25_000 {
        PowerTier::P2MobileBattery
    } else {
        PowerTier::P3LargeBattery
    }
}

/// C3HighMulti 的容量门：对称 8–16 核且大核 ≥ 700（A57/A72/A73 级；A76 基准 1024）。
pub const C3_MIN_CAPACITY: u16 = 700;

#[inline]
const fn classify_cpu(caps: &HardwareCaps, power: PowerTier) -> CpuSchedTier {
    let n = caps.nr_cpus;
    let cap = if caps.max_cpu_capacity > 1024 { 1024 } else { caps.max_cpu_capacity };
    let is_micro_wearable = matches!(power, PowerTier::P1MicroBattery)
        || caps.shell_kind == ShellKind::Watch as u8;

    if n == 0 {
        CpuSchedTier::C0LowSingle
    } else if n > 16 {
        CpuSchedTier::C4ServerManycore
    } else if n >= 8 && caps.is_symmetric_domains && cap >= C3_MIN_CAPACITY {
        // 阈值 700（K2 刀 d 后纠）：MIDR 真容量让 A57/A72 = 750——之前所有 QEMU 都是假 1024，
        // `>= 900` 把"8 核 A72 对称车机/盒子"踢进 C2MobileHetero（名字就不对）。A53/A55
        //（431/442）的 8 核盒子仍走 C2——容量低、保守。
        // **电池态不降档**（K3 尝试后回滚）：`CpuSchedTier` 是静态能力档——"8 核平板 = C3"
        // 是 profile_04 规格；拔线省电走 `RuntimePressure`（slack/深睡/频帽），不改能力标签。
        CpuSchedTier::C3HighMulti
    } else if !caps.is_symmetric_domains && n >= 4 {
        CpuSchedTier::C2MobileHetero
    } else if n <= 2 {
        if is_micro_wearable || (n == 2 && cap > 0 && cap <= 512) {
            CpuSchedTier::C1EfficiencySmall
        } else if n == 1 {
            CpuSchedTier::C0LowSingle
        } else if cap == 0 {
            if matches!(power, PowerTier::P0MainsServer) {
                CpuSchedTier::C0LowSingle
            } else {
                CpuSchedTier::C1EfficiencySmall
            }
        } else {
            CpuSchedTier::C2MobileHetero
        }
    } else if is_micro_wearable && cap <= 512 {
        CpuSchedTier::C1EfficiencySmall
    } else {
        CpuSchedTier::C2MobileHetero
    }
}

#[inline]
const fn classify_memory(ram_mib: u32) -> MemoryTier {
    if ram_mib < 256 {
        MemoryTier::M0Constrained
    } else if ram_mib <= 1024 {
        MemoryTier::M1Compact
    } else if ram_mib <= 4096 {
        MemoryTier::M2Standard
    } else if ram_mib <= 16384 {
        MemoryTier::M3Large
    } else {
        MemoryTier::M4Massive
    }
}

#[inline]
const fn classify_screen(caps: &HardwareCaps) -> ScreenTier {
    let shell = ShellKind::from_u8(caps.shell_kind);
    match classify_breakpoint(shell, caps.primary_width_vp, caps.has_display) {
        BreakpointClass::Headless => ScreenTier::S0Headless,
        BreakpointClass::Watch => ScreenTier::S1MicroWearable,
        BreakpointClass::Compact => ScreenTier::S2CompactHandheld,
        BreakpointClass::Medium => ScreenTier::S3MediumTablet,
        // 平板宽窗可用 Expanded 布局，硬件画像仍走平板策略。
        BreakpointClass::Expanded if matches!(shell, ShellKind::Tablet) => ScreenTier::S3MediumTablet,
        BreakpointClass::Expanded => ScreenTier::S4LargeDesktop,
    }
}

#[inline]
const fn gpu_effects_cap(gpu: GpuTier) -> EffectsTier {
    match gpu {
        GpuTier::G0None => EffectsTier::E0None,
        GpuTier::G1SwRaster | GpuTier::G2EntryGpu => EffectsTier::E2SimpleFadeSlide,
        GpuTier::G3MidGpu => EffectsTier::E3SpringFluid,
        GpuTier::G4FlagshipGpu => EffectsTier::E4LiquidGlassOptical,
    }
}

/// Spatial spring effects need both renderer support and a sufficient ceiling.
/// User preferences may only tighten this intersection.
pub const fn spring_allowed(gpu: GpuTier, ceiling: EffectsTier, reduce_motion: bool) -> bool {
    !reduce_motion && matches!(min_effects(gpu_effects_cap(gpu), ceiling),
        EffectsTier::E3SpringFluid | EffectsTier::E4LiquidGlassOptical)
}

/// Budget for the simple horizontal slide (not app open or a spring).
/// This primitive never requests more than E2 even on a richer renderer.
pub const fn page_slide_budget_ms(gpu: GpuTier, ceiling: EffectsTier) -> u16 {
    match min_effects(gpu_effects_cap(gpu), ceiling) {
        EffectsTier::E0None | EffectsTier::E1InstantCut => 0,
        _ => 160,
    }
}

#[inline]
const fn screen_effects_cap(screen: ScreenTier) -> EffectsTier {
    match screen {
        ScreenTier::S0Headless => EffectsTier::E0None,
        ScreenTier::S1MicroWearable => EffectsTier::E2SimpleFadeSlide,
        ScreenTier::S2CompactHandheld
        | ScreenTier::S3MediumTablet
        | ScreenTier::S4LargeDesktop => EffectsTier::E4LiquidGlassOptical,
    }
}

#[inline]
const fn default_cached_apps(mem: MemoryTier) -> u16 {
    match mem {
        MemoryTier::M0Constrained => 2,
        MemoryTier::M1Compact => 4,
        MemoryTier::M2Standard => 8,
        MemoryTier::M3Large => 24,
        MemoryTier::M4Massive => 48,
    }
}

#[inline]
const fn default_slice_hz(cpu: CpuSchedTier) -> u16 {
    match cpu {
        CpuSchedTier::C0LowSingle
        | CpuSchedTier::C1EfficiencySmall
        | CpuSchedTier::C2MobileHetero
        | CpuSchedTier::C4ServerManycore => 10,
        CpuSchedTier::C3HighMulti => 20,
    }
}

#[inline]
const fn base_refresh_cap(
    screen: ScreenTier,
    gpu: GpuTier,
    coupling: ComputeCoupling,
    panel_max_hz: u16,
) -> u16 {
    if matches!(screen, ScreenTier::S0Headless) || matches!(gpu, GpuTier::G0None) {
        return 0;
    }
    let tier_cap = match screen {
        ScreenTier::S0Headless => 0,
        ScreenTier::S1MicroWearable => 60,
        ScreenTier::S2CompactHandheld
        | ScreenTier::S3MediumTablet
        | ScreenTier::S4LargeDesktop => 240,
    };
    let gpu_hz_cap = match (gpu, coupling) {
        (GpuTier::G0None, _) => 0,
        (GpuTier::G1SwRaster, ComputeCoupling::WeakCpuWeakGpu) => 60,
        (GpuTier::G1SwRaster, _) => 120,
        (GpuTier::G2EntryGpu, _) => 60,
        (GpuTier::G3MidGpu, _) => 120,
        (GpuTier::G4FlagshipGpu, _) => 240,
    };
    let requested = if panel_max_hz == 0 { 60 } else { panel_max_hz };
    min_u16(requested, min_u16(tier_cap, gpu_hz_cap))
}

// ============================================================================
// 对外核心纯函数 API
// ============================================================================

/// 根据窗口逻辑宽度与外壳类型判定全平台统一响应式断点（对齐 GUI 基座标准 §3.1）。
#[inline]
pub const fn classify_breakpoint(
    shell: ShellKind,
    window_width_vp: u32,
    has_display: bool,
) -> BreakpointClass {
    if !has_display || window_width_vp == 0 {
        BreakpointClass::Headless
    } else if matches!(shell, ShellKind::Watch) {
        BreakpointClass::Watch
    } else if window_width_vp < 600 {
        BreakpointClass::Compact
    } else if window_width_vp < 840 {
        BreakpointClass::Medium
    } else {
        BreakpointClass::Expanded
    }
}

/// CPU × GPU 二维协同调度矩阵纯函数（规范 §4.2）。
///
/// 任意 `GpuTier::G0None` 恒归入 [`ComputeCoupling::Headless`]；其余按弱 CPU（`C0`/`C1`）vs
/// 强 CPU（`C2`/`C3`/`C4`）与弱/软 GPU（`G1`/`G2`）vs 中强 GPU（`G3`/`G4`）正交落入四象限。
#[inline]
pub const fn derive_compute_coupling(cpu: CpuSchedTier, gpu: GpuTier) -> ComputeCoupling {
    if matches!(gpu, GpuTier::G0None) {
        return ComputeCoupling::Headless;
    }
    let cpu_strong = (cpu as u8) >= (CpuSchedTier::C2MobileHetero as u8);
    let gpu_strong = (gpu as u8) >= (GpuTier::G3MidGpu as u8);
    match (cpu_strong, gpu_strong) {
        (false, false) => ComputeCoupling::WeakCpuWeakGpu,
        (false, true) => ComputeCoupling::WeakCpuStrongGpu,
        (true, false) => ComputeCoupling::StrongCpuWeakGpu,
        (true, true) => ComputeCoupling::StrongCpuStrongGpu,
    }
}

/// 从硬件实测能力快照 [`HardwareCaps`] 确定性计算静态基线 [`TierProfile`]。
///
/// 对全零、越界或矛盾组合输入永不 panic，执行确定性保守降级：
/// - `has_display == false` 或 `primary_width_vp == 0` 时屏幕强制 `S0Headless`；
/// - 任意 `S0Headless` 或 `G0None` 输入恒产出 `EffectsTier::E0None`、`ComputeCoupling::Headless`
///   与 `max_refresh_hz == 0`；
/// - 任意 `S1MicroWearable` 输入即使搭配 `G4FlagshipGpu`，其 `effects` 恒 `<= E2SimpleFadeSlide`。
pub const fn classify(caps: &HardwareCaps) -> TierProfile {
    let power = if caps.battery_energy_mwh > 0 {
        classify_power_from_energy(caps.battery_energy_mwh)
    } else {
        caps.power_kind
    };
    let cpu = classify_cpu(caps, power);
    let memory = classify_memory(caps.ram_mib);
    let screen = classify_screen(caps);
    let gpu = if matches!(screen, ScreenTier::S0Headless) {
        GpuTier::G0None
    } else {
        caps.gpu_kind
    };
    let coupling = derive_compute_coupling(cpu, gpu);
    let effects = min_effects(gpu_effects_cap(gpu), screen_effects_cap(screen));
    let effects_flags = if (effects as u8) <= (EffectsTier::E2SimpleFadeSlide as u8) {
        EFFECTS_FLAG_NO_BLUR
    } else {
        0
    };
    let max_refresh_hz = base_refresh_cap(screen, gpu, coupling, caps.panel_max_hz);
    let max_cached_apps = if matches!(screen, ScreenTier::S1MicroWearable) {
        min_u16(default_cached_apps(memory), 2)
    } else {
        default_cached_apps(memory)
    };
    let slice_hz = default_slice_hz(cpu);

    TierProfile {
        cpu,
        memory,
        gpu,
        coupling,
        power,
        screen,
        effects,
        effects_flags,
        max_refresh_hz,
        max_cached_apps,
        slice_hz,
        _rsv: 0,
    }
}

/// 在静态基线 [`TierProfile`] 上施加运行期压力与无障碍覆写 [`RuntimePressure`]。
///
/// **强保证不变量（单调不增律 + 幂等律 + 身份不变律）**：
/// - `eff.cpu <= base.cpu`
/// - `eff.memory <= base.memory`
/// - `eff.gpu <= base.gpu`
/// - `eff.screen <= base.screen`
/// - `eff.effects <= base.effects`
/// - `eff.max_refresh_hz <= base.max_refresh_hz`
/// - `eff.max_cached_apps <= base.max_cached_apps`
/// - `eff.slice_hz <= base.slice_hz`
/// - `eff.power == base.power`
/// - `apply_runtime_pressure(apply_runtime_pressure(base, p), p) == apply_runtime_pressure(base, p)`
pub const fn apply_runtime_pressure(
    base: TierProfile,
    pressure: &RuntimePressure,
) -> TierProfile {
    let battery_pct = if pressure.battery_pct > 100 { 100 } else { pressure.battery_pct };
    let is_watch = matches!(base.power, PowerTier::P1MicroBattery)
        || matches!(base.screen, ScreenTier::S1MicroWearable);
    // 储备派生单源（手表律 + 手机/平板电量律——见 `derive_power_reserve`）；is_watch 仍管
    // 其它穿戴分支。
    let in_power_reserve = is_watch && pressure.battery_pct <= POWER_RESERVE_PCT_WATCH
        || derive_power_reserve(base.power, pressure);

    // 1. CPU 档位单调收缩（严格 <= base.cpu）
    let cpu_cap = if pressure.thermal_level >= THERMAL_EMERGENCY {
        CpuSchedTier::C0LowSingle
    } else if in_power_reserve || pressure.thermal_level >= THERMAL_CRITICAL {
        CpuSchedTier::C1EfficiencySmall
    } else {
        CpuSchedTier::C4ServerManycore
    };
    let cpu = min_cpu(base.cpu, cpu_cap);

    // 2. 内存档位单调收缩（按压力帽投影，严格 <= base.memory 且幂等）
    let mem_cap = if in_power_reserve || pressure.mem_pressure >= MEM_PRESSURE_HIGH {
        MemoryTier::M0Constrained
    } else if pressure.mem_pressure == MEM_PRESSURE_MED {
        MemoryTier::M1Compact
    } else if pressure.mem_pressure == MEM_PRESSURE_LOW {
        MemoryTier::M3Large
    } else {
        MemoryTier::M4Massive
    };
    let memory = min_mem(base.memory, mem_cap);

    // 3. 压力只收紧资源预算，不把非穿戴外壳投影为 Watch。
    let screen = base.screen;

    // 4. GPU 档位单调收缩（无头恒 G0；50ms TDR 回落钳至 <= G1SwRaster）
    let gpu_cap = if matches!(screen, ScreenTier::S0Headless) {
        GpuTier::G0None
    } else if pressure.gpu_fault_fallback {
        GpuTier::G1SwRaster
    } else {
        GpuTier::G4FlagshipGpu
    };
    let gpu = min_gpu(base.gpu, gpu_cap);

    // 5. 协同象限重算
    let coupling = derive_compute_coupling(cpu, gpu);

    let ceiling = motion_ceiling(base.power, &RuntimePressure { power_reserve: in_power_reserve, ..*pressure });
    let effects = min_effects(
        min_effects(base.effects, gpu_effects_cap(gpu)),
        min_effects(screen_effects_cap(screen), ceiling.tier),
    );
    let mut effects_flags = base.effects_flags;
    if pressure.reduce_motion {
        effects_flags |= EFFECTS_FLAG_REDUCE_MOTION;
    }
    if pressure.reduce_transparency {
        effects_flags |= EFFECTS_FLAG_REDUCE_TRANSPARENCY;
    }
    if !ceiling.blur || (effects as u8) <= EffectsTier::E2SimpleFadeSlide as u8 {
        effects_flags |= EFFECTS_FLAG_NO_BLUR;
    }
    let max_refresh_hz = if matches!(screen, ScreenTier::S0Headless) || matches!(gpu, GpuTier::G0None) {
        0
    } else {
        min_u16(base.max_refresh_hz, ceiling.fps_cap)
    };
    let max_cached_apps = cached_apps_cap(base, pressure, memory, in_power_reserve, battery_pct);
    TierProfile {
        cpu, memory, gpu, coupling, power: base.power, screen, effects, effects_flags,
        max_refresh_hz, max_cached_apps, slice_hz: min_u16(base.slice_hz, default_slice_hz(cpu)),
        _rsv: 0,
    }
}

/// 仅系统压力施加的上限；不从 CPU 侧尚未探明的屏幕/GPU 推测用户窗口能力。
/// 对没有上报供电型号的内核，以明确的低电量输入作为移动电源线索，
/// 真实硬件投影则始终遵守已知的供电类型。穿戴设备的保底位由调用方补入。
pub const fn motion_ceiling(power: PowerTier, pressure: &RuntimePressure) -> MotionCeiling {
    let battery_pct = pressure.battery_pct;
    let in_power_reserve = derive_power_reserve(power, pressure);
    let power_mode_cap = match pressure.power_mode {
        POWER_MODE_NORMAL => EffectsTier::E4LiquidGlassOptical,
        POWER_MODE_DIM => EffectsTier::E2SimpleFadeSlide,
        POWER_MODE_AOD => EffectsTier::E1InstantCut,
        _ => EffectsTier::E0None, // POWER_MODE_OFF 及任何越界值保守熄屏
    };
    let thermal_cap = match pressure.thermal_level {
        THERMAL_NOMINAL | THERMAL_LIGHT => EffectsTier::E4LiquidGlassOptical,
        THERMAL_MODERATE => EffectsTier::E3SpringFluid,
        THERMAL_SEVERE => EffectsTier::E2SimpleFadeSlide,
        THERMAL_CRITICAL => EffectsTier::E1InstantCut,
        _ => EffectsTier::E0None, // THERMAL_EMERGENCY 及越界值保守压零
    };
    let battery_cap = if in_power_reserve {
        EffectsTier::E0None
    } else if !pressure.on_ac_power && !matches!(power, PowerTier::P0MainsServer) {
        if battery_pct <= CRITICAL_SHUTDOWN_PCT {
            EffectsTier::E1InstantCut
        } else if matches!(power, PowerTier::P1MicroBattery)
            && battery_pct <= LOW_BATTERY_PCT_MOBILE
        {
            EffectsTier::E1InstantCut
        } else if battery_pct <= LOW_BATTERY_PCT_MOBILE {
            EffectsTier::E2SimpleFadeSlide
        } else if matches!(power, PowerTier::P3LargeBattery)
            && battery_pct <= LOW_BATTERY_PCT_LARGE
        {
            EffectsTier::E3SpringFluid
        } else {
            EffectsTier::E4LiquidGlassOptical
        }
    } else {
        EffectsTier::E4LiquidGlassOptical
    };
    let mem_eff_cap = if pressure.mem_pressure >= MEM_PRESSURE_HIGH {
        EffectsTier::E1InstantCut
    } else if pressure.mem_pressure == MEM_PRESSURE_MED {
        EffectsTier::E2SimpleFadeSlide
    } else {
        EffectsTier::E4LiquidGlassOptical
    };
    let wake_cap = if pressure.wake_flood_active {
        EffectsTier::E2SimpleFadeSlide
    } else {
        EffectsTier::E4LiquidGlassOptical
    };
    let a11y_cap = if pressure.reduce_motion {
        EffectsTier::E1InstantCut
    } else {
        EffectsTier::E4LiquidGlassOptical
    };

    let mut effects = if pressure.gpu_fault_fallback {
        gpu_effects_cap(GpuTier::G1SwRaster)
    } else {
        EffectsTier::E4LiquidGlassOptical
    };
    effects = min_effects(effects, power_mode_cap);
    effects = min_effects(effects, thermal_cap);
    effects = min_effects(effects, battery_cap);
    effects = min_effects(effects, mem_eff_cap);
    effects = min_effects(effects, wake_cap);
    effects = min_effects(effects, a11y_cap);

    let blur = !pressure.reduce_transparency && (effects as u8) > EffectsTier::E2SimpleFadeSlide as u8;
    let mut hz_cap: u16 = 240;
    if pressure.power_mode >= POWER_MODE_OFF || pressure.thermal_level >= THERMAL_EMERGENCY {
        hz_cap = 0;
    } else {
        if pressure.power_mode == POWER_MODE_AOD {
            hz_cap = min_u16(hz_cap, 1);
        } else if pressure.power_mode == POWER_MODE_DIM {
            hz_cap = min_u16(hz_cap, 30);
        }
        if in_power_reserve {
            hz_cap = min_u16(hz_cap, 30);
        }
        if pressure.gpu_fault_fallback {
            hz_cap = min_u16(hz_cap, 60);
        }
        if pressure.thermal_level == THERMAL_CRITICAL {
            hz_cap = min_u16(hz_cap, 30);
        } else if pressure.thermal_level >= THERMAL_MODERATE {
            hz_cap = min_u16(hz_cap, 60);
        }
        if !pressure.on_ac_power && !matches!(power, PowerTier::P0MainsServer) {
            if battery_pct <= POWER_RESERVE_PCT_WATCH {
                hz_cap = min_u16(hz_cap, 30);
            } else if battery_pct <= LOW_BATTERY_PCT_MOBILE {
                hz_cap = min_u16(hz_cap, 60);
            }
        }
        if pressure.wake_flood_active {
            hz_cap = min_u16(hz_cap, 60);
        }
    }
    MotionCeiling { tier: effects, fps_cap: hz_cap, blur }
}

const fn cached_apps_cap(
    base: TierProfile, pressure: &RuntimePressure, memory: MemoryTier,
    in_power_reserve: bool, battery_pct: u8,
) -> u16 {
    let screen = base.screen;
    let mut apps_cap = default_cached_apps(memory);
    if in_power_reserve || pressure.thermal_level >= THERMAL_CRITICAL {
        apps_cap = 0;
    } else {
        if pressure.mem_pressure >= MEM_PRESSURE_HIGH {
            apps_cap = min_u16(apps_cap, 1);
        } else if pressure.mem_pressure == MEM_PRESSURE_MED {
            apps_cap = min_u16(apps_cap, 2);
        } else if pressure.mem_pressure == MEM_PRESSURE_LOW {
            apps_cap = min_u16(apps_cap, 12);
        }
        if pressure.thermal_level == THERMAL_SEVERE {
            apps_cap = min_u16(apps_cap, 4);
        }
        if pressure.wake_flood_active {
            apps_cap = min_u16(apps_cap, 2);
        }
        if !pressure.on_ac_power
            && !matches!(base.power, PowerTier::P0MainsServer)
            && battery_pct <= LOW_BATTERY_PCT_MOBILE
        {
            apps_cap = min_u16(apps_cap, 2);
        }
        if matches!(screen, ScreenTier::S1MicroWearable) {
            apps_cap = min_u16(apps_cap, 2);
        }
    }
    min_u16(base.max_cached_apps, apps_cap)
}

/// 按主显示能力分级，按当前窗口内容宽度判定断点；没有窗口度量时传主显示宽度。
/// 主显示缺失或宽度为零时，窗口度量不能激活图形策略。
pub const fn derive_policies_for_window(
    caps: &HardwareCaps,
    window_width_vp: u32,
    pressure: &RuntimePressure,
) -> EffectivePolicies {
    let profile = classify(caps);
    let displayed = !matches!(profile.screen, ScreenTier::S0Headless);
    let shell = if displayed { ShellKind::from_u8(caps.shell_kind) } else { ShellKind::None };
    let breakpoint = classify_breakpoint(shell, window_width_vp, displayed);
    project_policies(profile, pressure, shell, breakpoint)
}

/// 兼容仅持有画像的调用方：外壳和断点均为档位默认值。
/// 有原始度量的图形调用方应使用 [`derive_policies_for_window`]。
pub const fn derive_policies(
    profile: TierProfile,
    pressure: &RuntimePressure,
) -> EffectivePolicies {
    let (shell, breakpoint) = match profile.screen {
        ScreenTier::S0Headless => (ShellKind::None, BreakpointClass::Headless),
        ScreenTier::S1MicroWearable => (ShellKind::Watch, BreakpointClass::Watch),
        ScreenTier::S2CompactHandheld => (ShellKind::Phone, BreakpointClass::Compact),
        ScreenTier::S3MediumTablet => (ShellKind::Tablet, BreakpointClass::Medium),
        ScreenTier::S4LargeDesktop => (ShellKind::Desktop, BreakpointClass::Expanded),
    };
    project_policies(profile, pressure, shell, breakpoint)
}

const fn project_policies(
    profile: TierProfile,
    pressure: &RuntimePressure,
    shell: ShellKind,
    breakpoint: BreakpointClass,
) -> EffectivePolicies {
    let eff = apply_runtime_pressure(profile, pressure);
    let battery_pct = if pressure.battery_pct > 100 { 100 } else { pressure.battery_pct };
    let is_watch = matches!(eff.power, PowerTier::P1MicroBattery)
        || matches!(eff.screen, ScreenTier::S1MicroWearable);
    // 储备派生单源（手表律 + 手机/平板电量律——见 `derive_power_reserve`）；is_watch 仍管
    // 其它穿戴分支。
    let in_power_reserve = is_watch && pressure.battery_pct <= POWER_RESERVE_PCT_WATCH
        || derive_power_reserve(profile.power, pressure);
    // 有屏保底沿用严格预算，但不以此推断外壳。
    let reserve_display = in_power_reserve && !matches!(eff.screen, ScreenTier::S0Headless);
    let screen_off = pressure.power_mode >= POWER_MODE_OFF;
    let on_battery = !pressure.on_ac_power && !matches!(eff.power, PowerTier::P0MainsServer);

    // ---- 1. 调度策略 ----
    let (base_u_slack, base_bg_slack) = match eff.cpu {
        CpuSchedTier::C0LowSingle => (10_000u32, 20_000u32),
        CpuSchedTier::C1EfficiencySmall => (100_000u32, 1_000_000u32),
        CpuSchedTier::C2MobileHetero => (15_000u32, 200_000u32),
        CpuSchedTier::C3HighMulti => {
            if on_battery { (5_000u32, 100_000u32) } else { (3_000u32, 50_000u32) }
        }
        CpuSchedTier::C4ServerManycore => (500u32, 1_000u32),
    };
    let slack_mul = if screen_off && on_battery { 2u32 } else { 1u32 };
    let sched = SchedPolicy {
        timer_slack_utility_us: base_u_slack.saturating_mul(slack_mul),
        timer_slack_bg_us: base_bg_slack.saturating_mul(slack_mul),
        slice_hz: eff.slice_hz,
        eas_hetero_enabled: matches!(eff.cpu, CpuSchedTier::C2MobileHetero),
        ai_advisor_enabled: (eff.cpu as u8) >= (CpuSchedTier::C2MobileHetero as u8)
            && !in_power_reserve
            && pressure.thermal_level < THERMAL_CRITICAL,
        fair_band_strict_bg: matches!(
            eff.cpu,
            CpuSchedTier::C1EfficiencySmall | CpuSchedTier::C2MobileHetero
        ) || pressure.wake_flood_active
            || pressure.thermal_level >= THERMAL_SEVERE
            || in_power_reserve,
        aggressive_deep_idle: matches!(eff.cpu, CpuSchedTier::C1EfficiencySmall)
            || is_watch
            || reserve_display
            || (on_battery && (screen_off || battery_pct <= LOW_BATTERY_PCT_MOBILE)),
        prefer_tail_latency_guard: matches!(eff.cpu, CpuSchedTier::C4ServerManycore),
        _pad: 0,
    };

    // ---- 2. 内存与缓存策略 ----
    let shell_heap_limit_kib = if matches!(eff.screen, ScreenTier::S0Headless) {
        0
    } else if is_watch {
        WATCH_SHELL_HEAP_LIMIT_KIB
    } else {
        match eff.memory {
            MemoryTier::M0Constrained => WATCH_SHELL_HEAP_LIMIT_KIB,
            MemoryTier::M1Compact => 2048,
            MemoryTier::M2Standard => 4096,
            MemoryTier::M3Large => 8192,
            MemoryTier::M4Massive => 16384,
        }
    };

    let base_tex_kib = if matches!(eff.screen, ScreenTier::S0Headless)
        || matches!(eff.gpu, GpuTier::G0None)
        || in_power_reserve
    {
        0
    } else if is_watch {
        2048
    } else {
        match eff.memory {
            MemoryTier::M0Constrained => 2048,
            MemoryTier::M1Compact => 8192,
            MemoryTier::M2Standard => 32768,
            MemoryTier::M3Large => 131072,
            MemoryTier::M4Massive => 524288,
        }
    };
    let texture_cache_limit_kib = if pressure.mem_pressure >= MEM_PRESSURE_HIGH {
        base_tex_kib / 4
    } else if pressure.mem_pressure == MEM_PRESSURE_MED {
        base_tex_kib / 2
    } else {
        base_tex_kib
    };

    let max_tombstones = match eff.memory {
        MemoryTier::M0Constrained => 8,
        MemoryTier::M1Compact => 12,
        MemoryTier::M2Standard => 24,
        MemoryTier::M3Large => 48,
        MemoryTier::M4Massive => 64,
    };
    let amgrad_debounce_ms = if pressure.mem_pressure >= MEM_PRESSURE_MED
        || in_power_reserve
        || (matches!(eff.memory, MemoryTier::M0Constrained)
            && pressure.mem_pressure >= MEM_PRESSURE_LOW)
    {
        MEM_DEBOUNCE_TIGHT_MS
    } else {
        MEM_DEBOUNCE_NORMAL_MS
    };
    let zram_cap_pct = match eff.memory {
        MemoryTier::M0Constrained => 0,
        MemoryTier::M1Compact | MemoryTier::M2Standard | MemoryTier::M3Large => 25,
        MemoryTier::M4Massive => {
            if matches!(eff.power, PowerTier::P0MainsServer) { 0 } else { 15 }
        }
    };
    let prefer_qos_throttle_over_freeze = (matches!(
        eff.power,
        PowerTier::P0MainsServer | PowerTier::P3LargeBattery
    ) || matches!(
        eff.screen,
        ScreenTier::S3MediumTablet | ScreenTier::S4LargeDesktop
    )) && !is_watch
        && !in_power_reserve
        && pressure.thermal_level < THERMAL_CRITICAL
        && pressure.mem_pressure < MEM_PRESSURE_HIGH;

    let mem = MemPolicy {
        shell_heap_limit_kib,
        texture_cache_limit_kib,
        max_cached_apps: eff.max_cached_apps,
        max_tombstones,
        amgrad_debounce_ms,
        zram_cap_pct,
        aggressive_discardable: matches!(eff.memory, MemoryTier::M0Constrained)
            || pressure.mem_pressure >= MEM_PRESSURE_MED
            || in_power_reserve,
        forbid_wallpaper_preblur_cache: matches!(eff.memory, MemoryTier::M0Constrained)
            || is_watch
            || matches!(eff.screen, ScreenTier::S0Headless)
            || matches!(eff.gpu, GpuTier::G0None)
            || pressure.gpu_fault_fallback
            || in_power_reserve,
        prefer_qos_throttle_over_freeze,
        dynamic_multibank_meta: (eff.memory as u8) >= (MemoryTier::M2Standard as u8),
        _pad: 0,
    };

    // ---- 3. CPU × GPU 协同策略 ----
    let gpu_fault_active = pressure.gpu_fault_fallback && !matches!(eff.gpu, GpuTier::G0None);
    let (tile_raster_workers, edf_gfx_budget_pct, damage_rect_limit, cpu_record_budget_us) =
        match eff.coupling {
            ComputeCoupling::Headless => (0, 0, 0, 0),
            ComputeCoupling::WeakCpuWeakGpu => (1, 20, 8, 12_000),
            ComputeCoupling::WeakCpuStrongGpu => (0, 25, 16, 4_000),
            ComputeCoupling::StrongCpuWeakGpu => (4, 30, 16, 10_800),
            ComputeCoupling::StrongCpuStrongGpu => (0, 35, 32, 2_000),
        };
    let is_hw_gpu = (eff.gpu as u8) >= (GpuTier::G2EntryGpu as u8);
    let compute = ComputePolicy {
        coupling: eff.coupling,
        tile_raster_workers,
        edf_gfx_budget_pct,
        damage_rect_limit,
        gpu_tdr_timeout_ms: if is_hw_gpu { GPU_TDR_TIMEOUT_MS } else { 0 },
        fallback_deadline_ms: if matches!(eff.coupling, ComputeCoupling::Headless) {
            0
        } else {
            GPU_FALLBACK_DEADLINE_MS
        },
        cpu_record_budget_us,
        use_neon_sw_raster: matches!(eff.gpu, GpuTier::G1SwRaster) || gpu_fault_active,
        gpu_offload_blur_sdf: matches!(
            eff.coupling,
            ComputeCoupling::WeakCpuStrongGpu | ComputeCoupling::StrongCpuStrongGpu
        ) && !gpu_fault_active,
        frame_token_edf_chain: matches!(eff.coupling, ComputeCoupling::StrongCpuStrongGpu),
        dual_domain_adpf: matches!(eff.coupling, ComputeCoupling::StrongCpuStrongGpu),
        gpu_fault_fallback_active: gpu_fault_active,
        _pad: 0,
    };

    // ---- 4. 电源与温控策略 ----
    let skin_temp_limit_mc = if is_watch || reserve_display {
        WATCH_SKIN_TEMP_LIMIT_MC
    } else {
        GENERAL_SKIN_TEMP_LIMIT_MC
    };
    let s3_delay_ms = match eff.power {
        PowerTier::P0MainsServer => u32::MAX,
        PowerTier::P1MicroBattery => 0,
        PowerTier::P2MobileBattery => 3_000,
        PowerTier::P3LargeBattery => {
            if pressure.on_ac_power { 300_000 } else { 5_000 }
        }
    };
    let wake_flood_limit_per_min = match eff.power {
        PowerTier::P0MainsServer => 0,
        PowerTier::P1MicroBattery => WAKE_FLOOD_THRESHOLD_WATCH_PER_MIN,
        PowerTier::P2MobileBattery | PowerTier::P3LargeBattery => WAKE_FLOOD_THRESHOLD_PER_MIN,
    };
    let bypass_charge_soc_pct = match eff.power {
        PowerTier::P2MobileBattery | PowerTier::P3LargeBattery => 80,
        PowerTier::P0MainsServer | PowerTier::P1MicroBattery => 0,
    };
    let has_battery = !matches!(eff.power, PowerTier::P0MainsServer);
    let power = PowerPolicy {
        skin_temp_limit_mc,
        s3_delay_ms,
        wake_flood_limit_per_min,
        bypass_charge_soc_pct,
        power_reserve_active: in_power_reserve,
        screen_off_zero_poll: has_battery,
        allow_s3_deep_sleep: has_battery,
        jeita_enabled: has_battery,
        freeze_bg_strict: is_watch
            || in_power_reserve
            || pressure.thermal_level >= THERMAL_CRITICAL
            || (matches!(eff.power, PowerTier::P2MobileBattery)
                && (pressure.wake_flood_active
                    || pressure.thermal_level >= THERMAL_SEVERE
                    || (on_battery && battery_pct <= LOW_BATTERY_PCT_MOBILE))),
    };

    // ---- 5. 屏幕与窗口策略 ----
    let (window_mode, max_windows, free_range_vrr, aod_supported) = match shell {
        ShellKind::None => (WindowMode::Headless, 0, false, false),
        ShellKind::Watch => (WindowMode::SingleFocusWearable, 1, false, true),
        ShellKind::Phone => (WindowMode::FullscreenHandheld, 1, false, true),
        ShellKind::Tablet => (WindowMode::AdaptiveSplitTablet, 4, true, true),
        ShellKind::Desktop => (WindowMode::FreeformMultiWindow, DESKTOP_WINDOWS_UNLIMITED, true, false),
    };
    let min_refresh_hz = if eff.max_refresh_hz == 0 {
        0
    } else if pressure.power_mode == POWER_MODE_AOD || aod_supported {
        1
    } else if eff.max_refresh_hz >= 48 && free_range_vrr {
        48
    } else {
        min_u16(30, eff.max_refresh_hz)
    };
    let screen = ScreenPolicy {
        tier: eff.screen,
        shell,
        window_mode,
        breakpoint,
        max_refresh_hz: eff.max_refresh_hz,
        min_refresh_hz,
        max_windows: if reserve_display { min_u16(1, max_windows) } else { max_windows },
        free_range_vrr,
        aod_supported,
        forbid_phone_55pt_mask: !matches!(shell, ShellKind::Phone | ShellKind::Tablet),
        zero_safe_insets_decorated: matches!(shell, ShellKind::Desktop),
        suspend_bg_redraw_on_off: !matches!(eff.screen, ScreenTier::S0Headless),
        _pad: 0,
    };

    // ---- 6. 特效与动画策略 ----
    let reduce_motion =
        (eff.effects_flags & EFFECTS_FLAG_REDUCE_MOTION) != 0 || pressure.reduce_motion;
    let reduce_transparency = (eff.effects_flags & EFFECTS_FLAG_REDUCE_TRANSPARENCY) != 0
        || pressure.reduce_transparency;
    let no_blur = (eff.effects_flags & EFFECTS_FLAG_NO_BLUR) != 0 || reduce_transparency;

    let anim_style = match eff.effects {
        EffectsTier::E0None => AnimStyle::None,
        EffectsTier::E1InstantCut => AnimStyle::InstantCut,
        EffectsTier::E2SimpleFadeSlide => AnimStyle::SimpleFadeSlide,
        EffectsTier::E3SpringFluid => AnimStyle::SpringFluid,
        EffectsTier::E4LiquidGlassOptical => AnimStyle::LiquidGlassOptical,
    };
    let blur_mode = if reduce_transparency || (eff.effects as u8) <= (EffectsTier::E1InstantCut as u8)
    {
        BlurMode::None
    } else if matches!(eff.effects, EffectsTier::E2SimpleFadeSlide) || no_blur {
        BlurMode::TranslucentScrim
    } else if matches!(eff.effects, EffectsTier::E3SpringFluid) {
        BlurMode::SinglePassCached
    } else {
        BlurMode::DualKawaseOptical
    };
    let glass_passes = match blur_mode {
        BlurMode::None | BlurMode::TranslucentScrim => 0,
        BlurMode::SinglePassCached => 1,
        BlurMode::DualKawaseOptical => 6,
    };
    let shadow_layers = match eff.effects {
        EffectsTier::E0None | EffectsTier::E1InstantCut => 0,
        EffectsTier::E2SimpleFadeSlide => 1,
        EffectsTier::E3SpringFluid | EffectsTier::E4LiquidGlassOptical => 2,
    };
    let transition_duration_ms = transition_cap_ms(eff.effects);
    let effects = EffectsPolicy {
        tier: eff.effects,
        app_launch: anim_style,
        app_exit: anim_style,
        page_transition: anim_style,
        recents_cards: anim_style,
        blur_mode,
        shadow_layers,
        glass_passes,
        spring_physics: spring_allowed(eff.gpu, eff.effects, reduce_motion),
        edge_refraction: matches!(eff.effects, EffectsTier::E4LiquidGlassOptical)
            && !reduce_transparency
            && !no_blur,
        light_field_ripple: matches!(eff.effects, EffectsTier::E4LiquidGlassOptical)
            && !reduce_motion
            && !reduce_transparency,
        flags: eff.effects_flags,
        target_fps_cap: eff.max_refresh_hz,
        transition_duration_ms,
    };

    EffectivePolicies { profile: eff, sched, mem, compute, power, screen, effects }
}

// ============================================================================
// 宿主机全面单测（>= 24 条）
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_word_validates_format_and_bounds_every_device_plan() {
        for bad in [0, 1, 2 << 24, (1 << 24) | 0x1000, (1 << 24) | 0x500, (1 << 24) | 241] {
            assert!(MotionCeiling::from_word(bad).is_none());
        }
        for hw in [caps_server_headless(), caps_watch(), caps_sd660_phone(), caps_tablet(), caps_flagship_pc()] {
            let base = classify(&hw);
            for thermal_level in 0..=5 {
                for power_mode in 0..=3 {
                    for mem_pressure in 0..=3 {
                        for battery_pct in [1, 5, 10, 100] {
                            let p = RuntimePressure { thermal_level, power_mode, mem_pressure, battery_pct,
                                ..RuntimePressure::nominal() };
                            let fx = derive_policies(base, &p).effects;
                            let c = motion_ceiling(base.power, &p);
                            assert_eq!(MotionCeiling::from_word(c.to_word()), Some(c));
                            assert!(fx.tier <= c.tier && fx.target_fps_cap <= c.fps_cap);
                            if !c.blur { assert_eq!(fx.glass_passes, 0); }
                            if power_mode == POWER_MODE_OFF { assert_eq!(c.to_word(), 1 << 24); }
                        }
                    }
                }
            }
        }
        let p = RuntimePressure::nominal();
        let q = RuntimePressure { thermal_level: 1, battery_pct: 92, ..p };
        assert_eq!(motion_ceiling(PowerTier::P2MobileBattery, &p).to_word(),
                   motion_ceiling(PowerTier::P2MobileBattery, &q).to_word());
    }

    fn caps_server_headless() -> HardwareCaps {
        HardwareCaps {
            nr_cpus: 32,
            max_cpu_capacity: 1024,
            is_symmetric_domains: true,
            gpu_kind: GpuTier::G0None,
            power_kind: PowerTier::P0MainsServer,
            has_display: false,
            shell_kind: ShellKind::None as u8,
            _pad0: 0,
            ram_mib: 65_536,
            primary_width_vp: 0,
            battery_energy_mwh: 0,
            panel_max_hz: 0,
            panel_free_range: false,
            _pad1: 0,
        }
    }

    // ── G5 刀 3：ShellKind::infer——从硬件推形态 ─────────────────────────────────

    fn caps_infer(shell: ShellKind, w: u32, power: PowerTier, display: bool) -> HardwareCaps {
        HardwareCaps {
            nr_cpus: 8,
            max_cpu_capacity: 1024,
            is_symmetric_domains: false,
            gpu_kind: GpuTier::G2EntryGpu,
            power_kind: power,
            has_display: display,
            shell_kind: shell as u8,
            _pad0: 0,
            ram_mib: 8192,
            primary_width_vp: w,
            battery_energy_mwh: 20_000,
            panel_max_hz: 120,
            panel_free_range: true,
            _pad1: 0,
        }
    }

    #[test]
    fn shell_kind_infer_by_width_when_undeclared() {
        let f = |w: u32, p: PowerTier| ShellKind::infer(&caps_infer(ShellKind::None, w, p, true));
        assert_eq!(f(0, PowerTier::P2MobileBattery), ShellKind::None, "vp 宽 0 = 无形态");
        assert_eq!(f(360, PowerTier::P2MobileBattery), ShellKind::Phone, "<600 手机");
        assert_eq!(f(599, PowerTier::P2MobileBattery), ShellKind::Phone);
        assert_eq!(f(600, PowerTier::P3LargeBattery), ShellKind::Tablet, "≥600 平板（sw600dp）");
        assert_eq!(f(839, PowerTier::P3LargeBattery), ShellKind::Tablet);
        // ≥840：市电 → Desktop；电池 → Tablet
        assert_eq!(f(840, PowerTier::P0MainsServer), ShellKind::Desktop, "市电大屏 = 桌面");
        assert_eq!(f(1280, PowerTier::P3LargeBattery), ShellKind::Tablet, "电池大屏 = 大屏平板");
        assert_eq!(f(1920, PowerTier::P0MainsServer), ShellKind::Desktop);
    }

    #[test]
    fn shell_kind_infer_trusts_declaration_over_width() {
        // 壳声明优先：横屏 1280vp 的平板壳不会被误判桌面；手表壳即使 vp 宽异常也信
        assert_eq!(ShellKind::infer(&caps_infer(ShellKind::Tablet, 1280, PowerTier::P0MainsServer, true)), ShellKind::Tablet, "声明 Tablet 信——哪怕市电+1280");
        assert_eq!(ShellKind::infer(&caps_infer(ShellKind::Phone, 900, PowerTier::P3LargeBattery, true)), ShellKind::Phone, "声明 Phone 信——哪怕 900vp");
        assert_eq!(ShellKind::infer(&caps_infer(ShellKind::Watch, 400, PowerTier::P1MicroBattery, true)), ShellKind::Watch);
        assert_eq!(ShellKind::infer(&caps_infer(ShellKind::Desktop, 600, PowerTier::P3LargeBattery, true)), ShellKind::Desktop, "声明 Desktop 信——哪怕 600vp");
        // 但 headless 压过一切
        assert_eq!(ShellKind::infer(&caps_infer(ShellKind::Phone, 400, PowerTier::P2MobileBattery, false)), ShellKind::None, "无显示 = None，声明也不算");
    }

    #[test]
    fn shell_kind_infer_agrees_with_screen_tier_where_unambiguous() {
        // 未声明时，infer 与 classify_screen 在 Compact/Medium/Expanded-市电 三段一致
        for (w, p, sk, st) in [
            (400u32, PowerTier::P2MobileBattery, ShellKind::Phone, ScreenTier::S2CompactHandheld),
            (700, PowerTier::P3LargeBattery, ShellKind::Tablet, ScreenTier::S3MediumTablet),
            (1000, PowerTier::P0MainsServer, ShellKind::Desktop, ScreenTier::S4LargeDesktop),
        ] {
            let c = caps_infer(ShellKind::None, w, p, true);
            assert_eq!(ShellKind::infer(&c), sk, "w={w}");
            assert_eq!(classify(&c).screen, st, "w={w} 的 ScreenTier");
        }
        // 电池大屏：infer 说 Tablet，classify_screen 说 S4LargeDesktop——两者在此**不**一致，
        // 是设计：渲染分级看像素域（1280vp 要桌面级的资源预算），形态看交互（还是触摸）。
        let c = caps_infer(ShellKind::None, 1280, PowerTier::P3LargeBattery, true);
        assert_eq!(ShellKind::infer(&c), ShellKind::Tablet);
        assert_eq!(classify(&c).screen, ScreenTier::S4LargeDesktop, "渲染分级仍 S4");
    }

    fn caps_watch() -> HardwareCaps {
        HardwareCaps {
            nr_cpus: 2,
            max_cpu_capacity: 300,
            is_symmetric_domains: true,
            gpu_kind: GpuTier::G2EntryGpu,
            power_kind: PowerTier::P1MicroBattery,
            has_display: true,
            shell_kind: ShellKind::Watch as u8,
            _pad0: 0,
            ram_mib: 192,
            primary_width_vp: 280,
            battery_energy_mwh: 1_500,
            panel_max_hz: 60,
            panel_free_range: false,
            _pad1: 0,
        }
    }

    fn caps_sd660_phone() -> HardwareCaps {
        HardwareCaps {
            nr_cpus: 8,
            max_cpu_capacity: 1024,
            is_symmetric_domains: false,
            gpu_kind: GpuTier::G3MidGpu,
            power_kind: PowerTier::P2MobileBattery,
            has_display: true,
            shell_kind: ShellKind::Phone as u8,
            _pad0: 0,
            ram_mib: 4_096,
            primary_width_vp: 360,
            battery_energy_mwh: 12_000,
            panel_max_hz: 120,
            panel_free_range: false,
            _pad1: 0,
        }
    }

    fn caps_tablet() -> HardwareCaps {
        HardwareCaps {
            nr_cpus: 8,
            max_cpu_capacity: 1024,
            is_symmetric_domains: true,
            gpu_kind: GpuTier::G4FlagshipGpu,
            power_kind: PowerTier::P3LargeBattery,
            has_display: true,
            shell_kind: ShellKind::Tablet as u8,
            _pad0: 0,
            ram_mib: 8_192,
            primary_width_vp: 768,
            battery_energy_mwh: 35_000,
            panel_max_hz: 120,
            panel_free_range: true,
            _pad1: 0,
        }
    }

    fn caps_flagship_pc() -> HardwareCaps {
        HardwareCaps {
            nr_cpus: 16,
            max_cpu_capacity: 1024,
            is_symmetric_domains: true,
            gpu_kind: GpuTier::G4FlagshipGpu,
            power_kind: PowerTier::P3LargeBattery,
            has_display: true,
            shell_kind: ShellKind::Desktop as u8,
            _pad0: 0,
            ram_mib: 32_768,
            primary_width_vp: 1440,
            battery_energy_mwh: 70_000,
            panel_max_hz: 240,
            panel_free_range: true,
            _pad1: 0,
        }
    }

    // ---- 1–5：五形态典型硬件画像 ----

    #[test]
    fn spring_gate_intersects_backend_ceiling_and_preference() {
        for (g, gpu) in [GpuTier::G0None, GpuTier::G1SwRaster, GpuTier::G2EntryGpu,
                         GpuTier::G3MidGpu, GpuTier::G4FlagshipGpu].into_iter().enumerate() {
            for (e, ceiling) in [EffectsTier::E0None, EffectsTier::E1InstantCut,
                EffectsTier::E2SimpleFadeSlide, EffectsTier::E3SpringFluid,
                EffectsTier::E4LiquidGlassOptical].into_iter().enumerate() {
                for reduced in [true, false] {
                    assert_eq!(spring_allowed(gpu, ceiling, reduced), g >= 3 && e >= 3 && !reduced);
                }
            }
        }
    }

    #[test]
    fn profile_01_server_headless() {
        let p = classify(&caps_server_headless());
        assert_eq!(p.cpu, CpuSchedTier::C4ServerManycore);
        assert_eq!(p.memory, MemoryTier::M4Massive);
        assert_eq!(p.gpu, GpuTier::G0None);
        assert_eq!(p.coupling, ComputeCoupling::Headless);
        assert_eq!(p.power, PowerTier::P0MainsServer);
        assert_eq!(p.screen, ScreenTier::S0Headless);
        assert_eq!(p.effects, EffectsTier::E0None);
        assert_eq!(p.max_refresh_hz, 0);
        assert_eq!(p.slice_hz, 10);

        let pol = derive_policies(p, &RuntimePressure::nominal());
        assert!(pol.sched.prefer_tail_latency_guard);
        assert!(!pol.sched.eas_hetero_enabled);
        assert_eq!(pol.mem.shell_heap_limit_kib, 0);
        assert_eq!(pol.mem.texture_cache_limit_kib, 0);
        assert_eq!(pol.compute.tile_raster_workers, 0);
        assert_eq!(pol.compute.gpu_tdr_timeout_ms, 0);
        assert!(!pol.power.allow_s3_deep_sleep);
        assert!(!pol.power.jeita_enabled);
        assert_eq!(pol.screen.window_mode, WindowMode::Headless);
        assert_eq!(pol.effects.app_launch, AnimStyle::None);
        assert_eq!(pol.effects.blur_mode, BlurMode::None);
        assert_eq!(pol.effects.glass_passes, 0);
    }

    #[test]
    fn profile_02_watch_wearable() {
        let p = classify(&caps_watch());
        assert_eq!(p.cpu, CpuSchedTier::C1EfficiencySmall);
        assert_eq!(p.memory, MemoryTier::M0Constrained);
        assert_eq!(p.gpu, GpuTier::G2EntryGpu);
        assert_eq!(p.coupling, ComputeCoupling::WeakCpuWeakGpu);
        assert_eq!(p.power, PowerTier::P1MicroBattery);
        assert_eq!(p.screen, ScreenTier::S1MicroWearable);
        assert_eq!(p.effects, EffectsTier::E2SimpleFadeSlide);
        assert_eq!(p.max_refresh_hz, 60);
        assert!(p.max_cached_apps <= 2);

        let pol = derive_policies(p, &RuntimePressure::nominal());
        assert!(!pol.sched.ai_advisor_enabled);
        assert!(pol.sched.aggressive_deep_idle);
        assert!(pol.mem.shell_heap_limit_kib <= WATCH_SHELL_HEAP_LIMIT_KIB);
        assert!(pol.mem.texture_cache_limit_kib <= 2048);
        assert!(pol.mem.forbid_wallpaper_preblur_cache);
        assert_eq!(pol.power.skin_temp_limit_mc, WATCH_SKIN_TEMP_LIMIT_MC);
        assert_eq!(pol.power.s3_delay_ms, 0);
        assert!(pol.power.screen_off_zero_poll);
        assert_eq!(pol.screen.shell, ShellKind::Watch);
        assert_eq!(pol.screen.window_mode, WindowMode::SingleFocusWearable);
        assert!(pol.screen.forbid_phone_55pt_mask);
        assert_eq!(pol.effects.blur_mode, BlurMode::TranslucentScrim);
        assert_eq!(pol.effects.glass_passes, 0);
        assert!(!pol.effects.spring_physics);
    }

    #[test]
    fn profile_03_sd660_phone() {
        let p = classify(&caps_sd660_phone());
        assert_eq!(p.cpu, CpuSchedTier::C2MobileHetero);
        assert_eq!(p.memory, MemoryTier::M2Standard);
        assert_eq!(p.gpu, GpuTier::G3MidGpu);
        assert_eq!(p.coupling, ComputeCoupling::StrongCpuStrongGpu);
        assert_eq!(p.power, PowerTier::P2MobileBattery);
        assert_eq!(p.screen, ScreenTier::S2CompactHandheld);
        assert_eq!(p.effects, EffectsTier::E3SpringFluid);
        assert_eq!(p.max_refresh_hz, 120);
        assert_eq!(p.max_cached_apps, 8);

        let pol = derive_policies(p, &RuntimePressure::nominal());
        assert!(pol.sched.eas_hetero_enabled);
        assert!(pol.sched.ai_advisor_enabled);
        assert_eq!(pol.mem.shell_heap_limit_kib, 4096);
        assert_eq!(pol.mem.texture_cache_limit_kib, 32768);
        assert!(pol.compute.frame_token_edf_chain);
        assert!(pol.compute.dual_domain_adpf);
        assert_eq!(pol.compute.gpu_tdr_timeout_ms, GPU_TDR_TIMEOUT_MS);
        assert_eq!(pol.power.skin_temp_limit_mc, GENERAL_SKIN_TEMP_LIMIT_MC);
        assert_eq!(pol.power.bypass_charge_soc_pct, 80);
        assert_eq!(pol.effects.app_launch, AnimStyle::SpringFluid);
        assert_eq!(pol.effects.blur_mode, BlurMode::SinglePassCached);
        assert_eq!(pol.effects.glass_passes, 1);
        assert!(pol.effects.spring_physics);
        assert!(!pol.effects.edge_refraction);
    }

    // ── K2 刀 d 后纠：MIDR 真容量（A72=750）下 C3 门要放水到 700 ─────────────────────
    // ── K3 电源闭环：储备派生——手机/平板电量进 SchedPolicy（此前只有手表）──────────
    #[test]
    fn derive_power_reserve_by_power_tier_and_ac() {
        let p = |pct: u8, ac: bool, force: bool| RuntimePressure {
            battery_pct: pct, on_ac_power: ac, power_reserve: force, ..RuntimePressure::nominal()
        };
        // 市电永不触发（哪怕 0%——没有电池）
        assert!(!derive_power_reserve(PowerTier::P0MainsServer, &p(0, false, false)));
        // 手机：电池态 ≤15 触发，16 不触发；插电不触发（边充边用）
        assert!(derive_power_reserve(PowerTier::P2MobileBattery, &p(15, false, false)));
        assert!(!derive_power_reserve(PowerTier::P2MobileBattery, &p(16, false, false)));
        assert!(!derive_power_reserve(PowerTier::P2MobileBattery, &p(5, true, false)));
        // 大电池：≤10
        assert!(derive_power_reserve(PowerTier::P3LargeBattery, &p(10, false, false)));
        assert!(!derive_power_reserve(PowerTier::P3LargeBattery, &p(11, false, false)));
        // 手表：≤5（旧律不变）
        assert!(derive_power_reserve(PowerTier::P1MicroBattery, &p(5, false, false)));
        assert!(!derive_power_reserve(PowerTier::P1MicroBattery, &p(6, false, false)));
        // 显式位优先于一切（含市电）
        assert!(derive_power_reserve(PowerTier::P0MainsServer, &p(100, true, true)));
        // 钳 100：>100 当 100
        assert!(!derive_power_reserve(PowerTier::P2MobileBattery, &p(200, false, false)));
        // 端到端：手机 10% 电池态 → apply_runtime_pressure 的 in_power_reserve 生效（effects 封顶）
        let phone = classify(&caps_sd660_phone());
        let ok = apply_runtime_pressure(phone, &p(80, false, false));
        let low = apply_runtime_pressure(phone, &p(10, false, false));
        assert!(low.effects < ok.effects || low.max_cached_apps < ok.max_cached_apps,
                "手机 10% 电池态须收紧 effects/缓存：ok={:?}/{} low={:?}/{}",
                ok.effects, ok.max_cached_apps, low.effects, low.max_cached_apps);
        let charging = apply_runtime_pressure(phone, &p(10, true, false));
        assert_eq!(charging.effects as u8, ok.effects as u8, "插电 10% 不进储备");
    }

    #[test]
    fn c3_gate_admits_real_a72_and_rejects_a53() {
        let base = caps_tablet();
        // 8 核对称 A72（MIDR 真容量 750）→ C3（之前 >= 900 踢进 C2MobileHetero）
        // 本测钉容量门；电源钉市电（energy_mwh=0 让 power_kind 直达，不被 energy 分级覆盖）
        let a72 = HardwareCaps { nr_cpus: 8, max_cpu_capacity: 750, is_symmetric_domains: true,
                                 power_kind: PowerTier::P0MainsServer, battery_energy_mwh: 0, ..base };
        assert_eq!(classify(&a72).cpu, CpuSchedTier::C3HighMulti, "8 核 A72 对称市电 = 高端平板/车机");
        let a57 = HardwareCaps { max_cpu_capacity: 750, ..a72 };
        assert_eq!(classify(&a57).cpu, CpuSchedTier::C3HighMulti);
        // 8 核对称 A53（431）→ C2（低容量盒子——保守）
        let a53 = HardwareCaps { max_cpu_capacity: 431, ..a72 };
        assert_eq!(classify(&a53).cpu, CpuSchedTier::C2MobileHetero, "8×A53 盒子不冒充 C3");
        // 边界 700/699
        assert_eq!(classify(&HardwareCaps { max_cpu_capacity: 700, ..a72 }).cpu, CpuSchedTier::C3HighMulti);
        assert_eq!(classify(&HardwareCaps { max_cpu_capacity: 699, ..a72 }).cpu, CpuSchedTier::C2MobileHetero);
        assert_eq!(C3_MIN_CAPACITY, 700);
        // 非对称 8 核（big.LITTLE）→ C2MobileHetero（名字对的那个）
        let bl = HardwareCaps { is_symmetric_domains: false, ..a72 };
        assert_eq!(classify(&bl).cpu, CpuSchedTier::C2MobileHetero);
    }

    #[test]
    fn c3_gate_keeps_static_capacity_on_battery_power() {
        let base = caps_tablet();
        let a72 = HardwareCaps { nr_cpus: 8, max_cpu_capacity: 750, is_symmetric_domains: true, ..base };
        assert_eq!(classify(&a72).cpu, CpuSchedTier::C3HighMulti, "市电 → C3");
        for p in [PowerTier::P2MobileBattery, PowerTier::P3LargeBattery, PowerTier::P1MicroBattery] {
            let on_batt = HardwareCaps { power_kind: p, ..a72 }; // energy_mwh=0：power_kind 直达
            // CpuSchedTier is static capability; battery pressure changes
            // runtime policy, not the hardware capacity label.
            assert_eq!(classify(&on_batt).cpu, CpuSchedTier::C3HighMulti, "{p:?} 电池态仍保持静态 C3");
        }
        // 不对称 big.LITTLE 不受电源影响（本就 C2）；单核不受（C0）
        let bl = HardwareCaps { is_symmetric_domains: false, ..a72 };
        assert_eq!(classify(&HardwareCaps { power_kind: PowerTier::P2MobileBattery, ..bl }).cpu, CpuSchedTier::C2MobileHetero);
        assert_eq!(classify(&HardwareCaps { nr_cpus: 1, power_kind: PowerTier::P2MobileBattery, ..a72 }).cpu, CpuSchedTier::C0LowSingle);
        // 16 核以上 Manycore 不受（服务器无电池——但 DT 报了也不该升 C4→C2 之外）
        assert_eq!(classify(&HardwareCaps { nr_cpus: 32, power_kind: PowerTier::P2MobileBattery, ..a72 }).cpu, CpuSchedTier::C4ServerManycore);
    }

    #[test]
    fn profile_04_tablet_adaptive() {
        let p = classify(&caps_tablet());
        assert_eq!(p.cpu, CpuSchedTier::C3HighMulti);
        assert_eq!(p.memory, MemoryTier::M3Large);
        assert_eq!(p.gpu, GpuTier::G4FlagshipGpu);
        assert_eq!(p.coupling, ComputeCoupling::StrongCpuStrongGpu);
        assert_eq!(p.power, PowerTier::P3LargeBattery);
        assert_eq!(p.screen, ScreenTier::S3MediumTablet);
        assert_eq!(p.effects, EffectsTier::E4LiquidGlassOptical);
        assert_eq!(p.max_refresh_hz, 120);

        // 平板展开到 1024vp 仍保持 S3MediumTablet（由 tablet-shell 决定自适应多形态）
        let mut wide_tab = caps_tablet();
        wide_tab.primary_width_vp = 1024;
        assert_eq!(classify(&wide_tab).screen, ScreenTier::S3MediumTablet);

        let pol = derive_policies(p, &RuntimePressure::nominal());
        assert!(pol.mem.prefer_qos_throttle_over_freeze);
        assert!(!pol.power.freeze_bg_strict);
        assert_eq!(pol.power.bypass_charge_soc_pct, 80);
        assert_eq!(pol.screen.window_mode, WindowMode::AdaptiveSplitTablet);
        assert_eq!(pol.effects.blur_mode, BlurMode::DualKawaseOptical);
        assert_eq!(pol.effects.glass_passes, 6);
        assert!(pol.effects.edge_refraction);
        assert!(pol.effects.light_field_ripple);
    }

    #[test]
    fn profile_05_flagship_pc_and_hvf_sw_raster_variant() {
        let p = classify(&caps_flagship_pc());
        assert_eq!(p.cpu, CpuSchedTier::C3HighMulti);
        assert_eq!(p.memory, MemoryTier::M4Massive);
        assert_eq!(p.gpu, GpuTier::G4FlagshipGpu);
        assert_eq!(p.coupling, ComputeCoupling::StrongCpuStrongGpu);
        assert_eq!(p.power, PowerTier::P3LargeBattery);
        assert_eq!(p.screen, ScreenTier::S4LargeDesktop);
        assert_eq!(p.effects, EffectsTier::E4LiquidGlassOptical);
        assert_eq!(p.max_refresh_hz, 240);
        assert_eq!(p.slice_hz, 20);

        let pol = derive_policies(p, &RuntimePressure::nominal());
        assert_eq!(pol.screen.window_mode, WindowMode::FreeformMultiWindow);
        assert_eq!(pol.screen.max_windows, DESKTOP_WINDOWS_UNLIMITED);
        assert!(pol.screen.forbid_phone_55pt_mask);
        assert!(pol.screen.zero_safe_insets_decorated);
        assert!(pol.mem.prefer_qos_throttle_over_freeze);

        // 规范 §9.1 注：旗舰电脑跑在 HVF + virtio-gpu 2D 诚实报 G1SwRaster -> StrongCpuWeakGpu + E2
        let mut hvf_2d = caps_flagship_pc();
        hvf_2d.gpu_kind = GpuTier::G1SwRaster;
        let p_hvf = classify(&hvf_2d);
        assert_eq!(p_hvf.gpu, GpuTier::G1SwRaster);
        assert_eq!(p_hvf.coupling, ComputeCoupling::StrongCpuWeakGpu);
        assert_eq!(p_hvf.effects, EffectsTier::E2SimpleFadeSlide);
        let pol_hvf = derive_policies(p_hvf, &RuntimePressure::nominal());
        assert!(pol_hvf.compute.use_neon_sw_raster);
        assert_eq!(pol_hvf.compute.tile_raster_workers, 4);
        assert!(!pol_hvf.compute.gpu_offload_blur_sdf);
    }

    // ---- 6：CPU × GPU 全矩阵（四象限 + 无头） ----

    #[test]
    fn compute_coupling_all_quadrants_and_headless() {
        let cpus = [
            CpuSchedTier::C0LowSingle,
            CpuSchedTier::C1EfficiencySmall,
            CpuSchedTier::C2MobileHetero,
            CpuSchedTier::C3HighMulti,
            CpuSchedTier::C4ServerManycore,
        ];
        for c in cpus {
            assert_eq!(derive_compute_coupling(c, GpuTier::G0None), ComputeCoupling::Headless);
        }
        // WeakCpuWeakGpu
        for c in [CpuSchedTier::C0LowSingle, CpuSchedTier::C1EfficiencySmall] {
            for g in [GpuTier::G1SwRaster, GpuTier::G2EntryGpu] {
                assert_eq!(derive_compute_coupling(c, g), ComputeCoupling::WeakCpuWeakGpu);
            }
        }
        // WeakCpuStrongGpu
        for c in [CpuSchedTier::C0LowSingle, CpuSchedTier::C1EfficiencySmall] {
            for g in [GpuTier::G3MidGpu, GpuTier::G4FlagshipGpu] {
                assert_eq!(derive_compute_coupling(c, g), ComputeCoupling::WeakCpuStrongGpu);
            }
        }
        // StrongCpuWeakGpu
        for c in [
            CpuSchedTier::C2MobileHetero,
            CpuSchedTier::C3HighMulti,
            CpuSchedTier::C4ServerManycore,
        ] {
            for g in [GpuTier::G1SwRaster, GpuTier::G2EntryGpu] {
                assert_eq!(derive_compute_coupling(c, g), ComputeCoupling::StrongCpuWeakGpu);
            }
        }
        // StrongCpuStrongGpu
        for c in [
            CpuSchedTier::C2MobileHetero,
            CpuSchedTier::C3HighMulti,
            CpuSchedTier::C4ServerManycore,
        ] {
            for g in [GpuTier::G3MidGpu, GpuTier::G4FlagshipGpu] {
                assert_eq!(derive_compute_coupling(c, g), ComputeCoupling::StrongCpuStrongGpu);
            }
        }
    }

    // ---- 7–10：各轴临界边界值单测（规范 §9.2 #2） ----

    #[test]
    fn ram_boundary_values() {
        let mut c = caps_sd660_phone();
        let cases = [
            (0u32, MemoryTier::M0Constrained),
            (64, MemoryTier::M0Constrained),
            (255, MemoryTier::M0Constrained),
            (256, MemoryTier::M1Compact),
            (1024, MemoryTier::M1Compact),
            (1025, MemoryTier::M2Standard),
            (4096, MemoryTier::M2Standard),
            (4097, MemoryTier::M3Large),
            (16384, MemoryTier::M3Large),
            (16385, MemoryTier::M4Massive),
            (u32::MAX, MemoryTier::M4Massive),
        ];
        for (ram, want) in cases {
            c.ram_mib = ram;
            assert_eq!(classify(&c).memory, want, "ram_mib={ram}");
        }
    }

    #[test]
    fn cpu_count_and_symmetry_boundaries() {
        let mut c = caps_flagship_pc();
        c.is_symmetric_domains = true;
        c.max_cpu_capacity = 1024;
        c.power_kind = PowerTier::P0MainsServer;
        c.battery_energy_mwh = 0;

        c.nr_cpus = 0;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C0LowSingle);
        c.nr_cpus = 1;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C0LowSingle);
        c.nr_cpus = 2;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C2MobileHetero);
        c.nr_cpus = 4;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C2MobileHetero);
        c.nr_cpus = 7;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C2MobileHetero);
        c.nr_cpus = 8;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C3HighMulti);
        c.nr_cpus = 16;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C3HighMulti);
        c.nr_cpus = 17;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C4ServerManycore);
        c.nr_cpus = 32;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C4ServerManycore);

        // 8 核异构降为 C2MobileHetero
        c.nr_cpus = 8;
        c.is_symmetric_domains = false;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C2MobileHetero);

        // 2 核小算力（cap=300）归入 C1EfficiencySmall
        c.nr_cpus = 2;
        c.is_symmetric_domains = true;
        c.max_cpu_capacity = 300;
        assert_eq!(classify(&c).cpu, CpuSchedTier::C1EfficiencySmall);
    }

    #[test]
    fn screen_width_and_breakpoint_boundaries() {
        let mut c = caps_flagship_pc();
        let cases = [
            (0u32, ScreenTier::S0Headless, BreakpointClass::Headless),
            (1, ScreenTier::S2CompactHandheld, BreakpointClass::Compact),
            (319, ScreenTier::S2CompactHandheld, BreakpointClass::Compact),
            (320, ScreenTier::S2CompactHandheld, BreakpointClass::Compact),
            (599, ScreenTier::S2CompactHandheld, BreakpointClass::Compact),
            (600, ScreenTier::S3MediumTablet, BreakpointClass::Medium),
            (839, ScreenTier::S3MediumTablet, BreakpointClass::Medium),
            (840, ScreenTier::S4LargeDesktop, BreakpointClass::Expanded),
        ];
        for shell in [ShellKind::Phone, ShellKind::Tablet, ShellKind::Desktop, ShellKind::Watch] {
            c.shell_kind = shell as u8;
            for (w, tier, bp) in cases {
                c.primary_width_vp = w;
                let (want_screen, want_bp) = match (shell, w) {
                    (ShellKind::Watch, 1..) => (ScreenTier::S1MicroWearable, BreakpointClass::Watch),
                    (ShellKind::Tablet, 840..) => (ScreenTier::S3MediumTablet, BreakpointClass::Expanded),
                    _ => (tier, bp),
                };
                assert_eq!(classify(&c).screen, want_screen, "{shell:?} {w}vp");
                assert_eq!(classify_breakpoint(shell, w, true), want_bp, "{shell:?} {w}vp");
                assert_eq!(classify_breakpoint(shell, w, false), BreakpointClass::Headless);
                assert_eq!(classify(&HardwareCaps { has_display: false, ..c }).screen, ScreenTier::S0Headless);
            }
        }
    }

    #[test]
    fn window_projection_preserves_profile_and_legacy_defaults() {
        let pressure = RuntimePressure::nominal();
        for caps in [caps_server_headless(), caps_watch(), caps_sd660_phone(), caps_tablet(), caps_flagship_pc()] {
            let legacy = derive_policies(classify(&caps), &pressure);
            assert_eq!(derive_policies_for_window(&caps, caps.primary_width_vp, &pressure), legacy);
            for width in [0, 1, 319, 320, 599, 600, 839, 840, u32::MAX] {
                let mut expected = legacy;
                expected.screen.breakpoint = classify_breakpoint(legacy.screen.shell, width, caps.has_display);
                assert_eq!(derive_policies_for_window(&caps, width, &pressure), expected);
            }
        }
        let mut desktop = caps_flagship_pc();
        desktop.primary_width_vp = 319;
        let legacy = derive_policies(classify(&desktop), &pressure);
        assert_eq!(legacy.screen.shell, ShellKind::Phone);
        let narrow = derive_policies_for_window(&desktop, 319, &pressure);
        assert_eq!(narrow.profile, legacy.profile);
        assert_eq!(narrow.screen.shell, ShellKind::Desktop);
        assert_eq!(narrow.screen.max_windows, DESKTOP_WINDOWS_UNLIMITED);
        assert!(narrow.screen.free_range_vrr && !narrow.screen.aod_supported);
        desktop.primary_width_vp = 0;
        let absent = derive_policies_for_window(&desktop, 840, &pressure);
        assert_eq!(absent, derive_policies(classify(&desktop), &pressure));
        assert_eq!(absent.screen.shell, ShellKind::None);
        assert_eq!(absent.screen.max_windows, 0);

        let mut tablet = caps_tablet();
        tablet.primary_width_vp = 1024;
        let legacy = derive_policies(classify(&tablet), &pressure);
        assert_eq!(legacy.screen.breakpoint, BreakpointClass::Medium);
        let wide = derive_policies_for_window(&tablet, 1024, &pressure);
        assert_eq!(wide.screen.breakpoint, BreakpointClass::Expanded);
        assert_eq!(wide.screen.max_windows, 4);
        assert_eq!(wide.profile, legacy.profile);
    }

    #[test]
    fn reserve_caps_resources_without_switching_shell() {
        let mut reserve = RuntimePressure::nominal();
        reserve.power_reserve = true;
        let mut narrow = caps_flagship_pc();
        narrow.primary_width_vp = 319;
        for caps in [caps_server_headless(), caps_watch(), caps_sd660_phone(), caps_tablet(), caps_flagship_pc(), narrow] {
            let base = classify(&caps);
            let normal = derive_policies_for_window(&caps, 319, &RuntimePressure::nominal());
            let pol = derive_policies_for_window(&caps, 319, &reserve);
            assert_eq!(pol.screen.shell, ShellKind::from_u8(caps.shell_kind));
            let mut legacy = derive_policies(base, &reserve);
            legacy.screen = pol.screen;
            assert_eq!(pol, legacy);
            assert_eq!(pol.profile.screen, base.screen);
            assert_eq!(pol.screen.shell, normal.screen.shell);
            assert_eq!(pol.screen.breakpoint, normal.screen.breakpoint);
            assert_eq!(pol.screen.window_mode, normal.screen.window_mode);
            assert_eq!(pol.screen.shell == ShellKind::Watch, caps.shell_kind == ShellKind::Watch as u8);
            assert_eq!(pol.screen.max_windows, if caps.has_display { 1 } else { 0 });
            assert_eq!(pol.profile.effects, EffectsTier::E0None);
            assert!(pol.screen.max_refresh_hz <= 30);
            assert_eq!(pol.mem.max_cached_apps, 0);
            assert_eq!(pol.mem.texture_cache_limit_kib, 0);
            assert!(pol.mem.shell_heap_limit_kib <= WATCH_SHELL_HEAP_LIMIT_KIB);
            if caps.has_display {
                assert!(pol.power.skin_temp_limit_mc <= WATCH_SKIN_TEMP_LIMIT_MC);
                assert!(pol.sched.aggressive_deep_idle);
            }
        }
    }

    #[test]
    fn battery_energy_mwh_boundaries() {
        let mut c = caps_sd660_phone();
        c.power_kind = PowerTier::P0MainsServer;
        let cases = [
            (0u32, PowerTier::P0MainsServer),
            (1, PowerTier::P1MicroBattery),
            (1999, PowerTier::P1MicroBattery),
            (2000, PowerTier::P2MobileBattery),
            (25000, PowerTier::P2MobileBattery),
            (25001, PowerTier::P3LargeBattery),
            (100_000, PowerTier::P3LargeBattery),
        ];
        for (mwh, want) in cases {
            c.battery_energy_mwh = mwh;
            assert_eq!(classify(&c).power, want, "battery_energy_mwh={mwh}");
        }
    }

    // ---- 11：全压力矩阵单调不增 + 幂等穷举性质门禁（规范 §8.2 & §9.2 #3） ----

    #[test]
    fn monotonic_non_increasing_and_idempotent_exhaustive_matrix() {
        let bases = [
            classify(&caps_server_headless()),
            classify(&caps_watch()),
            classify(&caps_sd660_phone()),
            classify(&caps_tablet()),
            classify(&caps_flagship_pc()),
        ];

        let mut checked = 0u64;
        for &base in &bases {
            for thermal in 0u8..=6 {
                for &batt in &[0u8, 2, 5, 15, 20, 50, 100, 255] {
                    for on_ac in [false, true] {
                        for power_reserve in [false, true] {
                            for power_mode in 0u8..=4 {
                                for mem_p in 0u8..=4 {
                                    for mask in 0u8..16 {
                                        let p = RuntimePressure {
                                            thermal_level: thermal,
                                            battery_pct: batt,
                                            on_ac_power: on_ac,
                                            power_reserve,
                                            power_mode,
                                            mem_pressure: mem_p,
                                            wake_flood_active: (mask & 1) != 0,
                                            gpu_fault_fallback: (mask & 2) != 0,
                                            reduce_motion: (mask & 4) != 0,
                                            reduce_transparency: (mask & 8) != 0,
                                            _pad: [0; 2],
                                        };
                                        let eff = apply_runtime_pressure(base, &p);

                                        // 单调不增律（全六维 + 资源帽）
                                        assert!(eff.cpu <= base.cpu);
                                        assert!(eff.memory <= base.memory);
                                        assert!(eff.gpu <= base.gpu);
                                        assert!(eff.screen <= base.screen);
                                        assert!(eff.effects <= base.effects);
                                        assert!(eff.max_refresh_hz <= base.max_refresh_hz);
                                        assert!(eff.max_cached_apps <= base.max_cached_apps);
                                        assert!(eff.slice_hz <= base.slice_hz);
                                        // 物理供电身份永不改变
                                        assert_eq!(eff.power, base.power);
                                        // 幂等律：重复投影结果完全一致
                                        let eff2 = apply_runtime_pressure(eff, &p);
                                        assert_eq!(eff2, eff);

                                        checked += 1;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(checked > 400_000, "应覆盖数十万组全压力矩阵，实测 {checked}");
    }

    // ---- 12：GPU 50 ms TDR 回落压帽与耦合切换（规范 §4.3） ----

    #[test]
    fn gpu_tdr_fault_fallback_caps_gpu_coupling_effects_and_refresh() {
        // 旗舰桌面 G4 + E4 + 240Hz -> TDR 回落至 G1SwRaster + StrongCpuWeakGpu + <=E2 + <=60Hz
        let base_pc = classify(&caps_flagship_pc());
        let mut p = RuntimePressure::nominal();
        p.gpu_fault_fallback = true;
        let eff_pc = apply_runtime_pressure(base_pc, &p);
        assert_eq!(eff_pc.gpu, GpuTier::G1SwRaster);
        assert_eq!(eff_pc.coupling, ComputeCoupling::StrongCpuWeakGpu);
        assert!(eff_pc.effects <= EffectsTier::E2SimpleFadeSlide);
        assert!(eff_pc.max_refresh_hz <= 60);
        assert_ne!(eff_pc.effects_flags & EFFECTS_FLAG_NO_BLUR, 0);

        let pol_pc = derive_policies(base_pc, &p);
        assert!(pol_pc.compute.use_neon_sw_raster);
        assert!(pol_pc.compute.gpu_fault_fallback_active);
        assert_eq!(pol_pc.compute.tile_raster_workers, 4);
        assert!(!pol_pc.compute.gpu_offload_blur_sdf);
        assert_eq!(pol_pc.compute.fallback_deadline_ms, GPU_FALLBACK_DEADLINE_MS);
        assert!(pol_pc.mem.forbid_wallpaper_preblur_cache);
        assert_eq!(pol_pc.effects.glass_passes, 0);

        // 手表 G2 -> TDR 回落至 G1SwRaster + WeakCpuWeakGpu
        let base_watch = classify(&caps_watch());
        let eff_watch = apply_runtime_pressure(base_watch, &p);
        assert_eq!(eff_watch.gpu, GpuTier::G1SwRaster);
        assert_eq!(eff_watch.coupling, ComputeCoupling::WeakCpuWeakGpu);

        // 无头服务器 G0 -> TDR 标志绝不能把 G0 抬升成 G1！
        let base_srv = classify(&caps_server_headless());
        let eff_srv = apply_runtime_pressure(base_srv, &p);
        assert_eq!(eff_srv.gpu, GpuTier::G0None);
        assert_eq!(eff_srv.coupling, ComputeCoupling::Headless);
        assert_eq!(eff_srv.effects, EffectsTier::E0None);
    }

    // ---- 13：穿戴硬红线（壳温 <= 41°C、堆 <= 1024 KiB、即使配 G4 仍 <= E2） ----

    #[test]
    fn watch_hard_constraints_temp_heap_and_effects_cap() {
        let mut over_spec_watch = caps_watch();
        over_spec_watch.gpu_kind = GpuTier::G4FlagshipGpu;
        over_spec_watch.ram_mib = 2048; // 即使塞入 2 GiB RAM，穿戴壳仍受红线钳制
        over_spec_watch.panel_max_hz = 120;

        let p = classify(&over_spec_watch);
        assert_eq!(p.screen, ScreenTier::S1MicroWearable);
        assert_eq!(p.effects, EffectsTier::E2SimpleFadeSlide, "手表即使配 G4 特效仍须 <= E2");
        assert!(p.max_refresh_hz <= 60);
        assert!(p.max_cached_apps <= 2);

        let pol = derive_policies(p, &RuntimePressure::nominal());
        assert!(pol.power.skin_temp_limit_mc <= WATCH_SKIN_TEMP_LIMIT_MC);
        assert_eq!(pol.power.skin_temp_limit_mc, 41_000);
        assert!(pol.mem.shell_heap_limit_kib <= WATCH_SHELL_HEAP_LIMIT_KIB);
        assert_eq!(pol.mem.shell_heap_limit_kib, 1024);
        assert!(pol.mem.forbid_wallpaper_preblur_cache);
        assert_eq!(pol.effects.glass_passes, 0);
        assert!(!pol.effects.edge_refraction);
    }

    // ---- 14：手表 <= 5% Power Reserve 保底档 ----

    #[test]
    fn watch_power_reserve_at_5_percent() {
        let base = classify(&caps_watch());
        let mut p = RuntimePressure::nominal();
        p.battery_pct = 5;
        let eff = apply_runtime_pressure(base, &p);
        assert_eq!(eff.effects, EffectsTier::E0None);
        assert_eq!(eff.max_cached_apps, 0);
        assert!(eff.max_refresh_hz <= 30);

        let pol = derive_policies(base, &p);
        assert!(pol.power.power_reserve_active);
        assert!(pol.power.freeze_bg_strict);
        assert_eq!(pol.mem.texture_cache_limit_kib, 0);
        assert_eq!(pol.mem.amgrad_debounce_ms, MEM_DEBOUNCE_TIGHT_MS);
        assert_eq!(pol.effects.app_launch, AnimStyle::None);
        assert_eq!(pol.effects.blur_mode, BlurMode::None);
    }

    // ---- 15–17：无障碍强制覆写（ReduceMotion / ReduceTransparency / 双开） ----

    #[test]
    fn a11y_reduce_motion_overrides_spring_and_optical() {
        let base = classify(&caps_flagship_pc());
        assert_eq!(base.effects, EffectsTier::E4LiquidGlassOptical);

        let mut p = RuntimePressure::nominal();
        p.reduce_motion = true;
        let eff = apply_runtime_pressure(base, &p);
        assert_eq!(eff.effects, EffectsTier::E1InstantCut);
        assert_ne!(eff.effects_flags & EFFECTS_FLAG_REDUCE_MOTION, 0);

        let pol = derive_policies(base, &p);
        assert_eq!(pol.effects.app_launch, AnimStyle::InstantCut);
        assert_eq!(pol.effects.app_exit, AnimStyle::InstantCut);
        assert_eq!(pol.effects.page_transition, AnimStyle::InstantCut);
        assert_eq!(pol.effects.recents_cards, AnimStyle::InstantCut);
        assert!(!pol.effects.spring_physics);
        assert!(!pol.effects.light_field_ripple);
        assert_eq!(pol.effects.transition_duration_ms, 0);
    }

    #[test]
    fn a11y_reduce_transparency_forces_solid_opaque_across_e2_e3_e4() {
        let mut p = RuntimePressure::nominal();
        p.reduce_transparency = true;

        for caps in [caps_watch(), caps_sd660_phone(), caps_flagship_pc()] {
            let base = classify(&caps);
            let eff = apply_runtime_pressure(base, &p);
            assert_ne!(eff.effects_flags & EFFECTS_FLAG_REDUCE_TRANSPARENCY, 0);
            assert_ne!(eff.effects_flags & EFFECTS_FLAG_NO_BLUR, 0);

            let pol = derive_policies(base, &p);
            assert_eq!(pol.effects.blur_mode, BlurMode::None, "ReduceTransparency 必退化为实心底");
            assert_eq!(pol.effects.glass_passes, 0);
            assert!(!pol.effects.edge_refraction);
            assert!(!pol.effects.light_field_ripple);
        }
    }

    #[test]
    fn a11y_both_motion_and_transparency_converges_to_e1() {
        let base = classify(&caps_tablet());
        let mut p = RuntimePressure::nominal();
        p.reduce_motion = true;
        p.reduce_transparency = true;

        let eff = apply_runtime_pressure(base, &p);
        assert_eq!(eff.effects, EffectsTier::E1InstantCut);
        assert_ne!(eff.effects_flags & EFFECTS_FLAG_REDUCE_MOTION, 0);
        assert_ne!(eff.effects_flags & EFFECTS_FLAG_REDUCE_TRANSPARENCY, 0);
        assert_ne!(eff.effects_flags & EFFECTS_FLAG_NO_BLUR, 0);

        let pol = derive_policies(base, &p);
        assert_eq!(pol.effects.app_launch, AnimStyle::InstantCut);
        assert_eq!(pol.effects.blur_mode, BlurMode::None);
        assert_eq!(pol.effects.shadow_layers, 0);
        assert_eq!(pol.effects.glass_passes, 0);
        assert!(!pol.effects.spring_physics);
    }

    // ---- 18：六级温控梯次降档（Nominal..Emergency） ----

    #[test]
    fn thermal_v2_six_level_progressive_scaling() {
        let base = classify(&caps_flagship_pc());
        let expected_effects = [
            EffectsTier::E4LiquidGlassOptical, // 0 Nominal
            EffectsTier::E4LiquidGlassOptical, // 1 Light
            EffectsTier::E3SpringFluid,        // 2 Moderate
            EffectsTier::E2SimpleFadeSlide,    // 3 Severe
            EffectsTier::E1InstantCut,         // 4 Critical
            EffectsTier::E0None,               // 5 Emergency
        ];
        let mut prev_eff = base.effects;
        let mut prev_hz = base.max_refresh_hz;
        for (lvl, &want) in expected_effects.iter().enumerate() {
            let mut p = RuntimePressure::nominal();
            p.thermal_level = lvl as u8;
            let eff = apply_runtime_pressure(base, &p);
            assert_eq!(eff.effects, want, "thermal_level={lvl}");
            assert!(eff.effects <= prev_eff);
            assert!(eff.max_refresh_hz <= prev_hz);
            prev_eff = eff.effects;
            prev_hz = eff.max_refresh_hz;
        }
        // Critical 冻结全部后台，Emergency 归零刷新率
        let mut p_crit = RuntimePressure::nominal();
        p_crit.thermal_level = THERMAL_CRITICAL;
        assert_eq!(apply_runtime_pressure(base, &p_crit).max_cached_apps, 0);
        let mut p_emg = RuntimePressure::nominal();
        p_emg.thermal_level = THERMAL_EMERGENCY;
        assert_eq!(apply_runtime_pressure(base, &p_emg).max_refresh_hz, 0);
    }

    // ---- 19：屏幕 POWER_MODE 四态收敛（NORMAL / DIM / AOD / OFF） ----

    #[test]
    fn power_mode_four_states_refresh_and_effects() {
        let base = classify(&caps_sd660_phone());
        let mut p = RuntimePressure::nominal();

        p.power_mode = POWER_MODE_NORMAL;
        let n = apply_runtime_pressure(base, &p);
        assert_eq!((n.effects, n.max_refresh_hz), (EffectsTier::E3SpringFluid, 120));

        p.power_mode = POWER_MODE_DIM;
        let d = apply_runtime_pressure(base, &p);
        assert_eq!(d.effects, EffectsTier::E2SimpleFadeSlide);
        assert!(d.max_refresh_hz <= 30);

        p.power_mode = POWER_MODE_AOD;
        let a = apply_runtime_pressure(base, &p);
        assert_eq!(a.effects, EffectsTier::E1InstantCut);
        assert_eq!(a.max_refresh_hz, 1);

        p.power_mode = POWER_MODE_OFF;
        let o = apply_runtime_pressure(base, &p);
        assert_eq!(o.effects, EffectsTier::E0None);
        assert_eq!(o.max_refresh_hz, 0);

        // 熄屏且电池态时 timer_slack 倍增
        let pol_on = derive_policies(base, &RuntimePressure::nominal());
        let pol_off = derive_policies(base, &p);
        assert_eq!(pol_off.sched.timer_slack_bg_us, pol_on.sched.timer_slack_bg_us * 2);
        assert!(pol_off.screen.suspend_bg_redraw_on_off);
    }

    // ---- 20：内存压力与唤醒风暴联动 ----

    #[test]
    fn memory_pressure_and_wake_flood_tightening() {
        let base = classify(&caps_tablet());
        let mut p = RuntimePressure::nominal();
        p.mem_pressure = MEM_PRESSURE_MED;
        let pol_med = derive_policies(base, &p);
        assert_eq!(pol_med.mem.amgrad_debounce_ms, MEM_DEBOUNCE_TIGHT_MS);
        assert!(pol_med.mem.aggressive_discardable);
        assert!(pol_med.profile.effects <= EffectsTier::E2SimpleFadeSlide);
        assert!(pol_med.profile.max_cached_apps <= 2);

        p.mem_pressure = MEM_PRESSURE_HIGH;
        let pol_hi = derive_policies(base, &p);
        assert_eq!(pol_hi.profile.memory, MemoryTier::M0Constrained);
        assert_eq!(pol_hi.profile.effects, EffectsTier::E1InstantCut);
        assert!(pol_hi.profile.max_cached_apps <= 1);

        // 唤醒风暴 5 分钟冷却期压帽后台与特效
        let mut pf = RuntimePressure::nominal();
        pf.wake_flood_active = true;
        let pol_wf = derive_policies(base, &pf);
        assert!(pol_wf.profile.effects <= EffectsTier::E2SimpleFadeSlide);
        assert!(pol_wf.profile.max_refresh_hz <= 60);
        assert!(pol_wf.profile.max_cached_apps <= 2);
        assert!(pol_wf.sched.fair_band_strict_bg);
    }

    // ---- 21：P3 大容量电池 AC / 电池双态瞬切 ----

    #[test]
    fn p3_large_battery_ac_vs_battery_mode_switch() {
        let base = classify(&caps_flagship_pc());
        let mut p_batt = RuntimePressure::nominal();
        p_batt.battery_pct = 15;
        p_batt.on_ac_power = false;

        let mut p_ac = p_batt;
        p_ac.on_ac_power = true;

        let pol_batt = derive_policies(base, &p_batt);
        let pol_ac = derive_policies(base, &p_ac);

        // 低电脱 AC 收紧特效、刷率与深睡延迟；插上 AC 立即恢复基线能力
        assert_eq!(pol_batt.profile.effects, EffectsTier::E2SimpleFadeSlide);
        assert_eq!(pol_ac.profile.effects, EffectsTier::E4LiquidGlassOptical);
        assert!(pol_batt.profile.max_refresh_hz <= 60);
        assert_eq!(pol_ac.profile.max_refresh_hz, 240);
        assert!(pol_ac.power.s3_delay_ms > pol_batt.power.s3_delay_ms);
        assert_eq!(pol_ac.profile.power, PowerTier::P3LargeBattery);
        assert_eq!(pol_batt.profile.power, PowerTier::P3LargeBattery);
    }

    // ---- 22：任意 S0Headless 或 G0None 恒得 E0None 与 Headless ----

    #[test]
    fn headless_or_g0_none_always_e0_and_headless_coupling() {
        // 有屏幕但 G0None
        let mut g0_disp = caps_sd660_phone();
        g0_disp.gpu_kind = GpuTier::G0None;
        let p1 = classify(&g0_disp);
        assert_eq!(p1.coupling, ComputeCoupling::Headless);
        assert_eq!(p1.effects, EffectsTier::E0None);
        assert_eq!(p1.max_refresh_hz, 0);

        // 无屏幕但敌意填 G4FlagshipGpu
        let mut no_disp_g4 = caps_flagship_pc();
        no_disp_g4.has_display = false;
        let p2 = classify(&no_disp_g4);
        assert_eq!(p2.screen, ScreenTier::S0Headless);
        assert_eq!(p2.gpu, GpuTier::G0None);
        assert_eq!(p2.coupling, ComputeCoupling::Headless);
        assert_eq!(p2.effects, EffectsTier::E0None);
        assert_eq!(p2.max_refresh_hz, 0);
    }

    // ---- 23：零值、最大值与非法越界敌意输入（无 panic 保守降级） ----

    #[test]
    fn hostile_zero_and_overflow_inputs_no_panic() {
        // 全零输入
        let z = classify(&HardwareCaps::zeroed());
        assert_eq!(z.cpu, CpuSchedTier::C0LowSingle);
        assert_eq!(z.memory, MemoryTier::M0Constrained);
        assert_eq!(z.gpu, GpuTier::G0None);
        assert_eq!(z.coupling, ComputeCoupling::Headless);
        assert_eq!(z.screen, ScreenTier::S0Headless);
        assert_eq!(z.effects, EffectsTier::E0None);
        assert_eq!(z.max_refresh_hz, 0);

        // 全极值 / 非法 shell_kind 敌意输入
        let max_caps = HardwareCaps {
            nr_cpus: u16::MAX,
            max_cpu_capacity: u16::MAX,
            is_symmetric_domains: false,
            gpu_kind: GpuTier::G4FlagshipGpu,
            power_kind: PowerTier::P3LargeBattery,
            has_display: true,
            shell_kind: u8::MAX,
            _pad0: u8::MAX,
            ram_mib: u32::MAX,
            primary_width_vp: u32::MAX,
            battery_energy_mwh: u32::MAX,
            panel_max_hz: u16::MAX,
            panel_free_range: true,
            _pad1: u8::MAX,
        };
        let pm = classify(&max_caps);
        assert_eq!(pm.cpu, CpuSchedTier::C4ServerManycore);
        assert_eq!(pm.memory, MemoryTier::M4Massive);
        assert_eq!(pm.screen, ScreenTier::S4LargeDesktop);
        assert_eq!(pm.max_refresh_hz, 240, "超大面板刷新率须被合理封顶");
        assert_eq!(ShellKind::from_u8(u8::MAX), ShellKind::None);

        // 敌意越界 RuntimePressure（全 0xFF）不 panic 且严格单调
        let hostile_p = RuntimePressure {
            thermal_level: u8::MAX,
            battery_pct: u8::MAX,
            on_ac_power: true,
            power_reserve: true,
            power_mode: u8::MAX,
            mem_pressure: u8::MAX,
            wake_flood_active: true,
            gpu_fault_fallback: true,
            reduce_motion: true,
            reduce_transparency: true,
            _pad: [0xFF, 0xFF],
        };
        let eff = apply_runtime_pressure(pm, &hostile_p);
        assert_eq!(eff.effects, EffectsTier::E0None);
        assert_eq!(eff.max_refresh_hz, 0);
        assert_eq!(eff.max_cached_apps, 0);
        assert!(eff.cpu <= pm.cpu);
        assert!(eff.memory <= pm.memory);
        assert!(eff.gpu <= pm.gpu);
        assert!(eff.screen <= pm.screen);
        let pol = derive_policies(pm, &hostile_p);
        assert_eq!(pol.effects.target_fps_cap, 0);
        assert_eq!(pol.effects.glass_passes, 0);
    }

    // ---- 24：WeakCpuStrongGpu 嵌入式独立 GPU 象限策略验证 ----

    #[test]
    fn weak_cpu_strong_gpu_quadrant_offload_policy() {
        let caps = HardwareCaps {
            nr_cpus: 2,
            max_cpu_capacity: 400,
            is_symmetric_domains: true,
            gpu_kind: GpuTier::G3MidGpu,
            power_kind: PowerTier::P0MainsServer,
            has_display: true,
            shell_kind: ShellKind::Desktop as u8,
            _pad0: 0,
            ram_mib: 2_048,
            primary_width_vp: 1280,
            battery_energy_mwh: 0,
            panel_max_hz: 60,
            panel_free_range: false,
            _pad1: 0,
        };
        let p = classify(&caps);
        assert_eq!(p.cpu, CpuSchedTier::C1EfficiencySmall);
        assert_eq!(p.gpu, GpuTier::G3MidGpu);
        assert_eq!(p.coupling, ComputeCoupling::WeakCpuStrongGpu);
        assert_eq!(p.effects, EffectsTier::E3SpringFluid);

        let pol = derive_policies(p, &RuntimePressure::nominal());
        assert_eq!(pol.compute.tile_raster_workers, 0, "弱 CPU 零整屏软光栅，全部交 GPU");
        assert!(pol.compute.gpu_offload_blur_sdf);
        assert_eq!(pol.compute.cpu_record_budget_us, 4_000);
        assert!(!pol.compute.use_neon_sw_raster);
    }
}
