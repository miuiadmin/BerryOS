//! 跨形态窗口度量与四档宽度断点（对齐 `docs/跨形态GUI与窗口输入基座标准-v1.0.md` §三）。
//!
//! 严禁使用物理像素短边或 `phone: true` 猜测设备形态；一律依据运行时
//! `window_width_vp`、`window_height_vp` 与 `ShellKind` 判定。

use berry_guiproto as gp;

/// 五形态正交规范枚举（覆盖服务器无头、穿戴、手机、平板与桌面五种形态）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceForm {
    ServerHeadless,
    Watch,
    Phone,
    Tablet,
    Desktop,
}

/// 按形态裁决的 UI / 动效 / 安全区 / 无头对等策略（消解「手机中心论」）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormPolicy {
    pub form: DeviceForm,
    pub gui_allowed: bool,
    /// 动效档位：0 = 关闭（服务器无头），1 = 穿戴轻量化，2 = 移动标准，3 = 大屏/桌面拉满。
    pub anim_budget: u8,
    pub zero_safe_insets: bool,
    pub headless_parity: bool,
}

pub const fn policy_for_form(form: DeviceForm) -> FormPolicy {
    match form {
        DeviceForm::ServerHeadless => FormPolicy {
            form,
            gui_allowed: false,
            anim_budget: 0,
            zero_safe_insets: true,
            headless_parity: true,
        },
        DeviceForm::Watch => FormPolicy {
            form,
            gui_allowed: true,
            anim_budget: 1,
            zero_safe_insets: false,
            headless_parity: true,
        },
        DeviceForm::Phone => FormPolicy {
            form,
            gui_allowed: true,
            anim_budget: 2,
            zero_safe_insets: false,
            headless_parity: true,
        },
        DeviceForm::Tablet => FormPolicy {
            form,
            gui_allowed: true,
            anim_budget: 3,
            zero_safe_insets: false,
            headless_parity: true,
        },
        DeviceForm::Desktop => FormPolicy {
            form,
            gui_allowed: true,
            anim_budget: 3,
            zero_safe_insets: true,
            headless_parity: true,
        },
    }
}

/// 外壳形态（决定穿戴轻量化与桌面零安全区规则；保留 `Mobile` 作为 `Phone` 兼容别名）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Watch,
    Mobile,
    Tablet,
    Desktop,
}

impl ShellKind {
    pub const fn to_form(self) -> DeviceForm {
        match self {
            Self::Watch => DeviceForm::Watch,
            Self::Mobile => DeviceForm::Phone,
            Self::Tablet => DeviceForm::Tablet,
            Self::Desktop => DeviceForm::Desktop,
        }
    }

    pub const fn from_form(form: DeviceForm) -> Option<Self> {
        match form {
            DeviceForm::ServerHeadless => None,
            DeviceForm::Watch => Some(Self::Watch),
            DeviceForm::Phone => Some(Self::Mobile),
            DeviceForm::Tablet => Some(Self::Tablet),
            DeviceForm::Desktop => Some(Self::Desktop),
        }
    }
}

/// 全平台统一四档宽度断点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeClass {
    /// 仅显式穿戴外壳。
    Watch,
    /// `< 600vp`（手机竖屏、分屏窄窗）。
    Compact,
    /// `600vp <= w < 840vp`（折叠展开、平板半屏）。
    Medium,
    /// `>= 840vp`（平板横屏、电脑桌面多窗）。
    Expanded,
}

/// 动态四边安全区（单位：物理像素；桌面普通装饰窗恒为全零）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SafeInsets {
    pub top: u16,
    pub bottom: u16,
    pub left: u16,
    pub right: u16,
}

impl From<gp::WmInsets> for SafeInsets {
    fn from(v: gp::WmInsets) -> Self {
        Self {
            top: v.status_top,
            bottom: v.nav_bottom.max(v.ime_bottom),
            left: v.cutout_left,
            right: v.cutout_right,
        }
    }
}

/// 运行时窗口几何、密度与多形态断点快照。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowMetrics {
    pub shell: ShellKind,
    pub width_px: u32,
    pub height_px: u32,
    pub density_q8: u32,
    pub safe_insets: SafeInsets,
}

impl WindowMetrics {
    /// 基于显示物理尺寸与 `berry_guiproto::display_spec` 构造默认度量快照。
    pub fn from_display(
        shell: ShellKind,
        width_px: u32,
        height_px: u32,
        insets: SafeInsets,
    ) -> Self {
        Self::from_display_with_dpi(shell, width_px, height_px, None, insets)
    }

    /// 基于显式 DPI（或缺省按短边推导）构造窗口度量快照。
    pub fn from_display_with_dpi(
        shell: ShellKind,
        width_px: u32,
        height_px: u32,
        dpi: Option<u32>,
        insets: SafeInsets,
    ) -> Self {
        let spec = gp::display_spec_for(width_px, height_px, dpi, 1000);
        let density_q8 = (u32::from(spec.density.num) * 256) / u32::from(spec.density.den.max(1));
        Self {
            shell,
            width_px,
            height_px,
            density_q8: density_q8.max(128),
            safe_insets: if shell == ShellKind::Desktop {
                SafeInsets::default()
            } else {
                insets
            },
        }
    }

