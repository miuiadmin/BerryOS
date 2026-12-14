//! browser —— 波 4 第四件真 GUI 应用（BROWSER appstub 秒退壳替换；
//! `.agents/plans/2026-11-15-波4预制应用翻新实施设计.md` §2.7，侦察/
//! 对账底册 = worktree 根 `W4-RECON.md`）。
//!
//! **页面树**（pattern 模式件消费——波 4 首批真实消费者之一）：
//!
//! - 书签页（根，NavHost depth 0）：`pattern::top_bar`(Browser) + 上次
//!   地址行（BOOKS.JSN 回显）+ 两列书签卡片网格（格 = `pattern::card`
//!   配方 elevation 1 + 程序化 globe glyph 前导图标 + 站名/地址双行）。
//! - 页页（push，NavHost 按帧预算右滑入）：`pattern::app_bar`(站名,
//!   back=true → pop 回书签) + 尾随刷新 glyph（bar 行补挂——top_bar
//!   配方无返回位的补偿组合）+ 地址行（Input 值面 = 当前地址，可敲：键盘
//!   的字落进去，回车或 Go 按钮去这个地址——站点表里有的页就地换页，没有
//!   的在进度行上如实说一句；Go = 当前地址时重载；加载中 = Stop；跨站换页
//!   时顶栏站名跟着换）+
//!   Progress(Linear) 模拟加载（时间基 permille
//!   帧驱动爬升，满后揭页体）+ 程序化页体（标题 + 段落 + 链接行，
//!   全 ASCII 本地模拟页）。
//! - 历史 v1 单级：页内链接点按**就地换页**（同栈位重启加载，不叠
//!   NavStack）——back 恒回书签；多级历史链挂终态（3b back 路由）。
//!
//! **铁律执法**：卡片 = `pattern::card` 配方（Card kind 自绘面/圆角/
//! 阴影，非手写 Rect 拼卡）；按压反馈色单源 = `pattern::ItemState` 五
//! 态预混表（files 批同款 Stack 面层 Rect 叠层习语——Normal = 卡面白
//! 常态隐形，Pressed = brand 20% 预混白）；Go/Stop 按压 = 引擎
//! press_map（Button 在 visual 白名单）；文案全 ASCII；帧循环零分配。
//!
//! **链形态** = settings crate 镜像（W4-RECON §1 先例）：wm 门控
//! （本 app 带 fs 词 → wm 礼物落 extras[2]，经同槽访问器
//! `berry_libc::io::wm_present_h` 取用——settings（无 fs 词）落 [0]
//! 走 `wm_cli_h`，两形分野单源 = svcmgr GUI 授权链 5452649af；0 = 无
//! GUI 礼物 → 一行诊断 + 非零退出）→ WM_GETINFO → present 三部曲
//! → 帧 VMO 三连 → INPUT_POLL 批拉 + `pump_input`（referee +
//! `widget_react` 同拍）→ `render_frame` damage 驱动零空转。RPC 半程族
//! （`rpc_send`/`rpc_recv`/`rpc`）与 `damage_envelope`/`input_arm` 均
//! launcher/settings 同形拷贝。
//!
//! **持久化**：BOOKS.JSN（FAT 数据盘根，launcher layout_io 食谱自实现
//! ——appshell::conf 未落，W4-RECON §四降解）：`{"schema":1,"last":N}`
//! 恰 21B 单簇近原子（N = 上次到访书签序，9 = 无）；三约束纪律继承
//! （缺席回默认 + 坏读自愈回写 + 写失败非致命 eprintln 常驻不死）；
//! `fs_h()==0` 结构性早退零 RPC。书签集 = 内置静态种子（v1 无编辑面，
//! 「书签集真存」降解为集序回显——差异清单在册）。
//!
//! **诚实边界**：无 net 面——页体为本地程序化模拟页（状态行如实
//! "simulated page - no net"），Loading/Page 词汇如实；地址只认站点表里的
//! 页（别的地址「找不到」）；无 softimed——没有触屏软键盘（地址行收的是
//! 硬件键盘的字），换址也可走链接点按。
//!
//! **v1 降解**（3b/波 2 未落面的就地替代，全清单见 W4-IMPL-BROWSER.md）：
//! 无 wm back 路由 → 返回 = 页页内 app_bar 返回 glyph 手势位；无系统
//! 根页无应用内退出路径（窗被系统销掉即退出——berry-appwin 查活面）；theme 样式族
//! （card_style/oh_press_bg/OH_PRESS_SCALE_MIDDLE_PERMIL=950）未落 →
//! ItemState 五态表等价面；无 alpha 通道 → 按压为整面换底非半透遮罩。

use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos, Rect as GfxRect};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_sdk::app_entry;
use berry_sdk::gui::session::{self, font_bytes, symbol_pack, text_arena, Gui, InputPoll, VoteHint, CHECK_PERIOD_NS, EXIT_FAIL, EXIT_WINDOW_GONE};
use berry_sdk::gui::session::{exit, now, Poll};
use berry_sdk::gui::InputItem;
use berry_sdk::storage::{Storage, StorageErr};
use berry_ui::desc::{
    ButtonProps, ButtonStyle, ColProps, GridProps, IconProps, InputKind, InputProps, Msg, NodeId,
    ProgressProps, ProgressStyle, Props, RectProps, RowProps, TextBuf, TextProps, TextStyle,
    ViewKind, ViewSpec, PERMILLE_MAX,
};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{self, icons, ItemState, NavHost, APP_BAR_BACK, ICON_SZ, LISTITEM_H,
    LISTITEM_PAD_X};
use berry_ui::text_edit::KeyAct;
use berry_ui::theme::{Theme, Tokens};
use berry_ui::{damage, frame, UiError, UiMain, ROLE_BUTTON, ROLE_LIST_ITEM,
    ROLE_TEXT};


/// 默认 vsync 周期（60Hz；present GETINFO 无周期域——launcher 同值）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（S1 判词：Idle 相撤定时器 → 10s 周期兜底醒）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// glyph scratch 容量（堆置——paint 对超容 run 截断尾字形）。v1 无 clip：
/// 页页叠书签页期**全树绘制**（后画盖上），单帧文案峰值 = 书签页 ~132
///（顶栏 7 + 上次行 17 + 六卡 × 站名/地址 ~108）+ 页页已载 ~156（顶栏 5
/// + 地址 13 + Done 4 + 页体 ~134）≈ 290——384 留三分之一余量。
const SCRATCH_GLYPHS: usize = 384;

// —— 应用几何（px @3x；pattern 常量族之外的拟定位，单源本块）——
/// 页面水平留白（16vp）。
const SIDE_PAD: u32 = 48;
/// 书签卡的圆角（8vp——与 pattern 配方的列表项卡面同值 `LISTITEM_RADIUS`）。
const CARD_RADIUS: u16 = pattern::LISTITEM_RADIUS as u16;
/// 书签网格列数（两列卡片网格）。
const GRID_COLS: u32 = 2;
/// 网格行列缝（8vp）。
const GRID_GAP: u32 = 24;
/// 卡内容与图标缝（8vp）。
const CARD_GAP: u32 = 24;
/// 前导图标在席的最小格宽（窄视口防御：图标隐藏防内容溢出）。
const CARD_ICON_MIN_W: u32 = 336;
/// 地址行高（32vp）。
const ADDR_ROW_H: u32 = 96;
/// 进度行高。
const PROG_ROW_H: u32 = 64;
/// 页体行缝（8vp）。
const BODY_GAP: u32 = 24;
/// 页体首行让位（呼吸位）。
const BODY_LEAD: u32 = 48;
/// 模拟加载时长（1.2s——进度爬升可判且不拖沓）。
const LOAD_DUR_NS: u64 = 1_200_000_000;
/// 地址行输入帽（数据层约束面——值域执法挂输入焦点协议）。
const ADDR_MAX: u32 = 48;

// —— 事件 ID 面（props on_tap 携载——take_events 消费锚）——
/// Go/Stop 按钮（加载中 = Stop 定格揭页；已载 = Go 重载）。
const EV_GO: u32 = 1;

// ---------------------------------------------------------------------------
// —— 模拟站点表（静态书签集 + 页面内容——全 ASCII、行 ≤ 32B、链接目标
//    域内自洽（单测钉板））——

