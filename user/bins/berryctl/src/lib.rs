//! berryctl 的纯函数面（宿主单测腿——svcmgr、gui-wmd、devmgr 先例）。
//!
//! 本体是 `src/main.rs`：musl 链 + berry-libc shim，宿主上编不出来（berry-libc 的 crt0 与
//! inline asm 在 macOS 宿主的单测构建里不过——`Cargo.toml` 把它按靶门控）。不碰内核调用的
//! 那一面放这里：内核快照的走读与聚合（环快照、进程账快照）、分位、JSON 字串转义，加六维能力
//! 分级（`caps`）与五形态（`forms`）的输出（后两样是基线 `a394f098f` 立的，同一个 lib；
//! 2026-12-09 晚并基时合到一处）。`src/main.rs` 只管取数、渲染与退出码。宿主上只建 lib 跑单测：
//! `cargo nextest run --manifest-path user/bins/berryctl/Cargo.toml --lib --target <host>`。

#![forbid(unsafe_code)]

#[cfg(any(test, target_env = "musl"))]
pub mod text_edit;

use berry_tierface::{
    classify, derive_policies, HardwareCaps, RuntimePressure, ShellKind,
};
use berry_sys::{
    procstat_hdr_read, procstat_row_read, ring_seg_read, rings_hdr_read, ProcStatHdrV1, ProcStatRecV1,
    RingSegV1, RingsHdrV1, RING_FAMILY_SWITCH, SwitchRec, WakeRec,
};
use berry_telface::syscall_trace::{
    decode_receipt, SyscallTraceDecodeError, SyscallTraceRecordV1, SYSCALL_TRACE_FLAG_OFF,
};

/// 环快照头的字节数（32B 头 + 每环 24B 段描述符——telface 钉板）。
pub const RINGS_HDR_BYTES: usize = 32;
/// 每环段描述符的字节数。
pub const RING_SEG_BYTES: usize = 24;
/// 一条切换记录的宽（v1 前缀域——条目区按段自述的 `rec_size` 步进，每条读它的头这么多字节）。
pub const SWITCH_REC_BYTES: usize = core::mem::size_of::<SwitchRec>();
/// 一条唤醒记录的宽（v1 前缀域，同上）。
pub const WAKE_REC_BYTES: usize = core::mem::size_of::<WakeRec>();
/// 进程账快照头与行的宽（40B 头 + 定宽 40B 行）。
pub const PROCSTAT_HDR_BYTES: usize = 40;
pub const PROCSTAT_REC_BYTES: usize = 40;

/// 环快照走读的几何错（调用方打一行诊断、退 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RingsGeom {
    /// 头放不下：快照只有这么多个字节，或头自述的 `hdr_bytes` 小于 32。
    Header(u32),
    /// 某族的记录比 v1 前缀域还窄——这样的快照读不了（读了对不上字段）。
    RecSize {
        /// 出错的段的族（`RingSegV1::family` 原值）。
        family: u32,
        /// 段自述的记录宽。
        rec_size: u32,
    },
}

impl RingsGeom {
    /// 诊断行（不含前缀）。
    pub fn line(&self) -> String {
        match *self {
            RingsGeom::Header(n) => format!("trace hdr_bytes {n} < {RINGS_HDR_BYTES}"),
            RingsGeom::RecSize { family, rec_size } => {
                format!("trace bad geom family={family} rs={rec_size}")
            }
        }
    }
}

/// 单段聚合（族内条目扫描一遍——人读形与 --json 同一具）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegAgg {
    /// 段描述符原值。
    pub seg: RingSegV1,
    /// switch 族：kind 四计数（Y/P/E/B——kind 域 0..=3）。
    pub kinds: [u64; 4],
    /// wake 族：reason 两计数（S/T）。
    pub reasons: [u64; 2],
    /// wake 族：延迟（vct−since_vct，周期）全样本，升序（分位用）。
    pub lat: Vec<u64>,
    /// wake 族：source 计数（首见序）。
    pub srcs: Vec<(u8, u64)>,
}

/// 一帧环快照的走读结果：头 + 各段聚合（快照序）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RingsSnap {
    /// 快照头。
    pub hdr: RingsHdrV1,
    /// 各段聚合。帧尾不完整的段弃掉（内核不会产——截尾在整条边界）。
    pub aggs: Vec<SegAgg>,
}

/// 记录里偏移 `o` 起的 8 字节 LE（调用方保证 `o + 8` 在记录的前缀域内）。
fn le_u64(rec: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(rec[o..o + 8].try_into().unwrap())
}

