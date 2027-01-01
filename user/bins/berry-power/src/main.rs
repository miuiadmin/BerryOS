//! berry-power —— bin 壳（常驻事件循环；no_std 自持入口，电源热控闭环线
//! 任务 1）。
//!
//! 本件 = 调度彻底计划裁九落件（docs/调度彻底计划-v1.2.md §3 裁九/
//! §4.1 CP-08）：berry-power 服务本体的常驻主循环。四件纯面（帽聚合点/
//! 充电限流票仲裁/util EWMA 消费位/pwproto 帧会话机）与 4 簇频点计划面
//! 全在 lib（host 单测全盖，`cargo test -p berry-power --lib`）；bin 只
//! 组装主循环形态。
//!
//! ## 常驻回路
//!
//! 1. 起机独立探针合成三设备帧，检查会话/策略/ACK；生产核只用真实
//!    `0x40` 快照，首次有效采样前不提交猜测的频点和 hint。
//! 2. Watch 产品使用 MicroWatch；熄屏撤票后阻塞在私有显示端点，亮屏后重新
//!    采样。其余形态保留既有市电采样基线。直通 util，不做二次 EWMA。
//! 3. `PowerCore::freq_plan` 计算四簇目标频、Uncore DSU 与 Jank 下限；
//!    `PowerCommits` 逐槽合并 0x65/0x66 写回，失败等下一拍，不增唤醒。
//! 4. 四动作 hint 变化时重提交 policy4（STATUS gen 对账 → COMMIT；
//!    起机 30s 静默窗内不重提交——避让开机 ai_probe 绑定窗）。非 quiet
//!    模式每 `HEARTBEAT_EVERY` 拍打一行 `PWRT tick` 心跳。
//!
//! ## 入口形态（no_std：目标机 bin 真编，绝无 std 依赖）
//!
//! `#![no_std] #![no_main]` + 自持 `_start`（echo/hello 先例）：x0 = env
//! 通道端，单收 env 块（processargs v1.1）——hs[0] = console 发端别名、
//! hs[1] = stdin 端（svcmgr 递空喂+EOF，只为触发 gift[2] 自描述对装配）、
//! hs[2] = **自身 Process handle**（policy_bind MANAGE 授权面，旧 bin 经
//! berry-libc `self_proc_h()` 取，本刀自解 env 块零 berry-libc 依赖）。
//! console 写走 EBUSY 自旋 + yield（hello 契约：启动期饱和窗口自旋者由
//! 轮转兜底必达）。构建目标 = build-user 的 musl 链（berry-ld 剥 CRT/
//! `-lc`，零 musl 字节；本 bin 零 libc 符号）与 `aarch64-unknown-none`
//! 双相可编。
//!
//! ## 留窗表（如实注，不做假接线）
//!
//! - **窗 1（压力生产者）**：热/电池/内存/显示电源态/唤醒洪泛/GPU 故障/无障碍
//!   字段必须在 `PressureInputs` 同一拍齐备；缺 sensor、停报或半快照不填零，
//!   由 `PressureCommitter::hold_outputs` 保持上一安全压力。
//! - **窗 2（压力写回）**：完整快照唯一经 `berry_pressure_commit`（op=8）写入；
//!   成功后立即 `berry_tier_receipt_read`（op=10）并核对同代 `gen`。压力路径不
//!   直接写 policy 静态槽；0x65/0x66 只保留 util/Jank 的既有 PM 面。
//! - **窗 3（Jank/停顿输入）**：gift[4] 收显示完成统计，Watch 还收持续屏态；
//!   帧反馈过期归零，屏态不靠刷新续租。Watch 缺端不能确认就绪。
//!   PMU 停顿率遥测未接，`mem_stall_q10` 恒 0。
//! - **窗 4（簇拓扑真机化）**：运行期 v1 单频域（全部在线 CPU 同簇）；
//!   真机 1+3+4/四簇表随 EM 注册面（CP-09/CP-19）供表后换
//!   `single_domain_topology` 输入。
//! - **窗 5（chargerd 契约位）**：充电限流票只算不投（chargerd 未建）。

#![no_std]
#![no_main]

use core::fmt::Write as _;

