//! berry-launcher —— GUI-8 桌面 launcher（docs/GUI-8实施设计草案-v1.0.md §4
//! 段③；前身 = gui3 前置 wiring 刀 v0 park 骨架）。
//!
//! **模块树（波3-件⑦ 起——五模块通用面抽入 berry-appshell，本 crate 只
//! 留桌面特化）**：
//!
//! - [`icons`]：appshell::icons 再导出（app 注册表 + 图标供给桥——
//!   boot 期 APP_LIST 拉取/BYI 解码/OH 资产全在 appshell）。
//! - [`layout_io`]：LAYOUT.JSN 读写三约束（缺席/坏件回默认 + 重写自愈
//!   + 写失败非致命）——文件 I/O 半程走 appshell::conf，桌面布局
//!   schema（默认装填/冒烟变体/全等比对）留本 crate。
//! - [`desktop`]：桌面静态面建树特化（OH 官方壁纸/SwipePager 四页
//!   Grid 5×4/常驻 Dock/五键导航条/波3-件⑤ TabBar 三系统页）——状态
//!   栏整条/scrim/文本叶等底座走 appshell::scene。
//! - [`frameloop`]：launcher 帧循环特化（自测状态机/点击 spawn/五键
//!   导航/时钟续摆/关机 armed/状态栏双指示灯——加载灯〔spawn 请求 →
//!   ack 常亮，延迟一拍真发保灯先行一帧〕与运行呼吸灯〔活应用窗在场
//!   1Hz 脉动，表查近似〕）——帧循环骨架（present 会话/帧 VMO/
//!   SUBMIT 链/输入泵/稳态等待）走 appshell::pump 的 HostHooks 回调。
//! - [`wallcache`]：B1 壁纸预缩放缓存（boot 一次性双线性烘进 VMO 全尺
//!   寸面，此后壁纸 Argb 平拷贝代逐帧 SmoothArgb 重算——失败自动降级）。
//! - [`inputfeed`]：输入代答路由的纯状态面（简报 S5：路由判定、窗内坐标
//!   换算、poll 驻留期限、缓冲与 feeder 表；通道收发在 frameloop）。
//!
//! 本文件保留面：wm 门控 + appshell Host 绑定（诊断前缀 "launcher"——
//! 与抽取前字节一致）+ 严格串行 RPC 消费（appshell::rpc）+ `LAUNCH v=`
//! 非标记行 + CRT0 链接种子 + 致命失败非零退出纪律（运行期 `fail` 一律
//! 交给 svcmgr 的崩溃监督一次重启帽——裁决四-d；起机门控的 park 见下）。
//!
//! **门控面（wm_cli_h()）**：
//!
//! - wm 客户端端未交付（0——rootfs 相 wmd 随 fb 探测门不被拉起 → 本
//!   程序不被拉起；亦含理论不可达兜底 = 一切无预拉 spawn/bsh 手跑）→
//!   **单行降级输出 + park**（v0 骨架形态延续，hdi_srv_h 先例；勿改成
//!   gfxdemo 的 exit(0) 形——`LAUNCH wm absent` 永不进 MARKERS，零标记
//!   扰动）。
//! - 在场（EFI 路）→ 严格串行一次 WM_GETINFO RPC（appshell::rpc 形态：
//!   send -EBUSY → WRITABLE 帽重臂；recv -EAGAIN → READABLE 帽；无
//!   attach 面——GETINFO 无随行 handle）→ parse `WmGetinfoRep` →
//!   **单行非标记日志**（`LAUNCH` 前缀 canon 零碰撞——2026-11-02 grep
//!   全树实证；无 " ok" 形 = 非 smoke 标记语义）。**原值宁报勿猜**
//!   （fmt 原值先例）：不做 gfxdemo 式断言链（那是 WM ok 标记语义面，
//!   launcher 非标记面）；parse 失败 = eprintln 诊断 + park（不留
//!   半开态）。
//!
//! **输出面**：EFI 相 launcher 输出 = `LAUNCH v=…` 非标记行（GETINFO
//! 后）+ 帧循环两标记（`LAUNCH ok` 首帧呈现 / `PAGE ok n=2` 合成
//! swipe 双翻页——字节精确，frameloop 自测产物）；icons/layout_io
//! 常态零打印（eprintln 仅失败诊断面）。
//!
//! **段④ 标记面（全部结构性门控——EFI 冻结相字节零扰动）**：
//! `LAYOUTW ok` / `LAYOUT ok n=<cells>`（数据盘根 `GUI8.SMK` **载荷恰为**
//! `BERRYOS-GUI8-SMOKE-V1\n` 才进 layout_io 冒烟往返；`fs_h()==0` 冻结相
//! 在哨兵探测之前直返）+ `CLICK ok n=1`（真实 `Msg::Click` → APP_SPAWN
//! ok 回执首例，且仅在冒烟模式）+ `launcher: click ready`（非标记状态谓词
//! 门，仅冒烟模式 + `input_h()==0` 恒不打）。哨兵在主 main **只读一次**
//! （[`layout_io::smoke_mode`]），bool 同时传入 layout 与 frameloop；缺失/
//! 错载荷 = false（fail closed）。CLICK/click ready 皆「每进程一次」——
//! 监督重启可合法重打，smoke 侧一律 grep -qF 存在性断言，禁升恰一次。
//! **正常交互 boot 仍可点击 spawn，但不打 CLICK / click ready 任一行。**

