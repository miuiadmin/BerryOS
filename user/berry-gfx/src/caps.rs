//! 设备能力面（六件套 ② Caps day-one）：「这个后端能给什么」的查询口。
//! v1 soft 后端定值：blit 支持 / 瞬时附件支持（soft 语义 = 复用调用方
//! CPU buffer，本就零新分配）/ 无 MSAA / Rgbx+Bgrx 双格式 / 纹理单边
//! 上界 = **8192 承诺地板**（WebGPU spec 默认 limits——见
//! [`Caps::max_texture_extent`] 字注）/ 命令表容量 = [`crate::cmd::MAX_CMDS`]
//! （单一事实源引用，防两处漂移）。
//!
//! [`Usage::Transient`]（六件套 ⑤）在此占位：transient 显式声明——
//! soft 路径它只是意图标记，真后端（tile memory 类）才是性能提示。

/// 多重采样档位（WebGPU sampleCount 口径的档位子集）。v1 soft 无 MSAA
/// （`None` = 1x）；真后端按硬件面扩变体（4x/8x），扩档不改 `None` 语义。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Msaa {
    /// 无多重采样（1x）。
    None,
}

/// 纹理格式能力集（Caps 的格式查询位——「这个后端吃哪些格式」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatCaps {
    /// Rgbx（GOP 0）支持。
    pub rgbx: bool,
    /// Bgrx（GOP 1）支持。
    pub bgrx: bool,
}

impl FormatCaps {
    /// 格式支持谓词。
    pub fn supports(&self, f: crate::color::TextureFormat) -> bool {
        match f {
            crate::color::TextureFormat::Rgbx => self.rgbx,
            crate::color::TextureFormat::Bgrx => self.bgrx,
        }
    }
}

/// 资源使用标记（占位枚举——六件套 ⑤ transient 显式声明）。v1 仅
/// [`Usage::Transient`]：瞬时附件 = 单 pass 内即弃的中间面。
/// **soft 语义 = 复用调用方 CPU buffer**（零新分配，标记仅作意图声明，
/// 回放行为不变）；真后端语义 = tile memory 类后端可抛弃/复用的附件
/// 提示。更多档位（GPU 常驻/拷贝源等）随真后端入册。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Usage {
    /// 瞬时附件：生命周期 = 单 pass。
    Transient,
}

/// 后端能力快照（WebGPU `Device::limits`/特征查询的 v1 子集形态）。
/// 字段全 pub（纯数据查询面，无不变量需要钉）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caps {
    /// 纹理内区域拷贝（blit）支持。
    pub blit: bool,
    /// 瞬时附件支持（见 [`Usage`]）。soft 恒 true 且**平凡成立**——
    /// 纹理本是调用方供 CPU buffer，无独占 tile memory 可弃，不存在
    /// 「不支持 transient」的 soft 形态。此位在 soft 的执法面 = 定值
    /// 钉板防静默漂移（caps_misc 组），**真后端（virtio-gpu / tile
    /// memory 类）接入时才变为实测位**（false = 后端拒绝 transient
    /// 附件——届时才有可证伪面；审查 L4）。
    pub transient_attachments: bool,
    /// MSAA 档位（v1 = `Msaa::None`）。
    pub msaa: Msaa,
    /// 支持的纹理格式集。
    pub texture_formats: FormatCaps,
    /// 纹理单边像素上界（w/h 同界）。**报承诺不报余量**（GUI-10 增件⑤）：
    /// 值 = 8192 —— WebGPU spec 默认 limits `maxTextureDimension2D` 的
    /// 共同地板（Dawn 最低特性集同款），任何真后端（virtio-gpu 类）都
    /// 必须兑现的下界承诺；soft 的**实际**几何界是光栅核 i32 坐标域
    /// （`color::DescError::TooLarge` 构造期执法），比承诺宽得多——那
    /// 是余量不是承诺，消费侧按 ≤ 8192 编程才跨后端可移植。真后端此处
    /// 填 `min(硬件/驱动实际限制, 共同地板)`。
    pub max_texture_extent: u32,
    /// 单显示列表命令容量上界（= [`crate::cmd::MAX_CMDS`]）。
    pub max_cmds: usize,
}

