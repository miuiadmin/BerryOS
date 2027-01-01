//! K4：SCMI 执行层骨架（内核侧）。通道缓冲由内核提供（128 B，按 shmem 布局用），token 池内置；
//! 传输用闭包注入——真机接 `arm,smc-id` 的 SMC/HVC（按 conduit），QEMU 没有 SCMI 固件，ktest 用
//! 假传输钉状态机与对拍律。纯律全在 `berry_dtbface::scmi`，这里只做"把真传输插进来"的那一层。

use berry_dtbface::scmi::{self, ExchangeError, SHMEM_BODY_WORDS, TOKEN_MIN, TokenPool};

/// 通道缓冲：**借** DT `shmem` 页（固件读的是那一页，内核静态缓冲它看不见），经 direct map 拿到
/// `'static` 可写视图；单持有者（boot 期构造、此后本通道独占——与真机一个 agent 一条通道同构）。
pub struct ScmiChannel {
    buf: &'static mut [u8],
    tokens: TokenPool,
}

/// 最小通道长（头 + 一个状态字）；上限一页。
pub const SHMEM_BYTES: usize = 128;
pub const SHMEM_PAGE: usize = 4096;

/// 一次同步交换的结果（状态码 + 返回体 + 有效词数）。
pub type Exchange = (i32, [u32; SHMEM_BODY_WORDS], usize);

impl ScmiChannel {
    /// 把 DT `shmem` 的物理页接成通道：pa 须页对齐、`len` 在 `[SHMEM_MIN_LEN, 4096]`；
    /// 经 direct map（`phys_to_virt`）取可写视图。ktest 用内核静态页折算 PA 走同一条路。
    pub fn from_pa(pa: u64, len: usize) -> Option<Self> {
        if pa % SHMEM_PAGE as u64 != 0 || len < scmi::SHMEM_MIN_LEN || len > SHMEM_PAGE {
            return None;
        }
        let va = berry_mm::va::phys_to_virt(pa as usize);
        if va == 0 {
            return None;
        }
        // SAFETY: 调用契约——pa 是平台保留给本 agent 的 shmem 页、本通道独占；长度已校验在一页内。
        let buf: &'static mut [u8] = unsafe { core::slice::from_raw_parts_mut(va as *mut u8, len) };
        Some(Self { buf, tokens: TokenPool::EMPTY })
    }

    /// 通道缓冲的物理地址（给传输闭包折算页号/偏移用；ktest 对拍）。
    pub fn pa(&self) -> u64 {
        (self.buf.as_ptr() as usize).wrapping_sub(berry_hal_aarch64::KERNEL_VA_BASE) as u64
    }

    /// 把通道置 FREE（首次映射后调一次）。
    pub fn init(&mut self) {
        scmi::shmem_set_status(&mut self.buf, scmi::CHAN_FREE);
    }

    /// 同步交换：`transport(buf, token)` 返 false = 传输失败。
    pub fn exchange(
        &mut self,
        protocol: u8,
        message_id: u8,
        payload: &[u32],
        transport: impl FnOnce(&mut [u8], u16) -> bool,
        max_poll: u32,
    ) -> Result<Exchange, ExchangeError> {
        let token = self.tokens.alloc().ok_or(ExchangeError::Transport)?;
        let header = scmi::msg_header(scmi::MSG_TYPE_COMMAND, protocol, message_id, token);
        // 失败也回收 token——`?` 早返会漏（ktest 第一轮抓到：失败一次 token 2 仍 in_use）。
        let r = scmi::sync_exchange(&mut self.buf, header, payload, transport, |_| None, max_poll);
        self.tokens.release(token);
        r
    }

