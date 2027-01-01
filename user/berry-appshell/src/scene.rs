//! scene —— 窗树装配底座（波3-件⑦ 抽取自 berry-launcher desktop.rs 的
//! 通用建树面——scrim/组对齐/图标桥；行为零变化）。
//!
//! 职责：状态栏整条装配（scrim 衬底色动态预混——**已退役**：2026-11-16
//! 桌面沉浸化撤衬底，[`status_scrim`] 留档仅测试保活 + 两组对齐：左组时钟贴
//! 左沿、右组三枚图标贴右沿（2026-12-02 起 owner 定的主流手机排布，此前是 OH
//! systemui phone 的 LayoutGroups 1/3）+ 内建图标桥 + 时钟/角标文本面）+ 文本叶
//! spec 单源 + "HH:MM" 时钟格式化。**桌面特化（网格/壁纸/dock/TabBar
//! 三页/五键导航条）留 launcher**——本模块只收与具体应用无关的壳面
//!（波 4 消费：任何 appshell 应用都能拼同款状态栏/文本叶）。
//!
//! 建树序纪律（launcher desktop.rs 裁决六承袭）：Root 直接子插入序 =
//! 自底向上 z 序（paint 前序头先发 = 先插者在底）——底衬类节点（scrim
//! 时代实证 2026-11-13：尾插会把状态内容整条压在衬底之下）必须在内容
//! 列之前插入。本模块不拥有 root 装配序——衬底色与插入序归消费侧。
//!
//! host 测试面：全模块纯函数（scrim 均值预混/组宽推算/档位表/时钟换算/
//! 文本 spec 域执法）——零 syscall 零 RPC。

use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;
use berry_ui::desc::{ColProps, IconProps, Props, RowProps, TextProps, TextStyle};
use berry_ui::layout::CrossAlign;
use berry_ui::{NodeId, TextBuf, UiError, UiMain, ViewKind, ViewSpec, ROLE_TEXT};

use crate::icons;

// —— OpenHarmony phone 几何（applications_launcher 源仓
//    PhonePresetStyleConstants；1080×1920 = 360×640vp @3x 折算）——
/// 密度（1080 物理宽 / 360vp 逻辑宽）——状态栏/dock/网格共源（底座
/// 单源导出面）。
pub const OH_DENSITY: u32 = 3;
/// 状态栏高 39vp（OH phone statusbar float 的高度；应用规范 §3.1 自 2026-12-03 起也按 39vp
/// 写——此前规范写 44vp，是波三「状态栏重做」计划里的数，实现一直是 39vp）。
pub const OH_STATUS_H: u32 = 39;
/// 状态栏左右留白 16vp（2026-12-03 起 owner 定跟主流手机；此前是 OH systemui phone 的 24vp）。
pub const STATUS_PAD_VP: u32 = 16;

// —— 真机档桌面的几何（2026-12-04 横屏适配：常量从启动器 desktop.rs 挪来，那边改引这里，
//    宿主测试才够得着——启动器自己的测试模块没有任何门会编） ——
/// 桌面网格左右留白（vp；OH phone 12vp）。
pub const OH_GRID_MARGIN_VP: u32 = 12;
/// 桌面 app item 的高（vp；OH phone 80vp，网格的行高）。
pub const OH_ITEM_VP: u32 = 80;
/// 桌面网格的缝（像素；OH LayoutViewModel 360vp 宽实算后 ×3）。
pub const OH_GRID_GAP: u32 = 16;
/// 竖屏首行 app item 的绝对顶（像素；OH calculateDesktop 的 162）。
pub const OH_DESKTOP_TOP: u32 = 162;
/// 横屏首行 app item 在状态栏之下的留白（vp）。
pub const OH_DESKTOP_TOP_LANDSCAPE_VP: u32 = 24;

/// 十维整顿方向 1（去手机中心论）：五规范形态正交壳几何规约。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellForm {
    ServerHeadless,
    Watch,
    Phone,
    Tablet,
    Desktop,
}

/// 一种形态的网格规约（单位 vp）。`Phone` 行照搬现役手机外壳的几何：竖屏恒
/// [`GRID_COLS_PORTRAIT`] 列；横屏按逻辑宽自适应 4..=[`GRID_COLS_LANDSCAPE`] 列（算式见
/// [`desktop_geometry`]），这里给的是满列数——规约与同文件的现役几何同源，不走第二套数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellGridSpec {
    /// 满列数（`Phone` 横屏是上限，窄屏实际列数由 [`desktop_geometry`] 现算）。
    pub cols: u32,
    pub margin_vp: u32,
    pub item_vp: u32,
    pub status_h_vp: u32,
    pub show_dock: bool,
}

/// 按规范形态输出桌面/壳层布局参数；`ServerHeadless` 恒返 `None`（无头零 GUI 壳）。
pub const fn grid_spec_for_form(form: ShellForm, landscape: bool) -> Option<ShellGridSpec> {
    match form {
        ShellForm::ServerHeadless => None,
        ShellForm::Watch => Some(ShellGridSpec {
            cols: 1,
            margin_vp: 8,
            item_vp: 64,
            status_h_vp: 24,
            show_dock: false,
        }),
        ShellForm::Phone => Some(ShellGridSpec {
            cols: if landscape { GRID_COLS_LANDSCAPE } else { GRID_COLS_PORTRAIT },
            margin_vp: OH_GRID_MARGIN_VP,
            item_vp: OH_ITEM_VP,
            status_h_vp: OH_STATUS_H,
            show_dock: true,
        }),
        ShellForm::Tablet => Some(ShellGridSpec {
            cols: if landscape { 8 } else { 6 },
            margin_vp: 20,
            item_vp: 92,
            status_h_vp: 40,
            show_dock: true,
        }),
        ShellForm::Desktop => Some(ShellGridSpec {
            cols: 8,
            margin_vp: 24,
            item_vp: 96,
            status_h_vp: 36,
            show_dock: true,
        }),
    }
}
/// dock 的视觉高（vp）。
pub const OH_DOCK_VP: u32 = 78;
/// 页指示器视觉点行的高（像素）。
pub const DOT_ROW_H: u32 = 16;
/// 竖屏网格 4 列 × 5 行（OH phone）——最多这么多；行数随页区的高少不减多（见 [`desktop_geometry`]）。
pub const GRID_COLS_PORTRAIT: u32 = 4;
pub const GRID_ROWS_PORTRAIT: u32 = 5;
/// 竖屏每页至少两行：显示比例再大，一页也摆得下一行应用、留一行给余下的。
pub const GRID_ROWS_MIN_PORTRAIT: u32 = 2;
/// 横屏网格 6 列 × 2 行（iOS 横屏主屏同形；每页 12 格也是布局文件的持久化容量）；至少一行。
pub const GRID_COLS_LANDSCAPE: u32 = 6;
pub const GRID_ROWS_LANDSCAPE: u32 = 2;
pub const GRID_ROWS_MIN_LANDSCAPE: u32 = 1;
/// 形态表的横屏最多列数（Tablet/Desktop 放宽上界；手机仍由形态律钳回 6）。
pub const GRID_COLS_MAX_LANDSCAPE: u32 = 8;

const fn clamp_grid_cols(v: u32, lo: u32, hi: u32) -> u32 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

/// G5 3b-2 刀 c/d：形态对图标网格的缺省约束。0/2 保持旧手机布局；Watch 用更少列、更多
/// 可滑动行；Tablet/桌面放宽列数并减少行数，避免大屏图标挤成手机密度。
pub const fn icon_grid_shape_for_shell(shell: u8, landscape: bool, width_cols: u32) -> (u32, u32, u32) {
    match (shell, landscape) {
        (1, _) => (3, 4, 2),                 // Watch: 3 列、4 行、至少 2 行
        (3, false) => (5, 4, 2),             // Tablet portrait
        (3, true) => (clamp_grid_cols(width_cols, 5, 8), 2, 1),
        (4, false) => (6, 3, 1),             // Desktop portrait/窄窗
        (4, true) => (clamp_grid_cols(width_cols, 6, 8), 2, 1),
        _ => (if landscape { clamp_grid_cols(width_cols, 4, GRID_COLS_LANDSCAPE) } else { GRID_COLS_PORTRAIT },
              if landscape { GRID_ROWS_LANDSCAPE } else { GRID_ROWS_PORTRAIT },
              if landscape { GRID_ROWS_MIN_LANDSCAPE } else { GRID_ROWS_MIN_PORTRAIT }),
    }
}

/// 把 3× 密度下的像素基数按当前有理数密度 `d` 缩放（`d == 3/1` 时精确等于原值）。单源是
/// [`berry_guiproto::Density::px3`]，这里只留应用壳沿用的短名。
pub const fn scale3(v: u32, d: berry_guiproto::Density) -> u32 {
    d.px3(v)
}

/// 壁纸「盖住」取源的中段（全部横屏显示）：宽铺满视口宽时源该取多高就取多高（四舍五入到整行、
/// 至少一行、至多源高、上下对称），返回 (源宽, 取的高, 起始行)。竖屏返回 `None`（源与屏同纵横比）。
pub fn wallpaper_cover_crop(sw: u32, sh: u32, vp_w: u32, vp_h: u32) -> Option<(u32, u32, u32)> {
    let spec = berry_guiproto::display_spec(vp_w, vp_h);
    if !spec.landscape || sw == 0 || sh == 0 || vp_w == 0 || vp_h == 0 {
        return None;
    }
    let ch = (((vp_h as u64) * (sw as u64) + (vp_w as u64) / 2) / (vp_w as u64)).clamp(1, sh as u64) as u32;
    let y0 = (sh - ch) / 2;
    Some((sw, ch, y0))
}

/// 统一桌面的几何（像素，由显示模型单源推出，全分辨率共用一套公式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopGeometry {
    /// 网格列数、行数。
    pub grid_cols: u32,
    pub grid_rows: u32,
    /// 首行 app item 在状态栏之下的留白。
    pub grid_top: u32,
    /// 网格格间缝（3× = 16px，随密度缩放）。
    pub grid_gap: u32,
    /// 单格高（80vp 乘密度；3× = 240px）。
    pub item_h: u32,
    /// 格内图标边长（54vp 乘密度；3× = 162px）。
    pub icon_px: u32,
    /// 格内边距与图标-标签缝（3vp / 4vp 乘密度；3× = 9 / 12px）。
    pub item_pad: u32,
    pub cell_gap: u32,
    /// 网格的宽与高（整幅的格与缝）。
    pub grid_w: u32,
    pub grid_h: u32,
    /// 网格 / 坞的左沿 x（像素）：在 `[cutout_left, w − cutout_right]` 可用区内居中；无侧 cutout 即居屏中。
    pub grid_x0: u32,
    pub dock_x0: u32,
    /// dock 的高、总宽、四段宽与每格命中内缩（所有分辨率常驻不撤）。
    pub dock_h: u32,
    pub dock_w: u32,
    pub dock_seg_w: [u32; 4],
    pub dock_inset: u32,
    /// 点行之下、dock 之上的余量（页区减去网格、点行与 dock；不够时是 0）。
    pub filler: u32,
    /// 应用图标标签连续像素字号（3× 下为 0 沿用 S32x48 零漂移；其余密度按 34×d/3）。
    pub label_px: u16,
}

/// 统一桌面几何（纯函数，无调试档分支）：竖屏 4×5，横屏按逻辑宽自适应 4..=6 列 × 2 行，
/// dock 在全部朝向与分辨率下均常驻贴近导航带；3×（1080×1920 / 1920×1080）与第一步逐像素相同。
pub fn desktop_geometry(spec: berry_guiproto::DisplaySpec) -> Option<DesktopGeometry> {
    desktop_geometry_with_insets(spec, 0, 0, 0)
}

