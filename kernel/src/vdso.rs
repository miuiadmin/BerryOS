//! vDSO 数据页——clock_read MONOTONIC vDSO 化的内核半（W3-Q106，03 号
//! syscall 分派审计机会三）。
//!
//! 一次完整 SVC 包络（入口 19 存 + KERN_LOCK 全对 + 尾三查 + 恢复 19 读）
//! 换两条本可在 EL0 执行的指令（`mrs cntvct_el0` + 页内参数乘除）——审计
//! 判词「整号消灭」。机制：boot 建**全局单页 VMO**（时钟头 boot 后恒定；
//! 另一缓存行只存一个可更新的动效预算原子字），每个用户 AS 装配期把同一 VMO
//! 以 `Perm::UserRo` 映到固定 [`VDSO_VA`]（布局与换算单源 =
//! `user/berry-vdsoface`，双消费 = 本模块 + berry-sys fast path）。
//!
//! 权衡裁决（为何全局共享一页而非 per-AS 拷贝）：
//! - 内容 boot 后恒定（freq 读 CNTFRQ 寄存器，复位后不变；无 REALTIME
//!   epoch——注入面语义仍归 syscall 回落，v2 seqlock 扩展预留 `seq` 域）；
//!   共享安全的依据是内核页防线——`sys_vmar_protect` 与 `sys_vmar_unmap`
//!   对与 `[VDSO_VA, VDSO_VA + VDSO_PAGE)` 相交的请求一律拒 -EINVAL
//!   （谓词单源 `berry_vdsoface::range_hits_vdso`，K6），用户改不了本页的
//!   映射权限、也解除不了映射；依据不是映射的只读位——只读位挡不住
//!   `vmar_protect` 改权，挡住它的是系统调用层的页防线；
//! - per-AS 拷贝 = 每进程一页帧 + 每页一份换算参数，零语义增益；
//! - 共享页的 mapcnt 记账天然成立（VMO 永生 = static 持有，Region 指针
//!   有效性依托「直构面生存期」政策——与 `UserProcess::_vmos` 同款论证，
//!   见 `vmar.rs` Region 注释三条政策）。
//!
//! EL0 直读 CNTVCT 的硬件门（CNTKCTL_EL1.EL0VCTEN=1）由 `timer::init`
//! 自 B-1 起显式打开（bench1 计时面先例），本刀零新增系统寄存器面。

use crate::vmar::{Perm, Vmar, VmarError};
use crate::vmo::Vmo;
use berry_vdsoface::{VDSO_MAGIC, VDSO_OFF_FREQ, VDSO_OFF_SEQ, VDSO_PAGE, VDSO_VA};

/// 全局 vDSO 数据页 VMO（boot 一次建定，终生只读映射——static 持有即
/// 「永生」论证：Region 指针永不悬空，unmap 只减 mapcnt 不销毁对象）。
static mut VDSO_VMO: Option<Vmo> = None;

/// boot 期建页（syscall::install 后、ktest::run 与首个用户 AS 装配之前；
/// DAIF 屏蔽单线程窗——与 `sysver` 成像同款 boot 语境。CNTFRQ 快照是纯 MRS
/// 读，无 timer::init 依赖——boot 序详见 main.rs 调用点注）。
///
/// 页内容：magic + freq 快照 + seq=0；0x40 为预算字，余零。失败 = expect 炸响（boot 可信
/// 语境——一页帧都拿不到的机器没有继续的意义，`UserProcess::build` 同款
/// 裁决）。
pub fn init() {
    let freq = berry_hal_aarch64::timer::cntfrq();
    VDSO_FREQ.store(freq, core::sync::atomic::Ordering::Relaxed);
    let mut vmo = Vmo::create(VDSO_PAGE).expect("vdso: 建 VMO（boot 可信语境）");
    vmo.commit_global(0, VDSO_PAGE).expect("vdso: commit");
    // Wave 2H：新提交 VMO 页已硬件零初始化，只需直写 24B 页头，省去 4 KiB 栈帧与全页拷贝。
    const HDR_LEN: usize = VDSO_OFF_SEQ + 8;
    let mut hdr = [0u8; HDR_LEN];
    hdr[..8].copy_from_slice(&VDSO_MAGIC.to_le_bytes());
    hdr[VDSO_OFF_FREQ..VDSO_OFF_FREQ + 8].copy_from_slice(&freq.to_le_bytes());
    hdr[VDSO_OFF_SEQ..VDSO_OFF_SEQ + 8].copy_from_slice(&0u64.to_le_bytes());
    vmo.write(0, &hdr).expect("vdso: 填页");
    // SAFETY: 页已提交且由全局 VMO 永久持有，KVA 为线性映射，独立字天然
    // 对齐。此后仅以 AtomicU32 访问此字，映射和记账只动页表和 ledger。
    let kva = berry_mm::va::phys_to_virt(vmo.page_pa(0).expect("vdso: 已提交页"));
    let addr = kva + berry_vdsoface::VDSO_OFF_MOTION;
    unsafe { VDSO_VMO = Some(vmo) };
    let slot = unsafe { &*(addr as *const core::sync::atomic::AtomicU32) };
    berry_sched::tier::install_motion_slot(slot);
}