    /// PERF 三步发现（协议属性 → 每域属性 → 每域 OPP 首屏）经本通道：每次调用新造一个传输
    /// （`make_transport`，真机 = `transport(args, loc)`），状态/返回体经 `exchange` 回来。
    /// 任一步失败 → None（半张 EM 不要）。
    pub fn discover_perf<T>(&mut self, make_transport: impl Fn() -> T, v4: bool) -> Option<berry_dtbface::scmi::PerfTop>
    where
        T: FnOnce(&mut [u8], u16) -> bool,
    {
        let mut call = |hdr: u32, payload: &[u32]| -> Option<(i32, [u32; SHMEM_BODY_WORDS], usize)> {
            let (_, proto, id, _) = scmi::header_parse(hdr);
            let (st, body, n) = self.exchange(proto, id, payload, make_transport(), 64).ok()?;
            Some((st, body, n))
        };
        scmi::perf_discover(&mut call, v4)
    }

    /// DESCRIBE_LEVELS 翻页经本通道（`level_index += returned` 直到 remaining == 0，页数上限在纯律里）；
    /// 返回 (去重升序 OPP 行, 有效数, 是否超定长被截)。token 由本方法的池分配（与发现序共用纯律签名）。
    pub fn describe_levels_all<T>(
        &mut self,
        domain: u32,
        mult_factor: u32,
        v4: bool,
        make_transport: impl Fn() -> T,
    ) -> Option<([scmi::EmOpp; scmi::EM_OPP_MAX], usize, bool)>
    where
        T: FnOnce(&mut [u8], u16) -> bool,
    {
        let mut call = |hdr: u32, payload: &[u32]| -> Option<(i32, [u32; SHMEM_BODY_WORDS], usize)> {
            let (_, proto, id, _) = scmi::header_parse(hdr);
            let (st, body, n) = self.exchange(proto, id, payload, make_transport(), 64).ok()?;
            Some((st, body, n))
        };
        let mut pool = TokenPool::EMPTY;
        let (rows, k, trunc) = scmi::perf_describe_levels_all(&mut call, || pool.alloc(), domain, mult_factor, v4)?;
        Some((rows, k, trunc))
    }

    /// 当前通道状态字（ktest/诊断）。
    pub fn status(&self) -> Option<u32> {
        scmi::shmem_status(&self.buf)
    }

    pub fn token_in_use(&self, t: u16) -> bool {
        self.tokens.in_use(t)
    }
}

/// `TOKEN_MIN` 可见性（ktest 对拍）。
pub const TOKEN_FLOOR: u16 = TOKEN_MIN;

/// shmem 通道的物理地址（真机 = DT `shmem` 节点的 `reg`；`ScmiChannel` 的缓冲必须就落在这一页——
/// 真板接法是把该页映射进来当 `buf`，QEMU 骨架先用内核静态缓冲 + 假地址验参数映射）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShmemLoc {
    pub pa: u64,
}

/// 传输闭包的参数映射律（可注入 `call`）：`call(fnid, page, offset) == 0` 才算传输成功——
/// 真机 `call = psci::smccc_call3`，ktest 注入假 call 钉 (fnid, pa>>12, pa&0xFFF) 与 a0 判律。
pub fn transport_with(
    call: impl FnOnce(u64, u64, u64) -> u64,
    args: berry_dtbface::scmi::SmcCallArgs,
    _shmem: ShmemLoc,
) -> impl FnOnce(&mut [u8], u16) -> bool {
    // page/offset 已在 `args` 里折算；`ShmemLoc` 留给映射层把 DT shmem 页接到 `buf`。
    move |_buf, _token| {
        let a0 = call(u64::from(args.fnid), u64::from(args.x1_page), u64::from(args.x2_offset));
        berry_dtbface::scmi::smc_result_ok(a0)
    }
}

/// 真传输（真机）：`arm,smc-id` + shmem 页号/偏移 → `smccc_call3`。
pub fn transport(args: berry_dtbface::scmi::SmcCallArgs, shmem: ShmemLoc) -> impl FnOnce(&mut [u8], u16) -> bool {
    transport_with(berry_hal_aarch64::psci::smccc_call3, args, shmem)
}

/// ktest 专用：一页对齐的静态页，按高半直映折算 PA 走 `from_pa`——与真机"DT shmem 页 → 通道"同一条路。
#[repr(align(4096))]
struct KtestPage([u8; 4096]);

