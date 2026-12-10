//! # berry-appwin —— 现役应用的「窗即应用」义务面
//!
//! 带界面应用（八个现役应用 browser、camera、contacts、files、messages、
//! photos、settings、berry-term，加冒烟件 appdemo）共用的建窗小件。义务四条：
//! 启动后向 wmd 建恰好一枚 APP 层窗（旗标 `AVOID_SYS`，申请矩形 = 整屏，有效
//! 几何由 wmd 减去可见的 SYSTEM 层窗推导——状态栏窗与导航带窗，应用不硬编码
//! 带像素）；应用在有效矩形里排版与命中（视口 = 有效矩形，指针坐标是窗内坐标），
//! 帧缓冲仍是整屏 VMO、渲染落点偏到窗原点、SUBMIT 的 damage 用屏幕坐标；
//! 之后每帧 SUBMIT 以本窗 wid 作 `surface_id`（guifbd 对带窗提交按窗表裁剪、不
//! 平移）；返回键一到应用自己关掉自己。
//!
//! # 返回键（GUI 根修裁决 S1）
//!
//! 启动器发 `OP_WM_BACK`，wmd 往焦点窗属主的事件通道投 `WM_EVT_BACK`（4 字节：
//! `0x90`、wid 小端 u16、保留字节）并武装 500 毫秒兜底。本端 [`AppWin::poll`]
//! 读到它先回 `WM_EVT_BACK_ACK`（应答把 wmd 的兜底延到 2 秒，不解除）再报
//! [`Poll::Back`]；单页应用的语义 = 销自己的窗（[`AppWin::destroy`]）并以 0
//! 退出——应用应在 2 秒内销窗或退出，否则由兜底销窗。无通道窗（wmd 降级建窗）
//! 或 ACK 丢失时，由 wmd 的首道兜底销窗，应用下一次查表得 [`Poll::Gone`] 照样
//! 退出——三条路的结果相同。
//!
//! # 谁销窗（各出口）
//!
//! - 返回键：应用自己 `destroy` 后退出 0（窗离开窗表，wmd 清掉它的兜底槽）。
//! - 窗被系统销掉（wmd 兜底、多任务上滑关掉、别的系统路径）：应用查表得
//!   [`Poll::Gone`] 即停帧退出 0，不再发 DESTROY（发也得 `ST_NOENT`）。
//! - 窗在表但不可见（被系统收起——主页键、被新应用顶下）：应用报 [`Poll::Hidden`]
//!   停帧、不退出，窗与进程都留着（2026-12-03 卡片多任务起；此前这里退出，窗留给
//!   svcmgr 的 DETACH 对账摘除）；再露出的那一拍报 [`Poll::Shown`]，应用整帧重画。
//! - 应用启动失败（各应用的 `fail`，退出码 [`EXIT_FAIL`]）：不显式销窗；进程
//!   退出后 svcmgr 的 DETACH 对账销毁它名下的全部窗。
//!
//! # 收起与露出（2026-12-03 卡片多任务）
//!
//! 主页键不再销窗：启动器把应用窗收起（wmd 的 `OP_WM_SET` 显隐位），应用进程留在后台，
//! 再点图标或点卡片时由 wmd 露出同一枚窗——应用里的现场（滚到的位置、输了一半的字）
//! 原样还在。应用一侧的义务三条：
//!
//! - [`Poll::Hidden`]：停帧——不提交、不投票，[`AppWin::wait_hidden`] 等属主事件通道或一拍的
//!   兜底期限后回循环顶再查（别拿引擎的下一拍当期限：引擎的时钟不走，那一拍永远在过去，
//!   循环会空转）；子进程要在收起期间继续收割的应用（berry-term）不走这条捷径，改成在
//!   自己的循环里跳过提交、期限只取长帽；
//! - [`Poll::Shown`]：整帧重画（收起期间帧缓冲没被 SUBMIT 过，屏上是桌面）——强制整帧
//!   提交并 wake；
//! - [`Poll::Gone`]、[`Poll::Moved`]、[`Poll::Back`] 的语义不变。
//!
//! 露出的唤醒走属主事件通道上的 `WM_EVT_VIS`：它与 TABLE 帧一样只当「该查了」的触发，
//! 结论仍以表为准。
//!
//! # 边界
//!
//! 本 crate 不持 RPC 实现——应用自带的严格串行 `rpc`（传输错误收口归应用自己的
//! `fail`）经 [`RpcFn`] 传入；不打印（诊断行由调用方按自己的前缀打）；不 panic。
//! 时钟同理由调用方传入（应用自己的 `now()`）。
//!
//! 查活的依据只有窗表：属主事件通道（CREATE 应答随行迁入的 wmd 侧对端）上的
//! `WM_EVT_TABLE` 只当「该查了」的触发，结论恒以 TABLE_GET 快照里本窗的状态为
//! 准——内核 v1 不做通道对端关闭检测（`kernel/src/channel.rs` 模块注），wmd 销窗
//! 时关掉事件通道对端本端是收不到任何信号的，所以必须查表。
//!
//! # 几何（裁决 S4）
//!
//! 有效矩形 [`Geom`] 是屏幕坐标 `(x, y, w, h)`。应用把它当视口：`UiMain` 的尺寸
//! 取 [`viewport`]，渲染目标取整屏帧 VMO 里以窗原点为左上角的子矩形（行距仍是
//! 整屏行距——[`fb_offset`] 给起点，纹理描述用同一行距），SUBMIT 的 damage 经
//! [`to_screen`]（增量帧）或 [`full_rect`]（整帧）换成屏幕坐标。投给应用的指针
//! 坐标是窗内坐标（屏幕坐标减窗原点），与视口同一套，命中不必换算。
//!
//! **前提：有效矩形在应用生命周期内不变。** 应用建窗后把视口、渲染原点与纹理
//! 描述一次定死；本件 [`AppWin::eff`] 建窗后不再改写——之后查表读到的矩形若与
//! 建窗时不同，[`AppWin::poll`] 报 [`Poll::Moved`]，由应用决定去留（现役应用的
//! 做法是打诊断行、销窗、以 [`EXIT_FAIL`] 退出——几何变了而视口不重排，画出来
//! 的就是错位的帧，宁可看得见地退出）。现网没有运行期增减的 SYSTEM 层窗，这条
//! 是留给动态系统面的不变量。
//!
//! # 铺到边（系统栏与安全区契约，2026-12-03）
//!
//! [`AppWin::create_edge_to_edge`] 建的窗带 `WM_CREATE_F_EDGE_TO_EDGE`（与
//! `WM_CREATE_F_AVOID_SYS` 互斥）：有效矩形等于整屏，应用把顶栏与底栏的背景
//! 画到状态栏与导航带背后，系统栏的符号由显示服务透明叠在上面。应用经
//! [`AppWin::insets`] 取系统下发的四边安全区（像素）给界面库排版；表变更后
//! [`AppWin::poll`] 自动重读，值变了 [`AppWin::take_insets`] 交出新值、应用原地
//! 重排不退出。应用只经 [`AppWin::set_bar_style`] 报「状态栏与导航带下面用深墨
//! 还是浅墨」，不报栏色。

#![cfg_attr(not(test), no_std)]

use berry_guiproto as gp;
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_handle_close, berry_object_wait_many,
    berry_thread_sleep, Handle, Status, BERRY_ERR_AGAIN, BERRY_ERR_TIMEDOUT, RIGHT_DUPLICATE, RIGHT_READ,
    RIGHT_TRANSFER, SIGNAL_READABLE,
};

/// 应用 SUBMIT 随行帧缓冲别名所带权利：只读、可传递、可复制——wmd 在中继 SUBMIT 时
/// 复制一份只读副本留作卡片多任务缩略图源（不给写权，应用之间不互见）。
pub const FRAME_ALIAS_RIGHTS: u64 = RIGHT_READ | RIGHT_TRANSFER | RIGHT_DUPLICATE;

/// 应用侧严格串行 RPC 原语（各应用的 `rpc` 同签名：一请求一应答；传输层失败由
/// 应用自己的 `fail` 收口，本类型不会把错误带回来）。
pub type RpcFn = fn(Handle, &[u8], &[Handle], &mut [u8; 256], &mut [Handle; 8]) -> (usize, usize);

/// 应用 `fail` 的统一退出码（sysexits `EX_SOFTWARE` 同值）：非零才会让 svcmgr 打
/// `eco: app <ID> exit code` 行——这是生产镜像里「应用为什么没出来」的第一道可见面。
pub const EXIT_FAIL: i32 = 70;

/// 窗被系统收掉后的退出码：退场是系统意图（返回键、主页键），不是故障，取 0。
pub const EXIT_WINDOW_GONE: i32 = 0;

/// 周期查表间隔（兜底面：事件通道丢信号、或根本没有事件通道的降级窗）。
pub const CHECK_PERIOD_NS: u64 = 1_000_000_000;

/// [`AppWin::poll`] 收事件帧的缓冲长度：须容得下 guiproto 现有的每一种事件帧——
/// 装不下的帧会被截断，[`classify_evt`] 判成 [`Evt::Other`]，事件就静默丢了。
/// 事件帧的长度常量在此对账：哪一种长过了缓冲，编译期就响。
const EVT_BUF_LEN: usize = 16;
const _: () = assert!(
    gp::WM_EVT_TABLE_LEN <= EVT_BUF_LEN
        && gp::WM_EVT_BACK_LEN <= EVT_BUF_LEN
        && gp::WM_EVT_VIS_LEN <= EVT_BUF_LEN
        && gp::WM_EVT_SCROLL_TOP_LEN <= EVT_BUF_LEN
        && gp::WM_EVT_STYLE_LEN <= EVT_BUF_LEN,
    "berry-appwin: 事件帧长过了 poll 的收缓冲"
);

/// 有效矩形（屏幕坐标）：`(x, y, w, h)`。
pub type Geom = (u16, u16, u16, u16);

/// 建窗失败面（调用方拼进自己的 `fail` 文案）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WinErr {
    /// CREATE 请求编码失败（缓冲不足——结构性不可达）。
    Encode,
    /// CREATE 被 wmd 拒（1B 状态码原值：`ST_FULL` 表满等）。
    Create(u8),
    /// CREATE 应答畸形或 wid 为 0。
    NoId,
    /// 建窗后 TABLE_GET 应答畸形。
    Table,
    /// 建窗后表里找不到本窗。
    NotInTable,
    /// 建窗后本窗在表但不可见，或有效矩形超出显示范围。
    BadGeom,
}

impl WinErr {
    /// 诊断短名（ASCII，无分配）。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Encode => "window create encode",
            Self::Create(_) => "window create refused",
            Self::NoId => "window create ack bad",
            Self::Table => "window table bad",
            Self::NotInTable => "window not in table",
            Self::BadGeom => "window geometry bad",
        }
    }
}

