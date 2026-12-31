//! frameloop —— launcher 帧循环特化（GUI-8 段③ W2，docs/GUI-8实施设计
//! 草案.md §4 段③「长活帧循环 embedder」；波3-件⑦ 起帧循环骨架抽入
//! appshell::pump——本模块经 [`LoopHost`]（appshell::pump::HostHooks 实现）
//! 注入 launcher 特化，操作序逐字保真）。
//!
//! 帧循环体（骨架在 appshell::pump，特化在此）：
//!
//! ```text
//! pump::run(起振) → loop {
//!   on_head：armed 过期复位 → 状态栏时钟续摆（分钟字变才动笔）
//!   [pump] input 收/挂 → pump_input → on_msgs（五键导航/tab 命中优先，
//!     槽命中 → APP_SPAWN；pager.on_msg → 翻页 rehang）；键盘帧 →
//!     on_key（keynav 重组 ESC 序列——桌面态上/下键落 pager 相邻页）
//!   on_tick：pager.tick（snap 动画步进）
//!   [pump] render → SUBMIT（surface_id=0xFFFF 系统面豁免——guifbd
//!     波3-件② 带裁剪）→ FRAME_CALLBACK → RELEASE → on_presented
//!     （`LAUNCH ok` 首帧恰一次）→ vote
//!   on_frame：selftest 状态机（`PAGE ok n=2`）→ click-ready 谓词
//!   [pump] wait_many（deadline 含 armed 窗——extra_deadline）
//! }
//! ```
//!
//! **稳态 = 非燃 CPU 阻塞形**：Idle 相 10s IDLE 帽单次睡满（骨架面）；
//! 时钟续摆每轮回读 CLOCK_REALTIME——分钟界最迟 10s 内换字。
//!
//! **自测**（裁决七：合成注入在 push_pointer = 逻辑真线）：首帧
//! FRAME_CALLBACK 过链 → `LAUNCH ok`；合成 swipe ×2（视口广义坐标，
//! 4 事件 1ms 间隔 → MOVE 滑窗 span=1ms < RESAMPLE_MIN_DELTA_MS=2ms
//! 恒 None 直通——原始坐标保真；位移 0.41·vp_w > 0.4·vp_w 翻页阈 +
//! 速度环远超 500px/s fling 阈，双判据同向）各落定 → `PAGE ok n=2`。
//!
//! **自测门**（I3 性能止血）：`smoke ∨ 壁钟注入缺席` 才跑——gui8 三靴
//!（A 双靴/B 常态对照/--normal-boot 常态隔离）与 smoke-image EFI 靴全在
//! 断言面且全无 `opt/berry/rtc` 注入（PAGE ok 照打）；宿主 berry 真实
//! 交互路恒注 rtc → WaitFirst 短路 Done，开机零 swipe——两轮 swipe 与
//! 真实输入同队列相撞的开机「点不动」窗消失（判据全账见 [`run`] 头注）。
//!
//! **段④ 点击面（真实输入 → APP_SPAWN）**：`Msg::Click` 槽命中 →
//! `app_cli_h()!=0` 时真发 APP_SPAWN；**首例 ok 回执恰一次**打 `CLICK
//! ok n=1`——**仅当 `smoke` 为真**（main 经 GUI8.SMK 精确载荷判定）。
//! 失败回执维持 eprintln 诊断、零标记——spawn 是旁路动作，不打断帧循环。
//! **正常交互 boot（smoke=false）点击照常 spawn，但 CLICK 行与 click
//! ready 行都不打**（冻结相 app_cli_h()==0 更早退：零 RPC 零打印）。
//! **前台态点击门**：没有合成器、应用窗开盖后桌面命中面仍活着，连点会被误读成连环 spawn
//! （svcmgr `APP_SPAWN_LIVE_MAX` 槽被同 app 烧尽后一切 APP_SPAWN 拒「app slots」）。
//! 点击先查表（TABLE_GET），非自 APP 可见窗在场 = 前台态整击吞掉（`fg_gate_tap`）不落
//! spawn 面；失败 ack 一律 eprintln loud（原静默吞 = 用户零反馈的「无反应」面）。
//! **输入代答路由（简报 S5，[`crate::inputfeed`]）**：启动器是 inputd 的唯一消费者；应用各持一条
//! 专属输入通道（svcmgr 建、服务端那端随 APP_SPAWN 回执交本进程），在前台时内容带的指针帧与
//! 键盘帧经泵的截流钩子（[`LoopHost::on_pointer_frame`] / [`LoopHost::on_key_frame`]）换成窗内
//! 坐标投给它的 feeder，应用发来的 INPUT_POLL 由本进程代答（[`LoopHost::feed_service`]：
//! 有事件立刻答、没事件驻留至多 30 秒后答 `ST_EAGAIN`）；状态栏与导航带里的事件恒归启动器。
//! 前台应用正在收输入时启动器不出自己的带内帧（呼吸灯与时钟让路，[`inputfeed::band_may_draw`]）：
//! 出帧链路（SUBMIT 到 RELEASE）期间回环顶的输入收发与代答要停 1 到 4 毫秒，应用正在收输入时
//! 没必要付这一停——这是缩短前台态输入停顿的纵深，不是丢键的根因（净件上拿掉让路也不丢键）。
//! `launcher: click ready` 非标记行 = 宿主注入的**状态谓词**门（规则/07
//! A32 禁睡等竞速）：`PAGE ok` 后 `snap_to(0)` 落位且其后已再呈一帧
//!（presented 增长——吸附完成帧已出，命中面回到 page 0 的 app 格）
//! 才打，且同样仅限 `smoke`；恰一次；`hi==0`（无 input gift）恒不打。
//!
//! **语义回执（#98 / #107，同门同拍）**：上面同一采样点（成功呈现回执）
//! 在冒烟门内另发两类串口记录，均不额外唤醒、不导出任意应用的树——
//! `launcher: SEMFRAME <帧号> <104 hex>` = 当前页锚（四条规则归 #98，此处
//! 不动）；`launcher: SEMTARGET <帧号> <104 hex>` = APPDEMO 所在 page0 输入
//! 格的单条真实 P0 记录（[`smoke_semantic_target`]，仅 Done 态样本 = 点击前
//! 末帧发一条，供宿主 `berry semantic-tap` 冒烟锚定）。常态（无哨兵）零采样
//! 零打印。
//!
//! 裁决四-c（输入拓扑）：真实输入订阅 = 段④（input extras 冻结相结构
//! 性缺席）；裁决四-e（归属）：状态栏/壁纸/桌面全在 launcher 进程内。
//!
//! **状态栏双指示灯（塞班式，2026-11-22）**：时钟旁两枚 Text 空槽（建树
//! 零宽视觉缺席，scene::build_status_bar 预留组宽——左组前面的成员位置恒稳；
//! 2026-12-02 顶栏改主流排布起它们跟在左组的时钟之后）。
//! ①加载灯：点击 spawn 只置 `pending_spawn` + 点灯（"*"），本拍 render
//! 出帧后**下一拍 on_head 首位真发** APP_SPAWN——阻塞 RPC 期间屏上灯
//! 常亮（单线程泵被 RPC 楔住无法翻帧，闪烁不可达——最小改动形取常亮），
//! ack 归来即熄（`spawn_by_id_inner` 返回后清除）。②运行呼吸灯：spawn
//! 成功回执点火，此后 1Hz 表查（TABLE_GET——可见非自 APP 窗在场才续亮）
//! + 翻相位（"o"↔""——1fps 微脉动，每拍一醒一微 damage 帧）；表空/查败
//! 即熄。APP_CHILDREN 真值 launcher 无协议面不可见，以 wm 表可见窗近似
//!（=「app 画面在场」的用户可见真值）。
//!
//! **前台真值（契约 C3）**：启动器只认一个「有没有应用在前台」的真值 = [`appshell::fg::foreground`]（= 协议单源 [`gp::wm_foreground_app`]：窗表里存在可见的、不带桌面旗标 [`gp::WM_WIN_F_DESKTOP`] 的 APP 层窗；旗标由 wmd 按挂接角色打在启动器自己的窗上，本侧不记自己的窗号）。
//! 真值来自 wmd 窗表，经四条路刷新：表变更事件（启动器经 [`gp::OP_WM_SUBSCRIBE`] 订阅，事件端进泵的等待集——[`LoopHost::drain_table_events`] 醒了即查一次；事件帧尽力而为、满即丢，所以下面三条照旧）、拉起回执到手即查一次并开观察窗（[`LoopHost::flush_pending_spawn`]）、前台态与观察窗内 2 Hz 轮询、导航键后 100 ms 快查（[`LoopHost::on_head`] 表查拍）、点击时的自愈门（[`LoopHost::fg_gate_tap`]）。
//! 查败与桌面态分开：查败不改态、不重画、100 ms 后重查（[`appshell::fg::FgState::retry_fast`]）。
//! 真 = 前台态：时钟换字与加载灯、呼吸灯的翻字还回状态栏左组整组的 damage，关机键只还回
//! 自己那一格（左组里的改动标容器，不标成员自己——见 LAMP_OFF）（[`LoopHost::flush_band`] 在 on_tick 末位把整视口 damage 丢掉后只重新 invalidate 带内改文节点），空集 wake、翻页手势、键盘翻页、内容带点击、组件事件都不产生内容带的 damage、不触发 spawn、不改设置；表变了（应用退场或被回收、导航键收窗）= 离前台，整帧重画回桌面。
//! 导航键在前台态照常可达：返回键走 wmd 的返回键协议（[`gp::OP_WM_BACK`]——由 wmd 交给焦点窗属主，不消费则 500ms 兜底收窗；本侧只发并按表查结果收口），主页键把可见应用窗收起进后台回桌面，多任务键打开或关闭卡片切换器（不再直接拉起应用）。
//! 「点到应用窗就销窗」的旧行为（原 on_covered_tap）已去掉。

use berry_appshell as appshell;
use berry_appproto as ap;
use berry_guiproto as gp;
use gp::tree_query::swipe::{Status as SwipeStatus, Swipe};
use berry_libc::io::{app_cli_h, self_vmar_h};
use berry_sys::{
    berry_boot_event, berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close, berry_power_off, berry_vmo_get_size, berry_vmo_write, Handle,
    BERRY_ERR_AGAIN, BERRY_ERR_BUSY, CLOCK_REALTIME,
};
// 开机双模式（契约 §6.1 第 27/28 行）：表订阅毕投 LAUNCH_ROUTE、`LAUNCH ok` 同点投
// DESKTOP（终态）——阶段号取 berry-telface 的号镜像（与 berry-bootprogress::stage 同值互钉）。
use berry_telface::{STAGE_DESKTOP, STAGE_LAUNCH_ROUTE};
use berry_ui::desc::{IconProps, MsgBuf, Props};
use berry_ui::hit::PtrEvent;
use berry_ui::sem::{
    A11yRegion, A11Y_ACTION_ACTIVATE, A11Y_LABEL_MAX, A11Y_REGION_LEN, A11Y_STATE_DISABLED,
    A11Y_STATE_VISIBLE,
};
use berry_ui::{Msg, NodeId, UiMain};

use appshell::fg::{
    back_plan, band_add, fg_change, foreground, foreground_entry, home_destroy_ids, look, BackPlan, FgState,
    Look, BAND_DIRTY_MAX,
};
use appshell::launchgate::{
    app_zoom_allowed, boot_input_dropped, click_ready_gate, note_spawn_ack, selftest_gate, spawn_dedup_hit,
};
use appshell::rpc::{fail, rpc};

use crate::desktop::{self, Desktop, NavNodes, POWER_ARM_WINDOW_NS};
use crate::icons;
use crate::inputfeed::{self, Router, FEEDERS_MAX};
use crate::keynav;
use crate::layout_io::{bui_hot2_is_bad, take_bui_hot2_runtime};
use crate::settings_io;
use crate::syspages;

/// 整帧清屏底色（gfxdemo 同值——FULL 帧先铺底再回放 DisplayList）。
const CLEAR_BG: (u8, u8, u8) = (0x10, 0x18, 0x28);

/// 自测 swipe 收敛帽（超时 = eprintln 诊断 + 放弃——PAGE 缺失由 smoke
/// 兜底 loud；不 fail 挂死：桌面常驻义务优先于自测件）。
const SETTLE_CAP_NS: u64 = 5 * 1_000_000_000;

/// 加载指示灯亮态字（塞班式状态栏小图标——v1 最小改动形：Text 翻字而非
/// 新 widget；熄态零宽 = 视觉缺席。ASCII 字形域。2026-12-02 起它在顶栏左组、
/// 时钟之后）。
const BUSY_ON: &[u8] = appshell::scene::LAMP_BUSY_ON;
/// 运行呼吸灯亮态字（同上——1Hz 相位翻转面）。
const BREATH_ON: &[u8] = appshell::scene::LAMP_BREATH_ON;
/// 呼吸拍距（任务书「低帧率 1fps 脉动」：每拍一醒 + 一次表查 + 至多一
/// 带内帧——前台态下还回的是左组一块，桌面态并入整帧）。
const BREATH_BEAT_NS: u64 = 1_000_000_000;

/// 前台态带内帧诊断行帽（每进程至多打这么多行，之后静默——呼吸灯 1Hz
/// 一帧，不设帽会刷屏）。
const FG_BAND_LOG_MAX: u32 = 12;
/// 表变更事件端硬错诊断行帽（端坏死时每拍一行会刷屏——打满帽后静默，表查拍照旧）。
const EVT_ERR_LOG_MAX: u32 = 4;

/// feeder 压入丢了事件的诊断行帽（指针环满丢最旧、键盘队列全是键且满丢最新共用；每进程至多打这么多行，之后静默）。
const FEED_DROP_LOG_MAX: u32 = 8;
/// 代答应答撞忙（通道满）的诊断行帽：应答发批与到期状态应答两处共用（每进程至多打这么多行，之后静默）。
const FEED_BUSY_LOG_MAX: u32 = 12;
/// feeder 表满让位的诊断行帽（轮换开着超过四个应用时每换一个新应用出一行——每进程至多打这么多行，之后静默）。
const FEED_EVICT_LOG_MAX: u32 = 12;
/// 灯熄灭态字：单空格而非空文本——宿主的点阵度量里一格宽；矢量引擎（设备上）
/// 把它量成零宽（2026-12-02 串口实抓：亮的那拍灯格 17×32，熄的那拍矩形为空）。
/// 所以前台态下灯的翻字标的是左组整组（`StatusNodes::left`），不标灯自己：
/// 标灯自己的话，熄的那一拍 invalidate 零面积 → damage 空 → wake 置 FULL，
/// 整个桌面重画一遍（显示服务只把状态栏与导航带两条呈现出来，每两秒一回）；
/// 加载灯亮起来时跟在它后面的呼吸灯还会挪位，也靠左组的矩形一并还回。
/// 空格字形空白，灯格底色由状态栏底座在该格重画，视觉与缺席等价。
const LAMP_OFF: &[u8] = appshell::scene::LAMP_OFF;

/// spawn 回执三态（`flush_pending_spawn` 消费面）：真拉起 / 已活（err=3——
/// 不重拉，只确保它在前台）/ 失败。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum SpawnOut {
    Spawned,
    Alive,
    Failed,
}

/// 自测状态机（boot 一次性走完 → Done 常驻；门控见 [`run`] 头注——
/// 真实交互 boot 在 WaitFirst 即短路 Done，状态机不推进）。
#[derive(Clone, Copy)]
enum Selftest {
    /// 首帧在途——presented>0 时注入第一轮 swipe（LAUNCH ok 已由
    /// on_presented 打出——首帧 FRAME_CALLBACK 过链即打）；自测门
    /// 关（真实交互 boot）即短路 Done。
    WaitFirst,
    /// 第一轮 swipe 收敛中（pc = 注入时已呈现数基线；page()==1 且 snap
    /// 停（tick false）且再有一帧呈现 = 落定）。
    Settle1 { pc: u64, deadline: u64 },
    /// 第二轮 swipe 收敛中（同判据，page()==2 → PAGE ok n=2）。
    Settle2 { pc: u64, deadline: u64 },
    /// 终态（标记已打或已诊断放弃）。
    Done,
}

/// 点击命中格 → 注册表 id（on_click 同映射：格容器、item 容器、图标、标签四面皆归本格——
/// 判定单源 `Slot::owns`；桌面网格 + dock 同表）。幂等窗查询面：未命中格/占位格/注册表外
/// = None（该击不受窗影响，落原面）。
fn click_cell_app_id(node: NodeId, desktop: &Desktop) -> Option<&'static [u8]> {
    let slot = desktop
        .slots
        .iter()
        .flatten()
        .chain(desktop.dock.iter())
        .find(|s| s.owns(node))?;
    let idx = slot.app?;
    icons::registry().get(idx).map(|e| e.id_bytes())
}

/// 待发 spawn（加载指示灯延迟一拍面——见 `LoopHost::pending_spawn` 注）。
#[derive(Clone, Copy)]
struct PendingSpawn {
    /// 目标 app（id 二进制拷贝——注册表条目生命周期不随帧循环）。
    app: RecentsApp,
    /// 多任务键重拉形（true = 失败打 recents respawn failed 诊断）。
    from_recents: bool,
}

/// launcher 帧循环特化状态（appshell::pump::HostHooks 实现——全部字段
/// 即抽取前 frameloop::run 的局部态）。
/// 轮 12 三片加固：SEMDISPATCH 只有 `smoke && !prod_form` 可达；生产形即使
/// 误带 GUI8.SMK 也不重组、不吞哨兵，字节逐一回到正常输入链。
enum SemDispatchScan {
    /// 缓冲空——本字节未匹配哨兵前缀，正常键处理照旧。
    Inactive,
    /// 已吞入部分前缀（调用方须吞掉本键不进正常键路）。
    Partial,
    /// 重组完成（换行已吞）——返回解析出的 node_id。
    Complete(u32),
}

/// SEMDISPATCH 只属于 GUI8 冒烟形；生产形即使误带哨兵也必须走正常输入。
#[inline]
fn sem_dispatch_gate(smoke: bool, prod_form: bool) -> bool {
    smoke && !prod_form
}

fn sem_dispatch_scan(buf: &mut [u8; 24], len: &mut usize, c: u8) -> SemDispatchScan {
    const PREFIX: &[u8] = b"SEMDISPATCH ";
    if *len == 0 {
        if c == PREFIX[0] {
            buf[0] = c;
            *len = 1;
            return SemDispatchScan::Partial;
        }
        return SemDispatchScan::Inactive;
    }
    // 前缀段：逐字节对拍；失配即整复位（本字节按 Inactive 交还正常键路）。
    if *len < PREFIX.len() {
        if c == PREFIX[*len] {
            buf[*len] = c;
            *len += 1;
            return SemDispatchScan::Partial;
        }
        *len = 0;
        return sem_dispatch_scan(buf, len, c);
    }
    // 数字段：累计 node_id（十进制，最多 9 位防 u32 溢出）。
    if c.is_ascii_digit() && *len < PREFIX.len() + 9 {
        buf[*len] = c;
        *len += 1;
        return SemDispatchScan::Partial;
    }
    let digits = &buf[PREFIX.len()..*len];
    *len = 0;
    if c != b'\n' || digits.is_empty() {
        return SemDispatchScan::Inactive;
    }
    let mut id = 0u32;
    for &d in digits {
        id = id.wrapping_mul(10).wrapping_add(u32::from(d - b'0'));
    }
    SemDispatchScan::Complete(id)
}

/// 哨兵派发执行（smoke 门内）：在**当前活树**的 P0 快照里按 node_id 定位，
/// 校验 Activate 动作位 + 可见 + 未禁用 + 几何中心命中同一节点，然后走与
/// 真实点击**同一**命中路径（dispatch_desktop_click——不新造旁路）。回执
/// 分型行：ok / node-absent / not-activate / not-visible / disabled /
/// geometry-mismatch。
fn sem_dispatch(host: &mut LoopHost, ui: &mut UiMain, node_id: u32, t_now: u64) {
    let Some(snap) = SemSnapshot::dump(ui) else {
        elog!("launcher: SEMDISPATCH {node_id} node-absent");
        return;
    };
    let Some(pos) = snap.scratch[..snap.entries()]
        .iter()
        .position(|r| r.node_id == node_id)
    else {
        elog!("launcher: SEMDISPATCH {node_id} node-absent");
        return;
    };
    // 侧表条目与快照同序（同一迭代器产 dump——smoke_semantic_target 的
    // 同款对应纪律）：按条目序号取 NodeId（NodeId 的 u32 是 crate 私有，
    // 只能经侧表拿，不从 P0 数值构造）。
    let Some(node) = ui.a11y_iter().nth(pos).map(|e| e.node) else {
        elog!("launcher: SEMDISPATCH {node_id} node-absent");
        return;
    };
    let region = &snap.scratch[pos];
    if region.actions & A11Y_ACTION_ACTIVATE == 0 {
        elog!("launcher: SEMDISPATCH {node_id} not-activate");
        return;
    }
    if region.state & A11Y_STATE_VISIBLE == 0 {
        elog!("launcher: SEMDISPATCH {node_id} not-visible");
        return;
    }
    if region.state & A11Y_STATE_DISABLED != 0 {
        elog!("launcher: SEMDISPATCH {node_id} disabled");
        return;
    }
    // 几何中心命中同一节点才算派发命中（树/几何漂移防错点）。
    let (cx, cy) = (
        u32::from(region.x) + u32::from(region.w) / 2,
        u32::from(region.y) + u32::from(region.h) / 2,
    );
    // The accessible button is the cell; hit testing returns its deepest
    // painted child. Accept only that very slot, just like a pointer click.
    match ui.node_at(cx, cy) {
        Some(hit) if hit == node || host.desktop.slots[host.desktop.pager.page() as usize]
            .iter().any(|s| s.cell == node && s.app.is_some() && s.owns(hit)) => {
            host.dispatch_desktop_click(ui, hit, t_now);
            elog!("launcher: SEMDISPATCH {node_id} ok");
        }
        _ => {
            elog!("launcher: SEMDISPATCH {node_id} geometry-mismatch");
        }
    }
}

