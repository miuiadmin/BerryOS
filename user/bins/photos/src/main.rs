//! photos —— 波 4 第三件真 GUI 应用（PHOTOS appstub 秒退壳替换；
//! `.agents/plans/2026-11-15-波4预制应用翻新实施设计.md` §2.4，侦察/
//! 对账底册 = worktree 根 `W4-RECON.md`）。
//!
//! **页面树**（pattern 模式件消费——波 4 首批真实消费者之一）：
//!
//! - 网格页：`pattern::top_bar`(Photos) + `pattern::seg`(All/Favorites)
//!   + 三列缩略网格（格 = Card kind 直载，`pattern::LISTITEM_RADIUS`
//!   8vp@3x 圆角单源；缩略图 = Image kind 经 `IconSource` 程序化供件）
//!   + 无相册源诚实标注行。
//! - 看片页（点缩略懒建、Back 退出即整树 remove、再点重建——「首点懒
//!   建、退出 DESTROY、复用」的 v1 单窗近似）：`SwipePager` 翻片（>8 张
//!   时 8 页滑窗惰性换绑——`SWIPE_PAGES_MAX`=8 帽内）+ 顶行
//!   `pattern::icon_button`(Back/Star/Delete) + 页位指示 "n / N"。
//!
//! **铁律执法**：卡片 = Card kind（圆角常量单源 pattern 面，非手写 Rect
//! 拼卡）；分段 = `pattern::seg`；按压 = 引擎 `set_press_map`（`PRESSED_BG`
//! 单源换底——v1 无 alpha 通道，整面遮罩不可达，呈现为缩略图四周暗框；
//! 0.95 缩放档未落，见模块尾「v1 降解」）；文案全 ASCII；帧循环零分配
//! （样张像素板为启动期一次堆置）。
//!
//! **链形态** = settings crate 镜像（W4-RECON §1 先例）：wm 门控
//! （本 app 带 fs 词 → wm 礼物落 extras[2]，经同槽访问器
//! `berry_libc::io::wm_present_h` 取用——settings（无 fs 词）落 [0] 走
//! `wm_cli_h`，两形分野单源 = svcmgr GUI 授权链 5452649af；0 = 无 GUI
//! 礼物 → 一行诊断 + 非零退出）→ WM_GETINFO → present 三部曲
//! → 帧 VMO 三连 → INPUT_POLL 批拉 + `pump_input`（referee +
//! `widget_react` 同拍）→ `render_frame` damage 驱动零空转。RPC 半程族
//! （`rpc_send`/`rpc_recv`/`rpc`）与 `damage_envelope`/`input_arm` 均
//! launcher/settings 同形拷贝。
//!
//! **持久化**：PHOTOS.JSN（FAT 数据盘根，`launcher layout_io` 食谱自实现
//! ——appshell::conf 未落，W4-RECON §四降解）：`{"schema":1,"del":"..",
//! "fav":".."}` 位串形 ≤64B 单簇近原子；三约束纪律继承（缺席回默认 +
//! 坏读自愈回写 + 写失败非致命 eprintln 常驻不死）；`fs_h()==0` 结构性
//! 早退零 RPC（无 fs 词授权面）。诚实边界：无相机卷真源——12 张样张为
//! 应用内确定性程序化图案（渐变 + 几何，零资产增量），Camera 产物联动
//! 挂 v2。
//!
//! **v1 降解**（3b/波 2 未落面的就地替代，全清单见 W4-IMPL-PHOTOS.md）：
//! 看片窗无 `WM_CREATE_F_IMMERSIVE` → 单窗全幅近似（surface 全幅 + 看片
//! 页自绘整幅底，无状态栏避让/沉浸语义）；无 wm back 路由 → Back = 应用
//! 内 icon_button（无系统返回链、无根页优雅退出）；theme 样式族
//! （card_style/oh_press_bg/OH_PRESS_SCALE_MIDDLE_PERMIL=950）未落 →
//! Card kind 自绘面 + 引擎 press_map 等价面（`PRESSED_BG` 换底）；无退出
//! 路径（settings 先例同形——fail = eprintln + 非零退出，崩溃监督归 svcmgr）。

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
    CardProps, ColProps, GridProps, ImageProps, Msg, NodeId, Props, RectProps, RowProps,
    StackAlign, StackProps, TextBuf, TextProps, TextStyle, ViewKind, ViewSpec,
};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::{self, icons, Seg, LISTITEM_RADIUS, TOPBAR_H};
use berry_ui::swipe::SwipePager;
use berry_ui::theme::{Theme, Tokens};
use berry_ui::{damage, frame, metrics, UiError, UiMain, ROLE_IMAGE, ROLE_TEXT};


/// 默认 vsync 周期（60Hz；present GETINFO 无周期域——launcher 同值）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（S1 判词：Idle 相撤定时器 → 10s 周期兜底醒）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// glyph scratch 容量（堆置——paint 对超容 run 截断尾字形；本应用文案
/// 面（标题/分段/状态行/页位）≤40 字形富余）。
const SCRATCH_GLYPHS: usize = 256;

// —— 应用几何（px @3x；pattern 常量族之外的拟定位，单源本块）——
/// 网格/页面水平留白（16vp）。
const SIDE_PAD: u32 = 48;
/// 网格行列缝（8vp——设计稿「行距 8vp」直录）。
const GRID_GAP: u32 = 24;
/// 缩略图按压暗框边带（4vp——press_map 遮罩近似的可见域）。
const PRESS_INSET: u32 = 12;
/// 网格列数（设计稿「三列」）。
const GRID_COLS: u32 = 3;
/// 页面纵向缝（8vp）。
const PAGE_GAP: u32 = 24;
/// 看片页顶行水平留白（大视口 16vp / 小视口 8vp）。
fn bar_pad(vp_w: u32) -> u32 {
    if vp_w >= 1000 { SIDE_PAD } else { SIDE_PAD / 2 }
}

// —— 事件 ID 面（props on_tap 携载——take_events 消费锚）——
const EV_VBACK: u32 = 1;
const EV_VSTAR: u32 = 2;
const EV_VDEL: u32 = 3;

/// 看片页收藏与删除两个圆钮的图标号：界面库约定域的星与垃圾桶（圆钮按图标号从
/// 系统符号包取符号画在圆心——同文件里返回圆钮用的 `pattern::icons::BACK` 同一路）。
const ICON_STAR: u32 = pattern::icons::STAR as u32;
const ICON_TRASH: u32 = pattern::icons::TRASH as u32;

