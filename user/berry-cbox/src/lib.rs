//! berry-cbox —— 黑匣子账本纯函数库（cbox 刀 2，`.agents/plans/cbox/design.md`）。
//!
//! 三面（零分配、零 unsafe、零依赖，输入只借用；`berry-appproto` 同体例）：
//! - **排液快照解码** [`drain_decode`]：内核 `cbox.rs` 12B 头 + 104B 记录的
//!   用户态镜像（偏移表与内核 const assert 同源；magic=0 哨兵 = 撕裂跳过，
//!   seq 占位保去重序）。
//! - **账本行编解码** [`line_encode`]/[`line_parse`]：`CBOX.LOG` 一行一记录
//!   的 ASCII 格式（冻结字段序，add-only——未知字段拒收不误读）。
//! - **合并轮转** [`merge`] + 跨写者续号 [`boot_pick`]：整文件读-改-写链的
//!   纯核——`(boot, seq)` 去重、超帽老行先行轮出（文件序 = 年龄序）。
//!
//! 消费：svcmgr（battery + 监督面）、berry-launcher（init 落账）、刀 3 宿主
//! `berry crash-log`（行解析）。「不长第二套」：行格式与合并语义单源在此。

#![cfg_attr(not(test), no_std)]
#![deny(clippy::missing_safety_doc)]

/// 记录 magic（"CBOX" 小端 = 0x58424F43；内核 `cbox.rs` 同源）。
pub const REC_MAGIC: u32 = 0x5842_4F43;
/// 记录格式版本（尾部追加字段 = ver 递增，禁中插）。
pub const REC_VER: u8 = 1;
/// 1 = EL0 sync（用户任务 fault）；2 = EL1 sync（内核 fault）。
pub const KIND_EL0: u8 = 1;
pub const KIND_EL1: u8 = 2;
/// 单记录定宽（内核 `CboxRec` repr(C) 钉板）。
pub const REC_SIZE: usize = 104;
/// 排液头定宽（`{ver u32, total u32, stored u32}`）。
pub const HDR_SIZE: usize = 12;
/// 环形槽容量（快照记录数上限）。
pub const SLOTS: usize = 8;
/// 排液缓冲帽 = 头 + 满表（syscall cap 直用）。
pub const DRAIN_MAX: usize = HDR_SIZE + SLOTS * REC_SIZE; // 844

/// 账本帽：2 簇（数据盘簇 = mkfat SPC=4 × 512B = 2048B）。安全性不靠单簇
/// 原子——PUT 全程 staging、`TRUNC` 才是 commit 点（中断 = 旧账原样保命，
/// C-1 裁决 2 两段式同款）；超帽老行先行轮出（环形语义，与内核 8 槽同构）。
pub const LEDGER_MAX: usize = 4096;
/// 行缓冲帽：全 16 位十六进制 ×8 + 20 位十进制 ×3 worst ≈ 277B + 换行。
pub const LINE_MAX: usize = 288;

/// 十维整顿方向 6：与 `berry-trapface::debug::DebugStopRecord` 同源对齐的
/// 104B 用户态调试停止记录镜像。
pub const DEBUG_STOP_MAGIC: [u8; 4] = *b"DSTP";
pub const DEBUG_STOP_SIZE: usize = REC_SIZE;

#[repr(u8)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DebugStopKind {
    SoftwareBreakpoint = 1,
    HardwareBreakpoint = 2,
    SingleStep = 3,
    Watchpoint = 4,
    Fault = 5,
}

impl DebugStopKind {
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            1 => Some(Self::SoftwareBreakpoint),
            2 => Some(Self::HardwareBreakpoint),
            3 => Some(Self::SingleStep),
            4 => Some(Self::Watchpoint),
            5 => Some(Self::Fault),
            _ => None,
        }
    }
}

/// 用户态 104B 调试停止记录视图（与内核 `trapface::debug::DebugStopRecord` 逐字节同形）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DebugStopMirror {
    pub kind: DebugStopKind,
    pub from_el0: bool,
    pub brk_imm: u16,
    pub pc: u64,
    pub sp: u64,
    pub esr: u64,
    pub far: u64,
    pub x: [u64; 8],
}

impl DebugStopMirror {
    pub fn encode(&self, out: &mut [u8; DEBUG_STOP_SIZE]) {
        out[0..4].copy_from_slice(&DEBUG_STOP_MAGIC);
        out[4] = self.kind as u8;
        out[5] = u8::from(self.from_el0);
        out[6..8].copy_from_slice(&self.brk_imm.to_le_bytes());
        out[8..16].copy_from_slice(&self.pc.to_le_bytes());
        out[16..24].copy_from_slice(&self.sp.to_le_bytes());
        out[24..32].copy_from_slice(&self.esr.to_le_bytes());
        out[32..40].copy_from_slice(&self.far.to_le_bytes());
        for (i, reg) in self.x.iter().enumerate() {
            let s = 40 + i * 8;
            out[s..s + 8].copy_from_slice(&reg.to_le_bytes());
        }
    }

    pub fn decode(buf: &[u8]) -> Option<Self> {
        if buf.len() != DEBUG_STOP_SIZE || buf[0..4] != DEBUG_STOP_MAGIC {
            return None;
        }
        let kind = DebugStopKind::from_u8(buf[4])?;
        let from_el0 = match buf[5] {
            0 => false,
            1 => true,
            _ => return None,
        };
        let brk_imm = u16::from_le_bytes([buf[6], buf[7]]);
        let rd64 = |o: usize| {
            u64::from_le_bytes([
                buf[o],
                buf[o + 1],
                buf[o + 2],
                buf[o + 3],
                buf[o + 4],
                buf[o + 5],
                buf[o + 6],
                buf[o + 7],
            ])
        };
        let mut x = [0u64; 8];
        for (i, slot) in x.iter_mut().enumerate() {
            *slot = rd64(40 + i * 8);
        }
        Some(Self {
            kind,
            from_el0,
            brk_imm,
            pc: rd64(8),
            sp: rd64(16),
            esr: rd64(24),
            far: rd64(32),
            x,
        })
    }
}

/// 一条崩溃记录（用户态镜像；`kind == 0` = 撕裂哨兵——内容跳过、seq 占位）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rec {
    pub kind: u8,
    /// 全局单调写序（1 起；0 保留）。
    pub seq: u32,
    /// crash 时刻 CNTVCT 原始周期。
    pub vct: u64,
    /// 任务名 NUL 填充（`(boot)` = CURRENT 空态）。
    pub name: [u8; 16],
    pub pc: u64,
    pub far: u64,
    pub esr: u64,
    pub lr: u64,
    pub sp: u64,
    pub x19: u64,
    pub x20: u64,
    pub x21: u64,
}

impl Rec {
    pub const EMPTY: Rec = Rec {
        kind: 0,
        seq: 0,
        vct: 0,
        name: [0; 16],
        pc: 0,
        far: 0,
        esr: 0,
        lr: 0,
        sp: 0,
        x19: 0,
        x20: 0,
        x21: 0,
    };

    /// 逐字段相等（哨兵 kind=0 恒不等——账本里没有哨兵行）。
    fn eq_full(&self, o: &Rec) -> bool {
        self.kind != 0
            && self.kind == o.kind
            && self.seq == o.seq
            && self.vct == o.vct
            && self.name == o.name
            && self.pc == o.pc
            && self.far == o.far
            && self.esr == o.esr
            && self.lr == o.lr
            && self.sp == o.sp
            && self.x19 == o.x19
            && self.x20 == o.x20
            && self.x21 == o.x21
    }
}

/// 排液快照（`drain_decode` 产物；`recs()` 按 seq 升序含哨兵）。
pub struct Snapshot {
    pub ver: u32,
    /// 全局累计写入数（含已轮出——表头 total 锚定值）。
    pub total: u32,
    pub stored: u32,
    pub slots: [Rec; SLOTS],
}

impl Snapshot {
    pub const EMPTY: Snapshot = Snapshot {
        ver: REC_VER as u32,
        total: 0,
        stored: 0,
        slots: [Rec::EMPTY; SLOTS],
    };

