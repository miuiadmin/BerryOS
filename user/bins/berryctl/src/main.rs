//! C-3 段②：berryctl v0——系统控制/查询 CLI 雏形（shell设计 §2 开发
//! 梯队；AI 友好面 `--json` 自 trace 起逐件落地〔环读口刀 day-one 首件
//! ——schema add-only〕）。
//!
//! 四 RPC 子命令 → psproto 三 op（严格串行 RPC，ps bin 同链拓扑：svcmgr
//! 预建查询对，本进程持 ps_b——env 块 gift[2]，libc `gift2_h()`）：
//! - `ver`：`ver <串>`（svcmgr 编译期版本标识）；
//! - `ps`：拉起账本全表，行面与 ps bin 同（`{name} alive|exited(c)|spawnfail`）；
//! - `mem`：`mem vmos=<n> bytes=<t>`（svcmgr 经既有 vmo_get_size 计数
//!   自己可见的 VMO——内核遥测读 syscall 不新增）。
//! - `power`（桌面UX刀D）：**非 RPC 面**早分支——内核 `power_off`（0x88，
//!   PSCI SYSTEM_OFF 经 HVC）直调；成功 = 整机退出不归（无 gift 拓扑
//!   （bsh 手跑档）亦可调）；失败 stderr 一行 + exit 1（无 PSCI 机器
//!   诚实降级——宿主工具栏 OFF 仍是唯一关机路）。
//! - `trace`（环读口刀）：**非 RPC 面**早分支（power 先例位）——内核
//!   0x84 op=7 双族环快照 V2 直调（16 核全域；`--v1` 钉旧 2 环 ABI
//!   冻结面，内核不识 op=7 时自动回退 V1）：默认人读两行
//!   （switches/wakes——total/drop/per-cpu/kind/reason/src/延迟三分位）
//!   ＋`--json`（纯净 stdout 单对象、诊断 stderr——shell设计 §3 铁律
//!   首件）；降级段行内 degraded 标记（TCG 降级频度观测仪器——
//!   powertop/trace 梯队首块）。不进 smoke boot 序列（零标记面）。
//! - `powertop`（槽表读口刀）：**非 RPC 面**早分支（trace 先例位）——内核
//!   0x84 op=3 WakeSrc 槽表纯镜像直调（berry_sys 薄包装第四件）。「谁在
//!   挡住深睡」v1 判据＝频度×浪费率×源排行：默认单快照累计形（wakes
//!   降序源排行＋no_waiter/irq_count 浪费率锚＋安静时长＋ack 延迟单点
//!   代理诚实降档）；`-d <ms>` 差分形（`berry_thread_sleep` 真睡两帧逐
//!   槽饱和差分——区间 Δwakes/Δt 频度，头 now_vct 差自证区间锚；测量
//!   自身 sleep 超时醒＝TIMER +1 如实注记）；`--json`（day-one 第二件：
//!   mode 条件域两层、raw 单调计数＋因子出口、率/排名/合成指数归人读
//!   形——shell设计 §3 铁律）。不进 smoke boot 序列（零标记面）。
//! - `stats`（CP-14 消费面首件）：**非 RPC 面**早分支（trace 先例位）——
//!   内核 0x64 `process_stats` 直调（self_proc_h 自描述对——本进程
//!   MANAGE 出生权）。默认人读单行；`--json` 纯净 stdout 单对象
//!   （schema add-only）。不进 smoke boot 序列（零标记面）。
//!
//! 失败面（无 gift / RPC 帽尽 / 畸形应答 / 未知子命令）stderr 一行诊断
//! + exit 1——标记缺失 = smoke FAIL 兜底（链断 loud）。v0 边界：bsh
//! `run` 拉起档无 ps_b gift（gift 机制是 spawn 侧的）——「no svcmgr
//! gift」退 1 是诚实降级，服务发现式拉起留 v2。

use std::process::exit;

use berry_libc::io::{app_cli_h, gift2_h, self_proc_h};
use berry_guiproto::tree_query as tq;
use tq::swipe::{self, Direction, Status as SwipeStatus, Swipe};
use berry_svcctl as svcctl;
use berry_psproto::{
    encode_request_op, parse_mem_reply, parse_reply, parse_ver_reply, OP_MEM, OP_PS_LIST, OP_VER,
    STATE_ALIVE, STATE_EXITED,
};
use berry_sys::{
    berry_caps_read, berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_object_wait_one, berry_process_stats, berry_telemetry_rings_snapshot_v2,
    berry_tier_receipt, Handle, HardwareCaps, ProcessStatsV1, TierReceipt, BERRY_ERR_AGAIN,
    BERRY_ERR_BUSY, CLOCK_MONOTONIC, SIGNAL_READABLE, SIGNAL_WRITABLE, TELEMETRY_RINGS_V2_MAX,
};

#[cfg(all(target_arch = "aarch64", target_env = "musl"))]
mod arm64reload;

// 链接种子（stdhello 同款）：无引用则 berry-libc crt0（含 `_start`）不进
// 链接；`#[used]` 防死码消除。
#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

/// RPC 全帽（发 + 收各一）：30s——svcmgr 单线程顺序走到自验才服务本请求
/// （慢而活着不误杀，ps 同档；真挂死交帽尽 loud）。
const RPC_CAP_NS: u64 = 30 * 1_000_000_000;

/// now = clock_read（失败按 0 → deadline 0 = 立即超时，活证死路 loud）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        return 0;
    }
    t
}

// Run in the newly spawned berryctl process, not in the launcher. Do not
// allocate, print, or read the clock inside the measured interval. Include an
// invalid channel with a real user buffer to exercise pointer redaction.
fn syscall_dump(n: usize) {
    use berry_sys::{berry_syscall_trace_enable as enable, berry_syscall_trace_read as read};
    use berry_telface::syscall_trace::*;
    let auth = self_proc_h();
    let gift = gift2_h();
    let pre = read(auth, std::ptr::null_mut(), 0);
    let status = enable(auth, gift, n);
    if status != 0 {
        eprintln!("berryctl: denied enable={status} read={pre}");
        exit(1);
    }
    for i in 0..n {
        let k = i as u64 + 1;
        match i % 6 {
            0 => berry_sys::berry_timer_set(k, k + 2, 0),
            1 => berry_channel_send(0, b"private-probe".as_ptr(), 13, std::ptr::null(), 0),
            2 => berry_sys::berry_thread_yield(),
            3 => berry_sys::berry_vmo_commit(0, k * 4096, 4096),
            4 => berry_handle_close(0),
            _ => berry_sys::berry_thread_sleep(k),
        };
    }
    let count = read(auth, std::ptr::null_mut(), 0);
    let mut buf = [0u8; SyscallTraceRing::<SYSCALL_TRACE_CAPACITY>::receipt_len()];
    let need = SYSCALL_TRACE_RECEIPT_HDR + n.min(SYSCALL_TRACE_CAPACITY) * SYSCALL_TRACE_RECORD_SIZE;
    if pre != berry_sys::BERRY_ERR_ACCESS_DENIED || count != n.min(SYSCALL_TRACE_CAPACITY) as i32
        || enable(auth, gift, n) != berry_sys::BERRY_ERR_ACCESS_DENIED
        || read(auth, buf.as_mut_ptr(), need - 1) != berry_sys::BERRY_ERR_INVALID_ARG
        || read(auth, buf.as_mut_ptr(), need) != need as i32
    {
        eprintln!("berryctl: invalid dump, count={count}");
        exit(1);
    }
    // Only transport hex: tools/berry invokes the existing #393 parser once
    // on the reconstructed complete frame, not a second guest-side decoder.
    const HEX: &[u8] = b"0123456789abcdef";
    let mut line = [0; 2 * SYSCALL_TRACE_RECORD_SIZE];
    for (idx, chunk) in buf[..need].chunks_exact(SYSCALL_TRACE_RECORD_SIZE).enumerate() {
        for (pair, &byte) in line.chunks_exact_mut(2).zip(chunk) {
            pair[0] = HEX[(byte >> 4) as usize];
            pair[1] = HEX[(byte & 15) as usize];
        }
        println!("BTRC {idx} {}", std::str::from_utf8(&line).unwrap());
    }
    println!("BTRC end calls={n} retained={count} bytes={need}");
}

// ---- `trace` 子命令（环读口刀雏形——U1-U3）----
//
// 快照布局（内核 0x84 op=7 V2 契约；V1 回退走 op=2——头/段解析经
// berry-sys re-export 的 telface 编解码纯函数单源）：32B 头 + 每环 24B
// 段描述符 + 变长载荷（V2 CPU 序段序 switch c0→c15→wake c0→c15、
// 段内旧→新；V1 只导 c0/c1）。条目按 telface host 钉板偏移 LE 手解
//（SwitchRec 24B：vct@0/prev@8/next@12/kind@16/idle_next@17；
// WakeRec 32B：vct@0/since_vct@8/wait_obj@16/task_id@24/reason@28/
// source@29）。
//
// 观测职能（本刀最大风险「TCG 高切换流下降级频度」的实跑仪器）：
// 降级段（total>0 ∧ count==0）行内 degraded 标记；丢包 = 每环
// total − min(total, ring_len)（轮转淘汰派生，零热路径成本）。

// 条目解码小件、单段聚合（SegAgg）与分位（percentile_ns）在 lib（src/lib.rs——宿主单测腿）。

