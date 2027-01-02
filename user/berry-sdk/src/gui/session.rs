//! `gui::session`——GUI 运行时的设备侧胶水（只编 Linux/musl 目标；[ui-sdk 设计]第七节 R1）。
//!
//! 九个现役图形应用各自手写的运行时在这里收编为一份：WM / present 协议的 RPC 收发、
//! 句柄发现、铺到边建窗、present GETINFO 与跨代清账、帧 VMO 三连与固定地址映射、`INPUT_POLL`
//! 批拉与收包、`Submit → FrameCallback → ReleaseWait` 信用环三步与帧率投票。
//!
//! 对应用公开的只有跨代不变量（R2）：窗内坐标的窗几何与安全区、按行切片的帧纹理对
//! （`TextureDesc` + 整片帧缓冲，行距与映射地址不出本模块）、已分注的输入事件、送帧相位值。
//! 失败一律以 [`GuiError`] 返回，由应用决定诊断行与退出码——本模块不替应用 `exit`。
//!
//! [ui-sdk 设计]: ../../../.agents/plans/ui-sdk/design.md

use core::sync::atomic::{AtomicU8, Ordering};

use berry_appwin::AppWin;
use berry_gfx::cmd::{CommandEncoder, GlyphPos, Rect as GfxRect, MaskRef};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_guiproto as gp;
use berry_ui::UiMain;
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_handle_duplicate, berry_object_wait_many, berry_object_wait_one, berry_thread_sleep,
    berry_vmar_map, berry_vmo_commit, berry_vmo_create, Handle, BERRY_ERR_AGAIN, BERRY_ERR_BUSY,
    BERRY_ERR_TIMEDOUT, CLOCK_MONOTONIC, CLOCK_REALTIME,
    RIGHT_READ, RIGHT_WRITE, SIGNAL_READABLE, SIGNAL_WRITABLE,
};

use crate::gui::{classify_event, InputItem, PhaseError, PresentSeq};
pub use crate::gui::{AppConfig, BandRect, FontPolicy, FramePass, WaitArm, WaitSource};

/// 堆置一份 `'static` 界面树：`UiMain::init_in_place` 的安全封装（应用侧免 `unsafe`）。
/// 常驻无回收语义（每进程一次；与旧 `Box::leak(Box::new(UiMain::new(...)))` 同形）。
pub fn new_ui_main(viewport_w: u32, viewport_h: u32) -> &'static mut UiMain {
    let mut slot = Box::<UiMain>::new_uninit();
    UiMain::init_in_place(&mut slot, viewport_w, viewport_h);
    // SAFETY: `init_in_place` 已初始化全部字段。
    unsafe { Box::leak(slot.assume_init()) }
}

pub use berry_appwin::{exit, text_arena, CHECK_PERIOD_NS, EXIT_FAIL, EXIT_WINDOW_GONE};
pub use berry_appwin::{Geom, Poll};
/// 跨代不变的样式 / 区域 / 相位契约（wire 层单源，经 SDK 转出——应用不再依赖 berry-guiproto）。
pub use berry_guiproto::{
    HostLocaleNotify, WmStyle, Density, WmInsets, Rect, PHASE_CANCEL, PHASE_DOWN, PHASE_UP,
    HOST_LANG_EN, HOST_LANG_ZH_HANS, HOST_ZONE_DEFAULT,
};

/// 单趟 RPC 的等待帽（与现役应用同值：3s）。
pub const RPC_CAP_NS: u64 = 300 * 1_000_000_000;
/// `ST_BUSY` 步进重试：步长 100ms、总帽 8s。
pub const BUSY_RETRY_CAP_NS: u64 = 8 * 1_000_000_000;
pub const BUSY_RETRY_STEP_NS: u64 = 100 * 1_000_000;
/// 帧 VMO 的固定映射地址（现役应用同值；只在 SDK 内部出现）。
pub const FRAME_VA: usize = 0x5100_0000;

/// 运行时错误码（RPC 收发半程内部经静态槽回传）。
const RPC_OK: u8 = 0;
const RPC_ERR_TIMEOUT: u8 = 0xE1;
const RPC_ERR_EMPTY: u8 = 0xE2;

/// 一帧送出后的呈现回执。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameDone {
    pub status: u8,
    pub credits: u8,
    pub present_seq: u32,
    pub presented_ns: u64,
}

/// `Gui::poll_frame_done` 的非阻塞步进结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramePoll {
    /// 收到呈现回执（已过 `FRAME_PRESENTED` 断言并推进相位）。
    Done(FrameDone),
    /// 回执尚未到达。
    Pending,
    /// 显示服务答 `ST_BUSY`：调用方稍后重新 [`Gui::begin_frame_callback`]。
    Busy,
    /// 非法状态字节。
    Bad(u8),
}

/// [`UiSession::begin_present`] 的返回值：已完成渲染与 SUBMIT、已发出 `FRAME_CALLBACK`。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BeginPresent {
    /// 本次提交的帧令牌。
    pub token: u32,
    /// 本帧走整帧清屏。
    pub full: bool,
    /// 本帧帧率提示（Hz）。
    pub rate_hint_hz: u8,
    /// 期望呈现时刻（ns）。
    pub expected_present_ns: u64,
}

/// 一帧的呈现结果（[`UiSession::render_and_present`] 返回值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FramePresent {
    /// 本帧确实渲染出了内容（damage 非空）。
    pub drew: bool,
    /// 走的是整帧清屏提交流程。
    pub full: bool,
    /// 跑完了 `Submit → FrameCallback → Release` 闭环。
    pub presented: bool,
    /// 呈现回执（未提交时为 `None`）。
    pub done: Option<FrameDone>,
    /// 本帧帧率提示（跳过帧为 0）。
    pub rate_hint_hz: u8,
}

impl FramePresent {
    /// 跳过帧（无损伤 / 窗被收起，未提交）。
    pub const fn skipped() -> Self {
        Self { drew: false, full: false, presented: false, done: None, rate_hint_hz: 0 }
    }
}

/// 一轮输入批拉的结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputPoll {
    /// 进程没有输入面（或已失效后静态页续活）。
    NotArmed,
    /// 上一轮 `INPUT_POLL` 在途，尚无应答。
    Pending,
    /// 无事件常态。
    Again,
    /// 携带事件（已逐条交给回调）。
    Events,
    /// 其他状态字节。
    Status(u8),
    /// 应答长度不合法。
    BadLen(usize),
    /// 输入面失效：已置空，后续恒为 `NotArmed`。
    Dead,
    /// 归还随行句柄关闭失败（句柄表泄漏，FAIL loud）。
    CloseFailed,
}

/// 帧率投票票面（`berry-ui` 的 `VoteBallot` 同形）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoteHint {
    pub sticky: u8,
    pub scene: u8,
    pub min_hz: u16,
    pub max_hz: u16,
    pub preferred_hz: u16,
}

