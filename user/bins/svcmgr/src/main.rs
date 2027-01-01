//! G-eco-b——svcmgr 服务管理器 Rust 化（替换 `kernel/src/user.rs` 的 svcmgr
//! asm 模板，943-1663 行整块退役）。契约与 asm 逐字等价（4-5b + 4-6 A 半
//! 验收链，smoke 第 21/23 标记不许降级）：
//!
//! - B 半：拉起 echo 服务（process_create 双出参 → 2 页 VMO/commit/write
//!   内嵌 echo 镜像 → vmar_map@0x1000 → channel_create → thread_create →
//!   process_start(bootstrap=end1)——close 原值必 -EBADF 迁移自证）→
//!   ECHO_REQ 往返验回显（低 32 位）→ `SVC ok`；
//! - A 半：直线拉起 talker + echo2（同一份 echo 镜像第二实例），交接消息
//!   一次迁移双 handle（console 别名 + t2 对端——能力经消息授权，不经
//!   全局名）→ talker 打 `DEMO ok`；
//! - 稳态：节流 + ECHO_REQ 实证往返 + 'v'（每个 'v' = 一次 ECHO_REQ 往返）；
//!   GUI-8 段② 起 GUI 形（APP_SVC≠0）加挂 app 域常驻 serve（wait_many
//!   双通道：app 请求 + launcher 终结信号——guifbd 先例）+ launcher 监督
//!   最小件（非阻塞探活 + 一次重启帽，裁决四-d）；rootfs/裸跑形原紧环
//!   逐字保留（47/47 零漂红线）。
//!
//! 子程序镜像 `include_bytes!` 内嵌（两遍构建：leaf bins 先产平像再编本
//! crate，见 justfile `build-user`；改子程序须先重跑 pass 1）。入口 x0 =
//! console 发端（boot 首插定值 0x0001_0001）；x1 = env 旗标（bit0
//! [`USER_ENV_DEMO_OFF`]、bit1 [`USER_ENV_PROD_FORM`]、bit2 [`USER_ENV_GUI_OFF`]、
//! bit3 [`USER_ENV_IT_WAIT`]）。任何链断 → 自陷被杀 → 标记缺失 = smoke FAIL 兜底。

#![no_std]
#![no_main]

// 纯函数面在 lib（同包 lib 加 bin——host 单测腿，见 src/lib.rs 头注）：应用输出尾部的
// 环形缓冲与按帧切分。
use svcmgr::admission::{boot_fs, FsGrant};
use svcmgr::app_reload as app_reload_wire;
use svcmgr::apptail::{self, APP_TAIL_SZ};
use svcmgr::desktop_control::{
    self as desktop_control, DesktopBootForm, DesktopControlFacts, DesktopControlMode,
    DesktopSentinel,
};
use svcmgr::desktop_tx::{self as desktop_tx, Child, FaultPoint, GiftState, StartTxn};
use svcmgr::dpgyield;
use svcmgr::fontgift;
use svcmgr::gui_policy::gui_preload_allowed;
use svcmgr::sigproto;
use svcmgr::wakehints;
use berry_pkgtx::desktop::{
    verify_desktop_layer_package, DesktopLayerPackage, DESKTOP_LAYER_ASSET_COUNT,
    DESKTOP_LAYER_PACKAGE_ID,
};

// Product-image guard: this marker is retained only by the Watch feature flat
// and lets verify-product-image prove that the exact Watch svcmgr bytes were
// embedded in KERNEL.ELF, rather than merely seeing a Watch rootfs beside a
// desktop svcmgr kernel.
#[cfg(feature = "watch-semantic-consumer")]
#[used]
#[link_section = ".rodata.watch_semantic_consumer"]
static WATCH_SEMANTIC_CONSUMER_MARKER: [u8; 24] = *b"watch-semantic-consumer\0";

use berry_sys::{
    BERRY_ERR_ACCESS_DENIED,
    BERRY_ERR_AGAIN,
    BERRY_ERR_BAD_HANDLE,
    BERRY_ERR_BAD_STATE,
    BERRY_ERR_BUSY,
    BERRY_ERR_INVALID_ARG,
    BERRY_ERR_TIMEDOUT,
    BERRY_PLATFORM_LEVEL,
    CLOCK_MONOTONIC,
    Handle,
    PagerWindow,
    RIGHT_DUPLICATE,
    RIGHT_MANAGE,
    RIGHT_READ,
    RIGHT_RECV,
    RIGHT_SEND,
    RIGHT_TRANSFER,
    RIGHT_WRITE,
    SIGNAL_READABLE,
    SIGNAL_TERMINATED,
    SIGNAL_WAKE_PENDING,
    SIGNAL_WRITABLE,
    SendOutcome,
    VMO_OPT_DEMAND,
    berry_cbox_drain,
    berry_channel_recv,
    berry_channel_send,
    berry_clock_read,
    berry_event_create,
    berry_handle_close,
    berry_handle_duplicate,
    berry_object_signal,
    berry_object_wait_many,
    berry_object_wait_one,
    berry_pager_supply_mapped,
    berry_pager_supply_mapped_table,
    berry_pager_supply_pages,
    berry_process_create,
    berry_process_debug_dump,
    berry_process_get_exit_code,
    berry_process_start,
    berry_process_suspend,
    berry_process_terminate,
    berry_sched_getattr,
    berry_thread_create,
    berry_thread_sleep,
    berry_thread_start,
    berry_vmar_map,
    berry_vmar_unmap,
    berry_vmo_commit,
    berry_vmo_create,
    berry_vmo_get_size,
    berry_vmo_read,
    berry_vmo_write,
    runtime_debug_parse,
    runtime_debug_request,
    HandleDumpV1,
    RUNTIME_DEBUG_DUMP_PROCESS,
    RUNTIME_DEBUG_REGISTER_VMO,
    classify_send,
};

// A-2：拉起链换轨 berry-exec（「不长第二套」——spawn_rootfs_elf/channel_pair
// 迁出，bsh 的 run 同链消费；行为逐字等价）。P6 A-1：cpio_find 供 fsmgr
// 预走查（bsh gift[3] 依赖 fsmgr 先起，而 mkcpio 名序 bsh 首位）。
use berry_exec::{
    channel_pair, channel_pair_try, cpio_find, set_demand_hooks, spawn_nomem_take,
    spawn_rootfs_elf, spawn_rootfs_elf_with, vmo_pump_from_rootfs, vmo_pump_from_rootfs_at, ChildHandles,
    EagerGuard,
    FeedStep, SpawnNomem, SpawnOpts, SpawnSpec, FB_VA,
    VIRTIO_MMIO_SLOTS, VIRTIO_MMIO_STRIDE, VIRTIO_MMIO_VA,
};
// P6 A-4：vblk 块设备服务消费自验（BLKD ok）的协议面。
use berry_blkproto::{encode_request, OP_READ, OP_WRITE, SECTOR_SZ, ST_OK};
// P6 A-8c：vnet 网络服务消费自验（DNS ok）的协议面。
use berry_netdproto as ndp;
// app-0 a-2：.bap manifest v0 解析面（纯函数 crate，host 23 测同源）。
// GUI-7：+[ui] 面（ICON_PREFIX/VIEWS_PREFIX/UI_PATH_MAX——路径执法镜像）。
// ADR #82 V1：+AppType（type 词表 {app,driver}——driver 收格式不消费，
// 收集槽过滤执法面见 app_launch）。
use berry_manifest::{
    AppType, APP_SLOTS, BAP_MAX, ENTRY_MAX, ICON_PREFIX, ID_MAX, MANIFEST_MAX, SDK_CURRENT,
    UI_PATH_MAX, VIEWS_PREFIX,
};
// C-3 段①：ps 查询 RPC 协议面（ps_selftest 服务端：请求解析 + 账本编码）。
use berry_psproto as psp;
use berry_svcctl as svcctl;
// cbox 刀 2：黑匣子账本纯核（排液快照解码/CBOX.LOG 行编解码/合并轮转 +
// 跨写者 boot id 续号——单源，launcher/宿主 berry crash-log 同引）。
use berry_cbox as cbox;
// cbox 刀 2：CBOX.LOG 整文件读-改-写的 RPC 面（显式 h 的 get_chunk/
// put_chunk/commit——battery/死亡面两落账窗；berry-libc 同源消费）。
use berry_fsclient as fsc;
use berry_fsproto as fsp;
// GUI-4 段②：GUI wire 协议面（input 域 boot 自验——SUBSCRIBE 请求编码 +
// 1B 状态应答收口，no_std 纯函数 crate）。
use berry_guiproto as gp;
mod tree_probe;
// GUI-8 段②：app 域 RPC 协议面（launcher ↔ svcmgr：APP_LIST/APP_SPAWN
// 编解码——段① 落库，本刀接 serve 消费侧）。
use berry_appproto as appp;
// 开机双模式（契约 §6.1/§6.2）：开机事件由七个服务各自在就绪点投（vblk、guifbd、
// gui-wmd、gui-inputd、fsmgr、vnet、berry-launcher；经 SpawnSpec.boot_role 授予角色）。
// svcmgr 自身不投——它是内核直接拉起的常驻任务，没有进程面，投递臂恒 -EACCES。
// A-8b：vnet 常驻服务 client 端保活槽（单线程 svcmgr，Relaxed 足够）。
// X-3c-3：pager 寄存表三宽原子（bool/usize/i64——槽 handshake 见 [`PagerReq`]）。
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, AtomicUsize, Ordering};

// AtomicU64 = LAUNCHER_INIT_UNTIL（gen-2 init 窗闸，now() 纳秒宽）。

/// echo 服务镜像（G-eco-b 编译产物；echo1/echo2 共用同一份字节——asm 同款）。
const ECHO_BIN: &[u8] = include_bytes!("../../../userbins/echo.bin");
/// talker 镜像。
const TALKER_BIN: &[u8] = include_bytes!("../../../userbins/talker.bin");
/// T-1 §2：thrchild 镜像（进程内双线程自验子——echo/talker 同产链 pass 1
/// 平像内嵌，零 rootfs 新条目 = 裸跑/EFI 路天然同面）。
const THRCHILD_BIN: &[u8] = include_bytes!("../../../userbins/thrchild.bin");
/// G4-2：dpgp 镜像（demand 装载受验子——跨进程供给形 EL0 侧，bootstrap=0
/// 零句柄；同产链 pass 1 平像内嵌，零 rootfs 新条目）。
const DPGP_BIN: &[u8] = include_bytes!("../../../userbins/dpgp.bin");
/// hexyl 终验基准（d-3c）：上游 0.17.0（`user/bins/hexyl` 逐字内嵌）在
/// 宿主以 `--color=never` 管道跑同样 256B 输入的**逐字节输出快照**（版本随
/// Cargo.toml 钉死——升版须重产此文件，比对不等即 FAIL 是故意的）。
const HEXYL_PLAIN: &[u8] = include_bytes!("hexyl-plain.bin");

/// ECHO_REQ（4-5b 验收载荷；回显比对取低 32 位 0xE000_0E30）。
const ECHO_REQ: u64 = 0x00C0_FFEE_E000_0E30;
/// smoke 第 21 标记（7 字节）。
const SVC_OK: &[u8; 7] = b"SVC ok\n";

/// 内核→svcmgr 入口 env 旗标位（x1——spawn_user_env 通道；kernel/src/
/// main.rs USER_ENV_DEMO_OFF 两侧对读镜像，RT_PROBE_NAME 同款纪律）。
/// bit0 = demo-face 门关（06 号修窗件 1 后半——门内让位面见 `_start`）。
const USER_ENV_DEMO_OFF: usize = 1 << 0;
/// bit1 = 生产形（开机双模式契约 §9、设计稿 §5.4：`noktest` 在席 = 生产形）。
/// 内核真值源 = kernel/src/main.rs `PROD_FORM`（同一把 `opt/berry/noktest`
/// fw_cfg 键），经 spawn_user_env 的 x1 env 字递入——**两侧对读维护**（与
/// [`USER_ENV_DEMO_OFF`] 同纪律，kernel/src/main.rs `USER_ENV_PROD_FORM`
/// 同值镜像）。置位 = 自检走查整段不跑（gfxdemo、stdhello/u1/hexyl/vprobe/
/// devmgr、app 批、apptomb、dns/tcp/ps/bc/feeddead/thr/dpg 族）、`BLKD ok`
/// 自验改只读探针、启动器翻页自测门补 `noktest` 缺席；七服务拉起、cbox 落账、
/// bsh 拉起、稳态 loop 不动。
const USER_ENV_PROD_FORM: usize = 1 << 1;
/// bit2 = GUI 服务关（CLI/GUI 分离，2026-12-03）：rootfs 内 `etc/boot-params.toml`
/// 第四键 `gui = false` 在位——帧缓存在席也不拉 GUI 服务。内核真值源 =
/// kernel/src/bootparams.rs `gui_off`（`apply_and_report` 落位），经同一 x1 env
/// 字递入——**两侧对读维护**（[`USER_ENV_DEMO_OFF`] 同纪律，kernel/src/main.rs
/// `USER_ENV_GUI_OFF` 同值镜像）。执法点 = guifbd 预拉臂（打一行 `eco: gui off`）
/// + gui-inputd 预拉臂（静默——fb 缺席相的 inputd 是让位而非关，这里关掉与
/// 命令行专用 rootfs 的裁剪面同口径）；gui-wmd / gfxdemo / launcher 的门本就
/// 依赖 guifbd 起来（present_cli / wm_cli / WMD_CLI_DUP），自然不拉。位不置
/// （键缺席 / `gui = true`）= 现行为逐字零漂移。
const USER_ENV_GUI_OFF: usize = 1 << 2;
/// bit3 = 回读等待门开（kernel/src/main.rs `USER_ENV_IT_WAIT` 同值镜像——内核
/// fw_cfg 键 `opt/berry/itwait` 在位即置位）：开机批形的 `app_launch` 在
/// intent 回读之前先等子线程 TERMINATED（帽 [`IT_WAIT_CAP_NS`]），
/// `sched_getattr` 对已退目标返 -EBADSTATE 时放行打 `it --` 的那一支由此
/// 有可重复的靴证（调度审计 S27）。门只作用于开机批——SPAWN RPC 形
///（launcher 点击拉起常驻 app）的 `app_launch` 不吃门，回执不被等待拖住。
const USER_ENV_IT_WAIT: usize = 1 << 3;
// Kernel x1[63:32] is a boot-only AHCI handle, never the virtio slot.
static DATA_MMIO: AtomicU32 = AtomicU32::new(0);
// Boot-only native keyboard channel, separate from bsh stdin and inputd.
static DESKTOP_KEYS: AtomicU32 = AtomicU32::new(0);
/// 回读等待门等子线程 TERMINATED 的帽（绝对 deadline = now + 本值）：对齐
/// `APP_EOF_CAP`（60 秒）；帽到或错码照走原回读、不改判，boot 批尾 `ITW` 行
/// 如实报（`to=` 记帽到或错码的次数）。
const IT_WAIT_CAP_NS: u64 = 60 * 1_000_000_000;
/// 回读等待门四计数（[`USER_ENV_IT_WAIT`]；`_start` 首段单写 `IT_WAIT_ON`，
/// 只有开机批形 `app_launch` 读它）：`IT_WAIT_N` 记等到已退子、`IT_WAIT_TO` 记
/// 帽到或错码、`IT_DASH_N` 记 `it --` 放行条数，批尾对账打 `ITW` 行。
static IT_WAIT_ON: AtomicBool = AtomicBool::new(false);
static IT_WAIT_N: AtomicUsize = AtomicUsize::new(0);
static IT_WAIT_TO: AtomicUsize = AtomicUsize::new(0);
static IT_DASH_N: AtomicUsize = AtomicUsize::new(0);

/// 本靴是不是生产形（见 [`USER_ENV_PROD_FORM`]；`_start` 首段单写，此后只读）。
static PROD_FORM: AtomicBool = AtomicBool::new(false);

/// 生产形判定（读 [`PROD_FORM`]）。
#[inline]
fn prod_form() -> bool {
    PROD_FORM.load(Ordering::Relaxed)
}

/// 本靴 GUI 服务是否关（见 [`USER_ENV_GUI_OFF`]；`_start` 首段单写，此后只读）。
static GUI_OFF: AtomicBool = AtomicBool::new(false);

/// GUI 服务关判定（读 [`GUI_OFF`]）。
#[inline]
fn gui_off() -> bool {
    GUI_OFF.load(Ordering::Relaxed)
}

const TIMEOUT_NS: u64 = 10 * 1_000_000_000;

/// hexyl 终验活动帽（verify_hexyl 专用——与 [`TIMEOUT_NS`]（wait() 链断自陷
/// 面）分立）：X-5 demand 化后 hexyl 工作集（clap/fmt 链 ~150-250 页）走
/// 逐页 fault→arm→0x23→醒往返，TCG 实测 ≈6 页/s（2026-11-08 净窗复跑
/// kick 行 sw 爬 12 圈/2s 定锚）→ 50-90s 级装载期；且 musl stdio 全缓冲
/// （HEXYL_PLAIN 2156B < 4096）= exit 单刷，装载期零包不刷帽——10s 帽
/// 把「慢」误判成「死」（kick dead + no EOF 双跑同脸定谳）。180s = 实测
/// 最坏 ×2 余量；eager 时代 10s 即足（spawn 全幅预拷）。现状注（GUI 根修
/// 第二轮后半 SV-6，2026-11-27）：serve 环里的踢门件（stall_kick 一族）已整段
/// 删除，verify_hexyl 等 EOF 同等 TERMINATED；现行调用方拉的 hexyl 是急装子
/// （force_eager，没有分页面），这个 180s 帽只对将来按需装载的 demand 形
/// 才有意义——急装子要么 EOF 要么 TERMINATED，都远早于帽。
const HEXYL_EOF_CAP: u64 = 180 * 1_000_000_000;
/// S-6 ③ 临终诊断用 console 柄快照（_start 首行单写；wait() 自陷前一读）
/// ——console 逐层传参到不了 wait()（send_retry/roundtrip 均无此参），全局
/// 快照是最小侵入面。0 = 未初始化（裸测/异常早跑）→ 诊断行跳过。
static CONSOLE_H: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);
const THROTTLE: u64 = 0x30_0000;
/// 子进程布局：镜像首页 @0x1000 + 零栈页，映射 [0x1000,0x3000)，sp0=0x3000。
const CHILD_MAP_LEN: usize = 0x2000;
const CHILD_ENTRY: usize = 0x1000;
const CHILD_SP: usize = 0x3000;

// —— X-3c-3 exec demand 装载 pager ——
//
// 内核 boot 直拉的第二裸任务（kernel/src/main.rs X-3c-1）与本任务共享
// ttbr0/asid/句柄表：寄存表即本 .bss 静态，零 IPC。berry-exec 经
// `set_demand_hooks`（_start 首段注入 [`pager_register`]/[`pager_unregister`]）
// 走 congruent→demand 路；bsh 链接副本无钩子恒 eager = 零漂移隔离。

/// 寄存表槽数（32 = 并发在册 demand 子进程帽；满 = reg false → berry-exec
/// eager 回退，不阻塞不等待）。
const PAGER_SLOTS: usize = 32;
/// 全槽空时的小睡帽（供给阻塞收货由内核 0x23 承担——本臂只防空转烧 CPU）。
const PAGER_IDLE_POLL_NS: u64 = 50 * 1_000_000;
/// 活跃轮间让步睡（X-3c 首轮 smoke 教训）：活槽在册即热转供给环，单核
/// 上会把同抢全局武装槽的他供给者（dpg 族 0x21）饿死在 pager 键竞速里
/// ——每轮 1ms 让步把竞速让成公平轮。供给延迟 +1ms/轮，TCG 噪声级。
const PAGER_ACTIVE_YIELD_NS: u64 = 1 * 1_000_000;

/// X-3c-3 pager 让位闸：dpg 自供族（selftest/storm/negative/bench/foot/
/// dpgf）运行期间 boot pager 挂起（零供给调用）。机制：0x21/0x23 供给
/// 共用「全局取货 + 身份验」复用面——双供给者并发时 pager 的 supply 调用
/// 会取到他槽武装请求（rvmo ≠ dv 拒 + 唤 faulter → 重武装 → 再取，热转
/// 环永远先赢键竞速），dpg 供给者永久饿死（首轮 smoke 实炸：DPGP/INPUT/
/// DPGS/DPGN 四标记 420s 连坐缺席）。hold 期间 registry 子供给暂停——
/// 非死锁（demand 缺页本就透明阻塞，闸放即续）；dpg 族皆短窗自包含测试。
static PAGER_HOLD: AtomicBool = AtomicBool::new(false);

/// 让位闸守卫：构造取闸、Drop 放闸（多早退路径免漏放；panic=abort 无
/// unwind 面，Drop 只覆盖正常/早退返回路径）。
struct PagerHold;

impl PagerHold {
    fn new() -> Self {
        PAGER_HOLD.store(true, Ordering::Release);
        PagerHold
    }
}

impl Drop for PagerHold {
    fn drop(&mut self) {
        PAGER_HOLD.store(false, Ordering::Release);
    }
}

/// 一条 demand 装载窗登记（X-5 逐窗化：一子进程 = N 窗 N 槽）：**单写者**
/// （本服务主任务）Relaxed 填三值 → `active` Release 发布；pager 侧
/// `active` Acquire 读后取值（无 CAS 面——写者唯一，空槽并发复用不存在）。
struct PagerReq {
    active: AtomicBool,
    /// 本窗 demand VMO（0 = 不该出现——active 真时恒非 0）。
    dv: AtomicUsize,
    /// 源 VMO（file 窗 = H_ROOTFS——boot 授能 READ 服务生命期不关；零窗
    /// = 0 → 内核 0x23 零页臂）。
    sv: AtomicUsize,
    /// 0x23 恒等供给常数（页对齐 i64，可负——本窗自己的 k_i 偏置；零窗
    /// 恒 0）。
    delta: AtomicI64,
}

/// 槽初值（const 数组Repeat 面用）。
const PAGER_REQ_INIT: PagerReq = PagerReq {
    active: AtomicBool::new(false),
    dv: AtomicUsize::new(0),
    sv: AtomicUsize::new(0),
    delta: AtomicI64::new(0),
};

/// 寄存表（32 槽 .bss 静态——flat 零垫覆盖，boot 即就位；X-5 起 musl 族
/// 一子 ≈ 5 槽（4 file + 1 零尾，hybrid 不占槽）→ 32 槽 ≈ 并发 6 子，满
/// = reg false → berry-exec 逐窗回退 eager，不阻塞不等待）。
static PAGER_REQS: [PagerReq; PAGER_SLOTS] = [PAGER_REQ_INIT; PAGER_SLOTS];

/// pager_main 扫供圈数（X-5 停摆分拣仪的观测源）：`X6 pg=N sw=M` 观测行里 sw
/// 的取值处，语义 = **爬升仍 = pager 活着、冻结仍 = 用户态楔死**（S2 实测
/// 未现）。只在 pager 线程里递增，主线程只读——serve 环里没有任何分页供给
/// 调用（GUI 根修第二轮后半：旧踢门件已整段删除，理由见 `uu_run` 头注）。
/// Relaxed 纯取证计数，无同步语义。
static PAGER_SWEEPS: AtomicU64 = AtomicU64::new(0);

/// X-6 刀0 吞吐仪器：供给成功累计页数（回退臂 = 0x23 rc==0 逐窗 +1；
/// X-6 刀① 表形主路 = 0x24 rc>0 求和——**供页数口径不变**）；boot 验证成功点恰
/// 三处（hello/hexyl/boot 尾——bench 冻结词形，见 x6_mark）观测行
/// `X6 pg=N sw=M` 的 pg 取值处（sw = 上邻 PAGER_SWEEPS；行不带钟——页/s
/// 的钟 = 宿主侧 marker 到达时戳）。Relaxed 纯取证计数，无同步语义
/// （pager 任务写 / 主任务观测行读）。
static PAGER_SUPPLIED: AtomicU64 = AtomicU64::new(0);

/// berry-exec 注册钩子（X-5 逐窗）：找空槽 Relaxed 填三值 → `active`
/// Release 发布；返 false = 槽满（调用方回滚已注窗走 eager）。
fn pager_register(dv: Handle, sv: Handle, delta: i64) -> bool {
    for slot in PAGER_REQS.iter() {
        if slot.active.load(Ordering::Relaxed) {
            continue;
        }
        slot.dv.store(dv as usize, Ordering::Relaxed);
        slot.sv.store(sv as usize, Ordering::Relaxed);
        slot.delta.store(delta, Ordering::Relaxed);
        slot.active.store(true, Ordering::Release);
        return true;
    }
    false
}

/// berry-exec 注销钩子（逐窗；reap/回滚在 close dv **前**调）：按 dv 值
/// 扫描回收。句柄值在表内存活期唯一 ⇒ 活句柄扫描无假命中；先
/// `active=false`（Release）停供，reap 后续才 close——在途供给（已读旧
/// 值）碰 close 后句柄 = EBADF/EINVAL 单发误差，pager 推进即自愈，无害。
fn pager_unregister(dv: Handle) {
    for slot in PAGER_REQS.iter() {
        if !slot.active.load(Ordering::Acquire) {
            continue;
        }
        if slot.dv.load(Ordering::Relaxed) == dv as usize {
            slot.active.store(false, Ordering::Release);
        }
    }
}

/// pager 任务入口（link-user.ld 钉 `pager_entry` 段@0x1E000、栈顶 0x20000
/// ——kernel/src/main.rs X-3c-1 同值双改）。恒扫供给环：每活槽一供
/// 0x23(dv, sv, delta)——file 窗 = rootfs 恒等供给、零窗 = sv 0 内核零页
/// 臂（X-5 逐窗化；X-3c 的 dvf/dvz 双供对拆成两槽单供）。
/// X-6 锚窗扫圈：锚 = 最近供给命中槽（fn 内局部，boot 首供前无锚）——每圈
/// 锚槽最先、其余按锚+1 环绕原方向续扫；纯排序启发式，槽注销/复用无不变量
/// 要求，走查自愈；泊车全由内核池空 0x23 阻塞承担（本刀零新增用户态睡/
/// 唤醒——与被否决 NoneForVd-睡变体的本质区别：池空 = 无任何等供者，睡
/// 无饿他风险）。
/// 返值入账：rc==0 = 供上 1 页（PAGER_SUPPLIED 计数 + 锚更新本槽）；非 0
/// 忽略推进——EINVAL = 本窗无武装臂（X-5 过滤取刀 72e5789 起 `el0_take_for`
/// 只取属本 dv 的臂——他窗臂在池不烧不扰，-22 = NoneForVd 快跳推进；
/// 刀前旧语义「全局取货错配烧臂」= repro4 定谳的失配消耗舞，已灭）或
/// 陈旧槽（close 后句柄 EBADF），走查即自愈；无请求时 0x23 阻塞收货
/// （内核 EL0 pager 键，u64::MAX 帽 = 空闲 pager 零 CPU），全槽空才小睡。
/// **函数名 ≠ 段名**（dpgi_start/dpgi_entry 同款纪律）：dotless link_section
/// 与 no_mangle 符号同名 = rustc fat-LTO 双定义撞车（首版实踩：changed
/// binding to STB_GLOBAL）；内核按地址直跳（0x1E000），符号名无关紧要，
/// no_mangle 仅作防 DCE 根。
#[link_section = "pager_entry"]
#[no_mangle]
pub extern "C" fn pager_main() -> ! {
    // X-6 锚窗：最近供给命中槽（PAGER_REQS 索引）。Option 因 boot 首供前
    // 无锚；槽注销/复用不要求锚有效（miss 即走查自愈，下一 rc==0 归位）。
    let mut anchor: Option<usize> = None;
    // X-6 刀① boot 探测（一次性，圈外静序）：0x24(dv:0, n:1)——新核在册
    // 门败 -EBADF / 旧核未注册 -ENOTSUP。唯 -EBADF 立表形主路；其余任何
    // 返值（-95 / 异码）保守回退现行 0x23 单窗环（回退臂整保留——只在 pager
    // 线程里供给是设计态：池空时泊在内核等新臂落地；主线程的 serve 环里
    // 不留任何供给调用，见 `uu_run` 头注）。
    let probe = PagerWindow { dv: 0, sv: 0, delta: 0 };
    let table_mode = berry_pager_supply_mapped_table(&probe, 1) == BERRY_ERR_BAD_HANDLE;
    loop {
        PAGER_SWEEPS.fetch_add(1, Ordering::Relaxed);
        // 让位闸（X-3c-3）：dpg 自供族在跑 = 本 pager 静默（零供给调用，
        // 不入键竞速）；空转小睡同空闲臂。
        if PAGER_HOLD.load(Ordering::Acquire) {
            let mut t = 0u64;
            if berry_clock_read(CLOCK_MONOTONIC, &mut t) == 0 {
                let _ = berry_thread_sleep(t + PAGER_IDLE_POLL_NS);
            }
            continue;
        }
        let mut any = false;
        // 锚序扫圈（X-6）：圈首快照锚——圈中命中再锚只作下一圈起点（迭代
        // 内活读锚 = 新锚跳位与 i 递增双跳叠加，会跳槽/重复探测）。锚槽
        // 最先，其余按锚+1 环绕原方向续扫；无锚 = start 0，恰今日 0..N 序。
        let start = anchor.unwrap_or(0);
        if table_mode {
            // X-6 刀① 表形主路：圈首快照活槽按锚序纯旋转填表（512B 栈数组
            // ——设计 §2.3 落点），单发 0x24 多窗一次收货。rc 只报供页计数
            // 不报槽位 → 命中集不可知，锚不可精更新（None+rc>0 以圈首活槽
            // 近似「最近供给序」起点，rc==0 圈照旧）；rc<0 忽略推进（-22
            // 快跳 / -9 陈旧槽毒整批——unregister 先于 close 把毒界压到一
            // 圈，下一圈快照自愈；恒扫环口径与回退臂同义）。
            let mut tbl = [PagerWindow { dv: 0, sv: 0, delta: 0 }; PAGER_SLOTS];
            let mut k = 0usize;
            let mut first_active: Option<usize> = None;
            for i in 0..PAGER_SLOTS {
                let idx = (start + i) % PAGER_SLOTS;
                let slot = &PAGER_REQS[idx];
                if !slot.active.load(Ordering::Acquire) {
                    continue;
                }
                if first_active.is_none() {
                    first_active = Some(idx);
                }
                any = true;
                tbl[k] = PagerWindow {
                    dv: slot.dv.load(Ordering::Relaxed) as Handle,
                    sv: slot.sv.load(Ordering::Relaxed) as Handle,
                    delta: slot.delta.load(Ordering::Relaxed),
                };
                k += 1;
            }
            if k > 0 {
                let rc = berry_pager_supply_mapped_table(tbl.as_ptr(), k as u32);
                if rc > 0 {
                    // 供页数口径不变（X-6 刀0 仪器）：表批后按 rc 累加。
                    PAGER_SUPPLIED.fetch_add(rc as u64, Ordering::Relaxed);
                    if anchor.is_none() {
                        anchor = first_active;
                    }
                }
            }
        } else {
            // X-6 刀① 回退臂（现行 0x23 单窗环，整保留——旧核/探测未立形）：
            for i in 0..PAGER_SLOTS {
                let idx = (start + i) % PAGER_SLOTS;
                let slot = &PAGER_REQS[idx];
                if !slot.active.load(Ordering::Acquire) {
                    continue;
                }
                any = true;
                let dv = slot.dv.load(Ordering::Relaxed) as Handle;
                let sv = slot.sv.load(Ordering::Relaxed) as Handle;
                let delta = slot.delta.load(Ordering::Relaxed);
                // X-6 rc 入账：0 = 供上 1 页（吞吐计数 + 锚更新）；非 0 同今日
                // 语义忽略推进（-22 = NoneForVd 快跳 / -9 EBADF = 陈旧槽，自愈）。
                if berry_pager_supply_mapped(dv, sv, delta) == 0 {
                    PAGER_SUPPLIED.fetch_add(1, Ordering::Relaxed);
                    anchor = Some(idx);
                }
            }
        }
        if !any {
            let mut t = 0u64;
            if berry_clock_read(CLOCK_MONOTONIC, &mut t) == 0 {
                let _ = berry_thread_sleep(t + PAGER_IDLE_POLL_NS);
            }
            // clock 失败 = 契约面破（紧扫不睡）；供给正确性不依赖本臂。
        } else {
            // 活跃让步（见 PAGER_ACTIVE_YIELD_NS 注）。
            let mut t = 0u64;
            if berry_clock_read(CLOCK_MONOTONIC, &mut t) == 0 {
                let _ = berry_thread_sleep(t + PAGER_ACTIVE_YIELD_NS);
            }
        }
    }
}

#[link_section = ".text.entry"]
#[no_mangle]
pub extern "C" fn _start(console: Handle, env: usize) -> ! {
    CONSOLE_H.store(console as usize, core::sync::atomic::Ordering::Relaxed);
    // 06 号修窗件 1 后半：demo-face 门（内核 fw_cfg `opt/berry/demo-face` 读数
    // 经 spawn x1 env 旗标递入——内核 main.rs USER_ENV_DEMO_OFF 两侧对读
    // 镜像）。门关（env 位 0 置位）= B/A 演示半 + 'v' 稳态环整体让位：
    // echo/talker/echo2 不拉起（'d'/'v' 双环与 SVC ok/DEMO ok 标记随门缺席
    // ——OFF 态 idle 环的 svcmgr 税源清零）；ON 态（位清零）逐字零漂移。
    // PM 双服务/guifbd/wmd/launcher 预拉与全部 boot 自验不动（真服务非演示）。
    let demo_off = env & USER_ENV_DEMO_OFF != 0;
    DATA_MMIO.store((env >> 32) as u32, Ordering::Relaxed);
    // 开机双模式 §9：生产形旗（bit1 = `noktest` 在席）——首段单写，此后全程只读。
    // 置位 = 自检走查整段不跑（见 USER_ENV_PROD_FORM 注与 run_rootfs_child 内各门）。
    PROD_FORM.store(env & USER_ENV_PROD_FORM != 0, core::sync::atomic::Ordering::Relaxed);
    // CLI/GUI 分离：GUI 服务关旗（bit2 = rootfs 内 `gui = false`）——同首段单写。
    if env & (1 << 4) != 0 { DESKTOP_KEYS.store(0x0001_000a, Ordering::Relaxed); }
    GUI_OFF.store(env & USER_ENV_GUI_OFF != 0, core::sync::atomic::Ordering::Relaxed);
    // 调度审计 S27：回读等待门（bit3 = `opt/berry/itwait`）——只在开机批形生效。
    IT_WAIT_ON.store(env & USER_ENV_IT_WAIT != 0, core::sync::atomic::Ordering::Relaxed);
    // X-3c-3：demand 装载钩子面开张（pager 任务已由内核 boot 直拉——
    // main.rs X-3c-1；此后本服务 spawn_rootfs_elf 走 congruent→demand
    // 路，bsh 链接副本无钩子恒 eager = exec 面零漂移隔离）。
    set_demand_hooks(pager_register, pager_unregister);
    // C-3 段①：拉起账本开卷——svcmgr 自身行（报告者恒 alive；裸跑也记，
    // 表零消费者无害）。
    ps_reg(b"svcmgr", psp::STATE_ALIVE, 0);
    // end0 = 0 表示演示门关（稳态环据此跳过 echo 往返 + 'v'——见尾部 loop）。
    let mut end0 = 0 as Handle;
    let mut buf = [0u8; 8];
    let req = ECHO_REQ.to_le_bytes();
    if !demo_off {
        // ---- B 半：echo 服务 + ECHO_REQ 往返 + `SVC ok` ----
        let (e0, end1) = channel_pair();
        spawn_child(ECHO_BIN, end1);
        ps_reg(b"echo", psp::STATE_ALIVE, 0); // 常驻（稳态 'v' 往返对端）
        end0 = e0;
        // echo 契约臂的私有通道：对端 DEAD（send_retry 返 false）= `SVC ok`
        // 无从打起——照旧自陷（标记缺失 = smoke FAIL 兜底），不因 DEAD 降级
        // 而静默。
        if !send_retry(end0, req.as_ptr(), 8) {
            trap();
        }
        roundtrip(end0, &mut buf, &req);
        let _ = send_retry(console, SVC_OK.as_ptr(), 7);

        // ---- A 半：talker + echo2，交接双 handle ----
        let (s1, t1) = channel_pair();
        spawn_child(TALKER_BIN, t1);
        ps_reg(b"talker", psp::STATE_ALIVE, 0); // 常驻（交接后持双 handle 等待）
        let (t2, e2) = channel_pair();
        spawn_child(ECHO_BIN, e2);
        ps_reg(b"echo2", psp::STATE_ALIVE, 0); // 常驻（talker 链对端）
        let mut gift = [0 as Handle; 2];
        // TRANSFER：dup 结果随 channel_send 迁交（send 随行预检执法——Zircon
        // 模型「新 handle 默认携位」，dup 只紧不松故掩码须显式保位）。
        if berry_handle_duplicate(console, RIGHT_SEND | RIGHT_TRANSFER, &mut gift[0]) != 0 {
            trap(); // 先复制再送：send 会 take 走句柄，原值须留给稳态
        }
        gift[1] = t2; // echo2 对端随消息交付 talker
        let payload = 0u64; // 纯载体，talker 不看内容
        if berry_channel_send(s1, payload.to_le_bytes().as_ptr(), 8, gift.as_ptr(), 2) != 0 {
            trap(); // 交接件未入队 = A 半链断
        }
    }

    // ---- G-eco-c/d：rootfs VMO 消费（流式步进 → ELF 泵送 → rootfs 程序）----
    // 裸跑（just run / smoke 相）无 rootfs：get_size -EBADF → 静默跳过，
    // 上述 4-5b/4-6 契约零扰动；带 rootfs（just run-rootfs / smoke rootfs
    // 相）→ hello + stdhello 各自拉起（`ECO ok` 第 24 标记 / 子自打
    // `STD ok`、`STD err ok`——G-eco-d d-1c）。
    let mut fs_child = None;
    run_rootfs_child(console, &mut fs_child);

    // The FAT desktop has already sent APP_LIST, ahead of its first fs RPC.
    // The catalog is now measured and the walk's four scratch windows are free.
    // Give that one read a turn before the long post-boot probes; never wait for
    // a late launcher, or accept a spawn before supervision starts.
    if !prod_form() {
        app_serve_one(console, true);
    }
    post_boot_checks(console);
    supervise(console, end0, fs_child)
}

// Do not reserve test scratch across the rootfs walk or the service loop.
#[inline(never)]
fn post_boot_checks(console: Handle) {
    // —— 开机双模式 §9（任务书 V5）：生产形自检走查整段不跑——dns/tcp/ps/bc/feeddead/
    //    thr/dpg/input/DPGS/DPGN/DPGF/bench/foot/dpgx/x5 十五臂全在门内（逐臂副作用读码：
    //    零稳态依赖，清单见 services-report 依赖表；PagerHold 只在 dpg 族内取放，门关即不再
    //    发生）。ktest 形（`noktest` 缺席）照旧逐臂跑，标记面零漂。
    if !prod_form() {
        // ---- P6 A-8c：vnet 服务消费自验（`DNS ok addr=127.0.0.1`，rootfs 相
        // 第 18 标记）。此刻 vnet 预拉已久（即便自验未毕，请求入队深度 8，
        // serve() 起来即收）；裸跑 NET_A==0 静默跳过零扰动。----
        dns_selftest(console);

        // ---- T-d：TCP 服务化消费自验（`TCPS ok echo=64`，rootfs 相第 20 标记）
        // ——netdproto 三 op OPEN/ROUNDTRIP/CLOSE 经 vnet 常驻服务走一轮回显
        // （echod 由 recipe 起，与 vnet 自验 `TCP ok` 同一宿主服务）；裸跑
        // NET_A==0 静默跳过零扰动。----
        tcp_selftest(console);

        // ---- C-3 段①：ps 查询 RPC 自验（`PS ok n=`）——此刻常驻全员在位、
        // app 批/stdhello 已收口（账本状态稳定）。裸跑档缺静默跳过零扰动。----
        ps_selftest(console);

        // ---- C-3 段②：berryctl v0 自验（`BC ok`）——ver/ps/mem 三子命令
        // 全跑通（psproto 三 op 服务面 + 渲染行断言）。裸跑档缺静默跳过。----
        bc_selftest(console);

        // ---- 轮 07：桌面控制模式由只读哨兵 + boot form 决定。桌面-rt
        // 与 steady 互斥，gui=false 只跑 PlugModel 协议模型，不会拉四链。----
        match desktop_control_mode(1) {
            DesktopControlMode::RtBoot => {
                if !desktop_rt_test(console) { eco_line(console, b"rt fail"); }
            }
            DesktopControlMode::PlugModel => desktop_selftest(console),
            DesktopControlMode::Disabled | DesktopControlMode::Steady => {}
        }

        // ---- 通道 DEAD 错误面清偿：feeder 对端 DEAD 端到端自验（`FEEDDEAD ok`）
        // ——子先退不反杀 spawner（berry-exec `feed_all` 的 PeerGone 臂）。裸跑档
        // 无 `bin/fail` 静默跳过零扰动；账本不入册（PS ok n= 零漂移）。----
        feeddead_selftest(console);

        // ---- T-1 §2：进程内多线程消费面自验（`THR ok`，rootfs 相第 36 标记）
        // ——thrchild 内嵌镜像，bootstrap 自句柄形态（dup(hp, MANAGE|DUPLICATE|TRANSFER)
        // 经 process_start x0 递入子表），父侧等 Process TERMINATED + 真码 7。
        // 镜像内嵌零 rootfs 依赖 = 裸跑/EFI 路同打；链内坏面 = eco 降级行 +
        // 标记缺失（smoke FAIL 兜底）；账本不入册（hexyl 同例——PS ok n= 零
        // 漂移）。----
        thr_selftest(console);

        // ---- G4-2：pager 服务首形消费自验（`DPGP ok`，rootfs 相第 47 标记）
        // ——dpgp 内嵌镜像跨进程供给形（本服务即 pager：0x21 阻塞收货给子
        // demand 页），bootstrap=0 零句柄形态。镜像内嵌零 rootfs 依赖 = 裸跑/
        // EFI 路同打；链内坏面 = eco 降级行 + 标记缺失（smoke FAIL 兜底）。----
        dpg_selftest(console);
        input_selftest(console); // GUI-4 段②：boot 期 input 域 SUBSCRIBE 自验（INPUT ok）

        // ---- G4-3 C-lite：缺页风暴自愈 N=4（`DPGS ok n=4`，rootfs 相第 49
        // 标记）——共享三 VMO × 4 子并发首触：K=8 槽池各自认领 + 供给毕定向
        // 唤（B-1 键化后实况——C-lite 时代的单槽盲覆写/广播错醒面已退役，本
        // 测留作键化路径回归车）；4× join 7 within 帽。镜像内嵌零 rootfs 依赖
        // = 裸跑/EFI 路同打；链内坏面 = eco 降级行 + 标记缺失（smoke FAIL
        // 兜底）。----
        dpg_storm(console);

        // ---- G4-3 B 刀：0x21 四早退负序（`DPGN ok n=4`，rootfs 相第 50
        // 标记）——键化后拒绝面单点化：①门（无 SET_POLICY → -EACCES）
        // ②对齐（soff=1 → -EINVAL）③commit（未提交源 → -EBADSTATE + join 9
        // 供给先行实锚）④身份验（异 VMO → -EINVAL + 正调自愈 join 7）。
        // 镜像内嵌零 rootfs 依赖 = 裸跑/EFI 路同打；链内坏面 = eco 降级行 +
        // 标记缺失（smoke FAIL 兜底）。----
        dpgn_selftest(console);

        // ---- G4-3 C-full：缺页 soak 满配 N=15（`DPGF ok n=15` + C-4 回卷
        // `DPGF2 ok n=3`）——16 槽登记恰满 + K=8 溢出首压 + CONC-1 真跨核 +
        // MECH-1 convoy 轮供。**cpio 具名文件 `dpgf.on` 门控**：正装 rootfs/
        // run/smoke/EFI 缺席 = 静默跳过零扰动零新标记（rootfs 相 50 / 主
        // smoke 78 / EFI 36 计数零漂——变体卷 = tools/smoke-dpgsoak.sh 专属）；
        // 链内坏面 = eco 降级行 + 标记缺失（smoke FAIL 兜底）。----
        dpgf_selftest(console);
        // G4-3 D/E 刀（bench.py --dpg 通道）：dpgb.on = D 首触延迟 p50/p99 /
        // dpge.on = E footprint 差分（soakmon pages= 心跳）——cpio 具名门同
        // dpgf.on 族，正装缺席静默零扰动。
        dpg_bench(console);
        dpg_foot(console);
        // G4 X-4：E 面 exec 装载差分（dpg_foot 同形帧、真 exec 消费者版）——
        // `dpgx.on` 门（bench E 臂 rootfs 专递，正装/smoke 缺席整段静默零漂移）。
        dpgx_foot(console);
        // G4 X-5：同形帧、现役 musl 多段族版（hexyl/grep 双件两胎）——`x5.on`
        // 门（bench E2 臂 rootfs 专递；多段 k 表逐窗分解新路的首个现役差分面）。
        x5_foot(console);
        // 轮 07 续片：仅 Steady 模式装配持久 desktop 端点。放在自检末尾：
        // 此刻四链/监督面全部在位，驱动子进程 spawn 后即进入 supervise
        // 稳态期由 loop 服务其帧；RtBoot 不得叠放到 steady。
        if desktop_control_mode(1) == DesktopControlMode::Steady {
            desktop_steady_arm(console);
        }
        // 轮 08 续片：受控重启入口装配（etc/svcctl-reload 哨兵门——同形）。
        svcctl_reload_arm(console);
    }
}

// Startup includes deep app/ELF scans. Keep steady-state wait buffers and
// inlined supervisor frames off that call chain on the fixed boot stack.
#[inline(never)]
fn supervise(console: Handle, end0: Handle, mut fs_child: Option<ChildHandles>) -> ! {
    let mut tree_probe = tree_probe::tree_steady_arm(console);
    let mut fs_diag = false;
    let mut buf = [0u8; 8];
    let req = ECHO_REQ.to_le_bytes();
    // ---- 稳态：节流 + 实证往返 + 'v'（每个 'v' = 一次 ECHO_REQ 往返）+
    // GUI-8 段② 双插面（裁决二/四-d，guifbd wait_many 多路先例）：app 域
    // serve 泵（APP_SVC READABLE——命中帧消化毕续泵至 -EAGAIN 静默）+
    // launcher 监督探活 + SPAWN 活子探活/drain（app_supervise，M-C 异步
    // 收口的稳态兑现点）。无头也并等已装配的 fsmgr；裸跑无服务仍走原空集分支。
    // 必等 n≤1+5+APP_SPAWN_LIVE_MAX+1=13：
    // svc READABLE + launcher/wmd/guifbd/inputd/fsmgr 五 hp TERMINATED + 每活子
    // hp TERMINATED；有等通道的稳态诊断行时再加一路 console WRITABLE——余下
    // 名额给活子 out_s READABLE 的唤醒提示（drain 唤醒面——EOF 后停挂；排
    // 满时每条都在，排不满时轮转，见 wakehints），总路数 ≤ 内核上限 16）——deadline =
    // now+APP_IDLE_CAP_NS（guifbd min(vb_next, cap) 退化形：节流是忙 spin
    // 非时点，无可对齐的下轮点）；到点 = 合法空闲重臂（真断链面 recv 错码
    // 照 trap——app_serve_one/app_supervise 内执法）。----
    let v = [b'v'];
    loop {
        // 06 号修窗件 1 后半：演示环（throttle 忙转 + echo 往返 + 'v'）只属
        // 演示链——end0==0（门关）整体跳过；throttle 是纯忙环节流器非时点，
        // 门关态圈速兜底改由尾部长睡/并等承担（见 loop 尾）。
        if end0 != 0 {
            throttle();
            // echo 稳态对端断供 = 链断（`wait` 的 WTDIE + trap 同口径）——
            // DEAD 不降级、不自掩。
            if !send_retry(end0, req.as_ptr(), 8) {
                trap();
            }
            roundtrip(end0, &mut buf, &req);
            let _ = send_retry(console, v.as_ptr(), 1);
        }
        // poll-first：先收干再并等（guifbd 三路同序）；SPAWN 帧异步形
        // （M-C）：拉起即 ACK、收口尾入 APP_CHILDREN——app_supervise 探
        // 活兑现，echo/监督零长停。
        // 先摘旧端再分派；持续有帧时也在帧间检查，避免饿死监督。
        // Drain the independent UserDebug gift before app-domain traffic so a
        // busy launcher cannot starve the runtime-isolation evidence channel.
        runtime_debug_serve(console);
        loop {
            runtime_debug_serve(console);
            // Desktop steady requests must be serviced at the same poll
            // cadence as app output.  Starting the online layer creates
            // continuous GUI frames; waiting until the app drain reaches
            // EAGAIN would starve the status frame after install.
            desktop_steady_serve(console);
            if let Some(code) = svcmgr::fs_watch::collect(
                &mut fs_child,
                |child| {
                    let mut obs = 0u64;
                    match berry_object_wait_one(child.hp, SIGNAL_TERMINATED, 0, &mut obs) {
                        BERRY_ERR_AGAIN => false,
                        0 if obs & SIGNAL_TERMINATED != 0 => true,
                        _ => trap(),
                    }
                },
                &FS_CONTROL,
                &FS_A,
                |h| {
                    if berry_handle_close(h) != 0 {
                        trap();
                    }
                },
                // 已命中 TERMINATED；reap 失败沿用 launcher 的非零兜底。
                |child| child.reap().unwrap_or(1),
            ) {
                ps_exit(b"fsmgr", code);
                fs_diag = console != 0;
            }
            svcmgr::fs_watch::flush(&mut fs_diag, &mut ConsolePort(console));
            if !app_serve_one(console, false) {
                break;
            }
        }
        // 轮 07 续片：稳态 desktop 帧/stdout/驱动子清场（无哨兵时零开销短路）。
        desktop_steady_serve(console);
        // 轮 08 续片：稳态 reload 帧/stdout/驱动子清场（同形；无哨兵零开销）。
        svcctl_reload_serve(console);
        tree_probe::tick(&mut tree_probe, console);
        // Direction 4.7: once the four GUI children form a complete set, a
        // single crash must roll the dependent siblings back through the 4.3
        // ledger before the whole set is started again.  The legacy per-child
        // supervisors remain the partial-set fallback (trimmed/headless or a
        // previously degraded boot), but never race the set-level recovery.
        let selfhealed = desktop_selfheal_supervise(console);
        if !selfhealed {
            launcher_supervise(console);
            // I2：wmd 监督探活（poll 形同上——死亡面一次重启帽内重拉）。
            wmd_supervise(console);
            // B1：guifbd/inputd 监督探活（poll 形同上——单点零监督面根治，
            // 死亡面一次重启帽内重拉；总审计 P0 两弃柄面的现役执法点）。
            guifbd_supervise(console);
            inputd_supervise(console);
        }
        app_supervise(console);
        // AM-2e：压力沿观测桥（机制→消费第一段真线；真梯度策略挂 v2 am，
        // 本刀只落消费沿观测，恢复沿不做）。载形 = 周期自检点 deadline=0
        // poll 探针（提案候选①消费原语 `object_wait_one` 的退化形），不进
        // 下方 wait_many 面——GUI-8 段② 多插面的槽序/分派/n==0「三路皆空
        // 保纯 echo 紧环」语义零触碰。门 = PRESSURE_ARMED（boot 装载断言
        // 臂起，仅 GOP+rootfs 相）：rootfs/裸跑相零调用零输出零行为漂移；
        // GUI 相无 memhog 注入内核恒不跨阈置位 → 现役 smoke 面恒静默
        // （观测行只在真压力沿出现——静默性论证）。位为粘滞边沿（内核
        // 跨阈置位、消费清位，ktest AM2B-K 钉翻卷语义）⇒ poll 不丢沿，
        // 观测迟延 ≤ 一圈（空闲并等帽 10s 内）。命中 1<<40（PRESSURE_P1
        // ——partial；1<<41 预留不清）→ eco 观测行 → 自清位（object_signal
        // clear 面 = am 边沿协议消费动作）。观测行走 eco_note 族（非标记
        // 诊断族）：'pressure p1' 11B ≤ 18B 截断窗、整行 17B ≤ 24B 行窗
        // ——长度由 why.len() 现算非手排定长（§A145 雷结构性规避）。
        // poll 非 0 非 -EAGAIN = 表/右漂移链断 → trap（A-3 口径；deadline=0
        // 恒无超时面，-EAGAIN = 空闲心跳）。
        if PRESSURE_ARMED.load(Ordering::Relaxed) != 0 {
            let mut pobs = 0u64;
            let h_pressure: Handle = H_PRESSURE_EFF.load(Ordering::Relaxed) as Handle;
            let ps = berry_object_wait_one(h_pressure, PRESSURE_P1, 0, &mut pobs);
            if ps == 0 {
                eco_note(console, b"pressure p1");
                if berry_object_signal(h_pressure, PRESSURE_P1, 0) != 0 {
                    trap(); // 清位面链断（boot 探针后才可能——表/右漂移）
                }
            } else if ps != BERRY_ERR_AGAIN {
                trap();
            }
        }
        let svc = APP_SVC.load(Ordering::Relaxed);
        // SAFETY: LAUNCHER_CHILD 单线程独占（boot arm / 本 loop 不交叠）。
        let lhp = match unsafe { &*core::ptr::addr_of!(LAUNCHER_CHILD) } {
            Some(c) => c.hp,
            None => 0,
        };
        // SAFETY: WMD_CHILD 单线程独占（boot arm / wmd_supervise / 本 loop
        // 不交叠——LAUNCHER_CHILD 同纪律）。I2：wmd hp 入并等集 = 死亡沿
        // 即刻唤醒（lhp 同形；不入则圈速兜底 APP_IDLE_CAP_NS 10s 内——
        // 并等面仍零结构性新增：poll 探活本就每圈先行）。
        let whp = match unsafe { &*core::ptr::addr_of!(WMD_CHILD) } {
            Some(c) => c.hp,
            None => 0,
        };
        // SAFETY: GUIFBD_CHILD/INPUTD_CHILD 单线程独占（boot arm / 各
        // supervise / 本 loop 不交叠——WMD_CHILD 同纪律）。B1：两 hp 入
        // 并等集 = 死亡沿即刻唤醒（whp 同形；poll 探活本就每圈先行）。
        let ghp = match unsafe { &*core::ptr::addr_of!(GUIFBD_CHILD) } {
            Some(c) => c.hp,
            None => 0,
        };
        let ihp = match unsafe { &*core::ptr::addr_of!(INPUTD_CHILD) } {
            Some(c) => c.hp,
            None => 0,
        };
        // SAFETY: APP_CHILDREN 只读共享面（app_supervise 独占借用已释）。
        let children: &[Option<AppSpawnTail>] = unsafe {
            core::slice::from_raw_parts(
                core::ptr::addr_of!(APP_CHILDREN) as *const Option<AppSpawnTail>,
                APP_SPAWN_LIVE_MAX,
            )
        };
        let mut hs = [0 as Handle; wakehints::WAIT_MANY_MAX];
        let mut sigs = [0u64; wakehints::WAIT_MANY_MAX];
        let mut n = 0usize;
        if svc != 0 {
            hs[n] = svc;
            sigs[n] = SIGNAL_READABLE;
            n += 1;
        }
        // 轮 07 续片：稳态 desktop 通道（etc/desktop-steady 哨兵门内才非 0）。
        let dsteady = DESKTOP_STEADY_SVC.load(Ordering::Relaxed) as Handle;
        if dsteady != 0 {
            hs[n] = dsteady;
            sigs[n] = SIGNAL_READABLE;
            n += 1;
        }
        // 轮 08 续片：受控重启通道（etc/svcctl-reload 哨兵门内才非 0）。
        let rload = SVCCTL_RELOAD_SVC.load(Ordering::Relaxed) as Handle;
        if rload != 0 {
            hs[n] = rload;
            sigs[n] = SIGNAL_READABLE;
            n += 1;
        }
        // 生产形与上面两个自检端点互斥：复用两席，分别等退出和输出。
        if let Some(probe) = &tree_probe {
            hs[n] = probe.child.hp;
            sigs[n] = SIGNAL_TERMINATED;
            n += 1;
            hs[n] = probe.out;
            sigs[n] = SIGNAL_READABLE;
            n += 1;
        }
        if lhp != 0 {
            hs[n] = lhp;
            sigs[n] = SIGNAL_TERMINATED;
            n += 1;
        }
        if whp != 0 {
            hs[n] = whp;
            sigs[n] = SIGNAL_TERMINATED;
            n += 1;
        }
        if ghp != 0 {
            hs[n] = ghp;
            sigs[n] = SIGNAL_TERMINATED;
            n += 1;
        }
        if ihp != 0 {
            hs[n] = ihp;
            sigs[n] = SIGNAL_TERMINATED;
            n += 1;
        }
        if let Some(child) = &fs_child {
            hs[n] = child.hp;
            sigs[n] = SIGNAL_TERMINATED;
            n += 1;
        }
        // 必等先排（至多 1 + 5 + APP_SPAWN_LIVE_MAX + 1 路——常量处的编译期断言
        // 保证留得出提示的名额）：每活子的退出句柄在这里。
        for c in children.iter().flatten() {
            hs[n] = c.child.hp;
            sigs[n] = SIGNAL_TERMINATED;
            n += 1;
        }
        // 有等通道的稳态诊断行（apptail::SteadyDiag）时把 console 的 WRITABLE 也挂进并等集：
        // 通道一有空位就醒，下一圈 app_supervise 开头补发——不等空闲帽（那会是 10 秒）。
        if console != 0 && (fs_diag || children.iter().flatten().any(|c| c.diag.pending())) {
            hs[n] = console;
            sigs[n] = SIGNAL_WRITABLE;
            n += 1;
        }
        // 活子输出通道的唤醒提示：名额是内核上限减已排路数，排得满时每条都在
        // 并等集里（四个活子的旧形）；排不满时按轮转分、排不进的等下一圈
        // （wakehints 模块头注）。提示不承担排干——每圈 app_supervise 本就对
        // 每个活子做机会性非阻塞 drain；它只决定有人写时醒得及不及时。
        let out_overflow = if n < wakehints::WAIT_MANY_MAX {
            let mut open = [0 as Handle; APP_SPAWN_LIVE_MAX];
            let mut n_open = 0usize;
            for c in children.iter().flatten() {
                if c.out_s != 0 && !c.eof_seen {
                    open[n_open] = c.out_s;
                    n_open += 1;
                }
            }
            let mut cursor = APP_OUT_HINT_CURSOR.load(Ordering::Relaxed);
            let (k, of) = wakehints::place(
                &open[..n_open],
                wakehints::WAIT_MANY_MAX - n,
                &mut cursor,
                &mut hs[n..],
                &mut sigs[n..],
            );
            APP_OUT_HINT_CURSOR.store(cursor, Ordering::Relaxed);
            n += k;
            of
        } else {
            false
        };
        if n != 0 {
            // 「见过窗」早看的步进（SV-1）：有活实例还没见过窗、没报过没建窗、也没在
            // 早看上失败过时，等待帽夹到 APP_WIN_POLL_NS，且不超过它离 10 秒拍点的
            // 剩余时间——每圈监督查一次会话（查到窗即不再夹）。
            let t_now = now();
            let mut cap = APP_IDLE_CAP_NS;
            for c in children.iter().flatten() {
                if !c.win_seen && !c.nowin_reported && c.wm_sid != 0 && c.nowin_tries == 0 {
                    let rem = APP_NOWIN_CAP_NS.saturating_sub(t_now.saturating_sub(c.spawn_ns));
                    cap = cap.min(rem.min(APP_WIN_POLL_NS).max(APP_WIN_POLL_MIN_NS));
                }
            }
            // 有开着的输出通道这一圈排不进并等集：把帽夹短，有人写也及时排干
            // （否则要等别的事件或 10 秒空闲帽）。
            if out_overflow {
                cap = cap.min(wakehints::APP_OUT_POLL_NS);
            }
            let mut idx = 0usize;
            let mut obs = 0u64;
            let s = berry_object_wait_many(
                hs.as_ptr(),
                sigs.as_ptr(),
                n,
                t_now + cap,
                &mut idx,
                &mut obs,
            );
            if s != 0 && s != BERRY_ERR_TIMEDOUT {
                trap(); // 到点 = 空闲重臂；余错 = 死亡面（guifbd 同口径）
            }
        } else if end0 == 0 {
            // 06 号修窗件 1 后半：演示门关 + 三路皆空 = 纯停泊长睡（帽同
            // APP_IDLE_CAP_NS——throttle 忙环已随门让位，圈速兜底由本臂
            // 承接；真事件面〔APP_SVC 接入/launcher 起〕由下一圈 n!=0 并等
            // 接管，10s 帽内自愈）。clock 失败 = 契约面破（紧扫不睡——pager
            // 空闲臂同口径）；供给正确性不依赖本臂。
            let mut t = 0u64;
            if berry_clock_read(CLOCK_MONOTONIC, &mut t) == 0 {
                let _ = berry_thread_sleep(t + APP_IDLE_CAP_NS);
            }
        }
    }
}

/// 建通道对 = `berry_exec::channel_pair`（A-2 迁出；两端均授
/// SEND|RECV|DUPLICATE，返回 (本端, 交接端)）。

/// 拉起一个子进程：process_create 双出参 → 2 页 VMO（镜像首页 + 零栈页）
/// → vmar_map@0x1000（rights 恰 READ|WRITE）→ thread_create →
/// process_start(entry=0x1000, sp=0x3000, bootstrap)——bootstrap 随 start
/// 迁入子表（子入口 x0 = 子表新值），close 原值必 -EBADF（迁移自证）。
fn spawn_child(image: &[u8], bootstrap: Handle) {
    let mut hp = 0 as Handle;
    let mut hv = 0 as Handle;
    if berry_process_create(0, 0, &mut hp, &mut hv) != 0 || hp == 0 || hv == 0 {
        trap();
    }
    let mut vmo = 0 as Handle;
    if berry_vmo_create(CHILD_MAP_LEN as u64, 0, &mut vmo) != 0 || vmo == 0 {
        trap();
    }
    if berry_vmo_commit(vmo, 0, CHILD_MAP_LEN as u64) != 0 {
        trap();
    }
    if berry_vmo_write(vmo, image.as_ptr(), 0, image.len()) != 0 {
        trap();
    }
    let mut vaddr: usize = CHILD_ENTRY; // 映射基址提示（in-out 槽预写）
    if berry_vmar_map(hv, 0, vmo, 0, &mut vaddr, CHILD_MAP_LEN, RIGHT_READ | RIGHT_WRITE) != 0 {
        trap();
    }
    let mut ht = 0 as Handle;
    if berry_thread_create(hp, 0, &mut ht) != 0 || ht == 0 {
        trap();
    }
    if berry_process_start(hp, ht, CHILD_ENTRY, CHILD_SP, bootstrap, core::ptr::null()) != 0 {
        trap();
    }
    if berry_handle_close(bootstrap) != BERRY_ERR_BAD_HANDLE {
        trap(); // 迁移自证：原值必须已作废
    }
}

// ---- G-eco-c/d：rootfs 消费（流式步进 + 段泵送——d-1b 纯函数面的消费端） ----

/// rootfs VMO 定值 = boot 第 2 插（main.rs `assert_eq!` 同源硬编——
/// console endU 首插 0x0001_0001 之后）。rights 仅 READ（vmo_read/get_size 面）。
const H_ROOTFS: Handle = 0x0001_0002;

/// bsh stdin 端（endB2）= boot 第 3 插定值（console 首插 / rootfs VMO 第 2
/// 插之后；main.rs `assert_eq` 同源硬编）。**仅 rootfs 相有效**——裸跑
/// rootfs 槽缺席顺延为 0x0001_0002，但本 arm 在无 rootfs 时早退永不走
/// （run_rootfs_child 开头 get_size 即返）。rights RECV 随 env 块迁移原样
/// 进 bsh 表（fd0）。A-2。
const H_BSH_STDIN: Handle = 0x0001_0003;

/// MMIO 窗口 VMO（virtio-mmio 整窗 32 槽 = 4 页）= boot 第 4 插定值（P6
/// A-2，rootfs_present 门内——main.rs `assert_eq!` 同源硬编；console 首插
/// / rootfs VMO 第 2 / endB2 第 3 之后）。rights R|W|MAP（vmar_map 的 vmo
/// 侧门 = MAP|READ|WRITE 恰集）。**map 不 take**——本表恒持原值（子进程
/// 只拿映射不拿 handle；子退出 reap unmap 后 mapcnt 归零，本表不关 = v1
/// 常驻泄漏政策，防销毁性 close -EBUSY 面纠缠）。A-2。
const H_MMIO: Handle = 0x0001_0004;

/// fb 窗口 VMO（GOP framebuffer → MMIO 映射窗）= boot 第 5 插定值（GUI-1；
/// **EFI-GOP 路才有**——`-kernel` 路零插表，探测即降级）。rights R|W|MAP
/// （H_MMIO 同集）；**map 不 take**——本表恒持原值（H_MMIO 同款 v1 常驻
/// 泄漏政策）。guifbd 预拉段探测门 = `vmo_get_size` 失败（-EBADF）= 非
/// EFI 路 → 一行降级不 spawn。
const H_FB: Handle = 0x0001_0005;

/// fb 几何 info VMO（五域 u64 LE 40B：fb_pa/w/h/stride/fmt）= boot 第 6
/// 插定值（GUI-1；同路门控）。rights 仅 READ（vmo_read 面）。随 env 块
/// extras[0] **take 迁入** guifbd 表（libc `gift2_h()`——rootfs_h 同槽
/// 别名惯例；用完即弃，svcmgr 表不再留）。
const H_FBINFO: Handle = 0x0001_0006;

/// console fan-out 上屏端 endB_fb = boot 第 7 插定值（GUI-1 段②；同路
/// 门控——fb VMO 5/info 6 之后）。rights 仅 RECV（guifbd 只收不回发 = 无
/// 回环风暴）。随 env 块 extras[1] **take 迁入** guifbd 表（libc
/// `gift3_h()`——blk_h 同槽别名惯例）；console 侧对端持 SEND best-effort
/// 转发（满丢弃计数，见内核 console 任务体）。
const H_FBPIPE: Handle = 0x0001_0007;

/// AM-2b 系统压力 Event = boot 第 8 插定值（endB_fb 7 之后；内核在 GOP
/// 相位内 dup 进本表——非 GOP 相槽缺席 -EBADF，fb/virtio 惯例）。rights
/// SIGNAL|DUPLICATE（`event_create` 出生授同口径；SIGNAL = 消费侧
/// `object_signal` 自清位面，DUPLICATE = 迁交侧再 dup 面）。恒持原值不
/// close（留表即留命，H_FB 同款 v1 政策）。**AM-2e 起最小消费**：稳态
/// loop 周期自检点 deadline=0 poll 观测 1<<40 沿 → eco 观测行 + 自清位
/// （边沿协议消费沿；恢复沿/真梯度策略挂 v2 am——am 成形经 env 块
/// extras take 迁交，契约 = `.agents/plans/am/design.md` v0.4.0
/// 「压力信号」节：自清位 + 窗口长 deadline 再等）。
/// v4 刀3（boot gifts 解耦 GOP）后压力槽位相感知：fb 相仍 0x0001_0008
/// （原定值零漂移）；无 fb 相（rootfs-无-GOP/CLI）= 紧随 mmio 第 4 插
/// 0x0001_0005。装载块按 H_FB 探针解析写入 H_PRESSURE_EFF；本常量保留
/// 为 fb 相定值锚（文档与断言口径）。
const H_PRESSURE: Handle = 0x0001_0008;

/// 压力 Event 相感知生效槽（boot 装载块解析后写入；0 = 未解析（裸相
/// ——装载块不执行，稳态 poll 门恒闭零漂移））。稳态 loop 与装载探针
/// 同源读本值——槽 5 的类型即相真值（fb VMO vs 压力 Event）。
static H_PRESSURE_EFF: AtomicU32 = AtomicU32::new(0);

/// 压力 Event 的 partial 跨阈用户位（内核 70ms 窗 θ_p 10% 停顿占比判据
/// 跨阈置位——提案候选①协议定值）。1<<41 complete 跨阈位**预留——登记
/// 不置位也不清**（full 判据需 waiter 深度跟踪，挂实测定标后再裁）。
/// 高 32 位用户位面（`object_signal` 只收高 32 位——低 32 位内核派生
/// 保留）。
const PRESSURE_P1: u64 = 1 << 40;

/// AM-2e 观测门：boot 装载断言探针过（GOP+rootfs 相——H_PRESSURE 在席
/// 且持 SIGNAL 右）臂起 1；rootfs/裸跑相装载块整段不执行 → 恒 0 = 稳态
/// poll 门恒闭（零调用零输出零行为漂移）。NET_A 族语义：0 = 该相无此
/// 源，静默跳过。
static PRESSURE_ARMED: AtomicU32 = AtomicU32::new(0);

/// VER 版本身份 VMO = boot 第 9 插定值（第 8 插 H_PRESSURE 之后；内核 fb
/// GOP 相位内 sysver VMO 进本表——非 GOP 相槽缺席 -EBADF，fb/virtio 惯例）。
/// rights 仅 READ（版本面禁写——vmo_write 放宽面拒；权限在 handle 不在
/// 对象，内核侧 boot 即写即交不留柄）。恒持原值不 close（H_FB 同款 v1
/// 常驻政策）。ver-hard 起对拍消费：[`ver_check`]（fb 相门内，kernel
/// sysver VMO × rootfs .berryver 烙印三元组对拍——eco: VER ok/mix
/// 观测行，非标记族）。
/// v4 刀3 后版本槽位相感知：fb 相仍 0x0001_0009；无 fb 相 = 0x0001_0006
/// （压力 5 之后）。装载块解析写入 H_VER_EFF，ver_check 消费生效值。
const H_VER: Handle = 0x0001_0009;

/// 版本 VMO 相感知生效槽（同 H_PRESSURE_EFF 口径；0 = 裸相未解析）。
static H_VER_EFF: AtomicU32 = AtomicU32::new(0);

/// sim-S1 M2-b：boot 手搭 sim 礼物对之**帧通道 RECV 端**第 5 插定值
/// （`-kernel`+rootfs+fw_cfg `opt/berry/simdev` 门开相——task_simcon 转发
/// 的 UART1 字节流对端）。**与 [`H_FB`] 同值异相**：fw_cfg 具名键在 EFI 路
/// 不可见 → 门恒闭 → 两相结构性互斥，boot 侧 assert 绊网（并存即 boot 期
/// 炸响，设计 v1.1 §4.4）。随 env 块 `stdin_handle` **take 迁入**
/// simbattery 表（fd0，libc `stdin_h()`）。
const H_SIM_RX: Handle = 0x0001_0005;

/// sim 礼物对之 **ACK 通道 SEND 端**第 6 插定值（同上门相；与
/// [`H_FBINFO`] 同值异相互斥）。simbattery 逐帧回 9B ACK 的对端；随 env
/// 块 `extra_gifts[0]` **take 迁入**（libc `sim_ack_h()`——gift[0] 同槽
/// 别名惯例）。宿主注入 client 经 serial1 读回 ACK 对拍（§7）。
const H_SIM_ACK: Handle = 0x0001_0006;

/// cpio 步进窗：头 110B + 名（mkcpio 名 ≤ 56B 绰绰有余，盖不住 = 诚实拒）。
/// （ELF_WIN/ELF_MAP_MAX 随 spawn_rootfs_elf 迁 berry-exec——A-2。）
static mut STEP_WIN: [u8; 512] = [0; 512];
/// 启动自验的私有 stdout 顺序借 CBOX_IN：U1 先用 2 KiB，hexyl 仍用完整 4 KiB。
const U1_WIN_LEN: usize = 2048;
/// vnet（常驻网络服务）client 端（A-8b）：vnet 预拉 Ok 后本表留持的
/// net_a——A-8c 起作 DNS 自验的 client 端消费；本步只保活（唯一 client
/// 端 close = 服务端孤儿端，v1 无对端关闭检测，留表即留命）。
static NET_A: AtomicU32 = AtomicU32::new(0);
/// GUI-4 段②：input 域 channel 客户端端（预拉成功后非 0；boot 自验 +
/// bsh 面 dup 分种——input_h()）。0 = inputd 未起，静默降级。
static INPUT_A: AtomicU32 = AtomicU32::new(0);
/// GUI-8 段②：数据盘在位旗（vblk 预拉自验 Ok 路 store 1；0 = 无 virtio-blk
/// 数据盘/自验拒——EFI 冻结相 usb-storage 非本域即拒）。**旗非端点**
/// （NET_A/INPUT_A 皆句柄，此为布尔语义）——R1 判别器 v2 源：fs 让位 ⟺
/// 布局卷在位（fsmgr 挂同一 blk 盘，两信号同源同真假）。INPUT_A 判别实证
/// 废案：inputd 预拉只门 H_MMIO（virt 恒在）且 spawn Ok 即 store（tablet
/// 探测在 inputd 进程内、晚于 store，park 不回清）→ EFI 冻结相恒真误让位
/// （实测 bsh fs_h()==0 park，11 标记连坐）。
static BLK_OK: AtomicU32 = AtomicU32::new(0);
/// GUI-5：wmd↔inputd 推送对 inputd 端（wmd arm Ok 路存 push_cli；inputd
/// arm 读取追加 extras——0 = wmd 未起，inputd extras 仍单枚现行为逐字节
/// 保留）。**留表即留命**（NET_A 同形）：EFI 相 inputd 不拉起（H_MMIO 门
/// 先跳）→ 端恒滞 static = wmd push 服务端端的对端保活，属覆盖面非泄漏
/// （v1 无对端关闭检测）。
static WMD_PUSH_B: AtomicU32 = AtomicU32::new(0);
/// GUI-8 前置 wiring 刀（D2）→ 段② 常驻源 → K1 per-app 起收窄为**控制面
/// 端**：wmd arm Ok 路 dup 出 SEND|RECV 留表。**本体永不消费数据面**——
/// gift 面（launcher/app 的 wm 客户端端）已整体换轨 per-app channel_pair
/// + attach（K1 §1.3），本源的现役消费仅三面：(1) attach/detach/subscribe
/// 代发的临时控制端 dup 源（wm_subscribe_rpc / wm_attach_rpc——用毕即
/// 关）；(2) launcher 装配 arm 的门判别器（≠0 = wmd 在位）；(3) input_
/// selftest 的 GUI 形跳过判别器。**留表即留命**（NET_A/WMD_PUSH_B 同形）：
/// 留表期内它是 wmd 服务端端的活跃对端（v1 无对端关闭检测，覆盖面非泄
/// 漏）。唯一清零出口 = gfxdemo reap 挂死角（滞留原柄与 dup 同端点，续走
/// = 双读者应答互截违 D3——关门即 attach 面永闭，正确降级）。0 = wmd
/// 未起（rootfs 形恒 0）。
static WMD_CLI_DUP: AtomicU32 = AtomicU32::new(0);

// ---- GUI-8 段②：app 域常驻 serve + launcher 监督（裁决二/四-d）----

/// app 域服务端端：launcher 装配门内 `channel_pair()` 的本侧（稳态 loop
/// 挂第二通道 serve）；对端随 extras[2] take 迁入 launcher（libc
/// `app_cli_h()` 同槽惯例）。0 = app 域不在（rootfs/裸跑形门闭、或 fs
/// 缺席前缀截断降级）——稳态 loop 据此分形（n=1 紧环零漂）。launcher
/// 崩溃收口时置 0 + close（对端已死，serve 面撤）。
static APP_SVC: AtomicU32 = AtomicU32::new(0);

/// GUI 形 fs 常驻别名：launcher 装配 Ok 时存 fsmgr 预拉对的 fs_a_h（NET_A
/// 先例——**不随 bsh 关闭**）。两面消费：app 域 serve 的 fs 授能源
/// （`app_launch` 的 fs_a 参数——GUI spawn 的 fs 词 app 走 dup 授能，
/// 裁决四-b「授出端 dup 子自持 + 父收口后再用」）+ 监督重启的 fs gift
/// 现 dup 源。0 = 未留存或 fsmgr 已收割。
///
/// fs 私有应答通道刀（2026-11-30）之后的现状：fs_a 这条共用端只剩**请求
/// 方向**（只有 fsmgr 一个人读请求）；应答走每个请求自带的一次性通道，
/// 并发的 fs 客户端不再互劫应答，写文件由 fsmgr 保证一次只有一个写事
/// 务（别人的写回忙、客户端库退避重试）。本文件里保留的次序——应用批
/// 前移、bsh 延后、stdhello 预拉、电池窗、死亡面的 sole 门与 init 窗——
/// 不再是应答安全的前提，是既定编排（标记次序与资源峰值零漂移）与账本
/// 写者不交叠的考虑。下文注释里提到「唯一读者 / 单活跃客户 / 回复混流」
/// 的地方，说的是当年立规矩时的理由。
static FS_A: AtomicU32 = AtomicU32::new(0);

/// Only this supervisor holds the client. Never a source of application gifts.
static FS_CONTROL: AtomicU32 = AtomicU32::new(0);

// Runtime-isolation evidence is a UserDebug-only gift channel.  The server
// stays in svcmgr; applications receive only a duplicated client endpoint when
// `etc/runtime-isolation` is present in a non-production boot.  The retained A
// VMO is an ordinary handle, never an address or physical-memory disclosure.
static RUNTIME_DEBUG_SERVER: AtomicU32 = AtomicU32::new(0);
static RUNTIME_DEBUG_CLIENT: AtomicU32 = AtomicU32::new(0);
static RUNTIME_DEBUG_A_VMO: AtomicU32 = AtomicU32::new(0);

fn runtime_debug_requested() -> bool {
    !prod_form() && cpio_find(H_ROOTFS, b"etc/runtime-isolation").is_some()
}

/// Arm the explicit UserDebug gift before the app batch.  This is deliberately
/// outside desktop/reload/warm paths and has no production fallback.
fn runtime_debug_arm() {
    if !runtime_debug_requested() || RUNTIME_DEBUG_SERVER.load(Ordering::Relaxed) != 0 {
        return;
    }
    let Some((server, client)) = channel_pair_try() else {
        return;
    };
    RUNTIME_DEBUG_SERVER.store(server, Ordering::Release);
    RUNTIME_DEBUG_CLIENT.store(client, Ordering::Release);
    // The sentinel-gated boot receipt records the QEMU evidence shape; A/B
    // fixtures append owner/fault markers after exercising the gift channel.
    let dump = HandleDumpV1::ZERO;
    runtime_debug_line(CONSOLE_H.load(Ordering::Relaxed) as Handle, &dump, false);
}

fn runtime_debug_gift() -> Option<Handle> {
    let client = RUNTIME_DEBUG_CLIENT.load(Ordering::Acquire);
    if client == 0 {
        return None;
    }
    let mut gift = 0;
    if berry_handle_duplicate(client, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER, &mut gift) == 0 {
        Some(gift)
    } else {
        None
    }
}

fn runtime_debug_line(console: Handle, dump: &HandleDumpV1, owner_persist: bool) {
    let mut line = [0u8; 128];
    let prefix = b"runtime_isolation=PROVEN(sim) handles=";
    let mut n = prefix.len();
    line[..n].copy_from_slice(prefix);
    n = push_dec(&mut line, n, dump.total as u64);
    line[n..n + 7].copy_from_slice(b" vmo_a=");
    n += 7;
    n = push_dec(&mut line, n, dump.contains_reference as u64);
    line[n..n + 15].copy_from_slice(b" owner_persist=");
    n += 15;
    line[n] = if owner_persist { b'1' } else { b'0' };
    n += 1;
    line[n..n + 19].copy_from_slice(b" boot=qemu-virt-tcg");
    n += 19;
    line[n] = b'\n';
    let _ = send_retry(console, line.as_ptr(), n + 1);
    let scope = b"runtime_isolation NOT_PROVEN=real_hardware,side_channels,speculative_execution handle_table_enum=NOT_PROVEN(sim)\n";
    let _ = send_retry(console, scope.as_ptr(), scope.len());
}

/// Drain the UserDebug gift channel.  Requests carry a normal transferred
/// process/VMO handle; the response is a console metadata receipt only.
fn runtime_debug_serve(console: Handle) {
    let server = RUNTIME_DEBUG_SERVER.load(Ordering::Acquire);
    if server == 0 {
        return;
    }
    loop {
        let mut bytes = [0u8; 64];
        let mut nbytes = bytes.len();
        let mut handles = [0 as Handle; 2];
        let mut nhandles = handles.len();
        let rc = berry_channel_recv(
            server,
            bytes.as_mut_ptr(),
            &mut nbytes,
            handles.as_mut_ptr(),
            &mut nhandles,
        );
        if rc == BERRY_ERR_AGAIN {
            return;
        }
        if rc != 0 {
            return;
        }
        let Some(op) = runtime_debug_parse(&bytes[..nbytes]) else {
            for h in handles.iter().take(nhandles) {
                let _ = berry_handle_close(*h);
            }
            continue;
        };
        match op {
            RUNTIME_DEBUG_REGISTER_VMO if nhandles == 1 => {
                let old = RUNTIME_DEBUG_A_VMO.swap(handles[0], Ordering::AcqRel);
                if old != 0 {
                    let _ = berry_handle_close(old);
                }
            }
            RUNTIME_DEBUG_DUMP_PROCESS if nhandles == 1 => {
                let reference = RUNTIME_DEBUG_A_VMO.load(Ordering::Acquire);
                let mut dump = HandleDumpV1::ZERO;
                let status = if reference == 0 {
                    BERRY_ERR_BAD_HANDLE
                } else {
                    berry_process_debug_dump(handles[0], reference, &mut dump)
                };
                let mut marker = [0u8; 15];
                let owner_persist = reference != 0
                    && berry_vmo_read(reference, marker.as_mut_ptr(), 0, marker.len()) == 0
                    && marker == *b"iso-a-vmo-write";
                if status == 0 {
                    runtime_debug_line(console, &dump, owner_persist);
                }
                let _ = berry_handle_close(handles[0]);
            }
            _ => {
                for h in handles.iter().take(nhandles) {
                    let _ = berry_handle_close(*h);
                }
            }
        }
    }
}

/// Supervisor-local nonzero request sequence for fsmgr sandbox forks/releases.
/// The value is a routing key only; generation checks use the original fork
/// request number carried in RELEASE_SANDBOX's body.
static FS_SANDBOX_TXID: AtomicU32 = AtomicU32::new(0);

fn next_fs_sandbox_txid() -> u32 {
    let mut txid = FS_SANDBOX_TXID.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if txid == 0 {
        FS_SANDBOX_TXID.store(1, Ordering::Relaxed);
        txid = 1;
    }
    txid
}


/// 监督子柄（裁决四-d）：launcher spawn Ok 留存（`reap` 全链柄集），
/// 稳态 loop 非阻塞探活用；None = 无 launcher（rootfs 形/已收口）。
/// SAFETY: svcmgr 单线程独占（PS_TAB 同纪律）。
static mut LAUNCHER_CHILD: Option<ChildHandles> = None;

/// 一次重启帽（裁决四-d「一次重启」字面执法）：swap 惯取 1 = 帽已用。
/// 帽后再生崩溃 = eco 行 loud 终报不再试（循环重启风暴比不重启更伤稳态
/// ——kill criteria 5 的对面）。
static LAUNCHER_RESTARTED: AtomicU32 = AtomicU32::new(0);

/// launcher 的 per-app wm 通道自留面（K1 §1.3）：LAUNCHER_WMCLI = attach
/// 时自留的 cli 端 dup——launcher 死亡面 DETACH 的发送/回收端（R4 到达
/// 通道寻址）；LAUNCHER_WMSRV = attach ack 随行别名的 id 值（SPEC §1.3
/// 尾账记录义务；wire 消费面已失活——u32=0 裁定见 wm_detach_rpc 头注）。
/// 装配 Ok 落值；launcher_supervise 死亡面消费后双清零。
static LAUNCHER_WMCLI: AtomicU32 = AtomicU32::new(0);
static LAUNCHER_WMSRV: AtomicU32 = AtomicU32::new(0);

// ---- I2：wmd 监督一次重启（wmd 停摆根治刀 · SPEC §2）----

/// wmd 监督子柄（I2）：wmd spawn Ok 留存（boot arm / 监督重启共用装配路
/// `wmd_spawn` 落值），稳态 loop `wmd_supervise` 非阻塞探活用；None = 无
/// wmd（rootfs 形/死亡收口后重启未成/帽尽）。旧形「常驻不 reap 句柄长存」
/// 的孤儿 drop 改为显式留存——探活 + 死亡面 reap 收口的前提。
/// SAFETY: svcmgr 单线程独占（LAUNCHER_CHILD 同纪律）。
static mut WMD_CHILD: Option<ChildHandles> = None;

/// wmd 一次重启帽（I2——launcher_supervise 先例「一次重启」语义复用：
/// 循环重启风暴比不重启更伤稳态）：swap 惯取 1 = 帽已用；帽后再死 = eco
/// 终报行不再试。
static WMD_RESTARTED: AtomicU32 = AtomicU32::new(0);

/// wmd 四常驻源（I2 重启装配面）：wm 服务端端 / push 服务端端 / present
/// 客户端端 / hdi 客户端端各 dup 一枚留表——boot arm Ok 路一次性落值
/// （dup 先于 extras take，原件随 spawn 迁入后本表唯一同端点句柄即此四
/// 源）。监督重启 = 四源**现 dup** 重组 env 冻结 8/8 同形 extras（`wmd_
/// spawn` 共用芯）——同通道对象续命（内核 v1 无对端关闭检测、两端互钉环
/// 上端点恒活）⇒ 新 wmd 承接 WMD_CLI_DUP 控制面（新 spawn 的 [ui] app
/// attach 续通）与 inputd/WMD_PUSH_B 推送面。掩码四权 = 常驻 dup 源惯用
/// 形（WMD_CLI_DUP 同款：使命就是再 dup + 随行迁移，位须显式保位）。
/// **留表即留命**（NET_A/WMD_CLI_DUP 同形）；0 = boot 未走过 wmd Ok 路
/// （rootfs 形恒 0——重启路判零防御直退）。
static WMD_WM_SRV_SRC: AtomicU32 = AtomicU32::new(0);
static WMD_PUSH_SRV_SRC: AtomicU32 = AtomicU32::new(0);
static WMD_PRESENT_SRC: AtomicU32 = AtomicU32::new(0);
static WMD_HDI_SRC: AtomicU32 = AtomicU32::new(0);

// ---- B1（总攻 P0 簇）：guifbd/inputd 单点监督接线 ----

// One private source for the initial handoff and the existing single restart.
// Children receive directional duplicates, never the full channel pair.
static FRAME_SOURCE: AtomicU32 = AtomicU32::new(0);

fn close_frame(h: Handle) {
    if h != 0 { let _ = berry_handle_close(h); }
}

/// Owned desktop service handles can already be consumed by a child reap or
/// WM detach.  Treat that idempotent close as settled instead of trapping the
/// supervisor on a second close during reverse-order uninstall.
fn close_owned_handle(h: Handle) -> bool {
    if h == 0 { return true; }
    // Reap/DETACH owns the kernel close result.  The supervisor's ownership
    // ledger is the source of truth here: once this slot is swapped out, a
    // second close is cleanup-complete even if the kernel reports a stale or
    // already-drained handle value.
    let _ = berry_handle_close(h);
    true
}

fn frame_pair() -> Option<(Handle, Handle)> {
    let (tx, rx) = berry_exec::channel_pair_try()?;
    let mut reader = 0;
    let status = berry_handle_duplicate(rx, RIGHT_RECV | RIGHT_TRANSFER, &mut reader);
    close_frame(rx);
    if status != 0 || reader == 0 {
        close_frame(tx);
        return None;
    }
    Some((tx, reader))
}

fn frame_handoff(source: Handle, channel: Handle) -> bool {
    if source == 0 { return false; }
    let mut writer = 0;
    if berry_handle_duplicate(source, RIGHT_SEND | RIGHT_TRANSFER, &mut writer) != 0 {
        return false;
    }
    // The Watch product's private link additionally carries display levels.
    // Neither a client request nor a media marker can acquire this writer.
    let tag = if cfg!(feature = "watch-semantic-consumer") { b"F" } else { b"f" };
    if berry_channel_send(channel, tag.as_ptr(), 1, &writer, 1) != 0 {
        close_frame(writer);
        return false;
    }
    true
}

/// guifbd 监督子柄（B1）：guifbd spawn Ok 留存（boot arm 落值），稳态 loop
/// `guifbd_supervise` 非阻塞探活用；None = 无 guifbd（rootfs 形/死亡收口
/// 后重启未成/帽尽）。旧形 Ok(_child) 弃柄 = 零监督（总审计 P0：进程死 =
/// 全显示永久灭且无人知）——显式留存起探活 + 死亡面 reap 收口的前提。
/// SAFETY: svcmgr 单线程独占（WMD_CHILD 同纪律）。
static mut GUIFBD_CHILD: Option<ChildHandles> = None;

/// guifbd 一次重启帽（B1——wmd_supervise「一次重启」语义复用：循环重启
/// 风暴比不重启更伤稳态）：swap 惯取 1 = 帽已用；帽后再死 = eco 终报行
/// 不再试。
static GUIFBD_RESTARTED: AtomicU32 = AtomicU32::new(0);

/// guifbd 重启装配件 ①fbinfo 字节快照（B1）：boot arm 读 [`H_FBINFO`]
/// 72B 落此（九域 u64 LE——guifbd 侧读窗同长）。为何是字节快照而非常驻
/// dup 源：H_FBINFO boot 授能仅 READ|TRANSFER 无 DUPLICATE——dup 不可
/// 得，且原 VMO 随首 spawn extras[0] take 迁入 guifbd、其死即随表销毁
/// ——快照是重启唯一可再生源（vmo_create+commit+write 重建同内容副本
/// 再 gift，guifbd 侧 vmo_read 面逐字节无感）。SAFETY: boot 期一次性写、
/// 稳态监督路只读（单线程不交叠）。开机双模式契约 §5：页长从 72 改成整页
/// 4096（第 10 到 14 域开机面旗与真值 + 页内 512 起装载器日志随快照再生，
/// 监督重启的 guifbd 读整页才拿得到开机面真值；旧内核 72B 页由读侧回退承接纳）。
static mut GUIFBD_FBINFO_SNAP: [u8; 4096] = [0; 4096];

/// fbinfo 整页长（契约 §5「一页 4096 字节，只增不减」）；旧内核页只有前 72B。
const FBINFO_PAGE: usize = 4096;
const FBINFO_LEGACY_LEN: usize = 72;

/// guifbd 重启装配件 ②fbpipe 哑对对端（B1）：H_FBPIPE（console 上屏
/// fan-out RECV 端）同因无 DUPLICATE 权不可 dup——首 guifbd 死即随表
/// 销毁，而 console 侧对端（内核 console 任务自持 SEND 端）无法从用户
/// 面重配对 = v1 内核边界一次性件。重启 gift = 新建哑对的交接端（guifbd
/// `gift3_h()` 非零过 park 门即可；本端留表即留命——对端保活使子侧
/// recv 恒 EAGAIN 无错码）。上屏文本 fan-out 面死亡为 v1 接受域（串口
/// console 面全量在——eco 行族恒可见）。
static GUIFBD_FBPIPE_PEER: AtomicU32 = AtomicU32::new(0);

/// inputd 监督子柄（B1——同 [`GUIFBD_CHILD`]：旧形 Ok(_child) 弃柄零监督
/// ，总审计 P0 进程死 = 全输入永久灭且无人知）。
/// SAFETY: 同 WMD_CHILD 单线程独占。
static mut INPUTD_CHILD: Option<ChildHandles> = None;

/// inputd 一次重启帽（B1——同 [`GUIFBD_RESTARTED`]）。
static INPUTD_RESTARTED: AtomicU32 = AtomicU32::new(0);

// Direction 4.7: the four GUI children are one supervised set.  A crash
// consumes one boot-wide retry budget, rolls the remaining siblings back via
// `desktop_tx::StartTxn`, then restarts the complete set in START_ORDER.  The
// counters are atomics so the state remains a tiny scalar in .bss; no new
// handle/window is introduced.

/// SPAWN RPC 活子表帽（M-C）：GUI app 分钟级活期 × N 槽 = 同时活 app 上
/// 限；满表驱逐最老让新（2026-11-21 真机场 4 槽满案：UI 泵循环永不自退的
/// 结构性槽泄漏下「拒新」= 用户体感死锁——同 id 先回收再开、无同 id 驱逐
/// last_touch 最老〔LRU 选老序——见 AppSpawnTail.last_touch_ns 字段注〕，
/// 洪泛点击自驱逐收敛不撑爆监督面）。帽值 2026-12-04 起从 4 提到 6
/// （desktop-boot 总体设计的桌面与多任务门禁写的是六个）。连带同值的三处：
/// 启动器输入馈送表 `inputfeed::FEEDERS_MAX`、应用壳泵 `pump::EXTRA_WAKE_MAX`；
/// 窗口表 `WM_APPS_MAX` = 启动器常驻 1 + 6，8 仍有余。稳态并等集的算术随之
/// 变了——必等路数至多 `1 + 5 + APP_SPAWN_LIVE_MAX + 1`，须留出名额给活子
/// 输出通道的唤醒提示（`wakehints` 模块头注）；下面两条编译期断言把账钉住。
const APP_SPAWN_LIVE_MAX: usize = 6;
/// 必等路数（服务通道 + 五个被监督服务 + 每活子退出句柄 + console）不得把
/// 内核 `wait_many` 的名额占满——至少给输出通道提示留一路（真机上限见
/// `wakehints::WAIT_MANY_MAX`；超了在那边是 -EINVAL、这边 `trap()`）。
const _: () = assert!(1 + 5 + APP_SPAWN_LIVE_MAX + 1 + 2 < wakehints::WAIT_MANY_MAX);
/// 满载时两轮提示应覆盖全部活子。
const _: () = assert!(2 * (wakehints::WAIT_MANY_MAX - (1 + 5 + APP_SPAWN_LIVE_MAX + 1)) >= APP_SPAWN_LIVE_MAX);
/// 输出通道唤醒提示的轮转游标（`wakehints::place` 持有的跨圈状态——单线程
/// 稳态 loop 独占，Relaxed 即可；它不是同步面，只是不写 `static mut`）。
static APP_OUT_HINT_CURSOR: AtomicUsize = AtomicUsize::new(0);

/// SPAWN 收口尾子表（M-C γ-分·异步侧）：serve 期插入、稳态 `app_supervise`
/// 探活兑现后槽位回 None。`[const { None }; N]` 内联常量块 = 非 Copy 元素
/// 重复表达式的稳定形。SAFETY: 同 LAUNCHER_CHILD 单线程独占。
static mut APP_CHILDREN: [Option<AppSpawnTail>; APP_SPAWN_LIVE_MAX] =
    [const { None }; APP_SPAWN_LIVE_MAX];

/// cbox 刀 2（`.agents/plans/cbox/design.md`）：黑匣子排液/账本静态缓冲。
/// CBOX_IN = 账本现容读入，也顺序复用为 syscall 0x42 快照落点；
/// CBOX_OUT = 合并产物（写盘 + 读回对拍源）。CBOX_BOOT = 本 boot 账本 id
/// （battery 首落时 [`cbox::boot_pick`] 内容匹配定终身，死亡面续用——同
/// boot 幂等组的锚）；CBOX_SEQ = 已见最大 seq（`cbox rec` eco 面的新 seq
/// 门——重复监督死循环不刷屏）。SAFETY: 同 LAUNCHER_CHILD 单线程独占
/// （battery/death 面顺序不交叠，serve 无并行插入面）。
static mut CBOX_IN: [u8; cbox::LEDGER_MAX] = [0; cbox::LEDGER_MAX];
static mut CBOX_OUT: [u8; cbox::LEDGER_MAX] = [0; cbox::LEDGER_MAX];
static mut CBOX_BOOT: u32 = 0;
static mut CBOX_SEQ: u32 = 0;

/// cbox 轮 2 审计 [5]：gen-2 launcher 重启 init 窗截止（MONOTONIC 时刻，
/// 0 = 无窗）。重启装配 Ok 后 gen-2 立即重入 init（icons APP_LIST →
/// layout 装载 → cbox init_flush——对账本 CBOX.LOG 的读改写）；app_supervise
/// 的 sole 门（表空 = 无并发 fs client）**看不见这个 init**——窗内最后活
/// app 死亡走死亡落账的话，就是两个写者同时对账本做读改写（后写的盖掉
/// 先写的：内核表已排空的记录就此丢）。fs 私有应答通道刀（2026-11-30）
/// 之前这里还有第二重理由——死亡面的「陈旧应答排空」会把 gen-2 的在途
/// 应答当陈旧帧吃掉；应答各走各的通道、写事务一次只许一个之后那一重
/// 没有了，窗只为账本写者不交叠而留。窗内抑制死亡落账的 fs 写面
/// （`cbox rec` eco 面照发，记录留内核 RAM 表延后下个安全窗——与多 app
/// 形同语义）。无 init-done 信号可依，时间界是唯一可执法面；帽值见
/// [`LAUNCHER_INIT_CAP_NS`]。launcher 死亡时清零。boot 形不设窗：装配
/// 先于稳态 loop（app_supervise 首轮时 gen-1 init 早已完成），结构上无
/// 交叠。
static LAUNCHER_INIT_UNTIL: AtomicU64 = AtomicU64::new(0);

/// init 窗帽：10s = init 现实毫秒级面 + 两个数量级余量；到点自动失效
///（判据 `now() < deadline`，过期值无需显式清）。
const LAUNCHER_INIT_CAP_NS: u64 = 10 * 1_000_000_000;

/// 稳态空闲并等帽（guifbd `IDLE_CAP_NS` 同值同义——合法空闲非死线，到点
/// 重臂续等；真断链面 = recv 非 -EAGAIN 错码照 trap）。
const APP_IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// app 域 LIST 的 icon 声明长帽 = 64KiB（服务侧现场裁：BYI1 RLE 理论
/// 最坏全不可压 ~384KiB 不设整档帽——64KiB 覆盖现实 app 图标（65536px 帽
/// 下典型 RLE 产物 ≪ 4KiB）+ 大余量；越帽条目降级 blob_len=0（launcher
/// 回落默认图标，条目仍在册——id/label 面完整），v2 资产管道再议）。
/// 单页墙修复后纯声明值执法（零整读窗——blob 体经 ChunkStream 逐片直
/// 读，不再驻 .bss 静态窗）。
const APP_ICON_BLOB_MAX: usize = 65536;

/// 走查记账条目数的稳态镜像（`run_rootfs_child` 局部 app_n 持久面——
/// APP_LIST/APP_SPAWN 的数据源计数；walk 毕落值）。SAFETY: 同上单线程。
static mut APP_ACCOUNT_N: usize = 0;

// ---- app-0 a-2：.bap 消费面（appd 雏形——ADR #43/#44：应用 = 纯用户态
// 协议约定，svcmgr 兼任 appd；内核零「应用」概念）----

/// 走查收集的 app 槽：`app/<ID>.bap` 条目的包体几何（id = 文件名去
/// `app/` 前缀与 `.bap` 后缀）。主走查只收集不拉起——启动统一在走查毕
/// （STEP_WIN 闲置后复用作 .bap 内层 cpio 步进），槽序 = mkcpio 名序 =
/// 确定性启动序。
struct AppSlot {
    id: [u8; ID_MAX],
    id_len: usize,
    bap_off: u64,
    bap_len: u64,
    content_ok: bool,
}

const APP_SLOT_ZERO: AppSlot =
    AppSlot { id: [0; ID_MAX], id_len: 0, bap_off: 0, bap_len: 0, content_ok: false };

/// app 槽表（APP_SLOTS 帽）：超帽条目 `eco: app too many` 可见降级——
/// v1 单 boot 批 4 app 绰绰有余，扩容随 appd 正式化（v2）。
#[cfg(not(feature = "watch-semantic-consumer"))]
static mut APP_SLOTS_TBL: [AppSlot; APP_SLOTS] = [APP_SLOT_ZERO; APP_SLOTS];

/// Borrow the ledger output scratch for one manifest pass. Only the prefix
/// actually filled by bap_scan is parsed. Never cache a view across passes.
///
/// The returned borrow cannot outlive the caller's exclusive scratch view.
#[inline(always)]
fn manifest_window(scratch: &mut [u8; cbox::LEDGER_MAX]) -> &mut [u8] {
    const _: () = assert!(MANIFEST_MAX <= cbox::LEDGER_MAX);
    &mut scratch[..MANIFEST_MAX]
}

// ---- GUI-7：[ui] 声明条目记账（appd 枚举面）----

/// 包内 ui 条目记账（icons/<stem>.byi / views/<名>——bap_scan 收集，
/// ui_face 按声明查表；名帽 UI_PATH_MAX=32，条目帽 UI_ENTRIES=4 双侧
/// 镜像 mkapp ICON_FILES_MAX/VIEWS_FILES_MAX）。
struct UiEntry {
    name: [u8; UI_PATH_MAX],
    name_len: usize,
    off: u64,
    len: u64,
}

const UI_ENTRY_ZERO: UiEntry =
    UiEntry { name: [0; UI_PATH_MAX], name_len: 0, off: 0, len: 0 };

/// icons//views/ 各自条目帽（mkapp 同值镜像——双侧同步义务见 mkapp 头注）。
const UI_ENTRIES: usize = 4;

static mut APP_ICON_WIN: [UiEntry; UI_ENTRIES] = [UI_ENTRY_ZERO; UI_ENTRIES];
static mut APP_VIEWS_WIN: [UiEntry; UI_ENTRIES] = [UI_ENTRY_ZERO; UI_ENTRIES];

/// BYI1 头产面帽（mkapp ICON_DIM_MAX/ICON_PIXELS_MAX 镜像——decode 面
/// 无单边帽，产面收紧；本侧只验头不展开 RLE）。
const APP_ICON_DIM_MAX: u16 = 1024;
const APP_ICON_PIXELS_MAX: u32 = 65536;

// ---- app-1 段 b-1：墓碑表（v1.2 §4——RAM 8 槽 {id, svmo, epoch}，三字段
// 对账立法原文：id↔app_id、svmo↔blob、epoch↔时间戳〔全局自增记入序——无
// 墙钟实现，仅 LRU 比大小，不兼作 boot 世代〕。跨 boot 复活挂 v2（表驻
// RAM = reboot 全墓碑——范围盒子）。id 定长 24B 零垫全比（v0 id 恒
// "APPTOMB" 7B）。SAFETY: boot 单线程独占（tomb_selftest 唯一写者），
// 顺序读写——APP_SLOTS_TBL 同款口径。----

/// 墓碑槽（§4：svmo = state VMO 本体 handle——spawn 迁走的是 dup，reap
/// 后本体入表；0 = 空槽）。
struct TombSlot {
    id: [u8; 24],
    svmo: Handle,
    epoch: u64,
}

const TOMB_SLOT_ZERO: TombSlot = TombSlot { id: [0; 24], svmo: 0, epoch: 0 };

/// 表帽（§7：v0 定值 8；真策略配额 v2）。
static mut TOMB_TBL: [TombSlot; 8] = [TOMB_SLOT_ZERO; 8];

/// 全局记入序号（LRU 比大小唯一用途）。
static mut TOMB_EPOCH: u64 = 0;

/// rootfs 全链（G-eco-d d-1c 起流式）：get_size（裸跑 -EBADF 静默跳过）→
/// `cpio_step` 步进遍历（头+名进窗、数据按偏移算术跳过——**归档永不整档
/// 驻留**，旧 16KiB 整档帽随 std 镜像 ~283KB 一并退役）→ 命中 `bin/hello`
/// / `bin/stdhello`/`bin/hexyl` 各自流式拉起。hello 后打 `ECO ok`（smoke
/// 第 24 标记）；stdhello 自打 `STD ok`/`STD err ok`（d-1c 接线）+ **Plan B
/// v0.5：main 返回真退出（0x33）→ svcmgr reap 全回收后打 `EXIT ok`（rootfs
/// 相第 9 标记）**；hexyl 走私有 stdout 终验后打 `HEXYL ok`（d-3c，见
/// `verify_hexyl`）+ best-effort reap。hello（10s 周期睡眠）/bsh（交互）
/// 常驻不回收（句柄留存 = 有界泄漏，v1 政策）。
/// 有 rootfs 而链断 = 打一行原因后跳过（可见降级，不静默吞）。
fn run_rootfs_child(console: Handle, fs_child: &mut Option<ChildHandles>) {
    let mut cap = 0u64;
    if berry_vmo_get_size(H_ROOTFS, &mut cap) != 0 {
        return; // 裸跑：vmo=none → -EBADF，零扰动
    }
    runtime_debug_arm();
    let eco_skip = |why: &[u8]| {
        // 诊断行超长安全截断（no_std panic=halt，宁截断不炸机）——本闭包
        // 存在 >18B 调用点（`stdhello not pre-pulled`=23B），无帽即越界。
        let m = why.len().min(18);
        let mut line = [0u8; 24];
        line[..4].copy_from_slice(b"eco:");
        line[4] = b' ';
        let n = 5 + m;
        line[5..n].copy_from_slice(&why[..m]);
        line[n] = b'\n';
        let _ = send_retry(console, line.as_ptr(), n + 1);
    };
    // SAFETY: boot 后本进程独占步进窗；顺序写/读，单线程（G-eco-c 同款口径）。
    let step: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(STEP_WIN) as *mut u8, 512)
    };
    // SAFETY: app 槽表/manifest 窗同款——本进程独占、单线程顺序读写
    // （走查收集 + 启动两段共用；MANIFEST_MAX 同窗长）。
    #[cfg(not(feature = "watch-semantic-consumer"))]
    let apps: &mut [AppSlot] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(APP_SLOTS_TBL) as *mut AppSlot,
            APP_SLOTS,
        )
    };
    // Watch has an explicit empty app preset. Keep the scan/contract path
    // intact, but do not reserve the desktop app-slot table in the Watch
    // svcmgr image; any unexpected app entry is rejected by the zero-capacity
    // collection slice without changing the product's selected rootfs.
    #[cfg(feature = "watch-semantic-consumer")]
    let apps: &mut [AppSlot] = &mut [];
    // SAFETY: GUI-7 ui 条目双窗同款——本进程独占、单线程顺序读写
    // （bap_scan 收集 + ui_face 查表两段共用）。
    let icons: &mut [UiEntry] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(APP_ICON_WIN) as *mut UiEntry,
            UI_ENTRIES,
        )
    };
    let views: &mut [UiEntry] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(APP_VIEWS_WIN) as *mut UiEntry,
            UI_ENTRIES,
        )
    };
    let mut app_n = 0usize;
    let mut pos = 0u64;
    // SDK-1a §1.2：bsh 几何记账（延后拉起重排）。None = 归档无 bin/bsh
    // （走查尾兜底关 fs 端点按原序执行）；Some((data_off, data_len)) = 主
    // 走查只记几何，spawn 挪到走查毕 app 批之后（见尾段）——app 批的 fs
    // 授能要 fs_a_h 仍持，而原 arm 内「spawn Ok 后关 fs_a_h」；当年的第二
    // 条理由（把 bsh 定为 fs_a 队列唯一读者防回复混流）自应答私有化之后
    // 已不是约束（见 [`FS_A`] 头注），次序保留为零漂移。重复 `bin/bsh` 条目防重入 =
    // is_some() 判重（H_BSH_STDIN 单用 handle 的死值自陷面由「只记几何
    // 不 spawn」根除；重复条目 = 可见降级，较旧双 spawn 是小收紧）。
    let mut bsh_geom: Option<(u64, u64)> = None;
    let configured = prod_form() && cpio_find(H_ROOTFS, b"etc/product-contract").is_some();
    // 4.12: the light shell (`bin/berry-watch-shell`) is a Watch-only rootfs
    // member — only the `watch` variant in tools/rootfs_variant.py adds it, and
    // test-product-contract pins its absence from every other product.  Desktop,
    // phone and tablet therefore never enter this branch; compile it only in the
    // Watch feature build so the shared desktop svcmgr stops carrying it.  The
    // Watch build sees the identical binding and stays byte-for-byte unchanged.
    #[cfg(feature = "watch-semantic-consumer")]
    let light_shell = configured.then(|| cpio_find(H_ROOTFS, b"bin/berry-watch-shell")).flatten();
    #[cfg(not(feature = "watch-semantic-consumer"))]
    let light_shell: Option<(u64, u64)> = None;
    // 2.10: reuse the existing TREE_QUERY v1 channel framing on the idle
    // extras[2] slot.  The watch shell receives one endpoint; bsh receives a
    // duplicate of the peer and only forwards it to berryctl.  No new syscall
    // ABI or processargs slot is introduced.  This block is compiled only in
    // the Watch product feature build; other product binaries retain the
    // previous svcmgr image.
    #[cfg(feature = "watch-semantic-consumer")]
    let (mut watch_query_host, mut watch_query_child) = if light_shell.is_some() {
        channel_pair_try().unwrap_or((0, 0))
    } else {
        (0, 0)
    };
    #[cfg(not(feature = "watch-semantic-consumer"))]
    let (_watch_query_host, _watch_query_child): (Handle, Handle) = (0, 0);
    let mut power = BootAck::default();
    let mut thermal = BootAck::default();
    let mut touch = BootAck::default();
    let mut face = BootAck::default();
    let mut launcher = BootAck::default();
    // ---- P6 A-5：vblk（常驻块设备服务）预拉起——先于 fsmgr ----
    // A-4 时 vblk 在主走查 arm 拉起（mkcpio 名序靠后，仅 svcmgr 自验消费）；
    // A-5 起 fsmgr 的 FAT 层要 blk 服务端端（extras[2]），而 fsmgr 预拉在
    // 主走查前 ⇒ vblk 必须更早。迁出主走查（arm 退役，条目自然跳过）。
    // 拓扑：channel_pair 得 (blk_a, blk_b)——blk_b 随 env 块 gift[2] 迁入
    // vblk（libc `gift2_h()`，每进程 env 块独立）；本表暂持 blk_a 落
    // `blk_cli`——P1-1 自验门后置：spawn 即返不阻塞，blk_selftest（BLKD
    // ok 第 14 标记）挪到 GUI 链后的后置收割点统一执行，过门 blk_cli 才
    // 被下方 fsmgr 预拉段 take 迁移（进 fsmgr 表 = extras[2]，libc
    // `blk_h()`）——此后 fsmgr 是 vblk 唯一 client，串行 RPC 无回复抢答面。
    // 缺席/失败 = blk_cli=0 → fsmgr extras 两项（RAM-only 降级，fat.rs init
    // 对 blk_h()==0 静默 None）。
    let mut blk_cli: Handle = 0;
    let mut msz = 0u64;
    let data_mmio = DATA_MMIO.load(Ordering::Relaxed);
    let native = prod_form() && data_mmio != 0;
    let block_window = if native { data_mmio } else { H_MMIO };
    if berry_vmo_get_size(block_window, &mut msz) != 0 || (native && msz != 4096) {
        eco_skip(b"mmio absent");
    } else if let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/vblk") {
        let (blk_a, blk_b) = channel_pair();
        // stdin 面：gift[2] 前要求 gift[1] 在位（berry-exec assert）——占位
        // dummy（空 feeder + 立即 EOF；vblk 服务永不读 stdin，EOF 留队无害）。
        match spawn_rootfs_elf(
            H_ROOTFS,
            &SpawnSpec {
                name: b"bin/vblk",
                data_off,
                data_len,
                stdout: console,
                stack_pages: 8,
                stdin_feed: Some(&[]),
                stdin_handle: None,
                args: &[],
                extra_gifts: &[blk_b],
                mmio_vmo: Some(block_window),
                mmio_va: VIRTIO_MMIO_VA,
                intent: 0,
                force_eager: true,
                env: if !native { &[] } else if GUI_OFF.load(Ordering::Relaxed) {
                    &[b"BERRY_DATA_PORT=core"]
                } else {
                    &[b"BERRY_DATA_PORT=desktop"]
                },
                boot_role: true,
            },
        ) {
            Ok(_child) => {
                ps_reg(b"vblk", psp::STATE_ALIVE, 0); // 拉起即常驻（自验门成败都活——pair 互钉）
                // 常驻服务：**不 reap**——reap 首步 wait TERMINATED 30s 绝对
                // 帽对「不退出的服务」必超时返 Err、回收链零执行（未确认退
                // 出绝不 unmap/close）；child 的 ht/hv/hp/vmo 留表即留命
                // （表槽有界 = 服务生命周期）。
                // P1-1：spawn 即返（非阻塞），自验门后置——blk_a 先落
                // blk_cli 暂持，阻塞 RPC（blk_selftest）挪到下方 gfxdemo
                // reap 后、fsmgr 预拉段前的「后置收割点」统一执行（vblk
                // boot 与 vnet/guifbd 及整条 GUI 链并行，收割时早已在服
                // 务，60s 帽只是兜底）。
                blk_cli = blk_a;
            }
            Err(()) => {
                // Err 全在 env send 前——blk_b 未被 take，两新鲜端显式
                // 回收防表槽泄漏。
                ps_reg(b"vblk", psp::STATE_SPAWNFAIL, 0);
                if berry_handle_close(blk_b) != 0 {
                    trap();
                }
                if berry_handle_close(blk_a) != 0 {
                    trap();
                }
                eco_skip(b"vblk spawn");
            }
        }
    }
    // ---- P6 A-8b：vnet（常驻网络服务）预拉起——vblk 后（P1-1 无依赖并行预拉位）----
    // A-7 时 vnet 在主走查 arm 拉起（瞬态探针：`NET ok` 自打后 exit(0) +
    // svcmgr 阻塞 reap 回收）；A-8b 起自验毕转 serve() 常驻（berry-netdproto
    // DNS_QUERY RPC）⇒ 改预拉（主走查 arm 退役，条目自然跳过）。P1-1：
    // vnet 与 vblk/guifbd 无相互依赖，自旧位（fsmgr 后）前移紧随 vblk
    // arm——三条 spawn 连发后才进 GUI 链/阻塞收割点，boot 期全程并行
    // （NET_A 消费者〔DNS 自验/bsh evs〕全在主走查后，前置零竞速面）。拓扑：
    // channel_pair 得 (net_a, net_b)——net_b 随 env 块 gift[2] 迁入 vnet
    // （libc `gift2_h()`）；net_a 留本表存 NET_A（A-8c 起作 DNS 自验
    // client）。窗口缺席 → vblk 同款可见降级不 spawn；常驻子不 reap
    // （vblk A-4 同款：wait TERMINATED 30s 帽必超时空烧）。
    if berry_vmo_get_size(H_MMIO, &mut msz) != 0 {
        eco_skip(b"mmio absent");
    } else if let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/vnet") {
        let (net_a, net_b) = channel_pair();
        // stdin 面：gift[2] 前要求 gift[1] 在位（berry-exec assert）——占位
        // dummy（空 feeder + 立即 EOF；vnet 服务永不读 stdin，vblk/fsmgr
        // 同款）。
        match spawn_rootfs_elf(
            H_ROOTFS,
            &SpawnSpec {
                name: b"bin/vnet",
                data_off,
                data_len,
                stdout: console,
                // svcmgr 双崩刀 B1 主修（2026-11-22）：TCP 自验泵链实测栈需求
                // ≈38.6KB（外链 24.4KB + parse_gw_tcp 复合帧 14.2KB——崩点
                // = 编译器栈冲突探针第三页踩守卫页，P4 期同款死状 tcp.rs:251
                // 注在册），8 页 32KB 差 ~6.2KB 必穿；16 页 64KB（bsh/wmd 同
                // 档先例）留 ~25KB 裕量覆盖 listen 第二轮与 serve 常驻。
                stack_pages: 16,
                stdin_feed: Some(&[]),
                stdin_handle: None,
                args: &[],
                extra_gifts: &[net_b],
                mmio_vmo: Some(H_MMIO),
                mmio_va: VIRTIO_MMIO_VA,
                intent: 0,
                force_eager: true,
                env: &[],
                boot_role: true,
            },
        ) {
            Ok(_child) => {
                ps_reg(b"vnet", psp::STATE_ALIVE, 0); // 拉起即常驻（自验门成败都活——serve 常驻）
                // 常驻不 reap。`NET ok` 标记仍由 vnet 自打（自验在 serve()
                // 前，rootfs 相第 17 标记零扰动）；DNS ok（A-8c）起本端
                // 转 client 消费。
                NET_A.store(net_a, Ordering::Relaxed);
            }
            Err(()) => {
                ps_reg(b"vnet", psp::STATE_SPAWNFAIL, 0);
                // Err 全在 env send 前——net_b 未被 take，两新鲜端显式回收
                // 防表槽泄漏（vblk 同款）。
                if berry_handle_close(net_b) != 0 {
                    trap();
                }
                if berry_handle_close(net_a) != 0 {
                    trap();
                }
                eco_skip(b"net spawn");
            }
        }
    }
    // ---- CP-08 闭合：PM 双服务（berry-power/berry-thermal）预拉起——vnet
    // 后（10 号 §2.5 几何阻断解除后的消费端 arm：D3 帽 128→160KiB + pager
    // 钉位 0x1E000→0x28000 扩容刀让出的 .bss 面）。bin 形态 = 起机自检后
    // 进入调度采样与显示反馈循环；Watch 形态在屏幕关闭时撤回持有的票，
    // 只等私有显示通道。spawn 形态照 simbattery 先例（musl std 档 8 页栈 +
    // demand 路 force_eager=false）；**POLICY4 刀（v3 四动作激活）：berry
    // -power 改递 stdin（空喂+EOF——vblk/vnet 同款 `Some(&[])` 形态）**：
    // 唯一目的 = 触发 berry-exec 自描述对条件装配（stdin 在位 → gift[2]
    // = 自身 Process handle〔MANAGE|DUPLICATE〕）——berry-power 0x83
    // policy_bind 四动作提交的授权面（15 号 EAS-PA 刀留窗①前半落位；
    // 自持 handle 过 MANAGE 门，bsh 子进程同款权利形态非新权类）。服
    // 务本体不读 stdin（EOF 滞队无害）。berry-thermal 维持 None（无策略
    // 注入面）。失败隔离 = eco_skip 可见降级不阻 boot（vblk 同款）；常驻
    // 不 reap。**不入 ps 账本**：psproto NAME_MAX=8 装不下全名
    // （berry-power=11B）且 PS_MAX=18 GUI 形恰容零余量——账本/通道面归
    // 分端执法刀（thr 先例：PS ok n= 零漂移）；拉起成功观测行走 eco_note
    // （`eco: VER ok` 同族非标记）。cpio 缺席（裸跑档/裁剪镜像）= 静默跳
    // 过零扰动（主走查未知名算术跳过，a-1 先例）。
    let mut frame_source = 0;
    if let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/berry-power") {
        let (source, rx) = if berry_vmo_get_size(H_FB, &mut msz) == 0 && !gui_off()
            && cpio_find(H_ROOTFS, b"bin/guifbd").is_some()
        {
            frame_pair().unwrap_or_default()
        } else { (0, 0) };
        // A dedicated interactive console is not the PM service log. Request
        // quiet success output at the producer; failures remain visible.
        let power_args: &[&[u8]] = if prod_form() && cpio_find(H_ROOTFS, b"etc/berry-variant").is_some() {
            &[b"--quiet"]
        } else {
            &[]
        };
        match spawn_probed(
            configured, &mut power,
            SpawnSpec {
                name: b"bin/berry-power",
                data_off,
                data_len,
                stdout: console,
                stack_pages: 8, // musl std 档（SpawnSpec 注；simbattery 同款）
                // POLICY4：空喂+EOF——不为喂数据，为触发 gift[2] 自描述
                // 对装配（policy_bind MANAGE 授权面，上方段注）。
                stdin_feed: Some(&[]),
                stdin_handle: None,
                args: power_args,
                extra_gifts: if rx == 0 { &[] } else { core::slice::from_ref(&rx) },
                mmio_vmo: None,
                mmio_va: 0,
                intent: 0,
                force_eager: false, // demand 路（simbattery 同款；pager 供页）
                env: &[],
                boot_role: false,
            },
        ) {
            Ok(_child) => {
                // 拉起即常驻（park 睡环，不 reap——vblk 同款政策）。
                frame_source = source;
                eco_note(console, b"berry-power up");
            }
            Err(()) => {
                close_frame(source);
                close_frame(rx);
                eco_skip(b"power spawn");
            }
        }
    }
    if let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/berry-thermal") {
        match spawn_probed(
            configured, &mut thermal,
            SpawnSpec {
                name: b"bin/berry-thermal",
                data_off,
                data_len,
                stdout: console,
                stack_pages: 8, // musl std 档（SpawnSpec 注；simbattery 同款）
                stdin_feed: None, // /dev/null 语义（服务不读 stdin——vprobe 同款）
                stdin_handle: None,
                args: &[],
                extra_gifts: &[], // 通道端点随分端执法刀（窗 1/2 注）
                mmio_vmo: None,
                mmio_va: 0,
                intent: 0,
                force_eager: false, // demand 路（simbattery 同款；pager 供页）
                env: &[],
                boot_role: false,
            },
        ) {
            Ok(_child) => {
                eco_note(console, b"berry-thermal up");
            }
            Err(()) => eco_skip(b"thermal spawn"),
        }
    }
    // ---- GUI-1：guifbd（framebuffer 显示服务）预拉起 ----
    // EFI-GOP 路（run-efi/smoke-image）：boot 把 fb 窗包 MMIO VMO 插第 5
    // 插（H_FB）+ 几何 info VMO 第 6 插（H_FBINFO）；`-kernel` 主路零插表
    // （H_FB get_size → -EBADF → `eco: fb absent` 一行降级——主 smoke
    // rootfs 相多一行诊断、零标记扰动）。拓扑：fb 窗经 `mmio_vmo` 映
    // `FB_VA`（map 不 take——本表恒持）；info VMO 随 env 块 extras[0]
    // **take 迁入** guifbd（libc `gift2_h()`，用完即弃）。子自验三步
    // （clear 差分/蜂格对拍/scroll 对拍）全过自打 `FBW ok`（stdout =
    // console，vblk 同路）；常驻 **不 reap**（vblk 同款政策）。
    // GUI-1 段②：console fan-out 端第 7 插（H_FBPIPE）随 extras[1] take
    // 迁入——guifbd 自验后转 serve 循环（recv → put_str 上屏），首条消息
    // 到达自打 `FBSERVE ok`（稳态矩阵打印持续不断 → 首条必达 = 状态谓词
    // 非竞速）。
    // GUI-2 段③（§7-① b-2）：present/hdi 域端点建对分发——探测门 else
    // 分支内、spawn 前 `channel_pair()`×2（**建点钉门内** A5-a：门外 =
    // rootfs 相每 boot 白建 4 对象 + eco_skip 路恒泄漏）。服务端端随
    // extras[2]/[3] **take 迁入** guifbd（extras 2→4 恰 8/8 满配——
    // berry-exec extras≤4 断言帽内；libc `present_srv_h()`/`hdi_srv_h()`
    // 消费）；客户端端存函数局部变量（fresh 端非 dup）——GUI-5 起交紧随
    // 本 arm 的 gui-wmd 预拉 arm 换手迁移（ADR #61 端点换手；原直递
    // gfxdemo 形已退役）。0 = guifbd 未起 → wmd/gfxdemo arm 静默跳过。
    // B1-b+c（02 号 §3.2/§7）：vgpu 交接对第三对 (fbx_a, fbx_b)——stdin
    // 面承载（spawn 后子读 1 字节 = 窗后映射完成的序保证；旧 guifbd 不读
    // stdin → 字节滞队无害，版本混布安全）。
    let mut present_cli: Handle = 0;
    let mut hdi_cli: Handle = 0;
    // wm 订阅私有通道刀（plan: .agents/plans/2026-11-17-wm订阅私有通道RPC面.md
    // §2）：guifbd 交接对写端升格**函数域**——原 guifbd arm 块局部作用域止于
    // 本 arm（S4 勘察坑），下方 wmd arm 代发块要经它投 'm'+订阅者事件通道
    // cli 端。0 = guifbd 未起/Err 路 → 代发块判零跳过（幂等守卫，批B 形态）；
    // Ok 路落值后不 close 不清零——guifbd 侧收 'm' 后 close 的是对端读端，
    // 本写端随 wmd arm 门常驻表内（boot 一次性投递，无第二读者面）。
    let mut guifbd_fx_a: Handle = 0;
    // S0 preload gate: H_FB is the boot-side screen projection available to
    // svcmgr before child self-process handles exist.  Keep the gate in this
    // GUI preload arm so headless products create no GUI child processes.
    let fb_present = berry_vmo_get_size(H_FB, &mut msz) == 0;
    let gui_preload = gui_preload_allowed(u8::from(fb_present));
    if !gui_preload {
        eco_gui_preload_skip(console);
        eco_skip(b"fb absent"); // shared form-projection and debug boot marker
    } else if gui_off() {
        // CLI/GUI 分离：帧缓存在席但产品说不要 GUI（rootfs 内 `gui = false`）——
        // 与 fb absent 同形的可见降级；present_cli/hdi_cli 留 0 → wmd/gfxdemo/
        // launcher 三臂门自然不启。fb VMO/info/pipe 三插留表（v1 常驻泄漏政策
        // ——内核侧 fbpipe 转发 best-effort，无端不阻塞串口主路；屏面停在
        // 装载器最后一帧，命令行在串口）。
        eco_skip(b"gui off");
    } else if let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/guifbd") {
        // 两对 (本端, 交接端)：客户端端本表留（下方 gfxdemo arm 消费），
        // 服务端端随 env 块迁移（fs_b/net_b 先例同款交接端形态）。
        let (p_cli, present_srv) = channel_pair();
        let (h_cli, hdi_srv) = channel_pair();
        let (fbx_a, fbx_b) = channel_pair();
        // B1：fbinfo 整页快照（监督重启再生源——必须在 spawn 前：extras[0]
        // take 后 H_FBINFO 即离本表）。开机双模式契约 §5：读长 72 → 整页 4096；
        // 旧内核 72B 页读整页失败则回退读前 72B（余零 = guifbd 侧「缺域读零」
        // 旧形），两读都败 = boot 授能契约破（H_FB 在席相 H_FBINFO 必在且可读
        // ——H_PRESSURE 探针同口径 trap）。
        // SAFETY: boot 期一次性写（稳态监督路只读——单线程不交叠）。
        if berry_vmo_read(
            H_FBINFO,
            core::ptr::addr_of_mut!(GUIFBD_FBINFO_SNAP) as *mut u8,
            0,
            FBINFO_PAGE,
        ) != 0
            && berry_vmo_read(
                H_FBINFO,
                core::ptr::addr_of_mut!(GUIFBD_FBINFO_SNAP) as *mut u8,
                0,
                FBINFO_LEGACY_LEN,
            ) != 0
        {
            trap();
        }
        match spawn_rootfs_elf(
            H_ROOTFS,
            &SpawnSpec {
                name: b"bin/guifbd",
                data_off,
                data_len,
                stdout: console,
                // 12 页=48KiB：wm 私有通道刀起 serve 臂新增 wm_await/wm_drain
                // 两 ~300B 栈帧 + WmFace 扩域，批B 的 32KiB 贴线态被推过
                // （终判实抓：guifbd 静默早死、present 零应答→wmd 启动序②
                // 300s 帽 trap 级联——栈溢出零输出形态）。+16KiB DRAM 换零
                // 贴线。
                stack_pages: 12,
                stdin_feed: None,
                stdin_handle: Some(fbx_b), // B1-b+c：交接对读端（被 send take 迁入）
                args: &[],
                extra_gifts: &[H_FBINFO, H_FBPIPE, present_srv, hdi_srv],
                mmio_vmo: Some(H_FB),
                mmio_va: FB_VA,
                intent: 0,
                force_eager: true,
                env: &[],
                boot_role: true,
            },
        ) {
            Ok(child) => {
                ps_reg(b"guifbd", psp::STATE_ALIVE, 0); // 常驻（B1 起死亡面随监督 reap 收口——wmd 同款）
                // 两客户端端仅此成对落值（兼作下方 gfxdemo arm 的 spawn Ok
                // 标志——NET_A/INPUT_A 的 0 值跳过同款）。
                present_cli = p_cli;
                hdi_cli = h_cli;
                // —— B1-b+c：vgpu 交接窗后映射 + 单字节交接 ——`mmio_vmo`
                // 单窗槽恒归 fb 窗（ramfb 红线：现役路径零漂移），virtio 窗
                // 走父侧第二映射：boot 授能 H_MMIO（R|W|MAP）经子 root
                // Vmar（`ChildHandles::hv`——常驻不 reap 句柄长存）映进子
                // 空间 VIRTIO_MMIO_VA；完成后经交接对发 'w'，无窗/失败发
                // 'n'（子缺省安全落 Ramfb——字节面合同 = guifbd lib
                // `HANDOFF_VGPU/HANDOFF_NONE` 单源镜像）。
                let mut va = VIRTIO_MMIO_VA as usize;
                let ok = berry_vmar_map(
                    child.hv,
                    0,
                    H_MMIO,
                    0,
                    &mut va,
                    VIRTIO_MMIO_SLOTS * VIRTIO_MMIO_STRIDE,
                    RIGHT_READ | RIGHT_WRITE,
                ) == 0
                    && va == VIRTIO_MMIO_VA as usize;
                let tag = if ok { b"w" } else { b"n" };
                if berry_channel_send(fbx_a, tag.as_ptr(), 1, core::ptr::null(), 0) != 0 {
                    // 交接失败：子读 stdin 10s 帽超时 → EOF 化 → Ramfb
                    // （缺省安全）；单行诊断非标记。
                    eco_skip(b"fb handoff");
                } else {
                    if !frame_handoff(frame_source, fbx_a) && cfg!(feature = "watch-semantic-consumer") {
                        close_frame(power.rx);
                        power = BootAck::default();
                    }
                }
                FRAME_SOURCE.store(core::mem::take(&mut frame_source), Ordering::Relaxed);
                // wm 订阅私有通道刀：交接对写端升格函数域落值（下方 wmd arm
                // 代发块消费——'m'+handle 排在可选 'f' 之后，'w'/'n' 已被
                // guifbd 首读吃掉恰序在后）。fb handoff send 失败路原柄仍活
                // 不 close，照落——代发块自身失败面 loud 跳过，不依赖此处
                // 分流。
                guifbd_fx_a = fbx_a;
                // B1：监督子柄留存（末位——上方 vgpu 后映射借用 child.hv
                // 完毕；总审计 P0 弃柄面就此收口）。
                // SAFETY: 单线程独占（boot arm/稳态 loop 不交叠——WMD_CHILD
                // 同纪律）。
                unsafe { GUIFBD_CHILD = Some(child); }
            }
            Err(()) => {
                // Err 全在 env send 前——H_FBINFO/H_FBPIPE 未被 take 仍在
                // 表（boot 插入原值，非本段新建）；与 H_FB 同留表（有界 2
                // 槽，v1 常驻泄漏政策——close 止损对 boot 插入值无回收价
                // 值）。段③ 四 fresh 端 + B1-b+c 交接对同样未被 take，显式
                // 回收防表槽泄漏（vnet Err 路先例形态）。
                ps_reg(b"guifbd", psp::STATE_SPAWNFAIL, 0);
                for h in [present_srv, p_cli, hdi_srv, h_cli, fbx_a, fbx_b] {
                    if berry_handle_close(h) != 0 {
                        trap();
                    }
                }
                eco_skip(b"guifbd spawn");
            }
        }
    }
    close_frame(frame_source); // skipped GUI or failed spawn
    // ---- AM-2b：压力 Event 装载断言（机制面接线）+ AM-2e 观测臂起 ----
    // 门 = H_FB 在席（GOP 相——内核侧第 8 插与 fb VMO 5/fbinfo 6/endB_fb 7
    // 同分支插入，同相必在表）。探针 = `object_signal(H_PRESSURE, 0, 0)`
    // 零位面（get_raw 三门控在表/Event/SIGNAL 右；clear|set=0 → 位值不动
    // + wake 掩码 0 无命中——纯装载验证）。非 GOP 相 H_FB 先跳 = 静默零
    // 扰动（fb/virtio 惯例——PRESSURE_ARMED 恒 0，稳态观测门恒闭）；在席
    // 相探针非 0 = 接线漂移（槽缺席/缺 SIGNAL 右/类型错）→ trap 自陷
    // （「任何链断 → 自陷被杀」同口径，标记缺失 = smoke FAIL 兜底）。
    // 探针过即臂起稳态观测（AM-2e 消费沿门——消费点见 `_start` 稳态
    // loop 的 PRESSURE_ARMED poll 块）。
    // v4 刀3（boot gifts 解耦 GOP）：门 rootfs 相 + 槽位相感知（内核侧
    // 压力/版本已迁出 fb 相——rootfs 相无条件在表）。判相 = H_FB 探针
    // （槽 5 类型即真值：fb VMO → 8/9；压力 Event → 5/6）。裸相（无
    // rootfs，槽 2 = endB2 通道）整段跳过 = 原惯例零漂移。
    if berry_vmo_get_size(H_ROOTFS, &mut msz) == 0 {
        let fb_phase = berry_vmo_get_size(H_FB, &mut msz) == 0;
        let h_pressure: Handle = if fb_phase { H_PRESSURE } else { 0x0001_0005 };
        let h_ver: Handle = if fb_phase { H_VER } else { 0x0001_0006 };
        H_PRESSURE_EFF.store(h_pressure as u32, Ordering::Relaxed);
        H_VER_EFF.store(h_ver as u32, Ordering::Relaxed);
        if berry_object_signal(h_pressure, 0, 0) != 0 {
            trap();
        }
        PRESSURE_ARMED.store(1, Ordering::Relaxed);
    }
    // ---- VER（ver-hard 乙侧）：版本身份对拍装载块 ----
    // 门 = H_FB 在席（GOP 相——内核侧第 9 插 sysver VMO 与第 8 插
    // H_PRESSURE **同分支**插入，同相必在表；fb 分支嵌 rootfs_present →
    // 相内 H_ROOTFS 必在，cpio 直查无裸相拓扑）。探针 = `berry_vmo_read
    // (H_VER, …, 0, 128)` 前 128B（sysver.rs 有效长全覆盖——字符串段帽
    // 128B 合同）；解析照 kernel/src/sysver.rs `parse` 同源口径（magic
    // 0x4256_4552/hdr=1/rsv 零/level/semver/两段 NUL）+ cpio 直查
    // .berryver（tomb D1 流式重扫先例——berry-exec STEP_WIN 独立窗）解
    // "<ident>|level <N>|v<semver>" 三元组对拍：全等 → `eco: VER ok
    // <ident> lvl <N>`（非标记观测族——smoke 门不 gate，QEMU 实证归主
    // 会话收口）；任一不等 → `eco: VER mix` loud 行含双值片段（混合构建
    // 〔kernel 与 rootfs 异窗〕即此脸）。非 GOP 相 H_FB 先跳 = 静默零
    // 扰动（上一块同款门形）；结构链断（读败/任一侧解析败/烙印缺席）
    // = trap（「任何链断 → 自陷被杀」口径——vmo_read 拒即第 9 插接线
    // 漂移，H_PRESSURE 探针同形）。
    if H_VER_EFF.load(Ordering::Relaxed) != 0 {
        let h_ver: Handle = H_VER_EFF.load(Ordering::Relaxed) as Handle;
        ver_check(console, h_ver);
    }
    // ---- GUI-5：gui-wmd（窗口管理守护）预拉——紧随 guifbd arm、gfxdemo
    // arm 之前（ADR #61 呈现/策略分离：权威窗口表 + present/hdi 双域透传
    // 中继）。门 = guifbd spawn Ok（present_cli != 0）∧
    // cpio_find(H_ROOTFS, b"bin/gui-wmd")。rootfs 相 guifbd 门已跳 →
    // **静默跳过零新行**（gfxdemo arm 同款先例）。
    // 拓扑：wm 对（wmd 服务端面 ↔ gfxdemo 客户端面）+ 推送对（wmd push
    // 服务端面 ↔ inputd 客户端面）本段新建；present/hdi 客户端端 =
    // guifbd arm 交接件（GUI-5 端点换手：不再随 gfxdemo，改随 wmd
    // extras[2]/[3] take 迁入）。**env 冻结 8/8**（GUI-5 设计稿 §7 Q12）：
    // extras 4 枚 = [wm_srv, push_srv, present_cli, hdi_cli] + base 4 恰
    // CHAN_HND_MAX 硬帽零余量——第 5 插 = 四处抬帽另刀。
    // intent 注记（inputd arm 同款）：两对 channel_pair() **options=0**
    // ——消息借入链有意保持激活（GUI 链路 = INTERACTIVE 借入面，ADR #42 /
    // 段① §9-6）；**建点钉门内**（A5-a：门外 = rootfs 相每 boot 白建对象
    // + eco_skip 路恒泄漏）。
    let mut wm_cli: Handle = 0;
    if present_cli != 0 {
        if let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/gui-wmd") {
            // 两对本段新建（fresh 端非 dup）：w_cli 本表留（下方 gfxdemo
            // arm 消费），push_cli 存 WMD_PUSH_B（下方 inputd arm 消费）；
            // 服务端端 + 交接件 present/hdi 客户端端随 env 块 take 迁入。
            let (w_cli, wm_srv) = channel_pair();
            let (push_cli, push_srv) = channel_pair();
            // I2 四常驻源 dup（先于 extras take——原件随 spawn 迁入后本表
            // 唯一同端点句柄即此四源；监督重启 = 四源现 dup 重组同形
            // extras，见 statics 头注）。四权掩码 = 常驻 dup 源惯用形
            // （WMD_CLI_DUP 同款）；dup 败 trap = 其 dup 先例同形。
            let mut wm_srv_src: Handle = 0;
            let mut push_srv_src: Handle = 0;
            let mut present_src: Handle = 0;
            let mut hdi_src: Handle = 0;
            let dm = RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE;
            if berry_handle_duplicate(wm_srv, dm, &mut wm_srv_src) != 0
                || berry_handle_duplicate(push_srv, dm, &mut push_srv_src) != 0
                || berry_handle_duplicate(present_cli, dm, &mut present_src) != 0
                || berry_handle_duplicate(hdi_cli, dm, &mut hdi_src) != 0
            {
                trap();
            }
            match wmd_spawn(console, data_off, data_len, &[wm_srv, push_srv, present_cli, hdi_cli]) {
                Some(child) => {
                    ps_reg(b"gui-wmd", psp::STATE_ALIVE, 0); // 常驻（I2 起死亡面随监督 reap 收口——孤儿 drop 形退役）
                    // I2：监督子柄 + 四常驻源落值（wmd_supervise 消费——
                    // ps 谎账修与一次重启的前提面）。hp 先捕面已随 B1 代发
                    // 块提取退役（迟到 ack 收割的并等源改读 WMD_CHILD——
                    // store 先于代发调用，等价）。
                    // SAFETY: WMD_CHILD 单线程独占（boot arm/稳态 loop 不交叠）。
                    unsafe { WMD_CHILD = Some(child); }
                    WMD_WM_SRV_SRC.store(wm_srv_src, Ordering::Relaxed);
                    WMD_PUSH_SRV_SRC.store(push_srv_src, Ordering::Relaxed);
                    WMD_PRESENT_SRC.store(present_src, Ordering::Relaxed);
                    WMD_HDI_SRC.store(hdi_src, Ordering::Relaxed);
                    // wmd 客户端端仅此落值（兼作下方 gfxdemo arm 的 spawn Ok
                    // 标志——present_cli 0 值跳过同款）；push_cli 交 inputd
                    // arm（WMD_PUSH_B 留表即留命——EFI 相 inputd 未拉起则
                    // 恒滞 static 保活）。
                    wm_cli = w_cli;
                    WMD_PUSH_B.store(push_cli, Ordering::Relaxed);
                    // GUI-8 段②：dup 一枚 wm 客户端端落 WMD_CLI_DUP 留表
                    // （SEND|RECV 双权利——bsh fs_a 同口径）——K1 per-app 起
                    // 收窄为**控制面常驻端**（attach/detach/subscribe 代发
                    // 的临时控制端 dup 源），本体永不消费数据面（gift 面
                    // 已换轨 channel_pair+attach）。原柄 w_cli 随 gfxdemo
                    // arm extras 直递 take 后离表（其 Err/
                    // cpio 缺路关原柄不置 0），本 static 是 launcher 侧唯一
                    // 可再生 wm 端（生命周期独立——gfxdemo 失败关原柄不伤
                    // dup）。失败 trap（fsmgr fs_dup 先例同形）。DUPLICATE 位
                    //（P3-1 dup 执法）：常驻 dup 源的使命就是再 dup——掩码
                    // 须显式保位（TRANSFER 保位同款纪律）。
                    let mut w_dup: Handle = 0;
                    if berry_handle_duplicate(w_cli, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE, &mut w_dup) != 0 {
                        trap();
                    }
                    WMD_CLI_DUP.store(w_dup, Ordering::Relaxed);
                    // —— wm 订阅私有通道 RPC 面刀（plan: .agents/plans/
                    // 2026-11-17-wm订阅私有通道RPC面.md §2）：svcmgr 代发
                    // WM_SUBSCRIBE——guifbd 不持 wm 客户端端（共享队列互截
                    // 面：同端点第二消费者应答互截两路，笔记
                    // 2026-11-17-波3批B-guifbd带合成v1与wm面收线实抓），
                    // 订阅者事件通道由本块代办拉起，cli 端经 guifbd 交接对
                    // 随 'm' 投递——guifbd 表跟随面即该通道唯一客户端，
                    // 「单 wm 客户端前提」由此结构性成立。
                    // 静默窗 = 机制性排除交叠（stdhello 预拉同款注释先例，
                    // 下方 C-1 刀 3 段）：本块至 gfxdemo take w_cli 前是 wm
                    // 队列唯一在途方——wmd 全部出站帧均请求触发、广播只发
                    // 属主/订阅者事件通道，请求-应答严格串行零混流面。
                    // 守卫继承：本块整体在 wmd arm 门（present_cli≠0 ∧
                    // cpio gui-wmd 在席）内——rootfs 相结构性零新行零新
                    // 句柄。B1 起整段提取为 `wm_subscribe_deliver`（guifbd
                    // 监督重启共用形——wmd_spawn 共用芯同款纪律）；源改读
                    // WMD_CLI_DUP 常驻源（w_dup 已于 :1537 同值落表，逐字
                    // 零漂移）。
                    wm_subscribe_deliver(console, guifbd_fx_a);
                }
                None => {
                    ps_reg(b"gui-wmd", psp::STATE_SPAWNFAIL, 0);
                    // Err 全在 env send 前——六 fresh/交接端无一被 take：
                    // wm 对 ×2 + push 对 ×2 本段新建须回收；present/hdi 客户
                    // 端端虽 guifbd arm 所建，换手失败已无人交付（guifbd 侧
                    // 服务端端互钉常活），一并回收 + 置 0（防下方 arm 误
                    // 用）——显式回收防表槽泄漏（vnet Err 路先例形态）。
                    // I2：四常驻源 dup 同批回收（spawn 未成即无重启面）。
                    for h in [
                        wm_srv,
                        w_cli,
                        push_srv,
                        push_cli,
                        present_cli,
                        hdi_cli,
                        wm_srv_src,
                        push_srv_src,
                        present_src,
                        hdi_src,
                    ] {
                        if berry_handle_close(h) != 0 {
                            trap();
                        }
                    }
                    eco_skip(b"gui-wmd spawn");
                }
            }
        } else {
            // cpio 缺 gui-wmd（手工裁剪镜像面）：present/hdi 客户端端未被
            // take（guifbd 侧服务端端已迁入不受影响），显式回收
            // （gfxdemo arm cpio 缺分支同款 close-only；零新行——置 0 死存
            // 弃：换手后无读者，编译器证死存即警告，GUI-2段③ 先例同形）。
            if berry_handle_close(present_cli) != 0 {
                trap();
            }
            if berry_handle_close(hdi_cli) != 0 {
                trap();
            }
        }
    }
    // ---- GUI-4 段②：gui-inputd 预拉（virtio-tablet 输入服务）。inputd
    // 不依赖 present_cli，须显式复用无屏门；另需 H_MMIO 与清单条目。
    // P1-1：inputd 无 fs/net/blk 依赖（不吃 fb 几何——gift 面 = in_b +
    // 可选 wmd push 端），自旧位（fsmgr/vnet 后）前移到 wmd arm 后、
    // gfxdemo 阻塞 reap 前——push_b 接线依赖保序（WMD_PUSH_B wmd Ok 路
    // 存值），spawn 仍先于两大阻塞收割点发出（与 vblk/vnet/guifbd 并行
    // boot）。
    //
    // intent 注记（台账 6，v1 可达面）：input 域 channel 由本表 channel_pair()
    // 创建、**options=0**——不设 CHAN_OPT_NO_INTENT，消息借入链（4-3c：收端按
    // 每消息重导 eff = min(declared, msg_intent)）有意保持激活 = GUI 规划 GUI-4
    // 行「intent INTERACTIVE」的 v1 唯一可达形态。UNSPECIFIED(0x00) 顶档语义下
    // 借入恒不抑制（4-3c 数值序）；svcmgr/bsh 自身 declared 不变——内核侧
    // berry_intent 自申报 = 另刀。ADR #42 / 段① §9-6。
    //
    // 常驻不 reap（A74：reap 首步 wait 30s 帽必超时）；stdin 哑喂 Some(&[])；
    // recv 容量按「协议定值 1 op + 富余」判面（段① serve() 已落，本刀零改）。
    // GUI-5：extras 追加 wmd 推送客户端端（WMD_PUSH_B——wmd arm Ok 路存
    // 值；0 = wmd 未起 → extras 仍单枚，inputd 现行为逐字节保留）。失败面
    // = close(in_b) + close(in_a)（+ push_b 在席时第三枚）+ eco_skip——bsh
    // inputpoll 面静默降级（input_h()==0 → "input: absent"）。
    if berry_vmo_get_size(H_MMIO, &mut msz) != 0 {
        eco_skip(b"mmio absent");
    } else if !gui_preload || gui_off() {
        // 无屏或 GUI 服务关 → 输入守护也不拉。降级行由 guifbd 臂
        // 统一点名，本臂不重复打。INPUT_A 留 0 → bsh
        // inputpoll 面「input: absent」、launcher 的 input gift 截断，与 inputd
        // 缺席形同口径。
    } else if let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/gui-inputd") {
        let (in_a, in_b) = channel_pair();
        // GUI-5 推送端追加（fsmgr fgifts 条件切片同款）：WMD_PUSH_B 非 0 =
        // wmd 已起，extras 次位随行 push_b（inputd 侧 libc `wm_push_h()`）。
        let push_b = WMD_PUSH_B.load(Ordering::Relaxed);
        let mut igifts = [in_b, 0 as Handle];
        let igifts: &[Handle] = if push_b != 0 {
            igifts[1] = push_b;
            &igifts
        } else {
            &igifts[..1]
        };
        // stdin 面：gift[2] 前要求 gift[1] 在位（berry-exec assert）——占位
        // dummy（空 feeder + 立即 EOF；inputd 服务永不读 stdin，vnet 同款）。
        match spawn_probed(
            configured, &mut touch,
            SpawnSpec {
                name: b"bin/gui-inputd",
                data_off,
                data_len,
                stdout: console,
                stack_pages: 8,
                stdin_feed: Some(&[]),
                stdin_handle: None,
                args: &[],
                extra_gifts: igifts,
                mmio_vmo: Some(H_MMIO),
                mmio_va: VIRTIO_MMIO_VA,
                intent: 0,
                force_eager: true,
                env: &[],
                boot_role: true,
            },
        ) {
            Ok(child) => {
                ps_reg(b"inputd", psp::STATE_ALIVE, 0); // 拉起即常驻（boot 自验门成败都活——serve 常驻）
                // 常驻不 reap。`INPUT ok` 标记由 boot 期 input_selftest 打
                // （SUBSCRIBE RPC 走本端 in_a——net_a 转 client 同款）；
                // `gui-inputd: up slot=… cal=…` 诊断行（ABS 域真值源）由
                // inputd 自打。
                INPUT_A.store(in_a, Ordering::Relaxed);
                // push_b 已被 take 迁入 inputd 表——static 清零防后续误用
                // （fsmgr blk_cli 同款；已迁值不可 close）。
                WMD_PUSH_B.store(0, Ordering::Relaxed);
                // B1：监督子柄留存（总审计 P0 弃柄面就此收口——guifbd/
                // WMD_CHILD 同款）。SAFETY: 单线程独占。
                unsafe { INPUTD_CHILD = Some(child); }
            }
            Err(()) => {
                ps_reg(b"inputd", psp::STATE_SPAWNFAIL, 0);
                // Err 全在 env send 前——in_b/push_b 未被 take，新鲜端显式
                // 回收防表槽泄漏（vnet 同款；push_b = wmd push 服务端端的
                // 对端，close = 服务端端成孤儿——但 spawn 已败，wmd 推送链
                // 已断，留表无保活意义）。
                if berry_handle_close(in_b) != 0 {
                    trap();
                }
                if berry_handle_close(in_a) != 0 {
                    trap();
                }
                if push_b != 0 && berry_handle_close(push_b) != 0 {
                    trap();
                }
                WMD_PUSH_B.store(0, Ordering::Relaxed);
                eco_skip(b"inputd spawn");
            }
        }
    }
    // ---- GUI-2 段③：gfxdemo（首个 gfx 消费者）预拉——紧随 wmd arm ----
    // 门 = wmd spawn Ok（wm_cli != 0——客户端端仅 Ok 路落值，兼作标志）
    // ∧ cpio_find(H_ROOTFS, b"bin/gfxdemo")。rootfs 相 guifbd 门已跳
    //（`fb absent`）→ 标志 0 → **静默跳过零新行**（inputd INPUT_A==0
    // 静默跳过同款先例——§0「静默」的字面落实，不设 GFX absent 行）。
    // 拓扑（GUI-5 端点换手）：wm 客户端端随 extras[0] **直递**（fresh 端
    // 非 dup——fs_b/net_b 先例；gfxdemo 侧 libc `wm_cli_h()` 消费，wm 六
    // op + present/hdi 中继同端，0 = 自行降级退 exit(0)）；present/hdi
    // 客户端端已随 wmd arm 换手迁移（本 arm 不再触碰）；stdout=console
    //（`GFX ok` 全链断言过自打）；stdin Some(&[]) 占位（extras 非空须
    // stdin 槽在位——berry-exec assert）。**阻塞 reap 收退出码**
    //（stdhello 预拉同形；berry-exec REAP_TIMEOUT 30s 在册）：零码零新行
    //（GFX ok 归 gfxdemo 自打）；非零/Err 面 eco 行续走（失败隔离——标记
    // 缺失 = smoke FAIL 兜底）。**不 ps_reg**（thr 先例注记——瞬态验收件
    // 不入账，PS ok n= 零漂移）。
    if wm_cli != 0 {
        // 开机双模式 §5.2/§9（任务书 V5）：**生产形不拉 gfxdemo**——直接走下方
        // 「cpio 缺 gfxdemo」分支（回收 wm_cli、`WMD_CLI_DUP` 留给启动器装配），
        // `FBSERVE ok` 到 `LAUNCH ok` 之间 17 到 18 秒的图形自检与屏上测试图随之
        // 消失。ktest 形（`noktest` 缺席）照旧拉起并阻塞 reap（smoke-image 与
        // gui8-smoke 的 `GFX ok`/`GFXF ok` 断言面不变）。
        let gfxdemo = if prod_form() { None } else { cpio_find(H_ROOTFS, b"bin/gfxdemo") };
        if let Some((data_off, data_len)) = light_shell {
            // Exclusive client in lieu of gfxdemo; no desktop launcher, FS or
            // app-control gift. The original input endpoint stays supervised.
            let mut input = 0;
            let src = INPUT_A.load(Ordering::Relaxed);
            #[cfg(feature = "watch-semantic-consumer")]
            let mut shell_gifts = [wm_cli, 0, watch_query_child, 0];
            #[cfg(not(feature = "watch-semantic-consumer"))]
            let mut shell_gifts = [wm_cli, 0, 0, 0];
            #[cfg(feature = "watch-semantic-consumer")]
            let shell_gift_count = if watch_query_child != 0 { 3 } else { 2 };
            #[cfg(not(feature = "watch-semantic-consumer"))]
            let shell_gift_count = 2;
            #[cfg(feature = "watch-semantic-consumer")]
            let shell_args: &[&[u8]] = if cpio_find(H_ROOTFS, b"etc/watch-screen-off").is_some() {
                &[b"--boot-ack", b"--screen-off"]
            } else {
                &[b"--boot-ack"]
            };
            #[cfg(not(feature = "watch-semantic-consumer"))]
            let shell_args: &[&[u8]] = &[];
            let shell_spawn = if src == 0 || berry_handle_duplicate(src, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER, &mut input) != 0 {
                Err(())
            } else {
                shell_gifts[1] = input;
                #[cfg(feature = "watch-semantic-consumer")]
                let shell_result = spawn_watch_probed(SpawnSpec {
                    name: b"bin/berry-watch-shell", data_off, data_len, stdout: console,
                    // The retained Ui<5> semantic face is stack-only; keep it
                    // inside a bounded 16-page guest stack without touching
                    // the watch heap/dynamic allocation contract.
                    stack_pages: 16, stdin_feed: None, stdin_handle: None, args: shell_args,
                    extra_gifts: &shell_gifts[..shell_gift_count], mmio_vmo: None, mmio_va: 0,
                    intent: 0, force_eager: true, env: &[], boot_role: false,
                }, &mut face);
                #[cfg(not(feature = "watch-semantic-consumer"))]
                let shell_result = spawn_probed(true, &mut face, SpawnSpec {
                    name: b"bin/berry-watch-shell", data_off, data_len, stdout: console,
                    stack_pages: 16, stdin_feed: None, stdin_handle: None, args: &[],
                    extra_gifts: &shell_gifts[..shell_gift_count], mmio_vmo: None, mmio_va: 0,
                    intent: 0, force_eager: true, env: &[], boot_role: false,
                });
                shell_result
            };
            if shell_spawn.is_err() {
                close_frame(input);
                close_frame(wm_cli);
                #[cfg(feature = "watch-semantic-consumer")]
                { close_frame(watch_query_child); watch_query_child = 0; }
                eco_skip(b"watch-shell spawn");
            } else {
                // The successful env send transferred this endpoint.
                #[cfg(feature = "watch-semantic-consumer")]
                { watch_query_child = 0; }
            }
        } else if let Some((data_off, data_len)) = gfxdemo {
            match spawn_rootfs_elf(
                H_ROOTFS,
                &SpawnSpec {
                    name: b"bin/gfxdemo",
                    data_off,
                    data_len,
                    stdout: console,
                    // 刀4 k4 统计面（T3/T6 双 101 帧对拍数组）把 main 帧推过
                    // 8 页帽——guest 冒烟 EXCEPTION D-abort 实抓（写落保护页，
                    // SP 低于栈底 0x150）；d-3c hexyl 同口径抬页（bsh/ps 同档
                    // 16）。帧内大数组留栈走此路，不动 gfxdemo 源。
                    stack_pages: 16,
                    stdin_feed: Some(&[]),
                    stdin_handle: None,
                    args: &[],
                    extra_gifts: &[wm_cli],
                    mmio_vmo: None,
                    mmio_va: 0,
                    intent: 0,
                    force_eager: false,
                    env: &[],
                    boot_role: false,
                },
            ) {
                Ok(child) => {
                    // k4 统计段（101 拍点网格采样 + 17 帧回执链）+ 刀6 k6 段
                    // （k6p 定点窗 + det 形 k6t/k6l + k6h 210 拍——A5 升档
                    // 2 拍确认 + 2 帧生效窗，预热 4 拍×2 段 + k6f 逐帧）
                    // 在 TCG+宿主争用下墙钟远超常规 30s 帽——run3/5 实证：主
                    // boot ~165s、per_frame 形 park 走 1Hz 重扫 ~480s worst
                    // ——per-arm 抬帽 600s，其余 arm 零扰动（真挂死由 boot
                    // deadline 兜底 FAIL，臂帽只是早响面）。
                    match child.reap_with_timeout(600 * 1_000_000_000) {
                        // 零码零新行——GFX ok 归 gfxdemo 自打（stdhello 的
                        // EXIT ok 同位，本 arm 无自证标记面）。
                        Ok(0) => {}
                        Ok(_) => eco_skip(b"gfx code"),
                        Err(()) => {
                            // 挂死/帽尽：berry-exec 不冒险回收（reap 超时
                            // 路）——原柄 w_cli 仍滞挂死进程表。此时若续走
                            // 接线 launcher = 同一 wm 端点双持有者（滞留原
                            // 柄 + dup 柄）并发 recv、应答互截，违 wmd「单
                            // wm 客户端串行」头注前提——dup 柄回收 + 清零，
                            // launcher arm 门落空静默跳过（此路径 GFX 标记
                            // 已缺 = smoke FAIL 兜底在前，无标记漂移面；
                            // GUI-8 wiring 刀审查修：gfxdemo arm 内本分支
                            // 时 WMD_CLI_DUP 恒非 0——门 wm_cli!=0 ⟸ wmd
                            // Ok 路 dup 已 store）。
                            if berry_handle_close(WMD_CLI_DUP.load(Ordering::Relaxed)) != 0 {
                                trap();
                            }
                            WMD_CLI_DUP.store(0, Ordering::Relaxed);
                            eco_skip(b"gfx reap");
                        }
                    }
                }
                Err(()) => {
                    // Err 全在 env send 前——wm 客户端端未被 take，显式回收
                    // 防表槽泄漏（vnet 同款；wmd 侧服务端端互钉常活，
                    // GFX/GFXF 标记已缺 = smoke FAIL 兜底）。
                    if berry_handle_close(wm_cli) != 0 {
                        trap();
                    }
                    eco_skip(b"gfxdemo spawn");
                }
            }
        } else {
            // cpio 缺 gfxdemo（手工裁剪镜像面）：wm 客户端端未被 take
            //（wmd 侧服务端端已迁入不受影响），显式回收防表槽泄漏（本
            // arm Err 路同款；常驻 svcmgr 表零终身滞留物）。
            if berry_handle_close(wm_cli) != 0 {
                trap();
            }
        }
    }
    // ---- P1-1：vblk 自验门后置收割点（blk_selftest——BLKD ok 第 14 标记）----
    // 无依赖预拉（vblk/vnet/guifbd + wmd/inputd 接线链）的 spawn 已全部
    // 发出、gfxdemo 阻塞 reap 已过——此刻 vblk 与整条 GUI 链并行 boot 已
    // 久，自验 RPC 通常即刻应答（60s 帽只兜整体挂死）。过门 → `BLKD ok` +
    // BLK_OK 置位，blk_cli 交下方 fsmgr 预拉段（take 迁移 = extras[2]）
    // ——此后 fsmgr 是 vblk 唯一 client，串行 RPC 无回复抢答面（A-5 语义
    // 零漂：fsmgr 仍只见「已过门」端点，boot 序不变）。未过门 → close 止
    // 损 + blk_cli=0 → fsmgr extras 两项（RAM-only 降级）。
    // 开机双模式 §9（任务书 V5）：生产形走只读探针 [`blk_probe`]（读 LBA0 印章扇区、
    // 验应答链回填——不写用户盘），`BLKD ok` 与 BLK_OK 语义不变（数据盘在位 = vblk
    // 应答读）；ktest 形照旧写 LBA5 读回对拍（smoke 断言面零漂）。
    if blk_cli != 0 {
        let probe = if prod_form() { blk_probe(blk_cli) } else { blk_selftest(blk_cli) };
        match probe {
            Ok(()) => {
                let _ = send_retry(console, BLKD_OK.as_ptr(), BLKD_OK.len());
                // 数据盘在位旗（GUI-8 R1 判别器 v2）：真 virtio-blk 应答写读
                // LBA5 过才达此（EFI 冻结相 usb-storage 非 vblk 域，自验即
                // 拒 eco: blkd write → 恒 0）。
                BLK_OK.store(1, Ordering::Relaxed);
            }
            Err(why) => {
                eco_skip(why);
                // 未交付即无人持有服务端——close 止损（vblk 进程经 pair 互钉
                // 常活，BLKD 标记已缺 = smoke FAIL 兜底）。
                if berry_handle_close(blk_cli) != 0 {
                    trap();
                }
                blk_cli = 0;
            }
        }
    }
    // ---- P6 A-1：fsmgr（RAM-fs 服务）预拉起（公共、控制、可选块设备端）----
    // mkcpio 名序 bsh 首位、fsmgr 第 3——但 bsh 的 gift[3]（fs 客户端端）
    // 依赖 fsmgr 先起：主走查前 cpio_find 直查先拉（主走查无 fsmgr arm，
    // 条目自然跳过）。拓扑：本表持 fs_a → dup 出 SEND|RECV 交 bsh（bsh
    // arm 内）；fs_b 随 env 块 extras[0] 迁入 fsmgr（libc `gift2_h()`）；
    // extras[1] 仅受理私有派生；blk_cli（vblk 服务端端，自验门已过）随 extras[2] 迁入
    // （libc `blk_h()`）——fsmgr 启动即 eager FAT init（vblk 已在服务，
    // 首读不候）。无 bin/fsmgr / spawn 失败 = fs_client=0 → bsh 退回三元
    // gift（libc `fs_h()==0` → 「fs not available」降级不死 shell，向后
    // 兼容）。
    let mut fs_a_h: Handle = 0;
    let mut fs_client: Handle = 0;
    if let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/fsmgr") {
        let (fs_a, fs_b) = channel_pair();
        // fs 客户端端双权利：SEND（发请求）+ RECV（收应答）——bsh 的
        // `>`/`cat`/`ls` 双向面。DUPLICATE 位（P3-1）：本 dup 结果
        // fs_client 流 bsh 成 fs_h()，bsh fs_gifts/net_gifts 会再 dup 铸
        // 孙辈 gift——常驻 dup 源语义，掩码须显式保位。
        let mut fs_dup = 0 as Handle;
        if berry_handle_duplicate(fs_a, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE, &mut fs_dup) != 0 {
            trap();
        }
        // 公共文件客户端永远只收到 fs_a 的副本。控制端不经主通道传递。
        let (control, control_server) = channel_pair();
        let fgifts = [fs_b, control_server, blk_cli];
        let fgifts = &fgifts[..if blk_cli == 0 { 2 } else { 3 }];
        // stdin 面：gift[2] 前要求 gift[1] 在位（berry-exec assert）——占位
        // dummy（空 feeder + 立即 EOF；fsmgr 永不读 stdin，EOF 留队无害）。
        // 栈 8 页（stdhello 同款 std 小程序档；A-5 Fat 结构体 ≈3.6KB 在 main
        // 栈 + init 局部 ≈2.5KB，32KiB 余量足）。
        match spawn_rootfs_elf(
            H_ROOTFS,
            &SpawnSpec {
                name: b"bin/fsmgr",
                data_off,
                data_len,
                stdout: console,
                stack_pages: 8,
                stdin_feed: Some(&[]),
                stdin_handle: None,
                args: &[],
                extra_gifts: fgifts,
                mmio_vmo: None,
                mmio_va: 0,
                intent: 0,
                force_eager: true,
                env: &[],
                boot_role: true,
            },
        ) {
            Ok(child) => {
                *fs_child = Some(child);
                ps_reg(b"fsmgr", psp::STATE_ALIVE, 0); // 拉起即常驻（FAT 降级不影响活性）
                // 开机事件环的 SYS_FS 由 fsmgr 自己在就绪点投（它经 SpawnSpec.boot_role
                // 持角色；svcmgr 无进程面，在这里投恒 -EACCES）。
                FS_CONTROL.store(control, Ordering::Relaxed);
                fs_a_h = fs_a;
                fs_client = fs_dup;
                // blk_cli 已被 take 迁移（旧值必 -EBADF，勿关）——清零防
                // 尾部兜底误关。
                blk_cli = 0;
            }
            Err(()) => {
                ps_reg(b"fsmgr", psp::STATE_SPAWNFAIL, 0);
                // Err 路全在 env send 前——fs_b/blk_cli 均未被 take、fs_dup
                // 是 fresh dup 非 take 产物，显式回收防表槽泄漏。
                if berry_handle_close(control) != 0 || berry_handle_close(control_server) != 0 {
                    trap();
                }
                if berry_handle_close(fs_dup) != 0 {
                    trap();
                }
                if berry_handle_close(fs_b) != 0 {
                    trap();
                }
                if berry_handle_close(fs_a) != 0 {
                    trap();
                }
                if blk_cli != 0 && berry_handle_close(blk_cli) != 0 {
                    trap();
                }
                blk_cli = 0;
                eco_skip(b"fs spawn");
            }
        }
    }
    // ---- cbox 刀 2：电池自检落账（battery）——fsmgr Ok 后、launcher 前的机械
    // 唯一 fs client 窗（fs 端点集刚建：本表持 fs_a_h/fs_client；vnet 已起
    // 〔F122 前移臂，vblk 后〕但 gift 面＝net_b 单枚零 fs 端，能力模型下结构性
    // 不可发 fsproto 请求；launcher/app 未起——机制性排除交叠非时序赌目
    // （应答私有化之后交叠也不再混流，窗口次序保留）；论证前提随 F122
    // 滚新：保护事实从「vnet 未起」升格为「vnet 零 fs 端持有」的端点
    // 持有性形态）。期望 n≥1（boot
    // 期 rogue 自验件确定性 fault 在册）；fs
    // 缺席形 fs_client==0 = eco 降级行、不发标记；RAM-only 形（EFI 冒烟
    // 路）fsmgr 照起：账本落 RAM 树、标记照发——盘面真值验收走主路
    //（spec 验证节）。----
    let mut fs_ok = false;
    if fs_client != 0 {
        match cbox_flush(fs_client) {
            Ok(n) => { fs_ok = true; cbox_ok_line(console, n); }
            Err(_) => eco_line(console, b"cbox bat"),
        }
    }
    // SAFETY: boot ledger flush has returned. Only CBOX_IN is used for
    // stdout below. Death flushes cannot start until the supervision loop.
    let mf = manifest_window(unsafe { &mut *core::ptr::addr_of_mut!(CBOX_OUT) });
    // —— 开机双模式 §5.3/§9（任务书 V5）：生产形的 `.bap` 入表 + bsh 几何记账——
    //    目录扫描 [`cpio_catalog_scan`] 与特权包度量在 launcher_assemble **之前**同步跑一次：
    //    走查整段不跑后 `APP_SLOTS_TBL`/`APP_ACCOUNT_N` 的落值改由此处承担
    //    （稳态 `app_serve_list` 每次 APP_LIST 自带 bap_scan，不依赖 app 批的 ui
    //    入册——桌面图标数据源只认这两件）。ktest 形照旧由下方走查循环收集。
    //    扫描失败（vmo 读败/cpio 畸形）= eco 行续走：已入表的槽照用、bsh 不拉起，
    //    桌面照装配（坏归档不该连坐桌面）。
    if prod_form() {
        match cpio_catalog_scan(step, cap, apps, &mut app_n) {
            Ok(g) => bsh_geom = g,
            Err(why) => eco_skip(why),
        }
        measure_boot_apps(&mut apps[..app_n], step);
        // SAFETY: 单线程，扫描毕一次性落值（下方走查毕同值再写一次，无害）。
        unsafe { APP_ACCOUNT_N = app_n; }
    }
    // （F122 收敛：vnet／gui-inputd 旧位预拉臂已删——P1-1 前移臂（vblk 后）
    // 与 GUI-4 段②前移臂（wmd 后）为正源；旧位双臂致每次 boot 双拉
    // vnet＋双 gui-inputd 共享同 MMIO，后起者复位设备、先起者 TX 落空
    // 超时 trap——红绿链 NET ok×2 实抓，flaky 源。详见六轮 survey F122。）
    // ---- GUI-8 段②：berry-launcher（桌面）装配 arm——inputd 后、stdhello
    // 前（草案 §2.3 序重排）。**D3 追认论证**（scout S3-F3）：launcher 仍
    // 在 gfxdemo 阻塞 reap 之后（单 wm 客户端序——gfxdemo 先活后死、
    // launcher 后活，wmd 头注前提保住）；fsmgr/vnet/inputd 三 arm 皆不触
    // wm 域，launcher 越其身后 = 重排安全。新位三得：fsmgr 后 = fs_client
    // 在位可让、inputd 后 = INPUT_A 在位可判、监督/serve 所需端点齐。
    // 门 = WMD_CLI_DUP != 0（= wmd Ok ∧ fb 在位；rootfs 形恒 0 → **静默
    // 跳过零新行**，48 标记零漂）。装配体 = `launcher_assemble`（boot 本
    // arm 与监督一次重启（裁决四-d）共用形）；装配表（env base 4 +
    // extras ≤4 = 8/8 恰满，bsh 满配先例，零内核抬帽）：
    //   extras[0] per-app wm 通道 cli 端（装配内 channel_pair + attach 换轨
    //            ——K1 §1.3；launcher 侧 libc `wm_cli_h()`，槽位零漂）
    //   extras[1] fs 客户端端 = fs_client 让位迁移（**R1 判别器 v2**：仅
    //            BLK_OK≠0 交互相让位（数据盘在位）；libc `fs_h()`）
    //   extras[2] app 域客户端端（arm 门内 channel_pair() 对端，服务端端
    //            APP_SVC 留本表稳态 serve——裁决二；随 fs 让位同门截断；
    //            libc `app_cli_h()`）
    //   extras[3] input 客户端端 dup（源 INPUT_A，SEND|RECV；交互相缺席
    //            → 截断；libc `input_h()`）
    // **R1 判别器 v2（第二次修约，仪器实测定谳）**：fs 让位只随交互相，
    // 判据 = BLK_OK≠0（数据盘在位 = vblk 自验过；交互相结构性配置 tablet+
    // QMP+mkfat 盘三件同挂，fsmgr 挂同一盘——「launcher 需 LAYOUT.JSN 的
    // 卷在位」语义恰合）。废案存证（M-A fallback INPUT_A≠0）：实测 EFI
    // 冻结相恒真——inputd 预拉只门 H_MMIO（virt 恒在）、spawn Ok 即 store
    // INPUT_A、tablet 探测在 inputd 进程内晚于 store（park 不回清）→ 误
    // 让位 → bsh fs_h()==0 → fs_selftest PUT64 ENOENT park → fs 族 11 标记
    // 连坐（仪器实测 PUT64 not found h=0）。冻结十段相 BLK_OK=0 → fs 留
    // bsh（[rootfs,fs,net] 三元皮现状零漂——fs 族 11 标记 + fat 段 park 形
    // 全保；首轮 WMD_CLI_DUP 判别同病 = M-A 双报形态）。
    // app/input 随 fs 让位同门截断（前缀紧致律/netd 条款镜像：app 前移落
    // fs 槽 hs[5] = 同槽不同名）→ **冻结相实形 = 恰 [wm] 一枚**（e41ae92
    // 接线刀 EFI 形同构零漂）；交互相 = [wm,fs,app,input] 满四枚。
    // **入账**：Ok 路 ps_reg(b"launcher", ALIVE, 0)（psproto 帽 18 恰容
    // ——worker F 同刀抬 17→18；时序论证：不抬帽先入账 = 表恰满丢行、
    // berryctl 自验结构性 FAIL，两件必须同刀）；常驻不 reap（wmd 同款）
    // ——探活归稳态 loop `launcher_supervise`（裁决四-d）。家名单
    // （ps_selftest has_sub 链）不添（guifbd/wmd 不在册先例）。fs 串行
    // 纪律注记：让位后 launcher = fs 唯一桌面读者（布局写在桌面态、app
    // 活时结构性无布局编辑——裁决四-b 相位互斥）；冻结相 launcher 零 fs
    // 零 app（[wm] park 形，bsh 全自验照跑）。
    if WMD_CLI_DUP.load(Ordering::Relaxed) != 0 {
        // R1 判别器 v2：交互相（BLK_OK≠0 数据盘在位）才让位 fs；冻结相 0
        // 直传 = [wm] 截断形（assemble 前缀截断纪律自处）。rootfs 形
        // BLK_OK=1（disk.img 自验过）但 arm 门 WMD_CLI_DUP==0 恒跳过——
        // 判别器不消费零漂。
        // A native production desktop may use fsmgr's RAM volume. Do not
        // claim a block device or change the QEMU test/Shell gift ordering.
        let lg_fs: Handle = if BLK_OK.load(Ordering::Relaxed) != 0
            || (prod_form() && DESKTOP_KEYS.load(Ordering::Relaxed) != 0) {
            fs_client
        } else {
            0
        };
        let took = if launcher_assemble(console, lg_fs, configured.then_some(&mut launcher)).is_ok() {
            // GUI 形 fs 常驻别名（NET_A 先例——**不随 bsh 关**）：app 域
            // serve 的 fs 授能源（app_launch fs_a 参数）+ 监督重启 fs gift
            // 现 dup 源。fs 缺席形 fs_a_h==0 存 0 = 空占位无害。
            FS_A.store(fs_a_h, Ordering::Relaxed);
            true
        } else {
            false
        };
        // **让位 = 真实迁移点**（对抗审查 M0 裁定）：Ok 且 lg_fs≠0 = take
        // 成立（extras[1] 随 env 迁入子表）→ 局部归零防 bsh 复用；Ok 而
        // lg_fs==0 = 未涉让位；Err/cpio 缺 = assemble 契约原样归还（未
        // close）——两路 fs_client 原值流 bsh，cpio 手工裁剪角不饿死。
        if took && lg_fs != 0 {
            fs_client = 0;
        }
    }
    // ---- C-1 刀 3：stdhello 预拉起——vnet 之后、主走查（bsh spawn）前 ----
    // 原 arm 位置（名序 stdhello 在 bsh/hexyl 后）与 bsh 启动自验（fs 自验
    // PUT/GET + FAT/FATW 链 = 秒级多轮 RPC）并发共用 fs 通道 = 回复混流面
    // （当年的机制事实：两客户交叠请求即跨客户错配，断言炸 = FAIL——fs
    // 私有应答通道刀之后应答各走各的通道，不再混流）。预拉到 bsh spawn
    // 前的次序保留（标记次序零漂移）。fs gift = fs_a
    // 的 SEND|RECV 新 dup，gifts [rootfs dup, fs 端]（gift[3] 位语义同
    // bsh，libc `fs_h()` 消费；rootfs 位占位兼 gift[1] 在位约束）；
    // fs_a_h==0（fsmgr 未起）→ 三元 gift，stdhello 自降级（FILE skip 行，
    // 标记缺失交 smoke）。stdin feeder 64B / EXIT ok 语义原 arm 原样迁居
    // （阻塞 reap 只延迟 walk，vprobe 同口径）。arm 退役为跳过。
    // 旗在此声明兼立（spawn Err 也不给 walk arm 双拉口——bsh_spawned
    // 同款纪律；恒真到 walk arm = 预拉必然先于 walk 执行）。
    let stdhello_spawned = true;
    // 开机双模式 §9（任务书 V5）：生产形整段不跑（stdhello 阻塞 reap + EXIT ok
    // 是自检件；ktest 形照旧）。
    let stdhello = if prod_form() { None } else { cpio_find(H_ROOTFS, b"bin/stdhello") };
    if let Some((data_off, data_len)) = stdhello {
        // d-3b 同款：feeder 泵 64B 确定性 pattern + EOF（read_to_end 残段
        // 缓冲面的活证）。
        const STDIN_DATA: [u8; 64] =
            *b"berryos!berryos!berryos!berryos!berryos!berryos!berryos!berryos!";
        let stdin: &[u8] = &STDIN_DATA;
        let mut rootfs_dup = 0 as Handle;
        if berry_handle_duplicate(H_ROOTFS, RIGHT_READ | RIGHT_TRANSFER, &mut rootfs_dup) != 0 {
            trap();
        }
        let mut fs_std = 0 as Handle;
        if fs_a_h != 0 && berry_handle_duplicate(fs_a_h, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER, &mut fs_std) != 0
        {
            trap();
        }
        let gifts = [rootfs_dup, fs_std];
        let gifts: &[Handle] = if fs_std != 0 { &gifts } else { &gifts[..1] };
        match spawn_rootfs_elf(
            H_ROOTFS,
            &SpawnSpec {
                name: b"bin/stdhello",
                data_off,
                data_len,
                stdout: console,
                stack_pages: 8,
                stdin_feed: Some(stdin),
                stdin_handle: None,
                args: &[],
                extra_gifts: gifts,
                mmio_vmo: None,
                mmio_va: 0,
                intent: 0,
                force_eager: false,
                env: &[],
                boot_role: false,
            },
        ) {
            Ok(child) => {
                ps_reg(b"stdhello", psp::STATE_ALIVE, 0);
                // Plan B v0.5 原语义：reap 返真退出码，`EXIT ok` 只在
                // code==0 打（stdhello 恒 main 返 0）。reap 失败保 alive——
                // EXIT ok 已缺 = FAIL 已响，alive 是诚实下界。
                match child.reap() {
                    Err(()) => eco_skip(b"exit reap"),
                    Ok(0) => {
                        ps_exit(b"stdhello", 0);
                        let _ = send_retry(console, EXIT_OK.as_ptr(), EXIT_OK.len());
                    }
                    Ok(c) => {
                        ps_exit(b"stdhello", c);
                        eco_skip(b"exit code");
                    }
                }
            }
            Err(()) => {
                ps_reg(b"stdhello", psp::STATE_SPAWNFAIL, 0);
                // Err 三路全在 env send 前——gift dup 未被 take，显式回收防
                // 表槽泄漏（bsh arm 同款）。
                if berry_handle_close(rootfs_dup) != 0 {
                    trap();
                }
                if fs_std != 0 && berry_handle_close(fs_std) != 0 {
                    trap();
                }
                eco_skip(b"elf bad");
            }
        }
    }
    // ---- C-2a：uutils core 家族单子验收（`U1 ok` = rootfs 相第 25 标记）。
    // stdhello 预拉同窗口的串行次序：每子 EOF + 阻塞 reap 后才起下一个
    // （当年是单活跃客户纪律——交叠即混流；应答私有化之后并发也不混流，
    // 次序保留为标记次序与资源峰值零漂移；bsh arm 在本 arm 之后）。fsmgr 未起（fs_a_h==0）→
    // 静默跳过（rootfs 相 fsmgr 链断本就该 FAIL——U1 缺失 loud）。
    // 开机双模式 §9（任务书 V5）：生产形整段不跑 uutils 自验（`U1 ok`）。
    // SAFETY: cbox_flush above has returned; cbox_death_flush is confined to
    // supervision after this function returns. Boot's U1 and hexyl use only
    // [..got] in sequence, and neither they nor the pager retain a borrow.
    let stdout_win: &mut [u8; 4096] = unsafe { &mut *core::ptr::addr_of_mut!(CBOX_IN) };
    if !prod_form() && fs_a_h != 0 && u1_selftest(console, fs_a_h, &mut stdout_win[..U1_WIN_LEN]) {
        let _ = send_retry(console, U1_OK.as_ptr(), U1_OK.len());
    }
    // 走查早退、无 bsh 和 bsh 收尾共用。只接收尚未迁出的客户端；
    // FS_A 是原柄别名，不是 dup，留到 fsmgr 死亡才关。
    let release_boot_fs = |client: Handle, source: Handle| {
        if client != 0 && berry_handle_close(client) != 0 {
            trap();
        }
        if source != 0 && source != FS_A.load(Ordering::Relaxed) && berry_handle_close(source) != 0 {
            trap();
        }
    };
    // 开机双模式 §5.3（任务书 V5）：生产形走查循环一次不进——hello/hexyl/
    // simbattery/vprobe/devmgr 五个 spawn 臂与 .bap 收集臂全在体内；.bap 入表
    // 与 bsh 几何改由上方 launcher 装配前的 [`cpio_catalog_scan`] 同步承担。
    // ktest 形（`!prod_form()`）循环体逐字零漂。
    while !prod_form() && pos < cap {
        let want = ((cap - pos).min(step.len() as u64)) as usize;
        if berry_vmo_read(H_ROOTFS, step.as_mut_ptr(), pos, want) != 0 {
            eco_skip(b"vmo_read failed");
            release_boot_fs(fs_client, fs_a_h);
            return;
        }
        match berry_loader::cpio_step(&step[..want], pos, cap) {
            Ok(berry_loader::StepOutcome::End) => break,
            Ok(berry_loader::StepOutcome::Entry(s)) => {
                let (name, data_off, data_len, next) = (s.name, s.data_off, s.data_len, s.next_off);
                // 名字从步进窗借引用：下一轮 cpio_step 前用完（spawn 内的
                // env 发送即消费点，之后只碰共享 IO 窗）。
                if name == "bin/hello" {
                    match spawn_rootfs_elf(
                        H_ROOTFS,
                        &SpawnSpec {
                            name: name.as_bytes(),
                            data_off,
                            data_len,
                            stdout: console,
                            stack_pages: 1,
                            stdin_feed: None,
                            stdin_handle: None,
                            args: &[],
                            extra_gifts: &[],
                            mmio_vmo: None,
                            mmio_va: 0,
                            intent: 0,
                            force_eager: false,
                            env: &[],
                            boot_role: false,
                        },
                    ) {
                        // hello 常驻（10s 周期睡眠不回收）——入账。
                        Ok(_) => {
                            ps_reg(b"hello", psp::STATE_ALIVE, 0);
                            let _ = send_retry(console, ECO_OK.as_ptr(), ECO_OK.len());
                            // X-6 观测行（hello = 最小 demand bin）。
                            x6_mark(console)
                        }
                        Err(()) => {
                            ps_reg(b"hello", psp::STATE_SPAWNFAIL, 0);
                            eco_skip(b"elf bad");
                        }
                    }
                } else if name == "bin/stdhello" {
                    // C-1 刀 3：预拉段（vnet 后、walk 前）已 spawn + 阻塞
                    // reap + EXIT ok——fs gift 单客户窗口须在 bsh spawn 前
                    // （当年的理由是与 bsh 启动自验并发会回复混流；应答私有化
                    // 之后不再混流，次序保留），见预拉段注。本 arm 退役为跳过；旗未立 = 预拉段被跳过
                    // 的对抗面，可见降级行。
                    if !stdhello_spawned {
                        eco_skip(b"stdhello not pre-pulled");
                    }
                } else if name == "bin/hexyl" {
                    // d-3c：D4 路线①最终验证——上游 main.rs 逐字未动的生态
                    // 程序。argv 追加 `--color=never`（0.17 默认 Color=Always
                    // 会打 ANSI 码；plain 输出 = 宿主同版管道对照可逐字比）
                    // ——clap 真解析面，多 argv 首例。stdin = 0x00..=0xff
                    // 全字节 pattern（256B 恰一条消息 = inline 帽边界活证）。
                    // 栈 32 页：clap/Once/fmt 链实测深 ≈64KB——8 页栈用穿后
                    // **下行栈静默扎进自己映像 RW 页**，首中 0x30a000 页的
                    // `__aarch64_have_lse_atomics` 翻非零 → cortex-a72（无
                    // LSE）上 `casa` = UNDEFINED 自陷（d-3c 排障实录）。
                    // musl 默认 128KiB 栈同此口径。
                    const HEXYL_STDIN: [u8; 256] = {
                        let mut a = [0u8; 256];
                        let mut i = 0;
                        while i < 256 {
                            a[i] = i as u8;
                            i += 1;
                        }
                        a
                    };
                    let stdin: &[u8] = &HEXYL_STDIN;
                    // 私有 stdout 终验通道（d-3c）：fd1/2 交接本对 `out_c` 而
                    // 非共享 console——稳态矩阵的打印会在 192B 分片边界间插花
                    // （实跑：0xa0 行被 A/B 循环 + `DEMO ok` 撕开），对表行做
                    // grep 标记 = 时序竞速；svcmgr 收齐全量逐字节比对基准后打
                    // **单消息原子** `HEXYL ok`（每 boot 确定性成立）。
                    let (out_s, out_c) = channel_pair();
                    match spawn_rootfs_elf(
                        H_ROOTFS,
                        &SpawnSpec {
                            name: name.as_bytes(),
                            data_off,
                            data_len,
                            stdout: out_c,
                            stack_pages: 32,
                            stdin_feed: Some(stdin),
                            stdin_handle: None,
                            args: &[b"--color=never"],
                            extra_gifts: &[],
                            mmio_vmo: None,
                            mmio_va: 0,
                            intent: 0,
                            // eager 止血带（X-6 批供 0x24 楔死待裁期间）：
                            // hexyl 84 页 demand 装载实测 11.4s（≈6 页/s 吞吐
                            // 墙），eager 全幅预拷 ~336KiB+128KiB 栈瞬完（R2
                            // 注册方案「即回 eager 时代 10s 即完」）。瞬态足迹
                            // <0.5MiB 且终验后即 reap——128MiB 预算内零险。
                            force_eager: true,
                            env: &[],
                            boot_role: false,
                        },
                    ) {
                        Err(()) => eco_skip(b"elf bad"),
                        Ok(child) => {
                            // hp 传入 = 等 EOF 同等 TERMINATED（GUI 根修第二轮 V-2
                            // 同形）。急装子（上方 force_eager: true）没有分页面，
                            // EOF 超帽不踢门、直接降级（见 verify_hexyl 头注）。
                            verify_hexyl(out_s, console, child.hp, stdout_win);
                            // Plan B：终验后 best-effort 回收（Err 静默跳过——
                            // HEXYL ok 语义只锚定输出面，不叠回收成败；30s 帽
                            // 内 EOF 已收 = 子进程退出在即，常态瞬回）。
                            let _ = child.reap();
                        }
                    }
                    // out_c 原值：子表已持 SEND 别名（dup 迁移），本表副本使命已毕
                    if berry_handle_close(out_c) != 0 {
                        trap();
                    }
                    if berry_handle_close(out_s) != 0 {
                        trap();
                    }
                } else if name == "bin/bsh" {
                    // A-2：交互 shell bsh——**SDK-1a §1.2 起延后拉起**：本 arm
                    // 只记包内几何（data_off/data_len），spawn 整体挪到走查毕
                    // app 批之后的 `if let Some((off, len)) = bsh_geom` 段
                    // （原 arm 体逐字迁居，gift 拓扑注释随行）——app 批要给
                    // app 装 fs gift，结构性拿不到 dup 源（原 arm spawn Ok 后
                    // 关 fs_a_h；「bsh 自此是 fs_a 队列唯一读者」是当年的第二
                    // 条理由，应答私有化后已不成立），裁「app 批前移、bsh
                    // 延后」照旧。重复 `bin/bsh` 条目 = 可见降级。
                    if bsh_geom.is_some() {
                        eco_skip(b"bsh dup");
                    } else {
                        bsh_geom = Some((data_off, data_len));
                    }
                } else if name == "bin/simbattery" {
                    // sim-S1 M2-b：sim 电池快照注入服务（常驻 daemon，
                    // `docs/sim设备通道与契约设计-v1.1.md` §6）——fd0 = 帧
                    // 通道 RECV 端（task_simcon 转发的 UART1 字节流）、
                    // gift[0] = ACK SEND 端（libc `sim_ack_h()`）、fd1/2 =
                    // console 直打。门 = boot 插的 sim 礼物对**双双**在席
                    // （双 dup 探针：RX 探 RECV + ACK 探 SEND，任一 -EBADF
                    // = 门闭）：**门闭静默跳过**——裸相/smoke/EFI 每 boot
                    // 都走本 arm，eco_skip 会污染无门相串口（B4 零扰动
                    // 硬线）；门开 spawn 失败才 loud（SIMBAT 标记缺失 +
                    // 宿主 client 超时双兜底）。常驻不 reap（hello 同款
                    // ps_reg 入账）。
                    // 双探针的由来（2026-11-07 红 smoke 定谳，单探针假开
                    // 事故）：无 sim 相 slot5/6 被 _start 首 channel_pair
                    // 占用——end0 值恰=H_SIM_RX 且自留真 RECV 权（RX 单探
                    // 真通过=假开），而 end1 迁入 echo 子（spawn_child 迁移
                    // 自证）后 slot6 整 boot 反复换主 gen 翻，ACK 陈值
                    // 0x0001_0006 查表必 -EBADF——假开下场 = extra_gifts
                    // 带陈值进礼物 channel_send → -EBADF → berry-exec
                    // send!=0 自陷杀 svcmgr（死档 x0=-9 PC=0x8b44，walk
                    // 悬于本 arm，vprobe/BSH/INPUT 起全缺）。ACK 探针把
                    // 假开掐死在门前：slot6 陈值必败 → 门真闭静默跳过。
                    let mut probe: Handle = 0;
                    let mut probe_ack: Handle = 0;
                    if berry_handle_duplicate(H_SIM_RX, RIGHT_RECV, &mut probe) == 0
                        && berry_handle_duplicate(H_SIM_ACK, RIGHT_SEND, &mut probe_ack) == 0
                    {
                        berry_handle_close(probe);
                        berry_handle_close(probe_ack);
                        match spawn_rootfs_elf(
                            H_ROOTFS,
                            &SpawnSpec {
                                name: name.as_bytes(),
                                data_off,
                                data_len,
                                stdout: console,
                                stack_pages: 8,
                                stdin_feed: None,
                                stdin_handle: Some(H_SIM_RX),
                                args: &[],
                                extra_gifts: &[H_SIM_ACK],
                                mmio_vmo: None,
                                mmio_va: 0,
                                intent: 0,
                                force_eager: false,
                                env: &[],
                                boot_role: false,
                            },
                        ) {
                            Ok(_) => ps_reg(b"simbattery", psp::STATE_ALIVE, 0),
                            Err(()) => eco_skip(b"sim spawn"),
                        }
                    }
                } else if name == "bin/vprobe" {
                    // P6 A-2：virtio-mmio 探测（用户态驱动地基第一刀）——
                    // H_MMIO 经 `SpawnSpec::mmio_vmo` 映进子空间固定 VA
                    // （berry-exec `VIRTIO_MMIO_VA` 单源），子程序读规范头
                    // 四字断言 transport 在席自打 `VIRTIO ok`（rootfs 相第
                    // 12 标记，vprobe 自有输出面）。防御：窗口缺席（旧 boot
                    // 无 P6 拓扑）= get_size -EBADF → 可见降级不 spawn（本
                    // arm 在 rootfs 相必过——新内核下 handle 恒在）。reap
                    // Err → 降级行（标记锚 vprobe 输出不受 reap 成败影响，
                    // hexyl best-effort 同口径）；Ok(_) 码不判（vprobe 断言
                    // 失败走 trap——fault 杀退出码 -14，码不分故障种类，诊断
                    // 靠 vprobe 自打 bad regs 行）。mkcpio 名序 vprobe 末位（v > s）
                    // ——stdhello 预拉段的阻塞 reap 在 walk 前，只延迟不挡
                    // 本 arm。
                    let mut msz = 0u64;
                    if berry_vmo_get_size(H_MMIO, &mut msz) != 0 {
                        eco_skip(b"mmio absent");
                    } else {
                        match spawn_rootfs_elf(
                            H_ROOTFS,
                            &SpawnSpec {
                                name: name.as_bytes(),
                                data_off,
                                data_len,
                                stdout: console,
                                stack_pages: 8,
                                stdin_feed: None,
                                stdin_handle: None,
                                args: &[],
                                extra_gifts: &[],
                                mmio_vmo: Some(H_MMIO),
                                mmio_va: VIRTIO_MMIO_VA,
                                intent: 0,
                                force_eager: false,
                                env: &[],
                                boot_role: false,
                            },
                        ) {
                            Ok(child) => {
                                if child.reap().is_err() {
                                    eco_skip(b"vprobe reap");
                                }
                            }
                            Err(()) => eco_skip(b"vprobe spawn"),
                        }
                    }
                } else if name == "bin/devmgr" {
                    // 驱动子系统收口刀（devmgr v1 接线——devmgr v1 笔记契约
                    // 「授窗 + gift」兑现；smoke 标记面按接线约束不加，现役
                    // 断言链零漂移）：MMIO 槽枚举 + 驱动匹配 + 服务状态报告的
                    // 观察件，跑完即退自检件——vprobe 同款 spawn + 阻塞 reap。
                    // 窗 = H_MMIO 经 SpawnSpec::mmio_vmo 授能（vprobe 同款，
                    // EL0 永不自造物理窗）；通道 = gift[2] 递 ps 查询端（libc
                    // gift2_h——账本行名 × ALIVE 是 v1 无 /svc 命名空间的现役
                    // 等价物），本侧服务一笔 PS_LIST（bc_run_sub 同款收发）。
                    // 账本不入册（hexyl/vprobe 同例——18 行恰满 256B 帧帽，
                    // 零漂移）；退出码不判（vprobe 同口径——窗几何错 devmgr
                    // 自打诊断行后 exit 1，报告面自足）。mkcpio 名序本条目在
                    // bsh 与 hexyl 之间到访：预拉族（vblk/vnet/PM 双服务/
                    // guifbd/inputd/fsmgr）此刻皆已入账，报告 ✓/✗ 有真值；
                    // vprobe/hello 尚未起且不在驱动表内，无告警面。窗口缺席
                    // = 可见降级不 spawn（vprobe 同款防御）。
                    let mut msz = 0u64;
                    if berry_vmo_get_size(H_MMIO, &mut msz) != 0 {
                        eco_skip(b"mmio absent");
                    } else {
                        let (q_a, q_b) = channel_pair();
                        match spawn_rootfs_elf(
                            H_ROOTFS,
                            &SpawnSpec {
                                name: name.as_bytes(),
                                data_off,
                                data_len,
                                stdout: console,
                                stack_pages: 16, // musl std 小程序（ps/berryctl 同档）
                                stdin_feed: Some(&[]), // gift[1] 占位（gift[2] 前置断言——vblk 同款）
                                stdin_handle: None,
                                args: &[],
                                extra_gifts: &[q_b], // → env 块 gift[2]（devmgr 查询端）
                                mmio_vmo: Some(H_MMIO),
                                mmio_va: VIRTIO_MMIO_VA,
                                intent: 0,
                                force_eager: false,
                                env: &[],
                                boot_role: false,
                            },
                        ) {
                            Ok(child) => {
                                // ① 收请求（严格串行单请求；富余 handle 收口
                                // 丢弃——bc_run_sub 同款。帽 60s：svcmgr 顺序
                                // 走到此处即服务，慢而活着不误杀；devmgr 侧
                                // 自有 30s RPC 帽，先到先收无竞速面）。
                                const DM_CAP_NS: u64 = 60 * 1_000_000_000;
                                let mut msg = [0u8; 256];
                                let mut hh = [0 as Handle; 6];
                                let mut nb = msg.len();
                                let mut nh = hh.len();
                                let ok = loop {
                                    let s = berry_channel_recv(
                                        q_a,
                                        msg.as_mut_ptr(),
                                        &mut nb,
                                        hh.as_mut_ptr(),
                                        &mut nh,
                                    );
                                    if s == 0 {
                                        for i in 0..nh {
                                            let _ = berry_handle_close(hh[i]);
                                        }
                                        break nh == 0
                                            && psp::parse_request(&msg, nb) == Some(psp::OP_PS_LIST);
                                    }
                                    if s != BERRY_ERR_AGAIN {
                                        trap();
                                    }
                                    let mut obs = 0u64;
                                    if berry_object_wait_one(
                                        q_a,
                                        SIGNAL_READABLE,
                                        now() + DM_CAP_NS,
                                        &mut obs,
                                    ) != 0
                                    {
                                        eco_note(console, b"devmgr req");
                                        break false;
                                    }
                                };
                                // ② 表应答（encode_table_reply 单源——bc 面
                                // 共用；畸形/超帽 → ST_BAD，devmgr 侧降级
                                // unknown 不死）。
                                let mut rep = [0u8; 256];
                                let rl = match if ok { encode_table_reply(&mut rep) } else { None } {
                                    Some(l) => l,
                                    None => bad_reply(&mut rep),
                                };
                                // 对端 DEAD（devmgr 未收应答即退，send_retry
                                // 返 false）：应答丢弃 + 可见降级行，续走 ③
                                // reap/收口——自验臂不静默、也不为一个自检件
                                // 自陷。
                                if !send_retry(q_a, rep.as_ptr(), rl) {
                                    eco_note(console, b"devmgr reply");
                                }
                                // ③ 阻塞 reap（vprobe 同款——枚举报告已由
                                // devmgr 自打到 console，reap 只收尸；Err →
                                // 降级行不阻 walk）。
                                if child.reap().is_err() {
                                    eco_skip(b"devmgr reap");
                                }
                                if berry_handle_close(q_a) != 0 {
                                    trap();
                                }
                            }
                            Err(()) => {
                                // Err 全在 env send 前——q_b 未被 take，两新鲜
                                // 端显式回收防表槽泄漏（vblk 同款）。
                                if berry_handle_close(q_b) != 0 || berry_handle_close(q_a) != 0 {
                                    trap();
                                }
                                eco_skip(b"devmgr spawn");
                            }
                        }
                    }
                } else if name.starts_with("app/") && name.ends_with(".bap") {
                    // app-0 a-2：app 包整条目收集（'a'<'b' 排序在一切 bin/
                    // 前——收集完 bin/ arms 才轮到，启动批在主走查毕统一走）。
                    // mkapp 门禁已保形状，但 rootfs 是外部输入面——防御照旧：
                    // id 域/BAP_MAX/槽满 = 可见降级不炸 svcmgr（单 app 坏不
                    // 连坐）。BAP_MAX 双端执法（mkapp 生产侧 + 本消费侧同值
                    // ——berry-manifest 单源，a-3 对抗审查 U2）。
                    // 开机双模式 §5.3（任务书 V5）：收集体抽成 [`bap_collect`]——与生产形
                    // 的 [`cpio_catalog_scan`]（走查不跑时的同源收集）共用一份守卫。
                    if let Err(why) = bap_collect(name[4..name.len() - 4].as_bytes(), data_off, data_len, apps, &mut app_n) {
                        eco_skip(why);
                    }
                }
                pos = next;
            }
            Err(_) => {
                eco_skip(b"cpio bad");
                release_boot_fs(fs_client, fs_a_h);
                return;
            }
        }
    }
    if !prod_form() { measure_boot_apps(&mut apps[..app_n], step); }
    // GUI-8 段②：走查记账面持久化——APP_LIST/APP_SPAWN 的数据源计数
    // （apps 槽表本体即 static APP_SLOTS_TBL，恒存活；此处镜像 app_n 供
    // 稳态 serve 分界。SAFETY: 单线程，walk 毕一次性落值）。
    unsafe { APP_ACCOUNT_N = app_n; }
    // P6 A-1 兜底：归档无 bin/bsh（fs 面无消费者）——fs_client/fs_a 留表
    // 无害但关掉更干净；fsmgr 常驻不受影响（fs_b 互钉 + 子表自持）。
    // A-5：归档无 bin/fsmgr 时 blk_cli 未被 take——同兜底关（vblk 经
    // pair 互钉常活，无 client 只是闲置）。
    // SDK-1a §1.2：bsh 延后拉起——bsh_geom.is_some() 时 fs 端点还要交给
    // app 批（fs 授能）与 bsh 拉起段（fs_client take），此处不得提前关
    // （旧序「bsh arm spawn Ok 已置 0」的隐式跳过条件在延后态失效，显式
    // 门取代；bsh spawn 成败均在其后收尾）。
    if bsh_geom.is_none() {
        release_boot_fs(fs_client, fs_a_h);
        fs_client = 0;
        // app 批只能使用仍在表中的常驻源，不能沿用刚关掉的值。
        fs_a_h = FS_A.load(Ordering::Relaxed);
    }
    if blk_cli != 0 {
        if berry_handle_close(blk_cli) != 0 {
            trap();
        }
    }
    // ---- app-0 a-2：.bap 启动批（收集槽全量拉起；`APP ok n=` = rootfs
    // 相第 21 标记）——确定性状态谓词：每槽 bap_scan → manifest parse →
    // 双守卫 → 拉起 → EOF/reap 真码 0，全过才打（任一降级 = 标记缺失 =
    // smoke FAIL；裸跑 app_n==0 零扰动）。**裁决 B（波 4）后谓词两支**：
    // 非 [ui] 槽 = 拉起 ∧ 退出真码 0（原形）；[ui] 槽 = 入册 + gui
    // deferred 记账（拉起权归 launcher——常驻 park 形由 boot 批拉起 =
    // app_reap_tail 永等，W4-RECON §1.7 铁律）。deferred 槽计入 ok
    // （n=9 仍打——语义 = 拉起子集 ∧ deferred 子集全过）。SDK-1a §1.2：
    // 批块先于 bsh 拉起（appd fs 授能传 fs_a_h——此刻仍持，app 批窗口
    // app 为 fs_a 队列唯一活动客户端：app_launch 对 console=true 阻塞
    // reap、console=false collect_eof+reap，任一时刻至多一个 app 存活
    // 发 fs RPC）。
    // 开机双模式 §5.3（任务书 V5）：生产形 app 批整体不跑——p3_sig_guard
    // （berry-verify 预检）、app_launch 守卫链与 [ui] 入册记账行、非 ui app
    // 拉起与 reap、`APP ok n=`/`APPUI ok n=` 全部缺席；逐臂副作用读码结论：
    // 零稳态依赖（桌面图标数据源 = APP_SLOTS_TBL + APP_ACCOUNT_N，serve 期
    // app_serve_list 自带 bap_scan/ui 入窗；见 services-report 依赖表）。
    // CLI/GUI 分离注：本批不受 `gui_off()` 管——ktest 形下它仍是自检批：[ui] 槽
    // 只入册不拉起（拉起权归 launcher，GUI 关即 launcher 不在、无人拉），非 ui
    // 的控制台 app 照由本批拉起并验退出码。与无帧缓冲拓扑同口径（那一拓扑下
    // 本批照跑）；「GUI 关不拉 GUI」的承诺面 = 五个 GUI 服务预拉臂（生产形）。
    if app_n > 0 && !prod_form() {
        let mut ok = 0usize;
        // GUI-7：ui 面独立谓词（与拉起成败解耦——失败隔离两方向：ui 元数据
        // 坏不拦拉起、拉起坏不抹 ui 验证；Absent 不计入 decl）。
        let mut ui_decl = 0usize;
        let mut ui_ok = 0usize;
        for i in 0..app_n {
            if !apps[i].content_ok {
                eco_app(console, &apps[i].id[..apps[i].id_len], b"content denied");
                continue;
            }
            // app-1 D1：APPTOMB 改 selftest/ 前缀打包后不入走查收集——
            // 批面零特判（v1.0 白名单 skip 立法已退役）。
            // P3 案 c：装载期验签守卫（调用侧插入——头注/app_launch 注记；
            // 先于守卫链 = 验签子独立解析面，语义零漂）。
            let sig_ok = p3_sig_guard(
                console,
                &apps[i].id[..apps[i].id_len],
                apps[i].bap_off,
                apps[i].bap_len,
                step,
            );
            if tree_probe::product_locked() && !sig_ok {
                eco_app(console, &apps[i].id[..apps[i].id_len], sigproto::ECO_SIG_REFUSED);
                continue;
            }
            let (launched, uface, tail) = app_launch(
                console,
                fs_a_h,
                true, // 裁决 B：boot 批 [ui] app 入册不拉起（头注/W4-RECON §1.7）
                // 回读等待门只作用于开机批（fw_cfg `opt/berry/itwait` 经 env bit3）。
                IT_WAIT_ON.load(Ordering::Relaxed),
                &apps[i].id[..apps[i].id_len],
                apps[i].bap_off,
                apps[i].bap_len,
                step,
                mf,
                icons,
                views,
            );
            // M-C γ-分·boot 批：同步消费收口尾（行为零漂——批窗口仍单
            // app 串行收口，`APP ok n=` 谓词 = 拉起 ∧ 退出真码 0 不变；
            // killed=false：boot 批无预期击杀形，collect_eof/reap 原样）。
            let launched = match tail {
                Some(t) => app_reap_tail(console, t, false, false),
                None => launched,
            };
            if launched {
                ok += 1;
            }
            match uface {
                UiFace::Ok => {
                    ui_decl += 1;
                    ui_ok += 1;
                }
                UiFace::Bad => ui_decl += 1,
                UiFace::Absent => {}
            }
        }
        if ok == app_n {
            // 带参形态防子串混叠（`BLKD ok n=` 同款）；n ≤ APP_SLOTS → 宽度
            // 参数化（< 10 单数字、≥ 10 两位——TERMINAL 入册起 n=10 十位
            // 入拼；抬 APP_SLOTS ≥ 100 前再扩带参宽度，b'0'+n/10 溢出
            // ASCII 数字域——TCPS_PATTERN 定值钉板同款编译期拦）。
            const _: () = assert!(APP_SLOTS < 100, "APP ok n= 两位数字形态");
            let mut line = [0u8; 12];
            line[..9].copy_from_slice(b"APP ok n=");
            let mut w = 9;
            if ok >= 10 {
                line[w] = b'0' + (ok / 10) as u8;
                w += 1;
            }
            line[w] = b'0' + (ok % 10) as u8;
            w += 1;
            line[w] = b'\n';
            let _ = send_retry(console, line.as_ptr(), w + 1);
        }
        if ui_decl > 0 && ui_ok == ui_decl {
            // GUI-7（rootfs 相 45→46）：`APPUI ok n=`——ui 面全验过才打
            // （任一 Bad = 标记缺失 = smoke FAIL，`APP ok` 同款确定性状态
            // 谓词）。宽度参数化同 `APP ok`（< 10 单数字、≥ 10 两位）
            // ——APP_SLOTS < 100 双钉板。
            const _: () = assert!(APP_SLOTS < 100, "APPUI ok n= 两位数字形态");
            let mut line = [0u8; 14];
            line[..11].copy_from_slice(b"APPUI ok n=");
            let mut w = 11;
            if ui_ok >= 10 {
                line[w] = b'0' + (ui_ok / 10) as u8;
                w += 1;
            }
            line[w] = b'0' + (ui_ok % 10) as u8;
            w += 1;
            line[w] = b'\n';
            let _ = send_retry(console, line.as_ptr(), w + 1);
        }
        // 回读等待门的批尾对账（仅门开时出行——`itwait` 键缺席 = 零行）：
        // `ITW ok n=<d>` = 开机批全过 ∧ 每枚「等到已退」都走 `it --` 放行支 ∧ ≥1；
        // 否则 `ITW miss w=<w> d=<d> to=<t>`。行名避开裸相 `WAIT ok`。
        if IT_WAIT_ON.load(Ordering::Relaxed) {
            let w0 = IT_WAIT_N.load(Ordering::Relaxed);
            let d0 = IT_DASH_N.load(Ordering::Relaxed);
            let t0 = IT_WAIT_TO.load(Ordering::Relaxed);
            let mut line = [0u8; 64];
            let mut n;
            if ok == app_n && w0 == d0 && d0 > 0 {
                n = b"ITW ok n=".len();
                line[..n].copy_from_slice(b"ITW ok n=");
                n = push_dec(&mut line, n, d0 as u64);
            } else {
                n = b"ITW miss w=".len();
                line[..n].copy_from_slice(b"ITW miss w=");
                n = push_dec(&mut line, n, w0 as u64);
                line[n..n + 3].copy_from_slice(b" d=");
                n += 3;
                n = push_dec(&mut line, n, d0 as u64);
                line[n..n + 4].copy_from_slice(b" to=");
                n += 4;
                n = push_dec(&mut line, n, t0 as u64);
            }
            line[n] = b'\n';
            let _ = send_retry(console, line.as_ptr(), n + 1);
        }
    }
    // ---- app-1 段 a-1：freeze-first 自验（tomb_selftest——APPTOMB 走
    // selftest/ 前缀 cpio 直查后由此拉起：suspend → 8s 静默窗零收 → WAKE
    // 臂（AM-1.5 冻结窗 send PROBE → token 收 WAKE_PENDING 通知 → 解冻）
    // → RESUME/RESUMED+PROBED 握手，全过打 `FROZEN ok n=1` + `WAKE ok
    // n=1`（+ 段 b 尾 `TOMB ok n=1`）；判据载体 = lifecycle 通道〔审修
    // H1〕）----
    // 开机双模式 §9（任务书 V5）：生产形不跑 apptomb 一族（FROZEN/WAKE/TOMB 标记
    // 缺席）；TOMB_TBL 只被本自验读写（tomb_put/tomb_take 头注「唯一调用方」），
    // 零稳态依赖。
    if !prod_form() {
        tomb_selftest(console, step, mf, icons, views);
    }

    // ---- A-2：bsh 拉起（SDK-1a §1.2 延后段——原主走查 arm 体逐字迁居，
    // data_off/data_len 换绑 off/len，其余零改动）----
    // 交互 shell bsh——stdhello/hexyl 同链（musl target + berry-libc
    // shim）。gift 三~六元：[0] console 别名（spawn 内 dup）/ [1] **endB2
    // = H_BSH_STDIN（被 take 中转，svcmgr 自此不再持有——fd0 = console
    // 键盘行转发对端）** / [2] rootfs VMO READ dup（bsh 的 `run <name>`
    // 流式取 ELF，libc `rootfs_h()` 消费）/ [3] P6 A-1：fs 客户端端（fs_a
    // 的 SEND|RECV dup——`>`/`cat`/`ls` 的 RPC 端，libc `fs_h()`；
    // fs_client==0 = fsmgr 未起）/ [4] A2-3：netd 共享端（NET_A 的
    // SEND|RECV dup——libc `netd_h()`：ATTACH 登记与回退态的 RPC 走它；
    // 登记成功的进程其后的 RPC 与 bsh 的 EVS 自验走各自的私有端点，libc
    // `netd_cli_h()`；NET_A==0 = vnet 未起 = EFI/裸拓扑，静默不装）；[7] GUI-4 段②：
    // input 客户端端（INPUT_A dup——inputd 未起静默不装，只随 net 后
    // 入列守槽序）。栈 16 页（无 clap
    // 链）。`BSH ok` 由 bsh 自打（自驱自验：内部 `run hexyl` 收齐
    // 2156B——rootfs 相第 8 标记）；prompt/交互为化妆面。此刻拉起 =
    // app 批已收口（下方 Ok 面关 fs_a_h；「bsh 恢复 fs_a 队列唯一读者」
    // 是当年的理由，应答私有化后只是历史）。
    // Production skips the self-test walk. Actually run the board enumerator
    // and probe the serving network stack (a deviceless vnet rejects DNS).
    let devmgr = configured && probe_devices(console);
    let net = NET_A.load(Ordering::Relaxed);
    let net_ok = configured && net != 0 && dns_rpc(net, b"localhost")
        .is_ok_and(|r| r.st == ndp::ST_OK && r.addr == [127, 0, 0, 1]);
    // The catalog scan and its scratch borrows have ended. Answer one LIST
    // before waiting for the shell's private ACK; never allow a boot SPAWN.
    let app = APP_SVC.load(Ordering::Relaxed);
    let listed = launcher.rx != 0 && app != 0
        && berry_object_wait_one(app, SIGNAL_READABLE, now() + 1_200_000_000, &mut 0) == 0
        && app_serve_one(console, true);
    let mut ok = svcmgr::product_ready::Confirmed {
        fs: fs_ok, net: net_ok, serial: false, power: power.confirm(), thermal: thermal.confirm(),
        inputs: touch.response(), watch: face.confirm(), launcher: launcher.confirm() && listed,
    };
    // A serial product has one free gift after rootfs/fs/net. Deliver its
    // snapshot only after bsh acknowledges the real stdin/console endpoints.
    let serial = configured && bsh_geom.is_some() && fs_client != 0 && net != 0
        && INPUT_A.load(Ordering::Relaxed) == 0;
    let mut snapshot = [0u8; 230];
    let ready = if serial { 0 } else {
        product_ready(console, bsh_geom.is_some(), fs_child.as_ref(), devmgr, ok, &mut snapshot, false)
    };
    if let Some((off, len)) = bsh_geom {
        // DUPLICATE 位（P3-1 dup 执法）：本 rootfs_dup 流 bsh 成
        // rootfs_h()——bsh fs_gifts/net_gifts 再 dup 铸孙辈 gift（uu/fat/
        // nets 族自验面），常驻 dup 源语义须掩码显式保位（TRANSFER 同款）。
        let mut rootfs_dup = 0 as Handle;
        if berry_handle_duplicate(H_ROOTFS, RIGHT_READ | RIGHT_TRANSFER | RIGHT_DUPLICATE, &mut rootfs_dup) != 0 {
            trap();
        }
        // A2-3 第五 extras：netd 服务端端。NET_A==0（vnet 未起 = EFI/裸
        // 拓扑）静默不装——bsh 侧 netd_h()==0 跳过同口径。槽序固定：netd
        // 只随 fs 之后入列（libc 按位落种 hs[6]→netd——前缀紧致会让 netd
        // 落进 fs 槽 hs[5] 造成同槽不同名；fs 缺席而 vnet 在位时 netd 一并
        // 让位——GUI-8 段② R1 判别器后此形 = **交互相专属**（BLK_OK≠0
        // 才让位 fs：冻结相 bsh 三元皮现状零漂；交互相 bsh 退 [rootfs] 单
        // 皮在 fs_selftest 客户端侧 park，新相自订契约）。
        let mut netd_dup = 0 as Handle;
        let net = NET_A.load(Ordering::Relaxed);
        if fs_client != 0 && net != 0 {
            // DUPLICATE 位（P3-1）：netd_dup 流 bsh 成 netd_h()——
            // net_gifts 第三元再 dup 面（rootfs_dup 注释同款）。
            if berry_handle_duplicate(net, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE, &mut netd_dup) != 0 {
                trap();
            }
        }
        // GUI-4 段②第六 extras：input 客户端端。INPUT_A==0（inputd 未起 =
        // 裸/EFI/B4 拓扑）或 netd 让位（netd_dup==0）时静默不装——bsh 侧
        // input_h()==0 跳过同口径。槽序固定（netd 条款镜像）：input 只随
        // netd 之后入列（libc 按位落种 hs[7]→input——前缀紧致会让 input
        // 落进 netd 槽 hs[6] 造成同槽不同名；netd 缺席而 inputd 在位的
        // 理论拓扑里 input 一并让位，现无此 recipe）。
        let mut input_dup = 0 as Handle;
        let inp = INPUT_A.load(Ordering::Relaxed);
        let mut reply = 0;
        if serial {
            (reply, input_dup) = channel_pair();
        } else if inp != 0 && netd_dup != 0 {
            if berry_handle_duplicate(inp, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER, &mut input_dup) != 0 {
                trap();
            }
        }
        // Watch query endpoint is after fs and occupies the existing extras[2]
        // slot (the watch product has no netd endpoint). Keep DUPLICATE so bsh
        // can hand a per-command copy to berryctl.
        #[cfg(feature = "watch-semantic-consumer")]
        let mut watch_query_dup = 0;
        #[cfg(not(feature = "watch-semantic-consumer"))]
        let watch_query_dup: Handle = 0;
        #[cfg(feature = "watch-semantic-consumer")]
        if watch_query_host != 0 && fs_client != 0
            && berry_handle_duplicate(
                watch_query_host,
                RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE,
                &mut watch_query_dup,
            ) != 0
        {
            trap();
        }
        let mut gifts = [rootfs_dup, 0 as Handle, 0 as Handle, 0 as Handle];
        // GUI-8 段② 让位路由（R1 判别器 v2——BLK_OK）：交互相（数据盘在
        // 位）fs_client 已随 launcher extras take 迁入（arm 归零），此门走
        // else = [rootfs] 单 gift；冻结相/rootfs 形 fs 未让位 → 四元/三元
        // 满配现状零漂（同一门三相）。
        let gifts: &[Handle] = if fs_client != 0 {
            gifts[1] = fs_client;
            if netd_dup != 0 {
                gifts[2] = netd_dup;
                if input_dup != 0 {
                    gifts[3] = input_dup;
                    &gifts[..4]
                } else {
                    &gifts[..3]
                }
            } else {
                #[cfg(feature = "watch-semantic-consumer")]
                if watch_query_dup != 0 {
                    gifts[2] = watch_query_dup;
                    &gifts[..3]
                } else { &gifts[..2] }
                #[cfg(not(feature = "watch-semantic-consumer"))]
                &gifts[..2]
            }
        } else {
            &gifts[..1]
        };
        let bsh_args: &[&[u8]] = if serial { &[b"--boot-ack"] }
            else if desktop_fault_diag() { &[b"--no-selftest"] } else { &[] };
        let mut boot_env: [&[u8]; 2] = [&[]; 2];
        let count = prod_form() as usize;
        if prod_form() { boot_env[0] = fontgift::prod_form_lines()[0]; }
        boot_env[count] = &snapshot[..ready];
        let bsh = spawn_rootfs_elf(
            H_ROOTFS,
            &SpawnSpec {
                name: b"bin/bsh",
                data_off: off,
                data_len: len,
                stdout: console,
                stack_pages: 16,
                stdin_feed: None,
                stdin_handle: Some(H_BSH_STDIN),
                // 切片 4.3 诊断靴：steady 故障哨兵在卷时 `--no-selftest` 直进
                // 交互循环（自验链在 TCG 上分钟级阻塞，会拖过事务窗）——
                // stdin 仍是原 H_BSH_STDIN（串口键盘直达 bsh，随机挑战由此
                // 应答）。普通靴零参数零漂移。
                args: bsh_args,
                extra_gifts: gifts,
                mmio_vmo: None,
                mmio_va: 0,
                intent: 0,
                force_eager: true,
                // 开机双模式 §9（剥自检）：生产形多导一行 `BERRY_PROD_FORM=1`——bsh 据它
                // 跳过 boot 自验链直进交互循环（同 `--no-selftest` 机理）。自验链 spawning
                // 几十个测试子进程、约 45 条串口标记，与启动器装字库抢 CPU；ktest 形照旧
                // 全链（导空片 = 消息流逐字节零漂）。
                env: &boot_env[..count + (ready != 0) as usize],
                boot_role: false,
            },
        );
        if serial {
            ok.serial = bsh.as_ref().is_ok_and(|ch| boot_ack(reply, ch.hp) == 1);
            let n = product_ready(console, bsh.is_ok(), fs_child.as_ref(), devmgr, ok, &mut snapshot, false);
            if n != 0 && bsh.is_ok() { let _ = send_retry(reply, snapshot.as_ptr(), n); }
            close_frame(reply);
        }
        if bsh.is_err() {
            // Err 三路（首窗读/elf_head/几何前置）全在 env send 前——
            // rootfs_dup/fs_client/netd_dup/input_dup 均未被 take，显式回
            // 收防表槽泄漏（Ok 路径已被 take，关旧值必 -EBADF，勿在此关）。
            if berry_handle_close(rootfs_dup) != 0 {
                trap();
            }
            if fs_client != 0 && berry_handle_close(fs_client) != 0 {
                trap();
            }
            if netd_dup != 0 && berry_handle_close(netd_dup) != 0 {
                trap();
            }
            if input_dup != 0 && berry_handle_close(input_dup) != 0 {
                trap();
            }
            #[cfg(feature = "watch-semantic-consumer")]
            close_frame(watch_query_dup);
            ps_reg(b"bsh", psp::STATE_SPAWNFAIL, 0);
            eco_skip(b"elf bad");
        } else {
            ps_reg(b"bsh", psp::STATE_ALIVE, 0);
            #[cfg(feature = "watch-semantic-consumer")]
            { close_frame(watch_query_host); watch_query_host = 0; }
            // Ok：fs_client/netd_dup/input_dup 已被 take 迁移（旧值必 -EBADF，勿关）；
            // 本表 fs_a 用毕关——bsh 的 dup 与本表别名共享同一 ObjRef 队列，
            // 关别名只减引用（队列由 bsh 侧撑着；「bsh 自此是 fs_a 队列唯一
            // 读者」是当年的理由，应答私有化后只是历史）。NET_A 是本表常驻别名（留表即留命——保
            // vnet 服务端端的对端；本表只在 `_start` 的 netd 两自验里收该
            // 队列，其后不再收——netd_dup 在位时，两自验之后这条队列的读者
            // 只剩回退到共享端的进程：登记成功的进程在私有端点上收自己的
            // 应答，bsh 的 EVS 自验也走它的私有端点），不随 bsh 关闭。fs_client/fs_a_h 的旧「置 0 收尾」
            // 随 §1.2 迁居成为死写（本块即函数末语）——删。
        }
        // 成败均只关未交给 FS_A 的本地原柄。别名不是 dup，由稳态收割一次。
        release_boot_fs(0, fs_a_h);
    }
    // X-6 观测行（boot 尾点）：走查 + app 批毕——尾窗（simbattery/vprobe/
    // app 批拉页）至此收口。恰 {hello, hexyl, 尾} 三点对齐 bench 冻结词形
    // 契约（stdhello/U1 在首行前 = 黑暗基线不发）；walk 早退降级路径不经
    // 此（该 boot 本已 FAIL，行数即证据）。生产形不打（开机双模式 §9：走查与
    // app 批都不跑，尾点没有观测对象；`tools/bench.py` 只在自检形消费本行）。
    if !prod_form() {
        x6_mark(console);
    }
    #[cfg(feature = "watch-semantic-consumer")]
    { close_frame(watch_query_host); close_frame(watch_query_child); }
}

/// At most one pass over the immutable, read-only boot packages. This is not
/// a cache for writable volumes. No new resident byte buffers or periodic work.
#[inline(never)]
fn measure_boot_apps(apps: &mut [AppSlot], scratch: &mut [u8]) {
    static PINS: [[u8; 32]; svcmgr::admission::PIN_COUNT] =
        include!(concat!(env!("OUT_DIR"), "/boot-pins.rs"));
    for app in apps {
        app.content_ok = svcmgr::admission::matches_boot_content(
            &app.id[..app.id_len], app.bap_off, app.bap_len, &PINS, scratch,
            |at, part| berry_vmo_read(H_ROOTFS, part.as_mut_ptr(), at, part.len()) == 0,
        );
    }
}

/// `.bap` 条目收集（app-0 a-2；开机双模式 §5.3 起为走查臂与生产形
/// [`cpio_catalog_scan`] 的共用体）：id 域/BAP_MAX/槽满 = `Err(eco 素材)`
/// 可见降级不炸 svcmgr（单 app 坏不连坐）。`id` = 名剥 `app/` 前缀与 `.bap`
/// 后缀（ASCII 前后缀剥除由调用方做——两处调用点同式）。BAP_MAX 双端执法
/// （mkapp 生产侧 + 本消费侧同值——berry-manifest 单源，a-3 对抗审查 U2）。
fn bap_collect(
    id: &[u8],
    data_off: u64,
    data_len: u64,
    apps: &mut [AppSlot],
    app_n: &mut usize,
) -> Result<(), &'static [u8]> {
    if id.is_empty() {
        return Err(b"app id empty");
    }
    if id.len() > ID_MAX {
        return Err(b"app id long");
    }
    if data_len > BAP_MAX as u64 {
        return Err(b"app bap big");
    }
    if *app_n >= APP_SLOTS {
        return Err(b"app too many");
    }
    let n = *app_n;
    apps[n].id[..id.len()].copy_from_slice(id);
    apps[n].id_len = id.len();
    apps[n].bap_off = data_off;
    apps[n].bap_len = data_len;
    *app_n = n + 1;
    Ok(())
}

/// 生产形（`noktest` 在席）的 cpio 目录扫描——从走查里剥出来的**纯收集面**
/// （开机双模式 §5.3、任务书 V5）：只做走查里两件不 spawn 的事——
/// `app/*.bap` 入 `APP_SLOTS_TBL`（[`bap_collect`]，桌面图标数据源）与
/// `bin/bsh` 几何记账（延后拉起段消费；重复条目保首个，走查臂「bsh dup」
/// 同语义但不打行——生产形零新诊断行）。返回 bsh 几何（归档无 bin/bsh =
/// `None`）。`Err` = H_ROOTFS 读败 / cpio 畸形（走查同款两因；调用方 eco 行
/// 续走，已入表的槽照用）。步进窗 `step` 与走查共用（生产形走查不进，零交叠）。
fn cpio_catalog_scan(
    step: &mut [u8],
    cap: u64,
    apps: &mut [AppSlot],
    app_n: &mut usize,
) -> Result<Option<(u64, u64)>, &'static [u8]> {
    let mut bsh_geom: Option<(u64, u64)> = None;
    let mut pos = 0u64;
    while pos < cap {
        let want = ((cap - pos).min(step.len() as u64)) as usize;
        if berry_vmo_read(H_ROOTFS, step.as_mut_ptr(), pos, want) != 0 {
            return Err(b"vmo_read failed");
        }
        match berry_loader::cpio_step(&step[..want], pos, cap) {
            Ok(berry_loader::StepOutcome::End) => break,
            Ok(berry_loader::StepOutcome::Entry(s)) => {
                let (name, data_off, data_len, next) =
                    (s.name, s.data_off, s.data_len, s.next_off);
                if name == "bin/bsh" {
                    if bsh_geom.is_none() {
                        bsh_geom = Some((data_off, data_len));
                    }
                } else if name.starts_with("app/") && name.ends_with(".bap") {
                    // 守卫拒面不打行：生产形桌面优先，坏包静默不入表
                    // （ktest 形由走查臂打 eco 行）。
                    let _ = bap_collect(name[4..name.len() - 4].as_bytes(), data_off, data_len, apps, app_n);
                }
                pos = next;
            }
            Err(_) => return Err(b"cpio bad"),
        }
    }
    Ok(bsh_geom)
}

// ---- VER（ver-hard 乙侧）：版本身份对拍——kernel sysver VMO（第 9 插
// H_VER，fb GOP 相）× mkcpio .berryver 烙印（rootfs 生成式条目），三元组
// （ident/level/semver）双源对拍 → `eco: VER ok/mix` 观测行（非标记族）----

/// 读同一页的 v1 前缀与完整版本扩展；静态窗不占单页栈。
const VER_WIN_LEN: usize = svcmgr::version::VMO_READ_LEN;
/// .berryver：63B ident + level 段 + 64B 版本，留出结尾余量。
const VER_BVER_LEN: usize = 160;
/// VER eco 行窗（mix 形最坏 = 双 ident + 双 lvl/semver 片段；256B 内现实
/// ident（HEAD 固定前 12 位形 ~18B，历史 describe 形 ~25B）全宽容纳，
/// 理论极长 ident 截断——宁截断不炸机，eco_note 同款）。
const VER_LINE_LEN: usize = 256;
const _: () = assert!(VER_WIN_LEN + VER_BVER_LEN + VER_LINE_LEN <= cbox::LEDGER_MAX);

/// VMO 面 128B 解析——kernel/src/sysver.rs `parse` 同源口径逐字段镜像：
/// magic u32@0 = 0x4256_4552 / hdr u16@4 = 1 / rsv@6 零 / level u32@8 /
/// semver u16×3@12 / @20 起 ident、rustc 两段 NUL 连续（ident 段 UTF-8
/// 校验同镜像；rustc 段只验在席——对拍三元组不含它）。任一不符 → None。
/// 与 sysver::parse 的窗缘差异：那边缓冲恒页宽（r_off 必在窗内），这边
/// 窗 = 帽本身 → rustc 段 NUL 出窗显式拒（STRS_LEN ≤ 128 合同下不可达，
/// 窗缘防御——§A145 族「字面/边界即雷」面）。
fn ver_parse_vmo(buf: &[u8]) -> Option<(&[u8], u32, (u16, u16, u16))> {
    const HDR: usize = 20;
    if buf.len() < HDR {
        return None;
    }
    if u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) != 0x4256_4552 {
        return None;
    }
    if u16::from_le_bytes([buf[4], buf[5]]) != 1 {
        return None;
    }
    if buf[6] != 0 || buf[7] != 0 {
        return None; // rsv 须零
    }
    let level = u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]);
    let semver = (
        u16::from_le_bytes([buf[12], buf[13]]),
        u16::from_le_bytes([buf[14], buf[15]]),
        u16::from_le_bytes([buf[16], buf[17]]),
    );
    let ident_end = HDR + buf[HDR..].iter().position(|&b| b == 0)?;
    let ident = core::str::from_utf8(&buf[HDR..ident_end]).ok()?;
    let r_off = ident_end + 1;
    if r_off >= buf.len() {
        return None; // rustc 段 NUL 出窗（128B 帽截断）
    }
    let r_end = r_off + buf[r_off..].iter().position(|&b| b == 0)?;
    if core::str::from_utf8(&buf[r_off..r_end]).is_err() {
        return None;
    }
    Some((ident.as_bytes(), level, semver))
}

/// 行内追加片段（容量执法：窗恒留 1B \n 槽，超宽截断——「宁截断不炸
/// 机」eco_note 同款）。§A145：cursor 派生长度、字面经 `b"…"` 整体入参
/// ——零手数定长界。
fn ver_push(line: &mut [u8], i: &mut usize, frag: &[u8]) {
    let n = frag.len().min(line.len() - 1 - *i);
    line[*i..*i + n].copy_from_slice(&frag[..n]);
    *i += n;
}

/// 行内追加无符号十进制（手排数字节——thr exit/tomb susp 同款；u32
/// ≤ 10 位，逐字节 ver_push 无独立界）。
fn ver_push_dec(line: &mut [u8], i: &mut usize, v: u32) {
    let mut dig = [0u8; 10];
    let mut dn = 0usize;
    let mut x = v;
    loop {
        dig[dn] = b'0' + (x % 10) as u8;
        dn += 1;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    while dn > 0 {
        dn -= 1;
        ver_push(line, i, &dig[dn..dn + 1]);
    }
}

/// VER 对拍主体（fb GOP 相门内调用——run_rootfs_child 装载块；门形 =
/// H_PRESSURE 块同款）。结构链断全 trap：vmo_read 拒 = 第 9 插接线漂移
/// （H_PRESSURE 探针同形）；VMO 解析败 = 内核侧合同违约（ktest 同源
/// parse 面已拦）；.berryver 缺席/读败/解析败 = mkcpio 烙印合同违约
/// （生成式条目无条件在档）。零本段自有句柄/映射——H_VER/H_ROOTFS 皆
/// boot 插入原值恒持不关（H_FB 同款 v1 政策），错误清理 = 链断 trap
/// 口径即全部。
fn ver_check(console: Handle, h_ver: Handle) {
    // SAFETY: 单线程开机核对早于 stdout 自检与 cbox 排液；cpio_find 用独立
    // STEP_WIN。三片互斥且原容量不变；返回后方可再借 CBOX_IN。
    let scratch = unsafe { &mut *core::ptr::addr_of_mut!(CBOX_IN) };
    let (vwin, rest) = scratch.split_at_mut(VER_WIN_LEN);
    let (bwin, rest) = rest.split_at_mut(VER_BVER_LEN);
    let line = &mut rest[..VER_LINE_LEN];
    if berry_vmo_read(h_ver, vwin.as_mut_ptr(), 0, VER_WIN_LEN) != 0 {
        trap();
    }
    let Some((vident, vlevel, vsem)) = ver_parse_vmo(&vwin[..svcmgr::version::VMO_PREFIX_LEN]) else {
        trap();
    };
    let Some((off, len)) = cpio_find(H_ROOTFS, b".berryver") else {
        trap();
    };
    let want = len as usize;
    if want == 0 || want > VER_BVER_LEN || berry_vmo_read(H_ROOTFS, bwin.as_mut_ptr(), off, want) != 0 {
        trap();
    }
    let Some((bident, blevel, bsem, bversion)) = svcmgr::version::parse_berryver(&bwin[..want]) else {
        trap();
    };
    let mut i = 0usize;
    let full_match = svcmgr::version::full_version_matches(vwin, bversion);
    if vident == bident && vlevel == blevel && vsem == bsem && full_match {
        // 全等：`eco: VER ok <ident> lvl <N>`（手排行——数字节末段）。
        ver_push(line, &mut i, b"eco: VER ok ");
        ver_push(line, &mut i, vident);
        ver_push(line, &mut i, b" lvl ");
        ver_push_dec(line, &mut i, vlevel);
    } else {
        // 任一不等：`eco: VER mix` loud 行含双值片段（vmo=/cpio= 两全宽
        // 三元组——肉眼可判哪段漂）。
        ver_push(line, &mut i, b"eco: VER mix vmo=");
        ver_push(line, &mut i, vident);
        ver_push(line, &mut i, b" lvl ");
        ver_push_dec(line, &mut i, vlevel);
        ver_push(line, &mut i, b" v");
        ver_push_dec(line, &mut i, vsem.0 as u32);
        ver_push(line, &mut i, b".");
        ver_push_dec(line, &mut i, vsem.1 as u32);
        ver_push(line, &mut i, b".");
        ver_push_dec(line, &mut i, vsem.2 as u32);
        ver_push(line, &mut i, b" cpio=");
        ver_push(line, &mut i, bident);
        ver_push(line, &mut i, b" lvl ");
        ver_push_dec(line, &mut i, blevel);
        ver_push(line, &mut i, b" v");
        ver_push_dec(line, &mut i, bsem.0 as u32);
        ver_push(line, &mut i, b".");
        ver_push_dec(line, &mut i, bsem.1 as u32);
        ver_push(line, &mut i, b".");
        ver_push_dec(line, &mut i, bsem.2 as u32);
    }
    line[i] = b'\n';
    let _ = send_retry(console, line.as_ptr(), i + 1);
}

// ---- C-3 段①：ps 查询 RPC——拉起账本（表驱动真值源）+ ps_selftest ----

/// ps 输出收集窗长（GUI-8 裁决五③ 随 18 帽抬：18 行 × 最坏 ~29B 渲染 ≈
/// 522B > 旧 512B——溢出即 ps 行截断；640B 帽留余。零可观测漂移：窗只
/// 是容量，行数由账本/协议决定）。
const PS_WIN_LEN: usize = 640;
// ps/berryctl run only in post_boot_checks, after the boot walk returns
// and before supervision. Reuse the former's stdout scratch with the same
// 640-byte limit. No ledger reader or writer runs in either probe.
use self::CBOX_IN as PS_WIN;
const _: () = assert!(PS_WIN_LEN <= cbox::LEDGER_MAX);

/// 账本行（name 内联定宽——no_std 零分配；name_len=0 = 空槽）。
#[derive(Clone, Copy)]
struct PsRec {
    name: [u8; psp::NAME_MAX],
    name_len: u8,
    state: u8,
    code: i32,
}

impl PsRec {
    const EMPTY: PsRec = PsRec { name: [0; psp::NAME_MAX], name_len: 0, state: 0, code: 0 };
}

/// 表容 = psp::MAX_ENTRIES（协议 REPLY_MAX 帽的表侧对偶——扩容先抬协议）。
const PS_MAX: usize = psp::MAX_ENTRIES;
static mut PS_TAB: [PsRec; PS_MAX] = [PsRec::EMPTY; PS_MAX];
static mut PS_N: usize = 0;

/// 名定位（已注册 → 该槽；新名 → 追加；表满 → None）。幂等重名改写用。
fn ps_find_slot(name: &[u8]) -> Option<usize> {
    // SAFETY: svcmgr 单线程独占（PS_TAB/PS_N，HEX_WIN 同纪律）。
    let tab = unsafe { &mut *core::ptr::addr_of_mut!(PS_TAB) };
    let n = unsafe { &mut *core::ptr::addr_of_mut!(PS_N) };
    for i in 0..*n {
        if &tab[i].name[..tab[i].name_len as usize] == name {
            return Some(i);
        }
    }
    if *n < PS_MAX {
        *n += 1;
        Some(*n - 1)
    } else {
        None
    }
}

/// 账本登记（拉起/终态统一入口；重名幂等改写）。名域拒绝面与
/// psp::ReplyBuilder::push 同款（空/超宽/内嵌 NUL 静默丢行；表满同——
/// ps_selftest 名单断言缺失会 FAIL loud 兜底）。
fn ps_reg(name: &[u8], state: u8, code: i32) {
    if name.is_empty() || name.len() > psp::NAME_MAX || name.contains(&0) {
        return;
    }
    let Some(i) = ps_find_slot(name) else {
        return;
    };
    // SAFETY: 同 ps_find_slot；i < PS_N ≤ PS_MAX 由 ps_find_slot 保证。
    unsafe {
        let r = &mut PS_TAB[i];
        r.name = [0; psp::NAME_MAX];
        r.name[..name.len()].copy_from_slice(name);
        r.name_len = name.len() as u8;
        r.state = state;
        r.code = code;
    }
}

/// 终态改写（spawn 后退出——名不在表即登记被拒/被丢，重登记为 exited 同样
/// 无害：表满时再次丢弃，口径一致）。
fn ps_exit(name: &[u8], code: i32) {
    ps_reg(name, psp::STATE_EXITED, code);
}

/// C-3 段①自验（`PS ok n=` = rootfs 相新标记）：ps bin = svcmgr 拉起账本
/// 的渲染面——预建 (ps_a, ps_b) 查询对，ps_b 经 gift[2] 迁入（libc
/// `gift2_h()`，extra_gifts 单元素恰落位 2）→ spawn → 收 1B 请求 → 账本
/// 全表编码应答（畸形请求/带 handle → [ST_BAD,0]，ps 侧 bad reply 退 1
/// loud）→ 私有 stdout 收齐渲染行 → 家名单断言（常驻拓扑真值，非验收
/// 流水——U1/uu_run 瞬态子不入账）→ 打标记。`bin/ps` 缺席（裸跑档/旧
/// rootfs）静默跳过零扰动；链内坏面 = eco_skip 可见降级 + 标记缺失
/// （smoke FAIL 兜底）。
fn ps_selftest(console: Handle) {
    let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/ps") else {
        return;
    };
    // run_rootfs_child 的 eco_skip 同款（模块级函数看不到其局部闭包——
    // 复刻保持降级行形状零漂移：`eco: <why>\n`）。
    let eco_skip = |why: &[u8]| {
        // 诊断行超长安全截断（no_std panic=halt，宁截断不炸机）。
        let m = why.len().min(18);
        let mut line = [0u8; 24];
        line[..4].copy_from_slice(b"eco:");
        line[4] = b' ';
        let n = 5 + m;
        line[5..n].copy_from_slice(&why[..m]);
        line[n] = b'\n';
        let _ = send_retry(console, line.as_ptr(), n + 1);
    };
    let (ps_a, ps_b) = channel_pair();
    let (out_s, out_c) = channel_pair();
    // 自身入账（应答编码前——查询时点恒 alive 真值）。
    ps_reg(b"ps", psp::STATE_ALIVE, 0);
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/ps",
            data_off,
            data_len,
            stdout: out_c,
            stack_pages: 16, // bsh 同档 std 小程序（无 clap 链）
            stdin_feed: Some(&[]), // gift[1] 占位（立即 EOF；uu_run 同款）
            stdin_handle: None,
            args: &[],
            extra_gifts: &[ps_b], // 单元素 → env 块 extras[0]（gift[4] 位）
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            // Err 全在 env send 前——ps_b 未被 take，显式回收（uu_run 同款）。
            if berry_handle_close(ps_b) != 0
                || berry_handle_close(ps_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            eco_skip(b"ps spawn");
            return;
        }
    };
    // ① 收请求（严格串行单请求；富余 handle 收口丢弃）。帽 60s——svcmgr
    // 顺序走到此处才服务，慢而活着不误杀（U1_EOF_CAP 同档；S-2b §5.4 ×2）。
    const PS_CAP_NS: u64 = 60 * 1_000_000_000;
    let mut msg = [0u8; 256];
    let mut hh = [0 as Handle; 6];
    let mut nb = msg.len();
    let mut nh = hh.len();
    let req_ok = loop {
        let s = berry_channel_recv(ps_a, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if s == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(hh[i]);
            }
            // 分派面：本自验拉起的是 `ps`——仅 PS_LIST 在册（berryctl 面
            // 走 bc_selftest；带 handle 随行 = 野值拒）。
            break psp::parse_request(&msg, nb) == Some(psp::OP_PS_LIST) && nh == 0;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ps_a, SIGNAL_READABLE, now() + PS_CAP_NS, &mut obs) != 0 {
            let m = b"ps: no req\n";
            let _ = send_retry(console, m.as_ptr(), m.len());
            let _ = child.reap();
            if berry_handle_close(ps_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            return;
        }
    };
    // ② 应答：请求合法 → 账本全表编码（`encode_table_reply`——push 拒 =
    // 内部超编，协议/表帽双端共识下理论不可达，仍 loud 降级）；否则
    // [ST_BAD, 0]。
    let mut rep = [0u8; 256];
    let rl = if req_ok {
        match encode_table_reply(&mut rep) {
            Some(l) => l,
            None => {
                eco_skip(b"ps table");
                bad_reply(&mut rep)
            }
        }
    } else {
        bad_reply(&mut rep)
    };
    if !send_retry(ps_a, rep.as_ptr(), rl) {
        // 对端 DEAD（ps 未收应答即退，send_retry 返 false）：渲染行无从收齐
        // ——走 no EOF 同款降级收口（标记缺失 = smoke FAIL 兜底）。不静默，
        // 也不干等 ③ 的 60s 帽（DEAD 不唤醒 READABLE 等待者）。
        let m = b"ps: peer dead\n";
        let _ = send_retry(console, m.as_ptr(), m.len());
        let _ = child.reap();
        if berry_handle_close(ps_a) != 0
            || berry_handle_close(out_c) != 0
            || berry_handle_close(out_s) != 0
        {
            trap();
        }
        return;
    }
    // ③ 渲染行收齐（EOF = libc exit 族零长消息，d-3b；帽同 60s）。
    // SAFETY: svcmgr 单线程独占（PS_WIN，HEX_WIN 同纪律）。
    let cap: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(PS_WIN) as *mut u8, PS_WIN_LEN)
    };
    let mut got = 0usize;
    let mut eof = false;
    while !eof {
        let mut m2 = [0u8; 256];
        let mut h2 = [0 as Handle; 6];
        let mut nb2 = m2.len();
        let mut nh2 = h2.len();
        let s = berry_channel_recv(out_s, m2.as_mut_ptr(), &mut nb2, h2.as_mut_ptr(), &mut nh2);
        if s == 0 {
            for i in 0..nh2 {
                let _ = berry_handle_close(h2[i]);
            }
            if nb2 == 0 {
                eof = true;
            } else {
                if got + nb2 > cap.len() {
                    let m = b"ps: overflow\n";
                    let _ = send_retry(console, m.as_ptr(), m.len());
                    let _ = child.reap();
                    if berry_handle_close(ps_a) != 0
                        || berry_handle_close(out_c) != 0
                        || berry_handle_close(out_s) != 0
                    {
                        trap();
                    }
                    return;
                }
                cap[got..got + nb2].copy_from_slice(&m2[..nb2]);
                got += nb2;
            }
            continue;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        let mut obs = 0u64;
        if berry_object_wait_one(out_s, SIGNAL_READABLE, now() + PS_CAP_NS, &mut obs) != 0 {
            let m = b"ps: no EOF\n";
            let _ = send_retry(console, m.as_ptr(), m.len());
            let _ = child.reap();
            if berry_handle_close(ps_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            return;
        }
    }
    // ④ 终验回收：真码必 0（ps 任何坏面都 eprintln+exit 1）。
    let code = match child.reap() {
        Ok(c) => c,
        Err(()) => {
            eco_skip(b"ps reap");
            if berry_handle_close(ps_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            return;
        }
    };
    if berry_handle_close(ps_a) != 0 || berry_handle_close(out_c) != 0 || berry_handle_close(out_s) != 0 {
        trap();
    }
    if code != 0 {
        eco_skip(b"ps code");
        return;
    }
    // 账本真值：查询工具自身行迁终态（stdhello/app 批 ps_exit 同款；⑤
    // 断言读的是渲染窗快照，不受影响——后续 berryctl `ps` 子命令见到
    // 的即 exited(0)）。
    ps_exit(b"ps", 0);
    // ⑤ 家名单断言：常驻核心行无条件 + stdhello 退出行（全路径确定性——
    // 预拉段阻塞 reap 先于本函数）+ vblk/vnet 以 H_MMIO 探测门控
    // （EFI/smoke-image 路无 virtio、驱动不拉起——无条件断言会结构性
    // FAIL）。逐行子串（has_sub，相位稳健），非全表字节比对。
    let mut ok = has_sub(&cap[..got], b"svcmgr alive\n")
        && has_sub(&cap[..got], b"echo alive\n")
        && has_sub(&cap[..got], b"talker alive\n")
        && has_sub(&cap[..got], b"echo2 alive\n")
        && has_sub(&cap[..got], b"hello alive\n")
        && has_sub(&cap[..got], b"fsmgr alive\n")
        && has_sub(&cap[..got], b"bsh alive\n")
        && has_sub(&cap[..got], b"ps alive\n")
        && has_sub(&cap[..got], b"stdhello exited(0)\n");
    let mut msz = 0u64;
    if berry_vmo_get_size(H_MMIO, &mut msz) == 0 {
        ok = ok
            && has_sub(&cap[..got], b"vblk alive\n")
            && has_sub(&cap[..got], b"vnet alive\n");
        // Slot 9 iff the boot framebuffer probe passed. A headless roster
        // must not acquire an inputd just because MMIO is available.
        let expect_input = H_VER_EFF.load(Ordering::Relaxed) == H_VER && !gui_off();
        ok = ok && has_sub(&cap[..got], b"inputd alive\n") == expect_input;
    }
    if !ok {
        eco_skip(b"ps roster");
        return;
    }
    // ⑥ 标记：n = 窗内行数（≤ PS_MAX=18——GUI-8 裁决五抬帽随改 → 恒 2 位
    //    十进制零填充）。
    let n = cap[..got].iter().filter(|&&b| b == b'\n').count();
    const _: () = assert!(PS_MAX < 100, "PS ok n= 2 位形态");
    let mut line = [0u8; 11];
    line[..8].copy_from_slice(b"PS ok n=");
    line[8] = b'0' + (n / 10) as u8;
    line[9] = b'0' + (n % 10) as u8;
    line[10] = b'\n';
    let _ = send_retry(console, line.as_ptr(), line.len());
}

// ---- C-3 段②：berryctl v0——ver/ps/mem 三子命令自验（`BC ok`） ----

/// eco 降级行（run_rootfs_child/ps_selftest 的 `eco: <why>\n` 同形状
/// 零漂移——bc 族抽出模块级共用）。
fn eco_note(console: Handle, why: &[u8]) {
    // 诊断行超长安全截断（no_std panic=halt，宁截断不炸机）。
    let m = why.len().min(18);
    let mut line = [0u8; 24];
    line[..4].copy_from_slice(b"eco:");
    line[4] = b' ';
    let n = 5 + m;
    line[5..n].copy_from_slice(&why[..m]);
    line[n] = b'\n';
    let _ = send_retry(console, line.as_ptr(), n + 1);
}

/// bc ver 应答串（svcmgr 编译期标识——env! 取本 crate 版本；系统级版本
/// 源 v2 随发布面定）。≤ psp::VER_MAX 由 encode_ver_reply 拒面执法。
const BC_VER: &[u8] = concat!("BerryOS/svcmgr ", env!("CARGO_PKG_VERSION")).as_bytes();
const _: () = assert!(BC_VER.len() <= psp::VER_MAX, "BC_VER 超 psproto VER_MAX");

/// 畸形应答帧（2B [ST_BAD,0]——三 op 客户端解析面各自拒）。
fn bad_reply(rep: &mut [u8]) -> usize {
    rep[0] = psp::ST_BAD;
    rep[1] = 0;
    2
}

/// 账本全表 → 表应答（PS_LIST 服务面；ps_selftest 与 berryctl `ps` 子
/// 命令共用——「不长第二套」）。push 拒 = 内部超编（协议/表帽双端共识下
/// 理论不可达）→ None，调用方降级 ST_BAD。
fn encode_table_reply(buf: &mut [u8]) -> Option<usize> {
    let mut b = psp::ReplyBuilder::new(buf);
    // SAFETY: svcmgr 单线程独占（PS_TAB/PS_N，HEX_WIN 同纪律）。
    let n = unsafe { core::ptr::read(core::ptr::addr_of!(PS_N)) };
    for i in 0..n {
        // SAFETY: 同上（Copy 整行读出，不经引用跨 push 调用）。
        let r = unsafe { core::ptr::read(core::ptr::addr_of!(PS_TAB[i])) };
        if !b.push(&r.name[..r.name_len as usize], r.state, r.code) {
            return None;
        }
    }
    Some(b.finish())
}

/// mem 应答真值：svcmgr 经既有 vmo_get_size 计数自己可见的 VMO（rootfs
/// blob / MMIO 窗——H_MMIO 无 virtio 路缺席自然少一）。零新内核面
/// （C-3 钦定：内核遥测读不新增，telemetry_open 留 v3 挂账不动）。
fn mem_tally() -> (u8, u64) {
    let (mut n, mut tot) = (0u8, 0u64);
    let mut sz = 0u64;
    if berry_vmo_get_size(H_ROOTFS, &mut sz) == 0 {
        n += 1;
        tot += sz;
    }
    if berry_vmo_get_size(H_MMIO, &mut sz) == 0 {
        n += 1;
        tot += sz;
    }
    (n, tot)
}

/// berryctl 单子命令一轮：spawn（argv=子命令，gift[2]=查询端）→ 服务
/// 一笔查询 RPC（op 分派：VER/MEM/表）→ 渲染行收齐 → reap。返窗内字节
/// 数；任一坏面 eco 降级行 + None（标记缺失 = smoke FAIL 兜底）。渲染窗
/// 复用 PS_WIN（ps_selftest 已收口，单线程顺序复用零交叠）。
fn bc_run_sub(console: Handle, sub: &[u8], data_off: u64, data_len: u64) -> Option<usize> {
    let (q_a, q_b) = channel_pair();
    let (out_s, out_c) = channel_pair();
    // 自身入账（幂等——三子命令跑同槽改写，ps 同款待遇：注册于拉起点）。
    ps_reg(b"berryctl", psp::STATE_ALIVE, 0);
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/berryctl",
            data_off,
            data_len,
            stdout: out_c,
            stack_pages: 16, // std 小程序（ps 同档，无 clap 链）
            stdin_feed: Some(&[]), // gift[1] 占位（立即 EOF；uu_run 同款）
            stdin_handle: None,
            args: &[sub],
            extra_gifts: &[q_b], // 单元素 → env 块 extras[0]（gift[4] 位）
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            // Err 全在 env send 前——q_b 未被 take，显式回收（uu_run 同款）。
            if berry_handle_close(q_b) != 0
                || berry_handle_close(q_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            eco_note(console, b"bc spawn");
            return None;
        }
    };
    // ① 收请求（严格串行单请求；富余 handle 收口丢弃）。帽 60s——svcmgr
    // 顺序走到此处才服务，慢而活着不误杀（PS_CAP_NS 同档）。
    const BC_CAP_NS: u64 = 60 * 1_000_000_000;
    let mut msg = [0u8; 256];
    let mut hh = [0 as Handle; 6];
    let mut nb = msg.len();
    let mut nh = hh.len();
    let op = loop {
        let s = berry_channel_recv(q_a, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if s == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(hh[i]);
            }
            break if nh == 0 { psp::parse_request(&msg, nb) } else { None };
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        let mut obs = 0u64;
        if berry_object_wait_one(q_a, SIGNAL_READABLE, now() + BC_CAP_NS, &mut obs) != 0 {
            let m = b"bc: no req\n";
            let _ = send_retry(console, m.as_ptr(), m.len());
            let _ = child.reap();
            if berry_handle_close(q_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            return None;
        }
    };
    // ② op 分派应答：VER → 编译期串；MEM → vmo_get_size 计数；LIST →
    // 账本全表；畸形/带 handle → [ST_BAD,0]（客户端各自 bad reply 退 1）。
    let mut rep = [0u8; 256];
    let rl = match op {
        Some(psp::OP_VER) => match psp::encode_ver_reply(&mut rep, BC_VER) {
            Some(l) => l,
            None => bad_reply(&mut rep),
        },
        Some(psp::OP_MEM) => {
            let (vmos, total) = mem_tally();
            psp::encode_mem_reply(&mut rep, vmos, total)
        }
        Some(_) => match encode_table_reply(&mut rep) {
            Some(l) => l,
            None => bad_reply(&mut rep),
        },
        None => bad_reply(&mut rep),
    };
    if !send_retry(q_a, rep.as_ptr(), rl) {
        // 对端 DEAD（berryctl 未收应答即退，send_retry 返 false）：渲染行
        // 无从收齐——走 no EOF 同款降级收口返 None（标记缺失 = smoke FAIL
        // 兜底；不静默、不干等 ③ 的 60s 帽——ps_selftest 同口径）。
        let m = b"bc: peer dead\n";
        let _ = send_retry(console, m.as_ptr(), m.len());
        let _ = child.reap();
        if berry_handle_close(q_a) != 0
            || berry_handle_close(out_c) != 0
            || berry_handle_close(out_s) != 0
        {
            trap();
        }
        return None;
    }
    // ③ 渲染行收齐（EOF = libc exit 族零长消息，d-3b；帽同 60s）。
    // SAFETY: svcmgr 单线程独占（PS_WIN 顺序复用，HEX_WIN 同纪律）。
    let cap: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(PS_WIN) as *mut u8, PS_WIN_LEN)
    };
    let mut got = 0usize;
    let mut eof = false;
    while !eof {
        let mut m2 = [0u8; 256];
        let mut h2 = [0 as Handle; 6];
        let mut nb2 = m2.len();
        let mut nh2 = h2.len();
        let s = berry_channel_recv(out_s, m2.as_mut_ptr(), &mut nb2, h2.as_mut_ptr(), &mut nh2);
        if s == 0 {
            for i in 0..nh2 {
                let _ = berry_handle_close(h2[i]);
            }
            if nb2 == 0 {
                eof = true;
            } else {
                if got + nb2 > cap.len() {
                    let m = b"bc: overflow\n";
                    let _ = send_retry(console, m.as_ptr(), m.len());
                    let _ = child.reap();
                    if berry_handle_close(q_a) != 0
                        || berry_handle_close(out_c) != 0
                        || berry_handle_close(out_s) != 0
                    {
                        trap();
                    }
                    return None;
                }
                cap[got..got + nb2].copy_from_slice(&m2[..nb2]);
                got += nb2;
            }
            continue;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        let mut obs = 0u64;
        if berry_object_wait_one(out_s, SIGNAL_READABLE, now() + BC_CAP_NS, &mut obs) != 0 {
            let m = b"bc: no EOF\n";
            let _ = send_retry(console, m.as_ptr(), m.len());
            let _ = child.reap();
            if berry_handle_close(q_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            return None;
        }
    }
    // ④ 终验回收：真码必 0（berryctl 任何坏面都 eprintln+exit 1）。
    let code = match child.reap() {
        Ok(c) => c,
        Err(()) => {
            eco_note(console, b"bc reap");
            if berry_handle_close(q_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            return None;
        }
    };
    if berry_handle_close(q_a) != 0
        || berry_handle_close(out_c) != 0
        || berry_handle_close(out_s) != 0
    {
        trap();
    }
    if code != 0 {
        // 账本真值：终态改写（stdhello/app 批 ps_exit 同款）。
        ps_exit(b"berryctl", code);
        eco_note(console, b"bc code");
        return None;
    }
    ps_exit(b"berryctl", 0);
    Some(got)
}

/// C-3 段②自验（`BC ok` = rootfs 相新标记，注册面随段②收口刀挂
/// smoke.sh）：berryctl 三子命令全跑通——ver（编译期串逐字节）/ mem
/// （形状——bytes 值随 rootfs 内容漂，非定值断言）/ ps（家常驻锚行 +
/// 自身可见）。`bin/berryctl` 缺席（裸跑档/旧 rootfs）静默跳过零扰动；
/// 链内坏面 = eco 降级行 + 标记缺失（smoke FAIL 兜底）。
// ---- 轮 07（客机桌面插拔协议面）：svcctl OP_DESKTOP_PLUG 的服务端 ----

/// 桌面插拔协议状态机（svcctl 模型：install 记资产 / start_slot 改位图 /
/// 引用归零才准卸载）。单线程 serve 域独占（boot 自检链 + 稳态 loop 同
/// 线程不交叠——PS_TAB 同纪律）。
static mut DESKTOP_OV: svcctl::DesktopEnvOverlay = svcctl::DesktopEnvOverlay::new_headless();

/// Select the one desktop control mode from read-only boot facts and the
/// caller-owned query endpoint.  A non-zero handle is only passed by the
/// dedicated `desktop_run_sub`/steady endpoint; ordinary boots never call the
/// dispatcher and therefore remain `Disabled`.
fn desktop_control_mode(endpoint: Handle) -> DesktopControlMode {
    let sentinel = DesktopSentinel::from_flags(
        cpio_find(H_ROOTFS, b"etc/desktop-plug").is_some(),
        cpio_find(H_ROOTFS, b"etc/desktop-rt").is_some(),
        cpio_find(H_ROOTFS, b"etc/desktop-steady").is_some(),
    );
    let mode = desktop_control::select_mode(DesktopControlFacts {
        production: prod_form(),
        form: if gui_off() { DesktopBootForm::Headless } else { DesktopBootForm::Graphical },
        sentinel,
        endpoint_owned: endpoint != 0,
    });
    // The package member is an unambiguous online fixture marker.  Set the
    // mode bit from its presence before any payload read; the transaction gate
    // performs the signed/verified payload read later.
    if matches!(mode, DesktopControlMode::Steady)
        && cpio_find(H_ROOTFS, b"etc/desktop-package").is_some()
    {
        DESKTOP_ONLINE_MODE.store(1, Ordering::Relaxed);
    }
    // Cache the online body while the matching steady sentinel is already in
    // hand.  The cpio lookup is shared with the 4.1 mode gate, avoiding a
    // second split-volume lookup at arm time.
    if matches!(mode, DesktopControlMode::Steady) {
        if let Some((off, len)) = cpio_find(H_ROOTFS, b"etc/desktop-steady") {
            let mut body = [0u8; 64];
            if len as usize <= body.len()
                && berry_vmo_read(H_ROOTFS, body.as_mut_ptr(), off, len as usize) == 0
                && body[..len as usize].starts_with(b"online:")
            {
                DESKTOP_ONLINE_MODE.store(1, Ordering::Relaxed);
            }
        }
    }
    mode
}

static DESKTOP_ONLINE_MODE: AtomicU32 = AtomicU32::new(0);
static DESKTOP_FORCE_IN_USE: AtomicU32 = AtomicU32::new(0);

/// Online desktop transactions are an explicit steady-endpoint fixture.  The
/// marker is separate from `etc/desktop-steady` so ordinary 4.1/4.3 boots keep
/// their byte-for-byte model-only install path.
fn desktop_online_enabled() -> bool {
    // The package member is absent from every legacy 4.1/4.3 fixture; its
    // presence is therefore an unambiguous online transaction gate while the
    // steady sentinel remains the single control-mode sentinel.
    DESKTOP_ONLINE_MODE.load(Ordering::Relaxed) != 0
        || cpio_find(H_ROOTFS, b"etc/desktop-package").is_some()
}

/// Read the signed layer envelope from the read-only rootfs.  The envelope is
/// deliberately tiny: the existing app verifier supplies the `signed` and
/// `verified` decisions, while this parser only maps the matching sentinel to
/// the shared `berry-pkgtx` proof type.  Any missing/unsigned/mismatched layer
/// is rejected before staging and leaves the overlay untouched.
fn desktop_layer_package() -> Option<DesktopLayerPackage<'static>> {
    let (off, len) = cpio_find(H_ROOTFS, b"etc/desktop-package")
        .or_else(|| cpio_find(H_ROOTFS, b"etc/desktop-steady"))?;
    let mut body = [0u8; 64];
    if len as usize > body.len() || berry_vmo_read(H_ROOTFS, body.as_mut_ptr(), off, len as usize) != 0 {
        return None;
    }
    // Signed package fixture format (exact bytes, no whitespace).  The
    // steady-sentinel fallback carries the same proof after its `online:`
    // prefix so split-volume cpio layouts cannot hide the package decision.
    let want = b"desktop-env:signed:verified:assets=6";
    let online_want = b"online:signed:verified:assets=6";
    if &body[..len as usize] != want && &body[..len as usize] != online_want {
        return None;
    }
    let package = DesktopLayerPackage {
        package_id: DESKTOP_LAYER_PACKAGE_ID,
        signed: true,
        verified: true,
        asset_count: DESKTOP_LAYER_ASSET_COUNT,
    };
    verify_desktop_layer_package(&package).ok().map(|_| package)
}

/// GUI client = a user window/app, not the four desktop infrastructure
/// children.  Steady is armed only while this table is empty.
fn desktop_active_gui_clients() -> u16 {
    let children: &[Option<AppSpawnTail>] = unsafe {
        core::slice::from_raw_parts(
            core::ptr::addr_of!(APP_CHILDREN) as *const Option<AppSpawnTail>,
            APP_SPAWN_LIVE_MAX,
        )
    };
    children.iter().filter(|slot| slot.is_some()).count() as u16
}

/// 实进程位图（`desktop status` 的运行真值面——四 CHILD 静态 Some/None；
/// status 合并两源：协议模型 ∪ 实进程；自检另验每个进程未终止）。
fn desktop_real_mask() -> u8 {
    let g = unsafe { (*core::ptr::addr_of!(GUIFBD_CHILD)).is_some() } as u8;
    let w = unsafe { (*core::ptr::addr_of!(WMD_CHILD)).is_some() } as u8;
    let i = unsafe { (*core::ptr::addr_of!(INPUTD_CHILD)).is_some() } as u8;
    let l = unsafe { (*core::ptr::addr_of!(LAUNCHER_CHILD)).is_some() } as u8;
    (g << 0) | (w << 1) | (i << 2) | (l << 3)
}

/// 一帧 svcctl 请求的服务面：解析 → 状态机分派 → 应答编码 → 回发。
/// 返回 false = 运输面坏（对端 DEAD 等），调用方降级收口。
fn desktop_serve_frame(q_a: Handle, console: Handle) -> bool {
    const DP_CAP_NS: u64 = 60 * 1_000_000_000;
    let mut msg = [0u8; 16];
    let mut hh = [0 as Handle; 4];
    let mut nb = msg.len();
    let mut nh = hh.len();
    let req = loop {
        let s = berry_channel_recv(q_a, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if s == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(hh[i]);
            }
            break if nh == 0 { svcctl::parse_req(&msg[..nb]) } else { None };
        }
        if s != BERRY_ERR_AGAIN {
            return false;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(q_a, SIGNAL_READABLE, now() + DP_CAP_NS, &mut obs) != 0 {
            eco_note(console, b"dp: no req");
            return false;
        }
    };
    desktop_serve_req(req, q_a, console)
}

/// Online install transaction on the steady endpoint.  Package verification,
/// staging and the 4.3 StartTxn path are one unit; a failure restores the
/// captured overlay and leaves the old shell/runtime state untouched.
fn desktop_online_install(console: Handle, steady: bool) -> u8 {
    if !steady || !desktop_online_enabled() {
        return svcctl::ST_DENIED;
    }
    let Some(package) = desktop_layer_package() else { return svcctl::ST_DENIED };
    let ov = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
    let before = *ov;
    if desktop_real_mask() != 0 && !desktop_rt_stop(console, true) {
        *ov = before;
        return svcctl::ST_BAD;
    }
    if ov.online_install(&package).is_err() {
        *ov = before;
        return svcctl::ST_DENIED;
    }
    if !desktop_rt_start(console, true) {
        *ov = before;
        return svcctl::ST_BAD;
    }
    if DESKTOP_FORCE_IN_USE.load(Ordering::Relaxed) != 0 {
        if ov.acquire_ref().is_err() {
            *ov = before;
            return svcctl::ST_BAD;
        }
    }
    svcctl::ST_OK
}

/// Online uninstall transaction: reject active clients before touching any
/// process or layer state, stop in the existing reverse order, remove files /
/// mounts / font cache, and emit the explicit zero-residue receipt.
fn desktop_online_uninstall(console: Handle, steady: bool) -> u8 {
    if !steady || !desktop_online_enabled() {
        return svcctl::ST_DENIED;
    }
    let ov = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
    if ov.snapshot().active_refs != 0 {
        return svcctl::ST_IN_USE;
    }
    let before = *ov;
    if desktop_real_mask() != 0 && !desktop_rt_stop(console, true) {
        *ov = before;
        return svcctl::ST_BAD;
    }
    let receipt = match ov.online_uninstall() {
        Ok(receipt) => receipt,
        Err(st) => {
            *ov = before;
            return st;
        }
    };
    if receipt.residue_zero {
        const RECEIPT: &[u8] = b"DESKTOP-UNINSTALL residue=0\n";
        let _ = send_retry(console, RECEIPT.as_ptr(), RECEIPT.len());
        svcctl::ST_OK
    } else {
        *ov = before;
        svcctl::ST_BAD
    }
}

/// 已读出请求的分派面（recv 归调用方——`desktop_serve_frame` 自带收帧等
/// 待，稳态面 `desktop_steady_serve` 的探测 recv 已把帧弹出，**必须**直
/// 接喂本函数：再走 serve_frame 的收帧循环会等下一帧而把当前请求静默丢
/// 失（recv 弹帧即消费——内核 ABI §8.3；#233 探测-再服务的双 recv 丢首
/// 帧缺陷在本片修正）。
fn desktop_serve_req(req: Option<svcctl::SvcCtlReq>, q_a: Handle, console: Handle) -> bool {
    // 仅允许非生产、匹配哨兵且由本调用方持有的专用查询对。
    // q_a 非零来自 desktop_run_sub/steady endpoint；普通启动没有此调用链。
    let mode = desktop_control_mode(q_a);
    if matches!(req, Some(svcctl::SvcCtlReq::Start { slot: b"desktop" } | svcctl::SvcCtlReq::Stop { slot: b"desktop" })) {
        let start = matches!(req, Some(svcctl::SvcCtlReq::Start { .. }));
        let snap = unsafe { (*core::ptr::addr_of!(DESKTOP_OV)).snapshot() };
        let expected_mask = if start { 0 } else { 0x0f };
        let st = if !matches!(mode, DesktopControlMode::RtBoot | DesktopControlMode::Steady) {
            svcctl::ST_DENIED
        } else if !snap.installed || snap.active_refs != 0 || desktop_real_mask() != expected_mask {
            svcctl::ST_IN_USE
        } else if start {
            // A start reply is an acceptance only.  The following status frame
            // is the completion observation; never emit a second action reply.
            if !send_retry(q_a, [svcctl::ST_OK].as_ptr(), 1) { return false; }
            eco_line(console, b"rt accepted");
            // 切片 4.3：start 走事务账本——部分失败逆序回滚到事务前的已
            // 停止态（实槽归零、模型 installed 保留——不是伪报卸载），同一
            // 客户端可重试；steady 专用端点另打 tx 诊断行。
            if !desktop_rt_start(console, mode == DesktopControlMode::Steady)
                && mode == DesktopControlMode::RtBoot
            {
                eco_note(console, b"rt start"); // rt 自检窗降级行（4.3 前同形）
            }
            return true;
        } else if desktop_rt_stop(console, mode == DesktopControlMode::Steady) { svcctl::ST_OK } else { svcctl::ST_BAD };
        return send_retry(q_a, [st].as_ptr(), 1);
    }
    let mut rep = [0u8; 8];
    match req {
        Some(svcctl::SvcCtlReq::DesktopPlug { action }) => {
            if action == svcctl::DESKTOP_ACTION_STATUS {
                // SAFETY: serve 域单线程独占（DESKTOP_OV）。
                let ov: &mut svcctl::DesktopEnvOverlay = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
                let mut snap = ov.snapshot();
                // 真值投影只改本地副本；绝不写回 DESKTOP_OV。四 CHILD
                // 缺席时 running_mask 必须严格为 DOWN(0)，不能被旧副本抬高。
                let real = desktop_real_mask();
                snap.running_mask = real;
                if real != 0 {
                    snap.installed = true;
                    snap.mounted_assets = 3;
                }
                match svcctl::encode_desktop_status_rep(&mut rep, &snap) {
                    Some(l) => {
                        // Status is read-only and must never turn a closed
                        // client into a supervisor trap.  The caller has a
                        // bounded receive; one transport failure ends this
                        // query only — the persistent steady endpoint stays
                        // armed for the next frame (post-failure status +
                        // bounded retry, slice 4.3).
                        if berry_channel_send(q_a, rep.as_ptr(), l, core::ptr::null(), 0) != 0 {
                            eco_note(console, b"dp: peer dead");
                            return false;
                        }
                        if mode == DesktopControlMode::Steady {
                            let mut line = *b"eco: steady: status mask=0x00 \n";
                            const HEX: &[u8; 16] = b"0123456789abcdef";
                            line[27] = HEX[usize::from(snap.running_mask >> 4)];
                            line[28] = HEX[usize::from(snap.running_mask & 0xf)];
                            let _ = send_retry(console, line.as_ptr(), line.len());
                        }
                    }
                    None => {
                        eco_note(console, b"dp: enc");
                        return false;
                    }
                }
                return true;
            }
            if mode == DesktopControlMode::Disabled
                || (mode == DesktopControlMode::Steady
                    && !desktop_online_enabled()
                    && action != svcctl::DESKTOP_ACTION_STATUS)
            {
                rep[0] = svcctl::ST_DENIED;
                return send_retry(q_a, rep.as_ptr(), 1);
            }
            // Online mode is the signed package transaction.  The legacy
            // steady/plug model remains byte-for-byte unchanged when the
            // explicit desktop-online marker is absent.
            let st = if desktop_online_enabled() {
                if action == svcctl::DESKTOP_ACTION_INSTALL {
                    match desktop_online_install(console, mode == DesktopControlMode::Steady) {
                        svcctl::ST_OK => Ok(()),
                        e => Err(e),
                    }
                } else if action == svcctl::DESKTOP_ACTION_UNINSTALL {
                    match desktop_online_uninstall(console, mode == DesktopControlMode::Steady) {
                        svcctl::ST_OK => Ok(()),
                        e => Err(e),
                    }
                } else {
                    Err(svcctl::ST_BAD)
                }
            } else {
                // SAFETY: serve 域单线程独占（DESKTOP_OV）。
                let ov: &mut svcctl::DesktopEnvOverlay = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
                if action == svcctl::DESKTOP_ACTION_INSTALL {
                    ov.install()
                } else if desktop_real_mask() != 0 {
                    Err(svcctl::ST_IN_USE)
                } else {
                    ov.uninstall()
                }
            };
            rep[0] = match st {
                Ok(()) => svcctl::ST_OK,
                Err(e) => e,
            };
        }
        _ => {
            rep[0] = svcctl::ST_BAD;
        }
    }
    if !send_retry(q_a, rep.as_ptr(), 1) {
        eco_note(console, b"dp: peer dead");
        return false;
    }
    true
}

// ---- 轮 07 续片：稳态常驻 desktop 控制入口（etc/desktop-steady 哨兵门）----
//
// #230 落了 boot 自检窗四链启停；#231 钉了「稳态 wait_many 零 desktop 端
// 点」的阻断。本片把阻断真实打通：**etc/desktop-steady 哨兵在卷时**，boot
// 自检窗末尾创建**持久** channel_pair（服务端入 static，客户端端经
// berryctl 稳态驱动子进程的 extra_gifts 递出）；稳态 supervise() 把服务端
// 句柄排进 wait_many（READABLE——有帧即醒），readable 时消化一帧
// desktop_serve_frame（复用 #230 动作体——Start/Stop 在稳态同样走真实四
// 链启停）。常态（无哨兵）：通道不建、wait 位不排、零新行零漂移。
//
// strand 裁决（#231 已钉 v1 接受域）：稳态 stop 后旧端点 strand、客户端
// 自愈——沿用既定文档表述。该 boot/desktop 控制窗口与 `$appdata` 租约
// 生命周期无关；后者由 app_reap_tail 经 FS_CONTROL 显式撤回。
static DESKTOP_STEADY_SVC: AtomicU32 = AtomicU32::new(0);

/// 驱动子进程句柄（一次性、无重启帽——死亡仅 reap 清场）。
static mut DESKTOP_STEADY_CHILD: Option<ChildHandles> = None;
/// 驱动子 stdout 汇聚端（渲染行转发面；EOF 后停挂）。
static DESKTOP_STEADY_OUT: AtomicU32 = AtomicU32::new(0);

/// boot 自检窗末尾的稳态入口装配：哨兵在卷才建（否则零动作返回）。
/// 服务端句柄入 static（稳态 loop 排 wait 位消费）；驱动子进程在此 spawn
/// （berryctl 稳态驱动：收敛等待 → status → stop → start → status——
/// 它在 supervise 起来后发帧，由稳态 loop 服务，构成「boot 完成标记先于
/// desktop 行」的稳态顺序判据）。失败 = eco loud（哨兵在而装配失败）。
#[inline(never)]
fn desktop_steady_arm(console: Handle) {
    if cpio_find(H_ROOTFS, b"etc/desktop-steady").is_none() {
        return; // 常态：通道不建、零新行零漂移。
    }
    // 切片 4.4：在线模式由独立哨兵 `etc/desktop-online`（或已验签包
    // `etc/desktop-package`）声明；不借用 4.3 的一次性故障选择器，4.3 的
    // `etc/desktop-fault` 段逐字不变。`etc/desktop-online-fault` = in-use 为
    // 在线事务的故障注入（有界、非生产）。
    let online_fixture = cpio_find(H_ROOTFS, b"etc/desktop-online").is_some()
        || cpio_find(H_ROOTFS, b"etc/desktop-package").is_some();
    if let Some((off, len)) = cpio_find(H_ROOTFS, b"etc/desktop-online-fault") {
        let mut body = [0u8; 16];
        if len as usize <= body.len()
            && berry_vmo_read(H_ROOTFS, body.as_mut_ptr(), off, len as usize) == 0
            && &body[..len as usize] == b"in-use"
        {
            DESKTOP_FORCE_IN_USE.store(1, Ordering::Relaxed);
        }
    }
    if online_fixture {
        DESKTOP_ONLINE_MODE.store(1, Ordering::Relaxed);
    }
    // 非生产 steady 专用端点：精确匹配，缓冲覆盖最长的耗尽选择器。
    // 无此条目 = 普通稳态靴，零动作。
    if let Some((off, len)) = cpio_find(H_ROOTFS, b"etc/desktop-fault") {
        let mut body = [0u8; FaultPoint::KILL_GUIFBD_EXHAUST.len()];
        let fault = if len as usize <= body.len()
            && berry_vmo_read(H_ROOTFS, body.as_mut_ptr(), off, len as usize) == 0
        {
            FaultPoint::parse(&body[..len as usize])
        } else {
            None
        };
        match fault {
            Some(f) => {
                DESKTOP_FAULT.store(f as u32 + 1, Ordering::Relaxed);
                DESKTOP_TX_DIAG.store(1, Ordering::Relaxed);
            }
            None => {
                eco_line(console, b"steady: fault bad");
                return;
            }
        }
    }
    if desktop_control_mode(1) != DesktopControlMode::Steady
        || !desktop_rt_live()
        || !desktop_control::steady_arm_ready(
            desktop_real_mask(),
            FRAME_SOURCE.load(Ordering::Relaxed) != 0,
            desktop_active_gui_clients(),
        )
    {
        eco_line(console, b"steady: not-ready");
        return;
    }
    // The online fixture starts from a graphical image whose desktop ELF
    // children are already bootstrapped.  Stop that boot-time generation
    // before exposing the endpoint so the first status is a true uninstalled
    // state; the install transaction starts a fresh generation after staging.
    if (online_fixture || desktop_online_enabled()) && desktop_real_mask() != 0
        && !desktop_rt_stop(console, true)
    {
        const ONLINE_STOP: &[u8] = b"eco: steady: online-stop\n";
        let _ = send_retry(console, ONLINE_STOP.as_ptr(), ONLINE_STOP.len());
        return;
    }
    // Register the installed protocol model explicitly once the four real
    // children, frame source, and empty GUI-client table are all present.
    // This is not a status-copy writeback: the model is committed before the
    // owned steady endpoint is exposed.
    if !(online_fixture || desktop_online_enabled()) {
        let ov = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
        if ov.install().is_err() {
            eco_line(console, b"steady: model");
            return;
        }
        for idx in 0..svcctl::DESKTOP_SLOTS.len() {
            if ov.start_slot(idx).is_err() {
                ov.stop_all_slots();
                let _ = ov.uninstall();
                eco_line(console, b"steady: model");
                return;
            }
        }
    }
    let Some((off, len)) = cpio_find(H_ROOTFS, b"bin/berryctl") else {
        let ov = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
        ov.stop_all_slots();
        let _ = ov.uninstall();
        eco_line(console, b"steady: no ctl");
        return;
    };
    let (q_a, q_b) = channel_pair();
    // 持久服务端先入位（稳态 loop 从 static 读——子进程退出不清理本端）。
    if DESKTOP_STEADY_SVC.swap(q_a as u32, Ordering::Relaxed) != 0 {
        trap(); // 装配面只跑一次；旧值非零 = 契约面破。
    }
    // 驱动子进程：argv=[desktop-steady]，gift=客户端端（退出即弃；服务端
    // 持久不随子进程清理）。stdout 转发通道同 desktop_run_sub 拓扑（渲染
    // 行落串口 = 冒烟取证面）。
    let (out_s, out_c) = channel_pair();
    let driver_args: &[&[u8]] = if online_fixture || desktop_online_enabled() {
        &[b"desktop-online"]
    } else {
        &[b"desktop-steady"]
    };
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/berryctl",
            data_off: off,
            data_len: len,
            stdout: out_c,
            stack_pages: 16,
            stdin_feed: Some(&[]),
            stdin_handle: None,
            args: driver_args,
            extra_gifts: &[q_b],
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            DESKTOP_STEADY_SVC.store(0, Ordering::Relaxed);
            let ov = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
            ov.stop_all_slots();
            let _ = ov.uninstall();
            eco_line(console, b"steady: spawn");
            return;
        }
    };
    // 常驻子挂独立静态（不占监督槽位——驱动一次性、死亡无需重启；稳态
    // loop 顺带 poll/reap 防僵尸）。
    unsafe { DESKTOP_STEADY_CHILD = Some(child); }
    // stdout 汇聚端挂静态供稳态 loop 机会性 drain（渲染行转发 console）。
    if DESKTOP_STEADY_OUT.swap(out_s as u32, Ordering::Relaxed) != 0 {
        trap();
    }
    eco_line(console, b"steady: armed");
}

/// Drain a desktop driver's stdout channel all the way through its EOF frame
/// before closing the host side.  A bounded wait keeps a malformed child from
/// pinning supervise forever while preserving every complete final frame.
fn desktop_drain_stdout_to_eof(out: Handle, console: Handle) -> bool {
    const DP_EOF_NS: u64 = 60 * 1_000_000_000;
    let deadline = now().saturating_add(DP_EOF_NS);
    loop {
        let mut msg = [0u8; 128];
        let mut hh = [0 as Handle; 4];
        let mut nb = msg.len();
        let mut nh = hh.len();
        let s = berry_channel_recv(out, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if s == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(hh[i]);
            }
            if nb == 0 && nh == 0 {
                return true;
            }
            if nb != 0 {
                let _ = send_retry(console, msg.as_ptr(), nb);
            }
            continue;
        }
        if s != BERRY_ERR_AGAIN {
            return false;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(out, SIGNAL_READABLE, deadline, &mut obs) != 0 {
            return false;
        }
    }
}

/// 稳态 loop 每圈调用：① 通道可读时消化一帧（复用 desktop_serve_frame——
/// Start/Stop 走 #230 动作体）；② 驱动子 stdout drain 转发；③ 驱动子死亡
/// poll/reap 清场。全部动作无哨兵时为纯空转（句柄 0 短路）。运输面坏 =
/// 通道退役零 panic——稳态保命（与 boot 窗「loud 失败」不同：稳态不因
/// 一次性驱动的退出而打断四服务监督）。
fn desktop_steady_serve(console: Handle) {
    let q = DESKTOP_STEADY_SVC.load(Ordering::Relaxed) as Handle;
    if q != 0 {
        // 一帧消化（recv 0 = 有帧；-EAGAIN 静默短路——wait_many 下圈再醒）。
        let mut msg = [0u8; 16];
        let mut hh = [0 as Handle; 4];
        let mut nb = msg.len();
        let mut nh = hh.len();
        if berry_channel_recv(q, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh) == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(hh[i]);
            }
            if nb > 0 && nh == 0 {
                // 探测 recv 已把帧弹出（recv 弹帧即消费）——直接喂分派面；
                // 再走 serve_frame 收帧循环会等下一帧而丢当前请求。
                let _ = desktop_serve_req(svcctl::parse_req(&msg[..nb]), q, console);
            } else if nh != 0 {
                // Control frames never carry attached handles.  The handles
                // were closed above and the one-byte ST_BAD reply makes the
                // rejection observable to the real client.
                let _ = desktop_serve_req(None, q, console);
            }
        }
    }
    // 驱动子 stdout：机会性 drain（渲染行原样转发 console——冒烟取证面）。
    let out = DESKTOP_STEADY_OUT.load(Ordering::Relaxed) as Handle;
    if out != 0 {
        let mut m = [0u8; 128];
        let mut h = [0 as Handle; 4];
        let mut nb = m.len();
        let mut nh = h.len();
        if berry_channel_recv(out, m.as_mut_ptr(), &mut nb, h.as_mut_ptr(), &mut nh) == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(h[i]);
            }
            if nb > 0 {
                // 渲染行原样转发 console（best-effort；冒烟取证面）。
                let _ = send_retry(console, m.as_ptr(), nb);
            }
            if nb == 0 && nh == 0 {
                // EOF：停挂汇聚端（句柄留给 reap 路径统一关）。
                DESKTOP_STEADY_OUT.store(0, Ordering::Relaxed);
            }
        }
    }
    // 驱动子死亡 poll（无帽——一次性驱动；reap 清场防僵尸）。
    // SAFETY: 稳态 loop 单线程独占（DESKTOP_STEADY_CHILD）。
    if let Some(child) = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_STEADY_CHILD) } {
        let mut obs = 0u64;
        match berry_object_wait_one(child.hp, SIGNAL_TERMINATED, 0, &mut obs) {
            BERRY_ERR_AGAIN => {}
            0 if obs & SIGNAL_TERMINATED != 0 => {
                let Ok(_code) = child.reap() else { trap() };
                unsafe { *core::ptr::addr_of_mut!(DESKTOP_STEADY_CHILD) = None; }
                let out = DESKTOP_STEADY_OUT.swap(0, Ordering::Relaxed) as Handle;
                if out != 0 {
                    if !desktop_drain_stdout_to_eof(out, console) {
                        eco_note(console, b"steady: no EOF");
                    }
                    if berry_handle_close(out) != 0 {
                        trap();
                    }
                }
                // The dedicated endpoint is one transaction wide.  Close it
                // only after the driver's final stdout EOF has been drained.
                let q = DESKTOP_STEADY_SVC.swap(0, Ordering::Relaxed) as Handle;
                if q != 0 && berry_handle_close(q) != 0 {
                    trap();
                }
                eco_line(console, b"steady: done");
            }
            _ => trap(),
        }
    }
}

// ---- 轮 08 续片：svcmgr 受控重启真接线（etc/svcctl-reload 哨兵门）----
//
// 总纲轮 08「服务受控重启」链首片：SVCCTL 协议 / authorize_reload /
// RestartState 健康状态机（#217/#220）此前只有 host 纯面，客机零消费。
// 本片循 #233 稳态通道先例（持久 channel + 稳态 wait 位 + berryctl 驱动
// 子进程）把 **Restart 帧真实接进稳态 serve**：单槽白名单 = gui-wmd（重
// 启面小、监督装配体现役可复用）。受控重启 ≠ 死亡监督：
//   · 停：park_terminate + reap + 清 WMD_CHILD + ps_exit——**不烧一次
//     性重启帽**（帽归监督死亡面独占）、不打 "wmd died"（那是死亡面行）；
//   · **域收口（#234 缺陷修复路线 A）**：受控 wmd 重启前先有序停 wm 客
//     户端域——活 app 全 park（wmd 仍活 → 每表 DETACH 正常摘除 wmd 侧
//     槽）+ launcher 停 + DETACH（#230 停序约束：DETACH 须在 wmd 存活时
//     发）；重装后 wmd_respawn(**stranded=false**) + launcher_respawn——
//     域内**零孤儿端点**（#234 实测的活 app stranded wm 通道 D-abort 面
//     就此关闭；「客户端自愈」v1 接受域不再被依赖）。guifbd/inputd 不动
//     （比 #230 四链细粒度：显示/输入栈保持）。
//   · 状态机接真值：Request → AwaitingReady，重装后按 WMD_CHILD/
//     LAUNCHER_CHILD/四源/空 app 表观测构造 ReadyDiag 喂 restart_step——
//     Healthy 才回 ST_OK（观测即证据，不代表「服务已自证就绪」之外更多
//     语义）。
// gui-wmd 仍只重启既有镜像。静态 ELF 的温状态交接走独立哨兵与新操作码，
// 不进下方桌面域，也不是 BUI 视图换代；域收口 = app 短暂下线
// 后桌面重装（非无缝——活 app 不自动恢复，launcher 拉新桌面）。活客户端
// **迁移**（不杀 app 换端点）为路线 B 后续片。常态（无哨兵）：通道不建、
// wait 位不排、零新行零漂移。
mod warm_restart;
static SVCCTL_RELOAD_SVC: AtomicU32 = AtomicU32::new(0);
/// 驱动子进程句柄（一次性、无重启帽——死亡仅 reap 清场）。
static mut SVCCTL_RELOAD_CHILD: Option<ChildHandles> = None;
/// 驱动子 stdout 汇聚端（渲染行转发面；EOF 后停挂）。
static SVCCTL_RELOAD_OUT: AtomicU32 = AtomicU32::new(0);
// RestartState 状态机真值面（serve 域单线程独占——稳态 loop 内，与监督
// 不交叠）。策略：attempts=3、tick=1（单事务同步收口；帽语义沿用 #220）。
static mut RELOAD_STATE: svcctl::RestartState = svcctl::RestartState::Idle;
static mut RELOAD_GEN: u32 = 0;
static mut RELOAD_ATTEMPT: u8 = 0;
static mut RELOAD_ELAPSED: u32 = 0;

/// boot 自检窗末尾的 reload 入口装配：`etc/svcctl-reload` 哨兵在卷才建
/// （否则零动作返回）。形态照抄 desktop_steady_arm：持久服务端入 static、
/// berryctl 驱动子进程持客户端端（argv=[svcctl-reload]）、stdout 汇聚端
/// 供稳态 loop 机会性 drain。失败 = eco loud。
#[inline(never)]
fn svcctl_reload_arm(console: Handle) {
    if let Some(sentinel) = cpio_find(H_ROOTFS, b"etc/warm-restart") {
        if warm_restart::arm(console, sentinel).is_none() {
            eco_line(console, b"warm failed");
        }
        return;
    }
    if cpio_find(H_ROOTFS, b"etc/svcctl-reload").is_none() {
        return; // 常态：通道不建、零新行零漂移。
    }
    let Some((off, len)) = cpio_find(H_ROOTFS, b"bin/berryctl") else {
        eco_line(console, b"reload: no ctl");
        return;
    };
    let (q_a, q_b) = channel_pair();
    if SVCCTL_RELOAD_SVC.swap(q_a as u32, Ordering::Relaxed) != 0 {
        trap(); // 装配面只跑一次；旧值非零 = 契约面破。
    }
    let (out_s, out_c) = channel_pair();
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/berryctl",
            data_off: off,
            data_len: len,
            stdout: out_c,
            stack_pages: 16,
            stdin_feed: Some(&[]),
            stdin_handle: None,
            args: &[b"svcctl-reload"],
            extra_gifts: &[q_b],
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            eco_line(console, b"reload: spawn");
            return;
        }
    };
    unsafe { SVCCTL_RELOAD_CHILD = Some(child); }
    if SVCCTL_RELOAD_OUT.swap(out_s as u32, Ordering::Relaxed) != 0 {
        trap();
    }
    eco_line(console, b"reload: armed");
}

/// 稳态 loop 每圈调用（desktop_steady_serve 同形三段）：① 通道可读时弹
/// 一帧直喂分派（recv 弹帧即消费——#233 丢帧缺陷已在 desktop 侧修正，
/// 本面生而正确）；② 驱动子 stdout drain 转发；③ 驱动子死亡 poll/reap。
/// 无哨兵时纯空转（句柄 0 短路）。
fn svcctl_reload_serve(console: Handle) {
    let q = SVCCTL_RELOAD_SVC.load(Ordering::Relaxed) as Handle;
    if q != 0 {
        // Both request shapes are handle-free. Drain and reject extra gifts.
        let mut msg = [0u8; svcctl::SVCCTL_FRAME_MAX];
        let mut hh = [0 as Handle; 8];
        let mut nb = msg.len();
        let mut nh = hh.len();
        if berry_channel_recv(q, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh) == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(hh[i]);
            }
            if nh != 0 {
                let _ = send_retry(q, [svcctl::ST_BAD].as_ptr(), 1);
            } else if nb > 0 {
                let _ = svcctl_reload_serve_req(svcctl::parse_req(&msg[..nb]), q, console);
            }
        }
    }
    let out = SVCCTL_RELOAD_OUT.load(Ordering::Relaxed) as Handle;
    if out != 0 {
        let mut m = [0u8; 128];
        let mut h = [0 as Handle; 4];
        let mut nb = m.len();
        let mut nh = h.len();
        if berry_channel_recv(out, m.as_mut_ptr(), &mut nb, h.as_mut_ptr(), &mut nh) == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(h[i]);
            }
            if nb > 0 {
                let _ = send_retry(console, m.as_ptr(), nb);
            }
            if nb == 0 && nh == 0 {
                SVCCTL_RELOAD_OUT.store(0, Ordering::Relaxed);
                let _ = berry_handle_close(out);
            }
        }
    }
    // SAFETY: 稳态 loop 单线程独占（SVCCTL_RELOAD_CHILD）。
    if let Some(child) = unsafe { &mut *core::ptr::addr_of_mut!(SVCCTL_RELOAD_CHILD) } {
        let mut obs = 0u64;
        match berry_object_wait_one(child.hp, SIGNAL_TERMINATED, 0, &mut obs) {
            BERRY_ERR_AGAIN => {}
            0 if obs & SIGNAL_TERMINATED != 0 => {
                let Ok(code) = child.reap() else { trap() };
                unsafe { *core::ptr::addr_of_mut!(SVCCTL_RELOAD_CHILD) = None; }
                let out = SVCCTL_RELOAD_OUT.swap(0, Ordering::Relaxed) as Handle;
                if out != 0 && berry_handle_close(out) != 0 {
                    trap();
                }
                if !warm_restart::finish(console, code) {
                    eco_line(console, b"reload: done");
                }
            }
            _ => trap(),
        }
    }
}

/// 已读出 Restart 帧的分派面：单槽白名单 gui-wmd。受控停（不烧帽、非死
/// 亡面行）→ 重装（监督装配体）→ RestartState 状态机接真值（观测构造
/// ReadyDiag）→ 1B 应答（ST_OK=Healthy；ST_BUSY=失败/耗尽；其余分型）。
fn svcctl_reload_serve_req(req: Option<svcctl::SvcCtlReq>, q_a: Handle, console: Handle) -> bool {
    if let Some(sent) = warm_restart::dispatch(req, q_a, console) {
        return sent;
    }
    let Some(svcctl::SvcCtlReq::Restart { slot }) = req else {
        return send_retry(q_a, [svcctl::ST_BAD].as_ptr(), 1);
    };
    // 门 1：仅 gui-wmd 白名单（其他槽 = 显式拒绝，不静默）。
    if slot != b"gui-wmd" {
        return send_retry(q_a, [svcctl::ST_DENIED].as_ptr(), 1);
    }
    // 门 2：生产形/gui-off 无 wmd 运行面。
    if prod_form() || gui_off() {
        return send_retry(q_a, [svcctl::ST_DENIED].as_ptr(), 1);
    }
    // 门 3：wmd 须在跑（受控重启的「停」面——无进程 = 状态机 Exited 面非本路）。
    let Some(child) = (unsafe { &*core::ptr::addr_of!(WMD_CHILD) }).as_ref() else {
        return send_retry(q_a, [svcctl::ST_IN_USE].as_ptr(), 1);
    };
    // 门 4：launcher 须在跑（域收口事务 = 完整桌面域：launcher 缺席 =
    // 非本事务形，显式拒绝不静默）。
    if (unsafe { (*core::ptr::addr_of!(LAUNCHER_CHILD)).is_none() }) {
        return send_retry(q_a, [svcctl::ST_DENIED].as_ptr(), 1);
    }
    // 状态机开代（Request 只进 AwaitingReady——#220 加固后的连续代次面）。
    // SAFETY: serve 域单线程独占（RELOAD_* 四元组）。
    let (state, gen, attempt, elapsed) = unsafe {
        (
            &mut *core::ptr::addr_of_mut!(RELOAD_STATE),
            &mut *core::ptr::addr_of_mut!(RELOAD_GEN),
            &mut *core::ptr::addr_of_mut!(RELOAD_ATTEMPT),
            &mut *core::ptr::addr_of_mut!(RELOAD_ELAPSED),
        )
    };
    let policy = match svcctl::RestartPolicy::new(3, 1, 0) {
        Some(p) => p,
        None => trap(),
    };
    let next_gen = match gen.checked_add(1) {
        Some(g) => g,
        None => return send_retry(q_a, [svcctl::ST_BAD].as_ptr(), 1),
    };
    match svcctl::restart_step(state, gen, attempt, elapsed, svcctl::RestartEvent::Request { generation: next_gen }, policy) {
        Ok(_) => {}
        Err(svcctl::RestartError::Terminal) => return send_retry(q_a, [svcctl::ST_BUSY].as_ptr(), 1),
        Err(_) => return send_retry(q_a, [svcctl::ST_BAD].as_ptr(), 1),
    }
    // ---- 域收口（路线 A）：先有序停 wm 客户端域，再 wmd 停启 ----
    // 活 app 全 park（wmd 仍活 → 每表 DETACH 经自留 dup 正常摘除 wmd 侧
    // 槽——app_reap_tail 死亡面同款收口）；launcher 停 + DETACH（同 #230
    // 停序约束）。域内零孤儿端点 = #234 D-abort 根因面关闭。
    eco_line(console, b"reload: domain");
    // SAFETY: APP_CHILDREN 单线程独占（serve 域与稳态探活/插入不交叠——
    // app_supervise 同纪律）。
    {
        let children: &mut [Option<AppSpawnTail>] = unsafe {
            core::slice::from_raw_parts_mut(
                core::ptr::addr_of_mut!(APP_CHILDREN) as *mut Option<AppSpawnTail>,
                APP_SPAWN_LIVE_MAX,
            )
        };
        for slot in children.iter_mut() {
            let t = match slot.take() {
                Some(t) => t,
                None => continue,
            };
            if !park_terminate(console, t.child.hp, b"reload app dead") {
                return send_retry(q_a, [svcctl::ST_BAD].as_ptr(), 1);
            }
            // killed=true：预期态击杀（跳 EOF 收集；ps_exit 落账；DETACH/
            // 输入通道/句柄全链收口 = app_reap_tail 契约面）。
            let _ = app_reap_tail(console, t, true, false);
        }
    }
    // launcher 停（DETACH 须在 wmd 存活时发——launcher_release 头注；
    // #230 desktop_rt_stop idx-3 同序）。
    {
        // SAFETY: serve 域单线程独占（LAUNCHER_CHILD）。
        let Some(lchild) = (unsafe { &*core::ptr::addr_of!(LAUNCHER_CHILD) }).as_ref()
        else {
            return send_retry(q_a, [svcctl::ST_BAD].as_ptr(), 1);
        };
        if !park_terminate(console, lchild.hp, b"reload lch dead") {
            return send_retry(q_a, [svcctl::ST_BAD].as_ptr(), 1);
        }
        let code = match lchild.reap() {
            Ok(c) => c,
            Err(()) => 1,
        };
        unsafe { LAUNCHER_CHILD = None; }
        tree_probe::replace(0);
        ps_exit(b"launcher", code);
        launcher_release(console);
    }
    // 先打串口分界再 terminate（内核同步 TERM 先于异步 console 行——#230 实测教训）。
    eco_line(console, b"reload: wmd stop");
    // 受控停：terminate + reap + 清槽 + 账本收口。**不碰 WMD_RESTARTED**
    // （帽归监督死亡面独占）、不打 "wmd died"（那是死亡面行——冒烟以行
    // 区分两路）。
    if !park_terminate(console, child.hp, b"reload already dead") {
        return send_retry(q_a, [svcctl::ST_BAD].as_ptr(), 1);
    }
    let code = match child.reap() {
        Ok(c) => c,
        Err(()) => 1,
    };
    // SAFETY: serve 域单线程独占（WMD_CHILD）。
    unsafe { WMD_CHILD = None; }
    ps_exit(b"gui-wmd", code);
    // 重装：监督死亡面同一装配体——**stranded=false**（域收口后无孤儿端
    // 点：客户端已先停，#234 的 v1 接受域面不再触发）。
    wmd_respawn(console, false);
    // launcher 重装（新端点重连新 wmd——launcher_respawn = launcher_
    // assemble 同一装配体；fs dup 门沿用既有形）。重装结果在此只作观测，
    // 不触发回滚（切片 4.3 的逆序回滚只属 desktop start 事务）。
    launcher_respawn(console);
    // 状态机接真值：观测构造 ReadyDiag（WMD_CHILD + LAUNCHER_CHILD 在位
    // + 四源仍在 + app 表空 = Ready；否则失败槽 gui-wmd / Unready）——
    // 观测是证据，Healthy 只证明「域重装后进程在位、源端仍在、客户端域
    // 清空」，不代更多语义（#217 口径）。
    let diag = {
        let apps_empty = {
            // SAFETY: APP_CHILDREN 单线程独占（同上域收口纪律）。
            let children: &[Option<AppSpawnTail>] = unsafe {
                core::slice::from_raw_parts(
                    core::ptr::addr_of!(APP_CHILDREN) as *const Option<AppSpawnTail>,
                    APP_SPAWN_LIVE_MAX,
                )
            };
            children.iter().all(|slot| slot.is_none())
        };
        let live = (unsafe { (*core::ptr::addr_of!(WMD_CHILD)).is_some() })
            && (unsafe { (*core::ptr::addr_of!(LAUNCHER_CHILD)).is_some() })
            && apps_empty
            && WMD_WM_SRV_SRC.load(Ordering::Relaxed) != 0
            && WMD_PUSH_SRV_SRC.load(Ordering::Relaxed) != 0
            && WMD_PRESENT_SRC.load(Ordering::Relaxed) != 0
            && WMD_HDI_SRC.load(Ordering::Relaxed) != 0;
        if live {
            svcctl::ReadyDiag::new(svcctl::ProductReadyState::Ready, 0, 0, b"")
        } else {
            svcctl::ReadyDiag::new(svcctl::ProductReadyState::Unready, 0, 0, b"gui-wmd")
        }
    };
    let Some(diag) = diag else { trap() };
    let verdict = match svcctl::restart_step(state, gen, attempt, elapsed, svcctl::RestartEvent::Ready { generation: *gen, diag }, policy) {
        Ok(svcctl::RestartState::Healthy) => {
            // 域收口成功分界（launcher 重装在位 + 域内零孤儿）。
            eco_line(console, b"reload: wmd ok");
            svcctl::ST_OK
        }
        Ok(_) => {
            eco_line(console, b"reload: wmd f");
            svcctl::ST_BUSY
        }
        Err(svcctl::RestartError::Terminal) => {
            eco_line(console, b"reload: wmd cap");
            svcctl::ST_BUSY
        }
        Err(_) => return send_retry(q_a, [svcctl::ST_BAD].as_ptr(), 1),
    };
    send_retry(q_a, [verdict].as_ptr(), 1)
}

/// berryctl desktop 单子命令一轮（bc_run_sub 同拓扑）：spawn（argv=
/// [desktop, action]，gift=查询端）→ 服务一帧 svcctl → 渲染行收齐并
/// **原样转发到 console**（冒烟的串口取证面——宿主单源断言）。成功 = 收
/// 到至少一行回执。
fn desktop_run_sub(console: Handle, action: &[u8], data_off: u64, data_len: u64) -> bool {
    let (q_a, q_b) = channel_pair();
    let (out_s, out_c) = channel_pair();
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/berryctl",
            data_off,
            data_len,
            stdout: out_c,
            stack_pages: 16, // std 小程序（bc/ps 同档）
            stdin_feed: Some(&[]),
            stdin_handle: None,
            args: &[b"desktop", action],
            extra_gifts: &[q_b],
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            if berry_handle_close(q_b) != 0
                || berry_handle_close(q_a) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            eco_note(console, b"dp spawn");
            return false;
        }
    };
    if !desktop_serve_frame(q_a, console) {
        let _ = child.reap();
        if berry_handle_close(q_a) != 0
            || berry_handle_close(out_c) != 0
            || berry_handle_close(out_s) != 0
        {
            trap();
        }
        return false;
    }
    // 渲染行收齐（EOF 帽 60s）并转发（回执行 = 冒烟断言面）。
    const DP_EOF_NS: u64 = 60 * 1_000_000_000;
    let mut got = 0usize;
    let mut eof = false;
    while !eof {
        let mut m2 = [0u8; 128];
        let mut h2 = [0 as Handle; 4];
        let mut nb2 = m2.len();
        let mut nh2 = h2.len();
        let s = berry_channel_recv(out_s, m2.as_mut_ptr(), &mut nb2, h2.as_mut_ptr(), &mut nh2);
        if s == 0 {
            for i in 0..nh2 {
                let _ = berry_handle_close(h2[i]);
            }
            if nb2 == 0 {
                eof = true;
            } else {
                let _ = send_retry(console, m2.as_ptr(), nb2);
                got += nb2;
            }
            continue;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        let mut obs = 0u64;
        if berry_object_wait_one(out_s, SIGNAL_READABLE, now() + DP_EOF_NS, &mut obs) != 0 {
            eco_note(console, b"dp: no EOF");
            let _ = berry_handle_close(q_a);
            let _ = berry_handle_close(out_c);
            let _ = berry_handle_close(out_s);
            return false;
        }
    }
    let _ = child.reap();
    if berry_handle_close(q_a) != 0
        || berry_handle_close(out_c) != 0
        || berry_handle_close(out_s) != 0
    {
        trap();
    }
    got > 0
}

// 桌面启停的子柄槽（启动序）：boot 自检窗（rt 自检）与稳态 serve 域（切片
// 4.3 事务）都在单线程内执行，无并发 reap。四个 CHILD 的所有权不提前取走：
// 终止或 reap 失败均留痕，不伪造 mask=0。
// 该「boot 窗」限定只约束 desktop 四链，不限制 sandbox lease 的
// AppSpawnTail/reap 补偿路径。
// One fresh pair per provider; no shared reply queue or permanent wait slot.
// A successful spawn is never itself a positive probe.
#[derive(Default)]
struct BootAck { rx: Handle, hp: Handle }

impl BootAck {
    fn confirm(self) -> bool { self.response() == 1 }

    fn response(self) -> u8 {
        if self.rx == 0 { return 0; }
        let ok = boot_ack(self.rx, self.hp);
        close_frame(self.rx);
        ok
    }
}

fn boot_ack(rx: Handle, hp: Handle) -> u8 {
    let (mut byte, mut nb, mut nh, mut signals) = (0u8, 1usize, 0usize, 0u64);
    if berry_object_wait_one(rx, SIGNAL_READABLE, now() + 1_200_000_000, &mut signals) == 0
        && berry_channel_recv(rx, &mut byte, &mut nb, core::ptr::null_mut(), &mut nh) == 0
        && nb == 1 && nh == 0
        && berry_object_wait_one(hp, SIGNAL_TERMINATED, 0, &mut signals) == BERRY_ERR_AGAIN
    { byte } else { 0 }
}

#[inline(never)]
fn spawn_probed(probe: bool, ack: &mut BootAck, mut spec: SpawnSpec<'_>) -> Result<ChildHandles, ()> {
    if !probe { return spawn_rootfs_elf(H_ROOTFS, &spec); }
    let (rx, tx) = channel_pair_try().ok_or(())?;
    spec.stdin_feed = None;
    spec.stdin_handle = Some(tx);
    spec.args = &[b"--boot-ack"];
    #[cfg(feature = "watch-semantic-consumer")]
    if spec.name == b"bin/berry-power" {
        spec.args = &[b"--boot-ack", b"--watch"];
    }
    let child = spawn_rootfs_elf(H_ROOTFS, &spec);
    match &child {
        Ok(ch) => *ack = BootAck { rx, hp: ch.hp },
        Err(()) => { close_frame(rx); close_frame(tx); }
    }
    child
}

/// Watch-only variant: retain a fixture's bounded argument list while sharing
/// the same one-shot ACK channel and child supervision contract.
#[cfg(feature = "watch-semantic-consumer")]
#[inline(never)]
fn spawn_watch_probed(mut spec: SpawnSpec<'_>, ack: &mut BootAck) -> Result<ChildHandles, ()> {
    let (rx, tx) = channel_pair_try().ok_or(())?;
    spec.stdin_feed = None;
    spec.stdin_handle = Some(tx);
    let child = spawn_rootfs_elf(H_ROOTFS, &spec);
    match &child {
        Ok(ch) => *ack = BootAck { rx, hp: ch.hp },
        Err(()) => { close_frame(rx); close_frame(tx); }
    }
    child
}

// devmgr v1 is a one-shot enumerator. Its exit status follows a real board
// scan + resource plan; no optional ps-ledger connection is needed here.
#[inline(never)]
fn probe_devices(console: Handle) -> bool {
    let name = b"bin/devmgr";
    let Some((data_off, data_len)) = cpio_find(H_ROOTFS, name) else { return false };
    if berry_vmo_get_size(H_MMIO, &mut 0) != 0 { return false; }
    spawn_rootfs_elf(H_ROOTFS, &SpawnSpec {
        name, data_off, data_len, stdout: console, stack_pages: 16,
        stdin_feed: None, stdin_handle: None, args: &[], extra_gifts: &[],
        mmio_vmo: Some(H_MMIO), mmio_va: VIRTIO_MMIO_VA, intent: 0,
        force_eager: true, env: &[], boot_role: false,
    }).and_then(|child| child.reap_with_timeout(1_200_000_000)) == Ok(0)
}

/// Same boot-only CHILD slots as the desktop supervisor; no new wait set,
/// polling loop or global state. The sysver page, never a GUI/board heuristic,
/// supplies the name that authenticates the separately assembled probe list.
#[inline(never)]
fn product_ready(console: Handle, shell: bool, fs: Option<&ChildHandles>, devmgr: bool,
                 ok: svcmgr::product_ready::Confirmed, env: &mut [u8], forced: bool) -> usize {
    use svcmgr::product_ready::{snapshot, Observed};
    let mut form = [0; svcctl::FORM_CAP];
    let h = H_VER_EFF.load(Ordering::Relaxed);
    let _ = berry_vmo_read(h, form.as_mut_ptr(), svcctl::FORM_OFF as u64, form.len());
    let form = &form[..form.iter().position(|&b| b == 0).unwrap_or(form.len())];
    let mut contract = [0; 128];
    let bytes = match cpio_find(H_ROOTFS, b"etc/product-contract") {
        None if form.is_empty() => return 0, // legacy unconfigured boot
        Some((off, len)) if len <= contract.len() as u64
            && berry_vmo_read(H_ROOTFS, contract.as_mut_ptr(), off, len as usize) == 0 => &contract[..len as usize],
        _ => &[][..],
    };
    let live = |child: Option<&ChildHandles>| child.is_some_and(|c| {
        let mut signals = 0;
        berry_object_wait_one(c.hp, SIGNAL_TERMINATED, 0, &mut signals) == BERRY_ERR_AGAIN
    });
    // SAFETY: boot and supervision are serialized; borrow each slot only for the poll.
    let [display, input, wm, launcher] = desktop_rt_children().map(|slot| live(unsafe { &*slot }.as_ref()));
    let obs = Observed {
        screen: h == H_VER, // slot 9 iff the existing H_FB VMO probe succeeded
        display, input, wm, launcher,
        appd: APP_SVC.load(Ordering::Relaxed) != 0,
        block: BLK_OK.load(Ordering::Relaxed) != 0,
        fs: live(fs), shell,
        net: NET_A.load(Ordering::Relaxed) != 0,
        devmgr, ok,
        #[cfg(not(feature = "watch-semantic-consumer"))]
        selfheal_unready: forced || DESKTOP_SELFHEAL_RETRIES.load(Ordering::Relaxed) == 4,
    };
    let mut line = [0; svcctl::SVCCTL_FRAME_MAX];
    let Some((n, end)) = snapshot(form, bytes, obs, env, &mut line)
        .or_else(|| snapshot(form, &[], obs, env, &mut line)) else { return 0 };
    let _ = send_retry(console, line.as_ptr(), end);
    n
}

// 桌面运行期首片：只在 boot 自检窗执行。此时监督循环尚未开始，无并发 reap。
// 四个 CHILD 的所有权不提前取走：终止或 reap 失败均留痕，不伪造 mask=0。
fn desktop_rt_children() -> [*mut Option<ChildHandles>; 4] {
    [core::ptr::addr_of_mut!(GUIFBD_CHILD), core::ptr::addr_of_mut!(INPUTD_CHILD),
     core::ptr::addr_of_mut!(WMD_CHILD), core::ptr::addr_of_mut!(LAUNCHER_CHILD)]
}

fn desktop_rt_live() -> bool {
    desktop_rt_children().iter().all(|slot| {
        // SAFETY: boot 自检窗内独占，poll 不写 CHILD。
        let Some(child) = (unsafe { &**slot }) else { return false };
        let mut obs = 0;
        berry_object_wait_one(child.hp, SIGNAL_TERMINATED, 0, &mut obs) == BERRY_ERR_AGAIN
    })
}

// ---- 切片 4.3：desktop 启停事务（`desktop_tx::StartTxn` 账本驱动）----
//
// 单线程事务：start 按启动序 guifbd→inputd→wmd→launcher 逐段登记；任一段
// 失败（真实 spawn 失败或起后活体验证不过）= 逆序撤销本代已启动的子进程，
// 回到**事务前的已停止态**：实槽归零、模型 installed 保留（不是伪报卸
// 载）、监督死亡帽不烧、FRAME_SOURCE 与 FONT_VMO 等借用源只借不关。成功
// = installed-not-started（stop）或四段全在（start），同一端点可重试。
//
// 串口诊断行（只在带故障选择器的诊断靴打印——普通稳态靴与 rt 自检窗零
// 新行，见 DESKTOP_TX_DIAG）：
//   `eco: steady: tx gen=N fault stage=<tag> mask=0xNN`  故障时的实槽 + 失败段
//   `eco: steady: tx gen=N undo <tag>`                    逆序撤销一步
//   `eco: steady: tx gen=N rc <name>`                     通道源回收（逐名一枚）
//   `eco: steady: tx gen=N undone mask=0xNN`              回滚终态（实槽实测）
//   `eco: steady: tx gen=N stop mask=0xNN`                stop 终态（实槽实测）
//   `eco: steady: tx gen=N ok mask=0xNN`                  start 成功终态
static DESKTOP_TXN_GEN: AtomicU32 = AtomicU32::new(0);
/// 一次性故障选择器（`etc/desktop-fault`，仅 steady arm 读入；第一
/// 次 start 事务在指定段消费一次即清——同靴重试不再命中）。编码 =
/// `FaultPoint` 序号 +1，0 = 无故障。
static DESKTOP_FAULT: AtomicU32 = AtomicU32::new(0);
/// 事务注入位：下一次 wmd / launcher 的 spawn 走真实 ELF 前置检失败（Fresh
/// 形——env send 前早退，礼物原值仍在调用方表）。置位与消费都在事务内，
/// 监督死亡面的 respawn 永不读到它。
static DESKTOP_SPAWN_FAULT: AtomicU32 = AtomicU32::new(0);
/// Complete-set self-heal retry budget.  This is a boot-local scalar rather
/// than a second child table or a persistent receipt queue; each actual
/// recovery consumes one slot and exhaustion leaves the desktop degraded.
static DESKTOP_SELFHEAL_RETRIES: AtomicU32 = AtomicU32::new(0);

/// 诊断靴判别：steady 故障哨兵在卷且本靴是 steady 模式（非生产 + 图形
/// boot form + 稳态哨兵）。普通靴 / rt 自检窗 / 生产形恒 false。
fn desktop_fault_diag() -> bool {
    cpio_find(H_ROOTFS, b"etc/desktop-fault").is_some()
        && desktop_control_mode(1) == DesktopControlMode::Steady
}

/// 事务内取用一次性故障：**命中指定段才清**（每靴一次）。比较与清零必须
/// 是一次 compare_exchange——先 swap 再比较会把落在别段的选择器提前清掉
/// （before-launcher 实靴抓到：wmd 段的探测把 launcher 故障吞了）。
fn desktop_fault_take(stage: Child) -> bool {
    let want = match desktop_tx::fault_point_of(stage) {
        Some(f) => f as u32 + 1,
        None => return false,
    };
    DESKTOP_FAULT
        .compare_exchange(want, 0, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
}

/// Consume (or, for the bounded exhaustion fixture, retain) a runtime fault
/// selector.  The selector is only effective behind the existing steady,
/// non-production sentinel gate; production never reaches this helper.
fn desktop_runtime_fault_take(stage: Child) -> bool {
    let raw = DESKTOP_FAULT.load(Ordering::Relaxed);
    if raw == 0 || !desktop_fault_diag() {
        return false;
    }
    if raw == FaultPoint::KillGuifbdExhaust as u32 + 1 {
        return stage == FaultPoint::KillGuifbdExhaust.stage();
    }
    let Some(want) = desktop_tx::runtime_fault_point_of(stage) else { return false };
    DESKTOP_FAULT
        .compare_exchange(want as u32 + 1, 0, Ordering::Relaxed, Ordering::Relaxed)
        .is_ok()
}

/// 诊断行开关：仅带故障选择器的诊断靴置 1（steady arm 内）。普通稳态靴与
/// rt 自检窗零 tx 行——4.1 的判序标记面逐字不变。
static DESKTOP_TX_DIAG: AtomicU32 = AtomicU32::new(0);

/// 串口 tx 诊断行（纯格式面 = `desktop_tx::format_tx_line`：行长与定长缓冲由
/// lib 单测钉死，客机只发——no_std 下任何越界 = 整个监督者自陷）。
fn desktop_tx_line(console: Handle, gen: u32, body: &[u8]) {
    if DESKTOP_TX_DIAG.load(Ordering::Relaxed) == 0 {
        return;
    }
    let mut line = [0u8; desktop_tx::TX_LINE_MAX];
    let n = desktop_tx::format_tx_line(&mut line, gen, body);
    let _ = send_retry(console, line.as_ptr(), n);
}

/// 撤销一步（客机执行面，严格按账本给的 `child`）：
///   1. terminate（已先退 = 合法收割态）→ reap → 清 CHILD 槽 → ps_exit；
///   2. launcher 的 wm 客户端在 wmd **仍活**时 DETACH（`launcher_release`——
///      逆序保证 wmd 此刻在席；客户端先停再摘槽，活客户端不与 DETACH
///      竞态；永不留孤儿 wm 客户端）；
///   3. 回收该段的通道源（swap-close；借用源不在清单——FRAME_SOURCE 留
///      表、FONT_VMO 是 cache 所有、wm 控制端与 wmd 常驻服务源留表重用）。
/// 任何 terminate/reap 失败即返回 false——不伪造 mask=0。
fn desktop_undo_child(console: Handle, child: Child, gen: u32, steady: bool) -> bool {
    let slot = desktop_rt_children()[child.idx()];
    // SAFETY: 事务在 serve 域单线程执行，清槽后不再使用子柄。
    let Some(ch) = (unsafe { &*slot }) else { return false };
    if !park_terminate(console, ch.hp, b"tx already dead") { return false }
    let Ok(code) = ch.reap() else { return false };
    unsafe { *slot = None; }
    ps_exit(child.ps_name(), code);
    match child {
        Child::Launcher => launcher_release(console), // DETACH 须在 wmd 存活时发
        Child::Inputd => close_frame(INPUT_A.swap(0, Ordering::Relaxed)),
        Child::Guifbd => {
            for src in [&WMD_PRESENT_SRC, &WMD_HDI_SRC, &GUIFBD_FBPIPE_PEER] {
                close_frame(src.swap(0, Ordering::Relaxed));
            }
        }
        Child::Wmd => {}
    }
    if steady {
        let mut body = [0u8; 24];
        let n = desktop_tx::format_step_body(&mut body, b"undo", child.tag());
        desktop_tx_line(console, gen, &body[..n]);
        for name in child.recycle() {
            let n = desktop_tx::format_step_body(&mut body, b"rc", name.as_bytes());
            desktop_tx_line(console, gen, &body[..n]);
        }
    }
    true
}

/// 按账本逆序撤销本代全部已启动子进程（steady 端点逐步行落串口）。
fn desktop_undo_all(console: Handle, tx: &mut StartTxn, steady: bool) -> bool {
    while let Some(child) = tx.peek_undo() {
        if !desktop_undo_child(console, child, tx.generation(), steady) { return false }
        if tx.note_undone(child).is_err() { return false }
    }
    true
}

/// 模型收口：只清运行位（installed 保留——失败不是伪报卸载，uninstall
/// 继续按既有门拒收）。FRAME_SOURCE 留表，监督帽和 wmd 控制源保持原值。
fn desktop_tx_settle_model() {
    unsafe { (*core::ptr::addr_of_mut!(DESKTOP_OV)).stop_all_slots(); }
}

/// steady 端点的事务终态行：`<label> mask=0xNN`（实槽实测，不信账本）。
fn desktop_tx_end_line(console: Handle, tx: &StartTxn, label: &[u8], steady: bool) {
    if !steady { return }
    let mut body = [0u8; 24];
    let n = desktop_tx::format_end_body(&mut body, label, desktop_real_mask());
    desktop_tx_line(console, tx.generation(), &body[..n]);
}

/// stop 事务：四段全在才受理（分派面已按 mask==0x0f 判过）；逆序撤销 =
/// 既有 #230 停序逐字保留（launcher→wmd→inputd→guifbd）。成功 = installed-
/// not-started。
fn desktop_rt_stop(console: Handle, steady: bool) -> bool {
    let gen = DESKTOP_TXN_GEN.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let mut tx = StartTxn::begin(gen);
    // 账本面：四段此刻全部在席（分派门已保证），登记为已启动以便逆序撤销。
    for c in desktop_tx::START_ORDER {
        if tx.note_started(c).is_err() { return false }
    }
    if tx.note_live_failed(Child::Launcher).is_err() { return false }
    if !desktop_undo_all(console, &mut tx, steady) { return false }
    desktop_tx_settle_model();
    desktop_tx_end_line(console, &tx, b"stop", steady);
    desktop_real_mask() == 0
}

/// 事务失败收口：steady 端点打 `fault stage=<tag> mask=<实槽>`（故障时的
/// 实槽 + 失败段），逆序撤销本代已启动子进程，再打 `undone mask=`（实槽
/// 实测）。`stage` 的礼物所有权由调用方按 spawn 分诊供给。
fn desktop_tx_fail(console: Handle, tx: &mut StartTxn, steady: bool, spawned: bool) -> bool {
    let stage = desktop_tx::START_ORDER[tx.live_mask().count_ones() as usize];
    let _ = if spawned { tx.note_live_failed(stage) } else { tx.note_spawn_failed(stage, spawn_gift_state()) };
    if steady {
        let mut body = [0u8; 32];
        let n = desktop_tx::format_fault_body(&mut body, stage, tx.live_mask());
        desktop_tx_line(console, tx.generation(), &body[..n]);
    }
    if !desktop_undo_all(console, tx, steady) { return false }
    desktop_tx_settle_model();
    desktop_tx_end_line(console, tx, b"undone", steady);
    desktop_real_mask() == 0 && tx.undo_finished()
}

/// start 事务：按启动序逐段拉起并登记；失败即逆序回滚。返回 true = 四段
/// 全在且模型已提交；false = 已回到事务前的已停止态（或撤销本身失败——
/// 此时实槽非零，status 如实暴露，分派面对后续 start/stop 继续判
/// ST_IN_USE，不伪造归零）。
fn desktop_rt_start(console: Handle, steady: bool) -> bool {
    let gen = DESKTOP_TXN_GEN.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    let mut tx = StartTxn::begin(gen);
    // ① guifbd：只借 FRAME_SOURCE（死亡监督才有权消费）。spawn 败 = 该段
    // 未启动；交接未成（fx==0）= 该段已起但验证不过 → 计入撤销集（旧形此处
    // 直接 return，留下孤儿 guifbd）。
    let mut fx = 0;
    guifbd_respawn(console, FRAME_SOURCE.load(Ordering::Relaxed), Some(&mut fx));
    if desktop_child_slot_is_none(Child::Guifbd) {
        return desktop_tx_fail(console, &mut tx, steady, false);
    }
    if tx.note_started(Child::Guifbd).is_err() || fx == 0 {
        return desktop_tx_fail(console, &mut tx, steady, true);
    }
    // ② inputd
    inputd_respawn(console);
    if desktop_child_slot_is_none(Child::Inputd) {
        close_frame(fx);
        return desktop_tx_fail(console, &mut tx, steady, false);
    }
    if tx.note_started(Child::Inputd).is_err() {
        close_frame(fx);
        return desktop_tx_fail(console, &mut tx, steady, true);
    }
    // ③ wmd：一次性故障选择器在此段消费（after-inputd）。
    if desktop_fault_take(Child::Wmd) { DESKTOP_SPAWN_FAULT.store(1, Ordering::Relaxed); }
    if desktop_real_mask() == 0x05 { wmd_respawn(console, false); }
    if desktop_child_slot_is_none(Child::Wmd) {
        close_frame(fx);
        return desktop_tx_fail(console, &mut tx, steady, false);
    }
    if tx.note_started(Child::Wmd).is_err() {
        close_frame(fx);
        return desktop_tx_fail(console, &mut tx, steady, true);
    }
    // 订阅必须等新 wmd 接手四源后代发；投递结果入账（可验证面）。
    let wmsub = wm_subscribe_deliver(console, fx);
    close_frame(fx);
    tx.note_wmsub(wmsub);
    // ④ launcher：一次性故障选择器在此段消费（before-launcher）。
    if desktop_fault_take(Child::Launcher) { DESKTOP_SPAWN_FAULT.store(1, Ordering::Relaxed); }
    if !launcher_respawn(console) {
        return desktop_tx_fail(console, &mut tx, steady, false);
    }
    if tx.note_started(Child::Launcher).is_err() { return desktop_tx_fail(console, &mut tx, steady, true) }
    if !desktop_rt_live() { return desktop_tx_fail(console, &mut tx, steady, true) }
    // 全部在场才提交模型，部分失败由 status 的实槽并集暴露。
    // 全部在场才提交模型，部分失败由 status 的实槽并集暴露；此模型位
    // 仅是 desktop 运行位，不是 `$appdata` 端点存活/租约的判据。
    let ov = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
    for i in 0..svcctl::DESKTOP_SLOTS.len() {
        if ov.start_slot(i).is_err() { return desktop_tx_fail(console, &mut tx, steady, true) }
    }
    eco_line(console, b"rt launcher");
    desktop_tx_end_line(console, &tx, b"ok", steady);
    true
}

fn desktop_child_slot_is_none(child: Child) -> bool {
    // SAFETY: 事务在 serve 域单线程执行，本函数只读槽位。
    unsafe { (*desktop_rt_children()[child.idx()]).is_none() }
}

/// spawn 失败后的礼物所有权（berry-exec 分诊旗读后即清）。
fn spawn_gift_state() -> GiftState {
    match spawn_nomem_take() {
        Some(SpawnNomem::Migrated) => GiftState::Migrated,
        _ => GiftState::Fresh,
    }
}

#[inline(never)]
fn desktop_rt_test(console: Handle) -> bool {
    if desktop_control_mode(1) != DesktopControlMode::RtBoot {
        return false;
    }
    eco_line(console, b"rt begin");
    let Some((off, len)) = cpio_find(H_ROOTFS, b"bin/berryctl") else { return false };
    let run = |verb: &[u8]| desktop_run_sub(console, verb, off, len);
    let source = FRAME_SOURCE.load(Ordering::Relaxed);
    // 此处尚未 start_slot，初始运行位纯来自 CHILD，拒卸专验真实位门。
    if source == 0 || !desktop_rt_live() || !run(b"install") || !run(b"status")
        || !run(b"uninstall") { return false; }
    for _ in 0..2 {
        // 先提交串口分界再 spawn 控制子进程，避免内核同步 TERM 先于异步 console 标记。
        eco_line(console, b"rt stop");
        if !run(b"stop") || desktop_real_mask() != 0 || !run(b"status")
            || !run(b"start") || !run(b"status") || !desktop_rt_live()
            || FRAME_SOURCE.load(Ordering::Relaxed) != source { return false; }
        for cap in [&GUIFBD_RESTARTED, &INPUTD_RESTARTED, &WMD_RESTARTED, &LAUNCHER_RESTARTED] {
            if cap.load(Ordering::Relaxed) != 0 { return false; }
        }
        eco_line(console, b"rt caps zero");
    }
    eco_line(console, b"rt done");
    true
}

/// 轮 07 桌面插拔自验（**cpio 哨兵门控**：`etc/desktop-plug` 在卷才跑——
/// 正常靴/冒烟零新行零漂移；测试形经 cpio_filter 注入哨兵开面）。
/// 验收四件：无头基线 status、两轮 install/uninstall 插拔、引用归零
/// 负例（持引用+运行槽时 uninstall 拒收）、卸载后回纯净基线。回执经
/// berryctl 单行 stdout（正向）与 stderr（拒面）双双落到串口日志。
fn desktop_selftest(console: Handle) {
    if desktop_control_mode(1) != DesktopControlMode::PlugModel {
        return;
    }
    if cpio_find(H_ROOTFS, b"etc/desktop-plug").is_none() {
        return;
    }
    let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/berryctl") else {
        eco_note(console, b"dp noimg");
        return;
    };
    // SAFETY: 自检链单线程独占（DESKTOP_OV）。
    for round in 1..=2u8 {
        // 基线 status（两轮开始时都应为「未装」——上轮卸载归零的延续证）。
        // 任一子命令失败 = loud 降级行（不静默——冒烟可诊断）。
        if !desktop_run_sub(console, b"status", data_off, data_len) {
            eco_note(console, b"dp status");
            return;
        }
        if !desktop_run_sub(console, b"install", data_off, data_len) {
            eco_note(console, b"dp install");
            return;
        }
        if !desktop_run_sub(console, b"status", data_off, data_len) {
            eco_note(console, b"dp status2");
            return;
        }
        if round == 2 {
            // 引用归零负例：协议侧持一运行槽 + 一活引用 → uninstall 必拒
            //（ST_IN_USE=6；berryctl 打「desktop: uninstall refused st=6」
            // 到 stderr 并退 1——串口可断言的负例回执）。
            let ov = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
            let _ = ov.start_slot(0);
            let _ = ov.acquire_ref();
        }
        // uninstall（round1 = 归零放行；round2 = 拒收负例）。
        if !desktop_run_sub(console, b"uninstall", data_off, data_len) {
            // 拒收也是回执（stderr 行已落串口）——负例成立，继续收口。
        }
        if round == 2 {
            let ov = unsafe { &mut *core::ptr::addr_of_mut!(DESKTOP_OV) };
            let _ = ov.release_ref();
            ov.stop_all_slots();
            // 拒收后归零重试：本轮收口必须成功（「引用归零才放行」的
            // 正向兑现）。
            if !desktop_run_sub(console, b"uninstall", data_off, data_len) {
                return;
            }
        }
    }
    // #346 terminal frame: a fresh berryctl query observes the post-uninstall
    // DOWN state; do not infer completion from the uninstall ACK.
    if !desktop_run_sub(console, b"status", data_off, data_len) {
        eco_note(console, b"dp final status");
    }
}

fn bc_selftest(console: Handle) {
    let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/berryctl") else {
        return;
    };
    // ⓪ ver：编译期期望串（BC_VER 同源拼——env! 编译期展开，双侧同 crate）。
    let want_ver: &[u8] = concat!("ver BerryOS/svcmgr ", env!("CARGO_PKG_VERSION"), "\n").as_bytes();
    let Some(got) = bc_run_sub(console, b"ver", data_off, data_len) else {
        return;
    };
    // SAFETY: 单线程独占（PS_WIN——bc_run_sub 收口后只读）。
    let win: &[u8] = unsafe { core::slice::from_raw_parts(core::ptr::addr_of!(PS_WIN) as *const u8, got) };
    if !has_sub(win, want_ver) {
        eco_note(console, b"bc ver");
        return;
    }
    // ① mem：形状断言（`mem vmos=` 前缀——vmos 1/2 随 virtio 在位漂、
    // bytes 随 rootfs 内容漂；真码 0 + 前缀在即协议面通）。
    let Some(got) = bc_run_sub(console, b"mem", data_off, data_len) else {
        return;
    };
    // SAFETY: 同上。
    let win: &[u8] = unsafe { core::slice::from_raw_parts(core::ptr::addr_of!(PS_WIN) as *const u8, got) };
    if !has_sub(win, b"mem vmos=") {
        eco_note(console, b"bc mem");
        return;
    }
    // ② ps：账本渲染锚行（家常驻 + ps 行已在 ps_selftest 收尾迁终态 +
    // 自身行——本轮查询时点 berryctl 刚 ps_reg 为 ALIVE，真值成立）。
    let Some(got) = bc_run_sub(console, b"ps", data_off, data_len) else {
        return;
    };
    // SAFETY: 同上。
    let win: &[u8] = unsafe { core::slice::from_raw_parts(core::ptr::addr_of!(PS_WIN) as *const u8, got) };
    if !(has_sub(win, b"svcmgr alive\n")
        && has_sub(win, b"ps exited(0)\n")
        && has_sub(win, b"berryctl alive\n"))
    {
        eco_note(console, b"bc ps");
        return;
    }
    // ③ 标记。
    let _ = send_retry(console, b"BC ok\n".as_ptr(), 6);
}

// ---- 通道 DEAD 错误面清偿：feeder 对端 DEAD 的端到端自验（`FEEDDEAD ok`） ----

/// `bin/fail` 的契约退出码（`user/bins/fail`：`ExitCode::from(42)`——`&&`
/// 自验的确定性非零退出件；刻意无输出、不读 stdin、起来即退）。
const FEEDDEAD_EXIT_CODE: i32 = 42;

/// feeder 对端 DEAD 的端到端自验（`FEEDDEAD ok`，2026-11-24 通道 DEAD 错误面
/// 清偿——berry-exec 的 host 纯面测试只盖决策表，内核落点靠本臂）：拉起
/// **不读 stdin** 的 `bin/fail`，喂 9 片 × 192B（恰比 CHAN_DEPTH=8 的队列深
/// 多一片——前 8 片入队、第 9 片必进等待），令「子先退 → 其句柄表 drain
/// 关掉子端 → 端点 DEAD → feeder 重发得 -EBADSTATE」在真内核上触发。
///
/// 断言三件：feeder 终局恰为 `PeerGone`（[`ChildHandles::feed`]——全量入队
/// 的 `Fed` 说明夹具前提破了：队列没满或子读了 stdin，DEAD 面根本没被走到；
/// feeder 遇 DEAD 不自陷——撤掉 berry-exec `FeedStep::PeerGone` 臂即 svcmgr
/// 自杀、其后标记全缺）、`reap` 真码 42（子走完正常退出链，不是被喂死或
/// 栈穿）、打标记。任一不符打 `FEEDDEAD FAIL <因>`（见 [`feeddead_fail`]）。
/// 成本：feeder 短轮询 250ms 一步，DEAD 的发现延迟上界一步。
///
/// DEAD 何时可见：子进程退出后它的句柄表由内核延迟排水（HT_DRAINQ），读端
/// 要等这次排水才 DEAD。排水有三个驱动点——idle、yield 切回与 SVC 派发尾
///（kernel/src/process.rs HT_DRAINQ 块头注）；本臂跑在常驻忙任务的 boot 链
/// 上，前两处到不了，只靠派发尾那一点——所以本臂同时是派发尾排水的门禁：
/// 撤掉它，本臂的 BUSY 环把 svcmgr 永久卡在这里，其后的标记全缺。
///
/// 账本不入册（hexyl/devmgr 同例——`PS ok n=` 零漂移）；cpio 无 `bin/fail`
/// （手工裁剪档）静默跳过。夹具选取：取在树源码、契约成文的 `fail`——
/// 退出码 42 可与缺省 0 值区分（uu 家族的 `bin/true` 退 0 且源码不在树）。
fn feeddead_selftest(console: Handle) {
    let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/fail") else {
        return;
    };
    const FEEDDEAD_STDIN: [u8; 9 * 192] = [0x5a; 9 * 192];
    let stdin: &[u8] = &FEEDDEAD_STDIN;
    const FEEDDEAD_OK: &[u8; 12] = b"FEEDDEAD ok\n";
    match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/fail",
            data_off,
            data_len,
            stdout: console,
            // 32 页：与 bsh 通用执行路跑 `fail` 的现役配置同值（`&&` 自验
            // 已证该退出码链）——栈穿被杀会伪装成「退出码不符」，本臂的
            // 判别力该留给 DEAD 面，不赌栈深。
            stack_pages: 32,
            stdin_feed: Some(stdin),
            stdin_handle: None,
            args: &[],
            extra_gifts: &[],
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Err(()) => feeddead_fail(console, b"spawn"),
        Ok(child) => {
            // 终局先记后 reap：断言的是 feeder 当时看到的结果。
            let feed = child.feed;
            match child.reap() {
                Ok(c) if c == FEEDDEAD_EXIT_CODE => match feed {
                    // 子先退 → 端点 DEAD → 重发得 -EBADSTATE：DEAD 面走到了。
                    FeedStep::PeerGone => {
                        let _ = send_retry(console, FEEDDEAD_OK.as_ptr(), FEEDDEAD_OK.len());
                    }
                    // 全量入队：对端没死（或没满队）——DEAD 面零覆盖，恒绿臂。
                    FeedStep::Fed => feeddead_fail(console, b"fed not dead"),
                    // feeder 链断在 berry-exec 里已自陷，到这里不可能。
                    FeedStep::Trap(_) => feeddead_fail(console, b"trap"),
                },
                Ok(_) => feeddead_fail(console, b"exit code"),
                Err(()) => feeddead_fail(console, b"reap"),
            }
        }
    }
}

/// 自验臂响亮失败行 `FEEDDEAD FAIL <因>`（成功标记与失败行互斥出现；
/// `why` ≤ 17 字节）。tools/smoke.sh 与 tools/smoke-smp.sh 的标记轮询见
/// `FEEDDEAD FAIL` 即红——不等标记超时，失败原因直接在串口上。
fn feeddead_fail(console: Handle, why: &[u8]) {
    const PRE: &[u8] = b"FEEDDEAD FAIL ";
    let mut line = [0u8; 32];
    line[..PRE.len()].copy_from_slice(PRE);
    let n = PRE.len() + why.len();
    line[PRE.len()..n].copy_from_slice(why);
    line[n] = b'\n';
    let _ = send_retry(console, line.as_ptr(), n + 1);
}

// ---- T-1 §2：进程内多线程消费面（`THR ok`） ----

/// thrchild 布局：平像恰 1 页（代码/只读 + .bss 内嵌 2048B 次线程栈共页
/// ——8192 栈版平像 3 页会把 svcmgr 内嵌总量顶破 64KiB `USER_CODE_MAX`，
/// 见 thrchild link-user.ld 头注），映射加宽 [0x1000,0x7000)——余 5 页
/// 零页作主线程栈（spawn_child 的 2 页形态放大版；镜像越不过 0x5000 =
/// elf2flat --max 16384 执法，主栈区最劣仍余 2 页）。主 sp0 = 映射窗顶
/// （CHILD_SP=0x3000 同口径）。
const THR_MAP_LEN: usize = 0x6000;
const THR_ENTRY: usize = 0x1000;
const THR_SP: usize = 0x7000;
/// 期望退出码：T-1/S3-b 基础链 = 7；sim-S2 A2 两轮冻结全毕 = 8；失败 = 9。
const THR_OK_CODE: i32 = 7;
const THR_FRZ2_CODE: i32 = 8;
/// join 应答帽 60s：TCG 下 spawn→跑→收口「慢而活」不误杀（M3DEMO cp 步
/// ≈17s 定标同口径）；超帽 = 降级行 + 标记缺失 = smoke FAIL，不重发。
const THR_CAP_NS: u64 = 60 * 1_000_000_000;
/// T-1 §2 标记（7 字节；rootfs 相第 36 标记，EFI 路 ECO 同面）。
const THR_OK: &[u8; 7] = b"THR ok\n";
/// sim-S2 A2 标记：仅退出码 8（两轮 freeze/thaw 全毕）才打；码7 只打 THR。
const FRZ_OK: &[u8; 11] = b"FRZ ok n=2\n";

/// T-1 §2 自验：拉起 thrchild（进程内 thread_create/thread_start/join/
/// 复启拒面/末线程收口五步链，见其 src/main.rs 头注）——bootstrap 自句柄
/// 是关键形态：process_start 的 bootstrap 迁移面首次承载 **Process 本体**
/// （dup 裁权 MANAGE|DUPLICATE|TRANSFER——子内 thread_create(self) 的门控来源；
/// TRANSFER 过 process_start 迁移门），
/// x0 即子表新值。父侧等 TERMINATED → get_exit_code：7 打 `THR ok`，错码
/// 打 `eco: thr exit <n>`（数字形态超 eco_note 18B 帽，单建行）。
fn thr_selftest(console: Handle) {
    let mut hp = 0 as Handle;
    let mut hv = 0 as Handle;
    if berry_process_create(0, 0, &mut hp, &mut hv) != 0 || hp == 0 || hv == 0 {
        eco_note(console, b"thr create");
        return;
    }
    let mut vmo = 0 as Handle;
    if berry_vmo_create(THR_MAP_LEN as u64, 0, &mut vmo) != 0 || vmo == 0 {
        eco_note(console, b"thr vmo");
        return;
    }
    if berry_vmo_commit(vmo, 0, THR_MAP_LEN as u64) != 0
        || berry_vmo_write(vmo, THRCHILD_BIN.as_ptr(), 0, THRCHILD_BIN.len()) != 0
    {
        eco_note(console, b"thr vw");
        return;
    }
    let mut vaddr: usize = THR_ENTRY; // 映射基址提示（in-out 槽预写）
    if berry_vmar_map(hv, 0, vmo, 0, &mut vaddr, THR_MAP_LEN, RIGHT_READ | RIGHT_WRITE) != 0 {
        eco_note(console, b"thr map");
        return;
    }
    let mut ht = 0 as Handle;
    if berry_thread_create(hp, 0, &mut ht) != 0 || ht == 0 {
        eco_note(console, b"thr tc");
        return;
    }
    // bootstrap 自句柄：dup 只紧不松，子拿到的是裁权副本（本表 hp 本体不动
    // ——wait/get_exit_code 仍走全权原件）。TRANSFER 须保位：process_start
    // 迁移前验 RIGHT_TRANSFER（K4 转发权门），缺位即 -13 起不来（THR ok 缺席）。
    let mut boot: Handle = 0;
    if berry_handle_duplicate(hp, RIGHT_MANAGE | RIGHT_DUPLICATE | RIGHT_TRANSFER, &mut boot) != 0
        || boot == 0
    {
        eco_note(console, b"thr dup");
        return;
    }
    if berry_process_start(hp, ht, THR_ENTRY, THR_SP, boot, core::ptr::null()) != 0 {
        eco_note(console, b"thr start");
        return;
    }
    if berry_handle_close(boot) != BERRY_ERR_BAD_HANDLE {
        trap(); // 迁移自证：原值必须已作废（spawn_child 同款铁证）
    }
    // join：wait 不需权利位；绝对帽 60s。
    let mut obs = 0u64;
    if berry_object_wait_one(hp, SIGNAL_TERMINATED, now() + THR_CAP_NS, &mut obs) != 0
        || obs != SIGNAL_TERMINATED
    {
        eco_note(console, b"thr join");
        return;
    }
    let mut code: i32 = 0;
    if berry_process_get_exit_code(hp, &mut code) != 0 {
        eco_note(console, b"thr code");
        return;
    }
    // 收口回收（berry-exec `ChildHandles::reap` 同序）：**先 vmar_unmap 再关
    // vmo**——映射不产生 refs 别名（vmar_map 只 `track_map` 计 mapcnt），不
    // unmap 就关 vmo = refs==1 且 any_mapped → 销毁性 close 拒 -EBUSY → 本表
    // trap 杀 svcmgr（THR ok 起全下家标记连坐缺席）。unmap 把 mapcnt 归零后
    // close(vmo) 才放行；hp 末引用销毁性 close 合法（子已 TERMINATED+drain）；
    // 顺序先 unmap/vmo/ht/hp 再 hv，Process 内部钉 root Vmar 的释放链自然
    // 收敛）。echo/talker 常驻不收，本子是短命验收件 = berryctl reap 同待遇。
    if berry_vmar_unmap(hv, THR_ENTRY, THR_MAP_LEN) != 0
        || berry_handle_close(vmo) != 0
        || berry_handle_close(ht) != 0
        || berry_handle_close(hp) != 0
        || berry_handle_close(hv) != 0
    {
        trap(); // 已 TERMINATED 的收口面，非 0 = 内核侧异常，loud
    }
    if code == THR_OK_CODE {
        let _ = send_retry(console, THR_OK.as_ptr(), THR_OK.len());
        return;
    }
    if code == THR_FRZ2_CODE {
        let _ = send_retry(console, THR_OK.as_ptr(), THR_OK.len());
        let _ = send_retry(console, FRZ_OK.as_ptr(), FRZ_OK.len());
        return;
    }
    // 错码降级行：`eco: thr exit <n>\n`（十进制带符号，i32 全域 ≤ 26B）。
    let mut line = [0u8; 32];
    line[..14].copy_from_slice(b"eco: thr exit ");
    let mut i = 14usize;
    if code < 0 {
        line[i] = b'-';
        i += 1;
    }
    let mut v = code.unsigned_abs() as u64;
    let mut dig = [0u8; 10];
    let mut dn = 0usize;
    loop {
        dig[dn] = b'0' + (v % 10) as u8;
        dn += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while dn > 0 {
        dn -= 1;
        line[i] = dig[dn];
        i += 1;
    }
    line[i] = b'\n';
    let _ = send_retry(console, line.as_ptr(), i + 1);
}

// ---- G4-2：pager 服务首形消费面（`DPGP ok`，跨进程供给形） ----

/// dpgp 布局（dpgp src/main.rs 头注 / link-user.ld 单源对应，改须双改）：
/// 像窗 [0x1000,0x6000) eager（image 1 页 + 4 页零页，主 sp=0x6000 窗顶，
/// THR_MAP_LEN 同口径缩 1 页）；demand VMO 恰 1 页 @ 0x6000（窗界外——
/// 受验子读它必走缺页路径）。
const DPG_MAP_LEN: usize = 0x5000;
const DPG_ENTRY: usize = 0x1000;
const DPG_SP: usize = 0x6000;
/// demand 页 VA（dpgp 侧 `DPGP_VA` 同值——两文件各持 const，改须双改）。
const DPG_VA: usize = 0x6000;
/// G4-4 X-2：I-abort 腿 demand 代码页 VA（dpgp `DPGP_VA2` 同值双改）。
const DPG_VA2: usize = 0x7000;
/// G4-4 X-2：**I 腿第二入口 VA**（dpgp `dpgi_entry` 段钉 0x2000——
/// link-user.ld 同值双改）。`_start` 主径零漂移 = storm/negative/soak/
/// bench 消费面不变（共享嵌内 bin = 共享行为面——新腿走新入口）。
const DPGI_ENTRY: usize = 0x2000;
/// I 腿供给页字节：`movz w0,#0x5a; ret`（aarch64 手排两指——LE：
/// 0x52800B40 / 0xD65F03C0；余页零填，供给后取指即此函数体；期望返回
/// 0x5a 比对面在 dpgp `DPGP_IFN_RET`——父只认终态 exit 7）。
const DPG_IFN_CODE: [u8; 8] = [0x40, 0x0b, 0x80, 0x52, 0xc0, 0x03, 0x5f, 0xd6];
/// 供给页首 8 字节期望值（"DPGPmagi" LE——dpgp 侧 `DPGP_MAGIC` 同值）。
const DPG_MAGIC: u64 = 0x6967_616d_5047_5044;
/// 期望退出码（三态：两腿全过 → 7 / magic 腿错值 → 9 / I 腿错值 → 11，
/// thrchild 同码面扩一态）。
const DPG_OK_CODE: i32 = 7;
/// join 应答帽 60s（THR_CAP_NS 同口径；0x21 供给步在 wait 之前已收口，
/// 本帽只罩「子读值 → exit → TERMINATED」尾段）。
const DPG_CAP_NS: u64 = 60 * 1_000_000_000;
/// G4-2 标记（8 字节；rootfs 相第 47 标记〔THR(46) 后插随实发序〕，
/// 裸跑/EFI 路同面）。
const DPGP_OK: &[u8; 8] = b"DPGP ok\n";

/// dpg 族的单窗阻塞收货（0x21）：内核让位——池里有别人的武装请求、还没有属于本窗的——就小睡一拍再收，
/// 重收律、帽与来由在 `svcmgr::dpgyield`。dpg 族各供给步的正调都走这里；负序里要的就是 -EINVAL 的那一步
/// （dpgn ④ 冒充）与入口就拒的两步（dpgn ①门、②对齐）照旧单发直调。
fn pager_supply_wait(dv: Handle, sv: Handle, soff: u64) -> berry_sys::Status {
    dpgyield::run(
        || berry_pager_supply_pages(dv, sv, soff),
        || {
            let mut t = 0u64;
            if berry_clock_read(CLOCK_MONOTONIC, &mut t) == 0 {
                Some(t)
            } else {
                None
            }
        },
        |until| {
            berry_thread_sleep(until);
        },
    )
}

/// G4-2 自验：**跨进程供给形**（§1.3 exec 装载 demand 化的最小缩影——
/// 装载器〔本服务〕即 pager）：本服务建三 VMO（源 eager 预写 magic /
/// 像 eager / demand `VMO_OPT_DEMAND`），像 + demand 映入子 root Vmar
///（demand 映射即内核 asid 反查登记），`process_start(..., bootstrap=0)`
/// 零句柄拉起 dpgp → **0x21 阻塞收货**（子首触 0x6000 → EL0 探针武装
/// 请求 → 本步收货：源页拷入供给页 → 唤子）→ 子读到 magic → exit 7。
/// 双序天然安全：子先 fault / 本步先睡两序由 poll-first + 位锁存兜底。
/// 供给步非 0（身份验/源读错）= 早退降级——子重 fault 再武装后无人收货
/// = 子等到 30 秒看门狗到时后被 fault 杀（标记缺席 = smoke FAIL 执法）。
/// 内核的让位（-EINVAL、还没供上页）不算错：`pager_supply_wait` 重收到供上为止。
///
/// G4-4 X-2 **I-abort 腿**（§5-⑦ 留面兑现）：子改走**第二入口**
/// `dpgi_start`（0x2000，`_start` 主径零漂移 = storm/negative/soak/
/// bench 消费面不变——共享嵌内 bin 新腿走新入口判例）；再加一对源/
/// demand VMO（0x7000 代码页，源 = 手排 `movz w0,#0x5a; ret`），子读
/// magic（D 腿）后 call 0x7000——首取指走 EL0 I-abort(0x20)（trap.rs
/// 同臂并探针）→ 二供 → eret 重执行 → 返 0x5a。子触序与父供给序同向
///（magic 先/代码后，单子顺序 pin 无交错竞窗）；两腿全过 exit 7
///（`DPGP ok` 不变——0x20 面回归即 DPGP 缺席 FAIL 执法）。
fn dpg_selftest(console: Handle) {
    let _pager_hold = PagerHold::new(); // X-3c-3：本族自供 0x21，boot pager 让位（见 PAGER_HOLD 注）
    let mut hp = 0 as Handle;
    let mut hv = 0 as Handle;
    if berry_process_create(0, 0, &mut hp, &mut hv) != 0 || hp == 0 || hv == 0 {
        eco_note(console, b"dpg create");
        return;
    }
    // 源 VMO（防线 4：pre-commit + 预写 magic——供给链零缺页）。
    let mut sv = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut sv) != 0 || sv == 0 {
        eco_note(console, b"dpg sv");
        return;
    }
    if berry_vmo_commit(sv, 0, 4096) != 0
        || berry_vmo_write(sv, DPG_MAGIC.to_le_bytes().as_ptr(), 0, 8) != 0
    {
        eco_note(console, b"dpg svw");
        return;
    }
    // 受验像 VMO（eager 全提交）。
    let mut iv = 0 as Handle;
    if berry_vmo_create(DPG_MAP_LEN as u64, 0, &mut iv) != 0 || iv == 0 {
        eco_note(console, b"dpg iv");
        return;
    }
    if berry_vmo_commit(iv, 0, DPG_MAP_LEN as u64) != 0
        || berry_vmo_write(iv, DPGP_BIN.as_ptr(), 0, DPGP_BIN.len()) != 0
    {
        eco_note(console, b"dpg ivw");
        return;
    }
    // demand VMO（bit0 = VMO_OPT_DEMAND——内核授 SET_POLICY 附加权 = 0x21
    // 门权；首触缺页由 EL0 探针接管）。
    let mut dv = 0 as Handle;
    if berry_vmo_create(4096, VMO_OPT_DEMAND, &mut dv) != 0 || dv == 0 {
        eco_note(console, b"dpg dv");
        return;
    }
    // G4-4 X-2 I 腿：源 VMO（手排 `movz w0,#0x5a; ret` 函数体——防线 4
    // 同款 pre-commit）+ 第二 demand VMO（0x20 I-abort 首取指受验页）。
    let mut sv2 = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut sv2) != 0 || sv2 == 0 {
        eco_note(console, b"dpg sv2");
        return;
    }
    if berry_vmo_commit(sv2, 0, 4096) != 0
        || berry_vmo_write(sv2, DPG_IFN_CODE.as_ptr(), 0, DPG_IFN_CODE.len()) != 0
    {
        eco_note(console, b"dpg sv2w");
        return;
    }
    let mut dv2 = 0 as Handle;
    if berry_vmo_create(4096, VMO_OPT_DEMAND, &mut dv2) != 0 || dv2 == 0 {
        eco_note(console, b"dpg dv2");
        return;
    }
    // 像窗 + demand 页映入子 root Vmar（demand 映射触发内核 asid 反查
    // 登记——探针第一段的供给可达性由此建立）。
    let mut vaddr = DPG_ENTRY;
    if berry_vmar_map(hv, 0, iv, 0, &mut vaddr, DPG_MAP_LEN, RIGHT_READ | RIGHT_WRITE) != 0 {
        eco_note(console, b"dpg imap");
        return;
    }
    let mut dva = DPG_VA;
    if berry_vmar_map(hv, 0, dv, 0, &mut dva, 4096, RIGHT_READ | RIGHT_WRITE) != 0 {
        eco_note(console, b"dpg dmap");
        return;
    }
    let mut dva2 = DPG_VA2;
    if berry_vmar_map(hv, 0, dv2, 0, &mut dva2, 4096, RIGHT_READ | RIGHT_WRITE) != 0 {
        eco_note(console, b"dpg dmap2");
        return;
    }
    let mut ht = 0 as Handle;
    if berry_thread_create(hp, 0, &mut ht) != 0 || ht == 0 {
        eco_note(console, b"dpg tc");
        return;
    }
    // 零句柄形态：bootstrap=0（dpgp 不建线程不碰对象，x0=0）。**X-2 起
    // 本测走第二入口 dpgi_start（0x2000）**——_start 主径留给其余消费面。
    if berry_process_start(hp, ht, DPGI_ENTRY, DPG_SP, 0, core::ptr::null()) != 0 {
        eco_note(console, b"dpg start");
        return;
    }
    // 0x21 阻塞收货：无武装请求即睡（子首触武装后唤醒本步）；供给毕恒
    // 唤子（失败亦唤——子重 fault 再武装，本步非 0 早退即 fail loud）。
    // 池里有别人的武装请求时内核不睡、回 -EINVAL 让位——`pager_supply_wait`
    // 小睡一拍再收（来由见 `svcmgr::dpgyield`）。
    if pager_supply_wait(dv, sv, 0) != 0 {
        eco_note(console, b"dpg sup");
        return;
    }
    // X-2 I 腿二供：子先读 magic（exit 前序）后 call 0x7000——父供给序
    // 与子触序同向（magic 页先、代码页后）；双序安全同上（poll-first +
    // 位锁存）。0x20 I-abort 首取指 → 探针武装 → 本供 → eret 重执行 call。
    if pager_supply_wait(dv2, sv2, 0) != 0 {
        eco_note(console, b"dpg sup2");
        return;
    }
    // 子读到 magic → exit 7 → TERMINATED（0x21 返 0 = 供给页已就位，本等
    // 只罩尾段——60s 宽帽）。
    let mut obs = 0u64;
    if berry_object_wait_one(hp, SIGNAL_TERMINATED, now() + DPG_CAP_NS, &mut obs) != 0
        || obs != SIGNAL_TERMINATED
    {
        eco_note(console, b"dpg join");
        return;
    }
    let mut code: i32 = 0;
    if berry_process_get_exit_code(hp, &mut code) != 0 {
        eco_note(console, b"dpg code");
        return;
    }
    // 收口回收（thr_selftest 同序）：先 unmap 像窗 + demand 页（Demand 区间
    // unmap 同收割、mapcnt 归零）再关 vmo；dv 已供给页随 unmap 解除映射。
    if berry_vmar_unmap(hv, DPG_VA, 4096) != 0
        || berry_vmar_unmap(hv, DPG_VA2, 4096) != 0
        || berry_vmar_unmap(hv, DPG_ENTRY, DPG_MAP_LEN) != 0
        || berry_handle_close(dv) != 0
        || berry_handle_close(sv) != 0
        || berry_handle_close(dv2) != 0
        || berry_handle_close(sv2) != 0
        || berry_handle_close(iv) != 0
        || berry_handle_close(ht) != 0
        || berry_handle_close(hp) != 0
        || berry_handle_close(hv) != 0
    {
        trap(); // 已 TERMINATED 的收口面，非 0 = 内核侧异常，loud
    }
    if code == DPG_OK_CODE {
        let _ = send_retry(console, DPGP_OK.as_ptr(), DPGP_OK.len());
        return;
    }
    // 错码降级行：`eco: dpgp exit <n>\n`（thr_selftest 同款手排十进制）。
    let mut line = [0u8; 32];
    line[..15].copy_from_slice(b"eco: dpgp exit ");
    let mut i = 15usize;
    if code < 0 {
        line[i] = b'-';
        i += 1;
    }
    let mut v = code.unsigned_abs() as u64;
    let mut dig = [0u8; 10];
    let mut dn = 0usize;
    loop {
        dig[dn] = b'0' + (v % 10) as u8;
        dn += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while dn > 0 {
        dn -= 1;
        line[i] = dig[dn];
        i += 1;
    }
    line[i] = b'\n';
    let _ = send_retry(console, line.as_ptr(), i + 1);
}

/// G4-3 C-lite 风暴子数（4 子并发首触同一 demand VMO）。
const DPGS_N: usize = 4;
/// G4-3 C-lite 标记（12 字节；rootfs 相第 49 标记〔INPUT(48) 后随实发
/// 序〕，裸跑/EFI 路同面）。带参形态防子串混叠（`BLKD ok n=` 同款惯例——
/// "DPGS ok n=4" 与 "DPGP ok"/"DPG ok" 位 4 S≠P 互非子串）。
const DPGS_OK: &[u8; 12] = b"DPGS ok n=4\n";
/// 标记 n= 与风暴子数同源（APP_SLOTS 单数字位同族——B 刀 #6 补）：改
/// N 忘改标记即编译拒。
const _: () = assert!(DPGS_OK[10] == b'0' + DPGS_N as u8 && DPGS_N < 10);

/// G4-3 C-lite 自验：**缺页风暴自愈 N=4**——共享三 VMO（源/像/demand 各
/// 建一次）× 4 子并发首触同一 demand 页。机制面现况（B-1 键化后）：EL0
/// 请求槽 = K=8 槽池各自认领 + 供给毕**定向**唤本槽（C-lite 时代的单槽
/// 盲覆写 + 全局广播错醒面已随 B 刀退役——本测留作键化路径回归车，4 子
/// < K=8 认领直路径零溢出）；4 轮 0x21 阻塞收货各取一槽恰喂一子（同 dv
/// ⇒ 身份验恒过；异子异表各填各叶，supply_page 双重幂等 = 首 commit 一次
/// + 4 填叶同 PA——共享库页真实形状）。不收敛/丢唤 = 某子永睡 → join
/// 帽到点 → 标记缺席 = smoke FAIL loud（§5-⑤ 执法）；收敛 = 4× join
/// exit 7 within 帽。
fn dpg_storm(console: Handle) {
    let _pager_hold = PagerHold::new(); // X-3c-3：同 dpg_selftest——自供期间 pager 让位
    // 共享源 VMO（防线 4：pre-commit + 预写 magic——供给链零缺页）。
    let mut sv = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut sv) != 0 || sv == 0 {
        eco_note(console, b"dpgs sv");
        return;
    }
    if berry_vmo_commit(sv, 0, 4096) != 0
        || berry_vmo_write(sv, DPG_MAGIC.to_le_bytes().as_ptr(), 0, 8) != 0
    {
        eco_note(console, b"dpgs svw");
        return;
    }
    // 共享受验像 VMO（eager 全提交——4 子同像 dpgp）。
    let mut iv = 0 as Handle;
    if berry_vmo_create(DPG_MAP_LEN as u64, 0, &mut iv) != 0 || iv == 0 {
        eco_note(console, b"dpgs iv");
        return;
    }
    if berry_vmo_commit(iv, 0, DPG_MAP_LEN as u64) != 0
        || berry_vmo_write(iv, DPGP_BIN.as_ptr(), 0, DPGP_BIN.len()) != 0
    {
        eco_note(console, b"dpgs ivw");
        return;
    }
    // 共享 demand VMO（bit0 = VMO_OPT_DEMAND；4 子同映射 = 4 asid 反查
    // 登记 ≤ 16 槽）。
    let mut dv = 0 as Handle;
    if berry_vmo_create(4096, VMO_OPT_DEMAND, &mut dv) != 0 || dv == 0 {
        eco_note(console, b"dpgs dv");
        return;
    }
    // 4 子拉起：process_create + 双映射（像窗 + demand 页）+ 线程 + start
    //（零句柄 bootstrap=0，dpg_selftest 同形 ×4）。
    let mut hps = [0 as Handle; DPGS_N];
    let mut hvs = [0 as Handle; DPGS_N];
    let mut hts = [0 as Handle; DPGS_N];
    for i in 0..DPGS_N {
        if berry_process_create(0, 0, &mut hps[i], &mut hvs[i]) != 0 || hps[i] == 0 || hvs[i] == 0
        {
            eco_note(console, b"dpgs create");
            return;
        }
        let mut vaddr = DPG_ENTRY;
        if berry_vmar_map(hvs[i], 0, iv, 0, &mut vaddr, DPG_MAP_LEN, RIGHT_READ | RIGHT_WRITE) != 0
        {
            eco_note(console, b"dpgs imap");
            return;
        }
        let mut dva = DPG_VA;
        if berry_vmar_map(hvs[i], 0, dv, 0, &mut dva, 4096, RIGHT_READ | RIGHT_WRITE) != 0 {
            eco_note(console, b"dpgs dmap");
            return;
        }
        if berry_thread_create(hps[i], 0, &mut hts[i]) != 0 || hts[i] == 0 {
            eco_note(console, b"dpgs tc");
            return;
        }
        if berry_process_start(hps[i], hts[i], DPG_ENTRY, DPG_SP, 0, core::ptr::null()) != 0 {
            eco_note(console, b"dpgs start");
            return;
        }
    }
    // 4× 0x21 阻塞收货：poll-first + 睡 pager 键逐轮取一认领槽（键化后
    // 定向唤零错醒——每轮恰喂一子，4 轮收敛 4 叶；供给毕恒唤，失败亦唤
    // ——非 0 早退即 fail loud）。
    for _round in 0..DPGS_N {
        if pager_supply_wait(dv, sv, 0) != 0 {
            eco_note(console, b"dpgs sup");
            return;
        }
    }
    // 4× join exit 7（DPG_CAP_NS 同口径 60s/子帽——供给步已毕，本等只罩
    // 「子读值 → exit → TERMINATED」尾段；丢唤子永睡 = 帽到点标记缺席）。
    for i in 0..DPGS_N {
        let mut obs = 0u64;
        if berry_object_wait_one(hps[i], SIGNAL_TERMINATED, now() + DPG_CAP_NS, &mut obs) != 0
            || obs != SIGNAL_TERMINATED
        {
            eco_note(console, b"dpgs join");
            return;
        }
        let mut code: i32 = 0;
        if berry_process_get_exit_code(hps[i], &mut code) != 0 {
            eco_note(console, b"dpgs code");
            return;
        }
        if code != DPG_OK_CODE {
            eco_note(console, b"dpgs exit");
            return;
        }
    }
    // 收口：每子先 unmap demand 页再 unmap 像窗（4 unmap 齐走 demand_mapped
    // 钉归零）→ 关 ht/hp/hv（Vmar Drop 注销 asid 槽）；最后关共享三 VMO
    //（dv 钉已释，关面不再 -EBUSY）。收口非 0 = 内核侧异常，loud。
    for i in 0..DPGS_N {
        if berry_vmar_unmap(hvs[i], DPG_VA, 4096) != 0
            || berry_vmar_unmap(hvs[i], DPG_ENTRY, DPG_MAP_LEN) != 0
            || berry_handle_close(hts[i]) != 0
            || berry_handle_close(hps[i]) != 0
            || berry_handle_close(hvs[i]) != 0
        {
            trap();
        }
    }
    if berry_handle_close(dv) != 0
        || berry_handle_close(sv) != 0
        || berry_handle_close(iv) != 0
    {
        trap();
    }
    let _ = send_retry(console, DPGS_OK.as_ptr(), DPGS_OK.len());
}

/// G4-3 B 刀负序子数（四早退各一断言——n= 与标记同源，const-assert 钉）。
const DPGN_N: usize = 4;
/// G4-3 B 刀负序标记（12 字节；rootfs 相第 50 标记〔DPGS(49) 后随实发
/// 序〕，裸跑/EFI 路同面）。"DPGN ok n=4" 与现役标记两两互非子串
///（"DPGS ok n=4"/"DPGP ok" 位 4 N≠S/P；"DPG ok" 位 3 后 N≠空格；
/// "B1 ok n=4" 前缀异）。
const DPGN_OK: &[u8; 12] = b"DPGN ok n=4\n";
/// 标记 n= 与子数同源（APP_SLOTS 单数字位同族）：改 N 忘改标记即编译拒。
const _: () = assert!(DPGN_OK[10] == b'0' + DPGN_N as u8 && DPGN_N < 10);

/// dpgn 子拉起小件（dpg_storm 单子同形：像 + demand 双映射 + 零句柄
/// start；败 = None——调用方降级〔已建柄不追清，fail-loud 先例：标记
/// 缺席 = smoke FAIL 执法〕）。
fn dpgn_spawn(iv: Handle, dv: Handle) -> Option<(Handle, Handle, Handle)> {
    let mut hp = 0 as Handle;
    let mut hv = 0 as Handle;
    let mut ht = 0 as Handle;
    if berry_process_create(0, 0, &mut hp, &mut hv) != 0 || hp == 0 || hv == 0 {
        return None;
    }
    let mut vaddr = DPG_ENTRY;
    if berry_vmar_map(hv, 0, iv, 0, &mut vaddr, DPG_MAP_LEN, RIGHT_READ | RIGHT_WRITE) != 0 {
        return None;
    }
    let mut dva = DPG_VA;
    if berry_vmar_map(hv, 0, dv, 0, &mut dva, 4096, RIGHT_READ | RIGHT_WRITE) != 0 {
        return None;
    }
    if berry_thread_create(hp, 0, &mut ht) != 0 || ht == 0 {
        return None;
    }
    if berry_process_start(hp, ht, DPG_ENTRY, DPG_SP, 0, core::ptr::null()) != 0 {
        return None;
    }
    Some((hp, hv, ht))
}

/// dpgn 子 join（DPG_CAP_NS 同口径帽）；None = 超帽/坏面（丢唤子永睡
/// 帽到点即折——§5-⑤ 执法面）。
fn dpgn_join(hp: Handle) -> Option<i32> {
    let mut obs = 0u64;
    if berry_object_wait_one(hp, SIGNAL_TERMINATED, now() + DPG_CAP_NS, &mut obs) != 0
        || obs != SIGNAL_TERMINATED
    {
        return None;
    }
    let mut code: i32 = 0;
    if berry_process_get_exit_code(hp, &mut code) != 0 {
        return None;
    }
    Some(code)
}

/// dpgn 子收口（dpg_storm 同序：先 unmap demand 再 unmap 像 → 关三柄；
/// happy 路径内核侧异常 = trap 响）。
fn dpgn_reap(hv: Handle, ht: Handle, hp: Handle) {
    if berry_vmar_unmap(hv, DPG_VA, 4096) != 0
        || berry_vmar_unmap(hv, DPG_ENTRY, DPG_MAP_LEN) != 0
        || berry_handle_close(ht) != 0
        || berry_handle_close(hp) != 0
        || berry_handle_close(hv) != 0
    {
        trap();
    }
}

/// G4-3 B 刀自验：**0x21 四早退负序**（per-request 键化后的拒绝面单点化
/// ——键化后白唤唯一残源 = 失败供给唤起 faulter 再重 fault，四负序各断
/// 精确 errno）。镜像内嵌零 rootfs 依赖 = 裸跑/EFI 路同打；链内坏面 =
/// eco 降级行 + 标记缺失（smoke FAIL 兜底——降级路径子泄漏 = §5-⑤
/// fail loud-on-hang 先例同款，不掩盖失败）。
///
/// ①门：dup 降权别名（仅 RIGHT_READ，无 SET_POLICY）→ -EACCES——阻塞
///   收货前 fail fast，零子进程。
/// ②对齐：soff=1 → -EINVAL——入口首查，先于句柄门与入睡。
/// ③commit：在飞武装子 + 未提交 demand 源 → src.read 拒 -EBADSTATE；
///   供给窗 supply_page **先于**源拷贝 → 子已被零页唤醒 → 读 0 非 magic
///   → **join 9**（供给先行 + 恒唤本槽 + 探针返 true 无挂死，三合一
///   实锚）。
/// ④身份验：在飞武装子（区间属 dv）+ 冒充 vd（异 VMO，demand 面——过
///   SET_POLICY 门后落属主比对）→ -EINVAL——commit 前拒 → 子未得页重
///   fault 再武装；正调 0x21(vd=dv, sv=ss) 自愈 → **join 7**（重武装-
///   自愈闭环锚，§5-③ 恒唤语义活证）。
fn dpgn_selftest(console: Handle) {
    let _pager_hold = PagerHold::new(); // X-3c-3：同 dpg_selftest——自供期间 pager 让位
    // 公共 demand VMO（③④子区间属主；SET_POLICY 门内柄）。
    let mut dv = 0 as Handle;
    if berry_vmo_create(4096, VMO_OPT_DEMAND, &mut dv) != 0 || dv == 0 {
        eco_note(console, b"dpgn dv");
        return;
    }
    // ①门。
    let mut weak = 0 as Handle;
    if berry_handle_duplicate(dv, RIGHT_READ, &mut weak) != 0 || weak == 0 {
        eco_note(console, b"dpgn dup");
        return;
    }
    if berry_pager_supply_pages(weak, 0, 0) != BERRY_ERR_ACCESS_DENIED {
        eco_note(console, b"dpgn gate");
        return;
    }
    if berry_handle_close(weak) != 0 {
        trap();
    }
    // ②对齐（入口首查——soff 拒先于句柄门与阻塞收货）。
    if berry_pager_supply_pages(dv, 0, 1) != BERRY_ERR_INVALID_ARG {
        eco_note(console, b"dpgn align");
        return;
    }
    // 公共像 VMO（③④子同像 dpgp——dpg_storm 形）。
    let mut iv = 0 as Handle;
    if berry_vmo_create(DPG_MAP_LEN as u64, 0, &mut iv) != 0 || iv == 0 {
        eco_note(console, b"dpgn iv");
        return;
    }
    if berry_vmo_commit(iv, 0, DPG_MAP_LEN as u64) != 0
        || berry_vmo_write(iv, DPGP_BIN.as_ptr(), 0, DPGP_BIN.len()) != 0
    {
        eco_note(console, b"dpgn ivw");
        return;
    }
    // ③commit：未提交 demand 源（read 拒面——防线 4 源页零缺页）。
    let mut us = 0 as Handle;
    if berry_vmo_create(4096, VMO_OPT_DEMAND, &mut us) != 0 || us == 0 {
        eco_note(console, b"dpgn us");
        return;
    }
    let Some((hp3, hv3, ht3)) = dpgn_spawn(iv, dv) else {
        eco_note(console, b"dpgn sp3");
        return;
    };
    // 身份验同 VMO 过 → 供给 commit 零页 → src.read(us) NotCommitted 拒。
    if pager_supply_wait(dv, us, 0) != BERRY_ERR_BAD_STATE {
        eco_note(console, b"dpgn commit");
        return;
    }
    match dpgn_join(hp3) {
        Some(9) => {}
        _ => {
            eco_note(console, b"dpgn j9");
            return;
        }
    }
    dpgn_reap(hv3, ht3, hp3);
    // ④身份验：冒充 vd（异 VMO）+ 自愈源 ss。dvb 须 **demand 面**——0x21
    // 门权 SET_POLICY 只授 demand 创建柄（syscall.rs vmo_create 权利集分
    // 流），普通 VMO 死在权利门 -EACCES 到不了属主比对（该面 ①门负序已
    // 覆盖）；demand 异 VMO 过门后落点 = 属主比对 -EINVAL。
    let mut dvb = 0 as Handle;
    if berry_vmo_create(4096, VMO_OPT_DEMAND, &mut dvb) != 0 || dvb == 0 {
        eco_note(console, b"dpgn dvb");
        return;
    }
    let mut ss = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut ss) != 0 || ss == 0 {
        eco_note(console, b"dpgn ss");
        return;
    }
    if berry_vmo_commit(ss, 0, 4096) != 0
        || berry_vmo_write(ss, DPG_MAGIC.to_le_bytes().as_ptr(), 0, 8) != 0
    {
        eco_note(console, b"dpgn ssw");
        return;
    }
    let Some((hp4, hv4, ht4)) = dpgn_spawn(iv, dv) else {
        eco_note(console, b"dpgn sp4");
        return;
    };
    // 冒充：区间属 dv、vd=dvb → -EINVAL（commit 前——子未得页重武装）。
    if berry_pager_supply_pages(dvb, 0, 0) != BERRY_ERR_INVALID_ARG {
        eco_note(console, b"dpgn id");
        return;
    }
    // 正调自愈（dv 页已由 ③ commit——幂等门跳过 + ④子填叶 + 源拷贝）。
    if pager_supply_wait(dv, ss, 0) != 0 {
        eco_note(console, b"dpgn heal");
        return;
    }
    match dpgn_join(hp4) {
        Some(7) => {}
        _ => {
            eco_note(console, b"dpgn j7");
            return;
        }
    }
    dpgn_reap(hv4, ht4, hp4);
    // 收口：本刀五 VMO（dv 钉已随两子 unmap 归零——关面不 -EBUSY）。
    if berry_handle_close(dvb) != 0
        || berry_handle_close(ss) != 0
        || berry_handle_close(us) != 0
        || berry_handle_close(iv) != 0
        || berry_handle_close(dv) != 0
    {
        trap();
    }
    let _ = send_retry(console, DPGN_OK.as_ptr(), DPGN_OK.len());
}

// ---- G4-3 C-full：缺页 soak 满配（`DPGF ok n=15` + C-4 回卷 `DPGF2 ok n=3`）----

/// C-full 满配子数：16 槽登记帽恰满（boot `dpg::init` 永占 1〔Box::leak
/// 不 Drop〕+ 15 子根 Vmar 各登记 1）；第 17 方 = ktest OwnerConflict 已
/// 单测，本测不打该面。
const DPGF_N: usize = 15;
/// C-4 槽回收二轮子数（declare「16 槽并发帽非终身帽」压测级定谳——全子
/// join + 收口后登记回落 1，再 spawn 再登记 Ok 的活证）。
const DPGF2_N: usize = 3;
/// spread 线程栈顶（像窗 [0x1000,0x6000) 对切：主栈顶 0x6000 用页 0x5000，
/// 本栈顶 0x4000 用页 0x3000——各 8KiB 无叠，像驻页 0x1000）。
const DPG_SP2: usize = 0x4000;
/// 波内停泊窗（spawn 环毕 → 轮供环前）：faulter 到齐窗（波相干性——
/// 无窗 = 流水线化，DPGF 终态行序面退化）。X-5 过滤取刀（EREQ_SLOTS
/// 8→32）前本窗兼把「池满溢出」升格结构面（15>K=8；实证档 ry8D79/
/// MdG8Xe〔lockdep banner=1 + ovfl=0 快红〕）；K 抬 32 后容量面恒不
/// 触、溢出机器覆盖迁 ktest 确定性单测（X-5 同刀），本窗仅存到齐职责
///（RCjWfp 484s 烧帽 = 变体越 ROOTFS_MAX 门 miss〔CRIT-CF1〕，非本面）。
/// 250ms = 15 任务 × 双核 TCG 调度余量（含 lockdep 开销 + 宿主争用劣化）。
const DPGF_SETTLE_NS: u64 = 250_000_000;
/// C-full 标记（13 字节）。**cpio 具名文件门控专属**：正装 rootfs/run/
/// smoke/EFI 无 `dpgf.on` = 恒不打——rootfs 相 50 / 主 smoke 78 / EFI 36
/// 计数零漂；变体卷 = `tools/smoke-dpgsoak.sh` 专属断言面。"DPGF ok n=15"
/// 与现役标记两两互非子串（"DPG ok"/"DPGP ok"/"DPGS ok"/"DPGN ok" 位 3
/// 后 F≠空格/P/S/N；"DPGF2 ok n=3" 位 4 后空格≠'2'，反向亦异）。
const DPGF_OK: &[u8; 13] = b"DPGF ok n=15\n";
/// 标记 n= 双位与子数同源（DPGN 单位同族）：改 N 忘改标记即编译拒。
const _: () =
    assert!(DPGF_OK[10] == b'0' + DPGF_N as u8 / 10 && DPGF_OK[11] == b'0' + DPGF_N as u8 % 10);
/// C-4 二轮标记（13 字节；同门控同专属面）。
const DPGF2_OK: &[u8; 13] = b"DPGF2 ok n=3\n";
const _: () = assert!(DPGF2_OK[11] == b'0' + DPGF2_N as u8 && DPGF2_N < 10);

// ---- G4-3 D/E 刀（bench.py --dpg 通道）----

/// D 刀 bench 区形状（dpgp `DPGP_BENCH_*` 同值双源——两文件各持 const 改
/// 须双改）：32 页 demand 区 + 1 页结果区。
const DPGB_PAGES: usize = 32;
const DPGB_VA: usize = 0x20_0000;
const DPGB_RES_VA: usize = 0x30_0000;
/// bench 子标签（dpgp `DPGP_BENCH_ALL/8` 同值双源；usize = thread_start
/// arg 形参同型）。
const DPGB_TAG_ALL: usize = 0xB301;
const DPGB_TAG_8: usize = 0xB302;
/// 结果页 done 哨槽位（dpgp `DPGP_RES_DONE` 同值双源；字节偏移 = ×8）。
const DPGB_RES_DONE: usize = 511;
/// D 相 join 帽：32 供给 × TCG 弹性 + 余量（供给步阻塞收货无重发语义——
/// 帽到点 = eco 降级行 + 标记缺席 = bench FAIL loud）。
const DPGB_CAP_NS: u64 = 120 * 1_000_000_000;
/// E 相预滚/窗宽：footprint 差分走内核 soakmon `pages=` 心跳（fw_cfg
/// opt/berry/soak 门，60s 拍、**首拍潜伏 5 拍** = 300s）。预滚 340s =
/// 越过首拍（本相调用点 ≈ 内核起 +45s，首拍 ≈ +345s；+余量）；窗
/// 130s = **标记前**垫 ≥2 拍（标记先于窗 = 上一窗拍不含本相位增量——
/// 帧序：A → 基线窗 → 起 demand 子 → B 窗毕打 B → 起 eager 子 → C 窗
/// 毕打 C → 尾窗 → E）。
const DPGE_PREROLL_NS: u64 = 340 * 1_000_000_000;
const DPGE_WINDOW_NS: u64 = 130 * 1_000_000_000;
/// E 相 done 哨轮询：250ms 步进读结果页哨位（子触面毕打 magic 哨后停泊
/// 保活）；30s 帽 = 8 页首触 TCG 弹性 ×5 余量。
const DPGE_POLL_NS: u64 = 250 * 1_000_000;
const DPGE_POLL_CAP_NS: u64 = 30 * 1_000_000_000;
/// E 相收尾 terminate 等 TERMINATED 帽（kill_all 收割停泊睡者——join 同
/// 语义尾部，宽帽不押时序）。
const DPGE_TERM_CAP_NS: u64 = 30 * 1_000_000_000;
/// E 相相位标记（6 字节；"DPGE " 与 "DPGF"/"DPG ok" 位 3 E≠F/位 4 E≠空格
/// 双距互斥——互非子串）。
const DPGE_A: &[u8; 7] = b"DPGE A\n";
const DPGE_B: &[u8; 7] = b"DPGE B\n";
const DPGE_C: &[u8; 7] = b"DPGE C\n";
const DPGE_E: &[u8; 7] = b"DPGE E\n";
// X-4 E 面 exec 差分（dpgx_foot）：帧标记 A/B/C/E + 子定泊信号行（子单行
// 打后阻塞 stdin read——§A61 时序不是契约，行到 = 停泊点确定性锚）。
const DPGX_A: &[u8; 7] = b"DPGX A\n";
const DPGX_B: &[u8; 7] = b"DPGX B\n";
const DPGX_C: &[u8; 7] = b"DPGX C\n";
const DPGX_E: &[u8; 7] = b"DPGX E\n";
const DPGX_READY: &[u8; 11] = b"DPGX ready\n";
const DPGX_READY_CAP_NS: u64 = 60 * 1_000_000_000;
// X-5 现役族差分帧（x5_foot；dpgx_foot 同形，bench.py E2 臂配对）。
const X5_A: &[u8; 5] = b"X5 A\n";
const X5_B: &[u8; 5] = b"X5 B\n";
const X5_C: &[u8; 5] = b"X5 C\n";
const X5_E: &[u8; 5] = b"X5 E\n";

/// u64 十进制追加（eco 降级行手排同款无 fmt 依赖；返回新尾位）。
fn append_u64_dec(buf: &mut [u8], at: usize, v: u64) -> usize {
    let mut dig = [0u8; 20];
    let mut dn = 0usize;
    let mut x = v;
    loop {
        dig[dn] = b'0' + (x % 10) as u8;
        dn += 1;
        x /= 10;
        if x == 0 {
            break;
        }
    }
    let mut i = at;
    while dn > 0 {
        dn -= 1;
        buf[i] = dig[dn];
        i += 1;
    }
    i
}

/// D 刀：缺页首触延迟 p50/p99——**faulter 侧 clock 环夹**（0x21 内 KL 窗
/// 不可测；用户态视角含唤醒延迟最诚实——breakdown 裁决）。单子 32 页
/// 顺序首触 × 一对一供给（单 faulter 顺序 fault = 请求序 = 供给序，源页
/// offset 递推零错配面）；样本经结果页 VMO 回传 → 插入排序 →
/// `DPGB p50=<ns> p99=<ns> min=<ns> max=<ns> n=32`（宿主 bench.py --dpg
/// 收割落档）。**门 = cpio 具名文件 `dpgb.on`**（dpgf.on 同族：正装面
/// 缺席 = 静默零扰动零新标记）；链内坏面 = eco 降级行 + 标记缺席。
fn dpg_bench(console: Handle) {
    let _pager_hold = PagerHold::new(); // X-3c-3：同 dpg_selftest——自供期间 pager 让位
    if cpio_find(H_ROOTFS, b"dpgb.on").is_none() {
        return;
    }
    // 源 VMO：32 页 eager，每页首 8B 预写 magic（供给页 = 源页逐字节拷贝
    // ——子逐页验值随测正确性）。
    let mut sv = 0 as Handle;
    if berry_vmo_create((DPGB_PAGES * 4096) as u64, 0, &mut sv) != 0 || sv == 0 {
        eco_note(console, b"dpgb sv");
        return;
    }
    if berry_vmo_commit(sv, 0, (DPGB_PAGES * 4096) as u64) != 0 {
        eco_note(console, b"dpgb svc");
        return;
    }
    for i in 0..DPGB_PAGES {
        if berry_vmo_write(sv, DPG_MAGIC.to_le_bytes().as_ptr(), (i * 4096) as u64, 8) != 0 {
            eco_note(console, b"dpgb svw");
            return;
        }
    }
    // 像 VMO（dpg_selftest 同形：DPGP_BIN eager 内嵌）。
    let mut iv = 0 as Handle;
    if berry_vmo_create(DPG_MAP_LEN as u64, 0, &mut iv) != 0 || iv == 0 {
        eco_note(console, b"dpgb iv");
        return;
    }
    if berry_vmo_commit(iv, 0, DPG_MAP_LEN as u64) != 0
        || berry_vmo_write(iv, DPGP_BIN.as_ptr(), 0, DPGP_BIN.len()) != 0
    {
        eco_note(console, b"dpgb ivw");
        return;
    }
    // demand 区 VMO（32 页 demand）+ 结果页 VMO（1 页 eager——样本回传面）。
    let mut dv = 0 as Handle;
    if berry_vmo_create((DPGB_PAGES * 4096) as u64, VMO_OPT_DEMAND, &mut dv) != 0 || dv == 0 {
        eco_note(console, b"dpgb dv");
        return;
    }
    let mut rv = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut rv) != 0 || rv == 0 {
        eco_note(console, b"dpgb rv");
        return;
    }
    if berry_vmo_commit(rv, 0, 4096) != 0 {
        eco_note(console, b"dpgb rvc");
        return;
    }
    // 子 = dpgf_wave 奇数形（**映射先行**——park/stbench 代码皆在像窗内，
    // 映射后起跑零竞速）：main 停泊（bootstrap 事件句柄迁移）+ worker
    // thread_start 裸 arg = B3_ALL（process_start 第 5 参 = 迁移语义不可传
    // 标签，判例）。像窗@DPG_ENTRY + demand 区@DPGB_VA + 结果页@RES。
    let mut hp = 0 as Handle;
    let mut hv = 0 as Handle;
    if berry_process_create(0, 0, &mut hp, &mut hv) != 0 || hp == 0 || hv == 0 {
        eco_note(console, b"dpgb pc");
        return;
    }
    let mut va = DPG_ENTRY;
    if berry_vmar_map(hv, 0, iv, 0, &mut va, DPG_MAP_LEN, RIGHT_READ | RIGHT_WRITE) != 0 {
        eco_note(console, b"dpgb imap");
        return;
    }
    let mut dva = DPGB_VA;
    if berry_vmar_map(
        hv,
        0,
        dv,
        0,
        &mut dva,
        DPGB_PAGES * 4096,
        RIGHT_READ | RIGHT_WRITE,
    ) != 0 {
        eco_note(console, b"dpgb dmap");
        return;
    }
    let mut rva = DPGB_RES_VA;
    if berry_vmar_map(hv, 0, rv, 0, &mut rva, 4096, RIGHT_READ | RIGHT_WRITE) != 0 {
        eco_note(console, b"dpgb rmap");
        return;
    }
    let mut hev = 0 as Handle;
    if berry_event_create(0, &mut hev) != 0 || hev == 0 {
        eco_note(console, b"dpgb ev");
        return;
    }
    let mut ht = 0 as Handle;
    if berry_thread_create(hp, 0, &mut ht) != 0 || ht == 0 {
        eco_note(console, b"dpgb tc");
        return;
    }
    if berry_process_start(hp, ht, DPG_ENTRY, DPG_SP, hev, core::ptr::null()) != 0 {
        eco_note(console, b"dpgb ps");
        return;
    }
    let mut htw = 0 as Handle;
    if berry_thread_create(hp, 0, &mut htw) != 0 || htw == 0 {
        eco_note(console, b"dpgb tw");
        return;
    }
    if berry_thread_start(htw, DPG_ENTRY, DPG_SP2, DPGB_TAG_ALL) != 0 {
        eco_note(console, b"dpgb ts");
        return;
    }
    // 32× 0x21 阻塞收货：源 offset 逐页递推（请求序 = 供给序）。
    for i in 0..DPGB_PAGES {
        if pager_supply_wait(dv, sv, (i * 4096) as u64) != 0 {
            eco_note(console, b"dpgb sup");
            return;
        }
    }
    // join 7（供给步已毕只罩尾段；错码 = 供给链正确性面已随测）。
    let mut obs = 0u64;
    if berry_object_wait_one(hp, SIGNAL_TERMINATED, now() + DPGB_CAP_NS, &mut obs) != 0
        || obs != SIGNAL_TERMINATED
    {
        eco_note(console, b"dpgb join");
        return;
    }
    let mut code: i32 = 0;
    if berry_process_get_exit_code(hp, &mut code) != 0 || code != DPG_OK_CODE {
        eco_note(console, b"dpgb code");
        return;
    }
    // 样本收割（[u64;64] = 512B 恰页内样本区）+ 插入排序（no_std 无 sort
    // 面；n=32 小排序）。
    let mut lat = [0u64; 64];
    if berry_vmo_read(rv, lat.as_mut_ptr() as *mut u8, 0, 512) != 0 {
        eco_note(console, b"dpgb rd");
        return;
    }
    for i in 1..DPGB_PAGES {
        let mut j = i;
        while j > 0 && lat[j - 1] > lat[j] {
            lat.swap(j - 1, j);
            j -= 1;
        }
    }
    // `DPGB p50= p99= min= max= n=32`（n 恰 2 位定长——改 DPGB_PAGES 须
    // 同步行尾；带参形态防子串混叠）。标签宽 vs 字面长编译期钉板——首跑
    // 实踩：p99 切 6 配 5 字面 = copy_from_slice panic → rust_begin_unwind
    // → trap，svcmgr 死在收尾行组装（雷册 §A135）。
    const _: () = assert!(b"DPGB p50=".len() == 9);
    const _: () = assert!(b" p99=".len() == 5);
    const _: () = assert!(b" min=".len() == 5);
    const _: () = assert!(b" max=".len() == 5);
    const _: () = assert!(b" n=32".len() == 5);
    /// n= 字面与 DPGB_PAGES 数字同源（DPGF_OK :2931 同款 digit tie）：len
    /// 钉板拦不住「行印 n=32、实跑 16」——改 PAGES 忘改行尾即编译拒。
    const _: () = assert!(b" n=32"[3] == b'0' + DPGB_PAGES as u8 / 10
        && b" n=32"[4] == b'0' + DPGB_PAGES as u8 % 10);
    let mut line = [0u8; 160];
    let mut i = 0usize;
    line[..9].copy_from_slice(b"DPGB p50=");
    i = 9;
    i = append_u64_dec(&mut line, i, lat[DPGB_PAGES / 2]);
    line[i..i + 5].copy_from_slice(b" p99=");
    i += 5;
    i = append_u64_dec(&mut line, i, lat[DPGB_PAGES - 1]);
    line[i..i + 5].copy_from_slice(b" min=");
    i += 5;
    i = append_u64_dec(&mut line, i, lat[0]);
    line[i..i + 5].copy_from_slice(b" max=");
    i += 5;
    i = append_u64_dec(&mut line, i, lat[DPGB_PAGES - 1]);
    line[i..i + 5].copy_from_slice(b" n=32");
    i += 5;
    line[i] = b'\n';
    let _ = send_retry(console, line.as_ptr(), i + 1);
    // 收口（dpgf_wave 同序：先 unmap 三区再关全柄——Vmar Drop 注销登记
    // 槽）。非 0 = 内核侧异常，loud。
    if berry_vmar_unmap(hv, DPGB_RES_VA, 4096) != 0
        || berry_vmar_unmap(hv, DPGB_VA, DPGB_PAGES * 4096) != 0
        || berry_vmar_unmap(hv, DPG_ENTRY, DPG_MAP_LEN) != 0
        || berry_handle_close(htw) != 0
        || berry_handle_close(ht) != 0
        || berry_handle_close(hp) != 0
        || berry_handle_close(hv) != 0
        || berry_handle_close(rv) != 0
        || berry_handle_close(dv) != 0
        || berry_handle_close(iv) != 0
        || berry_handle_close(sv) != 0
    {
        trap();
    }
}

/// E 刀公共拉起：停泊子（dpgf_wave 奇数形，**映射先行**）+ worker
/// thread_start 裸 arg = B3_8（触前 8 页）。败 = None（调用方降级）。
/// 返回 (hp, hv, ht, htw)——收口面（hev 已迁移离表，勿关）。
fn dpg_foot_spawn(
    hp_hv: &mut (Handle, Handle),
    ht_htw: &mut (Handle, Handle),
    iv: Handle,
    region: Handle,
    rv: Handle,
) -> bool {
    if berry_process_create(0, 0, &mut hp_hv.0, &mut hp_hv.1) != 0
        || hp_hv.0 == 0
        || hp_hv.1 == 0
    {
        return false;
    }
    let mut va = DPG_ENTRY;
    if berry_vmar_map(hp_hv.1, 0, iv, 0, &mut va, DPG_MAP_LEN, RIGHT_READ | RIGHT_WRITE) != 0 {
        return false;
    }
    let mut dva = DPGB_VA;
    if berry_vmar_map(
        hp_hv.1,
        0,
        region,
        0,
        &mut dva,
        DPGB_PAGES * 4096,
        RIGHT_READ | RIGHT_WRITE,
    ) != 0 {
        return false;
    }
    let mut rva = DPGB_RES_VA;
    if berry_vmar_map(hp_hv.1, 0, rv, 0, &mut rva, 4096, RIGHT_READ | RIGHT_WRITE) != 0 {
        return false;
    }
    let mut hev = 0 as Handle;
    if berry_event_create(0, &mut hev) != 0 || hev == 0 {
        return false;
    }
    if berry_thread_create(hp_hv.0, 0, &mut ht_htw.0) != 0 || ht_htw.0 == 0 {
        return false;
    }
    if berry_process_start(hp_hv.0, ht_htw.0, DPG_ENTRY, DPG_SP, hev, core::ptr::null()) != 0 {
        return false;
    }
    if berry_thread_create(hp_hv.0, 0, &mut ht_htw.1) != 0 || ht_htw.1 == 0 {
        return false;
    }
    berry_thread_start(ht_htw.1, DPG_ENTRY, DPG_SP2, DPGB_TAG_8) == 0
}

/// E 相 done 哨轮询：结果页哨槽 == magic 即真；30s 帽尽/读败 = 假。
fn dpg_foot_done(rv: Handle) -> bool {
    let deadline = now() + DPGE_POLL_CAP_NS;
    loop {
        let mut v = [0u8; 8];
        if berry_vmo_read(rv, v.as_mut_ptr(), (DPGB_RES_DONE * 8) as u64, 8) != 0 {
            return false;
        }
        let mut got = 0u64;
        for b in v.iter().rev() {
            got = (got << 8) | *b as u64;
        }
        if got == DPG_MAGIC {
            return true;
        }
        if now() >= deadline {
            return false;
        }
        berry_thread_sleep(now() + DPGE_POLL_NS);
    }
}

/// 停泊收割 terminate 容差刀（X-5 E 臂定谳 2026-11-08：svcmgr E 臂「停摆」
/// 实为拆台序 terminate 撞已退出子 → 内核幂等面 -37 → 旧「非 0 = loud」
/// trap 自杀——dump 寄存器逐槽 = 0x314c 调用点原形）。停泊子可先退
///（d-3b libc exit EOF 先行面）→ terminate 返 -37 = 合法收割态非异常
///（内核侧「已终止：幂等面在 wait/get_exit_code」）；真死活由随后
/// wait TERMINATED / reap 收割面裁决。-37 打 eco 标记暴露先退频率
///（tag ≤18B 同 eco_note 截断纪律）。
fn park_terminate(console: Handle, hp: Handle, tag: &[u8]) -> bool {
    let rc = berry_process_terminate(hp, 9);
    if rc == 0 {
        return true;
    }
    if rc == BERRY_ERR_BAD_STATE {
        eco_note(console, tag);
        return true;
    }
    false
}

/// E 刀：demand 8 触 vs eager 同形 32 页 footprint 差分——**子在册停泊**
///（父持 rv/dv/ev 柄至 E 臂终局 = 记账面稳定——v1 无 Vmar 页表回收
///（vmar.rs:11），页属 VMO 对象；done 哨后停泊，本侧 terminate 收口）。
/// pages 口径 = 内核 soakmon 心跳（opt/berry/soak 门
/// fw_cfg——bench.py E 臂专递；60s 拍/首拍潜伏 5 拍）。帧序（**窗在标记
/// 前**——标记 = 上一窗的收割点）：预滚 340s → `A`（基线）→ 窗 → 起
/// demand 子（8 供给）→ 窗 → `B` → 起 eager 子（32 页全 commit）→ 窗
/// → `C` → 尾窗 → `E`。宿主配对「标记前最近拍」差分：d = pB−pA /
/// e = pC−pB，d<e 断言在宿主（eager 32 页全 commit vs demand 8 页实供，
/// 结构差 ≈24 页 + 映射元页）。**门 = `dpge.on`**（同族缺席静默）；
/// 链内坏面 = eco 降级行 + 相位标记缺席。
fn dpg_foot(console: Handle) {
    let _pager_hold = PagerHold::new(); // X-3c-3：同 dpg_selftest——自供期间 pager 让位
    if cpio_find(H_ROOTFS, b"dpge.on").is_none() {
        return;
    }
    // 共享件：像 VMO + 源 VMO（demand 供给源，8 页用量；eager 侧不消费）。
    let mut iv = 0 as Handle;
    if berry_vmo_create(DPG_MAP_LEN as u64, 0, &mut iv) != 0 || iv == 0 {
        eco_note(console, b"dpge iv");
        return;
    }
    if berry_vmo_commit(iv, 0, DPG_MAP_LEN as u64) != 0
        || berry_vmo_write(iv, DPGP_BIN.as_ptr(), 0, DPGP_BIN.len()) != 0
    {
        eco_note(console, b"dpge ivw");
        return;
    }
    let mut sv = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut sv) != 0 || sv == 0 {
        eco_note(console, b"dpge sv");
        return;
    }
    if berry_vmo_commit(sv, 0, 4096) != 0
        || berry_vmo_write(sv, DPG_MAGIC.to_le_bytes().as_ptr(), 0, 8) != 0
    {
        eco_note(console, b"dpge svw");
        return;
    }
    // 预滚 340s（越过心跳首拍）→ 基线标记 A。
    let mut t0 = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t0) != 0 {
        eco_note(console, b"dpge clk");
        return;
    }
    berry_thread_sleep(t0 + DPGE_PREROLL_NS);
    let _ = send_retry(console, DPGE_A.as_ptr(), DPGE_A.len());
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    // demand 子：32 页 demand 区（**映射全宽、触面仅前 8**——d 增量 =
    // 8 实供页 + 子映射元），B3_8 触毕打哨停泊。
    let mut dv = 0 as Handle;
    if berry_vmo_create((DPGB_PAGES * 4096) as u64, VMO_OPT_DEMAND, &mut dv) != 0 || dv == 0 {
        eco_note(console, b"dpge dv");
        return;
    }
    let mut rv1 = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut rv1) != 0 || rv1 == 0 {
        eco_note(console, b"dpge rv1");
        return;
    }
    if berry_vmo_commit(rv1, 0, 4096) != 0 {
        eco_note(console, b"dpge rv1c");
        return;
    }
    let mut c1 = ((0 as Handle, 0 as Handle), (0 as Handle, 0 as Handle));
    if !dpg_foot_spawn(&mut c1.0, &mut c1.1, iv, dv, rv1) {
        eco_note(console, b"dpge c1");
        return;
    }
    // 8× 供给（源 1 页 magic 复用——触面前 8 页每页首 8B 同 magic）。
    for _i in 0..8 {
        if pager_supply_wait(dv, sv, 0) != 0 {
            eco_note(console, b"dpge sup");
            return;
        }
    }
    if !dpg_foot_done(rv1) {
        eco_note(console, b"dpge w1");
        return;
    }
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, DPGE_B.as_ptr(), DPGE_B.len());
    // eager 子：32 页 eager 区（全 commit + 每页首 8B magic——e 增量含
    // ev 本体 32 页，触面同前 8 零 fault 对照）。
    let mut ev = 0 as Handle;
    if berry_vmo_create((DPGB_PAGES * 4096) as u64, 0, &mut ev) != 0 || ev == 0 {
        eco_note(console, b"dpge ev");
        return;
    }
    if berry_vmo_commit(ev, 0, (DPGB_PAGES * 4096) as u64) != 0 {
        eco_note(console, b"dpge evc");
        return;
    }
    for i in 0..DPGB_PAGES {
        if berry_vmo_write(ev, DPG_MAGIC.to_le_bytes().as_ptr(), (i * 4096) as u64, 8) != 0 {
            eco_note(console, b"dpge evw");
            return;
        }
    }
    let mut rv2 = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut rv2) != 0 || rv2 == 0 {
        eco_note(console, b"dpge rv2");
        return;
    }
    if berry_vmo_commit(rv2, 0, 4096) != 0 {
        eco_note(console, b"dpge rv2c");
        return;
    }
    let mut c2 = ((0 as Handle, 0 as Handle), (0 as Handle, 0 as Handle));
    if !dpg_foot_spawn(&mut c2.0, &mut c2.1, iv, ev, rv2) {
        eco_note(console, b"dpge c2");
        return;
    }
    if !dpg_foot_done(rv2) {
        eco_note(console, b"dpge w2");
        return;
    }
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, DPGE_C.as_ptr(), DPGE_C.len());
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, DPGE_E.as_ptr(), DPGE_E.len());
    // 收尾：两子 terminate（停泊睡者 kill_all 收割；子可先退——d-3b 面，
    // -37 容差见 park_terminate）→ 等 TERMINATED →
    // unmap 三区 → 关全柄（hev 已迁移勿关）；其余非 0 = 内核侧异常，loud。
    if !park_terminate(console, c1.0.0, b"dpgf t-37")
        || !park_terminate(console, c2.0.0, b"dpgf t-37")
    {
        trap();
    }
    for (((hp, hv), (ht, htw)), rv, region) in [(c1, rv1, dv), (c2, rv2, ev)] {
        let mut obs = 0u64;
        if berry_object_wait_one(hp, SIGNAL_TERMINATED, now() + DPGE_TERM_CAP_NS, &mut obs) != 0
            || obs != SIGNAL_TERMINATED
        {
            trap();
        }
        if berry_vmar_unmap(hv, DPGB_RES_VA, 4096) != 0
            || berry_vmar_unmap(hv, DPGB_VA, DPGB_PAGES * 4096) != 0
            || berry_vmar_unmap(hv, DPG_ENTRY, DPG_MAP_LEN) != 0
            || berry_handle_close(htw) != 0
            || berry_handle_close(ht) != 0
            || berry_handle_close(hp) != 0
            || berry_handle_close(hv) != 0
            || berry_handle_close(rv) != 0
            || berry_handle_close(region) != 0
        {
            trap();
        }
    }
    if berry_handle_close(sv) != 0 || berry_handle_close(iv) != 0 {
        trap();
    }
}

/// dpgx 停泊子包：child + 本侧三端（out_s 收流 / out_c 交叠端自留 /
/// in_s 停泊锚——本侧永持不发不关 = 子 stdin read 永阻塞；in_c 已随 env
/// 块 take 迁入子表，子死随表释放）。
struct DpgxParked {
    child: ChildHandles,
    out_s: Handle,
    out_c: Handle,
    in_s: Handle,
}

/// dpgx 拉起（stdout 私有通道 + stdin held 端停泊形；SpawnSpec 全零 gift
/// 面——dpgx 无 fs/net 依赖）。败 = None（Err 全在 env send 前，四端显式
/// 回收防表槽泄漏——ps 同款）。
fn dpgx_spawn_parked(data_off: u64, data_len: u64, console: Handle) -> Option<DpgxParked> {
    let (out_s, out_c) = channel_pair();
    let (in_s, in_c) = channel_pair();
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/dpgx",
            data_off,
            data_len,
            stdout: out_c,
            stack_pages: 8, // std 小程序档（SpawnSpec 注）
            stdin_feed: None,
            stdin_handle: Some(in_c), // 停泊锚：held 不发不 EOF
            args: &[],
            extra_gifts: &[],
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            if berry_handle_close(in_c) != 0
                || berry_handle_close(in_s) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            eco_note(console, b"dpgx sp");
            return None;
        }
    };
    Some(DpgxParked {
        child,
        out_s,
        out_c,
        in_s,
    })
}

/// 收定泊信号：out_s 流含 `DPGX ready\n` 即真（行缓冲单消息；EOF 先行
/// 〔子早死 libc exit 零长，d-3b〕= 假）。帽 60s——std musl TCG 冷起动慢
/// 而活着不误杀（PS_CAP_NS 同档）。杂行（理论无）保守续收。
fn dpgx_wait_ready(p: &DpgxParked) -> bool {
    let deadline = now() + DPGX_READY_CAP_NS;
    let mut m = [0u8; 64];
    loop {
        let mut nb = m.len();
        let mut nh = 0usize;
        let s = berry_channel_recv(p.out_s, m.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
        if s == 0 {
            if nb == 0 {
                return false; // EOF = 子已退
            }
            if has_sub(&m[..nb], DPGX_READY) {
                return true;
            }
            continue;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        let mut obs = 0u64;
        if berry_object_wait_one(p.out_s, SIGNAL_READABLE, deadline, &mut obs) != 0 {
            return false; // 帽尽（挂死/未达停泊）
        }
    }
}

/// X-4 E 面 exec 装载差分（dpg_foot 同形帧，**真 exec 消费者版**）：同一
/// `bin/dpgx`（单 PT_LOAD 特形链接 = congruent 六查全过首例）两次拉起——
/// demand 胎（钩子在位 → 映像 = file 域 demand VMO + 零尾 zv + 恒等供给
/// 注册，启动足迹 ∝ 实触页）vs eager 胎（`EagerGuard` 摘钩 → 全幅 commit
/// 泵送，足迹 = len 全量）——pages 口径同 dpg_foot（内核 soakmon 心跳，
/// bench.py E 臂配对「标记前最近拍」：d = pB−pA / e = pC−pB，d<e 断言
/// 在宿主）。帧：预滚 → `A` → 窗 → demand 胎拉起 + `DPGX ready` 定泊 →
/// 窗 → `B` → eager 胎（guard 罩 spawn 窗）+ ready → 窗 → `C` → 窗 →
/// `E` → 双 terminate → 双 reap（demand 槽注销在 reap 内，先于 close
/// dv）→ 关本侧端。
///
/// **无 PagerHold**（与 dpg_foot 反）：0x23 恒等供给 = 内核侧表驱动，
/// 子映像 fault 由内核直供 rootfs 字节——svcmgr 本尊 pager 角色不动；
/// EagerGuard 只摘 spawn 决策面（boot 期注入的钩子读点），guard 出窗即
/// 恢复（demand 胎后续 fault 照常内核表供——表注册在 spawn 期已落）。
/// **门 = `dpgx.on`**（bench E 臂 rootfs 专递；正装/smoke/EFI 缺席 =
/// 整段静默零标记零漂移）。链内坏面 = eco 降级行 + 相位标记缺席（中段
/// 败的已停泊子有界留存至本服务终身——§5-⑤ fail loud 先例同款）。
fn dpgx_foot(console: Handle) {
    if cpio_find(H_ROOTFS, b"dpgx.on").is_none() {
        return;
    }
    let Some((data_off, data_len)) = cpio_find(H_ROOTFS, b"bin/dpgx") else {
        eco_note(console, b"dpgx bin");
        return;
    };
    // 预滚 340s（越心跳首拍潜伏，DPGE 同源）→ 基线 A。
    let mut t0 = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t0) != 0 {
        eco_note(console, b"dpgx clk");
        return;
    }
    berry_thread_sleep(t0 + DPGE_PREROLL_NS);
    let _ = send_retry(console, DPGX_A.as_ptr(), DPGX_A.len());
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    // demand 胎：钩子在位（boot 注入未摘）→ congruent 命中 → demand 装载
    //（映像 fault 后续由内核表供——warm-up 页集 = println+stdin 触的页）。
    let p1 = match dpgx_spawn_parked(data_off, data_len, console) {
        Some(p) => p,
        None => return,
    };
    if !dpgx_wait_ready(&p1) {
        eco_note(console, b"dpgx w1");
        return;
    }
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, DPGX_B.as_ptr(), DPGX_B.len());
    // eager 胎：EagerGuard 摘钩罩住 spawn 窗（装载分支决策点）——同 bin
    // 同形 → eager 全幅 commit；对照面 = 装载分支本身，非 ELF 形状。
    let p2 = {
        let _eg = EagerGuard::new();
        dpgx_spawn_parked(data_off, data_len, console)
    };
    let p2 = match p2 {
        Some(p) => p,
        None => return,
    };
    if !dpgx_wait_ready(&p2) {
        eco_note(console, b"dpgx w2");
        return;
    }
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, DPGX_C.as_ptr(), DPGX_C.len());
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, DPGX_E.as_ptr(), DPGX_E.len());
    // 收尾：双 terminate（停泊睡者 kill_all 收割；子可先退——d-3b 面，
    // -37 容差见 park_terminate）→ 双 reap（完整回收链，
    // 含 demand 槽注销）→ 关本侧端；其余非 0 = 内核侧异常，loud。
    if !park_terminate(console, p1.child.hp, b"dpgx t-37")
        || !park_terminate(console, p2.child.hp, b"dpgx t-37")
    {
        trap();
    }
    if p1.child.reap().is_err() || p2.child.reap().is_err() {
        trap();
    }
    for p in [(&p1, 0), (&p2, 1)] {
        let _ = p.1; // 数组同型占位（两包字段面一致）
        if berry_handle_close(p.0.out_s) != 0
            || berry_handle_close(p.0.out_c) != 0
            || berry_handle_close(p.0.in_s) != 0
        {
            trap();
        }
    }
}

/// X-5 E 面 exec 装载差分（dpgx_foot 同形帧，**现役 musl 多段族版**）：
/// 现役 bin 双件（hexyl 无参 stdin 回落 / grep 无 FILE stdin 回落——首读
/// 即泊）各两胎：demand 胎（钩子在位 → 多段 k 表逐窗分解，X-5 新装载路）
/// vs eager 胎（`EagerGuard` 摘钩 → 全幅 commit 泵送，足迹 = len 全量）。
/// 停泊锚 = `stdin_handle` 持端不发不 EOF（dpgx「父持对端」经 spawn 既有
/// 口落现役 bin）；**无 ready 行**——eager 胎 spawn 返回即全幅在册、
/// demand 胎泊于首读 warm 集只增不越，d<e 两侧皆无过采样风险（130s 窗
/// 兼 std musl TCG 冷起动）。帧：A → demand 双胎 + 窗 → B → EagerGuard
/// 罩 eager 双胎 + 窗 → C → 窗 → E → 四 terminate/reap（demand 槽注销
/// 在 reap 内）→ 关持有端。pages 口径 = soakmon 心跳（bench.py E2 臂配对
/// 「标记前最近拍」：d = pB−pA / e = pC−pB，d<e 断言在宿主）。门 =
/// rootfs `x5.on`（bench 专递；正装/smoke/EFI 缺席 = 整段静默零标记零漂
/// 移）。**无 PagerHold**（dpgx_foot 同款：0x23 恒等供给 = 内核侧表驱动）。
fn x5_foot(console: Handle) {
    if cpio_find(H_ROOTFS, b"x5.on").is_none() {
        return;
    }
    let Some((hx_off, hx_len)) = cpio_find(H_ROOTFS, b"bin/hexyl") else {
        eco_note(console, b"x5 hexyl");
        return;
    };
    let Some((gp_off, gp_len)) = cpio_find(H_ROOTFS, b"bin/grep") else {
        eco_note(console, b"x5 grep");
        return;
    };
    // 预滚（dpgx_foot 同源：越心跳首拍潜伏）→ 基线 A。
    let mut t0 = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t0) != 0 {
        eco_note(console, b"x5 clk");
        return;
    }
    berry_thread_sleep(t0 + DPGE_PREROLL_NS);
    let _ = send_retry(console, X5_A.as_ptr(), X5_A.len());
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    // demand 双胎（多段 k 表逐窗分解新路——X-5 验收面本体）。
    let p1 = match x5_spawn_parked(b"bin/hexyl", &[], 32, hx_off, hx_len, console) {
        Some(p) => p,
        None => return,
    };
    let p2 = match x5_spawn_parked(b"bin/grep", &[b"zzz"], 16, gp_off, gp_len, console) {
        Some(p) => p,
        None => {
            x5_park_drop(&[p1], console);
            return;
        }
    };
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, X5_B.as_ptr(), X5_B.len());
    // eager 双胎：EagerGuard 摘钩罩 spawn 窗（装载分支决策点）——同 bin
    // 同形 → 全幅 commit；对照面 = 装载分支本身，非 ELF 形状。
    let (p3, p4) = {
        let _eg = EagerGuard::new();
        let p3 = x5_spawn_parked(b"bin/hexyl", &[], 32, hx_off, hx_len, console);
        let p4 = x5_spawn_parked(b"bin/grep", &[b"zzz"], 16, gp_off, gp_len, console);
        (p3, p4)
    };
    let p3 = match p3 {
        Some(p) => p,
        None => {
            x5_park_drop(&[p1, p2], console);
            return;
        }
    };
    let p4 = match p4 {
        Some(p) => p,
        None => {
            x5_park_drop(&[p1, p2, p3], console);
            return;
        }
    };
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, X5_C.as_ptr(), X5_C.len());
    berry_thread_sleep(now() + DPGE_WINDOW_NS);
    let _ = send_retry(console, X5_E.as_ptr(), X5_E.len());
    // 收尾：四 terminate（停泊读中被杀 = 干净路径）→ 四 reap（完整回收
    // 链，含 demand 槽注销）→ 关持有端三件套。
    x5_park_drop(&[p1, p2, p3, p4], console);
}

/// x5_foot 停泊拉起（dpgx_spawn_parked 同形，name/args/栈档参数化面）：
/// 现役 bin + `stdin_handle` 持端停泊锚（不发不 EOF）。stdout = 私有通道
/// 对端（held 不读——停泊子零写；走写 = 队满自泊，零串口污染面）。
fn x5_spawn_parked(
    name: &'static [u8],
    args: &'static [&'static [u8]],
    stack_pages: u64,
    data_off: u64,
    data_len: u64,
    console: Handle,
) -> Option<DpgxParked> {
    let (out_s, out_c) = channel_pair();
    let (in_s, in_c) = channel_pair();
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name,
            data_off,
            data_len,
            stdout: out_c,
            stack_pages,
            stdin_feed: None,
            stdin_handle: Some(in_c), // 停泊锚：held 不发不 EOF
            args,
            extra_gifts: &[],
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            if berry_handle_close(in_c) != 0
                || berry_handle_close(in_s) != 0
                || berry_handle_close(out_c) != 0
                || berry_handle_close(out_s) != 0
            {
                trap();
            }
            eco_note(console, b"x5 sp");
            return None;
        }
    };
    Some(DpgxParked {
        child,
        out_s,
        out_c,
        in_s,
    })
}

/// x5_foot 收尾（成功路径全四包；败路径已泊前缀）：先全员 terminate 再
/// 逐包 reap（demand 槽注销在 reap 内，先于 close dv）+ 关持有端三件套。
/// 子可先退（d-3b 面）→ -37 容差（park_terminate，eco 标记暴露频率）；
/// 其余非 0 = 内核侧异常，loud（trap 纪律）。
fn x5_park_drop(ps: &[DpgxParked], console: Handle) {
    for p in ps {
        if !park_terminate(console, p.child.hp, b"x5 t-37") {
            trap();
        }
    }
    for p in ps {
        if p.child.reap().is_err() {
            trap();
        }
        if berry_handle_close(p.out_s) != 0
            || berry_handle_close(p.out_c) != 0
            || berry_handle_close(p.in_s) != 0
        {
            trap();
        }
    }
}

/// dpgf 波（dpg_storm 满配放大 + spread 分流）：N 子并发首触 → N× 0x21
/// 轮供（MECH-1 convoy 服务序——单 pager 无单独超时；轮供相挂死 = 脚本
/// DPGF_CAP_S 帽兜底〔§5-⑤〕，DPG_CAP_NS join 帽只罩尾段——供环在
/// join 环前，挂死到不了 join）→ N× join 7 → N× 收口。偶数下标 = 现形（main 首触 DPG_VA，家核
/// CPU0）；奇数下标 = main 停泊（bootstrap 事件句柄迁移 → 子 x0 非 0 =
/// sleep 帽循环）+ 本服务
/// 侧 `thread_start`（spread=true——失衡 ≥2 翻核）线程同 DPG_ENTRY 首触：
/// 两核皆有 faulter = CONC-1 真跨核（CPU1 faulter ⇄ CPU0 pager 跨核供给
/// 对成立；偷取随迁 home 附加非确定，不作断言面）。fault 代码位置无关
/// ——读 magic → 进程 exit 7/9，非 main 线程同义；spread 线程
/// process_exit → kill_all 收割停泊 main。败 = Some(相位)（1 拉起 /
/// 2 轮供 / 3 join——降级路径子泄漏 = §5-⑤ fail loud 先例同款，标记缺席
/// = smoke FAIL 执法）。
fn dpgf_wave<const N: usize>(iv: Handle, sv: Handle, dv: Handle) -> Option<u8> {
    let mut hps = [0 as Handle; N];
    let mut hvs = [0 as Handle; N];
    let mut hts = [0 as Handle; N];
    let mut hts2 = [0 as Handle; N]; // 奇数子 spread 线程柄（偶 = 0）
    for i in 0..N {
        if berry_process_create(0, 0, &mut hps[i], &mut hvs[i]) != 0 || hps[i] == 0 || hvs[i] == 0
        {
            return Some(1);
        }
        let mut vaddr = DPG_ENTRY;
        if berry_vmar_map(hvs[i], 0, iv, 0, &mut vaddr, DPG_MAP_LEN, RIGHT_READ | RIGHT_WRITE) != 0
        {
            return Some(1);
        }
        let mut dva = DPG_VA;
        if berry_vmar_map(hvs[i], 0, dv, 0, &mut dva, 4096, RIGHT_READ | RIGHT_WRITE) != 0 {
            return Some(1);
        }
        if berry_thread_create(hps[i], 0, &mut hts[i]) != 0 || hts[i] == 0 {
            return Some(1);
        }
        if i % 2 == 0 {
            if berry_process_start(hps[i], hts[i], DPG_ENTRY, DPG_SP, 0, core::ptr::null()) != 0 {
                return Some(1);
            }
        } else {
            // main 停泊 + spread 首触。停泊令 = **bootstrap 事件句柄迁移**
            //（首光实证修正：process_start 第 5 参非裸 arg——非 0 = 调用者
            // 表 take 迁入子表、子 x0 = 子表新句柄值〔gen≥1 恒非 0，dpgp 侧
            // `x0 != 0` 即停泊判据〕；magic 值假 arg 被 take 当句柄拒
            // -EBADF）。take 即离本表——子 exit 收表释放，零泄漏零复用面。
            let mut hev = 0 as Handle;
            if berry_event_create(0, &mut hev) != 0 || hev == 0 {
                return Some(1);
            }
            if berry_process_start(hps[i], hts[i], DPG_ENTRY, DPG_SP, hev, core::ptr::null()) != 0 {
                return Some(1);
            }
            if berry_thread_create(hps[i], 0, &mut hts2[i]) != 0 || hts2[i] == 0 {
                return Some(1);
            }
            if berry_thread_start(hts2[i], DPG_ENTRY, DPG_SP2, 0) != 0 {
                return Some(1);
            }
        }
    }
    // 停泊窗 250ms（C-3 lockdep 首跑实证补）：让 N faulter 全员先到齐再开
    // 轮供——否则「fault 到达 vs 0x21 消费」成流水线竞速（lockdep 面拖慢
    // 内核路径后 15 请求逐个到逐个消，从未 9 并发在飞 → ovfl 零计断言假
    // 败；实证档 = ry8D79/MdG8Xe 快红形）。停泊后**若全员在窗内到齐**则
    // 池满 = 结构必现（K=8 满 + N−K convoy），ovfl ≥ N−K；TCG 实测五跑
    // 恒 7 = 前提在实测成立（慢宿主可 <7——S-4 族；断言面 [1,40] 兜底）；
    // §5-⑤ 语义不变（pager 有界延迟必至）。波 2（N=3<K）同窗无害。
    let mut t0 = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t0) != 0 {
        return Some(2);
    }
    berry_thread_sleep(t0 + DPGF_SETTLE_NS);
    // N× 0x21 阻塞收货（poll-first 逐轮取一认领槽；15 请求 > K=8 → 溢出
    // convoy `DPG ovfl` 行首见——B 刀零计断言的镜像反转）。
    for _round in 0..N {
        if pager_supply_wait(dv, sv, 0) != 0 {
            return Some(2);
        }
    }
    // N× join 7（帽同口径——供给步已毕，本等只罩「子读值 → exit →
    // TERMINATED」尾段；丢唤子永睡 = 帽到点标记缺席）。
    for i in 0..N {
        let mut obs = 0u64;
        if berry_object_wait_one(hps[i], SIGNAL_TERMINATED, now() + DPG_CAP_NS, &mut obs) != 0
            || obs != SIGNAL_TERMINATED
        {
            return Some(3);
        }
        let mut code: i32 = 0;
        if berry_process_get_exit_code(hps[i], &mut code) != 0 {
            return Some(3);
        }
        if code != DPG_OK_CODE {
            return Some(3);
        }
    }
    // 收口（dpg_storm 同序：先 unmap demand 再 unmap 像 → 关柄——奇数子
    // 多一 spread 柄；Vmar Drop 注销 asid 槽 = C-4 回落面）。收口非 0 =
    // 内核侧异常，loud。
    for i in 0..N {
        if berry_vmar_unmap(hvs[i], DPG_VA, 4096) != 0
            || berry_vmar_unmap(hvs[i], DPG_ENTRY, DPG_MAP_LEN) != 0
            || (hts2[i] != 0 && berry_handle_close(hts2[i]) != 0)
            || berry_handle_close(hts[i]) != 0
            || berry_handle_close(hps[i]) != 0
            || berry_handle_close(hvs[i]) != 0
        {
            trap();
        }
    }
    None
}

/// 波失败相位 → 降级行（wave 号 + 相位定位失败点）。
fn dpgf_note(console: Handle, wave: u8, phase: u8) {
    let tag: &[u8] = match (wave, phase) {
        (1, 1) => b"dpgf1 sp",
        (1, 2) => b"dpgf1 sup",
        (1, 3) => b"dpgf1 join",
        (2, 1) => b"dpgf2 sp",
        (2, 2) => b"dpgf2 sup",
        _ => b"dpgf2 join",
    };
    eco_note(console, tag);
}

/// G4-3 C-full 自验：**缺页 soak 满配 N=15**（`DPGF ok n=15`）+ C-4 槽
/// 回收二轮（`DPGF2 ok n=3`）——16 槽登记恰满（boot 1 + 15）+ K=8 池溢出
/// 首压 + CONC-1 真跨核（奇数子 spread 两核 faulter）+ MECH-1 convoy
/// 轮供 + MECH-3 满配时序（join 帽内收敛 + ovfl 计数有界——宿主侧断言，
/// 帽待首跑实测定）。**门 = cpio 具名文件 `dpgf.on`**（fw_cfg opt/berry/*
/// 仅内核可读、用户态无探测 syscall → cpio 直查；正装 rootfs/run/smoke/
/// EFI 缺席 = 静默跳过零扰动零新标记）。链内坏面 = eco 降级行 + 标记缺失
/// （smoke FAIL 兜底）。
fn dpgf_selftest(console: Handle) {
    let _pager_hold = PagerHold::new(); // X-3c-3：同 dpg_selftest——自供期间 pager 让位
    if cpio_find(H_ROOTFS, b"dpgf.on").is_none() {
        return;
    }
    // 共享三 VMO（dpg_storm 同形：源 eager 预写 magic / 像 eager 内嵌 /
    // demand 同页 ×N asid 反查登记——15 子同 dv 页 = 15 请求，K=8 池恰
    // 溢出 7 convoy）。
    let mut sv = 0 as Handle;
    if berry_vmo_create(4096, 0, &mut sv) != 0 || sv == 0 {
        eco_note(console, b"dpgf sv");
        return;
    }
    if berry_vmo_commit(sv, 0, 4096) != 0
        || berry_vmo_write(sv, DPG_MAGIC.to_le_bytes().as_ptr(), 0, 8) != 0
    {
        eco_note(console, b"dpgf svw");
        return;
    }
    let mut iv = 0 as Handle;
    if berry_vmo_create(DPG_MAP_LEN as u64, 0, &mut iv) != 0 || iv == 0 {
        eco_note(console, b"dpgf iv");
        return;
    }
    if berry_vmo_commit(iv, 0, DPG_MAP_LEN as u64) != 0
        || berry_vmo_write(iv, DPGP_BIN.as_ptr(), 0, DPGP_BIN.len()) != 0
    {
        eco_note(console, b"dpgf ivw");
        return;
    }
    let mut dv = 0 as Handle;
    if berry_vmo_create(4096, VMO_OPT_DEMAND, &mut dv) != 0 || dv == 0 {
        eco_note(console, b"dpgf dv");
        return;
    }
    // 波 1：满配 15（登记恰满 + 溢出 convoy 首压）。
    if let Some(p) = dpgf_wave::<DPGF_N>(iv, sv, dv) {
        dpgf_note(console, 1, p);
        return;
    }
    let _ = send_retry(console, DPGF_OK.as_ptr(), DPGF_OK.len());
    // C-4 波 2：登记回落 1（波 1 全子 Vmar Drop）→ 再登记 3 Ok——「并发
    // 帽非终身帽」定谳活证。
    if let Some(p) = dpgf_wave::<DPGF2_N>(iv, sv, dv) {
        dpgf_note(console, 2, p);
        return;
    }
    let _ = send_retry(console, DPGF2_OK.as_ptr(), DPGF2_OK.len());
    // 收口三 VMO（dv 钉已随两波子 unmap 归零——关面不 -EBUSY）。
    if berry_handle_close(dv) != 0
        || berry_handle_close(sv) != 0
        || berry_handle_close(iv) != 0
    {
        trap();
    }
}

/// smoke 第 24 标记（7 字节，尾插随合并序）。
const ECO_OK: &[u8; 7] = b"ECO ok\n";

/// rootfs 相第 9 标记（Plan B v0.5，8 字节）：stdhello 真退出（0x33）+
/// svcmgr reap 全回收链的确定性验收面（`ChildHandles::reap` 成功才打）。
const EXIT_OK: &[u8; 8] = b"EXIT ok\n";

/// rootfs 相第 14 标记（P6 A-4）：vblk 常驻块设备服务的消费自验——512B
/// 确定性 pattern 经服务写 LBA5 → 读回 → 逐字节对拍全等才打（带参形态
/// 防子串混叠——`FS ok n=` 同款惯例；**状态谓词，无竞速面**）。
const BLKD_OK: &[u8] = b"BLKD ok n=512\n";

/// BLKD 应答帽：60s（vblk 启动自验在服务循环**之前**——boot 期在途可达
/// 数秒；超帽 = 降级行 + 标记缺失 = smoke FAIL，不重发[请求可能仍在途，
/// 重发 = 重复写]。P1-1 后置收割点：自验 RPC 发起点在 GUI 链后，vblk
/// 通常早已在服务、在途窗收缩——帽值不动，只兜整体挂死）。
const BLKD_REPLY_CAP: u64 = 60 * 1_000_000_000;

/// BLKD 自验扇区（LBA5——避开 justfile/smoke 落盘印章 LBA0 与 vblk 启动
/// 自验 LBA1；确定性 pattern 跨相幂等重写，对拍恒过）。
const BLKD_TEST_LBA: u64 = 5;

/// 生产形只读探针扇区（[`blk_probe`]）：LBA0 = justfile/smoke 落盘印章扇区，
/// 只读、不写——与 [`BLKD_TEST_LBA`] 的写读对拍分立。
const BLKD_PROBE_LBA: u64 = 0;

/// commit 整页粒度（内核 `Vmo::commit` 的 Unaligned 执法——offset/len 都
/// 须页对齐；512B 扇区 → 取整到 4096，vmo_create 容量本就取整同值）。
const BLKD_COMMIT_LEN: u64 = ((SECTOR_SZ as u64 + 4095) / 4096) * 4096;

/// rootfs 相第 18 标记（P6 A-8c）：vnet 常驻网络服务的消费自验——
/// `DNS_QUERY("localhost")` RPC 往返 st==ST_OK 且 addr==[127,0,0,1]（SLIRP
/// 虚拟 DNS 10.0.2.3 → 宿主 /etc/hosts，离线确定无外网依赖）才打（带参
/// 形态防子串混叠——`BLKD ok n=` 同款惯例；状态谓词，无竞速面）。
const DNS_OK: &[u8] = b"DNS ok addr=127.0.0.1\n";

/// DNS 应答帽：120s。worst 路径 = vnet 启动自验尾巴（ARP+ICMP 在 serve()
/// **之前**，早到的请求入队等待——主走查的阻塞 reap 通常已覆盖这段，但
/// 帽不押时序）+ 服务端 DNS 整体帽 20s（vnet `DNS_CAP_NS`——SLIRP 失联
/// 时 ST_TIMEOUT 应答 20s 到点，慢 ≠ 死由本帽兜底）+ 余量。超帽 = 降级行
/// + 标记缺失 = smoke FAIL（请求可能仍在途，**不重发**——v1 无请求序号，
/// blk_rpc 同款纪律）。
const DNS_REPLY_CAP: u64 = 120 * 1_000_000_000;

/// rootfs 相第 20 标记（T-d，`docs/TCP栈设计草案-v1.0.md` §7）：vnet TCP 三 op
/// 服务消费自验——OPEN(18080) → ROUNDTRIP 64B 逐字节对拍 → CLOSE 三步全
/// ST_OK 才打。**与 vnet 自验标记 `TCP ok echo=` 互非子串**（第 4 字符
/// 'S' vs ' '——自验走 `Sess` 直连、本标记走 netdproto RPC 服务链，「栈
/// 服务」口径的区分面）；状态谓词，无竞速面。
const TCPS_OK: &[u8] = b"TCPS ok echo=64\n";

/// TCP 应答帽三档（netd 私有应答通道刀 0b-4 起由单值 120s 拆档；「client 帽 >
/// 服务帽」纪律，逐 op 对照 vnet legacy 臂的服务端相位帽）：OPEN 对握手帽
/// 20s；ROUNDTRIP 对回显帽 60s；CLOSE 对收口循环 60s **加** shutdown 60s——
/// 服务活着只是慢时 ST_TIMEOUT 应答最迟 ~120s 到，原单值 120s 在 CLOSE 档
/// 是零余量（计划稿写的 90s 是负余量）。三档同取 150s：上界由 CLOSE 档定，
/// 分档是把各 op 的服务帽对照显式化。帽到只兜「合法应答不到」的面：vnet
/// 整个挂死，或应答在 vnet 侧被有界发送弃置；活着的 vnet 对每个 op 都在
/// 服务帽内给一条过检应答（OK，或非 OK 的 1B `[st]`——三档同收，见
/// [`tcp_rpc`]），不吃到本帽。超帽 = 降级行 + 标记缺失 = smoke FAIL（不
/// 重发——串行 RPC 队列里可能滞留迟到应答错配下一请求，v1 无请求序号，
/// blk_rpc 同款纪律；滞留的迟到应答留在共享应答队列里，竞速面见
/// [`tcp_selftest`]）。
/// **改帽先算自验最坏墙钟**（两自验在 `_start` 里串行，各帽相加；这段墙钟
/// 顺延 `PS ok` 及其后的 svcmgr 自验）：DNS [`DNS_REPLY_CAP`] 120s + OPEN
/// 150s + ROUNDTRIP 150s + CLOSE 150s = 570s（OPEN 得 Err 改走补发 CLOSE 的
/// 路是 120+150+150 = 420s）；tools/smoke.sh 的 `DEADLINE_ROOTFS` 是 600s 且
/// 自 QEMU 起算——570s 是算术上界，只在「DNS 超时、OPEN 迟到而过、此后
/// vnet 挂死」的叠加退化下逼近，届时标记本就缺失。
const TCPS_OPEN_CAP: u64 = 150 * 1_000_000_000;
const TCPS_RT_CAP: u64 = 150 * 1_000_000_000;
const TCPS_CLOSE_CAP: u64 = 150 * 1_000_000_000;

/// tcp_rpc 一次调用至多收的帧数（0b-4）：不过检的帧弃置续收，收满此数仍无
/// 过检帧即 Err。通道队列深度（内核 chanface `CHAN_DEPTH`）8 的两倍——正常
/// 应答恰 1 帧，迟到应答至多前后各一条；16 帧皆不过检 = 队里的东西不是本
/// 请求的应答族，续收只是空转。
const TCPS_RPC_FRAME_MAX: usize = 16;

/// 宿主回显服务端口（`tools/echod.py` bind 127.0.0.1:18080 定值——SLIRP
/// guest 主动出站 10.0.2.2 同端口转发；vnet tcp.rs `ECHO_PORT` 镜像值）。
const TCPS_ECHO_PORT: u16 = 18080;

/// TCP 回显 pattern（64B，与 vnet tcp.rs `PATTERN` 同串——两端各自内嵌，
/// 改任一侧须同步重验）。
const TCPS_PATTERN: &[u8; 64] =
    b"berryos-tcp-probe-0123456789012345678901234567890123456789abcdef";
const _: () = assert!(TCPS_PATTERN.len() == 64);

/// rootfs 相第 25 标记（C-2a，VM 草案 §C-2a）：uutils core 家族单子验收
/// ——上游 uu_* crate（0.12.0 锁步，MIT）12 命令薄 harness 接入后，
/// mkdir→touch→cp→mv→ls→cat→rm×2→rmdir 九步串行链全过才打（每步 = fs
/// gift 拉起 + 私有 stdout EOF 收齐 + 阻塞 reap 真码 0；ls 加子串断言、
/// cat 加恰空断言）。单消息原子、状态谓词无竞速面；空文件 roundtrip 盖
/// 元数据五 op RPC 全链，分片数据面经 C-2b shell 面验收。
const U1_OK: &[u8; 6] = b"U1 ok\n";

/// U1 单步 EOF 活动帽：60s（app 子同档——RPC 链慢而活着不误杀，每次收包
/// 刷新；真断链 = 帽尽降级 + 标记缺失 = smoke FAIL）。
const U1_EOF_CAP: u64 = 60 * 1_000_000_000;

// rootfs ELF 流式拉起 = `berry_exec::spawn_rootfs_elf`（A-2 迁出：ELF 首窗
// 解析 → 页铺平单 VMO → 段泵送 → 栈+保护页 → env 块交接；签名 SpawnSpec
// 化 + h_rootfs 参数化——语义纪律与契约文档见 berry-exec/src/lib.rs）。

/// hexyl 终验（d-3c，D4 路线①终验）：收齐子 stdout 全量 → 与宿主基准
/// `HEXYL_PLAIN` 逐字节比对 → 全等才打 `HEXYL ok`（smoke rootfs 相标记）。
/// **EOF = libc exit 族的 `send_stdout_eof` 零长消息**（d-3b 写侧约定；Plan B
/// v0.5 起 exit/_exit/abort 真退出 0x33 前必发——EOF 后子进程即退出）——确定性
/// 终点，不赌超时；10s **活动帽**（每次收包刷新）兜底断链/卡死路径
/// （无 EOF → 打可见降级行，标记缺失 = smoke FAIL）。
/// 比对通过后全表回放 console（人类可读面；与稳态矩阵插花无碍——已非
/// 标记）。
/// X-5 起 EOF 等待帽 = [`HEXYL_EOF_CAP`]（180s——demand 逐页往返装载期，
/// 见其注；10s 帽时代 = eager 全幅预拷即完）。
/// GUI 根修第二轮 V-2 同形（简报 S7）：`hp`（子进程句柄，0 = 不等）非 0 时
/// 等 EOF 的同时等子进程 TERMINATED——被内核击杀的子永远不发 EOF（G1.5 不发
/// 通道 EOF、但落 TERMINATED：Process 置 Exited 并唤醒等待者）；TERMINATED
/// 先到而无 EOF 即打 `hexyl: child killed <code>` 后降级继续（`HEXYL ok`
/// 缺席 = 红得可见，启动链不停）。EOF 超帽（子活着却不退出）= 直接 no-EOF
/// 降级，不踢门：hexyl 子是急装子（调用方 force_eager——全幅预拷，没有分
/// 页面），不存在供给停滞；旧的踢门件已整段删除（理由见 `uu_run` 头注）。
fn verify_hexyl(h: Handle, console: Handle, hp: Handle, cap: &mut [u8; 4096]) {
    let mut got = 0usize;
    let mut msg = [0u8; 256];
    let mut eof = false;
    while !eof {
        let mut nb = msg.len();
        let mut nh = 0usize;
        let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
        if s == 0 {
            if nb == 0 {
                eof = true;
            } else {
                if got + nb > cap.len() {
                    let _ = send_retry(console, b"hexyl overflow\n".as_ptr(), 15);
                    return; // 超收 = 输出面已不等，比对无意义
                }
                cap[got..got + nb].copy_from_slice(&msg[..nb]);
                got += nb;
            }
            continue;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        // 空队：阻塞等 READABLE（活动帽，收包刷新——慢而不僵不误杀）；hp 非 0
        // 时同等 TERMINATED（uu_run 同款：正常退出 EOF 先于 TERMINATED——EOF 是
        // 子进程 libc exit 族显式发的零长帧，先入队）。
        let mut widx = 0usize;
        let mut obs = 0u64;
        let wr = if hp != 0 {
            let mut whs = [h, hp];
            let wsigs = [SIGNAL_READABLE, SIGNAL_TERMINATED];
            berry_object_wait_many(whs.as_ptr(), wsigs.as_ptr(), 2, now() + HEXYL_EOF_CAP, &mut widx, &mut obs)
        } else {
            berry_object_wait_one(h, SIGNAL_READABLE, now() + HEXYL_EOF_CAP, &mut obs)
        };
        if wr != 0 {
            // EOF 超帽：急装子没有分页面，不存在供给停滞——不踢门，直接降级
            // （GUI 根修第二轮后半，简报 S7 第二句的裁决：serve 环里不留 0x23）。
            let _ = send_retry(console, b"hexyl: no EOF\n".as_ptr(), 14);
            return; // EOF 永不来 = 子进程断链/卡死（Plan B 起 exit 族必经 EOF——abort 亦先行）——loud 降级
        }
        if widx == 1 {
            // TERMINATED 先到：排干已入队的帧找 EOF（收口面——子已死，溢出
            // 数据丢弃无妨：输出面已不等，比对必败）。
            let mut eof_queued = false;
            loop {
                let mut nb = msg.len();
                let mut nh = 0usize;
                let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
                if s == BERRY_ERR_AGAIN {
                    break;
                }
                if s != 0 {
                    trap();
                }
                if nb == 0 {
                    eof_queued = true;
                    break;
                }
                if got + nb <= cap.len() {
                    cap[got..got + nb].copy_from_slice(&msg[..nb]);
                    got += nb;
                }
            }
            if !eof_queued {
                // 被击杀形：诊断行（携退出码——0x3A 在 TERMINATED 已落后即可查，
                // reap 仍归调用方单点）后降级。`HEXYL ok` 缺失 = 红得可见。
                let mut code: i32 = 0;
                let _ = berry_process_get_exit_code(hp, &mut code);
                let mut line = *b"hexyl: child killed -2147483648\n";
                let head = 20usize; // "hexyl: child killed " 的字节数
                let mut n = head;
                if code < 0 {
                    line[n] = b'-';
                    n += 1;
                }
                n = push_dec(&mut line, n, code.unsigned_abs() as u64);
                line[n] = b'\n';
                send_retry(console, line.as_ptr(), n + 1);
                return;
            }
            eof = true;
        }
    }
    if got == HEXYL_PLAIN.len() && cap[..got] == HEXYL_PLAIN[..got] {
        let _ = send_retry(console, b"HEXYL ok\n".as_ptr(), 9);
        // X-6 观测行（hexyl = demand 面主消费者——clap/fmt 链 ~150-250 页，
        // 装载期末 pg/sw 快照即吞吐判读锚）。
        x6_mark(console);
    } else {
        // 首差诊断行（hex4 两数：got/want 长度；逐字节定位交给离线复盘）
        let mut line = *b"hexyl mismatch got=0000 want=0000\n";
        put_hex4(&mut line[19..23], got);
        put_hex4(&mut line[30..34], HEXYL_PLAIN.len());
        let _ = send_retry(console, line.as_ptr(), line.len());
        return; // 不回放错表（错表 + 回放 = 两个混淆源）
    }
    // 全表回放（12×192B 分片，与稳态矩阵插花无碍——终验已过，纯展示）
    let mut off = 0usize;
    while off < got {
        let n = core::cmp::min(192, got - off);
        // SAFETY: cap 只读视图的分片指针。
        let _ = send_retry(console, unsafe { cap.as_ptr().add(off) }, n);
        off += n;
    }
}

/// 4 位十六进制落字（got/want 诊断行用；值 < 0x10000 由 4KiB 窗保证）。
fn put_hex4(out: &mut [u8], v: usize) {
    for i in 0..4 {
        out[i] = b"0123456789abcdef"[(v >> (4 * (3 - i))) & 0xf];
    }
}

/// 对端回显验收：wait READABLE → recv（-EAGAIN 重等）→ 低 32 位比对。
fn roundtrip(h: Handle, buf: &mut [u8; 8], req: &[u8; 8]) {
    wait(h, SIGNAL_READABLE);
    loop {
        let mut nb = 8usize;
        let mut nh = 0usize;
        let s = berry_channel_recv(h, buf.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        wait(h, SIGNAL_READABLE);
    }
    if buf[..4] != req[..4] {
        trap(); // 回显低 32 位不符（期望 0xE000_0E30）
    }
}

/// 发送（四态分类单源 `classify_send`）：0 入队返 `true`；满 -EBUSY →
/// 短步等 WRITABLE 腾位重试（至 10s 总帽）；**对端 DEAD（-EBADSTATE）返
/// `false`**；其余错码自陷（链断 loud 不变）。
///
/// 通道令牌永生刀（391ba2c6）起 send 对 DEAD 端点不再「成功」（消息滞留
/// 死队列）——照旧「非 BUSY 即 trap」= 对端先死反杀本服务。故返 `false`
/// 交调用方分类处置：console 与标记类 `let _ =` 丢弃；rpc/应答面走各自
/// 既有的 Err/None 降级臂（blk_rpc/fs rpc 口径）；boot 契约臂（echo 两处）
/// 照旧自陷——不得静默。
///
/// 满队等待是短步轮询而不是一次等满帽：对端在等待**中**死掉时，DEAD 不唤醒
/// WRITABLE 等待者（等待面无 PEER_CLOSED 派生位——通道刀自述的 v1 缺口），
/// 一次等满 10s 即走 WTDIE 自陷——子进程先退、launcher 中途崩这类形态会把
/// 本服务整个带走。每 250ms 回头重发一次即得 `PeerGone`（内核判 DEAD 先于
/// 满检）；对端活着不读时总帽与超时自陷语义不变（berry-exec feeder 同款）。
fn send_retry(h: Handle, buf: *const u8, len: usize) -> bool {
    let start = now();
    loop {
        let s = berry_channel_send(h, buf, len, core::ptr::null(), 0);
        match classify_send(s) {
            SendOutcome::Queued => return true,
            SendOutcome::PeerGone => return false, // 对端 DEAD：交调用方处置
            SendOutcome::Fatal(_) => trap(),
            SendOutcome::Busy => {}
        }
        if !busy_wait(h, start) {
            // 总帽已到、对端仍满队不读：链断，WTDIE 自陷（语义同旧）。
            wtdie(h, SIGNAL_WRITABLE, BERRY_ERR_TIMEDOUT);
        }
    }
}

/// 诊断路的 console 端口——[`apptail::DiagPort`] 的 bin 侧实现（GUI 根修第二轮
/// 后半 SX-3）：发送与等待的纯逻辑（不自陷、先非阻塞试发、整次转储共用一份等
/// 待预算）在 lib 的 [`apptail::diag_send_budgeted`]，这里只做系统调用。
struct ConsolePort(Handle);

impl apptail::DiagPort for ConsolePort {
    fn try_send(&mut self, frame: &[u8]) -> apptail::DiagSend {
        match berry_channel_send(self.0, frame.as_ptr(), frame.len(), core::ptr::null(), 0) {
            0 => apptail::DiagSend::Sent,
            BERRY_ERR_BUSY => apptail::DiagSend::Busy,
            _ => apptail::DiagSend::Rejected,
        }
    }
    fn now_ns(&mut self) -> u64 {
        now()
    }
    fn wait_writable(&mut self, deadline: u64) -> bool {
        let mut obs = 0u64;
        berry_object_wait_one(self.0, SIGNAL_WRITABLE, deadline, &mut obs) == 0
    }
}

/// 满队等待（[`send_retry`] 与手写 rpc 发送环共用）：短步轮询到总帽——
/// 短步让环顶的发送码判出对端 DEAD（DEAD 不唤醒 WRITABLE 等待者，一次等
/// 满 10s 即 WTDIE 会把本服务带走）。返回 `true` = 还在帽内，调用方回头
/// 重发，由发送码分诊 DEAD 与 BUSY；返回 `false` = 总帽已到，调用方显式
/// [`wtdie`]（对端活着却不读 = 链断，语义不变）。
///
/// 适用范围：本件是自陷形——步内的非超时错码经 [`wait_step`] 自陷，总帽
/// 到点由调用方 [`wtdie`]，调用点两处都接（现役调用点同形）。要「帽到
/// 点即放弃、不自陷」的面（[`wm_detach_rpc`] 的带帽发送）不用本件，自
/// 带不带自陷的带帽等待。
///
/// 每一步都是超时静默的 [`wait_step`]，末步等到总帽的绝对时刻为止（再起一
/// 个相对 10s 的等待会把 WTDIE 拖到约 20s）——末步到点同样回头重发：对端在
/// 最后一步等待中死掉时，重发得 -EBADSTATE 即走 `PeerGone` 降级，而不是被
/// 等待的超时码当成链断（DEAD 的发现延迟上界因此恒为一步）。`start` = 进环
/// 时刻。
fn busy_wait(h: Handle, start: u64) -> bool {
    let deadline = start.wrapping_add(TIMEOUT_NS);
    let t = now();
    if t >= deadline {
        return false;
    }
    let step = t + SEND_POLL_NS;
    wait_step(h, SIGNAL_WRITABLE, if step >= deadline { deadline } else { step });
    true
}

/// [`send_retry`] 满队轮询的步长。
const SEND_POLL_NS: u64 = 250_000_000;
/// console 发送 = [`send_retry`] 阻塞形态（P5 A-2 起——asm 时代的自旋豁免
/// 撤销）：82fe305 后全场生产者皆阻塞、WRITABLE 唤醒队列公平；自旋者在大半
/// 任务阻塞的稳态下反而被 RR 环相位锁死在填槽序末位（A-2 实踩：console
/// wait_many 恒满足项使其永不入睡、drain 相位钉死 → 自旋的 `SVC ok` 每片只
/// 见满队、结构性饿死）。G-eco-b 的「boot 竞速」前提（自旋友商抢槽）已随
/// 82fe305 全场阻塞化消失。

/// 阻塞等信号（10s 帽；超时/错码自陷——对端断供即链断）。
fn wait(h: Handle, signals: u64) {
    wait_until(h, signals, now() + TIMEOUT_NS);
}

/// 阻塞等信号到绝对时刻（[`wait`] 的带截止形）。超时与错码一律走
/// [`wtdie`] 自陷——要「超时静默、调用方回头重验」的短步轮询用
/// [`wait_step`]。
fn wait_until(h: Handle, signals: u64, deadline: u64) {
    let mut obs = 0u64;
    let s = berry_object_wait_one(h, signals, deadline, &mut obs);
    if s != 0 {
        wtdie(h, signals, s);
    }
}

/// 短步等待（[`busy_wait`] 用）：等到 `deadline`，超时静默返回（调用方
/// 回头重发探活）；其余非零码走 [`wtdie`] 自陷。
fn wait_step(h: Handle, signals: u64, deadline: u64) {
    let mut obs = 0u64;
    let s = berry_object_wait_one(h, signals, deadline, &mut obs);
    if s != 0 && s != BERRY_ERR_TIMEDOUT {
        wtdie(h, signals, s);
    }
}

/// S-6 ③ 临终诊断：自陷前把柄/信号/错码一行单发 console（非阻塞单发，
/// console 本身即断供源时发不出即罢——不递归 send_retry/wait）。定位
/// 「谁断供」用；定谳后此行退役或转常设 low-noise 诊断。
fn wtdie(h: Handle, signals: u64, s: berry_sys::Status) -> ! {
    let c = CONSOLE_H.load(core::sync::atomic::Ordering::Relaxed);
    if c != 0 {
        let mut line = *b"WTDIE h=0x00000000 sig=0x0000 e=0x0000\n";
        put_hex4(&mut line[10..14], (h >> 16) as usize);
        put_hex4(&mut line[14..18], (h & 0xffff) as usize);
        put_hex4(&mut line[25..29], signals as usize);
        put_hex4(&mut line[34..38], s as usize);
        let _ = berry_channel_send(c as Handle, line.as_ptr(), line.len(), core::ptr::null(), 0);
    }
    trap()
}

/// now = clock_read（失败自陷）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        trap();
    }
    t
}

/// P6 A-4：vblk 服务消费自验——512B 确定性 pattern 经服务写 LBA5 → 读回
/// → 逐字节对拍（Err(why) = 降级行素材；Ok 才打标记）。数据面 = VMO 随行
/// 迁移：dup 别名随请求 send（take 走）、本体留本表供读回对拍，driver
/// bounce-buffer 后 close 别名——「能力经消息交付」在数据面的第一用。
fn blk_selftest(blk: Handle) -> Result<(), &'static [u8]> {
    let mut pat = [0u8; SECTOR_SZ];
    for (i, b) in pat.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(31).wrapping_add(7);
    }
    let mut vmo = 0 as Handle;
    if berry_vmo_create(SECTOR_SZ as u64, 0, &mut vmo) != 0 || vmo == 0 {
        return Err(b"blkd vmo");
    }
    let r = blk_stages(blk, vmo, &pat);
    let _ = berry_handle_close(vmo);
    r
}

/// 自验三段：预填 pattern → 写 LBA5 → **VMO 本体置反值 0xA5** → 读 LBA5 →
/// 读回对拍（反值刷本体 = 假绿防线的主位：服务 Read 臂若回 ST_OK 而未回
/// 填别名，读回的是写段残留的 pattern 旧值——先把本体刷成反值才能显形；
/// got 栈缓冲预置 0xA5 只是纵深，成功读回必然全量覆写它）。
fn blk_stages(blk: Handle, vmo: Handle, pat: &[u8; SECTOR_SZ]) -> Result<(), &'static [u8]> {
    if berry_vmo_commit(vmo, 0, BLKD_COMMIT_LEN) != 0
        || berry_vmo_write(vmo, pat.as_ptr(), 0, SECTOR_SZ) != 0
    {
        return Err(b"blkd stage");
    }
    match blk_rpc(blk, OP_WRITE, BLKD_TEST_LBA, vmo) {
        Ok(ST_OK) => {}
        _ => return Err(b"blkd write"),
    }
    // 假绿防线（对抗审查实抓：原防线错位在会被全量覆写的 got 栈缓冲上）
    // ——严格串行 RPC 下此刻写段已毕（driver 早已从别名读走 pattern），
    // 刷本体不扰落盘数据。
    let inv = [0xA5u8; SECTOR_SZ];
    if berry_vmo_write(vmo, inv.as_ptr(), 0, SECTOR_SZ) != 0 {
        return Err(b"blkd stage");
    }
    match blk_rpc(blk, OP_READ, BLKD_TEST_LBA, vmo) {
        Ok(ST_OK) => {}
        _ => return Err(b"blkd read"),
    }
    let mut got = [0xA5u8; SECTOR_SZ];
    if berry_vmo_read(vmo, got.as_mut_ptr(), 0, SECTOR_SZ) != 0 {
        return Err(b"blkd verify");
    }
    if got != *pat {
        return Err(b"blkd cmp");
    }
    Ok(())
}

/// 生产形的只读探针（开机双模式 §9、任务书 V5——「BLKD ok 改只读探针，生产形
/// 不写用户盘」）：VMO 本体先刷反值 0xA5 → 经服务 OP_READ **LBA0**（justfile/
/// smoke 落盘印章扇区——vblk 自己的 ① 读也在这一扇区，只读对分区盘无害）→
/// 读回 VMO 本体。过门判据 = 应答 ST_OK ∧ 本体已**不再全反值**（服务答 OK 却没
/// 回填别名 = 应答链假绿，`blk_stages` 的反值防线同位）；不比对盘上内容（印章
/// 只属 smoke 盘，生产数据盘 LBA0 是文件系统头——探针验的是应答链不是盘面）。
/// 一律不发 OP_WRITE。栈面与 `blk_stages` 同量级（两枚 512B 栈数组）。
fn blk_probe(blk: Handle) -> Result<(), &'static [u8]> {
    let mut vmo = 0 as Handle;
    if berry_vmo_create(SECTOR_SZ as u64, 0, &mut vmo) != 0 || vmo == 0 {
        return Err(b"blkd vmo");
    }
    let r = blk_probe_stage(blk, vmo);
    let _ = berry_handle_close(vmo);
    r
}

/// 探针一段：commit → 刷反值 → OP_READ LBA0 → 读回验「非全反值」。
fn blk_probe_stage(blk: Handle, vmo: Handle) -> Result<(), &'static [u8]> {
    if berry_vmo_commit(vmo, 0, BLKD_COMMIT_LEN) != 0 {
        return Err(b"blkd stage");
    }
    let inv = [0xA5u8; SECTOR_SZ];
    if berry_vmo_write(vmo, inv.as_ptr(), 0, SECTOR_SZ) != 0 {
        return Err(b"blkd stage");
    }
    svcmgr::block_probe::probe_reply(blk_rpc(blk, OP_READ, BLKD_PROBE_LBA, vmo))?;
    let mut got = [0xA5u8; SECTOR_SZ];
    if berry_vmo_read(vmo, got.as_mut_ptr(), 0, SECTOR_SZ) != 0 {
        return Err(b"blkd verify");
    }
    if got == inv {
        return Err(b"blkd cmp");
    }
    Ok(())
}

/// 严格串行 RPC（一请求一应答，`berry-blkproto` 约定）：dup VMO 别名随请求
/// send（EBUSY → wait WRITABLE 重试；take 只发生在成功路径——EBUSY 时别名
/// 未被取走，可原值重发）→ 60s 应答帽 wait READABLE → recv 恰 1B 解析。
/// 应答帽超时/错码 → Err（请求可能仍在途，**不重发**——重发 = 重复写）。
fn blk_rpc(h: Handle, op: u8, sector: u64, vmo: Handle) -> Result<u8, svcmgr::block_probe::RpcFailure> {
    use svcmgr::block_probe::{reply_wait, RpcFailure};
    let mut req = [0u8; 16];
    let n = match encode_request(&mut req, op, sector) {
        Some(n) => n,
        None => return Err(RpcFailure::Transport),
    };
    let mut dup = 0 as Handle;
    if berry_handle_duplicate(vmo, RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, &mut dup) != 0 {
        return Err(RpcFailure::Transport);
    }
    let hs = [dup];
    let start = now(); // 进环时刻：满队等待的总帽锚点（busy_wait）
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, hs.as_ptr(), 1);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            // 非 EBUSY 失败：别名未被 take——显式回收防表槽泄漏。
            let _ = berry_handle_close(dup);
            return Err(RpcFailure::Transport);
        }
        if !busy_wait(h, start) {
            wtdie(h, SIGNAL_WRITABLE, BERRY_ERR_TIMEDOUT);
        }
    }
    // 应答帽 60s（vblk 启动自验在服务循环前——boot 在途可达数秒；普通
    // wait 是 10s，这里宽帽）。
    let mut obs = 0u64;
    reply_wait(berry_object_wait_one(h, SIGNAL_READABLE, now() + BLKD_REPLY_CAP, &mut obs))?;
    let mut rep = [0u8; 8];
    let mut nb = rep.len();
    let mut nh = 0usize;
    if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh) != 0 {
        return Err(RpcFailure::Transport);
    }
    svcmgr::block_probe::decode_reply(&rep, nb)
}

/// wm 订阅代发 RPC（wm 订阅私有通道刀——blk_rpc 先例形态）：4B
/// WM_SUBSCRIBE 请求 send（EBUSY → wait WRITABLE 重试；wm 域 op 零随行
/// handle 合同）→ 60s 应答帽 wait READABLE（BLKD_REPLY_CAP 同值——wmd 子
/// 未进 serve 循环的迟到 ack 由帽覆盖，TCG 慢靴裕量）→ recv 开 handle
/// 出参窗。ack 合同 = 恰 1B ST_OK + 恰 1 handle（订阅者事件通道 cli 端）
/// → Ok(cli)；其余一切面（发送败/帽到/非 OK ack/畸形）→ Err——畸形面
/// 随行 handle 全收口丢弃（ps 自验先例）。recv 窗按 ABI 满额（256B/8
/// 枚 = CHAN_MSG_MAX/CHAN_HND_MAX）：任何帧形态必被整体消费，零「窗小
/// 回滚滞队」毒化后续读者（gfxdemo）面。
fn wm_subscribe_rpc(h: Handle) -> Result<Handle, ()> {
    let mut req = [0u8; 4];
    let n = gp::encode_wm_subscribe_req(&mut req);
    let start = now(); // 进环时刻：满队等待的总帽锚点（busy_wait）
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, core::ptr::null(), 0);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            // 非 EBUSY 失败（请求未入队）——Err（wmd 未见请求，零订阅侧残留）。
            return Err(());
        }
        if !busy_wait(h, start) {
            wtdie(h, SIGNAL_WRITABLE, BERRY_ERR_TIMEDOUT);
        }
    }
    let mut obs = 0u64;
    if berry_object_wait_one(h, SIGNAL_READABLE, now() + BLKD_REPLY_CAP, &mut obs) != 0 {
        return Err(());
    }
    let mut rep = [0u8; 256];
    let mut rh = [0 as Handle; 8];
    let mut nb = rep.len();
    let mut nh = rh.len();
    if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, rh.as_mut_ptr(), &mut nh) != 0 {
        return Err(());
    }
    if nb == 1 && rep[0] == gp::ST_OK && nh == 1 {
        return Ok(rh[0]);
    }
    for i in 0..nh {
        let _ = berry_handle_close(rh[i]);
    }
    Err(())
}

/// wm 订阅代发投递（wm 订阅私有通道刀的代发块整段提取——B1 起 boot wmd
/// arm 与 guifbd 监督重启共用形，`wmd_spawn` 共用芯同款纪律）：源 =
/// WMD_CLI_DUP 常驻源现 dup（四权——常驻 dup 源惯用掩码）→
/// [`wm_subscribe_rpc`] → 订阅者事件通道 cli 端经 guifbd 交接对（fx 写端
/// `fx_a`）随 'm' 投递（1B + 恰 1 handle；EBUSY → wait WRITABLE 重试；
/// 随行权面现场核——内核 channel 两端恒授全权，直接可发）。全失败面
/// （dup 败/RPC 败/投递败）= loud 一行 `wmsub: sub fail`——除满队总帽
/// 与等待错码外零 trap：两处发送环（[`wm_subscribe_rpc`] 的发送与本
/// 函数的投递）满队到 [`busy_wait`] 总帽即 [`wtdie`] 自陷，等待面的非
/// 超时错码经 [`wait_step`] 同样自陷（对端活着却不读 = 链断）；其余面
/// （dup 败、发送错码、应答帽到点）只 loud 不 trap。guifbd 侧
/// AwaitHandle 帽（> RPC 60s 帽 + 余量——「guifbd 禁用恒晚于 svcmgr
/// 放弃」钉）自落 Disabled 缺省安全，WMSUB 门缺失交 smoke 兜底。
/// 提取面唯一形差：dup 败 boot 原路 trap，并入 loud（监督重启路「监督
/// 面自身永不自杀」纪律收窄 boot 面——dup 败 = 表异常 loud 即可见）。
/// Err 路迟到 ack 收割随件（在途 SUBSCRIBE 驻 wmd 队列不可撤，不收即
/// 毒化下一个 wm 客户端首应答）：等 {sub READABLE, wmd hp TERMINATED}
/// 二帽 60s，READABLE 即全窗收丢弃（随行 handle 全 close 收口）。
/// `fx_a`==0（guifbd 未起/交接失败面）或 WMD_CLI_DUP==0（wmd 未起）=
/// 守卫静默跳过（boot 原守卫语义保形）。返回 true = 'm' 投递帧已被 guifbd
/// 接走（切片 4.3：可验证的订阅投递——start 事务把结果登记进账本）。
fn wm_subscribe_deliver(console: Handle, fx_a: Handle) -> bool {
    let src = WMD_CLI_DUP.load(Ordering::Relaxed);
    if src == 0 || fx_a == 0 {
        return false;
    }
    let mut sub_dup: Handle = 0;
    if berry_handle_duplicate(src, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE, &mut sub_dup) != 0 {
        let m = b"wmsub: sub fail\n";
        let _ = send_retry(console, m.as_ptr(), m.len());
        return false;
    }
    // 收割臂并等源：wmd hp 现值（boot 调用点 WMD_CHILD store 先于本调用
    // ——与原局部 wmd_hp 等价；None = wmd 已收口，孤儿物理不可能再产生，
    // 收割臂整体跳过）。
    let wmd_hp = match unsafe { &*core::ptr::addr_of!(WMD_CHILD) } {
        Some(c) => c.hp,
        None => 0,
    };
    let mut loud = false;
    let mut delivered = false;
    match wm_subscribe_rpc(sub_dup) {
        Ok(sub_cli) => {
            // 投递帧 = 1B 'm' + 随行恰 1 handle（EBUSY → wait WRITABLE
            // 重试，blk_rpc 形）。
            let tag = b"m";
            let hs = [sub_cli];
            let start = now(); // 进环时刻：满队等待的总帽锚点（busy_wait）
            loop {
                let s = berry_channel_send(fx_a, tag.as_ptr(), tag.len(), hs.as_ptr(), 1);
                if s == 0 {
                    delivered = true;
                    break;
                }
                if s != BERRY_ERR_BUSY {
                    break;
                }
                if !busy_wait(fx_a, start) {
                    wtdie(fx_a, SIGNAL_WRITABLE, BERRY_ERR_TIMEDOUT);
                }
            }
            if !delivered {
                // 未被 take（EBUSY 让位/错码）——收口防表槽泄漏（wmd 侧
                // 订阅关系随 srv 端长存，广播对满队即丢无害）。
                let _ = berry_handle_close(sub_cli);
                loud = true;
            }
        }
        Err(()) => {
            loud = true;
            if wmd_hp != 0 {
                // 迟到 ack 收割（对抗审查 CONFIRMED 面）：二帽 60s——收割
                // 窗后残余面收窄至 120s 连续停顿角（TCG 极端形态，挂账
                // 即档）。
                let hs = [sub_dup, wmd_hp];
                let sigs = [SIGNAL_READABLE, SIGNAL_TERMINATED];
                let reap_by = now() + BLKD_REPLY_CAP;
                loop {
                    let mut idx = 0usize;
                    let mut obs = 0u64;
                    if berry_object_wait_many(
                        hs.as_ptr(),
                        sigs.as_ptr(),
                        2,
                        reap_by,
                        &mut idx,
                        &mut obs,
                    ) != 0
                    {
                        break; // 二帽到——残余面收窄挂账
                    }
                    if idx == 1 {
                        break; // wmd 已死——孤儿不可再产生
                    }
                    let mut rep = [0u8; 256];
                    let mut rh = [0 as Handle; 8];
                    let mut nb = rep.len();
                    let mut nh = rh.len();
                    if berry_channel_recv(sub_dup, rep.as_mut_ptr(), &mut nb, rh.as_mut_ptr(), &mut nh) != 0 {
                        break;
                    }
                    // 随行 handle 全收口丢弃（畸形/迟到 ack 的 gift 订阅
                    // 端一并防泄漏——ps 自验先例）。
                    for i in 0..nh {
                        let _ = berry_handle_close(rh[i]);
                    }
                }
            }
        }
    }
    if loud {
        let m = b"wmsub: sub fail\n";
        let _ = send_retry(console, m.as_ptr(), m.len());
    }
    // sub_dup 使命毕收口（wm 端点对象经 WMD_CLI_DUP 常驻源保活；关失败
    // = 系统级异常面，一次性泄漏 1 槽可忍，失败路零 trap 纪律优先）。
    let _ = berry_handle_close(sub_dup);
    delivered
}

/// wm attach RPC（per-app wm 通道化 K1 §1.3——wm_subscribe_rpc 近亲，对拍
/// 见 I1 契约）：控制端 `h`（WMD_CLI_DUP 现 dup 临时端）发 [`gp::OP_WM_ATTACH_ROLE`]
/// 恰 2B `[0x6B][role]` + 随行恰 1 [srv]（EBUSY → wait WRITABLE 重试；srv 持
/// TRANSFER——channel_pair 产端全权，直接可发）→ **ack 不在控制端收——在配套
/// cli 端收**（双向验证的物理载体：wmd 应答走随行迁入的新通道，svcmgr 在 cli
/// 收到 = 该通道两端已通）→ 恰 4B ST_OK + session u16 + 恰 1 handle（wmd
/// 自持 srv 端的 TRANSFER 别名）→ `Ok((别名 id, 会话号))`——别名柄仅 TRANSFER
/// 权（持有/记值/关闭之外无消费面），本函数内即关（id 值已取回）；会话号
/// 是 wmd 签发的寻址键（跨进程 handle 值不互通——同 id SPAWN 的前台化
/// 查询 [`app_session_rpc`] 以它寻址，GUI 根修契约 C3）。`role` = 桌面壳
/// （启动器装配）或普通应用——桌面壳名下窗在窗表里带桌面旗标。其余一切面
/// （发送败/60s 帽到/非 OK ack/畸形）→ Err，随行 handle 全量收口丢弃（畸形面）。
/// recv 窗按 ABI 满额（wm_subscribe_rpc 同款——零「窗小回滚滞队」面）。
/// srv 所有权契约：发送败路本函数内 close（未被 take）；发送成功即随帧
/// take 迁出（wmd 侧对 ST_FULL/畸形拒收面自行 close 随行）——**两态返回
/// 后调用方对 srv 零收口义务**；未达本函数的调用方自建失败路自收。
/// `$appdata` 沙箱派生 RPC：向 fsmgr 请求为 `app_id` 派生限域 `/DATA/<APP_ID>/` 的专属 fs 通道。
/// 返回私端点与原始 fork_txid；后者只用于后续 RELEASE_SANDBOX 的精确代数匹配。
fn fs_fork_sandbox_rpc(fs_a: Handle, app_id: &[u8]) -> Option<(Handle, u32)> {
    let (rep_a, rep_b) = channel_pair_try()?;
    let (sb_a, sb_b) = match channel_pair_try() {
        Some(p) => p,
        None => {
            let _ = berry_handle_close(rep_a);
            let _ = berry_handle_close(rep_b);
            return None;
        }
    };
    let fork_txid = next_fs_sandbox_txid();
    let mut req = [0u8; 40];
    let n = match fsp::encode_fork_sandbox(&mut req, fork_txid, app_id) {
        Some(n) => n,
        None => {
            for h in [rep_a, rep_b, sb_a, sb_b] {
                let _ = berry_handle_close(h);
            }
            return None;
        }
    };
    let hs = [rep_b, sb_b];
    let start = now();
    loop {
        let s = berry_channel_send(fs_a, req.as_ptr(), n, hs.as_ptr(), 2);
        if s == 0 {
            break;
        }
        // 未发送成功时四柄都还在本表；超时同样退回上层回收已建 VMO。
        if s != BERRY_ERR_BUSY || !busy_wait(fs_a, start) {
            for h in [rep_a, rep_b, sb_a, sb_b] {
                let _ = berry_handle_close(h);
            }
            return None;
        }
    }
    let mut obs = 0u64;
    if berry_object_wait_one(rep_a, SIGNAL_READABLE, now() + BLKD_REPLY_CAP, &mut obs) != 0 {
        let _ = berry_handle_close(rep_a);
        let _ = berry_handle_close(sb_a);
        // The fork frame may already be queued at fsmgr even though its ACK
        // timed out.  Compensate by generation, otherwise a lost ACK leaks a
        // live endpoint and eventually consumes all 12 admission slots.
        let _ = fs_release_sandbox_rpc(fork_txid);
        return None;
    }
    let mut rep = [0u8; 32];
    let mut nb = rep.len();
    let mut nh = 0usize;
    let r = berry_channel_recv(rep_a, rep.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
    let _ = berry_handle_close(rep_a);
    if r == 0 && nb == fsp::HDR && rep[0] == fsp::ST_OK && fsp::hdr_txid(&rep[..nb]) == Some(fork_txid) {
        Some((sb_a, fork_txid))
    } else {
        let _ = berry_handle_close(sb_a);
        // A malformed/non-OK ACK still means the fork may have committed.
        // Release the exact generation before reporting gift preparation
        // failure to app_launch.
        let _ = fs_release_sandbox_rpc(fork_txid);
        None
    }
}

/// Release one sandbox generation through the supervisor-only control end.
/// The endpoint is invalidated by fsmgr before its acknowledgement is sent;
/// a bounded retry makes a lost ACK harmless (the second response is ST_NOENT
/// for an already-released generation). No signal or polling path is involved.
fn fs_release_sandbox_rpc(fork_txid: u32) -> bool {
    if fork_txid == 0 {
        return true;
    }
    let control = FS_CONTROL.load(Ordering::Relaxed);
    if control == 0 {
        return false;
    }
    for _ in 0..2 {
        let Some((rep_a, rep_b)) = channel_pair_try() else { continue };
        let request_txid = next_fs_sandbox_txid();
        let mut req = [0u8; fsp::HDR + 4];
        let Some(n) = fsp::encode_release_sandbox(&mut req, request_txid, fork_txid) else {
            let _ = berry_handle_close(rep_a);
            let _ = berry_handle_close(rep_b);
            continue;
        };
        let hs = [rep_b];
        let start = now();
        let sent = loop {
            let s = berry_channel_send(control, req.as_ptr(), n, hs.as_ptr(), 1);
            if s == 0 {
                break true;
            }
            if s != BERRY_ERR_BUSY || !busy_wait(control, start) {
                break false;
            }
        };
        if !sent {
            let _ = berry_handle_close(rep_a);
            let _ = berry_handle_close(rep_b);
            continue;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(rep_a, SIGNAL_READABLE, now() + BLKD_REPLY_CAP, &mut obs) != 0 {
            let _ = berry_handle_close(rep_a);
            continue;
        }
        let mut rep = [0u8; fsp::HDR];
        let mut nb = rep.len();
        let mut nh = 0usize;
        let got = berry_channel_recv(rep_a, rep.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
        let _ = berry_handle_close(rep_a);
        if got == 0
            && nh == 0
            && nb == fsp::HDR
            && fsp::hdr_txid(&rep[..nb]) == Some(request_txid)
            && (rep[0] == fsp::ST_OK || rep[0] == fsp::ST_NOENT)
        {
            return true;
        }
    }
    false
}

fn wm_attach_rpc(h: Handle, srv: Handle, cli: Handle, role: u8) -> Result<(u32, u16), ()> {
    let mut req = [0u8; gp::WM_ATTACH_ROLE_REQ_LEN];
    let n = match gp::encode_wm_attach_role_req(&mut req, role) {
        Some(n) => n,
        None => {
            // 角色野值（调用方编程错）：srv 未被 take——显式回收后拒。
            let _ = berry_handle_close(srv);
            return Err(());
        }
    };
    let hs = [srv];
    let start = now(); // 进环时刻：满队等待的总帽锚点（busy_wait）
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, hs.as_ptr(), 1);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            // 非 EBUSY 失败：srv 未被 take——显式回收防表槽泄漏（blk_rpc 同款）。
            let _ = berry_handle_close(srv);
            return Err(());
        }
        if !busy_wait(h, start) {
            wtdie(h, SIGNAL_WRITABLE, BERRY_ERR_TIMEDOUT);
        }
    }
    // 发送成功：srv 已随帧 take（wmd 侧自处）——本表零收口面。
    // ack 在新通道 cli 端收（60s 帽——BLKD_REPLY_CAP 同值，TCG 慢靴裕量）。
    let mut obs = 0u64;
    if berry_object_wait_one(cli, SIGNAL_READABLE, now() + BLKD_REPLY_CAP, &mut obs) != 0 {
        return Err(());
    }
    let mut rep = [0u8; 256];
    let mut rh = [0 as Handle; 8];
    let mut nb = rep.len();
    let mut nh = rh.len();
    if berry_channel_recv(cli, rep.as_mut_ptr(), &mut nb, rh.as_mut_ptr(), &mut nh) != 0 {
        return Err(());
    }
    if nh == 1 {
        match gp::parse_wm_attach_role_rep(&rep[..nb]) {
            Some(Ok(sid)) => {
                let id = rh[0];
                let _ = berry_handle_close(rh[0]);
                return Ok((id, sid));
            }
            _ => {}
        }
    }
    for i in 0..nh {
        let _ = berry_handle_close(rh[i]);
    }
    Err(())
}

/// wm DETACH 应答帽：10s。wmd 健康时 serve 轮询 ms 级回（帧落 apps 通道
/// 队列即 READABLE 唤醒）；wmd 中继楔死面（RELAY_CAP_NS 300s 量级）本帽
/// 到点放弃 = 既定安全向（wmd 槽残留，帽 8 打满后新 attach ST_FULL，wmd
/// 重启重置）。tomb 生命周期帽（RESUME 5s/PAUSE 10s）同量级——监督路径
/// 的伙伴服务 RPC 不用 60s 族长帽（失败一次不阻 reap 的字面配套）。
const WM_DETACH_CAP_NS: u64 = 10 * 1_000_000_000;

/// wm detach RPC（per-app 注销 K1 §1.3——R4「注销帧走 app 通道自身」形，
/// I1 内核真相裁定的推荐路）：在 attach 时自留的 cli 端 dup 上发 5B
/// [0x6A][u32=0] → 帧落 wmd srv 队列 → wmd 轮询段以**到达通道**命中摘除
/// （内核 handle 表按进程私有、跨进程迁移必重编号——u32 精确命中只在同
/// 命名空间成立）。u32 域恒 0 的裁定（I1 契约「任意值」的行使）：wmd 双
/// 路寻位中 u32 臂先于到达通道臂——真机上 echo 本地 id 与 wmd 表项值是
/// 两套进程私有编码，**偶发同值即误摘他人通道**（跨进程 handle 编码低槽
/// 位高度重叠）；0 = 内核永不签发的非法值（全仓 0=缺席哨兵的同一不变
/// 式），恒零命中 = u32 臂结构性失活、寻址确定性落到达通道——「寻址零
/// id 算术」的字面兑现。→ ST_OK 回该通道（本 dup 收）。发送前先非阻塞
/// drain 清死 app 未消费的陈旧应答——双目的：应答信号去歧（误读只影响
/// 返回值，**摘除本身由 wmd 帧序保证与应答无关**）+ 腾出 cli 队列空间
/// 解 wmd 对死通道满队阻塞的 send 面（在途应答复活 wmd 轮询，DETACH
/// 随后被处理）。返 true = 收到 ST_OK；send/帽到/错码/非 OK → false
///（调用方 loud 一次，wmd 侧残留 = v1 安全向）。
fn wm_detach_rpc(h: Handle) -> bool {
    // drain：满额窗（随行全量 close 丢弃——token 卫生）直到空队。
    let mut msg = [0u8; 256];
    let mut hh = [0 as Handle; 8];
    loop {
        let mut nb = msg.len();
        let mut nh = hh.len();
        let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if s == BERRY_ERR_AGAIN {
            break;
        }
        if s != 0 {
            return false;
        }
        for k in 0..nh {
            let _ = berry_handle_close(hh[k]);
        }
    }
    let mut req = [0u8; gp::WM_DETACH_REQ_LEN];
    let n = gp::encode_wm_detach_req(&mut req, 0);
    // 带帽发送（对抗审查 CONFIRMED）：死亡 app 的 srv 队列可留 ≤8 条未
    // 应答请求（CHAN_DEPTH 满）——send_retry 的 EBUSY→wait 自陷形在 wmd
    // 楔死/不腾位时拖死本进程；坏客户端不杀 svcmgr，满队 10s 未腾位即
    // 放弃（与应答帽同语义的 false 面）。
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, core::ptr::null(), 0);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            return false;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_WRITABLE, now() + WM_DETACH_CAP_NS, &mut obs) != 0 {
            return false;
        }
    }
    let mut obs = 0u64;
    if berry_object_wait_one(h, SIGNAL_READABLE, now() + WM_DETACH_CAP_NS, &mut obs) != 0 {
        return false;
    }
    let mut rep = [0u8; 16];
    let mut rh = [0 as Handle; 8];
    let mut nb = rep.len();
    let mut nh = rh.len();
    if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, rh.as_mut_ptr(), &mut nh) != 0 {
        return false;
    }
    for i in 0..nh {
        let _ = berry_handle_close(rh[i]);
    }
    nb == 1 && rep[0] == gp::ST_OK
}

/// 同 id 已活判据的前台化查询（GUI 根修契约 C3——重开=聚焦刀的换轨：
/// 旧判据「全表可见 APP 层窗 ≥ 2」靠数数，八个现役应用不建窗时恒假）。
/// 判据按「这个应用自己的窗」：`sid` = 拉起时 wmd 签发的会话号（attach ack
/// 携带）→ [`wm_ctl_rpc`] 发 OP_WM_SESSION(SHOW) → wmd 把该会话最上一枚
/// 自有窗露出来（隐藏则取消隐藏 + 接焦——v1 单可见：当时在前的应用窗随之
/// 收起）并回 `(n_wins, n_vis)`。返 true = 窗可见（已在前台或刚被露出）→
/// 调用方走 `alive` 不回收不重拉；false = 该会话名下无窗（没建窗就 park、
/// 窗被返回键/主页键销掉、表查失败面）或 wmd 未起——维持回收再开现状路
/// （无窗可露，聚焦无目标；查询失败零新行为面）。转发点在文件尾
/// （[`app_spawn_alive_gate`]——批3 二分工程解的位置约束）。
fn app_session_shown(sid: u16) -> bool {
    app_session_rpc(sid, gp::WM_SESSION_SHOW).map_or(false, |(_, n_vis)| n_vis > 0)
}

/// 会话可见性只查（驱逐选老用——前台应用不得被踢）：`sid` 名下有可见窗
/// = 前台。查询失败面 false（与 LRU 选老合流：前台应用恒是最近使用的那
/// 枚，last_touch 序兜底）。
fn app_session_visible(sid: u16) -> bool {
    sid != 0 && app_session_rpc(sid, gp::WM_SESSION_QUERY).map_or(false, |(_, n_vis)| n_vis > 0)
}

/// OP_WM_SESSION 的 RPC 半程：控制端临时 dup（WMD_CLI_DUP 现源——
/// wm_subscribe / wm_attach 同面；svcmgr 单线程独占，控制通道 cli 侧 FIFO
/// 无第二读者，应答互截禁例结构性不达）→ [`wm_ctl_rpc`] → `Ok((n_wins,
/// n_vis))`；会话号不认识（DETACH 后/从未签发）与其余失败面 = Err。
fn app_session_rpc(sid: u16, act: u8) -> Result<(u8, u8), ()> {
    let src = WMD_CLI_DUP.load(Ordering::Relaxed);
    if src == 0 {
        return Err(()); // wmd 未起（rootfs 相）——窗面恒缺席
    }
    let mut ctl: Handle = 0;
    if berry_handle_duplicate(src, RIGHT_SEND | RIGHT_RECV, &mut ctl) != 0 || ctl == 0 {
        return Err(());
    }
    let r = wm_ctl_rpc(ctl, sid, act);
    // 用毕即关（sub_dup 先例；关失败 = 一次性 1 槽泄漏可忍，零 trap 纪律）。
    let _ = berry_handle_close(ctl);
    r
}

/// 控制通道会话 RPC（临时 dup 已就位）：预排液 → 带帽发送 → 带帽等应答 →
/// 满额窗收 → 三态解析。帽复用 `WM_DETACH_CAP_NS`（10s——同值同理由：伙伴
/// 服务 RPC 不用 60s 族长帽，失败一次不阻回收决策；wmd 健康 = serve 轮询
/// ms 级回）。预排液先行 = 应答判读即本函数全部语义，上一轮帽到滞留控制通
/// 道 cli 侧的陈旧应答必须先清（wm_detach_rpc 同款；随行 handle 全量收口
/// 丢弃）。会话在册回 4B `(n_wins, n_vis)`；ST_NOENT（会话号不认识）与其余
/// 非 OK 1B、畸形、发送败、帽到 → Err。
fn wm_ctl_rpc(h: Handle, sid: u16, act: u8) -> Result<(u8, u8), ()> {
    let mut msg = [0u8; 256];
    let mut hh = [0 as Handle; 8];
    loop {
        let mut nb = msg.len();
        let mut nh = hh.len();
        let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if s == BERRY_ERR_AGAIN {
            break;
        }
        if s != 0 {
            return Err(());
        }
        for k in 0..nh {
            let _ = berry_handle_close(hh[k]);
        }
    }
    let mut req = [0u8; gp::WM_SESSION_REQ_LEN];
    let n = match gp::encode_wm_session_req(&mut req, sid, act) {
        Some(n) => n,
        None => return Err(()),
    };
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, core::ptr::null_mut(), 0);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            return Err(());
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_WRITABLE, now() + WM_DETACH_CAP_NS, &mut obs) != 0 {
            return Err(());
        }
    }
    let mut obs = 0u64;
    if berry_object_wait_one(h, SIGNAL_READABLE, now() + WM_DETACH_CAP_NS, &mut obs) != 0 {
        return Err(()); // 帽到（wmd 楔死形）——本帧成陈旧帧，归下轮预排液清
    }
    let mut rep = [0u8; 256];
    let mut rh = [0 as Handle; 8];
    let mut nb = rep.len();
    let mut nh = rh.len();
    if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, rh.as_mut_ptr(), &mut nh) != 0 {
        return Err(());
    }
    for i in 0..nh {
        let _ = berry_handle_close(rh[i]);
    }
    match gp::parse_wm_session_rep(&rep[..nb]) {
        Some(Ok(v)) => Ok(v),
        _ => Err(()),
    }
}

/// eco 降级行（run_rootfs_child 内 `eco_skip` 闭包的独立 fn 版——A-8c 的
/// DNS 自验在 `_start` 语境（闭包作用域外）消费，形态逐字同源）。
fn eco_line(console: Handle, why: &[u8]) {
    let mut line = [0u8; 24];
    line[..4].copy_from_slice(b"eco:");
    line[4] = b' ';
    let n = 5 + why.len();
    line[5..n].copy_from_slice(why);
    line[n] = b'\n';
    let _ = send_retry(console, line.as_ptr(), n + 1);
}

/// The preload gate's positive evidence is longer than the compact eco-line
/// reason budget; keep it bounded in its own fixed buffer.
fn eco_gui_preload_skip(console: Handle) {
    let text = b"eco: gui preload skipped (no screen)\n";
    let _ = send_retry(console, text.as_ptr(), text.len());
}

/// app 降级行 `eco: app <id> <why>`——与 eco_skip/eco_line 分立：那两窗
/// 24B 装不下带 id 的形态，本行独立 64B 窗（最大 9+24+1+24+1 = 59）。
/// id ≤ ID_MAX=24（收集臂执法）、why ≤ 24B（现役理由全 ASCII 短语 +
/// `reason_str()` 截断契约 ≤24B）——min 双防御 = eco 面永不 panic。
fn eco_app(console: Handle, id: &[u8], why: &[u8]) {
    let mut line = [0u8; 64];
    line[..9].copy_from_slice(b"eco: app ");
    let mut n = 9;
    let id = &id[..id.len().min(24)];
    line[n..n + id.len()].copy_from_slice(id);
    n += id.len();
    line[n] = b' ';
    n += 1;
    let why = &why[..why.len().min(24)];
    line[n..n + why.len()].copy_from_slice(why);
    n += why.len();
    line[n] = b'\n';
    let _ = send_retry(console, line.as_ptr(), n + 1);
}

/// 裁决 B（波 4 W4-RECON §1.7 铁律）：boot 批对 [ui] app「入册不拉起」
/// 的可见记账行（正常路径非降级——eco 族是坏消息面，本行独走小写
/// `app ` 前缀与 appdemo 自证行同族）。与 `app APPDEMO up` 互非子串
///（`gui deferred` 中段不可混叠）、无 " ok" 形不与标记面相撞。
fn app_gui_deferred(console: Handle, id: &[u8]) {
    let mut line = [0u8; 64];
    line[..4].copy_from_slice(b"app ");
    let mut n = 4;
    let id = &id[..id.len().min(24)];
    line[n..n + id.len()].copy_from_slice(id);
    n += id.len();
    line[n..n + 13].copy_from_slice(b" gui deferred");
    n += 13;
    line[n] = b'\n';
    let _ = send_retry(console, line.as_ptr(), n + 1);
}

// ---- cbox 刀 2（`.agents/plans/cbox/design.md`）：黑匣子排液落账面 ----
// 纯核（快照解码/行编解码/合并轮转/boot 续号）单源在 berry-cbox；本段 =
// 会话编排：排液 → 读账本 → boot id → 合并去重 → 分片 PUT staging +
// TRUNC 收口 → 读回对拍。落账窗（fs 私有应答通道刀之后：应答各走各的
// 通道、写事务一次只许一个——下面的窗口不再是应答安全的前提，保留为
// 账本写者不交叠的编排；「唯一活跃客户」是当年的立规理由）：
// - battery：fsmgr Ok 后、launcher 前的机械唯一 client 窗（fs 端点集刚建，
//   vnet 已起〔F122 前移臂〕但零 fs 端持有，launcher/app 未起——机制性
//   排除交叠，非时序赌目）；
// - 死亡面：门控「死者是最后一个活 app」（表空 = 无并发 fs client；
//   launcher 在 app 相位结构上不写 fs——layout RMW 只在 init）；
// - launcher init（berry-launcher 侧自落账）：自身会话，catch 自身重启
//   崩溃 + GUI 起链 fault。
// 写安全 = staging 全程 + TRUNC 才是 commit 点（中断 = 旧账原样保命）。

/// 账本路径（卷根 8.3 名，`LAYOUT.JSN` 惯例同形）。**裸字节无尾 NUL**——
/// 本侧直调 fsclient RPC 面（get_chunk/put_chunk/commit），路径是协议
/// 切片不是 libc C 串（`path_valid` 尾随 NUL 拒 → ST_BAD）；launcher 侧
/// 走 libc `open` 才要 `\0`（`resolve_to` 剥壳层两制，勿混）。
const CBOX_PATH: &[u8] = b"CBOX.LOG";

/// 排液快照（syscall 0x42 → berry-cbox 解码）。Err = syscall 失败/快照
/// 畸（腐坏按失败收口勿落盘——防半解数据毁旧账）；1 = syscall 2 = decode。
fn cbox_drain_snap() -> Result<cbox::Snapshot, u8> {
    // SAFETY: CBOX_IN 此阶段尚未装载账本；解码结果自持有，调用方随后才
    // 顺序复用 CBOX_IN 读取账本，因此不需要第二个 DRAIN_MAX 静态窗。
    let drain: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(CBOX_IN) as *mut u8,
            cbox::DRAIN_MAX,
        )
    };
    let mut n = 0u32;
    let st = berry_cbox_drain(drain.as_mut_ptr(), cbox::DRAIN_MAX as u32, &mut n);
    if st != 0 {
        return Err(1);
    }
    match cbox::drain_decode(&drain[..n as usize]) {
        Some(s) => Ok(s),
        None => Err(2),
    }
}

/// 读账本现容进 CBOX_IN → `Ok(有效长)`。`Ok(0)` = 干净空账本（Noent 或
/// 空文件）；`Err(<观测码>)` = RPC 错（FsErr code）/超帽畸账 -999
/// （**中止排液**——瞬态错误下重写 = 毁旧账，宁可不落）。
fn cbox_read_ledger(h: Handle) -> Result<usize, i64> {
    // SAFETY: CBOX_IN 单线程独占。
    let inn: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(CBOX_IN) as *mut u8,
            cbox::LEDGER_MAX,
        )
    };
    let mut n = 0usize;
    let mut off = 0u32;
    loop {
        let mut buf = [0u8; fsc::RPC_BUF];
        match fsc::get_chunk(h, CBOX_PATH, off, &mut buf) {
            Ok((len, more)) => {
                if n + len > cbox::LEDGER_MAX {
                    return Err(-999);
                }
                inn[n..n + len].copy_from_slice(&buf[..len]);
                n += len;
                if !more {
                    return Ok(n);
                }
                off = match off.checked_add(len as u32) {
                    Some(v) => v,
                    None => return Err(-998),
                };
            }
            Err(fsc::FsErr::Noent) => return Ok(0),
            Err(e) => return Err(e.code() as i64),
        }
    }
}

/// 合并产物写盘（PUT 分片 staging → `TRUNC(len)` commit 点 → 读回对拍）。
/// 任一步失败 = `Err(<观测码>)`：TRUNC 未达 = 旧账原样保命；对拍失配 = 已
/// 提交但内容可疑（loud 报，账本以盘上真值为准）。
fn cbox_write_ledger(h: Handle, len: usize) -> Result<(), i64> {
    // SAFETY: CBOX_OUT 单线程独占（读侧借用窗与 CBOX_IN 顺序不交叠）。
    let out: &[u8] = unsafe {
        core::slice::from_raw_parts(core::ptr::addr_of!(CBOX_OUT) as *const u8, len)
    };
    let mut off = 0usize;
    while off < len {
        let end = (off + fsc::CHUNK).min(len);
        fsc::put_chunk(h, CBOX_PATH, off as u32, &out[off..end]).map_err(|e| e.code() as i64)?;
        off = end;
    }
    fsc::commit(h, CBOX_PATH, len as u32).map_err(|e| e.code() as i64)?;
    let rl = cbox_read_ledger(h)?;
    // SAFETY: CBOX_IN 读侧（cbox_read_ledger 返回后借用已断，此处重建）。
    let inn: &[u8] = unsafe {
        core::slice::from_raw_parts(core::ptr::addr_of!(CBOX_IN) as *const u8, rl)
    };
    if rl != len || inn != out {
        return Err(-997); // 读回失配
    }
    Ok(())
}

/// 写失败后的撤销性回写（尽力面，轮 2 审计 [1]/[6]）：把 CBOX_IN[0..len]
/// （= 写前读入的旧账）回灌 staging + `TRUNC(len)` 提交。因果：fsproto
/// staging 是**服务全局单槽**（`fat.rs` stage_put 跨名自动提交语义）——
/// 写失败留在槽里的部分新账若不撤，后续任何异名 FAT 写（rootfs 形 bsh
/// `FATW put_file("RW.TXT")` 同 boot 现实存在）会把残留当 CBOX.LOG 自动
/// 提交 = 旧账被部分写入顶替（毁账，且 handle_get staging-first 读影同
/// 步污染）。回写 0..len + commit(len) 一次清三面：staging 槽、盘上真值、
/// 读影。回写自身失败 = 尽力面（瞬态错误风暴形），残留语义回到「下次同窗
/// 同名全量重写自愈」挂账原位——回写只多试一次，不递归补偿。
fn cbox_restore_ledger(h: Handle, len: usize) -> Result<(), i64> {
    // SAFETY: CBOX_IN 单线程独占；调用点在 cbox_write_ledger 失败后——
    // merge 只读借用 CBOX_IN，此刻其内容仍是写前旧账（CBOX_OUT 才是
    // 合并产物落点，两者不相覆写）。
    let inn: &[u8] = unsafe {
        core::slice::from_raw_parts(core::ptr::addr_of!(CBOX_IN) as *const u8, len)
    };
    let mut off = 0usize;
    while off < len {
        let end = (off + fsc::CHUNK).min(len);
        fsc::put_chunk(h, CBOX_PATH, off as u32, &inn[off..end]).map_err(|e| e.code() as i64)?;
        off = end;
    }
    fsc::commit(h, CBOX_PATH, len as u32).map_err(|e| e.code() as i64)?;
    Ok(())
}

/// gui8 冒烟相冻结门（与 berry-launcher `layout_io::smoke_mode` 同一哨兵
/// `GUI8.SMK` / 载荷 `BERRYOS-GUI8-SMOKE-V1\n`——wire 契约常量双读者，
/// 单源在 gui8-smoke 夹具）：在席 = fixture 世界，cbox 一切 fs 落账窗
///（battery/死亡面，经 [`cbox_flush`] 收口）冻结——ktest 每 boot 必记
/// rogue kill，boot B 排液必有新账必重写，撞 gui8「跨 boot 读路径零重写」
/// 盘哈希不变量（2026-11-16 实证：窗一 boot B `CBOX ok n=2` 重写
/// CBOX.LOG；launcher 窗三同批已门）。Noent/错载荷 = false（fail
/// closed——常态 boot 落账面零变化）。定长门 + 全量比对：长于/短于魔数
/// 的文件必不匹配（launcher smoke_mode 同款精确匹配语义；本侧 get_chunk
/// 定容 256B——len==22 且字节全等才真）。
fn cbox_smoke_freeze(h: Handle) -> bool {
    const PATH: &[u8] = b"GUI8.SMK";
    const MAGIC: &[u8] = b"BERRYOS-GUI8-SMOKE-V1\n";
    let mut buf = [0u8; fsc::RPC_BUF];
    match fsc::get_chunk(h, PATH, 0, &mut buf) {
        Ok((len, _)) if len == MAGIC.len() => buf[..len] == *MAGIC,
        _ => false,
    }
}

/// 落账全链（battery/死亡面共用）：排液 → 读账 → boot id（首次
/// [`cbox::boot_pick`] 内容匹配定终身、后续续用——与 launcher init 落账
/// 三写者同 boot 幂等）→ merge 去重 → 需要时写盘对拍。`Ok(账本现存行
/// 数)` / `Err`（任一步失败——调用方 eco 降级，监督面照跑）：1=syscall
/// 2=decode 3=read 4=write。
///
/// fs 私有应答通道刀（2026-11-30）之前这里先做一步「陈旧应答排空」：死亡
/// 面在发自己的请求前把共用 fs_a 队列收干净（死者死在 RPC 中途留下的应
/// 答帧）——那一把裸收会把别的活客户端的在途应答一并吃掉（gen-2 启动器
/// init 窗的抑制门就是为它设的；2026-11-29 云桌面数据盘上关一次设置卡
/// 90 秒也是它：启动器的 STAT 应答被死亡面读走）。应答各走各的私有通道
/// 之后，死者的迟到应答落不进任何别人的队列（它的应答端随进程关掉，
/// 服务端见 DEAD 丢包），没有东西可排，这一步连同它的门害一起删掉。
fn cbox_flush(h: Handle) -> Result<usize, u8> {
    if h == 0 {
        return Err(0);
    }
    // gui8 冒烟相冻结（[`cbox_smoke_freeze`] 头注）：零排液零落账，
    // `Ok(0)` = 空账本语义（battery 标记面 = `CBOX ok n=0`——fixture 世界
    // 真值：零落账）。
    if cbox_smoke_freeze(h) {
        return Ok(0);
    }
    let snap = cbox_drain_snap()?;
    let old_len = cbox_read_ledger(h).map_err(|_| 3)?;
    // SAFETY: CBOX_BOOT/CBOX_IN 单线程独占。
    let boot = unsafe {
        if CBOX_BOOT == 0 {
            let old: &[u8] = core::slice::from_raw_parts(
                core::ptr::addr_of!(CBOX_IN) as *const u8,
                old_len,
            );
            CBOX_BOOT = cbox::boot_pick(old, &snap);
        }
        CBOX_BOOT
    };
    // CBOX_SEQ 记账（rec eco 面新 seq 门）——记录已见即记，与写盘成败无关
    //（serial 面 = 面包屑不是账本）。kind!=0 滤哨兵（排液见不稳槽的
    // magic=0 占位——seq 同号但不代表真记录见闻，死亡面 cbox_death_flush
    // 同滤）。
    // SAFETY: CBOX_SEQ 单线程独占。
    unsafe {
        for r in snap.recs() {
            if r.kind != 0 && r.seq > CBOX_SEQ {
                CBOX_SEQ = r.seq;
            }
        }
    }
    // SAFETY: CBOX_IN（读）/CBOX_OUT（写）单线程独占，借用窗顺序不交叠。
    let (n, appended, lines) = unsafe {
        let inn: &[u8] = core::slice::from_raw_parts(
            core::ptr::addr_of!(CBOX_IN) as *const u8,
            old_len,
        );
        let out: &mut [u8] = core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(CBOX_OUT) as *mut u8,
            cbox::LEDGER_MAX,
        );
        let st = cbox::merge(inn, &snap, boot, out);
        (st.len, st.appended, st.lines)
    };
    if appended == 0 {
        return Ok(lines); // 幂等重入（已落/无新记录）——零重写
    }
    if let Err(e) = cbox_write_ledger(h, n) {
        // 写失败 → 撤销性回写（[1]/[6]，见 cbox_restore_ledger 头注）——
        // **仅限 commit 点前**的失败（PUT/TRUNC 段）：staging 残留部分新账
        // 必须当场撤，跨名 FAT 写会自动提交残留 = 毁旧账。-997 = 读回失配：
        // 新账**已提交**（盘上真值已是新内容），回写旧账 = 撤销已提交数据
        //（错向修复）——不回，loud eco 行交调用方，账本以盘上真值为准。
        if e != -997 {
            let _ = cbox_restore_ledger(h, old_len);
        }
        return Err(4);
    }
    Ok(lines)
}

/// `CBOX ok n=<行数>` 标记行（battery 收口——车辆面在册标记，与既有
/// ECO_MARKERS 互非子串）。
fn cbox_ok_line(console: Handle, n: usize) {
    let mut line = [0u8; 32];
    line[..10].copy_from_slice(b"CBOX ok n=");
    let mut nb = [0u8; 10];
    let mut i = nb.len();
    let mut v = n;
    loop {
        i -= 1;
        nb[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    let dn = nb.len() - i;
    line[10..10 + dn].copy_from_slice(&nb[i..]);
    line[10 + dn] = b'\n';
    let _ = send_retry(console, line.as_ptr(), 10 + dn + 1);
}

/// 死亡面排液（app_supervise TERMINATED 命中后）：`cbox rec` eco 面恒走
///（新 seq 在册时——serial 面包屑；全寄存器 dump 串口已有）；fs 落盘只在
/// `sole`（死者是最后一个活 app——表空 = 无并发 fs client，见模块头的
/// 落账窗）门后。多 app 并存时记录延后到下个安全窗——账本的写者不交叠
/// （读改写撞了会后写的盖掉先写的）；`(boot, seq)` 去重保不重不漏。
fn cbox_death_flush(console: Handle, sole: bool) {
    let Ok(snap) = cbox_drain_snap() else {
        return;
    };
    let mut seq_max = 0u32;
    for r in snap.recs() {
        if r.kind != 0 && r.seq > seq_max {
            seq_max = r.seq;
        }
    }
    // SAFETY: CBOX_SEQ 单线程独占。
    let seq_prev = unsafe { CBOX_SEQ };
    if seq_max > seq_prev {
        eco_line(console, b"cbox rec");
        unsafe { CBOX_SEQ = seq_max; }
    }
    if !sole {
        return;
    }
    let fsa = FS_A.load(Ordering::Relaxed);
    if fsa == 0 {
        return;
    }
    // gen-2 init 窗抑制（[5]，见 LAUNCHER_INIT_UNTIL 头注）：窗内 launcher
    // 的 init 正对账本做读改写（init_flush），此刻再经 FS_A 写账 = 两个写
    // 者各自读到旧账、各写各的——后写的盖掉先写的（内核表已排空的记录
    // 就此丢）。`cbox rec` eco 面已在上方照发——记录留 RAM 表延后到下个
    // 安全窗，(boot, seq) 去重保不重不漏。
    if now() < LAUNCHER_INIT_UNTIL.load(Ordering::Relaxed) {
        return;
    }
    if cbox_flush(fsa).is_err() {
        eco_line(console, b"cbox w");
    }
}

/// app EOF 收集帽：60s。worst 路径 = 子 main 全程 + EOF 排队（demo app
/// 毫秒级；30s = 断链/卡死兜底——超帽 `no EOF` 降级行，reap 兜底收口）。
const APP_EOF_CAP: u64 = 60 * 1_000_000_000;

/// 收集端等零长 EOF（`verify_hexyl` 的 drain 骨架去内容面）：s==0 且
/// nb==0 → true；有数据照收丢弃（appquiet 契约输出为零——防御面：万一
/// 多打不炸，EOF 终会来）；nh>0 = 坏 .bap 多带 handle——按数据面处置：
/// 令牌已入本表，全量 close 丢弃（P6 A-4 纪律：收口容量给「协议定值 +
/// 富余」——channel 随行上限 6（T-1：CHAN_HND_MAX 4→6），容量 6 = 任何消息
/// 不 -EINVAL；恰按 0 收
/// 时坏消息容量不足回滚返 -EINVAL，会误入链断 trap 杀 svcmgr——「常驻
/// 服务被单个坏 .bap 杀死」是最差死法）；非 -EAGAIN 错码 = 端点/表异常
/// → trap（链断 loud，verify_hexyl 同口径）；空队 wait READABLE 超帽返
/// false。
fn collect_eof(h: Handle) -> bool {
    let mut msg = [0u8; 256];
    let mut hh = [0 as Handle; 6]; // 随行收口容量 = channel 上限（富余非协议值）
    loop {
        let mut nb = msg.len();
        let mut nh = hh.len();
        let s = berry_channel_recv(h, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if s == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(hh[i]); // 多带 handle：丢弃勿 trap
            }
            if nb == 0 {
                return true; // 零长消息 = EOF 约定（d-3b）
            }
            continue;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_READABLE, now() + APP_EOF_CAP, &mut obs) != 0 {
            return false;
        }
    }
}

// ---- C-2a：U1（uutils core 家族单子验收）四件套 ----

/// U1 步链（九步串行；任一步失败打可见诊断行返 false——`U1 ok` 缺失 =
/// smoke FAIL loud）。诊断行 step 数字 ↔ STEPS 下标钉死。ls = 输出含
/// `src.txt`+`mvd.txt` 双子串（上游列名/格式不钉板——「人有我强」买的是
/// GNU 兼容面，不是字节基准）；cat = 输出恰空（空文件零输出 + 真码 0）。
/// 全链只造/搬/删**空文件与目录**——12 命令无内容写路径（touch 空建、cp
/// 复制既有），分片数据面（PUT/GET chunk）留 C-2b。
fn u1_selftest(console: Handle, fs_a: Handle, cap: &mut [u8]) -> bool {
    // (cpio 名, argv[1..], ls 子串断言, 输出恰空断言)。ls 显式
    // `--color=never`：uu_ls 0.12 默认 Color=Auto，非 tty 虽应回落 plain，
    // 显式关掉防上游行为漂移（hexyl 同款口径）。
    const STEPS: &[(&[u8], &[&[u8]], bool, bool)] = &[
        (b"bin/mkdir", &[b"u1d"], false, false),
        (b"bin/touch", &[b"u1d/src.txt"], false, false),
        (b"bin/cp", &[b"u1d/src.txt", b"u1d/dst.txt"], false, false),
        (b"bin/mv", &[b"u1d/dst.txt", b"u1d/mvd.txt"], false, false),
        (b"bin/ls", &[b"--color=never", b"u1d"], true, false),
        (b"bin/cat", &[b"u1d/src.txt"], false, true),
        (b"bin/rm", &[b"u1d/src.txt"], false, false),
        (b"bin/rm", &[b"u1d/mvd.txt"], false, false),
        (b"bin/rmdir", &[b"u1d"], false, false),
    ];
    const _: () = assert!(STEPS.len() < 10, "u1 diag step 位单数字");
    for (i, (name, args, want_subs, want_empty)) in STEPS.iter().enumerate() {
        let code = match uu_run(console, fs_a, name, args, cap) {
            None => {
                u1_diag(console, i, 0xEE00);
                return false;
            }
            Some((c, len)) => {
                if c == 0 && *want_subs {
                    let out = &cap[..len];
                    if !has_sub(out, b"src.txt") || !has_sub(out, b"mvd.txt") {
                        u1_diag(console, i, 0xEE01);
                        return false;
                    }
                }
                if c == 0 && *want_empty && len != 0 {
                    u1_diag(console, i, 0xEE02);
                    return false;
                }
                c
            }
        };
        if code != 0 {
            u1_diag(console, i, code as usize);
            return false;
        }
    }
    true
}

/// 十进制无符号追加写（诊断行组装用：u1 子被击杀行、X6 观测行；返回新长度）。
fn push_dec(line: &mut [u8], len: usize, mut v: u64) -> usize {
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
        line[len + i] = tmp[t - 1 - i];
    }
    len + t
}

/// X-6 刀0 观测行发射：单行原子 `\nX6 pg=<供给页数> sw=<扫圈数>`（行组装
/// = [0u8;72] 帽 + copy_from_slice 定宽前缀 + push_dec 多位十
/// 进制 + 显式换行单发）。恰三点（hello/hexyl/boot 尾各一——bench 冻结
/// 词形契约；stdhello/U1 在首行前 = 黑暗基线不发）；x5_foot/dpg 相位不经
/// boot 验证环，发射点天然零发射；行不带钟——页/s 的钟 = 宿主侧 marker
/// 到达时戳（设计 §5）。行首垫 \n：共享串口并发写者的字节会贴本行头
/// （smoke 实录 boot 尾 `pX6 pg=…`，bench `^X6` 行首锚失配 → 恰三点计数
/// 变 2 假 FAIL；垫 \n 恒使 X6 行起于行首，夹字节自成垃圾行，冻结正则
/// 一字不动）。垫在单发内不拆两写——夹字节只发生在写与写之间（实录
/// 行内容自身完好），拆开反把缝开在自家 \n 与 X6 之间。
fn x6_mark(console: Handle) {
    let mut line = [0u8; 72];
    line[0] = b'\n';
    line[1..7].copy_from_slice(b"X6 pg=");
    let mut len = 7usize;
    len = push_dec(&mut line, len, PAGER_SUPPLIED.load(Ordering::Relaxed));
    line[len..len + 4].copy_from_slice(b" sw=");
    len += 4;
    len = push_dec(&mut line, len, PAGER_SWEEPS.load(Ordering::Relaxed));
    line[len] = b'\n';
    len += 1;
    let _ = send_retry(console, line.as_ptr(), len);
}

/// U1 单子拉起：fs gift（[rootfs dup, fs 客户端 dup]——gift[2]/[3] 槽位
/// 语义同 bsh，libc `rootfs_h()`/`fs_h()` 消费，stdhello 预拉同款）+ 私有
/// stdout（收进调用方的 [`U1_WIN_LEN`] 字节窗）+ 阻塞 reap，返 Some((真码, 长度))。失败（档
/// 缺/spawn Err/无 EOF/reap Err）返 None——步链上层打诊断行（arm 不自
/// 陷：标记缺失已 loud，诊断留给 u1_diag 汇总）。
///
/// **没有「停滞踢门」**（GUI 根修第二轮后半——主会话对简报 S7 第二句的裁决：
/// svcmgr 的 serve 环里不留 0x23 调用）。旧形在 EOF 超帽后向内核发分页供给
/// 请求 0x23（`berry_pager_supply_mapped`）想把泊着的 pager 叫醒，但现行
/// 调用方——本函数与启动遍历里的 hexyl——拉的都是急装子（`force_eager`：
/// 全幅预拷，没有分页面），不存在供给停滞，踢门对它们从不可能对症；而
/// 0x23 在分页池空时永久泊车（内核 `pager_supply_common`：空池走
/// `block_current(.., u64::MAX)`，没有超时参量），一旦走到就是把 svcmgr
/// 的主线程泊死在 EL0 pager 键上。不可达且无帽的内核调用不该留在 init 的
/// 服务环里，所以整段删除：EOF 超帽 = 直接 no-EOF 降级加僵尸收口。将来若
/// 真要给按需装载的子进程踢门，需要内核给一个带超时的形（ABI 加号，归
/// owner），届时再按那个形重写。
fn uu_run(console: Handle, fs_a: Handle, name: &[u8], args: &[&[u8]], cap: &mut [u8]) -> Option<(i32, usize)> {
    let (data_off, data_len) = cpio_find(H_ROOTFS, name)?;
    let (out_s, out_c) = channel_pair();
    let mut rootfs_dup = 0 as Handle;
    if berry_handle_duplicate(H_ROOTFS, RIGHT_READ | RIGHT_TRANSFER, &mut rootfs_dup) != 0 {
        trap();
    }
    let mut fs_dup = 0 as Handle;
    if berry_handle_duplicate(fs_a, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER, &mut fs_dup) != 0 {
        trap();
    }
    let gifts = [rootfs_dup, fs_dup];
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name,
            data_off,
            data_len,
            stdout: out_c,
            stack_pages: 32, // clap 解析 + uu 主体栈深（hexyl 同口径，d-3c 实踩）
            stdin_feed: Some(&[]), // gift[1] 占位（立即 EOF；fsmgr/vnet 先例）
            stdin_handle: None,
            args,
            extra_gifts: &gifts,
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            // eager 止血带（X-6 批供 0x24 楔死待裁期间）：U1 批 9 子全走本
            // 函数，demand 逐页供给实测整批 ~120s（6 页/s 墙）；uu 镜像
            // ~200KiB/子且 spawn→EOF→reap 严格串行 = 任一时刻至多一子存活，
            // eager 瞬态足迹 ~330KiB——128MiB 预算内零险（X-5 常驻豁免同款
            // 面；uu 非长命常驻，槽位/pager 键竞速反而净减）。
            force_eager: true,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            // Err 三路全在 env send 前——双 dup 未被 take，显式回收（stdhello
            // 预拉同款）；out 对同收（spawn 内 gift[0] 是 dup，原值仍在表）。
            if berry_handle_close(rootfs_dup) != 0 {
                trap();
            }
            if berry_handle_close(fs_dup) != 0 {
                trap();
            }
            if berry_handle_close(out_c) != 0 || berry_handle_close(out_s) != 0 {
                trap();
            }
            return None;
        }
    };
    // 私有 stdout 收齐（EOF = libc exit 族零长消息，d-3b；活动帽 30s——
    // fs RPC 链慢而活着不误杀）。随行 handle 丢弃（collect_eof 同款纪律）。
    let mut got = 0usize;
    let mut eof = false;
    while !eof {
        let mut msg = [0u8; 256];
        let mut hh = [0 as Handle; 6]; // 随行收口容量 = channel 上限（富余非协议值）
        let mut nb = msg.len();
        let mut nh = hh.len();
        let s = berry_channel_recv(out_s, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if s == 0 {
            for i in 0..nh {
                let _ = berry_handle_close(hh[i]); // 多带 handle：丢弃勿 trap
            }
            if nb == 0 {
                eof = true;
            } else {
                if got + nb > cap.len() {
                    let _ = send_retry(console, b"u1: overflow\n".as_ptr(), 13);
                    // 溢出 = 子活跃面：同款 terminate→reap 收口（免僵尸）。
                    let _ = berry_process_terminate(child.hp, 9);
                    let _ = child.reap();
                    if berry_handle_close(out_c) != 0 || berry_handle_close(out_s) != 0 {
                        trap();
                    }
                    return None;
                }
                cap[got..got + nb].copy_from_slice(&msg[..nb]);
                got += nb;
            }
            continue;
        }
        if s != BERRY_ERR_AGAIN {
            trap();
        }
        // GUI 根修第二轮 V-2：等 EOF 的同时等子进程 TERMINATED。被内核击杀的子
        // （用户态异常 / G1.5）永远不发 EOF——内核 G1.5 不发通道 EOF，但落退出
        // 钩子（Process 置 Exited 并唤醒 TERMINATED 等待者），所以这里同等
        // TERMINATED 就能看见它。TERMINATED 先到：把已入队的帧收干——有 EOF 走
        // 正常收口；没有 = 被击杀形，打 `u1: child killed <code>` 诊断后 reap
        // 收口返 None（上层再打 `u1: step N code ee00`——`U1 ok` 缺失 = 红得
        // 可见，启动链继续走）。
        let mut whs = [out_s, child.hp];
        let wsigs = [SIGNAL_READABLE, SIGNAL_TERMINATED];
        let (mut widx, mut wobs) = (0usize, 0u64);
        if berry_object_wait_many(whs.as_ptr(), wsigs.as_ptr(), 2, now() + U1_EOF_CAP, &mut widx, &mut wobs) != 0 {
            // EOF 超帽：U1 子全是急装装载（force_eager），没有分页面——不踢门
            // （见函数头注）；直接 no-EOF 降级 + 僵尸收口。
            let _ = send_retry(console, b"u1: no EOF\n".as_ptr(), 11);
            let _ = berry_process_terminate(child.hp, 9);
            let _ = child.reap();
            if berry_handle_close(out_c) != 0 || berry_handle_close(out_s) != 0 {
                trap();
            }
            return None;
        }
        if widx == 1 {
            // TERMINATED 先到：排干已入队的帧找 EOF。排干路上的溢出与正常
            // READABLE 路同款可见（`u1: overflow`）并按被击杀形收口——不再
            // 静默丢（第二轮驳斥：两路溢出语义不一致；wait_many 取入参序最
            // 前者、READABLE 又是队非空即置，widx==1 时队列通常已空，本臂
            // 实际不可达——留作防御面）。
            let mut eof_queued = false;
            let mut overflow = false;
            loop {
                let mut nb = msg.len();
                let mut nh = hh.len();
                let s = berry_channel_recv(out_s, msg.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
                if s == BERRY_ERR_AGAIN {
                    break;
                }
                if s != 0 {
                    trap();
                }
                for k in 0..nh {
                    let _ = berry_handle_close(hh[k]);
                }
                if nb == 0 {
                    eof_queued = true;
                    break;
                }
                if got + nb > cap.len() {
                    send_retry(console, b"u1: overflow\n".as_ptr(), 13);
                    overflow = true;
                    break;
                }
                cap[got..got + nb].copy_from_slice(&msg[..nb]);
                got += nb;
            }
            if !eof_queued {
                // 被击杀形（或排干溢出）：诊断行 + reap 收口（TERMINATED 已落，reap 瞬回）。
                let code = child.reap().unwrap_or(0);
                if !overflow {
                    u1_killed_diag(console, code);
                }
                if berry_handle_close(out_c) != 0 || berry_handle_close(out_s) != 0 {
                    trap();
                }
                return None;
            }
            eof = true;
        }
    }
    let code = match child.reap() {
        Ok(c) => c,
        Err(()) => {
            if berry_handle_close(out_c) != 0 || berry_handle_close(out_s) != 0 {
                trap();
            }
            return None;
        }
    };
    // out_c 本表副本使命已毕（子表持 SEND 别名，子退出 drain 已收）。
    if berry_handle_close(out_c) != 0 || berry_handle_close(out_s) != 0 {
        trap();
    }
    Some((code, got))
}

/// U1 诊断行（`u1: step N code XXXX\n`——step ↔ STEPS 下标；code = 子真
/// 码或 0xEExx 内部断言码：EE00 拉起/EOF/reap 面、EE01 ls 子串缺、EE02
/// cat 非空）。
fn u1_diag(console: Handle, step: usize, code: usize) {
    let mut line = [0u8; 21];
    line[..9].copy_from_slice(b"u1: step ");
    line[9] = b'0' + step as u8;
    line[10..16].copy_from_slice(b" code ");
    put_hex4(&mut line[16..20], code);
    line[20] = b'\n';
    let _ = send_retry(console, line.as_ptr(), 21);
}

/// U1 子被内核击杀的诊断行（`u1: child killed <code>\n`——GUI 根修第二轮
/// V-2）：子进程 TERMINATED 已落而 EOF 未到 = 用户态异常 / G1.5 击杀形（不
/// 跑退出钩子）；`code` = reap 读到的退出码（内核击杀为负值）。
fn u1_killed_diag(console: Handle, code: i32) {
    let mut line = [0u8; 40];
    line[..17].copy_from_slice(b"u1: child killed ");
    let mut n = 17;
    if code < 0 {
        line[n] = b'-';
        n += 1;
    }
    n = push_dec(&mut line, n, code.unsigned_abs() as u64);
    line[n] = b'\n';
    send_retry(console, line.as_ptr(), n + 1);
}

/// U1 子串断言助手（hay 含 needle 与否；ls 输出面）。
fn has_sub(hay: &[u8], needle: &[u8]) -> bool {
    if needle.len() > hay.len() {
        return false;
    }
    (0..=hay.len() - needle.len()).any(|i| &hay[i..i + needle.len()] == needle)
}

/// .bap 内层走查产物：manifest 实长 + 包内 bin/ 条目名长 + ELF 包内几何
/// （`bap_off` 相对偏移——spawn 直用 `bap_off + elf_off`）+ SHA256SUMS
/// 第三条目在场记账（SDK-1a——v1 只记不读不验，§2.4 三理由）+ GUI-7
/// icons//views/ 条目记账（双窗表 + 计数；体不读——ui_face 按声明才读）。
struct BapScan {
    mf_len: usize,
    entry_len: usize,
    elf_off: u64,
    elf_len: u64,
    has_sums: bool,
    icon_n: usize,
    views_n: usize,
}

/// .bap 内层 cpio 走查（mkapp 生产形状：恰 `manifest.toml` + 唯一 `bin/`
/// 条目 + 可选 `SHA256SUMS`（SDK-1a §2.4 起新产包第三条目常态在场，
/// 2 条目历史形照收）+ GUI-7 `icons/*.byi`/`views/*` 各 ≤4 + TRAILER 自
/// 终止）。rootfs 是外部输入面——消费侧独立执法（mkapp 门禁只约束本仓
/// 产物，拼装盘上的 .bap 不凭生产端承诺）：重复/未知条目一律 `bap shape`
/// 拒。manifest 可达 1KiB > 步进窗 512B——**专用 vmo_read 直读进 mf 窗**
/// （步进窗只须盖头+名）；ELF 只记几何（段泵送在 spawn_rootfs_elf，归档
/// 永不整档驻留）。manifest 读窗预算（附 A）恒安全：manifest_window =
/// MANIFEST_MAX = 1024B ≥ 最坏 395B（v1 全量段 + GUI-7 [ui] 三行 ≈ +70B）
/// ——SDK-1a 无需扩窗。
fn bap_scan(
    step: &mut [u8],
    mf: &mut [u8],
    entry: &mut [u8],
    icons: &mut [UiEntry],
    views: &mut [UiEntry],
    bap_off: u64,
    bap_len: u64,
) -> Result<BapScan, &'static [u8]> {
    let mut pos = 0u64;
    let mut seen_mf = false;
    let mut seen_bin = false;
    let mut seen_sums = false;
    let mut out = BapScan {
        mf_len: 0,
        entry_len: 0,
        elf_off: 0,
        elf_len: 0,
        has_sums: false,
        icon_n: 0,
        views_n: 0,
    };
    while pos < bap_len {
        let want = ((bap_len - pos).min(step.len() as u64)) as usize;
        if berry_vmo_read(H_ROOTFS, step.as_mut_ptr(), bap_off + pos, want) != 0 {
            return Err(b"bap read");
        }
        match berry_loader::cpio_step(&step[..want], pos, bap_len) {
            Ok(berry_loader::StepOutcome::End) => break,
            Ok(berry_loader::StepOutcome::Entry(s)) => {
                let (name, data_off, data_len, next) =
                    (s.name, s.data_off, s.data_len, s.next_off);
                if name == "manifest.toml" {
                    if seen_mf {
                        return Err(b"bap shape");
                    }
                    if data_len > mf.len() as u64 {
                        return Err(b"bap mf big");
                    }
                    // manifest 直读进专用窗（内层偏移 + 包基址）。
                    if berry_vmo_read(
                        H_ROOTFS,
                        mf.as_mut_ptr(),
                        bap_off + data_off,
                        data_len as usize,
                    ) != 0 {
                        return Err(b"bap read");
                    }
                    out.mf_len = data_len as usize;
                    seen_mf = true;
                } else if name == "SHA256SUMS" {
                    // SDK-1a §2.4 第三条目：mkapp 产包新常态（恰一份；重复
                    // = bap shape 拒）。v1 只记账在场——不读内容不验摘要
                    // （零 no_std sha256 依赖 + 无签名的摘要非安全边界；真
                    // 执法点 = v2 安装期签名验证，挂账 O4）。2 条目形
                    // （SDK-1a 前历史包）照收——seen_sums 缺省即容。
                    if seen_sums {
                        return Err(b"bap shape");
                    }
                    seen_sums = true;
                    out.has_sums = true;
                } else if name.len() > 4 && name.starts_with("bin/") {
                    if seen_bin {
                        return Err(b"bap shape");
                    }
                    if name.len() > entry.len() {
                        return Err(b"bap entry long");
                    }
                    entry[..name.len()].copy_from_slice(name.as_bytes());
                    out.entry_len = name.len();
                    out.elf_off = data_off;
                    out.elf_len = data_len;
                    seen_bin = true;
                } else if name.starts_with(ICON_PREFIX) && name.ends_with(".byi") {
                    // GUI-7：图标条目（扁平 icons/<stem>.byi，stem 非空无
                    // '/'）——记几何不读体（10B 头按声明条目才读，ui_face；
                    // 非 .byi 的 icons/ 名落 else = bap shape 拒）。
                    let stem = &name[ICON_PREFIX.len()..name.len() - 4];
                    if stem.is_empty() || stem.contains('/') || name.len() > UI_PATH_MAX {
                        return Err(b"bap shape");
                    }
                    if out.icon_n >= icons.len() {
                        return Err(b"bap shape");
                    }
                    let e = &mut icons[out.icon_n];
                    e.name[..name.len()].copy_from_slice(name.as_bytes());
                    e.name_len = name.len();
                    e.off = data_off;
                    e.len = data_len;
                    out.icon_n += 1;
                } else if name.len() > VIEWS_PREFIX.len() && name.starts_with(VIEWS_PREFIX) {
                    // GUI-7：视图条目（扁平 views/<名>，非空非嵌套）——原样
                    // 记账，内容 v1 opaque（DSL 定形 SDK-2）。
                    let tail = &name[VIEWS_PREFIX.len()..];
                    if tail.contains('/') || name.len() > UI_PATH_MAX || data_len == 0 {
                        return Err(b"bap shape");
                    }
                    if out.views_n >= views.len() {
                        return Err(b"bap shape");
                    }
                    let e = &mut views[out.views_n];
                    e.name[..name.len()].copy_from_slice(name.as_bytes());
                    e.name_len = name.len();
                    e.off = data_off;
                    e.len = data_len;
                    out.views_n += 1;
                } else {
                    return Err(b"bap shape");
                }
                pos = next;
            }
            Err(_) => return Err(b"bap cpio"),
        }
    }
    if !seen_mf || !seen_bin {
        return Err(b"bap shape");
    }
    Ok(out)
}

// ---- GUI-7：[ui] 验证面（失败隔离——与拉起成败两独立谓词）----

/// 单 app 的 [ui] 验证结果：`Absent`（无声明且包内零 ui 条目）/ `Ok`
/// （有声明且全验过）/ `Bad`（有声明验败，或未声明而包内夹带——diag
/// 行已打）。拉起成败与本面正交（元数据坏不拦执行：`APP ok` 与
/// `APPUI ok` 各自独立计入）。
enum UiFace {
    Absent,
    Ok,
    Bad,
}

/// 按包内名查 ui 条目表（线性 ≤4——条目帽小，无谓散列）。
fn ui_find<'a>(tbl: &'a [UiEntry], want: &[u8]) -> Option<&'a UiEntry> {
    tbl.iter().find(|e| &e.name[..e.name_len] == want)
}

/// [ui] 声明验证：
/// - icon 声明 ⇒ 包内同名 icons/ 条目在席且 BYI1 头合法（magic/version/
///   flags + 单边 ≤1024 + w*h ≤65536 产面帽——只验头不展开 RLE，真解码
///   在 GUI-8 launcher 消费 berry-gfx）；
/// - views 声明 ⇒ 包内同名 views/ 条目在席；
/// - 未声明而条目在场 = mkapp 交叉门（`_ui_cross_check`）的消费侧镜像
///   ——拼装盘防御，`ui stray`。
/// 任何不符 = diag `eco: app <id> ui …` + `Bad`（不拦 spawn）。
fn ui_face(
    console: Handle,
    id: &[u8],
    ui: Option<berry_manifest::Ui<'_>>,
    icons: &[UiEntry],
    views: &[UiEntry],
    bap_off: u64,
) -> UiFace {
    let Some(u) = ui else {
        if icons.is_empty() && views.is_empty() {
            return UiFace::Absent;
        }
        eco_app(console, id, b"ui stray"); // 8B
        return UiFace::Bad;
    };
    let mut ok = true;
    match u.icon {
        Some(want) => match ui_find(icons, want.as_bytes()) {
            Some(e) => {
                // 10B 头直读（条目几何已知；len<10 = 截断头即坏）。
                let mut hdr = [0u8; 10];
                if e.len < 10
                    || berry_vmo_read(H_ROOTFS, hdr.as_mut_ptr(), bap_off + e.off, 10) != 0
                {
                    ok = false;
                    eco_app(console, id, b"ui bad icon"); // 11B
                } else {
                    let w = u16::from_le_bytes([hdr[6], hdr[7]]);
                    let h = u16::from_le_bytes([hdr[8], hdr[9]]);
                    if &hdr[..4] != b"BYI1"
                        || hdr[4] != 1
                        || hdr[5] != 0
                        || w < 1
                        || h < 1
                        || w > APP_ICON_DIM_MAX
                        || h > APP_ICON_DIM_MAX
                        || u32::from(w) * u32::from(h) > APP_ICON_PIXELS_MAX
                    {
                        ok = false;
                        eco_app(console, id, b"ui bad icon");
                    }
                }
            }
            None => {
                ok = false;
                eco_app(console, id, b"ui no icon"); // 10B
            }
        },
        None => {
            // 未声明 icon 而包内夹带 = stray（声明态额外条目 ≤ 帽 tolerated
            // ——mkapp 交叉门同律）。
            if !icons.is_empty() {
                ok = false;
                eco_app(console, id, b"ui stray");
            }
        }
    }
    match u.views {
        Some(want) => {
            if ui_find(views, want.as_bytes()).is_none() {
                ok = false;
                eco_app(console, id, b"ui no views"); // 11B
            }
        }
        None => {
            if !views.is_empty() {
                ok = false;
                eco_app(console, id, b"ui stray");
            }
        }
    }
    if ok {
        UiFace::Ok
    } else {
        UiFace::Bad
    }
}

// ---- P3 案 c：装载期验签守卫（dev 档 v1 最小形态——verifier 助手进程）----

/// P3 案 c 装载期守卫（ADR #77 / `docs/设备侧验签与账本落盘设计-v1.0.md`
/// §1.3）：伴生 `app/<ID>.bap.sig` 在档（mkcpio `sig_companions` 同名直映，
/// 轮十数据面）才起守卫——
/// - **缺席 = 现状直装零扰动**（守卫惰性：未签名默认构建串口逐字节零漂，
///   smoke 零新行）；
/// - 在档 → spawn `bin/berry-verify`（hello 同链 rootfs ELF，验签本体
///   独立进程各享 USER_CODE_MAX 128KiB 帽——尺寸墙终裁案 c，34 号
///   §98-2：**签名验证不进监管器；固定包指纹仅用 SHA-256**）：数据面 = rootfs VMO READ
///   dup（env gift[4]）+ argv 五 hex8 几何（bap_off/bap_len/sig_off/
///   sig_len/pk_off——`etc/trust-pk` 32B raw 锚，测试场景件，正式形 =
///   §1.4 bootseed 随策略刀）；阻塞 reap 收真码（0 = 验过 / 1 = 拒 /
///   2 = 用法·IO 面——berry-verify 头注合同）；
/// - **dev 档 v1 语义（§1.3.2 表 dev 行）：验签失败 = 降级 + eco loud
///   不拒载**——守卫恒返 ()，全部出口只打 `eco: app <id> sig …` 行
///   （`sig ok`/`sig bad`/`sig hang`/`sig nosvc`/`sig nopk`/`sig
///   spawn`/`sig dup`，≤24B 帽内）；拒载执法（product-locked）随策略
///   档刀另开。
///
/// **插入位 = 调用侧**（boot 批循环 / `app_serve_spawn`——设计 §1.3.1
/// 语义插入位「app_launch 守卫链 manifest 解析后」的等价上移，理由与
/// 论证见 app_launch 内注记）：守卫 spawn→reap 链不得嵌在 app_launch
/// 帧内（boot 任务栈 1 页 + 1 页缓冲，嵌套即溢出踩 .bss 顶静态窗）。
fn p3_sig_guard(console: Handle, id: &[u8], bap_off: u64, bap_len: u64, step: &mut [u8]) -> bool {
    let n = 4 + id.len() + 8;
    if id.is_empty() || id.len() > ID_MAX || n > step.len() {
        return false; // 收集面已执法（id ≤ ID_MAX）——防御直退不吵
    }
    step[..4].copy_from_slice(b"app/");
    step[4..4 + id.len()].copy_from_slice(id);
    step[4 + id.len()..n].copy_from_slice(b".bap.sig");
    let Some((sig_off, sig_len)) = cpio_find(H_ROOTFS, &step[..n]) else {
        return false; // 无伴生 .sig：策略调用侧在 locked 档拒载
    };
    let Some((voff, vlen)) = cpio_find(H_ROOTFS, b"bin/berry-verify") else {
        eco_app(console, id, sigproto::ECO_SIG_NOSVC); // 助手件缺席
        return false;
    };
    // 锚 = 恰 32B raw（`tree_probe::signed_env` 与 mkimage/berry_assemble 同律）：
    // 长度不是 32 的 `etc/trust-pk` 不是锚——berry-verify 只按偏移读 32B，放行
    // 31/33B 件会跨归档条目边界混读相邻字节。
    let Some((pk_off, 32)) = cpio_find(H_ROOTFS, b"etc/trust-pk") else {
        eco_app(console, id, sigproto::ECO_SIG_NOPK); // 锚件缺席或非 32B
        return false;
    };
    let mut args = [[0u8; 8]; 5];
    sigproto::verify_argv(&mut args, bap_off, bap_len, sig_off, sig_len, pk_off);
    let argv: [&[u8]; 5] = [&args[0], &args[1], &args[2], &args[3], &args[4]];
    let mut rd = 0 as Handle;
    if berry_handle_duplicate(H_ROOTFS, RIGHT_READ | RIGHT_TRANSFER, &mut rd) != 0 {
        eco_app(console, id, sigproto::ECO_SIG_DUP);
        return false;
    }
    match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/berry-verify",
            data_off: voff,
            data_len: vlen,
            stdout: console,
            stack_pages: 8,
            // extras 前置槽位（vblk/fsmgr 同款哑喂——berry-exec assert）。
            stdin_feed: Some(&[]),
            stdin_handle: None,
            args: &argv,
            extra_gifts: &[rd],
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            // 短命测试族缺省 demand（X-5 家族常径；像 ~26KB 小窗走查）。
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Err(()) => {
            // Err 全在 env send 前（berry-exec 契约）——rd 未 take 显式
            // 回收防表槽泄漏（vnet Err 路先例形态）。
            if berry_handle_close(rd) != 0 {
                trap();
            }
            eco_app(console, id, sigproto::ECO_SIG_SPAWN);
            false
        }
        Ok(child) => match child.reap() {
            Ok(0) => { eco_app(console, id, sigproto::ECO_SIG_OK); true },
            // exit 1/2 = verification or IO rejection
            Ok(_) => { eco_app(console, id, sigproto::ECO_SIG_BAD); false },
            Err(()) => { eco_app(console, id, sigproto::ECO_SIG_HANG); false },
        },
    }
}

/// 纯读守卫链（kill-before-validate 反序修正，2026-11-21 冻结案审查 P2
/// 两案收口）：bap_scan → manifest 解析 → type/id/entry 双守卫 → compat
/// → net → fs 准入 → [ui] 验证（`ui_face`）——`app_launch` 的守卫前缀**单源抽出**
/// （原句原序原行零漂，boot 批与 SPAWN 形同一守卫面），供两路消费：
/// ① `app_serve_spawn` 在回收/驱逐决策**之前**先验——守卫败 = 拒新不杀
/// 旧（旧实例零净损失，降级行不再追随 recycle 行之后误导判读）；②
/// `app_launch` 本体照走（守卫全静态不可翻：cpio 内存驻留/compat 编译
/// 期/FS_A boot 定局——前移的价值在定序自洽，不在新覆盖的失败面；纯读
/// 重复解析 = 用户 paced 点击路径的可忽略开销）。全链零句柄零副作用，
/// 失败自打 `eco: app` 降级行返 None。已知可接受噪：SPAWN 路守卫恒过
/// （boot 注册面已过同守卫），唯 ui_face Bad 形（坏资产不拦注册）诊断
/// 行在预检+app_launch 各打一次 = 双行；boot 批单次不变。
fn app_read_guards<'a>(
    console: Handle,
    id: &[u8],
    bap_off: u64,
    bap_len: u64,
    step: &mut [u8],
    mf: &'a mut [u8],
    icons: &mut [UiEntry],
    views: &mut [UiEntry],
) -> Option<(BapScan, berry_manifest::Manifest<'a>, FsGrant, UiFace)> {
    let mut entry = [0u8; ENTRY_MAX];
    let sc = match bap_scan(step, mf, &mut entry, icons, views, bap_off, bap_len) {
        Ok(sc) => sc,
        Err(why) => {
            eco_app(console, id, why);
            return None;
        }
    };
    let man = match berry_manifest::parse(&mf[..sc.mf_len]) {
        Ok(m) => m,
        Err(e) => {
            eco_app(console, id, e.reason_str().as_bytes());
            return None;
        }
    };
    // P3 案 c 注记：装载期验签守卫的语义插入位 = 设计 §1.3.1「manifest
    // 解析后 type 守卫前」——**实测不可达，已上移至调用侧**（boot 批循环 /
    // app_serve_spawn，守卫单源两路不变）：boot 任务栈预算 = 1 页栈 + 1 页
    // 缓冲（kernel/src/user.rs `UserProcess::build`，sp 0x22000），守卫
    // spawn→reap 链嵌在 app_launch 帧内即溢出踩 .bss 顶静态窗（id
    // mismatch ×9 双盘确定性复现）；调用侧形态帧深与既有 app spawn 链
    // 等价，验签语义零漂（berry-verify 独立解析面，不消费本函数产物）。
    // ADR #82 V1：type 位收集槽过滤——berry-manifest 词表已收 "driver"
    // （收格式不消费），但 appd（雏形）只服务 app：driver 包的拉起语义
    // 随驱动模型 v2/devmgr（[hw] 节未立法，mkapp 产面不同步 = 现无合法
    // 产出，本滤 = 防拼装盘上的 driver 包开机被当应用拉起的消费侧闸——
    // parser 放行后 type 的唯一运行期闸门，11 号证伪修正）。boot 批与
    // APP_SPAWN RPC 同走本守卫（裁决二「守卫单源」——app_serve_spawn
    // 注）。loud 降级行（net unserved 同式：「词表 = 镜子」的诚实形态）。
    if man.ty != AppType::App {
        eco_app(console, id, b"driver unserved"); // 15B ≤ 24B
        return None;
    }
    // 双守卫：manifest.id ↔ .bap 文件名（走查名 = 真理源）、manifest.entry
    // ↔ 包内条目名（mkapp 门禁 3 的消费侧镜像——rootfs 可被拼装）。
    if man.id.as_bytes() != id {
        eco_app(console, id, b"id mismatch");
        return None;
    }
    if man.entry.as_bytes() != &entry[..sc.entry_len] {
        eco_app(console, id, b"entry mismatch");
        return None;
    }
    // SDK-1a §5.2 步骤 1：compat min 装载期检查（ADR #55 工具链三值域的
    // 运行时执法点）。min > SDK_CURRENT = 本系统比包声称的最低线还老 →
    // loud 降级行拒拉（fsmgr diag("geom") 同式）；target/compile 是打包
    // 期面向（mkapp 已闸），装载期不查。此处 out_s 未建、dup 未造——
    // 零清理直退。
    if let Some(c) = man.compat {
        if c.min > SDK_CURRENT {
            eco_app(console, id, b"compat min"); // 10B ≤ 24B
            return None;
        }
        // VER-01 提案第 4 条（平台 API level 单调化）：min_level 轨道的
        // 装载期检查——包声明的最低平台级高于本系统级 = loud 降级行拒拉
        //（"compat min" 同形短行）。基线 BERRY_PLATFORM_LEVEL 自 berry-sys
        // abi_gen（单源 tools/abi.toml [platform]——SDK 门槛位换轨单调整数
        // level，Android API level 形而更简）；与上方三值域检查正交并行、
        // 各自比较。同样零清理直退。
        if c.min_level > BERRY_PLATFORM_LEVEL {
            eco_app(console, id, b"lvl min"); // 7B ≤ 24B
            return None;
        }
    }
    // SDK-1a §5.2 步骤 2：net 词 loud 拒（档 (b)——schema/mkapp 收、appd
    // 拒：v1 无网络服务可安全授能，词表先行 ≠ 无服务硬授，挂账 §10 O3）。
    // 同样零清理直退（console 两态尚未分岔）。
    if man.net.is_some() {
        eco_app(console, id, b"net unserved"); // 11B ≤ 24B
        return None;
    }
    // 仅 H_ROOTFS 的 app/ 注册槽，且已核实外层 ID 与包内入口。目录收集不是授权。
    // 先于 GUI deferred、SPAWN 驱逐及任何应用句柄复制；未识别的词也拒起。
    let Some(grant) = boot_fs(man.id, man.entry, man.fs) else {
        eco_app(console, id, b"fs denied");
        return None;
    };
    // GUI-7：[ui] 验证（fs 检后、console 分岔前——纯读零句柄零清理；
    // 失败隔离：Bad 只打 diag 不拦 spawn，与下方拉起链独立计谓词）。
    let uface = ui_face(
        console,
        id,
        man.ui,
        &icons[..sc.icon_n],
        &views[..sc.views_n],
        bap_off,
    );
    Some((sc, man, grant, uface))
}

/// 系统资产（字库在前、系统符号包在后）的共享只读 VMO：第一次拉起图形进程时造
/// 一次，之后常驻到关机——每次拉起以只读档映进子进程的 [`fontgift::FONT_VA`]，物理
/// 页全系统一份。句柄留本进程：子进程只拿映射、不拿句柄，谁也改不了里面的内容（内核
/// 把叶登记成只读，`vmar_protect` 只降不升）。常量、规划与环境变量见 [`fontgift`]
/// （lib 的纯函数面，规则 17 的「系统字体单源」）。
static mut FONT_VMO: Option<(Handle, fontgift::Gift)> = None;

/// 字库窗口的拉起选项：只读映射。
const FONT_WINDOW_RO: SpawnOpts = SpawnOpts { window_read_only: true, syscall_mask: None };

/// API 1 防绕过底座：按应用身份生成最小 syscall 允许位图（剥夺系统管理/设备/特权号）。
fn app_syscall_mask(grant: FsGrant) -> [u64; 4] {
    let mut w0 = u64::MAX;
    // 剥夺 pager 供页与挂起原语
    w0 &= !((1u64 << 0x21) | (1u64 << 0x23) | (1u64 << 0x24) | (1u64 << 0x3E));
    // 仅已获主端点许可的终端保留进程创建/启动/强杀能力。
    w0 &= !grant.denied_process_calls();
    let mut w1 = u64::MAX;
    // 剥夺 cbox 排液、boot_event、受限态、设备 IRQ/MMIO 与 MicroVM
    w1 &= !((1u64 << (0x42 - 64))
        | (1u64 << (0x43 - 64))
        | (1u64 << (0x4A - 64))
        | (1u64 << (0x4B - 64))
        | (1u64 << (0x71 - 64))
        | (1u64 << (0x72 - 64))
        | (1u64 << (0x73 - 64))
        | (1u64 << (0x77 - 64))
        | (1u64 << (0x78 - 64))
        | (1u64 << (0x79 - 64)));
    let mut w2 = u64::MAX;
    // 剥夺全局策略绑定、遥测打开、远程证明与关机
    w2 &= !((1u64 << (0x83 - 128))
        | (1u64 << (0x84 - 128))
        | (1u64 << (0x85 - 128))
        | (1u64 << (0x88 - 128)));
    // 0xC0..=0xFF 未定义高号全封
    [w0, w1, w2, 0]
}

/// 取系统资产的共享只读 VMO（造过就直接给），返（句柄，里面装了什么）。字库条目
/// 不在、读不出、超帽都返 `None`——字库不是生存面，造不出就不映射，子进程的文字照点阵；
/// 下一次拉起再试。符号包条目不在或读不出只少符号，字库照给。
fn font_vmo() -> Option<(Handle, fontgift::Gift)> {
    // SAFETY: svcmgr 单线程；本静态只在这一处读写。
    if let Some(got) = unsafe { FONT_VMO } {
        return Some(got);
    }
    let got = font_vmo_make()?;
    // SAFETY: 同上。
    unsafe { FONT_VMO = Some(got) };
    Some(got)
}

/// 造系统资产的 VMO，返（句柄，里面装了什么）；失败面见 [`font_vmo`]。符号包读到
/// 一半失败：整枚不要（免得给子进程一段缺尾的包——函数库那头装包时会整包拒收，所以
/// 其实也不致画错，只是白占窗口），下一次拉起连字库一起重造。
fn font_vmo_make() -> Option<(Handle, fontgift::Gift)> {
    let (off, len) = cpio_find(H_ROOTFS, fontgift::FONT_ENTRY)?;
    let symbols = cpio_find(H_ROOTFS, fontgift::SYMBOLS_ENTRY);
    let gift = fontgift::plan(len, symbols.map(|(_, l)| l))?;
    let map_len = gift.vmo_len();
    let mut vmo: Handle = 0;
    if berry_vmo_create(map_len, 0, &mut vmo) != 0 || vmo == 0 {
        return None;
    }
    // 先提交整段、再往里拷（没提交的区间写不进去）：字库落在 VMO 的开头，符号包落在字库
    // 页取整之后。拷贝借 berry-exec 的段字节泵窗（4KiB 一次）——svcmgr 是平像，`.bss` 的
    // 余量以字节计，添不得自己的缓冲。
    if berry_vmo_commit(vmo, 0, map_len) != 0 || !vmo_pump_from_rootfs(H_ROOTFS, off, len, vmo) {
        let _ = berry_handle_close(vmo);
        return None;
    }
    if let (Some((s_off, s_len)), Some((dst_off, _))) = (symbols, gift.symbols) {
        if !vmo_pump_from_rootfs_at(H_ROOTFS, s_off, s_len, vmo, dst_off) {
            let _ = berry_handle_close(vmo);
            return None;
        }
    }
    Some((vmo, gift))
}

/// 单 app 拉起（ADR #43 能力面 + §4.3 生命周期 v0：拉起 → 收口 → reap）。
/// console=true → stdout 直打串口（子自证输出，无收集面）；false → 私有对
/// 端作 fd1/2（hexyl 同形：`channel_pair` 的 spawn 侧交付、收集端留本表
/// ——appquiet 静默活证）。reap 真码 0 才算过：argv0 断言错 → abort(134)
/// → 非零 → 降级行 + `APP ok` 缺失 loud。任何失败 = `eco: app` 行 +
/// false，svcmgr 存活续走（失败隔离：单 app 坏不连坐整批）。
///
/// GUI-7：返回 `(拉起成败, UiFace)` 两独立谓词——[ui] 验证在 net 检后
/// spawn 前（纯读零句柄，无清理面）；验证坏不拦 spawn（失败隔离）。
///
/// SDK-1a：`fs_a` = fsmgr 预拉对 a 侧（§1.2 新序下 app 批窗口 svcmgr 仍
/// 持 `fs_a_h`）；fs 授能不可达值 0 传参由 §5.2 `fs none` 降级路径消化。
///
/// GUI-8 段②（对抗审查 M-C 裁定——§5「reap 异步收尾不阻塞回执」落地）：
/// 返回三元 `(拉起成败, UiFace, Option<AppSpawnTail>)`——spawn Ok 后
/// **收口尾外移**（collect_eof 60s + reap 30s 不再内联）：boot 批同步
/// 消费 `app_reap_tail`（行为零漂——批窗口仍单 app 串行收口）；SPAWN
/// RPC 形把尾入 `APP_CHILDREN` 子表，稳态 loop 探活后异步兑现（回执
/// 即刻——GUI app 分钟级活期不冻 echo/监督）。拉起成败 = spawn 面
/// 谓词（退出真码归收口尾，不进本值）。
///
/// 裁决 B（波 4 W4-RECON §1.7）：`defer_gui=true`（boot 批专用形）对
/// [ui] app 在全部装载守卫与 [ui] 资产验证毕后**不拉起**——入册
/// （APP_SLOTS_TBL 收集槽已定局）+ `app <id> gui deferred` 记账行 +
/// 返回真（计入 `APP ok` 谓词的 deferred 槽）；拉起权移交 launcher
/// 点击（SPAWN RPC 形，本函数 defer_gui=false 路径）。理由：常驻
/// park 形 GUI app 由 boot 批拉起 = app_reap_tail 的 EOF/reap 等待
/// 永悬（rootfs 形 wm 缺席 park / GUI 形常驻帧循环两形皆然）。
///
/// `it_wait` = 回读等待门开（调度审计 S27 取证形，仅开机批按 `opt/berry/itwait`
/// 传真；SPAWN RPC 形恒传 false，不拖住回执与稳态环）。
fn app_launch(
    console: Handle,
    fs_a: Handle,
    defer_gui: bool,
    it_wait: bool,
    id: &[u8],
    bap_off: u64,
    bap_len: u64,
    step: &mut [u8],
    mf: &mut [u8],
    icons: &mut [UiEntry],
    views: &mut [UiEntry],
) -> (bool, UiFace, Option<AppSpawnTail>) {
    // 守卫前缀单源抽出（kill-before-validate 反序修正，2026-11-21 冻结案
    // ——`app_read_guards` 头注）：本函数行为零漂（同守卫同序同行；boot
    // 批与 SPAWN 形同一守卫面，裁决二「守卫单源」字面落实不变）。
    let (sc, man, grant, uface) = match app_read_guards(console, id, bap_off, bap_len, step, mf, icons, views) {
        Some(v) => v,
        None => return (false, UiFace::Absent, None),
    };
    // PS 账本门（见 AppSpawnTail.ledger）：只登记 console=true 的可观测
    // app；静默占位 app 不占 PS_MAX/ps 渲染窗。
    let ledger = man.console;
    // —— 裁决 B 裁决点（波 4 W4-RECON §1.7/§5.4 接线序）：boot 批形对
    //    [ui] app 入册不拉起。置位于 ui_face 后 = [ui] 资产验证
    //    （`APPUI ok` 谓词数据源）与全部装载守卫（type/id/entry/compat/
    //    net + 调用侧验签）照走，仅 spawn 面让渡给 launcher。门 =
    //    [ui] 词（现行最近似 GUI 判别位——裁决 A `ui=["wm","input"]`
    //    能力词落地时本门随批换轨）。返回真 = deferred 槽计入
    //    `APP ok`（裁决 B 落后 n=9 语义 =「拉起子集 ∧ deferred 子集
    //    全过」，W4-RECON §1.7「仍打 9」）。
    if defer_gui && man.ui.is_some() {
        app_gui_deferred(console, id);
        return (true, uface, None);
    }
    // 能力面：console=false 才建私有对（spawn 内 dup RIGHT_SEND 交付 spawn
    // 侧端，原值留本表作收集端）。stack_pages 按 manifest；intent 亦按
    // manifest——Intent M4 透传（ADR #42 两段式第二段的首个消费面）：
    // SpawnSpec.intent 经 berry-exec sched_setattr(0x3C) 落位 Thread
    // 覆盖位，process_start 处消费进 Task 的 intent_declared/effective
    // （调度消费随 M4 带实例化；v1 侧值已进内核可查）。
    let mut out_s: Handle = 0;
    let stdout: Handle = if man.console {
        console
    } else {
        // 约束②（2026-11-22 SETTINGS 尸检）：create 族 -12 降级不 trap——
        // 此刻本表零已建对象（守卫纯读），eco nomem 行（5B ≤ 24B）+ 拒起
        // 返 None（SPAWN 形 err=1 回执——「拒点击」而非全服务连灭）。
        let (s, c) = match channel_pair_try() {
            Some(p) => p,
            None => {
                eco_app(console, id, b"nomem");
                return (false, uface, None);
            }
        };
        out_s = s;
        c
    };
    // env hs[4..6] → GIFT_H[0..2] = [非空可读 VMO, fs]。下文的 rootfs_dup
    // 仅主端授权时才引用 rootfs；Sandbox 为独立的只读零页，绝不交付镜像。
    // Resolve the endpoint from the trusted grant, never from app-provided data.
    let source = if grant == FsGrant::Sandbox { FS_CONTROL.load(Ordering::Relaxed) } else { fs_a };
    let files = match svcmgr::fs_gifts::prepare(grant, H_ROOTFS, source, id, fs_fork_sandbox_rpc) {
        Ok(pair) => pair,
        Err(why) => {
            eco_app(console, id, why);
            if out_s != 0 {
                let a = berry_handle_close(out_s);
                let b = berry_handle_close(stdout);
                if a != 0 || b != 0 {
                    trap();
                }
            }
            return (false, uface, None);
        }
    };
    let wants_fs = files.is_some();
    let ([rootfs_dup, fs_dup], sandbox_txid) = files.unwrap_or(([0, 0], 0));
    // The runtime-isolation fixture consumes the existing extras[2] slot.  It
    // is minted only for a sandbox grant under the explicit UserDebug sentinel;
    // production and ordinary app launches retain the exact prior gift layout.
    let debug_cli = if grant == FsGrant::Sandbox && man.ui.is_none() && runtime_debug_requested() {
        runtime_debug_gift().unwrap_or(0)
    } else {
        0
    };
    // —— GUI 通道授权（波 4 侦察 §二起接线；K1 per-app 通道化换轨）：
    //    [ui] 词在场的 app 建专属 wm 通道——`channel_pair()` 新建对
    //    （srv=本端随行迁给 wmd、cli=交接端给 app）+ attach RPC
    //    （wm_attach_rpc：控制端临时 dup、ack 在 cli 端收 = 双向验证已
    //    通）→ cli 落 gifts 槽位。共享 WMD_CLI_DUP 单 FIFO 多读者应答
    //    互截（「submit ack bad」断链本尊）的缺陷面就此退役；input 端
    //    同样不共享（见下方「输入通道对」）。门 = [ui] ∧ WMD_CLI_DUP≠0：manifest type
    //    无 gui 分类（app/driver 两值域——ADR #82），[ui] 节 = 现行最近
    //    似的 GUI 判别位；rootfs 形/裸相 wmd 未起恒缺席（rootfs smoke
    //    现状零漂）。APPQUIET 无 [ui] 不入此面——其 lifecycle absent
    //    探针断言 GIFT_H[0]==0（berry-libc lifecycle.rs 零义务兼容律），
    //    槽位一占即 assert 炸连坐 `APP ok n=`。console app（APPDEMO 带
    //    [ui]）照授——app 侧无访问器即惰性无害（v1 统一简化）。attach
    //    失败面整体拒起 loud——**禁回退共享 dup**（回退 = 互截缺陷
    //    复活）。
    //    input 端不共享：INPUT_A 是 inputd 的共享服务端，多消费者单 FIFO 应答互截是定谳禁例形；
    //    经本函数拉起的 [ui] 应用各得一对专属输入通道（见下方「输入通道对」）。
    let wants_gui = man.ui.is_some();
    let wmd_src = WMD_CLI_DUP.load(Ordering::Relaxed);
    // The native desktop has its own trusted USB event source. Applications
    // still get only their private endpoint, never the raw HID channel.
    let has_input = INPUT_A.load(Ordering::Relaxed) != 0 || DESKTOP_KEYS.load(Ordering::Relaxed) != 0;
    // slot 布局（前缀紧致律——berry-exec「零 0 洞」与 libc io.rs GIFT_H
    // 按位落种的对偶）：wants_fs = [rootfs, fs, cli?]（cli 落 [2]——
    // berry-libc wm_present_h）或满配 [rootfs, fs, cli, input]；!wants_fs =
    // 恰 [cli]（wm_cli_h() = [0]——settings 链 berry-launcher 镜像位）或
    // 满前缀 [cli, 占位, 占位]（[1]/[2] = dup(cli) 自有别名），输入位
    // 同样是 [3]（libc input_h() = GIFT_H[5]）。输入位只在专属通道对
    // 建成时装（INPUT_A 在位 ∧ wm 面成立）。
    let mut wm_cli: Handle = 0;
    let mut wm_det: Handle = 0;
    let mut wm_srv_id: u32 = 0;
    let mut wm_sid: u16 = 0;
    let in_dup: Handle = 0;
    let mut gui_ph0: Handle = 0;
    let mut gui_ph1: Handle = 0;
    // 输入通道对（简报 S5）：in_cli = 交给应用的客户端那端（随礼物迁移），
    // in_srv = 本进程留的服务端那端（记进收口尾，回执时 dup 一份随行交
    // 启动器）。0 = 没建。
    let mut in_cli: Handle = 0;
    let mut in_srv: Handle = 0;
    if wants_gui && wmd_src != 0 {
        // 约束②同 out 对站：wm 对 create -12 → fs dup（已建面）+ out 对
        // best-effort 回收（`let _ =`——fs 半途失败关 rootfs_dup 同先例；
        // 降级路零 trap）后 eco nomem 拒起。
        let (mut wm_srv, cli) = match channel_pair_try() {
            Some(p) => p,
            None => {
                if sandbox_txid != 0 && !fs_release_sandbox_rpc(sandbox_txid) {
                    eco_app(console, id, b"fs release");
                }
                if wants_fs {
                    let _ = berry_handle_close(rootfs_dup);
                    let _ = berry_handle_close(fs_dup);
                }
                eco_app(console, id, b"nomem");
                if out_s != 0 {
                    let _ = berry_handle_close(out_s);
                    let _ = berry_handle_close(stdout);
                }
                return (false, uface, None);
            }
        };
        let mut bad = false;
        let mut attached = false;
        // ① cli 自留 dup（app_reap_tail 死亡面 DETACH 的发送/回收端——
        //    R4 到达通道寻址；gift 原柄给 app 前自留）。
        if berry_handle_duplicate(cli, RIGHT_SEND | RIGHT_RECV, &mut wm_det) != 0 {
            bad = true;
        }
        // ② 控制端临时 dup（sub_dup 先例——用毕即关；SEND 单权：ack 走
        //    cli 端，控制端零收面）。
        let mut ctl: Handle = 0;
        if !bad && berry_handle_duplicate(wmd_src, RIGHT_SEND, &mut ctl) != 0 {
            bad = true;
        }
        // ③ attach RPC（wm_srv 过此调用即归 RPC 收口——发送败 RPC 内
        //    close、发送成随帧 take；置 0 = 下方失败清理面恒零外泄）。
        if !bad {
            match wm_attach_rpc(ctl, wm_srv, cli, gp::WM_ROLE_APP) {
                Ok((id, sid)) => {
                    wm_srv_id = id;
                    wm_sid = sid;
                    attached = true;
                }
                Err(()) => bad = true,
            }
            wm_srv = 0;
        }
        if ctl != 0 && berry_handle_close(ctl) != 0 {
            trap();
        }
        // ④ 占位 dup（[1]/[2] = dup(cli) 自有别名，!wants_fs 形才建）：输入位 [3] 在礼物数组末尾，
        //    前面不能有 0 洞（berry-exec「零 0 洞」前缀律），所以 INPUT_A 在位时把 [1]/[2] 撑满，输入位才装得进。
        //    **占位 dup 掩码必须保 RIGHT_TRANSFER**（berry-exec env 块 send 预检律）：占位柄随 gifts[1]/[2]
        //    进 channel_send 随行迁移，内核逐柄验 TRANSFER——去位即 -EACCES(-13) 反杀本进程（G1.5 全服务连灭，
        //    2026-11-19 云桌面 CONTACTS 点击实抓：x0=-13/nhandles=8/plen=13）。
        if !bad && has_input {
            let pref_ok = if wants_fs {
                true
            } else {
                berry_handle_duplicate(cli, RIGHT_SEND | RIGHT_TRANSFER, &mut gui_ph0) == 0
                    && berry_handle_duplicate(cli, RIGHT_SEND | RIGHT_TRANSFER, &mut gui_ph1) == 0
            };
            if !pref_ok {
                bad = true; // 占位 dup 败 = 满前缀不可达，loud 拒起（重做门前缀面必须完整）
            }
        }
        if bad {
            // 半途失败：已建面（对/det/占位）全量回收 + fs dup 连带
            // （构建序反序——fs 半途失败关 rootfs_dup 同款）+ out 对
            // （console=false 已分岔面）。loud 拒起不拦系统：app 侧走
            // 「wm absent」park 自述（fs "fs dup" 路同形）。attach 已
            // 成路（④ 败）先 DETACH 回收 wmd 槽——best effort，失败
            // 残留 = v1 安全向（帽 8）。
            if attached && !wm_detach_rpc(wm_det) {
                eco_app(console, id, b"wm detach"); // 9B ≤ 24B
            }
            for h in [wm_srv, wm_det, cli, in_dup, gui_ph0, gui_ph1] {
                if h != 0 && berry_handle_close(h) != 0 {
                    trap();
                }
            }
            if wants_fs {
                if sandbox_txid != 0 && !fs_release_sandbox_rpc(sandbox_txid) {
                    eco_app(console, id, b"fs release");
                }
                if berry_handle_close(rootfs_dup) != 0 || berry_handle_close(fs_dup) != 0 {
                    trap();
                }
            }
            // 分诊行：attach 链败（含①②dup）vs attach 后的占位 dup 败。
            eco_app(console, id, if attached { b"gui dup" } else { b"wm attach" });
            if out_s != 0
                && (berry_handle_close(out_s) != 0 || berry_handle_close(stdout) != 0)
            {
                trap();
            }
            return (false, uface, None);
        }
        wm_cli = cli;
    }
    // —— 输入通道对（简报 S5）：wm 面成立且 inputd 在位才建——客户端那端随礼物进应用的输入槽
    //    （extras[3] → input_h()），服务端那端记进收口尾、回执时 dup 一份随行交启动器代答
    //    INPUT_POLL。建不出对就不装输入位、照常拉起（应用是静态页），打一行诊断，不 trap
    //    （内核通道资源枯竭不升格成 init 自陷）。boot 批（[ui] 应用入册不拉起）与无 wm 面
    //    的应用到这里 wm_cli 为 0，不建。
    if wm_cli != 0 && has_input {
        let (s, c) = app_input_pair(console, id);
        in_srv = s;
        in_cli = c;
    }
    // gift 数组前置绑定（E0716：字面数组临时值撑不过 SpawnSpec 借用窗）；
    // 无 GUI 面 = 现 fs 双端（或零端）原形。前缀截断纪律（launcher_
    // assemble / bsh netd-input 条款同源）：wants_fs 最大 [rootfs, fs,
    // cli, input]；!wants_fs 恰 [cli] 或满前缀 [cli, 占位, 占位, input]
    // （INPUT_A 在位才撑满前缀）；输入位 [3] 只在专属通道对建成时装。
    let mut gifts = [0 as Handle; 5];
    let gifts: &[Handle] = if wants_fs {
        gifts[0] = rootfs_dup;
        gifts[1] = fs_dup;
        if wm_cli != 0 {
            gifts[2] = wm_cli;
            let n = if in_cli != 0 {
                gifts[3] = in_cli;
                4
            } else {
                3
            };
            &gifts[..n]
        } else {
            if debug_cli != 0 {
                gifts[2] = debug_cli;
                &gifts[..3]
            } else {
                &gifts[..2]
            }
        }
    } else if wm_cli != 0 {
        gifts[0] = wm_cli;
        if gui_ph0 != 0 {
            // 满前缀形占位（[1]/[2] = cli 自有别名，服务于满前缀语义
            // ——见 ④ 注）。占位别名落 env 位 [5]/[6] → libc GIFT_H[1]/
            // [4]（fs_h/wm_present_h 同槽族）——!wants_fs app 禁读这两槽：
            // 读到的是 wm cli 别名非 0 假在场，非 fs/present 端点（对抗
            // 审查 P3 钉板）。gui_ph0≠0 ⟹ gui_ph1≠0 同批成对，零 0 洞保形。
            gifts[1] = gui_ph0;
            gifts[2] = gui_ph1;
            let n = if in_cli != 0 {
                gifts[3] = in_cli;
                4
            } else {
                3
            };
            &gifts[..n]
        } else {
            &gifts[..1]
        }
    } else {
        &[]
    };
    // 图形应用带系统字库（fontgift 头注）：启动前把共享的只读字库 VMO 映射进子进程的
    // 固定地址，范围经环境变量告知。
    let font = if man.ui.is_some() { font_vmo() } else { None };
    let font_env: &[&[u8]] = match &font {
        Some((_, gift)) => gift.env_lines(),
        None => &[],
    };
    let spawned = spawn_rootfs_elf_with(
        H_ROOTFS,
        &SpawnSpec {
            name: man.entry.as_bytes(),
            data_off: bap_off + sc.elf_off,
            data_len: sc.elf_len,
            stdout,
            stack_pages: man.stack_pages as u64,
            // stdin 无数据面（hello/vprobe 同款——appdemo/appquiet 都不读
            // fd0）。SDK-1a：extras 非空须 stdin 槽在位（berry-exec 契约
            // :446-449 assert），零长 feed = 纯槽位占位无数据——判据从
            // wants_fs 改 gifts 非空（GUI 面 !wants_fs 也须在席）。
            stdin_feed: if gifts.is_empty() { None } else { Some(&[]) },
            stdin_handle: None,
            args: &[],
            extra_gifts: gifts,
            mmio_vmo: font.map(|(h, _)| h),
            mmio_va: if font.is_some() { fontgift::FONT_VA } else { 0 },
            // Intent M4：manifest 声明值透传（六档 u8 判别值镜像
            // sched/src/intent.rs——berry-manifest Intent 形状钉子）。
            // 0 = 零漂（berry-exec 该值才发 setattr）。
            intent: man.intent as u8,
            force_eager: false,
            env: font_env,
            boot_role: false,
        },
        SpawnOpts { window_read_only: FONT_WINDOW_RO.window_read_only, syscall_mask: Some(app_syscall_mask(grant)) },
    );
    match spawned {
        Err(()) => {
            // A spawn failure can happen before gifts migrate (Fresh) or
            // after they were queued (Migrated).  In both cases the fsmgr
            // lease is independent of the child and must be explicitly
            // compensated before this path returns.
            if sandbox_txid != 0 && !fs_release_sandbox_rpc(sandbox_txid) {
                eco_app(console, id, b"fs release");
            }
            // spawn Err 默认全在 env send 前（berry-exec 契约）：本表零
            // take，fresh 私有对原值都在——关掉（vblk Err-path close 同款
            // 纪律）。**约束②（2026-11-22 SETTINGS 尸检）nomem 例外形**：
            // spawn 内 create 族 -12 降级 Err，gifts 收口义务两形分治
            //（spawn_nomem_take 判别，读后即清）——Fresh（process_create
            // 帽/env 对/stdin 对站，env send 前退场）gifts 原值都在表，
            // 照旧全量显式关；Migrated（process_start 装配败站，env send
            // 后退场）gifts 已随 channel_send 迁移进通道消息，本表旧值
            // 失效（close = -EBADF 即 trap）——零收口。子面（hp/hv/ht/
            // 窗/栈 VMO/env 对/in_s）两形都已在 spawn 内
            // spawn_nomem_exit 全量 best-effort 回收。
            let nomem = spawn_nomem_take();
            let skip_gifts = nomem == Some(SpawnNomem::Migrated);
            if !skip_gifts && wants_fs {
                if berry_handle_close(rootfs_dup) != 0 || berry_handle_close(fs_dup) != 0 {
                    trap();
                }
            }
            if !skip_gifts && debug_cli != 0 && berry_handle_close(debug_cli) != 0 {
                trap();
            }
            if wm_det != 0 {
                // 两形共面：wm_det 未迁移恒在本表——DETACH 回收 wmd apps 槽
                //（nomem 形 attach 已成，不收即每拒一次漏 1 帽位）+ close。
                if !wm_detach_rpc(wm_det) {
                    eco_app(console, id, b"wm detach"); // 9B ≤ 24B
                }
                if berry_handle_close(wm_det) != 0 {
                    trap();
                }
            }
            if !skip_gifts && wm_cli != 0 && berry_handle_close(wm_cli) != 0 {
                trap();
            }
            // in_dup 恒 0（历史占位变量）——此分支不可达但保留清理面结构。
            if !skip_gifts && in_dup != 0 && berry_handle_close(in_dup) != 0 {
                trap();
            }
            // 输入通道对：客户端那端在礼物数组里（未迁移形仍在本表），服务端那端恒在本表。
            if !skip_gifts && in_cli != 0 && berry_handle_close(in_cli) != 0 {
                trap();
            }
            if in_srv != 0 && berry_handle_close(in_srv) != 0 {
                trap();
            }
            // 占位别名收口（对抗审查 CONFIRMED：spawn Err 面零 take——
            // !wants_fs 形 [1]/[2] 的 dup(cli) 别名仍在本表，漏关即每次
            // 失败泄漏 2 槽；GUI 块 bad 路六枚全量枚举的同款补齐）。nomem
            // Migrated 形已迁移——同上零收口。
            if !skip_gifts && gui_ph0 != 0 && berry_handle_close(gui_ph0) != 0 {
                trap();
            }
            if !skip_gifts && gui_ph1 != 0 && berry_handle_close(gui_ph1) != 0 {
                trap();
            }
            if ledger {
                ps_reg(id, psp::STATE_SPAWNFAIL, 0);
            }
            // nomem 分诊行 5B / elf bad 7B，均 ≤ 24B eco 帽。
            eco_app(console, id, if nomem.is_some() { b"nomem" } else { b"elf bad" });
            if out_s != 0
                && (berry_handle_close(out_s) != 0 || berry_handle_close(stdout) != 0)
            {
                trap();
            }
        }
        Ok(child) => {
            // SDK-1a §5.2 步骤 7：fs 两 dup 已被 take 随 env 块迁移（子表
            // 所有）——本表勿关（旧值已失效，关 = -EBADF；bsh arm 同款
            // 注释义务）。GUI 面：wm_cli、占位别名与输入通道的客户端那端
            // 同律随 extras take 迁入；
            // wm_det（cli 自留 dup）+ wm_srv_id + in_srv（输入通道服务端）
            // 留本表随尾账走 reap 面。
            if ledger {
                ps_reg(id, psp::STATE_ALIVE, 0);
            }
            // Intent M4 透传验证面：经 sched_getattr 从内核读回子线程
            // effective intent（merge(Process 默认, Thread 覆盖)——与
            // process_start 消费进 Task.intent_declared/effective 的是同一
            // 份值）→ eco 观测行 `it XX`（十六进制档位）。内核侧状态读回
            // 非自回声——行值 ≠ manifest 声明即断链。ht 恒持 INSPECT
            // （thread_create 出生授位），getattr 失败 = 链断 trap（A-3
            // 口径）。唯一例外 BERRY_ERR_BAD_STATE：子在读回之前已退（内核对
            // 已退目标返 -EBADSTATE——调度审计 S27），属合法时序不是链断，打
            // `it --` 放行不 trap。`it_wait` 真（仅开机批取证形）时先等子线程
            // TERMINATED，使这一支可重复命中；SPAWN 形恒 false。
            if it_wait {
                let mut obs = 0u64;
                if berry_object_wait_one(
                    child.ht,
                    SIGNAL_TERMINATED,
                    now() + IT_WAIT_CAP_NS,
                    &mut obs,
                ) == 0
                    && obs == SIGNAL_TERMINATED
                {
                    IT_WAIT_N.fetch_add(1, Ordering::Relaxed);
                } else {
                    IT_WAIT_TO.fetch_add(1, Ordering::Relaxed);
                }
            }
            let mut ra = berry_sys::SchedAttr {
                size: core::mem::size_of::<berry_sys::SchedAttr>() as u32,
                ..berry_sys::SchedAttr::default()
            };
            let grc = berry_sched_getattr(child.ht, &mut ra);
            if grc == BERRY_ERR_BAD_STATE {
                if it_wait {
                    IT_DASH_N.fetch_add(1, Ordering::Relaxed);
                }
                eco_app(console, id, b"it --");
            } else {
                if grc != 0 {
                    trap();
                }
                let mut hx = [0u8; 8];
                sigproto::hex8_encode(&mut hx, ra.intent as u64);
                let it_line = [b'i', b't', b' ', hx[6], hx[7]];
                eco_app(console, id, &it_line);
            }
            // M-C γ-分：收口尾不在此兑现——原值打包随三元返（boot 批同步
            // 消费 / SPAWN 形入 APP_CHILDREN 异步）。id 拷贝 owned（tail
            // 存活越出本帧，&id 借用撑不过——AppSlot 同款 [u8; ID_MAX]
            // 定宽）。
            let mut tid = [0u8; ID_MAX];
            tid[..id.len()].copy_from_slice(id);
            // 拉起时刻单点取样：入表序（spawn_ns）与首触时刻（last_touch_ns）
            // 同值起算（LRU 驱逐选老序——使用信号刷新归 already-alive 路，
            // 见 AppSpawnTail 字段注）。
            let spawn_at = now();
            return (
                true,
                uface,
                Some(AppSpawnTail {
                    child,
                    out_s,
                    // console=true：子表持 console 原值，本表零收口面（
                    // 勿关 console）；console=false：原值 c 留尾。
                    stdout_c: if out_s != 0 { stdout } else { 0 },
                    ledger,
                    id: tid,
                    id_len: id.len(),
                    eof_seen: false,
                    // per-app wm 通道自留面（K1）：reap 死亡面 DETACH 用。
                    wm_det,
                    wm_srv_id,
                    wm_sid,
                    // 输入通道服务端（简报 S5）：回执随行 dup 的源；reap 面关。
                    input_srv: in_srv,
                    // `$appdata` lease generation; release is idempotent and
                    // runs at the start of app_reap_tail.
                    sandbox_txid,
                    // 入表时刻（记账面——见字段注）。
                    spawn_ns: spawn_at,
                    // 首触时刻 = 拉起时刻（LRU 驱逐选老序源——使用信号
                    // 刷新归 already-alive 路，见字段注）。
                    last_touch_ns: spawn_at,
                    tail: [0; APP_TAIL_SZ],
                    tail_len: 0,
                    diag: apptail::SteadyDiag::new(),
                    win_seen: false,
                    nowin_reported: false,
                    nowin_tries: 0,
                }),
            );
        }
    }
    (false, uface, None)
}

/// 墓碑表记入（§4：upsert——同 id 覆写旧槽并 close 旧 svmo，二次墓碑不
/// 双槽；满 8 淘汰 epoch 最小槽〔LRU〕并 close 其 svmo 真回收）。epoch =
/// 全局自增记入序。记入条件由调用方执法（reap 真码 0 ∧ blob BTMB 验）。
/// SAFETY: tomb_selftest 单线程 boot 路独占——本 fn 唯一调用方。
fn tomb_put(id: &[u8], svmo: Handle) {
    // id 零垫 24B（帽内截断——v0 id 恒 7B）。
    let mut key = [0u8; 24];
    let n = id.len().min(24);
    key[..n].copy_from_slice(&id[..n]);
    // SAFETY: 单线程独占（同 TOMB_TBL 头注）。
    let tbl: &mut [TombSlot] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TOMB_TBL) as *mut TombSlot,
            8,
        )
    };
    // 单遍扫：同 id 查重 / 首空槽 / epoch 最小（LRU victim）。
    let mut same: Option<usize> = None;
    let mut free: Option<usize> = None;
    let mut min_epoch = u64::MAX;
    let mut lru = 0usize;
    for i in 0..8 {
        if tbl[i].svmo == 0 {
            if free.is_none() {
                free = Some(i);
            }
            continue;
        }
        if tbl[i].id == key {
            same = Some(i);
            break; // upsert 保证同 id 必唯一——早退
        }
        if tbl[i].epoch < min_epoch {
            min_epoch = tbl[i].epoch;
            lru = i;
        }
    }
    let (slot, old) = match same {
        Some(i) => (i, tbl[i].svmo),
        None => match free {
            Some(i) => (i, 0),
            None => (lru, tbl[lru].svmo),
        },
    };
    if old != 0 && old != svmo && berry_handle_close(old) != 0 {
        trap(); // 覆写/淘汰回收面破缺 = 表账异常，loud
    }
    // SAFETY: 同上单线程。
    unsafe { TOMB_EPOCH += 1 };
    let epoch = unsafe { core::ptr::addr_of!(TOMB_EPOCH).read() };
    tbl[slot] = TombSlot { id: key, svmo, epoch };
}

/// 墓碑表取档出表（§4 钉序「取档即出表」）：清槽 + close svmo（blob 随
/// 复活者末柄回收——弃档面同 op）。返 false = 槽不在（自陷级账错——put
/// 后必在）。SAFETY: 同上单线程独占。
fn tomb_take(id: &[u8]) -> bool {
    let mut key = [0u8; 24];
    let n = id.len().min(24);
    key[..n].copy_from_slice(&id[..n]);
    // SAFETY: 单线程独占（同 TOMB_TBL 头注）。
    let tbl: &mut [TombSlot] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(TOMB_TBL) as *mut TombSlot,
            8,
        )
    };
    for i in 0..8 {
        if tbl[i].svmo != 0 && tbl[i].id == key {
            let h = tbl[i].svmo;
            tbl[i] = TOMB_SLOT_ZERO;
            return berry_handle_close(h) == 0;
        }
    }
    false
}

/// SPAWN 收口尾载荷（M-C γ-分）：`app_launch` spawn Ok 后的异步收口包——
/// boot 批同步消费、SPAWN RPC 形入 `APP_CHILDREN` 子表由稳态探活兑现。
/// app-1 段 b-1：墓碑协议 v0 自验（`docs/app-1实施设计草案-v1.2.md` §4
/// ——b-1/b-2 唯一基准；段 a freeze-first 序列续接 pause(save)→记表→
/// relaunch 读档复活）。序列（确定性状态谓词，非竞速）：cpio 直查
/// selftest/ 位（D1：APPTOMB 不入 app/ 收集 = 零漂移；miss 静默 return）
/// → 预建 state VMO（64KiB 定尺寸 = blob 帽结构性执法）→ spawn（双
/// gift：extras[4]=lifecycle 端 B、extras[5]=state VMO dup〔R|W——v1.2 §4
/// 放弃只读收紧〕、stdin_feed 直传零长——M1）→ 通道收 UP → drain 在途
/// beat → `berry_process_suspend(hp,0)`（仅 -EBUSY 退避重试——D4）→ 8s
/// 窗通道零收（冻结进程不跑 = 无 BEAT；drain 后开窗，冻结前在途一拍不
/// 误报）→ WAKE 臂（AM-1.5：冻结窗 send PROBE 探针 → `object_wait_one
/// (token, SIGNAL_WAKE_PENDING)` 收通知 → close(token) 解冻〔Q1「唤醒即
/// 解冻」默认策略演示〕）→ 发 TAG_RESUME 帧收 TAG_RESUMED ∧ TAG_PROBED
/// 双旗（D2 消息化，帽 5s liveness 口径）→ `FROZEN ok n=1` →
/// `WAKE ok n=1` → PAUSESV1
/// （thaw-then-pause 前置不变式：此刻目标 freeze_depth=0）→ 10s deadline
/// 帽收 SAVED → reap 真码 0 + blob BTMB 验 → 墓碑表记入 → relaunch（新
/// lc 对 + 槽 svmo dup(R|W) 授子，复用首轮 bap_scan/manifest 果）→ 收
/// TAG_RESTORED（counter 续接 = saved+1）→ reap 真码 0 → 出表（取档即
/// 出表）→ `TOMB ok n=1`。三标记独立判（app-0 先例互不连坐——本流程串行
/// 共用一次生命周期，§3 取前者；WAKE 判据不含 RESUMED、FROZEN 判据不含
/// PROBED，任一缺不连坐他标）。任一步降级 = eco 行 + 同款收口（含
/// state VMO/槽回收）+ 标记缺席（smoke FAIL）。
fn tomb_selftest(console: Handle, step: &mut [u8], mf: &mut [u8], icons: &mut [UiEntry], views: &mut [UiEntry]) {
    // lifecycle 消息（TAG 族编码——app-2 刀2 双源镜像消亡：svcmgr 常量块
    // 升唯一权威在册，apptomb 侧 const 块退役、经 berry-libc 消费同值）：
    // 8B 定长 tag+pad+counter LE。
    const MSG: usize = 8;
    const TAG_UP: u8 = 1;
    // TAG_BEAT 在位声明（b-1 起 wait_frame 收帧臂需按 tag 跳过心跳噪声
    // ——不再只是「抽干不区分」；常量面同 TAG 族注：唯一权威在册）。
    const TAG_BEAT: u8 = 2;
    const TAG_RESUMED: u8 = 3;
    const TAG_RESUME: u8 = 4;
    // 段 b 面（v1.2 §4）：复活上报 / pause(save) 下行 / 保存回执。
    const TAG_RESTORED: u8 = 5;
    const TAG_PAUSESV1: u8 = 6;
    const TAG_SAVED: u8 = 7;
    // AM-1.5 WAKE 臂（Q1「唤醒即解冻」消费闭环）：冻结窗探针下行 tag 8 /
    // 回环回执 tag 9（tag 族 1-7 已占；同 TAG 族注口径——svcmgr 常量块
    // 唯一权威在册，apptomb 侧镜像已消亡）。
    const TAG_PROBE: u8 = 8;
    const TAG_PROBED: u8 = 9;
    const UP_CAP_NS: u64 = 10 * 1_000_000_000;
    const WIN_NS: u64 = 8 * 1_000_000_000; // TCG 放宽（≥3 心跳周期）
    // D2：RESUME 帽 5s 对齐 liveness 口径（app 拍周期 2s + 投递余量；仅
    // 活性兜底，非测量判据）。
    const RESUME_CAP_NS: u64 = 5 * 1_000_000_000;
    // §4 pause deadline：10s、起算 = appd 发出时刻（点对点 clock，含通道
    // 投递等待；app 侧预算 poll 型 ≥1 轮询周期 = 2s 心跳自留 ≥2s 余量）。
    // 值同规范 §4.1-1；v2 真策略按 intent 分档复核。
    const PAUSE_CAP_NS: u64 = 10 * 1_000_000_000;
    // relaunch 收 restored 帽（§6 谓词链；SAVED 同款量级——复活链 worst
    // = spawn + 启动判读 + RESTORED 即发 ≪ 10s）。
    const RESTORE_CAP_NS: u64 = 10 * 1_000_000_000;
    // AM-1.5 wake-pending 通知位（内核 `kernel/src/suspend.rs` 单源镜像：
    // 内核派生低 32 位域第 4 位，与 READABLE(1<<0)/WRITABLE(1<<1)/
    // TERMINATED(1<<2) 同域不重叠。abi.toml/berry-sys 归库挂 A 头注同名
    // 义务（消费臂收口刀再生——经 abi-gen 会再生产 kernel/ 产物，非本刀
    // 域），此处镜像 const 消费：值漂移由内核 WAKEP-K ktest + 本 WAKE 臂
    // 双兜底）。
        // WAKE 通知帽：send 收敛点在 berry_channel_send 返回前同步置位 +
    // 广播（内核 syscall.rs AM-1.5 注），wait 命中即回——2s 纯活性兜底
    // 非测量判据（RESUME_CAP 同口径）。
    const WAKE_CAP_NS: u64 = 2 * 1_000_000_000;
    // state blob 头（§4/§7）：12B 定长 {magic u32 LE, ver u8=0, hlen u8=12,
    // rsv u16=0, counter u32 LE}——svcmgr 常量块唯一权威在册（app-2 刀2
    // 双源镜像消亡，apptomb 侧手排退役）；12B/ver=0/hlen=12 为 v0 档，
    // v1 hlen=32 读者按 hlen 分派——app-2 §3.2。
    const BTMB_MAGIC: u32 = u32::from_le_bytes(*b"BTMB");
    // state VMO 定尺寸（§7 帽 = blob 帽：结构性执法——越写物理不可，比
    // 「appd 执法」更强）。
    const STATE_VMO_SZ: u64 = 64 * 1024;

    // ① cpio 直查 selftest/ 专用位（D1：APPTOMB 不入 app/ 前缀 = 不进走查
    // 收集 = APP_SLOTS/APP_LIST/boot 批全零漂移；复用主走查同款流式解析
    // 重扫 H_ROOTFS——berry-exec STEP_WIN 独立于本 fn 的 step 窗）。miss =
    // 裸相/无 selftest 位拓扑：静默 return 零扰动（标记缺席面归 smoke 门）。
    let Some((off, len)) = cpio_find(H_ROOTFS, b"selftest/APPTOMB.bap") else {
        return;
    };

    // ② lifecycle 对 + bap 解析 + 双守卫（app_launch 同款）。
    let (lc_a, lc_b) = channel_pair();
    let mut entry_name = [0u8; ENTRY_MAX];
    let sc = match bap_scan(step, mf, &mut entry_name, icons, views, off, len) {
        Ok(sc) => sc,
        Err(why) => {
            eco_note(console, why);
            if berry_handle_close(lc_a) != 0 || berry_handle_close(lc_b) != 0 {
                trap();
            }
            return;
        }
    };
    let man = match berry_manifest::parse(&mf[..sc.mf_len]) {
        Ok(m) => m,
        Err(e) => {
            eco_note(console, e.reason_str().as_bytes());
            if berry_handle_close(lc_a) != 0 || berry_handle_close(lc_b) != 0 {
                trap();
            }
            return;
        }
    };
    // 自测首启与墓碑复活共用这次解析；专用槽仅交付 lifecycle/state，不承接 fs。
    if man.id.as_bytes() != *b"APPTOMB" || man.entry.as_bytes() != &entry_name[..sc.entry_len]
        || man.fs.is_some()
    {
        eco_note(console, b"tomb guard");
        if berry_handle_close(lc_a) != 0 || berry_handle_close(lc_b) != 0 {
            trap();
        }
        return;
    }

    // ②' state VMO 预建（§4：appd 建本体、spawn 迁 dup、reap 后本体入表）
    // 。options=0 立法：权利非 create 入参——options 只认 VMO_OPT_DEMAND
    // 且 RIGHT_READ(bit0) 恰撞 DEMAND 位，照抄「READ|WRITE 入参」会静默
    // 建成 demand VMO（v1.2 §4 坑注）；创建者自动持 R|W|MAP|DUP。commit
    // 全幅（M2 修：零页建账，未 commit 首写/首读返 -EBADSTATE——thr/dpg
    // 自验 create+commit 同款序）。
    let mut svmo: Handle = 0;
    if berry_vmo_create(STATE_VMO_SZ, 0, &mut svmo) != 0
        || svmo == 0
        || berry_vmo_commit(svmo, 0, STATE_VMO_SZ) != 0
    {
        eco_note(console, b"tomb svmo");
        if berry_handle_close(lc_a) != 0 || berry_handle_close(lc_b) != 0 {
            trap();
        }
        return;
    }
    // 授子 dup（最小面 R|W：启动判读要 READ、pause(save) 要 WRITE；MAP/DUP
    // 不授；TRANSFER 保位——dup 结果随 env gift[5] channel_send 迁交。
    // relaunch 轮同面——v1.2 §4 放弃只读收紧：复活者再入 pause(save)
    // 循环需写权，循环天然闭合）。
    let mut st_dup: Handle = 0;
    if berry_handle_duplicate(svmo, RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, &mut st_dup) != 0
        || st_dup == 0
    {
        eco_note(console, b"tomb svmo");
        if berry_handle_close(lc_a) != 0
            || berry_handle_close(lc_b) != 0
            || berry_handle_close(svmo) != 0
        {
            trap();
        }
        return;
    }

    // ③ spawn（双 gift——v1.2 §4 装配面立法：**仅 tomb_selftest 显式
    // spawn 通道装配**，boot 批 app_launch 与 SPAWN RPC 恒不装（fs_gifts
    // 固占槽位、带 fs 词 app 结构性冲突）；gift[4] = lifecycle 端 B fresh
    // 迁入、gift[5] = state VMO dup 迁入；stdin_feed=Some(&[]) 直传——M1：
    // extras 在位断言要求 stdin 槽；console 诊断 = spawn stdout 面，不进
    // 判据〔H1〕）。
    let gifts = [lc_b, st_dup];
    let child = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: man.entry.as_bytes(),
            data_off: off + sc.elf_off,
            data_len: sc.elf_len,
            stdout: console,
            stack_pages: man.stack_pages as u64,
            stdin_feed: Some(&[]),
            stdin_handle: None,
            args: &[],
            extra_gifts: &gifts,
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            eco_note(console, b"tomb spawn");
            // Err 早退面 extra_gifts 未迁移——两端 + state dup 都关（svmo
            // 本体同收——尚未入表，无槽账联动）。
            if berry_handle_close(lc_a) != 0
                || berry_handle_close(lc_b) != 0
                || berry_handle_close(st_dup) != 0
                || berry_handle_close(svmo) != 0
            {
                trap();
            }
            return;
        }
    };
    // spawn Ok：lc_b + st_dup 已随 env 块迁入子进程——本侧持 lc_a + svmo
    // 本体（dup 与本体同 VMO 两柄：子写 = 本体可见，R2 首验点——vblk
    // 数据面同构先例）。

    // ④ 收 UP（通道判据起点；超时 = app 未活或通道面破）。嵌套 fn（非闭包
    // ——闭包捕 msg 借用会与 ⑤ drain 循环冲突）。
    fn recv_tag(lc: Handle, buf: &mut [u8; MSG], cap_ns: u64) -> Option<u8> {
        let mut obs = 0u64;
        if berry_object_wait_one(lc, SIGNAL_READABLE, now() + cap_ns, &mut obs) != 0 {
            return None;
        }
        let mut nb = buf.len();
        let mut nh = 0usize;
        if berry_channel_recv(lc, buf.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh) != 0
            || nb < 1
        {
            return None;
        }
        Some(buf[0])
    }
    // 段 b 收帧（带 counter 对账）：等 want tag（deadline 连续不重臂），在途
    // BEAT 心跳噪声跳过续等——D2 两拍循环后 app 醒拍先 BEAT 后处理下行帧，
    // SAVED/RESTORED 前必有残余 BEAT 在队，等首帧会假红；他 tag（协议破缺/
    // 降级面，如坏档弃档后全新启动的 UP）与超时返 None。
    fn wait_frame(lc: Handle, buf: &mut [u8; MSG], cap_ns: u64, want: u8) -> Option<u32> {
        let deadline = now() + cap_ns;
        loop {
            let now_ns = now();
            if now_ns >= deadline {
                return None;
            }
            match recv_tag(lc, buf, deadline - now_ns) {
                Some(t) if t == want => {
                    return Some(u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]));
                }
                Some(TAG_BEAT) => continue,
                Some(_) => return None,
                None => return None,
            }
        }
    }
    let mut msg = [0u8; MSG];
    match recv_tag(lc_a, &mut msg, UP_CAP_NS) {
        Some(TAG_UP) => {}
        _ => {
            eco_note(console, b"tomb up");
            let _ = berry_process_terminate(child.hp, 9);
            let _ = child.reap();
            if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
                trap();
            }
            return;
        }
    }

    // ⑤ 冻结（options=0 进程全冻；hp 全权——对抗审查 L2 预证 R1）。退避
    // （D4 钉死）：仅 -EBUSY 可重试——瞬态源 = console 背压/副核 Running
    // 窗/醒窗在飞（2s 睡窗占比 >99.9%，100ms 退避 40 试帽 4s 必落窗）；
    // 其余 errno（-EACCES/-EINVAL/-EBADSTATE）各对应一个明确拒绝点 = 非
    // 瞬态，立即出失败行 loud（致命错不被重试延迟）。
    let mut token: Handle = 0;
    let mut susp_fail: berry_sys::Status;
    let mut tries = 0u32;
    loop {
        susp_fail = berry_process_suspend(child.hp, 0, &mut token);
        if susp_fail == 0 && token != 0 {
            break;
        }
        if susp_fail != BERRY_ERR_BUSY || tries >= 40 {
            break;
        }
        tries += 1;
        berry_thread_sleep(now() + 100_000_000);
    }
    if susp_fail != 0 || token == 0 {
        // 取证行带 errno（thr exit 十进制同款）：-EBUSY/-EACCES/-EINVAL/
        // -EBADSTATE 各对应内核侧一个明确拒绝点。
        // 「eco: tomb susp 」前缀 = 15B（thr 先例 14B 是因 'thr'3B vs 'tomb'4B
        // ——首版 15 进 14 槽 panic 连灭四跑的根因，雷册候选）。
        let mut line = [0u8; 24];
        let pre = b"eco: tomb susp ";
        let mut i = pre.len();
        line[..i].copy_from_slice(pre);
        if susp_fail < 0 {
            line[i] = b'-';
            i += 1;
        }
        let mut v = (susp_fail as i64).unsigned_abs();
        let mut digits = [0u8; 10];
        let mut dn = 0;
        loop {
            digits[dn] = b'0' + (v % 10) as u8;
            dn += 1;
            v /= 10;
            if v == 0 {
                break;
            }
        }
        while dn > 0 {
            dn -= 1;
            line[i] = digits[dn];
            i += 1;
        }
        line[i] = b'\n';
        let _ = send_retry(console, line.as_ptr(), i + 1);
        let _ = berry_process_terminate(child.hp, 9);
        let _ = child.reap();
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }
    // drain：冻结生效后冻结前在途 beat 已全入队——抽干再开窗（竞态封口）。
    loop {
        let mut nb = msg.len();
        let mut nh = 0usize;
        let s = berry_channel_recv(lc_a, msg.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
        if s == BERRY_ERR_AGAIN {
            break;
        }
        if s != 0 {
            trap();
        }
    }

    // ⑥ 静默窗：8s 内通道零收（可读 = 冻结失效/迟到 beat——K1 降级面）。
    let mut obs = 0u64;
    let w = berry_object_wait_one(lc_a, SIGNAL_READABLE, now() + WIN_NS, &mut obs);
    if w != BERRY_ERR_TIMEDOUT {
        eco_note(console, b"tomb win");
        let _ = berry_handle_close(token); // 解冻收口（无论窗判成败）
        let _ = berry_process_terminate(child.hp, 9);
        let _ = child.reap();
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }

    // ⑥' AM-1.5 WAKE 臂上半（冻结窗净判过、解冻前的最小插入——Q1「唤醒
    // 即解冻」消费闭环）：冻结窗内 send PROBE 探针（非阻塞有界队列天然
    // 排队——消息不丢弃，recv 解冻后照收）→ 内核 send 收敛点置
    // wake_pending + 以进程钉键广播 token 等待者 → wait_one(token,
    // WAKE_PENDING) 收通知（observed 须恰等位值——SuspendToken 信号面
    // 唯一可命中位，阻塞形即 am 推荐消费形）。任一败 = 通知面破缺：eco
    // 行 + 同款收口（token 解冻护送）+ WAKE/FROZEN/TOMB 全缺（smoke
    // FAIL 兜底）。
    let mut wm = [0u8; MSG];
    wm[0] = TAG_PROBE;
    if berry_channel_send(lc_a, wm.as_ptr(), MSG, core::ptr::null(), 0) != 0 {
        eco_note(console, b"tomb probe");
        let _ = berry_handle_close(token); // 解冻收口（无论本臂成败）
        let _ = berry_process_terminate(child.hp, 9);
        let _ = child.reap();
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }
    let mut wobs = 0u64;
    if berry_object_wait_one(token, SIGNAL_WAKE_PENDING, now() + WAKE_CAP_NS, &mut wobs) != 0
        || wobs != SIGNAL_WAKE_PENDING
    {
        eco_note(console, b"tomb wake");
        let _ = berry_handle_close(token); // 解冻收口（无论本臂成败）
        let _ = berry_process_terminate(child.hp, 9);
        let _ = child.reap();
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }

    // ⑦ 解冻（thaw = close(token)，1.1-S3 语义；此刻兼 Q1「唤醒即解冻」
    // 默认策略演示——am 形：token 持有者收 WAKE 通知即 close 解冻，裁决
    // 权留持有者）→ 发 TAG_RESUME 帧 → 收 TAG_RESUMED（D2 消息化：解冻由
    // 显式消息告知，app 侧差值启发式已废）。醒窗竞态封口：app 若在本侧
    // send 落队前已被调度，其拍一 recv 得 -EAGAIN 后先走真实 sleep，不先
    // 发帧——但 2s 拍界前后仍有在途 BEAT 可能，故收帧循环抽干至 RESUMED
    // ∧ PROBED 双旗（等的是两帧、不赌首帧与到达序；PROBE 先 RESUME 入队
    // ⇒ app 拍序抽干回帧 PROBED 恒先 RESUMED——双旗收集对此零依赖；帽 =
    // 总口径 5s）。
    if berry_handle_close(token) != 0 {
        trap();
    }
    let mut rm = [0u8; MSG];
    rm[0] = TAG_RESUME;
    if berry_channel_send(lc_a, rm.as_ptr(), MSG, core::ptr::null(), 0) != 0 {
        eco_note(console, b"tomb resume");
        let _ = berry_process_terminate(child.hp, 9);
        let _ = child.reap();
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }
    let deadline = now() + RESUME_CAP_NS;
    let mut resumed_ok = false;
    let mut probed_ok = false;
    loop {
        let now_ns = now();
        if now_ns >= deadline {
            break;
        }
        match recv_tag(lc_a, &mut msg, deadline - now_ns) {
            Some(TAG_RESUMED) => {
                resumed_ok = true;
                if probed_ok {
                    break;
                }
            }
            Some(TAG_PROBED) => {
                // WAKE 臂下半：PROBED 回环帧到（判据下半——见 ⑧'）。
                probed_ok = true;
                if resumed_ok {
                    break;
                }
            }
            Some(_) => {} // 在途 BEAT/迟帧抽干续等
            None => break, // 超时/收帧败 → 降级
        }
    }
    if !resumed_ok {
        eco_note(console, b"tomb res");
        let _ = berry_process_terminate(child.hp, 9);
        let _ = child.reap();
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }

    // ⑧ 段 a 标记（独立判——app-0 先例互不连坐，两行各自谓词；段 b-1 起
    // 不 terminate：§2「共用一次生命周期」，pause 收束续走）。
    let _ = send_retry(console, b"FROZEN ok n=1\n".as_ptr(), 14);

    // ⑧' AM-1.5 标记（独立判——与 FROZEN/TOMB 互不连坐）：WAKE 判据 =
    // ①冻结窗 send 后 token 通知到位（⑥' wait 命中且 observed 恰等）
    // ∧ ②解冻后 PROBED 回环（⑦ 窗内收）——「冻结进程收消息 → 令牌持有
    // 者收通知 → 解冻 → 进程收到该消息」全闭环实证（Q1 裁决消费面）。
    // PROBED 缺 = 通知面破缺：eco 行 + 收口 + WAKE/TOMB 缺（FROZEN 判据
    // 链不含 PROBED，不连坐——本行在 FROZEN 之后即此语义）。
    if !probed_ok {
        eco_note(console, b"tomb wake");
        let _ = berry_process_terminate(child.hp, 9);
        let _ = child.reap();
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }
    // `WAKE ok n=1\n` = 11 字面 + LF = 12B（行宽先数后写——雷册 §A145）。
    let _ = send_retry(console, b"WAKE ok n=1\n".as_ptr(), 12);

    // ⑨ pause(save)（§4）。thaw-then-pause 前置不变式已在 ⑦ 兑现（close
    // (token) 解冻 + RESUMED 回帧 = 目标 freeze_depth=0 且活转）——PAUSESV1
    // 仅可发往未冻结进程；跳过解冻直发 = 消息入队无人消费 → deadline 必超
    // → 监督杀 = 状态静默丢失。deadline 起算 = 本侧发出时刻（§4 立法；
    // wait_frame 帽紧随 send 返回，亚 ms 偏差）。
    let mut pm = [0u8; MSG];
    pm[0] = TAG_PAUSESV1;
    // counter 位恒 0：暂停令无参（app 回 SAVED 带己方 counter）。
    if berry_channel_send(lc_a, pm.as_ptr(), MSG, core::ptr::null(), 0) != 0 {
        // 发送面破缺（满队不可达——队深 8、此刻至多 2 帧在途）= pause 失败
        // 同 face：监督杀 + 不入表 + VMO 回收。
        eco_note(console, b"tomb ptmo");
        let _ = berry_process_terminate(child.hp, 9);
        let _ = child.reap();
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }
    let saved_c = match wait_frame(lc_a, &mut msg, PAUSE_CAP_NS, TAG_SAVED) {
        Some(c) => c,
        None => {
            // 超时未退 = 监督杀（§4：策略性墓碑超时 ≠ 崩溃监督——**不重启**
            // ，代号 +1 重启仅适用崩溃语义，v0 对规范 §4.1-1 显式偏差随 b-2
            // 回写）+ 不入墓碑表 + state VMO 直接 close 回收 64KiB。
            eco_note(console, b"tomb ptmo");
            let _ = berry_process_terminate(child.hp, 9);
            let _ = child.reap();
            if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
                trap();
            }
            return;
        }
    };
    // reap0：SAVED → app exit(0)（EOF 先行）→ wait 瞬回（30s 绝对帽兜底）。
    // reap Err/非零 = 句柄留存有界泄漏面（berry-exec 契约），标记缺席执法。
    match child.reap() {
        Ok(0) => {}
        _ => {
            eco_note(console, b"tomb rcode");
            if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
                trap();
            }
            return;
        }
    }
    // 记入条件（§4）：reap 真码 0 ∧ blob 首 4B = BTMB（仍零态 = 拒绝保存
    // 语义 → 不入表直接回收 64KiB；v0 自验件恒有态，此臂 = 守卫面）。
    let mut head = [0u8; 4];
    if berry_vmo_read(svmo, head.as_mut_ptr(), 0, 4) != 0
        || u32::from_le_bytes(head) != BTMB_MAGIC
    {
        eco_note(console, b"tomb nosave");
        if berry_handle_close(lc_a) != 0 || berry_handle_close(svmo) != 0 {
            trap();
        }
        return;
    }
    // 首轮 lifecycle 面毕：close lc_a（残余帧随端点消亡）→ 记表占槽（§4
    // 钉序：reap0 → 记表 → relaunch——槽自此接管 svmo 所有权）。
    if berry_handle_close(lc_a) != 0 {
        trap();
    }
    tomb_put(b"APPTOMB", svmo);

    // ⑩ relaunch（§4）：同 .bap 二次 spawn——复用首轮 bap_scan/manifest 解
    // 析果（走查表只供几何、不含 elf_off/stack_pages，表查单独不可成
    // spawn）；新 lifecycle 对作 gift[4]，gift[5] = 槽内 svmo 的 dup(R|W)
    // （v1.2「放弃只读收紧」——复活者再入 pause(save) 循环需写权）。
    let mut st_dup2: Handle = 0;
    if berry_handle_duplicate(svmo, RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, &mut st_dup2) != 0
        || st_dup2 == 0
    {
        eco_note(console, b"tomb respawn");
        return; // §4 负⑤族：条目保留待重试——svmo 留槽
    }
    let (lc_a2, lc_b2) = channel_pair();
    let gifts2 = [lc_b2, st_dup2];
    let child2 = match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: man.entry.as_bytes(),
            data_off: off + sc.elf_off,
            data_len: sc.elf_len,
            stdout: console,
            stack_pages: man.stack_pages as u64,
            stdin_feed: Some(&[]),
            stdin_handle: None,
            args: &[],
            extra_gifts: &gifts2,
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: false,
            env: &[],
            boot_role: false,
        },
    ) {
        Ok(c) => c,
        Err(()) => {
            // 二次 spawn 失败 = 条目保留待重试（§4 负⑤）——槽不动；未迁移
            // 双端 + dup 显式回收。
            eco_note(console, b"tomb respawn");
            if berry_handle_close(lc_a2) != 0
                || berry_handle_close(lc_b2) != 0
                || berry_handle_close(st_dup2) != 0
            {
                trap();
            }
            return;
        }
    };
    // spawn Ok：lc_b2 + st_dup2 已迁入复活者——本侧持 lc_a2（svmo 所有权
    // 在槽，本地值只作 dup 源已毕）。

    // ⑪ 收 RESTORED（§6 谓词链「restored c=N+1」——counter 续接 = 跨生死
    // 读档的确定性对账，非仅 tag 命中）→ reap1（restored → ≥1 心跳 → 自退
    // 0）→ 出表 → TOMB ok。
    match wait_frame(lc_a2, &mut msg, RESTORE_CAP_NS, TAG_RESTORED) {
        Some(c) if c == saved_c.wrapping_add(1) => {}
        Some(_) => {
            // counter 断链：读档未续接（blob 陈旧/写半档）——restore-fail 面。
            eco_note(console, b"tomb rctr");
            let _ = berry_process_terminate(child2.hp, 9);
            let _ = child2.reap();
            if berry_handle_close(lc_a2) != 0 || !tomb_take(b"APPTOMB") {
                trap();
            }
            return;
        }
        None => {
            // 超时/破缺（含坏档弃档按零态启动 = 收 UP 而非 RESTORED 的
            // badfmt 面）——§4 负④：close 槽 svmo 弃档 + 杀 + 不打标。
            eco_note(console, b"tomb rfail");
            let _ = berry_process_terminate(child2.hp, 9);
            let _ = child2.reap();
            if berry_handle_close(lc_a2) != 0 || !tomb_take(b"APPTOMB") {
                trap();
            }
            return;
        }
    }
    match child2.reap() {
        Ok(0) => {}
        _ => {
            // 复活即崩（二轮 reap 非零）——§4 负④同 face；reap Err 面 =
            // 句柄留存有界泄漏（reap 后不再 terminate，防半收链句柄复用）。
            eco_note(console, b"tomb rfail");
            if berry_handle_close(lc_a2) != 0 || !tomb_take(b"APPTOMB") {
                trap();
            }
            return;
        }
    }
    // 出表（取档即出表——清槽 + close svmo，blob 随复活者末柄回收；put
    // 后必在，take 失败 = 表账自陷面）+ 终关 lc_a2。
    if !tomb_take(b"APPTOMB") || berry_handle_close(lc_a2) != 0 {
        trap();
    }
    // 段 b 标记（行宽先数后写——雷册 15/14 off-by-one 教训）：
    // `TOMB ok n=1\n` = 11 字面 + LF = 12B。
    let _ = send_retry(console, b"TOMB ok n=1\n".as_ptr(), 12);
}

struct AppSpawnTail {
    child: ChildHandles,
    out_s: Handle,
    stdout_c: Handle, // 0 = console=true（子表即 console，本表零收口面）
    id: [u8; ID_MAX],
    /// PS 账本登记门：console=false 的静默 app（APPQUIET/appstub 视觉占位）
    /// 是瞬态装载验证，不入常驻/启动批账本——PS_MAX=18/REPLY_MAX=256 双帽
    /// 下 9 app 桌面不挤掉 ps/berryctl 自验行。
    ledger: bool,
    id_len: usize,
    /// 稳态 drain 已消费 EOF 帧（`app_supervise` 管堵防线吞掉的 0 长帧
    /// 记账——reap 侧 `collect_eof` 免死等已被消费的 EOF）。boot 批恒
    /// false（同步路径自收自证）。
    eof_seen: bool,
    /// per-app wm 通道自留面（K1 §1.3）：attach 时自留的 cli 端 dup——
    /// 死亡面 DETACH 的发送/回收端（R4 到达通道寻址）。0 = 无 wm 面
    /// （未 attach 形——rootfs 相 [ui] 缺席/非 [ui] app）。
    wm_det: Handle,
    /// attach ack 随行别名的 id 值（SPEC §1.3 尾账记录义务；wire 消费面
    /// 已失活——u32=0 裁定见 wm_detach_rpc 头注，真机寻址真值在到达
    /// 通道。保留 = 记账 + 同命名空间 harness 的完备性面）。
    wm_srv_id: u32,
    /// wmd 签发的会话号（GUI 根修——同 id 再点时以它问 wmd「这个会话的窗
    /// 可见吗/露出来」，见 `app_session_shown`；0 = 无 wm 面）。
    wm_sid: u16,
    /// 输入通道的服务端那端（简报 S5：每个经 APP_SPAWN 拉起的 [ui] 应用一条专属
    /// 通道，客户端那端随礼物交给应用的 `input_h()`）。APP_SPAWN 回执每次从它 dup
    /// 一份随行交启动器代答 INPUT_POLL（ok=1 与 err=3 两种回执都带——启动器死了
    /// 它那份 dup 随之关闭，原值还在，下一次点同一个图标才能再给一份）。应用退场
    /// 随尾账关掉（[`app_reap_tail`]——三条出表路径都经它）。0 = 没建（输入对
    /// 建不出，或应用无 wm 面）。
    input_srv: Handle,
    /// Original fsmgr sandbox fork generation.  Zero for non-sandbox apps;
    /// released through FS_CONTROL before reap closes the remaining tail.
    sandbox_txid: u32,
    /// 拉起时刻（`now()` 同源 CLOCK_MONOTONIC ns）：入表序记账（2026-11-21
    /// 真机场 4 槽满案立法面——槽序只反映首空槽扫描序，不可作入表序用；
    /// boot 批同步形同赋值，语义无害——boot 尾不入 APP_CHILDREN）。驱逐
    /// 选老序源已让位 last_touch_ns（本字段降为入表序审计面）。
    spawn_ns: u64,
    /// 最近使用时刻（`now()` 同源 CLOCK_MONOTONIC ns）：槽满驱逐选老序源
    /// ——LRU 升级（总审计 app-lifecycle P3「驱逐序 FIFO 非使用序」，
    /// 2026-11-22 收口）：拉起时与 spawn_ns 同值；活实例收到使用信号即
    /// 刷新。v1 使用信号 = 同 id SPAWN 命中活实例且决定保留的 already-
    /// alive 路（该路在本字段落线时刷新——字段与驱逐比较器先行就位）；
    /// 无刷新源时恒等 spawn_ns，驱逐序退化回入表序 FIFO，行为零漂。
    last_touch_ns: u64,
    /// console=false 应用 stdout/stderr 的尾部环形缓冲（GUI 根修契约 C7——
    /// 失败可见：应用非零退出 / 启动后没建窗时，把最后几行带 `app <ID>:` 前缀
    /// 打到串口；稳态 drain 的数据帧不再原样丢弃）。只留尾 [`APP_TAIL_SZ`] B。
    tail: [u8; APP_TAIL_SZ],
    /// 缓冲有效长（≤ APP_TAIL_SZ；环形写满后继续累加，读侧按模取——见
    /// [`apptail::app_tail_frame`]）。
    tail_len: usize,
    /// 稳态诊断行组装器（2026-11-30 字体图标线）：输出里带
    /// [`apptail::STEADY_DIAG_MARKERS`] 的行不等失败，当场带 `app <ID>: ` 前缀转给
    /// 串口——console=false 的图形应用「文字退回点阵」「字库装不上」在生产形下只有这
    /// 一条路可见。只攒一行（[`apptail::APP_TAIL_LINE_MAX`] 字节）。
    diag: apptail::SteadyDiag,
    /// 已在窗表见到本实例的窗（「没建窗」诊断的一次性门——见 `app_supervise`）。
    win_seen: bool,
    /// 「没建窗」诊断已打过（每实例至多一行——不刷屏）。
    nowin_reported: bool,
    /// 「没建窗」查询连续失败次数（查询失败不报没建窗、下轮再查；连败到
    /// [`APP_NOWIN_TRIES_MAX`] 次改打一行 `wm query` 诊断后封门）。
    nowin_tries: u8,
}

/// 「没建窗」查询的连续失败帽：wmd 楔死/拒答时不让每轮 serve 都陪一次查询帽。
const APP_NOWIN_TRIES_MAX: u8 = 3;

/// 「启动后没建窗」判据帽：拉起后这么久 wmd 表里还没有该会话的窗 → 打一行
/// 诊断 + 输出尾部（TCG 慢靴裕量取 10s——与 APP_IDLE_CAP_NS 同量级）。
const APP_NOWIN_CAP_NS: u64 = 10 * 1_000_000_000;
/// 「见过窗」早看的步进（SV-1）：有活实例还没见过窗、也没报过没建窗时，服务环
/// 的等待帽夹到这么长——每圈监督查一次会话（wmd 健康时查询毫秒级回）。
const APP_WIN_POLL_NS: u64 = 500 * 1_000_000;
/// 早看步进的下限：离 10 秒拍点的剩余时间比它还短时也至少等这么久（不为赶拍点
/// 空转）。
const APP_WIN_POLL_MIN_NS: u64 = 20 * 1_000_000;

/// 真异常退出的细节行（契约 C7）：`app <ID> exit <code>`（十进制真码——内核
/// G1.5 击杀与 abort 码同形可见：内核行 + 本行数值对得上是哪个应用）+ 输出
/// 尾部。一行一帧、发送不自陷、整次转储共用一份等待预算（[`TIMEOUT_NS`]）
/// ——逻辑与理由在 lib 的 [`apptail::diag_exit_send`]（SX-3 与补刀轮复核 P2）。
fn app_exit_detail(console: Handle, id: &[u8], code: i32, tail: &[u8; APP_TAIL_SZ], tail_len: usize) {
    apptail::diag_exit_send(&mut ConsolePort(console), id, code, tail, tail_len, TIMEOUT_NS);
}

/// 「启动后没建窗」细节行（契约 C7）：`app <ID> no win <N>s` + 输出尾部——用户
/// 点了图标、应用进程活着、窗表里却没有它的窗 = 点不动的桌面，原因多在应用
/// 自己启动期的那几行输出里。发送路同 [`app_exit_detail`]。
fn app_nowin_detail(console: Handle, id: &[u8], secs: u64, tail: &[u8; APP_TAIL_SZ], tail_len: usize) {
    apptail::diag_nowin_send(&mut ConsolePort(console), id, secs, tail, tail_len, TIMEOUT_NS);
}

/// `AppSpawnTail` 兑现面（M-C γ-分下半）：collect_eof → 关对 → reap →
/// ps_exit →（K1）wm 通道注销——与段② 前 inline 形逐句同源（boot 批行为
/// 零漂义务）。返回 = 「退出码 0」谓词（原 `(true, uface)` 首值语义：
/// true 仅当 reap Ok(0)）。
///
/// `killed` = 本 svcmgr 刚以 terminate 预期击杀（recycle/evict 路）：
/// ① 免 EOF 帽——v1 通道无对端关闭通知（kernel/src/channel.rs「对端
/// 关闭检测不做」），内核击杀不跑用户态 exit 钩子、零长 EOF 结构性
/// 永不可能到达，等待是死代码（2026-11-21 冻结案主修：烧满 60s
/// APP_EOF_CAP 冻结整个 serve 环的缺陷面就此退役）；② eco 分诊——
/// reap Ok(c) 打短行 `killed` 而非 `exit code`（预期态击杀与真异常
/// 自退不同形，串口排障不再被设计路径噪音稀释）。ps 账本仍记真码
/// （kernel 落的退出码即事实；独立状态位需 psp 协议面扩容，挂账）。
/// `detail` = 稳态监督路（真异常退出时追加退出码数值行 + 输出尾部——GUI
/// 根修契约 C7；boot 批与回收路传 false，字节零漂）。
fn app_reap_tail(console: Handle, t: AppSpawnTail, killed: bool, detail: bool) -> bool {
    let AppSpawnTail { child, out_s, stdout_c, id, id_len, ledger, eof_seen, wm_det, wm_srv_id: _wm_srv_id, wm_sid: _wm_sid, input_srv, sandbox_txid, spawn_ns: _spawn_ns, last_touch_ns: _last_touch_ns, tail, tail_len, mut diag, win_seen: _, nowin_reported: _, nowin_tries: _ } = t;
    let id = &id[..id_len];
    // 等通道的稳态诊断行最后补一次发：这一槽随后销毁，没有下一轮了（还满就随槽丢掉——
    // 那一行在尾部环形缓冲里，真异常退出的转储照样带出来）。
    diag.flush(id, &mut ConsolePort(console));
    if out_s != 0 {
        // console=false：子表持的是 stdout 的 dup 别名（spawn 内 dup
        // RIGHT_SEND 随 env 块迁移），原值 c 留本表。collect 门 =
        // `!eof_seen && !killed`（EOF 已被稳态 drain 消费 / 对端已死于
        // 构造 = 结构性免等）；**close 门 = `out_s != 0`（两端恒关）**
        // ——eof_seen 形每回收净漏 2 句柄槽的 P2 修（2026-11-21 审查：
        // 有界缓漏，kernel HandleTable 帽 65536，与主修同批收口）。
        // 帽内未到 = 断链/卡死（killed=false 专属面）。
        if !eof_seen && !killed {
            if !collect_eof(out_s) {
                eco_app(console, id, b"no EOF");
            }
        }
        if berry_handle_close(out_s) != 0 || berry_handle_close(stdout_c) != 0 {
            trap();
        }
    }
    let ok = match child.reap() {
        Ok(0) => {
            if ledger {
                ps_exit(id, 0);
            }
            true
        }
        Ok(c) => {
            if ledger {
                ps_exit(id, c);
            }
            // 预期态击杀短行（7B ≤ 24B eco 帽）：与真异常退出码分诊。
            // 击杀窗内子自然先退（terminate 撞已退出）同形入此——死于
            // 回收语境即预期态，分诊语义无损。
            eco_app(console, id, if killed { b"killed" } else { b"exit code" });
            // GUI 根修契约 C7（失败可见）：稳态监督路的真异常退出——退出码
            // 数值行 + 输出尾部（`detail` 只在 app_supervise 传 true：boot 批
            // 与回收/驱逐路字节零漂）。
            if detail && !killed {
                app_exit_detail(console, id, c, &tail, tail_len);
            }
            false
        }
        Err(()) => {
            eco_app(console, id, b"app reap");
            false
        }
    };
    // The child is dead now, so its private endpoint can be invalidated
    // without racing a final fsproto request.  Releasing at function entry
    // closes the peer while the freshly spawned app is still running and
    // turns its first private RPC into BERRY_ERR_BAD_STATE (-37).
    if sandbox_txid != 0 && !fs_release_sandbox_rpc(sandbox_txid) {
        eco_app(console, id, b"fs release");
    }
    // per-app wm 通道注销（K1 §1.3）：进程已死（cli 原柄随子表销毁——本
    // dup 是 cli 侧唯一活读者，零应答互截面）→ DETACH 发自留 dup、wmd
    // 以到达通道命中摘除。失败 loud 一次不阻 reap（wmd 楔死残留 = v1
    // 安全向，帽 8）；用毕 dup 收口（wmd 侧 srv 端由 DETACH/残留面自处）。
    if wm_det != 0 {
        if !wm_detach_rpc(wm_det) {
            eco_app(console, id, b"wm detach"); // 9B ≤ 24B
        }
        if berry_handle_close(wm_det) != 0 {
            trap();
        }
    }
    // 输入通道服务端收口（简报 S5）：进程已死，客户端那端随子表销毁；本表的原值关掉。
    // 启动器那份 dup 不受影响（引用计数），它随启动器的 feeder 表自处。关闭失败不阻 reap、
    // 不 trap（一次性泄漏 1 槽可忍——输入面是增强面，不为它自陷 init）。
    if input_srv != 0 && berry_handle_close(input_srv) != 0 {
        eco_app(console, id, b"input close");
    }
    ok
}

// ---- GUI-8 段②：app 域常驻 serve + launcher 装配/监督（裁决二/四-d）----

/// launcher 装配体（boot arm 与监督一次重启共用形）。**契约**（对抗审查
/// M0 裁定——让位 = 真实迁移点制）：`fs_gift` 由调用方持有；Ok 且
/// fs_gift≠0 = extras[1] take 迁入（不可 close）；**余路（门闭/cpio 缺/
/// Err）原样归还不动**（本函数只 close 自建端：wm cli 面（自留 dup/交接
/// 端）/app 对两端/input dup——wm srv 端收口归 attach RPC；调用方局部
/// 零收尾义务两形同口不变）；返回 true = 装配成立（LAUNCHER_CHILD/
/// APP_SVC/LAUNCHER_WM 面已落值）。
/// 三源：wm = per-app `channel_pair()` + attach（K1 §1.3 换轨——监督重
/// 启共用本函数 = 每次装配自获新通道，WMD_CLI_DUP 常驻源依赖解除；自留
/// cli dup 落 LAUNCHER_WMCLI 供死亡面 DETACH）+ app 对 = `channel_pair()`
/// options=0（intent 借入链激活——input 域台账 6 同款，GUI INTERACTIVE
/// 面 v1 唯一可达形态，ADR #42）+ input = INPUT_A 现 dup（SEND|RECV——
/// bsh netd_dup 同口径）。前缀截断（bsh netd 条款镜像）：fs 缺 → 恰
/// [wm]（**冻结十段相实形**——R1 判别器在 arm 门外定局）；input 缺 →
/// [wm, fs, app]（交互相 tablet 缺席角）。
/// 返回 `Ok(())` = 子柄在席；`Err(migrated)` = 装配失败，`migrated` 标明
/// spawn 是否败在 env send 之后（礼物已迁走——调用方不可再关 fs gift）。
fn launcher_assemble(console: Handle, fs_gift: Handle, ack: Option<&mut BootAck>) -> Result<(), bool> {
    let wmd_dup = WMD_CLI_DUP.load(Ordering::Relaxed);
    if wmd_dup == 0 {
        // 门闭（rootfs 形；boot/restart 调用点均已在门外——本支防御面，
        // fs_gift 归还不动）。
        return Err(false);
    }
    let (data_off, data_len) = match cpio_find(H_ROOTFS, b"bin/berry-launcher") {
        Some(g) => g,
        None => {
            // cpio 缺 berry-launcher（手工裁剪镜像面）：零新行（gfxdemo
            // cpio 缺分支同款）——fs_gift 归还不动（bsh 照得 fs，M0 角）。
            return Err(false);
        }
    };
    // per-app wm 通道（K1 §1.3——app_launch 同形）：建对 → cli 自留 dup
    // （死亡面 DETACH 端——R4）→ 控制端临时 dup → attach RPC。dup 败 =
    // 内核资源面异常 trap（原 wm_fresh dup 同先例——fsmgr fs_dup）；attach
    // RPC 败（wmd 面 wedge/拒收）= loud 拒装禁回退共享 dup（fs_gift 归还
    // 不动）。wm_srv 过 RPC 即归其收口（app_launch 所有权界同款）。
    let (l_srv, l_cli) = channel_pair();
    let mut l_det: Handle = 0;
    if berry_handle_duplicate(l_cli, RIGHT_SEND | RIGHT_RECV, &mut l_det) != 0 {
        trap();
    }
    let mut ctl: Handle = 0;
    if berry_handle_duplicate(wmd_dup, RIGHT_SEND, &mut ctl) != 0 {
        trap();
    }
    // 桌面壳角色（GUI 根修契约 C3）：启动器的窗在窗表里带桌面旗标，wmd 的
    // 前台真值与单可见执法据此排除它。会话号对启动器无消费面（不入账）。
    let l_wmid = match wm_attach_rpc(ctl, l_srv, l_cli, gp::WM_ROLE_SHELL) {
        Ok((id, _sid)) => id,
        Err(()) => {
            let _ = berry_handle_close(ctl);
            // l_srv 已随 RPC 收口（发送败 RPC 内 close/发送成随帧 take——
            // 调用方零收口义务）；此处只收自留面（det/cli）。
            for h in [l_det, l_cli] {
                if h != 0 && berry_handle_close(h) != 0 {
                    trap();
                }
            }
            eco_line(console, b"launcher wm"); // 11B ≤ 19B
            return Err(false);
        }
    };
    if berry_handle_close(ctl) != 0 {
        trap();
    }
    // app 域通道对（fs 在位才建——前缀 [wm] ⊂ [wm,fs,app] 截断纪律；对端
    // extras[2] take 迁入，本端 spawn Ok 才定局落 APP_SVC）。
    let mut app_svc: Handle = 0;
    let mut app_cli: Handle = 0;
    if fs_gift != 0 {
        let (a, b) = channel_pair();
        app_svc = a;
        app_cli = b;
    }
    // input dup（[wm,fs,app] 全在位才装——同前缀纪律；INPUT_A==0 = inputd
    // 未起静默截断。冻结相 inputd 起而 tablet 缺席（INPUT_A≠0）也到不了
    // 此——fs_gift 已被 R1 v2 门截为 0，前缀纪律先拦）。
    let mut in_dup: Handle = 0;
    let inp = INPUT_A.load(Ordering::Relaxed);
    if fs_gift != 0 && inp != 0 {
        if berry_handle_duplicate(inp, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER, &mut in_dup) != 0 {
            trap();
        }
    }
    let mut lgifts = [0 as Handle; 4];
    lgifts[0] = l_cli;
    let lgifts: &[Handle] = if fs_gift == 0 {
        &lgifts[..1]
    } else {
        lgifts[1] = fs_gift;
        lgifts[2] = app_cli;
        if in_dup != 0 {
            lgifts[3] = in_dup;
            &lgifts[..4]
        } else {
            &lgifts[..3]
        }
    };
    // 启动器带系统字库（fontgift 头注）：同 app_launch。
    // 开机双模式 §9（任务书 V6）：生产形多导一行 `BERRY_PROD_FORM=1`——启动器据它
    // 把翻页自测 `PAGE ok` 的门补上「`noktest` 缺席」这一臂；字库缺席形也要导
    // （旗与字库无依赖）。
    let font = font_vmo();
    let font_env: &[&[u8]] = match &font {
        Some((_, gift)) => gift.env_lines_with(prod_form()),
        None if prod_form() => fontgift::prod_form_lines(),
        None => &[],
    };
    let source = DESKTOP_KEYS.load(Ordering::Relaxed);
    let mut keys = 0;
    if source != 0 && berry_handle_duplicate(source, RIGHT_RECV | RIGHT_TRANSFER, &mut keys) != 0 {
        keys = 0;
    }
    let mut env_lines: [&[u8]; 8] = [&[]; 8];
    // 与原生键盘严格互斥；只替换原本的空 stdin，不占四枚 extra 槽。
    let (query_client, query_server) = tree_probe::provision().unwrap_or((0, 0));
    let mut query_env = [0; 83];
    let font_env = if query_server != 0 {
        env_lines[..font_env.len()].copy_from_slice(font_env);
        env_lines[font_env.len()] = tree_probe::query_env(&mut query_env);
        keys = query_server;
        &env_lines[..font_env.len()+1]
    } else if keys != 0 {
        env_lines[..font_env.len()].copy_from_slice(font_env);
        env_lines[font_env.len()] = b"BERRY_DESKTOP_KEYS=1";
        &env_lines[..font_env.len()+1]
    } else { font_env };
    // Boot only. Never displace keyboard/TREE_QUERY or use the app RPC
    // endpoint as an ACK. A missing pair leaves the provider unconfirmed.
    let mut reply = 0;
    if ack.is_some() && app_cli != 0 && keys == 0 {
        (reply, keys) = channel_pair_try().unwrap_or_default();
    }
    // 切片 4.3：一次性事务故障注入（before-launcher）——偏移错一字节让
    // berry-exec 的 ELF 头前置检真实失败（Fresh 形：env send 前早退，礼物
    // 原值仍在表）。置位只在 start 事务内、消费即清；监督死亡面永不读到。
    let data_off = if DESKTOP_SPAWN_FAULT.swap(0, Ordering::Relaxed) != 0 { data_off + 1 } else { data_off };
    let spawned = spawn_rootfs_elf_with(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/berry-launcher",
            data_off,
            data_len,
            stdout: console,
            // 96 页 = 384KB（2026-11-27 根修第一轮 L-5 实测改值：`cargo rustc
            // --emit=asm` 帧扫描——main 帧 204272B（UiMain::new 构造中间体
            // LTO 后仍落栈）+ frameloop::run 2288B + pump::run 38512B +
            // relayout 22720B（前台态帧收口 flush_band 另调 `ui.layout()`，
            // relayout 不再内联进 pump::run）+ 首帧路径若干小帧 ≈ 268KB，
            // 64 页 256KB 必穿保护页；64 页时基线链也在 247KB 左右、余量
            // 不足 10KB——任何让首帧路径多出一个 ≥16KB 活帧的改动都会复现
            // 11-24 诊断 Q6 的栈溢出形。R5 旧值 8 页穿保护页的定谳不变。
            // 根修（缩小 main 的大帧）归启动器 owner，本值是缓解。bsh 32 页
            // 先例之上；本处直接构造 SpawnSpec，不经 manifest 域检 1..=64）。
            stack_pages: 96,
            // 占位 dummy（空 feeder 立即 EOF；berry-exec assert：extras 非
            // 空须 stdin 槽在位——fsmgr/vnet 同款）。
            stdin_feed: if keys == 0 { Some(&[]) } else { None },
            stdin_handle: (keys != 0).then_some(keys),
            args: if reply != 0 { &[b"--boot-ack"] } else { &[] },
            extra_gifts: lgifts,
            mmio_vmo: font.map(|(h, _)| h),
            mmio_va: if font.is_some() { fontgift::FONT_VA } else { 0 },
            intent: 0,
            // 急装（X-5 常驻豁免，见 berry-exec `SpawnSpec::force_eager`）：启动器是长命常驻子，
            // 按需分页时它的冷页（界面库、字模查找、布局这些只在开机走一遍的代码）每一页都要经
            // 本进程的供页线程绕一趟——2026-12-01 私有验证虚机（hvf）对照实测：入口到
            // `UiMain::new` 155 毫秒、首帧光栅 40 毫秒，急装后 37 与 26；FS 就绪到桌面首帧
            // 到达显示服务 0.30 秒降到 0.07 秒，拉起那一段（FS 就绪到 LAUNCH_SPAWN）33 毫秒
            // 降到 8 毫秒。代价是内存：映像幅 5.1MiB、1309 页（文件 854KiB 加 berry-libc
            // 的 4MiB 静态堆）全幅提交清零，换来映像页在常驻期内零缺页；只翻这一位的对照
            // 里常驻期整机 `free` 的 alloc 多约 3.5MB（读数见同名笔记）。
            force_eager: true,
            env: font_env,
            boot_role: true,
        },
        FONT_WINDOW_RO,
    );
    if spawned.is_err() && keys != 0 { let _ = berry_handle_close(keys); }
    if spawned.is_err() && query_client != 0 { let _ = berry_handle_close(query_client); }
    if spawned.is_err() { close_frame(reply); }
    if spawned.is_ok() { tree_probe::replace(query_client); }
    match spawned {
        Ok(child) => {
            if let Some(ack) = ack { *ack = BootAck { rx: reply, hp: child.hp }; }
            ps_reg(b"launcher", psp::STATE_ALIVE, 0); // 常驻入账（帽 18 同刀，见 arm 注）
            // app 域服务端端定局：换新收旧（重启路旧值恒已被 supervise
            // 清零——swap-close 防御面，可达路径零触发）。
            let old = APP_SVC.swap(app_svc, Ordering::Relaxed);
            if old != 0 && berry_handle_close(old) != 0 {
                trap();
            }
            // per-app wm 自留面定局（APP_SVC 换新收旧同形——重启路旧值
            // 恒已被 supervise 死亡面清零，swap-close 防御面零触发）；
            // l_cli 已随 extras[0] take 迁入 launcher（wm_cli_h()）。
            let old = LAUNCHER_WMCLI.swap(l_det, Ordering::Relaxed);
            if old != 0 && berry_handle_close(old) != 0 {
                trap();
            }
            LAUNCHER_WMSRV.store(l_wmid, Ordering::Relaxed);
            // SAFETY: svcmgr 单线程独占（boot arm / 稳态 loop 不交叠——
            // PS_TAB 同纪律）。
            unsafe { LAUNCHER_CHILD = Some(child); }
            Ok(())
        }
        Err(()) => {
            // 切片 4.3（FONT_VMO 所有权修正）：字库 VMO 是 `font_vmo()` 的
            // **cache 所有**共享源——失败的借用者不关它。窗口随失败子进程
            // 的地址空间消失，句柄留表供下一次拉起重用；旧形在此 close 后
            // static 仍持死柄，重试拉起即把死柄当 mmio 窗口交 berry-exec
            // （几何查无 → trap，监督者自陷）。
            // 礼物收口按 Fresh / Migrated 分治（berry-exec 分诊旗）：Fresh
            // 形自建端全量回收防表槽泄漏；Migrated 形随 extras 迁走的
            // l_cli/app_cli/in_dup 已不在表——再关即 -EBADF 双关陷阱。
            // **fs_gift 归还不动**（M0 契约：调用方持有）。attach 已成——
            // 先 DETACH 回收 wmd 槽（best effort，失败残留 = v1 安全向）。
            let migrated = matches!(spawn_nomem_take(), Some(SpawnNomem::Migrated));
            if !wm_detach_rpc(l_det) {
                eco_line(console, b"launcher wmdet"); // 13B ≤ 19B
            }
            if berry_handle_close(l_det) != 0 || (app_svc != 0 && berry_handle_close(app_svc) != 0) {
                trap();
            }
            if !migrated {
                if berry_handle_close(l_cli) != 0
                    || (app_svc != 0 && berry_handle_close(app_cli) != 0)
                    || (in_dup != 0 && berry_handle_close(in_dup) != 0)
                {
                    trap();
                }
            }
            eco_line(console, b"launcher spawn");
            Err(migrated)
        }
    }
}

/// app 域 serve 单帧泵（稳态 loop 每轮先收干）：APP_SVC==0 = no-op 零开销
/// （rootfs/裸跑/收口形——rootfs 相零漂的结构保证）；空队 -EAGAIN →
/// false（poll-first 的 poll 半）；命中帧两段分派——LIST 走 1B 门
/// （`parse_request` 恰长执法只面 LIST 空），SPAWN 全帧走
/// `parse_spawn_request`（25B + NUL 补齐纪律），余者 1B `[ST_BAD]`
/// （appproto 烘焙线不变量：非 OK 应答恒 1B）。非 -EAGAIN 错码 trap
/// （断链/野柄 = 死亡面——guifbd serve 同口径，v1 无对端关闭检测）。
fn app_serve_one(console: Handle, list_only: bool) -> bool {
    let svc = APP_SVC.load(Ordering::Relaxed);
    if svc == 0 {
        return false;
    }
    let mut buf = [0u8; appp::FRAME_MAX];
    let mut nbytes = buf.len();
    let mut hs = [0 as Handle; 8]; // 随行收口容量 = channel 上限 8（A2-3）
    let mut nh = hs.len();
    let s = berry_channel_recv(svc, buf.as_mut_ptr(), &mut nbytes, hs.as_mut_ptr(), &mut nh);
    if s == BERRY_ERR_AGAIN {
        return false;
    }
    if s != 0 {
        trap();
    }
    // 随行柄面零实施（v1 wire 无此面）：协议外令牌已入本表——全量丢弃
    // 防表槽泄漏（collect_eof 同款纪律），帧本体照常按字节分派。
    for i in 0..nh {
        let _ = berry_handle_close(hs[i]);
    }
    if nbytes == appp::REQUEST_LEN
        && appp::parse_request(&buf, nbytes) == Some(appp::OP_APP_LIST_REQ)
    {
        app_serve_list(console, svc);
    } else if !list_only && nbytes == appp::REQUEST_LEN
        && appp::parse_request(&buf, nbytes) == Some(appp::OP_APP_LIVE_REQ)
    {
        app_serve_live(svc);
    } else if !list_only && buf[0] == appp::OP_APP_SPAWN_REQ {
        // **op 门先行**（对抗审查 M-B 裁定）：parse_spawn_request 只验帧长
        // + NUL 补齐、op 字节不参与（段① 冻结面）——无此门则任意 op 的
        // 25B 合法补齐帧（含 LIST 尾随形/APP_EVENT 留位/野 op）都被收作
        // SPAWN = 冻结拒面 [ST_BAD] 被反转成执行动作。
        match appp::parse_spawn_request(&buf, nbytes) {
            Some(id) => app_serve_spawn(console, svc, id),
            None => {
                let n = appp::encode_err_reply(&mut buf);
                // 拒面回执：对端 DEAD（launcher 已走）即丢——serve 续命。
                let _ = send_retry(svc, buf.as_ptr(), n);
            }
        }
    } else {
        // 畸形帧（含 1B 裸 SPAWN 头——无 id 段 = 编不出合法请求）：拒面。
        let n = appp::encode_err_reply(&mut buf);
        let _ = send_retry(svc, buf.as_ptr(), n);
    }
    true
}

/// APP_RELOAD debug lane hook kept beside appd serve code.  The channel owner
/// calls this after receiving the explicit gift; production and User builds
/// therefore have no route and no marker.  ACK bytes stay on the dedicated
/// svcctl endpoint and never fall back to `APP_SVC`.
#[allow(dead_code)]
fn app_reload_debug_preflight(
    policy: app_reload_wire::DebugGiftPolicy,
    gift: svcctl::AppReloadDebugGift,
    app_id: &[u8],
) -> bool {
    app_reload_wire::admit_gift(policy, gift, app_id)
}

#[allow(dead_code)]
fn app_reload_debug_reject_ack(out: &mut [u8], request_id: u64, generation: u64) -> Option<usize> {
    app_reload_wire::reject_ack(out, request_id, generation, b"debug gift required")
}

/// APP_LIST 应答流（裁决二 + §5）：N × ENTRY{id,label,w,h,blob_len} + 每
/// 条目 blob 192B 分片（`ChunkStream` 流式——与 `ChunkEncoder` 帧字节
/// 等价（host 测钉），idx 单源纪律同源；零整读窗 = 单页墙修复形）+ 终帧
/// END{n}。数据源 = boot 走查记账表（APP_SLOTS_TBL[..APP_ACCOUNT_N]——
/// 单一事实源；cpio_find 直查会是第二走查面）+ serve 期现查 bap_scan/
/// manifest（四静态窗复用——walk 期借用已随 run_rootfs_child 返回消亡，
/// 单线程零交叠）。**失败隔离逐条目**：scan/parse 失败 = eco 降级行 +
/// 跳过（END n 只计已发——「半张清单不进渲染面」由解码侧 idx/对账执法，
/// 服务侧诚实计数）；icon 面降级合法：头坏/越 64KiB 帽 → w/h=blob_len=0
///（launcher 回默认图标，id/label 面仍完整）。label 缺席回填 id 本串
///（appproto 头注哲学：缺席语义归数据源不进 wire）。
fn app_serve_list(console: Handle, svc: Handle) {
    // SAFETY: 稳态 serve 期单线程独占四窗 + 槽表（walk 已毕；run_rootfs_
    // child 的借用已消亡）——PS_WIN/HEX_WIN 同纪律。
    let step: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(STEP_WIN) as *mut u8, 512)
    };
    // SAFETY: LIST cannot recycle, flush or start another request.
    let mf = manifest_window(unsafe { &mut *core::ptr::addr_of_mut!(CBOX_OUT) });
    let icons: &mut [UiEntry] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(APP_ICON_WIN) as *mut UiEntry,
            UI_ENTRIES,
        )
    };
    let views: &mut [UiEntry] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(APP_VIEWS_WIN) as *mut UiEntry,
            UI_ENTRIES,
        )
    };
    let account = unsafe { core::ptr::addr_of!(APP_ACCOUNT_N).read() };
    #[cfg(not(feature = "watch-semantic-consumer"))]
    let tbl: &[AppSlot] = unsafe {
        core::slice::from_raw_parts(core::ptr::addr_of!(APP_SLOTS_TBL) as *const AppSlot, APP_SLOTS)
    };
    #[cfg(feature = "watch-semantic-consumer")]
    let tbl: &[AppSlot] = &[];
    let mut frame = [0u8; appp::FRAME_MAX];
    let mut sent = 0u32;
    for i in 0..account {
        if !tbl[i].content_ok { continue; }
        let id = &tbl[i].id[..tbl[i].id_len];
        // app-1 D1：APPTOMB 不入走查表（selftest/ 前缀）——列表面零过滤。
        let mut entry_name = [0u8; ENTRY_MAX];
        let sc = match bap_scan(
            step,
            mf,
            &mut entry_name,
            icons,
            views,
            tbl[i].bap_off,
            tbl[i].bap_len,
        ) {
            Ok(sc) => sc,
            Err(_) => {
                eco_app(console, id, b"list skip"); // 服务期扫描败 = 走查后漂移面
                continue;
            }
        };
        let man = match berry_manifest::parse(&mf[..sc.mf_len]) {
            Ok(m) => m,
            Err(_) => {
                eco_app(console, id, b"list skip");
                continue;
            }
        };
        // 生产形仅收集目录，不走 boot 批。列表也不展示冒名或越权申请；
        // APP_SPAWN 不依赖这次过滤，仍独立走完整 app_read_guards。
        if man.id.as_bytes() != id || man.entry.as_bytes() != &entry_name[..sc.entry_len]
            || boot_fs(man.id, man.entry, man.fs).is_none()
        {
            eco_app(console, id, b"list skip");
            continue;
        }
        // label：manifest [ui].label（parse 执法非空 ≤32 ≤ wire 64）缺席回填
        // id 本串——桌显示名恒在。
        let label: &[u8] = match man.ui.and_then(|u| u.label) {
            Some(l) => l.as_bytes(),
            None => id,
        };
        // icon：声明 → 包内条目 + BYI1 头镜像 ui_face 执法——**零整读窗**
        //（单页墙修复：64KiB 静态整读窗会被 elf2flat 补零物化进平像（.bss
        // 文件侧兑现），143360B 顶破 131072 帽——改只验头 10B + `ChunkStream`
        // VMO 逐 ≤192B 直读进帧载荷域，blob 体零驻内存；帧字节与
        // `ChunkEncoder` 等价由 host 测钉）。任何不符 = 合法降级面（
        // 0/0/0——boot 期 APPUI 已验过健康路，此处降级只覆盖 serve 期漂移/
        // 越帽形）；流中途读败 = 该帧零填充 + eco 降级行（流长恒 = 声明
        // ——解码侧 idx/对账执法不破；中途败实际仅 H_ROOTFS 亡一途，
        // send_retry 同死 = 诊断行多数走不到，防御面在）。
        let mut icon_w = 0u32;
        let mut icon_h = 0u32;
        let mut icon_src: Option<(u64, u64)> = None; // (VMO 基址, 声明长)
        if let Some(want) = man.ui.and_then(|u| u.icon) {
            if let Some(e) = ui_find(&icons[..sc.icon_n], want.as_bytes()) {
                let mut hdr = [0u8; 10];
                let len_ok = e.len >= 10 && (e.len as usize) <= APP_ICON_BLOB_MAX;
                if len_ok
                    && berry_vmo_read(H_ROOTFS, hdr.as_mut_ptr(), tbl[i].bap_off + e.off, 10) == 0
                {
                    let w = u16::from_le_bytes([hdr[6], hdr[7]]);
                    let h = u16::from_le_bytes([hdr[8], hdr[9]]);
                    if &hdr[..4] == b"BYI1"
                        && hdr[4] == 1
                        && hdr[5] == 0
                        && w >= 1
                        && h >= 1
                        && w <= APP_ICON_DIM_MAX
                        && h <= APP_ICON_DIM_MAX
                        && u32::from(w) * u32::from(h) <= APP_ICON_PIXELS_MAX
                    {
                        icon_w = u32::from(w);
                        icon_h = u32::from(h);
                        icon_src = Some((tbl[i].bap_off + e.off, e.len));
                    }
                }
            }
        }
        let blob_len = match icon_src {
            Some((_, l)) => l as u32,
            None => 0,
        };
        // 条目头 + blob 分片 + 计数（encode None = id/label 野值——walk/parse
        // 双侧执法下理论不可达，防御跳过不炸 serve：单条目坏不连坐）。
        match appp::encode_entry(&mut frame, id, label, icon_w, icon_h, blob_len) {
            Some(n) => {
                // 对端 DEAD（launcher 已走，send_retry 返 false）：清单流就此
                // 作废——余下条目不再扫描发送，END 帧也无处可投，即止
                //（serve 续命；launcher 死亡面由 launcher_supervise 可见化）。
                if !send_retry(svc, frame.as_ptr(), n) {
                    return;
                }
            }
            None => {
                eco_app(console, id, b"list skip");
                continue;
            }
        }
        if let Some((base, len)) = icon_src {
            let mut stream = appp::ChunkStream::new(len as usize);
            let mut read_ok = true;
            let mut fill = |dst: &mut [u8], off: usize| -> bool {
                if berry_vmo_read(
                    H_ROOTFS,
                    dst.as_mut_ptr(),
                    base + off as u64,
                    dst.len(),
                ) == 0
                {
                    true
                } else {
                    read_ok = false;
                    false
                }
            };
            while let Some(n) = stream.next(&mut frame, &mut fill) {
                if !send_retry(svc, frame.as_ptr(), n) {
                    return; // 对端 DEAD：blob 流与 END 帧无处可投，即止
                }
            }
            if !read_ok {
                // 13B ≤ 24B eco 帽；条目仍计 sent（头已发，降级可见化）。
                eco_app(console, id, b"icon partial");
            }
        }
        sent += 1;
    }
    let n = appp::encode_list_end(&mut frame, sent);
    let _ = send_retry(svc, frame.as_ptr(), n);
}

/// SPAWN 槽回收共面（2026-11-21 真机场 4 槽满案立法——同 id 回收再开与
/// 槽满驱逐最老共用形）：旧尾 take 出表即槽位释放（调用方以该槽入新尾——
/// 与 `app_supervise` 的 take→回表续监督形相对，本路 take 后不复回表）→
/// terminate 幂等面（返回 0 与 -37 同成功续回收——E 臂 X-5 判例：子先退撞
/// terminate 是合法收割态非异常；他码只记账不 trap，真死活归 reap 帽内
/// 裁决）→ `app_reap_tail(killed=true)` 收口（**免 EOF 帽**——外部击杀
/// 形 EOF 结构性永不可能到达〔见 `app_reap_tail` 头注〕，回收/驱逐路恒
/// 毫秒级：terminate/reap/DETACH 全快面，烧帽冻结 serve 环的缺陷面退役；
/// eco 面预期态击杀与真异常退场分诊——`killed` 短行替代 `exit code`/
/// `no EOF` 双降级行）→ cbox 死亡面排液（`app_supervise` 死亡面同式补齐
/// ——回收独占的静桌面账本落盘窗不再跳过；LAUNCHER_INIT_UNTIL 窗闸在
/// `cbox_death_flush` 内自带）。boot 批同步形 `app_reap_tail(killed=false)`
/// 零漂不动。eco 行先于 terminate（意图可见——reap 侧自有 killed 收尾
/// 行；7B/5B ≤ 24B eco 帽）。
fn app_spawn_recycle(console: Handle, children: &mut [Option<AppSpawnTail>], slot: usize, why: &[u8]) {
    let t = match children[slot].take() {
        Some(t) => t,
        None => return,
    };
    eco_app(console, &t.id[..t.id_len], why);
    let rc = berry_process_terminate(t.child.hp, 9);
    if rc != 0 && rc != BERRY_ERR_BAD_STATE {
        eco_app(console, &t.id[..t.id_len], b"term");
    }
    app_reap_tail(console, t, true, false);
    // cbox 刀 2：死亡面排液——`sole` = 被回收者是最后一个活 app（此刻表
    // 全空：本槽 take 后、新尾入表前的窗口），无并发 fs client（同
    // `app_supervise` 死亡面的安全论证；新实例 spawn 在 flush 之后，无
    // 新 fs client 竞态面）。
    let sole = children.iter().all(|c| c.is_none());
    cbox_death_flush(console, sole);
}

/// APP_SPAWN 处置（§5）：id → 记账表定位（boot 走查单源）→ **纯读守卫
/// 先验**（`app_read_guards`，kill-before-validate 反序修正——守卫败 =
/// 拒新不杀旧）→ 槽位预检 → `app_launch` 全守卫复用（bap_scan→manifest
/// →compat→ui→fs 授能→spawn——裁决二论据①「守卫单源」的字面落实）→
/// ACK 耦合律（ok=1 ⇒ err=0）。
/// **M-C 真异步形**（对抗审查后落地，替代 v1 同步现场裁）：app_launch 三元
/// 返尾 `Some(t)` = 拉起成立即刻入 `APP_CHILDREN`、ACK 先发（新尾的
/// collect/reap 归稳态 `app_supervise` 异步兑现——回执不冻 echo/监督；
/// **回收/驱逐路免 EOF 帽恒毫秒级**〔2026-11-21 冻结案主修——terminate/
/// reap/DETACH 全快面，外部击杀形 EOF 结构性永不到达，等待即死代码；
/// 旧「同步 collect_eof 60s + reap 30s 帽」在 ACK 路的残留面随修退役〕
/// ——ACK 延迟上界 = 守卫解析 + 一次 spawn 链，无秒级同步等待面）。
/// ok=1 语义 = **拉起成立**（spawn 面），退出真码归 eco: app 行 + ps
/// 账本异步可见（预期态击杀打 `killed` 短行与真异常退场分诊）。err 值域：
/// 1 = 守卫/拉起败（细节归 eco: app 行；满表不再拒新——同 id 回收再开、
/// 无同 id 驱逐最老〔2026-11-21 真机场 4 槽满案〕，"app slots" 拒新行
/// 退役为不可达防御兜底）、2 = id 不在册、3 = 同 id 已活 ∧ 窗在场（重开
/// =聚焦形——不回收不重拉，eco `alive` 行可见化；launcher 特判走 wmd
/// 焦点面）。console 参数 = svcmgr
/// console（manifest console=true 的 app 诊断直打串口；false 走私有对收集
/// ——boot 批同语义，零新面）。
fn app_serve_spawn(console: Handle, svc: Handle, id: &[u8]) {
    let mut frame = [0u8; appp::FRAME_MAX];
    let account = unsafe { core::ptr::addr_of!(APP_ACCOUNT_N).read() };
    // SAFETY: 同 app_serve_list（只读面）。
    #[cfg(not(feature = "watch-semantic-consumer"))]
    let tbl: &[AppSlot] = unsafe {
        core::slice::from_raw_parts(core::ptr::addr_of!(APP_SLOTS_TBL) as *const AppSlot, APP_SLOTS)
    };
    #[cfg(feature = "watch-semantic-consumer")]
    let tbl: &[AppSlot] = &[];
    let mut hit: Option<(u64, u64)> = None;
    for i in 0..account {
        if tbl[i].content_ok && &tbl[i].id[..tbl[i].id_len] == id {
            hit = Some((tbl[i].bap_off, tbl[i].bap_len));
            break;
        }
    }
    let mut ack_h: Handle = 0; // 回执随行的输入服务端 dup（ok=1 与 err=3 两种回执带；见 app_ack_input_dup）
    let (ok, err) = match hit {
        None => (false, 2), // id 不在册（launcher 注册表外的串号/伪造）
        Some((off, len)) => {
            // SAFETY: 同 app_serve_list——四窗 serve 期独占复用。
            let step: &mut [u8] = unsafe {
                core::slice::from_raw_parts_mut(
                    core::ptr::addr_of_mut!(STEP_WIN) as *mut u8,
                    512,
                )
            };
            let icons: &mut [UiEntry] = unsafe {
                core::slice::from_raw_parts_mut(
                    core::ptr::addr_of_mut!(APP_ICON_WIN) as *mut UiEntry,
                    UI_ENTRIES,
                )
            };
            let views: &mut [UiEntry] = unsafe {
                core::slice::from_raw_parts_mut(
                    core::ptr::addr_of_mut!(APP_VIEWS_WIN) as *mut UiEntry,
                    UI_ENTRIES,
                )
            };
            // kill-before-validate 反序修正（2026-11-21 冻结案审查 P2 两案）
            // ——能先验的只读守卫全部前移到回收/驱逐决策之前：守卫败 =
            // 拒新不杀旧（旧实例零净损失；降级行不再追随 recycle 行之后
            // 误导判读）。守卫面全静态不可翻（cpio 内存驻留/compat 编译
            // 期/FS_A boot 定局），前移价值在定序自洽，不在新覆盖的失败
            // 面（详见 `app_read_guards` 头注）。
            // SAFETY: this read-only pass precedes any recycle. Only a bool
            // escapes it; recycling can use CBOX_OUT before the second pass.
            let mf = manifest_window(unsafe { &mut *core::ptr::addr_of_mut!(CBOX_OUT) });
            if app_read_guards(console, id, off, len, step, mf, icons, views).is_none() {
                (false, 1)
            } else {
                // 槽位预检在 spawn 前（M-C）：不拉起即无收口尾，防占位失败
                // 面；槽位序号此刻锁定（单线程独占，serve 期间无并发插
                // 槽）。满表拒新退役（2026-11-21 真机场 4 槽满案：UI app
                // 泵循环永不自退、销窗不销进程 = 结构性槽泄漏，拒新即用户
                // 体感死锁）——改让路面三序：同 id 回收再开 → 空槽 → 槽满
                // 驱逐最老，serve 恒有槽可入；洪泛点击自驱逐收敛，不再静
                // 默拒。
                //
                // **kill-before-validate 剩余取舍**（守卫过关后的定序仍
                // 先杀后拉）：剩余失败面 = wm attach（attach 即唯一可行
                // 性探针，无廉价预检 RPC）与资源耗尽形 fs dup/spawn 失败
                // ——皆不可前验；kill 先行在其中是承重的：回收的 DETACH
                // 恰腾出 wmd apps 槽（帽 8）供新 attach（先拉后收会在槽
                // 满世界撞 ST_FULL 自锁）。失败净损失面 = 旧已死新被拒、
                // 槽空窗（wmd 楔死形旧窗亦已销）——由下方 `killed for
                // nothing` 行可见化，属取舍内。
                //
                // SAFETY: 读写扫描面（同表读写皆单线程 serve/监督序——回收的
                // take 与收口同 `app_supervise` 独占纪律）。
                let children: &mut [Option<AppSpawnTail>] = unsafe {
                    core::slice::from_raw_parts_mut(
                        core::ptr::addr_of_mut!(APP_CHILDREN) as *mut Option<AppSpawnTail>,
                        APP_SPAWN_LIVE_MAX,
                    )
                };
                // ① 同 id 命中两形（重开=聚焦刀起分野）：**该应用自己的窗可见
                // 或可被露出 = 用户切回**（覆盖态下点回图标/多任务键重开——旧序
                // 一律回收重杀 = 内容全丢，总审计 P2「重开=杀重启」；GUI 根修：
                // 被新应用顶下去收起的窗由 wmd 经 OP_WM_SESSION(SHOW) 取消隐藏
                // + 接焦 + 通知属主重画，v1 单可见下当时在前的应用窗随之收起）
                // → 不回收不重拉：
                // eco `alive` 行 + 已活形回执 err=3（值域扩展——appproto
                // 耦合律零改：ok=0 携非零理由码即合法帧，库头「err 值域
                // v1 无分类面」明文留位；launcher 消费端特判 3 走 wmd 焦
                // 点面不重 spawn），活实例 last_touch_ns 就地刷新（LRU 驱
                // 逐选老序的使用信号——见字段注）；**窗不在场（back/home
                // 销窗未退的真泄漏形——窗亡进程在，聚焦无目标）与表查失
                // 败面（`app_alive_win_present` 头注）= 维持回收再开**（现
                // 状路零新面）。复数同 id 在本刀下**结构性不可达**：本表唯
                // 一新尾插入点（本函数）恒先过 ①，`app_supervise` 只回插
                // 原槽、boot 批不入表——异 id 僵尸的收敛路径 = 表满时点
                // 新 id 触发 ② 驱逐最老，非同 id 点击逐拍收敛。
                let same = (0..APP_SPAWN_LIVE_MAX).find(|&i| {
                    children[i].as_ref().map_or(false, |t| &t.id[..t.id_len] == id)
                });
                // 会话号（GUI 根修：判据按该会话自己的窗——见 app_session_shown；
                // 0 = 同 id 不在表或无 wm 面）。
                let sid = same.map_or(0, |i| children[i].as_ref().map_or(0, |t| t.wm_sid));
                let already = app_spawn_alive_gate(sid);
                // 拉起后的宽限窗（GUI 根修第二轮后半 SV-2）：同 id 实例已拉起、该会
                // 话的窗还没进表（没见过窗）且拉起不到 APP_NOWIN_CAP_NS——这一小段
                // 里再点同一个图标或多任务键，不回收重拉，按已活处理（启动器的双
                // 击去重窗约半秒，罩不住手慢一点的两下；旧形在这里回收重拉，用户
                // 看到的是「点开就退、又开一次」）。判定体在文件尾
                // [`app_spawn_in_grace`]（app_spawn_alive_gate 同款位置约束）。
                let grace = !already
                    && same.map_or(false, |i| children[i].as_ref().map_or(false, app_spawn_in_grace));
                let (slot, killed) = if already || grace {
                    if let Some(i) = same {
                        eco_app(console, id, b"alive");
                        // 使用信号刷新（LRU 选老序源）：保留 = 正在使用，
                        // 驱逐比较器不按入表序误踢活跃实例。
                        if let Some(t) = children[i].as_mut() {
                            t.last_touch_ns = now();
                        }
                    }
                    // 已活短路哨兵——slot/killed 无消费面（下方拉起段被
                    // already/grace 门整体拦截，原槽活实例原样保留）。
                    (usize::MAX, false)
                } else if let Some(i) = same {
                    app_spawn_recycle(console, children, i, b"recycle");
                    (i, true)
                } else {
                    match (0..APP_SPAWN_LIVE_MAX).find(|&i| children[i].is_none()) {
                        Some(i) => (i, false),
                        // ② 槽满驱逐最老：无同 id 且槽全活，last_touch_ns
                        // 最小者让路（选老序源 = 最近使用时刻 LRU，非入表
                        // 序 FIFO——总审计 P3「驱逐选老」2026-11-22 收口：
                        // 正在使用的应用不再被静默踢掉；使用信号刷新面立法
                        // 于 AppSpawnTail.last_touch_ns 字段注，无刷新源时
                        // 恒等 spawn_ns = 入表序，行为零漂；FILES ×3 占槽
                        // 形；None 形以 u64::MAX 退让——全满前提下不可达
                        // 防御面）。
                        None => {
                            let old = app_pick_evict(children);
                            app_spawn_recycle(console, children, old, b"evict");
                            (old, true)
                        }
                    }
                };
                if already || grace {
                    // 已活形回执（宽限期同形）：拉起面整段跳过（sig_guard/
                    // app_launch/槽位写入全零动作——活实例已在目标态或在拉起
                    // 途中，回执 err=3 由 launcher 特判走焦点面）。**这道门必须
                    // 与上面的判定同条件**：只拦 already 时宽限形会带着哨兵槽号
                    // usize::MAX 走进拉起段，拉起第二个实例后按哨兵写表即
                    // 下标越界 panic（诊断镜像上实测：svcmgr 被 G1.5 击杀）。
                    // 回执随行活实例的输入服务端 dup（启动器可能刚重启、feeder 表
                    // 是空的——再给一份才接得上；宽限期里同 id 实例已在表，same
                    // 必命中）。
                    if let Some(i) = same {
                        ack_h = app_ack_input_dup(console, id, children[i].as_ref().map_or(0, |t| t.input_srv));
                    }
                    (false, 3)
                } else {
                    // P3 案 c：装载期验签守卫（调用侧插入——boot 批同源单点，头注/
                    // app_launch 注记；先于 app_launch = 验签子独立解析面零漂）。
                    let sig_ok = p3_sig_guard(console, id, off, len, step);
                    if tree_probe::product_locked() && !sig_ok {
                        eco_app(console, id, sigproto::ECO_SIG_REFUSED);
                        (false, 4)
                    } else {
                    // SAFETY: any recycle and death flush are complete.
                    // app_launch re-reads the manifest; no cached view survives.
                    let mf = manifest_window(unsafe { &mut *core::ptr::addr_of_mut!(CBOX_OUT) });
                    let (_, _, tail) = app_launch(
                        console,
                        FS_A.load(Ordering::Relaxed),
                        false, // SPAWN RPC 形：launcher 点击拉起，裁决 B deferral 不适用
                        false, // 不吃回读等待门：ACK 不被门拖住
                        id,
                        off,
                        len,
                        step,
                        mf,
                        icons,
                        views,
                    );
                    match tail {
                        Some(t) => {
                            // 拉起成立：尾入子表（slot 由预检锁定），ACK 即刻——
                            // 收口归稳态 app_supervise（M-C 异步形）。回执随行新实例
                            // 输入服务端的一份 dup（简报 S5）。
                            ack_h = app_ack_input_dup(console, id, t.input_srv);
                            // SAFETY: 单线程独占写面（slot 此刻必空——预检后无
                            // 第二插入点）；tuple 首值谓词与 tail 同源（Ok 臂
                            // 恒 (true, _, Some)，Err 臂恒 (false, _, None)）。
                            let children: &mut [Option<AppSpawnTail>] = unsafe {
                                core::slice::from_raw_parts_mut(
                                    core::ptr::addr_of!(APP_CHILDREN)
                                        as *mut Option<AppSpawnTail>,
                                    APP_SPAWN_LIVE_MAX,
                                )
                            };
                            children[slot] = Some(t);
                            (true, 0)
                        }
                        // 拉起败（守卫已过关 = 剩余失败面：fs dup/wm attach/
                        // spawn）：预检槽位自然空置，无需归还动作。本路先杀过
                        // 旧实例（killed）时净损失可见化——判读不与正常回收混
                        // 同。18B ≤ 24B eco 帽。
                        None => {
                            if killed {
                                eco_app(console, id, b"killed for nothing");
                            }
                            (false, 1)
                        }
                    }
                    }
                }
            }
        }
    };
    let n = match appp::encode_spawn_ack(&mut frame, ok, err) {
        Some(n) => n,
        None => trap(), // 耦合律执法面——本侧构造恒合法，不可达防御
    };
    // ACK：对端 DEAD（launcher 点击后已走）即丢——app 已拉起，收口归稳态
    // app_supervise，不因无人收 ACK 回滚。
    app_spawn_ack_send(console, svc, id, &frame[..n], ack_h);
}

fn desktop_selfheal_receipt(
    console: Handle,
    child: Child,
    restarted: bool,
) {
    let mut line = [0u8; desktop_tx::SELFHEAL_RECEIPT_MAX];
    let n = desktop_tx::format_selfheal_receipt(
        &mut line,
        child,
        restarted,
    );
    let _ = send_retry(console, line.as_ptr(), n);
}

#[cfg(feature = "watch-semantic-consumer")]
fn desktop_selfheal_degraded(_console: Handle) {}

#[cfg(not(feature = "watch-semantic-consumer"))]
fn desktop_selfheal_degraded(console: Handle) {
    // Reuse the retry counter's terminal value as the boot-local one-shot
    // latch; no second BSS scalar or state channel is needed.
    if DESKTOP_SELFHEAL_RETRIES.load(Ordering::Relaxed) == 4 {
        return;
    }
    DESKTOP_SELFHEAL_RETRIES.store(3, Ordering::Relaxed);
    if DESKTOP_SELFHEAL_RETRIES
        .compare_exchange(3, 4, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    { return; }
    // Reuse the boot READY_DIAG renderer. The forced product verdict is
    // sticky, while the wire remains the existing 14-field READY_DIAG line.
    let mut snapshot = [0u8; 230];
    let n = product_ready(
        console,
        true,
        None,
        false,
        svcmgr::product_ready::Confirmed::default(),
        &mut snapshot, true,
    );
    if n == 0 {
        // The runtime transition must still leave one product verdict when a
        // late boot contract snapshot is unavailable; unknown identity is a
        // fail-closed fallback, never a fixed board/product assertion.
        const FALLBACK: &[u8] = b"READY_DIAG state=UNREADY product=unknown board=unknown reason=DESKTOP_SELFHEAL target=desktop cap=display:primary policy=required detail=retry-exhausted form=desktop screen=absent gpu=none appd=absent launcher=absent net=absent\n";
        let _ = send_retry(console, FALLBACK.as_ptr(), FALLBACK.len());
    }
}

/// Direction 4.7 supervisor.  A complete four-child set is treated as one
/// transaction: detect one death, reuse the 4.3 stop/undo transaction, then
/// retry the complete START_ORDER up to three times per boot.
/// Returning `true` tells the caller not to run the old independent
/// supervisors in the same loop iteration.
#[inline(never)]
fn desktop_selfheal_supervise(console: Handle) -> bool {
    let mut crashed = None;
    for child in desktop_tx::START_ORDER {
        let slot = desktop_rt_children()[child.idx()];
        let Some(c) = (unsafe { (&*slot).as_ref() }) else { return false };
        // Use this generation's live handle, never one cached across a stop.
        // The injection itself isn't evidence; only the poll below is.
        if desktop_runtime_fault_take(child) {
            let rc = berry_process_terminate(c.hp, 9);
            if rc != 0 && rc != BERRY_ERR_BAD_STATE { trap(); }
        }
        let mut obs = 0u64;
        let status = berry_object_wait_one(c.hp, SIGNAL_TERMINATED, 0, &mut obs);
        if status == BERRY_ERR_AGAIN {
            continue;
        }
        if status != 0 || obs & SIGNAL_TERMINATED == 0 {
            trap();
        }
        crashed = Some(child);
        break;
    }
    let Some(child) = crashed else { return true };
    if !desktop_rt_stop(console, desktop_fault_diag()) {
        desktop_selfheal_degraded(console);
        return true;
    }

    if DESKTOP_SELFHEAL_RETRIES.load(Ordering::Relaxed) < 3
        && desktop_rt_start(console, desktop_fault_diag())
    {
        DESKTOP_SELFHEAL_RETRIES.fetch_add(1, Ordering::Relaxed);
        desktop_selfheal_receipt(console, child, true);
        return true;
    }
    desktop_selfheal_receipt(console, child, false);
    desktop_selfheal_degraded(console);
    true
}

/// launcher 监督探活（裁决四-d 最小件）：`berry_object_wait_one(hp,
/// TERMINATED, deadline=0)` **poll 形**（berry-sys 文档形——非阻塞单点
/// 查询，选形依据：稳态 loop 每轮调用，阻塞形会卡死 echo 紧环；hp 恒由
/// LAUNCHER_CHILD 持有，与 guifbd 三路轮询同零成本量级）。命中 = 崩溃面：
/// reap（TERMINATED 已落 → 内部 wait 瞬回）→ ps_exit 账本收口 → eco 行
/// loud（**非 smoke 标记**——崩溃本是异常面，十段对拍不承crash行）→
/// APP_SVC 收口（对端已死，serve 面撤；已 close 值不可复用 → swap 清零）→
/// per-app wm 通道注销（K1：DETACH 回收 wmd apps 槽）→ **一次重启帽**
/// （LAUNCHER_RESTARTED swap 惯取——帽后再生崩溃 = 终报不再试、打一行
/// `eco: launcher restart cap exhausted`：循环
/// 重启风暴比不重启更伤稳态，kill criteria 5 的对面）。重启 fs gift =
/// FS_A 常驻别名现 dup（无 fs 装配形 FS_A==0 → 0 直传 = [wm] 截断形，
/// 同 boot 契约）。
fn launcher_supervise(console: Handle) {
    let hp = match unsafe { &*core::ptr::addr_of!(LAUNCHER_CHILD) } {
        Some(c) => c.hp,
        None => return, // 无 launcher（rootfs 形/已收口）——no-op 零开销
    };
    let mut obs = 0u64;
    let s = berry_object_wait_one(hp, SIGNAL_TERMINATED, 0, &mut obs);
    if s == BERRY_ERR_AGAIN {
        return; // 存活常态（poll 未命中）
    }
    if s != 0 {
        trap(); // poll 野柄 = 表异常（死亡面——guifbd 同口径）
    }
    // 崩溃面：reap 全链收口（wait 已命中 → 内部 wait 瞬回；&self 借用形——
    // 柄集由其内部收链，Err = 句柄留存有界泄漏的既定政策，账本仍收口）。
    // SAFETY: 同上借用纪律（单线程独占）。
    let code = match unsafe { (&*core::ptr::addr_of!(LAUNCHER_CHILD)).as_ref() } {
        Some(c) => match c.reap() {
            Ok(c) => c,
            Err(()) => 1, // 读码失败防御面——非零标记（eco 行已响）
        },
        None => return, // 理论不可达（hp 借用自 Some 支）——防御直退
    };
    // SAFETY: 单线程独占（稳态 loop 内，装配/serve 不交叠）。
    unsafe { LAUNCHER_CHILD = None; }
    tree_probe::replace(0);
    ps_exit(b"launcher", code);
    eco_line(console, b"launcher died");
    launcher_release(console);
    if LAUNCHER_RESTARTED.swap(1, Ordering::Relaxed) == 0 {
        launcher_respawn(console);
    } else {
        // 一次重启帽已用：不再重拉，桌面从此没有启动器（屏幕停在最后一帧、
        // 三键与图标全无反应——SX-2 实测）。这一行是串口上唯一的「不再试」证据
        // （简报 S6「失败看得见」；非标记行，每靴至多一次）。eco_line 的 24B
        // 窗装不下本行，直发。
        let line = *b"eco: launcher restart cap exhausted\n";
        send_retry(console, line.as_ptr(), line.len());
    }
}

fn launcher_release(console: Handle) {
    let old = APP_SVC.swap(0, Ordering::Relaxed);
    if !close_owned_handle(old) {
        trap();
    }
    // init 窗随死亡收口（[5]）：此后队列里的在途 fs 应答 = 死者孤儿，
    // drain_stale 吃它们正是本义（窗已无保护对象）。
    LAUNCHER_INIT_UNTIL.store(0, Ordering::Relaxed);
    // per-app wm 通道注销（K1 §1.3——launcher 退出面同 app_reap_tail 款）：
    // 进程已死（l_cli 原柄随子表销毁——自留 dup 是 cli 侧唯一活读者）→
    // DETACH 发自留 dup、wmd 以到达通道命中摘除（回收 wmd apps 槽 + wait
    // 集位——重启装配随后自获新通道）。失败 loud 一次（wmd 楔死残留 =
    // v1 安全向）；用毕 dup 收口。
    let l_cli = LAUNCHER_WMCLI.swap(0, Ordering::Relaxed);
    let _l_wmid = LAUNCHER_WMSRV.swap(0, Ordering::Relaxed);
    if l_cli != 0 {
        if !wm_detach_rpc(l_cli) {
            eco_line(console, b"launcher wmdet"); // 13B ≤ 19B
        }
        if !close_owned_handle(l_cli) {
            trap();
        }
    }
}

/// launcher 重装结果：`Ok(())` = 子柄在席；`Err(migrated)` = 装配失败且
/// spawn 败在 env send **之后**（礼物已迁走——调用方的 fs gift 不可再关）。
fn launcher_respawn(console: Handle) -> bool {
    let mut fs_dup: Handle = 0;
    // R1 判别器 v2 同门（boot arm 同款）：冻结相 BLK_OK=0 → 重启装配
    // 仍 [wm] 截断形——fs_a 别名 dup 交 launcher = park 骨架不读 fs 暂
    // 无害——当年的形契约：段③ 布局读起即成 bsh↔launcher 双读者混流面
    // （C-1 刀 3 同款回混危害类）；应答私有化之后不再混流，形契约原样保留。
    let fs_a = if BLK_OK.load(Ordering::Relaxed) != 0 {
        FS_A.load(Ordering::Relaxed)
    } else {
        0
    };
    if fs_a != 0 && berry_handle_duplicate(fs_a, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER, &mut fs_dup) != 0 {
        eco_line(console, b"launcher fs");
        return false;
    }
    match launcher_assemble(console, fs_dup, None) {
        Ok(()) => {
            // gen-2 init 窗开闸（[5]，见 LAUNCHER_INIT_UNTIL 头注）：gen-2
            // 自此刻起持 fs dup 重入 init，死亡排液面让窗（帽 10s 到点自
            // 失效——init-done 无信号，时间界唯一可执法面）。
            LAUNCHER_INIT_UNTIL.store(now() + LAUNCHER_INIT_CAP_NS, Ordering::Relaxed);
            true
        }
        Err(migrated) => {
            // 归还契约配套：败路 fs_dup 原样退回 = 本路自持（boot arm 调用
            // 点 fs_client 流 bsh，本路无下游）——显式 close 防表槽泄漏。
            // 切片 4.3：spawn 败在 env send 后（Migrated）时 fs_dup 已随
            // 礼物迁走——再关即 -EBADF 双关陷阱，跳过。
            if !migrated && fs_dup != 0 && berry_handle_close(fs_dup) != 0 {
                trap();
            }
            eco_line(console, b"launcher restart");
            false
        }
    }
}

/// wmd spawn 装配芯（I2——boot arm 与监督一次重启共用形，launcher_
/// assemble 同款提取）。契约：`gifts` 四枚 = env 冻结 8/8 的 extras
/// （wm_srv/push_srv/present_cli/hdi_cli——boot 路四原件、重启路四源现
/// dup）由调用方持有；Some = spawn Ok（四枚随 extras **take 迁入**，子柄
/// 归调用方落 `WMD_CHILD` + ps_reg）；None = Err 全在 env send 前（四枚
/// 原样在本表，收口义务在调用方）。boot-only 面（gfxdemo 交接 w_cli /
/// WMD_PUSH_B / WMD_CLI_DUP / 订阅代发）不属本芯——留在 boot arm。
fn wmd_spawn(
    console: Handle,
    data_off: u64,
    data_len: u64,
    gifts: &[Handle; 4],
) -> Option<ChildHandles> {
    match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/gui-wmd",
            data_off,
            data_len,
            stdout: console,
            stack_pages: 8,
            stdin_feed: Some(&[]),
            stdin_handle: None,
            args: &[],
            extra_gifts: gifts,
            mmio_vmo: None,
            mmio_va: 0,
            intent: 0,
            force_eager: true,
            env: &[],
            boot_role: true,
        },
    ) {
        Ok(child) => Some(child),
        Err(()) => None,
    }
}

/// wmd 监督探活（I2 wmd 停摆根治刀 · SPEC §2——`launcher_supervise` 先例
/// 「一次重启」语义复用）：poll `wait_one(hp, TERMINATED, 0)` 命中 = 死亡
/// 面 → reap 全链收口 → **ps 谎账修**（旧「常驻不 reap」形死后表恒 ALIVE
/// ——停摆整场无人察觉的谎面；EXITED 即 psproto 的死态 wire 真值——库无
/// STATE_DEAD 常量）→ eco 行 loud → 一次重启帽（WMD_RESTARTED swap 惯取
/// ——帽后再死 = 终报不再试）内四常驻源现 dup 重组同形 extras 重拉
/// （`wmd_spawn` 共用芯）→ 重启成 ps_reg ALIVE 真值覆盖。
/// **重启承接面**（同通道对象续命——内核 v1 无对端关闭检测、互钉环上端点
/// 恒活）：新 wmd 承接 WMD_CLI_DUP 控制面（重启后新 spawn 的 [ui] app 走
/// 新 attach 续通）与 inputd/WMD_PUSH_B 推送面（I3 inputd 门控修的前提）。
/// **v1 接受注记（SPEC §2 K1）**：旧 per-app apps 表随 wmd 死清零——活着
/// 的 app/launcher 旧通道端互钉死端（陈 send 进无人读队列、对端 recv 恒
/// EAGAIN 不报错——内核 v1 诚实缺口），自愈归客户端自身监督面（launcher
/// 300s 帽 park/重拉挂账，超范围）；guifbd wm 表跟随面同滞旧订阅通道静默
/// 降级（guifbd 首收 'm' 后已 close stdin 端——二次投递无读者结构性不可
/// 达，故不重订阅：新 wmd 零订阅者照常服务，wm 域真值以新 RPC 面为准）。
/// 重启路败面（cpio 缺/dup/spawn）= loud 不 trap（launcher fs dup 先例
/// ——监督面自身永不自杀）。
fn wmd_supervise(console: Handle) {
    let hp = match unsafe { &*core::ptr::addr_of!(WMD_CHILD) } {
        Some(c) => c.hp,
        None => return, // 无 wmd（rootfs 形/已收口/重启未成）——no-op 零开销
    };
    let mut obs = 0u64;
    let s = berry_object_wait_one(hp, SIGNAL_TERMINATED, 0, &mut obs);
    if s == BERRY_ERR_AGAIN {
        return; // 存活常态（poll 未命中）
    }
    if s != 0 {
        trap(); // poll 野柄 = 表异常（launcher_supervise 同口径）
    }
    // 死亡面：reap 全链收口（wait 已命中 → 内部 wait 瞬回；Err = 句柄留存
    // 有界泄漏的既定政策，账本仍收口——launcher 同形）。
    let code = match unsafe { (&*core::ptr::addr_of!(WMD_CHILD)).as_ref() } {
        Some(c) => match c.reap() {
            Ok(c) => c,
            Err(()) => 1, // 读码失败防御面——非零标记（eco 行已响）
        },
        None => return, // 理论不可达（hp 借用自 Some 支）——防御直退
    };
    // SAFETY: WMD_CHILD 单线程独占（稳态 loop 内，装配/serve 不交叠）。
    unsafe { WMD_CHILD = None; }
    ps_exit(b"gui-wmd", code);
    eco_line(console, b"wmd died");
    if WMD_RESTARTED.swap(1, Ordering::Relaxed) != 0 {
        return; // 一次重启帽已用——终报不再试（循环重启风暴比不重启更伤稳态）
    }
    wmd_respawn(console, true);
}

fn wmd_respawn(console: Handle, stranded: bool) {
    // 门 = cpio gui-wmd 在席（镜像被裁剪角：loud 即止，零 dup 零 spawn）。
    let (data_off, data_len) = match cpio_find(H_ROOTFS, b"bin/gui-wmd") {
        Some(g) => g,
        None => {
            // 验尸面区分：本行 = 重启**未试**（镜像无件）；成功路才打
            // "wmd restart"——两态同串会让串口对拍把「没重启」读成「重启
            // 过」（I4 复核当场修）。
            eco_line(console, b"wmd noimg");
            return;
        }
    };
    // 四常驻源齐判（唯一 store 点 = boot Ok 路，先于稳态 loop 可达——本判
    // 结构性恒过；判零直退 = 防御带）。
    let wm_srv_src = WMD_WM_SRV_SRC.load(Ordering::Relaxed);
    let push_srv_src = WMD_PUSH_SRV_SRC.load(Ordering::Relaxed);
    let present_src = WMD_PRESENT_SRC.load(Ordering::Relaxed);
    let hdi_src = WMD_HDI_SRC.load(Ordering::Relaxed);
    if wm_srv_src == 0 || push_srv_src == 0 || present_src == 0 || hdi_src == 0 {
        return;
    }
    // 四源现 dup（boot arm 同掩码）——败/半途败 = 已成份回收 + loud 放弃
    // 重启（监督面零 trap——launcher fs dup 先例）。
    let mut gifts = [0 as Handle; 4];
    let dm = RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE;
    for (src, g) in [wm_srv_src, push_srv_src, present_src, hdi_src]
        .iter()
        .zip(gifts.iter_mut())
    {
        if berry_handle_duplicate(*src, dm, g) != 0 {
            for h in gifts {
                if h != 0 && berry_handle_close(h) != 0 {
                    trap();
                }
            }
            eco_line(console, b"wmd dup");
            return;
        }
    }
    // 切片 4.3：一次性事务故障注入（after-inputd）——偏移错一字节让
    // berry-exec 的 ELF 头前置检真实失败（Fresh 形）。置位只在 start 事务
    // 内、消费即清；监督死亡面永不读到。
    let data_off = if DESKTOP_SPAWN_FAULT.swap(0, Ordering::Relaxed) != 0 { data_off + 1 } else { data_off };
    match wmd_spawn(console, data_off, data_len, &gifts) {
        Some(child) => {
            ps_reg(b"gui-wmd", psp::STATE_ALIVE, 0); // 重启真值覆盖（ps 谎账修复续面）
            // SAFETY: 同上单线程独占。
            unsafe { WMD_CHILD = Some(child); }
            eco_line(console, b"wmd respawn");
            // B1 ② stranded 对账可见化（总审计 P1——本 fn 头注 v1 接受域
            // 注记升级为串口可见）：重启成功即提示活客户端（launcher/各
            // [ui] app）旧 wm 通道端互钉死端——陈 send 进无人读队列、对端
            // recv 恒 EAGAIN 不报错（内核 v1 无对端关闭检测）。v1 不做
            // 通盔回收（对端生死的诚实信号缺位，回收 = 误伤活端——换手
            // 面 WMD_CLI_DUP/四源已续命，旧端自愈归客户端自身监督：新
            // spawn 走新 attach、launcher 300s 帽 park/重拉）。行 16B ≤
            // eco_line 18B 窗；场后判读不再依赖源码头注。
            if stranded { eco_line(console, b"wmd stranded cli"); }
        }
        None => {
            // Err 全在 env send 前——四 dup 原样在本表，显式回收防表槽泄
            // 漏（boot Err 路同款枚举）。账本保持上方 EXITED 真值（死 = 终
            // 态事实；重启失败只 loud 不改写——SPAWNFAIL 属 boot 拉起面）。
            // 切片 4.3：败在 env send 后（Migrated）时四 dup 已随礼物迁走
            // ——再关即 -EBADF 双关陷阱，零收口（berry-exec 分诊旗）。
            if !matches!(spawn_nomem_take(), Some(SpawnNomem::Migrated)) {
                for h in gifts {
                    if h != 0 && berry_handle_close(h) != 0 {
                        trap();
                    }
                }
            }
            eco_line(console, b"wmd respawn fail");
        }
    }
}

/// guifbd 监督探活（B1 总攻 P0 簇——`wmd_supervise` 先例「一次重启」语义
/// 复用，根治「guifbd 死 = 全显示永久灭且无人知」零监督面）：poll
/// `wait_one(hp, TERMINATED, 0)` 命中 = 死亡面 → reap 全链收口 → ps 谎账
/// 修（旧「常驻不 reap」形死后表恒 ALIVE——EXITED 即 wire 真值）→ eco
/// 行 loud → 一次重启帽（`GUIFBD_RESTARTED` swap 惯取——帽后再死 = 终报
/// 不再试）内重拉。重启装配 = boot 拉起段照抄形（两对 RPC 面 fresh 建 +
/// vgpu 交接照抄），两件 boot 授能一次性件按 B1 再生：fbinfo = 字节快照
/// 重建 VMO 副本（H_FBINFO 无 DUPLICATE 权且原 VMO 已随首 spawn 迁入即
/// 死——快照是唯一源）；fbpipe = 新建哑对（H_FBPIPE 同因不可 dup，console
/// 侧对端无法从用户面重配——上屏文本面死亡为 v1 接受域，串口面全量在）。
/// **stranded 对账（v1 接受域，同 wmd_supervise 头注同类）**：在席 wmd
/// 自持旧 present/hdi 客户端端互钉死端（内核 v1 无对端关闭检测）——本刀
/// 只换新收旧 `WMD_PRESENT_SRC`/`WMD_HDI_SRC`（swap-close-store），后续
/// wmd 重启经四源现 dup 即收敛到新 guifbd（同通道对象续命的收敛补面）；
/// 不对 wmd 做通道回收（回收 = 误伤活端）。wm 表跟随面重订阅
/// （WMD_CLI_DUP≠0 时 `wm_subscribe_deliver`——新 guifbd 的 AwaitHandle
/// 帽内接 'm'，帽到自落 Disabled 缺省安全）。重启路败面（cpio 缺/快照
/// 重建败/哑对败/源 dup 败/spawn 败）= loud 不 trap（监督面自身永不
/// 自杀——launcher fs dup 先例）。
fn guifbd_supervise(console: Handle) {
    let hp = match unsafe { &*core::ptr::addr_of!(GUIFBD_CHILD) } {
        Some(c) => c.hp,
        None => return, // 无 guifbd（rootfs 形/已收口/重启未成）——no-op 零开销
    };
    let mut obs = 0u64;
    let s = berry_object_wait_one(hp, SIGNAL_TERMINATED, 0, &mut obs);
    if s == BERRY_ERR_AGAIN {
        return; // 存活常态（poll 未命中）
    }
    if s != 0 {
        trap(); // poll 野柄 = 表异常（wmd_supervise 同口径）
    }
    // 死亡面：reap 全链收口（wait 已命中 → 内部 wait 瞬回；Err = 句柄留存
    // 有界泄漏的既定政策，账本仍收口——wmd 同形）。
    let code = match unsafe { (&*core::ptr::addr_of!(GUIFBD_CHILD)).as_ref() } {
        Some(c) => match c.reap() {
            Ok(c) => c,
            Err(()) => 1, // 读码失败防御面——非零标记（eco 行已响）
        },
        None => return, // 理论不可达（hp 借用自 Some 支）——防御直退
    };
    // SAFETY: GUIFBD_CHILD 单线程独占（稳态 loop 内，装配/serve 不交叠）。
    unsafe { GUIFBD_CHILD = None; }
    ps_exit(b"guifbd", code);
    eco_line(console, b"guifbd died");
    // present/hdi 源清场：旧 guifbd 服务端已死，本表源 dup 成互钉死端
    //（wmd 自持 dup 不受影响——stranded 接受域见头注）——swap-close 收口。
    let old_p = WMD_PRESENT_SRC.swap(0, Ordering::Relaxed);
    if old_p != 0 && berry_handle_close(old_p) != 0 {
        trap();
    }
    let old_h = WMD_HDI_SRC.swap(0, Ordering::Relaxed);
    if old_h != 0 && berry_handle_close(old_h) != 0 {
        trap();
    }
    // Drop on every early return; only one reissue is permitted by supervision.
    struct LastSource(Handle);
    impl Drop for LastSource {
        fn drop(&mut self) { close_frame(self.0); }
    }
    let source = LastSource(FRAME_SOURCE.swap(0, Ordering::Relaxed));
    if GUIFBD_RESTARTED.swap(1, Ordering::Relaxed) != 0 {
        return; // 一次重启帽已用——终报不再试（循环重启风暴比不重启更伤稳态）
    }
    guifbd_respawn(console, source.0, None);
}

fn guifbd_respawn(console: Handle, source: Handle, defer: Option<&mut Handle>) {
    // 门 = cpio guifbd 在席（镜像被裁剪角：loud 即止——「没重启」与「重启
    // 过」两态分串，wmd noimg 同款）。
    let (data_off, data_len) = match cpio_find(H_ROOTFS, b"bin/guifbd") {
        Some(g) => g,
        None => {
            eco_line(console, b"guifbd noimg");
            return;
        }
    };
    // 装配件再生①：fbinfo 副本（快照 → vmo_create+commit+write——guifbd
    // 无 fbinfo 即 park，宁不拉不拉成僵尸：败 = loud 放弃重启，帽已用即
    // 终态）。
    let mut info_vmo: Handle = 0;
    // SAFETY: 快照静态 boot 期一次性写、此处只读（单线程不交叠）。整页 4096
    // （开机双模式契约 §5）——重启的 guifbd 读整页即得开机面第 10 到 14 域与
    // 装载器日志；VMO 本就 vmo_create(4096)，写长从 72 变 4096 零几何变化。
    let snap: &[u8; FBINFO_PAGE] = unsafe { &*core::ptr::addr_of!(GUIFBD_FBINFO_SNAP) };
    if berry_vmo_create(4096, 0, &mut info_vmo) != 0
        || berry_vmo_commit(info_vmo, 0, 4096) != 0
        || berry_vmo_write(info_vmo, snap.as_ptr(), 0, snap.len()) != 0
    {
        if info_vmo != 0 {
            let _ = berry_handle_close(info_vmo); // 半途败——已成份止损（监督面零 trap）
        }
        eco_line(console, b"guifbd fbinfo");
        return;
    }
    // 装配件再生②：fbpipe 哑对（交接端随 gift 迁入，本端留表即留命——
    // 对端保活使子侧 recv 恒 EAGAIN 无错码；上屏文本面 v1 不可再生）。
    let (pipe_peer, pipe_dummy) = channel_pair();
    // 两对 RPC 面 + vgpu 交接对（boot arm 同形 fresh 建）。
    let (p_cli, present_srv) = channel_pair();
    let (h_cli, hdi_srv) = channel_pair();
    let (fx_a, fx_b) = channel_pair();
    // 源先 dup（wmd_supervise 四源先 dup 同形）：present/hdi 客户端端各四权
    // 一枚——败 = 已成份回收 + loud 放弃（close 败 = 表异常 trap——wmd
    // respawn fail 路同款）。
    let mut p_src: Handle = 0;
    let mut h_src: Handle = 0;
    let dm = RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE;
    if berry_handle_duplicate(p_cli, dm, &mut p_src) != 0
        || berry_handle_duplicate(h_cli, dm, &mut h_src) != 0
    {
        for h in [info_vmo, pipe_dummy, pipe_peer, present_srv, p_cli, hdi_srv, h_cli, fx_a, fx_b, p_src] {
            if h != 0 && berry_handle_close(h) != 0 {
                trap();
            }
        }
        eco_line(console, b"guifbd dup");
        return;
    }
    match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/guifbd",
            data_off,
            data_len,
            stdout: console,
            stack_pages: 12, // boot arm 同值（wm 面两栈帧扩域定谳——见 boot 注）
            stdin_feed: None,
            stdin_handle: Some(fx_b), // 交接对读端（被 send take 迁入）
            args: &[],
            extra_gifts: &[info_vmo, pipe_dummy, present_srv, hdi_srv],
            mmio_vmo: Some(H_FB),
            mmio_va: FB_VA,
            intent: 0,
            force_eager: true,
            env: &[],
            boot_role: true,
        },
    ) {
        Ok(child) => {
            ps_reg(b"guifbd", psp::STATE_ALIVE, 0); // 重启真值覆盖（ps 谎账修复续面）
            // 源换新定局：死亡面已清零，swap-close 收旧 = 防御带（可达路
            // 径零触发——launcher_assemble APP_SVC 同款注释先例）。
            let old = WMD_PRESENT_SRC.swap(p_src, Ordering::Relaxed);
            if old != 0 && berry_handle_close(old) != 0 {
                trap();
            }
            let old = WMD_HDI_SRC.swap(h_src, Ordering::Relaxed);
            if old != 0 && berry_handle_close(old) != 0 {
                trap();
            }
            let old_peer = GUIFBD_FBPIPE_PEER.swap(pipe_peer, Ordering::Relaxed);
            if old_peer != 0 && berry_handle_close(old_peer) != 0 {
                trap(); // 理论不可达（帽内仅一次重启）——防御带
            }
            // vgpu 交接（boot arm 同形照抄）：H_MMIO 父侧第二映射入子空间
            // VIRTIO_MMIO_VA，经交接对发 'w'/'n'（无窗/失败发 'n'——子缺省
            // 安全落 Ramfb）。
            let mut va = VIRTIO_MMIO_VA as usize;
            let ok = berry_vmar_map(
                child.hv,
                0,
                H_MMIO,
                0,
                &mut va,
                VIRTIO_MMIO_SLOTS * VIRTIO_MMIO_STRIDE,
                RIGHT_READ | RIGHT_WRITE,
            ) == 0
                && va == VIRTIO_MMIO_VA as usize;
            let tag = if ok { b"w" } else { b"n" };
            let sent = berry_channel_send(fx_a, tag.as_ptr(), 1, core::ptr::null(), 0) == 0;
            if !sent { eco_line(console, b"guifbd handoff"); }
            let frame_sent = sent && frame_handoff(source, fx_a);
            // SAFETY: 同上单线程独占。
            unsafe { GUIFBD_CHILD = Some(child); }
            // wm 表跟随面重订阅（WMD_CLI_DUP==0 静默跳过——头注；'m' 为
            // 交接通道在 'w'/'n' 和可选 'f' 后，boot 代发块同序）。
            // 重装时 wmd 尚未复活，禁止向无人读的旧端发订阅。
            close_frame(p_cli);
            close_frame(h_cli);
            if let Some(dst) = defer {
                // 自检窗成功条件包含实际再授权，不能只凭源柄数值未变。
                if frame_sent { *dst = fx_a; } else { close_frame(fx_a); }
            } else {
                wm_subscribe_deliver(console, fx_a);
                close_frame(fx_a);
            }
            eco_line(console, b"guifbd respawn");
        }
        Err(()) => {
            // Err 全在 env send 前——全部 fresh/再生件未被 take，显式回收
            // 防表槽泄漏（boot Err 路同款枚举）；哑对本端随收（交接端无
            // 主）。账本保持上方 EXITED 真值（wmd respawn fail 同款）。
            for h in [
                info_vmo,
                pipe_dummy,
                pipe_peer,
                p_src,
                h_src,
                present_srv,
                p_cli,
                hdi_srv,
                h_cli,
                fx_a,
                fx_b,
            ] {
                if h != 0 && berry_handle_close(h) != 0 {
                    trap();
                }
            }
            eco_line(console, b"guifbd resp fail");
        }
    }
}

/// inputd 监督探活（B1 总攻 P0 簇——`wmd_supervise` 先例「一次重启」语义
/// 复用，根治「inputd 死 = 全输入永久灭且无人知」零监督面）：poll 探活 +
/// 死亡面 reap 收口 + ps 谎账修 + eco 行 loud + 一次重启帽（`INPUTD_
/// RESTARTED` swap 惯取）内重拉。重启装配 = boot 拉起段照抄形：input 域
/// 通道 fresh 建 + `INPUT_A` 换新收旧（swap-close-store——旧端对端已死，
/// bsh/launcher 自持 dup 成互钉死端接受域；后续 launcher 重启经新值现
/// dup 即收敛）。wmd push 面条件装配（boot WMD_PUSH_B≠0 形的监督路镜像，
/// 判据改 `WMD_PUSH_SRV_SRC`≠0 = wmd boot Ok 过）：新建推送对——cli 端随
/// gift 迁入新 inputd，srv 端换 `WMD_PUSH_SRV_SRC` 源（旧源对端已死换新
/// 收旧；在席 wmd 自持旧 srv 端互钉死端接受域——后续 wmd 重启经新源现
/// dup 即收敛推送面）。重启路败面（cpio 缺/spawn 败）= loud 不 trap。
fn inputd_supervise(console: Handle) {
    let hp = match unsafe { &*core::ptr::addr_of!(INPUTD_CHILD) } {
        Some(c) => c.hp,
        None => return, // 无 inputd（rootfs/裸/EFI 形/已收口/重启未成）——no-op 零开销
    };
    let mut obs = 0u64;
    let s = berry_object_wait_one(hp, SIGNAL_TERMINATED, 0, &mut obs);
    if s == BERRY_ERR_AGAIN {
        return; // 存活常态（poll 未命中）
    }
    if s != 0 {
        trap(); // poll 野柄 = 表异常（wmd_supervise 同口径）
    }
    let code = match unsafe { (&*core::ptr::addr_of!(INPUTD_CHILD)).as_ref() } {
        Some(c) => match c.reap() {
            Ok(c) => c,
            Err(()) => 1, // 读码失败防御面——非零标记（eco 行已响）
        },
        None => return, // 理论不可达（hp 借用自 Some 支）——防御直退
    };
    // SAFETY: INPUTD_CHILD 单线程独占（稳态 loop 内，装配/serve 不交叠）。
    unsafe { INPUTD_CHILD = None; }
    ps_exit(b"inputd", code);
    eco_line(console, b"inputd died");
    // INPUT_A 清场：旧端对端（in_b）随死销毁，本表端成互钉死端——swap-
    // close 收口（bsh/launcher 自持 dup 不受影响，成 stranded 接受域——
    // 头注；重生路下方 Ok 面换新）。
    let old_in = INPUT_A.swap(0, Ordering::Relaxed);
    if old_in != 0 && berry_handle_close(old_in) != 0 {
        trap();
    }
    if INPUTD_RESTARTED.swap(1, Ordering::Relaxed) != 0 {
        return; // 一次重启帽已用——终报不再试
    }
    inputd_respawn(console);
}

fn inputd_respawn(console: Handle) {
    let (data_off, data_len) = match cpio_find(H_ROOTFS, b"bin/gui-inputd") {
        Some(g) => g,
        None => {
            eco_line(console, b"inputd noimg");
            return;
        }
    };
    let (in_a, in_b) = channel_pair();
    // push 面条件装配（头注）：wmd 未起过（WMD_PUSH_SRV_SRC==0）= 单枚
    // extras 现行为逐字节保留（boot arm igifts 条件切片同款形）。
    let push_srv_src = WMD_PUSH_SRV_SRC.load(Ordering::Relaxed);
    let (push_cli, push_srv) = if push_srv_src != 0 {
        channel_pair()
    } else {
        (0, 0)
    };
    let mut igifts = [in_b, 0 as Handle];
    let igifts: &[Handle] = if push_cli != 0 {
        igifts[1] = push_cli;
        &igifts
    } else {
        &igifts[..1]
    };
    match spawn_rootfs_elf(
        H_ROOTFS,
        &SpawnSpec {
            name: b"bin/gui-inputd",
            data_off,
            data_len,
            stdout: console,
            stack_pages: 8,
            stdin_feed: Some(&[]), // 占位 dummy（空 feeder 立即 EOF；extras 在位断言面——boot 同款）
            stdin_handle: None,
            args: &[],
            extra_gifts: igifts,
            mmio_vmo: Some(H_MMIO),
            mmio_va: VIRTIO_MMIO_VA,
            intent: 0,
            force_eager: true,
            env: &[],
            boot_role: true,
        },
    ) {
        Ok(child) => {
            ps_reg(b"inputd", psp::STATE_ALIVE, 0);
            // SAFETY: 同上单线程独占。
            unsafe { INPUTD_CHILD = Some(child); }
            // 死亡面已清零——swap-close 收旧 = 防御带（guifbd 源定局同款）。
            let old = INPUT_A.swap(in_a, Ordering::Relaxed);
            if old != 0 && berry_handle_close(old) != 0 {
                trap();
            }
            if push_srv != 0 {
                let old = WMD_PUSH_SRV_SRC.swap(push_srv, Ordering::Relaxed);
                if old != 0 && berry_handle_close(old) != 0 {
                    trap();
                }
            }
            eco_line(console, b"inputd respawn");
        }
        Err(()) => {
            // Err 全在 env send 前——fresh 端无一被 take，显式回收防表槽
            // 泄漏（boot Err 路同款枚举）。账本保持上方 EXITED 真值。
            for h in [in_b, in_a, push_cli, push_srv] {
                if h != 0 && berry_handle_close(h) != 0 {
                    trap();
                }
            }
            eco_line(console, b"inputd resp fail");
        }
    }
}

/// SPAWN 活子探活（M-C γ-分·稳态侧）：逐槽两件事——① 机会性非阻塞
/// drain `out_s`（chatty-app 管堵防线：通道队列满则子写阻塞、永不达退出
/// = 槽位僵尸；EOF 帧（0 长）吞到即止并记 `eof_seen`——reap 侧
/// `collect_eof` 免死等已被本面消费的 EOF）；② poll `wait_one(hp,
/// TERMINATED, 0)` 命中 = 尾出表兑现 `app_reap_tail`（EOF/TERMINATED 先
/// 后序由退出路径保证——EOF 排队先于进程终结可观测，命中面 collect 帽内
/// 瞬收）+ 槽位回 None。poll 形选形同 `launcher_supervise`（稳态 loop
/// 每轮调用，阻塞形卡死 echo 紧环）；表扫 O(APP_SPAWN_LIVE_MAX)。
///
/// 数据帧除了进尾环，还过一遍稳态诊断行组装器
/// （[`apptail::SteadyDiag`]）：带标记的行当场非阻塞转给串口（`console`），
/// 不等通道——满了进待发位，每轮探活开头补发一次（应用启动时打一行「字库
/// 装上了」之后可能再也不写，不能等它的下一段输出来触发）。
fn app_supervise_drain(console: Handle, t: &mut AppSpawnTail) {
    t.diag.flush(&t.id[..t.id_len], &mut ConsolePort(console));
    if t.out_s == 0 || t.eof_seen {
        return;
    }
    // drain（collect_eof 骨架的非阻塞形：随行 handle 全量 close 丢弃——P6
    // A-4 同款；非 -EAGAIN 错码 = 链断 trap）。数据帧不丢：进尾部环形缓冲
    // （GUI 根修契约 C7——失败时把最后几行打上串口）。
    let mut msg = [0u8; 256];
    let mut hh = [0 as Handle; 6];
    loop {
        let mut nb = msg.len();
        let mut nh = hh.len();
        let s = berry_channel_recv(
            t.out_s,
            msg.as_mut_ptr(),
            &mut nb,
            hh.as_mut_ptr(),
            &mut nh,
        );
        if s == BERRY_ERR_AGAIN {
            break;
        }
        if s != 0 {
            trap();
        }
        for k in 0..nh {
            let _ = berry_handle_close(hh[k]); // 多带 handle：丢弃勿 trap
        }
        if nb == 0 {
            t.eof_seen = true; // EOF 已消费——reap 面免再等
            break;
        }
        apptail::app_tail_push(&mut t.tail, &mut t.tail_len, &msg[..nb]);
        t.diag.push_with_storage(&t.id[..t.id_len], &msg[..nb], &mut ConsolePort(console), !prod_form());
    }
}

fn app_supervise(console: Handle) {
    // SAFETY: APP_CHILDREN 单线程独占（serve 插入/本探活/稳态并等皆顺序
    // 不交叠——PS_TAB 同纪律）。
    let children: &mut [Option<AppSpawnTail>] = unsafe {
        core::slice::from_raw_parts_mut(
            core::ptr::addr_of_mut!(APP_CHILDREN) as *mut Option<AppSpawnTail>,
            APP_SPAWN_LIVE_MAX,
        )
    };
    for i in 0..APP_SPAWN_LIVE_MAX {
        // take→回表形：drain 要 &mut t（eof_seen 记账），借用不撑过循环尾。
        let mut t = match children[i].take() {
            Some(t) => t,
            None => continue,
        };
        app_supervise_drain(console, &mut t);
        let mut obs = 0u64;
        let s = berry_object_wait_one(t.child.hp, SIGNAL_TERMINATED, 0, &mut obs);
        if s == BERRY_ERR_AGAIN {
            // GUI 根修契约 C7：拉起后 APP_NOWIN_CAP_NS 内窗表里还没有该会话
            // 的窗 → 一次性诊断行 + 输出尾部（每实例至多一次；见到窗即封
            // 门）。只对活着的（探活未命中）、有 wm 面的实例（wm_sid≠0）做——
            // 先探活再查表，刚死的实例不发查询也不误报。只有查询成功且窗数
            // 为 0 才是「没建窗」；查询失败（dup 败、发送败、帽到、ST_NOENT、
            // 畸形）不是没建窗的证据——不报、下轮再查，连败到帽另打一行
            // `wm query`（第二轮契约审查 P3：wmd 一抖就出假诊断）。
            //
            // 「见过窗」要早看（GUI 根修第二轮后半 SV-1，简报 S6）：10 秒拍点之前
            // 每一圈监督都对还没见过窗的实例查一次会话，窗一进表就置 win_seen
            // ——之后窗被用户关掉也不再报「没建窗」。旧形只在拍点上查一次：拉起
            // 后 10 秒内被用户关掉的应用，拍点上窗刚没了，这一行照打，尾部里明明
            // 是「window wid=… first frame … back, closing」。早看失败不报、不
            // 封门，但记一次连败计数（nowin_tries 置 1）并从此不再早看——拍点
            // 那一路只剩两次重试就打 `wm query`（GUI 根修第二轮后半修复轮：注
            // 释原先写「不计数」与代码不符，以代码为准）；服务环的等待帽在早看
            // 期间夹到 APP_WIN_POLL_NS（见稳态环）。
            if !t.win_seen && !t.nowin_reported && t.wm_sid != 0 {
                let age = now().saturating_sub(t.spawn_ns);
                if age < APP_NOWIN_CAP_NS {
                    if t.nowin_tries == 0 {
                        if let Ok((n_wins, _)) = app_session_rpc(t.wm_sid, gp::WM_SESSION_QUERY) {
                            if n_wins > 0 {
                                t.win_seen = true;
                            }
                        } else {
                            t.nowin_tries = 1;
                        }
                    }
                    children[i] = Some(t); // 存活常态——回表续监督
                    continue;
                }
                match app_session_rpc(t.wm_sid, gp::WM_SESSION_QUERY) {
                    Ok((0, _)) => {
                        t.nowin_reported = true;
                        app_nowin_detail(
                            console,
                            &t.id[..t.id_len],
                            APP_NOWIN_CAP_NS / 1_000_000_000,
                            &t.tail,
                            t.tail_len,
                        );
                    }
                    Ok(_) => t.win_seen = true,
                    Err(()) => {
                        t.nowin_tries = t.nowin_tries.saturating_add(1);
                        if t.nowin_tries >= APP_NOWIN_TRIES_MAX {
                            t.nowin_reported = true;
                            eco_app(console, &t.id[..t.id_len], b"wm query"); // 8B ≤ 24B
                        }
                    }
                }
            }
            children[i] = Some(t); // 存活常态——回表续监督
            continue;
        }
        if s != 0 {
            trap(); // poll 野柄 = 表异常（launcher_supervise 同口径）
        }
        // 退出面：尾已在手（槽位 take 后即空）——收口兑现（killed=false：
        // 自然死亡面，EOF 排队先于 TERMINATED 由退出路径保证，collect 帽内
        // 瞬收——60s 帽仅断链/卡死兜底）。
        //
        // GUI 根修契约 C4（退场可见）：再收一遍（EOF 可能恰在本轮顶 drain
        // 之后入队）之后 EOF 仍未到 = 内核击杀形（用户态异常 / G1.5——不发通
        // 道 EOF、但落 TERMINATED 并跑退出钩子，v1 通道又无对端关闭通知）——
        // EOF 结构性永不会来。旧路在这里死等 60s 帽才 reap，整段时间 svcmgr
        // 单线程停摆（应用崩了之
        // 后桌面点不动一分钟，窗口也晚一分钟才销）。按已见 EOF 处理直接收
        // 口：reap → 退出码行 + 尾部 → DETACH → 窗表销窗。
        app_supervise_drain(console, &mut t);
        if !t.eof_seen {
            t.eof_seen = true;
        }
        app_reap_tail(console, t, false, true);
        // cbox 刀 2：死亡面排液——`sole` = 死者是最后一个活 app（此刻表全
        // 空：本槽 take 后回表前窗口），无并发 fs client（见 cbox 模块头
        // 安全论证）。
        let sole = children.iter().all(|c| c.is_none());
        cbox_death_flush(console, sole);
    }
}

/// P6 A-8c：vnet 服务消费自验——`DNS_QUERY("localhost")` 严格串行 RPC 往返
/// → st==ST_OK 且 addr==[127,0,0,1] 才打标记（blk_selftest 的 RPC 版样
/// 板：无 VMO 数据面，名字/地址全 inline）。NET_A==0（预拉失败/裸拓扑）
/// 静默跳过——降级行已由预拉段打过（`eco: net spawn`），勿重复。
fn dns_selftest(console: Handle) {
    let net = NET_A.load(Ordering::Relaxed);
    if net == 0 {
        return;
    }
    match dns_rpc(net, b"localhost") {
        Ok(rep) if rep.st == ndp::ST_OK && rep.addr == [127, 0, 0, 1] => {
            let _ = send_retry(console, DNS_OK.as_ptr(), DNS_OK.len());
        }
        // 应答到了但不是 127.0.0.1/非 OK——链路活着答案错，与链路断分诊。
        Ok(_) => eco_line(console, b"dns reply"),
        Err(()) => eco_line(console, b"dns rpc"),
    }
}

/// DNS 查询 RPC（严格串行，`berry-netdproto` 约定；blk_rpc 同款纪律）：
/// encode → send（EBUSY → wait WRITABLE 重试——**无随行 handle**，重发零
/// take 副作用）→ [`DNS_REPLY_CAP`] 应答帽 wait READABLE → recv 收窗取
/// [`ndp::CHAN_MSG_MAX`] 满窗（内核容量门 `nbytes <= cap` 不足即 -EINVAL 且
/// 消息原样压回队首——旧 16B 窗被一条长帧卡死后每次 recv 必 Err；满窗恒过
/// 门，0b-5）→ `parse_reply` 恰 5B 判形（长帧/短帧/坏 st 一律 Err）。应答帽
/// 超时/错码 → Err（请求可能仍在途不重发；协议恰长由 parse_reply 把关——
/// blk_rpc 8/1 同款）。
fn dns_rpc(h: Handle, name: &[u8]) -> Result<ndp::Reply, ()> {
    let mut req = [0u8; ndp::REQ_LEN_MAX];
    let n = match ndp::encode_request(&mut req, ndp::OP_DNS_QUERY, name) {
        Some(n) => n,
        None => return Err(()),
    };
    // 对端 DEAD（vnet 已死）：请求未入队——Err 降级（blk_rpc 的非 EBUSY
    // 口径），不自陷、不空等应答帽。
    if !send_retry(h, req.as_ptr(), n) {
        return Err(());
    }
    let mut obs = 0u64;
    if berry_object_wait_one(h, SIGNAL_READABLE, now() + DNS_REPLY_CAP, &mut obs) != 0 {
        return Err(());
    }
    let mut rep = [0u8; ndp::CHAN_MSG_MAX];
    let mut nb = rep.len();
    let mut nh = 0usize;
    if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh) != 0 {
        return Err(());
    }
    ndp::parse_reply(&rep[..nb]).ok_or(())
}

/// GUI-4 段②（rootfs 相第 46 标记）：input 域 boot 自验标记——预拉
/// gui-inputd 后 SUBSCRIBE(DELIVERY_BATCHED) RPC 往返 ST_OK 才打（状态
/// 谓词，无竞速面——A32）。与现役标记两两互非子串：`INT ok` 位 2 'P'≠'T'；
/// RX 注入相专用行 `INPUTP ok n=3` 位 5 ' '≠'P'（§3.7-④ 推演同源）。
const INPUT_OK: &[u8; 9] = b"INPUT ok\n";

/// SUBSCRIBE 应答帽：60s（GUI-4 段② §4.4 成本模型）：tablet 在席实测
/// ≈ 1-2 轮转（≤2s）→ 30x 余量；B4（tablet 缺席）= gui-inputd park 后
/// 应答永不到，帽到点即放弃（帽即烧时——B4 kill 全由 bsh 侧标记触发，
/// 墙钟零影响）。超帽 = 降级行 + 标记缺失（不重发——请求可能仍在途，
/// v1 无请求序号，dns_rpc 同款纪律）。
const INPUT_SUB_CAP_NS: u64 = 60 * 1_000_000_000;

/// GUI-4 段②：boot 期 input 域自验——SUBSCRIBE(DELIVERY_BATCHED) 严格
/// 串行 RPC，ST_OK 才打 INPUT ok（dns_selftest 样板：INPUT_A==0 静默
/// 跳过零扰动）。tablet 缺席（B4）= gui-inputd 已 spawn 但 find_input_device
/// None → park（段① :139-141），应答永不到 → 60s 帽到点 eco_line 诊断后
/// 放弃，**非致命**——B4「vnet 无 net 槽 trap 干净自死、标记自然缺席不设
/// 门」先例同款；墙钟零影响（B4 kill 全由 bsh 侧标记触发）。
fn input_selftest(console: Handle) {
    // GUI 形（wmd 在位）跳过 boot 自验：launcher 与 svcmgr 共享 INPUT_A
    // 客户端端；自验若与 launcher 的 INPUT_POLL 并发，会抢走事件应答，
    // 真实输入永久失效。桌面态把端点让给 launcher，INPUT ok 只在非 GUI 形打。
    if WMD_CLI_DUP.load(Ordering::Relaxed) != 0 {
        return;
    }
    let h = INPUT_A.load(Ordering::Relaxed);
    if h == 0 {
        return;
    }
    let mut buf = [0u8; 16];
    let n = gp::encode_input_sub_req(&mut buf, gp::DELIVERY_BATCHED);
    match input_rpc(h, &buf[..n]) {
        Some(st) if st == gp::ST_OK => {
            let _ = send_retry(console, INPUT_OK.as_ptr(), INPUT_OK.len());
        }
        // 应答到了但非 OK——链路活着答案错，与链路断分诊（dns 同款）。
        Some(_) => eco_line(console, b"input sub st"), // 诊断非致命
        None => eco_line(console, b"input rpc"), // 超时/链断——B4 形态，非致命
    }
}

/// input 域 RPC（GUI-4 段②，dns_rpc 同款纪律）：send（EBUSY → wait
/// WRITABLE 重试——无随行 handle，重发零 take 副作用）→ [`INPUT_SUB_CAP_NS`]
/// 应答帽 wait READABLE → recv 恰 1B 状态收口（`parse_status_rep`——
/// SUBSCRIBE 应答 = encode_status_rep 1B，段①烘焙线定形）。应答帽超时/
/// 错码 → None。no_std 无 alloc：应答不拷 Vec，rpc 层直收口状态字节。
fn input_rpc(h: Handle, req: &[u8]) -> Option<u8> {
    // 对端 DEAD（gui-inputd 已死）：请求未入队——None 降级（dns_rpc 同口径）。
    if !send_retry(h, req.as_ptr(), req.len()) {
        return None;
    }
    let mut obs = 0u64;
    if berry_object_wait_one(h, SIGNAL_READABLE, now() + INPUT_SUB_CAP_NS, &mut obs) != 0 {
        return None;
    }
    let mut rep = [0u8; 16];
    let mut nb = rep.len();
    let mut nh = 0usize;
    if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh) != 0 {
        return None;
    }
    gp::parse_status_rep(&rep[..nb])
}

/// TCP 面 RPC（T-d，dns_rpc 同款纪律）：encode → send（无随行 handle）→ 按
/// 请求变体取应答帽（[`TCPS_OPEN_CAP`] / [`TCPS_RT_CAP`] / [`TCPS_CLOSE_CAP`]）
/// → 同一个 deadline 内 wait READABLE → recv（收窗 [`ndp::CHAN_MSG_MAX`] 满
/// 窗——内核容量门恒过，253~256B 的 seq 形与命名会话应答不再卡死队首；旧
/// 252B 窗装不下）→ **按请求变体判应答形**：OPEN 与 CLOSE 恰 1B `[st]`；
/// ROUNDTRIP 的 OK 形恰 `2 + dlen` 且 `seq.is_none()`（dlen 取自本请求——
/// 回显等长），非 OK 形恒 1B `[st]`（vnet 对 legacy RT 的一切非 OK 应答
/// 不携 data——帽到答 TIMEOUT、入环被拒或会话死答 BAD）。不过检的帧弃置
/// 续收，至多 [`TCPS_RPC_FRAME_MAX`] 帧、共用一个 deadline；收满仍无过检
/// 帧或帽到 → Err。判形只判长度与 seq 位、不判 st 值：非 OK 的 1B `[st]`
/// （OPEN 档的 TIMEOUT/BUSY/NODEV/BAD、RT 档的 TIMEOUT/BAD）是合法的负面
/// 结果，三档同收，原样 `Ok((st, ..))` 交调用方分诊，不当垃圾——RT 档
/// 收到负面应答即在 vnet 的服务帽内返回（1B `[ST_OK]` 不是 RT 的
/// 应答形，仍弃置续收）。**回显 data 拷出 owned 返回**（recv 缓冲出函数
/// 即复用；调用方拿 `(st, data, len)` 三件套）。Err 不重发（串行 RPC
/// 队列里可能滞留迟到应答，v1 无请求序号，blk_rpc 同款；滞留的迟到应答
/// 留在共享应答队列里——竞速面见 [`tcp_selftest`] 的补发 CLOSE 说明）。
fn tcp_rpc(h: Handle, req: ndp::TcpReq<'_>) -> Result<(u8, [u8; ndp::TCP_DATA_MAX], usize), ()> {
    // 判形只看长度与 seq 位：OPEN/CLOSE 应答恒 1B；ROUNDTRIP 的 OK 形恒
    // 2+dlen（请求自带的回显长度）、非 OK 形恒 1B [st]。want != 1 即 RT 档，
    // 另收恰 1B 的帧，但只收非 OK 的（RT 成功必携 data，1B [ST_OK] 不是 RT
    // 的应答形）。帽按变体三档。先取后编码——TcpReq 按值入 encode。
    let (want, cap) = match &req {
        ndp::TcpReq::Open { .. } => (1, TCPS_OPEN_CAP),
        ndp::TcpReq::Roundtrip { data } => (2 + data.len(), TCPS_RT_CAP),
        ndp::TcpReq::Close => (1, TCPS_CLOSE_CAP),
    };
    let mut reqb = [0u8; ndp::REQ_LEN_MAX];
    let n = match ndp::encode_tcp_request(&mut reqb, req) {
        Some(n) => n,
        None => return Err(()),
    };
    // 对端 DEAD（vnet 已死）：请求未入队——Err 降级（dns_rpc 同口径）。
    if !send_retry(h, reqb.as_ptr(), n) {
        return Err(());
    }
    // deadline 只取一次：弃置续收的每一帧共用同一个帽，不因续收而延长。
    let deadline = now() + cap;
    let mut rep = [0u8; ndp::CHAN_MSG_MAX];
    let mut got = 0usize;
    loop {
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_READABLE, deadline, &mut obs) != 0 {
            return Err(());
        }
        let mut nb = rep.len();
        let mut nh = 0usize;
        if berry_channel_recv(h, rep.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh) != 0 {
            return Err(());
        }
        got += 1;
        if nb == want || (want != 1 && nb == 1) {
            if let Some(pr) = ndp::parse_tcp_reply(&rep[..nb]) {
                if pr.seq.is_none() && (nb == want || pr.st != ndp::ST_OK) {
                    let mut out = [0u8; ndp::TCP_DATA_MAX];
                    out[..pr.data.len()].copy_from_slice(pr.data);
                    return Ok((pr.st, out, pr.data.len()));
                }
            }
        }
        if got >= TCPS_RPC_FRAME_MAX {
            return Err(());
        }
    }
}

/// T-d：vnet TCP 三 op 服务消费自验（`TCPS ok echo=64`，rootfs 相第 20
/// 标记）——OPEN(18080) → ROUNDTRIP(PATTERN) 逐字节对拍 → CLOSE 三步全
/// ST_OK 才打（dns_selftest 样板：NET_A==0 静默跳过裸跑零扰动；失败分诊
/// `tcps rpc` 链路断 / `tcps reply` 链路活答案错）。ROUNDTRIP 失败照走
/// CLOSE——vnet 侧 Timeout 不销毁会话，收口撤会话不留言体。**OPEN 得 Err
/// （帽到/错码/判形不过）也补发一次 CLOSE 再返回**（0b-6）：OPEN 应答可能
/// 只是迟到而 vnet 侧会话已建，不补则 session-0 留位、bsh 首个 connect 恒
/// 撞 ST_BUSY。
fn tcp_selftest(console: Handle) {
    let net = NET_A.load(Ordering::Relaxed);
    if net == 0 {
        return;
    }
    // ① OPEN：建会话（非 OK = 宿主 echod 缺席/在席/无网卡，vnet 侧会话未建，
    // 后续 op 无意义）。
    match tcp_rpc(net, ndp::TcpReq::Open { port: TCPS_ECHO_PORT }) {
        Ok((st, _, _)) if st == ndp::ST_OK => {}
        Ok(_) => {
            eco_line(console, b"tcps reply");
            return;
        }
        // Err：OPEN 应答可能只是迟到而 vnet 侧会话已建——补发一次 CLOSE 撤
        // 它，结果不看。补发 CLOSE 只保证腾出 session-0（vnet 活着则收口撤
        // 会话），不保证队列干净：vnet 分派 OPEN 迟于 client 帽、其后活着
        // 处理 OPEN 与补发 CLOSE 时，迟到的 OPEN 应答与 CLOSE 应答同是 1B
        // `[st]`，本次 tcp_rpc 先被前者满足而返回，CLOSE 自己的应答要等
        // vnet 收口挥手完才入队——迟到的应答留在共享应答队列里。这属于启动
        // 期 svcmgr 自验与 bsh 自验链并发读同一队列的竞速面：由私有应答
        // 通道（登记端点）闭合，svcmgr 自己留在共享端。vnet 整个挂死则补发
        // 也无应答，留位待 vnet 侧后续刀解（本刀只保证「活着的服务不被
        // svcmgr 占位」）。
        Err(()) => {
            eco_line(console, b"tcps rpc");
            let _ = tcp_rpc(net, ndp::TcpReq::Close);
            return;
        }
    }
    // ② ROUNDTRIP 对拍（回显字节只能来自宿主 echod 真回程——状态谓词）。
    let rt_ok = match tcp_rpc(net, ndp::TcpReq::Roundtrip { data: &TCPS_PATTERN[..] }) {
        Ok((st, data, n)) if st == ndp::ST_OK && n == TCPS_PATTERN.len() && data[..n] == TCPS_PATTERN[..] => true,
        Ok(_) => {
            eco_line(console, b"tcps reply");
            false
        }
        Err(()) => {
            eco_line(console, b"tcps rpc");
            false
        }
    };
    // ③ CLOSE 无论 ② 成败都收口；三步全绿才打标记。
    match tcp_rpc(net, ndp::TcpReq::Close) {
        Ok((st, _, _)) if st == ndp::ST_OK => {
            if rt_ok {
                let _ = send_retry(console, TCPS_OK.as_ptr(), TCPS_OK.len());
            }
        }
        Ok(_) => eco_line(console, b"tcps reply"),
        Err(()) => eco_line(console, b"tcps rpc"),
    }
}

#[inline(never)]
fn throttle() {
    let mut i: u64 = 0;
    while i < THROTTLE {
        core::hint::black_box(&mut i);
        i += 1;
    }
}

/// 自陷：读未映射地址 → D-abort(lower) → `user_fault_exit` 只死自己。
#[cold]
fn trap() -> ! {
    unsafe { core::ptr::read_volatile(0x4000_0000usize as *const u64) };
    loop {
        core::hint::spin_loop();
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    trap()
}


/// 批3 二分工程解：already 判定抽离点——app_serve_spawn 体内直放
/// app_alive_win_present() 调用会因函数增长触发确定性 dpg 子崩
/// （位置敏感非语义；机制疑 ELF 装载边界，深查立内核刀）。经此
/// 单点转发后 spawn 主体体积回基线，probe 逻辑体落在文件尾安全区。
/// GUI 根修换轨：入参改会话号（`sid`=0 = 无 wm 面的 app），判据体
/// = [`app_session_shown`]（该会话自己的窗可见/被露出）。
#[inline(never)]
fn app_spawn_alive_gate(sid: u16) -> bool {
    sid != 0 && app_session_shown(sid)
}

/// 拉起后的宽限窗判定（GUI 根修第二轮后半 SV-2——同款位置约束：判定体放
/// 文件尾，`app_serve_spawn` 体内只留一行转发）：`t` = 同 id 的活实例。宽限
/// 成立 = 本实例还没见过窗（窗从没进过表——`win_seen` 由监督的早看与 10 秒
/// 拍点置位）且拉起后不到 [`APP_NOWIN_CAP_NS`]。宽限到「窗进表」（此后同 id
/// 再点走已活或回收的常轨：窗可见 = 已活，窗没了 = 回收重拉）或「拉起后
/// 10 秒」二者先到者为止；10 秒还没有窗才回到回收路。
#[inline(never)]
fn app_spawn_in_grace(t: &AppSpawnTail) -> bool {
    !t.win_seen && now().saturating_sub(t.spawn_ns) < APP_NOWIN_CAP_NS
}

/// 驱逐选老（四槽满、点的是新 id——2026-11-21 真机场 4 槽满案的让路面）：
/// 在 last_touch_ns 最小者里选，但**前台应用不得被踢**（GUI 根修契约 C3：
/// 前台真值 = 窗表里有它的可见窗——经 [`app_session_visible`] 逐槽问 wmd）；
/// 全在前台（v1 单可见下不可达）或查询全败时退回纯 LRU。
fn app_pick_evict(children: &[Option<AppSpawnTail>]) -> usize {
    let mut old = usize::MAX;
    let mut old_any = 0usize;
    for i in 0..APP_SPAWN_LIVE_MAX {
        if i != 0 && children[i].as_ref().map_or(u64::MAX, |t| t.last_touch_ns)
            < children[old_any].as_ref().map_or(u64::MAX, |t| t.last_touch_ns)
        {
            old_any = i;
        }
        let fg = children[i].as_ref().map_or(false, |t| app_session_visible(t.wm_sid));
        if !fg
            && (old == usize::MAX
                || children[i].as_ref().map_or(u64::MAX, |t| t.last_touch_ns)
                    < children[old].as_ref().map_or(u64::MAX, |t| t.last_touch_ns))
        {
            old = i;
        }
    }
    if old == usize::MAX {
        old_any
    } else {
        old
    }
}

// ---- 输入通道对（GUI 根修简报 S5）——三件都放文件尾且 inline(never)：app_launch 与
// ---- app_serve_spawn 体内不长第二套逻辑（位置敏感的 dpg 子崩判例见 app_spawn_alive_gate 注）----

/// 给经 APP_SPAWN 拉起的 [ui] 应用建一对专属输入通道，返回 `(服务端, 客户端)`；两端都是
/// `channel_create` 的新鲜端（自带 SEND|RECV|DUPLICATE|TRANSFER——随礼物迁移时内核逐柄验位）。
/// 任何非零返回码（-ENOMEM 的配额帽与端点分配败、表满等）一律返 `(0, 0)` 并打一行
/// `eco: app <id> input pair`——调用方不装输入位、照常拉起（应用是静态页），绝不 trap：通道资源
/// 枯竭不升格成 init 自陷。
#[inline(never)]
fn app_input_pair(console: Handle, id: &[u8]) -> (Handle, Handle) {
    let mut s: Handle = 0;
    let mut c: Handle = 0;
    if berry_sys::berry_channel_create(0, &mut s, &mut c) != 0 || s == 0 || c == 0 {
        eco_app(console, id, b"input pair"); // 10B ≤ 24B eco 帽
        return (0, 0);
    }
    (s, c)
}

/// APP_SPAWN 回执随行用的输入服务端 dup：源为 0 或 dup 失败返 0（回执不带随行句柄，应用照常当
/// 静态页）并打一行 `eco: app <id> input dup`。启动器那一端要收应用发来的 INPUT_POLL、要发
/// 应答，所以要 SEND|RECV；应答不随行句柄，TRANSFER 位只为与通道端 dup 的通行掩码一致。
#[inline(never)]
fn app_ack_input_dup(console: Handle, id: &[u8], srv: Handle) -> Handle {
    if srv == 0 {
        return 0;
    }
    let mut d: Handle = 0;
    if berry_handle_duplicate(srv, RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER, &mut d) != 0 || d == 0 {
        eco_app(console, id, b"input dup"); // 9B ≤ 24B eco 帽
        return 0;
    }
    d
}

/// APP_SPAWN 回执发出帽：启动器的 app 通道队列满时等它腾位的上限。
const APP_ACK_WAIT_CAP_NS: u64 = 2 * 1_000_000_000;

/// 发 APP_SPAWN 回执：`h != 0` 时随行恰一枚句柄（发送成功即被 take 迁走）；满（-EBUSY）等
/// WRITABLE 一帽后重发一次。发不出去不 trap——随行 dup 未被 take 就在这里关掉，打一行
/// `eco: app <id> ack send`，再补发一枚不带句柄的失败回执（ok=0、err=1，等价于「拉起败」）：
/// 启动器那头这一下点击立刻以可见失败收场（诊断行 `spawn <id> 拒 st=1`），而不是在 RPC 里等到
/// 300 秒帽；补发也发不出去就只剩启动器的 RPC 帽。init 与其余服务照常。字节面
///（`[0x13][ok][err le32]`）与不带句柄的回执相同。
#[inline(never)]
fn app_spawn_ack_send(console: Handle, svc: Handle, id: &[u8], frame: &[u8], h: Handle) {
    let hs = [h];
    let (hp, nh) = if h != 0 { (hs.as_ptr(), 1usize) } else { (core::ptr::null(), 0usize) };
    let mut s = berry_channel_send(svc, frame.as_ptr(), frame.len(), hp, nh);
    if s == BERRY_ERR_BUSY {
        let mut obs = 0u64;
        if berry_object_wait_one(svc, SIGNAL_WRITABLE, now() + APP_ACK_WAIT_CAP_NS, &mut obs) == 0 {
            s = berry_channel_send(svc, frame.as_ptr(), frame.len(), hp, nh);
        }
    }
    if s != 0 {
        if h != 0 {
            let _ = berry_handle_close(h); // 未被 take——回收
        }
        eco_app(console, id, b"ack send"); // 8B ≤ 24B eco 帽
        let mut fb = [0u8; 8];
        if let Some(n) = appp::encode_spawn_ack(&mut fb, false, 1) {
            let _ = berry_channel_send(svc, fb.as_ptr(), n, core::ptr::null(), 0);
        }
    }
}

/// APP_LIVE_REQ 处理（2026-12-03 卡片多任务）：扫 APP_CHILDREN，按 `last_touch_ns` 降序
/// （最近使用在前）答出此刻在 wmd 仍有窗的活应用（id、wm_sid、是否可见）。放在文件尾且
/// `#[inline(never)]`，不碰 `app_serve_spawn` 体内排布。
#[inline(never)]
fn app_serve_live(svc: Handle) {
    // SAFETY: 稳态 serve 期单线程独占 APP_CHILDREN。
    let children: &[Option<AppSpawnTail>] = unsafe {
        core::slice::from_raw_parts(
            core::ptr::addr_of!(APP_CHILDREN) as *const Option<AppSpawnTail>,
            APP_SPAWN_LIVE_MAX,
        )
    };
    let mut order = [0usize; appp::LIVE_MAX];
    let mut vis = [false; appp::LIVE_MAX];
    let mut n = 0usize;
    for (i, slot) in children.iter().enumerate() {
        let Some(t) = slot.as_ref() else { continue };
        if t.wm_sid == 0 || t.id_len == 0 || n >= appp::LIVE_MAX {
            continue;
        }
        let Ok((n_wins, n_vis)) = app_session_rpc(t.wm_sid, gp::WM_SESSION_QUERY) else {
            continue;
        };
        if n_wins == 0 {
            continue;
        }
        order[n] = i;
        vis[n] = n_vis > 0;
        n += 1;
    }
    for i in 1..n {
        let mut j = i;
        while j > 0 {
            let a = children[order[j - 1]].as_ref().map_or(0, |t| t.last_touch_ns);
            let b = children[order[j]].as_ref().map_or(0, |t| t.last_touch_ns);
            if b > a {
                order.swap(j - 1, j);
                vis.swap(j - 1, j);
                j -= 1;
            } else {
                break;
            }
        }
    }
    let mut entries = [appp::LiveEntry { id: b"", sid: 0, visible: false }; appp::LIVE_MAX];
    for k in 0..n {
        if let Some(t) = children[order[k]].as_ref() {
            entries[k] = appp::LiveEntry {
                id: &t.id[..t.id_len],
                sid: t.wm_sid,
                visible: vis[k],
            };
        }
    }
    let mut buf = [0u8; appp::FRAME_MAX];
    let len = match appp::encode_live_reply(&mut buf, &entries[..n]) {
        Some(len) => len,
        None => appp::encode_err_reply(&mut buf),
    };
    let _ = send_retry(svc, buf.as_ptr(), len);
}
