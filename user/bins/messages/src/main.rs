//! messages —— 波 4 第六件真 GUI 应用（MMS appstub 秒退壳的翻新；
//! .agents/plans/2026-11-15-波4预制应用翻新实施设计.md §2.6、worktree 根
//! W4-RECON.md §四 MMS 行）。
//!
//! **使命**（v1 四件）：
//! - 会话列表页：AppBar(title=Messages) + Scroll[List]（
//!   `pattern::list_item` 行 = 首字母头像位 + 名 + 末条摘要 + Draft
//!   角标）——条目按压 push 会话页；
//! - 会话页：气泡列（**Card 变体**——`pattern::card` 行卡：对方左 /
//!   Me 右分侧 + Me 侧 Sent→Delivered 状态次行）+ 输入区；
//! - 输入 = 键盘敲字进草稿框（键盘帧经 `Ui::key_input` 落进焦点输入框，
//!   回车发送）加快捷短语 `pattern::chip` 点选（选中一枚即替换草稿；在
//!   短语上再敲一个字，那枚片就让位——草稿不再是它）；草稿随会话暂存
//!   （退出会话再进来还在，列表页出 Draft 角标）；
//! - Send → 气泡入列（Me 侧）+ 瞬态行反馈（Sending→Sent→Delivered
//!   帧循环节拍驱动）+ 对端本地节拍模拟回复（无 modem 仅 UI 反馈，
//!   诚实标注 Me/对方侧别）。
//!
//! **零手拼铁律**（W4-RECON §二/§五）：条目/气泡一律 `pattern::card`
//! （Card kind 自绘卡面/阴影，8vp 圆角单源；`list_item` = Card(0,None)
//! 薄别名）；骨架一律 pattern 配方（app_bar/stack/spacer/divider）；
//! 按压反馈单源 = `pattern::ItemState` 五态预混表（主树等价面——RECON
//! §二末段裁定「用 ItemState 面」；行按压 = app 侧按 press_react 同形
//! set_props 换底，色值零字面量）+ Button/Chip kind 引擎面（Button 走
//! press_map/PressedVis 查表；Chip selected 色变 = kind 自绘）；文案全
//! ASCII（HD 档 95 字模域）；本 crate 禁手写 Rect 拼卡/press 遮罩字面
//! 量。页底/面层 Rect 仅用于 pattern 叠层语（app_bar 面层同款——非卡片
//! 拼装）。
//!
//! **链形态** = settings/contacts 镜像（9035af061 先例；berry-launcher
//! 同源食谱）：wm_cli_h() 门控（0 = GUI 通道未授权 → 单行诊断 + 非零退出
//! 常驻，不秒退）→ WM_GETINFO 几何 → present GETINFO 轻断言 → 帧缓冲
//! VMO 三连（create/commit/map @ FRAME_VA）→ 三态停帧 + SUBMIT →
//! FRAME_CALLBACK → RELEASE 严格内联串行 + vote 票面变化才发。输入 =
//! input_h() INPUT_POLL 批拉 → push_pointer → pump_input（手势 referee
//! + widget_react 同拍）→ Msg/组件事件双面消费。会话页 NavHost 值面
//! 页序自管（contacts 同形：返回 = app 内 AppBar 返回 glyph 手势位，
//! 无系统 back 链——3b 依赖）。
//!
//! **v1 降解面**（3b 未落——完整清单见 W4-IMPL-MMS.md）：
//! - 无 berry-appshell（rpc/pump/scene/icons/conf 五模块）——RPC 半程
//!   手拼 + 自管帧循环照 settings v0 形；
//! - 无 softimed——没有触屏软键盘（键盘帧来自硬件键盘，触屏上敲不进
//!   字）；无 ime_wanted 焦点环接线（点按置焦 = 引擎 Input 焦点环近似）；
//! - 无 appshell::conf/MMS.JSN——会话/消息/草稿 v1 内存态（种子内置，
//!   退出即弃；持久化挂终态）；
//! - 无 wm back 路由——会话返回走 app 内 glyph（系统 back 链挂 3b）；
//! - 退出形态照先例：无退出路径（fail = eprintln + 非零退出；崩溃监督归
//!   svcmgr app_supervise 域）。
//!
//! **输出面**：manifest console=false → stdout 走 svcmgr 私有对；首帧
//! 呈现回执一行 `mms: first frame`（诊断面，非串口标记）。

use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos, Rect as GfxRect};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_sdk::app_entry;
use berry_sdk::gui::session::{self, font_bytes, symbol_pack, text_arena, Gui, InputPoll, VoteHint, CHECK_PERIOD_NS, EXIT_FAIL, EXIT_WINDOW_GONE};
use berry_sdk::gui::session::{exit, now, Poll};
use berry_sdk::storage::{Storage, StorageErr};
use berry_sdk::gui::InputItem;
use berry_ui::desc::{
    ButtonProps, ButtonStyle, ChipProps, ColProps, InputKind, InputProps, Props, RectProps,
    RowProps, ScrollProps, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec,
};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{self, ItemState, NavHost};
use berry_ui::text_edit::KeyAct;
use berry_ui::theme::{self, Theme, Tokens};
use berry_ui::{
    Msg, NodeId, ProportionalTextMetrics, UiError, UiMain, ROLE_BUTTON,
    ROLE_LIST_ITEM,
};


/// 默认 vsync 周期（60Hz；present GETINFO 无周期域——S2 食谱默认）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（S1 判词：Idle 相撤定时器 → 10s 周期兜底醒）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// glyph scratch 容量（堆置——paint 对超容 run 截断尾字形，视觉面非
/// 正确性面；scratch 为**全帧共享游标**（paint.rs 互斥子片切分），会话
/// 页全帧最坏 = 16 气泡 ×26 字 + 16 状态行 ×9 字 + 输入区/铬层 ~80 +
/// nav 过渡期下列表页 ~90 ≈ 750——1024 富余；settings/contacts 256 档
/// 对本页气泡列不够）。
const SCRATCH_GLYPHS: usize = 1024;

/// 整帧清屏底色 = 页面底 token 单源（light 档 BG_PAGE；卡片白面/文本
/// 全部叠画其上——theme.rs 唯一归属，本文件零清屏色值字面量）。
const CLEAR_BG: Color = theme::BG_PAGE;

/// 强调底上的前景字色（pattern.rs 私有 const `ON_ACCENT` 按值镜像并
/// 注明单源——contacts 同款镜像先例；theme OnPrimary 档收编后随迁）。
const ON_ACCENT: Color = Color { r: 255, g: 255, b: 255 };

// —— 节拍（发送瞬态行反馈 + 对端模拟回复 + hint 自撤；帧循环 deadline
//    三源取早驱动）——
/// 发送 → Sent（1.2s 节拍）。
const SENDING_NS: u64 = 1_200_000_000;
/// Sent → Delivered（再 1.8s——累计 3s 走完瞬态反馈）。
const SENT_NS: u64 = 1_800_000_000;
/// 对端本地模拟回复节拍（设计稿 §2.6「对端回复 v1 = 本地节拍模拟」）。
const REPLY_NS: u64 = 4_500_000_000;
/// 输入区 hint 瞬态行驻留（contacts Calling 瞬态行同拍 2s）。
const HINT_NS: u64 = 2 * 1_000_000_000;

// —— 几何（px @3x；pattern 公开常量直引，私有常量按值镜像注明单源）——
/// 气泡行间缝（会话内容 Col gap）。
const ROW_GAP: u32 = 12;
/// 气泡行步进高（Card kind 行高 + 缝；contacts 行高近似口径同款）。
const ROW_STRIDE: u32 = pattern::LISTITEM_H + ROW_GAP;
/// 气泡左右页边留白（对方左贴 / Me 右贴的呼吸位）。
const GUTTER: u32 = 24;
/// 气泡最小宽（卡内衬 96 + 8 字位起步——「OK」短档不塌细条）。
const MIN_BUBBLE_W: u32 = pattern::LISTITEM_PAD_X * 2 + 8 * 24;
/// 气泡正文档字格宽（S24x48 = 24px/字——bubble_w 估值单源）。
const MSG_CW: u32 = 24;
/// 状态行档字格宽（S16x32 = 16px/字）。
const ST_CW: u32 = 16;
/// 状态行最长文案「Delivered」9 字。
const ST_CHARS: u32 = 9;
/// 滚动尾留白（Scroll 内容尾部呼吸位）。
const TAIL_PAD: u32 = 24;
/// 会话页内容顶让位（AppBar 高 + 8 呼吸）。
const TOP_PAD: u32 = pattern::TOPBAR_H + 8;
/// 列表页顶让位（AppBar 高）。
const LIST_TOP_PAD: u32 = pattern::TOPBAR_H;

// —— 输入区几何：留白按 vp 给、随密度放大（`berry_ui::vp`）；组件 kind（短语
//    片 Chip、草稿框 Input、Send 按钮）的内在尺寸经 `ui.geom()` 取——单源在
//    berry-ui，这里不镜像。整块的高度与短语片的装箱行数在建树时算
//    （[`input_geom`]），滚动层尾让位 / 铬层推位 / 拖拽门共用那一个真值。
//    密度 1（紧凑档）时留白等于原来的 1 倍像素常量（12 / 16），外加左右各 16。
/// 输入区左右留白（vp）。
const SIDE_VP: u32 = 16;
/// 输入区纵向呼吸位（vp）。
const PAD_V_VP: u32 = 12;
/// 短语片行内缝（vp）。
const CHIP_GAP_VP: u32 = 16;
/// 短语片装箱换行后的行间距（vp）。
const CHIP_ROW_GAP_VP: u32 = 8;
/// 输入行缝（Input → 弹性推位 → Send；vp）。
const DRAFT_GAP_VP: u32 = 16;