    /// 存量记录切片（seq 升序；撕裂哨兵在内，`kind == 0` 跳内容）。
    /// `stored` 是 pub 字段——调用方自己拼的 `Snapshot` 可以越过槽数，取切片处
    /// 夹到 `SLOTS`（旧形直接切片越界 panic；P0 巡检 URG-20261207-083605-21c1a9）。
    pub fn recs(&self) -> &[Rec] {
        &self.slots[..(self.stored as usize).min(SLOTS)]
    }
}

fn rd32(b: &[u8], off: usize) -> Option<u32> {
    let s = b.get(off..off + 4)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

fn rd64(b: &[u8], off: usize) -> Option<u64> {
    let s = b.get(off..off + 8)?;
    Some(u64::from_le_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]))
}

/// 排液快照解码。None = 头版本不符 / stored 越界 / 长度畸 / 野魔数（快照
/// 腐坏——调用方按失败收口，勿落盘）。magic=0 哨兵记录合法（kind 保持 0、
/// seq 占位——排液方按 seq 去重仍一致）。
pub fn drain_decode(buf: &[u8]) -> Option<Snapshot> {
    if buf.len() < HDR_SIZE {
        return None;
    }
    let ver = rd32(buf, 0)?;
    let total = rd32(buf, 4)?;
    let stored = rd32(buf, 8)?;
    if ver != REC_VER as u32 {
        return None;
    }
    if stored > SLOTS as u32 {
        return None;
    }
    if buf.len() < HDR_SIZE + stored as usize * REC_SIZE {
        return None;
    }
    let mut snap = Snapshot::EMPTY;
    snap.ver = ver;
    snap.total = total;
    snap.stored = stored;
    for i in 0..stored as usize {
        let b = &buf[HDR_SIZE + i * REC_SIZE..HDR_SIZE + (i + 1) * REC_SIZE];
        let mut r = Rec::EMPTY;
        r.seq = rd32(b, 8)?;
        match rd32(b, 0)? {
            REC_MAGIC => {
                if b[5] != REC_VER {
                    return None;
                }
                r.kind = b[4];
                r.vct = rd64(b, 16)?;
                r.name.copy_from_slice(b.get(24..40)?);
                r.pc = rd64(b, 40)?;
                r.far = rd64(b, 48)?;
                r.esr = rd64(b, 56)?;
                r.lr = rd64(b, 64)?;
                r.sp = rd64(b, 72)?;
                r.x19 = rd64(b, 80)?;
                r.x20 = rd64(b, 88)?;
                r.x21 = rd64(b, 96)?;
            }
            0 => {} // 哨兵：kind=0、seq 占位
            _ => return None,
        }
        snap.slots[i] = r;
    }
    Some(snap)
}

// —— 行编码（追加式小写器；满 = None 不截断）——

struct Wr<'a> {
    buf: &'a mut [u8],
    n: usize,
}

impl<'a> Wr<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Wr { buf, n: 0 }
    }
    fn put(&mut self, s: &[u8]) -> Option<()> {
        let e = self.n.checked_add(s.len())?;
        if e > self.buf.len() {
            return None;
        }
        self.buf[self.n..e].copy_from_slice(s);
        self.n = e;
        Some(())
    }
    fn digit(&mut self, v: u64) -> Option<()> {
        // 十进制：递归先写高位（栈深 ≤ 20）。
        if v >= 10 {
            self.digit(v / 10)?;
        }
        self.put(&[(b'0' + (v % 10) as u8)])
    }
    fn hex64(&mut self, v: u64) -> Option<()> {
        for i in (0..16).rev() {
            let d = ((v >> (i * 4)) & 0xF) as u8;
            let c = if d < 10 { b'0' + d } else { b'a' + d - 10 };
            self.put(&[c])?;
        }
        Some(())
    }
}

fn kind_word(kind: u8, out: &mut [u8]) -> Option<usize> {
    match kind {
        KIND_EL0 => {
            out[..3].copy_from_slice(b"el0");
            Some(3)
        }
        KIND_EL1 => {
            out[..3].copy_from_slice(b"el1");
            Some(3)
        }
        k => {
            out[0] = b'k';
            let mut w = Wr::new(&mut out[1..]);
            w.digit(k as u64)?;
            Some(1 + w.n)
        }
    }
}

/// 任务名可见形：NUL 前可见段，非打印字节替 `?`；空名防御回 `(boot)`
/// （内核写侧保证非空——此为编码侧兜底，保行恒可解析）。**可编码域 =
/// 1..=15 个 [0x21,0x7f) 字节**：空格（0x20）是行内字段界（Rd::word 停靠
/// 点）——可见段含空格编出的行解析必拒；满 16 字节无 NUL 同样编不回。
/// 两者都替 `?` / 截到 15——编码面任何产物 parse 必收（round-trip 单向
/// 契约的编码侧半边）。
fn name_visible(name: &[u8; 16]) -> [u8; 16] {
    let mut out = [0u8; 16];
    let mut n = 0;
    for &b in name.iter() {
        if b == 0 || n == 15 {
            break;
        }
        out[n] = if (0x21..0x7f).contains(&b) { b } else { b'?' };
        n += 1;
    }
    if n == 0 {
        out[..6].copy_from_slice(b"(boot)");
    }
    out
}

/// 账本行编码（设计稿冻结字段序）：`CBOX v1 seq=<u32> kind=<el0|el1|kN>
/// task=<名> pc=0x<16hex> far=… esr=… lr=… sp=… x19=… x20=… x21=…
/// vct=<u64 十进制> boot=<u32 十进制>\n`。`out.len() ≥ LINE_MAX` 保底；
/// 返回含 `\n` 长度；None = out 不足（调用方契约违约）。
pub fn line_encode(r: &Rec, boot: u32, out: &mut [u8]) -> Option<usize> {
    let mut w = Wr::new(out);
    w.put(b"CBOX v1 seq=")?;
    w.digit(r.seq as u64)?;
    w.put(b" kind=")?;
    let mut kw = [0u8; 5];
    let kl = kind_word(r.kind, &mut kw)?;
    w.put(&kw[..kl])?;
    w.put(b" task=")?;
    let nv = name_visible(&r.name);
    let mut nl = 0;
    while nl < 16 && nv[nl] != 0 {
        nl += 1;
    }
    w.put(&nv[..nl])?;
    let hexfields: [(&[u8], u64); 8] = [
        (b" pc=", r.pc),
        (b" far=", r.far),
        (b" esr=", r.esr),
        (b" lr=", r.lr),
        (b" sp=", r.sp),
        (b" x19=", r.x19),
        (b" x20=", r.x20),
        (b" x21=", r.x21),
    ];
    for (label, v) in hexfields {
        w.put(label)?;
        w.put(b"0x")?;
        w.hex64(v)?;
    }
    w.put(b" vct=")?;
    w.digit(r.vct)?;
    w.put(b" boot=")?;
    w.digit(boot as u64)?;
    w.put(b"\n")?;
    Some(w.n)
}

// —— 行解析（冻结字段序严格解析：缺字段 / 值越界 / 尾随野字节 = None
// ——add-only 纪律：新版本行让旧解析器失败，不误读）——

struct Rd<'a> {
    buf: &'a [u8],
    p: usize,
}

