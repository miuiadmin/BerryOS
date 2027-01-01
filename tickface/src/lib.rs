//! berry-tickface——CNTV 滴答账纯函数面（W3-Q31，自 `arch/aarch64/src/
//! timer.rs` 外迁）。
//!
//! 单源纪律（同 berry-dtbface/hofface）：**判定律唯一事实源在此**，
//! `arch/aarch64/src/timer.rs` 机械壳 re-export 消费（寄存器臂
//! `mrs`/`msr`、原子 static、`static mut` 留壳）。零依赖纯值域——
//! host 可测钉板（`cfg_attr(not(test), no_std)` 双面）。
//!
//! 七面：
//! 1. [`ns_reciprocal_for`]：tick→ns 倒数乘-移对预计算（最大 shift 精度
//!    最优 + mul 上界无溢判，`const fn`——编译期可独立钉板）。
//! 2. [`ns_fast_path`]/[`ns_slow_path`]：ticks→ns 快/慢双路（快路资格判
//!    `mul != 0 ∧ tick < 2^52`；慢路两除精确式——先商后余防中间溢出）。
//! 3. [`arm_slice_clamp`]：S-6 deadline 单调夹取律（`now < cur < want`
//!    保留 `cur`——防块驱动快速切换的 deadline 跑步机饿死 tick）。
//! 4. [`slice_budget`]：slice 预算再装数学（`freq / SLICE_HZ`；freq==0
//!    → 0 只是不除零的保底值，零频的处置在 `timer::init` 的守卫）。
//! 5. [`slice_cap`]：授片臂收紧律（`0 < grant < slice` 取 grant、否则回落
//!    slice——arm_slice_cap 的片长帽，arm_slice 收紧刀 2026-11-22）。
//! 6. [`vct_delta`]：LAST_VCT 回绕窗增量（`last==0` 首读零增量 +
//!    `wrapping_sub` u64 回绕安全——计数器自然回绕下 delta 仍正确）。
//! 7. [`ticks_to_ns_exact`]：先商后余的精确换算（两段饱和不 panic——
//!    调度审计 S25：自查换算的饱和封顶面，host 对拍钉板）。
//!
//! 纪律（自 timer.rs 逐字继承）：
//! - **纯函数、零 panic、零 unsafe**——异常频率（0 / >1GHz）→ (0,0) 只走
//!   慢路，语义与旧两除式逐位一致。
//! - 溢出界证明见各函数 doc；全域快慢两路逐位一致由 host 测试 + 编译期
//!   `const _` 钉板双保险。

#![cfg_attr(not(test), no_std)]

/// 时间片频率（每秒切片数）。10Hz → 每 100ms 一 tick（slice=6.25M cycles
/// @62.5MHz）。调小→切片长（切换少、开销低）；调大→更公平但切换多。
pub const SLICE_HZ: u64 = 10;

/// 快路适用域上界：tick < 2^52（@62.5MHz ≈ 2.35 年单调 uptime；24MHz ≈
/// 6.1 年）。与 mul 上界（[`NS_MUL_CAP`]）联立保证快路单乘无溢。
pub const NS_FAST_DOMAIN_TICKS: u64 = 1 << 52;

/// mul 上界 = 2^(64-52)：`tick < 2^52 ∧ mul < 2^12 ⇒ tick·mul < 2^64`。
pub const NS_MUL_CAP: u64 = 1 << 12;

/// [`ns_reciprocal_for`] 搜索循环的上界（不含）。循环体里最大的被乘积是
/// `2^(本值−1)·2e9`，须在 `u64` 内——下方两枚 const 钉板把这个关系锁在编译期。
const NS_SHIFT_LOOP_MAX: u32 = 34;

// 溢界钉板（const 求值里乘法溢出即编译失败）：循环体的最大被乘积，以及取整式的
// 最大值 `num + freq/2`（freq 取到 `u64::MAX` 也不溢）。
const _: u64 = (1u64 << (NS_SHIFT_LOOP_MAX - 1)) * 2_000_000_000;
const _: u64 = (1u64 << (NS_SHIFT_LOOP_MAX - 1)) * 1_000_000_000 + u64::MAX / 2;

/// 给定 CNTFRQ 预计算 tick→ns 倒数乘-移对：`(tick·mul) >> shift ≈
/// tick·1e9/freq`。取最大 shift（精度最优）且 mul < [`NS_MUL_CAP`]（与
/// [`NS_FAST_DOMAIN_TICKS`] 联立保证快路域内单乘无溢）。mul = round(2^shift·
/// 1e9/freq)（round-half-up）→ 每 tick 误差 ≤ 半 ulp ≤ 0.5ns——「<1ns/tick」
/// 合同对任意频率构造成立；ns/tick 二进精准的频率（QEMU virt 62.5MHz =
/// 16ns）误差恰 0。freq==0 / >1GHz（ns/tick < 1，现实 CNTFRQ 1–100MHz 外
/// 的防御面）→ (0, 0)（只走慢路）。纯 const fn：不写 static，编译期可
/// 独立钉板。
pub const fn ns_reciprocal_for(freq: u64) -> (u64, u32) {
    if freq == 0 || freq > 1_000_000_000 {
        return (0, 0);
    }
    // 最大 shift 判据（全整数，免 u128）：round(2^s·1e9/f) ≤ CAP−1
    //   ⟺ 2^s·1e9/f < CAP − 1/2 ⟺ 2^s·2e9 < f·(2·CAP−1)。
    // 溢界：循环界 [`NS_SHIFT_LOOP_MAX`] 自身防溢——循环体里最大的被乘积是
    // 2^33·2e9 ≈ 1.72e19 < 2^64（上方的 const 钉板：界被改大即编译失败）。
    // 现行守卫 f ≤ 1e9 ⇒ bound ≤ 8.2e12，s 至多走到 12；循环界只在频率守卫被
    // 放宽时才起作用。原界 44 配的旧注「2^43·2e9 ≤ 8.8e18」算错了：那是
    // 1.76e22，早已溢出——一直没踩到靠的只是频率守卫。
    // f ≤ 1e9 ⇒ f·(2·CAP−1) < 8.2e12 同无溢（freq 守卫已锁）。
    let bound = freq * (2 * NS_MUL_CAP - 1);
    let mut s: u32 = 0;
    while s < NS_SHIFT_LOOP_MAX && (1u64 << s) * 2_000_000_000 < bound {
        s += 1;
    }
    if s == 0 {
        return (0, 0); // round(1e9/f) ≥ CAP（频率低于 244171 Hz，约 244 kHz）：快路给不出精度，弃
    }
    let num = (1u64 << (s - 1)) * 1_000_000_000;
    // 循环界下 s−1 ≤ 33 ⇒ num ≤ 8.6e18，再加 freq/2（至多 u64::MAX/2）仍 < 2^64
    //（上方的第二枚 const 钉板）；现行守卫下 s−1 ≤ 11，num ≤ 2.0e12。
    ((num + freq / 2) / freq, s - 1)
}

/// ticks→ns 快路资格判 + 值：`mul != 0`（init 预计算有效哨兵）`∧ tick <
/// [`NS_FAST_DOMAIN_TICKS`]`（域界内单乘无溢）时返回 `(tick·mul) >> shift`；
/// 否则 `None`（走 [`ns_slow_path`]）。纯 const fn——寄存器/原子面留壳，
/// 编译期钉板可直达。
pub const fn ns_fast_path(ticks: u64, mul: u64, shift: u32) -> Option<u64> {
    if mul != 0 && ticks < NS_FAST_DOMAIN_TICKS {
        // 域内无溢：tick < 2^52 ∧ mul < 2^12 ⇒ 乘积 < 2^64。
        Some((ticks * mul) >> shift)
    } else {
        None
    }
}

/// ticks→ns 慢路（两除精确式＋全域饱和）：`(ticks/freq)·1e9 +
/// (ticks%freq)·1e9/freq`——先商后余，商段与余段各自
/// `saturating_mul`、合计 `saturating_add`：`ticks` 取到 `u64::MAX` 也只
/// 封顶在 `u64::MAX`（单调不降），不出平台值、不 panic。与
/// [`ticks_to_ns_exact`] 同形（本函数是慢路入口的别名面）；`freq == 0` → 0
/// 只是不除零的保底值（时间帽因此不触发）；零频的处置在 `timer::init`
/// 的守卫，本函数不承担。const fn——编译期钉板可直达。
pub const fn ns_slow_path(ticks: u64, freq: u64) -> u64 {
    ticks_to_ns_exact(ticks, freq)
}

/// ticks→ns 双路合流（快路优先，快路资格判失格即慢路）——`timer::
/// ticks_to_ns` 单源形态。boot 早期（init 前 mul==0）或 tick 超域自动落
/// 慢路（freq 由调用侧直读 CNTFRQ，不依赖 init 顺序）。
pub fn ticks_to_ns(ticks: u64, mul: u64, shift: u32, freq: u64) -> u64 {
    match ns_fast_path(ticks, mul, shift) {
        Some(v) => v,
        None => ns_slow_path(ticks, freq),
    }
}

/// CNTVCT 周期 → 纳秒的**先商后余精确换算**（两段饱和、全域不 panic——调度审计
/// S25：`sched_getattr` 自查臂换算的单源）：`(ticks/freq)·1e9 +
/// (ticks%freq)·1e9/freq`，商段 `saturating_mul`、合计 `saturating_add`——`ticks`
/// 取到 `u64::MAX` 也只封顶在 `u64::MAX`（单调不降），不出平台值。对照两种旧形：
/// 直接 `ticks.saturating_mul(1e9)/freq` 在 `ticks ≥ u64::MAX/1e9`（62.5MHz 下
/// 开机约 295 秒）即先饱和再相除，商恒为 `u64::MAX/freq` 的平台值（远小于真值
/// 且恒定）；[`ns_slow_path`] 同式但不饱和，超大 tick 的商段乘法溢出。与
/// [`ns_slow_path`] 在后者不溢出的域内逐位一致；`freq == 0` → 0（旧契约同款，
/// 帽不触发、方向安全）。纯 `const fn`——编译期钉板可直达。
pub const fn ticks_to_ns_exact(ticks: u64, freq: u64) -> u64 {
    if freq == 0 {
        return 0;
    }
    (ticks / freq)
        .saturating_mul(1_000_000_000)
        .saturating_add((ticks % freq).saturating_mul(1_000_000_000) / freq)
}

/// S-6 deadline 单调夹取判定（arm_slice 资格判）：`cur > now ∧ cur < want`
/// 时**保留已编程截止**（返回 `None` = 不写；块驱动快速切换的 deadline
/// 跑步机——CVAL 被无限前推永不到期 ⇒ tick 饿死核——的楔死防御，判例
/// 见 timer.rs 模块头 S-6）。否则（已过期 `cur ≤ now`，或 `cur` 比整片
/// 更远——如 park 遗留的 SLEEPQ 远截止）返回 `Some(want)` 全新武装。
///
/// 溢出界：`want = now + SLICE` 由调用侧计算——CNTFRQ ≤ 1GHz ∧
/// SLICE_HZ ≥ 1 ⇒ SLICE < 2^30；now 现实域 < 2^52 ⇒ want < 2^53 无溢。
pub fn arm_slice_clamp(now: u64, cur: u64, want: u64) -> Option<u64> {
    if cur > now && cur < want {
        None
    } else {
        Some(want)
    }
}

