//! contacts —— 波 4 第三件真 GUI 应用（CONTACTS appstub 秒退壳的翻新；
//! .agents/plans/2026-11-15-波4预制应用翻新实施设计.md §2.3、worktree 根
//! W4-RECON.md §四 Contacts 行）。
//!
//! **使命**（v1 四件，静态数据）：
//! - 列表页：AppBar(title=Contacts) + Seg(All/Starred 收藏过滤) +
//!   Scroll[List]（`pattern::list_item` 行 = 首字母头像位 + 姓名 + 号码 +
//!   收藏星标 glyph）；
//! - 详情页：`NavHost` push/pop（按帧预算推拉动画——pattern 页栈状态机，
//!   值面页序自管：返回 = app 内 AppBar 返回 glyph 的手势位，无系统
//!   back 链——3b 依赖，见 W4-IMPL-CONTACTS.md 差异清单）；
//! - Call → 「Calling <name>...」底部瞬态行（appshell Toast 的 v1 降解：
//!   帧循环节拍 2s 自撤；无 modem 仅 UI 反馈——诚实边界）；
//! - Star 收藏切换（详情页 Button）+ Seg 过滤联动（回列表刷新行集）。
//!
//! **零手拼铁律**（W4-RECON §二/§五）：条目一律 `pattern::list_item`
//!（Card kind 自绘卡面/阴影，8vp 圆角单源）；骨架一律 pattern 配方
//!（app_bar/seg/stack/spacer）；按压反馈单源 = `pattern::ItemState` 五态
//! 预混表（主树等价面——RECON §二末段裁定「用 ItemState 面」；行按压 =
//! app 侧按 press_react 同形 set_props 换底，色值零字面量）+ Button kind
//! 引擎 PressedVis 查表（press_map 登记两枚）；文案全 ASCII（HD 档 95
//! 字模域）；本 crate 禁手写 Rect 拼卡/press 遮罩字面量。页底/面层 Rect
//! 仅用于 pattern 叠层语（app_bar 面层同款——非卡片拼装）。
//!
//! **链形态** = settings 垂直切片镜像（9035af061 先例；berry-launcher
//! 同源食谱）：wm_cli_h() 门控（0 = GUI 通道未授权 → 单行诊断 + 非零退出
//! 常驻，不秒退）→ WM_GETINFO 几何 → present GETINFO 轻断言 → 帧缓冲
//! VMO 三连（create/commit/map @ FRAME_VA）→ 三态停帧 + SUBMIT →
//! FRAME_CALLBACK → RELEASE 严格内联串行 + vote 票面变化才发。
//! 输入 = input_h() INPUT_POLL 批拉 → push_pointer → pump_input（手势
//! referee + widget_react 同拍）→ Msg/组件事件双面消费。
//!
//! **v1 降解面**（3b 未落——完整清单见 W4-IMPL-CONTACTS.md）：
//! - 无 berry-appshell（rpc/pump/scene/conf 五模块）——RPC 半程手拼 +
//!   自管帧循环照 settings v0 形；
//! - 无 wm back 路由/softimed——详情返回走 app 内 glyph，无 Search 敲键面；
//! - 无 appshell::conf/CONTACTS.JSN——数据内置静态 10 条（持久化挂终态）；
//! - 退出形态照先例：应用内无退出路径、窗被系统销掉即退出（契约 C4；fail = eprintln + 非零退出；崩溃监督归
//!   svcmgr app_supervise 域）。
//!
//! **输出面**：manifest console=false → stdout 走 svcmgr 私有对；首帧
//! 呈现回执一行 `contacts: first frame`（诊断面，非串口标记）。

use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos, Rect as GfxRect};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_sdk::app_entry;
use berry_sdk::storage::{Storage, StorageErr};
use berry_sdk::gui::session::{self, font_bytes, symbol_pack, text_arena, Gui, InputPoll, VoteHint, CHECK_PERIOD_NS, EXIT_FAIL, EXIT_WINDOW_GONE};
use berry_sdk::gui::session::{exit, now, Poll};
use berry_sdk::gui::InputItem;
use berry_ui::desc::{
    ButtonProps, ButtonStyle, ColProps, IconProps, Props, RectProps, RowProps, ScrollProps,
    TextBuf, TextProps, TextStyle, ViewKind, ViewSpec,
};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{self, ItemState, NavHost, Seg};
use berry_ui::theme::{self, Theme, Tokens};
use berry_ui::{
    Msg, NodeId, ProportionalTextMetrics, UiError, UiMain, ROLE_BUTTON,
    ROLE_LIST_ITEM, ROLE_TEXT,
};

/// 默认 vsync 周期（60Hz；present GETINFO 无周期域——S2 食谱默认）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（S1 判词：Idle 相撤定时器 → 10s 周期兜底醒）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// glyph scratch 容量（堆置——paint 对超容 run 截断尾字形；列表页
/// ~120 字形 + 详情页 ~40 富余）。
const SCRATCH_GLYPHS: usize = 256;

/// 整帧清屏底色 = 页面底 token 单源（light 档 BG_PAGE；卡片白面/文本
/// 全部叠画其上——theme.rs 唯一归属，本文件零清屏色值字面量）。
const CLEAR_BG: Color = theme::BG_PAGE;

/// 强调底上的前景字色（pattern.rs 私有 const `ON_ACCENT` 按值镜像并
/// 注明单源——settings crate 镜像 berry-ui pub(crate) 几何常量同款先例；
/// theme OnPrimary 档收编后随迁）。
const ON_ACCENT: Color = Color { r: 255, g: 255, b: 255 };

/// Toast 瞬态行驻留时长（appshell Toast「底部 2s 短驻留」同拍——
/// W4-RECON §四 Contacts 行「帧循环节拍 2s 自撤」）。
const CALLING_NS: u64 = 2 * 1_000_000_000;

/// 行内姓名/号码列宽估值上界（8 字 × S24x48 cell_w=24——HD 比例 advance
/// 恒 ≤ cell_w，估值只影响星标右对齐推位，不进命中/卡宽语义）。
const NAME_COL_W: u32 = 8 * 24;

/// 列尾留白（Scroll 内容尾部——尾行与视口底缘呼吸位）。
const TAIL_PAD: u32 = 24;

/// 行间缝（内容 Col gap——pattern 行卡间距）。
const ROW_GAP: u32 = 8;

/// 详情页瞬态行高（空文时预留带 = 页底锚位；S24x48 字格高同值——两档同值，
/// 详情页的字号不随档变）。
const STRIP_H: u32 = 48;