    /// 当前窗口逻辑宽度（vp）。
    pub fn width_vp(&self) -> u32 {
        (self.width_px.saturating_mul(256)) / self.density_q8.max(1)
    }

    /// 当前窗口逻辑高度（vp）。
    pub fn height_vp(&self) -> u32 {
        (self.height_px.saturating_mul(256)) / self.density_q8.max(1)
    }

    /// 统一四档宽度类判定。
    pub fn size_class(&self) -> SizeClass {
        if self.shell == ShellKind::Watch {
            return SizeClass::Watch;
        }
        match gp::size_class_for_dp(self.width_vp()) {
            gp::SizeClass::Compact => SizeClass::Compact,
            gp::SizeClass::Medium => SizeClass::Medium,
            gp::SizeClass::Expanded => SizeClass::Expanded,
        }
    }

    /// 短高辅助类（`< 480vp`，如手机横屏或矮窗）。
    pub fn is_short_height(&self) -> bool {
        self.height_vp() < 480
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_class_breakpoints_follow_standard() {
        let m_watch = WindowMetrics {
            shell: ShellKind::Watch,
            width_px: 450,
            height_px: 450,
            density_q8: 256,
            safe_insets: SafeInsets::default(),
        };
        assert_eq!(m_watch.size_class(), SizeClass::Watch);

        let m_compact = WindowMetrics {
            shell: ShellKind::Mobile,
            width_px: 1080,
            height_px: 1920,
            density_q8: 768, // 3x -> 360vp
            safe_insets: SafeInsets { top: 117, bottom: 72, left: 0, right: 0 },
        };
        assert_eq!(m_compact.width_vp(), 360);
        assert_eq!(m_compact.size_class(), SizeClass::Compact);
        assert!(!m_compact.is_short_height());

        let m_medium = WindowMetrics {
            shell: ShellKind::Tablet,
            width_px: 700,
            height_px: 900,
            density_q8: 256,
            safe_insets: SafeInsets::default(),
        };
        assert_eq!(m_medium.size_class(), SizeClass::Medium);

        let m_desktop_1080p = WindowMetrics::from_display(
            ShellKind::Desktop,
            1920,
            1080,
            SafeInsets { top: 39, bottom: 0, left: 0, right: 0 },
        );
        // Desktop 外壳强制 safe_insets 归零；1920x1080 在真机 3x 密度下为 640vp -> Medium
        assert_eq!(m_desktop_1080p.safe_insets, SafeInsets::default());
        assert_eq!(m_desktop_1080p.size_class(), SizeClass::Medium);

        let m_expanded = WindowMetrics::from_display_with_dpi(
            ShellKind::Desktop,
            2560,
            1600,
            Some(320), // 2x (320dpi / 160) -> 1280x800vp
            SafeInsets::default(),
        );
        assert_eq!(m_expanded.safe_insets, SafeInsets::default());
        assert_eq!(m_expanded.size_class(), SizeClass::Expanded);
    }

    #[test]
    fn scaled_width_never_implies_watch() {
        for shell in [ShellKind::Mobile, ShellKind::Tablet, ShellKind::Desktop, ShellKind::Watch] {
            for (vp, expected) in [
                (1, SizeClass::Compact),
                (319, SizeClass::Compact),
                (320, SizeClass::Compact),
                (599, SizeClass::Compact),
                (600, SizeClass::Medium),
                (839, SizeClass::Medium),
                (840, SizeClass::Expanded),
            ] {
                let m = WindowMetrics {
                    shell,
                    width_px: vp * 2 + 1, // 2x，半个 vp 向下取整
                    height_px: 900,
                    density_q8: 512,
                    safe_insets: SafeInsets::default(),
                };
                assert_eq!(m.width_vp(), vp);
                let want = if shell == ShellKind::Watch { SizeClass::Watch } else { expected };
                assert_eq!(m.size_class(), want, "{shell:?} {vp}vp");
            }
        }
    }

    #[test]
    fn short_height_flag_triggers_under_480vp() {
        let landscape = WindowMetrics {
            shell: ShellKind::Mobile,
            width_px: 800,
            height_px: 360,
            density_q8: 256,
            safe_insets: SafeInsets::default(),
        };
        assert_eq!(landscape.size_class(), SizeClass::Medium);
        assert!(landscape.is_short_height());
    }

    #[test]
    fn five_form_orthogonality_and_policy_table() {
        assert_eq!(ShellKind::from_form(DeviceForm::ServerHeadless), None);
        assert_eq!(ShellKind::from_form(DeviceForm::Phone), Some(ShellKind::Mobile));
        assert_eq!(ShellKind::Mobile.to_form(), DeviceForm::Phone);

        let headless = policy_for_form(DeviceForm::ServerHeadless);
        assert!(!headless.gui_allowed);
        assert_eq!(headless.anim_budget, 0);
        assert!(headless.headless_parity);

        let watch = policy_for_form(DeviceForm::Watch);
        assert!(watch.gui_allowed);
        assert_eq!(watch.anim_budget, 1);

        let desktop = policy_for_form(DeviceForm::Desktop);
        assert!(desktop.gui_allowed);
        assert_eq!(desktop.anim_budget, 3);
        assert!(desktop.zero_safe_insets);
    }
}
