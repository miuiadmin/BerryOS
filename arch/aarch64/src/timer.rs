//! CNTV 虚拟定时器 — tickless（NO_HZ）驱动（plan Phase 2a Step 4 重写）。
//!
//! 用 CNTV（PPI IRQ 27），**非物理定时器**：CNTV 不经 `CNTHCTL_EL2`（EL1 直访），
//! `run`/`run-el2` 统一工作。频率读 `CNTFRQ_EL0`（QEMU `virt` 62.5MHz，**不硬编码**）。
//! 读回零时取 DTB `/timer` 的 `clock-frequency` 补值；仍为零则在串口报错、保持定时器
//! 屏蔽并不返回（hal 总体设计频率契约，[`init`]）。
//!
//! **Tickless（day-one）**：空闲（runqueue 空）时 [`mask`] 屏蔽 + `wfi`——空闲核不收
//! 周期中断（续航第一杠杆，非后期补丁）；有 runnable 任务时 [`arm_slice`] 武装一个
//! 时间片（Step 6 驱动抢占）。替代 Phase 1 的 1Hz 自停 demo。
//!
//! **电平触发 + rearm-before-EOIR**：IRQ handler 须在 EOIR 前 [`arm_slice`]（重写
//! 未来时刻的 CVAL 去活电平，语义不变），否则 EOIR 后电平仍高立即重投。
//! `exception_irq`（Step 5）保此序。
//!
//! **绝对截止时间重编程（纪律，非可选 · `调度器设计.md` §4.1）**：定时器永远编程到
//! 绝对到期时刻——[`arm_slice`] 以计数器现读（CNTVCT）重算，绝不基于上次编程值外推。
//! v1 无其他定时事件源，min(最早超时事件, 时间片终点) 退化为时间片终点；S-3a 起
//! tickless park 引入第二截止源（[`arm_at`] = SLEEPQ 最近 deadline，park 武装面）；
//! 忙核 arm-to-nearest-deadline 起「授片处取 min」（Phase 4+ 留后项）落地——
//! sched.rs 两臂（on_irq_tick expire 后 / block_current 忙核授片）经
//! `berry_sched::oneshot::tighten_deadline` 收紧到 min(最近超时, 现臂)，片终点
//! 仍是硬底（永不推迟，方向同 [`arm_slice`] 的 S-6 夹取）。arm_slice 收紧刀
//! （2026-11-22·深度优化）起片终点本身可帽——授片臂经 [`arm_slice_cap`] 帽到
//! `min(cap, SLICE)`（DL-only：预算 deadline 片终点精确起爆；cap≥SLICE 或
//! cap==0 回落满片 = [`arm_slice`] 逐位零漂移），满片 [`handle`] rearm 的
//! 「最早 SLICE 内必一 tick」硬底不受影响。
//!
//! **热路径零分配**：本模块无堆、无锁（G0 单核）。

use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

// W3-Q31 重放：滴答账判定律单源迁 berry-tickface（host 可测钉板——
// tick→ns 倒数乘-移对/快慢双路/S-6 夹取/slice 预算/回绕窗增量五面）。
// 本模块机械壳 re-export 消费（寄存器臂 mrs/msr、原子 static、static mut
// 留壳——判定律零第二实现；编译期 const 钉板随迁单源侧）。
// 调度审计 S25（2026-11-24）增 re-export `ticks_to_ns_exact`（先商后余的精确
// 换算、两段饱和）——kernel crate 不直依赖 berry-tickface，`sys_sched_getattr`
// 自查臂经本壳消费（与 `vct_ns` 的 `ticks_to_ns` 同源同一 crate）。
pub use berry_tickface::{
    arm_slice_clamp, ns_fast_path, ns_reciprocal_for, ns_slow_path, slice_cap, ticks_to_ns_exact,
    vct_delta, NS_FAST_DOMAIN_TICKS, NS_MUL_CAP,
};

/// 时间片频率（每秒切片数）——单源在 berry-tickface（re-export 面）。
pub use berry_tickface::SLICE_HZ;
/// 取频判定律与频率合理域（[`resolve_freq`] 消费；ktest 样本经本壳钉三路与域）——单源在
/// berry-tickface。
pub use berry_tickface::{freq_in_domain, freq_resolve, FreqOrigin};

/// G5（§1.6-补）：产品级 slice 频率覆盖（boot-params `sched_slice_hz`，
/// 域 [16,1024] 执法归解析端 kernel/src/bootparams.rs）。0 = 缺席（用
/// 编译期缺省 [`SLICE_HZ`]——空 params 镜像零漂移）。boot 单线程写、
/// [`init`] 单点消费。
static mut SLICE_HZ_OVR: u64 = 0;