fn trace_cmd(json: bool, force_v1: bool) {
    use berry_sys::RING_FAMILY_SWITCH;
    use berryctl::{percentile_ns, SegAgg};

    // 满载 58144B（V2 全域 16 核）；V1 回退路径只写实数，truncate 后按段
    // 自描述走读——同一解析具零分叉。
    let mut buf = vec![0u8; TELEMETRY_RINGS_V2_MAX];
    // 默认走 V2（op=7——16 核全域）；内核不识（-ENOTSUP）则回退 V1
    //（op=2——2 环 ABI 冻结面）。`--v1` 显式钉旧面（对照/旧内核靴）。
    let st = if force_v1 {
        berry_sys::berry_telemetry_rings_snapshot(buf.as_mut_ptr(), buf.len())
    } else {
        let s = berry_telemetry_rings_snapshot_v2(buf.as_mut_ptr(), buf.len());
        if s == -95 {
            berry_sys::berry_telemetry_rings_snapshot(buf.as_mut_ptr(), buf.len())
        } else {
            s
        }
    };
    if st < 0 {
        eprintln!("berryctl: trace err {}", st);
        exit(1);
    }
    // 走读在 lib（rings_parse）：头放不下、或某族的记录比 v1 前缀域还窄 = 一行诊断退 1。
    // 此前条目按写死的 24B/32B 步进、不看段自述的 rec_size——记录窄了越界 panic，记录宽了
    // 读错字段；powertop 与 ps --json 早有几何门，这里补齐。
    let snap = match berryctl::rings_parse(&buf[..st as usize]) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("berryctl: {}", e.line());
            exit(1);
        }
    };
    let hdr = snap.hdr;
    let aggs = snap.aggs;

    if json {
        // --json（shell设计 §3 铁律首件）：纯净 stdout 单对象；字段保守
        // 最小两层（schema add-only——首件即锚）；族内聚合域按 family
        // 可缺席（switch→kinds；wake→reasons/src_top/latency_ns）。
        let mut out = String::with_capacity(512);
        out.push_str("{\"version\":");
        out.push_str(&hdr.version.to_string());
        out.push_str(",\"cntfrq\":");
        out.push_str(&hdr.cntfrq.to_string());
        out.push_str(",\"ring_len\":");
        out.push_str(&hdr.ring_len.to_string());
        out.push_str(",\"ring_cpus\":");
        out.push_str(&hdr.ring_cpus.to_string());
        out.push_str(",\"segments\":[");
        for (i, a) in aggs.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            let s = &a.seg;
            out.push_str("{\"family\":");
            out.push_str(&s.family.to_string());
            out.push_str(",\"cpu\":");
            out.push_str(&s.cpu.to_string());
            out.push_str(",\"total\":");
            out.push_str(&s.total.to_string());
            out.push_str(",\"count\":");
            out.push_str(&s.count.to_string());
            out.push_str(",\"rec_size\":");
            out.push_str(&s.rec_size.to_string());
            if s.family == RING_FAMILY_SWITCH {
                out.push_str(",\"kinds\":[");
                for (j, k) in a.kinds.iter().enumerate() {
                    if j > 0 {
                        out.push(',');
                    }
                    out.push_str(&k.to_string());
                }
                out.push(']');
            } else if s.count > 0 {
                out.push_str(",\"reasons\":[");
                for (j, r) in a.reasons.iter().enumerate() {
                    if j > 0 {
                        out.push(',');
                    }
                    out.push_str(&r.to_string());
                }
                out.push(']');
                if let Some((src, c)) = a.srcs.iter().max_by_key(|(_, c)| *c) {
                    out.push_str(",\"src_top\":{\"src\":");
                    out.push_str(&src.to_string());
                    out.push_str(",\"n\":");
                    out.push_str(&c.to_string());
                    out.push('}');
                }
                out.push_str(",\"latency_ns\":{");
                let mut first = true;
                for (name, num, den) in [("p50", 1u64, 2u64), ("p90", 9, 10), ("p99", 99, 100)] {
                    if let Some(v) = percentile_ns(&a.lat, num, den, hdr.cntfrq) {
                        if !first {
                            out.push(',');
                        }
                        first = false;
                        out.push_str("\"");
                        out.push_str(name);
                        out.push_str("\":");
                        out.push_str(&v.to_string());
                    }
                }
                out.push('}');
            }
            out.push('}');
        }
        out.push_str("]}");
        println!("{}", out);
        return;
    }

    // 默认人读形：单行紧凑键值两行（bsh uname/uptime 惯例族）。
    for family in [berry_sys::RING_FAMILY_SWITCH, berry_sys::RING_FAMILY_WAKE] {
        let fam_segs: Vec<&SegAgg> = aggs.iter().filter(|a| a.seg.family == family).collect();
        let total: u64 = fam_segs.iter().map(|a| a.seg.total).sum();
        // 丢包派生：每环 total − min(total, ring_len)（轮转淘汰数）。
        let drop: u64 = fam_segs
            .iter()
            .map(|a| a.seg.total.saturating_sub(a.seg.total.min(hdr.ring_len)))
            .sum();
        let mut line = String::with_capacity(96);
        if family == berry_sys::RING_FAMILY_SWITCH {
            line.push_str("switches");
        } else {
            line.push_str("wakes");
        }
        line.push_str(" total=");
        line.push_str(&total.to_string());
        line.push_str(" drop=");
        line.push_str(&drop.to_string());
        for a in &fam_segs {
            line.push_str(&format!(" c{}=", a.seg.cpu));
            if a.seg.count == 0 && a.seg.total > 0 {
                line.push_str("degraded"); // 读窗不稳诚实弃段（观测仪器职能）
            } else {
                line.push_str(&a.seg.count.to_string());
            }
        }
        if family == berry_sys::RING_FAMILY_SWITCH {
            line.push_str(&format!(
                " kinds Y={} P={} E={} B={}",
                fam_segs.iter().map(|a| a.kinds[0]).sum::<u64>(),
                fam_segs.iter().map(|a| a.kinds[1]).sum::<u64>(),
                fam_segs.iter().map(|a| a.kinds[2]).sum::<u64>(),
                fam_segs.iter().map(|a| a.kinds[3]).sum::<u64>()
            ));
        } else {
            line.push_str(&format!(
                " reasons S={} T={}",
                fam_segs.iter().map(|a| a.reasons[0]).sum::<u64>(),
                fam_segs.iter().map(|a| a.reasons[1]).sum::<u64>()
            ));
            // top source（并列取首见——确定性）。
            let mut all_srcs: Vec<(u8, u64)> = Vec::new();
            for a in &fam_segs {
                for (s, c) in &a.srcs {
                    match all_srcs.iter_mut().find(|(x, _)| x == s) {
                        Some((_, n)) => *n += c,
                        None => all_srcs.push((*s, *c)),
                    }
                }
            }
            if let Some((src, c)) = all_srcs.iter().max_by_key(|(_, c)| *c) {
                // wsrc=（非 src=）：与标记「ROOTFS ok src=」互非子串（canon
                // 机查裁决——新固定文案 vs 91 标记两两互非子串纪律）。
                line.push_str(&format!(" wsrc={}(n={})", src, c));
            }
            // 延迟三分位（跨段合并样本；ns = (vct−since_vct)×1e9/cntfrq
            //——BENCHWAKE 同数学用户态化）。
            let mut lat: Vec<u64> = fam_segs.iter().flat_map(|a| a.lat.iter().copied()).collect();
            lat.sort_unstable();
            for (name, num, den) in [("p50", 1u64, 2u64), ("p90", 9, 10), ("p99", 99, 100)] {
                if let Some(v) = percentile_ns(&lat, num, den, hdr.cntfrq) {
                    line.push_str(&format!(" {}={}ns", name, v));
                }
            }
        }
        println!("{}", line);
    }
}

// ---- `powertop` 子命令（槽表读口刀雏形——「谁在挡住深睡」观测面）----
//
// 取数 = 内核 0x84 op=3 WakeSrc 槽表全表纯镜像（40B 头 WsrcHdrV1＋
// 128×64B 行 WakeSrcRecV1，行号即源值；头/行解码经 berry-sys re-export
// 的 telface 纯函数单源，条目步进按头 rec_size 自述走读——条目偏移手解
// 不在本面）。活动槽谓词 = wakes>0||irq>0||no_waiter>0（user.rs 计数族
// 判例；first_ts≠MAX 禁用——漏 merge_hal 三槽与 PWRKEY 恰是要观测的无主
// 到达面）。
//
// v1 判据（谱裁决 9——频度×浪费率×源排行）：「深睡」v1 语义 = idle 深
// park 长驻留的打断（TCG 无 PSCI suspend/无 C-state/无 PMU——非 Linux
// 同名面）；频度主判据 = 区间 Δwakes/Δt（差分形；单快照形出 raw 累计
// 与源排行）；浪费率 = no_waiter/irq_count 到达锚 [0,1]（分母裁 irq_count
// 非 wakes——wakes 是广播乘数〔一次广播可醒任意多任务〕nw/wakes 无界
// 不可比；v1 真数面仅 UART_RX 良性竞态＋POWER_KEY 结构性无主两槽，TIMER
// 类浪费走环侧 WakeRec.reason==TIMEOUT 占比代理归 trace 面不复制）；排
// 行 = Δwakes 降序（单快照 wakes 降序）并列 irq 降序再并列 src 升序。
// 安静时长（now_vct−last_ts）与 ack 延迟（last_ts−last_ack_ts）= 展示
// 辅助单点代理（跨字段错位诚实降档「-」）。
//
// 差分 = berry_thread_sleep 真睡两帧（测量任务真睡让核 park、窗内醒源
// 直接归因＝powertop 本义；禁 clock 忙等——自抬 TIMER 到达计数污染被测
// 面）；区间分母 = 两帧头 now_vct 差自证（命令行标称值仅作睡眠 pacing
// 不作分母）；差分行集 = 两帧活动槽并集；测量自身贡献如实注记（本命令
// sleep 超时醒＝TIMER dw 含 +1 诚实可解释）。

/// `-d <ms>` 上帽（30s——RPC_CAP_NS 30s 判例；宿主等不起更长的诊断窗）。
const POWERTOP_D_CAP_MS: u64 = 30_000;

/// 源值→短名（本文件本地 8 槽表：0x01-0x06 on_wake 真源＋0x07 PWRKEY
/// 到达源＋0x7F UNKNOWN——名字映射归消费方公约，内核只出值；表外源
/// hex 兜底）。KBOOT=KERNEL_BOOT/UART=UART_RX/RESCHED·TLB=SGI×2。
fn wsrc_short_name(src: u8) -> Option<&'static str> {
    match src {
        0x01 => Some("KBOOT"),
        0x02 => Some("TIMER"),
        0x03 => Some("UART"),
        0x04 => Some("RESCHED"),
        0x05 => Some("TLB"),
        0x06 => Some("IPC"),
        0x07 => Some("PWRKEY"),
        0x7F => Some("UNK"),
        _ => None,
    }
}

/// vct→ms 换算（消费方派生；cntfrq==0 防御归 0——内核契约恒 >0）。
fn vct_ms(v: u64, cntfrq: u64) -> u64 {
    if cntfrq == 0 {
        return 0;
    }
    ((v as u128) * 1000 / cntfrq as u128).min(u64::MAX as u128) as u64
}

/// 一帧快照：头＋行区（下标即源值；行数 = min(头 slots, 实写余量整行数)）。
struct WsrcSnap {
    hdr: berry_sys::WsrcHdrV1,
    rows: Vec<berry_sys::WakeSrcRecV1>,
}

