//! berry-hal-x86_64 —— x86_64 调度 HAL 面（P7-x5/x6 起；P7-x7 自 x86 内核 bin
//! 的 `sched_hal` 模块迁出成独立 crate，host 可测）。
//!
//! 定位：`berry-sched` 按目标重命名依赖 `hal` 的 **x86_64 臂**
//!（`[target.'cfg(target_arch = "x86_64")'.dependencies] hal = { package =
//! "berry-hal-x86_64" }`）。aarch64 臂仍是 `berry-hal-aarch64`。本 crate 目前
//! 边界单一入口 + IRQ 帧尾形状 + idle/PSCI 能力面；其余面（时钟/切换/IRQ/IPI/控制台）按
//! `.agents/notes/hal-face-inventory.md` 施工图逐组补齐。
//!
//! 范围盒（ADR #41 v1 不进 SMP/ACPI/APIC）：
//! - 在线位图默认 `{CPU0}`：`online_cpu_mask == schedulable_cpu_mask ==
//!   reap_target_cpu_mask == 1`；`nr_cpus == 1`；`cpu_id == 0`。APIC/SMP
//!   bring-up 后由 `set_topology_hook` 提供运行期稀疏在线位图与本核编号。
//! - 生命周期接口与 aarch64 HAL **同形同名**：`cpu_phase` / `cpu_phase_epoch`
//!   / `begin_cpu_offline` / `mark_cpu_quiesced` / `finish_cpu_offline` /
//!   `republish_cpu_online`。无 topology hook 时是单核语义：CPU0 恒 Online 且不可下线、
//!   其余核号恒 Offline；注册hook后在线副核先读作 Online，CPU0 继续保留现有
//!   Draining/Quiesced fixture；per-CPU phase/epoch、有效在线掩码与独立park槽已落地，
//!   真实APIC/ACPI热插拔迁移与设备上线动作留给SMP刀。
//! - tick 边界：[`on_tick_boundary`] 是 PIT IRQ0 进入调度面的**唯一**入口
//!   （现只计数 + 记帧尾；接共享 scheduler 时替换此函数体为调
//!   `berry_sched::scheduler_tick_entry_bare()`，PIC handler 不再直接依赖
//!   任何架构 HAL）。
//! - `par_enabled()` 在无 topology hook 时恒 false；hook 返回多于一枚在线核后为 true，
//!   供 scheduler 的跨核唤醒门消费。
//! - `psci` 同形能力面：x86 显式报告无 PSCI，并让共享 idle 逻辑落到 `hlt`；不会把
//!   ARM power-state 编码伪装成 x86 电源调用。
//!
//! 纯 Rust、零依赖：全部状态是本 crate 静态面，host 测试直接钉板；x86 内核
//! bin 经 `use berry_hal_x86_64 as sched_hal;` 消费，boot 冒烟以
//! [`selfcheck_ok`] 作 `SCHEDHAL ok` 的状态谓词（非竞速）。

#![cfg_attr(not(test), no_std)]

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// 生命周期 / 拓扑面——与 aarch64 `hal::smp` **同模块名同符号名**（berry-sched
/// 经 `hal::smp::*` 消费；根再导出一份供 x86 内核 bin 的 `sched_hal::` 路径）。
pub mod smp {
    use core::sync::atomic::{AtomicU8, AtomicU32, AtomicU64, Ordering};

