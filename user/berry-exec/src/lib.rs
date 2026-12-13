//! berry-exec —— rootfs 程序拉起链（A-2 自 svcmgr 抽取，svcmgr/bsh 共享）。
//!
//! 「不长第二套」：`spawn_rootfs_elf`/`channel_pair` 自 svcmgr 迁入（G-eco-c/d
//! 原语，行为逐字等价），签名 [`SpawnSpec`] 化 + **h_rootfs 参数化**——bsh 持
//! env 块 gift[2] 的 rootfs VMO READ dup（libc `rootfs_h()`），svcmgr 用表内
//! 定值 0x0001_0002，同一 VMO 两个取用途径。[`cpio_find`] 供 bsh 的
//! `run <name>` 单点查询（svcmgr 的一次遍历多分派留在其 main——遍历骨架
//! 同源 `berry_loader::cpio_step`，窗各自私有）。
//!
//! 语义纪律（迁自 svcmgr，勿漂移）：
//! - 解析/首窗读失败返 `Err`（调用方可见降级续走）；**syscall 面失败自陷**
//!   （真 syscall 失败 = 系统级异常，标记缺失 loud 兜底）——例外：资源耗尽
//!   = ABI 合法运行时条件，Err 降级不杀调用方（P5 v0.5：`process_create`
//!   -ENOMEM，PROCESS_MAX 出帽；2026-11-22 SETTINGS 尸检约束②扩面：spawn
//!   链 create 族 -12——env/stdin 两 `channel_pair` 站 + `process_start`
//!   try_prepare_user 败 + eager 栈三站（vmo_create/commit/vmar_map，崩 B
//!   刀扩面二：帧泄漏耗干帧池后深链必达）——经 [`channel_pair_try`]/
//!   [`spawn_nomem_exit`] 全量回收后 Err，内核枯竭不再升格调用方全服务
//!   连灭；分诊旗 [`spawn_nomem_take`]）；
//! - 段幅前置 `ELF_MAP_MAX`（复盘雷 8）：巨段在几何层即降级；
//! - 栈与映像之间隔**保护页**（`stack_va = base + len + PAGE_SIZE`）——栈用
//!   穿 = 干净 D-abort（hexyl 栈溢出实踩，d-3c）；
//! - env 块 gift 位语义（libc `berry_libc_boot` 镜像，前缀紧致律）：[0] =
//!   stdout 端 RIGHT_SEND dup、[1] = stdin 读端、[2]/[3] = T-1 自描述对
//!   （self_proc/self_vmar）、[4..] = extra_gifts（≤4：rootfs VMO READ dup/
//!   fsmgr 服务端端/fs 客户端端/netd 服务端端/input 端）。**随行 handle 被
//!   send take**——调用方需保留原值者先 duplicate；processargs v1.1 起 env
//!   不占 gift 槽，走 bootstrap 通道第二条消息（见 [`spawn_rootfs_elf`]
//!   协议头注）；
//! - **回收（Plan B v0.5）**：成功返 [`ChildHandles`]，调用方收完输出后
//!   `reap()`（wait TERMINATED →（X-3c：demand 槽注销先于 close）→ unmap×3
//!   〔+零尾域〕 → close×5〔+zvmo〕——P6 A-2 起含 MMIO 窗口 → 协作让出
//!   一拍——已退进程句柄表排水的绕行，适用面与撤销判据见
//!   [`ChildHandles::reap_with_timeout`] 尾注）——完整回收映像/栈帧与对象
//!   Box；不 reap = 有界泄漏（root Vmar L1/PT 帧与 ASID v1 恒泄漏，见
//!   [`ChildHandles::reap`] 注释）；
//! - **对端终局态**（通道令牌永生刀 391ba2c6 起的错误面，2026-11-24 清偿）：
//!   stdin feeder 遇对端 DEAD（send 得 -EBADSTATE = 子先退）即停投喂、EOF
//!   不发——不是链断，**不得自陷**（旧行为下这一步静默成功；照旧自陷 =
//!   子进程早夭反杀 spawner）。决策核 [`feed_step`]/[`feed_all`] 与 I/O 缝
//!   [`FeedIo`] 分离，syscall 面本体 `cfg(not(test))` 门控（host 可测）。

#![no_std]

// 纯面不门控：类型别名与四态判别单源（`classify_send`）——feeder 决策核
// 与其 host 测试都要用；无 syscall 面，宿主可编译。
use berry_sys::{classify_send, Handle, SendOutcome, Status};
// syscall 面本体 `cfg(not(test))` 门控（berry-appshell `rpc.rs` 与 gui-wmd
// `relay.rs` 的 `RelayIo` 先例：host 测试只编纯决策核，不链接 `svc #0` 面）
// ——凡引用下列符号的条目同门控（漏一处即 host 测试构建 E0425/E0433）。
#[cfg(not(test))]
use berry_sys::{
    berry_boot_event, berry_channel_create, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_handle_duplicate, berry_object_wait_one, berry_process_create,
    berry_process_get_exit_code, berry_process_start, berry_sched_setattr, berry_thread_create,
    berry_vmar_map, berry_vmar_unmap, berry_vmo_commit, berry_vmo_create, berry_vmo_get_size,
    berry_vmo_read, berry_vmo_write, SchedAttr, BERRY_ERR_BAD_HANDLE, BERRY_ERR_NO_MEMORY,
    CLOCK_MONOTONIC, RIGHT_DUPLICATE, RIGHT_EXECUTE, RIGHT_MANAGE, RIGHT_MAP, RIGHT_READ,
    RIGHT_SEND, RIGHT_TRANSFER, RIGHT_WRITE, SIGNAL_TERMINATED, SIGNAL_WRITABLE, SCHED_FLAG_INTENT,
    VMO_OPT_DEMAND,
};
// X-5 窗规划纯面（`plan_wins`/`WinPlan`/`WinKind`）自本 crate 外迁
// berry-winplan（host 可测——原处内嵌 FFI 是不可测根因），此处单源引回。
// WinPlan/WinKind 维持原私有可见性（原 crate 内即私有）；WIN_MAX 原为
// pub const，经 re-export 保住下游可见性零漂移。两类型只被 syscall 面
// 引用（见上方门控注）。
#[cfg(not(test))]
use berry_winplan::{WinKind, WinPlan};
pub use berry_winplan::WIN_MAX;

/// ELF 首窗：ehdr + 全部 phdr（真实 lld 产物 phnum ≤ 10 量级，4KiB 绰绰）。
static mut ELF_WIN: [u8; 4096] = [0; 4096];
/// 段字节泵窗：rootfs VMO → 子 VMO 的 4KiB 中转（std 镜像 ~283KB ≈ 70 泵）。
static mut PUMP_WIN: [u8; 4096] = [0; 4096];
/// cpio 步进窗（cpio_find 用）：头 110B + 名（mkcpio 名 ≤ 56B 绰绰）。
static mut STEP_WIN: [u8; 512] = [0; 512];

/// 内核往用户缓冲拷进数据之前，先把缓冲跨的每一页触一遍。内核的
/// `copy_to_user`/`copy_from_user` 以 `access_ok` 走查页表、**缺叶即拒**
/// （-EFAULT，不替用户态缺页）：demand 装载的进程里从没被碰过的静态窗，
/// 第一次用就是被内核写，必拒。读一次再挥发写回（读故障映射页、写故障落
/// 可写叶——之后内核拷贝查得到可写叶）；页已映射时只是一次存储。
/// 页集按窗的实际地址范围算（[`berry_spawngeo::prefault_each_page`]——首
/// 字节所在页到末字节所在页）：三扇静态窗都不对齐，4096 窗跨两页，只触
/// 首字节所在页时第二页仍缺叶（第二轮驳斥者的插窗突变体实证——此前能过
/// 全靠三扇窗在 .bss 里首尾相接的布局巧合）。
fn prefault_pages(buf: &mut [u8]) {
    berry_spawngeo::prefault_each_page(buf.as_ptr() as usize, buf.len(), |pa| {
        // SAFETY: 本窗归调用方独占（各窗 SAFETY 头注同款纪律）；pa 落在本窗
        // 的地址范围内；写回的是刚读到的值。
        unsafe {
            core::ptr::write_volatile(pa as *mut u8, core::ptr::read_volatile(pa as *const u8));
        }
    });
}

// —— X-3c/X-5 demand 装载钩子面 ——
//
// 注入式可选路径：svcmgr boot 期（`set_demand_hooks`）把 pager 寄存表
// 钩子注入本 crate；bsh **从不注入** → 其链接副本恒 None → 永远 eager
// = exec 面零漂移隔离 by construction（X-3 spec：bsh 面保持 eager）。
/// 注册钩子（X-5 起逐窗）：一窗 = (dv, sv, delta) 三元组——file 窗
/// sv=rootfs 恒等供给、零窗 sv=0（内核 0x23 零页臂，delta 恒 0）；返
/// false = 槽满 → 调用方回滚已注窗走 eager。
pub type DemandRegFn = fn(dv: Handle, sv: Handle, delta: i64) -> bool;
/// 注销钩子（逐窗）：reap 在 close demand VMO **前**调（防句柄值复用后
/// pager 误供新主——槽表按 dv 值扫描回收）。
pub type DemandUnregFn = fn(dv: Handle);

static mut DEMAND_REG: Option<DemandRegFn> = None;
static mut DEMAND_UNREG: Option<DemandUnregFn> = None;

/// boot 期一次性注入（svcmgr `_start` 首段；单调用方契约，无并发写面）。
pub fn set_demand_hooks(reg: DemandRegFn, unreg: DemandUnregFn) {
    // SAFETY: boot 单线程期写、此后只读（ELF_WIN/PUMP_WIN 同款纪律）。
    unsafe {
        core::ptr::addr_of_mut!(DEMAND_REG).write(Some(reg));
        core::ptr::addr_of_mut!(DEMAND_UNREG).write(Some(unreg));
    }
}

/// 读注册钩子（spawn 路径每调用读一次；None = 未注入 → eager）。
fn demand_reg_hook() -> Option<DemandRegFn> {
    // SAFETY: 只读（boot 后无写者——单调用方契约）。
    unsafe { core::ptr::addr_of!(DEMAND_REG).read() }
}

/// 读注销钩子（spawn 半途回滚 + reap 摘槽两用；None = 未注入 → 跳过）。
fn demand_unreg_hook() -> Option<DemandUnregFn> {
    // SAFETY: 只读（同上）。
    unsafe { core::ptr::addr_of!(DEMAND_UNREG).read() }
}

/// X-4b eager 双生护栏：临时摘 demand 钩子（两 static None 化，Drop 原值
/// 恢复）——**同 bin 二次拉起走 eager 原路径的唯一变量对照**（dpgx_foot
/// eager 胎：congruent ELF 在钩子缺席下恒走 eager 全幅 commit，对照面 =
/// 装载分支本身，非 ELF 形状）。
///
/// SAFETY 契约：boot 期后写 static 仅此一处——**持有窗内不得并发拉起任何
/// 进程**（svcmgr 主循环串行 spawn 契约面；dpgx_foot 帧内无并发 spawn，
/// 满足）。
pub struct EagerGuard {
    reg: Option<DemandRegFn>,
    unreg: Option<DemandUnregFn>,
}

impl EagerGuard {
    pub fn new() -> Self {
        // SAFETY: 单线程 spawn 窗写（见类型注）；Drop 恢复原值。
        unsafe {
            let reg = core::mem::replace(&mut *core::ptr::addr_of_mut!(DEMAND_REG), None);
            let unreg = core::mem::replace(&mut *core::ptr::addr_of_mut!(DEMAND_UNREG), None);
            Self { reg, unreg }
        }
    }
}

impl Drop for EagerGuard {
    fn drop(&mut self) {
        // SAFETY: 同 new 的写窗（guard 存活期 = 临界区，drop 即出界）。
        unsafe {
            core::ptr::addr_of_mut!(DEMAND_REG).write(self.reg.take());
            core::ptr::addr_of_mut!(DEMAND_UNREG).write(self.unreg.take());
        }
    }
}

/// X-5 映像窗数帽 = `berry_winplan::WIN_MAX`（顶部单源引回；回收表容量
/// 注释在彼处）。

/// X-5 demand 窗规划（berry-winplan::plan_wins 的 FFI 桥）：根幅经
/// `berry_vmo_get_size` 现查——查不到（无 rootfs 面）= None，eager 由
/// 调用方 pump 报。纯几何与 congruent 门 (a')-(e') 全在 berry-winplan
/// （host 测试盖，tests/plan.rs）。
#[cfg(not(test))]
fn demand_plan_wins(
    h: &berry_loader::ElfHead,
    base: u64,
    len: u64,
    data_off: u64,
    h_rootfs: Handle,
    out: &mut [WinPlan],
) -> Option<usize> {
    let mut cap = 0u64;
    if berry_vmo_get_size(h_rootfs, &mut cap) != 0 {
        return None;
    }
    berry_winplan::plan_wins(h, base, len, data_off, cap, out)
}

/// `ChildHandles::reap` 的等待帽（绝对）：EOF 先行约定下子进程退出在
/// EOF 后微秒量级，30s 帽只兜挂死面（未退出 = Err 交调用方定死法）。
#[cfg(not(test))]
const REAP_TIMEOUT_NS: u64 = 30 * 1_000_000_000;

/// MMIO 窗口映射 VA（P6 A-2）：[`SpawnSpec::mmio_vmo`] 的落位——远离映像
/// /栈区（0x1000 起的低带）的高带定值，驱动探测/编程面读它。与内核
/// `USER_VA_TOP = 1<<39` 界内相安（vmar_map 的 OutOfBounds 兜底）。
pub const VIRTIO_MMIO_VA: u64 = 0x7000_0000;

/// GUI-1：framebuffer MMIO 窗映射 VA（[`SpawnSpec::mmio_vmo`] 传 fb VMO
/// 时的 [`SpawnSpec::mmio_va`] 落位）——与 virtio 窗相邻的高带定值
/// （0x7000_0000 起 +32KiB 窗），guifbd 引同常量消费（单一事实源）。
pub const FB_VA: u64 = 0x7100_0000;