/// 运行时错误。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuiError {
    WmAbsent,
    WmGetinfo,
    Create(&'static str),
    PresentGetinfo,
    DispMismatch,
    ReleaseBoot,
    Vmo(&'static str),
    VmarAbsent,
    Rpc(u8),
    Encode(&'static str),
    BusyCap(&'static str),
    Sleep,
    Submit(u8),
    FrameDone(u8),
    NotPresented(u8),
    Release(&'static str),
    HandleClose,
    Vote(u8),
    Wait(u8),
    Phase(PhaseError),
    /// 软件栅格化提交失败。
    Raster,
}

impl From<PhaseError> for GuiError {
    fn from(e: PhaseError) -> Self {
        GuiError::Phase(e)
    }
}

impl GuiError {
    /// 诊断文案（应用打行用）。
    pub fn as_str(self) -> &'static str {
        match self {
            GuiError::WmAbsent => "wm absent (no gui gift)",
            GuiError::WmGetinfo => "wm getinfo rep bad",
            GuiError::Create(s) => s,
            GuiError::PresentGetinfo => "present getinfo mismatch",
            GuiError::DispMismatch => "disp mismatch wm/present",
            GuiError::ReleaseBoot => "boot release bad",
            GuiError::Vmo(s) => s,
            GuiError::VmarAbsent => "no self vmar gift",
            GuiError::Rpc(_) => "rpc",
            GuiError::Encode(s) => s,
            GuiError::BusyCap(s) => s,
            GuiError::Sleep => "sleep",
            GuiError::Submit(_) => "submit ack bad",
            GuiError::FrameDone(_) => "frame done bad",
            GuiError::NotPresented(_) => "frame status not presented",
            GuiError::Release(s) => s,
            GuiError::HandleClose => "handle close",
            GuiError::Vote(_) => "vote",
            GuiError::Wait(_) => "wait",
            GuiError::Phase(_) => "present phase",
            GuiError::Raster => "raster submit",
        }
    }
}

/// WM 客户端端取用（svcmgr GUI 授权链单源，按 manifest 的 fs 词分岔）：
/// 带 fs 词 → 礼物序 `[rootfs, fs, cli]`，WM 客户端落 `wm_present_h`（`GIFT_H[4]`）；
/// 不带 → `[cli, 占位, 占位]`，WM 客户端在 `wm_cli_h`（`GIFT_H[0]`），占位是 cli 的
/// 受限别名——`fs_h()` / `wm_present_h()` 非 0 只是「假在场」，不可当判据。
///
/// 进程内分辨法：对 `[0]` 试发一次 `WM_GETINFO` 并收一答——应答是合法 GETINFO 它就是 WM
/// 客户端；带 fs 时 `[0]` 是 rootfs VMO，发送失败后试 `[4]`。返回 `(句柄, GETINFO 应答)`。
fn wm_channel_getinfo(
    req: &mut [u8; 256],
    rep: &mut [u8; 256],
    rhs: &mut [Handle; 8],
) -> Result<(Handle, gp::WmGetinfoRep), GuiError> {
    let candidates = [berry_libc::io::wm_cli_h(), berry_libc::io::wm_present_h()];
    for h in candidates {
        if h == 0 {
            continue;
        }
        let m = gp::encode_wm_getinfo_req(req);
        // 先裸探一次：非通道句柄在这里被内核拒（不是 WM 客户端，试下一槽）。
        let probe = berry_channel_send(h, req.as_ptr(), m, core::ptr::null(), 0);
        // 发送：0 = 请求已入队（只收，不重发——重发会在通道里留一份陈旧应答）；
        // BUSY = 满队，走带重臂的发送半程；其他 = 非通道 / 无权，不是 WM 客户端。
        let sent = match probe {
            0 => Ok(()),
            BERRY_ERR_BUSY => rpc_send_round(h, &req[..m], &[]),
            other => Err(other as u8),
        };
        // 发送成功后仍须校验 GETINFO 应答；收包或解析失败则试下一槽。
        match sent.and_then(|()| rpc_recv_round(h, rep, rhs)) {
            Ok((n, _)) => {
                if let Some(info) = gp::parse_wm_getinfo_rep(&rep[..n]) {
                    return Ok((h, info));
                }
            }
            Err(_) => {}
        }
    }
    // 两个槽都发不出去 = 没有 GUI 礼物。
    Err(GuiError::WmAbsent)
}

/// 单调时钟；读失败按 0（deadline 即刻到期 = fail-fast，与现役应用同口径）。
pub fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        return 0;
    }
    t
}

/// 墙钟（`CLOCK_REALTIME`，纳秒）；读失败按 0——调用方自定回退值。
pub fn realtime_ns() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_REALTIME, &mut t) != 0 {
        return 0;
    }
    t
}

/// 单向宿主通知的发送半程（不等应答）：满队等 WRITABLE 到 1s 帽；其他错打诊断行。
fn host_send_on(hi: Handle, req: &[u8], what: &'static str) -> bool {
    if hi == 0 {
        return false;
    }
    let deadline = now() + 1_000_000_000;
    loop {
        let s = berry_channel_send(hi, req.as_ptr(), req.len(), core::ptr::null(), 0);
        if s == 0 {
            return true;
        }
        if s != BERRY_ERR_BUSY {
            eprintln!("gui: {what} send st={s}");
            return false;
        }
        if now() >= deadline {
            eprintln!("gui: {what} busy");
            return false;
        }
        let mut obs = 0u64;
        let _ = berry_object_wait_one(hi, SIGNAL_WRITABLE, deadline, &mut obs);
    }
}

/// 系统字库字节（拉起方映射进本进程的私有字库）。
pub fn font_bytes() -> Option<&'static [u8]> {
    berry_libc::io::system_font_bytes()
}

/// 系统共享只读资产包（Sans / Mono / Serif 矢量字库与系统符号包）。
pub fn system_assets() -> berry_libc::io::SystemAssets {
    berry_libc::io::system_assets()
}

/// 系统等宽矢量字库字节（来自 `BRYAST01` 资产目录；缺席返 `None`）。
pub fn mono_font_bytes() -> Option<&'static [u8]> {
    berry_libc::io::system_mono_font_bytes()
}

/// 系统符号包字节（与字库同一枚只读 VMO）。
pub fn symbol_pack() -> Option<&'static [u8]> {
    berry_libc::io::system_symbol_pack()
}

/// 系统栏墨色位域（位域映射单源在 `AppWin::bar_ink_bits`；`light_ink` 由界面库按页底色亮度判）。
pub fn bar_ink_bits(light_ink: bool) -> u8 {
    AppWin::bar_ink_bits(light_ink)
}

// ---------- RPC（`AppWin::RpcFn` 是无捕获函数指针：错误经静态槽回传，应答置空） ----------

static RPC_ERR: AtomicU8 = AtomicU8::new(RPC_OK);


fn rpc(
    ch: Handle,
    req: &[u8],
    attach: &[Handle],
    rep: &mut [u8; 256],
    rhs: &mut [Handle; 8],
) -> (usize, usize) {
    match rpc_round(ch, req, attach, rep, rhs) {
        Ok(v) => v,
        Err(e) => {
            RPC_ERR.store(e, Ordering::Relaxed);
            (0, 0)
        }
    }
}

fn take_rpc_err() -> Result<(), GuiError> {
    match RPC_ERR.swap(RPC_OK, Ordering::Relaxed) {
        RPC_OK => Ok(()),
        e => Err(GuiError::Rpc(e)),
    }
}