/// 授片臂收紧律（arm_slice 收紧刀 2026-11-22·深度优化）：`arm_slice_cap`
/// 的片长帽——`grant ∈ (0, slice)` 时收紧到 `grant`（预算片在耗点精确
/// 起爆），否则回落满片 `slice`（`grant == 0` 防御回落——`want == now`
/// 立即起爆面不触；`grant >= slice` 同值退化 = 满片臂逐位零漂移）。纯值
/// 律：`slice` 由调用侧给（freq 换算单源 timer.rs `init` 的 SLICE——本
/// crate 零 freq 知识，与 [`slice_budget`] 分工同款）。
pub fn slice_cap(grant: u64, slice: u64) -> u64 {
    if grant > 0 && grant < slice {
        grant
    } else {
        slice
    }
}

/// slice 预算再装数学：`freq / SLICE_HZ`（10Hz → 6.25M cycles @62.5MHz）。
/// freq==0 → 0 只是不除零的保底值（init 前调用者拿 0 片；零片长的武装面由
/// `timer.rs` `arm_slice_cap` 的守卫拦下，零频的处置在 `timer::init` 的守卫）。
/// 截尾不四舍五入（与旧 `SLICE = FREQ / SLICE_HZ` 逐位一致）。
pub fn slice_budget(freq: u64) -> u64 {
    if freq == 0 {
        return 0;
    }
    freq / SLICE_HZ
}

/// LAST_VCT 回绕窗增量（tick 记账 delta）：`last == 0` 首读零增量（boot
/// 后第一 tick 前无基线——delta=0 不扣 slice）；否则
/// `now.wrapping_sub(last)`——**u64 回绕窗防御**：CNTVCT 单调递增至 2^64
/// 自然回绕（@62.5MHz 需 ~9,223 年，真机不受击；数学面回绕差 = 真增量
/// mod 2^64，回绕前后 delta 记账连续不断流）。`last == 0` 是「未初始化
/// 哨兵」而非「时刻 0」——首读建基线免计费。
pub fn vct_delta(now: u64, last: u64) -> u64 {
    if last == 0 {
        0
    } else {
        now.wrapping_sub(last)
    }
}

/// 取频来源（[`freq_resolve`] 的第二元——`timer::init` 与 ktest 断言的区分面）。
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum FreqOrigin {
    /// `CNTFRQ_EL0` 寄存器读数。
    Register,
    /// 设备树补值（DTB `/timer` 节点的 `clock-frequency`）。
    Dtb,
}

/// 取频判定律（hal 总体设计频率契约）：`reg`（寄存器读数）非零取寄存器——设备
/// 树值不覆盖；`reg` 为零而设备树值非零取设备树；其余 `None`。零频是致命错误、
/// 由 `timer::init` 拦下（串口报错、保持定时器屏蔽、不返回），本函数只做判定：
/// 不写静态、不 panic。纯 `const fn`——host 钉板与编译期钉板可直达。
pub const fn freq_resolve(reg: u64, dtb: Option<u64>) -> Option<(u64, FreqOrigin)> {
    if reg != 0 {
        Some((reg, FreqOrigin::Register))
    } else if let Some(d) = dtb {
        if d != 0 {
            Some((d, FreqOrigin::Dtb))
        } else {
            None
        }
    } else {
        None
    }
}

/// 频率合理域的下界（Hz）：1MHz。取到的频率低于它即致命——倒数对的快路下限是
/// 244171Hz（再低乘子为 0），片长在密片频下也逼近零；现役 SoC 的系统计数器在
/// 1MHz 到 100MHz 量级（QEMU virt 62.5MHz），下界比它们再低一个数量级。
pub const FREQ_HZ_MIN: u64 = 1_000_000;
/// 频率合理域的上界（Hz）：`CNTFRQ_EL0` 是 32 位寄存器，这是它能表达的最大值。
pub const FREQ_HZ_MAX: u64 = u32::MAX as u64;

/// 频率合理域（[`FREQ_HZ_MIN`]，[`FREQ_HZ_MAX`]，两端含）。域外的频率不进调度——
/// 过小的片长为零、过大的换算溢出，表现都是静默的坏时间。纯 `const fn`。
pub const fn freq_in_domain(freq: u64) -> bool {
    freq >= FREQ_HZ_MIN && freq <= FREQ_HZ_MAX
}

// ---- 编译期钉板（const 求值，零运行时成本）----

const _: () = {
    // QEMU virt CNTFRQ=62.5MHz 的倒数对 = (2048,7)（16ns/tick 二进精准
    // ——误差恰 0）。
    let (mul, shift) = ns_reciprocal_for(62_500_000);
    assert!(mul == 2048 && shift == 7, "QEMU virt reciprocal pair");
    // 域内快慢两路逐位一致（密集 0..4096 + 对数抽样至域界 2^52−1，乘积
    // 全程无溢即顺带实证）；域界本身恰失格。Option 比较在 const 语境不
    // 稳定——match 展开（None 视为失配）。
    const FQ: u64 = 62_500_000;
    let mut t: u64 = 0;
    while t < 4096 {
        let e = ns_slow_path(t, FQ);
        match ns_fast_path(t, mul, shift) {
            Some(v) => assert!(v == e, "dense equivalence"),
            None => assert!(false, "dense: fast path None"),
        }
        t += 1;
    }
    t = 1;
    while t < NS_FAST_DOMAIN_TICKS {
        let e = ns_slow_path(t, FQ);
        match ns_fast_path(t, mul, shift) {
            Some(v) => assert!(v == e, "log-sweep equivalence"),
            None => assert!(false, "log-sweep: fast path None"),
        }
        t = t * 2 + 12345;
    }
    match ns_fast_path(NS_FAST_DOMAIN_TICKS, mul, shift) {
        Some(_) => assert!(false, "domain edge must fail fast path"),
        None => {}
    }
    // 24MHz 非二进频率钉 (2667,6) 且每 tick 误差 ≤ 0.5ns。
    let (m24, s24) = ns_reciprocal_for(24_000_000);
    assert!(m24 == 2667 && s24 == 6, "24MHz reciprocal pair");
    let lhs = m24 * 24_000_000;
    let rhs = 1_000_000_000u64 << s24;
    let d = if lhs > rhs { lhs - rhs } else { rhs - lhs };
    assert!(2 * d <= 24_000_000, "24MHz per-tick error <= 0.5ns");
    // 异常频率防御面 → (0,0)。
    let (m0, s0) = ns_reciprocal_for(0);
    let (m2g, s2g) = ns_reciprocal_for(2_000_000_000);
    assert!(m0 == 0 && s0 == 0 && m2g == 0 && s2g == 0, "abnormal freq guard");
};

// 调度审计 S25 编译期钉板：先商后余精确换算——2e10 周期 @62.5MHz 恰 320e9 ns
// （旧式先乘饱和得 u64::MAX/freq 平台值）；u64::MAX 封顶不 panic。
const _: () = {
    assert!(ticks_to_ns_exact(20_000_000_000, 62_500_000) == 320_000_000_000, "exact 320s");
    assert!(ticks_to_ns_exact(u64::MAX, 62_500_000) == u64::MAX, "exact saturates at u64::MAX");
    assert!(ticks_to_ns_exact(12345, 0) == 0, "exact zero freq guard");
};

// ============================================================================
// BerryOS Scheduler v2.0: TEO/Menu Hybrid C-State Predictor + Coalescing Slack
// ============================================================================

/// ARM64 空闲 C-State 描述符（纯值域、零浮点、零分配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CStateDesc {
    /// 退出该低功耗状态的最坏唤醒延迟（ns）。
    pub exit_lat_ns: u64,
    /// 进入该状态相对更浅状态能回本的最短驻留时间（ns，target residency）。
    pub min_residency_ns: u64,
    /// 该状态的稳态功耗估计（mW）。
    pub power_mw: u32,
    /// 进该状态要发给固件的 PSCI `power_state`（原格式）：DT 表 = `arm,psci-suspend-param` 原值；
    /// 缺省 ARM 阶梯 = 按深度合成的原格式 power_state（C1 0 / C2 0x4000_0000 核 power down / C3 0x4000_0001 簇 power down，与 `psface::cstate_power_state` 同值）；
    /// 0 = 未给——消费方按深度合成回退（零漂移）。
    pub psci_param: u32,
}

/// 默认 4 级 ARM64 C-State 阶梯（由浅到深单调排列）：
/// - C0：WFI（时钟门控，即时唤醒）
/// - C1：Core Retention（核心保持态）
/// - C2：Core Off（PSCI 核心下电，L1 刷回）
/// - C3：Cluster Off（PSCI 簇下电，L2 刷回）
pub const DEFAULT_ARM_CSTATES: [CStateDesc; 4] = [
    // C0: WFI
    CStateDesc {
        exit_lat_ns: 1_000,
        min_residency_ns: 0,
        power_mw: 500,
        psci_param: 0,
    },
    // C1: Core Retention
    CStateDesc {
        exit_lat_ns: 20_000,
        min_residency_ns: 80_000,
        power_mw: 200,
        psci_param: 0,
    },
    // C2: Core Off
    CStateDesc {
        exit_lat_ns: 150_000,
        min_residency_ns: 600_000,
        power_mw: 50,
        psci_param: 0x4000_0000,
    },
    // C3: Cluster Off
    CStateDesc {
        exit_lat_ns: 600_000,
        min_residency_ns: 2_500_000,
        power_mw: 10,
        psci_param: 0x4000_0001,
    },
];

// ── K3 刀 3-1：cstate 表可替换（DT `cpu-idle-states` 解析后注册；缺省 = 上面的 ARM 表） ────
// `&'static [CStateDesc]` 是胖指针（ptr + len）——stable 没暴露 `metadata()`，但**切片的
// metadata 就是 len**，能拆成 `AtomicPtr<CStateDesc>` + `AtomicUsize`。注册写 LEN 先、PTR 后
//（Release）；读 PTR 先（Acquire）——PTR 非空 ⇒ LEN 已就绪。`null` = 缺省表。
// 注册期单核上下文恰一次；运行期只读。表项数上限 [`CSTATES_MAX`]（栈上不要——切片只在 static）。
pub const CSTATES_MAX: usize = 8;

static CSTATES_PTR: core::sync::atomic::AtomicPtr<CStateDesc> = core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());
static CSTATES_LEN: core::sync::atomic::AtomicUsize = core::sync::atomic::AtomicUsize::new(0);