// —— 样张面（程序化确定性生成，零资产增量）——
/// 样张数（设计稿「确定性生成 12 张」）。
const PHOTO_N: usize = 12;
/// 样张内在分辨率（正方 240×240 ARGB；缩略/全幅经 SmoothArgb 双线性
/// 缩放——供件 `smooth_scale` 置位）。
const PHOTO_SZ: u32 = 240;
/// 单张像素数。
const PHOTO_PX: usize = PHOTO_SZ as usize * PHOTO_SZ as usize;
/// 样张资源 id 基（ImageProps res 域；避开 pattern::icons 0x01xx 约定域）。
const PHOTO_ID_BASE: u16 = 0x2100;

/// 样张 id → 序号（域外 None）。
fn photo_idx(id: u16) -> Option<usize> {
    (id >= PHOTO_ID_BASE && id < PHOTO_ID_BASE + PHOTO_N as u16)
        .then(|| (id - PHOTO_ID_BASE) as usize)
}

/// 样张供件（berry-ui `IconSource` 真供件——launcher `LauncherIcons`
/// 先例）：像素板启动期一次生成、终身只读。
struct PhotoSource {
    slab: &'static [u32],
}

impl metrics::IconSource for PhotoSource {
    fn dims(&self, id: u16) -> Option<(u32, u32)> {
        photo_idx(id).map(|_| (PHOTO_SZ, PHOTO_SZ))
    }

    fn pixels(&self, id: u16) -> Option<&[u32]> {
        let i = photo_idx(id)?;
        Some(&self.slab[i * PHOTO_PX..(i + 1) * PHOTO_PX])
    }

    /// 样张 = 大面全不透明图——请求 SmoothArgb 双线性缩放（壁纸同律；
    /// 图标类最近邻硬边默认档不适用于照片观感）。
    fn smooth_scale(&self, id: u16) -> bool {
        photo_idx(id).is_some()
    }
}

/// 全部样张像素板（一次性堆置：12 × 240×240 × 4B ≈ 2.7 MiB 常驻）。
fn gen_slab() -> &'static [u32] {
    let mut v = vec![0u32; PHOTO_N * PHOTO_PX];
    for i in 0..PHOTO_N {
        gen_photo(i, &mut v[i * PHOTO_PX..(i + 1) * PHOTO_PX]);
    }
    Box::leak(v.into_boxed_slice())
}

/// RGB 三元组。
type Rgb = [u8; 3];

/// 双色整数插值（`t` 0..=256——Q8 定点，无浮点）。
fn lerp3(a: Rgb, b: Rgb, t: i32) -> Rgb {
    [
        (a[0] as i32 + (b[0] as i32 - a[0] as i32) * t / 256) as u8,
        (a[1] as i32 + (b[1] as i32 - a[1] as i32) * t / 256) as u8,
        (a[2] as i32 + (b[2] as i32 - a[2] as i32) * t / 256) as u8,
    ]
}

/// ARGB 打包（0xAARRGGBB——launcher wallpaper 同字节序）。
fn pack(px: Rgb) -> u32 {
    0xFF00_0000 | ((px[0] as u32) << 16) | ((px[1] as u32) << 8) | px[2] as u32
}

/// 三套色板（i%3）：（顶色，底色，几何强调色）——深底亮面系。
fn palette(i: usize) -> (Rgb, Rgb, Rgb) {
    match i {
        0 => ([0x0A, 0x2A, 0x5E], [0x37, 0x7D, 0xF0], [0xFF, 0xD5, 0x4F]), // 海空/金
        1 => ([0x3A, 0x0D, 0x2E], [0xE8, 0x5A, 0x4F], [0xFF, 0xE0, 0x8A]), // 熔岩/暖沙
        _ => ([0x07, 0x2B, 0x24], [0x2F, 0xB5, 0x6B], [0xC8, 0xF4, 0xE3]), // 林野/雾白
    }
}

/// 单张确定性生成（渐变 + 几何；纯整数算术，i 唯一决定全像素——
/// 3 色板 × 4 母题 = 12 组合恰各不相同）。
fn gen_photo(i: usize, out: &mut [u32]) {
    let (top, bot, acc) = palette(i % 3);
    let motif = i % 4;
    let sz = PHOTO_SZ as i32;
    let c = (sz - 1) / 2;
    for y in 0..sz {
        for x in 0..sz {
            // 对角渐变底（t = (x+y)/(2·SZ-2) 归一到 0..=256）。
            let t = (x + y) * 256 / (2 * sz - 2);
            let mut px = lerp3(top, bot, t);
            match motif {
                // 同心环：距心平方除环宽²的奇偶带。
                0 => {
                    let (dx, dy) = (x - c, y - c);
                    if (dx * dx + dy * dy) / 900 % 2 == 1 {
                        px = acc;
                    }
                }
                // 斜纹条带：x+y 每 30px 翻转。
                1 => {
                    if (x + y) / 30 % 2 == 1 {
                        px = acc;
                    }
                }
                // 棋盘格：60px 方格奇偶。
                2 => {
                    if (x / 60 + y / 60) % 2 == 1 {
                        px = acc;
                    }
                }
                // 落日：强调色圆盘 + 下四分之一暗化地平带。
                _ => {
                    let (dx, dy) = (x - c, y - c);
                    if dx * dx + dy * dy <= 80 * 80 {
                        px = acc;
                    } else if y > sz * 3 / 4 {
                        px = lerp3(px, [0, 0, 0], 96);
                    }
                }
            }
            out[(y * sz + x) as usize] = pack(px);
        }
    }
}

// —— PHOTOS.JSN 持久化（launcher layout_io 食谱：三约束 + 单簇近原子 +
//    严格串行单 RPC 会话 + close 即 commit）——

/// 卷根持久化文件（8.3 大写——fsmgr 单 FAT 卷根；CWD 默认根）。
const JSN_PATH: &[u8] = b"PHOTOS.JSN\0";

/// JSN 读写帽（合法形恰 56B；>64 长读即坏）。
const JSN_MAX: usize = 64;

/// 相册持久态（位掩码：bit i = 样张 i 的删除/收藏位）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Album {
    del: u16,
    fav: u16,
}

impl Album {
    fn is_del(&self, i: usize) -> bool {
        self.del & (1 << i) != 0
    }
    fn is_fav(&self, i: usize) -> bool {
        self.fav & (1 << i) != 0
    }
}