/// 页体行（段落 / 链接——链接点按就地换页）。
#[derive(Debug, Clone, Copy)]
enum PLine {
    Para(&'static [u8]),
    Link { label: &'static [u8], site: usize, page: usize },
}

/// 单页（地址 + 标题 + 四行：两段落 + 两链接）。
#[derive(Debug, Clone, Copy)]
struct PPage {
    addr: &'static [u8],
    title: &'static [u8],
    lines: [PLine; 4],
}

/// 站点（书签卡面 = name + home addr + globe glyph）。
#[derive(Debug, Clone, Copy)]
struct Site {
    name: &'static [u8],
    pages: [PPage; 2],
}

/// 六站书签集（两列网格 × 三行——恰一屏纳）。
const SITES: [Site; 6] = [
    Site {
        name: b"News",
        pages: [
            PPage {
                addr: b"news.berry",
                title: b"Berry News",
                lines: [
                    PLine::Para(b"Top story: wave 4 apps land"),
                    PLine::Para(b"Weather: light rain at 18C"),
                    PLine::Link { label: b"> Sports recap", site: 0, page: 1 },
                    PLine::Link { label: b"> wiki.berry", site: 1, page: 0 },
                ],
            },
            PPage {
                addr: b"news.berry/s",
                title: b"Sports",
                lines: [
                    PLine::Para(b"Berries win the cup 3-1"),
                    PLine::Para(b"Next match is on friday"),
                    PLine::Link { label: b"> Front page", site: 0, page: 0 },
                    PLine::Link { label: b"> forum.berry", site: 5, page: 0 },
                ],
            },
        ],
    },
    Site {
        name: b"Wiki",
        pages: [
            PPage {
                addr: b"wiki.berry",
                title: b"Berry Wiki",
                lines: [
                    PLine::Para(b"BerryOS is a small OS in Rust"),
                    PLine::Para(b"This page is simulated locally"),
                    PLine::Link { label: b"> History of BerryOS", site: 1, page: 1 },
                    PLine::Link { label: b"> docs.berry", site: 4, page: 0 },
                ],
            },
            PPage {
                addr: b"wiki.berry/h",
                title: b"History",
                lines: [
                    PLine::Para(b"Wave 1: kernel and boot base"),
                    PLine::Para(b"Wave 4: app refresh lands"),
                    PLine::Link { label: b"> Main page", site: 1, page: 0 },
                    PLine::Link { label: b"> news.berry", site: 0, page: 0 },
                ],
            },
        ],
    },
    Site {
        name: b"Mail",
        pages: [
            PPage {
                addr: b"mail.berry",
                title: b"Berry Mail",
                lines: [
                    PLine::Para(b"Inbox: 3 unread messages"),
                    PLine::Para(b"Quota: 42 of 64 KiB used"),
                    PLine::Link { label: b"> Drafts folder", site: 2, page: 1 },
                    PLine::Link { label: b"> docs.berry", site: 4, page: 0 },
                ],
            },
            PPage {
                addr: b"mail.berry/d",
                title: b"Drafts",
                lines: [
                    PLine::Para(b"1 draft: hello team"),
                    PLine::Para(b"No pending sends"),
                    PLine::Link { label: b"> Inbox", site: 2, page: 0 },
                    PLine::Link { label: b"> forum.berry", site: 5, page: 0 },
                ],
            },
        ],
    },
    Site {
        name: b"Shop",
        pages: [
            PPage {
                addr: b"shop.berry",
                title: b"Berry Shop",
                lines: [
                    PLine::Para(b"Deal: keyboard at 12 berry"),
                    PLine::Para(b"Cart: 1 item ready"),
                    PLine::Link { label: b"> Order list", site: 3, page: 1 },
                    PLine::Link { label: b"> mail.berry", site: 2, page: 0 },
                ],
            },
            PPage {
                addr: b"shop.berry/o",
                title: b"Orders",
                lines: [
                    PLine::Para(b"Order 77: shipped"),
                    PLine::Para(b"Order 78: packing"),
                    PLine::Link { label: b"> Shop front", site: 3, page: 0 },
                    PLine::Link { label: b"> wiki.berry", site: 1, page: 0 },
                ],
            },
        ],
    },
    Site {
        name: b"Docs",
        pages: [
            PPage {
                addr: b"docs.berry",
                title: b"Berry Docs",
                lines: [
                    PLine::Para(b"Guides: build, flash, test"),
                    PLine::Para(b"API refs: 41 ui kinds"),
                    PLine::Link { label: b"> Quickstart", site: 4, page: 1 },
                    PLine::Link { label: b"> wiki.berry", site: 1, page: 0 },
                ],
            },
            PPage {
                addr: b"docs.berry/q",
                title: b"Quickstart",
                lines: [
                    PLine::Para(b"Step 1: cargo build"),
                    PLine::Para(b"Step 2: just image"),
                    PLine::Link { label: b"> Docs home", site: 4, page: 0 },
                    PLine::Link { label: b"> news.berry", site: 0, page: 0 },
                ],
            },
        ],
    },
    Site {
        name: b"Forum",
        pages: [
            PPage {
                addr: b"forum.berry",
                title: b"Berry Forum",
                lines: [
                    PLine::Para(b"Threads: 128, posts: 4096"),
                    PLine::Para(b"Hot thread: best berry pie?"),
                    PLine::Link { label: b"> Pie thread", site: 5, page: 1 },
                    PLine::Link { label: b"> shop.berry", site: 3, page: 0 },
                ],
            },
            PPage {
                addr: b"forum.berry/p",
                title: b"Pie thread",
                lines: [
                    PLine::Para(b"Use 2 cups of berries"),
                    PLine::Para(b"Bake 40 min at 180C"),
                    PLine::Link { label: b"> Forum home", site: 5, page: 0 },
                    PLine::Link { label: b"> docs.berry", site: 4, page: 0 },
                ],
            },
        ],
    },
];

/// 页体行数（表结构常量——两段落 + 两链接）。
const LINE_N: usize = 4;

// ---------------------------------------------------------------------------
// —— BOOKS.JSN 持久化（launcher layout_io 食谱：三约束 + 单簇近原子 +
//    严格串行单 RPC 会话 + close 即 commit）——

/// 卷根持久化文件（8.3 大写——fsmgr 单 FAT 卷根；CWD 默认根）。
const JSN_PATH: &[u8] = b"BOOKS.JSN\0";

/// JSN 读写帽（合法形恰 21B；>32 长读即坏）。
const JSN_MAX: usize = 32;

/// 「无上次到访」哨兵值（digit 域 9——站点序恒 < 6）。
const LAST_NONE: u8 = 9;

/// canonical 编码：`{"schema":1,"last":N}`（恰 21B——N = 站序 0..=5 或
/// 9 = 无）。返回字节数。
fn jsn_encode(last: Option<usize>, out: &mut [u8; JSN_MAX]) -> usize {
    const HEAD: &[u8] = b"{\"schema\":1,\"last\":";
    let d = match last {
        Some(s) => s as u8,
        None => LAST_NONE,
    };
    out[..HEAD.len()].copy_from_slice(HEAD);
    out[HEAD.len()] = b'0' + d;
    out[HEAD.len() + 1] = b'}';
    HEAD.len() + 2
}

/// 严格解析（长度/前缀/数字域任一不符 = None——调用方自愈重写）。
fn jsn_parse(b: &[u8]) -> Option<Option<usize>> {
    const HEAD: &[u8] = b"{\"schema\":1,\"last\":";
    if b.len() != HEAD.len() + 2 || &b[..HEAD.len()] != HEAD || b[b.len() - 1] != b'}' {
        return None;
    }
    let d = b[HEAD.len()];
    if !d.is_ascii_digit() {
        return None;
    }
    Some(if d == b'0' + LAST_NONE { None } else { Some((d - b'0') as usize) })
}

/// 读结局（layout_io `ReadOutcome` 同形精简）。
enum JsnRead {
    Absent,
    Bytes([u8; JSN_MAX], usize),
    Bad(&'static str),
}

/// 全量读（经 SDK `Storage::read_all`，帽 JSN_MAX——超帽即 Bad；坏读自愈由调用方回写）。
fn jsn_read() -> JsnRead {
    match Storage::read_all(JSN_PATH, JSN_MAX) {
        Ok(v) => {
            let mut buf = [0u8; JSN_MAX];
            let n = v.len().min(JSN_MAX);
            buf[..n].copy_from_slice(&v[..n]);
            JsnRead::Bytes(buf, n)
        }
        Err(StorageErr::NotFound) => JsnRead::Absent,
        Err(StorageErr::TooLarge) => JsnRead::Bad("too big"),
        Err(_) => JsnRead::Bad("read errno"),
    }
}

/// 整写（经 SDK `Storage::write_all`；写失败非致命——调用方 eprintln 常驻不死）。
fn jsn_put(data: &[u8]) -> Result<(), StorageErr> {
    Storage::write_all(JSN_PATH, data)
}

/// 持久化收口（写失败非致命——eprintln 后照用内存值常驻不死）。
fn books_save(last: Option<usize>) {
    if !Storage::available() {
        return; // 无 fs 词授权：结构性零 RPC（内存态照用）
    }
    let mut out = [0u8; JSN_MAX];
    let n = jsn_encode(last, &mut out);
    if let Err(e) = jsn_put(&out[..n]) {
        eprintln!("browser: jsn write {e:?}");
    }
}

/// 启动期读入（缺席/坏读自愈：回默认 + 重写；缺席常态零打印）。
fn books_load() -> Option<usize> {
    let d = None;
    if !Storage::available() {
        return d;
    }
    match jsn_read() {
        JsnRead::Absent => {
            books_save(d);
            d
        }
        JsnRead::Bytes(b, n) => match jsn_parse(&b[..n]) {
            Some(v) if v.is_none_or(|s| s < SITES.len()) => v,
            _ => {
                eprintln!("browser: jsn bad -- default");
                books_save(d);
                d
            }
        },
        JsnRead::Bad(why) => {
            eprintln!("browser: jsn {why} -- default");
            books_save(d);
            d
        }
    }
}

// ---------------------------------------------------------------------------
// —— RPC 半程族（launcher/settings 同形拷贝）——

/// 诊断 + 非零退出收口（app 常驻不被 reap；崩溃监督归 svcmgr
/// app_supervise 域，本进程不自救）。
fn fail(what: &str) -> ! {
    eprintln!("browser: {what}");
    // 非零退出（不 park）：svcmgr 收到非零码才打 `eco: app <ID> exit code`——失败在
    // 生产串口上可见，槽位随 reap 释放，已建的窗随 DETACH 对账销掉（契约 C4/C7）。
    exit(EXIT_FAIL)
}

/// 单节点 spec 构造（key=0——调和键路径挂账 v1.5，pattern 同形）。
fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

/// Text 叶 spec（超 TEXT_INLINE=64B loud Err——本应用文案 ≤ 32B 域内）。
fn text_spec(fg: Color, bg: Option<Color>, scale: FontSize, bytes: &[u8]) -> Result<ViewSpec, UiError> {
    Ok(vspec(
        ViewKind::Text,
        Props::Text(TextProps {
            style: TextStyle { fg, bg, scale, px_size: 0 },
            text: TextBuf::new(bytes)?,
        }),
    ))
}

/// Icon 叶 spec（显式 w/h——空供件下几何不塌；pattern icon_spec 同形）。
fn icon_spec(id: u16, fg: Color, w: u32, h: u32) -> ViewSpec {
    vspec(ViewKind::Icon, Props::Icon(IconProps { id, fg, w: Some(w), h: Some(h) }))
}

/// ItemState 五态底色 → Color（预混表 u32 拆包——值单源 pattern.rs）。
fn state_color(v: u32) -> Color {
    Color { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 }
}

/// 尾接辅助（零分配文案装配）。
fn put(out: &mut [u8], k: &mut usize, s: &[u8]) {
    out[*k..*k + s.len()].copy_from_slice(s);
    *k += s.len();
}

/// 「Loading n%」文案（permille → 0..=100 百分数；满格 100 三位档；
/// ≤ 13B）。
fn pct_bytes(pm: u32, out: &mut [u8; 16]) -> usize {
    let mut k = 0usize;
    put(out, &mut k, b"Loading ");
    let pct = (pm / 10).min(100);
    if pct >= 100 {
        put(out, &mut k, b"100");
    } else {
        if pct >= 10 {
            out[k] = b'0' + (pct / 10) as u8;
            k += 1;
        }
        out[k] = b'0' + (pct % 10) as u8;
        k += 1;
    }
    put(out, &mut k, b"%");
    k
}

/// 「Last: <addr>」文案（None = 空文隐藏；≤ 24B）。
fn last_bytes(last: Option<usize>, out: &mut [u8; 32]) -> usize {
    let Some(s) = last else { return 0 };
    let mut k = 0usize;
    put(out, &mut k, b"Last: ");
    put(out, &mut k, SITES[s].pages[0].addr);
    k
}

// ---------------------------------------------------------------------------
// —— 应用状态（建树一次落定 + 运行期翻转面）——

/// 书签卡注册（命中域 = 卡 Stack 界（Card 子树全幅）；按压层 = 面层
/// Rect——ItemState 五态换底）。
#[derive(Debug, Clone, Copy)]
struct CardReg {
    /// 卡叠放根（bounds 命中域 + remove 锚）。
    stack: NodeId,
    /// 按压面层 Rect（Normal = 卡面白常态隐形 / Pressed = brand 20% 预混）。
    press: NodeId,
    /// 站点序。
    site: usize,
}

/// 页页运行态（open_page 落位 / pop 经 NavHost `take_popped` 移交
/// remove——contacts 详情页同形的复用形；全字段 Copy——帧循环消费免借
/// 用舞）。
#[derive(Debug, Clone, Copy)]
struct PageView {
    /// app_bar 返回 glyph（Click 锚 → pop 回书签）。
    back: NodeId,
    /// app_bar 的站名（就地换页跨站时换文）。
    title: NodeId,
    /// 尾随刷新 glyph（Click 锚 → 重载当前页）。
    refresh: NodeId,
    /// 地址行 Input（值面 = 当前地址；可敲——键盘帧经 `Ui::key_input` 落进来）。
    addr: NodeId,
    /// Go/Stop 按钮（label 随加载态换文；EV_GO 事件锚）。
    go: NodeId,
    /// 进度条（Progress kind——permille 值面 set_props 步进）。
    prog: NodeId,
    /// 进度行文案（"Loading n%" / "Done"）。
    pct: NodeId,
    /// 页体锚（Col cross=Center——子树整体重建面）。
    body: NodeId,
    /// 现行页体子树根（rebuild 先 remove）。
    body_child: Option<NodeId>,
    /// 当前站点序。
    site: usize,
    /// 当前页序（站内 0/1）。
    page: usize,
    /// 加载相（true = Loading 爬升中 / false = Loaded 页体在席）。
    loading: bool,
    /// 加载起拍（时间基 permille = elapsed/1.2ms）。
    load_start: u64,
    /// 上次已落屏 permille（幂等门——省 set_props 空转）。
    permille: u32,
    /// 页内链接锚表（Loaded 页体的可点行——(Text 节点, 目标站, 目标页)）。
    links: [Option<(NodeId, usize, usize)>; LINE_N],
}

/// 应用运行态。
struct App {
    /// 主题 token 组（light 档——全页配色单源）。
    t: Tokens,
    /// 视口宽（px）。
    vp_w: u32,
    /// 视口高（px）。
    vp_h: u32,
    /// 页栈状态机（NavHost——页页 push/pop 按帧预算推拉；书签页 = depth 0
    /// 常驻底页）。
    nav: NavHost,
    /// NavHost 栈容器（页挂载锚）。
    nav_root: NodeId,
    /// 上次地址行 Text（BOOKS.JSN 回显——空文隐藏）。
    last_text: NodeId,
    /// 书签卡表。
    cards: [Option<CardReg>; SITES.len()],
    /// 页页（Some = 在栈/在过渡——书签命中门控）。
    page: Option<PageView>,
    /// 上次到访站（BOOKS.JSN 持久面）。
    last: Option<usize>,
    /// 按压中书签卡（Press 置 / Release·Cancel·DragStart 还原）。
    pressed: Option<usize>,
}

/// 几何命中：坐标 → 书签卡站序（`ui.bounds` 卡叠放界包含判定——Card
/// 子树全幅，卡内任意节点命中都落本界；Click 无坐标面故走 Release
/// 判定；站序取 `CardReg.site` 单源——非表位假设）。
fn card_at(ui: &mut UiMain, a: &App, x: u32, y: u32) -> Option<usize> {
    for c in a.cards.iter().flatten() {
        if let Ok(b) = ui.bounds(c.stack) {
            let (x, y) = (x as i64, y as i64);
            if x >= b.x as i64
                && y >= b.y as i64
                && x < b.x as i64 + b.w as i64
                && y < b.y as i64 + b.h as i64
            {
                return Some(c.site);
            }
        }
    }
    None
}

/// 卡按压换底（ItemState 五态预混表单源——Normal = 卡面白还原 /
/// Pressed = brand 20% 预混白；files 批行按压同形）。
fn card_tint(ui: &mut UiMain, a: &App, idx: usize, on: bool) {
    let Some(c) = a.cards[idx] else { return };
    let st = if on { ItemState::Pressed } else { ItemState::Normal };
    // 圆角跟卡面同值：按压层整幅盖在卡上，直角的层会把卡的圆角盖成直角。
    let props = Props::Rect(RectProps { bg: state_color(st.bg()), w: None, h: None, radius: CARD_RADIUS });
    if let Err(e) = ui.set_props(c.press, props) {
        eprintln!("browser: card press err={e:?}");
    }
}

/// 上次地址行回显（last 变更点同拍调用——open/navigate）。
fn refresh_last(ui: &mut UiMain, a: &App) {
    let mut buf = [0u8; 32];
    let n = last_bytes(a.last, &mut buf);
    if let Err(e) = ui.set_text(a.last_text, &buf[..n]) {
        eprintln!("browser: last set err={e:?}");
    }
}

/// Go/Stop 按钮 label 换文（加载态双档——contacts Star 按钮同形 set_props）。
fn set_go_label(ui: &mut UiMain, pv: &PageView, loading: bool) -> Result<(), UiError> {
    let label: &[u8] = if loading { b"Stop" } else { b"Go" };
    ui.set_props(
        pv.go,
        Props::Button(ButtonProps { label: TextBuf::new(label)?, style: ButtonStyle::Filled, on_tap: EV_GO }),
    )
}

/// 页体重建（Loading/Loaded 两态——旧子树整 retire 后按当前相挂新体；
/// Loaded 相链接行入 `links` 锚表）。
fn rebuild_body(ui: &mut UiMain, a: &mut App) -> Result<(), UiError> {
    let t = a.t;
    let vp_w = a.vp_w;
    let (site, page, loading) = match a.page.as_mut() {
        Some(pv) => {
            if let Some(old) = pv.body_child.take() {
                ui.remove(old)?;
            }
            pv.links = [None; LINE_N];
            (pv.site, pv.page, pv.loading)
        }
        None => return Ok(()),
    };
    let pv = a.page.as_mut().expect("page just matched");
    let body = pv.body;
    let content_w = vp_w.saturating_sub(2 * SIDE_PAD);

    let inner = ui.add(
        body,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: BODY_GAP,
            w: Some(content_w),
            h: None,
            cross: CrossAlign::Start,
        })),
    )?;
    if loading {
        // Loading 相：占位文案 + 诚实标注（页体满格后由 finish_load 揭）。
        pattern::spacer(ui, inner, 1, BODY_LEAD)?;
        ui.add(inner, text_spec(t.font_secondary, None, FontSize::S24x48, b"Loading page...")?)?;
        ui.add(inner, text_spec(t.font_secondary, None, FontSize::S16x32, b"local page - simulated net")?)?;
    } else {
        // Loaded 相：页标题 + 行集（段落次级色 / 链接 brand 色 + "> " 前
        // 缀）+ 底部诚实标注。
        let pg = &SITES[site].pages[page];
        pattern::spacer(ui, inner, 1, BODY_LEAD)?;
        let title = ui.add(inner, text_spec(t.font_primary, None, FontSize::S32x48, pg.title)?)?;
        let _ = ui.set_a11y(title, ROLE_TEXT, pg.title);
        let mut li = 0usize;
        for line in pg.lines.iter() {
            match *line {
                PLine::Para(bytes) => {
                    ui.add(inner, text_spec(t.font_secondary, None, FontSize::S16x32, bytes)?)?;
                }
                PLine::Link { label, site: ts, page: tp } => {
                    let node = ui.add(inner, text_spec(t.brand, None, FontSize::S24x48, label)?)?;
                    let _ = ui.set_a11y(node, ROLE_BUTTON, label);
                    pv.links[li] = Some((node, ts, tp));
                    li += 1;
                }
            }
        }
        ui.add(inner, text_spec(t.font_secondary, None, FontSize::S16x32, b"simulated page - no net")?)?;
    }
    pv.body_child = Some(inner);
    Ok(())
}