/// 注册 cstate 表（启动期、单核、恰一次）。`None` = 注销回缺省。返 `false` = 已有表拒覆盖
/// 或表长 0 / 超 [`CSTATES_MAX`] / 不是 `CStateDesc` 的升序（exit_lat 必须单调——TEO 的二分
/// 依赖它）。
pub fn register_cstates(table: Option<&'static [CStateDesc]>) -> bool {
    let Some(t) = table else {
        CSTATES_PTR.store(core::ptr::null_mut(), core::sync::atomic::Ordering::Release);
        return true;
    };
    if t.is_empty() || t.len() > CSTATES_MAX {
        return false;
    }
    if t.windows(2).any(|w| w[0].exit_lat_ns >= w[1].exit_lat_ns) {
        return false;
    }
    if !CSTATES_PTR.load(core::sync::atomic::Ordering::Acquire).is_null() {
        return false;
    }
    CSTATES_LEN.store(t.len(), core::sync::atomic::Ordering::Release);
    CSTATES_PTR.store(t.as_ptr() as *mut CStateDesc, core::sync::atomic::Ordering::Release);
    true
}

/// 当前生效的 cstate 表——注册表或缺省。整段只读，调用方不持有跨帧。
pub fn active_cstates() -> &'static [CStateDesc] {
    let p = CSTATES_PTR.load(core::sync::atomic::Ordering::Acquire);
    if p.is_null() {
        return &DEFAULT_ARM_CSTATES;
    }
    let n = CSTATES_LEN.load(core::sync::atomic::Ordering::Acquire);
    // 安全性：只由 register_cstates 写入 &'static [CStateDesc] 的 ptr+len；运行期不改不释放。
    unsafe { core::slice::from_raw_parts(p, n) }
}

// ── 按簇分份（per-cluster）空闲表：真 big.LITTLE 常按簇给不同 `cpu-idle-states` ──────────────
// 全局单表（上面）保留为"缺省/启动核"份；这里最多 [`CSTATES_CLUSTERS_MAX`] 份带 CPU 掩码的簇表。
// `active_cstates_for(cpu)` 先找掩码含该核的簇表，没有就落回全局——既有调用方零漂移。注册纪律同全局：
// 掩码非零、与已注册簇不重叠、有空槽、表严格升序；注销按掩码精确匹配。
pub const CSTATES_CLUSTERS_MAX: usize = 4;

struct ClusterTable {
    mask: core::sync::atomic::AtomicU32,
    ptr: core::sync::atomic::AtomicPtr<CStateDesc>,
    len: core::sync::atomic::AtomicUsize,
}

const fn cluster_table_zero() -> ClusterTable {
    ClusterTable {
        mask: core::sync::atomic::AtomicU32::new(0),
        ptr: core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
        len: core::sync::atomic::AtomicUsize::new(0),
    }
}

// 非 Copy 的原子结构不能 `[x; N]` 重复——显式列 4 份，编译期钉与 CSTATES_CLUSTERS_MAX 一致。
static CLUSTER_TABLES: [ClusterTable; 4] =
    [cluster_table_zero(), cluster_table_zero(), cluster_table_zero(), cluster_table_zero()];
const _: () = assert!(CSTATES_CLUSTERS_MAX == 4);

fn cstates_table_ok(t: &[CStateDesc]) -> bool {
    !t.is_empty() && t.len() <= CSTATES_MAX && !t.windows(2).any(|w| w[0].exit_lat_ns >= w[1].exit_lat_ns)
}

/// 注册/注销按簇的空闲表：`Some(table)` 注册到掩码 `mask`（返 false = 掩码 0 / 表坏 / 与已注册簇重叠 /
/// 无空槽）；`None` 注销该掩码（返 false = 没找到）。启动期单写者；运行期只读。
pub fn register_cstates_for(mask: u32, table: Option<&'static [CStateDesc]>) -> bool {
    use core::sync::atomic::Ordering;
    if mask == 0 {
        return false;
    }
    if let Some(t) = table {
        if !cstates_table_ok(t) {
            return false;
        }
        for c in CLUSTER_TABLES.iter() {
            if c.mask.load(Ordering::Acquire) & mask != 0 {
                return false;
            }
        }
        for c in CLUSTER_TABLES.iter() {
            if c.mask.load(Ordering::Acquire) == 0 {
                c.len.store(t.len(), Ordering::Release);
                c.ptr.store(t.as_ptr() as *mut CStateDesc, Ordering::Release);
                c.mask.store(mask, Ordering::Release);
                return true;
            }
        }
        false
    } else {
        for c in CLUSTER_TABLES.iter() {
            if c.mask.load(Ordering::Acquire) == mask {
                c.mask.store(0, Ordering::Release);
                c.ptr.store(core::ptr::null_mut(), Ordering::Release);
                c.len.store(0, Ordering::Release);
                return true;
            }
        }
        false
    }
}

/// 本核生效的空闲表：掩码含 `cpu` 的簇表（Acquire 序：掩码最后 Release 写、最先读，非零 ⇒ ptr/len 就绪），
/// 否则全局表/缺省。
pub fn active_cstates_for(cpu: usize) -> &'static [CStateDesc] {
    use core::sync::atomic::Ordering;
    if cpu < 32 {
        let bit = 1u32 << cpu;
        for c in CLUSTER_TABLES.iter() {
            if c.mask.load(Ordering::Acquire) & bit != 0 {
                let p = c.ptr.load(Ordering::Acquire);
                let n = c.len.load(Ordering::Acquire);
                if !p.is_null() && n > 0 {
                    // 安全性：只由 register_cstates_for 写入 &'static [CStateDesc] 的 ptr+len；不改不释放。
                    return unsafe { core::slice::from_raw_parts(p, n) };
                }
            }
        }
    }
    active_cstates()
}

/// ktest 读面：已注册的簇表数。
pub fn cstates_clusters() -> usize {
    use core::sync::atomic::Ordering;
    CLUSTER_TABLES.iter().filter(|c| c.mask.load(Ordering::Acquire) != 0).count()
}

/// TEO 区间桶数 = 注册表上限 [`CSTATES_MAX`]（K3 刀 2b 后按状态分桶）：到点/早醒直方图与
/// C-state 一一对应，下探才不会把"只到过第 5 档"的历史当成"第 6 档也到过"。表短时高桶恒零——
/// ≤4 档表的行为与旧 4 桶版逐位一致（钉板：`teo_*` 全组）。
pub const TEO_BINS: usize = CSTATES_MAX;
/// Menu 混合预测器的最近实测睡眠时长环形缓冲槽数。
pub const TEO_HISTORY_LEN: usize = 8;

/// 指数衰减右移位（每次唤醒衰减 1/8，对齐 Linux TEO `DECAY_SHIFT = 3`）。
const TEO_DECAY_SHIFT: u32 = 3;
/// 单次唤醒脉冲增量（稳态不动点 ~512，远低于 `u16::MAX` 且高于量化底噪）。
const TEO_PULSE: u16 = 64;

/// 将睡眠时长（ns）映射到 `[0, min(states.len(), TEO_BINS))` 区间桶索引：取满足
/// `states[i].min_residency_ns <= dur_ns` 的最深状态索引（桶 = 状态序；钳位只是防御）。
#[inline]
const fn duration_to_bin(states: &[CStateDesc], dur_ns: u64) -> usize {
    let limit = if states.len() < TEO_BINS {
        states.len()
    } else {
        TEO_BINS
    };
    let mut bin = 0usize;
    let mut i = 1usize;
    while i < limit {
        if states[i].min_residency_ns <= dur_ns {
            bin = i;
        }
        i += 1;
    }
    bin
}

/// TEO / Menu 混合空闲 C-State 预测器（`#![no_std]`、零浮点、零分配）。
///
/// 结合 Linux TEO（Timer Events Oriented）的按状态分桶指数衰减非定时中断拦截计数，
/// 与 Menu 风格的 8 槽最近实测睡眠时长环形缓冲：
/// - 定时唤醒占优时，直接信任 `next_timer_ns` 选出满足 `exit_lat_ns <= lat_constraint_ns`
///   与 `min_residency_ns <= next_timer_ns` 的最深 C-State；
/// - 当近期非定时 IRQ 频繁提前打断深睡（更浅桶拦截权重超过达标权重）时，主动拦下深睡、
///   结合 TEO 桶下探与 8 槽短睡眠均值重新估计有效驻留，避免白付深睡进出能耗与唤醒延迟。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TeoIdleGovernor {
    /// 各 C-State 桶的达标/定时唤醒衰减命中计数。
    hits: [u16; TEO_BINS],
    /// 各 C-State 桶的非定时 IRQ 早醒拦截衰减计数。
    intercepts: [u16; TEO_BINS],
    /// 最近 8 次实测睡眠时长环形缓冲（ns）。
    recent_ns: [u64; TEO_HISTORY_LEN],
    /// 下一次写入的环槽索引（`0..TEO_HISTORY_LEN`）。
    ring_idx: u8,
    /// 已填入的有效环槽数（`0..=TEO_HISTORY_LEN`）。
    ring_count: u8,
    // 与时间环同槽覆盖；短定时器按期完成并不是下一次长睡眠的中断样本。
    early_irq: u8,
}

impl TeoIdleGovernor {
    /// 构造冷启动状态的预测器（全零计数与空历史环）。
    pub const fn new() -> Self {
        Self {
            hits: [0; TEO_BINS],
            intercepts: [0; TEO_BINS],
            recent_ns: [0; TEO_HISTORY_LEN],
            ring_idx: 0,
            ring_count: 0,
            early_irq: 0,
        }
    }

    /// 记录一次空闲唤醒样本，更新 TEO 衰减桶与 8 槽最近实测时长环。
    ///
    /// - `measured_ns`：本次实际睡眠时长（ns）；
    /// - `expected_timer_ns`：入睡前编程的下一次定时事件距离（ns）；
    /// - `non_timer_irq`：是否由非定时中断提前唤醒。
    pub fn record_wake(
        &mut self,
        states: &[CStateDesc],
        measured_ns: u64,
        expected_timer_ns: u64,
        non_timer_irq: bool,
    ) {
        let mut i = 0;
        while i < TEO_BINS {
            let h = self.hits[i];
            if h > 0 {
                let d = (h >> TEO_DECAY_SHIFT).max(1);
                self.hits[i] = h.saturating_sub(d);
            }
            let c = self.intercepts[i];
            if c > 0 {
                let d = (c >> TEO_DECAY_SHIFT).max(1);
                self.intercepts[i] = c.saturating_sub(d);
            }
            i += 1;
        }

        let timer_bin = duration_to_bin(states, expected_timer_ns);
        let meas_bin = duration_to_bin(states, measured_ns);

        if non_timer_irq && meas_bin < timer_bin {
            self.intercepts[meas_bin] = self.intercepts[meas_bin].saturating_add(TEO_PULSE);
        } else {
            self.hits[meas_bin] = self.hits[meas_bin].saturating_add(TEO_PULSE);
        }

        const _: () = assert!(TEO_HISTORY_LEN <= u8::BITS as usize);
        let bit = 1u8 << self.ring_idx;
        self.early_irq &= !bit;
        if non_timer_irq && measured_ns < expected_timer_ns { self.early_irq |= bit; }
        self.recent_ns[self.ring_idx as usize] = measured_ns;
        self.ring_idx = (self.ring_idx + 1) % (TEO_HISTORY_LEN as u8);
        if (self.ring_count as usize) < TEO_HISTORY_LEN {
            self.ring_count += 1;
        }
    }