use berry_power::commit::{PowerCommits, SampleState, SampleWindow};
use berry_power::pressure::{PressureCommitter, PressureInputs};
use berry_power::util::UTIL_NR_CPU;
use berry_power::{
    AdaptivePollPolicy, CoreEvent, PolicyParams, PowerCore, PowerFormTier, CAP_SRC_LOWBATT,
};
#[cfg(feature = "frame-probe")]
use berry_pwproto::frame::TTL_NS;
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_policy_bind,
    berry_policy_status, berry_power_cap_commit, berry_power_uclamp_commit,
    berry_pressure_commit, berry_tier_receipt_read,
    berry_object_wait_one, berry_sched_util_snapshot, berry_thread_sleep, berry_thread_yield, Handle,
    PolicyEntry, BERRY_ERR_BUSY, BERRY_ERR_TIMEDOUT, CLOCK_MONOTONIC, POLICY_EPP_HAS,
    POLICY_EPP_VAL, POLICY_OP_COMMIT, SIGNAL_READABLE,
};

/// 非 quiet 模式每 100 拍一行，50 ms 活跃采样时约 5 s，静置退避时更长。
const HEARTBEAT_EVERY: u32 = 100;

/// 起机 policy4 重提交静默窗（30s）：开机 ai_probe 绑定窗内表不容第二
/// 写者（smoke「policy table replaced during the bind window」判据）；
/// 起机已有真实样本时首提交即发，动态重提交和缺样补交等窗过。
const BOOT_QUIET_NS: u64 = 30_000_000_000;

/// env 块 handle 容量（前缀紧致布局 [console, stdin, self_proc,
/// self_vmar, extras..]——io.rs `berry_libc_boot` 注同源）。
const ENV_HS_MAX: usize = 8;

/// 诊断行缓冲（整行一条 channel 消息——console 单写者拼行契约）。
const LINE_CAP: usize = 256;

/// 合成帧流缓冲（三设备四帧 ≤ 640B——loopback 代源，会话机自检用）。
const WIRE_CAP: usize = 640;

fn watch_feedback(rx: Handle) -> Option<berry_power::feedback::Feedback> {
    let mut observed = 0;
    if rx == 0 || berry_object_wait_one(rx, SIGNAL_READABLE, now() + 10_000_000_000, &mut observed) != 0 {
        return None;
    }
    let mut level = [0; berry_pwproto::frame::LEN];
    let (mut len, mut gifts) = (level.len(), 0usize);
    if berry_channel_recv(rx, level.as_mut_ptr(), &mut len, core::ptr::null_mut(), &mut gifts) != 0
        || len != level.len() || gifts != 0 { return None; }
    berry_power::feedback::Feedback::for_watch(&level, now())
}

