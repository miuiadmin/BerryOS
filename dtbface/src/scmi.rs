//! SCMI（Arm System Control and Management Interface）面：DT 节点解析 + 纯协议律（消息头、状态码、
//! PERFORMANCE 域报文）。传输层（shmem / smccc / mbox）与真机握手是 K4 后续；这里先把固件会校验的
//! 位域钉死——PSCI 层四处"绿着错"的教训：QEMU 不校验的位，先按规范表钉。

/// 消息类型（header bits[17:16]）。
pub const MSG_TYPE_COMMAND: u8 = 0;
pub const MSG_TYPE_NOTIFICATION: u8 = 1;
/// BASE 协议号。
pub const PROTOCOL_BASE: u8 = 0x10;
/// PERFORMANCE 协议号（SCMI 2.0 表）。
pub const PROTOCOL_PERF: u8 = 0x13;
/// PERFORMANCE 协议消息号（SCMI 2.0 §7）。
pub const PERF_PROTOCOL_ATTRIBUTES: u8 = 0x1;
pub const PERF_DOMAIN_ATTRIBUTES: u8 = 0x3;
pub const PERF_LEVEL_GET: u8 = 0x4;
pub const PERF_LEVEL_SET: u8 = 0x5;
pub const PERF_LIMITS_GET: u8 = 0x6;
pub const PERF_LIMITS_SET: u8 = 0x7;

/// 消息头（SCMI 2.0 §4.1.1 表）：bits[27:18] token、bits[17:16] msg_type、bits[15:8] protocol_id、
/// bits[7:0] message_id；bits[31:29] 接口 id 保留 0。
pub const fn msg_header(msg_type: u8, protocol_id: u8, message_id: u8, token: u16) -> u32 {
    ((token as u32) & 0x3FF) << 18 | ((msg_type as u32) & 0x3) << 16 | (protocol_id as u32) << 8 | message_id as u32
}

/// 拆消息头 → (msg_type, protocol_id, message_id, token)。
pub const fn header_parse(header: u32) -> (u8, u8, u8, u16) {
    (
        ((header >> 16) & 0x3) as u8,
        (header >> 8) as u8,
        header as u8,
        ((header >> 18) & 0x3FF) as u16,
    )
}

/// SCMI 状态码（§4.1.3 表，返值 32 位有符号）。
pub const STATUS_SUCCESS: i32 = 0;
pub const STATUS_NOT_SUPPORTED: i32 = -1;
pub const STATUS_INVALID_PARAMETERS: i32 = -2;
pub const STATUS_DENIED: i32 = -3;
pub const STATUS_NOT_FOUND: i32 = -4;
pub const STATUS_OUT_OF_RANGE: i32 = -5;
pub const STATUS_BUSY: i32 = -6;
pub const STATUS_COMMS_ERROR: i32 = -7;
pub const STATUS_GENERIC_ERROR: i32 = -8;
pub const STATUS_HARDWARE_ERROR: i32 = -9;
pub const STATUS_PROTOCOL_ERROR: i32 = -10;

/// 状态码 → 名（未知返 "SCMI?"）。
pub const fn status_name(code: i32) -> &'static str {
    match code {
        0 => "SUCCESS",
        -1 => "NOT_SUPPORTED",
        -2 => "INVALID_PARAMETERS",
        -3 => "DENIED",
        -4 => "NOT_FOUND",
        -5 => "OUT_OF_RANGE",
        -6 => "BUSY",
        -7 => "COMMS_ERROR",
        -8 => "GENERIC_ERROR",
        -9 => "HARDWARE_ERROR",
        -10 => "PROTOCOL_ERROR",
        _ => "SCMI?",
    }
}

/// PERF_LEVEL_SET 报文体（§7.5）：domain_id、performance_level。
pub const fn perf_level_set_payload(domain_id: u32, level: u32) -> [u32; 2] {
    [domain_id, level]
}

/// PERF_LIMITS_SET 报文体（§7.7）：domain_id、performance_range_max、performance_range_min。
pub const fn perf_limits_set_payload(domain_id: u32, range_max: u32, range_min: u32) -> [u32; 3] {
    [domain_id, range_max, range_min]
}

/// PERF_LIMITS_GET / LIMITS_SET 返回体（状态之后）：range_max、range_min。
pub fn perf_limits_parse(resp_words: &[u32]) -> Option<(u32, u32)> {
    Some((*resp_words.first()?, *resp_words.get(1)?))
}

// ── 共享内存通道布局（Linux `arm_scmi/shmem.c` v6.6 核对；SCMI 2.0 §4.1.2 同）────────────
// reserved @0x00 | channel_status @0x04 | reserved[2] @0x08 | flags @0x10 | length @0x14 |
// msg_header @0x18 | msg_payload @0x1C（响应：payload[0] = 32 位状态码，之后是返回体）。
// length 计的是 header + payload 的字节数。通道状态：**FREE = BIT(0) = 1、BUSY = 0、ERROR = BIT(1) = 2**
//（规范原表——记忆里的 FREE=0/BUSY=1 是反的，Linux 源码核对后钉）。
pub const SHMEM_OFF_STATUS: usize = 0x04;
pub const SHMEM_OFF_FLAGS: usize = 0x10;
pub const SHMEM_OFF_LENGTH: usize = 0x14;
pub const SHMEM_OFF_HEADER: usize = 0x18;
pub const SHMEM_OFF_PAYLOAD: usize = 0x1C;
/// 通道最小长：头 + 至少一个状态字。
pub const SHMEM_MIN_LEN: usize = SHMEM_OFF_PAYLOAD + 4;
pub const CHAN_FREE: u32 = 1 << 0;
pub const CHAN_BUSY: u32 = 0;
pub const CHAN_ERROR: u32 = 1 << 1;
/// 命令 token 下限：0 保留（Linux 只用 1..=1023）。
pub const TOKEN_MIN: u16 = 1;

fn wr32(buf: &mut [u8], off: usize, v: u32) -> Option<()> {
    let d = buf.get_mut(off..off.checked_add(4)?)?;
    d.copy_from_slice(&v.to_le_bytes());
    Some(())
}

fn rd32(buf: &[u8], off: usize) -> Option<u32> {
    let d = buf.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([d[0], d[1], d[2], d[3]]))
}

/// 读通道状态字（短缓冲 None）。
pub fn shmem_status(buf: &[u8]) -> Option<u32> {
    rd32(buf, SHMEM_OFF_STATUS)
}

/// 写通道状态字（短缓冲 None）。
pub fn shmem_set_status(buf: &mut [u8], status: u32) -> Option<()> {
    wr32(buf, SHMEM_OFF_STATUS, status)
}

/// 写一条消息：length = 4 + 4·n、header、payload 小端；返写入的 length。装不下（缓冲不足）→ None，
/// **不写半截**（先校验再落笔）。不动通道状态（调用方管 FREE/BUSY 序）。
pub fn shmem_write_msg(buf: &mut [u8], header: u32, payload: &[u32]) -> Option<usize> {
    let len = SHMEM_OFF_HEADER + 4 + payload.len() * 4;
    if buf.len() < len {
        return None;
    }
    wr32(buf, SHMEM_OFF_LENGTH, len as u32)?;
    wr32(buf, SHMEM_OFF_HEADER, header)?;
    for (i, w) in payload.iter().enumerate() {
        wr32(buf, SHMEM_OFF_PAYLOAD + i * 4, *w)?;
    }
    Some(len)
}

/// 返回体定长词数（够 LIMITS/LEVEL/DOMAIN_ATTRIBUTES 的返回体；多余截掉）。
pub const SHMEM_BODY_WORDS: usize = 8;

/// 读响应：length 须 ≥ 头 + 4（状态字）且在缓冲内；返回 (echo 的消息头, 状态码, 返回体词, 有效词数)。
/// 逐字拼装、不对齐假设。
pub fn shmem_read_response(buf: &[u8]) -> Option<(u32, i32, [u32; SHMEM_BODY_WORDS], usize)> {
    let len = rd32(buf, SHMEM_OFF_LENGTH)? as usize;
    if len < SHMEM_OFF_PAYLOAD + 4 || buf.len() < len {
        return None;
    }
    let header = rd32(buf, SHMEM_OFF_HEADER)?;
    let status = rd32(buf, SHMEM_OFF_PAYLOAD)? as i32;
    let total = (len - SHMEM_OFF_PAYLOAD - 4) / 4;
    let mut body = [0u32; SHMEM_BODY_WORDS];
    for (i, slot) in body.iter_mut().enumerate() {
        *slot = rd32(buf, SHMEM_OFF_PAYLOAD + 4 + i * 4).unwrap_or(0);
    }
    Some((header, status, body, total.min(SHMEM_BODY_WORDS)))
}

// ── token 分配与同步消息对拍律 ─────────────────────────────────────────────────────

/// token 池：10 位 0..=1023，0 保留；单 agent 串行用——分配 = 下一个未用的 ≥ 1 值（回卷），
/// 释放只清位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenPool {
    used: [u32; 32], // 1024 位
    next: u16,
}

impl TokenPool {
    pub const EMPTY: Self = Self { used: [0; 32], next: TOKEN_MIN };

    pub fn alloc(&mut self) -> Option<u16> {
        for _ in 0..1023 {
            let t = self.next;
            self.next = if t >= 1023 { TOKEN_MIN } else { t + 1 };
            let bit = 1u32 << (t % 32);
            if t >= TOKEN_MIN && (self.used[(t / 32) as usize] & bit) == 0 {
                self.used[(t / 32) as usize] |= bit;
                return Some(t);
            }
        }
        None
    }

    pub fn release(&mut self, t: u16) {
        if t >= TOKEN_MIN && t <= 1023 {
            self.used[(t / 32) as usize] &= !(1 << (t % 32));
        }
    }