/// 详情页名片区的纵向缝（头像 / 姓名 / 号码 / 按钮行之间）。紧凑档 24（改前值，
/// 逐像素不变）；大档 36 = 12vp：三行文字各 48 像素（16fp），12vp 的缝是字高的
/// 四分之三，三行读成一块、又不贴着；按钮行高 144，36 的缝是它的四分之一，
/// 实心胶囊自重够、不必再拉开。取值落在「24 × 密度」的一半（36）到一倍（72）
/// 之间，取下限。
fn detail_gap(big: bool) -> u32 {
    if big { 36 } else { 24 }
}

/// 组件事件 ID 面（Button props on_tap 携载——take_events 消费锚）。
const EV_CALL: u32 = 1;
const EV_STAR: u32 = 2;

// ---------------------------------------------------------------------------
// —— 静态种子数据（v1 内置——CONTACTS.JSN 持久化挂 appshell::conf 终态）——

/// 单条联系人（文案全 ASCII——HD 档 95 字模域硬约束）。
struct Seed {
    name: &'static [u8],
    phone: &'static [u8],
    star: bool,
}

/// 种子 10 条（设计稿 §2.3「ASCII 拟名 10 条」；3 条预置收藏——Seg
/// 过滤有可判差异）。
const SEEDS: [Seed; 10] = [
    Seed { name: b"Alice", phone: b"555-0101", star: false },
    Seed { name: b"Bob", phone: b"555-0102", star: false },
    Seed { name: b"Carol", phone: b"555-0103", star: true },
    Seed { name: b"David", phone: b"555-0104", star: false },
    Seed { name: b"Eve", phone: b"555-0105", star: false },
    Seed { name: b"Frank", phone: b"555-0106", star: false },
    Seed { name: b"Grace", phone: b"555-0107", star: true },
    Seed { name: b"Heidi", phone: b"555-0108", star: false },
    Seed { name: b"Ivan", phone: b"555-0109", star: true },
    Seed { name: b"Judy", phone: b"555-0110", star: false },
];

// ---------------------------------------------------------------------------
// —— RPC 半程族 + 帧循环小件（launcher `rpc`/settings 同形拷贝）——

/// 诊断 + 非零退出收口（settings `fail` 同形——app 常驻不被 reap；崩溃
/// 监督归 svcmgr app_supervise 域，本进程不自救）。
fn fail(what: &str) -> ! {
    eprintln!("contacts: {what}");
    // 非零退出（不 park）：svcmgr 收到非零码才打 `eco: app <ID> exit code`——失败在
    // 生产串口上可见，槽位随 reap 释放，已建的窗随 DETACH 对账销掉（契约 C4/C7）。
    exit(EXIT_FAIL)
}

/// K 矩形并集包络（增量 pass 的 dirty 域；launcher/settings 同形——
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

// ---------------------------------------------------------------------------
// —— 建树小件 ——

/// Text 叶 spec（bg = 头像衬底/瞬态行底；超 `TEXT_INLINE`=64B loud Err
/// ——本页文案 ≤24B 域内）。
fn text_spec(
    fg: Color,
    bg: Option<Color>,
    scale: FontSize,
    bytes: &[u8],
) -> Result<ViewSpec, UiError> {
    Ok(ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps {
            style: TextStyle { fg, bg, scale, px_size: 0 },
            text: TextBuf::new(bytes)?,
        }),
    })
}

/// 单节点 spec（key=0——调和键路径挂账 v1.5，pattern 同形）。
fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

/// ItemState 五态底色 → Color（预混表 u32 拆包——值单源 pattern.rs）。
fn state_color(v: u32) -> Color {
    Color { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 }
}

/// 「Calling <name>...」字节串装配（≤64B 域内——name ≤8B）。
fn calling_bytes(name: &[u8], out: &mut [u8; 64]) -> usize {
    const PRE: &[u8] = b"Calling ";
    const POST: &[u8] = b"...";
    let mut n = 0usize;
    for &b in PRE {
        out[n] = b;
        n += 1;
    }
    for &b in name {
        out[n] = b;
        n += 1;
    }
    for &b in POST {
        out[n] = b;
        n += 1;
    }
    n
}

// ---------------------------------------------------------------------------
// —— 应用状态（建树一次落定 + 运行期翻转面）——

const MAX_CONTACTS: usize = 10;
const CONTACTS_MAX_BYTES: usize = 4096;

/// 运行期联系人槽（私树 JSON 的固定 ASCII 投影；不把文件格式泄漏到 UI）。
#[derive(Clone, Copy)]
struct Contact {
    name: [u8; 16],
    name_len: u8,
    phone: [u8; 16],
    phone_len: u8,
    star: bool,
}

const fn blank_contact() -> Contact {
    Contact { name: [0; 16], name_len: 0, phone: [0; 16], phone_len: 0, star: false }
}

impl Contact {
    fn name(&self) -> &[u8] { &self.name[..self.name_len as usize] }
    fn phone(&self) -> &[u8] { &self.phone[..self.phone_len as usize] }
}

fn contact_from_seed(seed: &Seed) -> Contact {
    let mut out = blank_contact();
    let n = seed.name.len().min(out.name.len());
    let p = seed.phone.len().min(out.phone.len());
    out.name[..n].copy_from_slice(&seed.name[..n]);
    out.phone[..p].copy_from_slice(&seed.phone[..p]);
    out.name_len = n as u8;
    out.phone_len = p as u8;
    out.star = seed.star;
    out
}

fn builtin_contacts() -> ([Contact; MAX_CONTACTS], usize) {
    let mut out = [blank_contact(); MAX_CONTACTS];
    for (i, seed) in SEEDS.iter().enumerate() {
        out[i] = contact_from_seed(seed);
    }
    (out, SEEDS.len())
}

fn field<'a>(object: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let mut marker = [0u8; 32];
    let need = 2 + key.len() + 2;
    if need > marker.len() { return None; }
    marker[0] = b'"';
    marker[1..1 + key.len()].copy_from_slice(key);
    marker[1 + key.len()] = b'"';
    marker[2 + key.len()] = b':';
    marker[3 + key.len()] = b'"';
    let marker = &marker[..4 + key.len()];
    let start = object.windows(marker.len()).position(|w| w == marker)? + marker.len();
    let end = object[start..].iter().position(|&b| b == b'"')? + start;
    Some(&object[start..end])
}