/// 查活结论。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Poll {
    /// 本窗在表且可见。
    Alive,
    /// 返回键投给本窗（本端已回 `WM_EVT_BACK_ACK`）：应用自己决定语义——单页
    /// 应用销窗并以 0 退出（裁决 S1）。
    Back,
    /// 本窗在表但不可见——被系统收起（不是被销掉）。应用停帧、不退出，等 [`Poll::Shown`]。
    Hidden,
    /// 本窗从不可见回到可见（收起期间一直在表里）。应用整帧重画、恢复提交。
    Shown,
    /// 本窗已不在表——系统已销掉本窗，应用应停止提交并退出。
    Gone,
    /// 本窗在表且可见，但有效矩形与建窗时不同（`Geom` = 现值）：运行期有
    /// SYSTEM 层窗增减。应用的视口与渲染原点建窗后冻结，照旧提交就是错位的
    /// 帧——应用应打诊断行后销窗退出（或自己重建视口）。
    Moved(Geom),
    /// 界面样式变了（`WmStyle` = 现值）：主题档、显示密度、字号比例或圆角系数。应用重取令牌后
    /// 重排重画，不退出——铺到边窗的有效矩形恒为整屏，版面按新密度重算。
    Style(gp::WmStyle),
    /// 状态栏轻点回顶（wmd 投给前台应用）：应用把自己的可滚容器滚回顶。
    ScrollTop,
}

/// 属主事件通道的收发口。生产路径是内核原语（[`AppWin::create`] 建的窗不带
/// 注入口）；宿主测试经 [`AppWin::set_port`] 注入假口，走到返回键分支与 ACK 帧。
pub trait EvtPort {
    /// 收一帧进 `buf`：`Ok(Some(len))` = 收到；`Ok(None)` = 空（内核的 AGAIN）；
    /// `Err` = 通道坏。
    fn recv(&self, evt: Handle, buf: &mut [u8]) -> Result<Option<usize>, ()>;
    /// 发一帧：`Err` = 通道坏。
    fn send(&self, evt: Handle, frame: &[u8]) -> Result<(), ()>;
}

struct SysPort;

impl EvtPort for SysPort {
    fn recv(&self, evt: Handle, buf: &mut [u8]) -> Result<Option<usize>, ()> {
        let mut nb = buf.len();
        let mut rhs = [0 as Handle; 8];
        let mut nh = rhs.len();
        let s = berry_channel_recv(evt, buf.as_mut_ptr(), &mut nb, rhs.as_mut_ptr(), &mut nh);
        if s == BERRY_ERR_AGAIN {
            return Ok(None);
        }
        if s != 0 {
            return Err(());
        }
        for h in rhs.iter().take(nh) {
            close_quiet(*h);
        }
        Ok(Some(nb))
    }

    fn send(&self, evt: Handle, frame: &[u8]) -> Result<(), ()> {
        let s = berry_channel_send(evt, frame.as_ptr(), frame.len(), core::ptr::null(), 0);
        if s == 0 {
            Ok(())
        } else {
            Err(())
        }
    }
}

/// 属主事件通道上一帧的分类（纯面，宿主可测）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Evt {
    /// `WM_EVT_TABLE`：表变了。
    Table,
    /// `WM_EVT_BACK`：返回键投给本窗。
    Back,
    /// `WM_EVT_VIS`：本窗被收起或露出（2026-12-03 起——此前与别的帧一起归 `Other`）。
    Vis,
    /// `WM_EVT_STYLE`：界面样式变了（携带新样式）。
    Style(gp::WmStyle),
    /// `WM_EVT_SCROLL_TOP`：状态栏轻点回顶（此前归 `Other` 被丢掉，应用从没收到过）。
    ScrollTop,
    /// 其他帧（忽略）。
    Other,
}

/// 快照里本窗的状态（纯面，宿主可测）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// 在表且可见：有效几何。
    Visible(Geom),
    /// 在表但不可见。
    Hidden,
    /// 不在表。
    Absent,
}

/// 应用的一枚 APP 层窗。
pub struct AppWin {
    wid: u16,
    /// 属主事件通道本端（CREATE 应答随行；0 = wmd 降级的无通道窗）。
    evt: Handle,
    /// 有效几何（建窗后 TABLE_GET 回读一次；之后不再改写——查表读到不同矩形报
    /// [`Poll::Moved`]；屏幕坐标）。
    eff: Geom,
    /// 显示尺寸（建窗时的 WM_GETINFO 值；present GETINFO 应与它一致）。
    disp: (u16, u16),
    /// 上次查表时刻（周期兜底面）。
    last_check_ns: u64,
    /// 上次报出去的结论是收起（[`Poll::Hidden`]）：未到下一次查表前续报 Hidden，
    /// 之后查到可见就报一次 [`Poll::Shown`] 再清位。建窗时可见，起值是假。
    hidden: bool,
    /// 事件通道收发口（None = 内核原语；宿主测试注入）。
    port: Option<&'static dyn EvtPort>,
    /// 铺到边窗（[`Self::create_edge_to_edge`]）：安全区面启用。
    edge_to_edge: bool,
    /// 最近一次读到的四边安全区（像素；铺到边窗建窗后读一次、表变更后重读）。
    insets: gp::WmInsets,
    /// 上一次经 [`Self::take_insets`] 交给应用的值（与之不同才算「变了」）。
    insets_handed: gp::WmInsets,
    /// 界面样式（建窗后读一次；之后收到样式变更事件时改写，经 [`Poll::Style`] 报给应用）。
    style: gp::WmStyle,
    /// 收到过还没经 [`Poll::Style`] 报出去的样式变更。
    style_unreported: bool,
    /// 收到过还没经 [`Poll::ScrollTop`] 报出去的回顶通知。
    scroll_top: bool,
    /// 事件面攒下的「该查表了」（TABLE/VIS 帧、事件通道坏、几何变更被通知推迟）：
    /// 留到下一次 [`Self::poll`] 就查，不等周期兜底——与 [`Poll::Back`] 的早退、
    /// 样式/回顶先报的那一拍无关。
    table_dirty: bool,
}

/// 编码 CREATE 请求：APP 层、`AVOID_SYS`、整屏申请矩形。
pub fn encode_create(out: &mut [u8], disp_w: u16, disp_h: u16) -> Option<usize> {
    encode_create_flags(out, disp_w, disp_h, gp::WM_CREATE_F_AVOID_SYS)
}

/// 编码铺到边 CREATE 请求：APP 层、`EDGE_TO_EDGE`、整屏申请矩形，并按 `ink`
/// （[`gp::WM_BAR_F_STATUS_DARK_INK`]/[`gp::WM_BAR_F_NAV_DARK_INK`] 位域，其它位
/// 拒）带上初始墨色。
pub fn encode_create_edge_to_edge(out: &mut [u8], disp_w: u16, disp_h: u16, ink: u8) -> Option<usize> {
    if ink & !(gp::WM_BAR_F_STATUS_DARK_INK | gp::WM_BAR_F_NAV_DARK_INK) != 0 {
        return None;
    }
    let mut flags = gp::WM_CREATE_F_EDGE_TO_EDGE;
    if ink & gp::WM_BAR_F_STATUS_DARK_INK != 0 {
        flags |= gp::WM_CREATE_F_STATUS_DARK_INK;
    }
    if ink & gp::WM_BAR_F_NAV_DARK_INK != 0 {
        flags |= gp::WM_CREATE_F_NAV_DARK_INK;
    }
    encode_create_flags(out, disp_w, disp_h, flags)
}

fn encode_create_flags(out: &mut [u8], disp_w: u16, disp_h: u16, flags: u8) -> Option<usize> {
    let creq = gp::WmCreateReq {
        layer: gp::WM_LAYER_APP,
        flags,
        parent: 0,
        group: 0,
        x: 0,
        y: 0,
        w: disp_w,
        h: disp_h,
    };
    gp::encode_wm_create_req(out, &creq)
}

/// 在快照里找本窗的状态。
pub fn lookup(snap: &gp::WmSnapshot, wid: u16) -> Look {
    let Some(e) = snap.entries.iter().take(snap.count).find(|e| e.id == wid) else {
        return Look::Absent;
    };
    if e.flags & gp::WM_WIN_F_VISIBLE != 0 {
        Look::Visible((e.x, e.y, e.w, e.h))
    } else {
        Look::Hidden
    }
}

/// 有效矩形是否落在显示范围内（原点非负是 u16 自然保证；右下界不越显示）。
pub fn geom_within(eff: Geom, disp: (u16, u16)) -> bool {
    let (x, y, w, h) = eff;
    w > 0 && h > 0 && x as u32 + w as u32 <= disp.0 as u32 && y as u32 + h as u32 <= disp.1 as u32
}

/// 视口尺寸 = 有效矩形的尺寸。
pub fn viewport(eff: Geom) -> (u32, u32) {
    (eff.2 as u32, eff.3 as u32)
}

/// 应用走 big 档还是紧凑档：按**显示尺寸**判（OH phone 1080×1920 走 big 档，
/// 800×600 一类走紧凑档），判据取单源 [`berry_guiproto::big_tier`]（启动器、
/// guifbd 与本件同一处，不各写字面量）。不按视口判——视口是有效矩形（整屏减
/// 状态栏与导航带），竖屏只有 1668 行，拿它比 1800 会把大档手机误判成紧凑档。
pub fn big_tier(disp: (u16, u16)) -> bool {
    gp::big_tier(disp.0 as u32, disp.1 as u32)
}

/// 整屏帧 VMO 里窗原点的字节偏移：`y * stride + x * 4`（`stride` = 整屏行距）。
/// 窗内第 r 行第 c 列的像素落在 `fb_offset + r * stride + c * 4`——所以以本偏移
/// 为起点、同一行距、`w × h` 的纹理描述恰好罩住窗矩形。
pub fn fb_offset(eff: Geom, stride: usize) -> usize {
    eff.1 as usize * stride + eff.0 as usize * 4
}

/// 整帧重画的 SUBMIT damage：窗矩形一条（屏幕坐标）。
pub fn full_rect(eff: Geom) -> gp::Rect {
    gp::Rect { x: eff.0 as u32, y: eff.1 as u32, w: eff.2 as u32, h: eff.3 as u32 }
}

/// 把窗内坐标的 damage 矩形（引擎视口坐标）平移成屏幕坐标（加上窗原点）并裁到
/// 窗矩形；裁空的片不写。`k` = `src` 的有效条数。返回写出条数（≤ `out.len()`）。
pub fn to_screen(src: &[gp::Rect], k: usize, eff: Geom, out: &mut [gp::Rect]) -> usize {
    let (ox, oy, w, h) = (eff.0 as u32, eff.1 as u32, eff.2 as u32, eff.3 as u32);
    let mut n = 0usize;
    for r in src.iter().take(k) {
        let x0 = r.x.min(w);
        let y0 = r.y.min(h);
        let x1 = (r.x as u64 + r.w as u64).min(w as u64) as u32;
        let y1 = (r.y as u64 + r.h as u64).min(h as u64) as u32;
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        let rect = gp::Rect { x: ox + x0, y: oy + y0, w: x1 - x0, h: y1 - y0 };
        match out.get_mut(n) {
            Some(slot) => *slot = rect,
            None => break,
        }
        n += 1;
    }
    n
}

/// 事件帧分类。
pub fn classify_evt(buf: &[u8]) -> Evt {
    match buf.first() {
        Some(&gp::WM_EVT_TABLE) if gp::parse_wm_evt_table(buf).is_some() => Evt::Table,
        Some(&gp::WM_EVT_BACK) if gp::parse_wm_evt_back(buf).is_some() => Evt::Back,
        Some(&gp::WM_EVT_VIS) if gp::parse_wm_evt_vis(buf).is_some() => Evt::Vis,
        Some(&gp::WM_EVT_STYLE) => match gp::parse_wm_evt_style(buf) {
            Some(style) => Evt::Style(style),
            None => Evt::Other,
        },
        Some(&gp::WM_EVT_SCROLL_TOP) if gp::parse_wm_evt_scroll_top(buf).is_some() => Evt::ScrollTop,
        _ => Evt::Other,
    }
}