    /// CPU 生命周期阶段（与 aarch64 `CpuPhase` 同值同序：Online=0 / Draining=1 /
    /// Quiesced=2 / Offline=3）。
    #[repr(u8)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum CpuPhase {
        Online = 0,
        Draining = 1,
        Quiesced = 2,
        Offline = 3,
    }

    /// 位图口径上限（u32 位图；aarch64 同名 `MAX_CPUS_V2`——此处主名取无版本
    /// 后缀的 `MAX_CPUS`，再以同值别名 `MAX_CPUS_V2` 对齐 berry-sched 的
    /// `hal::smp::MAX_CPUS_V2` 路径）。
    pub const MAX_CPUS: usize = 32;
    /// aarch64 同名别名（同值 32）。
    pub const MAX_CPUS_V2: usize = MAX_CPUS;

    /// 单核 v1 在线位图：无 topology hook 时只有 CPU0。
    pub const MASK_CPU0: u32 = 1;

    /// x86 v1 的运行期拓扑快照。`online_mask` 允许稀疏 CPU ID；`cpu_id` 是本次调用核。
    /// 默认值恰为单核 CPU0，APIC/SMP bring-up 后由设备层注册 hook。
    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct CpuTopology {
        pub online_mask: u32,
        pub cpu_id: usize,
    }
    impl CpuTopology {
        pub const fn single_core() -> Self {
            Self { online_mask: MASK_CPU0, cpu_id: 0 }
        }
    }
    /// 运行期 topology 读取钩子（APIC/ACPI/固件层提供；无hook=单核回退）。
    pub type TopologyHook = fn() -> CpuTopology;
    static TOPOLOGY_HOOK: AtomicU64 = AtomicU64::new(0);

    /// 登记/清除运行期 topology hook。设备初始化完成后登记；热插拔层只更新
    /// hook 的快照，不改 scheduler 的 `hal::smp` ABI。
    pub fn set_topology_hook(hook: Option<TopologyHook>) {
        // 拓扑重注册可能改变在线集合；旧设备画像的 DVFS pending 值不能
        // 跨越这个边界复用到恢复后的 APIC 槽。
        TOPOLOGY_HOOK.store(0, Ordering::Release);
        clear_perf_overlays();
        TOPOLOGY_HOOK.store(hook.map_or(0, |f| f as usize as u64), Ordering::Release);
    }

    /// 读取并规范化 topology：空mask回CPU0；cpu_id越界/离线时落到最低在线位。
    #[inline]
    pub fn topology() -> CpuTopology {
        let addr = TOPOLOGY_HOOK.load(Ordering::Acquire) as usize;
        let mut t = if addr == 0 {
            CpuTopology::single_core()
        } else {
            // SAFETY: 槽只由 set_topology_hook 写入真实 `fn() -> CpuTopology` 地址。
            let hook: TopologyHook = unsafe { core::mem::transmute::<usize, TopologyHook>(addr) };
            hook()
        };
        if t.online_mask == 0 {
            t.online_mask = MASK_CPU0;
        }
        if t.cpu_id >= 32 || (t.online_mask & (1u32 << t.cpu_id)) == 0 {
            t.cpu_id = t.online_mask.trailing_zeros() as usize;
        }
        t
    }

    /// Per-CPU phase/epoch 表：默认每一槽 Online/0，实际是否“在线”由
    /// topology hook 的 raw mask 与 FORCED_OFFLINE 覆盖共同决定。
    static CPU_PHASE: [AtomicU8; MAX_CPUS] =
        [const { AtomicU8::new(CpuPhase::Online as u8) }; MAX_CPUS];
    static CPU_PHASE_EPOCH: [AtomicU64; MAX_CPUS] =
        [const { AtomicU64::new(0) }; MAX_CPUS];
    /// 生命周期完成下线后的覆盖位。设备 topology 仍报告该 APIC ID 时，
    /// 这里确保 scheduler 先把它从有效在线集排除；republish 清除此位。
    static FORCED_OFFLINE: AtomicU32 = AtomicU32::new(0);

    #[inline]
    fn raw_online_mask() -> u32 {
        topology().online_mask
    }
    /// 诊断读面：FORCED_OFFLINE 覆盖位与 topology() 原始返回（抓"静态掩码 0x3 而有效掩码 0x1"）。
    /// 诊断读面：TOPOLOGY_HOOK 原始槽值（抓"钩子被清零"的写者时序）。
    pub fn topology_hook_raw() -> u64 {
        TOPOLOGY_HOOK.load(Ordering::Acquire)
    }
    pub fn topology_hook_addr() -> usize {
        core::ptr::addr_of!(TOPOLOGY_HOOK) as usize
    }
    pub fn diag_online_masks() -> (u32, u32, u32) {
        let t = topology();
        (FORCED_OFFLINE.load(Ordering::Acquire), t.online_mask, (TOPOLOGY_HOOK.load(Ordering::Acquire) != 0) as u32 * 1000 + t.cpu_id as u32)
    }

    #[inline]
    fn effective_online_mask() -> u32 {
        raw_online_mask() & !FORCED_OFFLINE.load(Ordering::Acquire)
    }

    #[inline]
    fn phase_load(cpu: usize) -> CpuPhase {
        if cpu >= MAX_CPUS {
            return CpuPhase::Offline;
        }
        match CPU_PHASE[cpu].load(Ordering::Acquire) {
            1 => CpuPhase::Draining,
            2 => CpuPhase::Quiesced,
            3 => CpuPhase::Offline,
            _ => CpuPhase::Online,
        }
    }

    #[inline]
    fn phase_store(cpu: usize, phase: CpuPhase) {
        // 遥测：非 BSP 的相位翻转打印（正常运行路径不会发生——AP 初值即 Online、无热插拔运行时），
        // 用来抓"AP 用户态探针入口 cpu1 已 Offline"这类异常的写者时序。
        if cpu != 0 {
            crate::uart_puts(b"X86 PHASE cpu=");
            crate::uart_put_dec(cpu as u64);
            crate::uart_puts(b" ->");
            crate::uart_put_dec(phase as u64);
            crate::uart_puts(b" vct=");
            crate::uart_put_dec(crate::timer::cntvct());
            crate::uart_puts(b"\n");
        }
        CPU_PHASE[cpu].store(phase as u8, Ordering::Release);
    }

    #[inline]
    fn phase_epoch_bump(cpu: usize) -> u64 {
        CPU_PHASE_EPOCH[cpu].fetch_add(1, Ordering::AcqRel).wrapping_add(1)
    }

    #[inline]
    pub fn cpu_phase_epoch(cpu: usize) -> u64 {
        if cpu >= MAX_CPUS {
            0
        } else {
            CPU_PHASE_EPOCH[cpu].load(Ordering::Acquire)
        }
    }

    #[inline]
    pub fn cpu_phase(cpu: usize) -> CpuPhase {
        if cpu >= MAX_CPUS || (raw_online_mask() & (1u32 << cpu)) == 0
            || (FORCED_OFFLINE.load(Ordering::Acquire) & (1u32 << cpu)) != 0
        {
            CpuPhase::Offline
        } else {
            phase_load(cpu)
        }
    }

    /// 只返回可接收新任务的核（严格 Online 阶段）。
    #[inline]
    pub fn schedulable_cpu_mask() -> u32 {
        let mut raw = effective_online_mask();
        let mut out = 0u32;
        while raw != 0 {
            let cpu = raw.trailing_zeros() as usize;
            raw &= raw - 1;
            if cpu < MAX_CPUS && phase_load(cpu) == CpuPhase::Online {
                out |= 1u32 << cpu;
            }
        }
        out
    }

    /// REAPQ/延杀可用目标：Draining 仍可排水，Quiesced/Offline 不再接收。
    #[inline]
    pub fn reap_target_cpu_mask() -> u32 {
        let mut raw = effective_online_mask();
        let mut out = 0u32;
        while raw != 0 {
            let cpu = raw.trailing_zeros() as usize;
            raw &= raw - 1;
            if cpu < MAX_CPUS {
                match phase_load(cpu) {
                    CpuPhase::Online | CpuPhase::Draining => out |= 1u32 << cpu,
                    CpuPhase::Quiesced | CpuPhase::Offline => {}
                }
            }
        }
        out
    }

    /// 原始 topology 过滤后的有效在线位图；阶段分级由 schedulable/reap_target 消费。
    #[inline]
    pub fn online_cpu_mask() -> u32 {
        effective_online_mask()
    }

    #[inline]
    pub fn nr_cpus() -> usize {
        effective_online_mask().count_ones() as usize
    }

    #[inline]
    pub fn cpu_id() -> usize {
        topology().cpu_id
    }

    #[inline]
    pub fn par_enabled() -> bool {
        effective_online_mask().count_ones() > 1
    }

    /// 架构声明：`pinned==0` 的 boot 直构用户任务是否可被放置路由到副核。
    /// 默认 false（律②钉 CPU0，与 aarch64 同形）；设备层在每核 TSS/syscall
    /// MSR+SCE/用户 CR3 下 LAPIC 映射/TLB 击落全部就位、并经显式用户态 AP
    /// 闭环验证后置 true。
    static USER_AP_CAPABLE: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
    pub fn set_user_ap_capable(on: bool) {
        USER_AP_CAPABLE.store(on, Ordering::Release);
    }
    #[inline]
    pub fn user_ap_capable() -> bool {
        USER_AP_CAPABLE.load(Ordering::Acquire)
    }

    /// Dense CPU mask with a defined 32-core boundary. Values above the HAL
    /// bitmap width saturate instead of relying on target-specific shift rules.
    #[inline]
    pub const fn cpu_mask_for_count(n: usize) -> u32 {
        if n == 0 { 0 } else if n >= MAX_CPUS { u32::MAX } else { (1u32 << n) - 1 }
    }

    /// 测试/控制面：推进 CPU0 代际计数一次，返回新值；与 AArch64 的 per-CPU
    /// epoch 表同形，旧 x86 ktest 仍以 CPU0 为当前控制核。生产热插拔路径使用
    /// 各核自己的 phase_epoch_bump。
    pub fn note_phase_epoch_bump_kt() -> u64 {
        phase_epoch_bump(0)
    }

    /// 请求下线：只排除新放置，不声称已完成迁移/排空。
    #[inline]
    pub fn begin_cpu_offline(cpu: usize) -> bool {
        if cpu == 0 || cpu >= MAX_CPUS || (effective_online_mask() & (1u32 << cpu)) == 0 {
            return false;
        }
        if CPU_PHASE[cpu]
            .compare_exchange(
                CpuPhase::Online as u8,
                CpuPhase::Draining as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            phase_epoch_bump(cpu);
            true
        } else {
            false
        }
    }

    /// owner 完成 RQ/DEPARTED/REAPQ 排空后的阶段推进；本函数不执行迁移。
    #[inline]
    pub fn mark_cpu_quiesced(cpu: usize) -> bool {
        if cpu == 0 || cpu >= MAX_CPUS || (effective_online_mask() & (1u32 << cpu)) == 0 {
            return false;
        }
        if CPU_PHASE[cpu]
            .compare_exchange(
                CpuPhase::Draining as u8,
                CpuPhase::Quiesced as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            phase_epoch_bump(cpu);
            true
        } else {
            false
        }
    }

    /// 完成下线：仅允许 Quiesced 核清除有效在线位；raw topology 可稍后才移除。
    #[inline]
    pub fn finish_cpu_offline(cpu: usize) -> bool {
        if cpu == 0 || cpu >= MAX_CPUS || (effective_online_mask() & (1u32 << cpu)) == 0 {
            return false;
        }
        if CPU_PHASE[cpu]
            .compare_exchange(
                CpuPhase::Quiesced as u8,
                CpuPhase::Offline as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            phase_epoch_bump(cpu);
            FORCED_OFFLINE.fetch_or(1u32 << cpu, Ordering::AcqRel);
            clear_perf_overlay_cpu(cpu);
            true
        } else {
            false
        }
    }

    /// 将已完成下线的核重新发布为 Online；要求设备 topology 仍包含该核。
    #[inline]
    pub fn republish_cpu_online(cpu: usize) -> bool {
        if cpu == 0 || cpu >= MAX_CPUS || (raw_online_mask() & (1u32 << cpu)) == 0 {
            return false;
        }
        if CPU_PHASE[cpu]
            .compare_exchange(
                CpuPhase::Offline as u8,
                CpuPhase::Online as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .is_ok()
        {
            phase_epoch_bump(cpu);
            FORCED_OFFLINE.fetch_and(!(1u32 << cpu), Ordering::AcqRel);
            clear_perf_overlay_cpu(cpu);
            true
        } else {
            false
        }
    }

    /// ktest fixture：强设任意**当前在线**核的 phase 并推进该核代际。
    /// 无 topology hook 时他核仍返回 Offline，保持旧单核样本。
    pub fn set_phase_kt(cpu: usize, phase: CpuPhase) -> CpuPhase {
        if cpu >= MAX_CPUS || (raw_online_mask() & (1u32 << cpu)) == 0 {
            return CpuPhase::Offline;
        }
        let old = phase_load(cpu);
        if old != phase {
            phase_store(cpu, phase);
            phase_epoch_bump(cpu);
            if phase == CpuPhase::Offline {
                FORCED_OFFLINE.fetch_or(1u32 << cpu, Ordering::AcqRel);
                clear_perf_overlay_cpu(cpu);
            } else {
                FORCED_OFFLINE.fetch_and(!(1u32 << cpu), Ordering::AcqRel);
            }
        }
        old
    }

    /// ktest fixture：对位 aarch64 的热插拔 ACK 样本，替换原子槽并返回旧值。
    pub fn cpu_current_set_raw_kt(cpu: usize, raw: u64) -> u64 {
        CURRENT_SLOTS.get(cpu).map_or(0, |slot| slot.swap(raw, Ordering::AcqRel))
    }

    /// 上线发布点：设备 topology 必须先包含该核；清理 forced-offline 并推进 phase epoch。
    #[inline]
    pub fn publish_cpu_online(cpu: usize) {
        if cpu >= MAX_CPUS || (raw_online_mask() & (1u32 << cpu)) == 0 {
            return;
        }
        if cpu == 0 && phase_load(0) == CpuPhase::Online {
            return;
        }
        phase_store(cpu, CpuPhase::Online);
        FORCED_OFFLINE.fetch_and(!(1u32 << cpu), Ordering::AcqRel);
        clear_perf_overlay_cpu(cpu);
        phase_epoch_bump(cpu);
    }

    // ---- per-CPU 槽（默认单核为一个槽；动态 topology 下按 cpu_id 选槽）----

    /// 本核 park ctx 槽指针（aarch64：`SMP_SEC_PARK_CTX[cpu_id()]`——切换原语
    /// 消费，block/exit 两 park 切点调用零改）。默认单核使用槽0；动态 topology
    /// 按规范化后的 cpu_id 选独立槽，避免副核 park 上下文互盖。
    pub fn sec_park_ctx() -> *mut crate::task::TaskContext {
        let cpu = cpu_id();
        let idx = if cpu < MAX_CPUS { cpu } else { 0 };
        unsafe { core::ptr::addr_of_mut!(PARK_CTX).cast::<crate::task::TaskContext>().add(idx) }
    }

    /// 每核 park 槽；TaskContext 为 Copy + const ZERO，静态初始化无分配。
    static mut PARK_CTX: [crate::task::TaskContext; MAX_CPUS] =
        [crate::task::TaskContext::ZERO; MAX_CPUS];

    /// 裸 u64 槽存储（无原子方法：调用方按 aarch64 同款 volatile 读写）。
    pub struct RawSlot(core::cell::UnsafeCell<u64>);
    // SAFETY: 槽的访问契约与 aarch64 SmpCpu 字段相同——本核独占写（单核结构上
    // 只有一个写者），读者只做对齐 u64 的 volatile 单字读。
    unsafe impl Sync for RawSlot {}
    impl RawSlot {
        const fn new() -> Self {
            Self(core::cell::UnsafeCell::new(0))
        }
        fn as_ptr(&self) -> *mut u64 {
            self.0.get()
        }
    }

    static CURRENT_SLOTS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];
    static LAST_VCT_SLOTS: [RawSlot; MAX_CPUS] = [const { RawSlot::new() }; MAX_CPUS];
    static PREEMPT_COUNT_SLOTS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

    #[inline]
    fn slot_index() -> usize {
        let cpu = cpu_id();
        if cpu < MAX_CPUS { cpu } else { 0 }
    }

    /// 本核 CURRENT 槽（aarch64：TPIDR_EL1 → `SmpCpu.current`）。
    #[inline]
    pub fn current_slot() -> Option<&'static AtomicU64> {
        CURRENT_SLOTS.get(slot_index())
    }

    /// 本核 LAST_VCT 槽（RR.tick 记账基准）。
    #[inline]
    pub fn last_vct_slot() -> Option<*mut u64> {
        Some(LAST_VCT_SLOTS[slot_index()].as_ptr())
    }

    /// 本核抢占禁用计数槽（原子面——sched 侧 fetch_add/sub）。
    #[inline]
    pub fn preempt_count_slot() -> Option<&'static AtomicU64> {
        Some(&PREEMPT_COUNT_SLOTS[slot_index()])
    }

    /// 指定核 CURRENT 原始指针快照（owner ACK 排空检查用）。
    #[inline]
    pub fn cpu_current_raw(cpu: usize) -> u64 {
        CURRENT_SLOTS.get(cpu).map_or(0, |slot| slot.load(Ordering::Acquire))
    }

    // ---- 容量 / 频率缩放 / 热压力表（per-CPU，默认同构；hook可注入异构画像）----

    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct CpuPerf {
        pub capacity: u32,
        pub thermal_pressure: u32,
        pub freq_scale: u32,
    }
    impl CpuPerf {
        pub const fn nominal() -> Self {
            Self { capacity: 1024, thermal_pressure: 0, freq_scale: 1024 }
        }
        pub const fn normalized(self) -> Self {
            let capacity = if self.capacity > 1024 { 1024 } else { self.capacity };
            let thermal_pressure = if self.thermal_pressure > 1024 { 1024 } else { self.thermal_pressure };
            let freq_scale = if self.freq_scale == 0 {
                1
            } else if self.freq_scale > 1024 {
                1024
            } else {
                self.freq_scale
            };
            Self { capacity, thermal_pressure, freq_scale }
        }
    }
    /// 运行期性能画像 hook：按逻辑 CPU 号（不是 APIC ID）返回核的能力、
    /// 热压和频率缩放；无hook时使用per-CPU原子表。
    pub type PerfHook = fn(cpu: u32) -> CpuPerf;
    static PERF_HOOK: AtomicU64 = AtomicU64::new(0);
    // 默认表也以一次完整读写为界，与 hook 覆盖层复用相同的字段布局。
    const NOMINAL: u64 = 1024 | (1024 << OVERLAY_FREQ_SHIFT);
    static BASELINE: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(NOMINAL) }; MAX_CPUS];

    /// PerfHook 是设备侧的基线采样，但调度器的 DVFS 写入仍需在 hook
    /// 存在时可见。每核一个 AtomicU64 同时保存三个 11-bit 字段、3 个
    /// valid 位和 28-bit 序列号；所有写入/确认都按完整字 CAS，避免读者
    /// 清掉交错到达的新写入。hook/拓扑/生命周期边界只增序失效，不复用旧值。
    const OVERLAY_FIELD_BITS: u32 = 11;
    const OVERLAY_FIELD_MASK: u64 = (1u64 << OVERLAY_FIELD_BITS) - 1;
    const OVERLAY_CAP_SHIFT: u32 = 0;
    const OVERLAY_THERMAL_SHIFT: u32 = OVERLAY_FIELD_BITS;
    const OVERLAY_FREQ_SHIFT: u32 = OVERLAY_FIELD_BITS * 2;
    const OVERLAY_VALID_SHIFT: u32 = OVERLAY_FIELD_BITS * 3;
    const OVERLAY_VALID_MASK: u64 = 0b111u64 << OVERLAY_VALID_SHIFT;
    const OVERLAY_SEQ_SHIFT: u32 = OVERLAY_VALID_SHIFT + 3;
    const OVERLAY_SEQ_MASK: u64 = (1u64 << (64 - OVERLAY_SEQ_SHIFT)) - 1;

    const OVERRIDE_CAPACITY: u8 = 1 << 0;
    const OVERRIDE_THERMAL: u8 = 1 << 1;
    const OVERRIDE_FREQ: u8 = 1 << 2;
    static PERF_OVERLAY: [AtomicU64; MAX_CPUS] =
        [const { AtomicU64::new(0) }; MAX_CPUS];

    #[inline]
    const fn overlay_shift(bit: u8) -> u32 {
        match bit {
            OVERRIDE_CAPACITY => OVERLAY_CAP_SHIFT,
            OVERRIDE_THERMAL => OVERLAY_THERMAL_SHIFT,
            OVERRIDE_FREQ => OVERLAY_FREQ_SHIFT,
            _ => 0,
        }
    }

    #[inline]
    const fn overlay_valid_mask(bit: u8) -> u64 {
        (bit as u64) << OVERLAY_VALID_SHIFT
    }

    #[inline]
    const fn overlay_next_seq(state: u64) -> u64 {
        ((state >> OVERLAY_SEQ_SHIFT).wrapping_add(1) & OVERLAY_SEQ_MASK) << OVERLAY_SEQ_SHIFT
    }

    #[inline]
    fn invalidate_perf_overlay_cpu(cpu: usize) {
        if cpu >= MAX_CPUS {
            return;
        }
        let slot = &PERF_OVERLAY[cpu];
        loop {
            let old = slot.load(Ordering::Acquire);
            let new = (old & !OVERLAY_VALID_MASK & !(OVERLAY_SEQ_MASK << OVERLAY_SEQ_SHIFT))
                | overlay_next_seq(old);
            if slot
                .compare_exchange_weak(old, new, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                break;
            }
        }
    }

    #[inline]
    fn clear_perf_overlay_cpu(cpu: usize) {
        invalidate_perf_overlay_cpu(cpu);
    }

    #[inline]
    fn clear_perf_overlays() {
        for cpu in 0..MAX_CPUS {
            invalidate_perf_overlay_cpu(cpu);
        }
    }

    /// 写一个字段并返回写入后的完整状态。序列号随每次写递增，供读者
    /// 在 hook 回调前后识别交错写；CAS 失败只重试，不覆盖后来的字段。
    #[inline]
    fn write_perf_overlay(cpu: usize, bit: u8, value: u32) -> u64 {
        let shift = overlay_shift(bit);
        write_fields(cpu, bit, OVERLAY_FIELD_MASK << shift, u64::from(value.min(1024)) << shift)
    }

    #[inline]
    fn write_fields(cpu: usize, bits: u8, mask: u64, values: u64) -> u64 {
        let dynamic = PERF_HOOK.load(Ordering::Acquire) != 0;
        let slot = if dynamic { &PERF_OVERLAY[cpu] } else { &BASELINE[cpu] };
        let valid = if dynamic { overlay_valid_mask(bits) } else { 0 };
        loop {
            let old = slot.load(Ordering::Acquire);
            let mut new = (old & !mask) | values | valid;
            if !dynamic && new == old { return old; }
            new = (new & !(OVERLAY_SEQ_MASK << OVERLAY_SEQ_SHIFT)) | overlay_next_seq(old);
            match slot.compare_exchange_weak(old, new, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return new,
                Err(_) => core::hint::spin_loop(),
            }
        }
    }

    /// 仅当 `expected` 仍是完整原值时清除一个字段。交错写入（即便写入
    /// 相同字段值）会改变序列号，使 CAS 失败，绝不误清新控制值。
    #[inline]
    fn ack_perf_overlay(cpu: usize, expected: u64, bits: u8) -> bool {
        let slot = &PERF_OVERLAY[cpu];
        let valid = overlay_valid_mask(bits);
        let new = (expected & !valid & !(OVERLAY_SEQ_MASK << OVERLAY_SEQ_SHIFT))
            | overlay_next_seq(expected);
        slot.compare_exchange(expected, new, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    pub fn set_perf_hook(hook: Option<PerfHook>) {
        // Hook 变更是设备重配置边界；先撤掉旧地址与 overlay，再发布新
        // hook，读者不会把上一套画像的 DVFS 控制值带进新采样源。
        PERF_HOOK.store(0, Ordering::Release);
        clear_perf_overlays();
        PERF_HOOK.store(hook.map_or(0, |f| f as usize as u64), Ordering::Release);
    }

    #[inline]
    fn perf_of(cpu: u32) -> CpuPerf {
        if cpu >= MAX_CPUS as u32 || (online_cpu_mask() & (1u32 << cpu)) == 0 {
            return CpuPerf { capacity: 0, thermal_pressure: 0, freq_scale: 1024 };
        }
        let idx = cpu as usize;
        // 先取 pending，再调用 hook；回调前后序列不同则本次只消费新快照，
        // 不做确认清除，下一次再以稳定原值 CAS 确认。
        let pending_before = PERF_OVERLAY[idx].load(Ordering::Acquire);
        let addr = PERF_HOOK.load(Ordering::Acquire) as usize;
        let mut perf = if addr != 0 {
            let hook: PerfHook = unsafe { core::mem::transmute::<usize, PerfHook>(addr) };
            hook(cpu).normalized()
        } else {
            let word = BASELINE[idx].load(Ordering::Relaxed);
            CpuPerf {
                capacity: (word & OVERLAY_FIELD_MASK) as u32,
                thermal_pressure: ((word >> OVERLAY_THERMAL_SHIFT) & OVERLAY_FIELD_MASK) as u32,
                freq_scale: ((word >> OVERLAY_FREQ_SHIFT) & OVERLAY_FIELD_MASK) as u32,
            }
        };
        if addr != 0 {
            let pending_after = PERF_OVERLAY[idx].load(Ordering::Acquire);
            let stable = pending_before == pending_after;
            let state = pending_after;
            let valid = (state & OVERLAY_VALID_MASK) >> OVERLAY_VALID_SHIFT;
            let mut ack = 0u8;

            if valid & OVERRIDE_CAPACITY as u64 != 0 {
                let value = ((state >> OVERLAY_CAP_SHIFT) & OVERLAY_FIELD_MASK) as u32;
                let base = perf.capacity;
                perf.capacity = value;
                if base == value {
                    ack |= OVERRIDE_CAPACITY;
                }
            }
            if valid & OVERRIDE_THERMAL as u64 != 0 {
                let value = ((state >> OVERLAY_THERMAL_SHIFT) & OVERLAY_FIELD_MASK) as u32;
                // 热压越高越严重：硬件回报更高值时不能被较低控制目标遮住。
                if perf.thermal_pressure < value {
                    perf.thermal_pressure = value;
                } else {
                    ack |= OVERRIDE_THERMAL;
                }
            }
            if valid & OVERRIDE_FREQ as u64 != 0 {
                let value = ((state >> OVERLAY_FREQ_SHIFT) & OVERLAY_FIELD_MASK) as u32;
                // 频率越低越严重：硬件实际更低频时保守取硬件值，不被目标频率抬高。
                if perf.freq_scale > value {
                    perf.freq_scale = value;
                } else {
                    ack |= OVERRIDE_FREQ;
                }
            }
            if stable && ack != 0 {
                let _ = ack_perf_overlay(idx, state, ack);
            }
        }
        perf.normalized()
    }

    /// 读取一次完整性能画像。调度器在一个决策点应优先使用此快照，避免
    /// 对动态 PerfHook 分别取容量/热压/频率而跨采样世代。
    #[inline]
    pub fn cpu_perf(cpu: u32) -> CpuPerf {
        perf_of(cpu)
    }

    /// 原始架构算力：离线核返0；在线核默认1024，设备hook可返回异构能力。
    pub fn cpu_capacity(cpu: u32) -> u32 {
        perf_of(cpu).capacity
    }

    /// 设置原始架构算力（钳位 `0..=1024`；离线/越界核忽略）。
    pub fn set_cpu_capacity(cpu: u32, cap: u32) {
        if cpu < MAX_CPUS as u32 && (online_cpu_mask() & (1u32 << cpu)) != 0 {
            let value = cap.min(1024);
            write_perf_overlay(cpu as usize, OVERRIDE_CAPACITY, value);
        }
    }

    /// 设置热降频压力（钳位 `0..=1024`；离线/越界核忽略）。
    pub fn set_thermal_pressure(cpu: u32, pressure: u32) {
        if cpu < MAX_CPUS as u32 && (online_cpu_mask() & (1u32 << cpu)) != 0 {
            let value = pressure.min(1024);
            write_perf_overlay(cpu as usize, OVERRIDE_THERMAL, value);
        }
    }

    /// 同一次降频的两字段共享 CAS / 序列，硬件回执仍可逐字段确认。
    pub fn set_thermal_and_freq(cpu: u32, heat: u32, scale: u32) {
        if cpu >= MAX_CPUS as u32 || (online_cpu_mask() & (1u32 << cpu)) == 0 { return; }
        let mask = (OVERLAY_FIELD_MASK << OVERLAY_THERMAL_SHIFT) | (OVERLAY_FIELD_MASK << OVERLAY_FREQ_SHIFT);
        let values = (u64::from(heat.min(1024)) << OVERLAY_THERMAL_SHIFT)
            | (u64::from(scale.clamp(1, 1024)) << OVERLAY_FREQ_SHIFT);
        write_fields(cpu as usize, OVERRIDE_THERMAL | OVERRIDE_FREQ, mask, values);
    }

    /// 读热降频压力（离线核返0）。
    pub fn cpu_thermal_pressure(cpu: u32) -> u32 {
        perf_of(cpu).thermal_pressure
    }

    /// 有效算力——算式单源 `berry_balface::effective_capacity`。
    pub fn cpu_effective_capacity(cpu: u32) -> u32 {
        let p = perf_of(cpu);
        if p.capacity == 0 {
            0
        } else {
            berry_balface::effective_capacity(p.capacity, p.thermal_pressure)
        }
    }

    /// 设置频率不变性缩放因子（钳位 `1..=1024`；离线/越界核忽略）。
    pub fn set_freq_scale(cpu: u32, scale: u32) {
        if cpu < MAX_CPUS as u32 && (online_cpu_mask() & (1u32 << cpu)) != 0 {
            let value = scale.clamp(1, 1024);
            write_perf_overlay(cpu as usize, OVERRIDE_FREQ, value);
        }
    }

    /// 读频率不变性缩放因子（离线核返中性标称值1024）。
    pub fn cpu_freq_scale(cpu: u32) -> u32 {
        perf_of(cpu).freq_scale
    }

    // 逻辑核而非 APIC ID 索引。各核独占缓存行，旧槽历史不因热插拔清零。
    #[repr(align(64))]
    struct Counters {
        entries: AtomicU64,
        ticks: AtomicU64,
        switches: AtomicU64,
        parks: AtomicU64,
        dispatches: AtomicU64,
    }

    static COUNTERS: [Counters; MAX_CPUS] = [const { Counters {
        entries: AtomicU64::new(0), ticks: AtomicU64::new(0), switches: AtomicU64::new(0),
        parks: AtomicU64::new(0), dispatches: AtomicU64::new(0),
    } }; MAX_CPUS];

    /// 诊断分量独立原子读取，不作为跨核同步或调度决策的依据。
    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    pub struct CpuTelemetry {
        pub tick_entries: u64,
        pub ticks: u64,
        pub switches: u64,
        pub parks: u64,
        pub dispatches: u64,
    }

    pub fn cpu_telemetry(cpu: usize) -> Option<CpuTelemetry> {
        let c = COUNTERS.get(cpu)?;
        Some(CpuTelemetry {
            tick_entries: c.entries.load(Ordering::Relaxed), ticks: c.ticks.load(Ordering::Relaxed),
            switches: c.switches.load(Ordering::Relaxed), parks: c.parks.load(Ordering::Relaxed),
            dispatches: c.dispatches.load(Ordering::Relaxed),
        })
    }

    /// 本核 on_irq_tick 计数（gate 检查后）。
    #[inline]
    pub fn note_tick() {
        COUNTERS[cpu_id()].ticks.fetch_add(1, Ordering::Relaxed);
    }

    /// 本核 tick 入口计数（klock 之前——含 gate 早退轮）。
    #[inline]
    pub fn note_tick_entry() {
        COUNTERS[cpu_id()].entries.fetch_add(1, Ordering::Relaxed);
    }

    /// 本核上下文切换计数。
    #[inline]
    pub fn note_switch_cpu() {
        COUNTERS[cpu_id()].switches.fetch_add(1, Ordering::Relaxed);
    }

    /// 本核 park 入口计数。
    #[inline]
    pub fn note_park_cpu() {
        COUNTERS[cpu_id()].parks.fetch_add(1, Ordering::Relaxed);
    }

    /// 本核 park 派发计数。
    #[inline]
    pub fn note_dispatch() {
        COUNTERS[cpu_id()].dispatches.fetch_add(1, Ordering::Relaxed);
    }

    /// S-5a 兼容面：(sw0, sw1, park0, park1)。1 号槽缺席时不拿其它 AP 补位。
    pub fn sw_park_readout() -> (u64, u64, u64, u64) {
        let second = online_cpu_mask() & 2 != 0;
        let read = |v: &AtomicU64| v.load(Ordering::Relaxed);
        (read(&COUNTERS[0].switches), if second { read(&COUNTERS[1].switches) } else { 0 },
         read(&COUNTERS[0].parks), if second { read(&COUNTERS[1].parks) } else { 0 })
    }

    /// 保留 x86 本核三元组语义：(ticks_pre, ticks, disp)。
    pub fn diag_readout() -> (u64, u64, u64) {
        let c = &COUNTERS[cpu_id()];
        (c.entries.load(Ordering::Relaxed), c.ticks.load(Ordering::Relaxed), c.dispatches.load(Ordering::Relaxed))
    }

    /// per-CPU「tick 落在 EL0 任务上」计数：本核 tick 时 `cur` 是用户任务
    /// （`ttbr0 != 0`）即 +1。aarch64 的 `EL0_TICKS` 金丝雀同义——AP 用户态
    /// 抢占的直接证据（timer 在 CPL3 窗口打断了用户任务）。
    static EL0_TICKS: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

    /// 指定核的 EL0 tick 计数（越界返 0）。
    pub fn cpu_el0_ticks(cpu: usize) -> u64 {
        EL0_TICKS.get(cpu).map_or(0, |c| c.load(Ordering::Relaxed))
    }

    /// PAR 金丝雀采样：tick 时记本核当前是否为 EL0 任务。
    #[inline]
    pub fn par_sample(cur: usize, is_el0: bool) {
        let me = cpu_id();
        if cur != 0 && is_el0 && me < MAX_CPUS {
            EL0_TICKS[me].fetch_add(1, Ordering::Relaxed);
        }
    }
}

pub use smp::*;

/// tick 边界命中累计（PIT IRQ0 每拍恰 +1）。
static TICK_BOUNDARY_HITS: AtomicU64 = AtomicU64::new(0);

// ---- 时间 face（`timer` 模块；P7-x9 C 组）——aarch64 `hal::timer` 的同形面：
// 纯算术全部单源 berry-tickface（倒数乘-移对 / 片预算 / S-6 夹取 / 回绕窗增量），
// 本模块只加「频率 + 三个架构臂钩子 + CVAL 影子」的状态壳：时钟读（`cntvct`）、
// 绝对截止武装（PIT/APIC 重编程归内核 bin）、屏蔽。未 init = 零频保底态
//（`ticks_to_ns` 恒 0、`slice_cycles` 0、武装臂走屏蔽守卫）——与 aarch64 init 前
// 同语义，不伪造时间。----

/// 时间面（aarch64 同模块名 `hal::timer`；berry-sched 经此消费）。
pub mod timer {
    use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

    // tickface 纯函数与常量再导出（aarch64 timer.rs 同一组）。
    pub use berry_tickface::{
        freq_in_domain, freq_resolve, vct_delta, FreqOrigin, NS_FAST_DOMAIN_TICKS, NS_MUL_CAP,
        SLICE_HZ,
    };
    use berry_tickface::{arm_slice_clamp, ns_reciprocal_for, slice_budget, slice_cap, ticks_to_ns as ticks_to_ns_face};

    /// 时钟读臂：返回单调递增的体系结构计数（x86：TSC 或 PIT 拍计数）。
    pub type NowHook = fn() -> u64;
    /// 绝对截止武装臂：参数是 `cntvct` 时基上的绝对截止（过期值合法）。
    pub type ArmHook = fn(deadline: u64);
    /// 定时中断屏蔽臂：`true` = 屏蔽（深 park），`false` = 解屏蔽（随武装）。
    pub type MaskHook = fn(masked: bool);

    static NOW_HOOK: AtomicU64 = AtomicU64::new(0);
    static ARM_HOOK: AtomicU64 = AtomicU64::new(0);
    static MASK_HOOK: AtomicU64 = AtomicU64::new(0);

    static FREQ: AtomicU64 = AtomicU64::new(0);
    static NS_MUL: AtomicU64 = AtomicU64::new(0);
    static NS_SHIFT: AtomicU32 = AtomicU32::new(0);
    static SLICE: AtomicU64 = AtomicU64::new(0);
    /// CVAL 影子：最近一次武装的绝对截止（LAPIC/PIT 相对编程，影子即本模块的真值）。
    /// 屏蔽态写 `u64::MAX`（aarch64 S34 纪律——夹取恒落重武装支）。切片 10 起按核
    /// 分槽：`arm_slice_cap` 的"只提前不推后"夹取读本核影子——全局单槽时 AP2 的
    /// 截止会被 AP1 的夹取看见，AP1 更早的截止被判"不比现有早"而漏武装（AP 永不
    /// 到期 = 切片失控）。
    static CVAL_SHADOW: [AtomicU64; super::smp::MAX_CPUS] = [const { AtomicU64::new(0) }; super::smp::MAX_CPUS];
    static MASKED: [AtomicBool; super::smp::MAX_CPUS] = [const { AtomicBool::new(false) }; super::smp::MAX_CPUS];

    #[inline]
    fn slot() -> usize {
        super::smp::cpu_id().min(super::smp::MAX_CPUS - 1)
    }

    #[inline]
    fn hook_of(slot: &AtomicU64) -> Option<usize> {
        let a = slot.load(Ordering::Acquire) as usize;
        if a == 0 { None } else { Some(a) }
    }

    /// 初始化：登记频率与三个架构臂，预算倒数乘-移对与片长。boot 单线程窗调用。
    /// 返回采用的频率。`freq == 0` 只登记钩子、保持零频保底态。
    ///
    /// # Safety
    /// boot 单写点；三个钩子须可在 IRQ 语境调用。
    pub unsafe fn init(freq: u64, now: NowHook, arm: ArmHook, mask: MaskHook) -> u64 {
        NOW_HOOK.store(now as usize as u64, Ordering::Release);
        ARM_HOOK.store(arm as usize as u64, Ordering::Release);
        MASK_HOOK.store(mask as usize as u64, Ordering::Release);
        // 写序 shift → mul（aarch64 同序：mul != 0 是快路有效性哨兵）。
        let (m, s) = ns_reciprocal_for(freq);
        NS_SHIFT.store(s, Ordering::Relaxed);
        NS_MUL.store(m, Ordering::Relaxed);
        SLICE.store(slice_budget(freq), Ordering::Relaxed);
        for s in &CVAL_SHADOW {
            s.store(u64::MAX, Ordering::Relaxed);
        }
        for m in &MASKED {
            m.store(false, Ordering::Relaxed);
        }
        FREQ.store(freq, Ordering::Relaxed);
        freq
    }

    /// 现时刻（`cntvct` 时基）：未登记时钟臂 → 0（零频保底态）。
    #[inline]
    pub fn cntvct() -> u64 {
        match hook_of(&NOW_HOOK) {
            // SAFETY: 槽只由 init 写入一个真实的 `fn() -> u64` 地址。
            Some(a) => {
                // SAFETY: 槽只由 init 写入一个真实的 `fn() -> u64` 地址。
                let f: NowHook = unsafe { core::mem::transmute::<usize, NowHook>(a) };
                f()
            }
            None => 0,
        }
    }

    /// 计数器频率（Hz）；未 init → 0。
    #[inline]
    pub fn cntfrq() -> u64 {
        FREQ.load(Ordering::Acquire)
    }

    /// tick → ns（tickface 单源：快路倒数乘-移 / 慢路精确；freq==0 → 0）。
    pub fn ticks_to_ns(ticks: u64) -> u64 {
        ticks_to_ns_face(ticks, NS_MUL.load(Ordering::Relaxed), NS_SHIFT.load(Ordering::Relaxed), cntfrq())
    }

    /// 一个时间片的周期数（`freq / SLICE_HZ`；init 后有效，零频 → 0）。
    pub fn slice_cycles() -> u64 {
        SLICE.load(Ordering::Acquire)
    }

    /// 给定 slice 频率的周期数（`freq / hz`；`hz == 0` → 0——aarch64 把非零前置
    /// 归调用方，这里多一道除零守卫，调用方契约不变）。
    pub fn slice_cycles_for_hz(hz: u64) -> u64 {
        if hz == 0 { 0 } else { cntfrq() / hz }
    }

    /// 覆盖时间片频率（boot 单线程、init 后；`hz == 0` 忽略）。
    ///
    /// # Safety
    /// boot 单写点。
    pub unsafe fn set_slice_hz(hz: u64) {
        if hz != 0 {
            SLICE.store(slice_cycles_for_hz(hz), Ordering::Relaxed);
        }
    }

    /// 最近一次武装的绝对截止（影子；屏蔽态 = `u64::MAX`）。
    pub fn cval() -> u64 {
        CVAL_SHADOW[slot()].load(Ordering::Acquire)
    }

    /// 定时中断是否处于屏蔽态（诊断）。
    pub fn masked() -> bool {
        MASKED[slot()].load(Ordering::Acquire)
    }

    /// 武装到绝对截止（写影子 + 调武装臂 + 解屏蔽）。
    ///
    /// # Safety
    /// IRQ 屏蔽窗内调用（与 aarch64 arm_at 同合同）。
    pub unsafe fn arm_at(deadline: u64) {
        let me = slot();
        CVAL_SHADOW[me].store(deadline, Ordering::Release);
        if let Some(a) = hook_of(&ARM_HOOK) {
            // SAFETY: 槽只由 init 写入真实 `fn(u64)` 地址。
            let f: ArmHook = unsafe { core::mem::transmute::<usize, ArmHook>(a) };
            f(deadline);
        }
        if MASKED[me].swap(false, Ordering::AcqRel) {
            if let Some(a) = hook_of(&MASK_HOOK) {
                // SAFETY: 同上。
                let f: MaskHook = unsafe { core::mem::transmute::<usize, MaskHook>(a) };
                f(false);
            }
        }
    }

    /// tick 入口的**全新**满片武装（切片 10）：直接 `arm_at(now + slice)`，不经
    /// `arm_slice_cap` 的"只提前不推后"夹取。夹取是为片内收窄设计的；在 tick 边界
    /// 上一片已结束。oneshot 定时器在 x86 AP 上按 `(deadline - now)·per` 武装、`now`
    /// 却是 BSP 的 PIT 拍（读数滞后 ≤ 一拍）——到期时 AP 读到的 `now` 可能还没跨过
    /// 影子 `cval`，夹取会判"现有截止仍在未来"而返回 None 不武装，硬件 oneshot 已
    /// 烧掉 → 定时器停摆（实抓：raw_timer 停在 4、LVT 未屏蔽、per_pit 在役）。
    /// aarch64 无此形：CVAL 影子与硬件同源同频。`slice == 0` 走 mask。
    ///
    /// # Safety
    /// IRQ 屏蔽窗内调用（tick 入口）。
    pub unsafe fn rearm_slice() {
        let slice = slice_cycles();
        if slice == 0 {
            unsafe { mask() };
            return;
        }
        unsafe { arm_at(cntvct().wrapping_add(slice)) };
    }

    /// 屏蔽定时中断（S34：影子先写 MAX 再屏蔽——此后夹取恒落重武装支）。
    ///
    /// # Safety
    /// IRQ 屏蔽窗内调用。
    pub unsafe fn mask() {
        let me = slot();
        CVAL_SHADOW[me].store(u64::MAX, Ordering::Release);
        MASKED[me].store(true, Ordering::Release);
        if let Some(a) = hook_of(&MASK_HOOK) {
            // SAFETY: 槽只由 init 写入真实 `fn(bool)` 地址。
            let f: MaskHook = unsafe { core::mem::transmute::<usize, MaskHook>(a) };
            f(true);
        }
    }

    /// 武装一个预算片（aarch64 同律：S-6 夹取单源 `arm_slice_clamp`，只在「更早」
    /// 方向移动已编程截止；片长为零走屏蔽守卫返回 false）。返回是否写过截止。
    ///
    /// # Safety
    /// IRQ 屏蔽窗内调用。
    pub unsafe fn arm_slice_cap(cap: u64) -> bool {
        let now = cntvct();
        let slice = slice_cycles();
        if slice == 0 {
            unsafe { mask() };
            return false;
        }
        let want = now + slice_cap(cap, slice);
        match arm_slice_clamp(now, cval(), want) {
            Some(w) => {
                unsafe { arm_at(w) };
                true
            }
            None => false,
        }
    }

    /// 武装满片（`arm_slice_cap(SLICE)`）。
    ///
    /// # Safety
    /// IRQ 屏蔽窗内调用。
    pub unsafe fn arm_slice() -> bool {
        unsafe { arm_slice_cap(slice_cycles()) }
    }
}

// ---- IRQ face（顶层，aarch64 同名；P7-x10 E 组）——`irq_save / irq_restore /
// enable_irq / disable_irq` 四件经注册钩子落到 bin 的 `pushfq/cli/sti`；本 crate
// 只维护 **IF 影子**（`kern_lock::irq_enabled` 的读源）。影子限制：asm 桩里的
// 直接 cli/sti（ISR 入口的中断门自动清 IF、iretq 自动恢复）不经本面——ISR 语境
// 读者以「被打断现场的 IF」为准，`sched_hal::last_irq_frame().3` 的 rflags 即是。----

/// IRQ 保存钩子：返回旧标志，IF 位与 x86 RFLAGS.IF 同位（bit 9 = 0x200）；返回前须已关中断。
pub type IrqSaveHook = fn() -> u64;
/// IRQ 恢复钩子：按保存值恢复 IF。
pub type IrqRestoreHook = fn(flags: u64);
/// 开中断钩子（`sti`）。
pub type IrqEnableHook = fn();
/// 关中断钩子（`cli`）。
pub type IrqDisableHook = fn();

static IRQ_SAVE_HOOK: AtomicU64 = AtomicU64::new(0);
static IRQ_RESTORE_HOOK: AtomicU64 = AtomicU64::new(0);
static IRQ_ENABLE_HOOK: AtomicU64 = AtomicU64::new(0);
static IRQ_DISABLE_HOOK: AtomicU64 = AtomicU64::new(0);
/// RFLAGS.IF 位（与钩子保存值同位）。
pub const RFLAGS_IF_BIT: u64 = 0x200;
/// IF 影子：boot 起 IF=0（PVH 入口关中断态）；只经本面四个函数变更。
static IF_SHADOW: AtomicBool = AtomicBool::new(false);

#[inline]
fn call<T>(slot: &AtomicU64, f: impl FnOnce(usize) -> T) -> Option<T> {
    let a = slot.load(Ordering::Acquire) as usize;
    if a == 0 { None } else { Some(f(a)) }
}

/// 登记 IRQ 四钩子（boot 单线程窗）。
pub fn set_irq_hooks(save: IrqSaveHook, restore: IrqRestoreHook, enable: IrqEnableHook, disable: IrqDisableHook) {
    IRQ_SAVE_HOOK.store(save as usize as u64, Ordering::Release);
    IRQ_RESTORE_HOOK.store(restore as usize as u64, Ordering::Release);
    IRQ_ENABLE_HOOK.store(enable as usize as u64, Ordering::Release);
    IRQ_DISABLE_HOOK.store(disable as usize as u64, Ordering::Release);
}

/// 保存 IRQ 态并关中断（返回旧标志，IF 位同位）。未登记钩子：只返回影子态。
pub fn irq_save() -> u64 {
    let r = call(&IRQ_SAVE_HOOK, |a| {
        // SAFETY: 槽只由 set_irq_hooks 写入真实 `fn() -> u64` 地址。
        let f: IrqSaveHook = unsafe { core::mem::transmute::<usize, IrqSaveHook>(a) };
        f()
    })
    .unwrap_or_else(|| if IF_SHADOW.load(Ordering::Relaxed) { RFLAGS_IF_BIT } else { 0 });
    IF_SHADOW.store(false, Ordering::Relaxed);
    r
}

/// 按保存值恢复 IRQ 态。
pub fn irq_restore(flags: u64) {
    call(&IRQ_RESTORE_HOOK, |a| {
        // SAFETY: 槽只由 set_irq_hooks 写入真实 `fn(u64)` 地址。
        let f: IrqRestoreHook = unsafe { core::mem::transmute::<usize, IrqRestoreHook>(a) };
        f(flags)
    });
    IF_SHADOW.store(flags & RFLAGS_IF_BIT != 0, Ordering::Relaxed);
}

/// 开中断。
pub fn enable_irq() {
    call(&IRQ_ENABLE_HOOK, |a| {
        // SAFETY: 槽只由 set_irq_hooks 写入真实 `fn()` 地址。
        let f: IrqEnableHook = unsafe { core::mem::transmute::<usize, IrqEnableHook>(a) };
        f()
    });
    IF_SHADOW.store(true, Ordering::Relaxed);
}

/// 关中断。
pub fn disable_irq() {
    call(&IRQ_DISABLE_HOOK, |a| {
        // SAFETY: 槽只由 set_irq_hooks 写入真实 `fn()` 地址。
        let f: IrqDisableHook = unsafe { core::mem::transmute::<usize, IrqDisableHook>(a) };
        f()
    });
    IF_SHADOW.store(false, Ordering::Relaxed);
}

/// IF 影子读口（诊断/回退；`kern_lock::irq_enabled` 优先读硬件查询钩子）。
#[inline]
pub fn irq_shadow_enabled() -> bool {
    IF_SHADOW.load(Ordering::Relaxed)
}

/// 硬件 IF 查询钩子（bin：`pushfq` 读 RFLAGS.IF）。为什么影子不够：IF 会被硬件跨上下文
/// 恢复（iretq / sysret 按帧/寄存器还原），这些路径不经本面——任务 A 的 `irq_restore(0)`
/// 把影子写成关，切回 IF=1 的 B 后影子即失实（P7-x20 真机实踩：用户任务 block_current 后
/// boot 环的 `irq_ok` 假红）。登记后 `kern_lock::irq_enabled` 以硬件为准。
pub type IrqQueryHook = fn() -> bool;
static IRQ_QUERY_HOOK: AtomicU64 = AtomicU64::new(0);

/// 登记硬件 IF 查询钩子（boot 单线程窗）。
pub fn set_irq_query_hook(query: IrqQueryHook) {
    IRQ_QUERY_HOOK.store(query as usize as u64, Ordering::Release);
}

/// 当前 IRQ 解蔽态：硬件查询钩子优先，未登记回退影子。
#[inline]
pub fn irq_enabled_now() -> bool {
    match call(&IRQ_QUERY_HOOK, |a| {
        // SAFETY: 槽只由 set_irq_query_hook 写入真实 `fn() -> bool` 地址。
        let f: IrqQueryHook = unsafe { core::mem::transmute::<usize, IrqQueryHook>(a) };
        f()
    }) {
        Some(v) => v,
        None => irq_shadow_enabled(),
    }
}

/// KERN_LOCK / 打印窗 / SVC 清洁检面（aarch64 同模块名 `hal::kern_lock`；berry-sched
/// 经此消费）。切片 9 起 KERN_LOCK 与 PRINT_LOCK 是**真自旋锁**（owner 感知：
/// `*_OWNER` 存 cpu+1，0 = 空闲）：他核持有时本核自旋等待；本核重入是调用方
/// bug——记争用计数、不自旋（否则自锁）。单核 v1 的布尔持有态在多核下不互斥：
/// `reap_free_sync`（REAPQ 溢出释放）与 `sched_line_poll`（tick 路径统计打印）
/// 在多核下真实触达，后者交错串口行。`with_print_lock` 保持 aarch64 的窗包络
/// （preempt 计数对 + 局部 IRQ 屏蔽 + 打印锁）；SVC 清洁检与状态位常量单源
/// `berry-svcface`。
pub mod kern_lock {
    use super::{disable_irq, irq_restore, irq_save, smp};
    use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

    pub use berry_svcface::{svc_exit_clean, svc_hook_clean, HELD_STATE_BITS};

    static KL_OWNER: AtomicUsize = AtomicUsize::new(0);
    static KL_CONTENDED0: AtomicU64 = AtomicU64::new(0);
    static PRINT_OWNER: AtomicUsize = AtomicUsize::new(0);

    #[inline]
    fn me1() -> usize {
        smp::cpu_id() + 1
    }

    /// 通用获取：他核持有则自旋；本核重入记争用并视为已持（不自锁）。
    #[inline]
    fn spin_acquire(lock: &AtomicUsize) {
        let me = me1();
        loop {
            match lock.compare_exchange_weak(0, me, Ordering::Acquire, Ordering::Relaxed) {
                Ok(_) => return,
                Err(owner) if owner == me => {
                    KL_CONTENDED0.fetch_add(1, Ordering::Relaxed);
                    return;
                }
                Err(_) => core::hint::spin_loop(),
            }
        }
    }

    /// 通用释放：只清自己的持有（他核的持有不动——那是 bug，loud 于不动）。
    #[inline]
    fn spin_release(lock: &AtomicUsize) {
        lock.compare_exchange(me1(), 0, Ordering::Release, Ordering::Relaxed).ok();
    }

    /// 本核是否已持 KERN_LOCK。
    #[inline]
    pub fn kl_held() -> bool {
        KL_OWNER.load(Ordering::Relaxed) == me1()
    }

    /// 取 KERN_LOCK（内核 bin 登记给 sched 的 `klock_ops` 的物理臂）。他核持有
    /// 则自旋；本核重入记争用（loud 于计数而非死锁）。IRQ 屏蔽归调用方（aarch64
    /// 的 klock_ops 合同同此）。
    #[inline]
    pub fn kern_acquire() {
        spin_acquire(&KL_OWNER);
    }

    /// 放 KERN_LOCK。
    #[inline]
    pub fn kern_release() {
        spin_release(&KL_OWNER);
    }

    /// KERN_LOCK 争用累计（观测面，非门禁）。
    pub fn kl_contention() -> u64 {
        KL_CONTENDED0.load(Ordering::Relaxed)
    }

    /// IRQ 是否解蔽（硬件查询钩子优先；未登记回退 IF 影子——见 crate 头「影子限制」）。
    #[inline]
    pub fn irq_enabled() -> bool {
        crate::irq_enabled_now()
    }

    /// 打印窗包络（aarch64 同律）：preempt 计数对 + 局部 IRQ 屏蔽 + 打印锁位，
    /// 出口按位恢复入口 IRQ 态。
    pub fn with_print_lock<R>(f: impl FnOnce() -> R) -> R {
        if let Some(pc) = smp::preempt_count_slot() {
            pc.fetch_add(1, Ordering::Relaxed);
        }
        let saved = irq_save();
        disable_irq();
        spin_acquire(&PRINT_OWNER);
        let r = f();
        spin_release(&PRINT_OWNER);
        irq_restore(saved);
        if let Some(pc) = smp::preempt_count_slot() {
            pc.fetch_sub(1, Ordering::Relaxed);
        }
        r
    }

    /// 打印锁是否在身（诊断）。
    pub fn print_lock_held() -> bool {
        PRINT_OWNER.load(Ordering::Acquire) != 0
    }

    /// 取打印锁（调用方须已在 IRQ 屏蔽窗——sched `KlockOps::print_lock` 的臂；
    /// 与 aarch64 `print_lock` 同合同）。他核持有则自旋；本核重入记争用。
    pub fn print_lock() {
        spin_acquire(&PRINT_OWNER);
    }

    /// 放打印锁。
    pub fn print_unlock() {
        spin_release(&PRINT_OWNER);
    }
}

// ---- H 组（单核 v1 真语义）：idle 两件经钩子；地址空间/AMU/唤醒归因/TLB 代数
// 四件是「单核单地址空间」下的真值，不是桩——x86 v1 内核与 CPL3 用户程序共用
// 同一恒等映射，没有 per-aspace 页表可切；无 AMU 设备；无跨核 TLB 击落；唤醒
// 源归因只有本核一个写者。----

// ── K3 刀 14-y：MWAIT 深度态（真机 C2/C3 提示态；VM 内门关）────────────────────────
// x86 的 hlt 只到 C1；更深的 C2/C3 由 MONITOR/MWAIT 的 hint 态（EAX[7:0]=C 态，
// EAX[15:8]=子态；Linux `intel_idle` 同法）进。**门**：CPUID.01H ECX 的 MONITOR(3)+MWAIT(7)
// 位都要在，且 **hypervisor 位(31) 必须为 0**——VM 里（QEMU/KVM 默认都置该位）MWAIT 语义由
// 虚拟层决定（TCG 未必当 hlt 处理、KVM 默认不透传），一律回落 hlt；CPUID.05H 给每档的子态
// 数（ECX 半字节 d = C(d+1) 的子态数），为 0 的档不进。深度 0/1 恒 hlt（C1）。
// 探测惰性、幂等（首调 CPUID，之后读原子）；并发首调结果同质，无需锁。
static MWAIT_STATE: AtomicU32 = AtomicU32::new(0); // 0 未探 / 1 门关 / 2 可用
static MWAIT_SUBSTATES: AtomicU32 = AtomicU32::new(0); // CPUID.05H:ECX（每半字节一档）
#[cfg(target_arch = "x86_64")]
static MWAIT_ARM: AtomicU32 = AtomicU32::new(0); // MONITOR 监视线（任意可写对齐字）
/// MWAIT 门的三项依据（ktest 用）：(MONITOR|MWAIT 位齐, hypervisor 位, 05H:ECX 子态表)。
pub fn mwait_probe() -> (bool, bool, u32) {
    if MWAIT_STATE.load(Ordering::Acquire) == 0 {
        let (ok, hyp, sub) = mwait_detect();
        MWAIT_SUBSTATES.store(sub, Ordering::Release);
        MWAIT_STATE.store(if ok { 2 } else { 1 }, Ordering::Release);
        return (ok && !hyp, hyp, sub);
    }
    let sub = MWAIT_SUBSTATES.load(Ordering::Acquire);
    (MWAIT_STATE.load(Ordering::Acquire) == 2, mwait_hypervisor_bit(), sub)
}
#[cfg(target_arch = "x86_64")]
fn mwait_detect() -> (bool, bool, u32) {
    // CPUID 无副作用（core 的 `__cpuid_count` 是安全 fn）；05H 只在 MONITOR|MWAIT 位齐时读
    //（否则真机/VM 返回无定义）。
    let l1 = core::arch::x86_64::__cpuid_count(1, 0);
    let caps = l1.ecx & ((1 << 3) | (1 << 7)) == ((1 << 3) | (1 << 7));
    let hyp = l1.ecx & (1 << 31) != 0;
    if !caps {
        return (false, hyp, 0);
    }
    let l5 = core::arch::x86_64::__cpuid_count(5, 0);
    let sub = if l5.eax == 0 { 0 } else { l5.ecx };
    (sub != 0, hyp, sub)
}
#[cfg(not(target_arch = "x86_64"))]
fn mwait_detect() -> (bool, bool, u32) {
    (false, false, 0)
}
#[cfg(target_arch = "x86_64")]
fn mwait_hypervisor_bit() -> bool {
    core::arch::x86_64::__cpuid_count(1, 0).ecx & (1 << 31) != 0
}
#[cfg(not(target_arch = "x86_64"))]
fn mwait_hypervisor_bit() -> bool {
    false
}
pub fn mwait_available() -> bool {
    mwait_probe().0
}
/// 深度 d 的 MWAIT hint：(EAX hint, ECX ext)。深度 0/1 → None（hlt = C1）；d≥2 需 C(d) 子态数 > 0。
pub fn mwait_hint_for(depth: usize) -> Option<(u32, u32)> {
    let (_, _, sub) = mwait_probe();
    if depth < 2 || depth > 15 {
        return None;
    }
    let cd = depth; // 深度 2 → C2（hint 0x10），深度 3 → C3（0x20）……
    let n = (sub >> (4 * (cd - 1))) & 0xF;
    (n != 0).then(||(((cd as u32) & 0xFF) << 4, 0))
}
/// 带深度的等中断（`idle_wait` 的回落口）：门开且档可用 → MONITOR/MWAIT；否则 `wfi()` 钩子（hlt）。
#[cfg(target_arch = "x86_64")]
pub fn wfi_depth(depth: usize) {
    match mwait_hint_for(depth) {
        Some((hint, ext)) => {
            // SAFETY: MONITOR 地址任意可写对齐字（监视线只需落在 MONITOR 范围内）；IF=1
            //（调用方纪律与 hlt 相同），任何中断都打断 MWAIT。
            unsafe {
                let addr = core::ptr::addr_of!(MWAIT_ARM) as u64;
                core::arch::asm!(
                    "xor ecx, ecx",
                    "monitor",
                    in("rax") addr,
                    in("rdx") 0usize,
                    options(nostack, preserves_flags),
                );
                core::arch::asm!("mwait", in("rax") hint as u64, in("rcx") ext as u64, options(nostack, preserves_flags));
            }
        }
        None => wfi(),
    }
}
#[cfg(not(target_arch = "x86_64"))]
pub fn wfi_depth(_depth: usize) {
    wfi();
}

/// `wfi` 钩子（x86：`hlt`——等中断；IF 须为开）。
pub type WfiHook = fn();
/// `halt` 钩子（x86：`cli` + `hlt` 永驻）。
pub type HaltHook = fn() -> !;
static WFI_HOOK: AtomicU64 = AtomicU64::new(0);
static HALT_HOOK: AtomicU64 = AtomicU64::new(0);

/// 登记 idle 两钩子（boot 单线程窗）。
pub fn set_idle_hooks(wfi: WfiHook, halt: HaltHook) {
    WFI_HOOK.store(wfi as usize as u64, Ordering::Release);
    HALT_HOOK.store(halt as usize as u64, Ordering::Release);
}

/// 等中断（aarch64 `wfi` 同名）。未登记钩子：自旋让步（不睡、不假醒）。
pub fn wfi() {
    match call(&WFI_HOOK, |a| {
        // SAFETY: 槽只由 set_idle_hooks 写入真实 `fn()` 地址。
        let f: WfiHook = unsafe { core::mem::transmute::<usize, WfiHook>(a) };
        f()
    }) {
        Some(()) => {}
        None => core::hint::spin_loop(),
    }
}

/// 永驻停机（aarch64 `halt` 同名）。未登记钩子：关中断影子 + 自旋永驻。
pub fn halt() -> ! {
    IF_SHADOW.store(false, Ordering::Relaxed);
    let a = HALT_HOOK.load(Ordering::Acquire) as usize;
    if a != 0 {
        // SAFETY: 槽只由 set_idle_hooks 写入真实 `fn() -> !` 地址（非零即合法）。
        let f: HaltHook = unsafe { core::mem::transmute::<usize, HaltHook>(a) };
        f()
    }
    loop {
        core::hint::spin_loop()
    }
}

/// x86 没有 PSCI/SMCCC；共享调度器的 idle 选择面通过这个同形模块显式
/// 得知能力缺席，随后走本 HAL 的 `wfi()`（`hlt`）退化路径，而不是把
/// ARM 的 power-state 编码误当成 x86 指令。这样异构架构共享 `sched` 源码，
/// 能力判断仍由架构 HAL 单源提供。
pub mod psci {
    /// x86 当前没有 PSCI CPU_SUSPEND 能力。
    #[inline]
    pub const fn cpu_suspend_ok() -> bool { false }

    /// x86 不消费 ARM C-state/PSCI 编码。
    #[inline]
    pub const fn cstate_power_state(_depth: usize) -> Option<u64> { None }

    #[inline]
    pub const fn power_state_is_standby(_state: u64) -> bool { false }

    /// ARM standby/deep-sleep 入口在 x86 不存在；返回 PSCI NOT_SUPPORTED 形态。
    #[inline]
    pub const fn cpu_suspend_hvc(_power_state: u64, _entry_pa: u64) -> i64 { -1 }

    #[inline]
    pub const fn cpu_suspend_pd(_power_state: u64, _entry_pa: u64) -> i64 { -1 }

    #[inline]
    pub const fn suspend_entry_pa() -> u64 { 0 }
}

/// 现役内核页表的 CR3 值（bin boot 期经 [`register_kernel_cr3`] 登记——HAL 不知
/// `pml4` 符号）。0 = 未登记。
static KERNEL_CR3: AtomicU64 = AtomicU64::new(0);

// 主机测试只记录每个逻辑核最后选择的根页表，绝不向用户态发出特权指令。
#[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
static HOST_CR3: [AtomicU64; MAX_CPUS] = [const { AtomicU64::new(0) }; MAX_CPUS];

/// 登记内核页表 CR3（bin 在 `pml4` 填好、开分页后调一次）。
pub fn register_kernel_cr3(cr3: u64) {
    KERNEL_CR3.store(cr3, Ordering::Release);
}

/// 内核页表 CR3；未登记返 0（`activate_aspace(0)` 时 CR3 写 0 会立刻炸——
/// 所以 `main.rs` 必须在第一个 `ttbr0==0` 的切换前登记）。
pub fn kernel_cr3() -> u64 {
    KERNEL_CR3.load(Ordering::Acquire)
}

/// 激活地址空间（aarch64 同名同签名）。`ttbr0_pa` 在 x86 是 **CR3 值**（L4 表 PA，
/// 低 12 位若非零是 PCID——v1 不开 CR4.PCIDE，调用方传 0）。写 CR3 = 全 TLB 失效
/// （非全局页）。`ttbr0_pa == 0` = 切回内核页表（`sched.rs` 的 `ttbr0==0` = 内核任务
/// 判据）——用现役 `pml4` 的 PA。
///
/// 调用方契约：IRQ 屏蔽内（`activate_if_changed` 在 RQ 锁窗外、切换舞蹈内）；
/// 恒等映射下页表 PA 可直接写 CR3。
pub fn activate_aspace(ttbr0_pa: usize, _asid: u16) {
    let cr3 = if ttbr0_pa == 0 { crate::kernel_cr3() } else { ttbr0_pa as u64 };
    // SAFETY: 生产 x86_64 内核中写 CR3 是特权操作；host 测试 target 不执行
    // 特权汇编，只保留同一 API/状态语义，避免把 x86 寄存器约束带入 macOS
    // host harness。
    #[cfg(all(target_arch = "x86_64", target_os = "none"))]
    unsafe { core::arch::asm!("mov cr3, rax", in("rax") cr3, options(nostack, preserves_flags)) };
    #[cfg(not(all(target_arch = "x86_64", target_os = "none")))]
    HOST_CR3[cpu_id()].store(cr3, Ordering::Release);
}

/// 保 TLB 变体：v1 无 PCID，等同全刷（`hal::activation_generation` 在 x86 臂返 None，
/// `activate_if_changed` 不会走到这里——留作 v2 PCID 的接缝）。
pub fn activate_aspace_keep_tlb(ttbr0_pa: usize, asid: u16) {
    activate_aspace(ttbr0_pa, asid);
}

/// AMU 面（aarch64 同模块名）：x86 无 AMUv1——`is_present` 恒 false、
/// `read_sample` 恒 None（绝不触碰任何设备）。
pub mod amu {
    /// 采样形状（aarch64 同形四字段；本架构恒不产出）。
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct AmuSample {
        pub core_cycles: u64,
        pub const_cycles: u64,
        pub inst_retired: u64,
        pub mem_stall_cycles: u64,
    }
    /// AMU 在席（x86：恒 false）。
    pub fn is_present() -> bool {
        false
    }
    /// 采样（x86：恒 None）。
    pub fn read_sample() -> Option<AmuSample> {
        None
    }
}

/// 唤醒源归因面（aarch64 同模块名）：`wake_src_task_ctx` 在 aarch64 把本臂归因
/// 源置为 IPC（切换顶的基线）。单核 v1 无 per-CPU 归因单元消费者，记一枚累计
/// 供遥测读；语义「任务语境唤醒归因发生过」由此保真。
pub mod wake {
    use core::sync::atomic::{AtomicU64, Ordering};
    static TASK_CTX_N: AtomicU64 = AtomicU64::new(0);
    /// 任务语境唤醒归因（aarch64 同名）。
    pub fn wake_src_task_ctx() {
        TASK_CTX_N.fetch_add(1, Ordering::Relaxed);
    }
    /// 任务语境归因累计（观测面）。
    pub fn wake_src_task_ctx_total() -> u64 {
        TASK_CTX_N.load(Ordering::Relaxed)
    }
}

/// TLB 击落面（aarch64 同模块名）。回执协议与 aarch64 `tlbshoot.rs` 同源：每个
/// 目标核一枚 `TlbMailbox`，发送方在目标邮箱发票、置待等闩、发 SGI #2；收端在
/// 屏蔽中断的 IPI 入口完成本地全量失效后只确认失效前读到的那一代。等待点在
/// 零锁持有的 dispatch 尾/切换窗（[`tlbshoot::sched_exit_check`]），等待期间内联
/// 消费本核邮箱，所以两核同时对飞也不会互等（F0-3 缓解）。
///
/// 与 aarch64 的差别只有两处：本地失效由 bin 登记的 `flush_local_all` 钩子执行
/// （crate 不含 `invlpg`/CR3 汇编，保 host 可测）；IPI 实发经 [`gic::send_sgi`]
/// （已登记的 APIC hook）。`gic` 模块在本文件稍后定义，此处用完整路径引用。
pub mod tlbshoot {
    use core::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

    /// 位图与等待矩阵宽度同 HAL 上限，支持稀疏逻辑核号。
    const MAX_CORES: usize = crate::smp::MAX_CPUS;

    /// 64B 缓存行对齐的每核控制块（每核独占独立缓存行，零跨核伪共享）。
    #[repr(C, align(64))]
    struct CoreSlot {
        mailbox: berry_lkface::TlbMailbox,
        pending: AtomicBool,
        waiting: AtomicBool,
        pend_mask: AtomicU32,
        self_resolve: AtomicU32,
    }

    impl CoreSlot {
        const fn new() -> Self {
            Self {
                mailbox: berry_lkface::TlbMailbox::new(),
                pending: AtomicBool::new(false),
                waiting: AtomicBool::new(false),
                pend_mask: AtomicU32::new(0),
                self_resolve: AtomicU32::new(0),
            }
        }
    }

    static CORES: [CoreSlot; MAX_CORES] = [const { CoreSlot::new() }; MAX_CORES];
    const _: () = assert!(core::mem::size_of::<CoreSlot>() <= 64);

    /// 每发起核对各目标核的回执快照（独立缓存行，支持 32 核并发广播）。
    #[repr(C, align(64))]
    struct SnapRow([AtomicU32; MAX_CORES]);
    impl SnapRow {
        const fn new() -> Self {
            Self([const { AtomicU32::new(0) }; MAX_CORES])
        }
    }
    static PEND_SNAPS: [SnapRow; MAX_CORES] = [const { SnapRow::new() }; MAX_CORES];

    /// 本核全量 TLB 失效钩子（bin 登记：`invlpg` 全低半 + 内核映射面）。
    pub type FlushHook = fn();
    static FLUSH_HOOK: AtomicU64 = AtomicU64::new(0);

    /// 登记本地全量失效臂。bin 在分页与 IPI 门装好后调一次。
    pub fn set_flush_hook(hook: Option<FlushHook>) {
        FLUSH_HOOK.store(hook.map_or(0, |f| f as usize as u64), Ordering::Release);
    }

    /// SGI #2 实发计数（单核相恒 0——短路路径不增）。
    static TX: AtomicU32 = AtomicU32::new(0);

    /// 回卷代数（ASID 分配器回卷时 bump——每回卷 +1；代数序 = 取号序）。
    static ROLL_GEN: AtomicU32 = AtomicU32::new(0);
    /// 已完成全核失效的代数。
    static QUIESCED_GEN: AtomicU32 = AtomicU32::new(0);

    /// dispatch 尾合并闩：bit0 = TLB 击落待等，bit1 = ASID 回卷 quiesce 待驱动。
    pub const LATCH_TLB: u8 = 1 << 0;
    pub const LATCH_ROLL: u8 = 1 << 1;
    static EXIT_LATCH: [AtomicU8; MAX_CORES] = [const { AtomicU8::new(0) }; MAX_CORES];

    fn latch_set(me: usize, bits: u8) {
        if me < MAX_CORES {
            EXIT_LATCH[me].fetch_or(bits, Ordering::Release);
        }
    }
    fn latch_clear(me: usize, bits: u8) {
        if me < MAX_CORES {
            EXIT_LATCH[me].fetch_and(!bits, Ordering::Release);
        }
    }

    /// dispatch 尾分诊读（一次索引单 load，全零直返）。
    #[inline]
    pub fn exit_latch_read() -> u8 {
        let me = crate::smp::cpu_id();
        if me < MAX_CORES { EXIT_LATCH[me].load(Ordering::Acquire) } else { 0 }
    }

    fn flush_local_all() {
        let addr = FLUSH_HOOK.load(Ordering::Acquire) as usize;
        if addr != 0 {
            // SAFETY: 槽只由 set_flush_hook 写入真实 `fn()` 地址。
            let hook: FlushHook = unsafe { core::mem::transmute::<usize, FlushHook>(addr) };
            hook();
        }
    }

    /// 本核邮箱服务：只确认失效前可见的请求；回调期间的新票留给下一次消费。
    #[inline]
    fn service_local(me: usize) -> bool {
        if me >= MAX_CORES {
            return false;
        }
        CORES[me].mailbox.service(flush_local_all)
    }

    /// SGI #2 收端（IPI 入口、EOI 之后、调度调用之前调用）。
    pub fn irq_ack() {
        let me = crate::smp::cpu_id();
        if !service_local(me) {
            // 重复中断或对飞自解残留：保留防御性失效，不推进任何完成线。
            flush_local_all();
        }
    }

    /// 发端广播：向全部其他在线核发票、置待等闩、发 SGI #2。单核短路零开销。
    ///
    /// 调用方契约：本核页表改动已对其他核可见（`SeqCst` 栅置请求 → 发送不可重排）；
    /// 之后必须在零锁持有的 [`tlbshoot::sched_exit_check`] 等回执。
    pub fn broadcast() {
        if !crate::smp::par_enabled() {
            return;
        }
        let me = crate::smp::cpu_id();
        if me >= MAX_CORES {
            return;
        }
        let targets = crate::smp::online_cpu_mask() & !(1u32 << me);
        if targets == 0 {
            return;
        }
        let mut m = targets;
        while m != 0 {
            let t = m.trailing_zeros() as usize;
            m &= m - 1;
            let ticket = CORES[t].mailbox.publish();
            PEND_SNAPS[me].0[t].store(ticket, Ordering::Relaxed);
        }
        CORES[me].pend_mask.fetch_or(targets, Ordering::Relaxed);
        CORES[me].pending.store(true, Ordering::Release);
        latch_set(me, LATCH_TLB);
        // 置请求 → 发送不可重排。
        core::sync::atomic::fence(Ordering::SeqCst);
        // SAFETY: MMIO 写（APIC ICR，经已登记的 IPI hook）；调用语境 IRQ 屏蔽。
        unsafe { crate::gic::send_sgi(crate::gic::SGI_TLB_SHOOTDOWN, crate::gic::SgiTarget::Others) };
        TX.fetch_add(1, Ordering::Relaxed);
    }

    /// 闩等待（per-CPU，支持 2..32 核与 `u32` 回绕安全回执校验；调用点必须零锁持有）。
    fn wait_pending(me: usize) {
        if me >= MAX_CORES {
            return;
        }
        let mut remaining = CORES[me].pend_mask.load(Ordering::Relaxed);
        CORES[me].waiting.store(true, Ordering::Release);
        let mut spins: u32 = 0;
        loop {
            // IRQ 屏蔽时内联消费本核邮箱（对飞自解）。
            if service_local(me) {
                CORES[me].self_resolve.fetch_add(1, Ordering::Relaxed);
            }
            // 只认自己在各目标核上发出的那一代，不把他核广播的回执当作自己的完成。
            let mut check = remaining;
            while check != 0 {
                let t = check.trailing_zeros() as usize;
                check &= check - 1;
                if CORES[t].mailbox.covered(PEND_SNAPS[me].0[t].load(Ordering::Relaxed)) {
                    remaining &= !(1u32 << t);
                }
            }
            if remaining == 0 {
                break;
            }
            spins = spins.wrapping_add(1);
            if spins >= 400_000_000 {
                panic!(
                    "tlbshoot: cpu{me} ack wait stuck rem={remaining:#x} ack={} tx={}",
                    CORES[remaining.trailing_zeros() as usize].mailbox.ack_count(),
                    TX.load(Ordering::Relaxed)
                );
            }
            core::hint::spin_loop();
        }
        CORES[me].waiting.store(false, Ordering::Release);
        CORES[me].pend_mask.store(0, Ordering::Relaxed);
        CORES[me].pending.store(false, Ordering::Release);
        latch_clear(me, LATCH_TLB);
    }

    /// dispatch 尾/切换窗等待点（零锁持有）。
    pub fn sched_exit_check() {
        let me = crate::smp::cpu_id();
        if me < MAX_CORES && CORES[me].pending.load(Ordering::Acquire) {
            wait_pending(me);
        }
    }

    /// 带自旋上限的闩等待（bring-up 探针用）：与 [`sched_exit_check`] 同语义，但
    /// 超过 `max_spins` 次自旋返回 `false` 而不是继续等——生产路径仍走无上限的
    /// `sched_exit_check`（它的 400M 自旋 panic 是 loud 兜底），探针用它把挂起变成
    /// 可诊断的 `false`。
    pub fn sched_exit_check_bounded(max_spins: u32) -> bool {
        let me = crate::smp::cpu_id();
        if me >= MAX_CORES || !CORES[me].pending.load(Ordering::Acquire) {
            return true;
        }
        let mut remaining = CORES[me].pend_mask.load(Ordering::Relaxed);
        CORES[me].waiting.store(true, Ordering::Release);
        let mut spins = 0u32;
        loop {
            if service_local(me) {
                CORES[me].self_resolve.fetch_add(1, Ordering::Relaxed);
            }
            let mut check = remaining;
            while check != 0 {
                let t = check.trailing_zeros() as usize;
                check &= check - 1;
                if CORES[t].mailbox.covered(PEND_SNAPS[me].0[t].load(Ordering::Relaxed)) {
                    remaining &= !(1u32 << t);
                }
            }
            if remaining == 0 {
                break;
            }
            spins = spins.saturating_add(1);
            if spins >= max_spins {
                CORES[me].waiting.store(false, Ordering::Release);
                STUCK_REMAINING.store(remaining, Ordering::Relaxed);
                return false;
            }
            core::hint::spin_loop();
        }
        CORES[me].waiting.store(false, Ordering::Release);
        CORES[me].pend_mask.store(0, Ordering::Relaxed);
        CORES[me].pending.store(false, Ordering::Release);
        latch_clear(me, LATCH_TLB);
        true
    }

    /// 上次 `sched_exit_check_bounded` 超时时的剩余目标掩码（0 = 未超时/已完成）。
    static STUCK_REMAINING: AtomicU32 = AtomicU32::new(0);
    pub fn stuck_remaining() -> u32 {
        STUCK_REMAINING.load(Ordering::Relaxed)
    }

    /// ASID 回卷：代数 +1（与取号同临界区）。
    pub fn roll_gen_bump() {
        ROLL_GEN.fetch_add(1, Ordering::Release);
    }

    /// ASID 回卷 quiesce 装闩：本核全量失效 + 广播 + 置待驱动闩。锁外调用。
    pub fn roll_quiesce_arm() {
        let generation = ROLL_GEN.load(Ordering::Acquire);
        flush_local_all();
        if !crate::smp::par_enabled() {
            berry_lkface::advance_generation(&QUIESCED_GEN, generation);
            return;
        }
        latch_set(crate::smp::cpu_id(), LATCH_ROLL);
        broadcast();
    }

    /// ASID 回卷 quiesce 驱动：循环「快照代数 → 广播 → 等回执 → QUIESCED 追平」。
    pub fn roll_quiesce_check() {
        let me = crate::smp::cpu_id();
        if me >= MAX_CORES || EXIT_LATCH[me].load(Ordering::Acquire) & LATCH_ROLL == 0 {
            return;
        }
        loop {
            let g = ROLL_GEN.load(Ordering::Acquire);
            if !berry_lkface::is_newer(g, QUIESCED_GEN.load(Ordering::Acquire)) {
                break;
            }
            broadcast();
            sched_exit_check();
            berry_lkface::advance_generation(&QUIESCED_GEN, g);
        }
        latch_clear(me, LATCH_ROLL);
    }

    /// dispatch 尾统一分诊：TLB 待等 / 回卷待驱动。
    pub fn exit_checks() {
        let l = exit_latch_read();
        if l & LATCH_TLB != 0 {
            sched_exit_check();
        }
        if l & LATCH_ROLL != 0 {
            roll_quiesce_check();
        }
    }

    /// 指定核回执批次计数（越界返 0）。
    pub fn ack_count(core: usize) -> u32 {
        CORES.get(core).map_or(0, |c| c.mailbox.ack_count())
    }
    /// SGI #2 实发计数（等价镜实证项：单核相恒 0）。
    pub fn tx_count() -> u32 {
        TX.load(Ordering::Relaxed)
    }
    /// 指定核内联自解次数（越界返 0）。
    pub fn self_resolve_count(core: usize) -> u32 {
        CORES.get(core).map_or(0, |c| c.self_resolve.load(Ordering::Relaxed))
    }
    /// 回卷代数。
    pub fn roll_gen() -> u32 {
        ROLL_GEN.load(Ordering::Acquire)
    }
    /// 已 quiesce 最高代数。
    pub fn quiesced_gen() -> u32 {
        QUIESCED_GEN.load(Ordering::Acquire)
    }

    /// 热插拔/测试：核 `cpu` 是否有未完成的击落请求。
    pub fn cpu_pending(cpu: usize) -> bool {
        CORES.get(cpu).map_or(false, |c| c.pending.load(Ordering::Acquire))
    }

    /// 本核上一轮广播的全部目标票是否已被覆盖（比 `ack_count` 严格：票在
    /// `service()` 内先于批次计数发布，`ack_count` 读可能落后一拍）。
    pub fn last_broadcast_covered() -> bool {
        let me = crate::smp::cpu_id();
        if me >= MAX_CORES {
            return true;
        }
        let mut t = 0;
        while t < MAX_CORES {
            let ticket = PEND_SNAPS[me].0[t].load(Ordering::Acquire);
            if ticket != 0 && !CORES[t].mailbox.covered(ticket) {
                return false;
            }
            t += 1;
        }
        true
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// ROLL_GEN 是进程级全局：并行测试里一个 bump 会让另一个测试的
        /// "代数已追平"断言看到更新的代（实抓 flake）。三个触代数的测试串行。
        static ROLL_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

        // host 面单核（无 topology hook）：广播短路零发送、零闩。
        #[test]
        fn single_core_broadcast_is_a_noop() {
            let _guard = ROLL_LOCK.lock().unwrap();
            let tx = tx_count();
            broadcast();
            assert_eq!(tx_count(), tx);
            assert_eq!(exit_latch_read() & LATCH_TLB, 0);
            assert!(!cpu_pending(0));
        }

        // 回卷 quiesce 单核路径：代数直接追平，不发 IPI。
        #[test]
        fn single_core_roll_quiesce_catches_up_without_ipi() {
            let _guard = ROLL_LOCK.lock().unwrap();
            let tx = tx_count();
            roll_gen_bump();
            roll_quiesce_arm();
            assert!(!berry_lkface::is_newer(roll_gen(), quiesced_gen()));
            assert_eq!(exit_latch_read() & LATCH_ROLL, 0);
            assert_eq!(tx_count(), tx);
        }

        // 收端对无请求的 SGI 只做防御性失效，不推进完成线。
        #[test]
        fn ack_without_request_keeps_completion_line() {
            let _guard = ROLL_LOCK.lock().unwrap();
            let before = ack_count(0);
            irq_ack();
            assert_eq!(ack_count(0), before);
        }
    }
}

// ---- F 组：IPI 面（`gic` 模块；aarch64 同模块名）。单核 v1 真语义：没有第二核可
// 发——berry-sched 的每个 `send_sgi` 调用点都在 `par_enabled()` 门后（单核恒
// false），结构性到不了；本面记「本应发出的 IPI」累计供遥测，不伪造投递。----

pub mod apic;

/// IPI 面（aarch64 同名；GICv2 的 SGI 号位在 x86 无对应设备——常量只作 sched
/// 调用点的标识）。单核无钩子时不投递、记累计；SMP/APIC 初始化后登记
/// `IpiHook` 即切换到真实投递，berry-sched 源码无需改动。
pub mod gic {
    use core::sync::atomic::{AtomicU64, Ordering};
    /// 重调度 IPI 号（aarch64 同值）。
    pub const SGI_RESCHEDULE: u8 = 1;
    /// TLB 击落 IPI 号（aarch64 同值）。
    pub const SGI_TLB_SHOOTDOWN: u8 = 2;
    /// IPI 目标（aarch64 同形）。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum SgiTarget {
        /// 按核位图（bit i = CPU i）。
        List(u32),
        /// 除本核外全部。
        Others,
        /// 仅发送核自身。
        Self_,
    }
    /// 只对调度层逻辑 SGI 号规范化。硬件 IDT 向量保留完整八位，见 [`crate::apic::ApicMap`]。
    #[inline]
    pub const fn canonical_id(id: u8) -> u8 {
        id & 0x0f
    }
    /// 按运行期在线位图解析目标；不触碰硬件，供 APIC/GIC 设备臂复用。
    ///
    /// `List` 会裁掉离线核；`Others` 排除 `cpu_id`；`Self_` 只保留本核在线位。
    /// 这层特意接受任意稀疏 u32 位图，大小核/大中小核只影响上层拓扑与容量，
    /// 不改变 IPI 目标编码。
    #[inline]
    pub const fn target_mask(target: SgiTarget, online_mask: u32, cpu_id: usize) -> u32 {
        let self_bit = if cpu_id < 32 { 1u32 << cpu_id } else { 0 };
        match target {
            SgiTarget::List(mask) => mask & online_mask,
            SgiTarget::Others if self_bit & online_mask != 0 => online_mask & !self_bit,
            SgiTarget::Others => 0,
            SgiTarget::Self_ => online_mask & self_bit,
        }
    }
    /// 位图中的编号仅为逻辑核号；物理 APIC 号及硬件向量由 [`crate::apic::ApicMap`] 解析。
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct IpiRoute {
        pub sgi: u8,
        pub destinations: u32,
    }

    #[inline]
    pub const fn route(sgi: u8, target: SgiTarget, online_mask: u32, cpu_id: usize) -> IpiRoute {
        IpiRoute {
            sgi: canonical_id(sgi),
            destinations: target_mask(target, online_mask, cpu_id),
        }
    }

    /// IPI 设备层真实投递钩子：返回是否接受投递。
    ///
    /// x86 v1 无 APIC 时保持 None；未来 SMP/APIC bring-up 只需在设备初始化后
    /// `set_ipi_hook(Some(apic_send_sgi))`，调度器的 `send_sgi` ABI 无需改动。
    pub type IpiHook = fn(id: u8, target: SgiTarget) -> bool;
    static IPI_HOOK: AtomicU64 = AtomicU64::new(0);
    static SENT_WOULD: AtomicU64 = AtomicU64::new(0);

    /// 登记/清除真实 IPI 臂（boot/SMP 单写点）。
    pub fn set_ipi_hook(hook: Option<IpiHook>) {
        let addr = hook.map_or(0, |f| f as usize as u64);
        IPI_HOOK.store(addr, Ordering::Release);
    }

    /// 发 IPI（aarch64 同名同签名）。有真实钩子时转发；无钩子单核回退为
    ///「本应发出」累计并返回 false。
    pub unsafe fn send_sgi(id: u8, target: SgiTarget) -> bool {
        let addr = IPI_HOOK.load(Ordering::Acquire) as usize;
        if addr != 0 {
            // SAFETY: 槽只由 set_ipi_hook 写入真实 `fn(u8,SgiTarget)->bool` 地址。
            let hook: IpiHook = unsafe { core::mem::transmute::<usize, IpiHook>(addr) };
            return hook(canonical_id(id), target);
        }
        SENT_WOULD.fetch_add(1, Ordering::Relaxed);
        false
    }

    /// 「本应发出」的 IPI 累计（无真实钩子时的单核观测面）。
    pub fn sgi_would_send_total() -> u64 {
        SENT_WOULD.load(Ordering::Relaxed)
    }
}

