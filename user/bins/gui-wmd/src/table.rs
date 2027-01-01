//! 权威窗口表（GUI-5 §3 #5 + 波3 焦点/返回路由/事件通道）——静态定容
//! （guifbd `Srv` 先例：无堆分配、无生长面）。服务状态六件：
//!
//! - **entries**：三层窗（APP/SYSTEM/SERVICE——波3 收宽 layer=2）+ Z 序 +
//!   parent/group 缝 + 单焦点 + **属主事件通道**（波3：CREATE 应答随行
//!   gift 通道端，表项记属主；DESTROY 关联关闭）；表项携**有效几何**
//!   （AVOID_SYS 避让推导后——wire 回显面），申请几何不回显但内部在案
//!   （重推导需要申请值，Q10 wire 语义钉板）。
//! - **version**：`(epoch u8 << 24) | counter u24`，counter ∈ 1..=0xFFFFFF
//!   跳 0 → **恒 ≥1**（空表初始化即 version≥1——冷启动 WAIT(0) 恒立即
//!   答）；epoch = 启动 CNTVCT 派生 u8（无持久化下唯一跨启动区分源——
//!   新 wmd 纪元的 version 与前世不可比，inputd 超龄 WAIT(0) 重探测
//!   兜底闭环，Q11-③）。
//! - **parked**：单车位 TABLE_WAIT（应答通道 + 其 last_seen）。**单车位
//!   语义钉死（R2 备注⑦）：后到 WAIT 现答现快照并覆盖 parked 不排队**
//!   ——位移者立即以现快照应答（防悬挂）。**波3 立法（波3设计 §9）：
//!   TABLE_WAIT 冻结、零新增驻留者**——表跟随一律走事件通道通知
//!   （WM_EVENT_TABLE）+ TABLE_GET 快照；inputd 推送面（push_srv）仍是
//!   唯一合法驻留者，新鲜度窗口（一次中继时长）接受为 v1 语义。
//! - **pending_back**：波3 返回路由兜底单槽（目标窗 + 截止时刻 + 已否
//!   ACK，§3 R2）——OP_WM_BACK 向焦点窗属主投递 WM_EVENT_BACK 后武装；
//!   **未应答**的槽被任何表变更解除（客户端以表变更自证存活），500ms 到点
//!   wmd 兜底 DESTROY（表序内建 refocus 回最末可见窗）。**已应答**的槽
//!   （[`WMD_BACK_ACKED_NS`]，GUI 根修第二轮后半 SV-3）不清：BACK_ACK 把期限
//!   延到 2 秒（重复 ACK 不延长），不再被无关的表变更解除——期限内窗还在
//!   （属主应答后挂住）就由兜底销窗，窗没了才清。单槽语义同 parked：后到
//!   覆盖重臂不排队（位移者已收事件，兜底网只剩新槽——旧窗 ACK 迟到按 wid
//!   失配忽略）。
//! - **subs**：无窗订阅者事件通道（OP_WM_SUBSCRIBE——guifbd 表快照
//!   「通知驱动 + 异步拉取」面，波3设计 §4）；与属主通道同收表变更
//!   广播。静态定容帽 [`WM_EVT_SUBS_MAX`]。订阅者通道 = 表跟随 RPC
//!   面（TABLE_GET 即答；TABLE_WAIT 冻结律不动——即答非驻留）。**槽跟着
//!   订阅它的通道走**（GUI 根修第二轮后半 SV-5）：每槽记下订阅请求的到
//!   达通道（[`WmTable::subscribe`]），到达通道是 apps 表里的 app 通道
//!   时，该通道 DETACH 或病态死亡对账时一并关掉摘除——启动器每死一次
//!   不再永久占一个槽；经控制通道（wm_srv）订阅的常驻者（guifbd）不受
//!   影响。
//! - **apps**：per-app wm 通道表（K1 I1——0x69 attach 随行迁入的对端
//!   srv 端，`[Handle; WM_APPS_MAX]` + `apps_n`，subs 同形定容）。每 app
//!   独占一条通道 = 共享 dup 单 FIFO 应答互截缺陷的结构性解（应答参数化
//!   回来源通道——on_wm 的 ch 本就是逐请求绑定）。恰 1 随行的执法在
//!   on_wm 分发层（零随行门之前——0x69 是 wm 域唯一合法随行 op）；ack
//!   （1B ST_OK + 随行自持柄 TRANSFER 别名）/ 帽满 ST_FULL 皆经新通道回。
//!   轮询段 recv 错码 ≠ EAGAIN = close+保序摘表（坏客户端不杀服务——
//!   subs Dead 摘除同律）；DETACH 0x6A 表内寻位 close+摘除（u32 失配时
//!   到达通道命中兜底——I2 消费面的「注销帧走 app 通道自身」形态）。
//!   两条死亡对账路（DETACH 摘表 / 轮询段 Dead）随行**僵尸窗销毁**：表项
//!   记属主来源通道（[`Win::owner`] = CREATE 到达通道），属主通道拆除时
//!   名下全部窗口直接销毁（[`WmTable::destroy_owned`]——强杀/崩溃 app
//!   的窗不滞留占 WM_WINDOWS_MAX 槽、不滞焦；refocus+bump 广播现成面）。
//! - **有效几何不变量式避让**：任何 CREATE/DESTROY/SET（含系统层窗
//!   变更）触发受影响表项重算 O(N)（N≤15 零成本）——AVOID_SYS 旗标窗
//!   对 layer=SYSTEM **可见**窗求差集写有效几何（**SERVICE 不挖坑**——
//!   波3设计 §5 裁决：软键盘暂态压顶，避让反致 APP 窗反复重排；层序
//!   SERVICE>SYSTEM>APP 由 hit-test layer 降序天然覆盖）；单矩形保形
//!   裁剪（四条剩余带取面积最大者：状态栏顶条 → 应用窗自顶收缩；
//!   全覆盖 → w/h=0 恒不中）。
//!
//! I/O 全走 [`Port`] 缝（host 单测 mock 客户端面）；错误码面：id/parent
//! 无效 ST_NOENT、表满 ST_FULL、野值已在 wire 层拒（guiproto parse 域
//! 执法——本表不做第二解析器）。

use crate::{AppRecv, Port, SendEvtStatus};
use berry_guiproto as gp;
use berry_sys::Handle;

/// 无窗订阅者事件通道帽（静态定容纪律——guifbd 面实测 1 路，4 路 = 测试
/// 与防御余量；满即 ST_FULL）。
pub const WM_EVT_SUBS_MAX: usize = 4;

/// per-app wm 通道帽（K1 I1——静态定容纪律同 subs；桌面场实测 launcher
/// 常驻 1 + 并发 [ui] app ≤ APP_SPAWN_LIVE_MAX=6（2026-12-04 起四提到六）
/// = 7，8 = 余量帽；满即 ST_FULL 经新通道回 + 随行柄关收）。
pub const WM_APPS_MAX: usize = 8;

/// 返回键兜底帽：WM_EVT_BACK 投递后无 BACK_ACK 且无表变更的容忍窗
/// （波3设计 §3 R2——500ms 单槽软定时，进 serve 循环零新增线程）。
pub const WMD_BACK_FALLBACK_NS: u64 = 500 * 1_000_000;

/// 属主应答 BACK_ACK 之后的第二道看门狗期限（GUI 根修第二轮后半 SV-3）：
/// 应答不清槽，期限延到这么长；到点窗还在 = 属主应答后挂住，由兜底销窗。
/// 比首道期限长（应用应答后要销窗、发 EOF、退出——berry-appwin 现形是毫秒级，
/// 2 秒留给慢靴与连续出帧的应用收尾）。
pub const WMD_BACK_ACKED_NS: u64 = 2_000 * 1_000_000;

/// 返回兜底槽：目标窗、截止时刻、属主是否已回 BACK_ACK（见 [`WmTable::pending_back`]）。
#[derive(Clone, Copy)]
struct BackSlot {
    wid: u16,
    deadline: u64,
    /// 属主已回 BACK_ACK（SV-3）：期限已延到 [`WMD_BACK_ACKED_NS`]，且不被
    /// 无关的表变更解除——只有目标窗没了才清；期限内在表即兜底销窗。
    acked: bool,
}

/// 建窗行帽（每靴只打前这么多枚建窗——开机自检件与桌面三窗之后，留给应用
/// 的足够看一轮八个应用）。
pub const WMD_TRACE_CREATE_MAX: u32 = 64;
/// 销窗行帽（每靴；建窗有帽、销窗随建窗而来，帽放宽到四倍）。
pub const WMD_TRACE_DESTROY_MAX: u32 = 256;