fn close_quiet(h: Handle) {
    if h != 0 {
        let _ = berry_handle_close(h);
    }
}

/// TABLE_GET 一趟并取本窗状态；表读失败（应答畸形）返 None——调用方按
/// 「查不到不杀」处理。
fn table_lookup(hw: Handle, wid: u16, rpc: RpcFn) -> Option<Look> {
    let mut req = [0u8; 16];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let n = gp::encode_wm_table_get_req(&mut req);
    let (n, nh) = rpc(hw, &req[..n], &[], &mut rep, &mut rhs);
    for h in rhs.iter().take(nh) {
        close_quiet(*h);
    }
    gp::parse_wm_snapshot_rep(&rep[..n]).and_then(|r| r.ok()).map(|snap| lookup(&snap, wid))
}

/// 向 wmd 查一次四边安全区（`OP_WM_INSETS`）：成功返值；畸形应答、错误应答、
/// 不认识本 op 的老 wmd（1B `ST_BAD`）一律 `None`——调用方保留上一次的值。
fn insets_lookup(hw: Handle, rpc: RpcFn) -> Option<gp::WmInsets> {
    let mut req = [0u8; 16];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let n = gp::encode_wm_insets_req(&mut req);
    let (n, nh) = rpc(hw, &req[..n], &[], &mut rep, &mut rhs);
    for h in rhs.iter().take(nh) {
        close_quiet(*h);
    }
    match gp::parse_wm_insets_rep(&rep[..n]) {
        Some(Ok(ins)) => Some(ins),
        _ => None,
    }
}

/// 向 wmd 查一次界面样式（`OP_WM_STYLE` 查询）：成功返值；畸形应答、错误应答、不认识本 op 的
/// 老 wmd（1B `ST_BAD`）一律 `None`——调用方回落到按显示尺寸算的缺省样式。
fn style_lookup(hw: Handle, rpc: RpcFn) -> Option<gp::WmStyle> {
    let mut req = [0u8; 16];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let n = gp::encode_wm_style_req(&mut req, None)?;
    let (n, nh) = rpc(hw, &req[..n], &[], &mut rep, &mut rhs);
    for h in rhs.iter().take(nh) {
        close_quiet(*h);
    }
    match gp::parse_wm_style_rep(&rep[..n]) {
        Some(Ok(style)) => Some(style),
        _ => None,
    }
}

impl AppWin {
    /// 建窗并回读有效几何。成功后应用每帧 SUBMIT 以 [`Self::surface_id`] 作
    /// `surface_id`；[`Self::evt`] 可挂进应用的稳态等待集。
    pub fn create(hw: Handle, disp_w: u16, disp_h: u16, now_ns: u64, rpc: RpcFn) -> Result<Self, WinErr> {
        let mut req = [0u8; 16];
        let n = encode_create(&mut req, disp_w, disp_h).ok_or(WinErr::Encode)?;
        Self::create_req(hw, disp_w, disp_h, now_ns, rpc, &req[..n], false)
    }

    /// 铺到边建窗（见模块头「铺到边」一节）：`ink` 是初始墨色位域
    /// （[`gp::WM_BAR_F_STATUS_DARK_INK`]/[`gp::WM_BAR_F_NAV_DARK_INK`]——浅色顶栏下
    /// 置深墨位）。建窗后读一次安全区；老 wmd 不给安全区时 [`Self::insets`] 为全零
    /// 且 [`Self::edge_to_edge`] 仍为真（界面库按全零安全区排版——不崩、不退出）。
    pub fn create_edge_to_edge(
        hw: Handle,
        disp_w: u16,
        disp_h: u16,
        now_ns: u64,
        rpc: RpcFn,
        ink: u8,
    ) -> Result<Self, WinErr> {
        let mut req = [0u8; 16];
        let n = encode_create_edge_to_edge(&mut req, disp_w, disp_h, ink).ok_or(WinErr::Encode)?;
        Self::create_req(hw, disp_w, disp_h, now_ns, rpc, &req[..n], true)
    }

    /// 系统栏墨色位域：`light_ink` 为真是浅墨（深底），为假是深墨（浅底）。底色亮度的判法归界面库
    /// （`berry_ui::pattern::ink_style_for`），这里只做位域映射——应用不手写位，也就不会把位义写反
    /// （位的名字是「深墨」，深底的应用该给的是零位）。建窗与 [`Self::set_bar_style`] 收的都是这个位域。
    pub const fn bar_ink_bits(light_ink: bool) -> u8 {
        if light_ink {
            0
        } else {
            gp::WM_BAR_F_STATUS_DARK_INK | gp::WM_BAR_F_NAV_DARK_INK
        }
    }

    fn create_req(
        hw: Handle,
        disp_w: u16,
        disp_h: u16,
        now_ns: u64,
        rpc: RpcFn,
        req: &[u8],
        edge_to_edge: bool,
    ) -> Result<Self, WinErr> {
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let (n, nh) = rpc(hw, req, &[], &mut rep, &mut rhs);
        let wid = match gp::parse_wm_create_ack(&rep[..n]) {
            Some(id) if id != 0 => id,
            _ => {
                for h in rhs.iter().take(nh) {
                    close_quiet(*h);
                }
                return Err(match gp::parse_status_rep(&rep[..n]) {
                    Some(st) => WinErr::Create(st),
                    None => WinErr::NoId,
                });
            }
        };
        // ack 随行恰 1 = 属主事件通道本端（wmd 内核资源拒绝时降级零随行——无通道
        // 窗，查活只剩周期面）；多出的随行（不应有）关掉防漏。
        let mut evt = 0 as Handle;
        for (i, h) in rhs.iter().take(nh).enumerate() {
            if i == 0 && *h != 0 {
                evt = *h;
            } else {
                close_quiet(*h);
            }
        }
        let eff = match table_lookup(hw, wid, rpc) {
            Some(Look::Visible(eff)) => eff,
            Some(Look::Hidden | Look::Absent) => {
                close_quiet(evt);
                return Err(WinErr::NotInTable);
            }
            None => {
                close_quiet(evt);
                return Err(WinErr::Table);
            }
        };
        if !geom_within(eff, (disp_w, disp_h)) {
            close_quiet(evt);
            return Err(WinErr::BadGeom);
        }
        let insets = if edge_to_edge { insets_lookup(hw, rpc).unwrap_or(gp::WM_INSETS_ZERO) } else { gp::WM_INSETS_ZERO };
        // 样式读一次；老 wmd 不答样式时回落到按显示尺寸算的缺省（基准密度、比例都是 1000）。
        let style = style_lookup(hw, rpc)
            .unwrap_or_else(|| gp::WmStyle::at_density(gp::display_spec(u32::from(disp_w), u32::from(disp_h)).density));
        Ok(Self {
            wid,
            evt,
            eff,
            disp: (disp_w, disp_h),
            last_check_ns: now_ns,
            hidden: false,
            port: None,
            edge_to_edge,
            insets,
            insets_handed: insets,
            style,
            style_unreported: false,
            scroll_top: false,
            table_dirty: false,
        })
    }

    /// 本窗 id。
    pub fn wid(&self) -> u16 {
        self.wid
    }

    /// SUBMIT 的 `surface_id`。
    pub fn surface_id(&self) -> u32 {
        u32::from(self.wid)
    }

    /// 有效几何（wmd 避让推导后的矩形，屏幕坐标；建窗后不变）。
    pub fn eff(&self) -> Geom {
        self.eff
    }

    /// 视口尺寸（= 有效矩形的尺寸）。
    pub fn viewport(&self) -> (u32, u32) {
        viewport(self.eff)
    }

    /// 建窗时的显示尺寸（WM_GETINFO 的值）。
    pub fn disp(&self) -> (u16, u16) {
        self.disp
    }

    /// 本窗是不是铺到边窗（[`Self::create_edge_to_edge`] 建的）。
    pub fn edge_to_edge(&self) -> bool {
        self.edge_to_edge
    }

    /// 四边安全区（像素；铺到边窗由 wmd 下发，避让窗恒全零）。
    pub fn insets(&self) -> gp::WmInsets {
        self.insets
    }

    /// 取走「安全区变了」：自上次取走之后值变过才返 `Some(新值)`，否则 `None`。
    /// 应用每轮循环调一次，拿到 `Some` 就重排（不退出）。
    pub fn take_insets(&mut self) -> Option<gp::WmInsets> {
        if self.insets == self.insets_handed {
            return None;
        }
        self.insets_handed = self.insets;
        Some(self.insets)
    }

    /// 报系统栏墨色（`ink` 位域 [`gp::WM_BAR_F_STATUS_DARK_INK`]/
    /// [`gp::WM_BAR_F_NAV_DARK_INK`]）：应用主题或栏底色变了就调一次，显示服务
    /// 据此即时翻墨色。野值位不发（静默忽略——调用方错面）。返回 wmd 的状态码。
    pub fn set_bar_style(&mut self, hw: Handle, rpc: RpcFn, ink: u8) -> Option<u8> {
        let mut req = [0u8; 16];
        let n = gp::encode_wm_bar_style_req(&mut req, self.wid, ink)?;
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let (n, nh) = rpc(hw, &req[..n], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) {
            close_quiet(*h);
        }
        gp::parse_status_rep(&rep[..n])
    }

    /// 档位（[`big_tier`]，按显示尺寸判）：应用选字体档与紧凑/big 几何用。
    pub fn big_tier(&self) -> bool {
        big_tier(self.disp)
    }

    /// 界面样式（建窗时读的现值，之后随 [`Poll::Style`] 更新）。
    pub fn style(&self) -> gp::WmStyle {
        self.style
    }

    /// 重新向 wmd 查一次样式（事件帧丢了或想主动对齐时用）：答得出来就改写现值并返回它；
    /// 老 wmd 不答样式返 `None`、现值不动。
    pub fn refresh_style(&mut self, hw: Handle, rpc: RpcFn) -> Option<gp::WmStyle> {
        let style = style_lookup(hw, rpc)?;
        self.style = style;
        Some(style)
    }

    /// 设置全局界面样式（设置应用的滑杆用）：`set` 发给 wmd，返回 wmd 的状态码。本窗自己也会
    /// 经事件通道收到 [`Poll::Style`]。样式不合法时不发、返 `None`。
    pub fn set_style(&self, hw: Handle, rpc: RpcFn, style: &gp::WmStyle) -> Option<u8> {
        let mut req = [0u8; 16];
        let n = gp::encode_wm_style_req(&mut req, Some(style))?;
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let (n, nh) = rpc(hw, &req[..n], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) {
            close_quiet(*h);
        }
        gp::parse_status_rep(&rep[..n])
    }

    /// 显示规格单源（有理数密度、朝向、尺寸类与系统栏几何）：密度取界面样式里的现值（含用户的
    /// 显示比例），尺寸类与系统栏几何随它算。
    pub fn display_spec(&self) -> gp::DisplaySpec {
        gp::display_spec_at(self.disp.0 as u32, self.disp.1 as u32, self.style.density())
    }