/// 输入区几何（`build_chat` 建树时按密度与视口宽算出）。
#[derive(Debug, Clone, Copy)]
struct InputGeom {
    /// 输入区总高：分隔线（厚度 = 密度）+ 上下留白 + hint 行 + 短语片各行 + 输入行。
    area_h: u32,
    /// 左右留白（px）。
    side: u32,
    /// 上下留白（px）。
    pad_v: u32,
    /// hint 行高（px）。
    hint_h: u32,
    /// hint 字号。
    hint_font: FontSize,
    /// 短语片行内缝（px）。
    chip_gap: u32,
    /// 短语片行间距（px）。
    chip_row_gap: u32,
    /// 短语片装箱结果：前 `chip_row_n` 项有效，每项是一行的短语索引区间 [s, e)。
    chip_rows: [(usize, usize); PHRASES.len()],
    /// 装箱行数。
    chip_row_n: usize,
    /// 短语片高（px）。
    chip_h: u32,
    /// 输入行高（= 草稿框 Input 的内在高）。
    draft_h: u32,
    /// 输入行缝（px）。
    draft_gap: u32,
}

/// 按密度与视口宽算输入区几何。短语片按实测宽（标签宽 + 片留白，与引擎量
/// Chip 内在宽同式）贪心装箱，一行装不下就换行——密度 3 时七枚片一行放不下
/// （合计约 1600 像素），装成两到三行。
fn input_geom(ui: &UiMain, vp_w: u32) -> InputGeom {
    let d = ui.density();
    let g = ui.geom();
    let side = berry_ui::vp(SIDE_VP, d);
    let chip_gap = berry_ui::vp(CHIP_GAP_VP, d);
    // 密度 1 维持原来的 S16x32 瞬态行；密度 2 起跟组件标签同档。
    let hint_font = if d >= berry_ui::Density::TWO { g.label } else { FontSize::S16x32 };
    let hint_h = hint_font.cell_h() as u32;
    let avail = vp_w.saturating_sub(2 * side);
    let mut rows = [(0usize, 0usize); PHRASES.len()];
    let (mut row_n, mut row_w) = (0usize, 0u32);
    for (i, p) in PHRASES.iter().enumerate() {
        let w = ui.text_width_px(p, g.label).saturating_add(g.chip_pad_x);
        let fresh = row_n == 0 || row_w.saturating_add(chip_gap).saturating_add(w) > avail;
        if fresh {
            rows[row_n] = (i, i + 1);
            row_n += 1;
            row_w = w;
        } else {
            rows[row_n - 1].1 = i + 1;
            row_w += chip_gap + w;
        }
    }
    let chip_row_gap = berry_ui::vp(CHIP_ROW_GAP_VP, d);
    let chips_h = (row_n as u32).saturating_mul(g.chip_h) + (row_n.saturating_sub(1) as u32) * chip_row_gap;
    let pad_v = berry_ui::vp(PAD_V_VP, d);
    let area_h = berry_ui::vp(1, d) + pad_v + hint_h + pad_v + chips_h + pad_v + g.input_h + pad_v;
    InputGeom {
        area_h,
        side,
        pad_v,
        hint_h,
        hint_font,
        chip_gap,
        chip_row_gap,
        chip_rows: rows,
        chip_row_n: row_n,
        chip_h: g.chip_h,
        draft_h: g.input_h,
        draft_gap: berry_ui::vp(DRAFT_GAP_VP, d),
    }
}

// —— 组件事件 ID 面（props on_tap 携载——take_events 消费锚）——
/// Send 按钮。
const EV_SEND: u32 = 1;
/// 快捷短语 chip 基（+i = 短语索引；Button/无碰撞域）。
const EV_PHRASE0: u32 = 0x10;

// —— 消息状态机（瞬态行反馈三档）——
/// 对端气泡（无状态行）。
const ST_NONE: u8 = 0;
/// 刚发出（行反馈「Sending」）。
const ST_SENDING: u8 = 1;
/// 节拍一（行反馈「Sent」）。
const ST_SENT: u8 = 2;
/// 终态（行反馈「Delivered」）。
const ST_DELIVERED: u8 = 3;

/// 单会话消息容量（定容满 → 丢最旧——气泡列下界保证）。
const MSGS_MAX: usize = 16;
/// 单条消息文本帽（TextBuf 内联 64B 域内；byte 数组取 32 紧凑档）。
const MSG_TEXT_MAX: usize = 32;

// ---------------------------------------------------------------------------
// —— 静态种子数据（v1 内置——MMS.JSN 持久化挂 appshell::conf 终态）——

/// 单条种子消息（文案全 ASCII——HD 档 95 字模域硬约束；≤26B）。
struct SeedMsg {
    me: bool,
    text: &'static [u8],
}

/// 种子会话（设计稿 §2.6「种子会话内置」——3 条，末条摘要/Draft 角标
/// 有可判差异）。
struct SeedConv {
    name: &'static [u8],
    seed: &'static [SeedMsg],
}

const CONVS: [SeedConv; 3] = [
    SeedConv {
        name: b"Alice",
        seed: &[
            SeedMsg { me: false, text: b"Are we still on for lunch?" },
            SeedMsg { me: true, text: b"Yes, see you at noon" },
            SeedMsg { me: false, text: b"Great, see you then" },
        ],
    },
    SeedConv {
        name: b"Bob",
        seed: &[
            SeedMsg { me: true, text: b"Did you get the report?" },
            SeedMsg { me: false, text: b"Yes, reviewing it now" },
            SeedMsg { me: false, text: b"Looks good so far" },
        ],
    },
    SeedConv {
        name: b"Carol",
        seed: &[SeedMsg { me: false, text: b"Call me when you are free" }],
    },
];

/// 固定快捷短语组（点选即成草稿——标签 ≤11B
/// 域 Chip 内联）。
const PHRASES: [&[u8]; 7] =
    [b"Hello", b"Thanks", b"On my way", b"Sounds good", b"Yes", b"No", b"See you"];

/// 对端模拟回复轮换表（本地节拍模拟——无 modem 诚实边界）。
const REPLIES: [&[u8]; 4] = [b"Got it, thanks", b"Sounds good to me", b"OK, talk later", b"Sure thing"];

// ---------------------------------------------------------------------------
const MAX_CONVS: usize = 3;
const MMS_MAX_BYTES: usize = 4096;

// —— 运行期数据（私树缺席时回退内置种子）——

/// 单条消息运行态（定容字节槽——零 alloc 纪律）。
#[derive(Clone, Copy)]
struct MsgRec {
    me: bool,
    len: u8,
    bytes: [u8; MSG_TEXT_MAX],
    /// `ST_*`（对端恒 `ST_NONE`）。
    status: u8,
}

impl MsgRec {
    fn text(&self) -> &[u8] {
        &self.bytes[..self.len as usize]
    }
}

/// 空消息槽。
const fn blank_msg() -> MsgRec {
    MsgRec { me: false, len: 0, bytes: [0; MSG_TEXT_MAX], status: ST_NONE }
}

/// 单会话运行态。
#[derive(Clone, Copy)]
struct ConvState {
    name: [u8; 16],
    name_len: u8,
    msgs: [MsgRec; MSGS_MAX],
    n: usize,
    /// 选中的快捷短语（退出会话暂存，列表页 Draft 角标回显）。
    draft: Option<u8>,
    /// 敲进去的草稿（没有选中的短语时生效——退出会话暂存，再进来回显）。
    typed: [u8; MSG_TEXT_MAX],
    typed_len: u8,
    /// 模拟回复轮换计数。
    replies: u8,
}

impl ConvState {
    fn name(&self) -> &[u8] { &self.name[..self.name_len as usize] }
}

fn set_conv_name(conv: &mut ConvState, name: &[u8]) {
    let n = name.len().min(conv.name.len());
    conv.name[..n].copy_from_slice(&name[..n]);
    conv.name_len = n as u8;
}

fn json_value<'a>(object: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let mut marker = [0u8; 32];
    let n = key.len() + 4;
    if n > marker.len() { return None; }
    marker[0] = b'"';
    marker[1..1 + key.len()].copy_from_slice(key);
    marker[1 + key.len()] = b'"';
    marker[2 + key.len()] = b':';
    marker[3 + key.len()] = b'"';
    let marker = &marker[..n];
    let start = object.windows(marker.len()).position(|w| w == marker)? + marker.len();
    let end = object[start..].iter().position(|&b| b == b'"')? + start;
    Some(&object[start..end])
}

fn parse_messages(data: &[u8], convs: &mut [ConvState; MAX_CONVS]) -> usize {
    // Local saves are schema-first; berry.fixture.v1 sorts object keys,
    // including peer/text/thread within each record.
    let Some(data) = data.strip_prefix(b"{\"schema\":1,\"records\":[").and_then(|b| b.strip_suffix(b"]}"))
        .or_else(|| data.strip_prefix(b"{\"records\":[").and_then(|b| b.strip_suffix(b"],\"schema\":1}")))
    else { return 0 };
    let needle = b"{";
    let Some(mut at) = data.windows(needle.len()).position(|w| w == needle) else { return 0 };
    let mut count = 0usize;
    while count < MAX_CONVS {
        let Some(end) = data[at..].iter().position(|&b| b == b'}').map(|n| at + n) else { break };
        let object = &data[at..=end];
        if !object.windows(9).any(|w| w == b"\"thread\":") { break; }
        let (Some(peer), Some(text)) = (json_value(object, b"peer"), json_value(object, b"text")) else { break };
        if peer.is_empty() || text.is_empty() { break; }
        set_conv_name(&mut convs[count], peer);
        let take = text.len().min(MSG_TEXT_MAX);
        convs[count].msgs[0].me = false;
        convs[count].msgs[0].len = take as u8;
        convs[count].msgs[0].bytes[..take].copy_from_slice(&text[..take]);
        convs[count].msgs[0].status = ST_NONE;
        convs[count].n = 1;
        count += 1;
        at = end + 1;
        let Some(next) = data[at..].windows(needle.len()).position(|w| w == needle) else { break };
        at += next;
    }
    count
}

