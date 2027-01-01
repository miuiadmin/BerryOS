//! files —— 波 4 第二件真 GUI 应用（FILES appstub 秒退壳的替换；
//! .agents/plans/2026-11-15-波4预制应用翻新实施设计.md §2.2，先例 =
//! settings 垂直切片 9035af061）。
//!
//! **使命**：双根浏览页（apps / data）+ 面包屑 chip 逐级跳层 + 过滤
//! chip（v1 固定词表降解）+ Scroll[List] 目录条目（pattern::list_item
//! 名 + 类型角标、目录在前）+ 文件条目只读详情（Dialog 降解为应用内
//! 瞬态行）。零手拼铁律：卡片/条目 = berry-ui pattern 配方
//! （[`list_item`]/[`chip`]/[`stack`]/[`top_bar`]），按压反馈色单源 =
//! pattern [`ItemState`] 五态预混表（theme.rs token 消费面），app 面
//! 零自混色、零手写 Rect 拼卡。
//!
//! **fs 面**（data 根真读 FAT12 数据盘）：`berry_sdk::fsdir` 门面
//! （`readdir_each` 分页列名、页内每名带类型 + `stat` 点到才取尺寸 +
//! `statfs` 空闲），礼物 = manifest `fs = ["rootfs"]` 词 → svcmgr fs
//! 四元装配的 `fs_handle()`（env hs[5]）。目录再长也列全（2026-11-29 分页刀
//! ——此前一页 200 字节截断、第 18 项之后看不见）；行卡只物化视口附近的
//! 一窗（[`ROWS_MAX`]），滚动出窗时整窗挪动（[`relist`]），滚得到底。
//! 纪律照 launcher layout_io：严格串行单 RPC 会话（fsclient 会话机
//! 内建——一请求一应答、txid 匹配、收侧超时毒化）、失败非致命（目录
//! 读失败 → Empty 态如实展示，页面常驻不死）。/apps 树 v1 如缺席
//! （launcher 预建 mkdir 未落——波 3 §2.2）→ Empty 如实。
//!
//! **运行时**：`berry_sdk::gui::session::UiSession` 开箱会话收编建窗 /
//! 系统矢量字库 + 符号包 / 安全区 / 圆角 / 字形暂存区 / 输入收环与呈现闭环；
//! 本文件只留 Msg 消费（行按压/滚动/点击导航）与 take_events（Up 按钮 +
//! chip 词选）。窗被系统销掉即退出（契约 C4）；`fail()` = 诊断行 + 非零退出，
//! 崩溃监督归 svcmgr app_supervise 域。首帧回执 `files: first frame`
//! （诊断面）。
//!
//! **v1 降解面**（3b/appshell 未落——详 W4-IMPL-FILES.md 差异清单）：
//! Search 无 softimed → 固定词表 chip 前缀过滤替代敲键；Dialog → 应
//! 用内瞬态行（2.5s 自撤）；无 wm back → 面包屑 chip + Up 按钮承担
//! 全部回退导航；fs 读同步阻塞帧循环（无异步 fs 面）。

use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;
use berry_sdk::app_entry;
use berry_sdk::fsdir::{
    fs_handle, readdir_each, stat as fs_stat, statfs as fs_statfs, FsErr, NAME_MAX, PATH_DEPTH_MAX,
    PATH_MAX, RPC_BUF, TYPE_DIR,
};
use berry_sdk::gui::session::{
    exit, now, AppConfig, FramePass, InputPoll, Poll, UiSession, CHECK_PERIOD_NS, EXIT_FAIL,
    EXIT_WINDOW_GONE,
};
use berry_ui::desc::{
    ButtonProps, ButtonStyle, ColProps, RectProps, RowProps, ScrollProps, TextProps, TextStyle,
};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{
    self, chip, list_item, spacer, stack, top_bar, ItemState, LISTITEM_H, LISTITEM_PAD_X, TOPBAR_H,
};
use berry_ui::theme::{Theme, Tokens};
use berry_ui::{
    NodeId, Props, TextBuf, UiError, UiMain, ViewKind, ViewSpec, ROLE_BUTTON, ROLE_LIST_ITEM,
    ROLE_TEXT,
};

/// 默认 vsync 周期（60Hz）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（S1 判词：Idle 相撤定时器 → 10s 周期兜底醒）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// 文件详情瞬态行驻留（Contacts 拨号 Toast 2s 节拍同族；2.5s 覆盖一
/// 次 vsync 唤醒余量）。
const DETAIL_HOLD_NS: u64 = 2_500_000_000;

/// glyph scratch 容量（堆置——paint 对超容 run 截断尾字形；本页最长
/// run = 详情行 ~44 字形，256 富余）。
const SCRATCH_GLYPHS: usize = 256;

/// 目录条目数帽（堆上 Vec 的硬顶）：取协议构造上界之内——FAT 目录 ≤ 16 簇
/// × 64 项 = 1024（fsmgr DIR_CHAIN_MAX × 2 KiB 簇 ÷ 32 字节项），RAM 目录
/// ≤ 目录帽 17 + 文件帽 9，根 overlay = RAM 根 + FAT 根 16 项 + 1 个未落盘
/// 的 staging 名。到帽即停止续页（v1 几何下到不了）。
const ENTRIES_MAX: usize = 1024;

/// 行窗口帽（同一时刻物化的行卡数上限：MAX_NODES=512 预算——骨架 ~60 +
/// 行 ×11 → 24 行 ≈ 324）。目录比窗口长时只物化视口附近的一窗逻辑行，
/// 内容高照全部可见行给，滚动出窗即整窗挪动（[`window_for`]）。
const ROWS_MAX: usize = 24;

/// 面包屑层级帽（wire path 深帽 PATH_DEPTH_MAX=8 内留一段余量——apps
/// 根的 "apps" 段占 1）。
const NAV_DEPTH_MAX: usize = PATH_DEPTH_MAX - 1;

/// 过滤词表字母帽（chip 行宽预算：all + 6 字母 ≤ 7 chips）。
const FILTER_MAX: usize = 6;

/// 显示名截断（行宽预算：20 字 × 16px = 320px < 行宽）。
const NAME_DISP_MAX: usize = 20;

/// 面包屑 chip 标签截断（chip 行宽预算）。
const CRUMB_MAX: usize = 8;

/// 紧凑档行卡高（16vp：S8x16 名字行上下各 16px 留白）——纯文本行（名 + 角标都是
/// S8x16，16 + 16 + 16），不装组件 kind。big 档取 pattern 的 `LISTITEM_H`（Card kind
/// 的内建行高 144 = 48vp，两档同值）；紧凑档不取它——144px 的行卡在 512 行视口的
/// 136 行列表区里两行就溢出到状态行上。
const COMPACT_ROW_H: u32 = 48;

// —— 事件 ID 面（props on_tap 携载——take_events 消费锚）——
/// TopBar 尾 Up 按钮（Button kind on_tap）。
const EV_UP: u32 = 1;
/// 面包屑 chip 基址（chip i = 层级 i；帽 = 槽位 12 内）。
const EV_CRUMB: u32 = 16;
/// 过滤 chip 基址（chip 0 = all，1..=FILTER_MAX = 首字母）。
const EV_FILTER: u32 = 32;

// —— 空态文案（ASCII；如实的诚实边界）——
const MSG_NO_FS: &str = "fs not available";
const MSG_NO_APPS: &str = "apps tree absent";
const MSG_EMPTY: &str = "empty";
const MSG_FS_ERR: &str = "fs error";

/// 诊断 + 非零退出收口（svcmgr 收到非零码打 exit code 行；槽位随 reap 释放、窗随
/// DETACH 对账销掉（契约 C4/C7））。
fn fail(what: &str) -> ! {
    eprintln!("files: {what}");
    exit(EXIT_FAIL)
}

// ---------- 纯函数面（路径/格式化/排序/词表——host 可测） ----------

/// u32 → 十进制 ASCII（定容写出，返回有效长；0 → "0"）。
fn dec_bytes(v: u32, out: &mut [u8; 12]) -> usize {
    if v == 0 {
        out[0] = b'0';
        return 1;
    }
    let mut tmp = [0u8; 12];
    let mut i = 0usize;
    let mut x = v;
    while x > 0 && i < tmp.len() {
        tmp[i] = b'0' + (x % 10) as u8;
        x /= 10;
        i += 1;
    }
    let mut n = 0usize;
    while i > 0 {
        i -= 1;
        out[n] = tmp[i];
        n += 1;
    }
    n
}

/// 名首字节归一大写（过滤词表键：a-z → A-Z，其余原样）。
fn name_key(b: u8) -> u8 {
    if b.is_ascii_lowercase() {
        b - 32
    } else {
        b
    }
}

/// 单条目录项（名全量留存——路径拼段与显示截断单源；类型取自 READDIR 页
/// ——定型不逐名 STAT；文件尺寸点到才问）。
#[derive(Clone, Copy)]
struct Ent {
    name: [u8; NAME_MAX],
    len: usize,
    is_dir: bool,
}

impl Ent {
    fn name(&self) -> &[u8] {
        &self.name[..self.len]
    }
}

/// 目录读取产物：条目（排序后——目录在前、名升序）+ 空态文案。
struct Dir {
    ents: Vec<Ent>,
    msg: Option<&'static str>,
}

impl Dir {
    fn new() -> Self {
        Dir { ents: Vec::new(), msg: None }
    }

    /// 清空（条目与文案）。
    fn clear(&mut self) {
        self.ents.clear();
        self.msg = None;
    }

    /// 条目数。
    fn len(&self) -> usize {
        self.ents.len()
    }

    /// 收一项（READDIR 页序）。到帽拒收、返回 false——调用方据此停止续页。
    fn push(&mut self, name: &[u8], is_dir: bool) -> bool {
        if self.ents.len() >= ENTRIES_MAX {
            return false;
        }
        let l = name.len().min(NAME_MAX);
        let mut b = [0u8; NAME_MAX];
        b[..l].copy_from_slice(&name[..l]);
        self.ents.push(Ent { name: b, len: l, is_dir });
        true
    }

    /// 排序：目录在前，名 bytewise 升序（稳定排序——同键保持页序）。
    fn sort(&mut self) {
        self.ents.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name().cmp(b.name())));
    }

    /// 过滤词表（当前条目集首字母去重升序，帽 FILTER_MAX——「固定过滤
    /// 词表降解」的确定性派生面：无敲键，点选前缀过滤）。
    fn letters(&self) -> ([u8; FILTER_MAX], usize) {
        let mut out = [0u8; FILTER_MAX];
        let mut k = 0usize;
        for e in &self.ents {
            let key = name_key(e.name[0]);
            if !key.is_ascii_alphanumeric() {
                continue;
            }
            let mut j = 0usize;
            while j < k && out[j] < key {
                j += 1;
            }
            if j < k && out[j] == key {
                continue;
            }
            if k >= FILTER_MAX {
                break;
            }
            let mut m = k;
            while m > j {
                out[m] = out[m - 1];
                m -= 1;
            }
            out[j] = key;
            k += 1;
        }
        (out, k)
    }

    /// 过滤命中（首字母前缀，大小写归一；filter=None 全过）。
    fn matches(&self, i: usize, filter: Option<u8>) -> bool {
        match filter {
            None => true,
            Some(k) => name_key(self.ents[i].name[0]) == k,
        }
    }
}