fn parse_contacts(data: &[u8], out: &mut [Contact; MAX_CONTACTS]) -> usize {
    // Local saves are schema-first; berry.fixture.v1 sorts object keys.
    let Some(data) = data.strip_prefix(b"{\"schema\":1,\"records\":[").and_then(|b| b.strip_suffix(b"]}"))
        .or_else(|| data.strip_prefix(b"{\"records\":[").and_then(|b| b.strip_suffix(b"],\"schema\":1}")))
    else { return 0 };
    let needle = b"{\"name\":\"";
    let Some(mut at) = data.windows(needle.len()).position(|w| w == needle) else { return 0 };
    let mut count = 0usize;
    while count < MAX_CONTACTS {
        let Some(end) = data[at..].iter().position(|&b| b == b'}').map(|n| at + n) else { break };
        let object = &data[at..=end];
        let (Some(name), Some(phone)) = (field(object, b"name"), field(object, b"phone")) else { break };
        if name.is_empty() || phone.is_empty() { break; }
        let mut c = blank_contact();
        let n = name.len().min(c.name.len());
        let p = phone.len().min(c.phone.len());
        c.name[..n].copy_from_slice(&name[..n]);
        c.phone[..p].copy_from_slice(&phone[..p]);
        c.name_len = n as u8;
        c.phone_len = p as u8;
        c.star = object.windows(11).any(|w| w == b"\"star\":true");
        out[count] = c;
        count += 1;
        at = end + 1;
        let Some(next) = data[at..].windows(needle.len()).position(|w| w == needle) else { break };
        at += next;
    }
    count
}

fn load_contacts() -> ([Contact; MAX_CONTACTS], usize) {
    let (mut contacts, builtin_n) = builtin_contacts();
    if !Storage::available() { return (contacts, builtin_n); }
    let Ok(bytes) = Storage::read_all(b"CONTACTS.JSN", CONTACTS_MAX_BYTES) else { return (contacts, builtin_n) };
    if bytes.is_empty() { return (contacts, builtin_n); }
    let n = parse_contacts(&bytes, &mut contacts);
    if n == 0 { builtin_contacts() } else { (contacts, n) }
}

fn outsider_mms_is_hidden() -> bool {
    matches!(Storage::read_all(b"MMS.JSN", 64), Err(StorageErr::NotFound))
}

fn push_bytes(out: &mut [u8], at: &mut usize, bytes: &[u8]) -> bool {
    if *at + bytes.len() > out.len() { return false; }
    out[*at..*at + bytes.len()].copy_from_slice(bytes);
    *at += bytes.len();
    true
}

fn save_contacts(contacts: &[Contact; MAX_CONTACTS], count: usize) -> Result<(), StorageErr> {
    let mut out = [0u8; CONTACTS_MAX_BYTES];
    let mut at = 0usize;
    if !push_bytes(&mut out, &mut at, b"{\"schema\":1,\"records\":[") { return Err(StorageErr::TooLarge); }
    for i in 0..count {
        if i != 0 && !push_bytes(&mut out, &mut at, b",") { return Err(StorageErr::TooLarge); }
        let c = contacts[i];
        if !push_bytes(&mut out, &mut at, b"{\"name\":\"")
            || !push_bytes(&mut out, &mut at, c.name())
            || !push_bytes(&mut out, &mut at, b"\",\"phone\":\"")
            || !push_bytes(&mut out, &mut at, c.phone())
            || !push_bytes(&mut out, &mut at, if c.star { b"\",\"star\":true}" } else { b"\",\"star\":false}" })
        { return Err(StorageErr::TooLarge); }
    }
    if !push_bytes(&mut out, &mut at, b"]}") { return Err(StorageErr::TooLarge); }
    Storage::write_all(b"CONTACTS.JSN", &out[..at])
}

/// 联系人表运行态句柄（建树/交互/帧循环三面共用）。
struct App {
    /// 主题 token 组（light 档——全页配色单源）。
    t: Tokens,
    /// 视口宽（px）。
    vp_w: u32,
    /// 视口高（px）。
    vp_h: u32,
    /// 显示档位（大档 1080×1920 / 紧凑档）——详情页的纵向缝按它取（[`detail_gap`]）；
    /// 组件密度已按同一档位在 main 里设进引擎（Button 高 = `ui.geom().button_h`）。
    big: bool,
    /// 顶栏 + Seg 铬层高（pattern TOPBAR_H + SEG_BAR_H——滚动遮盖边界）。
    chrome_h: u32,
    /// 页栈状态机（NavHost——详情 push/pop 按帧预算推拉）。
    nav: NavHost,
    /// NavHost 栈容器（页挂载锚）。
    nav_root: NodeId,
    /// 列表滚动容器（Scroll kind——app 自管 offset 域）。
    scroll: NodeId,
    /// 滚动内容 Col（行卡挂载锚 + 顶让位 spacer）。
    content_col: NodeId,
    /// Seg 过滤器（All/Starred）。
    seg: Seg,
    /// 当前过滤档（false = All / true = Starred）。
    filter_starred: bool,
    /// 行卡表（当前过滤档可见集——remove/命中几何锚）。
    contacts: [Contact; MAX_CONTACTS],
    contacts_n: usize,
    row_cards: [NodeId; MAX_CONTACTS],
    /// 行卡 → 种子索引（星标态/详情数据源）。
    row_contact: [usize; MAX_CONTACTS],
    /// 行头像 Text 节点（按压换底锚）。
    row_avatar: [NodeId; MAX_CONTACTS],
    /// 可见行数。
    rows_n: usize,
    /// 空态提示节点（Starred 档无收藏——None = 无在树；build_rows 先回收）。
    empty_hint: Option<NodeId>,
    /// 收藏态运行副本（Star 翻转面——v1 会话态，持久化挂终态）。
    stars: [bool; MAX_CONTACTS],
    /// 滚动内容总高（ScrollProps.content_height 真值）。
    content_h: u32,
    /// 当前滚动偏移（app 自管域——clamp [0, content_h − vp_h]）。
    offset: u32,
    /// 详情页节点（Some = 在栈/在过渡——行命中/Seg 门控）。
    detail_page: Option<NodeId>,
    /// 详情页当前联系人（种子索引）。
    detail_contact: Option<usize>,
    /// 详情页返回键（AppBar back glyph——app 内手势位）。
    detail_back: Option<NodeId>,
    /// 详情页 Star 按钮（label 随收藏态换文）。
    detail_star_btn: Option<NodeId>,
    /// 详情页底部瞬态行 Text（空文 = 隐藏）。
    detail_calling: Option<NodeId>,
    /// 瞬态行自撤期限（None = 空闲——帧循环节拍 2s）。
    calling_until: Option<u64>,
    /// 按压中行索引（Press 置 / Release·Cancel·DragStart 还原）。
    pressed_row: Option<usize>,
    /// 列表拖拽纵坐标（DragStart 置 / DragMove 累进 / DragEnd 清）。
    drag_y: Option<i32>,
}

/// 几何命中：坐标 → 可见行索引（`ui.bounds` 行卡界包含判定——Card
/// 子树全幅，行内任意节点命中都落本界；pattern 内部节点 id 不外露的
/// 补偿面；Click 无坐标面故走 Release 判定）。
fn row_at(ui: &mut UiMain, a: &App, x: u32, y: u32) -> Option<usize> {
    for i in 0..a.rows_n {
        if let Ok(b) = ui.bounds(a.row_cards[i]) {
            let (x, y) = (x as i64, y as i64);
            if x >= b.x as i64
                && y >= b.y as i64
                && x < b.x as i64 + b.w as i64
                && y < b.y as i64 + b.h as i64
            {
                return Some(i);
            }
        }
    }
    None
}