/// 单帧取数（trace 先例同形：st<0 / n<40 → stderr 一行 + exit 1）。行区
/// 自描述走读：起点 = 头 hdr_bytes、步进 = 头 rec_size（跨版本走读锚；v1
/// 不足 64B/几何越界 = 诚实拒——v1 行解码器只认 64B 镜像）。
fn wsrc_fetch() -> WsrcSnap {
    use berry_sys::{wsrc_hdr_read, wsrc_row_read};

    let mut buf = vec![0u8; berry_sys::TELEMETRY_WSRC_MAX];
    let st = berry_sys::berry_telemetry_wsrc_snapshot(buf.as_mut_ptr(), buf.len());
    if st < 0 {
        eprintln!("berryctl: powertop err {}", st);
        exit(1);
    }
    let n = st as usize;
    if n < 40 {
        eprintln!("berryctl: powertop short snap n={n}");
        exit(1);
    }
    let mut hb = [0u8; 40];
    hb.copy_from_slice(&buf[..40]);
    let hdr = wsrc_hdr_read(&hb);
    let start = hdr.hdr_bytes as usize;
    let stride = hdr.rec_size as usize;
    if start < 40 || stride < 64 || start > n {
        eprintln!("berryctl: powertop bad geom hb={} rs={}", hdr.hdr_bytes, hdr.rec_size);
        exit(1);
    }
    // v1 槽域 = 值域上界 0x7F+1 = 128（单源 wsrcface SLOTS 的 v1 钉值）。
    let rows_n = (hdr.slots as usize).min(128).min((n - start) / stride);
    let mut rows = Vec::with_capacity(rows_n);
    for i in 0..rows_n {
        let off = start + i * stride;
        let mut rb = [0u8; 64];
        rb.copy_from_slice(&buf[off..off + 64]);
        rows.push(wsrc_row_read(&rb));
    }
    WsrcSnap { hdr, rows }
}

/// 活动槽谓词（user.rs:2030 计数族判例——单调计数三元 OR）。
fn wsrc_active(r: &berry_sys::WakeSrcRecV1) -> bool {
    r.wakes > 0 || r.irq_count > 0 || r.no_waiter > 0
}

/// 行首「wsrc=0xXX(NAME)」/表外源「wsrc=0xXX」（wsrc= token 族——canon
/// 已过前缀；非「src=」——与标记「ROOTFS ok src=」互非子串纪律）。
fn wsrc_row_prefix(src: usize) -> String {
    let b = src as u8;
    match wsrc_short_name(b) {
        Some(name) => format!("wsrc=0x{:02X}({})", b, name),
        None => format!("wsrc=0x{:02X}", b),
    }
}

/// 人读单快照形：首行总账＋活动槽行（wakes 降序、并列 irq 降序、再并列
/// src 升序——确定性）。首行不出现「src=」「ok 」子串面（canon 机查门）。
fn powertop_human_cum(s: &WsrcSnap) {
    let cntfrq = s.hdr.cntfrq;
    let mut idx: Vec<usize> = (0..s.rows.len()).filter(|&i| wsrc_active(&s.rows[i])).collect();
    println!(
        "powertop acct={} cntfrq={} active={}/{} now={}ms",
        s.hdr.wake_acct_n,
        cntfrq,
        idx.len(),
        s.hdr.slots,
        vct_ms(s.hdr.now_vct, cntfrq)
    );
    idx.sort_by(|&a, &b| {
        let (ra, rb) = (&s.rows[a], &s.rows[b]);
        rb.wakes
            .cmp(&ra.wakes)
            .then(rb.irq_count.cmp(&ra.irq_count))
            .then(a.cmp(&b))
    });
    for i in idx {
        let r = &s.rows[i];
        let mut line = wsrc_row_prefix(i);
        line.push_str(&format!(" w={} i={} nw={}", r.wakes, r.irq_count, r.no_waiter));
        if r.irq_count > 0 {
            // 浪费率 = nw/irq 到达锚 [0,1]（跨字段错位瞬态可 >100%，夹 100
            // 诚实上限——结构上 nw≤irq，读窗错位除外）。
            let pct = ((r.no_waiter as u128) * 100 / r.irq_count as u128).min(100) as u64;
            line.push_str(&format!(" waste={pct}%"));
        }
        if r.first_ts == u64::MAX {
            line.push_str(" first=-"); // 哨兵＝未触（irq-only 槽常态）
        } else {
            line.push_str(&format!(" first={}ms", vct_ms(r.first_ts, cntfrq)));
        }
        if r.last_ts > 0 {
            line.push_str(&format!(" last={}ms", vct_ms(r.last_ts, cntfrq)));
        } else {
            line.push_str(" last=-");
        }
        // ack 延迟单点代理：仅 last_ack_ts>0 ∧ last_ts≥last_ack_ts 出
        //（跨字段错位诚实降档「-」）。
        if r.last_ack_ts > 0 && r.last_ts >= r.last_ack_ts {
            line.push_str(&format!(" ack={}ms", vct_ms(r.last_ts - r.last_ack_ts, cntfrq)));
        } else {
            line.push_str(" ack=-");
        }
        // 安静时长 = now_vct−last_ts（装配序保证 ≥0；错位防御饱和减）。
        if r.last_ts > 0 {
            line.push_str(&format!(" idle={}ms", vct_ms(s.hdr.now_vct.saturating_sub(r.last_ts), cntfrq)));
        } else {
            line.push_str(" idle=-");
        }
        println!("{}", line);
    }
    // TIMER 类浪费 v1 无槽级面——环侧 TIMEOUT 占比代理归 trace 面注记。
    println!("# waste=nw/irq 到达锚：v1 真数面仅 UART/PWRKEY；TIMER 类走 trace 环侧 TIMEOUT 代理");
}

/// 人读差分形：首行区间锚＋两帧活动槽并集行（Δwakes 降序、并列 Δirq
/// 降序、再并列 src 升序）；列同形换 dw=/dirq=/dnw=＋区间率 wake/s；帧 2
/// last_ts 单点随行。测量自身贡献如实注记一行。
fn powertop_human_diff(s1: &WsrcSnap, s2: &WsrcSnap, interval_vct: u64) {
    let cntfrq = s2.hdr.cntfrq;
    let n = s1.rows.len().min(s2.rows.len());
    let mut idx: Vec<usize> = (0..n)
        .filter(|&i| wsrc_active(&s1.rows[i]) || wsrc_active(&s2.rows[i]))
        .collect();
    let dacct = s2.hdr.wake_acct_n.saturating_sub(s1.hdr.wake_acct_n);
    println!(
        "powertop diff dacct={} cntfrq={} active={}/{} interval={}ms",
        dacct,
        cntfrq,
        idx.len(),
        s2.hdr.slots,
        vct_ms(interval_vct, cntfrq)
    );
    let dw = |i: usize| s2.rows[i].wakes.saturating_sub(s1.rows[i].wakes);
    let dirq = |i: usize| s2.rows[i].irq_count.saturating_sub(s1.rows[i].irq_count);
    idx.sort_by(|&a, &b| {
        dw(b).cmp(&dw(a)).then(dirq(b).cmp(&dirq(a))).then(a.cmp(&b))
    });
    for i in idx {
        let r2 = &s2.rows[i];
        let mut line = wsrc_row_prefix(i);
        line.push_str(&format!(" dw={} dirq={} dnw={}", dw(i), dirq(i), r2.no_waiter.saturating_sub(s1.rows[i].no_waiter)));
        if r2.last_ts > 0 {
            line.push_str(&format!(" last={}ms", vct_ms(r2.last_ts, cntfrq)));
        } else {
            line.push_str(" last=-");
        }
        // 区间率 = Δwakes/Δt（cntfrq 换算，消费方派生；整数百分率两位——
        // 分母 0 防御降档「-」）。
        if interval_vct > 0 {
            let centi = ((dw(i) as u128) * 100 * cntfrq as u128 / interval_vct as u128).min(u64::MAX as u128) as u64;
            line.push_str(&format!(" wake/s={}.{:02}", centi / 100, centi % 100));
        } else {
            line.push_str(" wake/s=-");
        }
        println!("{}", line);
    }
    println!("# 差分窗测量自身贡献：本命令 sleep 超时醒＝TIMER dw 含 +1（如实注记）");
}

/// --json：纯净 stdout 单对象（诊断 stderr——shell设计 §3 铁律）。
/// schema add-only（day-one 第二件）：顶层公共因子平铺（version/cntfrq/
/// slots/rec_size）＋mode 条件域两层——cum 形 {now_vct,wake_acct_n,
/// sources:[…raw 九域]}、diff 形 {t0:{now_vct,wake_acct_n},t1:{同},
/// interval_vct,sources:[…Δ 四域]}。字段单义：cum 行恒 raw 累计、diff
/// 行恒 Δ；raw 单调计数＋cntfrq＋now_vct 锚出口，率/比/排行/合成指数不
/// 进 JSON（公约 5——防测量窗口语义双义进 ABI）；first_ts 哨兵
/// u64::MAX 原样导出（＝未触）；ts_domain 不进（v1 冻结 0——add-only 后
/// 补通道在）；活动槽 src 升序、src 出数值不出名。
fn powertop_json_cum(s: &WsrcSnap) {
    let mut out = String::with_capacity(1024);
    out.push_str("{\"version\":");
    out.push_str(&s.hdr.version.to_string());
    out.push_str(",\"mode\":\"cum\",\"cntfrq\":");
    out.push_str(&s.hdr.cntfrq.to_string());
    out.push_str(",\"slots\":");
    out.push_str(&s.hdr.slots.to_string());
    out.push_str(",\"rec_size\":");
    out.push_str(&s.hdr.rec_size.to_string());
    out.push_str(",\"now_vct\":");
    out.push_str(&s.hdr.now_vct.to_string());
    out.push_str(",\"wake_acct_n\":");
    out.push_str(&s.hdr.wake_acct_n.to_string());
    out.push_str(",\"sources\":[");
    let mut first = true;
    for (src, r) in s.rows.iter().enumerate() {
        if !wsrc_active(r) {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"src\":");
        out.push_str(&src.to_string());
        out.push_str(",\"wakes\":");
        out.push_str(&r.wakes.to_string());
        out.push_str(",\"irq_count\":");
        out.push_str(&r.irq_count.to_string());
        out.push_str(",\"no_waiter\":");
        out.push_str(&r.no_waiter.to_string());
        out.push_str(",\"first_ts\":");
        out.push_str(&r.first_ts.to_string());
        out.push_str(",\"last_ts\":");
        out.push_str(&r.last_ts.to_string());
        out.push_str(",\"last_ack_ts\":");
        out.push_str(&r.last_ack_ts.to_string());
        out.push_str(",\"last_woken_id\":");
        out.push_str(&r.last_woken_id.to_string());
        out.push_str(",\"flags\":");
        out.push_str(&r.flags.to_string());
        out.push('}');
    }
    out.push_str("]}");
    println!("{}", out);
}

