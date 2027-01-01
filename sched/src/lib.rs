//! berry-sched —— 调度器核心（架构无关 Rust + HAL 的 TaskContext/switch）。
//!
//! Phase 2a Step 2 落地的是**类型骨架**：`Task` / `Runqueue` / `Topo` /
//! `SchedClass`(trait) / `RoundRobin`。能编、最小运行时；Step 3 起接调度循环。
//!
//! 设计硬约束（plan + `调度器设计.md` §2/§3.2）：
//! - **机制进内核（本 crate），策略可插拔**：trait [`SchedClass`] 冻结（签名一字不改）。
//! - **runqueue 持裸指针**（`NonNull<Task>`），不拥有可变 `Task`——故
//!   `pick_next(&Runqueue)` 能返回 `Option<&mut Task>`（由指针派生，非由 `&Runqueue`
//!   借用——plan Bug 5）。
//! - **runqueue 链表侵入式 + interior mutability（`Cell`）**：`pick_next` 在 `&Runqueue`
//!   下仍能旋转游标（round-robin），无需改冻结合约为 `&mut Runqueue`。
//! - **IRQ 热路径零分配**：`enqueue`/`dequeue`/`pick_next`/`tick` 不 `Box`；任务在
//!   `spawn` 预分配。

#![no_std]

extern crate alloc;

pub mod band;
pub mod class;
pub mod accel;
pub mod dvfs;
pub mod em;
pub mod frame_token;
pub mod hdr;
pub mod intent;
pub mod oneshot;
pub use berry_balface::parallel;
pub mod policy;
pub mod runqueue;
pub mod sched;
pub mod spin;
pub mod stats;
pub mod stuck;
pub mod task;
pub mod tier;
pub mod util;

pub use band::{
    any_armed, band_on, configure, consume, consume_in_period, lazy_enforce, nearest_throttle_wake,
    period_check, state, throttle_all, total_util_q12, unthrottle_all, BandBudget, BAND_SLOTS,
};
pub use class::{
    class_fair_intent, class_of_task, dl_grant, prime_tick_base, Fair, FairBand, RoundRobin, SchedClass,
    TaskClass, PRIO_DEADLINE,
};
pub use berry_balface::PERCPU_SLOTS;
pub use berry_em::SchedProfileMode;
pub use berry_peltface::MicroarchClass;
pub use berry_tierface::{
    ComputeCoupling, ComputePolicy, CpuSchedTier, GpuTier, HardwareCaps, PowerTier, RuntimePressure,
    SchedPolicy, TierReceipt,
};
pub use tier::{
    aggressive_deep_idle, ai_advisor_enabled, apply_runtime_pressure, caps_nr_cpus_for_ktest, caps_ram_mib_for_ktest,
    caps_shell_for_ktest, commit_caps_override, cpu_tier_of, eas_hetero_enabled,
    fair_band_strict_bg, idle_lat_constraint_ns, idle_lat_constraint_ns_of, idle_residency_scale,
    init as tier_init, prefer_tail_latency_guard, runtime_placement_bias, runtime_pressure,
    runtime_pressure_reset, sched_policy_from_caps, sched_policy_from_caps_and_pressure, set_power_supply,
    sched_policy_with_pressure, set_runtime_pressure, slack_background_ns, slack_utility_ns,
    slice_hz, tier_receipt, timer_coalesce_enabled, IDLE_RESIDENCY_AGGRESSIVE_SCALE,
};
pub use accel::{accel_driver_present, cancel as accel_cancel, driver_util as accel_driver_util,
    poll_completion, poll_completions, publish_completion, register_accel_driver, submit as accel_submit,
    AccelCompletion, AccelDriverErased, AcceleratorDriver, ACCEL_COMPLETION_SLOTS, completion_drops};