/// 系统计数器频率（Hz）——[`resolve_freq`] 解析定值后缓存，是 [`cntfrq`] 的数据源。
/// boot 单线程写（ktest 的取频口样本在同一窗里改写后恢复）；0 = 尚未解析。原子
/// static（Relaxed）而非 static mut：读点多且在无 unsafe 的安全函数里，启动期
/// 单写者、此后只读——aarch64 对齐 64 位读即单条 ldr。
static FREQ: AtomicU64 = AtomicU64::new(0);
/// 本靴解析时用的设备树补值（[`resolve_freq`] 首次调用时记下；0 = 无补值）——ktest
/// 取频口样本恢复现场用。
static FREQ_DTB: AtomicU64 = AtomicU64::new(0);
static FREQ_DTB_SEEN: AtomicBool = AtomicBool::new(false);
static mut SLICE: u64 = 0;

// ---- tick→ns 倒数乘-移对（IPC 热路径除法消解 · 下一代优化 #1）----
// vct_ns（intent 双帽/相对 deadline）与 S4-b 区间计费原为 2×udiv + 2×mul
// （CNTFRQ 非二次幂，A72 udiv ≈9-23 cycles——每 IPC 往返 3 处换算白烧
// 54-138 cycles）。init 一次预计算 (mul, shift) 使 ns ≈ (tick·mul)>>shift：
// 热路径 1 mul + 1 shift。原子 static（Relaxed）而非 static mut：启动期
// 单写者、此后只读——免 unsafe 面（规则/01「外层包安全 API」），aarch64
// 对齐 64 位读即单条 ldr，零额外成本。

/// 快路适用域上界 / mul 上界——单源在 berry-tickface（[`NS_FAST_DOMAIN_TICKS`]
/// / [`NS_MUL_CAP`] re-export；doc 与域证明见彼处）。

/// 倒数对乘子（0 = 未预计算：init 前 / 频率异常——[`ticks_to_ns`] 走精确
/// 慢路，语义与旧两除式逐位一致）。
static NS_MUL: AtomicU64 = AtomicU64::new(0);
/// 倒数对移位量（与 [`NS_MUL`] 成对；init 写序 shift 先 mul 后——mul!=0 是
/// 快路有效性哨兵，见 [`init`]）。
static NS_SHIFT: AtomicU32 = AtomicU32::new(0);

/// 定时器管线初始化：取频（经 [`resolve_freq`]，boot 一开头已解析过时幂等）、算 SLICE、
/// 预计算 tick→ns 倒数对、开 EL0 读 CNTVCT。返回频率（供上层打印验）。**不武装**——
/// 武装由 [`arm_slice`] 显式（tickless：空闲不 arm）。
///
/// 取频（hal 总体设计频率契约）：`dtb_freq` 是设备树 `/timer` 节点的 `clock-frequency`
/// 补值（取不到设备树的启动路传 `None`）。寄存器读数非零取寄存器；为零而补值非零取
/// 补值；零频或合理域之外的频率在这里报错停机，不返回（调度器、截止换算与等待截止帽
/// 都不得在坏频率上运行）。判定律单源 [`freq_resolve`]，合理域单源 [`freq_in_domain`]。
/// 补值生效时打一行 `TIMER: freq=<n> src=dtb`——补值靴的在行证据。
///
/// # Safety
/// 写模块静态 + 系统寄存器；EL1、单核启动期、仅一次。
pub unsafe fn init(dtb_freq: Option<u64>) -> u64 {
    let (freq, origin) = unsafe { resolve_freq(dtb_freq) };
    // G5：boot-params 覆盖在位则换算基准改用之（单源算式
    // slice_cycles_for_hz——缺省 SLICE_HZ 路同式）。
    let hz = if SLICE_HZ_OVR != 0 { SLICE_HZ_OVR } else { SLICE_HZ };
    SLICE = freq / hz;
    if SLICE == 0 {
        // 合理域下界（1MHz）高于最密片频（1024Hz），这一臂结构上到不了；留着是因为
        // 片长为零的后果正是本刀要消灭的静默无 tick。
        // SAFETY: 写 CNTV_CTL + 串口输出 + 停机；EL1、boot 单线程——本函数的调用窗。
        unsafe { freq_fatal(read_cntfrq(), dtb_freq, Some((freq, origin)), hz) };
    }
    // 下一代优化 #1：tick→ns 倒数乘-移对预计算（init 一次除法换热路径零
    // 除法）。写序 shift→mul：mul!=0 是快路有效性哨兵（单核启动期无并发
    // 读，纯防御序）；超 1GHz → (0,0) → ticks_to_ns 恒走精确慢路。
    let (m, s) = ns_reciprocal_for(freq);
    NS_SHIFT.store(s, Ordering::Relaxed);
    NS_MUL.store(m, Ordering::Relaxed);
    // B-1 前置修复（首跑实踩）：EL0 直读 CNTVCT（bench1 `mrs cntvct_el0` 计时）
    // 需 CNTKCTL_EL1.EL0VCTEN=1——复位 0 = EL0 读即 EC=0x18 陷阱 →
    // user_fault_exit 杀（fault 杀退出码为负故障码 -14、无 EOF；B-1 首跑时
    // 码为 0，死状是「跑完却零输出」）。
    // 显式开位 1（Linux 同款 enable）；RMW 保其它位（EVNT* 本核未用复位 0）；
    // 只开虚拟计数器——EL0PTEN（物理）无消费面不开（最小特权）。
    let kctl: u64;
    core::arch::asm!(
        "mrs {}, cntkctl_el1",
        out(reg) kctl,
        options(nostack, preserves_flags)
    );
    core::arch::asm!(
        "msr cntkctl_el1, {}",
        in(reg) kctl | 1 << 1,
        options(nostack, preserves_flags)
    );
    core::arch::asm!("isb", options(nostack, preserves_flags));
    if origin == FreqOrigin::Dtb {
        crate::uart_puts(b"TIMER: freq=");
        crate::uart_put_dec(freq);
        crate::uart_puts(b" src=dtb\n");
    }
    freq
}

