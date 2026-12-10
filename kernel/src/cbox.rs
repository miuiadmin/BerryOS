//! cbox —— 黑匣子崩溃记录表（`.agents/plans/cbox/design.md` v0.1.0 刀 1）。
//!
//! 内核异常 fatal 路径（EL0 kill 链 / EL1 halt 前，经 HAL 槽 [`on_fault`]）把
//! 故障帧镜像进本表（RAM 环形 8 槽）；用户态经 `berry_cbox_drain`（ABI 0x42）
//! 取全量快照落盘 FAT 账本。与串口 dump **双写并存**：串口全寄存器深度取证，
//! 本表是指纹聚合与跨监督面存活的证据源（串口 canary 交错实测撕毁约四成——
//! 账本存在理由，`.agents/notes/implemented/2026-11-15-svcmgr-wtdie-selftrap-forensics.md`
//! 可复用取证节）。
//!
//! 写入纪律（异常上下文）：**零分配、零锁、零 uart**——槽位经
//! `CBOX_NEXT.fetch_add` 分配（NCPUS=2 双核可同时 fault，各自拿槽）；撕裂防护
//! 用每槽 `stamp` 轻量 seqlock（奇 = 写入中：写者先抬奇、写域、再落偶 Release；
//! 读者见奇或复读变值 = 以 magic=0 哨兵记录告知排液方跳过）。IRQ 屏蔽面：
//! 两臂入口同为 PSTATE.I=1（异常入 EL1 时硬件置 DAIF，same-EL 与 lower-EL
//! 同律）；写入不依赖屏蔽——seqlock + 原子分槽自身抢占安全（IRQ 只延迟
//! 写入；读者见不稳即跳）。
//!
//! 排液语义 = **快照非消费**：记录永驻至槽位轮转；排液方自持 last_seq 去重。

use berry_hal_aarch64::timer::cntvct;
use berry_hal_aarch64::trap::TrapFrame;
use core::ptr::addr_of;
use core::sync::atomic::{fence, AtomicU32, AtomicU64, Ordering};

/// 记录 magic（"CBOX" 小端 = 0x58424F43）。
pub const REC_MAGIC: u32 = 0x5842_4F43;
/// 记录格式版本（尾部追加字段 = ver 递增，禁中插）。
pub const REC_VER: u8 = 1;

/// 单条崩溃记录（`#[repr(C)]` 定宽；排液原样拷贝 = 用户态 ABI 形状 day-one
/// 定型，偏移由下方 const assert 钉板）。
#[derive(Clone, Copy)]
#[repr(C)]
pub struct CboxRec {
    pub magic: u32,
    /// 1 = EL0 sync（用户任务 fault）；2 = EL1 sync（内核 fault）。
    pub kind: u8,
    pub ver: u8,
    pub rsvd: u16,
    /// 全局单调写序（1 起；0 保留）。
    pub seq: u32,
    /// 槽代序（seqlock 稳态偶 / 写入中奇；见模块头注）。
    pub stamp: u32,
    pub vct: u64,
    /// 任务名 NUL 填充（CURRENT 空态 = `(boot)`）。
    pub name: [u8; 16],
    /// ELR。
    pub pc: u64,
    pub far: u64,
    pub esr: u64,
    /// x30——回溯真实调用点（WTDIE 定谳实证的主字段）。
    pub lr: u64,
    pub sp: u64,
    /// callee-saved 三元组（WTDIE 案 x19=sig / x20=h / x21=e 取证先例）。
    pub x19: u64,
    pub x20: u64,
    pub x21: u64,
}

// 编译期钉布局（TrapFrame 同款纪律——防 #[repr(C)] 错位漂移；spec 表同源）。
const _: () = assert!(core::mem::size_of::<CboxRec>() == 104);
const _: () = assert!(core::mem::offset_of!(CboxRec, magic) == 0);
const _: () = assert!(core::mem::offset_of!(CboxRec, seq) == 8);
const _: () = assert!(core::mem::offset_of!(CboxRec, stamp) == 12);
const _: () = assert!(core::mem::offset_of!(CboxRec, vct) == 16);
const _: () = assert!(core::mem::offset_of!(CboxRec, name) == 24);
const _: () = assert!(core::mem::offset_of!(CboxRec, pc) == 40);
const _: () = assert!(core::mem::offset_of!(CboxRec, x21) == 96);