fn load_messages(convs: &mut [ConvState; MAX_CONVS]) -> usize {
    if !Storage::available() { return 0; }
    let Ok(bytes) = Storage::read_all(b"MMS.JSN", MMS_MAX_BYTES) else { return 0 };
    if bytes.is_empty() { return 0; }
    parse_messages(&bytes, convs)
}

fn outsider_contacts_are_hidden() -> bool {
    matches!(Storage::read_all(b"CONTACTS.JSN", 64), Err(StorageErr::NotFound))
}

fn append_bytes(out: &mut [u8], at: &mut usize, bytes: &[u8]) -> bool {
    if *at + bytes.len() > out.len() { return false; }
    out[*at..*at + bytes.len()].copy_from_slice(bytes);
    *at += bytes.len();
    true
}

fn save_messages(a: &App) -> Result<(), StorageErr> {
    let mut out = [0u8; MMS_MAX_BYTES];
    let mut at = 0usize;
    if !append_bytes(&mut out, &mut at, b"{\"schema\":1,\"records\":[") { return Err(StorageErr::TooLarge); }
    for i in 0..a.conv_n {
        if i != 0 && !append_bytes(&mut out, &mut at, b",") { return Err(StorageErr::TooLarge); }
        let conv = a.convs[i];
        let msg = if conv.n == 0 { b"".as_slice() } else { conv.msgs[conv.n - 1].text() };
        if !append_bytes(&mut out, &mut at, b"{\"thread\":") { return Err(StorageErr::TooLarge); }
        let digit = [b'1' + i as u8];
        if !append_bytes(&mut out, &mut at, &digit)
            || !append_bytes(&mut out, &mut at, b",\"peer\":\"")
            || !append_bytes(&mut out, &mut at, conv.name())
            || !append_bytes(&mut out, &mut at, b"\",\"text\":\"")
            || !append_bytes(&mut out, &mut at, msg)
            || !append_bytes(&mut out, &mut at, b"\"}")
        { return Err(StorageErr::TooLarge); }
    }
    if !append_bytes(&mut out, &mut at, b"]}") { return Err(StorageErr::TooLarge); }
    Storage::write_all(b"MMS.JSN", &out[..at])
}

/// 状态档 → 行反馈文案（None = 无状态行——对端气泡）。
fn status_bytes(st: u8) -> Option<&'static [u8]> {
    match st {
        ST_SENDING => Some(b"Sending"),
        ST_SENT => Some(b"Sent"),
        ST_DELIVERED => Some(b"Delivered"),
        _ => None,
    }
}

/// chip 事件 ID → 短语索引（域外 None——事件面单解）。
fn phrase_index(ev: u32) -> Option<usize> {
    ev.checked_sub(EV_PHRASE0)
        .filter(|i| (*i as usize) < PHRASES.len())
        .map(|i| i as usize)
}

/// 气泡宽估值（正文 n 字 ×24 + 卡内衬 96；Me 侧至少容「Delivered」
/// 状态行；[MIN_BUBBLE_W, vp_w*3/4] 取界——max/min 形防窄窗 clamp 倒
/// 挂 panic（零 panic 纪律）；比例 advance 恒 ≤ 字格宽，估值只影响
/// 胶囊宽不进命中/卡面语义）。
fn bubble_w(len: usize, vp_w: u32, me: bool) -> u32 {
    let text = (len.max(1) as u32).saturating_mul(MSG_CW);
    let inner = if me { text.max(ST_CHARS * ST_CW) } else { text }
        .saturating_add(pattern::LISTITEM_PAD_X * 2);
    let cap = vp_w / 4 * 3;
    inner.max(MIN_BUBBLE_W).min(cap.max(GUTTER * 2))
}

/// 列表行末条摘要（「Me: 」前缀诚实标注侧别；帽 24B = 前缀 4 + 文 20）。
fn summary_bytes(m: &MsgRec, out: &mut [u8; 24]) -> usize {
    const PRE: &[u8] = b"Me: ";
    let mut n = 0usize;
    if m.me {
        for &b in PRE {
            out[n] = b;
            n += 1;
        }
    }
    let take = (m.len as usize).min(out.len() - n);
    out[n..n + take].copy_from_slice(&m.bytes[..take]);
    n + take
}

// ---------------------------------------------------------------------------
// —— RPC 半程族 + 帧循环小件（launcher/settings/contacts 同形拷贝）——

/// 诊断 + 非零退出收口（settings `fail` 同形——app 常驻不被 reap；崩溃
/// 监督归 svcmgr app_supervise 域，本进程不自救）。
fn fail(what: &str) -> ! {
    eprintln!("mms: {what}");
    // 非零退出（不 park）：svcmgr 收到非零码才打 `eco: app <ID> exit code`——失败在
    // 生产串口上可见，槽位随 reap 释放，已建的窗随 DETACH 对账销掉（契约 C4/C7）。
    exit(EXIT_FAIL)
}

/// K 矩形并集包络（增量 pass 的 dirty 域；launcher/settings/contacts
/// 同形——engine damage 恒 viewport 裁剪，i32 折 try_from 饱和防御）。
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

/// Text 叶 spec（bg = 头像/Draft 角标衬底；超 `TEXT_INLINE`=64B loud
/// Err——本页文案 ≤26B 域内）。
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

// ---------------------------------------------------------------------------
// —— 应用状态（建树一次落定 + 运行期翻转面）——

/// 单气泡行句柄（rows[i] ↔ convs[cur].msgs[i] 同序不变式）。
#[derive(Clone, Copy)]
struct Row {
    /// Card kind 行卡锚（remove/命中几何锚）。
    card: NodeId,
    /// Me 侧状态行 Text（对端 None）。
    status: Option<NodeId>,
}

/// 会话页运行态句柄。
struct Chat {
    /// AppBar 返回键（app 内手势位——pop 消费锚）。
    back: NodeId,
    /// 气泡列滚动容器。
    scroll: NodeId,
    /// 气泡挂载 Col。
    msg_col: NodeId,
    /// 气泡行表。
    rows: [Option<Row>; MSGS_MAX],
    /// 快捷短语 chip 表。
    chips: [NodeId; PHRASES.len()],
    /// 草稿值面（Input kind——`set_input_text` 可显不可敲）。
    input: NodeId,
    /// Send 按钮。
    send: NodeId,
    /// 输入区 hint 瞬态行（空文 = 隐藏）。
    hint: NodeId,
    /// 滚动内容总高。
    content_h: u32,
    /// 当前滚动偏移（clamp [0, content_h − vp_h]）。
    offset: u32,
    /// 在途状态行 Text 节点（None = 无在途）。
    pending_node: Option<NodeId>,
    /// 在途消息索引（rows/msg 同序）。
    pending_msg: usize,
    /// 在途状态档（0 = 无在途）。
    pending_stage: u8,
    /// 下一状态节拍期限。
    status_dl: Option<u64>,
    /// hint 自撤期限。
    hint_dl: Option<u64>,
    /// 气泡列拖拽纵坐标。
    drag_y: Option<i32>,
}

/// 应用运行态（列表页常驻 + 会话页 push/pop）。
struct App {
    /// 主题 token 组（light 档——全页配色单源）。
    t: Tokens,
    /// 视口宽（px）。
    vp_w: u32,
    /// 视口高（px）。
    vp_h: u32,
    /// 输入区总高（px；[`input_geom`] 的 `area_h`——会话页滚动层尾让位与拖拽门用）。
    input_h: u32,
    /// 系统下发的顶部与底部安全区（px；顶栏向下内缩、底输入区背景向下延伸到物理底沿）。
    inset_top: u32,
    inset_bottom: u32,
    /// 页栈状态机（NavHost——会话 push/pop 按帧预算推拉）。
    nav: NavHost,
    /// NavHost 栈容器。
    nav_root: NodeId,
    /// 会话数据（内存态）。
    convs: [ConvState; MAX_CONVS],
    conv_n: usize,
    // —— 列表页（常驻根页）——
    /// 列表滚动容器。
    scroll: NodeId,
    /// 行挂载 Col。
    content_col: NodeId,
    /// 行卡表。
    row_cards: [NodeId; MAX_CONVS],
    /// 行集是否已建过（初建占位不删；重建才 remove）。
    rows_built: bool,
    /// 行头像 Text（按压换底锚）。
    row_avatar: [NodeId; MAX_CONVS],
    /// 滚动内容总高。
    content_h: u32,
    /// 当前滚动偏移。
    offset: u32,
    /// 按压中行索引（Press 置 / Release·Cancel·DragStart 还原）。
    pressed_row: Option<usize>,
    /// 列表拖拽纵坐标。
    drag_y: Option<i32>,
    // —— 会话页 ——
    /// 当前打开会话（None = 列表页）。
    cur: Option<usize>,
    /// 会话页句柄（随 push 建 / pop 出栈完结撤）。
    chat: Option<Chat>,
    /// 对端模拟回复节拍（(会话索引, 期限)——跨 pop 存活，数据面入列）。
    reply: Option<(usize, u64)>,
}

/// 会话页内容总高（顶安全区 + 顶让位 + n 行步进 + 输入区 + 底安全区 + 尾让位）。
fn chat_content_h(n: usize, input_h: u32, inset_top: u32, inset_bottom: u32) -> u32 {
    inset_top + TOP_PAD + n as u32 * ROW_STRIDE + input_h + inset_bottom + TAIL_PAD
}

/// 列表页内容总高（含顶底安全区让位）。
fn list_content_h(inset_top: u32, inset_bottom: u32, count: usize) -> u32 {
    inset_top + LIST_TOP_PAD + count as u32 * ROW_STRIDE + TAIL_PAD + inset_bottom
}