/// 零频注入位（探针靴与 ktest 取频口样本专用）：在席时 [`read_cntfrq`] 的读数按 0——
/// 模拟固件没写 `CNTFRQ_EL0` 的机型。置位方两处：`kernel/src/main.rs` 在 fw_cfg 键
/// `opt/berry/zerofreq` 在席时的 boot 块、ktest 样本 `timer_freq_guard`（同一样本里
/// 置位后恢复）。默认恒假——生产靴的读数路径不变。
static ZERO_FREQ_INJECT: AtomicBool = AtomicBool::new(false);

/// 置零频注入位（见 [`ZERO_FREQ_INJECT`]）。
///
/// # Safety
/// boot 单线程、[`resolve_freq`] 之前调用（[`set_slice_hz`] 同契约）。
pub unsafe fn inject_zero_freq() {
    ZERO_FREQ_INJECT.store(true, Ordering::Relaxed);
}

/// 清零频注入位——ktest 取频口样本恢复现场用；生产靴没有任何调用者。
///
/// # Safety
/// boot 单线程、取频口样本的窗内调用（与置位成对）。
pub unsafe fn clear_zero_freq() {
    ZERO_FREQ_INJECT.store(false, Ordering::Relaxed);
}

/// 零频注入位是否在席（ktest 取频口样本恢复现场用：补值靴本身可以是带着注入位跑的）。
pub fn zero_freq_injected() -> bool {
    ZERO_FREQ_INJECT.load(Ordering::Relaxed)
}

/// 取频并缓存——全系统唯一的取频动作（hal 总体设计频率契约）：读 `CNTFRQ_EL0`
/// （[`ZERO_FREQ_INJECT`] 在席时按 0），按判定律 [`freq_resolve`] 取寄存器读数或设备树
/// `/timer` 的 `clock-frequency` 补值，记入 [`FREQ`]；此后 [`cntfrq`] 回它。boot 一开头
/// 就调一次（vDSO 频率快照、ktest 的时间类样本与 bench 都在 [`init`] 之前取频），[`init`]
/// 再调是幂等的。
///
/// 致命臂：零频，或取到的频率落在合理域 [`freq_in_domain`] 之外——先屏蔽定时器、串口
/// 报一行、停机，不返回。
///
/// # Safety
/// 写模块静态 + 系统寄存器（致命臂写 `CNTV_CTL`）；EL1、boot 单线程。
pub unsafe fn resolve_freq(dtb_freq: Option<u64>) -> (u64, FreqOrigin) {
    if !FREQ_DTB_SEEN.swap(true, Ordering::Relaxed) {
        FREQ_DTB.store(dtb_freq.unwrap_or(0), Ordering::Relaxed);
    }
    let reg = read_cntfrq();
    match freq_resolve(reg, dtb_freq) {
        Some((freq, origin)) if freq_in_domain(freq) => {
            FREQ.store(freq, Ordering::Relaxed);
            (freq, origin)
        }
        got => unsafe { freq_fatal(reg, dtb_freq, got, 0) },
    }
}