    pub fn in_use(&self, t: u16) -> bool {
        t >= TOKEN_MIN && t <= 1023 && self.used[(t / 32) as usize] & (1 << (t % 32)) != 0
    }
}

/// 同步消息对拍律：响应头须回显请求的 token、protocol_id、message_id；msg_type 任意（固件多回 0）。
pub const fn response_matches(req_header: u32, resp_header: u32) -> bool {
    let r = header_parse(req_header);
    let e = header_parse(resp_header);
    r.3 == e.3 && r.1 == e.1 && r.2 == e.2
}

// ── 同步消息交换（Linux `smc.c` smc_send_message + `shmem.c` tx_prepare 的序）──────────

/// 同步交换的失败面。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExchangeError {
    /// 通道一直不 FREE（轮询上限）。
    ChannelBusy,
    /// 通道进了 ERROR 位。
    ChannelError,
    /// 传输调用本身失败（SMC 返 NOT_SUPPORTED 等）。
    Transport,
    /// 响应头不是本请求的回显（token/proto/id）。
    EchoMismatch,
    /// 响应 length/缓冲坏。
    BadResponse,
}

/// 一次同步交换（通道须已映射到 `buf`；传输用闭包注入，便于无硬件钉序）：
/// 等 FREE → 写消息 → 置 BUSY → `call` →（传输不自带完成时）等 FREE → 读响应 → 对拍 → 清 FREE。
/// `call` 返 false = 传输失败；`poll_status` 每次给当前状态字（None 当没醒）。`max_poll` 是两次等待
/// 各自的上限。成功返 (状态码, 返回体, 有效词数)。
pub fn sync_exchange(
    buf: &mut [u8],
    header: u32,
    payload: &[u32],
    call: impl FnOnce(&mut [u8], u16) -> bool,
    poll_status: impl FnMut(&[u8]) -> Option<u32>,
    max_poll: u32,
) -> Result<(i32, [u32; SHMEM_BODY_WORDS], usize), ExchangeError> {
    let mut poll = poll_status;
    wait_free(buf, &mut poll, max_poll)?;
    let token = header_parse(header).3;
    if shmem_write_msg(buf, header, payload).is_none() {
        return Err(ExchangeError::BadResponse);
    }
    shmem_set_status(buf, CHAN_BUSY);
    if !call(buf, token) {
        shmem_set_status(buf, CHAN_FREE);
        return Err(ExchangeError::Transport);
    }
    wait_free(buf, &mut poll, max_poll)?;
    let (echo, status, body, n) = shmem_read_response(buf).ok_or(ExchangeError::BadResponse)?;
    shmem_set_status(buf, CHAN_FREE);
    if !response_matches(header, echo) {
        return Err(ExchangeError::EchoMismatch);
    }
    Ok((status, body, n))
}

fn wait_free(buf: &[u8], poll: &mut impl FnMut(&[u8]) -> Option<u32>, max_poll: u32) -> Result<(), ExchangeError> {
    for _ in 0..max_poll {
        match poll(buf).or_else(|| shmem_status(buf)) {
            Some(st) if st & CHAN_ERROR != 0 => return Err(ExchangeError::ChannelError),
            Some(st) if st & CHAN_FREE != 0 => return Ok(()),
            _ => {}
        }
    }
    Err(ExchangeError::ChannelBusy)
}

// ── SMC 传输的寄存器约定（Linux `smc.c` v6.6 smc_send_message 核对）────────────────────

/// SMC 传输的调用参数：x0 = `arm,smc-id`（无 → None，这条传输不可用）；带 `arm,scmi-smc-param` 时
/// x1 = shmem 物理地址 >> 12（4K 页号）、x2 = 页内偏移（pa & 0xFFF），否则 x1 = x2 = 0（Linux 的
/// param_page/offset 缺省为 0，照样传）。x3..x7 = 0。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SmcCallArgs {
    pub fnid: u32,
    pub x1_page: u32,
    pub x2_offset: u32,
}

pub const SHMEM_SHIFT: u32 = 12;
pub const SHMEM_SIZE: u32 = 1 << SHMEM_SHIFT;

pub fn smc_call_args(info: &ScmiInfo, shmem_pa: u64) -> Option<SmcCallArgs> {
    let fnid = info.smc_id?;
    let (x1_page, x2_offset) = if info.smc_param {
        // 页号超 32 位（pa ≥ 2^44）：SMCCC 的 x1 按 32 位截——静默截成低页号会写到别人的页，拒。
        let page = shmem_pa >> SHMEM_SHIFT;
        if page > u64::from(u32::MAX) {
            return None;
        }
        (page as u32, (shmem_pa as u32) & (SHMEM_SIZE - 1))
    } else {
        (0, 0)
    };
    Some(SmcCallArgs { fnid, x1_page, x2_offset })
}

/// SMC 返回 a0：Linux 只认 0 为成功，非零一律按 NOT_SUPPORTED 处理（"Only SMCCC_RET_NOT_SUPPORTED is valid error code"）。
pub const fn smc_result_ok(a0: u64) -> bool {
    a0 == 0
}

// ── PERFORMANCE 协议属性解析（Linux `perf.c` v6.6 核对）──────────────────────────────

/// PROTOCOL_ATTRIBUTES 返回体第一词：[15:0] 域数、[31:25] 能力位。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerfProtoAttrs {
    pub num_domains: u16,
    pub set_limits: bool,        // BIT(31)
    pub set_level: bool,         // BIT(30)
    pub limit_notify: bool,      // BIT(29)
    pub level_notify: bool,      // BIT(28)
    pub fastchannels: bool,      // BIT(27)
    pub extended_names: bool,    // BIT(26)
    pub level_indexing: bool,    // BIT(25)
}

pub fn perf_protocol_attrs(words: &[u32]) -> Option<PerfProtoAttrs> {
    let a = *words.first()?;
    Some(PerfProtoAttrs {
        num_domains: (a & 0xFFFF) as u16,
        set_limits: a & (1 << 31) != 0,
        set_level: a & (1 << 30) != 0,
        limit_notify: a & (1 << 29) != 0,
        level_notify: a & (1 << 28) != 0,
        fastchannels: a & (1 << 27) != 0,
        extended_names: a & (1 << 26) != 0,
        level_indexing: a & (1 << 25) != 0,
    })
}

/// DOMAIN_ATTRIBUTES 返回体：attributes、rate_limit_us、sustained_freq_khz、sustained_perf_level、name[16]。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerfDomainAttrs {
    pub attributes: u32,
    pub rate_limit_us: u32,
    pub sustained_freq_khz: u32,
    pub sustained_perf_level: u32,
    pub name: [u8; 16],
}

pub fn perf_domain_attrs(body: &[u32], n: usize) -> Option<PerfDomainAttrs> {
    if n < 8 {
        return None;
    }
    let mut name = [0u8; 16];
    for i in 0..4 {
        name[i * 4..i * 4 + 4].copy_from_slice(&body[4 + i].to_le_bytes());
    }
    Some(PerfDomainAttrs {
        attributes: body[0],
        rate_limit_us: body[1],
        sustained_freq_khz: body[2],
        sustained_perf_level: body[3],
        name,
    })
}

/// 域名（NUL 截断、去尾空格）。
pub fn perf_domain_name(a: &PerfDomainAttrs) -> &str {
    let end = a.name.iter().position(|&b| b == 0).unwrap_or(a.name.len());
    core::str::from_utf8(&a.name[..end]).unwrap_or("").trim_end()
}

/// PERF_LEVEL_SET / LIMITS 用的 OPP 行（DESCRIBE_LEVELS 返回体条目，Linux perf.c v6.6：
/// perf_val、power、transition_latency_us(u16)+reserved；v4（协议 ≥ 4）条目多 indicative_freq + level_index）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerfOpp {
    pub perf_val: u32,
    pub power: u32,
    pub transition_latency_us: u16,
    pub indicative_freq: u32, // v4 才有意义，否则 0
    pub level_index: u32,     // v4 才有意义，否则 0
}

/// DESCRIBE_LEVELS 返回体：num_returned | num_remaining 一词，之后条目（v2 三词 / v4 五词）。
/// 返回 (num_returned, num_remaining, 条目定长 4, 有效条数)；包短/条目不足 → None。
pub fn perf_describe_levels_parse(body: &[u32], n: usize, v4: bool) -> Option<(u16, u16, [PerfOpp; 4], usize)> {
    let hdr = *body.first()?;
    let (returned, remaining) = ((hdr & 0xFFFF) as u16, (hdr >> 16) as u16);
    let w = if v4 { 5 } else { 3 };
    let mut opps = [PerfOpp { perf_val: 0, power: 0, transition_latency_us: 0, indicative_freq: 0, level_index: 0 }; 4];
    let mut k = 0usize;
    while k < returned as usize && k < opps.len() && 1 + (k + 1) * w <= n.min(body.len()) {
        let base = 1 + k * w;
        let lat_word = body[base + 2];
        opps[k] = PerfOpp {
            perf_val: body[base],
            power: body[base + 1],
            transition_latency_us: (lat_word & 0xFFFF) as u16,
            indicative_freq: if v4 { body[base + 3] } else { 0 },
            level_index: if v4 { body[base + 4] } else { 0 },
        };
        k += 1;
    }
    if k < returned as usize && k < opps.len() {
        return None; // 声称的条目没装全
    }
    Some((returned, remaining, opps, k))
}

/// 抽象 level → kHz 的倍率（Linux：sustained_freq_khz / sustained_perf_level；任一为 0 → 1000）。
pub const fn perf_mult_factor(sustained_freq_khz: u32, sustained_perf_level: u32) -> u32 {
    if sustained_freq_khz == 0 || sustained_perf_level == 0 {
        1000
    } else {
        sustained_freq_khz / sustained_perf_level
    }
}