/// virtio-mmio 窗口扫描几何（QEMU `virt` 板，与内核 HAL
/// `VIRTIO_MMIO0_PA/LEN` 对读维护——两工作区不共享 crate，靠注释互指）：
/// 32 槽 × 槽距 0x200。板子按槽 31→0 倒序建总线、首个 `-device` 落最高槽
/// （QEMU monitor 实证）——**设备落位随 `-device` 顺序漂移，消费端扫窗
/// 定位、不可绑死槽号**（P6 A-2 首版绑 transport[0] 实踩：读到空槽
/// ver=1/did=0，`VIRTIO ok` 缺失）。
pub const VIRTIO_MMIO_SLOTS: usize = 32;
/// 单槽寄存器组幅（virtio 1.x 规范）。
pub const VIRTIO_MMIO_STRIDE: usize = 0x200;

/// 单窗回收记录（X-5）：`ChildHandles::wins` 表的一项——三色窗统一
/// 回收面（demand 窗注销 → 逐窗 unmap → 逐窗 close）。
#[derive(Clone, Copy)]
pub struct ChildWin {
    /// 窗 VMO 句柄（0 = 空槽；demand 窗 = `VMO_OPT_DEMAND`、hybrid 窗 =
    /// 常规预填页、eager 路 = 全幅单窗）。
    pub vmo: Handle,
    /// 窗基（绝对 VA，页对齐）+ 幅（页倍数）。
    pub start: u64,
    pub len: u64,
    /// demand 窗标记（true = reap 先经注销钩子摘 pager 槽再回收；
    /// hybrid/eager 窗 false——无 pager 面）。
    pub demand: bool,
}

/// [`spawn_rootfs_elf`] 的产物（Plan B v0.5）：回收面所需的全部子进程
/// 句柄 + 几何。**所有权归调用方**——不回收 = 有界泄漏（v1 前 `run` 一次
/// 漏一个子进程的旧常态）；`reap()` = 完整回收链。
pub struct ChildHandles {
    /// process handle（wait TERMINATED 用；最后关）。
    pub hp: Handle,
    /// root Vmar handle（unmap 用）。
    pub hv: Handle,
    /// thread handle。
    pub ht: Handle,
    /// 栈 VMO（unmap 后 close = destroy → Drop 还帧）。
    pub svmo: Handle,
    /// 映像窗表（X-5：升序铺满映像幅 [base, base+len)——demand 路 =
    /// 规划窗序、eager 路 = 全幅单窗；`wins[..nwin]` 为有效前缀）。
    pub wins: [ChildWin; WIN_MAX],
    pub nwin: usize,
    /// 栈映射基址/幅。
    pub stack_va: u64,
    pub stack_len: u64,
    /// MMIO 窗口映射基址/幅（P6 A-2；幅 0 = 无窗口——`SpawnSpec::mmio_vmo`
    /// 为 None 时）。reap 末刀 unmap 用（mapcnt 归零，设备窗口不受影响——
    /// 只清叶失效 TLB）。
    pub mmio_base: u64,
    pub mmio_len: u64,
    /// feeder 终局：`Fed` = 数据与 EOF 全部入队（未配 stdin 的调用无投喂，
    /// 也是它）；`PeerGone` = 对端 DEAD，投喂中止、EOF 未发。要区分「喂完」
    /// 与「对端先走」的调用方读它（svcmgr `FEEDDEAD` 自验臂的判别面）。
    pub feed: FeedStep,
    /// 开机角色授予的回执（开机双模式契约 §6.2；决策核 [`grant_boot_role`]）：
    /// `None` = [`SpawnSpec::boot_role`] 未请求——零新系统调用，现行为零漂；
    /// `Some(0)` = `boot_event(hproc, 0, 0)` 返 0，子进程持 `boot_role`，可在
    /// 自己的就绪点往开机事件环投阶段；`Some(非零)` = 授予被拒或系统调用缺席
    /// （-EACCES 无 SET_POLICY、老内核无 0x43 号），**不致命**——子进程照常拉起，
    /// 其投递届时按契约被投递点忽略。记进返回值、不打串口（契约 §0 零新增串口行）。
    pub boot_role: Option<Status>,
}

impl ChildHandles {
    /// 回收已退出的子进程（Plan B v0.5；P5 起**返退出码**——`&&`/`$?` 的
    /// 真值源）：wait `SIGNAL_TERMINATED`（30s 绝对帽——EOF 先行约定下常态
    /// 瞬回）→ **read exit code（0x3A，wait 后 close 前读——close hp 即销毁
    /// Process 对象，读完码才许放）** → unmap 映像/栈/MMIO 窗口（mapcnt 归零；
    /// 窗口幅 0 = 无第三刀）→ close
    /// 栈/映像 VMO（destroy-close 不再拒，Drop 还帧）→ close thread/vmar/
    /// process（对象 Box 释放；root Vmar 的 L1/PT 帧与 ASID v1 仍泄漏——
    /// `process.rs` PROCESS_MAX 注释同口径）。收尾链后协作 yield 一拍（函数尾注——已退进程的
    /// 异步排水靠这一拍做完，否则 Process 对象滞留）。任一步失败返 `Err`（句柄留存
    /// = 有界泄漏，死法交调用方：标记缺失 / 续走警告）。wait 已过但读码失败
    /// （0x3A 异常面）= `Err`：子已死句柄照收（后续 close 仍执行）…… 简化
    /// 起见读码失败即整链 Err 返（句柄留存有界，不二段收）。
    #[cfg(not(test))]
    pub fn reap(&self) -> Result<i32, ()> {
        self.reap_with_timeout(REAP_TIMEOUT_NS)
    }

    /// 定帽回收（gfxdemo k4 统计段先例：TCG+宿主争用下演示件墙钟可数倍
    /// 于 30s 常规帽——per-arm 抬帽面，其余 arm 零扰动）。
    #[cfg(not(test))]
    pub fn reap_with_timeout(&self, timeout_ns: u64) -> Result<i32, ()> {
        let mut now = 0u64;
        if berry_clock_read(CLOCK_MONOTONIC, &mut now) != 0 {
            return Err(());
        }
        let mut obs = 0u64;
        if berry_object_wait_one(self.hp, SIGNAL_TERMINATED, now + timeout_ns, &mut obs) != 0 {
            return Err(()); // 未按期退出（挂死/帽尽）：不冒险回收
        }
        // wait 命中 = Exited 已落账（mark_exited 先于 wake TERMINATED——退出
        // 钩子语义序），0x3A 必成功；防御面返 Err（未读码不放对象）。
        let mut code: i32 = 0;
        if berry_process_get_exit_code(self.hp, &mut code) != 0 {
            return Err(());
        }
        // X-5：demand 槽注销——**先于 close dv**（防句柄值复用后 pager 误供
        // 新主）。按值扫描在活句柄域内唯一 ⇒ hybrid/eager 窗（非 demand
        // VMO）无假命中；钩子缺席（bsh 副本）= 恒跳过，零漂移。
        // SAFETY: 只读（boot 后无写者）。
        if let Some(unreg) = unsafe { core::ptr::addr_of!(DEMAND_UNREG).read() } {
            for w in &self.wins[..self.nwin] {
                if w.demand {
                    unreg(w.vmo);
                }
            }
        }
        // 逐窗 unmap（X-5：窗表升序铺满映像幅——逐刀即全幅）+ 栈/MMIO。
        // 任一失败记账不早退（后续 close 照走——比早退泄漏面更紧；失败
        // 路径只影响死账可观测面，绿色路径零差）。
        let mut ok = true;
        for w in &self.wins[..self.nwin] {
            if w.vmo != 0 && berry_vmar_unmap(self.hv, w.start as usize, w.len as usize) != 0 {
                ok = false;
            }
        }
        if berry_vmar_unmap(self.hv, self.stack_va as usize, self.stack_len as usize) != 0 {
            ok = false;
        }
        if self.mmio_len != 0
            && berry_vmar_unmap(self.hv, self.mmio_base as usize, self.mmio_len as usize) != 0
        {
            ok = false; // 设备窗口 unmap 失败 = 叶残留（AS 将销毁，只脏死表）
        }
        // close 链：栈 VMO → 各窗 VMO → thread/vmar/process（destroy-close
        // 不再拒，Drop 还帧）。
        if berry_handle_close(self.svmo) != 0 {
            ok = false;
        }
        for w in &self.wins[..self.nwin] {
            if w.vmo != 0 && berry_handle_close(w.vmo) != 0 {
                ok = false;
            }
        }
        if berry_handle_close(self.ht) != 0
            || berry_handle_close(self.hv) != 0
            || berry_handle_close(self.hp) != 0
        {
            ok = false;
        }
        // 回收后协作让出一拍——绕行，不是根治：内核把已退进程的句柄表排水
        // （HT_DRAINQ）放在 CPU0 的 idle 环与 yield 尾；场内有常驻就绪任务时
        // idle 永不来、也没人主动 yield，排水饿死——已回收的子进程 Process
        // 对象滞留，累积到撞 PROCESS_MAX 后一切 spawn 恒返 -ENOMEM（串口冒烟
        // 拓扑的 bsh boot 自验链实抓）。回收者让出一次，`yield_now_impl` 尾的
        // reap_drain 即把排水做完（内核零触碰；内核侧根治——如
        // process_create 全局帽拒面排空后重试、或抢占路径也排水——不属本
        // 刀）。两条内核不变量撑着「一拍做完」：reap_drain 的后处理钩子
        // （REAP_POST_HOOK）在 REAPQ 为空时也调用——回收者让出时 REAPQ 多半
        // 已空，没有这一条排不到 HT_DRAINQ；每次回收恰入队一条、每拍至多排
        // HT_DRAINQ_CHUNK（32）条。适用面：单核与 CPU0 恒达；SMP 参与态下
        // 回收者是 process 根（process_start 拉起的任务 spread=false、放 CPU0
        // 且不可偷）；唤醒迁核的资格门不让它离 CPU0，让出后的排水照做。资格门
        // 之前 eas_wake_pick 不读 spread，双门一过即把回收者迁到副核并改写
        // home_cpu（此后每次唤醒都从副核出发），副核上让出后 yield_now_impl 尾
        // 的排水被 cpu_id()==0 门挡住、那一拍不排水——与不加时同形。内核侧的
        // 根治另在：系统调用派发尾的回收驱动点（`process::exit_reclaim_svc_tail`，
        // 仅 CPU0，两条延迟队列各带上限）接住「忙核上没人让出」的形态；这一拍
        // 是其外的冗余，留到撤销判据在合并后的线上核过再收。撤销判据：撤掉
        // 下一行之后 klog 的
        // `proc: create refused global` 仍为零且其 `exited=` 稳态近零。
        let _ = berry_sys::berry_thread_yield();
        if !ok {
            return Err(());
        }
        Ok(code)
    }
}

/// 建通道对（两端均授 SEND|RECV|DUPLICATE；返回 (本端, 交接端)）。syscall
/// 失败自陷（通道是启动关键原语——失败 = 系统级异常）。
#[cfg(not(test))]
pub fn channel_pair() -> (Handle, Handle) {
    let mut a = 0 as Handle;
    let mut b = 0 as Handle;
    if berry_channel_create(0, &mut a, &mut b) != 0 {
        trap();
    }
    (a, b)
}

/// [`channel_pair`] 的可降级形（2026-11-22 SETTINGS 尸检约束②止血面）：
/// `channel_create` 返 **-ENOMEM**（per-Process channel 配额帽 / 两端
/// CHAN_DEPTH×Message ≈2.7KB 队列预储的内核堆分配败——帧池枯竭的第一
/// 个可见死法）→ 返 `None`（调用方拒起新 app，**不 trap**——内核资源
/// 枯竭不再升格 svcmgr 全服务连灭）；其余非 0 仍自陷（options=0 无
/// EINVAL 面，表满/gen 尽属系统级异常，链断 loud 纪律不变）。
#[cfg(not(test))]
pub fn channel_pair_try() -> Option<(Handle, Handle)> {
    let mut a = 0 as Handle;
    let mut b = 0 as Handle;
    let s = berry_channel_create(0, &mut a, &mut b);
    if s == BERRY_ERR_NO_MEMORY {
        return None;
    }
    if s != 0 {
        trap();
    }
    Some((a, b))
}

// —— spawn 链 NO_MEMORY 分诊旗（约束②配套；`Result<_, ()>` 不改签名——
// ~30 调用面零扰动，分诊经 read-and-clear 侧口取出）——
//
// 两形分治（净增表判据——gifts 的收口义务随 env send 一分为二）：
// - Fresh：env send **前**早退（process_create 帽/env 对/stdin 对三站）
//   ——extra_gifts 原值都在调用方表，**照旧全量显式关**；
// - Migrated：env send **后**退场（process_start 装配败）——gifts 已随
//   channel_send 迁移进通道消息，调用方旧值失效（close = -EBADF），
//   **零收口**。
//
/// spawn 末次 `Err` 的 NO_MEMORY 分诊编码（static 载体）：0 = 非 nomem、
/// 1 = Fresh、2 = Migrated。spawn 入口恒清 0（陈值只可能来自本进程内
/// 未被读走的旧次 set——svcmgr 其余 ~28 个 spawn 调用面不读，入口清即
/// 作废）。单线程契约同 `spawn_rootfs_elf` SAFETY 头注（boot 后
/// svcmgr/bsh 主循环顺序调用，Relaxed 足够——svcmgr A-8b 同判）。
static SPAWN_NOMEM: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

/// [`spawn_nomem_take`] 的分诊值：gifts 收口义务两形（见上块）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpawnNomem {
    /// env send 前早退——调用方 gifts 原值都在表，全量显式关。
    Fresh,
    /// env send 后退场——gifts 已随消息迁移，调用方零收口。
    Migrated,
}

/// 读走 spawn 末次 `Err` 的 NO_MEMORY 分诊（take 语义：读后即清；None =
/// 非 nomem 形 Err）。唯一消费面 = svcmgr `app_launch` 的 spawn `Err` 臂
///（eco 分诊行 nomem/elf bad + gifts 收口义务判别）；bsh/berry-term 不
/// 读零义务。
pub fn spawn_nomem_take() -> Option<SpawnNomem> {
    match SPAWN_NOMEM.swap(0, core::sync::atomic::Ordering::Relaxed) {
        1 => Some(SpawnNomem::Fresh),
        2 => Some(SpawnNomem::Migrated),
        _ => None,
    }
}