/// 页里频率快照的内核侧镜像（[`init`] 写定）——ktest 取频口样本对拍 `timer::cntfrq`
/// 用：快照成像必须晚于取频解析，补值靴上两者才相等。
static VDSO_FREQ: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);

/// vDSO 页频率快照的读口（见 [`VDSO_FREQ`]）。
pub fn freq_snapshot() -> u64 {
    VDSO_FREQ.load(core::sync::atomic::Ordering::Relaxed)
}

/// 把 vDSO 页映进给定 root Vmar 的固定 [`VDSO_VA`]（每 AS 装配期调用）。
/// 建中间表的帧经第 5 层 `ALLOC_LOCK` 取（`Vmar::map_global`）；boot 装配
/// 与运行期 `sys_process_create` 都走本函数，不再暴露裸帧源入口。
///
/// `init` 前调（boot 序错）= panic 炸响——装配路径在 boot 尾，早于它说明
/// 调用序破约，loud not silent。
///
/// **共享 VMO 的记账串行化（锁契约，非新锁）**：`Vmar::map_global` 成功尾
/// 回调 `vmo.track_map` = `PageLedger::track_map` 非原子 slot read-modify-write，
/// 而本 VMO 全局唯一、跨 AS 共享——`pt_lock` 按 asid 取键**对本 VMO 不构成
/// 互斥**。串行化来自调用语境的 KERN_LOCK：SVC 路 `sys_process_create` 为
/// `SVC_CLASS_ALL`（KL 全程在身，本函数调用点之前 handler 内无放锁/睡眠点）；boot/ktest
/// 路 `UserProcess::build` 在 DAIF 屏蔽单线程窗（`smp_bringup`/`par_enable`
/// 之前）。[`map_into_impl`] 以
/// `par_enabled() ⇒ kl_held()` 门把该契约钉成运行期断言：SMP 后若有人新增
/// 无 KL 语境的装配路径，此处 loud 而非静默丢 mapcnt（丢增 = `Vmo::Drop`
/// 悬空 PTE 防线失守——本 VMO 永生 static 不受销毁面影响，但 ledger 计数
/// 本身是 UB 面）。门形 = `ht_drain_flush` 同款 `kl_held()`
/// 官方重入判据（`Vmar::Drop` 现走 `TableIrqSaveGuard`，同一判据的守卫形）；ktest/boot 直构窗 KL 未持属合法语境——单核 DAIF 屏蔽，
/// 不要求持 KL，故只断言「SMP 参与门开后必有 KL」而非无条件持锁）。
pub fn map_into_global(vmar: &mut Vmar) -> Result<(), VmarError> {
    map_into_impl(vmar, |vmar, vmo| {
        vmar.map_global(vmo, VDSO_VA, 0, VDSO_PAGE, Perm::UserRo)
    })
}

/// `map_into_global` 的共用实现：取全局 vDSO VMO 的独占借用，交给
/// `Vmar::map_global` 装配。头注的记账串行化契约在这里钉成运行期断言。
fn map_into_impl(
    vmar: &mut Vmar,
    map: impl FnOnce(&mut Vmar, &mut Vmo) -> Result<usize, VmarError>,
) -> Result<(), VmarError> {
    // 契约断言：并行参与门（par_enabled）开后，共享 VMO 记账写必须落在
    // KL 窗内；门关（boot/ktest 单线程屏蔽窗）零要求。debug 构建生效，
    // release 零成本。
    debug_assert!(
        !berry_hal_aarch64::smp::par_enabled() || berry_hal_aarch64::kern_lock::kl_held(),
        "vdso: map_into_global 跨 AS 共享 VMO 记账须在 KERN_LOCK 窗内"
    );
    // `&raw mut`：取静态裸指针而非 `as_mut()`——避开 `static_mut_refs`
    // 告警（arch mmu.rs `build_boot_pt` 同款）；可变引用只在下方 map 调用
    // 窗内物化（KL 窗内唯一写者，见 `map_into` 头注锁契约）。两步物化：先对
    // `Option<Vmo>` 本体取 &mut（判 Some），再取内层 Vmo——不裸 cast
    // （`Option<Vmo>` 判别位布局非契约）。
    // SAFETY: init 后恒 Some；写者唯一（KL 窗 / 单线程屏蔽窗）。`&raw mut`
    // 取 Option 本体裸指针，`as_mut` 物化 `&mut Option<Vmo>`（单写者）。
    let slot = unsafe { (&raw mut VDSO_VMO).as_mut() }
        .expect("vdso: init 前装配 AS（boot 序错）");
    let vmo = slot.as_mut().expect("vdso: VDSO_VMO 在 init 后被置 None（不可达）");
    map(vmar, vmo).map(|_| ())
}