struct LoopHost {
    native_keys: Handle,
    /// 只读诊断独占原空 stdin 槽，与原生键盘互斥。
    tree_query_h: Handle,
    tree_activate: bool,
    adjust_key: Option<[u8; 32]>,
    clock_key: Option<[u8; 32]>,
    search_key: Option<[u8; 32]>,
    swipe_key: Option<[u8; 32]>,
    swipe_frame: Option<(u64, [u8; 32])>,
    tree_last_seq: u32,
    tree_query: gp::tree_query::Session,
    tree_query_pending: Option<(Handle, [u8; gp::tree_query::REQUEST_LEN])>,
    #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
    usb_probe: bool,
    /// 4.17 q35 PS/2 pointer probe. The kernel grants this env only to the
    /// marker+UserDebug persistent session; default desktop and the existing
    /// USB probe never print these frame receipts.
    #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
    pointer_probe: bool,
    #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
    query_after: Option<u64>,
    #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
    search_readback: appshell::launchgate::SearchReadback,
    tablet_down: bool,
    /// wm/present 客户端端柄（back 键查表/收窗 RPC 面）。
    hw: Handle,
    /// 桌面静态面句柄。
    desktop: Desktop,
    /// 冒烟模式（段④ 两标记的唯一门）。
    smoke: bool,
    /// 生产形旗标；即使误带 GUI8.SMK 也关闭 SEMDISPATCH 测试哨兵。
    prod_form: bool,
    /// 自测门（I3）：`smoke ∨ 壁钟注入缺席`——run 构造期一次定格
    ///（判据全账见 [`run`] 头注；真实交互 boot = false → WaitFirst
    /// 短路 Done）。
    selftest: bool,
    /// input gift 在场（run 参数定格——hi 后续在 pump 内可因输入面失效
    /// 置 0，门仍真）。
    has_input: bool,
    input_armed: bool,
    /// APP_SPAWN ok 回执计数（CLICK ok 恰一次）。
    spawn_ok: u32,
    /// `LAUNCH ok` 恰一次。
    launched: bool,
    /// 首帧呈现回执的时刻（CLOCK_MONOTONIC ns；开机输入门的时戳界，见 [`boot_input_dropped`]）。
    first_frame_ns: Option<u64>,
    /// wmd 表变更订阅端（OP_WM_SUBSCRIBE ack 随行的客户端端；0 = 订阅失败——只靠
    /// 表查拍）。进泵的等待集，READABLE 即醒；消费面见 `drain_table_events`。
    evt_h: Handle,
    /// 事件端硬错诊断行计数（帽 `EVT_ERR_LOG_MAX`）。
    evt_err_n: u32,
    /// 自测状态机。
    st: Selftest,
    /// PAGE ok 后 snap_to(0) 的呈现基线。
    snap_frame: Option<u64>,
    /// `launcher: click ready` 恰一次。
    click_ready: bool,
    /// 关机二击确认窗（Some(deadline) = armed 态——3s 内再击 = 真关机；
    /// 过期回常态，deadline 纳入稳态等待帽保证准时醒复位）。
    power_armed: Option<u64>,
    /// 状态栏时钟续摆：上帧摆字（None = 尚未/永不摆：注入缺席时
    /// REALTIME 恒 -ENOTSUP，本面静默，桌面保持建树时的 12:00 占位）。
    last_clock: Option<appshell::locale::ClockFace>,
    /// 语言、地区、时间制与卡片排布（2026-12-03 桌面三件）：建树那一次读自设置应用的
    /// `SETTINGS.CFG`（启动器只在自己 init 那一窗用 fs）；此后设置应用每存一次盘就经
    /// 它与启动器之间的输入通道报来（[`LoopHost::apply_locale_notify`]）。运行环里不读
    /// 文件——fs 服务那条通道同一时刻只许一个读者，启动器在应用相位碰 fs 会同 svcmgr
    /// 死亡面的账本读改写互劫应答（第一版实抓：启动器按 STAT 的帽卡满 90 秒）。
    locale: appshell::locale::Locale,
    /// 设置应用报来、还没套到 `locale` 上的语言地区帧（同一拍的时钟续摆按它换字）。
    locale_notify: Option<gp::HostLocaleNotify>,
    /// 收到还没处置的界面样式变更（`WM_EVT_STYLE`，窗口管理器广播）。
    style_evt: Option<gp::WmStyle>,
    /// 最近一次出过声的样式密度：显示密度与本进程不一样时，每一拍样式广播都会到（拖滑杆时限速 120
    /// 毫秒一步），同一个密度只出一行。
    style_density_noted: Option<gp::Density>,
    /// 关闭动效的前置（2026-12-05）：前台应用的最后一帧已抓好、窗正在收起，等离前台那一拍起收起动画
    /// （`leave_fg`）；带着抓的时刻，过了两秒还没离前台就作废（应用没有退——将来返回键被应用消费了）。
    pending_close: Option<(crate::openanim::Captured, u64)>,
    /// 设置应用报来、还没套到 `locale.recents` 上的卡片排布。
    recents_notify: Option<u8>,
    /// 卡片多任务切换器（Some = 开着：内容带内的指针事件归它）。
    switcher: Option<crate::switcher::Switcher>,
    /// 开应用放大动画（Some = 正在放大，或正留着占位卡等应用的第一帧；见 `openanim`）。
    opening: Option<crate::openanim::Opening>,
    /// 收起动效期间落下的那一点（屏上坐标）：抬起时没拖出闲散就算一次点击。
    close_tap: Option<(u32, u32)>,
    /// 收起动效期间点下、等着本拍 `on_tick` 去办的那一点（屏上坐标）——当场收掉叠层、照点位走底下那套点击面。
    close_tap_due: Option<(u32, u32)>,
    /// 起收起那一刻「导航带之上」的高度：收起期间落在这里面的指针归本件截流，导航带照旧交给引擎。
    close_band_h: u32,
    /// 主页/返回键打断了已发 spawn 的放大动画后，短窗内把刚冒头的应用窗收进后台、留在桌面。
    collect_next_fg_until: Option<u64>,
    /// 从切换器进入非铺到边应用时，首拍带内帧重画满宽顶带与底带（覆盖压暗底图，不留割裂残影）。
    band_full_repaint: bool,
    /// 切换器开着时截流到内容带里的指针事件（on_tick 逐条喂给控制器）。
    sw_ptrs: [Option<gp::PointerEvent>; 16],
    sw_ptr_n: usize,
    /// 这一次按下起于切换器之外（状态栏或导航带）：整条指针流照旧给引擎，滑进内容带也不改判——
    /// 否则引擎的按下态永远等不到抬起；起于内容带的流则全程归切换器。
    sw_engine_stream: bool,
    /// 点了卡片之后：切换器画面留着（满屏那张卡）等应用的第一帧盖上，进了前台才摘；这是它的
    /// 兜底期限（应用迟迟不出窗就回桌面）。
    sw_close_dl: Option<u64>,
    /// 键盘序列重组态（on_key 覆写面——keynav 三态：0 基态 / 1 已收
    /// ESC / 2 已收 ESC `[`；inputd KeyPump 箭头出向 = ESC 序列三帧
    /// 单字节连发，消费侧按帧重组才恢复「一次箭头 = 一个动作」）。
    kseq: u8,
    /// 双击幂等窗（总审计 input-chain P2「双击闪现」2026-11-22 兜底面）：
    /// 最近一次 spawn 成功的 app + 其 ok 回执时刻（flush 成功支路落账，
    /// 图标路与多任务键路都记）。图标路：同格 Click 在 [`appshell::launchgate::SPAWN_DEDUP_WINDOW_NS`]
    /// 窗内 → 吞第二击（不落 covered_tap 收盖〔开→关闪现〕、不二次
    /// APP_SPAWN 撞 svcmgr 同 id 回收〔开→关→重开闪现〕）；多任务键路：
    /// 窗内对同一应用的第二下同样吞掉。back/home
    /// 一击即撤窗（退回手势 = 蓄意离场声明，其后点图标 = 蓄意重开）。
    /// 正解 = already-alive 路承接活实例第二击（svcmgr 重开=聚焦刀），
    /// 本窗只兜其未接住的残余竞速（回执仍为 ok 形时）。
    spawn_dedup: Option<(RecentsApp, u64)>,
    /// 待发 spawn（加载指示灯刀）：点击/多任务键只置位 + 点灯，本拍
    /// render 出帧（灯已呈现）后**下一拍 on_head 首位真发** APP_SPAWN
    /// ——阻塞 RPC 期间屏上灯常亮，ack 归来即熄（flush_pending_spawn =
    /// `spawn_by_id_inner` 返回后清除）。单槽：同拍连击后到者胜（人手
    /// 双击同拍不同格不可达；同格由幂等窗先吞）。
    pending_spawn: Option<PendingSpawn>,
    /// 运行呼吸灯在席（塞班式）：spawn 成功回执点火；1Hz 表查（on_head
    /// 呼吸拍）无可见非自 APP 窗即熄（back/home/covered 收盖路径自然
    /// 反映进表查——≤1s 熄灯滞后可容）。APP_CHILDREN 真值 launcher 无
    /// 协议面不可见，以 wm 表可见窗近似 =「app 画面在场」的用户可见
    /// 真值（v1 共享 fb 残影窗亦如实亮——像素在场灯在场）。
    breath_on: bool,
    /// 呼吸灯当前相位（true = 亮拍）。
    breath_lit: bool,
    /// 下次呼吸拍时刻（extra_deadline 准时醒面）。
    breath_next_ns: u64,
    /// 前台状态机（契约 C3）：真值 + 表查拍点 + 快查窗 + 观察窗（单源
    /// `appshell::fg::FgState`，拍点只在它的方法里写）。真 = 前台态（桌面不
    /// 白画内容带、不抢内容带点击、不吃组件事件）；假 = 桌面常态。刷新面见
    /// `poll_fg`。
    fgst: FgState,
    /// 本拍带内改文节点（set_text/set_props 的 A 面路径必把整视口带进
    /// damage——前台态 on_tick 末位 `flush_band` 收口后只还回这些节点；
    /// 非前台态由 render 自然消费。每拍清空）。
    band_dirty: [Option<NodeId>; BAND_DIRTY_MAX],
    /// 带内帧诊断行计数（帽 `FG_BAND_LOG_MAX`）。
    band_log_n: u32,
    /// 输入代答路由表（简报 S5：各应用输入通道的服务端——APP_SPAWN 回执随行交来的 dup；判定与
    /// 缓冲在 `inputfeed`，收发在本模块）。
    router: Router,
    /// 缓冲满丢最旧的诊断行计数（帽 [`FEED_DROP_LOG_MAX`]）。
    feed_drop_log_n: u32,
    /// 代答应答撞忙的诊断行计数（帽 [`FEED_BUSY_LOG_MAX`]）。
    feed_busy_log_n: u32,
    /// feeder 表满让位的诊断行计数（帽 [`FEED_EVICT_LOG_MAX`]）。
    feed_evict_log_n: u32,
    /// 前台应用窗的可投递内容矩形（旧避让窗 = 窗有效矩形；铺到边窗 = 有效矩形减安全区）。
    /// 落在此矩形内的按下归应用，状态栏与导航带里的按下恒归启动器。前台真值为假时 None。
    fg_rect: Option<(u16, u16, u16, u16)>,
    /// 前台应用窗的窗内坐标原点（铺到边窗为 `(0, 0)`，旧避让窗为有效矩形原点）。
    fg_origin: (u32, u32),
    /// 前台应用是不是铺到边窗（`WM_WIN_F_EDGE_TO_EDGE`）：真时启动器走透明墨面（`0xFFFE`）
    /// 与绘制作用域（只画状态栏左右组与导航带，跳过整屏壁纸）。
    fg_e2e: bool,
    /// 最近一次读到的四边安全区（进入铺到边前台时经 `OP_WM_INSETS` 刷新）。
    fg_insets: gp::WmInsets,
    /// 进本轮铺到边前台后首张全带墨面是否已呈现（未呈前撞忙不丢帧，保系统栏符号必落）。
    ink_seeded: bool,
    /// 最近一次投给前台应用的事件时刻（CLOCK_MONOTONIC ns；None = 还没投过）——前台态带内帧
    /// 让路的判据（`inputfeed::band_may_draw`）：应用正在收输入时启动器不出自己的帧。
    feed_last_ns: Option<u64>,
    /// 带内帧让路之后再看的时刻（进泵的等待帽，静下来准时醒；None = 没有让路的帧）。
    band_retry_ns: Option<u64>,
    /// 轮 12 三片：SEMDISPATCH 哨兵重组缓冲（smoke 门内唯一可达——常态恒空
    /// 零漂移；键盘事件两路收敛点 on_key 喂入）。
    sem_disp_buf: [u8; 24],
    sem_disp_len: usize,
    /// 运行期 BUIRELOAD 哨兵重组与代数（仅 smoke 且非生产形）。
    bui_reload_buf: [u8; 12],
    bui_reload_len: usize,
    bui_generation: u32,
}

/// 帧循环入口（W2 面——`hw` = wm 客户端端柄（wm/present 同端混流，ADR #61
/// 中继），`ui` = 泄堆 arena，`desktop` = 静态面句柄，`smoke` = main 单次读取
/// 的 GUI8.SMK 精确载荷判定——门控段④两标记 + 自测门两臂之一，不改点击/帧
/// 链行为）。自窗排除不再靠窗号：前台真值与主页销窗批都按表项的桌面旗标判
/// （wmd 按启动器的挂接角色打旗）。
///
/// **自测门判据（I3 前置核实定谳，2026-11-18 现场核树）**：`PAGE ok
/// n=2` 的全部断言面 = gui8 靴 A（SMK 在）+ 靴 B 与 `--normal-boot`
/// 常态隔离靴（无 SMK）+ smoke-image EFI 靴（零 fw_cfg 无数据盘）——
/// GUI8.SMK 旗**不覆盖**后三形态，`!smoke → Done` 一刀会炸两门。四形态
/// 拓扑结构性无壁钟注入（gui8 仅注 `opt/berry/display`；EFI 路零
/// fw_cfg → `CLOCK_REALTIME` 恒 -ENOTSUP），宿主 berry 真实交互路恒注
/// `opt/berry/rtc`（qemu.rs fwcfg 表，SystemTime 可读即有值）——门取
/// 两臂之或 `smoke ∨ 壁钟不可读`：冒烟形态照打，真实桌面短路。
/// 开机双模式 §9（任务书 V6）：再串一臂 `prod_form`（拉起方导出的
/// `BERRY_PROD_FORM` 在场 = 生产形）——生产形无论壁钟在不在都不自测，
/// 判据单源 [`selftest_gate`]。
pub fn run(
    hw: Handle,
    hi: Handle,
    ui: &'static mut UiMain,
    desktop: Desktop,
    locale: appshell::locale::Locale,
    smoke: bool,
    prod_form: bool,
) -> ! {
    let mut rt0 = 0u64;
    let rtc_readable = berry_clock_read(CLOCK_REALTIME, &mut rt0) == 0;
    let selftest = selftest_gate(prod_form, smoke, rtc_readable);
    let mode = if prod_form && !smoke && std::env::var_os("BERRY_DESKTOP_KEYS").is_none() {
        tree_mode()
    } else { None };
    let adjust_key = mode.as_deref().and_then(crate::adjust::anchor);
    let clock_key = mode.as_deref().and_then(crate::adjust::clock_anchor);
    let search_key = mode.as_deref().and_then(crate::adjust::search_anchor);
    let swipe_key = mode.as_deref().and_then(crate::adjust::swipe_anchor);
    let signed = adjust_key.is_some() || clock_key.is_some() || search_key.is_some() || swipe_key.is_some();
    let mut host = LoopHost {
        swipe_key,
        swipe_frame: None,
        search_key,
        adjust_key,
        clock_key,
        tablet_down: false,
        native_keys: if std::env::var_os("BERRY_DESKTOP_KEYS").is_some() {
            berry_libc::io::stdin_h()
        } else { 0 },
        tree_query_h: if signed || matches!(mode.as_deref(), Some("1" | "activate")) {
            berry_libc::io::stdin_h()
        } else { 0 },
        tree_activate: mode.as_deref() == Some("activate"),
        tree_last_seq: if mode.as_deref() == Some("activate") { 7 }
            else if signed { 5 } else { 3 },
        tree_query: gp::tree_query::Session::default(),
        tree_query_pending: None,
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        usb_probe: search_key.is_some() && hi != 0 && std::env::var("BERRY_X86_USB_PROBE").as_deref() == Ok("1"),
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        pointer_probe: hi != 0 && std::env::var("BERRY_X86_POINTER_PROBE").as_deref() == Ok("1"),
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        query_after: None,
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        search_readback: Default::default(),
        hw,
        desktop,
        smoke,
        prod_form,
        selftest,
        has_input: hi != 0,
        input_armed: false,
        spawn_ok: 0,
        launched: false,
        first_frame_ns: None,
        evt_h: subscribe_table(hw),
        evt_err_n: 0,
        st: Selftest::WaitFirst,
        snap_frame: None,
        click_ready: false,
        power_armed: None,
        last_clock: None,
        locale,
        locale_notify: None,
        style_evt: None,
        style_density_noted: None,
        pending_close: None,
        recents_notify: None,
        switcher: None,
        opening: None,
        close_tap: None,
        close_tap_due: None,
        close_band_h: 0,
        collect_next_fg_until: None,
        band_full_repaint: false,
        sw_ptrs: [None; 16],
        sw_ptr_n: 0,
        sw_close_dl: None,
        sw_engine_stream: false,
        kseq: keynav::KSEQ_BASE,
        spawn_dedup: None,
        pending_spawn: None,
        breath_on: false,
        breath_lit: false,
        breath_next_ns: 0,
        fgst: FgState::new(),
        band_dirty: [None; BAND_DIRTY_MAX],
        band_log_n: 0,
        router: Router::new(),
        feed_drop_log_n: 0,
        feed_busy_log_n: 0,
        feed_evict_log_n: 0,
        fg_rect: None,
        fg_origin: (0, 0),
        fg_e2e: false,
        fg_insets: gp::WM_INSETS_ZERO,
        ink_seeded: false,
        feed_last_ns: None,
        band_retry_ns: None,
        sem_disp_buf: [0; 24],
        sem_disp_len: 0,
        bui_reload_buf: [0; 12],
        bui_reload_len: 0,
        bui_generation: 1,
    };
    // 只有显式搜索诊断会话从应用列表起步。复用原页，不加桌面常驻节点。
    if search_key.is_some() {
        let ready = desktop::switch_sys_page(ui, &mut host.desktop, 1).is_ok()
            && host.desktop.sys.apps.as_ref().is_some_and(|page| {
                ui.set_input_text(page.search, b"").is_ok()
                    && ui.set_a11y(page.search, berry_ui::ROLE_TEXT, b"search apps").is_ok()
                    && ui.set_focus(Some(page.search)).is_ok()
            });
        if !ready {
            host.search_key = None;
            elog!("launcher: search setup failed");
        }
    }
    // —— 开机事件环（契约 §6.1 第 27 行「LAUNCH_ROUTE | 路由与表订阅完成」）：
    //    `launcher: route on` 已打（main）、表订阅（上方 `subscribe_table`——
    //    成败皆「完成」：失败形退化为表查拍，路由照启）、输入代答路由随帧循环
    //    启用——此刻投；下一站就是首帧 DESKTOP。
    let _ = berry_boot_event(0, STAGE_LAUNCH_ROUTE, 0);
    let cfg = appshell::pump::PumpCfg {
        hw,
        hi,
        vmar: self_vmar_h(),
        // 波3-件②：系统面 marker（guifbd 带裁剪豁免——launcher 帧自带
        // 状态栏/导航条带视觉）。
        surface_id: 0xFFFF,
        clear_bg: CLEAR_BG,
        evt: host.evt_h,
    };
    appshell::pump::run(cfg, ui, &mut host)
}

/// 订阅 wmd 表变更事件（OP_WM_SUBSCRIBE 走启动器自己的 wm 通道）：ack = 1B ST_OK + 随行恰 1 handle（订阅者事件端）；字节长不是 1、满/拒绝/畸形 = 0（只靠表查拍，诊断一行）。
fn subscribe_table(hw: Handle) -> Handle {
    let mut req = [0u8; 256];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let m = gp::encode_wm_subscribe_req(&mut req);
    let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
    if n == 1 && nh == 1 && rep[0] == gp::ST_OK && rhs[0] != 0 {
        elog!("launcher: table subscribed");
        rhs[0]
    } else {
        elog!("launcher: table subscribe failed st={} n={n} nh={nh}", rep[0]);
        for h in &rhs[..nh] {
            appshell::rpc::close_h(*h);
        }
        0
    }
}

/// 字形存储区：矢量文字的字形蒙版一个接一个放在这里，跨帧留着（界面库的
/// `TextScratch::bytes`）。静态 `.bss`、按需分页——写到哪一页才提交哪一页，桌面上的
/// 文字（时钟、坞与状态栏的标签、系统页）只碰得到开头几页。
const TEXT_ARENA_BYTES: usize = 256 * 1024;
#[repr(align(16))]
struct TextArena([u8; TEXT_ARENA_BYTES]);
static mut TEXT_ARENA: TextArena = TextArena([0; TEXT_ARENA_BYTES]);

/// 采样点共享的 a11y 快照（#98 SEMFRAME 页锚回执与 SEMTARGET 目标记录**同拍
/// 同源**）：一次 `dump_a11y_snapshot`、同一份 scratch（P0 记录解码形）与
/// wire（52B 记录连续流）——两个消费面读的是同一呈现帧的同一份数据。注意
/// dump 回的是**字节数**（`bytes`，不是条目数）：按条目序号索引前必须先过
/// `entries()` 界内检查，防越界。
struct SemSnapshot {
    scratch: [A11yRegion; berry_ui::A11Y_MAX],
    wire: [u8; berry_ui::A11Y_MAX * A11Y_REGION_LEN],
    bytes: usize,
}

impl SemSnapshot {
    const EMPTY: A11yRegion = A11yRegion {
        node_id: 0, parent_id: 0, x: 0, y: 0, w: 0, h: 0, role: 0,
        actions: 0, state: 0, label_len: 0, label: [0; A11Y_LABEL_MAX],
    };

    /// 采样点唯一 dump（失败 = None，两份消费面都不发）。
    #[inline(never)]
    fn dump(ui: &UiMain) -> Option<Self> {
        let mut snap = SemSnapshot {
            scratch: [Self::EMPTY; berry_ui::A11Y_MAX],
            wire: [0; berry_ui::A11Y_MAX * A11Y_REGION_LEN],
            bytes: 0,
        };
        match ui.dump_a11y_snapshot(&mut snap.scratch, &mut snap.wire) {
            Ok(bytes) => {
                snap.bytes = bytes;
                Some(snap)
            }
            Err(_) => None,
        }
    }

    /// 有效条目数（dump 的字节回值换算——越界守卫用它）。
    fn entries(&self) -> usize {
        self.bytes / A11Y_REGION_LEN
    }
}

/// 语义全树回执（轮 12「客机全树在线 API」读树首片）：与 SEMFRAME/
/// SEMTARGET **同一次 dump、同一份快照、同一呈现帧**——对快照全部有效
/// 条目逐条打 `launcher: SEMTREE <i> <hex104>`（i=条目序号 0 起），末行打
/// `launcher: SEMTREE end n=<entries>` 作帧界（宿主防与下一帧串接；n=
/// bytes/A11Y_REGION_LEN 有效条目数）。条目量受 A11Y_MAX=40 钳制（正常
/// 桌面 34 条），只在 smoke 门内打印——常态（无 GUI8.SMK 哨兵）本函数
/// 不可达：零采样零打印，普通路径零额外动作。名与 SEMFRAME/SEMTARGET
/// 互非子串。
#[inline(never)]
fn smoke_semantic_tree(snap: &SemSnapshot, presented: u64) {
    for (i, record) in snap.wire[..snap.bytes].chunks_exact(A11Y_REGION_LEN).enumerate() {
        log_semantic_record(i, record);
    }
    elog!("launcher: SEMTREE end n={} p={presented}", snap.entries());
}

fn log_semantic_record(i: usize, record: &[u8]) {
    let alphabet = b"0123456789abcdef";
    let mut hex = [0; 2 * A11Y_REGION_LEN];
    for (pair, byte) in hex.chunks_exact_mut(2).zip(record) {
        pair[0] = alphabet[(byte >> 4) as usize];
        pair[1] = alphabet[(byte & 15) as usize];
    }
    if let Ok(text) = core::str::from_utf8(&hex) {
        elog!("launcher: SEMTREE {i} {text}");
    }
}

#[inline(never)]
fn smoke_semantic_frame(snap: &SemSnapshot, presented: u64) {
    let mut anchor = None;
    for (region, record) in snap
        .scratch
        .iter()
        .zip(snap.wire[..snap.bytes].chunks_exact(A11Y_REGION_LEN))
    {
        let label = &region.label[..usize::from(region.label_len)];
        if !matches!(label, b"page 0" | b"page 1" | b"page 2" | b"page 3") {
            continue;
        }
        if anchor.replace(record).is_some() {
            return; // No successful receipt for multiple page anchors.
        }
    }
    let Some(record) = anchor else { return };
    let alphabet = b"0123456789abcdef";
    let mut hex = [0; 2 * A11Y_REGION_LEN];
    for (pair, byte) in hex.chunks_exact_mut(2).zip(record) {
        pair[0] = alphabet[(byte >> 4) as usize];
        pair[1] = alphabet[(byte & 15) as usize];
    }
    if let Ok(text) = core::str::from_utf8(&hex) {
        elog!("launcher: SEMFRAME {presented} {text}");
    }
}

/// 语义点击冒烟目标（GUI 冒烟 P0 元素 → `berry semantic-tap` 宿主 CLI）：与
/// [`smoke_semantic_frame`] **同一次 dump、同一份快照**（同一呈现帧同一数据；
/// 不另开采集面、不新增协议）。目标**仅为 APPDEMO 所在 page0 输入格**：
/// `slot_is_app` 在 page0 网格 + dock 里认格（与点击命中映射 `click_cell_app_id`
/// 同源——app id 是语义目标身份，非节点），再从真实 a11y 侧表**按节点关联**到
/// 该已呈现格：`a11y_iter` 的产出序与快照的 scratch/wire 序逐位对应（同一迭
/// 代器），以格的 cell 节点定位条目序号，先过 `entries()` 越界守卫，再核记录
/// 标签长度与侧表条目标签长度、记录角色与条目角色一致——不伪造节点、不定死
/// 节点 id。任一环失配即静默不产记录（宿主「恰一条」计数兜住缺席）。输出独
/// 立命名单行：`launcher: SEMTARGET <帧号> <104 个小写十六进制字符>`（与
/// SEMFRAME 形同而名异，互非子串）。常态（无 GUI8.SMK 哨兵）本函数不可达：
/// 零采样零打印，普通路径零额外动作——调用点在 `smoke && selftest &&
/// has_input && !fg` 门内、Done 态样本上。
#[inline(never)]
fn smoke_semantic_target(ui: &UiMain, desktop: &Desktop, snap: &SemSnapshot, presented: u64) {
    // Done 态采样点在 snap_to(0) 复位之后：当前页即 page 0——slots[0]（网格）与
    // dock 同表（dock 不翻页、恒在桌面态命中面里，与点击路同一张表）。
    let Some(slot) = desktop.slots[0].iter().chain(desktop.dock.iter())
        .find(|s| slot_is_app(s, b"APPDEMO"))
    else { return };
    let cell = slot.cell;
    // 节点关联：侧表条目按 cell 节点定位（产出序 = scratch/wire 序），随记标签
    // 长度与角色，供快照索引后的对应核对。
    let mut found: Option<(usize, usize, u8)> = None;
    for (i, e) in ui.a11y_iter().enumerate() {
        if e.node == cell {
            found = Some((i, e.label.as_bytes().len(), e.role));
            break;
        }
    }
    let Some((pos, label_len, role)) = found else { return };
    // 越界守卫 + 对应长度：条目序号须在同一快照的有效条目数内（dump 回的是
    // 字节数——经 entries() 换算）；记录的标签长度/角色与侧表条目逐位相等
    //（序号或长度漂移 = 关联失效，静默放弃——宿主恰一计数兜底）。
    if pos >= snap.entries() {
        return;
    }
    let region = &snap.scratch[pos];
    if region.label_len as usize != label_len || region.role != role {
        return;
    }
    let record = &snap.wire[pos * A11Y_REGION_LEN..(pos + 1) * A11Y_REGION_LEN];
    let alphabet = b"0123456789abcdef";
    let mut hex = [0; 2 * A11Y_REGION_LEN];
    for (pair, byte) in hex.chunks_exact_mut(2).zip(record) {
        pair[0] = alphabet[(byte >> 4) as usize];
        pair[1] = alphabet[(byte & 15) as usize];
    }
    if let Ok(text) = core::str::from_utf8(&hex) {
        elog!("launcher: SEMTARGET {presented} {text}");
    }
}

