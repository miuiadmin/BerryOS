//! bootface —— 开机面（splash 形）的纯逻辑与 guest 侧胶水（开机双模式契约
//! 2026-11-30 §5/§6/§7/§8；车道 guifbd）。
//!
//! 两层：
//!
//! - **纯面**（host `cargo test --lib` 可测；零 syscall、零分配）：fbinfo 页解析
//!   [`FbInfo`]（第 6 域三态保留兼容读法 + 第 10 到 13 域 + 页内装载器日志；旧
//!   内核第 10 到 12 域全零 → 一切退成今天的行为）、词表到整形表的下标折叠
//!   [`Table`]（生产形剖面里权重为零的格不进表——`Shaper::new` 要求累计表严格
//!   递增，而 KTEST_SELFTEST 在生产形权重为零）、事件记录到「表下标 + 类别」的
//!   映射 [`table_event`]、节流判定 [`due`]、揭幕状态机 [`Reveal`] 的步进与
//!   tcg 硬切判定、α 混合像素式 [`blend_px`]。
//! - **guest 胶水**（`cfg(target_os = "linux")`，只在本服务 musl 侧编）：
//!   [`Splash`]——整形者（`Shaper`，表 `Box::leak` 常驻）、增量绘制器
//!   （`Renderer`，接管 BerryBoot 第 0 帧或自合成）、事件环读口（op=6）游标与
//!   节流、每拍 tick 出脏矩形。读不到、认不出、做不了的输入一律降级：不起面、
//!   不喂、不画，绝不 panic（契约 §0 降级律）。
//!
//! 时钟同源（读码）：事件环记录的 `t_ns` 是内核 `ticks_to_ns(cntvct())`
//! （`kernel/src/bootface.rs`），`berry_clock_read(CLOCK_MONOTONIC)` 是
//! `sys_clock_read` 读同一个 `CNTVCT_EL0` 换纳秒（`kernel/src/syscall.rs`），
//! 两者同一计数器、同一纪元（都无偏移），非二进频率下每次读数误差 ≤ 0.5 ns。
//! 所以事件时刻与本地拍点直接相减（`t_ms = t_ns ÷ 1_000_000`，u32 毫秒在开机
//! 窗内不回绕——49.7 天才满）。
//!
//! 像素语义（读码）：现役 blit 路径（`guest.rs` `blit_and_sample`）是无透明语义的
//! 原样字节拷；SUBMIT 随行缓冲的顶字节是 X 位、不是 alpha——光栅核
//! （`berry-gfx` `raster.rs`）落笔走 `TextureFormat::pack`，顶字节写 0；壁纸
//! 预缩放缓存的 `|= 0xFF00_0000` 只为 Argb 面 1-bit 透明键，落笔后仍被 `pack`
//! 归零。所以揭幕的 α 混合把源当不透明 XRGB：`out = round(src × k/N +
//! dst × (N−k)/N)`，顶字节沿用目的；`k = N` 时逐字节等于源（原样拷）。若将来
//! SUBMIT 缓冲真带预乘 alpha（批C 真 ARGB 生产者），改 [`blend_px`] 一处即可。

use berry_bootprogress::{BootForm, BootStage, Profile, STAGE_COUNT};
use berry_progface::{EventKind, FINAL_WINDOW_CAP_MS};
use berry_bootprogress::stage::SYS_GUIFBD;
use berry_hofface::bootinfo as bi;
use berry_sys::{boot_ev_hdr_read, boot_ev_hdr_write, BOOT_EV_HDR};

/// 硬件加速键在席（fbinfo 第 10 域 bit 11——`opt/berry/accel` 在席）。单源在
/// `berry_hofface::bootinfo::FLAG_ACCEL_HW`（内核写入侧同引），这里只是别名。
pub use berry_hofface::bootinfo::FLAG_ACCEL_HW as FLAG_HW_ACCEL;

/// 开机面形态（fbinfo 第 10 域低 8 位原值；3 及以上按 splash）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    /// 0 splash（含未指定）。
    Splash,
    /// 1 verbose。
    Verbose,
    /// 2 headless：不起任何开机面。
    Headless,
}

impl Face {
    /// 原值 → 形态（契约 §4：3 及以上内核按 0 处理）。
    #[inline]
    pub const fn from_raw(v: u64) -> Face {
        match (v & bi::FLAG_FACE_MASK) as u32 {
            berry_hofface::BOOT_FACE_VERBOSE => Face::Verbose,
            berry_hofface::BOOT_FACE_HEADLESS => Face::Headless,
            _ => Face::Splash,
        }
    }
}

/// fbinfo 页解析产物（契约 §5，一页 4096 字节；每域 8 字节小端）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FbInfo {
    pub fb_pa: u64,
    pub w: u64,
    pub h: u64,
    pub stride: u64,
    pub fmt: u32,
    /// 第 6 域原值（新内核三态 0/1/2；旧内核布尔）——gui 旗的兼容读法：
    /// `gui_mode != 0`。
    pub gui_mode: u64,
    /// 第 7 域刷新率（低 16 位）。
    pub hz: u16,
    /// 第 8/9 域软面板 cfg 两域原值。
    pub panel_d7: u64,
    pub panel_d8: u64,
    /// 第 10 域原值。
    pub flags: u64,
    pub face: Face,
    /// 生产形旗（`noktest` 在席）：FBW 整段不跑。
    pub prod_form: bool,
    /// 第 0 帧已在缓冲里（BerryBoot 画的）。
    pub logo_drawn: bool,
    /// 可见面是 BltOnly GOP。
    pub blt_only: bool,
    /// 硬件加速键在席（tcg 形的桶键取反）。
    pub hw_accel: bool,
    /// 第 11 域原值。
    pub kernel_truth_raw: u64,
    /// 第 11 域低 16 位：内核纪元末真值（‰）。
    pub kernel_permille: u16,
    /// 第 11 域次 8 位：当前阶段号。
    pub kernel_stage: u8,
    /// 第 11 域 bit 24：内核画过条区（只有 ktest 形会置）。
    pub kernel_bar_drawn: bool,
    /// 第 12 域低 32 位（装载器日志字节数，已按帽与页长夹取）。
    pub loader_log_len: usize,
    /// 第 13 域：`logo_rect` 四个 u16（x、y、w、h）。
    pub logo_rect: [u16; 4],
    /// 页是新格式（第 10、11、12 域任一非零）。旧内核三域全零 → 调用方一切
    /// 退成今天的行为（FBW 照跑、无开机面、首帧就是缓冲现状）。
    pub page_new: bool,
    /// 实际读到的页长（4096，或 svcmgr 旧快照重启路的 72）。
    pub page_len: usize,
}

/// 按字节偏移读一个小端 8 字节域；页不够长读零（缺域 = 旧内核形）。
fn rd_off(page: &[u8], off: usize) -> u64 {
    match page.get(off..off + 8) {
        Some(b) => u64::from_le_bytes(b.try_into().unwrap()),
        None => 0,
    }
}

impl FbInfo {
    /// 解析一页（短页按缺域读零——旧内核 72 字节页、旧 svcmgr 快照重启路同走）。
    pub fn parse(page: &[u8]) -> FbInfo {
        // 按字节偏移读一个 8 字节域（短页按缺域读零——旧内核 72 字节页、旧 svcmgr 快照
        // 重启路同走）。新域一律引 hofface 的 `OFF_*` 常量：首版胶水把「第 N 域」直接
        // 当下标（`rd(10)` = 字节 80 = 第 11 域），四域整体错后一格——splash 形靴里
        // 读到的旗其实是内核真值 440‰ 加阶段号 15（0xF01B8），碰巧低 8 位不小于 3
        // 才落回 splash，verbose 形因此永远到不了、形态桶恒判 tcg（2026-11-30 整合靴
        // 实抓）。
        let rd = |i: usize| -> u64 { rd_off(page, i * 8) };
        let flags = rd_off(page, bi::OFF_FLAGS);
        let truth = rd_off(page, bi::OFF_KERNEL_TRUTH);
        let log_len_raw = rd_off(page, bi::OFF_LOADER_LOG_LEN) & 0xFFFF_FFFF;
        let lr = rd_off(page, bi::OFF_LOGO_RECT);
        let mut logo_rect = [0u16; 4];
        for (i, slot) in logo_rect.iter_mut().enumerate() {
            *slot = ((lr >> (i * 16)) & 0xFFFF) as u16;
        }
        // 装载器日志：帽 2048，且不得越过实读页长。
        let room = page.len().saturating_sub(bi::OFF_LOADER_LOG);
        let loader_log_len = (log_len_raw as usize).min(bi::LOADER_LOG_CAP).min(room);
        FbInfo {
            fb_pa: rd(0),
            w: rd(1),
            h: rd(2),
            stride: rd(3),
            fmt: (rd(4) & 0xFFFF_FFFF) as u32,
            gui_mode: rd(5),
            hz: (rd(6) & 0xFFFF) as u16,
            panel_d7: rd(7),
            panel_d8: rd(8),
            face: Face::from_raw(flags),
            prod_form: flags & bi::FLAG_PROD_FORM != 0,
            logo_drawn: flags & bi::FLAG_LOGO_DRAWN != 0,
            blt_only: flags & bi::FLAG_FB_IS_BLT_ONLY != 0,
            hw_accel: flags & FLAG_HW_ACCEL != 0,
            kernel_permille: (truth & bi::TRUTH_PERMILLE_MASK) as u16,
            kernel_stage: ((truth & bi::TRUTH_STAGE_MASK) >> bi::TRUTH_STAGE_SHIFT) as u8,
            kernel_bar_drawn: truth & bi::TRUTH_BAR_DRAWN != 0,
            loader_log_len,
            logo_rect,
            flags,
            kernel_truth_raw: truth,
            page_new: flags != 0 || truth != 0 || log_len_raw != 0,
            page_len: page.len(),
        }
    }

    /// 今天 的 gui 旗读法（第 6 域非零即 GUI）——兼容旧内核布尔。
    #[inline]
    pub const fn gui(&self) -> bool {
        self.gui_mode != 0
    }

    /// FBW（帧缓冲写自验）跑不跑：只在生产形旗为假时跑（契约 §8）。旧内核
    /// 生产形旗读零 → 跑，与今天一致。
    #[inline]
    pub const fn wants_fbw(&self) -> bool {
        !self.prod_form
    }

    /// 起不起开机面：新格式页 ∧ GUI ∧ 非 headless。旧内核、非 GUI、headless
    /// 三者任一 → 不起（今天的行为）。
    #[inline]
    pub const fn face_wanted(&self) -> bool {
        self.page_new && self.gui_mode != 0 && !matches!(self.face, Face::Headless)
    }