static mut KTEST_SHMEM: KtestPage = KtestPage([0; 4096]);

/// ktest 通道（单例：ktest 单核、串行）。
pub fn scmi_test_channel() -> ScmiChannel {
    // SAFETY: 静态页地址只读取来折算；from_pa 再以独占视图接管（ktest 串行、唯一持有者）。
    let va = (&raw const KTEST_SHMEM) as usize;
    let pa = va.wrapping_sub(berry_hal_aarch64::KERNEL_VA_BASE) as u64;
    ScmiChannel::from_pa(pa, 4096).expect("ktest 静态页接成通道")
}

/// 真板 glue（fw_cfg `opt/berry/scmi` = "1" 才开，默认关）：DT 协议/页地址/绑定 → 借页通道 → 传输闭包 →
/// PERF 发现 → 每域 OPP → EM 点表（系统顶频归一）→ 域掩码 → `berry_sched::em_register`。任一步失败打一行
/// 原因并返回 false（不碰已注册的 EM）；QEMU 没有 SCMI 固件，这条路的真跑只在真板。
pub fn boot_probe(p: &crate::platform_cpu::Platform, mpidrs: &[u64]) -> bool {
    use berry_hal_aarch64::uart_puts as puts;
    // 闸门两源：QEMU 的 fw_cfg `opt/berry/scmi`="1"，或真板 bootloader 传的 `/chosen/bootargs` 含
    // `berry,scmi-probe`（`Platform::parse` 时读好——真板没有 fw_cfg，只有 fw_cfg 一源真板永远开不了）。
    if !(p.scmi_gate || fwcfg_gate()) {
        return false;
    }
    let fail = |why: &[u8]| -> bool {
        puts(b"SCMI boot probe failed: ");
        puts(why);
        puts(b"\n");
        false
    };
    let Some(Some(info)) = p.scmi else { return fail(b"no /firmware/scmi") };
    if !info.has(scmi::PROTOCOL_PERF) {
        return fail(b"no perf protocol");
    }
    let Some(reg) = p.scmi_reg else { return fail(b"no shmem reg") };
    if info.smc_id.is_none() {
        return fail(b"no arm,smc-id");
    }
    let Some(args) = scmi::smc_call_args(&info, reg) else {
        return fail(b"shmem pa too high for smccc x1 (>= 2^44)");
    };
    let Some(mut ch) = ScmiChannel::from_pa(reg, SHMEM_BYTES) else { return fail(b"shmem page unaligned") };
    ch.init();
    let loc = ShmemLoc { pa: reg };
    let Some(top) = ch.discover_perf(|| transport(args, loc), false) else { return fail(b"perf discovery") };
    // 系统顶频 = 所有域顶档的最大值（容量归一基准）——按**全表**（翻页后）算，不按首屏。
    let mut mults = [0u32; 4];
    for (d, (da, _, _)) in top.domains[..top.n].iter().enumerate() {
        if d < 4 {
            mults[d] = scmi::perf_mult_factor(da.sustained_freq_khz, da.sustained_perf_level);
        }
    }
    let Some(pd) = p.perf_domains else { return fail(b"no /cpus") };
    let masks = scmi::perf_domain_masks(&pd, mpidrs);
    if masks.n == 0 {
        return fail(b"no performance-domain binding");
    }
    // 每个绑定域的 OPP 全表（翻页）：EM 注册与 DVFS governor **同一份**——单源，避免「首屏表 vs 全表」。
    let mut full: [([scmi::EmOpp; scmi::EM_OPP_MAX], usize); SCMI_DOMAINS_MAX] = [([scmi::EmOpp { freq_khz: 0, power_uw: 0 }; scmi::EM_OPP_MAX], 0); SCMI_DOMAINS_MAX];
    let mut sys_max = 0u64;
    for (slot, &(dom, _)) in masks.rows[..masks.n].iter().enumerate() {
        if dom as usize >= top.n || slot >= SCMI_DOMAINS_MAX {
            continue;
        }
        let Some((rows, kr, _trunc)) = ch.describe_levels_all(dom, mults[dom as usize], false, || transport(args, loc)) else { continue };
        if let Some(mx) = rows[..kr].iter().map(|r| r.freq_khz).max() {
            sys_max = sys_max.max(mx);
        }
        full[slot] = (rows, kr);
    }
    if sys_max == 0 {
        return fail(b"no opp rows");
    }
    let mut registered = 0usize;
    let mut slot_pts: [([scmi::EmPointRow; scmi::EM_OPP_MAX], usize); SCMI_DOMAINS_MAX] = [([scmi::EmPointRow { freq_khz: 0, power_mw: 0, capacity: 0 }; scmi::EM_OPP_MAX], 0); SCMI_DOMAINS_MAX];
    for (slot, &(dom, mask)) in masks.rows[..masks.n].iter().enumerate() {
        if dom as usize >= top.n {
            puts(b"SCMI perf domain ");
            berry_hal_aarch64::uart_put_dec(u64::from(dom));
            puts(b" not in firmware list\n");
            continue;
        }
        if slot >= SCMI_DOMAINS_MAX {
            continue;
        }
        let (rows, kr) = full[slot];
        if kr == 0 {
            continue;
        }
        let Some((pts, kp)) = scmi::em_rows_to_points(&rows, kr, sys_max) else { continue };
        let mut points = [berry_sched::EmPoint { freq_khz: 0, power_mw: 0, capacity: 0 }; scmi::EM_OPP_MAX];
        for (i, q) in pts[..kp].iter().enumerate() {
            points[i] = berry_sched::EmPoint { freq_khz: q.freq_khz.min(u64::from(u32::MAX)) as u32, power_mw: q.power_mw, capacity: q.capacity };
        }
        if berry_sched::em_register(slot, mask, &points[..kp]) {
            registered += 1;
            slot_pts[slot] = (pts, kp);
        }
    }
    // 填 DVFS 单例：与 EM 域同序（slot = EM 域号），点表就是注册 EM 用的那份；记下传输参数供进程侧 drain。
    // SAFETY: boot 期单核、IRQ 未开。
    {
        let st = unsafe { &mut *core::ptr::addr_of_mut!(DVFS) };
        for (slot, &(dom, mask)) in masks.rows[..masks.n].iter().enumerate() {
            if dom as usize >= top.n || slot >= SCMI_DOMAINS_MAX {
                continue;
            }
            let (pts, kp) = slot_pts[slot];
            if kp == 0 {
                continue;
            }
            st.govs[slot] = PerfGovernor { points: pts, n: kp, mult_factor: mults[dom as usize], rate_limit_us: top.domains[dom as usize].0.rate_limit_us, adaptive: true, ..PerfGovernor::EMPTY };
            st.masks[slot] = mask;
            st.scmi_ids[slot] = dom;
            st.n = st.n.max(slot + 1);
        }        // SAFETY: 同上；单写者。
        unsafe {
            DVFS_ARGS = Some(args);
            DVFS_LOC = Some(loc);
        }
    }
    DVFS_ON.store(registered > 0, core::sync::atomic::Ordering::Release);
    if registered > 0 {
        berry_sched::set_idle_enter_hook(Some(dvfs_drain_idle));
    }
    puts(b"SCMI perf domains=");
    berry_hal_aarch64::uart_put_dec(registered as u64);
    puts(b"/");
    berry_hal_aarch64::uart_put_dec(masks.n as u64);
    puts(b" sys_max_khz=");
    berry_hal_aarch64::uart_put_hex64(sys_max);
    puts(b"\n");
    registered > 0
}