/// 加载完成定格（progress=1000 + 页体揭载 + Go 档换文；Stop 按钮/
/// 爬升到期两消费点）。
fn finish_load(ui: &mut UiMain, a: &mut App) -> Result<(), UiError> {
    let Some(pv) = a.page.as_mut() else { return Ok(()) };
    if !pv.loading {
        return Ok(());
    }
    pv.loading = false;
    pv.permille = PERMILLE_MAX;
    let (prog, pct, pvc) = (pv.prog, pv.pct, *pv);
    ui.set_props(prog, Props::Progress(ProgressProps { value: PERMILLE_MAX, style: ProgressStyle::Linear }))?;
    ui.set_text(pct, b"Done")?;
    set_go_label(ui, &pvc, false)?;
    rebuild_body(ui, a)
}

/// 重启加载（当前页 progress 归零重爬——刷新 glyph / Go（已载档）/ 链接
/// 点按同页位）。
fn restart_load(ui: &mut UiMain, a: &mut App) -> Result<(), UiError> {
    let Some(pv) = a.page.as_mut() else { return Ok(()) };
    pv.loading = true;
    pv.load_start = now();
    pv.permille = 0;
    let (prog, pct, pvc) = (pv.prog, pv.pct, *pv);
    ui.set_props(prog, Props::Progress(ProgressProps { value: 0, style: ProgressStyle::Linear }))?;
    ui.set_text(pct, b"Loading 0%")?;
    set_go_label(ui, &pvc, true)?;
    rebuild_body(ui, a)
}