/// 本靴的设备树补值——[`resolve_freq`] 首次调用时的实参（`None` 表示没有补值）。
/// ktest 取频口样本恢复现场用。
pub fn dtb_freq() -> Option<u64> {
    let d = FREQ_DTB.load(Ordering::Relaxed);
    if FREQ_DTB_SEEN.load(Ordering::Relaxed) && d != 0 {
        Some(d)
    } else {
        None
    }
}

/// 坏频率致命停机（hal 总体设计频率契约）：先屏蔽定时器、在串口响亮报错、不返回。
/// 错误行形如 `TIMER: CNTFRQ=0 dtb=none ctl=11 -> fatal, halt`：`dtb=` 后是补值的十进制
/// 值或 `none`；`ctl=` 后是 `CNTV_CTL_EL1` 读回的 IMASK 与 ENABLE 两位（先 IMASK 后
/// ENABLE）——定时器保持屏蔽的在行证据。解出了频率却不合用时追加 ` freq=<n>
/// out-of-domain`，片长为零时追加 ` slice_hz=<hz> -> SLICE=0`。停机用 [`crate::halt`]：
/// 此刻 boot 的 DAIF 仍全屏蔽，是真停。
///
/// # Safety
/// 写 `CNTV_CTL`（经 [`mask`]）；EL1、boot 单线程、[`resolve_freq`] 或 [`init`] 之内。
unsafe fn freq_fatal(reg: u64, dtb_freq: Option<u64>, got: Option<(u64, FreqOrigin)>, hz: u64) -> ! {
    // SAFETY: 写 CNTV_CTL；EL1、boot 单线程（取频的调用窗）。
    unsafe { mask() };
    crate::uart_puts(b"TIMER: CNTFRQ=");
    crate::uart_put_dec(reg);
    crate::uart_puts(b" dtb=");
    match dtb_freq {
        Some(f) => crate::uart_put_dec(f),
        None => crate::uart_puts(b"none"),
    }
    if let Some((f, _)) = got {
        if hz != 0 {
            crate::uart_puts(b" freq=");
            crate::uart_put_dec(f);
            crate::uart_puts(b" slice_hz=");
            crate::uart_put_dec(hz);
            crate::uart_puts(b" -> SLICE=0");
        } else {
            crate::uart_puts(b" freq=");
            crate::uart_put_dec(f);
            crate::uart_puts(b" out-of-domain");
        }
    }
    crate::uart_puts(b" ctl=");
    let ctl = read_ctl() & 0b11;
    crate::uart_putc(b'0' + ((ctl >> 1) & 1) as u8);
    crate::uart_putc(b'0' + (ctl & 1) as u64 as u8);
    crate::uart_puts(b" -> fatal, halt\n");
    crate::halt()
}

/// 武装到**绝对截止时刻**（S-3a tickless park：浅 park 的 SLEEPQ 最近
/// deadline 武装面——子案 §9.5 步 A）。与 [`arm_slice`] 同纪律同形态（CVAL
/// 绝对编程 + CTL=ENABLE 不屏蔽），仅截止来源不同：arm_slice = now+SLICE
///（授片），arm_at = 调用者给定的绝对 deadline（SLEEPQ 队头到期时刻——
/// 过期值合法，compare 立即成立即醒，回环 expire 承接）。
///
/// # Safety
/// 写 CNTV 系统寄存器；EL1。
pub unsafe fn arm_at(deadline: u64) {
    core::arch::asm!(
        "msr cntv_cval_el0, {0}",
        in(reg) deadline,
        options(nostack, preserves_flags)
    );
    // CNTV_CTL: bit0=ENABLE、bit1=IMASK（1=屏蔽）。开+不屏蔽 = 0b01（非 0b11）。
    let ctl: u64 = 0b01;
    core::arch::asm!(
        "msr cntv_ctl_el0, {0}",
        in(reg) ctl,
        options(nostack, preserves_flags)
    );
    core::arch::asm!("isb", options(nostack, preserves_flags));
}