// —— 诊断行出口（先排进栈缓冲再写出）——
// 内核往用户地址拷贝时不替调用方缺页（缺叶即 -EFAULT）：`eprintln!` 把格式串字面量所在的只读页直接
// 交给 write，那一页还没被本进程碰过（按需装载：pager 供页）就整行写失败，std 以「failed printing to
// stderr」panic——启动器死、桌面起不来（2026-11-27 实抓：加了几行诊断之后 `launcher: table subscribed`
// 的字面量恰好换到冷页上，连死两次）。这里先在栈缓冲里把整行排好——格式串各段由用户态逐段拷贝
// （顺带把它们的页走热），再从栈上写出（栈页是本进程自己写热的）。行长超过缓冲的尾部截掉（诊断行
// 都在 80 字节内）；写出失败只丢这一行，不 panic（桌面常驻义务优先于一行诊断）。
/// 栈上的行缓冲（`core::fmt::Write` 的定容落地件：写满即 Err，已写的留着）。
struct LineBuf<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl core::fmt::Write for LineBuf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let k = s.len().min(self.buf.len() - self.n);
        self.buf[self.n..self.n + k].copy_from_slice(&s.as_bytes()[..k]); // 用户态逐段拷贝——把字面量的页走热
        self.n += k;
        if k < s.len() {
            return Err(core::fmt::Error);
        }
        Ok(())
    }
}

fn elog_fmt(args: core::fmt::Arguments) {
    use std::io::Write as _;
    let mut buf = [0u8; 256];
    let mut w = LineBuf { buf: &mut buf[..252], n: 0 }; // 尾部 4 字节留给截断记号与换行
    let full = core::fmt::write(&mut w, args).is_err();
    let mut n = w.n;
    if full {
        buf[n..n + 3].copy_from_slice(b"...");
        n += 3;
    }
    buf[n] = b'\n';
    let _ = std::io::stderr().write_all(&buf[..n + 1]);
}

/// 诊断行（启动器全 crate 的 stderr 出口——`eprintln!` 的冷页安全形，见 [`elog_fmt`]）。
macro_rules! elog {
    ($($arg:tt)*) => { $crate::elog_fmt(format_args!($($arg)*)) };
}

#[cfg(not(test))]
mod cbox_io;
mod desktop;
mod frameloop;
mod hinge;
mod inputfeed;
mod keynav;
mod layout_io;
mod openanim;
mod settings_io;
mod switcher;
mod syspages;
mod taskbar;
mod wallcache;

use berry_appshell as appshell;

pub use appshell::icons;

use appshell::rpc::{close_h, fail, rpc};
use berry_guiproto as gp;
#[cfg(not(test))]
use berry_libc::io::{app_cli_h, fs_h, input_h, self_proc_h, system_font_bytes, wm_cli_h};

// 宿主运行真实 UI、重排与输入代码，不拉入客体 CRT 和同名 C 符号。0 是现有
// 「未收到启动句柄」路径，不模拟成功的 RPC、文件或 VMO 操作。
#[cfg(not(test))]
use berry_libc::io as gifts;
#[cfg(test)]
mod gifts {
    use berry_sys::Handle;
    pub fn app_cli_h() -> Handle { 0 }
    pub fn fs_h() -> Handle { 0 }
    pub fn self_vmar_h() -> Handle { 0 }
    pub fn stdin_h() -> Handle { 0 }
}

/// 读内核形态（0x83/10 回执 `_rsv` 低字节）；无 auth / 老内核 / 读错 → 0（未声明——零漂移）。
#[cfg(not(test))]
fn kernel_shell_kind() -> u8 {
    let auth: Handle = unsafe { self_proc_h() };
    if auth == 0 {
        return 0;
    }
    let mut r = berry_sys::TierReceiptV1::default();
    if berry_sys::policy_tier_receipt(auth, &mut r) == 0 { r.shell_kind() } else { 0 }
}
use berry_sys::{berry_boot_event, berry_clock_read, Handle, CLOCK_REALTIME};
// 开机双模式（契约 §6.1 第 25/26 行）：进程入口投 LAUNCH_SPAWN、字库图标布局就绪投
// LAUNCH_READY（27/28 两条在 frameloop）——阶段号取 berry-telface 的号镜像（内核车道
// `berry_boot_event` 文档所指，与 berry-bootprogress::stage 同值互钉）。
use berry_telface::{STAGE_LAUNCH_READY, STAGE_LAUNCH_SPAWN};
use berry_ui::{ProportionalTextMetrics, UiMain};