// Wave 2BA：跨 crate per-CPU 槽宽编译期同宽钉板——balface（runqueue/LB 面）、
// emface（util/EWMA 面）、hdrface（延迟直方图面）三宽必须一致；任何一面
// 改值即编译红，杜绝「数组宽各自漂、索引面互踩」的静默错。
const _: () = assert!(berry_balface::PERCPU_SLOTS == 32, "balface PERCPU_SLOTS 须为 32");
const _: () = assert!(
    berry_emface::UTIL_NR_CPU == berry_balface::PERCPU_SLOTS,
    "emface UTIL_NR_CPU 须与 balface PERCPU_SLOTS 同宽"
);
const _: () = assert!(
    berry_hdrface::HDR_NR_CPU == berry_balface::PERCPU_SLOTS,
    "hdrface HDR_NR_CPU 须与 balface PERCPU_SLOTS 同宽"
);
pub use dvfs::{
    applied_freq_khz, cpu_stall_q10_for_ktest, dvfs_snapshot, dvfs_wake_boost, effective_freq_cap_khz, now_ns,
    register_freq_driver, wake_boost_active, wake_boost_clear, wake_boost_until_for_ktest, set_wake_boost_until_for_ktest, wake_boost_window_for, wake_boost_window_ns, set_wake_boost_frame_ns, set_wake_boost_window_ns_direct,
    runtime_pressure_factor, runtime_pressure_factor_for, set_freq_cap, total_energy_uj,
    DvfsSnapshot, CAP_SOURCES_MAX, CAP_SRC_PM, WAKE_BOOST_NS, WAKE_BOOST_NS_MAX, WAKE_BOOST_NS_MIN, WAKE_BOOST_FRAMES, WAKE_BOOST_UTIL, CAP_SRC_POWER, CAP_SRC_SCHED, CAP_SRC_THERMAL,
    CAP_SRC_USER, DVFS_TIERS_MAX, TIER_BIG, TIER_LITTLE, TIER_MID, TIER_PRIME, FreqDriver, FreqErased, NullDriver,
};
pub use em::{
    eas_pick_v2_kernel, em_domain, em_domain_ext, em_domain_for_cpu, em_is_symmetric,
    em_is_symmetric_online, em_max_capacity, em_max_capacity_of_cpu, em_max_freq_khz,
    em_min_power, em_opp_power_mw, em_register, em_register_qemu_virt, em_register_with_ext,
    em_valid, sched_mode, set_sched_mode, ClusterPowerExt, ClusterTier, EmDomain, EmPoint,
    EM_DOMAINS_MAX, EM_POINTS_MAX,
};
pub use hdr::{
    bucket_of, bucket_upper, cpu_hdr, cpu_reset, merged_max, merged_min, merged_percentile,
    merged_total, prod_cpu_hdr, prod_cpu_reset, record_switch_lat, record_switch_lat_ns,
    record_wake_lat, record_wake_lat_ns, switch_hdr_samples, wake_hdr_samples, CpuHdr, Hdr,
    LatKind, HDR_BUCKETS, HDR_CPUS, HDR_MAX_VALUE, HDR_NR_CPU, HDR_OCTAVES, HDR_OVERFLOW, HDR_SUB,
    HDR_SUB_BITS,
};
pub use policy::{heartbeat, set_watchdog_cycles, watchdog_poll, watchdog_trips};
pub use intent::{
    apply_uclamp_for_intent, intent_default, intent_valid, set_intent_default,
    set_timer_slack_ns, settle, snapshot, timer_slack_align_for_intent, timer_slack_coalesce,
    timer_slack_defer, timer_slack_defer_for_intent, timer_slack_defer_for_intent_coalesce,
    timer_slack_ns, timer_slack_ns_for_intent,
    uclamp_of_intent, MsgIntent, SettleOut, SnapOut,
    INTENT_BACKGROUND, INTENT_CHAIN_BUDGET_NS, INTENT_HOP_BUDGET_NS, INTENT_HOP_MAX,
    INTENT_INTERACTIVE, INTENT_LATENCY_CRITICAL, INTENT_MAINTENANCE, INTENT_UNSPECIFIED,
    INTENT_UTILITY,
};
pub use oneshot::tighten_deadline;
// OBS-01（06 号 §5 观测维补面）：per-band/per-intent 出选与带 runtime
// 计数读出口（telemetry/DUMP 消费面；记账点在 class.rs 热路径）。
pub use stats::{band_overruns, band_picks, band_runtime, intent_picks};
pub use runqueue::{linkable, Runqueue, Topo};
pub use util::{
    any_overutilized, cpu_util, overutilized, util_accumulate, util_idle_fold, util_reset,
    util_tick_window, util_window_vct, EWMA_ALPHA_SHIFT, OVERUTIL_THRESHOLD, UTIL_NR_CPU,
    UTIL_WINDOW_HZ, UTIL_WINDOW_VCT_REF,
};
/// K3 刀 3-1：cstate 表注册面（kernel 经 sched 拿——不另开 tickface 依赖）。
pub use berry_tickface::{
    active_cstates, active_cstates_for, register_cstates, register_cstates_for, CStateDesc, CSTATES_CLUSTERS_MAX,
    CSTATES_MAX, DEFAULT_ARM_CSTATES, TeoIdleGovernor,
};
pub use sched::{
     idle_enter_hook, set_idle_enter_hook, IdleHook,
     PHASE_COMPUTE, PHASE_DISPLAY, PHASE_IO_BOUND, PHASE_MEMORY_BOUND, PHASE_NONE, BW_RELAXED_Q10, place_for_ktest, set_current_phase,
     block_current, boost_sleeper_uclamp, clear_current_timer_slack, cpu_last_cstate,
     sleep_alarm, sleepq_head_diag, rq_desc_diag, rq_len_consistency, timeout_batch_idle_kt,
     online_cpu_mask, nr_online_cpus, schedulable_cpu_mask, reap_target_cpu_mask, plan_parallel,
     cpu_phase, cpu_phase_epoch, publish_cpu_online, begin_cpu_offline, mark_cpu_quiesced,
     finish_cpu_offline, republish_cpu_online, CpuDrainSnapshot, CpuOwnerAck, cpu_drain_snapshot, cpu_owner_ack, cpu_owner_ack_summary,
     cpu_drain_quiescent, quiesce_cpu_if_drained, CpuDrainBlock, cpu_drain_block_reason,
     CpuDrainMoveResult, drain_ready_tasks, steal_transit_pending_kt, steal_transit_token_kt,
     migration_windows_kt, drain_ready_tasks_kt, try_steal_for_run_kt,
    current_aspace, current_pinned, current_policy_key, current_tag, current_task_name,
    exit_current, set_current_timer_slack, set_task_policy_key,
    exit_current_with, fast_wake_locked, revoke_current_aspace,
    find_single_waiter, find_single_waiter_locked, for_each_inflight_task, for_each_runnable,
    for_each_sleeper, for_each_sleeper_ptr, freeze_by_pinned,
    freeze_by_thread, freeze_precheck_by_pinned, freeze_precheck_by_thread,
    current_thread_key, current_deadline_state, idle_loop, init,
    intent_settle_current,
    intent_settle_current_ext,
    intent_snapshot_current, kick_if_misfit_or_pi_boost, kill_all_tasks_by_pinned, last_killed,
    misfit_count_kt,
    lb_stats,
    eas_pick_place, eas_place, eas_wake_task_util,
    steal_band_rank, STEAL_RANK_COMPAT, STEAL_RANK_DEPRIOR, STEAL_RANK_PROTECT,
    on_irq_tick, scheduler_tick_entry, scheduler_tick_entry_bare, on_sgi_resched, park_recheck, park_arm_probe_timer, park_idle_depth, park_idle_wake, park_idle_streak_ns, pi_boost_recount, pi_derived_recount,
    pi_recompute_needed,
    pi_rq_lock, pi_rq_unlock, preempt_checkpoint, preempt_checkpoint_hits, preempt_count, preempt_disable,
    preempt_enable, print_window_enter, print_window_exit,
    nearest_deadline, nearest_dl_throttle_wake, nearest_deadline_park, refresh_effective, reap_drain, reap_drain_bounded,
    reapq_len, reapq_len_cpu, reapq_len_reaped, reapq_len_reaped_cpu, reapq_epoch_cpu, reapq_overflow_total, reapq_kicks, reapq_kick_epoch_mismatch_total,
    reapq_push_kt, reapq_drain_slot_kt, reapq_pending, departed_store, departed_store_kt, departed_take_kt, departed_flush, departed_flush_hook, throttle_yield_due,
    ReapPut,
    set_exit_hook, set_fleet_cpu, fleet_hits, set_lb_match, set_reap_post_hook, set_reap_pending_hook,
    set_sleep_pin_release_hook,
    set_current_sleep_pins, clear_current_sleep_pins, release_sleep_pins_of,
    set_klock_ops, klock_ops, set_sleepq_hook, sq_is_held, sq_lock, sq_unlock,
    set_switch_hook, set_wake_hook, sleepq_insert, note_switch_kt,
    sleepq_insertable, sleepq_unlink, sleepq_check, current_set_kt, current_task_ptr, rq_insert_kt, rq_unlink_kt,
    assert_exit_hook_windows_closed_kt,
    // 多核延杀（延杀刀）：观测面与 ktest/探针口。
    KillPoint, kill_pending_total, kill_kicks, kill_harvests, kill_ckpt_counts, kill_tick_at_expiry, kill_stats_reset_kt,
    kill_mark_kt, kill_take_kt, kill_harvest_kt, kill_mark_ring_kt, kill_kick_kt, rq_link_kt,
    kill_flag_self_kt, held_bits_kt, rq_unlink_kt_at, steal_transit_set_kt,
    steal_transit_empty_kt, eligible_kt, yield_park_arms, yield_park_finalize_kt,
     density_reclass_kt, dens_on_ring_walk_kt, dl_on_ring_walk_kt, eas_wake_pick_kt, place_kt, spawn, spawn_kernel_on_cpu, spawn_as, spawn_as_spread, spawn_intent, spawn_user, spawn_user_env, spawn_with,
    spawn_with_tag, switches, switches_tt, svc_window, set_reserved_cpu, reserved_cpu, thaw_by_pinned, thaw_by_thread, topo_llc_mask, topo_reserved_mask, topo_smp_online,
    topo_reset_kt,
    try_preempt, try_prepare_user, try_rq_lock, try_rq_unlock,
     enqueue_prepared_user, enqueue_user_on_cpu, enqueue_user_routed, try_spawn_user,
    user_fault_exit,
    user_kills,
    current_task_state_debug, TaskStateDebug,
    wake_gate_clear, wake_matching, wake_matching_locked, wake_stamp_take, yield_now, yield_now_keep_irq, KlockOps, SleepqHook, SwitchHook, SwitchKind,
    WakeHook, WAIT_ANY,
};
pub use task::{
    set_kstack_ops, EppHint, KStack, Task, TaskState, WakeReason, HELD_FROZEN, HELD_THROTTLE,
    STACK_SIZE,
};
// 卡住看得见（stuck 面）：开关与命名器注册经本 crate 出口（内核 crate 消费）；
// 判定律单源 berry-balface 的 stuck 族经 `stuck` 模块再导出给 ktest（内核 crate
// 不直接依赖 balface——Cargo 直依赖惯例留给真需要者，这里走 sched 的转出口）。
pub use stuck::{
    ktest_poll_at as stuck_ktest_poll_at, probe_sleepers as stuck_probe_sleepers,
    set_enabled as stuck_set_enabled, set_namer as stuck_set_namer, enabled as stuck_enabled, SleepProbe, SleeperHit,
    WaitKey, DERIVED_BITS,
};