/// 发送半程：`-EBUSY` 等 WRITABLE 重臂（单趟帽 [`RPC_CAP_NS`]）。
fn rpc_send_round(ch: Handle, req: &[u8], attach: &[Handle]) -> Result<(), u8> {
    let (hptr, hn) = if attach.is_empty() {
        (core::ptr::null(), 0)
    } else {
        (attach.as_ptr(), attach.len())
    };
    let mut deadline = 0u64;
    loop {
        let s = berry_channel_send(ch, req.as_ptr(), req.len(), hptr, hn);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            return Err(s as u8);
        }
        if deadline == 0 {
            deadline = now() + RPC_CAP_NS;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ch, SIGNAL_WRITABLE, deadline, &mut obs) != 0 {
            return Err(RPC_ERR_TIMEOUT);
        }
        deadline = 0;
    }
    Ok(())
}

/// 收半程：空队 `-EAGAIN` 等 READABLE（单趟帽 [`RPC_CAP_NS`]）；空应答即错。
fn rpc_recv_round(
    ch: Handle,
    rep: &mut [u8; 256],
    rhs: &mut [Handle; 8],
) -> Result<(usize, usize), u8> {
    loop {
        let mut nb = rep.len();
        let mut nh = rhs.len();
        let s = berry_channel_recv(ch, rep.as_mut_ptr(), &mut nb, rhs.as_mut_ptr(), &mut nh);
        if s == 0 {
            if nb == 0 {
                return Err(RPC_ERR_EMPTY);
            }
            return Ok((nb, nh));
        }
        if s != BERRY_ERR_AGAIN {
            return Err(s as u8);
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ch, SIGNAL_READABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
            return Err(RPC_ERR_TIMEOUT);
        }
    }
}

/// 严格串行 RPC 单趟 = 发送半程 + 收半程。
fn rpc_round(
    ch: Handle,
    req: &[u8],
    attach: &[Handle],
    rep: &mut [u8; 256],
    rhs: &mut [Handle; 8],
) -> Result<(usize, usize), u8> {
    rpc_send_round(ch, req, attach)?;
    rpc_recv_round(ch, rep, rhs)
}

/// `ST_BUSY` 步进：100ms 让出 CPU，总帽 [`BUSY_RETRY_CAP_NS`]（`cap_dl` = 调用点局部帽位，0 = 首次起算）。
pub fn busy_step(what: &'static str, cap_dl: &mut u64) -> Result<(), GuiError> {
    if *cap_dl == 0 {
        *cap_dl = now() + BUSY_RETRY_CAP_NS;
        eprintln!("gui: {what}");
    }
    if now() >= *cap_dl {
        return Err(GuiError::BusyCap(what));
    }
    if berry_thread_sleep(now() + BUSY_RETRY_STEP_NS) != 0 {
        return Err(GuiError::Sleep);
    }
    Ok(())
}

fn close_handles(rhs: &[Handle]) -> Result<(), GuiError> {
    for h in rhs {
        if berry_handle_close(*h) != 0 {
            return Err(GuiError::HandleClose);
        }
    }
    Ok(())
}

/// 屏幕坐标矩形数组（`Submit` 的 damage 载体）；应用不命名 wire 层的矩形与上限常量。
pub fn zero_screen_rects() -> [gp::Rect; gp::DAMAGE_MAX] {
    [zero_rect(); gp::DAMAGE_MAX]
}

fn zero_rect() -> gp::Rect {
    gp::Rect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    }
}

struct InputPort {
    hi: Handle,
    pending: bool,
    buf: [u8; gp::INPUT_REP_MAX],
    hs: [Handle; 8],
}

impl InputPort {
    /// 挂一轮 `INPUT_POLL`；其余错 = 输入面失效（返回 false，调用方置空静态页续活）。
    fn arm(&mut self) -> bool {
        let mut req = [0u8; 4];
        let n = gp::encode_input_poll_req(&mut req, gp::INPUT_EVENTS_MAX as u8);
        let mut deadline = 0u64;
        loop {
            let s = berry_channel_send(self.hi, req.as_ptr(), n, core::ptr::null(), 0);
            if s == 0 {
                return true;
            }
            if s != BERRY_ERR_BUSY {
                eprintln!("gui: input send err={s}");
                return false;
            }
            if deadline == 0 {
                deadline = now() + 10_000_000_000;
            }
            let mut obs = 0u64;
            if berry_object_wait_one(self.hi, SIGNAL_WRITABLE, deadline, &mut obs) != 0 {
                eprintln!("gui: input send wait timeout");
                return false;
            }
            deadline = 0;
        }
    }
}

/// GUI 会话：窗、帧、输入与信用环状态的唯一持有者。
pub struct Gui {
    hw: Handle,
    win: AppWin,
    vmo: Handle,
    fb: &'static mut [u8],
    stride: usize,
    wm_version: u8,
    seq: PresentSeq,
    input: InputPort,
    req: [u8; 256],
    rep: [u8; 256],
    rhs: [Handle; 8],
}