use berry_tierface::{
    derive_policies_for_window, BlurMode, ComputeCoupling, EffectsPolicy, GfxBackend, GpuTier, HardwareCaps,
    RuntimePressure, ScreenPolicy, GPU_FALLBACK_DEADLINE_MS,
};

/// 六维分级驱动的渲染策略投影（衔接 `berry-tierface` CPU×GPU / Effects / Screen 域）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TierRenderPlan {
    pub caps: Caps,
    pub gpu_tier: GpuTier,
    pub coupling: ComputeCoupling,
    pub effects: EffectsPolicy,
    pub screen: ScreenPolicy,
    pub tdr_timeout_ms: u16,
    pub fallback_deadline_ms: u16,
}

impl TierRenderPlan {
    pub const fn allow_blur(&self) -> bool {
        !matches!(self.effects.blur_mode, BlurMode::None) && self.effects.glass_passes > 0
    }

    pub const fn headless_zero_gpu(&self) -> bool {
        matches!(self.coupling, ComputeCoupling::Headless)
    }

    pub const fn neon_fallback_budget_ok(&self) -> bool {
        self.fallback_deadline_ms <= GPU_FALLBACK_DEADLINE_MS
    }
}

/// 逻辑设备（六件套的入口句柄）。v1 soft 无真设备语义——`Device` 是
/// API 形态锚点：能力查询 + 队列获取；真后端（virtio-gpu）时此处持
/// 设备会话，接口面不变。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Device;

impl Device {
    /// 构造（v1 无失败面；真后端此处可返 Err——接口留位）。
    pub fn new() -> Device {
        Device
    }

    /// The queue executes on the CPU. A faster scanout is not a new renderer.
    pub const fn backend(&self) -> GfxBackend {
        GfxBackend::Raster2d
    }

    /// 按 `berry-tierface` 六维硬件能力与运行期压力生成不可越界升档的渲染执行计划。
    pub fn tier_render_plan(
        &self,
        hw: &HardwareCaps,
        pressure: &RuntimePressure,
    ) -> TierRenderPlan {
        self.tier_render_plan_for_window(hw, hw.primary_width_vp, pressure)
    }

    /// 以当前窗口内容区逻辑宽度选择断点，不改变主显示硬件能力档。
    pub fn tier_render_plan_for_window(
        &self,
        hw: &HardwareCaps,
        window_width_vp: u32,
        pressure: &RuntimePressure,
    ) -> TierRenderPlan {
        // Intersect *before* derivation so coupling, effects and the TDR
        // budget cannot silently inherit the host's accelerator tier.
        let mut active = *hw;
        active.gpu_kind = active.gpu_kind.min(self.backend().gpu_tier());
        let pol = derive_policies_for_window(&active, window_width_vp, pressure);
        TierRenderPlan {
            caps: self.caps(),
            gpu_tier: pol.profile.gpu,
            coupling: pol.compute.coupling,
            effects: pol.effects,
            screen: pol.screen,
            tdr_timeout_ms: pol.compute.gpu_tdr_timeout_ms,
            fallback_deadline_ms: pol.compute.fallback_deadline_ms,
        }
    }

    /// Test the primitive's minimum requirement against the *active* backend,
    /// not a physical GPU advertised by the host. A future GPU implementation
    /// must additionally intersect its current per-window pressure plan.
    pub const fn supports_app_zoom(&self) -> bool {
        berry_tierface::spring_allowed(self.backend().gpu_tier(),
            berry_tierface::EffectsTier::E3SpringFluid, false)
    }

    /// This Device currently submits to the CPU rasterizer, regardless of
    /// physical GPU presence. Do not infer a hardware tier from the viewport.
    pub const fn page_slide_ns(&self, ceiling: berry_tierface::EffectsTier) -> u64 {
        berry_tierface::page_slide_budget_ms(self.backend().gpu_tier(), ceiling) as u64 * 1_000_000
    }