// ---- D 组：上下文切换面（`task` 模块 + `trap::TrapFrame` + `smp::sec_park_ctx`）。
// 形状在 crate（host 可钉），切换臂的 asm 在内核 bin（经 `set_context_switch_hooks`
// 登记）——crate 不含 global_asm，保 host 可测。----

/// 任务上下文面（aarch64 同模块名 `hal::task`）。
pub mod task {
    use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    /// x86 任务上下文——SysV 协作式切换的最小契约集：callee-saved GP（rbx/rbp/
    /// r12..r15）+ rsp。字段序 = 内存升序，与 bin 的 `context_switch` asm 偏移逐
    /// 一对齐（0..=48 × 8B）。不保存 caller-saved（调用边界本就可破坏）、不保存
    /// XMM（builtin target 软浮点，内核二进制零 xmm 指令）、不保存 rflags（协作式
    /// 切换共享中断使能态）。
    #[repr(C)]
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct TaskContext {
        /// 新任务首切时 = entry（参向量槽 0）。
        pub rbx: u64,
        pub rbp: u64,
        /// 新任务首切时 = arg（参向量槽 1）。
        pub r12: u64,
        pub r13: u64,
        pub r14: u64,
        pub r15: u64,
        /// 保存点 = call 压入的返回地址槽——切回时 ret 弹它在此续行；新任务 =
        /// 其栈顶的 trampoline 槽。
        pub rsp: u64,
        /// 本任务内核栈顶（P7-x16）：切换臂在载入 next 前把它写进 `TSS.rsp0`——
        /// CPL3 来源的中断/系统调用桩据此落到**本任务自己的**内核栈（aarch64 的
        /// SP_EL1 随任务走的对位面；不随任务走 = 第二个用户任务的中断帧会盖掉第一个
        /// 的）。内核任务不用但同样填真值；IDLE 填 boot 共享核栈顶。
        pub kstack_top: u64,
    }
    const _: () = {
        assert!(core::mem::size_of::<TaskContext>() == 64);
        assert!(core::mem::align_of::<TaskContext>() == 8);
        assert!(core::mem::offset_of!(TaskContext, rbx) == 0);
        assert!(core::mem::offset_of!(TaskContext, rbp) == 8);
        assert!(core::mem::offset_of!(TaskContext, r12) == 16);
        assert!(core::mem::offset_of!(TaskContext, r13) == 24);
        assert!(core::mem::offset_of!(TaskContext, r14) == 32);
        assert!(core::mem::offset_of!(TaskContext, r15) == 40);
        assert!(core::mem::offset_of!(TaskContext, rsp) == 48);
        assert!(core::mem::offset_of!(TaskContext, kstack_top) == 56);
    };