// —— feeder 决策核（纯面，host 可测）——
//
// 抽自 spawn 尾部 feeder（2026-11-24 通道 DEAD 错误面清偿配套）：决策表与
// I/O 缝分离——[`feed_step`]/[`feed_all`] 只依赖 [`FeedIo`] 三个原语，
// guest 侧 [`SysFeedIo`] 接真 syscall，host 测试用脚本化 mock 逐拍断言
// 决策序（此前 feeder 修复零测试：ktest F7/F7b 只盖内核语义，跑不到这里）。

/// feeder 分片（消息 inline 帽 256 内；libc `console_write` 同粒度——
/// >256B 输入单发 -EINVAL、多发必中途满队）。
pub const FEED_CHUNK: usize = 192;

/// feeder 单次等待的轮询步长（ns，约 250 毫秒）。
///
/// 对端 DEAD **不唤醒任何等待者**（wait 面无 PEER_CLOSED 派生位——内核
/// `channel.rs` 模块头自认缺口）：若照旧一臂等满 10s，子进程在等待中
/// 死掉就要干等满一个 deadline 才由重发的 -EBADSTATE 自赎。改短轮询：
/// 每拍到点回头重发一次即探活，DEAD 的发现延迟上界 = 一个步长。
/// **总时长不设帽**——慢读者（子进程逐片处理输入）不该被超时：BUSY 是
/// 合法背压不是故障，步长只决定「多久回头重验一次」。常态下 `recv` 腾位
/// 经 `wake_matching(对端, WRITABLE)` 即时唤醒（匹配键 = ObjRef 地址，跨
/// handle 别名互通），并不靠到点。
pub const FEED_POLL_NS: u64 = 250_000_000;

/// feeder I/O 缝（guest [`SysFeedIo`] 与 host 测试 mock 双实现）。
pub trait FeedIo {
    /// 非阻塞单发（随行恒空）：返内核 Status 原值——分类归 `classify_send`
    /// 单源，本缝不做判读。
    fn send(&mut self, h: Handle, chunk: &[u8]) -> Status;
    /// 等 WRITABLE 至 `deadline`（MONOTONIC 绝对时刻）：true = 命中信号，
    /// false = 到点或错码——**返回值不作判据**，重发重验才是（等待面不看
    /// DEAD，命中与否都须回头 send 一次）。
    fn wait_writable(&mut self, h: Handle, deadline: u64) -> bool;
    /// 单调钟现值（ns）。
    fn now(&mut self) -> u64;
}

/// 一片投喂步进（[`feed_step`]）的决策结果。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeedStep {
    /// 本片已入队。
    Fed,
    /// 对端 DEAD（send 得 -EBADSTATE）：子进程先退、其句柄表 drain 关掉
    /// 子端——「对端已走、停止投喂」，**不是链断**，调用方即停并照常关
    /// 本端。旧政策下这一步「成功」（消息滞留死队列，正是通道刀根除的
    /// 令牌永生面）；若照旧自陷 = 子进程早夭反杀 spawner（svcmgr/bsh）。
    PeerGone,
    /// 非 BUSY 非 DEAD 的错码：feeder 链断 = 系统级异常——真实现自陷
    /// （标记缺失 loud 兜底），测试面只记录原码。
    Trap(Status),
}

/// 单片步进（纯决策核）：发一次 → 四态分类；BUSY 则短轮询一步
/// （[`FEED_POLL_NS`]）后重发，直到入队或判出终局。零长片 = EOF 标记，
/// 同路（满队时 EOF 也要排队）。
pub fn feed_step<R: FeedIo>(io: &mut R, h: Handle, chunk: &[u8]) -> FeedStep {
    loop {
        match classify_send(io.send(h, chunk)) {
            SendOutcome::Queued => return FeedStep::Fed,
            SendOutcome::PeerGone => return FeedStep::PeerGone,
            SendOutcome::Fatal(s) => return FeedStep::Trap(s),
            SendOutcome::Busy => {}
        }
        // 饱和加：时钟野值不该让等待面变成算术溢出（no_std 下 panic = 静默击杀）。
        let deadline = io.now().saturating_add(FEED_POLL_NS);
        io.wait_writable(h, deadline);
    }
}

/// 全量投喂 + EOF：数据按 [`FEED_CHUNK`] 分片依次 [`feed_step`]，全部入队
/// 后**恰发一次**零长 EOF（libc read 的 EOF 约定，d-3b）。任一片得
/// PeerGone/Trap 即返——其后的片与 EOF 都不再发（EOF 无处可投；失败片
/// 之后推进偏移是死存储，故本函数不设偏移量）。
pub fn feed_all<R: FeedIo>(io: &mut R, h: Handle, data: &[u8]) -> FeedStep {
    let mut rest = data;
    while !rest.is_empty() {
        let (chunk, tail) = rest.split_at(FEED_CHUNK.min(rest.len()));
        match feed_step(io, h, chunk) {
            FeedStep::Fed => rest = tail,
            stop => return stop,
        }
    }
    feed_step(io, h, &[])
}

/// [`FeedIo`] 的 guest 实现：真 syscall 面（host 测试构建不编译）。
#[cfg(not(test))]
struct SysFeedIo;

#[cfg(not(test))]
impl FeedIo for SysFeedIo {
    fn send(&mut self, h: Handle, chunk: &[u8]) -> Status {
        // 零长片传 null：与旧 `send_retry(in_s, null, 0)` 逐字节同形
        // （hello null+0 现役先例；空片 `as_ptr()` 是悬垂非空值，不冒险）。
        let p = if chunk.is_empty() {
            core::ptr::null::<u8>()
        } else {
            chunk.as_ptr()
        };
        berry_channel_send(h, p, chunk.len(), core::ptr::null(), 0)
    }
    fn wait_writable(&mut self, h: Handle, deadline: u64) -> bool {
        let mut obs = 0u64;
        berry_object_wait_one(h, SIGNAL_WRITABLE, deadline, &mut obs) == 0
    }
    fn now(&mut self) -> u64 {
        let mut t = 0u64;
        if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
            trap(); // 时钟面 syscall 失败 = 链断（原 send_retry 同判）
        }
        t
    }
}

/// [`spawn_rootfs_elf`] 的参数面（A-2 SpawnSpec 化——9 参位置列表易错位，
/// G-eco-c 的 ABI 错位教训）。
pub struct SpawnSpec<'a> {
    /// cpio 名 = argv0（NUL 分隔 blob 首项；blob 192B，截 191B）。
    pub name: &'a [u8],
    /// rootfs VMO 内 ELF 偏移（cpio_find/遍历所得 data_off）。
    pub data_off: u64,
    /// ELF 长度（data_len）。
    pub data_len: u64,
    /// fd1/2 之源：console 发端（直打串口）或私有通道对端（调用方收齐终验）。
    /// 内部 dup 成 RIGHT_SEND 交付，原值留调用方。
    pub stdout: Handle,
    /// 栈页数（按程序面：平像 1 / std 小程序 8 / clap 级 32——musl 默认
    /// 128KiB 口径，d-3c 实踩）。
    pub stack_pages: u64,
    /// Some(data) → 建 stdin 对 + `process_start` 后本进程作 feeder 泵
    /// data + 零长 EOF（libc read 的 EOF 约定，d-3b）；None = 无 stdin
    /// （子 read 面恒 EOF，/dev/null 语义）。
    pub stdin_feed: Option<&'a [u8]>,
    /// gift[1] 直传既有 stdin 端（A-2：bsh = boot 手搭的 endB2——console 转发
    /// 键盘行，**非 feeder 模型**）。**被 send take**——调用方保留原值者先
    /// duplicate；与 `stdin_feed` 互斥（调试断言拦混用）。
    pub stdin_handle: Option<Handle>,
    /// argv[1..] 追加项列表（hexyl 的 `--color=never` 单参 / C-2a 起 uu 家族
    /// cp/mv 的双操作数走这条）。空片 = 无参。
    pub args: &'a [&'a [u8]],
    /// env 块 gift[4..4+len]（≤4 项——[2]/[3] 是 T-1 自描述对固定位，前缀
    /// 紧致律尾段，按位语义见装配段注释）：[4] = rootfs VMO READ dup（bsh
    /// 的 run 流式取 ELF）/ fsmgr 服务端端 fs_b（P6 A-1，同槽多产面）；
    /// [5] = fs 客户端端（bsh 的 `>`/`cat`/`ls`，P6 A-1）；[6] = netd 服务
    /// 端端（bsh 的 EVS 自验，A2-3）；[7] = input 端（GUI-4 段②，svcmgr
    /// 预拉分种）。**全被 send take**，调用方保留原值者先 duplicate。
    /// 空片 = 无 extras（nhandles ∈ {1} ∪ {4..=8} 单调门控）。
    pub extra_gifts: &'a [Handle],
    /// 专用窗口 VMO（P6 A-2，boot 授能面——virtio-mmio 窗口；GUI-1 起帧缓冲窗
    /// 与系统的字库窗同字段面）：Some 时在栈页之后把它映到 [`Self::mmio_va`]
    /// ——子进程只拿映射、不拿句柄。映射权限两档（[`SpawnOpts::window_read_only`]）：
    /// 缺省可写（设备窗口的探测/编程面，`vmar_map` 的 `READ|WRITE`）；只读档给
    /// 全系统共享的只读资产（系统字库：一份物理页、谁也改不了）。调用方自留原值
    /// （map 不 take 句柄；回收 unmap 由 [`ChildHandles::reap`] 按 `mmio_len` 执行）。
    pub mmio_vmo: Option<Handle>,
    /// [`Self::mmio_vmo`] 的映射落位 VA（GUI-1 参数化：virtio 窗用
    /// [`VIRTIO_MMIO_VA`]、fb 窗用 [`FB_VA`]——同字段面第二消费者）。
    /// `mmio_vmo == None` 时无效（填 0 即可）。Some 且 0 = 配置错，trap。
    pub mmio_va: u64,
    /// berry_intent（ADR #42 两段式；GUI-8 §4 段① SDK 透传口②）：Intent
    /// M4 起激活——非 0 时在 thread_create 后、process_start 前经
    /// `berry_sched_setattr`（0x3C）落位 Thread 覆盖位（thread_create 出生
    /// 授 SET_POLICY），start 处 SchedAttr::merge 消费进 Task 的
    /// intent_declared/effective。**0 = 现行为零漂**（既有构造点全 0，零新
    /// syscall）。值域 = 六档冻结词表 0x00..=0x05（单源 `sched/src/
    /// intent.rs`；userland 镜像 `berry-manifest::Intent`——消费侧 svcmgr
    /// app_launch 以 `man.intent as u8` 填入）。berry-libc pthread 口①
    /// （thread_create options 位）仍 dormant——内核 options 面从未开放。
    pub intent: u8,
    /// X-5 常驻豁免：true = 跳过 demand 规划直走 eager。恢复 X-3c-3 让位
    /// 闸的隔离不变式「dpg 窗内无外来在册 demand 窗」——长命常驻子
    /// （vblk/guifbd/gui-wmd/fsmgr/vnet/gui-inputd/bsh）任意时刻武装缺页
    /// 会毒化 0x21 全局取货（rvmo≠dv 身份错配 EINVAL 单发 bail）+ hold
    /// 期供给暂停挂常驻子（首轮 X-5 smoke 实炸：`eco: dpg sup` 后死寂 /
    /// INPUT 步挂死）。短命测试族保持 demand（X-5 足迹收益主体）；dpg 自
    /// 测族子必须 false（0x21 测试本体）。启动器同属此列（2026-12-01 改急装：
    /// 开机只走一遍的冷页逐页绕供页线程，是桌面首帧迟到的主要来源）。
    pub force_eager: bool,
    /// 导出环境变量集（processargs v1.1 消息二）：每项 = 完整预拼 KEY=VALUE
    /// 字节串，续装律单源 `berry_argv::env_blob`（帽 256B = CHAN_MSG_MAX
    /// 恰满、整项或零项单调截断）；**非空才发送**——argv send 之后、
    /// process_start 之前以 0 句柄压进同一条 bootstrap 通道（子侧 berry-libc
    /// boot 非阻塞 recv 探测，-EAGAIN = 确定无）。空片 = 现行为零漂：消息流
    /// 逐字节恒等、无第二条 send（`args` 字段同款空片惯例）。
    pub env: &'a [&'a [u8]],
    /// 开机角色（开机双模式契约 §6.2、设计稿 §2.2「显式授予的任务角色」）：
    /// `true` = 在 `process_create` 成功之后、`process_start` 之前替调用方打一次
    /// `berry_boot_event(hproc, 0, 0)`（授予臂——要求本进程持目标 Process 的
    /// `RIGHT_SET_POLICY`，与 [`SpawnSpec::intent`] 经 `sched_setattr` 的先例同窗），
    /// 子进程自此可在自己的就绪点投开机阶段（20..=28）。**缺省假**：既有构造点
    /// 全填 `false`，零新系统调用、行为零漂。显式白名单、不靠继承——内核
    /// `Process::new` 恒 `boot_role=false`，只有本字段为真的那几次 spawn 拿到角色
    /// （svcmgr 只在 vblk/guifbd/gui-wmd/gui-inputd/fsmgr/vnet/berry-launcher
    /// 七个服务上置真；bsh、devmgr、应用批拉起的进程拿不到投递权）。
    /// 授予失败不致命：结果记进 [`ChildHandles::boot_role`]，不打串口。
    pub boot_role: bool,
}

/// [`spawn_rootfs_elf`] 的选项面——`SpawnSpec` 之外、多数调用方不必逐处填的开关；
/// 全缺省（`Default`）就是 [`spawn_rootfs_elf`]。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SpawnOpts {
    /// [`SpawnSpec::mmio_vmo`] 的窗口按**只读**映射（`vmar_map` 的 `READ` 档）：给全系统
    /// 共享的只读资产用（系统字库）——同一枚 VMO 映进每个子进程，物理页全系统一份，
    /// 子进程读得到、写不了。句柄归调用方终身持有：子进程只拿映射不拿句柄，本库
    /// 不关它。缺省 `false` = 可写映射（设备窗口：virtio、帧缓冲——要句柄带 WRITE）。
    pub window_read_only: bool,
    /// API 1 防绕过底座：启动子进程前下发的 `0x44 process_pledge` 4×64-bit
    /// 系统调用允许位图（`None` = 不收紧，保持兼容）。
    pub syscall_mask: Option<[u64; 4]>,
}