    /// 第 0 帧是否真在缓冲里（接管时「一个像素不动画直接传」的判据）：
    /// `logo_drawn` 置 ∧ FBW 没跑。FBW 只在生产形旗为假时跑、跑过就清掉缓冲
    /// （ktest 形 BerryBoot 可能仍置 `logo_drawn`）——那种形要自合成第 0 帧。
    #[inline]
    pub const fn frame0_in_buffer(&self) -> bool {
        self.logo_drawn && self.prod_form
    }

    /// splash 形开机面（条）。
    #[inline]
    pub const fn splash_wanted(&self) -> bool {
        self.face_wanted() && matches!(self.face, Face::Splash)
    }

    /// verbose 形文字面。
    #[inline]
    pub const fn verbose_wanted(&self) -> bool {
        self.face_wanted() && matches!(self.face, Face::Verbose)
    }

    /// 形态桶（契约 §7）：`noktest` 在席 = 生产形；硬件加速键缺席 = tcg。
    #[inline]
    pub const fn form(&self) -> BootForm {
        BootForm::detect(self.prod_form, !self.hw_accel)
    }

    /// 页内装载器日志（契约 §5：512 起，帽 2048；有效长度见第 12 域）。
    pub fn loader_log<'a>(&self, page: &'a [u8]) -> &'a [u8] {
        let end = bi::OFF_LOADER_LOG.saturating_add(self.loader_log_len);
        if end > page.len() {
            return &[];
        }
        &page[bi::OFF_LOADER_LOG..end]
    }
}

// —— 整形表：词表下标 → 表下标的折叠 ——

/// 表下标哨兵：该格不进表。
pub const TABLE_NONE: u8 = 0xFF;

/// 剖面折成的整形表：权重非零的格按表序连排，`idx` 把词表下标映射到表下标。
///
/// 为什么折叠：`berry-bootprogress` 的剖面是 21 格（含 KTEST_SELFTEST），生产形
/// 里那一格权重为零，累计表在它前后两项相等；`Shaper::new` 要求累计表严格
/// 递增（`cum[i] < cum[i+1]`），不折叠就整张表被拒收、开机面起不来。progface
/// 报告 §6 的口径也是「生产形 20 格、自检形 21 格」。
#[derive(Clone, Copy, Debug)]
pub struct Table {
    pub cum: [u16; STAGE_COUNT],
    pub hi_ms: [u32; STAGE_COUNT],
    /// 表长（有效前缀）。
    pub n: usize,
    /// 词表下标 → 表下标（[`TABLE_NONE`] = 不进表）。
    pub idx: [u8; STAGE_COUNT],
}

/// 开机面自证行的读数（揭幕收尾时取一次）。
pub struct Proof {
    /// 事件环读到的条数。
    pub seen: u32,
    /// 喂进整形者的条数。
    pub fed: u32,
    /// 丢弃的条数（号不在词表或本形态不进表）。
    pub dropped: u32,
    /// 整形者拒收的事件数（越界或坏真实量——生产形应恒 0）。
    pub rejected: u32,
    /// 首帧时刻（毫秒）。
    pub first_frame_ms: u32,
    /// 桌面首帧到达 guifbd 的时刻（毫秒，同一钟；0 = 没到）。
    pub fin_ms: u32,
    /// 揭幕收尾时刻（毫秒，与首帧同一钟）。
    pub now_ms: u32,
    /// 末笔千分率。
    pub permille: u16,
}

/// 定长行缓冲的写入器（[`proof_line_into`] 用）：装不下报错、不写半截。
struct LineBuf<'a>(&'a mut [u8], usize);

impl core::fmt::Write for LineBuf<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.1 + s.len();
        if end > self.0.len() {
            return Err(core::fmt::Error);
        }
        self.0[self.1..end].copy_from_slice(s.as_bytes());
        self.1 = end;
        Ok(())
    }
}

/// 自证行记时刻的最大阶段号（词表最大 30；再大的号不记时刻，只计数）。
pub const STAGE_ID_MAX: usize = 30;

/// 终态阶段号（`DESKTOP`）。
pub const STAGE_DESKTOP: u32 = 28;

/// 一批事件记录（头 16 字节之后、每条 16 字节）里有没有终态记录。
pub fn records_reach_desktop(buf: &[u8], n: usize) -> bool {
    for i in 0..n {
        let Some(raw) = buf.get(16 + i * 16..16 + (i + 1) * 16) else { break };
        if u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) == STAGE_DESKTOP {
            return true;
        }
    }
    false
}

/// 事件环自证行前缀（同 [`LINE_PROOF`] 的串口纪律）。
pub const LINE_BOOTEV: &str = "bootev:";

/// 事件环自证行拼装（纯函数、零分配）：`bootev: <阶段号>=<毫秒> …`，只列读到过的阶段号
/// （时刻非零），按号升序；写不下整行放弃、返回 0（不写半截）。
pub fn bootev_line_into(last_t_ms: &[u32; STAGE_ID_MAX + 1], out: &mut [u8]) -> usize {
    use core::fmt::Write as _;
    let mut w = LineBuf(out, 0);
    if core::write!(w, "{}", LINE_BOOTEV).is_err() {
        return 0;
    }
    for (id, &t) in last_t_ms.iter().enumerate() {
        if t == 0 {
            continue;
        }
        if core::write!(w, " {}={}", id, t).is_err() {
            return 0;
        }
    }
    if w.1 == LINE_BOOTEV.len() {
        return 0; // 一条都没读到（零频靴或环空）
    }
    w.1
}

/// 揭幕补满的安全帽（毫秒，自桌面首帧到达起算）：到点整形者还没走完也进混合。见
/// [`Splash::fill_over`]。正常靴永不触达——桌面首帧一到就喂终态（[`Splash::begin_reveal`]），
/// 整形者此后的补满窗口至多 [`FINAL_WINDOW_CAP_MS`]，到期强制置满；留 150 毫秒给拍点
/// 抖动。到点说明整形者或拍点坏了，条停在哪就从哪进混合：桌面不能被开机面扣住。
/// 常态下条是在这个帽之前走满的——收尾段与最短可见随形态缩放（`Config::scaled`），
/// 生产形 hvf 桌面首帧到达后 120 到 150 毫秒就满格。
pub const REVEAL_FILL_MAX_MS: u32 = FINAL_WINDOW_CAP_MS + 150;

/// 自证行前缀（契约 §0 串口纪律：小写 kebab、不带 ` ok`、与 `tools/markers.sh` 四表互非子串）。
pub const LINE_PROOF: &str = "bootface: ev=";

/// 自证行拼装（纯函数、零分配——guest 胶水与宿主测试同吃这一口）：
/// `bootface: ev=<读到> fed=<喂进> drop=<丢弃> rej=<拒收> t0=<首帧毫秒> fin=<桌面首帧毫秒> reveal=<收尾毫秒> pm=<千分率>`。
/// 写进 `out`，返回字节数；`out` 装不下返回 0、不写（调用方不打）。
pub fn proof_line_into(p: &Proof, out: &mut [u8]) -> usize {
    use core::fmt::Write as _;
    let mut w = LineBuf(out, 0);
    match core::write!(
        w,
        "{}{} fed={} drop={} rej={} t0={} fin={} reveal={} pm={}",
        LINE_PROOF, p.seen, p.fed, p.dropped, p.rejected, p.first_frame_ms, p.fin_ms, p.now_ms, p.permille
    ) {
        Ok(()) => w.1,
        Err(_) => 0,
    }
}

/// 事件环读请求的头：16 字节（`BOOT_EV_HDR`），前 8 字节是游标（小端），其余零。
/// 纯函数——guest 胶水 `poll_into` 与宿主测试同吃这一口（首版胶水把 u64 游标的
/// 8 字节直接拷进 16 字节的头，整合首靴 guifbd 首启即 panic；guest 胶水不在宿主
/// 测试的编译面里，这类长度错只能在纯面拦）。`buf` 不足一头返回假、不写。
pub fn bootev_request(buf: &mut [u8], cursor: u64) -> bool {
    let mut hdr = [0u8; BOOT_EV_HDR];
    boot_ev_hdr_write(cursor, &mut hdr);
    let Some(dst) = buf.get_mut(..BOOT_EV_HDR) else {
        return false;
    };
    dst.copy_from_slice(&hdr);
    true
}

/// 整形者看得见的那一段的期望时长（毫秒）：`SYS_GUIFBD` 之后到末格的 `hi_ms` 之和。
/// 条要等 guifbd 起来才开始动、到桌面首帧到达为止——剖面总时长里装载器、内核和 vblk
/// 那几段条还没出生，不该算进「条从零走到满至少用多久」里（实测生产形 hvf：剖面总时长一秒，
/// 条能动的窗口不到 0.2 秒；末格只算到桌面首帧到达为止）。
pub fn tail_hi_ms(p: &Profile) -> u64 {
    let from = BootStage::from_id(SYS_GUIFBD).map_or(0, |s| s.index() + 1);
    p.stages[from..].iter().map(|s| u64::from(s.hi_ms)).sum()
}

/// 该形态的整形者配置：`Config::scaled(条看得见的那一段的期望时长)`——条从零走到满至少用
/// `clamp(该段时长 ÷ 2, 200 ms, 2500 ms)`，收尾段与最短可见同比缩；该段不短于 5 秒时与
/// 缺省档逐字段相同。慢机照搬缺省档没问题，快机上缺省档的 400‰/s 等于条永远追不上真值。
pub fn shaper_config(form: BootForm) -> berry_progface::Config {
    berry_progface::Config::scaled(tail_hi_ms(form.profile()))
}

/// 剖面 → 整形表（权重为零的格不进表）。
pub fn build_table(p: &Profile) -> Table {
    let mut t = Table { cum: [0; STAGE_COUNT], hi_ms: [0; STAGE_COUNT], n: 0, idx: [TABLE_NONE; STAGE_COUNT] };
    let cum = p.cumulative();
    for i in 0..STAGE_COUNT {
        if p.stages[i].weight == 0 {
            continue;
        }
        t.idx[i] = t.n as u8;
        t.cum[t.n] = cum[i];
        t.hi_ms[t.n] = p.stages[i].hi_ms;
        t.n += 1;
    }
    t
}

impl Table {
    /// 与 `Shaper::new` 的表门同构：至少两格、累计严格递增、末项恰 1000。
    pub fn is_valid(&self) -> bool {
        if self.n < 2 || self.n > STAGE_COUNT {
            return false;
        }
        if self.cum[self.n - 1] != 1000 {
            return false;
        }
        self.cum[..self.n].windows(2).all(|w| w[0] < w[1])
    }