impl Gui {
    /// 一站开窗：WM GETINFO → 铺到边建窗 → present GETINFO 校验 → 跨代清账 → 帧 VMO 三连与映射
    /// → 输入面发现。`ink` = 系统栏墨色位域（按页底色亮度报深墨）。
    pub fn open_edge_to_edge(ink: u8) -> Result<Self, GuiError> {
        let mut req = [0u8; 256];
        let mut rep = [0u8; 256];
        let mut rhs = [0 as Handle; 8];
        let (hw, info) = wm_channel_getinfo(&mut req, &mut rep, &mut rhs)?;
        let win = match AppWin::create_edge_to_edge(hw, info.disp_w, info.disp_h, now(), rpc, ink) {
            Ok(w) => w,
            Err(e) => return Err(GuiError::Create(e.as_str())),
        };

        let m = match gp::encode_present_req(&mut req, &gp::PresentReq::Getinfo) {
            Some(m) => m,
            None => return Err(GuiError::Encode("present getinfo encode")),
        };
        let (n, _) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
        take_rpc_err()?;
        let pinfo = match gp::parse_getinfo_rep(&rep[..n]) {
            Some(i) => i,
            None => return Err(GuiError::PresentGetinfo),
        };
        if pinfo.version_present != gp::VER_PRESENT
            || pinfo.format_bits & gp::FMT_XRGB8888 == 0
            || pinfo.max_credits != gp::CREDITS_MAX
        {
            return Err(GuiError::PresentGetinfo);
        }
        {
            let (wd, ht) = win.disp();
            if pinfo.display_w != wd as u32 || pinfo.display_h != ht as u32 {
                return Err(GuiError::DispMismatch);
            }
        }

        // 跨代清账：前代实例的孤儿别名全量排空（ST_BUSY 步进——拉起时 launcher 常有在途事务）。
        let m = match gp::encode_present_req(&mut req, &gp::PresentReq::ReleaseWait) {
            Some(m) => m,
            None => return Err(GuiError::Encode("release encode")),
        };
        let mut busy_dl = 0u64;
        let (n, nh) = loop {
            let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
            take_rpc_err()?;
            if gp::parse_release_rep(&rep[..n]).is_some() || !(n == 1 && rep[0] == gp::ST_BUSY) {
                break (n, nh);
            }
            busy_step("boot release busy（present 单飞让位重试）", &mut busy_dl)?;
        };
        if gp::parse_release_rep(&rep[..n]).is_none() {
            return Err(GuiError::ReleaseBoot);
        }
        close_handles(&rhs[..nh])?;

        // 帧 VMO 三连：行距 = w*4（tight），长度页取整；映射到固定地址。
        let (w, h) = (pinfo.display_w as usize, pinfo.display_h as usize);
        let stride = w.checked_mul(4).ok_or(GuiError::Vmo("stride overflow"))?;
        let frame_bytes = stride.checked_mul(h).ok_or(GuiError::Vmo("frame overflow"))?;
        let len = frame_bytes
            .checked_add(0xFFF)
            .map(|v| v & !0xFFF)
            .ok_or(GuiError::Vmo("page round overflow"))?;
        let mut vmo: Handle = 0;
        if berry_vmo_create(len as u64, 0, &mut vmo) != 0 || vmo == 0 {
            return Err(GuiError::Vmo("vmo create"));
        }
        if berry_vmo_commit(vmo, 0, len as u64) != 0 {
            return Err(GuiError::Vmo("vmo commit"));
        }
        let hv = berry_libc::io::self_vmar_h();
        if hv == 0 {
            return Err(GuiError::VmarAbsent);
        }
        let mut va = FRAME_VA;
        if berry_vmar_map(hv, 0, vmo, 0, &mut va, len, RIGHT_READ | RIGHT_WRITE) != 0 || va != FRAME_VA {
            return Err(GuiError::Vmo("vmar map"));
        }
        let fb_off = win.fb_offset(stride);
        // SAFETY: [FRAME_VA + fb_off, FRAME_VA + len) 刚由 vmar_map 落位且整段已 commit；
        // 会话不实现 Drop，帧缓冲随进程终身——与现役应用「run 永不返回」同语义。
        let fb: &'static mut [u8] = unsafe {
            core::slice::from_raw_parts_mut((va + fb_off) as *mut u8, len - fb_off)
        };
        Ok(Gui {
            hw,
            win,
            vmo,
            fb,
            stride,
            wm_version: info.version_wm,
            seq: PresentSeq::new(),
            input: InputPort {
                hi: berry_libc::io::input_h(),
                pending: false,
                buf: [0; gp::INPUT_REP_MAX],
                hs: [0; 8],
            },
            req,
            rep,
            rhs,
        })
    }

    // ---------- 窗几何与样式（窗内坐标 / vp / 密度 / 安全区：跨代不变量） ----------

    pub fn wid(&self) -> u16 {
        self.win.wid()
    }

    /// WM 协议版本（建窗时读得；诊断面）。
    pub fn wm_version(&self) -> u8 {
        self.wm_version
    }

    /// 显示尺寸的有理数密度（单源 `berry-guiproto::display_spec`）——「密度 ≥ 2」等显示档位
    /// 判据由应用在此不变量上表达，桥不给二值档位开口子（设计第七节 R2）。
    pub fn display_density(&self) -> gp::Density {
        let (w, h) = self.win.disp();
        gp::density(w as u32, h as u32)
    }

    /// 显示档位（大档 / 紧凑档；按显示尺寸判，字体档与紧凑几何用）。
    pub fn big_tier(&self) -> bool {
        self.win.big_tier()
    }

    /// 有效矩形 `(x, y, w, h)`（整屏坐标系；应用在其内排版与命中）。
    pub fn eff(&self) -> Geom {
        self.win.eff()
    }

    pub fn disp(&self) -> (u16, u16) {
        self.win.disp()
    }

    /// 视口 = 窗的有效矩形尺寸（裁决 S4）。
    pub fn viewport(&self) -> (u32, u32) {
        self.win.viewport()
    }

    pub fn insets(&self) -> gp::WmInsets {
        self.win.insets()
    }

    pub fn take_insets(&mut self) -> Option<gp::WmInsets> {
        self.win.take_insets()
    }

    pub fn density(&self) -> gp::Density {
        self.win.density()
    }

    pub fn style(&self) -> gp::WmStyle {
        self.win.style()
    }

    /// 整帧 damage 用的窗矩形（屏幕坐标）。
    pub fn full_rect(&self) -> gp::Rect {
        self.win.full_rect()
    }

    /// 运行期改系统栏墨色（主题切换）；返回新墨色位域，失败为 `None`。
    pub fn set_bar_style(&mut self, ink: u8) -> Option<u8> {
        let r = self.win.set_bar_style(self.hw, rpc, ink);
        let _ = take_rpc_err();
        r
    }

    /// 运行期提交界面样式（密度 / 圆角 / 字号比例，随 `Poll::Style` 回读）；失败为 `None`。
    pub fn set_style(&mut self, style: &gp::WmStyle) -> Option<u8> {
        let r = self.win.set_style(self.hw, rpc, style);
        let _ = take_rpc_err();
        r
    }

    /// 宿主通知：语言 / 地区 / 时区变化报给启动器（与 `INPUT_POLL` 同通道——输入面在席才发；
    /// 单向、不等应答，1s BUSY 帽）。
    pub fn host_notify_locale(&mut self, v: &gp::HostLocaleNotify) -> bool {
        let mut req = [0u8; gp::HOST_LOCALE_NOTIFY_LEN];
        let n = gp::encode_host_locale_notify_req(&mut req, v);
        host_send_on(self.input.hi, &req[..n], "locale notify")
    }

    /// 宿主通知：最近任务样式档（值 0 / 1）报给启动器，通道与纪律同上。
    pub fn host_notify_recents(&mut self, style: u8) -> bool {
        let mut req = [0u8; 4];
        let n = gp::encode_host_notify_req(&mut req, gp::HOST_NOTIFY_RECENTS, style as i16);
        host_send_on(self.input.hi, &req[..n], "recents notify")
    }

    /// 窗内 damage → 屏幕坐标（整屏纹理的子视图，裁决 S4）；返回有效条数。
    pub fn to_screen(&self, src: &[gp::Rect], k: usize, out: &mut [gp::Rect]) -> usize {
        self.win.to_screen(src, k, out)
    }

    // ---------- 窗事件（RPC 已绑定） ----------

    pub fn poll(&mut self, t_now: u64) -> Result<Poll, GuiError> {
        let p = self.win.poll(self.hw, t_now, rpc);
        take_rpc_err()?;
        Ok(p)
    }

    pub fn back_handled(&self) -> bool {
        self.win.back_handled()
    }

    pub fn destroy(&mut self) {
        self.win.destroy(self.hw, rpc);
        let _ = take_rpc_err();
    }

    pub fn wait_hidden(&self, deadline_ns: u64) -> Result<(), u8> {
        self.win.wait_hidden(deadline_ns).map_err(|s| s as u8)
    }

    /// 空闲等待：WM 应答通道、在途的输入通道、窗事件通道任一可读或到期即返；超时是常态
    /// （`Ok`），其余错码以 [`GuiError::Wait`] 回传。
    pub fn wait(&self, deadline_ns: u64) -> Result<(), GuiError> {
        self.wait_with(deadline_ns, &[]).map(|_| ())
    }

    /// 空闲等待（可扩展）：除内部的 WM 应答通道、在途输入通道与窗事件通道外，把 `arms`
    /// 的句柄与信号位一并并入同一轮 `wait_many`（最多 16 路，含内部通道）。
    /// 返回最先命中的来源；到期或零截止轮询无事件返回 [`WaitSource::Timeout`]。
    pub fn wait_with(&self, deadline_ns: u64, arms: &[WaitArm]) -> Result<WaitSource, GuiError> {
        const WAIT_MAX: usize = 16;
        let mut hs = [0 as Handle; WAIT_MAX];
        let mut ss = [SIGNAL_READABLE; WAIT_MAX];
        let mut n = 1usize;
        hs[0] = self.hw;
        let mut input_slot: Option<usize> = None;
        if self.input.hi != 0 && self.input.pending {
            input_slot = Some(n);
            hs[n] = self.input.hi;
            n += 1;
        }
        let mut evt_slot: Option<usize> = None;
        if self.win.evt() != 0 {
            evt_slot = Some(n);
            hs[n] = self.win.evt();
            n += 1;
        }
        let base = n;
        for arm in arms.iter() {
            if n >= WAIT_MAX {
                break;
            }
            hs[n] = arm.handle;
            ss[n] = arm.signal;
            n += 1;
        }
        let mut idx = 0usize;
        let mut obs = 0u64;
        let wst = berry_object_wait_many(hs.as_ptr(), ss.as_ptr(), n, deadline_ns, &mut idx, &mut obs);
        if wst == BERRY_ERR_TIMEDOUT || wst == BERRY_ERR_AGAIN {
            return Ok(WaitSource::Timeout);
        }
        if wst != 0 {
            return Err(GuiError::Wait(wst as u8));
        }
        Ok(crate::gui::wait_source_for(idx, input_slot, evt_slot, base))
    }

    // ---------- 输入 ----------

    /// 输入面是否在席。
    pub fn input_alive(&self) -> bool {
        self.input.hi != 0
    }

    /// 收上一轮 `INPUT_POLL` 应答（事件逐条交回调）并挂下一轮；在途返回 [`InputPoll::Pending`]。
    pub fn poll_input(&mut self, mut on_item: impl FnMut(InputItem)) -> InputPoll {
        let mut st = InputPoll::Pending;
        if self.input.hi == 0 {
            return InputPoll::NotArmed;
        }
        if self.input.pending {
            let hi = self.input.hi;
            let mut nb = self.input.buf.len();
            let mut nh = self.input.hs.len();
            let s = berry_channel_recv(
                hi,
                self.input.buf.as_mut_ptr(),
                &mut nb,
                self.input.hs.as_mut_ptr(),
                &mut nh,
            );
            if s == 0 {
                self.input.pending = false;
                if close_handles(&self.input.hs[..nh]).is_err() {
                    self.input.hi = 0;
                    return InputPoll::CloseFailed;
                }
                st = match gp::parse_input_events_rep(&self.input.buf[..nb]) {
                    Some(Ok(view)) => {
                        for i in 0..view.count() {
                            if let Some(ev) = view.event(i) {
                                on_item(classify_event(
                                    ev.device_id,
                                    ev.phase,
                                    ev.pointer_id,
                                    ev.x,
                                    ev.y,
                                    ev.timestamp_ns,
                                    ev.buttons,
                                    ev.pressure,
                                ));
                            }
                        }
                        InputPoll::Events
                    }
                    Some(Err(gp::ST_EAGAIN)) => InputPoll::Again,
                    Some(Err(other)) => InputPoll::Status(other),
                    None => InputPoll::BadLen(nb),
                };
            } else if s != BERRY_ERR_AGAIN {
                self.input.hi = 0;
                self.input.pending = false;
                return InputPoll::Dead;
            } else {
                return InputPoll::Pending;
            }
        }
        if self.input.hi != 0 && !self.input.pending {
            if self.input.arm() {
                self.input.pending = true;
            } else {
                self.input.hi = 0;
            }
        }
        st
    }

    // ---------- 帧 ----------

    /// 帧纹理对：`TextureDesc` 罩住窗矩形（行距已在内部算好）+ 自窗原点起的整片帧缓冲。
    pub fn frame_texture(&mut self) -> Result<(TextureDesc, &mut [u8]), GuiError> {
        let (vw, vh) = self.win.viewport();
        let desc = match TextureDesc::new(vw as usize, vh as usize, self.stride, TextureFormat::Rgbx)
        {
            Ok(d) => d,
            Err(_) => return Err(GuiError::Vmo("texture desc")),
        };
        Ok((desc, &mut *self.fb))
    }

    /// 窗内像素直写视图（自绘 Canvas / 相机取景器 / 游戏）：按行写 XRGB8888，
    /// 写完后用 [`UiSession::present_direct`] 或 [`Gui::submit`] 提交。
    pub fn frame_view(&mut self) -> Result<crate::gui::FrameView<'_>, GuiError> {
        let (vw, vh) = self.win.viewport();
        let stride = self.stride;
        crate::gui::FrameView::new(&mut *self.fb, vw as usize, vh as usize, stride, 0)
            .ok_or(GuiError::Vmo("frame view"))
    }

    /// `Submit`：整帧（`k == 0`）用窗矩形一条；随行帧 VMO 别名，`ST_BUSY` 步进；返回帧令牌。
    pub fn submit(
        &mut self,
        screen_rects: &[gp::Rect],
        k: usize,
        rate_hint_hz: u8,
        target_present_ns: u64,
    ) -> Result<u32, GuiError> {
        let buffer_id = self.seq.begin_submit()?;
        let mut rects = [zero_rect(); gp::DAMAGE_MAX];
        let k = if k == 0 {
            rects[0] = self.win.full_rect();
            1
        } else {
            let n = k.min(rects.len()).min(screen_rects.len());
            rects[..n].copy_from_slice(&screen_rects[..n]);
            n
        };
        let surface_id = self.win.surface_id();
        let m = match gp::encode_present_req(
            &mut self.req,
            &gp::PresentReq::Submit {
                surface_id,
                buffer_id,
                flags: 0,
                rate_hint: rate_hint_hz,
                target_present_ns,
                rects,
                rect_count: k,
            },
        ) {
            Some(m) => m,
            None => return Err(GuiError::Encode("submit encode")),
        };
        let mut busy_dl = 0u64;
        let token = loop {
            let mut alias: Handle = 0;
            if berry_handle_duplicate(self.vmo, berry_appwin::FRAME_ALIAS_RIGHTS, &mut alias) != 0
                || alias == 0
            {
                return Err(GuiError::Vmo("dup alias"));
            }
            let (n, _) = rpc(self.hw, &self.req[..m], &[alias], &mut self.rep, &mut self.rhs);
            take_rpc_err()?;
            if let Some(t) = gp::parse_submit_ack(&self.rep[..n]) {
                break t;
            }
            if n == 1 && self.rep[0] == gp::ST_BUSY {
                busy_step("submit busy（present 单飞让位重试）", &mut busy_dl)?;
                continue;
            }
            return Err(GuiError::Submit(self.rep[0]));
        };
        self.seq.submit_acked(token)?;
        Ok(token)
    }

    /// `FrameCallback`：等这一帧的呈现回执；非 `FRAME_PRESENTED` 即错。
    pub fn frame_callback(&mut self, token: u32) -> Result<FrameDone, GuiError> {
        self.begin_frame_callback(token)?;
        self.wait_frame_callback(token)
    }

    /// 等已经由 [`Gui::begin_frame_callback`] 发出的 `FrameCallback` 回执
    /// （`ST_BUSY` 时重发请求）；非 `FRAME_PRESENTED` 即错。
    pub fn wait_frame_callback(&mut self, token: u32) -> Result<FrameDone, GuiError> {
        let mut busy_dl = 0u64;
        let mut recv_dl = 0u64;
        loop {
            match self.poll_frame_done()? {
                FramePoll::Done(d) => return Ok(d),
                FramePoll::Busy => {
                    busy_step("frame callback busy（present 单飞让位重试）", &mut busy_dl)?;
                    self.begin_frame_callback(token)?;
                    recv_dl = 0;
                }
                FramePoll::Pending => {
                    if recv_dl == 0 {
                        recv_dl = now() + RPC_CAP_NS;
                    }
                    let mut obs = 0u64;
                    let wst = berry_object_wait_one(self.hw, SIGNAL_READABLE, recv_dl, &mut obs);
                    if wst == BERRY_ERR_TIMEDOUT {
                        return Err(GuiError::Rpc(RPC_ERR_TIMEOUT));
                    }
                    if wst != 0 {
                        return Err(GuiError::Rpc(wst as u8));
                    }
                    recv_dl = 0;
                }
                FramePoll::Bad(st) => return Err(GuiError::FrameDone(st)),
            }
        }
    }

    /// 发出 `FrameCallback` 请求（非阻塞等待回执；`-EBUSY` 满队自等 WRITABLE）。
    /// 分步呈现用：常规应用直接用 [`Gui::frame_callback`]。
    pub fn begin_frame_callback(&mut self, token: u32) -> Result<(), GuiError> {
        let m = match gp::encode_present_req(
            &mut self.req,
            &gp::PresentReq::FrameCallback { frame_token: token },
        ) {
            Some(m) => m,
            None => return Err(GuiError::Encode("frame callback encode")),
        };
        rpc_send_round(self.hw, &self.req[..m], &[]).map_err(GuiError::Rpc)
    }

    /// 非阻塞收一帧 `FrameCallback` 回执：`Done` 即校验 `FRAME_PRESENTED` 并推进相位。
    pub fn poll_frame_done(&mut self) -> Result<FramePoll, GuiError> {
        let mut nb = self.rep.len();
        let mut nh = self.rhs.len();
        let s = berry_channel_recv(
            self.hw,
            self.rep.as_mut_ptr(),
            &mut nb,
            self.rhs.as_mut_ptr(),
            &mut nh,
        );
        if s == BERRY_ERR_AGAIN {
            return Ok(FramePoll::Pending);
        }
        if s != 0 {
            return Err(GuiError::Rpc(s as u8));
        }
        if nb == 0 {
            return Err(GuiError::Rpc(RPC_ERR_EMPTY));
        }
        if let Some(done) = gp::parse_frame_done_rep(&self.rep[..nb]) {
            let _ = close_handles(&self.rhs[..nh]);
            if done.status != gp::FRAME_PRESENTED {
                return Err(GuiError::NotPresented(done.status));
            }
            self.seq.frame_done(done.credits)?;
            return Ok(FramePoll::Done(FrameDone {
                status: done.status,
                credits: done.credits,
                present_seq: done.present_seq,
                presented_ns: done.presented_ns,
            }));
        }
        let _ = close_handles(&self.rhs[..nh]);
        if nb == 1 && self.rep[0] == gp::ST_BUSY {
            Ok(FramePoll::Busy)
        } else {
            Ok(FramePoll::Bad(self.rep[0]))
        }
    }

    /// `ReleaseWait`：归还别名即关（在途 ≤ 1 的结构性背压），相位回 `Idle`。
    pub fn release(&mut self) -> Result<(), GuiError> {
        let m = match gp::encode_present_req(&mut self.req, &gp::PresentReq::ReleaseWait) {
            Some(m) => m,
            None => return Err(GuiError::Encode("release encode")),
        };
        let mut busy_dl = 0u64;
        let (n, nh) = loop {
            let (n, nh) = rpc(self.hw, &self.req[..m], &[], &mut self.rep, &mut self.rhs);
            take_rpc_err()?;
            if gp::parse_release_rep(&self.rep[..n]).is_some()
                || !(n == 1 && self.rep[0] == gp::ST_BUSY)
            {
                break (n, nh);
            }
            busy_step("release busy（present 单飞让位重试）", &mut busy_dl)?;
        };
        let rel = match gp::parse_release_rep(&self.rep[..n]) {
            Some(r) => r,
            None => return Err(GuiError::Release("release rep bad")),
        };
        if rel.count != 0 && nh != rel.count {
            return Err(GuiError::Release("release count mismatch"));
        }
        close_handles(&self.rhs[..nh])?;
        self.seq.released()?;
        Ok(())
    }

    /// 帧率投票：票面变化才发。
    pub fn vote(&mut self, hint: VoteHint) -> Result<(), GuiError> {
        let m = match gp::encode_present_req(
            &mut self.req,
            &gp::PresentReq::Vote {
                sticky: hint.sticky,
                scene: hint.scene,
                min_hz: hint.min_hz,
                max_hz: hint.max_hz,
                preferred_hz: hint.preferred_hz,
            },
        ) {
            Some(m) => m,
            None => return Err(GuiError::Encode("vote encode")),
        };
        let (n, _) = rpc(self.hw, &self.req[..m], &[], &mut self.rep, &mut self.rhs);
        take_rpc_err()?;
        match gp::parse_status_rep(&self.rep[..n]) {
            Some(gp::ST_OK) => Ok(()),
            Some(st) => Err(GuiError::Vote(st)),
            None => Err(GuiError::Vote(0)),
        }
    }

    /// 当前送帧相位（诊断面；相位迁移由三步方法内部执法）。
    pub fn phase(&self) -> crate::gui::Phase {
        self.seq.phase()
    }
}