fn powertop_json_diff(s1: &WsrcSnap, s2: &WsrcSnap, interval_vct: u64) {
    let mut out = String::with_capacity(1024);
    out.push_str("{\"version\":");
    out.push_str(&s2.hdr.version.to_string());
    out.push_str(",\"mode\":\"diff\",\"cntfrq\":");
    out.push_str(&s2.hdr.cntfrq.to_string());
    out.push_str(",\"slots\":");
    out.push_str(&s2.hdr.slots.to_string());
    out.push_str(",\"rec_size\":");
    out.push_str(&s2.hdr.rec_size.to_string());
    out.push_str(",\"t0\":{\"now_vct\":");
    out.push_str(&s1.hdr.now_vct.to_string());
    out.push_str(",\"wake_acct_n\":");
    out.push_str(&s1.hdr.wake_acct_n.to_string());
    out.push_str("},\"t1\":{\"now_vct\":");
    out.push_str(&s2.hdr.now_vct.to_string());
    out.push_str(",\"wake_acct_n\":");
    out.push_str(&s2.hdr.wake_acct_n.to_string());
    out.push_str("},\"interval_vct\":");
    out.push_str(&interval_vct.to_string());
    out.push_str(",\"sources\":[");
    let n = s1.rows.len().min(s2.rows.len());
    let mut first = true;
    for src in 0..n {
        let (r1, r2) = (&s1.rows[src], &s2.rows[src]);
        if !wsrc_active(r1) && !wsrc_active(r2) {
            continue;
        }
        if !first {
            out.push(',');
        }
        first = false;
        out.push_str("{\"src\":");
        out.push_str(&src.to_string());
        out.push_str(",\"dwakes\":");
        out.push_str(&r2.wakes.saturating_sub(r1.wakes).to_string());
        out.push_str(",\"dirq_count\":");
        out.push_str(&r2.irq_count.saturating_sub(r1.irq_count).to_string());
        out.push_str(",\"dno_waiter\":");
        out.push_str(&r2.no_waiter.saturating_sub(r1.no_waiter).to_string());
        out.push_str(",\"last_ts\":");
        out.push_str(&r2.last_ts.to_string());
        out.push('}');
    }
    out.push_str("]}");
    println!("{}", out);
}

/// `powertop` 入口：args[2..] 扫描 `--json` 与 `-d <ms>`（u64 毫秒、帽
/// [`POWERTOP_D_CAP_MS`]；缺值/非数/越帽 stderr + exit 1）；无 `-d` ＝
/// 单快照累计形。差分 = snap1 → `berry_thread_sleep` 真睡（deadline 绝对
/// MONOTONIC ns；测量任务真睡让核 park——禁 clock 忙等，自抬 TIMER 到达
/// 计数污染被测面）→ snap2 → 逐槽饱和差分（单调族 Δ 恒非负）；区间 =
/// h2.now_vct−h1.now_vct（头时钟锚自证——命令行标称值仅作睡眠 pacing
/// 不作分母）。
fn powertop_cmd(args: &[String]) {
    let mut json = false;
    let mut dur_ms: Option<u64> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--json" {
            json = true;
        } else if a == "-d" {
            i += 1;
            let raw = match args.get(i) {
                Some(s) => s.as_str(),
                None => {
                    eprintln!("berryctl: powertop -d needs <ms>");
                    exit(1);
                }
            };
            let v = match raw.parse::<u64>() {
                Ok(v) => v,
                Err(_) => {
                    eprintln!("berryctl: powertop bad -d {}", raw);
                    exit(1);
                }
            };
            if v > POWERTOP_D_CAP_MS {
                eprintln!("berryctl: powertop -d cap {}ms", POWERTOP_D_CAP_MS);
                exit(1);
            }
            dur_ms = Some(v);
        } else {
            eprintln!("berryctl: powertop unknown arg {}", a);
            exit(1);
        }
        i += 1;
    }
    match dur_ms {
        None => {
            let s = wsrc_fetch();
            if json {
                powertop_json_cum(&s);
            } else {
                powertop_human_cum(&s);
            }
        }
        Some(ms) => {
            let s1 = wsrc_fetch();
            // 真睡：deadline = now + ms×1e6（绝对 ns；已过点立即返 0——
            // 幂等安全）。
            let st = berry_sys::berry_thread_sleep(now() + ms * 1_000_000);
            if st != 0 {
                eprintln!("berryctl: powertop sleep err {}", st);
                exit(1);
            }
            let s2 = wsrc_fetch();
            let interval_vct = s2.hdr.now_vct.saturating_sub(s1.hdr.now_vct);
            if json {
                powertop_json_diff(&s1, &s2, interval_vct);
            } else {
                powertop_human_diff(&s1, &s2, interval_vct);
            }
        }
    }
}

// ---- `ps --json` 子命令（进程账读口 op4 刀雏形——内核 0x84 op=4 全体
// 在役任务快照的 JSON 出口，--json day-one 第三件）----
//
// 取数 = 内核 0x84 op=4（40B 头 ProcStatHdrV1＋定宽 40B 行 ProcStatRecV1
// ×行数动态；头/行解码经 berry-sys re-export 的 telface 纯函数单源，条目
// 步进按头 rec_size 自述走读——条目偏移手解不在本面，wsrc_fetch 同形）。
// 两账本互补注记：本面=内核在役任务瞬时+运行账；psproto OP_PS_LIST 拉起
// 账本（bare `berryctl ps`，零改承接）=生命周期含 exited/spawnfail——行
// 集口径差是设计态（挂账 cli-suite 统一定消费面）。
//
// schema add-only（U3）：顶层 {version, cntfrq, now_vct, rows, seen,
// tasks:[…]}；行 {comm, name_id, state, kern, home_cpu, intent, cpu_ticks,
// switches, wakes}——state 字符串形、kern 布尔形、comm 零垫裁尾；raw 单调
// 计数出口（cpu_ticks 周期原值——ns/CPU% 换算归消费方〔公约 5；cntfrq
// 因子已带头〕）；不排序不聚合（快照序=SLEEPQ→RQ0→RQ1 头自述确定性）。

// state 序数→字符串、comm 裁尾、JSON 字串转义与快照走读（procstat_parse）在 lib。

/// `ps --json` 取数与渲染（trace 先例同形：st<0〔含旧内核 -ENOSYS 诚实
/// 降级〕/n<40 → stderr 一行 + exit 1；纯净 stdout 单对象——shell设计
/// §3 铁律）。
fn procstat_json_cmd() {
    let mut buf = vec![0u8; berry_sys::TELEMETRY_PROCSTAT_MAX];
    let st = berry_sys::berry_telemetry_procstat_snapshot(buf.as_mut_ptr(), buf.len());
    if st < 0 {
        eprintln!("berryctl: ps err {}", st);
        exit(1);
    }
    let (hdr, rows) = match berryctl::procstat_parse(&buf[..st as usize]) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("berryctl: {}", e.line());
            exit(1);
        }
    };
    let mut out = String::with_capacity(1024);
    out.push_str("{\"version\":");
    out.push_str(&hdr.version.to_string());
    out.push_str(",\"cntfrq\":");
    out.push_str(&hdr.cntfrq.to_string());
    out.push_str(",\"now_vct\":");
    out.push_str(&hdr.now_vct.to_string());
    out.push_str(",\"rows\":");
    out.push_str(&hdr.rows.to_string());
    out.push_str(",\"seen\":");
    out.push_str(&hdr.seen.to_string());
    out.push_str(",\"tasks\":[");
    let mut first = true;
    for r in &rows {
        if !first {
            out.push(',');
        }
        first = false;
        // 任务名经 JSON 转义（引号、反斜杠、控制字节）——原先原样拼进对象，名字里带一个引号
        // 整份 JSON 就读不回来。
        out.push_str("{\"comm\":");
        out.push_str(&berryctl::json_string(&berryctl::procstat_comm_str(&r.comm)));
        out.push_str(",\"name_id\":");
        out.push_str(&r.name_id.to_string());
        out.push_str(",\"state\":\"");
        out.push_str(berryctl::procstat_state_name(r.state));
        out.push_str("\",\"kern\":");
        out.push_str(if r.kern != 0 { "true" } else { "false" });
        out.push_str(",\"home_cpu\":");
        out.push_str(&r.home_cpu.to_string());
        out.push_str(",\"intent\":");
        out.push_str(&r.intent.to_string());
        out.push_str(",\"cpu_ticks\":");
        out.push_str(&r.cpu_ticks.to_string());
        out.push_str(",\"switches\":");
        out.push_str(&r.switches.to_string());
        out.push_str(",\"wakes\":");
        out.push_str(&r.wakes.to_string());
        out.push('}');
    }
    out.push_str("]}");
    println!("{}", out);
}

/// `stats [--json]`（CP-14 消费面）：直调内核 0x64 `process_stats`——
/// **本进程**的运行账单记录（self_proc_h 自描述对，MANAGE 出生权）。
/// 默认人读单行；`--json` 纯净 stdout 单对象（shell设计 §3 铁律；
/// schema add-only——首件即锚）。
fn stats_cmd(json: bool) {
    let h = self_proc_h();
    if h == 0 {
        eprintln!("berryctl: no self proc handle");
        exit(1);
    }
    let mut st = ProcessStatsV1 {
        version: 0,
        live_threads: 0,
        cpu_ticks: 0,
        switches: 0,
        wakes: 0,
        energy_uj: 0,
        mem_bytes: 0,
        rsv: 0,
    };
    let rc = berry_process_stats(h, &mut st);
    if rc != 0 {
        eprintln!("berryctl: stats err {}", rc);
        exit(1);
    }
    if json {
        let mut out = String::with_capacity(192);
        out.push_str("{\"version\":");
        out.push_str(&st.version.to_string());
        out.push_str(",\"live_threads\":");
        out.push_str(&st.live_threads.to_string());
        out.push_str(",\"cpu_ticks\":");
        out.push_str(&st.cpu_ticks.to_string());
        out.push_str(",\"switches\":");
        out.push_str(&st.switches.to_string());
        out.push_str(",\"wakes\":");
        out.push_str(&st.wakes.to_string());
        out.push_str(",\"energy_uj\":");
        out.push_str(&st.energy_uj.to_string());
        out.push_str(",\"mem_bytes\":");
        out.push_str(&st.mem_bytes.to_string());
        out.push_str(",\"rsv\":");
        out.push_str(&st.rsv.to_string());
        out.push('}');
        println!("{}", out);
    } else {
        println!(
            "stats ver={} live_threads={} cpu_ticks={} switches={} wakes={} energy_uj={} mem_bytes={} rsv={}",
            st.version,
            st.live_threads,
            st.cpu_ticks,
            st.switches,
            st.wakes,
            st.energy_uj,
            st.mem_bytes,
            st.rsv
        );
    }
}