impl<'a> Rd<'a> {
    fn lit(&mut self, s: &[u8]) -> Option<()> {
        if self.buf.get(self.p..self.p + s.len())? != s {
            return None;
        }
        self.p += s.len();
        Some(())
    }
    fn word(&mut self) -> Option<&'a [u8]> {
        let start = self.p;
        // 空格与换行皆界（尾随 `\n` 不吞进词——round-trip 直通形）。
        while self.p < self.buf.len()
            && self.buf[self.p] != b' '
            && self.buf[self.p] != b'\n'
        {
            self.p += 1;
        }
        Some(&self.buf[start..self.p])
    }
    fn dec(&mut self) -> Option<u64> {
        let w = self.word()?;
        if w.is_empty() || w.len() > 20 {
            return None;
        }
        let mut v: u64 = 0;
        for &c in w {
            if !c.is_ascii_digit() {
                return None;
            }
            v = v.checked_mul(10)?.checked_add((c - b'0') as u64)?;
        }
        Some(v)
    }
    fn hex(&mut self) -> Option<u64> {
        let w = self.word()?;
        if w.len() < 3 || w.len() > 18 || &w[..2] != b"0x" {
            return None;
        }
        let mut v: u64 = 0;
        for &c in &w[2..] {
            let d = match c {
                b'0'..=b'9' => c - b'0',
                b'a'..=b'f' => c - b'a' + 10,
                _ => return None,
            };
            v = v.checked_mul(16)?.checked_add(d as u64)?;
        }
        Some(v)
    }
    fn end(&mut self) -> Option<()> {
        match self.buf.get(self.p) {
            None => Some(()),
            // 单个尾随换行可收（round-trip 直通——行切调用方剥/不剥皆合法）。
            Some(b'\n') if self.p + 1 == self.buf.len() => Some(()),
            _ => None,
        }
    }
}

fn parse_kind(w: &[u8]) -> Option<u8> {
    match w {
        b"el0" => Some(KIND_EL0),
        b"el1" => Some(KIND_EL1),
        _ => {
            if w.len() >= 2 && w[0] == b'k' && w.len() <= 4 {
                let mut v: u64 = 0;
                for &c in &w[1..] {
                    if !c.is_ascii_digit() {
                        return None;
                    }
                    v = v.checked_mul(10)?.checked_add((c - b'0') as u64)?;
                }
                if v == 0 || v > 255 {
                    return None;
                }
                Some(v as u8)
            } else {
                None
            }
        }
    }
}

/// 账本行解析 → `(boot, Rec)`。严格字段序（见 [`line_encode`]）；行内不含
/// `\n`（调用方按行切好传入）。name 行内形 1..=15 个 [0x21,0x7f) 字节
/// （`name_visible` 可编码域；内核写侧 min(15) 留 NUL——编码产物必过本
/// 解析，round-trip 互逆成立）。
pub fn line_parse(line: &[u8]) -> Option<(u32, Rec)> {
    let mut r = Rd { buf: line, p: 0 };
    r.lit(b"CBOX v1 seq=")?;
    let mut rec = Rec::EMPTY;
    let seq = r.dec()?;
    if seq > u32::MAX as u64 {
        return None;
    }
    rec.seq = seq as u32;
    r.lit(b" kind=")?;
    rec.kind = parse_kind(r.word()?)?;
    r.lit(b" task=")?;
    let name = r.word()?;
    if name.is_empty() || name.len() > 15 {
        return None;
    }
    for &b in name {
        if !(0x20..0x7f).contains(&b) {
            return None;
        }
    }
    rec.name[..name.len()].copy_from_slice(name);
    r.lit(b" pc=")?;
    rec.pc = r.hex()?;
    r.lit(b" far=")?;
    rec.far = r.hex()?;
    r.lit(b" esr=")?;
    rec.esr = r.hex()?;
    r.lit(b" lr=")?;
    rec.lr = r.hex()?;
    r.lit(b" sp=")?;
    rec.sp = r.hex()?;
    r.lit(b" x19=")?;
    rec.x19 = r.hex()?;
    r.lit(b" x20=")?;
    rec.x20 = r.hex()?;
    r.lit(b" x21=")?;
    rec.x21 = r.hex()?;
    r.lit(b" vct=")?;
    rec.vct = r.dec()?;
    r.lit(b" boot=")?;
    let boot = r.dec()?;
    if boot > u32::MAX as u64 {
        return None;
    }
    r.end()?;
    Some((boot as u32, rec))
}

// —— 合并轮转 + 跨写者续号 ——

/// 逐行回调（行不含 `\n`；尾部无换行残行忽略——本 crate 只产完整行）。
fn for_each_line(data: &[u8], mut f: impl FnMut(&[u8])) {
    let mut start = 0;
    for (i, &b) in data.iter().enumerate() {
        if b == b'\n' {
            f(&data[start..i]);
            start = i + 1;
        }
    }
}

/// `(boot, seq)` 行在册与否（去重键存在性扫描）。
fn ledger_contains(data: &[u8], boot: u32, seq: u32) -> bool {
    let mut hit = false;
    for_each_line(data, |line| {
        if let Some((b, r)) = line_parse(line) {
            if b == boot && r.seq == seq {
                hit = true;
            }
        }
    });
    hit
}

/// 账本扫描 → `(最大 boot id, 行数)`；空/全不可解析账本 = `(0, 行数)`。
pub fn ledger_scan(old: &[u8]) -> (u32, usize) {
    let mut max_boot = 0u32;
    let mut lines = 0usize;
    for_each_line(old, |line| {
        lines += 1;
        if let Some((b, _)) = line_parse(line) {
            if b > max_boot {
                max_boot = b;
            }
        }
    });
    (max_boot, lines)
}

/// 本 boot 的账本 boot id：账本最新 boot 组若与 RAM 快照逐字段全等命中
/// （同 seq 行内容一致——battery 已落过盘）→ 续用；否则 → 最新 + 1；空
/// 账本 → 1。已知边界（设计稿挂账）：battery 失败 + 上一 boot 崩溃集与
/// 本 boot 逐字节相同（含 vct——确定性虚拟机下理论可遇）→ 误续号，后果
/// = 两 boot 并组（指纹聚合少记一次 boot 维度，零数据丢失）。
pub fn boot_pick(old: &[u8], snap: &Snapshot) -> u32 {
    let (max_boot, _) = ledger_scan(old);
    if max_boot == 0 {
        return 1;
    }
    let mut hit = false;
    for_each_line(old, |line| {
        if let Some((b, r)) = line_parse(line) {
            if b == max_boot && snap.recs().iter().any(|s| s.eq_full(&r)) {
                hit = true;
            }
        }
    });
    if hit {
        max_boot
    } else {
        // 饱和：账本末组 boot = u32::MAX（腐坏行，或号耗尽）时「最新 + 1」旧形是裸加——
        // debug 面 panic、release 面回卷成 0（0 又是 ledger_scan 的空账本哨兵，boot 号
        // 不再单调）。饱和后落在末组，靠全局单调的 seq 去重。
        max_boot.saturating_add(1)
    }
}

/// [`merge`] 产物统计。
pub struct MergeStat {
    /// 结果长度（字节，含行尾 `\n`）。
    pub len: usize,
    /// 结果行数。
    pub lines: usize,
    /// 本次新增行数（去重后）。
    pub appended: usize,
    /// 轮出老行数。
    pub rotated: usize,
}