    /// 只读访问非定时 IRQ 拦截衰减桶快照（诊断/遥测/单测用）。
    #[inline]
    pub const fn intercept_bins(&self) -> [u16; TEO_BINS] {
        self.intercepts
    }

    /// 只读访问定时/达标唤醒衰减桶快照（诊断/遥测/单测用）。
    #[inline]
    pub const fn hit_bins(&self) -> [u16; TEO_BINS] {
        self.hits
    }

    /// 只统计发生过提前中断且短于当前定时距离的样本；正常定时仍推进时间环。
    fn recent_short_avg_ns(&self, ceiling_ns: u64) -> Option<u64> {
        let n = (self.ring_count as usize).min(TEO_HISTORY_LEN);
        let mut sum: u128 = 0;
        let mut count: u128 = 0;
        let mut i = 0;
        while i < n {
            let v = self.recent_ns[i];
            if self.early_irq & (1 << i) != 0 && v < ceiling_ns {
                sum += v as u128;
                count += 1;
            }
            i += 1;
        }
        if count == 0 {
            None
        } else {
            Some((sum / count) as u64)
        }
    }

    /// 预测本次空闲的有效驻留时长（ns）。
    pub fn predicted_residency_ns(&self, states: &[CStateDesc], next_timer_ns: u64) -> u64 {
        if states.is_empty() {
            return next_timer_ns;
        }
        let timer_bin = duration_to_bin(states, next_timer_ns);
        if timer_bin == 0 {
            return next_timer_ns;
        }

        let mut intercept_below: u32 = 0;
        let mut i = 0;
        while i < timer_bin {
            intercept_below += self.intercepts[i] as u32;
            i += 1;
        }
        let mut reach_at_or_above: u32 = 0;
        let mut j = timer_bin;
        while j < TEO_BINS {
            reach_at_or_above += self.hits[j] as u32 + self.intercepts[j] as u32;
            j += 1;
        }

        if intercept_below <= reach_at_or_above {
            return next_timer_ns;
        }

        // 非定时早醒占优：从 `timer_bin` 逐级下探至不再被更浅拦截压倒的最深桶。
        let mut teo_bin = timer_bin;
        while teo_bin > 0 {
            let mut below: u32 = 0;
            let mut k = 0;
            while k < teo_bin {
                below += self.intercepts[k] as u32;
                k += 1;
            }
            let mut at_or_above: u32 = 0;
            let mut m = teo_bin;
            while m < TEO_BINS {
                at_or_above += self.hits[m] as u32 + self.intercepts[m] as u32;
                m += 1;
            }
            if below > at_or_above {
                teo_bin -= 1;
            } else {
                break;
            }
        }

        let teo_cap = if teo_bin + 1 < states.len() {
            next_timer_ns.min(states[teo_bin + 1].min_residency_ns.saturating_sub(1))
        } else {
            next_timer_ns
        };

        if let Some(menu_avg) = self.recent_short_avg_ns(next_timer_ns) {
            teo_cap.min(menu_avg)
        } else {
            teo_cap
        }
    }

    /// 选出满足退出延迟约束与预测驻留回本条件的最深 C-State 索引。
    ///
    /// - 保证满足 `states[idx].exit_lat_ns <= lat_constraint_ns`（除非连 C0 都超限，
    ///   此时安全回退 C0 = `0`）且 `states[idx].min_residency_ns <= predicted_residency_ns`；
    /// - `states` 为空时返回 `0`。
    pub fn select_cstate(
        &self,
        states: &[CStateDesc],
        next_timer_ns: u64,
        lat_constraint_ns: u64,
    ) -> usize {
        if states.is_empty() {
            return 0;
        }
        let predicted_ns = self.predicted_residency_ns(states, next_timer_ns);
        let mut best = 0usize;
        let mut i = 1usize;
        while i < states.len() {
            if states[i].exit_lat_ns <= lat_constraint_ns
                && states[i].min_residency_ns <= predicted_ns
            {
                best = i;
            }
            i += 1;
        }
        best
    }
}

impl Default for TeoIdleGovernor {
    fn default() -> Self {
        Self::new()
    }
}

/// 网格对齐聚合定时器松弛（Grid-Aligned Coalescing Timer Slack）。
///
/// 将窗口上界 `end = deadline_ns.saturating_add(slack_ns)` 向下对齐到最大二次幂网格
/// `grid = slack_ns.next_power_of_two() >> 1` 的整数倍（全 `u64` 域无溢出、零 panic）：
/// - 对一切输入严格保证 `deadline_ns <= result <= deadline_ns.saturating_add(slack_ns)`；
/// - 将落在同一网格桶内的 N 个零散定时器精确聚合到同一个硬件唤醒时刻，显著降低
///   空载/轻载唤醒频次与深睡中断次数。
pub const fn align_timer_slack(deadline_ns: u64, slack_ns: u64) -> u64 {
    if slack_ns == 0 {
        return deadline_ns;
    }
    let end = deadline_ns.saturating_add(slack_ns);
    if slack_ns == 1 {
        return end;
    }
    // 最大不大于 slack_ns 的二次幂（覆盖 1..=u64::MAX，精确二次幂 slack 如 1024 直接取 1024 倍增聚合率）。
    let grid: u64 = 1u64 << (63 - slack_ns.leading_zeros());
    let aligned = end & !(grid - 1);
    if aligned < deadline_ns {
        end
    } else {
        aligned
    }
}

// v2.0 编译期钉板：align_timer_slack 边界与二次幂网格对齐。
const _: () = {
    assert!(align_timer_slack(1_000_000, 0) == 1_000_000, "zero slack identity");
    let a = align_timer_slack(1_000_000_000, 50_000_000);
    let g = 50_000_000u64.next_power_of_two() >> 1;
    assert!(a >= 1_000_000_000 && a <= 1_050_000_000, "50ms slack bounds");
    assert!(a % g == 0, "50ms slack grid alignment");
    assert!(align_timer_slack(u64::MAX - 5, 100) == u64::MAX, "saturating upper bound");
};