/// 就地换页（链接点按——历史 v1 单级：同栈位换 site/page + 重启加载，
/// 不叠 NavStack；同页加载中 = 幂等忽略）。
fn navigate(ui: &mut UiMain, a: &mut App, site: usize, page: usize) -> Result<(), UiError> {
    let addr = SITES[site].pages[page].addr;
    {
        let Some(pv) = a.page.as_mut() else { return Ok(()) };
        if pv.site == site && pv.page == page && pv.loading {
            return Ok(()); // 同页爬升中——幂等
        }
        pv.site = site;
        pv.page = page;
        ui.set_props(
            pv.addr,
            Props::Input(InputProps {
                placeholder: TextBuf::new(b"Enter an address")?,
                max_len: ADDR_MAX,
                input_kind: InputKind::Text,
            }),
        )?;
        ui.set_input_text(pv.addr, addr)?;
        // 顶栏站名跟着换（跨站换页时此前留着旧站名）；标题与刷新键之间是弹性
        // 占位，站名换了长度刷新键仍钉在右缘，不用重算。
        ui.set_text(pv.title, SITES[site].name)?;
        let _ = ui.set_a11y(pv.title, ROLE_TEXT, SITES[site].name);
    }
    a.last = Some(site);
    books_save(a.last);
    refresh_last(ui, a);
    restart_load(ui, a)
}

/// 地址 →（站序、页序）：去掉首尾空格、`http://` 或 `https://` 前缀与结尾
/// 的一个斜杠之后，与站点表里的页地址逐条比。找不到、空地址返 None。
fn find_page(addr: &[u8]) -> Option<(usize, usize)> {
    let mut a = addr;
    while let [b' ', rest @ ..] = a {
        a = rest;
    }
    while let [rest @ .., b' '] = a {
        a = rest;
    }
    for prefix in [&b"http://"[..], &b"https://"[..]] {
        if let Some(rest) = a.strip_prefix(prefix) {
            a = rest;
        }
    }
    if let Some(rest) = a.strip_suffix(b"/") {
        a = rest;
    }
    if a.is_empty() {
        return None;
    }
    SITES
        .iter()
        .enumerate()
        .find_map(|(si, s)| s.pages.iter().enumerate().find(|(_, p)| p.addr == a).map(|(pi, _)| (si, pi)))
}