// ── DVFS 消费侧：域级 governor（纯律 + 可注入时钟）────────────────────────────────────

/// 一个 SCMI PERF 域的 governor 状态：EM 点表（升序）、indexing 模式、带窗、限速、上次发档。
pub struct PerfGovernor {
    pub points: [scmi::EmPointRow; scmi::EM_OPP_MAX],
    pub n: usize,
    /// perf_val = freq_khz / mult（行由 level × mult 得来，整除精确）——LEVEL/LIMITS 的值都从点表反推，
    /// 不另存 PerfOpp 表（翻页后的全表只在点表里，避免「首屏表 vs 全表」下标错位）。
    pub mult_factor: u32,
    pub level_indexing: bool,
    /// 0 = 钉死一档（LEVEL_SET 语义）；>0 = LIMITS 带窗 ±w（固件在窗内自选）。
    pub window: usize,
    /// 域属性 rate_limit_us（两次下发之间的最小间隔）。
    pub rate_limit_us: u32,
    /// 自适应：tick 推 util 样本进环，抖动律定窗（覆盖静态 `window`）。
    pub adaptive: bool,
    pub samples: [u32; 8],
    pub samples_n: usize,
    pub last_level: Option<usize>,
    /// 上次下发时刻（None = 从未）——不用 0 当哨兵：t=0 合法下发过一次就会被当成从未下发。
    pub last_set_ns: Option<u64>,
}

