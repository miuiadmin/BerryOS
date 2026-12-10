//! 由 tools/gen_tokens.py 从 tools/design_tokens.toml 生成——勿手改。
//!
//! BerryOS 设计令牌单源（间距、形状圆角、排印、动效；W3C DTCG 2025.10 / Material 3 /
//! HarmonyOS 对齐）：零浮点、no_std、`const` 可算。间距只随密度，圆角再乘用户的圆角系数
//! `radius_scale`（0..=1500 千分比），排印 em 像素 = sp × 密度 × `font_scale` / 1000。

use berry_gfx::cmd::Color;
use crate::desc::TextStyle;
use crate::metrics::MAX_TEXT_PX;
use crate::Density;

/// 字体比例默认值（1000 = 100%）与合法范围（80%..=200%，含老人机大字档）。
pub const FONT_SCALE_DEFAULT: u16 = 1000;
pub const FONT_SCALE_MIN: u16 = 800;
pub const FONT_SCALE_MAX: u16 = 2000;

/// 主题圆角系数默认值（1000 = 100%）与合法范围（0 = 全直角，1500 = 150% 大圆角）。
pub const RADIUS_SCALE_DEFAULT: u16 = 1000;
pub const RADIUS_SCALE_MIN: u16 = 0;
pub const RADIUS_SCALE_MAX: u16 = 1500;

/// 间距令牌（vp/dp，随有理数密度换算成像素，不随字号或圆角系数变）。
pub mod spacing {
    pub const XS: u32 = 2;
    pub const SM: u32 = 4;
    pub const MD: u32 = 8;
    pub const LG: u32 = 12;
    pub const XL: u32 = 16;
    pub const XXL: u32 = 24;
    pub const XXXL: u32 = 32;
    pub const DIALOG_PAD: u32 = 20;
    pub const TAB_GAP: u32 = 3;

    pub const SCREEN_MARGIN: u32 = 16;
    pub const CARD_PAD: u32 = 16;
    pub const TEXT_TO_CARD: u32 = 16;
    pub const GROUP_GAP: u32 = 12;
    pub const ITEM_GAP: u32 = 8;
    pub const BAR_PAD: u32 = 16;
    pub const BAR_GAP: u32 = 8;
    pub const SUBTITLE_GAP: u32 = 4;
    pub const FLOATING_MARGIN_X: u32 = 16;
    pub const FLOATING_MARGIN_BOT: u32 = 12;
    pub const FAB_MARGIN: u32 = 16;
    pub const SNACKBAR_MARGIN: u32 = 8;
}

/// 形状圆角令牌（vp/dp，乘密度后再乘用户的 `radius_scale / 1000`）。令牌决定设计形状：`full` 是胶囊，
/// 落笔时取短边的一半作设计圆角（`paint::surface_radius`），由光栅核钳到短边的一半。
pub mod shape {
    pub const NONE: u32 = 0;
    pub const XS: u32 = 4;
    pub const SM: u32 = 8;
    pub const MD: u32 = 12;
    pub const LG: u32 = 16;
    pub const XL: u32 = 20;
    pub const XXL: u32 = 28;
    pub const XXXL: u32 = 32;
    pub const FULL: u32 = 9999;

    pub const BUTTON: u32 = 9999;
    pub const CARD: u32 = 8;
    pub const CHECK: u32 = 5;
    pub const CHIP: u32 = 9999;
    pub const INPUT: u32 = 20;
    pub const PANEL: u32 = 12;
    pub const SHEET: u32 = 0;
    pub const SNACKBAR: u32 = 8;
}

/// 字体族（排印令牌的字体槽位，可换系统字体脸）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontFamily {
    Sans,
    Serif,
    Mono,
}

/// 排印角色（六级层级：Display / Title / Headline / Body / Label / Caption）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TypeRole {
    Display,
    Title,
    Headline,
    Body,
    Label,
    Caption,
}

/// 一条复合排印令牌（字号 sp、行高 sp、字重、字体族）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypeToken {
    pub size_sp: u16,
    pub line_height_sp: u16,
    pub weight: u16,
    pub family: FontFamily,
}

/// 排印令牌表。
pub mod typography {
    use super::{FontFamily, TypeRole, TypeToken};

    pub const DISPLAY: TypeToken = TypeToken { size_sp: 32, line_height_sp: 40, weight: 400, family: FontFamily::Sans };
    pub const TITLE: TypeToken = TypeToken { size_sp: 22, line_height_sp: 28, weight: 500, family: FontFamily::Sans };
    pub const HEADLINE: TypeToken = TypeToken { size_sp: 17, line_height_sp: 22, weight: 500, family: FontFamily::Sans };
    pub const BODY: TypeToken = TypeToken { size_sp: 15, line_height_sp: 20, weight: 400, family: FontFamily::Sans };
    pub const LABEL: TypeToken = TypeToken { size_sp: 13, line_height_sp: 18, weight: 500, family: FontFamily::Sans };
    pub const CAPTION: TypeToken = TypeToken { size_sp: 11, line_height_sp: 16, weight: 400, family: FontFamily::Sans };