/// fault 杀退出码（K1）：EL0 未捕获硬件异常致死的任务以此码走退出钩子，末线程
/// 即进程退出码（`process_get_exit_code` 读回）。它是 `tools/abi.toml` errno 表
/// `FAULT`（-14 = -EFAULT）的镜像——ipc 总体设计「固定为负错误码，与正常
/// `process_exit(0)` 严格区分」。sched crate 不依赖内核 crate，故此处自带字面量；
/// 与内核 `ERR_FAULT` 同值由内核侧编译期钉板执法（kernel/src/syscall.rs）。
pub const FAULT_EXIT_CODE: i32 = -14;

/// 将最快核最高主频（MHz）线性归一化至 `berry-tierface::HardwareCaps::max_cpu_capacity`（`0..=1024`，
/// 基准 2000 MHz = 1024，饱和截断，零溢出、零 panic）。
#[inline]
const fn mhz_to_capacity(max_mhz: u32) -> u16 {
    if max_mhz >= 2000 {
        1024
    } else {
        ((max_mhz as u64 * 1024) / 2000) as u16
    }
}

/// 由核数、性能域对称性与最高主频组装 `berry_tierface::HardwareCaps` 最小 CPU 能力快照。
#[inline]
const fn cpu_caps_for(cores: u16, symmetric: bool, max_mhz: u32) -> berry_tierface::HardwareCaps {
    let mut caps = berry_tierface::HardwareCaps::zeroed();
    caps.nr_cpus = cores;
    caps.is_symmetric_domains = symmetric;
    caps.max_cpu_capacity = mhz_to_capacity(max_mhz);
    caps
}