/// 行按压换底（ItemState 五态预混表单源——引擎 press_react 同形
/// set_props 面：Pressed = 头像衬底换 brand 20% 预混白；还原 = brand。
/// TextBuf 按种子首字母重建（引擎无 props 读面——确定性数据可重建）。
fn tint_row(ui: &mut UiMain, a: &App, row: usize, on: bool) {
    let contact = a.row_contact[row];
    let initial = [a.contacts[contact].name()[0]];
    let text = match TextBuf::new(&initial) {
        Ok(tb) => tb,
        Err(e) => {
            eprintln!("contacts: avatar rebuild err={e:?}");
            return;
        }
    };
    let bg = if on { state_color(ItemState::Pressed.bg()) } else { a.t.brand };
    let props = Props::Text(TextProps {
        style: TextStyle { fg: ON_ACCENT, bg: Some(bg), scale: FontSize::S32x48, px_size: 0 },
        text,
    });
    if let Err(e) = ui.set_props(a.row_avatar[row], props) {
        eprintln!("contacts: press tint err={e:?}");
    }
}

/// 滚动偏移累进（clamp 非负 + 不越尾——overscroll 无橡皮筋，v1 直钳）。
fn scroll_by(ui: &mut UiMain, a: &mut App, dy: i32) {
    let max_off = a.content_h.saturating_sub(a.vp_h);
    let next = (a.offset as i64 + dy as i64).clamp(0, max_off as i64) as u32;
    if next == a.offset {
        return;
    }
    a.offset = next;
    let props = Props::Scroll(ScrollProps { content_height: a.content_h, offset_y: a.offset });
    if let Err(e) = ui.set_props(a.scroll, props) {
        eprintln!("contacts: scroll set err={e:?}");
    }
}

/// 重建行集（初建/Seg 切档/详情返回三消费点——旧卡整子树 remove 后按
/// 当前过滤档重挂；Scroll content_height/a11y/偏移钳随行更新。
/// `reset_scroll`：true = 过滤切档回顶；false = 保留偏移（钳新域）。
fn build_rows(ui: &mut UiMain, a: &mut App, reset_scroll: bool) -> Result<(), UiError> {
    // 旧行整子树回收（remove 连带清 a11y/子槽——代数翻新悬空 id 无义；
    // 空态提示同回收——防残树占位打断新行序）。
    for i in 0..a.rows_n {
        ui.remove(a.row_cards[i])?;
    }
    a.rows_n = 0;
    a.pressed_row = None;
    if let Some(h) = a.empty_hint.take() {
        ui.remove(h)?;
    }

    let t = a.t;
    let mut n = 0usize;
    for idx in 0..a.contacts_n {
        let s = a.contacts[idx];
        if a.filter_starred && !a.stars[idx] {
            continue;
        }
        // — 行卡（pattern::list_item = Card(0, None) 薄别名——48vp 行、
        //   卡面/8vp 圆角/阴影 Card kind 自绘，零手拼）—
        let card = pattern::list_item(ui, a.content_col, &t)?;
        // 行内容：Row[首字母头像, 姓名列, 推位, 收藏星标]。
        let line = ui.add(
            card.content,
            vspec(
                ViewKind::Row,
                Props::Row(RowProps {
                    gap: 24,
                    w: None,
                    h: Some(pattern::LISTITEM_H),
                    cross: CrossAlign::Center,
                }),
            ),
        )?;
        // 首字母头像位（brand 衬底 + 首字母——「圆标」的 v1 方形降解，
        // 见报告差异清单）。
        let initial = [s.name()[0]];
        let avatar = ui.add(
            line,
            text_spec(ON_ACCENT, Some(t.brand), FontSize::S32x48, &initial)?,
        )?;
        // 姓名主行 + 号码次行。
        let labels = ui.add(
            line,
            vspec(
                ViewKind::Col,
                Props::Col(ColProps { gap: 4, w: None, h: None, cross: CrossAlign::Start }),
            ),
        )?;
        ui.add(labels, text_spec(t.font_primary, None, FontSize::S24x48, s.name())?)?;
        ui.add(labels, text_spec(t.font_secondary, None, FontSize::S16x32, s.phone())?)?;
        // 推位（估值定宽——星标右对齐；溢出折 0 无害）。
        let flex = a
            .vp_w
            .saturating_sub(2 * pattern::LISTITEM_PAD_X)
            .saturating_sub(48)
            .saturating_sub(NAME_COL_W)
            .saturating_sub(48);
        pattern::spacer(ui, line, flex, 1)?;
        // 收藏星标：系统符号包里的实心星与空心星（48 像素档），着墨色随态——已收藏
        // 用主色，未收藏用次级文字色。
        let (star_id, star_fg) = if a.stars[idx] {
            (pattern::icons::STAR, t.brand)
        } else {
            (pattern::icons::STAR_OUTLINE, t.font_secondary)
        };
        ui.add(
            line,
            vspec(
                ViewKind::Icon,
                Props::Icon(IconProps {
                    id: star_id,
                    fg: star_fg,
                    w: Some(48),
                    h: Some(48),
                }),
            ),
        )?;

        ui.set_a11y(card.node, ROLE_LIST_ITEM, s.name())?;
        a.row_cards[n] = card.node;
        a.row_contact[n] = idx;
        a.row_avatar[n] = avatar;
        n += 1;
    }
    a.rows_n = n;

    // 空态提示（Starred 档无收藏——诚实展示非空白；占一行高位）。
    if n == 0 {
        let hint = ui.add(
            a.content_col,
            text_spec(t.font_secondary, None, FontSize::S24x48, b"No starred contacts")?,
        )?;
        ui.set_a11y(hint, ROLE_TEXT, b"empty")?;
        a.empty_hint = Some(hint);
    }

    // content_height 精确记账：顶让位 + 行集（含缝）+ 尾留白。
    let rows_h = if n == 0 {
        pattern::LISTITEM_H
    } else {
        n as u32 * pattern::LISTITEM_H + n as u32 * ROW_GAP
    };
    a.content_h = a.chrome_h + TAIL_PAD + rows_h;
    a.offset = if reset_scroll {
        0
    } else {
        a.offset.min(a.content_h.saturating_sub(a.vp_h))
    };
    ui.set_props(
        a.scroll,
        Props::Scroll(ScrollProps { content_height: a.content_h, offset_y: a.offset }),
    )?;
    Ok(())
}