/// 过滤后样张序（del 剔除；Favorites 档只留收藏）——(数组, 有效长)。
fn filtered_list(album: &Album, fav_only: bool) -> ([usize; PHOTO_N], usize) {
    let mut out = [0usize; PHOTO_N];
    let mut n = 0usize;
    for i in 0..PHOTO_N {
        if album.is_del(i) || (fav_only && !album.is_fav(i)) {
            continue;
        }
        out[n] = i;
        n += 1;
    }
    (out, n)
}

/// 尾接辅助（闭包捕获双 &mut 的借用冲突规避——普通 fn）。
fn put(out: &mut [u8], k: &mut usize, s: &[u8]) {
    out[*k..*k + s.len()].copy_from_slice(s);
    *k += s.len();
}

/// canonical 编码：`{"schema":1,"del":"..12..","fav":"..12.."}`（恰 56B）。
fn jsn_encode(a: &Album, out: &mut [u8; JSN_MAX]) -> usize {
    let mut k = 0usize;
    put(out, &mut k, b"{\"schema\":1,\"del\":\"");
    for i in 0..PHOTO_N {
        out[k] = if a.is_del(i) { b'1' } else { b'0' };
        k += 1;
    }
    put(out, &mut k, b"\",\"fav\":\"");
    for i in 0..PHOTO_N {
        out[k] = if a.is_fav(i) { b'1' } else { b'0' };
        k += 1;
    }
    put(out, &mut k, b"\"}");
    k
}