impl LoopHost {
    fn activate_live(&mut self, ui: &mut UiMain, id: u32, now: u64) -> gp::tree_query::ActionStatus {
        use gp::tree_query::ActionStatus as S;
        if !self.tree_activate || self.fgst.fg || self.covered_by_app() || self.switcher.is_some()
            || self.opening.is_some() || self.pending_spawn.is_some() || self.desktop.tabs.cur != 0 {
            return S::Unsupported;
        }
        // 派发前重新观察，不能把旧树序号或线上的数值强转成 NodeId。
        let Some(snap) = SemSnapshot::dump(ui) else { return S::Unsupported; };
        let Some(i) = snap.scratch[..snap.entries()].iter().position(|r| r.node_id == id)
            else { return S::NoSuchNode; };
        let r = &snap.scratch[i];
        if r.actions & A11Y_ACTION_ACTIVATE == 0 || r.role != berry_ui::ROLE_BUTTON { return S::NotActivate; }
        if r.state & A11Y_STATE_VISIBLE == 0 { return S::NotVisible; }
        if r.state & A11Y_STATE_DISABLED != 0 { return S::Disabled; }
        let Some(node) = ui.a11y_iter().nth(i).map(|e| e.node) else { return S::NoSuchNode; };
        let x = u32::from(r.x) + u32::from(r.w) / 2;
        let y = u32::from(r.y) + u32::from(r.h) / 2;
        if ui.node_at(x, y) != Some(node) { return S::NotVisible; }
        // 仅桌面有主格；导航、壁纸与占位格不属于本动作域。
        if click_cell_app_id(node, &self.desktop).is_none() { return S::Unsupported; }
        self.dispatch_desktop_click(ui, node, now);
        // 前台切换或点击去重可以吞掉点击，不把这些情况报为成功。
        if self.pending_spawn.is_some() || self.opening.is_some() { S::Ok } else { S::Unsupported }
    }

    fn focus_live(&mut self, ui: &mut UiMain, id: u32) -> gp::tree_query::ActionStatus {
        use gp::tree_query::ActionStatus as S;
        if !self.tree_activate || self.fgst.fg || self.covered_by_app() || self.switcher.is_some()
            || self.opening.is_some() || self.pending_spawn.is_some() || self.desktop.tabs.cur != 0 { return S::Unsupported; }
        let Some(snap) = SemSnapshot::dump(ui) else { return S::Unsupported; };
        let Some(i) = snap.scratch[..snap.entries()].iter().position(|r| r.node_id == id) else { return S::NoSuchNode; };
        let r = &snap.scratch[i];
        if r.actions & berry_ui::sem::A11Y_ACTION_FOCUS == 0 { return S::NotFocusable; }
        if r.state & A11Y_STATE_VISIBLE == 0 { return S::NotVisible; }
        if r.state & A11Y_STATE_DISABLED != 0 { return S::Disabled; }
        let Some(node) = ui.a11y_iter().nth(i).map(|e| e.node) else { return S::NoSuchNode; };
        if ui.set_focus(Some(node)).is_err() { return S::NotFocusable; }
        S::Ok
    }

    // 命中依据是桌面建树保留的时钟句柄，不是客户端标签、角色或坐标。
    fn clock_index(&self, ui: &UiMain, snap: &SemSnapshot) -> Option<usize> {
        let clock = self.desktop.clock;
        let i = ui.a11y_iter().position(|entry| entry.node == clock)?;
        (i < snap.entries() && snap.scratch[i].role == berry_ui::ROLE_TEXT
            && ui.kind_of(clock).ok()? == berry_ui::ViewKind::Text).then_some(i)
    }

    fn focused_search(&self, ui: &UiMain) -> Option<NodeId> {
        if self.desktop.tabs.cur != 1 || self.fgst.fg || self.switcher.is_some()
            || self.opening.is_some() || self.pending_spawn.is_some() { return None; }
        let node = self.desktop.sys.apps.as_ref()?.search;
        (ui.kind_of(node).ok()? == berry_ui::ViewKind::Input && ui.focus() == Some(node)).then_some(node)
    }

    // P0 v1 无独立 Input 角色。用真实 Input 句柄反查同一次 dump，
    // 仅在签名会话中投影 Focus|TextEdit；标签不作为授权依据。
    fn search_index(&self, ui: &UiMain, snap: &SemSnapshot) -> Option<usize> {
        let node = self.focused_search(ui)?;
        let i = ui.a11y_iter().position(|e| e.node == node)?;
        if i >= snap.entries() { return None; }
        let r = &snap.scratch[i];
        (r.role == berry_ui::ROLE_TEXT && r.w > 0 && r.h > 0
            && r.state & (A11Y_STATE_VISIBLE | A11Y_STATE_DISABLED) == A11Y_STATE_VISIBLE).then_some(i)
    }

    fn text_edit_live(&mut self, ui: &mut UiMain, req: gp::tree_query::TextEdit<'_>, sig: &[u8], now: u64) -> gp::tree_query::ActionStatus {
        use gp::tree_query::ActionStatus as S;
        if let Some(pk) = self.search_key.as_ref() {
            if let Err(status) = crate::adjust::authorize_search(pk, req, self.desktop.pager.page(), sig) {
                return status;
            }
            if !self.table_get().is_ok_and(|table| !foreground(&table)) { return S::Unsupported; }
            let Some(snap) = SemSnapshot::dump(ui) else { return S::Unsupported; };
            let Some(i) = self.search_index(ui, &snap) else { return S::NotEditable; };
            if snap.scratch[i].node_id != req.node_id() { return S::NotEditable; }
            let text = req.text().as_bytes();
            if text.len() > A11Y_LABEL_MAX { return S::TextTooLong; }
            if req.text().chars().any(char::is_control) { return S::NotEditable; }
            let Some(page) = self.desktop.sys.apps.as_ref() else { return S::NotEditable; };
            // 输入侧表一次提交：上限与槽位检查先于写入，光标由 UI 落在末尾。
            if ui.set_input_text(page.search, text).is_err() { return S::NotEditable; }
            if syspages::apply_search(ui, &mut self.desktop.sys.apps.as_mut().unwrap(), text, self.desktop.sys.filter).is_err() {
                return S::NotEditable;
            }
            if desktop::rehang_view(ui, &mut self.desktop).is_err() { return S::NotEditable; }
            self.wake_unless_fg(ui, now);
            return S::Ok;
        }
        if let Err(status) = crate::adjust::authorize_clock(self.clock_key.as_ref(), req, self.desktop.pager.page(), sig) {
            return status;
        }
        if self.fgst.fg || self.switcher.is_some() || self.opening.is_some() || self.pending_spawn.is_some()
            || self.desktop.tabs.cur != 0 || !self.table_get().is_ok_and(|table| !foreground(&table)) {
            return S::Unsupported;
        }
        let Some(snap) = SemSnapshot::dump(ui) else { return S::Unsupported; };
        let Some(i) = self.clock_index(ui, &snap) else { return S::NoSuchNode; };
        let r = &snap.scratch[i];
        if req.node_id() != r.node_id { return S::NotEditable; }
        if r.state & A11Y_STATE_VISIBLE == 0 { return S::NotVisible; }
        if r.state & A11Y_STATE_DISABLED != 0 { return S::Disabled; }
        let text = req.text().as_bytes();
        if text.len() > appshell::scene::STATUS_CLOCK_MAX { return S::TextTooLong; }
        if req.text().chars().any(char::is_control) { return S::NotEditable; }
        // 活节点已有读屏槽，字节上限同时满足 TextBuf 和 P0；覆写不分配新槽。
        let clock = self.desktop.clock;
        if ui.set_text(clock, text).is_err() || ui.set_a11y(clock, berry_ui::ROLE_TEXT, text).is_err() {
            return S::NotEditable;
        }
        self.mark_band(self.desktop.status.left);
        self.wake_unless_fg(ui, now);
        S::Ok
    }

    // 仅当前桌面页容器可调整；按侧表顺序回取真实节点，禁用字符串匹配授权。
    fn pager_index(&self, ui: &UiMain, snap: &SemSnapshot) -> Option<usize> {
        if self.desktop.tabs.cur != 0 || self.fgst.fg || self.switcher.is_some()
            || self.opening.is_some() || self.pending_spawn.is_some() { return None; }
        let node = self.desktop.pager.page_node(self.desktop.pager.page())?;
        let i = ui.a11y_iter().position(|e| e.node == node)?;
        (i < snap.entries() && snap.scratch[i].role == desktop::ROLE_LIST).then_some(i)
    }

    fn adjust_live(&mut self, ui: &mut UiMain, req: gp::tree_query::Adjust, sig: &[u8]) -> gp::tree_query::ActionStatus {
        use gp::tree_query::ActionStatus as S;
        let page = self.desktop.pager.page();
        if let Err(status) = crate::adjust::authorize(self.adjust_key.as_ref(), req, page, sig) {
            return status;
        }
        if self.covered_by_app() { return S::Unsupported; }
        let Some(snap) = SemSnapshot::dump(ui) else { return S::Unsupported; };
        let Some(i) = self.pager_index(ui, &snap) else { return S::NotAdjustable; };
        let r = &snap.scratch[i];
        if r.node_id != req.node_id { return S::NotAdjustable; }
        if r.state & A11Y_STATE_VISIBLE == 0 { return S::NotVisible; }
        if r.state & A11Y_STATE_DISABLED != 0 { return S::Disabled; }
        let Some(target) = i32::from(page).checked_add(req.delta).and_then(|t| u8::try_from(t).ok())
            else { return S::NotAdjustable; };
        if !self.move_page(ui, target) { return S::NotAdjustable; }
        S::Ok
    }

    #[inline(never)]
    fn swipe_live(&mut self, ui: &mut UiMain, req: Swipe, sig: &[u8; 64], now: u64) -> Result<(u32, i32), SwipeStatus> {
        use SwipeStatus as S;
        let page = self.desktop.pager.page();
        let snap = SemSnapshot::dump(ui).ok_or(S::Unsupported)?;
        let motion = crate::adjust::authorize_swipe(self.swipe_key.as_ref(), req, page, sig,
            self.swipe_frame, &snap.wire[..snap.bytes])?;
        if req.seq != 4 || self.tablet_down || !self.table_get().is_ok_and(|table| !foreground(&table)) {
            return Err(S::Unsupported);
        }
        let i = self.pager_index(ui, &snap).ok_or(S::NoSuchNode)?;
        let r = &snap.scratch[i];
        if r.node_id != req.node_id || r.state & (A11Y_STATE_VISIBLE | A11Y_STATE_DISABLED) != A11Y_STATE_VISIBLE
            || snap.scratch[..snap.entries()].iter().filter(|n| n.node_id == req.node_id).count() != 1 {
            return Err(S::NoSuchNode);
        }
        // Recover the retained handle; never cast an untrusted id or hit-test
        // an inferred location. Only a complete recognized drag reaches commit.
        let node = self.desktop.pager.page_node(page).ok_or(S::NoSuchNode)?;
        let vx = self.desktop.pager.swipe_node(ui, node, motion, now).ok_or(S::Unsupported)?;
        if let Err(e) = desktop::rehang_view(ui, &mut self.desktop) {
            fail(&format!("rehang view err={e:?}"));
        }
        ui.wake(now);
        // Emit the retained page's identity independently of the requested
        // id, and the velocity measured by the shared release recognizer.
        Ok((r.node_id, vx))
    }

    fn tree_query_recv(&mut self, ui: &mut UiMain, now: u64) {
        if self.tree_query_h == 0 || !self.launched || self.tree_query_pending.is_some() { return; }
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        if let Some(deadline) = self.query_after {
            if now < deadline { return; }
            self.query_after = None;
        }
        let mut raw = [0u8; 256];
        let mut hs = [0 as Handle; 8];
        let mut n = raw.len();
        let mut nh = hs.len();
        let rc = berry_channel_recv(self.tree_query_h, raw.as_mut_ptr(), &mut n, hs.as_mut_ptr(), &mut nh);
        if rc != 0 { return; }
        if nh == 0 {
            // TS/TE v1 + 64B 伴签。先消费合法请求的序号，再验签和复核活树。
            if let Some((frame, sig)) = raw[..n].split_last_chunk::<64>() {
                if let Some(req) = self.tree_query.take_swipe(frame) {
                    let (status, bound, vx) = match self.swipe_live(ui, req, sig, now) {
                        Ok((bound, vx)) => (SwipeStatus::Ok, bound, vx),
                        Err(status) => (status, 0, 0),
                    };
                    elog!("launcher: ts node={} {status:?} bound={bound} vx={vx}", req.node_id);
                    let reply = req.reply(status);
                    let _ = berry_channel_send(self.tree_query_h, reply.as_ptr(), reply.len(), core::ptr::null(), 0);
                    return;
                }
                if let Some(req) = self.tree_query.take_text_edit(frame) {
                    let status = self.text_edit_live(ui, req, sig, now);
                    let mode = if self.clock_key.is_some() || self.search_key.is_some() { 2 } else if self.tree_activate { 1 } else { 0 };
                    elog!("launcher: tte mode={mode} node={} {:?}", req.node_id(), status);
                    if let Some(reply) = req.reply(status) {
                        let _ = berry_channel_send(self.tree_query_h, reply.as_ptr(), reply.len(), core::ptr::null(), 0);
                    }
                    // 即使是模式 1 的无锚拒绝探针，下一次复查也结束本会话。
                    self.tree_last_seq = 5;
                    return;
                }
            }
            // 与读请求共用防重放水位，先消耗序号，再做不可重试的点击。
            if n >= gp::tree_query::ADJUST_LEN {
                let (header, sig) = raw[..n].split_at(gp::tree_query::ADJUST_LEN);
                if let Some(req) = self.tree_query.take_adjust(header) {
                    let status = self.adjust_live(ui, req, sig);
                    elog!("launcher: tadj node={} {:?}", req.node_id, status);
                    let reply = req.reply(status);
                    let _ = berry_channel_send(self.tree_query_h, reply.as_ptr(), reply.len(), core::ptr::null(), 0);
                }
                return;
            }
            if let Some(req) = self.tree_query.take_focus(&raw[..n]) {
                let status = self.focus_live(ui, req.node_id);
                if status == gp::tree_query::ActionStatus::Ok { elog!("launcher: tf node={} ok", req.node_id); }
                else { elog!("launcher: tf node={} {:?}", req.node_id, status); }
                let reply = req.reply(status);
                let _ = berry_channel_send(self.tree_query_h, reply.as_ptr(), reply.len(), core::ptr::null(), 0);
                return;
            }
            if let Some(req) = self.tree_query.take_activate(&raw[..n]) {
                let status = self.activate_live(ui, req.node_id, now);
                if status == gp::tree_query::ActionStatus::Ok {
                    elog!("launcher: ta node={} ok", req.node_id);
                } else {
                    elog!("launcher: ta node={} {:?}", req.node_id, status);
                }
                let reply = req.reply(status);
                let _ = berry_channel_send(self.tree_query_h, reply.as_ptr(), reply.len(), core::ptr::null(), 0);
            }
            return;
        }
        let mut size = 0;
        if nh != 1 || !self.tree_query.accepts(&raw[..n])
            || !page_size_ok(hs[0], &mut size)
            || ui.invalidate(self.desktop.clock).is_err() {
            for &h in &hs[..nh] { let _ = berry_handle_close(h); }
            return;
        }
        let vmo = hs[0];
        let mut req = [0u8; gp::tree_query::REQUEST_LEN];
        req.copy_from_slice(&raw[..n]);
        self.tree_query_pending = Some((vmo, req));
    }

    // 在影子会话试算，写完带外页并成功回复才发布新树序号。
    #[inline(never)]
    fn tree_query_present(&mut self, ui: &UiMain, presented: u64) {
        // Any later presentation invalidates the last grant, even if no
        // query was pending. Hold the readback until the actual snap ends.
        self.swipe_frame = None;
        if self.swipe_key.is_some() && !self.desktop.pager.settled() { return; }
        let Some((vmo, raw)) = self.tree_query_pending.take() else { return; };
        let mut out = [0u8; gp::tree_query::MAX_BYTES];
        let mut snap = SemSnapshot::dump(ui);
        // 只改变已授权会话的带外快照，普通 P0/冒烟快照逐字节不变。
        if self.adjust_key.is_some() {
            if let Some(snapshot) = snap.as_mut() {
                if let Some(i) = self.pager_index(ui, snapshot) {
                    snapshot.wire[i * A11Y_REGION_LEN + 17] = berry_ui::sem::A11Y_ACTION_ADJUST;
                }
            }
        }
        if self.search_key.is_some() {
            // 不复述请求。只读取呈现后仍有焦点的输入槽；字节光标必须落在合法边界。
            snap = snap.and_then(|mut snapshot| {
                let i = self.search_index(ui, &snapshot)?;
                let state = ui.text_input_state(self.desktop.sys.apps.as_ref()?.search)?;
                if !state.focused || !core::str::from_utf8(state.text).ok()?.is_char_boundary(state.caret) { return None; }
                let r = &mut snapshot.scratch[i];
                r.actions = berry_ui::sem::A11Y_ACTION_FOCUS | berry_ui::sem::A11Y_ACTION_TEXT_EDIT;
                r.state |= berry_ui::sem::A11Y_STATE_FOCUSED;
                r.label.fill(0);
                r.label.get_mut(..state.text.len())?.copy_from_slice(state.text);
                r.label_len = state.text.len() as u8;
                berry_ui::sem::encode_a11y_region(&mut snapshot.wire[i * A11Y_REGION_LEN..], r)?;
                elog!("launcher: input verified node={} bytes={} focused=1", r.node_id, state.text.len());
                Some(snapshot)
            });
        }
        if self.clock_key.is_some() {
            // 限本会话时钟：P0 的标签取本次呈现的 Text 属性而非上次的读屏文案。
            // 缺字段、超长或编码失败都让整次读树失败，不返回假成功或截断值。
            snap = snap.and_then(|mut snapshot| {
                let i = self.clock_index(ui, &snapshot)?;
                let text = berry_ui::diagnostic::retained_text(ui, self.desktop.clock)?;
                let r = &mut snapshot.scratch[i];
                r.actions = berry_ui::sem::A11Y_ACTION_TEXT_EDIT;
                r.label.fill(0);
                r.label.get_mut(..text.len())?.copy_from_slice(text);
                r.label_len = text.len() as u8;
                berry_ui::sem::encode_a11y_region(&mut snapshot.wire[i * A11Y_REGION_LEN..], r)?;
                Some(snapshot)
            });
        }
        let mut next = self.tree_query.clone();
        let Some(mut rep) = next.answer(&raw, &mut out, || {
            let snap = snap.as_ref()?;
            Some((presented, &snap.wire[..snap.bytes]))
        }) else { let _ = berry_handle_close(vmo); return; };
        if rep[8] == gp::ST_OK {
            let bytes = u16::from_le_bytes([rep[12], rep[13]]) as usize;
            if write_page(vmo, out.as_ptr(), 0, bytes) != 0 {
                next = self.tree_query.clone();
                let Some(bad) = next.answer(&raw, &mut out, || None) else {
                    let _ = berry_handle_close(vmo);
                    return;
                };
                rep = bad;
            }
            // Only the post-refusal readback, from the exact wire bytes written
            // to the client's VMO. This is one record, not a GUI8 tree dump.
            #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
            if self.usb_probe && rep[8] == gp::ST_OK
                && gp::tree_query::Request::parse(&raw).is_some_and(|r| r.seq == 5)
            {
                if let Some(i) = snap.as_ref().and_then(|s| self.search_index(ui, s)) {
                    if let Some(record) = out[..bytes].chunks_exact(A11Y_REGION_LEN).nth(i) {
                        log_semantic_record(i, record);
                    }
                }
            }
        }
        let _ = berry_handle_close(vmo);
        let sent = berry_channel_send(self.tree_query_h, rep.as_ptr(), rep.len(), core::ptr::null(), 0) == 0;
        // Real keyboard edits must not race the signed client's P0 comparison.
        // This protects the search session on both PS/2 and USB, not just debug.
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        if self.search_key.is_some() {
            if let Some(req) = gp::tree_query::Request::parse(&raw) {
                self.search_readback.snapshot(req.seq, sent && rep[8] == gp::ST_OK);
            }
        }
        if sent {
            if self.swipe_key.is_some() && rep[8] == gp::ST_OK
                && gp::tree_query::Request::parse(&raw).is_some_and(|r| r.seq == 3) {
                let n = u16::from_le_bytes([rep[12], rep[13]]) as usize;
                self.swipe_frame = Some((presented, crate::adjust::frame_hash(presented, &out[..n])));
            }
            self.tree_query = next;
        }
        // 只读三轮或动作后复查结束后不再轮询；stdin 句柄仍由 libc 持有。
        if gp::tree_query::Request::parse(&raw).is_some_and(|req| req.seq >= self.tree_last_seq) {
            self.tree_query_h = 0;
        }
    }
}

impl appshell::pump::HostHooks for LoopHost {
    fn on_input_armed(&mut self) { self.input_armed = true; }

    #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
    fn defer_input(&self) -> bool { self.search_readback.defer_input() }