/// 详情页建树 + 入栈（行命中消费点）：Stack[不透明页底, 内容 Col]——
/// NavHost 滑入期覆盖底下列表页；内容 = AppBar(带返回) + 居中名片 +
/// 按钮行 + 底部瞬态行。Err = 容量/文本域违例 → fail 收口。
fn build_detail(ui: &mut UiMain, a: &mut App, contact: usize) -> Result<(), UiError> {
    let t = a.t;
    let s = a.contacts[contact];

    let page = pattern::stack(ui, a.nav_root)?;
    // 不透明页底（NavHost 滑入期页下内容不可透——pattern app_bar「面层
    // Rect」叠层语同款）。
    ui.add(page, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: t.bg_page, w: None, h: None, radius: 0 })))?;
    let body = ui.add(
        page,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps {
                gap: 0,
                w: Some(a.vp_w),
                h: Some(a.vp_h),
                cross: CrossAlign::Stretch,
            }),
        ),
    )?;

    // 顶栏（返回键 = app 内手势位——系统 back 链挂 3b；标题 = 姓名）。
    let bar = pattern::app_bar(ui, body, &t, s.name(), true)?;

    // 名片区（居中容器）：首字母头像 + 姓名 + 号码 + 按钮行。纵向账按密度算：三行
    // 文字各 48 像素高（S32x48 / S24x48 字格高，两档同值），按钮行高 = 引擎的
    // `geom().button_h`（紧凑 48、大档 144），缝 [`detail_gap`]（紧凑 24、大档 36）。
    // 大档：48×3 + 144 + 36×3 = 396；紧凑：48×3 + 48 + 24×3 = 264（= 改前写死的值）。
    // 上下两个推位把名片区放在应用栏与瞬态行之间的正中（余量折半，奇数像素归下推位）。
    let initial = [s.name()[0]];
    let g = ui.geom();
    let gap = detail_gap(a.big);
    let line_h = FontSize::S32x48.cell_h() as u32; // = S24x48 字格高 = 48
    let center_h = line_h * 3 + g.button_h + gap * 3;
    let pad = a
        .vp_h
        .saturating_sub(pattern::TOPBAR_H)
        .saturating_sub(center_h)
        .saturating_sub(STRIP_H)
        / 2; // 窄窗防御：饱和折 0（内容顶格贴底，无下溢 panic）
    pattern::spacer(ui, body, 1, pad)?;
    let center = ui.add(
        body,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps {
                gap,
                w: Some(a.vp_w),
                h: None,
                cross: CrossAlign::Center,
            }),
        ),
    )?;
    let avatar = ui.add(center, text_spec(ON_ACCENT, Some(t.brand), FontSize::S32x48, &initial)?)?;
    let name = ui.add(center, text_spec(t.font_primary, None, FontSize::S32x48, s.name())?)?;
    let phone = ui.add(center, text_spec(t.font_secondary, None, FontSize::S24x48, s.phone())?)?;
    // 按钮行：两枚 Button kind 并排居中（Col cross=Center），缝 48（两档同值——大档
    // 是 16vp，任务下限 48）。行高随组件：紧凑 48、大档 144。行宽随标签实宽：大档
    // Call 192 + 48 + Unstar 226 = 466（Star 态 432）≤ 视口宽 1080；紧凑 64 + 48 + 76 = 188。
    let buttons = ui.add(
        center,
        vspec(
            ViewKind::Row,
            Props::Row(RowProps { gap: 48, w: None, h: None, cross: CrossAlign::Center }),
        ),
    )?;
    let call = ui.add(
        buttons,
        vspec(
            ViewKind::Button,
            Props::Button(ButtonProps {
                label: TextBuf::new(b"Call")?,
                style: ButtonStyle::Filled,
                on_tap: EV_CALL,
            }),
        ),
    )?;
    let star_label: &[u8] = if a.stars[contact] { b"Unstar" } else { b"Star" };
    let star = ui.add(
        buttons,
        vspec(
            ViewKind::Button,
            Props::Button(ButtonProps {
                label: TextBuf::new(star_label)?,
                style: ButtonStyle::Outlined,
                on_tap: EV_STAR,
            }),
        ),
    )?;

    // 尾部推位 + 底部瞬态行（居中容器内 Text 内在宽居中；空文 = 隐藏，
    // 预留带钉页底）。
    let tail = a
        .vp_h
        .saturating_sub(pattern::TOPBAR_H)
        .saturating_sub(pad)
        .saturating_sub(center_h)
        .saturating_sub(STRIP_H);
    pattern::spacer(ui, body, 1, tail)?;
    let strip_col = ui.add(
        body,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps { gap: 0, w: Some(a.vp_w), h: None, cross: CrossAlign::Center }),
        ),
    )?;
    let calling = ui.add(
        strip_col,
        text_spec(ON_ACCENT, Some(t.brand), FontSize::S24x48, b"")?,
    )?;

    // a11y（表帽 32 内——行 10 + 铬 4 + 详情 5 ≈ 19）。
    ui.set_a11y(avatar, ROLE_TEXT, s.name())?;
    ui.set_a11y(name, ROLE_TEXT, s.name())?;
    ui.set_a11y(phone, ROLE_TEXT, s.phone())?;
    ui.set_a11y(call, ROLE_BUTTON, b"call")?;
    ui.set_a11y(star, ROLE_BUTTON, b"star")?;

    // Button 按压反馈 = 引擎 PressedVis 查表（press_map 两枚登记——
    // widget 件视觉单源在 paint 面）。
    ui.set_press_map(&[(call, call), (star, star)])?;

    // 入栈（页已挂 nav_root 下 = z 顶）+ 300ms 滑入起拍。
    a.nav.push(ui, page)?;
    a.detail_page = Some(page);
    a.detail_contact = Some(contact);
    a.detail_back = bar.back;
    a.detail_star_btn = Some(star);
    a.detail_calling = Some(calling);
    a.calling_until = None;
    Ok(())
}

