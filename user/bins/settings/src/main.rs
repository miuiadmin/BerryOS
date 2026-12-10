//! settings —— 波 4 首件真 GUI 应用（SETTINGS appstub 秒退壳的垂直切片
//! 替换；.agents/research/2026-11-15-波4应用翻新侦察.md §一/§二）。
//!
//! **使命**：证明 berry-ui 41 kind 组件面能被真实 app 消费——单页设置 UI
//! （标题 Text + Toggle×3 + Slider + Check + 值 Text），交互全走引擎内建
//! [`widget_react`]（`pump_input` 期 Toggle·Check 点击翻转 / Slider 拖动
//! 跟值——app 零手写命中几何），事件经 `take_events` 消费：亮度 Slider 的
//! on_change 驱动百分值 Text 换字（`set_text` → 纯 PAINT 帧出屉）。
//!
//! **暗色开关**（维八暗色刀——UI-02 裁决「settings 加暗色开关」）：第三
//! Toggle 行消费 pattern/theme 冻结名（[`Theme`]/[`Tokens::pick`]/
//! `Ui::set_theme_mode` 引擎单源）；切换 = `set_theme_mode` 即时生效
//! （FULL damage 全帧换肤：引擎组件色板随档换 + 本页 chrome——clear 底
//! 与文本 fg——经 [`chrome`] 双档换，纯 PAINT 帧零重排）；持久化 =
//! [`settings_io`]（SETTINGS.CFG 十键 canonical 单簇近原子覆写，含旧
//! SETTINGS.JSN dark 键自动迁移，launcher LAYOUT.JSN 先例同形；fs 礼物
//! 缺席装配退化为内存态开关——settings_io 头注诚实标注）。
//!
//! **组件密度与排版（2026-12-02 GUI 全面优化）**：组件密度按显示档位设进引擎
//! （`set_density(density_for(big_tier))`——大档 3、紧凑 1），组件尺寸一律经
//! `ui.geom()` 取、不手抄常量；留白与缝走 vp × 密度。大档（1080 宽）单行放不下的
//! 亮度行拆成「说明行 + 控件行」（时区两行已随语言与时间撤掉），推位改主轴弹性占位（[`flex`]）；紧凑档
//! 的建树路径与改前逐像素同（宿主侧对拍过，见 `build` 注）。
//!
//! **语言与时间（2026-12-03 桌面三件）**：时区不再是一根手拨的分钟偏移——选了地区，时区就是地区
//! 的默认时区（多时区地区在名下挑），状态栏的时刻按地区（或用户在「时间格式」里定下的那一项）
//! 写成十二或二十四小时制。主页多一行「语言与时间」，进三页：语言与时间（语言步进、地区、时区、
//! 时间格式步进）、地区字母索引、一个字母下的地区（分页）；多时区地区再进一页时区列表。文案经
//! `berry_locale::text`（简体中文 / 英文，表在 `user/berry-locale/messages.tsv`——汉字不进源码的
//! 字串字面量，那会红开机日志的字形门）。换值即按 `berry_prefs::canonical` 落盘并经
//! HOST_NOTIFY_LOCALE 报给启动器（[`host_send`]）——状态栏与桌面文案当场换，不必等重启。
//! 子页自带「<」返回钮：返回键一到 wmd 就武装兜底，应用只能退出，页与页之间走屏上的钮。
//!
//! **显示与界面样式（2026-12-05 显示适配与设计令牌底座第 4 步）**：设置文件多三个可选键——显示大小、
//! 字体大小、圆角——与深色模式一起构成全局界面样式。窗口管理器持有唯一一份（`OP_WM_STYLE`），启动器、
//! 显示服务与全体应用从它取；本应用是写入方：滑杆一动就推进窗口管理器（限速），它再广播给全体。主页与
//! 「语言与时间」「显示」两张页的行按量出来的高分页（`berry_ui::flow::Pager`）：字号比例或显示密度变了
//! 行就变高，这一页放不下的行去下一页，不手抄行高。
//!
//! **链形态** = berry-launcher 镜像（musl std + berry-libc shim + CRT0
//! 链接种子；gfxdemo/berry-launcher 先例）：
//!
//! - 服务连接：**wm 门控走 [`wm_present_h`]**（2026-11-21 换轨修正：本
//!   app 声明 fs 词 + [ui] 节 → gift 槽位 `[rootfs, fs, wm]`——wm 落
//!   extras[2]（berry-libc io.rs GIFT_H[4]）；旧 `wm_cli_h()` 的 [0] 位
//!   对 wants_fs 程序承载 rootfs VMO，取到的是 VMO 非通道端——spawn
//!   即「wm absent」park 假降级，真机从未真正开窗〔files/berry-term
//!   同款先例〕；0 = GUI 通道未授权 → 单行诊断 + 非零退出，**不秒退**
//!   ——launcher「wm absent」降级同形）→ WM_GETINFO
//!   几何 → present GETINFO 轻断言 → 帧缓冲 VMO 三连（create/commit/
//!   map @ FRAME_VA）。settings_io 走 `fs_h()`=GIFT_H[1]=fs 客户端
//!   不受换轨影响。
//! - 渲染循环：三态停帧（RUN/SETTLE/IDLE——引擎 `render_frame`/
//!   `next_wakeup` 驱动；damage 空集零 SUBMIT 零 RPC）+ SUBMIT →
//!   FRAME_CALLBACK → RELEASE 严格内联串行（在途 ≤1 结构性背压，
//!   launcher frameloop 同食谱）+ vote 票面变化才发。
//! - 输入：input_h() INPUT_POLL 批拉（≤3 事件/轮）→ 逐条 `push_pointer`
//!   → `pump_input_at(now)`（C′ 新鲜目标重采样 + 手势 referee +
//!   widget_react 同拍 + A′ 内建 pump→wake 时序）→ `take_events`。
//!   无 input 礼物（hi==0）= 静态页常驻（零输入零 RPC）。
//!
//! **波 4 已知缺口（侦察 §二「GUI 通道授权缺位」）**：svcmgr `app_launch`
//! 的 extra_gifts 现恰 fs 两枚——wm 客户端端/inputd 端对 app 无授权路径
//!（launcher 独享 extras [wm, fs, app_cli, input] 四件）。本程序为 wiring
//! 落地（波 4 设计首裁项）备好全链：礼物一到位，wm 门自然放行、input 面
//! 自然点亮；礼物缺席期 = 一行诊断 + 非零退出（窗口义务语义不折衷成
//! exit(0) 秒退）。
//!
//! **输出面**：manifest console=false → stdout 走 svcmgr 私有对（drain 归
//! `app_supervise`）；全部 println/eprintln 为诊断面，不构成串口标记。
//! 首帧呈现回执过链打一行 `settings: first frame`（console=true 调试装配
//! 时可见）。

use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos, Rect as GfxRect};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_locale::{self as locale, msg, region_index, HourSetting, Lang};
use berry_sdk::app_entry;
use berry_sdk::gui::session::{self, font_bytes, symbol_pack, text_arena, Gui, InputPoll, VoteHint, CHECK_PERIOD_NS, EXIT_FAIL, EXIT_WINDOW_GONE};
use berry_sdk::gui::session::{exit, now, HostLocaleNotify, Poll, HOST_LANG_EN, HOST_LANG_ZH_HANS, HOST_ZONE_DEFAULT, PHASE_CANCEL, PHASE_DOWN, PHASE_UP, Density, WmStyle};
use berry_sdk::gui::InputItem;
use berry_prefs as prefs;
use berry_ui::desc::{
    ButtonProps, ButtonStyle, CheckProps, ColProps, DividerProps, RectProps, RowProps, SliderProps, TextProps,
    TextStyle,
    ToggleProps,
};
use berry_ui::flow::Pager;
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{flex, stack};
use berry_ui::theme::{Theme, Tokens};
use berry_ui::{
    NodeId, ProportionalTextMetrics, Props, TextBuf, UiError, UiMain, ViewKind, ViewSpec,
    ROLE_BUTTON, ROLE_LIST_ITEM, ROLE_TEXT, ROLE_TOGGLE,
};

mod settings_io;


/// 默认 vsync 周期（60Hz；present GETINFO 无周期域——S2 食谱默认
/// 16_666_666 phase 0，launcher 同值）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（S1 判词：Idle 相撤定时器 → 10s 周期兜底醒——非燃
/// CPU 阻塞形；事件口与定时面双活）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// glyph scratch 容量（堆置——paint 对超容 run 截断尾字形，视觉面非
/// 正确性面；本页 ~40 字形富余）。
const SCRATCH_GLYPHS: usize = 256;

/// 页面 chrome 双档（[`Tokens::pick`] 消费——UI-02 维八「Tokens 接进
/// settings 消费」最小落点）：两档都直取 theme token（页面底 `bg_page`、
/// 主文本 `font_primary`、次文本 `font_secondary`）——浅色档是浅灰底深字，
/// 暗色档是近黑底浅字，与同一开关下引擎组件（分隔线、Toggle、Slider）
/// 的色板同档。返回 (清屏底, 主文本 fg, 次文本 fg)。
fn chrome(t: Theme) -> ((u8, u8, u8), Color, Color) {
    let k = Tokens::pick(t);
    ((k.bg_page.r, k.bg_page.g, k.bg_page.b), k.font_primary, k.font_secondary)
}

/// 按页底色亮度报状态栏与导航带墨色位（底色亮度的判法在 `ink_style_for`，位域映射单源在
/// `AppWin::bar_ink_bits`）。
fn ink_bits_for(t: Theme) -> u8 {
    session::bar_ink_bits(berry_ui::pattern::ink_style_for(Tokens::pick(t).bg_page))
}

// —— 组件几何：不再手抄 berry-ui 的 1 倍常量（原 TOGGLE_W=52 / SLIDER_W=200 /
//    CHECK_W=24 三枚镜像）——建树时经 `ui.geom()` 取乘过密度的值（Toggle 156×96、
//    Slider 600×132、Check 72、Button 高 144……密度 1 时与老常量逐值相同），见
//    `build`。

// —— 事件 ID 面（props on_change / on_tap 携载——take_events 消费锚）——
const EV_WIFI: u32 = 1;
const EV_BT: u32 = 2;
const EV_BRIGHT: u32 = 3;
const EV_SYNC: u32 = 4;
const EV_THEME: u32 = 5;
/// 「语言与时间」页的语言步进：上一个 / 下一个（Button 的 on_tap）。
const EV_LANG_PREV: u32 = 6;
const EV_LANG_NEXT: u32 = 7;
/// 「语言与时间」页的时间格式步进：上一个 / 下一个。
const EV_TF_PREV: u32 = 8;
const EV_TF_NEXT: u32 = 9;
/// 子页标题行里的返回钮。
const EV_BACK: u32 = 10;
/// 列表页的翻页钮：上一页 / 下一页。
const EV_PAGE_PREV: u32 = 11;
const EV_PAGE_NEXT: u32 = 12;
/// 主页「语言与时间」那一行行尾的钮。
const EV_OPEN_LANG_TIME: u32 = 13;
/// 「语言与时间」页的地区行、时区行行尾的钮。
const EV_OPEN_REGION: u32 = 14;
const EV_OPEN_ZONE: u32 = 15;
const EV_RECENTS_PREV: u32 = 16;
const EV_RECENTS_NEXT: u32 = 17;
/// 主页「显示」那一行行尾的钮（2026-12-05 显示适配与设计令牌底座第 4 步）。
const EV_OPEN_DISPLAY: u32 = 18;
/// 「显示」页的三根滑杆：显示大小、字体大小、圆角（Slider 的 on_change，值是千分比）。
const EV_DSCALE: u32 = 19;
const EV_FSCALE: u32 = 20;
const EV_RADIUS: u32 = 21;

/// 样式推进窗口管理器的限速步长：拖动滑杆时每一步至多推一次，余下的在期限到了补推。全体图形进程
/// 每收一次都要重排一遍，逐事件推会把前台让给别人的那段时间全花在重排上。
const STYLE_PUSH_STEP_NS: u64 = 120 * 1_000_000;

/// 滑杆按下之后多久没再动就当它已经抬起（抬起事件丢了时的兜底——本页在这之后才按新样式重排）。
const STYLE_DRAG_LINGER_NS: u64 = 1500 * 1_000_000;

/// 诊断 + 非零退出收口（launcher `fail` 同形——app 常驻不被 reap，退出码无
/// 消费者；崩溃监督归 svcmgr app_supervise 域，本进程不自救）。
fn fail(what: &str) -> ! {
    eprintln!("settings: {what}");
    // 非零退出（不 park）：svcmgr 收到非零码才打 `eco: app <ID> exit code`——失败在
    // 生产串口上可见，槽位随 reap 释放，已建的窗随 DETACH 对账销掉（契约 C4/C7）。
    exit(EXIT_FAIL)
}

/// Text 叶 spec + props 模板对（spec 入树、模板入 chrome 登记册——换档
/// 臂按模板换 fg 重建；超 `TEXT_INLINE`=64B loud Err——本页文案 ≤16B 域
/// 内）。
fn text_tp(text: &[u8], fg: Color, scale: FontSize) -> Result<(ViewSpec, TextProps), UiError> {
    let tp = TextProps {
        style: TextStyle { fg, bg: None, scale, px_size: 0 },
        text: TextBuf::new(text)?,
    };
    Ok((ViewSpec { kind: ViewKind::Text, key: 0, props: Props::Text(tp) }, tp))
}

/// 定宽/定高占位 Col（launcher 状态栏 spacer 同形）：本页用它做顶留白（两档）与
/// **紧凑档**的行内推位（逐像素不变）；大档的行内推位是主轴弹性占位 [`flex`]
/// （`build` 的 `row`）。
fn box_spec(w: u32, h: u32) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Col,
        key: 0,
        props: Props::Col(ColProps { gap: 0, w: Some(w), h: Some(h), cross: CrossAlign::Center }),
    }
}

/// chrome 文本登记（build 期逐文本入册——换档臂消费面）。
fn reg_chrome(p: &mut Vec<(NodeId, TextProps, u8)>, id: NodeId, tp: TextProps, fam: u8) {
    p.push((id, tp, fam));
}

/// 换一枚登记在册的 chrome 文本的字，并让登记册跟上。换档臂按登记册整份
/// `set_props` 重着色——册里若还是建树时的字，一切主题值就被改回旧值（2026-12-02
/// 上机实抓：拖过亮度、调过时区再切一次主题，页面上回到 80% 与 UTC，状态栏的
/// 时钟却是改过的值）。`what` 进失败诊断。
fn set_value_text(ui: &mut UiMain, texts: &mut [(NodeId, TextProps, u8)], node: NodeId, bytes: &[u8], what: &str) {
    if let Err(e) = ui.set_text(node, bytes) {
        fail(&format!("{what} set_text err={e:?}"));
    }
    for entry in texts.iter_mut() {
        if entry.0 == node {
            match TextBuf::new(bytes) {
                Ok(tb) => entry.1.text = tb,
                Err(e) => eprintln!("settings: {what} registry err={e:?}"),
            }
        }
    }
}

// —— 页面（2026-12-03 语言与时间：主页 + 三个子页；换页、换语言、换时间制都是整页重建）——

