//! recents —— iOS 式卡片多任务切换器的纯几何与弹簧控制器（2026-12-03 桌面三件步骤 11/12/13）。
//!
//! 纯 `no_std`、零分配、零 `unsafe`、零系统调用，宿主测试全覆盖：
//!
//! - 两种排布（[`CardLayout`]），缺省是卡片堆叠（2026-12-04 起；此前缺省是悬浮卡片——owner 在云桌面
//!   上指出「中间那张在最上面」不是 iOS 的堆法）：
//!   - [`CardLayout::Stacked`]（卡片堆叠，照 iOS）：最新应用的卡在最前——最右、最上；旧应用压在它
//!   左后方，左沿各向左错开一截（第 1 层约 19% 卡宽、再往左一张比一张窄）并略缩，各卡共用一条
//!   竖向中线；从旧到新依次叠画。滑向旧应用时前卡顺手指 1:1 向右滑出，下一张从它左后方露出来；
//!   滑过一个卡位后前卡留在屏右露出约四分之一屏宽（2026-12-05 照 iOS 实测重排：卡片是整屏等比
//!   缩小，比例与排布见 [`CARD_SCALE`]、[`stack_offset`]，测试 `stacked_*` 逐值对着实测核）；
//!   - [`CardLayout::Floating`]（悬浮卡片，设置里可选）：居中一张主卡，左右各露邻卡一截并略缩略低，
//!   外卡先画、居中卡压顶。
//! - 同一套手势与临界阻尼弹簧控制器（[`SwitcherCtrl`]）：
//!   - 与 iOS 同向：下标 0 是最近用过的应用，旧应用排在左侧，手指向右滑把旧卡拉进视野；
//!   - 横拖 1:1 跟手、两端橡皮筋阻尼、松手按初速度投影吸附；
//!   - 竖向上滑抬起卡片，越过阈值（高度 26%）或上甩速度过阈（750 px/s）甩出顶部并通知关掉
//!     对应应用，否则弹回；
//!   - 进出缩放弹簧（全屏应用 ↔ 卡片位）支持中途触屏打断并接管；
//!   - 开应用放大动画（[`OpenZoom`]，2026-12-04）：点桌面图标开应用时，一张卡从图标位放大到
//!     应用窗位——与切换器收口同一支弹簧反着走，几何与时机是纯函数。

use berry_guiproto::Density;

/// 切换器最多同时容纳的卡片数（与 `berry_appproto::LIVE_MAX` 对齐）。
pub const RECENTS_MAX: usize = 8;

/// 卡片排布模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardLayout {
    /// 悬浮卡片（水平轮播）。
    Floating,
    /// 卡片堆叠（iOS 扇形叠卡）。
    Stacked,
}

impl CardLayout {
    /// 设置文件单字节解码：0 = 卡片堆叠（缺省——键缺席也按 0），1 = 悬浮卡片。2026-12-04 起两个值
    /// 对调：此前 0 是悬浮卡片，缺省跟着走的是「中间那张在最上面」；对调后没改过这一项的盘
    /// 一开机就是 iOS 的堆法。
    pub const fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Stacked),
            1 => Some(Self::Floating),
            _ => None,
        }
    }

    pub const fn to_byte(self) -> u8 {
        match self {
            Self::Stacked => 0,
            Self::Floating => 1,
        }
    }
}

/// 切换器视口与内容带几何（来自启动器视口与状态栏/导航带高度）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwitcherViewport {
    pub vp_w: u32,
    pub vp_h: u32,
    /// 状态栏下沿（卡片与标题不得压进状态栏）。
    pub content_top: u32,
    /// 导航带上沿（卡片不得压进导航带）。
    pub content_bottom: u32,
    /// 卡片上方图标+应用名标题行预留高度。
    pub header_h: u32,
    /// 拖动与点击的分界闲散（像素：大档 24、紧凑 8）。
    pub slop: i32,
}

impl SwitcherViewport {
    pub fn content_h(&self) -> u32 {
        self.content_bottom.saturating_sub(self.content_top).max(1)
    }
}

/// 单张卡片在当前帧里的落位（屏幕坐标）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CardPose {
    /// 对应活应用列表的序号（0 = 最近使用）。
    pub idx: usize,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    /// 卡片上方标题栏（图标 + 应用名）的 y 坐标。
    pub header_y: i32,
    pub visible: bool,
}

const EMPTY_POSE: CardPose = CardPose {
    idx: 0,
    x: 0,
    y: 0,
    w: 0,
    h: 0,
    header_y: 0,
    visible: false,
};

/// 卡片是整屏快照的等比缩小（两种排布共用）：缩放比例与各卡共用的竖向中线（占屏高）。iOS 实测
/// 0.685–0.687 与 49%（iPhone 15 Pro / iOS 27 与 iPhone 14 Pro / iOS 17 两代一致；2026-12-05 调研
/// 《iOS 多任务界面比例对照》）。内容带里去掉标题行装不下时由 [`card_scale`] 收小。
pub const CARD_SCALE: f32 = 0.687;
pub const CARD_CENTER_Y: f32 = 0.49;
/// 卡片高在「去掉标题行的可用高」里的上限（装得下整屏缩放时不起作用）。
pub const STACK_MAX_H: f32 = 0.86;
/// 悬浮排布的卡距（占卡宽）：邻卡压在主卡下面、左右各露一截。
const FLOATING_PITCH: f32 = 0.82;
/// 堆叠排布里一排卡的水平几何，都以**前卡宽**为单位（装不下收小的时候比例不变）。iOS 实测换算到 393pt
/// 宽的屏、卡宽 270pt：前卡是最新一张时左邻露出 52pt、再左一张 9.7pt；右边有更新一张时整排右移 26pt，
/// 左邻 69pt、再左 17.5pt，更新的一张在 206pt 处露出 100pt。旧卡的左错开量：第 1 层是 `STACK_STEP_1`，
/// 其后每层累加 `STACK_STEP_2` 乘一个饱和的累进；带 `_NEW` 后缀的是右边有更新一张时（滚动位置越过 0）
/// 按成数加上的增量。
const STACK_STEP_1: f32 = 0.193;
const STACK_STEP_1_NEW: f32 = 0.062;
const STACK_STEP_2: f32 = 0.036;
const STACK_STEP_2_NEW: f32 = 0.028;
/// 其后增量的饱和系数：露出的一截一层比一层窄，总错开量收敛到
/// `STACK_STEP_1 + STACK_STEP_2·(1 + STACK_SAT) / STACK_SAT`（约 44% 前卡宽）。取有理式而不是等比数列——
/// 这是不带浮点库的 no_std，没有 `powf`。
const STACK_SAT: f32 = 0.17;
/// 旧卡每远一层缩掉的比例与缩放下限；更新的一张每近一层放大的比例（iOS 实测：从焦点往左逐张
/// 缩到 0.98、0.957，往右放大到 1.016——越靠右越大，各卡共用竖向中线，顶边从右到左逐张下移）。
const STACK_SHRINK: f32 = 0.020;
const STACK_SHRINK_MIN: f32 = 0.86;
const STACK_GROW: f32 = 0.016;
/// 右边有更新一张时整排卡向右挪的量（占前卡宽；iOS 实测 26pt / 270pt）——焦点卡不总在屏中线。
pub const STACK_SHIFT_NEW: f32 = 0.094;
/// 更新的一张离前卡左沿一个卡位（占前卡宽；iOS 实测 206pt / 270pt）：压住前卡右侧不到四分之一的宽，
/// 自己在屏右露出约四分之一屏宽（手机竖屏上；再往右的更新卡彻底出屏）。
pub const STACK_PITCH_NEW: f32 = 0.763;

/// 卡片缩放比例：整屏乘 [`CARD_SCALE`]；去掉标题行后装不下时收小到可用高的 [`STACK_MAX_H`]。
pub fn card_scale(vp: &SwitcherViewport) -> f32 {
    let avail = (vp.content_h() as f32 - vp.header_h as f32).max(40.0);
    (CARD_SCALE.min(avail * STACK_MAX_H / vp.vp_h.max(1) as f32)).max(0.05)
}

/// 卡片竖向中线：屏高的 [`CARD_CENTER_Y`]；装不下时夹进「标题行之下、导航带之上」（两头都在界外时取
/// 当中）。
pub fn card_center_y(vp: &SwitcherViewport, card_h: f32) -> f32 {
    let half = card_h * 0.5;
    let lo = vp.content_top as f32 + vp.header_h as f32 + half;
    let hi = vp.content_bottom as f32 - half;
    let want = vp.vp_h as f32 * CARD_CENTER_Y;
    if lo > hi {
        (lo + hi) * 0.5
    } else {
        want.clamp(lo, hi)
    }
}

/// 滚动位置折成「右边有更新一张」的成数：前卡是最新一张（`scroll` ≤ 0）为 0，滑过一个卡位起为 1。
#[inline]
fn newer_factor(scroll: f32) -> f32 {
    scroll.clamp(0.0, 1.0)
}

/// 堆叠排布里离前卡 `d` 层（`d` ≥ 0）的卡左沿向左错开多少像素（`card_w` = 前卡宽）：第 1 层
/// `STACK_STEP_1` 个前卡宽；其后 `STACK_STEP_2` 乘一个饱和的累进 `f(u) = (1 + c)·u / (1 + c·u)`
/// （`u = d − 1`、`c = STACK_SAT`：第二层满额、一层比一层窄，累进的上限是 `(1 + c) / c`）——露出的一截
/// 一张比一张窄。`newer` 是右边有更新一张的成数，不为 0 时两段各加上 `_NEW` 增量。`d` ≤ 0 恒 0。
pub fn stack_offset(d: f32, card_w: f32, newer: f32) -> f32 {
    if d <= 0.0 {
        return 0.0;
    }
    let newer = newer.clamp(0.0, 1.0);
    let s1 = card_w * (STACK_STEP_1 + STACK_STEP_1_NEW * newer);
    if d <= 1.0 {
        return d * s1;
    }
    let u = d - 1.0;
    let c = STACK_SAT;
    let s2 = card_w * (STACK_STEP_2 + STACK_STEP_2_NEW * newer);
    s1 + s2 * ((1.0 + c) * u / (1.0 + c * u))
}

/// 堆叠排布里离前卡 `d` 层的卡的缩放：每远一层缩 2%（下限 86%——上下各缩进一点，卡组的上沿与下沿
/// 向左收成弧），更新的一张（`d` < 0）每近一层放大 1.6%。
pub fn stack_scale(d: f32) -> f32 {
    if d <= 0.0 {
        1.0 + STACK_GROW * (-d)
    } else {
        (1.0 - STACK_SHRINK * d).max(STACK_SHRINK_MIN)
    }
}

/// 堆叠排布里离前卡 `d` 层（`d` ≥ 1）的卡露出来的宽度（`card_w` = 前卡宽）：它自己的左错开量减去压在
/// 它前面那一张的左错开量。宿主据此把旧卡裁到露出的一截来画（整张画会被前卡盖住，白白多画）。
pub fn stack_sliver(d: f32, card_w: f32, newer: f32) -> f32 {
    if d < 1.0 {
        return 0.0;
    }
    (stack_offset(d, card_w, newer) - stack_offset(d - 1.0, card_w, newer)).max(0.0)
}

/// 横拖一个卡位的手指行程（下限 80 像素）——拖动跟手与已滑过的卡向右滑出同用。
/// - 悬浮：一个卡距（卡宽 × [`FLOATING_PITCH`]）；
/// - 堆叠：前卡从焦点位滑到右边「更新的一张」那位（[`STACK_SHIFT_NEW`] + [`STACK_PITCH_NEW`] 个卡宽）——
///   这一段里前卡顺手指 1:1，旧卡从它左后方露出来（同一行程里只动三成上下）。
fn drag_step_px(vp: &SwitcherViewport, layout: CardLayout) -> f32 {
    let card_w = vp.vp_w.max(1) as f32 * card_scale(vp);
    let frac = match layout {
        CardLayout::Floating => FLOATING_PITCH,
        CardLayout::Stacked => STACK_SHIFT_NEW + STACK_PITCH_NEW,
    };
    (card_w * frac).max(80.0)
}

/// 堆叠排布下旧卡裁剪窗宽度：取前一张卡与本卡**实际画出来的左沿差**（兼容铺到边窗与旧窗/占位卡混排），
/// 加上左侧投影留边 `pad_x`、前卡屏上圆角半径 `front_radius_px`（防前卡圆角外透明区把旧卡上下两角竖直
/// 切出缺口）与 2 像素抗圆整缝。
pub fn stacked_clip_width(bx_cur: i32, bx_front: i32, pad_x: u32, front_radius_px: u32) -> u32 {
    let exposed = bx_front.saturating_sub(bx_cur).max(0) as u32;
    exposed.saturating_add(pad_x).saturating_add(front_radius_px).saturating_add(2)
}

/// 算给定布局与滚动位置下全部卡片的落位，按**从底到顶的绘制（z）序**返回 `(poses, count)`。
pub fn compute_poses(
    layout: CardLayout,
    count: usize,
    scroll: f32,
    vp: &SwitcherViewport,
) -> ([CardPose; RECENTS_MAX], usize) {
    let n = count.min(RECENTS_MAX);
    let mut out = [EMPTY_POSE; RECENTS_MAX];
    if n == 0 {
        return (out, 0);
    }
    let cw = vp.vp_w.max(1) as f32;
    // 卡片 = 整屏等比缩 s，各卡共用竖向中线（两种排布同一张卡）。
    let s = card_scale(vp);
    let w0 = cw * s;
    let h0 = vp.vp_h.max(1) as f32 * s;
    let base_cy = card_center_y(vp, h0);

    match layout {
        CardLayout::Floating => {
            // 居中一张主卡，左右各露邻卡一截（邻卡略缩略低）。
            let pitch = w0 * FLOATING_PITCH;
            // 先按距离中心的远近从远到近排 z 序（居中卡最后画、压在邻卡之上）。
            let mut order = [0usize; RECENTS_MAX];
            for i in 0..n {
                order[i] = i;
            }
            for i in 1..n {
                let mut j = i;
                while j > 0 {
                    let da = (order[j - 1] as f32 - scroll).abs();
                    let db = (order[j] as f32 - scroll).abs();
                    if db > da {
                        order.swap(j - 1, j);
                        j -= 1;
                    } else {
                        break;
                    }
                }
            }
            for k in 0..n {
                let idx = order[k];
                let d = idx as f32 - scroll;
                let ad = d.abs();
                let scale = (1.0 - 0.10 * ad.min(2.2)).max(0.76);
                let w = (w0 * scale).max(16.0);
                let h = (h0 * scale).max(16.0);
                // 下标大的旧卡排在左侧（与 iOS 一致）。
                let cx = cw * 0.5 - d * pitch;
                let cy = base_cy + 16.0 * ad.min(2.0);
                let x = round_i32(cx - w * 0.5);
                let y = round_i32(cy - h * 0.5);
                let wi = round_u32(w);
                let hi = round_u32(h);
                let vis = x + wi as i32 > -(cw as i32 / 4) && x < vp.vp_w as i32 + (vp.vp_w as i32 / 4);
                out[k] = CardPose {
                    idx,
                    x,
                    y,
                    w: wi,
                    h: hi,
                    header_y: y - vp.header_h as i32,
                    visible: vis,
                };
            }
        }
        CardLayout::Stacked => {
            // iOS 卡片堆叠：一排互相压叠的卡，越靠右（越新）越大。前卡是离滚动位置第 0 层的那张；
            // 旧卡压在它左后方（左沿各错开 [`stack_offset`]、按 [`stack_scale`] 略缩）；更新的一张在它右边
            // 一个卡位（[`STACK_PITCH_NEW`]）处露出、略放大，再往右的彻底出屏。右边有更新一张时（滚动位置
            // 越过 0）整排向右挪 [`STACK_SHIFT_NEW`]——前卡中轴偏到屏中线右边，左边的旧卡跟着多露一截。
            let newer = newer_factor(scroll);
            let front_x = (cw - w0) * 0.5 + w0 * STACK_SHIFT_NEW * newer;
            let pitch = w0 * STACK_PITCH_NEW;
            // z 序从最旧（n-1）到最新（0），新卡天然压在旧卡上面。
            for k in 0..n {
                let idx = n - 1 - k;
                let d = idx as f32 - scroll;
                let sc = stack_scale(d);
                let x = if d >= 0.0 {
                    // 前卡与压在它后面的旧卡：离前卡第 d 层，左沿向左错开 stack_offset(d)。
                    front_x - stack_offset(d, w0, newer)
                } else {
                    // 更新的一张：离前卡左沿 (-d) 个卡位，顺手指向右滑出。
                    front_x + (-d) * pitch
                };
                let y = base_cy - h0 * sc * 0.5;
                let x = round_i32(x);
                let y = round_i32(y);
                let wi = round_u32((w0 * sc).max(16.0));
                let hi = round_u32((h0 * sc).max(16.0));
                let vis = x + wi as i32 > 0 && x < vp.vp_w as i32;
                out[k] = CardPose {
                    idx,
                    x,
                    y,
                    w: wi,
                    h: hi,
                    header_y: y - vp.header_h as i32,
                    visible: vis,
                };
            }
        }
    }
    (out, n)
}