    /// 字形存储区：整个启动器只有这一个界面树，帧循环独占这一块。
    fn text_arena(&mut self) -> &'static mut [u8] {
        // SAFETY: 这块静态只有本函数往外借，帧循环启动时借一次、此后独占。
        unsafe {
            core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(TEXT_ARENA).cast::<u8>(), TEXT_ARENA_BYTES)
        }
    }

    /// 文字引擎在位却退回点阵：出声（现役恒为零）。
    fn on_text_fallback(&mut self, _ui: &UiMain, fallbacks: u64) {
        crate::elog_fmt(format_args!("launcher: text bitmap fallback n={fallbacks}"));
    }

    fn on_head(&mut self, ui: &mut UiMain, t_now: u64) {
        // —— 待发 spawn 冲刷（加载指示灯刀，首位于本拍）：点击拍置位 +
        //    点灯后本拍 render 已把灯呈现（SUBMIT/FRAME_CALLBACK 过链）
        //    ——此刻真发 APP_SPAWN，阻塞 RPC 期间屏上灯常亮，ack 归来
        //    即熄（spawn_by_id_inner 返回后清除——任务书语义）。回执到手
        //    即查一次表（flush 内 poll_fg）：应用若已建窗，熄灯帧就是带内
        //    帧而不是盖住它的整帧。
        self.flush_pending_spawn(ui, t_now);
        self.tree_query_recv(ui, t_now);
        if self.native_keys != 0 {
            let mut bytes = [0u8; 256];
            for _ in 0..8 {
                let (mut n, mut nh) = (bytes.len(), 0usize);
                let rc = berry_channel_recv(self.native_keys, bytes.as_mut_ptr(), &mut n,
                    core::ptr::null_mut(), &mut nh);
                if rc == BERRY_ERR_AGAIN { break; }
                if rc != 0 || n == 0 { self.native_keys = 0; break; }
                // Native absolute HID messages have their own channel framing;
                // ASCII keyboard batches can never start with this tag.
                if bytes[0] == 0xff {
                    if n == 6 { self.native_pointer(ui, &bytes[..6], t_now); }
                    continue;
                }
                for &c in &bytes[..n] {
                    // Native keyboards have no virtio pointer: make the existing
                    // three tabs reachable without dispatching blind shell input.
                    if c == b'0' && self.kseq == keynav::KSEQ_BASE {
                        self.on_nav_click(ui, self.desktop.nav.home, t_now);
                    } else if (b'4'..=b'9').contains(&c) && self.kseq == keynav::KSEQ_BASE
                        && self.switcher.is_none() && self.opening.is_none()
                        && !self.fgst.fg && !self.covered_by_app() && self.pending_spawn.is_none()
                    {
                        let idx = (c - b'4') as usize;
                        let target = match self.desktop.tabs.cur {
                            0 => self.desktop.slots.get(self.desktop.pager.page() as usize)
                                .and_then(|slots| slots.get(idx)).and_then(|slot| slot.app),
                            1 => self.desktop.sys.apps.as_ref().and_then(|page|
                                page.rows.get(..page.rows_n)?.get(idx)?.app),
                            _ => None,
                        };
                        if let Some(entry) = target.and_then(|i| icons::registry().get(i)) {
                            self.queue_spawn(ui, entry.id_bytes(), t_now);
                        }
                    } else if (b'1'..=b'3').contains(&c) && self.kseq == keynav::KSEQ_BASE
                        && self.switcher.is_none() && self.opening.is_none()
                        && !self.fgst.fg && !self.covered_by_app()
                    {
                        // The immersive home page has no distinct tab nodes yet.
                        if let Err(e) = desktop::switch_sys_page(ui, &mut self.desktop, c - b'1') {
                            elog!("launcher: keyboard page err={e:?}");
                        }
                    } else {
                        self.on_key(ui, c, t_now);
                    }
                }
                self.wake_unless_fg(ui, t_now);
            }
        }

        // —— 输入代答（简报 S5）：收各应用到达的 INPUT_POLL（回执刚登记的 feeder 上可能已有排队的
        //    poll）、答到期的驻留 poll、答缓冲里有货的驻留 poll。放在冲刷之后：新登记的 feeder 同拍接上。
        self.feed_service(t_now);
        // —— 语言地区通知冲刷：feed_service 在 feeder 通道上收到设置应用的 HOST_NOTIFY 就记进
        //    locale_notify；它清 last_clock，要赶在同一拍的时钟续摆之前，所以放在这里。
        self.apply_locale_notify(ui, t_now);

        // —— 前台真值刷新（契约 C3）：①表变更事件——订阅端 READABLE 即醒（事件端
        //    在泵的等待集里），排空后查一次表；②表查拍——前台态/观察窗/快查窗内按
        //    拍距查表（事件的兜底）。表变了即迁移（进前台只置位、本拍 on_tick 收口；
        //    离前台整帧重画回桌面）。桌面稳态三窗皆闭且无事件 = 零 RPC 零额外醒。
        let on_evt = self.drain_table_events();
        // —— 界面样式变更（设置应用的滑杆与深色开关推进窗口管理器、它广播）：圆角系数只影响落笔，当场设、
        //    整帧重画。显示密度牵动桌面与两条带的几何——本进程的版式是建树时手算的像素，运行期不重排，
        //    重启后按新密度建树；字号比例与主题档本进程暂不认（桌面没有暗色的一套配色）。
        if let Some(style) = self.style_evt.take() {
            if style.radius_permille != ui.radius_scale() {
                ui.set_radius_scale(style.radius_permille);
                ui.wake(t_now);
            }
            let style_density = style.density();
            if Some(style_density) != appshell::display::density() && self.style_density_noted != Some(style_density) {
                self.style_density_noted = Some(style_density);
                crate::elog_fmt(format_args!("launcher: display scale changed, takes effect after restart"));
            }
        }
        if on_evt || self.fgst.due(t_now) {
            self.fgst.step(t_now);
            self.poll_fg(ui, t_now, if on_evt { "evt" } else { "poll" });
        }

        // —— 运行呼吸拍（塞班式呼吸灯，1Hz 微脉动）：呼吸窗内每拍按前台
        //    真值续亮/翻相位（"o"↔" "——前台真值由上方表查拍维护，本面不再
        //    另发 TABLE_GET）；真值假 = 熄灯。前台态下翻字只还回左组整组的矩形
        //    （mark_band(status.left) + flush_band——不标灯自己，见 LAMP_OFF），
        //    否则 A 面 set_text 会把整视口带进 damage。拍距由 extra_deadline
        //    保证准时醒（1Hz 一醒——Idle 10s 帽不吞拍）。
        if self.breath_on && t_now >= self.breath_next_ns {
            if self.fgst.fg && !self.band_may_draw(t_now) {
                // 前台应用正在收输入：这一拍让路——只因没静满就把拍点推到静下来再看（等待帽取它）；
                // 只因攒着事件就让拍点停在过去（等待帽不取过去的时刻，不空转），应用来拉时回环顶再评估。
                let retry = self.band_retry(t_now);
                self.breath_next_ns = retry.unwrap_or(t_now);
                self.band_retry_ns = retry;
            } else {
                self.breath_next_ns = t_now.saturating_add(BREATH_BEAT_NS);
                self.band_retry_ns = None;
                if self.fgst.fg {
                    self.breath_lit = !self.breath_lit;
                    set_breath_face(ui, self.desktop.breath, self.breath_lit);
                    self.mark_band(self.desktop.status.left);
                    self.wake_unless_fg(ui, t_now);
                } else {
                    self.breath_on = false;
                    if self.breath_lit {
                        self.breath_lit = false;
                        set_breath_face(ui, self.desktop.breath, false);
                        self.mark_band(self.desktop.status.left);
                        self.wake_unless_fg(ui, t_now);
                    }
                }
            }
        }

        // —— 波一刀 D：armed 窗过期复位（视觉回常态面 + 清窗——wait
        //    deadline 已含本窗，3s 准时醒；复位 set_props 自标 damage
        //    出帧，无需另 wake；前台态下只还回关机键格——mark_band）。
        if let Some(dl) = self.power_armed {
            if t_now > dl {
                set_power_face(ui, &self.desktop.nav, false);
                self.mark_band(self.desktop.nav.power);
                self.power_armed = None;
            }
        }

        // —— 波一刀 B：状态栏真时钟续摆——稳态每 10s（IDLE 帽）醒一回，
        //    读 CLOCK_REALTIME；分钟字变才动笔（set_text 等长换文 = 纯
        //    PAINT；a11y label 同步 in-place 覆写）+ wake（Idle→Run 保
        //    产出帧——inject_swipe 同款正统路径）。分钟界最迟 10s 内
        //    换字（分钟级摆字语境足够）。前台态下只还回左组整组的矩形
        //    （mark_band(status.left) + flush_band——时钟与跟在它后面的两枚灯是一块，
        //    见 LAMP_OFF），不再整屏重画盖掉应用画面；应用正在收输入时让路
        //    （band_may_draw），静下来再换字。
        let mut rt = 0u64;
        if berry_clock_read(CLOCK_REALTIME, &mut rt) == 0 {
            if let Some(face) = self.locale.face((rt / 1_000_000_000) as i64) {
                if self.last_clock != Some(face) {
                    if self.fgst.fg && !self.band_may_draw(t_now) {
                        self.defer_band(t_now);
                    } else {
                        self.band_retry_ns = None;
                        if let Err(e) = ui.set_text(self.desktop.clock, face.text()) {
                            fail(&format!("clock set_text err={e:?}"));
                        }
                        self.mark_band(self.desktop.status.left);
                        // 读屏标签带时区（屏面上不显——2026-12-03 起只显时刻）：`HH:MM Shanghai`。
                        let mut label = [b' '; appshell::scene::STATUS_CLOCK_MAX + 1 + 40];
                        let n = face.len as usize;
                        label[..n].copy_from_slice(face.text());
                        let zone = self.locale.zone_name();
                        let mut tail = zone;
                        if let Some(at) = tail.iter().rposition(|&b| b == b'/') {
                            tail = &tail[at + 1..];
                        }
                        let zl = tail.len().min(40);
                        label[n] = b' ';
                        label[n + 1..n + 1 + zl].copy_from_slice(&tail[..zl]);
                        // a11y in-place 覆写（同节点不占新槽）；Err 非关键面容忍。
                        let _ = ui.set_a11y(self.desktop.clock, berry_ui::ROLE_TEXT, &label[..n + 1 + zl]);
                        self.wake_unless_fg(ui, appshell::rpc::now());
                        self.last_clock = Some(face);
                    }
                }
            }
        }
    }

    fn on_msgs(&mut self, ui: &mut UiMain, msgs: &MsgBuf, t_now: u64) {
        for m in msgs.iter() {
            match m {
                // 导航键长按即动作：引擎对按住超过 450 毫秒的按下在抬起时只产 Release 不产 Click，
                // 导航键原先只挂 Click——按得慢一点（远端输入的延迟、手慢的用户）就静默无操作。
                // 长按与点击同一个动作面（五键都是「一击一义」，没有长按专属语义）；桌面格与系统页
                // 的长按不落 spawn 面，照旧无动作。
                Msg::LongPress { node } if nav_msg_acts(NavMsg::LongPress, *node, &self.desktop.nav) => {
                    self.nav_key_fire(ui, *node, t_now);
                }
                // 导航键按压反馈（2026-12-05）：按下亮圆，抬起、取消时撤回——动作仍只在点击与长按上。
                Msg::Press { node, .. } if is_nav_key(*node, &self.desktop.nav) => {
                    self.nav_key_face(ui, *node, true, t_now);
                }
                Msg::Release { node, .. } | Msg::Cancel { node } if is_nav_key(*node, &self.desktop.nav) => {
                    self.nav_key_face(ui, *node, false, t_now);
                }
                // 手指从键上滑出去（引擎改走拖拽，抬起不再产点击）：圆同样撤回。
                Msg::DragStart { node, .. } | Msg::DragEnd { node, .. } if is_nav_key(*node, &self.desktop.nav) => {
                    self.nav_key_face(ui, *node, false, t_now);
                }
                Msg::Click { node } => {
                    // 五键导航先判（含 BottomTabs 三页位——命中 = 消费，
                    // 不落槽 spawn 面）。导航键是覆盖态的逃生面，恒最先、
                    // 前台态下恒可达。双击幂等窗撤销与动作面都在 nav_key_fire 里。
                    if !self.nav_key_fire(ui, *node, t_now) {
                        // 切换器开着：内容带的指针事件在 `on_pointer_frame` 就截给了切换器，导航键与页签的
                        // 点击在上面已经消费——走到这里的点击落于状态栏或导航带之内，点到带区空白（排除
                        // 时钟文本与状态栏图标）按「点空白」关切换器回桌面。
                        if self.switcher.is_some() {
                            let st = &self.desktop.status;
                            let on_status_glyph = *node == st.clock
                                || *node == st.busy
                                || *node == st.breath
                                || st.icons.contains(node);
                            if !on_status_glyph {
                                self.close_switcher(ui, t_now);
                            }
                            continue;
                        }
                        // 开应用放大动画（含等第一帧的占位期）吞掉内容带的一切非导航点击（含同批多击），
                        // 不拆动画、不穿透到底下图标二次 spawn。
                        if self.opening.is_some() {
                            continue;
                        }
                        // 前台真值门、双击幂等窗、系统页或桌面图标——与收起动效期间点下的那一击同一条路。
                        self.dispatch_desktop_click(ui, *node, t_now);
                    }
                }
                _ => {
                    // pager.on_msg true = 翻页目标变更 → a11y/press 重挂
                    //（幂等；Err = 容量违例 fail 收口）。sys 页在树时桌面
                    // 被整面盖住——隐藏 pager 不吃翻页手势（可见性真相面；
                    // Msg 不劫持，只是不喂）。前台态同律不吃（应用画面在
                    // 上，翻页只会在其下换页）。
                    if !self.fgst.fg
                        && self.switcher.is_none()
                        && self.opening.is_none()
                        && self.desktop.tabs.cur == 0
                        && self.desktop.pager.on_msg(ui, m)
                    {
                        if let Err(e) = desktop::rehang_view(ui, &mut self.desktop) {
                            fail(&format!("rehang view err={e:?}"));
                        }
                    }
                }
            }
        }
        // —— 组件事件（widget_react 派发面）——设置控件真值回写 + 持久化（Toggle/Seg/Radio 翻转与 Slider 拖动均由引擎组件反应面即时改 props，此处只追真值镜像与落盘）。
        //    前台态排空并丢弃：按压反应在引擎输入泵里就跑完了（设置页在底下时内容带点到开关，控件 props 已翻），事件丢弃后镜像与盘上的文件不变；再按镜像把设置页四枚控件的 props 写回（`syspages::restore_from_mirror`）——离前台整帧重画时控件与真值一致，翻转不残留。
        let evs = ui.take_events();
        if self.fgst.fg {
            if evs.iter().next().is_some() {
                let (boot, settings) = (self.desktop.sys.boot, self.desktop.sys.settings);
                if let Some(page) = self.desktop.sys.setpg.as_ref() {
                    syspages::restore_from_mirror(ui, page, boot, &settings);
                }
            }
        } else {
            for ev in evs.iter() {
                on_widget_event(ui, &mut self.desktop, ev.event, ev.value);
            }
        }
    }

    fn on_tick(&mut self, ui: &mut UiMain, t_now: u64) {
        // 收起动效期间点下的那一击：先当场收掉叠层，再照点位走底下那套点击面（点到图标就开它——接住面一撤，
        // 点位下就是桌面）。没落在可点的东西上就只是把动画收完。
        if let Some((x, y)) = self.close_tap_due.take() {
            if self.opening.as_ref().is_some_and(|op| op.is_closing()) {
                if let Some(op) = self.opening.take() {
                    crate::openanim::finish(ui, op);
                }
            }
            if let Some(node) = ui.node_at(x, y) {
                self.dispatch_desktop_click(ui, node, t_now);
            }
        }
        // 卡片多任务切换器：先消费本拍截流的指针事件，再推弹簧并落动作。
        self.step_switcher(ui, t_now);
        // 开应用放大动画：推一拍、到门槛发 spawn、等第一帧过了帽就撤。
        self.step_opening(ui, t_now);
        // snap 动画步进（每迭代必调——snap 驱动面；返回值仅为「有吸附
        // 在推进」观察位，自测判据已不依赖）。
        self.desktop.pager.tick(ui, t_now);
        // 前台态帧收口（契约 C3）：render 前最后一位（pump 序 on_head →
        // 输入泵 → on_msgs → on_tick → render_frame），此时本拍全部 damage
        // 已就位：带内改文的整视口、按压反馈格、空集唤醒的 FULL——内容带
        // 一律丢弃，只还回带内改文节点。非前台态：带内记账清空（整视口
        // damage 由 render 自然消费，本就整屏重画）。
        if self.fgst.fg {
            self.flush_band(ui, t_now);
        } else {
            self.band_dirty = [None; BAND_DIRTY_MAX];
            self.band_full_repaint = false;
        }
    }

    fn on_presented(&mut self, ui: &mut UiMain, presented: u64) {
        // A successful local present callback is the only sampling point.
        // The test-only report takes no extra wakeups and exports only the page anchor.
        if self.smoke && self.selftest && self.has_input && !self.fgst.fg {
            let page = self.desktop.pager.page();
            let sample = match self.st {
                Selftest::WaitFirst => presented == 1,
                Selftest::Settle1 { pc, .. } => presented > pc && page == 1,
                Selftest::Settle2 { pc, .. } => presented > pc && page == 2,
                Selftest::Done => !self.click_ready && page == 0
                    && self.snap_frame.is_some_and(|pc| presented > pc),
            };
            if sample {
                // 一次 dump、两份消费（#98 页锚回执 + Done 态的目标记录）——
                // 同一呈现帧同一份数据；#98 的四条回执规则原样不动。常态
                // （无哨兵）上面的门已短路，此处零额外动作。
                if let Some(snap) = SemSnapshot::dump(ui) {
                    smoke_semantic_frame(&snap, presented);
                    // 轮 12 读树首片：Done 态样本（点击前末帧）全树回执——
                    // 同一次 dump、同一份快照、同一呈现帧。
                    if matches!(self.st, Selftest::Done) {
                        smoke_semantic_tree(&snap, presented);
                        // 语义点击目标（#107）：Done 态样本 = 点击前末帧（click
                        // ready 在同一迭代的 on_frame 才打——本回执之后、注入
                        // 之前不再有采样）。
                        smoke_semantic_target(ui, &self.desktop, &snap, presented);
                    }
                }
            }
        }
        if !self.launched && presented >= 1 {
            // 标记（字节精确）：首帧呈现回执过链恰一次。附带遥测快照行
            //（refresh 刀4 第一个读者到席证）：jank/deadline_miss/
            // spinup_late/wakes/frames 全零策略账本只读快照——判定单源
            // 在引擎循环。
            let t = ui.telemetry();
            let jank_n = t.last(16).filter(|r| r.jank).count();
            println!(
                "launcher: telem f={} w={} i={} d={} s={} j={}",
                t.frames(),
                t.wakes(),
                t.idle_exits(),
                t.deadline_miss(),
                t.spinup_late_frames(),
                jank_n
            );
            println!("LAUNCH ok");
            // 导航键位自报：网页客户端下面那排导航键按钮按这一行点（tools/berry/web/berry.js 经
            // /api/navgeom 取）——三枚键命中区的中心，客机像素坐标。首帧呈现后布局已定，此刻的界
            // 就是最终的界。
            let (vw, vh) = ui.viewport();
            let centre = |n: NodeId| ui.bounds(n).map(|r| (r.x + r.w / 2, r.y + r.h / 2)).unwrap_or((-1, -1));
            let (bx, by) = centre(self.desktop.nav.back);
            let (hx, hy) = centre(self.desktop.nav.home);
            let (rx, ry) = centre(self.desktop.nav.recents);
            elog!("launcher: navgeom w={vw} h={vh} back={bx},{by} home={hx},{hy} recents={rx},{ry} end");
            // ARM production shells use the dedicated boot endpoint only
            // after FRAME_CALLBACK and buffer return. The supervisor also
            // requires its own successful APP_LIST transaction. Do not steal
            // stdin from desktop keys or a TREE_QUERY session.
            #[cfg(target_arch = "aarch64")]
            if self.prod_form && self.native_keys == 0 && self.tree_query_h == 0
                && std::env::args().nth(1).as_deref() == Some("--boot-ack") {
                let h = berry_libc::io::stdin_h();
                let apps = icons::registry().len();
                let nav = [(bx, by), (hx, hy), (rx, ry)].iter().all(|&(x, y)|
                    (0..vw as i32).contains(&x) && (0..vh as i32).contains(&y));
                let ready = self.input_armed && self.evt_h != 0 && apps != 0 && nav;
                #[cfg(feature = "tablet-shell")]
                let ready = ready && self.desktop.panel.valid(ui);
                let shell = if cfg!(feature = "tablet-shell") { "tablet-shell" }
                    else if cfg!(feature = "phone-shell") { "phone-shell" }
                    else { "desktop-shell" };
                elog!("launcher: shell={shell} presented={presented} apps={apps} ack={ready}");
                let _ = berry_channel_send(h, &u8::from(ready), 1, core::ptr::null(), 0);
                let _ = berry_handle_close(h);
            }
            // 开机事件环（契约 §6.1 第 28 行「DESKTOP | 桌面首帧已呈现；终态，
            // 1000 只由它置」）：**与 `LAUNCH ok` 同一时刻**——首帧 FRAME_CALLBACK
            // 过链、presented ≥ 1 的这一拍，早一拍都不行（上一站 LAUNCH_ROUTE 在
            // 表订阅毕、进帧循环前）。
            let _ = berry_boot_event(0, STAGE_DESKTOP, 0);
            self.launched = true;
            self.first_frame_ns = Some(appshell::rpc::now());
            // The x86 boot probe ends at berryctl EOF. Give physical input a
            // bounded window before the first query, not between the tampered
            // edit and its readback. Keep pumping input and presenting frames.
            #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
            if self.usb_probe {
                self.query_after = self.first_frame_ns.map(|t| t.saturating_add(2_000_000_000));
            }
        }
        self.tree_query_present(ui, presented);
        if self.fgst.fg && self.fg_e2e {
            self.ink_seeded = true;
        }
    }

    /// refresh 刀1 §4-5：PANEL_CAPS 率通路串口证据行（规范 §11 验收面；
    /// 仅 v2 面打印——旧内核混跑缺席即旧面，非异常。标记互非子串已核
    ///（tools/ 零 PANEL））。注入面与 pump 默认实现同式（set_vsync——
    /// 覆写内直写，防 `Trait::method(self,…)` 解析回本覆写的自递归）。
    fn on_panel_caps(&mut self, ui: &mut UiMain, caps: Option<&gp::PanelCapsRep>) {
        if let Some(c) = caps {
            println!("PANEL ok hz={} ns={}", c.current_hz, c.current_period_ns);
            ui.set_vsync(c.current_period_ns as u64, c.current_phase_ns as u64);
        }
    }

    fn on_frame(&mut self, ui: &mut UiMain, presented: u64, t_now: u64) {
        // —— 自测状态机（boot 一次性；标记字节精确）——
        match self.st {
            Selftest::WaitFirst => {
                if !self.selftest {
                    // 门控短路（I3）：真实交互 boot（非冒烟 ∧ 壁钟在场）
                    // 不自测——两轮 swipe 与真实输入同队列相撞的开机
                    // 「点不动」窗整体消失。LAUNCH ok/telem 不受影响
                    //（on_presented 面）；PAGE ok 在此形态无断言面。
                    self.st = Selftest::Done;
                } else if presented > 0 {
                    inject_swipe(ui, t_now);
                    self.st = Selftest::Settle1 { pc: presented, deadline: t_now + SETTLE_CAP_NS };
                }
            }
            Selftest::Settle1 { pc, deadline } => {
                // 落定判据 = 裁定 + 帧流：page() 即时反映翻页裁定
                //（DragEnd 当帧）；presented>pc = 注入后已有帧呈现——
                // tick/动画活性由同循环帧流背书。终验竞态定谳：曾以
                // `!pager_anim`（吸附动画完成帧）为判据——完成帧本身
                // tick=true，TCG 争用宿主下每帧 render+blit+3 RPC 可
                // 100-400ms，240ms 动画全程竞速 5s 帽：首个过帽迭代恰
                // 逢完成帧 → timeout 吞掉本已成立的落定（rig 实证：超时
                // 时 page=1、桌面存活续渲）。
                if self.desktop.pager.page() == 1 && presented > pc {
                    inject_swipe(ui, t_now);
                    self.st = Selftest::Settle2 { pc: presented, deadline: t_now + SETTLE_CAP_NS };
                } else if t_now > deadline {
                    elog!(
                        "launcher: selftest page1 settle timeout (page={})",
                        self.desktop.pager.page()
                    );
                    self.st = Selftest::Done;
                }
            }
            Selftest::Settle2 { pc, deadline } => {
                // 同 Settle1 判据（裁定 + 帧流）——竞态面同理。
                if self.desktop.pager.page() == 2 && presented > pc {
                    // 标记（字节精确）：两轮翻页各落一帧呈现。
                    println!("PAGE ok n=2");
                    // 段④ 收尾：自测只验状态机，落回 page 0（默认布局的
                    // app 全在第 0 页；停在 page 2 = 用户看到空桌面）。
                    self.desktop.pager.snap_to(ui, 0);
                    if let Err(e) = desktop::rehang_view(ui, &mut self.desktop) {
                        fail(&format!("rehang view reset err={e:?}"));
                    }
                    // 命中面回 page 0 的呈现基线（click ready 状态谓词用）。
                    self.snap_frame = Some(presented);
                    self.st = Selftest::Done;
                } else if t_now > deadline {
                    elog!(
                        "launcher: selftest page2 settle timeout (page={})",
                        self.desktop.pager.page()
                    );
                    self.st = Selftest::Done;
                }
            }
            Selftest::Done => {}
        }

        // —— 段④ click ready 非标记门（规则/07 A32：状态谓词，禁睡等竞速）
        //    `snap_to(0)` 落位后须已再呈一帧（presented 增长 = 吸附完成帧
        //    出，命中面稳落 page 0）才宣布可注入；`has_input` 缺席或非冒烟
        //    模式恒不打（冻结相/正常 boot 字节零扰动）。恰一次。
        if click_ready_gate(
            self.smoke,
            self.has_input,
            self.click_ready,
            self.snap_frame,
            presented,
            self.desktop.pager.page(),
        ) {
            println!("launcher: click ready");
            self.click_ready = true;
        }
    }

    fn extra_deadline(&mut self) -> Option<u64> {
        // 刀 D armed 窗 + 呼吸拍 + 前台表查拍纳入等待帽：取最早——armed 3s
        // 准时醒过期复位（不醒 = 红键滞留 IDLE 帽 10s，确认语义受损）；呼吸
        // 拍 1Hz 准时醒（不醒 = 灯滞留 Idle 帽，脉动语义受损）；表查拍准时
        // 醒（不醒 = 应用退场要拖到 10s 帽才回桌面）。三窗皆闭 = None。
        // 呼吸拍点只在它落在未来时才进等待帽：让路时停在过去的拍点取了就是空转。
        let now_ns = appshell::rpc::now();
        let breath = if self.breath_on && self.breath_next_ns > now_ns { Some(self.breath_next_ns) } else { None };
        let fg = self.fgst.deadline(now_ns);
        let sw_anim = self
            .switcher
            .as_ref()
            .and_then(|sw| sw.ctrl.is_animating().then_some(now_ns.saturating_add(16_000_000)));
        let open_anim = self
            .opening
            .as_ref()
            .and_then(|op| (!op.zoom.done()).then_some(now_ns.saturating_add(16_000_000)));
        let open_hold = self.opening.as_ref().and_then(|op| op.hold_deadline());
        let pending_sp = self.pending_spawn.is_some().then_some(now_ns.saturating_add(1_000_000));
        [
            self.power_armed,
            #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
            self.query_after,
            sw_anim,
            self.sw_close_dl,
            open_anim,
            open_hold,
            pending_sp,
            breath,
            fg,
            self.band_retry_ns, // 让了路的带内帧：前台应用静下来准时醒再看
            self.router.earliest_deadline(), // 驻留的 INPUT_POLL 到点要答 ST_EAGAIN（简报 S5）
        ]
        .into_iter()
        .flatten()
        .min()
    }

    /// 指针帧截流（简报 S5 输入代答）：前台有应用且这一帧归它（内容带里的按下开锁、手势粘滞到抬起
    /// 或取消）就换成窗内坐标投给它的 feeder 并立刻试答，返回 true（泵不进引擎）；其余返回 false
    /// 照旧进引擎。前台真值是上一次查表的结果（可能比窗表旧一拍）——判定只看「非空」。开机首帧
    /// 上屏之前（[`boot_input_dropped`]）的帧整个吞掉。
    fn on_pointer_frame(&mut self, ev: &gp::PointerEvent) -> bool {
        if boot_input_dropped(self.launched, ev.timestamp_ns, self.first_frame_ns) {
            return true;
        }
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        if self.pointer_probe && matches!(ev.phase, gp::PHASE_DOWN | gp::PHASE_UP) {
            let phase = if ev.phase == gp::PHASE_DOWN { "down" } else { "up" };
            println!("launcher: on_pointer_frame phase={phase} x={} y={} buttons={}",
                     ev.x, ev.y, ev.buttons);
        }
        if let Some(ref sw) = self.switcher {
            let to_engine = match ev.phase {
                gp::PHASE_DOWN => {
                    let e = !(ev.y >= sw.vp.content_top && ev.y < sw.vp.content_bottom);
                    self.sw_engine_stream = e;
                    e
                }
                gp::PHASE_UP | gp::PHASE_CANCEL => {
                    let e = self.sw_engine_stream;
                    self.sw_engine_stream = false;
                    e
                }
                _ => self.sw_engine_stream,
            };
            if to_engine {
                return false;
            }
            if self.sw_ptr_n < self.sw_ptrs.len() {
                self.sw_ptrs[self.sw_ptr_n] = Some(*ev);
                self.sw_ptr_n += 1;
            }
            return true;
        }
        // 收起动效（主页键、根页返回键之后卡缩回图标那一段）期间点内容带：不吞——落下记位，抬起时没拖出
        // 闲散就算一次点击，记下来等本拍的 `on_tick` 当场收掉叠层、照点位走底下那套点击面（点到图标就开它）。
        // 导航带照旧交给引擎（导航键是逃生面）。放大那一段（含等首帧的占位）仍由引擎的点击面整击吞掉。
        if self.opening.as_ref().is_some_and(|op| op.is_closing()) {
            if ev.y >= self.close_band_h {
                return false;
            }
            let slop = berry_ui::drag_slop_px_for(self.desktop.sys.big).unsigned_abs() as u32;
            match ev.phase {
                gp::PHASE_DOWN => self.close_tap = Some((ev.x, ev.y)),
                gp::PHASE_UP => {
                    if let Some((x0, y0)) = self.close_tap.take() {
                        let far = ev.x.abs_diff(x0) > slop || ev.y.abs_diff(y0) > slop;
                        if !far {
                            self.close_tap_due = Some((x0, y0));
                        }
                    }
                }
                gp::PHASE_CANCEL => self.close_tap = None,
                _ => {}
            }
            return true;
        }
        let fg = self.fgst.fg && self.router.has_feeders();
        let in_content = self.fg_rect.map_or(false, |r| inputfeed::in_rect(ev.x, ev.y, r));
        let Some(i) = self.router.route(fg, ev.phase, in_content) else {
            return false;
        };
        let (ox, oy) = self.fg_origin;
        self.feed_push(i, inputfeed::to_window(ev, ox, oy));
        self.feed_flush(i);
        true
    }

    /// 键盘帧截流：前台有 feeder 就把原帧（device_id = 键盘、x = 字节）投给最近登记的那个（前台
    /// 应用），返回 true（泵不调 `on_key`——启动器的键盘导航不动）；否则 false 照旧。
    fn on_key_frame(&mut self, ev: &gp::PointerEvent) -> bool {
        if boot_input_dropped(self.launched, ev.timestamp_ns, self.first_frame_ns) {
            return true;
        }
        if !(self.fgst.fg && self.router.has_feeders()) {
            return false;
        }
        let Some(k) = self.router.newest() else { return false };
        self.feed_push(k, *ev);
        self.feed_flush(k);
        true
    }

    // The virtio pump calls the trait hook, not an inherent method of the
    // same name. Native channel input and keyboard frames share this path.
    fn on_key(&mut self, ui: &mut UiMain, code: u8, ts_ns: u64) {
        self.desktop_key(ui, code, ts_ns);
    }

    /// 撞上 present 让位的帧直接丢、不进重试环：前台态下启动器只画带内帧（呼吸灯与时钟），连续出帧
    /// 的应用（相机 10 fps）在前台时每秒都可能撞忙——进了 8 秒重试环，回环顶的输入收发与代答就停
    /// 8 秒，到帽再 `fail` 就是进程活着却永不再响应；丢一帧只是灯晚一拍。
    fn drop_frame_on_busy(&mut self) -> bool {
        // 铺到边首张全带墨面未呈前不丢帧（撞上应用首帧提交时步进让位重试，保符号必落）；
        // 呈现过后的 1Hz 呼吸灯与时钟照旧撞忙即丢。放大动画发完 spawn 等应用首帧期间若撞忙也直接丢，
        // 绝不排队等新应用 RELEASE 后把占位卡盖回去。
        (self.fgst.fg && (!self.fg_e2e || self.ink_seeded))
            || self.opening.as_ref().is_some_and(|op| op.spawned)
    }

    /// 前台为铺到边应用时走透明墨面提交（`INK_SURFACE_ID = 0xFFFE`）；桌面态与旧避让窗
    /// 走原有不透明整屏面（`0xFFFF`）。
    fn ink_surface(&mut self) -> bool {
        self.fgst.fg && self.fg_e2e
    }

    /// 额外唤醒句柄：各应用输入通道端（应用一发 INPUT_POLL 即醒，不等空闲帽）。
    fn extra_wake_handles(&mut self, out: &mut [Handle; appshell::pump::EXTRA_WAKE_MAX]) -> usize {
        let mut hs = [0 as Handle; FEEDERS_MAX];
        let n = self.router.wake_handles(&mut hs);
        for (o, h) in out.iter_mut().zip(hs.iter()).take(n) {
            *o = *h;
        }
        let mut used = n;
        if self.native_keys != 0 && used < out.len() {
            out[used] = self.native_keys;
            used += 1;
        }
        // A queued query is already readable: don't spin on it during the hold.
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        if self.query_after.is_some() { return used; }
        if self.tree_query_h != 0 && used < out.len() {
            out[used] = self.tree_query_h;
            used += 1;
        }
        used
    }

}

