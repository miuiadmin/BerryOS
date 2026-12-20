//! klog 字节环（启动产物计划第 16 步）：内核串口流（UART0 TX）的 per-CPU
//! 镜像环——0x84 `telemetry_open` klog 快照 op 域的数据源，客机自读面
//! （bsh `dmesg`）的底层。
//!
//! 设计裁决（四轮审计钉下的硬前提）：
//! - **每核独立环 + 本核写 + 快照读**——`kernel/src/telemetry.rs` 的
//!   per-CPU 环先例（SWITCH_RINGS），但本环是**字节流**（串口镜像）：
//!   每环静态定长 16KiB 字节 buf + AtomicUsize 单调写游标
//!   （`fetch_add` 分配槽位、追尾覆盖）+ seqlock（快照读一致性）。
//! - **写点挂 [`crate::uart::uart_putc`]**（HAL 发射面单源——与串口同序
//!   全量覆盖，`uart_puts`/`uart_write_txff` 逐字节经此）。fetch_add 无锁
//!   分配天然覆盖 panic 绕锁路径（panic 直写 UART 也入环）。boot asm 的
//!   三字符早期标记在环外（开 MMU 前直写 PA，不走 uart_putc——已知口径）。
//! - **同核嵌套写者安全**（任务态打印被 IRQ 打断再打印）：fetch_add 各得
//!   各槽（指标不撕）；seqlock 嵌套退化为「内层完整完成后外层收口」——
//!   IRQ handler 在外层续行前完整返回，末位 even store 晚于两者数据写，
//!   读者要么看到两者、要么重试，无撕窗（telemetry 单写者前提的本环放宽
//!   论证）。
//! - UART1（sim 设备注入通道）不入环——klog 环镜像 console 串口
//!   （serial0），设备通道归其自有观测面。

use core::sync::atomic::{AtomicU32, AtomicU8, AtomicUsize, Ordering};

/// 单环容量（静态定长 .bss——boot 后永不增长；审计裁决的数 KiB 级行/字节
/// 帽量级，取 16KiB：裸相 boot 全程日志可整装）。
pub const KLOG_RING_SIZE: usize = 16 * 1024;

/// 内部每核一环。V1 只导出前两环，V2 由 `berry_telface::KLOG_FOLLOW_CPUS_V2`
/// 限定导出前缀，不随内部环数增长。
pub const KLOG_NCPUS: usize = 32;

/// V1 op=0 / op=5 的导出环数（ABI 冻结——旧消费方恒收 2 环前缀）。
pub const KLOG_SNAPSHOT_CPUS_V1: usize = 2;

/// 单核字节环（Wave 0 零 `static mut` / 零 UB 版）：
/// 写方 = 本核 `uart_putc`（`fetch_add` 独占分配槽位 + 原子写 `AtomicU8`）；
/// 读者任意核以 `AtomicU8::load(Relaxed)` 读（配合 `pos`/`depth` 的
/// `Release`/`Acquire` 边界），在 Rust 抽象机与 Miri 下零数据竞争、零 `&mut`
/// 别名 UB，且保持单指令字节访存零额外开销。
/// 单核字节环（Wave 0 零 `static mut` + Wave 2E 64B 缓存行对齐消除跨核伪共享）。
#[repr(align(64))]
struct KlogRing {
    /// 单调累计写字节数（fetch_add 分配；`pos % SIZE` 为槽位，追尾覆盖）。
    pos: AtomicUsize,
    /// 原子字节环槽——消除跨核/同核 IRQ 并发读写的非原子数据竞争 UB。
    buf: [AtomicU8; KLOG_RING_SIZE],
    /// 本核在途写者深度：分槽前加一、落字后减一（同核嵌套写者各计一层）。
    /// 非零 = 环尾至少有一槽已分槽未落字——跟读口据此不拷这一环（见 [`read_since`]）。
    depth: AtomicU32,
}

impl KlogRing {
    const fn new() -> Self {
        Self {
            pos: AtomicUsize::new(0),
            buf: [const { AtomicU8::new(0) }; KLOG_RING_SIZE],
            depth: AtomicU32::new(0),
        }
    }
}