/// 子项全径拼接（wire + NUL + 名——单源自由函数；名 ≤ NAME_MAX 由服
/// 务端名域保证，调用方帽内防御）。
fn wire_child(wire: &[u8], name: &[u8], out: &mut [u8]) -> usize {
    let mut n = wire.len();
    out[..n].copy_from_slice(wire);
    if n > 0 {
        out[n] = 0;
        n += 1;
    }
    let l = name.len().min(NAME_MAX);
    out[n..n + l].copy_from_slice(&name[..l]);
    n + l
}

/// 浏览根（双根页两入口；wire 路径前缀的单源）。
#[derive(Clone, Copy, PartialEq)]
enum Root {
    /// RAM 树 /apps（launcher 预建未落则 READDIR Noent → Empty 如实）。
    Apps,
    /// 数据盘根 = fsmgr overlay 全景（"/"——FAT12 数据盘挂载位；空
    /// wire 即根，C-1 刀 5 立法）。
    Data,
}

impl Root {
    /// 根标签（面包屑 chip 1 + 双根页条目名）。
    fn label(&self) -> &'static [u8] {
        match self {
            Root::Apps => b"apps",
            Root::Data => b"data",
        }
    }
}

/// 文件详情瞬态行（Dialog 的 v1 应用内降解——驻留 `DETAIL_HOLD_NS`
/// 自撤，帧循环节拍驱动）。
struct Detail {
    text: [u8; 64],
    len: usize,
    until: u64,
}

impl Detail {
    fn new() -> Self {
        Detail { text: [0; 64], len: 0, until: 0 }
    }
    fn active(&self) -> bool {
        self.len > 0
    }
    fn clear(&mut self) {
        self.len = 0;
    }
}

/// 应用导航/数据状态（单源——refresh 全量重建动态面的依据）。
struct St {
    /// 双根页位（true = apps/data 两行；false = 目录浏览）。
    home: bool,
    root: Root,
    segs: [[u8; NAME_MAX]; NAV_DEPTH_MAX],
    lens: [usize; NAV_DEPTH_MAX],
    depth: usize,
    dir: Dir,
    filter: Option<u8>,
    /// 行窗口首行（逻辑行号 = 过滤命中序；0 = 列表头）。同一时刻只物化
    /// 逻辑行 [win_lo, win_lo + 行数) 的一窗行卡（节点预算 [`ROWS_MAX`]），
    /// 内容高照全部可见行给——滚动出窗时整窗挪动（[`relist`]）。
    win_lo: usize,
    /// 数据盘空闲（STATFS 真值缓存——首次进 data 根取一次；卷级量，
    /// 浏览期不变）。
    free_kib: Option<u32>,
    detail: Detail,
    /// Scroll 偏移/内容高（refresh 归零）。
    offset: u32,
    content_h: u32,
    /// 行按压态（逻辑行号——窗口挪动后仍对得上；refresh 清）。
    pressed: Option<usize>,
    /// 列表拖滚跟手样本（refresh 清——重建即中止滚动手势）。
    drag_y: Option<u32>,
}

impl St {
    fn new() -> Self {
        St {
            home: true,
            root: Root::Data,
            segs: [[0; NAME_MAX]; NAV_DEPTH_MAX],
            lens: [0; NAV_DEPTH_MAX],
            depth: 0,
            dir: Dir::new(),
            filter: None,
            win_lo: 0,
            free_kib: None,
            detail: Detail::new(),
            offset: 0,
            content_h: 0,
            pressed: None,
            drag_y: None,
        }
    }

    /// 当前目录 wire 路径（NUL 连接段——fsproto path_valid 形；data 根
    /// = 空 wire 即根寻址）。
    fn wire(&self, out: &mut [u8]) -> usize {
        let mut n = 0usize;
        if self.root == Root::Apps {
            out[..4].copy_from_slice(b"apps");
            n = 4;
        }
        for i in 0..self.depth {
            if n > 0 {
                out[n] = 0;
                n += 1;
            }
            let l = self.lens[i];
            out[n..n + l].copy_from_slice(&self.segs[i][..l]);
            n += l;
        }
        n
    }

    /// 当前 wire 路径长（PATH_MAX 域帽执法的度量面——零写测长）。
    fn wire_len(&self) -> usize {
        let mut n = if self.root == Root::Apps { 4 } else { 0 };
        for i in 0..self.depth {
            n += 1 + self.lens[i]; // NUL + 段
        }
        n
    }

    /// 压层（返回 false = 深帽/路径长帽拒——调用方不动；PATH_MAX 单源
    /// 域帽：超帽路径服务端 path_valid 拒，客户端先拒免白跑 RPC）。
    fn push_seg(&mut self, name: &[u8]) -> bool {
        if self.depth >= NAV_DEPTH_MAX {
            return false;
        }
        let l = name.len().min(NAME_MAX);
        let sep = if self.wire_len() > 0 { 1 } else { 0 };
        if self.wire_len() + sep + l > PATH_MAX {
            return false;
        }
        self.segs[self.depth][..l].copy_from_slice(&name[..l]);
        self.lens[self.depth] = l;
        self.depth += 1;
        true
    }
}

/// 目录真读（READDIR 逐页取齐——页内每名带类型，定型不再逐名 STAT；fsclient
/// 严格串行单会话，阻塞最坏 = 每页 FS_COMMIT_CAP_NS 90s——TCG 链走查成本，
/// v1 同步降解）。失败非致命：`msg` 空态文案如实（layout_io 三约束纪律）；
/// 取页中途失败 = 整个目录按失败论（已收的条目清掉，不出半截列表）。
fn read_dir(h: u32, wire: &[u8], noent_msg: &'static str, dir: &mut Dir) {
    dir.clear();
    if h == 0 {
        dir.msg = Some(MSG_NO_FS);
        return;
    }
    let r = readdir_each(h, wire, |name, ty| {
        if name.is_empty() || name.len() > NAME_MAX {
            return true; // 防御：不合名域的项不入、接着收（服务端名域已执法）
        }
        dir.push(name, ty == TYPE_DIR) // 到帽 = false：停止续页
    });
    let msg = match r {
        Ok(()) => None,
        Err(FsErr::Noent) => Some(noent_msg),
        Err(FsErr::NoFs) => Some(MSG_NO_FS),
        Err(_) => Some(MSG_FS_ERR),
    };
    if let Some(m) = msg {
        dir.clear();
        dir.msg = Some(m);
        return;
    }
    dir.sort();
    if dir.len() == 0 {
        dir.msg = Some(MSG_EMPTY);
    }
}

// ---------- UI 面 ----------

/// ItemState 五态底色 → Color（pattern 单源表消费——app 零自混色）。
fn state_color(s: ItemState) -> Color {
    let c = s.bg();
    Color { r: (c >> 16) as u8, g: (c >> 8) as u8, b: c as u8 }
}

/// Text 叶 spec（settings `text_spec` 同形；超 TEXT_INLINE=64B loud）。
fn text_spec(text: &[u8], fg: Color, scale: FontSize) -> Result<ViewSpec, UiError> {
    Ok(ViewSpec {
        kind: ViewKind::Text,
        key: 0,
        props: Props::Text(TextProps {
            style: TextStyle { fg, bg: None, scale, px_size: 0 },
            text: TextBuf::new(text)?,
        }),
    })
}

/// Col 容器 spec。
fn col_spec(w: Option<u32>, h: Option<u32>, gap: u32, cross: CrossAlign) -> ViewSpec {
    ViewSpec {
        kind: ViewKind::Col,
        key: 0,
        props: Props::Col(ColProps { gap, w, h, cross }),
    }
}

/// 档位几何（档位由调用方按显示尺寸判——OH 1080×1920 big / 800×600 紧凑）。
#[derive(Clone, Copy)]
struct Metrics {
    big: bool,
    content_w: u32,
    /// 次级文案的行高（空态文案 `MSG_*` / `no match` 的那一行；也是空态的 Scroll 内容高）。
    /// 紧凑档 32（S8x16 文案坐在 32 高的带里——改前值）、大档 32（S16x32 字格高）。
    line_h: u32,
    /// 行卡高（紧凑档 16vp：定高列表区 `list_h` 按它预算；行卡与 Scroll 内容高
    /// 都取这一个值——berry-ui v1 没有 clip 面，列表溢出定高区会直接画到状态行与
    /// 详情行上，所以 `list_h` 的预算行高必须与行卡实际行高同源）。
    row_h: u32,
    row_gap: u32,
    /// 面包屑行高：装着 Up 按钮（Button kind）与 chip——取 `max(geom().button_h,
    /// geom().chip_h)`：紧凑 max(48, 32) = 48（改前值）、大档 max(144, 96) = 144。
    crumb_h: u32,
    /// 过滤词表行高：只装 chip——大档取 `geom().chip_h` = 96；紧凑档 48（改前值，
    /// 32 高的 chip 在 48 的行里居中——逐像素不变）。
    filter_h: u32,
    /// 状态行（items / free，次级色）的带高：紧凑 32（S8x16 坐在 32 高的带里——改前值）、
    /// 大档 32（S16x32）。
    status_h: u32,
    /// 详情瞬态行（`NAME - file - N B`，主色）的带高：紧凑 32（改前值）、大档 48（S24x48）。
    detail_h: u32,
    list_h: u32,
    name_size: FontSize,
    meta_size: FontSize,
    /// 详情行的字号（主色正文）：紧凑 S8x16（= meta_size，改前值）、大档 S24x48。
    detail_size: FontSize,
    chip_gap: u32,
}

fn metrics(vp_w: u32, vp_h: u32, big: bool, d: berry_ui::Density) -> Metrics {
    let g = berry_ui::KindGeom::at(d);
    if big {
        let content_w = vp_w.saturating_sub(96); // 16vp×2 padding
        // 行高随组件密度（`geom()`）走，不再写死 48：
        // 面包屑行 = TopBar 168 + 24 缝之后的第一行，装 Up 按钮与 chip，高 = max(144, 96) = 144；
        // 过滤行只装 chip，高 96；状态行 S16x32 高 32；详情行 S24x48 高 48。
        // 恒高带 = 168 + 24 + 144 + 12 + 96 + 12 + 12 + 32 + 12 + 48 + 24 底 pad = 584；余给列表
        //（1668 高的视口 → 1084，行距 156 可见 6.95 行；改前写死 444 → 1224）。
        let crumb_h = g.button_h.max(g.chip_h);
        let filter_h = g.chip_h;
        let (status_h, detail_h) = (FontSize::S16x32.cell_h() as u32, FontSize::S24x48.cell_h() as u32);
        let fixed = TOPBAR_H
            + 24
            + crumb_h
            + 12
            + filter_h
            + 12
            + 12
            + status_h
            + 12
            + detail_h
            + 24;
        let list_h = vp_h.saturating_sub(fixed);
        Metrics {
            big: true,
            content_w,
            line_h: FontSize::S16x32.cell_h() as u32,
            row_h: LISTITEM_H,
            row_gap: 12,
            crumb_h,
            filter_h,
            status_h,
            detail_h,
            list_h,
            name_size: FontSize::S24x48,
            meta_size: FontSize::S16x32,
            detail_size: FontSize::S24x48,
            chip_gap: 16,
        }
    } else {
        let content_w = vp_w.saturating_sub(32).max(8);
        let list_h = vp_h.saturating_sub(168 + 12 + 48 + 8 + 48 + 8 + 32 + 8 + 32 + 12);
        Metrics {
            big: false,
            content_w,
            line_h: 32,
            row_h: COMPACT_ROW_H,
            row_gap: 8,
            crumb_h: 48,
            filter_h: 48,
            status_h: 32,
            detail_h: 32,
            list_h,
            name_size: FontSize::S8x16,
            meta_size: FontSize::S8x16,
            detail_size: FontSize::S8x16,
            chip_gap: 8,
        }
    }
}