/// 现在在哪一页。主页与两张二级页的行会随字号比例、显示密度变高，放不下就分页：`page` 是第几页
/// （从 0 起；列表页的 `page` 同义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Where {
    Main { page: u8 },
    /// 语言与时间：语言步进、地区、时区（多时区地区才有这一行）、时间格式步进。
    LangTime { page: u8 },
    /// 显示：显示大小、字体大小、圆角三根滑杆。
    Display { page: u8 },
    /// 地区字母索引：这种语言下有地区的字母，一格一个。
    RegionIndex,
    /// 一个字母下的地区，第 `page` 页（从 0 起）。
    RegionList { letter: u8, page: u8 },
    /// 地区名下的时区，第 `page` 页。
    ZoneList { page: u8 },
}

impl Where {
    /// 这一张的第 `page` 页（列表页原样返回——它们有自己的翻页臂）。
    fn paged(self, page: u8) -> Where {
        match self {
            Where::Main { .. } => Where::Main { page },
            Where::LangTime { .. } => Where::LangTime { page },
            Where::Display { .. } => Where::Display { page },
            other => other,
        }
    }
}

/// 一页的排版预算（建树前按界面样式算一次——字号比例、显示密度变了重算，每一页重建都用它）。
#[derive(Clone, Copy)]
struct Sty {
    big: bool,
    vp_w: u32,
    vp_h: u32,
    content_w: u32,
    row_gap: u32,
    /// 两行一组的组内缝（说明行与它管的控件之间）——8vp。
    grp_gap: u32,
    pad_v: u32,
    label_size: FontSize,
    title_size: FontSize,
    value_size: FontSize,
    button_h: u32,
    /// 钮的最小宽（步进器的 `<` `>`）。
    button_min_w: u32,
    divider_h: u32,
    toggle_w: u32,
    slider_w: u32,
    check: u32,
    /// 标签列宽：主页各行与「语言与时间」页各行的标签，两种语言里最长的一条——换语言不挪控件。
    label_col_w: u32,
    /// 滑杆值列宽（`100%`）。
    value_col_w: u32,
    /// 「标签 | 值 | 滑杆」单行放不放得下：大档放不下，字号比例调大之后紧凑档也放不下——放不下就拆成
    /// 两行一组（说明行 + 滑块行）。按宽判，不按档位判。
    slider_two_line: bool,
    /// 列表行高（地区、时区）。
    list_row_h: u32,
    /// 列表行首的选中圆点直径。
    mark: u32,
    /// 字母索引的格子。
    cell_w: u32,
    cell_h: u32,
}

/// 进标签列宽的账的行标签键：主页各行（含「显示」）+ 「语言与时间」页各行。
const LABEL_KEYS: [&[u8]; 12] = [
    msg::SETTINGS_WIFI,
    msg::SETTINGS_BLUETOOTH,
    msg::SETTINGS_BRIGHTNESS,
    msg::SETTINGS_AUTO_SYNC,
    msg::SETTINGS_DARK_THEME,
    msg::SETTINGS_LANG_TIME,
    msg::SETTINGS_RECENTS,
    msg::SETTINGS_DISPLAY,
    msg::SETTINGS_LANGUAGE,
    msg::SETTINGS_REGION,
    msg::SETTINGS_TIME_ZONE,
    msg::SETTINGS_TIME_FORMAT,
];

/// 字母索引每行的格子数。
const INDEX_COLS: u32 = 6;

impl Sty {
    /// 档位由调用方按显示尺寸判（`AppWin::big_tier`——同 launcher desktop.rs：OH phone 1080×1920
    /// 走 big 档，800×600 调试档紧凑）；视口只是排版预算。排版预算按**现行的界面样式**量：调用前界面库
    /// 的密度、字号比例已经设好（`Ui::apply_style`），留白与缝一律 vp × 密度，组件尺寸一律经
    /// `ui.geom()` 取、不手抄常量。标签列宽经 `Ui::text_width_px` 实测（矢量引擎在位就是落笔的宽，
    /// 不在位退回点阵度量；字号比例调过就是乘过比例的宽），不按「字节数 × 字格宽」估。
    fn new(ui: &UiMain, big: bool) -> Sty {
        // 本页的根登记了铺到边、自己处理安全区：排版预算取整幅（`Ui::viewport` 是让开安全区之后的内容视口）。
        let (vp_w, vp_h) = ui.frame_size();
        let d = ui.density();
        let g = ui.geom();
        let label_size = if big { FontSize::S32x48 } else { FontSize::S16x32 };
        let pad_h = berry_ui::vp(32, d);
        let label_col_w = Lang::ALL
            .iter()
            .flat_map(|l| LABEL_KEYS.iter().map(move |k| (*l, *k)))
            .filter_map(|(l, k)| locale::text(l, k))
            .map(|t| ui.text_width_px(t, label_size))
            .max()
            .unwrap_or(0);
        let grp_gap = berry_ui::vp(8, d);
        let content_w = vp_w.saturating_sub(pad_h * 2);
        // 字母格：宽随内容宽六等分，高取 40vp 且不超过宽（不拉成竖条）；五排字母在大档约 720 像素。
        let cell_w = content_w.saturating_sub(grp_gap * (INDEX_COLS - 1)) / INDEX_COLS;
        let cell_h = berry_ui::vp(40, d).min(cell_w);
        let row_gap = berry_ui::vp(12, d);
        let value_size = if big { FontSize::S24x48 } else { FontSize::S8x16 };
        let value_col_w = ui.text_width_px(b"100%", value_size);
        // 「标签列 | 缝 | 推位 | 缝 | 值列 | 缝 | 滑杆」在内容宽里放不放得下（推位取零）。
        let slider_one_line = label_col_w
            .saturating_add(value_col_w)
            .saturating_add(g.slider_w)
            .saturating_add(row_gap * 3)
            <= content_w;
        Sty {
            big,
            vp_w,
            vp_h,
            content_w,
            row_gap,
            grp_gap,
            pad_v: berry_ui::vp(40, d),
            label_size,
            title_size: if big { FontSize::S32x48 } else { FontSize::S16x32 },
            value_size,
            button_h: g.button_h,
            button_min_w: g.button_min_w,
            divider_h: berry_ui::vp(1, d),
            toggle_w: g.toggle_w,
            slider_w: g.slider_w,
            check: g.check,
            label_col_w,
            value_col_w,
            slider_two_line: big || !slider_one_line,
            list_row_h: berry_ui::vp(44, d),
            mark: berry_ui::vp(20, d),
            cell_w,
            cell_h,
        }
    }

    /// 「标签 | 缝 | 值 | 缝 | 钮」单行放不放得下（标签取 `label_w`、值取 `value_w` 的实测宽，中间的占位取零）。
    /// 入口行与挑选行据此定一行还是两行一组：字号比例或显示密度调大之后，大档的行也会放不下。
    fn entry_one_line(&self, label_w: u32, value_w: u32) -> bool {
        label_w
            .saturating_add(value_w)
            .saturating_add(self.button_min_w)
            .saturating_add(self.row_gap.saturating_mul(2))
            <= self.content_w
    }

    /// 步进器两行一组时居中的「[< 值 >]」放不放得下内容宽（值列定宽 `col_w`，两枚钮取最小宽，缝是行缝）：
    /// 放不下（字号比例大、值文案长）就再拆——值独占一行，两枚钮一行。
    fn stepper_trio_fits(&self, col_w: u32) -> bool {
        col_w
            .saturating_add(self.button_min_w.saturating_mul(2))
            .saturating_add(self.row_gap.saturating_mul(2))
            <= self.content_w
    }

    /// 步进器（标签 | 缝 | [< 值 >]）单行放不放得下：放不下就同大档，拆成两行一组。
    fn stepper_two_line(&self, col_w: u32) -> bool {
        self.big
            || self
                .label_col_w
                .saturating_add(col_w)
                .saturating_add(self.button_min_w.saturating_mul(2))
                .saturating_add(self.row_gap.saturating_mul(2))
                .saturating_add(self.grp_gap.saturating_mul(2))
                > self.content_w
    }
}

/// 一页的运行期句柄。换页、换值都是整页重建，帧循环只拿这些锚比对事件源；不在这一页上的锚是 `None`。
struct Page {
    at: Where,
    /// 页根（根下那枚 Stack）——换页时整棵移走的就是它。
    root: NodeId,
    /// 不透明页底 Rect（换档臂随 chrome 换色）。
    page_bg: NodeId,
    /// 顶留白占位节点（安全区变更时就地改高 = `sty.pad_v + insets.top`）。
    top_pad: NodeId,
    /// chrome 文本（标题 + 各行标签 + 各个值）：(节点, TextProps 模板, 族位)——族位 0 = 主文本 fg 族、
    /// 1 = 次文本 fg 族；换档臂按族位 set_props 换 fg（纯 PAINT 帧零重排——props_geom_equal 着色变律）。
    texts: Vec<(NodeId, TextProps, u8)>,
    // —— 主页 ——
    /// 亮度百分值 Text（Slider on_change 驱动换字）。
    bright_value: Option<NodeId>,
    wifi_toggle: Option<NodeId>,
    bt_toggle: Option<NodeId>,
    bright_slider: Option<NodeId>,
    sync_check: Option<NodeId>,
    theme_toggle: Option<NodeId>,
    // —— 子页的钮（事件源比对锚）——
    back: Option<NodeId>,
    open_lang_time: Option<NodeId>,
    open_display: Option<NodeId>,
    recents_prev: Option<NodeId>,
    recents_next: Option<NodeId>,
    lang_prev: Option<NodeId>,
    lang_next: Option<NodeId>,
    open_region: Option<NodeId>,
    open_zone: Option<NodeId>,
    tf_prev: Option<NodeId>,
    tf_next: Option<NodeId>,
    page_prev: Option<NodeId>,
    page_next: Option<NodeId>,
    /// 末页的页号（从 0 起）：主页与两张二级页的行放不下时分页，样式变了之后要建的页可能已经不在。
    last_page: u8,
    // —— 显示页：三根滑杆与它们的值 Text（值是千分比，字样 `80%` 到 `200%`）——
    dscale_slider: Option<NodeId>,
    dscale_value: Option<NodeId>,
    fscale_slider: Option<NodeId>,
    fscale_value: Option<NodeId>,
    radius_slider: Option<NodeId>,
    radius_value: Option<NodeId>,
    /// 手点的行与格子（没有内建组件，帧循环自己对树命中）。
    taps: Vec<Tap>,
}

impl Page {
    /// 空页：只有骨架，锚全是 `None`——建树函数逐个填。
    fn shell(at: Where, root: NodeId, page_bg: NodeId, top_pad: NodeId) -> Page {
        Page {
            at,
            root,
            page_bg,
            top_pad,
            texts: Vec::new(),
            bright_value: None,
            wifi_toggle: None,
            bt_toggle: None,
            bright_slider: None,
            sync_check: None,
            theme_toggle: None,
            back: None,
            open_lang_time: None,
            open_display: None,
            recents_prev: None,
            recents_next: None,
            lang_prev: None,
            lang_next: None,
            open_region: None,
            open_zone: None,
            tf_prev: None,
            tf_next: None,
            page_prev: None,
            page_next: None,
            last_page: 0,
            dscale_slider: None,
            dscale_value: None,
            fscale_slider: None,
            fscale_value: None,
            radius_slider: None,
            radius_value: None,
            taps: Vec::new(),
        }
    }
}

/// 可点的一行 / 一格：点到它自己或它里头的件都算；`item` 是它在列表里的序号（字母索引页 = 字母的
/// 序号、地区列表页 = 显示序里的位置、时区列表页 = 地区名下的时区序号）。弹性占位不参与命中，点在
/// 它的余量上穿到它底下的节点，所以不必列入。
struct Tap {
    nodes: [NodeId; 4],
    item: usize,
}

impl Tap {
    fn new(nodes: &[NodeId], item: usize) -> Tap {
        let mut arr = [nodes[0]; 4];
        for (i, n) in nodes.iter().take(4).enumerate() {
            arr[i] = *n;
        }
        Tap { nodes: arr, item }
    }

    fn hits(&self, n: NodeId) -> bool {
        self.nodes.iter().any(|&k| k == n)
    }
}

/// 建一页：`at` 说建哪一页。Err = 容量/文本域违例 → 调用方 fail 收口。
fn build(ui: &mut UiMain, st: &prefs::State, at: Where, sty: &Sty) -> Result<Page, UiError> {
    match at {
        Where::Main { page } => build_main(ui, st, sty, page),
        Where::LangTime { page } => build_lang_time(ui, st, sty, page),
        Where::Display { page } => build_display(ui, st, sty, page),
        Where::RegionIndex => build_region_index(ui, st, sty),
        Where::RegionList { letter, page } => build_region_list(ui, st, sty, letter, page),
        Where::ZoneList { page } => build_zone_list(ui, st, sty, page),
    }
}

// —— 建树小件 ——

/// Text 叶入树并入 chrome 登记册（`fam` = 族位）。
fn add_text(
    ui: &mut UiMain,
    parent: NodeId,
    text: &[u8],
    fg: Color,
    size: FontSize,
    texts: &mut Vec<(NodeId, TextProps, u8)>,
    fam: u8,
) -> Result<NodeId, UiError> {
    let (spec, tp) = text_tp(text, fg, size)?;
    let id = ui.add(parent, spec)?;
    reg_chrome(texts, id, tp, fam);
    Ok(id)
}

/// 实心按钮（事件 id + a11y）。实心样式与文件页的 Up 按钮同款（描边样式的标签是次级灰，
/// 暗底上发虚）。
fn btn(ui: &mut UiMain, parent: NodeId, label: &[u8], ev: u32, a11y: &[u8]) -> Result<NodeId, UiError> {
    let b = ui.add(
        parent,
        ViewSpec {
            kind: ViewKind::Button,
            key: 0,
            props: Props::Button(ButtonProps { label: TextBuf::new(label)?, style: ButtonStyle::Filled, on_tap: ev }),
        },
    )?;
    ui.set_a11y(b, ROLE_BUTTON, a11y)?;
    Ok(b)
}

fn toggle(ui: &mut UiMain, parent: NodeId, checked: bool, ev: u32, a11y: &[u8]) -> Result<NodeId, UiError> {
    let t = ui.add(
        parent,
        ViewSpec {
            kind: ViewKind::Toggle,
            key: 0,
            props: Props::Toggle(ToggleProps { checked, on_change: ev }),
        },
    )?;
    ui.set_a11y(t, ROLE_TOGGLE, a11y)?;
    Ok(t)
}

/// 定宽列：定宽容器 + 内 Text——文本实测宽不进游标（值变宽不推后面的控件）。
fn col(ui: &mut UiMain, parent: NodeId, w: u32, cross: CrossAlign) -> Result<NodeId, UiError> {
    ui.add(
        parent,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps { gap: 0, w: Some(w), h: None, cross }),
        },
    )
}

/// 滑杆：语义值域 `min..=max`（千分比），当前值 `value`，事件号 `ev`，a11y 名 `a11y`。组件库的 Slider 把
/// `value` 当**位置**（千分比 0..=1000），语义值由消费面折算——这里与 [`slider_value`] 是那一对折算。
fn slider_at(
    ui: &mut UiMain,
    parent: NodeId,
    value: u32,
    min: u32,
    max: u32,
    ev: u32,
    a11y: &[u8],
) -> Result<NodeId, UiError> {
    let s = ui.add(
        parent,
        ViewSpec {
            kind: ViewKind::Slider,
            key: 0,
            props: Props::Slider(SliderProps { value: slider_pos(value, min, max), min, max, on_change: ev }),
        },
    )?;
    ui.set_a11y(s, ROLE_TOGGLE, a11y)?;
    Ok(s)
}