/// 严格解析（前缀/位串/尾形任一不符 = None——调用方自愈重写）。
fn jsn_parse(b: &[u8]) -> Option<Album> {
    const HEAD: &[u8] = b"{\"schema\":1,\"del\":\"";
    const MID: &[u8] = b"\",\"fav\":\"";
    if b.len() != 2 * PHOTO_N + HEAD.len() + MID.len() + 2 {
        return None;
    }
    if &b[..HEAD.len()] != HEAD || &b[HEAD.len() + PHOTO_N..HEAD.len() + PHOTO_N + MID.len()] != MID {
        return None;
    }
    if &b[b.len() - 2..] != b"\"}" {
        return None;
    }
    let mut del = 0u16;
    let mut fav = 0u16;
    for i in 0..PHOTO_N {
        let d = b[HEAD.len() + i];
        let f = b[HEAD.len() + PHOTO_N + MID.len() + i];
        if (d != b'0' && d != b'1') || (f != b'0' && f != b'1') {
            return None;
        }
        if d == b'1' {
            del |= 1 << i;
        }
        if f == b'1' {
            fav |= 1 << i;
        }
    }
    Some(Album { del, fav })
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
fn album_save(a: &Album) {
    if !Storage::available() {
        return; // 无 fs 词授权：结构性零 RPC（内存态照用）
    }
    let mut out = [0u8; JSN_MAX];
    let n = jsn_encode(a, &mut out);
    if let Err(e) = jsn_put(&out[..n]) {
        eprintln!("photos: jsn write {e:?}");
    }
}

/// 启动期读入（缺席/坏读自愈：回默认 + 重写；缺席常态零打印）。
fn album_load() -> Album {
    let d = Album { del: 0, fav: 0 };
    if !Storage::available() {
        return d;
    }
    match jsn_read() {
        JsnRead::Absent => {
            album_save(&d);
            d
        }
        JsnRead::Bytes(b, n) => match jsn_parse(&b[..n]) {
            Some(a) => a,
            None => {
                eprintln!("photos: jsn bad -- default");
                album_save(&d);
                d
            }
        },
        JsnRead::Bad(why) => {
            eprintln!("photos: jsn {why} -- default");
            album_save(&d);
            d
        }
    }
}

// —— RPC 半程族（launcher/settings 同形拷贝）——

/// 诊断 + 非零退出收口（app 常驻不被 reap；崩溃监督归 svcmgr
/// app_supervise 域，本进程不自救）。
fn fail(what: &str) -> ! {
    eprintln!("photos: {what}");
    // 非零退出（不 park）：svcmgr 收到非零码才打 `eco: app <ID> exit code`——失败在
    // 生产串口上可见，槽位随 reap 释放，已建的窗随 DETACH 对账销掉（契约 C4/C7）。
    exit(EXIT_FAIL)
}

/// 单节点 spec 构造（key=0——调和键路径挂账 v1.5）。
fn vspec(kind: ViewKind, props: Props) -> ViewSpec {
    ViewSpec { kind, key: 0, props }
}

/// Text 叶 spec（超 TEXT_INLINE=64B loud Err——本应用文案 ≤32B 域内）。
fn text_spec(text: &[u8], fg: Color, scale: FontSize) -> Result<ViewSpec, UiError> {
    Ok(vspec(
        ViewKind::Text,
        Props::Text(TextProps {
            style: TextStyle { fg, bg: None, scale, px_size: 0 },
            text: TextBuf::new(text)?,
        }),
    ))
}

/// 整幅页叠放（Stack + 全幅底 Rect + 内容 Col）——网格页/看片页共用：
/// 底 Rect 保证页域内任意 damage 恒有重绘覆盖源（透明容器 below 内容
/// 的残像素风险封堵）。返回内容锚。
fn page_stack(
    ui: &mut UiMain,
    parent: NodeId,
    bg: Color,
    w: u32,
    h: u32,
) -> Result<NodeId, UiError> {
    let st = ui.add(parent, vspec(ViewKind::Stack, Props::Stack(StackProps { align: StackAlign::Start })))?;
    ui.add(st, vspec(ViewKind::Rect, Props::Rect(RectProps { bg, w: None, h: None, radius: 0 })))?;
    ui.add(
        st,
        vspec(ViewKind::Col, Props::Col(ColProps {
            gap: PAGE_GAP,
            w: Some(w),
            h: Some(h),
            cross: CrossAlign::Stretch,
        })),
    )
}

/// 网格格锚（点击路由 + 按压复位面）。
#[derive(Debug, Clone, Copy)]
struct CellAnchors {
    /// 缩略 Image（命中首锚——内在型叶满盖图域）。
    img: NodeId,
    /// 图域外边带命中的内容 Col（次锚）。
    col: NodeId,
    /// 按压暗框视觉（press_map visual + DragEnd 复位锚——底层面 Rect）。
    mask: NodeId,
    /// 样张序（0..PHOTO_N）。
    photo: usize,
}

/// 看片页运行态（懒建/退出整树 remove 的复用形）。
struct Viewer {
    /// 看片页叠放根（remove 即整页退役）。
    root: NodeId,
    /// 翻片控制器（页数 = min(过滤后长, 8)）。
    pager: SwipePager,
    /// 页数快照（`SwipePager` 无公开计数面——建时侧录）。
    pages: u8,
    /// 滑窗基（过滤列表内窗首序；过滤长 ≤8 时恒 0）。
    base: usize,
    /// 开窗时过滤列表长度。
    count: usize,
    /// 全幅图边长（换绑重挂同尺寸）。
    big: u32,
    /// 各页现行 Image 子锚（换绑 = remove + add）。
    imgs: [Option<NodeId>; 8],
    /// 页位指示 Text（"n / N"）。
    idx_text: NodeId,
    /// 收藏态 Text（"Starred"/空）。
    star_text: NodeId,
}

/// 应用运行态（建树一次落定；网格/看片子树按需重建）。
struct App {
    t: Tokens,
    album: Album,
    /// Seg 过滤档（false = All / true = Favorites）。
    fav_only: bool,
    /// 根叠放（子 = [网格页, 看片页?]——后子盖上）。
    layers: NodeId,
    /// 网格页内容锚（状态行与网格居中宿主行的父）。
    page: NodeId,
    /// 网格页水平留白（bar_pad：大视口 SIDE_PAD、小视口其半）。
    page_pad: u32,
    /// 分段器（build_page 落位）。
    seg: Option<Seg>,
    /// 诚实标注行 Text。
    status: NodeId,
    /// 网格的居中宿主行（过滤/删除后连网格整树重建）。
    grid: Option<NodeId>,
    /// 网格格锚（重建时整组换）。
    cells: [Option<CellAnchors>; PHOTO_N],
    viewer: Option<Viewer>,
}

impl App {
    /// 当前过滤列表。
    fn list(&self) -> ([usize; PHOTO_N], usize) {
        filtered_list(&self.album, self.fav_only)
    }

    /// 看片页现行样张序（滑窗 + 当前页）。
    fn cur_photo(&self) -> Option<usize> {
        let v = self.viewer.as_ref()?;
        let i = v.base + v.pager.page() as usize;
        self.list().0.get(i).copied()
    }
}

/// 诚实标注行文案（ASCII；样张 = 程序化图案、无相册真源）。
fn status_bytes(fav_only: bool, n: usize, out: &mut [u8]) -> usize {
    let mut k = 0usize;
    if n == 0 {
        put(out, &mut k, if fav_only { b"No favorites yet" } else { b"No photos left" });
        return k;
    }
    if n >= 10 {
        out[k] = b'0' + (n / 10) as u8;
        k += 1;
    }
    out[k] = b'0' + (n % 10) as u8;
    k += 1;
    put(
        out,
        &mut k,
        if fav_only { b" favorites - sample art" } else { b" photos - sample art" },
    );
    k
}

/// 两位十进制尾接（<100 域——本应用计数面恒 1 位或 2 位）。
fn push_num(out: &mut [u8], k: &mut usize, v: usize) {
    if v >= 10 {
        out[*k] = b'0' + (v / 10) as u8;
        *k += 1;
    }
    out[*k] = b'0' + (v % 10) as u8;
    *k += 1;
}

/// "n / N" 页位文案（≤8B）。
fn idx_bytes(cur: usize, total: usize, out: &mut [u8]) -> usize {
    let mut k = 0usize;
    push_num(out, &mut k, cur + 1);
    put(out, &mut k, b" / ");
    push_num(out, &mut k, total);
    k
}

/// 建网格页静态骨架（TopBar + Seg + 状态行；网格本体见 `rebuild_grid`）。
fn build_page(ui: &mut UiMain, app: &mut App) -> Result<(), UiError> {
    let t = app.t;
    let (vp_w, vp_h) = ui.viewport();
    let content = page_stack(ui, app.layers, t.bg_page, vp_w, vp_h)?;

    // 顶栏（pattern 配方消费——56vp 高、标题起始 16vp、零动作位）。
    pattern::top_bar(ui, content, &t, b"Photos", &[])?;

    // 分段过滤（pattern 配方——32vp 高 Grid 等分 + active 高亮；点击
    // 路由见 run 帧循环：Click 走 Seg::hit 锚 + Release 坐标域兜底）。
    let seg = pattern::seg(ui, content, &t, &[b"All", b"Favorites"], 0)?;

    // 水平留白（大视口 16vp、小视口 8vp——bar_pad 同律）：状态行放在「左 spacer
    // + Text」的行里、网格在 rebuild_grid 里居中（两侧 spacer）。内容 Col 是
    // 十字轴 Stretch，直接挂上去的 Text 与定宽 Grid 都从内容带左缘 x=0 起排
    // ——文字贴左缘、网格右侧空出一整条。纵向不另加留白（纵向布局照旧）。
    let pad = bar_pad(vp_w);
    let status_row = ui.add(
        content,
        vspec(
            ViewKind::Row,
            Props::Row(RowProps { gap: 0, w: Some(vp_w), h: None, cross: CrossAlign::Start }),
        ),
    )?;
    pattern::spacer(ui, status_row, pad, 1)?;

    // 诚实标注行（无相机卷真源——样张为程序化图案）。
    let status = ui.add(status_row, text_spec(b"12 photos - sample art", t.font_secondary, FontSize::S16x32)?)?;
    let _ = ui.set_a11y(status, ROLE_TEXT, b"status");

    app.page = content;
    app.page_pad = pad;
    app.seg = Some(seg);
    app.status = status;
    Ok(())
}

/// (重)建缩略网格：整树 remove 旧格 + 新 Grid + Card 格 + press_map 整表
/// 重登记 + 状态行换字。cell 尺寸 = 宽向 (vp_w − 2·留白 − 2·缝)/3 与纵向
/// 可用高取小（小视口防溢出——v1 无滚动面，网格恒一屏纳）；网格在本体区里
/// 水平居中（两侧等宽 spacer 承载——Grid 自带 cell×cols 的定宽）。
fn rebuild_grid(ui: &mut UiMain, app: &mut App) -> Result<(), UiError> {
    let t = app.t;
    let (vp_w, vp_h) = ui.viewport();
    // 旧格整树退役（press_map 旧锚随新表整替——死锚查询恒 miss 无害）。
    if let Some(g) = app.grid.take() {
        ui.remove(g)?;
    }
    app.cells = [None; PHOTO_N];

    let (list, n) = app.list();
    let mut sbuf = [0u8; 48];
    let sn = status_bytes(app.fav_only, n, &mut sbuf);
    ui.set_text(app.status, &sbuf[..sn])?;
    if n == 0 {
        return Ok(()); // 空网格：仅状态行（网格节点不建）
    }

    // 纵向可用高 = 视口 − 顶栏 − 分段 − 状态行(~32) − 三缝 − 上下留白（纵向预算
    // 照旧式；横向留白另算）。
    let pad = app.page_pad;
    let rows = ((n as u32 + GRID_COLS - 1) / GRID_COLS).max(1);
    let avail_h = vp_h.saturating_sub(TOPBAR_H + 96 + 32 + 3 * PAGE_GAP + 2 * SIDE_PAD);
    let cell = (vp_w.saturating_sub(2 * pad + (GRID_COLS - 1) * GRID_GAP) / GRID_COLS)
        .min(avail_h.saturating_sub((rows - 1) * GRID_GAP) / rows)
        .max(24); // 下限 8vp：极小调试视口退化微缩格而非负值
    let grid_w = GRID_COLS * cell + (GRID_COLS - 1) * GRID_GAP;

    // 居中宿主行（整行宽 = 视口）：左 spacer（留白 + 余量之半）| 网格 | 右 spacer。
    let body_w = vp_w.saturating_sub(2 * pad);
    let side = pad + body_w.saturating_sub(grid_w) / 2;
    let host = ui.add(
        app.page,
        vspec(
            ViewKind::Row,
            Props::Row(RowProps { gap: 0, w: Some(vp_w), h: None, cross: CrossAlign::Start }),
        ),
    )?;
    app.grid = Some(host);
    pattern::spacer(ui, host, side, 1)?;

    // 网格容器（行主序等分格；cross=Start——格自带 cell×cell 内在尺寸）。
    let grid = ui.add(
        host,
        vspec(ViewKind::Grid, Props::Grid(GridProps {
            cols: GRID_COLS as u8,
            rows: rows as u8,
            gap: GRID_GAP,
            cross: CrossAlign::Start,
            w: Some(grid_w),
            h: None,
        })),
    )?;

    let inset = PRESS_INSET.min(cell / 4); // 按压暗框边带（小格自适应收窄）
    let imm = cell - 2 * inset; // 缩略图边长（四周留边带）
    for slot in 0..n {
        let photo = list[slot];
        // 格 = Card kind 直载（pattern::card 配方是 48vp 行卡——不适配方
        // 形缩略格；圆角/面底视觉仍 Card kind 自绘单源，圆角常量取
        // pattern::LISTITEM_RADIUS——与 list_item 同源同值）。
        let card = ui.add(
            grid,
            vspec(ViewKind::Card, Props::Card(CardProps { elevation: 0, corner_radius: LISTITEM_RADIUS })),
        )?;
        let st = ui.add(card, vspec(ViewKind::Stack, Props::Stack(StackProps { align: StackAlign::Start })))?;
        // 按压暗框层（底层面 Rect；常态 = 组件面白——与 Card 卡面同色
        // 无缝；Press 经引擎 press_react 换 PRESSED_BG 呈边带暗框——
        // theme 单源，应用零 press 字面量）。
        let mask = ui.add(st, vspec(ViewKind::Rect, Props::Rect(RectProps { bg: t.bg_comp, w: None, h: None, radius: 0 })))?;
        // 内容层（定尺寸撑 Stack；cross=Center 居中缩略图）。
        let col = ui.add(
            st,
            vspec(ViewKind::Col, Props::Col(ColProps {
                gap: 0,
                w: Some(cell),
                h: Some(cell),
                cross: CrossAlign::Center,
            })),
        )?;
        pattern::spacer(ui, col, 1, inset)?;
        let img = ui.add(
            col,
            vspec(ViewKind::Image, Props::Image(ImageProps {
                res: PHOTO_ID_BASE + photo as u16,
                w: Some(imm),
                h: Some(imm),
            })),
        )?;
        pattern::spacer(ui, col, 1, inset)?;
        let _ = ui.set_a11y(img, ROLE_IMAGE, b"photo");
        app.cells[slot] = Some(CellAnchors { img, col, mask, photo });
    }
    pattern::spacer(ui, host, side, 1)?;
    press_rebind(ui, &app)?;
    Ok(())
}

/// press_map 整表登记/重登记（trigger = 格 Image + 内容 Col 双锚 →
/// visual = 按压暗框 Rect；帽 PRESS_MAP_MAX=28 ≥ 2×12；visual 全 Rect
/// 过白名单。重登记面 = 网格重建 + DragEnd 暗框复位（active/saved 归零））。
fn press_rebind(ui: &mut UiMain, app: &App) -> Result<(), UiError> {
    let mut press = [(app.status, app.status); 2 * PHOTO_N]; // 值即覆写
    let mut pn = 0usize;
    for c in app.cells.iter().flatten() {
        press[pn] = (c.img, c.mask);
        pn += 1;
        press[pn] = (c.col, c.mask);
        pn += 1;
    }
    ui.set_press_map(&press[..pn])
}

/// (重)建看片页：整幅页叠放 + 顶行 icon_button(Back/Star/Delete) +
/// SwipePager 翻片 + 页位/收藏态文案。`target` = 过滤列表内目标序。
fn open_viewer(ui: &mut UiMain, app: &mut App, target: usize) -> Result<(), UiError> {
    let t = app.t;
    let (vp_w, vp_h) = ui.viewport();
    let (list, n) = app.list();
    if n == 0 || target >= n {
        return Ok(());
    }
    // 旧页退役（复用形：退出即整树 remove，再点重建）。
    if let Some(v) = app.viewer.take() {
        ui.remove(v.root)?;
    }

    let root = ui.add(app.layers, vspec(ViewKind::Stack, Props::Stack(StackProps { align: StackAlign::Start })))?;
    let content = page_stack(ui, root, t.bg_page, vp_w, vp_h)?;

    // —— 顶行：Back … 页位 … 收藏态 … Star Delete（gap=0——间距由
    //    spacer 承载，防定宽列在小视口溢出）——
    let pad = bar_pad(vp_w);
    let star_col_w = if vp_w >= 1200 { 192 } else { 0 }; // 小视口退化：藏收藏态列
    let idx_col_w = 168; // "12 / 12" 7 字 × S24x48 字格上界
    let row = ui.add(
        content,
        vspec(ViewKind::Row, Props::Row(RowProps {
            gap: 0,
            w: Some(vp_w),
            h: Some(TOPBAR_H),
            cross: CrossAlign::Center,
        })),
    )?;
    pattern::spacer(ui, row, pad, 1)?;
    let back = pattern::icon_button(ui, row, icons::BACK as u32, EV_VBACK)?;
    let _ = ui.set_a11y(back.node, ROLE_TEXT, b"viewer back");
    let fixed = 2 * pad + 3 * 168 + idx_col_w + star_col_w + 2 * (SIDE_PAD / 2);
    let flex = vp_w.saturating_sub(fixed) / 2;
    pattern::spacer(ui, row, flex, 1)?;
    let ic = ui.add(
        row,
        vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: Some(idx_col_w), h: None, cross: CrossAlign::Start })),
    )?;
    let idx_text = ui.add(ic, text_spec(b"1 / 1", t.font_primary, FontSize::S24x48)?)?;
    pattern::spacer(ui, row, flex, 1)?;
    let sc = ui.add(
        row,
        vspec(ViewKind::Col, Props::Col(ColProps { gap: 0, w: Some(star_col_w), h: None, cross: CrossAlign::Start })),
    )?;
    let star_text = ui.add(sc, text_spec(b"", t.brand, FontSize::S16x32)?)?;
    pattern::spacer(ui, row, SIDE_PAD / 2, 1)?;
    let star = pattern::icon_button(ui, row, ICON_STAR, EV_VSTAR)?;
    let _ = ui.set_a11y(star.node, ROLE_TEXT, b"star");
    pattern::spacer(ui, row, SIDE_PAD / 2, 1)?;
    let del = pattern::icon_button(ui, row, ICON_TRASH, EV_VDEL)?;
    let _ = ui.set_a11y(del.node, ROLE_TEXT, b"delete");

    // —— 翻片区（SwipePager：track + 圆点行由 attach 落位）——
    let area = ui.add(
        content,
        vspec(ViewKind::Col, Props::Col(ColProps { gap: 24, w: Some(vp_w), h: None, cross: CrossAlign::Center })),
    )?;
    let pages = n.min(8) as u8;
    let base = if n > 8 { target.min(n - 8) } else { 0 };
    let mut pager = SwipePager::new(pages);
    pager.attach(ui, area)?;
    let big = (vp_w.saturating_sub(2 * SIDE_PAD))
        .min(vp_h.saturating_sub(TOPBAR_H + 16 + PAGE_GAP + 2 * SIDE_PAD));
    let mut imgs = [None; 8];
    for p in 0..pages as usize {
        let page_node = pager.page_node(p as u8).expect("page in range");
        imgs[p] = Some(ui.add(
            page_node,
            vspec(ViewKind::Image, Props::Image(ImageProps {
                res: PHOTO_ID_BASE + list[base + p] as u16,
                w: Some(big),
                h: Some(big),
            })),
        )?);
        let _ = ui.set_a11y(imgs[p].unwrap(), ROLE_IMAGE, b"photo full");
    }
    pager.snap_to(ui, (target - base) as u8);

    app.viewer = Some(Viewer { root, pager, pages, base, count: n, big, imgs, idx_text, star_text });
    viewer_refresh(ui, app)
}