/// 内容行的命中登记数：内容行本体加它的五个子节点（左 pad 留白、名、flex 留白、角标、右 pad 留白）。
const ROW_HITS: usize = 6;

/// 行命中注册（Msg 命中面到行注册表；launcher `row_index_of` 同律：行卡面上的每个节点都归本格；press = 五态按压层 Rect 节点）。
/// 引擎把按下点上报为包含该点的最深节点：卡身与按压层在 z 序上被内容行整幅盖住、永远不是上报到的那个；内容行自己的留白与文字是它的子节点，按在留白或文字上时上报的是子节点本身、不是内容行。
/// 所以内容行与它的每个子节点都必须在表里——漏登一个，它盖住的那片像素就点不动（1 像素高的留白经交叉轴居中后占的正是行心那一条线）。
#[derive(Clone, Copy)]
struct RowReg {
    /// 内容行本体与它的全部子节点（与 `build_row` 往内容行里加节点的次序一致）。
    hits: [NodeId; ROW_HITS],
    press: NodeId,
}

/// 页面句柄（骨架一次落定；动态面 = crumb/filter/list 三锚的子树重建；
/// 可选位 = 双根页/重建间隙的缺席态——NodeId 无公共零值构造）。
struct Page {
    crumb_anchor: NodeId,
    filter_anchor: NodeId,
    scroll: NodeId,
    list_col: NodeId,
    status: NodeId,
    detail: NodeId,
    /// 当前 Up 按钮（双根页无；随面包屑行重建，press_map 同步重挂）。
    up_btn: Option<NodeId>,
    crumb_row: Option<NodeId>,
    filter_row: Option<NodeId>,
    /// 物化的行卡（下标 = 窗内行号；逻辑行号 = 窗口首行 + 下标）。
    kids: [Option<NodeId>; ROWS_MAX],
    /// 行卡之外的列表区子节点：0 = 顶部留白（把窗内首行顶到它的内容
    /// 坐标），1 = 空态文案；`extras_n` = 已用数。
    extras: [Option<NodeId>; 2],
    extras_n: usize,
    rows: [Option<RowReg>; ROWS_MAX],
    rows_n: usize,
    m: Metrics,
    t: Tokens,
}

/// 建骨架（一次）：TopBar（pattern 配方）+ 面包屑/过滤/列表三锚 + 状态
/// 与详情两行。Err = 容量/文本域违例 → 调用方 fail 收口。
fn build(ui: &mut UiMain, big: bool) -> Result<Page, UiError> {
    let (vp_w, vp_h) = ui.viewport();
    let m = metrics(vp_w, vp_h, big, ui.density());
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    // 页骨架 = Stack[不透明页底, 内容 Col]（browser/contacts 页底同形）：页底 Rect
    // w/h None 吃满页，页域任意 damage 恒有补底源——增量帧里空出来的区域
    // （列表滚动让出的行位、详情瞬态行自撤）重画成页底色，不留旧像素；帧循环
    // 的首帧恒整帧清底只作兜底。
    let page_stack = stack(ui, root)?;
    ui.add(
        page_stack,
        ViewSpec {
            kind: ViewKind::Rect,
            key: 0,
            props: Props::Rect(RectProps { bg: t.bg_page, w: None, h: None, radius: 0 }),
        },
    )?;
    let page = ui.add(page_stack, col_spec(Some(vp_w), Some(vp_h), 0, CrossAlign::Center))?;
    // TopBar（pattern 配方——56vp 高、标题起始 16vp）。
    top_bar(ui, page, &t, b"Files", &[])?;
    spacer(ui, page, 1, if big { 24 } else { 12 })?;
    // 面包屑锚（行级重建：Up 按钮 + 逐层 chip）。
    let crumb_anchor = ui.add(page, col_spec(Some(m.content_w), None, 0, CrossAlign::Start))?;
    spacer(ui, page, 1, if big { 12 } else { 8 })?;
    // 过滤词表锚（v1 Search 降解——chip 行）。
    let filter_anchor = ui.add(page, col_spec(Some(m.content_w), None, 0, CrossAlign::Start))?;
    spacer(ui, page, 1, if big { 12 } else { 8 })?;
    // 列表区：定高 Row（十字轴 Stretch 把列表区高给 Scroll 当视口高）→ Scroll（offset/clip 面）→ 行列。
    // 不用 Col：Col 主轴给子的可用高取子的内在高，而 Scroll 的内在高就是 content_height——给真内容高时 Scroll 会撑成内容那么高、画到状态行与详情行上。
    let zone = ui.add(
        page,
        ViewSpec {
            kind: ViewKind::Row,
            key: 0,
            props: Props::Row(RowProps { gap: 0, w: Some(m.content_w), h: Some(m.list_h), cross: CrossAlign::Stretch }),
        },
    )?;
    let scroll = ui.add(
        zone,
        ViewSpec {
            kind: ViewKind::Scroll,
            key: 0,
            props: Props::Scroll(ScrollProps { content_height: 0, offset_y: 0 }),
        },
    )?;
    let list_col = ui.add(scroll, col_spec(Some(m.content_w), None, m.row_gap, CrossAlign::Stretch))?;
    spacer(ui, page, 1, if big { 12 } else { 8 })?;
    // 状态行（items/free——定高容器内 Text，空文不塌）：次级色、次级字号（紧凑 S8x16
    // 坐在 32 高的带里；大档 S16x32 恰 32 高）。
    let status_zone = ui.add(page, col_spec(Some(m.content_w), Some(m.status_h), 0, CrossAlign::Start))?;
    let status = ui.add(status_zone, text_spec(b"apps + data", t.font_secondary, m.meta_size)?)?;
    let _ = ui.set_a11y(status, ROLE_TEXT, b"status");
    spacer(ui, page, 1, if big { 12 } else { 8 })?;
    // 详情瞬态行（Dialog 的 v1 应用内降解——文件条目只读详情，2.5s 自撤）：主色正文
    // 字号（紧凑 S8x16 / 大档 S24x48），带高随字号（32 / 48）。
    let detail_zone = ui.add(page, col_spec(Some(m.content_w), Some(m.detail_h), 0, CrossAlign::Start))?;
    let detail = ui.add(detail_zone, text_spec(b"", t.font_primary, m.detail_size)?)?;
    let _ = ui.set_a11y(detail, ROLE_TEXT, b"detail");
    Ok(Page {
        crumb_anchor,
        filter_anchor,
        scroll,
        list_col,
        status,
        detail,
        up_btn: None,
        crumb_row: None,
        filter_row: None,
        kids: [None; ROWS_MAX],
        extras: [None; 2],
        extras_n: 0,
        rows: [None; ROWS_MAX],
        rows_n: 0,
        m,
        t,
    })
}

/// 单行装配（零手拼铁律：条目本体 = pattern::list_item Card；按压层 =
/// Stack 面层 Rect（pattern app_bar/top_bar 同款叠层习语），色单源 =
/// ItemState 五态表；内容行 = [pad, 名, 推位, 类型角标, pad]）。
#[allow(clippy::too_many_arguments)]
fn build_row(
    ui: &mut UiMain,
    page: &mut Page,
    name: &[u8],
    is_dir: bool,
) -> Result<usize, UiError> {
    if page.rows_n >= ROWS_MAX {
        return Ok(0); // 窗满静默止（窗口外的逻辑行不物化——调用方按窗口取行）
    }
    let t = page.t;
    let m = page.m;
    let idx = page.rows_n;
    // 显示名截断（全量名留 St——路径拼段单源）。
    let dn = &name[..name.len().min(NAME_DISP_MAX)];
    let badge: &[u8] = if is_dir { b"DIR" } else { b"FILE" };
    let sk = stack(ui, page.list_col)?;
    // 卡片本体：big 档用 pattern::list_item（Card 内建行高 LISTITEM_H = 144，与 m.row_h
    // 同值；两档都不随密度变——Card 的内建行高是 pattern 的 48vp 常量）；紧凑档用定高
    // Rect——Card 的内建行高是常量 144，48 行的行卡若仍用它，
    // 每行 Stack 会被撑到 144、Scroll 的裁剪矩形（= content_height）里放不下第二行。
    // 大档行内：名 S24x48（48 高）+ 角标 S16x32（32 高）在 144 高的行里十字轴居中；
    // 紧凑档名与角标都是 S8x16。宽：内容宽 − 2×48 pad − 4×16 缝 = 824 给名 + 角标，
    // 角标 S16x32 实测 DIR 46 / FILE 56，名至多 20 字（S24x48 实测小写 433、大写 530）
    // ——都放得下。
    if page.m.big {
        list_item(ui, sk, &t)?;
    } else {
        ui.add(
            sk,
            ViewSpec {
                kind: ViewKind::Rect,
                key: 0,
                props: Props::Rect(RectProps { bg: state_color(ItemState::Normal), w: Some(m.content_w), h: Some(m.row_h), radius: 0 }),
            },
        )?;
    }
    // 五态按压层（Normal = 卡面白——常态隐形；Pressed = brand 20% 预混）。
    let press = ui.add(
        sk,
        ViewSpec {
            kind: ViewKind::Rect,
            key: 0,
            props: Props::Rect(RectProps {
                bg: state_color(ItemState::Normal),
                w: None,
                h: None, radius: 0 }),
        },
    )?;
    // 内容行（置顶层——文本盖按压层之上）。
    let crow = ui.add(
        sk,
        ViewSpec {
            kind: ViewKind::Row,
            key: 0,
            props: Props::Row(RowProps {
                gap: m.chip_gap,
                w: Some(m.content_w),
                h: Some(m.row_h),
                cross: CrossAlign::Center,
            }),
        },
    )?;
    // 内容行的五个子节点（左 pad、名、flex、角标、右 pad）句柄全部留下：行命中面就是卡面，这五个里任何一个被上报为命中节点都要归到本行（见 `RowReg`）。
    let sp_l = spacer(ui, crow, LISTITEM_PAD_X, 1)?;
    let name_node = ui.add(crow, text_spec(dn, t.font_primary, m.name_size)?)?;
    // 名与角标的宽按引擎实测（`Ui::text_width_px`：矢量引擎在位就是落笔的宽，不在位退回
    // 点阵度量）。原先按「字节数 × 字格宽」估：矢量字的大写名比估值宽，长名把角标推出行外
    //（收尾后的遗漏审计）。
    let name_w = ui.text_width_px(dn, m.name_size);
    let badge_w = ui.text_width_px(badge, m.meta_size);
    let flex = m
        .content_w
        .saturating_sub(2 * LISTITEM_PAD_X)
        .saturating_sub(name_w)
        .saturating_sub(badge_w)
        .saturating_sub(4 * m.chip_gap);
    let sp_f = spacer(ui, crow, flex, 1)?;
    let badge_node = ui.add(crow, text_spec(badge, t.font_secondary, m.meta_size)?)?;
    let sp_r = spacer(ui, crow, LISTITEM_PAD_X, 1)?;
    let _ = ui.set_a11y(name_node, ROLE_LIST_ITEM, dn);
    page.rows[idx] = Some(RowReg { hits: [crow, sp_l, name_node, sp_f, badge_node, sp_r], press });
    page.kids[idx] = Some(sk);
    page.rows_n += 1;
    Ok(idx)
}