/// 几何命中：坐标 → 会话行索引（`ui.bounds` 行卡界包含判定——Card
/// 子树全幅，行内任意节点命中都落本界；pattern 内部节点 id 不外露的
/// 补偿面；Click 无坐标面故走 Release 判定）。
fn row_at(ui: &mut UiMain, a: &App, x: u32, y: u32) -> Option<usize> {
    for (i, card) in a.row_cards.iter().enumerate() {
        if let Ok(b) = ui.bounds(*card) {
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
    let initial = [a.convs[row].name()[0]];
    let text = match TextBuf::new(&initial) {
        Ok(tb) => tb,
        Err(e) => {
            eprintln!("mms: avatar rebuild err={e:?}");
            return;
        }
    };
    let bg = if on { state_color(ItemState::Pressed.bg()) } else { a.t.brand };
    let props = Props::Text(TextProps {
        style: TextStyle { fg: ON_ACCENT, bg: Some(bg), scale: FontSize::S32x48, px_size: 0 },
        text,
    });
    if let Err(e) = ui.set_props(a.row_avatar[row], props) {
        eprintln!("mms: press tint err={e:?}");
    }
}

/// 滚动偏移累进（clamp 非负 + 不越尾——overscroll 无橡皮筋，v1 直钳；
/// 返回新偏移（未变 = 原值）。
fn scroll_step(ui: &mut UiMain, node: NodeId, content_h: u32, offset: u32, vp_h: u32, dy: i32) -> u32 {
    let max_off = content_h.saturating_sub(vp_h);
    let next = (offset as i64 + dy as i64).clamp(0, max_off as i64) as u32;
    if next != offset {
        let props = Props::Scroll(ScrollProps { content_height: content_h, offset_y: next });
        if let Err(e) = ui.set_props(node, props) {
            eprintln!("mms: scroll set err={e:?}");
            return offset;
        }
    }
    next
}

/// 重建列表行集（初建/会话返回两消费点——旧卡整子树 remove 后重挂；
/// Draft 角标随 convs[].draft 回显；Scroll content_height/偏移钳随行
/// 更新，偏移保留（钳新域）。
fn build_rows(ui: &mut UiMain, a: &mut App) -> Result<(), UiError> {
    // 初建时 row_cards 全是占位（ui.root()）——没有旧卡可删；只有重建（会话返回）
    // 才整子树 remove 后重挂。此前无条件 remove 等于初建即删根，berry-ui 回
    // NodeBad → fail（2026-11-27 生产形诊断镜像实抓：`mms: build err=NodeBad`）。
    if a.rows_built {
        for card in a.row_cards {
            ui.remove(card)?;
        }
    }
    a.pressed_row = None;

    let t = a.t;
    for i in 0..a.conv_n {
        let sc_name = a.convs[i].name();
        let conv = &a.convs[i];
        // — 行卡（pattern::list_item = Card(0, None) 薄别名——48vp 行、
        //   卡面/8vp 圆角/阴影 Card kind 自绘，零手拼）—
        let card = pattern::list_item(ui, a.content_col, &t)?;
        // 行内容：Row[首字母头像, 名/摘要列, 推位, Draft 角标]。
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
        // contacts 同款）。
        let initial = [sc_name[0]];
        let avatar =
            ui.add(line, text_spec(ON_ACCENT, Some(t.brand), FontSize::S32x48, &initial)?)?;
        // 名主行 + 末条摘要次行。
        let labels = ui.add(
            line,
            vspec(
                ViewKind::Col,
                Props::Col(ColProps { gap: 4, w: None, h: None, cross: CrossAlign::Start }),
            ),
        )?;
        ui.add(labels, text_spec(t.font_primary, None, FontSize::S24x48, sc_name)?)?;
        let mut sbuf = [0u8; 24];
        let sn = summary_bytes(&conv.msgs[conv.n - 1], &mut sbuf);
        ui.add(labels, text_spec(t.font_secondary, None, FontSize::S16x32, &sbuf[..sn])?)?;
        // 推位（定宽——角标右对齐；溢出折 0 无害）。
        let flex = a
            .vp_w
            .saturating_sub(2 * pattern::LISTITEM_PAD_X)
            .saturating_sub(32)
            .saturating_sub(24)
            .saturating_sub(20 * ST_CW)
            .saturating_sub(80);
        pattern::spacer(ui, line, flex, 1)?;
        // Draft 角标（草稿退出暂存回显——brand 衬底白字 mini 标；无草稿
        // 零占位）。
        if conv.draft.is_some() || conv.typed_len > 0 {
            ui.add(line, text_spec(ON_ACCENT, Some(t.brand), FontSize::S16x32, b"Draft")?)?;
        }

        let _ = ui.set_a11y(card.node, ROLE_LIST_ITEM, sc_name);
        a.row_cards[i] = card.node;
        a.row_avatar[i] = avatar;
    }

    a.rows_built = true;
    a.content_h = list_content_h(a.inset_top, a.inset_bottom, a.conv_n);
    a.offset = a.offset.min(a.content_h.saturating_sub(a.vp_h));
    ui.set_props(
        a.scroll,
        Props::Scroll(ScrollProps { content_height: a.content_h, offset_y: a.offset }),
    )?;
    Ok(())
}

/// 单气泡行装配（append/初建共用）：Row[侧别推位, 定宽 Col{Card 变体}]
/// ——对方左贴（elevation 1）/ Me 右贴（elevation 2 + brand 正文 +
/// 状态次行）；行卡宽 = bubble_w 估值（Card 宽随父 100% → 定宽 Col
/// 承载胶囊宽）。形参取值面（t/vp_w）而非 &App——append_msg 的借用
/// 拆分面。Err = 容量/文本域违例。
fn add_bubble(
    ui: &mut UiMain,
    t: Tokens,
    vp_w: u32,
    ch: &mut Chat,
    m: &MsgRec,
    idx: usize,
) -> Result<(), UiError> {
    let line = ui.add(
        ch.msg_col,
        vspec(
            ViewKind::Row,
            Props::Row(RowProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }),
        ),
    )?;
    let bw = bubble_w(m.len as usize, vp_w, m.me);
    let flex = vp_w.saturating_sub(bw).saturating_sub(2 * GUTTER);
    if m.me {
        pattern::spacer(ui, line, flex, 1)?;
    } else {
        pattern::spacer(ui, line, GUTTER, 1)?;
    }
    // 定宽承载 Col（Card 宽随父 → 胶囊宽单源在此）。
    let holder = ui.add(
        line,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps { gap: 0, w: Some(bw), h: None, cross: CrossAlign::Start }),
        ),
    )?;
    // 气泡行卡（Card 变体——卡面/圆角/阴影 kind 自绘；Me 侧 elevation 2
    // 上浮一档与对方分侧可判）。
    let card = pattern::card(ui, holder, &t, if m.me { 2 } else { 1 }, None)?;
    let body = if m.me { t.brand } else { t.font_primary };
    ui.add(card.content, text_spec(body, None, FontSize::S24x48, m.text())?)?;
    let mut st_node = None;
    if m.me {
        // 状态次行（瞬态行反馈值面——Sending/Sent/Delivered 节拍换文）。
        let s = status_bytes(m.status).unwrap_or(b"Delivered");
        let st = ui.add(card.content, text_spec(t.font_secondary, None, FontSize::S16x32, s)?)?;
        st_node = Some(st);
    }
    let tail = if m.me { GUTTER } else { flex };
    pattern::spacer(ui, line, tail, 1)?;

    let _ = ui.set_a11y(card.node, ROLE_LIST_ITEM, m.text());
    ch.rows[idx] = Some(Row { card: card.node, status: st_node });
    Ok(())
}

/// 消息入列（数据面恒落；会话页打开且为当前会话 → 气泡节点同拍入列 +
/// 滚底）。返回消息索引。
fn append_msg(ui: &mut UiMain, a: &mut App, c: usize, me: bool, text: &[u8], status: u8) -> usize {
    if a.convs[c].n == MSGS_MAX {
        drop_oldest(ui, a, c);
    }
    let conv = &mut a.convs[c];
    let idx = conv.n;
    let take = text.len().min(MSG_TEXT_MAX);
    let m = &mut conv.msgs[idx];
    m.me = me;
    m.len = take as u8;
    m.bytes[..take].copy_from_slice(&text[..take]);
    m.status = if me { status } else { ST_NONE };
    conv.n += 1;

    if a.cur == Some(c) {
        // 借用拆分：值面先拷（Tokens/MsgRec 均 Copy），Chat 独占可变借。
        let t = a.t;
        let vp_w = a.vp_w;
        let vp_h = a.vp_h;
        let n = a.convs[c].n;
        let rec = a.convs[c].msgs[idx];
        if let Some(ch) = a.chat.as_mut() {
            if let Err(e) = add_bubble(ui, t, vp_w, ch, &rec, idx) {
                fail(&format!("bubble build err={e:?}"));
            }
            ch.content_h = chat_content_h(n, a.input_h, a.inset_top, a.inset_bottom);
            ch.offset = ch.content_h.saturating_sub(vp_h); // 新消息滚底
            let props = Props::Scroll(ScrollProps { content_height: ch.content_h, offset_y: ch.offset });
            if let Err(e) = ui.set_props(ch.scroll, props) {
                fail(&format!("chat scroll set err={e:?}"));
            }
        }
        ui.wake(now());
    }
    idx
}

/// 丢最旧（容量满——数据槽左移 + 气泡节点整子树 remove，rows/msgs
/// 同序不变式保持；在途索引随移）。
fn drop_oldest(ui: &mut UiMain, a: &mut App, c: usize) {
    {
        let conv = &mut a.convs[c];
        conv.msgs.copy_within(1..MSGS_MAX, 0);
        conv.msgs[MSGS_MAX - 1] = blank_msg();
        conv.n -= 1;
    }
    let n = a.convs[c].n;
    if a.cur == Some(c) {
        if let Some(ch) = a.chat.as_mut() {
            if let Some(r) = ch.rows[0].take() {
                if let Err(e) = ui.remove(r.card) {
                    fail(&format!("bubble remove err={e:?}"));
                }
            }
            ch.rows.copy_within(1..MSGS_MAX, 0);
            ch.rows[MSGS_MAX - 1] = None;
            if ch.pending_msg > 0 {
                ch.pending_msg -= 1;
            }
            ch.content_h = chat_content_h(n, a.input_h, a.inset_top, a.inset_bottom);
            ch.offset = ch.offset.min(ch.content_h.saturating_sub(a.vp_h));
            let props = Props::Scroll(ScrollProps { content_height: ch.content_h, offset_y: ch.offset });
            if let Err(e) = ui.set_props(ch.scroll, props) {
                fail(&format!("chat scroll set err={e:?}"));
            }
        }
    }
}