/// 看片页可变文案刷新（页位 + 收藏态；翻片/换绑/收藏切换后同拍调用）。
fn viewer_refresh(ui: &mut UiMain, app: &mut App) -> Result<(), UiError> {
    let Some(v) = app.viewer.as_ref() else { return Ok(()) };
    let cur = (v.base + v.pager.page() as usize).min(v.count.saturating_sub(1));
    let mut ibuf = [0u8; 8];
    let il = idx_bytes(cur, v.count, &mut ibuf);
    ui.set_text(v.idx_text, &ibuf[..il])?;
    let starred = app.list().0.get(cur).is_some_and(|&p| app.album.is_fav(p));
    ui.set_text(v.star_text, if starred { b"Starred" } else { b"" })?;
    Ok(())
}

/// 滑窗换绑（>8 张时越界侧移一页：8 页 Image 整组 remove+add——
/// `SWIPE_PAGES_MAX`=8 帽的惰性窗口；换页后照片视觉连续（同片重挂））。
fn viewer_shift(ui: &mut UiMain, app: &mut App) -> Result<bool, UiError> {
    let (list, _) = app.list();
    let Some(v) = app.viewer.as_mut() else { return Ok(false) };
    if v.count <= 8 {
        return Ok(false); // 全量在窗：无滑窗面
    }
    let p = v.pager.page() as usize;
    let np = v.pages as usize;
    let (shift, snap) = if p + 1 == np && v.base + np < v.count {
        (1i32, v.pages - 2) // 末页前推：窗右移一，回钉倒数第二页
    } else if p == 0 && v.base > 0 {
        (-1i32, 1) // 首页回溯：窗左移一，钉第二页
    } else {
        return Ok(false);
    };
    v.base = (v.base as i32 + shift) as usize;
    for q in 0..np {
        if let Some(old) = v.imgs[q].take() {
            ui.remove(old)?;
        }
        let page_node = v.pager.page_node(q as u8).expect("page in range");
        v.imgs[q] = Some(ui.add(
            page_node,
            vspec(ViewKind::Image, Props::Image(ImageProps {
                res: PHOTO_ID_BASE + list[v.base + q] as u16,
                w: Some(v.big),
                h: Some(v.big),
            })),
        )?);
    }
    v.pager.snap_to(ui, snap);
    Ok(true)
}