impl PerfGovernor {
    pub const EMPTY: Self = Self {
        points: [scmi::EmPointRow { freq_khz: 0, power_mw: 0, capacity: 0 }; scmi::EM_OPP_MAX],
        n: 0,
        mult_factor: 0,
        level_indexing: false,
        window: 0,
        rate_limit_us: 0,
        adaptive: false,
        samples: [0; 8],
        samples_n: 0,
        last_level: None,
        last_set_ns: None,
    };

    /// 决策：需求（1024 制 util）→ 目标档；同档或限速窗内 → None（不下发）；否则给出要发的报文
    /// （window 0：`[domain, level]`；带窗：`[domain, range_max, range_min]`）。档表空 → None。
    pub fn decide(&mut self, domain: u32, util: u32, now_ns: u64) -> Option<Vec2Payload> {
        self.push_sample(util);
        if self.adaptive {
            self.window = adaptive_window(&self.samples[..self.samples_n.min(8)], self.samples_n.min(8));
        }
        let idx = scmi::perf_level_index_for_util(&self.points, self.n, util)?;
        let cooled = self.last_set_ns.is_none_or(|t| now_ns.saturating_sub(t) >= u64::from(self.rate_limit_us) * 1000);
        if !cooled || self.last_level == Some(idx) {
            return None;
        }
        self.last_level = Some(idx);
        self.last_set_ns = Some(now_ns);
        if self.window == 0 {
            let v = self.level_value(idx)?;
            Some(Vec2Payload::Level(scmi::perf_level_set_payload(domain, v)))
        } else {
            let lo = idx.saturating_sub(self.window);
            let hi = (idx + self.window).min(self.n - 1);
            Some(Vec2Payload::Limits(scmi::perf_limits_set_payload(domain, self.level_value(hi)?, self.level_value(lo)?)))
        }
    }
    fn push_sample(&mut self, u: u32) {
        if self.samples_n < self.samples.len() {
            self.samples[self.samples_n] = u;
            self.samples_n += 1;
        } else {
            self.samples.copy_within(1..8, 0);
            self.samples[7] = u;
        }
    }

    fn level_value(&self, idx: usize) -> Option<u32> {
        if idx >= self.n {
            return None;
        }
        Some(if self.level_indexing {
            idx as u32
        } else {
            (self.points[idx].freq_khz / u64::from(self.mult_factor.max(1))) as u32
        })
    }
}

/// 域需求聚合律：域内各核 util 取**最大**（Linux schedutil 对一个 policy 取各核 freq_util 的最大——
/// 频率是整个域共享的，最快的核决定档位；求和会把两个 50% 的核推到顶档，那是 EAS 的 pd_util 口径不是频率口径）。
/// 掩码位越界（≥ utils.len()）忽略；空掩码 → 0。
pub fn domain_util(utils: &[u32], mask: u32) -> u32 {
    let mut u = 0u32;
    for (i, &x) in utils.iter().enumerate() {
        if i < 32 && mask & (1 << i) != 0 {
            u = u.max(x);
        }
    }
    u
}