/// 动态面全量重建（导航/过滤/空态后调用——crumb 行、过滤行、列表行、
/// 状态/详情文本、Scroll 几何；子树 remove 连带 a11y/press 清理 = 引
/// 擎 D12 面，重建面零泄漏）。
fn refresh(ui: &mut UiMain, page: &mut Page, st: &mut St) {
    // 换代收口：滚动归零 + 窗口回表头 + 按压/拖滚态清（行注册表已换代）——
    // 先于重建（重建按当前偏移铺 Scroll）。
    st.offset = 0;
    st.win_lo = 0;
    st.pressed = None;
    st.drag_y = None;
    if let Err(e) = refresh_inner(ui, page, st) {
        fail(&format!("refresh err={e:?}"));
    }
    ui.wake(now());
}

fn refresh_inner(ui: &mut UiMain, page: &mut Page, st: &mut St) -> Result<(), UiError> {
    let m = page.m;

    // —— 面包屑行（Up 按钮 + 逐层 chip；chip i = 层级 i）。
    // 行高 `crumb_h` = max(Button 高, chip 高)（紧凑 48 / 大档 144，chip 在行里居中）。
    // 宽（大档，内容宽 984；按钮与 chip 的宽都由引擎按标签实宽定）：Up 192 + 16 +
    // Files 138 + 16 + 根片 apps 144 / data 136 + 16 = 522；余 462 给层片——每片
    // ≤ 8 字：实测 8 字小写 230、6 字 181。深度 1 恒放得下；深度 2 两片各 ≤ 6 字放得下
    //（900）、两片都 8 字越出 14；深度 ≥ 3 越出（面包屑是单行、引擎 v1 没有换行容器，
    // 越出的片画到内容区右缘之外）。紧凑档同形：182 + 85 × 层数 ≤ 768 → 深度 ≤ 6。
    // 大档能见到的层数因此比紧凑档少——见 IMP-apps-a.md「没做」一节。——
    if let Some(c) = page.crumb_row {
        ui.remove(c)?;
    }
    page.up_btn = None;
    let crumb = ui.add(
        page.crumb_anchor,
        ViewSpec {
            kind: ViewKind::Row,
            key: 0,
            props: Props::Row(RowProps {
                gap: m.chip_gap,
                w: Some(m.content_w),
                h: Some(m.crumb_h),
                cross: CrossAlign::Center,
            }),
        },
    )?;
    page.crumb_row = Some(crumb);
    if !st.home {
        // Up 按钮（Button kind——on_tap 事件 + PressedVis 按压视觉均引
        // 擎内建；「TopBar 右 icon_button=Up」的 v1 承载位注：top_bar
        // 动作位 = Icon kind 无注册字形不可见，故承载于此行首）。
        let up = ui.add(
            crumb,
            ViewSpec {
                kind: ViewKind::Button,
                key: 0,
                props: Props::Button(ButtonProps {
                    label: TextBuf::new(b"Up")?,
                    style: ButtonStyle::Filled,
                    on_tap: EV_UP,
                }),
            },
        )?;
        let _ = ui.set_a11y(up, ROLE_BUTTON, b"up one level");
        page.up_btn = Some(up);
    }
    // 层 chip 0 = Files（双根页位）。
    chip(ui, crumb, b"Files", st.home, EV_CRUMB)?;
    if !st.home {
        let mut lab = [0u8; CRUMB_MAX];
        let rl = root_label(&st.root, &mut lab);
        chip(ui, crumb, &lab[..rl], st.depth == 0, EV_CRUMB + 1)?;
        for i in 0..st.depth {
            let mut lab = [0u8; CRUMB_MAX];
            let l = seg_label(st, i, &mut lab);
            chip(ui, crumb, &lab[..l], i + 1 == st.depth, EV_CRUMB + 2 + i as u32)?;
        }
    }
    // Up 按钮按压视觉（engine press_map——Button 在 visual 白名单，色
    // 单源 = paint PressedVis 查表；整表替换语义随重建重挂）。
    match page.up_btn {
        Some(up) => ui.set_press_map(&[(up, up)])?,
        None => ui.set_press_map(&[])?,
    }

    // —— 过滤词表行（v1 Search 降解：all + 首字母 chip 前缀过滤）——
    if let Some(f) = page.filter_row {
        ui.remove(f)?;
        page.filter_row = None;
    }
    if !st.home && st.dir.len() > 0 {
        let (letters, k) = st.dir.letters();
        // 只装 chip：行高 = `filter_h`（紧凑 48 / 大档 96 = chip 高）。大档宽：all 96 +
        // 16 + 至多 6 枚字母片（单字母 72~74 + 16）≤ 652 < 内容宽 984。
        let frow = ui.add(
            page.filter_anchor,
            ViewSpec {
                kind: ViewKind::Row,
                key: 0,
                props: Props::Row(RowProps {
                    gap: m.chip_gap,
                    w: Some(m.content_w),
                    h: Some(m.filter_h),
                    cross: CrossAlign::Center,
                }),
            },
        )?;
        chip(ui, frow, b"all", st.filter.is_none(), EV_FILTER)?;
        for j in 0..k {
            let lb = [letters[j], 0];
            chip(ui, frow, &lb[..1], st.filter == Some(letters[j]), EV_FILTER + 1 + j as u32)?;
        }
        page.filter_row = Some(frow);
    }

    // —— 列表行（双根页两固定行 / 目录条目：目录在前 + 过滤命中；长目录
    //    只物化视口附近的一窗）——
    relist(ui, page, st)?;

    // —— 状态行（items n（of total）/ free m KiB）——文案拼装是纯函数
    //（`status_line`，字面量长度单源），这里只喂输入、把结果落到节点 ——
    let (sb, sn) = status_line(StatusInputs {
        home: st.home,
        data_root: st.root == Root::Data,
        vis: vis_count(st) as u32,
        total: st.dir.len() as u32,
        free_kib: st.free_kib,
    });
    ui.set_text(page.status, &sb[..sn as usize])?;

    // —— 详情瞬态行（清除态 = 空文；活跃态由触发点 set_text）——
    if !st.detail.active() {
        ui.set_text(page.detail, b"")?;
    }
    Ok(())
}

/// 行距（行卡高 + 缝）：逻辑行 r 的内容坐标 = r × 行距（Scroll 减去偏移
/// 后就是视口坐标）。
fn row_pitch(m: &Metrics) -> u32 {
    m.row_h + m.row_gap
}

/// 可见逻辑行数（过滤命中数；根页恒 2）——窗口、内容高与状态行的共同口径。
fn vis_count(st: &St) -> usize {
    if st.home {
        return 2;
    }
    (0..st.dir.ents.len()).filter(|&i| st.dir.matches(i, st.filter)).count()
}

/// 视口里的逻辑行区间（含上下缘半露的行）：[首行, 末行]。
fn viewport_rows(vis: usize, offset: u32, m: &Metrics) -> (usize, usize) {
    let s = row_pitch(m);
    let first = (offset / s) as usize;
    let last = (offset.saturating_add(m.list_h).saturating_sub(1) / s) as usize;
    (first, last.min(vis.saturating_sub(1)))
}

/// 行窗口的落位：物化逻辑行 [lo, lo + `rows`)，须罩住视口里的全部逻辑行
/// [first, last]。窗口在视口两侧对称留余量——朝两个方向各还能滚等距才出
/// 窗；贴顶 / 贴底时贴着内容两端；列表不足一窗时恒自表头起。视口比窗口
/// 还高（极高的屏）时窗口自视口首行起——再往下的行位留空（节点预算的
/// 硬限，v1 接受）。
fn window_for(vis: usize, first: usize, last: usize, rows: usize) -> usize {
    if vis <= rows {
        return 0;
    }
    let need = last.saturating_sub(first) + 1; // 视口里的行数（含半露）
    let slack = rows.saturating_sub(need); // 窗口里不落在视口内的行数
    first.saturating_sub(slack / 2).min(vis - rows)
}

/// 列表区重建（行卡 + 顶部留白 / 空态文案 + Scroll 几何）。自逻辑行
/// `st.win_lo` 起物化一窗行：顶部留白把窗内首行顶到它的内容坐标（留白高 =
/// 行号 × 行距 − 缝，列的首个缝补上那一条）；内容高照全部可见逻辑行给，
/// 偏移夹进 [0, 内容高 − 列表区高]。`refresh`（换代，窗口回表头）与
/// `scroll_by`（窗口挪动，偏移保留）共用。
fn relist(ui: &mut UiMain, page: &mut Page, st: &mut St) -> Result<(), UiError> {
    let t = page.t;
    let m = page.m;
    for i in 0..page.rows_n {
        if let Some(k) = page.kids[i].take() {
            ui.remove(k)?;
        }
    }
    for i in 0..page.extras_n {
        if let Some(k) = page.extras[i].take() {
            ui.remove(k)?;
        }
    }
    page.rows_n = 0;
    page.extras_n = 0;
    let vis = vis_count(st);
    if st.home {
        st.win_lo = 0;
        build_row(ui, page, Root::Apps.label(), true)?;
        build_row(ui, page, Root::Data.label(), true)?;
    } else if let Some(msg) = st.dir.msg {
        st.win_lo = 0;
        let kid = ui.add(page.list_col, text_spec(msg.as_bytes(), t.font_secondary, m.meta_size)?)?;
        page.extras[page.extras_n] = Some(kid);
        page.extras_n += 1;
    } else if vis == 0 {
        st.win_lo = 0;
        // 过滤零命中（词表点选后的如实空态——非目录空）。
        let kid = ui.add(page.list_col, text_spec(b"no match", t.font_secondary, m.meta_size)?)?;
        page.extras[page.extras_n] = Some(kid);
        page.extras_n += 1;
    } else {
        st.win_lo = st.win_lo.min(vis - 1);
        if st.win_lo > 0 {
            let sp = spacer(ui, page.list_col, 1, st.win_lo as u32 * row_pitch(&m) - m.row_gap)?;
            page.extras[page.extras_n] = Some(sp);
            page.extras_n += 1;
        }
        let end = (st.win_lo + ROWS_MAX).min(vis);
        let mut row = st.win_lo;
        while row < end {
            let Some(e) = visible_ent(st, row) else { break };
            build_row(ui, page, e.name(), e.is_dir)?;
            row += 1;
        }
    }
    // Scroll 几何（内容高 = 逻辑行数 × 行距 − 缝，行卡高与 build_row 同源
    // m.row_h；空态给一行文案的高）。
    let content_h = if vis > 0 { vis as u32 * row_pitch(&m) - m.row_gap } else { m.line_h.max(m.row_gap) };
    st.content_h = content_h;
    // content_height 是真内容高：Scroll 的视口高由列表区（定高 Row）给，绘制与命中都裁在它的矩形里；滚动的偏移按 st.content_h 减列表区高夹（scroll_by）。引擎的门是 offset 不超过 content_height——若在这里给 min(内容高, 列表区高)，能滚进视口的内容就只有两倍列表区高，再往下的行永远进不来。
    st.offset = st.offset.min(content_h.saturating_sub(m.list_h));
    ui.set_props(
        page.scroll,
        Props::Scroll(ScrollProps { content_height: content_h, offset_y: st.offset }),
    )?;
    Ok(())
}

/// 状态行的输入（纯数据——根页旗、data 根旗、可见行数、目录总数、空闲 KiB）。
struct StatusInputs {
    home: bool,
    data_root: bool,
    vis: u32,
    total: u32,
    free_kib: Option<u32>,
}

/// 字面量写入状态行缓冲：目标切片的长度取自字面量本身——手写的长度与字面量
/// 不等（`sb[sn..sn + 7]` 接 8 字节的 `b" / free "`）是 copy_from_slice panic
/// 的来源，进 data 目录时整个应用 abort 退出 134。返回新的写入位。
fn put_lit(sb: &mut [u8; 64], at: usize, lit: &[u8]) -> usize {
    let end = at + lit.len();
    sb[at..end].copy_from_slice(lit);
    end
}