/// 看片页整树退役（Back/Delete 路径）。
fn close_viewer(ui: &mut UiMain, app: &mut App) {
    if let Some(v) = app.viewer.take() {
        if let Err(e) = ui.remove(v.root) {
            eprintln!("photos: viewer remove err={e:?}");
        }
    }
}

/// Seg 过滤切换（set_active 换档 + 网格整树重建 + press_map 重登记）。
fn switch_filter(ui: &mut UiMain, app: &mut App, fav_only: bool) {
    if app.fav_only == fav_only {
        return;
    }
    app.fav_only = fav_only;
    let want = if fav_only { 1 } else { 0 };
    if let Some(seg) = app.seg.as_mut() {
        seg.set_active(ui, want);
    }
    if let Err(e) = rebuild_grid(ui, app) {
        eprintln!("photos: grid rebuild err={e:?}");
    }
    ui.wake(now());
}

app_entry!("bin/photos", app);

/// 入口：`app_entry!` 已埋 crt0 锚点、锁跳板并校验 `argv[0]`；开窗到帧缓冲的 GUI 运行时
/// 由 `berry_sdk::gui::session` 收编（十维 S2），本函数只剩页面装配。
fn app(_ctx: &berry_sdk::AppContext) -> std::process::ExitCode {
    // 页面是深底（Theme::Dark）：按页底色亮度报浅墨（位域映射单源在 session::bar_ink_bits）。
    let ink = session::bar_ink_bits(pattern::ink_style_for(Tokens::pick(Theme::Dark).bg_page));
    let mut gui = match Gui::open_edge_to_edge(ink) {
        Ok(g) => g,
        Err(e) => fail(e.as_str()),
    };
    eprintln!(
        "photos: wm v={} {}x{} input={}",
        gui.wm_version(),
        gui.disp().0,
        gui.disp().1,
        gui.input_alive() as u8
    );
    {
        let (ex, ey, ew, eh) = gui.eff();
        eprintln!("photos: window wid={} eff={}x{}+{}+{}", gui.wid(), ew, eh, ex, ey);
    }

    // —— UI arena 堆置（settings 先例：UiMain 构造中间体 LTO 后仍部分
    //    落栈 ~29KB；Box::leak = 常驻面 leak 即分配）。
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
            eprintln!("photos: vector font ok bytes={}", bytes.len());
        } else {
            eprintln!("photos: vector font bad");
        }
    }
    // 系统符号包在位（拉起方和字库装在同一枚只读 VMO 里映进本进程）就装上——看片页的返回、收藏、删除三个圆钮与图标节点的约定图标号由它画出符号。
    if let Some(pack) = symbol_pack() {
        let _ = ui.set_symbol_pack(pack);
    }
    // 手指闲散按显示档位取（视口是内容带，不拿它判档）：大档 24 像素、紧凑档 8 像素。
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(big));
    // 圆角系数属于全局界面样式，取窗口管理器下发的那一份（主题圆角的唯一出口）。
    ui.set_radius_scale(gui.style().radius_permille);

    // —— 样张供件（启动期一次生成 ≈2.7 MiB 像素板；IconSource 真供件）。
    static PHOTO_SRC: std::sync::OnceLock<PhotoSource> = std::sync::OnceLock::new();
    let src: &'static PhotoSource = PHOTO_SRC.get_or_init(|| PhotoSource { slab: gen_slab() });
    ui.set_icon_source(src);

    // —— 相册态（PHOTOS.JSN 三约束读入）+ 建树（页面骨架占位锚经
    //    build_page 一次落位——NodeId 无外部可造哨兵，两字段先挂根
    //    下的隐形 1×1 spacer 占位，随即被 build_page 覆写）。
    let t = Tokens::pick(Theme::Dark); // 画廊暗档（theme.rs 双档单源）
    let root = ui.root();
    let layers = pattern::stack(ui, root).expect("root stack");
    let ph = pattern::spacer(ui, layers, 1, 1).expect("status placeholder");
    let mut app = App {
        t,
        album: album_load(),
        fav_only: false,
        layers,
        page: layers,
        page_pad: SIDE_PAD,
        seg: None,
        status: ph,
        grid: None,
        cells: [None; PHOTO_N],
        viewer: None,
    };
    if let Err(e) = build_page(ui, &mut app) {
        fail(&format!("page build err={e:?}"));
    }
    let _ = ui.remove(ph); // 建树占位锚退役（NodeId 无外部可造哨兵的折衷）
    if let Err(e) = rebuild_grid(ui, &mut app) {
        fail(&format!("grid build err={e:?}"));
    }

    run(&mut gui, ui, app)
}