/// level → kHz（乘倍率；u64 不溢）。
pub const fn perf_level_to_khz(level: u32, mult_factor: u32) -> u64 {
    level as u64 * mult_factor as u64
}

/// SCMI OPP → EM 可用的频点行（定长 `EM_OPP_MAX`）：频（kHz，level × 倍率）升序、功耗保持固件
/// 单位（µW，SCMI 规范），**去重**（同频只留最低功耗的一档——EM 要求频严格升序）；零频/零功耗行丢弃。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmOpp {
    pub freq_khz: u64,
    pub power_uw: u32,
}

pub const EM_OPP_MAX: usize = 8;
/// 条目数上限（EM 域表够用）；返回 (定长行, 有效行数)。
pub fn scmi_opps_to_em(opps: &[PerfOpp], mult_factor: u32) -> Option<([EmOpp; EM_OPP_MAX], usize)> {
    let mut rows = [EmOpp { freq_khz: 0, power_uw: 0 }; EM_OPP_MAX];
    let mut n = 0usize;
    for o in opps {
        let r = EmOpp { freq_khz: perf_level_to_khz(o.perf_val, mult_factor), power_uw: o.power };
        if r.freq_khz > 0 && r.power_uw > 0 && n < rows.len() {
            rows[n] = r;
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    let live = &mut rows[..n];
    // core 没有 sort：插入排序（≤ 8 行）按 (freq, power) 升序。
    for i in 1..n {
        let key = live[i];
        let mut j = i;
        while j > 0 && (live[j - 1].freq_khz, live[j - 1].power_uw) > (key.freq_khz, key.power_uw) {
            live[j] = live[j - 1];
            j -= 1;
        }
        live[j] = key;
    }
    // 同频去重：升序 + 功耗次排序后，同频留下的是最低功耗。
    let mut w = 1usize;
    for i in 1..n {
        if live[i].freq_khz != live[w - 1].freq_khz {
            live[w] = live[i];
            w += 1;
        }
    }
    Some((rows, w))
}

/// `berry-em` 的 EmPoint 三件（频 kHz / 功耗 mW / 容量）：SCMI 功耗是 µW → mW 向上取整、至少 1；
/// 容量按**系统最高频**归一到 1024（跨域可比——大小核的归一基准是全机顶频，不是本域顶频；
/// 与 probe 合成 EM 同口径），至少 1。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmPointRow {
    pub freq_khz: u64,
    pub power_mw: u32,
    pub capacity: u32,
}

pub fn em_rows_to_points(rows: &[EmOpp], k: usize, system_max_khz: u64) -> Option<([EmPointRow; EM_OPP_MAX], usize)> {
    if k == 0 || k > rows.len() || system_max_khz == 0 {
        return None;
    }
    let mut out = [EmPointRow { freq_khz: 0, power_mw: 0, capacity: 0 }; EM_OPP_MAX];
    for i in 0..k {
        let r = &rows[i];
        out[i] = EmPointRow {
            freq_khz: r.freq_khz,
            power_mw: ((r.power_uw + 999) / 1000).max(1),
            capacity: ((1024 * r.freq_khz) / system_max_khz).clamp(1, 1024) as u32,
        };
    }
    Some((out, k))
}

/// 一次 PERF 发现的产物：协议属性 + 每域（域属性、首屏 OPP）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerfTop {
    pub attrs: PerfProtoAttrs,
    pub domains: [(PerfDomainAttrs, [PerfOpp; 4], usize); SCMI_PERF_DOMAINS_MAX],
    pub n: usize,
}

pub const SCMI_PERF_DOMAINS_MAX: usize = 4;

/// PERF 发现序（传输用闭包注入：`call(header, payload) -> (状态码, 返回体词, 有效词数)`，传输失败由
/// 闭包返回 None）：PROTOCOL_ATTRIBUTES → 每域 DOMAIN_ATTRIBUTES → 每域 DESCRIBE_LEVELS 首屏
///（num_remaining > 0 记在 OPP 之外——一页 128 B 只装得下两三条，分页翻页是执行层的事）。任一步
/// 状态非 SUCCESS / 传输失败 / 域数超上限 → None。
pub fn perf_discover(
    mut call: impl FnMut(u32, &[u32]) -> Option<(i32, [u32; SHMEM_BODY_WORDS], usize)>,
    v4: bool,
) -> Option<PerfTop> {
    let mut token = TokenPool::EMPTY;
    let (st, body, n) = call(msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_PROTOCOL_ATTRIBUTES, token.alloc()?), &[])?;
    if st != STATUS_SUCCESS {
        return None;
    }
    let attrs = perf_protocol_attrs(&body[..n])?;
    if attrs.num_domains as usize > SCMI_PERF_DOMAINS_MAX {
        return None;
    }
    let mut top = PerfTop {
        attrs,
        domains: [(PerfDomainAttrs { attributes: 0, rate_limit_us: 0, sustained_freq_khz: 0, sustained_perf_level: 0, name: [0; 16] }, [PerfOpp { perf_val: 0, power: 0, transition_latency_us: 0, indicative_freq: 0, level_index: 0 }; 4], 0); SCMI_PERF_DOMAINS_MAX],
        n: 0,
    };
    for d in 0..attrs.num_domains as usize {
        let (st, body, n) = call(msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_DOMAIN_ATTRIBUTES, token.alloc()?), &[d as u32])?;
        if st != STATUS_SUCCESS {
            return None;
        }
        let da = perf_domain_attrs(&body[..n], n)?;
        let (st, body, n) = call(msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_DESCRIBE_LEVELS, token.alloc()?), &[d as u32, 0])?;
        if st != STATUS_SUCCESS {
            return None;
        }
        let (_, _, opps, k) = perf_describe_levels_parse(&body[..n], n, v4)?;
        top.domains[d] = (da, opps, k);
        top.n += 1;
    }
    Some(top)
}

pub const PERF_DESCRIBE_LEVELS: u8 = 0x8;

/// DESCRIBE_LEVELS 翻页：每页 payload = `[domain, level_index]`，`level_index += returned`，直到
/// `num_remaining == 0`；产出按 perf_val 升序、同频留最低功耗（复用 `scmi_opps_to_em`）。页数上限
/// [`DESCRIBE_PAGES_MAX`]（防撒谎的固件把翻页拖成死循环）；定长表满即停（`truncated = true`）。
pub const DESCRIBE_PAGES_MAX: usize = 16;

pub fn perf_describe_levels_all(
    call: &mut impl FnMut(u32, &[u32]) -> Option<(i32, [u32; SHMEM_BODY_WORDS], usize)>,
    mut alloc_token: impl FnMut() -> Option<u16>,
    domain: u32,
    mult_factor: u32,
    v4: bool,
) -> Option<([EmOpp; EM_OPP_MAX], usize, bool)> {
    let mut raw = [PerfOpp { perf_val: 0, power: 0, transition_latency_us: 0, indicative_freq: 0, level_index: 0 }; 16];
    let mut n = 0usize;
    let mut level_index = 0u32;
    let mut pages = 0usize;
    loop {
        if pages >= DESCRIBE_PAGES_MAX {
            return None;
        }
        pages += 1;
        let (st, body, n_words) = call(msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_DESCRIBE_LEVELS, alloc_token()?), &[domain, level_index])?;
        if st != STATUS_SUCCESS {
            return None;
        }
        let (returned, remaining, opps, k) = perf_describe_levels_parse(&body[..n_words], n_words, v4)?;
        if returned == 0 && remaining != 0 {
            return None; // 声称还有却给空页
        }
        for o in &opps[..k] {
            if n < raw.len() {
                raw[n] = *o;
                n += 1;
            }
        }
        level_index = level_index.wrapping_add(returned as u32);
        if remaining == 0 {
            break;
        }
    }
    let (rows, k) = scmi_opps_to_em(&raw[..n], mult_factor)?;
    Some((rows, k, n > EM_OPP_MAX))
}


/// DVFS 选档律：给定容量需求（util，1024 制）按 Linux `map_util_freq` 口径留 1.25× 余量
///（19/16 近似：(util × 1256) / 1024），在升序 EM 点表里取**最低**一档容量 ≥ 需求；都不够 → 顶档。
/// 返回该档在表里的下标（调用方拿 perf_val 发 PERF_LEVEL_SET）。空表 → None。
pub fn perf_level_index_for_util(points: &[EmPointRow], k: usize, util: u32) -> Option<usize> {
    if k == 0 || k > points.len() {
        return None;
    }
    let want = ((util as u64 * 1256) / 1024) as u32;
    let idx = points[..k].iter().position(|p| p.capacity >= want).unwrap_or(k - 1);
    Some(idx)
}