fn bui_reload_gate(smoke: bool, prod_form: bool) -> bool { smoke && !prod_form }

fn bui_reload_scan(_buf: &mut [u8; 12], len: &mut usize, byte: u8) -> bool {
    const PREFIX: &[u8] = b"BUIRELOAD\n";
    if *len >= PREFIX.len() || byte != PREFIX[*len] {
        *len = 0;
        return false;
    }
    *len += 1;
    if *len == PREFIX.len() { *len = 0; return true; }
    false
}

impl LoopHost {
    /// 键盘消费面（输入链族批 2026-11-21，总审计 input-chain P1「键盘
    /// 回退后本批重建；Router/焦点路由面不含——归 B-infra 刀自理）：
    /// 覆写 on_key 接 [`keynav::seq_step`] 重组 ESC[A/B 序列，上/下键
    /// 落 pager 相邻页。三重门（2026-11-20 键盘消费刀原设计）：
    /// ① 重组先行——序列态恒推进（门在动作后判：tab/覆盖起落不冻结
    /// 序列，跨界残帧不悬置成跨态死结）；
    /// ② 非桌面态吞——sys 页在树（`tabs.cur != 0`，on_msgs 喂 pager
    /// 同律：桌面被 sys 页不透明底整面盖住）或应用窗覆盖（翻页重画
    /// 会把桌面画到 app 像素上面——v1 无合成器共享 fb；查表
    /// fail-open）；
    /// ③ 边界页无操作——page 0 上键饱和停驻、末页下键越界拒（统一
    /// page_node 存在性预判，免空 rehang 空重画）。
    /// 翻页收尾 = snap_to + rehang_view（on_nav_click snap_page 同款）；
    /// wake 归 pump 键帧批后统一 wake（on_key continue 不 push_pointer，
    /// 该 wake 是键盘路径唯一起振面）——本覆写零 wake 笔零打印（翻页
    /// 非冒烟断言件，PAGE ok 是 swipe 自测标记）。
    fn desktop_key(&mut self, ui: &mut UiMain, code: u8, ts_ns: u64) {
        if bui_reload_gate(self.smoke, self.prod_form)
            && bui_reload_scan(&mut self.bui_reload_buf, &mut self.bui_reload_len, code)
        {
            // 预读 stash 应用（零 fs——帧环 fs 会按帽卡住桌面，gui_guard
            // 布局数据面门）：boot 期 stash_bui_hot2 已完成读与解析分型。
            if let Some((buf, len)) = take_bui_hot2_runtime() {
                if ui.set_text(self.desktop.clock, &buf[..len]).is_ok() {
                    self.bui_generation = self.bui_generation.saturating_add(1);
                    // 从活树 Props::Text 读回，区别于请求缓冲回显；仅一致时
                    // 宣布闭环成功。
                    if let Some(actual) = ui.text_content(self.desktop.clock) {
                        if actual == &buf[..len] {
                            let text = core::str::from_utf8(actual).unwrap_or("");
                            println!("launcher: BUISWAP gen={} text={} ok", self.bui_generation, text);
                        } else {
                            elog!("launcher: BUISWAP gen={} readback-mismatch", self.bui_generation);
                        }
                    } else {
                        elog!("launcher: BUISWAP gen={} readback-missing", self.bui_generation);
                    }
                } else {
                    elog!("launcher: BUISWAP gen={} capacity", self.bui_generation.saturating_add(1));
                }
            } else if bui_hot2_is_bad() {
                elog!("launcher: BUISWAP gen={} bad-tlv", self.bui_generation.saturating_add(1));
            }
            return;
        }

        // 正常输入链注入键序列，客机按 node_id 语义派发。常态短路零漂移；
        // Inactive 交还正常键路，Partial/Complete 吞掉不进 keynav）。
        if sem_dispatch_gate(self.smoke, self.prod_form) {
            match sem_dispatch_scan(&mut self.sem_disp_buf, &mut self.sem_disp_len, code) {
                SemDispatchScan::Complete(node_id) => {
                    sem_dispatch(self, ui, node_id, ts_ns);
                    return;
                }
                SemDispatchScan::Partial => return,
                SemDispatchScan::Inactive => {}
            }
        }
        // On the apps page the focused editor owns the entire keyboard stream
        // (including ESC sequences). The desktop pager keeps its own decoder.
        #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
        if let Some(node) = self.focused_search(ui) {
            self.kseq = keynav::KSEQ_BASE;
            if self.table_get().is_ok_and(|table| !foreground(&table))
                && ui.key_input(code, ts_ns) == berry_ui::text_edit::KeyAct::Changed
            {
                // Copy the inline value before updating the same UI tree.
                let term = ui.input_text(node).and_then(|s| berry_ui::desc::TextBuf::new(s).ok())
                    .unwrap_or_else(|| fail("search input readback"));
                let page = self.desktop.sys.apps.as_mut().unwrap(); // focused_search checked it
                if syspages::apply_search(ui, page, term.as_bytes(), self.desktop.sys.filter).is_err()
                    || desktop::rehang_view(ui, &mut self.desktop).is_err()
                {
                    fail("search refresh");
                }
            }
            return;
        }
        let Some(nav) = keynav::seq_step(&mut self.kseq, code) else {
            return; // 吞/续态（keynav 吞面纪律——表外/失序/基态字节全静默）
        };
        if self.desktop.tabs.cur != 0
            || self.fgst.fg
            || self.switcher.is_some()
            || self.opening.is_some()
            || self.covered_by_app()
        {
            return; // 非桌面态：sys 页 / 切换器 / 放大动画 / 应用前台态或窗覆盖——键不达 pager
        }
        let p = self.desktop.pager.page();
        let target = match nav {
            keynav::KeyNav::PagePrev => p.saturating_sub(1),
            keynav::KeyNav::PageNext => p.saturating_add(1),
        };
        self.move_page(ui, target);
    }

    // 键盘与已授权的语义动作共用翻页和重挂路径。
    fn move_page(&mut self, ui: &mut UiMain, target: u8) -> bool {
        if target == self.desktop.pager.page() || self.desktop.pager.page_node(target).is_none() {
            return false;
        }
        self.desktop.pager.snap_to(ui, target);
        if let Err(e) = desktop::rehang_view(ui, &mut self.desktop) {
            fail(&format!("key rehang view err={e:?}"));
        }
        self.desktop.pager.page() == target
    }
}

impl LoopHost {
    fn native_pointer(&mut self, ui: &mut UiMain, bytes: &[u8], t_now: u64) {
        use appshell::pump::HostHooks;
        if bytes.len() != 6 || bytes[1] > 1 || bytes[3] >= 128 || bytes[5] >= 128 { return; }
        let pressed = bytes[1] == 1;
        let phase = match (self.tablet_down, pressed) {
            (false, true) => gp::PHASE_DOWN,
            (true, true) => gp::PHASE_MOVE,
            (true, false) => gp::PHASE_UP,
            (false, false) => return,
        };
        self.tablet_down = pressed;
        let (w, h) = ui.viewport();
        let scale = |lo, hi, extent: u32| {
            ((u16::from_le_bytes([lo, hi]) as u64 * extent as u64) >> 15) as u32
        };
        let x = scale(bytes[2], bytes[3], w);
        let y = scale(bytes[4], bytes[5], h);
        let ev = gp::PointerEvent {
            phase, x, y, timestamp_ns: t_now, pointer_id: 1, device_id: gp::DEV_POINTER,
            buttons: if pressed { gp::BUTTON_L } else { 0 }, flags: 0,
            pressure: gp::PRESSURE_UNAVAILABLE, contact_major: 0, contact_minor: 0, history_len: 0,
            history: [gp::Sample { timestamp_ns: 0, x: 0, y: 0 }; gp::INPUT_SAMPLES_MAX - 1],
        };
        if !self.on_pointer_frame(&ev) {
            let pe = PtrEvent::from_wire(phase, 1, x, y, t_now, ev.buttons, ev.pressure);
            if let Err(e) = ui.push_pointer(pe) { elog!("launcher: tablet err={e:?}"); }
        }
        ui.wake(t_now);
    }
}

impl LoopHost {
    /// 覆盖态判据（on_key 门查询面，只判在场不收盖）：TABLE_GET 快照内可见
    /// 非自 APP 窗在场 = 桌面被应用画面覆盖。查表失败 fail-open（false：
    /// 判据病态不连坐桌面常行为）。
    fn covered_by_app(&self) -> bool {
        match self.table_get() {
            Ok(snap) => foreground(&snap),
            Err(_) => false,
        }
    }

    /// 窗表快照一次（TABLE_GET，非阻塞全量）：Ok = 快照；Err = 1B 状态应答的 st
    /// 或畸形应答时的首字节。按 wmd 现行实现 TABLE_GET 恒直答快照（ST_BUSY 只出
    /// 在 present 域中继与 presarb 闸，不闸表查），Err 是防御面——消费侧一律
    /// 「查败不改态」。
    fn table_get(&self) -> Result<gp::WmSnapshot, u8> {
        let mut req = [0u8; 256];
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let m = gp::encode_wm_table_get_req(&mut req);
        let (n, _) = rpc(self.hw, &req[..m], &[], &mut rep, &mut rhs);
        match gp::parse_wm_snapshot_rep(&rep[..n]) {
            Some(Ok(snap)) => Ok(snap),
            Some(Err(st)) => Err(st),
            None => Err(rep[0]),
        }
    }

    /// 表查一次并迁移前台真值（`src` = 触发面，进诊断行）。查败与桌面态分开：
    /// 查败不改态、不重画、100ms 后重查（畸形应答不当「表空」——查败即离前台
    /// 会把还活着的应用画面盖掉）。进前台 = 只置位（本拍 on_tick 的 flush_band
    /// 收口丢内容带 damage）；离前台 = [`Self::leave_fg`] 整帧重画。
    fn poll_fg(&mut self, ui: &mut UiMain, t_now: u64, src: &str) {
        let r = self.table_get();
        match look(r.as_ref().map_err(|&st| st)) {
            Look::Bad(st) => {
                elog!("launcher: fg table bad st={st} src={src}");
                self.fgst.retry_fast(t_now);
            }
            Look::Fg => {
                if fg_change(self.fgst.fg, true).is_some() {
                    let v = r.as_ref().ok().map(|s| s.version).unwrap_or(0);
                    // 用户正停在切换器里（不是点卡回来的路上），这会儿有应用窗冒出来——把冒出来的窗
                    // 收进后台、切换器重开（它成了一张带画面的卡），不进前台。
                    if self.switcher.is_some() && self.sw_close_dl.is_none() {
                        let hid = self.hide_fg_apps(self.hw);
                        if hid > 0 {
                            self.close_switcher(ui, t_now);
                            self.open_switcher(ui, false, t_now);
                            elog!("launcher: recents keeps open, hid new window n={hid} v={v}");
                        } else {
                            self.fgst.retry_fast(t_now);
                        }
                        return;
                    }
                    // 用户在放大动画已发 spawn 后按了主页/返回键：刚冒头的应用窗直接收进后台、留在桌面。
                    if self.collect_next_fg_until.is_some_and(|dl| t_now <= dl) {
                        let hid = self.hide_fg_apps(self.hw);
                        self.collect_next_fg_until = None;
                        if hid > 0 {
                            elog!("launcher: cancelled open hid new window n={hid} v={v}");
                            return;
                        }
                    } else {
                        self.collect_next_fg_until = None;
                    }
                    self.enter_fg(ui, t_now, v, src, r.as_ref().ok());
                    return;
                }
                self.note_fg_geom(ui, r.as_ref().ok());
            }
            Look::Desk => {
                if fg_change(self.fgst.fg, false).is_some() {
                    self.leave_fg(ui, t_now, src);
                }
            }
        }
    }

    /// 查一次系统安全区（`OP_WM_INSETS`）；查败时退回全零安全区。
    fn insets_get(&self) -> gp::WmInsets {
        let mut req = [0u8; 16];
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let m = gp::encode_wm_insets_req(&mut req);
        let (n, nh) = rpc(self.hw, &req[..m], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) {
            appshell::rpc::close_h(*h);
        }
        match gp::parse_wm_insets_rep(&rep[..n]) {
            Some(Ok(ins)) => ins,
            _ => gp::WM_INSETS_ZERO,
        }
    }

    /// 记下前台应用窗的路由几何与铺到边态：铺到边窗按安全区收缩内容带、窗内原点 `(0,0)`，
    /// 并切换透明墨面绘制作用域（只画状态栏左右组与导航带、跳过壁纸）且首拍标齐三块带节点；
    /// 旧避让窗沿用有效矩形与原有整屏带内帧。
    fn note_fg_geom(&mut self, ui: &mut UiMain, snap: Option<&gp::WmSnapshot>) {
        let Some(e) = snap.and_then(foreground_entry) else { return };
        let eff = (e.x, e.y, e.w, e.h);
        if gp::wm_win_edge_to_edge(e) {
            let ins = if !self.fg_e2e || self.fg_insets == gp::WM_INSETS_ZERO {
                self.insets_get()
            } else {
                self.fg_insets
            };
            let (safe, origin) = inputfeed::route_geom(eff, ins);
            self.fg_rect = Some(safe);
            self.fg_origin = origin;
            self.fg_insets = ins;
            if !self.fg_e2e {
                self.fg_e2e = true;
                self.ink_seeded = false;
                let roots = [self.desktop.status.left, self.desktop.status.right, self.desktop.nav_bar];
                let _ = ui.set_paint_scope(&roots);
                for n in roots {
                    self.mark_band(n);
                }
                elog!("launcher: fg e2e ink scope on top={} bot={}", ins.status_top, ins.nav_bottom);
            }
        } else {
            if self.fg_e2e {
                self.fg_e2e = false;
                self.ink_seeded = false;
                ui.clear_paint_scope();
            }
            self.fg_rect = Some(eff);
            self.fg_origin = (eff.0 as u32, eff.1 as u32);
        }
    }

    /// 表变更事件排空（泵的等待集里订阅端 READABLE 即醒后调）：非阻塞收完
    /// 订阅端上的全部帧，见到 WM_EVT_TABLE 即返回 true（调用面查一次表——
    /// 事件不带表内容，真值恒经 TABLE_GET 快照）。随行 handle（协议上不该有）
    /// 照关；通道硬错只打一行、不 fail（表查拍仍在，事件只是快路）。
    fn drain_table_events(&mut self) -> bool {
        if self.evt_h == 0 {
            return false;
        }
        let mut buf = [0u8; 32];
        let mut hs = [0 as Handle; 4];
        let mut seen = false;
        for _ in 0..64 {
            let mut nb = buf.len();
            let mut nh = hs.len();
            let st = berry_channel_recv(self.evt_h, buf.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);
            if st != 0 {
                if st != BERRY_ERR_AGAIN && self.evt_err_n < EVT_ERR_LOG_MAX {
                    self.evt_err_n += 1;
                    elog!("launcher: table evt recv err={st}");
                }
                break;
            }
            for h in &hs[..nh] {
                appshell::rpc::close_h(*h);
            }
            match gp::parse_wm_evt(&buf[..nb]) {
                Some(gp::WmEvt::Table(_)) => seen = true,
                Some(gp::WmEvt::Style(style)) => self.style_evt = Some(style),
                _ => {}
            }
        }
        seen
    }

    /// 语言地区通知冲刷（2026-12-03 桌面三件）：设置应用存过盘（以及它启动时对一次账）就经
    /// 输入通道报来语言、地区、时间制与时区覆盖，记在 `locale_notify`，这里套到 `locale` 上、
    /// 清 `last_clock`——同一拍的时钟续摆（就在本函数之后）按新状态换字，连同读屏标签里的
    /// 时区。语言换了就顺手把桌面各格的应用名换成新语言。前台应用正在收输入时的让路归续摆
    /// 那一段（`band_may_draw`）。帧不合形（地区代码或时区序号对不上）丢掉不打日志。
    ///
    /// 为什么不让启动器去读文件：fs 服务那条通道全系统共用、同一时刻只许一个读者，否则应答
    /// 被偷（svcmgr 的「唯一活跃客户」纪律；`tools/gui_guard.py` 拦运行环里的 fs 入口）。启动器
    /// 只在 init 那一窗用 fs，应用相位的 fs 动作归前台应用和 svcmgr。第一版「关掉设置读一次」
    /// 在云桌面数据盘的拷贝上实抓：正撞 svcmgr 死亡面的 CBOX.LOG 读改写，启动器的 STAT 应答
    /// 被它先读走，主循环按 STAT 的帽卡满 90 秒——画面活着、点什么都没反应。
    fn apply_locale_notify(&mut self, ui: &mut UiMain, t_now: u64) {
        if let Some(style) = self.recents_notify.take() {
            if self.locale.apply_recents(style) == Some(true) {
                if let Some(sw) = self.switcher.as_mut() {
                    let lay = appshell::recents::CardLayout::from_byte(self.locale.recents)
                        .unwrap_or(appshell::recents::CardLayout::Stacked);
                    crate::switcher::set_layout(ui, sw, icons::registry(), lay, t_now);
                }
            }
        }
        let Some(raw) = self.locale_notify.take() else { return };
        let lang_before = self.locale.lang;
        match self.locale.apply_locale(&raw) {
            Some(changed) if !changed => return,
            Some(_) => {}
            None => return,
        }
        self.last_clock = None;
        if self.locale.lang != lang_before {
            desktop::relabel_apps(ui, &mut self.desktop, icons::registry(), self.locale.lang);
            let _ = ui.drain_damage();
            let _ = t_now;
        }
        let _ = ui.wake(appshell::rpc::now());
    }

    /// 离前台收口（表变了——应用退场/被回收/导航键收窗）：清态 + 丢弃残
    /// damage + 空集 wake 置 FULL——v1 无合成器、共享 fb，应用残留像素靠整
    /// 帧覆盖（正统重画路）。观察窗与快查窗一并关闭（回桌面稳态零 RPC）。
    fn leave_fg(&mut self, ui: &mut UiMain, t_now: u64, src: &str) {
        self.fgst.leave();
        // 开应用放大动画的叠层若还在（应用没经表查拍就进了前台又退了的旁路），整帧重画前摘掉。
        if let Some(op) = self.opening.take() {
            crate::openanim::finish(ui, op);
        }
        if self.fg_e2e {
            self.fg_e2e = false;
            self.ink_seeded = false;
            ui.clear_paint_scope();
        }
        self.band_dirty = [None; BAND_DIRTY_MAX];
        let _ = ui.drain_damage();
        ui.wake(t_now);
        // 输入代答（简报 S5）：回桌面之后事件不再投给任何 feeder——内容带矩形作废、手势粘滞解除、
        // 各 feeder 攒着的两路缓冲清掉（都是给刚刚那个应用的，它再回来时送过去就是幻影输入）；
        // feeder 留在表里等同一个应用再次登记。
        self.fg_rect = None;
        self.fg_origin = (0, 0);
        self.router.drop_gesture();
        self.router.clear_buffers();
        // 带内帧让路的记账一并清：下一个前台态从没投过事件起算。
        self.feed_last_ns = None;
        self.band_retry_ns = None;
        elog!("launcher: fg leave src={src}");
        // 关闭动效（2026-12-05）：主页键或根页返回键收起的应用——离前台这一拍起收起动画。卡面是它的最后一帧，
        // 此刻还摆在应用窗位：上面那次整帧重画的第一帧看不出换过画面，之后才收向桌面上的图标。
        // 进多任务的离前台不起收起（那是前卡收进卡位的另一条动画）；其余来源才收向图标。
        match self.pending_close.take() {
            Some((cap, at)) if self.allow_zoom() && src != "recents" && t_now.saturating_sub(at) <= CLOSE_ARM_CAP_NS => {
                self.start_close(ui, cap, t_now);
            }
            Some((cap, _)) => crate::openanim::drop_capture(cap),
            None => {}
        }
    }