/// 生成普通第三方/沙箱应用的默认最小系统调用放行位图（4×64-bit = 0x00..=0xFF）。
///
/// 放行：基础对象句柄 (`0x01..=0x07`)、VMO/VMAR 用户态内存管理 (`0x11..=0x1A`, `0x1C`)、
/// 自身退出与线程/同步 (`0x33..=0x39`, `0x3D..=0x3F`)、遥测快照/黑匣子/pledge (`0x40..=0x42`, `0x44`)、
/// 通道/事件/futex (`0x51..=0x57`)、时钟定时器 (`0x61..=0x63`) 与只读遥测/证明/信号/随机数 (`0x84..=0x87`, `0x89`)。
/// 拦截：`vmo_get_phys(0x1B)`、`pager_*(0x21..=0x24)`、`process_create/start/terminate(0x31,0x32,0x3A..=0x3C)`、
/// `boot_event(0x43)`、`restricted_*(0x4A,0x4B)`、`irq/mmio(0x71..=0x73)`、`microvm(0x77..=0x79)`、
/// `namespace_*/policy_bind(0x81..=0x83)` 与 `power_off(0x88)`。
pub const fn standard_app_syscall_mask() -> [u64; 4] {
    const fn bit(nr: u8) -> u64 {
        1u64 << (nr & 63)
    }
    let w0 = bit(0x01)
        | bit(0x02)
        | bit(0x03)
        | bit(0x04)
        | bit(0x05)
        | bit(0x06)
        | bit(0x07)
        | bit(0x11)
        | bit(0x12)
        | bit(0x13)
        | bit(0x14)
        | bit(0x15)
        | bit(0x16)
        | bit(0x17)
        | bit(0x18)
        | bit(0x19)
        | bit(0x1A)
        | bit(0x1C)
        | bit(0x33)
        | bit(0x34)
        | bit(0x35)
        | bit(0x36)
        | bit(0x37)
        | bit(0x38)
        | bit(0x39)
        | bit(0x3D)
        | bit(0x3E)
        | bit(0x3F);
    let w1 = bit(0x40)
        | bit(0x41)
        | bit(0x42)
        | bit(0x44)
        | bit(0x51)
        | bit(0x52)
        | bit(0x53)
        | bit(0x54)
        | bit(0x55)
        | bit(0x56)
        | bit(0x57)
        | bit(0x61)
        | bit(0x62)
        | bit(0x63);
    let w2 = bit(0x84) | bit(0x85) | bit(0x86) | bit(0x87) | bit(0x89);
    [w0, w1, w2, 0]
}

/// 查询 `4×64-bit` 位图是否放行系统调用 `nr`。
#[inline]
pub const fn syscall_allowed(mask: &[u64; 4], nr: u8) -> bool {
    let word = (nr >> 6) as usize;
    let bit = (nr & 63) as u32;
    ((mask[word] >> bit) & 1) != 0
}

impl SpawnOpts {
    /// 返回已预装标准沙箱收紧位图的 `SpawnOpts`。
    pub const fn sandbox_app() -> Self {
        Self {
            window_read_only: false,
            syscall_mask: Some(standard_app_syscall_mask()),
        }
    }
}

/// Install all requested words before mapping the image or moving any gifts.
/// A partially restricted child must be discarded, never retried without a mask.
fn restrict_fresh_child(
    hp: Handle,
    hv: Handle,
    mask: Option<[u64; 4]>,
    mut pledge: impl FnMut(Handle, u32, u64, u64) -> Status,
    mut close: impl FnMut(Handle) -> Status,
) -> Result<(), ()> {
    if let Some(words) = mask {
        for (op, word) in words.into_iter().enumerate() {
            if pledge(hp, op as u32, word, 0) != 0 {
                // At this point only the new VMAR and Process belong to us.
                let _ = close(hv);
                let _ = close(hp);
                return Err(());
            }
        }
    }
    Ok(())
}

/// 开机角色授予的决策核（开机双模式契约 §6.2；宿主可测——系统调用面由调用方
/// 经闭包注入，本函数不碰 `svc`）：
/// - `requested` 为假 → 返 `None`，**不调** `grant`（现行为零漂——零新系统调用）；
/// - `requested` 为真 → 以 `(hp, 0, 0)` 调 `grant` **恰一次**（0x43 的授予臂形：
///   首参 = 目标 Process 句柄、`id == 0`），返回码原样包进 `Some`——任何非零
///   （-EACCES 无 `RIGHT_SET_POLICY`、老内核 -ENOSYS、`id != 0` 的 -EINVAL）都
///   不致命，由调用方读 [`ChildHandles::boot_role`] 自行分诊。
///
/// 调用位 = `process_create` 成功之后（`hp != 0` 已由上游 trap 保证）、
/// `process_start` 之前（契约「create 到 start 之间替调用方打一次」）。
pub fn grant_boot_role<F>(requested: bool, hp: Handle, grant: F) -> Option<Status>
where
    F: FnOnce(Handle, u32, u32) -> Status,
{
    if requested {
        Some(grant(hp, 0, 0))
    } else {
        None
    }
}

/// 按规格拉起 rootfs 里的一个 ELF——[`spawn_rootfs_elf_with`] 的全缺省选项形。
#[cfg(not(test))]
pub fn spawn_rootfs_elf(h_rootfs: Handle, spec: &SpawnSpec) -> Result<ChildHandles, ()> {
    spawn_rootfs_elf_with(h_rootfs, spec, SpawnOpts::default())
}