/// 一条 Row（宽 = 内容宽；`h` 给了就定高）。
fn line(ui: &mut UiMain, sty: &Sty, parent: NodeId, gap: u32, h: Option<u32>) -> Result<NodeId, UiError> {
    ui.add(
        parent,
        ViewSpec {
            kind: ViewKind::Row,
            key: 0,
            props: Props::Row(RowProps { gap, w: Some(sty.content_w), h, cross: CrossAlign::Center }),
        },
    )
}

/// 两行一组的组容器（大档亮度、地区、时区）：定宽 Col、组内缝 `grp_gap`、cross=Stretch。
fn grp(ui: &mut UiMain, sty: &Sty, parent: NodeId) -> Result<NodeId, UiError> {
    ui.add(
        parent,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps { gap: sty.grp_gap, w: Some(sty.content_w), h: None, cross: CrossAlign::Stretch }),
        },
    )
}

/// 居中行（大档滑块 / 步进组 / 翻页钮的载体）：首枚弹性占位先入——调用方装完中间的件后再补一枚
/// 等权占位，两枚平分余量，中间的件落在行中。
fn center_row(ui: &mut UiMain, sty: &Sty, parent: NodeId) -> Result<NodeId, UiError> {
    let r = line(ui, sty, parent, sty.row_gap, None)?;
    flex(ui, r, 1)?;
    Ok(r)
}

/// 单行装配（标签 + 推位——尾件由调用方追加）。
///
/// 推位两档两形：大档 = 弹性占位（[`flex`]，行 `w` 定为 content_w，余量全归它——尾件钉行尾、行内
/// 总宽恒 content_w，`tail_w`/`gaps` 不用）；紧凑档 = 定宽占位（标签列到尾件的全部余量，扣尽全部
/// 缝：`tail_w` = 尾件宽、`gaps` = 本行全部子间缝数）。紧凑档不换成弹性占位：这几行的排法自
/// 2026-12-02 起就是定稿（宿主侧逐像素对拍过），换占位会让尾件挪几像素。
/// 返回 (行, 标签节点, 标签 props 模板)——模板归 chrome 登记册。
fn row(
    ui: &mut UiMain,
    sty: &Sty,
    parent: NodeId,
    label: &[u8],
    tail_w: u32,
    gaps: u32,
    fg: Color,
) -> Result<(NodeId, NodeId, TextProps), UiError> {
    let r = line(ui, sty, parent, sty.row_gap, None)?;
    // 标签列（定宽容器 + 内 Text——文本实测宽不进游标）。
    let lc = col(ui, r, sty.label_col_w, CrossAlign::Start)?;
    let (lspec, ltp) = text_tp(label, fg, sty.label_size)?;
    let label_id = ui.add(lc, lspec)?;
    if sty.big {
        // 弹性占位（无视觉、不参与命中）：吃掉余量，后面的兄弟钉在行尾。
        flex(ui, r, 1)?;
    } else {
        // 推位（定宽——标签列到尾件的全部余量，扣尽全部缝）。
        let push = sty.content_w.saturating_sub(sty.label_col_w).saturating_sub(tail_w).saturating_sub(sty.row_gap * gaps);
        ui.add(r, box_spec(push, 1))?;
    }
    Ok((r, label_id, ltp))
}

/// 页骨架：根下的 Stack[不透明页底, 内容 Col] → 顶留白 → 内容列。页底 Rect w/h None 吃满页，页域
/// 任意 damage 恒有补底源——增量帧里空出来的区域重画成页底色，不留旧像素；帧循环的首帧恒整帧
/// 清底只作兜底。色 = 本页 chrome 的清屏底（两档都是 theme 的 `bg_page`，与整帧清屏同源）。
/// 返回 (页根, 页底, 内容列)。
fn page_begin(ui: &mut UiMain, sty: &Sty, dark: bool) -> Result<(NodeId, NodeId, NodeId, NodeId), UiError> {
    let (page_bg_color, _, _) = chrome(if dark { Theme::Dark } else { Theme::Light });
    let root = ui.root();
    let page_stack = stack(ui, root)?;
    // 本页自己处理安全区（顶留白加顶部安全区、列表行数扣掉顶底安全区）：根的子默认让开安全区，
    // 这里登记铺到边拿整幅，页底才铺得到状态栏与导航带背后。
    ui.set_bleed(page_stack, true)?;
    let page_bg = ui.add(
        page_stack,
        ViewSpec {
            kind: ViewKind::Rect,
            key: 0,
            props: Props::Rect(RectProps {
                bg: Color { r: page_bg_color.0, g: page_bg_color.1, b: page_bg_color.2 },
                w: None,
                h: None,
                radius: 0,
            }),
        },
    )?;
    let page_col = ui.add(
        page_stack,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps { gap: sty.row_gap, w: Some(sty.vp_w), h: Some(sty.vp_h), cross: CrossAlign::Center }),
        },
    )?;
    // 顶留白（Col 游标从顶起）：安全区的顶（状态栏高）加上本页自己的留白——标题
    // 落在状态栏之下，页底铺到屏幕最上沿。
    let top_pad = ui.add(page_col, box_spec(1, sty.pad_v.saturating_add(ui.insets().top)))?;
    // 内容列（cross=Stretch——Divider 借随父拉通吃 content_w）。
    let content = ui.add(
        page_col,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps { gap: sty.row_gap, w: Some(sty.content_w), h: None, cross: CrossAlign::Stretch }),
        },
    )?;
    Ok((page_stack, page_bg, top_pad, content))
}

/// 标题与它下面的分隔线。`back` = 子页：标题行 = [返回钮 `<`, 标题]（钮高定行高）。主页的标题
/// 左对齐（内容列 Stretch 不改 Text 内在宽，游标 x=0 起）。分隔线宽随父 = content_w，纯装饰不占
/// a11y 槽。返回 (返回钮, 分隔线)——主页没有返回钮。
///
/// 子页为什么要屏上的返回钮：返回键一到 wmd 就武装 500 毫秒兜底（应答后延到 2 秒，不解除），
/// 应用只能在「两秒内自己销窗」与「被兜底销窗」里选——没有「留在应用里退回上一页」这条路
/// （裁决 S1）。所以返回键 = 整件应用退出，页与页之间走这枚钮。
fn page_title(
    ui: &mut UiMain,
    sty: &Sty,
    content: NodeId,
    texts: &mut Vec<(NodeId, TextProps, u8)>,
    title: &[u8],
    tfg: Color,
    back: bool,
) -> Result<(Option<NodeId>, NodeId), UiError> {
    // 标题按内容宽截到放得下（子页再扣返回钮与缝）：字号比例大、文案长的语言下，整行的字会顶出屏右沿。
    let mut tbuf = [0u8; 64];
    let title_room = if back { sty.content_w.saturating_sub(sty.button_min_w).saturating_sub(sty.grp_gap) } else { sty.content_w };
    let tn = fit_text(ui, title, sty.title_size, title_room, &mut tbuf);
    let title = &tbuf[..tn];
    let back_btn = if back {
        let r = line(ui, sty, content, sty.grp_gap, None)?;
        let b = btn(ui, r, b"<", EV_BACK, b"back")?;
        let t = add_text(ui, r, title, tfg, sty.title_size, texts, 0)?;
        ui.set_a11y(t, ROLE_TEXT, title)?;
        Some(b)
    } else {
        let t = add_text(ui, content, title, tfg, sty.title_size, texts, 0)?;
        ui.set_a11y(t, ROLE_TEXT, b"settings")?;
        None
    };
    // 分隔线厚：给的是 vp 像素，引擎按密度乘（lib.rs「Divider 厚度同律」）——两档都给 1：紧凑
    // 1 像素、大档 3 像素。返回它：行区从它的底边量起（[`rows_begin`]）。
    let divider = ui.add(
        content,
        ViewSpec {
            kind: ViewKind::Divider,
            key: 0,
            props: Props::Divider(DividerProps { thickness: 1, inset_start: 0, inset_end: 0 }),
        },
    )?;
    Ok((back_btn, divider))
}

// —— 逐行装页（主页、语言与时间页、显示页）——

/// 行区的装页游标：行区从分隔线之下起（量出来的——分隔线的底边加一行缝），到页底留白止（屏高扣底部
/// 安全区、再扣半个页顶留白）。两个端点都换成相对内容列的量——`Pager` 的可用高从行区顶起算，页底那头
/// 取的是屏上的坐标，要减去内容列自己的顶。`page` 是要建第几页；翻页行的高由 [`pager_height`] 量出来。
fn rows_begin(
    ui: &mut UiMain,
    sty: &Sty,
    content: NodeId,
    divider: NodeId,
    page: u8,
    vfg: Color,
) -> Result<Pager, UiError> {
    let pager_h = pager_height(ui, sty, vfg)?;
    ui.layout();
    let c = ui.bounds(content)?;
    let d = ui.bounds(divider)?;
    let top = (d.y + d.h - c.y).max(0) as u32 + sty.row_gap;
    let bottom = sty.vp_h.saturating_sub(ui.insets().bottom).saturating_sub(sty.pad_v / 2);
    let avail = bottom.saturating_sub(c.y.max(0) as u32).saturating_sub(top);
    Ok(Pager::new(usize::from(page), avail, pager_h))
}

/// 量一行的高：`build` 往根下的一条居中行里装件，布局一次取这一行的高，随即整行摘掉。字随字号比例长、
/// 组件随密度长，拿按钮的高去估一行的高，比例一大就估少——翻页行、带返回钮的标题行的高都这样量。
/// 样件里的字不进 chrome 登记册，行的件随容器一起摘掉。样件行不直接挂根下：根是定高容器，直接挂在它
/// 下面的行会被拉成整幅高（`berry-ui` 的 `a_row_under_the_root_stretches_to_the_frame` 钉着这一条），所以
/// 先挂一枚 1×1 的定尺寸容器，行放进容器里，容器里的件照自然尺寸量。
fn measure_row(ui: &mut UiMain, build: impl FnOnce(&mut UiMain, NodeId) -> Result<(), UiError>) -> Result<u32, UiError> {
    let root = ui.root();
    let holder = ui.add(
        root,
        ViewSpec { kind: ViewKind::Col, key: 0, props: Props::Col(ColProps { gap: 0, w: Some(1), h: Some(1), cross: CrossAlign::Start }) },
    )?;
    let r = ui.add(
        holder,
        ViewSpec { kind: ViewKind::Row, key: 0, props: Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Center }) },
    )?;
    build(ui, r)?;
    ui.layout();
    let h = ui.bounds(r)?.h.max(0) as u32;
    ui.remove(holder)?;
    Ok(h)
}

/// 翻页行的高，量出来的：按钮与「本页/末页」那行字取大。逐行装页与列表分页共用这一个数。
fn pager_height(ui: &mut UiMain, sty: &Sty, vfg: Color) -> Result<u32, UiError> {
    let h = measure_row(ui, |ui, r| {
        let mut scratch: Vec<(NodeId, TextProps, u8)> = Vec::new();
        add_text(ui, r, b"0/0", vfg, sty.value_size, &mut scratch, 1)?;
        Ok(())
    })?;
    Ok(h.max(sty.button_h))
}

/// 带返回钮的标题行的高，量出来的：返回钮与标题那行字取大。
fn title_height(ui: &mut UiMain, sty: &Sty, title: &[u8], tfg: Color) -> Result<u32, UiError> {
    let h = measure_row(ui, |ui, r| {
        btn(ui, r, b"<", 0, b"x")?;
        let mut scratch: Vec<(NodeId, TextProps, u8)> = Vec::new();
        add_text(ui, r, title, tfg, sty.title_size, &mut scratch, 0)?;
        Ok(())
    })?;
    Ok(h.max(sty.button_h))
}

/// 翻页行：不在第一页出「<」，后面还有页出「>」，中间是「本页/末页」。
#[allow(clippy::too_many_arguments)]
fn pager_row(
    ui: &mut UiMain,
    sty: &Sty,
    content: NodeId,
    texts: &mut Vec<(NodeId, TextProps, u8)>,
    page: u8,
    last_page: u8,
    vfg: Color,
) -> Result<(Option<NodeId>, Option<NodeId>), UiError> {
    let r = center_row(ui, sty, content)?;
    let prev = if page > 0 { Some(btn(ui, r, b"<", EV_PAGE_PREV, b"previous page")?) } else { None };
    let label = format!("{}/{}", page + 1, last_page + 1);
    add_text(ui, r, label.as_bytes(), vfg, sty.value_size, texts, 1)?;
    let next = if page < last_page { Some(btn(ui, r, b">", EV_PAGE_NEXT, b"next page")?) } else { None };
    flex(ui, r, 1)?;
    Ok((prev, next))
}

/// 分页页的收尾：记下末页；要建的页号落在末页之后（样式变了之后行变少了）就按末页重建；不在第一页、
/// 或后面还有页，就出翻页行。
#[allow(clippy::too_many_arguments)]
fn paged_end(
    ui: &mut UiMain,
    st: &prefs::State,
    sty: &Sty,
    mut p: Page,
    mut texts: Vec<(NodeId, TextProps, u8)>,
    content: NodeId,
    rows: &Pager,
    vfg: Color,
    rebuild: fn(&mut UiMain, &prefs::State, &Sty, u8) -> Result<Page, UiError>,
) -> Result<Page, UiError> {
    p.last_page = rows.last_page() as u8;
    let page = match p.at {
        Where::Main { page } | Where::LangTime { page } | Where::Display { page } => page,
        _ => 0,
    };
    if page > p.last_page {
        ui.remove(p.root)?;
        return rebuild(ui, st, sty, p.last_page);
    }
    if page > 0 || page < p.last_page {
        let (prev, next) = pager_row(ui, sty, content, &mut texts, page, p.last_page, vfg)?;
        p.page_prev = prev;
        p.page_next = next;
    }
    p.texts = texts;
    Ok(p)
}

/// 入口行（语言与时间、显示）：标签列 | 弹性占位 | 当前值 | 钮「>」；单行放不下（[`Sty::entry_one_line`]——
/// 字号比例或显示密度调大之后）就同挑选行的两行一组：上行标签靠左、钮靠右，下行是当前值。返回那枚钮；
/// 行没留在本页得 `None`。
#[allow(clippy::too_many_arguments)]
fn entry_row(
    ui: &mut UiMain,
    sty: &Sty,
    content: NodeId,
    texts: &mut Vec<(NodeId, TextProps, u8)>,
    label: &[u8],
    value: &[u8],
    ev: u32,
    tfg: Color,
    vfg: Color,
    a11y: &[u8],
    rows: &mut Pager,
    last: bool,
) -> Result<Option<NodeId>, UiError> {
    let mut local: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let mut vbuf = [0u8; 64];
    let vn = fit_text(ui, value, sty.value_size, sty.content_w, &mut vbuf);
    let value: &[u8] = &vbuf[..vn];
    let one_line = sty.entry_one_line(sty.label_col_w, ui.text_width_px(value, sty.value_size));
    let second = if one_line { None } else { Some(grp(ui, sty, content)?) };
    let parent = second.unwrap_or(content);
    let r = line(ui, sty, parent, sty.row_gap, None)?;
    let (lspec, ltp) = text_tp(label, tfg, sty.label_size)?;
    let id = if one_line {
        let lc = col(ui, r, sty.label_col_w, CrossAlign::Start)?;
        ui.add(lc, lspec)?
    } else {
        ui.add(r, lspec)?
    };
    local.push((id, ltp, 0));
    flex(ui, r, 1)?;
    let b = match second {
        Some(g) => {
            let b = btn(ui, r, b">", ev, a11y)?;
            add_text(ui, g, value, vfg, sty.value_size, &mut local, 1)?;
            b
        }
        None => {
            add_text(ui, r, value, vfg, sty.value_size, &mut local, 1)?;
            btn(ui, r, b">", ev, a11y)?
        }
    };
    if rows.place(ui, second.unwrap_or(r), sty.row_gap, last)? {
        texts.extend(local);
        Ok(Some(b))
    } else {
        Ok(None)
    }
}