/// 轮 07 续片：稳态 desktop 驱动（`desktop-steady` 子命令——svcmgr 在
/// `etc/desktop-steady` 哨兵门内 spawn 本形态）。**与 `desktop` 单发形不同**：
/// 驱动进程以第一帧 status 作为 supervise 的真实握手（不使用固定
/// sleep），再严格顺序 status → stop → status → start → status。start 的
/// 1B 回执只表示 accepted，最后一帧 status 才观察四 CHILD 的真实状态。
/// 任何一轮失败（exit≠0 路径）= 整体 stderr 一行 + exit 1；全绿打终行
/// `berryctl: desktop-steady done`（冒烟终态标记）。
///
/// 切片 4.3：start 之后的 status 若报 `installed=1 mask=0x00 refs=0`（svcmgr
/// 已把部分启动失败逆序回滚到事务前的已停止态——start 的 accepted 不代表
/// 成功），**有界重试**恰一次：`start` 再发一帧 + `status` 复查。重试仍非
/// 0x0f = `desktop-steady: retry failed` + exit 1；重试成功照常收口。
fn desktop_steady_cmd() {
    println!("eco: steady: handshake");
    let mut last = None;
    for action in ["status", "stop", "status", "start", "status"] {
        // desktop_cmd's send/recv loops use RPC_CAP_NS bounded waits; the
        // last call is the post-start status (completion observation).
        last = desktop_cmd(action);
    }
    match last {
        Some(st) if st.running_mask == 0x0f => {}
        Some(st) if st.installed && st.running_mask == 0 && st.active_refs == 0 => {
            println!("desktop: start rolled back mask=0x{:02x} retry=1", st.running_mask);
            desktop_cmd("start");
            match desktop_cmd("status") {
                Some(again) if again.running_mask == 0x0f => {}
                _ => {
                    eprintln!("berryctl: desktop-steady: retry failed");
                    exit(1);
                }
            }
        }
        _ => {
            eprintln!("berryctl: desktop-steady: start not complete");
            exit(1);
        }
    }
    println!("berryctl: desktop-steady done");
}

/// Steady-endpoint online install/uninstall driver.  This command is only
/// spawned when svcmgr has the explicit `etc/desktop-online` fixture marker;
/// production and the existing 4.1/4.3 steady path never expose it.
fn desktop_online_cmd() {
    println!("eco: online: handshake");
    unsafe { ONLINE_DRIVER = true; ONLINE_REFUSED = false; }
    // Install, observe, uninstall, observe, then prove same-boot reinstall and
    // a final zero-residue uninstall.  Action replies are one-byte ACKs; every
    // status frame is the completion observation for the preceding action.
    for action in [
        "status", "install", "status", "uninstall", "status", "install", "status", "uninstall", "status",
    ] {
        let _ = desktop_cmd(action);
        if unsafe { ONLINE_REFUSED } {
            let _ = desktop_cmd("status");
            println!("berryctl: desktop-online done");
            return;
        }
    }
    println!("berryctl: desktop-online done");
}

static mut ONLINE_DRIVER: bool = false;
static mut ONLINE_REFUSED: bool = false;

/// 轮 08 续片：受控重启驱动（`svcctl-reload` 子命令——svcmgr 在
/// `etc/svcctl-reload` 哨兵门内 spawn 本形态）。与 desktop-steady 同纪律：
/// 先真睡收敛（等 supervise 稳态 loop 就位——boot 完成标记先于本进程发帧
/// = 「稳态」判据），再发一帧 `Restart { slot: "gui-wmd" }`（svcctl 帧，
/// gift2_h() 通道），收 1B 应答渲染。失败（exit≠0 路径）= stderr 一行 +
/// exit 1；全绿打终行 `berryctl: svcctl-reload done`（冒烟终态标记）。
/// bsh 手跑亦可（需 svcmgr 哨兵通道在位——常态无此 gift 即降级退出）。
fn svcctl_reload_cmd() {
    const RELOAD_SETTLE_NS: u64 = 3 * 1_000_000_000;
    let _ = berry_sys::berry_thread_sleep(now() + RELOAD_SETTLE_NS);
    let ch = gift2_h();
    if ch == 0 {
        eprintln!("berryctl: svcctl-reload: no gift channel");
        exit(1);
    }
    let mut req = [0u8; 16];
    let n = match svcctl::encode_req(&mut req, svcctl::SvcCtlReq::Restart { slot: b"gui-wmd" }) {
        Some(n) => n,
        None => {
            eprintln!("berryctl: svcctl-reload: bad request frame");
            exit(1);
        }
    };
    // send 单趟 + BUSY 重试（desktop_cmd 同链）。
    loop {
        let s = berry_channel_send(ch, req.as_ptr(), n, core::ptr::null(), 0);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            eprintln!("berryctl: svcctl-reload: send err={s}");
            exit(1);
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ch, SIGNAL_WRITABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
            eprintln!("berryctl: svcctl-reload: send wait");
            exit(1);
        }
    }
    // recv 等可读帽（1B 应答）。
    let mut rep = [0u8; 8];
    let mut hh = [0 as Handle; 4];
    let mut nb = rep.len();
    let mut nh = hh.len();
    loop {
        let r = berry_channel_recv(ch, rep.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if r == 0 {
            break;
        }
        if r != BERRY_ERR_AGAIN {
            eprintln!("berryctl: svcctl-reload: recv err={r}");
            exit(1);
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ch, SIGNAL_READABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
            eprintln!("berryctl: svcctl-reload: reply timeout");
            exit(1);
        }
    }
    for i in 0..nh {
        let _ = berry_handle_close(hh[i]);
    }
    if nh != 0 {
        eprintln!("berryctl: desktop: attached handles rejected");
        exit(1);
    }
    if nb != 1 {
        eprintln!("berryctl: svcctl-reload: bad rep len={nb}");
        exit(1);
    }
    println!("svcctl: reload gui-wmd st={}", rep[0]);
    if rep[0] != svcctl::ST_OK {
        exit(1);
    }
    println!("berryctl: svcctl-reload done");
}


fn tree_recv(ch: Handle, msg: &mut [u8; 256]) -> Option<usize> {
    let until = now().saturating_add(120_000_000_000);
    loop {
        let mut gifts = [0; 8];
        let mut n = msg.len();
        let mut count = gifts.len();
        match berry_channel_recv(ch, msg.as_mut_ptr(), &mut n, gifts.as_mut_ptr(), &mut count) {
            0 => {
                for &h in &gifts[..count] { let _ = berry_handle_close(h); }
                if count != 0 { return None; }
                return Some(n);
            }
            BERRY_ERR_AGAIN => {
                let mut obs = 0;
                if berry_object_wait_one(ch, SIGNAL_READABLE, until, &mut obs) != 0 { return None; }
            }
            _ => return None,
        }
    }
}

// 不打印标签；只选第一个可用的有名桌面按钮，导航与页签不属桌面格。
fn tree_activate(ch: Handle, records: &[u8]) -> Option<()> {
    let r = records.chunks_exact(tq::RECORD_LEN).find(|r| {
        let label = &r[20..20 + r[19] as usize]; // 调用前已逐条通过 valid_record
        r[16] == 1 && r[17] & 2 != 0 && r[18] & 5 == 1 && !label.is_empty()
            && !matches!(label, b"home" | b"back" | b"recents") && !label.ends_with(b" tab")
    })?;
    let target = u32::from_le_bytes(r[..4].try_into().ok()?);
    let text = records.chunks_exact(tq::RECORD_LEN).find(|r| r[16] == 2)?;
    let text_id = u32::from_le_bytes(text[..4].try_into().ok()?);
    for (seq, node_id, expected, name) in [
        (4, u32::MAX, tq::ActionStatus::NoSuchNode, "no-such-node"),
        (5, text_id, tq::ActionStatus::NotActivate, "not-activate"),
        (6, target, tq::ActionStatus::Ok, "ok"),
    ] {
        let req = tq::Activate { seq, node_id };
        let wire = req.encode()?;
        if berry_channel_send(ch, wire.as_ptr(), wire.len(), core::ptr::null(), 0) != 0 { return None; }
        let mut msg = [0; 256];
        let n = tree_recv(ch, &mut msg)?;
        if req.parse_reply(&msg[..n])? != expected { return None; }
        println!("eco: ta node={node_id} status={name}");
    }
    Some(())
}

fn tree_focus(ch: Handle, records: &[u8]) -> Option<()> {
    let r = records.chunks_exact(tq::RECORD_LEN).find(|r| {
        let role = r[16]; let actions = r[17]; let state = r[18];
        (role == 1 || role == 2) && actions & 1 != 0 && state & 1 != 0 && state & 4 == 0
    })?;
    let node_id = u32::from_le_bytes(r[..4].try_into().ok()?);
    let req = tq::Focus { seq: 8, node_id };
    let wire = req.encode()?;
    if berry_channel_send(ch, wire.as_ptr(), wire.len(), core::ptr::null(), 0) != 0 { return None; }
    let mut msg = [0; 256]; let n = tree_recv(ch, &mut msg)?;
    if req.parse_reply(&msg[..n])? != tq::ActionStatus::Ok { return None; }
    println!("eco: tf node={node_id} status=ok"); Some(())
}

struct TreeTextEdit<'a> {
    target: Option<u32>,
    text: &'a str,
    signature: [u8; 64],
    probe: bool,
    input: bool,
}

struct EditCheck {
    node_id: u32,
    before: Vec<u8>,
    status: tq::ActionStatus,
}

// TA2/TE 接收签名，TS 接收完整请求和伴签；VMO 均只读，不交付密钥。
fn tree_signature<const N: usize>() -> Option<[u8; N]> {
    let h = berry_libc::io::gift3_h();
    if h == 0 { return None; }
    let mut signature = [0; N];
    let ok = gift2_h() != 0 && berry_sys::berry_vmo_read(h, signature.as_mut_ptr(), 0, signature.len()) == 0;
    let _ = berry_handle_close(h);
    ok.then_some(signature)
}

impl<'a> TreeTextEdit<'a> {
    fn from_args(args: &'a [String]) -> Option<Self> {
        if args.len() != 7 || args[2] != "3" || args[3] != "103" { return None; }
        let probe = match args[4].as_str() {
            "--text-edit" | "--text-input" => false,
            "--probe-text-edit" => true,
            _ => return None,
        };
        let target = match args[5].as_str() {
            "auto" => None,
            id if id.bytes().all(|b| b.is_ascii_digit()) => Some(id.parse::<u32>().ok().filter(|&n| n != 0)?),
            _ => return None,
        };
        let text = args[6].as_str();
        if text.is_empty() || text.len() > tq::TEXT_EDIT_MAX || text.contains('\0') { return None; }
        let input = args[4] == "--text-input";
        if input && (text.len() > 32 || text.chars().any(char::is_control)) { return None; }
        Some(Self { target, text, signature: tree_signature()?, probe, input })
    }