/// 拉起方（svcmgr）只在生产形导出的环境变量名（开机双模式 §9、任务书 V6——与
/// svcmgr `fontgift::ENV_PROD_FORM` 同串）：在场 = 生产形，翻页自测门补「`noktest`
/// 缺席」这一臂；缺席 = ktest 形（或老 svcmgr），启动器行为零漂。
const ENV_PROD_FORM: &str = "BERRY_PROD_FORM";

/// 本进程是不是生产形（读环境变量 [`ENV_PROD_FORM`]——拉起方经 SpawnSpec.env 递入；
/// libc `getenv` 面，bsh `vars_os` 同链）。读不到一律当 ktest 形。
fn prod_form() -> bool {
    std::env::var_os(ENV_PROD_FORM).is_some()
}

/// 往开机事件环投一条阶段（0x43 投递臂 `boot_event(0, id, 0)`——契约 §6.2）。本进程
/// 由 svcmgr 经 SpawnSpec.boot_role 授予角色；返回非零一律忽略（无角色 -EACCES /
/// 老内核无 0x43 号），零新增串口行。
#[inline]
fn boot_stage_post(id: u32) {
    let _ = berry_boot_event(0, id, 0);
}

// 链接种子（fsmgr/guifbd 同款）：rlib/LTO 按需保留——无引用则 berry-libc
// 的 crt0（含 `_start`）不进链接；`#[used]` 防死码消除。
#[cfg(not(test))]
#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

/// 致命失败退出码（非零：svcmgr `ps_exit` 账与 `eco: launcher died` 行照码
/// 记；与各应用的 `EXIT_FAIL` 同值）。
const LAUNCHER_EXIT_FATAL: i32 = 70;

/// 致命失败收口（GUI 根修 D03，2026-11-27）：诊断行已由 `appshell::rpc::fail`
/// 打过，这里以非零码退出而不 park。park 形让进程常驻却不响应——svcmgr 的
/// 监督（`launcher_supervise`）只认进程终止，park 等于把致命失败藏成永久停摆
/// （实抓：呈现单飞让位到帽后时钟冻结、三键与图标全无反应）；非零退出交给监督
/// 的一次重启帽，桌面随重启实例回来。退出时在途帧留下的别名由重启实例起机期
/// 的 RELEASE_WAIT 跨代清账回收。走 libc `exit`（stdout EOF 先行）。
fn launcher_fatal_exit() -> ! {
    std::process::exit(LAUNCHER_EXIT_FATAL)
}

/// 把界面样式推进窗口管理器（`OP_WM_STYLE` 设置；值没变时 wmd 答 OK、不广播）。成不成只打一行：老 wmd
/// 不认这个 op 时本进程照按设置档排。样式不合法不发（`wm_style` 夹过值域，到不了这里）。
fn wm_style_push(hw: Handle, req: &mut [u8; 256], rep: &mut [u8; 256], rhs: &mut [Handle; 8], style: &gp::WmStyle) {
    let Some(m) = gp::encode_wm_style_req(req, Some(style)) else { return };
    let (n, nh) = rpc(hw, &req[..m], &[], rep, rhs);
    for h in rhs.iter().take(nh) { close_h(*h); }
    match gp::parse_status_rep(&rep[..n]) {
        Some(gp::ST_OK) => {}
        Some(st) => elog_fmt(format_args!("launcher: wm style st={st}")),
        None => elog_fmt(format_args!("launcher: wm style rep bad")),
    }
}

/// 系统窗用物理帧坐标，栏高用当前树的实际像素。横屏折成竖屏分区后两者的方向可能不同。
fn shell_rects(frame: (u32, u32), bars: (u32, u32)) -> [(u16, u16, u16, u16); 3] {
    let w = frame.0.min(u32::from(u16::MAX)) as u16;
    let h = frame.1.min(u32::from(u16::MAX)) as u16;
    let top = bars.0.min(u32::from(h)) as u16;
    let bottom = bars.1.min(u32::from(h - top)) as u16;
    // 桌面仍声明 AVOID_SYS，底栏由 WM 裁一次，不从请求高度预扣。
    [(0, 0, w, top), (0, top, w, h - top), (0, h - bottom, w, bottom)]
}