/// rootfs ELF 流式拉起（页铺平单 VMO，同 `tools/elf2flat.py` 语义）：
/// ELF 首窗 `elf_head` 解析（**跨度按 p_memsz**——std RW 段 memsz 含静态堆
/// + .bss；入口入映像检在装载端拦）→ 子 VMO `[floor页(min), +ceil页(span))`
/// 一次 commit/map → 各段文件字节按 4KiB 泵窗从 rootfs VMO 直送子 VMO 相对
/// 偏移（**ELF 本体永不整档驻留**）→ 栈页映其上（隔一页保护页）→
/// **bootstrap 通道交接**（d-3a，BerryOS processargs v1.1 两条消息制——
/// 通道级 add-only）：channel 建 env 对 → 消息一 `send(env_s, argv0\0…,
/// [stdout 端别名, (stdin 端), (self_proc/self_vmar 自描述对),
/// (extra_gifts…)])`（能力随消息迁移；env 有无两态下逐字节恒形）→
/// 消息二（[`SpawnSpec::env`] 非空才发：KEY=VALUE\0 续装串、0 句柄）→
/// `process_start(bootstrap=env_c)`——子进程入口 x0 = env 端，close 原值必
/// -EBADF（迁移自证）。
///
/// 解析/首窗读失败返 Err（调用方可见降级续走归档）；syscall 面失败自陷
/// ——链断 loud（标记缺失兜底）。成功返 [`ChildHandles`]（Plan B v0.5：
/// 调用方收完输出后 `reap()` 完整回收；不回收 = 有界泄漏）。选项面见 [`SpawnOpts`]。
#[cfg(not(test))]
pub fn spawn_rootfs_elf_with(
    h_rootfs: Handle,
    spec: &SpawnSpec,
    opts: SpawnOpts,
) -> Result<ChildHandles, ()> {
    let SpawnSpec {
        name,
        data_off,
        data_len,
        stdout,
        stack_pages,
        stdin_feed,
        stdin_handle,
        args,
        extra_gifts,
        mmio_vmo,
        mmio_va,
        intent,
        force_eager,
        env,
        boot_role,
    } = spec;
    // 约束②分诊旗入口恒清（见 SPAWN_NOMEM 头注）：本次调用的 Err 面零陈值。
    SPAWN_NOMEM.store(0, core::sync::atomic::Ordering::Relaxed);
    assert!(
        stdin_feed.is_none() || stdin_handle.is_none(),
        "spawn: stdin_feed/stdin_handle 互斥"
    );
    // 交给内核去读的源缓冲先触页（纵深防御；根修在内核侧——内核拷贝替调用方
    // 缺页）：stdin_feed 整片经 send_retry 交内核 copy_from_user，demand 装载的
    // 调用方里用户态自己从没读过的页（独占一页的字面量）第一次用就是被内核
    // 读，缺叶即 -EFAULT → send_retry 自陷 → 调用方被击杀。name/args/env 经
    // argv_blob/env_blob 用户态拼进栈上 blob 后才交内核（用户态读自己缺页即
    // 供给），本就不经内核读源页——一并先触，四类源同一条路。只读形（源页
    // 只需可读叶；.rodata 页写不得）。
    berry_spawngeo::prefault_sources(
        &berry_spawngeo::SpawnSources { name, args, env, stdin_feed: *stdin_feed },
        berry_spawngeo::read_touch,
    );
    // 标量字段解包一次（SpawnSpec 经引用传入，后续按值用）。
    let (data_off, data_len, stdout, stack_pages, mmio_va, intent) =
        (*data_off, *data_len, *stdout, *stack_pages, *mmio_va, *intent);
    let want = (data_len.min(4096u64)) as usize;
    // SAFETY: 调用方单线程顺序调用（svcmgr/bsh 主循环），本窗独占。
    let win: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(ELF_WIN) as *mut u8, 4096)
    };
    // 两扇 4KiB 窗先触页：下面 vmo_read 直接往 ELF_WIN 写（缺叶即 -EFAULT），
    // 段泵送段的 PUMP_WIN 同理。
    prefault_pages(win);
    // SAFETY: 同上（PUMP_WIN 独占）。
    let pump_win: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(PUMP_WIN) as *mut u8, 4096)
    };
    prefault_pages(pump_win);
    if berry_vmo_read(h_rootfs, win.as_mut_ptr(), data_off, want) != 0 {
        return Err(());
    }
    let h = match berry_loader::elf_head(&win[..want], data_len) {
        Ok(h) => h,
        Err(_) => return Err(()), // 截断/野值/不收面：可见降级，不杀调用方
    };
    let base = berry_loader::page_floor(h.image_min);
    let len = berry_loader::page_ceil(h.image_span);
    // —— spawn 几何前置门（映幅帽/栈顶/MMIO 重叠三段）：纯面单源在
    //    berry-spawngeo（host 可测——原处内嵌 FFI 令此面零测试，winplan/
    //    argv 同款外迁纪律），此处 FFI 桥。门序保真（原处三段序）：帽/栈
    //    两段先裁（rootfs 输入面降级先于 boot 契约面 trap——巨段 + 契约破
    //    的组合面不因外迁改判 trap）；窗口幅经 vmo_get_size 取得（boot
    //    授能契约：查不到/零幅仍 trap 非输入面）后全门终裁。
    if berry_spawngeo::spawn_geometry(base, len, stack_pages, None).is_err() {
        return Err(());
    }
    let mut mmio_len = 0u64;
    let mmio_geo = if let Some(mh) = *mmio_vmo {
        if mmio_va == 0 {
            trap(); // Some 窗口零 VA = 调用面配置错（boot 授能契约）
        }
        if berry_vmo_get_size(mh, &mut mmio_len) != 0 || mmio_len == 0 {
            trap(); // 窗口几何是 boot 授能契约——查不到即链断
        }
        Some((mmio_va, mmio_len))
    } else {
        None
    };
    if berry_spawngeo::spawn_geometry(base, len, stack_pages, mmio_geo).is_err() {
        return Err(()); // 三段同走降级（原因枚举在纯面侧，消费端不分流）
    }
    let mut hp = 0 as Handle;
    let mut hv = 0 as Handle;
    let s = berry_process_create(0, 0, &mut hp, &mut hv);
    if s == BERRY_ERR_NO_MEMORY {
        // 资源耗尽 = ABI 合法运行时条件（内核 PROCESS_MAX=64 出帽返 -ENOMEM），
        // 非系统级异常——Err 降级不杀调用方（P5 v0.5 对抗审查：管道不退出段
        // 僵尸累积到帽后，trap 反杀 bsh = 交互 shell 死亡；出参在帽检前预清
        // 0，此刻零已建对象，直接返回零清理面）。约束②（2026-11-22 SETTINGS
        // 尸检）：本面同置分诊旗（Fresh——此刻零已建对象、gifts 未 send 原值
        // 都在调用方表）——调用方 eco 行按 nomem 分诊。扩面二（svcmgr 崩 B
        // 刀）：在册帧泄漏（per-child 约 1.75MB 不归还）耗干 45MB 帧池后，
        // 下方 eager 栈三站深链必达 -12——同款降级（见该处注）；映像装载
        // 各站与 thread 站仍 trap。
        SPAWN_NOMEM.store(1, core::sync::atomic::Ordering::Relaxed);
        return Err(());
    }
    if s != 0 || hp == 0 || hv == 0 {
        trap();
    }
    restrict_fresh_child(
        hp, hv, opts.syscall_mask,
        |h, op, word, reserved| berry_sys::berry_process_pledge(h, op, word, reserved),
        |h| berry_handle_close(h),
    )?;
    // —— 开机角色授予（开机双模式契约 §6.2；决策核 [`grant_boot_role`]）：
    //    process_create 成功之后、process_start 之前替调用方打一次
    //    `boot_event(hproc, 0, 0)`——仅 [`SpawnSpec::boot_role`] 为真的 spawn
    //    发系统调用（七服务白名单），其余构造点 `None` 零漂。失败不致命、
    //    不打串口：回执随 [`ChildHandles::boot_role`] 交调用方。此刻 Process
    //    已在表、零已建子面对象——后续任何 spawn_nomem_exit/Err 路整面回收，
    //    角色旗随 Process 对象同寿，无独立回滚面。
    let boot_role = grant_boot_role(*boot_role, hp, |h, id, arg| berry_boot_event(h, id, arg));
    // —— X-5 demand 装载（多窗 congruent 门 + 钩子在位才走；bsh 无钩子恒
    //    eager）：映像幅 [base, base+len) 按 `demand_plan_wins` 分解为升序
    //    三色窗——file 窗 = 本窗恒等映射 demand VMO（0x23 sv=rootfs,
    //    delta_i）、零窗 = 零供给 demand VMO（0x23 src=0 臂）、hybrid 尾页
    //    = eager 预填 1 页（段尾混合页零语义保真，见 `WinKind::Hybrid`）。
    //    任一失面（含 reg false 槽满）= 已建已注窗全回滚走下方 eager 原路
    //    ——启动内存足迹 ∝ 实触页（X-3 验收面），非 congruent/无钩子永有
    //    eager 兜底。
    let mut wins: [ChildWin; WIN_MAX] =
        [ChildWin { vmo: 0, start: 0, len: 0, demand: false }; WIN_MAX];
    let mut nwin = 0usize;
    let mut plan: [WinPlan; WIN_MAX] = [WinPlan { start: 0, len: 0, kind: WinKind::Zero }; WIN_MAX];
    if let (Some(nw), Some(reg)) = (
        if *force_eager {
            None // 常驻豁免（SpawnSpec::force_eager）：直落 eager 原路
        } else {
            demand_plan_wins(&h, base, len, data_off, h_rootfs, &mut plan)
        },
        demand_reg_hook(),
    ) {
        for w in &plan[..nw] {
            let mut dv = 0 as Handle;
            let mut mapped = false;
            let mut regd = false;
            let demand = match w.kind {
                WinKind::File { delta } => {
                    // file 域窗：demand VMO + 恒等供给注册。
                    if berry_vmo_create(w.len, VMO_OPT_DEMAND, &mut dv) == 0 && dv != 0 {
                        let mut addr = w.start as usize;
                        mapped = berry_vmar_map(
                            hv,
                            0,
                            dv,
                            0,
                            &mut addr,
                            w.len as usize,
                            RIGHT_READ | RIGHT_WRITE,
                        ) == 0
                            && addr == w.start as usize;
                        if mapped {
                            regd = reg(dv, h_rootfs, delta);
                        }
                    }
                    mapped && regd
                }
                WinKind::Zero => {
                    // 零域窗：demand VMO + 零供给注册（sv=0 → 内核零页臂）。
                    if berry_vmo_create(w.len, VMO_OPT_DEMAND, &mut dv) == 0 && dv != 0 {
                        let mut addr = w.start as usize;
                        mapped = berry_vmar_map(
                            hv,
                            0,
                            dv,
                            0,
                            &mut addr,
                            w.len as usize,
                            RIGHT_READ | RIGHT_WRITE,
                        ) == 0
                            && addr == w.start as usize;
                        if mapped {
                            regd = reg(dv, 0 as Handle, 0);
                        }
                    }
                    mapped && regd
                }
                WinKind::Hybrid { soff, flen } => {
                    // hybrid 尾页：常规 VMO + commit + flen 字节泵（余零——
                    // fresh VMO 零底 = eager 全幅 VMO 零语义同源）+ 映射；
                    // 无 pager 面（不注册）。
                    if berry_vmo_create(w.len, 0, &mut dv) == 0 && dv != 0 {
                        if berry_vmo_commit(dv, 0, w.len) == 0 {
                            // SAFETY: 同 eager 段泵窗纪律（单线程顺序调用）。
                            let pump: &mut [u8] = unsafe {
                                core::slice::from_raw_parts_mut(
                                    core::ptr::addr_of_mut!(PUMP_WIN) as *mut u8,
                                    4096,
                                )
                            };
                            let n = flen as usize;
                            if berry_vmo_read(h_rootfs, pump.as_mut_ptr(), soff, n) == 0
                                && berry_vmo_write(dv, pump.as_ptr(), 0, n) == 0
                            {
                                let mut addr = w.start as usize;
                                mapped = berry_vmar_map(
                                    hv,
                                    0,
                                    dv,
                                    0,
                                    &mut addr,
                                    w.len as usize,
                                    RIGHT_READ | RIGHT_WRITE,
                                ) == 0
                                    && addr == w.start as usize;
                            }
                        }
                    }
                    mapped
                }
            };
            if !demand {
                // 本窗失面：先回滚本窗半成品（unreg → unmap → close，序同
                // reap），再回滚此前已建成窗，eager 原路重走（同一 hv）。
                if regd {
                    if let Some(unreg) = demand_unreg_hook() {
                        unreg(dv);
                    }
                }
                if mapped {
                    let _ = berry_vmar_unmap(hv, w.start as usize, w.len as usize);
                }
                if dv != 0 {
                    let _ = berry_handle_close(dv);
                }
                if let Some(unreg) = demand_unreg_hook() {
                    for w2 in &wins[..nwin] {
                        if w2.demand {
                            unreg(w2.vmo);
                        }
                    }
                }
                for w2 in &wins[..nwin] {
                    let _ = berry_vmar_unmap(hv, w2.start as usize, w2.len as usize);
                    let _ = berry_handle_close(w2.vmo);
                }
                nwin = 0;
                break;
            }
            wins[nwin] = ChildWin {
                vmo: dv,
                start: w.start,
                len: w.len,
                demand: !matches!(w.kind, WinKind::Hybrid { .. }),
            };
            nwin += 1;
        }
    }
    if nwin == 0 {
        // —— eager 原路 + Wave 0 W0-6b 分段 W^X 升级 ——
        // 当全部 PT_LOAD 段页不重叠且无单段 W+X 且段数 ≤ WIN_MAX 时，按段独立建 VMO
        // 并按 p_flags 以严格 W^X 映射（RX → READ|EXECUTE、RO → READ、RW → READ|WRITE）；
        // 历史共享页 ELF 保持单 VMO 铺平兜底，零回归。
        let pump: &mut [u8] = unsafe {
            core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(PUMP_WIN) as *mut u8, 4096)
        };
        if h.wx_segments_page_disjoint() && h.segments().len() <= WIN_MAX {
            for seg in h.segments() {
                let seg_base = berry_loader::page_floor(seg.vaddr);
                let seg_end = berry_loader::page_ceil(seg.vaddr + seg.memsz);
                let seg_len = seg_end - seg_base;
                let mut sv = 0 as Handle;
                let s = berry_vmo_create(seg_len, 0, &mut sv);
                if s == BERRY_ERR_NO_MEMORY {
                    return spawn_nomem_exit(
                        hp, hv, 0, 0, &wins, nwin, 0, 0, None, 0, 0, None, false,
                    );
                }
                if s != 0 || sv == 0 {
                    trap();
                }
                let s = berry_vmo_commit(sv, 0, seg_len);
                if s == BERRY_ERR_NO_MEMORY {
                    let _ = berry_handle_close(sv);
                    return spawn_nomem_exit(
                        hp, hv, 0, 0, &wins, nwin, 0, 0, None, 0, 0, None, false,
                    );
                }
                if s != 0 {
                    trap();
                }
                let mut off = 0u64;
                while off < seg.filesz {
                    let n = ((seg.filesz - off).min(pump.len() as u64)) as usize;
                    if berry_vmo_read(
                        h_rootfs,
                        pump.as_mut_ptr(),
                        data_off + seg.file_off + off,
                        n,
                    ) != 0
                    {
                        trap();
                    }
                    if berry_vmo_write(sv, pump.as_ptr(), (seg.vaddr - seg_base) + off, n) != 0 {
                        trap();
                    }
                    off += n as u64;
                }
                let rights = if seg.is_exec() {
                    RIGHT_READ | RIGHT_EXECUTE
                } else if seg.is_write() {
                    RIGHT_READ | RIGHT_WRITE
                } else {
                    RIGHT_READ
                };
                let mut vaddr = seg_base as usize;
                let s = berry_vmar_map(hv, 0, sv, 0, &mut vaddr, seg_len as usize, rights);
                if s == BERRY_ERR_NO_MEMORY {
                    let _ = berry_handle_close(sv);
                    return spawn_nomem_exit(
                        hp, hv, 0, 0, &wins, nwin, 0, 0, None, 0, 0, None, false,
                    );
                }
                if s != 0 || vaddr != seg_base as usize {
                    trap();
                }
                wins[nwin] = ChildWin {
                    vmo: sv,
                    start: seg_base,
                    len: seg_len,
                    demand: false,
                };
                nwin += 1;
            }
        } else {
            let mut vmo = 0 as Handle;
            let s = berry_vmo_create(len, 0, &mut vmo);
            if s == BERRY_ERR_NO_MEMORY {
                return spawn_nomem_exit(hp, hv, 0, 0, &wins, 0, 0, 0, None, 0, 0, None, false);
            }
            if s != 0 || vmo == 0 {
                trap();
            }
            let s = berry_vmo_commit(vmo, 0, len);
            if s == BERRY_ERR_NO_MEMORY {
                let _ = berry_handle_close(vmo);
                return spawn_nomem_exit(hp, hv, 0, 0, &wins, 0, 0, 0, None, 0, 0, None, false);
            }
            if s != 0 {
                trap();
            }
            for seg in h.segments() {
                let mut off = 0u64;
                while off < seg.filesz {
                    let n = ((seg.filesz - off).min(pump.len() as u64)) as usize;
                    if berry_vmo_read(
                        h_rootfs,
                        pump.as_mut_ptr(),
                        data_off + seg.file_off + off,
                        n,
                    ) != 0
                    {
                        trap();
                    }
                    if berry_vmo_write(vmo, pump.as_ptr(), seg.vaddr - base + off, n) != 0 {
                        trap();
                    }
                    off += n as u64;
                }
            }
            let mut vaddr = base as usize;
            let s = berry_vmar_map(hv, 0, vmo, 0, &mut vaddr, len as usize, RIGHT_READ | RIGHT_WRITE);
            if s == BERRY_ERR_NO_MEMORY {
                let _ = berry_handle_close(vmo);
                return spawn_nomem_exit(hp, hv, 0, 0, &wins, 0, 0, 0, None, 0, 0, None, false);
            }
            if s != 0 || vaddr != base as usize {
                trap();
            }
            wins[0] = ChildWin {
                vmo,
                start: base,
                len,
                demand: false,
            };
            nwin = 1;
        }
    }
    // 栈页映在映像之上——中间隔一页**保护页**：栈用穿 = 踩未映射页 → 干净
    // D-abort 被杀（dump SP/FAR 直指祸首）；无保护页时下行栈会静默扎进
    // 映像 RW 页腐化 .bss/堆簿记，死状与死因南辕北辙（d-3c hexyl 实踩：
    // 栈穿 32KiB 覆写 `__aarch64_have_lse_atomics` → LSE 误判 → `casa`
    // UNDEFINED）。映幅尾 = ceil 页，+1 页即页对齐保护页。
    let stack_len = stack_pages * berry_loader::PAGE_SIZE;
    let stack_va = base + len + berry_loader::PAGE_SIZE;
    // 约束②扩面二（svcmgr 崩 B 刀，2026-11-22）：eager 装载路的栈三站
    // （vmo_create/vmo_commit/vmar_map）-ENOMEM 降级——在册帧泄漏（per-child
    // 约 1.75MB 不归还）把 45MB 帧池耗干后深链必达 -12，原 trap = svcmgr
    // 命中自家自陷块自杀（崩 B）。照 process_create 先例：`spawn_nomem_exit`
    // 全量回收 + `Err`（Fresh 形——此刻 gifts 未 send 原值都在调用方表，
    // ht=0（thread 未建）、通道面全 0（env 对未建），回收序按 0 值自然跳过）；
    // 非 -ENOMEM 错仍 trap（链断 loud 不变）。映像装载各站（上方 eager 段）
    // 自约束②扩面四起同在降级面。
    let mut svmo = 0 as Handle;
    let s = berry_vmo_create(stack_len, 0, &mut svmo);
    if s == BERRY_ERR_NO_MEMORY {
        return spawn_nomem_exit(
            hp, hv, 0, 0, &wins, nwin, stack_va, stack_len, mmio_geo, 0, 0, None, false,
        );
    }
    if s != 0 || svmo == 0 {
        trap();
    }
    let s = berry_vmo_commit(svmo, 0, stack_len);
    if s == BERRY_ERR_NO_MEMORY {
        return spawn_nomem_exit(
            hp, hv, 0, svmo, &wins, nwin, stack_va, stack_len, mmio_geo, 0, 0, None, false,
        );
    }
    if s != 0 {
        trap();
    }
    let mut saddr = stack_va as usize;
    let s = berry_vmar_map(
        hv,
        0,
        svmo,
        0,
        &mut saddr,
        stack_len as usize,
        RIGHT_READ | RIGHT_WRITE,
    );
    if s == BERRY_ERR_NO_MEMORY {
        return spawn_nomem_exit(
            hp, hv, 0, svmo, &wins, nwin, stack_va, stack_len, mmio_geo, 0, 0, None, false,
        );
    }
    if s != 0 || saddr != stack_va as usize {
        trap(); // v1 无重排：回写须 == 请求基址
    }
    // —— MMIO 物理窗口（P6 A-2；GUI-1 起 VA 参数化）：boot 授能的 MMIO VMO
    //    （virtio 窗 / fb 窗同字段面）映到 [`SpawnSpec::mmio_va`]（高带定值；
    //    与映像/栈带的重叠已在 process_create 前置 Err 降级——rootfs 输入面
    //    纪律，栈顶前置同族）。rights 两档：缺省 READ|WRITE（设备窗口——
    //    virtio、帧缓冲的探测/编程面），[`SpawnOpts::window_read_only`] 时
    //    READ（共享的只读资产：系统字库——内核登记只读叶，子进程写不了）。
    //    map 不 take 句柄（调用方自留）；子进程只拿映射、不拿 handle——
    //    设备窗口能力不出 svcmgr 表。窗口幅 mmio_len 来自前置 get_size
    //    （boot 授能契约面）。
    if let Some(mh) = *mmio_vmo {
        let mut maddr = mmio_va as usize;
        let rights = if opts.window_read_only { RIGHT_READ } else { RIGHT_READ | RIGHT_WRITE };
        let s = berry_vmar_map(hv, 0, mh, 0, &mut maddr, mmio_len as usize, rights);
        if s == BERRY_ERR_NO_MEMORY {
            // 约束②扩面三（2026-11-29 字库窗口实抓）：窗口映射站同样 -ENOMEM 降级
            // ——帧池见底时页表帧也分配不到，内核在这里返 -12；原自陷在 svcmgr
            // 里就是 init 自杀、整桌连灭（每个图形进程一枚私有字库窗口的形下，
            // 泄漏把帧池吃干之后必达这一站）。窗口此刻没映射上：几何传 None。
            // 照栈三站：全量回收已建的子面对象后 Err（Fresh 形），调用方的
            // Err 臂照收；其余错误仍是授能契约的链断，自陷不变。
            return spawn_nomem_exit(
                hp, hv, 0, svmo, &wins, nwin, stack_va, stack_len, None, 0, 0, None, false,
            );
        }
        if s != 0 || maddr != mmio_va as usize {
            trap();
        }
    }
    let mut ht = 0 as Handle;
    // thread_create options 恒 0（内核 sys_thread_create 契约面只收 0——
    // options≠0 即 -EINVAL；原「options 低 8 位透传」占位口②从未被内核
    // 激活，调度 1.1 落的是 sched_setattr(0x3C) 面）。spec intent 改走
    // sched_setattr 活面（Intent M4 透传激活，ADR #42）：thread_create
    // 出生授 Thread SET_POLICY；Thread 覆盖位在 process_start 经
    // SchedAttr::merge 消费进 Task 的 intent_declared/effective
    // （apply_sched_attr_to_task）——start 前落位即随任务装配钉进 TCB。
    if berry_thread_create(hp, 0, &mut ht) != 0 || ht == 0 {
        trap();
    }
    // intent≠0 才发 setattr（0 = 现行为零漂——既有 22 构造点全 intent:0，
    // 零新 syscall）。失败 = syscall 面链断，自陷纪律同上。
    if intent != 0 {
        let attr = SchedAttr {
            size: core::mem::size_of::<SchedAttr>() as u32,
            version: 1,
            flags: SCHED_FLAG_INTENT,
            intent,
            ..SchedAttr::default()
        };
        if berry_sched_setattr(ht, &attr) != 0 {
            trap();
        }
    }
    // —— env 块（start 前压队，确定性先行）：argv = argv0\0[+arg\0]；handles
    //    按位 [stdout 端别名, (stdin 端), (self_proc/self_vmar), (extra_gift…)]
    //    （先 dup stdout：send 会 take 走句柄，原值留调用方——G-eco-b 交接
    //    消息同款）。
    //    **前缀紧致律（T-1 终验实抓回归的立法）**：gift[0..nhandles] 必须
    //    是满前缀、零 0 洞——内核 send 预检逐 handle `alive()`，0（INVALID_
    //    HANDLE）即 -EBADF 自陷（T-1 首版把自描述对钉死 [4]/[5]、extra<2
    //    时中段留洞 = svcmgr 拉起面全体连灭，vblk/ps/fsmgr/uu_run 族）。
    //    修法 = 自描述对前移固定位 [2]/[3]、extras 挪 [4..4+len]——每槽
    //    语义固定、nhandles 单调门控 presence，消费侧（libc io.rs boot）同
    //    步对偶。无 stdin 的老 spawn 面（svcmgr 无管道子）nhandles=1 不装。
    // 约束②（2026-11-22 SETTINGS 尸检）：env 对的 channel_create 也是 create
    // 族——帧池枯竭时 -12（两队列预储 ~5.4KB 内核堆）即 trap 连灭 svcmgr。
    // 降级：全量 best-effort 回收已建子面对象后 Err（净增表 env 行「失败
    // 路径尚未建」的补齐——`spawn_nomem_exit` 文件尾 inline(never)）。
    let (env_s, env_c) = match channel_pair_try() {
        Some(p) => p,
        None => {
            return spawn_nomem_exit(
                hp, hv, ht, svmo, &wins, nwin, stack_va, stack_len, mmio_geo, 0, 0, None, false,
            )
        }
    };
    // 8 槽（A2-3：[4] rootfs / [5] fs / [6] netd；GUI-4 段②：+ [7] input
    // ——svcmgr bsh arm 四 extras；bsh 内 uu_run 族仍 ≤2 消费同一面零漂移）。
    let mut gift = [0 as Handle; 8];
    // 三 dup 掩码均保 TRANSFER 位——gift 数组整体随 env 块 channel_send 迁
    // 交子表（send 随行预检：去位即 -EACCES 自陷；dup 只紧不松须显式保位）。
    // 作业控制 v2 刀授位（第三次丢失病愈合 2026-11-20：跨刀 review 实抓该行
    // 被 merge 单边取材回退——cmd & 族整条链依赖此 DUP 位，缺位即 exec_bg
    // 首 spawn dup -EACCES → trap 杀 bsh。内核双门论证见 op2 刀谱裁决 2。）
    if berry_handle_duplicate(stdout, RIGHT_SEND | RIGHT_TRANSFER | RIGHT_DUPLICATE, &mut gift[0]) != 0 {
        trap();
    }
    // 约束②同上：stdin 对的 channel_create -12 同形降级（此刻 gift[0] 已
    // dup 未 send——本表原值，先收再走子面回收；净增表 stdin/gift[0] 行的
    // 失败路径补齐）。
    let stdin_pair = match stdin_feed.map(|_| channel_pair_try()) {
        Some(Some(p)) => Some(p),
        Some(None) => {
            let _ = berry_handle_close(gift[0]); // 已 dup 未迁移——本表面值回收
            return spawn_nomem_exit(
                hp, hv, ht, svmo, &wins, nwin, stack_va, stack_len, mmio_geo, env_s, env_c, None,
                false,
            )
        }
        None => None,
    };
    let mut nhandles = if stdin_pair.is_some() { 2 } else { 1 };
    if let Some((_, in_c)) = stdin_pair {
        gift[1] = in_c; // stdin 读端随 env 块迁移（handle 数组按位语义）
    }
    if let Some(h) = stdin_handle {
        // A-2：既有 stdin 端直传（bsh 的 endB2——console 键盘行转发对端）。
        gift[1] = *h; // 被 send take（迁移语义同上）
        nhandles = nhandles.max(2);
    }
    // slice 帽（指令字面 ≤4）+ 容量执法（2 base + 2 自描述对 + extra ≤ 8 →
    // extra ≤ 4）双断言：越界即 panic loud（bsh arm 四 extras = 满配面）。
    assert!(extra_gifts.len() <= 4, "spawn: extra_gifts slice 帽 4");
    assert!(
        4 + extra_gifts.len() <= gift.len(),
        "spawn: extra_gifts ≤ 4（GUI-4 段②：bsh 面 +input 端——8 槽满配）"
    );
    if !extra_gifts.is_empty() {
        // extras 落 [4] 起要求 stdin 在位（前缀紧致律：[2]/[3] 缺 stdin 即
        // 洞——运行时断言拦调用面漂移）。
        assert!(
            stdin_pair.is_some() || stdin_handle.is_some(),
            "spawn: extra_gifts 需 stdin 在位"
        );
    }
    // —— T-1 自描述对（条件装配：stdin 在位 = T-1 时代的调用面），固定位
    //    [2]/[3]：[2] = 自身 Process（MANAGE|DUPLICATE——子内 pthread_
    //    create 走 thread_create）、[3] = 自身 root Vmar（MAP|MANAGE|
    //    DUPLICATE——vmar_map 授片 + vmar_unmap 门控 RIGHT_MAP）。
    //    extras 紧随落 [4..4+len]（**装在块内** = 结构性保证前缀无洞：
    //    extras 不可能先于自描述对出现）；nhandles = 4 + len ∈ 4..=8。
    //    子内 `self_proc_h()==0`（无 stdin 面）→ pthread_create EAGAIN
    //    守门（旧桩语义零漂移）。
    if stdin_pair.is_some() || stdin_handle.is_some() {
        if berry_handle_duplicate(hp, RIGHT_MANAGE | RIGHT_DUPLICATE | RIGHT_TRANSFER, &mut gift[2])
            != 0
        {
            trap();
        }
        if berry_handle_duplicate(
            hv,
            RIGHT_MAP | RIGHT_MANAGE | RIGHT_DUPLICATE | RIGHT_TRANSFER,
            &mut gift[3],
        ) != 0
        {
            trap();
        }
        for (i, g) in extra_gifts.iter().enumerate() {
            gift[4 + i] = *g; // 被 send take（迁移语义同上）
        }
        nhandles = 4 + extra_gifts.len();
    }
    // argv 串 = argv0\0 + 各参\0（C-2a 起多参）。blob 192B：消息 inline 帽
    // 256 内、argv0 + 数参的 cp/mv 形态留足余量；截断按「整参或零参」——
    // 装不下就不装（调用面 v1 参数都是短 CLI 词，实测最长的 uu_ls 长参面
    // 也在 192 内），绝不截半参。
    // 组装律单源在 berry-argv（纯面外迁，berry-winplan 同款纪律），host
    // 全盖；此处原值引回。
    let mut blob = [0u8; 192];
    let plen = berry_argv::argv_blob(&mut blob, name, args);
    if berry_channel_send(env_s, blob.as_ptr(), plen, gift.as_ptr(), nhandles) != 0 {
        trap();
    }
    // —— processargs v1.1 消息二（env 消息，条件发送）：argv send 之后、
    //    process_start 之前压队（确定性先行——产侧全序完成后子进程才执行
    //    首指令，子侧 recv#2 的 -EAGAIN 是「确定无」而非「未到」）。仅
    //    spec.env 非空时发送：payload = KEY=VALUE\0 续装串（组装律单源
    //    berry-argv::env_blob）、0 句柄（hello null+0 现役先例）；
    //    CHAN_DEPTH=8 容两票零 -EBUSY，失败照 syscall 面自陷纪律。空导出
    //    集零发送——不传 env 的调用面消息流与 v1 逐字节恒等（G1 零漂移）。
    if !env.is_empty() {
        let mut ebuf = [0u8; berry_argv::ENV_BLOB_SZ];
        let elen = berry_argv::env_blob(&mut ebuf, env);
        // 组装 0 字节（全空项/首项整截断）不压空消息——与空导出集同观察面
        //（审查轮收紧：0B/0 句柄消息对通道队列是可观察态）。
        if elen > 0 && berry_channel_send(env_s, ebuf.as_ptr(), elen, core::ptr::null(), 0) != 0 {
            trap();
        }
    }
    // 约束②（2026-11-22 SETTINGS 尸检崩溃本尊）：process_start（NR 0x32）
    // 返 -12 = try_prepare_user 装配败（Task Box + 16KiB 内核栈——内核堆/
    // 帧池枯竭），ABI 合法运行时条件非链断——降级 Err 拒起不 trap。此刻
    // env/gifts 已 send（句柄随消息迁移，由通道两端收口）、bootstrap 经
    // 内核失败回滚「值可变语义存活」（close 或 -EBADF，best-effort 吞之
    // ——残余账归内核刀实验设计）。其余非 0 错仍 trap（链断 loud 不变）。
    //
    // appspawn TLS 寄存器协议刀（2026-11-22）：`elf_head` 提取的首 PT_TLS
    // 四元组经 x6 描述符递内核——子入口 x2..x5 落值、crt0 直读装配 TLS
    //（`__ehdr_start` 自走查退役，X-4e 失败类灭绝）。`h.tls` 无（none
    // 平像/无 PT_TLS 族）传 null = 缺席（内核 x2..x5 落 0 哨兵）。
    let tls_desc: [u64; 4] = match h.tls {
        Some(t) => [t.vaddr, t.filesz, t.memsz, t.align],
        None => [0; 4],
    };
    let tls_ptr = if h.tls.is_some() {
        tls_desc.as_ptr()
    } else {
        core::ptr::null()
    };
    let st = berry_process_start(
        hp,
        ht,
        h.entry as usize,
        saddr + stack_len as usize,
        env_c,
        tls_ptr,
    );
    if st == BERRY_ERR_NO_MEMORY {
        return spawn_nomem_exit(
            hp, hv, ht, svmo, &wins, nwin, stack_va, stack_len, mmio_geo, env_s, env_c,
            stdin_pair, true,
        );
    }
    if st != 0 {
        trap();
    }
    if berry_handle_close(env_c) != BERRY_ERR_BAD_HANDLE {
        trap(); // 迁移自证：原值必须已作废
    }
    if berry_handle_close(env_s) != 0 {
        trap(); // 发端使命已毕（消息已入队、对端互钉保队列）；关不掉即泄漏面
    }
    // —— feeder：数据分片 + 零长 EOF 标记（libc read 的 EOF 约定，d-3b）。
    //    P5 v0.5 分片化：消息 inline 帽 256 且队列深 8——>256B 输入（管道自验
    //    参照要喂 ~659B）单发即 -EINVAL / 多发必中途满队 -EBUSY。按 192B
    //    分片（libc `console_write` 同粒度）+ EBUSY 阻塞等 WRITABLE（短轮询
    //    重臂——自旋是雷 2 形态）：子进程 recv 腾位即唤醒公平续泵。EOF 同
    //    一重试（满队时 EOF 也得排队）。决策核 = `feed_all`（纯面 host 可
    //    测，步长与不设总帽的理由见 `FEED_POLL_NS`）。
    //    **互锁门限（对抗审查核实，改此块前必读）**：feeder 内联于本函数、
    //    返回前调用方进不了 collect——子进程 stdout 队（8×192B）先满则双侧
    //    互等死锁。安全前提 = 子进程在 stdout 灌满前消费到 feeder 收尾
    //    （≈ L−1536B）；hexyl 8KB BufWriter 下实测门限 L≥2689B（首 flush 点
    //    ≈ 已收 1344B）。**stdin 面调用方喂 >2KB 量级前先核此账**；根修 =
    //    feeder 移出 spawn + 收发交错泵（v2，随多线程/关闭检测）。
    let mut feed = FeedStep::Fed; // 未配 stdin = 无投喂
    if let (Some((in_s, _)), Some(data)) = (stdin_pair, stdin_feed) {
        feed = match feed_all(&mut SysFeedIo, in_s, data) {
            // 全量入队 + EOF 已投。
            FeedStep::Fed => FeedStep::Fed,
            // 对端 DEAD（子先退）：停投喂、EOF 不发，照常关本端——本端一关
            // 即双端归零，内核终局排空释放滞留令牌（通道刀 last-one-out-
            // frees）。不得因新错误面升格为 spawner 自杀。
            FeedStep::PeerGone => FeedStep::PeerGone,
            FeedStep::Trap(_) => trap(), // feeder 链断 = 系统级异常
        };
        if berry_handle_close(in_s) != 0 {
            trap();
        }
    }
    Ok(ChildHandles {
        feed,
        hp,
        hv,
        ht,
        svmo,
        wins,
        nwin,
        stack_va,
        stack_len,
        mmio_base: if mmio_len > 0 { mmio_va } else { 0 },
        mmio_len,
        boot_role,
    })
}