    /// 词表下标 → 表下标。
    #[inline]
    pub fn map(&self, vocab: usize) -> Option<u8> {
        match self.idx.get(vocab) {
            Some(&i) if i != TABLE_NONE => Some(i),
            _ => None,
        }
    }
}

/// 事件记录（`BootRec.id`）→（表下标，类别）：号等于 DESKTOP 就是 Terminal，
/// 否则 Milestone；号不在词表、或该格在本形态不进表 → `None`（丢弃，调用方计数）。
pub fn table_event(t: &Table, id: u32) -> Option<(u8, EventKind)> {
    let st = BootStage::from_id(id)?;
    let ti = t.map(st.index())?;
    let kind = if st.is_terminal() { EventKind::Terminal } else { EventKind::Milestone };
    Some((ti, kind))
}

// —— 节流与时基 ——

/// 读口节流周期（环顶判定；契约 §2「每 16.7 毫秒读事件环」、设计稿 §2.5
/// 「按距上次读 ≥ 16 毫秒节流，不依赖 deadline」）。
pub const POLL_PERIOD_NS: u64 = 16_000_000;
/// 每拍节拍（16.7 毫秒 = 60 Hz 一帧）。
pub const TICK_PERIOD_NS: u64 = 16_700_000;
/// 每拍门：环被别的原因叫醒时，距上拍不足此值不 tick（留 1.7 毫秒容差——
/// 唤醒总比 deadline 晚，不留容差会因调度抖动跳拍成 33 毫秒）。
pub const TICK_GATE_NS: u64 = 15_000_000;

/// 节流判定：`now − last ≥ period` 即到点（`last == 0` 视为从未 → 到点）。
#[inline]
pub const fn due(last_ns: u64, now_ns: u64, period_ns: u64) -> bool {
    now_ns.saturating_sub(last_ns) >= period_ns
}

/// 纳秒 → u32 毫秒（饱和）。
#[inline]
pub const fn ns_to_ms(ns: u64) -> u32 {
    let ms = ns / 1_000_000;
    if ms > u32::MAX as u64 {
        u32::MAX
    } else {
        ms as u32
    }
}

// —— 揭幕（契约 §8 / 设计稿 §4.3）——

/// α 步数：`k` 从 1 到 [`REVEAL_STEPS`]，第 k 步源占 `k ÷ REVEAL_STEPS`。混合 7 步各占
/// 一个节拍（每步整屏一遍：读源缓冲、合进帧缓冲、上传），末步原样传送在最后一个混合步
/// 画完的同一拍里做——揭幕段约 117 毫秒加一次整幅传送。不取更长：生产形 hvf 上桌面首帧
/// 在开机面起来后不到 0.1 秒就到，揭幕是开机面在屏时长的下限。须是偶数：取整加的半拍
/// （`REVEAL_STEPS ÷ 2`）才是整数。
pub const REVEAL_STEPS: u32 = 8;
/// 每步一个节拍。
pub const REVEAL_BEAT_NS: u64 = TICK_PERIOD_NS;
/// 第一步单步耗时超过此值（tcg 形）就直接一次 blit 完成并应答。
pub const REVEAL_SLOW_STEP_NS: u64 = 40_000_000;
/// 真正做混合的步数：末步（`k = REVEAL_STEPS`）由原样 blit 收尾（与现役提交路径
/// 逐字节同、带缓存 seed 与 7 点抽样），所以混合画的是 `1..REVEAL_STEPS`。
pub const REVEAL_BLEND_PASSES: u32 = REVEAL_STEPS - 1;
const _: () = assert!(REVEAL_STEPS >= 2 && REVEAL_STEPS % 2 == 0);

/// 一步 α 混合的像素式（源当不透明 XRGB）：逐通道
/// `(src × k + dst × (N − k) + N ÷ 2) ÷ N`，`N = REVEAL_STEPS`，即四舍五入到
/// `src × k/N + dst × (N−k)/N`。`k` 夹到 `1..=N`：`k = N` 逐字节等于源（原样拷）；
/// 顶字节沿用目的（显示面忽略 X；与 BerryBoot 第 0 帧的 0xFF 一致）。分子里源与目的
/// 的系数相加恰为 N，所以黑底白源第 k 步与白底黑源第 N−k 步逐位相等。
pub const fn blend_px(dst: u32, src: u32, k: u32) -> u32 {
    let n = REVEAL_STEPS;
    let k = if k < 1 { 1 } else if k > n { n } else { k };
    if k == n {
        return src;
    }
    let ic = n - k;
    const fn chan(dst: u32, src: u32, sh: u32, k: u32, ic: u32) -> u32 {
        let d = (dst >> sh) & 0xFF;
        let s = (src >> sh) & 0xFF;
        (s * k + d * ic + REVEAL_STEPS / 2) / REVEAL_STEPS
    }
    (dst & 0xFF00_0000) | (chan(dst, src, 16, k, ic) << 16) | (chan(dst, src, 8, k, ic) << 8) | chan(dst, src, 0, k, ic)
}

/// 第一步是否「太慢」（tcg 形硬切判据）。
#[inline]
pub const fn first_step_slow(elapsed_ns: u64) -> bool {
    elapsed_ns > REVEAL_SLOW_STEP_NS
}

/// 补满加混合的最长揭幕延迟（毫秒）：算法的补满窗口封顶 650 加 7 个节拍 × 16.7
/// = 116.9（末步原样传送不占节拍），合计 766.9、截到毫秒 766；最短可见的余量另算（慢形 700 毫秒自首帧起，
/// 快形与扫程同比）。
pub const fn reveal_max_delay_ms() -> u32 {
    // 微秒精度算（16.7 毫秒按毫秒整除会少 10 毫秒），最后截到毫秒：650 + 116.9 → 766。
    let us = FINAL_WINDOW_CAP_MS as u64 * 1000 + REVEAL_BLEND_PASSES as u64 * (REVEAL_BEAT_NS / 1000);
    (us / 1000) as u32
}

/// 揭幕阶段。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    /// 补满：每拍 tick 并重画条，直到整形者 Done 且最短可见已满。
    Fill,
    /// 混合：按节拍对提交矩形做 α 混合（步 1..REVEAL_STEPS），末步原样 blit。
    Blend,
    /// 已完成（或硬切）。
    Done,
}

/// 一拍要做什么。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    /// 补满拍：tick 整形者并重画条。
    TickFill,
    /// 画第 k 步混合（k = 1..REVEAL_STEPS）。
    Blend(u32),
    /// 本拍无事（等节拍）。
    Wait,
}

/// 揭幕状态机（纯步进；画与提交归调用方）。
#[derive(Clone, Copy, Debug)]
pub struct Reveal {
    pub phase: Phase,
    /// 下一步的步号（Blend 态）。
    pub step: u32,
    /// 下一步最早开始的时刻（纳秒）。
    pub next_ns: u64,
}

impl Reveal {
    pub fn new(now_ns: u64) -> Reveal {
        Reveal { phase: Phase::Fill, step: 0, next_ns: now_ns }
    }

    /// 补满拍结束：整形者 Done 且已到最短可见时刻 → 进混合（步 1 立即开始）。
    pub fn fill_done(&mut self, now_ns: u64) {
        self.phase = Phase::Blend;
        self.step = 1;
        self.next_ns = now_ns;
    }

    /// 一步混合画完。`step_t0_ns` = 本步开画时刻、`elapsed_ns` = 本步耗时。
    /// 返回 true = 揭幕完成（第一步超 40 毫秒硬切，或混合步走完），调用方做
    /// 末步原样 blit 并应答；false = 排下一步（一个 16.7 毫秒节拍后）。
    pub fn step_done(&mut self, step_t0_ns: u64, elapsed_ns: u64) -> bool {
        if (self.step == 1 && first_step_slow(elapsed_ns)) || self.step >= REVEAL_BLEND_PASSES {
            self.phase = Phase::Done;
            return true;
        }
        self.step += 1;
        self.next_ns = step_t0_ns.saturating_add(REVEAL_BEAT_NS);
        false
    }

    /// 混合态本拍该不该画（到点才画；调用方按返回的步号画）。
    pub fn blend_due(&self, now_ns: u64) -> Option<u32> {
        if self.phase == Phase::Blend && now_ns >= self.next_ns {
            Some(self.step)
        } else {
            None
        }
    }
}

// ================================================================================================
// guest 胶水（musl 侧）：splash 开机面
// ================================================================================================

#[cfg(target_os = "linux")]
mod glue {
    use super::*;
    use alloc::boxed::Box;
    use alloc::vec;
    use berry_bootprogress::{Layout, Renderer};
    use berry_guiproto as gp;
    use berry_progface::{Event, Shaper, State};
    use berry_sys::{berry_boot_event, berry_telemetry_bootev_follow, boot_rec_read, BootRec, BOOT_EV_CAP, BOOT_EV_REC};

    /// 接管完成时投递的阶段号（SYS_GUIFBD = 21，契约 §6.1）。
    pub const STAGE_SYS_GUIFBD: u32 = 21;
    /// 词表号：LOADER_FRAME0（首帧时刻的来源）。
    pub const STAGE_LOADER_FRAME0: u32 = 2;

    /// 一次 tick 产出的脏矩形（≤ 2 块：条区间、字模区）。
    #[derive(Clone, Copy, Debug)]
    pub struct DirtyRects {
        pub rects: [gp::Rect; 2],
        pub n: usize,
    }

    /// splash 开机面（guest 侧状态体；`Box::leak` 常驻，分配次序在 band_cache 之后）。
    pub struct Splash {
        table: &'static Table,
        shaper: Shaper<'static>,
        rend: Renderer,
        buf: &'static mut [u8],
        cursor: u64,
        last_poll_ns: u64,
        last_tick_ns: u64,
        bar_w: u32,
        bar_h: u32,
        /// 事件记账：读到的 / 喂进整形者的 / 丢弃的（号不在词表或本形态不进表）。
        pub events_seen: u32,
        pub events_fed: u32,
        pub events_dropped: u32,
        /// 揭幕中（首个 SysFace 全帧 SUBMIT 到达后）：常规 tick 让位给揭幕状态机。
        revealing: bool,
        /// 揭幕之后关闭（G5）。
        closed: bool,
        /// 首帧时刻（毫秒；[`Splash::new`] 的 `first_frame_ms`）——自证行用。
        first_frame_ms: u32,
        /// 每个阶段号最近一条记录的时刻（毫秒，下标即阶段号；0 = 没读到过）——事件环自证行用。
        last_t_ms: [u32; STAGE_ID_MAX + 1],
        /// 桌面首帧（启动器首个 SysFace 全帧 SUBMIT）到达 guifbd 的时刻（毫秒；0 = 还没到）。
        first_desktop_ms: u32,
    }