    fn allow_zoom(&self) -> bool {
        // G1 software rendering never meets the E3 launch/return threshold.
        app_zoom_allowed(self.smoke, self.desktop.sys.settings.anim,
            berry_gfx::caps::Device::new().supports_app_zoom())
    }

    fn discard_pending_close(&mut self) {
        if let Some((cap, _)) = self.pending_close.take() {
            crate::openanim::drop_capture(cap);
        }
    }

    /// Reject before taking a snapshot, not after allocating it.
    fn arm_close(&mut self, wm_h: Handle, t_now: u64) {
        self.discard_pending_close();
        self.pending_close = if self.allow_zoom() && self.fgst.fg {
            crate::openanim::capture_fg(wm_h).map(|cap| (cap, t_now))
        } else {
            None
        };
    }

    /// 桌面态的一击落到点击面：前台真值门（契约 C3，每击查表、双向自愈）——表里有可见应用窗 = 整击吞掉
    /// （不 spawn、不翻 sys 页、不收盖），真值假→真一击即纠、真→假一击即纠并回落桌面点击面；再过双击幂等窗
    /// （同格命中且在上次 spawn ok 回执窗内 → 吞第二击，见 `spawn_dedup` 字段注），最后是系统页或桌面图标。
    /// 切换器开着、放大动画在途这两处前置判在调用处。
    fn dispatch_desktop_click(&mut self, ui: &mut UiMain, node: NodeId, t_now: u64) {
        if self.fg_gate_tap(ui, t_now) {
            return;
        }
        #[cfg(feature = "tablet-shell")]
        if self.desktop.tabs.cur == 0 {
            match self.desktop.panel.click(ui, node) {
                Ok(Some(id)) => { self.queue_spawn(ui, id, t_now); return; }
                Ok(None) => (),
                Err(e) => fail(&format!("tablet panel err={e:?}")),
            }
        }
        let dedup_hit = spawn_dedup_hit(
            self.spawn_dedup
                .as_ref()
                .map(|(a, t)| (&a.id[..a.id_len as usize], *t)),
            click_cell_app_id(node, &self.desktop),
            t_now,
        );
        if !dedup_hit && !self.on_sys_click(ui, node, t_now) {
            self.on_click(ui, node, t_now);
        }
    }

    /// 起收起动画：先定落点——应用在桌面当前页上的图标位（坞里的也算）；不在当前页的（别的页、只在应用列表里）
    /// 收向屏幕中央一点。不翻页找图标：翻页自己有滑动动画，与收起同时走时落点对不上。
    fn start_close(&mut self, ui: &mut UiMain, cap: crate::openanim::Captured, t_now: u64) {
        let id = &cap.app.id[..cap.app.id_len as usize];
        let target = if self.desktop.tabs.cur == 0 {
            let cur = usize::from(self.desktop.pager.page());
            let slot = self.desktop.slots[cur].iter().chain(self.desktop.dock.iter()).find(|s| slot_is_app(s, id));
            slot.and_then(|s| ui.bounds(s.icon.unwrap_or(s.cell)).ok())
                .map(|r| (r.x, r.y, r.w.max(0) as u32, r.h.max(0) as u32))
        } else {
            None
        };
        let to = target.unwrap_or_else(|| {
            let (vw, vh) = ui.viewport();
            let nav_h = crate::desktop::nav_bar_h(vw, vh);
            (vw as i32 / 2, (vh.saturating_sub(nav_h) / 2) as i32, 0, 0)
        });
        if let Some(old) = self.opening.take() {
            crate::openanim::finish(ui, old);
        }
        self.opening = crate::openanim::start_close(ui, cap, to, t_now);
        let (vw, vh) = ui.viewport();
        self.close_band_h = vh.saturating_sub(crate::desktop::nav_bar_h(vw, vh));
        self.close_tap = None;
        self.close_tap_due = None;
    }

    /// 前台态下启动器自己的带内帧（呼吸灯、时钟）现在能不能出（`inputfeed::band_may_draw`：
    /// 前台应用正在收输入——最近 [`inputfeed::BAND_QUIET_NS`] 内投过事件、或前台 feeder 还攒着
    /// 事件——就让路；只计前台那一个 feeder，死应用留在表里的旧事件不算）。桌面态恒能出。
    fn band_may_draw(&self, t_now: u64) -> bool {
        inputfeed::band_may_draw(t_now, self.feed_last_ns, self.router.fg_backlog())
    }

    /// 带内帧让路之后要不要定时再看（只因没静满才定时候；攒着事件就不定，`inputfeed::band_retry_at`）。
    fn band_retry(&self, t_now: u64) -> Option<u64> {
        inputfeed::band_retry_at(t_now, self.feed_last_ns, self.router.fg_backlog())
    }

    /// 时钟让路：记下再看时刻（泵的等待帽取 `band_retry_ns`；None = 不定时候）。
    fn defer_band(&mut self, t_now: u64) {
        self.band_retry_ns = self.band_retry(t_now);
    }

    /// 带内改文记账：无论前台与否都记（真值在同一拍内由假翻真时，此前
    /// 排进 damage 的整视口会被 flush_band 丢掉，靠本表把改文节点还回）；
    /// 每拍 on_tick 清空。同节点去重，帽满丢弃后到者。
    fn mark_band(&mut self, node: NodeId) {
        band_add(&mut self.band_dirty, node);
    }

    /// 统一进前台收口（`poll_fg` 与 `fg_gate_tap` 共用）：摘掉切换器与开应用放大动画，
    /// 置前台态并同步路由几何；若从切换器切进非铺到边应用，补标满宽顶/底带重画以清掉压暗底图。
    fn enter_fg(
        &mut self,
        ui: &mut UiMain,
        t_now: u64,
        v: u32,
        src: &str,
        snap: Option<&gp::WmSnapshot>,
    ) {
        let closed_sw = self.switcher.is_some();
        if closed_sw {
            self.close_switcher(ui, t_now);
        }
        if let Some((cap, _)) = self.pending_close.take() {
            crate::openanim::drop_capture(cap);
        }
        let closed_op = self.opening.is_some();
        if let Some(op) = self.opening.take() {
            crate::openanim::finish(ui, op);
        }
        self.collect_next_fg_until = None;
        self.fgst.enter(t_now);
        elog!("launcher: fg enter v={v} src={src}");
        self.note_fg_geom(ui, snap);
        if (closed_sw || closed_op) && !self.fg_e2e {
            self.band_full_repaint = true;
        }
    }

    /// 非前台态且不在发完 spawn 后的占位等帧窗内才 wake：前台态的起振归 on_tick 的 flush_band；
    /// 放大动画发完 spawn 等应用首帧期间也不发 `0xFFFF` 整屏帧，避免覆盖刚上屏的静态应用首帧。
    fn wake_unless_fg(&self, ui: &mut UiMain, t_now: u64) {
        if !self.fgst.fg && !self.opening.as_ref().is_some_and(|op| op.spawned) {
            ui.wake(t_now);
        }
    }

    /// 前台态帧收口（on_tick 末位、render 前最后一位）：A 面 set_text/
    /// set_props 经 mark_ancestors_dirty 把 layout_dirty 推到根，render_frame
    /// 内 relayout 的 place 会把根的整视口新旧界加进 damage（layout.rs
    /// place——等价整屏重绘，盖掉应用内容）。此处先 `ui.layout()` 就地消费
    /// dirty 位（render 内 relayout 即全缓存命中早退，不再加根界），再 drain
    /// 丢弃一切累积 damage（整视口、按压反馈格、空集唤醒的 FULL），只
    /// invalidate 带内改文节点（invalidate 失败不计——Err 时节点矩形不在，
    /// damage 仍空，wake 会置 FULL，故只按成功笔数 wake）；damage 非空 wake
    /// 不置 FULL（lib.rs wake 契约）。无带内改动不起振——damage 空集
    /// render_frame 跳过帧零 SUBMIT。
    fn flush_band(&mut self, ui: &mut UiMain, t_now: u64) {
        let _ = ui.layout();
        let _ = ui.drain_damage();
        let touched = core::mem::take(&mut self.band_dirty);
        let mut any = false;
        for node in touched.iter().flatten() {
            if ui.invalidate(*node).is_ok() {
                any = true;
            }
        }
        // 铺到边首张全带墨面在真正呈现（`on_presented` 置 `ink_seeded = true`）前，每拍都把
        // 状态栏左右组与导航带三块一起标进 damage：即使中间撞节流或退让跳过了一拍，也不会被
        // 下拍开头的 `drain_damage` 吃成只剩左组呼吸灯的半张墨面。
        if self.fg_e2e && !self.ink_seeded {
            for node in [self.desktop.status.left, self.desktop.status.right, self.desktop.nav_bar] {
                if !touched.contains(&Some(node)) && ui.invalidate(node).is_ok() {
                    any = true;
                }
            }
        }
        if core::mem::take(&mut self.band_full_repaint) {
            let (vw, vh) = ui.viewport();
            let vw_i = vw as i32;
            let top_h = self.desktop.status_h as i32;
            let nav_h = self.desktop.nav_h as i32;
            if top_h > 0 {
                ui.invalidate_rect(berry_ui::damage::RectI::new(0, 0, vw_i, top_h));
                any = true;
            }
            if nav_h > 0 {
                ui.invalidate_rect(berry_ui::damage::RectI::new(0, (vh as i32).saturating_sub(nav_h), vw_i, nav_h));
                any = true;
            }
        }
        if any {
            if self.band_log_n < FG_BAND_LOG_MAX {
                self.band_log_n += 1;
                let d = ui.damage();
                let env = appshell::pump::damage_envelope(d);
                elog!(
                    "launcher: fg band frame k={} full={} env=({},{},{},{})",
                    d.count,
                    d.full,
                    env.x,
                    env.y,
                    env.w,
                    env.h
                );
            }
            ui.wake(t_now);
        }
    }

    /// 前台真值门（点击面，每次非导航点击都调）：查表——有可见应用窗 =
    /// 真值置真并返回 true（吞掉这一击：桌面命中面此刻不可达）；无应用
    /// 窗 = 真值若为真即离前台（[`Self::leave_fg`]，整帧回桌面）并返回
    /// false（回落桌面点击面）。查败 = 不改态、返回当前真值（表坏时宁可
    /// 多吞一击也不盖住可能还在的应用画面；表恢复后下一击自愈）。不销窗。
    fn fg_gate_tap(&mut self, ui: &mut UiMain, t_now: u64) -> bool {
        let r = self.table_get();
        match look(r.as_ref().map_err(|&st| st)) {
            // 查败：不改态、返回当前真值，100ms 后重查。
            Look::Bad(_) => {
                self.fgst.retry_fast(t_now);
                self.fgst.fg
            }
            Look::Fg => {
                // 只置位（状态机同时定拍——首次激活的等待帽非零）；本拍点击排进
                // 的 damage 由 on_tick 的 flush_band 统一收口。
                if fg_change(self.fgst.fg, true).is_some() {
                    let v = r.as_ref().ok().map(|s| s.version).unwrap_or(0);
                    self.enter_fg(ui, t_now, v, "tap", r.as_ref().ok());
                } else {
                    self.note_fg_geom(ui, r.as_ref().ok());
                }
                true
            }
            Look::Desk => {
                if self.fgst.fg {
                    self.leave_fg(ui, t_now, "tap");
                }
                false
            }
        }
    }

    /// 点击路入队（桌面格/dock/应用列表行共用）：置 `pending_spawn` +
    /// 点亮加载灯 + wake——本拍 render 出帧后下一拍 on_head 真发（见
    /// `pending_spawn` 字段注）。前台态下（多任务键重拉形）加载灯的亮帧
    /// 只还回左组整组（mark_band(status.left) + flush_band——不标灯自己，见
    /// LAMP_OFF），不以整帧盖住应用。
    fn queue_spawn(&mut self, ui: &mut UiMain, id: &[u8], t_now: u64) {
        let mut buf = [0u8; 24];
        let n = id.len().min(24);
        buf[..n].copy_from_slice(&id[..n]);
        self.queue_spawn_app(ui, RecentsApp { id: buf, id_len: n as u8 }, false, t_now);
    }

    /// 入队本体（多任务键重拉形直携 RecentsApp 走此口）。
    pub(crate) fn queue_spawn_app(
        &mut self,
        ui: &mut UiMain,
        app: RecentsApp,
        from_recents: bool,
        t_now: u64,
    ) {
        self.pending_spawn = Some(PendingSpawn { app, from_recents });
        set_busy_face(ui, self.desktop.busy, true);
        self.mark_band(self.desktop.status.left);
        self.wake_unless_fg(ui, t_now);
    }

    /// 待发 spawn 冲刷（on_head 首位——灯已随上拍帧呈现）：真发 APP_SPAWN（阻塞 RPC 期间屏上灯
    /// 常亮），ack 归来即熄灯 + 记账 + 运行呼吸灯点火；多任务键重拉形失败打 `recents respawn
    /// failed` 诊断。回执到手即查一次表：真拉起形开观察窗（窗内 2Hz 查表等应用建窗）；已活形
    ///（err=3）不重拉——svcmgr 已保证该应用在前台，这里查表把真值跟上（窗还没进表时查成桌面态，
    /// 是无害的空操作）。熄灯帧因此按最新真值出：应用已建窗 = 带内帧，否则整帧（桌面本就在屏）。
    /// 回执随行的输入服务端句柄（ok=1 与 err=3 都带）登记
    /// 进路由表（[`Self::feed_register`]）；双击幂等窗两条路都武装（多任务键连按的短第二下被吞）。
    fn flush_pending_spawn(&mut self, ui: &mut UiMain, t_now: u64) {
        let Some(p) = self.pending_spawn.take() else { return };
        let id_len = p.app.id_len as usize;
        let (out, feed_h) = spawn_by_id_inner(&p.app.id[..id_len], self.smoke, &mut self.spawn_ok);
        if out == SpawnOut::Failed && self.switcher.is_some() {
            self.close_switcher(ui, t_now);
        }
        // 开应用放大动画：spawn 失败 = 应用起不来，占位卡撤下、整帧回桌面。
        if out == SpawnOut::Failed {
            if let Some(op) = self.opening.take() {
                crate::openanim::finish(ui, op);
            }
        }
        // 观察窗：真拉起/已活两形都开（已活形表里通常已有窗，查一次即定）；拍点由
        // 状态机写成现在（非 0——deadline 0 是内核 poll 语义）。
        if out != SpawnOut::Failed {
            self.fgst.arm_watch(t_now);
            self.poll_fg(ui, t_now, if out == SpawnOut::Alive { "alive" } else { "spawn" });
        }
        // 加载窗关闭（spawn_by_id_inner 已返回）。
        set_busy_face(ui, self.desktop.busy, false);
        self.mark_band(self.desktop.status.left);
        if out != SpawnOut::Failed {
            // 运行呼吸灯点火（近似语义见 breath_on 字段注；首拍在一拍后）。
            self.breath_on = true;
            self.breath_next_ns = t_now.saturating_add(BREATH_BEAT_NS);
            // 双击幂等窗两条路都起算（rpc 阻塞同步归——now() 即 ok 回执时刻）：图标路按同格判、
            // 多任务键路按记忆应用的 id 判（[`spawn_dedup_hit`]）。
            self.spawn_dedup = Some((p.app, appshell::rpc::now()));
            if feed_h != 0 {
                // ok=1 = 新实例、新通道（槽里的旧 poll 与缓冲作废）；err=3 = 同一活实例的 dup（留着）。
                let how = if out == SpawnOut::Alive {
                    inputfeed::Reregister::SameInstance
                } else {
                    inputfeed::Reregister::NewInstance
                };
                self.feed_register(&p.app.id[..id_len], feed_h, how);
            }
        } else if p.from_recents {
            elog!("launcher: recents respawn failed");
        }
        self.wake_unless_fg(ui, t_now);
    }

    /// 导航键一击的动作面（Click 与 LongPress 两条臂共用）：返回键与主页键先撤双击幂等窗（离场意图
    /// 声明——其后再点图标 = 蓄意重开，窗不得吞），再走导航动作；返回 false = 不是导航键，调用方落
    /// 桌面点击面。
    fn nav_key_fire(&mut self, ui: &mut UiMain, node: NodeId, t_now: u64) -> bool {
        if nav_click_clears_dedup(node, &self.desktop.nav) {
            self.spawn_dedup = None;
        }
        self.on_nav_click(ui, node, t_now)
    }

    /// 往 feeder 压一帧（键盘进键盘队列排队、指针进指针环，见 `inputfeed::Feeder::push`），记下
    /// 投递时刻（前台态带内帧让路的判据）。指针环满丢了最旧的一条时打一行有帽的诊断（应用收
    /// 得不快——快速连点的指针风暴；键盘队列永不摘最老，队列全是键且已满才丢刚到的这一枚、
    /// 另打一行有帽的诊断）。
    fn feed_push(&mut self, i: usize, ev: gp::PointerEvent) {
        let out = match self.router.feeders[i].as_mut() {
            Some(f) => f.push(ev),
            None => return,
        };
        self.feed_last_ns = Some(appshell::rpc::now());
        match out {
            inputfeed::Pushed::Ok => {}
            inputfeed::Pushed::PointerEvicted => {
                if self.feed_drop_log_n < FEED_DROP_LOG_MAX {
                    self.feed_drop_log_n += 1;
                    elog!("launcher: feed {i} buffer full, oldest dropped");
                }
            }
            inputfeed::Pushed::KeyDropped => {
                if self.feed_drop_log_n < FEED_DROP_LOG_MAX {
                    self.feed_drop_log_n += 1;
                    elog!("launcher: feed {i} key queue full, newest key dropped");
                }
            }
        }
    }

    /// 登记输入 feeder（APP_SPAWN 回执随行的输入服务端 dup）：同 id 已在表 = 换新柄关旧柄（`how` 定旧
    /// 实例留下的在途 poll 与缓冲的去留）；表满 = 最早登记者让位（关它的柄，打一行有帽的诊断）；被换下
    /// 的应用再被拉起时会再交一份句柄，照常恢复。
    ///
    /// 表满为什么摘最老、不关新来的（任务书原文写的是「表满关掉新来的句柄、应用当静态页」，主会话
    /// 2026-11-28 裁决保留现行为）：表帽 [`FEEDERS_MAX`] 与 svcmgr 的活应用帽 `APP_SPAWN_LIVE_MAX` 同值，
    /// 而 feeder 不随应用退出摘除——应用退出不在本端报通道硬错（实抓：八应用轮换 24 轮，喂满让位 20 次、
    /// `feed N removed` 零行），表里留着的是死应用的死端。轮换开着超过表帽（六个）个应用时表必满：关掉新来的
    /// 句柄等于让每一个新开的应用都拿不到输入（用户点开第七个应用起就全点不动），摘最老的才让新开的
    /// 应用拿得到输入。
    ///
    /// 被摘的是不是一定已经关掉的应用：轮换形（开、返回、再开）下是——被摘的是早已退出的死应用的
    /// 死端，关它只是回收句柄。满活形（表帽内的应用同时活着、再开一个）下不保证：svcmgr 在回执之前
    /// 已按它自己的选老序（`last_touch_ns` 最小者，且前台应用不踢，`app_pick_evict`）回收了一个活应用，
    /// 本表按登记序摘（登记序在每次 ok=1 与 err=3 回执时刷新，与 svcmgr 的触碰序同源），两者在
    /// 启动器驱动的流程里通常是同一个应用；万一不同，被摘 feeder 的应用若还活着，它的 INPUT_POLL
    /// 排在本端无人收的队列里，满 8 条后它的发送撞忙、按它的输入面失效路降级成静态页，直到用户再点
    /// 一次它的图标（err=3 回执再交一份句柄）才恢复。这是 v1 的已知简化。
    fn feed_register(&mut self, id: &[u8], h: Handle, how: inputfeed::Reregister) {
        let old = match self.router.register(id, h, how) {
            inputfeed::Register::New => 0,
            inputfeed::Register::Replaced(o) => o,
            inputfeed::Register::Evicted(o) => {
                if self.feed_evict_log_n < FEED_EVICT_LOG_MAX {
                    self.feed_evict_log_n += 1;
                    elog!("launcher: feeders full, oldest evicted");
                }
                o
            }
        };
        if old != 0 {
            let _ = berry_handle_close(old);
        }
    }

    /// 输入代答服务（每轮回环顶，全部非阻塞）：①收各 feeder 通道上到达的 INPUT_POLL——缓冲有货
    /// 立刻答（刚到的 poll 记成在途、按它的 max_events 取缓冲发出）、否则驻留；已有在途 poll 又来
    /// 一个 = 旧的静默作废、新的驻留，不发任何应答（一问一答配平，见 [`inputfeed::poll_act`]）；
    /// ②到期的驻留 poll 答 `ST_EAGAIN`；③缓冲里有货的驻留 poll 答一批。通道硬错（内核报错）= 摘
    /// 掉 feeder、关句柄。
    fn feed_service(&mut self, t_now: u64) {
        let mut buf = [0u8; 16];
        let mut hs = [0 as Handle; 2];
        let mut dead: [bool; FEEDERS_MAX] = [false; FEEDERS_MAX];
        for i in 0..FEEDERS_MAX {
            let Some(h) = self.router.feeders[i].as_ref().map(|f| f.h) else { continue };
            for _ in 0..16 {
                let mut nb = buf.len();
                let mut nh = hs.len();
                let st = berry_channel_recv(h, buf.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh);
                // 先判错再关随行句柄：内核在 EAGAIN 与出错路径上不写出参，nh 停在入参值。
                if st == BERRY_ERR_AGAIN {
                    break;
                }
                if st != 0 {
                    dead[i] = true;
                    break;
                }
                for x in &hs[..nh.min(hs.len())] {
                    let _ = berry_handle_close(*x);
                }
                // 应用通知宿主（与 INPUT_POLL 同通道、按首字节分家）：设置应用报语言地区与卡片
                // 排布。只认设置应用那一条 feeder 上的——别的应用报来的一律丢。
                if let Some(note) = gp::parse_host_notify(&buf[..nb]) {
                    if self.router.feeders[i].as_ref().is_some_and(|f| f.matches(b"SETTINGS")) {
                        match note {
                            gp::HostNotify::Locale(v) => self.locale_notify = Some(v),
                            gp::HostNotify::Recents(style) => self.recents_notify = Some(style),
                            gp::HostNotify::Tz(_) => {}
                        }
                    }
                    continue;
                }
                let Some(max_events) = gp::parse_input_poll_req(&buf[..nb]) else { continue };
                // 状态迁移在纯状态面（inputfeed::Router::take_poll）：缓冲有货 = 刚到的 poll 记成在途、
                // 这里随即按它的 max_events 取缓冲发出；否则驻留（顶替时旧的静默作废、不补答）。
                if self.router.take_poll(i, max_events, t_now) == Some(inputfeed::PollTake::Reply) {
                    self.feed_flush(i);
                }
            }
            if dead[i] {
                continue;
            }
            let Some(f) = self.router.feeders[i].as_ref() else { continue };
            match f.poll {
                Some(p) if inputfeed::park_expired(p, t_now) => {
                    if let Some(f) = self.router.feeders[i].as_mut() {
                        f.poll = None;
                    }
                    self.feed_send_status(i, gp::ST_EAGAIN);
                }
                Some(_) if f.buffered() > 0 => self.feed_flush(i),
                _ => {}
            }
        }
        for i in 0..FEEDERS_MAX {
            if dead[i] {
                if let Some(h) = self.router.remove(i) {
                    let _ = berry_handle_close(h);
                }
                elog!("launcher: feed {i} removed (channel error)");
            }
        }
    }