/// 武装一个时间片：**绝对编程**（`调度器设计.md` §4.1「绝对截止时间重编程」纪律，
/// 非可选）——读 `CNTVCT` 现值、算 `want = now + SLICE`，**但不把已编程的更早
/// 截止推迟**（S-6 判例：deadline 单调夹取）：`cur = CVAL` 现读，若
/// `now < cur < want` 则保留 `cur` 不写；否则（已过期 `cur<=now`，或 `cur` 比
/// 整片更远，如 park 遗留的 SLEEPQ 截止 > now+SLICE 之外的远值）全新武装
/// `want`。兼任 IRQ handler 内的 rearm（rearm-before-EOIR）——tick 入口时
/// CVAL 刚过期（`cur<=now`），走全新武装支 = 原语义零漂移。
///
/// **为什么必须夹取（S-6 楔死定谳）**：无夹取时每个切换点无条件写
/// `now+SLICE`，块驱动的快速切换（console-sender 重试环：spin→svc→block→
/// switch，切换间隔 ≪ SLICE）形成 **deadline 跑步机**——CVAL 被无限前推
/// 永不到期 ⇒ CNTV 永不 assert ⇒ 本核永不收 tick ⇒ 无抢占 ⇒ home 核的
/// 常驻任务（watchdog/服务）全饿死（实测楔死核 ticks 冻结=4、GIC RPR/HPPIR/
/// pend 全 idle、CVAL 恒 ≈ now+74~96ms < SLICE）。夹取后最近一次武装的截止
/// 仍是本核 tick 的硬底——最早 `SLICE` 内必响一次 tick。
///
/// 附带兑现「授片处取 min」（模块头 Phase 4+ 留后）：park 唤醒派发时若
/// SLEEPQ 截止早于整片终点，保留之 = min(最早超时, 片终点) 的提前落地。
///
/// 满片形（arm_slice 收紧刀 2026-11-22·深度优化）：本体退化为
/// [`arm_slice_cap`] 的 `cap=SLICE` 同值调用（[`slice_cap`] 回落律 ⇒ want
/// 逐位同旧——零漂移）；预算片收紧臂见 [`arm_slice_cap`]（两 API 互指，
/// 非授片臂〔`handle` rearm/idle 探测/boot 首臂〕恒走本满片形）。返回值同
/// [`arm_slice_cap`]（是否写过 CVAL），非授片臂的调用者不消费。
///
/// # Safety
/// 读 CNTVCT/CVAL + 写 CNTV 系统寄存器；EL1。
pub unsafe fn arm_slice() -> bool {
    // SAFETY: 读 SLICE（单核顺序读；init 单写后恒定）；写 CNTV；EL1。
    unsafe { arm_slice_cap(SLICE) }
}

/// 武装一个时间片、片长帽到 `cap`（arm_slice 收紧刀 2026-11-22·深度优化），
/// 返回是否写过 CVAL。`want = now + slice_cap(cap, SLICE)`——帽律单源
/// berry-tickface [`slice_cap`]（`0 < cap < SLICE` 取 cap：预算片终点成为
/// 定时锚——无更早既有臂被夹取保留、预算窗内无别的 tick 插入时，消费侧
/// Fair::tick 当拍烧穿 slice_left 置 THROTTLE，检测延迟从「到下 tick 边界」
/// 缩到 budget；两种例外由 sched.rs 续跑补臂按剩余预算重臂收口〔补审
/// 2026-11-23 勘正——原「耗点精确起爆」措辞过强〕；否则回落 SLICE：
/// cap==0 防御回落〔want==now 立即起爆面不触〕、cap≥SLICE 同值退化 =
/// [`arm_slice`] 满片逐位零漂移）。夹取与写臂全同 [`arm_slice`]：S-6 单调
/// 夹取复用（只在更早方向移动已编程截止——满片授片下 clamp 判定逐位同旧、
/// 收紧片只向早；[`handle`] 入口满片 rearm 的「最早 SLICE 内必一 tick」
/// 硬底不受影响）。消费面 = sched.rs `arm_after_grant`（授片臂）与续跑补臂
/// 两处，均只作用于 dl_grant 双门命中的预算 deadline——DL-only 裁决：Band
/// 轴 quantum 轮转不连带锐化。夹取保 cur 支不写 CNTV_CTL——深 park 遗留的
/// 屏蔽态由 [`mask`] 自 S34 起先把 CVAL 写成 `u64::MAX` 来解除（cur 为 MAX
/// 恒落重新武装支），本函数的夹取律零改动。
///
/// 返回 `true` = 本次写了 CVAL：现臂不晚于 now（已过期——例如 tick 入口
/// 收紧到的醒源截止在本拍处理体内流逝），或不早于 want（预算片比现臂更
/// 早）。`false` = 夹取保留了既有更早臂、未写。只有写过才可能盖掉更早的
/// 醒源截止——授片调用侧据此决定是否复收紧醒源（sched.rs
/// `retighten_wake_src`；未写时复收紧必为空操作，省一对 SLEEPQ 锁取放）。
///
/// # Safety
/// 读 CNTVCT/CVAL + 写 CNTV 系统寄存器；EL1。
pub unsafe fn arm_slice_cap(cap: u64) -> bool {
    let now = cntvct();
    // SAFETY: 单核顺序读；init 单写后恒定（零值走下方守卫）。
    let slice = unsafe { SLICE };
    debug_assert!(
        slice > 0,
        "TIMER：片长为零——timer::init 未跑或频率契约被破（arm_slice_cap 的调用序）"
    );
    if slice == 0 {
        // 片长为零 = 没有可武装的未来截止：继续算下去 `want == now`，写 CVAL 即
        // 当拍到期的起爆面。屏蔽后返回，不写 CVAL（init 零频守卫之外的第二道
        // 防线，release 构建同此）。
        // SAFETY: 写 CNTV_CTL；EL1（本函数的调用窗契约）。
        unsafe { mask() };
        return false;
    }
    let want = now + slice_cap(cap, slice);
    let cur = cval();
    // W3-Q31 同款：S-6 deadline 单调夹取判定单源 berry-tickface（host
    // 钉板 arm_slice_clamp——只在「更早」方向移动已编程截止）。
    match arm_slice_clamp(now, cur, want) {
        Some(w) => {
            unsafe { arm_at(w) };
            true
        }
        None => false,
    }
}