#[link_section = ".text.entry"]
#[no_mangle]
pub extern "C" fn _start(env: Handle) -> ! {
    // —— 入口 env 块（processargs v1.1 消息一）：自解 handle 前缀 ——
    let mut blob = [0u8; 64];
    let mut nb = blob.len();
    let mut hs = [0 as Handle; ENV_HS_MAX];
    let mut nh = hs.len();
    if berry_channel_recv(env, blob.as_mut_ptr(), &mut nb, hs.as_mut_ptr(), &mut nh) != 0
        || nh < 1
        || hs[0] == 0
    {
        // 无 console = 无诊断面（svcmgr 预拉门控下不可达；bsh 手跑才见）：
        // 睡死不扰动（旧骨架 park 同义）。
        park_forever();
    }
    let console = hs[0];
    let quiet = blob.get(..nb) == Some(&b"bin/berry-power\0--quiet\0"[..]);
    // gift[2] = 自身 Process；旧调用面缺席时跳过受权调用。
    let auth: Handle = if nh >= 3 { hs[2] } else { 0 };
    let frame_rx = if nh == 5 { hs[4] } else { 0 };
    let watch = &blob[..nb] == b"bin/berry-power\0--boot-ack\0--watch\0";
    let mut feedback = if watch {
        let Some(connected) = watch_feedback(frame_rx) else {
            if nh >= 2 { let _ = berry_channel_send(hs[1], &0, 1, core::ptr::null(), 0); }
            berry_sys::berry_process_exit(1);
        };
        connected
    } else {
        berry_power::feedback::Feedback::default()
    };
    let mut pressure_committer = PressureCommitter::new();
    let mut pressure_fault = false;
    let mut pressure_inputs: PressureInputs;
    let mut line = Line::new();

    // —— 起机自检①：合成三设备帧流走会话/策略/ACK 链（loopback 代源；
    // 旧 skeleton dry-run 诊断面保留——判据走通道，console 行只作诊断，
    // 雷册 §A145 口径）。**探针核**独立：合成帧的低电帽/预充票只作活证，
    // 不落常驻核心态（真态从零起，杜绝假帽长期压频）。——
    let mut probe = PowerCore::new(PolicyParams::default_sim());
    let (mut applied, mut rejected, mut acks) = (0u32, 0u32, 0u32);
    let mut wire = [0u8; WIRE_CAP];
    let wire_len = synth_wire(&mut wire);
    for &b in &wire[..wire_len] {
        match probe.push_byte(b) {
            CoreEvent::Idle => {}
            CoreEvent::Applied { dev, seq, verdict: _ } => {
                applied += 1;
                let mut ack = [0u8; berry_pwproto::ACK_LEN];
                if berry_pwproto::encode_ack(&mut ack, dev, seq, berry_pwproto::ST_OK).is_some() {
                    acks += 1;
                }
            }
            CoreEvent::Rejected { .. } => rejected += 1,
        }
    }

    // 探针结束后才建生产核。首次读取失败不注入合成窗账，也不把缺数当空闲。
    let mut core = PowerCore::new(PolicyParams::default_sim());
    let have_util = read_util(&mut core);
    let mut samples = SampleWindow::default();
    samples.observe(have_util, now());
    let util_src = if have_util { 'k' } else { '?' };
    line.reset();
    let _ = write!(
        line,
        "berry-power: boot applied={} rejected={} acks={} util={}@{}\n",
        applied,
        rejected,
        acks,
        core.util.max_est(),
        util_src
    );
    if !quiet || !have_util || rejected != 0 || applied != 4 || acks != 4 {
        line.flush(console);
    }

    // —— 起机自检③：policy4 四动作首提交（①placement/③weight/④EPP 经
    // 0x83 COMMIT 表条目三字段一次整表提交；②频率 = PM 域自家裁决，
    // 无 0x83 载体）。STATUS（op=2）gen 对账 → COMMIT（op=1）→ STATUS
    // 回读 gen echo ——
    let first = core.action_hints();
    let mut last_hint = have_util.then_some((first.placement, first.weight_delta, first.epp_flags));
    let mut commit_seq_ok = 0u32;
    let mut gen_echo = submit_policy4(&mut line, console, auth, have_util.then_some(&first), quiet);
    // Acknowledge only the live software arbiter: real kernel sample and
    // policy status. Synthetic frames alone never prove a battery or sensor.
    if nh >= 2 && (watch || &blob[..nb] == b"bin/berry-power\0--boot-ack\0") {
        let ok = (!watch || frame_rx != 0) && have_util && gen_echo.is_ok()
            && applied == 4 && rejected == 0 && acks == 4;
        let _ = berry_channel_send(hs[1], &u8::from(ok), 1, core::ptr::null(), 0);
        let _ = berry_sys::berry_handle_close(hs[1]);
    }

    // —— 常驻事件循环 ——
    let mut tick: u32 = 0;
    let quiet_until = now() + BOOT_QUIET_NS;
    let mut next_commit_ok = quiet_until; // 静默窗 + ≥1s 重提交节流
    let mut commits = PowerCommits::default();
    let poll_policy = AdaptivePollPolicy::new(if watch {
        PowerFormTier::MicroWatch
    } else {
        PowerFormTier::MainsServer
    });
    let mut parked = None;
    let mut off_waits = 0u32;
    let mut idle_ticks: u32 = 0;
    loop {
        // 每拍重置权威字段 presence 位；上一拍安全值只存于 committer，
        // 不能把停报源误当本拍新鲜值续写。
        pressure_inputs = PressureInputs::empty();
        // Preserve the established sampling order for non-Watch probes.
        // Watch must consume a queued OFF before it starts a util sample.
        let prior = (!watch).then(|| (read_util(&mut core), now()));
        #[cfg(feature = "frame-probe")]
        let previous_rejects = feedback.counts().1;
        core.jank_misses = feedback.drain(
            frame_rx,
            |rx, bytes, handles| {
                let mut nb = bytes.len();
                let mut nh = handles.len();
                let status = berry_channel_recv(rx, bytes.as_mut_ptr(), &mut nb, handles.as_mut_ptr(), &mut nh);
                (status == 0).then_some((nb, nh))
            },
            |h| { let _ = berry_sys::berry_handle_close(h); },
            now,
        );
        if feedback.screen_off() {
            if parked.is_none() {
                // Retire only votes owned by this authority. No stale floor
                // or cap should outlive an event-only period. Fail visibly
                // instead of acknowledging an unsuccessful withdrawal.
                let clear = commits.tick(auth, SampleState::Expired, &core.freq_plan(), now(),
                    |h, tier, khz| berry_power_cap_commit(h, tier, khz),
                    |h, floor| berry_power_uclamp_commit(h, floor));
                if clear.caps.iter().flatten().any(|&s| s != 0) || clear.floor.is_some_and(|s| s != 0) {
                    line.reset();
                    let _ = line.write_str("PWRT watch withdrawal failed\n");
                    line.flush(console);
                    berry_sys::berry_process_exit(1);
                }
                let since = now();
                parked = Some(since);
                off_waits = 0;
                line.reset();
                let _ = writeln!(line, "PWRT watch off at={since} tick={tick} votes=0");
                line.flush(console);
            }
            // Never add MAX to the clock. Even a spurious frame can only
            // trigger another drain, never a util read, vote or timed sleep.
            let deadline = poll_policy.wait_timeout_ns(feedback.screen_off(), false, false, 0);
            let mut observed = 0;
            off_waits = off_waits.saturating_add(1);
            if deadline != u64::MAX
                || berry_object_wait_one(frame_rx, SIGNAL_READABLE, deadline, &mut observed) != 0
            {
                line.reset();
                let _ = line.write_str("PWRT watch wait failed\n");
                line.flush(console);
                berry_sys::berry_process_exit(1);
            }
            continue;
        }
        if let Some(since) = parked.take() {
            let at = now();
            line.reset();
            let _ = writeln!(line, "PWRT watch on at={at} since={since} tick={tick} waits={off_waits}");
            line.flush(console);
            idle_ticks = 0;
        }
        let (complete, t) = prior.unwrap_or_else(|| (read_util(&mut core), now()));
        let sample = samples.observe(complete, t);
        // 设备源增量进入完整压力快照；缺失的内存/显示/唤醒/GPU/a11y 权威面
        // 保持 None，因此本片不会把不完整输入写成零压力。
        if let Some(level) = core.thermal_level {
            pressure_inputs.thermal_level = Some(level);
        }
        if let Some(batt) = core.last_batt {
            let _ = pressure_inputs.ingest_battery(&batt);
        }
        if let Some(result) = commit_pressure_if_complete(&mut pressure_committer, &pressure_inputs, auth) {
            use berry_power::PressureCommitResult::*;
            // Emit one diagnostic per transition, not one per sample. Never
            // convert a missing ACK into another write, or an extra timer.
            let failed = matches!(result, Held { .. } | Unconfirmed { .. } | Superseded { .. });
            if failed != pressure_fault {
                pressure_fault = failed;
                let state = match result {
                    Unconfirmed { .. } => "pending",
                    Superseded { .. } => "superseded",
                    Held { .. } => "held",
                    _ => "confirmed",
                };
                line.reset();
                let _ = writeln!(line, "PWRT pressure {state} confirmed_gen={}", pressure_committer.generation());
                line.flush(console);
            }
        }
        let plan_now = core.freq_plan();
        // ② 复用既有 STATUS 对自描述句柄的资格检查，不以 AI COMMIT
        //    结果为门（C0/C1 可读 STATUS、可写 PM）。不会借用别的句柄。
        let ready = complete && gen_echo.is_ok();
        let mut floor_status = None;
        let writes = commits.tick(
            // Expiry only withdraws previously accepted votes on the same
            // handle. The commit syscall checks MANAGE again on each write.
            if gen_echo.is_ok() || sample != SampleState::Fresh { auth } else { 0 },
            sample,
            &plan_now,
            t,
            |h, tier, khz| berry_power_cap_commit(h, tier, khz),
            |h, floor| {
                floor_status = feedback.commit_floor(floor, now, || berry_power_uclamp_commit(h, floor));
                let Some(status) = floor_status else {
                    // Fail the cache update, but never invent a kernel ACK.
                    #[cfg(feature = "frame-probe")]
                    {
                        let mut trace = Line::new();
                        let _ = writeln!(trace, "BFR PM skipped=stale stamp={}", feedback.last_stamp());
                        trace.flush(console);
                    }
                    return BERRY_ERR_TIMEDOUT;
                };
                #[cfg(feature = "frame-probe")]
                if feedback.last_stamp() != 0 {
                    // Observe the ACK before formatting or writing any trace.
                    // The util snapshot and the original rx are not commit times.
                    let at = now();
                    let (accepted, rejected, applied) = feedback.counts();
                    let mut trace = Line::new();
                    let _ = writeln!(trace, "BFR PM stamp={} at={} floor={} status={} fr={}/{}/{} rx={}",
                        feedback.last_stamp(), at, floor, status, accepted, rejected, applied,
                        feedback.received_at());
                    // The channel cap is per message. Two complete lines may
                    // exceed 256 bytes at long uptime; never truncate SAMPLE.
                    trace.flush(console);
                    trace.reset();
                    let stamp = feedback.last_stamp();
                    let receive_age = feedback.received_at().saturating_sub(stamp);
                    let age = at.saturating_sub(stamp);
                    let margin = TTL_NS.saturating_sub(age);
                    let _ = writeln!(trace,
                        "BFR SAMPLE stamp={} sample={} age_ns={} margin_ns={} rx_age_ns={} phase=commit",
                        stamp, at, age, margin, receive_age);
                    trace.flush(console);
                }
                status
            },
        );

        // Probe only: one line per boot, after the floor commit, even if
        // no packet was accepted and therefore no PM receipt was printed.
        #[cfg(feature = "frame-probe")]
        if let Some(reason) = feedback.take_first_reject() {
            let mut trace = Line::new();
            if let Some((stamp, at)) = feedback.take_expired_times() {
                let _ = writeln!(trace, "BFR REJECT first={} stamp={} at={} sample={}",
                    reason, stamp, at, t);
            } else {
                let _ = writeln!(trace, "BFR REJECT first={}", reason);
            }
            trace.flush(console);
        }
        #[cfg(feature = "frame-probe")]
        if previous_rejects <= 1 && feedback.counts().1 > 1 {
            // Even when there is no subsequent PM write, a second rejection
            // must invalidate this boot's single-retry evidence.
            let mut trace = Line::new();
            let _ = writeln!(trace, "BFR REJECT total={}", feedback.counts().1);
            trace.flush(console);
        }
        #[cfg(feature = "frame-probe")]
        if let Some((stamp, sample_ns)) = feedback.take_sampling_retry() {
            let age = sample_ns.saturating_sub(stamp);
            let margin = TTL_NS.saturating_sub(age);
            let mut trace = Line::new();
            let _ = writeln!(trace,
                "BFR SAMPLE RETRY retry=1 stamp={} sample={} age_ns={} margin_ns={} phase=guest-clock",
                stamp, sample_ns, age, margin);
            trace.flush(console);
        }

        // ③ 起机缺样本时的首次补交也遵守静默窗，未到期不靠加快轮询补交。
        let hints = core.action_hints();
        let key = (hints.placement, hints.weight_delta, hints.epp_flags);
        let hint_changed = ready && last_hint.is_some_and(|prev| prev != key);
        let needs_policy = match gen_echo {
            Ok(_) => last_hint != Some(key),
            // 自描述句柄终生不换。明确缺权不再调用，临时故障沿用原节流窗。
            Err(berry_sys::BERRY_ERR_BAD_HANDLE | berry_sys::BERRY_ERR_ACCESS_DENIED) => false,
            Err(_) => true,
        };
        if complete && needs_policy && t >= next_commit_ok {
            gen_echo = submit_policy4(&mut line, console, auth, Some(&hints), quiet);
            last_hint = Some(key);
            commit_seq_ok = commit_seq_ok.saturating_add(1);
            next_commit_ok = t + 1_000_000_000;
        }

        // ④ 心跳（首拍即打：起机链路活证；此后每 HEARTBEAT_EVERY 拍）
        if !quiet && tick % HEARTBEAT_EVERY == 0 {
            line.reset();
            let cap = core.caps.aggregate();
            let _ = write!(line, "PWRT tick n={} util={}", tick, core.util.max_est());
            match cap {
                Some(c) => {
                    let _ = write!(line, " cap={}@{}", c.cap_khz, c.src);
                }
                None => {
                    let _ = line.write_str(" cap=none");
                }
            }
            let _ = write!(
                line,
                " freq={}/{}/{}/{} dsu={} jank={} p4={} gn={} pcc={}/{} puc=",
                plan_now.clusters_khz[0],
                plan_now.clusters_khz[1],
                plan_now.clusters_khz[2],
                plan_now.clusters_khz[3],
                plan_now.dsu_khz,
                plan_now.jank_uclamp,
                commit_seq_ok,
                gen_echo.unwrap_or(0),
                writes.caps.iter().filter(|&&s| s == Some(0)).count(),
                writes.caps.iter().flatten().count()
            );
            let _ = match floor_status {
                Some(status) => write!(line, "{}", status),
                None => line.write_str("skip"),
            };
            let _ = write!(line, " sample={:?}", sample);
            if frame_rx != 0 {
                let (accepted, rejected, applied) = feedback.counts();
                let _ = write!(line, " fr={}/{}/{}", accepted, rejected, applied);
            }
            let _ = line.write_str("\n");
            line.flush(console);
        }
        tick = tick.wrapping_add(1);

        // ⑤ 自适应轮询睡：按 util 负载与 hint 变动逐级退避（50ms → 200ms → 1000ms），
        // 绝对 deadline = now() + wait_ns（时钟失败按链断处理——simbattery 同律）。
        let active_load = sample == SampleState::Fresh
            && (core.util.max_est() >= 100 || hint_changed || core.jank_misses != 0);
        let low_batt = core
            .last_batt
            .map_or(false, |b| b.capacity_pct <= core.policy.lowbatt_cap_pct)
            || matches!(core.caps.aggregate(), Some(c) if c.src == CAP_SRC_LOWBATT);
        // There is no scheduler load event on this channel. Keep a bounded
        // sample interval only while awake; the OFF arm above never gets here.
        let wait_ns = poll_policy
            .next_poll_interval_ns(feedback.screen_off(), active_load, low_batt, idle_ticks)
            .unwrap_or(1_000_000_000);
        if active_load {
            idle_ticks = 0;
        } else {
            idle_ticks = idle_ticks.saturating_add(1);
        }
        // 仅等帧端点：wait_many 即使只有一项也会挂 WAIT_ANY，其他通道
        // 可读也会把 PM 唤醒重验。单对象等待保留相同的绝对期限与退避。
        // 超时是正常返面；其余错误回退纯睡防热旋。无通道时仍纯睡。
        if frame_rx != 0 {
            let mut observed = 0;
            let status = berry_object_wait_one(frame_rx, SIGNAL_READABLE, now() + wait_ns, &mut observed);
            if status != 0 && status != BERRY_ERR_TIMEDOUT {
                berry_thread_sleep(now() + wait_ns);
            }
        } else {
            berry_thread_sleep(now() + wait_ns);
        }
    }
}