/// 带顶部 cutout 的桌面几何（异形屏）：`top_inset_px` = WM `WmInsets.status_top`（刘海/挖孔从顶边
/// 占到的高）。状态栏本来就让出的 `status_h` 之下的那部分才需要额外推：`grid_top` 抬到
/// `max(原值, inset − status_h)`；页区高随之少、行数随页区重算（放不下的去下一页）、列闭合仍精确。
/// `inset ≤ status_h`（普通手机：状态栏就是刘海区）→ 与 [`desktop_geometry`] 逐像素同。
/// Desktop 的 `status_h` 为 0（归任务栏）——刘海直接抬 `grid_top`。
pub fn desktop_geometry_with_top_inset(
    spec: berry_guiproto::DisplaySpec,
    top_inset_px: u32,
) -> Option<DesktopGeometry> {
    desktop_geometry_with_insets(spec, top_inset_px, 0, 0)
}

/// 从 WM 安全区一次推出桌面几何：`status_top` → 顶部 cutout、`cutout_left/right` → 侧 cutout、
/// `hinge`（折叠中间带）→ 落在**较宽的那一半**（竖带：左半 `[0, x]` / 右半 `[x+w, W]`，右半宽就把它左
/// 侧整段当 cutout_l、否则把左半当 cutout_r；横带：带下当顶部 cutout——桌面放下半屏）。
/// `WM_INSETS_ZERO` → 与 [`desktop_geometry`] 逐像素同。
pub fn desktop_geometry_with_wm(
    spec: berry_guiproto::DisplaySpec,
    ins: &berry_guiproto::WmInsets,
) -> Option<DesktopGeometry> {
    let (mut top, mut l, mut r) = (u32::from(ins.status_top), u32::from(ins.cutout_left), u32::from(ins.cutout_right));
    let h = &ins.hinge;
    // 姿态：合上 → 内屏不出布局（None）；展平 → 铰链只是缝，忽略；半开 → 带当中间 cutout，桌面落较宽的一半。
    match berry_guiproto::fold_posture(h) {
        berry_guiproto::FoldPosture::Closed => return None,
        berry_guiproto::FoldPosture::Flat => {}
        berry_guiproto::FoldPosture::Half => {
            // 带当中间 cutout：桌面落较宽的一半（相等取左）；贴边只剩一半就落那一半。
            // 用 half_panes 归一（线上竖带常以 h == 0 出现），不再自己算带。
            if let Some((a, b)) = berry_guiproto::half_panes(spec.w.min(u16::MAX as u32) as u16, spec.h.min(u16::MAX as u32) as u16, h) {
                let vertical = h.vertical_band();
                let pick = if vertical {
                    // 竖带：落较宽的一半（相等取左）；贴边只剩一半就落那一半。
                    match (a, b) {
                        (Some(x), Some(y)) => Some(if y.w > x.w { y } else { x }),
                        (Some(x), None) | (None, Some(x)) => Some(x),
                        (None, None) => None,
                    }
                } else {
                    // 横带：桌面只落下半（几何模型没有底部 cutout，上半放不下坞/导航）。
                    b
                };
                if let Some(p) = pick {
                    if vertical {
                        // 左沿之前的全部当 cutout_l、右沿之后的全部当 cutout_r。
                        l = l.max(u32::from(p.x));
                        r = r.max(spec.w.saturating_sub(u32::from(p.x) + u32::from(p.w)));
                    } else {
                        // 带底（含带）之前全部当顶部 cutout。
                        top = top.max(u32::from(p.y));
                    }
                }
            }
        }
    }
    desktop_geometry_with_insets(spec, top, l, r)
}

/// 按姿态的桌面几何：展平 = 整屏一张；半开 = **两半各一张**（每半是独立小屏：按原密度与形态算列/行，
/// 窄半走窄窗缩格）；合上 = None（内屏藏起，上游换外屏规格）。两半里贴边的空半为 None。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanesGeometry {
    Flat(DesktopGeometry),
    Half(Option<DesktopGeometry>, Option<DesktopGeometry>),
    Closed,
}

pub fn desktop_panes(spec: berry_guiproto::DisplaySpec, ins: &berry_guiproto::WmInsets) -> Option<PanesGeometry> {
    use berry_guiproto::FoldPosture;
    match berry_guiproto::fold_posture(&ins.hinge) {
        FoldPosture::Closed => Some(PanesGeometry::Closed),
        FoldPosture::Flat => desktop_geometry_with_wm(spec, ins).map(PanesGeometry::Flat),
        FoldPosture::Half => {
            let (a, b) = berry_guiproto::half_panes(spec.w.min(u16::MAX as u32) as u16, spec.h.min(u16::MAX as u32) as u16, &ins.hinge)?;
            let one = |p: Option<berry_guiproto::Pane>| -> Option<DesktopGeometry> {
                let p = p?;
                let ps = berry_guiproto::display_spec_at_shell(u32::from(p.w), u32::from(p.h), spec.density, spec.shell);
                desktop_geometry(ps)
            };
            Some(PanesGeometry::Half(one(a), one(b)))
        }
    }
}

/// 带三向 cutout 的桌面几何（异形屏）：`cutout_l/r` = WM `WmInsets.cutout_left/right`（横屏侧边
/// 挖孔/折叠中间带）。可用区 `[cutout_l, w − cutout_r]`：横屏列数按可用宽算、网格与坞在可用区
/// 居中（`grid_x0` / `dock_x0` 给左沿），竖屏容器 = 可用宽减边。无 cutout → 居屏中（逐像素零漂移）。
pub fn desktop_geometry_with_insets(
    spec: berry_guiproto::DisplaySpec,
    top_inset_px: u32,
    cutout_l: u32,
    cutout_r: u32,
) -> Option<DesktopGeometry> {
    let d = spec.density;
    let avail_w = spec.w.saturating_sub(cutout_l).saturating_sub(cutout_r);
    let (mut item, mut icon_px, mut item_pad, mut cell_gap) =
        (d.vp(OH_ITEM_VP), d.vp(54).max(16), d.vp(3).max(2), d.vp(4).max(2));
    let mut grid_gap = scale3(OH_GRID_GAP, d).max(4);
    // 坞随密度等比长；逻辑宽铺不下四段时（用户把显示比例调大，逻辑宽跟着变小），整条坞等比缩到网格
    // 留边之内——四段的比例、圆角与烘在段面里的图形都不走形，四枚坞应用永远在屏里、够得着。
    let dock_inset = d.vp(8);
    let dock_seg_w = [
        scale3(251, d).max(16),
        scale3(250, d).max(16),
        scale3(250, d).max(16),
        scale3(251, d).max(16),
    ];
    let dock_h = d.vp(OH_DOCK_VP);
    let dock_fit_w = avail_w.saturating_sub(d.vp(OH_GRID_MARGIN_VP) * 2);
    if dock_fit_w < 4 { return None; }
    let (mut dock_w, mut dock_h, mut dock_seg_w, mut dock_inset) = fit_dock(dock_seg_w, dock_h, dock_inset, dock_fit_w);
    let mut label_px = if d == berry_guiproto::Density::THREE {
        0
    } else {
        scale3(34, d).clamp(10, 256) as u16
    };
    let (cols, grid_top, grid_w) = if spec.landscape {
        let margin_px = d.vp(OH_GRID_MARGIN_VP) * 2;
        // 上界放到形态表的最多 8 列，再由形态律收口（手机恒 ≤ 6——12 格/页是布局文件容量；
        // 此前在形态律之前就钳到 6，Desktop/Tablet 的"放宽到 8 列"永远到不了，大屏图标挤成手机密度）。
        let max_cols = ((avail_w.saturating_sub(margin_px) + grid_gap) / (item + grid_gap).max(1))
            .clamp(4, GRID_COLS_MAX_LANDSCAPE);
        let (shape_cols, _, _) = icon_grid_shape_for_shell(spec.shell, true, max_cols);
        (
            shape_cols,
            d.vp(OH_DESKTOP_TOP_LANDSCAPE_VP),
            (shape_cols * item + grid_gap * (shape_cols - 1)).min(dock_fit_w),
        )
    } else {
        let (shape_cols, _, _) = icon_grid_shape_for_shell(spec.shell, false, GRID_COLS_PORTRAIT);
        (
            shape_cols,
            d.vp(OH_DESKTOP_TOP / OH_DENSITY).saturating_sub(spec.status_h()),
            dock_fit_w,
        )
    };
    // 窄窗缩格（伸缩自如的另一半）：横向上每列只分到 grid_w/cols；图标 + 两侧内边距铺不进这一格
    //（窄窗/大显示比例）就把格按 slot/need 等比缩——图标、内边距、格高、标签缝同缩，列数不动。
    // 铺得下（slot ≥ need）时一像素不改（3× 基准逐像素同改前）。
    // 判据只看图标本体（内边距可以被列吃掉——1080×1920@4× 竖屏 slot 222 < 216+24 但图标 216 铺得下，
    // 既有像素契约不许动）；图标本体铺不进才缩。
    // 与 Ui::Grid 实际轨宽一致。极窄窗优先压缩列缝；连 8px 图标也放不下时
    // 返回 None，让重排事务保留上一棵树，不能提交负间距或零宽触摸目标。
    grid_gap = grid_gap.min(grid_w.checked_sub(8 * cols)? / (cols - 1).max(1));
    let slot_w = (grid_w - grid_gap * (cols - 1)) / cols;
    let need_w = icon_px;
    if need_w > slot_w {
        let sc = |v: u32| ((u64::from(v) * u64::from(slot_w)) / u64::from(need_w)).max(1) as u32;
        item = sc(item);
        icon_px = sc(icon_px).max(8);
        item_pad = sc(item_pad).max(1);
        cell_gap = sc(cell_gap).max(1);
        // 0 是基准 3× 的固定字档，不是 0 像素；缩格时切到可缩放字号。
        label_px = (sc(if label_px == 0 { 34 } else { u32::from(label_px) }) as u16).max(8);
    }
    // 顶部 cutout：状态栏之下还要再让（inset − status_h）——只抬不少抬。
    let grid_top = grid_top.max(top_inset_px.saturating_sub(spec.status_h()));
    // 行数随页区的高：页区减去点行与坞，放得下几行 80vp 的行就放几行（至多上表、至少下限），多出来的
    // 应用去下一页。面板基准密度下逐值同改前——放得下全部的行。
    let host_h = spec.h.saturating_sub(spec.status_h() + grid_top + crate::display::bottom_bar_h(spec));
    let room = host_h.saturating_sub(DOT_ROW_H + dock_h);
    let (_, rows_full, rows_min) = icon_grid_shape_for_shell(spec.shell, spec.landscape, cols);
    let rows = ((room + grid_gap) / (item + grid_gap).max(1)).clamp(rows_min, rows_full);
    let mut grid_h = rows * item + grid_gap * (rows - 1);
    // 保留正常档位；余量连半个坞都不够时，两者按原高分摊，不能把四个入口挤成 1px。
    let usable = host_h.checked_sub(DOT_ROW_H)?;
    if usable.saturating_sub(grid_h) < dock_h.div_ceil(2) {
        let sc = |v: u32| (u64::from(v) * u64::from(usable) / u64::from(grid_h + dock_h)) as u32;
        item = sc(item);
        icon_px = sc(icon_px);
        item_pad = sc(item_pad).max(1);
        cell_gap = sc(cell_gap).max(1);
        grid_gap = sc(grid_gap);
        label_px = (sc(if label_px == 0 { 34 } else { u32::from(label_px) }) as u16).max(8);
        grid_h = rows * item + grid_gap * (rows - 1);
    }
    if icon_px < 8 || item < icon_px + cell_gap + 2 * item_pad + 8 { return None; }
    let room_h = usable.checked_sub(grid_h)?;
    if dock_h > room_h {
        let fit_w = (u64::from(dock_w) * u64::from(room_h) / u64::from(dock_h)) as u32;
        (dock_w, dock_h, dock_seg_w, dock_inset) = fit_dock(dock_seg_w, dock_h, dock_inset, fit_w);
    }
    if dock_h <= 2 * dock_inset || dock_seg_w.iter().any(|&w| w <= 2 * dock_inset) { return None; }
    let filler = host_h.saturating_sub(grid_h + DOT_ROW_H + dock_h);
    // 侧 cutout：网格与坞都在可用区居中——左沿给出来，Launcher 不再自己拿屏宽居中。
    let grid_x0 = cutout_l + avail_w.saturating_sub(grid_w) / 2;
    let dock_x0 = cutout_l + avail_w.saturating_sub(dock_w) / 2;
    Some(DesktopGeometry {
        grid_cols: cols,
        grid_rows: rows,
        grid_top,
        grid_x0,
        dock_x0,
        grid_gap,
        item_h: item,
        icon_px,
        item_pad,
        cell_gap,
        grid_w,
        grid_h,
        dock_h,
        dock_w,
        dock_seg_w,
        dock_inset,
        filler,
        label_px,
    })
}