/// 屏蔽 CNTV 中断（IMASK=1，ENABLE 保持）——tickless 深 park 用（本核无
/// runnable 也无睡眠者）。倒计仍在跑，但中断不投。
///
/// **S34（调度审计，2026-11-24）：写 CTL 之前先把 CVAL 写成 `u64::MAX`**——深
/// park 的语义就是「无定时截止」（[`arm_at`]`(u64::MAX)` 本就是无限期睡眠者的
/// 现役写法）。旧形只写 CTL 不动 CVAL：残留的截止若落在 `(now, now+SLICE)` 内，
/// 此后经非定时器中断唤醒并派发时，[`arm_slice_cap`] 的 S-6 夹取命中保 cur 支
///（既不写 CVAL 也不写 CTL），定时器带着即将到期的 CVAL 留在屏蔽态——到期不投
/// 中断、该核没有 tick。CVAL 为 MAX 后夹取恒落重新武装支（`cur ≥ want`）→
/// `arm_at(want)` 解屏蔽；[`cval`] 的两个读者遇 MAX 语义不变：[`arm_slice_cap`]
/// 即重写，`retighten_wake_src` 与授片收紧臂的 `tighten_deadline(nearest, MAX)`
/// 把 CVAL 收紧到真醒源（只向早）。S-6 夹取只保「更早的截止」，不受影响。
///
/// # Safety
/// 写 CNTV 系统寄存器；EL1。
pub unsafe fn mask() {
    let far: u64 = u64::MAX; // 无定时截止：残留截止不再能落进保 cur 支
    core::arch::asm!(
        "msr cntv_cval_el0, {0}",
        in(reg) far,
        options(nostack, preserves_flags)
    );
    let ctl: u64 = 0b11; // ENABLE=1, IMASK=1
    core::arch::asm!(
        "msr cntv_ctl_el0, {0}",
        in(reg) ctl,
        options(nostack, preserves_flags)
    );
    core::arch::asm!("isb", options(nostack, preserves_flags));
}

/// 只写比较截止 `CNTV_CVAL_EL0`、不动 CTL——ktest 收尾的测试缝隙：[`mask`] 自
/// S34 起连带把 CVAL 写成 `u64::MAX`，把定时器恢复成存盘的 (CVAL, CTL) 时须
/// **先按存盘的 ENABLE/IMASK 定型控制寄存器、最后用本口写回 CVAL**（顺序反了，
/// 定型那一步的 `mask()` 会把刚写回的 CVAL 冲成 MAX）。生产路径的 CVAL 写者仍
/// 只有 [`arm_at`] 与 [`mask`] 两处，本口不进生产路径。
///
/// # Safety
/// 写 CNTV 系统寄存器；EL1。
pub unsafe fn write_cval(deadline: u64) {
    core::arch::asm!(
        "msr cntv_cval_el0, {0}",
        in(reg) deadline,
        options(nostack, preserves_flags)
    );
    core::arch::asm!("isb", options(nostack, preserves_flags));
}