/// 排液快照头（12B，设计稿 ABI 节：`ver / total_ever / stored`）。
#[derive(Clone, Copy)]
#[repr(C)]
pub struct CboxHdr {
    pub ver: u32,
    pub total: u32,
    pub stored: u32,
}
const _: () = assert!(core::mem::size_of::<CboxHdr>() == 12);

/// 环形槽容量（静态预储 .bss，boot 后永不增长——telemetry 环同款纪律）。
const SLOTS: usize = 8;

const REC_ZERO: CboxRec = CboxRec {
    magic: 0,
    kind: 0,
    ver: REC_VER,
    rsvd: 0,
    seq: 0,
    stamp: 0,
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

/// ktest 灌净表面（[REC_ZERO] 本体私有——仅测试借形，非 ABI）。
pub(crate) const REC_ZERO_FOR_KTEST: CboxRec = REC_ZERO;

/// 单条 `CboxRec` 对应的 64 位原子字数（104B / 8B = 13 字）。
const CBOX_WORDS: usize = core::mem::size_of::<CboxRec>() / 8;
const _: () = assert!(core::mem::size_of::<CboxRec>() == CBOX_WORDS * 8);

/// 纯安全小端定宽编解码：`CboxRec` ↔ `[u64; 13]`（零 `transmute`、零未初始化填充字节）。
#[inline]
fn rec_to_words(r: CboxRec) -> [u64; CBOX_WORDS] {
    let w0 = (r.magic as u64)
        | ((r.kind as u64) << 32)
        | ((r.ver as u64) << 40)
        | ((r.rsvd as u64) << 48);
    let w1 = (r.seq as u64) | ((r.stamp as u64) << 32);
    let w3 = u64::from_le_bytes([
        r.name[0], r.name[1], r.name[2], r.name[3], r.name[4], r.name[5], r.name[6], r.name[7],
    ]);
    let w4 = u64::from_le_bytes([
        r.name[8], r.name[9], r.name[10], r.name[11], r.name[12], r.name[13], r.name[14],
        r.name[15],
    ]);
    [
        w0, w1, r.vct, w3, w4, r.pc, r.far, r.esr, r.lr, r.sp, r.x19, r.x20, r.x21,
    ]
}

#[inline]
fn words_to_rec(w: [u64; CBOX_WORDS]) -> CboxRec {
    let n0 = w[3].to_le_bytes();
    let n1 = w[4].to_le_bytes();
    let mut name = [0u8; 16];
    name[..8].copy_from_slice(&n0);
    name[8..].copy_from_slice(&n1);
    CboxRec {
        magic: w[0] as u32,
        kind: (w[0] >> 32) as u8,
        ver: (w[0] >> 40) as u8,
        rsvd: (w[0] >> 48) as u16,
        seq: w[1] as u32,
        stamp: (w[1] >> 32) as u32,
        vct: w[2],
        name,
        pc: w[5],
        far: w[6],
        esr: w[7],
        lr: w[8],
        sp: w[9],
        x19: w[10],
        x20: w[11],
        x21: w[12],
    }
}

/// Wave 0 零 `static mut` / 零 UB 原子 seqlock 槽：
/// 以独立 `stamp: AtomicU32` 与 13 枚 `AtomicU64` 载荷字替代 `static mut [CboxRec]` +
/// `&mut`/`&` + `volatile` 并发读写，在 Rust 抽象机与 Miri 下零数据竞争、零别名 UB。
/// 64B 缓存行对齐的黑匣子原子槽（消除多核同时崩溃时的跨槽伪共享）。
#[repr(align(64))]
struct CboxSlot {
    stamp: AtomicU32,
    words: [AtomicU64; CBOX_WORDS],
}

impl CboxSlot {
    const fn new() -> Self {
        let init_w0 = (REC_VER as u64) << 40;
        let words = [
            AtomicU64::new(init_w0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
            AtomicU64::new(0),
        ];
        Self {
            stamp: AtomicU32::new(0),
            words,
        }
    }

    #[inline]
    fn write_rec(&self, mut rec: CboxRec) {
        // 原子奇偶推进：先将 stamp 置奇并 Release 发布，再写载荷，末位 Release 置偶。
        let odd = self.stamp.fetch_add(1, Ordering::AcqRel).wrapping_add(1) | 1;
        let even = odd.wrapping_add(1);
        self.stamp.store(odd, Ordering::Release);
        fence(Ordering::Release);
        rec.stamp = even;
        let words = rec_to_words(rec);
        for (dst, val) in self.words.iter().zip(words.iter()) {
            dst.store(*val, Ordering::Relaxed);
        }
        self.stamp.store(even, Ordering::Release);
    }

    #[inline]
    fn read_snapshot(&self, expected_seq: u32) -> CboxRec {
        // Lock Model #62 Wave 2E：对短暂在途写者最多重试 4 轮，避免把真崩溃记录误折为全零哨兵。
        for _ in 0..4 {
            let s0 = self.stamp.load(Ordering::Acquire);
            if (s0 & 1) != 0 {
                core::hint::spin_loop();
                continue;
            }
            let mut raw = [0u64; CBOX_WORDS];
            for (dst, src) in raw.iter_mut().zip(self.words.iter()) {
                *dst = src.load(Ordering::Relaxed);
            }
            fence(Ordering::Acquire);
            let s1 = self.stamp.load(Ordering::Acquire);
            let rec = words_to_rec(raw);
            if s0 == s1 && rec.seq == expected_seq {
                return rec;
            }
            core::hint::spin_loop();
        }
        let mut rec = REC_ZERO;
        rec.seq = expected_seq;
        rec
    }
}

static CBOX_TBL: [CboxSlot; SLOTS] = [const { CboxSlot::new() }; SLOTS];
/// 全局单调写序（既是 seq 源也是槽分配器；0 = 未写过）。
static CBOX_NEXT: AtomicU32 = AtomicU32::new(0);

/// HAL 槽入口（`set_cbox_hook` 注册；trap.rs fatal 路调）。kind 语义见
/// `berry_hal_aarch64::trap::{KIND_EL0, KIND_EL1}`。
///
/// # Safety
/// 同步异常上下文；`tf` 须指向有效 `TrapFrame`；本函数零分配零锁零 uart（异常纪律）。
pub unsafe extern "C" fn on_fault(kind: u8, tf: *const TrapFrame) {
    // saturating 非 +：第 2^32 次 fault 起 fetch_add 回绕（fetch_add 自身回绕
    // 不 panic），朴素 +1 在 dev 剖面（overflow-checks 开）= 异常上下文内算术
    // panic。饱和后序恒 u32::MAX：账本 (boot, seq) 去重面停收新行——单 boot
    // 2^32 次故障的极远期形态，挂账接受（design.md 边界节），也保住「0 保留」
    // 契约（回绕落 0 会撞哨兵/去重游标语义）。
    let seq = CBOX_NEXT.fetch_add(1, Ordering::Relaxed).saturating_add(1);
    let slot = (seq as usize - 1) % SLOTS;
    // SAFETY: 调用方契约 `tf` 为当前同步异常帧的有效指针。
    let tf = unsafe { &*tf };
    let mut name = [0u8; 16];
    match berry_sched::current_task_name() {
        Some(n) => {
            // min(15) 非 16：name 定长 16B NUL 填充——满 16 字节任务名必留
            // 至少一个 NUL（账本行编解码 1..=15 可见字节互逆契约的单侧源）。
            let n = &n[..n.len().min(15)];
            name[..n.len()].copy_from_slice(n);
        }
        None => name[..6].copy_from_slice(b"(boot)"),
    }
    CBOX_TBL[slot].write_rec(CboxRec {
        magic: REC_MAGIC,
        kind,
        ver: REC_VER,
        rsvd: 0,
        seq,
        stamp: 0,
        vct: cntvct(),
        name,
        pc: tf.elr,
        far: tf.far,
        esr: tf.esr,
        lr: tf.regs[30],
        sp: tf.sp,
        x19: tf.regs[19],
        x20: tf.regs[20],
        x21: tf.regs[21],
    });
}

/// 排液锚：快照窗口上界（`CBOX_NEXT` 快照点）。syscall 两遍排液（先尺寸后
/// 拷贝）**必须传同一锚**——遍间新崩溃写入不改窗口，两遍等长（12B 头 +
/// stored×104B；槽内容不稳只换哨兵记录不变长）。
pub fn drain_total() -> u32 {
    CBOX_NEXT.load(Ordering::Acquire)
}

/// 排液：`emit` 依序收字节片（头 12B + `1..=total` 存量记录按 seq 升序；每片
/// 独立完整，拷贝语义由 emit 方定）。`total` 锚由调用方取一次贯穿两遍（见
/// [`drain_total`]）——锚越界（大于当前 CBOX_NEXT，防御面）按当前值夹取。
pub fn drain_with(total: u32, emit: &mut dyn FnMut(&[u8])) {
    let now = CBOX_NEXT.load(Ordering::Acquire);
    let total = total.min(now);
    let stored = total.min(SLOTS as u32);
    let hdr = CboxHdr {
        ver: REC_VER as u32,
        total,
        stored,
    };
    // SAFETY: repr(C) 定宽 POD 转字节片。
    emit(unsafe { core::slice::from_raw_parts(addr_of!(hdr) as *const u8, 12) });
    if total == 0 {
        return;
    }
    let first = total - stored + 1;
    for s in first..=total {
        let slot = ((s - 1) as usize) % SLOTS;
        let rec = CBOX_TBL[slot].read_snapshot(s);
        // SAFETY: 同 hdr。
        emit(unsafe {
            core::slice::from_raw_parts(
                addr_of!(rec) as *const u8,
                core::mem::size_of::<CboxRec>(),
            )
        });
    }
}

/// 一次排液会写出的字节数（O(1) 公式：12B 头 + 存量记录数 × 104B；Wave 2E 消除原 O(SLOTS) 全环拷贝）。
pub(crate) fn drain_bytes_needed() -> usize {
    let stored = drain_total().min(SLOTS as u32) as usize;
    core::mem::size_of::<CboxHdr>() + stored * core::mem::size_of::<CboxRec>()
}

/// ktest 排液窗数学面的污染隔离（快存/恢复——黑匣子是生产面，ktest 用例
/// 不得留痕：灌进的测试记录若留存，battery 窗会照实落账）。返回 (写序, 表)。
pub(crate) fn ktest_save() -> (u32, [CboxRec; SLOTS]) {
    let mut saved = [REC_ZERO; SLOTS];
    for i in 0..SLOTS {
        let mut raw = [0u64; CBOX_WORDS];
        for (dst, src) in raw.iter_mut().zip(CBOX_TBL[i].words.iter()) {
            *dst = src.load(Ordering::Relaxed);
        }
        let mut rec = words_to_rec(raw);
        rec.stamp = CBOX_TBL[i].stamp.load(Ordering::Relaxed);
        saved[i] = rec;
    }
    (CBOX_NEXT.load(Ordering::Acquire), saved)
}

/// 快存恢复（[`ktest_save`] 的逆）。
pub(crate) fn ktest_restore(next: u32, saved: [CboxRec; SLOTS]) {
    for i in 0..SLOTS {
        let words = rec_to_words(saved[i]);
        for (dst, val) in CBOX_TBL[i].words.iter().zip(words.iter()) {
            dst.store(*val, Ordering::Relaxed);
        }
        CBOX_TBL[i].stamp.store(saved[i].stamp, Ordering::Release);
    }
    CBOX_NEXT.store(next, Ordering::Release);
}