/// 合并轮转（纯核）：`old`（账本现容）+ 快照记录（`kind != 0`）→ `out`。
/// `(boot, seq)` 已在册的记录跳过（跨写者幂等——battery/监督/init 三路
/// 同 boot 互去重）；空间不足先轮出最老行（文件序 = 年龄序）再追加。
/// `out.len() ≥ LINE_MAX` 调用方契约；哨兵记录零输出（seq 只占位）。
pub fn merge(old: &[u8], snap: &Snapshot, boot: u32, out: &mut [u8]) -> MergeStat {
    debug_assert!(out.len() >= LINE_MAX);
    let cap = out.len();
    // 残行防御：只搬到最后一个 `\n` 为止的完整行前缀。
    let useful = match old.iter().rposition(|&b| b == b'\n') {
        Some(i) => &old[..=i],
        None => &old[..0],
    };
    // 账本超帽（盘上 CBOX.LOG 的完整行比 out 还长——外写 / 腐坏形）：按年龄序先轮出
    // 最老的完整行，直到剩下的装得进 out。旧形整段 `copy_from_slice`——越界 panic，
    // 所有构建面都炸（P0 巡检 URG-20261207-083605-21c1a9）。
    let mut start = 0usize;
    let mut rotated = 0usize;
    if useful.len() > cap {
        start = useful.len() - cap;
        match useful[start..].iter().position(|&b| b == b'\n') {
            Some(i) => start += i + 1,
            None => start = useful.len(), // out 里装不下任何一条完整行：全轮出
        }
        rotated = useful[..start].iter().filter(|&&b| b == b'\n').count();
    }
    out[..useful.len() - start].copy_from_slice(&useful[start..]);
    let mut n = useful.len() - start;
    let mut st = MergeStat { len: 0, lines: 0, appended: 0, rotated };
    for r in snap.recs() {
        if r.kind == 0 {
            continue;
        }
        if ledger_contains(&out[..n], boot, r.seq) {
            continue;
        }
        // 一行帽预留（编码可能短于帽——多轮一行属保守轮转，环形语义无害）。
        while cap - n < LINE_MAX {
            let Some(nl) = out[..n].iter().position(|&b| b == b'\n') else {
                n = 0;
                break;
            };
            out.copy_within(nl + 1..n, 0);
            n -= nl + 1;
            st.rotated += 1;
        }
        if let Some(l) = line_encode(r, boot, &mut out[n..]) {
            n += l;
            st.appended += 1;
        }
    }
    st.lines = out[..n].iter().filter(|&&b| b == b'\n').count();
    st.len = n;
    st
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(seq: u32, kind: u8, name: &[u8]) -> Rec {
        let mut r = Rec::EMPTY;
        r.seq = seq;
        r.kind = kind;
        r.vct = 0x1234_5678_9abc_def0;
        r.name[..name.len()].copy_from_slice(name);
        r.pc = 0x0000_0000_0040_00a0;
        r.far = 0x0000_0000_00be_ef00;
        r.esr = 0x9200_0046;
        r.lr = 0x0000_0000_0040_0080;
        r.sp = 0x0000_0000_007f_f000;
        r.x19 = 11;
        r.x20 = 22;
        r.x21 = 33;
        r
    }

    fn enc_bytes(recs: &[Rec], total: u32) -> Vec<u8> {
        let mut v = Vec::new();
        v.extend_from_slice(&(REC_VER as u32).to_le_bytes());
        v.extend_from_slice(&total.to_le_bytes());
        v.extend_from_slice(&(recs.len() as u32).to_le_bytes());
        for r in recs {
            v.extend_from_slice(&REC_MAGIC.to_le_bytes());
            v.push(r.kind);
            v.push(REC_VER);
            v.extend_from_slice(&0u16.to_le_bytes());
            v.extend_from_slice(&r.seq.to_le_bytes());
            v.extend_from_slice(&0u32.to_le_bytes()); // stamp
            v.extend_from_slice(&r.vct.to_le_bytes());
            v.extend_from_slice(&r.name);
            v.extend_from_slice(&r.pc.to_le_bytes());
            v.extend_from_slice(&r.far.to_le_bytes());
            v.extend_from_slice(&r.esr.to_le_bytes());
            v.extend_from_slice(&r.lr.to_le_bytes());
            v.extend_from_slice(&r.sp.to_le_bytes());
            v.extend_from_slice(&r.x19.to_le_bytes());
            v.extend_from_slice(&r.x20.to_le_bytes());
            v.extend_from_slice(&r.x21.to_le_bytes());
        }
        v
    }

    fn snap_of(recs: &[Rec], total: u32) -> Snapshot {
        let mut s = Snapshot::EMPTY;
        s.total = total;
        s.stored = recs.len() as u32;
        s.slots[..recs.len()].copy_from_slice(recs);
        s
    }

    #[test]
    fn decode_full_and_fields() {
        let recs = [rec(1, KIND_EL0, b"user_rogue_ptr"), rec(2, KIND_EL1, b"(boot)")];
        let buf = enc_bytes(&recs, 2);
        let s = drain_decode(&buf).unwrap();
        assert_eq!(s.total, 2);
        assert_eq!(s.recs().len(), 2);
        assert_eq!(s.recs()[0], recs[0]);
        assert_eq!(s.recs()[1], recs[1]);
    }

    #[test]
    fn decode_sentinel_and_rejects() {
        // 哨兵：magic=0、seq 占位。
        let mut buf = enc_bytes(&[rec(1, KIND_EL0, b"a")], 1);
        let magic_off = HDR_SIZE;
        buf[magic_off..magic_off + 4].fill(0);
        let s = drain_decode(&buf).unwrap();
        assert_eq!(s.recs()[0].kind, 0);
        assert_eq!(s.recs()[0].seq, 1);
        // 野魔数 = None。
        let mut bad = enc_bytes(&[rec(1, KIND_EL0, b"a")], 1);
        bad[magic_off] = 0x99;
        assert!(drain_decode(&bad).is_none());
        // 头版本 / stored 越界 / 截断。
        let mut v = enc_bytes(&[], 0);
        v[0] = 2;
        assert!(drain_decode(&v).is_none());
        let mut st = enc_bytes(&[], 0);
        st[8..12].copy_from_slice(&9u32.to_le_bytes());
        assert!(drain_decode(&st).is_none());
        assert!(drain_decode(&enc_bytes(&[rec(1, 1, b"a")], 1)[..100]).is_none());
        // 记录 ver 不符 = None。
        let mut rv = enc_bytes(&[rec(1, KIND_EL0, b"a")], 1);
        rv[HDR_SIZE + 5] = 9;
        assert!(drain_decode(&rv).is_none());
    }

    #[test]
    fn line_roundtrip_and_golden() {
        let r = rec(7, KIND_EL0, b"user_rogue_ptr");
        let mut out = [0u8; LINE_MAX];
        let n = line_encode(&r, 3, &mut out).unwrap();
        let gold = b"CBOX v1 seq=7 kind=el0 task=user_rogue_ptr pc=0x00000000004000a0 far=0x0000000000beef00 esr=0x0000000092000046 lr=0x0000000000400080 sp=0x00000000007ff000 x19=0x000000000000000b x20=0x0000000000000016 x21=0x0000000000000021 vct=1311768467463790320 boot=3\n";
        assert_eq!(&out[..n], gold);
        let (boot, back) = line_parse(&out[..n]).unwrap();
        assert_eq!(boot, 3);
        assert_eq!(back, r);
    }

    #[test]
    fn line_roundtrip_extremes() {
        // el1 + 最宽数值 + 短名 + 未知 kind k9。
        let mut r = Rec::EMPTY;
        r.seq = u32::MAX;
        r.kind = KIND_EL1;
        r.vct = u64::MAX;
        r.name[..1].copy_from_slice(b"x");
        r.pc = u64::MAX;
        r.far = u64::MAX;
        r.esr = u64::MAX;
        r.lr = u64::MAX;
        r.sp = u64::MAX;
        r.x19 = u64::MAX;
        r.x20 = u64::MAX;
        r.x21 = u64::MAX;
        let mut out = [0u8; LINE_MAX];
        let n = line_encode(&r, u32::MAX, &mut out).unwrap();
        let (boot, back) = line_parse(&out[..n]).unwrap();
        assert_eq!(boot, u32::MAX);
        assert_eq!(back, r);
        assert!(n < LINE_MAX);
        // k9 未知 kind 往返（防御面）。
        let mut k = rec(3, 9, b"zz");
        let n2 = line_encode(&k, 1, &mut out).unwrap();
        let (b2, back2) = line_parse(&out[..n2]).unwrap();
        assert_eq!(b2, 1);
        assert_eq!(back2, k);
        k.kind = 0; // 哨兵不可编码消费——但 encode 本身有定义（防御）
        let _ = line_encode(&k, 1, &mut out).unwrap();
    }

    #[test]
    fn line_encode_name_domain_guards() {
        let mut out = [0u8; LINE_MAX];
        // 满 16 字节名（无 NUL）：可见段截到 15——编出的行必可解析回。
        let r = rec(9, KIND_EL0, b"aaaaaaaaaaaaaaaa");
        let n = line_encode(&r, 1, &mut out).unwrap();
        let (_, back) = line_parse(&out[..n]).unwrap();
        assert_eq!(&back.name[..15], b"aaaaaaaaaaaaaaa");
        assert_eq!(back.name[15], 0);
        // 含空格名：空格是行内字段界——替 `?` 保行可解析（不丢记录）。
        let mut sp = rec(10, KIND_EL0, b"ab cd");
        let n2 = line_encode(&sp, 1, &mut out).unwrap();
        let (_, back2) = line_parse(&out[..n2]).unwrap();
        assert_eq!(&back2.name[..5], b"ab?cd");
        sp.name = [0u8; 16]; // 控制字节同替 `?`
        sp.name[..3].copy_from_slice(&[b'a', 0x01, b'b']);
        let n3 = line_encode(&sp, 1, &mut out).unwrap();
        let (_, back3) = line_parse(&out[..n3]).unwrap();
        assert_eq!(&back3.name[..3], b"a?b");
    }

    #[test]
    fn line_parse_rejects() {
        let r = rec(7, KIND_EL0, b"user_rogue_ptr");
        let mut out = [0u8; LINE_MAX];
        let n = line_encode(&r, 3, &mut out).unwrap();
        let good = out[..n].to_vec();
        let gs = String::from_utf8(good.clone()).unwrap();
        // 字段序换位 / 未知尾随字段 / 截断 / 空名 / 超长名 / 非 0x 十六进制。
        let swapped = gs.replacen("pc=", "lr=", 1);
        assert!(line_parse(swapped.as_bytes()).is_none());
        let extra = format!("{}extra=1\n", gs.trim_end());
        assert!(line_parse(extra.as_bytes()).is_none());
        assert!(line_parse(&good[..good.len() - 5]).is_none());
        let noname = gs.replacen("task=user_rogue_ptr", "task=", 1);
        assert!(line_parse(noname.as_bytes()).is_none());
        let longname = gs.replacen("task=user_rogue_ptr", "task=abcdefghijklmnop", 1);
        assert!(line_parse(longname.as_bytes()).is_none());
        let nohex = gs.replacen("pc=0x", "pc=0y", 1);
        assert!(line_parse(nohex.as_bytes()).is_none());
    }

    #[test]
    fn merge_fresh_idempotent_append() {
        let snap = snap_of(&[rec(1, 1, b"a"), rec(2, 1, b"b"), rec(3, 2, b"c")], 3);
        let mut out = [0u8; LEDGER_MAX];
        let st = merge(b"", &snap, 1, &mut out);
        assert_eq!(st.appended, 3);
        assert_eq!(st.lines, 3);
        assert_eq!(st.rotated, 0);
        // 幂等：同快照再合 = 零新增。
        let first = out[..st.len].to_vec();
        let st2 = merge(&first, &snap, 1, &mut out);
        assert_eq!(st2.appended, 0);
        assert_eq!(&out[..st2.len], &first[..]);
        // 新 seq 追加在尾。
        let snap2 = snap_of(&[rec(4, 1, b"d")], 4);
        let st3 = merge(&first, &snap2, 1, &mut out);
        assert_eq!(st3.appended, 1);
        assert_eq!(st3.lines, 4);
        let s = String::from_utf8_lossy(&out[..st3.len]);
        assert!(s.lines().last().unwrap().starts_with("CBOX v1 seq=4 "));
    }

    #[test]
    fn merge_rotation_oldest_first() {
        // 帽内先铺 3 boot × 4 记录 = 12 行，再并 8 新记录 → 轮出到帽内。
        let mut old = Vec::new();
        let mut seq = 0u32;
        for boot in 1..=3u32 {
            for _ in 0..4 {
                seq += 1;
                let r = rec(seq, 1, b"old");
                let mut lb = [0u8; LINE_MAX];
                let n = line_encode(&r, boot, &mut lb).unwrap();
                old.extend_from_slice(&lb[..n]);
            }
        }
        assert!(old.len() <= LEDGER_MAX);
        let news: Vec<Rec> = (1..=8).map(|i| rec(100 + i, 1, b"new")).collect();
        let snap = snap_of(&news, 108);
        let mut out = [0u8; LEDGER_MAX];
        let st = merge(&old, &snap, 4, &mut out);
        assert_eq!(st.appended, 8);
        assert!(st.rotated > 0);
        assert!(st.len <= LEDGER_MAX);
        // 年龄序：幸存行 = 老行后段 + 全部新行；最老 boot=1 行已轮出（boot 是
        // 行尾字段——按解析值断言，非子串）。
        let text = String::from_utf8_lossy(&out[..st.len]).into_owned();
        let boots: Vec<u32> = text
            .lines()
            .filter_map(|l| l.rsplit(" boot=").next().and_then(|v| v.parse().ok()))
            .collect();
        assert!(!boots.contains(&1));
        assert!(boots.contains(&4));
        // 行序 = 先老后新（boot 不减）。
        let mut sorted = boots.clone();
        sorted.sort_unstable();
        assert_eq!(boots, sorted);
    }

    #[test]
    fn merge_sentinel_skipped_and_partial_tail_dropped() {
        let committed = rec(1, KIND_EL0, b"committed");
        let pending = rec(3, KIND_EL1, b"pending");
        let mut wire = enc_bytes(&[committed, rec(2, KIND_EL0, b"torn"), pending], 3);
        // 内核快照槽只留下序号占位；磁盘上则是另一条记录的行尾被截断。
        let magic = HDR_SIZE + REC_SIZE;
        wire[magic..magic + 4].fill(0);
        let snap = drain_decode(&wire).unwrap();
        assert_eq!(snap.recs()[1].seq, 2);

        let mut line = [0u8; LINE_MAX];
        let n = line_encode(&committed, 7, &mut line).unwrap();
        let mut old = line[..n].to_vec();
        let n = line_encode(&pending, 7, &mut line).unwrap();
        let mut expected = old.clone();
        expected.extend_from_slice(&line[..n]);
        // 即使内容已写全，缺提交行界的尾行也不能吞掉快照里的同序号记录。
        old.extend_from_slice(&line[..n - 1]);
        let boot = boot_pick(&old, &snap);
        assert_eq!(boot, 7);

        let mut out = [0u8; LEDGER_MAX];
        let st = merge(&old, &snap, boot, &mut out);
        assert_eq!((st.lines, st.appended, st.rotated), (2, 1, 0));
        assert_eq!(&out[..st.len], expected);

        // 再排液既不能重复记已恢复的行，也不能把占位槽复活成崩溃。
        let st = merge(&expected, &snap, boot, &mut out);
        assert_eq!((st.lines, st.appended, st.rotated), (2, 0, 0));
        assert_eq!(&out[..st.len], expected);
    }

    #[test]
    fn boot_pick_rules() {
        let snap = snap_of(&[rec(5, 1, b"a")], 5);
        assert_eq!(boot_pick(b"", &snap), 1);
        // 最新 boot 组命中（同 seq 同内容）= 续用。
        let mut lb = [0u8; LINE_MAX];
        let n = line_encode(&rec(5, 1, b"a"), 2, &mut lb).unwrap();
        let ledger = lb[..n].to_vec();
        assert_eq!(boot_pick(&ledger, &snap), 2);
        // 未命中（内容异/seq 异）= +1。
        let mut other = rec(5, 1, b"a");
        other.pc += 1;
        let n2 = line_encode(&other, 2, &mut lb).unwrap();
        assert_eq!(boot_pick(&lb[..n2], &snap), 3);
        let n3 = line_encode(&rec(6, 1, b"a"), 2, &mut lb).unwrap();
        assert_eq!(boot_pick(&lb[..n3], &snap), 3);
        // 判别例（轮 2 审计 [16]）：全等行在**旧** boot 组 = 不构成续号命中
        //——内容匹配只对最新 boot 组生效（假设实现若扫全组，本例会误续
        // max_boot=2 而非开新组 3；旧组同内容崩溃不得把本 boot 并进旧组）。
        let mut old_ledger = Vec::new();
        let no = line_encode(&rec(5, 1, b"a"), 1, &mut lb).unwrap();
        old_ledger.extend_from_slice(&lb[..no]);
        let nz = line_encode(&rec(9, 1, b"z"), 2, &mut lb).unwrap();
        old_ledger.extend_from_slice(&lb[..nz]);
        assert_eq!(boot_pick(&old_ledger, &snap), 3);
        // 哨兵（kind=0）不参与命中。
        let sent = snap_of(&[Rec { kind: 0, seq: 5, ..Rec::EMPTY }], 5);
        assert_eq!(boot_pick(&ledger, &sent), 3);
        // scan：行数与最大 boot。
        let (mb, lines) = ledger_scan(&ledger);
        assert_eq!((mb, lines), (2, 1));
        assert_eq!(ledger_scan(b""), (0, 0));
    }

    // ---- P0 巡检（URG-20261207-083605-21c1a9）：账本与快照都是读回来的字节 ----
    //
    // pub 入口对畸形输入须值不炸。期望值手算：`line_encode(rec(seq, el0, "old"), 7)` 的行长
    // = 244 + seq 的十进制位数（seq ≤ 9 为 244、否则 245）；24 行共 9 × 244 + 15 × 245 = 5871。

    #[test]
    fn boot_pick_saturates_at_u32_max() {
        let mut lb = [0u8; LINE_MAX];
        // 账本末组 boot = u32::MAX（腐坏行 / 号耗尽）：旧形「最新 + 1」裸加——debug panic、
        // release 回卷成 0。
        let n = line_encode(&rec(1, 1, b"a"), u32::MAX, &mut lb).unwrap();
        assert_eq!(boot_pick(&lb[..n], &Snapshot::EMPTY), u32::MAX);
        // 界内对照：u32::MAX − 1 的下一组恰是 u32::MAX。
        let n2 = line_encode(&rec(1, 1, b"a"), u32::MAX - 1, &mut lb).unwrap();
        assert_eq!(boot_pick(&lb[..n2], &Snapshot::EMPTY), u32::MAX);
    }

    #[test]
    fn merge_rotates_out_oldest_when_ledger_exceeds_out() {
        // 盘上账本的完整行比 out 还长：旧形整段拷贝越界 panic（所有构建面都炸）。
        let mut old = Vec::new();
        let mut lb = [0u8; LINE_MAX];
        for seq in 1..=24u32 {
            let n = line_encode(&rec(seq, 1, b"old"), 7, &mut lb).unwrap();
            old.extend_from_slice(&lb[..n]);
        }
        assert_eq!(old.len(), 5871);
        let mut out = [0u8; LEDGER_MAX];
        // 4096 的 out 装不下 5871：从 5871 − 4096 = 1775 之后的第一条完整行起保留 = 第 9 条
        // 起（前 8 条各 244 字节、第 8 条止于 1952）；余 16 行共 3919 字节。
        let st = merge(&old, &Snapshot::EMPTY, 7, &mut out);
        assert_eq!((st.len, st.lines, st.appended, st.rotated), (3919, 16, 0, 8));
        let text = String::from_utf8_lossy(&out[..st.len]).into_owned();
        let seqs: Vec<u32> = text
            .lines()
            .map(|l| line_parse(l.as_bytes()).unwrap().1.seq)
            .collect();
        assert_eq!(seqs, (9..=24).collect::<Vec<_>>());
        // 之后再并一条：余量 177 不足一行帽 → 再轮出最老一条（第 9 条，244 字节），新行
        // （245 字节）落尾：3919 − 244 + 245 = 3920。
        let first = out[..st.len].to_vec();
        let snap = snap_of(&[rec(30, 1, b"new")], 30);
        let st2 = merge(&first, &snap, 7, &mut out);
        assert_eq!((st2.len, st2.lines, st2.appended, st2.rotated), (3920, 16, 1, 1));
        let last = String::from_utf8_lossy(&out[..st2.len]).lines().last().unwrap().to_string();
        assert_eq!(line_parse(last.as_bytes()).unwrap().1.seq, 30);
    }

    #[test]
    fn snapshot_recs_clamps_out_of_range_stored() {
        // stored 是 pub 字段：调用方拼出的 Snapshot 可以越过槽数——旧形切片越界 panic。
        let s = Snapshot { stored: SLOTS as u32 + 1, ..Snapshot::EMPTY };
        assert_eq!(s.recs().len(), SLOTS);
        let s = Snapshot { stored: u32::MAX, ..Snapshot::EMPTY };
        assert_eq!(s.recs().len(), SLOTS);
        assert_eq!(Snapshot::EMPTY.recs().len(), 0);
    }

    #[test]
    fn drain_decode_soup_is_total() {
        let mut s = 0x2545_F491_4F6C_DD1Du64;
        for len in 0..=DRAIN_MAX + 8 {
            let mut c = Vec::new();
            for _ in 0..len {
                s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                c.push((s >> 33) as u8);
            }
            if let Some(snap) = drain_decode(&c) {
                assert!(snap.stored as usize <= SLOTS);
                assert_eq!(snap.recs().len(), snap.stored as usize);
            }
        }
        // 满表快照（stored 恰界 8）逐字节翻转：解得出则槽数恒 8，解不出即 None。
        let base = enc_bytes(&vec![rec(1, KIND_EL0, b"a"); SLOTS], SLOTS as u32);
        assert_eq!(base.len(), DRAIN_MAX);
        assert_eq!(drain_decode(&base).unwrap().recs().len(), SLOTS);
        let mut off = HDR_SIZE;
        let mut flipped = 0;
        while off < DRAIN_MAX {
            let mut m = base.clone();
            m[off] ^= 0x5a;
            if let Some(snap) = drain_decode(&m) {
                flipped += 1;
                assert_eq!(snap.recs().len(), SLOTS);
            }
            off += 7;
        }
        assert!(flipped > 0, "多数翻转只动数据字段——仍应解得出");
    }

    #[test]
    fn line_parse_adversarial_table() {
        let good = b"CBOX v1 seq=1 kind=el0 task=a pc=0x0 far=0x0 esr=0x0 lr=0x0 sp=0x0 x19=0x0 x20=0x0 x21=0x0 vct=0 boot=1\n";
        let (boot, r) = line_parse(good).unwrap();
        assert_eq!((boot, r.seq, r.kind, r.name[0], r.name[1]), (1, 1, KIND_EL0, b'a', 0));
        let g = String::from_utf8(good.to_vec()).unwrap();
        let bad: &[(&str, &str)] = &[
            ("seq=1", "seq=4294967296"),            // seq > u32
            ("boot=1", "boot=4294967296"),          // boot > u32
            ("kind=el0", "kind=k0"),                // k0 不在域
            ("kind=el0", "kind=k256"),              // > 255
            ("kind=el0", "kind=el2"),
            ("kind=el0", "kind=k"),
            ("kind=el0", "kind=el0x"),
            ("task=a", "task=a\tb"),                // Tab 不在名域
            ("task=a", "task=abcdefghijklmnop"),    // 16 字节
            ("task=a", "task= a"),                  // 空名
            ("pc=0x0", "pc=0x0g"),
            ("pc=0x0", "pc=0x10000000000000000"),   // 17 位十六进制
            ("pc=0x0", "pc=0X0"),                   // 大写前缀
            ("vct=0", "vct=18446744073709551616"),  // u64 + 1
            ("vct=0", "vct=+1"),
            (" vct=", "\n vct="),                   // 行中嵌入换行
        ];
        for (from, to) in bad {
            let s = g.replacen(from, to, 1);
            assert_ne!(&s[..], &g[..], "替换没生效：{from}");
            assert!(line_parse(s.as_bytes()).is_none(), "{from} → {to}");
        }
        // 两个尾随换行 = 尾随野字节；无尾随换行照收。
        assert!(line_parse(format!("{g}\n").as_bytes()).is_none());
        assert!(line_parse(g.trim_end().as_bytes()).is_some());
    }

    // ---- 突变对拍实抓（2026-12-09 车道自主巡检）：八处存活，两类 ----
    //
    // 一类是「畸形输入被读成有效」——对崩溃账本正是要紧的那类；一类是恰界。期望值手算：
    // 账本行 `line_encode(rec(seq, el0, 名), boot)` 的行长 = 239 + 名长 + seq 位数 + boot 位数
    // （CBOX 4 + 「 v1」3 + 「 seq=」5 + 「 kind=el0」9 + 「 task=」6 + 十六进制八字段 181
    // 〔pc/lr/sp 各 22、far/esr 各 23、x19–x21 各 24，含前导空格〕+ 「 vct=」5 + 19 位 vct
    // + 「 boot=」6 + 换行 1；名 1 字节、seq 与 boot 各一位 = 242）。

    #[test]
    fn drain_decode_exact_length_buffers_decode() {
        // 恰长缓冲（无尾随余量）是合法形：只带头（空环——还没崩过）与头 + 一条记录。
        // 头长门或记录长门误写成 ≤ 时，「还没崩过」会被读成「快照腐坏」。
        let hdr = enc_bytes(&[], 5);
        assert_eq!(hdr.len(), HDR_SIZE);
        let s = drain_decode(&hdr).unwrap();
        assert_eq!((s.ver, s.total, s.stored), (REC_VER as u32, 5, 0));
        assert!(s.recs().is_empty());
        let one = enc_bytes(&[rec(9, KIND_EL1, b"k")], 9);
        assert_eq!(one.len(), HDR_SIZE + REC_SIZE);
        let s = drain_decode(&one).unwrap();
        assert_eq!((s.total, s.stored), (9, 1));
        assert_eq!(s.recs(), [rec(9, KIND_EL1, b"k")].as_slice());
        // 差一字节仍然拒。
        assert!(drain_decode(&hdr[..HDR_SIZE - 1]).is_none());
        assert!(drain_decode(&one[..one.len() - 1]).is_none());
    }

    #[test]
    fn line_parse_empty_and_degenerate_fields_rejected() {
        let good = b"CBOX v1 seq=1 kind=el0 task=a pc=0x0 far=0x0 esr=0x0 lr=0x0 sp=0x0 x19=0x0 x20=0x0 x21=0x0 vct=0 boot=1\n";
        let g = String::from_utf8(good.to_vec()).unwrap();
        // 三个十进制字段的值为空：不得读成 0（seq=0 是保留号、boot=0 是空账本哨兵）。
        for from in ["seq=1", "vct=0", "boot=1"] {
            let key = &from[..from.find('=').unwrap() + 1];
            let s = g.replacen(from, key, 1);
            assert_ne!(&s[..], &g[..], "替换没生效：{from}");
            assert!(line_parse(s.as_bytes()).is_none(), "{from} → {key}");
        }
        // 十六进制字段的词短于 3 字节（含空词）或前缀不对：拒，且不得越界。
        for bad in ["pc=x", "pc=0", "pc=0x", "pc=zz11"] {
            let s = g.replacen("pc=0x0", bad, 1);
            assert!(line_parse(s.as_bytes()).is_none(), "{bad}");
        }
        let s = g.replacen("pc=0x0", "pc=", 1);
        assert!(line_parse(s.as_bytes()).is_none(), "空词");
        // 域内最小形与最大形照收。
        let (boot, r) = line_parse(good).unwrap();
        assert_eq!((boot, r.seq, r.pc), (1, 1, 0));
        let full = g.replacen("pc=0x0", "pc=0xffffffffffffffff", 1);
        assert_eq!(line_parse(full.as_bytes()).unwrap().1.pc, u64::MAX);
    }

    #[test]
    fn parse_kind_lexical_domain() {
        // 词形 `el0|el1|kN`：N 是 1..=255 的十进制，整词不超过 4 字节（k255 是最宽形）。
        let ok: &[(&[u8], u8)] = &[
            (b"el0", KIND_EL0),
            (b"el1", KIND_EL1),
            (b"k1", 1),
            (b"k9", 9),
            (b"k10", 10),
            (b"k99", 99),
            (b"k100", 100),
            (b"k255", 255),
        ];
        for (w, k) in ok {
            assert_eq!(parse_kind(w), Some(*k), "{}", String::from_utf8_lossy(w));
        }
        let bad: &[&[u8]] = &[
            b"", b"e", b"el", b"el2", b"EL0", //
            b"k", b"k0", b"k00", b"k256", b"k999", b"k1000", b"k0001", //
            b"1", b"7", b"12", b"77", b"255", b"x7", b"K1", b"kk1", b"k1x", b"k 1", b"k-1", b"k+1",
        ];
        for w in bad {
            assert_eq!(parse_kind(w), None, "{}", String::from_utf8_lossy(w));
        }
        // 行级同形：不带 k 前缀的数字词、5 字节的 k 词拒收；k255 收成 255。
        let good = b"CBOX v1 seq=1 kind=el0 task=a pc=0x0 far=0x0 esr=0x0 lr=0x0 sp=0x0 x19=0x0 x20=0x0 x21=0x0 vct=0 boot=1\n";
        let g = String::from_utf8(good.to_vec()).unwrap();
        for bad_kind in ["kind=12", "kind=x7", "kind=k0001"] {
            let s = g.replacen("kind=el0", bad_kind, 1);
            assert!(line_parse(s.as_bytes()).is_none(), "{bad_kind}");
        }
        let s = g.replacen("kind=el0", "kind=k255", 1);
        assert_eq!(line_parse(s.as_bytes()).unwrap().1.kind, 255);
    }

    #[test]
    fn merge_out_exactly_one_line_cap_is_accepted() {
        // 调用方契约是 `out.len() ≥ LINE_MAX`：恰等于 LINE_MAX 的 out 是合法的（空账本 + 一条
        // 记录装得下——行长 242 < 288，零轮出）。契约门误写成严格大于时本测在 debug 面炸。
        let snap = snap_of(&[rec(1, KIND_EL0, b"a")], 1);
        let mut out = [0u8; LINE_MAX];
        let st = merge(b"", &snap, 7, &mut out);
        assert_eq!((st.len, st.lines, st.appended, st.rotated), (242, 1, 1, 0));
        let mut lb = [0u8; LINE_MAX];
        let n = line_encode(&rec(1, KIND_EL0, b"a"), 7, &mut lb).unwrap();
        assert_eq!(n, 242);
        assert_eq!(&out[..st.len], &lb[..n]);
    }

    #[test]
    fn merge_rotation_boundary_is_strictly_under_one_line_cap() {
        // 余量恰为一行帽（cap − n == LINE_MAX）：装得下最宽的行，不轮出；少 1 字节才轮出最老一行。
        // 门误写成 ≤ 时恰界也会多轮一行。
        let mut lb = [0u8; LINE_MAX];
        let n = line_encode(&rec(1, KIND_EL0, b"a"), 7, &mut lb).unwrap();
        let old = lb[..n].to_vec();
        let n2 = line_encode(&rec(2, KIND_EL0, b"b"), 7, &mut lb).unwrap();
        let new = lb[..n2].to_vec();
        let snap = snap_of(&[rec(2, KIND_EL0, b"b")], 2);
        // 余量 288：旧行与新行都在。
        let mut out = vec![0u8; old.len() + LINE_MAX];
        let st = merge(&old, &snap, 7, &mut out);
        assert_eq!((st.len, st.lines, st.appended, st.rotated), (484, 2, 1, 0));
        assert_eq!(&out[..st.len], &[old.as_slice(), new.as_slice()].concat());
        // 余量 287：先轮出旧行，新行落尾。
        let mut out = vec![0u8; old.len() + LINE_MAX - 1];
        let st = merge(&old, &snap, 7, &mut out);
        assert_eq!((st.len, st.lines, st.appended, st.rotated), (242, 1, 1, 1));
        assert_eq!(&out[..st.len], &new);
    }

    #[test]
    fn debug_stop_mirror_roundtrip_and_rejects() {
        let m = DebugStopMirror {
            kind: DebugStopKind::SoftwareBreakpoint,
            from_el0: true,
            brk_imm: 0x0042,
            pc: 0x0040_1000,
            sp: 0x007f_0000,
            esr: (0x3c << 26) | 0x0042,
            far: 0,
            x: [1, 2, 3, 4, 5, 6, 7, 8],
        };
        let mut wire = [0u8; DEBUG_STOP_SIZE];
        m.encode(&mut wire);
        assert_eq!(DebugStopMirror::decode(&wire), Some(m));

        let mut bad_magic = wire;
        bad_magic[0] = b'X';
        assert_eq!(DebugStopMirror::decode(&bad_magic), None);

        let mut bad_kind = wire;
        bad_kind[4] = 9;
        assert_eq!(DebugStopMirror::decode(&bad_kind), None);

        let mut bad_el = wire;
        bad_el[5] = 2;
        assert_eq!(DebugStopMirror::decode(&bad_el), None);

        assert_eq!(DebugStopMirror::decode(&wire[..103]), None);
    }

    /// 104B 线形的手写样本：照线形说明逐字节排（`[DSTP 4][kind 1][from_el0 1][brk_imm 2]`
    /// `[pc 8][sp 8][esr 8][far 8][x0..x7 64]`，多字节小端），不取自被测的 encode/decode。
    /// 上面那条往返测试两头用的是同一份实现：槽位对调、整段改大端、far 写漏，它都看不出来
    /// （2026-12-10 结构性突变实测五种存活）。镜像的用途是和内核的 `DebugStopRecord` 对读，
    /// 错的是线形就不是镜像了。各字段取互不相同的非零值——哪个槽写漏、挪位、错序都落在字节上。
    const DSTP_WIRE: [u8; 104] = [
        0x44, 0x53, 0x54, 0x50, // 魔数 DSTP
        0x04, 0x00, // kind = Watchpoint(4)，from_el0 = false
        0x34, 0x12, // brk_imm = 0x1234
        0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01, // pc = 0x0102030405060708
        0x18, 0x17, 0x16, 0x15, 0x14, 0x13, 0x12, 0x11, // sp = 0x1112131415161718
        0x28, 0x27, 0x26, 0x25, 0x24, 0x23, 0x22, 0x21, // esr = 0x2122232425262728
        0x38, 0x37, 0x36, 0x35, 0x34, 0x33, 0x32, 0x31, // far = 0x3132333435363738
        0x48, 0x47, 0x46, 0x45, 0x44, 0x43, 0x42, 0x41, // x0 = 0x4142434445464748
        0x58, 0x57, 0x56, 0x55, 0x54, 0x53, 0x52, 0x51, // x1 = 0x5152535455565758
        0x68, 0x67, 0x66, 0x65, 0x64, 0x63, 0x62, 0x61, // x2 = 0x6162636465666768
        0x78, 0x77, 0x76, 0x75, 0x74, 0x73, 0x72, 0x71, // x3 = 0x7172737475767778
        0x88, 0x87, 0x86, 0x85, 0x84, 0x83, 0x82, 0x81, // x4 = 0x8182838485868788
        0x98, 0x97, 0x96, 0x95, 0x94, 0x93, 0x92, 0x91, // x5 = 0x9192939495969798
        0xA8, 0xA7, 0xA6, 0xA5, 0xA4, 0xA3, 0xA2, 0xA1, // x6 = 0xA1A2A3A4A5A6A7A8
        0xB8, 0xB7, 0xB6, 0xB5, 0xB4, 0xB3, 0xB2, 0xB1, // x7 = 0xB1B2B3B4B5B6B7B8
    ];

    /// 线形逐字节钉板：编码结果等于手写样本，手写样本解回来等于原记录。
    #[test]
    fn debug_stop_mirror_wire_layout_is_pinned_byte_for_byte() {
        let m = DebugStopMirror {
            kind: DebugStopKind::Watchpoint,
            from_el0: false,
            brk_imm: 0x1234,
            pc: 0x0102_0304_0506_0708,
            sp: 0x1112_1314_1516_1718,
            esr: 0x2122_2324_2526_2728,
            far: 0x3132_3334_3536_3738,
            x: [
                0x4142_4344_4546_4748,
                0x5152_5354_5556_5758,
                0x6162_6364_6566_6768,
                0x7172_7374_7576_7778,
                0x8182_8384_8586_8788,
                0x9192_9394_9596_9798,
                0xA1A2_A3A4_A5A6_A7A8,
                0xB1B2_B3B4_B5B6_B7B8,
            ],
        };
        // 初值取非零：哪个槽没写，留在那儿的就是 0xEE，一眼看得出。
        let mut out = [0xEE; 104];
        m.encode(&mut out);
        assert_eq!(out, DSTP_WIRE);
        assert_eq!(DebugStopMirror::decode(&DSTP_WIRE), Some(m));
    }

    /// 解码拒收面的边：比 104 长一字节也拒（往返那条只试了短一字节）；魔数四个字节错哪个都拒；
    /// kind 只认 1 到 5（0 与 6 都拒）；from_el0 的 1 解回真。
    #[test]
    fn debug_stop_mirror_decode_rejects_each_header_byte_on_its_own() {
        assert_eq!(DebugStopMirror::decode(&DSTP_WIRE[..103]), None);
        let mut longer = [0u8; 105];
        longer[..104].copy_from_slice(&DSTP_WIRE);
        assert_eq!(DebugStopMirror::decode(&longer), None);

        for i in 0..4 {
            let mut bad = DSTP_WIRE;
            bad[i] ^= 0xFF;
            assert_eq!(DebugStopMirror::decode(&bad), None, "魔数第 {i} 字节错了");
        }

        for kind in [0u8, 6, 0xFF] {
            let mut bad = DSTP_WIRE;
            bad[4] = kind;
            assert_eq!(DebugStopMirror::decode(&bad), None, "kind = {kind}");
        }
        for kind in 1u8..=5 {
            let mut ok = DSTP_WIRE;
            ok[4] = kind;
            assert_eq!(
                DebugStopMirror::decode(&ok).map(|m| m.kind as u8),
                Some(kind)
            );
        }

        let mut el1 = DSTP_WIRE;
        el1[5] = 1;
        assert_eq!(
            DebugStopMirror::decode(&el1).map(|m| m.from_el0),
            Some(true)
        );
    }

    /// 账本现容恰等于 out（不多一字节）不是超帽：一行都不轮出；小写器恰满写得进。
    #[test]
    fn merge_at_exact_capacity_rotates_nothing_and_writer_fits_exactly() {
        let mut lb = [0u8; LINE_MAX];
        // 行长 = 239 + 名长 + seq 位数 + boot 位数：两行 242 + 256 = 498 字节（第二行名 15 字节）。
        let n1 = line_encode(&rec(1, KIND_EL0, b"a"), 7, &mut lb).unwrap();
        assert_eq!(n1, 242);
        let mut old = lb[..n1].to_vec();
        let n2 = line_encode(&rec(2, KIND_EL0, b"abcdefghijklmno"), 7, &mut lb).unwrap();
        assert_eq!(n2, 256);
        old.extend_from_slice(&lb[..n2]);
        assert_eq!(old.len(), 498);
        // 快照里两条都已在册：零新增、零轮出，账本原样。
        let snap = snap_of(&[rec(1, KIND_EL0, b"a"), rec(2, KIND_EL0, b"abcdefghijklmno")], 2);
        let mut out = [0u8; 498];
        let st = merge(&old, &snap, 7, &mut out);
        assert_eq!((st.len, st.lines, st.appended, st.rotated), (498, 2, 0, 0));
        assert_eq!(&out, &old[..]);
        // 小写器：写到恰满成功，满后再写拒绝、不留半写。
        let mut small = [0u8; 3];
        let mut w = Wr::new(&mut small);
        assert_eq!(w.put(b"abc"), Some(()));
        assert_eq!(w.put(b"d"), None);
        assert_eq!(&small, b"abc");
        let mut five = [0u8; 5];
        let mut w = Wr::new(&mut five);
        assert_eq!(w.put(b"ab"), Some(()));
        assert_eq!(w.put(b"cde"), Some(()));
        assert_eq!(w.n, 5);
        assert_eq!(&five, b"abcde");
    }
}