    /// 任务入口 trampoline（bin 的 asm 符号——extern 块声明即 unsafe fn，只取地址）：
    /// `mov %r12, %rdi; jmp *%rbx`——把参向量落到 SysV 首参后跳 entry。地址经
    /// [`set_entry_trampolines`] 登记。
    pub type EntryTrampoline = unsafe extern "C" fn() -> !;

    static KERNEL_TRAMPOLINE: AtomicU64 = AtomicU64::new(0);
    static USER_TRAMPOLINE: AtomicU64 = AtomicU64::new(0);
    static BAD_RET: AtomicU64 = AtomicU64::new(0);

    /// 登记三枚 bin 侧地址：内核任务 trampoline、用户任务 trampoline（`iretq`）、
    /// 伪返回地址（ud2 gadget）。boot 单线程窗调用；未登记即 new_* 是合约违反。
    pub fn set_entry_trampolines(kernel: EntryTrampoline, user: EntryTrampoline, bad_ret: usize) {
        KERNEL_TRAMPOLINE.store(kernel as usize as u64, Ordering::Release);
        USER_TRAMPOLINE.store(user as usize as u64, Ordering::Release);
        BAD_RET.store(bad_ret as u64, Ordering::Release);
    }

    impl TaskContext {
        /// 零值（静态未初始化上下文占位——被首次 switch 覆盖的 idle / main）。
        pub const ZERO: TaskContext = TaskContext {
            rbx: 0,
            rbp: 0,
            r12: 0,
            r13: 0,
            r14: 0,
            r15: 0,
            rsp: 0,
            kstack_top: 0,
        };