/// 状态行文案：根页 = 「2 roots: [apps + data]」；目录页 = 「items n」，可见
/// 行数少于目录总数时接「 of 总数」，data 根再接「 / free m KiB」。返回缓冲
/// 与有效长。最坏长度「items 」6 + 12 位 + 「 of 」4 + 12 位 + 「 / free 」8
/// + 12 位 + 「 KiB」4 = 58 ≤ 64。
fn status_line(i: StatusInputs) -> ([u8; 64], u32) {
    let mut sb = [0u8; 64];
    let mut db = [0u8; 12];
    let mut sn = 0usize;
    if i.home {
        sn = put_lit(&mut sb, sn, b"2 roots: [");
        sn = put_lit(&mut sb, sn, Root::Apps.label());
        sn = put_lit(&mut sb, sn, b" + ");
        sn = put_lit(&mut sb, sn, Root::Data.label());
        sn = put_lit(&mut sb, sn, b"]");
    } else {
        sn = put_lit(&mut sb, sn, b"items ");
        sn += copy_dec(&mut sb, sn, i.vis, &mut db);
        if (i.vis as usize) < i.total as usize {
            sn = put_lit(&mut sb, sn, b" of ");
            sn += copy_dec(&mut sb, sn, i.total, &mut db);
        }
        if let Some(kib) = i.free_kib {
            if i.data_root {
                sn = put_lit(&mut sb, sn, b" / free ");
                sn += copy_dec(&mut sb, sn, kib, &mut db);
                sn = put_lit(&mut sb, sn, b" KiB");
            }
        }
    }
    (sb, sn as u32)
}

fn copy_dec(sb: &mut [u8; 64], at: usize, v: u32, db: &mut [u8; 12]) -> usize {
    let dn = dec_bytes(v, db);
    let end = (at + dn).min(sb.len());
    let n = end - at;
    sb[at..end].copy_from_slice(&db[..n]);
    n
}

/// 根标签写出（截断 CRUMB_MAX）。
fn root_label(r: &Root, out: &mut [u8; CRUMB_MAX]) -> usize {
    let l = r.label();
    let n = l.len().min(CRUMB_MAX);
    out[..n].copy_from_slice(&l[..n]);
    n
}

/// 层段标签写出（截断 CRUMB_MAX）。
fn seg_label(st: &St, i: usize, out: &mut [u8; CRUMB_MAX]) -> usize {
    let n = st.lens[i].min(CRUMB_MAX);
    out[..n].copy_from_slice(&st.segs[i][..n]);
    n
}

/// 命中行（引擎上报的最深节点 → 行注册表：内容行本体、它的留白与文字都归本行；launcher `row_index_of` 同律）。
fn row_of(page: &Page, node: NodeId) -> Option<usize> {
    (0..page.rows_n).find(|&i| {
        page.rows[i].map_or(false, |r| r.hits.contains(&node))
    })
}

/// 行按压视觉置位/复位（色单源 = ItemState 五态表）。
fn row_press(ui: &mut UiMain, page: &Page, row: usize, on: bool) {
    let Some(r) = page.rows[row] else { return };
    let st = if on { ItemState::Pressed } else { ItemState::Normal };
    let props = Props::Rect(RectProps { bg: state_color(st), w: None, h: None, radius: 0 });
    if let Err(e) = ui.set_props(r.press, props) {
        eprintln!("files: press set err={e:?}");
    }
}

fn app(_ctx: &berry_sdk::AppContext) -> std::process::ExitCode {
    // 页面是浅底：整帧清屏底与系统栏墨色都由同一份页底色推出。
    let t = Tokens::pick(Theme::Light);
    let cfg = AppConfig::new("files")
        .with_clear_color(t.bg_page.r, t.bg_page.g, t.bg_page.b)
        .with_light_bar_ink(pattern::ink_style_for(t.bg_page))
        .with_auto_style(false)
        .with_glyph_scratch(SCRATCH_GLYPHS)
        .with_vsync_ns(VSYNC_NS);
    let mut session = match UiSession::open(cfg) {
        Ok(s) => s,
        Err(e) => fail(e.as_str()),
    };
    eprintln!(
        "files: wm v={} {}x{} input={} fs={}",
        session.gui_ref().wm_version(),
        session.gui_ref().disp().0,
        session.gui_ref().disp().1,
        session.gui_ref().input_alive() as u8,
        (fs_handle() != 0) as u8
    );
    {
        let g = session.gui_ref();
        let (ex, ey, ew, eh) = g.eff();
        eprintln!("files: window wid={} eff={}x{}+{}+{}", g.wid(), ew, eh, ex, ey);
    }
    // 美食会话已装好系统矢量字库（Sans/Mono/Serif + 自动回落）、符号包、安全区、圆角与字形暂存区。
    let big = session.big_tier();
    let dens = session.gui_ref().density();
    let ui = session.ui();
    // 手指闲散与组件密度都按显示档位取；密度必须早于 build 设。
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(big));
    ui.set_density(dens);

    // —— 建树（骨架 + 双根页首帧；fs 零 RPC——首触在进目录时）。
    let built = build(ui, big);
    let mut page = match built {
        Ok(p) => p,
        Err(e) => fail(&format!("page build err={e:?}")),
    };
    let mut st = St::new();
    refresh(ui, &mut page, &mut st);

    run(session, &mut page, &mut st)
}

app_entry!("bin/files", app);

/// 帧循环 + 输入 + 事件消费 + fs 读取（UiSession 收编窗/输入/呈现；app 只留 Msg 与事件消费）。
fn run(mut session: UiSession, page: &mut Page, st: &mut St) -> ! {
    let boot_density = session.gui_ref().density(); // 起机时的显示密度：界面样式的密度与它不同，本应用的版式就跟不上了
    let mut restyle_exit = false; // 显示密度变了：收起期间退出，下次打开按新密度建页

    loop {
        let t_now = now();

        // —— 窗在场核对：安全区 / 样式 / 收起露出由 UiSession::poll_window 自动同步。
        let polled = match session.poll_window(t_now) {
            Ok(p) => p,
            Err(e) => fail(e.as_str()),
        };
        match polled {
            Poll::Alive | Poll::Shown | Poll::ScrollTop => {}
            // 系统返回键：不在双根页就退一级目录——与 Up 钮同一条路（`nav_up`），
            // 告诉窗口管理器这一次返回消费了、窗不动；在双根页才整件退出：销自己的窗、以 0 退出。
            Poll::Back => {
                if st.home {
                    eprintln!("files: back, closing");
                    session.gui().destroy();
                    exit(EXIT_WINDOW_GONE);
                } else {
                    session.gui().back_handled();
                    let ui = session.ui();
                    nav_up(ui, page, st);
                }
            }
            // 收起（主页键、被新应用顶下）：停帧驻留、不退出——窗与进程留在后台，等露出。
            Poll::Hidden => {
                if restyle_exit {
                    session.gui().destroy();
                    exit(EXIT_WINDOW_GONE);
                }
                if let Err(wst) = session.wait_hidden(now() + CHECK_PERIOD_NS) {
                    fail(&format!("wait hidden err={wst}"));
                }
                continue;
            }
            Poll::Gone => {
                eprintln!("files: window gone (destroyed by system), exiting");
                exit(EXIT_WINDOW_GONE);
            }
            // 界面样式变更：圆角由 UiSession 自动跟；显示密度变了就在收起时退出，下次打开按新密度建页。
            Poll::Style(style) => {
                if style.density() != boot_density {
                    restyle_exit = true;
                }
            }
            Poll::Moved(g) => {
                eprintln!("files: window geometry moved to {g:?} (viewport frozen), exiting");
                session.gui().destroy();
                exit(EXIT_FAIL);
            }
        }

        // —— 真实输入：指针自动入引擎（键盘帧本应用不收）并挂下一轮。
        let input = session.pump_input(|_ui, _item| {});
        match input {
            InputPoll::Events => session.wake(now()),
            InputPoll::Again | InputPoll::Pending | InputPoll::NotArmed => {}
            InputPoll::Status(st) => eprintln!("files: input poll st={st}"),
            InputPoll::BadLen(nb) => eprintln!("files: input poll rep bad len={nb}"),
            InputPoll::Dead => eprintln!("files: input face lost（静态页续活）"),
            InputPoll::CloseFailed => fail("handle close"),
        }

        {
            let ui = session.ui();
        let msgs = ui.pump_input_at(t_now);
        for msg in msgs.iter() {
            match msg {
                berry_ui::desc::Msg::Press { node, .. } => {
                    if let Some(r) = row_of(page, *node) {
                        row_press(ui, page, r, true);
                        st.pressed = Some(st.win_lo + r); // 记逻辑行
                        ui.wake(now());
                    }
                }
                berry_ui::desc::Msg::Release { node, .. }
                | berry_ui::desc::Msg::Cancel { node } => {
                    // 行按压还原（任意 Release/Cancel 收口——含指位滑出
                    // 本行的常态；node 仅为命中诊断面）。
                    if let Some(r) = st.pressed.take() {
                        press_off(ui, page, st.win_lo, r);
                        ui.wake(now());
                    }
                    let _ = node;
                }
                berry_ui::desc::Msg::Click { node } => {
                    if let Some(r) = row_of(page, *node) {
                        on_row(ui, page, st, st.win_lo + r);
                    }
                }
                berry_ui::desc::Msg::DragStart { node, x, y, .. } => {
                    // 列表域起拖 = 拖滚（行按压视觉先撤——点击语义取消）。
                    if let Some(r) = st.pressed.take() {
                        press_off(ui, page, st.win_lo, r);
                    }
                    if in_list(ui, page, *x, *y) || row_of(page, *node).is_some() {
                        st.drag_y = Some(*y);
                        ui.wake(now());
                    }
                }
                berry_ui::desc::Msg::DragMove { y, .. } => {
                    if let Some(ly) = st.drag_y {
                        scroll_by(ui, page, st, ly as i64 - *y as i64);
                        st.drag_y = Some(*y);
                        ui.wake(now());
                    }
                }
                berry_ui::desc::Msg::DragEnd { .. } => {
                    st.drag_y = None;
                }
                berry_ui::desc::Msg::DoubleClick { .. }
                | berry_ui::desc::Msg::LongPress { .. } => {
                    // 双击/长按（总攻批 2 引擎扩域 add-only）：v1 文件页无
                    // 消费面——Click 照产已覆盖既有行为，语义面忽略。
                }
            }
        }

        // —— 组件事件（Up 按钮 + 面包屑/过滤 chip——engine widget_react
        //    派发面；chip 选中翻转由重建面矫正）——
        let evs = ui.take_events();
        for ev in evs.iter() {
            if ev.event == EV_UP && page.up_btn == Some(ev.node) {
                nav_up(ui, page, st);
            } else if (EV_CRUMB..EV_CRUMB + 12).contains(&ev.event) {
                nav_crumb(ui, page, st, (ev.event - EV_CRUMB) as usize);
            } else if (EV_FILTER..EV_FILTER + 1 + FILTER_MAX as u32).contains(&ev.event) {
                set_filter(ui, page, st, ev.event - EV_FILTER);
            }
        }

        // —— 详情瞬态行节拍（到期自撤——Dialog 降解面的驻留语义）——
        if st.detail.active() && t_now >= st.detail.until {
            st.detail.clear();
            if let Err(e) = ui.set_text(page.detail, b"") {
                fail(&format!("detail clear err={e:?}"));
            }
            ui.wake(now());
        }

        }

        // —— 渲染 + 提交 + 回执 + RELEASE + 帧率投票（UiSession 一步闭环）。
        match session.render_and_present(t_now, FramePass::Auto) {
            Ok(p) => {
                if p.presented && session.presented_count() == 1 {
                    println!("files: first frame");
                }
            }
            Err(e) => fail(&format!("present {}", e.as_str())),
        }

        // —— 稳态等待（next_wakeup / 详情瞬态行期限 / IDLE 帽三源取早）。
        let mut deadline = session.next_deadline(IDLE_CAP_NS);
        if st.detail.active() {
            deadline = deadline.min(st.detail.until);
        }
        if let Err(e) = session.wait(deadline) {
            fail(&format!("wait {}", e.as_str()));
        }
    }
}