/// OPP 行按 perf_val 升序（去重同 level）——LIMITS/LEVEL 两个方向的基准表。返回 (定长, 有效数)。
pub fn perf_opps_sorted(raw: &[PerfOpp]) -> Option<([PerfOpp; EM_OPP_MAX], usize)> {
    let mut rows = [PerfOpp { perf_val: 0, power: 0, transition_latency_us: 0, indicative_freq: 0, level_index: 0 }; EM_OPP_MAX];
    let mut n = 0usize;
    for o in raw {
        if o.perf_val > 0 && n < rows.len() {
            rows[n] = *o;
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    let live = &mut rows[..n];
    for i in 1..n {
        let key = live[i];
        let mut j = i;
        while j > 0 && live[j - 1].perf_val > key.perf_val {
            live[j] = live[j - 1];
            j -= 1;
        }
        live[j] = key;
    }
    let mut w = 1usize;
    for i in 1..n {
        if live[i].perf_val != live[w - 1].perf_val {
            live[w] = live[i];
            w += 1;
        }
    }
    Some((rows, w))
}

/// LIMITS 带策略（细粒度/分级的旋钮）：`window = 0` 钉死一档（min = max = 该档 perf_val，Linux
/// scmi-cpufreq 的 target 形）；`window = w` 让固件在 `[level − w, level + w]` 的夹取窗内自选
///（SCMI 自己的 governor 能在窗内更快地追负载，内核只在越窗时才再发 LIMITS）。越界 → None。
pub fn perf_limits_band(sorted: &[PerfOpp], k: usize, level_idx: usize, window: usize) -> Option<(u32, u32)> {
    if level_idx >= k || k == 0 || k > sorted.len() {
        return None;
    }
    let lo = level_idx.saturating_sub(window);
    let hi = (level_idx + window).min(k - 1);
    Some((sorted[lo].perf_val, sorted[hi].perf_val))
}

/// LEVEL_SET 该发什么：`level_indexing` 模式（协议 ≥ 4 且能力位置位）发表里的**下标**，否则发绝对
/// `perf_val`——发错一种固件要么 OUT_OF_RANGE 要么跑到别的档。越界 → None。
pub fn perf_level_value(sorted: &[PerfOpp], k: usize, level_idx: usize, level_indexing: bool) -> Option<u32> {
    if level_idx >= k || k == 0 || k > sorted.len() {
        return None;
    }
    Some(if level_indexing { level_idx as u32 } else { sorted[level_idx].perf_val })
}

// ── BASE 协议（Linux `base.c` v6.6 核对）──────────────────────────────────────────
pub const BASE_DISCOVER_VENDOR: u8 = 0x3;
pub const BASE_DISCOVER_SUB_VENDOR: u8 = 0x4;
pub const BASE_DISCOVER_IMPLEMENT_VERSION: u8 = 0x5;
pub const BASE_DISCOVER_LIST_PROTOCOLS: u8 = 0x6;
pub const BASE_DISCOVER_AGENT: u8 = 0x7;
pub const BASE_NOTIFY_ERRORS: u8 = 0x8;
pub const BASE_SET_DEVICE_PERMISSIONS: u8 = 0x9;
pub const BASE_SET_PROTOCOL_PERMISSIONS: u8 = 0xA;
pub const BASE_RESET_AGENT_CONFIGURATION: u8 = 0xB;

/// BASE_PROTOCOL_ATTRIBUTES 返回体：byte0 = 协议数、byte1 = agent 数、[31:16] 保留。
pub fn base_attrs_parse(words: &[u32]) -> Option<(u8, u8)> {
    let w = *words.first()?;
    Some((w as u8, (w >> 8) as u8))
}

/// BASE_DISCOVER_LIST_PROTOCOLS 返回体：le32 `num_returned`，之后 **按字节**打包的协议号（每词 4 个）。
/// 返回 (num_returned, 协议号定长 24, 本页有效数)；声称数超出缓冲 → None。
pub fn base_list_protocols_parse(body: &[u32], n: usize) -> Option<(u32, [u8; 24], usize)> {
    if n < 1 {
        return None;
    }
    let returned = body[0];
    let bytes_avail = (n - 1) * 4;
    if returned as usize > bytes_avail.min(24) {
        return None;
    }
    let mut ids = [0u8; 24];
    for i in 0..returned as usize {
        ids[i] = (body[1 + i / 4] >> ((i % 4) * 8)) as u8;
    }
    Some((returned, ids, returned as usize))
}

/// BASE_DISCOVER_AGENT 报文体：agent_id。
pub const fn base_discover_agent_payload(agent_id: u32) -> [u32; 1] {
    [agent_id]
}

// ── performance-domain 绑定（DT 绑定 performance-domain.yaml + arm,scmi-perf-domain.yaml）────
// cpu 节点的 `performance-domain = <&pdN>` 指向带 `#performance-domain-cells` 的节点，其 `reg` = SCMI
// PERF 域号——域 ↔ CPU 掩码的来源（Linux 同法）。两遍：先收 pd 节点 (phandle → 域号)，再收 cpu
// (亲和域 → pd phandle)，join 成 (CPU 亲和域, 域号) 表；禁用的 cpu 跳过。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PerfDomains {
    pub pairs: [(u64, u32); 32], // (cpu 亲和域, SCMI 域号)
    pub n: usize,
}

struct PdNodes {
    ph: [u32; 8],
    id: [u32; 8],
    n: usize,
    cur_ph: u32,
    cur_id: u32,
}

impl crate::cpus::Visit for PdNodes {
    fn node(&mut self, _depth: usize, _name: &[u8]) -> Option<bool> {
        self.cur_ph = 0;
        self.cur_id = 0;
        Some(true)
    }
    fn prop(&mut self, _depth: usize, name: &[u8], dt: &[u8], off: usize, _len: usize) -> Option<()> {
        match name {
            b"phandle" | b"linux,phandle" => self.cur_ph = be32(dt, off)?,
            b"reg" => self.cur_id = be32(dt, off)?,
            _ => {}
        }
        Some(())
    }
    fn node_end(&mut self, _depth: usize) -> Option<()> {
        if self.cur_ph != 0 && self.n < self.ph.len() {
            self.ph[self.n] = self.cur_ph;
            self.id[self.n] = self.cur_id;
            self.n += 1;
        }
        Some(())
    }
}

struct CpuPds {
    out: PerfDomains,
    reg: Option<u64>,
    pd: u32,
    disabled: bool,
    is_cpu: bool,
}

impl crate::cpus::Visit for CpuPds {
    fn node(&mut self, depth: usize, _name: &[u8]) -> Option<bool> {
        if depth == 0 {
            return Some(false);
        }
        (self.reg, self.pd, self.disabled, self.is_cpu) = (None, 0, false, false);
        Some(true)
    }
    fn prop(&mut self, _depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()> {
        match name {
            b"reg" => self.reg = be32(dt, off).map(u64::from),
            b"performance-domain" => self.pd = be32(dt, off)?,
            b"status" => self.disabled = !matches!(dt.get(off..off.checked_add(len)?), Some(b"okay\0" | b"ok\0")),
            b"device_type" => self.is_cpu = dt.get(off..off.checked_add(len)?) == Some(b"cpu\0"),
            _ => {}
        }
        Some(())
    }
    fn node_end(&mut self, _depth: usize) -> Option<()> {
        if self.is_cpu && !self.disabled && self.pd != 0 && self.out.n < self.out.pairs.len() {
            if let Some(r) = self.reg {
                self.out.pairs[self.out.n] = (crate::cpus::mpidr_affinity(r), self.pd);
                self.out.n += 1;
            }
        }
        Some(())
    }
}

/// 解析 performance-domain 绑定：返回 (CPU 亲和域, SCMI 域号) 表（已把 pd phandle 换成域号）；
/// 无 `/cpus` 或畸形 → None；没有 cpu 带 `performance-domain` → Some(n == 0)。
pub fn parse_perf_domains(dtb: &[u8]) -> Option<PerfDomains> {
    let mut pds;
    // 整树走查：phandle → reg（pd 节点在根下，但 phandle/reg 配对按节点收最稳）。
    pds = PdNodes { ph: [0; 8], id: [0; 8], n: 0, cur_ph: 0, cur_id: 0 };
    crate::cpus::walk_from(dtb, &[], &mut pds)?;
    let mut cpus = CpuPds { out: PerfDomains { pairs: [(0, 0); 32], n: 0 }, reg: None, pd: 0, disabled: false, is_cpu: false };
    crate::cpus::walk_from(dtb, &[b"cpus"], &mut cpus)?;
    for p in cpus.out.pairs[..cpus.out.n].iter_mut() {
        if let Some(i) = pds.ph[..pds.n].iter().position(|&ph| ph == p.1) {
            p.1 = pds.id[i];
        } else {
            p.1 = u32::MAX; // 悬空引用：标出来，消费侧当无绑定
        }
    }
    Some(cpus.out)
}

/// (CPU 亲和域, 域号) 表 × 本 Platform 的核号表（核号 i 的 MPIDR 原值）→ (SCMI 域号, CPU 掩码) 表，
/// 域号升序、每域一枚；亲和域对不上核号表或悬空（`u32::MAX`）的条目跳过。核号表超 32 核的位不进掩码。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainMasks {
    pub rows: [(u32, u32); 4], // (域号, 掩码)
    pub n: usize,
}

pub fn perf_domain_masks(pd: &PerfDomains, mpidrs: &[u64]) -> DomainMasks {
    let mut out = DomainMasks { rows: [(u32::MAX, 0); 4], n: 0 };
    for &(aff, dom) in pd.pairs[..pd.n.min(pd.pairs.len())].iter() {
        if dom == u32::MAX {
            continue;
        }
        let Some(cpu) = mpidrs.iter().position(|&m| mpidr_affinity(m) == aff) else { continue };
        if cpu >= 32 {
            continue;
        }
        match out.rows[..out.n].iter_mut().find(|r| r.0 == dom) {
            Some(r) => r.1 |= 1 << cpu,
            None => {
                if out.n == out.rows.len() {
                    continue; // 域数超上限：多余的域不进表
                }
                out.rows[out.n] = (dom, 1 << cpu);
                out.n += 1;
            }
        }
    }
    let live = &mut out.rows[..out.n];
    for i in 1..out.n {
        let key = live[i];
        let mut j = i;
        while j > 0 && live[j - 1].0 > key.0 {
            live[j] = live[j - 1];
            j -= 1;
        }
        live[j] = key;
    }
    out
}

use crate::cpus::mpidr_affinity;

// ── shmem 页物理地址（`/firmware/scmi` 的 `shmem` phandle → 目标节点 `reg` 首地址）────────────

struct ShmemReg {
    want: u32,          // 要找的 phandle（0 = 还没拿到）
    found: Option<u64>,
    cells: [u32; 12],   // cells[d] = 深度 d 的节点的 #address-cells（对其子节点生效）
    cur_ph: u32,
    cur_reg: Option<(u64, u64)>, // reg 前两词
    cur_has_reg: bool,
}

impl crate::cpus::Visit for ShmemReg {
    fn node(&mut self, depth: usize, name: &[u8]) -> Option<bool> {
        // 子节点的默认 = 本节点的 cells（父在其属性阶段已写入 cells[depth]）；本节点的 #address-cells 再覆盖 cells[depth+1]。
        if depth + 1 <= 11 {
            self.cells[depth + 1] = self.cells[depth.min(11)];
        }
        (self.cur_ph, self.cur_reg, self.cur_has_reg) = (0, None, false);
        let _ = name;
        Some(true)
    }
    fn prop(&mut self, depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()> {
        match name {
            b"#address-cells" => {
                if let Some(c) = be32(dt, off) {
                    if depth + 1 <= 11 {
                        self.cells[depth + 1] = c;
                    }
                }
            }
            b"phandle" | b"linux,phandle" => self.cur_ph = be32(dt, off)?,
            b"reg" if len >= 4 => {
                self.cur_has_reg = true;
                self.cur_reg = Some((be32(dt, off)? as u64, if len >= 8 { be32(dt, off + 4)? as u64 } else { 0 }));
            }
            b"shmem" if self.want == 0 => self.want = be32(dt, off)?,
            _ => {}
        }
        Some(())
    }
    fn node_end(&mut self, depth: usize) -> Option<()> {
        if self.want != 0 && self.found.is_none() && self.cur_ph == self.want && self.cur_has_reg {
            let (w0, w1) = self.cur_reg.unwrap();
            let cells = self.cells[depth.min(11)].max(1); // 父节点的 #address-cells（典型 2）
            self.found = Some(if cells >= 2 { w0 << 32 | w1 } else { w0 });
        }
        Some(())
    }
}

/// 解析 `/firmware/scmi` 的 `shmem` phandle → 目标节点 `reg` 的首地址（按**目标节点父节点**的
/// `#address-cells` 读：2 格 = 两词拼 u64，1 格 = 首词）；找不到 / 畸形 → None。
pub fn scmi_shmem_reg(dtb: &[u8]) -> Option<u64> {
    let mut v = ShmemReg { want: 0, found: None, cells: [1; 12], cur_ph: 0, cur_reg: None, cur_has_reg: false };
    crate::cpus::walk_from(dtb, &[], &mut v)?;
    v.found
}

/// DT 里声明的 SCMI 协议集（`/firmware/scmi/protocol@N`，N 十六进制）+ SMC 传输参数。
///
/// SMC 传输按 Linux `arm_scmi/smc.c`（v6.6 核对）：函数号来自 DT `arm,smc-id`（不写死）；带
/// `arm,scmi-smc-param` 兼容串时 SMC 要带 shmem 页/偏移参数；`shmem` 指向共享内存节点；
/// 完成靠 SMC 返回或 `a2p` 中断（中断面待）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScmiInfo {
    pub protocols: [u8; 8],
    pub count: usize,
    /// `arm,smc-id`（SMCCC 函数号，含 conduit 位——0x82.. 是 SMC32/HVC32、0xC2.. 是 64 位形）。
    pub smc_id: Option<u32>,
    /// 兼容串含 `arm,scmi-smc-param`：SMC 带 shmem 参数。
    pub smc_param: bool,
    /// `shmem` 属性在场。
    pub has_shmem: bool,
}

impl ScmiInfo {
    /// 是否声明了某协议。
    pub fn has(&self, protocol: u8) -> bool {
        self.protocols[..self.count].contains(&protocol)
    }
}

struct Protocols {
    out: ScmiInfo,
    in_scmi: bool,
    saw_scmi: bool,
}

fn be32(dt: &[u8], off: usize) -> Option<u32> {
    let b = dt.get(off..off.checked_add(4)?)?;
    Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

impl crate::cpus::Visit for Protocols {
    fn node(&mut self, depth: usize, name: &[u8]) -> Option<bool> {
        if depth == 1 {
            self.in_scmi = name == b"scmi";
            self.saw_scmi |= self.in_scmi;
            return Some(self.in_scmi); // 只要 scmi 节点的属性
        } else if depth == 2 && self.in_scmi && self.out.count < self.out.protocols.len() {
            if let Some(at) = name.iter().position(|&b| b == b'@') {
                if &name[..at] == b"protocol" {
                    let id = core::str::from_utf8(&name[at + 1..]).ok().and_then(|s| u8::from_str_radix(s, 16).ok());
                    if let Some(n) = id {
                        self.out.protocols[self.out.count] = n;
                        self.out.count += 1;
                    }
                }
            }
        }
        Some(false)
    }
    fn prop(&mut self, depth: usize, name: &[u8], dt: &[u8], off: usize, len: usize) -> Option<()> {
        if depth == 1 && self.in_scmi {
            match name {
                b"arm,smc-id" => self.out.smc_id = be32(dt, off),
                b"shmem" => self.out.has_shmem = len >= 4,
                b"compatible" => {
                    if let Some(v) = dt.get(off..off.checked_add(len)?) {
                        self.out.smc_param |= v.split(|&b| b == 0).any(|s| s == b"arm,scmi-smc-param");
                    }
                }
                _ => {}
            }
        }
        Some(())
    }
}

/// 解析 `/firmware/scmi/protocol@N` → 协议集：`None` = 畸形 DTB / 无 `/firmware`；`Some(None)` =
/// 有 `/firmware` 无 `scmi`；`Some(Some(info))` = 有。
pub fn parse_protocols(dtb: &[u8]) -> Option<Option<ScmiInfo>> {
    let mut v = Protocols {
        out: ScmiInfo { protocols: [0; 8], count: 0, smc_id: None, smc_param: false, has_shmem: false },
        in_scmi: false,
        saw_scmi: false,
    };
    crate::cpus::walk_from(dtb, &[b"firmware"], &mut v)?;
    Some(if v.saw_scmi { Some(v.out) } else { None })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::build_fdt;


    #[test]
    fn header_layout_roundtrip() {
        let h = msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_SET, 0x155);
        assert_eq!(h, 0x155u32 << 18 | 0x13 << 8 | 0x7, "token[27:18] type[17:16] proto[15:8] id[7:0]");
        assert_eq!(header_parse(h), (MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_SET, 0x155));
        let h2 = msg_header(3, 0xFF, 0xFF, 0x3FF);
        assert_eq!(h2, 0x3FF << 18 | 0x3 << 16 | 0xFF << 8 | 0xFF, "token 10 位满 / type 2 位满");
        assert_eq!(header_parse(h2).3, 0x3FF);
        assert_eq!(msg_header(0, 0, 0, 0x400), 0, "token 超 10 位钳掉");
    }

    #[test]
    fn status_names_and_perf_payloads() {
        assert_eq!(status_name(0), "SUCCESS");
        assert_eq!(status_name(-2), "INVALID_PARAMETERS");
        assert_eq!(status_name(-10), "PROTOCOL_ERROR");
        assert_eq!(status_name(-11), "SCMI?");
        assert_eq!(perf_level_set_payload(3, 1200_000), [3, 1200_000]);
        assert_eq!(perf_limits_set_payload(1, 2000_000, 500_000), [1, 2000_000, 500_000]);
        assert_eq!(perf_limits_parse(&[2000_000, 500_000]), Some((2000_000, 500_000)));
        assert_eq!(perf_limits_parse(&[7]), None, "短包拒");
    }

    #[test]
    fn shmem_channel_layout_and_roundtrip() {
        // 128 字节 shmem 页；FREE=1 / BUSY=0 / ERROR=2（规范原表，Linux shmem.c 核对）。
        let mut ch = [0u8; 128];
        shmem_set_status(&mut ch, CHAN_FREE).unwrap();
        assert_eq!(shmem_status(&ch), Some(CHAN_FREE));
        assert_eq!((CHAN_FREE, CHAN_BUSY, CHAN_ERROR), (1, 0, 2));
        let hdr = msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_SET, 1);
        let n = shmem_write_msg(&mut ch, hdr, &perf_limits_set_payload(2, 1_800_000, 400_000)).unwrap();
        assert_eq!(n, 0x18 + 4 + 12, "length = 头 + payload");
        assert_eq!(u32::from_le_bytes(ch[0x14..0x18].try_into().unwrap()) as usize, n);
        assert_eq!(u32::from_le_bytes(ch[0x18..0x1C].try_into().unwrap()), hdr);
        assert_eq!(u32::from_le_bytes(ch[0x1C..0x20].try_into().unwrap()), 2, "payload[0] = domain");
        // 固件回包：echo 头 + 状态 + 返回体；status 在 payload[0]、体在 payload[1..]。
        let mut rx = [0u8; 128];
        shmem_write_msg(&mut rx, hdr, &[STATUS_SUCCESS as u32, 2_000_000, 500_000]).unwrap();
        let (eh, st, body, n) = shmem_read_response(&rx).unwrap();
        assert_eq!((eh, st, n), (hdr, STATUS_SUCCESS, 2));
        assert_eq!(&body[..n], &[2_000_000u32, 500_000][..]);
        assert_eq!(perf_limits_parse(&body[..n]), Some((2_000_000, 500_000)));
        // 错误状态原样透出；短缓冲拒；装不下不写半截。
        shmem_write_msg(&mut rx, hdr, &[STATUS_DENIED as u32]).unwrap();
        let (_, st, _, n) = shmem_read_response(&rx).unwrap();
        assert_eq!((st, n), (STATUS_DENIED, 0), "只回状态、无返回体");
        assert!(shmem_read_response(&[0u8; 0x10]).is_none());
        let mut small = [0u8; 0x20];
        assert!(shmem_write_msg(&mut small, hdr, &[1, 2, 3, 4]).is_none());
        assert!(small.iter().all(|&b| b == 0), "不写半截");
        rx[0x14..0x18].copy_from_slice(&1000u32.to_le_bytes());
        assert!(shmem_read_response(&rx).is_none(), "length 指向缓冲外");
    }
    #[test]
    fn token_pool_and_response_echo_law() {
        let mut p = TokenPool::EMPTY;
        let a = p.alloc().unwrap();
        let b = p.alloc().unwrap();
        assert_eq!((a, b), (1, 2), "0 保留，从 1 起");
        assert!(p.in_use(a) && !p.in_use(0) && !p.in_use(1024));
        p.release(a);
        assert!(!p.in_use(a) && p.in_use(b));
        // 回卷：用满 1..=1023 再释放 5 → 下一轮从回卷处拿到 5（因为 1.. 已被占、顺序推进）。
        let mut q = TokenPool::EMPTY;
        let mut got = 0usize;
        while q.alloc().is_some() {
            got += 1;
        }
        assert_eq!(got, 1023, "1..=1023 共 1023 个");
        assert!(q.alloc().is_none(), "满了");
        q.release(5);
        assert_eq!(q.alloc(), Some(5));
        // 对拍律：token/proto/id 三者同才算；type 不比。
        let req = msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_GET, 7);
        assert!(response_matches(req, msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_GET, 7)));
        assert!(response_matches(req, msg_header(MSG_TYPE_NOTIFICATION, PROTOCOL_PERF, PERF_LIMITS_GET, 7)), "type 任意");
        assert!(!response_matches(req, msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_SET, 7)), "id 不同");
        assert!(!response_matches(req, msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_GET, 8)), "token 不同");
        assert!(!response_matches(req, msg_header(MSG_TYPE_COMMAND, PROTOCOL_BASE, PERF_LIMITS_GET, 7)), "proto 不同");
    }
    #[test]
    fn sync_exchange_sequence_and_failure_faces() {
        let hdr = msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_GET, 9);
        // 正常：call 里模拟固件——回包 + 置 FREE；poll 直接读通道。
        let mut ch = [0u8; 128];
        shmem_set_status(&mut ch, CHAN_FREE).unwrap();
        let r = sync_exchange(&mut ch, hdr, &[2], |c, _t| {
            assert_eq!(shmem_status(c), Some(CHAN_BUSY), "调用时通道已 BUSY");
            shmem_write_msg(c, hdr, &[STATUS_SUCCESS as u32, 1_500_000, 300_000]).unwrap();
            shmem_set_status(c, CHAN_FREE);
            true
        }, |_| None, 8).unwrap();
        assert_eq!((r.0, r.2), (STATUS_SUCCESS, 2));
        assert_eq!(&r.1[..r.2], &[1_500_000u32, 300_000][..]);
        assert_eq!(shmem_status(&ch), Some(CHAN_FREE), "结束清 FREE");
        // 回显不对（固件回了别的 token）→ EchoMismatch。
        shmem_set_status(&mut ch, CHAN_FREE).unwrap();
        let e = sync_exchange(&mut ch, hdr, &[2], |c, _t| {
            shmem_write_msg(c, msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_GET, 8), &[STATUS_SUCCESS as u32]).unwrap();
            shmem_set_status(c, CHAN_FREE);
            true
        }, |_| None, 8).unwrap_err();
        assert_eq!(e, ExchangeError::EchoMismatch);
        // 传输失败 → Transport，且通道清回 FREE。
        let e = sync_exchange(&mut ch, hdr, &[2], |_c, _t| false, |_| None, 8).unwrap_err();
        assert_eq!(e, ExchangeError::Transport);
        assert_eq!(shmem_status(&ch), Some(CHAN_FREE));
        // 通道 ERROR 位 → ChannelError（等待前半就抓到）。
        shmem_set_status(&mut ch, CHAN_ERROR).unwrap();
        let e = sync_exchange(&mut ch, hdr, &[2], |_c, _t| true, |_| None, 8).unwrap_err();
        assert_eq!(e, ExchangeError::ChannelError);
        // 一直 BUSY → ChannelBusy（上限 3）。
        shmem_set_status(&mut ch, CHAN_BUSY).unwrap();
        let e = sync_exchange(&mut ch, hdr, &[2], |_c, _t| true, |_| None, 3).unwrap_err();
        assert_eq!(e, ExchangeError::ChannelBusy);
        // call 后固件不置 FREE（有 a2p 中断的形态这里要等中断）→ 同样 ChannelBusy。
        shmem_set_status(&mut ch, CHAN_FREE).unwrap();
        let e = sync_exchange(&mut ch, hdr, &[2], |_c, _t| true, |_| None, 3).unwrap_err();
        assert_eq!(e, ExchangeError::ChannelBusy);
    }
    #[test]
    fn smc_call_args_follow_linux_convention() {
        let full = ScmiInfo { protocols: [0; 8], count: 0, smc_id: Some(0xC200_0010), smc_param: true, has_shmem: true };
        let a = smc_call_args(&full, 0x43e1_0800).unwrap();
        assert_eq!((a.fnid, a.x1_page, a.x2_offset), (0xC200_0010, 0x43e10, 0x800), "x1 = pa>>12、x2 = pa&0xFFF");
        // 无 smc-param：页/偏移为 0（Linux 缺省照样传）。
        let noparam = ScmiInfo { smc_param: false, ..full };
        let b = smc_call_args(&noparam, 0x43e1_0800).unwrap();
        assert_eq!((b.fnid, b.x1_page, b.x2_offset), (0xC200_0010, 0, 0));
        // 页号超 32 位（pa ≥ 2^44）→ None，不静默截断。
        assert!(smc_call_args(&full, 1u64 << 44).is_none(), "page 2^32 溢 u32");
        assert!(smc_call_args(&full, (1u64 << 44) - 1).is_some(), "最大合法页号 2^32-1");
        // 无 arm,smc-id → 传输不可用。
        let noid = ScmiInfo { smc_id: None, ..full };
        assert!(smc_call_args(&noid, 0).is_none());
        // 最大合法 PA = 2^44 − 1：页号 0xFFFF_FFFF、页内偏移 0xFFF（原写 0xFFFF_FFFF_F000 是 13 位十六进制
        // ≈ 2^52，页号早溢 u32——旧代码 `as u32` 静默截断才"绿"，这正是新律要拒的）。
        let c = smc_call_args(&full, (1u64 << 44) - 1).unwrap();
        assert_eq!((c.x1_page, c.x2_offset), (0xFFFF_FFFF, 0xFFF));
        // 返回律：只认 0。
        assert!(smc_result_ok(0));
        assert!(!smc_result_ok(0xFFFF_FFFFu64), "-1 NOT_SUPPORTED（零扩展形）");
        assert!(!smc_result_ok(1));
    }
    #[test]
    fn perf_protocol_and_domain_attributes_parse() {
        // 协议属性：3 个域；SET_LIMITS | SET_LEVEL | FASTCHANNELS | LEVEL_INDEXING。
        let p = perf_protocol_attrs(&[3 | 1 << 31 | 1 << 30 | 1 << 27 | 1 << 25]).unwrap();
        assert_eq!(p.num_domains, 3);
        assert!(p.set_limits && p.set_level && p.fastchannels && p.level_indexing);
        assert!(!p.limit_notify && !p.level_notify && !p.extended_names);
        assert!(perf_protocol_attrs(&[]).is_none());
        // 域属性：attributes / rate_limit 200us / sustained 1800 MHz @ level 256 / name "cpu_big0"。
        let mut body = [0u32; 8];
        body[1] = 200;
        body[2] = 1_800_000;
        body[3] = 256;
        let nm = b"cpu_big0\0\0\0\0\0\0\0\0";
        for i in 0..4 {
            body[4 + i] = u32::from_le_bytes(nm[i * 4..i * 4 + 4].try_into().unwrap());
        }
        let d = perf_domain_attrs(&body, 8).unwrap();
        assert_eq!((d.rate_limit_us, d.sustained_freq_khz, d.sustained_perf_level), (200, 1_800_000, 256));
        assert_eq!(perf_domain_name(&d), "cpu_big0");
        // 不足 8 词 → None（名字被截的包不要）。
        assert!(perf_domain_attrs(&body, 7).is_none());
        // 全 FF 名（无 NUL）→ 原样 16 字节解码，不越界。
        let mut full = body;
        full[4..].fill(0x4141_4141);
        assert_eq!(perf_domain_name(&perf_domain_attrs(&full, 8).unwrap()).len(), 16);
    }
    #[test]
    fn perf_describe_levels_parse_and_level_to_khz() {
        // v2：返回 2 条、剩 1：条目 = perf / power / latency(u16)|reserved。
        let body = [2u32 | 1 << 16, 256, 600, 300, 128, 300, 200, 0];
        let (ret, rem, opps, k) = perf_describe_levels_parse(&body, body.len(), false).unwrap();
        assert_eq!((ret, rem, k), (2, 1, 2));
        assert_eq!((opps[0].perf_val, opps[0].power, opps[0].transition_latency_us), (256, 600, 300));
        assert_eq!((opps[1].perf_val, opps[1].power), (128, 300));
        assert_eq!((opps[0].indicative_freq, opps[0].level_index), (0, 0), "v2 无 v4 字段");
        // 声称 2 条只给 1 条的词数 → None。
        assert!(perf_describe_levels_parse(&body, 4, false).is_none());
        // v4：条目五词，indicative_freq / level_index 落位。
        let v4 = [1u32, 256, 600, 300, 1_800_000, 0, 0, 0];
        let (_, _, o4, k4) = perf_describe_levels_parse(&v4, 6, true).unwrap();
        assert_eq!(k4, 1);
        assert_eq!((o4[0].indicative_freq, o4[0].level_index), (1_800_000, 0));
        // 倍率：sustained 1800 MHz @ 256 → 7031 kHz/level；任一为 0 → 1000。
        assert_eq!(perf_mult_factor(1_800_000, 256), 7031);
        assert_eq!(perf_mult_factor(0, 256), 1000);
        assert_eq!(perf_mult_factor(1_800_000, 0), 1000);
        assert_eq!(perf_level_to_khz(256, 7031), 1_799_936);
        assert_eq!(perf_level_to_khz(0xFFFF_FFFF, 7031) > u32::MAX as u64, true, "u64 不溢");
    }
    #[test]
    fn scmi_opps_become_a_strictly_ascending_em_table() {
        // 乱序、同频两档（低功耗在后）、零频/零功耗各一条。
        let opps = [
            PerfOpp { perf_val: 256, power: 600, transition_latency_us: 300, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 0, power: 10, transition_latency_us: 0, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 128, power: 300, transition_latency_us: 200, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 128, power: 280, transition_latency_us: 200, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 64, power: 0, transition_latency_us: 100, indicative_freq: 0, level_index: 0 },
        ];
        let (em, k) = scmi_opps_to_em(&opps, 7031).unwrap();
        assert_eq!(k, 2, "零频/零功耗丢、同频去重");
        assert_eq!(em[0], EmOpp { freq_khz: 128 * 7031, power_uw: 280 }, "同频留最低功耗");
        assert_eq!(em[1], EmOpp { freq_khz: 256 * 7031, power_uw: 600 });
        assert!(em[..k].windows(2).all(|w| w[0].freq_khz < w[1].freq_khz), "频严格升序");
        // 全坏 → None。
        assert!(scmi_opps_to_em(&[PerfOpp { perf_val: 1, power: 0, transition_latency_us: 0, indicative_freq: 0, level_index: 0 }], 7031).is_none());
        assert!(scmi_opps_to_em(&opps, 0).is_none(), "倍率 0 → 零频全丢");
    }
    #[test]
    fn em_points_from_scmi_rows_units_and_capacity_normalisation() {
        let opps = [
            PerfOpp { perf_val: 256, power: 600_000, transition_latency_us: 300, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 128, power: 1, transition_latency_us: 200, indicative_freq: 0, level_index: 0 },
        ];
        let (rows, k) = scmi_opps_to_em(&opps, 3906).unwrap();
        assert_eq!(k, 2);
        // 系统顶频 = 本域顶频（256 × 3906 = 999936）：顶档容量 1024；1 µW → 向上取整仍 1 mW。
        let (pts, n) = em_rows_to_points(&rows, k, 999_936).unwrap();
        assert_eq!(n, 2);
        assert_eq!(pts[1], EmPointRow { freq_khz: 999_936, power_mw: 600, capacity: 1024 });
        assert_eq!((pts[0].power_mw, pts[0].capacity), (1, 512), "1 µW → 1 mW；半频 → 512");
        // 本域顶频只是系统顶频的一半（大核在别处）：本域顶档容量 512。
        let (pts2, _) = em_rows_to_points(&rows, k, 1_999_872).unwrap();
        assert_eq!(pts2[1].capacity, 512);
        // 坏入参：k=0 / 系统顶频 0 → None。
        assert!(em_rows_to_points(&rows, 0, 1).is_none());
        assert!(em_rows_to_points(&rows, k, 0).is_none());
    }
    #[test]
    fn perf_discovery_sequence_against_a_fake_agent() {
        // 假固件：按 (protocol, id) 回包；记下调用序以便对拍。
        let mut seq: Vec<(u8, u8, Vec<u32>)> = Vec::new();
        let top = perf_discover(|hdr, payload| {
            let (_, proto, id, _) = header_parse(hdr);
            seq.push((proto, id, payload.to_vec()));
            let mut body = [0u32; SHMEM_BODY_WORDS];
            let n = match id {
                PERF_PROTOCOL_ATTRIBUTES => { body[0] = 2; 1 }
                PERF_DOMAIN_ATTRIBUTES => {
                    body[1] = 100;
                    body[2] = 1_500_000;
                    body[3] = 256;
                    let nm = b"little\0\0\0\0\0\0\0\0\0\0";
                    for i in 0..4 { body[4 + i] = u32::from_le_bytes(nm[i * 4..i * 4 + 4].try_into().unwrap()); }
                    8
                }
                PERF_DESCRIBE_LEVELS => {
                    body[0] = 2;
                    body[1] = 256; body[2] = 300; body[3] = 100;
                    body[4] = 128; body[5] = 120; body[6] = 80;
                    7
                }
                _ => return None,
            };
            Some((STATUS_SUCCESS, body, n))
        }, false).unwrap();
        // 序：协议属性 → 每域（域属性 → 描述 OPP）；token 单调递增且 ≥ 1。
        let ids: Vec<(u8, u8)> = seq.iter().map(|(p, i, _)| (*p, *i)).collect();
        assert_eq!(ids, vec![(PROTOCOL_PERF, PERF_PROTOCOL_ATTRIBUTES), (PROTOCOL_PERF, PERF_DOMAIN_ATTRIBUTES), (PROTOCOL_PERF, PERF_DESCRIBE_LEVELS), (PROTOCOL_PERF, PERF_DOMAIN_ATTRIBUTES), (PROTOCOL_PERF, PERF_DESCRIBE_LEVELS)]);
        assert_eq!(seq[1].2, vec![0], "域 0");
        assert_eq!(seq[4].2, vec![1, 0], "域 1、从第 0 条起");
        assert_eq!(top.n, 2);
        assert_eq!(perf_domain_name(&top.domains[0].0), "little");
        assert_eq!((top.domains[0].1[0].perf_val, top.domains[0].1[0].power, top.domains[0].2), (256, 300, 2));
        // 任一步非 SUCCESS → None（假固件第二域 DENIED）。
        let fail = perf_discover(|hdr, payload| {
            let (_, _, id, _) = header_parse(hdr);
            if id == PERF_DOMAIN_ATTRIBUTES && payload.first() == Some(&1) { return Some((STATUS_DENIED, [0; SHMEM_BODY_WORDS], 0)); }
            let mut body = [0u32; SHMEM_BODY_WORDS];
            let n = match id { PERF_PROTOCOL_ATTRIBUTES => { body[0] = 2; 1 } PERF_DESCRIBE_LEVELS => { body[0] = 0; 1 } _ => 8 };
            Some((STATUS_SUCCESS, body, n))
        }, false);
        assert!(fail.is_none(), "第二域被拒 → 整个发现放弃");
        // 传输失败（None）→ None；域数超上限 → None。
        assert!(perf_discover(|_, _| None, false).is_none());
        assert!(perf_discover(|_, _| { let mut b = [0u32; SHMEM_BODY_WORDS]; b[0] = 5; Some((STATUS_SUCCESS, b, 1)) }, false).is_none());
    }
    #[test]
    fn describe_levels_pages_until_remaining_zero() {
        // 假固件：两页——第 0 页 2 条（remaining 2），第 2 页 2 条（remaining 0）；第三条重复第一条的频（去重）。
        let mut tokens = TokenPool::EMPTY;
        let (rows, k, trunc) = perf_describe_levels_all(
            &mut |hdr, payload| {
                assert_eq!((header_parse(hdr).1, header_parse(hdr).2), (PROTOCOL_PERF, PERF_DESCRIBE_LEVELS));
                let mut body = [0u32; SHMEM_BODY_WORDS];
                match payload[1] {
                    0 => { body[0] = 2 | 2 << 16; body[1] = 256; body[2] = 600; body[3] = 300; body[4] = 512; body[5] = 1200; body[6] = 300; Some((STATUS_SUCCESS, body, 7)) }
                    2 => { body[0] = 2; body[1] = 1024; body[2] = 2400; body[3] = 300; body[4] = 256; body[5] = 580; body[6] = 300; Some((STATUS_SUCCESS, body, 7)) }
                    _ => None,
                }
            },
            || tokens.alloc(),
            1,
            1000,
            false,
        ).unwrap();
        assert_eq!((k, trunc), (3, false), "4 条去重成 3 档、未截断");
        assert_eq!(rows[0], EmOpp { freq_khz: 256_000, power_uw: 580 }, "同频留最低功耗");
        assert_eq!(rows[2], EmOpp { freq_khz: 1_024_000, power_uw: 2400 });
        // 撒谎的固件：每页都说还剩却给空页 → None；永远 remaining≠0 → 页数上限 → None。
        let bad = perf_describe_levels_all(&mut |_, _| { let mut b = [0u32; SHMEM_BODY_WORDS]; b[0] = 0 | 1 << 16; Some((STATUS_SUCCESS, b, 1)) }, || Some(1), 0, 1000, false);
        assert!(bad.is_none(), "空页却说还有");
        let mut calls = 0usize;
        let loop_ = perf_describe_levels_all(&mut |_, _| { calls += 1; let mut b = [0u32; SHMEM_BODY_WORDS]; b[0] = 1 | 1 << 16; b[1] = 100 + calls as u32; b[2] = 10; b[3] = 1; Some((STATUS_SUCCESS, b, 4)) }, || Some(1), 0, 1000, false);
        assert!(loop_.is_none(), "页数上限兜住");
        assert_eq!(calls, DESCRIBE_PAGES_MAX);
    }
    #[test]
    fn perf_level_picks_the_lowest_opp_that_fits_with_headroom() {
        // 四档：250/500/750 MHz，容量 341/682/1024（系统顶频 1 GHz）。
        let pts = [
            EmPointRow { freq_khz: 250_000, power_mw: 5, capacity: 256 },
            EmPointRow { freq_khz: 500_000, power_mw: 15, capacity: 512 },
            EmPointRow { freq_khz: 1_000_000, power_mw: 50, capacity: 1024 },
        ];
        // util 200 → 要 245 → 第 0 档（256）；util 300 → 要 368 → 第 1 档；util 900 → 要 1103 → 顶档。
        assert_eq!(perf_level_index_for_util(&pts, 3, 200), Some(0));
        assert_eq!(perf_level_index_for_util(&pts, 3, 300), Some(1));
        assert_eq!(perf_level_index_for_util(&pts, 3, 900), Some(2));
        assert_eq!(perf_level_index_for_util(&pts, 3, 0), Some(0), "零需求取最低档");
        assert_eq!(perf_level_index_for_util(&pts, 0, 100), None, "空表");
        // 发给固件的是该档的 perf_val（level_indexing 模式则发 level_index）。
        assert_eq!(perf_level_set_payload(2, 500), [2, 500]);
    }
    #[test]
    fn limits_band_pins_or_opens_a_window_around_the_chosen_level() {
        let raw = [
            PerfOpp { perf_val: 512, power: 15, transition_latency_us: 0, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 0, power: 1, transition_latency_us: 0, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 256, power: 5, transition_latency_us: 0, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 256, power: 4, transition_latency_us: 0, indicative_freq: 0, level_index: 0 },
            PerfOpp { perf_val: 1024, power: 50, transition_latency_us: 0, indicative_freq: 0, level_index: 0 },
        ];
        let (sorted, k) = perf_opps_sorted(&raw).unwrap();
        assert_eq!((k, sorted[0].perf_val, sorted[1].perf_val, sorted[2].perf_val), (3, 256, 512, 1024), "零 level 丢、同 level 去重、升序");
        // 钉死：min = max = 该档。
        assert_eq!(perf_limits_band(&sorted, k, 1, 0), Some((512, 512)));
        // 开窗 ±1：[256, 1024]；两端夹取不越界。
        assert_eq!(perf_limits_band(&sorted, k, 1, 1), Some((256, 1024)));
        assert_eq!(perf_limits_band(&sorted, k, 0, 1), Some((256, 512)));
        assert_eq!(perf_limits_band(&sorted, k, 2, 5), Some((256, 1024)), "窗再宽也夹在表内");
        // 越界 level → None；报文 = domain / range_max / range_min。
        assert!(perf_limits_band(&sorted, k, 3, 0).is_none());
        assert_eq!(perf_limits_set_payload(1, 1024, 256), [1, 1024, 256]);
    }
    #[test]
    fn level_set_value_depends_on_indexing_mode() {
        let raw = [PerfOpp { perf_val: 256, power: 5, transition_latency_us: 0, indicative_freq: 0, level_index: 0 }, PerfOpp { perf_val: 1024, power: 50, transition_latency_us: 0, indicative_freq: 0, level_index: 0 }];
        let (sorted, k) = perf_opps_sorted(&raw).unwrap();
        assert_eq!(perf_level_value(&sorted, k, 1, false), Some(1024), "绝对 level");
        assert_eq!(perf_level_value(&sorted, k, 1, true), Some(1), "indexing 模式发下标");
        assert_eq!(perf_level_value(&sorted, k, 0, true), Some(0));
        assert!(perf_level_value(&sorted, k, 2, false).is_none());
    }
    #[test]
    fn base_attributes_and_protocol_list_parse() {
        // 属性：10 个协议、3 个 agent。
        let attrs = base_attrs_parse(&[10 | 3 << 8]).unwrap();
        assert_eq!(attrs, (10, 3));
        assert!(base_attrs_parse(&[]).is_none());
        // 协议清单：本页 5 个 → 0x10 0x11 0x13 0x14 0x15 按字节打包进两词。
        let body = [5u32, 0x10 | 0x11 << 8 | 0x13 << 16 | 0x14 << 24, 0x15];
        let (ret, ids, k) = base_list_protocols_parse(&body, 3).unwrap();
        assert_eq!((ret, k), (5, 5));
        assert_eq!(&ids[..k], &[0x10, 0x11, 0x13, 0x14, 0x15]);
        // 声称 7 个但只给 1 词（4 字节）→ None；空包 → None。
        assert!(base_list_protocols_parse(&[7, 0], 2).is_none());
        assert!(base_list_protocols_parse(&[], 0).is_none());
        assert_eq!(base_discover_agent_payload(0), [0]);
        // BASE 消息号对拍（Linux base.c 枚举）。
        assert_eq!((BASE_DISCOVER_VENDOR, BASE_DISCOVER_LIST_PROTOCOLS, BASE_RESET_AGENT_CONFIGURATION), (0x3, 0x6, 0xB));
    }
    #[test]
    fn perf_domains_bind_cpus_to_scmi_domain_ids() {
        const FDT: &[u8] = include_bytes!("fixtures/perf-domains.dtb");
        let pd = parse_perf_domains(FDT).unwrap();
        assert_eq!(pd.n, 3, "禁用的 cpu@800 跳过");
        assert_eq!(pd.pairs[0], (0, 0), "cpu0 → 域 0");
        assert_eq!(pd.pairs[1], (1, 0), "cpu1 → 域 0（同簇同域）");
        assert_eq!(pd.pairs[2], (0x100, 1), "cpu@100 → 域 1");
        // 无 /cpus → None；畸形 → None。
        let none = build_fdt(&[], &[]);
        assert!(parse_perf_domains(&none).is_none());
        assert!(parse_perf_domains(&[0u8; 64]).is_none());
        // 有 /cpus 但没人带 performance-domain → n == 0（SCMI 域掩码无从绑定）。
        let bare = build_fdt(&[], &[("cpus", &[])]);
        assert_eq!(parse_perf_domains(&bare).unwrap().n, 0);
    }
    #[test]
    fn domain_masks_join_affinities_to_kernel_cpu_numbers() {
        const FDT: &[u8] = include_bytes!("fixtures/perf-domains.dtb");
        let pd = parse_perf_domains(FDT).unwrap();
        // 核号表按文档序乱排：核 0 = aff 0x100、核 1 = aff 0、核 2 = aff 1 → 域 0 掩码 0b110、域 1 掩码 0b001。
        let m = perf_domain_masks(&pd, &[0x8000_0100, 0x8000_0000, 0x8000_0001]);
        assert_eq!(m.n, 2);
        assert_eq!(m.rows[..m.n], [(0, 0b110), (1, 0b001)], "域号升序，MT/RES1 位不算");
        // 对不上的核号表 → 全跳过；空表 → n 0。
        assert_eq!(perf_domain_masks(&pd, &[0x200]).n, 0);
        assert_eq!(perf_domain_masks(&PerfDomains { pairs: [(0, 0); 32], n: 0 }, &[0]).n, 0);
    }
    #[test]
    fn shmem_reg_follows_the_phandle_and_parent_address_cells() {
        const FDT: &[u8] = include_bytes!("fixtures/scmi.dtb");
        // 父 /reserved-memory 是 #address-cells = 2：reg = <0x0 0x43e10800 …> → 0x43e10800。
        assert_eq!(scmi_shmem_reg(FDT), Some(0x43e1_0800));
        // 畸形 → None。
        assert!(scmi_shmem_reg(&[0u8; 64]).is_none());
    }
    #[test]
    fn sync_exchange_honours_an_injected_wakeup_after_the_call_returns() {
        // a2p 中断形态：SMC 立刻返回、回包已落在通道但完成由稍后的中断告知——完成信号来自中断（poll 闭包）
        // 而不是缓冲里的状态字。前两次轮询没醒（None → 读缓冲：BUSY，继续等），第三次中断报告 FREE。
        let mut ch = [0u8; 128];
        shmem_set_status(&mut ch, CHAN_FREE).unwrap();
        let hdr = msg_header(MSG_TYPE_COMMAND, PROTOCOL_PERF, PERF_LIMITS_GET, 3);
        let mut polls = 0u32;
        let r = sync_exchange(&mut ch, hdr, &[1], |c, _t| {
            shmem_write_msg(c, hdr, &[STATUS_SUCCESS as u32, 900, 300]).unwrap(); // 回包落地，状态仍 BUSY
            true
        }, |_buf| {
            polls += 1;
            if polls < 3 { None } else { Some(CHAN_FREE) }
        }, 8).unwrap();
        assert_eq!((r.0, r.2), (STATUS_SUCCESS, 2), "中断报告 FREE 后读到回包");
        assert_eq!(polls, 3, "写消息前轮 1 次（None → 读缓冲 FREE 直通），call 后第 2 次没醒、第 3 次醒");
        assert_eq!(shmem_status(&ch), Some(CHAN_FREE), "结束后内核清 FREE");
    }

    #[test]
    fn protocols_from_firmware_scmi_node() {
        // dtc 产出的三层样件：/firmware/scmi/protocol@10、@13（手搓夹具只有两层，深层走查以 dtc 为准）。
        const FDT: &[u8] = include_bytes!("fixtures/scmi.dtb");
        let info = parse_protocols(FDT).expect("dtb ok").expect("scmi node");
        assert_eq!((info.count, info.protocols[0], info.protocols[1]), (2, 0x10, 0x13));
        assert!(info.has(PROTOCOL_PERF) && info.has(PROTOCOL_BASE) && !info.has(0x11));
        // SMC 传输参数（Linux smc.c 口径）：函数号来自 arm,smc-id、smc-param 兼容串、shmem 在场。
        assert_eq!(info.smc_id, Some(0xC200_0010));
        assert!(info.smc_param && info.has_shmem);
        // 有 /firmware 无 scmi → Some(None)；无 /firmware（路径不存在）→ None；畸形 → None。
        let no_scmi = build_fdt(&[], &[("firmware", &[("compatible", b"x\0".to_vec())])]);
        assert!(parse_protocols(&no_scmi).unwrap().is_none());
        let no_fw = build_fdt(&[], &[("other", &[])]);
        assert!(parse_protocols(&no_fw).is_none());
        assert!(parse_protocols(&[0u8; 64]).is_none());
    }
}