/// 环快照走读（段自描述走读律——与内核 ktest 对拍臂同一序）：32B 头 + 每环 24B 段描述符
/// + 变长载荷（V2 CPU 序段序 switch c0→c15→wake c0→c15、段内旧→新；V1 只导 c0/c1）。
/// 条目区按段自述的 `rec_size` 步进、每条读它的 v1 前缀域——记录加宽（尾追新域）照读，
/// 记录比前缀域窄回 [`RingsGeom::RecSize`]。非 switch 的族一律按唤醒记录读（现状两族）。
pub fn rings_parse(buf: &[u8]) -> Result<RingsSnap, RingsGeom> {
    let n = buf.len();
    if n < RINGS_HDR_BYTES {
        return Err(RingsGeom::Header(n as u32));
    }
    let mut hb = [0u8; RINGS_HDR_BYTES];
    hb.copy_from_slice(&buf[..RINGS_HDR_BYTES]);
    let hdr = rings_hdr_read(&hb);
    let mut cur = hdr.hdr_bytes as usize; // 按头自述锚走读
    if cur < RINGS_HDR_BYTES {
        return Err(RingsGeom::Header(hdr.hdr_bytes));
    }
    let mut aggs: Vec<SegAgg> = Vec::new();
    while cur + RING_SEG_BYTES <= n {
        let mut d = [0u8; RING_SEG_BYTES];
        d.copy_from_slice(&buf[cur..cur + RING_SEG_BYTES]);
        let seg: RingSegV1 = ring_seg_read(&d);
        let bytes = seg.count as usize * seg.rec_size as usize;
        if cur + RING_SEG_BYTES + bytes > n {
            break; // 防御：帧尾不完整段弃
        }
        // 条目区按段自述的 rec_size 步进；每条只读它的头「v1 前缀域」那么多字节
        // （switch 24B、wake 32B——telface 的 SwitchRec/WakeRec）。记录比前缀域窄
        // 的快照读不了（字段都对不上），整帧拒：读出半份对不上的数不如不读。
        let switch = seg.family == RING_FAMILY_SWITCH;
        let width = if switch { SWITCH_REC_BYTES } else { WAKE_REC_BYTES };
        if seg.count > 0 && (seg.rec_size as usize) < width {
            return Err(RingsGeom::RecSize { family: seg.family, rec_size: seg.rec_size });
        }
        let mut a = SegAgg { seg, kinds: [0; 4], reasons: [0; 2], lat: Vec::new(), srcs: Vec::new() };
        let body = &buf[cur + RING_SEG_BYTES..cur + RING_SEG_BYTES + bytes];
        for i in 0..seg.count as usize {
            let rec = &body[i * seg.rec_size as usize..][..width];
            if switch {
                let kind = rec[16] as usize;
                if kind < 4 {
                    a.kinds[kind] += 1;
                }
            } else {
                let reason = rec[28];
                let source = rec[29];
                if reason == berry_sys::REASON_SIGNALED {
                    a.reasons[0] += 1;
                } else if reason == berry_sys::REASON_TIMEOUT {
                    a.reasons[1] += 1;
                }
                let lat = le_u64(rec, 0).saturating_sub(le_u64(rec, 8));
                a.lat.push(lat);
                match a.srcs.iter_mut().find(|(s, _)| *s == source) {
                    Some((_, c)) => *c += 1,
                    None => a.srcs.push((source, 1)),
                }
            }
        }
        if !switch {
            a.lat.sort_unstable();
        }
        aggs.push(a);
        cur += RING_SEG_BYTES + bytes;
    }
    Ok(RingsSnap { hdr, aggs })
}

/// 分位（最近秩 ceil(p·m/100)，样本升序）——样本级精确秩（环内是明细条目非直方图）。
/// 样本空或 `cntfrq` 为 0 回 `None`。
pub fn percentile_ns(sorted: &[u64], p_num: u64, p_den: u64, cntfrq: u64) -> Option<u64> {
    if sorted.is_empty() || cntfrq == 0 || p_den == 0 {
        return None;
    }
    let m = sorted.len() as u64;
    let rank = (m * p_num + p_den - 1) / p_den; // ceil——≥1
    let idx = (rank - 1).min(m - 1) as usize;
    let ns = (sorted[idx] as u128) * 1_000_000_000u128 / cntfrq as u128;
    Some(ns.min(u64::MAX as u128) as u64)
}

/// 进程账快照走读的几何错（调用方打一行诊断、退 1）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcStatGeom {
    /// 头放不下：快照不足 40 字节。
    Short(usize),
    /// 头自述的几何不对：`hdr_bytes` 小于 40、`rec_size` 小于 40，或段区起点越过帧尾。
    BadGeom { hdr_bytes: u32, rec_size: u32 },
}

impl ProcStatGeom {
    /// 诊断行（不含前缀）。
    pub fn line(&self) -> String {
        match *self {
            ProcStatGeom::Short(n) => format!("ps short snap n={n}"),
            ProcStatGeom::BadGeom { hdr_bytes, rec_size } => {
                format!("ps bad geom hb={hdr_bytes} rs={rec_size}")
            }
        }
    }
}

/// 进程账快照走读：40B 头 + 定宽 40B 行 × 行数。行数 = 头 `rows` 与实写余量整行的 min
/// （返回值/头双自证）；行区按头 `rec_size` 步进，每行读它的头 40 字节。
pub fn procstat_parse(buf: &[u8]) -> Result<(ProcStatHdrV1, Vec<ProcStatRecV1>), ProcStatGeom> {
    let n = buf.len();
    if n < PROCSTAT_HDR_BYTES {
        return Err(ProcStatGeom::Short(n));
    }
    let mut hb = [0u8; PROCSTAT_HDR_BYTES];
    hb.copy_from_slice(&buf[..PROCSTAT_HDR_BYTES]);
    let hdr = procstat_hdr_read(&hb);
    let start = hdr.hdr_bytes as usize;
    let stride = hdr.rec_size as usize;
    if start < PROCSTAT_HDR_BYTES || stride < PROCSTAT_REC_BYTES || start > n {
        return Err(ProcStatGeom::BadGeom { hdr_bytes: hdr.hdr_bytes, rec_size: hdr.rec_size });
    }
    let rows_n = (hdr.rows as usize).min((n - start) / stride);
    let mut rows = Vec::with_capacity(rows_n);
    for i in 0..rows_n {
        let off = start + i * stride;
        let mut rb = [0u8; PROCSTAT_REC_BYTES];
        rb.copy_from_slice(&buf[off..off + PROCSTAT_REC_BYTES]);
        rows.push(procstat_row_read(&rb));
    }
    Ok((hdr, rows))
}