    /// 显示密度（有理数 [`gp::Density`]）。
    pub fn density(&self) -> gp::Density {
        self.display_spec().density
    }

    /// 整屏帧 VMO（行距 `stride`）里窗原点的字节偏移——渲染目标切片的起点。
    pub fn fb_offset(&self, stride: usize) -> usize {
        fb_offset(self.eff, stride)
    }

    /// 整帧重画的 SUBMIT damage（屏幕坐标，一条）。
    pub fn full_rect(&self) -> gp::Rect {
        full_rect(self.eff)
    }

    /// 增量帧的 SUBMIT damage：窗内坐标的 `src[..k]` 换成屏幕坐标写进 `out`，
    /// 返回条数。
    pub fn to_screen(&self, src: &[gp::Rect], k: usize, out: &mut [gp::Rect]) -> usize {
        to_screen(src, k, self.eff, out)
    }

    /// 属主事件通道本端（0 = 无通道窗）；挂 SIGNAL_READABLE 进应用的稳态等待。
    pub fn evt(&self) -> Handle {
        self.evt
    }

    /// 注入事件通道收发口（宿主测试用；生产路径不调）。
    pub fn set_port(&mut self, port: &'static dyn EvtPort) {
        self.port = Some(port);
    }

    fn port(&self) -> &'static dyn EvtPort {
        self.port.unwrap_or(&SysPort)
    }

    /// 排空事件通道，必要时查表（有事件、距上次查表满 [`CHECK_PERIOD_NS`]）。
    /// 读到返回键先回 ACK 再报 [`Poll::Back`]（不等 wmd 兜底、不阻塞）。
    /// 结论恒以窗表为准；表里本窗的矩形与建窗时不同报 [`Poll::Moved`]（本端
    /// 几何不改写）；收起期间未查表时续报 [`Poll::Hidden`]，再露出首拍报 [`Poll::Shown`]。
    /// 与返回键同一批排到的表变更/可见性帧，或被样式/回顶通知推迟的几何变更，
    /// 都在下一次 poll 立刻查表——不等周期兜底的一秒。
    pub fn poll(&mut self, hw: Handle, now_ns: u64, rpc: RpcFn) -> Poll {
        let mut back = false;
        if self.evt != 0 {
            let port = self.port();
            let mut buf = [0u8; EVT_BUF_LEN];
            loop {
                let nb = match port.recv(self.evt, &mut buf) {
                    Ok(Some(nb)) => nb,
                    Ok(None) => break,
                    Err(_) => {
                        // 事件通道坏了（本端柄失效一类的不可达面）：弃用事件面，只剩
                        // 周期查表——不为一条诊断通道杀应用。
                        self.evt = 0;
                        self.table_dirty = true;
                        break;
                    }
                };
                match classify_evt(&buf[..nb]) {
                    Evt::Table | Evt::Vis => self.table_dirty = true,
                    Evt::Back => back = true,
                    Evt::Style(style) => {
                        // 同值的样式帧也记一笔：应用重取令牌不亏，丢帧才是错。
                        self.style = style;
                        self.style_unreported = true;
                    }
                    Evt::ScrollTop => self.scroll_top = true,
                    Evt::Other => {}
                }
            }
        }
        if back {
            self.ack_back();
            return Poll::Back; // table_dirty 留着：下一次 poll 就查表
        }
        if self.table_dirty || now_ns.saturating_sub(self.last_check_ns) >= CHECK_PERIOD_NS {
            self.last_check_ns = now_ns;
            self.table_dirty = false;
            match table_lookup(hw, self.wid, rpc) {
                Some(Look::Visible(eff)) => {
                    // 铺到边窗：事件触发或周期兜底查表时顺手重读安全区（读不到保留旧值）
                    // ——安全区变化不体现在有效矩形上（矩形恒为整屏），应用经 take_insets 取。
                    if self.edge_to_edge {
                        if let Some(ins) = insets_lookup(hw, rpc) {
                            self.insets = ins;
                        }
                    }
                    if eff != self.eff {
                        // 攒下的样式变更或回顶通知先报（各一次），几何变更下一拍接着报——不让它把通知吞掉。
                        if self.style_unreported || self.scroll_top {
                            self.table_dirty = true;
                            return self.steady();
                        }
                        return Poll::Moved(eff);
                    }
                    return if core::mem::replace(&mut self.hidden, false) {
                        Poll::Shown
                    } else {
                        self.steady()
                    };
                }
                Some(Look::Hidden) => {
                    self.hidden = true;
                    return Poll::Hidden;
                }
                Some(Look::Absent) => return Poll::Gone,
                None => {} // 表读失败：查不到不杀，沿用当前显隐态
            }
        }
        self.steady()
    }

    /// 稳态结论（在表且可见，或收起期间续报）：之前先把攒下的通知各报一次——样式变更优先于回顶。
    fn steady(&mut self) -> Poll {
        if core::mem::replace(&mut self.style_unreported, false) {
            return Poll::Style(self.style);
        }
        if core::mem::replace(&mut self.scroll_top, false) {
            return Poll::ScrollTop;
        }
        if self.hidden { Poll::Hidden } else { Poll::Alive }
    }

    /// 回 `WM_EVT_BACK_ACK`（1 字节 `0x92`，写回属主事件通道）：应答把 wmd 的
    /// 兜底延到 2 秒（wmd 的 `WMD_BACK_ACKED_NS`），不解除；应用应在 2 秒内销窗
    /// 或退出。单发不重试——ACK 丢失时首道 500 毫秒兜底可能先一步销窗，结果与
    /// 应用自销相同（应用随后的 DESTROY 得 `ST_NOENT`，同样按已销处理）。
    fn ack_back(&self) {
        if self.evt == 0 {
            return;
        }
        let mut frame = [0u8; gp::WM_BACK_ACK_LEN];
        let n = gp::encode_wm_back_ack(&mut frame);
        let _ = self.port().send(self.evt, &frame[..n]);
    }

    /// 返回键已被应用在应用内消费（2026-12-05 返回层级）：[`Poll::Back`] 之后应用自己退回了一级（二级页回
    /// 列表、目录回上一级），调这一下——窗口管理器撤掉这一次返回的兜底，窗与进程都不动。到根页的应用不调它，
    /// 照旧销窗退出。返回发没发出去（没有事件通道时发不出——这种窗的返回键窗口管理器不等应答、直接销窗，
    /// 应用不该在这种窗上消费返回键）。
    pub fn back_handled(&self) -> bool {
        if self.evt == 0 {
            return false;
        }
        let mut frame = [0u8; gp::WM_BACK_HANDLED_LEN];
        let n = gp::encode_wm_back_handled(&mut frame);
        self.port().send(self.evt, &frame[..n]).is_ok()
    }

    /// 显式销窗（应用自己退场前的收口；窗已被系统销掉时 wmd 回 ST_NOENT，同样
    /// 视为已销）并关事件通道。
    pub fn destroy(&mut self, hw: Handle, rpc: RpcFn) {
        let mut req = [0u8; 16];
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let n = gp::encode_wm_destroy_req(&mut req, self.wid);
        let (n, nh) = rpc(hw, &req[..n], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) {
            close_quiet(*h);
        }
        let _ = gp::parse_status_rep(&rep[..n]);
        close_quiet(self.evt);
        self.evt = 0;
    }

    /// 窗收起期间的阻塞等待：只等属主事件通道（露出的 `WM_EVT_VIS`、表变更），没有事件通道就
    /// 睡到期限。不等 wm 请求通道——收起期间本端不发请求，那条通道上若有没读的帧会让等待
    /// 立刻返回、循环空转。`deadline_ns` 是单调时钟的绝对期限；返回 `Ok(())` = 有事件或期限
    /// 到（都该回循环顶再 [`Self::poll`]），`Err(st)` = 内核等待失败。
    pub fn wait_hidden(&self, deadline_ns: u64) -> Result<(), Status> {
        if self.evt == 0 {
            let s = berry_thread_sleep(deadline_ns);
            return if s == 0 { Ok(()) } else { Err(s) };
        }
        let hs = [self.evt];
        let ss = [SIGNAL_READABLE];
        let mut idx = 0usize;
        let mut obs = 0u64;
        let wst = berry_object_wait_many(hs.as_ptr(), ss.as_ptr(), 1, deadline_ns, &mut idx, &mut obs);
        if wst == 0 || wst == BERRY_ERR_TIMEDOUT {
            Ok(())
        } else {
            Err(wst)
        }
    }
}

// —— 字形存储区 ——
//
// 矢量文字的字形蒙版一个接一个放在这里，跨帧留着（界面库的 `TextScratch::bytes`，
// 见 `berry-ui` 落笔核的 `GlyphStore`）。静态 `.bss`：按需装载的进程里写到哪一页才提交
// 哪一页，进程启动时不占物理页，用多少占多少。整个进程只有这一块，第二次调用返 `None`。

/// 字形存储区的字节数：汉字一屏一千五百个字形上下、一枚一 KiB 上下，留出余量。
pub const TEXT_ARENA_BYTES: usize = 1024 * 1024;

#[repr(align(16))]
struct TextArena([u8; TEXT_ARENA_BYTES]);

static mut TEXT_ARENA: TextArena = TextArena([0; TEXT_ARENA_BYTES]);
static TEXT_ARENA_TAKEN: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// 取本进程的字形存储区（每帧原样递给界面库，不清它）。进程里只发一次：已经发过返
/// `None`。
pub fn text_arena() -> Option<&'static mut [u8]> {
    use core::sync::atomic::Ordering;
    if TEXT_ARENA_TAKEN.swap(true, Ordering::Relaxed) {
        return None;
    }
    // SAFETY: 这块静态只有本函数往外借，借出之前没人碰过它；上面的 `swap` 保证整个
    // 进程只借出一次，借出之后调用方独占。
    Some(unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(TEXT_ARENA).cast::<u8>(), TEXT_ARENA_BYTES)
    })
}

mod sys {
    extern "C" {
    // libc 的 `exit`（最终二进制里解析到 berry-libc 的 `#[no_mangle] exit`）：它在
    // `berry_process_exit` 之前先 `send_stdout_eof()`——`console = false` 的应用 stdout
    // 是 svcmgr 的收集端，收端靠零长 EOF 帧收口；直接 `berry_process_exit` 不发 EOF，
    // svcmgr `app_reap_tail` 的 `collect_eof` 会在服务主循环里等满 `APP_EOF_CAP`（60 s），
    // 整条 serve 环冻住（2026-11-27 生产镜像实抓：`eco: app BROWSER no EOF` 后排队的
    // 四个拉起在解冻后一口气冒出）。宿主测试不调本函数。
        pub fn exit(code: i32) -> !;
    }
}

/// 退出进程：走 libc `exit`（stdout EOF 先行，见上），不直接 `berry_process_exit`。
pub fn exit(code: i32) -> ! {
    unsafe { sys::exit(code) }
}