    /// 能力查询：soft v1 定值快照。
    pub fn caps(&self) -> Caps {
        Caps {
            blit: true,
            transient_attachments: true,
            msaa: Msaa::None,
            texture_formats: FormatCaps { rgbx: true, bgrx: true },
            max_texture_extent: 8192,
            max_cmds: crate::cmd::MAX_CMDS,
        }
    }

    /// 默认队列（v1 soft 单队列零内态；真后端双队列/优先级档扩位）。
    pub fn default_queue(&mut self) -> crate::queue::Queue {
        crate::queue::Queue::new()
    }
}

impl Default for Device {
    fn default() -> Self {
        Device::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::TextureFormat;

    #[test]
    fn render_plan_keeps_shell_and_window_breakpoint() {
        use berry_tierface::{BreakpointClass, ScreenTier, ShellKind, WindowMode};
        let dev = Device::new();
        let mut hw = HardwareCaps::zeroed();
        hw.has_display = true;
        hw.gpu_kind = GpuTier::G3MidGpu;
        hw.primary_width_vp = 319;
        hw.shell_kind = ShellKind::Desktop as u8;
        let mut pressure = RuntimePressure::nominal();
        let desktop = dev.tier_render_plan(&hw, &pressure).screen;
        assert_eq!(desktop.shell, ShellKind::Desktop);
        assert_eq!(desktop.window_mode, WindowMode::FreeformMultiWindow);
        assert_eq!(desktop.breakpoint, BreakpointClass::Compact);
        assert!(desktop.zero_safe_insets_decorated && desktop.forbid_phone_55pt_mask);

        hw.primary_width_vp = 1024;
        hw.shell_kind = ShellKind::Tablet as u8;
        let tablet = dev.tier_render_plan(&hw, &pressure).screen;
        assert_eq!(tablet.tier, ScreenTier::S3MediumTablet);
        assert_eq!(tablet.breakpoint, BreakpointClass::Expanded);
        pressure.power_reserve = true;
        let split = dev.tier_render_plan_for_window(&hw, 319, &pressure).screen;
        assert_eq!(split.tier, tablet.tier);
        assert_eq!(split.breakpoint, BreakpointClass::Compact);
        assert_eq!(split.window_mode, WindowMode::AdaptiveSplitTablet);
        assert_eq!(split.max_windows, 1);
        assert!(split.max_refresh_hz <= 30);
    }

    // —— soft v1 能力定值钉板（防静默漂移：每字段字面断言）——
    #[test]
    fn soft_caps_pinned() {
        let c = Device::new().caps();
        assert!(c.blit);
        assert!(c.transient_attachments);
        assert_eq!(c.msaa, Msaa::None);
        assert_eq!(c.texture_formats, FormatCaps { rgbx: true, bgrx: true });
        // max_cmds 与命令表容量单一事实源同值（漂移 = 容量谎报）。
        assert_eq!(c.max_cmds, crate::cmd::MAX_CMDS);
        assert!(c.max_cmds > 0);
        // max_texture_extent = 8192 承诺地板（WebGPU 默认 limits——报
        // 承诺不报余量，字注详；漂移 = 承诺谎报）。
        assert_eq!(c.max_texture_extent, 8192);
        // 格式查询谓词双面。
        assert!(c.texture_formats.supports(TextureFormat::Rgbx));
        assert!(c.texture_formats.supports(TextureFormat::Bgrx));
    }

    // —— Usage/Msaa 占位枚举可判别可比较（形态面编译期锚）——
    #[test]
    fn marker_enums_inhabited() {
        assert_eq!(Usage::Transient, Usage::Transient);
        assert_eq!(Usage::Transient as u32, 0, "唯一变体判别值 0");
        assert_eq!(Msaa::None, Msaa::None);
    }

    #[test]
    fn tier_render_plan_scales_effects_and_respects_headless_and_thermal() {
        let dev = Device::new();
        // 1) 无头服务器 -> Headless + 零模糊
        let mut srv = HardwareCaps::zeroed();
        srv.has_display = false;
        srv.nr_cpus = 16;
        srv.gpu_kind = GpuTier::G0None;
        let plan_srv = dev.tier_render_plan(&srv, &RuntimePressure::nominal());
        assert!(plan_srv.headless_zero_gpu());
        assert_eq!(dev.page_slide_ns(plan_srv.effects.tier), 0);
        assert!(!plan_srv.allow_blur());
        assert_eq!((plan_srv.tdr_timeout_ms, plan_srv.fallback_deadline_ms), (0, 0));

        // 2) 手表低配 -> 无实时背景模糊与弹簧物理
        let mut watch = HardwareCaps::zeroed();
        watch.has_display = true;
        watch.nr_cpus = 2;
        watch.max_cpu_capacity = 400;
        watch.ram_mib = 512;
        watch.primary_width_vp = 240;
        watch.gpu_kind = GpuTier::G1SwRaster;
        watch.shell_kind = berry_tierface::ShellKind::Watch as u8;
        let plan_watch = dev.tier_render_plan(&watch, &RuntimePressure::nominal());
        assert!(!plan_watch.allow_blur());
        assert!(!plan_watch.effects.spring_physics);
        assert!(plan_watch.neon_fallback_budget_ok());
        assert_eq!((plan_watch.tdr_timeout_ms, plan_watch.fallback_deadline_ms), (0, 60));

        // 3) A flagship host cannot supply a renderer this Device lacks.
        let mut flag = HardwareCaps::zeroed();
        flag.has_display = true;
        flag.nr_cpus = 8;
        flag.max_cpu_capacity = 1024;
        flag.is_symmetric_domains = true;
        flag.ram_mib = 8192;
        flag.primary_width_vp = 1280;
        flag.power_kind = berry_tierface::PowerTier::P0MainsServer;
        flag.gpu_kind = GpuTier::G4FlagshipGpu;
        flag.shell_kind = berry_tierface::ShellKind::Desktop as u8;
        let p_nom = dev.tier_render_plan(&flag, &RuntimePressure::nominal());
        assert_eq!(dev.backend().gpu_kind(), "2D");
        assert!(!dev.backend().supports_3d());
        assert_eq!(p_nom.gpu_tier, GpuTier::G1SwRaster);
        assert_eq!(p_nom.coupling, ComputeCoupling::StrongCpuWeakGpu);
        assert_eq!(p_nom.effects.tier, berry_tierface::EffectsTier::E2SimpleFadeSlide);
        assert!(!p_nom.allow_blur());
        assert!(!p_nom.effects.spring_physics);
        assert!(!dev.supports_app_zoom());
        assert_eq!(dev.page_slide_ns(p_nom.effects.tier), 160_000_000);
        assert_eq!((p_nom.tdr_timeout_ms, p_nom.fallback_deadline_ms), (0, 60));
        let mut fault = RuntimePressure::nominal();
        fault.gpu_fault_fallback = true;
        let p_fault = dev.tier_render_plan(&flag, &fault);
        assert_eq!(p_fault.gpu_tier, GpuTier::G1SwRaster);
        assert_eq!((p_fault.tdr_timeout_ms, p_fault.fallback_deadline_ms), (0, 60));
        let mut crit = RuntimePressure::nominal();
        crit.thermal_level = berry_tierface::THERMAL_CRITICAL;
        let p_crit = dev.tier_render_plan(&flag, &crit);
        assert!(p_crit.effects.tier <= p_nom.effects.tier);
        assert_eq!(dev.page_slide_ns(p_crit.effects.tier), 0);
        let mut reduced = RuntimePressure::nominal();
        reduced.reduce_motion = true;
        assert_eq!(dev.page_slide_ns(dev.tier_render_plan(&flag, &reduced).effects.tier), 0);
    }
}