    impl Splash {
        /// 起面：形态桶 → 剖面折表（`Box::leak`）→ 首次读事件环取 LOADER_FRAME0
        /// 的时刻当 `first_frame_ms`（没有就取现在）→ `Shaper::new` → 绘制器
        /// （`logo_drawn` 置走 `restore(…, 0)`——BerryBoot 第 0 帧的胶囊是空的、
        /// 停笔值恒 0；没置走 `new`，之后由 [`Self::paint_frame0`] 自合成）。
        /// 任一环不成立 → `None`（不起面、照今天的行为走；调用方计入自证）。
        pub fn new(form: BootForm, w: usize, h: usize, stride_px: usize, logo_drawn: bool, now_ns: u64) -> Option<Splash> {
            let table: &'static Table = Box::leak(Box::new(build_table(form.profile())));
            if !table.is_valid() {
                return None;
            }
            let buf: &'static mut [u8] = Box::leak(vec![0u8; BOOT_EV_CAP].into_boxed_slice());
            let mut cursor = 0u64;
            let n = poll_into(buf, &mut cursor);
            // 首帧时刻：事件环里 LOADER_FRAME0 那条；没有就取 guifbd 首拍。
            let mut first_frame_ms = ns_to_ms(now_ns);
            for i in 0..n {
                let raw: [u8; 16] = buf[16 + i * 16..16 + (i + 1) * 16].try_into().ok()?;
                if boot_rec_read(&raw).id == STAGE_LOADER_FRAME0 {
                    first_frame_ms = ns_to_ms(boot_rec_read(&raw).t_ns);
                }
            }
            let shaper = Shaper::new(&table.cum[..table.n], &table.hi_ms[..table.n], shaper_config(form), first_frame_ms)?;
            let rend = if logo_drawn {
                Renderer::restore(Layout::for_screen(w, h)?, stride_px, 0)?
            } else {
                Renderer::new(w, h, stride_px)?
            };
            let mut sp = Splash {
                table,
                shaper,
                rend,
                buf,
                cursor,
                last_poll_ns: now_ns,
                last_tick_ns: 0,
                bar_w: 0,
                bar_h: 0,
                events_seen: 0,
                events_fed: 0,
                events_dropped: 0,
                revealing: false,
                closed: false,
                first_frame_ms,
                last_t_ms: [0; STAGE_ID_MAX + 1],
                first_desktop_ms: 0,
            };
            let l = sp.rend.layout();
            sp.bar_w = l.bar_w as u32;
            sp.bar_h = l.bar_h as u32;
            // 首次读到的记录按序喂整形者（装载器五条转录 + 内核里程碑）。
            for i in 0..n {
                let raw: [u8; 16] = sp.buf[16 + i * 16..16 + (i + 1) * 16].try_into().ok()?;
                sp.feed_rec(&boot_rec_read(&raw));
            }
            Some(sp)
        }

        /// `logo_drawn` 没置时自合成第 0 帧（黑底、wordmark、空胶囊、0%）写进
        /// 缓冲；返回整屏矩形。`logo_drawn` 置时不画（缓冲里就是 BerryBoot 的
        /// 第 0 帧），返回 `None`。
        pub fn paint_frame0(&mut self, fb: &mut [u8]) -> Option<gp::Rect> {
            if self.rend.is_ready() {
                return None;
            }
            Some(gp_rect_of(self.rend.initialize(fb)))
        }

        fn feed_rec(&mut self, r: &BootRec) {
            self.events_seen += 1;
            if let Some(slot) = self.last_t_ms.get_mut(r.id as usize) {
                *slot = ns_to_ms(r.t_ns);
            }
            match table_event(self.table, r.id) {
                Some((stage, kind)) => {
                    self.shaper.on_event(Event { t_ms: ns_to_ms(r.t_ns), kind, stage, done: 0, total: 0 });
                    self.events_fed += 1;
                }
                None => self.events_dropped += 1,
            }
        }

        /// 读事件环（环顶节流 16 毫秒）：每条记录 `BootStage::from_id` 查表取
        /// 下标喂 `Shaper::on_event`。关闭后不读。读口出错只计数不画。
        pub fn poll(&mut self, now_ns: u64) {
            if self.closed || !due(self.last_poll_ns, now_ns, POLL_PERIOD_NS) {
                return;
            }
            self.last_poll_ns = now_ns;
            let mut cursor = self.cursor;
            let n = poll_into(self.buf, &mut cursor);
            self.cursor = cursor;
            for i in 0..n {
                let raw: [u8; 16] = match self.buf[16 + i * 16..16 + (i + 1) * 16].try_into() {
                    Ok(a) => a,
                    Err(_) => break,
                };
                let r = boot_rec_read(&raw);
                self.feed_rec(&r);
            }
        }

        /// 每拍：`Shaper::tick` 出一帧；像素右端变了就 `Renderer::update`，返回
        /// 两块脏矩形（条区间、字模区；百分比没变不出字模区）。不足节拍门
        /// （[`TICK_GATE_NS`]）、已关闭或揭幕中由揭幕状态机驱动 → `None`。
        pub fn tick(&mut self, now_ns: u64, fb: &mut [u8]) -> Option<DirtyRects> {
            if self.closed || self.revealing || !due(self.last_tick_ns, now_ns, TICK_GATE_NS) {
                return None;
            }
            self.last_tick_ns = now_ns;
            Some(self.tick_now(now_ns, fb))
        }

        /// 揭幕状态机的补满拍专用：不受「揭幕中让位」门、仍守节拍门。
        pub fn tick_reveal(&mut self, now_ns: u64, fb: &mut [u8]) -> Option<DirtyRects> {
            if self.closed || !due(self.last_tick_ns, now_ns, TICK_GATE_NS) {
                return None;
            }
            self.last_tick_ns = now_ns;
            Some(self.tick_now(now_ns, fb))
        }

        fn tick_now(&mut self, now_ns: u64, fb: &mut [u8]) -> DirtyRects {
            let f = self.shaper.tick(ns_to_ms(now_ns), self.bar_w, self.bar_h);
            let mut out = DirtyRects { rects: [zero_rect(); 2], n: 0 };
            let d = match self.rend.update(fb, (f.disp >> 8) as u16) {
                Some(d) => d,
                None => return out,
            };
            if let Some(r) = d.bar {
                out.rects[out.n] = gp_rect_of(r);
                out.n += 1;
            }
            if let Some(r) = d.pct {
                out.rects[out.n] = gp_rect_of(r);
                out.n += 1;
            }
            out
        }

        /// 下次该醒的时刻（服务环 deadline 臂）：距上拍一个节拍。
        pub fn next_tick_ns(&self) -> u64 {
            self.last_tick_ns.saturating_add(TICK_PERIOD_NS)
        }

        /// 首个 SysFace 全帧 SUBMIT 到达：若还没收到终态事件就先喂一条 Terminal
        /// （DESKTOP 的表下标），之后常规 tick 让位给揭幕状态机。
        pub fn begin_reveal(&mut self, now_ns: u64) {
            if self.closed {
                return;
            }
            self.revealing = true;
            self.first_desktop_ms = ns_to_ms(now_ns);
            if self.shaper.state() == State::Running {
                let last = self.table.n as u8 - 1;
                self.shaper.on_event(Event {
                    t_ms: ns_to_ms(now_ns),
                    kind: EventKind::Terminal,
                    stage: last,
                    done: 0,
                    total: 0,
                });
            }
        }

        pub fn shaper_state(&self) -> State {
            self.shaper.state()
        }

        /// 最短可见时刻（毫秒；Done 前 `None`）。
        pub fn reveal_at_ms(&self) -> Option<u32> {
            self.shaper.reveal_at()
        }

        /// 自证用：绕过关闭门与读节流再读一次环（只记账与喂整形者，不画）——揭幕收尾
        /// 这一刻 DESKTOP 终态记录多半还在 16 毫秒读节流里。
        pub fn poll_proof(&mut self, now_ns: u64) {
            let mut cursor = self.cursor;
            let n = poll_into(self.buf, &mut cursor);
            self.cursor = cursor;
            self.last_poll_ns = now_ns;
            for i in 0..n {
                let raw: [u8; 16] = self.buf[16 + i * 16..16 + (i + 1) * 16].try_into().ok().unwrap_or([0; 16]);
                let r = boot_rec_read(&raw);
                if raw != [0u8; 16] {
                    self.feed_rec(&r);
                }
            }
        }

        /// 桌面首帧到达时刻（毫秒；0 = 还没到）。
        pub fn first_desktop_ms(&self) -> u32 {
            self.first_desktop_ms
        }

        /// 揭幕补满是否已到安全帽：桌面首帧到达起已过 [`REVEAL_FILL_MAX_MS`]（正常靴整形者
        /// 早已 Done）。到点条停在哪就从哪进混合，不置满——桌面已就绪时条猛跳到满比停在
        /// 中途淡掉更显眼，也不更真。
        pub fn fill_over(&self, now_ns: u64) -> bool {
            self.first_desktop_ms != 0 && ns_to_ms(now_ns) >= self.first_desktop_ms.saturating_add(REVEAL_FILL_MAX_MS)
        }

        /// 每个阶段号最近一条记录的时刻（自证行用）。
        pub fn last_t_ms(&self) -> &[u32; STAGE_ID_MAX + 1] {
            &self.last_t_ms
        }

        /// 自证读数（揭幕收尾时打一行；见 [`Proof`]）。
        pub fn proof(&self, now_ns: u64) -> super::Proof {
            Proof {
                seen: self.events_seen,
                fed: self.events_fed,
                dropped: self.events_dropped,
                rejected: self.shaper.rejected(),
                first_frame_ms: self.first_frame_ms,
                fin_ms: self.first_desktop_ms,
                now_ms: ns_to_ms(now_ns),
                permille: self.rend.permille(),
            }
        }

        /// 揭幕之后关闭（G5）：不再读环、不再 tick。
        pub fn close(&mut self) {
            self.closed = true;
        }

        pub fn is_closed(&self) -> bool {
            self.closed
        }

        /// 揭幕中（首个 SysFace 全帧 SUBMIT 已到；常规 tick 让位给揭幕状态机）。
        pub fn is_revealing(&self) -> bool {
            self.revealing
        }

        /// 当前显示千分率（诊断用）。
        pub fn permille(&self) -> u16 {
            self.rend.permille()
        }
    }

    fn zero_rect() -> gp::Rect {
        gp::Rect { x: 0, y: 0, w: 0, h: 0 }
    }