/// 进出缩放的整屏起点（屏幕坐标）：快照与视口同纵横比（铺到边应用的快照是整屏的）时是整幅视口，
/// 连状态栏与导航带一起；否则（旧窗的快照只有内容带那么大）是内容带。应用在现场的最后一帧铺满哪个
/// 矩形，缩放就从哪个矩形起、收回时到哪个矩形止——首尾两帧与真帧对得上。纵横比差不到 1% 按同形算。
pub fn zoom_full_rect(vp: &SwitcherViewport, snap_w: u32, snap_h: u32) -> (i32, i32, u32, u32) {
    let (sw, sh) = (snap_w.max(1) as u64, snap_h.max(1) as u64);
    let (vw, vh) = (vp.vp_w.max(1) as u64, vp.vp_h.max(1) as u64);
    let (wide, tall) = (sw * vh, sh * vw);
    if wide.abs_diff(tall) * 100 <= wide.max(tall) {
        (0, 0, vp.vp_w, vp.vp_h)
    } else {
        (0, vp.content_top as i32, vp.vp_w, vp.content_h())
    }
}

/// 多任务界面标题行与卡角的度量（像素，随密度走）。数值照 iOS 实测换算（2026-12-05 调研《iOS 多任务
/// 界面比例对照》，iOS 一栏量的是 iPhone 15 Pro / iOS 27 与 iPhone 14 Pro / iOS 17）：图标边长按屏宽
/// 折算，竖向的缝按屏高折算。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeaderMetrics {
    /// 应用图标边长：23.5vp（iOS 25.4pt / 393pt 屏宽）。
    pub icon_px: u32,
    /// 图标底到卡顶的缝：6vp（iOS 8pt / 852pt 屏高）。
    pub gap_above: u32,
    /// 标题行预留高（图标加上面那道缝），即 [`SwitcherViewport::header_h`]。
    pub height: u32,
    /// 图标与名称的布局间距：7vp（iOS 墨迹间距 8–9pt，再扣掉字形左轴承）。
    pub title_gap: u32,
    /// 应用名称的像素 em：14vp（iOS 约 14–15pt）。
    pub title_em: u16,
    /// 图标左缘离卡片左沿：占卡宽的千分比（iOS 31pt / 270pt）——标题行靠卡片左缘对齐，不是居中于卡片。
    pub inset_permille: u32,
}

/// 卡片圆角在屏上的半径（vp；iOS 17 实测 32pt / 393pt 屏宽的圆弧）。
pub const CARD_RADIUS_VP: u32 = 30;

/// 现行密度下的标题行度量。
pub const fn header_metrics(density: Density) -> HeaderMetrics {
    let icon_px = density.vp_ratio(47, 2);
    let gap_above = density.vp(6);
    HeaderMetrics {
        icon_px,
        gap_above,
        height: icon_px + gap_above,
        title_gap: density.vp(7),
        title_em: density.vp(14) as u16,
        inset_permille: 117,
    }
}

/// 卡片圆角在缩略图坐标里的半径。缩略图是整屏的 `1 / scale_div`，卡位是整屏缩 `scale`，所以缩略图
/// 画到卡位放大了 `scale × scale_div` 倍——屏上要 [`CARD_RADIUS_VP`]，缩略图里就得是它的多少分之一。
/// 烘进缩略图的圆角随卡片一起放大缩小：落到卡位恰好是要的半径。
pub fn thumb_radius_px(density: Density, scale: f32, scale_div: u32) -> u32 {
    let upscale = scale.max(0.05) * scale_div.max(1) as f32;
    (density.vp(CARD_RADIUS_VP) as f32 / upscale + 0.5) as u32
}

/// 卡面压暗那层黑的不透明度，按这张卡离焦点几个卡位算（`d` 带符号，旧卡为正）：焦点卡 0（不盖）；
/// 第一层约四分之一（64）；第二层起约三成七（94），两段之间线性。iOS 实测（较旧的）左侧邻卡第一层
/// 的亮度是焦点卡的 0.73 到 0.78、第二层 0.62 到 0.66——盖在卡面上的黑就是「1 减亮度比」；右侧
/// （更新的）邻卡 iOS 没量到数，按同一条曲线。拖动时 `d` 连续变，压暗跟着连续变。
pub fn dim_alpha(d: f32) -> u8 {
    let a = d.abs();
    let v = if a >= 2.0 {
        94.0
    } else if a >= 1.0 {
        64.0 + (a - 1.0) * 30.0
    } else {
        a * 64.0
    };
    (v + 0.5) as u8
}

/// 这张卡自己的标题行（图标与名称）的不透明度，按离焦点几个卡位算：焦点卡 255；第一层 140；第二层
/// 起 77，两段之间线性、两边对称。iOS 那一侧只量到定性的——每张卡都有自己的标题行，离焦点越远越透明
/// （隔一张的图标明显半透明，更新邻卡的名称是看得见的淡白字），这两个取值是照着那个观感定的起点，
/// 不是 iOS 的实测值。
pub fn header_alpha(d: f32) -> u8 {
    let a = d.abs();
    let v = if a >= 2.0 {
        77.0
    } else if a >= 1.0 {
        140.0 - (a - 1.0) * 63.0
    } else {
        255.0 - a * 115.0
    };
    (v + 0.5) as u8
}
/// 控制器向宿主发出的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SwitcherAction {
    /// 选中并展开第 `idx` 张卡片（启动器露出该应用）。
    Select(usize),
    /// 上滑关闭第 `idx` 张卡片（启动器销毁该应用窗并刷新列表）。
    Dismiss(usize),
    /// 退出切换器回到桌面（点空白背景或全部卡片已关光）。
    CloseToDesktop,
}

/// 拖动锁定的轴向。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragAxis {
    None,
    Horizontal,
    Vertical,
}

/// 转场起点和积分锚分开，零也是合法时刻。新手势重新起算；在途只收紧截止。
#[derive(Debug, Clone, Copy)]
struct TransitionClock { start: u64, last: u64, cap: u64 }

impl TransitionClock {
    fn new(now: u64) -> Self { Self { start: now, last: now, cap: u64::MAX } }

    fn constrain(&mut self, b: berry_ui::MotionBudget) -> Option<u64> {
        let cap = if b.enabled && b.springs { b.transition_cap_ns } else { 0 };
        self.cap = self.cap.min(cap);
        (self.cap != u64::MAX).then(|| self.start.saturating_add(self.cap))
    }

    fn advance(&mut self, now: u64, permille: u16) -> Option<f32> {
        if now <= self.last { return None; }
        let seconds = (now - self.last) as f32 * 1e-9;
        self.last = now;
        Some(if permille == 1000 { seconds } else { seconds * (1000.0 / permille.max(1) as f32) })
    }
}

/// 切换器内部状态与弹簧（临界阻尼，支持打断接管）。
#[derive(Debug, Clone)]
pub struct SwitcherCtrl {
    pub layout: CardLayout,
    pub count: usize,
    /// 当前滚动位置（0.0 = 第 0 张，允许超出两端进入橡皮筋区）。
    pub scroll: f32,
    scroll_vel: f32,
    scroll_target: f32,
    /// 进出缩放进度：0.0 = 整屏应用，1.0 = 切换器卡位。
    pub open_t: f32,
    open_vel: f32,
    open_target: f32,
    /// 进出动画锚定的卡片序号。
    focus_idx: usize,
    /// 若正在收口放大回某个应用，记其下标；中途触屏会清掉它实现打断接管。
    closing_to: Option<usize>,
    /// 若正在上滑/甩出某张卡片，记其下标与垂直偏移（负值 = 向上）。
    dismiss_idx: Option<usize>,
    dismiss_y: f32,
    dismiss_vel: f32,
    dismiss_target: f32,
    dismiss_firing: bool,
    /// 宿主登记的每张卡实际画出来的矩形（屏幕坐标；None = 没画或没登记，命中退回落位矩形）。
    /// 缩略图按自己的纵横比装进落位矩形后比落位矩形窄（铺到边应用的缩略图是整屏的比例），
    /// 卡两边的压暗底图不能算点到卡。
    pub hit_rects: [Option<(i32, i32, u32, u32)>; RECENTS_MAX],
    /// 进出缩放的整屏起点（屏幕坐标）。`None` 取内容带（旧窗铺满内容带）；宿主按焦点卡快照的纵横比用
    /// [`zoom_full_rect`] 算了登记——铺到边应用的快照是整屏的，起点就是整幅视口。
    pub zoom_full: Option<(i32, i32, u32, u32)>,
    // —— 当前手指跟踪 ——
    dragging: bool,
    axis: DragAxis,
    down_x: i32,
    down_y: i32,
    last_x: i32,
    last_y: i32,
    last_ns: u64,
    drag_start_scroll: f32,
    drag_start_y: f32,
    vx_px_s: f32,
    vy_px_s: f32,
    clock: TransitionClock,
}

/// 弹簧固有角频率（rad/s；临界阻尼 zeta = 1.0，干脆无过冲）。
const OMEGA_SCROLL: f32 = 16.0;
// 连续解在 1.5% 剩余距离时约为 6.17 / ω；保留约 1/3 秒的开关时长。
const OMEGA_OPEN: f32 = 18.5;
const OMEGA_DISMISS: f32 = 18.0;

impl SwitcherCtrl {
    pub fn new(layout: CardLayout) -> Self {
        Self {
            layout,
            count: 0,
            scroll: 0.0,
            scroll_vel: 0.0,
            scroll_target: 0.0,
            open_t: 1.0,
            open_vel: 0.0,
            open_target: 1.0,
            focus_idx: 0,
            closing_to: None,
            dismiss_idx: None,
            dismiss_y: 0.0,
            dismiss_vel: 0.0,
            dismiss_target: 0.0,
            dismiss_firing: false,
            hit_rects: [None; RECENTS_MAX],
            zoom_full: None,
            dragging: false,
            axis: DragAxis::None,
            down_x: 0,
            down_y: 0,
            last_x: 0,
            last_y: 0,
            last_ns: 0,
            drag_start_scroll: 0.0,
            drag_start_y: 0.0,
            vx_px_s: 0.0,
            vy_px_s: 0.0,
            clock: TransitionClock::new(0),
        }
    }

    /// 打开切换器：`from_app` 为真时从整屏弹簧收缩到卡位；为假时（桌面进多任务）直接落在卡位。
    pub fn open(&mut self, count: usize, active_idx: usize, from_app: bool, now_ns: u64) {
        self.count = count.min(RECENTS_MAX);
        let idx = if self.count == 0 { 0 } else { active_idx.min(self.count - 1) };
        self.focus_idx = idx;
        self.scroll = idx as f32;
        self.scroll_target = self.scroll;
        self.scroll_vel = 0.0;
        self.open_t = if from_app && self.count > 0 { 0.0 } else { 1.0 };
        self.open_target = 1.0;
        self.open_vel = 0.0;
        self.closing_to = None;
        self.dismiss_idx = None;
        self.dismiss_y = 0.0;
        self.dismiss_vel = 0.0;
        self.dismiss_target = 0.0;
        self.dismiss_firing = false;
        self.hit_rects = [None; RECENTS_MAX];
        self.zoom_full = None;
        self.dragging = false;
        self.axis = DragAxis::None;
        self.clock = TransitionClock::new(now_ns);
    }

    /// 卡片被关掉后刷新总数并把滚动位置、命中矩形与在途收口目标同步夹回合法域。
    pub fn remove_card(&mut self, removed_idx: usize) {
        if removed_idx >= self.count {
            return;
        }
        self.count -= 1;
        for j in removed_idx..self.count {
            self.hit_rects[j] = self.hit_rects[j + 1];
        }
        self.hit_rects[self.count] = None;
        let was_dragging = self.dragging;
        self.dragging = false;
        self.axis = DragAxis::None;
        self.dismiss_idx = None;
        self.dismiss_y = 0.0;
        self.dismiss_vel = 0.0;
        self.dismiss_target = 0.0;
        self.dismiss_firing = false;
        if let Some(c) = self.closing_to {
            if c == removed_idx {
                self.closing_to = None;
                self.open_target = 1.0;
            } else if c > removed_idx {
                self.closing_to = Some(c - 1);
            }
        }
        if self.count == 0 {
            self.scroll = 0.0;
            self.scroll_target = 0.0;
            self.scroll_vel = 0.0;
            self.focus_idx = 0;
            self.closing_to = None;
            self.open_target = 1.0;
            return;
        }
        let max_s = (self.count - 1) as f32;
        if self.scroll > removed_idx as f32 {
            self.scroll -= 1.0;
        }
        if self.scroll_target > removed_idx as f32 {
            self.scroll_target -= 1.0;
        }
        if self.focus_idx > removed_idx {
            self.focus_idx -= 1;
        }
        self.scroll = self.scroll.clamp(0.0, max_s);
        self.scroll_target = if was_dragging {
            round_f32(self.scroll).clamp(0.0, max_s)
        } else {
            self.scroll_target.clamp(0.0, max_s)
        };
        self.focus_idx = self.focus_idx.min(self.count - 1);
    }

    /// 是否有任何弹簧仍在运动（宿主据此决定是否继续约帧）。
    pub fn is_animating(&self) -> bool {
        if self.dragging {
            return false;
        }
        let scroll_busy = (self.scroll - self.scroll_target).abs() > 0.002 || self.scroll_vel.abs() > 0.02;
        let open_busy = (self.open_t - self.open_target).abs() > 0.003 || self.open_vel.abs() > 0.02;
        let dismiss_busy = self.dismiss_idx.is_some()
            && ((self.dismiss_y - self.dismiss_target).abs() > 0.5 || self.dismiss_vel.abs() > 5.0);
        scroll_busy || open_busy || dismiss_busy || self.closing_to.is_some()
    }

    /// 某张卡是不是正在走全屏进出弹簧（宿主据此对该卡关闭旧卡裁剪窗）。
    pub fn is_focus_animating(&self, idx: usize) -> bool {
        self.open_t < 0.999 && self.focus_idx == idx
    }

    /// 手指是不是正按着（宿主据此分辨「落定」与「按着没动」——两者弹簧都不走）。
    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    /// 排布落定：手指没按着、弹簧都停了，并且进出缩放停在卡位这一头。放大收回应用走完之后弹簧同样停、
    /// [`Self::is_animating`] 同样报假，但那一刻焦点卡是满屏的，不是排布落定——宿主只认这个打落定的串口行。
    pub fn is_settled(&self) -> bool {
        self.open_t >= 0.999 && !self.is_dragging() && !self.is_animating()
    }

    /// 当前被上滑（或正回弹/甩出）的卡片下标与竖向位移（宿主据此决定是否关闭后排裁剪窗）。
    pub fn dismiss_state(&self) -> (Option<usize>, f32) {
        (self.dismiss_idx, self.dismiss_y)
    }

    /// 进出缩放锚定的卡片序号（没有卡片得 `None`）。
    pub fn focus_index(&self) -> Option<usize> {
        (self.count > 0).then(|| self.focus_idx.min(self.count - 1))
    }

    /// 算当前帧全部卡片落位（融合进出缩放弹簧与上滑关闭位移）。焦点卡的整屏起点取 [`Self::zoom_full`]。
    pub fn poses(&self, vp: &SwitcherViewport) -> ([CardPose; RECENTS_MAX], usize) {
        let (mut poses, n) = compute_poses(self.layout, self.count, self.scroll, vp);
        let t = self.open_t.clamp(0.0, 1.0);
        let (full_x, full_y, full_w, full_h) =
            self.zoom_full.unwrap_or((0, vp.content_top as i32, vp.vp_w, vp.content_h()));
        let mut focus_pos = None;
        for (i, p) in poses[..n].iter_mut().enumerate() {
            if Some(p.idx) == self.dismiss_idx {
                let dy = round_i32(self.dismiss_y);
                p.y += dy;
                p.header_y += dy;
            }
            if t < 0.999 && p.idx == self.focus_idx {
                p.x = lerp_i32(full_x, p.x, t);
                p.y = lerp_i32(full_y, p.y, t);
                p.w = lerp_u32(full_w, p.w, t);
                p.h = lerp_u32(full_h, p.h, t);
                p.header_y = p.y - vp.header_h as i32;
                p.visible = true;
                focus_pos = Some(i);
            }
        }
        // 堆叠排布下正在进出全屏的焦点卡必须排在 z 序最顶（否则点选旧卡放大时较新卡压在它上面）。
        if self.layout == CardLayout::Stacked {
            if let Some(pos) = focus_pos {
                if pos + 1 < n {
                    let item = poses[pos];
                    for i in pos..n - 1 {
                        poses[i] = poses[i + 1];
                    }
                    poses[n - 1] = item;
                }
            }
        }
        (poses, n)
    }