/// 十进制无符号追加写（诊断行组装用；返回新长度）。`line` 余量由调用方
/// 的定容保证（id/几何各 ≤ 5 位十进制，帽 72 字节够用）。
fn push_dec(line: &mut [u8], mut len: usize, mut v: u64) -> usize {
    let mut tmp = [0u8; 20];
    let mut t = 0usize;
    loop {
        tmp[t] = b'0' + (v % 10) as u8;
        t += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    for i in 0..t {
        if len < line.len() {
            line[len] = tmp[t - 1 - i];
            len += 1;
        }
    }
    len
}

/// 内部窗口项：申请几何（推导源）+ 有效几何（wire 回显面）分域携带——
/// 表项只回显有效几何，重推导需要申请值在案。`evt` = 属主事件通道
/// （wmd 侧端；None = 旧式/降级无通道窗——BACK 兜底直接 DESTROY）。
#[derive(Clone, Copy)]
struct Win {
    id: u16,
    parent: u16,
    group: u8,
    /// 申请几何（客户端 CREATE/SET 原值——有效几何的推导输入）。
    req: (u16, u16, u16, u16),
    /// 有效几何（避让推导产物——快照回显面）。
    eff: (u16, u16, u16, u16),
    layer: u8,
    z: u8,
    vis: bool,
    avoid_sys: bool,
    /// 铺到边能力（`WM_CREATE_F_EDGE_TO_EDGE`；与 `avoid_sys` 互斥）。
    edge_to_edge: bool,
    /// 系统栏墨色位域（[`gp::WM_BAR_F_STATUS_DARK_INK`]/[`gp::WM_BAR_F_NAV_DARK_INK`]）。
    bar_flags: u8,
    /// 属主事件通道（wmd 侧端）——CREATE 建联、DESTROY 关联关闭（波3 §3）。
    evt: Option<Handle>,
    /// 属主来源通道（僵尸窗刀）：CREATE 到达通道（wm_srv 或 apps 表内
    /// app 通道）——app 通道死亡对账（DETACH 摘表 / 轮询段 Dead）时按此
    /// 销毁该属主名下全部窗口；wm_srv 窗恒不触发（boot 定值柄不在
    /// apps 表，其死亡面 = wmd 整体重启链，不归本对账）。
    owner: Handle,
    /// 桌面壳自有窗（GUI 根修契约 C3）：经 [`gp::WM_ROLE_SHELL`] 角色通道
    /// 建的窗——快照回显 [`gp::WM_WIN_F_DESKTOP`]，前台真值与单可见执法
    /// 都排除它。
    desk: bool,
    /// 待发的可见性事件（GUI 根修第二轮）：`notify_vis` 非阻塞 send 遇通道
    /// 满时记下最新 vis 值，`sweep_evt` 每轮重试到发出为止（只记最新值——
    /// HIDE 后又 SHOW 只需补发 SHOW）。`None` = 无欠账。
    vis_pending: Option<u8>,
    /// 最近一帧缓冲的只读 VMO 副本（2026-12-03 卡片多任务）：SUBMIT 中继前捕获，
    /// 窗销毁或换帧时关掉，桌面壳经 OP_WM_SNAPSHOT 取只读副本画缩略图。
    frame_vmo: Option<Handle>,
}

/// 单矩形裁剪：C 减 S（半开矩形），保形取四条剩余带面积最大者（并列取
/// 序靠前——确定性）；空交 = C 原样。u32 中间量（u16+u16 越界面）；结果
/// ⊆ C ⊆ u16 值域，收窄回写安全。
/// G5 刀 2a：分屏几何——竖切 SplitV = 左右、横切 SplitH = 上下。
/// `n == 0` 空、`n == 1` 整屏（单窗不切——分屏是两窗的事）、`n >= 2` 两半（第三扇起不参与）。
/// 中缝 `SPLIT_GAP` 让两窗不贴死——刀 2b 手势拖动时它是分隔线。
pub const SPLIT_GAP: u32 = 4;

pub fn split_rects(layout: gp::WmLayout, disp: (u32, u32), n: usize) -> [Option<(u16, u16, u16, u16)>; 2] {
    let (dw, dh) = (disp.0.max(1), disp.1.max(1));
    let pack = |x: u32, y: u32, w: u32, h: u32| Some((x as u16, y as u16, w as u16, h as u16));
    if n == 0 {
        return [None, None];
    }
    if n == 1 {
        return [pack(0, 0, dw, dh), None];
    }
    match layout {
        gp::WmLayout::SplitV => {
            let g = SPLIT_GAP.min(dw.saturating_sub(1));
            let half = (dw - g) / 2;
            [pack(0, 0, half, dh), pack(half + g, 0, dw - half - g, dh)]
        }
        gp::WmLayout::SplitH => {
            let g = SPLIT_GAP.min(dh.saturating_sub(1));
            let half = (dh - g) / 2;
            [pack(0, 0, dw, half), pack(0, half + g, dw, dh - half - g)]
        }
        gp::WmLayout::Fullscreen | gp::WmLayout::Free => [pack(0, 0, dw, dh), None],
    }
}

/// 折叠姿态下的分屏矩形（屏坐标）：
/// - 展平 / 无铰链 → 同 [`split_rects`]（铰链只是缝）；
/// - 合上 → 无布局（内屏藏起）；
/// - 半开 → 两半各自是可用区：**两窗各占一半**（缝就是铰链带，不再是 `SPLIT_GAP`）；单窗落**较宽的一半**
///   （相等取左）；贴边只剩一半时退回该半内按 `layout` 再切。
pub fn split_rects_panes(
    layout: gp::WmLayout,
    screen: (u32, u32),
    hinge: &gp::Hinge,
    n: usize,
) -> [Option<(u16, u16, u16, u16)>; 2] {
    if n == 0 {
        return [None, None];
    }
    match gp::fold_posture(hinge) {
        gp::FoldPosture::Flat => return split_rects(layout, screen, n),
        gp::FoldPosture::Closed => return [None, None],
        gp::FoldPosture::Half => {}
    }
    let Some((a, b)) = gp::half_panes(screen.0.min(u16::MAX as u32) as u16, screen.1.min(u16::MAX as u32) as u16, hinge) else {
        return split_rects(layout, screen, n);
    };
    let rect = |p: gp::Pane| (p.x, p.y, p.w, p.h);
    let wider = match (a, b) {
        (Some(x), Some(y)) => Some(if y.w > x.w || (y.h > x.h && y.w == x.w) { y } else { x }),
        (Some(x), None) | (None, Some(x)) => Some(x),
        (None, None) => None,
    };
    match n {
        1 => [wider.map(rect), None],
        _ => match (a, b) {
            (Some(x), Some(y)) => [Some(rect(x)), Some(rect(y))],
            (Some(x), None) | (None, Some(x)) => {
                // 只剩一半：两窗在这一半里按 layout 再切（偏移到屏坐标）。
                let inner = split_rects(layout, (u32::from(x.w), u32::from(x.h)), n);
                [inner[0], inner[1]].map(|r| r.map(|(rx, ry, rw, rh)| (rx + x.x, ry + x.y, rw, rh)))
            }
            (None, None) => [None, None],
        },
    }
}

fn clip_rect(c: (u32, u32, u32, u32), s: (u32, u32, u32, u32)) -> (u32, u32, u32, u32) {
    let (x, y, w, h) = c;
    let (sx, sy, sw, sh) = s;
    let ix0 = x.max(sx);
    let iy0 = y.max(sy);
    let ix1 = (x + w).min(sx + sw);
    let iy1 = (y + h).min(sy + sh);
    if ix0 >= ix1 || iy0 >= iy1 {
        return c; // 空交——不挖坑
    }
    // 四条剩余带（top/bottom/left/right；面积 0 带合法——全覆盖兜底）。
    let bands = [
        (x, y, w, iy0 - y),
        (x, iy1, w, y + h - iy1),
        (x, y, ix0 - x, h),
        (ix1, y, x + w - ix1, h),
    ];
    let mut best = bands[0];
    let mut best_area = bands[0].2 * bands[0].3;
    for &b in &bands[1..] {
        let area = b.2 * b.3;
        if area > best_area {
            best = b;
            best_area = area;
        }
    }
    best
}

/// apps 轮询段命中帧（K1 I1）：`ch` = 来源 app 通道（应答参数化回它——
/// on_wm 同分派）；`msg[..n]` = 帧字节、`hs[..nh]` = 随行 handle（中继域
/// 帧可随行 VMO——wm 域帧恒 0）。
pub struct AppFrame {
    /// 来源 app 通道（wmd 自持端）。
    pub ch: Handle,
    /// 帧字节（CHAN_MSG_MAX=256 单帧窗）。
    pub msg: [u8; 256],
    /// 帧长。
    pub n: usize,
    /// 随行 handle（CHAN_HND_MAX=8 窗）。
    pub hs: [Handle; 8],
    /// 随行数。
    pub nh: usize,
}

pub struct WmTable {
    wins: [Win; gp::WM_WINDOWS_MAX],
    count: usize,
    focus: Option<u16>,
    version: u32,
    next_id: u16,
    /// 单车位 TABLE_WAIT（应答通道 + 其 last_seen）——波3 冻结面（见模块注）。
    parked: Option<(Handle, u32)>,
    /// 返回路由兜底单槽（目标窗 + 截止时刻 + 已否 ACK）——见模块注。
    pending_back: Option<BackSlot>,
    /// 无窗订阅者事件通道（定容数组，表序稳定）。
    subs: [Handle; WM_EVT_SUBS_MAX],
    subs_n: usize,
    /// 各订阅槽的来源通道（与 `subs` 同序同生命周期——订阅请求的到达通道；
    /// SV-5：该通道从 apps 表拆除时槽一并摘除）。
    subs_owner: [Handle; WM_EVT_SUBS_MAX],
    /// per-app wm 通道（K1 I1——attach 随行迁入的对端 srv 端；定容数组，
    /// 表序稳定 = 建联序，wait 集拼装/轮询段确定性面）。
    apps: [Handle; WM_APPS_MAX],
    apps_n: usize,
    /// 各 app 通道的挂接角色（[`gp::WM_ROLE_APP`]/[`gp::WM_ROLE_SHELL`]——与
    /// `apps` 同序同生命周期；GUI 根修契约 C3：桌面壳的窗由它认出）。
    apps_role: [u8; WM_APPS_MAX],
    /// 各 app 通道的会话号（wmd 签发、跳 0——控制面 [`gp::OP_WM_SESSION`] 的
    /// 寻址键；与 `apps` 同序同生命周期）。
    apps_sid: [u16; WM_APPS_MAX],
    /// 下一枚会话号（单调回绕跳 0，在册者跳过——帽 8 恒可解）。
    next_sid: u16,
    /// 控制通道（serve 循环的 wm_srv 端——svcmgr 的 dup 源）：只许在它上
    /// 受理的 wm 域 op 见 [`gp::wm_op_control_only`]（GUI 根修第二轮）。未设
    /// （host 测试缺省）= 不设门。
    ctl: Option<Handle>,
    /// 建窗行已打次数（帽 [`WMD_TRACE_CREATE_MAX`]——每靴只打前若干次）。
    trace_creates: u32,
    /// 销窗行已打次数（帽 [`WMD_TRACE_DESTROY_MAX`]）。
    trace_destroys: u32,
    disp_w: u16,
    disp_h: u16,
    /// 由可见 SYSTEM 层窗实时推导的四边安全区（[`recompute`] 维护，单源）。
    insets: gp::WmInsets,
    /// 界面样式（主题档、显示密度、字号比例、圆角系数；[`gp::OP_WM_STYLE`] 设置，全体图形进程共用）。
    style: gp::WmStyle,
    /// G5 刀 1：窗口布局形态——刀 1 恒 `Fullscreen`（SET 其他值 ST_BAD；GET 恒 Fullscreen）。
    layout: gp::WmLayout,
}

impl WmTable {
    /// 空表初始化：version = 新纪元 counter 1（恒 ≥1）；epoch = 启动
    /// 时刻（`boot_ns`——单调钟现值由调用方注入，Port 缝外的唯一时间
    /// 入参）派生 u8。
    pub fn new(disp_w: u16, disp_h: u16, boot_ns: u64) -> Self {
        Self::new_with_shell(disp_w, disp_h, boot_ns, 0)
    }

    /// 带形态的构造（G5 3b-2 刀 c）：`shell` = 内核 `ShellKind`（0 未声明）→ 缺省布局
    /// `gp::default_wm_layout_for`。`new` = shell 0（Fullscreen，零漂移）。
    pub fn new_with_shell(disp_w: u16, disp_h: u16, boot_ns: u64, shell: u8) -> Self {
        let epoch = (boot_ns & 0xFF) as u8;
        let blank = Win {
            id: 0,
            parent: 0,
            group: 0,
            req: (0, 0, 0, 0),
            eff: (0, 0, 0, 0),
            layer: gp::WM_LAYER_APP,
            z: 0,
            vis: false,
            avoid_sys: false,
            edge_to_edge: false,
            bar_flags: 0,
            evt: None,
            owner: 0,
            desk: false,
            vis_pending: None,
            frame_vmo: None,
        };
        WmTable {
            wins: [blank; gp::WM_WINDOWS_MAX],
            count: 0,
            focus: None,
            version: ((epoch as u32) << 24) | 1,
            next_id: 0,
            parked: None,
            pending_back: None,
            subs: [0; WM_EVT_SUBS_MAX],
            subs_n: 0,
            subs_owner: [0; WM_EVT_SUBS_MAX],
            apps: [0; WM_APPS_MAX],
            apps_n: 0,
            apps_role: [gp::WM_ROLE_APP; WM_APPS_MAX],
            apps_sid: [0; WM_APPS_MAX],
            next_sid: 0,
            ctl: None,
            trace_creates: 0,
            trace_destroys: 0,
            disp_w,
            disp_h,
            insets: gp::WM_INSETS_ZERO,
            // 缺省样式：亮色、比例都是 1000、密度随显示尺寸（启动器起机时把设置文件里的值推进来）。
            style: gp::WmStyle::at_density(gp::display_spec(u32::from(disp_w), u32::from(disp_h)).density),
            layout: gp::default_wm_layout_for(shell),
        }
    }

    /// 当前界面样式。
    pub fn style(&self) -> gp::WmStyle {
        self.style
    }

    /// 当前推导出的四边安全区（与 `recompute` 同步维护）。
    /// 喂入铰链姿态（传感器 / 合成器路径；线上形 h 可为 0，消费者按屏算）并立刻重摆：
    /// 展平 → 同 split_rects；半开 → 两窗各占一半；合上 → 不出新布局（窗保持原位，换屏由上游做）。
    pub fn set_hinge(&mut self, h: gp::Hinge) {
        self.insets.hinge = h;
        self.recompute();
    }

    pub fn insets(&self) -> gp::WmInsets {
        self.insets
    }

    /// 登记控制通道（serve 循环起表后调一次）：之后从别的通道到达的控制面
    /// 专属 op 一律 ST_BAD。门按到达通道判、不按发送者判——存量面：开机自检
    /// 件 gfxdemo 持 wm_srv 的裸端（svcmgr 把 wm_cli 原值直递给它，非 dup），
    /// 它发 0x6B/0x6C 照样到达控制通道；本门挡的是「已挂接进 apps 表的 app
    /// 通道」。
    pub fn set_control_channel(&mut self, ch: Handle) {
        self.ctl = Some(ch);
    }

    /// 控制面专属 op 的通道门：`op` 属 [`gp::wm_op_control_only`] 且到达通道
    /// 不是控制通道 = 拒（未登记控制通道时不设门——host 测试缺省形）。
    pub fn control_gate_ok(&self, op: u8, ch: Handle) -> bool {
        !gp::wm_op_control_only(op) || self.ctl.map_or(true, |c| c == ch)
    }

    /// 普通受限应用通道判定（属主检查）：非控制通道且非 `WM_ROLE_SHELL` 时禁止跨属主改删窗口。
    fn is_unprivileged_app(&self, ch: Handle) -> bool {
        if self.ctl == Some(ch) || self.role_of(ch) == gp::WM_ROLE_SHELL {
            return false;
        }
        self.ctl.is_some() || self.apps[..self.apps_n].contains(&ch)
    }

    /// 特权降级检查（与 `control_gate_ok` 同源：ctl 已在位时非 ctl/SHELL 不得建 SYSTEM 窗或改全局样式）。
    fn is_unprivileged_privileged_op(&self, ch: Handle) -> bool {
        self.ctl.is_some() && self.ctl != Some(ch) && self.role_of(ch) != gp::WM_ROLE_SHELL
    }

    /// 是否有欠发的可见性事件（serve 循环据此把 wait 帽夹短——通道排空后
    /// 补发至多迟一个短拍）。
    pub fn has_vis_pending(&self) -> bool {
        self.wins[..self.count].iter().any(|w| w.vis_pending.is_some())
    }

    /// 表变更公共出口：version+1（counter 回绕跳 0——恒 ≥1 不变量）→ 向
    /// 当前 parked 应答全表快照并清空 → 解除返回兜底槽（§3 R2「无表
    /// 变更」条件——客户端以 DESTROY/SET 自证存活；**已收到 BACK_ACK 的槽
    /// 例外**（SV-3）：无关的表变更不解除它，只有目标窗已不在表才清）→
    /// 广播 WM_EVENT_TABLE（尽力而为）。
    fn bump<P: Port>(&mut self, p: &mut P) {
        let counter = (self.version & 0x00FF_FFFF) + 1;
        let counter = if counter > 0x00FF_FFFF { 1 } else { counter };
        self.version = (self.version & 0xFF00_0000) | counter;
        if let Some(sl) = self.pending_back {
            if !sl.acked || self.find(sl.wid).is_none() {
                self.pending_back = None;
            }
        }
        if let Some((ch, _)) = self.parked.take() {
            self.send_snapshot(p, ch);
        }
        self.broadcast_table(p);
    }

    /// 表变更广播（波3 §3）：WM_EVENT_TABLE(version) 非阻塞单发到全部
    /// 属主/订阅者通道——满即丢（真值恒经 TABLE_GET 快照，丢弃至多迟一
    /// 拍）；余错码 = 通道病态 → 关闭拆除（属主降级无通道窗、订阅者摘
    /// 除；内核 v1 无对端死亡检测，错码面实为防御）。
    fn broadcast_table<P: Port>(&mut self, p: &mut P) {
        let mut frame = [0u8; gp::WM_EVT_TABLE_LEN];
        let n = gp::encode_wm_evt_table(&mut frame, self.version);
        self.broadcast_frame(p, &frame[..n]);
    }

    /// 样式变更广播：[`gp::WM_EVT_STYLE`] 走同一条非阻塞广播面（满即丢；真值恒经
    /// [`gp::OP_WM_STYLE`] 查询，丢弃至多迟一拍）。
    fn broadcast_style<P: Port>(&mut self, p: &mut P) {
        let mut frame = [0u8; gp::WM_EVT_STYLE_LEN];
        if let Some(n) = gp::encode_wm_evt_style(&mut frame, &self.style) {
            self.broadcast_frame(p, &frame[..n]);
        }
    }

    /// 事件帧非阻塞单发到全部属主/订阅者通道（表变更与样式变更共用；满即丢；余错码 = 通道
    /// 病态 → 关闭拆除：属主降级无通道窗、订阅者摘除）。
    fn broadcast_frame<P: Port>(&mut self, p: &mut P, frame: &[u8]) {
        for i in 0..self.count {
            let Some(h) = self.wins[i].evt else { continue };
            if p.send_nowait(h, frame) == SendEvtStatus::Dead {
                p.close(h);
                self.wins[i].evt = None;
                self.wins[i].vis_pending = None;
            }
        }
        let mut s = 0;
        while s < self.subs_n {
            let h = self.subs[s];
            if p.send_nowait(h, frame) == SendEvtStatus::Dead {
                p.close(h);
                // 摘除保序（表序稳定——wait 集构造确定性）；来源通道同移。
                for j in s..self.subs_n - 1 {
                    self.subs[j] = self.subs[j + 1];
                    self.subs_owner[j] = self.subs_owner[j + 1];
                }
                self.subs_n -= 1;
                continue;
            }
            s += 1;
        }
    }

    /// 快照现值（有效几何 + 焦点/可见旗标面）。
    fn snapshot(&self) -> gp::WmSnapshot {
        let mut entries = [gp::WmEntry {
            id: 0,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 0,
            h: 0,
            layer: gp::WM_LAYER_APP,
            z: 0,
            flags: 0,
        }; gp::WM_WINDOWS_MAX];
        for i in 0..self.count {
            let win = &self.wins[i];
            let mut flags = 0u8;
            if win.vis {
                flags |= gp::WM_WIN_F_VISIBLE;
            }
            if self.focus == Some(win.id) {
                flags |= gp::WM_WIN_F_FOCUSED;
            }
            if win.desk {
                flags |= gp::WM_WIN_F_DESKTOP;
            }
            if win.edge_to_edge {
                flags |= gp::WM_WIN_F_EDGE_TO_EDGE;
            }
            if win.bar_flags & gp::WM_BAR_F_STATUS_DARK_INK != 0 {
                flags |= gp::WM_WIN_F_STATUS_DARK_INK;
            }
            if win.bar_flags & gp::WM_BAR_F_NAV_DARK_INK != 0 {
                flags |= gp::WM_WIN_F_NAV_DARK_INK;
            }
            entries[i] = gp::WmEntry {
                id: win.id,
                parent: win.parent,
                group: win.group,
                x: win.eff.0,
                y: win.eff.1,
                w: win.eff.2,
                h: win.eff.3,
                layer: win.layer,
                z: win.z,
                flags,
            };
        }
        gp::WmSnapshot {
            layout: self.layout,
            version: self.version,
            disp_w: self.disp_w,
            disp_h: self.disp_h,
            entries,
            count: self.count,
        }
    }

    /// 应答快照（252B ≤ CHAN_MSG_MAX 256 单帧）。
    fn send_snapshot<P: Port>(&self, p: &mut P, ch: Handle) {
        let mut out = [0u8; gp::WM_REP_MAX];
        match gp::encode_wm_snapshot_rep(&mut out, &self.snapshot()) {
            Some(n) => p.send(ch, &out[..n]),
            None => p.fail(), // 表项值域由本表构造保证——防御面
        }
    }

    /// 1B 状态应答（非 OK 烘焙线 + DESTROY/SET/FOCUS/BACK 成功形）。
    fn st_rep<P: Port>(p: &mut P, ch: Handle, st: u8) {
        let mut out = [0u8; 1];
        let n = gp::encode_status_rep(&mut out, st);
        p.send(ch, &out[..n]);
    }

    /// 有效几何重算（不变量式避让）：对每 AVOID_SYS 窗，申请几何依次减
    /// 全部**可见**系统层窗（表序确定性；自窗除外——SYSTEM 层携旗不
    /// 自避；SERVICE 层不挖坑——波3 §5 裁决，覆盖语义）。
    fn recompute(&mut self) {
        // 一次从 req 开始：分区 → 标题栏 → 系统遮挡。后两步只能收缩前一步的
        // 有效矩形，不能重新用 req 覆盖已经选好的半屏；重复重算也不能累计扣减。
        for w in &mut self.wins[..self.count] { w.eff = w.req; }
        //
        // G5 刀 2a：SplitV/SplitH 下，APP 层可见窗（按 z 升序——焦点在前）的前两扇按分屏几何
        // 覆写 eff；第三扇起、SYSTEM 层仍走 req。Fullscreen/Free 不进此分支。
        // 半开的折叠屏：物理上就是两半——不论壳设的 Fullscreen/Free，两扇 APP 各占一半（壳的 Split 设定
        // 只影响展平态与"只剩一半时在该半内怎么切"）。
        let fold_half = gp::fold_posture(&self.insets.hinge) == gp::FoldPosture::Half;
        let split = matches!(self.layout, gp::WmLayout::SplitV | gp::WmLayout::SplitH) || fold_half;
        if split {
            // 槽位优先级：焦点窗（`self.focus`）> z 小 > 表序。两窗时只需保证焦点在前。
            let mut apps: [(usize, u8, bool); gp::WM_WINDOWS_MAX] = [(0, 0, false); gp::WM_WINDOWS_MAX];
            let mut n = 0;
            for i in 0..self.count {
                // Launcher 的桌面窗虽为 APP 层，却是系统背景，不占应用分屏席位。
                if self.wins[i].layer == gp::WM_LAYER_APP && self.wins[i].vis && !self.wins[i].desk {
                    apps[n] = (i, self.wins[i].z, self.focus == Some(self.wins[i].id));
                    n += 1;
                }
            }
            // 只求前两席；多于两窗时也保持焦点、z、表序的确定顺序。无需堆或全排序。
            for slot in 0..n.min(2) {
                let mut best = slot;
                for j in slot + 1..n {
                    let key = |(i, z, focus): (usize, u8, bool)| (!focus, z, i);
                    if key(apps[j]) < key(apps[best]) { best = j; }
                }
                apps.swap(slot, best);
            }
            // 折叠姿态进摆放：Closed 无布局、Half 两半各占、Flat 同 split_rects（默认 HINGE_NONE → 零漂移）。
            let rects = split_rects_panes(self.layout, (self.disp_w as u32, self.disp_h as u32), &self.insets.hinge, n);
            for (k, r) in rects.iter().enumerate() {
                if let Some(r) = r {
                    let (i, _, _) = apps[k];
                    self.wins[i].eff = *r;
                }
            }
        }
        // 标题栏取父窗本次的分区矩形。缓存原像，同一父窗即使挂多条也只让位一次。
        if self.layout == gp::WmLayout::Free {
            let mut parents = [None; gp::WM_WINDOWS_MAX];
            for i in 0..self.count {
                let w = &self.wins[i];
                if w.layer != gp::WM_LAYER_SYSTEM || w.group & gp::WM_SYS_F_TITLEBAR == 0 || !w.vis {
                    continue;
                }
                let Some(pi) = self.find(w.parent) else { continue };
                if self.wins[pi].layer != gp::WM_LAYER_APP || !self.wins[pi].vis { continue; }
                let pr = *parents[pi].get_or_insert(self.wins[pi].eff);
                self.wins[i].eff = (pr.0, pr.1, pr.2, gp::WM_TITLEBAR_H.min(pr.3));
                let h = gp::WM_TITLEBAR_H.min(pr.3.saturating_sub(1));
                self.wins[pi].eff = (pr.0, pr.1.saturating_add(h), pr.2, pr.3.saturating_sub(h));
            }
        }
        for i in 0..self.count {
            if !self.wins[i].avoid_sys {
                continue;
            }
            let (x, y, w, h) = self.wins[i].eff;
            let (mut ex, mut ey, mut ew, mut eh) = (x as u32, y as u32, w as u32, h as u32);
            let my_id = self.wins[i].id;
            for j in 0..self.count {
                let s = &self.wins[j];
                if s.id == my_id
                    || s.layer != gp::WM_LAYER_SYSTEM
                    || !s.vis
                    || (self.layout == gp::WmLayout::Free && s.parent == my_id && s.group & gp::WM_SYS_F_TITLEBAR != 0)
                    || (s.group & 0x03) == gp::WM_SYS_ROLE_OVERLAY
                {
                    continue;
                }
                let (nx, ny, nw, nh) = clip_rect(
                    (ex, ey, ew, eh),
                    (s.eff.0 as u32, s.eff.1 as u32, s.eff.2 as u32, s.eff.3 as u32),
                );
                ex = nx;
                ey = ny;
                ew = nw;
                eh = nh;
            }
            self.wins[i].eff = (ex as u16, ey as u16, ew as u16, eh as u16);
        }
        // 同趟由在场可见 SYSTEM 窗推导四边安全区（保证与 AVOID_SYS 有效矩形逐边
        // 一致）：显式角色优先，group == 0 的老系统窗按贴顶/贴底几何兜底；
        // OVERLAY 角色浮于上方不缩安全区。
        // 铰链是硬件姿态（set_hinge 设），不由系统窗推导——重算安全区时保留它。
        let mut ins = gp::WmInsets { hinge: self.insets.hinge, ..gp::WM_INSETS_ZERO };
        let dh = self.disp_h as u32;
        for j in 0..self.count {
            let s = &self.wins[j];
            if s.layer != gp::WM_LAYER_SYSTEM || !s.vis || s.eff.2 == 0 || s.eff.3 == 0 {
                continue;
            }
            let role = s.group & 0x03;
            let sy = s.eff.1 as u32;
            let sh = s.eff.3 as u32;
            let sy1 = sy.saturating_add(sh).min(dh);
            if role == gp::WM_SYS_ROLE_STATUS
                || (role == gp::WM_SYS_ROLE_NONE && sy == 0 && sh < dh)
            {
                ins.status_top = ins.status_top.max(sy1 as u16);
                ins.src |= gp::INSETS_SRC_STATUS;
            } else if role == gp::WM_SYS_ROLE_NAV
                || (role == gp::WM_SYS_ROLE_NONE && sy > 0 && sy1 >= dh)
            {
                let nav_h = dh.saturating_sub(sy).min(u16::MAX as u32) as u16;
                ins.nav_bottom = ins.nav_bottom.max(nav_h);
                ins.src |= gp::INSETS_SRC_NAV;
            }
        }
        self.insets = ins;
    }

    fn find(&self, id: u16) -> Option<usize> {
        (0..self.count).find(|&i| self.wins[i].id == id)
    }

    /// id 分配（u16 单调回绕；跳 0 哨兵与在册 id——N≤15 恒可解）。
    fn alloc_id(&mut self) -> u16 {
        loop {
            self.next_id = self.next_id.wrapping_add(1);
            if self.next_id != 0 && self.find(self.next_id).is_none() {
                return self.next_id;
            }
        }
    }

    /// 焦点归还：被摘窗若持焦点 → 表序（= 建序）最末可见窗接焦；无可见
    /// 窗 → 无焦点。
    fn refocus_after_removal(&mut self) {
        self.focus = (0..self.count).rev().find(|&i| self.wins[i].vis).map(|i| self.wins[i].id);
    }

    /// app 通道的挂接角色（不在 apps 表 = wm_srv 直达 / 已摘表 → 普通应用）。
    fn role_of(&self, ch: Handle) -> u8 {
        (0..self.apps_n)
            .find(|&i| self.apps[i] == ch)
            .map_or(gp::WM_ROLE_APP, |i| self.apps_role[i])
    }

    /// 会话号分配（u16 单调回绕跳 0 与在册号——帽 8 恒可解）。
    fn alloc_sid(&mut self) -> u16 {
        loop {
            self.next_sid = self.next_sid.wrapping_add(1);
            if self.next_sid != 0 && !self.apps_sid[..self.apps_n].contains(&self.next_sid) {
                return self.next_sid;
            }
        }
    }

    /// app 通道入表公共段（角色 + 会话号随行入账——两条挂接路共用）。
    fn apps_push(&mut self, srv: Handle, role: u8) -> u16 {
        let sid = self.alloc_sid();
        self.apps[self.apps_n] = srv;
        self.apps_role[self.apps_n] = role;
        self.apps_sid[self.apps_n] = sid;
        self.apps_n += 1;
        sid
    }

    /// app 通道摘表公共段（保序前移补位——三张平行表同移；返回被摘端）。
    fn apps_remove(&mut self, i: usize) -> Handle {
        let h = self.apps[i];
        for j in i..self.apps_n - 1 {
            self.apps[j] = self.apps[j + 1];
            self.apps_role[j] = self.apps_role[j + 1];
            self.apps_sid[j] = self.apps_sid[j + 1];
        }
        self.apps_n -= 1;
        h
    }

    /// 可见性事件（wmd → 属主）：[`gp::WM_EVT_VIS`] 非阻塞单发；通道满 =
    /// 记进该窗的待发位（只记最新 vis 值，[`Self::sweep_evt`] 每轮重试——GUI
    /// 根修第二轮：不再满即丢，属主排空通道后补发）；通道病态 = 关闭降级
    /// 无通道窗（表变更广播同律，欠账随之作废）。
    fn notify_vis<P: Port>(&mut self, p: &mut P, i: usize, vis: u8) {
        let Some(h) = self.wins[i].evt else { return };
        let mut frame = [0u8; gp::WM_EVT_VIS_LEN];
        let n = gp::encode_wm_evt_vis(&mut frame, self.wins[i].id, vis);
        match p.send_nowait(h, &frame[..n]) {
            SendEvtStatus::Queued => self.wins[i].vis_pending = None,
            SendEvtStatus::Full => self.wins[i].vis_pending = Some(vis),
            SendEvtStatus::Dead => {
                p.close(h);
                self.wins[i].evt = None;
                self.wins[i].vis_pending = None;
            }
        }
    }

    /// 应用窗判据（前台真值的表内形——[`gp::wm_foreground_app`] 同位）：APP
    /// 层 ∧ 非桌面壳窗。
    fn is_app_win(&self, i: usize) -> bool {
        self.wins[i].layer == gp::WM_LAYER_APP && !self.wins[i].desk
    }

    /// 受管的会话应用窗：应用窗 ∧ 属主是 apps 表在册的通道（挂接过的应用
    /// 会话）。单可见执法只动这一类——wm_srv 直达窗（boot 自验件、未挂接
    /// 的旧式客户端）永不被系统收起，防「角色未标注的桌面窗被新应用窗
    /// 收起」的误伤面。
    fn is_session_app_win(&self, i: usize) -> bool {
        self.is_app_win(i) && (0..self.apps_n).any(|k| self.apps[k] == self.wins[i].owner)
    }

    /// 收起一枚窗（隐藏；持焦则归还——表序最末可见窗接焦 = 桌面壳窗）并
    /// 通知属主。不 bump（调用方合并进同一次表变更）。
    fn hide_win<P: Port>(&mut self, p: &mut P, i: usize) {
        if !self.wins[i].vis {
            return;
        }
        self.wins[i].vis = false;
        if self.focus == Some(self.wins[i].id) {
            self.refocus_after_removal();
        }
        self.notify_vis(p, i, gp::WM_VIS_HIDE);
    }

    /// 露出一枚窗（取消隐藏 + 接焦）并通知属主重画。不 bump。
    fn show_win<P: Port>(&mut self, p: &mut P, i: usize) {
        if !self.wins[i].vis {
            self.wins[i].vis = true;
            self.notify_vis(p, i, gp::WM_VIS_SHOW);
        }
        self.focus = Some(self.wins[i].id);
    }

    /// v1 单可见应用执法（GUI 根修契约）：`keep` 之外一切可见的应用窗收起
    /// （桌面壳窗与系统层窗不动）。调用方随后 bump 一次。
    fn hide_other_apps<P: Port>(&mut self, p: &mut P, keep: u16) {
        for i in 0..self.count {
            if self.wins[i].id != keep && self.is_session_app_win(i) && self.wins[i].vis {
                self.hide_win(p, i);
            }
        }
    }

    /// WM_GETINFO：能力/版本面（disp 自启动③ present GETINFO 缓存）。
    fn getinfo<P: Port>(&self, p: &mut P, ch: Handle) {
        let rep = gp::WmGetinfoRep {
            version_wm: gp::VER_WM,
            windows_max: gp::WM_WINDOWS_MAX as u8,
            disp_w: self.disp_w,
            disp_h: self.disp_h,
        };
        let mut out = [0u8; 12]; // = WM_GETINFO_REP_LEN（guiproto 私有——本地定容）
        let n = gp::encode_wm_getinfo_rep(&mut out, &rep);
        p.send(ch, &out[..n]);
    }

    /// WM_CREATE：parent≠0 须在册（ST_NOENT）；表满 ST_FULL；新窗默认
    /// 可见 + 接焦（CREATE 无 vis 域——显隐走 SET_F_VIS）；AVOID_SYS 旗
    /// 驱动有效几何避让。应答 8B ack(window_id) + 随行属主事件通道端
    /// （波3 §3：CREATE 建联——gift 面随 ack 迁入客户端表）；内核通道
    /// 资源拒绝时降级无通道窗（ack 零随行——BACK 兜底直接 DESTROY，
    /// 返回语义仍正确）。表项记属主来源通道 = 到达 `ch`（僵尸窗刀——
    /// app 通道死亡对账按此销窗）。
    fn create<P: Port>(&mut self, p: &mut P, ch: Handle, req: gp::WmCreateReq) {
        if self.is_unprivileged_privileged_op(ch) && req.layer != gp::WM_LAYER_APP {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        let avoid_sys = req.flags & gp::WM_CREATE_F_AVOID_SYS != 0;
        let edge_to_edge = req.flags & gp::WM_CREATE_F_EDGE_TO_EDGE != 0;
        if avoid_sys && edge_to_edge {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        // 父窗须在册；未受限应用通道（[`Self::is_unprivileged_app`]）的父窗还须是自己
        // 名下的窗——表快照里的 parent 是给读表的人认亲用的，不许挂到别家窗下。
        if req.parent != 0 {
            match self.find(req.parent) {
                None => {
                    Self::st_rep(p, ch, gp::ST_NOENT);
                    return;
                }
                Some(i) if self.is_unprivileged_app(ch) && self.wins[i].owner != ch => {
                    Self::st_rep(p, ch, gp::ST_BAD);
                    return;
                }
                Some(_) => {}
            }
        }
        if self.count >= gp::WM_WINDOWS_MAX {
            Self::st_rep(p, ch, gp::ST_FULL);
            return;
        }
        let id = self.alloc_id();
        let gift = p.channel_create();
        let geom = (req.x, req.y, req.w, req.h);
        let mut bar_flags = 0u8;
        if req.flags & gp::WM_CREATE_F_STATUS_DARK_INK != 0 {
            bar_flags |= gp::WM_BAR_F_STATUS_DARK_INK;
        }
        if req.flags & gp::WM_CREATE_F_NAV_DARK_INK != 0 {
            bar_flags |= gp::WM_BAR_F_NAV_DARK_INK;
        }
        self.wins[self.count] = Win {
            id,
            parent: req.parent,
            group: req.group,
            req: geom,
            eff: geom, // recompute 立即覆写
            layer: req.layer,
            z: 0,
            vis: true,
            avoid_sys,
            edge_to_edge,
            bar_flags,
            evt: gift.map(|(srv, _)| srv),
            owner: ch,
            // 桌面壳窗由挂接角色认出（契约 C3——CREATE 旗标不能自封）。
            desk: self.role_of(ch) == gp::WM_ROLE_SHELL,
            vis_pending: None,
            frame_vmo: None,
        };
        self.count += 1;
        self.focus = Some(id);
        // v1 单可见应用（契约）：新应用窗出现，前一枚可见的应用窗收起——与
        // 本次建窗合并成同一次表变更（bump 在下方恰一次）。只对受管的会话
        // 应用窗执法（见 is_session_app_win）。
        if self.is_session_app_win(self.count - 1) {
            self.hide_other_apps(p, id);
        }
        self.recompute();
        self.bump(p);
        self.trace_create(p, id);
        let mut out = [0u8; 8]; // = WM_CREATE_ACK_LEN（guiproto 私有——本地定容）
        let n = gp::encode_wm_create_ack(&mut out, id);
        match gift {
            Some((_, cli)) => p.send_handles(ch, &out[..n], &[cli]),
            None => p.send(ch, &out[..n]),
        }
    }

    /// 建窗行（GUI 根修第二轮——契约审查 S-2）：生产镜像里应用自己的建窗
    /// 行走私有对不上串口，`gui-wmd: win + id=… layer=… WxH+X+Y` 是「窗表里
    /// 多了一枚应用窗」唯一的串口证据。每靴只打前 [`WMD_TRACE_CREATE_MAX`]
    /// 次（开机自检件的窗也算），之后静默。
    fn trace_create<P: Port>(&mut self, p: &mut P, id: u16) {
        if self.trace_creates >= WMD_TRACE_CREATE_MAX {
            return;
        }
        self.trace_creates += 1;
        let i = self.find(id).map(|i| &self.wins[i]);
        let mut line = [0u8; 72];
        let n = match i {
            Some(w) => {
                let (ex, ey, ew, eh) = w.eff;
                let mut n = 0usize;
                let head = b"gui-wmd: win + id=";
                line[..head.len()].copy_from_slice(head);
                n = head.len();
                n = push_dec(&mut line, n, id as u64);
                let mid = b" layer=";
                line[n..n + mid.len()].copy_from_slice(mid);
                n += mid.len();
                n = push_dec(&mut line, n, w.layer as u64);
                line[n] = b' ';
                n += 1;
                n = push_dec(&mut line, n, ew as u64);
                line[n] = b'x';
                n += 1;
                n = push_dec(&mut line, n, eh as u64);
                line[n] = b'+';
                n += 1;
                n = push_dec(&mut line, n, ex as u64);
                line[n] = b'+';
                n += 1;
                push_dec(&mut line, n, ey as u64)
            }
            None => {
                let head = b"gui-wmd: win + id=?";
                line[..head.len()].copy_from_slice(head);
                head.len()
            }
        };
        p.trace(core::str::from_utf8(&line[..n]).unwrap_or("gui-wmd: win + ?"));
    }

    /// 销窗行：`gui-wmd: win - id=…`（每靴至多 [`WMD_TRACE_DESTROY_MAX`] 次）。
    fn trace_destroy<P: Port>(&mut self, p: &mut P, id: u16) {
        if self.trace_destroys >= WMD_TRACE_DESTROY_MAX {
            return;
        }
        self.trace_destroys += 1;
        let mut line = [0u8; 40];
        let head = b"gui-wmd: win - id=";
        line[..head.len()].copy_from_slice(head);
        let n = push_dec(&mut line, head.len(), id as u64);
        p.trace(core::str::from_utf8(&line[..n]).unwrap_or("gui-wmd: win - ?"));
    }

    /// WM_DESTROY 摘窗（表序移除保建序——hit-test 平局表序语义）；持
    /// 焦点则归还；系统窗摘除 = 解除避让（recompute）；属主事件通道
    /// 关联关闭（波3 §3）。无应答形 = 兜底 DESTROY 内部复用（§3 R2
    /// ——500ms 到点 wmd 自主摘窗，应答面归触发者）。
    ///
    /// **关通道之前先通知属主**（GUI 根修第二轮后半 SV-4）：摘窗、广播
    /// 之后，先向被摘窗的属主事件通道非阻塞补发一帧 WM_EVENT_TABLE（带新
    /// version），再关掉它。内核 v1 通道不做对端关闭检测（`kernel/src/
    /// channel.rs` 模块注）——只关不发的旧形里，属主收不到任何信号，要到
    /// 下一次查表才知道窗没了（空闲应用的查表间隔可到 10 秒：这 10 秒里
    /// 它无窗地活着，svcmgr 还会把它当没建窗报、再点同图标会回收重拉）。
    /// 已入队的帧不随对端关闭而丢，属主的事件端照常可读。
    fn destroy_internal<P: Port>(&mut self, p: &mut P, id: u16) -> bool {
        let Some(i) = self.find(id) else {
            return false;
        };
        let evt = self.wins[i].evt;
        if let Some(vmo) = self.wins[i].frame_vmo {
            p.close(vmo);
        }
        for j in i..self.count - 1 {
            self.wins[j] = self.wins[j + 1];
        }
        self.count -= 1;
        if self.focus == Some(id) {
            self.refocus_after_removal();
        }
        self.recompute();
        self.bump(p);
        if let Some(h) = evt {
            let mut frame = [0u8; gp::WM_EVT_TABLE_LEN];
            let n = gp::encode_wm_evt_table(&mut frame, self.version);
            // 满/病态皆不重试：满 = 属主不排空（它迟早查表），病态 = 照关。
            let _ = p.send_nowait(h, &frame[..n]);
            p.close(h);
        }
        self.trace_destroy(p, id);
        true
    }

    /// WM_DESTROY：摘窗 + 1B 应答（ST_OK/ST_NOENT）。
    fn destroy<P: Port>(&mut self, p: &mut P, ch: Handle, id: u16) {
        if self.is_unprivileged_app(ch) {
            if let Some(i) = self.find(id) {
                if self.wins[i].owner != ch {
                    Self::st_rep(p, ch, gp::ST_BAD);
                    return;
                }
            }
        }
        if self.destroy_internal(p, id) {
            Self::st_rep(p, ch, gp::ST_OK);
        } else {
            Self::st_rep(p, ch, gp::ST_NOENT);
        }
    }

    /// 僵尸窗销毁（死亡对账——P1 supervision）：销毁属主通道 `owner`
    /// 名下全部窗口，逐窗 [`destroy_internal`] 同款清理（evt 通道关联
    /// 关闭 + refocus + recompute + bump 广播——launcher/订阅者表跟随
    /// 自动收新表重画）。摘窗后继前移补位——命中位不进即续扫同位；
    /// 返回销毁数（0 = 该属主名下无窗）。N≤WM_WINDOWS_MAX 定容，O(N²)
    /// 零成本。
    fn destroy_owned<P: Port>(&mut self, p: &mut P, owner: Handle) -> usize {
        let mut n = 0;
        let mut i = 0;
        while i < self.count {
            if self.wins[i].owner == owner {
                let id = self.wins[i].id;
                self.destroy_internal(p, id);
                n += 1;
            } else {
                i += 1;
            }
        }
        n
    }

    /// WM_SET：masked-out 槽位不动（「编什么收什么」——wire 层不清零，
    /// 本表只应用掩内槽）；SET_F_VIS显隐驱动焦点策略（SHOW 接焦 / HIDE
    /// 持焦则归还）；几何/Z 变更（含系统窗）触发重算。1B OK。
    fn set<P: Port>(&mut self, p: &mut P, ch: Handle, req: gp::WmSetReq) {
        let Some(i) = self.find(req.window_id) else {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        };
        if self.is_unprivileged_app(ch) && self.wins[i].owner != ch {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        if req.mask & gp::WM_SET_F_GEOM != 0 {
            self.wins[i].req = (req.x, req.y, req.w, req.h);
        }
        if req.mask & gp::WM_SET_F_VIS != 0 {
            let show = req.vis == gp::WM_VIS_SHOW;
            if show && !self.wins[i].vis {
                // 露出：取消隐藏 + 接焦 + 通知属主重画；受管的会话应用窗同时
                // 执行单可见（其余可见应用窗收起——契约 v1 单可见应用）。
                self.show_win(p, i);
                if self.is_session_app_win(i) {
                    self.hide_other_apps(p, self.wins[i].id);
                }
            } else if !show && self.wins[i].vis {
                self.hide_win(p, i);
            } else if show {
                self.focus = Some(self.wins[i].id);
            }
        }
        if req.mask & gp::WM_SET_F_Z != 0 {
            self.wins[i].z = req.z;
        }
        self.recompute();
        self.bump(p);
        Self::st_rep(p, ch, gp::ST_OK);
    }

    /// WM_TABLE_GET：全表快照即答（无 version 门槛）。
    fn table_get<P: Port>(&self, p: &mut P, ch: Handle) {
        self.send_snapshot(p, ch);
    }

    /// OP_WM_INSETS：返回当前由可见 SYSTEM 窗推导的四边安全区（13B；含铰链时 21B）。
    fn send_insets<P: Port>(&self, p: &mut P, ch: Handle) {
        let mut out = [0u8; gp::WM_INSETS_REP_MAX_LEN];
        match gp::encode_wm_insets_rep(&mut out, &self.insets) {
            Some(n) => p.send(ch, &out[..n]),
            None => p.fail(),
        }
    }

    /// OP_WM_BAR_STYLE：更新窗口的系统栏墨色位；变更时 bump 通知显示服务即时翻色，
    /// 不变时幂等答 OK 不产生额外表版本抖动。
    fn set_bar_style<P: Port>(&mut self, p: &mut P, ch: Handle, wid: u16, bar_flags: u8) {
        let Some(i) = self.find(wid) else {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        };
        if self.is_unprivileged_app(ch) && self.wins[i].owner != ch {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        if self.wins[i].bar_flags != bar_flags {
            self.wins[i].bar_flags = bar_flags;
            self.bump(p);
        }
        Self::st_rep(p, ch, gp::ST_OK);
    }

    /// OP_WM_STYLE 查询：回当前样式（10B）。
    fn send_style<P: Port>(&self, p: &mut P, ch: Handle) {
        let mut out = [0u8; gp::WM_STYLE_REP_LEN];
        match gp::encode_wm_style_rep(&mut out, &self.style) {
            Some(n) => p.send(ch, &out[..n]),
            None => p.fail(),
        }
    }

    /// OP_WM_STYLE 设置：样式变了才存并广播 [`gp::WM_EVT_STYLE`]；没变幂等答 OK 不广播。窗几何没变，
    /// 表版本不动（启动器随新密度重排系统栏窗时自会走 CREATE/SET 触发表变更）。
    /// G5 刀 1：OP_WM_LAYOUT 查询——回当前布局（4B）。
    fn send_layout<P: Port>(&self, p: &mut P, ch: Handle) {
        let mut out = [0u8; gp::WM_LAYOUT_REP_LEN];
        match gp::encode_wm_layout_rep(&mut out, self.layout) {
            Some(n) => p.send(ch, &out[..n]),
            None => p.fail(),
        }
    }

    /// G5 刀 1：OP_WM_LAYOUT 设置——门与 STYLE 同（已挂接 app 通道 ST_BAD）；刀 1 只放行
    /// `Fullscreen`（现状）——其余形态是 wire 合法但实现未到，返 ST_BAD 而不是假装接受。
    fn set_hinge_req<P: Port>(&mut self, p: &mut P, ch: Handle, h: gp::Hinge) {
        if self.is_unprivileged_privileged_op(ch) {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        if self.insets.hinge != h {
            self.set_hinge(h);
            self.bump(p);
        }
        Self::st_rep(p, ch, gp::ST_OK);
    }

    fn set_layout<P: Port>(&mut self, p: &mut P, ch: Handle, layout: gp::WmLayout) {
        if self.is_unprivileged_privileged_op(ch) {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        // G5 刀 2a/3b-1：四个值全放行。变了才 recompute + bump。
        if self.layout != layout {
            self.layout = layout;
            self.recompute();
            self.bump(p);
        }
        Self::st_rep(p, ch, gp::ST_OK);
    }

    fn set_style<P: Port>(&mut self, p: &mut P, ch: Handle, style: gp::WmStyle) {
        if self.is_unprivileged_privileged_op(ch) {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        if self.style != style {
            self.style = style;
            self.broadcast_style(p);
        }
        Self::st_rep(p, ch, gp::ST_OK);
    }

    /// OP_WM_SCROLL_TOP：向当前焦点非桌面 APP 窗投递 `WM_EVT_SCROLL_TOP`；
    /// 无前台应用窗或桌面壳持焦时答 ST_NOENT。
    fn scroll_top<P: Port>(&mut self, p: &mut P, ch: Handle) {
        let Some(fid) = self.focus else {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        };
        let Some(i) = self.find(fid) else {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        };
        // 未受限应用通道只及自己名下的焦点窗：别家应用在前台时，回顶不是它能点的。
        if self.is_unprivileged_app(ch) && self.wins[i].owner != ch {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        if !self.is_app_win(i) || !self.wins[i].vis {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        }
        if let Some(evt) = self.wins[i].evt {
            let mut f = [0u8; gp::WM_EVT_SCROLL_TOP_LEN];
            let n = gp::encode_wm_evt_scroll_top(&mut f, fid);
            if matches!(p.send_nowait(evt, &f[..n]), SendEvtStatus::Dead) {
                p.close(evt);
                self.wins[i].evt = None;
                self.wins[i].vis_pending = None;
            }
        }
        Self::st_rep(p, ch, gp::ST_OK);
    }

    /// [`gp::OP_WM_SESSION`]（控制通道——svcmgr 用）：按会话号寻址该 app
    /// 通道名下的**应用窗**（APP 层 ∧ 非桌面壳窗——`is_app_win`，与前台真值
    /// 同口径；会话若建了系统层窗不计入）。`QUERY` 只数不动表；`SHOW` 取
    /// 「最上一枚」自有应用窗（持焦者优先、否则表序末枚 = 最新建）露出（隐藏
    /// 则取消隐藏 + 接焦 + 通知属主重画 + 单可见执法），已可见则只接焦；已
    /// 可见且已持焦 = 表没变，不 bump 不广播。应答 4B `(n_wins, n_vis)` 取
    /// 动作之后的值；会话号不在册 = 1B ST_NOENT（会话已 DETACH/死亡对账
    /// 摘表，或从未签发）。
    fn session<P: Port>(&mut self, p: &mut P, ch: Handle, sid: u16, act: u8) {
        let Some(k) = (0..self.apps_n).find(|&i| self.apps_sid[i] == sid) else {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        };
        let owner = self.apps[k];
        if act == gp::WM_SESSION_SHOW {
            let (target, _) = self.session_wins(owner);
            if let Some(i) = target {
                let keep = self.wins[i].id;
                let mut changed = false;
                if !self.wins[i].vis {
                    self.show_win(p, i);
                    if self.is_session_app_win(i) {
                        self.hide_other_apps(p, keep);
                    }
                    changed = true;
                } else if self.focus != Some(keep) {
                    self.focus = Some(keep);
                    changed = true;
                }
                if changed {
                    self.recompute();
                    self.bump(p);
                }
            }
        }
        let (_, n_wins) = self.session_wins(owner);
        let n_vis = (0..self.count)
            .filter(|&i| self.wins[i].owner == owner && self.is_app_win(i) && self.wins[i].vis)
            .count();
        let mut out = [0u8; gp::WM_SESSION_REP_LEN];
        let n = gp::encode_wm_session_rep(&mut out, n_wins as u8, n_vis as u8);
        p.send(ch, &out[..n]);
    }

    /// 捕获一枚应用窗最新提交的帧缓冲只读 VMO 副本（SUBMIT 中继前调用；换帧即关旧句柄）。
    pub fn record_frame<P: Port>(&mut self, p: &mut P, ch: Handle, surface_id: u32, vmo: Handle) {
        let Ok(wid) = u16::try_from(surface_id) else { return };
        let Some(i) = self.find(wid) else { return };
        if self.wins[i].owner != ch || !self.is_app_win(i) {
            return;
        }
        if let Some(copy) = p.dup_read_hold(vmo) {
            if let Some(old) = self.wins[i].frame_vmo.replace(copy) {
                p.close(old);
            }
        }
    }

    /// [`gp::OP_WM_SNAPSHOT`]：按会话号返回最上一枚应用窗的元信息与最近一帧缓冲的只读 VMO 句柄。
    /// 只对桌面壳（WM_ROLE_SHELL）与控制通道开放；普通应用通道一律 ST_BAD（应用间不互见画面）。
    fn snap_session<P: Port>(&self, p: &mut P, ch: Handle, sid: u16) {
        let shell = self.role_of(ch) == gp::WM_ROLE_SHELL;
        let ctl = self.ctl.map_or(true, |c| c == ch);
        if !shell && !ctl {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        let Some(k) = (0..self.apps_n).find(|&i| self.apps_sid[i] == sid) else {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        };
        let (Some(i), _) = self.session_wins(self.apps[k]) else {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        };
        let w = &self.wins[i];
        let gift = w.frame_vmo.and_then(|v| p.dup_read_send(v));
        let rep = gp::WmSnapRep {
            wid: w.id,
            x: w.eff.0,
            y: w.eff.1,
            w: w.eff.2,
            h: w.eff.3,
            disp_w: self.disp_w,
            disp_h: self.disp_h,
            has_frame: gift.is_some(),
            visible: w.vis,
        };
        let mut out = [0u8; gp::WM_SNAP_REP_LEN];
        let n = gp::encode_wm_snap_rep(&mut out, &rep);
        match gift {
            Some(h) => p.send_handles(ch, &out[..n], &[h]),
            None => p.send(ch, &out[..n]),
        }
    }

    /// 会话 `owner` 名下应用窗的汇总：`(最上一枚窗的表下标，窗数)`。最上一枚
    /// = 持焦者优先、否则表序末枚（最新建）。
    fn session_wins(&self, owner: Handle) -> (Option<usize>, usize) {
        let mut last: Option<usize> = None;
        let mut foc: Option<usize> = None;
        let mut n = 0usize;
        for i in 0..self.count {
            if self.wins[i].owner == owner && self.is_app_win(i) {
                n += 1;
                last = Some(i);
                if self.focus == Some(self.wins[i].id) {
                    foc = Some(i);
                }
            }
        }
        (foc.or(last), n)
    }

    /// WM_TABLE_WAIT：version≠last_seen 立即答（≠非 >——纪元回退角由
    /// inputd 超龄重探测兜底，Q11-③，不依赖「必>」）；同 version 则 park
    /// 单车位（后到覆盖不排队——位移者现答现快照防悬挂）。**波3 冻结面**
    /// ——唯一合法驻留者 = inputd push 面，表跟随走事件通道（§9）。
    pub fn wait<P: Port>(&mut self, p: &mut P, ch: Handle, last_seen: u32) {
        if self.version != last_seen {
            self.send_snapshot(p, ch);
            return;
        }
        if let Some((old_ch, _)) = self.parked.take() {
            self.send_snapshot(p, old_ch);
        }
        self.parked = Some((ch, last_seen));
    }

    /// WM_FOCUS（波3 §3 焦点维护）：win≠0 = 授予（须在册且可见——持焦
    /// 窗恒可见不变量，隐藏窗 ST_BAD 策略拒＝OP_INPUT_INJECT 拒面先例）；
    /// win=0 = 让出（焦点清空不动他窗——wm_srv 共享面发送者不可辨，v1
    /// 单焦点在席者即发送者的现实下语义正确，波2 编码注释口径）。
    ///
    /// 未受限应用通道（[`Self::is_unprivileged_app`]——控制通道与桌面壳照旧）的焦点
    /// op 只及**自己名下**的窗：授焦的目标须是自己的窗（别家的窗可见也不许点走
    /// 焦点）；让出须自己是持焦者——焦点在别家窗上的让出是想动别家的焦点，拒；
    /// 焦点空着 = 无可让，照答不动表。上面的「发送者即持焦者」只是控制通道的现实，
    /// 挂接进表的 app 通道认得出属主，就不必再按它假设。
    fn focus<P: Port>(&mut self, p: &mut P, ch: Handle, win: u16) {
        let unpriv = self.is_unprivileged_app(ch);
        if win == 0 {
            if unpriv {
                match self.focus.and_then(|f| self.find(f)) {
                    None => {
                        Self::st_rep(p, ch, gp::ST_OK);
                        return;
                    }
                    Some(i) if self.wins[i].owner != ch => {
                        Self::st_rep(p, ch, gp::ST_BAD);
                        return;
                    }
                    Some(_) => {}
                }
            }
            self.focus = None;
            self.bump(p);
            Self::st_rep(p, ch, gp::ST_OK);
            return;
        }
        match self.find(win) {
            None => Self::st_rep(p, ch, gp::ST_NOENT),
            Some(i) if unpriv && self.wins[i].owner != ch => Self::st_rep(p, ch, gp::ST_BAD),
            Some(i) if !self.wins[i].vis => Self::st_rep(p, ch, gp::ST_BAD),
            Some(_) => {
                self.focus = Some(win);
                self.bump(p);
                Self::st_rep(p, ch, gp::ST_OK);
            }
        }
    }

    /// OP_WM_BACK（波3 §3 R2 wmd 侧）：路由到焦点窗——无焦点 ST_NOENT；
    /// 无事件通道目标窗（旧式/降级）直接 DESTROY（返回语义仍正确）；
    /// 有通道则非阻塞投递 WM_EVENT_BACK(wid) 并武装 500ms 单槽兜底
    /// （满即丢同武装——投递失败网 = 兜底 DESTROY；通道病态 = 关闭降
    /// 级 + 直接 DESTROY）。应答 ST_OK = 已受理（目标窗处理与兜底 =
    /// wmd 自主面，wire 只管受理）。
    fn back<P: Port>(&mut self, p: &mut P, ch: Handle) {
        let Some(wid) = self.focus else {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        };
        let Some(i) = self.find(wid) else {
            Self::st_rep(p, ch, gp::ST_NOENT); // 焦点恒在表——防御面
            return;
        };
        // 未受限应用通道只及自己名下的焦点窗：焦点在别家窗上的返回键不是它能发的——
        // 否则后台应用一条 BACK 就让前台应用收到返回，不答还被 500ms 兜底收窗。
        if self.is_unprivileged_app(ch) && self.wins[i].owner != ch {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        // 桌面态守卫（GUI 根修契约 C5）：焦点落在桌面壳自己的窗上 = 已在
        // 桌面、没有应用可退——不投递不兜底（否则 500ms 后兜底 DESTROY 摘的
        // 是启动器的桌面窗），回 ST_NOENT 让导航方走其次级语义（翻页等）。
        if self.wins[i].desk {
            Self::st_rep(p, ch, gp::ST_NOENT);
            return;
        }
        let Some(h) = self.wins[i].evt else {
            self.destroy_internal(p, wid);
            Self::st_rep(p, ch, gp::ST_OK);
            return;
        };
        let mut frame = [0u8; gp::WM_EVT_BACK_LEN];
        let n = gp::encode_wm_evt_back(&mut frame, wid);
        if p.send_nowait(h, &frame[..n]) == SendEvtStatus::Dead {
            p.close(h);
            self.wins[i].evt = None;
            self.destroy_internal(p, wid);
            Self::st_rep(p, ch, gp::ST_OK);
            return;
        }
        // Queued：已投递；Full：满即丢——两态同靠 500ms 兜底网武装。
        // 单槽覆盖重臂（parked 同款——位移者旧槽 ACK 迟到按 wid 失配忽略）。
        self.pending_back = Some(BackSlot {
            wid,
            deadline: p.now_ns() + WMD_BACK_FALLBACK_NS,
            acked: false,
        });
        Self::st_rep(p, ch, gp::ST_OK);
    }

    /// BACK_ACK 的处置（属主事件通道来帧——wid 失配（迟到/位移）忽略）：
    /// **不清槽，重新武装**（GUI 根修第二轮后半 SV-3）——期限延到
    /// [`WMD_BACK_ACKED_NS`]。旧形应答即解除、没有第二道看门狗：应用应答
    /// 之后若挂住（不销窗、不退出），返回键对它永远无效。已应答过的槽再
    /// 收到 ACK 不延长（应答一次就够；反复应答不收尾的属主到点照销）。
    fn on_back_ack(&mut self, wid: u16, now: u64) {
        if let Some(sl) = &mut self.pending_back {
            if sl.wid == wid && !sl.acked {
                sl.acked = true;
                sl.deadline = now + WMD_BACK_ACKED_NS;
            }
        }
    }

    /// BACK_HANDLED 的处置（属主事件通道来帧，2026-12-05 返回层级）：应用在二级页上自己退回了一级——
    /// 这一次返回到此为止，兜底撤掉、窗不动、表不变。窗号对不上（迟到、位移、没有在途的返回）忽略。
    fn on_back_handled(&mut self, wid: u16) {
        if self.pending_back.as_ref().is_some_and(|sl| sl.wid == wid) {
            self.pending_back = None;
        }
    }

    /// 返回兜底截止时刻（None = 无在途 BACK——serve 循环 wait 帽计算面）。
    pub fn back_deadline(&self) -> Option<u64> {
        self.pending_back.map(|sl| sl.deadline)
    }

    /// 返回兜底软定时到点检查（serve 循环每轮顶调用）：到期时目标窗还在
    /// → wmd 兜底 DESTROY（未应答 = 投递丢失或属主无响应；已应答 = 应答
    /// 后挂住；表序内建 refocus 回最末可见窗，bump 内清槽 + 广播——
    /// launcher 经事件通知/TABLE_GET 观察 refocus）；目标窗已不在表 →
    /// 只清槽（属主自己销窗退出了，或别的路已摘）。
    pub fn on_back_tick<P: Port>(&mut self, p: &mut P, now: u64) {
        if let Some(sl) = self.pending_back {
            if now >= sl.deadline {
                if self.find(sl.wid).is_some() {
                    self.destroy_internal(p, sl.wid);
                } else {
                    self.pending_back = None;
                }
            }
        }
    }

    /// WM_SUBSCRIBE（波3 §4/§9）：无窗跟随者订阅表变更事件通道——ack
    /// 1B ST_OK + 随行恰 1 handle（订阅者客户端端）；帽满/内核资源拒绝
    /// ST_FULL。槽记下订阅请求的到达通道 `ch`（SV-5——`ch` 是 apps 表里的
    /// app 通道时，该通道拆除即摘槽，见 [`Self::subs_drop_owned`]）。
    fn subscribe<P: Port>(&mut self, p: &mut P, ch: Handle) {
        if self.subs_n >= WM_EVT_SUBS_MAX {
            Self::st_rep(p, ch, gp::ST_FULL);
            return;
        }
        let Some((srv, cli)) = p.channel_create() else {
            Self::st_rep(p, ch, gp::ST_FULL);
            return;
        };
        self.subs[self.subs_n] = srv;
        self.subs_owner[self.subs_n] = ch;
        self.subs_n += 1;
        let mut out = [0u8; 1];
        let n = gp::encode_status_rep(&mut out, gp::ST_OK);
        p.send_handles(ch, &out[..n], &[cli]);
    }

    /// 摘除来源通道为 `owner` 的全部订阅槽（SV-5：app 通道 DETACH / 病态死亡
    /// 对账时随 [`Self::destroy_owned`] 一并调用——订阅者进程已死，它的槽
    /// 不该继续占着；内核 v1 通道不做对端关闭检测，没有这一步启动器每死
    /// 一次就永久占一个槽，第四次实例起 `table subscribe failed`）。保序前
    /// 移补位；返回摘除数。
    fn subs_drop_owned<P: Port>(&mut self, p: &mut P, owner: Handle) -> usize {
        let mut n = 0;
        let mut s = 0;
        while s < self.subs_n {
            if self.subs_owner[s] == owner {
                p.close(self.subs[s]);
                for j in s..self.subs_n - 1 {
                    self.subs[j] = self.subs[j + 1];
                    self.subs_owner[j] = self.subs_owner[j + 1];
                }
                self.subs_n -= 1;
                n += 1;
            } else {
                s += 1;
            }
        }
        n
    }

    /// OP_WM_ATTACH 策略核（K1 I1——on_wm 分发层已执法恰 1B + 随行恰 1）：
    /// `srv` = 随行迁入的对端 srv 端（本表自持的该 app 通道 wmd 侧端）。
    /// 帽满 → ST_FULL **经新通道回** + 随行柄关收（不入表——send 即 take，
    /// 不 close 即泄漏）；成功 → 入表 + ack 走新通道（1B ST_OK + 随行自持
    /// 柄的 TRANSFER 别名——send 后原柄仍持，别名供 DETACH 寻址；subscribe
    /// 的 ack+&[cli] 先例是 wmd 自建对，此处反向：随行的是自持端别名）。
    /// dup 资源拒绝同 ST_FULL 面（subscribe 内核资源拒绝同形）。
    pub fn app_attach<P: Port>(&mut self, p: &mut P, srv: Handle) {
        self.app_attach_common(p, srv, gp::WM_ROLE_APP, false);
    }

    /// 带角色的挂接（GUI 根修——[`gp::OP_WM_ATTACH_ROLE`]）：同 [`Self::app_attach`]
    /// 的入表/帽满/别名三面，另两处不同：角色随通道入账（桌面壳 = [`gp::WM_ROLE_SHELL`]
    /// → 名下窗带桌面旗标）；ack 携 wmd 签发的会话号（4B + 随行恰 1 别名——
    /// 控制面 [`Self::session`] 以它寻址）。帽满/别名拒绝面同 ST_FULL 经新通道回。
    pub fn app_attach_role<P: Port>(&mut self, p: &mut P, srv: Handle, role: u8) {
        self.app_attach_common(p, srv, role, true);
    }

    /// OP_WM_ATTACH_ROLE 的分发入口（GUI 根修第二轮——自 main.rs 的 on_wm 分发
    /// 层挪入策略核，让通道门进 host 单测面；on_wm 只按 op 转来）：
    /// 先过控制通道门（[`Self::control_gate_ok`]——从 app 通道到达的 0x6B
    /// 一律 1B ST_BAD 回到达通道 + 关收全部随行，不入表、不签会话号），再
    /// 执法恰 2B + 随行恰 1（畸形/随行数失配同款 ST_BAD + close 随行——坏客
    /// 户端不杀服务），过门才 [`Self::app_attach_role`]（ack 携会话号走新通道）。
    pub fn attach_role_dispatch<P: Port>(&mut self, p: &mut P, ch: Handle, msg: &[u8], hs: &[Handle]) {
        if !self.control_gate_ok(gp::OP_WM_ATTACH_ROLE, ch) {
            p.close_all(hs);
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        match gp::parse_wm_attach_role_req(msg).filter(|_| hs.len() == 1) {
            Some(role) => self.app_attach_role(p, hs[0], role),
            None => {
                p.close_all(hs);
                Self::st_rep(p, ch, gp::ST_BAD);
            }
        }
    }

    fn app_attach_common<P: Port>(&mut self, p: &mut P, srv: Handle, role: u8, with_sid: bool) {
        if self.apps_n >= WM_APPS_MAX {
            Self::st_rep(p, srv, gp::ST_FULL);
            p.close(srv);
            return;
        }
        let Some(alias) = p.dup_transfer(srv) else {
            Self::st_rep(p, srv, gp::ST_FULL);
            p.close(srv);
            return;
        };
        let sid = self.apps_push(srv, role);
        let mut out = [0u8; gp::WM_ATTACH_ROLE_REP_LEN];
        let n = if with_sid {
            gp::encode_wm_attach_role_rep(&mut out, sid)
        } else {
            // 旧 1B ATTACH 的 ack 字节面不动（K1 契约钉板——会话号照签只是不回显）。
            gp::encode_status_rep(&mut out, gp::ST_OK)
        };
        p.send_handles(srv, &out[..n], &[alias]);
    }

    /// OP_WM_DETACH 策略核（K1 I1——零随行门后 handle_wm 新臂）：5B 的
    /// `srv_handle` 先按 **wmd 命名空间表项值** 寻位（内核 handle 表按
    /// 进程私有、随行迁移必重编号——控制端 echo 其本地 id 时此路不中，
    /// 由到达通道 `ch` 命中兜底：注销帧从 app 通道自身进入的 I2 消费面
    /// 形态，寻址零 id 算术）；命中 → ST_OK 回 `ch` → close + 保序摘除
    /// （先应答后关：ch == 表项 handle 形态下先关即向已关柄 send）；
    /// 双失配 ST_BAD（坏寻址不炸服务）。
    ///
    /// 按号寻址只认两种来路：号就是到达通道自己，或者来路是控制通道 / 桌面壳
    /// （[`Self::is_unprivileged_app`] 为假）。未受限应用通道拿别家的表项值发
    /// DETACH 回 `ST_BAD`、不回落成自摘——否则一条 DETACH 就把别家的会话连同
    /// 通道、名下全部窗口一并销掉，绕过 `OP_WM_DESTROY` 的属主检查。
    pub fn app_detach<P: Port>(&mut self, p: &mut P, ch: Handle, srv_handle: u32) {
        let pos = match (0..self.apps_n).find(|&i| self.apps[i] == srv_handle) {
            Some(i) => {
                if self.apps[i] == ch || !self.is_unprivileged_app(ch) {
                    Some(i)
                } else {
                    Self::st_rep(p, ch, gp::ST_BAD);
                    return;
                }
            }
            None => (0..self.apps_n).find(|&i| self.apps[i] == ch),
        };
        let Some(i) = pos else {
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        };
        let h = self.apps[i];
        // 非阻塞试发 ack（对抗审查 CONFIRMED 细化）：死者通道可满队
        //（≤8 未应答请求）——trap 帽 send 会向满队拖死 serve；满/死即
        // 跳过（对端已死，ack 无读者；调用方 wm_detach_rpc 本就 fail-
        // soft）。成功记录面与 send 同（replies）——send_rep_try 单发
        // 非阻塞、零等待零重试。
        p.send_rep_try(ch, &[gp::ST_OK]);
        p.close(h);
        // parked 守卫（对抗审查 CONFIRMED）：app 通道可合法驻留 TABLE_WAIT
        // 单车位（wire 层零来源门）——通道拆除后 parked 悬垂，下一次表变
        // 更 bump 向已关柄发快照 = EBADF trap 杀全服务。驻留者随通道拆除
        // 静默清槽（对端正拆除，无人消费位移应答）。
        if let Some((pch, _)) = self.parked {
            if pch == h {
                self.parked = None;
            }
        }
        self.apps_remove(i);
        // 僵尸窗刀（死亡对账升级）：强杀/崩溃 app 由 svcmgr 收口发 DETACH
        //（本路 = 死亡面主形态）——通道拆除时名下全部窗口直接销毁而非
        // 滞留僵尸窗（占 WM_WINDOWS_MAX 槽 + 滞焦带分类）；重启/新 app
        // 重建窗自然从新表起（launcher 死亡面同款：重启装配重建双窗）。
        self.destroy_owned(p, h);
        // 订阅槽跟着通道走（SV-5）：它经这条通道订阅的表变更槽一并摘除。
        self.subs_drop_owned(p, h);
    }

    /// apps 轮询段（K1 I1——serve 每轮 push_srv poll 之后）：`apps[..apps_n]`
    /// 逐个非阻塞收，**一路至多一帧**（串行 RPC 纪律同 wm_srv/push_srv
    /// poll——命中即返，主循环 dispatch 后 continue 回环重扫；本帧处理可
    /// 变表（detach 自摘/建窗广播关通道），重扫天然免疫索引失效）。recv
    /// 错码 ≠ EAGAIN = close + 保序摘表 + **僵尸窗销毁**（坏客户端不杀
    /// 服务——subs Dead 摘除同律；ChanPort::recv_nowait 的 trap 面只适用
    /// boot 定值柄，本路不走它）。
    pub fn poll_apps<P: Port>(&mut self, p: &mut P) -> Option<AppFrame> {
        let mut buf = [0u8; 256];
        let mut i = 0;
        while i < self.apps_n {
            let h = self.apps[i];
            let mut hs = [0 as Handle; 8];
            match p.recv_app(h, &mut buf, &mut hs) {
                AppRecv::Frame(n, nh) => {
                    return Some(AppFrame { ch: h, msg: buf, n, hs, nh });
                }
                AppRecv::Empty => i += 1,
                AppRecv::Dead => {
                    p.close(h);
                    // parked 守卫（同 app_detach——悬垂驻留清槽防 EBADF 自陷）。
                    if let Some((pch, _)) = self.parked {
                        if pch == h {
                            self.parked = None;
                        }
                    }
                    // 保序摘除（表序稳定——wait 集构造确定性）；摘除后
                    // 原 i+1 项落位 i，不进 i 即下轮扫到它。
                    self.apps_remove(i);
                    // 僵尸窗刀同 app_detach：通道病态死亡对账销窗（DETACH
                    // 失联兜底路——强杀恰留满队未读应答时 wm_detach_rpc
                    // 放弃即靠本面收口）。订阅槽同摘（SV-5）。
                    self.destroy_owned(p, h);
                    self.subs_drop_owned(p, h);
                }
            }
        }
        None
    }

    /// 表侧 wait 集需求总数（**不截断**——K1 I1 重造：evt_handles 式拼装
    /// 被出参物理截断恒 ≤ 帽，越窗不可感 = 100ms 短帽死码坑的根因；主
    /// 循环以 2 底 + 本值判断越窗，main.rs 侧
    /// `WMD_EVT_OVERFLOW_POLL_NS` 首次真实武装）。
    pub fn wait_set_needed(&self) -> usize {
        let owners = (0..self.count).filter(|&i| self.wins[i].evt.is_some()).count();
        owners + self.subs_n + self.apps_n
    }

    /// apps 通道入 wait 集（属主 evt/subs 之后按序进——截断优先级：
    /// wm_srv/push_srv/属主 evt 恒进，subs/apps 按序到满；槽满截断由
    /// 出参长度保证）。
    pub fn apps_handles(&self, out: &mut [Handle]) -> usize {
        let mut n = 0;
        for i in 0..self.apps_n {
            if n < out.len() {
                out[n] = self.apps[i];
                n += 1;
            }
        }
        n
    }

    /// 事件通道非阻塞收割（serve 循环每轮顶调用）：属主通道收 BACK_ACK
    /// （余帧型一律忽略——TABLE_GET 也不答：事件通道无请求相关性，乱答
    /// 毒化对端；坏客户端不得杀服务）；订阅者通道 = 表跟随 RPC 面——
    /// TABLE_GET 即答全表快照（[`send_snapshot`] 阻塞应答，与 wm_srv
    /// 应答同律；即答非驻留，TABLE_WAIT 冻结律不动），畸形/非 TABLE_GET
    /// 帧静默忽略，GETINFO 也不答（快照 12B 头已携 disp_w/h——窄面）。
    /// 补发欠账的可见性事件（GUI 根修第二轮）：每轮顶对每个带待发位的窗重试
    /// 一次非阻塞 send——发出即清位；仍满留待下轮；通道病态关闭降级并清位。
    /// 调用方在有欠账时把 wait 帽夹短（见 [`Self::has_vis_pending`]），属主
    /// 排空通道后至多迟一个短拍收到。
    fn flush_vis_pending<P: Port>(&mut self, p: &mut P) {
        for i in 0..self.count {
            let Some(vis) = self.wins[i].vis_pending else { continue };
            let Some(h) = self.wins[i].evt else {
                self.wins[i].vis_pending = None;
                continue;
            };
            let mut frame = [0u8; gp::WM_EVT_VIS_LEN];
            let n = gp::encode_wm_evt_vis(&mut frame, self.wins[i].id, vis);
            match p.send_nowait(h, &frame[..n]) {
                SendEvtStatus::Queued => self.wins[i].vis_pending = None,
                SendEvtStatus::Full => {}
                SendEvtStatus::Dead => {
                    p.close(h);
                    self.wins[i].evt = None;
                    self.wins[i].vis_pending = None;
                }
            }
        }
    }

    pub fn sweep_evt<P: Port>(&mut self, p: &mut P) {
        self.flush_vis_pending(p);
        let mut buf = [0u8; 256];
        let mut i = 0;
        while i < self.count {
            let Some(h) = self.wins[i].evt else {
                i += 1;
                continue;
            };
            let wid = self.wins[i].id;
            while let Some(n) = p.recv_nowait(h, &mut buf) {
                match gp::parse_wm_evt(&buf[..n]) {
                    Some(gp::WmEvt::BackAck) => self.on_back_ack(wid, p.now_ns()),
                    Some(gp::WmEvt::BackHandled) => self.on_back_handled(wid),
                    _ => {}
                }
            }
            i += 1;
        }
        let mut s = 0;
        while s < self.subs_n {
            let h = self.subs[s];
            while let Some(n) = p.recv_nowait(h, &mut buf) {
                if gp::parse_wm_table_get_req(&buf[..n]).is_some() {
                    self.send_snapshot(p, h);
                }
            }
            s += 1;
        }
    }

    /// 事件通道 wait 集（属主 + 订阅者，表序稳定——serve 循环
    /// wait_many 拼装面；越窗截断由调用方短帽兜底）。
    pub fn evt_handles(&self, out: &mut [Handle]) -> usize {
        let mut n = 0;
        for i in 0..self.count {
            if let Some(h) = self.wins[i].evt {
                if n < out.len() {
                    out[n] = h;
                    n += 1;
                }
            }
        }
        for s in 0..self.subs_n {
            if n < out.len() {
                out[n] = self.subs[s];
                n += 1;
            }
        }
        n
    }

    /// wm 域分发（wm_srv 面 + K1 I1 起 apps 通道同分派——应答参数化回
    /// `ch`）：0x60..=0x70 十七枚中十五枚入本表（原九 op + DETACH 0x6A +
    /// SESSION 0x6C + SNAPSHOT 0x6D + INSETS 0x6E + BAR_STYLE 0x6F +
    /// SCROLL_TOP 0x70；ATTACH 0x69 与带角色的 ATTACH_ROLE 0x6B 不入——on_wm
    /// 分发层随行恰 1 执法开口在零随行门之前）；0x71..=0x7F 未定形 1B
    /// ST_BAD；wm 域 op **零随行 handle**——非空即拒面 close（0x69/0x6B 的
    /// 恰 1 随行是唯一豁免，且豁免在 on_wm 层）。
    pub fn handle_wm<P: Port>(&mut self, p: &mut P, ch: Handle, msg: &[u8], hs: &[Handle]) {
        if !hs.is_empty() {
            p.close_all(hs);
            Self::st_rep(p, ch, gp::ST_BAD);
            return;
        }
        // 控制面专属 op 的通道门（GUI 根修第二轮——契约审查）：从 app 通道
        // 到达的 SESSION 一律 ST_BAD（ATTACH_ROLE 的门在 on_wm 分发层，同一
        // 判定函数）。
        if let Some(&op) = msg.first() {
            if !self.control_gate_ok(op, ch) {
                Self::st_rep(p, ch, gp::ST_BAD);
                return;
            }
        }
        match msg.first() {
            Some(&gp::OP_WM_GETINFO) if gp::parse_wm_getinfo_req(msg).is_some() => {
                self.getinfo(p, ch)
            }
            Some(&gp::OP_WM_CREATE) => match gp::parse_wm_create_req(msg) {
                Some(req) => self.create(p, ch, req),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_DESTROY) => match gp::parse_wm_destroy_req(msg) {
                Some(id) => self.destroy(p, ch, id),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_SET) => match gp::parse_wm_set_req(msg) {
                Some(req) => self.set(p, ch, req),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_TABLE_GET) if gp::parse_wm_table_get_req(msg).is_some() => {
                self.table_get(p, ch)
            }
            Some(&gp::OP_WM_TABLE_WAIT) => match gp::parse_wm_table_wait_req(msg) {
                Some(last_seen) => self.wait(p, ch, last_seen),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_FOCUS) => match gp::parse_wm_focus_req(msg) {
                Some(win) => self.focus(p, ch, win),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_BACK) => match gp::parse_wm_back_req(msg) {
                Some(()) => self.back(p, ch),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_SUBSCRIBE) if gp::parse_wm_subscribe_req(msg).is_some() => {
                self.subscribe(p, ch)
            }
            Some(&gp::OP_WM_DETACH) => match gp::parse_wm_detach_req(msg) {
                Some(srv_handle) => self.app_detach(p, ch, srv_handle),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_SESSION) => match gp::parse_wm_session_req(msg) {
                Some((sid, act)) => self.session(p, ch, sid, act),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_SNAPSHOT) => match gp::parse_wm_snap_req(msg) {
                Some(sid) => self.snap_session(p, ch, sid),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },

            Some(&gp::OP_WM_INSETS) if gp::parse_wm_insets_req(msg).is_some() => {
                self.send_insets(p, ch)
            }
            Some(&gp::OP_WM_BAR_STYLE) => match gp::parse_wm_bar_style_req(msg) {
                Some((wid, bar_flags)) => self.set_bar_style(p, ch, wid, bar_flags),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_SCROLL_TOP) if gp::parse_wm_scroll_top_req(msg).is_some() => {
                self.scroll_top(p, ch)
            }
            Some(&gp::OP_WM_STYLE) => match gp::parse_wm_style_req(msg) {
                Some(None) => self.send_style(p, ch),
                Some(Some(style)) => self.set_style(p, ch, style),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            Some(&gp::OP_WM_LAYOUT) => match gp::parse_wm_layout_req(msg) {
                Some(None) => self.send_layout(p, ch),
                Some(Some(layout)) => self.set_layout(p, ch, layout),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            // G3 刀 2：OP_WM_HINGE——喂铰链姿态（8B 体）；门同 LAYOUT。
            Some(&gp::OP_WM_HINGE) => match gp::parse_wm_hinge_req(msg) {
                Some(h) => self.set_hinge_req(p, ch, h),
                None => Self::st_rep(p, ch, gp::ST_BAD),
            },
            _ => Self::st_rep(p, ch, gp::ST_BAD),
        }
    }
}

#[cfg(test)]
mod tests {
    //! 僵尸窗销毁（死亡对账——P1 supervision）单测：mini Port mock 驱动
    //! attach→CREATE→DETACH / 轮询段 Dead 全链，断言窗口表清空面/refocus/
    //! 广播 bump 三面（lib.rs 全量 mock 为其私域测试模块——本模块自持
    //! 精简 mock，relay/presarb 每文件自持 mock 同款先例）。

    // ── 折叠姿态下的窗口摆放 ────────────────────────────────────────────────
    #[test]
    fn split_rects_follow_fold_posture() {
        use gp::{FoldPosture, Hinge, WmLayout};
        let screen = (1080u32, 1920u32);
        let flat = Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 180 };
        let half = Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 90 };
        let closed = Hinge { x: 530, y: 0, w: 20, h: 1920, angle_deg: 0 };
        // 展平：同 split_rects（SplitV 两半带 4px 缝）。
        assert_eq!(split_rects_panes(WmLayout::SplitV, screen, &flat, 2), split_rects(WmLayout::SplitV, screen, 2));
        assert_eq!(split_rects_panes(WmLayout::Fullscreen, screen, &flat, 1), [Some((0, 0, 1080, 1920)), None]);
        // 半开两窗：各占一半，缝就是 20px 铰链带（不是 SPLIT_GAP）。
        assert_eq!(
            split_rects_panes(WmLayout::SplitV, screen, &half, 2),
            [Some((0, 0, 530, 1920)), Some((550, 0, 530, 1920))]
        );
        assert_eq!(split_rects_panes(WmLayout::Fullscreen, screen, &half, 2), split_rects_panes(WmLayout::SplitV, screen, &half, 2), "layout 不改半开的各占一半");
        // 半开单窗：较宽的一半（相等取左）。
        assert_eq!(split_rects_panes(WmLayout::SplitH, screen, &half, 1), [Some((0, 0, 530, 1920)), None]);
        let off = Hinge { x: 300, y: 0, w: 20, h: 1920, angle_deg: 90 };
        assert_eq!(split_rects_panes(WmLayout::SplitH, screen, &off, 1), [Some((320, 0, 760, 1920)), None], "右半 760 更宽");
        // 半开贴左沿只剩右半：两窗在右半里按 layout 再切（SplitV：1040 → 518/518 缝 4，x 偏 40）。
        let edge = Hinge { x: 0, y: 0, w: 40, h: 1920, angle_deg: 90 };
        assert_eq!(split_rects_panes(WmLayout::SplitV, screen, &edge, 2), [Some((40, 0, 518, 1920)), Some((562, 0, 518, 1920))]);
        // 合上：无布局；空窗：无布局；横带同理上下各一。
        assert_eq!(split_rects_panes(WmLayout::SplitV, screen, &closed, 2), [None, None]);
        assert_eq!(split_rects_panes(WmLayout::SplitV, screen, &half, 0), [None, None]);
        let band = Hinge { x: 0, y: 500, w: 1080, h: 30, angle_deg: 90 };
        assert_eq!(split_rects_panes(WmLayout::SplitH, screen, &band, 2), [Some((0, 0, 1080, 500)), Some((0, 530, 1080, 1390))]);
        let _ = (FoldPosture::Flat, FoldPosture::Half, FoldPosture::Closed);
    }

    use super::{split_rects, split_rects_panes, WMD_TRACE_CREATE_MAX, WMD_TRACE_DESTROY_MAX, WmTable, WM_EVT_SUBS_MAX};
    use crate::{AppRecv, Port, SendEvtStatus};
    use berry_guiproto as gp;
    use berry_sys::Handle;
    use std::vec::Vec;

    /// mock wm_srv 控制端通道（u32 寻址臂 DETACH / TABLE_GET 的到达面）。
    const CH_WM: Handle = 1;

    struct MiniPort {
        now: u64,
        replies: Vec<(Handle, Vec<u8>)>,
        gifts: Vec<(Handle, Vec<u8>, Vec<Handle>)>,
        events: Vec<(Handle, Vec<u8>)>,
        closed: Vec<Handle>,
        created: Vec<(Handle, Handle)>,
        inbox: Vec<(Handle, Vec<u8>)>,
        dead: Vec<Handle>,
        next_dup: Handle,
        /// 当作「满」的通道（send_nowait 回 Full——可见性事件待发位用例）。
        full: Vec<Handle>,
        /// 诊断行记录面（Port::trace）。
        traces: Vec<String>,
    }

    impl MiniPort {
        fn new() -> Self {
            MiniPort {
                now: 1_000_000,
                replies: Vec::new(),
                gifts: Vec::new(),
                events: Vec::new(),
                closed: Vec::new(),
                created: Vec::new(),
                inbox: Vec::new(),
                dead: Vec::new(),
                next_dup: 300,
                full: Vec::new(),
                traces: Vec::new(),
            }
        }

        /// app 通道注入来帧（poll_apps 收件箱——弹出序 = 注入序）。
        fn inject(&mut self, ch: Handle, frame: &[u8]) {
            self.inbox.push((ch, frame.to_vec()));
        }

        /// 时间步进（ms）——返回兜底软定时到点检查用。
        fn step(&mut self, ms: u64) {
            self.now += ms * 1_000_000;
        }

        /// 事件帧记录面查询（ch 上全部帧）。
        fn events_on(&self, ch: Handle) -> Vec<&[u8]> {
            self.events.iter().filter(|(h, _)| *h == ch).map(|(_, b)| b.as_slice()).collect()
        }
    }

    impl Port for MiniPort {
        fn now_ns(&mut self) -> u64 {
            self.now
        }
        fn send(&mut self, ch: Handle, rep: &[u8]) {
            self.replies.push((ch, rep.to_vec()));
        }
        fn send_handles(&mut self, ch: Handle, rep: &[u8], hs: &[Handle]) {
            self.gifts.push((ch, rep.to_vec(), hs.to_vec()));
        }
        fn send_nowait(&mut self, ch: Handle, frame: &[u8]) -> SendEvtStatus {
            if self.dead.contains(&ch) {
                return SendEvtStatus::Dead;
            }
            if self.full.contains(&ch) {
                return SendEvtStatus::Full;
            }
            self.events.push((ch, frame.to_vec()));
            SendEvtStatus::Queued
        }
        fn trace(&mut self, line: &str) {
            self.traces.push(line.to_string());
        }
        fn send_rep_try(&mut self, ch: Handle, rep: &[u8]) -> bool {
            self.replies.push((ch, rep.to_vec()));
            true
        }
        fn recv_nowait(&mut self, _ch: Handle, _buf: &mut [u8]) -> Option<usize> {
            None // 本模块零 sweep 面——恒空
        }
        fn recv_app(&mut self, ch: Handle, buf: &mut [u8], _hout: &mut [Handle]) -> AppRecv {
            // dead 面双 duty 同 lib.rs mock：recv 错码注入位（轮询段 Dead 路）。
            if self.dead.contains(&ch) {
                return AppRecv::Dead;
            }
            match self.inbox.iter().position(|(h, _)| *h == ch) {
                Some(pos) => {
                    let (_, f) = self.inbox.remove(pos);
                    buf[..f.len()].copy_from_slice(&f);
                    // mock 注入恒零随行（wm 域帧零随行）。
                    AppRecv::Frame(f.len(), 0)
                }
                None => AppRecv::Empty,
            }
        }
        fn dup_transfer(&mut self, _h: Handle) -> Option<Handle> {
            let alias = self.next_dup;
            self.next_dup += 1;
            Some(alias)
        }
        fn close(&mut self, h: Handle) {
            self.closed.push(h);
        }
        fn channel_create(&mut self) -> Option<(Handle, Handle)> {
            let n = self.created.len() as Handle;
            let pair = (100 + n, 200 + n);
            self.created.push(pair);
            Some(pair)
        }
        fn fail(&mut self) -> ! {
            panic!("mini mock: 防御面 fail 触达")
        }
    }

    // —— 驱动助手 ——

    fn mk() -> (WmTable, MiniPort) {
        (WmTable::new(800, 600, 1_000_000), MiniPort::new())
    }

    fn attach(t: &mut WmTable, p: &mut MiniPort, srv: Handle) {
        let g0 = p.gifts.len();
        t.app_attach(p, srv);
        assert!(p.gifts.len() > g0, "attach 应 ack 经新通道");
    }

    fn mk_create_frame(layer: u8) -> ([u8; 16], usize) {
        let req = gp::WmCreateReq {
            layer,
            flags: 0,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 800,
            h: 600,
        };
        let mut f = [0u8; 16];
        let n = gp::encode_wm_create_req(&mut f, &req).unwrap();
        (f, n)
    }

    /// CREATE 帧分发公共段：gift ack 解 wid + 回读建联 evt 端。
    fn dispatch_create(
        t: &mut WmTable,
        p: &mut MiniPort,
        ch: Handle,
        msg: &[u8],
        hs: &[Handle],
    ) -> (u16, Handle) {
        let g0 = p.gifts.len();
        t.handle_wm(p, ch, msg, hs);
        let (_, ack, _) = &p.gifts[g0];
        let wid = gp::parse_wm_create_ack(ack).expect("CREATE ack 应 OK 形");
        let (srv, _) = p.created[p.created.len() - 1];
        (wid, srv)
    }

    /// 经 app 通道建窗（注入→poll_apps→handle_wm 真分派路——owner 记账
    /// = 到达通道的钉板路），返回 (wid, wmd 侧事件通道端)。
    fn create_via_app(
        t: &mut WmTable,
        p: &mut MiniPort,
        ch: Handle,
        layer: u8,
    ) -> (u16, Handle) {
        let (f, n) = mk_create_frame(layer);
        p.inject(ch, &f[..n]);
        let fr = t.poll_apps(p).expect("CREATE 帧应命中");
        assert_eq!(fr.ch, ch, "帧来源 = app 通道");
        dispatch_create(t, p, fr.ch, &fr.msg[..fr.n], &fr.hs[..fr.nh])
    }

    /// wm_srv 直建窗（gfxdemo/desktop 控制面形——不经 apps 轮询段）。
    fn create_via_wm_srv(t: &mut WmTable, p: &mut MiniPort, layer: u8) -> (u16, Handle) {
        let (f, n) = mk_create_frame(layer);
        dispatch_create(t, p, CH_WM, &f[..n], &[])
    }

    fn table_get(t: &mut WmTable, p: &mut MiniPort) -> gp::WmSnapshot {
        let mut f = [0u8; 8];
        let n = gp::encode_wm_table_get_req(&mut f);
        let r0 = p.replies.len();
        t.handle_wm(p, CH_WM, &f[..n], &[]);
        let rep = p.replies[r0].1.clone();
        match gp::parse_wm_snapshot_rep(&rep) {
            Some(Ok(s)) => s,
            other => panic!("快照解析失败: {:?}", other.map(|r| r.err())),
        }
    }

    fn focused_id(s: &gp::WmSnapshot) -> Option<u16> {
        (0..s.count as usize)
            .find(|&i| s.entries[i].flags & gp::WM_WIN_F_FOCUSED != 0)
            .map(|i| s.entries[i].id)
    }

    // —— 僵尸窗销毁（死亡对账）——

    /// 正例一（DETACH 路——强杀/崩溃 app 的 svcmgr 收口主形态）：u32
    /// 寻址臂摘表时该属主名下全部窗口销毁（evt 关联关闭 + refocus 回幸
    /// 存窗 + bump 广播达幸存窗事件端），他人窗口（他 app 通道 / wm_srv
    /// 直建）零误伤；apps 槽照常回收。v1 单可见应用契约下，77 窗在 55 的
    /// 窗出现时已被收起（隐藏）——DETACH 后它仍在表、仍不可见。
    #[test]
    fn zombie_windows_destroyed_on_detach() {
        let (mut t, mut p) = mk();
        attach(&mut t, &mut p, 55);
        attach(&mut t, &mut p, 77);
        // 建序：wm_srv 窗 → 77 窗 → 55 双窗（末建持焦 = 55 的 wb）。
        let (w_sys, _) = create_via_wm_srv(&mut t, &mut p, gp::WM_LAYER_SYSTEM);
        let (w_77, s_77) = create_via_app(&mut t, &mut p, 77, gp::WM_LAYER_APP);
        let (_wa, s_a) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let (wb, s_b) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let s = table_get(&mut t, &mut p);
        assert_eq!(s.count, 4);
        assert_eq!(focused_id(&s), Some(wb), "末建 55 窗持焦");
        // v1 单可见应用（GUI 根修契约）：55 的窗出现时 77 的窗被收起（隐藏
        // 不销毁）——本测的幸存窗 w_77 自此不可见。
        assert_eq!(s.entries[1].flags & gp::WM_WIN_F_VISIBLE, 0, "77 窗被后建的应用窗收起");
        let ver0 = s.version;
        // svcmgr 收口形：DETACH(u32=表项值) 经控制面到达。
        let mut df = [0u8; 5];
        let dn = gp::encode_wm_detach_req(&mut df, 55);
        let r0 = p.replies.len();
        t.handle_wm(&mut p, CH_WM, &df[..dn], &[]);
        assert_eq!(p.replies[r0].1, vec![gp::ST_OK], "DETACH ack ST_OK");
        // 僵尸窗销毁：55 名下 wa/wb 全销、wm_srv/77 窗零误伤、refocus 回
        // 表序最末**可见**幸存窗——77 窗已被单可见收起，可见的只剩 wm_srv
        // 系统窗 w_sys。
        let s = table_get(&mut t, &mut p);
        assert_eq!(s.count, 2, "55 双窗销毁");
        let ids: Vec<u16> = (0..s.count as usize).map(|i| s.entries[i].id).collect();
        assert_eq!(ids, vec![w_sys, w_77], "幸存 = wm_srv 窗 + 77 窗");
        assert_eq!(focused_id(&s), Some(w_sys), "refocus 回最末可见幸存窗（77 窗已收起）");
        assert!(s.version > ver0, "bump 广播面抬版本");
        // 通道/资源收口：app 通道 55 close + 亡窗 evt 端关联关闭；77 evt
        // 端存活且收到销毁广播（launcher 表跟随自动重画面）。
        assert!(p.closed.contains(&55), "app 通道关闭");
        assert!(p.closed.contains(&s_a) && p.closed.contains(&s_b), "亡窗 evt 关联关闭");
        assert!(!p.closed.contains(&s_77), "幸存窗 evt 不误伤");
        let last = *p.events_on(s_77).last().expect("幸存窗应收广播");
        assert_eq!(gp::parse_wm_evt_table(last), Some(s.version), "末拍广播携新版本");
        // apps 槽回收：wait 集需求 = 幸存双窗 evt + 余 77 通道。
        let mut hs = [0 as Handle; 8];
        assert_eq!(t.apps_handles(&mut hs), 1);
        assert_eq!(hs[0], 77);
        assert_eq!(t.wait_set_needed(), 3);
    }

    /// 正例二（轮询段 Dead 路——通道病态 recv 错码形态，DETACH 失联的
    /// 兜底面）：Dead 摘表同刻该属主窗口销毁；他 app 通道/窗口照常存活
    /// 可续用（同趟轮询后仍可收帧应答）。
    #[test]
    fn zombie_windows_destroyed_on_poll_dead() {
        let (mut t, mut p) = mk();
        attach(&mut t, &mut p, 55);
        attach(&mut t, &mut p, 66);
        let (_wa, s_a) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let (_wb, s_b) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let (w_66, s_66) = create_via_app(&mut t, &mut p, 66, gp::WM_LAYER_APP);
        assert_eq!(table_get(&mut t, &mut p).count, 3);
        p.dead.push(55); // 55 通道 recv 错码注入
        // 同趟轮询：55 Dead → close+摘表+销窗 → 66 空转 → None。
        assert!(t.poll_apps(&mut p).is_none(), "55 Dead 摘除后无帧可收");
        let s = table_get(&mut t, &mut p);
        assert_eq!(s.count, 1, "55 名下双窗全销毁");
        assert_eq!(s.entries[0].id, w_66);
        assert_eq!(focused_id(&s), Some(w_66), "refocus 回幸存窗");
        assert!(p.closed.contains(&55), "病态通道关闭");
        assert!(p.closed.contains(&s_a) && p.closed.contains(&s_b), "亡窗 evt 关联关闭");
        assert!(!p.closed.contains(&s_66), "幸存窗 evt 不误伤");
        let last = *p.events_on(s_66).last().expect("幸存窗应收广播");
        assert_eq!(gp::parse_wm_evt_table(last), Some(s.version), "末拍广播携新版本");
        // 66 通道照常可续用：GETINFO 帧命中且应答回该通道。
        let mut g = [0u8; 8];
        let gn = gp::encode_wm_getinfo_req(&mut g);
        p.inject(66, &g[..gn]);
        let fr = t.poll_apps(&mut p).expect("66 仍可收帧");
        assert_eq!(fr.ch, 66);
        let r0 = p.replies.len();
        t.handle_wm(&mut p, fr.ch, &fr.msg[..fr.n], &fr.hs[..fr.nh]);
        assert_eq!(p.replies[r0].0, 66, "应答回来源通道");
        assert_eq!(p.replies[r0].1.len(), 12, "12B GETINFO rep");
        assert_eq!(t.wait_set_needed(), 2, "幸存窗 evt + 66 通道");
    }

    // —— SV-5：订阅槽跟着订阅它的通道走 ——

    /// 经通道 `ch` 订阅（控制通道直达 / app 通道注入→轮询段→分派两条路），返回
    /// `(wmd 侧订阅端, 客户端端)`；帽满（ST_FULL）返 None。
    fn subscribe_via(t: &mut WmTable, p: &mut MiniPort, ch: Handle) -> Option<(Handle, Handle)> {
        let mut f = [0u8; 8];
        let n = gp::encode_wm_subscribe_req(&mut f);
        let (g0, c0) = (p.gifts.len(), p.created.len());
        if ch == CH_WM {
            t.handle_wm(p, ch, &f[..n], &[]);
        } else {
            p.inject(ch, &f[..n]);
            let fr = t.poll_apps(p).expect("SUBSCRIBE 帧应命中");
            t.handle_wm(p, fr.ch, &fr.msg[..fr.n], &fr.hs[..fr.nh]);
        }
        if p.gifts.len() > g0 {
            let (_, ack, hs) = &p.gifts[g0];
            assert_eq!(ack.as_slice(), &[gp::ST_OK], "订阅 ack 1B ST_OK");
            assert_eq!(hs.len(), 1, "订阅 ack 随行恰 1");
            assert!(p.created.len() > c0, "订阅建了一对通道");
            Some(p.created[p.created.len() - 1])
        } else {
            None
        }
    }

    /// 启动器形：SHELL 角色通道连挂五次（帽 WM_EVT_SUBS_MAX + 1）、每次经自己
    /// 的通道订阅表变更、然后被 svcmgr DETACH（启动器死亡收口形）——每个实例
    /// 都订阅成功：它的订阅槽随它的通道摘除，不再永久占槽（旧形第四个实例起
    /// ST_FULL）。经控制通道订阅的常驻者（guifbd 形）不受影响。
    #[test]
    fn subscribe_slots_follow_owning_app_channel_on_detach() {
        let (mut t, mut p) = mk();
        let (ctl_srv, _) = subscribe_via(&mut t, &mut p, CH_WM).expect("控制通道订阅应成功");
        let mut srvs = Vec::new();
        for k in 0..(WM_EVT_SUBS_MAX + 1) as Handle {
            let ch = 50 + k;
            attach_role(&mut t, &mut p, ch, gp::WM_ROLE_SHELL);
            let (srv, _cli) = subscribe_via(&mut t, &mut p, ch).expect("每个实例都应订阅成功");
            srvs.push(srv);
            assert_eq!(t.subs_n, 2, "常驻者 + 本实例");
            assert_eq!(t.subs_owner[1], ch, "槽记下来源通道");
            let mut df = [0u8; 5];
            let dn = gp::encode_wm_detach_req(&mut df, ch);
            let r0 = p.replies.len();
            t.handle_wm(&mut p, CH_WM, &df[..dn], &[]);
            assert_eq!(p.replies[r0].1, vec![gp::ST_OK], "DETACH ack ST_OK");
            assert!(p.closed.contains(&srv), "实例的订阅槽随其通道摘除");
            assert_eq!(t.subs_n, 1, "只剩常驻者");
            assert_eq!(t.subs_owner[0], CH_WM, "保序：常驻者回到首槽");
        }
        assert_eq!(t.subs_n, 1);
        assert!(!p.closed.contains(&ctl_srv), "控制通道常驻者不受影响");
        assert_eq!(t.wait_set_needed(), 1, "wait 集需求只剩常驻订阅者");
        // 病态死亡路（DETACH 失联的兜底面）同款：Dead 摘表时槽一并摘。
        let ch = 77;
        attach_role(&mut t, &mut p, ch, gp::WM_ROLE_SHELL);
        let (srv, _) = subscribe_via(&mut t, &mut p, ch).expect("应订阅成功");
        p.dead.push(ch);
        assert!(t.poll_apps(&mut p).is_none(), "Dead 摘表后无帧可收");
        assert!(p.closed.contains(&srv), "Dead 路的订阅槽一并摘除");
        assert_eq!(t.subs_n, 1);
    }

    /// 摘中间槽时 `subs` 与 `subs_owner` 必须一起保序前移（两条摘槽路各一）：
    /// 四槽满员 = 控制通道常驻者 + 三个 app 通道订阅者。DETACH 中间那个 app 通道
    /// 之后每槽的来源通道仍要对位；再把另一个中间槽的订阅端置病态、以一次表变更
    /// 广播触发 Dead 摘槽，对位同样要保住。只搬 `subs` 不搬 `subs_owner` 的形里
    /// 槽位错配，下一次按来源通道摘槽会摘错人。
    #[test]
    fn subs_owner_stays_aligned_when_middle_slot_removed() {
        let (mut t, mut p) = mk();
        let (ctl_srv, _) = subscribe_via(&mut t, &mut p, CH_WM).expect("控制通道订阅应成功");
        let (a, b, c) = (50 as Handle, 51 as Handle, 52 as Handle);
        let mut app_srv = Vec::new();
        for ch in [a, b, c] {
            attach_role(&mut t, &mut p, ch, gp::WM_ROLE_SHELL);
            let (srv, _) = subscribe_via(&mut t, &mut p, ch).expect("满员前每个实例都应订阅成功");
            app_srv.push(srv);
        }
        assert_eq!(t.subs_n, WM_EVT_SUBS_MAX, "四槽满员");
        assert_eq!(&t.subs_owner[..4], &[CH_WM, a, b, c], "满员时槽记来源：常驻者 + A B C");
        // 路一：DETACH 中间的 B——前移后每槽对位。
        let mut df = [0u8; 5];
        let dn = gp::encode_wm_detach_req(&mut df, b);
        t.handle_wm(&mut p, CH_WM, &df[..dn], &[]);
        assert_eq!(t.subs_n, 3);
        assert!(p.closed.contains(&app_srv[1]), "B 的订阅端随其通道关");
        assert_eq!(&t.subs_owner[..3], &[CH_WM, a, c], "DETACH 摘中间槽：来源通道同步前移");
        assert_eq!(t.subs[1], app_srv[0], "A 的订阅端仍在槽 1");
        assert_eq!(t.subs[2], app_srv[2], "C 的订阅端前移到槽 2");
        // 路二：A 的订阅端病态，一次表变更广播触发 Dead 摘槽（摘的是中间槽 1）。
        p.dead.push(app_srv[0]);
        let (_w, _) = create_via_wm_srv(&mut t, &mut p, gp::WM_LAYER_SYSTEM);
        assert_eq!(t.subs_n, 2);
        assert!(p.closed.contains(&app_srv[0]), "病态订阅端关闭拆除");
        assert_eq!(&t.subs_owner[..2], &[CH_WM, c], "广播 Dead 摘中间槽：来源通道同步前移");
        assert_eq!(t.subs[1], app_srv[2], "C 的订阅端仍在槽 1");
        assert!(!p.closed.contains(&ctl_srv), "常驻者不受影响");
        // 腾出的槽能再用：第四个实例经自己的通道订阅成功且对位。
        let d = 53 as Handle;
        attach_role(&mut t, &mut p, d, gp::WM_ROLE_SHELL);
        let (srv_d, _) = subscribe_via(&mut t, &mut p, d).expect("腾出槽后新实例订阅成功");
        assert_eq!(t.subs_n, 3);
        assert_eq!(&t.subs_owner[..3], &[CH_WM, c, d]);
        assert_eq!(t.subs[2], srv_d);
    }

    // —— GUI 根修 svc 车道：桌面旗标 / 前台真值 / 单可见 / 会话寻址 / 可见性事件 ——

    /// 带角色挂接助手：ack 携会话号（4B + 随行 1 别名），返回会话号。
    fn attach_role(t: &mut WmTable, p: &mut MiniPort, srv: Handle, role: u8) -> u16 {
        let g0 = p.gifts.len();
        t.app_attach_role(p, srv, role);
        assert!(p.gifts.len() > g0, "带角色挂接应 ack 经新通道");
        let (_, ack, hs) = &p.gifts[g0];
        assert_eq!(hs.len(), 1, "ack 随行恰 1（自持端 TRANSFER 别名）");
        match gp::parse_wm_attach_role_rep(ack) {
            Some(Ok(sid)) => sid,
            other => panic!("带角色挂接 ack 应携会话号: {:?}", other),
        }
    }

    /// 会话 op 助手（控制面 CH_WM 到达）：返回应答三态。
    fn session_op(t: &mut WmTable, p: &mut MiniPort, sid: u16, act: u8) -> Option<Result<(u8, u8), u8>> {
        let mut f = [0u8; 8];
        let n = gp::encode_wm_session_req(&mut f, sid, act).unwrap();
        let r0 = p.replies.len();
        t.handle_wm(p, CH_WM, &f[..n], &[]);
        let rep = p.replies[r0].1.clone();
        gp::parse_wm_session_rep(&rep)
    }

    fn vis_of(s: &gp::WmSnapshot, id: u16) -> Option<bool> {
        (0..s.count as usize)
            .find(|&i| s.entries[i].id == id)
            .map(|i| s.entries[i].flags & gp::WM_WIN_F_VISIBLE != 0)
    }

    fn desk_of(s: &gp::WmSnapshot, id: u16) -> Option<bool> {
        (0..s.count as usize)
            .find(|&i| s.entries[i].id == id)
            .map(|i| s.entries[i].flags & gp::WM_WIN_F_DESKTOP != 0)
    }

    /// 桌面壳窗由挂接角色认出：SHELL 角色通道建的窗带桌面旗标、普通应用窗
    /// 不带；前台真值（guiproto 单源函数）只认可见的非桌面 APP 层窗——桌面
    /// 壳窗持焦也不算有应用在前台。
    #[test]
    fn shell_role_windows_carry_desktop_flag_and_fg_truth() {
        let (mut t, mut p) = mk();
        attach_role(&mut t, &mut p, 90, gp::WM_ROLE_SHELL);
        attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        let (w_desk, _) = create_via_app(&mut t, &mut p, 90, gp::WM_LAYER_APP);
        let (w_bar, _) = create_via_app(&mut t, &mut p, 90, gp::WM_LAYER_SYSTEM);
        let s = table_get(&mut t, &mut p);
        assert_eq!(s.count, 2);
        assert_eq!(desk_of(&s, w_desk), Some(true), "桌面自窗带桌面旗标");
        assert_eq!(desk_of(&s, w_bar), Some(true), "桌面壳的状态栏也带桌面旗标");
        assert_eq!(focused_id(&s), Some(w_bar));
        assert_eq!(gp::wm_foreground_app(&s.entries[..s.count]), None, "只有桌面壳窗 = 桌面态");
        let (w_app, _) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let s = table_get(&mut t, &mut p);
        assert_eq!(desk_of(&s, w_app), Some(false), "普通应用窗不带桌面旗标");
        assert_eq!(gp::wm_foreground_app(&s.entries[..s.count]), Some(w_app), "应用窗可见 = 有应用在前台");
        // 旧 1B ATTACH（无角色）的 ack 字节面不动、默认普通应用。
        let g0 = p.gifts.len();
        t.app_attach(&mut p, 77);
        assert_eq!(p.gifts[g0].1, vec![gp::ST_OK], "旧 ATTACH ack 仍恰 1B ST_OK");
        let (w77, _) = create_via_app(&mut t, &mut p, 77, gp::WM_LAYER_APP);
        let s = table_get(&mut t, &mut p);
        assert_eq!(desk_of(&s, w77), Some(false));
    }

    /// v1 单可见应用：新应用窗出现时前一枚可见应用窗收起（隐藏不销毁——
    /// 属主收 WM_EVT_VIS(HIDE)，窗仍在表、桌面壳窗不动），前台真值随之
    /// 改指新窗。
    #[test]
    fn new_app_window_hides_previous_app_window() {
        let (mut t, mut p) = mk();
        attach_role(&mut t, &mut p, 90, gp::WM_ROLE_SHELL);
        attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        attach_role(&mut t, &mut p, 66, gp::WM_ROLE_APP);
        let (w_desk, _) = create_via_app(&mut t, &mut p, 90, gp::WM_LAYER_APP);
        let (w55, s55) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let s = table_get(&mut t, &mut p);
        assert_eq!(vis_of(&s, w55), Some(true), "首枚应用窗可见");
        assert_eq!(gp::wm_foreground_app(&s.entries[..s.count]), Some(w55));
        let v55 = s.version;
        let (w66, _) = create_via_app(&mut t, &mut p, 66, gp::WM_LAYER_APP);
        let s = table_get(&mut t, &mut p);
        assert_eq!(s.count, 3, "收起是隐藏不是销毁——表项数不变");
        assert_eq!(vis_of(&s, w55), Some(false), "前一枚应用窗被收起");
        assert_eq!(vis_of(&s, w66), Some(true));
        assert_eq!(vis_of(&s, w_desk), Some(true), "桌面壳窗不动");
        assert_eq!(focused_id(&s), Some(w66), "新窗接焦");
        assert_eq!(gp::wm_foreground_app(&s.entries[..s.count]), Some(w66), "前台真值改指新窗");
        assert_eq!(s.version, v55 + 1, "建窗+收起合并成恰一次表变更");
        let evts = p.events_on(s55);
        let vis: Vec<(u16, u8)> = evts.iter().filter_map(|f| gp::parse_wm_evt_vis(f)).collect();
        assert_eq!(vis, vec![(w55, gp::WM_VIS_HIDE)], "前一枚的属主收可见性事件（收起）");
        assert!(!p.closed.contains(&s55), "收起不关属主事件通道");
    }

    /// 会话寻址（控制面）：QUERY 只数；SHOW 把被收起的应用窗露出来（取消
    /// 隐藏 + 接焦 + 属主收 WM_EVT_VIS(SHOW)）并把当时可见的那枚收起；
    /// 会话号不认识 ST_NOENT；在册会话没窗 ST_OK (0,0)。
    #[test]
    fn session_show_unhides_own_and_hides_other() {
        let (mut t, mut p) = mk();
        attach_role(&mut t, &mut p, 90, gp::WM_ROLE_SHELL);
        let s55 = attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        let s66 = attach_role(&mut t, &mut p, 66, gp::WM_ROLE_APP);
        let s77 = attach_role(&mut t, &mut p, 77, gp::WM_ROLE_APP);
        let (_wd, _) = create_via_app(&mut t, &mut p, 90, gp::WM_LAYER_APP);
        let (w55, e55) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let (w66, e66) = create_via_app(&mut t, &mut p, 66, gp::WM_LAYER_APP);
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_QUERY), Some(Ok((1, 0))), "55 被收起：有窗不可见");
        assert_eq!(session_op(&mut t, &mut p, s66, gp::WM_SESSION_QUERY), Some(Ok((1, 1))), "66 在前台：有窗可见");
        assert_eq!(session_op(&mut t, &mut p, s77, gp::WM_SESSION_QUERY), Some(Ok((0, 0))), "在册没窗");
        assert_eq!(session_op(&mut t, &mut p, 0x5A5A, gp::WM_SESSION_QUERY), Some(Err(gp::ST_NOENT)), "会话号不认识");
        assert_eq!(session_op(&mut t, &mut p, 0, gp::WM_SESSION_SHOW), Some(Err(gp::ST_NOENT)), "0 恒不认识");
        // QUERY 零副作用：表版本不变。
        let v0 = table_get(&mut t, &mut p).version;
        let _ = session_op(&mut t, &mut p, s55, gp::WM_SESSION_QUERY);
        assert_eq!(table_get(&mut t, &mut p).version, v0);
        // SHOW(55)：55 露出接焦、66 收起；前台真值改指 55。
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_SHOW), Some(Ok((1, 1))), "SHOW 之后 55 可见");
        let s = table_get(&mut t, &mut p);
        assert_eq!(vis_of(&s, w55), Some(true));
        assert_eq!(vis_of(&s, w66), Some(false), "v1 单可见：当时在前的 66 收起");
        assert_eq!(focused_id(&s), Some(w55));
        assert_eq!(gp::wm_foreground_app(&s.entries[..s.count]), Some(w55));
        assert!(s.version > v0, "SHOW 是表变更");
        let vis55: Vec<(u16, u8)> = p.events_on(e55).iter().filter_map(|f| gp::parse_wm_evt_vis(f)).collect();
        assert_eq!(vis55, vec![(w55, gp::WM_VIS_HIDE), (w55, gp::WM_VIS_SHOW)], "55 属主：收起一次、露出一次");
        let vis66: Vec<(u16, u8)> = p.events_on(e66).iter().filter_map(|f| gp::parse_wm_evt_vis(f)).collect();
        assert_eq!(vis66, vec![(w66, gp::WM_VIS_HIDE)], "66 属主收收起");
        // 已可见再 SHOW：已持焦 = 表没变——不 bump 不广播（第二轮契约审查：
        // 每次多任务键不再都是一次表变更）、无重复可见性事件、窗数不变。
        let vis_n = |p: &MiniPort| p.events_on(e55).iter().filter(|f| gp::parse_wm_evt_vis(f).is_some()).count();
        let e0 = vis_n(&p);
        let v1 = table_get(&mut t, &mut p).version;
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_SHOW), Some(Ok((1, 1))));
        assert_eq!(vis_n(&p), e0, "已可见不重发可见性事件");
        assert_eq!(table_get(&mut t, &mut p).version, v1, "已可见已持焦：不 bump");
        // 会话死亡对账（DETACH）后：窗没了、会话号失效、前台回桌面态。
        let mut df = [0u8; 5];
        let dn = gp::encode_wm_detach_req(&mut df, 55);
        t.handle_wm(&mut p, CH_WM, &df[..dn], &[]);
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_QUERY), Some(Err(gp::ST_NOENT)), "DETACH 后会话号失效");
        let s = table_get(&mut t, &mut p);
        assert_eq!(vis_of(&s, w55), None, "死会话的窗已出表");
        assert_eq!(gp::wm_foreground_app(&s.entries[..s.count]), None, "唯一可见应用窗出表后回桌面态");
    }

    /// 应用窗全部收起/出表 = 桌面态；wm_srv 直达窗（未挂接）不参与单可见
    /// 执法（boot 自验件形——永不被系统收起）。
    #[test]
    fn unattached_wm_srv_window_is_never_auto_hidden() {
        let (mut t, mut p) = mk();
        let s55 = attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        let (w_gfx, _) = create_via_wm_srv(&mut t, &mut p, gp::WM_LAYER_APP);
        let (w55, _) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let s = table_get(&mut t, &mut p);
        assert_eq!(vis_of(&s, w_gfx), Some(true), "未挂接的 wm_srv 窗不被应用窗收起");
        assert_eq!(vis_of(&s, w55), Some(true));
        assert_eq!(gp::wm_foreground_app(&s.entries[..s.count]), Some(w55), "持焦者优先");
        let (w_gfx2, _) = create_via_wm_srv(&mut t, &mut p, gp::WM_LAYER_APP);
        let s = table_get(&mut t, &mut p);
        assert_eq!(vis_of(&s, w55), Some(true), "wm_srv 建窗不收起应用窗");
        assert_eq!(focused_id(&s), Some(w_gfx2));
        let _ = s55;
    }

    /// 返回键的桌面态守卫（契约 C5）：焦点在桌面壳窗上时 OP_WM_BACK 回
    /// ST_NOENT、不投递、不武装兜底（500ms 后也不会摘掉桌面窗）；焦点在
    /// 应用窗上才投递 WM_EVT_BACK 给应用属主，到期不答兜底收窗。
    #[test]
    fn back_on_desktop_focus_is_noent_and_never_destroys_desktop() {
        let (mut t, mut p) = mk();
        attach_role(&mut t, &mut p, 90, gp::WM_ROLE_SHELL);
        let s55 = attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        let (w_desk, e_desk) = create_via_app(&mut t, &mut p, 90, gp::WM_LAYER_APP);
        let mut bf = [0u8; 8];
        let bn = gp::encode_wm_back_req(&mut bf);
        let r0 = p.replies.len();
        t.handle_wm(&mut p, CH_WM, &bf[..bn], &[]);
        assert_eq!(p.replies[r0].1, vec![gp::ST_NOENT], "桌面态：BACK 无目标");
        assert!(t.back_deadline().is_none(), "不武装兜底");
        p.step(600);
        let t_now = p.now;
        t.on_back_tick(&mut p, t_now);
        let s = table_get(&mut t, &mut p);
        assert_eq!(s.count, 1, "桌面窗不被兜底摘除");
        assert_eq!(focused_id(&s), Some(w_desk));
        assert!(
            p.events_on(e_desk).iter().all(|f| gp::parse_wm_evt(f) != Some(gp::WmEvt::Back(w_desk))),
            "桌面窗属主不收 BACK（只有建窗的表广播）"
        );
        // 应用窗在前：BACK 投递给应用属主、兜底武装；应用不答 → 到期收窗。
        let (w55, e55) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let r1 = p.replies.len();
        t.handle_wm(&mut p, CH_WM, &bf[..bn], &[]);
        assert_eq!(p.replies[r1].1, vec![gp::ST_OK], "应用在焦：BACK 受理");
        assert_eq!(gp::parse_wm_evt(p.events_on(e55).last().unwrap()), Some(gp::WmEvt::Back(w55)));
        assert!(t.back_deadline().is_some(), "兜底武装");
        p.step(600);
        let t_now = p.now;
        t.on_back_tick(&mut p, t_now);
        let s = table_get(&mut t, &mut p);
        assert_eq!(vis_of(&s, w55), None, "到期不答：应用窗被兜底收掉（既有契约不变）");
        assert_eq!(gp::wm_foreground_app(&s.entries[..s.count]), None, "回桌面态");
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_QUERY), Some(Ok((0, 0))), "窗没了——再点只会回收重拉");
    }

    // —— GUI 根修第二轮（契约审查收尾）：控制通道门 / 可见性事件待发位 / 会话口径 / 建窗销窗行 ——

    /// 控制面专属 op（带角色挂接 0x6B、会话寻址 0x6C）只许从控制通道到达：
    /// 登记控制通道后，从 app 通道发来的 SESSION 回 1B ST_BAD、不动表；
    /// 控制通道发来照常。未登记控制通道（host 缺省形）不设门。
    #[test]
    fn control_only_ops_rejected_from_app_channel() {
        let (mut t, mut p) = mk();
        t.set_control_channel(CH_WM);
        attach_role(&mut t, &mut p, 90, gp::WM_ROLE_SHELL);
        let s55 = attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        let (w55, _) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        // app 通道 55 上发 SESSION(SHOW, s55)：ST_BAD，表版本不动。
        let mut f = [0u8; 8];
        let n = gp::encode_wm_session_req(&mut f, s55, gp::WM_SESSION_SHOW).unwrap();
        p.inject(55, &f[..n]);
        let fr = t.poll_apps(&mut p).expect("SESSION 帧应命中 app 轮询段");
        let v0 = table_get(&mut t, &mut p).version;
        let r0 = p.replies.len();
        t.handle_wm(&mut p, fr.ch, &fr.msg[..fr.n], &fr.hs[..fr.nh]);
        assert_eq!(p.replies[r0].1, vec![gp::ST_BAD], "app 通道上的 SESSION 被拒");
        assert_eq!(table_get(&mut t, &mut p).version, v0, "拒绝不动表");
        assert!(p.events_on(55).is_empty(), "没有 ack 之类的副作用");
        let _ = w55;
        // 控制通道：照常应答。
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_QUERY), Some(Ok((1, 1))));
        // 门只认控制面专属 op：app 通道上的 TABLE_GET 照常即答。
        let mut g = [0u8; 8];
        let gn = gp::encode_wm_table_get_req(&mut g);
        let r1 = p.replies.len();
        t.handle_wm(&mut p, 55, &g[..gn], &[]);
        assert_eq!(p.replies.len(), r1 + 1, "非专属 op 不受门影响");
        // 未登记控制通道：不设门（兼容形）。
        let (mut t2, mut p2) = mk();
        let _ = attach_role(&mut t2, &mut p2, 55, gp::WM_ROLE_APP);
        t2.handle_wm(&mut p2, 55, &f[..n], &[]);
        assert_eq!(p2.replies[0].1, vec![gp::ST_NOENT], "未设门：走到会话查找（会话号不认识）");
        // 判定函数真值表。
        assert!(t.control_gate_ok(gp::OP_WM_SESSION, CH_WM));
        assert!(!t.control_gate_ok(gp::OP_WM_SESSION, 55));
        assert!(t.control_gate_ok(gp::OP_WM_TABLE_GET, 55), "非专属 op 任何通道都放行");
    }

    /// 0x6B 带角色挂接的通道门，经分发入口 [`WmTable::attach_role_dispatch`]（第二轮
    /// 驳斥：此前门在 main.rs 的 on_wm 里，突变体把门整个去掉 47/47 照过）：
    /// 登记控制通道后，从 app 通道发来的 ATTACH_ROLE（恰 2B + 随行恰 1）回
    /// 1B ST_BAD 到到达通道、随行被关、不入 apps 表、没有 ack；控制通道发来
    /// 照常入表签会话号；随行数失配在控制通道也拒；未登记控制通道不设门。
    #[test]
    fn attach_role_from_app_channel_rejected_by_gate() {
        let (mut t, mut p) = mk();
        t.set_control_channel(CH_WM);
        let mut f = [0u8; 2];
        let n = gp::encode_wm_attach_role_req(&mut f, gp::WM_ROLE_SHELL).unwrap();
        // 控制通道：桌面壳带角色挂接照常（经分发入口）。
        let g0 = p.gifts.len();
        t.attach_role_dispatch(&mut p, CH_WM, &f[..n], &[90]);
        assert_eq!(p.gifts.len(), g0 + 1, "控制通道：ack 走新通道");
        assert_eq!(p.gifts[g0].1.len(), gp::WM_ATTACH_ROLE_REP_LEN, "ack 携会话号");
        // app 通道 77 带一柄 55 试图自封桌面壳：ST_BAD 回 77、55 被关收、不入表、无 ack。
        let apps0 = t.apps_n;
        let (g1, c1, r1) = (p.gifts.len(), p.closed.len(), p.replies.len());
        t.attach_role_dispatch(&mut p, 77, &f[..n], &[55]);
        assert_eq!(p.replies.len(), r1 + 1, "应答回到达通道");
        assert_eq!(p.replies[r1].0, 77);
        assert_eq!(p.replies[r1].1, vec![gp::ST_BAD], "app 通道上的 ATTACH_ROLE 被拒");
        assert_eq!(p.closed.len(), c1 + 1, "随行柄被关收");
        assert_eq!(p.closed[c1], 55);
        assert_eq!(p.gifts.len(), g1, "没有 ack 走新通道");
        assert_eq!(t.apps_n, apps0, "不入 apps 表");
        assert!(t.apps[..apps0].iter().all(|&h| h != 55), "表里没有 55");
        assert_eq!(t.apps_role[..apps0], [gp::WM_ROLE_SHELL], "角色表只有控制通道那一次");
        // 判定函数真值表（0x6B 臂）。
        assert!(t.control_gate_ok(gp::OP_WM_ATTACH_ROLE, CH_WM));
        assert!(!t.control_gate_ok(gp::OP_WM_ATTACH_ROLE, 77));
        // 随行数失配在控制通道也拒：ST_BAD + 全部随行关收。
        let (r2, c2) = (p.replies.len(), p.closed.len());
        t.attach_role_dispatch(&mut p, CH_WM, &f[..n], &[55, 56]);
        assert_eq!(p.replies[r2].1, vec![gp::ST_BAD]);
        assert_eq!(p.closed.len(), c2 + 2, "两柄随行都关收");
        assert_eq!(t.apps_n, apps0, "畸形不入表");
        // 未登记控制通道：不设门（兼容形——app 通道也能带角色挂接）。
        let (mut t2, mut p2) = mk();
        let g2 = p2.gifts.len();
        t2.attach_role_dispatch(&mut p2, 77, &f[..n], &[55]);
        assert_eq!(p2.gifts.len(), g2 + 1, "未设门：照常入表");
        assert_eq!(t2.apps_n, 1);
    }

    /// 可见性事件不再满即丢：属主通道满时记待发位，之后每轮 sweep 重试，
    /// 通道排空后补发（只补最新值）；待发期间 has_vis_pending 为真。
    #[test]
    fn vis_event_full_is_retried_after_drain() {
        let (mut t, mut p) = mk();
        attach_role(&mut t, &mut p, 90, gp::WM_ROLE_SHELL);
        attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        attach_role(&mut t, &mut p, 66, gp::WM_ROLE_APP);
        let (w55, e55) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        // 55 的属主通道「满」：新应用窗 66 出现把 55 收起，VIS(HIDE) 发不出去。
        p.full.push(e55);
        let (w66, _) = create_via_app(&mut t, &mut p, 66, gp::WM_LAYER_APP);
        assert!(!p.events_on(e55).iter().any(|f| gp::parse_wm_evt_vis(f).is_some()), "满：没发出");
        assert!(t.has_vis_pending(), "欠账在册");
        // 仍满：重试不成功、欠账仍在。
        t.sweep_evt(&mut p);
        assert!(t.has_vis_pending());
        // 排空：下一轮补发 HIDE，欠账清。
        p.full.clear();
        t.sweep_evt(&mut p);
        let vis: Vec<(u16, u8)> = p.events_on(e55).iter().filter_map(|f| gp::parse_wm_evt_vis(f)).collect();
        assert_eq!(vis, vec![(w55, gp::WM_VIS_HIDE)], "排空后补发恰一次");
        assert!(!t.has_vis_pending());
        // 只记最新值：满期间 HIDE 后又 SHOW，补发只有 SHOW。
        p.full.push(e55);
        let mut sf = [0u8; 20];
        let show = gp::WmSetReq { mask: gp::WM_SET_F_VIS, window_id: w55, x: 0, y: 0, w: 0, h: 0, vis: gp::WM_VIS_SHOW, z: 0 };
        let sn = gp::encode_wm_set_req(&mut sf, &show).unwrap();
        t.handle_wm(&mut p, 55, &sf[..sn], &[]);
        // SHOW 让 55 露出、66 收起（66 通道不满——照发）。
        p.full.clear();
        t.sweep_evt(&mut p);
        let vis: Vec<(u16, u8)> = p.events_on(e55).iter().filter_map(|f| gp::parse_wm_evt_vis(f)).collect();
        assert_eq!(vis, vec![(w55, gp::WM_VIS_HIDE), (w55, gp::WM_VIS_SHOW)], "满期间只留最新值 SHOW");
        assert!(!t.has_vis_pending());
        let s = table_get(&mut t, &mut p);
        assert_eq!(vis_of(&s, w55), Some(true));
        assert_eq!(vis_of(&s, w66), Some(false));
        // 属主通道病态：欠账重试遇 Dead → 关通道、清欠账、窗降级为无通道窗。
        attach_role(&mut t, &mut p, 77, gp::WM_ROLE_APP);
        p.full.push(e55);
        let (_w77, _) = create_via_app(&mut t, &mut p, 77, gp::WM_LAYER_APP); // 55 被收起，VIS(HIDE) 满欠账
        assert!(t.has_vis_pending());
        p.full.clear();
        p.dead.push(e55);
        t.sweep_evt(&mut p);
        assert!(!t.has_vis_pending(), "病态通道：欠账作废");
        assert!(p.closed.contains(&e55), "病态属主通道被关闭");
    }

    // —— 系统栏与安全区契约（2026-12-03）：安全区推导 / 铺到边互斥 / 墨色 / 回顶 ——

    /// 发一次 OP_WM_INSETS 并取回应答里的安全区。
    fn insets_of(t: &mut WmTable, p: &mut MiniPort, ch: Handle) -> gp::WmInsets {
        let mut req = [0u8; 4];
        let n = gp::encode_wm_insets_req(&mut req);
        let before = p.replies.len();
        t.handle_wm(p, ch, &req[..n], &[]);
        let (rc, rep) = p.replies[before].clone();
        assert_eq!(rc, ch);
        match gp::parse_wm_insets_rep(&rep) {
            Some(Ok(ins)) => ins,
            other => panic!("insets rep bad: {other:?}"),
        }
    }

    /// 带任意 flags/group 的建窗助手（控制通道 CH_WM 直达）。
    fn create_flags(t: &mut WmTable, p: &mut MiniPort, layer: u8, flags: u8, group: u8, geom: (u16, u16, u16, u16)) -> u16 {
        let req = gp::WmCreateReq { layer, flags, parent: 0, group, x: geom.0, y: geom.1, w: geom.2, h: geom.3 };
        let mut f = [0u8; 16];
        let n = gp::encode_wm_create_req(&mut f, &req).expect("create encode");
        let before = p.gifts.len();
        t.handle_wm(p, CH_WM, &f[..n], &[]);
        assert_eq!(p.gifts.len(), before + 1, "create acked");
        gp::parse_wm_create_ack(&p.gifts[before].1).expect("create ack")
    }

    #[test]
    fn insets_follow_visible_system_windows() {
        let (mut t, mut p) = mk(); // 800x600
        assert_eq!(insets_of(&mut t, &mut p, CH_WM), gp::WM_INSETS_ZERO, "空表全零");
        let status = create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_STATUS, (0, 0, 800, 44));
        let nav = create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_NAV, (0, 556, 800, 44));
        let ins = insets_of(&mut t, &mut p, CH_WM);
        assert_eq!((ins.status_top, ins.nav_bottom), (44, 44));
        assert_eq!(ins.src, gp::INSETS_SRC_STATUS | gp::INSETS_SRC_NAV);
        assert_eq!((ins.cutout_left, ins.cutout_right, ins.ime_bottom), (0, 0, 0));
        // 隐藏状态栏：顶安全区归零，来源位同步撤。
        let mut sf = [0u8; 20];
        let hide = gp::WmSetReq { mask: gp::WM_SET_F_VIS, window_id: status, x: 0, y: 0, w: 0, h: 0, vis: gp::WM_VIS_HIDE, z: 0 };
        let n = gp::encode_wm_set_req(&mut sf, &hide).unwrap();
        t.handle_wm(&mut p, CH_WM, &sf[..n], &[]);
        let ins = insets_of(&mut t, &mut p, CH_WM);
        assert_eq!((ins.status_top, ins.nav_bottom), (0, 44));
        assert_eq!(ins.src, gp::INSETS_SRC_NAV);
        // 显示回来 + 销掉导航带：只剩顶。
        let mut sf = [0u8; 20];
        let show = gp::WmSetReq { vis: gp::WM_VIS_SHOW, ..hide };
        let n = gp::encode_wm_set_req(&mut sf, &show).unwrap();
        t.handle_wm(&mut p, CH_WM, &sf[..n], &[]);
        let mut df = [0u8; 8];
        let dn = gp::encode_wm_destroy_req(&mut df, nav);
        t.handle_wm(&mut p, CH_WM, &df[..dn], &[]);
        let ins = insets_of(&mut t, &mut p, CH_WM);
        assert_eq!((ins.status_top, ins.nav_bottom, ins.src), (44, 0, gp::INSETS_SRC_STATUS));
        // OVERLAY 角色不缩安全区。
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_OVERLAY, (100, 200, 400, 100));
        assert_eq!(insets_of(&mut t, &mut p, CH_WM), ins, "overlay ignored");
        // 无角色的老系统窗按几何兜底：贴顶 = 状态栏、贴底 = 导航带。
        let (mut t, mut p) = mk();
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, 0, (0, 0, 800, 117));
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, 0, (0, 465, 800, 135));
        let ins = insets_of(&mut t, &mut p, CH_WM);
        assert_eq!((ins.status_top, ins.nav_bottom, ins.src), (117, 135, gp::INSETS_SRC_STATUS | gp::INSETS_SRC_NAV));
    }

    /// 安全区与 AVOID_SYS 有效矩形逐边一致：同一张表下，避让窗的矩形 = 整屏减去
    /// 安全区，铺到边窗的矩形 = 整屏。
    #[test]
    fn insets_agree_with_avoid_sys_effective_rect() {
        let (mut t, mut p) = mk(); // 800x600
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_STATUS, (0, 0, 800, 44));
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_NAV, (0, 556, 800, 44));
        let avoid = create_flags(&mut t, &mut p, gp::WM_LAYER_APP, gp::WM_CREATE_F_AVOID_SYS, 0, (0, 0, 800, 600));
        let full = create_flags(&mut t, &mut p, gp::WM_LAYER_APP, gp::WM_CREATE_F_EDGE_TO_EDGE, 0, (0, 0, 800, 600));
        let s = table_get(&mut t, &mut p);
        let ent = |id: u16| s.entries.iter().take(s.count).find(|e| e.id == id).copied().unwrap();
        assert_eq!((ent(avoid).x, ent(avoid).y, ent(avoid).w, ent(avoid).h), (0, 44, 800, 512));
        assert_eq!((ent(full).x, ent(full).y, ent(full).w, ent(full).h), (0, 0, 800, 600));
        assert!(gp::wm_win_edge_to_edge(&ent(full)));
        assert!(!gp::wm_win_edge_to_edge(&ent(avoid)));
        assert_eq!(gp::wm_win_sys_role(&s.entries[0]), gp::WM_SYS_ROLE_STATUS, "role rides in group");
        assert_eq!(gp::wm_win_sys_role(&ent(full)), gp::WM_SYS_ROLE_NONE, "app window has no role");
    }

    #[test]
    fn edge_to_edge_is_exclusive_with_avoid_sys() {
        let (mut t, mut p) = mk();
        let req = gp::WmCreateReq {
            layer: gp::WM_LAYER_APP,
            flags: gp::WM_CREATE_F_AVOID_SYS | gp::WM_CREATE_F_EDGE_TO_EDGE,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 800,
            h: 600,
        };
        let mut f = [0u8; 16];
        let n = gp::encode_wm_create_req(&mut f, &req).unwrap();
        let before = p.gifts.len();
        t.handle_wm(&mut p, CH_WM, &f[..n], &[]);
        assert_eq!(p.gifts.len(), before, "no window created");
        let (_, rep) = p.replies.last().unwrap();
        assert_eq!(gp::parse_status_rep(&rep), Some(gp::ST_BAD));
        let s = table_get(&mut t, &mut p);
        assert_eq!(s.count, 0);
    }

    #[test]
    fn bar_style_follows_create_flags_and_updates_live() {
        let (mut t, mut p) = mk();
        let w = create_flags(
            &mut t,
            &mut p,
            gp::WM_LAYER_APP,
            gp::WM_CREATE_F_EDGE_TO_EDGE | gp::WM_CREATE_F_STATUS_DARK_INK,
            0,
            (0, 0, 800, 600),
        );
        let ink_of = |t: &mut WmTable, p: &mut MiniPort| {
            let s = table_get(t, p);
            let e = s.entries.iter().take(s.count).find(|e| e.id == w).copied().unwrap();
            gp::wm_win_ink(&e)
        };
        assert_eq!(ink_of(&mut t, &mut p), gp::WM_BAR_F_STATUS_DARK_INK);
        let v0 = table_get(&mut t, &mut p).version;
        // 改墨色：表版本 bump（显示服务订阅表变更即时翻色）。
        let mut f = [0u8; 8];
        let n = gp::encode_wm_bar_style_req(&mut f, w, gp::WM_BAR_F_NAV_DARK_INK).unwrap();
        let before = p.replies.len();
        t.handle_wm(&mut p, CH_WM, &f[..n], &[]);
        assert_eq!(gp::parse_status_rep(&p.replies[before].1), Some(gp::ST_OK));
        assert_eq!(ink_of(&mut t, &mut p), gp::WM_BAR_F_NAV_DARK_INK);
        assert!(table_get(&mut t, &mut p).version > v0);
        // 同值幂等：不 bump。
        let v1 = table_get(&mut t, &mut p).version;
        t.handle_wm(&mut p, CH_WM, &f[..n], &[]);
        assert_eq!(table_get(&mut t, &mut p).version, v1);
        // 不认识的窗与野值位。
        let mut f = [0u8; 8];
        let n = gp::encode_wm_bar_style_req(&mut f, 999, 0).unwrap();
        let before = p.replies.len();
        t.handle_wm(&mut p, CH_WM, &f[..n], &[]);
        assert_eq!(gp::parse_status_rep(&p.replies[before].1), Some(gp::ST_NOENT));
        assert!(gp::encode_wm_bar_style_req(&mut f, w, 0x04).is_none());
    }

    #[test]
    fn scroll_top_reaches_focused_app_owner_only() {
        let (mut t, mut p) = mk();
        let mut req = [0u8; 4];
        let n = gp::encode_wm_scroll_top_req(&mut req);
        let before = p.replies.len();
        t.handle_wm(&mut p, CH_WM, &req[..n], &[]);
        assert_eq!(gp::parse_status_rep(&p.replies[before].1), Some(gp::ST_NOENT), "no focus: NOENT");
        attach_role(&mut t, &mut p, 66, gp::WM_ROLE_APP);
        let (w66, e66) = create_via_app(&mut t, &mut p, 66, gp::WM_LAYER_APP);
        let before = p.replies.len();
        t.handle_wm(&mut p, CH_WM, &req[..n], &[]);
        assert_eq!(gp::parse_status_rep(&p.replies[before].1), Some(gp::ST_OK));
        assert_eq!(p.events_on(e66).last().and_then(|f| gp::parse_wm_evt(f)), Some(gp::WmEvt::ScrollTop(w66)));
        // 桌面壳窗持焦不投递：桌面态点状态栏不是「回顶」。
        attach_role(&mut t, &mut p, 77, gp::WM_ROLE_SHELL);
        let (w_desk, _) = create_via_app(&mut t, &mut p, 77, gp::WM_LAYER_APP);
        let _ = w_desk;
        let before = p.replies.len();
        t.handle_wm(&mut p, CH_WM, &req[..n], &[]);
        assert_eq!(gp::parse_status_rep(&p.replies[before].1), Some(gp::ST_NOENT));
    }

    /// 会话口径只数应用窗（APP 层 ∧ 非桌面壳窗）：会话建的系统层窗不计入
    /// n_wins/n_vis，也不成为 SHOW 的目标。
    #[test]
    fn session_counts_only_app_windows() {
        let (mut t, mut p) = mk();
        let s55 = attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        let (w_sys, _) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_SYSTEM);
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_QUERY), Some(Ok((0, 0))), "只有系统层窗 = 没有应用窗");
        let (w_app, _) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_QUERY), Some(Ok((1, 1))));
        // SHOW 的目标 = 应用窗（持焦者）而不是系统层窗。
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_SHOW), Some(Ok((1, 1))));
        let s = table_get(&mut t, &mut p);
        assert_eq!(focused_id(&s), Some(w_app));
        assert_eq!(s.count, 2, "系统层窗仍在表");
        // 已可见已持焦再 SHOW：表不变、版本不 bump。
        let v = s.version;
        assert_eq!(session_op(&mut t, &mut p, s55, gp::WM_SESSION_SHOW), Some(Ok((1, 1))));
        assert_eq!(table_get(&mut t, &mut p).version, v, "无变化不 bump");
        let _ = w_sys;
    }

    /// 建窗/销窗行（契约审查 S-2）：每次建窗一行 `gui-wmd: win + id=… layer=…
    /// WxH+X+Y`（有效几何），销窗一行 `gui-wmd: win - id=…`；建窗行帽 64、
    /// 销窗行帽 256，超帽静默。帽值是报给 gates 车道的数，按字面量钉死
    /// （第二轮驳斥：期望从常量推导时帽改 65 测试照过）。
    #[test]
    fn win_trace_lines_and_caps() {
        assert_eq!(WMD_TRACE_CREATE_MAX, 64, "建窗行帽（对外报的数）");
        assert_eq!(WMD_TRACE_DESTROY_MAX, 256, "销窗行帽（对外报的数）");
        let (mut t, mut p) = mk();
        attach_role(&mut t, &mut p, 90, gp::WM_ROLE_SHELL);
        attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        let (w_bar, _) = create_via_app(&mut t, &mut p, 90, gp::WM_LAYER_SYSTEM);
        let (w_desk, _) = create_via_app(&mut t, &mut p, 90, gp::WM_LAYER_APP);
        let (w_app, _) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        assert_eq!(p.traces, vec![
            format!("gui-wmd: win + id={w_bar} layer=1 800x600+0+0"),
            format!("gui-wmd: win + id={w_desk} layer=0 800x600+0+0"),
            format!("gui-wmd: win + id={w_app} layer=0 800x600+0+0"),
        ]);
        p.traces.clear();
        let mut df = [0u8; 8];
        let dn = gp::encode_wm_destroy_req(&mut df, w_app);
        t.handle_wm(&mut p, 55, &df[..dn], &[]);
        assert_eq!(p.traces, vec![format!("gui-wmd: win - id={w_app}")]);
        // 帽：建窗 64 次之后不再打；销窗 256 次之后不再打（建窗 64 含前三枚、
        // 销窗 256 含上面那一枚）。
        p.traces.clear();
        for _ in 0..300 {
            let (w, _) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
            let mut d = [0u8; 8];
            let n = gp::encode_wm_destroy_req(&mut d, w);
            t.handle_wm(&mut p, 55, &d[..n], &[]);
        }
        let plus = p.traces.iter().filter(|l| l.starts_with("gui-wmd: win + ")).count();
        let minus = p.traces.iter().filter(|l| l.starts_with("gui-wmd: win - ")).count();
        assert_eq!(plus, 64 - 3, "建窗行帽 64（含前三枚）");
        assert_eq!(minus, 256 - 1, "销窗行帽 256（含先销的那一枚）");
    }

    /// 排在 SYSTEM 窗前面的 AVOID_SYS 应用窗：系统窗经 WM_SET 改几何后，同一拍广播的快照里
    /// 该应用窗的有效矩形必须即时按新系统窗裁剪（与 insets 逐边一致，不可滞后一拍）。
    #[test]
    fn recompute_resizing_later_system_window_updates_earlier_avoid_sys() {
        let (mut t, mut p) = mk();
        // 先建 AVOID_SYS 应用窗（槽 0），再建 SYSTEM 状态栏（槽 1）。
        let w_app = create_flags(&mut t, &mut p, gp::WM_LAYER_APP, gp::WM_CREATE_F_AVOID_SYS, 0, (0, 0, 800, 600));
        let w_bar = create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_STATUS, (0, 0, 800, 40));
        let eff_of = |t: &mut WmTable, p: &mut MiniPort, id: u16| {
            let s = table_get(t, p);
            let e = s.entries.iter().take(s.count).find(|e| e.id == id).copied().unwrap();
            (e.x, e.y, e.w, e.h)
        };
        assert_eq!(eff_of(&mut t, &mut p, w_app), (0, 40, 800, 560), "initial avoid_sys clip");
        assert_eq!(t.insets().status_top, 40);

        // 扩大状态栏到 100px：槽 0 应用窗必须在同一拍缩到 y=100, h=500。
        let set_bar = |t: &mut WmTable, p: &mut MiniPort, h: u16| {
            let mut f = [0u8; 20];
            let n = gp::encode_wm_set_req(
                &mut f,
                &gp::WmSetReq {
                    window_id: w_bar,
                    mask: gp::WM_SET_F_GEOM,
                    x: 0,
                    y: 0,
                    w: 800,
                    h,
                    vis: 0,
                    z: 0,
                },
            )
            .unwrap();
            let before = p.replies.len();
            t.handle_wm(p, CH_WM, &f[..n], &[]);
            assert_eq!(gp::parse_status_rep(&p.replies[before].1), Some(gp::ST_OK));
        };
        set_bar(&mut t, &mut p, 100);
        assert_eq!(eff_of(&mut t, &mut p, w_bar), (0, 0, 800, 100));
        assert_eq!(t.insets().status_top, 100);
        assert_eq!(eff_of(&mut t, &mut p, w_app), (0, 100, 800, 500), "grow bar clips earlier avoid_sys immediately");

        // 再缩回 24px：槽 0 应用窗必须在同一拍扩回 y=24, h=576。
        set_bar(&mut t, &mut p, 24);
        assert_eq!(t.insets().status_top, 24);
        assert_eq!(eff_of(&mut t, &mut p, w_app), (0, 24, 800, 576), "shrink bar expands earlier avoid_sys immediately");
    }

    /// 广播拆除病态事件通道时同步清掉该窗的 vis_pending（与 `notify_vis` / `flush_vis_pending` 同律——
    /// 通道已无、欠账发不出去；不清则 `has_vis_pending` 多真到下一拍 `sweep_evt`，服务环白短醒一次）。
    #[test]
    fn dead_evt_in_broadcast_clears_vis_pending() {
        let (mut t, mut p) = mk();
        attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        attach_role(&mut t, &mut p, 66, gp::WM_ROLE_APP);
        let (_w55, e55) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        p.full.push(e55);
        // 建 w66 触发单可见收起 w55，因 e55 满记入 vis_pending。
        let (w66, _) = create_via_app(&mut t, &mut p, 66, gp::WM_LAYER_APP);
        assert!(t.has_vis_pending(), "full evt records vis_pending");
        // e55 转为 Dead，任意一次表变更广播（WM_FOCUS）关闭 e55 时须清 vis_pending。
        p.full.retain(|&h| h != e55);
        p.dead.push(e55);
        let mut f = [0u8; 8];
        let n = gp::encode_wm_focus_req(&mut f, w66);
        t.handle_wm(&mut p, CH_WM, &f[..n], &[]);
        assert!(p.closed.contains(&e55), "broadcast closes dead evt");
        assert!(!t.has_vis_pending(), "dead evt in broadcast clears vis_pending");
    }

    /// OP_WM_SCROLL_TOP 命中病态事件通道拆除时同样清掉该窗的 vis_pending（同上）。
    #[test]
    fn dead_evt_in_scroll_top_clears_vis_pending() {
        let (mut t, mut p) = mk();
        attach_role(&mut t, &mut p, 55, gp::WM_ROLE_APP);
        attach_role(&mut t, &mut p, 66, gp::WM_ROLE_APP);
        let (w55, e55) = create_via_app(&mut t, &mut p, 55, gp::WM_LAYER_APP);
        let (_w66, _) = create_via_app(&mut t, &mut p, 66, gp::WM_LAYER_APP);
        // w55 当前隐藏；先让 e55 满再 SHOW w55，使 w55 既可见持焦又挂着 vis_pending=Some(SHOW)。
        p.full.push(e55);
        let mut sf = [0u8; 20];
        let sn = gp::encode_wm_set_req(
            &mut sf,
            &gp::WmSetReq {
                window_id: w55,
                mask: gp::WM_SET_F_VIS,
                x: 0,
                y: 0,
                w: 0,
                h: 0,
                vis: gp::WM_VIS_SHOW,
                z: 0,
            },
        )
        .unwrap();
        t.handle_wm(&mut p, 55, &sf[..sn], &[]);
        assert!(t.has_vis_pending(), "show on full evt records vis_pending");
        // e55 转为 Dead，SCROLL_TOP 投递拆通道时须清 vis_pending。
        p.full.retain(|&h| h != e55);
        p.dead.push(e55);
        let mut req = [0u8; 4];
        let n = gp::encode_wm_scroll_top_req(&mut req);
        t.handle_wm(&mut p, CH_WM, &req[..n], &[]);
        assert!(p.closed.contains(&e55), "scroll_top closes dead evt");
        assert!(!t.has_vis_pending(), "dead evt in scroll_top clears vis_pending");
    }

    /// OVERLAY 角色的 SYSTEM 层浮窗既不缩安全区，也不应裁剪 AVOID_SYS 应用窗的有效矩形
    /// （安全区与 AVOID_SYS 有效矩形逐边一致）。
    #[test]
    fn overlay_system_window_does_not_clip_avoid_sys_windows() {
        let (mut t, mut p) = mk(); // 800x600
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_STATUS, (0, 0, 800, 44));
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_NAV, (0, 556, 800, 44));
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_OVERLAY, (100, 200, 400, 100));
        let avoid = create_flags(&mut t, &mut p, gp::WM_LAYER_APP, gp::WM_CREATE_F_AVOID_SYS, 0, (0, 0, 800, 600));
        let ins = insets_of(&mut t, &mut p, CH_WM);
        assert_eq!((ins.status_top, ins.nav_bottom), (44, 44), "overlay must not shrink insets");
        let s = table_get(&mut t, &mut p);
        let e = s.entries.iter().take(s.count).find(|e| e.id == avoid).copied().unwrap();
        assert_eq!(
            (e.x, e.y, e.w, e.h),
            (0, 44, 800, 512),
            "overlay system window must not clip avoid_sys app rect"
        );
    }

    /// 窗口会话沙箱隔离：WM_ROLE_APP 通道不能伪造 WM_LAYER_SYSTEM 系统窗、
    /// 不能修改全局 WmStyle，且不能销毁/修改/改写系统栏墨色到非自己名下的窗口。
        // —— G5 刀 2a：Split 布局——两扇 APP 窗各半，SYSTEM 层不动，第三扇起不动 ——

    fn mk_shell_with_two_apps() -> (WmTable, MiniPort, Handle, [u16; 2]) {
        let (mut t, mut p) = mk();
        let shell_ch = 44 as Handle;
        attach_role(&mut t, &mut p, shell_ch, gp::WM_ROLE_SHELL);
        // 两扇 APP 窗——经 CH_WM 建（CREATE 的 ack 带 VMO gift，走 gifts 不走 replies）。
        // req 各自要 800×600 整屏——Split 覆写 eff。
        let w0 = create_flags(&mut t, &mut p, gp::WM_LAYER_APP, 0, 0, (0, 0, 800, 600));
        let w1 = create_flags(&mut t, &mut p, gp::WM_LAYER_APP, 0, 0, (0, 0, 800, 600));
        (t, p, shell_ch, [w0, w1])
    }

    fn eff_of(t: &mut WmTable, p: &mut MiniPort, id: u16) -> (u16, u16, u16, u16) {
        let s = table_get(t, p);
        let e = s.entries.iter().take(s.count).find(|e| e.id == id).copied().unwrap();
        (e.x, e.y, e.w, e.h)
    }

    fn set_hinge_op(t: &mut WmTable, p: &mut MiniPort, ch: Handle, h: gp::Hinge) {
        let mut hb = [0u8; 9];
        let n = gp::encode_wm_hinge_req(&mut hb, &h).unwrap();
        t.handle_wm(p, ch, &hb[..n], &[]);
    }

    fn set_layout_req(t: &mut WmTable, p: &mut MiniPort, ch: Handle, l: gp::WmLayout) {
        let mut ls = [0u8; 8];
        let n = gp::encode_wm_layout_req(&mut ls, Some(l)).unwrap();
        t.handle_wm(p, ch, &ls[..n], &[]);
    }

    // ── G5 刀 3b-1：Free 布局下标题栏跟随所挂 APP 窗 ─────────────────────────────

    fn create_sys_titled(t: &mut WmTable, p: &mut MiniPort, ch: Handle, parent: u16, group: u8) -> u16 {
        let req = gp::WmCreateReq { layer: gp::WM_LAYER_SYSTEM, flags: 0, parent, group, x: 0, y: 0, w: 1, h: 1 };
        let mut f = [0u8; 16];
        let n = gp::encode_wm_create_req(&mut f, &req).unwrap();
        let g0 = p.gifts.len();
        t.handle_wm(p, ch, &f[..n], &[]);
        gp::parse_wm_create_ack(&p.gifts[g0].1).expect("CREATE ack")
    }

    fn set_geom(t: &mut WmTable, p: &mut MiniPort, ch: Handle, wid: u16, g: (u16, u16, u16, u16)) {
        let mut f = [0u8; 20];
        let n = gp::encode_wm_set_req(&mut f, &gp::WmSetReq { mask: gp::WM_SET_F_GEOM, window_id: wid, x: g.0, y: g.1, w: g.2, h: g.3, vis: 1, z: 0 }).unwrap();
        t.handle_wm(p, ch, &f[..n], &[]);
    }

    #[test]
    fn shell_background_does_not_steal_panes_and_taskbar_only_clips_the_selected_rect() {
        let (mut t, mut p) = mk();
        let shell = 44;
        attach_role(&mut t, &mut p, shell, gp::WM_ROLE_SHELL);
        let (desk, _) = create_via_app(&mut t, &mut p, shell, gp::WM_LAYER_APP);
        let app = |t: &mut WmTable, p: &mut MiniPort| create_flags(t, p, gp::WM_LAYER_APP,
            gp::WM_CREATE_F_AVOID_SYS, 0, (0, 0, 800, 600));
        let a = app(&mut t, &mut p);
        let nav = create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_NAV, (0, 540, 800, 60));
        set_layout_req(&mut t, &mut p, shell, gp::WmLayout::SplitV);
        assert_eq!(eff_of(&mut t, &mut p, a), (0, 0, 800, 540));
        let b = app(&mut t, &mut p);
        assert_eq!(eff_of(&mut t, &mut p, b), (0, 0, 398, 540));
        assert_eq!(eff_of(&mut t, &mut p, a), (402, 0, 398, 540));
        assert_eq!(eff_of(&mut t, &mut p, desk).2, 800);
        let c = app(&mut t, &mut p);
        assert_eq!(eff_of(&mut t, &mut p, c), (0, 0, 398, 540), "第三扇聚焦，入第一席");
        set_geom(&mut t, &mut p, CH_WM, nav, (0, 520, 800, 80));
        assert_eq!(eff_of(&mut t, &mut p, c), (0, 0, 398, 520));
        assert_eq!(insets_of(&mut t, &mut p, CH_WM).nav_bottom, 80);
    }

    #[test]
    fn free_title_and_avoid_sys_keep_physical_fold_boundaries() {
        let (mut t, mut p) = mk();
        let a = create_flags(&mut t, &mut p, gp::WM_LAYER_APP, gp::WM_CREATE_F_AVOID_SYS, 0, (10, 60, 700, 520));
        let b = create_flags(&mut t, &mut p, gp::WM_LAYER_APP, gp::WM_CREATE_F_AVOID_SYS, 0, (0, 0, 800, 600));
        let title = create_sys_titled(&mut t, &mut p, CH_WM, a, gp::WM_SYS_F_TITLEBAR);
        create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_NAV, (0, 540, 800, 60));
        set_layout_req(&mut t, &mut p, CH_WM, gp::WmLayout::Free);
        set_hinge_op(&mut t, &mut p, CH_WM, gp::Hinge { x: 350, y: 0, w: 20, h: 0, angle_deg: 90 });
        for _ in 0..2 {
            t.recompute();
            assert_eq!(eff_of(&mut t, &mut p, title), (0, 0, 350, 40));
            assert_eq!(eff_of(&mut t, &mut p, a), (0, 40, 350, 500));
            assert_eq!(eff_of(&mut t, &mut p, b), (370, 0, 430, 540));
        }
        set_hinge_op(&mut t, &mut p, CH_WM, gp::HINGE_NONE);
        assert_eq!(eff_of(&mut t, &mut p, a), (10, 100, 700, 440));
    }

    #[test]
    fn free_layout_titlebar_follows_parent_and_parent_yields() {
        let (mut t, mut p, shell_ch, ids) = mk_shell_with_two_apps();
        // 把 ids[0] 拖到 (100, 50) 600×400（Free 下 req 即自由位置）
        set_geom(&mut t, &mut p, CH_WM, ids[0], (100, 50, 600, 400));
        // 挂一扇标题栏窗到 ids[0]
        let tb = create_sys_titled(&mut t, &mut p, CH_WM, ids[0], gp::WM_SYS_F_TITLEBAR);
        // Fullscreen 下：标题栏走 req（1×1 at 0,0）——不跟随
        assert_eq!(eff_of(&mut t, &mut p, tb), (0, 0, 1, 1), "非 Free 不跟随");
        // SET Free → 标题栏贴 ids[0] 顶 40 高；ids[0] 让位 y+40 h−40
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::Free);
        assert_eq!(t.layout, gp::WmLayout::Free, "Free 放行（刀 3b-1）");
        assert_eq!(eff_of(&mut t, &mut p, tb), (100, 50, 600, 40), "标题栏贴顶 40 高");
        assert_eq!(eff_of(&mut t, &mut p, ids[0]), (100, 90, 600, 360), "APP 窗让位");
        // 另一扇无标题栏的 APP 窗不受影响
        assert_eq!(eff_of(&mut t, &mut p, ids[1]), (0, 0, 800, 600), "无标题栏的窗走 req");
        // 拖 ids[0] → 标题栏跟
        set_geom(&mut t, &mut p, CH_WM, ids[0], (200, 150, 500, 300));
        assert_eq!(eff_of(&mut t, &mut p, tb), (200, 150, 500, 40), "跟随新位置");
        assert_eq!(eff_of(&mut t, &mut p, ids[0]), (200, 190, 500, 260));
        // 回 Fullscreen：标题栏回 req、APP 窗回 req
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::Fullscreen);
        assert_eq!(eff_of(&mut t, &mut p, tb), (0, 0, 1, 1));
        assert_eq!(eff_of(&mut t, &mut p, ids[0]), (200, 150, 500, 300), "APP 窗回 req");
    }

    #[test]
    fn free_layout_titlebar_clamps_to_short_parent() {
        let (mut t, mut p, shell_ch, ids) = mk_shell_with_two_apps();
        set_geom(&mut t, &mut p, CH_WM, ids[0], (0, 0, 600, 20));
        let tb = create_sys_titled(&mut t, &mut p, CH_WM, ids[0], gp::WM_SYS_F_TITLEBAR);
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::Free);
        // 父高 20 < 40：标题栏 = 20 高，APP 窗让位 h−19 = 1（saturating，不归零）
        assert_eq!(eff_of(&mut t, &mut p, tb), (0, 0, 600, 20), "标题栏钳到父高");
        assert_eq!(eff_of(&mut t, &mut p, ids[0]), (0, 19, 600, 1), "APP 窗留 1px");
    }

    #[test]
    fn free_layout_titlebar_without_visible_parent_is_ignored() {
        let (mut t, mut p, shell_ch, ids) = mk_shell_with_two_apps();
        // parent 窗被 HIDE → 标题栏不跟随（CREATE 时 parent 不存在会被 ST_NOENT 拒——那是另一回事）
        let tb = create_sys_titled(&mut t, &mut p, CH_WM, ids[0], gp::WM_SYS_F_TITLEBAR);
        let mut f = [0u8; 20];
        let n = gp::encode_wm_set_req(&mut f, &gp::WmSetReq { mask: gp::WM_SET_F_VIS, window_id: ids[0], x: 0, y: 0, w: 0, h: 0, vis: gp::WM_VIS_HIDE, z: 0 }).unwrap();
        t.handle_wm(&mut p, CH_WM, &f[..n], &[]);
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::Free);
        assert_eq!(eff_of(&mut t, &mut p, tb), (0, 0, 1, 1), "parent 不可见 → 走 req");
        // 普通 SYSTEM 窗（无 TITLEBAR 旗）在 Free 下不跟随
        let plain = create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_STATUS, (0, 0, 800, 44));
        assert_eq!(eff_of(&mut t, &mut p, plain), (0, 0, 800, 44), "无旗 SYSTEM 窗走 req");
    }

    #[test]
    fn split_rects_pure_function_three_states() {
        assert_eq!(split_rects(gp::WmLayout::SplitV, (1088, 1920), 0), [None, None], "0 窗空");
        assert_eq!(split_rects(gp::WmLayout::SplitV, (1088, 1920), 1), [Some((0, 0, 1088, 1920)), None], "1 窗整屏不切");
        // 1088 − 4 = 1084 / 2 = 542：左 0..542、缝 542..546、右 546..1088 = 542
        let [l, r] = split_rects(gp::WmLayout::SplitV, (1088, 1920), 2);
        assert_eq!(l, Some((0, 0, 542, 1920)));
        assert_eq!(r, Some((546, 0, 542, 1920)));
        let [t, b] = split_rects(gp::WmLayout::SplitH, (1088, 1920), 2);
        assert_eq!(t, Some((0, 0, 1088, 958)));
        assert_eq!(b, Some((0, 962, 1088, 958)));
        // 奇数宽：1087 − 4 = 1083 / 2 = 541；右 = 1087 − 541 − 4 = 542（右边多 1px）
        let [l, r] = split_rects(gp::WmLayout::SplitV, (1087, 1920), 3);
        assert_eq!(l, Some((0, 0, 541, 1920)));
        assert_eq!(r, Some((545, 0, 542, 1920)), "奇数宽右边多 1px——第三窗起不参与");
        // Fullscreen/Free 不切
        assert_eq!(split_rects(gp::WmLayout::Fullscreen, (800, 600), 2), [Some((0, 0, 800, 600)), None]);
    }

    /// 铰链喂进 WM 后：半开两窗各占一半（缝 = 带宽），系统窗变化不抹掉铰链；展平回到 split_rects。
    #[test]
    fn wm_hinge_op_relayouts_through_protocol() {
        let (mut t, mut p, shell_ch, ids) = mk_shell_with_two_apps();
        let hinge = gp::Hinge { x: 390, y: 0, w: 20, h: 0, angle_deg: 90 };
        set_hinge_op(&mut t, &mut p, shell_ch, hinge);
        assert_eq!(t.insets().hinge, hinge);
        let a = eff_of(&mut t, &mut p, ids[0]);
        let b = eff_of(&mut t, &mut p, ids[1]);
        let (l, r) = if a.0 == 0 { (a, b) } else { (b, a) };
        assert_eq!((l.0, l.2, r.0, r.2), (0, 390, 410, 390), "缝 = 20px 铰链带");
        // 同一状态再走 OP_WM_INSETS：必须安全返回 21B 并恢复完整铰链块。
        let got = insets_of(&mut t, &mut p, shell_ch);
        assert_eq!(got.hinge, hinge, "HINGE → INSETS 往返");
    }

    #[test]
    fn set_hinge_relayouts_two_windows_and_survives_insets_recompute() {
        let (mut t, mut p, _shell_ch, ids) = mk_shell_with_two_apps();
        // 线上形竖带：x=390 w=20 h=0 angle=90（800 宽屏）→ 左 [0,390)、右 [410,800)。
        t.set_hinge(gp::Hinge { x: 390, y: 0, w: 20, h: 0, angle_deg: 90 });
        let a = eff_of(&mut t, &mut p, ids[0]);
        let b = eff_of(&mut t, &mut p, ids[1]);
        assert!(a != b, "两窗各占一半");
        let (l, r) = if a.0 == 0 { (a, b) } else { (b, a) };
        assert_eq!((l.0, l.2, r.0, r.2), (0, 390, 410, 390), "缝 = 20px 铰链带：l={l:?} r={r:?}");
        assert_eq!((l.3, r.3), (600, 600));
        // 一扇新的 SYSTEM 状态栏出现 → 安全区重算，铰链仍在、两窗位置不变。
        let _sys = create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_STATUS, (0, 0, 800, 44));
        assert_eq!(t.insets().hinge, gp::Hinge { x: 390, y: 0, w: 20, h: 0, angle_deg: 90 }, "系统窗重算不抹铰链");
        assert_eq!(t.insets().status_top, 44, "状态栏照常进安全区");
        // 新系统窗会改焦点/序 → 两窗可能换半，但两半的矩形集合不变。
        let a2 = eff_of(&mut t, &mut p, ids[0]);
        let b2 = eff_of(&mut t, &mut p, ids[1]);
        assert!(
            (a2, b2) == (a, b) || (a2, b2) == (b, a),
            "仍在两半：a2={a2:?} b2={b2:?}"
        );
        // 展平：回到 split_rects（Fullscreen 布局 → 两窗都整屏）。
        t.set_hinge(gp::Hinge { x: 390, y: 0, w: 20, h: 0, angle_deg: 180 });
        assert_eq!(eff_of(&mut t, &mut p, ids[0]), (0, 0, 800, 600));
        assert_eq!(eff_of(&mut t, &mut p, ids[1]), (0, 0, 800, 600));
    }

    #[test]
    fn split_layout_overwrites_two_app_windows_and_leaves_system_layer() {
        let (mut t, mut p, shell_ch, ids) = mk_shell_with_two_apps();
        let app_a = 55 as Handle;
        // 加一扇 SYSTEM 状态栏——Split 不该动它
        let sys_wid = create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_STATUS, (0, 0, 800, 44));
        let _ = app_a;
        // 初态 Fullscreen：两扇 APP eff == req（整屏 800×600）
        assert_eq!(eff_of(&mut t, &mut p, ids[0]), (0, 0, 800, 600));
        assert_eq!(eff_of(&mut t, &mut p, ids[1]), (0, 0, 800, 600));
        // SET SplitV：800−4=796/2=398 → 左 0..398、右 402..800 = 398
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::SplitV);
        assert_eq!(t.layout, gp::WmLayout::SplitV);
        let a = eff_of(&mut t, &mut p, ids[0]);
        let b = eff_of(&mut t, &mut p, ids[1]);
        assert!(a != b, "两窗各占一半");
        assert_eq!(a.2, 398, "宽 = (800−4)/2");
        assert_eq!(b.2, 398);
        assert!(a.0 == 0 && b.0 == 402 || b.0 == 0 && a.0 == 402, "左右各半：a={a:?} b={b:?}");
        // SYSTEM 层不动
        assert_eq!(eff_of(&mut t, &mut p, sys_wid), (0, 0, 800, 44), "SYSTEM 窗 Split 不动");
        // SET SplitH：600−4=596/2=298 → 上 0..298、下 302..600
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::SplitH);
        let a = eff_of(&mut t, &mut p, ids[0]);
        let b = eff_of(&mut t, &mut p, ids[1]);
        assert_eq!(a.3, 298, "高 = (600−4)/2");
        assert_eq!(b.3, 298);
        assert!(a.1 == 0 && b.1 == 302 || b.1 == 0 && a.1 == 302, "上下各半：a={a:?} b={b:?}");
        // 回 Fullscreen：eff 回 req
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::Fullscreen);
        assert_eq!(eff_of(&mut t, &mut p, ids[0]), (0, 0, 800, 600));
        assert_eq!(eff_of(&mut t, &mut p, ids[1]), (0, 0, 800, 600));
        // Free 放行（刀 3b-1）——Split 测试只验三态；Free 的语义见 free_layout_* 测试
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::Free);
        assert_eq!(t.layout, gp::WmLayout::Free, "Free 放行");
        assert_eq!(eff_of(&mut t, &mut p, ids[0]), (0, 0, 800, 600), "Free 下无标题栏的窗走 req");
    }

    #[test]
    fn split_layout_focus_window_takes_first_slot() {
        let (mut t, mut p, shell_ch, ids) = mk_shell_with_two_apps();
        // 把 ids[1] 聚焦到前（z 更小）——用 SESSION_SHOW
        let mut req = [0u8; 8];
        let n = gp::encode_wm_session_req(&mut req, ids[1], gp::WM_SESSION_SHOW).unwrap();
        t.handle_wm(&mut p, shell_ch, &req[..n], &[]);
        set_layout_req(&mut t, &mut p, shell_ch, gp::WmLayout::SplitV);
        let a = eff_of(&mut t, &mut p, ids[0]);
        let b = eff_of(&mut t, &mut p, ids[1]);
        // 焦点窗（ids[1]）应在第一槽（左）
        assert_eq!(b.0, 0, "焦点窗 ids[1] 在左：b={b:?}");
        assert_eq!(a.0, 402, "非焦点 ids[0] 在右：a={a:?}");
    }