    /// 答一批事件：在席的 poll 取缓冲最老的至多 `max_events` 个（≤ INPUT_EVENTS_MAX）发出；发出
    /// 成功才弹出已答的事件并清 poll。发不出：通道满 = poll 与缓冲都留着，下一轮回环顶再试（应用
    /// 那头在等这一答，作废它只会让输入死到 60 秒 stale-reset），打一行有帽的诊断（这条路原先零诊断：
    /// 「应用里快速连点丢一下」定因时它是一个排除不掉的嫌疑点）；硬错 = 摘 feeder。
    fn feed_flush(&mut self, i: usize) {
        let mut batch = [inputfeed::zero_event(); gp::INPUT_EVENTS_MAX];
        let mut rep = [0u8; gp::INPUT_REP_MAX];
        let (h, k) = match self.router.feeders[i].as_ref() {
            Some(f) => match f.poll {
                Some(p) => (f.h, f.peek(&mut batch, p.max_events as usize)),
                None => return,
            },
            None => return,
        };
        if k == 0 {
            return;
        }
        let Some(len) = gp::encode_input_events_rep(&mut rep, &batch[..k]) else { return };
        let st = berry_channel_send(h, rep.as_ptr(), len, core::ptr::null(), 0);
        if st == 0 {
            if let Some(f) = self.router.feeders[i].as_mut() {
                f.poll = None;
                f.pop_n(k);
            }
            return;
        }
        if st == BERRY_ERR_BUSY {
            self.feed_busy_diag(i, "flush");
            return;
        }
        if let Some(h) = self.router.remove(i) {
            let _ = berry_handle_close(h);
        }
        elog!("launcher: feed {i} removed (send err {st})");
    }

    /// 发一字节状态应答（驻留到期的 `ST_EAGAIN`）：调用方已把在途 poll 清掉；硬错摘 feeder；通道满
    /// 同样打一行有帽的诊断（这一枚应答就此丢失，应用要到 60 秒 stale-reset 才重挂——一问一答下应用
    /// 那端的队列至多排一条应答，这条路按协议走不到，诊断只为把它排除掉）。
    fn feed_send_status(&mut self, i: usize, status: u8) {
        let mut rep = [0u8; 1];
        let n = gp::encode_status_rep(&mut rep, status);
        let Some(h) = self.router.feeders[i].as_ref().map(|f| f.h) else { return };
        let st = berry_channel_send(h, rep.as_ptr(), n, core::ptr::null(), 0);
        if st == BERRY_ERR_BUSY {
            self.feed_busy_diag(i, "status");
            return;
        }
        if st != 0 {
            if let Some(h) = self.router.remove(i) {
                let _ = berry_handle_close(h);
            }
            elog!("launcher: feed {i} removed (send err {st})");
        }
    }

    /// 代答应答撞忙的诊断行（帽 [`FEED_BUSY_LOG_MAX`]；`which` = flush 发批 / status 到期状态应答）。
    fn feed_busy_diag(&mut self, i: usize, which: &str) {
        if self.feed_busy_log_n < FEED_BUSY_LOG_MAX {
            self.feed_busy_log_n += 1;
            elog!("launcher: feed {i} send busy ({which}), retry next loop");
        }
    }
}

/// 节点是不是导航五键之一（返回、多任务、主页、旋转、关机）——长按即动作面只对这五枚开放。
fn is_nav_key(node: NodeId, nav: &NavNodes) -> bool {
    node == nav.back || node == nav.recents || node == nav.home || node == nav.rotate || node == nav.power
}

/// 引擎消息种类（导航动作面的入参）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum NavMsg {
    Click,
    LongPress,
    Other,
}

/// 引擎消息走不走导航动作面（纯判定）：Click 恒走（是否导航键由 `on_nav_click` 判）；LongPress 只对
/// 导航五键走（长按即点击——引擎对按住超过 450 毫秒的抬起只产 Release 不产 Click，导航键原先只挂
/// Click，按得慢就静默无操作）；其余消息不走。
fn nav_msg_acts(m: NavMsg, node: NodeId, nav: &NavNodes) -> bool {
    match m {
        NavMsg::Click => true,
        NavMsg::LongPress => is_nav_key(node, nav),
        NavMsg::Other => false,
    }
}

/// 导航键一击撤双击幂等窗（返回键与主页键 = 离场意图声明；撤窗与 DESTROY 成败无关）。
fn nav_click_clears_dedup(node: NodeId, nav: &NavNodes) -> bool {
    node == nav.back || node == nav.home
}

/// 加载指示灯翻字（单空格 = 熄；单字 "*" = 亮，见 [`LAMP_OFF`]）。Err 非
/// 关键面 eprintln 容忍（set_power_face 同律——指示灯不拖累 spawn 链）。
fn set_busy_face(ui: &mut UiMain, node: NodeId, on: bool) {
    if let Err(e) = ui.set_text(node, if on { BUSY_ON } else { LAMP_OFF }) {
        elog!("launcher: busy face set err={e:?}");
    }
}

/// 运行呼吸灯翻字（同上——1Hz 相位翻转面）。
fn set_breath_face(ui: &mut UiMain, node: NodeId, lit: bool) {
    if let Err(e) = ui.set_text(node, if lit { BREATH_ON } else { LAMP_OFF }) {
        elog!("launcher: breath face set err={e:?}");
    }
}

/// 合成 swipe 注入（裁决七：push_pointer 逻辑真线——视口广义坐标）。
///
/// 序列（4 事件形）：DOWN(x0) → MOVE(x0−step) → MOVE(xe) → UP(xe)，
/// 1ms 间隔（dt 单位终验定谳：曾裸加 ns——注释宣称的 ms 语义从未成立，
/// 窗 span=1ns 恒拒直通、行为侥幸同构；现如实 ×1e6）。resample 拒面 =
/// MOVE 滑窗（DOWN 清窗）span 严格 < `RESAMPLE_MIN_DELTA_MS`=2ms——4 事件
/// 每窗至多 2 样本 span=1ms 恒 None 直通（原始坐标保真）。
///
/// 判据双同向（ts 基 = 注入 base）：速度环末两样本 dx=xe−(x0−step)=
/// −0.41·vp_w、dt=1ms → vx 钳 −32768 远超 500px/s fling 阈（速度向负 =
/// next_page）；位移 drag_last_x−drag_x0 = −0.41·vp_w（x0 基准 = slop
/// 触发样本 x0−step）> 0.4·vp_w 翻页阈——800 宽下 328 > 320 余 8px。
/// 命中面：(vp_w/2, vp_h/2) 恒落 Grid 容器（非 Root 可命中——格间隙落
/// Grid 本身）。4 事件 < INPUT_BUF_MAX=8——单泵全序消费（速度环在 UP
/// 分派前完备）。
fn inject_swipe(ui: &mut UiMain, base: u64) {
    let (vp_w, vp_h) = ui.viewport();
    let x0 = vp_w / 2;
    let y = vp_h / 2;
    let step = (vp_w / 20).max(9); // slop 严格 >8px——极窄屏兜底
    let xf = (vp_w / 25).max(1); // 终点 x（左翻——下一页方向）
    let m1 = x0.saturating_sub(step); // 首 MOVE（= slop 触发样本 = 位移基准）
    let xe = xf.min(m1); // 终点 ≤ 首 MOVE（左向单调防御）
    let ev = |phase: u8, x: u32, dt: u64| PtrEvent {
        phase,
        pointer_id: 1,
        x,
        y,
        ts_ns: base + dt * 1_000_000, // dt = 毫秒（终验单位定谳——见头注）
        buttons: gp::BUTTON_L,
        pressure_mi: 500,
    };
    let seq: [(u8, u32, u64); 4] = [
        (gp::PHASE_DOWN, x0, 0),
        (gp::PHASE_MOVE, m1, 1),
        (gp::PHASE_MOVE, xe, 2),
        (gp::PHASE_UP, xe, 3),
    ];
    for (phase, x, dt) in seq {
        if let Err(e) = ui.push_pointer(ev(phase, x, dt)) {
            fail(&format!("selftest inject err={e:?}"));
        }
    }
    // 注入即 wake（首验定谳：snap 落定帧引擎已回 Idle——next_wakeup=None
    // 着 10s 帽睡，队列事件干等醒；swipe2 醒时已超 SETTLE_CAP →
    // settle timeout(page 却已到 2)。wake = Idle→Run 起振 + damage 空集
    // 置 FULL 保产出——与 boot 首轮起振同一正统路径；snap 收敛后引擎
    // 自然回 Idle，稳态不燃 CPU 不变）。
    ui.wake(base);
}

/// 关机键视觉态切换（刀 D：armed ↔ 常态——set_props 换 Icon id，同
/// w/h 纯 PAINT 面；Err 非关键面 eprintln 容忍，关机链不受视觉件拖累）。
fn set_power_face(ui: &mut UiMain, nav: &NavNodes, armed: bool) {
    let id = if armed { icons::NAV_POWER_ARMED } else { icons::NAV_POWER };
    let props = Props::Icon(IconProps {
        id,
        fg: crate::desktop::ICON_FG,
        w: Some(nav.key_px),
        h: Some(nav.key_px),
    });
    if let Err(e) = ui.set_props(nav.power, props) {
        elog!("launcher: power face set err={e:?}");
    }
}

/// 导航五键命中 + 动作（刀 D，审计 02 号 §6.1 M2——走现役 `Msg::Click`
/// 通道零新输入面；`LoopHost` 方法形——指示灯刀起直取宿主态）。返回
/// true = 已消费（不落槽 spawn）；false = 非导航键（调用方续走 app 槽
/// 命中）。五键是前台态的逃生面：恒最先判、前台态下恒可达。
///
/// - **返回**（契约 C5）：有应用窗 = 走 wmd 的返回键协议（[`back_plan`]）：焦点在应用窗直接发 OP_WM_BACK；焦点在自窗则先 FOCUS 应用窗再发（BACK 落到自窗会被 wmd 500ms 兜底销掉桌面窗）。wmd 把 WM_EVT_BACK 投给焦点窗属主，属主不消费（无 BACK_ACK）则 500ms 兜底 DESTROY——窗表变了，本侧表查拍（表变更事件或导航键后 100ms 快查）见应用窗没了即离前台整帧回桌面。本侧不再直接 DESTROY 别人的窗。无应用窗 = 桌面语义：非桌面 tab 回桌面 tab；否则桌面翻上一页；真值滞后（本侧仍在前台态而表里已无应用窗）借本击离前台整帧重画。
/// - **多任务**：开 iOS 式卡片切换器（开着就关回桌面；从应用进 = 先收起前台应用）；一张卡片都没有就
///   什么都不做。**不直接拉起应用**——2026-12-04 起旧语义「重开最近的应用」连同「卡片数为零时的兜底」
///   一并撤掉（见 `on_nav_click` 多任务键支路注）。
/// - **主页**（契约 S2）：关全部应用——对快照里每枚可见应用窗发 OP_WM_DESTROY（[`home_destroy_ids`]），应用随窗退出；批后即查表，表里没了应用窗 = 离前台整帧重画（应用残留像素靠本帧覆盖），再回 tab+page0。不做「隐藏到后台、再点恢复」。前台态下 tab 位整击吞掉（应用画面在上，不切页）。
/// - **旋转**：打 `ROTATE` 串口标记——宿主 berry 窗口监听并换几何
///   重启（guest 无法自转 ramfb 几何——fw_cfg 是宿主注入面）。
/// - **关机**：二击 3s 窗确认——首击 armed（换警示面 + 窗起算）；窗内
///   再击 = 内核 `power_off`（0x88 PSCI SYSTEM_OFF，**成功不归**——整机
///   退出）；失败（conduit 死 / 固件拒）eprintln 诊断 + 回常态不 fail
///   （桌面常驻义务优先）；窗过期复位（on_head）。前台态下警示面只还回
///   关机键格（mark_band）。
impl LoopHost {
    fn is_nav_or_tab(&self, node: NodeId) -> bool {
        let nav = self.desktop.nav;
        if node == nav.back || node == nav.recents || node == nav.home || node == nav.rotate || node == nav.power {
            return true;
        }
        self.desktop.tabs.tab_nodes.iter().take(3).any(|&tn| node == tn)
    }

    fn on_nav_click(&mut self, ui: &mut UiMain, node: NodeId, t_now: u64) -> bool {
        if !self.is_nav_or_tab(node) {
            return false;
        }
        let nav = self.desktop.nav;
        // 确认是导航键/页签键后才打断在途放大动画：取消本次打开（不再补发 spawn）；
        // 若 spawn 已发出且按的是主页/返回键，短窗内把刚冒头的窗收进后台、留在桌面。
        if let Some(op) = self.opening.take() {
            let already_spawned = op.spawned;
            crate::openanim::finish(ui, op);
            if already_spawned && (node == nav.home || node == nav.back) {
                self.collect_next_fg_until = Some(t_now.saturating_add(3_000_000_000));
            }
        }
        let wm_h = self.hw;
        let snap_page = |ui: &mut UiMain, desktop: &mut Desktop, target: u8| {
            desktop.pager.snap_to(ui, target);
            if let Err(e) = desktop::rehang_view(ui, desktop) {
                fail(&format!("nav rehang view err={e:?}"));
            }
        };
        // 波3-件⑤：系统页 tab 命中（BottomTabs 三页位）——切页优先于
        // 五键导航消费。整树装配（离树/入树/换条/重挂）；Err = 容量违例
        // 非致命收口（桌面常驻义务优先）。前台态下 tab 位在应用画面之下
        // ——整击吞掉不切页。
        let tab_nodes = self.desktop.tabs.tab_nodes;
        for (i, &tn) in tab_nodes.iter().enumerate() {
            if i < 3 && node == tn {
                if !self.fgst.fg {
                    if let Err(e) = desktop::switch_sys_page(ui, &mut self.desktop, i as u8) {
                        elog!("launcher: sys page switch err={e:?}");
                    }
                }
                return true;
            }
        }
        if node == nav.back {
            if self.switcher.is_some() {
                // 退出多任务：回到进之前的那一页——从应用进的（或横拖换过卡的）把当前这张卡展开铺满屏，
                // 与点卡片同一条收口弹簧；从桌面进的、没换过卡，回桌面。
                if !self.resume_switcher_card(t_now) {
                    self.close_switcher(ui, t_now);
                }
                return true;
            }
            // 刚用返回键取消了在途的放大动画（spawn 已发、窗可能刚冒头）：这一击只把刚冒头的窗收进
            // 后台，不走 BACK 协议——BACK 落到刚建好的窗会让 wmd 兜底把它销掉（应用退出）。
            if self.collect_next_fg_until.is_some() {
                self.collect_next_fg_until = None;
                let hid = self.hide_fg_apps(wm_h);
                if hid > 0 {
                    elog!("launcher: cancelled open hid new window n={hid} (back)");
                    self.arm_fast_poll(t_now);
                    return true;
                }
            }
            // 契约 C5：有应用窗 = 走 wmd 返回键协议（见 `back_plan`），本侧
            // 只发并按表查结果收口；无应用窗 = 桌面语义（v1 原路）。查败不改
            // 态（与 poll_fg、fg_gate_tap 同律）：不发 BACK、不整帧重画（表坏
            // 时离前台会把还活着的应用画面盖掉），武装快查拍让表查来收口。
            let plan = match self.table_get() {
                Ok(snap) => back_plan(&snap),
                Err(_) => {
                    self.arm_fast_poll(t_now);
                    return true;
                }
            };
            let mut focused_ok = true;
            if let BackPlan::FocusThenBack(wid) = plan {
                let mut req = [0u8; 256];
                let mut rep = [0u8; 256];
                let mut rhs = [0 as Handle; 8];
                let m = gp::encode_wm_focus_req(&mut req, wid);
                let (n, _) = rpc(wm_h, &req[..m], &[], &mut rep, &mut rhs);
                if rep[0] != 0 {
                    // 焦点给不上（窗已亡等）就不发 BACK——BACK 落自窗 =
                    // 桌面窗被兜底销；交给快查拍按表收口。
                    elog!("launcher: back focus id={wid} st={}", rep[0]);
                    focused_ok = false;
                }
                let _ = n;
            }
            match plan {
                BackPlan::SendBack => {
                    self.arm_close(wm_h, t_now);
                    self.send_back(wm_h, t_now);
                }
                BackPlan::FocusThenBack(_) if focused_ok => {
                    self.arm_close(wm_h, t_now);
                    self.send_back(wm_h, t_now);
                }
                BackPlan::FocusThenBack(_) => {
                    self.arm_fast_poll(t_now);
                }
                BackPlan::Desktop => {
                    if self.fgst.fg {
                        // 真值滞后（表里已无应用窗而本侧仍在前台态）：借本
                        // 击纠回桌面——离前台整帧重画。
                        self.leave_fg(ui, t_now, "back");
                    } else if self.desktop.tabs.cur != 0 {
                        // R1：非桌面 tab = 回桌面 tab（sys 页在树先摘——桌面
                        // 整面回显）；同拍不做页翻（一 back 一义）。
                        if let Err(e) = desktop::switch_sys_page(ui, &mut self.desktop, 0) {
                            elog!("launcher: back to home tab err={e:?}");
                        }
                    } else {
                        let p = self.desktop.pager.page();
                        if p > 0 {
                            snap_page(ui, &mut self.desktop, p - 1);
                        }
                    }
                }
            }
            true
        } else if node == nav.recents {
            // 多任务键（2026-12-03 卡片多任务）：开着就退出——回到进之前的那一页（从应用进的、或换过卡的
            // 回当前那张卡的应用，见 `resume_switcher_card`；从桌面进的回桌面）；关着就把前台应用收起并打开
            // iOS 式卡片切换器（卡片堆叠为缺省、悬浮卡片可在设置里选；实时缩略图、弹簧动效）。
            if self.switcher.is_some() {
                if !self.resume_switcher_card(t_now) {
                    self.close_switcher(ui, t_now);
                }
                return true;
            }
            let hid = self.hide_fg_apps(wm_h);
            let from_app = hid > 0 || self.fgst.fg;
            if from_app {
                self.leave_fg(ui, t_now, "recents");
            }
            self.open_switcher(ui, from_app, t_now);
            true
        } else if node == nav.home {
            // 主页键（2026-12-03 卡片多任务，取代旧 S2「关全部应用」）：切换器开着先关切换器；
            // 否则对快照内每枚可见应用窗发 OP_WM_SET(WM_VIS_HIDE) 收起进后台、不销毁进程，
            // 应用停帧驻留（berry-appwin Poll::Hidden），再点图标或点卡片回原现场。
            if self.switcher.is_some() {
                self.close_switcher(ui, t_now);
                return true;
            }
            // 关闭动效（2026-12-05）：前台有应用就先抓它最后一帧（窗一藏就抓不到了），藏窗、离前台的那一拍
            // 起收起动画。要回桌面 tab 的先回——动画第一帧的底就得是桌面。
            self.arm_close(wm_h, t_now);
            if self.pending_close.is_some() && self.desktop.tabs.cur != 0 {
                if let Err(e) = desktop::switch_sys_page(ui, &mut self.desktop, 0) {
                    elog!("launcher: home tab err={e:?}");
                }
            }
            let batch = self.hide_fg_apps(wm_h);
            if batch > 0 {
                elog!("launcher: home hide n={batch}");
            }
            self.arm_fast_poll(t_now);
            self.poll_fg(ui, t_now, "home");
            // 没在这一拍离前台（表还没变）就不起动画了，照旧收口。
            self.discard_pending_close();
            // 原回桌面语义：sys 页在树先回桌面 tab（R1 同律）；再落翻页回
            // page 0。起了收起动画的不翻页——卡收向应用图标所在的那一页（落点已翻过去）。
            if self.opening.is_none() {
                if self.desktop.tabs.cur != 0 {
                    if let Err(e) = desktop::switch_sys_page(ui, &mut self.desktop, 0) {
                        elog!("launcher: home tab err={e:?}");
                    }
                } else {
                    let p = self.desktop.pager.page();
                    if p != 0 {
                        snap_page(ui, &mut self.desktop, 0);
                    }
                }
            }
            true
        } else if node == nav.rotate {
            // 旋转 v1：打 `ROTATE` 串口标记——宿主 berry 窗口监听并换几何
            // 重启（guest 无法自转 ramfb 几何——fw_cfg 是宿主注入面）。标记
            // 字节精确（gui8-smoke 标记族同形）。
            println!("ROTATE");
            true
        } else if node == nav.power {
            match self.power_armed {
                Some(dl) if t_now <= dl => {
                    // 二击确认：真关机（PSCI SYSTEM_OFF——成功整机退出不归）。
                    let st = berry_power_off();
                    elog!("launcher: power off st={st} -- use host toolbar OFF");
                    set_power_face(ui, &self.desktop.nav, false);
                    self.mark_band(nav.power);
                    self.power_armed = None;
                }
                _ => {
                    // 首击：arm（3s 窗 + 警示面；窗起算点 = 本击时刻）。
                    set_power_face(ui, &self.desktop.nav, true);
                    self.mark_band(nav.power);
                    self.power_armed = Some(t_now + POWER_ARM_WINDOW_NS);
                }
            }
            true
        } else {
            false
        }
    }

    /// 把当前快照里全部可见的非桌面应用窗收起（OP_WM_SET WM_VIS_HIDE），返回收起数。
    fn hide_fg_apps(&mut self, wm_h: Handle) -> usize {
        let mut req = [0u8; 256];
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let m = gp::encode_wm_table_get_req(&mut req);
        let (n, nh) = rpc(wm_h, &req[..m], &[], &mut rep, &mut rhs);
        for h in &rhs[..nh] {
            appshell::rpc::close_h(*h);
        }
        let mut batch = 0usize;
        if let Some(Ok(snap)) = gp::parse_wm_snapshot_rep(&rep[..n]) {
            for wid in home_destroy_ids(&snap) {
                let sreq = gp::WmSetReq {
                    mask: gp::WM_SET_F_VIS,
                    window_id: wid,
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                    vis: gp::WM_VIS_HIDE,
                    z: 0,
                };
                if let Some(m) = gp::encode_wm_set_req(&mut req, &sreq) {
                    let (n, nh) = rpc(wm_h, &req[..m], &[], &mut rep, &mut rhs);
                    for h in &rhs[..nh] {
                        appshell::rpc::close_h(*h);
                    }
                    if gp::parse_status_rep(&rep[..n]) != Some(gp::ST_OK) {
                        elog!("launcher: home hide id={wid} st={}", rep[0]);
                    } else {
                        batch += 1;
                    }
                }
            }
        }
        batch
    }

    /// 打开卡片切换器（多任务键支路与「应用窗冒出来时留在切换器里」的重开共用）。`from_app` = 从应用进
    /// （前台应用已收起、已离前台）：前卡从整屏收进卡位。一张卡片都没有（没有活着的应用）就摘掉叠层、
    /// 留在原地——多任务键永不直接拉起应用。此前这里在卡片数为零时退回旧语义「重开最近用过的那个」：
    /// 刚点完图标那一刻新应用还没建窗、抓不到快照，卡片数是零，按多任务就被拉回上一个应用
    /// （owner 2026-12-04 云桌面实抓）。
    fn open_switcher(&mut self, ui: &mut UiMain, from_app: bool, t_now: u64) {
        self.collect_next_fg_until = None;
        let wm_h = self.hw;
        let lay = appshell::recents::CardLayout::from_byte(self.locale.recents)
            .unwrap_or(appshell::recents::CardLayout::Stacked);
        match crate::switcher::open(
            ui,
            wm_h,
            icons::registry(),
            self.desktop.status_h,
            self.desktop.nav_h,
            self.desktop.sys.big,
            self.locale.lang,
            lay,
            from_app,
            t_now,
            self.desktop.band_slot,
        ) {
            Ok(None) => {}
            Ok(Some(sw)) => {
                self.sw_ptr_n = 0;
                self.switcher = Some(sw);
            }
            Err(e) => elog!("launcher: switcher open err={e:?}"),
        }
    }

    /// 退出多任务（返回键、多任务键，2026-12-05 owner：「进了多任务、没滑就退出，应当把最顶上的卡片
    /// 铺满屏当作当前页；这整套是一套动效逻辑」）。从应用进的、或者横拖换过卡的——当前这张卡走与点卡片
    /// 同一条收口弹簧展开铺满屏，弹簧到头由 `step_switcher` 报 `Select`、拉回应用；从桌面进的、没换过卡
    /// ——回桌面。返回真 = 已起收口弹簧（切换器留着），假 = 调用方照旧关回桌面。
    fn resume_switcher_card(&mut self, t_now: u64) -> bool {
        let Some(sw) = self.switcher.as_mut() else { return false };
        let moved = sw.from_app || sw.ctrl.current() != Some(0);
        moved && sw.ctrl.select_current(t_now).is_some()
    }

    /// 导航键按压反馈：按下亮圆、抬起撤圆（`desktop::set_nav_press`），并标带脏——前台态下导航带的
    /// 帧只还回标过的块。不是三枚键之一无事。
    fn nav_key_face(&mut self, ui: &mut UiMain, key: NodeId, pressed: bool, t_now: u64) {
        let nav = self.desktop.nav;
        let Some(k) = nav.press.iter().copied().find(|k| k.glyph == key) else { return };
        match appshell::navkeys::set_pressed(ui, k, pressed) {
            Ok(()) => {
                self.mark_band(k.glyph);
                self.mark_band(k.face);
                let _ = ui.wake(t_now);
            }
            Err(e) => elog!("launcher: nav press face err={e:?}"),
        }
    }

    /// 关闭切换器子树并清空待消费指针。
    fn close_switcher(&mut self, ui: &mut UiMain, t_now: u64) {
        self.sw_ptr_n = 0;
        self.sw_engine_stream = false;
        self.sw_close_dl = None;
        self.collect_next_fg_until = None;
        if let Some(sw) = self.switcher.take() {
            crate::switcher::close(ui, sw, t_now);
        }
    }