/// 坞按可铺的宽收身：铺得下就原样（段宽、高、命中内缩都是给的值）；铺不下就整条等比缩到 `fit_w`
/// （各段按比例缩，末段补上取整的零头，总宽恰好是 `fit_w`；高与命中内缩同比例）。返回 (总宽, 高, 四段宽, 命中内缩)。
pub fn fit_dock(seg_w: [u32; 4], h: u32, inset: u32, fit_w: u32) -> (u32, u32, [u32; 4], u32) {
    let full = seg_w.iter().try_fold(0u32, |a, v| a.checked_add(*v)).unwrap_or(u32::MAX);
    if full <= fit_w {
        return (full, h, seg_w, inset);
    }
    let scale = |v: u32| ((u64::from(v) * u64::from(fit_w) + u64::from(full / 2)) / u64::from(full.max(1))) as u32;
    let mut out = [0; 4];
    let mut left = fit_w;
    for i in 0..3 {
        // 空间够时给剩余每段留 1px；不足四像素时宁可只呈现前缀也不越界。
        out[i] = scale(seg_w[i]).max(1).min(left.saturating_sub(3 - i as u32).max(1)).min(left);
        left -= out[i];
    }
    out[3] = left;
    (fit_w, scale(h), out, scale(inset))
}

/// 状态栏时钟占位（REALTIME 注入缺席时的静态回退——波一刀 B；在场 =
/// [`build_status_bar`] 参数 `clock_text` 首摆真值，帧循环每分钟
/// set_text 续摆）。
pub const STATUS_CLOCK: &[u8] = b"12:00";
/// 状态栏 scrim 衬底静态回退色（Rect 无 alpha 通道——预混 = 50% 黑混
/// 壁纸顶色；动态面 = [`status_scrim`] 壁纸顶区采样，壁纸缺席时回退
/// 本值（防御面：非 phone 几何））。**已随 [`status_scrim`] 退役**
/// （2026-11-16 撤衬底后仅测试面引用）。
pub const STATUS_SCRIM: Color = Color { r: 0x03, g: 0x5E, b: 0x63 };
/// 壁纸顶区采样行数（135×240 源图顶 15 行 ≈ 屏顶 6%——OH scrim 语义的
///「背景就是壁纸暗化」近似）。**已随 [`status_scrim`] 退役**（同上，
/// 仅测试面引用）。
pub const SCRIM_SAMPLE_ROWS: u32 = 15;
/// 状态栏的信号/Wi-Fi/电池三面没有真值源——恒满格是模拟值（QEMU 拓扑没有信号
/// 与电池设备）。2026-12-02 顶栏改主流排布之前屏上有「SIM」小字标注模拟态（波一刀
/// B 第③条「模拟态如实标注」），此后标注不在屏上：启动器建状态栏时打一行诊断
/// （`launcher: statusbar icons simulated`），如实面从屏面挪到诊断面。
pub const STATUS_ICONS_SIMULATED: bool = true;
/// 状态栏文本配色（白色 = systemui TintStateManager 默认 contentColor）
/// ——时钟、指示灯与下游页面标题共用单源。
pub const TEXT_FG: Color = Color { r: 240, g: 240, b: 244 };
/// 状态栏图标行的着色：纯白（OH systemui 的 signal/wifi/battery 白形；图标行的
/// opacity=0.7 烘在蒙版的覆盖率里，`icons::status_icons::STATUS_INK`）。
pub const STATUS_ICON_FG: Color = Color { r: 255, g: 255, b: 255 };

/// 状态栏 scrim 动态预混：壁纸源顶 15 行 RGB 均值 × 0.5（等价 50% 黑
/// 遮罩，随壁纸跟随——换壁纸自动换 scrim，不再出现「暗带与壁纸无关」
/// 的实色条）。壁纸数据缺席时回退 [`STATUS_SCRIM`] 静态值。
///
/// **已退役（2026-11-20 架构债清理刀）**：唯一生产消费者是 launcher
/// desktop 状态栏的深色衬底 Rect——2026-11-16 桌面沉浸化刀撤衬底后
/// 全仓零生产调用，本函数自此仅被下方 host 测试保活。同批随退伴件：
/// [`STATUS_SCRIM`]/[`SCRIM_SAMPLE_ROWS`] 两常量与 icons::
/// `wallpaper_top_rows` 的生产链（同样只剩测试面）。保留函数体不删
/// （波 4 状态栏重做若恢复动态衬底可复活）；新代码勿再调用。
#[deprecated(
    since = "2026-11-20",
    note = "状态栏深色衬底已随 2026-11-16 桌面沉浸化刀撤除，零生产消费者；复活前先读 .agents/notes/implemented/2026-11-20-驱动两波架构债清理.md"
)]
pub fn status_scrim() -> Color {
    let (px, w) = icons::wallpaper_top_rows(SCRIM_SAMPLE_ROWS);
    if w == 0 || px.is_empty() {
        return STATUS_SCRIM;
    }
    let (mut sr, mut sg, mut sb) = (0u64, 0u64, 0u64);
    for &p in px {
        sr += ((p >> 16) & 0xFF) as u64;
        sg += ((p >> 8) & 0xFF) as u64;
        sb += (p & 0xFF) as u64;
    }
    let n = px.len() as u64;
    let mix = |v: u64| -> u8 { ((v / n) / 2).min(255) as u8 };
    Color { r: mix(sr), g: mix(sg), b: mix(sb) }
}

/// 带连续像素字号的文本叶 spec：`px_size == 0` 沿用四档 `scale`，非零走矢量引擎任意像素 em。
pub fn text_spec_px(text: &[u8], fg: Color, scale: FontSize, px_size: u16) -> Result<ViewSpec, UiError> {
    Ok(ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps {
            style: TextStyle { fg, bg: None, scale, px_size },
            text: TextBuf::new(text)?,
        }),
    })
}

/// S 文本叶 spec（label/状态栏共用字号档；超 `TEXT_INLINE`=64B
/// loud Err——id≤24/label≤64 域内不可达）。
pub fn text_spec(text: &[u8], fg: Color, scale: FontSize) -> Result<ViewSpec, UiError> {
    Ok(ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps {
            style: TextStyle { fg, bg: None, scale, px_size: 0 },
            text: TextBuf::new(text)?,
        }),
    })
}

/// REALTIME 纳秒 → "HH:MM"（UTC 口径；恒 5B 等长——set_text 等长换文
/// = 纯 PAINT 零重测，metrics 等宽契约吃得住）。建树首摆与帧循环每分钟
/// 续摆共用单源（波一刀 B）。
pub fn hhmm_utc(rt_ns: u64) -> [u8; 5] {
    let s = rt_ns / 1_000_000_000;
    let h = (s / 3600) % 24;
    let m = (s / 60) % 60;
    [
        b'0' + (h / 10) as u8,
        b'0' + (h % 10) as u8,
        b':',
        b'0' + (m / 10) as u8,
        b'0' + (m % 10) as u8,
    ]
}

/// 首摆时钟文本（`clock` = REALTIME 换算的 "HH:MM"；`None` = 注入缺席 → 12:00 静态
/// 占位）。
pub fn clock_text(clock: &Option<[u8; 5]>) -> &[u8] {
    match clock.as_ref() {
        Some(hm) => hm.as_slice(),
        None => STATUS_CLOCK,
    }
}

/// 状态栏时钟最大字节长（`"上午 12:00"` = 6 + 1 + 5 = 12B，留足 16B 栈窗）。
pub const STATUS_CLOCK_MAX: usize = 16;

/// 把 `berry_locale::Clock` 与语言拼成状态栏时钟文案：
/// - 24 小时制：`HH:MM`（5B，无上下午）；
/// - 12 小时制中文：`上午 HH:MM` / `下午 HH:MM`（上下午在时刻前，照小米状态栏）；
/// - 12 小时制英文：`HH:MM AM` / `HH:MM PM`（上下午在时刻后）。
/// 返回写入 `out` 的有效字节数。
pub fn format_status_clock(
    clk: berry_locale::Clock,
    lang: berry_locale::Lang,
    out: &mut [u8; STATUS_CLOCK_MAX],
) -> usize {
    let Some(m) = clk.meridiem else {
        out[..5].copy_from_slice(&clk.text);
        return 5;
    };
    let mer = lang.meridiem(m.is_pm);
    if mer.is_empty() || mer.len() + 6 > STATUS_CLOCK_MAX {
        out[..5].copy_from_slice(&clk.text);
        return 5;
    }
    if lang.meridiem_before_time() {
        let ml = mer.len();
        out[..ml].copy_from_slice(mer);
        out[ml] = b' ';
        out[ml + 1..ml + 6].copy_from_slice(&clk.text);
        ml + 6
    } else {
        out[..5].copy_from_slice(&clk.text);
        out[5] = b' ';
        out[6..6 + mer.len()].copy_from_slice(mer);
        6 + mer.len()
    }
}

// 时区刀的换算在 berry-ui（`berry_ui::time`）：这里 re-export，帧循环按它换字、给时钟的
// 读屏标签缀上时区；设置应用直接取 berry-ui。状态栏屏面上不显时区（2026-12-03 起，owner
// 定跟主流手机只显时刻；时区在设置页的 Time zone 行看）。
pub use berry_ui::time::{hhmm_local, tz_tag, TZ_TAG_MAX};

/// 状态栏尺寸（由显示模型有理数密度推出）。
pub struct StatusSizes {
    /// 状态栏高（px）。
    pub h: u32,
    /// 时钟四档旧字号（密度 3× 直接消费，其余密度作无矢量引擎兜底）。
    pub main: FontSize,
    /// 两枚指示灯四档旧字号。
    pub lamp: FontSize,
    /// 时钟连续像素字号（密度 3× 为 0 走 S32x48 零漂移；其余密度按 34×d/3）。
    pub main_px: u16,
    /// 指示灯连续像素字号（密度 3× 为 0 走 S16x32 零漂移；其余密度按 28×d/3）。
    pub lamp_px: u16,
    /// 有理数密度。
    pub density: berry_guiproto::Density,
}

/// 状态栏尺寸表（纯函数，全分辨率统一公式，无调试档分支）：高取 `spec`（密度取界面样式里的那一个），
/// 密度 3× 沿用 S32x48/S16x32 逐像素不变，其余密度（如 800×600 的 5/3、1280×800 的 9/4、
/// 1440×2560 的 4/1）给连续像素 em 字号。
pub fn status_sizes_at(spec: berry_guiproto::DisplaySpec) -> StatusSizes {
    let d = spec.density;
    let exact3 = d == berry_guiproto::Density::THREE;
    let big = d >= berry_guiproto::Density::TWO;
    StatusSizes {
        h: spec.status_h(),
        main: if big { FontSize::S32x48 } else { FontSize::S16x32 },
        lamp: if big { FontSize::S16x32 } else { FontSize::S8x16 },
        main_px: if exact3 { 0 } else { scale3(34, d).clamp(10, 256) as u16 },
        lamp_px: if exact3 { 0 } else { scale3(28, d).clamp(8, 256) as u16 },
        density: d,
    }
}

/// 状态栏尺寸表按面板基准密度的一形（[`status_sizes_at`] 取 [`berry_guiproto::display_spec`]）。启动器
/// 取密度经 [`crate::display::spec_for`]——用户调过显示比例时它与这里不同。
pub fn status_sizes(w: u32, h: u32) -> StatusSizes {
    status_sizes_at(berry_guiproto::display_spec(w, h))
}