/// 滑杆行的三个锚：行（装页单元）、值 Text、滑杆。
struct SliderRow {
    #[allow(dead_code)]
    unit: NodeId,
    value: NodeId,
    slider: NodeId,
}

/// 滑杆行：标签 + 推位 + 值 Text + Slider（值是千分比，字样 `80%` 到 `200%`）。单行放得下是一行
/// （标签列 | 推位 | 值列 | 滑杆），放不下是两行一组（上行「标签靠左、值靠右」，下行滑块居中）——
/// 哪一种由 [`Sty::slider_two_line`] 定。值文本入定宽列，数字变宽不推滑杆。行没留在本页得 `None`。
#[allow(clippy::too_many_arguments)]
fn slider_row(
    ui: &mut UiMain,
    sty: &Sty,
    content: NodeId,
    texts: &mut Vec<(NodeId, TextProps, u8)>,
    label: &[u8],
    value: u32,
    min: u32,
    max: u32,
    ev: u32,
    tfg: Color,
    vfg: Color,
    a11y: (&[u8], &[u8]),
    rows: &mut Pager,
    last: bool,
) -> Result<Option<SliderRow>, UiError> {
    let mut local: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let g = if sty.slider_two_line { Some(grp(ui, sty, content)?) } else { None };
    let bp = g.unwrap_or(content);
    let (r, id, tp) = row(ui, sty, bp, label, sty.value_col_w.saturating_add(sty.slider_w), 3, tfg)?;
    let vc = col(ui, r, sty.value_col_w, CrossAlign::Start)?;
    let bytes = pct_bytes(value);
    let v = add_text(ui, vc, &bytes[..pct_len(value)], vfg, sty.value_size, &mut local, 1)?;
    ui.set_a11y(v, ROLE_TEXT, a11y.0)?;
    let s = match g {
        Some(g) => {
            let sr = center_row(ui, sty, g)?;
            let s = slider_at(ui, sr, value, min, max, ev, a11y.1)?;
            flex(ui, sr, 1)?;
            s
        }
        None => slider_at(ui, r, value, min, max, ev, a11y.1)?,
    };
    let unit = g.unwrap_or(r);
    if rows.place(ui, unit, sty.row_gap, last)? {
        local.push((id, tp, 0));
        texts.extend(local);
        Ok(Some(SliderRow { unit, value: v, slider: s }))
    } else {
        Ok(None)
    }
}

// —— 主页 ——

/// 建主页：标题 + 分隔线 + 开关 / 滑块行 + 「语言与时间」「多任务卡片」「显示」三行。
/// 每行 = Row[定宽标签列, 推位, 组件]（尾件靠右——组件 x 恒定，值文本换宽不抖动）。
///
/// 行按量出来的高逐行装页（[`Pager`]）：字号比例、显示密度变了行就变高，这一页放不下的行去下一页、
/// 页尾出翻页钮，不手抄行高。亮度行在「标签 | 值 | 滑杆」单行放得下时是一行（紧凑档），放不下拆成
/// 两行一组（大档，或字号调大之后的紧凑档）。
/// 时区两行（按小时、按一刻钟的两个步进器）2026-12-03 撤掉：时区由地区定出，归「语言与时间」。
fn build_main(ui: &mut UiMain, st: &prefs::State, sty: &Sty, page: u8) -> Result<Page, UiError> {
    let mut texts: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let (_, tfg, vfg) = chrome(settings_io::theme_of(st));
    let tx = |key: &[u8]| locale::text(st.lang, key).unwrap_or(&[]);
    let (root, page_bg, top_pad, content) = page_begin(ui, sty, st.dark)?;
    let mut p = Page::shell(Where::Main { page }, root, page_bg, top_pad);
    let (_, divider) = page_title(ui, sty, content, &mut texts, tx(msg::SETTINGS_TITLE), tfg, false)?;
    let mut rows = rows_begin(ui, sty, content, divider, page, vfg)?;

    // — Wi-Fi 开关（checked 初值 on——点击翻转走引擎 widget_react）—
    let (r, id, tp) = row(ui, sty, content, tx(msg::SETTINGS_WIFI), sty.toggle_w, 2, tfg)?;
    let t = toggle(ui, r, st.wifi, EV_WIFI, b"wifi toggle")?;
    if rows.place(ui, r, sty.row_gap, false)? {
        reg_chrome(&mut texts, id, tp, 0);
        p.wifi_toggle = Some(t);
    }

    // — Bluetooth 开关（几何同 Wi-Fi 行）—
    let (r, id, tp) = row(ui, sty, content, tx(msg::SETTINGS_BLUETOOTH), sty.toggle_w, 2, tfg)?;
    let t = toggle(ui, r, st.bt, EV_BT, b"bluetooth toggle")?;
    if rows.place(ui, r, sty.row_gap, false)? {
        reg_chrome(&mut texts, id, tp, 0);
        p.bt_toggle = Some(t);
    }

    // — 亮度（标签 + 推位 + 值 Text + Slider：拖动跟值 → on_change → 帧循环 set_text 百分值）。
    //   亮度初值文本随装载值（st.bright 换算百分数——非默认档不显示 80%）。
    let a = slider_row(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_BRIGHTNESS), st.bright, 0, prefs::BRIGHT_MAX, EV_BRIGHT, tfg, vfg,
        (b"brightness percent", b"brightness slider"), &mut rows, false,
    )?;
    if let Some(a) = a {
        p.bright_value = Some(a.value);
        p.bright_slider = Some(a.slider);
    }

    // — 自动同步复选框 —
    let (r, id, tp) = row(ui, sty, content, tx(msg::SETTINGS_AUTO_SYNC), sty.check, 2, tfg)?;
    let c = ui.add(
        r,
        ViewSpec {
            kind: ViewKind::Check,
            key: 0,
            props: Props::Check(CheckProps { checked: st.sync, on_change: EV_SYNC }),
        },
    )?;
    if rows.place(ui, r, sty.row_gap, false)? {
        ui.set_a11y(c, ROLE_TOGGLE, b"auto-sync check")?;
        reg_chrome(&mut texts, id, tp, 0);
        p.sync_check = Some(c);
    }

    // — 暗色开关：切换 = 经窗口管理器改全局界面样式的主题档（全体图形进程当场换），本地同拍换，
    //   并落盘；checked 初值 = 启动档同源；几何同 Wi-Fi 行。
    let (r, id, tp) = row(ui, sty, content, tx(msg::SETTINGS_DARK_THEME), sty.toggle_w, 2, tfg)?;
    let t = toggle(ui, r, st.dark, EV_THEME, b"dark theme toggle")?;
    if rows.place(ui, r, sty.row_gap, false)? {
        reg_chrome(&mut texts, id, tp, 0);
        p.theme_toggle = Some(t);
    }

    // — 语言与时间（入口行）：标签列 | 弹性占位 | 当前语言的自称 | 钮「>」。
    let dscale = pct_bytes(u32::from(st.dscale) * 10);
    p.open_lang_time = entry_row(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_LANG_TIME), st.lang.self_name(), EV_OPEN_LANG_TIME, tfg, vfg,
        b"language and time", &mut rows, false,
    )?;

    // — 多任务卡片排布步进：悬浮卡片 / 卡片堆叠。值列按六个字样里最宽的定宽。—
    let rec_col = [0u8, 1u8]
        .iter()
        .flat_map(|v| Lang::ALL.iter().map(move |l| (*v, *l)))
        .map(|(v, l)| ui.text_width_px(recents_text(v, l), sty.value_size))
        .max()
        .unwrap_or(0);
    let (rprev, rnext) = stepper(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_RECENTS), recents_text(st.recents, st.lang), rec_col,
        EV_RECENTS_PREV, EV_RECENTS_NEXT, tfg, vfg,
        (b"recent apps style", b"previous recents style", b"next recents style"), &mut rows, false,
    )?;
    p.recents_prev = rprev;
    p.recents_next = rnext;

    // — 显示（入口行）：显示大小、字体大小、圆角三根滑杆在那一页；这一行行尾的值是显示大小。—
    p.open_display = entry_row(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_DISPLAY), &dscale[..pct_len(u32::from(st.dscale) * 10)],
        EV_OPEN_DISPLAY, tfg, vfg, b"display", &mut rows, true,
    )?;

    paged_end(ui, st, sty, p, texts, content, &rows, vfg, build_main)
}

// —— 语言与时间页 ——

/// 建「语言与时间」页：返回钮 + 标题，四行——语言步进、地区、时区（多时区地区才有）、时间格式步进。
/// 换值（步进一下、从列表页挑一个回来）都是整页重建，所以建树读的是 `st` 的现值，帧循环不留
/// 换字锚以外的状态。行按量出来的高逐行装页（同主页）。
fn build_lang_time(ui: &mut UiMain, st: &prefs::State, sty: &Sty, page: u8) -> Result<Page, UiError> {
    let mut texts: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let (_, tfg, vfg) = chrome(settings_io::theme_of(st));
    let tx = |key: &[u8]| locale::text(st.lang, key).unwrap_or(&[]);
    let (root, page_bg, top_pad, content) = page_begin(ui, sty, st.dark)?;
    let mut p = Page::shell(Where::LangTime { page }, root, page_bg, top_pad);
    let (back, divider) = page_title(ui, sty, content, &mut texts, tx(msg::SETTINGS_LANG_TIME), tfg, true)?;
    p.back = back;
    let mut rows = rows_begin(ui, sty, content, divider, page, vfg)?;
    let zone_row = st.region.zone_count() > 1;

    // — 语言步进：值列按两种语言的自称里最宽的定宽（字变短不挪钮）。
    let lang_col = Lang::ALL.iter().map(|l| ui.text_width_px(l.self_name(), sty.value_size)).max().unwrap_or(0);
    let (prev, next) = stepper(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_LANGUAGE), st.lang.self_name(), lang_col, EV_LANG_PREV, EV_LANG_NEXT,
        tfg, vfg, (b"language", b"previous language", b"next language"), &mut rows, false,
    )?;
    p.lang_prev = prev;
    p.lang_next = next;

    // — 地区 —
    p.open_region = pick_row(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_REGION), st.region.name(st.lang), EV_OPEN_REGION, tfg, vfg,
        b"choose region", &mut rows, !zone_row,
    )?;

    // — 时区：地区名下只有一个时区就没有什么可挑的，这一行不出。 —
    if zone_row {
        let mut zbuf = [0u8; 64];
        let zname = zone_name(st.zone(), &mut zbuf);
        p.open_zone = pick_row(
            ui, sty, content, &mut texts, tx(msg::SETTINGS_TIME_ZONE), zname, EV_OPEN_ZONE, tfg, vfg, b"choose time zone",
            &mut rows, false,
        )?;
    }

    // — 时间格式步进：自动 / 十二小时制 / 二十四小时制，值列按六个字样里最宽的定宽。 —
    const SETTINGS3: [HourSetting; 3] = [HourSetting::Auto, HourSetting::H12, HourSetting::H23];
    let tf_col = SETTINGS3
        .iter()
        .flat_map(|h| Lang::ALL.iter().map(move |l| (*h, *l)))
        .map(|(h, l)| ui.text_width_px(time_format_text(h, l), sty.value_size))
        .max()
        .unwrap_or(0);
    let (prev, next) = stepper(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_TIME_FORMAT), time_format_text(st.hour, st.lang), tf_col, EV_TF_PREV,
        EV_TF_NEXT, tfg, vfg, (b"time format", b"previous time format", b"next time format"), &mut rows, true,
    )?;
    p.tf_prev = prev;
    p.tf_next = next;

    paged_end(ui, st, sty, p, texts, content, &rows, vfg, build_lang_time)
}

// —— 显示页 ——

/// 建「显示」页：返回钮 + 标题，三行滑杆——显示大小、字体大小、圆角。值取自 `st` 的三个键（千分比 =
/// 百分数 × 10）。拖动时帧循环只换值的字并推进窗口管理器；本页自己等抬起之后再按新样式重排——
/// 滑杆的尺寸随密度变，边拖边重排会让手指底下的轨道跟着动。
fn build_display(ui: &mut UiMain, st: &prefs::State, sty: &Sty, page: u8) -> Result<Page, UiError> {
    let mut texts: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let (_, tfg, vfg) = chrome(settings_io::theme_of(st));
    let tx = |key: &[u8]| locale::text(st.lang, key).unwrap_or(&[]);
    let (root, page_bg, top_pad, content) = page_begin(ui, sty, st.dark)?;
    let mut p = Page::shell(Where::Display { page }, root, page_bg, top_pad);
    let (back, divider) = page_title(ui, sty, content, &mut texts, tx(msg::SETTINGS_DISPLAY), tfg, true)?;
    p.back = back;
    let mut rows = rows_begin(ui, sty, content, divider, page, vfg)?;
    let (dmin, dmax) = (u32::from(prefs::DSCALE_MIN) * 10, u32::from(prefs::DSCALE_MAX) * 10);
    let (fmin, fmax) = (u32::from(prefs::FSCALE_MIN) * 10, u32::from(prefs::FSCALE_MAX) * 10);
    let (rmin, rmax) = (u32::from(prefs::RADIUS_MIN) * 10, u32::from(prefs::RADIUS_MAX) * 10);

    let a = slider_row(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_DISPLAY_SCALE), u32::from(st.dscale) * 10, dmin, dmax, EV_DSCALE, tfg,
        vfg, (b"display size percent", b"display size slider"), &mut rows, false,
    )?;
    if let Some(a) = a {
        p.dscale_slider = Some(a.slider);
        p.dscale_value = Some(a.value);
    }
    let a = slider_row(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_FONT_SCALE), u32::from(st.fscale) * 10, fmin, fmax, EV_FSCALE, tfg, vfg,
        (b"font size percent", b"font size slider"), &mut rows, false,
    )?;
    if let Some(a) = a {
        p.fscale_slider = Some(a.slider);
        p.fscale_value = Some(a.value);
    }
    let a = slider_row(
        ui, sty, content, &mut texts, tx(msg::SETTINGS_CORNER_RADIUS), u32::from(st.radius) * 10, rmin, rmax, EV_RADIUS, tfg,
        vfg, (b"corner radius percent", b"corner radius slider"), &mut rows, true,
    )?;
    if let Some(a) = a {
        p.radius_slider = Some(a.slider);
        p.radius_value = Some(a.value);
    }

    paged_end(ui, st, sty, p, texts, content, &rows, vfg, build_display)
}