/// 要发的报文（两形之一）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vec2Payload {
    Level([u32; 2]),
    Limits([u32; 3]),
}

/// governor 的 OPP 基准表（按 perf_val 升序去重）——`decide` 的 `sorted` 入参由它来。
pub fn governor_sorted(opps: &[scmi::PerfOpp]) -> Option<([scmi::PerfOpp; scmi::EM_OPP_MAX], usize)> {
    scmi::perf_opps_sorted(opps)
}

// ── DVFS 消费侧：tick 算、闲时发（IRQ 语境纪律：零分配、纯原子；SMC 不在 IRQ 里自旋）────────

/// 域级 DVFS 状态（boot_probe 注册后填；单例、boot 期写、此后 tick 只读掩码 + 写 pending）。
pub struct DvfsState {
    pub govs: [PerfGovernor; SCMI_DOMAINS_MAX],
    pub masks: [u32; SCMI_DOMAINS_MAX],
    pub scmi_ids: [u32; SCMI_DOMAINS_MAX],
    pub n: usize,
    /// tick 算出、待闲时下发的报文（每域至多一条，新的覆盖旧的——档位以最新需求为准）。
    pub pending: [Option<Vec2Payload>; SCMI_DOMAINS_MAX],
}

pub const SCMI_DOMAINS_MAX: usize = 4;

impl DvfsState {
    pub const EMPTY: Self = Self {
        govs: [PerfGovernor::EMPTY; SCMI_DOMAINS_MAX],
        masks: [0; SCMI_DOMAINS_MAX],
        scmi_ids: [0; SCMI_DOMAINS_MAX],
        n: 0,
        pending: [None; SCMI_DOMAINS_MAX],
    };

    /// 纯决策：各核 util → 各域需求 → governor 决策 → 写 pending。返回有 pending 的域数。
    pub fn decide_all(&mut self, utils: &[u32], now_ns: u64) -> usize {
        let mut k = 0usize;
        for d in 0..self.n {
            let u = domain_util(utils, self.masks[d]);
            if let Some(pl) = self.govs[d].decide(self.scmi_ids[d], u, now_ns) {
                self.pending[d] = Some(pl);
            }
            if self.pending[d].is_some() {
                k += 1;
            }
        }
        k
    }

    /// 闲时下发（进程语境）：把 pending 逐域经通道发出（LEVEL_SET 0x5 / LIMITS_SET 0x7），
    /// 发成功才清；传输失败留到下次。返回发出的条数。
    pub fn drain<T>(&mut self, ch: &mut ScmiChannel, make_transport: impl Fn() -> T) -> usize
    where
        T: FnOnce(&mut [u8], u16) -> bool,
    {
        let mut sent = 0usize;
        for d in 0..self.n {
            let Some(pl) = self.pending[d] else { continue };
            let (id, words, len) = match pl {
                Vec2Payload::Level(w) => (scmi::PERF_LEVEL_SET, [w[0], w[1], 0], 2),
                Vec2Payload::Limits(w) => (scmi::PERF_LIMITS_SET, w, 3),
            };
            if ch.exchange(scmi::PROTOCOL_PERF, id, &words[..len], make_transport(), 64).is_ok() {
                self.pending[d] = None;
                sent += 1;
            }
        }
        sent
}
}


// ── 挂点：tick 侧只算（IRQ 语境）、进程侧 drain（DvfsState 单例；boot_probe 成功才开）────