/// 按在线核数、性能域对称性与最快核最高主频推导 CPU 调度分级（`C0`–`C4`，单源消费 `berry-tierface`）。
#[inline]
pub const fn cpu_sched_tier_for(cores: u16, symmetric: bool, max_mhz: u32) -> CpuSchedTier {
    let caps = cpu_caps_for(cores, symmetric, max_mhz);
    berry_tierface::classify(&caps).cpu
}

/// 按 CPU 拓扑参数与六级温控档位（`ThermalLevelV2`）推导生效 [`SchedPolicy`]（单源消费 `berry-tierface`）。
#[inline]
pub const fn tier_sched_policy(
    cores: u16,
    symmetric: bool,
    max_mhz: u32,
    thermal_level: u8,
) -> SchedPolicy {
    let caps = cpu_caps_for(cores, symmetric, max_mhz);
    let base = berry_tierface::classify(&caps);
    let mut pressure = berry_tierface::RuntimePressure::nominal();
    pressure.thermal_level = thermal_level;
    berry_tierface::derive_policies(base, &pressure).sched
}

// ADR #113 编译期钉板：覆盖 C0–C4 五档与临界温控降档（零运行时税、零 unsafe）。
const _: () = {
    assert!(matches!(cpu_sched_tier_for(1, true, 1000), CpuSchedTier::C0LowSingle));
    assert!(matches!(cpu_sched_tier_for(2, true, 800), CpuSchedTier::C1EfficiencySmall));
    assert!(matches!(cpu_sched_tier_for(8, false, 2200), CpuSchedTier::C2MobileHetero));
    assert!(matches!(cpu_sched_tier_for(8, true, 2400), CpuSchedTier::C3HighMulti));
    assert!(matches!(cpu_sched_tier_for(32, true, 2400), CpuSchedTier::C4ServerManycore));

    let p_c3_nom = tier_sched_policy(8, true, 2400, berry_tierface::THERMAL_NOMINAL);
    assert!(p_c3_nom.slice_hz == 20 && p_c3_nom.ai_advisor_enabled);

    let p_c3_crit = tier_sched_policy(8, true, 2400, berry_tierface::THERMAL_CRITICAL);
    assert!(p_c3_crit.slice_hz == 10 && !p_c3_crit.ai_advisor_enabled && p_c3_crit.fair_band_strict_bg);

    let p_c2 = tier_sched_policy(8, false, 2200, berry_tierface::THERMAL_NOMINAL);
    assert!(p_c2.eas_hetero_enabled && p_c2.ai_advisor_enabled);

    let p_c4 = tier_sched_policy(32, true, 2400, berry_tierface::THERMAL_NOMINAL);
    assert!(p_c4.prefer_tail_latency_guard);
};