/// 按新的显示规格改三枚窗的几何（状态栏带、桌面、导航带），一窗一张 `WM_SET`。建窗次序不变、窗号不变，
/// guifbd 认启动器自窗对的「顶条形系统窗 + 紧随的应用项」照旧成立。哪一枚没改成只打一行（那一带保持
/// 基准密度的高，桌面的其余部分照新密度排）。
#[allow(clippy::too_many_arguments)]
fn restyle_windows(
    hw: Handle,
    req: &mut [u8; 256],
    rep: &mut [u8; 256],
    rhs: &mut [Handle; 8],
    ids: [u16; 3],
    frame: (u32, u32),
    bars: (u32, u32),
) {
    for ((what, wid), (x, y, ww, hh)) in ["status", "desk", "nav"].into_iter().zip(ids).zip(shell_rects(frame, bars)) {
        if wid == 0 {
            continue;
        }
        let sreq = gp::WmSetReq { mask: gp::WM_SET_F_GEOM, window_id: wid, x, y, w: ww, h: hh, vis: gp::WM_VIS_SHOW, z: 0 };
        let Some(m) = gp::encode_wm_set_req(req, &sreq) else {
            elog_fmt(format_args!("launcher: {what} window restyle enc"));
            continue;
        };
        let (n, nh) = rpc(hw, &req[..m], &[], rep, rhs);
        for h in rhs.iter().take(nh) { close_h(*h); }
        match gp::parse_status_rep(&rep[..n]) {
            Some(gp::ST_OK) => {}
            Some(st) => elog_fmt(format_args!("launcher: {what} window restyle st={st}")),
            None => elog_fmt(format_args!("launcher: {what} window restyle rep bad")),
        }
    }
}

/// appshell 宿主绑定（诊断前缀 "launcher" + 致命失败非零退出 + FAT fd 面——
/// libc 符号经包装 fn 抹平 c_char/c_void 差；抽取前各诊断行字节不变）。
/// `park` 槽绑的是致命失败收口（字段名沿用 Host 结构；运行期 `fail` 经它走
/// 非零退出），起机门控（wm 礼物缺席、GETINFO 解析失败）仍直接 park。
#[cfg(not(test))]
static SHELL_HOST: appshell::Host = appshell::Host {
    tag: "launcher",
    diag: |s| elog_fmt(format_args!("{s}")),
    park: launcher_fatal_exit,
    fs: Some(appshell::Fs {
        open: libc_open,
        read: libc_read,
        write: libc_write,
        close: libc_close,
        errno: berry_libc::get_errno,
    }),
};

#[cfg(not(test))]
unsafe fn libc_open(path: *const u8, flags: i32) -> i32 {
    berry_libc::fs::open(path as *const _, flags)
}

#[cfg(not(test))]
fn libc_read(fd: i32, buf: *mut u8, len: usize) -> isize {
    berry_libc::io::read(fd, buf as *mut _, len)
}

#[cfg(not(test))]
fn libc_write(fd: i32, buf: *const u8, len: usize) -> isize {
    berry_libc::io::write(fd, buf as *const _, len)
}

#[cfg(not(test))]
fn libc_close(fd: i32) -> i32 {
    berry_libc::io::close(fd)
}