        /// 新内核线程初始上下文（aarch64 同名同签名）：栈顶 16B = [trampoline]
        /// [伪返回地址]；参向量 rbx=entry、r12=arg。首次切回：switch 的 ret 弹
        /// trampoline（rsp 此后 ≡ 8 mod 16，与真 call 入口同形），trampoline 把 arg
        /// 落 rdi 后跳 entry；entry 按契约 `-> !`，意外 ret → ud2 loud。
        /// `kstack_top` 须 16 字节对齐（SysV 入口假设）。
        ///
        /// # Panics
        /// trampoline 未登记或 `kstack_top` 未 16 对齐。
        pub fn new_kernel(entry: extern "C" fn(usize) -> !, arg: usize, kstack_top: usize) -> TaskContext {
            let (tramp, bad) = trampolines();
            assert!(kstack_top & 0xF == 0, "kstack_top 必须 16 字节对齐");
            // SAFETY: 调用方合同——kstack_top 是可用内核栈顶（下方 ≥16B 可写）；boot/派发单写者。
            unsafe { Self::assemble_at(kstack_top, tramp, bad, entry as usize as u64, arg as u64) }
        }

        /// 新用户线程初始上下文（aarch64 同名同签名）：x86 用户态入口 = iretq 帧。
        /// 栈顶向下（高→低）：[ss=0x23][rsp=sp0_va][rflags=IF][cs=0x1B][rip=entry_va]
        /// [user trampoline]——任务首切 ret 弹 trampoline（rsp 指向 rip 槽），
        /// trampoline 把参向量落 SysV 寄存器（rdi=rbx=arg、rsi=r12=arg1、
        /// rdx/r13、rcx/r14、r8/r15…=tls）后 `iretq` 进 CPL3。无伪返回槽：用户
        /// 态不经 ret 回内核。两个栈顶均须 16 对齐。
        ///
        /// **未经硬件自证**：x86 用户任务出生路径待 berry-sched 为 x86_64 链接运行
        /// 时在 QEMU 钉板；本函数只钉栈排布形状（host 测试）。
        ///
        /// # Panics
        /// trampoline 未登记或任一栈顶未 16 对齐。
        pub fn new_user(
            entry_va: usize,
            arg: usize,
            arg1: usize,
            tls: [usize; 4],
            sp0_va: usize,
            kstack_top: usize,
        ) -> TaskContext {
            let (user, _) = trampolines_user();
            assert!(kstack_top & 0xF == 0, "kstack_top 必须 16 字节对齐");
            assert!(sp0_va & 0xF == 0, "用户栈顶必须 16 字节对齐");
            // SAFETY: 调用方合同——kstack_top 下方 ≥48B 可写；单写者。
            unsafe {
                let sp = (kstack_top - 48) as *mut u64;
                sp.write_volatile(user);
                sp.add(1).write_volatile(entry_va as u64);
                sp.add(2).write_volatile(0x1B);
                sp.add(3).write_volatile(RFLAGS_IF_VALUE);
                sp.add(4).write_volatile(sp0_va as u64);
                sp.add(5).write_volatile(0x23);
                TaskContext {
                    rbx: arg as u64,
                    r12: arg1 as u64,
                    rbp: tls[0] as u64,
                    r13: tls[1] as u64,
                    r14: tls[2] as u64,
                    r15: tls[3] as u64,
                    rsp: sp as u64,
                    kstack_top: kstack_top as u64,
                }
            }
        }

        /// 栈顶排布公共体：写 [trampoline][bad_ret]，参向量落 rbx/r12。
        ///
        /// # Safety
        /// `kstack_top - 16..kstack_top` 可写；单写者。
        #[inline]
        unsafe fn assemble_at(kstack_top: usize, tramp: u64, bad: u64, entry: u64, arg: u64) -> TaskContext {
            let sp = (kstack_top - 16) as *mut u64;
            sp.write_volatile(tramp);
            sp.add(1).write_volatile(bad);
            TaskContext {
                rbx: entry,
                r12: arg,
                rsp: sp as u64,
                kstack_top: kstack_top as u64,
                ..TaskContext::ZERO
            }
        }
    }

    /// 用户态 rflags 初值（IF 开）——与 `crate::RFLAGS_IF_BIT` 同位。
    pub const RFLAGS_IF_VALUE: u64 = 0x200;

    fn trampolines() -> (u64, u64) {
        let t = KERNEL_TRAMPOLINE.load(Ordering::Acquire);
        let b = BAD_RET.load(Ordering::Acquire);
        assert!(t != 0 && b != 0, "task::set_entry_trampolines 未登记（new_kernel 前置）");
        (t, b)
    }

    fn trampolines_user() -> (u64, u64) {
        let t = USER_TRAMPOLINE.load(Ordering::Acquire);
        let b = BAD_RET.load(Ordering::Acquire);
        assert!(t != 0 && b != 0, "task::set_entry_trampolines 未登记（new_user 前置）");
        (t, b)
    }

    /// 切换臂钩子形状：保存 cur 的 callee-saved+rsp 进 *cur，载入 *next 同名并 ret
    ///（bin 的 asm）。`prev_on_cpu` 非空时须在保存完成后 release 写 0（x86 TSO 下
    /// 单字节 store 即 release）。
    pub type SwitchHook = unsafe extern "C" fn(prev: *mut TaskContext, next: *const TaskContext, prev_on_cpu: *const AtomicBool);
    static SWITCH_HOOK: AtomicU64 = AtomicU64::new(0);

    /// 登记切换臂（boot 单线程窗；未登记即切换是合约违反——panic）。
    pub fn set_context_switch_hook(hook: SwitchHook) {
        SWITCH_HOOK.store(hook as usize as u64, Ordering::Release);
    }

    #[inline]
    fn switch_hook() -> SwitchHook {
        let a = SWITCH_HOOK.load(Ordering::Acquire) as usize;
        assert!(a != 0, "task::set_context_switch_hook 未登记（切换前置）");
        // SAFETY: 槽只由 set_context_switch_hook 写入真实 SwitchHook 地址。
        unsafe { core::mem::transmute::<usize, SwitchHook>(a) }
    }

    /// 切换（aarch64 同名同签名；`prev_on_cpu` 为空 → 臂侧跳过 release 写）。
    ///
    /// # Safety
    /// IRQ 屏蔽窗；prev 指向当前任务上下文、next 指向有效上下文及其栈。
    pub unsafe fn context_switch_release(
        prev: *mut TaskContext,
        next: *const TaskContext,
        prev_on_cpu: *const core::sync::atomic::AtomicBool,
    ) {
        switch_hook()(prev, next, prev_on_cpu)
    }

    /// 切换（无 on_cpu 释放）。
    ///
    /// # Safety
    /// 同 [`context_switch_release`]。
    pub unsafe fn context_switch(prev: *mut TaskContext, next: *const TaskContext) {
        switch_hook()(prev, next, core::ptr::null())
    }
}