/// 合成帧源：三设备各一帧（健康电池 → 深亏电电池 → 热档 → modem 尾能），
/// seq 递进——会话机/策略面 loopback 自检。帧编进调用方缓冲，返回字节长
/// （帧帽 160B × 4 ≤ [`WIRE_CAP`]）。
fn synth_wire(out: &mut [u8]) -> usize {
    let batt = |pct: u8| berry_pwproto::BatterySnapshot {
        present: 1,
        ac_online: 1,
        status: 2,
        health: 3,
        capacity_pct: pct,
        voltage_mv: 3990,
        temp_mc: 28_500,
        current_now_ua: 412_000,
        current_avg_ua: 395_000,
        charge_full_uah: 4_800_000,
        charge_counter_uah: 3_696_000,
        cycle_count: 143,
        timestamp_ns: 42,
        measured: 1,
    };
    let thermal = berry_pwproto::ThermalSnapshot {
        sensor_count: 1,
        sensors: [berry_pwproto::ThermalSensor {
            kind: berry_pwproto::THERMAL_KIND_REAL,
            temp_mc: 31_200,
            trip_count: 0,
            trips: [berry_pwproto::ThermalTrip { level: 0, threshold_mc: 0, clr_mc: 0 };
                berry_pwproto::THERMAL_TRIPS_MAX],
        }; berry_pwproto::THERMAL_SENSORS_MAX],
        level_hint: 1,
    };
    let modem = berry_pwproto::ModemSnapshot {
        rrc_state: 5,
        tail_ms: 8_000,
        signal_tier: 2,
        in_maint_window: 0,
    };

    let mut scratch = [0u8; 160];
    let mut off = 0usize;
    let mut seq = 0u16;
    seq += 1;
    let n = berry_pwproto::encode_battery(&mut scratch, seq, &batt(77), 0);
    put(out, &mut off, &scratch, n);
    seq += 1;
    // 深亏电：低电帽 + 预充票双触发（策略面活证）
    let n = berry_pwproto::encode_battery(&mut scratch, seq, &batt(8), 0);
    put(out, &mut off, &scratch, n);
    seq += 1;
    let n = berry_pwproto::encode_thermal(&mut scratch, seq, &thermal, 1);
    put(out, &mut off, &scratch, n);
    seq += 1;
    let n = berry_pwproto::encode_modem(&mut scratch, seq, &modem, 0);
    put(out, &mut off, &scratch, n);
    off
}