/// 把系统盘 VMO 的一段拷进另一枚 VMO 的开头，经段字节泵窗 [`PUMP_WIN`] 分块
/// （4KiB 一次——不添静态缓冲：平像程序的 `.bss` 余量以字节计）。调用方保证此刻
/// 没有别的调用在用 `spawn_rootfs_elf`（同一进程单线程顺序调用即满足——泵窗
/// 是它独占的那一扇）。读或写失败返 `false`，已经拷进去的部分留在目标 VMO 里。
#[cfg(not(test))]
pub fn vmo_pump_from_rootfs(h_rootfs: Handle, off: u64, len: u64, dst: Handle) -> bool {
    vmo_pump_from_rootfs_at(h_rootfs, off, len, dst, 0)
}

/// [`vmo_pump_from_rootfs`] 落在目标 VMO 的 `dst_off` 处（系统资产 VMO：字库在前、
/// 符号包接在后面）。独占泵窗的约定同上。
#[cfg(not(test))]
pub fn vmo_pump_from_rootfs_at(h_rootfs: Handle, off: u64, len: u64, dst: Handle, dst_off: u64) -> bool {
    // SAFETY: 调用方单线程顺序调用；泵窗此刻独占。
    let pump: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(PUMP_WIN) as *mut u8, 4096)
    };
    prefault_pages(pump);
    let mut done = 0u64;
    while done < len {
        let n = (len - done).min(pump.len() as u64) as usize;
        if berry_vmo_read(h_rootfs, pump.as_mut_ptr(), off + done, n) != 0
            || berry_vmo_write(dst, pump.as_ptr(), dst_off + done, n) != 0
        {
            return false;
        }
        done += n as u64;
    }
    true
}