    /// 读一次事件环到 `buf`（头 16 字节游标 + 记录），回填 `cursor`；返回条数
    /// （出错 = 0，游标不动）。
    fn poll_into(buf: &mut [u8], cursor: &mut u64) -> usize {
        if !bootev_request(buf, *cursor) {
            return 0;
        }
        let s = berry_telemetry_bootev_follow(buf.as_mut_ptr(), buf.len());
        if s < 0 {
            return 0;
        }
        let hdr: &[u8; 16] = buf[..16].try_into().unwrap_or(&[0u8; 16]);
        *cursor = boot_ev_hdr_read(hdr);
        let n = s as usize;
        let cap = (buf.len() - 16) / 16;
        n.min(cap)
    }

    /// 开机是否已经到过桌面（事件环里有终态记录）。监督重启拉起的 guifbd 据此不起任何
    /// 开机面：那一刻帧缓冲里是活桌面，重放整条环起 splash 等于把进度条画到桌面上。
    /// 每批读 8 条（栈上 144 字节），读口出错或游标不前进按「没到过」处理。
    pub fn boot_over() -> bool {
        let mut buf = [0u8; BOOT_EV_HDR + 8 * BOOT_EV_REC];
        let mut cursor = 0u64;
        loop {
            if !bootev_request(&mut buf, cursor) {
                return false;
            }
            let s = berry_telemetry_bootev_follow(buf.as_mut_ptr(), buf.len());
            if s <= 0 {
                return false;
            }
            if records_reach_desktop(&buf, (s as usize).min(8)) {
                return true;
            }
            let hdr: &[u8; BOOT_EV_HDR] = buf[..BOOT_EV_HDR].try_into().unwrap_or(&[0; BOOT_EV_HDR]);
            let next = boot_ev_hdr_read(hdr);
            if next <= cursor {
                return false;
            }
            cursor = next;
        }
    }

    /// 接管完成后投递 `SYS_GUIFBD`（号 21）：角色由 svcmgr 在拉起 guifbd 时
    /// 授予；返回非零就忽略（旧 svcmgr / 旧内核 → -EACCES / -ENOSYS，不计不画）。
    pub fn post_sys_guifbd() {
        let _ = berry_boot_event(0, STAGE_SYS_GUIFBD, 0);
    }
}

#[cfg(target_os = "linux")]
pub use glue::{boot_over, post_sys_guifbd, DirtyRects, Splash, STAGE_SYS_GUIFBD};