    /// 命中检测：从顶卡到底卡找包含 `(x, y)` 的第一张卡片。卡面取宿主登记的实际矩形
    /// （[`Self::hit_rects`]，标题行跟着卡面左右内缩），没登记的取落位矩形。
    pub fn hit_card(&self, vp: &SwitcherViewport, x: i32, y: i32) -> Option<usize> {
        let (poses, n) = self.poses(vp);
        for p in poses[..n].iter().rev() {
            if !p.visible || p.idx >= RECENTS_MAX {
                continue;
            }
            let (x0, x1, y0, y1) = match self.hit_rects[p.idx] {
                Some((hx, hy, hw, hh)) => (hx, hx + hw as i32, hy - vp.header_h as i32, hy + hh as i32),
                None => (p.x, p.x + p.w as i32, p.header_y, p.y + p.h as i32),
            };
            if x >= x0 && x < x1 && y >= y0 && y < y1 {
                return Some(p.idx);
            }
        }
        None
    }

    /// 按下：若正在进出或吸附弹簧中，当场打断并接管。
    pub fn on_down(&mut self, vp: &SwitcherViewport, x: i32, y: i32, now_ns: u64) {
        // 中途触屏打断收口弹簧，拉回切换器态。
        if self.closing_to.is_some() {
            self.closing_to = None;
            self.open_target = 1.0;
            self.open_vel = 0.0;
        }
        self.scroll_vel = 0.0;
        self.scroll_target = self.scroll;
        self.dragging = true;
        self.axis = DragAxis::None;
        self.down_x = x;
        self.down_y = y;
        self.last_x = x;
        self.last_y = y;
        self.last_ns = now_ns;
        self.drag_start_scroll = self.scroll;
        self.vx_px_s = 0.0;
        self.vy_px_s = 0.0;
        if !self.dismiss_firing {
            // 只接管命中的原卡，不能把旧卡回弹位移转交给新卡。
            let hit = self.hit_card(vp, x, y);
            if hit.is_none() || hit != self.dismiss_idx { self.dismiss_y = 0.0; }
            self.dismiss_idx = hit;
            self.drag_start_y = self.dismiss_y;
            self.dismiss_vel = 0.0;
            self.dismiss_target = 0.0;
        }
    }

    /// 拖动：过闲散锁轴，横向跟手（两端橡皮筋），竖向上滑抬起命中卡。
    pub fn on_move(&mut self, vp: &SwitcherViewport, x: i32, y: i32, now_ns: u64) {
        if !self.dragging {
            return;
        }
        if now_ns < self.last_ns { return; }
        let dt_ns = now_ns - self.last_ns;
        if dt_ns > 0 {
            let dt = (dt_ns as f32) * 1e-9;
            let inst_vx = x.saturating_sub(self.last_x) as f32 / dt;
            let inst_vy = y.saturating_sub(self.last_y) as f32 / dt;
            // 轻度指数平滑，避免单点抖动误甩。
            self.vx_px_s = self.vx_px_s * 0.4 + inst_vx * 0.6;
            self.vy_px_s = self.vy_px_s * 0.4 + inst_vy * 0.6;
        }
        self.last_x = x;
        self.last_y = y;
        self.last_ns = now_ns;

        let dx_tot = x.saturating_sub(self.down_x);
        let dy_tot = y.saturating_sub(self.down_y);
        if self.axis == DragAxis::None {
            if dx_tot.saturating_abs() > vp.slop || dy_tot.saturating_abs() > vp.slop {
                self.axis = if dy_tot.saturating_abs() > dx_tot.saturating_abs() && self.dismiss_idx.is_some() && !self.dismiss_firing {
                    DragAxis::Vertical
                } else {
                    DragAxis::Horizontal
                };
            } else {
                return;
            }
        }

        match self.axis {
            DragAxis::Horizontal => {
                if !self.dismiss_firing {
                    self.dismiss_y = 0.0;
                }
                let step_px = drag_step_px(vp, self.layout);
                // 右滑 (dx > 0) 增大 scroll，把左侧旧卡拉进视野。
                let delta = (dx_tot as f32) / step_px;
                let max_s = self.count.saturating_sub(1) as f32;
                self.scroll = drag_from_visible(self.drag_start_scroll, delta, max_s);
                self.scroll_target = self.scroll;
            }
            DragAxis::Vertical => {
                // 还原为未压缩的手指坐标，再相加。跨过原位只对向下部分施加阻尼。
                let start = self.drag_start_y;
                let raw = if start > 0.0 { start * 4.0 } else { start };
                let next = raw + dy_tot as f32;
                self.dismiss_y = if next > 0.0 { next * 0.25 } else { next };
                self.dismiss_target = self.dismiss_y;
            }
            DragAxis::None => {}
        }
    }

    /// 抬起：点击卡片启动放大收口、点空白回桌面、横拖按速度吸附、上滑过阈甩出关闭。
    pub fn on_up(&mut self, vp: &SwitcherViewport, x: i32, y: i32, now_ns: u64) -> Option<SwitcherAction> {
        if !self.dragging {
            return None;
        }
        self.dragging = false;
        self.clock = TransitionClock::new(now_ns);
        let max_s = self.count.saturating_sub(1) as f32;

        match self.axis {
            DragAxis::None => {
                // 算作点击：命中的卡片起收口放大弹簧，空白处直接回桌面。
                // 在飞的甩出动画不打断（打断且留着 dismiss_firing=true 会锁死后续上滑与返回键）；
                // 点中正在甩出的那张卡本身忽略，不把死卡拉回展开。
                // 先按抬手时的可见几何命中，再决定如何结束回弹。原卡从当前高度
                // 进入放大，偏移随转场归零；不能先清零再用静止位置重新命中。
                let hit = self.hit_card(vp, x, y);
                if !self.dismiss_firing {
                    if hit != self.dismiss_idx { self.dismiss_y = 0.0; }
                    self.dismiss_target = 0.0;
                    self.dismiss_vel = 0.0;
                    self.clear_settled_dismiss();
                }
                if let Some(idx) = hit {
                    if !(self.dismiss_firing && self.dismiss_idx == Some(idx)) {
                        self.focus_idx = idx;
                        self.scroll_target = idx as f32;
                        self.closing_to = Some(idx);
                        self.open_target = 0.0;
                    } else {
                        self.scroll_target = round_f32(self.scroll).clamp(0.0, max_s);
                    }
                    None
                } else {
                    Some(SwitcherAction::CloseToDesktop)
                }
            }
            DragAxis::Horizontal => {
                if !self.dismiss_firing {
                    self.dismiss_idx = None;
                    self.dismiss_y = 0.0;
                }
                let step_px = drag_step_px(vp, self.layout);
                let vel_cards = self.vx_px_s / step_px;
                // 速度投影 ~140ms 后落点并就近取整吸附。
                let projected = self.scroll + vel_cards * 0.14;
                let snap = round_f32(projected).clamp(0.0, max_s);
                self.scroll_target = snap;
                self.scroll_vel = vel_cards.clamp(-12.0, 12.0);
                self.focus_idx = (snap as usize).min(self.count.saturating_sub(1));
                None
            }
            DragAxis::Vertical => {
                let card_h = (vp.content_h() as f32 * 0.60).max(120.0);
                let should_dismiss = self.dismiss_idx.is_some()
                    && (-self.dismiss_y > card_h * 0.26 || self.vy_px_s < -750.0);
                if should_dismiss {
                    self.dismiss_firing = true;
                    self.dismiss_target = -(vp.vp_h as f32);
                    self.dismiss_vel = self.vy_px_s.min(-1400.0);
                } else {
                    self.dismiss_firing = false;
                    self.dismiss_target = 0.0;
                    self.dismiss_vel = self.vy_px_s.clamp(-800.0, 800.0);
                    self.clear_settled_dismiss();
                }
                None
            }
        }
    }

    /// 非甩出态下若上滑位移与速度已停在原位，立即清掉 `dismiss_idx`——否则 `is_animating()`
    /// 报假后宿主不再调 `tick()`，`dismiss_state()` 会永久卡在 `(Some(idx), 0.0)`。
    fn clear_settled_dismiss(&mut self) {
        if !self.dismiss_firing && self.dismiss_y.abs() <= 0.5 && self.dismiss_vel.abs() <= 5.0 {
            self.dismiss_idx = None;
            self.dismiss_y = 0.0;
            self.dismiss_vel = 0.0;
        }
    }

    /// 当前这一张：离滚动位置最近的一张卡的下标（没有卡片得 `None`）。
    pub fn current(&self) -> Option<usize> {
        if self.count == 0 {
            return None;
        }
        Some((round_f32(self.scroll) as usize).min(self.count - 1))
    }

    /// 选中并展开当前这一张——与点卡片同一条收口弹簧（2026-12-05：返回键、多任务键退出切换器时走这里，
    /// 没滑过就回到进之前那个应用）。手指还按着、正在收口或正把某张卡甩出去时不重复起，返 `None`。
    pub fn select_current(&mut self, now_ns: u64) -> Option<usize> {
        let idx = self.current()?;
        if self.dragging || self.closing_to.is_some() || self.dismiss_firing {
            return None;
        }
        self.focus_idx = idx;
        self.scroll_target = idx as f32;
        self.scroll_vel = 0.0;
        self.closing_to = Some(idx);
        self.open_target = 0.0;
        self.clock = TransitionClock::new(now_ns);
        Some(idx)
    }

    /// 取消手势：一切弹回稳态。
    pub fn on_cancel(&mut self, now_ns: u64) {
        if !self.dragging {
            return;
        }
        self.dragging = false;
        self.axis = DragAxis::None;
        self.clock = TransitionClock::new(now_ns);
        let max_s = self.count.saturating_sub(1) as f32;
        self.scroll_target = round_f32(self.scroll).clamp(0.0, max_s);
        if !self.dismiss_firing {
            self.dismiss_target = 0.0;
            self.clear_settled_dismiss();
        }
    }

    /// 禁用惯性时直接应用目标值。仍使用常规终态动作顺序，不能用反复 tick 或假时间收口。
    /// 跟手时保持真实位置；由宿主在候选树提交成功后再消费动作。
    pub fn finish_motion(&mut self, now_ns: u64) -> (bool, Option<SwitcherAction>) {
        self.clock.last = self.clock.last.max(now_ns);
        if self.dragging {
            return (false, None);
        }
        let dirty = self.scroll != self.scroll_target || self.open_t != self.open_target
            || self.dismiss_idx.is_some() || self.closing_to.is_some();
        self.scroll = self.scroll_target;
        self.scroll_vel = 0.0;
        self.open_t = self.open_target;
        self.open_vel = 0.0;
        self.dismiss_y = self.dismiss_target;
        self.dismiss_vel = 0.0;
        (dirty, self.take_settled_action())
    }

    /// 推进一拍弹簧，返回 `(画面脏了, 到点的终态动作)`。
    pub fn tick(&mut self, now_ns: u64) -> (bool, Option<SwitcherAction>) {
        self.tick_scaled(now_ns, 1000)
    }

    /// 只有自动运动约帧；跟手期间不设装饰性截止。
    pub fn motion_deadline(&mut self, budget: berry_ui::MotionBudget) -> Option<u64> {
        if !self.is_animating() { return None; }
        self.clock.constrain(budget)
    }

    pub fn tick_budgeted(&mut self, now_ns: u64, budget: berry_ui::MotionBudget) -> (bool, Option<SwitcherAction>) {
        if self.dragging { return (false, None); }
        if !budget.springs || !budget.enabled || self.motion_deadline(budget).is_some_and(|d| now_ns >= d) {
            return self.finish_motion(now_ns);
        }
        self.tick_scaled(now_ns, budget.duration_permille)
    }

    fn tick_scaled(&mut self, now_ns: u64, permille: u16) -> (bool, Option<SwitcherAction>) {
        let Some(dt) = self.clock.advance(now_ns, permille) else { return (false, None) };
        if self.dragging {
            return (false, None);
        }
        let mut dirty = false;

        if (self.scroll - self.scroll_target).abs() > 0.002 || self.scroll_vel.abs() > 0.02 {
            advance_spring(&mut self.scroll, &mut self.scroll_vel, self.scroll_target, OMEGA_SCROLL, dt);
            if (self.scroll - self.scroll_target).abs() <= 0.002 && self.scroll_vel.abs() <= 0.02 {
                self.scroll = self.scroll_target;
                self.scroll_vel = 0.0;
            }
            dirty = true;
        }

        if (self.open_t - self.open_target).abs() > 0.003 || self.open_vel.abs() > 0.02 {
            advance_spring(&mut self.open_t, &mut self.open_vel, self.open_target, OMEGA_OPEN, dt);
            if (self.open_t - self.open_target).abs() <= 0.004 && self.open_vel.abs() <= 0.05 {
                self.open_t = self.open_target;
                self.open_vel = 0.0;
            }
            dirty = true;
        }
        if self.dismiss_idx.is_some()
            && ((self.dismiss_y - self.dismiss_target).abs() > 0.5 || self.dismiss_vel.abs() > 5.0)
        {
            advance_spring(&mut self.dismiss_y, &mut self.dismiss_vel, self.dismiss_target, OMEGA_DISMISS, dt);
            dirty = true;
        }
        (dirty, self.take_settled_action())
    }

    fn take_settled_action(&mut self) -> Option<SwitcherAction> {
        if let Some(idx) = self.dismiss_idx {
            if self.dismiss_firing && self.dismiss_y <= self.dismiss_target * 0.65 {
                self.dismiss_firing = false;
                self.dismiss_idx = None;
                self.dismiss_target = 0.0;
                self.dismiss_y = 0.0;
                self.dismiss_vel = 0.0;
                // 甩出优先；remove_card 会平移 closing_to，下一拍才可报 Select。
                return Some(SwitcherAction::Dismiss(idx));
            }
            self.clear_settled_dismiss();
        }
        if self.open_t <= 0.02 {
            if let Some(idx) = self.closing_to.take() {
                self.open_t = 0.0;
                self.open_vel = 0.0;
                if !self.dismiss_firing && self.dismiss_idx == Some(idx) {
                    self.dismiss_idx = None;
                    self.dismiss_y = 0.0;
                    self.dismiss_vel = 0.0;
                    self.dismiss_target = 0.0;
                }
                return Some(SwitcherAction::Select(idx));
            }
        }
        None
    }
}

/// 开应用放大动画：进度 0 = 图标位、1 = 应用窗位，临界阻尼弹簧（与切换器收口同一支，
/// [`OMEGA_OPEN`]）。冷启动在进度到 [`OPEN_ZOOM_SPAWN_COLD`] 时发 spawn（放大过半再发，
/// 应用第一帧多半落在放大走完之后）；已活应用到 [`OPEN_ZOOM_SPAWN_WARM`] 才发（它的窗一露
/// 出来就是整幅，放大没走完就露会把它截断）。
#[derive(Debug, Clone)]
pub struct OpenZoom {
    t: f32,
    v: f32,
    clock: TransitionClock,
    /// 假 = 放大（图标位 → 应用窗位）；真 = 收起（[`OpenZoom::reverse`]，应用窗位 → 图标位）。
    closing: bool,
}

/// 收口线：进度过了它就钉在 1（临界阻尼渐近 1，最后 1.5% 肉眼不可辨，~300ms 内收完）。
pub const OPEN_ZOOM_SETTLE: f32 = 0.985;
/// 收起的收口线：进度降到它以下就钉在 0（与放大那条对称）。
pub const OPEN_ZOOM_SETTLE_CLOSE: f32 = 1.0 - OPEN_ZOOM_SETTLE;
/// 冷启动发 spawn 的进度门槛：与收口线齐平——先出完满屏占位那一帧再发 `APP_SPAWN`，避免
/// 共享帧缓冲下剩余放大帧在应用第一帧上屏后再发 `0xFFFF` 整屏提交把静态应用首帧盖死。
pub const OPEN_ZOOM_SPAWN_COLD: f32 = OPEN_ZOOM_SETTLE;
/// 已活应用发 spawn（让它的窗露出来）的进度门槛：同样等动画走完再发。
pub const OPEN_ZOOM_SPAWN_WARM: f32 = OPEN_ZOOM_SETTLE;
/// 放大走完之后等应用第一帧的上限：过了还没见应用窗就撤下占位卡、整帧回桌面。
pub const OPEN_HOLD_CAP_NS: u64 = 4_000_000_000;

impl OpenZoom {
    pub fn new(now_ns: u64) -> Self {
        Self { t: 0.0, v: 0.0, clock: TransitionClock::new(now_ns), closing: false }
    }

    /// 反向形（2026-12-05 关闭动效）：从应用窗位（进度 1）收向图标位（进度 0），同一支弹簧——
    /// 关应用是开应用的时间倒影，两条转场共用一个进度变量与一套摆位。
    pub fn reverse(now_ns: u64) -> Self {
        Self { t: 1.0, v: 0.0, clock: TransitionClock::new(now_ns), closing: true }
    }