/// 关 CNTV（ENABLE=0）——彻底停（区别于 [`mask`] 的仅屏蔽）。
///
/// # Safety
/// 写 CNTV_CTL；EL1。
#[allow(dead_code)]
pub unsafe fn disable() {
    let ctl: u64 = 0b00;
    core::arch::asm!(
        "msr cntv_ctl_el0, {0}",
        in(reg) ctl,
        options(nostack, preserves_flags)
    );
    core::arch::asm!("isb", options(nostack, preserves_flags));
}

/// IRQ handler 钩子（`exception_irq` 在 EOIR 前调）：rearm 时间片（去活电平）。
/// Step 4 不触发（IRQ 未解蔽）；Step 5 起规律调用。
/// **S-3a F-E11 执法点**：rearm（CVAL 绝对重编程）唯一合法入口 = 本 timer
/// IRQ 入口——非 tick 尾（授片后遗 rearm = 与 CVAL 绝对编程脱钩）。授片
/// arm / rearm 二分：授片 arm = 调度侧自武装（park_recheck 出选真任务时
/// `arm_slice`，≠ rearm）；rearm = 本处去活电平铁序（电平触发 CNTV 先重编
/// 程 CVAL 再 EOIR，否则 EOIR 后线仍高立即重投）。
/// 每核 CNTV 中断触发数（切片 11 副核空闲退避的证据面）。sched 的 `note_tick` 在
/// `!par_enabled() && me != 0` 时早退，bringup 后、PAR gate 前的空闲窗口里 AP 的 tick
/// 不计数——退避证据要在 HAL 入口数，不依赖 sched 的参与门。
static FIRES: [core::sync::atomic::AtomicU64; crate::smp::MAX_CPUS_V2] =
    [const { core::sync::atomic::AtomicU64::new(0) }; crate::smp::MAX_CPUS_V2];

pub fn cpu_fires(cpu: usize) -> u64 {
    if cpu >= crate::smp::MAX_CPUS_V2 {
        return 0;
    }
    FIRES[cpu].load(Ordering::Relaxed)
}

pub fn handle() {
    FIRES[crate::smp::cpu_id().min(crate::smp::MAX_CPUS_V2 - 1)].fetch_add(1, Ordering::Relaxed);
    // SAFETY: IRQ 上下文、单核无并发。返回值（是否写过 CVAL）不消费——
    // 入口 CVAL 刚过期，这里恒为写臂。
    unsafe { arm_slice() };
}