/// 异常帧类型（aarch64 同模块名 `hal::trap::TrapFrame`）。x86 = CPU 中断门压入
/// 的五项全形；CPL0 来源后两项（rsp/ss）不属于帧、CPL3 来源才有——按 cs 判读。
/// 今日 berry-sched 三处 tick 入口的帧参数均未消费，本类型只立形状。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TrapFrame {
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
    pub rsp: u64,
    pub ss: u64,
}
const _: () = assert!(core::mem::size_of::<TrapFrame>() == 40);

/// 异常面（aarch64 同模块名）。
pub mod trap {
    pub use super::TrapFrame;
}

// ---- 控制台 face（注册式钩子；P7-x8 G 组）——aarch64 在 crate 根提供
// `uart_puts / uart_put_dec / uart_put_hex64`（MMIO 直写），berry-sched 约 85 处
// 诊断行经 `hal::uart_*` 消费。x86 本 crate 保持纯 Rust、host 可测：不自带
// 任何 I/O 臂，内核 bin 在 boot 早期把串口写函数注册进来；未注册 = 静默
//（不丢调度语义——诊断行是旁路）。数制装配单源 berry-numface（与 aarch64 HAL
// 同引，字节序逐位一致）。----

/// 控制台写字节串钩子形状（内核 bin 注册；须是可在 IRQ 语境调用的纯写函数）。
pub type UartWriteHook = fn(&[u8]);

/// 钩子槽（fn 指针存地址；0 = 未注册）。boot 单写点，此后只读。
static UART_HOOK: AtomicU64 = AtomicU64::new(0);

/// 注册 / 注销控制台钩子（None = 静默）。boot 单线程窗调用。
pub fn set_uart_hook(hook: Option<UartWriteHook>) {
    let addr = match hook {
        Some(f) => f as usize as u64,
        None => 0,
    };
    UART_HOOK.store(addr, Ordering::Release);
}

#[inline]
fn uart_hook() -> Option<UartWriteHook> {
    let addr = UART_HOOK.load(Ordering::Acquire) as usize;
    if addr == 0 {
        None
    } else {
        // SAFETY: 槽只由 set_uart_hook 写入一个真实的 `fn(&[u8])` 地址（非零即合法）。
        Some(unsafe { core::mem::transmute::<usize, UartWriteHook>(addr) })
    }
}

/// 控制台写字节串（aarch64 同名同签名；未注册钩子时静默）。
pub fn uart_puts(s: &[u8]) {
    if let Some(f) = uart_hook() {
        f(s);
    }
}

/// u64 十进制（无符号无前导零；aarch64 同名——装配单源 numface）。
pub fn uart_put_dec(v: u64) {
    let mut buf = [0u8; berry_numface::DEC64_MAX_DIGITS];
    let n = berry_numface::write_dec_u64(v, &mut buf);
    uart_puts(&buf[..n]);
}

/// u64 十六进制（固定 16 位小写、无 0x；aarch64 同名——装配单源 numface）。
pub fn uart_put_hex64(v: u64) {
    let mut buf = [0u8; 16];
    let n = berry_numface::write_hex64_lower(v, &mut buf);
    uart_puts(&buf[..n]);
}

// ---- IRQ 帧尾（P7-x6）：CPU 中断门压入的 `[rip][cs][rflags][/rsp][/ss]` 前
// 三项——timer_isr 桩在 `call x86_timer_irq` 前以 `lea 8(%rbp), %rdi` 把它
// 作为首参递入（rbp = 桩的帧指针，8(%rbp) 恰是 CPU 帧的 rip 槽）。同 CPL
// 来源 CPU 不压 rsp/ss、CPL3 来源追加——两者前三项同位，本形状对两种来源
// 都成立。它是将来 x86 TrapFrame 的最小核：调度 tick 入口今天不消费帧内容
//（berry-sched `on_irq_tick` 的帧参数未用），先把「帧确实到手且形状可信」
// 钉成机器断言。----

/// 中断帧尾（内存升序 = CPU 压栈序）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IrqFrameTail {
    pub rip: u64,
    pub cs: u64,
    pub rflags: u64,
}

/// 内核代码段选择子（GDT 0x08）。
pub const CS_KERNEL: u64 = 0x08;
/// 用户代码段选择子（GDT 0x18 | RPL3）。
pub const CS_USER: u64 = 0x1B;
/// sysret 落点的用户代码选择子（STAR[47:32]+0x10 = 0x18+0x10 = 0x2B——P7-x17：0x28 处
/// 须是 64 位用户代码描述符；原 TSS 描述符占位时 iretq 回用户 #GP(0x28)）。
pub const CS_USER_SYSRET: u64 = 0x2B;
/// RFLAGS.IF。
pub const RFLAGS_IF: u64 = 0x200;
/// link-x86.ld 把内核放在所有 CPL3 窗口之后，代码最多 1 MiB（链接断言）。
pub const TEXT_BASE: u64 = 0x0200_0000;
pub const TEXT_LIMIT: u64 = TEXT_BASE + 0x10_0000;
/// 用户程序拷贝范围 `[0x200000, 0x300000)`。
pub const USER_BASE: u64 = 0x20_0000;
pub const USER_LIMIT: u64 = 0x30_0000;

/// 帧形状判据：cs 与 rip 的配对可信（内核段配内核文本 / 用户段配用户拷贝
/// 区），且被打断现场 IF=1（boot 起 `sti` 后不再关）。
pub const fn irq_frame_plausible(f: &IrqFrameTail) -> bool {
    let cs_rip_ok = (f.cs == CS_KERNEL && f.rip >= TEXT_BASE && f.rip < TEXT_LIMIT)
        || ((f.cs == CS_USER || f.cs == CS_USER_SYSRET) && f.rip >= USER_BASE && f.rip < USER_LIMIT);
    cs_rip_ok && (f.rflags & RFLAGS_IF) != 0
}

static FRAME_RIP: AtomicU64 = AtomicU64::new(0);
static FRAME_CS: AtomicU64 = AtomicU64::new(0);
static FRAME_RFLAGS: AtomicU64 = AtomicU64::new(0);
static FRAME_ALL_OK: AtomicBool = AtomicBool::new(true);

/// PIT IRQ0 进入调度面的唯一入口（ISR 语境、IF=0）。`frame` 由 timer_isr 桩
/// 递入（CPU 中断帧尾）。接共享 scheduler 时只替换此函数体——接线目标是
/// `berry_sched::scheduler_tick_entry_bare()`（帧无关 tick 入口：`on_irq_tick`
/// 的帧参数本就未用，x86 不需要伪造一个 aarch64 `TrapFrame`）。
///
/// # Safety
/// `frame` 须指向当前 ISR 栈上有效的 CPU 中断帧尾（桩保证）。
#[inline]
pub unsafe fn on_tick_boundary(frame: *const IrqFrameTail) {
    TICK_BOUNDARY_HITS.fetch_add(1, Ordering::Relaxed);
    if let Some(f) = frame.as_ref() {
        if !irq_frame_plausible(f) {
            FRAME_ALL_OK.store(false, Ordering::Relaxed);
        }
        FRAME_RIP.store(f.rip, Ordering::Relaxed);
        FRAME_CS.store(f.cs, Ordering::Relaxed);
        FRAME_RFLAGS.store(f.rflags, Ordering::Relaxed);
    } else {
        FRAME_ALL_OK.store(false, Ordering::Relaxed);
    }
}

#[inline]
pub fn tick_boundary_count() -> u64 {
    TICK_BOUNDARY_HITS.load(Ordering::Acquire)
}

/// 帧观测读口（自检用）：（全拍可信, 末帧 rip, 末帧 cs, 末帧 rflags）。
pub fn last_irq_frame() -> (bool, u64, u64, u64) {
    (
        FRAME_ALL_OK.load(Ordering::Acquire),
        FRAME_RIP.load(Ordering::Acquire),
        FRAME_CS.load(Ordering::Acquire),
        FRAME_RFLAGS.load(Ordering::Acquire),
    )
}

/// 自检快照（纯读；boot 冒烟打印用）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub online: u32,
    pub schedulable: u32,
    pub reap_target: u32,
    pub nr_cpus: usize,
    pub cpu_id: usize,
    pub phase0: CpuPhase,
    pub phase1: CpuPhase,
    pub epoch0: u64,
    pub epoch_other: u64,
    pub ticks: u64,
    pub frame_all_ok: bool,
    pub last_rip: u64,
    pub last_cs: u64,
    pub last_rflags: u64,
}

pub fn snapshot() -> Snapshot {
    let (frame_all_ok, last_rip, last_cs, last_rflags) = last_irq_frame();
    Snapshot {
        online: online_cpu_mask(),
        schedulable: schedulable_cpu_mask(),
        reap_target: reap_target_cpu_mask(),
        nr_cpus: nr_cpus(),
        cpu_id: cpu_id(),
        phase0: cpu_phase(0),
        phase1: cpu_phase(1),
        epoch0: cpu_phase_epoch(0),
        epoch_other: cpu_phase_epoch(1),
        ticks: tick_boundary_count(),
        frame_all_ok,
        last_rip,
        last_cs,
        last_rflags,
    }
}

/// 自检谓词（纯函数；`min_ticks` 由调用方按冒烟阶段给）：
/// 三掩码恰为 `{CPU0}`、单核、本核 0、CPU0 Online 且不可下线、他核 Offline
/// 且代际 0、tick 边界计数达到下限；IRQ 帧面：全拍形状可信、末帧来自内核
/// 文本（CPL0 自检阶段）且被打断现场 IF=1。
pub fn selfcheck_ok(s: &Snapshot, min_ticks: u64) -> bool {
    s.online == MASK_CPU0
        && s.schedulable == MASK_CPU0
        && s.reap_target == MASK_CPU0
        && s.nr_cpus == 1
        && s.cpu_id == 0
        && s.phase0 == CpuPhase::Online
        && s.phase1 == CpuPhase::Offline
        && s.epoch_other == 0
        && !begin_cpu_offline(0)
        && !begin_cpu_offline(1)
        && !mark_cpu_quiesced(0)
        && !finish_cpu_offline(0)
        && !republish_cpu_online(1)
        && !par_enabled()
        && s.ticks >= min_ticks
        && s.frame_all_ok
        && s.last_cs == CS_KERNEL
        && s.last_rip >= TEXT_BASE
        && s.last_rip < TEXT_LIMIT
        && (s.last_rflags & RFLAGS_IF) != 0
}

// 静态形状钉板（编译期）：阶段编码与 aarch64 同值；位图口径同宽；帧尾形状
// 24B 无填充（CPU 压栈序即内存升序）。
const _: () = {
    assert!(CpuPhase::Online as u8 == 0);
    assert!(CpuPhase::Draining as u8 == 1);
    assert!(CpuPhase::Quiesced as u8 == 2);
    assert!(CpuPhase::Offline as u8 == 3);
    assert!(MAX_CPUS == 32);
    assert!(MAX_CPUS_V2 == MAX_CPUS);
    assert!(MASK_CPU0 == 1);
    assert!(core::mem::size_of::<IrqFrameTail>() == 24);
    assert!(core::mem::offset_of!(IrqFrameTail, rip) == 0);
    assert!(core::mem::offset_of!(IrqFrameTail, cs) == 8);
    assert!(core::mem::offset_of!(IrqFrameTail, rflags) == 16);
    assert!(USER_BASE < USER_LIMIT && USER_LIMIT <= TEXT_BASE && TEXT_BASE < TEXT_LIMIT);
};

#[cfg(test)]
mod tests {
    use super::*;
    use core::sync::atomic::AtomicU32;
    /// 触碰全局影子/钩子槽（IF_SHADOW、IRQ/idle 钩子）的测试串行化——Rust 测试
    /// 默认并行，这些静态面没有按测试隔离。
    static FACE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    static IPI_CAPTURE: AtomicU64 = AtomicU64::new(0);
    static PERF_HOOK_CALLS: AtomicU64 = AtomicU64::new(0);
    static PERF_HOOK_CAP: AtomicU32 = AtomicU32::new(512);
    static PERF_HOOK_THERMAL: AtomicU32 = AtomicU32::new(128);
    static PERF_HOOK_FREQ: AtomicU32 = AtomicU32::new(768);
    static INTERLEAVE_ONCE: AtomicBool = AtomicBool::new(false);

    fn sparse_perf_topology() -> smp::CpuTopology {
        smp::CpuTopology { online_mask: 0b11, cpu_id: 0 }
    }

    #[test]
    fn cpu_mask_for_count_pins_all_boundaries() {
        assert_eq!(smp::cpu_mask_for_count(0), 0);
        assert_eq!(smp::cpu_mask_for_count(1), 1);
        assert_eq!(smp::cpu_mask_for_count(31), 0x7fff_ffff);
        assert_eq!(smp::cpu_mask_for_count(32), u32::MAX);
        assert_eq!(smp::cpu_mask_for_count(33), u32::MAX);
    }

    #[test]
    fn x86_psci_face_is_explicitly_absent() {
        assert!(!psci::cpu_suspend_ok());
        assert_eq!(psci::cstate_power_state(1), None);
        assert!(!psci::power_state_is_standby(0));
        assert_eq!(psci::cpu_suspend_hvc(0, 0), -1);
        assert_eq!(psci::cpu_suspend_pd(0, 0), -1);
        assert_eq!(psci::suspend_entry_pa(), 0);
    }

    fn offline_perf_topology() -> smp::CpuTopology {
        smp::CpuTopology { online_mask: 1, cpu_id: 0 }
    }

    fn sampled_perf(cpu: u32) -> smp::CpuPerf {
        PERF_HOOK_CALLS.fetch_add(1, Ordering::Relaxed);
        if cpu == 1 {
            smp::CpuPerf {
                capacity: PERF_HOOK_CAP.load(Ordering::Relaxed),
                thermal_pressure: PERF_HOOK_THERMAL.load(Ordering::Relaxed),
                freq_scale: PERF_HOOK_FREQ.load(Ordering::Relaxed),
            }
        } else {
            smp::CpuPerf::nominal()
        }
    }

    fn interleaving_perf(cpu: u32) -> smp::CpuPerf {
        let sample = sampled_perf(cpu);
        if cpu == 1 && INTERLEAVE_ONCE.swap(false, Ordering::AcqRel) {
            // 与 pending 相同的值也必须推进序列；读者不可只按字段值
            // 判断并误清这次新写。
            smp::set_freq_scale(cpu, sample.freq_scale);
        }
        sample
    }

    /// 拓扑常量面：三掩码恰 {CPU0}、单核、本核 0、无副核参与门、位图口径 32。
    #[test]
    fn single_core_topology_pinned() {
        let _guard = FACE_LOCK.lock().unwrap();
        smp::set_topology_hook(None);
        assert_eq!((online_cpu_mask(), schedulable_cpu_mask(), reap_target_cpu_mask()), (1, 1, 1));
        assert_eq!(nr_cpus(), 1);
        assert_eq!(cpu_id(), 0);
        assert!(!par_enabled());
        assert_eq!(MAX_CPUS, 32);
        assert_eq!(MAX_CPUS_V2, MAX_CPUS, "aarch64 同名别名同值");

        fn sparse_topology() -> smp::CpuTopology {
            smp::CpuTopology { online_mask: 0b1011, cpu_id: 3 }
        }
        fn sparse_topology_cpu0() -> smp::CpuTopology {
            smp::CpuTopology { online_mask: 0b1011, cpu_id: 0 }
        }
        smp::set_topology_hook(Some(sparse_topology));
        assert_eq!(online_cpu_mask(), 0b1011);
        assert_eq!(schedulable_cpu_mask(), 0b1011);
        assert_eq!(reap_target_cpu_mask(), 0b1011);
        assert_eq!(nr_cpus(), 3);
        assert_eq!(cpu_id(), 3);
        assert!(par_enabled());
        assert_eq!(cpu_phase(1), CpuPhase::Online);
        assert_eq!(cpu_phase(2), CpuPhase::Offline);
        assert_eq!(cpu_phase(3), CpuPhase::Online);
        let old_current3 = cpu_current_set_raw_kt(3, 0x33_0000);
        assert_eq!(old_current3, 0, "动态副核CURRENT初值");
        assert_eq!(cpu_current_raw(3), 0x33_0000);
        let park3 = smp::sec_park_ctx();
        smp::set_topology_hook(Some(sparse_topology_cpu0));
        let park0 = smp::sec_park_ctx();
        assert_ne!(park0, park3, "每核park上下文不得互盖");
        smp::set_topology_hook(Some(sparse_topology));
        let e3 = cpu_phase_epoch(3);
        assert!(begin_cpu_offline(3));
        assert_eq!(cpu_phase(3), CpuPhase::Draining);
        assert_eq!(schedulable_cpu_mask(), 0b0011, "Draining核不接新任务");
        assert_eq!(reap_target_cpu_mask(), 0b1011, "Draining核仍可排水");
        assert_eq!(cpu_phase_epoch(3), e3 + 1);
        assert!(mark_cpu_quiesced(3));
        assert_eq!(cpu_phase(3), CpuPhase::Quiesced);
        assert_eq!(reap_target_cpu_mask(), 0b0011, "Quiesced核不再接REAPQ");
        assert!(finish_cpu_offline(3));
        assert_eq!(cpu_phase(3), CpuPhase::Offline);
        assert_eq!(online_cpu_mask(), 0b0011, "完成下线清有效在线位");
        assert!(republish_cpu_online(3));
        assert_eq!(cpu_phase(3), CpuPhase::Online);
        assert_eq!(online_cpu_mask(), 0b1011, "重新发布恢复在线位");
        assert_eq!(cpu_current_set_raw_kt(3, 0), 0x33_0000);
        smp::set_topology_hook(None);
        assert_eq!(online_cpu_mask(), 1, "注销hook回单核");
    }

    /// 生命周期：CPU0 Online 不可下线、四转换口恒 false（含越界核号）、他核
    /// Offline 且代际 0、代际推进恰 +1 递增（相对断言——静态面与别的测试共享）。
    #[test]
    fn lifecycle_transitions_pinned() {
        let _guard = FACE_LOCK.lock().unwrap();
        smp::set_topology_hook(None);
        assert_eq!(cpu_phase(0), CpuPhase::Online);
        // The epoch statics are shared with tests that do not take FACE_LOCK
        // (per_cpu_slots / sparse_telemetry bump them), so pin the invariant
        // this test owns — Offline CPUs never advance their epoch here — not
        // an absolute value that depends on test execution order.
        let offlines = [1usize, 2, 31, 32, usize::MAX];
        let epochs_before: [u64; 5] = offlines.map(cpu_phase_epoch);
        for (i, &cpu) in offlines.iter().enumerate() {
            assert_eq!(cpu_phase(cpu), CpuPhase::Offline, "cpu={cpu}");
            assert_eq!(cpu_phase_epoch(cpu), epochs_before[i], "cpu={cpu}");
        }
        for cpu in [0usize, 1, 31, 32, usize::MAX] {
            assert!(!begin_cpu_offline(cpu), "cpu={cpu}");
            assert!(!mark_cpu_quiesced(cpu), "cpu={cpu}");
            assert!(!finish_cpu_offline(cpu), "cpu={cpu}");
            assert!(!republish_cpu_online(cpu), "cpu={cpu}");
        }
        // fixture：强设 phase 推进代际；恢复 Online 再推进一次。
        let e_f0 = cpu_phase_epoch(0);
        let old_ph = set_phase_kt(0, CpuPhase::Draining);
        assert_eq!(old_ph, CpuPhase::Online);
        assert_eq!(cpu_phase(0), CpuPhase::Draining);
        assert_eq!(cpu_phase_epoch(0), e_f0.wrapping_add(1), "转换 +1");
        let e_f1 = cpu_phase_epoch(0);
        set_phase_kt(0, CpuPhase::Draining);
        assert_eq!(cpu_phase_epoch(0), e_f1, "同值重设不推代际");
        assert_eq!(set_phase_kt(1, CpuPhase::Online), CpuPhase::Offline, "他核 fixture 忽略");
        let old_cur = cpu_current_set_raw_kt(0, 0);
        assert_eq!(old_cur, 0, "boot 前 CURRENT 空");
        cpu_current_set_raw_kt(0, 0x1234_5000);
        assert_eq!(cpu_current_raw(0), 0x1234_5000);
        cpu_current_set_raw_kt(0, old_cur);
        assert_eq!(set_phase_kt(0, CpuPhase::Online), CpuPhase::Draining);
        assert_eq!(cpu_phase(0), CpuPhase::Online, "测试序末尾恢复");
        assert_eq!(cpu_phase_epoch(0), e_f1.wrapping_add(1));
        let e_pub = cpu_phase_epoch(0);
        publish_cpu_online(0);
        publish_cpu_online(1);
        assert_eq!(cpu_phase_epoch(0), e_pub, "再发布已在线核不推代际（非转换）");
        assert_eq!(cpu_phase(0), CpuPhase::Online);
        assert_eq!(cpu_phase(1), CpuPhase::Offline, "无 bring-up 路径：他核不得被他发布上线");
        assert_eq!(online_cpu_mask(), 1);
        let e0 = cpu_phase_epoch(0);
        let e1 = note_phase_epoch_bump_kt();
        let e2 = note_phase_epoch_bump_kt();
        assert_eq!(e1, e0.wrapping_add(1), "推进恰 +1");
        assert_eq!(e2, e1.wrapping_add(1), "再推进恰 +1");
        assert_eq!(cpu_phase_epoch(0), e2);
    }