/// state 序数 → 字符串（0=Ready/1=Running/2=Blocked/3=Exited〔结构性不出现〕——域外诚实标
/// Unknown 不 panic）。
pub fn procstat_state_name(s: u8) -> &'static str {
    match s {
        0 => "Ready",
        1 => "Running",
        2 => "Blocked",
        3 => "Exited",
        _ => "Unknown",
    }
}

/// comm 零垫裁尾（`[u8; 8]` → 尾零剥除的字符串；非 UTF-8 字节 lossy——任务名是 ASCII，防御面）。
pub fn procstat_comm_str(comm: &[u8; 8]) -> std::borrow::Cow<'_, str> {
    let end = comm.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
    String::from_utf8_lossy(&comm[..end])
}

/// JSON 字串（带引号）：`"`、`\` 与 0x20 以下的控制字节转义，其余原样——`--json` 的「纯净
/// stdout 单对象」铁律靠它：任务名里混进一个引号，整份 JSON 就读不回来了。
pub fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn caps_for_form(form: &str) -> Option<HardwareCaps> {
    let mut hw = HardwareCaps::zeroed();
    match form {
        "headless" | "server-headless" => {
            hw.nr_cpus = 16;
            hw.max_cpu_capacity = 1024;
            hw.is_symmetric_domains = true;
            hw.ram_mib = 16384;
            hw.has_display = false;
            hw.gpu_kind = berry_tierface::GpuTier::G0None;
            hw.power_kind = berry_tierface::PowerTier::P0MainsServer;
            hw.shell_kind = ShellKind::None as u8;
        }
        "watch" => {
            hw.nr_cpus = 2;
            hw.max_cpu_capacity = 400;
            hw.ram_mib = 512;
            hw.has_display = true;
            hw.primary_width_vp = 240;
            hw.gpu_kind = berry_tierface::GpuTier::G1SwRaster;
            hw.power_kind = berry_tierface::PowerTier::P1MicroBattery;
            hw.battery_energy_mwh = 1500;
            hw.panel_max_hz = 60;
            hw.shell_kind = ShellKind::Watch as u8;
        }
        "phone" => {
            hw.nr_cpus = 8;
            hw.max_cpu_capacity = 1024;
            hw.is_symmetric_domains = false;
            hw.ram_mib = 4096;
            hw.has_display = true;
            hw.primary_width_vp = 360;
            hw.gpu_kind = berry_tierface::GpuTier::G3MidGpu;
            hw.power_kind = berry_tierface::PowerTier::P2MobileBattery;
            hw.battery_energy_mwh = 12000;
            hw.panel_max_hz = 60;
            hw.shell_kind = ShellKind::Phone as u8;
        }
        "tablet" => {
            hw.nr_cpus = 8;
            hw.max_cpu_capacity = 1024;
            hw.is_symmetric_domains = false;
            hw.ram_mib = 8192;
            hw.has_display = true;
            hw.primary_width_vp = 768;
            hw.gpu_kind = berry_tierface::GpuTier::G3MidGpu;
            hw.power_kind = berry_tierface::PowerTier::P3LargeBattery;
            hw.battery_energy_mwh = 32000;
            hw.panel_max_hz = 120;
            hw.shell_kind = ShellKind::Tablet as u8;
        }
        "desktop" => {
            hw.nr_cpus = 8;
            hw.max_cpu_capacity = 1024;
            hw.is_symmetric_domains = true;
            hw.ram_mib = 16384;
            hw.has_display = true;
            hw.primary_width_vp = 1280;
            hw.gpu_kind = berry_tierface::GpuTier::G4FlagshipGpu;
            hw.power_kind = berry_tierface::PowerTier::P0MainsServer;
            hw.panel_max_hz = 120;
            hw.shell_kind = ShellKind::Desktop as u8;
        }
        _ => return None,
    }
    Some(hw)
}

pub fn render_caps(form: &str, json: bool) -> Option<String> {
    let hw = caps_for_form(form)?;
    let base = classify(&hw);
    let pol = derive_policies(base, &RuntimePressure::nominal());
    if json {
        Some(format!(
            "{{\"schema\":\"berry.caps.v1\",\"form\":\"{}\",\"cpu\":\"{:?}\",\"memory\":\"{:?}\",\"gpu\":\"{:?}\",\"coupling\":\"{:?}\",\"power\":\"{:?}\",\"screen\":\"{:?}\",\"effects\":\"{:?}\",\"max_refresh_hz\":{},\"glass_passes\":{},\"spring_physics\":{}}}",
            form,
            pol.profile.cpu,
            pol.profile.memory,
            pol.profile.gpu,
            pol.profile.coupling,
            pol.profile.power,
            pol.profile.screen,
            pol.effects.tier,
            pol.screen.max_refresh_hz,
            pol.effects.glass_passes,
            pol.effects.spring_physics,
        ))
    } else {
        Some(format!(
            "form={} cpu={:?} mem={:?} gpu={:?} coupling={:?} power={:?} screen={:?} effects={:?} hz={} glass={} spring={}",
            form,
            pol.profile.cpu,
            pol.profile.memory,
            pol.profile.gpu,
            pol.profile.coupling,
            pol.profile.power,
            pol.profile.screen,
            pol.effects.tier,
            pol.screen.max_refresh_hz,
            pol.effects.glass_passes,
            pol.effects.spring_physics,
        ))
    }
}