/// Go（已载档）：读地址框里的字。空地址或还是当前页的地址 = 重载；站点表里
/// 有的别的地址 = 就地换页；找不到的在进度行上如实说一句（页不动）。
fn go(ui: &mut UiMain, a: &mut App) -> Result<(), UiError> {
    let Some(pv) = a.page.as_ref() else { return Ok(()) };
    let (addr_node, pct, cur) = (pv.addr, pv.pct, (pv.site, pv.page));
    let mut buf = [0u8; ADDR_MAX as usize];
    let typed = ui.input_text(addr_node).unwrap_or(&[]);
    let n = typed.len().min(buf.len());
    buf[..n].copy_from_slice(&typed[..n]);
    if n == 0 {
        ui.set_input_text(addr_node, SITES[cur.0].pages[cur.1].addr)?;
        return restart_load(ui, a);
    }
    match find_page(&buf[..n]) {
        Some(t) if t == cur => restart_load(ui, a),
        Some((s, p)) => navigate(ui, a, s, p),
        None => ui.set_text(pct, b"Not found - simulated, no net"),
    }
}

/// 建页页 + 入栈（书签卡命中消费点——contacts 详情页同形：Stack[不透明
/// 页底, 内容 Col] + app_bar(back) + 尾随刷新 glyph + 地址行 + 进度行 +
/// 页体锚；push 按帧预算右滑入）。Err = 容量/文本域违例 → 调用方收口。
fn open_page(ui: &mut UiMain, a: &mut App, site: usize) -> Result<(), UiError> {
    if a.page.is_some() {
        return Ok(()); // 连点门（contacts 同款：在栈/在过渡不开新页）
    }
    let t = a.t;
    let (vp_w, vp_h) = (a.vp_w, a.vp_h);
    let name = SITES[site].name;
    let addr = SITES[site].pages[0].addr;

    let root = pattern::stack(ui, a.nav_root)?;
    // 不透明页底（NavHost 滑入期页下内容不可透——pattern app_bar「面层
    // Rect」叠层语同款 + 页域任意 damage 恒有重绘覆盖源）。
    ui.add(root, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: t.bg_page, w: None, h: None, radius: 0 })))?;
    let body = ui.add(
        root,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: BODY_GAP,
            w: Some(vp_w),
            h: Some(vp_h),
            cross: CrossAlign::Stretch,
        })),
    )?;

    // —— 顶栏：app_bar(站名, back=true) + 尾随刷新 glyph（bar 行补挂——
    //    top_bar 配方无返回位、app_bar 无动作位，「Back+刷新」两键的
    //    pattern 组合承载）——
    let bar = pattern::app_bar(ui, body, &t, name, true)?;
    // 尾随动作位（刷新 glyph 钉右缘）：bar 行 = [lead, back, title, 弹性占位,
    // refresh, 尾留白 16vp]——top_bar 配方同形（返回位 + 动作位的组合在这里手搭）。
    pattern::flex(ui, bar.bar, 1)?;
    let refresh = ui.add(bar.bar, icon_spec(icons::REFRESH, t.font_primary, APP_BAR_BACK, APP_BAR_BACK))?;
    pattern::spacer(ui, bar.bar, pattern::APPBAR_TITLE_INSET, 1)?;

    // —— 地址行：Input（值面 = placeholder 承载）+ 推位 + Go/Stop ——
    // 行高 = 地址框 Input 的内在高（密度 3 = 144；Go 按钮同高）。密度 1（紧凑档）
    // 的行里留上下呼吸（原 96 高的行不变）。
    let addr_row_h = if ui.density() >= berry_ui::Density::TWO { ui.geom().input_h } else { ADDR_ROW_H };
    let addr_row = ui.add(
        body,
        vspec(ViewKind::Row, Props::Row(RowProps {
            gap: 0,
            w: Some(vp_w),
            h: Some(addr_row_h),
            cross: CrossAlign::Center,
        })),
    )?;
    pattern::spacer(ui, addr_row, SIDE_PAD, 1)?;
    let addr_in = ui.add(
        addr_row,
        vspec(ViewKind::Input, Props::Input(InputProps {
            placeholder: TextBuf::new(b"Enter an address")?,
            max_len: ADDR_MAX,
            input_kind: InputKind::Text,
        })),
    )?;
    ui.set_input_text(addr_in, addr)?;
    // 弹性占位：Go/Stop 钉在右沿。
    pattern::flex(ui, addr_row, 1)?;
    let go = ui.add(
        addr_row,
        vspec(ViewKind::Button, Props::Button(ButtonProps {
            label: TextBuf::new(b"Stop")?,
            style: ButtonStyle::Filled,
            on_tap: EV_GO,
        })),
    )?;
    pattern::spacer(ui, addr_row, SIDE_PAD, 1)?;

    // —— 进度行：Progress(Linear) + 百分文案 ——
    let prog_row = ui.add(
        body,
        vspec(ViewKind::Row, Props::Row(RowProps {
            gap: 0,
            w: Some(vp_w),
            h: Some(PROG_ROW_H),
            cross: CrossAlign::Center,
        })),
    )?;
    pattern::spacer(ui, prog_row, SIDE_PAD, 1)?;
    let prog = ui.add(
        prog_row,
        vspec(ViewKind::Progress, Props::Progress(ProgressProps { value: 0, style: ProgressStyle::Linear })),
    )?;
    pattern::spacer(ui, prog_row, CARD_GAP, 1)?;
    // 百分文案：密度 1 是 S16x32；密度 2 起跟组件标签同档（S24x48）。
    let pct_font = if ui.density() >= berry_ui::Density::TWO { ui.geom().label } else { FontSize::S16x32 };
    let pct = ui.add(prog_row, text_spec(t.font_secondary, None, pct_font, b"Loading 0%")?)?;
    pattern::flex(ui, prog_row, 1)?;
    pattern::spacer(ui, prog_row, SIDE_PAD, 1)?;

    // —— 页体锚（Col cross=Center——子树整体重建面，rebuild_body 挂载）。
    let body_anchor = ui.add(
        body,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: 0,
            w: Some(vp_w),
            h: None,
            cross: CrossAlign::Center,
        })),
    )?;

    // a11y（表帽 32 内：pattern 内建 3 + 本页 4 + 页体链接 ≤ 2 ≈ 9）。
    let _ = ui.set_a11y(refresh, ROLE_BUTTON, b"refresh");
    let _ = ui.set_a11y(addr_in, ROLE_TEXT, b"address");
    let _ = ui.set_a11y(go, ROLE_BUTTON, b"go");

    // Go 按钮按压视觉 = 引擎 press_map（Button 在 visual 白名单——files
    // Up 按钮同形；整表替换语义，页页唯一登记件）。
    ui.set_press_map(&[(go, go)])?;

    let pv = PageView {
        back: bar.back.expect("app_bar back=true"),
        title: bar.title,
        refresh,
        addr: addr_in,
        go,
        prog,
        pct,
        body: body_anchor,
        body_child: None,
        site,
        page: 0,
        loading: true,
        load_start: now(),
        permille: 0,
        links: [None; LINE_N],
    };
    a.page = Some(pv);
    rebuild_body(ui, a)?;

    // 入栈（页已挂 nav_root 下 = z 顶）+ 300ms 滑入起拍。
    a.nav.push(ui, root)?;

    a.last = Some(site);
    books_save(a.last);
    refresh_last(ui, a);
    Ok(())
}