/// 步进行：两行一组（上行标签、下行居中 [< 值 >]，888 宽下无论中英文标签多长都不挤）；或单行
/// （标签 | 缝 | 弹性占位 | 缝 | [< 值 >]）——哪一种由 [`Sty::stepper_two_line`] 按宽定：大档两行，
/// 紧凑档放得下才一行。两行的「[< 值 >]」还放不下内容宽时（[`Sty::stepper_trio_fits`]）成三行：标签、
/// 值独占一行居中、两枚钮一行居中——不截字、不缩钮。返回 (上一个钮, 下一个钮)；行没留在本页两个都是 `None`。
#[allow(clippy::too_many_arguments)]
fn stepper(
    ui: &mut UiMain,
    sty: &Sty,
    content: NodeId,
    texts: &mut Vec<(NodeId, TextProps, u8)>,
    label: &[u8],
    value: &[u8],
    col_w: u32,
    ev_prev: u32,
    ev_next: u32,
    tfg: Color,
    vfg: Color,
    a11y: (&[u8], &[u8], &[u8]),
    rows: &mut Pager,
    last: bool,
) -> Result<(Option<NodeId>, Option<NodeId>), UiError> {
    let mut local: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let two_line = sty.stepper_two_line(col_w);
    let three_line = two_line && !sty.stepper_trio_fits(col_w);
    let (unit, center) = if three_line {
        let g = grp(ui, sty, content)?;
        add_text(ui, g, label, tfg, sty.label_size, &mut local, 0)?;
        let vr = center_row(ui, sty, g)?;
        let mut vbuf = [0u8; 64];
        let vn = fit_text(ui, value, sty.value_size, sty.content_w, &mut vbuf);
        let v = add_text(ui, vr, &vbuf[..vn], vfg, sty.value_size, &mut local, 1)?;
        ui.set_a11y(v, ROLE_TEXT, a11y.0)?;
        flex(ui, vr, 1)?;
        let br = center_row(ui, sty, g)?;
        (g, br)
    } else if two_line {
        let g = grp(ui, sty, content)?;
        add_text(ui, g, label, tfg, sty.label_size, &mut local, 0)?;
        let sr = center_row(ui, sty, g)?;
        (g, sr)
    } else {
        let r = line(ui, sty, content, sty.row_gap, None)?;
        let (lspec, ltp) = text_tp(label, tfg, sty.label_size)?;
        let id = ui.add(r, lspec)?;
        local.push((id, ltp, 0));
        flex(ui, r, 1)?;
        let trio = ui.add(
            r,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps { gap: sty.grp_gap, w: None, h: None, cross: CrossAlign::Center }),
            },
        )?;
        (r, trio)
    };
    let prev = btn(ui, center, b"<", ev_prev, a11y.1)?;
    if !three_line {
        let vc = col(ui, center, col_w, CrossAlign::Center)?;
        let v = add_text(ui, vc, value, vfg, sty.value_size, &mut local, 1)?;
        ui.set_a11y(v, ROLE_TEXT, a11y.0)?;
    }
    let next = btn(ui, center, b">", ev_next, a11y.2)?;
    if two_line {
        flex(ui, center, 1)?;
    }
    if rows.place(ui, unit, sty.row_gap, last)? {
        texts.extend(local);
        Ok((Some(prev), Some(next)))
    } else {
        Ok((None, None))
    }
}

/// 挑选行（地区、时区）：点行尾的钮「>」进列表页。两行一组（上行 标签靠左、钮靠右；下行是值
/// ——地区名可以很长，`South Georgia & South Sandwich Islands` 单行放不下）或单行（标签 | 占位 | 值 | 钮）：
/// 大档一律两行；紧凑档按宽定——标签、值与钮放得下一行才一行（[`Sty::entry_one_line`]）。值按内容宽截到
/// 放得下。返回那枚钮；行没留在本页得 `None`。
#[allow(clippy::too_many_arguments)]
fn pick_row(
    ui: &mut UiMain,
    sty: &Sty,
    content: NodeId,
    texts: &mut Vec<(NodeId, TextProps, u8)>,
    label: &[u8],
    value: &[u8],
    ev: u32,
    tfg: Color,
    vfg: Color,
    a11y_btn: &[u8],
    rows: &mut Pager,
    last: bool,
) -> Result<Option<NodeId>, UiError> {
    let mut local: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let mut vbuf = [0u8; 64];
    let vn = fit_text(ui, value, sty.value_size, sty.content_w, &mut vbuf);
    let value: &[u8] = &vbuf[..vn];
    let one_line = !sty.big
        && sty.entry_one_line(ui.text_width_px(label, sty.label_size), ui.text_width_px(value, sty.value_size));
    let second = if one_line { None } else { Some(grp(ui, sty, content)?) };
    let parent = second.unwrap_or(content);
    let r = line(ui, sty, parent, sty.row_gap, None)?;
    let (lspec, ltp) = text_tp(label, tfg, sty.label_size)?;
    let id = ui.add(r, lspec)?;
    local.push((id, ltp, 0));
    flex(ui, r, 1)?;
    let b = match second {
        Some(g) => {
            let b = btn(ui, r, b">", ev, a11y_btn)?;
            add_text(ui, g, value, vfg, sty.value_size, &mut local, 1)?;
            b
        }
        None => {
            add_text(ui, r, value, vfg, sty.value_size, &mut local, 1)?;
            btn(ui, r, b">", ev, a11y_btn)?
        }
    };
    if rows.place(ui, second.unwrap_or(r), sty.row_gap, last)? {
        texts.extend(local);
        Ok(Some(b))
    } else {
        Ok(None)
    }
}

// —— 地区字母索引页 ——

/// 建地区字母索引：返回钮 + 标题「地区」+ 字母格（每行六格）。格 = 叠层[圆角底板, 字母居中]。
/// 英文按英文名的首字母、简体中文按中文名拼音的首字母；没有地区的字母不出格。
fn build_region_index(ui: &mut UiMain, st: &prefs::State, sty: &Sty) -> Result<Page, UiError> {
    let mut texts: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let mode = settings_io::theme_of(st);
    let (_, tfg, _) = chrome(mode);
    let bg_comp = Tokens::pick(mode).bg_comp;
    let radius = berry_ui::vp(12, ui.density()) as u16;
    let (root, page_bg, top_pad, content) = page_begin(ui, sty, st.dark)?;
    let mut p = Page::shell(Where::RegionIndex, root, page_bg, top_pad);
    p.back = page_title(ui, sty, content, &mut texts, locale::text(st.lang, msg::SETTINGS_REGION).unwrap_or(&[]), tfg, true)?.0;
    let ix = region_index(st.lang);
    let n = ix.letter_count();
    let mut i = 0usize;
    while i < n {
        let r = line(ui, sty, content, sty.grp_gap, Some(sty.cell_h))?;
        let mut c = 0usize;
        while c < INDEX_COLS as usize && i < n {
            if let Some((letter, _, _)) = ix.letter(i) {
                let cell = stack(ui, r)?;
                let bg = ui.add(
                    cell,
                    ViewSpec {
                        kind: ViewKind::Rect,
                        key: 0,
                        props: Props::Rect(RectProps { bg: bg_comp, w: Some(sty.cell_w), h: Some(sty.cell_h), radius }),
                    },
                )?;
                // 字母居中：行定成格子的大小，前后各一枚等权弹性占位，横向就落在正中；纵向靠 cross。
                let inner = ui.add(
                    cell,
                    ViewSpec {
                        kind: ViewKind::Row,
                        key: 0,
                        props: Props::Row(RowProps { gap: 0, w: Some(sty.cell_w), h: Some(sty.cell_h), cross: CrossAlign::Center }),
                    },
                )?;
                flex(ui, inner, 1)?;
                let t = add_text(ui, inner, &[letter], tfg, sty.title_size, &mut texts, 0)?;
                flex(ui, inner, 1)?;
                ui.set_a11y(cell, ROLE_BUTTON, &[letter])?;
                p.taps.push(Tap::new(&[cell, bg, inner, t], i));
            }
            i += 1;
            c += 1;
        }
    }
    p.texts = texts;
    Ok(p)
}

// —— 列表页（一个字母下的地区 / 地区名下的时区）——

/// 建一个字母下的地区页。`first` 起的 `per` 行来自 [`region_index`] 的显示序；选中圆点跟着
/// 当前地区，它在别的页上就哪一行都不亮。
fn build_region_list(ui: &mut UiMain, st: &prefs::State, sty: &Sty, letter: u8, page: u8) -> Result<Page, UiError> {
    let ix = region_index(st.lang);
    let (start, count) = ix.letter_of(letter).unwrap_or((0, 0));
    let (_, tfg, vfg) = chrome(settings_io::theme_of(st));
    let (per, pages) = pagination(ui, sty, &[letter], tfg, vfg, count);
    let page = (page as usize).min(pages - 1);
    let first = start + page * per;
    let names: Vec<Vec<u8>> = ix.slice(first, per).map(|r| r.name(st.lang).to_vec()).collect();
    let codes: Vec<&[u8]> = ix.slice(first, per).map(|r| r.code()).collect();
    let sel = ix.slice(0, ix.len()).position(|r| r == st.region);
    let at = Where::RegionList { letter, page: page as u8 };
    list_page(ui, sty, st, at, &[letter], &names, &codes, sel, first, page, pages)
}

/// 建地区名下的时区页。行 = 时区的显示名（IANA 名的最后一段），选中圆点跟着当前的时区覆盖；
/// 没有覆盖（取默认）时哪一行都不亮——进这一页就是来挑的。
fn build_zone_list(ui: &mut UiMain, st: &prefs::State, sty: &Sty, page: u8) -> Result<Page, UiError> {
    let n = st.region.zone_count();
    let (_, tfg, vfg) = chrome(settings_io::theme_of(st));
    let (per, pages) = pagination(ui, sty, st.region.name(st.lang), tfg, vfg, n);
    let page = (page as usize).min(pages - 1);
    let first = page * per;
    let mut names: Vec<Vec<u8>> = Vec::new();
    let mut codes: Vec<&[u8]> = Vec::new();
    for i in first..(first + per).min(n) {
        if let Some(z) = st.region.zone(i) {
            let mut buf = [0u8; 64];
            names.push(locale::zone_display(z, &mut buf).map(|k| buf[..k].to_vec()).unwrap_or_default());
            codes.push(z);
        }
    }
    let sel = st.region.zones().position(|x| x == st.zone());
    let at = Where::ZoneList { page: page as u8 };
    let title = locale::text(st.lang, msg::SETTINGS_TIME_ZONE).unwrap_or(&[]);
    list_page(ui, sty, st, at, title, &names, &codes, sel, first, page, pages)
}

/// 列表页：返回钮 + 标题 + 若干行 + 要翻页时的翻页行（居中：[<] `2/5` [>]）。`names` / `codes` 是
/// 本页各行的字与 a11y 标签，`sel` = 选中的行在整张列表里的序号，`first` = 本页第一行在整张
/// 列表里的序号。
#[allow(clippy::too_many_arguments)]
fn list_page(
    ui: &mut UiMain,
    sty: &Sty,
    st: &prefs::State,
    at: Where,
    title: &[u8],
    names: &[Vec<u8>],
    codes: &[&[u8]],
    sel: Option<usize>,
    first: usize,
    page: usize,
    pages: usize,
) -> Result<Page, UiError> {
    let mut texts: Vec<(NodeId, TextProps, u8)> = Vec::new();
    let mode = settings_io::theme_of(st);
    let (_, tfg, vfg) = chrome(mode);
    let (brand, divider) = (Tokens::pick(mode).brand, Tokens::pick(mode).divider);
    let (root, page_bg, top_pad, content) = page_begin(ui, sty, st.dark)?;
    let mut p = Page::shell(at, root, page_bg, top_pad);
    p.back = page_title(ui, sty, content, &mut texts, title, tfg, true)?.0;
    for (i, name) in names.iter().enumerate() {
        let (row, mark, label) = list_row(ui, sty, content, &mut texts, name, sel == Some(first + i), tfg, brand, divider)?;
        ui.set_a11y(label, ROLE_LIST_ITEM, codes[i])?;
        p.taps.push(Tap::new(&[row, mark, label], first + i));
    }
    if pages > 1 {
        let r = center_row(ui, sty, content)?;
        p.page_prev = Some(btn(ui, r, b"<", EV_PAGE_PREV, b"previous page")?);
        let label = format!("{}/{}", page + 1, pages);
        add_text(ui, r, label.as_bytes(), vfg, sty.value_size, &mut texts, 1)?;
        p.page_next = Some(btn(ui, r, b">", EV_PAGE_NEXT, b"next page")?);
        flex(ui, r, 1)?;
    }
    p.texts = texts;
    Ok(p)
}

/// 列表行（定高）：行首的选中圆点（选中 = 品牌色实心圆，未选中 = 分隔线色的暗圆）+ 名称。
/// 返回 (行, 圆点, 名称)——三个都进命中集合：点在行里的空处也算点到这一行。
#[allow(clippy::too_many_arguments)]
fn list_row(
    ui: &mut UiMain,
    sty: &Sty,
    parent: NodeId,
    texts: &mut Vec<(NodeId, TextProps, u8)>,
    name: &[u8],
    selected: bool,
    fg: Color,
    on: Color,
    off: Color,
) -> Result<(NodeId, NodeId, NodeId), UiError> {
    let r = line(ui, sty, parent, sty.grp_gap, Some(sty.list_row_h))?;
    let mark = ui.add(
        r,
        ViewSpec {
            kind: ViewKind::Rect,
            key: 0,
            props: Props::Rect(RectProps {
                bg: if selected { on } else { off },
                w: Some(sty.mark),
                h: Some(sty.mark),
                radius: (sty.mark / 2) as u16,
            }),
        },
    )?;
    let mut fit_buf = [0u8; 64];
    let max_w = sty.content_w.saturating_sub(sty.mark).saturating_sub(sty.grp_gap);
    let n = fit_text(ui, name, sty.label_size, max_w, &mut fit_buf);
    let label = add_text(ui, r, &fit_buf[..n], fg, sty.label_size, texts, 0)?;
    Ok((r, mark, label))
}

/// 按像素预算把一段 UTF-8 截到放得下 `max_w`（超了才截、尾补 `...`，只在字符边界上退）。
fn fit_text(ui: &UiMain, s: &[u8], scale: FontSize, max_w: u32, out: &mut [u8; 64]) -> usize {
    if ui.text_width_px(s, scale) <= max_w && s.len() <= out.len() {
        out[..s.len()].copy_from_slice(s);
        return s.len();
    }
    let ell = b"...";
    let budget = max_w.saturating_sub(ui.text_width_px(ell, scale));
    let mut end = s.len().min(out.len().saturating_sub(ell.len()));
    while end > 0 {
        while end > 0 && end < s.len() && (s[end] & 0xC0) == 0x80 {
            end -= 1;
        }
        if end == 0 {
            break;
        }
        if ui.text_width_px(&s[..end], scale) <= budget {
            out[..end].copy_from_slice(&s[..end]);
            out[end..end + ell.len()].copy_from_slice(ell);
            return end + ell.len();
        }
        end -= 1;
    }
    out[..ell.len()].copy_from_slice(ell);
    ell.len()
}