/// 一帧入流（编码 None = 构造性非法——合成源常量全合法，防御面丢弃）。
fn put(out: &mut [u8], off: &mut usize, scratch: &[u8], n: Option<usize>) {
    if let Some(n) = n {
        if *off + n <= out.len() {
            out[*off..*off + n].copy_from_slice(&scratch[..n]);
            *off += n;
        }
    }
}

/// EPP flags 的诊断字母（eff=效率覆盖 / perf=性能覆盖 / none=无意见）。
fn epp_str(flags: u8) -> &'static str {
    if flags & POLICY_EPP_HAS == 0 {
        "none"
    } else if flags & POLICY_EPP_VAL != 0 {
        "perf"
    } else {
        "eff"
    }
}

/// STATUS → COMMIT → STATUS。`Err` 保留 STATUS 错码供资格判定与恢复；
/// COMMIT 受 AI 门限制，失败与否不决定 PM 资格。没有真实样本只验资格。
fn submit_policy4(
    line: &mut Line,
    console: Handle,
    auth: Handle,
    hints: Option<&berry_power::ActionHints>,
    quiet: bool,
) -> Result<u32, berry_sys::Status> {
    let mut packed: u64 = 0;
    let mut key: u64 = 0;
    let st = if auth == 0 {
        berry_sys::BERRY_ERR_BAD_HANDLE
    } else {
        berry_policy_status(auth, &mut packed, &mut key)
    };
    if st != 0 {
        line.reset();
        let _ = writeln!(line, "berry-power: policy4 skipped st={} auth={}", st, auth);
        line.flush(console);
        return Err(st);
    }
    let Some(hints) = hints else { return Ok(packed as u32) };
    let gen = (packed & 0xFFFF_FFFF) + 1;
    let entry = PolicyEntry {
        key,
        placement: hints.placement,
        weight: hints.weight_delta,
        epp_flags: hints.epp_flags,
        ..Default::default()
    };
    let bd = berry_policy_bind(auth, POLICY_OP_COMMIT, &entry, 1, gen, 0);
    let mut echo_packed: u64 = 0;
    let mut echo_key: u64 = 0;
    let echo = berry_policy_status(auth, &mut echo_packed, &mut echo_key);
    let gen_echo = if echo == 0 { (echo_packed & 0xFFFF_FFFF) as u32 } else { 0 };
    line.reset();
    let _ = write!(
        line,
        "berry-power: policy4 place={} freq={}khz(pm) wd={} epp={} key={} st={} bd={} gn={} auth={}\n",
        hints.placement,
        hints.freq_req_khz,
        hints.weight_delta,
        epp_str(hints.epp_flags),
        key,
        st,
        bd,
        gen_echo,
        auth
    );
    // C0/C1 platforms intentionally expose read-only policy status. In quiet
    // mode do not interrupt the first prompt for that expected outcome; a
    // missing capability fails STATUS too, so it still produces a diagnostic.
    let read_only = echo == 0 && bd == berry_sys::BERRY_ERR_ACCESS_DENIED;
    if !quiet || (!read_only && (bd != 0 || echo != 0)) {
        line.flush(console);
    }
    if echo == 0 { Ok(gen_echo) } else { Err(echo) }
}