/// chip 选中态置换（引擎已翻转击中 chip——此处补前一枚还原；label
/// TextBuf 按词表重建）。
fn set_chip_sel(ui: &mut UiMain, a: &App, i: usize, sel: bool) {
    let node = match a.chat.as_ref() {
        Some(ch) => ch.chips[i],
        None => return,
    };
    let text = match TextBuf::new(PHRASES[i]) {
        Ok(tb) => tb,
        Err(e) => {
            eprintln!("mms: chip label err={e:?}");
            return;
        }
    };
    let props = Props::Chip(ChipProps { label: text, selected: sel, on_tap: EV_PHRASE0 + i as u32 });
    if let Err(e) = ui.set_props(node, props) {
        eprintln!("mms: chip set err={e:?}");
    }
}

/// 草稿值面换文（Input kind 值面；光标落到内容尾）。
fn set_draft_value(ui: &mut UiMain, a: &App, bytes: &[u8]) {
    let input = match a.chat.as_ref() {
        Some(ch) => ch.input,
        None => return,
    };
    if let Err(e) = ui.set_input_text(input, bytes) {
        eprintln!("mms: draft set err={e:?}");
    }
}

/// 输入区 hint 瞬态行（2s 自撤——空草稿点 Send 或按回车时的引导文案）。
fn flash_hint(ui: &mut UiMain, a: &mut App, text: &[u8]) {
    let hint = match a.chat.as_ref() {
        Some(ch) => ch.hint,
        None => return,
    };
    if let Err(e) = ui.set_text(hint, text) {
        eprintln!("mms: hint set err={e:?}");
    }
    if let Some(ch) = a.chat.as_mut() {
        ch.hint_dl = Some(now() + HINT_NS);
    }
    ui.wake(now());
}

/// chip 点选（引擎 widget_react 已翻转 selected 并派 on_tap——value =
/// 翻转后位）：选中 → 换草稿（前一枚还原 + 值面换文）；再击 → 草稿清。
fn phrase_tap(ui: &mut UiMain, a: &mut App, i: usize, selected: bool) {
    let Some(c) = a.cur else { return };
    if selected {
        if let Some(prev) = a.convs[c].draft {
            if (prev as usize) != i {
                set_chip_sel(ui, a, prev as usize, false);
            }
        }
        a.convs[c].draft = Some(i as u8);
        set_draft_value(ui, a, PHRASES[i]);
    } else if a.convs[c].draft == Some(i as u8) {
        a.convs[c].draft = None;
        set_draft_value(ui, a, b"");
    }
    ui.wake(now());
}

/// Send 消费（空草稿 = hint 引导不空转）：在途状态先收口（直跳
/// Delivered）→ Me 气泡入列（Sending 起拍；文本 = 选中的短语或草稿框里
/// 敲进去的字）→ 草稿清（chip 还原 + 值面清文 + 暂存清）→ 状态节拍 +
/// 对端回复节拍起拍。
fn send_draft(ui: &mut UiMain, a: &mut App) {
    let Some(c) = a.cur else { return };
    let chip = a.convs[c].draft;
    let (text, n) = {
        let Some(ch) = a.chat.as_ref() else { return };
        let typed = trim_spaces(ui.input_text(ch.input).unwrap_or(&[]));
        let mut text = [0u8; MSG_TEXT_MAX];
        let n = typed.len().min(MSG_TEXT_MAX);
        text[..n].copy_from_slice(&typed[..n]);
        (text, n)
    };
    if n == 0 {
        flash_hint(ui, a, b"Type a message, or tap a chip");
        return;
    }
    let sent: &[u8] = match chip {
        Some(i) => PHRASES[i as usize],
        None => &text[..n],
    };
    a.convs[c].draft = None;
    a.convs[c].typed_len = 0;

    // 在途收口（新发送令前一条瞬态反馈直落终态——单在途简化）。
    let (p_node, p_msg, p_stage) = match a.chat.as_ref() {
        Some(ch) => (ch.pending_node, ch.pending_msg, ch.pending_stage),
        None => (None, 0, 0),
    };
    if p_stage != 0 && p_stage < ST_DELIVERED {
        a.convs[c].msgs[p_msg].status = ST_DELIVERED;
        if let Some(n) = p_node {
            if let Err(e) = ui.set_text(n, b"Delivered") {
                eprintln!("mms: pending set err={e:?}");
            }
        }
    }

    let idx = append_msg(ui, a, c, true, sent, ST_SENDING);
    if let Err(e) = save_messages(a) {
        eprintln!("mms: private write {e:?}");
    }

    if let Some(ch) = a.chat.as_mut() {
        ch.pending_msg = idx;
        ch.pending_stage = ST_SENDING;
        ch.status_dl = Some(now() + SENDING_NS);
        ch.pending_node = ch.rows[idx].and_then(|r| r.status);
    }
    a.reply = Some((c, now() + REPLY_NS));

    // 草稿清面（chip 还原 + 值面清文）。
    if let Some(i) = chip {
        set_chip_sel(ui, a, i as usize, false);
    }
    set_draft_value(ui, a, b"");
    ui.wake(now());
}

/// 去掉首尾的空格。
fn trim_spaces(b: &[u8]) -> &[u8] {
    let mut s = 0;
    let mut e = b.len();
    while s < e && b[s] == b' ' {
        s += 1;
    }
    while e > s && b[e - 1] == b' ' {
        e -= 1;
    }
    &b[s..e]
}

/// 草稿框里的字被键盘改了（`Ui::key_input` 返「变了」）：选中的短语片让位
/// ——草稿不再是那句短语，片还原成未选。字没变（只是光标挪了）就还选着。
fn draft_edited(ui: &mut UiMain, a: &mut App) {
    let Some(c) = a.cur else { return };
    let Some(i) = a.convs[c].draft else { return };
    let same = a.chat.as_ref().and_then(|ch| ui.input_text(ch.input)).is_some_and(|t| t == PHRASES[i as usize]);
    if same {
        return;
    }
    a.convs[c].draft = None;
    set_chip_sel(ui, a, i as usize, false);
}