/// 列表分页：(每页行数, 页数)。一页放得下就不出翻页行、行数随内容；放不下才扣掉翻页行的高度再算。
/// 标题行与翻页行的高是量出来的（[`title_height`]、[`pager_height`]）——页还没建，先各量一行样件。
fn pagination(ui: &mut UiMain, sty: &Sty, title: &[u8], tfg: Color, vfg: Color, n: usize) -> (usize, usize) {
    let title_h = title_height(ui, sty, title, tfg).unwrap_or(sty.button_h);
    let pager_h = pager_height(ui, sty, vfg).unwrap_or(sty.button_h);
    let ins = ui.insets();
    if n <= list_rows_fit(sty, ins, false, title_h, pager_h) {
        return (n.max(1), 1);
    }
    let per = list_rows_fit(sty, ins, true, title_h, pager_h);
    (per, (n + per - 1) / per)
}

/// 视口里放得下几行列表：扣掉安全区顶底、页顶底留白、标题行、分隔线与它们的缝；要翻页时再扣翻页行。
fn list_rows_fit(sty: &Sty, ins: berry_ui::Insets, pager: bool, title_h: u32, pager_h: u32) -> usize {
    let mut used = ins.top + ins.bottom + sty.pad_v + sty.pad_v / 2 + title_h + sty.divider_h + sty.row_gap * 2;
    if pager {
        used += pager_h + sty.row_gap;
    }
    let step = (sty.list_row_h + sty.row_gap).max(1);
    ((sty.vp_h.saturating_sub(used) + sty.row_gap) / step).max(1) as usize
}

/// 时区的显示名（`Shanghai`、`New York`）；装不下（最长的 IANA 名末段十几个字节，装得下）得空串。
fn zone_name<'a>(zone: &[u8], out: &'a mut [u8; 64]) -> &'a [u8] {
    locale::zone_display(zone, out).map(|n| &out[..n]).unwrap_or(&[])
}

/// 多任务排布那一项的字样：卡片堆叠（0，缺省）/ 悬浮卡片（1）。
fn recents_text(style: u8, lang: Lang) -> &'static [u8] {
    // 2026-12-04 起两个值对调：0（缺省）= 卡片堆叠（iOS），1 = 悬浮卡片——与 `CardLayout::from_byte` 同序。
    let key = if style == 0 { msg::SETTINGS_RECENTS_STACKED } else { msg::SETTINGS_RECENTS_FLOATING };
    locale::text(lang, key).unwrap_or(&[])
}

fn time_format_text(setting: HourSetting, lang: Lang) -> &'static [u8] {
    let key = match setting {
        HourSetting::Auto => msg::SETTINGS_TIME_FORMAT_AUTO,
        HourSetting::H12 => msg::SETTINGS_TIME_FORMAT_12,
        HourSetting::H23 => msg::SETTINGS_TIME_FORMAT_24,
    };
    locale::text(lang, key).unwrap_or(&[])
}

/// 环形步进：在 `opts` 里找当前的，取下一个（`up`）或上一个；到头绕回。
fn step_cycle<T: PartialEq + Copy>(cur: T, opts: &[T], up: bool) -> T {
    let n = opts.len();
    if n == 0 {
        return cur;
    }
    let i = opts.iter().position(|o| *o == cur).unwrap_or(0);
    opts[(i + if up { 1 } else { n - 1 }) % n]
}

/// 千分比 → 百分值字节串（4 字节缓冲，`100%`、`200%` 都是 4 字节；超过 999% 按 999%）。
fn pct_bytes(v: u32) -> [u8; 4] {
    let pct = (v / 10).min(999);
    let mut out = [0u8; 4];
    if pct >= 100 {
        out[0] = b'0' + (pct / 100) as u8;
        out[1] = b'0' + (pct / 10 % 10) as u8;
        out[2] = b'0' + (pct % 10) as u8;
        out[3] = b'%';
    } else if pct >= 10 {
        out[0] = b'0' + (pct / 10) as u8;
        out[1] = b'0' + (pct % 10) as u8;
        out[2] = b'%';
    } else {
        out[0] = b'0' + pct as u8;
        out[1] = b'%';
    }
    out
}

/// 百分值有效长（`pct_bytes` 的伴随面——set_text 按有效长切片）。
fn pct_len(v: u32) -> usize {
    let pct = (v / 10).min(999);
    if pct >= 100 {
        4
    } else if pct >= 10 {
        3
    } else {
        2
    }
}

/// 退一级去哪（屏上的返回钮与系统返回键同一条路，2026-12-05）：列表页回它的上一页；分页的页末页回上一页、
/// 首页回主页；主页的第 0 页是根，得 `None`（屏上没有返回钮、系统返回键整件退出）。
fn back_target(at: Where) -> Option<Where> {
    match at {
        Where::RegionIndex => Some(Where::LangTime { page: 0 }),
        Where::RegionList { .. } => Some(Where::RegionIndex),
        Where::ZoneList { .. } => Some(Where::LangTime { page: 0 }),
        Where::Main { page } => (page > 0).then(|| Where::Main { page: page - 1 }),
        Where::LangTime { page } | Where::Display { page } => {
            Some(if page > 0 { at.paged(page - 1) } else { Where::Main { page: 0 } })
        }
    }
}

/// 语义值 → 滑杆位置（千分比 0..=1000）：`(value − min) × 1000 / (max − min)`，夹进值域。
fn slider_pos(value: u32, min: u32, max: u32) -> u32 {
    let span = max.saturating_sub(min).max(1);
    (u64::from(value.saturating_sub(min).min(span)) * 1000 / u64::from(span)) as u32
}

/// 滑杆位置（千分比 0..=1000）→ 语义值（千分比）：`min + pos × (max − min) / 1000`，再归到 5% 一步。
fn slider_value(pos: u32, min: u32, max: u32) -> u32 {
    let span = max.saturating_sub(min);
    let v = min + ((u64::from(pos.min(1000)) * u64::from(span) + 500) / 1000) as u32;
    step5(v, (min / 10) as u8, (max / 10) as u8)
}

/// 显示页三根滑杆的圆钮落回 5% 步进位（只改圆角时本页不重建，松手后由帧循环调一次）。
fn snap_sliders(ui: &mut UiMain, page: &Page, st: &prefs::State) {
    let (dmin, dmax) = (u32::from(prefs::DSCALE_MIN) * 10, u32::from(prefs::DSCALE_MAX) * 10);
    let (fmin, fmax) = (u32::from(prefs::FSCALE_MIN) * 10, u32::from(prefs::FSCALE_MAX) * 10);
    let (rmin, rmax) = (u32::from(prefs::RADIUS_MIN) * 10, u32::from(prefs::RADIUS_MAX) * 10);
    for (node, value, min, max, ev) in [
        (page.dscale_slider, u32::from(st.dscale) * 10, dmin, dmax, EV_DSCALE),
        (page.fscale_slider, u32::from(st.fscale) * 10, fmin, fmax, EV_FSCALE),
        (page.radius_slider, u32::from(st.radius) * 10, rmin, rmax, EV_RADIUS),
    ] {
        if let Some(node) = node {
            let _ = ui.set_props(node, Props::Slider(SliderProps { value: slider_pos(value, min, max), min, max, on_change: ev }));
        }
    }
}

/// 滑杆的千分比值归到 5% 一步、夹回值域（百分数 `min_pct..=max_pct`）：返回千分比。
fn step5(value: u32, min_pct: u8, max_pct: u8) -> u32 {
    (((value + 25) / 50) * 50).clamp(u32::from(min_pct) * 10, u32::from(max_pct) * 10)
}

app_entry!("bin/settings", app);

/// 入口：`app_entry!` 已埋 crt0 锚点、锁跳板并校验 `argv[0]`；开窗到帧缓冲的 GUI 运行时
/// 由 `berry_sdk::gui::session` 收编（十维 S6），本函数只剩页面装配。
fn app(_ctx: &berry_sdk::AppContext) -> std::process::ExitCode {
    // 先以墨色 0 建窗，读到主题模式后再经 set_bar_style / set_style 补发（设置应用自己定样式）。
    let mut gui = match Gui::open_edge_to_edge(0) {
        Ok(g) => g,
        Err(e) => fail(e.as_str()),
    };
    eprintln!(
        "settings: wm v={} {}x{} input={}",
        gui.wm_version(),
        gui.disp().0,
        gui.disp().1,
        gui.input_alive() as u8
    );
    {
        let (ex, ey, ew, eh) = gui.eff();
        eprintln!("settings: window wid={} eff={}x{}+{}+{}", gui.wid(), ew, eh, ex, ey);
    }

    // —— UI arena 堆置（launcher R5 仪器定谳：`UiMain::new` 构造中间体
    //    LTO 后仍部分落栈 ~29KB——8 页栈穿保护页先例；Box::leak = 常驻
    //    面无回收语义，leak 即分配）。比例文本供件同 launcher（HD 档
    //    内在测量走真实 advance；三档点阵下与等宽逐值恒等）。
    // 视口 = 窗的有效矩形（裁决 S4：应用在有效矩形里排版与命中，指针坐标是窗内坐标）。
    let (vw, vh) = gui.viewport();
    let big = display_big(&gui);
    let ui: &'static mut UiMain =
        Box::leak(Box::new(UiMain::new(vw, vh)));
    static TEXT_METRICS: ProportionalTextMetrics = ProportionalTextMetrics;
    ui.set_text_metrics(&TEXT_METRICS);
    // 系统字库在位（拉起方映射进本进程的私有字库）就装矢量文字引擎——量与画都
    // 走真字形；不在位照点阵。
    if let Some(bytes) = font_bytes() {
        // 板缓存给零：文字走字形存储那一路（见帧循环前的 `text_arena`），整段并图的缓存
        // 用不上。
        // 装上装不上都出一行：生产形下应用的标准错误没有落点，但这一行带 `vector font` 标记，
        // 服务管理器当场转给串口（svcmgr 的 `apptail::STEADY_DIAG_MARKERS`）——生产形的门据此
        // 断言每个图形应用都装上了字库，而不只是没人出事。
        if berry_ui::vector::install(ui, bytes, 0) {
            eprintln!("settings: vector font ok bytes={}", bytes.len());
        } else {
            eprintln!("settings: vector font bad");
        }
    }
    // 系统符号包在位（拉起方和字库装在同一枚只读 VMO 里映进本进程）就装上——设置页里的图标节点与悬浮按钮的约定图标号由它画出符号。
    if let Some(pack) = symbol_pack() {
        let _ = ui.set_symbol_pack(pack);
    }
    // 手指闲散按显示档位取（视口是内容带，不拿它判档）：大档闲散 24 像素，紧凑档 8 像素。
    // 组件密度属于界面样式，不在这里设——下面随 `Ui::apply_style` 一次设齐（必须早于排版预算与
    // 建树：改值 = 全树重排 + 整帧）。
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(big));
    // 安全区（系统栏与安全区契约）：系统下发的四边安全区交给界面库——页里的顶留白
    // 按它加在状态栏之下，页底照旧铺满整屏（含状态栏与导航带背后）。
    let ins = gui.insets();
    ui.set_insets(berry_ui::Insets {
        top: ins.status_top as u32,
        right: ins.cutout_right as u32,
        bottom: ins.nav_bottom as u32,
        left: ins.cutout_left as u32,
    });

    // —— 配置档装载（settings_io：缺席默认不预写 / 坏件回默认自愈 / fs 礼物缺席零 RPC；旧档三形
    //    自动迁移——SETTINGS.JSN 的 dark 键、五键与六键的 SETTINGS.CFG）——建树取同源初值
    //    （Toggle/Slider checked/value 与 chrome 取档一源）。
    // —— 界面样式：设置文件是落盘的真值（本应用是写入方）。按文件把界面库设齐（密度、字号比例、圆角
    //    系数、主题档一次设齐，早于排版预算与建树），再推进窗口管理器——启动器起机时已经推过同一份，
    //    这一下是空操作；老窗口管理器不认这个 op 就只在本应用生效。
    let st0 = settings_io::load();
    let base = gui.display_density();
    let style0 = st0.wm_style(base);
    ui.apply_style(&style0);
    let mode0 = settings_io::theme_of(&st0);
    // 系统栏墨色随主题：浅色页底用深墨、暗色页底用浅墨（建窗旗先报 0，这里按档报准）。
    let _ = gui.set_bar_style(ink_bits_for(mode0));
    let _ = gui.set_style(&style0);
    // 排版预算按现行界面样式量一次（标签列宽经引擎实测）——主页与之后每次换页重建都用它。
    let sty = Sty::new(ui, big);
    // 按下到抬起相距多少像素之内仍算点击（手点的列表行与字母格用；组件走引擎自己的同一闲散）。
    let slop = berry_ui::drag_slop_px_for(big);
    let page = match build(ui, &st0, Where::Main { page: 0 }, &sty) {
        Ok(p) => p,
        Err(e) => fail(&format!("page build err={e:?}")),
    };

    // —— 帧循环（常驻义务——永不返回）。
    run(&mut gui, ui, page, st0, sty, slop, base, style0)
}