/// per-CPU 环（纯原子静态表——零 `static mut`、零 `unsafe`）。
static KLOG_RINGS: [KlogRing; KLOG_NCPUS] = [const { KlogRing::new() }; KLOG_NCPUS];

/// 单字节入本核环（uart_putc 挂点；任何上下文可调——任务/IRQ/panic 绕锁
/// 面，全程无锁、零 `unsafe`）。
#[inline]
pub fn put(c: u8) {
    let cpu = crate::smp::cpu_id().min(KLOG_NCPUS - 1); // 拓扑槽外防御：收敛尾槽
    let r = &KLOG_RINGS[cpu];
    // Wave 2E 修复 ARM64 弱序 Dekker 竞态：`depth.fetch_add(1, SeqCst)` 先于
    // `pos.fetch_add(1, SeqCst)`，配对 `read_since` 的 `pos.load(SeqCst)` + `depth.load(SeqCst)`，
    // 数学杜绝远端核读到新 `pos` 却仍见旧 `depth == 0` 从而拷出未初始化 `0x00` 字节。
    r.depth.fetch_add(1, Ordering::SeqCst);
    let slot = r.pos.fetch_add(1, Ordering::SeqCst) % KLOG_RING_SIZE;
    r.buf[slot].store(c, Ordering::Release);
    r.depth.fetch_sub(1, Ordering::Release);
}

/// op=0 只读稳定窗口：先从写位扣掉热尾，短请求再从稳定终点倒推起点。
const fn snapshot_range(pos: usize, limit: usize) -> (usize, usize) {
    const HOT_TAIL: usize = 128;
    let end = pos.saturating_sub(HOT_TAIL);
    let available = end - pos.saturating_sub(KLOG_RING_SIZE);
    let take = if limit < available { limit } else { available };
    (end - take, take)
}

const _: () = {
    assert!(snapshot_range(128, 1024).1 == 0);
    assert!(snapshot_range(129, 1024).0 == 0 && snapshot_range(129, 1024).1 == 1);
    assert!(snapshot_range(300, 4).0 == 168 && snapshot_range(300, 4).1 == 4);
    assert!(snapshot_range(KLOG_RING_SIZE + 3, KLOG_RING_SIZE).0 == 3);
    assert!(snapshot_range(KLOG_RING_SIZE + 3, KLOG_RING_SIZE).1 == KLOG_RING_SIZE - 128);
};

/// 快照读：稳定窗口内最新的 `out.len()` 字节，按旧→新序拷入 `out`，返回实拷数。
pub fn snapshot_into(cpu: usize, out: &mut [u8]) -> usize {
    let r = &KLOG_RINGS[cpu.min(KLOG_NCPUS - 1)];
    let pos = r.pos.load(Ordering::Acquire);
    let (start, take) = snapshot_range(pos, out.len());
    for (i, dst) in out[..take].iter_mut().enumerate() {
        *dst = r.buf[(start + i) % KLOG_RING_SIZE].load(Ordering::Relaxed);
    }
    take
}

/// 跟随读（0x84 op=5，开机双模式滚日志面的数据源——零 `unsafe`、零 UB）。
pub fn read_since(cpu: usize, cur: u64, out: &mut [u8]) -> (u64, usize, bool, u64) {
    let r = &KLOG_RINGS[cpu.min(KLOG_NCPUS - 1)];
    // 在途写者判定：pos 快照之后深度读回零，才说明 pos 以内的槽都已落字。
    let mut spins = 0u32;
    let pos = loop {
        let p = r.pos.load(Ordering::SeqCst);
        if r.depth.load(Ordering::SeqCst) == 0 {
            break p;
        }
        spins += 1;
        if spins >= 64 {
            return (cur, 0, false, p as u64);
        }
        core::hint::spin_loop();
    };
    let (new_cur, n, gap) =
        berry_telface::klog_follow::read_since_atomic(&r.buf, pos, cur as usize, out);
    (new_cur as u64, n, gap, pos as u64)
}