/// 建树总装（main 一次调用）：NavHost 挂根 → 书签页（TopBar + 上次
/// 地址行 + 两列卡片网格——常驻底页不 push）。
fn build_all(ui: &mut UiMain, last: Option<usize>) -> Result<App, UiError> {
    let (vp_w, vp_h) = ui.viewport();
    let t = Tokens::pick(Theme::Light);
    let root = ui.root();
    let mut nav = NavHost::new();
    let nav_root = nav.attach(ui, root)?;

    // —— 书签页（depth 0 常驻底页）——
    let home = pattern::stack(ui, nav_root)?;
    ui.add(home, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: t.bg_page, w: None, h: None, radius: 0 })))?;
    let content = ui.add(
        home,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: BODY_GAP,
            w: Some(vp_w),
            h: None,
            cross: CrossAlign::Stretch,
        })),
    )?;
    // 顶栏（pattern 配方——56vp 高、标题起始 16vp、零动作位）。
    pattern::top_bar(ui, content, &t, b"Browser", &[])?;
    // 上次地址行（BOOKS.JSN 回显——空文隐藏；驻留常显非瞬态）。左右与书签
    // 网格对齐（各留 SIDE_PAD）。
    let mut lbuf = [0u8; 32];
    let ln = last_bytes(last, &mut lbuf);
    let last_row = ui.add(
        content,
        vspec(ViewKind::Row, Props::Row(RowProps { gap: 0, w: Some(vp_w), h: None, cross: CrossAlign::Center })),
    )?;
    pattern::spacer(ui, last_row, SIDE_PAD, 1)?;
    let last_text = ui.add(last_row, text_spec(t.font_secondary, None, FontSize::S16x32, &lbuf[..ln])?)?;
    pattern::spacer(ui, last_row, SIDE_PAD, 1)?;
    let _ = ui.set_a11y(last_text, ROLE_TEXT, b"last");

    // —— 两列书签卡片网格（格宽 = 等分轨（Grid §4.2 同式整数除）；
    //    卡 = pattern::card 配方 elevation 1 + globe glyph 前导图标 +
    //    站名/地址双行；按压层 = Stack 面层 Rect（ItemState 单源），
    //    内容行置顶层盖按压层——files 批行装配同形）——
    let track = vp_w.saturating_sub(2 * SIDE_PAD + (GRID_COLS - 1) * GRID_GAP) / GRID_COLS;
    let grid_w = GRID_COLS * track + (GRID_COLS - 1) * GRID_GAP;
    let rows = (SITES.len() as u32 + GRID_COLS - 1) / GRID_COLS;
    let holder = ui.add(
        content,
        vspec(ViewKind::Row, Props::Row(RowProps {
            gap: 0,
            w: Some(vp_w),
            h: None,
            cross: CrossAlign::Start,
        })),
    )?;
    pattern::spacer(ui, holder, SIDE_PAD, 1)?;
    let grid = ui.add(
        holder,
        vspec(ViewKind::Grid, Props::Grid(GridProps {
            cols: GRID_COLS as u8,
            rows: rows as u8,
            gap: GRID_GAP,
            cross: CrossAlign::Start,
            w: Some(grid_w),
            h: None,
        })),
    )?;
    pattern::spacer(ui, holder, SIDE_PAD, 1)?;

    let mut cards = [None; SITES.len()];
    for (i, s) in SITES.iter().enumerate() {
        let sk = pattern::stack(ui, grid)?;
        // 卡片本体（pattern::card 配方——elevation 0：elevation > 0 的阴影
        // 带会被下方不透明按压面层盖没（v1 无 alpha 通道）故取平卡，files
        // /photos 批同裁定；无配方内置前导图标（内容层自挂 glyph——按压
        // 层叠层习语下配方内置件会被面层盖没））。
        pattern::card(ui, sk, &t, 0, None)?;
        // 五态按压层（Normal = 卡面白——常态隐形；Pressed = brand 20% 预混）。
        // 圆角跟卡面同值（list_item 配方的卡面圆角）——层比卡面大，直角会盖掉圆角。
        let press = ui.add(
            sk,
            vspec(ViewKind::Rect, Props::Rect(RectProps { bg: state_color(ItemState::Normal.bg()), w: None, h: None, radius: CARD_RADIUS })),
        )?;
        // 内容行（置顶层——图标 + 站名/地址双行盖按压层之上）。
        let crow = ui.add(
            sk,
            vspec(ViewKind::Row, Props::Row(RowProps {
                gap: CARD_GAP,
                w: Some(track),
                h: Some(LISTITEM_H),
                cross: CrossAlign::Center,
            })),
        )?;
        pattern::spacer(ui, crow, LISTITEM_PAD_X, 1)?;
        let with_icon = track >= CARD_ICON_MIN_W; // 窄视口防御：藏图标防溢出
        if with_icon {
            let icon = ui.add(crow, icon_spec(icons::GLOBE, t.brand, ICON_SZ, ICON_SZ))?;
            let _ = ui.set_a11y(icon, ROLE_LIST_ITEM, s.name);
        }
        let labels = ui.add(
            crow,
            vspec(ViewKind::Col, Props::Col(ColProps {
                gap: 8,
                w: None,
                h: None,
                cross: CrossAlign::Start,
            })),
        )?;
        let name = ui.add(labels, text_spec(t.font_primary, None, FontSize::S24x48, s.name)?)?;
        ui.add(labels, text_spec(t.font_secondary, None, FontSize::S16x32, s.pages[0].addr)?)?;
        pattern::spacer(ui, crow, LISTITEM_PAD_X, 1)?;
        if !with_icon {
            let _ = ui.set_a11y(name, ROLE_LIST_ITEM, s.name);
        }
        cards[i] = Some(CardReg { stack: sk, press, site: i });
    }

    Ok(App {
        t,
        vp_w,
        vp_h,
        nav,
        nav_root,
        last_text,
        cards,
        page: None,
        last,
        pressed: None,
    })
}

app_entry!("bin/browser", app);

/// 入口：`app_entry!` 已埋 crt0 锚点、锁跳板并校验 `argv[0]`；开窗到帧缓冲的 GUI 运行时
/// 由 `berry_sdk::gui::session` 收编（十维 S4），本函数只剩页面装配。
fn app(_ctx: &berry_sdk::AppContext) -> std::process::ExitCode {
    // 页面是浅底（Theme::Light）：按页底色亮度报深墨（位域映射单源在 session::bar_ink_bits）。
    let ink = session::bar_ink_bits(pattern::ink_style_for(Tokens::pick(Theme::Light).bg_page));
    let mut gui = match Gui::open_edge_to_edge(ink) {
        Ok(g) => g,
        Err(e) => fail(e.as_str()),
    };
    eprintln!(
        "browser: wm v={} {}x{} input={}",
        gui.wm_version(),
        gui.disp().0,
        gui.disp().1,
        gui.input_alive() as u8
    );
    {
        let (ex, ey, ew, eh) = gui.eff();
        eprintln!("browser: window wid={} eff={}x{}+{}+{}", gui.wid(), ew, eh, ex, ey);
    }

    // —— UI arena 堆置（settings 先例：UiMain 构造中间体 LTO 后仍部分
    //    落栈 ~29KB；Box::leak = 常驻面 leak 即分配）。
    // 视口 = 窗的有效矩形（裁决 S4：应用在有效矩形里排版与命中，指针坐标是窗内坐标）。
    let (vw, vh) = gui.viewport();
    // 显示档位判据在密度不变量上表达（「密度 ≥ 2」；R2 不给二值档位开口子）。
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
    static TEXT_METRICS: berry_ui::ProportionalTextMetrics = berry_ui::ProportionalTextMetrics;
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
            eprintln!("browser: vector font ok bytes={}", bytes.len());
        } else {
            eprintln!("browser: vector font bad");
        }
    }
    // 手指闲散按显示档位取（视口是内容带，不拿它判档）：大档 24 像素、紧凑档 8 像素。
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(big));
    // 圆角系数属于全局界面样式，取窗口管理器下发的那一份（主题圆角的唯一出口）。
    ui.set_radius_scale(gui.style().radius_permille);
    // 组件密度按显示档位取（同一个档位判据）：大档 3——地址框 600×144、Go/Stop 144 高、
    // 进度条 600×24；紧凑档 1。必须早于建树。
    ui.set_density(gui.density());
    // 系统符号包在位（拉起方和字库装在同一枚只读 VMO 里映进本进程）就装上——应用栏
    // 返回键、刷新键与书签卡的地球这些约定图标号的符号由它供给，应用自带不了、也不必
    // 自带像素面。
    if let Some(pack) = symbol_pack() {
        let _ = ui.set_symbol_pack(pack);
    }

    // —— BOOKS.JSN 读入（三约束）+ 建树（Err = 容量/文本域违例 → 收口）。
    let last = books_load();
    let mut a = match build_all(ui, last) {
        Ok(a) => a,
        Err(e) => fail(&format!("build err={e:?}")),
    };

    // —— 帧循环（常驻义务——永不返回）。
    run(&mut gui, ui, &mut a)
}