    pub const fn for_role(role: TypeRole) -> TypeToken {
        match role {
            TypeRole::Display => DISPLAY,
            TypeRole::Title => TITLE,
            TypeRole::Headline => HEADLINE,
            TypeRole::Body => BODY,
            TypeRole::Label => LABEL,
            TypeRole::Caption => CAPTION,
        }
    }
}

/// 动效时长令牌（毫秒）。
pub mod motion {
    pub const SHORT_MS: u32 = 120;
    pub const MEDIUM_MS: u32 = 240;
    pub const LONG_MS: u32 = 400;
}

/// 运行期设计比例快照：把密度、字号比例与主题圆角系数收在一处，供组件与页面按令牌换算像素。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesignScale {
    pub density: Density,
    /// 全局字号比例（千分比，1000 = 100%，夹在 800..=2000）。
    pub font_scale: u16,
    /// 全局主题圆角系数（千分比，1000 = 100%，0 = 全直角，1500 = 150% 大圆角）。
    pub radius_scale: u16,
}

impl DesignScale {
    pub const fn new(density: Density, font_scale: u16, radius_scale: u16) -> DesignScale {
        let fs = if font_scale < FONT_SCALE_MIN {
            FONT_SCALE_MIN
        } else if font_scale > FONT_SCALE_MAX {
            FONT_SCALE_MAX
        } else {
            font_scale
        };
        let rs = if radius_scale > RADIUS_SCALE_MAX { RADIUS_SCALE_MAX } else { radius_scale };
        DesignScale { density: Density::new(density.num, density.den), font_scale: fs, radius_scale: rs }
    }

    /// 间距令牌（vp）→ 物理像素（只随密度）。
    pub const fn spacing_px(self, vp: u32) -> u32 {
        self.density.vp(vp)
    }

    /// 形状圆角令牌（vp）→ 物理像素（乘密度再乘圆角系数；`radius_scale == 0` 恒返回 0）。
    pub const fn radius_px(self, vp: u32) -> u16 {
        if vp == 0 || self.radius_scale == 0 {
            return 0;
        }
        if vp >= shape::FULL {
            return u16::MAX;
        }
        let base = self.density.vp(vp) as u64;
        let scaled = (base * (self.radius_scale as u64) + 500) / 1000;
        if scaled > u16::MAX as u64 { u16::MAX } else { scaled as u16 }
    }

    /// 把已换算到像素的基准圆角乘圆角系数（`radius_scale == 1000` 原样返回零漂移）。胶囊面的
    /// 设计圆角是短边的一半，要随系数变小时传那一半（组件包的悬浮栏与搜索框如此）。
    pub const fn scale_radius_px(self, base_px: u32) -> u32 {
        if base_px == 0 || self.radius_scale == 0 {
            return 0;
        }
        if self.radius_scale == RADIUS_SCALE_DEFAULT {
            return base_px;
        }
        let scaled = (base_px as u64 * (self.radius_scale as u64) + 500) / 1000;
        if scaled > u32::MAX as u64 { u32::MAX } else { scaled as u32 }
    }

    /// 排印角色 → 物理 em 像素高（`sp × density × font_scale / 1000`，夹在 8..=MAX_TEXT_PX）。
    pub const fn text_em_px(self, role: TypeRole) -> u16 {
        let sp = typography::for_role(role).size_sp as u32;
        let base = self.density.vp(sp) as u64;
        let scaled = (base * (self.font_scale as u64) + 500) / 1000;
        if scaled < 8 {
            8
        } else if scaled > MAX_TEXT_PX as u64 {
            MAX_TEXT_PX
        } else {
            scaled as u16
        }
    }

    /// 排印角色 + 前景色 → 连续像素字号 `TextStyle`。`px_size` 是设计像素（sp × 密度，夹在
    /// 8..=MAX_TEXT_PX），不乘用户的字号比例：`TextStyle::px_size` 一律是设计像素，比例由界面库
    /// 在量宽与落笔时恰好乘一次。生效 em 见 [`Self::text_em_px`]。
    pub const fn text_style(self, role: TypeRole, fg: Color) -> TextStyle {
        let sp = typography::for_role(role).size_sp as u32;
        let base = self.density.vp(sp) as u64;
        let px = if base < 8 {
            8
        } else if base > MAX_TEXT_PX as u64 {
            MAX_TEXT_PX as u64
        } else {
            base
        };
        TextStyle::px(fg, px as u16)
    }
}