/// 帧循环 + 输入 + 事件消费（launcher frameloop 食谱的 app 最小形：无 pager/自测/spawn 面；
/// widget 交互 = 引擎 widget_react，app 只消费事件换值文本/换主题档/换页/落盘）。`st0` = 启动
/// 配置态（settings_io 装载值——run 内十键缓存与落盘的比对基线）；`sty` = 排版预算（样式变了重算）；
/// `slop` = 按下到抬起算作点击的闲散（像素）；`base` = 面板基准密度；`style0` = 起机时的界面样式。
#[allow(clippy::too_many_arguments)]
fn run(
    gui: &mut Gui,
    ui: &'static mut UiMain,
    mut page: Page,
    st0: prefs::State,
    mut sty: Sty,
    slop: i32,
    base: Density,
    style0: WmStyle,
) -> ! {
    let text_bytes = text_arena().unwrap_or(&mut []);
    let text_records = berry_ui::vector::records();
    let mut text_fb = 0u64; // 已经出过声的「退回点阵」累计数
    let scratch: &'static mut [GlyphPos] =
        Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; SCRATCH_GLYPHS].into_boxed_slice());

    // —— vsync 协商 + 起振（Idle→Run + 条件 FULL——首帧整帧 damage）。
    ui.set_vsync(VSYNC_NS, 0);
    ui.wake(now());

    let mut last_vote: Option<berry_ui::frame::VoteBallot> = None; // 票面变化才发
    let mut presented: u64 = 0; // FRAME_CALLBACK 过链计数（首帧诊断门）
    let mut force_full = false; // 露出后的第一帧要整帧（收起期间帧缓冲没被提交过）
    let mut st = st0; // 十键运行态缓存（事件臂比对基线；变更统一落盘）
    let mut mode = settings_io::theme_of(&st); // 主题档运行态（EV_THEME 换档臂的比对基线）
    let mut clear = chrome(mode).0; // 整帧清屏底（换档臂双档换）
    // 语言与地区的报告账：已经报给启动器的那一份。启动时对一次账，此后一变就报（host_send）——
    // 启动器不为此去读文件（fs 通道全系统同一时刻只许一个读者）。
    let mut locale_sent: Option<HostLocaleNotify> = None;
    let mut recents_sent: Option<u8> = None;
    // 界面样式的几份账：`base` 是面板基准密度（设置档的百分数乘在它上）；`style_laid` 是当前这棵页树
    // 与排版预算所按的样式；`style_sent` 是最近一次推进窗口管理器的那一份（认自己的回声用）；
    // `push_due` 是限速的下一拍；`drag_until` 是显示页滑杆最后一次动加兜底时长（0 = 没在拖）。
    let mut style_sent: Option<WmStyle> = None;
    // 最近推出去的几份样式也记着：窗口管理器的回声可能晚于后面的推送才到，只认最近一份，迟到的回声会被
    // 当成别处改的、把刚拖到的值冲回去。环形留八份（限速 120 毫秒一步，约一秒之内的都在）。
    const STYLE_HIST: usize = 8;
    let mut style_hist: [WmStyle; STYLE_HIST] = [style0; STYLE_HIST];
    let (mut style_hist_n, mut style_hist_i) = (0usize, 0usize);
    let mut snap_due = false; // 滑杆动过、松手后要把圆钮落回步进位（本页没重建时）
    let mut insets_changed = false; // 安全区在运行期变了：当前页要按新的安全区重装
    let mut style_laid = style0;
    let mut push_due: u64 = 0;
    let mut drag_until: u64 = 0;
    // 指针按下记账：抬起时还落在按下点附近才算点了一下（手点的列表行与字母格用）。
    let mut down: Option<Down> = None;


    // 启动时对一次账：启动器 init 读到的若与本应用此刻读到的不一致（或它当时没读到），以文件为准换过来。
    if gui.input_alive() {
        let v = locale_of(&st);
        if gui.host_notify_locale(&v) {
            locale_sent = Some(v);
        }
        if gui.host_notify_recents(st.recents) {
            recents_sent = Some(st.recents);
        }
    }

    loop {
        let t_now = now();
        // 这一轮里算作点击的那一下抬起（手点的列表行与字母格用；输入段记账）。
        let mut tapped: Option<(u32, u32)> = None;
        let mut released = false; // 这一轮里指针抬起或取消过（显示页滑杆拖完的信号）
        let mut foreign_style = false; // 窗口管理器下发了不是本应用推的样式
        let mut system_back: Option<Where> = None; // 系统返回键要退到的那一页（不在主页时）

        // —— 窗在场核对（契约 C4/C6）：窗被系统销掉（主页键、被新应用顶下、wmd 兜底）
        //    即停帧退出，不再往屏上提交；返回键一到自己关（裁决 S1）。
        let polled = match gui.poll(t_now) {
            Ok(p) => p,
            Err(e) => fail(e.as_str()),
        };
        match polled {
            Poll::Alive => {
                if let Some(ins) = gui.take_insets() {
                    let top = ins.status_top as u32;
                    let next = berry_ui::Insets {
                        top,
                        right: ins.cutout_right as u32,
                        bottom: ins.nav_bottom as u32,
                        left: ins.cutout_left as u32,
                    };
                    if next != ui.insets() {
                        insets_changed = true; // 行区的可用高按安全区算：变了就重装当前页，不让行压进导航带
                    }
                    ui.set_insets(next);
                    let _ = ui.set_props(
                        page.top_pad,
                        Props::Col(ColProps {
                            gap: 0,
                            w: Some(1),
                            h: Some(sty.pad_v.saturating_add(top)),
                            cross: CrossAlign::Center,
                        }),
                    );
                    ui.wake(now());
                }
            }
            // 系统返回键（2026-12-05 返回层级）：不在主页就退一级——与屏上的返回钮同一条路（`back_target`），
            // 告诉窗口管理器「这一次返回我消费了」、窗不动；到了主页才整件退出：销自己的窗、以 0 退出，
            // wmd 的兜底不再被走到。
            Poll::Back => match back_target(page.at) {
                Some(at) => {
                    gui.back_handled();
                    system_back = Some(at);
                }
                None => {
                    eprintln!("settings: back, closing");
                    gui.destroy();
                    exit(EXIT_WINDOW_GONE);
                }
            },
            // 收起（主页键、被新应用顶下）：停帧驻留、不退出——窗与进程留在后台，等露出。
            // 收起期间不跑帧循环：只等属主事件通道（露出、表变更）或一秒的兜底拍，回循环顶
            // 再查表。
            Poll::Hidden => {
                if let Err(wst) = gui.wait_hidden(now() + CHECK_PERIOD_NS) {
                    fail(&format!("wait hidden err={wst}"));
                }
                continue;
            }
            // 露出：整帧重画（damage 清空后 wake 置 FULL；提交也按整帧走）。
            Poll::Shown => {
                if let Some(ins) = gui.take_insets() {
                    let top = ins.status_top as u32;
                    let next = berry_ui::Insets {
                        top,
                        right: ins.cutout_right as u32,
                        bottom: ins.nav_bottom as u32,
                        left: ins.cutout_left as u32,
                    };
                    if next != ui.insets() {
                        insets_changed = true; // 行区的可用高按安全区算：变了就重装当前页，不让行压进导航带
                    }
                    ui.set_insets(next);
                    let _ = ui.set_props(
                        page.top_pad,
                        Props::Col(ColProps {
                            gap: 0,
                            w: Some(1),
                            h: Some(sty.pad_v.saturating_add(top)),
                            cross: CrossAlign::Center,
                        }),
                    );
                }
                force_full = true;
                let _ = ui.drain_damage();
                ui.wake(now());
            }
            Poll::Gone => {
                eprintln!("settings: window gone (destroyed by system), exiting");
                exit(EXIT_WINDOW_GONE);
            }
            // 样式变更通知（窗口管理器广播）。本应用是写入方：刚推出去的那一份、本地已经是的那一份都
            // 不算新——拖动中本页不重排，等抬起。不是自己推的才是别处改的：设置档对齐它，下面重排。
            Poll::Style(next) => {
                let own = next == st.wm_style(base) || style_hist[..style_hist_n].contains(&next);
                if !own {
                    let _ = st.align_wm_style(&next, base);
                    foreign_style = true;
                }
            }
            // 状态栏轻点回顶：本应用的页不分栏滚动（放不下的行分页），无事可做。
            Poll::ScrollTop => {}
            // 有效矩形在运行期变了（系统层窗增减）：视口与渲染原点建窗后冻结，照旧提交
            // 就是错位的帧——打诊断行、销窗、以失败码退出（svcmgr 转 exit 行与尾部，失败看得见）。
            Poll::Moved(g) => {
                eprintln!("settings: window geometry moved to {g:?} (viewport frozen), exiting");
                gui.destroy();
                exit(EXIT_FAIL);
            }
        }

        // —— 真实输入：收上一轮 INPUT_POLL 应答（事件逐条入引擎，并喂本应用的轻触追踪）并挂下一轮；
        //    本应用不收键盘帧。收发与解码在 berry-sdk::gui::session，这里只认已分注的事件与判读结果。
        let input = gui.poll_input(|item| match item {
            InputItem::Pointer { phase, pointer_id, x, y, ts_ns, buttons, pressure } => {
                let pe = berry_ui::hit::PtrEvent::from_wire(phase, pointer_id, x, y, ts_ns, buttons, pressure);
                if pe.phase == PHASE_UP || pe.phase == PHASE_CANCEL {
                    released = true;
                }
                if let Err(e) = ui.push_pointer(pe) {
                    eprintln!("settings: input push err={e:?}");
                }
                if tapped.is_none() {
                    tapped = tap_track(&mut down, &pe, slop);
                }
            }
            InputItem::Key { .. } => {}
        });
        match input {
            InputPoll::Events => ui.wake(now()),
            InputPoll::Again | InputPoll::Pending | InputPoll::NotArmed => {}
            InputPoll::Status(st) => eprintln!("settings: input poll st={st}"),
            InputPoll::BadLen(nb) => eprintln!("settings: input poll rep bad len={nb}"),
            InputPoll::Dead => eprintln!("settings: input face lost（静态页续活）"),
            InputPoll::CloseFailed => fail("handle close"),
        }

        // —— 输入泵（referee + 重采样 + widget_react——引擎单口）。
        //    C′：pump_input_at 从 t_now 推下一拍做重采样目标（上一帧
        //    expected 轨退役）；A′：有事件才内建 wake（press/widget
        //    精确脏区先落 damage）。手势 Msg 本页无消费者（无翻页/拖
        //    滚动容器——列表分页走钮）：读取即弃；组件事件经 take_events 走 app 面。
        let _ = ui.pump_input_at(t_now);


        // —— 手点的行与格子（地区列表、时区列表、字母索引——没有内建组件，帧循环自己对树命中）。
        //    对的是此刻这棵树：它自上一帧布局之后没动过。先于组件事件处理——同一批里既有手点
        //    又有钮时，手点落在它按下时那一页上；钮的事件随后按新页的锚比对，对不上就丢。
        let mut goto: Option<Where> = system_back;
        let mut locale_dirty = false; // 语言、地区、时区覆盖、时间制有一样变了
        if let Some((x, y)) = tapped {
            if let Some(hit) = ui.node_at(x, y) {
                if let Some(t) = page.taps.iter().find(|t| t.hits(hit)) {
                    match page.at {
                        Where::RegionIndex => {
                            if let Some((letter, _, _)) = region_index(st.lang).letter(t.item) {
                                goto = Some(Where::RegionList { letter, page: 0 });
                            }
                        }
                        Where::RegionList { .. } => {
                            if let Some(r) = region_index(st.lang).slice(t.item, 1).next() {
                                if r == st.region {
                                    // 选的还是当前地区：时区覆盖不动，回上一页。
                                    goto = Some(Where::LangTime { page: 0 });
                                } else {
                                    st.region = r;
                                    st.zone = None;
                                    locale_dirty = true;
                                    // 多时区地区接着让挑时区（默认时区已经定了，不挑直接返回也成立）。
                                    goto =
                                        Some(if r.zone_count() > 1 { Where::ZoneList { page: 0 } } else { Where::LangTime { page: 0 } });
                                }
                            }
                        }
                        Where::ZoneList { .. } => {
                            if let Some(z) = st.region.zone(t.item) {
                                // 挑回地区的默认时区时按「不覆盖」存（SETTINGS.CFG 的 zone 写空串）。
                                let next_z = if z == st.region.default_zone() { None } else { Some(z) };
                                if st.zone != next_z {
                                    st.zone = next_z;
                                    locale_dirty = true;
                                }
                                goto = Some(Where::LangTime { page: 0 });
                            }
                        }
                        Where::Main { .. } | Where::LangTime { .. } | Where::Display { .. } => {}
                    }
                }
            }
        }

        // —— 组件事件消费：Toggle/Check = 引擎内已翻转（视觉已脏）；十键全量归集，批后统一一次
        //    落盘（一批多事件不多次写盘）。Brightness Slider on_change → 百分值 Text 换字（值同
        //    跳过——零冗余脏帧）；暗色开关 on_change → 换档即时生效（set_theme_mode FULL damage
        //    + chrome 双档换）；子页的钮 → 换页；两个步进器 → 改值、整页重建。
        let evs = ui.take_events();
        let mut new_bright: Option<u32> = None;
        let mut new_wifi: Option<bool> = None;
        let mut new_bt: Option<bool> = None;
        let mut new_sync: Option<bool> = None;
        let mut new_theme: Option<bool> = None;
        // 显示页的三根滑杆（值归到 5% 一步，千分比）。
        let mut new_dscale: Option<u32> = None;
        let mut new_fscale: Option<u32> = None;
        let mut new_radius: Option<u32> = None;
        let mut style_dragged = false; // 这一轮里样式滑杆动过
        let mut rebuild = insets_changed; // 安全区变了（上面两个臂记下的）：当前页按新安全区重装
        insets_changed = false;
        // 语言、时间制或卡片排布变了：本页的字都跟着变
        let mut recents_dirty = false; // 卡片排布变了（dirty 在循环后才声明，先记在这里）
        // 事件源比对：节点与事件号都对上才算——锚不在这一页上就是 None，恒不中。
        let on = |anchor: Option<NodeId>, ev: &berry_ui::WidgetEvent, id: u32| anchor == Some(ev.node) && ev.event == id;
        for ev in evs.iter() {
            // Toggle/Check on_change value = 翻转后 checked 0/1（widget_react 契约）。
            if on(page.wifi_toggle, ev, EV_WIFI) {
                new_wifi = Some(ev.value != 0);
            }
            if on(page.bt_toggle, ev, EV_BT) {
                new_bt = Some(ev.value != 0);
            }
            if on(page.bright_slider, ev, EV_BRIGHT) {
                new_bright = Some(ev.value);
            }
            if on(page.sync_check, ev, EV_SYNC) {
                new_sync = Some(ev.value != 0);
            }
            if on(page.theme_toggle, ev, EV_THEME) {
                new_theme = Some(ev.value != 0);
            }
            // Slider 的事件值是位置（千分比 0..=1000），语义值由这里折算。
            if on(page.dscale_slider, ev, EV_DSCALE) {
                new_dscale = Some(slider_value(ev.value, u32::from(prefs::DSCALE_MIN) * 10, u32::from(prefs::DSCALE_MAX) * 10));
            }
            if on(page.fscale_slider, ev, EV_FSCALE) {
                new_fscale = Some(slider_value(ev.value, u32::from(prefs::FSCALE_MIN) * 10, u32::from(prefs::FSCALE_MAX) * 10));
            }
            if on(page.radius_slider, ev, EV_RADIUS) {
                new_radius = Some(slider_value(ev.value, u32::from(prefs::RADIUS_MIN) * 10, u32::from(prefs::RADIUS_MAX) * 10));
            }
            if on(page.open_lang_time, ev, EV_OPEN_LANG_TIME) {
                goto = Some(Where::LangTime { page: 0 });
            }
            if on(page.open_display, ev, EV_OPEN_DISPLAY) {
                goto = Some(Where::Display { page: 0 });
            }
            if on(page.open_region, ev, EV_OPEN_REGION) {
                goto = Some(Where::RegionIndex);
            }
            if on(page.open_zone, ev, EV_OPEN_ZONE) {
                goto = Some(Where::ZoneList { page: 0 });
            }
            if on(page.back, ev, EV_BACK) {
                goto = back_target(page.at);
            }
            // 两个步进器：同一拍里连点到几下时逐下接着算（新值读的是本拍里已经改过的 st）。
            if on(page.lang_prev, ev, EV_LANG_PREV) || on(page.lang_next, ev, EV_LANG_NEXT) {
                let up = on(page.lang_next, ev, EV_LANG_NEXT);
                st.lang = step_cycle(st.lang, &Lang::ALL, up);
                locale_dirty = true;
                rebuild = true;
            }
            if on(page.recents_prev, ev, EV_RECENTS_PREV) || on(page.recents_next, ev, EV_RECENTS_NEXT) {
                st.recents = if st.recents == 0 { 1 } else { 0 };
                recents_dirty = true;
                rebuild = true;
            }
            if on(page.tf_prev, ev, EV_TF_PREV) || on(page.tf_next, ev, EV_TF_NEXT) {
                let up = on(page.tf_next, ev, EV_TF_NEXT);
                st.hour = step_cycle(st.hour, &[HourSetting::Auto, HourSetting::H12, HourSetting::H23], up);
                locale_dirty = true;
                rebuild = true;
            }
            // 翻页钮：页码超出两头由建树夹回来（上一页到 0 就停在 0，下一页到末页就停在末页）。
            if on(page.page_prev, ev, EV_PAGE_PREV) || on(page.page_next, ev, EV_PAGE_NEXT) {
                let up = on(page.page_next, ev, EV_PAGE_NEXT);
                goto = Some(match page.at {
                    Where::RegionList { letter, page } => {
                        Where::RegionList { letter, page: if up { page.saturating_add(1) } else { page.saturating_sub(1) } }
                    }
                    Where::ZoneList { page } => {
                        Where::ZoneList { page: if up { page.saturating_add(1) } else { page.saturating_sub(1) } }
                    }
                    Where::Main { page: n } | Where::LangTime { page: n } | Where::Display { page: n } => {
                        page.at.paged(if up { n.saturating_add(1) } else { n.saturating_sub(1) })
                    }
                    Where::RegionIndex => Where::Main { page: 0 },
                });
            }
        }
        let mut dirty = recents_dirty;
        if let Some(v) = new_wifi {
            if v != st.wifi {
                st.wifi = v;
                dirty = true;
            }
        }
        if let Some(v) = new_bt {
            if v != st.bt {
                st.bt = v;
                dirty = true;
            }
        }
        if let Some(v) = new_sync {
            if v != st.sync {
                st.sync = v;
                dirty = true;
            }
        }
        if let Some(v) = new_bright {
            if v != st.bright {
                let b = pct_bytes(v);
                if let Some(node) = page.bright_value {
                    set_value_text(ui, &mut page.texts, node, &b[..pct_len(v)], "brightness");
                }
                st.bright = v;
                dirty = true;
                ui.wake(now());
            }
        }
        if let Some(dark) = new_theme {
            let m = if dark { Theme::Dark } else { Theme::Light };
            if m != mode {
                mode = m;
                st.dark = dark;
                dirty = true;
                theme_recolor(ui, &mut page, gui, m, &mut clear);
            }
        }
        // 显示页的滑杆：改的是设置档的三个键，值 Text 当场换字。本页自己不在这里重排——见下面「样式」
        // 一段；推进窗口管理器也归那一段之后的限速步。
        if let Some(v) = new_dscale {
            if v != u32::from(st.dscale) * 10 {
                st.dscale = (v / 10) as u8;
                if let Some(node) = page.dscale_value {
                    let b = pct_bytes(v);
                    set_value_text(ui, &mut page.texts, node, &b[..pct_len(v)], "display size");
                }
                style_dragged = true;
                dirty = true;
                ui.wake(now());
            }
        }
        if let Some(v) = new_fscale {
            if v != u32::from(st.fscale) * 10 {
                st.fscale = (v / 10) as u8;
                if let Some(node) = page.fscale_value {
                    let b = pct_bytes(v);
                    set_value_text(ui, &mut page.texts, node, &b[..pct_len(v)], "font size");
                }
                style_dragged = true;
                dirty = true;
                ui.wake(now());
            }
        }
        if let Some(v) = new_radius {
            if v != u32::from(st.radius) * 10 {
                st.radius = (v / 10) as u8;
                if let Some(node) = page.radius_value {
                    let b = pct_bytes(v);
                    set_value_text(ui, &mut page.texts, node, &b[..pct_len(v)], "corner radius");
                }
                style_dragged = true;
                dirty = true;
                ui.wake(now());
            }
        }
        // 窗口管理器下发的样式不是本应用推的：设置档已经对齐，暗色档就地换色（`Poll::Style` 臂）。
        if foreign_style {
            dirty = true;
            let m = settings_io::theme_of(&st);
            if m != mode {
                mode = m;
                theme_recolor(ui, &mut page, gui, m, &mut clear);
            }
        }
        // ③持久化：SETTINGS.CFG 单簇覆写（失败非致命——内存态照用；fs
        //    缺席装配 = 内存态开关，settings_io 头注）。
        if dirty {
            settings_io::save(&st);
            if gui.input_alive() && recents_sent != Some(st.recents) && gui.host_notify_recents(st.recents) {
                recents_sent = Some(st.recents);
            }
        }
        // 语言、地区、时区、时间制变了：落盘并报给启动器（存盘成不成都报：页面与状态栏按内存态
        // 走，重启以文件为准）。启动器不为此去读文件——状态栏的时刻与桌面的文案当场就换。
        if locale_dirty {
            settings_io::save(&st);
            if gui.input_alive() {
                let v = locale_of(&st);
                if locale_sent != Some(v) && gui.host_notify_locale(&v) {
                    locale_sent = Some(v);
                }
            }
        }

        // —— 样式：设置档的四个键就是本应用认的界面样式。显示页的滑杆拖着的时候本页不重排——滑杆的尺寸
        //    随密度变，边拖边重排，手指底下的轨道会跟着动；抬起之后（抬起事件丢了就过一会儿）再按新样式
        //    设齐界面库，密度或字号变了就重算排版预算、下面整页重建。暗色档不在此列（上面就地换过色）。
        if style_dragged {
            drag_until = now() + STYLE_DRAG_LINGER_NS;
            snap_due = true;
        }
        if released {
            drag_until = 0;
        }
        let style_now = st.wm_style(base);
        let (density_laid, font_laid) = (ui.density(), ui.font_scale());
        let mut relayout = false;
        if (drag_until == 0 || now() >= drag_until) && style_now != style_laid {
            ui.apply_style(&style_now);
            style_laid = style_now;
            relayout = ui.density() != density_laid || ui.font_scale() != font_laid;
            if relayout {
                sty = Sty::new(ui, display_big(gui));
            }
            ui.wake(now());
        }
        // —— 样式推进窗口管理器（设置应用是写入方；窗口管理器再广播给启动器、显示服务与其余应用）。
        //    限速：一步之内至多推一次，没推的余量挂在稳态等待的期限上，停手之后那一下一定补推。推不动
        //   （老窗口管理器答 ST_BAD）也记作已推——本地照用，不每轮重试。
        let mut push_pending = false;
        if style_sent != Some(style_now) {
            if push_due == 0 || now() >= push_due {
                let _ = gui.set_style(&style_now);
                style_sent = Some(style_now);
                style_hist[style_hist_i] = style_now;
                style_hist_i = (style_hist_i + 1) % STYLE_HIST;
                style_hist_n = (style_hist_n + 1).min(STYLE_HIST);
                push_due = now() + STYLE_PUSH_STEP_NS;
            } else {
                push_pending = true;
            }
        } else {
            push_due = 0;
        }
        // —— 换页 / 重建本页：整棵旧页移走、新页落位——旧页的绝对界进了 damage，新页的页底是不透明
        //    Rect，盖住全部；随后 wake，本轮末尾那一帧就把新页画出来。帧循环不留上一页的任何锚
        //    （迟到的组件事件按新页的锚比对，对不上就丢）。
        if let Some(at) = goto.or(if rebuild || relayout { Some(page.at) } else { None }) {
            if let Err(e) = ui.remove(page.root) {
                fail(&format!("page remove err={e:?}"));
            }
            page = match build(ui, &st, at, &sty) {
                Ok(p) => p,
                Err(e) => fail(&format!("page build err={e:?}")),
            };
            snap_due = false; // 新页上的圆钮本来就在步进位
            ui.wake(now());
        }
        // 只改了圆角时密度与字号都没变、本页不重建：圆钮还停在手指松开的地方，旁边的值早已归到 5% 一步。
        // 这里把它落回步进位（停手之后；抬起事件丢了就等拖动的兜底时长过去）。
        if snap_due && (drag_until == 0 || now() >= drag_until) {
            snap_sliders(ui, &page, &st);
            snap_due = false;
        }
        // —— 渲染（damage 空集零提交——跳过帧零 RPC）。
        let mut enc = CommandEncoder::new();
        let out = ui.render_text_frame(t_now, scratch, berry_ui::TextScratch { bytes: text_bytes, glyphs: text_records }, &mut enc);
        // 文字引擎在位却退回点阵的段数变了就出声（现役进程里恒为零）。
        if ui.text_tally().fallbacks != text_fb {
            text_fb = ui.text_tally().fallbacks;
            eprintln!("settings: text bitmap fallback n={}", text_fb);
        }
        if out.drew {
            let dmg = out.damage;
            // K>0 xor FULL 立法兜底：count==0 非空集视同整帧；首帧恒整帧清底
            // （兜底：帧缓存初值全零，dmg.full 只是 K 条矩形装不下的副产物——
            // 节点少的首帧会走 Load 增量；增量帧的补底由页底 Rect 节点负责）。
            let full = force_full || presented == 0 || dmg.full || dmg.count == 0;
            force_full = false;
            let pass = if full {
                PassDescriptor::clear(clear.0, clear.1, clear.2)
            } else {
                // 增量帧：Load+Store + K 矩形并集包络（soft 光栅只在
                // dirty 域动笔，域外像素保持上帧）。
                PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(damage_envelope(&dmg)))
            };
            let dl = enc.finish();
            let (desc, fb) = match gui.frame_texture() {
                Ok(pair) => pair,
                Err(e) => fail(e.as_str()),
            };
            if let Err(e) = Queue::new().submit(&dl, fb, &desc, &pass) {
                fail(&format!("raster submit {e:?}"));
            }

            // SUBMIT：fresh READ dup 别名随行（send 即 take——原 vmo 留
            // 表；TRANSFER 保位——随行预检执法）。
            // SUBMIT 的 damage 用屏幕坐标（加上窗原点——裁决 S4；guifbd 不平移、按窗表裁到
            // 自窗）：整帧 = 窗矩形一条；增量帧 = 引擎的窗内 damage 逐条平移并裁到窗。
            let mut rects = session::zero_screen_rects();
            // SUBMIT 的 damage 用屏幕坐标：整帧传 0（session 取窗矩形一条）；增量帧平移并裁到窗。
            let k = if full {
                0usize
            } else {
                gui.to_screen(&dmg.rects, dmg.count as usize, &mut rects)
            };
            let token = match gui.submit(&rects, k, out.rate_hint_hz, out.expected_present_ns) {
                Ok(t) => t,
                Err(e) => fail(&format!("submit {}", e.as_str())),
            };
            ui.note_submitted();

            let done = match gui.frame_callback(token) {
                Ok(d) => d,
                Err(e) => fail(&format!("frame {}", e.as_str())),
            };
            ui.note_presented(
                (ui.telemetry().frames() - 1) as u32,
                now(),
                done.status,
                done.credits,
            );

            if let Err(e) = gui.release() {
                fail(&format!("release {}", e.as_str()));
            }

            presented += 1;
            if presented == 1 {
                println!("settings: first frame");
            }
        }

        let ballot = ui.vote_hint();
        if last_vote != Some(ballot) {
            if let Err(e) = gui.vote(VoteHint {
                sticky: ballot.sticky,
                scene: ballot.scene,
                min_hz: ballot.min_hz,
                max_hz: ballot.max_hz,
                preferred_hz: ballot.preferred_hz,
            }) {
                fail(&format!("vote {}", e.as_str()));
            }
            last_vote = Some(ballot);
        }

        let cap = now() + IDLE_CAP_NS;
        let mut deadline = ui.next_wakeup().map_or(cap, |t| t.min(cap));
        if push_pending {
            deadline = deadline.min(push_due); // 限速窗口一到就醒，把没推的样式推出去
        }
        if let Err(e) = gui.wait(deadline) {
            fail(&format!("wait {}", e.as_str()));
        }
    }
}