/// 帧循环 + 输入 + 事件消费（settings `run` 镜像；增量 = MsgBuf 消费
/// （SwipePager 翻片 + Seg 过滤 + 缩略格点击）与 take_events 消费
/// （看片页三 icon_button）+ pager.tick 吸附推进）。
fn run(gui: &mut Gui, ui: &'static mut UiMain, mut app: App) -> ! {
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
            // 系统返回键（2026-12-05 返回层级）：在看片页就退回网格——与屏上的返回钮同一条路（`close_viewer`），
            // 告诉窗口管理器这一次返回消费了、窗不动；在网格页才整件退出：销自己的窗、以 0 退出。
            Poll::Back => {
                if app.viewer.is_some() {
                    gui.back_handled();
                    close_viewer(ui, &mut app);
                    ui.wake(now());
                } else {
                    eprintln!("photos: back, closing");
                    gui.destroy();
                    exit(EXIT_WINDOW_GONE);
                }
            }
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
                force_full = true;
                let _ = ui.drain_damage();
                ui.wake(now());
            }
            Poll::Gone => {
                eprintln!("photos: window gone (destroyed by system), exiting");
                exit(EXIT_WINDOW_GONE);
            }
            // 有效矩形在运行期变了（系统层窗增减）：视口与渲染原点建窗后冻结，照旧提交
            // 就是错位的帧——打诊断行、销窗、以失败码退出（svcmgr 转 exit 行与尾部，失败看得见）。
            // 界面样式变更（窗口管理器广播）。圆角系数只影响落笔，当场跟。显示密度牵动版式——本应用的版式是
            // 手算坐标，就地重排不了：密度本应用的几何不读（按显示尺寸写死的像素），不跟。主题档与字号比例本应用还不认（建树时取的是自己的色板与四档
            // 字号），不设——界面 SDK 阶段三迁到布局容器之后改成就地重排。
            Poll::Style(style) => {
                ui.set_radius_scale(style.radius_permille);
            }
            // 状态栏轻点回顶：本应用没有可回顶的主滚动视图，无事可做。
            Poll::ScrollTop => {}
            Poll::Moved(g) => {
                eprintln!("photos: window geometry moved to {g:?} (viewport frozen), exiting");
                gui.destroy();
                exit(EXIT_FAIL);
            }
        }

        // —— 真实输入：收上一轮 INPUT_POLL 应答（事件逐条入引擎）并挂下一轮。
        //    收发与解码在 berry-sdk::gui::session，这里只认已分注的事件与判读结果。
        let input = gui.poll_input(|item| match item {
            InputItem::Pointer { phase, pointer_id, x, y, ts_ns, buttons, pressure } => {
                let pe = berry_ui::hit::PtrEvent::from_wire(phase, pointer_id, x, y, ts_ns, buttons, pressure);
                if let Err(e) = ui.push_pointer(pe) {
                    eprintln!("photos: input push err={e:?}");
                }
            }
            InputItem::Key { .. } => {}
        });
        match input {
            InputPoll::Events => ui.wake(now()),
            InputPoll::Again | InputPoll::Pending | InputPoll::NotArmed => {}
            InputPoll::Status(st) => eprintln!("photos: input poll st={st}"),
            InputPoll::BadLen(nb) => eprintln!("photos: input poll rep bad len={nb}"),
            InputPoll::Dead => eprintln!("photos: input face lost（静态页续活）"),
            InputPoll::CloseFailed => fail("handle close"),
        }

        // —— 输入泵（referee + 重采样 + widget_react——引擎单口）；
        //    MsgBuf 本应用三消费者：①SwipePager 翻片 ②Seg 过滤（Release
        //    坐标域 + Click 锚）③缩略格点击（Click 锚路由）。
        // 重采样目标取当前时刻（`pump_input_at`——规则 15：不喂上一帧的 expected，拖跟预测才在）。
        let msgs = ui.pump_input_at(t_now);

        // ① 看片页翻片（DragStart/Move/End/Cancel 消费；true = 状态已变
        //    ——滑窗越界侧随拍换绑）。MsgBuf 与 ui/app 互不借用——逐条
        //    直喂，零分配。
        if app.viewer.is_some() {
            let mut moved = false;
            if let Some(v) = app.viewer.as_mut() {
                for m in msgs.iter() {
                    if v.pager.on_msg(ui, m) {
                        moved = true;
                    }
                }
            }
            if moved {
                match viewer_shift(ui, &mut app) {
                    Ok(_) => {}
                    Err(e) => eprintln!("photos: viewer shift err={e:?}"),
                }
                if let Err(e) = viewer_refresh(ui, &mut app) {
                    eprintln!("photos: viewer refresh err={e:?}");
                }
                ui.wake(now());
            }
        }

        // ②③ Seg 过滤 + 缩略格点击 + 拖拽误触暗框复位（看片页在席时
        //    网格被整幅盖住——三路均门控跳过）。
        let mut release_xy: Option<(u32, u32)> = None;
        for m in msgs.iter() {
            match m {
                Msg::Release { x, y, .. } => release_xy = Some((*x, *y)),
                // 引擎 press_react 只在 Release/Cancel 还原换底——拖滚
                // 误触（slop 外抬手）走 DragEnd 无还原臂，暗框会卡死；
                // app 侧复位常态底色（theme token 取色非按压字面量）+
                // press_map 整表重登记（active/saved 归零，还原链重建）。
                Msg::DragEnd { node, .. } => {
                    if app.viewer.is_none() {
                        let hit = app.cells.iter().flatten().find(|c| c.img == *node || c.col == *node);
                        if let Some(c) = hit {
                            let bg = app.t.bg_comp;
                            let _ = ui.set_props(c.mask, Props::Rect(RectProps { bg, w: None, h: None, radius: 0 }));
                            if let Err(e) = press_rebind(ui, &app) {
                                eprintln!("photos: press rebind err={e:?}");
                            }
                            ui.wake(now());
                        }
                    }
                }
                Msg::Click { node } => {
                    if app.viewer.is_none() {
                        let seg_hit = app.seg.as_ref().and_then(|s| s.hit(*node));
                        match seg_hit {
                            Some(i) => switch_filter(ui, &mut app, i == 1),
                            None => {
                                if let Some(slot) = app
                                    .cells
                                    .iter()
                                    .position(|c| c.is_some_and(|c| c.img == *node || c.col == *node))
                                {
                                    let photo = app.cells[slot].unwrap().photo;
                                    let (list, n) = app.list();
                                    let target = (0..n).find(|&k| list[k] == photo).unwrap_or(0);
                                    if let Err(e) = open_viewer(ui, &mut app, target) {
                                        eprintln!("photos: viewer open err={e:?}");
                                    }
                                    ui.wake(now());
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if let (Some((x, y)), None) = (release_xy, app.viewer.as_ref()) {
            if let Some(seg) = app.seg.as_ref() {
                if let Ok(b) = ui.bounds(seg.frame) {
                    let (bx, by, bw, bh) = (b.x as u32, b.y as u32, b.w as u32, b.h as u32);
                    if x >= bx && x < bx + bw && y >= by && y < by + bh {
                        let idx = ((x - bx) / (bw / 2).max(1)) as usize;
                        if idx != seg.active {
                            switch_filter(ui, &mut app, idx == 1);
                        }
                    }
                }
            }
        }

        // —— 组件事件消费（widget_react 产物）：看片页三 icon_button。
        let evs = ui.take_events();
        for ev in evs.iter() {
            match ev.event {
                EV_VBACK if app.viewer.is_some() => {
                    close_viewer(ui, &mut app);
                    ui.wake(now());
                }
                EV_VSTAR => {
                    if let Some(p) = app.cur_photo() {
                        app.album.fav ^= 1 << p;
                        album_save(&app.album);
                        if let Err(e) = viewer_refresh(ui, &mut app) {
                            eprintln!("photos: viewer refresh err={e:?}");
                        }
                        ui.wake(now());
                    }
                }
                EV_VDEL => {
                    if let Some(p) = app.cur_photo() {
                        app.album.del |= 1 << p;
                        album_save(&app.album);
                        close_viewer(ui, &mut app); // v1：删即回网格（无邻位续看面）
                        if let Err(e) = rebuild_grid(ui, &mut app) {
                            eprintln!("photos: grid rebuild err={e:?}");
                        }
                        ui.wake(now());
                    }
                }
                _ => {}
            }
        }

        // —— SwipePager 吸附推进（无吸附 false 零开销）。
        if let Some(v) = app.viewer.as_mut() {
            if v.pager.tick(ui, t_now) {
                ui.wake(now());
            }
        }

        // —— 渲染（damage 空集零提交——跳过帧零 RPC）。
        let mut enc = CommandEncoder::new();
        let out = ui.render_text_frame(t_now, scratch, berry_ui::TextScratch { bytes: text_bytes, glyphs: text_records }, &mut enc);
        // 文字引擎在位却退回点阵的段数变了就出声（现役进程里恒为零）。
        if ui.text_tally().fallbacks != text_fb {
            text_fb = ui.text_tally().fallbacks;
            eprintln!("photos: text bitmap fallback n={}", text_fb);
        }
        if out.drew {
            let dmg = out.damage;
            let full = force_full || dmg.full || dmg.count == 0;
            force_full = false;
            let pass = if full {
                PassDescriptor::clear(app.t.bg_page.r, app.t.bg_page.g, app.t.bg_page.b)
            } else {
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
                now(),
                done.status,
                done.credits,
            );

            if let Err(e) = gui.release() {
                fail(&format!("release {}", e.as_str()));
            }

            presented += 1;
            if presented == 1 {
                println!("photos: first frame");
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

/// K 矩形并集包络（增量 pass 的 dirty 域；settings 同形）。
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