/// 会话页建树 + 入栈（行命中消费点）：Stack[不透明页底, 滚动层, 铬层]
/// ——铬层 = AppBar(带返回) + 底部输入区（叠层盖住滚动溢出，app_bar
/// 面层语同款）。输入区 = Stack[bg_page 面层, divider + hint 瞬态行 +
/// chips 行 + Input/Send 行]。Err = 容量/文本域违例 → fail 收口。
fn build_chat(ui: &mut UiMain, a: &mut App, c: usize) -> Result<(), UiError> {
    let t = a.t;
    let name = a.convs[c].name();

    let page = pattern::stack(ui, a.nav_root)?;
    // 不透明页底（NavHost 滑入期页下内容不可透——app_bar 面层语同款）。
    ui.add(page, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: t.bg_page, w: None, h: None, radius: 0 })))?;
    // 滚动层（Scroll kind——Stack `_` 摆位吃满页 = 视口帽）。
    let scroll = ui.add(page, vspec(ViewKind::Scroll, Props::Scroll(ScrollProps { content_height: 0, offset_y: 0 })))?;
    let msg_col = ui.add(
        scroll,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps { gap: ROW_GAP, w: Some(a.vp_w), h: None, cross: CrossAlign::Stretch }),
        ),
    )?;
    pattern::spacer(ui, msg_col, 1, a.inset_top.saturating_add(TOP_PAD))?;
    // 铬层（后画盖上 = 铬区滚动溢出遮盖面；缝 0 防露缝；设命中透明让中间空白穿给滚动层）。
    let chrome = ui.add(
        page,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps { gap: 0, w: Some(a.vp_w), h: None, cross: CrossAlign::Stretch }),
        ),
    )?;
    let _ = ui.set_hit_transparent(chrome, true);
    let bar = pattern::app_bar_with_inset(ui, chrome, &t, name, true, a.inset_top)?;
    let ig = input_geom(ui, a.vp_w);
    debug_assert_eq!(ig.area_h, a.input_h, "输入区总高只随密度与视口宽变");
    let mid = a
        .vp_h
        .saturating_sub(a.inset_top.saturating_add(pattern::TOPBAR_H))
        .saturating_sub(ig.area_h.saturating_add(a.inset_bottom));
    pattern::spacer(ui, chrome, 1, mid)?;

    // —— 输入区（v1 快捷短语降解面）——左右各留 `side`，底色向物理底沿铺过导航带。
    let input_stack = pattern::stack(ui, chrome)?;
    ui.add(
        input_stack,
        vspec(ViewKind::Rect, Props::Rect(RectProps { bg: t.bg_comp, w: None, h: None, radius: 0 })),
    )?;
    let input_col = ui.add(
        input_stack,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps { gap: 0, w: Some(a.vp_w), h: None, cross: CrossAlign::Stretch }),
        ),
    )?;
    pattern::divider(ui, input_col)?;
    pattern::spacer(ui, input_col, 1, ig.pad_v)?;
    // hint 瞬态行：定高的行里放一行字——空文时高度不变，下面的短语片行不跳；字用次文本色
    // （一句中性引导，不是告警）。
    let hint_row = ui.add(
        input_col,
        vspec(ViewKind::Row, Props::Row(RowProps { gap: 0, w: Some(a.vp_w), h: Some(ig.hint_h), cross: CrossAlign::Center })),
    )?;
    pattern::spacer(ui, hint_row, ig.side, 1)?;
    let hint = ui.add(hint_row, text_spec(t.font_secondary, None, ig.hint_font, b"")?)?;
    pattern::spacer(ui, hint_row, ig.side, 1)?;
    pattern::spacer(ui, input_col, 1, ig.pad_v)?;
    // 短语片（快捷短语组——点选即草稿；再击取消）：按 [`input_geom`] 的装箱逐行摆。
    let mut chips = [page; PHRASES.len()];
    for (ri, &(s, e)) in ig.chip_rows[..ig.chip_row_n].iter().enumerate() {
        if ri > 0 {
            pattern::spacer(ui, input_col, 1, ig.chip_row_gap)?;
        }
        let chips_row = ui.add(
            input_col,
            vspec(
                ViewKind::Row,
                Props::Row(RowProps { gap: ig.chip_gap, w: Some(a.vp_w), h: Some(ig.chip_h), cross: CrossAlign::Center }),
            ),
        )?;
        pattern::spacer(ui, chips_row, ig.side, 1)?;
        for i in s..e {
            let sel = a.convs[c].draft == Some(i as u8);
            let ch = pattern::chip(ui, chips_row, PHRASES[i], sel, EV_PHRASE0 + i as u32)?;
            chips[i] = ch.node;
        }
    }
    pattern::spacer(ui, input_col, 1, ig.pad_v)?;
    // 草稿值面 + Send：草稿框内在宽（密度 3 = 600），弹性推位把 Send 推到右沿。
    let draft_row = ui.add(
        input_col,
        vspec(
            ViewKind::Row,
            Props::Row(RowProps { gap: ig.draft_gap, w: Some(a.vp_w), h: Some(ig.draft_h), cross: CrossAlign::Center }),
        ),
    )?;
    pattern::spacer(ui, draft_row, ig.side, 1)?;
    let input = ui.add(
        draft_row,
        vspec(
            ViewKind::Input,
            Props::Input(InputProps {
                placeholder: TextBuf::new(b"Type a message")?,
                max_len: MSG_TEXT_MAX as u32,
                input_kind: InputKind::Text,
            }),
        ),
    )?;
    pattern::flex(ui, draft_row, 1)?;
    let send = ui.add(
        draft_row,
        vspec(
            ViewKind::Button,
            Props::Button(ButtonProps {
                label: TextBuf::new(b"Send")?,
                style: ButtonStyle::Filled,
                on_tap: EV_SEND,
            }),
        ),
    )?;
    let _ = ui.set_a11y(send, ROLE_BUTTON, b"send");
    pattern::spacer(ui, draft_row, ig.side, 1)?;
    pattern::spacer(ui, input_col, 1, ig.pad_v)?;
    if a.inset_bottom > 0 {
        pattern::spacer(ui, input_col, 1, a.inset_bottom)?;
    }

    // 气泡列（既有消息全量入列——rows/msgs 同序）。
    let n = a.convs[c].n;
    let t = a.t;
    let vp_w = a.vp_w;
    let bar_back = bar.back.ok_or(UiError::NodeBad)?;
    let mut chat = Chat {
        back: bar_back,
        scroll,
        msg_col,
        rows: [None; MSGS_MAX],
        chips,
        input,
        send,
        hint,
        content_h: chat_content_h(n, a.input_h, a.inset_top, a.inset_bottom),
        offset: 0,
        pending_node: None,
        pending_msg: 0,
        pending_stage: 0,
        status_dl: None,
        hint_dl: None,
        drag_y: None,
    };
    for idx in 0..n {
        let rec = a.convs[c].msgs[idx];
        add_bubble(ui, t, vp_w, &mut chat, &rec, idx)?;
    }
    chat.content_h = chat_content_h(n, a.input_h, a.inset_top, a.inset_bottom);
    chat.offset = chat.content_h.saturating_sub(a.vp_h); // 开页滚底（最新在底）
    ui.set_props(
        chat.scroll,
        Props::Scroll(ScrollProps { content_height: chat.content_h, offset_y: chat.offset }),
    )?;
    // 草稿值面回显：选中的短语，或是上次敲进去的字。
    if let Some(d) = a.convs[c].draft {
        if let Err(e) = ui.set_input_text(chat.input, PHRASES[d as usize]) {
            eprintln!("mms: draft init err={e:?}");
        }
    } else if a.convs[c].typed_len > 0 {
        let conv = &a.convs[c];
        if let Err(e) = ui.set_input_text(chat.input, &conv.typed[..usize::from(conv.typed_len)]) {
            eprintln!("mms: draft init err={e:?}");
        }
    }
    // Send 按压反馈 = 引擎 PressedVis 查表（press_map 登记——chips 走
    // kind selected 色变，不入表）。
    ui.set_press_map(&[(chat.send, chat.send)])?;

    // 入栈（页已挂 nav_root 下 = z 顶）+ 300ms 滑入起拍。
    a.nav.push(ui, page)?;
    a.cur = Some(c);
    a.chat = Some(chat);
    Ok(())
}

/// 建树总装（main 一次调用）：NavHost 挂根 → 列表页 Stack[滚动层,
/// 铬层]（铬层后画盖上 = Scroll v1 无 clip 的滚动溢出遮盖面）→ 行集。
/// Err = 容量/文本域违例 fail 收口。
fn build_all(ui: &mut UiMain) -> Result<App, UiError> {
    // 本页的根登记了铺到边、自己处理安全区：排版预算取整幅（`Ui::viewport` 是让开安全区之后的内容视口）。
    let (vp_w, vp_h) = ui.frame_size();
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let mut nav = NavHost::new();
    let nav_root = nav.attach(ui, root)?;
    // 本应用自己处理安全区（顶栏上铺、输入栏铺过导航带、点击判据加顶部安全区）：根的子默认让开
    // 安全区，这里登记铺到边拿整幅，两条带背后铺的才是本页的底色。
    ui.set_bleed(nav_root, true)?;

    // 列表页 stack（常驻底页——不 push：depth 0 = 根语义）。
    let page = pattern::stack(ui, nav_root)?;
    // 不透明页底（会话页 build_chat 同形）：页底 Rect w/h None 吃满页，页域
    // 任意 damage 恒有补底源——列表滚动让出的行位、NavHost 页切换后露出的
    // 区域都重画成页底色，不留旧像素；帧循环的首帧恒整帧清底只作兜底。
    ui.add(page, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: t.bg_page, w: None, h: None, radius: 0 })))?;
    // 滚动层（Scroll kind——Stack `_` 摆位吃满页；内容 Col 顶让位
    // TOPBAR_H，行卡随 offset 上移滑入铬层之下）。
    let scroll = ui.add(
        page,
        vspec(ViewKind::Scroll, Props::Scroll(ScrollProps { content_height: 0, offset_y: 0 })),
    )?;
    let content_col = ui.add(
        scroll,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps { gap: ROW_GAP, w: Some(vp_w), h: None, cross: CrossAlign::Stretch }),
        ),
    )?;
    let ins = ui.insets();
    pattern::spacer(ui, content_col, 1, ins.top.saturating_add(LIST_TOP_PAD))?;
    // 铬层（AppBar——后画 = 遮盖滚动溢出；背景铺到屏幕顶沿，标题下移 ins.top）。
    let chrome = ui.add(
        page,
        vspec(
            ViewKind::Col,
            Props::Col(ColProps { gap: 0, w: Some(vp_w), h: None, cross: CrossAlign::Stretch }),
        ),
    )?;
    let _ = ui.set_hit_transparent(chrome, true);
    let _bar = pattern::app_bar_with_inset(ui, chrome, &t, b"Messages", false, ins.top)?; // 根页无返回键

    // 行表占位 NodeId（NodeId 构造子 pub(crate)——外部 crate 不能字面
    // 构造；root() 幂等取真节点充占位，build_rows 即全量覆写）。
    let ph = ui.root();
    let mut convs = [blank_conv(); MAX_CONVS];
    for (i, sc) in CONVS.iter().enumerate() {
        set_conv_name(&mut convs[i], sc.name);
        for (j, sm) in sc.seed.iter().enumerate() {
            let take = sm.text.len().min(MSG_TEXT_MAX);
            convs[i].msgs[j].me = sm.me;
            convs[i].msgs[j].len = take as u8;
            convs[i].msgs[j].bytes[..take].copy_from_slice(&sm.text[..take]);
            convs[i].msgs[j].status = if sm.me { ST_DELIVERED } else { ST_NONE };
        }
        convs[i].n = sc.seed.len();
    }
    let mut conv_n = CONVS.len();
    let loaded = load_messages(&mut convs);
    if loaded > 0 { conv_n = loaded; }
    let mut a = App {
        t,
        vp_w,
        vp_h,
        input_h: input_geom(ui, vp_w).area_h,
        inset_top: ins.top,
        inset_bottom: ins.bottom,
        nav,
        nav_root,
        convs,
        conv_n,
        scroll,
        content_col,
        row_cards: [ph; MAX_CONVS],
        rows_built: false,
        row_avatar: [ph; MAX_CONVS],
        content_h: 0,
        offset: 0,
        pressed_row: None,
        drag_y: None,
        cur: None,
        chat: None,
        reply: None,
    };
    build_rows(ui, &mut a)?;
    Ok(a)
}

/// 空会话槽。
const fn blank_conv() -> ConvState {
    ConvState { name: [0; 16], name_len: 0, msgs: [blank_msg(); MSGS_MAX], n: 0, draft: None, typed: [0; MSG_TEXT_MAX], typed_len: 0, replies: 0 }
}

app_entry!("bin/messages", app);