    /// 进度（0..=1）：放大从 0 走到 1，收起从 1 走到 0。
    pub fn progress(&self) -> f32 {
        self.t
    }

    /// 这一段走完没有（放大钉在 1、收起钉在 0）。
    pub fn done(&self) -> bool {
        if self.closing {
            self.t <= 0.0
        } else {
            self.t >= 1.0
        }
    }

    /// 是不是收起那一段。
    pub fn is_closing(&self) -> bool {
        self.closing
    }

    /// 运行时撤销动效时立即落到正确端点；只在第一次改变画面时返回 true。
    pub fn finish_motion(&mut self) -> bool {
        if self.done() { return false; }
        self.t = if self.closing { 0.0 } else { 1.0 };
        self.v = 0.0;
        true
    }

    /// 推进一拍，返回画面脏了没有（时间没往前走 = 不脏）。
    pub fn tick(&mut self, now_ns: u64) -> bool {
        self.tick_scaled(now_ns, 1000)
    }

    /// 只限制开关应用的装饰性阶段，启动后等首帧的时间另计。
    pub fn motion_deadline(&mut self, budget: berry_ui::MotionBudget) -> Option<u64> {
        if self.done() { return None; }
        self.clock.constrain(budget)
    }

    pub fn tick_budgeted(&mut self, now_ns: u64, budget: berry_ui::MotionBudget) -> bool {
        if !budget.springs || !budget.enabled || self.motion_deadline(budget).is_some_and(|d| now_ns >= d) {
            return self.finish_motion();
        }
        self.tick_scaled(now_ns, budget.duration_permille)
    }

    fn tick_scaled(&mut self, now_ns: u64, permille: u16) -> bool {
        if self.done() { return false; }
        let Some(dt) = self.clock.advance(now_ns, permille) else { return false };
        let target = if self.closing { 0.0 } else { 1.0 };
        advance_spring(&mut self.t, &mut self.v, target, OMEGA_OPEN, dt);
        // 到了收口线就钉住：临界阻尼渐近目标，按切换器那套 0.4% 的停驻阈要五百多毫秒，
        // 开关应用等不了那么久（最后这一点差距一帧里看不出）。
        if !self.closing && self.t >= OPEN_ZOOM_SETTLE {
            self.t = 1.0;
            self.v = 0.0;
        }
        if self.closing && self.t <= OPEN_ZOOM_SETTLE_CLOSE {
            self.t = 0.0;
            self.v = 0.0;
        }
        true
    }
}

/// 放大中的卡在进度 `t` 的矩形：起止矩形逐轴插值（圆整）。
pub fn zoom_rect(
    from: (i32, i32, u32, u32),
    to: (i32, i32, u32, u32),
    t: f32,
) -> (i32, i32, u32, u32) {
    let t = t.clamp(0.0, 1.0);
    (
        lerp_i32(from.0, to.0, t),
        lerp_i32(from.1, to.1, t),
        lerp_u32(from.2, to.2, t),
        lerp_u32(from.3, to.3, t),
    )
}

/// 冷启动占位卡正中的应用图标边长：先随卡略放大到 1.25 倍（进度 0.6 处），放大走完前缩到 0
/// 让位给应用的第一帧（界面库没有透明度，缩小是唯一的淡出）。
pub fn zoom_icon_px(icon_px: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let scale = if t <= 0.6 {
        1.0 + 0.25 * (t / 0.6)
    } else {
        1.25 * (1.0 - (t - 0.6) / 0.4)
    };
    ((icon_px as f32 * scale) + 0.5) as u32
}

/// 冷启动占位卡的圆角半径：图标位的圆角随进度收到 0（铺满时应用窗不带圆角）。
pub fn zoom_radius(from_r: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    ((from_r as f32 * (1.0 - t)) + 0.5) as u32
}

/// 临界阻尼连续解：相同的时间区间不因面板刷新率、输入插帧或切档被切成不同轨迹。
/// 保留单次 250ms 追赶上限；位置和速度一同推进，打断时保留动量。
#[inline]
fn advance_spring(x: &mut f32, v: &mut f32, target: f32, omega: f32, dt_total: f32) {
    let dt = f64::from(dt_total.clamp(0.0, 0.25));
    let w = f64::from(omega);
    let displacement = f64::from(*x) - f64::from(target);
    let velocity = f64::from(*v);
    let drift = (velocity + w * displacement) * dt;
    // no_std：对 z=ωdt/8 用 [4/4] Padé 近似 exp(-z)，三次平方还原。
    // 三种预设均满足 0 <= z <= 0.625，固定成本，无追帧循环。
    let z = w * dt * 0.125;
    let zz = z * z;
    let even = 1680.0 + zz * (180.0 + zz);
    let odd = z * (840.0 + 20.0 * zz);
    let decay = (even - odd) / (even + odd);
    let decay = decay * decay;
    let decay = decay * decay;
    let decay = decay * decay;
    *x = (f64::from(target) + (displacement + drift) * decay) as f32;
    *v = ((velocity - w * drift) * decay) as f32;
}

/// 重抓时起点已经是屏幕上的阻尼后位置，不能对它再做一次压缩。
/// 外拉沿原曲线续接：R(u+d)-R(u)=d*q²/(1+1.8*d*q)，q=1-1.8*R(u)。
/// 内拉按手指位移直接消除越界，越过另一端后才重新施阻尼。释放弹簧
/// 可能越过橡皮筋渐近线，此时不做奇异的逆变换，也不把起点硬夹回边界。
fn drag_from_visible(start: f32, delta: f32, max_s: f32) -> f32 {
    let over = start - start.clamp(0.0, max_s);
    if over == 0.0 { return rubber_band(start + delta, 0.0, max_s); }
    if over * delta >= 0.0 {
        let q = (1.0 - 1.8 * over.abs()).max(0.0);
        return start + delta * q * q / (1.0 + 1.8 * delta.abs() * q);
    }
    if delta.abs() <= over.abs() { return start + delta; }
    rubber_band(start + delta, 0.0, max_s)
}

/// 两端橡皮筋阻尼：落在 `[lo, hi]` 之内 1:1；越界按 `over / (1 + 1.8 * |over|)` 渐近压缩。
#[inline]
fn rubber_band(v: f32, lo: f32, hi: f32) -> f32 {
    if v < lo {
        let over = lo - v;
        lo - over / (1.0 + over * 1.8)
    } else if v > hi {
        let over = v - hi;
        hi + over / (1.0 + over * 1.8)
    } else {
        v
    }
}

#[inline]
fn round_f32(v: f32) -> f32 {
    if v >= 0.0 {
        (v + 0.5) as i32 as f32
    } else {
        (v - 0.5) as i32 as f32
    }
}

#[inline]
fn round_i32(v: f32) -> i32 {
    if v >= 0.0 { (v + 0.5) as i32 } else { (v - 0.5) as i32 }
}

#[inline]
fn round_u32(v: f32) -> u32 {
    if v <= 0.0 { 0 } else { (v + 0.5) as u32 }
}

#[inline]
fn lerp_i32(a: i32, b: i32, t: f32) -> i32 {
    round_i32(a as f32 + (b - a) as f32 * t)
}

#[inline]
fn lerp_u32(a: u32, b: u32, t: f32) -> u32 {
    round_u32(a as f32 + (b as f32 - a as f32) * t)
}