/// 状态栏左右留白（16vp 乘有理数密度：3× = 48px，5/3× = 27px，4× = 64px）。
pub fn status_pad_for(d: berry_guiproto::Density) -> u32 {
    d.vp(STATUS_PAD_VP)
}

/// 状态栏图标间距（8vp 乘有理数密度：3× = 24px，5/3× = 13px，4× = 32px）。
pub fn status_icon_gap_for(d: berry_guiproto::Density) -> u32 {
    d.vp(8)
}

/// 状态栏左右留白（旧 bool 入口，保留给旧调用面与测试）。
pub fn status_pad(big: bool) -> u32 {
    if big { STATUS_PAD_VP * OH_DENSITY } else { 6 }
}

/// 图标间距（旧 bool 入口）。
pub fn status_icon_gap(big: bool) -> u32 {
    if big { 8 * OH_DENSITY } else { 6 }
}

/// 两组宽推算（纯函数，host 测试面）：左组 = 时钟 + 间距 + 两枚指示灯的预留；右组 =
/// WiFi + gap + 蜂窝信号 + gap + 电池（电池贴右沿）；余量 = 视口宽减两侧留白与两组宽
/// （窄屏饱和到 0——左对齐优先，组内永不溢出视口断言归消费侧）。两组的宽建树时定，
/// 之后不变。
pub fn status_group_widths(
    vp_w: u32,
    pad: u32,
    gap: u32,
    time_w: u32,
    lamp_reserve: u32,
    wifi_w: u32,
    sig_w: u32,
    bat_w: u32,
) -> (u32, u32, u32) {
    let left_w = time_w + gap + lamp_reserve;
    let right_w = wifi_w + gap + sig_w + gap + bat_w;
    let slack = vp_w.saturating_sub(pad * 2 + left_w + right_w);
    (left_w, right_w, slack)
}

/// 状态栏右组的三个图标从左到右的次序（WiFi、蜂窝信号、电池——电池贴右沿）。
/// 建树与 host 测试同取这一处。
pub const STATUS_RIGHT_ICONS: [u16; 3] = [icons::STATUS_WIFI, icons::STATUS_SIGNAL, icons::STATUS_BATTERY];

/// 状态栏两枚指示灯的字面（frameloop 的加载灯与呼吸灯翻字取这一处）：亮面是单字，熄面是
/// 单空格。宿主的点阵度量里三者一样宽；设备上的矢量引擎把单空格量成零宽、亮面不是一个
/// 字格（大档 17 像素对字格 16）——灯位的预留按亮面现量（[`build_status_bar`]）。
pub const LAMP_BUSY_ON: &[u8] = b"*";
pub const LAMP_BREATH_ON: &[u8] = b"o";
pub const LAMP_OFF: &[u8] = b" ";

/// 状态栏图标源尺寸（id → (w, h)）：内建三面走 OH 资产真值——布局宽与
/// 渲染 spec 共用同一真相源（两口径不分叉）。末一臂不会被问到
///（[`status_icon_spec`] 只放行内建三面），留着让匹配穷尽。
fn status_dims(id: u16) -> (u32, u32) {
    match id {
        icons::STATUS_SIGNAL => icons::STATUS_SIGNAL_DIM,
        icons::STATUS_WIFI => icons::STATUS_WIFI_DIM,
        icons::STATUS_BATTERY => icons::STATUS_BATTERY_DIM,
        _ => (icons::STATUS_SIGNAL_DIM.1, icons::STATUS_SIGNAL_DIM.1),
    }
}

/// 状态栏三面在密度 `d` 下的目标尺寸（3× 取源真值逐像素不变，其余密度按 `d / 3` 等比缩放，
/// 由 `ShellIcons::coverage_nearest` + `FillMaskScaled` 抗锯齿落笔）。
pub fn status_dims_for(id: u16, d: berry_guiproto::Density) -> (u32, u32) {
    let (w, h) = status_dims(id);
    if d == berry_guiproto::Density::THREE {
        (w, h)
    } else {
        (scale3(w, d).max(1), scale3(h, d).max(1))
    }
}

/// 状态栏 Icon spec（内建三面的 id，按密度缩放宽高）。
fn status_icon_spec(id: u16, d: berry_guiproto::Density) -> Result<ViewSpec, UiError> {
    match id {
        icons::STATUS_SIGNAL | icons::STATUS_WIFI | icons::STATUS_BATTERY => {}
        _ => return Err(UiError::NodeBad),
    }
    let (w, h) = status_dims_for(id, d);
    Ok(ViewSpec {
        kind: ViewKind::Icon,
        key: 0,
        props: Props::Icon(IconProps { id, fg: STATUS_ICON_FG, w: Some(w), h: Some(h) }),
    })
}

/// [`build_status_bar`] 装配参数。
pub struct StatusBarArgs<'a> {
    /// 视口宽（`ui.viewport()` 真值——裁决 D：几何全 GETINFO 动态）。
    pub vp_w: u32,
    /// 状态栏高（[`status_sizes`] 产物）。
    pub status_h: u32,
    /// 显示密度（有理数；左右留白、图标间距与三面图标尺寸皆按它换算）。
    pub density: berry_guiproto::Density,
    /// 时钟四档字号。
    pub status_size: FontSize,
    /// 两枚指示灯四档字号。
    pub lamp_size: FontSize,
    /// 时钟连续像素字号（0 = 沿用 `status_size`）。
    pub status_px: u16,
    /// 指示灯连续像素字号（0 = 沿用 `lamp_size`）。
    pub lamp_px: u16,
    /// 首摆时钟文本（[`clock_text`] 产物）。屏面上只有这一件文本——时区不上屏。
    pub clock_text: &'a [u8],
}

/// [`build_status_bar`] 产物：时钟文本节点（帧循环每分钟 set_text 等长
/// 换文续摆）+ 左组里时钟旁两枚指示灯 Text 节点（加载灯/运行呼吸灯——空文本
/// 零宽 = 视觉缺席；翻字驱动归消费侧 frameloop，本模块只建槽）。
#[derive(Debug, Clone, Copy)]
pub struct StatusNodes {
    pub clock: NodeId,
    pub busy: NodeId,
    pub breath: NodeId,
    /// 左组本体（时钟、两枚指示灯；宽度建树时定，之后不变）。前台态下启动器只重画被标节点的
    /// 当前矩形，左组里任何成员的改动（时钟换字、灯翻字）标的都是它，不标成员自己：设备上
    /// 熄态的灯矩形为空（[`LAMP_OFF`]），加载灯亮起来时呼吸灯还挪位。
    pub left: NodeId,
    /// 右组本体（三枚图标，贴右沿——位置不随左组动）。
    pub right: NodeId,
    /// 右组的三枚图标，从左到右（次序同 [`STATUS_RIGHT_ICONS`]）。
    pub icons: [NodeId; 3],
}

/// 时钟文本的最坏宽：十个数字里最宽的一个 × 4 加冒号，再叠上两种语言 12 小时制下
/// 最宽的上下午字样与一格空格。左组的宽度账按它记（建树时再与首摆文本的实宽取大）——
/// 无论切 24/12 小时制还是切中英文、或者比例数字下换字，时钟与跟在它后面的两枚灯都不会
/// 探出左组，右组图标永不挪位，前台态标左组还回的矩形恒盖得住。
fn clock_worst_width(ui: &UiMain, size: FontSize, px: u16) -> u32 {
    let measure = |s: &[u8]| if px > 0 { ui.text_width_em(s, px) } else { ui.text_width_px(s, size) };
    let digit = (b'0'..=b'9').map(|d| measure(&[d])).max().unwrap_or(0);
    let hm_w = digit * 4 + measure(b":");
    let space_w = measure(b" ");
    let mut best = hm_w;
    for lang in berry_locale::Lang::ALL {
        for is_pm in [false, true] {
            let mer = lang.meridiem(is_pm);
            if !mer.is_empty() {
                let mw = measure(mer);
                best = best.max(hm_w + space_w + mw);
                let mut buf = [0u8; STATUS_CLOCK_MAX];
                let n = format_status_clock(
                    berry_locale::Clock {
                        text: *b"00:00",
                        meridiem: Some(berry_locale::Meridiem { is_pm }),
                    },
                    lang,
                    &mut buf,
                );
                best = best.max(measure(&buf[..n]));
            }
        }
    }
    best
}