/// 完整压力快照才触发 op=8；写成功后同拍读取 op=10 回执并核代。
/// `None` 表示字段缺席或无授权，本函数不产生任何 syscall 写入。
fn commit_pressure_if_complete(
    committer: &mut PressureCommitter,
    inputs: &PressureInputs,
    auth: Handle,
) -> Option<berry_power::PressureCommitResult> {
    if auth == 0 || !inputs.is_complete() {
        return None;
    }
    Some(committer.commit(
        inputs,
        |abi| berry_pressure_commit(auth, abi),
        |receipt| berry_tier_receipt_read(auth, receipt),
    ))
}

/// 0x40 成功返回实写槽数；不接受半份或失败快照，保留上次真实读数。
fn read_util(core: &mut PowerCore) -> bool {
    let mut snap = [0u32; UTIL_NR_CPU];
    if berry_sched_util_snapshot(snap.as_mut_ptr(), snap.len()) != UTIL_NR_CPU as i32 {
        return false;
    }
    core.ingest_util_snapshot_direct(&snap);
    true
}

/// 诊断行缓冲（整行一条 channel 消息——console 单写者拼行契约；
/// `core::fmt::Write` 实现供 `write!` 直写，零分配）。
struct Line {
    buf: [u8; LINE_CAP],
    len: usize,
}