/// 入口：`app_entry!` 已埋 crt0 锚点、锁跳板并校验 `argv[0]`；开窗到帧缓冲的 GUI 运行时
/// 由 `berry_sdk::gui::session` 收编（十维 S5），本函数只剩页面装配。
fn app(_ctx: &berry_sdk::AppContext) -> std::process::ExitCode {
    // 页面是浅底（Theme::Light）：按页底色亮度报深墨（位域映射单源在 session::bar_ink_bits）。
    let ink = session::bar_ink_bits(pattern::ink_style_for(Tokens::pick(Theme::Light).bg_page));
    let mut gui = match Gui::open_edge_to_edge(ink) {
        Ok(g) => g,
        Err(e) => fail(e.as_str()),
    };
    eprintln!(
        "mms: wm v={} {}x{} input={}",
        gui.wm_version(),
        gui.disp().0,
        gui.disp().1,
        gui.input_alive() as u8
    );
    {
        let (ex, ey, ew, eh) = gui.eff();
        eprintln!("mms: window wid={} eff={}x{}+{}+{}", gui.wid(), ew, eh, ex, ey);
    }

    // —— UI arena 堆置（settings/contacts 同形：UiMain 构造中间体 LTO
    //    后部分落栈 ~29KB——8 页栈穿先例，Box::leak = 常驻无回收语义）。
    // 视口 = 窗的有效矩形（裁决 S4：应用在有效矩形里排版与命中，指针坐标是窗内坐标）。
    let (vw, vh) = gui.viewport();
    // 显示档位判据在密度不变量上表达（「密度 ≥ 2」；R2 不给二值档位开口子）。
    let big = {
        let d = gui.display_density();
        d.num as u32 >= d.den as u32 * 2
    };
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
            eprintln!("mms: vector font ok bytes={}", bytes.len());
        } else {
            eprintln!("mms: vector font bad");
        }
    }
    // 手指闲散按显示档位取（视口是内容带，不拿它判档）：大档 24 像素、紧凑档 8 像素。
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(big));
    // 圆角系数属于全局界面样式，取窗口管理器下发的那一份（主题圆角的唯一出口）。
    ui.set_radius_scale(gui.style().radius_permille);
    // 组件密度按显示档位取（同一个档位判据）：大档 3——短语片 96 高、草稿框 600×144、
    // Send 按钮 144 高；紧凑档 1。必须早于建树。
    ui.set_density(gui.density());
    // 安全区（系统栏与安全区契约）：顶栏内容下移 status_top、会话底输入区向下铺满 nav_bottom。
    let ins = gui.insets();
    ui.set_insets(berry_ui::Insets {
        top: ins.status_top as u32,
        right: ins.cutout_right as u32,
        bottom: ins.nav_bottom as u32,
        left: ins.cutout_left as u32,
    });
    // 系统符号包在位（拉起方和字库装在同一枚只读 VMO 里映进本进程）就装上——应用栏
    // 返回键这些约定图标号的符号由它供给，应用自带不了、也不必自带像素面。
    if let Some(pack) = symbol_pack() {
        let _ = ui.set_symbol_pack(pack);
    }

    // —— 建树（Err = 容量/文本域违例 → fail 收口）。
    let mut a = match build_all(ui) {
        Ok(a) => a,
        Err(e) => fail(&format!("build err={e:?}")),
    };
    eprintln!("mms: conversations n={} [appdata]", a.conv_n);
    eprintln!("mms: outsider CONTACTS {} [appdata]", if outsider_contacts_are_hidden() { "not found" } else { "visible" });

    // —— 帧循环（常驻义务——永不返回）。
    run(&mut gui, ui, &mut a)
}