/// 读虚拟计数器 `CNTVCT_EL0`（周期数）。调度器时间片按**周期数记账**（2b-4 起，
/// 路线图 Phase 2b：LiteOS-M `OsSchedTimeConvertFreq` 式——DVFS 改频后按新频率
/// 重新换算，时间片实际时长不随频率漂移）；`clock_read`（3-1）由此换算纳秒。
pub fn cntvct() -> u64 {
    let v: u64;
    // SAFETY: 只读计数器。
    unsafe { core::arch::asm!("mrs {0}, cntvct_el0", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// 读已编程的比较截止 `CNTV_CVAL_EL0`（周期数）。[`arm_slice`] 的 deadline
/// 单调夹取输入（S-6：防块驱动快速切换的 deadline 跑步机饿死 tick）。
pub fn cval() -> u64 {
    let v: u64;
    // SAFETY: 只读比较寄存器。
    unsafe { core::arch::asm!("mrs {0}, cntv_cval_el0", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// 读定时器控制寄存器 `CNTV_CTL_EL0` 原值（bit0=ENABLE、bit1=IMASK——1=屏蔽、
/// bit2=ISTATUS——只读，定时器条件成立与否，ENABLE=1 时随计数器走）。
/// 调度审计 S34 钉板的观察口：深 park 的 [`mask`] 之后 [`arm_slice`] 是否真把屏蔽
/// 位清掉（保 cur 支不写 CTL 的病理面只能读寄存器显形）。纯读、不武装。要与存盘
/// 值比较时只比 ENABLE 与 IMASK 两位：ISTATUS 不是可恢复的目标。
pub fn ctl() -> u64 {
    let v: u64;
    // SAFETY: 只读控制寄存器。
    unsafe { core::arch::asm!("mrs {0}, cntv_ctl_el0", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// 系统计数器频率（Hz）——全系统唯一的取频点（hal 总体设计频率契约）。[`resolve_freq`]
/// 之后回解析值：寄存器读数，或寄存器为零时设备树 `/timer` 的 `clock-frequency` 补值；
/// 尚未解析（缓存为 0）时回落直读寄存器——`clock_read` 在 boot 最早期也可能被调，不
/// 依赖解析顺序。QEMU virt 实测 62.5MHz，**不硬编码**。
pub fn cntfrq() -> u64 {
    let cached = FREQ.load(Ordering::Acquire);
    if cached != 0 {
        cached
    } else {
        read_cntfrq()
    }
}

/// CNTVCT 周期 → 纳秒（`syscall::vct_ns`（intent 双帽/相对 deadline）与
/// S4-b 区间计费结算的共用换算源）。快路 = 预计算乘-移（1 mul + 1 shift，
/// 除法消解）；慢路（init 前 / tick 超域 / 频率异常）= 原两除精确式（先商
/// 后余防中间溢出，频率取自 [`cntfrq`]——解析之后是解析值，不依赖 init 顺序）。QEMU
/// virt（ns/tick=16 二进精准）两路逐位一致；真机非二进频率快路每 tick 误差
/// ≤ 0.5ns（半 ulp）。freq==0 → 0 只是不除零的保底值（时间帽因此不触发）；
/// 零频的处置在 [`resolve_freq`] 的守卫，本函数不承担。
pub fn ticks_to_ns(ticks: u64) -> u64 {
    let mul = NS_MUL.load(Ordering::Relaxed);
    let shift = NS_SHIFT.load(Ordering::Relaxed);
    let freq = cntfrq();
    berry_tickface::ticks_to_ns(ticks, mul, shift, freq)
}

/// 一个时间片的周期数（`FREQ / SLICE_HZ`；[`init`](fn.init.html) 后有效）。
/// 时间片授予量（grant）的唯一来源——class 层不再持有 tick 数常量。
pub fn slice_cycles() -> u64 {
    // SAFETY: 单核顺序读；init 先于一切调度路径。
    unsafe { SLICE }
}

/// 换算给定 slice 频率的时间片周期数（`cntfrq / hz`——§1.6-补
/// `sched_slice_hz` 消费动作「slice_cycles = FREQ / sched_slice_hz」的
/// 单源算式：[`init`] 的 SLICE 与 bootparams eco 行共用，防两处除式漂移）。
/// `hz != 0` 前置归调用方（bootparams 解析域 [16,1024]；缺省
/// [`SLICE_HZ`]）。频率取自 [`cntfrq`]（已解析用解析值，否则现读寄存器——eco 行在
/// init 前打的 boot 语境）。
pub fn slice_cycles_for_hz(hz: u64) -> u64 {
    cntfrq() / hz
}

/// 设置时间片频率覆盖（G5 boot-params 消费端 + CP-06 loadgen 探针早读块
/// 共两个调用点——kernel/src/bootparams.rs `apply_and_report`（产品通道）与
/// kernel/src/main.rs loadgen 配置早读（探针通道，2026-11-16 起；四臂同值
/// 注入见 research/调度彻底计划/13-首份AB报告-loadgen.md §1.1））。`hz == 0`
/// 忽略（= 缺席）；域执法 [16,1024] 归解析端。
///
/// # Safety
/// boot 单线程、[`init`] 之前调用（init 消费覆盖值换算 SLICE）。
pub unsafe fn set_slice_hz(hz: u64) {
    if hz != 0 {
        SLICE_HZ_OVR = hz;
    }
}

/// 寄存器读数的唯一读点：`mrs cntfrq_el0`，[`ZERO_FREQ_INJECT`] 在席时按 0。
fn read_cntfrq() -> u64 {
    if ZERO_FREQ_INJECT.load(Ordering::Relaxed) {
        return 0;
    }
    let v: u64;
    // SAFETY: 只读计数器频率寄存器；EL1，无副作用。
    unsafe { core::arch::asm!("mrs {0}, cntfrq_el0", out(reg) v, options(nostack, preserves_flags)) };
    v
}

/// 读定时器控制寄存器 `CNTV_CTL_EL0` 原值（bit0=ENABLE、bit1=IMASK、bit2=ISTATUS）。
/// [`freq_fatal`] 的错误行取证用——屏蔽后读回 IMASK 与 ENABLE 两位。
fn read_ctl() -> u64 {
    let v: u64;
    // SAFETY: 只读控制寄存器。
    unsafe { core::arch::asm!("mrs {0}, cntv_ctl_el0", out(reg) v, options(nostack, preserves_flags)) };
    v
}