/// 暗色档切换的本地面（暗色开关、窗口管理器下发的样式两条路共用）：①引擎面——色板随档换 + FULL
/// damage（全帧重画），同步向 wmd 报新墨色，显示服务即时翻状态栏与导航带符号色；②app chrome 面——
/// 页底 Rect 与 clear 底双档换，全部 chrome 文本按族位 set_props 换 fg（纯 PAINT——props_geom_equal
/// 着色变零重排律）。`clear` 是整帧清屏底，随档换。
/// 显示档位判据在密度不变量上表达（「密度 ≥ 2」，与 guiproto 的 big_tier 同式；R2 不给二值档位开口子）。
fn display_big(gui: &Gui) -> bool {
    let d = gui.display_density();
    d.num as u32 >= d.den as u32 * 2
}

fn theme_recolor(ui: &mut UiMain, page: &mut Page, gui: &mut Gui, m: Theme, clear: &mut (u8, u8, u8)) {
    ui.set_theme_mode(m);
    let _ = gui.set_bar_style(ink_bits_for(m));
    let (c, tfg2, vfg2) = chrome(m);
    *clear = c;
    // 页底换色的失败面不可达（建树时就是 Rect，set_props 只在 NodeBad/种类失配时失败）——结果丢弃，
    // 不为它新加诊断字面量（stderr 无缓冲、按片段直写，落在冷页上的字面量在内核替调用方缺页之前
    // 会被拒读、std 即 panic）。
    let _ = ui.set_props(page.page_bg, Props::Rect(RectProps { bg: Color { r: c.0, g: c.1, b: c.2 }, w: None, h: None, radius: 0 }));
    // 整份 TextProps 重着色：册里的字由 [`set_value_text`] 跟着换过，不会把值改回建树时的旧值。
    for &(id, mut tp, fam) in &page.texts {
        tp.style.fg = if fam == 0 { tfg2 } else { vfg2 };
        if let Err(e) = ui.set_props(id, Props::Text(tp)) {
            eprintln!("settings: theme set_props err={e:?}");
        }
    }
    ui.wake(now());
}

/// K 矩形并集包络（增量 pass 的 dirty 域；launcher frameloop 同形——
/// engine damage 恒 viewport 裁剪，i32 折 try_from 饱和防御）。
fn damage_envelope(dmg: &berry_ui::damage::DamageSet) -> GfxRect {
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

/// 一次指针按下（手指或鼠标）：抬起时还落在按下点附近才算点了一下。
struct Down {
    pointer_id: u16,
    x: u32,
    y: u32,
}

/// 指针按下 / 抬起 / 取消的记账：抬起时与同一根指针的按下点相距不超过 `slop` 像素，返回那一下的
/// 坐标；别的情形（按下、移动、取消、按下与抬起隔了一根别的指针、超出闲散）得 `None`。
fn tap_track(down: &mut Option<Down>, ev: &berry_ui::hit::PtrEvent, slop: i32) -> Option<(u32, u32)> {
    match ev.phase {
        PHASE_DOWN => {
            *down = Some(Down { pointer_id: ev.pointer_id, x: ev.x, y: ev.y });
            None
        }
        PHASE_UP => {
            let d = down.take()?;
            let (dx, dy) = (i64::from(ev.x) - i64::from(d.x), i64::from(ev.y) - i64::from(d.y));
            let r = i64::from(slop);
            (d.pointer_id == ev.pointer_id && dx * dx + dy * dy <= r * r).then_some((ev.x, ev.y))
        }
        PHASE_CANCEL => {
            *down = None;
            None
        }
        _ => None,
    }
}

/// 当前语言、地区、时间制的线上形（[`HOST_NOTIFY_LOCALE`] 的值）。
fn locale_of(st: &prefs::State) -> HostLocaleNotify {
    // 时区覆盖在该地区名下的序号；没有覆盖是「不覆盖」——覆盖了却不在名下（解析面保证不会）
    // 也按不覆盖报，免得启动器拿一个对不上的序号去查。
    let zone = st
        .zone
        .and_then(|z| st.region.zones().position(|x| x == z))
        .filter(|i| *i < HOST_ZONE_DEFAULT as usize)
        .map_or(HOST_ZONE_DEFAULT, |i| i as u8);
    let code = st.region.code();
    HostLocaleNotify {
        hour: st.hour.to_byte(),
        lang: match st.lang {
            Lang::ZhHans => HOST_LANG_ZH_HANS,
            Lang::En => HOST_LANG_EN,
        },
        region: [code[0], code[1]],
        zone,
    }
}