/// 网格对齐的 CNTVCT 域消费形（[`align_timer_slack`] 的唯一消费面单源）：把
/// `deadline_vct` 换算到纳秒、按 [`align_timer_slack`] 对齐到网格边界，再折回
/// CNTVCT 周期。
///
/// 三条保证（宿主钉板 `align_deadline_vct_properties`）：
/// - **LATE-only**：结果 `>= deadline_vct`——纳秒往返的两次截尾只会偏早，
///   以 `max` 兜回原截止；
/// - **不超 `slack_ns`**：纳秒顺延不超过 `slack_ns` 加换算零头（一个周期）；
/// - **不回绕、不撞无限等哨兵**：封顶 `u64::MAX - 1`。
///
/// `slack_ns == 0` / `freq == 0` / `deadline_vct == u64::MAX`（无限等哨兵）原样
/// 返回。截止顶格、纳秒换算饱和（[`ticks_to_ns_exact`]）时网格无从谈起——退回
/// 精确 `+delta` 截尾形（`delta = slack_ns · freq / 1e9` 向下取整，同样封顶）。
pub fn align_deadline_vct(deadline_vct: u64, slack_ns: u64, freq: u64) -> u64 {
    if slack_ns == 0 || freq == 0 || deadline_vct == u64::MAX {
        return deadline_vct;
    }
    let deadline_ns = ticks_to_ns_exact(deadline_vct, freq);
    if deadline_ns == u64::MAX {
        let delta = slack_ns as u128 * freq as u128 / 1_000_000_000;
        return (deadline_vct as u128 + delta).min((u64::MAX - 1) as u128) as u64;
    }
    let aligned_ns = align_timer_slack(deadline_ns, slack_ns);
    let aligned_vct = (aligned_ns as u128 * freq as u128) / 1_000_000_000;
    aligned_vct.max(deadline_vct as u128).min((u64::MAX - 1) as u128) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- ns_reciprocal_for：乘-移对构造 ----

    #[test]
    fn qemu_virt_reciprocal_pair() {
        // QEMU virt 62.5MHz：16ns/tick 二进精准——(2048,7) 且误差恰 0。
        let (mul, shift) = ns_reciprocal_for(62_500_000);
        assert_eq!((mul, shift), (2048, 7));
        // mul·freq 与 1e9·2^shift 恰等（二进精准的代数定义）。
        assert_eq!(mul * 62_500_000, 1_000_000_000u64 << shift);
    }

    #[test]
    fn reciprocal_24mhz_rounding() {
        // 24MHz 非二进频率：(2667,6) 且每 tick 误差 ≤ 0.5ns。
        let (m, s) = ns_reciprocal_for(24_000_000);
        assert_eq!((m, s), (2667, 6));
        let lhs = m * 24_000_000;
        let rhs = 1_000_000_000u64 << s;
        let d = if lhs > rhs { lhs - rhs } else { rhs - lhs };
        assert!(2 * d <= 24_000_000, "per-tick error <= 0.5ns");
    }

    #[test]
    fn reciprocal_abnormal_freqs_guard() {
        // freq==0（读失败面）与 >1GHz（ns/tick < 1 防御面）→ (0,0)。
        assert_eq!(ns_reciprocal_for(0), (0, 0));
        assert_eq!(ns_reciprocal_for(2_000_000_000), (0, 0));
        assert_eq!(ns_reciprocal_for(u64::MAX), (0, 0));
        // 域内边界恰过：1GHz 恰过（1ns/tick 整）、1GHz+1 恒拒。
        assert_ne!(ns_reciprocal_for(1_000_000_000), (0, 0));
        assert_eq!(ns_reciprocal_for(1_000_000_001), (0, 0));
    }

    #[test]
    fn reciprocal_sub244hz_rejects() {
        // 频率 <244Hz：round(1e9/f) ≥ CAP=4096——快路给不出精度，弃。
        // 244Hz 恰界：round(1e9/244)=4098360 ≥ CAP 拒；243Hz 同拒。
        assert_eq!(ns_reciprocal_for(244), (0, 0));
        assert_eq!(ns_reciprocal_for(243), (0, 0));
        assert_eq!(ns_reciprocal_for(1), (0, 0));
    }

    #[test]
    fn reciprocal_min_acceptable_freq() {
        // 恰可接受的下界：循环判据 2^s·2e9 < f·(2·CAP−1) 首步即
        // f·8191 > 2e9 ⇒ f ≥ 244_171（244_170 恰拒/244_171 恰过，mul=4095
        // = CAP−1 恰容）。
        let (m, s) = ns_reciprocal_for(244_171);
        assert_eq!((m, s), (4095, 0));
        assert_eq!(ns_reciprocal_for(244_170), (0, 0));
    }

    #[test]
    fn reciprocal_max_shift_optimal() {
        // 最大 shift 判据：对 62.5MHz，shift=7 时 mul=2048 < CAP=4096；
        // shift=8 会给 mul=4096 ≥ CAP——判据选 7（精度最优且无溢）。
        let (m, s) = ns_reciprocal_for(62_500_000);
        assert_eq!(s, 7);
        assert!(m < NS_MUL_CAP);
        // 直接验证 shift+1 不可行：round(2^8·1e9/62.5e6) = 4096 ≥ CAP。
        assert_eq!((1u64 << 8) * 1_000_000_000 / 62_500_000, 4096);
        assert_eq!(NS_MUL_CAP, 4096);
    }

    #[test]
    fn reciprocal_1mhz_binary_exact() {
        // 低频 1MHz：1000ns/tick；判据下最大可行 shift=2（shift=3 会给
        // mul=8000 ≥ CAP=4096 被拒）→ mul=4000·1e6 = 4e9 = 1e9·2^2 恰等
        // ——二进精准。
        let (m, s) = ns_reciprocal_for(1_000_000);
        assert_eq!((m, s), (4000, 2));
        assert_eq!(m * 1_000_000, 1_000_000_000u64 << s);
        // shift=3 被拒的直证：round(2^3·1e9/1e6) = 8000 ≥ CAP。
        assert_eq!((1u64 << 3) * 1_000_000_000 / 1_000_000, 8000);
        assert!(8000 >= NS_MUL_CAP);
    }

    // ---- ns_fast_path / ns_slow_path / ticks_to_ns 双路 ----

    #[test]
    fn fast_path_qemu_dense_equivalence() {
        // QEMU virt 域内：快慢两路逐位一致（密集 0..4096）。
        let (mul, shift) = ns_reciprocal_for(62_500_000);
        for t in 0..4096u64 {
            assert_eq!(
                ns_fast_path(t, mul, shift),
                Some(ns_slow_path(t, 62_500_000)),
                "t={t}"
            );
        }
    }

    #[test]
    fn fast_path_log_sweep_to_domain_edge() {
        // 对数抽样至域界：两路逐位一致（乘积全程无溢顺带实证）。
        let (mul, shift) = ns_reciprocal_for(62_500_000);
        let mut t: u64 = 1;
        while t < NS_FAST_DOMAIN_TICKS {
            assert_eq!(
                ns_fast_path(t, mul, shift),
                Some(ns_slow_path(t, 62_500_000)),
                "t={t}"
            );
            t = t * 2 + 12345;
        }
        // 域界本身：tick == 2^52 恰失格（严格小于才快路）→ 慢路承接。
        assert!(ns_fast_path(NS_FAST_DOMAIN_TICKS, mul, shift).is_none());
        assert_eq!(
            ticks_to_ns(NS_FAST_DOMAIN_TICKS, mul, shift, 62_500_000),
            ns_slow_path(NS_FAST_DOMAIN_TICKS, 62_500_000)
        );
    }

    #[test]
    fn fast_path_uninitialized_mul_sentinel() {
        // mul==0（init 前 / 频率异常）恒失格——慢路唯一可达。
        assert!(ns_fast_path(0, 0, 0).is_none());
        assert!(ns_fast_path(1, 0, 7).is_none());
        assert!(ns_fast_path(12345, 0, 0).is_none());
    }

    #[test]
    fn slow_path_zero_freq_contract() {
        // freq==0 → 0 只是不除零的保底值（时间帽因此不触发）；零频的处置在
        // timer::init 的守卫。
        assert_eq!(ns_slow_path(12345, 0), 0);
        assert_eq!(ticks_to_ns(12345, 0, 0, 0), 0);
    }

    #[test]
    fn slow_path_quot_remainder_form() {
        // 先商后余形式钉板：手算三点（62.5MHz）。
        let f = 62_500_000u64;
        // t=f 恰一秒：1e9 ns。
        assert_eq!(ns_slow_path(f, f), 1_000_000_000);
        // t=f/2 半秒：5e8 ns。
        assert_eq!(ns_slow_path(f / 2, f), 500_000_000);
        // t=3·f+12345：商段 3e9 + 余段 12345·1e9/62.5e6=197520——两段
        // 拼合即总值（先商后余防中间溢出的形式验证）。
        let t = 3 * f + 12345;
        assert_eq!(ns_slow_path(t, f), 3_000_000_000 + 12345 * 1_000_000_000 / f);
    }

    #[test]
    fn slow_path_u64_max_does_not_panic_and_saturates() {
        // 长跑钉板：ticks=u64::MAX 时慢路也只封顶在 u64::MAX（不 panic、
        // 不出平台值）——与 ticks_to_ns_exact 同形（本函数是其慢路别名）。
        let f = 62_500_000u64;
        assert_eq!(ns_slow_path(u64::MAX, f), u64::MAX, "全域上界封顶在 u64::MAX");
        // 单调不降抽样（倍增饱和后停）。
        let mut t = 1u64;
        let mut last = 0u64;
        for _ in 0..128 {
            let v = ns_slow_path(t, f);
            assert!(v >= last, "ticks={} 处慢路值回退", t);
            last = v;
            let next = t.saturating_mul(2).saturating_add(12345);
            if next == t {
                break;
            }
            t = next;
        }
        assert_eq!(last, u64::MAX, "慢路抽样末值须已封顶");
    }

    #[test]
    fn ticks_to_ns_dual_path_merge() {
        // 双路合流：mul=0（init 前）→ 恒慢路；域内 → 快路值；域外 → 慢路。
        let (mul, shift) = ns_reciprocal_for(62_500_000);
        assert_eq!(
            ticks_to_ns(1000, 0, 0, 62_500_000),
            ns_slow_path(1000, 62_500_000)
        );
        assert_eq!(ticks_to_ns(1000, mul, shift, 62_500_000), (1000 * mul) >> shift);
        // 域外（tick ≥ 2^52，快路失格）→ 慢路承接。用域界 4 倍量级值
        // （域外但慢路合同域内——u64·1e9 乘积无溢：4·2^52 < 2^54，
        // 商 = 4·2^52/62.5e6 ≈ 2.9e8，商·1e9 ≈ 2.9e17 < 2^64）。
        let t = NS_FAST_DOMAIN_TICKS * 4;
        assert_eq!(
            ticks_to_ns(t, mul, shift, 62_500_000),
            ns_slow_path(t, 62_500_000)
        );
    }

    // ---- ticks_to_ns_exact：先商后余精确换算（调度审计 S25 自查换算面）----

    #[test]
    fn exact_320s_is_not_saturated() {
        // vd=2e10（62.5MHz 下开机 320 秒）、f=62.5e6 → 恰 320e9 ns。
        assert_eq!(ticks_to_ns_exact(20_000_000_000, 62_500_000), 320_000_000_000);
        // 对照旧式「先乘后除」：2e10·1e9 > u64::MAX → 先饱和 → 商是平台值
        // u64::MAX/f（远小于真值且此后恒定）。
        assert_eq!(
            20_000_000_000u64.saturating_mul(1_000_000_000) / 62_500_000,
            295_147_905_179
        );
        // 真值与平台值须真的分开（差约 25 秒——「不等于 u64::MAX」的恒过式
        // 断言抓不到的正是这个差）。
        assert!(320_000_000_000u64 - 295_147_905_179 > 20_000_000_000);
    }

    #[test]
    fn exact_u64_max_does_not_panic_and_is_monotone() {
        let base = ticks_to_ns_exact(20_000_000_000, 62_500_000);
        let top = ticks_to_ns_exact(u64::MAX, 62_500_000);
        assert!(top >= base, "vd=u64::MAX 须不小于 vd=2e10 的值");
        assert_eq!(top, u64::MAX, "全域上界封顶在 u64::MAX（非平台值）");
        // 单调不降：对数抽样一路到上界（倍增饱和后停）。
        let mut t = 1u64;
        let mut last = 0u64;
        for _ in 0..128 {
            let v = ticks_to_ns_exact(t, 62_500_000);
            assert!(v >= last, "ticks={} 处换算值回退", t);
            last = v;
            let next = t.saturating_mul(2).saturating_add(12345);
            if next == t {
                break;
            }
            t = next;
        }
        assert_eq!(last, u64::MAX, "抽样末值须已封顶");
    }

    #[test]
    fn exact_matches_slow_path_outside_overflow_domain() {
        // ns_slow_path 不溢出的域内（商段·1e9 不溢：ticks ≤ (u64::MAX/1e9)·freq）
        // 两式逐位一致——密集 + 对数抽样；频率取 QEMU virt 与真机两档。
        let lim = u64::MAX / 1_000_000_000;
        for f in [62_500_000u64, 24_000_000, 19_200_000, 1_000_000] {
            for t in 0..4096u64 {
                assert_eq!(ticks_to_ns_exact(t, f), ns_slow_path(t, f), "f={f} t={t}");
            }
            let top = lim * f;
            let mut t = 1u64;
            while t < top {
                assert_eq!(ticks_to_ns_exact(t, f), ns_slow_path(t, f), "f={f} t={t}");
                t = t.saturating_mul(2).saturating_add(12345);
            }
            assert_eq!(ticks_to_ns_exact(top, f), ns_slow_path(top, f), "f={f} 域界");
        }
    }

    #[test]
    fn exact_zero_freq_guard() {
        // freq==0 → 0（旧契约：帽不触发，方向安全）。
        assert_eq!(ticks_to_ns_exact(12345, 0), 0);
        assert_eq!(ticks_to_ns_exact(u64::MAX, 0), 0);
    }

    // ---- arm_slice_clamp：S-6 单调夹取律 ----

    #[test]
    fn clamp_keeps_earlier_deadline() {
        // `now < cur < want` 开区间：保留 cur（None = 不写）。
        assert_eq!(arm_slice_clamp(1000, 1500, 2000), None);
        assert_eq!(arm_slice_clamp(1000, 1001, 2000), None);
        assert_eq!(arm_slice_clamp(1000, 1999, 2000), None);
    }

    #[test]
    fn clamp_rewrites_expired_deadline() {
        // `cur ≤ now`（已过期——tick 入口常态：CVAL 刚过期）：全新武装。
        assert_eq!(arm_slice_clamp(1000, 1000, 2000), Some(2000));
        assert_eq!(arm_slice_clamp(1000, 999, 2000), Some(2000));
        assert_eq!(arm_slice_clamp(1000, 0, 2000), Some(2000));
    }

    #[test]
    fn clamp_rewrites_far_deadline() {
        // `cur ≥ want`（比整片更远——park 遗留 SLEEPQ 远截止）：全新武装。
        assert_eq!(arm_slice_clamp(1000, 2000, 2000), Some(2000));
        assert_eq!(arm_slice_clamp(1000, 5000, 2000), Some(2000));
    }

    #[test]
    fn clamp_boundary_geometry() {
        // 三点几何钉板：now=0/want=SLICE=6_250_000（QEMU virt 实尺）。
        let now = 0u64;
        let want = 6_250_000u64;
        assert_eq!(arm_slice_clamp(now, 0, want), Some(want));
        assert_eq!(arm_slice_clamp(now, want, want), Some(want));
        assert_eq!(arm_slice_clamp(now, 1, want), None);
        assert_eq!(arm_slice_clamp(now, want - 1, want), None);
    }

    // ---- slice_cap：授片臂收紧律（arm_slice 收紧刀 2026-11-22）----

    #[test]
    fn slice_cap_three_cases() {
        // 三例钉板（slice=QEMU virt 实尺 6.25M cycles=100ms；S5-c 探针
        // budget=2ms=125000 cycles 形）。
        let slice = slice_budget(62_500_000);
        // ① budget < slice → 收紧到 budget（预算片精确起爆）。
        assert_eq!(slice_cap(125_000, slice), 125_000);
        assert_eq!(slice_cap(1, slice), 1);
        // ② budget >= slice → 回落满片（同值退化 = arm_slice 零漂移）。
        assert_eq!(slice_cap(slice, slice), slice);
        assert_eq!(slice_cap(slice + 1, slice), slice);
        assert_eq!(slice_cap(u64::MAX, slice), slice);
        // ③ budget == 0 → 回落满片（防御：want==now 立即起爆面不触）。
        assert_eq!(slice_cap(0, slice), slice);
    }

    #[test]
    fn slice_cap_pre_init_zero_slice() {
        // init 前 SLICE==0：纯函数恒回落 0。片长为零的武装面不归本函数——
        // timer.rs `arm_slice_cap` 的守卫在这条路上先屏蔽后返回、不写 CVAL。
        assert_eq!(slice_cap(0, 0), 0);
        assert_eq!(slice_cap(123, 0), 0);
    }

    // ---- slice_budget：预算再装数学 ----

    #[test]
    fn slice_budget_qemu_virt() {
        // 62.5MHz / 10Hz = 6.25M cycles。
        assert_eq!(slice_budget(62_500_000), 6_250_000);
    }

    #[test]
    fn slice_budget_zero_freq_guard() {
        assert_eq!(slice_budget(0), 0);
    }

    #[test]
    fn slice_budget_truncation_law() {
        // 非整除截尾律（不四舍五入；与旧 SLICE = FREQ / SLICE_HZ 逐位
        // 一致）。
        assert_eq!(slice_budget(25_000_003), 2_500_000);
        assert_eq!(slice_budget(25_000_009), 2_500_000);
        assert_eq!(slice_budget(24_000_000), 2_400_000);
        assert_eq!(slice_budget(9), 0);
    }

    // ---- freq_resolve：取频判定律（hal 总体设计频率契约三路）----

    #[test]
    fn freq_resolve_register_wins_over_dtb() {
        // 寄存器非零：取寄存器——设备树值即使不同也不覆盖。
        assert_eq!(freq_resolve(62_500_000, None), Some((62_500_000, FreqOrigin::Register)));
        assert_eq!(
            freq_resolve(62_500_000, Some(24_000_000)),
            Some((62_500_000, FreqOrigin::Register))
        );
        // 设备树值为零同取寄存器。
        assert_eq!(freq_resolve(62_500_000, Some(0)), Some((62_500_000, FreqOrigin::Register)));
    }

    #[test]
    fn freq_resolve_dtb_fills_zero_register() {
        // 寄存器为零、设备树非零：取设备树。
        assert_eq!(freq_resolve(0, Some(24_000_000)), Some((24_000_000, FreqOrigin::Dtb)));
    }

    #[test]
    fn freq_resolve_zero_everywhere_is_fatal() {
        // 寄存器为零且设备树缺席或为零：None——零频致命，由取频的致命臂拦下。
        assert_eq!(freq_resolve(0, None), None);
        assert_eq!(freq_resolve(0, Some(0)), None);
    }

    #[test]
    fn freq_domain_bounds_are_inclusive() {
        // 两端含：1MHz 与 32 位宽的顶都在域内；零、1MHz 以下、顶以上都在域外。
        assert!(freq_in_domain(1_000_000));
        assert!(freq_in_domain(24_000_000));
        assert!(freq_in_domain(62_500_000));
        assert!(freq_in_domain(FREQ_HZ_MAX));
        assert!(!freq_in_domain(0));
        assert!(!freq_in_domain(1));
        assert!(!freq_in_domain(999_999));
        assert!(!freq_in_domain(FREQ_HZ_MAX + 1));
        // 域的下界高于倒数对快路的下限：域内的频率快路乘子恒非零，不走慢路。
        let (mul, _shift) = ns_reciprocal_for(FREQ_HZ_MIN);
        assert_ne!(mul, 0, "域下界上的频率须仍走 tick→ns 快路");
        // 域的下界高于最密片频（bootparams 的 `sched_slice_hz` 上限 1024Hz）：片长恒非零。
        assert!(FREQ_HZ_MIN / 1024 > 0);
    }

    // 编译期钉板：三路判定律在 const 语境同样成立（判定律不得随构建档漂移）。
    // Option 比较在 const 语境不稳定——match 展开（None 视为失配）。
    const _: () = {
        match freq_resolve(1, None) {
            Some((1, FreqOrigin::Register)) => {}
            _ => assert!(false, "register path"),
        }
        match freq_resolve(1, Some(2)) {
            Some((1, FreqOrigin::Register)) => {}
            _ => assert!(false, "register wins over dtb"),
        }
        match freq_resolve(0, Some(2)) {
            Some((2, FreqOrigin::Dtb)) => {}
            _ => assert!(false, "dtb path"),
        }
        match freq_resolve(0, None) {
            None => {}
            _ => assert!(false, "zero everywhere must be fatal"),
        }
        match freq_resolve(0, Some(0)) {
            None => {}
            _ => assert!(false, "zero dtb value is no fallback"),
        }
    };

    // ---- vct_delta：LAST_VCT 回绕窗增量 ----

    #[test]
    fn vct_delta_first_read_zero() {
        // last==0 首读哨兵：零增量（boot 后第一 tick 建基线免计费）。
        assert_eq!(vct_delta(0, 0), 0);
        assert_eq!(vct_delta(12345, 0), 0);
        assert_eq!(vct_delta(u64::MAX, 0), 0);
    }

    #[test]
    fn vct_delta_monotonic_window() {
        // 单调窗（未回绕）：delta = now − last 直算。
        assert_eq!(vct_delta(1000, 900), 100);
        assert_eq!(vct_delta(6_250_000, 0 + 1), 6_249_999);
        // now == last：零增量（同 tick 两次记账面）。
        assert_eq!(vct_delta(500, 500), 0);
    }

    #[test]
    fn vct_delta_wraparound_window() {
        // u64 回绕窗：last=u64::MAX−100, now=99（回绕后）——真增量 200，
        // wrapping_sub 恰还原（mod 2^64 算术下连续不断流）。
        let last = u64::MAX - 100;
        let now = 99u64;
        assert_eq!(vct_delta(now, last), 200);
        // 回绕点本身：MAX → 0 增量 1。
        assert_eq!(vct_delta(0, u64::MAX), 1);
    }

    #[test]
    fn vct_delta_feeds_slice_accounting() {
        // 端到端形式：delta 喂 tick_account（berry-sliceface）的入参域
        // —— QEMU virt 一片 6.25M cycles 内的 delta 值即切片扣减量。
        let f = 62_500_000u64;
        let slice = slice_budget(f);
        // 相邻 tick 间隔 = slice（整片耗尽形态）。
        assert_eq!(vct_delta(slice, 0 + 1), slice - 1);
        // 早醒（半片）：delta = slice/2。
        assert_eq!(vct_delta(1 + slice / 2, 1), slice / 2);
    }

    // ---- v2.0 TEO/Menu Hybrid C-State Predictor + Grid-Aligned Coalescing Slack ----

    #[test]
    fn default_arm_cstates_monotonic_hierarchy() {
        // C0..C3：退出延迟严格递增、回本驻留严格递增（C0 从 0 起）、功耗严格递减。
        assert_eq!(DEFAULT_ARM_CSTATES[0].min_residency_ns, 0);
        for i in 1..DEFAULT_ARM_CSTATES.len() {
            assert!(
                DEFAULT_ARM_CSTATES[i].exit_lat_ns > DEFAULT_ARM_CSTATES[i - 1].exit_lat_ns,
                "exit_lat_ns must increase strictly at C{i}"
            );
            assert!(
                DEFAULT_ARM_CSTATES[i].min_residency_ns
                    > DEFAULT_ARM_CSTATES[i - 1].min_residency_ns,
                "min_residency_ns must increase strictly at C{i}"
            );
            assert!(
                DEFAULT_ARM_CSTATES[i].power_mw < DEFAULT_ARM_CSTATES[i - 1].power_mw,
                "power_mw must decrease strictly at C{i}"
            );
        }
    }

    #[test]
    fn teo_cold_start_breakeven_selection() {
        // 冷启动（无早醒拦截）下按 min_residency_ns 精确选取最深回本 C-State。
        let gov = TeoIdleGovernor::new();
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 0, u64::MAX), 0);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 10_000, u64::MAX), 0);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 79_999, u64::MAX), 0);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 80_000, u64::MAX), 1);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 599_999, u64::MAX), 1);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 600_000, u64::MAX), 2);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 2_499_999, u64::MAX), 2);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 2_500_000, u64::MAX), 3);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, 50_000_000, u64::MAX), 3);
    }

    /// 8 档表（WFI + 7 层，驻留/退出/功耗单调）。
    const EIGHT: [CStateDesc; 8] = [
        CStateDesc { exit_lat_ns: 1_000, min_residency_ns: 0, power_mw: 500, psci_param: 0 },
        CStateDesc { exit_lat_ns: 20_000, min_residency_ns: 80_000, power_mw: 200, psci_param: 0 },
        CStateDesc { exit_lat_ns: 150_000, min_residency_ns: 600_000, power_mw: 50, psci_param: 0 },
        CStateDesc { exit_lat_ns: 600_000, min_residency_ns: 2_500_000, power_mw: 10, psci_param: 0 },
        CStateDesc { exit_lat_ns: 1_000_000, min_residency_ns: 8_000_000, power_mw: 5, psci_param: 0 },
        CStateDesc { exit_lat_ns: 2_000_000, min_residency_ns: 20_000_000, power_mw: 3, psci_param: 0 },
        CStateDesc { exit_lat_ns: 5_000_000, min_residency_ns: 60_000_000, power_mw: 2, psci_param: 0 },
        CStateDesc { exit_lat_ns: 10_000_000, min_residency_ns: 200_000_000, power_mw: 1, psci_param: 0 },
    ];

    /// 按状态分桶：历史只到过第 5 档（10 ms 到点 ×8）、又有浅层早醒（100 µs ×4）——30 ms 定时器
    /// 不得越过证据直取第 6 档：从定时器桶（5）下探到有到点证据的桶（4），驻留帽到
    /// `states[5].min_residency − 1` → 选 4。4 桶时 30 ms 与 10 ms 同桶（3），"到点率 ≥ 早醒"
    /// 直接信定时器 → 5（越过证据一档——Linux TEO 的下探语义要求按状态分桶）。
    #[test]
    fn cluster_cstates_register_lookup_and_unregister() {
        // 本进程的簇表静态：用本测试独占的掩码 0b0011_0000 / 0b1100_0000，不与别人撞；结束注销。
        const A: [CStateDesc; 2] = [
            CStateDesc { exit_lat_ns: 1_000, min_residency_ns: 0, power_mw: 500, psci_param: 0 },
            CStateDesc { exit_lat_ns: 50_000, min_residency_ns: 200_000, power_mw: 100, psci_param: 0 },
        ];
        const B: [CStateDesc; 3] = [
            CStateDesc { exit_lat_ns: 1_000, min_residency_ns: 0, power_mw: 800, psci_param: 0 },
            CStateDesc { exit_lat_ns: 80_000, min_residency_ns: 300_000, power_mw: 300, psci_param: 0 },
            CStateDesc { exit_lat_ns: 400_000, min_residency_ns: 1_500_000, power_mw: 50, psci_param: 0 },
        ];
        let (before, global) = (cstates_clusters(), active_cstates() as *const [CStateDesc]);
        assert!(register_cstates_for(0b0011_0000, Some(&A)));
        assert!(register_cstates_for(0b1100_0000, Some(&B)));
        // 重叠掩码拒；掩码 0 拒；坏表拒。
        assert!(!register_cstates_for(0b0110_0000, Some(&A)), "与已注册簇重叠");
        assert!(!register_cstyles_for_zero(), "掩码 0");
        assert!(!register_cstates_for(0b0000_1111, Some(&[])), "空表");
        assert_eq!(cstates_clusters(), before + 2);
        // 查表：按核落簇；簇外落全局。
        assert_eq!(active_cstates_for(4).len(), 2);
        assert_eq!(active_cstates_for(5).len(), 2);
        assert_eq!(active_cstates_for(6).len(), 3);
        assert_eq!(active_cstates_for(7).len(), 3);
        assert_eq!(active_cstates_for(0) as *const [CStateDesc], global, "簇外 = 全局表");
        assert_eq!(active_cstates_for(40) as *const [CStateDesc], global, "越界核号 = 全局表");
        // 注销按掩码精确匹配；没找到返 false。
        assert!(register_cstates_for(0b0011_0000, None));
        assert_eq!(active_cstates_for(4) as *const [CStateDesc], global);
        assert!(!register_cstates_for(0b0011_0000, None), "二次注销");
        assert!(register_cstates_for(0b1100_0000, None));
        assert_eq!(cstates_clusters(), before);
        // 坏表（非升序）拒。
        assert!(!register_cstates_for(0b0011_0000, Some(&UNORDERED_TABLE)), "非升序拒");
    }

    fn register_cstyles_for_zero() -> bool {
        register_cstates_for(0, Some(&[CStateDesc { exit_lat_ns: 1, min_residency_ns: 0, power_mw: 1, psci_param: 0 }]))
    }

    const UNORDERED_TABLE: [CStateDesc; 2] = [
        CStateDesc { exit_lat_ns: 50_000, min_residency_ns: 0, power_mw: 500, psci_param: 0 },
        CStateDesc { exit_lat_ns: 1_000, min_residency_ns: 0, power_mw: 100, psci_param: 0 },
    ];

    #[test]
    fn teo_bins_follow_state_count_not_four() {
        let mut gov = TeoIdleGovernor::new();
        for _ in 0..4 {
            gov.record_wake(&EIGHT, 100_000, 10_000_000, true);
        }
        for _ in 0..8 {
            gov.record_wake(&EIGHT, 10_000_000, 10_000_000, false);
        }
        assert_eq!(gov.select_cstate(&EIGHT, 30_000_000, u64::MAX), 4);
    }

    /// K3 刀 2b 后注册表可带 1..=8 档（DT `cpu-idle-states`）——钉板：8 档表的第 5..8 档真能被选中
    /// （定时器主导路径直接信 `next_timer_ns`，`select_cstate` 扫全表；退出延迟约束照常拦）。
    #[test]
    fn teo_deep_states_beyond_four_are_reachable() {
        let gov = TeoIdleGovernor::new();
        assert_eq!(gov.select_cstate(&EIGHT, 3_000_000, u64::MAX), 3, "四档以内行为不变");
        assert_eq!(gov.select_cstate(&EIGHT, 10_000_000, u64::MAX), 4, "第五档须可达");
        assert_eq!(gov.select_cstate(&EIGHT, 30_000_000, u64::MAX), 5);
        assert_eq!(gov.select_cstate(&EIGHT, 70_000_000, u64::MAX), 6);
        assert_eq!(gov.select_cstate(&EIGHT, 300_000_000, u64::MAX), 7, "最深档须可达");
        // 退出延迟约束照常拦深档。
        assert_eq!(gov.select_cstate(&EIGHT, 300_000_000, 4_000_000), 5);
    }

    #[test]
    fn teo_latency_constraint_respect() {
        // 下一次定时很远（50ms，足以进 C3），但 QoS 延迟约束逐档截断最深状态。
        let gov = TeoIdleGovernor::new();
        let far_timer = 50_000_000;
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, far_timer, 0), 0);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, far_timer, 10_000), 0);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, far_timer, 20_000), 1);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, far_timer, 149_999), 1);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, far_timer, 150_000), 2);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, far_timer, 599_999), 2);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, far_timer, 600_000), 3);
    }

    #[test]
    fn teo_early_irq_intercepts_deep_sleep_to_c0() {
        // 下一次定时 10ms（本应进 C3），但高频非定时 IRQ 每 30us 提前打醒 →
        // TEO 拦截深睡直接压回 C0-WFI，避免白付 C2/C3 进出功耗与延迟。
        let mut gov = TeoIdleGovernor::new();
        let next_timer = 10_000_000;
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, next_timer, u64::MAX), 3);

        for _ in 0..8 {
            gov.record_wake(&DEFAULT_ARM_CSTATES, 30_000, next_timer, true);
        }
        assert!(gov.intercept_bins()[0] > 0);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, next_timer, u64::MAX), 0);
    }

    #[test]
    fn teo_short_scheduled_ticks_do_not_imply_an_irq_storm() {
        let mut g = TeoIdleGovernor::new();
        let states = &DEFAULT_ARM_CSTATES;
        for _ in 0..4 {
            g.record_wake(states, 120_000, 10_000_000, true);
            g.record_wake(states, 5_000, 5_000, false);
        }
        assert_eq!(g.predicted_residency_ns(states, 10_000_000), 120_000);
        assert_eq!(g.select_cstate(states, 10_000_000, u64::MAX), 1);
        // 八次正常定时唤醒覆盖整个历史环后，不得残留过期的短样本。
        for _ in 0..8 { g.record_wake(states, 5_000, 5_000, false); }
        assert!(g.predicted_residency_ns(states, 10_000_000) >= 80_000);
    }

    #[test]
    fn teo_early_irq_intercepts_to_c1_matching_bin() {
        // 非定时 IRQ 稳定在 120us 唤醒（高于 C1 的 80us 回本线，但远低于 C2 600us）：
        // TEO 精准拦下 C2/C3，停在 C1-CoreRet（不过度保守退回 C0）。
        let mut gov = TeoIdleGovernor::new();
        let next_timer = 10_000_000;
        for _ in 0..8 {
            gov.record_wake(&DEFAULT_ARM_CSTATES, 120_000, next_timer, true);
        }
        assert!(gov.intercept_bins()[1] > gov.intercept_bins()[0]);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, next_timer, u64::MAX), 1);
    }

    #[test]
    fn teo_recovers_to_deep_sleep_after_irq_storm_subsides() {
        // 早醒风暴期压回 C0 → 风暴平息后连续 12 次完整 10ms 定时睡眠 →
        // 指数衰减桶让达标计数反超拦截计数，平滑恢复进入 C3。
        let mut gov = TeoIdleGovernor::new();
        let next_timer = 10_000_000;
        for _ in 0..8 {
            gov.record_wake(&DEFAULT_ARM_CSTATES, 30_000, next_timer, true);
        }
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, next_timer, u64::MAX), 0);

        for _ in 0..12 {
            gov.record_wake(&DEFAULT_ARM_CSTATES, next_timer, next_timer, false);
        }
        assert!(gov.hit_bins()[3] > gov.intercept_bins()[0]);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, next_timer, u64::MAX), 3);
    }

    #[test]
    fn teo_menu_ring_refines_mixed_short_wakes() {
        // 3 次 20us（bin 0）后接 5 次 100us（bin 1）非定时早醒：
        // 仅看衰减桶 intercepts[1] > intercepts[0] 会允许 C1，但 8 槽 Menu 环
        // 实测均值 = (3*20us + 5*100us)/8 = 70us < 80us（C1 回本线）→ 压回 C0。
        let mut gov = TeoIdleGovernor::new();
        let next_timer = 10_000_000;
        for _ in 0..3 {
            gov.record_wake(&DEFAULT_ARM_CSTATES, 20_000, next_timer, true);
        }
        for _ in 0..5 {
            gov.record_wake(&DEFAULT_ARM_CSTATES, 100_000, next_timer, true);
        }
        assert!(gov.intercept_bins()[1] > gov.intercept_bins()[0]);
        assert_eq!(gov.predicted_residency_ns(&DEFAULT_ARM_CSTATES, next_timer), 70_000);
        assert_eq!(gov.select_cstate(&DEFAULT_ARM_CSTATES, next_timer, u64::MAX), 0);
    }

    #[test]
    fn teo_empty_states_is_panic_free() {
        let mut gov = TeoIdleGovernor::new();
        gov.record_wake(&[], 50_000, 1_000_000, true);
        assert_eq!(gov.select_cstate(&[], 1_000_000, u64::MAX), 0);
        assert_eq!(gov.predicted_residency_ns(&[], 1_000_000), 1_000_000);
    }

    #[test]
    fn align_timer_slack_bounds_and_overflow_safety() {
        // 零松弛、单位松弛、二次幂松弛、非二次幂松弛、接近 u64::MAX 饱和、超大松弛
        // 全域无 panic 且严格满足 deadline <= aligned <= deadline.saturating_add(slack)。
        assert_eq!(align_timer_slack(123_456, 0), 123_456);
        assert_eq!(align_timer_slack(0, 0), 0);

        let cases: &[(u64, u64)] = &[
            (0, 1),
            (100, 1),
            (100, 2),
            (100, 3),
            (100, 4),
            (101, 4),
            (1_000_000, 1024),
            (1_000_000_000, 50_000_000),
            (u64::MAX - 5, 100),
            (u64::MAX, 50_000_000),
            (0, (1u64 << 63) + 1),
            (0, u64::MAX),
            (123_456, u64::MAX),
        ];
        for &(d, s) in cases {
            let aligned = align_timer_slack(d, s);
            let upper = d.saturating_add(s);
            assert!(
                aligned >= d && aligned <= upper,
                "bounds violated for deadline={d} slack={s}: got {aligned} not in [{d}, {upper}]"
            );
            if s >= 2 && s <= (1u64 << 63) && d.checked_add(s).is_some() {
                let grid = s.next_power_of_two() >> 1;
                assert_eq!(
                    aligned % grid,
                    0,
                    "deadline={d} slack={s}: aligned={aligned} not a multiple of grid={grid}"
                );
            }
        }
    }

    #[test]
    fn align_timer_slack_coalesces_ten_scattered_timers() {
        // 10 个零散定时器分布在 50ms 窗内，配 50ms slack：
        // 全部满足 [d, d + 50ms] 合同、对齐到 grid = 33_554_432ns 整数倍，
        // 且总唤醒次数从 10 次聚合到 <= 2 次！
        let slack: u64 = 50_000_000;
        let grid = slack.next_power_of_two() >> 1;
        assert_eq!(grid, 33_554_432);

        let deadlines: [u64; 10] = [
            1_000_000_000,
            1_005_123_456,
            1_011_000_000,
            1_016_789_012,
            1_022_000_000,
            1_027_500_000,
            1_033_333_333,
            1_038_900_000,
            1_044_250_000,
            1_049_000_000,
        ];

        let mut unique = [0u64; 10];
        let mut unique_len = 0usize;

        for &d in &deadlines {
            let wake = align_timer_slack(d, slack);
            assert!(
                wake >= d && wake <= d + slack,
                "timer {d} aligned to {wake} outside [{d}, {}]",
                d + slack
            );
            assert_eq!(wake % grid, 0, "wake {wake} not aligned to grid {grid}");
            if !unique[..unique_len].contains(&wake) {
                unique[unique_len] = wake;
                unique_len += 1;
            }
        }

        assert!(
            unique_len <= 2,
            "10 scattered timers within 50ms slack must coalesce to <= 2 wakeups, got {unique_len}: {:?}",
            &unique[..unique_len]
        );
    }

    // ---- align_deadline_vct：网格对齐的 VCT 域消费形（2026-12-09 smp-sched 道）----

    /// 手算样本。1 GHz：一拍 = 1 ns，纳秒与拍同数。50 ms 的网格是不大于它的最大
    /// 二次幂 2^25 = 33_554_432：窗尾向下对齐到它的整数倍，落在原截止之前才取窗尾。
    /// - D = 1 s + 1 ns：窗尾 1_050_000_001；33_554_432 × 31 = 1_040_187_392 ≤ 窗尾，
    ///   × 32 = 1_073_741_824 > 窗尾 → 1_040_187_392；
    /// - D 恰在 1_040_187_392 边界上：窗尾 1_090_187_392 → × 32 = 1_073_741_824；
    /// - D = 边界 − 1（1_073_741_823）：窗尾 1_123_741_823 → × 33 = 1_107_296_256。
    /// 500 ms 的网格是 2^28 = 268_435_456：D = 1.3 s，窗尾 1.8 s，
    /// 268_435_456 × 6 = 1_610_612_736（× 7 = 1_879_048_192 越过窗尾）。
    /// slack 本身是二次幂（1024）：网格即 1024，D = 1000 → 窗尾 2024，向下取
    /// 1024 的整数倍是 1024（2048 已越过窗尾）。
    #[test]
    fn align_deadline_vct_hand_computed() {
        assert_eq!(align_deadline_vct(1_000_000_001, 50_000_000, 1_000_000_000), 1_040_187_392);
        assert_eq!(align_deadline_vct(1_040_187_392, 50_000_000, 1_000_000_000), 1_073_741_824);
        assert_eq!(align_deadline_vct(1_073_741_823, 50_000_000, 1_000_000_000), 1_107_296_256);
        assert_eq!(align_deadline_vct(1_300_000_000, 500_000_000, 1_000_000_000), 1_610_612_736);
        assert_eq!(align_deadline_vct(1000, 1024, 1_000_000_000), 1024);
    }

    /// 域边界。62.5 MHz：一拍 = 16 ns。62_500_001 拍 = 1 s + 16 ns，窗尾
    /// 1_050_000_016 ns，对齐 1_040_187_392 ns = 1_040_187_392 / 16 = 65_011_712 拍
    ///（2_097_152 × 31）；恰 1 s 的截止同归这一拍——两个相邻的定时器聚到一次唤醒。
    /// 截止顶格（纳秒换算饱和）：退回 +delta 截尾——D = 2e18 拍、slack 50 ms：
    /// delta = 50_000_000 × 62_500_000 / 1e9 = 3_125_000 拍。再往上加到饱和，封顶
    /// u64::MAX − 1。恒等三态：零 slack、零频、无限等哨兵。
    #[test]
    fn align_deadline_vct_domain_edges() {
        let f = 62_500_000u64;
        assert_eq!(align_deadline_vct(62_500_001, 50_000_000, f), 65_011_712);
        assert_eq!(align_deadline_vct(62_500_000, 50_000_000, f), 65_011_712);
        assert_eq!(
            align_deadline_vct(2_000_000_000_000_000_000, 50_000_000, f),
            2_000_000_000_003_125_000
        );
        assert_eq!(align_deadline_vct(u64::MAX - 1, 50_000_000, f), u64::MAX - 1);
        assert_eq!(align_deadline_vct(1_000_000, 0, f), 1_000_000);
        assert_eq!(align_deadline_vct(1_000_000, 50_000_000, 0), 1_000_000);
        assert_eq!(align_deadline_vct(u64::MAX, 50_000_000, f), u64::MAX);
    }

    /// 性质扫（随机截止、slack、频率）：LATE-only；纳秒顺延不超过 slack 加一个周期的
    /// 换算零头；不撞无限等哨兵。零 slack / 零频 / 哨兵不在扫内（恒等，见上）。
    #[test]
    fn align_deadline_vct_properties() {
        let freqs = [62_500_000u64, 24_000_000, 19_200_000, 1_000_000, 1_000_000_000, 4_294_967_295];
        let slacks = [1u64, 2, 3, 1000, 1024, 1025, 10_000_000, 50_000_000, 500_000_000, 10_000_000_000];
        let mut seed = 0x5eed_2026_1209u64;
        let mut lcg = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            seed >> 11
        };
        let mut checked = 0usize;
        for _ in 0..4000 {
            let f = freqs[(lcg() as usize) % freqs.len()];
            let s = slacks[(lcg() as usize) % slacks.len()];
            // 截止取三档量级：小（纳秒级）、中（秒级）、大（贴近换算饱和）。
            let d = match lcg() % 3 {
                0 => lcg() % 1_000_000,
                1 => lcg() % 100_000_000_000,
                _ => 1_000_000_000_000_000_000 + lcg() % 2_000_000_000_000_000_000,
            };
            if d == u64::MAX || f == 0 {
                continue;
            }
            let r = align_deadline_vct(d, s, f);
            let tick_ns = 1_000_000_000u128 / f as u128 + 1; // 一周期纳秒上取整
            let d_ns = ticks_to_ns_exact(d, f) as u128;
            let r_ns = ticks_to_ns_exact(r, f) as u128;
            assert!(r >= d, "LATE-only broken: d={d} s={s} f={f} → r={r}");
            assert!(r < u64::MAX, "sentinel hit: d={d} s={s} f={f} → r={r}");
            if d_ns != u64::MAX as u128 {
                assert!(
                    r_ns <= d_ns + s as u128 + 2 * tick_ns,
                    "over slack: d={d} s={s} f={f} → r={r} (d_ns={d_ns} r_ns={r_ns})"
                );
            }
            checked += 1;
        }
        assert!(checked >= 3000, "samples checked: {checked}");
    }

    /// 聚合本身（v2.0 `align_timer_slack_coalesces_ten_scattered_timers` 的 VCT 域
    /// 同款十条截止）：50 ms 窗内十个散落截止、slack 50 ms。网格 33_554_432 ns，
    /// 窗尾向下对齐到它——条条落在 `[d, d + slack]`，不同唤醒时刻 10 → 2，且不晚于
    /// 精确 `+delta` 形（10 个各不相同的时刻）。两个时刻是 31 × 33_554_432 =
    /// 1_040_187_392 ns 与 32 × 33_554_432 = 1_073_741_824 ns，折回各频率的拍数
    /// 向下取整（24 MHz：1_040_187_392 × 0.024 = 24_964_497.408 → 24_964_497）。
    #[test]
    fn align_deadline_vct_coalesces_ten_scattered_timers() {
        const SLACK_NS: u64 = 50_000_000;
        let deadlines_ns = [
            1_000_000_000,
            1_005_123_456,
            1_011_000_000,
            1_016_789_012,
            1_022_000_000,
            1_027_500_000,
            1_033_333_333,
            1_038_900_000,
            1_044_250_000,
            1_049_000_000,
        ];
        // (频率, 网格 31 × g / 32 × g 折回的拍数)
        let expected = [
            (62_500_000u64, [65_011_712u64, 67_108_864u64]),
            (24_000_000, [24_964_497, 25_769_803]),
            (19_200_000, [19_971_597, 20_615_843]),
            (1_000_000, [1_040_187, 1_073_741]),
            (1_000_000_000, [1_040_187_392, 1_073_741_824]),
        ];
        for (freq, wakes) in expected {
            let deadlines_vct = deadlines_ns.map(|ns| ns * freq / 1_000_000_000);
            assert!(
                deadlines_vct.windows(2).all(|w| w[0] < w[1]),
                "ten distinct deadlines at {freq} Hz"
            );
            let slack_ticks = SLACK_NS * freq / 1_000_000_000;
            let mut unique = [0u64; 10];
            let mut unique_len = 0usize;
            for &d in &deadlines_vct {
                let r = align_deadline_vct(d, SLACK_NS, freq);
                assert!(r >= d && r <= d + slack_ticks, "{freq} Hz: {d} → {r}");
                assert!(r <= d + slack_ticks, "{freq} Hz: later than +delta: {d} → {r}");
                assert!(wakes.contains(&r), "{freq} Hz: {d} → {r} not one of {wakes:?}");
                if !unique[..unique_len].contains(&r) {
                    unique[unique_len] = r;
                    unique_len += 1;
                }
            }
            assert_eq!(unique_len, 2, "{freq} Hz: ten scattered timers");
        }
    }
}