/// 状态栏整条装配（2026-12-02 起 owner 定的主流手机排布：只显时刻，在最左；右边从右
/// 往左是电池、蜂窝信号、WiFi；2026-12-03 起时区不上屏、左右留白收到 16vp）。左组 =
/// 时钟 + 加载/呼吸两枚指示灯空槽（建树即空文本零宽，视觉缺席）；右组三枚图标次序见
/// [`STATUS_RIGHT_ICONS`]。返回 [`StatusNodes`]。
///
/// 此前是 OH systemui phone 的排布（左 signal/wifi + SIM 模拟态角标，右 battery/
/// clock + UTC 角标；2026-11-29 起角标随时区换成 GMT+8 一类）——「SIM」小字是波一刀
/// B 第③条「模拟态如实标注」的视觉件，2026-12-02 随重排撤出屏面；时区角标 2026-12-03
/// 撤出屏面（时区仍进时钟的读屏标签、设置页照显）。决策见
/// `.agents/notes/implemented/2026-12-03-顶栏第二轮——只显时刻、留白收窄、主页空心环、高度对齐.md`。
///
/// a11y 一件 ROLE_TEXT（仅 clock 真值；信号/WiFi/电池模拟值退位——GUI
/// 实证 NodeFull 判例，32 帽让位给波3-件⑤ tabs 三键；两枚指示灯不占 a11y 槽）。
pub fn build_status_bar(
    ui: &mut UiMain,
    parent: NodeId,
    a: &StatusBarArgs<'_>,
) -> Result<StatusNodes, UiError> {
    let status = ui.add(
        parent,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps {
                gap: 0,
                w: Some(a.vp_w),
                h: Some(a.status_h),
                cross: CrossAlign::Stretch,
            }),
        },
    )?;
    let status_pad = status_pad_for(a.density);
    let clk_w = if a.status_px > 0 {
        ui.text_width_em(a.clock_text, a.status_px)
    } else {
        ui.text_width_px(a.clock_text, a.status_size)
    };
    let time_w = clock_worst_width(ui, a.status_size, a.status_px).max(clk_w);
    let status_icon_gap = status_icon_gap_for(a.density);
    let [wifi_w, sig_w, bat_w] = STATUS_RIGHT_ICONS.map(|id| status_dims_for(id, a.density).0);
    let lamp_measure = |s: &[u8]| {
        if a.lamp_px > 0 { ui.text_width_em(s, a.lamp_px) } else { ui.text_width_px(s, a.lamp_size) }
    };
    let lamp_w = lamp_measure(LAMP_BUSY_ON).max(lamp_measure(LAMP_BREATH_ON));
    let lamp_reserve = status_icon_gap + lamp_w + status_icon_gap + lamp_w;
    let (left_w, right_w, slack) =
        status_group_widths(a.vp_w, status_pad, status_icon_gap, time_w, lamp_reserve, wifi_w, sig_w, bat_w);
    let srow = ui.add(
        status,
        ViewSpec {
            kind: ViewKind::Row,
            key: 0,
            props: Props::Row(RowProps {
                gap: 0,
                w: Some(a.vp_w),
                h: Some(a.status_h),
                cross: CrossAlign::Center,
            }),
        },
    )?;
    let add_status_spacer = |ui: &mut UiMain, w: u32| -> Result<NodeId, UiError> {
        ui.add(
            srow,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps {
                    gap: 0,
                    w: Some(w),
                    h: Some(1),
                    cross: CrossAlign::Center,
                }),
            },
        )
    };
    add_status_spacer(ui, status_pad)?;
    let left_group = ui.add(
        srow,
        ViewSpec {
            kind: ViewKind::Row,
            key: 0,
            props: Props::Row(RowProps {
                gap: status_icon_gap,
                w: Some(left_w),
                h: None,
                cross: CrossAlign::Center,
            }),
        },
    )?;
    let time_node = ui.add(left_group, text_spec_px(a.clock_text, TEXT_FG, a.status_size, a.status_px)?)?;
    ui.set_a11y(time_node, ROLE_TEXT, a.clock_text)?;
    // 加载/呼吸两枚指示灯空槽，跟在时钟之后（空文本零宽 = 视觉缺席；驱动面归消费侧
    // frameloop——launcher spawn 链。a11y 不入表）。
    let busy = ui.add(left_group, text_spec_px(b"", TEXT_FG, a.lamp_size, a.lamp_px)?)?;
    let breath = ui.add(left_group, text_spec_px(b"", TEXT_FG, a.lamp_size, a.lamp_px)?)?;
    add_status_spacer(ui, slack)?;
    let right_group = ui.add(
        srow,
        ViewSpec {
            kind: ViewKind::Row,
            key: 0,
            props: Props::Row(RowProps {
                gap: status_icon_gap,
                w: Some(right_w),
                h: None,
                cross: CrossAlign::Center,
            }),
        },
    )?;
    // 模拟值 a11y 退位（GUI 实证 NodeFull 判例）：模拟器无真值源，信号/
    // WiFi/电池三个模拟值无读屏价值——视觉保留、a11y 不入表（32 帽让位
    // 给波3-件⑤ tabs 三键；「模拟值退位优先于扩帽」先例）。clock 真值
    // 保留（REALTIME 在场，读屏有价值）。
    let mut icons = [ui.root(); 3]; // 占位：下一行逐个换成图标的句柄。
    for (slot, id) in icons.iter_mut().zip(STATUS_RIGHT_ICONS) {
        *slot = ui.add(right_group, status_icon_spec(id, a.density)?)?;
    }
    add_status_spacer(ui, status_pad)?;
    Ok(StatusNodes { clock: time_node, busy, breath, left: left_group, right: right_group, icons })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// REALTIME → "HH:MM"：零点/整点/23:59/跨日回卷恒 5B 等长。
    #[test]
    fn hhmm_utc_known_times() {
        assert_eq!(hhmm_utc(0), *b"00:00");
        assert_eq!(hhmm_utc(3600 * 1_000_000_000), *b"01:00");
        assert_eq!(hhmm_utc((23 * 3600 + 59 * 60) * 1_000_000_000), *b"23:59");
        // 25h → 回卷 01:00（%24 语义）。
        assert_eq!(hhmm_utc(25 * 3600 * 1_000_000_000), *b"01:00");
        assert_eq!(hhmm_utc((7 * 3600 + 5 * 60) * 1_000_000_000 + 999_999_999), *b"07:05");
    }

    /// `p`（还回的矩形，无符号）盖住 `r`（成员矩形，负坐标按可见部分算）。
    fn covers(p: (u32, u32, u32, u32), r: (i32, i32, i32, i32)) -> bool {
        let lo = |v: i32| v.max(0) as u32;
        p.0 <= lo(r.0) && p.1 <= lo(r.1) && p.0 + p.2 >= lo(r.0 + r.2) && p.1 + p.3 >= lo(r.1 + r.3)
    }

    /// 矩形 `r` 整块落在 `g` 里。
    fn within(r: (i32, i32, i32, i32), g: (i32, i32, i32, i32)) -> bool {
        r.0 >= g.0 && r.1 >= g.1 && r.0 + r.2 <= g.0 + g.2 && r.1 + r.3 <= g.1 + g.3
    }

    fn tup(ui: &UiMain, n: NodeId) -> (i32, i32, i32, i32) {
        let r = ui.bounds(n).expect("bounds");
        (r.x, r.y, r.w, r.h)
    }

    /// 建一条状态栏（两档测试共用）：时钟文本 `text`，默认 "09:30"。
    fn bar(ui: &mut UiMain, vp_w: u32, vp_h: u32, text: &[u8]) -> StatusNodes {
        let sizes = status_sizes(vp_w, vp_h);
        let root = ui.root();
        build_status_bar(
            ui,
            root,
            &StatusBarArgs {
                vp_w,
                status_h: sizes.h,
                density: sizes.density,
                status_size: sizes.main,
                lamp_size: sizes.lamp,
                status_px: sizes.main_px,
                lamp_px: sizes.lamp_px,
                clock_text: text,
            },
        )
        .expect("status bar builds")
    }

    /// 换一份「每字节 10 像素」的度量供件（字格宽是 16）。
    struct TenPerPixel;

    impl berry_ui::TextMetrics for TenPerPixel {
        fn measure(&self, text: &[u8], _scale: u8) -> (u32, u32) {
            (text.len() as u32 * 10, 16)
        }
    }

    /// 设备形态的文字度量（建模，不是真字体；2026-12-02 串口实抓：呼吸灯亮的那拍灯格 17×32、
    /// 熄的那拍矩形为空）：空格零宽、其余每字节 17 像素。
    struct SpaceIsZero;

    impl berry_ui::TextMetrics for SpaceIsZero {
        fn measure(&self, text: &[u8], _scale: u8) -> (u32, u32) {
            (text.iter().filter(|&&b| b != b' ').count() as u32 * 17, 16)
        }
    }

    /// 比例数字的度量：空格零宽、「1」10 像素、其余 17——时钟换字会忽宽忽窄
    /// （"11:11" 57 像素、"00:00" 85 像素），灯跟着挪。
    struct NarrowOne;

    impl berry_ui::TextMetrics for NarrowOne {
        fn measure(&self, text: &[u8], _scale: u8) -> (u32, u32) {
            (text.iter().map(|&b| if b == b' ' { 0 } else if b == b'1' { 10 } else { 17 }).sum(), 16)
        }
    }

    /// 首摆文本：在场 = 真值；缺席 = 12:00 占位。时区不上屏——`clock_text` 是状态栏唯一的
    /// 文本输入。
    #[test]
    fn clock_text_fallback() {
        let none: Option<[u8; 5]> = None;
        assert_eq!(clock_text(&none), STATUS_CLOCK);
        let hm = Some(*b"09:30");
        assert_eq!(clock_text(&hm), b"09:30");
    }

    /// 档位表：真机档竖屏 = 117px/S32x48/S16x32、横屏 = 72px/同字号；调试档 = 44px/S16x32/S8x16；
    /// 左右留白真机档 16vp×3（2026-12-03 起从 OH 的 24vp 收窄，两个朝向同值）、调试档 6px；
    /// 图标间距同表。横屏 24vp 的带里时钟字格 48 像素、图标墨迹 33 像素都放得下。
    #[test]
    fn status_sizes_and_pads_by_tier() {
        let big = status_sizes(1080, 1920);
        assert_eq!((big.h, big.main_px, big.lamp_px), (39 * 3, 0, 0));
        assert!(matches!(big.main, FontSize::S32x48));
        assert!(matches!(big.lamp, FontSize::S16x32));
        let land = status_sizes(1920, 1080);
        assert_eq!((land.h, land.main_px, land.lamp_px), (24 * 3, 0, 0));
        assert!(land.main == big.main && land.lamp == big.lamp, "same type sizes in both orientations");
        let compact = status_sizes(800, 600);
        assert_eq!((compact.h, compact.main_px, compact.lamp_px), (40, 19, 16));
        assert_eq!((status_pad_for(big.density), status_icon_gap_for(big.density)), (48, 24));
        assert_eq!((status_pad_for(compact.density), status_icon_gap_for(compact.density)), (27, 13));
        assert_eq!(status_dims_for(icons::STATUS_BATTERY, compact.density), (36, 25));
    }

    #[test]
    fn wallpaper_cover_crop_takes_the_middle_band_in_phone_landscape() {
        let (sw, ch, y0) = wallpaper_cover_crop(135, 240, 1920, 1080).expect("landscape crops");
        assert_eq!((sw, ch, y0), (135, 76, 82));
        assert_eq!(y0, 240 - ch - y0, "symmetric top and bottom");
        let grown = (ch as u64 * 1920 + (sw / 2) as u64) / sw as u64;
        assert!(grown.abs_diff(1080) <= 2, "the band grows to the screen height: {grown}");
        assert_eq!(wallpaper_cover_crop(135, 240, 1080, 1920), None, "portrait is not cropped");
        // 800x600 is also landscape under the unified model -> crops cleanly to 4:3 middle band.
        assert_eq!(wallpaper_cover_crop(135, 240, 800, 600), Some((135, 101, 69)));
        assert_eq!(wallpaper_cover_crop(0, 240, 1920, 1080), None);
        assert_eq!(wallpaper_cover_crop(135, 240, 1920, 0), None);
        assert_eq!(wallpaper_cover_crop(1000, 10, 1920, 1080), Some((1000, 10, 0)));
        assert_eq!(wallpaper_cover_crop(1, 240, 4000, 1080), Some((1, 1, 119)));
    }

    #[test]
    fn desktop_geometry_by_orientation() {
        let p = desktop_geometry(berry_guiproto::display_spec(1080, 1920)).expect("phone portrait");
        assert_eq!(
            (p.grid_cols, p.grid_rows, p.grid_top, p.grid_w, p.grid_h, p.dock_h, p.filler),
            (4, 5, 45, 1008, 1264, 234, 109),
        );
        let l = desktop_geometry(berry_guiproto::display_spec(1920, 1080)).expect("phone landscape");
        assert_eq!(
            (l.grid_cols, l.grid_rows, l.grid_top, l.grid_w, l.grid_h, l.dock_h, l.filler),
            (6, 2, 72, 1520, 496, 234, 70),
        );
        let s = desktop_geometry(berry_guiproto::display_spec(800, 600)).expect("800x600 unified");
        assert_eq!(
            (s.grid_cols, s.grid_rows, s.grid_top, s.grid_gap, s.item_h, s.icon_px, s.grid_w, s.grid_h, s.dock_h, s.dock_w, s.filler),
            (5, 2, 40, 9, 133, 90, 701, 275, 130, 556, 32),
        );
        for spec in [
            berry_guiproto::display_spec(1080, 1920),
            berry_guiproto::display_spec(1920, 1080),
            berry_guiproto::display_spec(800, 600),
            berry_guiproto::display_spec(1280, 800),
            berry_guiproto::display_spec(1440, 2560),
        ] {
            let g = desktop_geometry(spec).expect("unified display");
            let column = spec.status_h() + g.grid_top + g.grid_h + DOT_ROW_H + g.filler + g.dock_h + crate::display::bottom_bar_h(spec);
            assert_eq!(column, spec.h, "{spec:?}: the column closes exactly");
            assert!(g.grid_w <= spec.w && g.dock_w <= spec.w, "{spec:?}: grid & dock fit horizontally");
        }
        assert_eq!((p.grid_cols * p.grid_rows, l.grid_cols * l.grid_rows), (20, 12), "20 cells per page in portrait, 12 in landscape");
        assert!(l.grid_w <= 1920 && l.grid_w % 2 == 1920 % 2, "the landscape grid fits and is centred");
    }

    /// 窄窗缩格契约：每列只分到 grid_w/cols，图标 + 两侧内边距铺不进就按 slot/need 等比缩——
    /// 任意显示/密度下 `icon_px ≤ grid_w/cols`（图标本体不互相压；内边距可被列吃掉），列数不动，纵向列闭合仍精确。
    /// 异形屏·折叠中间带：竖带落在较宽的一半（相等取左）、横带把桌面推到下半屏；零安全区逐像素同。
    #[test]
    fn hinge_maps_to_the_wider_pane_or_below_band() {
        let spec = berry_guiproto::display_spec(1080, 1920);
        let zero = desktop_geometry_with_wm(spec, &berry_guiproto::WM_INSETS_ZERO).unwrap();
        assert_eq!(Some(zero), desktop_geometry(spec), "零安全区零漂移");
        // 竖带 x=530 w=20：左 530 / 右 530 相等 → 取左 → 右半当 cutout_r=550。
        let g = desktop_geometry_with_wm(spec, &berry_guiproto::WmInsets {
            hinge: berry_guiproto::Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 90 }, ..berry_guiproto::WM_INSETS_ZERO
        }).unwrap();
        assert!(g.grid_x0 + g.grid_w <= 530, "网格在左半：{}..{}", g.grid_x0, g.grid_x0 + g.grid_w);
        assert!(g.dock_x0 + g.dock_w <= 530, "坞也在左半");
        // 竖带 x=400 w=40：右半 640 > 左 400 → 取右 → cutout_l=440。
        let g = desktop_geometry_with_wm(spec, &berry_guiproto::WmInsets {
            hinge: berry_guiproto::Hinge { x: 400, y: 0, w: 40, h: 1920, angle_deg: 90 }, ..berry_guiproto::WM_INSETS_ZERO
        }).unwrap();
        assert!(g.grid_x0 >= 440 && g.grid_x0 + g.grid_w <= 1080, "网格在右半");
        // 横带 y=500 h=30：桌面在带下——grid_top 至少抬到 530 − status_h。
        let g = desktop_geometry_with_wm(spec, &berry_guiproto::WmInsets {
            hinge: berry_guiproto::Hinge { x: 0, y: 500, w: 1080, h: 30, angle_deg: 90 }, ..berry_guiproto::WM_INSETS_ZERO
        }).unwrap();
        assert_eq!(g.grid_top, (530u32).saturating_sub(spec.status_h()).max(45), "带底即顶部 cutout");
        // 安全区里的侧 cutout 与 hinge 叠加取 max。
        let g = desktop_geometry_with_wm(spec, &berry_guiproto::WmInsets {
            cutout_left: 60, hinge: berry_guiproto::Hinge { x: 400, y: 0, w: 40, h: 1920, angle_deg: 90 }, ..berry_guiproto::WM_INSETS_ZERO
        }).unwrap();
        assert!(g.grid_x0 >= 440);
    }

    /// 姿态：展平的铰链只是缝（几何同无铰链）；合上不出布局；半开两半各一张几何（窄半按窄窗缩格，坞留边内）。
    #[test]
    fn posture_decides_whole_screen_two_panes_or_no_layout() {
        let spec = berry_guiproto::display_spec(1080, 1920);
        let flat = desktop_geometry(spec).unwrap();
        let ins_flat = berry_guiproto::WmInsets { hinge: berry_guiproto::Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 180 }, ..berry_guiproto::WM_INSETS_ZERO };
        assert_eq!(desktop_geometry_with_wm(spec, &ins_flat), Some(flat), "展平：带只是缝，不分裂");
        assert_eq!(desktop_panes(spec, &ins_flat), Some(PanesGeometry::Flat(flat)));
        let ins_closed = berry_guiproto::WmInsets { hinge: berry_guiproto::Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 0 }, ..berry_guiproto::WM_INSETS_ZERO };
        assert_eq!(desktop_geometry_with_wm(spec, &ins_closed), None, "合上：内屏不出布局");
        assert_eq!(desktop_panes(spec, &ins_closed), Some(PanesGeometry::Closed));
        let ins_half = berry_guiproto::WmInsets { hinge: berry_guiproto::Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 90 }, ..berry_guiproto::WM_INSETS_ZERO };
        let Some(PanesGeometry::Half(Some(left), Some(right))) = desktop_panes(spec, &ins_half) else { panic!("半开两半") };
        assert_eq!(left.grid_cols, right.grid_cols, "等宽两半同列");
        for g in [left, right] {
            assert!(g.grid_w <= 530, "半宽 530：网格装进半屏（缩格律）");
            assert!(g.dock_w <= 530, "坞也在半屏内");
            assert!(g.grid_cols >= 4, "列数下限 4");
        }
    }

    /// 异形屏·侧 cutout：网格与坞在 `[cutout_l, w − cutout_r]` 可用区居中（`grid_x0/dock_x0` 给左沿），
    /// 横屏列数按可用宽算；无 cutout → `grid_x0 == (w − grid_w)/2`（与改前居屏中逐像素同）。
    #[test]
    fn side_cutouts_center_grid_and_dock_in_the_available_band() {
        // 零 cutout：居屏中（竖屏与横屏）。
        for spec in [berry_guiproto::display_spec(1080, 1920), berry_guiproto::display_spec(1920, 1080)] {
            let g = desktop_geometry(spec).unwrap();
            assert_eq!(g.grid_x0, (spec.w - g.grid_w) / 2, "{spec:?}: 居屏中");
            assert_eq!(g.dock_x0, (spec.w - g.dock_w) / 2, "{spec:?}: 坞居屏中");
        }
        // 横屏侧边挖孔：左 120 / 右 60 → 可用区 [120, 1860]，网格与坞都在区内且居中。
        let spec = berry_guiproto::display_spec(1920, 1080);
        let g = desktop_geometry_with_insets(spec, 0, 120, 60).unwrap();
        assert!(g.grid_x0 >= 120 && g.grid_x0 + g.grid_w <= 1860, "网格在可用区：{}..{}", g.grid_x0, g.grid_x0 + g.grid_w);
        assert_eq!(g.grid_x0, 120 + (1740 - g.grid_w) / 2, "可用区内居中");
        assert!(g.dock_x0 >= 120 && g.dock_x0 + g.dock_w <= 1860, "坞在可用区");
        // 挖孔宽到吃掉两列：可用宽 1320 → 横屏列数从 6 收到 4。
        let wide = desktop_geometry_with_insets(spec, 0, 600, 0).unwrap();
        assert_eq!(wide.grid_cols, 4, "列数按可用宽算");
        assert!(wide.grid_x0 >= 600 && wide.grid_x0 + wide.grid_w <= 1920);
        // 竖屏侧 cutout：容器 = 可用宽减边，左沿 = cutout_l + 边。
        let p = desktop_geometry_with_insets(berry_guiproto::display_spec(1080, 1920), 0, 80, 0).unwrap();
        assert_eq!(p.grid_x0, 80 + (1000 - p.grid_w) / 2);
        assert!(p.grid_x0 + p.grid_w <= 1080);
    }

    /// 异形屏：顶部 cutout 高于「状态栏 + 原留白」的那部分把网格往下推（行数随页区重算、列闭合精确）；
    /// cutout 在原留白内（普通手机）→ 与无 inset 逐像素同；Desktop 无状态栏 → cutout 直接抬 grid_top。
    #[test]
    fn top_cutout_pushes_grid_below_status_bar() {
        // 竖屏 3×：状态栏 117px、状态栏下本来留 45px；刘海 200px 要再让 83 → grid_top 从 45 抬到 83
        //（+38——"只抬 inset − status_h 与原留白之差"；刘海 150 只要 33 < 45 → 不动，逐像素同）。
        let spec = berry_guiproto::display_spec(1080, 1920);
        let plain = desktop_geometry(spec).unwrap();
        assert_eq!(plain.grid_top, 45);
        assert_eq!(desktop_geometry_with_top_inset(spec, 150), Some(plain), "刘海在原留白内 → 不动");
        let notched = desktop_geometry_with_top_inset(spec, 200).unwrap();
        assert_eq!(notched.grid_top, 83, "只抬到 inset − status_h");
        assert!(notched.grid_rows <= plain.grid_rows, "页区变短行数不减");
        let column = spec.status_h() + notched.grid_top + notched.grid_h + DOT_ROW_H + notched.filler + notched.dock_h + crate::display::bottom_bar_h(spec);
        assert_eq!(column, spec.h, "列闭合精确");
        // 刘海不高于状态栏（90 < 117）→ 零漂移。
        assert_eq!(desktop_geometry_with_top_inset(spec, 90), Some(plain));
        assert_eq!(desktop_geometry_with_top_inset(spec, 0), Some(plain));
        // Desktop 横屏无状态栏：cutout 120 直接抬 grid_top。
        let desk = berry_guiproto::display_spec_at_shell(1920, 1080, berry_guiproto::Density::THREE, 4);
        let d0 = desktop_geometry(desk).unwrap();
        let d1 = desktop_geometry_with_top_inset(desk, 120).unwrap();
        assert_eq!(d1.grid_top, d0.grid_top.max(120));
        assert!(d1.grid_rows <= d0.grid_rows);
    }

    /// 窄窗缩格契约：每列只分到 grid_w/cols，图标本体铺不进就按 slot/need 等比缩——
    #[test]
    fn narrow_desktop_window_scales_icons_to_fit_slots() {
        for spec in [
            berry_guiproto::display_spec_at_shell(400, 700, berry_guiproto::Density::TWO, 4),
            berry_guiproto::display_spec_at_shell(320, 480, berry_guiproto::Density::TWO, 3),
            // 窄横窗：列数钳在 4 列下限、容器 456 → slot 114 < 图标 162 → 同样缩格。
            berry_guiproto::display_spec_at_shell(600, 400, berry_guiproto::Density::THREE, 4),
            berry_guiproto::display_spec_at_shell(1920, 1080, berry_guiproto::Density::THREE, 4),
            // 手表：466×466 @2×（233 vp）3 列、坞四段按宽等比缩——图标 108 ≤ slot 123 不缩，列闭合。
            berry_guiproto::display_spec_at_shell(466, 466, berry_guiproto::Density::TWO, 1),
            // 平板竖屏 1600×2560 @2.5? 用整数 5/2 密度：5 列。
            berry_guiproto::display_spec_at_shell(1600, 2560, berry_guiproto::Density::new(5, 2), 3),
            berry_guiproto::display_spec(1080, 1920),
            berry_guiproto::display_spec(800, 600),
        ] {
            let g = desktop_geometry(spec).expect("geometry");
            let slot = g.grid_w / g.grid_cols;
            assert!(g.icon_px <= slot, "{spec:?}: icon {} <= slot {}（内边距可被列吃掉）", g.icon_px, slot);
            assert!(g.icon_px >= 8 && g.item_h >= 1, "{spec:?}: 缩格有下限");
            let column = spec.status_h() + g.grid_top + g.grid_h + DOT_ROW_H + g.filler + g.dock_h + crate::display::bottom_bar_h(spec);
            assert_eq!(column, spec.h, "{spec:?}: the column closes exactly");
        }
        // 基准 3× 竖屏：铺得下 → 不缩（与改前逐像素同：图标 162 / 格高 240 / 内边距 9）。
        let p = desktop_geometry(berry_guiproto::display_spec(1080, 1920)).unwrap();
        assert_eq!((p.icon_px, p.item_h, p.item_pad), (162, 240, 9));
        // 400px 窄窗 @2× 确实缩了（修前 icon 108 + pad 8 > slot 58）。
        let n = desktop_geometry(berry_guiproto::display_spec_at_shell(400, 700, berry_guiproto::Density::TWO, 4)).unwrap();
        assert!(n.icon_px < 108, "缩格生效：{}", n.icon_px);
    }

    /// 伸缩自如：宽屏上 Tablet/Desktop 的横屏网格真放宽到 8 列（形态律的"放宽列数"要能到达几何）；
    /// 手机在同一块屏上仍是 6×2（12 格/页契约）。
    #[test]
    fn wide_desktop_landscape_grid_reaches_eight_columns() {
        // 4K 桌面显示器按 3× 走（1280 vp 逻辑宽——显示器不像手机随分辨率抬密度）；手机档同屏同密度仍 6 列。
        for shell in [3u8, 4] {
            let spec = berry_guiproto::display_spec_at_shell(3840, 2160, berry_guiproto::Density::THREE, shell);
            assert!(spec.landscape);
            let g = desktop_geometry(spec).expect("wide desktop landscape");
            assert_eq!(g.grid_cols, 8, "shell {shell}: 4K 横屏放宽到 8 列（此前形态律之前就被钳到 6）");
            assert!(g.grid_w <= spec.w, "grid fits");
        }
        let phone = berry_guiproto::display_spec_at_shell(3840, 2160, berry_guiproto::Density::THREE, 2);
        let g = desktop_geometry(phone).expect("wide phone landscape");
        assert_eq!(g.grid_cols, 6, "手机横屏恒 6 列");
    }

    #[test]
    fn icon_grid_shape_follows_shell_without_changing_phone_default() {
        assert_eq!(icon_grid_shape_for_shell(0, false, GRID_COLS_PORTRAIT), (4, 5, 2));
        assert_eq!(icon_grid_shape_for_shell(0, true, 6), (6, 2, 1));
        assert_eq!(icon_grid_shape_for_shell(1, false, 6), (3, 4, 2));
        assert_eq!(icon_grid_shape_for_shell(2, false, 6), (4, 5, 2));
        assert_eq!(icon_grid_shape_for_shell(3, false, 4), (5, 4, 2));
        assert_eq!(icon_grid_shape_for_shell(3, true, 6), (6, 2, 1));
        assert_eq!(icon_grid_shape_for_shell(4, false, 4), (6, 3, 1));
        assert_eq!(icon_grid_shape_for_shell(4, true, 6), (6, 2, 1));
        assert_eq!(icon_grid_shape_for_shell(9, true, 6), (6, 2, 1), "未知形态零漂移");
        // 上界放到 8 后：手机/未知形态仍钳回 6（12 格/页契约），Tablet/Desktop 真能放宽到 8。
        assert_eq!(icon_grid_shape_for_shell(0, true, 8), (6, 2, 1), "手机横屏恒 ≤ 6 列");
        assert_eq!(icon_grid_shape_for_shell(9, true, 8), (6, 2, 1), "未知形态同手机");
        assert_eq!(icon_grid_shape_for_shell(3, true, 8), (8, 2, 1), "Tablet 横屏放宽到 8");
        assert_eq!(icon_grid_shape_for_shell(4, true, 8), (8, 2, 1), "Desktop 横屏放宽到 8");
    }

    /// 两组宽推算：左组 = 时钟 + 间距 + 灯位预留；常规档余量 = 视口减两侧留白与两组；
    /// 窄屏饱和归零不回卷。
    #[test]
    fn status_group_widths_saturates() {
        let lamps = 24 + 16 + 24 + 16;
        let (l, r, slack) = status_group_widths(1080, 48, 24, 160, lamps, 47, 65, 64);
        assert_eq!(l, 160 + 24 + lamps);
        assert_eq!(r, 47 + 24 + 65 + 24 + 64);
        assert_eq!(slack, 1080 - 96 - l - r);
        let (_, _, zero) = status_group_widths(100, 48, 24, 160, lamps, 47, 65, 64);
        assert_eq!(zero, 0);
    }

    /// 右组三枚图标的次序：从左到右 WiFi、蜂窝信号、电池（电池贴右沿）——建树与
    /// 测试同取这一处。
    #[test]
    fn status_right_icons_order_is_wifi_signal_battery() {
        assert_eq!(STATUS_RIGHT_ICONS, [icons::STATUS_WIFI, icons::STATUS_SIGNAL, icons::STATUS_BATTERY]);
        assert!(STATUS_ICONS_SIMULATED, "信号/WiFi/电池没有真值源——诊断行与文档靠这一位如实");
    }

    /// 主流手机排布（owner 2026-12-02）加 2026-12-03 的两处收口：顶栏只有时刻、贴着左留白
    /// （16vp），两枚指示灯跟在时钟后面；右组从左到右 WiFi、蜂窝信号、电池，电池贴右留白；
    /// 中间是余量，两组不重叠、不出屏。大档与紧凑档各量一遍。
    #[test]
    fn status_bar_shows_only_the_time_left_and_icons_right() {
        for (vp_w, vp_h) in [(1080u32, 1920u32), (1920, 1080), (800, 600), (1280, 800), (1440, 2560)] {
            let mut ui = UiMain::new(vp_w, vp_h);
            let nodes = bar(&mut ui, vp_w, vp_h, b"09:30");
            ui.layout();
            let r = |n| tup(&ui, n);
            let (clock, busy, breath, left, right) =
                (r(nodes.clock), r(nodes.busy), r(nodes.breath), r(nodes.left), r(nodes.right));
            let [wifi, sig, bat] = nodes.icons.map(r);
            let spec = berry_guiproto::display_spec(vp_w, vp_h);
            let (pad, edge) = (status_pad_for(spec.density) as i32, vp_w as i32 - status_pad_for(spec.density) as i32);
            assert_eq!(clock.0, pad, "vp {vp_w}: the clock sits against the left padding");
            assert!(clock.0 + clock.2 <= busy.0 && busy.0 <= breath.0, "vp {vp_w}: the lamps follow the clock");
            assert!(breath.0 + breath.2 <= right.0, "vp {vp_w}: slack between the two groups");
            assert_eq!(left.0, pad, "vp {vp_w}: the left group starts at the left padding");
            assert!(wifi.0 < sig.0 && sig.0 < bat.0, "vp {vp_w}: wifi, then cellular, then battery");
            assert_eq!(bat.0 + bat.2, edge, "vp {vp_w}: the battery sits against the right padding");
            assert_eq!(right.0 + right.2, edge, "vp {vp_w}: the right group sits against the right padding");
            // 统一显示模型下所有分辨率的图标与时钟都完整落在状态栏内，零探出。
            for b in [clock, wifi, sig, bat] {
                let status_h = status_sizes(vp_w, vp_h).h as i32;
                assert!(b.1 >= 0 && b.1 + b.3 <= status_h, "vp {vp_w}: node {b:?} inside bar h={status_h}");
                assert!((b.1 + b.3 / 2 - status_h / 2).abs() <= 1, "vp {vp_w}: vertically centred");
            }
        }
    }

    /// 时钟与灯位的宽按当前度量现量，不按「字格宽 × 字节数」估（收尾后的遗漏审计）：换一份
    /// 「每字节 10 像素」的度量供件，左组宽按时钟加最宽上下午（12 字节 = 120px）+ 24 + 灯位预留；
    /// 右组贴着右留白；中间余量 = 视口宽减两侧留白与两组宽。
    #[test]
    fn status_widths_come_from_the_text_metrics_not_from_bitmap_cells() {
        let mut ui = UiMain::new(1080, 1920);
        ui.set_text_metrics(&TenPerPixel);
        let nodes = bar(&mut ui, 1080, 1920, b"09:30");
        ui.layout();
        let left = tup(&ui, nodes.left);
        let right = tup(&ui, nodes.right);
        let lamps = 24 + 10 + 24 + 10;
        let worst_clock = 12 * 10; // "上午 00:00" = 12 bytes * 10 px
        assert_eq!(left.2, (worst_clock + 24 + lamps) as i32, "the left group is measured with the metrics provider");
        // 右组 = WiFi + 缝 + 蜂窝信号 + 缝 + 电池（三面各自的源尺寸，不走文字度量）。
        let [wifi, sig, bat] = STATUS_RIGHT_ICONS.map(|id| status_dims(id).0 as i32);
        let gap = status_icon_gap(true) as i32;
        assert_eq!(right.2, wifi + gap + sig + gap + bat);
        let pad = status_pad(true) as i32;
        assert_eq!(right.0 + right.2, 1080 - pad, "the right group sits against the right padding");
        assert_eq!(right.0 - (left.0 + left.2), 1080 - 2 * pad - left.2 - right.2, "the slack is what is left");
    }

    #[test]
    fn format_status_clock_handles_24h_and_12h_per_language() {
        let mut buf = [0u8; STATUS_CLOCK_MAX];
        let c24 = berry_locale::clock(berry_locale::HourCycle::H23, 13 * 3600 + 5 * 60);
        let n = format_status_clock(c24, berry_locale::Lang::ZhHans, &mut buf);
        assert_eq!(&buf[..n], b"13:05");
        let c12_am = berry_locale::clock(berry_locale::HourCycle::H12, 9 * 3600 + 30 * 60);
        let n = format_status_clock(c12_am, berry_locale::Lang::En, &mut buf);
        assert_eq!(&buf[..n], b"09:30 AM");
        let c12_pm = berry_locale::clock(berry_locale::HourCycle::H12, 13 * 3600 + 5 * 60);
        let n = format_status_clock(c12_pm, berry_locale::Lang::En, &mut buf);
        assert_eq!(&buf[..n], b"01:05 PM");
        let n = format_status_clock(c12_pm, berry_locale::Lang::ZhHans, &mut buf);
        let mut want = alloc::vec::Vec::new();
        want.extend_from_slice(berry_locale::Lang::ZhHans.meridiem(true));
        want.extend_from_slice(b" 01:05");
        assert_eq!(&buf[..n], want.as_slice());
    }

    /// 左组的矩形建树后不变，时钟换字与灯翻字都在它里面：按真 flush 序列（layout → 丢弃
    /// 累积 damage → invalidate → 看还回的矩形）标左组一个节点，还回的矩形盖得住时钟与此刻
    /// 有面积的灯。度量用比例数字（时钟忽宽忽窄、灯跟着挪）与设备形态（空格零宽）两种各走
    /// 一遍：左组的宽按时钟的最坏宽记，怎么换字都不探出去。两档各量一遍。
    ///
    /// 断言的话用 ASCII：源码字串字面量里的非 ASCII 码点会进开机日志的字形子集
    /// （`tools/gen-bootlog-cjk.py` 扫 kernel/、user/、drivers/，src 里的测试也算），
    /// 多一个字它的重产对拍就红。
    #[test]
    fn left_group_rect_is_fixed_and_covers_clock_and_lamps() {
        for (vp_w, vp_h) in [(1080u32, 1920u32), (1920, 1080), (800, 600)] {
            for proportional in [false, true] {
                let mut ui = UiMain::new(vp_w, vp_h);
                if proportional {
                    ui.set_text_metrics(&NarrowOne);
                } else {
                    ui.set_text_metrics(&SpaceIsZero);
                }
                // First paint is the narrowest time under the proportional metric.
                let nodes = bar(&mut ui, vp_w, vp_h, b"11:11");
                let faces = [(LAMP_OFF, LAMP_OFF), (LAMP_BUSY_ON, LAMP_OFF), (LAMP_OFF, LAMP_BREATH_ON), (LAMP_BUSY_ON, LAMP_BREATH_ON)];
                let mut group: Option<(i32, i32, i32, i32)> = None;
                let mut clock_widths = Vec::new();
                for text in [b"11:11".as_slice(), b"00:00", b"07:41", b"23:59"] {
                    ui.set_text(nodes.clock, text).expect("clock text");
                    for (busy_face, breath_face) in faces {
                        ui.set_text(nodes.busy, busy_face).expect("busy face");
                        ui.set_text(nodes.breath, breath_face).expect("breath face");
                        let _ = ui.layout();
                        let _ = ui.drain_damage();
                        ui.invalidate(nodes.left).expect("left group has bounds");
                        let painted: Vec<_> = ui.damage().iter().map(|p| (p.x, p.y, p.w, p.h)).collect();
                        let left = tup(&ui, nodes.left);
                        if let Some(g) = group {
                            assert_eq!(left, g, "vp {vp_w} proportional={proportional}: the left group rect must not move");
                        }
                        group = Some(left);
                        assert!(painted.iter().any(|&p| covers(p, left)), "vp {vp_w}: the repainted rect does not cover the left group");
                        let clock = tup(&ui, nodes.clock);
                        clock_widths.push(clock.2);
                        assert!(covers(painted[0], clock) && within(clock, left), "vp {vp_w}: the clock must sit inside the left group");
                        for (name, face, lamp) in [("busy", busy_face, tup(&ui, nodes.busy)), ("breath", breath_face, tup(&ui, nodes.breath))] {
                            let lit = face != LAMP_OFF;
                            assert_eq!(lamp.2 > 0, lit, "vp {vp_w}: {name} rect {lamp:?} - the off face must be zero-width and the on face must have area");
                            if lit {
                                assert!(covers(painted[0], lamp) && within(lamp, left), "vp {vp_w}: the lit {name} must sit inside the left group");
                            }
                        }
                    }
                }
                // The metric really makes the clock change width (otherwise the fixed-width account is untested).
                if proportional {
                    assert_ne!(clock_widths[0], clock_widths[faces.len()], "the narrow and wide times differ in width");
                } else {
                    assert!(clock_widths.iter().all(|&w| w == clock_widths[0]));
                }
            }
        }
    }

    /// scrim 动态预混 = 壁纸顶 15 行均值 × 0.5（独立复算对拍）；非空
    /// 域恒可算。（被测函数已退役——测试保活钉板：退役面留函数体，
    /// 像素数学仍被独立对拍执法，复活即有真值护栏。）
    #[test]
    #[allow(deprecated)]
    fn scrim_is_half_of_wallpaper_top_mean() {
        let expect = {
            let (px, w) = icons::wallpaper_top_rows(SCRIM_SAMPLE_ROWS);
            assert!(w > 0 && !px.is_empty());
            let n = px.len() as u64;
            let ch = |shift: u32| -> u8 {
                let s: u64 = px.iter().map(|&p| ((p >> shift) & 0xFF) as u64).sum();
                ((s / n) / 2).min(255) as u8
            };
            Color { r: ch(16), g: ch(8), b: ch(0) }
        };
        assert_eq!(status_scrim(), expect);
    }

    /// 文本叶 spec：域内 Ok；超 64B（TEXT_INLINE）loud Err。
    #[test]
    fn text_spec_enforces_inline_cap() {
        assert!(text_spec(b"ok", TEXT_FG, FontSize::S16x32).is_ok());
        let long = [b'a'; 65];
        assert!(text_spec(&long, TEXT_FG, FontSize::S16x32).is_err());
        let exact = [b'a'; 64];
        assert!(text_spec(&exact, TEXT_FG, FontSize::S16x32).is_ok());
    }

    /// 状态栏整条装配：返时钟节点 + 两枚指示灯空槽（空文本零宽可翻字——frameloop 加载/呼吸灯
    /// 驱动面）；离屏 UiMain 1080×1920 大档。
    #[test]
    fn build_status_bar_assembles_clock_node() {
        let mut ui = UiMain::new(1080, 1920);
        let nodes = bar(&mut ui, 1080, 1920, b"12:00");
        // 时钟节点可 set_text（等长换文路径——帧循环续摆面）。
        assert!(ui.set_text(nodes.clock, b"13:45").is_ok());
        // 指示灯空槽：空文本 ↔ 单字翻转（加载/呼吸灯驱动路径）。
        assert!(ui.set_text(nodes.busy, b"*").is_ok());
        assert!(ui.set_text(nodes.busy, b"").is_ok());
        assert!(ui.set_text(nodes.breath, b"o").is_ok());
        assert!(ui.set_text(nodes.breath, b"").is_ok());
    }

    #[test]
    fn desktop_geometry_fits_all_rational_displays_without_overflow() {
        for (w, h) in [(800u32, 600u32), (1280, 800), (1080, 1920), (1920, 1080), (1440, 2560)] {
            let spec = berry_guiproto::display_spec_for(w, h, None, 1000);
            let g = desktop_geometry(spec).expect("unified display spec yields geometry");
            assert!(g.grid_w <= w, "{w}x{h} grid_w {} exceeds width", g.grid_w);
            let total_h = spec.status_h() + g.grid_top + g.grid_h + DOT_ROW_H + g.dock_h + crate::display::bottom_bar_h(spec);
            assert!(total_h <= h, "{w}x{h} total_h {total_h} exceeds height {h}");
        }
    }

    /// 用户显示比例 80% 到 140%、步进 5%，各面板两个朝向：整列恰好合拢，网格与坞都不出屏，行数在
    /// 下限与上表之间，坞铺不下时整条等比收身（段宽之和恰好等于收身后的总宽）。
    #[test]
    fn desktop_geometry_fits_at_every_user_display_scale() {
        for (w, h) in [(800u32, 600u32), (1080, 1920), (1088, 1920), (1920, 1080), (1440, 2560)] {
            let base = berry_guiproto::display_spec(w, h);
            for permille in (800..=1400).step_by(50) {
                let spec = berry_guiproto::display_spec_for(w, h, None, permille);
                let g = desktop_geometry(spec).expect("unified display spec yields geometry");
                let column = spec.status_h() + g.grid_top + g.grid_h + DOT_ROW_H + g.filler + g.dock_h + crate::display::bottom_bar_h(spec);
                assert_eq!(column, spec.h, "{w}x{h} @{permille}: the column closes exactly");
                assert!(g.grid_w <= spec.w && g.dock_w <= spec.w, "{w}x{h} @{permille}: grid & dock fit horizontally");
                let (cols_full, rows_full, rows_min) =
                    if spec.landscape { (GRID_COLS_LANDSCAPE, GRID_ROWS_LANDSCAPE, GRID_ROWS_MIN_LANDSCAPE) } else { (GRID_COLS_PORTRAIT, GRID_ROWS_PORTRAIT, GRID_ROWS_MIN_PORTRAIT) };
                assert!(g.grid_cols <= cols_full && (rows_min..=rows_full).contains(&g.grid_rows), "{w}x{h} @{permille}: {}x{}", g.grid_cols, g.grid_rows);
                assert_eq!(g.dock_seg_w.iter().sum::<u32>(), g.dock_w, "{w}x{h} @{permille}: the four segments make the dock");
                // 一页至少四格：比例再大，桌面一页也摆得下四个应用（摆不下的去「应用」页，那里的清单不随格数变）。
                assert!(g.grid_cols as usize * g.grid_rows as usize >= 4, "{w}x{h} @{permille}: {}x{}", g.grid_cols, g.grid_rows);
                if permille == 1000 {
                    let plain = desktop_geometry(base).expect("base");
                    assert_eq!((g.grid_cols, g.grid_rows, g.dock_w, g.dock_h), (plain.grid_cols, plain.grid_rows, plain.dock_w, plain.dock_h));
                }
            }
        }
    }

    /// 1080×1920 竖屏：面板基准下 4×5；显示比例 110% 起四行（页区放不下五行）；140% 三行、坞铺不下
    /// 1402 像素，整条收身到 980 像素（网格留边 50 之内的全部），高与命中内缩同比例。
    #[test]
    fn portrait_rows_and_dock_follow_the_user_display_scale() {
        let at = |permille: u32| desktop_geometry(berry_guiproto::display_spec_for(1080, 1920, None, permille)).expect("portrait");
        assert_eq!((at(800).grid_rows, at(1000).grid_rows, at(1050).grid_rows), (5, 5, 5));
        let g110 = at(1100);
        assert_eq!(g110.grid_rows, 4, "five 88dp rows no longer fit under the dots and the dock");
        let g140 = at(1400);
        assert_eq!((g140.grid_cols, g140.grid_rows, g140.icon_px), (4, 3, 227));
        assert_eq!((g140.dock_w, g140.dock_seg_w, g140.dock_seg_w.iter().sum::<u32>()), (980, [245, 245, 245, 245], 980));
        assert_eq!((g140.dock_h, g140.dock_inset), (229, 24));
        assert_eq!(g140.filler, 207, "the column closes with the slack above the dots");
        assert_eq!(at(1000).dock_w, 1002, "the dock is untouched at the panel base");
    }

    #[test]
    fn fit_dock_scales_as_a_whole_or_not_at_all() {
        let seg = [251, 250, 250, 251];
        assert_eq!(fit_dock(seg, 234, 24, 2000), (1002, 234, seg, 24), "fits: untouched");
        let (w, h, out, inset) = fit_dock(seg, 234, 24, 501);
        assert_eq!((w, h, out, inset), (501, 117, [126, 125, 125, 125], 12));
        for width in 0..1002 {
            let (w, _, parts, _) = fit_dock(seg, 234, 24, width);
            assert_eq!((w, parts.iter().sum::<u32>()), (width, width));
            assert_eq!(parts.iter().filter(|&&x| x != 0).count(), width.min(4) as usize);
        }
    }

    #[test]
    fn compact_landscape_grid_uses_actual_tracks_and_preserves_dock_hits() {
        for shell in [1, 2, 3, 4] {
            for (w, h) in [(600, 400), (960, 520), (320, 220), (1080, 1920)] {
                let spec = berry_guiproto::display_spec_at_shell(w, h, berry_guiproto::Density::THREE, shell);
                let Some(g) = desktop_geometry(spec) else { assert!(h < 400); continue };
                let track = (g.grid_w - (g.grid_cols - 1) * g.grid_gap) / g.grid_cols;
                assert!(g.grid_w <= w && g.icon_px <= track, "{spec:?} {g:?}");
                assert!(g.dock_h > g.dock_inset * 2 && g.dock_seg_w.iter().all(|v| *v > g.dock_inset * 2));
                assert_eq!(spec.status_h() + g.grid_top + g.grid_h + DOT_ROW_H + g.filler + g.dock_h + crate::display::bottom_bar_h(spec), h);
            }
        }
        let tiny = berry_guiproto::display_spec_at_shell(600, 400, berry_guiproto::Density::THREE, 4);
        assert!(desktop_geometry(tiny).unwrap().dock_h >= 60);
        assert_eq!(desktop_geometry_with_insets(tiny, 0, 260, 300), None);
    }

    /// 五形态网格规约逐格钉板：无头两个朝向都无壳；其余四形态 × 两朝向共八格，每格五个字段
    /// 都是产品契约。手机行与同文件的现役手机外壳几何同源（见下一条）——横屏是 6 满列，不是另起的一套数。
    #[test]
    fn five_form_grid_table_is_pinned_cell_by_cell() {
        for landscape in [false, true] {
            assert_eq!(grid_spec_for_form(ShellForm::ServerHeadless, landscape), None, "headless l={landscape}");
        }
        let g = |form: ShellForm, landscape: bool| grid_spec_for_form(form, landscape).expect("GUI form has a grid");
        let cell = |cols, margin_vp, item_vp, status_h_vp, show_dock| {
            ShellGridSpec { cols, margin_vp, item_vp, status_h_vp, show_dock }
        };
        for landscape in [false, true] {
            assert_eq!(g(ShellForm::Watch, landscape), cell(1, 8, 64, 24, false), "watch l={landscape}");
            assert_eq!(g(ShellForm::Desktop, landscape), cell(8, 24, 96, 36, true), "desktop l={landscape}");
        }
        assert_eq!(g(ShellForm::Phone, false), cell(4, 12, 80, 39, true), "phone portrait");
        assert_eq!(g(ShellForm::Phone, true), cell(6, 12, 80, 39, true), "phone landscape = six full columns");
        assert_eq!(g(ShellForm::Tablet, false), cell(6, 20, 92, 40, true), "tablet portrait");
        assert_eq!(g(ShellForm::Tablet, true), cell(8, 20, 92, 40, true), "tablet landscape");
    }

    /// 手机行就是现役手机外壳的几何：满列数等于 [`desktop_geometry`] 在标准 3× 屏上现算的列数
    /// （竖屏 4、横屏 6），留边、格高、状态栏高取同文件的常量。规约若与现役几何分叉，这里先红。
    #[test]
    fn phone_form_grid_matches_the_live_desktop_geometry() {
        for (w, h, landscape) in [(1080, 1920, false), (1920, 1080, true)] {
            let spec = grid_spec_for_form(ShellForm::Phone, landscape).expect("phone has a grid");
            let live = desktop_geometry(berry_guiproto::display_spec(w, h)).expect("phone geometry");
            assert_eq!(spec.cols, live.grid_cols, "{w}x{h}: spec columns = live full columns");
            assert_eq!(live.grid_cols, if landscape { 6 } else { 4 }, "{w}x{h}: live columns at 3x");
        }
        let p = grid_spec_for_form(ShellForm::Phone, false).expect("phone has a grid");
        assert_eq!((p.margin_vp, p.item_vp, p.status_h_vp), (OH_GRID_MARGIN_VP, OH_ITEM_VP, OH_STATUS_H));
    }
}