/// 建树总装（main 一次调用）：NavHost 挂根 → 列表页 Stack[滚动层,
/// 铬层]（铬层后画盖上 = Scroll v1 无 clip 的滚动溢出遮盖面——行滑入
/// 铬区被不透明铬底掩没）→ 行集。`big` = 显示档位（详情页纵向缝按它取；
/// 组件密度由 main 在建树前按同一档位设进引擎）。Err = 容量/文本域违例 fail 收口。
fn build_all(ui: &mut UiMain, big: bool) -> Result<App, UiError> {
    let (vp_w, vp_h) = ui.viewport();
    let t = Tokens::pick(Theme::Light);
    let chrome_h = pattern::TOPBAR_H + pattern::SEG_BAR_H;
    let root = ui.root();
    let mut nav = NavHost::new();
    let nav_root = nav.attach(ui, root)?;

    // 列表页 stack（常驻底页——不 push：depth 0 = 根语义）。
    let page = pattern::stack(ui, nav_root)?;
    // 滚动层（Scroll kind——Stack `_` 摆位吃满页 = 视口帽；内容 Col 顶
    // 让位 chrome_h，行卡随 offset 上移滑入铬层之下）。
    let scroll = ui.add(
        page,
        vspec(
            ViewKind::Scroll,
            Props::Scroll(ScrollProps { content_height: 0, offset_y: 0 }),
        ),
    )?;
    let content_col = ui.add(
        scroll,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps {
                gap: ROW_GAP,
                w: Some(vp_w),
                h: None,
                cross: CrossAlign::Stretch,
            }),
        ),
    )?;
    pattern::spacer(ui, content_col, 1, chrome_h)?;
    // 铬层（AppBar + Seg——后画 = 遮盖滚动溢出；缝 0 防露缝）。
    let chrome = ui.add(
        page,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps {
                gap: 0,
                w: Some(vp_w),
                h: None,
                cross: CrossAlign::Stretch,
            }),
        ),
    )?;
    let _bar = pattern::app_bar(ui, chrome, &t, b"Contacts", false)?; // 根页无返回键
    let seg = pattern::seg(ui, chrome, &t, &[b"All", b"Starred"], 0)?;

    // 行表占位 NodeId（NodeId 构造子 pub(crate)——外部 crate 不能字面
    // 构造；root() 幂等取真节点充占位，rows_n=0 保证占位值永不被读，
    // build_rows 即全量覆写）。
    let ph = ui.root();
    let (contacts, contacts_n) = load_contacts();
    let mut stars = [false; MAX_CONTACTS];
    for i in 0..contacts_n { stars[i] = contacts[i].star; }
    let mut a = App {
        t,
        vp_w,
        vp_h,
        big,
        chrome_h,
        nav,
        nav_root,
        scroll,
        content_col,
        seg,
        filter_starred: false,
        contacts,
        contacts_n,
        row_cards: [ph; MAX_CONTACTS],
        row_contact: [0; MAX_CONTACTS],
        row_avatar: [ph; MAX_CONTACTS],
        rows_n: 0,
        empty_hint: None,
        stars,
        content_h: 0,
        offset: 0,
        detail_page: None,
        detail_contact: None,
        detail_back: None,
        detail_star_btn: None,
        detail_calling: None,
        calling_until: None,
        pressed_row: None,
        drag_y: None,
    };
    build_rows(ui, &mut a, true)?;
    Ok(a)
}

app_entry!("bin/contacts", app);

/// 入口：`app_entry!` 已埋 crt0 锚点、锁跳板并校验 `argv[0]`；开窗到帧缓冲的 GUI 运行时
/// 由 `berry_sdk::gui::session` 收编（十维 S1），本函数只剩页面装配。
fn app(_ctx: &berry_sdk::AppContext) -> std::process::ExitCode {
    // 页面是浅底：按页底色亮度报深墨（位域映射单源在 session::bar_ink_bits）。
    let ink = session::bar_ink_bits(pattern::ink_style_for(Tokens::pick(Theme::Light).bg_page));
    let mut gui = match Gui::open_edge_to_edge(ink) {
        Ok(g) => g,
        Err(e) => fail(e.as_str()),
    };
    eprintln!(
        "contacts: wm v={} {}x{} input={}",
        gui.wm_version(),
        gui.disp().0,
        gui.disp().1,
        gui.input_alive() as u8
    );
    {
        let (ex, ey, ew, eh) = gui.eff();
        eprintln!("contacts: window wid={} eff={}x{}+{}+{}", gui.wid(), ew, eh, ex, ey);
    }

    // —— UI arena 堆置（settings 同形：UiMain 构造中间体 LTO 后部分落
    //    栈 ~29KB——8 页栈穿先例，Box::leak = 常驻无回收语义）。
    // 视口 = 窗的有效矩形（裁决 S4：应用在有效矩形里排版与命中，指针坐标是窗内坐标）。
    let (vw, vh) = gui.viewport();
    // 显示档位判据在密度不变量上表达（「密度 ≥ 2」，与 guiproto 的 big_tier 同式；R2 不给二值档位开口子）。
    let big = {
        let d = gui.display_density();
        d.num as u32 >= d.den as u32 * 2
    };
    let ui: &'static mut UiMain =
        Box::leak(Box::new(UiMain::new(vw, vh)));
    // 系统栏与安全区契约（2026-12-03）：铺到边建窗，系统下发的四边安全区交给界面库——根的子
    // 默认让开安全区（页面排在状态栏之下、导航带之上），页面底色经整帧清屏铺到两条带背后。
    // 本应用不硬编码带像素；帧缓冲保持整屏尺寸与整屏坐标系。
    let ins = gui.insets();
    ui.set_insets(berry_ui::Insets {
        top: ins.status_top as u32,
        right: ins.cutout_right as u32,
        bottom: ins.nav_bottom as u32,
        left: ins.cutout_left as u32,
    });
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
            eprintln!("contacts: vector font ok bytes={}", bytes.len());
        } else {
            eprintln!("contacts: vector font bad");
        }
    }
    // 手指闲散与组件密度都按显示档位取（视口是内容带，不拿它判档）：大档闲散 24 像素、
    // 密度 3（1080×1920 = 360×640vp @3x：详情页两枚 Button 高 144、Call 192 宽、Unstar
    // 226 宽、标签 S24x48）；紧凑档 8 像素、密度 1（老行为零漂移）。密度必须早于
    // build_all 设——改值 = 全树重排 + 整帧。
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(big));
    // 圆角系数属于全局界面样式，取窗口管理器下发的那一份（主题圆角的唯一出口）。
    ui.set_radius_scale(gui.style().radius_permille);
    ui.set_density(gui.density());
    // 系统符号包在位（拉起方和字库装在同一枚只读 VMO 里映进本进程）就装上——应用栏
    // 返回键与收藏星标这些约定图标号的符号由它供给，应用自带不了、也不必自带像素面。
    if let Some(pack) = symbol_pack() {
        let _ = ui.set_symbol_pack(pack);
    }

    // —— 建树（Err = 容量/文本域违例 → fail 收口）。
    let mut a = match build_all(ui, big) {
        Ok(a) => a,
        Err(e) => fail(&format!("build err={e:?}")),
    };
    eprintln!("contacts: records n={} [appdata]", a.contacts_n);
    eprintln!("contacts: outsider MMS {} [appdata]", if outsider_mms_is_hidden() { "not found" } else { "visible" });

    // —— 帧循环（常驻义务——永不返回）。
    run(&mut gui, ui, &mut a)
}