/// 把一张纵横比为 `card_w:card_h` 的缩略图装进 `pose_w × pose_h` 的落位矩形：两轴取小的
/// 缩放比，返回图面尺寸（不小于 1），在落位矩形里居中由调用方做。落位矩形与缩略图纵横比
/// 相差不到 2% 时原样返回——旧避让窗的缩略图就是内容带的纵横比，四舍五入的一两个像素不算。
/// 铺到边窗（2026-12-03 系统栏与安全区契约）的缩略图是整屏的，装进内容带纵横比的落位矩形时
/// 按高受限、宽收窄；直接拉成落位矩形的形状会把圆画成椭圆。
pub fn fit_card(pose_w: u32, pose_h: u32, card_w: u32, card_h: u32) -> (u32, u32) {
    let (cw, ch) = (card_w.max(1) as u64, card_h.max(1) as u64);
    let (pw, ph) = (pose_w.max(1) as u64, pose_h.max(1) as u64);
    let (wide, tall) = (pw * ch, ph * cw);
    if wide.abs_diff(tall) * 50 <= wide.max(tall) {
        return (pose_w.max(1), pose_h.max(1));
    }
    if wide > tall {
        ((ph * cw / ch).max(1) as u32, pose_h.max(1))
    } else {
        (pose_w.max(1), (pw * ch / cw).max(1) as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_clock_scales_future_steps_and_never_extends_a_live_transition() {
        let mut budget = berry_ui::Ui::<8>::new(360, 640).motion_budget();
        budget.duration_permille = 2000;
        budget.transition_cap_ns = 150_000_000;
        for closing in [false, true] {
            let mut z = if closing { OpenZoom::reverse(0) } else { OpenZoom::new(0) };
            let mut reference = z.clone();
            assert_eq!(z.motion_deadline(budget), Some(150_000_000));
            z.tick_budgeted(40_000_000, budget);
            reference.tick(20_000_000);
            assert_eq!(z.progress(), reference.progress());
            let mut fast = budget;
            fast.duration_permille = 500;
            fast.transition_cap_ns = u64::MAX;
            assert_eq!(z.motion_deadline(fast), Some(150_000_000));
            assert!(!z.tick_budgeted(30_000_000, fast));
            z.tick_budgeted(60_000_000, fast);
            reference.tick(60_000_000);
            assert_eq!(z.progress(), reference.progress());
            assert!(z.tick_budgeted(150_000_000, fast));
            assert_eq!(z.progress(), if closing { 0.0 } else { 1.0 });
            assert_eq!(z.motion_deadline(fast), None);
            assert!(!z.tick_budgeted(150_000_001, fast));
        }
        let mut near_wrap = OpenZoom::new(u64::MAX - 10);
        assert_eq!(near_wrap.motion_deadline(budget), Some(u64::MAX));
        assert!(near_wrap.tick_budgeted(u64::MAX, budget) && near_wrap.done());
    }

    #[test]
    fn switcher_does_not_replay_old_time_or_fire_selection_twice() {
        let mut b = berry_ui::Ui::<8>::new(360, 640).motion_budget();
        b.transition_cap_ns = 100_000_000;
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(2, 0, true, 0);
        assert!(c.tick_budgeted(20_000_000, b).0, "zero is a valid start");
        let mut reference = c.clone();
        assert_eq!(c.tick_budgeted(10_000_000, b), (false, None));
        c.tick_budgeted(50_000_000, b);
        reference.tick_budgeted(50_000_000, b);
        assert_eq!(c.open_t, reference.open_t);
        c.tick_budgeted(100_000_000, b);
        assert!(c.is_settled());
        c.on_down(&PHONE_VP, 540, 900, 110_000_000);
        assert_eq!(c.motion_deadline(b), None);
        c.on_move(&PHONE_VP, 640, 900, 120_000_000);
        let pos = c.scroll;
        c.on_move(&PHONE_VP, 240, 900, 115_000_000);
        assert_eq!(c.scroll, pos);
        assert_eq!(c.tick_budgeted(900_000_000, b), (false, None));
        c.on_cancel(910_000_000);
        c.tick_budgeted(1_010_000_000, b);
        let idx = c.select_current(1_020_000_000).unwrap();
        assert_eq!(c.motion_deadline(b), Some(1_120_000_000));
        assert_eq!(c.tick_budgeted(1_120_000_000, b).1, Some(SwitcherAction::Select(idx)));
        assert_eq!(c.tick_budgeted(1_120_000_001, b), (false, None));
    }

    /// 3 倍屏的手机档：状态栏 39vp、导航带 45vp、标题行 89px（图标 71 加缝 18）。
    const PHONE_VP: SwitcherViewport = SwitcherViewport {
        vp_w: 1080,
        vp_h: 1920,
        content_top: 117,
        content_bottom: 1785,
        header_h: 89,
        slop: 24,
    };
    /// 3 倍屏手机档上的前卡宽（视口宽 × CARD_SCALE）。
    const CARD_W: f32 = 1080.0 * CARD_SCALE;

    #[test]
    fn floating_layout_centers_active_and_peeks_neighbors_with_top_z() {
        let (poses, n) = compute_poses(CardLayout::Floating, 4, 1.0, &PHONE_VP);
        assert_eq!(n, 4);
        // Active card (idx 1) must be painted LAST (on top).
        let top = poses[n - 1];
        assert_eq!(top.idx, 1);
        let center_x = top.x + (top.w as i32) / 2;
        assert!((center_x - 540).abs() <= 2, "center_x={center_x}");
        // Neighbor 0 (newer, right) and neighbor 2 (older, left) are smaller and slightly lower.
        let p0 = poses[..n].iter().find(|p| p.idx == 0).unwrap();
        let p2 = poses[..n].iter().find(|p| p.idx == 2).unwrap();
        assert!(p0.w < top.w && p2.w < top.w);
        assert!(p0.x > top.x && p2.x < top.x);
        assert!(p0.y > top.y && p2.y > top.y);
        assert!(p0.visible && p2.visible);
    }

    fn card_of(poses: &[CardPose; RECENTS_MAX], n: usize, idx: usize) -> CardPose {
        poses[..n].iter().find(|p| p.idx == idx).copied().unwrap()
    }

    fn vp_for(w: u32, h: u32, density: Density) -> SwitcherViewport {
        let landscape = w > h;
        let status_h = density.vp(if landscape { 24 } else { 39 });
        let nav_h = density.vp(if landscape { 40 } else { 45 });
        SwitcherViewport {
            vp_w: w,
            vp_h: h,
            content_top: status_h,
            content_bottom: h.saturating_sub(nav_h),
            header_h: header_metrics(density).height,
            slop: 24,
        }
    }

    /// 卡片是整屏等比缩小、各卡共用屏高 49% 的竖向中线（iOS 实测 0.687 与 49%）：363×640dp 的屏上卡顶
    /// 93.8dp、卡底离屏底 106.7dp、宽 68.7%（iOS 换算 94.0、106.5–107.3、68.5–68.8dp）。横屏、放大显示
    /// 比例、紧凑档下去掉标题行装不下，按可用高收小——标题行在状态栏之下、卡在导航带之上。
    #[test]
    fn card_is_the_screen_scaled_on_a_shared_midline() {
        assert_eq!(PHONE_VP, vp_for(1080, 1920, Density::THREE));
        assert_eq!(card_scale(&PHONE_VP), CARD_SCALE);
        for layout in [CardLayout::Floating, CardLayout::Stacked] {
            let (poses, n) = compute_poses(layout, 1, 0.0, &PHONE_VP);
            let c = poses[0];
            assert_eq!(n, 1);
            assert_eq!((c.x, c.w), (169, 742), "{c:?}");
            assert!((c.y - 281).abs() <= 1 && (c.h as i32 - 1319).abs() <= 2, "{c:?}");
            let mid = c.y as f32 + c.h as f32 * 0.5;
            assert!((mid - 1920.0 * CARD_CENTER_Y).abs() <= 1.0, "midline {mid}");
            // 卡的纵横比等于屏的纵横比（差在圆整的一两个像素里）。
            assert!((c.w as i64 * 1920 - c.h as i64 * 1080).abs() <= 1920);
        }
        // 堆叠里每张卡的中点都落在同一条中线上，越靠左（越旧）越小、顶边越低。
        let (poses, n) = compute_poses(CardLayout::Stacked, 5, 1.0, &PHONE_VP);
        for p in &poses[..n] {
            let mid = p.y as f32 + p.h as f32 * 0.5;
            assert!((mid - 1920.0 * CARD_CENTER_Y).abs() <= 1.0, "{p:?}");
        }
        assert!(card_of(&poses, n, 0).h > card_of(&poses, n, 1).h && card_of(&poses, n, 1).h > card_of(&poses, n, 2).h);
        assert!(card_of(&poses, n, 2).y > card_of(&poses, n, 1).y && card_of(&poses, n, 1).y > card_of(&poses, n, 0).y);
        // 装不下就收小：标题行整行在状态栏之下、卡整张在导航带之上；前卡左右都在屏内。
        for (w, h, density) in [
            (1920u32, 1080u32, Density::THREE),
            (1080, 1920, Density::new(21, 5)),
            (1920, 1080, Density::new(21, 5)),
            (800, 600, Density::new(5, 3)),
            (1440, 2560, Density::FOUR),
        ] {
            let vp = vp_for(w, h, density);
            assert!(card_scale(&vp) > 0.05);
            for layout in [CardLayout::Floating, CardLayout::Stacked] {
                let (poses, n) = compute_poses(layout, 3, 0.0, &vp);
                for p in &poses[..n] {
                    let top = p.y - vp.header_h as i32;
                    assert!(top >= vp.content_top as i32, "{w}x{h} {density} {p:?}: 标题行压进状态栏");
                    assert!(p.y + p.h as i32 <= vp.content_bottom as i32, "{w}x{h} {density} {p:?}: 卡压进导航带");
                }
                let front = card_of(&poses, n, 0);
                assert!(front.x >= 0 && front.x + front.w as i32 <= vp.vp_w as i32, "{w}x{h} {density} {front:?}");
            }
        }
    }

    /// iOS 堆叠的一排，前卡是最新一张时（实测换算到 393pt 宽的屏，这里按视口宽折到 1080）：前卡居中
    /// （左右边距各 62pt），左邻露出 52pt、再左一张 9.7pt（左沿落在屏沿上）；绘制序从旧到新，最新的卡
    /// 最后画、压在最上；旧卡逐张略缩（0.98、0.96），各卡共用竖向中线。
    #[test]
    fn stacked_row_matches_ios_when_the_newest_card_is_in_focus() {
        let (poses, n) = compute_poses(CardLayout::Stacked, 4, 0.0, &PHONE_VP);
        assert_eq!(n, 4);
        assert_eq!([poses[0].idx, poses[1].idx, poses[2].idx, poses[3].idx], [3, 2, 1, 0]);
        let x = |i: usize| card_of(&poses, n, i).x;
        assert!((x(0) - 169).abs() <= 1 && (x(0) + card_of(&poses, n, 0).w as i32 - 911).abs() <= 1, "前卡居中");
        assert!(x(3) < x(2) && x(2) < x(1) && x(1) < x(0));
        // 露出的一截：第 1 层 13.3% 视口宽（52pt / 393pt），第 2 层 2.5%（9.7pt / 393pt），再往左一张比一张窄。
        let (s1, s2, s3) = ((x(0) - x(1)) as f32, (x(1) - x(2)) as f32, (x(2) - x(3)) as f32);
        assert!((s1 - 143.6).abs() <= 2.0, "第 1 层露出 {s1}");
        assert!((s2 - 27.0).abs() <= 2.0 && s3 < s2 && s3 > 6.0, "露出 {s1} {s2} {s3}");
        assert!((stack_sliver(2.0, CARD_W, 0.0) - s2).abs() <= 2.0, "sliver(2) 应等于第 2 层露出");
        // 再左一张的左沿落在屏沿上（iOS 那一条的左缘离屏沿 0.3pt）。
        assert!(x(2).abs() <= 3, "再左一张的左沿 {}", x(2));
        // 旧卡逐张略缩（iOS 0.98、0.957），各卡共用竖向中线：顶边下移、底边上移。
        let (h, y) = (|i: usize| card_of(&poses, n, i).h, |i: usize| card_of(&poses, n, i).y);
        let bottom = |i: usize| y(i) + h(i) as i32;
        assert!((h(1) as f32 - 1319.0 * 0.98).abs() <= 2.0 && (h(2) as f32 - 1319.0 * 0.96).abs() <= 2.0);
        assert!(y(3) > y(2) && y(2) > y(1) && y(1) > y(0));
        assert!(bottom(3) < bottom(2) && bottom(1) < bottom(0));
        // 满帽八张（RECENTS_MAX）全都还露着（最旧那张左沿出屏、右边还在屏内），整排不到 22% 视口宽。
        let (p8, n8) = compute_poses(CardLayout::Stacked, RECENTS_MAX, 0.0, &PHONE_VP);
        let oldest = card_of(&p8, n8, RECENTS_MAX - 1);
        let newest = card_of(&p8, n8, 0);
        assert!(newest.x - oldest.x < 1080 * 23 / 100, "八张的错开宽 {}", newest.x - oldest.x);
        assert!(p8[..n8].iter().all(|p| p.visible));
        assert!(oldest.x + oldest.w as i32 > 300, "最旧那张还得露出 {oldest:?}");
    }

    /// 右边有更新一张时（iOS 实测：焦点卡左沿 87pt、右邻露出 100pt、左邻 69pt、再左 17.5pt）：整排右移
    /// 6.4% 视口宽，前卡中轴偏到屏中线右边；更新的一张在屏右露出约四分之一屏宽、略放大，压住前卡右侧
    /// 不到四分之一；旧卡跟着多露一截；再往右的更新卡彻底出屏。
    #[test]
    fn stacked_row_shifts_right_and_keeps_the_newer_card_peeking() {
        let (poses, n) = compute_poses(CardLayout::Stacked, 5, 1.0, &PHONE_VP);
        assert_eq!([poses[0].idx, poses[1].idx, poses[2].idx, poses[3].idx, poses[4].idx], [4, 3, 2, 1, 0]);
        let (c0, c1, c2, c3) =
            (card_of(&poses, n, 0), card_of(&poses, n, 1), card_of(&poses, n, 2), card_of(&poses, n, 3));
        // 前卡左沿 22.1% 视口宽（87pt / 393pt）。
        assert!((c1.x - 239).abs() <= 2, "{c1:?}");
        // 更新的一张：露出屏右 25.5% 视口宽（100.2pt / 393pt），比前卡大 1.6%；盖住前卡右侧不到三成的宽
        // （前卡可见 76%：iOS 205.6pt / 270pt）。
        assert!(c0.visible && (1080 - c0.x - 275).abs() <= 5, "{c0:?}");
        assert!(c0.x < c1.x + c1.w as i32 && c0.x > c1.x + (c1.w as i32) * 7 / 10, "{c0:?} {c1:?}");
        assert!((c0.h as f32 - 1319.0 * 1.016).abs() <= 2.0 && c0.w > c1.w);
        // 左邻露出 17.5% 视口宽（69pt / 393pt），再左一张 4.4%（17.5pt / 393pt）。
        assert!((c1.x - c2.x - 189).abs() <= 2, "左邻露出 {}", c1.x - c2.x);
        assert!((c2.x - c3.x - 47).abs() <= 2, "再左露出 {}", c2.x - c3.x);
        // 滚动位置在 0 与 1 之间时两头连续：整排右移与两段错开量都按成数走（半程：前卡位 204px，
        // 半层旧卡露出 83px、再半层 19px；圆整后是 121、18、103）。
        let (mid, nm) = compute_poses(CardLayout::Stacked, 5, 0.5, &PHONE_VP);
        let m1 = card_of(&mid, nm, 1).x;
        let m2 = card_of(&mid, nm, 2).x;
        assert!((m1 - 121).abs() <= 1 && (m1 - m2 - 103).abs() <= 2, "{m1} {m2}");
        // 再滑一个卡位：卡 0 彻底离屏，卡 1 换到屏右露出一截。
        let (p5, n5) = compute_poses(CardLayout::Stacked, 5, 2.0, &PHONE_VP);
        assert!(!card_of(&p5, n5, 0).visible && card_of(&p5, n5, 0).x >= 1080);
        assert!(card_of(&p5, n5, 1).visible && card_of(&p5, n5, 2).visible);
    }

    /// 滑向旧应用：前卡顺手指 1:1 向右滑——行程是它从焦点位到「更新的一张」那位的距离；同一行程里
    /// 下一张只从它左后方露出三成上下。停到 scroll = 1.0 时前卡留在屏右露出约四分之一屏宽，压住当前
    /// 焦点卡右侧不到三成；再滑一个卡位彻底离屏。点选旧卡放大收口时，焦点卡提到 z 序最顶。
    #[test]
    fn stacked_front_card_exits_right_in_step_with_the_finger() {
        let (half, n) = compute_poses(CardLayout::Stacked, 3, 0.5, &PHONE_VP);
        let (rest, _) = compute_poses(CardLayout::Stacked, 3, 0.0, &PHONE_VP);
        let step = drag_step_px(&PHONE_VP, CardLayout::Stacked);
        assert!((step - CARD_W * (STACK_SHIFT_NEW + STACK_PITCH_NEW)).abs() < 1e-3, "step {step}");
        let dx0 = card_of(&half, n, 0).x - card_of(&rest, n, 0).x;
        assert!((dx0 as f32 - step * 0.5).abs() <= 2.0, "前卡右移 {dx0}");
        let dx1 = card_of(&half, n, 1).x - card_of(&rest, n, 1).x;
        assert!((dx1 - 95).abs() <= 2, "下一张右移 {dx1}");
        assert!((dx1 as f32) < dx0 as f32 * 0.4, "下一张动得比前卡慢得多：{dx1} 对 {dx0}");
        assert_eq!(half[n - 1].idx, 0);
        // 停在卡 1（scroll = 1.0）：卡 0 在屏右露出一截、只压住卡 1 右侧不到三成；卡 1 居焦点可见。
        let (at1, n1) = compute_poses(CardLayout::Stacked, 3, 1.0, &PHONE_VP);
        let (c0, c1) = (card_of(&at1, n1, 0), card_of(&at1, n1, 1));
        assert!(c0.visible && c0.x + c0.w as i32 > 1080 && (1080 - c0.x - 276).abs() <= 5, "{c0:?}");
        assert!(c0.x > c1.x + (c1.w as i32) * 7 / 10, "卡 0 只压住卡 1 右侧不到三成：{c0:?} {c1:?}");
        assert!(c1.visible && c1.x >= 0 && c1.x + c1.w as i32 <= 1080);
        // 再滑一个卡位：卡 0 彻底离屏。
        let (at2, n2) = compute_poses(CardLayout::Stacked, 3, 2.0, &PHONE_VP);
        let c0b = card_of(&at2, n2, 0);
        assert!(!c0b.visible && c0b.x >= 1080, "scroll=2 时卡 0 应已离屏: {c0b:?}");
        // 点选后排卡（idx = 2）放大收口时：open_t < 1 期焦点卡 2 排在 z 序末尾（最顶层）。
        let mut ctrl = SwitcherCtrl::new(CardLayout::Stacked);
        ctrl.open(3, 0, false, 0);
        ctrl.focus_idx = 2;
        ctrl.open_t = 0.5;
        let (p_close, nc) = ctrl.poses(&PHONE_VP);
        assert_eq!(p_close[nc - 1].idx, 2, "放大收口的焦点卡必须排在 z 序最顶");
        assert!(p_close[nc - 1].visible);
    }

    /// 命中跟卡面走：宿主登记每张卡实际画出来的矩形——前卡的缩略图比落位矩形窄（铺到边应用的缩略图是
    /// 整屏的比例），旧卡只露左缘一截。落位矩形里、卡面之外的点不算点到卡（那是压暗底图）；没登记的卡
    /// 照落位矩形算；标题行跟着卡面左右内缩。
    #[test]
    fn hit_card_follows_the_registered_card_face() {
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(2, 0, false, 0);
        let (poses, n) = c.poses(&PHONE_VP);
        let front = poses[..n].iter().find(|p| p.idx == 0).unwrap();
        let older = poses[..n].iter().find(|p| p.idx == 1).unwrap();
        // 前卡面比落位矩形窄 120 像素（两边各 60）；旧卡只露左缘 22 像素。
        c.hit_rects[0] = Some((front.x + 60, front.y, front.w - 120, front.h));
        c.hit_rects[1] = Some((older.x, older.y, 22, older.h));
        assert!(older.x + 22 <= front.x, "旧卡露出的左缘在前卡落位矩形的左沿之外或相接");
        // 前卡落位矩形左沿内 20 像素、旧卡露出的一截之外：卡面之外的压暗底图，不算点到卡。
        let (px, py) = (front.x + 20, front.y + 200);
        assert_eq!(c.hit_card(&PHONE_VP, px, py), None, "卡面之外的压暗底图不算点到卡");
        // 标题行跟着卡面：卡面之上、标题行高度之内算；落位矩形里卡面之外的同一高度不算。
        assert_eq!(c.hit_card(&PHONE_VP, front.x + 100, front.y - 10), Some(0));
        assert_eq!(c.hit_card(&PHONE_VP, front.x + 20, front.y - 10), None);
        // 卡面之内照常；旧卡露出的一截之内也算旧卡。
        assert_eq!(c.hit_card(&PHONE_VP, front.x + 100, py), Some(0));
        assert_eq!(c.hit_card(&PHONE_VP, older.x + 5, older.y + 200), Some(1));
        // 没登记的卡退回落位矩形（整张）：同一个点落进旧卡的落位矩形。
        c.hit_rects[1] = None;
        assert_eq!(c.hit_card(&PHONE_VP, px, py), Some(1));
        c.hit_rects[0] = None;
        assert_eq!(c.hit_card(&PHONE_VP, px, py), Some(0));
    }

    #[test]
    fn stack_helpers_bounds() {
        assert_eq!(stack_offset(0.0, CARD_W, 0.0), 0.0);
        assert_eq!(stack_offset(-1.0, CARD_W, 1.0), 0.0);
        assert_eq!(stack_sliver(0.5, CARD_W, 0.0), 0.0);
        assert!(stack_offset(1.0, CARD_W, 0.0) > stack_offset(0.5, CARD_W, 0.0));
        // 右边有更新一张时旧卡错开得更多；成数两头都夹住。
        assert!(stack_offset(1.0, CARD_W, 1.0) > stack_offset(1.0, CARD_W, 0.0));
        assert!(stack_offset(3.0, CARD_W, 0.5) > stack_offset(3.0, CARD_W, 0.0));
        assert_eq!(stack_offset(3.0, CARD_W, 7.0), stack_offset(3.0, CARD_W, 1.0));
        assert_eq!(stack_offset(3.0, CARD_W, -7.0), stack_offset(3.0, CARD_W, 0.0));
        // 饱和收敛：极限是 STACK_STEP_1 + STACK_STEP_2·(1 + c) / c ≈ 44% 前卡宽，五十层离它不到 3 个
        // 百分点；八张卡（最旧离前卡 7 层）不到 32%。露出的一截单调变窄。
        let limit = STACK_STEP_1 + STACK_STEP_2 * (1.0 + STACK_SAT) / STACK_SAT;
        assert!((limit - 0.441).abs() < 0.001, "limit {limit}");
        assert!((stack_offset(50.0, CARD_W, 0.0) / CARD_W - limit).abs() < 0.03);
        assert!(stack_offset(7.0, CARD_W, 0.0) < CARD_W * 0.32);
        assert!(stack_offset(3.0, CARD_W, 0.0) < stack_offset(50.0, CARD_W, 0.0));
        assert!(stack_sliver(4.0, CARD_W, 0.0) < stack_sliver(3.0, CARD_W, 0.0));
        assert_eq!(stack_scale(0.0), 1.0);
        assert!((stack_scale(-0.5) - 1.0 - STACK_GROW * 0.5).abs() < 1e-6);
        assert!((stack_scale(1.0) - 0.980).abs() < 1e-5);
        assert!((stack_scale(2.0) - 0.960).abs() < 1e-5);
        assert_eq!(stack_scale(100.0), STACK_SHRINK_MIN);
        // d = 1 处不断开（两侧取值相同），但斜率在这里折一下：第 1 层每单位 19.3% 卡宽，第 2 层起只有 3.6% × 1.17。
        let at_one = stack_offset(1.0, CARD_W, 0.0);
        assert!((at_one - CARD_W * STACK_STEP_1).abs() < 1e-3);
        assert!((stack_offset(1.0, CARD_W, 0.0) - stack_offset(0.999, CARD_W, 0.0) - CARD_W * STACK_STEP_1 * 0.001).abs() < 1e-3);
        assert!((stack_offset(1.001, CARD_W, 0.0) - at_one - CARD_W * STACK_STEP_2 * (1.0 + STACK_SAT) * 0.001).abs() < 1e-3);
        // 手指行程：悬浮一个卡距；堆叠 = 前卡宽 × （右移 + 新卡卡位）。
        assert!((drag_step_px(&PHONE_VP, CardLayout::Floating) - CARD_W * 0.82).abs() < 1e-3);
        assert!((drag_step_px(&PHONE_VP, CardLayout::Stacked) - CARD_W * (STACK_SHIFT_NEW + STACK_PITCH_NEW)).abs() < 1e-3);
        // 装不下收小的时候行程跟着卡宽走（横屏）。
        let land = vp_for(1920, 1080, Density::THREE);
        assert!((drag_step_px(&land, CardLayout::Stacked) - 1920.0 * card_scale(&land) * (STACK_SHIFT_NEW + STACK_PITCH_NEW)).abs() < 1e-3);
        // 裁剪窗宽度：实际左沿差 + 左投影 + 前卡圆角半径 + 2 像素抗缝；逆序左沿不负溢出。
        assert_eq!(stacked_clip_width(140, 198, 28, 48), 58 + 28 + 48 + 2);
        assert_eq!(stacked_clip_width(200, 180, 28, 48), 28 + 48 + 2);
    }

    /// 标题行度量随密度走（iOS 实测换算：图标 23.5vp、图标底到卡顶 6vp、图标与名称 7vp、名称 14vp、图标
    /// 左缘内缩卡宽 11.7%）：3 倍屏上图标 71px、标题行 89px；放大显示比例（21/5）下逐项跟着长；图标占
    /// 屏宽 6.5%（iOS 25.4pt / 393pt）。
    #[test]
    fn header_metrics_follow_the_density() {
        let m3 = header_metrics(Density::THREE);
        assert_eq!(
            (m3.icon_px, m3.gap_above, m3.height, m3.title_gap, m3.title_em, m3.inset_permille),
            (71, 18, 89, 21, 42, 117)
        );
        let big = header_metrics(Density::new(21, 5));
        assert_eq!((big.icon_px, big.gap_above, big.height, big.title_gap, big.title_em), (99, 25, 124, 29, 59));
        assert!((m3.icon_px as f32 / Density::THREE.vp(363) as f32 * 100.0 - 6.5).abs() < 0.2);
    }

    /// 缩略图里的卡角半径：屏上要 30vp，缩略图是整屏的 1/3、卡位是整屏缩 0.687，所以 3 倍屏上是
    /// 90 / (0.687 × 3) ≈ 44 像素，放大回卡位恰好 91px；收小的卡（横屏、放大显示比例）半径跟着调，屏上
    /// 仍是 30vp，且不超过缩略图短边的一半。分母给 0 按 1 算。
    #[test]
    fn thumb_radius_lands_on_30vp_on_screen() {
        let r = thumb_radius_px(Density::THREE, card_scale(&PHONE_VP), 3);
        assert_eq!(r, 44);
        assert!((r as f32 * card_scale(&PHONE_VP) * 3.0 - 90.0).abs() <= 1.5);
        for (w, h, density) in [
            (1920u32, 1080u32, Density::THREE),
            (1080, 1920, Density::new(21, 5)),
            (1440, 2560, Density::FOUR),
            (800, 600, Density::new(5, 3)),
        ] {
            let vp = vp_for(w, h, density);
            let r = thumb_radius_px(density, card_scale(&vp), 3);
            let on_screen = r as f32 * card_scale(&vp) * 3.0;
            assert!((on_screen - density.vp(CARD_RADIUS_VP) as f32).abs() <= 1.5, "{w}x{h} {density}: {on_screen}");
            assert!(r as u64 * 2 <= (w.min(h) / 3) as u64, "半径不超过缩略图短边的一半：{r}");
        }
        assert_eq!(thumb_radius_px(Density::THREE, CARD_SCALE, 0), 131);
    }

    /// 进出缩放的整屏起点跟着快照的纵横比走：铺到边应用的快照与视口同形，起点是整幅视口（连两条带）；
    /// 旧窗的快照只有内容带那么大，起点是内容带。宿主在控制器里登记了起点，前卡就从它收到卡位；
    /// 没登记退内容带。
    #[test]
    fn zoom_starts_from_the_rect_the_app_really_covered() {
        assert_eq!(zoom_full_rect(&PHONE_VP, 360, 640), (0, 0, 1080, 1920));
        assert_eq!(zoom_full_rect(&PHONE_VP, 1080, 1920), (0, 0, 1080, 1920));
        assert_eq!(zoom_full_rect(&PHONE_VP, 363, 645), (0, 0, 1080, 1920));
        assert_eq!(zoom_full_rect(&PHONE_VP, 360, 556), (0, 117, 1080, 1668));
        assert_eq!(zoom_full_rect(&PHONE_VP, 0, 0), (0, 117, 1080, 1668));
        fn front_of(c: &SwitcherCtrl) -> CardPose {
            let (poses, n) = c.poses(&PHONE_VP);
            card_of(&poses, n, 0)
        }
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        assert_eq!(c.focus_index(), None);
        c.open(2, 0, true, 0);
        assert_eq!((c.open_t, c.focus_index()), (0.0, Some(0)));
        // 没登记：内容带。
        let front = front_of(&c);
        assert_eq!((front.x, front.y, front.w, front.h), (0, 117, 1080, 1668));
        // 登记整幅：首帧就是应用铺满的那一屏。
        c.zoom_full = Some(zoom_full_rect(&PHONE_VP, 360, 640));
        let front = front_of(&c);
        assert_eq!((front.x, front.y, front.w, front.h), (0, 0, 1080, 1920));
        // 半程：两端的中点，仍是屏的纵横比；标题行顶在卡顶之上一个标题行高。落定后回到卡位。
        let (slot_poses, slot_n) = compute_poses(CardLayout::Stacked, 2, 0.0, &PHONE_VP);
        let slot = card_of(&slot_poses, slot_n, 0);
        c.open_t = 0.5;
        let front = front_of(&c);
        let want = zoom_rect((0, 0, 1080, 1920), (slot.x, slot.y, slot.w, slot.h), 0.5);
        assert_eq!((front.x, front.y, front.w, front.h), want);
        assert_eq!(front.header_y, front.y - PHONE_VP.header_h as i32);
        c.open_t = 1.0;
        let front = front_of(&c);
        assert_eq!((front.x, front.y, front.w, front.h), (slot.x, slot.y, slot.w, slot.h));
    }

    #[test]
    fn edge_regrab_matches_continuous_pull_and_can_escape_extreme_fling() {
        for max in [0.0, 1.0, 7.0] {
            for sign in [-1.0, 1.0] {
                let edge = if sign < 0.0 { 0.0 } else { max };
                for i in 1..=128 {
                    let raw = edge + sign * i as f32 / 32.0;
                    let start = rubber_band(raw, 0.0, max);
                    assert_eq!(drag_from_visible(start, 0.0, max), start);
                    for d in [0.01, 0.1, 1.0] {
                        let next = drag_from_visible(start, sign*d, max);
                        assert!((next - rubber_band(raw + sign*d, 0.0, max)).abs() < 0.00001);
                    }
                }
                let extreme = edge + sign * 0.8;
                assert_eq!(drag_from_visible(extreme, sign * 0.1, max), extreme);
                assert_eq!(drag_from_visible(extreme, -sign * 0.1, max), extreme - sign * 0.1);
                let across = drag_from_visible(extreme, -sign * (max + 1.2), max);
                assert!((across - rubber_band(max - edge - sign * 0.4, 0.0, max)).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn recents_regrab_preserves_edge_and_drag_direction() {
        for layout in [CardLayout::Floating, CardLayout::Stacked] {
            for (edge, direction) in [(0, -1), (2, 1)] {
                let mut c = SwitcherCtrl::new(layout);
                c.open(3, edge, false, 0);
                c.on_down(&PHONE_VP, 540, 900, 1_000_000);
                c.on_move(&PHONE_VP, 540 + direction * 320, 900, 60_000_000);
                c.on_up(&PHONE_VP, 540 + direction * 320, 900, 65_000_000);
                c.tick(81_000_000);
                let grabbed = c.scroll;
                assert!((grabbed - edge as f32) * direction as f32 > 0.0);
                c.on_down(&PHONE_VP, 540, 900, 82_000_000);
                let delta = direction * (PHONE_VP.slop + 1);
                c.on_move(&PHONE_VP, 540 + delta, 900, 100_000_000);
                assert!((c.scroll - grabbed) * direction as f32 > 0.0,
                        "edge reversed {layout:?} {edge}: {grabbed} -> {}", c.scroll);
                c.on_move(&PHONE_VP, 540, 900, 120_000_000);
                assert!((c.scroll - grabbed).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn drag_follows_rubber_bands_and_snaps_by_velocity() {
        let mut c = SwitcherCtrl::new(CardLayout::Floating);
        c.open(3, 0, false, 0);
        // Drag left at left-most card (idx 0, scroll=0 -> negative): rubber-banded!
        c.on_down(&PHONE_VP, 540, 900, 1_000_000);
        c.on_move(&PHONE_VP, 240, 900, 30_000_000);
        assert!(c.scroll < 0.0 && c.scroll > -0.5, "rubber band at 0: {}", c.scroll);
        assert_eq!(c.on_up(&PHONE_VP, 240, 900, 40_000_000), None);
        // Tick spring back to 0.
        let mut t = 40_000_000u64;
        for _ in 0..80 {
            t += 16_000_000;
            c.tick(t);
        }
        assert!(c.scroll.abs() < 0.01, "snapped back to 0: {}", c.scroll);

        // A slower drag (120 px right, 3600 px/s smoothed) plus the velocity projection lands on card 1:
        // 120 / 608 = 0.20 + 5.9 * 0.14 ~= 1.03 -> snaps to 1.
        c.on_down(&PHONE_VP, 300, 900, t);
        c.on_move(&PHONE_VP, 420, 900, t + 20_000_000);
        c.on_up(&PHONE_VP, 420, 900, t + 40_000_000);
        for _ in 0..80 {
            t += 16_000_000;
            c.tick(t);
        }
        assert!((c.scroll - 1.0).abs() < 0.01, "snapped to 1: {}", c.scroll);
    }

    #[test]
    fn tap_rebounding_visible_edge_selects_without_jump() {
        for layout in [CardLayout::Floating, CardLayout::Stacked] {
            for offset in [-100.0, 60.0] {
                let mut c = SwitcherCtrl::new(layout);
                c.open(1, 0, false, 0);
                c.dismiss_idx = Some(0);
                c.dismiss_y = offset;
                let before = c.poses(&PHONE_VP).0[0];
                let x = before.x + before.w as i32 / 2;
                let y = if offset < 0.0 { before.header_y + 2 } else { before.y + before.h as i32 - 2 };
                assert_eq!(c.hit_card(&PHONE_VP, x, y), Some(0));
                c.on_down(&PHONE_VP, x, y, 10_000_000);
                assert_eq!(c.on_up(&PHONE_VP, x, y, 30_000_000), None, "visible edge lost");
                assert_eq!(c.poses(&PHONE_VP).0[0].y, before.y);
                let mut selected = 0;
                for i in 1..=60 {
                    if let Some(action) = c.tick(30_000_000 + i * 16_000_000).1 {
                        assert_eq!(action, SwitcherAction::Select(0));
                        assert_eq!(c.dismiss_state(), (None, 0.0));
                        selected += 1;
                    }
                }
                assert_eq!(selected, 1);
                assert!(!c.is_animating());
            }
        }
    }

    #[test]
    fn vertical_regrab_crosses_origin_without_transferring_displacement() {
        let mut c = SwitcherCtrl::new(CardLayout::Floating);
        c.open(3, 0, false, 0);
        c.dismiss_idx = Some(0);
        c.dismiss_y = -60.0;
        c.on_down(&PHONE_VP, 540, 900, 1);
        c.on_move(&PHONE_VP, 540, 1000, 20_000_000);
        assert_eq!(c.dismiss_y, 10.0);
        c.on_cancel(30_000_000);
        c.on_down(&PHONE_VP, 540, 900, 40_000_000);
        c.on_move(&PHONE_VP, 540, 800, 60_000_000);
        assert_eq!(c.dismiss_y, -60.0);
        c.on_cancel(70_000_000);
        c.hit_rects[0] = Some((0, 0, 10, 10));
        c.hit_rects[1] = Some((500, 600, 240, 480));
        c.on_down(&PHONE_VP, 540, 900, 80_000_000);
        assert_eq!(c.dismiss_idx, Some(1));
        assert_eq!(c.dismiss_y, 0.0);
    }

    #[test]
    fn vertical_regrab_keeps_visible_y_and_cancel_returns_to_rest() {
        for layout in [CardLayout::Floating, CardLayout::Stacked] {
            for delta in [-80, 120] {
                let mut c = SwitcherCtrl::new(layout);
                c.open(3, 0, false, 0);
                c.on_down(&PHONE_VP, 540, 900, 1_000_000);
                c.on_move(&PHONE_VP, 540, 900 + delta, 200_000_000);
                assert_eq!(c.on_up(&PHONE_VP, 540, 900 + delta, 220_000_000), None);
                c.tick(252_000_000);
                let held = c.dismiss_y;
                assert!(held.abs() > 10.0);
                c.on_down(&PHONE_VP, 540, 900, 255_000_000);
                assert_eq!(c.dismiss_y, held, "vertical regrab jumped");
                c.on_move(&PHONE_VP, 540, 900 + delta, 400_000_000);
                assert_eq!(c.dismiss_y, held + if delta < 0 { -80.0 } else { 30.0 });
                c.on_move(&PHONE_VP, 540, 900, 450_000_000);
                assert_eq!(c.dismiss_y, held);
                c.on_cancel(460_000_000);
                for i in 1..=60 { assert_eq!(c.tick(460_000_000 + i * 16_000_000).1, None); }
                assert_eq!(c.dismiss_idx, None);
                assert!(!c.is_animating());
            }
        }
    }

    #[test]
    fn swipe_up_dismisses_above_threshold_and_rebounds_below() {
        let mut c = SwitcherCtrl::new(CardLayout::Floating);
        c.open(3, 0, false, 0);
        // Gentle short lift -> rebounds, no dismiss.
        c.on_down(&PHONE_VP, 540, 900, 1_000_000);
        c.on_move(&PHONE_VP, 540, 820, 200_000_000);
        assert_eq!(c.on_up(&PHONE_VP, 540, 820, 220_000_000), None);
        let mut t = 220_000_000u64;
        let mut fired = None;
        for _ in 0..60 {
            t += 16_000_000;
            if let (_, Some(act)) = c.tick(t) {
                fired = Some(act);
            }
        }
        assert_eq!(fired, None);

        // Strong upward swipe -> dismisses card 0.
        c.on_down(&PHONE_VP, 540, 900, t);
        c.on_move(&PHONE_VP, 540, 500, t + 40_000_000);
        c.on_up(&PHONE_VP, 540, 400, t + 60_000_000);
        for _ in 0..80 {
            t += 16_000_000;
            if let (_, Some(act)) = c.tick(t) {
                fired = Some(act);
                break;
            }
        }
        assert_eq!(fired, Some(SwitcherAction::Dismiss(0)));
        // 删掉 idx < scroll 的前卡时，scroll、scroll_target 与 focus_idx 同步左移，不被弹簧拉走。
        let mut s = SwitcherCtrl::new(CardLayout::Stacked);
        s.open(4, 2, false, 0);
        s.remove_card(0);
        assert_eq!(s.count, 3);
        assert!((s.scroll - 1.0).abs() < 1e-4 && (s.scroll_target - 1.0).abs() < 1e-4);
        assert_eq!(s.focus_idx, 1);
    }

    #[test]
    fn open_and_close_springs_are_interruptible() {
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(2, 0, true, 0);
        assert_eq!(c.open_t, 0.0);
        // Advance halfway through open spring.
        let mut t = 0u64;
        for _ in 0..5 {
            t += 16_000_000;
            c.tick(t);
        }
        assert!(c.open_t > 0.1 && c.open_t < 0.99, "mid-open={}", c.open_t);
        // Settle open.
        for _ in 0..60 {
            t += 16_000_000;
            c.tick(t);
        }
        assert!((c.open_t - 1.0).abs() < 0.01);
        // Tap card 0 -> starts closing spring.
        c.on_down(&PHONE_VP, 580, 900, t);
        assert_eq!(c.on_up(&PHONE_VP, 580, 900, t + 10_000_000), None);
        t += 10_000_000;
        for _ in 0..3 {
            t += 16_000_000;
            let (_, act) = c.tick(t);
            assert_eq!(act, None);
        }
        // Interrupt mid-close with a new touch -> stays in switcher, does not select!
        c.on_down(&PHONE_VP, 580, 900, t);
        assert_eq!(c.closing_to, None);
        c.on_cancel(t + 10_000_000);
        t += 10_000_000;
        for _ in 0..60 {
            t += 16_000_000;
            let (_, act) = c.tick(t);
            assert_eq!(act, None);
        }
        assert!((c.open_t - 1.0).abs() < 0.01);
    }

    #[test]
    fn open_zoom_reduction_finishes_once_in_both_directions() {
        for (mut z, endpoint) in [(OpenZoom::new(100), 1.0), (OpenZoom::reverse(100), 0.0)] {
            assert!(z.tick(50_000_100));
            assert!(!z.done());
            assert!(z.finish_motion());
            assert_eq!(z.progress(), endpoint);
            assert!(z.done());
            assert!(!z.finish_motion());
            assert!(!z.tick(u64::MAX));
        }
    }

    /// 开应用放大：进度单调不越界、四百毫秒内走完；与切换器收口同一支弹簧（半程 ~100 毫秒）。
    /// 负例（宿主突变核过）：把收口线撤掉，这一条先红——五百多毫秒才停。
    #[test]
    fn critical_motion_matches_exponential_reference_with_initial_velocity() {
        for omega in [OMEGA_OPEN, OMEGA_DISMISS, OMEGA_SCROLL] {
            for (start, speed, target) in [(1.0, -7.0, 0.0), (-450.0, 750.0, 500.0), (0.0, -25.0, 0.0)] {
                for ms in 0..=250 {
                    let (mut x, mut v) = (start, speed);
                    let dt = ms as f32 / 1000.0;
                    advance_spring(&mut x, &mut v, target, omega, dt);
                    let w = f64::from(omega);
                    let t = f64::from(dt);
                    let d = f64::from(start - target);
                    let b = f64::from(speed) + w * d;
                    let scale = (-w * t).exp();
                    let expected = f64::from(target) + (d + b*t) * scale;
                    let expected_v = (f64::from(speed) - w*b*t) * scale;
                    assert!((f64::from(x) - expected).abs() < 0.0001);
                    assert!((f64::from(v) - expected_v).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn zoom_and_cards_agree_at_equal_wall_times_across_refresh_rates() {
        for closing in [false, true] {
            for ns in [50_000_000u64, 100_000_000, 200_000_000, 250_000_000] {
                let sample = |frames: u64| {
                    let mut z = if closing { OpenZoom::reverse(0) } else { OpenZoom::new(0) };
                    let mut cards = SwitcherCtrl::new(CardLayout::Stacked);
                    cards.open(3, 0, true, 0);
                    for i in 1..=frames {
                        z.tick(ns*i/frames);
                        cards.tick(ns*i/frames);
                    }
                    [z.progress(), cards.open_t]
                };
                let baseline = sample(1);
                for frames in [3, 6, 9, 12, 24, 36] {
                    let value = sample(frames);
                    for j in 0..2 {
                        assert!((value[j] - baseline[j]).abs() * 4096.0 < 0.25,
                            "frame split drift {ns} {frames}: {value:?} vs {baseline:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn open_zoom_is_monotonic_and_settles_within_400ms() {
        let mut z = OpenZoom::new(1_000_000_000);
        assert_eq!(z.progress(), 0.0);
        // 时间没往前走不脏。
        assert!(!z.tick(1_000_000_000));
        let mut t = 1_000_000_000u64;
        let mut prev = 0.0f32;
        let mut done_at = None;
        for _ in 0..40 {
            t += 16_000_000;
            let dirty = z.tick(t);
            let p = z.progress();
            assert!(p >= prev && p <= 1.0, "progress {p} after {prev}");
            assert_eq!(dirty, p < 1.0 || prev < 1.0);
            prev = p;
            if z.done() && done_at.is_none() {
                done_at = Some(t - 1_000_000_000);
            }
        }
        let done_at = done_at.expect("settles");
        assert!(done_at >= 240_000_000 && done_at <= 400_000_000, "settled at {done_at} ns");
        // 走完之后再拨时间不脏；33ms 慢拍（30Hz）与时钟回拨同样单调收口。
        t += 16_000_000;
        assert!(!z.tick(t));
        assert!(!z.tick(t - 1));
        let mut slow = OpenZoom::new(0);
        let mut ts = 0u64;
        for _ in 0..20 {
            ts += 33_000_000;
            slow.tick(ts);
            assert!(slow.progress() >= 0.0 && slow.progress() <= 1.0);
        }
        assert!(slow.done(), "30Hz 慢拍 660ms 内应收口");
    }

    /// 退出切换器时选中当前这一张（2026-12-05）：取离滚动位置最近的一张，起与点卡片同一条收口弹簧——
    /// 滚动位置对准它、收口标记在位、进度目标 0，弹簧到头报 `Select`；没卡片、已在收口时不重复起。
    #[test]
    fn select_current_picks_the_nearest_card_and_closes_like_a_tap() {
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        assert_eq!(c.select_current(0), None, "no cards: nothing to expand");
        c.open(3, 0, true, 0);
        // 进场弹簧落定（从应用进：前卡从整屏收进卡位）。
        let mut t = 0u64;
        for _ in 0..40 {
            t += 16_000_000;
            c.tick(t);
        }
        assert_eq!(c.open_t, 1.0, "the open spring has landed on the card slot");
        assert_eq!(c.current(), Some(0), "nothing swiped: the top card is the current one");
        assert_eq!(c.select_current(t), Some(0));
        assert_eq!(c.closing_to, Some(0));
        assert_eq!(c.open_target, 0.0, "the same close-to-full-screen spring a tap starts");
        assert_eq!(c.select_current(t), None, "already closing: not restarted");
        let mut action = None;
        for _ in 0..40 {
            t += 16_000_000;
            if let Some(a) = c.tick(t).1 {
                action = Some(a);
            }
        }
        assert_eq!(action, Some(SwitcherAction::Select(0)));
        assert_eq!(c.open_t, 0.0, "landed on the full-screen app");
        // 滑到第二张一半：离它最近，就展开第二张；滚动位置同时对准它。
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(3, 0, false, 0);
        c.scroll = 1.4;
        c.scroll_target = 1.4;
        assert_eq!(c.current(), Some(1));
        assert_eq!(c.select_current(0), Some(1));
        assert_eq!((c.scroll_target, c.focus_idx), (1.0, 1));
        // 橡皮筋里拖出左端：最近的是第一张。
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(2, 0, false, 0);
        c.scroll = -0.7;
        assert_eq!(c.current(), Some(0));
    }

    /// 排布落定只认「停在卡位」：进出弹簧落回卡位之后是落定；放大收回应用走完之后弹簧也停了，却不是
    /// （焦点卡满屏——宿主拿这一条判打不打落定的串口行，上机验收照落定行对几何）。手指按着没动、
    /// 滚动弹簧在走、收口途中都不算。
    #[test]
    fn settled_only_means_at_rest_in_the_card_slot() {
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(3, 0, true, 0);
        assert!(!c.is_settled(), "the open spring starts from the full-screen app");
        let mut t = 0u64;
        for _ in 0..40 {
            t += 16_000_000;
            c.tick(t);
        }
        assert_eq!(c.open_t, 1.0, "landed in the card slot");
        assert!(c.is_settled(), "at rest in the card slot: settled");
        // 手指按着没动：弹簧不走，也不算落定；取消之后又是落定。
        c.on_down(&PHONE_VP, 540, 900, t);
        assert!(c.is_dragging() && !c.is_animating(), "holding still moves no spring");
        assert!(!c.is_settled(), "a finger is down");
        c.on_cancel(t);
        assert!(c.is_settled(), "released: settled again");
        // 滚动弹簧在走（甩了一下的中途）：不算落定；落回卡位之后算。
        c.scroll_target = 1.0;
        assert!(c.is_animating());
        assert!(!c.is_settled(), "the scroll spring is moving");
        for _ in 0..40 {
            t += 16_000_000;
            c.tick(t);
        }
        assert_eq!(c.scroll, 1.0);
        assert!(c.is_settled(), "the scroll spring has landed on a card slot");
        // 放大收回应用：收口途中不算；走完之后弹簧全停，仍不算——那一刻焦点卡是满屏的。
        assert_eq!(c.select_current(t), Some(1));
        assert!(!c.is_settled(), "closing");
        let mut action = None;
        let mut ticks_after = 0;
        for _ in 0..60 {
            t += 16_000_000;
            if c.tick(t).1.is_some() {
                action = Some(());
            } else if action.is_some() {
                ticks_after += 1;
            }
        }
        assert!(action.is_some(), "the close spring reports Select");
        assert!(ticks_after > 0, "the host keeps ticking until the app frame lands");
        assert!(!c.is_animating() && !c.is_dragging(), "every spring is at rest on the full-screen app");
        assert_eq!(c.open_t, 0.0);
        assert!(!c.is_settled(), "zoomed back into the app: at rest, but not a settled layout");
    }

    /// 低帧率下照墙钟走完（2026-12-05）：每拍 100 毫秒（一帧要整幅缩放的机器）时，放大与收起都在五拍、
    /// 也就是五百毫秒内收口，进度单调；切换器的进出弹簧同样。长停顿之后一段至多按 250 毫秒算。
    #[test]
    fn springs_keep_wall_clock_time_at_ten_frames_a_second() {
        for closing in [false, true] {
            let mut z = if closing { OpenZoom::reverse(0) } else { OpenZoom::new(0) };
            let mut prev = z.progress();
            let mut done_tick = None;
            for i in 1..=8 {
                let t = i as u64 * 100_000_000;
                z.tick(t);
                let p = z.progress();
                assert!(if closing { p <= prev } else { p >= prev }, "tick {i}: {p} after {prev}");
                prev = p;
                if z.done() && done_tick.is_none() {
                    done_tick = Some(i);
                }
            }
            let at = done_tick.unwrap_or(99);
            assert!(at <= 5, "closing={closing}: settled on tick {at} (should be within 500ms of wall-clock time)");
        }
        // 切换器从应用进（前卡从整屏收进卡位）：它的收口线是千分之四，比开关动效的百分之 1.5 严——
        // 100 毫秒一拍，六拍、也就是六百毫秒内落到卡位。
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(2, 0, true, 0);
        assert_eq!(c.open_t, 0.0);
        for i in 1..=6 {
            c.tick(i * 100_000_000);
        }
        assert_eq!((c.open_t, c.is_animating()), (1.0, false), "landed on the card slot within six slow ticks");
        // 长停顿：一拍追 250 毫秒，不一口气跳到头之外的乱处。
        let mut z = OpenZoom::new(0);
        z.tick(3_000_000_000);
        let p = z.progress();
        assert!(p > 0.9 && p < 1.0, "one tick after a long stall advances 250ms of spring time: {p}");
        // 之后照常：再过一百来毫秒（六七拍）收口——与从头 60 赫兹走的那一条落在同一时刻（约 350 毫秒）。
        let mut settled_at = None;
        for i in 1..=10u64 {
            z.tick(3_000_000_000 + i * 16_000_000);
            if z.done() {
                settled_at = Some(i);
                break;
            }
        }
        assert!(settled_at.is_some_and(|i| (5..=8).contains(&i)), "settles about 100ms after the catch-up tick: {settled_at:?}");
    }

    /// 收起那一段（2026-12-05 关闭动效）：从 1 单调降到 0、四百毫秒内走完；走完再拨时间不脏；
    /// 30Hz 慢拍同样收口；放大形与收起形各自的收口线对称。
    #[test]
    fn reversed_open_zoom_is_monotonic_and_settles_within_400ms() {
        let mut z = OpenZoom::reverse(1_000_000_000);
        assert!(z.is_closing());
        assert_eq!(z.progress(), 1.0);
        assert!(!z.done(), "at the app rect the close has only just begun");
        // 时间没往前走不脏。
        assert!(!z.tick(1_000_000_000));
        let mut t = 1_000_000_000u64;
        let mut prev = 1.0f32;
        let mut done_at = None;
        for _ in 0..40 {
            t += 16_000_000;
            let dirty = z.tick(t);
            let p = z.progress();
            assert!(p <= prev && p >= 0.0, "progress {p} after {prev}");
            // 落到图标位的那一拍还脏（画面得画出最后一格），之后才是干净的。
            assert_eq!(dirty, p > 0.0 || prev > 0.0, "dirty while moving, clean once landed");
            prev = p;
            if z.done() && done_at.is_none() {
                done_at = Some(t - 1_000_000_000);
            }
        }
        let done_at = done_at.expect("settles");
        assert!(done_at >= 240_000_000 && done_at <= 400_000_000, "settled at {done_at} ns");
        assert!(!z.tick(t + 16_000_000));
        assert!(!z.tick(t - 1), "a clock that steps back stays settled");
        assert_eq!((z.progress(), z.done()), (0.0, true));
        // 放大形不受影响：起点不算走完。
        let open = OpenZoom::new(0);
        assert!(!open.done() && !open.is_closing());
        assert!((OPEN_ZOOM_SETTLE + OPEN_ZOOM_SETTLE_CLOSE - 1.0).abs() < 1e-6);
        let mut slow = OpenZoom::reverse(0);
        let mut ts = 0u64;
        for _ in 0..20 {
            ts += 33_000_000;
            slow.tick(ts);
            assert!(slow.progress() >= 0.0 && slow.progress() <= 1.0);
        }
        assert!(slow.done(), "30Hz 慢拍 660ms 内应收口");
    }

    /// spawn 门槛与收口线齐平：动画先出完满屏占位帧再发 spawn，避免共享帧缓冲下剩余放大帧盖死应用首帧。
    #[test]
    fn open_zoom_spawn_thresholds_are_reached_in_order() {
        let mut z = OpenZoom::new(0);
        let (mut cold_at, mut warm_at) = (None, None);
        let mut t = 0u64;
        for _ in 0..40 {
            t += 16_000_000;
            z.tick(t);
            if cold_at.is_none() && z.progress() >= OPEN_ZOOM_SPAWN_COLD {
                cold_at = Some(t);
            }
            if warm_at.is_none() && z.progress() >= OPEN_ZOOM_SPAWN_WARM {
                warm_at = Some(t);
            }
        }
        let (cold_at, warm_at) = (cold_at.expect("cold"), warm_at.expect("warm"));
        assert!(cold_at >= 240_000_000 && cold_at <= 400_000_000, "cold at {cold_at} ns");
        assert!(warm_at >= cold_at && warm_at <= 400_000_000, "warm at {warm_at} ns");
        assert!(OPEN_ZOOM_SPAWN_COLD <= OPEN_ZOOM_SPAWN_WARM);
        assert!(OPEN_ZOOM_SPAWN_WARM <= OPEN_ZOOM_SETTLE && OPEN_ZOOM_SETTLE < 1.0);
        assert_eq!(OPEN_HOLD_CAP_NS, 4_000_000_000);
    }

    /// 放大几何：两端取起止矩形，中间逐轴在两者之间；圆整不越界。
    #[test]
    fn zoom_rect_interpolates_between_endpoints() {
        let from = (100, 200, 160, 160);
        let to = (0, 117, 1088, 1668);
        assert_eq!(zoom_rect(from, to, 0.0), from);
        assert_eq!(zoom_rect(from, to, 1.0), to);
        assert_eq!(zoom_rect(from, to, -1.0), from);
        assert_eq!(zoom_rect(from, to, 2.0), to);
        let mid = zoom_rect(from, to, 0.5);
        assert_eq!(mid, (50, 159, 624, 914));
        let q = zoom_rect(from, to, 0.25);
        assert!(q.0 > from.0.min(to.0) && q.0 < from.0.max(to.0));
        assert!(q.3 > from.3.min(to.3) && q.3 < from.3.max(to.3));
    }

    /// 冷启动图标与圆角：起止两端的值、中段放大到 1.25 倍、走完时缩到 0；圆角线性收到 0。
    #[test]
    fn zoom_icon_and_radius_curves() {
        assert_eq!(zoom_icon_px(160, 0.0), 160);
        assert_eq!(zoom_icon_px(160, 0.6), 200);
        assert_eq!(zoom_icon_px(160, 1.0), 0);
        assert_eq!(zoom_icon_px(160, -0.5), 160);
        assert_eq!(zoom_icon_px(160, 1.5), 0);
        assert!(zoom_icon_px(160, 0.3) > 160 && zoom_icon_px(160, 0.3) < 200);
        assert!(zoom_icon_px(160, 0.8) < 200 && zoom_icon_px(160, 0.8) > 0);
        assert_eq!(zoom_radius(36, 0.0), 36);
        assert_eq!(zoom_radius(36, 1.0), 0);
        assert_eq!(zoom_radius(36, -0.5), 36);
        assert_eq!(zoom_radius(36, 1.5), 0);
        assert_eq!(zoom_radius(36, 0.5), 18);
    }

    #[test]
    fn fit_card_keeps_content_band_cards_and_narrows_full_screen_cards() {
        // Legacy windows: the thumbnail has the content-band aspect, same as the pose.
        assert_eq!(fit_card(696, 1067, 1088, 1668), (696, 1067));
        assert_eq!(fit_card(362, 556, 1088, 1668), (362, 556));
        // Edge-to-edge windows: a full-screen thumbnail in a content-band pose keeps its own aspect.
        let (w, h) = fit_card(696, 1067, 1088, 1920);
        assert_eq!((w, h), (604, 1067));
        assert_eq!(fit_card(1088, 1668, 1088, 1920).0, 945);
        // A pose taller than the thumbnail is limited by width instead.
        assert_eq!(fit_card(362, 900, 1088, 1668), (362, 554));
        // Degenerate inputs never yield a zero size.
        assert_eq!(fit_card(0, 0, 0, 0), (1, 1));
    }

    #[test]
    fn layout_byte_roundtrip() {
        // 2026-12-04 对调：0（与键缺席）= 卡片堆叠（iOS，缺省），1 = 悬浮卡片。
        assert_eq!(CardLayout::from_byte(0), Some(CardLayout::Stacked));
        assert_eq!(CardLayout::from_byte(1), Some(CardLayout::Floating));
        assert_eq!(CardLayout::from_byte(2), None);
        assert_eq!(CardLayout::Stacked.to_byte(), 0);
        assert_eq!(CardLayout::Floating.to_byte(), 1);
    }

    // —— 离焦点越远：卡面越暗、自己的标题越淡——两段线性、两边对称、两卡位外饱和 ——
    #[test]
    fn dim_and_header_alpha_follow_distance_from_focus() {
        assert_eq!(dim_alpha(0.0), 0, "the focus card is not dimmed");
        assert_eq!(header_alpha(0.0), 255, "the focus card header is opaque");
        for s in [1.0, -1.0] {
            assert_eq!(dim_alpha(s), 64, "first layer: a quarter of black");
            assert_eq!(header_alpha(s), 140, "first layer header: about 0.55");
        }
        for d in [2.0, -2.0, 3.5, -7.25] {
            assert_eq!(dim_alpha(d), 94, "second layer and beyond: about 0.37, saturating");
            assert_eq!(header_alpha(d), 77, "second layer header and beyond: about 0.3, saturating");
        }
        // Two linear pieces: half a card position is halfway.
        assert_eq!(dim_alpha(0.5), 32);
        assert_eq!(header_alpha(0.5), 198);
        assert_eq!(dim_alpha(1.5), 79);
        assert_eq!(header_alpha(1.5), 109);
        // Monotone and symmetric along the whole range.
        let mut prev = (0u8, 255u8);
        for k in 0..=40 {
            let d = k as f32 / 10.0;
            let (dm, ha) = (dim_alpha(d), header_alpha(d));
            assert!(dm >= prev.0 && ha <= prev.1, "monotone at {d}");
            assert_eq!((dim_alpha(-d), header_alpha(-d)), (dm, ha), "symmetric at {d}");
            prev = (dm, ha);
        }
        // The iOS readings: brightness of the first layer 0.73 to 0.78, of the second 0.62 to 0.66.
        assert!((255 - 64) as f32 / 255.0 > 0.73 && (255 - 64) as f32 / 255.0 < 0.78);
        assert!((255 - 94) as f32 / 255.0 > 0.62 && (255 - 94) as f32 / 255.0 < 0.66);
    }

    #[test]
    fn horizontal_drag_during_dismiss_flight_does_not_brick_switcher() {
        let mut c = SwitcherCtrl::new(CardLayout::Floating);
        c.open(3, 0, false, 0);
        // Strong upward swipe starts dismiss flight for card 0.
        c.on_down(&PHONE_VP, 540, 900, 10_000_000);
        c.on_move(&PHONE_VP, 540, 500, 50_000_000);
        assert_eq!(c.on_up(&PHONE_VP, 540, 400, 70_000_000), None);
        let mut t = 86_000_000u64;
        c.tick(t);
        let (didx, dy0) = c.dismiss_state();
        assert_eq!(didx, Some(0), "card 0 must be in dismiss flight");
        assert!(dy0 < -100.0, "card 0 must be flying up: {dy0}");

        // While card 0 is still flying out, perform a horizontal drag.
        c.on_down(&PHONE_VP, 540, 900, t);
        t += 16_000_000;
        c.on_move(&PHONE_VP, 680, 900, t);
        let (didx_m, dy_m) = c.dismiss_state();
        assert_eq!(didx_m, Some(0), "horizontal move keeps dismiss_idx");
        assert!(dy_m < -100.0, "horizontal move must not reset flying dismiss_y: {dy_m}");
        t += 16_000_000;
        assert_eq!(c.on_up(&PHONE_VP, 680, 900, t), None);

        // Dismiss flight must still finish and emit Dismiss(0).
        let mut dismissed = None;
        for _ in 0..80 {
            t += 16_000_000;
            if let (_, Some(act)) = c.tick(t) {
                dismissed = Some(act);
                break;
            }
        }
        assert_eq!(dismissed, Some(SwitcherAction::Dismiss(0)), "in-flight dismiss must still fire");
        c.remove_card(0);

        // Settle scroll and confirm vertical dismiss & select_current are not bricked.
        for _ in 0..60 {
            t += 16_000_000;
            c.tick(t);
        }
        let target_idx = c.current().expect("remaining card");
        let (poses, n) = c.poses(&PHONE_VP);
        let p = card_of(&poses, n, target_idx);
        let cx = p.x + (p.w as i32) / 2;
        let cy = p.y + (p.h as i32) / 2;
        c.on_down(&PHONE_VP, cx, cy, t);
        c.on_move(&PHONE_VP, cx, cy - 450, t + 40_000_000);
        c.on_up(&PHONE_VP, cx, cy - 550, t + 60_000_000);
        t += 60_000_000;
        let mut second = None;
        for _ in 0..80 {
            t += 16_000_000;
            if let (_, Some(act)) = c.tick(t) {
                second = Some(act);
                break;
            }
        }
        assert_eq!(second, Some(SwitcherAction::Dismiss(target_idx)), "subsequent dismiss must still work");
        c.remove_card(target_idx);
        assert!(c.select_current(t).is_some(), "select_current must not be stuck behind zombie dismiss_firing");
    }

    #[test]
    fn instant_finish_keeps_drag_and_delivers_dismiss_before_select_once() {
        let mut c = SwitcherCtrl::new(CardLayout::Floating);
        c.open(3, 0, true, 1);
        assert_eq!(c.finish_motion(1), (true, None));
        assert!(c.is_settled());
        c.on_down(&PHONE_VP, 540, 900, 10_000_000);
        c.on_move(&PHONE_VP, 540, 500, 50_000_000);
        let held = c.dismiss_state();
        assert!(held.1 < 0.0);
        assert_eq!(c.finish_motion(51_000_000), (false, None));
        assert_eq!(c.dismiss_state(), held);
        assert!(c.is_dragging());
        c.on_up(&PHONE_VP, 540, 400, 70_000_000);
        let (poses, n) = c.poses(&PHONE_VP);
        let p1 = card_of(&poses, n, 1);
        let x = (p1.x + 20).max(5);
        let y = p1.y + p1.h as i32 / 2;
        c.on_down(&PHONE_VP, x, y, 80_000_000);
        c.on_up(&PHONE_VP, x, y, 90_000_000);
        assert_eq!(c.finish_motion(90_000_000), (true, Some(SwitcherAction::Dismiss(0))));
        c.remove_card(0);
        assert_eq!(c.finish_motion(90_000_000), (true, Some(SwitcherAction::Select(0))));
        assert_eq!(c.finish_motion(90_000_000), (false, None));
        assert!(!c.is_animating());
    }

    #[test]
    fn tap_card_during_dismiss_flight_completes_both_actions_in_order() {
        let mut c = SwitcherCtrl::new(CardLayout::Floating);
        c.open(3, 0, false, 0);
        // Start dismiss flight on card 0.
        c.on_down(&PHONE_VP, 540, 900, 10_000_000);
        c.on_move(&PHONE_VP, 540, 500, 50_000_000);
        c.on_up(&PHONE_VP, 540, 400, 70_000_000);
        let mut t = 86_000_000u64;
        c.tick(t);

        // Tap card 1 (peeking on the left of card 0) while card 0 is flying out.
        let (poses, n) = c.poses(&PHONE_VP);
        let p1 = card_of(&poses, n, 1);
        let tap_x = (p1.x + 20).max(5);
        let tap_y = p1.y + (p1.h as i32) / 2;
        assert_eq!(c.hit_card(&PHONE_VP, tap_x, tap_y), Some(1), "left peek hits card 1");
        c.on_down(&PHONE_VP, tap_x, tap_y, t);
        t += 10_000_000;
        assert_eq!(c.on_up(&PHONE_VP, tap_x, tap_y, t), None);

        // Drive ticks: Dismiss(0) fires first, host removes 0, then Select(0) (formerly card 1) fires.
        let mut got_dismiss = false;
        let mut got_select = None;
        for _ in 0..120 {
            t += 16_000_000;
            if let (_, Some(act)) = c.tick(t) {
                match act {
                    SwitcherAction::Dismiss(idx) => {
                        assert_eq!(idx, 0);
                        got_dismiss = true;
                        c.remove_card(idx);
                    }
                    SwitcherAction::Select(idx) => {
                        got_select = Some(idx);
                        break;
                    }
                    other => panic!("unexpected action {other:?}"),
                }
            }
        }
        assert!(got_dismiss, "dismiss(0) must fire");
        assert_eq!(got_select, Some(0), "card 1 shifts to 0 after removing 0 and must be selected");

        // Tapping the dying card itself while it is flying out must not start closing_to on it.
        c.open(2, 0, false, t);
        c.on_down(&PHONE_VP, 540, 900, t + 10_000_000);
        c.on_move(&PHONE_VP, 540, 500, t + 50_000_000);
        c.on_up(&PHONE_VP, 540, 400, t + 70_000_000);
        t += 86_000_000;
        c.tick(t);
        let (poses2, n2) = c.poses(&PHONE_VP);
        let p0 = card_of(&poses2, n2, 0);
        let dy_x = p0.x + (p0.w as i32) / 2;
        let dy_y = p0.y + (p0.h as i32) / 2;
        assert_eq!(c.hit_card(&PHONE_VP, dy_x, dy_y), Some(0));
        c.on_down(&PHONE_VP, dy_x, dy_y, t);
        t += 10_000_000;
        assert_eq!(c.on_up(&PHONE_VP, dy_x, dy_y, t), None);
        assert_eq!(c.closing_to, None, "tapping the dying card must not start closing_to");

        // Same-tick collision: both dismiss_firing and closing_to cross threshold on one big tick.
        c.open(2, 0, false, t);
        c.on_down(&PHONE_VP, 540, 900, t + 10_000_000);
        c.on_move(&PHONE_VP, 540, 500, t + 50_000_000);
        c.on_up(&PHONE_VP, 540, 400, t + 70_000_000);
        t += 70_000_000;
        // Manually bring both to completion on the next tick.
        c.closing_to = Some(1);
        c.open_target = 0.0;
        c.open_t = 0.01;
        c.dismiss_y = c.dismiss_target * 0.7;
        t += 16_000_000;
        let (_, act1) = c.tick(t);
        assert_eq!(act1, Some(SwitcherAction::Dismiss(0)), "same-tick collision emits Dismiss first");
        c.remove_card(0);
        t += 16_000_000;
        let (_, act2) = c.tick(t);
        assert_eq!(act2, Some(SwitcherAction::Select(0)), "shifted Select fires on the next tick");
    }

    #[test]
    fn remove_card_and_open_keep_hit_rects_and_bounds_consistent() {
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(3, 0, false, 0);
        let r0 = Some((100, 200, 300, 400));
        let r1 = Some((50, 210, 280, 380));
        let r2 = Some((20, 220, 260, 360));
        c.hit_rects[0] = r0;
        c.hit_rects[1] = r1;
        c.hit_rects[2] = r2;
        c.zoom_full = Some((0, 0, 1080, 1920));

        // Out-of-bounds remove_card must be a no-op.
        c.remove_card(9);
        assert_eq!(c.count, 3, "oob remove_card must not decrement count");
        assert_eq!(c.hit_rects[0], r0);

        // Removing card 0 shifts hit_rects[1..3] down and clears slot 2.
        c.closing_to = Some(0);
        c.open_target = 0.0;
        c.remove_card(0);
        assert_eq!(c.count, 2);
        assert_eq!(c.closing_to, None, "removing the closing card cancels closing_to");
        assert_eq!(c.open_target, 1.0, "cancelling closing_to restores open_target");
        assert_eq!(c.hit_rects[0], r1, "hit_rects[1] shifts into 0");
        assert_eq!(c.hit_rects[1], r2, "hit_rects[2] shifts into 1");
        assert_eq!(c.hit_rects[2], None, "vacated hit_rect cleared");

        // Re-opening resets stale hit_rects and zoom_full.
        c.open(2, 0, false, 100);
        assert!(c.hit_rects.iter().all(Option::is_none), "open clears stale hit_rects");
        assert_eq!(c.zoom_full, None, "open clears stale zoom_full");
    }

    /// on_cancel 与未达甩出阈且停在原位的竖直抬起必须清掉 dismiss_idx，否则 is_animating 返 false
    /// 后宿主不再 tick，dismiss_state 永久卡在 (Some(idx), 0.0) 致堆叠裁剪永久失效。
    #[test]
    fn cancel_and_zero_offset_vertical_release_clear_dismiss_idx() {
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(3, 0, false, 1_000_000);
        let (poses, n) = c.poses(&PHONE_VP);
        let p0 = card_of(&poses, n, 0);
        let cx = p0.x + (p0.w as i32) / 2;
        let cy = p0.y + (p0.h as i32) / 2;

        // Case A: touch card 0 then cancel immediately without moving.
        c.on_down(&PHONE_VP, cx, cy, 2_000_000);
        assert_eq!(c.dismiss_state().0, Some(0));
        c.on_cancel(3_000_000);
        assert!(!c.is_animating(), "zero-offset cancel needs no rebound animation");
        assert_eq!(c.dismiss_state(), (None, 0.0), "cancel at zero offset must clear dismiss_idx");

        // Case B: drag vertically past slop, return to down_y and stop, then release.
        c.on_down(&PHONE_VP, cx, cy, 10_000_000);
        c.on_move(&PHONE_VP, cx, cy - 80, 20_000_000);
        c.on_move(&PHONE_VP, cx, cy, 50_000_000);
        c.on_move(&PHONE_VP, cx, cy, 200_000_000); // zero velocity at origin
        c.on_move(&PHONE_VP, cx, cy, 350_000_000);
        c.on_move(&PHONE_VP, cx, cy, 500_000_000);
        c.on_move(&PHONE_VP, cx, cy, 650_000_000);
        c.on_move(&PHONE_VP, cx, cy, 800_000_000);
        c.on_move(&PHONE_VP, cx, cy, 950_000_000);
        c.on_up(&PHONE_VP, cx, cy, 1_000_000_000);
        assert!(!c.is_animating(), "vertical release resting at zero needs no rebound animation");
        assert_eq!(c.dismiss_state(), (None, 0.0), "zero-offset vertical release must clear dismiss_idx");
    }

    /// 横滑途中点中正在甩出的卡片后抬起：虽不触发 Select，但必须把被 on_down 冻在半途的
    /// scroll_target 吸附回整数卡位，不可永久卡在两张卡之间。
    #[test]
    fn tap_on_dying_card_snaps_intercepted_fractional_scroll() {
        let mut c = SwitcherCtrl::new(CardLayout::Floating);
        c.open(3, 0, false, 1_000_000);
        let mut t = 10_000_000u64;
        // Launch card 0 dismiss flight.
        c.on_down(&PHONE_VP, 540, 900, t);
        c.on_move(&PHONE_VP, 540, 500, t + 40_000_000);
        c.on_up(&PHONE_VP, 540, 400, t + 60_000_000);
        t += 60_000_000;
        assert!(c.dismiss_firing);

        // Put scroll at a fractional mid-flight position and tap the dying card 0.
        c.scroll = 0.4;
        c.scroll_target = 1.0;
        let (poses, n) = c.poses(&PHONE_VP);
        let p0 = card_of(&poses, n, 0);
        let tx = p0.x + (p0.w as i32) / 2;
        let ty = p0.y + (p0.h as i32) / 2;
        c.on_down(&PHONE_VP, tx, ty, t + 5_000_000);
        assert_eq!(c.on_up(&PHONE_VP, tx, ty, t + 10_000_000), None);
        assert_eq!(c.closing_to, None, "tapping dying card must not select it");
        assert_eq!(c.scroll_target, 0.0, "intercepted fractional scroll must snap to nearest card");
    }

    /// 拖拽途中外部调用 remove_card 必须中止在途拖态并将小数滚位吸附到整数卡位，
    /// 避免拖到 0 张卡后永久 is_dragging 或后续 on_move 拿未平移的 drag_start_scroll 跳卡。
    #[test]
    fn remove_card_during_drag_cancels_stale_drag_and_snaps_scroll() {
        let mut c = SwitcherCtrl::new(CardLayout::Stacked);
        c.open(3, 1, false, 1_000_000);
        let (poses, n) = c.poses(&PHONE_VP);
        let p1 = card_of(&poses, n, 1);
        let cx = p1.x + (p1.w as i32) / 2;
        let cy = p1.y + (p1.h as i32) / 2;

        // Start a horizontal drag to fractional scroll ~1.35.
        c.on_down(&PHONE_VP, cx, cy, 10_000_000);
        c.on_move(&PHONE_VP, cx + 240, cy, 30_000_000);
        assert!(c.is_dragging());
        let frac = c.scroll;
        assert!(frac > 1.1 && frac < 1.9, "expected fractional scroll, got {frac}");

        // External app exit removes card 0 while finger is still down.
        c.remove_card(0);
        assert!(!c.is_dragging(), "remove_card must cancel stale drag");
        assert_eq!(c.scroll_target, round_f32(c.scroll).clamp(0.0, 1.0), "scroll_target must snap to integer card");
        let after_rm = c.scroll;
        // Stale move from interrupted finger must be ignored.
        c.on_move(&PHONE_VP, cx + 260, cy, 50_000_000);
        assert_eq!(c.scroll, after_rm, "stale on_move must not jump scroll");

        // Removing the last card while dragging leaves dragging=false.
        let mut c2 = SwitcherCtrl::new(CardLayout::Stacked);
        c2.open(1, 0, false, 1_000_000);
        c2.on_down(&PHONE_VP, 540, 900, 10_000_000);
        assert!(c2.is_dragging());
        c2.remove_card(0);
        assert!(!c2.is_dragging(), "emptying cards during drag must clear dragging");
    }
}