pub fn render_all_forms(json: bool) -> String {
    let forms = ["server-headless", "watch", "phone", "tablet", "desktop"];
    if json {
        let items: Vec<String> = forms
            .iter()
            .filter_map(|f| render_caps(f, true))
            .collect();
        format!("{{\"schema\":\"berry.forms.v1\",\"forms\":[{}]}}", items.join(","))
    } else {
        forms
            .iter()
            .filter_map(|f| render_caps(f, false))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Host-safe parser for `berryctl trace --syscalls --json`.
///
/// The guest-facing `trace` scheduling-ring path remains in `main.rs`
/// unchanged.  This function only consumes a complete receipt file and uses
/// the add-only telface decoder, so malformed/truncated/trailing data produces
/// one error and no partial JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyscallTraceParseError {
    InvalidReceipt(SyscallTraceDecodeError),
}

pub fn parse_syscall_trace_receipt(bytes: &[u8]) -> Result<String, SyscallTraceParseError> {
    let receipt = decode_receipt(bytes).map_err(SyscallTraceParseError::InvalidReceipt)?;
    let mut out = String::with_capacity(256 + receipt.len() * 160);
    out.push_str("{\"schema\":\"berry.syscall-trace.v1\",\"trace\":\"");
    out.push_str(if receipt.header.flags & SYSCALL_TRACE_FLAG_OFF != 0 { "off" } else { "on" });
    out.push_str("\",\"events\":");
    out.push_str(&receipt.header.events.to_string());
    out.push_str(",\"dropped\":");
    out.push_str(&receipt.header.dropped.to_string());
    out.push_str(",\"seq_gap\":");
    out.push_str(&receipt.header.seq_gap.to_string());
    out.push_str(",\"predicate\":");
    out.push_str(&receipt.header.predicate.to_string());
    out.push_str(",\"records\":[");
    for (index, record) in receipt.iter().enumerate() {
        if index != 0 {
            out.push(',');
        }
        append_syscall_trace_record_json(&mut out, &record);
    }
    out.push_str("]}");
    Ok(out)
}

fn append_syscall_trace_record_json(out: &mut String, record: &SyscallTraceRecordV1) {
    out.push_str("{\"seq\":");
    out.push_str(&record.seq.to_string());
    out.push_str(",\"vct\":");
    out.push_str(&record.vct.to_string());
    out.push_str(",\"duration\":");
    out.push_str(&record.duration.to_string());
    out.push_str(",\"task_id\":");
    out.push_str(&record.task_id.to_string());
    out.push_str(",\"pid\":");
    out.push_str(&record.pid.to_string());
    out.push_str(",\"syscall_nr\":");
    out.push_str(&record.syscall_nr.to_string());
    out.push_str(",\"class\":");
    out.push_str(&record.class.to_string());
    out.push_str(",\"args\":[");
    for index in 0..record.arg_count as usize {
        if index != 0 {
            out.push(',');
        }
        if record.flags & (1u16 << index) != 0 {
            out.push_str("{\"redacted_hash\":\"");
            out.push_str(&format!("{:016x}", record.redacted_hash));
            out.push_str("\"}");
        } else {
            out.push_str(&record.args[index].to_string());
        }
    }
    out.push_str("],\"ret\":");
    out.push_str(&record.ret.to_string());
    out.push_str(",\"errno\":");
    out.push_str(&record.errno.to_string());
    out.push('}');
}

/// Report the supervisor's snapshot verbatim, without repeating its UART marker.
pub fn ready_output(snapshot: &[u8]) -> Option<String> {
    let mut line = [0; berry_svcctl::SVCCTL_FRAME_MAX];
    let n = berry_svcctl::product::render(snapshot, &mut line)?;
    Some(std::str::from_utf8(&line[..n]).ok()?.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_preserves_verdict_and_rejects_truncated_frames() {
        let frame = "UNREADY prod qemu-virt PROBE_FAILED vnet net:stack required pending server-headless absent none absent absent pending";
        assert_eq!(berry_svcctl::product::identity(frame), Some(("qemu-virt", "server-headless")));
        assert_eq!(ready_output(frame.as_bytes()).unwrap(), "state=UNREADY product=prod board=qemu-virt reason=PROBE_FAILED target=vnet cap=net:stack policy=required detail=pending form=server-headless screen=absent gpu=none appd=absent launcher=absent net=pending\n");
        for bad in [String::new(), frame.replace(" none", ""), format!("{frame}\n"), format!("{frame} extra")] {
            assert_eq!(ready_output(bad.as_bytes()), None);
        }
    }

    // 夹具照 telface 钉板的字节布局手装（不借它的 *_write——测试自己照规范
    // 编一遍，读写的对错不互相遮）。

    fn put32(out: &mut [u8], at: usize, v: u32) {
        out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    }
    fn put64(out: &mut [u8], at: usize, v: u64) {
        out[at..at + 8].copy_from_slice(&v.to_le_bytes());
    }

    /// 环快照头 32B：version@0、hdr_bytes@4、cntfrq@8、ring_len@16、ring_cpus@24。
    fn rings_hdr(hdr_bytes: u32) -> [u8; 32] {
        let mut h = [0u8; 32];
        put32(&mut h, 0, 1);
        put32(&mut h, 4, hdr_bytes);
        put64(&mut h, 8, 100);
        put64(&mut h, 16, 64);
        put64(&mut h, 24, 2);
        h
    }

    /// 段描述符 24B：family@0、cpu@4、total@8、count@16、rec_size@20。
    fn seg_desc(family: u32, cpu: u32, count: u32, rec_size: u32) -> [u8; 24] {
        let mut d = [0u8; 24];
        put32(&mut d, 0, family);
        put32(&mut d, 4, cpu);
        put64(&mut d, 8, 100);
        put32(&mut d, 16, count);
        put32(&mut d, 20, rec_size);
        d
    }

    /// 一帧：头区（32B；`hdr_bytes` 更大就补零到那么长）+ 逐段「描述符 + 载荷」。
    fn snap(hdr_bytes: u32, segs: &[(&[u8; 24], &[u8])]) -> Vec<u8> {
        let mut out = vec![0u8; (hdr_bytes as usize).max(RINGS_HDR_BYTES)];
        out[..32].copy_from_slice(&rings_hdr(hdr_bytes));
        for (d, payload) in segs {
            out.extend_from_slice(*d);
            out.extend_from_slice(*payload);
        }
        out
    }

    /// 一条切换记录（24B）：kind@16。
    fn switch_rec(kind: u8) -> Vec<u8> {
        let mut r = vec![0u8; 24];
        r[16] = kind;
        r
    }

    /// 一条唤醒记录（32B）：vct@0、since_vct@8、reason@28、source@29；延迟 = lat 个周期。
    fn wake_rec(lat: u64, reason: u8, source: u8) -> Vec<u8> {
        let mut r = vec![0u8; 32];
        put64(&mut r, 0, 1_000 + lat);
        put64(&mut r, 8, 1_000);
        r[28] = reason;
        r[29] = source;
        r
    }

    fn flat(parts: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for p in parts {
            out.extend_from_slice(p);
        }
        out
    }

    #[test]
    fn valid_snapshot_aggregates_both_families() {
        let sw = flat(&[switch_rec(0), switch_rec(1), switch_rec(3), switch_rec(9)]);
        let wk = flat(&[wake_rec(10, 1, 2), wake_rec(5, 2, 2), wake_rec(7, 2, 5)]);
        let buf = snap(32, &[
            (&seg_desc(0, 0, 4, 24), &sw),
            (&seg_desc(0, 1, 0, 24), &[]),
            (&seg_desc(1, 0, 3, 32), &wk),
        ]);
        let s = rings_parse(&buf).unwrap();
        assert_eq!((s.hdr.version, s.hdr.cntfrq, s.hdr.ring_len, s.hdr.ring_cpus), (1, 100, 64, 2));
        assert_eq!(s.aggs.len(), 3);
        let a = &s.aggs[0];
        assert_eq!((a.seg.family, a.seg.cpu, a.seg.total, a.seg.count, a.seg.rec_size), (0, 0, 100, 4, 24));
        assert_eq!(a.kinds, [1, 1, 0, 1], "kind 9 在四值域外，不计");
        assert!(a.lat.is_empty() && a.srcs.is_empty() && a.reasons == [0; 2]);
        let a = &s.aggs[1];
        assert_eq!((a.kinds, a.reasons, a.lat.len(), a.srcs.len()), ([0; 4], [0; 2], 0, 0), "空段");
        let a = &s.aggs[2];
        assert_eq!(a.reasons, [1, 2]);
        assert_eq!(a.lat, [5, 7, 10], "延迟升序");
        assert_eq!(a.srcs, [(2, 2), (5, 1)], "source 计数按首见序");
        assert_eq!(a.kinds, [0; 4]);
    }

    #[test]
    fn percentile_nearest_rank() {
        let lat = [5u64, 7, 10];
        assert_eq!(percentile_ns(&lat, 1, 2, 100), Some(70_000_000), "p50：ceil(3×1/2)=2 → 第 2 个");
        assert_eq!(percentile_ns(&lat, 9, 10, 100), Some(100_000_000), "p90：ceil(2.7)=3");
        assert_eq!(percentile_ns(&lat, 99, 100, 100), Some(100_000_000));
        assert_eq!(percentile_ns(&[5u64], 1, 2, 100), Some(50_000_000), "只有一个样本：各分位都是它");
        assert_eq!(percentile_ns(&[], 1, 2, 100), None);
        assert_eq!(percentile_ns(&lat, 1, 2, 0), None, "cntfrq 为 0");
        assert_eq!(percentile_ns(&[u64::MAX], 1, 1, 1), Some(u64::MAX), "换算饱和不回绕");
    }

    #[test]
    fn truncated_tail_segment_is_dropped() {
        let sw = flat(&[switch_rec(2), switch_rec(2)]);
        let mut buf = snap(32, &[(&seg_desc(0, 0, 2, 24), &sw)]);
        // 再接一段的描述符与半截载荷：弃。
        buf.extend_from_slice(&seg_desc(1, 0, 3, 32));
        buf.extend_from_slice(&vec![0u8; 40]);
        let s = rings_parse(&buf).unwrap();
        assert_eq!(s.aggs.len(), 1, "载荷不足整段的段弃掉");
        assert_eq!(s.aggs[0].kinds, [0, 0, 2, 0]);
        // 只剩段描述符、一字节载荷都没有：同样弃。
        let mut buf2 = snap(32, &[]);
        buf2.extend_from_slice(&seg_desc(1, 0, 1, 32));
        assert_eq!(rings_parse(&buf2).unwrap().aggs.len(), 0);
        // 差一个字节的段描述符：不动。
        let mut buf3 = snap(32, &[]);
        buf3.extend_from_slice(&seg_desc(1, 0, 0, 32)[..23]);
        assert_eq!(rings_parse(&buf3).unwrap().aggs.len(), 0);
    }

    #[test]
    fn short_or_bad_header_is_an_error() {
        assert_eq!(rings_parse(&[0u8; 31]), Err(RingsGeom::Header(31)));
        assert_eq!(rings_parse(&[]), Err(RingsGeom::Header(0)));
        let mut buf = snap(32, &[]);
        buf[..32].copy_from_slice(&rings_hdr(20));
        assert_eq!(rings_parse(&buf), Err(RingsGeom::Header(20)));
        // 恰好一个头、没有段：空结果，不是错。
        assert_eq!(rings_parse(&rings_hdr(32)).unwrap().aggs.len(), 0);
    }

    #[test]
    fn header_trailing_extension_is_honoured() {
        // 头自述 40：段区从 40 起（头尾追扩形锚），32..40 是尾追域。
        let sw = flat(&[switch_rec(1)]);
        let buf = snap(40, &[(&seg_desc(0, 0, 1, 24), &sw)]);
        let s = rings_parse(&buf).unwrap();
        assert_eq!(s.hdr.hdr_bytes, 40);
        assert_eq!(s.aggs.len(), 1);
        assert_eq!(s.aggs[0].kinds, [0, 1, 0, 0]);
    }

    #[test]
    fn narrow_records_are_an_error_not_a_panic() {
        // switch 族自述 16B/条、4 条：载荷 64B——按 24B 去读，第 4 条的 kind 落在载荷外。
        let payload = vec![0u8; 64];
        let buf = snap(32, &[(&seg_desc(0, 0, 4, 16), &payload)]);
        assert_eq!(rings_parse(&buf), Err(RingsGeom::RecSize { family: 0, rec_size: 16 }));
        // wake 族自述 24B/条、3 条：载荷 72B——按 32B 读，reason@28 落在第 3 条外。
        let payload = vec![0u8; 72];
        let buf = snap(32, &[(&seg_desc(1, 0, 3, 24), &payload)]);
        assert_eq!(rings_parse(&buf), Err(RingsGeom::RecSize { family: 1, rec_size: 24 }));
        // 空段自述 0：没有条目区要读，不算错。
        let buf = snap(32, &[(&seg_desc(1, 0, 0, 0), &[])]);
        assert_eq!(rings_parse(&buf).unwrap().aggs.len(), 1);
        // 出错的段在前面好段之后：整帧拒（半份读数不如不读）。
        let sw = flat(&[switch_rec(1)]);
        let bad = vec![0u8; 32];
        let buf = snap(32, &[(&seg_desc(0, 0, 1, 24), &sw), (&seg_desc(0, 1, 2, 16), &bad)]);
        assert_eq!(rings_parse(&buf), Err(RingsGeom::RecSize { family: 0, rec_size: 16 }));
    }

    #[test]
    fn wider_records_step_by_the_declared_width() {
        // 记录加宽到 32B（v1 字段是前缀、尾追新域）：步进按自述，字段仍读每条的头 24B。
        let mut wide = Vec::new();
        for kind in [1u8, 3, 0, 1] {
            let mut r = vec![0u8; 32];
            r[16] = kind;
            r[24] = 0xEE; // 尾追域：不是 v1 字段
            wide.extend_from_slice(&r);
        }
        let buf = snap(32, &[(&seg_desc(0, 0, 4, 32), &wide)]);
        let s = rings_parse(&buf).unwrap();
        assert_eq!(s.aggs[0].kinds, [1, 2, 0, 1]);
        // 唤醒记录加宽到 48B：同理，每条读头 32B。
        let mut wide = Vec::new();
        for (lat, reason, source) in [(10u64, 1u8, 2u8), (3, 2, 2), (8, 1, 5), (1, 7, 5)] {
            let mut r = vec![0u8; 48];
            r[..32].copy_from_slice(&wake_rec(lat, reason, source));
            wide.extend_from_slice(&r);
        }
        let buf = snap(32, &[(&seg_desc(1, 0, 4, 48), &wide)]);
        let a = &rings_parse(&buf).unwrap().aggs[0];
        assert_eq!(a.reasons, [2, 1], "reason 7 在两值域外，不计");
        assert_eq!(a.lat, [1, 3, 8, 10]);
        assert_eq!(a.srcs, [(2, 2), (5, 2)]);
    }

    #[test]
    fn geometry_error_lines() {
        let e = RingsGeom::RecSize { family: 1, rec_size: 24 };
        assert_eq!(e.line(), "trace bad geom family=1 rs=24");
        assert_eq!(RingsGeom::Header(31).line(), "trace hdr_bytes 31 < 32");
        assert_eq!(ProcStatGeom::Short(39).line(), "ps short snap n=39");
        assert_eq!(ProcStatGeom::BadGeom { hdr_bytes: 40, rec_size: 32 }.line(), "ps bad geom hb=40 rs=32");
    }

    // ---- 进程账 ----

    /// 一行 40B：comm@0..8、name_id@8、state@12、kern@13、home_cpu@14、intent@15、
    /// cpu_ticks@16、switches@24、wakes@32。
    fn prow(comm: &[u8; 8], state: u8, cpu_ticks: u64) -> Vec<u8> {
        let mut r = vec![0u8; 40];
        r[..8].copy_from_slice(comm);
        put32(&mut r, 8, 7);
        r[12] = state;
        r[14] = 1;
        put64(&mut r, 16, cpu_ticks);
        put64(&mut r, 24, 3);
        put64(&mut r, 32, 4);
        r
    }

    /// 进程账快照：头 40B（version@0、hdr_bytes@4、rec_size@8、rows@12、seen@16、
    /// cntfrq@24、now_vct@32）+ 行区。
    fn psnap(hdr_bytes: u32, rec_size: u32, rows: u32, body: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; (hdr_bytes as usize).max(PROCSTAT_HDR_BYTES)];
        put32(&mut b, 0, 1);
        put32(&mut b, 4, hdr_bytes);
        put32(&mut b, 8, rec_size);
        put32(&mut b, 12, rows);
        put32(&mut b, 16, rows);
        put64(&mut b, 24, 100);
        put64(&mut b, 32, 55);
        b.extend_from_slice(body);
        b
    }

    #[test]
    fn procstat_rows_follow_the_header() {
        let body = flat(&[prow(b"bsh\0\0\0\0\0", 1, 11), prow(b"svcmgr\0\0", 2, 22)]);
        let buf = psnap(40, 40, 2, &body);
        let (h, rows) = procstat_parse(&buf).unwrap();
        assert_eq!((h.version, h.rows, h.seen, h.cntfrq, h.now_vct), (1, 2, 2, 100, 55));
        assert_eq!(rows.len(), 2);
        assert_eq!(procstat_comm_str(&rows[0].comm), "bsh");
        assert_eq!(procstat_comm_str(&rows[1].comm), "svcmgr");
        assert_eq!((rows[0].name_id, rows[0].state, rows[0].home_cpu, rows[0].cpu_ticks), (7, 1, 1, 11));
        assert_eq!((rows[1].state, rows[1].switches, rows[1].wakes), (2, 3, 4));
        assert_eq!(procstat_state_name(0), "Ready");
        assert_eq!(procstat_state_name(2), "Blocked");
        assert_eq!(procstat_state_name(3), "Exited");
        assert_eq!(procstat_state_name(9), "Unknown");
    }

    #[test]
    fn procstat_row_count_is_self_proved_by_the_frame() {
        // 头说 5 行、帧里只有 2 行的载荷：按帧走。
        let body = flat(&[prow(b"a\0\0\0\0\0\0\0", 0, 1), prow(b"b\0\0\0\0\0\0\0", 0, 2)]);
        let (_, rows) = procstat_parse(&psnap(40, 40, 5, &body)).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].cpu_ticks, 2);
        // 帧里多出行（头说 1 行、给了 3 行）：按头走。
        let (_, rows) = procstat_parse(&psnap(40, 40, 1, &body)).unwrap();
        assert_eq!(rows.len(), 1);
        // 头说 0 行：空。
        let (h, rows) = procstat_parse(&psnap(40, 40, 0, &[])).unwrap();
        assert_eq!((h.rows, rows.len()), (0, 0));
        // 头尾追扩：头自述 48，行区从 48 起。
        let body = flat(&[prow(b"a\0\0\0\0\0\0\0", 0, 9)]);
        let (_, rows) = procstat_parse(&psnap(48, 40, 1, &body)).unwrap();
        assert_eq!((rows.len(), rows[0].cpu_ticks), (1, 9));
    }

    #[test]
    fn procstat_bad_geometry_is_an_error() {
        assert_eq!(procstat_parse(&[0u8; 39]), Err(ProcStatGeom::Short(39)));
        assert_eq!(procstat_parse(&[]), Err(ProcStatGeom::Short(0)));
        let body = flat(&[prow(b"a\0\0\0\0\0\0\0", 0, 1)]);
        assert_eq!(procstat_parse(&psnap(40, 32, 1, &body)), Err(ProcStatGeom::BadGeom { hdr_bytes: 40, rec_size: 32 }));
        assert_eq!(procstat_parse(&psnap(20, 40, 1, &body)), Err(ProcStatGeom::BadGeom { hdr_bytes: 20, rec_size: 40 }));
        // 段区起点越过帧尾。
        let body = flat(&[prow(b"a\0\0\0\0\0\0\0", 0, 1)]);
        let mut buf = psnap(40, 40, 1, &body);
        buf.truncate(44);
        put32(&mut buf, 4, 60);
        assert_eq!(procstat_parse(&buf), Err(ProcStatGeom::BadGeom { hdr_bytes: 60, rec_size: 40 }));
    }

    #[test]
    fn procstat_wider_rows_step_by_the_declared_width() {
        let mut w1 = prow(b"a\0\0\0\0\0\0\0", 0, 1);
        w1.extend_from_slice(&[0xEEu8; 8]);
        let mut w2 = prow(b"b\0\0\0\0\0\0\0", 0, 2);
        w2.extend_from_slice(&[0xEEu8; 8]);
        let body = flat(&[w1, w2]);
        let (_, rows) = procstat_parse(&psnap(40, 48, 2, &body)).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!((procstat_comm_str(&rows[0].comm).as_ref(), rows[0].cpu_ticks), ("a", 1));
        assert_eq!((procstat_comm_str(&rows[1].comm).as_ref(), rows[1].cpu_ticks), ("b", 2));
    }

    #[test]
    fn comm_string_trims_trailing_zeros_only() {
        assert_eq!(procstat_comm_str(b"12345678"), "12345678");
        assert_eq!(procstat_comm_str(b"a\0b\0\0\0\0\0"), "a\0b");
        assert_eq!(procstat_comm_str(b"\0\0\0\0\0\0\0\0"), "");
        assert_eq!(procstat_comm_str(&[0xFF, b'a', 0, 0, 0, 0, 0, 0]), "\u{FFFD}a", "非 UTF-8 字节 lossy");
    }

    // ---- JSON ----

    #[test]
    fn json_string_escapes_what_would_break_the_object() {
        assert_eq!(json_string("bsh"), "\"bsh\"");
        assert_eq!(json_string(""), "\"\"");
        assert_eq!(json_string("a\"b"), "\"a\\\"b\"");
        assert_eq!(json_string("a\\b"), "\"a\\\\b\"");
        assert_eq!(json_string("a\nb\tc\rd"), "\"a\\nb\\tc\\rd\"");
        assert_eq!(json_string("\u{1}\u{1F}"), "\"\\u0001\\u001f\"");
        assert_eq!(json_string("\u{7F}"), "\"\u{7F}\"", "DEL 不是 0x20 以下，原样");
        assert_eq!(json_string("设置"), "\"设置\"", "多字节原样");
        assert_eq!(json_string("a\u{FFFD}b"), "\"a\u{FFFD}b\"");
        // 任务名里混进引号或反斜杠：整份对象还读得回来。
        let mut comm = [0u8; 8];
        comm[..3].copy_from_slice(b"a\"b");
        assert_eq!(json_string(&procstat_comm_str(&comm)), "\"a\\\"b\"");
        comm[..3].copy_from_slice(b"a\\b");
        assert_eq!(json_string(&procstat_comm_str(&comm)), "\"a\\\\b\"");
    }

    // —— caps/forms（基线 a394f098f 带进来的那一条；此前 test-host 里没有它的腿）——
    #[test]
    fn five_forms_render_valid_json_and_enforce_tiers() {
        let h = render_caps("server-headless", true).unwrap();
        assert!(h.contains("\"gpu\":\"G0None\""));
        assert!(h.contains("\"spring_physics\":false"));

        let w = render_caps("watch", true).unwrap();
        assert!(w.contains("\"spring_physics\":false"));
        assert!(w.contains("\"glass_passes\":0"));

        let d = render_caps("desktop", true).unwrap();
        assert!(d.contains("\"spring_physics\":true"));
        assert!(d.contains("\"max_refresh_hz\":120"));

        let all = render_all_forms(true);
        assert!(all.contains("\"schema\":\"berry.forms.v1\""));
        assert!(all.contains("server-headless"));
        assert!(all.contains("desktop"));
        assert!(render_caps("invalid", false).is_none());
    }

    #[test]
    fn syscall_trace_receipt_parser_is_host_safe_and_redacted() {
        use berry_telface::syscall_trace::{
            SyscallTraceArg, SyscallTraceRecordV1, SyscallTraceRing, SYSCALL_CLASS_CHANNEL,
        };
        let mut ring = SyscallTraceRing::<2>::new();
        ring.set_enabled(true);
        ring.push(
            SyscallTraceRecordV1::new(
                55,
                4,
                0x1000,
                7,
                0x40,
                SYSCALL_CLASS_CHANNEL as u16,
                &[SyscallTraceArg::scalar(9), SyscallTraceArg::redacted_bytes(b"user-buffer")],
                -1,
                5,
            )
            .unwrap(),
        );
        let mut bytes = vec![0u8; SyscallTraceRing::<2>::receipt_len()];
        let n = ring.encode_receipt(&mut bytes).unwrap();
        let json = parse_syscall_trace_receipt(&bytes[..n]).unwrap();
        assert!(json.starts_with("{\"schema\":\"berry.syscall-trace.v1\""));
        assert!(json.contains("\"events\":1"));
        assert!(json.contains("\"redacted_hash\":\""));
        assert!(!json.contains("user-buffer"));
        let mut trailing = bytes[..n].to_vec();
        trailing.push(0);
        assert!(parse_syscall_trace_receipt(&trailing).is_err());
    }
}