/// cpio 单点查询（bsh 的 `run <name>`）：全档步进找 `name`（如
/// `bin/hexyl`），返回 (data_off, data_len)。无 rootfs（get_size 失败）/
/// 档坏/未命中 → None（调用方打 not found，不死——查询面无自陷）。
/// 归档永不整档驻留（步进窗 512B，同 svcmgr 遍历纪律）。
///
/// 符号链接跟随（uubox 多入口刀）：命中 POSIX 符号链接条目（`bin/ls -> uubox`）
/// 就沿链走下去，回**终点文件**的数据窗——调用方拿它拉起 ELF，`SpawnSpec.name`
/// 仍是调用方要的名（`bin/ls`，即 argv[0]——多入口程序按它选入口）。判定核
/// （目标词法解析、跳数帽）在 `berry_loader::resolve_link`，这里只接 VMO 的
/// 查档与读链接两臂。悬空/成环/目标坏一律 None（与查无此名同面）。
#[cfg(not(test))]
pub fn cpio_find(h_rootfs: Handle, name: &[u8]) -> Option<(u64, u64)> {
    let mut cap = 0u64;
    if berry_vmo_get_size(h_rootfs, &mut cap) != 0 {
        return None; // 无 rootfs：vmo=none → -EBADF
    }
    // SAFETY: 调用方单线程顺序调用，本窗独占。
    let win: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(STEP_WIN) as *mut u8, 512)
    };
    prefault_pages(win);
    // SAFETY: 同 STEP_WIN——调用方独占、单线程顺序调用；静态窗不吃调用方栈
    // （svcmgr 栈紧）。每格开窗前触页（demand 进程的没碰过的页内核拒写）。
    let work: &mut [[u8; berry_loader::CPIO_SYMLINK_MAX]; 3] = unsafe {
        &mut *core::ptr::addr_of_mut!(LINK_WORK)
    };
    for slot in work.iter_mut() {
        prefault_pages(slot);
    }
    let mut store = VmoRootfs { h: h_rootfs, cap, win };
    let hit = berry_loader::resolve_link(&mut store, name, work)?;
    Some((hit.data_off, hit.data_len))
}

/// 链接跟随的三页暂存（两个名交替写、一个放链接内容）——[`cpio_find`] 独占。
#[cfg(not(test))]
static mut LINK_WORK: [[u8; berry_loader::CPIO_SYMLINK_MAX]; 3] =
    [[0; berry_loader::CPIO_SYMLINK_MAX]; 3];

/// rootfs VMO 的查档/读链接两臂（`berry_loader::LinkStore` 的 VMO 实现）。
#[cfg(not(test))]
struct VmoRootfs<'a> {
    h: Handle,
    cap: u64,
    win: &'a mut [u8],
}

#[cfg(not(test))]
impl berry_loader::LinkStore for VmoRootfs<'_> {
    fn lookup(&mut self, target: &[u8]) -> Option<berry_loader::CpioHit> {
        let mut pos = 0u64;
        while pos < self.cap {
            let want = ((self.cap - pos).min(self.win.len() as u64)) as usize;
            if berry_vmo_read(self.h, self.win.as_mut_ptr(), pos, want) != 0 {
                return None;
            }
            match berry_loader::cpio_step(&self.win[..want], pos, self.cap) {
                Ok(berry_loader::StepOutcome::End) => return None,
                Ok(berry_loader::StepOutcome::Entry(s)) => {
                    if s.name.as_bytes() == target {
                        return Some(berry_loader::CpioHit {
                            mode: s.mode,
                            data_off: s.data_off,
                            data_len: s.data_len,
                        });
                    }
                    pos = s.next_off;
                }
                Err(_) => return None, // 档坏：查询面诚实返 None（不杀 shell）
            }
        }
        None
    }
    fn read_link(&mut self, hit: &berry_loader::CpioHit, buf: &mut [u8]) -> Option<usize> {
        let n = hit.data_len as usize;
        let end = hit.data_off.checked_add(hit.data_len)?;
        if n == 0 || n > buf.len() || end > self.cap {
            return None;
        }
        if berry_vmo_read(self.h, buf.as_mut_ptr(), hit.data_off, n) != 0 {
            return None;
        }
        Some(n)
    }
}

/// cpio 目录前缀枚举（C-4 Tab 补全命令名候选源）：步进走档收集 name 以
/// `dir` 开头的**直接子项**（余部非空且不含 '/'），截去前缀经回调送出。
/// 与 [`cpio_find`] 同款步进纪律（512B 窗、归档永不整档驻留）；无 rootfs/
/// 档坏 → 中途返（已收部分保留——补全候选的非完整性无正确性面，静默）。
/// 回调形（`&mut dyn FnMut`）保 no_std 零 alloc：收集容器归调用方（bsh
/// std 侧 Vec）。
#[cfg(not(test))]
pub fn cpio_names(h_rootfs: Handle, dir: &[u8], f: &mut dyn FnMut(&[u8])) {
    let mut cap = 0u64;
    if berry_vmo_get_size(h_rootfs, &mut cap) != 0 {
        return; // 无 rootfs：vmo=none → 空枚举（补全静默无操作）
    }
    // SAFETY: 调用方单线程顺序调用，本窗独占（cpio_find 同款纪律）。
    let win: &mut [u8] = unsafe {
        core::slice::from_raw_parts_mut(core::ptr::addr_of_mut!(STEP_WIN) as *mut u8, 512)
    };
    prefault_pages(win);
    let mut pos = 0u64;
    while pos < cap {
        let want = ((cap - pos).min(win.len() as u64)) as usize;
        if berry_vmo_read(h_rootfs, win.as_mut_ptr(), pos, want) != 0 {
            return;
        }
        match berry_loader::cpio_step(&win[..want], pos, cap) {
            Ok(berry_loader::StepOutcome::End) => return,
            Ok(berry_loader::StepOutcome::Entry(s)) => {
                let name = s.name.as_bytes();
                if let Some(rest) = name.strip_prefix(dir) {
                    if !rest.is_empty() && !rest.contains(&b'/') {
                        f(rest);
                    }
                }
                pos = s.next_off;
            }
            Err(_) => return, // 档坏：同 cpio_find 的查询面降级
        }
    }
}

/// 自陷：读未映射地址 → D-abort(lower) → `user_fault_exit` 只死自己
/// （svcmgr 同款——libc `park` 不 trap 的 watchdog 契约不适用于 syscall 面
/// 链断，标记缺失 = smoke FAIL 兜底）。
#[cold]
fn trap() -> ! {
    // SAFETY: 故意触发的未映射读（进程私有映像外；0x4000_0000 与用户程序
    // 布局 0x1000.. 无交集——svcmgr 迁移原值）。
    unsafe { core::ptr::read_volatile(0x4000_0000usize as *const u64) };
    loop {
        core::hint::spin_loop();
    }
}

/// spawn 链 NO_MEMORY 降级收口（约束②止血面，2026-11-22 SETTINGS 尸检）：
/// create 族（env/stdin 两 channel_pair 站、process_start）-12 早退形的
/// **全量 best-effort 回收**后 `Err` 拒起——净增表「失败路径尚未建」三行
///（env 对/stdin 对/gift[0]）与 ChildHandles 链的补齐。回收序 = `reap`
/// 减 wait/read 两刀（子未 start 无退出面）：demand 槽注销 → unmap 窗/
/// 栈/MMIO → close svmo/窗 VMO/ht/hv/hp → 通道面（env 两端 + in_s）。
/// 全程 `let _ =`（demand 半途回滚同先例）：降级路上零 trap——再 trap 即
/// 止血面自灭。`gifts_migrated`：gift[0..nhandles] 已 send 形随消息迁移
/// （process_start 站），通道两端关闭即终结；未 send 形（env/stdin 站）
/// gifts 原值仍在调用方表——由调用方按 Fresh 形收口。`env_c` 经
/// process_start 失败回滚后内核「值可变，语义存活」（句柄值或变——close
/// 或 -EBADF，吞之；残余账归内核刀实验设计）。置 `SPAWN_NOMEM`
///（Fresh=1/Migrated=2）供调用方分诊（[`spawn_nomem_take`]）。
///
/// `#[inline(never)]` 文件尾（位置敏感纪律）：spawn 大函数增量钉在 match
/// 臂级（<500B），回收体不进热路径。
#[inline(never)]
#[cfg(not(test))]
fn spawn_nomem_exit(
    hp: Handle,
    hv: Handle,
    ht: Handle,
    svmo: Handle,
    wins: &[ChildWin],
    nwin: usize,
    stack_va: u64,
    stack_len: u64,
    mmio_geo: Option<(u64, u64)>,
    env_s: Handle,
    env_c: Handle,
    stdin_pair: Option<(Handle, Handle)>,
    gifts_migrated: bool,
) -> Result<ChildHandles, ()> {
    // demand 槽注销先于 unmap/close（reap:252 同序——防句柄值复用后 pager
    // 误供新主）。SAFETY: 只读（boot 后无写者）。
    if let Some(unreg) = demand_unreg_hook() {
        for w in &wins[..nwin] {
            if w.demand {
                unreg(w.vmo);
            }
        }
    }
    // unmap（mapcnt 归零——Vmo::Drop 还帧判据）→ close 链（reap 序镜像）。
    for w in &wins[..nwin] {
        if w.vmo != 0 {
            let _ = berry_vmar_unmap(hv, w.start as usize, w.len as usize);
        }
    }
    let _ = berry_vmar_unmap(hv, stack_va as usize, stack_len as usize);
    if let Some((base, len)) = mmio_geo {
        let _ = berry_vmar_unmap(hv, base as usize, len as usize);
    }
    let _ = berry_handle_close(svmo);
    for w in &wins[..nwin] {
        if w.vmo != 0 {
            let _ = berry_handle_close(w.vmo);
        }
    }
    let _ = berry_handle_close(ht);
    let _ = berry_handle_close(hv);
    let _ = berry_handle_close(hp);
    // 通道面：env_s 恒关（消息面终结）；env_c best-effort（回滚值变形吞
    // EBADF）；in_s 关（in_c 已随 env 消息迁移）。0 = 该对象未建（env 站
    // 早退形）。
    if env_s != 0 {
        let _ = berry_handle_close(env_s);
    }
    if env_c != 0 {
        let _ = berry_handle_close(env_c);
    }
    if let Some((in_s, _)) = stdin_pair {
        let _ = berry_handle_close(in_s);
    }
    SPAWN_NOMEM.store(
        if gifts_migrated { 2 } else { 1 },
        core::sync::atomic::Ordering::Relaxed,
    );
    Err(())
}

// —— feeder 决策核的宿主单元测试（gui-wmd `relay.rs` 的 `RelayIoMock` 同法：
//    脚本化 mock 喂真决策函数，逐拍断言 send 序）。只盖决策表，不证内核
//    落点——端到端真触发路径是 svcmgr 的 boot 自验臂 `FEEDDEAD ok`。——

#[cfg(test)]
mod tests {
    use super::*;
    use berry_sys::{BERRY_ERR_BAD_STATE, BERRY_ERR_BUSY, BERRY_ERR_INVALID_ARG};

    /// 流水容量（最长用例 42 拍）——越界或脚本耗尽一律 mock 自身 panic，
    /// 不给「决策核多发」留静默截断的面。
    const LOG_CAP: usize = 64;
    /// 任意句柄值：mock 不看句柄，只透传。
    const H: Handle = 7;

    /// 脚本化 mock：`send` 按脚本逐拍返码并记录片长；`wait_writable` 记
    /// 次数与 deadline；`now` 每次读数后自增一拍。脚本自有拷入（定长
    /// 数组——用例可在运行期拼脚本）。
    struct Mock {
        script: [Status; LOG_CAP],
        slen: usize,
        /// 已发起的 send 次数（= 已消费的脚本下标）。
        sends: usize,
        /// 每次 send 的片长流水（未用槽 = `usize::MAX` 哨兵）。
        lens: [usize; LOG_CAP],
        /// `wait_writable` 调用次数。
        waits: usize,
        /// 最近一次 `now()` 读数 / 紧随其后的 wait deadline（判步长）。
        last_now: u64,
        last_deadline: u64,
        /// 时钟：`now()` 先给读数再按 `step` 自增（默认 1ns——多数用例只看
        /// 拍数；要验「按经过时长设帽」的回归时把步长调成真实轮询步长）。
        clock: u64,
        /// 每次 `now()` 读数后时钟前进的纳秒数。
        step: u64,
        /// `wait_writable` 的返回值（命中/到点）——决策核不得以它为判据。
        wait_hit: bool,
    }

    impl Mock {
        fn new(script: &[Status]) -> Self {
            assert!(script.len() <= LOG_CAP, "mock: 脚本超流水容量");
            let mut s = [0; LOG_CAP];
            s[..script.len()].copy_from_slice(script);
            Mock {
                script: s,
                slen: script.len(),
                sends: 0,
                lens: [usize::MAX; LOG_CAP],
                waits: 0,
                last_now: 0,
                last_deadline: 0,
                clock: 1,
                step: 1,
                wait_hit: false,
            }
        }