/// 帧循环 + 输入 + 事件消费（settings 食谱 + 三增量：Msg 双面消费
///（行命中/拖拽滚动/Seg/返回）、NavHost tick + take_popped、瞬态行
/// 节拍自撤）。
fn run(gui: &mut Gui, ui: &'static mut UiMain, a: &mut App) -> ! {
    // —— glyph scratch 堆置（DisplayList 'a 钉调用方 scratch）。
    // 矢量文字的字形存储区与落笔清单：字形蒙版跨帧留在存储区里（进程里的一块静态区，
    // 写到哪一页才提交哪一页），文字再多也不退点阵。取不到存储区（进程里已经发过一次）
    // 是空片，文字退回整段并图；引擎没装时两片都用不上，文字走点阵。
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
    let boot_density = gui.density(); // 起机时的显示密度：界面样式的密度与它不同，本应用的版式就跟不上了
    let mut restyle_exit = false; // 显示密度变了：收起期间退出，下次打开按新密度建页
    let mut force_full = false; // 露出后的第一帧要整帧（收起期间帧缓冲没被提交过）
    let mut calling_buf = [0u8; 64]; // 瞬态行字节 scratch

    loop {
        let t_now = now();

        // —— 窗在场核对（契约 C4/C6）：窗被系统销掉（主页键、被新应用顶下、wmd 兜底）
        //    即停帧退出，不再往屏上提交；返回键一到自己关（裁决 S1）。
        let polled = match gui.poll(t_now) {
            Ok(p) => p,
            Err(e) => fail(e.as_str()),
        };
        match polled {
            // 安全区在运行期变了（换导航方式、系统栏增减）：交给界面库重排并整帧重画。
            Poll::Alive => {
                if let Some(ins) = gui.take_insets() {
                    ui.set_insets(berry_ui::Insets {
                        top: ins.status_top as u32,
                        right: ins.cutout_right as u32,
                        bottom: ins.nav_bottom as u32,
                        left: ins.cutout_left as u32,
                    });
                    ui.wake(now());
                }
            }
            // 系统返回键（2026-12-05 返回层级）：在详情页就退回列表——与屏上的返回钮同一条路（`nav.pop`），
            // 告诉窗口管理器这一次返回消费了、窗不动；在列表页才整件退出：销自己的窗、以 0 退出。
            Poll::Back => {
                if a.detail_page.is_some() && a.nav.pop(ui) {
                    gui.back_handled();
                    ui.wake(now());
                } else {
                    eprintln!("contacts: back, closing");
                    gui.destroy();
                    exit(EXIT_WINDOW_GONE);
                }
            }
            // 收起（主页键、被新应用顶下）：停帧驻留、不退出——窗与进程留在后台，等露出。
            // 收起期间不跑帧循环：只等属主事件通道（露出、表变更）或一秒的兜底拍，回循环顶
            // 再查表。
            Poll::Hidden => {
                if restyle_exit {
                    gui.destroy();
                    exit(EXIT_WINDOW_GONE);
                }
                if let Err(wst) = gui.wait_hidden(now() + CHECK_PERIOD_NS) {
                    fail(&format!("wait hidden err={wst}"));
                }
                continue;
            }
            // 露出：整帧重画（damage 清空后 wake 置 FULL；提交也按整帧走）。
            Poll::Shown => {
                force_full = true;
                let _ = ui.drain_damage();
                ui.wake(now());
            }
            Poll::Gone => {
                eprintln!("contacts: window gone (destroyed by system), exiting");
                exit(EXIT_WINDOW_GONE);
            }
            // 有效矩形在运行期变了（系统层窗增减）：视口与渲染原点建窗后冻结，照旧提交
            // 就是错位的帧——打诊断行、销窗、以失败码退出（svcmgr 转 exit 行与尾部，失败看得见）。
            // 界面样式变更（窗口管理器广播）。圆角系数只影响落笔，当场跟。显示密度牵动版式——本应用的版式是
            // 手算坐标，就地重排不了：密度变了就在收起时退出，下次打开按新密度建页。主题档与字号比例本应用还不认（建树时取的是自己的色板与四档
            // 字号），不设——界面 SDK 阶段三迁到布局容器之后改成就地重排。
            Poll::Style(style) => {
                ui.set_radius_scale(style.radius_permille);
                if style.density() != boot_density {
                    restyle_exit = true;
                }
            }
            // 状态栏轻点回顶：本应用没有可回顶的主滚动视图，无事可做。
            Poll::ScrollTop => {}
            Poll::Moved(g) => {
                eprintln!("contacts: window geometry moved to {g:?} (viewport frozen), exiting");
                gui.destroy();
                exit(EXIT_FAIL);
            }
        }

        // —— 真实输入：收上一轮 INPUT_POLL 应答（事件逐条入引擎）并挂下一轮；键盘帧本应用不收。
        //    收发与解码在 berry-sdk::gui::session，这里只认已分注的事件与判读结果。
        let input = gui.poll_input(|item| match item {
            InputItem::Pointer { phase, pointer_id, x, y, ts_ns, buttons, pressure } => {
                let pe = berry_ui::hit::PtrEvent::from_wire(phase, pointer_id, x, y, ts_ns, buttons, pressure);
                if let Err(e) = ui.push_pointer(pe) {
                    eprintln!("contacts: input push err={e:?}");
                }
            }
            InputItem::Key { .. } => {}
        });
        match input {
            InputPoll::Events => ui.wake(now()),
            InputPoll::Again | InputPoll::Pending | InputPoll::NotArmed => {}
            InputPoll::Status(st) => eprintln!("contacts: input poll st={st}"),
            InputPoll::BadLen(nb) => eprintln!("contacts: input poll rep bad len={nb}"),
            InputPoll::Dead => eprintln!("contacts: input face lost（静态页续活）"),
            InputPoll::CloseFailed => fail("handle close"),
        }

        // —— 输入泵（referee + 重采样 + widget_react/press_react 同拍）
        //    + **Msg 双面消费**（settings 丢弃面在此展开）：行命中 =
        //    Release 几何判定（Click 无坐标面）；拖拽 = 列表滚动；
        //    Seg/返回 = Click 锚判定。
        // 重采样目标取当前时刻（`pump_input_at`——规则 15：不喂上一帧的 expected，拖跟预测才在）。
        let msgs = ui.pump_input_at(t_now);
        for m in msgs.iter() {
            match *m {
                Msg::Press { x, y, .. } => {
                    // 行按压反馈（ItemState 五态换底——根页列表域）。
                    if a.detail_page.is_none() && y >= a.chrome_h {
                        if let Some(r) = row_at(ui, a, x, y) {
                            tint_row(ui, a, r, true);
                            a.pressed_row = Some(r);
                        }
                    }
                }
                Msg::Release { x, y, .. } => {
                    if let Some(r) = a.pressed_row.take() {
                        tint_row(ui, a, r, false);
                    }
                    // 行命中 → 详情入栈（非拖 up 路径——Release 与 Click
                    // 同拍成对，几何面在 Release）。
                    if a.detail_page.is_none() && y >= a.chrome_h {
                        if let Some(r) = row_at(ui, a, x, y) {
                            let contact = a.row_contact[r];
                            match build_detail(ui, a, contact) {
                                Ok(()) => ui.wake(now()),
                                Err(e) => fail(&format!("detail build err={e:?}")),
                            }
                        }
                    }
                }
                Msg::Cancel { .. } => {
                    if let Some(r) = a.pressed_row.take() {
                        tint_row(ui, a, r, false);
                    }
                    a.drag_y = None;
                }
                Msg::DragStart { y, .. } => {
                    // 拖起 = 按压视觉还原（拖路径无 Release——补还原面）。
                    if let Some(r) = a.pressed_row.take() {
                        tint_row(ui, a, r, false);
                    }
                    a.drag_y = None;
                    if a.detail_page.is_none() && y >= a.chrome_h {
                        a.drag_y = Some(y as i32);
                    }
                }
                Msg::DragMove { y, .. } => {
                    if let Some(ly) = a.drag_y {
                        let dy = ly - y as i32;
                        if dy != 0 {
                            scroll_by(ui, a, dy);
                            a.drag_y = Some(y as i32);
                            ui.wake(now());
                        }
                    }
                }
                Msg::DragEnd { .. } => {
                    a.drag_y = None;
                }
                Msg::Click { node } => {
                    // 详情页返回键（app 内手势位——系统 back 链挂 3b）。
                    if a.detail_page.is_some() && a.detail_back == Some(node) {
                        if a.nav.pop(ui) {
                            ui.wake(now());
                        }
                    }
                    // Seg 过滤切档（根页）。
                    if a.detail_page.is_none() {
                        if let Some(i) = a.seg.hit(node) {
                            let want = i == 1;
                            if want != a.filter_starred {
                                a.filter_starred = want;
                                a.seg.set_active(ui, i);
                                if let Err(e) = build_rows(ui, a, true) {
                                    fail(&format!("rows rebuild err={e:?}"));
                                }
                                ui.wake(now());
                            }
                        }
                    }
                }
                Msg::DoubleClick { .. } | Msg::LongPress { .. } => {
                    // 双击/长按（总攻批 2 引擎扩域 add-only）：v1 通讯录无
                    // 消费面——Click 照产已覆盖既有行为，语义面忽略。
                }
            }
        }

        // —— NavHost 推拉动画步进（在途 → 每帧推进 + 保活）。
        if a.nav.tick(ui, t_now) {
            ui.wake(t_now);
        }
        // —— 出栈完结页移交 remove + 行集刷新（星标态回显；保留滚动位）。
        if let Some(node) = a.nav.take_popped() {
            if let Err(e) = ui.remove(node) {
                fail(&format!("detail remove err={e:?}"));
            }
            a.detail_page = None;
            a.detail_contact = None;
            a.detail_back = None;
            a.detail_star_btn = None;
            a.detail_calling = None;
            a.calling_until = None;
            if let Err(e) = build_rows(ui, a, false) {
                fail(&format!("rows rebuild err={e:?}"));
            }
            ui.wake(t_now);
        }

        // —— 组件事件消费（Button on_tap——引擎 widget_react 已发，此处
        //    纯 app 面）：Call → 瞬态行 2s；Star → 收藏翻转 + 按钮换文。
        let evs = ui.take_events();
        for ev in evs.iter() {
            match ev.event {
                EV_CALL => {
                    if let (Some(text_node), Some(c)) = (a.detail_calling, a.detail_contact) {
                        let len = calling_bytes(a.contacts[c].name(), &mut calling_buf);
                        if let Err(e) = ui.set_text(text_node, &calling_buf[..len]) {
                            eprintln!("contacts: calling set err={e:?}");
                        }
                        a.calling_until = Some(now() + CALLING_NS);
                        ui.wake(now());
                    }
                }
                EV_STAR => {
                    if let Some(c) = a.detail_contact {
                        a.stars[c] = !a.stars[c];
                        a.contacts[c].star = a.stars[c];
                        if let Err(e) = save_contacts(&a.contacts, a.contacts_n) {
                            eprintln!("contacts: private write {e:?}");
                        }
                        if let Some(btn) = a.detail_star_btn {
                            let label: &[u8] = if a.stars[c] { b"Unstar" } else { b"Star" };
                            let text = match TextBuf::new(label) {
                                Ok(tb) => tb,
                                Err(e) => {
                                    eprintln!("contacts: star label err={e:?}");
                                    continue;
                                }
                            };
                            let props = Props::Button(ButtonProps {
                                label: text,
                                style: ButtonStyle::Outlined,
                                on_tap: EV_STAR,
                            });
                            if let Err(e) = ui.set_props(btn, props) {
                                eprintln!("contacts: star set err={e:?}");
                            }
                        }
                        ui.wake(now());
                    }
                }
                _ => {}
            }
        }

        // —— 瞬态行节拍自撤（Toast 2s 驻留的帧循环驱动面）。
        if let Some(dl) = a.calling_until {
            if t_now >= dl {
                a.calling_until = None;
                if let Some(text_node) = a.detail_calling {
                    if let Err(e) = ui.set_text(text_node, b"") {
                        eprintln!("contacts: calling clear err={e:?}");
                    }
                }
                ui.wake(t_now);
            }
        }

        // —— 渲染（damage 空集零提交——跳过帧零 RPC）。
        let mut enc = CommandEncoder::new();
        let out = ui.render_text_frame(t_now, scratch, berry_ui::TextScratch { bytes: text_bytes, glyphs: text_records }, &mut enc);
        // 文字引擎在位却退回点阵的段数变了就出声（现役进程里恒为零）。
        if ui.text_tally().fallbacks != text_fb {
            text_fb = ui.text_tally().fallbacks;
            eprintln!("contacts: text bitmap fallback n={}", text_fb);
        }
        if out.drew {
            let dmg = out.damage;
            // K>0 xor FULL 立法兜底：count==0 非空集视同整帧。
            let full = force_full || dmg.full || dmg.count == 0;
            force_full = false;
            let pass = if full {
                PassDescriptor::clear(CLEAR_BG.r, CLEAR_BG.g, CLEAR_BG.b)
            } else {
                // 增量帧：Load+Store + K 矩形并集包络。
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

            // SUBMIT：fresh READ dup 别名随行（send 即 take；TRANSFER 保位）。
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
                done.presented_ns,
                done.status,
                done.credits,
            );

            if let Err(e) = gui.release() {
                fail(&format!("release {}", e.as_str()));
            }

            presented += 1;
            if presented == 1 {
                println!("contacts: first frame [appdata]");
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
        if let Some(dl) = a.calling_until {
            deadline = deadline.min(dl);
        }
        if let Err(e) = gui.wait(deadline) {
            fail(&format!("wait {}", e.as_str()));
        }
    }
}