#[test]
    fn app_channel_sandbox_blocks_cross_owner_and_sys_layer_forgery() {
        let (mut t, mut p) = mk();
        t.ctl = Some(CH_WM);
        let shell_ch = 44 as Handle;
        let app_a = 55 as Handle;
        let app_b = 66 as Handle;
        attach_role(&mut t, &mut p, shell_ch, gp::WM_ROLE_SHELL);
        attach_role(&mut t, &mut p, app_a, gp::WM_ROLE_APP);
        attach_role(&mut t, &mut p, app_b, gp::WM_ROLE_APP);

        // CH_WM/SHELL 可合法建 SYSTEM 窗
        let sys_wid = create_flags(&mut t, &mut p, gp::WM_LAYER_SYSTEM, 0, gp::WM_SYS_ROLE_STATUS, (0, 0, 800, 44));
        assert_ne!(sys_wid, 0);

        // APP_A 不得伪造 WM_LAYER_SYSTEM
        let mut cf = [0u8; 32];
        let cn_bad = gp::encode_wm_create_req(&mut cf, &gp::WmCreateReq {
            layer: gp::WM_LAYER_SYSTEM, flags: 0, parent: 0, group: 0, x: 0, y: 0, w: 100, h: 100,
        }).unwrap();
        let r0 = p.replies.len();
        t.handle_wm(&mut p, app_a, &cf[..cn_bad], &[]);
        assert_eq!(p.replies[r0].1, vec![gp::ST_BAD], "APP 不得伪造 WM_LAYER_SYSTEM");

        // APP_A 可建自己的 APP 窗
        let (app_a_wid, _) = create_via_app(&mut t, &mut p, app_a, gp::WM_LAYER_APP);

        // APP_B 试图销毁 APP_A 的窗 → ST_BAD 且窗口仍在
        let mut df = [0u8; 8];
        let dn = gp::encode_wm_destroy_req(&mut df, app_a_wid);
        let r2 = p.replies.len();
        t.handle_wm(&mut p, app_b, &df[..dn], &[]);
        assert_eq!(p.replies[r2].1, vec![gp::ST_BAD], "跨属主 DESTROY 必须拒");
        assert!(t.find(app_a_wid).is_some());

        // APP_B 试图 SET 修改 APP_A 几何/显隐 → ST_BAD
        let mut sf = [0u8; 24];
        let sn = gp::encode_wm_set_req(&mut sf, &gp::WmSetReq {
            window_id: app_a_wid, mask: gp::WM_SET_F_VIS, vis: gp::WM_VIS_HIDE, z: 0, x: 0, y: 0, w: 0, h: 0,
        }).unwrap();
        let r3 = p.replies.len();
        t.handle_wm(&mut p, app_b, &sf[..sn], &[]);
        assert_eq!(p.replies[r3].1, vec![gp::ST_BAD], "跨属主 SET 必须拒");

        // APP_B 试图篡改系统窗 bar_style → ST_BAD
        let mut bf = [0u8; 8];
        let bn = gp::encode_wm_bar_style_req(&mut bf, sys_wid, gp::WM_BAR_F_STATUS_DARK_INK).unwrap();
        let r4 = p.replies.len();
        t.handle_wm(&mut p, app_b, &bf[..bn], &[]);
        assert_eq!(p.replies[r4].1, vec![gp::ST_BAD], "跨属主 BAR_STYLE 必须拒");

        // APP_A 试图修改全局样式 → ST_BAD
        let mut stf = [0u8; 16];
        let stn = gp::encode_wm_style_req(&mut stf, Some(&gp::WmStyle {
            dark: true, density_num: 2, density_den: 1, font_permille: 1000, radius_permille: 1000,
        })).unwrap();
        let r5 = p.replies.len();
        t.handle_wm(&mut p, app_a, &stf[..stn], &[]);
        assert_eq!(p.replies[r5].1, vec![gp::ST_BAD], "APP 不得修改全局 WmStyle");

        // SHELL 可合法修改全局样式
        let r5s = p.replies.len();
        t.handle_wm(&mut p, shell_ch, &stf[..stn], &[]);
        assert_eq!(p.replies[r5s].1, vec![gp::ST_OK], "SHELL 修改全局 WmStyle 正常通过");

        // —— G5 刀 1：OP_WM_LAYOUT ——
        // APP_A 查询：放行（与 OP_WM_STYLE 查询同口径——查询无副作用；SET 才门）
        let mut lq = [0u8; 8];
        let lqn = gp::encode_wm_layout_req(&mut lq, None).unwrap();
        let rL = p.replies.len();
        t.handle_wm(&mut p, app_a, &lq[..lqn], &[]);
        assert_eq!(p.replies[rL].1, vec![gp::ST_OK, 0, 0, 0], "APP 查询 LAYOUT 放行（同 STYLE 查询）");
        // APP_A SET：ST_BAD（已挂接 app 不许改全局形态）
        let mut ls0 = [0u8; 8];
        let ls0n = gp::encode_wm_layout_req(&mut ls0, Some(gp::WmLayout::Fullscreen)).unwrap();
        let rL0 = p.replies.len();
        t.handle_wm(&mut p, app_a, &ls0[..ls0n], &[]);
        assert_eq!(p.replies[rL0].1, vec![gp::ST_BAD], "APP SET LAYOUT 拒");
        // SHELL 查询：4B [OK][Fullscreen=0][0][0]
        let rL2 = p.replies.len();
        t.handle_wm(&mut p, shell_ch, &lq[..lqn], &[]);
        assert_eq!(p.replies[rL2].1, vec![gp::ST_OK, 0, 0, 0], "SHELL 查询 LAYOUT 得 Fullscreen");
        assert_eq!(gp::parse_wm_layout_rep(&p.replies[rL2].1), Some(Ok(gp::WmLayout::Fullscreen)));
        // SHELL SET Fullscreen：幂等 OK
        let mut ls = [0u8; 8];
        let lsn = gp::encode_wm_layout_req(&mut ls, Some(gp::WmLayout::Fullscreen)).unwrap();
        let rL3 = p.replies.len();
        t.handle_wm(&mut p, shell_ch, &ls[..lsn], &[]);
        assert_eq!(p.replies[rL3].1, vec![gp::ST_OK], "SHELL SET Fullscreen 幂等 OK");
        // SHELL SET SplitV：刀 2a 放行（这里只有 SYSTEM 窗——无 APP 窗可切，eff 不变）
        let lsn2 = gp::encode_wm_layout_req(&mut ls, Some(gp::WmLayout::SplitV)).unwrap();
        let rL4 = p.replies.len();
        t.handle_wm(&mut p, shell_ch, &ls[..lsn2], &[]);
        assert_eq!(p.replies[rL4].1, vec![gp::ST_OK], "SHELL SET SplitV 放行（刀 2a）");
        assert_eq!(t.snapshot().layout, gp::WmLayout::SplitV);
        // 畸形：act=5 → ST_BAD
        let mut lb = [0u8; 8];
        lb[0] = gp::OP_WM_LAYOUT; lb[1] = 5;
        let rL5 = p.replies.len();
        t.handle_wm(&mut p, shell_ch, &lb, &[]);
        assert_eq!(p.replies[rL5].1, vec![gp::ST_BAD], "畸形 act 拒");
        // 快照含 layout=Fullscreen
        assert_eq!(t.snapshot().layout, gp::WmLayout::SplitV, "快照带 layout（刚 SET 的 SplitV）");

        // APP_A 自己销毁自己的窗口仍正常成功
        let r6 = p.replies.len();
        t.handle_wm(&mut p, app_a, &df[..dn], &[]);
        assert_eq!(p.replies[r6].1, vec![gp::ST_OK], "属主自己 DESTROY 正常通过");
        assert!(t.find(app_a_wid).is_none());
    }

    /// 导航类 op（BACK / SCROLL_TOP / FOCUS）动的是**焦点窗**或全局焦点，所以未受限
    /// 应用通道只及自己名下的窗——与上面沙箱件给 DESTROY / SET 的属主检查同一条线：
    /// 后台应用一条 BACK 就能让前台应用收到返回（不答还被 500ms 兜底收窗）、一点
    /// 回顶就滚别人的列表、一发 FOCUS 就点走或清掉别人的焦点。控制通道与桌面壳
    /// 角色照旧；应用驱动自己的窗也照旧。
    #[test]
    fn app_channel_navigation_ops_only_reach_own_windows() {
        let (mut t, mut p) = mk();
        t.set_control_channel(CH_WM);
        let (shell, app_a, app_b) = (90 as Handle, 55 as Handle, 66 as Handle);
        attach_role(&mut t, &mut p, shell, gp::WM_ROLE_SHELL);
        let s_a = attach_role(&mut t, &mut p, app_a, gp::WM_ROLE_APP);
        let s_b = attach_role(&mut t, &mut p, app_b, gp::WM_ROLE_APP);
        let (w_desk, _) = create_via_app(&mut t, &mut p, shell, gp::WM_LAYER_APP);
        let (w_a, e_a) = create_via_app(&mut t, &mut p, app_a, gp::WM_LAYER_APP);
        let (w_b, e_b) = create_via_app(&mut t, &mut p, app_b, gp::WM_LAYER_APP);

        fn st(t: &mut WmTable, p: &mut MiniPort, ch: Handle, frame: &[u8]) -> u8 {
            let r0 = p.replies.len();
            t.handle_wm(p, ch, frame, &[]);
            assert_eq!(p.replies.len(), r0 + 1, "exactly one reply");
            gp::parse_status_rep(&p.replies[r0].1).expect("status reply")
        }
        fn focus_frame(win: u16) -> ([u8; 8], usize) {
            let mut f = [0u8; 8];
            let n = gp::encode_wm_focus_req(&mut f, win);
            (f, n)
        }
        fn front(t: &mut WmTable, p: &mut MiniPort, sid: u16) {
            assert_eq!(session_op(t, p, sid, gp::WM_SESSION_SHOW), Some(Ok((1, 1))), "one window, visible");
        }
        let (mut back, mut top) = ([0u8; 8], [0u8; 4]);
        let (back_n, top_n) = (gp::encode_wm_back_req(&mut back), gp::encode_wm_scroll_top_req(&mut top));
        let (f_a, f_desk, f_b, f_zero) = (focus_frame(w_a), focus_frame(w_desk), focus_frame(w_b), focus_frame(0));

        // ---- B in the background, A's window holds focus ----
        front(&mut t, &mut p, s_a);
        let s = table_get(&mut t, &mut p);
        assert_eq!((focused_id(&s), vis_of(&s, w_b)), (Some(w_a), Some(false)), "A in front, B hidden");
        let v0 = s.version;

        // BACK: no Back event to A, no fallback armed, A still there after the fallback deadline.
        assert_eq!(st(&mut t, &mut p, app_b, &back[..back_n]), gp::ST_BAD);
        assert!(
            p.events_on(e_a).iter().all(|f| gp::parse_wm_evt(f) != Some(gp::WmEvt::Back(w_a))),
            "no Back delivered to A"
        );
        assert!(t.back_deadline().is_none(), "no fallback armed");
        p.step(600);
        let now = p.now;
        t.on_back_tick(&mut p, now);
        let s = table_get(&mut t, &mut p);
        assert_eq!((focused_id(&s), vis_of(&s, w_a)), (Some(w_a), Some(true)), "A survives the refused Back");

        // SCROLL_TOP: same scope.
        let n_a = p.events_on(e_a).len();
        assert_eq!(st(&mut t, &mut p, app_b, &top[..top_n]), gp::ST_BAD);
        assert_eq!(p.events_on(e_a).len(), n_a, "no ScrollTop delivered to A");

        // FOCUS: A's window and the shell's window are not B's to take; B's own window is
        // hidden (the standing rule); yielding while A holds focus is not B's to do.
        assert_eq!(st(&mut t, &mut p, app_b, &f_a.0[..f_a.1]), gp::ST_BAD);
        assert_eq!(st(&mut t, &mut p, app_b, &f_desk.0[..f_desk.1]), gp::ST_BAD);
        assert_eq!(st(&mut t, &mut p, app_b, &f_b.0[..f_b.1]), gp::ST_BAD);
        assert_eq!(st(&mut t, &mut p, app_b, &f_zero.0[..f_zero.1]), gp::ST_BAD);
        let s = table_get(&mut t, &mut p);
        assert_eq!((focused_id(&s), s.version), (Some(w_a), v0), "refusals leave focus and the table alone");

        // Nothing focused: B's yield has nothing to yield -- OK, and the table does not move.
        assert_eq!(st(&mut t, &mut p, CH_WM, &f_zero.0[..f_zero.1]), gp::ST_OK);
        let s = table_get(&mut t, &mut p);
        assert_eq!(focused_id(&s), None);
        assert_eq!(st(&mut t, &mut p, app_b, &f_zero.0[..f_zero.1]), gp::ST_OK);
        assert_eq!(table_get(&mut t, &mut p).version, s.version, "a no-op yield does not bump");

        // ---- B in front: A is now the one refused ----
        front(&mut t, &mut p, s_b);
        assert_eq!(focused_id(&table_get(&mut t, &mut p)), Some(w_b));
        assert_eq!(st(&mut t, &mut p, app_a, &back[..back_n]), gp::ST_BAD);
        assert_eq!(st(&mut t, &mut p, app_a, &top[..top_n]), gp::ST_BAD);
        assert_eq!(st(&mut t, &mut p, app_a, &f_b.0[..f_b.1]), gp::ST_BAD);
        assert_eq!(st(&mut t, &mut p, app_a, &f_zero.0[..f_zero.1]), gp::ST_BAD);
        assert!(
            p.events_on(e_b).iter().all(|f| gp::parse_wm_evt(f) != Some(gp::WmEvt::Back(w_b))),
            "no Back delivered to B"
        );
        assert!(t.back_deadline().is_none());
        assert_eq!(focused_id(&table_get(&mut t, &mut p)), Some(w_b), "B keeps its focus");

        // ---- B drives its own window exactly as before ----
        assert_eq!(st(&mut t, &mut p, app_b, &f_zero.0[..f_zero.1]), gp::ST_OK, "yield own focus");
        assert_eq!(focused_id(&table_get(&mut t, &mut p)), None);
        assert_eq!(st(&mut t, &mut p, app_b, &f_b.0[..f_b.1]), gp::ST_OK, "take own focus");
        assert_eq!(focused_id(&table_get(&mut t, &mut p)), Some(w_b));
        assert_eq!(st(&mut t, &mut p, app_b, &top[..top_n]), gp::ST_OK);
        assert_eq!(
            p.events_on(e_b).last().and_then(|f| gp::parse_wm_evt(f)),
            Some(gp::WmEvt::ScrollTop(w_b))
        );
        assert_eq!(st(&mut t, &mut p, app_b, &back[..back_n]), gp::ST_OK);
        assert_eq!(gp::parse_wm_evt(p.events_on(e_b).last().unwrap()), Some(gp::WmEvt::Back(w_b)));
        assert!(t.back_deadline().is_some(), "a self Back arms the fallback as before");

        // ---- Privileged callers are unchanged ----
        front(&mut t, &mut p, s_a);
        assert_eq!(focused_id(&table_get(&mut t, &mut p)), Some(w_a));
        assert_eq!(st(&mut t, &mut p, CH_WM, &f_desk.0[..f_desk.1]), gp::ST_OK);
        assert_eq!(focused_id(&table_get(&mut t, &mut p)), Some(w_desk), "control channel focuses the shell window");
        assert_eq!(st(&mut t, &mut p, CH_WM, &f_zero.0[..f_zero.1]), gp::ST_OK, "control channel yields unconditionally");
        assert_eq!(focused_id(&table_get(&mut t, &mut p)), None);
        assert_eq!(st(&mut t, &mut p, CH_WM, &f_a.0[..f_a.1]), gp::ST_OK);
        assert_eq!(st(&mut t, &mut p, CH_WM, &top[..top_n]), gp::ST_OK);
        assert_eq!(gp::parse_wm_evt(p.events_on(e_a).last().unwrap()), Some(gp::WmEvt::ScrollTop(w_a)));
        assert_eq!(st(&mut t, &mut p, CH_WM, &back[..back_n]), gp::ST_OK);
        assert_eq!(gp::parse_wm_evt(p.events_on(e_a).last().unwrap()), Some(gp::WmEvt::Back(w_a)));
        // Shell role channel: same.
        assert_eq!(st(&mut t, &mut p, shell, &f_zero.0[..f_zero.1]), gp::ST_OK);
        assert_eq!(focused_id(&table_get(&mut t, &mut p)), None);
        assert_eq!(st(&mut t, &mut p, shell, &f_a.0[..f_a.1]), gp::ST_OK);
        assert_eq!(st(&mut t, &mut p, shell, &top[..top_n]), gp::ST_OK);
        assert_eq!(st(&mut t, &mut p, shell, &back[..back_n]), gp::ST_OK);
    }

    /// `OP_WM_DETACH` 的按号寻址（号 = wmd 表项值）只认两种来路：号就是到达通道
    /// 自己，或控制通道 / 桌面壳。未受限应用通道拿别家的表项值发 DETACH 回
    /// `ST_BAD`——别家的通道、会话与名下窗口原样不动，自己也没有被回落成自摘
    /// （否则一条 DETACH 就把别家整个会话销掉，绕过 DESTROY 的属主检查）。
    #[test]
    fn app_channel_cannot_detach_another_session_by_handle() {
        let (mut t, mut p) = mk();
        t.set_control_channel(CH_WM);
        let (shell, app_a, app_b) = (90 as Handle, 55 as Handle, 66 as Handle);
        attach_role(&mut t, &mut p, shell, gp::WM_ROLE_SHELL);
        let s_a = attach_role(&mut t, &mut p, app_a, gp::WM_ROLE_APP);
        attach_role(&mut t, &mut p, app_b, gp::WM_ROLE_APP);
        let (w_a, _) = create_via_app(&mut t, &mut p, app_a, gp::WM_LAYER_APP);
        let (w_b, _) = create_via_app(&mut t, &mut p, app_b, gp::WM_LAYER_APP);

        fn detach(t: &mut WmTable, p: &mut MiniPort, ch: Handle, srv_handle: u32) -> u8 {
            let mut f = [0u8; 5];
            let n = gp::encode_wm_detach_req(&mut f, srv_handle);
            let r0 = p.replies.len();
            t.handle_wm(p, ch, &f[..n], &[]);
            assert_eq!(p.replies.len(), r0 + 1, "exactly one reply");
            gp::parse_status_rep(&p.replies[r0].1).expect("status reply")
        }
        // 在册的应用通道数（wait_set_needed 数的是窗事件端 + 订阅槽 + 应用通道，不是它）。
        fn attached(t: &WmTable) -> usize {
            let mut hs = [0 as Handle; 16];
            t.apps_handles(&mut hs)
        }

        // B quotes the table entry of A's channel.
        let v0 = table_get(&mut t, &mut p).version;
        assert_eq!(detach(&mut t, &mut p, app_b, app_a as u32), gp::ST_BAD);
        assert!(!p.closed.contains(&app_a), "A's channel stays open");
        assert!(!p.closed.contains(&app_b), "B did not detach itself by fallback");
        let s = table_get(&mut t, &mut p);
        assert_eq!((vis_of(&s, w_a), vis_of(&s, w_b)), (Some(false), Some(true)), "both windows still listed");
        assert_eq!(s.version, v0, "a refusal does not touch the table");
        assert_eq!(session_op(&mut t, &mut p, s_a, gp::WM_SESSION_QUERY), Some(Ok((1, 0))), "A's session is still registered");
        assert_eq!(attached(&t), 3, "shell + A + B still attached");

        // Shell role may still detach anyone by number (svcmgr收口 / launcher 形).
        assert_eq!(detach(&mut t, &mut p, shell, app_a as u32), gp::ST_OK);
        assert!(p.closed.contains(&app_a), "A's channel closed");
        assert_eq!(session_op(&mut t, &mut p, s_a, gp::WM_SESSION_QUERY), Some(Err(gp::ST_NOENT)));
        assert_eq!(vis_of(&table_get(&mut t, &mut p), w_a), None, "A's window went with its session");

        // A third app in front quoting B: refused the same way.
        let app_d = 77 as Handle;
        attach_role(&mut t, &mut p, app_d, gp::WM_ROLE_APP);
        let _ = create_via_app(&mut t, &mut p, app_d, gp::WM_LAYER_APP);
        assert_eq!(detach(&mut t, &mut p, app_d, app_b as u32), gp::ST_BAD);
        assert!(!p.closed.contains(&app_b));
        assert_eq!(vis_of(&table_get(&mut t, &mut p), w_b), Some(false), "B's window is still listed");

        // Control channel by number, self by own number, self by arrival channel: unchanged.
        assert_eq!(detach(&mut t, &mut p, CH_WM, app_b as u32), gp::ST_OK);
        assert!(p.closed.contains(&app_b));
        assert_eq!(vis_of(&table_get(&mut t, &mut p), w_b), None);
        assert_eq!(detach(&mut t, &mut p, app_d, app_d as u32), gp::ST_OK, "own number is a self detach");
        assert!(p.closed.contains(&app_d));
        assert_eq!(attached(&t), 1, "only the shell is left");
        let app_e = 88 as Handle;
        attach_role(&mut t, &mut p, app_e, gp::WM_ROLE_APP);
        assert_eq!(detach(&mut t, &mut p, app_e, 0xDEAD_BEEF), gp::ST_OK, "no numeric match: arrival channel");
        assert!(p.closed.contains(&app_e));
        assert_eq!(attached(&t), 1);
    }

    /// `OP_WM_CREATE` 的父窗：未受限应用通道只能把窗挂到自己名下的窗下（在册的
    /// 别家窗回 `ST_BAD`）；控制通道与桌面壳照旧可以挂到任何窗下；不在册的父窗
    /// 对谁都仍是 `ST_NOENT`。表快照里的 `parent` 是给读表的人认亲用的。
    #[test]
    fn app_channel_cannot_parent_onto_another_owners_window() {
        let (mut t, mut p) = mk();
        t.set_control_channel(CH_WM);
        let (shell, app_a, app_b) = (90 as Handle, 55 as Handle, 66 as Handle);
        attach_role(&mut t, &mut p, shell, gp::WM_ROLE_SHELL);
        attach_role(&mut t, &mut p, app_a, gp::WM_ROLE_APP);
        attach_role(&mut t, &mut p, app_b, gp::WM_ROLE_APP);
        let (w_desk, _) = create_via_app(&mut t, &mut p, shell, gp::WM_LAYER_APP);
        let (w_a, _) = create_via_app(&mut t, &mut p, app_a, gp::WM_LAYER_APP);

        // 建一枚 APP 层窗（`parent` 如给）；Ok = 新窗号，Err = 1B 状态。
        fn create_parented(t: &mut WmTable, p: &mut MiniPort, ch: Handle, parent: u16) -> Result<u16, u8> {
            let req = gp::WmCreateReq { layer: gp::WM_LAYER_APP, flags: 0, parent, group: 0, x: 0, y: 0, w: 800, h: 600 };
            let mut f = [0u8; 16];
            let n = gp::encode_wm_create_req(&mut f, &req).unwrap();
            let (g0, r0) = (p.gifts.len(), p.replies.len());
            t.handle_wm(p, ch, &f[..n], &[]);
            assert_eq!(p.gifts.len() + p.replies.len(), g0 + r0 + 1, "exactly one ack or status");
            if p.gifts.len() > g0 {
                return Ok(gp::parse_wm_create_ack(&p.gifts[g0].1).expect("CREATE ack"));
            }
            Err(gp::parse_status_rep(&p.replies[r0].1).expect("status reply"))
        }
        fn parent_of(s: &gp::WmSnapshot, wid: u16) -> Option<u16> {
            (0..s.count as usize).find(|&i| s.entries[i].id == wid).map(|i| s.entries[i].parent)
        }

        let v0 = table_get(&mut t, &mut p).version;
        assert_eq!(create_parented(&mut t, &mut p, app_b, w_a), Err(gp::ST_BAD), "A's window is not B's to parent onto");
        assert_eq!(create_parented(&mut t, &mut p, app_b, w_desk), Err(gp::ST_BAD), "nor is the shell's");
        assert_eq!(table_get(&mut t, &mut p).version, v0, "refusals do not touch the table");

        let w_b = create_parented(&mut t, &mut p, app_b, 0).expect("top-level window");
        let w_bc = create_parented(&mut t, &mut p, app_b, w_b).expect("own window may be the parent");
        assert_eq!(parent_of(&table_get(&mut t, &mut p), w_bc), Some(w_b));

        let w_ctl = create_parented(&mut t, &mut p, CH_WM, w_a).expect("control channel may parent onto anyone's window");
        assert_eq!(parent_of(&table_get(&mut t, &mut p), w_ctl), Some(w_a));
        let w_sh = create_parented(&mut t, &mut p, shell, w_b).expect("shell role may parent onto anyone's window");
        assert_eq!(parent_of(&table_get(&mut t, &mut p), w_sh), Some(w_b));

        assert_eq!(create_parented(&mut t, &mut p, CH_WM, 0x7FFF), Err(gp::ST_NOENT));
        assert_eq!(create_parented(&mut t, &mut p, app_b, 0x7FFF), Err(gp::ST_NOENT));
    }
}