/// 帧循环 + 输入 + 事件消费（settings/contacts 食谱 + 四增量：Msg 双
/// 面消费（行命中/双页拖拽滚动/返回/输入 hint）、NavHost tick +
/// take_popped、瞬态反馈节拍（状态行/回复/hint 三源 deadline 取早）。
fn run(gui: &mut Gui, ui: &'static mut UiMain, a: &mut App) -> ! {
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

    loop {
        let t_now = now();

        // —— 窗在场核对（契约 C4/C6）：窗被系统销掉（主页键、被新应用顶下、wmd 兜底）
        //    即停帧退出，不再往屏上提交；返回键一到自己关（裁决 S1）。
        let polled = match gui.poll(t_now) {
            Ok(p) => p,
            Err(e) => fail(e.as_str()),
        };
        match polled {
            Poll::Alive => {
                // 安全区在运行期变了（换导航方式、系统栏增减）：交给界面库重排并整帧重画。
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
            // 系统返回键（2026-12-05 返回层级）：在会话页就退回列表——与屏上的返回钮同一条路（`nav.pop`），
            // 告诉窗口管理器这一次返回消费了、窗不动；在列表页才整件退出：销自己的窗、以 0 退出。
            Poll::Back => {
                if a.chat.is_some() && a.nav.pop(ui) {
                    gui.back_handled();
                    ui.wake(now());
                } else {
                    eprintln!("mms: back, closing");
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
                // 收起期间安全区变了的话在这里补交（露出后的整帧按新安全区排）。
                if let Some(ins) = gui.take_insets() {
                    ui.set_insets(berry_ui::Insets {
                        top: ins.status_top as u32,
                        right: ins.cutout_right as u32,
                        bottom: ins.nav_bottom as u32,
                        left: ins.cutout_left as u32,
                    });
                }
                force_full = true;
                let _ = ui.drain_damage();
                ui.wake(now());
            }
            Poll::Gone => {
                eprintln!("mms: window gone (destroyed by system), exiting");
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
                eprintln!("mms: window geometry moved to {g:?} (viewport frozen), exiting");
                gui.destroy();
                exit(EXIT_FAIL);
            }
        }

        // —— 真实输入：收上一轮 INPUT_POLL 应答并挂下一轮；键盘帧进草稿（变更即刷新、提交即发送），
        //    指针帧入引擎。收发与解码在 berry-sdk::gui::session，这里只认已分注的事件与判读结果。
        let mut submit = false;
        let input = gui.poll_input(|item| match item {
            InputItem::Pointer { phase, pointer_id, x, y, ts_ns, buttons, pressure } => {
                let pe = berry_ui::hit::PtrEvent::from_wire(phase, pointer_id, x, y, ts_ns, buttons, pressure);
                if let Err(e) = ui.push_pointer(pe) {
                    eprintln!("mms: input push err={e:?}");
                }
            }
            InputItem::Key { code, ts_ns } => {
                if code > u8::MAX as u32 {
                    return;
                }
                match ui.key_input(code as u8, ts_ns) {
                    KeyAct::Changed => {
                        draft_edited(ui, a);
                        ui.wake(now());
                    }
                    KeyAct::Submitted => submit = true,
                    KeyAct::Ignored => {}
                }
            }
        });
        match input {
            InputPoll::Events => {
                ui.wake(now());
                if submit {
                    send_draft(ui, a);
                }
            }
            InputPoll::Again | InputPoll::Pending | InputPoll::NotArmed => {}
            InputPoll::Status(st) => eprintln!("mms: input poll st={st}"),
            InputPoll::BadLen(nb) => eprintln!("mms: input poll rep bad len={nb}"),
            InputPoll::Dead => eprintln!("mms: input face lost（静态页续活）"),
            InputPoll::CloseFailed => fail("handle close"),
        }

        // —— 输入泵（referee + 重采样 + widget_react/press_react 同拍）
        //    + **Msg 双面消费**：行命中 = Release 几何判定（Click 无坐标
        //    面）；拖拽 = 双页各自滚动域；返回/输入 hint = Click 锚判定。
        // 重采样目标取当前时刻（`pump_input_at`——规则 15：不喂上一帧的 expected，拖跟预测才在）。
        let list_top = a.inset_top.saturating_add(LIST_TOP_PAD);
        let chat_top = a.inset_top.saturating_add(pattern::TOPBAR_H);
        let chat_bot = a.vp_h.saturating_sub(a.input_h.saturating_add(a.inset_bottom));
        let msgs = ui.pump_input_at(t_now);
        for m in msgs.iter() {
            match *m {
                Msg::Press { x, y, .. } => {
                    // 行按压反馈（ItemState 五态换底——列表页域）。
                    if a.cur.is_none() && y >= list_top {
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
                    // 行命中 → 会话页入栈（非拖 up 路径——Release 与
                    // Click 同拍成对，几何面在 Release）。
                    if a.cur.is_none() && y >= list_top {
                        if let Some(r) = row_at(ui, a, x, y) {
                            match build_chat(ui, a, r) {
                                Ok(()) => ui.wake(now()),
                                Err(e) => fail(&format!("chat build err={e:?}")),
                            }
                        }
                    }
                }
                Msg::Cancel { .. } => {
                    if let Some(r) = a.pressed_row.take() {
                        tint_row(ui, a, r, false);
                    }
                    a.drag_y = None;
                    if let Some(ch) = a.chat.as_mut() {
                        ch.drag_y = None;
                    }
                }
                Msg::DragStart { y, .. } => {
                    // 拖起 = 按压视觉还原（拖路径无 Release——补还原面）。
                    if let Some(r) = a.pressed_row.take() {
                        tint_row(ui, a, r, false);
                    }
                    a.drag_y = None;
                    if let Some(ch) = a.chat.as_mut() {
                        ch.drag_y = None;
                    }
                    if a.cur.is_none() && y >= list_top {
                        a.drag_y = Some(y as i32);
                    } else if a.cur.is_some() && y > chat_top && y < chat_bot {
                        if let Some(ch) = a.chat.as_mut() {
                            ch.drag_y = Some(y as i32);
                        }
                    }
                }
                Msg::DragMove { y, .. } => {
                    if a.cur.is_none() {
                        if let Some(ly) = a.drag_y {
                            let dy = ly - y as i32;
                            if dy != 0 {
                                a.offset = scroll_step(
                                    ui,
                                    a.scroll,
                                    a.content_h,
                                    a.offset,
                                    a.vp_h,
                                    dy,
                                );
                                a.drag_y = Some(y as i32);
                                ui.wake(now());
                            }
                        }
                    } else if let Some(ch) = a.chat.as_mut() {
                        if let Some(ly) = ch.drag_y {
                            let dy = ly - y as i32;
                            if dy != 0 {
                                ch.offset = scroll_step(
                                    ui,
                                    ch.scroll,
                                    ch.content_h,
                                    ch.offset,
                                    a.vp_h,
                                    dy,
                                );
                                ch.drag_y = Some(y as i32);
                                ui.wake(now());
                            }
                        }
                    }
                }
                Msg::DragEnd { .. } => {
                    a.drag_y = None;
                    if let Some(ch) = a.chat.as_mut() {
                        ch.drag_y = None;
                    }
                }
                Msg::Click { node } => {
                    // 会话页返回键（app 内手势位——系统 back 链挂 3b）。点草稿框的 Click 无事
                    // 可做：置焦与光标落位都在引擎里（Release 臂定光标、Click 臂置焦），键盘
                    // 的字随后落进来。
                    let is_back = a.chat.as_ref().is_some_and(|ch| ch.back == node);
                    if is_back && a.nav.pop(ui) {
                        ui.wake(now());
                    }
                }
                Msg::DoubleClick { .. } | Msg::LongPress { .. } => {
                    // 双击/长按（总攻批 2 引擎扩域 add-only）：v1 消息页无
                    // 消费面——Click 照产已覆盖既有行为，语义面忽略。
                }
            }
        }

        // —— NavHost 推拉动画步进（在途 → 每帧推进 + 保活）。
        if a.nav.tick(ui, t_now) {
            ui.wake(t_now);
        }
        // —— 出栈完结页移交 remove + 列表刷新（Draft 角标回显；保留滚
        //    动位）。在途状态收口数据面（直落 Delivered）；回复节拍跨
        //    pop 存活（数据面入列）。
        if let Some(node) = a.nav.take_popped() {
            if let Some(c) = a.cur {
                let (p_msg, p_stage) = match a.chat.as_ref() {
                    Some(ch) => (ch.pending_msg, ch.pending_stage),
                    None => (0, 0),
                };
                if p_stage != 0 && p_stage < ST_DELIVERED {
                    a.convs[c].msgs[p_msg].status = ST_DELIVERED;
                }
                // 敲进去的草稿随会话暂存（选中的短语由 `draft` 暂存）；值面随页面子树走。
                if a.convs[c].draft.is_none() {
                    let typed = a.chat.as_ref().and_then(|ch| ui.input_text(ch.input)).unwrap_or(&[]);
                    let conv = &mut a.convs[c];
                    let n = typed.len().min(MSG_TEXT_MAX);
                    conv.typed[..n].copy_from_slice(&typed[..n]);
                    conv.typed_len = n as u8;
                }
            }
            if let Err(e) = ui.set_focus(None) {
                eprintln!("mms: focus clear err={e:?}");
            }
            if let Err(e) = ui.remove(node) {
                fail(&format!("chat remove err={e:?}"));
            }
            a.cur = None;
            a.chat = None;
            if let Err(e) = build_rows(ui, a) {
                fail(&format!("rows rebuild err={e:?}"));
            }
            ui.wake(t_now);
        }

        // —— 组件事件消费（widget_react 已派——此处纯 app 面）：chip
        //    点选（value = 翻转后 selected 位）/ Send。
        let evs = ui.take_events();
        for ev in evs.iter() {
            if ev.event == EV_SEND {
                send_draft(ui, a);
            } else if let Some(i) = phrase_index(ev.event) {
                phrase_tap(ui, a, i, ev.value == 1);
            }
        }

        // —— 发送瞬态行反馈节拍（Sending → Sent → Delivered）。
        let status_due = a.chat.as_ref().and_then(|ch| ch.status_dl);
        if let Some(dl) = status_due {
            if t_now >= dl {
                let (p_node, p_msg, p_stage) = match a.chat.as_ref() {
                    Some(ch) => (ch.pending_node, ch.pending_msg, ch.pending_stage),
                    None => (None, 0, 0),
                };
                let mut acted = false;
                if let Some(c) = a.cur {
                    match p_stage {
                        ST_SENDING => {
                            a.convs[c].msgs[p_msg].status = ST_SENT;
                            if let Some(n) = p_node {
                                if let Err(e) = ui.set_text(n, b"Sent") {
                                    eprintln!("mms: status set err={e:?}");
                                }
                            }
                            if let Some(ch) = a.chat.as_mut() {
                                ch.pending_stage = ST_SENT;
                                ch.status_dl = Some(t_now + SENT_NS);
                            }
                            acted = true;
                        }
                        ST_SENT => {
                            a.convs[c].msgs[p_msg].status = ST_DELIVERED;
                            if let Some(n) = p_node {
                                if let Err(e) = ui.set_text(n, b"Delivered") {
                                    eprintln!("mms: status set err={e:?}");
                                }
                            }
                            if let Some(ch) = a.chat.as_mut() {
                                ch.pending_stage = ST_DELIVERED;
                                ch.status_dl = None;
                                ch.pending_node = None;
                            }
                            acted = true;
                        }
                        _ => {}
                    }
                }
                if !acted {
                    // 空转档（在途已收口）——期限清除防忙等。
                    if let Some(ch) = a.chat.as_mut() {
                        ch.status_dl = None;
                    }
                }
                ui.wake(t_now);
            }
        }

        // —— 对端本地模拟回复节拍（跨 pop 存活——数据面入列；会话页
        //    打开则气泡同拍入列 + 滚底；列表页可见则行集刷新（末条
        //    摘要活更新）。
        if let Some((rc, dl)) = a.reply {
            if t_now >= dl {
                a.reply = None;
                let r = a.convs[rc].replies as usize % REPLIES.len();
                append_msg(ui, a, rc, false, REPLIES[r], ST_NONE);
                a.convs[rc].replies = a.convs[rc].replies.wrapping_add(1);
                if a.cur.is_none() {
                    if let Err(e) = build_rows(ui, a) {
                        fail(&format!("rows rebuild err={e:?}"));
                    }
                }
                ui.wake(t_now);
            }
        }

        // —— hint 瞬态行自撤（2s 驻留帧循环驱动）。
        let hint_due = a.chat.as_ref().and_then(|ch| ch.hint_dl);
        if let Some(dl) = hint_due {
            if t_now >= dl {
                if let Some(ch) = a.chat.as_mut() {
                    ch.hint_dl = None;
                    if let Err(e) = ui.set_text(ch.hint, b"") {
                        eprintln!("mms: hint clear err={e:?}");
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
            eprintln!("messages: text bitmap fallback n={}", text_fb);
        }
        if out.drew {
            let dmg = out.damage;
            // K>0 xor FULL 立法兜底：count==0 非空集视同整帧；首帧恒整帧清底
            // （兜底：帧缓存初值全零，dmg.full 只是 K 条矩形装不下的副产物——
            // 节点少的首帧会走 Load 增量；增量帧的补底由页底 Rect 节点负责）。
            let full = force_full || presented == 0 || dmg.full || dmg.count == 0;
            force_full = false;
            let pass = if full {
                PassDescriptor::clear(CLEAR_BG.r, CLEAR_BG.g, CLEAR_BG.b)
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
                println!("mms: first frame [appdata]");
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
        if let Some(dl) = a.chat.as_ref().and_then(|ch| ch.status_dl) {
            deadline = deadline.min(dl);
        }
        if let Some((_, dl)) = a.reply {
            deadline = deadline.min(dl);
        }
        if let Some(dl) = a.chat.as_ref().and_then(|ch| ch.hint_dl) {
            deadline = deadline.min(dl);
        }
        if let Err(e) = gui.wait(deadline) {
            fail(&format!("wait {}", e.as_str()));
        }
    }
}

// ---------------------------------------------------------------------------
// —— 纯函数单测（host 面可检——bin 链 berry-libc 的 aarch64 ELF 专属
//    asm 不可宿主执行，执行面归 QEMU/镜像冒烟）——

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_bytes_map() {
        assert_eq!(status_bytes(ST_NONE), None);
        assert_eq!(status_bytes(ST_SENDING), Some(b"Sending".as_slice()));
        assert_eq!(status_bytes(ST_SENT), Some(b"Sent".as_slice()));
        assert_eq!(status_bytes(ST_DELIVERED), Some(b"Delivered".as_slice()));
        // 「Delivered」9 字 = ST_CHARS 单源核对。
        assert_eq!(status_bytes(ST_DELIVERED).unwrap().len() as u32, ST_CHARS);
    }

    #[test]
    fn phrase_index_decodes() {
        assert_eq!(phrase_index(EV_PHRASE0), Some(0));
        assert_eq!(phrase_index(EV_PHRASE0 + 6), Some(6));
        assert_eq!(phrase_index(EV_PHRASE0 + PHRASES.len() as u32), None);
        assert_eq!(phrase_index(EV_SEND), None);
    }

    #[test]
    fn bubble_width_clamps() {
        // 短文 → 最小宽（内衬 96 + 8×24）。
        assert_eq!(bubble_w(2, 1080, false), MIN_BUBBLE_W);
        assert_eq!(bubble_w(0, 1080, true), MIN_BUBBLE_W.max(ST_CHARS * ST_CW + pattern::LISTITEM_PAD_X * 2));
        // Me 侧至少容状态行（9×16 + 96 = 240 < 288 → 仍最小宽）。
        assert_eq!(bubble_w(3, 1080, true), MIN_BUBBLE_W);
        // 正文 26 字 = 624 + 96 = 720 ≤ 上帽 810。
        assert_eq!(bubble_w(26, 1080, false), 26 * 24 + pattern::LISTITEM_PAD_X * 2);
        // 上帽 = vp_w*3/4（窄窗防御）。
        assert_eq!(bubble_w(60, 400, false), 300);
        // 最小宽不越窄窗上帽。
        assert!(bubble_w(1, 320, false) <= 320 / 4 * 3);
    }

    #[test]
    fn summary_prefix_and_cap() {
        let mut m = blank_msg();
        m.me = false;
        m.len = 6;
        m.bytes[..6].copy_from_slice(b"hello!");
        let mut out = [0u8; 24];
        let n = summary_bytes(&m, &mut out);
        assert_eq!(&out[..n], b"hello!");
        m.me = true;
        let mut out = [0u8; 24];
        let n = summary_bytes(&m, &mut out);
        assert_eq!(&out[..n], b"Me: hello!");
        // 帽 24：20 字正文 + 4 字前缀。
        m.len = 32;
        let mut out = [0u8; 24];
        let n = summary_bytes(&m, &mut out);
        assert_eq!(n, 24);
    }

}