#[cfg(not(test))]
fn main() {
    // —— 开机事件环（契约 §6.1 第 25 行「LAUNCH_SPAWN | berry-launcher | 进程入口」）：
    //    第一条语句——libc boot 已过（env 块两收完毕），进程自此算「起」。
    boot_stage_post(STAGE_LAUNCH_SPAWN);
    // 生产形旗单次读取（任务书 V6：翻页自测门补臂；见 [`prod_form`]）。
    let prod_form = prod_form();
    // —— appshell 绑定（boot 期单次）：诊断/致命失败收口/fs 三面注入——此后
    //    appshell 各模块的诊断行与抽取前字节一致（"launcher: …"）。
    appshell::bind(&SHELL_HOST);

    // —— 降级门：wm 客户端端未交付（rootfs 相 wmd 随 fb 探测门不被拉起
    //    → 本程序不被拉起；bsh 手跑无 extras）→ 一行诊断 + park（v0
    //    骨架形态延续——理论不可达兜底，hdi_srv_h 先例；勿改成
    //    gfxdemo 的 exit(0) 形）。
    let hw = wm_cli_h();
    if hw == 0 {
        elog!("LAUNCH wm absent (no wm client gift)");
        berry_libc::park();
    }

    // —— WM_GETINFO 一次握手（4B 无参请求 / 12B 应答——wmd 权威能力面，
    //    disp 域 = wmd 启动期 present GETINFO 缓存同源）。原值宁报勿猜——
    //    不做 gfxdemo 式断言链（WM ok 标记语义面归 gfxdemo，launcher
    //    非标记面）；parse 失败 = eprintln 诊断 + park（不留半开态）。
    let mut req = [0u8; 256];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let m = gp::encode_wm_getinfo_req(&mut req);
    let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
    for h in rhs.iter().take(nh) { close_h(*h); }
    let info = match gp::parse_wm_getinfo_rep(&rep[..n]) {
        Some(i) => i,
        None => fail(&format!("wm getinfo rep bad st={}", rep[0])),
    };
    // 单行非标记日志（LAUNCH 前缀 canon 零碰撞；无 " ok" 形）——EFI 冻结
    // 相 launcher 全程唯一输出行（icons/layout_io 冻结相零打印，桌面链
    // 在此行后静默）。原值直报（v0 fmt 原值先例延续）。
    println!(
        "LAUNCH v={} wmax={} {}x{} input={}",
        info.version_wm, info.windows_max, info.disp_w, info.disp_h, input_h()
    );

    // —— 刀 5（2026-11-15）：状态栏系统窗立法（owner「应用进去了状态栏
    //    也要显示」）——GUI-8 裁决 e 有限翻案：launcher 不再裸占全屏单窗，
    //    改注册系统层窗加桌面窗——① SYSTEM 层状态栏窗（顶部常驻带，wmd
    //    表内 layer=SYSTEM 且 vis=SHOW）② APP 层桌面窗（AVOID_SYS——有效
    //    几何自动减去可见的系统层窗）。应用窗（AVOID_SYS 同款）的有效几何
    //    同样被系统层窗裁顶裁底 = 应用画面永不覆盖状态栏与导航带（像素面
    //    仍共享整屏 fb——launcher present 画状态栏与导航带像素，应用
    //    present 画各自窗内容，v1 无合成器下以「避让几何 + 互不越界」为约）。
    //    状态栏窗高按档取（紧凑档 44、big 档 117，与 scene::status_sizes 的
    //    视觉状态栏一致——横屏下 117 会压住桌面第一行图标）；导航带也是一枚
    //    SYSTEM 层窗（③，贴底：紧凑档 44、big 档 135）——它不成窗，wmd 的
    //    AVOID_SYS 推导就看不见它，应用窗的有效矩形会把导航带整个圈进去
    //    （裁决 S4）。
    //    建窗次序与持焦：wmd 建窗即接焦，表序 = 建窗序。① 状态栏 → ② 桌面
    //    → ③ 导航带。①② 必须紧邻且在前（guifbd 认启动器自窗对靠「第一条
    //    顶条形 SYSTEM 窗 + 紧随其后的 APP 项」，③ 插在中间桌面就画不出
    //    来）；③ 建成后焦点落在导航带窗上，所以紧接一次 WM_FOCUS 把焦点
    //    还给桌面窗——开机态 = 焦点在桌面窗（wmd 的返回键桌面
    //    态守卫按「桌面壳窗」旗判，三枚窗都带）。应用窗销毁后 wmd 把焦点
    //    还给表序最末的可见窗 = 导航带窗，同为桌面壳窗，桌面态不变。
    //    建窗失败 = fail loud（策略面破缺，桌面不应盲跑）。自窗排除不靠
    //    窗号：本进程经桌面壳角色挂接，三枚窗在快照里带桌面旗标，帧循环
    //    的前台真值与主页销窗批都按旗标判。CREATE ack 的窗 id 只留桌面
    //    窗那一枚（给上面的 WM_FOCUS 用），两条带窗各留一枚只为读到设置档之后按界面样式
    //    改几何（见 `restyle_windows`）；随行 evt handle
    //    在这里丢弃（表变更订阅走帧循环自己的通道）。导航带窗是 SYSTEM
    //    层：前台真值只数 APP 层窗、主页键批只收应用窗，它两处都不入选。
    let mut req = [0u8; 256];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let mut desk_wid: u16 = 0;
    let status_wid: u16; // 读到设置档之后按界面样式改带窗几何要用（见下方「界面样式」一段）
    let nav_wid: u16;
    // 档位与两条带的高同 desktop.rs build（单源 `berry_guiproto::display_spec`；视口 =
    // 显示尺寸）。状态栏高：真机档竖屏 39vp×3 = 117px、横屏 24vp×3 = 72px、调试档 44px；
    // 导航带高：真机档竖屏 45vp×3 = 135px、横屏 40vp×3 = 120px、调试档 44px。桌面画态
    // （appshell scene::status_sizes）与 guifbd guest.rs 的 `band_geometry` 都从这里取——
    // 2026-12-03 横屏适配之前是三处各写一份常量互指。
    let (disp_w, disp_h) = (info.disp_w as u32, info.disp_h as u32);
    let spec = berry_guiproto::display_spec(disp_w, disp_h);
    let sys_h: u16 = u16::try_from(spec.status_h()).unwrap_or(117);
    let nav_h: u16 = u16::try_from(spec.nav_h()).unwrap_or(44);
    elog!(
        "launcher: display {}x{} density={} status={}h nav={}h",
        disp_w,
        disp_h,
        spec.density,
        sys_h,
        nav_h
    );
    {
        let creq = gp::WmCreateReq {
            layer: gp::WM_LAYER_SYSTEM,
            flags: 0,
            parent: 0,
            group: gp::WM_SYS_ROLE_STATUS,
            x: 0,
            y: 0,
            w: info.disp_w,
            h: sys_h as u16,
        };
        let m = match gp::encode_wm_create_req(&mut req, &creq) {
            Some(m) => m,
            None => fail("syswin enc"),
        };
        let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) { close_h(*h); }
        // 切片执法：parse 面按实长验（整缓冲 256B 恒拒——ACK_LEN 协议门）。
        match gp::parse_wm_create_ack(&rep[..n]) {
            Some(id) if id != 0 => status_wid = id,
            _ => fail(&format!("syswin ack bad st={}", rep[0])),
        }
    }
    {
        let creq = gp::WmCreateReq {
            layer: gp::WM_LAYER_APP,
            flags: gp::WM_CREATE_F_AVOID_SYS,
            parent: 0,
            group: 0,
            x: 0,
            y: sys_h,
            w: info.disp_w,
            h: (info.disp_h as u16).saturating_sub(sys_h),
        };
        let m = match gp::encode_wm_create_req(&mut req, &creq) {
            Some(m) => m,
            None => fail("deskwin enc"),
        };
        let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) { close_h(*h); }
        match gp::parse_wm_create_ack(&rep[..n]) {
            Some(id) if id != 0 => desk_wid = id,
            _ => fail(&format!("deskwin ack bad st={}", rep[0])),
        }
    }
    {
        // 导航带窗（SYSTEM 层、不带 AVOID_SYS）：贴底整宽。建成即接焦，
        // 下方紧接 WM_FOCUS 还给桌面窗。
        let creq = gp::WmCreateReq {
            layer: gp::WM_LAYER_SYSTEM,
            flags: 0,
            parent: 0,
            group: gp::WM_SYS_ROLE_NAV,
            x: 0,
            y: (info.disp_h as u16).saturating_sub(nav_h),
            w: info.disp_w,
            h: nav_h,
        };
        let m = match gp::encode_wm_create_req(&mut req, &creq) {
            Some(m) => m,
            None => fail("navwin enc"),
        };
        let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) { close_h(*h); }
        match gp::parse_wm_create_ack(&rep[..n]) {
            Some(id) if id != 0 => nav_wid = id,
            _ => fail(&format!("navwin ack bad st={}", rep[0])),
        }
    }
    {
        let m = gp::encode_wm_focus_req(&mut req, desk_wid);
        let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
        for h in rhs.iter().take(nh) { close_h(*h); }
        match gp::parse_status_rep(&rep[..n]) {
            Some(gp::ST_OK) => (),
            _ => fail(&format!("deskwin focus bad st={}", rep[0])),
        }
    }

    // —— 段③ 静态面接线（W1：树成帧不驱——frameloop 静默 park）——
    //    注册表初始化（W2 = app 域 APP_LIST 拉取装载；冻结相
    //    app_cli_h()==0（extras 恰 [wm]）→ 空注册表——草案 R1 修约 1/2）。
    //    此步也是 fs 挂载就绪的串行点：APP_LIST 应答前 appd/fsmgr 已进
    //    稳态。
    icons::init(app_cli_h());
    // fs gift 就绪性（冻结相 extras 恰 [wm] → 布局持久化面结构性缺席
    // ——layout_io/conf 先导门单次取值，零 RPC）。
    let fs_ready = fs_h() != 0;
    // 冒烟模式 = 数据盘根 GUI8.SMK 载荷精确匹配（main 单次读取；缺失/
    // 错载荷 fail closed → false）。**在 layout_io::load 之前**取一次，
    // bool 同时门控布局冒烟往返与 frameloop 的 CLICK/click ready 两行；
    // 正常 boot 的点击 spawn 行为不受影响（只是不打标记）。
    let smoke = layout_io::smoke_mode(fs_ready);
    // 布局装载（冻结相 → 默认布局直返零 RPC；三约束自愈面见 layout_io
    // 头注）。
    let layout = layout_io::load(icons::registry(), smoke, fs_ready);
    // cbox 刀 2：init 落账（第三窗——排液一次 + CBOX.LOG 读-改-写；catch
    // launcher 上一会话崩溃与 battery 后新入账 fault，与 svcmgr 两窗
    // (boot,seq) 去重幂等互恰；失败非致命照进桌面，见 cbox_io 头注）。
    // 冒烟相（gui8 fixture）冻结落账：ktest 每 boot 必记一条 rogue kill
    //（on_fault 钩，故意杀非真崩溃）——boot B 排液必有新账必重写，撞
    // gui8「跨 boot 读路径零重写」盘哈希不变量（2026-11-16 实证：CBOX.LOG
    // 2 条 = boot 1..2 各一条 user_rogue_ptr）。fixture 世界冻结语义与
    // layout_io 冒烟支路同族；真机/常态 boot 落账面不变。
    if !smoke {
        cbox_io::init_flush();
    }
    // Ui<512> arena ≈ 75KB+（Node 144B×512 + 走查/序/快照缓冲侧表）——
    // guest 栈 stack_pages=96 = 384KB（svcmgr 装配注释为单源——main 起最大帧链约
    // 268KB，64 页 = 262144 字节必穿保护页；8 页下 main+0x1c 序言即穿）栈置仍不
    // 稳：Box::leak 堆置（桌面进程终身持有——常驻面无回收语义，leak 即分配）。
    let ui: &'static mut UiMain = {
        let mut slot = Box::<UiMain>::new_uninit();
        UiMain::init_in_place(&mut slot, info.disp_w as u32, info.disp_h as u32);
        // SAFETY: `init_in_place` 已初始化全部字段。
        Box::leak(unsafe { slot.assume_init() })
    };
    ui.set_icon_source(wallcache::wrap(
        icons::icon_source(),
        info.disp_w as u32,
        info.disp_h as u32,
    ));
    // 比例文本供件（痛点⑥根修·消费点切换，03 号 §1.3-3）：HD 档
    //（big 模式状态栏/格 label S32x48）内在测量与渲染同走真实 advance
    //（「12:00」等串宽从 len×32 等宽值 → Σadvance 比例值）；三档点阵
    // 下与 Monospace 逐值恒等（advance 缺省 = cell_w）——零漂移面。
    static TEXT_METRICS: ProportionalTextMetrics = ProportionalTextMetrics;
    ui.set_text_metrics(&TEXT_METRICS);
    // 矢量文字引擎（真字体面）：系统字库由拉起方映射进本进程（私有 VMO，
    // berry-libc `system_font_bytes`），在位就装上——之后桌面上的文字都经字形
    // 蒙版落笔；不在位或字库坏了，文字照点阵画。板缓存给零：文字走字形存储那一路
    // （存储区见 `frameloop` 的 `text_arena`），整段并图的缓存用不上。
    if let Some(bytes) = system_font_bytes() {
        if berry_ui::vector::install(ui, bytes, 0) {
            elog_fmt(format_args!("launcher: vector font ok bytes={}", bytes.len()));
        } else {
            elog_fmt(format_args!("launcher: vector font bad"));
        }
    }
    // —— 波一刀 B（状态栏可信化）：真时钟首摆——宿主 berry 经 fw_cfg
    //    `opt/berry/rtc` 注入 epoch（内核 rtc.rs 消费），此处单取
    //    CLOCK_REALTIME 换算 "HH:MM"（UTC 口径）。注入缺席（-ENOTSUP，
    //    如 -kernel/自建拓扑冒烟）= None → 建树回退 12:00 静态占位，
    //    零标记零漂移；在场打一行串口证据（"launcher:" 非 canon 前缀）。
    let mut rt = 0u64;
    let rt_ok = berry_clock_read(CLOCK_REALTIME, &mut rt) == 0;
    // 语言、地区与时间制（2026-12-03 桌面三件）读自设置应用的 SETTINGS.CFG——解析单源在
    // berry-prefs；时区由地区定出，偏移含夏令时按 berry-tzdb 的真规则算。启动器只在
    // init 这一窗读文件（fs 通道全系统同一时刻只许一个读者），此后由设置应用经输入通道报来。
    let (prefs, prefs_pristine) = settings_io::load_prefs(if rt_ok { (rt / 1_000_000_000) as i64 } else { 0 });
    // —— 界面样式（2026-12-05 显示适配与设计令牌底座第 4 步）：深色模式与显示大小、字体大小、圆角三个键
    //    构成全局界面样式，窗口管理器持有唯一一份，全体图形进程从它取。设置档要到 fs 就绪之后才读得到，
    //    而三枚窗在那之前已经按面板基准密度建成：这里把设置档对应的样式推进窗口管理器（此后由设置应用
    //    的滑杆与深色开关推进、它广播），密度不是基准值就按它把三条带的几何改过来——wmd 重推有效矩形
    //    与安全区、表版本随之变，显示服务与应用都跟着表走。桌面建树取的密度经 `appshell::display`。
    //    字号比例本进程暂不设：桌面的版式是建树时手算的像素（格高里给标签留的是定高），字号一变大就
    //    叠到图标上——应用迁到布局容器时一并放开；主题档同理，桌面上还没有暗色的一套配色。
    let style = prefs.wm_style(spec.density);
    wm_style_push(hw, &mut req, &mut rep, &mut rhs, &style);
    appshell::display::set_density(style.density());
    let shell_kind = kernel_shell_kind(); // G5 3b-2 刀 b：形态 → 系统栏几何（Desktop 无 nav/status、Watch 矮）
    appshell::display::set_shell_kind(shell_kind); // desktop.rs 等 14 处 spec_for 同源
    let styled = gp::display_spec_at_shell(disp_w, disp_h, style.density(), shell_kind);
    let bars = (styled.status_h(), appshell::display::bottom_bar_h(styled));
    if bars != (spec.status_h(), spec.nav_h()) {
        restyle_windows(hw, &mut req, &mut rep, &mut rhs, [status_wid, desk_wid, nav_wid], (disp_w, disp_h), bars);
    }
    ui.set_radius_scale(style.radius_permille);
    let tzdb = berry_tzdb::Tzdb::baked().ok();
    // G5 §2.10 形态通道：内核 TierReceipt._rsv 低字节 = ShellKind（fw_cfg form / DT 注入）。
    // 只影响 prefs 出厂默认时的 recents 排布（Watch/Phone 堆叠、Tablet/Desktop 悬浮）——用户设过不动。
    let locale = if prefs_pristine {
        appshell::locale::Locale::from_state_with_shell(&prefs, tzdb.as_ref(), shell_kind)
    } else {
        appshell::locale::Locale::from_state(&prefs, tzdb.as_ref())
    };
    let mut clock_buf = [0u8; appshell::scene::STATUS_CLOCK_MAX];
    let mut clock_len = 0usize;
    if rt_ok {
        if let Some(face) = locale.face((rt / 1_000_000_000) as i64) {
            clock_buf = face.buf;
            clock_len = face.len as usize;
            elog!(
                "launcher: clock {} {} (realtime)",
                core::str::from_utf8(face.text()).unwrap_or("?"),
                core::str::from_utf8(locale.zone_name()).unwrap_or("utc")
            );
        }
    }
    let clock_text: &[u8] = if clock_len > 0 { &clock_buf[..clock_len] } else { appshell::scene::STATUS_CLOCK };
    // 桌面建树（几何全 GETINFO 动态——ui.viewport()；Err = 容量/文本域
    // 违例 → fail 收口：eprintln + park，监督重启归 svcmgr 域）。
    // —— 波3-件⑤c：设置真值首读（BOOT.JSN / SETTINGS.JSN——I/O 走
    //    appshell::conf 单簇原子写面；冻结相 fs gift 缺席默认直返零
    //    RPC；canonical 字节锚点见 settings_io 头注）。
    let boot = settings_io::load_boot();
    let settings = settings_io::load_settings();
    let desktop = match desktop::build(ui, &layout, icons::registry(), clock_text, locale.lang, boot, settings) {
        Ok(d) => d,
        Err(e) => fail(&format!("desktop build err={e:?}")),
    };
    // —— 开机事件环（契约 §6.1 第 26 行「LAUNCH_READY | 字库、图标、布局就绪」）：
    //    字库装毕（上方 vector install）、icons::init 装毕、布局装载 + 桌面建树毕
    //    ——桌面静态面齐备、只差进帧循环。与 `launcher: route on` 那一刻相邻。
    boot_stage_post(STAGE_LAUNCH_READY);
    // 帧循环（W1 静默 park；LAUNCH ok/PAGE ok = W2 产物）。smoke = 段④
    // 两标记的唯一门（CLICK ok / launcher: click ready）；正常 boot 传
    // false = 点击照常 spawn、零新标记。前台真值与导航键按表项的桌面旗标判
    //（wmd 按本进程的挂接角色打旗）；三枚自窗号只用于几何重排。
    // 输入代答路由（简报 S5）随帧循环启用：app 域通道在场（APP_SPAWN 回执才带
    // 得回应用输入通道的服务端）就在进帧循环之前打一行 `launcher: route on`
    //（非标记行，每进程一次——门靠它判别镜像里的输入归不归应用）。
    if app_cli_h() != 0 {
        println!("launcher: route on");
    }
    frameloop::run(hw, input_h(), ui, desktop, layout, [status_wid, desk_wid, nav_wid], locale, smoke, prod_form);
}