    fn record<'b>(&self, records: &'b [u8]) -> Option<(u32, &'b [u8])> {
        if self.input { berryctl::text_edit::input_record(records) }
        else { berryctl::text_edit::clock_record(records, self.probe) }
    }

    fn send(&self, ch: Handle, records: &[u8]) -> Option<EditCheck> {
        let (node_id, before) = self.record(records)?;
        if self.target.is_some_and(|id| id != node_id) { return None; }
        let req = tq::TextEdit::new(4, node_id, self.text).ok()?;
        let mut frame = [0u8; tq::TEXT_EDIT_FRAME_MAX];
        let raw = req.encode(&mut frame);
        let mut wire = [0u8; tq::TEXT_EDIT_FRAME_MAX + 64];
        let total = raw.len() + self.signature.len();
        wire[..raw.len()].copy_from_slice(raw);
        wire[raw.len()..total].copy_from_slice(&self.signature);
        if berry_channel_send(ch, wire.as_ptr(), total, core::ptr::null(), 0) != 0 { return None; }
        let mut msg = [0; 256];
        let n = tree_recv(ch, &mut msg)?;
        let status = req.parse_reply(&msg[..n])?;
        let code = match status {
            tq::ActionStatus::Ok if !self.probe => "ok",
            tq::ActionStatus::SignatureRequired => "signature-required",
            _ => return None,
        };
        println!("eco: tte node={node_id} status={code}");
        Some(EditCheck { node_id, before: before.to_vec(), status })
    }

    fn confirm(&self, check: EditCheck, records: &[u8]) -> Option<()> {
        let (id, after) = self.record(records)?;
        if check.node_id != id || !berryctl::text_edit::clock_confirmed(
            check.status, &check.before, after, self.text.as_bytes(),
        ) { return None; }
        // 不打印签名、正文、读屏文案；只在同节点逐字节复核通过后才发回执。
        let evidence = if after == check.before { "unchanged" } else { "changed-exact" };
        let kind = if self.input { "input" } else { "clock" };
        println!("eco: tte {kind}={id} p0={evidence} bytes={}->{}", check.before.len(), after.len());
        Some(())
    }
}

struct TreeAdjust {
    target: Option<u32>,
    delta: i32,
    signature: [u8; 64],
}

impl TreeAdjust {
    // 仅 svcmgr 的授权模式交付 extras[0] 查询端和 extras[1] 签名 VMO。
    // 在第一帧查询前完成预检；签名按原样交给服务端验证。
    fn from_args(args: &[String]) -> Option<Self> {
        if args.len() != 7 || args[2] != "3" || args[3] != "103" || args[4] != "--adjust" {
            return None;
        }
        let target = match args[5].as_str() {
            "auto" => None,
            id => Some(id.parse::<u32>().ok().filter(|&n| n != 0)?),
        };
        let delta = args[6].parse::<i32>().ok().filter(|&n| n != 0)?;
        Some(Self { target, delta, signature: tree_signature()? })
    }

    fn send(&self, ch: Handle, records: &[u8]) -> Option<(i32, tq::ActionStatus)> {
        let (node_id, before) = tree_page(records, true)?;
        if self.target.is_some_and(|id| id != node_id) { return None; }
        let delta = self.delta;
        let req = tq::Adjust { seq: 4, node_id, delta };
        let mut wire = [0; tq::ADJUST_LEN + 64];
        wire[..tq::ADJUST_LEN].copy_from_slice(&req.encode()?);
        wire[tq::ADJUST_LEN..].copy_from_slice(&self.signature);
        if berry_channel_send(ch, wire.as_ptr(), wire.len(), core::ptr::null(), 0) != 0 { return None; }
        let mut msg = [0; 256];
        let n = tree_recv(ch, &mut msg)?;
        let result = req.parse_reply(&msg[..n])?;
        let status = match result {
            tq::ActionStatus::Ok => "ok",
            tq::ActionStatus::SignatureRequired => "signature-required",
            _ => return None,
        };
        println!("eco: tadj node={node_id} delta={delta} status={status}");
        Some((before, result))
    }
}

// 桌面仅挂载当前页；输入记录已通过 valid_record 校验。
fn tree_page(records: &[u8], adjust: bool) -> Option<(u32, i32)> {
    const ROLE_LIST: u8 = 6;
    let mut pages = records.chunks_exact(tq::RECORD_LEN).filter_map(|r| {
        if r[16] != ROLE_LIST || (adjust && r[17] & 4 == 0) || (!adjust && r[18] & 5 != 1) { return None; }
        let [digit @ b'0'..=b'3'] = r[20..20 + r[19] as usize].strip_prefix(b"page ")? else { return None; };
        Some((u32::from_le_bytes(r[..4].try_into().ok()?), i32::from(*digit - b'0')))
    });
    let current = pages.next()?;
    pages.next().is_none().then_some(current)
}

// Digest the *returned* VMO, not request fields or a formatted page number.
// The content-only hash can stay equal across distinct presented frame ids.
struct SwipeRead {
    node: u32,
    page: i32,
    p0: [u8; 32],
    numbered: [u8; 32],
}

impl SwipeRead {
    fn observe(frame: u64, records: &[u8]) -> Option<Self> {
        use berry_crypto::sha256::{digest, Sha256};
        let (node, page) = tree_page(records, false)?;
        let p0 = digest(records);
        let mut hash = Sha256::new();
        hash.update(&frame.to_le_bytes());
        hash.update(records);
        let numbered = hash.finalize();
        let hex = |bytes: &[u8; 32]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        println!("eco: ts frame={frame} node={node} page={page} sha256={} p0={}", hex(&numbered), hex(&p0));
        Some(Self { node, page, p0, numbered })
    }

    fn send(&self, ch: Handle, frame: u64, wire: &[u8; swipe::SIGNED_LEN]) -> Option<(Swipe, SwipeStatus)> {
        let req = Swipe::parse(&wire[..swipe::FRAME_LEN])?;
        if req.seq != 4 { return None; }
        // Forward even stale or over-limit signed requests unaltered; only
        // the launcher can reject them and provide a real negative receipt.
        if berry_channel_send(ch, wire.as_ptr(), wire.len(), core::ptr::null(), 0) != 0 { return None; }
        let mut msg = [0; 256];
        let n = tree_recv(ch, &mut msg)?;
        let status = req.parse_reply(&msg[..n])?;
        let fresh = req.frame_id == frame && req.frame_sha256 == self.numbered;
        match status {
            SwipeStatus::Ok if fresh && req.node_id == self.node && req.motion().is_some() => {}
            SwipeStatus::SignatureRequired => {}
            SwipeStatus::StaleFrame if !fresh => {}
            SwipeStatus::MotionOutOfRange if fresh && req.node_id == self.node && req.motion().is_none() => {}
            SwipeStatus::NoSuchNode if fresh && req.node_id != self.node => {}
            _ => return None,
        }
        println!("eco: ts node={} status={status:?}", req.node_id);
        Some((req, status))
    }

    fn confirms(&self, req: Swipe, status: SwipeStatus, after: Self) -> bool {
        if status == SwipeStatus::Ok {
            let delta = if req.direction == Direction::Left { 1 } else { -1 };
            after.node != self.node && after.page == self.page + delta && after.p0 != self.p0
        } else {
            after.node == self.node && after.page == self.page && after.p0 == self.p0
        }
    }
}

fn tree_query_cmd(rounds: u32, capacity: usize, activate: bool, focus: bool, adjust: Option<TreeAdjust>,
                  text_edit: Option<TreeTextEdit>, swipe: Option<[u8; swipe::SIGNED_LEN]>) -> Option<()> {
    use berry_sys::{berry_handle_duplicate, berry_vmo_commit, berry_vmo_create, berry_vmo_read,
                    berry_vmo_write, RIGHT_TRANSFER, RIGHT_WRITE};
    let ch = gift2_h();
    // The watch consumer reuses TREE_QUERY v1 but deliberately exposes only
    // the frozen 2.7 208B wire cap.  svcmgr marks that existing channel by
    // carrying a duplicate in extras[2]; app_cli_h() is the existing generic
    // accessor, so no libc ABI or new message type is introduced.
    let watch_budget = app_cli_h() != 0;
    const WATCH_MAX_WIRE_BYTES: usize = 4 * tq::RECORD_LEN;
    let mut page = 0;
    if ch == 0 || berry_vmo_create(4096, 0, &mut page) != 0 || berry_vmo_commit(page, 0, 4096) != 0 {
        return None;
    }
    let mut data = [0xa5; 4096];
    let mut frame = 1;
    let mut tree = 0;
    let mut last_size = 0;
    let mut page_check = None;
    // TA 先派发会改变前台；不能拿旧树在 seq=7 之前发 seq=8 的 Focus。
    // 组合诊断中只允许先完成 TA 复查，焦点需单独会话读取新鲜输入节点。
    let focus_only = focus && !activate;
    let mut edit_check = None;
    let mut swipe_check = None;
    for seq in (1..=rounds).chain((adjust.is_some() || text_edit.is_some() || swipe.is_some()).then_some(5))
        .chain(activate.then_some(7)).chain(focus_only.then_some(9)) {
        let cap = if watch_budget {
            if seq == 2 { capacity.min(WATCH_MAX_WIRE_BYTES) } else { WATCH_MAX_WIRE_BYTES }
        } else if seq == 2 { capacity } else { tq::MAX_BYTES };
        let request = tq::Request { seq, capacity: cap as u32 };
        let req = request.encode()?;
        // 原柄留作读回；send 消费的仅为写副本，禁止转授读权。
        data.fill(0xa5);
        let mut writer = 0;
        if berry_vmo_write(page, data.as_ptr(), 0, data.len()) != 0
            || berry_handle_duplicate(page, RIGHT_WRITE | RIGHT_TRANSFER, &mut writer) != 0 {
            return None;
        }
        if berry_channel_send(ch, req.as_ptr(), req.len(), &writer, 1) != 0 {
            let _ = berry_handle_close(writer);
            return None;
        }
        let mut msg = [0; 256];
        let n = tree_recv(ch, &mut msg)?;
        let reply = tq::parse_reply(request, &msg[..n])?;
        if berry_vmo_read(page, data.as_mut_ptr(), 0, data.len()) != 0 { return None; }
        match reply {
            tq::Reply::Snapshot { frame_seq, tree_seq, bytes } => {
                // Watch snapshots are on-demand reads of one already-presented
                // raster face; a second query may legitimately observe the
                // same frame without polling or re-presenting.  Desktop keeps
                // its strict new-frame contract.
                let frame_regressed = if watch_budget { frame_seq < frame } else { frame_seq <= frame };
                if tree_seq != tree + 1 || frame_regressed || bytes == 0
                    || !data[bytes..].iter().all(|&b| b == 0xa5)
                    || !data[..bytes].chunks_exact(tq::RECORD_LEN).all(tq::valid_record) {
                    return None;
                }
                tree = tree_seq;
                frame = frame_seq;
                last_size = bytes;
                println!("eco: tq seq={seq} tree={tree} frame={frame} entries={}", bytes / tq::RECORD_LEN);
                if activate && seq == 3 { tree_activate(ch, &data[..bytes])?; }
                if focus_only && seq == 3 { tree_focus(ch, &data[..bytes])?; }
                if activate && focus && seq == 7 {
                    println!("berryctl: focus skipped: activation changed foreground");
                }
                if let Some(wire) = &swipe {
                    if seq == 3 {
                        let before = SwipeRead::observe(frame, &data[..bytes])?;
                        let (req, status) = before.send(ch, frame, wire)?;
                        swipe_check = Some((before, req, status));
                    } else if seq == 5 {
                        let (before, req, status) = swipe_check.take()?;
                        if !before.confirms(req, status, SwipeRead::observe(frame, &data[..bytes])?) { return None; }
                    }
                }
                if let Some(edit) = &text_edit {
                    if seq == 3 {
                        edit_check = Some(edit.send(ch, &data[..bytes])?);
                    } else if seq == 5 {
                        edit.confirm(edit_check.take()?, &data[..bytes])?;
                    }
                }
                if let Some(action) = &adjust {
                    if seq == 3 {
                        page_check = Some(action.send(ch, &data[..bytes])?);
                    } else if seq == 5 {
                        let (before, result) = page_check?;
                        let (_, after) = tree_page(&data[..bytes], true)?;
                        println!("eco: tadj page={before}->{after}");
                        let expected = before.checked_add(action.delta)?;
                        match result {
                            tq::ActionStatus::Ok if after != before && after == expected => {}
                            tq::ActionStatus::SignatureRequired if after == before => {}
                            _ => return None,
                        }
                    }
                }
            }
            tq::Reply::TooSmall { required } if seq == 2 && required == last_size
                && data.iter().all(|&b| b == 0xa5) => {
                println!("eco: tq seq=2 small required={required} unchanged");
            }
            _ => return None,
        }
    }
    if edit_check.is_some() || swipe_check.is_some() { return None; }
    let _ = berry_handle_close(page);
    println!("berryctl: tree-query done rounds={rounds} probe={capacity}");
    Some(())
}