/// 击点在列表视口内（拖滚受理域）。
fn in_list(ui: &UiMain, page: &Page, x: u32, y: u32) -> bool {
    match ui.bounds(page.scroll) {
        Ok(b) => {
            x >= b.x as u32
                && y >= b.y as u32
                && x < (b.x + b.w) as u32
                && y < (b.y + b.h) as u32
        }
        Err(_) => false,
    }
}

/// 拖滚步进（跟手 dy = 上一样本 y - 本样本 y；上滑正值 → 内容上移）。
/// 视口滚出当前行窗口 = 整窗挪到新落位（行卡重建、偏移保留），否则只推
/// Scroll 偏移。
fn scroll_by(ui: &mut UiMain, page: &mut Page, st: &mut St, dy: i64) {
    let view_h = page.m.list_h as i64;
    let max = (st.content_h as i64 - view_h).max(0) as u32;
    let next = (st.offset as i64 + dy).clamp(0, max as i64) as u32;
    if next == st.offset {
        return;
    }
    st.offset = next;
    let vis = vis_count(st);
    if vis > ROWS_MAX {
        let (first, last) = viewport_rows(vis, next, &page.m);
        let covered = first >= st.win_lo && last < st.win_lo + page.rows_n;
        if !covered {
            st.win_lo = window_for(vis, first, last, ROWS_MAX);
            if let Err(e) = relist(ui, page, st) {
                eprintln!("files: relist err={e:?}");
            }
            return;
        }
    }
    if let Err(e) = ui.set_props(
        page.scroll,
        Props::Scroll(ScrollProps { content_height: st.content_h, offset_y: next }),
    ) {
        eprintln!("files: scroll set err={e:?}");
    }
}

/// 行点击（逻辑行号：双根页两行 = 根切换；目录行 = 进层；文件行 = 只读
/// 详情瞬态行——Dialog 的 v1 应用内降解）。
fn on_row(ui: &mut UiMain, page: &mut Page, st: &mut St, row: usize) {
    if st.home {
        if row >= 2 {
            return;
        }
        st.root = if row == 0 { Root::Apps } else { Root::Data };
        st.home = false;
        st.depth = 0;
        st.filter = None;
        load_dir(ui, page, st);
        return;
    }
    // 目录浏览行 → 过滤序 ≠ 条目序：按可见序取条目。
    let Some(ent) = visible_ent(st, row) else { return };
    if ent.is_dir {
        if st.push_seg(ent.name()) {
            st.filter = None;
            load_dir(ui, page, st);
        }
    } else {
        show_detail(ui, page, st, ent);
    }
}

/// 逻辑行取条目（过滤命中序——与建行同序单源；越界 None）。
fn visible_ent(st: &St, row: usize) -> Option<Ent> {
    if st.home {
        return match row {
            0 => Some(root_ent(Root::Apps)),
            1 => Some(root_ent(Root::Data)),
            _ => None,
        };
    }
    let mut seen = 0usize;
    for i in 0..st.dir.ents.len() {
        if !st.dir.matches(i, st.filter) {
            continue;
        }
        if seen == row {
            return Some(st.dir.ents[i]);
        }
        seen += 1;
    }
    None
}

/// 根页行卡的两个固定条目（名 = 根标签，目录）。
fn root_ent(root: Root) -> Ent {
    let label = root.label();
    let mut e = Ent { name: [0; NAME_MAX], len: label.len().min(NAME_MAX), is_dir: true };
    e.name[..e.len].copy_from_slice(&label[..e.len]);
    e
}

/// 行按压视觉撤除（按逻辑行：已不在当前窗口里 = 行卡已换代，无事可做）。
fn press_off(ui: &mut UiMain, page: &Page, win_lo: usize, logical: usize) {
    if let Some(r) = logical.checked_sub(win_lo).filter(|&r| r < page.rows_n) {
        row_press(ui, page, r, false);
    }
}

/// 目录装载（READDIR 逐页取齐 + data 根 STATFS 惰性一次 + 重建）。
fn load_dir(ui: &mut UiMain, page: &mut Page, st: &mut St) {
    let mut wire = [0u8; RPC_BUF];
    let wl = st.wire(&mut wire);
    let noent = if st.root == Root::Apps { MSG_NO_APPS } else { MSG_EMPTY };
    read_dir(fs_handle(), &wire[..wl], noent, &mut st.dir);
    if st.root == Root::Data && st.depth == 0 && st.free_kib.is_none() {
        // STATFS 真值（卷级——一次取值缓存；失败非致命略过）。
        if let Ok(s) = fs_statfs(fs_handle()) {
            let kib = s.free_clusters as u64 * s.spc as u64 * s.sector_sz as u64 / 1024;
            st.free_kib = Some(kib.min(u32::MAX as u64) as u32);
        }
    }
    refresh(ui, page, st);
}

/// Up 一级（data/apps 根 → 双根页）。
fn nav_up(ui: &mut UiMain, page: &mut Page, st: &mut St) {
    if st.home {
        return;
    }
    if st.depth == 0 {
        st.home = true;
        st.filter = None;
        refresh(ui, page, st);
    } else {
        st.depth -= 1;
        st.filter = None;
        load_dir(ui, page, st);
    }
}

/// 面包屑跳级（层级 i：0 = 双根页，1 = 根目录，i≥2 = 段 i-2）。恒
/// refresh：engine 对 chip 的 selected 自动翻转（widget_react）须由重建
/// 面矫正——含无状态变化的空击（否则选中态视觉失同步）。
fn nav_crumb(ui: &mut UiMain, page: &mut Page, st: &mut St, level: usize) {
    if level == 0 {
        if !st.home {
            st.home = true;
            st.filter = None;
        }
        refresh(ui, page, st);
        return;
    }
    if st.home {
        return; // 非法层级（无 chip 可发）——防御
    }
    let target = (level - 1).min(st.depth);
    if target < st.depth {
        st.depth = target;
        st.filter = None;
        load_dir(ui, page, st);
    } else if st.filter.is_some() {
        st.filter = None;
        refresh(ui, page, st);
    } else {
        refresh(ui, page, st);
    }
}

/// 过滤词表点选（slot 0 = all；1..=FILTER_MAX = 首字母）。恒 refresh 同
/// `nav_crumb`（chip 自动翻转矫正面）。
fn set_filter(ui: &mut UiMain, page: &mut Page, st: &mut St, slot: u32) {
    if st.home {
        return;
    }
    let next = if slot == 0 {
        None
    } else {
        let (letters, k) = st.dir.letters();
        if (slot as usize) <= k {
            Some(letters[slot as usize - 1])
        } else {
            refresh(ui, page, st);
            return;
        }
    };
    st.filter = next;
    refresh(ui, page, st);
}

/// 文件只读详情（瞬态行：`NAME - file - N B`；2.5s 自撤）。尺寸点到才问
/// 一次 STAT（READDIR 页只带类型；失败如实给 0）。
fn show_detail(ui: &mut UiMain, page: &mut Page, st: &mut St, e: Ent) {
    let mut wire = [0u8; RPC_BUF];
    let wl = st.wire(&mut wire);
    let mut child = [0u8; RPC_BUF];
    let cl = wire_child(&wire[..wl], e.name(), &mut child);
    let size = fs_stat(fs_handle(), &child[..cl]).map_or(0, |(_, sz)| sz);
    let mut b = [0u8; 64];
    let mut n = e.len.min(NAME_DISP_MAX);
    b[..n].copy_from_slice(&e.name[..n]);
    let tag: &[u8] = b" - file - ";
    b[n..n + tag.len()].copy_from_slice(tag);
    n += tag.len();
    let mut db = [0u8; 12];
    let dn = dec_bytes(size, &mut db).min(64 - n);
    b[n..n + dn].copy_from_slice(&db[..dn]);
    n += dn;
    if n + 2 <= 64 {
        b[n] = b' ';
        b[n + 1] = b'B';
        n += 2;
    }
    st.detail.text = [0; 64];
    st.detail.text[..n].copy_from_slice(&b[..n]);
    st.detail.len = n;
    st.detail.until = now() + DETAIL_HOLD_NS;
    if let Err(err) = ui.set_text(page.detail, &st.detail.text[..n]) {
        fail(&format!("detail set err={err:?}"));
    }
    ui.wake(now());
}

// —— 纯函数单测（host 可跑：零 syscall 面） ——
#[cfg(test)]
mod tests {
    use super::*;
    use berry_ui::ProportionalTextMetrics;

    /// 指针相位（与 berry-guiproto 同值；测试合成事件用）。
    const PHASE_DOWN: u8 = 1;
    const PHASE_UP: u8 = 3;

    /// 状态行在 data 根带空闲字节数时的文案——此前这一支把 8 字节字面量写进
    /// 7 字节切片，进 data 目录即 panic；其余两形一并钉住。
    #[test]
    fn status_line_data_root_with_free_space() {
        let (sb, n) = status_line(StatusInputs { home: false, data_root: true, vis: 7, total: 14, free_kib: Some(1234) });
        assert_eq!(&sb[..n as usize], b"items 7 of 14 / free 1234 KiB");
        let (sb, n) = status_line(StatusInputs { home: false, data_root: false, vis: 7, total: 7, free_kib: Some(1234) });
        assert_eq!(&sb[..n as usize], b"items 7", "apps 根不接空闲段");
        let (sb, n) = status_line(StatusInputs { home: true, data_root: false, vis: 2, total: 2, free_kib: None });
        assert_eq!(&sb[..n as usize], b"2 roots: [apps + data]");
        let (sb, n) = status_line(StatusInputs { home: false, data_root: true, vis: 7, total: 14, free_kib: None });
        assert_eq!(&sb[..n as usize], b"items 7 of 14", "没有空闲读数就不接");
    }

    #[test]
    fn dec_bytes_domains() {
        let mut b = [0u8; 12];
        assert_eq!(dec_bytes(0, &mut b), 1);
        assert_eq!(&b[..1], b"0");
        assert_eq!(dec_bytes(42, &mut b), 2);
        assert_eq!(&b[..2], b"42");
        assert_eq!(dec_bytes(3184, &mut b), 4);
        assert_eq!(&b[..4], b"3184");
    }