    /// 帧尾形状判据真值表：cs/rip 配对 + IF 位；边界两侧各钉一枚。
    #[test]
    fn irq_frame_plausible_truth_table() {
        let k = IrqFrameTail { rip: TEXT_BASE, cs: CS_KERNEL, rflags: RFLAGS_IF };
        assert!(irq_frame_plausible(&k));
        assert!(irq_frame_plausible(&IrqFrameTail { rip: TEXT_LIMIT - 1, ..k }));
        assert!(!irq_frame_plausible(&IrqFrameTail { rip: TEXT_LIMIT, ..k }), "内核段配到范围外 rip 须拒");
        assert!(!irq_frame_plausible(&IrqFrameTail { rip: TEXT_BASE - 1, ..k }));
        assert!(!irq_frame_plausible(&IrqFrameTail { rflags: 0, ..k }), "被打断现场 IF=0 须拒（boot 起 sti）");
        let u = IrqFrameTail { rip: USER_BASE, cs: CS_USER, rflags: RFLAGS_IF };
        assert!(irq_frame_plausible(&u));
        assert!(irq_frame_plausible(&IrqFrameTail { rip: USER_LIMIT - 1, ..u }));
        assert!(!irq_frame_plausible(&IrqFrameTail { rip: USER_LIMIT, ..u }));
        assert!(!irq_frame_plausible(&IrqFrameTail { cs: CS_KERNEL, ..u }), "内核段配用户 rip 须拒");
        assert!(!irq_frame_plausible(&IrqFrameTail { cs: CS_USER, ..k }), "用户段配内核 rip 须拒");
        assert!(irq_frame_plausible(&IrqFrameTail { cs: CS_USER_SYSRET, ..u }), "sysret 落点选择子须可信");
        assert!(!irq_frame_plausible(&IrqFrameTail { cs: CS_USER_SYSRET, rip: USER_LIMIT, ..u }), "sysret 选择子配越界 rip 须拒");
        assert!(!irq_frame_plausible(&IrqFrameTail { cs: 0x10, ..k }), "数据段选择子须拒");
    }

    /// tick 边界：计数 +1、末帧记录；坏帧/空指针拉低全拍可信（累积）。
    #[test]
    fn tick_boundary_counts_and_records_frame() {
        let t0 = tick_boundary_count();
        let good = IrqFrameTail { rip: TEXT_BASE + 0x297b, cs: CS_KERNEL, rflags: RFLAGS_IF };
        // SAFETY: 栈上有效帧。
        unsafe { on_tick_boundary(&good) };
        assert_eq!(tick_boundary_count(), t0 + 1);
        let (_, rip, cs, rflags) = last_irq_frame();
        assert_eq!((rip, cs, rflags), (good.rip, good.cs, good.rflags), "末帧须原样记录");
        let bad = IrqFrameTail { rip: 0, cs: CS_KERNEL, rflags: RFLAGS_IF };
        // SAFETY: 栈上有效帧（内容不可信——正是要测的）。
        unsafe { on_tick_boundary(&bad) };
        assert!(!last_irq_frame().0, "坏帧须拉低全拍可信");
        assert_eq!(tick_boundary_count(), t0 + 2);
        // SAFETY: 空指针按坏帧处置（不解引用）。
        unsafe { on_tick_boundary(core::ptr::null()) };
        assert!(!last_irq_frame().0);
        assert_eq!(tick_boundary_count(), t0 + 3);
    }

    /// 自检谓词真值表：正例全过；tick 下限差 1 红；逐字段翻转各红一次。
    #[test]
    fn selfcheck_truth_table() {
        let ok = Snapshot {
            online: 1,
            schedulable: 1,
            reap_target: 1,
            nr_cpus: 1,
            cpu_id: 0,
            phase0: CpuPhase::Online,
            phase1: CpuPhase::Offline,
            epoch0: 5,
            epoch_other: 0,
            ticks: 99,
            frame_all_ok: true,
            last_rip: TEXT_BASE + 0x100,
            last_cs: CS_KERNEL,
            last_rflags: RFLAGS_IF,
        };
        assert!(selfcheck_ok(&ok, 99));
        assert!(!selfcheck_ok(&ok, 100), "tick 下限差 1 须红");
        let mut s = ok;
        s.online = 0;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.schedulable = 3;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.reap_target = 0;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.nr_cpus = 2;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.cpu_id = 1;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.phase0 = CpuPhase::Draining;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.phase1 = CpuPhase::Online;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.epoch_other = 1;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.frame_all_ok = false;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.last_cs = CS_USER;
        assert!(!selfcheck_ok(&s, 0), "自检阶段末帧须来自内核段");
        let mut s = ok;
        s.last_rip = TEXT_LIMIT;
        assert!(!selfcheck_ok(&s, 0));
        let mut s = ok;
        s.last_rflags = 0;
        assert!(!selfcheck_ok(&s, 0));
    }

    /// per-CPU 槽：恒 Some、地址稳定、裸槽 volatile 读写往返、抢占计数槽
    /// 原子可加；默认单核读CPU0，动态 topology 下按指定 CPU 读对应 CURRENT。
    #[test]
    fn per_cpu_slots_pinned() {
        let _guard = FACE_LOCK.lock().unwrap();
        smp::set_topology_hook(None);
        let c = current_slot().unwrap();
        let v = last_vct_slot().unwrap();
        assert!(!v.is_null());
        assert_ne!(c.as_ptr(), v, "CURRENT 与 LAST_VCT 须是两个槽");
        assert!(core::ptr::eq(current_slot().unwrap(), c), "槽地址须稳定");
        c.store(0x1234_5678, Ordering::Release);
        assert_eq!(c.load(Ordering::Acquire), 0x1234_5678);
        assert_eq!(cpu_current_raw(0), 0x1234_5678, "快照须读到原子槽现值");
        assert_eq!(cpu_current_raw(1), 0, "其他核槽不受本核更新影响");
        assert_eq!(cpu_current_raw(MAX_CPUS), 0);
        assert_eq!(cpu_current_set_raw_kt(usize::MAX, 7), 0);
        assert_eq!(std::thread::spawn(|| cpu_current_raw(0)).join().unwrap(), 0x1234_5678);
        c.store(0, Ordering::Release);
        assert_eq!(cpu_current_raw(0), 0);
        let pc = preempt_count_slot().unwrap();
        let before = pc.load(Ordering::Relaxed);
        pc.fetch_add(2, Ordering::Relaxed);
        assert_eq!(pc.load(Ordering::Relaxed), before + 2);
        pc.fetch_sub(2, Ordering::Relaxed);
        assert_eq!(pc.load(Ordering::Relaxed), before);
    }

    /// 容量表：默认 1024/0/1024；三处钳位；越界返回与越界忽略写；有效算式经
    /// balface（保底 64 / 线性扣减 / 越界 0）。
    #[test]
    fn capacity_tables_pinned() {
        let _guard = FACE_LOCK.lock().unwrap();
        smp::set_topology_hook(None);
        smp::set_perf_hook(None);
        set_cpu_capacity(0, 1024);
        set_thermal_pressure(0, 0);
        set_freq_scale(0, 1024);
        assert_eq!(cpu_capacity(0), 1024);
        assert_eq!(cpu_capacity(1), 0, "越界核无算力");
        assert_eq!(cpu_thermal_pressure(0), 0);
        assert_eq!(cpu_freq_scale(0), 1024);
        assert_eq!(cpu_freq_scale(7), 1024, "越界返中性标称值");
        set_cpu_capacity(0, 5000);
        assert_eq!(cpu_capacity(0), 1024, "cap 钳位上限 1024");
        set_cpu_capacity(0, 400);
        assert_eq!(cpu_capacity(0), 400);
        set_thermal_pressure(0, 9999);
        assert_eq!(cpu_thermal_pressure(0), 1024, "pressure 钳位上限 1024");
        assert_eq!(cpu_effective_capacity(0), 64, "400 − 1024 饱和 → 保底 64");
        set_thermal_pressure(0, 100);
        assert_eq!(cpu_effective_capacity(0), 300, "线性扣减");
        assert_eq!(cpu_effective_capacity(1), 0, "越界 0 哨兵");
        set_freq_scale(0, 0);
        assert_eq!(cpu_freq_scale(0), 1, "scale 钳位下限 1");
        set_freq_scale(0, 99999);
        assert_eq!(cpu_freq_scale(0), 1024, "scale 钳位上限 1024");
        set_cpu_capacity(1, 100);
        assert_eq!(cpu_capacity(1), 0, "越界核号忽略写");
        set_thermal_pressure(1, 100);
        set_freq_scale(1, 5);
        fn hetero_topology() -> smp::CpuTopology {
            smp::CpuTopology { online_mask: 0b1011, cpu_id: 3 }
        }
        fn hetero_perf(cpu: u32) -> smp::CpuPerf {
            match cpu {
                1 => smp::CpuPerf { capacity: 512, thermal_pressure: 128, freq_scale: 768 },
                3 => smp::CpuPerf { capacity: 1024, thermal_pressure: 64, freq_scale: 1024 },
                _ => smp::CpuPerf::nominal(),
            }
        }
        smp::set_topology_hook(Some(hetero_topology));
        smp::set_perf_hook(Some(hetero_perf));
        assert_eq!(cpu_capacity(1), 512, "Little/Mid画像容量");
        assert_eq!(cpu_thermal_pressure(1), 128);
        assert_eq!(cpu_freq_scale(1), 768);
        assert_eq!(cpu_effective_capacity(1), 384);
        assert_eq!(cpu_capacity(3), 1024, "Prime/Big画像容量");
        assert_eq!(cpu_effective_capacity(3), 960);
        smp::set_perf_hook(None);
        smp::set_topology_hook(None);
        // 复位默认，免污染。
        set_cpu_capacity(0, 1024);
        set_thermal_pressure(0, 0);
        set_freq_scale(0, 1024);
    }