/// `status` 动作返回解析后的四元组（驱动据此判定完成——start 的 accepted
/// 不算完成）；其余动作返回 None。
fn desktop_cmd(action: &str) -> Option<svcctl::DesktopEnvStatus> {
    let a = match action {
        "status" => svcctl::DESKTOP_ACTION_STATUS,
        "install" => svcctl::DESKTOP_ACTION_INSTALL,
        "uninstall" => svcctl::DESKTOP_ACTION_UNINSTALL,
        "start" | "stop" => 0, // 走既有 SVC_START/STOP，非 DesktopPlug 新动作
        _ => {
            eprintln!("usage: berryctl desktop <status|install|uninstall|start|stop>");
            exit(2);
        }
    };
    let ch = gift2_h();
    if ch == 0 {
        eprintln!("berryctl: desktop: no gift channel");
        exit(1);
    }
    let mut req = [0u8; 16];
    let op = match action {
        "start" => svcctl::SvcCtlReq::Start { slot: b"desktop" },
        "stop" => svcctl::SvcCtlReq::Stop { slot: b"desktop" },
        _ => svcctl::SvcCtlReq::DesktopPlug { action: a },
    };
    let n = svcctl::encode_req(&mut req, op).unwrap_or(0);
    if n == 0 {
        eprintln!("berryctl: desktop: bad request frame");
        exit(1);
    }
    // 新鲜查询对（bc/ps 同链）：send 单趟 + BUSY 重试，recv 等可读帽。
    let s = loop {
        let s = berry_channel_send(ch, req.as_ptr(), n, core::ptr::null(), 0);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_BUSY {
            eprintln!("berryctl: desktop: send err={s}");
            exit(1);
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ch, SIGNAL_WRITABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
            eprintln!("berryctl: desktop: send wait");
            exit(1);
        }
    };
    let _ = s;
    let mut rep = [0u8; 64];
    let mut hh = [0 as Handle; 4];
    let mut nb = rep.len();
    let mut nh = hh.len();
    let r = loop {
        let r = berry_channel_recv(ch, rep.as_mut_ptr(), &mut nb, hh.as_mut_ptr(), &mut nh);
        if r == 0 {
            break;
        }
        if r != BERRY_ERR_AGAIN {
            eprintln!("berryctl: desktop: recv err={r}");
            exit(1);
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ch, SIGNAL_READABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
            eprintln!("berryctl: desktop: reply timeout");
            exit(1);
        }
    };
    let _ = r;
    for i in 0..nh {
        let _ = berry_handle_close(hh[i]);
    }
    if a == svcctl::DESKTOP_ACTION_STATUS {
        match svcctl::parse_desktop_status_rep(&rep[..nb]) {
            Some(st) => {
                println!(
                    "desktop: status installed={} mask=0x{:02x} refs={} assets={}",
                    st.installed as u8, st.running_mask, st.active_refs, st.mounted_assets
                );
                Some(st)
            }
            None => {
                eprintln!("berryctl: desktop: bad status rep len={nb}");
                exit(1);
            }
        }
    } else {
        match rep.first().filter(|_| nb == 1 && nh == 0) {
            Some(0) if action == "start" => println!("desktop: start accepted"),
            Some(0) => println!("desktop: {action} ok"),
            Some(st) => {
                // 拒收也是回执（单行 stdout——经 svcmgr 原子转发到串口，
                // 免与演示环噪声逐字交错；退出码 1 保持拒面语义）。
                println!("desktop: {action} refused st={st}");
                if unsafe { ONLINE_DRIVER } {
                    unsafe { ONLINE_REFUSED = true; }
                    return None;
                }
                exit(1);
            }
            None => {
                eprintln!("berryctl: desktop: empty reply");
                exit(1);
            }
        }
        None
    }
}