#[cfg(test)]
mod tests {
    use super::{
        big_tier, classify_evt, encode_create, encode_create_edge_to_edge, fb_offset, full_rect,
        geom_within, lookup, to_screen, viewport, AppWin, Evt, EvtPort, Look, Poll, WinErr,
        CHECK_PERIOD_NS,
    };
    use berry_guiproto as gp;
    use berry_sys::Handle;
    use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Mutex, MutexGuard};

    // —— 字形存储区：进程里只发一次，发出去的是零、写得进 ——
    #[test]
    fn text_arena_is_handed_out_once() {
        let a = super::text_arena().unwrap();
        assert_eq!(a.len(), super::TEXT_ARENA_BYTES);
        assert!(a.iter().all(|&b| b == 0), "静态区开局是零");
        a[0] = 7;
        assert_eq!(a[0], 7);
        assert!(super::text_arena().is_none(), "第二次调用不再发");
    }


    fn entry(id: u16, flags: u8) -> gp::WmEntry {
        gp::WmEntry { id, parent: 0, group: 0, x: id, y: 2, w: 3, h: 4, layer: gp::WM_LAYER_APP, z: 0, flags }
    }

    fn empty_snapshot() -> gp::WmSnapshot {
        gp::WmSnapshot {
            version: 1,
            disp_w: 800,
            disp_h: 600,
            entries: [gp::WmEntry { id: 0, parent: 0, group: 0, x: 0, y: 0, w: 0, h: 0, layer: 0, z: 0, flags: 0 };
                gp::WM_WINDOWS_MAX],
            count: 0,
        }
    }

    #[test]
    fn create_request_is_app_layer_avoid_sys_full_display() {
        let mut buf = [0u8; 32];
        let n = encode_create(&mut buf, 1080, 1920).unwrap();
        let req = gp::parse_wm_create_req(&buf[..n]).unwrap();
        assert_eq!(req.layer, gp::WM_LAYER_APP);
        assert_eq!(req.flags, gp::WM_CREATE_F_AVOID_SYS);
        assert_eq!((req.x, req.y, req.w, req.h), (0, 0, 1080, 1920));
        assert_eq!((req.parent, req.group), (0, 0));
    }

    #[test]
    fn create_request_refuses_short_buffer() {
        let mut buf = [0u8; 4];
        assert_eq!(encode_create(&mut buf, 800, 600), None);
    }

    #[test]
    fn lookup_separates_visible_hidden_absent() {
        let mut snap = empty_snapshot();
        snap.count = 2;
        snap.entries[0] = entry(7, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_FOCUSED);
        snap.entries[1] = entry(9, 0);
        assert_eq!(lookup(&snap, 7), Look::Visible((7, 2, 3, 4)));
        assert_eq!(lookup(&snap, 9), Look::Hidden, "在表但不可见 = 被收起，不是不在表");
        assert_eq!(lookup(&snap, 8), Look::Absent);
        snap.count = 1;
        assert_eq!(lookup(&snap, 9), Look::Absent, "count 之外的不看");
        snap.count = 0;
        assert_eq!(lookup(&snap, 7), Look::Absent);
    }

    #[test]
    fn classify_evt_frames() {
        let mut t = [0u8; 5];
        gp::encode_wm_evt_table(&mut t, 42);
        assert_eq!(classify_evt(&t), Evt::Table);
        let mut b = [0u8; 4];
        gp::encode_wm_evt_back(&mut b, 7);
        assert_eq!(classify_evt(&b), Evt::Back);
        assert_eq!(classify_evt(&[gp::WM_EVT_BACK, 1]), Evt::Other, "截断的 BACK 帧不算");
        assert_eq!(classify_evt(&[]), Evt::Other);
        assert_eq!(classify_evt(&[gp::WM_EVT_BACK_ACK]), Evt::Other, "BACK_ACK 不是事件");
        let mut v = [0u8; 4];
        gp::encode_wm_evt_vis(&mut v, 7, gp::WM_VIS_SHOW);
        assert_eq!(classify_evt(&v), Evt::Vis);
        assert_eq!(classify_evt(&[gp::WM_EVT_VIS, 7, 0, 9]), Evt::Other, "bad vis value");
        // Style and scroll-to-top used to fall into Other and never reach an app.
        let mut st = [0u8; 16];
        let n = gp::encode_wm_evt_style(&mut st, &TEST_STYLE).unwrap();
        assert_eq!(classify_evt(&st[..n]), Evt::Style(TEST_STYLE));
        assert_eq!(classify_evt(&st[..n - 1]), Evt::Other, "a short style frame is not a style event");
        let mut top = [0u8; 4];
        gp::encode_wm_evt_scroll_top(&mut top, 7);
        assert_eq!(classify_evt(&top), Evt::ScrollTop);
        assert_eq!(classify_evt(&top[..3]), Evt::Other);
    }

    /// poll 的收缓冲容得下每一种事件帧：装不下的帧会被截断、判成 Other，事件就静默
    /// 丢了。guiproto 现有五种事件帧各自经 EVT_BUF_LEN 的缓冲编码一遍，都须被认出来；
    /// 再长一格的帧长过不了缓冲的那条编译期对账（`WM_EVT_*_LEN <= EVT_BUF_LEN`）。
    #[test]
    fn every_event_frame_fits_the_poll_buffer() {
        assert_eq!(super::EVT_BUF_LEN, 16, "缓冲长度变了要重过这条对账");
        let mut buf = [0u8; super::EVT_BUF_LEN];
        let n = gp::encode_wm_evt_table(&mut buf, 42);
        assert_eq!(classify_evt(&buf[..n]), Evt::Table);
        let mut buf = [0u8; super::EVT_BUF_LEN];
        let n = gp::encode_wm_evt_back(&mut buf, 7);
        assert_eq!(classify_evt(&buf[..n]), Evt::Back);
        let mut buf = [0u8; super::EVT_BUF_LEN];
        let n = gp::encode_wm_evt_vis(&mut buf, 7, gp::WM_VIS_SHOW);
        assert_eq!(classify_evt(&buf[..n]), Evt::Vis);
        let mut buf = [0u8; super::EVT_BUF_LEN];
        let n = gp::encode_wm_evt_scroll_top(&mut buf, 7);
        assert_eq!(classify_evt(&buf[..n]), Evt::ScrollTop);
        let mut buf = [0u8; super::EVT_BUF_LEN];
        let n = gp::encode_wm_evt_style(&mut buf, &TEST_STYLE).unwrap();
        assert_eq!(classify_evt(&buf[..n]), Evt::Style(TEST_STYLE));
        // 最长的一种事件帧离缓冲的上沿还差几格（改长事件帧时这个余量是提示）。
        assert_eq!(
            super::EVT_BUF_LEN - gp::WM_EVT_STYLE_LEN,
            super::EVT_BUF_LEN
                - [gp::WM_EVT_TABLE_LEN, gp::WM_EVT_BACK_LEN, gp::WM_EVT_VIS_LEN, gp::WM_EVT_SCROLL_TOP_LEN, gp::WM_EVT_STYLE_LEN]
                    .into_iter()
                    .max()
                    .unwrap(),
            "样式帧是现有事件帧里最长的一种"
        );
    }

    #[test]
    fn win_err_names_are_ascii_static() {
        for e in [WinErr::Encode, WinErr::Create(5), WinErr::NoId, WinErr::Table, WinErr::NotInTable, WinErr::BadGeom] {
            assert!(e.as_str().is_ascii());
        }
        assert_eq!(WinErr::Create(gp::ST_FULL).as_str(), "window create refused");
    }

    // —— 几何纯面（裁决 S4：视口 = 有效矩形，damage 换屏幕坐标）——

    const EFF: super::Geom = (0, 117, 1080, 1668);

    #[test]
    fn viewport_is_the_effective_size() {
        assert_eq!(viewport(EFF), (1080, 1668));
        assert_eq!(viewport((0, 44, 800, 512)), (800, 512));
    }

    #[test]
    fn big_tier_follows_the_display_not_the_viewport() {
        assert!(big_tier((1088, 1920)), "竖屏手机：显示 1920 行 = big 档");
        assert!(big_tier((1080, 1920)));
        assert!(big_tier((1920, 1080)));
        assert!(big_tier((1440, 2560)));
        assert!(!big_tier((800, 600)), "横屏调试档 = 紧凑档");
        assert!(big_tier((736, 1600)), "720×1600 = 紧凑档（< 1800）");
        assert!(!big_tier((1920, 600)), "有效矩形的高不拿来判档——这正是不按视口判的原因");
        let mut w = fake_win();
        assert!(!w.big_tier());
        w.disp = (1088, 1920);
        assert!(w.big_tier(), "视口 800×483 不变，档位随显示尺寸");
    }

    #[test]
    fn fb_offset_is_window_origin_in_bytes() {
        // 整屏行距 1080×4 = 4320：窗原点 (0,117) 的字节偏移 = 117 行 × 4320。
        assert_eq!(fb_offset(EFF, 4320), 117 * 4320);
        // 横屏紧凑档 (0,44)：44 × 3200。
        assert_eq!(fb_offset((0, 44, 800, 512), 3200), 44 * 3200);
        // 原点不在第 0 列时加上列偏移。
        assert_eq!(fb_offset((10, 20, 100, 50), 1000), 20 * 1000 + 10 * 4);
    }

    #[test]
    fn full_rect_is_the_window_rect_in_screen_coords() {
        assert_eq!(full_rect(EFF), gp::Rect { x: 0, y: 117, w: 1080, h: 1668 });
    }

    #[test]
    fn to_screen_adds_origin_and_clips_to_window() {
        let src = [
            gp::Rect { x: 0, y: 0, w: 1080, h: 1668 }, // 整视口
            gp::Rect { x: 100, y: 200, w: 50, h: 60 }, // 视口内一片
            gp::Rect { x: 1000, y: 1600, w: 500, h: 500 }, // 越过右下界：裁到窗
            gp::Rect { x: 2000, y: 10, w: 10, h: 10 },   // 整片在窗外：丢
        ];
        let mut out = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX];
        let n = to_screen(&src, src.len(), EFF, &mut out);
        assert_eq!(n, 3);
        assert_eq!(out[0], gp::Rect { x: 0, y: 117, w: 1080, h: 1668 });
        assert_eq!(out[1], gp::Rect { x: 100, y: 317, w: 50, h: 60 });
        assert_eq!(out[2], gp::Rect { x: 1000, y: 1717, w: 80, h: 68 });
        // k 之后的条目不看。
        let mut out2 = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX];
        assert_eq!(to_screen(&src, 2, EFF, &mut out2), 2);
        assert_eq!(out2[1], gp::Rect { x: 100, y: 317, w: 50, h: 60 });
        // out 不够长：只写前 out.len() 条。
        let mut small = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; 1];
        assert_eq!(to_screen(&src, 2, EFF, &mut small), 1);
        assert_eq!(small[0], gp::Rect { x: 0, y: 117, w: 1080, h: 1668 });
    }

    #[test]
    fn geom_within_checks_right_and_bottom_edges() {
        assert!(geom_within((0, 117, 1080, 1668), (1080, 1920)));
        assert!(geom_within((0, 44, 800, 512), (800, 600)));
        assert!(!geom_within((0, 117, 1080, 1804), (1080, 1920)), "下沿越过显示 = 坏几何");
        assert!(!geom_within((0, 117, 1081, 1668), (1080, 1920)), "右沿越过显示 = 坏几何");
        assert!(!geom_within((0, 117, 0, 1668), (1080, 1920)), "零宽 = 坏几何");
        assert!(!geom_within((0, 117, 1080, 0), (1080, 1920)), "零高 = 坏几何");
    }

    /// 假 wmd 答出的界面样式（暗色、密度 18/5、字号 130%、圆角 50%）。
    const TEST_STYLE: gp::WmStyle =
        gp::WmStyle { dark: true, density_num: 18, density_den: 5, font_permille: 1300, radius_permille: 500 };

    // 假 wmd：答 CREATE（wid=5、零随行）与 TABLE_GET，表里 wid=5 的状态由 STATE 决定；
    // CALLS 记 RPC 次数。
    static STATE: AtomicUsize = AtomicUsize::new(0); // 0 = 不在表，1 = 可见(5,2,3,4)，2 = 在表不可见，3 = 可见(0,117,800,483)
    static CALLS: AtomicUsize = AtomicUsize::new(0);

    fn geom_entry(x: u16, y: u16, w: u16, h: u16, flags: u8) -> gp::WmEntry {
        gp::WmEntry { id: 5, parent: 0, group: 0, x, y, w, h, layer: gp::WM_LAYER_APP, z: 0, flags }
    }

    /// 假 wmd 的 TABLE_GET 应答（按 STATE 装表）。
    fn table_rep(rep: &mut [u8; 256]) -> usize {
        let mut snap = empty_snapshot();
        match STATE.load(Ordering::SeqCst) {
            1 => {
                snap.count = 1;
                snap.entries[0] = entry(5, gp::WM_WIN_F_VISIBLE);
            }
            2 => {
                snap.count = 1;
                snap.entries[0] = entry(5, 0);
            }
            3 => {
                snap.count = 1;
                snap.entries[0] = geom_entry(0, 117, 800, 483, gp::WM_WIN_F_VISIBLE);
            }
            _ => {}
        }
        gp::encode_wm_snapshot_rep(rep, &snap).unwrap()
    }

    fn rpc_table(_ch: Handle, req: &[u8], _a: &[Handle], rep: &mut [u8; 256], _r: &mut [Handle; 8]) -> (usize, usize) {
        CALLS.fetch_add(1, Ordering::SeqCst);
        assert_eq!(req[0], gp::OP_WM_TABLE_GET);
        (table_rep(rep), 0)
    }

    /// 假 wmd 建窗应答里表项的高（CREAT_H）：create 的几何用例切换显示内/越界；
    /// 计数走 CALLS_C（不与查表用例共享静态量——用例并行跑）。
    static CREAT_H: AtomicUsize = AtomicUsize::new(483);
    static CALLS_C: AtomicUsize = AtomicUsize::new(0);

    fn rpc_create(_ch: Handle, req: &[u8], _a: &[Handle], rep: &mut [u8; 256], _r: &mut [Handle; 8]) -> (usize, usize) {
        CALLS_C.fetch_add(1, Ordering::SeqCst);
        if req[0] == gp::OP_WM_CREATE {
            return (gp::encode_wm_create_ack(rep, 5), 0);
        }
        if req[0] == gp::OP_WM_STYLE {
            assert_eq!(gp::parse_wm_style_req(req), Some(None), "create only queries the style");
            return (gp::encode_wm_style_rep(rep, &TEST_STYLE).unwrap(), 0);
        }
        assert_eq!(req[0], gp::OP_WM_TABLE_GET);
        let mut snap = empty_snapshot();
        snap.count = 1;
        snap.entries[0] =
            geom_entry(0, 117, 800, CREAT_H.load(Ordering::SeqCst) as u16, gp::WM_WIN_F_VISIBLE);
        (gp::encode_wm_snapshot_rep(rep, &snap).unwrap(), 0)
    }

    fn rpc_garbage(_ch: Handle, _req: &[u8], _a: &[Handle], rep: &mut [u8; 256], _r: &mut [Handle; 8]) -> (usize, usize) {
        rep[0] = 0xEE;
        (1, 0)
    }

    fn fake_win() -> AppWin {
        AppWin {
            wid: 5,
            evt: 0,
            eff: (0, 117, 800, 483),
            disp: (800, 600),
            last_check_ns: 0,
            hidden: false,
            port: None,
            edge_to_edge: false,
            insets: gp::WM_INSETS_ZERO,
            insets_handed: gp::WM_INSETS_ZERO,
            style: gp::WmStyle::at_density(gp::display_spec(800, 600).density),
            style_unreported: false,
            scroll_top: false,
            table_dirty: false,
        }
    }

    fn fake_win_e2e() -> AppWin {
        let mut w = fake_win();
        w.edge_to_edge = true;
        w.eff = (0, 0, 800, 600);
        w
    }

    // —— 铺到边（系统栏与安全区契约）：建窗请求、安全区读取与变更、墨色上报 ——

    #[test]
    fn bar_ink_bits_map_light_and_dark_ink() {
        // 浅底报深墨位；深底零位（浅墨）；两种都过建窗编码。
        assert_eq!(
            AppWin::bar_ink_bits(false),
            gp::WM_BAR_F_STATUS_DARK_INK | gp::WM_BAR_F_NAV_DARK_INK
        );
        assert_eq!(AppWin::bar_ink_bits(true), 0);
        for light in [true, false] {
            let mut buf = [0u8; 16];
            let n = encode_create_edge_to_edge(&mut buf, 1080, 1920, AppWin::bar_ink_bits(light)).unwrap();
            let flags = gp::parse_wm_create_req(&buf[..n]).unwrap().flags;
            assert_eq!(flags & gp::WM_CREATE_F_EDGE_TO_EDGE != 0, true);
            let dark = (flags & gp::WM_CREATE_F_STATUS_DARK_INK != 0)
                || (flags & gp::WM_CREATE_F_NAV_DARK_INK != 0);
            assert_eq!(dark, !light, "light ink on dark pages, dark ink on light pages");
        }
    }

    #[test]
    fn edge_to_edge_create_request_carries_flag_and_ink() {
        let mut buf = [0u8; 32];
        let n = encode_create_edge_to_edge(&mut buf, 1080, 1920, gp::WM_BAR_F_STATUS_DARK_INK).unwrap();
        let req = gp::parse_wm_create_req(&buf[..n]).unwrap();
        assert_eq!(req.layer, gp::WM_LAYER_APP);
        assert_eq!(
            req.flags,
            gp::WM_CREATE_F_EDGE_TO_EDGE | gp::WM_CREATE_F_STATUS_DARK_INK
        );
        assert_eq!((req.x, req.y, req.w, req.h), (0, 0, 1080, 1920), "full display request");
        // The legacy request is untouched.
        let m = encode_create(&mut buf, 1080, 1920).unwrap();
        assert_eq!(gp::parse_wm_create_req(&buf[..m]).unwrap().flags, gp::WM_CREATE_F_AVOID_SYS);
        // Wild ink bits refuse to encode.
        assert!(encode_create_edge_to_edge(&mut buf, 800, 600, 0x04).is_none());
    }

    static INSETS_STATE: AtomicUsize = AtomicUsize::new(0); // 0 = 44/44, 1 = 117/135, 2 = answer garbage
    static CALLS_I: AtomicUsize = AtomicUsize::new(0);
    static LAST_BAR_STYLE: Mutex<Vec<u8>> = Mutex::new(Vec::new());
    /// `rpc_e2e` 的用例共用上面三个静态量：libtest 多线程并行会互踩计数器（一次轮询
    /// 「恰两次调用」的断言撞上另一条用例的调用）。调 `rpc_e2e` 的用例全程持这把锁串行。
    static E2E_LOCK: Mutex<()> = Mutex::new(());

    /// 取串行锁；前任用例 panic 留下的毒锁照样能拿（失败已经报过，不连坐）。
    fn e2e_serialized() -> MutexGuard<'static, ()> {
        E2E_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn insets_rep(rep: &mut [u8; 256]) -> usize {
        let ins = match INSETS_STATE.load(Ordering::SeqCst) {
            1 => gp::WmInsets { status_top: 117, nav_bottom: 135, cutout_left: 0, cutout_right: 0, ime_bottom: 0, src: gp::INSETS_SRC_STATUS | gp::INSETS_SRC_NAV },
            2 => return {
                rep[0] = 0xEE;
                1
            },
            _ => gp::WmInsets { status_top: 44, nav_bottom: 44, cutout_left: 0, cutout_right: 0, ime_bottom: 0, src: gp::INSETS_SRC_STATUS | gp::INSETS_SRC_NAV },
        };
        gp::encode_wm_insets_rep(rep, &ins).unwrap()
    }

    fn rpc_e2e(_ch: Handle, req: &[u8], _a: &[Handle], rep: &mut [u8; 256], _r: &mut [Handle; 8]) -> (usize, usize) {
        CALLS_I.fetch_add(1, Ordering::SeqCst);
        match req[0] {
            gp::OP_WM_CREATE => (gp::encode_wm_create_ack(rep, 5), 0),
            gp::OP_WM_TABLE_GET => {
                let mut snap = empty_snapshot();
                snap.count = 1;
                snap.entries[0] = geom_entry(0, 0, 800, 600, gp::WM_WIN_F_VISIBLE | gp::WM_WIN_F_EDGE_TO_EDGE);
                (gp::encode_wm_snapshot_rep(rep, &snap).unwrap(), 0)
            }
            gp::OP_WM_INSETS => (insets_rep(rep), 0),
            gp::OP_WM_STYLE => {
                *LAST_BAR_STYLE.lock().unwrap() = req.to_vec();
                match gp::parse_wm_style_req(req) {
                    Some(None) => (gp::encode_wm_style_rep(rep, &TEST_STYLE).unwrap(), 0),
                    Some(Some(_)) => (gp::encode_status_rep(rep, gp::ST_OK), 0),
                    None => (gp::encode_status_rep(rep, gp::ST_BAD), 0),
                }
            }
            gp::OP_WM_BAR_STYLE => {
                *LAST_BAR_STYLE.lock().unwrap() = req.to_vec();
                (gp::encode_status_rep(rep, gp::ST_OK), 0)
            }
            other => panic!("unexpected op {other:#x}"),
        }
    }

    #[test]
    fn edge_to_edge_window_reads_insets_and_follows_changes() {
        let _serialized = e2e_serialized();
        INSETS_STATE.store(0, Ordering::SeqCst);
        let mut win = AppWin::create_edge_to_edge(0, 800, 600, 0, rpc_e2e, gp::WM_BAR_F_STATUS_DARK_INK).unwrap();
        assert!(win.edge_to_edge());
        assert_eq!(win.eff(), (0, 0, 800, 600), "effective rect is the full display");
        assert_eq!((win.insets().status_top, win.insets().nav_bottom), (44, 44), "insets read once at create");
        assert_eq!(win.take_insets(), None, "same value as handed at create");
        // Table change: poll re-reads insets and take_insets hands over the new value once.
        INSETS_STATE.store(1, Ordering::SeqCst);
        let before = CALLS_I.load(Ordering::SeqCst);
        assert_eq!(win.poll(0, CHECK_PERIOD_NS, rpc_e2e), Poll::Alive);
        assert_eq!(CALLS_I.load(Ordering::SeqCst), before + 2, "table lookup + insets re-read");
        assert_eq!(win.take_insets(), Some(gp::WmInsets { status_top: 117, nav_bottom: 135, cutout_left: 0, cutout_right: 0, ime_bottom: 0, src: gp::INSETS_SRC_STATUS | gp::INSETS_SRC_NAV }));
        assert_eq!(win.take_insets(), None, "handed over once");
        // Garbage insets reply keeps the previous value.
        INSETS_STATE.store(2, Ordering::SeqCst);
        assert_eq!(win.poll(0, 2 * CHECK_PERIOD_NS, rpc_e2e), Poll::Alive);
        assert_eq!(win.insets().status_top, 117);
        assert_eq!(win.take_insets(), None);
        // The legacy window never queries insets.
        let mut legacy = fake_win();
        assert!(!legacy.edge_to_edge());
        assert_eq!(legacy.insets(), gp::WM_INSETS_ZERO);
        assert_eq!(legacy.take_insets(), None);
        // Style: read once at create; set sends the 13-byte request; refresh re-reads.
        let mut win = AppWin::create_edge_to_edge(0, 800, 600, 0, rpc_e2e, gp::WM_BAR_F_STATUS_DARK_INK).unwrap();
        assert_eq!(win.style(), TEST_STYLE);
        let next = gp::WmStyle { dark: false, font_permille: 1500, ..TEST_STYLE };
        assert_eq!(win.set_style(0, rpc_e2e, &next), Some(gp::ST_OK));
        let sent = LAST_BAR_STYLE.lock().unwrap().clone();
        assert_eq!(gp::parse_wm_style_req(&sent), Some(Some(next)), "a 13-byte set request carrying the style");
        assert_eq!(sent.len(), gp::WM_STYLE_SET_REQ_LEN);
        let bad = gp::WmStyle { font_permille: 0, ..TEST_STYLE };
        assert_eq!(win.set_style(0, rpc_e2e, &bad), None, "an invalid style is not sent");
        assert_eq!(win.refresh_style(0, rpc_e2e), Some(TEST_STYLE));
        assert_eq!(win.style(), TEST_STYLE);
    }

    #[test]
    fn bar_style_request_targets_own_window() {
        let _serialized = e2e_serialized();
        LAST_BAR_STYLE.lock().unwrap().clear();
        let mut win = fake_win_e2e();
        assert_eq!(win.set_bar_style(0, rpc_e2e, gp::WM_BAR_F_NAV_DARK_INK), Some(gp::ST_OK));
        let sent = LAST_BAR_STYLE.lock().unwrap().clone();
        assert_eq!(gp::parse_wm_bar_style_req(&sent), Some((5, gp::WM_BAR_F_NAV_DARK_INK)));
        assert!(win.set_bar_style(0, rpc_e2e, 0x04).is_none(), "wild ink bit is not sent");
        assert_eq!(LAST_BAR_STYLE.lock().unwrap().len(), sent.len(), "no extra frame sent");
    }

    // 一个用例顺序走完（共享静态量，libtest 多线程下不拆）。
    #[test]
    fn poll_follows_the_window_table() {
        // 建窗后未满周期不查表（create 把 last_check 记为建窗时刻）。
        STATE.store(0, Ordering::SeqCst);
        let mut win = fake_win();
        let before = CALLS.load(Ordering::SeqCst);
        assert_eq!(win.poll(0, CHECK_PERIOD_NS - 1, rpc_table), Poll::Alive);
        assert_eq!(CALLS.load(Ordering::SeqCst), before);
        // 周期到点：空表 → Gone，恰查一次。
        assert_eq!(win.poll(0, CHECK_PERIOD_NS, rpc_table), Poll::Gone);
        assert_eq!(CALLS.load(Ordering::SeqCst), before + 1);
        // 表里回来了、矩形与建窗时相同：Alive，几何不动。
        STATE.store(3, Ordering::SeqCst);
        let mut win = fake_win();
        assert_eq!(win.poll(0, CHECK_PERIOD_NS, rpc_table), Poll::Alive);
        assert_eq!(win.eff(), (0, 117, 800, 483));
        assert_eq!(CALLS.load(Ordering::SeqCst), before + 2);
        // 未到周期、无事件通道：不查表，结论沿用上次。
        assert_eq!(win.poll(0, 2 * CHECK_PERIOD_NS - 1, rpc_table), Poll::Alive);
        assert_eq!(CALLS.load(Ordering::SeqCst), before + 2);
        // 到周期：再查一次。
        assert_eq!(win.poll(0, 2 * CHECK_PERIOD_NS, rpc_table), Poll::Alive);
        assert_eq!(CALLS.load(Ordering::SeqCst), before + 3);
        // 表读失败（假 wmd 答畸形帧）：查不到不杀；周期照常推进。
        assert_eq!(win.poll(0, 3 * CHECK_PERIOD_NS, rpc_garbage), Poll::Alive);
        // 在表但不可见：Hidden（被收起，不是被销掉）；未到下一次周期前续报 Hidden。
        STATE.store(2, Ordering::SeqCst);
        assert_eq!(win.poll(0, 4 * CHECK_PERIOD_NS, rpc_table), Poll::Hidden);
        assert_eq!(win.poll(0, 4 * CHECK_PERIOD_NS + 1, rpc_table), Poll::Hidden, "stay hidden until shown");
        // 回到可见且几何未变：首拍报 Shown，再查报 Alive。
        STATE.store(3, Ordering::SeqCst);
        assert_eq!(win.poll(0, 5 * CHECK_PERIOD_NS, rpc_table), Poll::Shown);
        assert_eq!(win.poll(0, 6 * CHECK_PERIOD_NS, rpc_table), Poll::Alive);
        // 之后矩形变了（运行期系统窗增减）：Moved 带现值，本端几何不改写——
        // 应用建窗后冻结的视口与渲染原点不被表悄悄挪走。
        STATE.store(1, Ordering::SeqCst);
        assert_eq!(win.poll(0, 7 * CHECK_PERIOD_NS, rpc_table), Poll::Moved((5, 2, 3, 4)));
        assert_eq!(win.eff(), (0, 117, 800, 483), "Moved 不改写本端几何");
        // 之后被系统销掉：Gone。
        STATE.store(0, Ordering::SeqCst);
        assert_eq!(win.poll(0, 8 * CHECK_PERIOD_NS, rpc_table), Poll::Gone);
    }

    // —— 返回键分支（经注入的假事件口走到 poll 的事件面与 ACK 帧）——

    /// 假事件口：IN 里排着待收的帧（内容为 `b"ERR"` 的帧 = 通道坏）；OUT 记发出
    /// 过的每一帧。
    struct FakePort {
        inq: Mutex<Vec<Vec<u8>>>,
        out: Mutex<Vec<Vec<u8>>>,
    }

    static FAKE: FakePort = FakePort { inq: Mutex::new(Vec::new()), out: Mutex::new(Vec::new()) };

    impl EvtPort for FakePort {
        fn recv(&self, _evt: Handle, buf: &mut [u8]) -> Result<Option<usize>, ()> {
            let mut q = self.inq.lock().unwrap();
            match q.first().cloned() {
                Some(f) if f == b"ERR" => {
                    q.remove(0);
                    Err(())
                }
                Some(f) => {
                    buf[..f.len()].copy_from_slice(&f);
                    q.remove(0);
                    Ok(Some(f.len()))
                }
                None => Ok(None),
            }
        }

        fn send(&self, _evt: Handle, frame: &[u8]) -> Result<(), ()> {
            self.out.lock().unwrap().push(frame.to_vec());
            Ok(())
        }
    }

    fn fake_port_win() -> AppWin {
        let mut w = fake_win();
        w.evt = 7; // 非零 = 有事件通道
        w.set_port(&FAKE);
        w
    }

    /// 本用例专属的假 wmd（不与 poll_follows_the_window_table 共享静态量——两个用例
    /// 并行跑）：恒答「可见、矩形同建窗时」，计数走 CALLS_B。
    static CALLS_B: AtomicUsize = AtomicUsize::new(0);

    /// 假 wmd 此刻报本窗收起（可见性帧那段用例切换）。
    static HIDDEN_D: AtomicBool = AtomicBool::new(false);
    /// 假 wmd 此刻报一个与建窗时不同的矩形（几何变更与样式变更同一拍的用例切换）。
    static MOVED_D: AtomicBool = AtomicBool::new(false);

    fn rpc_back(_ch: Handle, req: &[u8], _a: &[Handle], rep: &mut [u8; 256], _r: &mut [Handle; 8]) -> (usize, usize) {
        CALLS_B.fetch_add(1, Ordering::SeqCst);
        assert_eq!(req[0], gp::OP_WM_TABLE_GET);
        let mut snap = empty_snapshot();
        snap.count = 1;
        let flags = if HIDDEN_D.load(Ordering::SeqCst) { 0 } else { gp::WM_WIN_F_VISIBLE };
        snap.entries[0] = if MOVED_D.load(Ordering::SeqCst) { geom_entry(5, 2, 3, 4, flags) } else { geom_entry(0, 117, 800, 483, flags) };
        (gp::encode_wm_snapshot_rep(rep, &snap).unwrap(), 0)
    }

    #[test]
    fn poll_back_acks_exactly_once_then_reports_back() {
        FAKE.inq.lock().unwrap().clear();
        FAKE.out.lock().unwrap().clear();
        let mut b = [0u8; 4];
        gp::encode_wm_evt_back(&mut b, 5);
        let mut t = [0u8; 5];
        gp::encode_wm_evt_table(&mut t, 9);
        // 通道里只有一帧 BACK：poll 报 Back，且恰发出一帧 1 字节 0x92；不查表。
        FAKE.inq.lock().unwrap().push(b.to_vec());
        let mut win = fake_port_win();
        let before = CALLS_B.load(Ordering::SeqCst);
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Back);
        let out = FAKE.out.lock().unwrap().clone();
        assert_eq!(out.len(), 1, "ACK 恰发一次");
        assert_eq!(out[0], [gp::WM_EVT_BACK_ACK], "ACK 帧 = 1 字节 0x92");
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before, "返回键分支不查表、不阻塞");
        // BACK 之前夹着 TABLE 帧：TABLE 只置「该查了」，BACK 仍先答——不查表。
        FAKE.inq.lock().unwrap().push(t.to_vec());
        FAKE.inq.lock().unwrap().push(b.to_vec());
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Back);
        assert_eq!(FAKE.out.lock().unwrap().len(), 2);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before);
        // 只有 TABLE 帧：排空后查表一次（Alive——矩形同建窗时）；无 BACK 不发 ACK。
        FAKE.inq.lock().unwrap().push(t.to_vec());
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Alive);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before + 1);
        assert_eq!(FAKE.out.lock().unwrap().len(), 2, "无 BACK 不发 ACK");
        // 可见性帧（收起 / 露出——卡片多任务）：与 TABLE 帧一样触发查表，不发 ACK。
        let mut v = [0u8; 4];
        gp::encode_wm_evt_vis(&mut v, 5, gp::WM_VIS_HIDE);
        FAKE.inq.lock().unwrap().push(v.to_vec());
        HIDDEN_D.store(true, Ordering::SeqCst);
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Hidden);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before + 2);
        // 没有新帧、未到周期：续报 Hidden，不查表。
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Hidden);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before + 2, "收起期间无触发不查表");
        gp::encode_wm_evt_vis(&mut v, 5, gp::WM_VIS_SHOW);
        FAKE.inq.lock().unwrap().push(v.to_vec());
        HIDDEN_D.store(false, Ordering::SeqCst);
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Shown);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before + 3);
        assert_eq!(FAKE.out.lock().unwrap().len(), 2, "可见性帧不发 ACK");
        // 通道坏：弃用事件面（evt 置 0）、转一次查表；之后不再碰事件口。
        FAKE.inq.lock().unwrap().push(b"ERR".to_vec());
        let mut win = fake_port_win();
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Alive);
        assert_eq!(win.evt(), 0);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before + 4);
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Alive);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before + 4, "evt 已置 0：无事件面、未到周期不查");
        assert_eq!(FAKE.out.lock().unwrap().len(), 2);
        // 无通道窗：没有事件面，ACK 面为空；只剩周期查表。
        let mut nchan = fake_win();
        assert_eq!(nchan.poll(0, 0, rpc_back), Poll::Alive, "未到周期不查表");
        assert_eq!(FAKE.out.lock().unwrap().len(), 2);
        // Style and scroll-to-top: no table lookup, each reported once in place of the steady
        // result (style first), then back to Alive.
        let mut win = fake_port_win();
        let before = CALLS_B.load(Ordering::SeqCst);
        let mut st = [0u8; 16];
        let n = gp::encode_wm_evt_style(&mut st, &TEST_STYLE).unwrap();
        FAKE.inq.lock().unwrap().push(st[..n].to_vec());
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Style(TEST_STYLE));
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before, "a style event does not look the table up");
        assert_eq!(win.style(), TEST_STYLE);
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Alive, "reported exactly once");
        let mut top = [0u8; 4];
        gp::encode_wm_evt_scroll_top(&mut top, 5);
        FAKE.inq.lock().unwrap().push(st[..n].to_vec());
        FAKE.inq.lock().unwrap().push(top.to_vec());
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Style(TEST_STYLE), "style is reported before scroll-to-top");
        assert_eq!(win.poll(0, 0, rpc_back), Poll::ScrollTop);
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Alive);
        assert_eq!(CALLS_B.load(Ordering::SeqCst), before);
        // A malformed style frame is dropped: nothing is reported, the style is untouched.
        FAKE.inq.lock().unwrap().push(st[..n - 1].to_vec());
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Alive);
        assert_eq!(win.style(), TEST_STYLE);
        // While hidden a pending style is still reported (in place of the repeated Hidden), once.
        HIDDEN_D.store(true, Ordering::SeqCst);
        gp::encode_wm_evt_vis(&mut v, 5, gp::WM_VIS_HIDE);
        FAKE.inq.lock().unwrap().push(v.to_vec());
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Hidden);
        FAKE.inq.lock().unwrap().push(st[..n].to_vec());
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Style(TEST_STYLE));
        assert_eq!(win.poll(0, 0, rpc_back), Poll::Hidden);
        HIDDEN_D.store(false, Ordering::SeqCst);
        assert_eq!(FAKE.out.lock().unwrap().len(), 2, "none of these sends an ACK");
        // A style event and a moved rectangle in the same poll: the style is reported first (once), Moved on the
        // next poll — the geometry change does not swallow the notification.
        FAKE.inq.lock().unwrap().push(st[..n].to_vec());
        MOVED_D.store(true, Ordering::SeqCst);
        assert_eq!(win.poll(0, CHECK_PERIOD_NS, rpc_back), Poll::Style(TEST_STYLE));
        assert_eq!(win.poll(0, 2 * CHECK_PERIOD_NS, rpc_back), Poll::Moved((5, 2, 3, 4)));
        assert_eq!(win.eff(), (0, 117, 800, 483), "Moved does not rewrite the local geometry");
        MOVED_D.store(false, Ordering::SeqCst);
        // 返回键被应用在应用内消费：回一帧 BACK_HANDLED（与应答帧不同号）；没有事件通道的窗发不出。
        let n_out = FAKE.out.lock().unwrap().len();
        assert!(win.back_handled());
        {
            let out = FAKE.out.lock().unwrap();
            assert_eq!(out.len(), n_out + 1);
            assert_eq!(out[n_out].as_slice(), [gp::WM_EVT_BACK_HANDLED]);
        }
        let mut nchan = fake_win();
        assert!(!nchan.back_handled(), "no event channel: nothing to send");
    }

    #[test]
    fn create_takes_geometry_from_table_once() {
        CREAT_H.store(483, Ordering::SeqCst);
        let win = AppWin::create(0, 800, 600, 0, rpc_create).unwrap();
        assert_eq!(win.wid(), 5);
        assert_eq!(win.evt(), 0);
        assert_eq!(win.eff(), (0, 117, 800, 483));
        // The style is read once at create; the display spec takes its density.
        assert_eq!(win.style(), TEST_STYLE);
        assert_eq!(win.display_spec(), gp::display_spec_at(800, 600, gp::Density::new(18, 5)));
        assert_eq!(win.density(), gp::Density::new(18, 5));
        // 表里矩形越出显示：BadGeom（建窗即拒——不让应用带着越界几何去排版）。
        CREAT_H.store(900, Ordering::SeqCst);
        assert!(matches!(AppWin::create(0, 800, 600, 0, rpc_create), Err(WinErr::BadGeom)));
    }

    #[test]
    fn win_methods_expose_geometry() {
        let win = fake_win();
        assert_eq!(win.wid(), 5);
        assert_eq!(win.surface_id(), 5);
        assert_eq!(win.eff(), (0, 117, 800, 483));
        assert_eq!(win.viewport(), (800, 483));
        assert_eq!(win.disp(), (800, 600));
        assert_eq!(win.fb_offset(3200), 117 * 3200);
        assert_eq!(win.full_rect(), gp::Rect { x: 0, y: 117, w: 800, h: 483 });
        assert_eq!(win.display_spec(), gp::display_spec(800, 600), "the default style carries the base density");
        let src = [gp::Rect { x: 1, y: 2, w: 3, h: 4 }];
        let mut out = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX];
        assert_eq!(win.to_screen(&src, 1, &mut out), 1);
        assert_eq!(out[0], gp::Rect { x: 1, y: 119, w: 3, h: 4 });
        assert_eq!(win.evt(), 0);
    }

    static FAKE2: FakePort = FakePort { inq: Mutex::new(Vec::new()), out: Mutex::new(Vec::new()) };
    static CALLS2: AtomicUsize = AtomicUsize::new(0);
    static MODE2: AtomicUsize = AtomicUsize::new(0); // 0 = visible same, 1 = hidden, 2 = visible moved

    fn rpc_pending(_ch: Handle, req: &[u8], _a: &[Handle], rep: &mut [u8; 256], _r: &mut [Handle; 8]) -> (usize, usize) {
        CALLS2.fetch_add(1, Ordering::SeqCst);
        assert_eq!(req[0], gp::OP_WM_TABLE_GET);
        let mut snap = empty_snapshot();
        snap.count = 1;
        snap.entries[0] = match MODE2.load(Ordering::SeqCst) {
            1 => geom_entry(0, 117, 800, 483, 0),
            2 => geom_entry(5, 2, 3, 4, gp::WM_WIN_F_VISIBLE),
            _ => geom_entry(0, 117, 800, 483, gp::WM_WIN_F_VISIBLE),
        };
        (gp::encode_wm_snapshot_rep(rep, &snap).unwrap(), 0)
    }

    #[test]
    fn poll_preserves_table_dirty_across_back_and_deferred_moved() {
        let mut b = [0u8; 4];
        gp::encode_wm_evt_back(&mut b, 5);
        let mut t = [0u8; 5];
        gp::encode_wm_evt_table(&mut t, 9);
        let mut v = [0u8; 4];
        gp::encode_wm_evt_vis(&mut v, 5, gp::WM_VIS_HIDE);
        let mut st = [0u8; 16];
        let st_n = gp::encode_wm_evt_style(&mut st, &TEST_STYLE).unwrap();
        let mut top = [0u8; 4];
        gp::encode_wm_evt_scroll_top(&mut top, 5);

        // 1. Table/Vis drained together with Back: Back still returns immediately without RPC,
        //    and the very next poll (16ms later, < CHECK_PERIOD_NS) performs the deferred lookup.
        FAKE2.inq.lock().unwrap().clear();
        FAKE2.out.lock().unwrap().clear();
        CALLS2.store(0, Ordering::SeqCst);
        MODE2.store(1, Ordering::SeqCst);
        FAKE2.inq.lock().unwrap().push(v.to_vec());
        FAKE2.inq.lock().unwrap().push(b.to_vec());
        let mut win = fake_win();
        win.evt = 7;
        win.set_port(&FAKE2);
        assert_eq!(win.poll(0, 0, rpc_pending), Poll::Back);
        assert_eq!(CALLS2.load(Ordering::SeqCst), 0, "Back branch must not call table_lookup");
        assert_eq!(win.poll(0, 16_000_000, rpc_pending), Poll::Hidden, "deferred vis lookup runs on next poll");
        assert_eq!(CALLS2.load(Ordering::SeqCst), 1, "table_lookup ran once");
        assert_eq!(win.poll(0, 32_000_000, rpc_pending), Poll::Hidden, "stays hidden with no extra RPC");
        assert_eq!(CALLS2.load(Ordering::SeqCst), 1, "table_dirty cleared after lookup");

        // 2. Back followed by channel error in same drain: next poll (< CHECK_PERIOD_NS) still checks table.
        FAKE2.inq.lock().unwrap().clear();
        CALLS2.store(0, Ordering::SeqCst);
        MODE2.store(1, Ordering::SeqCst);
        FAKE2.inq.lock().unwrap().push(b.to_vec());
        FAKE2.inq.lock().unwrap().push(b"ERR".to_vec());
        let mut win = fake_win();
        win.evt = 7;
        win.set_port(&FAKE2);
        assert_eq!(win.poll(0, 0, rpc_pending), Poll::Back);
        assert_eq!(win.evt(), 0, "broken event channel was retired");
        assert_eq!(CALLS2.load(Ordering::SeqCst), 0, "Back still skips table_lookup");
        assert_eq!(win.poll(0, 16_000_000, rpc_pending), Poll::Hidden, "channel-error lookup runs on next poll");
        assert_eq!(CALLS2.load(Ordering::SeqCst), 1);

        // 3. Moved deferred by pending Style + ScrollTop: reports Style, then ScrollTop,
        //    then Moved on the immediate next poll (< CHECK_PERIOD_NS), not 1s later.
        FAKE2.inq.lock().unwrap().clear();
        CALLS2.store(0, Ordering::SeqCst);
        MODE2.store(2, Ordering::SeqCst);
        FAKE2.inq.lock().unwrap().push(t.to_vec());
        FAKE2.inq.lock().unwrap().push(st[..st_n].to_vec());
        FAKE2.inq.lock().unwrap().push(top.to_vec());
        let mut win = fake_win();
        win.evt = 7;
        win.hidden = true; // also verifies hidden window does not stick in Hidden after Moved+Style
        win.set_port(&FAKE2);
        assert_eq!(win.poll(0, 100_000_000, rpc_pending), Poll::Style(TEST_STYLE));
        assert_eq!(win.poll(0, 116_000_000, rpc_pending), Poll::ScrollTop);
        assert_eq!(
            win.poll(0, 132_000_000, rpc_pending),
            Poll::Moved((5, 2, 3, 4)),
            "Moved must surface on immediate next poll, not wait CHECK_PERIOD_NS"
        );
    }
}