    #[test]
    fn thermal_and_scale_pair_never_tears_under_parallel_reads() {
        let _guard = FACE_LOCK.lock().unwrap();
        smp::set_topology_hook(None);
        smp::set_perf_hook(None);
        smp::set_cpu_capacity(0, 725);
        smp::set_thermal_and_freq(0, 0, 1024);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for _ in 0..40_000 {
                    smp::set_thermal_and_freq(0, 327, 512);
                    smp::set_thermal_and_freq(0, 0, 1024);
                }
            });
            for _ in 0..40_000 {
                let p = smp::cpu_perf(0);
                assert_eq!(p.capacity, 725);
                assert!(matches!((p.thermal_pressure, p.freq_scale), (327, 512) | (0, 1024)));
            }
        });
        smp::set_cpu_capacity(0, 1024);
        smp::set_topology_hook(Some(sparse_perf_topology));
        PERF_HOOK_CAP.store(512, Ordering::Relaxed);
        PERF_HOOK_THERMAL.store(128, Ordering::Relaxed);
        PERF_HOOK_FREQ.store(768, Ordering::Relaxed);
        smp::set_perf_hook(Some(sampled_perf));
        smp::set_thermal_and_freq(1, u32::MAX, 0);
        let p = smp::cpu_perf(1);
        assert_eq!((p.capacity, p.thermal_pressure, p.freq_scale), (512, 1024, 1));
        smp::set_perf_hook(None);
        smp::set_topology_hook(None);
    }

    /// PerfHook 是设备基线采样，DVFS 控制写入须先覆盖同一采样，设备反馈确认后
    /// 自动释放覆盖；CPU 完成下线/重新上线也不得复用旧控制值。
    #[test]
    fn perf_hook_dvfs_overlay_and_recovery_pinned() {
        let _guard = FACE_LOCK.lock().unwrap();
        smp::set_topology_hook(Some(sparse_perf_topology));
        PERF_HOOK_CALLS.store(0, Ordering::Relaxed);
        PERF_HOOK_CAP.store(512, Ordering::Relaxed);
        PERF_HOOK_THERMAL.store(128, Ordering::Relaxed);
        PERF_HOOK_FREQ.store(768, Ordering::Relaxed);
        smp::set_perf_hook(Some(sampled_perf));

        let calls_before = PERF_HOOK_CALLS.load(Ordering::Relaxed);
        let first = smp::cpu_perf(1);
        assert_eq!(PERF_HOOK_CALLS.load(Ordering::Relaxed), calls_before + 1);
        assert_eq!(
            (first.capacity, first.thermal_pressure, first.freq_scale),
            (512, 128, 768),
            "一次快照应保持容量/热压/频率同一采样世代"
        );

        // 这两次是 DVFS 的真实控制写入；旧实现只写 fallback 表，hook 存在时
        // 读回仍是 128/768，导致限频和热压在调度器里永远不生效。
        smp::set_thermal_pressure(1, 640);
        smp::set_freq_scale(1, 512);
        let controlled = smp::cpu_perf(1);
        assert_eq!(controlled.thermal_pressure, 640);
        assert_eq!(controlled.freq_scale, 512);
        assert_eq!(controlled.capacity, 512);

        // 确定性交错：hook 回调内再次写入相同频率值，序列变化后本次
        // 读者不得确认清除；随后硬件反馈升频仍应被旧控制目标压住。
        smp::set_perf_hook(Some(interleaving_perf));
        PERF_HOOK_FREQ.store(512, Ordering::Relaxed);
        smp::set_freq_scale(1, 512);
        INTERLEAVE_ONCE.store(true, Ordering::Release);
        assert_eq!(smp::cpu_perf(1).freq_scale, 512);
        PERF_HOOK_FREQ.store(1024, Ordering::Relaxed);
        assert_eq!(smp::cpu_perf(1).freq_scale, 512, "交错同值写不能被误清");
        smp::set_perf_hook(Some(sampled_perf));

        // 设备 hook 反馈已经跟上目标后，overlay 自动释放；下一次设备变化
        // 必须重新可见，不能被历史写入永久遮住。
        smp::set_thermal_pressure(1, 640);
        smp::set_freq_scale(1, 512);
        let pending = smp::cpu_perf(1);
        assert_eq!((pending.thermal_pressure, pending.freq_scale), (640, 512));
        PERF_HOOK_THERMAL.store(640, Ordering::Relaxed);
        PERF_HOOK_FREQ.store(512, Ordering::Relaxed);
        let acknowledged = smp::cpu_perf(1);
        assert_eq!((acknowledged.thermal_pressure, acknowledged.freq_scale), (640, 512));
        PERF_HOOK_THERMAL.store(0, Ordering::Relaxed);
        PERF_HOOK_FREQ.store(1024, Ordering::Relaxed);
        let recovered = smp::cpu_perf(1);
        assert_eq!((recovered.thermal_pressure, recovered.freq_scale), (0, 1024));

        // 拓扑离线→恢复清掉未被设备确认的 pending overlay；hook 重注册
        // 也是设备画像边界，不能把旧控制值带回恢复后的 APIC 槽。
        smp::set_thermal_pressure(1, 700);
        smp::set_freq_scale(1, 400);
        smp::set_topology_hook(Some(offline_perf_topology));
        let offline = smp::cpu_perf(1);
        assert_eq!(offline.capacity, 0);
        assert_eq!(offline.freq_scale, 1024);
        smp::set_topology_hook(Some(sparse_perf_topology));
        PERF_HOOK_THERMAL.store(0, Ordering::Relaxed);
        PERF_HOOK_FREQ.store(1024, Ordering::Relaxed);
        let online_again = smp::cpu_perf(1);
        assert_eq!((online_again.thermal_pressure, online_again.freq_scale), (0, 1024));

        // 同一设备 hook 内的完整生命周期不能把旧控制继承给新一代。
        smp::set_thermal_pressure(1, 700);
        smp::set_freq_scale(1, 400);
        assert_eq!(smp::cpu_perf(1).freq_scale, 400);
        assert!(smp::begin_cpu_offline(1));
        assert!(smp::mark_cpu_quiesced(1));
        assert!(smp::finish_cpu_offline(1));
        assert_eq!(smp::cpu_perf(1).capacity, 0);
        assert!(smp::republish_cpu_online(1));
        let fresh = smp::cpu_perf(1);
        assert_eq!((fresh.capacity, fresh.thermal_pressure, fresh.freq_scale), (512, 0, 1024));

        // hook 期间写入不得污染 fallback 表；切换为无 hook 后不能泄漏旧
        // 热压/频率控制值。
        smp::set_perf_hook(None);
        let fallback = smp::cpu_perf(1);
        assert_eq!((fallback.thermal_pressure, fallback.freq_scale), (0, 1024));
        smp::set_topology_hook(None);
        set_thermal_pressure(0, 0);
        set_freq_scale(0, 1024);
    }

    /// 遥测钩子：五计数各恰 +1、读数形状（对核位恒 0）、`par_sample` 单核空实现。
    #[test]
    fn telemetry_hooks_pinned() {
        let _guard = FACE_LOCK.lock().unwrap();
        let (t0, p0, d0) = diag_readout();
        let (sw0, _, pk0, _) = sw_park_readout();
        note_tick();
        note_tick_entry();
        note_switch_cpu();
        note_park_cpu();
        note_dispatch();
        par_sample(0, true);
        par_sample(0xdead_beef, false);
        let (t1, p1, d1) = diag_readout();
        let (sw1, sw1b, pk1, pk1b) = sw_park_readout();
        assert_eq!(t1, t0 + 1, "ticks_pre");
        assert_eq!(p1, p0 + 1, "ticks");
        assert_eq!(d1, d0 + 1, "disp");
        assert_eq!(sw1, sw0 + 1, "sw");
        assert_eq!(pk1, pk0 + 1, "park");
        assert_eq!((sw1b, pk1b), (0, 0), "对核位恒 0");
    }

    #[test]
    fn sparse_telemetry_and_host_page_tables_are_per_logical_cpu() {
        let _guard = FACE_LOCK.lock().unwrap();
        let baseline = cpu_telemetry(0).unwrap();
        let before = cpu_telemetry(31).unwrap();
        assert_eq!(cpu_telemetry(32), None);
        let root = kernel_cr3();
        let host_root = HOST_CR3[0].load(Ordering::Acquire);
        set_topology_hook(Some(|| CpuTopology { online_mask: 1 | (1 << 31), cpu_id: 31 }));
        note_tick_entry(); note_tick(); note_dispatch(); note_switch_cpu(); note_park_cpu();
        let now = cpu_telemetry(31).unwrap();
        assert_eq!(diag_readout(), (before.tick_entries + 1, before.ticks + 1, before.dispatches + 1));
        assert_eq!((now.switches, now.parks), (before.switches + 1, before.parks + 1));
        assert_eq!(cpu_telemetry(0), Some(baseline));
        assert_eq!(sw_park_readout(), (baseline.switches, 0, baseline.parks, 0));
        register_kernel_cr3(0x9000);
        activate_aspace(0x31000, 0);
        assert_eq!(HOST_CR3[31].load(Ordering::Acquire), 0x31000);
        activate_aspace_keep_tlb(0, 0);
        assert_eq!(HOST_CR3[31].load(Ordering::Acquire), 0x9000);
        assert_eq!(HOST_CR3[0].load(Ordering::Acquire), host_root);
        register_kernel_cr3(root);
        set_topology_hook(None);
    }

    /// 控制台 face：未注册静默；注册后三函数字节序逐位一致（dec 无前导零、
    /// hex64 固定 16 位小写）；重复注册幂等；注销后静默。
    #[test]
    fn uart_face_hook_roundtrip() {
        static CAP: std::sync::Mutex<Vec<u8>> = std::sync::Mutex::new(Vec::new());
        fn capture(s: &[u8]) {
            CAP.lock().unwrap().extend_from_slice(s);
        }
        set_uart_hook(None);
        uart_puts(b"silent");
        uart_put_dec(7);
        assert!(CAP.lock().unwrap().is_empty(), "未注册须静默");
        set_uart_hook(Some(capture));
        uart_puts(b"n=");
        uart_put_dec(12345);
        uart_puts(b" x=");
        uart_put_hex64(0xabc);
        let got = CAP.lock().unwrap().clone();
        assert_eq!(got, b"n=12345 x=0000000000000abc");
        set_uart_hook(Some(capture));
        uart_put_dec(0);
        uart_put_dec(u64::MAX);
        let got2 = CAP.lock().unwrap().clone();
        assert_eq!(&got2[got.len()..], b"018446744073709551615", "0 与 u64::MAX 十进制");
        set_uart_hook(None);
        uart_puts(b"off");
        assert_eq!(CAP.lock().unwrap().len(), got2.len(), "注销后须静默");
    }

    /// 时间 face：未 init 零频保底态；init(100Hz) 后片长/换算/夹取/屏蔽守卫与
    /// aarch64 同律（tickface 单源）；武装臂与屏蔽臂按契约被调。
    #[test]
    fn timer_face_law_pinned() {
        use crate::timer::*;
        static ARMED: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
        static MASKED_LOG: std::sync::Mutex<Vec<bool>> = std::sync::Mutex::new(Vec::new());
        static NOW: AtomicU64 = AtomicU64::new(0);
        fn now_hook() -> u64 {
            NOW.load(Ordering::Acquire)
        }
        fn arm_hook(d: u64) {
            ARMED.lock().unwrap().push(d);
        }
        fn mask_hook(m: bool) {
            MASKED_LOG.lock().unwrap().push(m);
        }
        // 未 init：零频保底态——不伪造时间。
        assert_eq!(cntvct(), 0);
        assert_eq!(cntfrq(), 0);
        assert_eq!(ticks_to_ns(12345), 0);
        assert_eq!(slice_cycles(), 0);
        // SAFETY: 单线程测试窗。
        unsafe {
            assert!(!arm_slice_cap(5), "零片长走屏蔽守卫，不写截止");
        }
        assert_eq!(cval(), u64::MAX, "屏蔽态影子 = MAX");
        assert!(masked());
        assert!(MASKED_LOG.lock().unwrap().is_empty(), "钩子尚未登记（init 登记）——屏蔽只落影子态");
        // init 100Hz：片长 = 100 / SLICE_HZ(10) = 10 拍；1 拍 = 10ms。
        // SAFETY: 同上。
        let f = unsafe { init(100, now_hook, arm_hook, mask_hook) };
        assert_eq!(f, 100);
        assert_eq!(cntfrq(), 100);
        assert_eq!(slice_cycles(), 10);
        assert_eq!(slice_cycles_for_hz(50), 2);
        assert_eq!(slice_cycles_for_hz(0), 0, "除零守卫");
        assert_eq!(ticks_to_ns(100), 1_000_000_000);
        assert_eq!(ticks_to_ns(1), 10_000_000);
        assert_eq!(ticks_to_ns(7), 70_000_000);
        assert!(!masked(), "init 清屏蔽态");
        // SAFETY: 同上。now=1000，cap=5：want = 1000 + min(5,10) = 1005；影子 MAX → 重武装。
        NOW.store(1000, Ordering::Release);
        assert!(unsafe { arm_slice_cap(5) });
        assert_eq!(cval(), 1005);
        assert_eq!(ARMED.lock().unwrap().as_slice(), &[1005u64][..]);
        // 再武装同值：夹取不向「更晚」移动——与 tickface 判定单源一致。
        let wrote = unsafe { arm_slice_cap(10) };
        assert_eq!(wrote, berry_tickface::arm_slice_clamp(1000, 1005, 1010).is_some());
        // 满片形 = cap=SLICE。
        let before = ARMED.lock().unwrap().len();
        let _ = unsafe { arm_slice() };
        let armed_after = ARMED.lock().unwrap().clone();
        if armed_after.len() > before {
            let cur = cval();
            assert_eq!(*armed_after.last().unwrap(), berry_tickface::arm_slice_clamp(1000, cur, 1010).unwrap_or(1010));
        }
        // 屏蔽：影子 MAX + 屏蔽臂 true；此后夹取恒落重武装支并解屏蔽。
        // SAFETY: 同上。
        unsafe { mask() };
        assert!(masked());
        assert_eq!(cval(), u64::MAX);
        assert_eq!(*MASKED_LOG.lock().unwrap().last().unwrap(), true);
        assert!(unsafe { arm_slice_cap(10) }, "屏蔽后须重武装（cur=MAX ≥ want）");
        assert!(!masked(), "武装即解屏蔽");
        assert_eq!(*MASKED_LOG.lock().unwrap().last().unwrap(), false);
        assert_eq!(cval(), 1010);
        // 绝对武装：过期值合法，影子直写。
        // SAFETY: 同上。
        unsafe { arm_at(3) };
        assert_eq!(cval(), 3);
        // 覆盖片频：100Hz / 50Hz = 2 拍；hz=0 忽略。
        // SAFETY: 同上。
        unsafe { set_slice_hz(50) };
        assert_eq!(slice_cycles(), 2);
        unsafe { set_slice_hz(0) };
        assert_eq!(slice_cycles(), 2, "hz=0 忽略");
        unsafe { set_slice_hz(SLICE_HZ) };
        assert_eq!(slice_cycles(), 10);
        // 回绕窗增量再导出可用。
        assert_eq!(vct_delta(10, 0), 0);
        assert_eq!(vct_delta(10, 7), 3);
    }

    /// IRQ face：未登记只动影子；登记后四钩子被调、影子随保存值/开关变更；
    /// `kern_lock` 单核面：KL 取放、重入记争用、`with_print_lock` 包络配平
    ///（preempt 计数 / IRQ 态按位还原 / 打印锁位）。
    #[test]
    fn irq_and_kern_lock_face_pinned() {
        let _guard = FACE_LOCK.lock().unwrap();
        static LOG: std::sync::Mutex<Vec<u64>> = std::sync::Mutex::new(Vec::new());
        fn save() -> u64 {
            // 模拟硬件：返回旧 IF（影子同位），再关中断。
            let old = if irq_shadow_enabled() { RFLAGS_IF_BIT } else { 0 };
            LOG.lock().unwrap().push(0xA000 + old);
            old
        }
        fn restore(f: u64) {
            LOG.lock().unwrap().push(0xB000 + f);
        }
        fn enable() {
            LOG.lock().unwrap().push(0xC);
        }
        fn disable() {
            LOG.lock().unwrap().push(0xD);
        }
        // 未登记：钩子零调用、只动影子。
        disable_irq();
        assert!(!irq_shadow_enabled());
        let f0 = irq_save();
        assert_eq!(f0, 0, "影子已为关 → 保存值 IF=0");
        enable_irq();
        assert!(irq_shadow_enabled());
        assert!(LOG.lock().unwrap().is_empty(), "未登记钩子须零调用");
        set_irq_hooks(save, restore, enable, disable);
        let f1 = irq_save();
        assert_eq!(f1, RFLAGS_IF_BIT, "保存返回旧 IF 位（同位）");
        assert!(!irq_shadow_enabled(), "保存即关");
        disable_irq();
        assert!(!irq_shadow_enabled());
        irq_restore(f1);
        assert!(irq_shadow_enabled(), "按保存值恢复");
        irq_restore(0);
        assert!(!irq_shadow_enabled());
        enable_irq();
        assert!(irq_shadow_enabled());
        assert_eq!(LOG.lock().unwrap().as_slice(), &[0xA000 + RFLAGS_IF_BIT, 0xD, 0xB000 + RFLAGS_IF_BIT, 0xB000, 0xC][..]);
        assert!(kern_lock::irq_enabled(), "kern_lock::irq_enabled 未登记查询钩子时读影子");
        // 硬件查询钩子优先于影子（真机语义：iretq/sysret 还原的 IF 不经面）。
        fn query_on() -> bool {
            true
        }
        fn query_off() -> bool {
            false
        }
        set_irq_query_hook(query_off);
        disable_irq();
        enable_irq();
        assert!(!kern_lock::irq_enabled(), "查询钩子优先：影子 true 但硬件 false");
        assert!(irq_shadow_enabled(), "影子本身未被查询改写");
        set_irq_query_hook(query_on);
        assert!(kern_lock::irq_enabled());
        IRQ_QUERY_HOOK.store(0, Ordering::Release);
        assert!(kern_lock::irq_enabled(), "注销查询钩子后回退影子");
        // kern_lock 单核面。
        assert!(!kern_lock::kl_held());
        kern_lock::kern_acquire();
        assert!(kern_lock::kl_held());
        let c0 = kern_lock::kl_contention();
        kern_lock::kern_acquire();
        assert_eq!(kern_lock::kl_contention(), c0 + 1, "重入记争用不改持有态");
        assert!(kern_lock::kl_held());
        kern_lock::kern_release();
        assert!(!kern_lock::kl_held());
        // with_print_lock：窗内 IRQ 关、打印锁在身、preempt 计数 +1；出口全配平。
        let pc = preempt_count_slot().unwrap();
        let p0 = pc.load(Ordering::Relaxed);
        let (in_irq, in_print, in_pc, reenter) = kern_lock::with_print_lock(|| {
            let a = (kern_lock::irq_enabled(), kern_lock::print_lock_held(), pc.load(Ordering::Relaxed));
            let re = kern_lock::with_print_lock(|| kern_lock::print_lock_held());
            (a.0, a.1, a.2, re)
        });
        assert!(!in_irq, "窗内 IRQ 关");
        assert!(in_print);
        assert_eq!(in_pc, p0 + 1);
        assert!(reenter, "嵌套窗仍持锁位");
        assert!(kern_lock::irq_enabled(), "出口按位恢复入口 IF=1");
        assert!(!kern_lock::print_lock_held());
        assert_eq!(pc.load(Ordering::Relaxed), p0, "preempt 计数配平");
        assert_eq!(kern_lock::kl_contention(), c0 + 2, "嵌套窗记一次争用");
        // KlockOps 两臂：print_lock/unlock 配平；重入记争用。
        let c1 = kern_lock::kl_contention();
        kern_lock::print_lock();
        assert!(kern_lock::print_lock_held());
        kern_lock::print_lock();
        assert_eq!(kern_lock::kl_contention(), c1 + 1, "打印锁重入记一次争用");
        kern_lock::print_unlock();
        kern_lock::print_unlock();
        assert!(!kern_lock::print_lock_held());
        // svcface 再导出可用。
        assert_eq!(kern_lock::HELD_STATE_BITS, 0xC0);
        assert!(kern_lock::svc_exit_clean(0, 0));
    }

    /// H 组：idle 钩子登记后 wfi 被调、halt 钩子被调；aspace 两件零动作；AMU 恒
    /// 不在席；唤醒归因计数；TLB 代数恒 0。
    #[test]
    fn idle_aspace_amu_wake_tlb_pinned() {
        let _guard = FACE_LOCK.lock().unwrap();
        static N: AtomicU64 = AtomicU64::new(0);
        fn wfi_hook() {
            N.fetch_add(1, Ordering::Relaxed);
        }
        fn halt_hook() -> ! {
            N.fetch_add(0x100, Ordering::Relaxed);
            // 测试里不能真永驻：panic 带标记退出（断言能走到这里即钩子被调）。
            panic!("HALT_HOOK_CALLED")
        }
        set_idle_hooks(wfi_hook, halt_hook);
        let n0 = N.load(Ordering::Relaxed);
        wfi();
        wfi();
        assert_eq!(N.load(Ordering::Relaxed), n0 + 2, "wfi 钩子每次恰调一次");
        let r: Result<(), _> = std::panic::catch_unwind(|| {
            halt();
        });
        assert!(r.is_err(), "halt 钩子被调（测试钩子以 panic 代永驻）");
        assert!(!irq_shadow_enabled(), "halt 先关影子");
        enable_irq();
        activate_aspace(0xdead_beef, 7);
        activate_aspace_keep_tlb(0x1234_0000, 9);
        assert!(!amu::is_present());
        assert_eq!(amu::read_sample(), None);
        let w0 = wake::wake_src_task_ctx_total();
        wake::wake_src_task_ctx();
        assert_eq!(wake::wake_src_task_ctx_total(), w0 + 1);
        // roll_gen is a real counter now (slice: TLB shootdown); the contract
        // is monotonic and never ahead of what a quiesce can catch up to, not 0.
        let g = tlbshoot::roll_gen();
        assert!(!berry_lkface::is_newer(tlbshoot::quiesced_gen(), g));
        set_idle_hooks(wfi_hook, halt_hook);
    }

    /// F/D 组：IPI 面计数不投递；TaskContext 形状/新内核与用户任务栈排布；切换钩子
    /// 经登记被调且 on_cpu 指针透传；`sec_park_ctx` 单槽稳定。
    #[test]
    fn gic_task_frame_pinned() {
        // gic：不投递、记累计。
        let g0 = gic::sgi_would_send_total();
        // SAFETY: 单核面无副作用。
        assert!(!unsafe { gic::send_sgi(gic::SGI_RESCHEDULE, gic::SgiTarget::List(1 << 1)) });
        assert!(!unsafe { gic::send_sgi(gic::SGI_TLB_SHOOTDOWN, gic::SgiTarget::Others) });
        assert_eq!(gic::sgi_would_send_total(), g0 + 2);
        // 注册APIC形状钩子：真实臂返回 true，回退累计不再增长，id/target 原样透传。
        fn ipi_hook(id: u8, target: gic::SgiTarget) -> bool {
            let encoded = match target {
                gic::SgiTarget::List(mask) => ((id as u64) << 32) | mask as u64,
                gic::SgiTarget::Others => ((id as u64) << 32) | 0xFFFF_FFFF,
                gic::SgiTarget::Self_ => ((id as u64) << 32) | 0x8000_0000,
            };
            IPI_CAPTURE.store(encoded, Ordering::Relaxed);
            true
        }
        gic::set_ipi_hook(Some(ipi_hook));
        let sent_before_hook = gic::sgi_would_send_total();
        assert!(unsafe { gic::send_sgi(gic::SGI_RESCHEDULE, gic::SgiTarget::List(0b1010)) });
        assert_eq!(gic::sgi_would_send_total(), sent_before_hook, "真实hook路径不得增加单核回退计数");
        assert_eq!(IPI_CAPTURE.load(Ordering::Relaxed), (gic::SGI_RESCHEDULE as u64) << 32 | 0b1010);
        assert!(unsafe { gic::send_sgi(gic::SGI_TLB_SHOOTDOWN, gic::SgiTarget::Others) });
        assert_eq!(IPI_CAPTURE.load(Ordering::Relaxed), (gic::SGI_TLB_SHOOTDOWN as u64) << 32 | 0xFFFF_FFFF);
        assert!(unsafe { gic::send_sgi(0x11, gic::SgiTarget::Self_) });
        assert_eq!(IPI_CAPTURE.load(Ordering::Relaxed), (1u64 << 32) | 0x8000_0000);
        gic::set_ipi_hook(None);
        assert!(!unsafe { gic::send_sgi(gic::SGI_RESCHEDULE, gic::SgiTarget::List(1)) });
        assert_eq!(gic::sgi_would_send_total(), sent_before_hook + 1, "注销hook后回退计数恢复");
        // 目标解析纯面：稀疏在线位图、Others 排自核、Self_ 只保留本核；离线List位被裁掉。
        assert_eq!(gic::target_mask(gic::SgiTarget::List(0b1111), 0b1011, 1), 0b1011);
        assert_eq!(gic::target_mask(gic::SgiTarget::Others, 0b1011, 1), 0b1001);
        assert_eq!(gic::target_mask(gic::SgiTarget::Self_, 0b1011, 3), 0b1000);
        assert_eq!(gic::target_mask(gic::SgiTarget::Self_, 0b1011, 1), 0b0010);
        assert_eq!(gic::target_mask(gic::SgiTarget::Others, 0b1000, 3), 0);
        assert_eq!(gic::canonical_id(0x11), 1);
        let r = gic::route(0x11, gic::SgiTarget::List(0b1111), 0b1011, 1);
        assert_eq!(r.sgi, gic::SGI_RESCHEDULE);
        assert_eq!(r.destinations, 0b1011);
        assert_eq!(gic::route(1, gic::SgiTarget::Others, 0b1011, 1).destinations, 0b1001);
        assert_eq!(gic::target_mask(gic::SgiTarget::Others, 0b1011, 2), 0);
        assert_eq!(gic::target_mask(gic::SgiTarget::Others, u32::MAX, 32), 0);
        // trampoline 登记后 new_kernel 排布；未登记先 panic.
        unsafe extern "C" fn tramp() -> ! {
            unreachable!()
        }
        unsafe extern "C" fn bad_ret() -> ! {
            unreachable!()
        }
        {
            let r = std::panic::catch_unwind(|| {
                let _ = task::TaskContext::new_kernel(tramp_as_entry, 0, 0x4000);
            });
            assert!(r.is_err(), "未登记 trampoline 须 panic");
        }
        task::set_entry_trampolines(tramp, tramp, bad_ret as *const () as usize);
        let entry: extern "C" fn(usize) -> ! = tramp_as_entry;
        // 真缓冲当栈（host 上裸地址写入即 SIGSEGV——首版测试踩过）。
        #[repr(align(16))]
        struct KStack([u64; 64]);
        let mut ks = KStack([0xCD; 64]);
        // 栈顶取自 *mut* 指针：经 `as_ptr()`（共享借用派生）的裸写是 UB——优化器可
        // 合法缓存 0xCD 参与比较（首版实踩：打印相等、`==` 为假）。
        let ktop = ks.0.as_mut_ptr() as usize + 64 * 8;
        let ctx = task::TaskContext::new_kernel(entry, 0x55, ktop);
        assert_eq!(ctx.rsp, (ktop - 16) as u64);
        assert_eq!(ctx.kstack_top, ktop as u64, "内核栈顶随任务携带（切换臂写 TSS.rsp0）");
        assert_eq!(ctx.rbx, entry as *const () as usize as u64);
        assert_eq!(ctx.r12, 0x55);
        assert_eq!(ks.0[62], tramp as *const () as usize as u64, "栈顶−16 = trampoline");
        assert_eq!(ks.0[63], bad_ret as *const () as usize as u64, "栈顶−8 = 伪返回地址");
        // 栈顶 16 对齐断言。
        {
            let r = std::panic::catch_unwind(|| {
                let _ = task::TaskContext::new_kernel(entry, 0, ktop + 8);
            });
            assert!(r.is_err(), "kstack_top 未 16 对齐须 panic");
        }
        // 用户任务：iretq 帧五项自 ktop−40 起、trampoline 在 ktop−48、参向量。
        let mut us = KStack([0xCD; 64]);
        let utop = us.0.as_mut_ptr() as usize + 64 * 8;
        let u = task::TaskContext::new_user(0x20_0100, 7, 8, [1, 2, 3, 4], 0x30_0000, utop);
        assert_eq!(u.rsp, (utop - 48) as u64);
        assert_eq!(u.kstack_top, utop as u64, "用户任务的内核栈顶随任务携带");
        assert_eq!(us.0[58], tramp as *const () as usize as u64, "ktop−48 = user trampoline");
        assert_eq!(us.0[59], 0x20_0100, "rip");
        assert_eq!(us.0[60], 0x1B, "cs 用户代码 RPL3");
        assert_eq!(us.0[61], 0x200, "rflags IF");
        assert_eq!(us.0[62], 0x30_0000, "用户 rsp");
        assert_eq!(us.0[63], 0x23, "ss 用户数据 RPL3");
        assert_eq!((u.rbx, u.r12), (7, 8));
        assert_eq!((u.rbp, u.r13, u.r14, u.r15), (1, 2, 3, 4));
        // 切换钩子：登记一个记录型臂（不真切换——真切换由 bin 的 asm 在 QEMU 自证）。
        static LOG: std::sync::Mutex<Vec<(usize, usize, bool)>> = std::sync::Mutex::new(Vec::new());
        unsafe extern "C" fn record_switch(prev: *mut task::TaskContext, next: *const task::TaskContext, oncpu: *const AtomicBool) {
            LOG.lock().unwrap().push((prev as usize, next as usize, !oncpu.is_null()));
        }
        task::set_context_switch_hook(record_switch);
        let mut a = task::TaskContext::ZERO;
        let b = task::TaskContext::ZERO;
        let oncpu = AtomicBool::new(true);
        // SAFETY: 记录型臂不触内存。
        unsafe {
            task::context_switch(&mut a, &b);
            task::context_switch_release(&mut a, &b, &oncpu);
        }
        let log = LOG.lock().unwrap().clone();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0], (&mut a as *mut _ as usize, &b as *const _ as usize, false));
        assert_eq!(log[1], (&mut a as *mut _ as usize, &b as *const _ as usize, true));
        // sec_park_ctx：默认单核槽地址稳定（动态拓扑的跨核独立槽在 topology 测试覆盖）。
        assert_eq!(smp::sec_park_ctx(), smp::sec_park_ctx());
        // TrapFrame 形状。
        assert_eq!(core::mem::size_of::<trap::TrapFrame>(), 40);
    }

    extern "C" fn tramp_as_entry(_arg: usize) -> ! {
        unreachable!()
    }
}