/// DVFS 单例：boot 期由 `boot_probe` 填；tick 只写 pending（IRQ 语境 PSTATE.I=1、单 tick 源）。
pub static mut DVFS: DvfsState = DvfsState::EMPTY;
pub static mut DVFS_ARGS: Option<scmi::SmcCallArgs> = None;
pub static mut DVFS_LOC: Option<ShmemLoc> = None;
/// 闸门：false 时 tick 挂点零成本返回（QEMU 永远 false）。
pub static DVFS_ON: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// tick 挂点（IRQ 语境；`irq_tick_acct` 在 `scheduler_tick_entry` 之后调）：读各核 util → 决策写 pending。
/// 不发 SMC——发在进程语境（见 ④ idle_enter_hook，待）。返回写下的 pending 域数（诊断）。
pub fn dvfs_tick_hook(now_ns: u64) -> usize {
    if !DVFS_ON.load(core::sync::atomic::Ordering::Relaxed) || berry_hal_aarch64::smp::cpu_id() != 0 {
        // 只让 boot 核的 tick 当写者：decide_all 走的是静态单例，多核 tick 并发写会撞。
        return 0;
    }    let mut utils = [0u32; 32];
    for (i, u) in utils.iter_mut().enumerate() {
        *u = berry_sched::util::cpu_util(i);
    }
    // SAFETY: 单 tick 源、IRQ 屏蔽窗内独占写 pending；drain（进程语境）只读清 pending——
    // 新的覆盖旧的，清/写竞争最坏多发一次同档。
    let st = unsafe { &mut *core::ptr::addr_of_mut!(DVFS) };
    st.decide_all(&utils, now_ns)
}

/// drain 的多核互斥：idle 钩子每核都会进，抢不到锁就这一轮不 发（下轮 idle 再来）。
pub static DVFS_LOCK: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

/// idle 钩子（进程语境、锁窗外）：闸门开且有传输参数才 发；try-lock 失败直接返回。
pub fn dvfs_drain_idle() {
    if !DVFS_ON.load(core::sync::atomic::Ordering::Relaxed) {
        return;
    }
    if DVFS_LOCK.compare_exchange_weak(false, true, core::sync::atomic::Ordering::Acquire, core::sync::atomic::Ordering::Relaxed).is_err() {
        return;
    }
    // SAFETY: args/loc boot 期单写者；DVFS 的写者 = tick（boot 核 IRQ）与 drain（本锁独占）——
    // tick 只写 pending、drain 只读清 pending，字段级次序见 dvfs_tick_hook。
    let unlock = || DVFS_LOCK.store(false, core::sync::atomic::Ordering::Release);
    let (args, loc) = match (unsafe { DVFS_ARGS }, unsafe { DVFS_LOC }) {
        (Some(a), Some(l)) => (a, l),
        _ => return unlock(),
    };
    let mut ch = match ScmiChannel::from_pa(loc.pa, SHMEM_BYTES) {
        Some(c) => c,
        None => return unlock(),
    };
    ch.init();
    // SAFETY: 同上。
    let sent = unsafe { (&mut *core::ptr::addr_of_mut!(DVFS)).drain(&mut ch, || transport(args, loc)) };
    unlock();
    let _ = sent;
}

// ── 自适应带窗：按负载抖动决定 LIMITS 窗宽（钉死省 SMC；抖则放宽让固件在窗内自追）────

/// 抖动律：最近 k 个 util 样本的平均绝对差 / 均值。抖动 < 1/16 → 窗 0（钉死一档，最省往返）；
/// < 1/4 → 窗 1；否则 → 窗 2（上限）。样本不足 2 个 → 0（先钉死）。均值 0（空载）→ 0。
pub fn adaptive_window(samples: &[u32], k: usize) -> usize {
    let k = k.min(samples.len());
    if k < 2 {
        return 0;
    }
    let s = &samples[..k];
    let mean = s.iter().map(|&x| u64::from(x)).sum::<u64>() / k as u64;
    if mean == 0 {
        return 0;
    }
    let jitter = s.windows(2).map(|w| u64::from(w[0].abs_diff(w[1]))).sum::<u64>() / (k as u64 - 1);
    // 抖动率 = jitter / mean，用 ×16 / ×4 比较避免除法精度。
    if jitter * 16 < mean {
        0
    } else if jitter * 4 < mean {
        1
    } else {
        2
    }
}

fn fwcfg_gate() -> bool {
    let Some(key) = berry_hal_aarch64::fwcfg::find_file("opt/berry/scmi") else { return false };
    let mut gate = [0];
    key.size == 1 && berry_hal_aarch64::fwcfg::read_to(&key, &mut gate) && gate == *b"1"
}