    #[test]
    fn wire_paths() {
        let mut st = St::new();
        st.home = false;
        st.root = Root::Apps;
        let mut out = [0u8; RPC_BUF];
        let n0 = st.wire(&mut out);
        assert_eq!(&out[..n0], b"apps");
        st.push_seg(b"sub");
        st.push_seg(b"deep");
        let n = st.wire(&mut out);
        assert_eq!(&out[..n], b"apps\0sub\0deep");
        st.root = Root::Data;
        st.depth = 0;
        assert_eq!(st.wire(&mut out), 0); // 空 wire = 数据盘根
        st.push_seg(b"dir1");
        let n = st.wire(&mut out);
        assert_eq!(&out[..n], b"dir1");
        // 子径拼段
        let mut c = [0u8; RPC_BUF];
        let cl = wire_child(b"dir1", b"F.TXT", &mut c);
        assert_eq!(&c[..cl], b"dir1\0F.TXT");
        let cl2 = wire_child(b"", b"F.TXT", &mut c);
        assert_eq!(&c[..cl2], b"F.TXT");
    }

    #[test]
    fn dir_sort_dirs_first() {
        let mut d = Dir::new();
        assert!(d.push(b"b.txt", false));
        assert!(d.push(b"Zdir", true));
        assert!(d.push(b"adir", true));
        assert!(d.push(b"a.txt", false));
        d.sort();
        let names: Vec<&[u8]> = (0..d.len()).map(|i| d.ents[i].name()).collect();
        assert_eq!(names, vec![b"Zdir".as_slice(), b"adir".as_slice(), b"a.txt".as_slice(), b"b.txt".as_slice()]);
        assert_eq!(d.len(), 4);
        // 清空：条目与文案都走。
        d.msg = Some(MSG_EMPTY);
        d.clear();
        assert_eq!((d.len(), d.msg), (0, None));
    }

    /// 条目帽：收满 ENTRIES_MAX 后拒收（调用方据此停止续页），不越界。
    #[test]
    fn dir_cap_stops_paging() {
        let mut d = Dir::new();
        let mut i = 0usize;
        while d.push(b"x", false) {
            i += 1;
            assert!(i <= ENTRIES_MAX);
        }
        assert_eq!((d.len(), i), (ENTRIES_MAX, ENTRIES_MAX));
        assert!(!d.push(b"y", false));
        assert_eq!(d.len(), ENTRIES_MAX);
        // 名超帽截到 NAME_MAX（路径拼段与显示同源）。
        let mut d = Dir::new();
        assert!(d.push(&[b'n'; NAME_MAX + 3], false));
        assert_eq!(d.ents[0].name().len(), NAME_MAX);
    }

    #[test]
    fn filter_letters_and_match() {
        let mut d = Dir::new();
        d.push(b"LAYOUT.JSN", false);
        d.push(b"gui8.txt", false);
        d.push(b"S", true);
        d.sort();
        let (letters, k) = d.letters();
        assert_eq!(&letters[..k], b"GLS");
        // 排序目录在前：下标 0 是 S，1 是 LAYOUT.JSN，2 是 gui8.txt。
        assert!(d.matches(1, Some(b'L')));
        assert!(d.matches(2, Some(b'G')));
        assert!(!d.matches(2, Some(b'L')));
        assert!(d.matches(0, None));
    }

    /// 建一页（大档：视口 1088×1668）并排版。密度照 main 的次序先设进引擎（建树前）——
    /// 组件 kind 的内在尺寸与 metrics() 的行高账才对得上。
    fn page_with(ui: &mut UiMain, ents: &[(&[u8], bool)], home: bool) -> (Page, St) {
        static TM: ProportionalTextMetrics = ProportionalTextMetrics;
        ui.set_text_metrics(&TM);
        ui.set_density(berry_ui::density_for(true));
        let mut page = build(ui, true).unwrap();
        let mut st = St::new();
        st.home = home;
        st.root = Root::Data;
        for (n, d) in ents {
            st.dir.push(n, *d);
        }
        st.dir.sort();
        refresh_inner(ui, &mut page, &mut st).unwrap();
        ui.layout();
        (page, st)
    }

    /// 卡面每一点都归本行：对每一行，行卡矩形内每一排 y、横向取样到左 pad、名字、flex 留白、缝、角标、右 pad，
    /// 引擎上报的节点经 `row_of` 必须还是这一行；行心那一排（行顶加 71）上，三个留白节点各自的中点上报的就是该留白本身。
    #[test]
    fn row_hit_covers_whole_card_face() {
        let mut ui = UiMain::new(1088, 1668);
        let (page, _st) = page_with(
            &mut ui,
            &[(b"PATTERN.BIN", false), (b"LAYOUT.JSON", false), (b"HELLO.TXT", false), (b"etc", true)],
            false,
        );
        assert_eq!(page.rows_n, 4);
        let xs = [48usize, 60, 95, 96, 111, 112, 150, 255, 256, 271, 272, 300, 540, 800, 900, 927, 928, 929, 943, 944, 950, 975, 976, 991, 992, 1010, 1039];
        let mut checked = 0usize;
        for r in 0..page.rows_n {
            let card = ui.bounds(page.kids[r].unwrap()).unwrap();
            let reg = page.rows[r].unwrap();
            let crow = ui.bounds(reg.hits[0]).unwrap();
            assert_eq!((crow.x, crow.y, crow.w, crow.h), (card.x, card.y, card.w, card.h), "内容行必须盖满行卡");
            for y in card.y..card.y + card.h {
                for x in xs {
                    let node = ui.node_at(x as u32, y as u32).unwrap_or_else(|| panic!("卡面内必有节点：x={} y={}", x, y));
                    assert_eq!(row_of(&page, node), Some(r), "行 {} 卡面 x={} y={} 命中 {:?} 没归到本行", r, x, y, node);
                    checked += 1;
                }
            }
            // 行心那一排（行顶加 71）：三个留白节点（登记序 1、3、5）各自的矩形中点上，上报的就是该留白节点本身（Col），
            // 不是内容行——登记表里少它们任何一个，这一排就是死线。
            let cy = (card.y + 71) as u32;
            for i in [1usize, 3, 5] {
                let sp = reg.hits[i];
                let b = ui.bounds(sp).unwrap();
                assert_eq!((b.y, b.h), (card.y + 71, 1), "留白节点 {} 应是 1 像素高、贴行心", i);
                assert_eq!(ui.kind_of(sp).unwrap(), ViewKind::Col);
                let hit = ui.node_at((b.x + b.w / 2) as u32, cy).unwrap();
                assert_eq!(hit, sp, "行心 x={} 应命中留白 {:?}，实为 {:?}", b.x + b.w / 2, sp, hit);
                assert_eq!(row_of(&page, hit), Some(r));
            }
        }
        assert!(checked > 4 * 144 * 10);
    }

    /// 根页两张行卡（apps、data）同一个建法：行心那一排也归本行。
    #[test]
    fn row_hit_root_rows_center_line() {
        let mut ui = UiMain::new(1088, 1668);
        let (page, _st) = page_with(&mut ui, &[], true);
        assert_eq!(page.rows_n, 2);
        for r in 0..2 {
            let card = ui.bounds(page.kids[r].unwrap()).unwrap();
            for x in [60usize, 300, 540, 800, 1010] {
                let node = ui.node_at(x as u32, (card.y + 71) as u32).unwrap();
                assert_eq!(row_of(&page, node), Some(r), "根页行 {} 行心 x={} 命中 {:?} 没归到本行", r, x, node);
            }
        }
    }

    /// 测试助手：按下点在列表视口里且节点属于某一行才算认到行（与 run 里 Press 臂的口径一致：滚出视口的行引擎不再上报）。
    fn press_row_probe(ui: &UiMain, page: &Page, node: NodeId, x: u32, y: u32) -> Option<usize> {
        if in_list(ui, page, x, y) {
            row_of(page, node)
        } else {
            None
        }
    }

    /// 长列表滚得到底：Scroll 的 content_height 是真内容高，列表区（定高 Row，十字轴 Stretch）把列表区高当视口高给 Scroll，
    /// 偏移夹在内容高减视口高；滚到底时最后一行的底边贴视口底边、第一行整行滚出上缘，引擎的门（offset 不超过 content_height）不拦；
    /// 滚回顶第一行回到视口顶。大档（竖屏 1088×1668：恒高带 584 → 列表区 1084、区顶 456）与紧凑档
    ///（横屏 800×512：列表区 136、区顶 292）各走一遍。
    #[test]
    fn scroll_reaches_the_last_row() {
        for (vw, vh, big, row_h, gap, list_h, zone_top) in [(1088, 1668, true, 144, 12, 1084, 456), (800, 512, false, 48, 8, 136, 292)] {
            let mut ui = UiMain::new(vw, vh);
            static TM: ProportionalTextMetrics = ProportionalTextMetrics;
            ui.set_text_metrics(&TM);
            ui.set_density(berry_ui::density_for(big));
            let mut page = build(&mut ui, big).unwrap();
            let mut st = St::new();
            st.home = false;
            st.root = Root::Data;
            let names: Vec<[u8; 10]> = (0..20).map(|i| { let mut n = *b"NOTE00.TXT"; n[4] = b'0' + (i / 10) as u8; n[5] = b'0' + (i % 10) as u8; n }).collect();
            for n in &names {
                st.dir.push(&n[..], false);
            }
            st.dir.sort();
            refresh_inner(&mut ui, &mut page, &mut st).unwrap();
            assert_eq!(page.rows_n, 20);
            let content_h = 20 * (row_h + gap) - gap;
            assert_eq!(st.content_h, content_h);
            ui.layout();
            let vp = ui.bounds(page.scroll).unwrap();
            let content_w = if big { vw - 96 } else { vw - 32 };
            assert_eq!((vp.x, vp.y, vp.w, vp.h), (((vw - content_w) / 2) as i32, zone_top, content_w as i32, list_h as i32), "Scroll 节点是视口，不是内容高");
            scroll_by(&mut ui, &mut page, &mut st, 1_000_000);
            assert_eq!(st.offset, content_h - list_h, "滚到底 = 内容高减视口高（比两倍视口高还远）");
            ui.layout();
            let last = ui.bounds(page.kids[19].unwrap()).unwrap();
            assert_eq!(last.y + last.h, vp.y + vp.h, "最后一行底边贴视口底边");
            let first = ui.bounds(page.kids[0].unwrap()).unwrap();
            assert!(first.y + first.h <= vp.y, "第一行整行滚出视口上缘");
            let before_last = ui.bounds(page.kids[18].unwrap()).unwrap();
            assert!(before_last.y >= vp.y && before_last.y + before_last.h <= vp.y + vp.h, "倒数第二行整行在视口里");
            // 视口上缘的半露行：偏移落在某行的行距里、不到行高（offset mod 行距 < 行高）时恰有一行半露
            //（可见部分照常命中）；落在行距尾的缝里就是 0 行——紧凑档 20 行滚到底偏移 976 = 17×56 + 24
            //（24 < 48 → 一行半露）；大档偏移 2024 = 12×156 + 152（152 ≥ 144 → 上缘是 4 像素的缝）。
            let mut half = 0;
            for k in 0..20 {
                let b = ui.bounds(page.kids[k].unwrap()).unwrap();
                if b.y < vp.y && b.y + b.h > vp.y {
                    half += 1;
                    let (px, py) = ((vp.x + vp.w / 2) as u32, vp.y as u32);
                    let n = ui.node_at(px, py).unwrap();
                    assert_eq!(press_row_probe(&ui, &page, n, px, py), Some(k as usize), "半露行的可见部分归本行");
                }
            }
            let half_expect = if st.offset % (row_h + gap) < row_h { 1 } else { 0 };
            assert_eq!(half, half_expect, "半露行数按偏移在行距里的落点算");
            scroll_by(&mut ui, &mut page, &mut st, -1_000_000);
            assert_eq!(st.offset, 0);
            ui.layout();
            let first = ui.bounds(page.kids[0].unwrap()).unwrap();
            assert_eq!(first.y, vp.y, "滚回顶：第一行回到视口顶");
            let last = ui.bounds(page.kids[19].unwrap()).unwrap();
            assert_eq!(last.y, vp.y + (row_h + gap) as i32 * 19, "滚回顶：最后一行回到内容坐标里的位置");
        }
    }