        /// 零长（EOF）片的发起次数。
        fn zero_sends(&self) -> usize {
            self.lens.iter().filter(|&&n| n == 0).count()
        }

        /// send 次数与片长流水一并比对。
        fn expect_lens(&self, want: &[usize]) {
            assert_eq!(self.sends, want.len(), "send 次数");
            assert_eq!(&self.lens[..want.len()], want, "片长流水");
        }
    }

    impl FeedIo for Mock {
        fn send(&mut self, _h: Handle, chunk: &[u8]) -> Status {
            let i = self.sends;
            assert!(i < LOG_CAP, "mock: 流水越界——决策核多发");
            self.lens[i] = chunk.len();
            self.sends += 1;
            if i >= self.slen {
                panic!("mock: 脚本耗尽于第 {} 次 send——决策核多发", i + 1);
            }
            self.script[i]
        }
        fn wait_writable(&mut self, _h: Handle, deadline: u64) -> bool {
            self.waits += 1;
            self.last_deadline = deadline;
            self.wait_hit
        }
        fn now(&mut self) -> u64 {
            self.last_now = self.clock;
            self.clock = self.clock.wrapping_add(self.step);
            self.last_now
        }
    }

    /// 守住的性质：中段遇 PeerGone 即停——DEAD 那一拍之后零次 send，EOF
    /// 不发。破坏方式 = PeerGone 臂落进循环续发、或 `feed_all` 在失败片后
    /// 仍推进并补发 EOF（上一轮遗留的「失败片后 off 推进 + EOF 二次赋值」
    /// 形态）——`sends` 多于 DEAD 拍 +1 或 `zero_sends` 变 1，本断言先红。
    #[test]
    fn peer_gone_midstream_stops_and_skips_eof() {
        // 972B = 6 片（5×192 + 12）：第 4 片先 BUSY、到点重发撞 DEAD——第 5/6
        // 片与 EOF 都不该再发。
        let data = [0x42u8; 972];
        let mut m = Mock::new(&[0, 0, 0, BERRY_ERR_BUSY, BERRY_ERR_BAD_STATE]);
        assert_eq!(feed_all(&mut m, H, &data), FeedStep::PeerGone);
        m.expect_lens(&[192, 192, 192, 192, 192]);
        assert_eq!(m.zero_sends(), 0, "EOF 不得发出");
        assert_eq!(m.waits, 1);
    }

    /// 守住的性质：全程成功时 EOF 恰在末尾发**一次**（含空数据——子的
    /// read 面靠零长消息收 EOF 约定）。破坏方式 = `feed_all` 多发/漏发
    /// EOF，或空数据时跳过 EOF——`zero_sends` 不为 1 或末拍非零，本断言
    /// 先红。
    #[test]
    fn all_queued_sends_eof_exactly_once_at_tail() {
        // 500B = 192 + 192 + 116，三片后恰一次 EOF。
        let data = [0x5au8; 500];
        let mut m = Mock::new(&[0, 0, 0, 0]);
        assert_eq!(feed_all(&mut m, H, &data), FeedStep::Fed);
        m.expect_lens(&[192, 192, 116, 0]);
        assert_eq!(m.zero_sends(), 1);
        assert_eq!(m.waits, 0, "全程 0 不该等待");

        // 空数据：零数据片，仍恰一次 EOF。
        let mut e = Mock::new(&[0]);
        assert_eq!(feed_all(&mut e, H, &[]), FeedStep::Fed);
        e.expect_lens(&[0]);
        assert_eq!(e.zero_sends(), 1);
    }

    /// 守住的性质：非 BUSY 非 DEAD 的错码必须上报 Trap（guest 侧自陷），
    /// 不得当成已入队、也不得静默停。破坏方式 = 通配臂改成 Fed 或
    /// PeerGone——链断被吞成假成功/假「对端已走」，本断言先红。
    #[test]
    fn non_busy_non_dead_is_trap() {
        for code in [BERRY_ERR_INVALID_ARG, -9, -13, 1] {
            let data = [1u8; 10];
            let mut m = Mock::new(&[code]);
            assert_eq!(feed_all(&mut m, H, &data), FeedStep::Trap(code));
            m.expect_lens(&[10]);
            assert_eq!(m.zero_sends(), 0, "Trap 后 EOF 不发");
            assert_eq!(m.waits, 0, "Trap 不等待");
        }
    }

    /// 守住的性质：BUSY 之后到点重发撞 DEAD 仍判 PeerGone（不是 Trap、
    /// 不是续等），且单次等待是 ~250ms 短步长。破坏方式 = 等待改回 10s
    /// 单臂（`last_deadline - last_now` 变大——对端在等待中死掉要干等满
    /// 一个 deadline），或 BUSY 臂后不回头重发；wait 命中/到点两形同判
    /// （以 wait 返回值为判据的写法会在其中一形出错），本断言先红。
    #[test]
    fn busy_then_timeout_then_dead_is_peer_gone() {
        let data = [0u8; 192];
        for hit in [false, true] {
            let mut m = Mock::new(&[BERRY_ERR_BUSY, BERRY_ERR_BAD_STATE]);
            m.wait_hit = hit;
            assert_eq!(feed_all(&mut m, H, &data), FeedStep::PeerGone);
            m.expect_lens(&[192, 192]);
            assert_eq!(m.waits, 1);
            assert_eq!(m.zero_sends(), 0);
            assert_eq!(m.last_deadline, m.last_now + FEED_POLL_NS);
        }
    }

    /// 守住的性质：BUSY 可以持续任意多拍而不设总帽——慢读者不该被超时
    /// （40 拍 × 250ms = 10s：旧单臂 10s 的写法下此刻还睡在第一觉里，
    /// 根本没有重验机会）。破坏方式 = 给步进加总时长或重试次数帽（返
    /// Trap/PeerGone）——连续 BUSY 被误判，本断言先红。
    #[test]
    fn busy_is_uncapped_slow_reader_is_not_timed_out() {
        // 数据片：40 拍 BUSY 后第 41 拍入队；随后 EOF 片一拍入队（脚本共 42 拍）。
        let mut script = [0; 42];
        for s in &mut script[..40] {
            *s = BERRY_ERR_BUSY;
        }
        let data = [0u8; 192];
        let mut m = Mock::new(&script);
        // 时钟按真实轮询步长走：40 次等待 = 10 秒「墙钟」——给步进加总时长
        // 帽（旧单臂 10s 的等价物）的回归在此红，而不是因为 mock 时钟几乎
        // 不走而恒绿。
        m.step = FEED_POLL_NS;
        assert_eq!(feed_all(&mut m, H, &data), FeedStep::Fed);
        let mut lens = [192; 42];
        lens[41] = 0;
        m.expect_lens(&lens);
        assert_eq!(m.waits, 40);
        assert_eq!(m.last_deadline, m.last_now + FEED_POLL_NS);
    }

    /// 守住的性质：分片几何 = 逐片 192B、末片取余、EOF 零长——喂给
    /// 「起来即退不读 stdin」的子进程时要超过 8×192B 才会撞满队
    /// （svcmgr `FEEDDEAD ok` 臂的夹具前提）。破坏方式 = 改动
    /// `FEED_CHUNK` 或 `split_at` 的取余写法（截片/丢尾字节），本断言先红。
    #[test]
    fn chunk_geometry_is_192_with_tail_remainder_then_eof() {
        assert_eq!(FEED_CHUNK, 192);
        let big = [0u8; 1728]; // 恰 9 片
        let mut m = Mock::new(&[0; 10]);
        assert_eq!(feed_all(&mut m, H, &big), FeedStep::Fed);
        m.expect_lens(&[192, 192, 192, 192, 192, 192, 192, 192, 192, 0]);

        let odd = [0u8; 193]; // 192 + 1
        let mut m = Mock::new(&[0, 0, 0]);
        assert_eq!(feed_all(&mut m, H, &odd), FeedStep::Fed);
        m.expect_lens(&[192, 1, 0]);
    }

    /// 守住的性质：EOF 那一拍本身撞 DEAD 也判 PeerGone（数据片已全入队，
    /// 但 EOF 未投出——不得报 Fed 假成功）。破坏方式 = EOF 步进的结果被
    /// 丢弃（写死返 Fed），本断言先红。
    #[test]
    fn dead_on_eof_chunk_is_peer_gone() {
        let data = [0u8; 192];
        let mut m = Mock::new(&[0, BERRY_ERR_BAD_STATE]);
        assert_eq!(feed_all(&mut m, H, &data), FeedStep::PeerGone);
        m.expect_lens(&[192, 0]);
    }

    /// 守住的性质：deadline 用饱和加——时钟野值不该让等待面变成算术溢出
    /// （no_std 下 panic = 静默击杀）。破坏方式 = 改回裸 `+`（release 档
    /// 回卷成过去的时刻 = 等待立即到点的忙轮询；debug 档直接 panic），
    /// 本断言先红。
    #[test]
    fn clock_saturation_does_not_wrap_deadline() {
        let data = [0u8; 192];
        // 数据片：BUSY 一拍后入队；EOF 片：一拍入队。
        let mut m = Mock::new(&[BERRY_ERR_BUSY, 0, 0]);
        m.clock = u64::MAX;
        assert_eq!(feed_all(&mut m, H, &data), FeedStep::Fed);
        m.expect_lens(&[192, 192, 0]);
        assert_eq!(m.waits, 1);
        assert_eq!(m.last_now, u64::MAX);
        assert_eq!(m.last_deadline, u64::MAX);
    }

    /// 守住的性质：步长常量钉在 ~250ms 量级（发现 DEAD 的延迟上界；太大
    /// = svcmgr `FEEDDEAD ok` 臂退回秒级）。破坏方式 = 调回 10s 量级或调
    /// 成 0（0 = 忙轮询，雷 2），本断言先红。
    #[test]
    fn poll_step_is_quarter_second() {
        assert_eq!(FEED_POLL_NS, 250_000_000);
    }

    // —— 开机角色授予决策核（开机双模式契约 §6.2、任务书 V1）——

    /// 守住的性质：`boot_role=false`（缺省）不发系统调用、回执 `None`——
    /// 既有 40 处构造点的现行为零漂。破坏方式 = 无条件调 grant（或把缺省
    /// 判反），本断言先红。
    #[test]
    fn boot_role_not_requested_issues_no_syscall() {
        let mut calls = 0usize;
        let r = grant_boot_role(false, H, |_h, _id, _arg| {
            calls += 1;
            0
        });
        assert_eq!(r, None);
        assert_eq!(calls, 0, "未请求角色不得发 boot_event");
    }

    /// 守住的性质：`boot_role=true` 恰调一次，实参 = (目标 Process 句柄, 0, 0)
    /// ——0x43 授予臂的字面形（首参非 0、id == 0）；返回码原样透传（0 = 已授予）。
    #[test]
    fn boot_role_requested_calls_grant_once_with_hp_zero_zero() {
        // no_std：定长流水代替 Vec（一次调用恰一行）。
        let mut seen = [(0 as Handle, 0u32, 0u32); 4];
        let mut calls = 0usize;
        let r = grant_boot_role(true, 0x1234, |h, id, arg| {
            seen[calls] = (h, id, arg);
            calls += 1;
            0
        });
        assert_eq!(r, Some(0));
        assert_eq!(calls, 1, "授予臂恰调一次");
        assert_eq!(seen[0], (0x1234, 0, 0));
    }

    /// 守住的性质：授予被拒（-EACCES = 13 的负值、老内核 -ENOSYS = -38）与
    /// 其它非零码都原样包进 `Some`——不 panic、不改写为 0（调用方要能分诊
    /// 「已授予」与「未授予」；投递面届时 -EACCES 由各投递点按契约忽略）。
    #[test]
    fn boot_role_grant_failure_is_passed_through_not_fatal() {
        for st in [-13i32, -38, -22, 7] {
            let r = grant_boot_role(true, 9, |_h, _id, _arg| st);
            assert_eq!(r, Some(st), "码 {st} 须原样透传");
        }
    }

    #[test]
    fn requested_mask_is_all_or_nothing_before_start() {
        let mask = [1, 2, u64::MAX, 0];
        for failed in 0..4 {
            for error in [-13, -38, 1] {
                let mut calls = 0;
                let mut closed = [0; 2];
                let mut count = 0;
                let result = restrict_fresh_child(11, 22, Some(mask), |h, op, word, reserved| {
                    assert_eq!((h, op, word, reserved), (11, calls as u32, mask[calls], 0));
                    calls += 1;
                    if op == failed { error } else { 0 }
                }, |h| {
                    closed[count] = h;
                    count += 1;
                    -9 // A close error must not prevent closing the other handle.
                });
                assert_eq!(result, Err(()));
                assert_eq!(calls, failed as usize + 1);
                assert_eq!(closed, [22, 11]);
            }
        }
    }

    #[test]
    fn successful_or_unrequested_mask_preserves_both_handles() {
        for mask in [None, Some(standard_app_syscall_mask())] {
            let mut calls = 0;
            let result = restrict_fresh_child(11, 22, mask, |h, op, word, reserved| {
                assert_eq!((h, op, word, reserved), (11, calls as u32, mask.unwrap()[calls], 0));
                calls += 1;
                0
            }, |_| panic!("unexpected close"));
            assert_eq!(result, Ok(()));
            assert_eq!(calls, if mask.is_some() { 4 } else { 0 });
        }
    }

    #[test]
    fn standard_app_syscall_mask_enforces_sandbox_boundary() {
        let mask = standard_app_syscall_mask();
        assert_eq!(SpawnOpts::sandbox_app().syscall_mask, Some(mask));
        for ok_nr in [
            0x01u8, 0x04, 0x11, 0x16, 0x33, 0x34, 0x44, 0x51, 0x52, 0x53, 0x61, 0x89,
        ] {
            assert!(syscall_allowed(&mask, ok_nr), "app syscall {ok_nr:#x} 应放行");
        }
        for denied_nr in [
            0x1Bu8, 0x21, 0x22, 0x23, 0x24, 0x31, 0x32, 0x3B, 0x3C, 0x43, 0x4A, 0x4B, 0x71, 0x72,
            0x73, 0x77, 0x78, 0x79, 0x81, 0x82, 0x83, 0x88, 0xC0,
        ] {
            assert!(!syscall_allowed(&mask, denied_nr), "高危 syscall {denied_nr:#x} 必须拦截");
        }
    }
}