/// `berry_bootprogress::Rect`（usize 域）→ wire `gp::Rect`（u32 域；越 u32 夹零）。
#[cfg(target_os = "linux")]
pub(crate) fn gp_rect_of(r: berry_bootprogress::Rect) -> berry_guiproto::Rect {
    let f = |v: usize| u32::try_from(v).unwrap_or(0);
    berry_guiproto::Rect { x: f(r.x), y: f(r.y), w: f(r.w), h: f(r.h) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_bootprogress::stage::{KERNEL_ROOTFS, KERNEL_SCHED, LOADER_FRAME0, SYS_GUIFBD};
    use berry_bootprogress::{DEFAULT_PROFILES, BootForm, DESKTOP, KTEST_SELFTEST};
    use berry_progface::{Config, Event, Shaper, State, FINAL_WINDOW_CAP_MS};

    /// 旧内核 72 字节页：第 10 到 12 域读零 → page_new 假、生产形旗假（FBW 照
    /// 跑）、logo_drawn 假、不起任何开机面；第 6 域布尔仍按非零当 gui。
    #[test]
    fn old_page_degrades_to_todays_behavior() {
        let mut page = [0u8; 72];
        page[0..8].copy_from_slice(&0x9000_0000u64.to_le_bytes());
        page[8..16].copy_from_slice(&1088u64.to_le_bytes());
        page[16..24].copy_from_slice(&1920u64.to_le_bytes());
        page[24..32].copy_from_slice(&4352u64.to_le_bytes());
        page[32..40].copy_from_slice(&1u64.to_le_bytes());
        page[40..48].copy_from_slice(&1u64.to_le_bytes());
        let f = FbInfo::parse(&page);
        assert_eq!((f.w, f.h, f.stride, f.fmt), (1088, 1920, 4352, 1));
        assert!(f.gui());
        assert!(!f.page_new);
        assert!(!f.prod_form);
        assert!(!f.logo_drawn);
        assert_eq!(f.face, Face::Splash);
        assert!(f.wants_fbw());
        assert!(!f.face_wanted() && !f.splash_wanted() && !f.verbose_wanted());
        assert_eq!(f.loader_log_len, 0);
        assert_eq!(f.loader_log(&page), b"");
        // 更短的页（半页）也只按缺域读零，不 panic。
        let f2 = FbInfo::parse(&page[..40]);
        assert_eq!(f2.w, 1088);
        assert_eq!(f2.gui_mode, 0);
    }

    /// 新格式页：第 10 到 13 域与页内装载器日志逐域对上；形态桶随生产形旗与
    /// 加速键分三桶。
    #[test]
    fn new_page_fields_and_form_buckets() {
        // 页由 hofface 的写口拼（内核写 fbinfo 页用的就是 `wr64`、`flags_pack`、
        // `truth_pack`、`logo_rect_pack`）——读口对写口做线上对拍，下标错位在这里就红
        // （首版读口把新四域整体错后一格，宿主测试的拼页帮手带着同一个错所以全绿）。
        let mut page = [0u8; bi::PAGE];
        bi::wr64(&mut page, bi::OFF_FB_PA, 0x46e6_d000);
        bi::wr64(&mut page, bi::OFF_W, 1088);
        bi::wr64(&mut page, bi::OFF_H, 1920);
        bi::wr64(&mut page, bi::OFF_STRIDE, 4352);
        bi::wr64(&mut page, bi::OFF_FMT, 1);
        bi::wr64(&mut page, bi::OFF_GUI_MODE, bi::GUI_VERBOSE);
        bi::wr64(&mut page, bi::OFF_HZ, 60);
        bi::wr64(&mut page, bi::OFF_PANEL_D7, 0x11);
        bi::wr64(&mut page, bi::OFF_PANEL_D8, 0x22);
        let flags = bi::flags_pack(berry_hofface::BOOT_FACE_VERBOSE, true, true, true) | FLAG_HW_ACCEL;
        bi::wr64(&mut page, bi::OFF_FLAGS, flags);
        // 邻域放一个一眼可认的值：读口若错位，旗里就会混进 440‰ 与阶段号。
        bi::wr64(&mut page, bi::OFF_KERNEL_TRUTH, bi::truth_pack(440, 13, true));
        bi::wr64(&mut page, bi::OFF_LOADER_LOG_LEN, 12);
        bi::wr64(&mut page, bi::OFF_LOGO_RECT, bi::logo_rect_pack([306, 672, 475, 115]));
        page[bi::OFF_LOADER_LOG..bi::OFF_LOADER_LOG + 12].copy_from_slice(b"fw: ok\nBERRY");
        let f = FbInfo::parse(&page);
        assert!(f.page_new);
        assert_eq!(f.flags, flags, "旗域逐位等于写口给的值（不错位、不串邻域）");
        assert_eq!((f.fb_pa, f.w, f.h, f.stride, f.fmt), (0x46e6_d000, 1088, 1920, 4352, 1));
        assert_eq!(f.face, Face::Verbose);
        assert!(f.prod_form && f.logo_drawn && f.blt_only && f.hw_accel);
        assert!(!f.wants_fbw());
        assert!(f.face_wanted() && f.verbose_wanted() && !f.splash_wanted());
        assert_eq!((f.kernel_permille, f.kernel_stage, f.kernel_bar_drawn), (440, 13, true));
        assert_eq!(f.logo_rect, [306, 672, 475, 115]);
        assert_eq!(f.hz, 60);
        assert_eq!((f.panel_d7, f.panel_d8), (0x11, 0x22));
        assert_eq!(f.loader_log(&page), b"fw: ok\nBERRY");
        assert!(f.frame0_in_buffer(), "生产形 ∧ logo_drawn → 第 0 帧在缓冲");
        // FBW 跑过的形（生产形旗假）即使 logo_drawn 置也不信：缓冲已被 FBW 清掉。
        let mut k = f;
        k.prod_form = false;
        assert!(k.wants_fbw() && !k.frame0_in_buffer());
        let mut o = f;
        o.logo_drawn = false;
        assert!(!o.frame0_in_buffer(), "logo_drawn 没置 → 自合成");
        // 三桶：生产形 + 加速 → prod-hvf；生产形无加速 → prod-tcg；非生产形 → ktest-hvf。
        assert_eq!(f.form(), BootForm::ProdHvf);
        let mut g = f;
        g.hw_accel = false;
        assert_eq!(g.form(), BootForm::ProdTcg);
        g.prod_form = false;
        assert_eq!(g.form(), BootForm::KtestHvf);
        // headless：page_new 真也不起面；face 原值 3 及以上按 splash。
        let mut hpage = page;
        bi::wr64(&mut hpage, bi::OFF_FLAGS, bi::flags_pack(berry_hofface::BOOT_FACE_HEADLESS, true, false, false));
        let h = FbInfo::parse(&hpage);
        assert_eq!(h.face, Face::Headless);
        assert!(!h.face_wanted());
        bi::wr64(&mut hpage, bi::OFF_FLAGS, bi::flags_pack(3, true, false, false));
        assert_eq!(Face::from_raw(3), Face::Splash);
        assert!(FbInfo::parse(&hpage).splash_wanted());
    }

    /// 装载器日志长度按帽 2048 与页长夹取；只有第 12 域非零也算新格式页；旧
    /// 内核 72 字节页三域全读零 → 旧格式。
    #[test]
    fn loader_log_len_is_clamped() {
        let mut page = [0u8; bi::PAGE];
        bi::wr64(&mut page, bi::OFF_FLAGS, bi::FLAG_PROD_FORM);
        bi::wr64(&mut page, bi::OFF_LOADER_LOG_LEN, 5000);
        let f = FbInfo::parse(&page);
        assert_eq!(f.loader_log_len, bi::LOADER_LOG_CAP);
        assert_eq!(f.loader_log(&page).len(), bi::LOADER_LOG_CAP);
        // 只有第 12 域非零：新格式（日志在、旗全零）。
        let mut p2 = [0u8; bi::PAGE];
        bi::wr64(&mut p2, bi::OFF_LOADER_LOG_LEN, 100);
        let f2 = FbInfo::parse(&p2);
        assert!(f2.page_new);
        assert_eq!(f2.loader_log(&p2).len(), 100);
        // 旧内核 72 字节页：缺域读零 → 旧格式、无日志、FBW 照跑。
        let small = [7u8; 72];
        let s = FbInfo::parse(&small);
        assert!(!s.page_new);
        assert_eq!(s.loader_log_len, 0);
        assert_eq!(s.loader_log(&small), b"");
        assert!(s.wants_fbw() && !s.face_wanted());
    }

    /// 三张缺省剖面折表：生产形 20 格（KTEST_SELFTEST 权重零不进表）、自检形
    /// 21 格；折后的表 `Shaper::new` 接受；不折的生产形表被 `Shaper::new` 拒收
    /// （这正是折叠的理由）。
    #[test]
    fn table_folds_zero_weight_stages_and_shaper_accepts() {
        for p in DEFAULT_PROFILES.iter() {
            let t = build_table(p);
            assert!(t.is_valid(), "{}", p.name);
            assert_eq!(t.n, if p.ktest { 21 } else { 20 }, "{}", p.name);
            assert!(Shaper::new(&t.cum[..t.n], &t.hi_ms[..t.n], Config::default(), 0).is_some(), "{}", p.name);
            assert_eq!(t.cum[t.n - 1], 1000);
            // 折叠保序：表下标随词表下标单调不减。
            let mapped: Vec<u8> = (0..STAGE_COUNT).filter_map(|i| t.map(i)).collect();
            assert!(mapped.windows(2).all(|w| w[0] + 1 == w[1]), "{}", p.name);
            if !p.ktest {
                assert_eq!(t.map(BootStage::from_id(KTEST_SELFTEST).unwrap().index()), None, "{}", p.name);
                assert!(Shaper::new(&p.cumulative(), &hi_of(p), Config::default(), 0).is_none(), "不折的生产形表应被拒收");
            } else {
                assert_eq!(t.map(BootStage::from_id(KTEST_SELFTEST).unwrap().index()), Some(9));
            }
        }
        // 自检形权重非零但零上界：表照收（hi_ms = 0 = 无资料，整形者自己处理）。
        let mut p = DEFAULT_PROFILES[0];
        p.stages[0].hi_ms = 0;
        assert_eq!(build_table(&p).hi_ms[0], 0);
    }

    /// 自证行：前缀固定、七个读数按序；样例行与 `tools/markers.sh` 四张标记表互为非子串
    /// （读表失败跳过对拍——表在仓根 `tools/` 下，按 `CARGO_MANIFEST_DIR` 相对定位）。
    #[test]
    fn proof_line_shape_and_marker_disjointness() {
        let mut buf = [0u8; 128];
        let n = proof_line_into(&Proof { seen: 17, fed: 16, dropped: 1, rejected: 0, first_frame_ms: 440, fin_ms: 1500, now_ms: 1900, permille: 1000 }, &mut buf);
        let l = core::str::from_utf8(&buf[..n]).unwrap().to_string();
        assert_eq!(l, "bootface: ev=17 fed=16 drop=1 rej=0 t0=440 fin=1500 reveal=1900 pm=1000");
        assert!(l.starts_with(LINE_PROOF));
        assert!(!l.contains(" ok"), "自证行不带 ` ok`");
        // 极值形也装得下、互非子串。
        let mut variants = Vec::new();
        for v in [
            Proof { seen: u32::MAX, fed: u32::MAX, dropped: u32::MAX, rejected: u32::MAX, first_frame_ms: u32::MAX, fin_ms: u32::MAX, now_ms: u32::MAX, permille: 1000 },
            Proof { seen: 0, fed: 0, dropped: 0, rejected: 0, first_frame_ms: 0, fin_ms: 0, now_ms: 0, permille: 0 },
        ] {
            let n = proof_line_into(&v, &mut buf);
            assert!(n > 0);
            variants.push(core::str::from_utf8(&buf[..n]).unwrap().to_string());
        }
        // 缓冲装不下：返回 0、一个字节不写。
        let mut tiny = [0xEEu8; 8];
        assert_eq!(proof_line_into(&Proof { seen: 1, fed: 1, dropped: 0, rejected: 0, first_frame_ms: 1, fin_ms: 1, now_ms: 1, permille: 1 }, &mut tiny), 0);
        assert!(tiny.iter().all(|&b| b == 0xEE));
        let ms = markers();
        for v in &variants {
            for m in &ms {
                assert!(!v.contains(m.as_str()), "'{m}' 是自证行的子串：{v}");
                assert!(!m.contains(v.as_str()), "自证行是 '{m}' 的子串：{v}");
            }
        }
    }

    /// 事件环自证行：前缀、只列读到过的阶段号、按号升序、`号=毫秒`；一条都没读到返回 0；
    /// 与标记五表互非子串；缓冲装不下返回 0。
    #[test]
    fn bootev_line_lists_seen_stages_in_id_order() {
        let mut last = [0u32; STAGE_ID_MAX + 1];
        let mut buf = [0u8; 256];
        assert_eq!(bootev_line_into(&last, &mut buf), 0, "全零 = 没读到过");
        last[1] = 430;
        last[10] = 431;
        last[28] = 1660;
        last[27] = 989;
        let n = bootev_line_into(&last, &mut buf);
        assert_eq!(core::str::from_utf8(&buf[..n]).unwrap(), "bootev: 1=430 10=431 27=989 28=1660");
        // 全 31 项、极值：每项至多 15 字节，共不到 512 字节——调用方的缓冲按 512 给。
        // （慢靴的时刻到六位十进制，256 字节装不下整行。）
        let full = [u32::MAX; STAGE_ID_MAX + 1];
        let mut buf = [0u8; 512];
        let n = bootev_line_into(&full, &mut buf);
        let l = core::str::from_utf8(&buf[..n]).unwrap();
        assert!(l.starts_with("bootev: 0=4294967295 1=") && l.ends_with(" 30=4294967295"), "{l}");
        assert!(!l.contains(" ok"));
        let mut tiny = [0xEEu8; 12];
        assert_eq!(bootev_line_into(&full, &mut tiny), 0);
        for m in markers() {
            assert!(!l.contains(m.as_str()) && !m.contains(LINE_BOOTEV), "与标记 {m} 撞子串");
        }
    }

    /// 五张标记表的字面量从 `tools/markers.sh` 现读（单源），不手抄——解析法同 BerryBoot
    /// 的 `frame0.rs` 宿主测试：引号串就是元素，引号之间的碎片只有空白与续行符。
    fn markers() -> Vec<String> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../tools/markers.sh");
        let src = std::fs::read_to_string(path).expect("读 tools/markers.sh");
        let mut out = Vec::new();
        for name in ["MARKERS", "ROOTFS_MARKERS", "RX_MARKERS", "ECO_MARKERS", "ARM_MARKERS"] {
            let start = src.find(&format!("{name}=(")).expect(name);
            let rest = &src[start + name.len() + 2..];
            let end = rest.find(')').expect(name);
            for part in rest[..end].split('"') {
                let p = part.trim();
                if p.is_empty() || p == "\\" || p.chars().all(|c| c == '\\' || c.is_whitespace()) {
                    continue;
                }
                out.push(p.to_string());
            }
        }
        out
    }

    /// 终态判定：一批记录里只有恰是 `DESKTOP`（28）的那条算；批长只看前 n 条。
    #[test]
    fn records_reach_desktop_sees_only_the_terminal_stage() {
        let mut buf = [0u8; 16 + 3 * 16];
        for (i, id) in [20u32, 27, 28].into_iter().enumerate() {
            buf[16 + i * 16..16 + i * 16 + 4].copy_from_slice(&id.to_le_bytes());
        }
        assert!(!records_reach_desktop(&buf, 0));
        assert!(!records_reach_desktop(&buf, 1));
        assert!(!records_reach_desktop(&buf, 2));
        assert!(records_reach_desktop(&buf, 3));
        assert!(records_reach_desktop(&buf, 9), "批长超出缓冲只看装得下的");
        assert!(!records_reach_desktop(&[0u8; 20], 4));
    }

    /// 事件环读请求头：恰 16 字节、前 8 字节是游标的小端、其余零、不碰头之后的字节；
    /// 缓冲不足一头返回假且不写。内核侧 `boot_ev_hdr_read` 读回同一个游标。
    #[test]
    fn bootev_request_header_is_sixteen_bytes_with_the_cursor_first() {
        let mut buf = [0xEEu8; 64];
        assert!(bootev_request(&mut buf, 0x0102_0304_0506_0708));
        assert_eq!(buf[..16], [
            0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, 0, 0, 0, 0, 0, 0, 0, 0,
        ]);
        assert!(buf[16..].iter().all(|&b| b == 0xEE), "头之后的字节不动");
        let hdr: [u8; BOOT_EV_HDR] = buf[..BOOT_EV_HDR].try_into().unwrap();
        assert_eq!(boot_ev_hdr_read(&hdr), 0x0102_0304_0506_0708);
        assert_eq!(BOOT_EV_HDR, 16, "头的长度与 telface 同值");
        let mut small = [0xEEu8; 15];
        assert!(!bootev_request(&mut small, 7));
        assert!(small.iter().all(|&b| b == 0xEE), "缓冲不足一头时不写");
    }

    /// 实整合靴的回归样本：只有第 11 域（内核真值 440‰、阶段 15）非零、旗域为零——
    /// 旗域必须读零（旧读口会把它读成 0xF01B8 并误判成 splash 加生产形）。
    #[test]
    fn truth_domain_is_not_mistaken_for_flags() {
        let mut page = [0u8; bi::PAGE];
        bi::wr64(&mut page, bi::OFF_GUI_MODE, bi::GUI_VERBOSE);
        bi::wr64(&mut page, bi::OFF_KERNEL_TRUTH, bi::truth_pack(440, 15, false));
        let f = FbInfo::parse(&page);
        assert_eq!(f.flags, 0);
        assert_eq!((f.kernel_permille, f.kernel_stage), (440, 15));
        assert!(!f.prod_form && !f.logo_drawn && !f.hw_accel);
        assert!(f.page_new, "真值域非零即新格式页");
    }

    /// 条看得见的那一段：`SYS_GUIFBD` 之后各格 `hi_ms` 之和（含末格）。
    #[test]
    fn visible_tail_sums_stages_after_guifbd() {
        let from = BootStage::from_id(SYS_GUIFBD).unwrap().index() + 1;
        for p in DEFAULT_PROFILES {
            let manual: u64 = p.stages[from..].iter().map(|s| u64::from(s.hi_ms)).sum();
            assert_eq!(tail_hi_ms(&p), manual, "{}", p.name);
            assert!(tail_hi_ms(&p) < p.total_hi_ms(), "{}：不含 guifbd 之前的格", p.name);
        }
    }

    /// 整形者配置按「条看得见的那一段」缩放：等于 `Config::scaled(该段时长)`；自检形（该段不短于
    /// 5 秒）与缺省档逐字段相同；两个生产形都比缺省档快，收尾段同比缩短；缩放后的配置配三张
    /// 剖面表整形者都收。
    #[test]
    fn shaper_config_scales_with_the_visible_tail() {
        for form in [BootForm::ProdHvf, BootForm::ProdTcg, BootForm::KtestHvf] {
            let tail = tail_hi_ms(form.profile());
            let c = shaper_config(form);
            let d = Config::default_config();
            assert_eq!(c, Config::scaled(tail), "{}", form.name());
            if tail >= 5000 {
                assert_eq!(c, d, "{} 慢形恒等缺省档", form.name());
            } else {
                assert!(c.vfast_max > d.vfast_max, "{}", form.name());
                assert!(c.final_fill_ms < d.final_fill_ms, "{}", form.name());
            }
            let t = build_table(form.profile());
            assert!(Shaper::new(&t.cum[..t.n], &t.hi_ms[..t.n], c, 0).is_some(), "{}", form.name());
        }
        // 实测生产形 hvf：该段不到半秒 → 扫程钳在地板（200 毫秒 = 5000‰/s）。
        assert!(tail_hi_ms(BootForm::ProdHvf.profile()) < 400, "生产形 hvf 的可见段（末格算到桌面首帧到达为止）应在 400 毫秒以内");
        assert_eq!(shaper_config(BootForm::ProdHvf).vfast_max, (1_000_000 / berry_progface::MIN_SWEEP_MS) as u32);
    }

    /// 揭幕补满的时间帽是安全帽：长于整形者的补满窗口帽——窗口到期强制置满，整形者活着
    /// 的时候帽触达不到，只有拍点停了才轮到它。
    #[test]
    fn reveal_fill_cap_is_a_safety_net_above_the_shaper_window_cap() {
        assert_eq!(REVEAL_FILL_MAX_MS, FINAL_WINDOW_CAP_MS + 150);
        assert!(REVEAL_FILL_MAX_MS > FINAL_WINDOW_CAP_MS);
        assert_eq!(REVEAL_FILL_MAX_MS, 800);
    }

    /// 实整合靴的回归样本（2026-12-01，私有验证虚机、hvf、生产形、启动器急装；镜像 `r3a`
    /// 八靴里居中的一靴）：显示服务就绪后不到 0.1 秒桌面首帧就到。按显示服务的节拍（17 毫秒
    /// 一拍）喂真整形者——桌面首帧
    /// 到达时条还在半路（限速追不上真值）；此后条按限速走满，满格才算补满完；最短可见不
    /// 扣住桌面。同一靴配缺省档要窗口封顶的 650 毫秒才满格：生产形必须走缩放档。
    #[test]
    fn measured_prod_hvf_boot_fills_the_bar_before_the_reveal() {
        let t = build_table(BootForm::ProdHvf.profile());
        // 事件环自证行 `bootev:` 的实测值（阶段号，客钟毫秒）；第 2 号是第 0 帧。
        let evs: [(u32, u32); 19] = [
            (1, 329), (3, 343), (4, 384), (2, 387), (5, 398), (10, 398), (11, 400), (12, 400), (13, 413), (14, 415),
            (15, 419), (20, 427), (21, 429), (22, 431), (23, 432), (24, 434), (25, 442), (26, 480), (27, 480),
        ];
        // `bootface:` 行的 `t0=`（第 0 帧）与 `fin=`（桌面首帧到达）；首拍取显示服务就绪后一拍。
        let (frame0, first_tick, arrive) = (387u32, 431u32, 508u32);
        // 返回（桌面首帧到达那一拍之前的显示值‰，喂终态的那一拍，满格时刻，补满窗口，揭幕时刻，单拍最大步进‰）。
        let run = |cfg: Config| {
            let mut sh = Shaper::new(&t.cum[..t.n], &t.hi_ms[..t.n], cfg, frame0).unwrap();
            let (mut k, mut now, mut prev, mut max_step) = (0usize, first_tick, 0u32, 0u32);
            let mut at_arrive = None;
            loop {
                while k < evs.len() && evs[k].1 <= now {
                    let (stage, kind) = table_event(&t, evs[k].0).expect("样本阶段号都在表内");
                    sh.on_event(Event { t_ms: evs[k].1, kind, stage, done: 0, total: 0 });
                    k += 1;
                }
                if at_arrive.is_none() && now >= arrive {
                    at_arrive = Some((sh.disp() / 256, now));
                    // `Splash::begin_reveal`：首个桌面全帧到达时喂终态。
                    sh.on_event(Event { t_ms: now, kind: EventKind::Terminal, stage: t.n as u8 - 1, done: 0, total: 0 });
                }
                let f = sh.tick(now, 880, 14);
                max_step = max_step.max(f.disp / 256 - prev);
                prev = f.disp / 256;
                if f.state == State::Done {
                    let (a, fed) = at_arrive.expect("满格前桌面首帧应已到达");
                    return (a, fed, now, sh.final_window_ms(), sh.reveal_at(), max_step);
                }
                now += 17;
            }
        };
        let cfg = shaper_config(BootForm::ProdHvf);
        let (at_arrive, fed, done, window, reveal_at, max_step) = run(cfg);
        assert!(at_arrive >= 300 && at_arrive < 600, "桌面首帧到达时条在 {}‰：应在半路", at_arrive);
        let vfast = u32::from(cfg.vfast_max);
        assert_eq!(window, cfg.final_fill_ms + (1000 - at_arrive) * 1000 / vfast, "窗口 = 收尾段 + 缺口 ÷ 限速");
        assert!(done - fed <= window + 17, "桌面首帧到达后 {} 毫秒才满格（窗口 {}）", done - fed, window);
        // 自然走满先于窗口：到期才置满的话 Done 落在窗口那一拍或之后。
        assert!(done - fed < window, "条是在窗口到期那一拍被强制置满的（{} 对 {}）", done - fed, window);
        assert_eq!(reveal_at, Some(done), "最短可见不该扣住桌面");
        assert!(max_step <= vfast * 17 / 1000 + 1, "单拍步进 {}‰ 超过限速一拍", max_step);
        // 对照（最短可见不缩）：条走满之后还得为「首帧起 700 毫秒」扣住桌面——缩放档把它缩到 200 毫秒就是为了这个。
        let (_, fed_h, done_h, _, reveal_h, _) = run(Config { min_visible_ms: 700, ..cfg });
        assert_eq!((fed_h, done_h), (fed, done), "最短可见不改条的走法");
        assert_eq!(reveal_h, Some(frame0 + 700), "最短可见 700 毫秒：揭幕被扣到首帧后 700 毫秒");
        assert!(reveal_h > Some(done_h), "那一靴里条在 {} 毫秒就走满了", done_h);
        // 对照（缺省档）：同一靴要 600 毫秒上下才满格。
        let (_, fed_s, done_s, _, _, _) = run(Config::default_config());
        assert!(done_s - fed_s >= FINAL_WINDOW_CAP_MS - 60, "缺省档桌面首帧到达后 {} 毫秒就满格了", done_s - fed_s);
        assert!(done_s - fed_s > 4 * (done - fed), "缺省档只比缩放档慢 {} 对 {} 毫秒", done_s - fed_s, done - fed);
    }

    /// 实整合靴的回归样本（自检形、hvf，一分四十八秒一靴；2026-12-01 镜像 `r3a` 三靴之一）：
    /// 真整形者按实测时刻表走一遍，条跟着时间线走——半分钟时近四成、一分钟时过五成
    /// （文件服务自检那一段里）、启动器自检走完时过了九成。对照是退回占位权重（文件服务与
    /// 启动器自检两段合计不到一成）：条在一成处停一分钟。
    #[test]
    fn measured_ktest_boot_bar_follows_the_timeline() {
        let evs: [(u32, u32); 20] = [
            (1, 322), (3, 336), (4, 391), (2, 396), (5, 407), (10, 407), (11, 409), (12, 409), (13, 427), (30, 5196),
            (14, 5220), (15, 5224), (20, 5427), (21, 5438), (22, 5440), (23, 5441), (24, 67030), (25, 67151), (26, 107417), (27, 107417),
        ];
        let (frame0, first_tick, arrive) = (396u32, 5440u32, 107553u32);
        let walk = |p: &Profile| -> [u32; 4] {
            let t = build_table(p);
            let mut sh = Shaper::new(&t.cum[..t.n], &t.hi_ms[..t.n], shaper_config(BootForm::KtestHvf), frame0).unwrap();
            let (mut k, mut now) = (0usize, first_tick);
            let marks = [30_000u32, 60_000, 107_417, arrive];
            let mut out = [0u32; 4];
            let mut mi = 0usize;
            loop {
                while k < evs.len() && evs[k].1 <= now {
                    let (stage, kind) = table_event(&t, evs[k].0).expect("样本阶段号都在表内");
                    sh.on_event(Event { t_ms: evs[k].1, kind, stage, done: 0, total: 0 });
                    k += 1;
                }
                if now >= arrive {
                    out[mi] = sh.disp() / 256;
                    return out;
                }
                let f = sh.tick(now, 880, 14);
                if f.disp / 256 > out[mi] {
                    out[mi] = f.disp / 256;
                }
                if mi + 1 < marks.len() && now >= marks[mi] {
                    mi += 1;
                }
                now += 17;
            }
        };
        let bar = walk(BootForm::KtestHvf.profile());
        assert!((300..450).contains(&bar[0]), "半分钟时条在 {}‰", bar[0]);
        assert!((450..560).contains(&bar[1]), "一分钟时条在 {}‰", bar[1]);
        assert!(bar[2] >= 850, "启动器自检走完时条在 {}‰", bar[2]);
        assert!(bar[3] >= 930 && bar[3] <= 990, "桌面首帧到达时条在 {}‰", bar[3]);
        // 对照：占位权重（2026-11-29 的时间线，文件服务与启动器自检两段只有 84‰）。
        let mut stale = *BootForm::KtestHvf.profile();
        let weights = [1u16, 1, 1, 1, 1, 1, 1, 1, 4, 87, 8, 3, 1, 3, 1, 1, 1, 76, 736, 3, 68];
        for (s, w) in stale.stages.iter_mut().zip(weights) {
            s.weight = w;
        }
        let old = walk(&stale);
        assert!(old[1] < 150, "占位权重下一分钟时条在 {}‰（应卡在自检格之后）", old[1]);
    }

    /// 硬件加速旗与 hofface 单源同值（bit 11），且落在形态桶的「有加速」位上。
    #[test]
    fn hw_accel_flag_is_the_hofface_constant() {
        const _: () = assert!(FLAG_HW_ACCEL == bi::FLAG_ACCEL_HW);
        assert_eq!(FLAG_HW_ACCEL, 1 << 11);
        let mut f = FbInfo::parse(&[0u8; bi::PAGE]);
        f.prod_form = true;
        f.hw_accel = false;
        assert_eq!(f.form(), BootForm::ProdTcg, "无加速键 = tcg");
        f.hw_accel = true;
        assert_eq!(f.form(), BootForm::ProdHvf, "有加速键 = hvf");
    }

    fn hi_of(p: &Profile) -> [u32; STAGE_COUNT] {
        let mut out = [0u32; STAGE_COUNT];
        for i in 0..STAGE_COUNT {
            out[i] = p.stages[i].hi_ms;
        }
        out
    }

    /// 事件记录 → （表下标，类别）：生产形 KERNEL_ROOTFS 后的 KERNEL_SCHED 因折
    /// 格差一；KTEST_SELFTEST 生产形丢弃、自检形是第 9 格；DESKTOP 恒 Terminal
    /// 且是末格；号不在词表 → None。
    #[test]
    fn table_event_maps_vocabulary_to_table_index() {
        let prod = build_table(BootForm::ProdHvf.profile());
        let ktest = build_table(BootForm::KtestHvf.profile());
        assert_eq!(table_event(&prod, 1), Some((0, EventKind::Milestone)));
        assert_eq!(table_event(&prod, KERNEL_ROOTFS), Some((8, EventKind::Milestone)));
        assert_eq!(table_event(&prod, KERNEL_SCHED), Some((9, EventKind::Milestone)));
        assert_eq!(table_event(&prod, KTEST_SELFTEST), None);
        assert_eq!(table_event(&prod, DESKTOP), Some((19, EventKind::Terminal)));
        assert_eq!(table_event(&ktest, KTEST_SELFTEST), Some((9, EventKind::Milestone)));
        assert_eq!(table_event(&ktest, KERNEL_SCHED), Some((10, EventKind::Milestone)));
        assert_eq!(table_event(&ktest, DESKTOP), Some((20, EventKind::Terminal)));
        for bad in [0u32, 6, 9, 16, 19, 29, 31, u32::MAX] {
            assert_eq!(table_event(&prod, bad), None, "id={bad}");
            assert_eq!(table_event(&ktest, bad), None, "id={bad}");
        }
        assert_eq!(STAGE_COUNT, 21);
        assert_eq!(LOADER_FRAME0, 2);
    }

    /// 节流判定与纳秒→毫秒：首次（last=0）到点；差值恰等周期到点、差一纳秒
    /// 不到；last > now（理论不可达）不到；毫秒饱和不回绕。
    #[test]
    fn due_and_ns_to_ms() {
        // 纯减法：last=0 也按数值算（胶水里 last_poll_ns 构造时就填 now、last_tick_ns=0
        // 只在开机第一毫秒内才不到点）。
        assert!(!due(0, 0, POLL_PERIOD_NS));
        assert!(due(0, POLL_PERIOD_NS, POLL_PERIOD_NS));
        assert!(due(5, 5 + POLL_PERIOD_NS, POLL_PERIOD_NS));
        assert!(!due(5, 5 + POLL_PERIOD_NS - 1, POLL_PERIOD_NS));
        assert!(!due(10, 9, POLL_PERIOD_NS));
        assert_eq!(ns_to_ms(0), 0);
        assert_eq!(ns_to_ms(999_999), 0);
        assert_eq!(ns_to_ms(1_999_999), 1);
        assert_eq!(ns_to_ms(36_200_000_000), 36_200);
        assert_eq!(ns_to_ms(u64::MAX), u32::MAX);
        assert_eq!(POLL_PERIOD_NS, 16_000_000);
        assert_eq!(TICK_PERIOD_NS, 16_700_000);
        assert!(TICK_GATE_NS < TICK_PERIOD_NS);
    }

    /// α 混合像素式：k=8 逐字节等于源（原样拷）；k 夹进 1..=8；每通道等于
    /// 四舍五入的 `src × k/8`；黑底白源第 k 步与白底黑源第 8−k 步逐位相等；顶字节
    /// 沿用目的（k<8）；每通道单调。
    #[test]
    fn blend_px_endpoints_symmetry_and_monotonicity() {
        let src = 0x0011_2233u32;
        let dst = 0xFFAA_BBB0u32;
        assert_eq!(blend_px(dst, src, 8), src, "k=8 = 原样拷");
        assert_eq!(blend_px(dst, src, 0), blend_px(dst, src, 1));
        assert_eq!(blend_px(dst, src, 99), blend_px(dst, src, 8));
        let black = 0xFF00_0000u32;
        let white = 0xFF00_FFFFu32; // 取 B=G=255、R=0 的青色当「源」便于逐通道看
        // k=1：(255·1 + 0·7 + 4) ÷ 8 = 32。
        assert_eq!(blend_px(black, white, 1), 0xFF00_2020, "k=1 → 每通道 32");
        // 对称：k=7 的补混合 = k=1。
        assert_eq!(blend_px(white, black, 7), 0xFF00_2020, "k=7 的补混合 = k=1（对称）");
        for k in 1..8 {
            assert_eq!(blend_px(black, white, k), blend_px(white, black, 8 - k), "k={k} 与 8−k 不对称");
        }
        // 顶字节：k<8 沿用目的（这里目的 0x12）。
        assert_eq!(blend_px(0x12_000000, 0x34_FFFFFF, 3) & 0xFF00_0000, 0x12_00_0000);
        // 单调：从黑到白，k 越大越亮。
        let mut prev = 0u32;
        for k in 1..=8 {
            let v = blend_px(black, 0xFF00_FFFF, k) & 0xFF;
            assert!(v >= prev, "k={k} v={v} prev={prev}");
            prev = v;
        }
        assert_eq!(prev, 255);
        // 中点 k=4：一半对一半 = 128（四舍五入，127.5 进位）。
        assert_eq!(blend_px(black, 0xFF00_FFFF, 4) & 0xFF, 128);
        // R：(240·2 + 16·6 + 4) ÷ 8 = 72；G：(224·2 + 32·6 + 4) ÷ 8 = 80；B：(208·2 + 48·6 + 4) ÷ 8 = 88。
        assert_eq!(blend_px(0xFF10_2030, 0x00F0_E0D0, 2) & 0x00FF_FFFF, 0x0048_5058);
    }

    /// 揭幕状态机：Fill → Done 且过最短可见 → Blend(1) 立即；每步排下一拍
    /// （t0 + 16.7 毫秒）；第一步超 40 毫秒硬切；混合步走完收尾；到点前 Wait。
    #[test]
    fn reveal_stepper_fill_blend_finish_and_hard_cut() {
        // Fill 态：未 Done 一直 TickFill。
        let mut r = Reveal::new(1_000);
        assert_eq!(r.phase, Phase::Fill);
        r.fill_done(2_000);
        assert_eq!(r.phase, Phase::Blend);
        assert_eq!(r.blend_due(1_999), None);
        assert_eq!(r.blend_due(2_000), Some(1));
        // 步 1 画了 10 毫秒：不硬切，步 2 排在 t0 + 16.7 毫秒。
        assert!(!r.step_done(2_000, 10_000_000));
        assert_eq!((r.step, r.next_ns), (2, 2_000 + REVEAL_BEAT_NS));
        assert_eq!(r.blend_due(2_000 + REVEAL_BEAT_NS - 1), None);
        assert_eq!(r.blend_due(2_000 + REVEAL_BEAT_NS), Some(2));
        // 一步一步走到第 7 步（最后一个混合步）完成 → Done。
        for k in 2..=7 {
            let t0 = r.next_ns;
            let fin = r.step_done(t0, 5_000_000);
            assert_eq!(fin, k == REVEAL_BLEND_PASSES, "k={k}");
        }
        assert_eq!(r.phase, Phase::Done);
        assert_eq!(r.blend_due(u64::MAX), None);
        // 第一步 41 毫秒 → 硬切；40 毫秒整不切。
        let mut r = Reveal::new(0);
        r.fill_done(0);
        assert!(!r.step_done(0, REVEAL_SLOW_STEP_NS));
        assert_eq!(r.step, 2);
        let mut r = Reveal::new(0);
        r.fill_done(0);
        assert!(r.step_done(0, REVEAL_SLOW_STEP_NS + 1));
        assert_eq!(r.phase, Phase::Done);
        // 第二步慢不触发硬切（只有第一步判 tcg）。
        let mut r = Reveal::new(0);
        r.fill_done(0);
        assert!(!r.step_done(0, 1_000_000));
        assert!(!r.step_done(0, 500_000_000));
        assert_eq!(r.step, 3);
        // 最长揭幕延迟：650 + 7 × 16.7 = 766 毫秒（末步原样传送不占节拍）。
        assert_eq!(reveal_max_delay_ms(), 766);
        assert_eq!(FINAL_WINDOW_CAP_MS, 650);
        assert_eq!((REVEAL_STEPS, REVEAL_BLEND_PASSES), (8, 7));
        // Shaper 终态喂法自检：Terminal 后状态离开 Running（供 begin_reveal 的门）。
        let t = build_table(BootForm::ProdHvf.profile());
        let mut s = Shaper::new(&t.cum[..t.n], &t.hi_ms[..t.n], Config::default(), 0).unwrap();
        assert_eq!(s.state(), State::Running);
        s.on_event(Event { t_ms: 10, kind: EventKind::Terminal, stage: t.n as u8 - 1, done: 0, total: 0 });
        assert_ne!(s.state(), State::Running);
    }

    /// 事件记录按时刻喂整形者（装载器五条转录时刻倒着走也只记账不回退）：
    /// 跑一遍 21 条词表事件，真值单调不减、终态后 Done。
    #[test]
    fn events_drive_shaper_end_to_end() {
        let t = build_table(BootForm::ProdHvf.profile());
        let mut s = Shaper::new(&t.cum[..t.n], &t.hi_ms[..t.n], Config::default(), 800).unwrap();
        let ids = [1u32, 2, 3, 4, 5, 10, 11, 12, 13, 14, 15, 20, 21, 22, 23, 24, 25, 26, 27, 28];
        let mut now = 800u32;
        let mut prev = 0u32;
        for id in ids {
            let Some((stage, kind)) = table_event(&t, id) else { panic!("id={id} 应在表内") };
            now += 60;
            s.on_event(Event { t_ms: now, kind, stage, done: 0, total: 0 });
            let f = s.tick(now, 761, 40);
            assert!(f.disp >= prev, "显示值回退 id={id}");
            prev = f.disp;
        }
        for _ in 0..80 {
            now += 17;
            let f = s.tick(now, 761, 40);
            if f.state == State::Done {
                assert_eq!(f.disp, berry_progface::FULL);
                assert!(s.reveal_at().is_some());
                return;
            }
        }
        panic!("终态后 80 拍应 Done");
    }
}