    /// 经引擎手势面：在第 2 行行心按下再抬起，Press 与 Click 都带着能归到第 2 行的节点。
    #[test]
    fn press_and_click_on_center_line_resolve_row() {
        use berry_ui::hit::PtrEvent;
        let mut ui = UiMain::new(1088, 1668);
        let (page, _st) = page_with(
            &mut ui,
            &[(b"PATTERN.BIN", false), (b"LAYOUT.JSON", false), (b"HELLO.TXT", false), (b"etc", true)],
            false,
        );
        let card = ui.bounds(page.kids[1].unwrap()).unwrap();
        let (x, y) = (540u32, (card.y + 71) as u32);
        ui.push_pointer(PtrEvent { phase: PHASE_DOWN, pointer_id: 1, x, y, ts_ns: 1_000_000, buttons: 1, pressure_mi: 500 }).unwrap();
        let msgs = ui.pump_input(0);
        let press = msgs.iter().find_map(|m| if let berry_ui::desc::Msg::Press { node, .. } = m { Some(*node) } else { None }).expect("行心按下必有 Press");
        assert_eq!(row_of(&page, press), Some(1));
        ui.push_pointer(PtrEvent { phase: PHASE_UP, pointer_id: 1, x, y, ts_ns: 50_000_000, buttons: 0, pressure_mi: 0 }).unwrap();
        let msgs2 = ui.pump_input(0);
        let click = msgs2.iter().find_map(|m| if let berry_ui::desc::Msg::Click { node } = m { Some(*node) } else { None }).expect("行心抬起必产 Click");
        assert_eq!(row_of(&page, click), Some(1));
    }

    /// 窗口落位：视口两侧对称留余量；贴顶 / 贴底时贴着内容两端；不足一窗
    /// 的列表恒自表头起；视口比窗口高时自视口首行起。
    #[test]
    fn window_for_centers_the_viewport() {
        // vis 60、窗 24：视口 [20, 27]（8 行）→ 余量 16、上留 8 → 12。
        assert_eq!(window_for(60, 20, 27, 24), 12);
        // 贴顶：夹到 0。
        assert_eq!(window_for(60, 0, 7, 24), 0);
        assert_eq!(window_for(60, 3, 10, 24), 0);
        // 贴底：末行 59 → 窗口贴内容尾 60 − 24。
        assert_eq!(window_for(60, 52, 59, 24), 36);
        assert_eq!(window_for(60, 59, 59, 24), 36);
        // 余量为奇数：视口 [10, 18]（9 行）余量 15，上留 7、下留 8。
        assert_eq!(window_for(60, 10, 18, 24), 3);
        // 列表不比窗口长：恒 0。
        assert_eq!(window_for(24, 0, 23, 24), 0);
        assert_eq!(window_for(3, 0, 2, 24), 0);
        // 视口比窗口高（极高的屏）：自视口首行起，且不越内容尾。
        assert_eq!(window_for(100, 40, 80, 24), 40);
        assert_eq!(window_for(100, 90, 99, 24), 76);
    }

    /// 视口行区间：首行 = 偏移整除行距；末行含下缘半露的一行；空列表的
    /// 末行不越界（vis − 1）；列表区高为 0 不下溢。
    #[test]
    fn viewport_rows_spans_partially_visible_rows() {
        let m = metrics(1088, 1668, true, berry_ui::Density::THREE);
        assert_eq!(row_pitch(&m), 156);
        assert_eq!(viewport_rows(60, 0, &m), (0, (m.list_h - 1) as usize / 156));
        assert_eq!(viewport_rows(60, 1, &m).0, 0, "偏移 1：首行仍半露");
        assert_eq!(viewport_rows(60, 155, &m).0, 0);
        assert_eq!(viewport_rows(60, 156, &m).0, 1);
        // 列表区高恰为整数个行距：下缘没有半露行。
        let mut m2 = m;
        m2.list_h = 156 * 8;
        assert_eq!(viewport_rows(60, 156 * 3, &m2), (3, 10));
        m2.list_h = 156 * 8 + 1;
        assert_eq!(viewport_rows(60, 156 * 3, &m2), (3, 11), "多 1 像素 = 第 11 行半露");
        // 内容尾之后的空白不算行。
        m2.list_h = 156 * 40;
        assert_eq!(viewport_rows(60, 156 * 30, &m2), (30, 59));
        m2.list_h = 0;
        // 列表区高为 0：退化成「首行」（视口里什么都看不见；窗口罩住首行无害）。
        assert_eq!(viewport_rows(60, 0, &m2), (0, 0));
        // 空列表：末行夹成「无行」。
        let (a, b) = viewport_rows(0, 0, &m);
        assert_eq!((a, b), (0, 0));
    }

    /// 长目录（60 项，大档）只物化一窗行：窗口自表头起、顶部无留白；每滚
    /// 一步，视口里（含半露）的每一逻辑行都有物化的行卡、落在它的内容坐标
    /// 上（减偏移），窗外的逻辑行不占节点；滚到底窗口落在末 ROWS_MAX 行、
    /// 末行底边贴视口底；滚回顶窗口回表头、留白撤掉；逻辑行取条目对得上。
    #[test]
    fn window_follows_the_viewport_on_long_lists() {
        let (vw, vh, big) = (1088, 1668, true);
        let mut ui = UiMain::new(vw, vh);
        static TM: ProportionalTextMetrics = ProportionalTextMetrics;
        ui.set_text_metrics(&TM);
        ui.set_density(berry_ui::density_for(big));
        let mut page = build(&mut ui, big).unwrap();
        let mut st = St::new();
        st.home = false;
        st.root = Root::Data;
        for i in 0..60usize {
            let n = format!("F{i:02}.TXT").into_bytes();
            assert!(st.dir.push(&n, false));
        }
        st.dir.sort();
        refresh_inner(&mut ui, &mut page, &mut st).unwrap();
        ui.layout();
        let pitch_px = row_pitch(&page.m);
        assert_eq!((pitch_px, page.m.list_h), (156, 1084));
        let vis = 60usize;
        assert_eq!(page.rows_n, ROWS_MAX);
        assert_eq!((st.win_lo, page.extras_n), (0, 0));
        assert_eq!(st.content_h, vis as u32 * pitch_px - page.m.row_gap);
        let vp = ui.bounds(page.scroll).unwrap();
        let max = st.content_h - page.m.list_h;
        // 视口里的每一逻辑行：在窗口里、已物化、行卡落在它的内容坐标。
        let check = |ui: &UiMain, page: &Page, st: &St, what: &str| {
            assert_eq!(page.rows_n, ROWS_MAX, "{what}：窗口恒满（列表比窗口长）");
            let (first, last) = viewport_rows(vis, st.offset, &page.m);
            for r in first..=last {
                let i = r
                    .checked_sub(st.win_lo)
                    .unwrap_or_else(|| panic!("{what}：逻辑行 {r} 不在窗口内（首行 {}）", st.win_lo));
                assert!(i < page.rows_n, "{what}：逻辑行 {r} 没物化");
                let b = ui.bounds(page.kids[i].unwrap()).unwrap();
                assert_eq!(
                    b.y as i64,
                    vp.y as i64 + r as i64 * pitch_px as i64 - st.offset as i64,
                    "{what}：逻辑行 {r} 的行卡没落在它的内容坐标"
                );
            }
        };
        check(&ui, &page, &st, "表头");
        // 下滚一步还没出窗：只推偏移，行卡不重建（节点同一批）。
        let kids_before = page.kids;
        scroll_by(&mut ui, &mut page, &mut st, 300);
        assert_eq!((st.offset, st.win_lo), (300, 0));
        assert_eq!(page.kids, kids_before);
        // 逐步滚到底（步长 300），再逐步滚回顶——每一步视口都罩得住。
        while st.offset < max {
            scroll_by(&mut ui, &mut page, &mut st, 300);
            ui.layout();
            check(&ui, &page, &st, "下滚途中");
        }
        assert_eq!((st.offset, st.win_lo), (max, vis - ROWS_MAX));
        assert_eq!(page.extras_n, 1, "窗口不在表头：顶部留白在场");
        let last = ui.bounds(page.kids[ROWS_MAX - 1].unwrap()).unwrap();
        assert_eq!(last.y + last.h, vp.y + vp.h, "末行底边贴视口底边");
        let sp_top = ui.bounds(page.extras[0].unwrap()).unwrap();
        assert_eq!(sp_top.h as usize, (vis - ROWS_MAX) * 156 - 12, "留白高 = 首行号 × 行距 − 缝");
        while st.offset > 0 {
            scroll_by(&mut ui, &mut page, &mut st, -300);
            ui.layout();
            check(&ui, &page, &st, "上滚途中");
        }
        assert_eq!((st.offset, st.win_lo, page.extras_n), (0, 0, 0), "回顶：窗口回表头、留白撤掉");
        check(&ui, &page, &st, "回顶");
        // 逻辑行取条目：窗口挪到中段后，窗内第 0 行 = 逻辑行 win_lo。
        scroll_by(&mut ui, &mut page, &mut st, max as i64 / 2);
        ui.layout();
        check(&ui, &page, &st, "中段");
        let mid = st.win_lo;
        let e = visible_ent(&st, mid).unwrap();
        assert_eq!(e.name(), format!("F{mid:02}.TXT").as_bytes());
        assert!(visible_ent(&st, vis).is_none(), "越界无条目");
    }

    /// 过滤后的长列表：可见行数 = 命中数，窗口与内容高按命中序算；零命中
    /// 给「no match」空态（不算行）。
    #[test]
    fn window_counts_only_filter_hits() {
        let mut ui = UiMain::new(1088, 1668);
        static TM: ProportionalTextMetrics = ProportionalTextMetrics;
        ui.set_text_metrics(&TM);
        ui.set_density(berry_ui::density_for(true));
        let mut page = build(&mut ui, true).unwrap();
        let mut st = St::new();
        st.home = false;
        st.root = Root::Data;
        for i in 0..40usize {
            let n = if i % 2 == 0 { format!("A{i:02}.TXT") } else { format!("B{i:02}.TXT") }.into_bytes();
            st.dir.push(&n, false);
        }
        st.dir.sort();
        refresh_inner(&mut ui, &mut page, &mut st).unwrap();
        assert_eq!((vis_count(&st), page.rows_n), (40, ROWS_MAX));
        st.filter = Some(b'B');
        refresh_inner(&mut ui, &mut page, &mut st).unwrap();
        assert_eq!((vis_count(&st), page.rows_n, st.content_h), (20, 20, 20 * 156 - 12));
        let e = visible_ent(&st, 0).unwrap();
        assert_eq!(e.name(), b"B01.TXT");
        // 没有首字母是 C 的项：零命中空态。
        st.filter = Some(b'C');
        refresh_inner(&mut ui, &mut page, &mut st).unwrap();
        assert_eq!((vis_count(&st), page.rows_n, page.extras_n), (0, 0, 1));
        assert_eq!(st.content_h, page.m.line_h.max(page.m.row_gap));
        // 根页：两行、无文案。
        st.home = true;
        st.filter = None;
        refresh_inner(&mut ui, &mut page, &mut st).unwrap();
        assert_eq!((vis_count(&st), page.rows_n, page.extras_n), (2, 2, 0));
    }
}