/// Read the boot collector snapshot and the same-generation TierReceipt from
/// the read-only policy-bind ops. No form name participates in this path.
fn caps_cmd(json: bool) {
    let auth = self_proc_h();
    if auth == 0 {
        eprintln!("berryctl: caps: no self process handle");
        exit(1);
    }
    let mut caps = HardwareCaps::zeroed();
    let mut receipt = TierReceipt::zeroed();
    let st_caps = berry_caps_read(auth, &mut caps);
    if st_caps != 0 {
        eprintln!("berryctl: caps: CAPS_READ failed {st_caps}");
        exit(1);
    }
    let st_receipt = berry_tier_receipt(auth, &mut receipt);
    if st_receipt != 0 {
        eprintln!("berryctl: caps: TIER_RECEIPT failed {st_receipt}");
        exit(1);
    }
    if json {
        println!(
            "{{\"schema\":\"berry.caps-receipt.v1\",\"gen\":{},\"caps\":{{\"nr_cpus\":{},\"max_cpu_capacity\":{},\"symmetric\":{},\"gpu\":{},\"power\":{},\"has_display\":{},\"ram_mib\":{},\"width_vp\":{},\"battery_mwh\":{},\"panel_hz\":{}}},\"receipt\":{{\"thermal\":{},\"battery_pct\":{},\"mem_pressure\":{},\"cpu\":{},\"memory\":{},\"gpu\":{},\"power\":{},\"screen\":{},\"effects\":{},\"max_refresh_hz\":{},\"target_fps_cap\":{},\"freeze_bg_strict\":{},\"sched_deep_idle\":{}}}}}",
            receipt.gen,
            caps.nr_cpus,
            caps.max_cpu_capacity,
            caps.is_symmetric_domains as u8,
            caps.gpu_kind as u8,
            caps.power_kind as u8,
            caps.has_display as u8,
            caps.ram_mib,
            caps.primary_width_vp,
            caps.battery_energy_mwh,
            caps.panel_max_hz,
            receipt.thermal_level,
            receipt.battery_pct,
            receipt.mem_pressure,
            receipt.cpu_tier,
            receipt.mem_tier,
            receipt.gpu_tier,
            receipt.power_tier,
            receipt.screen_tier,
            receipt.effects_tier,
            receipt.max_refresh_hz,
            receipt.target_fps_cap,
            receipt.freeze_bg_strict,
            receipt.sched_deep_idle,
        );
    } else {
        println!(
            "caps gen={} cpu={} mem={} gpu={} power={} screen={} effects={} ram_mib={} display={} width_vp={} panel_hz={} pressure(thermal={},battery_pct={},mem={})",
            receipt.gen,
            receipt.cpu_tier,
            receipt.mem_tier,
            receipt.gpu_tier,
            receipt.power_tier,
            receipt.screen_tier,
            receipt.effects_tier,
            caps.ram_mib,
            caps.has_display as u8,
            caps.primary_width_vp,
            caps.panel_max_hz,
            receipt.thermal_level,
            receipt.battery_pct,
            receipt.mem_pressure,
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let sub = args.get(1).map(String::as_str).unwrap_or("");
    if sub == "reload" {
        #[cfg(all(target_arch = "aarch64", target_env = "musl"))]
        {
            std::process::exit(arm64reload::run(&args[1..], &mut std::io::stdout()));
        }
        #[cfg(not(all(target_arch = "aarch64", target_env = "musl")))]
        {
            eprintln!("berryctl: reload is available on the ARM64 guest debug lane");
            exit(1);
        }
    }
    if sub == "ready" {
        if args.len() != 2 { eprintln!("usage: berryctl ready"); exit(2); }
        let ch = gift2_h();
        let mut frame = [0; svcctl::SVCCTL_FRAME_MAX];
        let (mut n, mut nh) = (frame.len(), 0);
        if ch != 0 && berry_channel_recv(ch, frame.as_mut_ptr(), &mut n, std::ptr::null_mut(), &mut nh) == 0 {
            if let Some(line) = berryctl::ready_output(&frame[..n]) {
                print!("{line}");
                exit(0);
            }
        }
        eprintln!("berryctl: no product boot snapshot");
        exit(1);
    }
    // `power` 早分支（桌面UX刀D）：走内核 PSCI SYSTEM_OFF（0x88），非
    // psproto RPC 面——无 svcmgr gift 亦可调（bsh 手跑档同形）。成功 =
    // 不归（整机退出）；失败 stderr 一行诊断 + exit 1（无 PSCI 拓扑
    // 诚实降级——「宿主工具栏 OFF」为唯一关机路的机器上如实报）。
    // `desktop <status|install|uninstall|start|stop>` 早分支（轮 07——客机桌面插拔
    // 客户端）：svcctl 帧协议（SVCCTL_MAGIC/OP_DESKTOP_PLUG），经 env 块
    // gift 查询对（bc/ps 同链拓扑——服务端 svcmgr serve）。回执单行
    // stdout（shell 设计 §3 铁律）；拒面 stderr 一行 + exit 1。
    if sub == "tree-query" {
        let rounds = args.get(2).map_or(Some(3), |x| x.parse::<u32>().ok());
        let cap = args.get(3).map_or(Some(103), |x| x.parse::<usize>().ok());
        let options = args.get(4..).unwrap_or(&[]);
        let (activate, focus) = match options {
            [a] if a == "--activate" => (true, false),
            [a] if a == "--focus" => (false, true),
            [a, b] if (a == "--activate" && b == "--focus") || (a == "--focus" && b == "--activate") => (true, true),
            _ => (false, false),
        };
        if matches!(args.get(4).map(String::as_str), Some("--text-edit" | "--probe-text-edit" | "--text-input")) {
            let Some(edit) = TreeTextEdit::from_args(&args) else {
                eprintln!("berryctl: tree-query --text-edit unsupported: signed mode 2 required"); exit(2);
            };
            if tree_query_cmd(3, 103, false, false, None, Some(edit), None).is_none() {
                eprintln!("berryctl: tree-query text-edit failed"); exit(1);
            }
            exit(0);
        }
        if matches!(options, [a] if a == "--swipe") && args[2] == "3" && args[3] == "103" {
            let Some(wire) = tree_signature() else { exit(2) };
            if tree_query_cmd(3, 103, false, false, None, None, Some(wire)).is_none() { exit(1); }
            exit(0);
        }
        let adjust = if let Some(action) = args.iter().find(|a| *a == "--adjust") {
            let Some(adjust) = TreeAdjust::from_args(&args) else {
                eprintln!("berryctl: tree-query {action} unsupported: production dispatch requires signed authorization");
                exit(2);
            };
            Some(adjust)
        } else { None };
        match (rounds, cap) {
            (Some(n @ 1..=3), Some(c @ 1..=tq::MAX_BYTES)) if options.is_empty() || n == 3 && (activate || focus || adjust.is_some()) => {
                if tree_query_cmd(n, c, activate, focus, adjust, None, None).is_none() {
                    eprintln!("berryctl: tree-query failed");
                    exit(1);
                }
                exit(0);
            }
            _ => { eprintln!("usage: berryctl tree-query [rounds] [probe-capacity] [--activate] [--focus] | tree-query 3 103 --adjust <auto|ID> <delta> | tree-query 3 103 --text-edit <auto|ID> <text> | tree-query 3 103 --text-input <auto|ID> <text>"); exit(2); }
        }
    }
    if sub == "desktop" {
        let _ = desktop_cmd(args.get(2).map(String::as_str).unwrap_or(""));
        exit(0);
    }
    // `desktop-steady` 早分支（轮 07 续片——稳态驱动形态：svcmgr 哨兵门内
    // spawn，收敛等待后四轮单帧往返；bsh 手跑亦可（需 gift 通道在位））。
    if sub == "desktop-steady" {
        desktop_steady_cmd();
        exit(0);
    }
    if sub == "desktop-online" {
        desktop_online_cmd();
        exit(0);
    }
    // `svcctl-reload` 早分支（轮 08 续片——受控重启驱动形态：svcmgr 哨兵
    // 门内 spawn，收敛等待后一帧 Restart 往返；bsh 手跑亦可（需通道在位））。
    if sub == "svcctl-reload" {
        svcctl_reload_cmd();
        exit(0);
    }
    if sub == "power" {
        let st = berry_sys::berry_power_off();
        eprintln!("berryctl: power off unsupported (st={st}) -- use host toolbar OFF");
        exit(1);
    }
    // `trace` 早分支（环读口刀雏形——powertop/trace 梯队首块＋TCG 降级
    // 频度观测仪器）：直调内核 0x84 op=2（power 先例位——非 psproto RPC、
    // 无 gift 依赖，bsh 手跑档亦可调）。`--json`（args[2] 位）= 本 CLI
    // `--json` 首件（shell设计 §3 铁律：纯净 stdout 单对象、诊断走
    // stderr、schema add-only）。不进 smoke boot 序列（零标记面）。
    if sub == "trace" {
        if args[2..].iter().any(|a| a == "--syscalls") {
            if args.len() == 5 && args[2] == "--syscalls" && args[3] == "--dump" {
                let n = args[4].parse::<usize>().unwrap_or(0);
                if (1..=berry_sys::SYSCALL_TRACE_MAX_CALLS).contains(&n) {
                    syscall_dump(n);
                    exit(0);
                }
            }
            if !args[2..].iter().any(|a| a == "--json") {
                eprintln!("usage: berryctl trace --syscalls (--dump N | --json RECEIPT)");
                exit(2);
            }
            let path = args[2..]
                .windows(2)
                .find(|w| w[0] == "--receipt")
                .map(|w| w[1].as_str())
                .or_else(|| {
                    args[2..]
                        .iter()
                        .find(|a| !a.starts_with('-'))
                        .map(String::as_str)
                });
            let Some(path) = path else {
                eprintln!("usage: berryctl trace --syscalls --json RECEIPT");
                exit(2);
            };
            let bytes = match std::fs::read(path) {
                Ok(bytes) => bytes,
                Err(err) => {
                    eprintln!("berryctl: trace receipt read failed: {err}");
                    exit(1);
                }
            };
            match berryctl::parse_syscall_trace_receipt(&bytes) {
                Ok(json) => println!("{json}"),
                Err(err) => {
                    eprintln!("berryctl: malformed syscall trace receipt: {err:?}");
                    exit(1);
                }
            }
            exit(0);
        }
        let json = args[2..].iter().any(|a| a == "--json");
        let force_v1 = args[2..].iter().any(|a| a == "--v1");
        trace_cmd(json, force_v1);
        exit(0);
    }
    // `powertop` 早分支（槽表读口刀雏形——「谁在挡住深睡」观测面）：直调
    // 内核 0x84 op=3（trace 先例位——非 psproto RPC、无 gift 依赖，bsh 手
    // 跑档亦可调）。默认单快照累计形；`-d <ms>` 差分形；`--json` day-one
    // 第二件（schema add-only）。不进 smoke boot 序列（零标记面）。
    if sub == "powertop" {
        powertop_cmd(&args[2..]);
        exit(0);
    }
    // `ps --json` 早分支（进程账读口刀雏形）：直调内核 0x84 op=4（trace/
    // powertop 先例位——非 psproto RPC、无 gift 依赖，bsh 手跑档亦可调）。
    // **仅 --json 截住**——bare `ps` 落回下方 RPC 族零改（BC ok/PS ok
    // 零滚结构性成立；svcmgr 面零碰）；--json day-one 第三件（schema
    // add-only）。不进 smoke boot 序列（零标记面）。
    if sub == "ps" && args[2..].iter().any(|a| a == "--json") {
        procstat_json_cmd();
        exit(0);
    }
    // `stats [--json]` 早分支（CP-14 消费面首件）：直调内核 0x64
    // `process_stats`（trace/powertop/ps --json 先例位——非 psproto RPC、
    // 无 gift 依赖，self_proc_h 自描述对即可）。默认人读单行；`--json`
    // 纯净 stdout 单对象（shell设计 §3 铁律；schema add-only）。
    if sub == "stats" {
        let json = args[2..].iter().any(|a| a == "--json");
        stats_cmd(json);
        exit(0);
    }
    if sub == "caps" {
        let json = args[2..].iter().any(|a| a == "--json");
        // Keep the host/static form renderer as an explicit compatibility
        // mode; the guest default is the live collector + receipt readout.
        if let Some(form) = args[2..]
            .windows(2)
            .find(|w| w[0] == "--form")
            .map(|w| w[1].as_str())
        {
            match berryctl::render_caps(form, json) {
                Some(line) => println!("{line}"),
                None => {
                    eprintln!("berryctl: unknown form `{form}`");
                    exit(2);
                }
            }
            exit(0);
        }
        caps_cmd(json);
        exit(0);
    }
    if sub == "forms" {
        let json = args[2..].iter().any(|a| a == "--json");
        println!("{}", berryctl::render_all_forms(json));
        exit(0);
    }
    let op: u8 = match sub {
        "ver" => OP_VER,
        "ps" => OP_PS_LIST,
        "mem" => OP_MEM,
        _ => {
            eprintln!("usage: berryctl ready|ver|ps|mem|power|trace[--json|--v1]|powertop|stats[--json]");
            exit(1);
        }
    };
    let h: Handle = gift2_h();
    if h == 0 {
        // 非本拓扑 spawn（bsh run 档/旧归档/手工拉起）——无查询端可用。
        eprintln!("berryctl: no svcmgr gift");
        exit(1);
    }
    // ① 发请求（1B 恰长；满 -EBUSY/空不足 -EAGAIN → 等 WRITABLE 重试
    // ——svcmgr send_retry 的 std 侧对称面，两码都续等）。
    let mut req = [0u8; 1];
    let rn = encode_request_op(&mut req, op);
    loop {
        let s = berry_channel_send(h, req.as_ptr(), rn, core::ptr::null(), 0);
        if s == 0 {
            break;
        }
        if s != BERRY_ERR_AGAIN && s != BERRY_ERR_BUSY {
            eprintln!("berryctl: send err {}", s);
            exit(1);
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_WRITABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
            eprintln!("berryctl: send timeout");
            exit(1);
        }
    }
    // ② 收应答（单帧；-EAGAIN → 等 READABLE；随行 handle 不在协议内——
    // 收下即弃）。
    let mut rep = [0u8; 256];
    let nb;
    loop {
        let mut n = rep.len();
        let mut hh = [0 as Handle; 6];
        let mut nh = hh.len();
        let s = berry_channel_recv(h, rep.as_mut_ptr(), &mut n, hh.as_mut_ptr(), &mut nh);
        if s == 0 {
            for i in 0..nh {
                // 多带 handle：丢弃勿用（P6 A-4 富余收口纪律的客户端面）。
                berry_handle_close(hh[i]);
            }
            nb = n;
            break;
        }
        if s != BERRY_ERR_AGAIN {
            eprintln!("berryctl: recv err {}", s);
            exit(1);
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_READABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
            eprintln!("berryctl: reply timeout");
            exit(1);
        }
    }
    // ③ 按 op 解析 + 渲染（畸形帧整体拒——psproto 执法）。
    match op {
        OP_VER => match parse_ver_reply(&rep, nb) {
            Some(v) => println!("ver {}", String::from_utf8_lossy(v)),
            None => {
                eprintln!("berryctl: bad ver reply");
                exit(1);
            }
        },
        OP_MEM => match parse_mem_reply(&rep, nb) {
            Some((vmos, total)) => println!("mem vmos={} bytes={}", vmos, total),
            None => {
                eprintln!("berryctl: bad mem reply");
                exit(1);
            }
        },
        _ => {
            // OP_PS_LIST：行渲染（ps bin 同面）。
            let mut rows: Vec<(Vec<u8>, u8, i32)> = Vec::new();
            if parse_reply(&rep, nb, |name, st, code| {
                rows.push((name.to_vec(), st, code))
            })
            .is_none()
            {
                eprintln!("berryctl: bad ps reply");
                exit(1);
            }
            for (name, st, code) in &rows {
                let name = String::from_utf8_lossy(name);
                if *st == STATE_EXITED {
                    println!("{} exited({})", name, code);
                } else if *st == STATE_ALIVE {
                    println!("{} alive", name);
                } else {
                    println!("{} spawnfail", name);
                }
            }
        }
    }
    exit(0);
}