/// 开箱即用的 GUI 会话（原子化可配置）：
///
/// `UiSession::open(AppConfig::new("app"))` 一行完成过去每个图形应用都要手抄的全部仪式——
/// 建窗、`UiMain` 堆初始化、系统共享矢量字库（Sans / Mono / Serif + 缺字自动回落）与
/// 符号包装配、安全区 / 样式 / 密度同步、字形存储区与落笔暂存区、vsync 起振。
/// 常规应用随后只需 `ui` 建树 + `render_and_present`；高级应用仍可随时取 `split_mut`
/// 的底层 [`Gui`] / [`UiMain`]、用 [`Self::begin_present`] 分步交错事件，或
/// [`Self::frame_view`] 直接写像素。
pub struct UiSession {
    gui: Gui,
    ui: &'static mut UiMain,
    cfg: AppConfig,
    glyph_scratch: &'static mut [GlyphPos],
    text_bytes: &'static mut [u8],
    text_records: &'static mut [MaskRef],
    last_vote: Option<VoteHint>,
    presented: u64,
    force_full: bool,
    parked: bool,
    text_fb: u64,
    insets_dirty: bool,
}

impl UiSession {
    /// 开箱建会话：窗、界面树、系统字体与符号包、安全区与样式、字形暂存区一次落定。
    pub fn open(cfg: AppConfig) -> Result<Self, GuiError> {
        let ink = AppWin::bar_ink_bits(cfg.light_bar_ink);
        let gui = Gui::open_edge_to_edge(ink)?;
        let (vw, vh) = gui.viewport();
        let ui: &'static mut UiMain = new_ui_main(vw, vh);
        static TEXT_METRICS: berry_ui::ProportionalTextMetrics = berry_ui::ProportionalTextMetrics;
        ui.set_text_metrics(&TEXT_METRICS);

        // —— 系统共享矢量字库开箱装配（Sans=0 / Mono=1 / Serif=2，多脸自动回落） ——
        let assets = berry_libc::io::system_assets();
        if cfg.font_policy == FontPolicy::System {
            let sans = cfg.primary_font.or(assets.sans);
            if let Some(bytes) = sans {
                let ok = berry_ui::vector::install_system(
                    ui,
                    bytes,
                    assets.mono,
                    assets.serif,
                    cfg.custom_fonts,
                    0,
                );
                if ok {
                    eprintln!("{}: vector font ok bytes={}", cfg.tag, bytes.len());
                } else {
                    eprintln!("{}: vector font bad", cfg.tag);
                }
            }
        }
        if cfg.symbols {
            if let Some(pack) = assets.symbols {
                let _ = ui.set_symbol_pack(pack);
            }
        }
        if cfg.font_family != berry_ui::tokens::FontFamily::Sans {
            let _ = ui.set_font_family(cfg.font_family);
        }

        // —— 界面样式 / 安全区 / 手指闲散（开箱即对齐系统真值） ——
        let style = gui.style();
        if cfg.auto_style {
            let _ = ui.apply_style(&style);
        } else {
            ui.set_radius_scale(style.radius_permille);
        }
        if cfg.auto_insets {
            ui.set_insets(gui.insets().into());
        }
        let slop = cfg
            .drag_slop_px
            .unwrap_or_else(|| berry_ui::drag_slop_px_for(gui.big_tier()));
        ui.set_drag_slop_px(slop);

        // —— 字形存储区 / 落笔清单 / 字形暂存区 ——
        let text_bytes = text_arena().unwrap_or(&mut []);
        let text_records = berry_ui::vector::records();
        let scratch_n = cfg.glyph_scratch.max(1);
        let glyph_scratch: &'static mut [GlyphPos] =
            Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; scratch_n].into_boxed_slice());

        if cfg.vsync_ns != 0 {
            ui.set_vsync(cfg.vsync_ns, 0);
        }
        ui.wake(now());

        Ok(Self {
            gui,
            ui,
            cfg,
            glyph_scratch,
            text_bytes,
            text_records,
            last_vote: None,
            presented: 0,
            force_full: false,
            parked: false,
            text_fb: 0,
            insets_dirty: false,
        })
    }

    /// 界面树（`&mut`）。
    pub fn ui(&mut self) -> &mut UiMain {
        &mut *self.ui
    }

    /// 界面树（只读）。
    pub fn ui_ref(&self) -> &UiMain {
        &*self.ui
    }

    /// 底层窗口/呈现会话（`&mut`）。
    pub fn gui(&mut self) -> &mut Gui {
        &mut self.gui
    }

    /// 底层窗口/呈现会话（只读）。
    pub fn gui_ref(&self) -> &Gui {
        &self.gui
    }

    /// 一次性拆出 `(&mut Gui, &mut UiMain)`——自定义输入分发 / 直写像素 / 底层步进用。
    pub fn split_mut(&mut self) -> (&mut Gui, &mut UiMain) {
        (&mut self.gui, &mut *self.ui)
    }

    pub fn config(&self) -> &AppConfig {
        &self.cfg
    }

    pub fn viewport(&self) -> (u32, u32) {
        self.gui.viewport()
    }

    pub fn big_tier(&self) -> bool {
        self.gui.big_tier()
    }

    pub fn is_parked(&self) -> bool {
        self.parked
    }

    /// 已经完成呈现闭环的帧数（首帧后 == 1）。
    pub fn presented_count(&self) -> u64 {
        self.presented
    }

    /// 通知引擎起振。
    pub fn wake(&mut self, t_now: u64) {
        self.ui.wake_deferred(t_now);
    }

    /// 改整帧清屏底色（主题换档等运行期场景；下一次整帧提交生效）。
    pub fn set_clear_color(&mut self, r: u8, g: u8, b: u8) {
        self.cfg.clear_color = (r, g, b);
    }

    /// 空闲等待（等价 `Gui::wait`）。
    pub fn wait(&self, deadline_ns: u64) -> Result<(), GuiError> {
        self.gui.wait(deadline_ns)
    }

    /// 收起期等待（属主事件通道 / 表变更 / 兜底拍）。
    pub fn wait_hidden(&self, deadline_ns: u64) -> Result<(), u8> {
        self.gui.wait_hidden(deadline_ns)
    }

    /// 本轮 `poll_window` 是否更新过系统安全区（消费后清零）。需要按新安全区重算页内布局
    /// （如顶留白）的应用在 `Poll::Alive` / `Poll::Shown` 后查它。
    pub fn take_insets_changed(&mut self) -> bool {
        core::mem::replace(&mut self.insets_dirty, false)
    }

    /// 自动接管系统安全区：交给界面库并记「变了」。
    fn take_insets_if_due(&mut self) {
        if !self.cfg.auto_insets {
            return;
        }
        if let Some(ins) = self.gui.take_insets() {
            let next: berry_ui::Insets = ins.into();
            if next != self.ui.insets() {
                self.insets_dirty = true;
            }
            self.ui.set_insets(next);
            self.ui.wake(now());
        }
    }

    /// 轮询窗事件并自动维护安全区、样式与收起/露出状态：
    /// `Alive` 且安全区更新 → 自动 `ui.set_insets` + wake；`Hidden` → 停帧；`Shown` → 标整帧；
    /// `Style` → `auto_style` 时 `ui.apply_style`（否则同步圆角系数）。返回原事件供应用处理退出等。
    pub fn poll_window(&mut self, t_now: u64) -> Result<Poll, GuiError> {
        let p = self.gui.poll(t_now)?;
        match p {
            Poll::Alive => {
                self.take_insets_if_due();
            }
            Poll::Hidden => {
                self.parked = true;
            }
            Poll::Shown => {
                self.take_insets_if_due();
                self.parked = false;
                self.force_full = true;
                let _ = self.ui.drain_damage();
                self.ui.wake(now());
            }
            Poll::Style(style) => {
                if self.cfg.auto_style {
                    let _ = self.ui.apply_style(&style);
                } else if self.cfg.follow_radius {
                    self.ui.set_radius_scale(style.radius_permille);
                }
            }
            _ => {}
        }
        Ok(p)
    }

    /// 收一轮输入：指针帧先自动推进 `UiMain` 输入环，再把每条已分类事件（指针 / 键盘）
    /// 交给 `on_item(&mut UiMain, item)` 做应用侧消费（键盘输入框 `key_input`、轻触追踪等）。
    pub fn pump_input(&mut self, mut on_item: impl FnMut(&mut UiMain, InputItem)) -> InputPoll {
        let tag = self.cfg.tag;
        let mut pointer_err = None;
        let Self { gui, ui, .. } = self;
        let st = gui.poll_input(|item| {
            if let InputItem::Pointer { phase, pointer_id, x, y, ts_ns, buttons, pressure } = item {
                let pe = berry_ui::hit::PtrEvent::from_wire(
                    phase, pointer_id, x, y, ts_ns, buttons, pressure,
                );
                if let Err(e) = ui.push_pointer(pe) {
                    pointer_err = Some(e);
                }
            }
            on_item(&mut **ui, item);
        });
        if let Some(e) = pointer_err {
            eprintln!("{tag}: input push err={e:?}");
        }
        st
    }

    /// 空闲等待（可扩展）：自动带上 WM / 输入 / 窗事件通道，并并入 `arms` 的外部句柄。
    pub fn wait_with(&self, deadline_ns: u64, arms: &[WaitArm]) -> Result<WaitSource, GuiError> {
        self.gui.wait_with(deadline_ns, arms)
    }

    /// 默认空闲截止时刻：`min(ui.next_wakeup(), now + cap_ns)`；收起期取检查周期。
    pub fn next_deadline(&self, cap_ns: u64) -> u64 {
        let t = now();
        let cap = t + cap_ns;
        if self.parked {
            (t + CHECK_PERIOD_NS).min(cap)
        } else {
            self.ui.next_wakeup().map_or(cap, |w| w.min(cap))
        }
    }

    /// 渲染并推进到 SUBMIT 完成、`FRAME_CALLBACK` 已发出；返回 `None` = 本轮无损伤或窗被收起。
    /// 需要在等回执期间继续收割子进程 / 键盘的应用用本函数 + [`Self::poll_frame_done`] +
    /// [`Self::finish_present`] 自己交错；常规应用直接用 [`Self::render_and_present`]。
    pub fn begin_present(
        &mut self,
        t_now: u64,
        pass: FramePass,
    ) -> Result<Option<BeginPresent>, GuiError> {
        let mut enc = CommandEncoder::new();
        let out = {
            let scratch: &mut [GlyphPos] = &mut *self.glyph_scratch;
            let text_bytes: &mut [u8] = &mut *self.text_bytes;
            let text_records: &mut [MaskRef] = &mut *self.text_records;
            self.ui.render_text_frame(
                t_now,
                scratch,
                berry_ui::TextScratch { bytes: text_bytes, glyphs: text_records },
                &mut enc,
            )
        };
        let fallbacks = self.ui.text_tally().fallbacks;
        if fallbacks != self.text_fb {
            self.text_fb = fallbacks;
            eprintln!("{}: text bitmap fallback n={}", self.cfg.tag, fallbacks);
        }
        if !out.drew || self.parked {
            return Ok(None);
        }
        let dmg = out.damage;
        let band = match pass {
            FramePass::ClearBand(b) if !b.is_empty() => Some(b),
            _ => None,
        };
        let full = matches!(pass, FramePass::Full)
            || self.force_full
            || self.presented == 0
            || dmg.full
            || dmg.count == 0;
        let (cr, cg, cb) = self.cfg.clear_color;
        let dl = enc.finish();
        let (desc, fb) = self.gui.frame_texture()?;
        let result = if full {
            Queue::new().submit(&dl, fb, &desc, &PassDescriptor::clear(cr, cg, cb))
        } else if let Some(b) = band {
            let rect = GfxRect::new(b.x, b.y, b.w, b.h);
            let load = LoadOp::Clear { r: cr, g: cg, b: cb };
            Queue::new().submit(
                &dl,
                fb,
                &desc,
                &PassDescriptor::new(load, StoreOp::Store, Some(rect)),
            )
        } else {
            dmg.raster_incremental(&dl, fb, &desc, false)
        };
        if result.is_err() {
            return Err(GuiError::Raster);
        }
        let mut rects = zero_screen_rects();
        let k = if full {
            0usize
        } else if let Some(b) = band {
            let one = [gp::Rect {
                x: b.x.max(0) as u32,
                y: b.y.max(0) as u32,
                w: b.w.max(0) as u32,
                h: b.h.max(0) as u32,
            }];
            self.gui.to_screen(&one, 1, &mut rects)
        } else {
            self.gui.to_screen(&dmg.rects, dmg.count as usize, &mut rects)
        };
        let token = self.gui.submit(&rects, k, out.rate_hint_hz, out.expected_present_ns)?;
        self.ui.note_submitted();
        self.gui.begin_frame_callback(token)?;
        if full {
            self.force_full = false;
        }
        Ok(Some(BeginPresent {
            token,
            full,
            rate_hint_hz: out.rate_hint_hz,
            expected_present_ns: out.expected_present_ns,
        }))
    }

    /// 非阻塞收一帧呈现回执（配合 [`Self::begin_present`] / [`Self::wait_with`] 的分步交错）。
    pub fn poll_frame_done(&mut self) -> Result<FramePoll, GuiError> {
        self.gui.poll_frame_done()
    }

    /// 重新发出 `FrameCallback`（`FramePoll::Busy` 让步重试用）。
    pub fn begin_frame_callback(&mut self, token: u32) -> Result<(), GuiError> {
        self.gui.begin_frame_callback(token)
    }

    /// 收尾一帧：记呈现回执 + `RELEASE` + 自动帧率投票。
    pub fn finish_present(&mut self, done: FrameDone) -> Result<(), GuiError> {
        let frame_seq = (self.ui.telemetry().frames() - 1) as u32;
        self.ui.note_presented(frame_seq, now(), done.status, done.credits);
        self.gui.release()?;
        self.presented += 1;
        self.vote_if_due()
    }

    /// 一步到位：渲染 → 栅格化 → SUBMIT → 等回执 → RELEASE → 帧率投票。
    pub fn render_and_present(
        &mut self,
        t_now: u64,
        pass: FramePass,
    ) -> Result<FramePresent, GuiError> {
        let Some(begun) = self.begin_present(t_now, pass)? else {
            self.vote_if_due()?;
            return Ok(FramePresent::skipped());
        };
        let done = self.gui.wait_frame_callback(begun.token)?;
        self.finish_present(done)?;
        Ok(FramePresent {
            drew: true,
            full: begun.full,
            presented: true,
            done: Some(done),
            rate_hint_hz: begun.rate_hint_hz,
        })
    }

    /// 自绘像素逃生舱：直接拿窗内 `FrameView` 写 XRGB8888（不经过界面树）。
    pub fn frame_view(&mut self) -> Result<crate::gui::FrameView<'_>, GuiError> {
        self.gui.frame_view()
    }

    /// 直接提交当前帧缓冲（调用方已通过 [`Self::frame_view`] 写像素）。
    /// `damage = None` 提交整窗；`Some(band)` 只提交该窗内矩形。
    pub fn present_direct(&mut self, damage: Option<BandRect>) -> Result<FrameDone, GuiError> {
        let mut rects = zero_screen_rects();
        let k = match damage {
            None => 0usize,
            Some(b) => {
                let one = [gp::Rect {
                    x: b.x.max(0) as u32,
                    y: b.y.max(0) as u32,
                    w: b.w.max(0) as u32,
                    h: b.h.max(0) as u32,
                }];
                self.gui.to_screen(&one, 1, &mut rects)
            }
        };
        let token = self.gui.submit(&rects, k, 60, now())?;
        let done = self.gui.frame_callback(token)?;
        self.gui.release()?;
        Ok(done)
    }

    /// 票面变化时才发帧率投票（分步呈现路径在跳过帧后也调用本函数）。
    pub fn vote_if_due(&mut self) -> Result<(), GuiError> {
        if !self.cfg.auto_vote || self.parked {
            return Ok(());
        }
        let ballot = self.ui.vote_hint();
        let hint = VoteHint {
            sticky: ballot.sticky,
            scene: ballot.scene,
            min_hz: ballot.min_hz,
            max_hz: ballot.max_hz,
            preferred_hz: ballot.preferred_hz,
        };
        if self.last_vote != Some(hint) {
            self.gui.vote(hint)?;
            self.last_vote = Some(hint);
        }
        Ok(())
    }
}