impl Line {
    const fn new() -> Self {
        Line { buf: [0u8; LINE_CAP], len: 0 }
    }

    fn reset(&mut self) {
        self.len = 0;
    }

    fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    /// 整行一条消息发送（EBUSY 自旋 + yield——hello 契约：启动饱和窗口
    /// 内自旋者由轮转兜底必达；其余错码自陷 = 链断 loud）。
    fn flush(&self, console: Handle) {
        let bytes = self.as_bytes();
        loop {
            let s = berry_channel_send(
                console,
                bytes.as_ptr(),
                bytes.len(),
                core::ptr::null(),
                0,
            );
            if s == 0 {
                return;
            }
            if s != BERRY_ERR_BUSY {
                trap();
            }
            berry_thread_yield();
        }
    }
}

impl core::fmt::Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let b = s.as_bytes();
        if self.len + b.len() > LINE_CAP {
            return Err(core::fmt::Error);
        }
        self.buf[self.len..self.len + b.len()].copy_from_slice(b);
        self.len += b.len();
        Ok(())
    }
}

/// now = clock_read（失败自陷——时钟链不在容错面，simbattery 同律）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        trap();
    }
    t
}

/// 无 console 形态的睡死（10s 滚动绝对 deadline——libc `park` 同义）。
fn park_forever() -> ! {
    loop {
        berry_thread_sleep(now() + 10_000_000_000);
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

/// musl 链的 mem* 自备（berry-ld 剥 `-lc`——musl 目标的 core 预编期望
/// libc 提供 memcpy/memmove/memset/memcmp，本 bin 零 libc 依赖故自定义；
/// `none` 目标由 compiler_builtins 供，cfg 隔开不重复）。
///
/// 实现用 **volatile 逐字节**：普通字节循环会被 LLVM 识别成 memcpy 调用
/// 而自递归；volatile 读写阻断该识别。本 bin 的 mem 用量小（env 块 64B/
/// 帧 ~400B/诊断行 192B），逐字节足够。
#[cfg(target_env = "musl")]
mod mem_shim {
    #[no_mangle]
    pub unsafe extern "C" fn memcpy(dest: *mut u8, src: *const u8, n: usize) -> *mut u8 {
        let mut i = 0;
        while i < n {
            core::ptr::write_volatile(dest.add(i), core::ptr::read_volatile(src.add(i)));
            i += 1;
        }
        dest
    }

    #[no_mangle]
    pub unsafe extern "C" fn memmove(dest: *mut u8, src: *const u8, n: usize) -> *mut u8 {
        if (dest as usize) <= (src as usize) || (dest as usize) >= (src as usize) + n {
            return memcpy(dest, src, n); // 无重叠（或 dest 安全在后）正向拷
        }
        let mut i = n;
        while i > 0 {
            i -= 1;
            core::ptr::write_volatile(dest.add(i), core::ptr::read_volatile(src.add(i)));
        }
        dest
    }

    #[no_mangle]
    pub unsafe extern "C" fn memset(dest: *mut u8, c: i32, n: usize) -> *mut u8 {
        let mut i = 0;
        while i < n {
            core::ptr::write_volatile(dest.add(i), c as u8);
            i += 1;
        }
        dest
    }

    // LLVM lowers slice equality (the optional --quiet argv) to bcmp on musl.
    // Both contracts use zero for equality. Reuse the volatile implementation.
    #[no_mangle]
    pub unsafe extern "C" fn bcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
        memcmp(a, b, n)
    }

    #[no_mangle]
    pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
        let mut i = 0;
        while i < n {
            let (x, y) = (core::ptr::read_volatile(a.add(i)), core::ptr::read_volatile(b.add(i)));
            if x != y {
                return x as i32 - y as i32;
            }
            i += 1;
        }
        0
    }
}