/// 帧循环 + 输入 + 事件消费（settings 食谱 + 四增量：Msg 双面消费
///（卡按压/命中几何面 + Click 锚面（back/刷新/链接））、NavHost tick +
/// take_popped、进度爬升时间基步进、EV_GO 双档）。
fn run(gui: &mut Gui, ui: &'static mut UiMain, a: &mut App) -> ! {
    let text_bytes = text_arena().unwrap_or(&mut []);
    let text_records = berry_ui::vector::records();
    let mut text_fb = 0u64; // 已经出过声的「退回点阵」累计数
    let scratch: &'static mut [GlyphPos] =
        Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; SCRATCH_GLYPHS].into_boxed_slice());

    // —— vsync 协商 + 起振（首帧整帧 damage）。
    ui.set_vsync(VSYNC_NS, 0);
    ui.wake(now());

    let mut last_vote: Option<frame::VoteBallot> = None; // 票面变化才发
    let mut presented: u64 = 0; // FRAME_CALLBACK 过链计数（首帧诊断门）
    let boot_density = gui.density(); // 起机时的显示密度：界面样式的密度与它不同，本应用的版式就跟不上了
    let mut restyle_exit = false; // 显示密度变了：收起期间退出，下次打开按新密度建页
    let mut force_full = false; // 露出后的第一帧要整帧（收起期间帧缓冲没被提交过）
    let mut pct_buf = [0u8; 16]; // 进度文案 scratch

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
            // 系统返回键（2026-12-05 返回层级）：在页页就退回书签页——与屏上的返回钮同一条路（`nav.pop`），
            // 告诉窗口管理器这一次返回消费了、窗不动；在书签页才整件退出：销自己的窗、以 0 退出。
            //
            // 只问栈，一个调用说完「退得了就退、退不了才退出」：书签页是常驻底页、不入栈（见 `build_all`），
            // 页页在栈里时栈深是 1；`NavHost::pop` 栈空时返 false。出栈动画（按帧预算）是逻辑弹栈即时——动画里
            // 再按一下栈已空，照旧整件退出（连按两下 = 退一级再退出）。别拿「栈深大于 1」当条件：书签页不在
            // 栈里，那样写页页上按返回会直接退出应用。
            Poll::Back => {
                if a.nav.pop(ui) {
                    gui.back_handled();
                    ui.wake(now());
                } else {
                    eprintln!("browser: back, closing");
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
                eprintln!("browser: window gone (destroyed by system), exiting");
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
                eprintln!("browser: window geometry moved to {g:?} (viewport frozen), exiting");
                gui.destroy();
                exit(EXIT_FAIL);
            }
        }

        // —— 真实输入：收上一轮 INPUT_POLL 应答并挂下一轮；键盘帧进地址栏（提交即完成加载或跳转），
        //    指针帧入引擎。收发与解码在 berry-sdk::gui::session，这里只认已分注的事件与判读结果。
        let mut submit = false;
        let input = gui.poll_input(|item| match item {
            InputItem::Pointer { phase, pointer_id, x, y, ts_ns, buttons, pressure } => {
                let pe = berry_ui::hit::PtrEvent::from_wire(phase, pointer_id, x, y, ts_ns, buttons, pressure);
                if let Err(e) = ui.push_pointer(pe) {
                    eprintln!("browser: input push err={e:?}");
                }
            }
            InputItem::Key { code, ts_ns } => {
                if code > u8::MAX as u32 {
                    return;
                }
                match ui.key_input(code as u8, ts_ns) {
                    KeyAct::Changed => ui.wake(now()),
                    KeyAct::Submitted => submit = true,
                    KeyAct::Ignored => {}
                }
            }
        });
        match input {
            InputPoll::Events => {
                ui.wake(now());
                if submit {
                    let loading = a.page.as_ref().is_some_and(|p| p.loading);
                    let r = if loading { finish_load(ui, a) } else { go(ui, a) };
                    if let Err(e) = r {
                        eprintln!("browser: go err={e:?}");
                    }
                    ui.wake(now());
                }
            }
            InputPoll::Again | InputPoll::Pending | InputPoll::NotArmed => {}
            InputPoll::Status(st) => eprintln!("browser: input poll st={st}"),
            InputPoll::BadLen(nb) => eprintln!("browser: input poll rep bad len={nb}"),
            InputPoll::Dead => eprintln!("browser: input face lost（静态页续活）"),
            InputPoll::CloseFailed => fail("handle close"),
        }

        // —— 输入泵（referee + 重采样 + widget_react——引擎单口）；
        //    Msg 双面消费：卡命中 = Release 几何判定（Click 无坐标面）；
        //    back/刷新/链接 = Click 锚判定。
        // 重采样目标取当前时刻（`pump_input_at`——规则 15：不喂上一帧的 expected，拖跟预测才在）。
        let msgs = ui.pump_input_at(t_now);
        for m in msgs.iter() {
            match *m {
                Msg::Press { x, y, .. } => {
                    // 卡按压反馈（ItemState 五态换底——书签页域）。
                    if a.page.is_none() {
                        if let Some(c) = card_at(ui, a, x, y) {
                            card_tint(ui, a, c, true);
                            a.pressed = Some(c);
                        }
                    }
                }
                Msg::Release { x, y, .. } => {
                    if let Some(c) = a.pressed.take() {
                        card_tint(ui, a, c, false);
                    }
                    // 卡命中 → 页页入栈（非拖 up 路径——slop 内 up 才有
                    // Release，拖拽路径自然豁免误触）。
                    if a.page.is_none() {
                        if let Some(site) = card_at(ui, a, x, y) {
                            match open_page(ui, a, site) {
                                Ok(()) => ui.wake(now()),
                                Err(e) => eprintln!("browser: page open err={e:?}"),
                            }
                        }
                    }
                }
                Msg::Cancel { .. } => {
                    if let Some(c) = a.pressed.take() {
                        card_tint(ui, a, c, false);
                    }
                }
                Msg::DragStart { .. } => {
                    // 拖起 = 按压视觉还原（拖路径无 Release——补还原面）。
                    if let Some(c) = a.pressed.take() {
                        card_tint(ui, a, c, false);
                    }
                }
                Msg::Click { node } => {
                    // 页页三锚：返回 glyph（pop 回书签）/ 刷新 glyph（重载
                    // 当前页）/ 链接行（就地换页——历史 v1 单级）。
                    if let Some(pv) = a.page {
                        if node == pv.back {
                            if a.nav.pop(ui) {
                                ui.wake(now());
                            }
                        } else if node == pv.refresh {
                            if let Err(e) = restart_load(ui, a) {
                                eprintln!("browser: reload err={e:?}");
                            }
                            ui.wake(now());
                        } else if let Some((ts, tp)) = pv.links.iter().flatten().find(|(n, _, _)| *n == node).map(|&(_, s, p)| (s, p)) {
                            if let Err(e) = navigate(ui, a, ts, tp) {
                                eprintln!("browser: nav err={e:?}");
                            }
                            ui.wake(now());
                        }
                    }
                }
                _ => {}
            }
        }

        // —— NavHost 推拉动画步进（在途 → 每帧推进 + 保活）。
        if a.nav.tick(ui, t_now) {
            ui.wake(t_now);
        }
        // —— 出栈完结页移交 remove（back 路径收口——书签页回显零重建）。
        if let Some(node) = a.nav.take_popped() {
            if let Err(e) = ui.remove(node) {
                fail(&format!("page remove err={e:?}"));
            }
            a.page = None;
            a.pressed = None;
            ui.wake(t_now);
        }

        // —— 组件事件消费（widget_react 产物）：Go/Stop 双档（加载中 =
        //    Stop 定格揭页；已载 = Go 去地址框里的地址——当前地址即重载）。
        let evs = ui.take_events();
        for ev in evs.iter() {
            match ev.event {
                EV_GO => {
                    let loading = a.page.as_ref().is_some_and(|p| p.loading);
                    let r = if loading { finish_load(ui, a) } else { go(ui, a) };
                    if let Err(e) = r {
                        eprintln!("browser: go err={e:?}");
                    }
                    ui.wake(now());
                }
                _ => {}
            }
        }

        // —— 进度爬升（Loading 相：时间基 permille = elapsed/1.2ms——
        //    帧率无关；Run 保活每 vsync 一格 set_props/set_text）。
        let mut loaded_now = false;
        if let Some(pv) = a.page.as_mut() {
            if pv.loading {
                ui.wake(t_now);
                let el = t_now.saturating_sub(pv.load_start);
                let pm = ((el / (LOAD_DUR_NS / 1000)) as u32).min(PERMILLE_MAX);
                if pm != pv.permille {
                    pv.permille = pm;
                    let (prog, pct) = (pv.prog, pv.pct);
                    if let Err(e) = ui.set_props(
                        prog,
                        Props::Progress(ProgressProps { value: pm, style: ProgressStyle::Linear }),
                    ) {
                        eprintln!("browser: prog set err={e:?}");
                    }
                    let pn = pct_bytes(pm, &mut pct_buf);
                    if let Err(e) = ui.set_text(pct, &pct_buf[..pn]) {
                        eprintln!("browser: pct set err={e:?}");
                    }
                }
                if pm >= PERMILLE_MAX {
                    loaded_now = true;
                }
            }
        }
        if loaded_now {
            if let Err(e) = finish_load(ui, a) {
                eprintln!("browser: finish err={e:?}");
            }
            ui.wake(now());
        }

        // —— 渲染（damage 空集零提交——跳过帧零 RPC）。
        let mut enc = CommandEncoder::new();
        let out = ui.render_text_frame(t_now, scratch, berry_ui::TextScratch { bytes: text_bytes, glyphs: text_records }, &mut enc);
        // 文字引擎在位却退回点阵的段数变了就出声（现役进程里恒为零）。
        if ui.text_tally().fallbacks != text_fb {
            text_fb = ui.text_tally().fallbacks;
            eprintln!("browser: text bitmap fallback n={}", text_fb);
        }
        if out.drew {
            let dmg = out.damage;
            // K>0 xor FULL 立法兜底：count==0 非空集视同整帧。
            let full = force_full || dmg.full || dmg.count == 0;
            force_full = false;
            let pass = if full {
                PassDescriptor::clear(a.t.bg_page.r, a.t.bg_page.g, a.t.bg_page.b)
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
                println!("browser: first frame");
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
        let deadline = ui.next_wakeup().map_or(cap, |t| t.min(cap));
        if let Err(e) = gui.wait(deadline) {
            fail(&format!("wait {}", e.as_str()));
        }
    }
}