    /// 消费截流到切换器内容带里的指针并推进一拍弹簧；把控制器产出的动作落到 wmd / spawn。
    fn step_switcher(&mut self, ui: &mut UiMain, t_now: u64) {
        if self.switcher.is_none() {
            self.sw_ptr_n = 0;
            self.sw_close_dl = None;
            return;
        }
        if let Some(dl) = self.sw_close_dl {
            if t_now > dl {
                elog!("launcher: recents select timed out -- back to desktop");
                self.close_switcher(ui, t_now);
                return;
            }
        }
        let mut action = None;
        let n = self.sw_ptr_n;
        self.sw_ptr_n = 0;
        if let Some(sw) = self.switcher.as_mut() {
            for i in 0..n {
                if let Some(ev) = self.sw_ptrs[i].take() {
                    if let Some(act) = crate::switcher::on_pointer(ui, sw, icons::registry(), &ev, t_now) {
                        action = Some(act);
                        break;
                    }
                }
            }
            if action.is_none() {
                action = crate::switcher::on_tick(ui, sw, icons::registry(), t_now);
            }
        }
        let Some(act) = action else { return };
        match act {
            appshell::recents::SwitcherAction::CloseToDesktop => {
                self.close_switcher(ui, t_now);
            }
            appshell::recents::SwitcherAction::Select(idx) => {
                let target = self.switcher.as_ref().and_then(|sw| {
                    (idx < sw.count).then(|| {
                        let c = sw.cards[idx];
                        RecentsApp { id: c.id, id_len: c.id_len as u8 }
                    })
                });
                // 画面留着（弹簧收口那张卡此刻满屏）直到应用的第一帧盖上——先摘会闪一下桌面。
                if let Some(app) = target {
                    self.collect_next_fg_until = None;
                    self.sw_close_dl = Some(t_now.saturating_add(SW_CLOSE_CAP_NS));
                    self.queue_spawn_app(ui, app, true, t_now);
                } else {
                    self.close_switcher(ui, t_now);
                }
            }
            appshell::recents::SwitcherAction::Dismiss(idx) => {
                // 没有窗的占位卡（应用还在起）上滑：只摘卡，不发销窗。
                let wid = self
                    .switcher
                    .as_ref()
                    .and_then(|sw| (idx < sw.count).then(|| sw.cards[idx].wid))
                    .filter(|&wid| wid != 0);
                if let Some(wid) = wid {
                    let mut req = [0u8; 32];
                    let mut rep = [0u8; 256];
                    let mut rhs = [0 as Handle; 8];
                    let m = gp::encode_wm_destroy_req(&mut req, wid);
                    let (_n, nh) = rpc(self.hw, &req[..m], &[], &mut rep, &mut rhs);
                    for h in &rhs[..nh] {
                        appshell::rpc::close_h(*h);
                    }
                }
                let empty = self.switcher.as_mut().map_or(true, |sw| {
                    crate::switcher::remove_card(ui, sw, icons::registry(), idx, t_now)
                });
                if empty {
                    self.close_switcher(ui, t_now);
                }
            }
        }
    }

    /// 发 OP_WM_BACK（wmd 返回键路由：投给焦点窗属主，不消费则 500ms 兜底
    /// 收窗；应答 1B ST_OK = 已受理 / ST_NOENT = 无焦点）。受理即武装快查
    /// 拍——回桌面由表查拍按「应用窗没了」收口，本侧不猜结果。
    fn send_back(&mut self, wm_h: Handle, t_now: u64) {
        let mut req = [0u8; 256];
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let m = gp::encode_wm_back_req(&mut req);
        let (n, _) = rpc(wm_h, &req[..m], &[], &mut rep, &mut rhs);
        if rep[0] != 0 {
            elog!("launcher: back send st={}", rep[0]);
        } else {
            elog!("launcher: back sent");
        }
        let _ = n;
        self.arm_fast_poll(t_now);
    }

    /// 武装快查拍（导航键后、查败后）：下一拍即查、其后 100ms 一查，至快查窗满。
    /// 拍点由状态机写成 `t_now` 而不是 0——泵的等待帽取本值，而内核 `wait_many`
    /// 的 deadline 0 是 poll 语义（无事件即回 -EAGAIN，泵按致命错 park）；本函数
    /// 在 on_msgs 里调，同一拍的 extra_deadline 会读到它。
    fn arm_fast_poll(&mut self, t_now: u64) {
        self.fgst.arm_fast(t_now);
    }
}

/// CLICK 面（修约 1 / 段④）：槽命中映射（cell/label/icon 三节点皆归本
/// 格——最深叶命中面）→ 注册表条目 → `app_cli_h()==0`（冻结相 extras 恰
/// [wm]）静默跳过零 RPC 零打印；在场 = APP_SPAWN 真跑（**正常 boot 与
/// 冒烟 boot 同路**）。**首例 ok 回执**仅在 `smoke` 为真时打 `CLICK ok
/// n=1`（恰一次，`spawn_ok` 计数门——后续成功点击静默，避免重启/连点
/// 制造重复标记）；失败回执维持 eprintln 诊断（spawn 是旁路动作，不打
/// 断帧循环、不 fail、**不产标记**）。
/// 点卡片之后等应用出窗的兜底帽（拉起一个活实例并出首帧用不了这么久；到点回桌面）。
pub const SW_CLOSE_CAP_NS: u64 = 3 * 1_000_000_000;

/// 关闭动效的前置能等多久（2026-12-05）：抓了前台应用的最后一帧之后这么久还没离前台，就当作应用没退
/// （现役应用收到返回键都是整件退出，到不了这里；将来返回键被应用在二级页消费掉时靠它作废）。
pub const CLOSE_ARM_CAP_NS: u64 = 2 * 1_000_000_000;

/// 这一格是不是给这个应用的（格主在册且 id 相同）。
fn slot_is_app(s: &crate::desktop::Slot, app_id: &[u8]) -> bool {
    s.app.and_then(|idx| icons::registry().get(idx)).is_some_and(|e| e.id_bytes() == app_id)
}

/// 多任务键记忆体：最近一次 spawn 成功的应用 id（二进制拷贝——注册表
/// 条目生命周期不随帧循环，spawn 窗外安全）。
#[derive(Clone, Copy)]
pub struct RecentsApp {
    pub id: [u8; 24],
    pub id_len: u8,
}

/// 按 id spawn（on_click 与多任务键重拉共用）。回执三态（[`SpawnOut`]）：
/// **err=3 已活形**（契约 S3）——svcmgr 同 id 活时已让 wmd 把该应用的窗露出
/// 并聚焦，本侧不挑窗、不显示、不重拉，调用面只重查一次真值；真拉起 =
/// `Spawned`；其余 = `Failed`。`note_spawn_ack(ack)` 对 (false,3) 不递增
/// spawn_ok：已活非拉起，CLICK 标记面零漂。返回值的第二项 = 回执随行的输入
/// 服务端句柄（随行句柄律：ok=1 与 err=3 的回执带恰一枚——没建输入通道时 0 枚；
/// err=1 与 err=2 恒 0 枚；多出来的随行句柄一律关掉），没有 = 0。
fn spawn_by_id_inner(id: &[u8], smoke: bool, spawn_ok: &mut u32) -> (SpawnOut, Handle) {
    let h = app_cli_h();
    if h == 0 {
        return (SpawnOut::Failed, 0); // 冻结相：app 通道结构性缺席
    }
    let mut req = [0u8; 256];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    match ap::encode_spawn_request(&mut req, id) {
        Some(m) => {
            let (n, nh) = rpc(h, &req[..m], &[], &mut rep, &mut rhs);
            let ack = ap::parse_spawn_ack(&rep, n);
            // 随行句柄（随行句柄律，appproto 模块头）：该留的那一枚交给路由表，其余关掉。
            let keep = inputfeed::ack_feed_handle(ack, nh);
            let mut feed_h = 0;
            for i in 0..nh.min(rhs.len()) {
                if keep == Some(i) {
                    feed_h = rhs[i];
                } else {
                    appshell::rpc::close_h(rhs[i]);
                }
            }
            // 失败回执 loud 诊断（2026-11-20 事故刀：正常 boot 的失败 ack
            // 原被静默吞——svcmgr 槽满（APP_SPAWN_LIVE_MAX）连环拒「app
            // slots」时用户零反馈 =「点击无反应」。err 值域 = svcmgr
            // app_serve_spawn 冻结款：1 = 守卫/拉起败/槽满（细节归 svcmgr
            // eco: app 行）、2 = id 不在册、3 = 同 id 已活（契约 C5 形——
            // 本侧特判走前台确保面，不打拒绝诊断；svcmgr 侧另有 eco
            // `alive` 行）、4 = product-locked 拒载（验签未过/缺签，细节归
            // svcmgr `sig-refused` 行）。失败面永不产标记（eprintln 非 canon 前缀，与
            // CLICK ok / click ready 互非子串）。
            let out = match ack {
                Some((true, _)) => SpawnOut::Spawned,
                Some((false, 3)) => SpawnOut::Alive, // 已活回执：svcmgr 已把它前台化，本侧只重查真值
                Some((false, st)) => {
                    elog!(
                        "launcher: spawn {} 拒 st={} ({})",
                        core::str::from_utf8(id).unwrap_or("?"),
                        st,
                        if st == 1 {
                            "guard/slots"
                        } else if st == 2 {
                            "unknown id"
                        } else if st == 4 {
                            "sig refused"
                        } else {
                            "?"
                        }
                    );
                    SpawnOut::Failed
                }
                None => {
                    elog!("launcher: spawn ack bad st={}", rep[0]);
                    SpawnOut::Failed
                }
            };
            if note_spawn_ack(smoke, spawn_ok, ack) {
                // 标记（字节精确）：真实 APP_SPAWN ok 回执恰一次，且仅
                // 冒烟模式（正常 boot 零 CLICK）。
                println!("CLICK ok n=1");
            }
            (out, feed_h)
        }
        None => {
            elog!("launcher: spawn id bad");
            (SpawnOut::Failed, 0)
        }
    }
}

/// 切换器点卡路与点击路同走 `queue_spawn_app` 入队、`flush_pending_spawn` 冲刷（from_recents 支路：切换器
/// 点卡形，失败时关切换器回桌面并打 `recents respawn failed` 诊断、成功回执照常武装双击幂等窗）。

/// sys 页点击路由（波3-件⑤——`tabs.cur != 0` 时；桌面态恒返 false
/// 落槽面）。返回 true = 已消费。`LoopHost` 方法形（指示灯刀起直取宿主
/// 态——spawn 入队延迟一拍）。
///
/// - 应用列表页：固定过滤词命中 → 换选（换底 + 重装行 + rehang）；
///   行命中（Card/Row/Pad/Text 四面）→ 与桌面格同一 spawn 路（注册表
///   真流——入队加载灯先行一帧，recents/幂等窗记账归 flush 成功支路；
///   空行/标题 = 不消费）。
/// - 设置页：Slider 纯点击步进（+100 permille wrap——Drag 路引擎已接
///   ；步进值落 SETTINGS.JSN）。其余控件 = 引擎组件反应面（事件经
///   [`on_widget_event`] 回写），此处零动作。
impl LoopHost {
    fn on_sys_click(&mut self, ui: &mut UiMain, node: NodeId, t_now: u64) -> bool {
        match self.desktop.tabs.cur {
            1 => {
                // 过滤词命中（id 拷出判定——避免跨 rehang 持 desktop 借）。
                let mut hit_filter = None;
                if let Some(page) = self.desktop.sys.apps.as_ref() {
                    for (i, &wn) in page.words.iter().enumerate() {
                        if node == wn {
                            hit_filter = Some(i as u8);
                            break;
                        }
                    }
                }
                if let Some(f) = hit_filter {
                    if self.desktop.sys.filter != f {
                        self.desktop.sys.filter = f;
                        let big = self.desktop.sys.big;
                        if let Some(page) = self.desktop.sys.apps.as_mut() {
                            if let Err(e) = syspages::set_filter(ui, page, f, big) {
                                elog!("launcher: filter err={e:?}");
                            }
                        }
                        if let Err(e) = desktop::rehang_view(ui, &mut self.desktop) {
                            elog!("launcher: rehang view err={e:?}");
                        }
                    }
                    return true;
                }
                // 行命中 → spawn（与桌面格同路；真流注册表条目）。
                let mut hit_app = None;
                if let Some(page) = self.desktop.sys.apps.as_ref() {
                    if let Some(ri) = syspages::row_index_of(page, node) {
                        hit_app = page.rows[ri].app;
                    }
                }
                match hit_app.and_then(|idx| icons::registry().get(idx)) {
                    Some(entry) => {
                        self.queue_spawn(ui, entry.id_bytes(), t_now);
                        true
                    }
                    None => false,
                }
            }
            2 => {
                let slider = self.desktop.sys.setpg.as_ref().map(|p| p.vol_slider);
                if slider == Some(node) {
                    let cur = self.desktop.sys.settings.volume;
                    let next = match self.desktop.sys.setpg.as_ref() {
                        Some(p) => syspages::step_slider(ui, p, cur),
                        None => cur,
                    };
                    self.desktop.sys.settings.volume = next;
                    settings_io::save_settings(&self.desktop.sys.settings);
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

/// 组件事件回写（波3-件⑤c——`ui.take_events` 消费面）：设置控件真值
/// 镜像更新 + 持久化。Toggle/Seg/Radio 的 props 翻转由引擎组件反应面
/// 完成（本面零 props 笔）；Radio 组互斥清位 + 镜像去重归本面。
fn on_widget_event(ui: &mut UiMain, desktop: &mut Desktop, event: u32, value: u32) {
    match event {
        syspages::EV_BOOT => {
            desktop.sys.boot = if value == 1 {
                settings_io::BootMode::Verbose
            } else {
                settings_io::BootMode::Splash
            };
            settings_io::save_boot(desktop.sys.boot);
        }
        syspages::EV_THEME_LIGHT | syspages::EV_THEME_DARK => {
            let dark = event == syspages::EV_THEME_DARK;
            if desktop.sys.settings.dark != dark {
                desktop.sys.settings.dark = dark;
                if let Some(p) = desktop.sys.setpg.as_ref() {
                    syspages::enforce_theme_pair(ui, p, dark);
                }
                settings_io::save_settings(&desktop.sys.settings);
            }
        }
        syspages::EV_ANIM => {
            let anim = value == 1;
            if desktop.sys.settings.anim != anim {
                desktop.sys.settings.anim = anim;
                settings_io::save_settings(&desktop.sys.settings);
            }
        }
        syspages::EV_VOL => {
            desktop.sys.settings.volume = value.min(1000);
            settings_io::save_settings(&desktop.sys.settings);
        }
        _ => {}
    }
}

/// CLICK 面（修约 1 / 段④；`LoopHost` 方法形——指示灯刀起入队延迟一
/// 拍）：槽命中映射（格容器、item 容器、图标、标签四面皆归本格——判定
/// 单源 `Slot::owns`）→ 注册表条目 → 入队 `pending_spawn` + 点亮加载灯
/// （本拍出帧，下一拍 on_head 真发 APP_SPAWN——**正常 boot 与冒烟 boot
/// 同路**；`app_cli_h()==0` 冻结相在 flush 侧静默跳过零 RPC 零打印）。
/// 回执记账（recents/双击幂等窗/`CLICK ok` 标记）全归 `flush_pending_spawn`
/// 成功支路——标记语义零漂（首例 ok 回执恰一次，仅冒烟模式）。
impl LoopHost {
    fn on_click(&mut self, ui: &mut UiMain, node: NodeId, t_now: u64) {
        let slot = self
            .desktop
            .slots
            .iter()
            .flatten()
            .chain(self.desktop.dock.iter())
            .find(|s| s.owns(node));
        let Some(slot) = slot else { return }; // 壁纸/状态栏/圆点/格间缝 = 无格
        let Some(idx) = slot.app else { return }; // 占位/幽灵格不可 spawn
        let Some(entry) = icons::registry().get(idx) else { return };
        // 仅授权的 E3+ 后端延迟到弹簧收口；其余当拍入队。
        // 冒烟模式或起不来照旧这一拍入队（零冒烟时延扰动）。
        self.collect_next_fg_until = None;
        if let Some(old) = self.opening.take() {
            crate::openanim::finish(ui, old);
        }
        let started = if !self.allow_zoom() {
            if !self.smoke {
                if let Ok(r) = ui.bounds(slot.icon.unwrap_or(slot.cell)) {
                    let name = core::str::from_utf8(entry.id_bytes()).unwrap_or("?");
                    elog!("launcher: open cut app={} instant=1 from={},{} {}x{}",
                        name, r.x, r.y, r.w.max(0), r.h.max(0));
                }
            }
            None
        } else {
            let icon_node = slot.icon;
            let cell = slot.cell;
            let bounds = icon_node.map_or_else(|| ui.bounds(cell), |n| ui.bounds(n)).ok();
            let icon_id = (entry.icon != icons::NO_ICON).then_some(entry.icon);
            bounds.and_then(|r| {
                let id = entry.id_bytes();
                let mut buf = [0u8; 24];
                let n = id.len().min(24);
                buf[..n].copy_from_slice(&id[..n]);
                crate::openanim::start(
                    ui,
                    self.hw,
                    RecentsApp { id: buf, id_len: n as u8 },
                    icon_id,
                    (r.x, r.y, r.w.max(0) as u32, r.h.max(0) as u32),
                    t_now,
                )
            })
        };
        match started {
            Some(op) => self.opening = Some(op),
            None => self.queue_spawn(ui, entry.id_bytes(), t_now),
        }
    }

    /// 开应用放大动画推一拍：到门槛发 spawn（与点击路同一条入队口——加载灯、回执记账、
    /// 双击幂等窗都在 `flush_pending_spawn`）；发了之后等应用第一帧，过了帽还没见应用窗就撤下
    /// 占位卡、整帧回桌面。
    fn step_opening(&mut self, ui: &mut UiMain, t_now: u64) {
        use crate::openanim::ZoomStep;
        let step = match self.opening.as_mut() {
            Some(op) => crate::openanim::step(ui, op, t_now),
            None => ZoomStep::Idle,
        };
        if step == ZoomStep::Spawn {
            let app = self.opening.as_mut().map(|op| {
                crate::openanim::note_spawned(op, t_now);
                op.app
            });
            if let Some(app) = app {
                self.queue_spawn_app(ui, app, false, t_now);
            }
        }
        if step == ZoomStep::Finished {
            if let Some(op) = self.opening.take() {
                crate::openanim::finish(ui, op);
            }
        }
        let held_out = self.opening.as_ref().and_then(|op| op.hold_deadline()).is_some_and(|d| t_now > d);
        if held_out {
            elog!("launcher: open zoom held out -- back to desktop");
            if let Some(op) = self.opening.take() {
                crate::openanim::finish(ui, op);
            }
        }
    }
}

// ---- 导航动作面的两条判据测试。aarch64-musl 目标可编译，宿主无 qemu-user
// ---- 不可执行（launcher 只编得进 musl 目标）。不依赖节点句柄的六个门控纯谓词
// ---- （selftest_gate / click_ready_gate / click_marker_gate / note_spawn_ack /
// ---- spawn_dedup_hit / boot_input_dropped）2026-12-08 起搬进
// ---- berry-appshell 的 launchgate——那边宿主上编得过，用例每趟 test-host 都跑；
// ---- 留在这里的两条依赖 NavNodes，仍只编译不执行。----
#[cfg(test)]
mod tests {
    use super::*;

    /// 引擎消息的导航动作面：Click 不论节点都进动作面判定；LongPress 只对导航五键进；其余消息不进。
    /// 返回键与主页键一击撤双击幂等窗，其余三键不撤。
    #[test]
    fn nav_msg_acts_only_for_nav_keys_on_long_press() {
        use berry_gfx::cmd::Color;
        use berry_ui::desc::{RectProps, ViewKind, ViewSpec};
        let mut ui = UiMain::new(800, 600);
        let root = ui.root();
        let spec = || ViewSpec {
            kind: ViewKind::Rect,
            key: 0,
            props: Props::Rect(RectProps { bg: Color { r: 0, g: 0, b: 0 }, w: None, h: None, radius: 0 }),
        };
        let ids: [NodeId; 7] = [0; 7].map(|_| ui.add(root, spec()).unwrap());
        let nav = NavNodes { back: ids[0], recents: ids[1], home: ids[2], rotate: ids[3], power: ids[4], key_px: 44, press: [appshell::navkeys::NavKey { glyph: ids[0], face: ids[1], icon: 0, key_px: 44 }; 3] };
        for id in ids[..5].iter() {
            assert!(nav_msg_acts(NavMsg::LongPress, *id, &nav), "导航键长按走动作面");
        }
        for id in ids[5..].iter() {
            assert!(!nav_msg_acts(NavMsg::LongPress, *id, &nav), "桌面格与系统页控件的长按不走动作面");
            assert!(nav_msg_acts(NavMsg::Click, *id, &nav), "Click 不论节点都进动作面判定（是否导航键由 on_nav_click 判）");
        }
        assert!(nav_msg_acts(NavMsg::Click, nav.back, &nav));
        assert!(!nav_msg_acts(NavMsg::Other, nav.back, &nav));
        assert!(nav_click_clears_dedup(nav.back, &nav));
        assert!(nav_click_clears_dedup(nav.home, &nav));
        assert!(!nav_click_clears_dedup(nav.recents, &nav));
        assert!(!nav_click_clears_dedup(nav.rotate, &nav));
        assert!(!nav_click_clears_dedup(nav.power, &nav));
    }

    /// 导航五键判据：五枚导航键都算、别的节点（桌面格、系统页控件）不算——长按即动作面只对五键开放。
    #[test]
    fn is_nav_key_covers_the_five_keys_only() {
        use berry_gfx::cmd::Color;
        use berry_ui::desc::{RectProps, ViewKind, ViewSpec};
        let mut ui = UiMain::new(800, 600);
        let root = ui.root();
        let spec = || ViewSpec {
            kind: ViewKind::Rect,
            key: 0,
            props: Props::Rect(RectProps { bg: Color { r: 0, g: 0, b: 0 }, w: None, h: None, radius: 0 }),
        };
        let ids: [NodeId; 7] = [0; 7].map(|_| ui.add(root, spec()).unwrap());
        let nav = NavNodes { back: ids[0], recents: ids[1], home: ids[2], rotate: ids[3], power: ids[4], key_px: 44, press: [appshell::navkeys::NavKey { glyph: ids[0], face: ids[1], icon: 0, key_px: 44 }; 3] };
        for id in ids[..5].iter() {
            assert!(is_nav_key(*id, &nav));
        }
        // 另两枚节点（桌面格、系统页控件一类）与根节点不算。
        assert!(!is_nav_key(ids[5], &nav));
        assert!(!is_nav_key(ids[6], &nav));
        assert!(!is_nav_key(root, &nav));
    }
}

// ---- x86 desktop TREE_QUERY seam (appended: nothing above this line moves,
// so every embedded panic location of the shared source stays identical) ----

/// Production TREE_QUERY grant: the environment on ARM64. The x86 desktop
/// supervisor has no `SpawnSpec.env` producer, so there the existing
/// `2s<pubkey>` grant is derived from the fixture already carried by the
/// product; the query channel itself still arrives through the normal stdin
/// gift.
#[inline]
fn tree_mode() -> Option<String> {
    #[cfg(not(all(target_arch = "x86_64", target_env = "musl")))]
    { std::env::var("BERRY_TREE_QUERY").ok() }
    #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
    { std::env::var("BERRY_TREE_QUERY").ok().or_else(default_tree_mode) }
}

#[cfg(all(target_arch = "x86_64", target_env = "musl"))]
fn default_tree_mode() -> Option<String> {
    const PK_HEX: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tools/fixtures/tree-query/pk.hex"));
    let pk = PK_HEX.trim();
    (pk.len() == 64 && pk.bytes().all(|b| b.is_ascii_hexdigit())).then(|| format!("2s{pk}"))
}

/// The exporter page must be the one 4 KiB VMO. The x86 request block has no
/// VMO_GET_SIZE and its transport only ever hands out that single page, so the
/// check is structurally true there.
#[inline]
fn page_size_ok(vmo: Handle, size: &mut u64) -> bool {
    #[cfg(not(all(target_arch = "x86_64", target_env = "musl")))]
    { berry_vmo_get_size(vmo, size) == 0 && *size == 4096 }
    #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
    { let _ = (vmo, size); true }
}

/// Write the exported page: the public binding where it exists; on x86 the
/// supervisor's request block (`IPC_VMO_WRITE`, offset 0 only).
#[inline]
fn write_page(vmo: Handle, bytes: *const u8, offset: u64, len: usize) -> i32 {
    #[cfg(not(all(target_arch = "x86_64", target_env = "musl")))]
    { berry_vmo_write(vmo, bytes, offset, len) }
    #[cfg(all(target_arch = "x86_64", target_env = "musl"))]
    {
        debug_assert_eq!(offset, 0);
        let mut req = berry_sys::X86IpcRequest {
            op: berry_sys::IPC_VMO_WRITE,
            n: vmo as u64,
            buf: bytes as u64,
            aux: offset,
            out: len as u64,
            ..berry_sys::X86IpcRequest::default()
        };
        berry_sys::x86_ipc(&mut req)
    }
}