/// K 矩形并集包络（增量 pass 的 dirty 域；launcher/settings 同形——
/// engine damage 恒 viewport 裁剪，i32 折 try_from 饱和防御）。
fn damage_envelope(dmg: &damage::DamageSet) -> GfxRect {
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
// —— 纯函数单测（宿主可编译面——RPC/帧循环 berry-libc AArch64 专属不
//    入测；执行面归 QEMU/镜像冒烟，files 批同口径）——

#[cfg(test)]
mod tests {
    use super::*;

    /// 地址查表：页地址逐条认得；前后缀与首尾空格宽容；空的、不认的返 None。
    #[test]
    fn find_page_matches_site_table() {
        for (si, s) in SITES.iter().enumerate() {
            for (pi, p) in s.pages.iter().enumerate() {
                assert_eq!(find_page(p.addr), Some((si, pi)), "{}", String::from_utf8_lossy(p.addr));
            }
        }
        assert_eq!(find_page(b" wiki.berry/h "), Some((1, 1)));
        assert_eq!(find_page(b"http://news.berry/"), Some((0, 0)));
        assert_eq!(find_page(b"https://forum.berry"), Some((5, 0)));
        assert_eq!(find_page(b""), None);
        assert_eq!(find_page(b"   "), None);
        assert_eq!(find_page(b"example.com"), None);
        assert_eq!(find_page(b"news.berry/x"), None);
    }


    /// JSN canonical 编码恰 21B + 逐字节钉板。
    #[test]
    fn jsn_encode_canonical() {
        let mut out = [0u8; JSN_MAX];
        let n = jsn_encode(Some(3), &mut out);
        assert_eq!(n, 21);
        assert_eq!(&out[..n], b"{\"schema\":1,\"last\":3}");
        let n = jsn_encode(None, &mut out);
        assert_eq!(&out[..n], b"{\"schema\":1,\"last\":9}");
    }

    /// JSN 严格解析：合法形往返全等 + 坏形（长度/前缀/尾形/非数字/
    /// 域外站序）全拒。
    #[test]
    fn jsn_parse_roundtrip() {
        for v in [None, Some(0), Some(5)] {
            let mut out = [0u8; JSN_MAX];
            let n = jsn_encode(v, &mut out);
            assert_eq!(jsn_parse(&out[..n]), Some(v));
        }
        assert_eq!(jsn_parse(b""), None);
        assert_eq!(jsn_parse(b"{\"schema\":1,\"last\":}"), None);
        assert_eq!(jsn_parse(b"{\"schema\":2,\"last\":3}"), None);
        assert_eq!(jsn_parse(b"{\"schema\":1,\"last\":3 "), None);
        assert_eq!(jsn_parse(b"{\"schema\":1,\"last\":x}"), None);
        // 域外站序（6..=8 无站点）按坏读自愈（books_load 面拒绝）。
        let mut out = [0u8; JSN_MAX];
        out[..21].copy_from_slice(b"{\"schema\":1,\"last\":7}");
        assert_eq!(jsn_parse(&out[..21]), Some(Some(7)));
    }

    /// books_load 域外值自愈判据（站序 < SITES.len() 才收）。
    #[test]
    fn jsn_domain_guard() {
        let accept = |v: Option<usize>| v.is_none_or(|s| s < SITES.len());
        assert!(!accept(Some(7))); // 域外站序 = 坏读自愈面
        assert!(accept(Some(5)));
        assert!(accept(None));
    }

    /// 站点表自洽：名称/地址/标题/行文全 ASCII 且 ≤ 域帽；链接目标域内。
    #[test]
    fn sites_table_sane() {
        let ascii = |b: &[u8]| b.is_ascii() && !b.is_empty();
        for s in SITES.iter() {
            assert!(ascii(s.name) && s.name.len() <= 10);
            for p in s.pages.iter() {
                assert!(ascii(p.addr) && p.addr.len() <= 13);
                assert!(ascii(p.title) && p.title.len() <= 16);
                for line in p.lines.iter() {
                    match *line {
                        PLine::Para(b) => {
                            assert!(ascii(b) && b.len() <= 32);
                        }
                        PLine::Link { label, site, page } => {
                            assert!(ascii(label) && label.len() <= 24);
                            assert!(label.starts_with(b"> "));
                            assert!(site < SITES.len());
                            assert!(page < 2);
                        }
                    }
                }
            }
        }
    }

    /// 每站恰 2 页、每页恰 2 链接（网格/锚表容量钉板）。
    #[test]
    fn sites_shape() {
        for (si, s) in SITES.iter().enumerate() {
            assert_eq!(s.pages.len(), 2);
            for p in s.pages.iter() {
                assert_eq!(p.lines.len(), LINE_N);
                assert!(p.lines.iter().filter(|l| matches!(l, PLine::Link { .. })).count() == 2);
            }
            // 站名互异 + home 地址互异（书签卡可判性）。
            for (oj, o) in SITES.iter().enumerate() {
                if si != oj {
                    assert_ne!(s.name, o.name);
                    assert_ne!(s.pages[0].addr, o.pages[0].addr);
                }
            }
        }
    }

    /// 进度/上次地址文案装配钉板。
    #[test]
    fn text_assembly() {
        let mut b = [0u8; 16];
        let n = pct_bytes(0, &mut b);
        assert_eq!(&b[..n], b"Loading 0%");
        let n = pct_bytes(507, &mut b);
        assert_eq!(&b[..n], b"Loading 50%");
        let n = pct_bytes(1000, &mut b);
        assert_eq!(&b[..n], b"Loading 100%");
        let mut l = [0u8; 32];
        assert_eq!(last_bytes(None, &mut l), 0);
        let n = last_bytes(Some(0), &mut l);
        assert_eq!(&l[..n], b"Last: news.berry");
        let n = last_bytes(Some(5), &mut l);
        assert_eq!(&l[..n], b"Last: forum.berry");
    }

}
