//! berry-telface —— telemetry 行编码与聚合纯函数面（W3-Q10）。
//!
//! **动机**：遥测行的数值编码律此前散在 `kernel/src/telemetry.rs`（name_id
//! FNV-1a 哈希 / log2 延迟桶律 `63 - leading_zeros`）与 `kernel/src/user.rs`
//! （`benchwake_percentile` 分位秩——直方图桶 → 保守分位上界）里——host 测
//! 不可达（kernel 依赖 HAL global_asm，只 aarch64-unknown-none 可编），ktest
//! 只覆盖 boot 相。编码律的回归面（哈希稳定性、桶边界、分位秩单调、行格式
//! 不变量）需要一张 host 可测的**钉板**：本 crate 把这些纯函数按值域抽成
//! 单源 + 表驱动测试，`kernel` 侧消费同一函数（零第二实现——抽离即唯一
//! 事实源，非镜像；hdlface encode/decode 同款纪律）。
//!
//! 抽离面（与 kernel 侧逐字对齐，改这里的语义 = 改 kernel 行为）：
//! - [`name_id`]：任务名 → 稳定短 id（FNV-1a-32）——环条目 `prev`/`next`/
//!   `task_id` 与槽 `last_woken_id` 的编码器；**稳定性 = 跨 boot/跨编译器
//!   不变**（展示端反查名字表靠它，改算法 = 撕裂既有日志对照面）。
//! - [`HIST_BUCKETS`] 与 [`latency_bucket`]：R-0 唤醒延迟直方图的 log2 桶
//!   律（延迟 ∈ [2^i, 2^(i+1)) 归桶 i；0 归桶 0；≥ 2^63 归桶 63——无下溢
//!   无溢出）。
//! - [`bucket_upper_bound`]：桶 i 的保守分位上界（`1 << (i+1)`，顶桶
//!   `u64::MAX`——2^64 溢出防）。
//! - [`hist_percentile`]：直方图分位秩（最近秩 ceil(p·n/100) 的 log2 形
//!   ——user.rs `benchwake_percentile` 单源迁此；p50/p90/p99 消费）。
//! - [`WakesrcRow`] / [`wakesrc_row`]：G1.5 WAKESRC 单行的**字段序律**钉板
//!   （acct/T/U/R/L/I/K/P/X 九段 + U/P 三段形 `w/i/nw`、其余 `w/i` 两段
//!   形——行格式的字段序与段形是 smoke 收割正则的契约面，散拼一处错序
//!   即红一整轮 CI）。
//! - [`MemstatRec`] / [`TELEMETRY_OP_KLOG`] / [`TELEMETRY_OP_MEMSTAT`]：
//!   0x84 telemetry_open op 域的出参形状与 op 常量单源（遥测 v3 首件
//!   memstat 定长快照 40B——内核派发与 berry-sys 包装同引此，消内核/
//!   用户双写；add-only 扩路见 [`MemstatRec`] 注）。
//! - [`SwitchRec`]/[`WakeRec`]/[`RingsHdrV1`]/[`RingSegV1`] 与
//!   [`TELEMETRY_OP_RINGS`]：op=2 双族环快照的形状与常量单源（环读口刀
//!   ——自 kernel/src/telemetry.rs 迁此；头/段 LE 编解码纯函数与
//!   `ringmerge::fill_span` 旋转律同批，host 钉板）。
//! - [`WakeSrcRecV1`]/[`WsrcHdrV1`] 与 [`TELEMETRY_OP_WSRC`]：op=3
//!   WakeSrc 槽表纯镜像的形状与常量单源（槽表读口刀——40B 轻头＋
//!   128×64B 定长行，行号即源值零 src 域；kernel 原子壳同偏移镜像由
//!   cross-const assert 锁步；头/行 LE 编解码纯函数，host 钉板；
//!   berryctl powertop 消费）。
//! - [`ProcStatRecV1`]/[`ProcStatHdrV1`] 与 [`TELEMETRY_OP_PROCSTAT`]：
//!   op=4 全体在役任务快照的形状与常量单源（进程账读口 op4 刀——40B
//!   轻头＋40B 定宽行×行数动态、帽 128 满载 5160B 字面冻结；行粒度
//!   per-TASK；运行账三核心量真源 = TCB 四原子字段；头/行 LE 编解码
//!   纯函数，host 钉板；berryctl ps --json 与 bsh ps 消费）。
//! - [`ProcessStatsV1`] / [`PROCESS_STATS_VER`] / [`PROCESS_STATS_BYTES`]：
//!   0x64 process_stats（按进程聚合 stats 查询面 v1）的 56B 定宽单记录
//!   形状与常量单源（CPU/切换/唤醒/能耗四域先落，内存域 v1 恒 0 留窗；
//!   LE 编解码纯函数，host 钉板；berry-sys/berryctl 消费）。
//!
//! 与冻结面的关系：NR 表/派发面零触碰（0x84 op 域常量与出参形状是唯一
//! ABI 面，即上条单源项）；环/槽表的原子机械（seqlock 写方
//! 协议、fetch_min/max 序）不在此 crate（有状态并发面留 kernel——本面只
//! 钉「值怎么编码」的判定律，不钉「环怎么写」的机械）。
//!
//! 与 berry-chanface 的域界（W3-Q9 定谳）：chanface 钉 channel 队列侧
//! 判据；本 crate 钉 telemetry 编码侧——两 crate 域不重叠。

#![cfg_attr(not(test), no_std)]

// ---- name_id：FNV-1a-32 稳定哈希（单源：自 kernel/src/telemetry.rs 迁此，
// kernel 侧 `use berry_telface::name_id` 消费——原私有 fn 删除，零第二
// 实现）----

/// 任务名 → 稳定短 id（FNV-1a-32；0 = idle/boot 前，展示端反查靠名字表，
/// 环内只存定宽 id）。
///
/// 稳定契约：同名字恒同 id（offset basis 0x811c_9dc5 + prime 0x0100_0193，
/// 逐字节 xor-then-mul；空名 = basis 0x811c_9dc5 非 0——idle 判据靠名字表
/// 而非 id 值，此函数不承担语义判）。算法参数是**日志对照面的契约常量**
/// ——改动 = 既有串口日志/环内 id 全部失效，禁止。
#[inline]
pub fn name_id(name: &[u8]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for &b in name {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

// ---- R-0 直方图 log2 桶律（单源：自 kernel/src/telemetry.rs 迁此；
// WAKE_HIST_BUCKETS 常量 kernel 侧保留（telemetry.rs 静态数组长度承重），
// 桶函数与桶数语义在此钉板）----

/// log2 延迟桶数（桶 i 计延迟 ∈ [2^i, 2^(i+1)) 的唤醒次数；延迟 0（同刻
/// 醒）归桶 0，延迟 ≥ 2^63 归桶 63——打印端上界给 u64::MAX 防 2^64 溢出）。
pub const HIST_BUCKETS: usize = 64;

/// 延迟 → log2 桶下标（on_wake 写点律：lat=0 归桶 0；否则 idx = 63 −
/// leading_zeros——lat ≥ 1 ⇒ lz ≤ 63，lat ≥ 2^63 恰归桶 63，无下溢无溢出）。
#[inline]
pub fn latency_bucket(lat: u64) -> usize {
    if lat == 0 {
        0
    } else {
        63 - lat.leading_zeros() as usize
    }
}

/// 桶 i 的保守分位上界（桶 i 覆盖 [2^i, 2^(i+1))——上界 = 下一桶底；
/// 顶桶 i=63 的上界 = u64::MAX 而非 2^64（溢出防）。[`hist_percentile`] 的
/// 返回值即此——「分位是桶上界的保守近似」的诚实取舍单源。
#[inline]
pub fn bucket_upper_bound(idx: usize) -> u64 {
    if idx >= 63 {
        u64::MAX
    } else {
        1 << (idx + 1)
    }
}

/// 直方图分位（最近秩 ceil(p·n/100) 的 log2 形）：返回覆盖该秩的最小桶的
/// 保守上界。
///
/// 单源自 `kernel/src/user.rs::benchwake_percentile`（p50 = (1,2)、p90 =
/// (9,10)、p99 = (99,100) 消费）——`num/den` 有理数形避免浮点（no_std +
/// 确定性）。`sum(buckets) ≥ n ≥ target` 恒立时循环必命中；空直方图
/// （n=0 → target=0 → 首桶即命中）与溢出面（saturating_mul + 保守回
/// u64::MAX）的防御路径原样保留。
#[inline]
pub fn hist_percentile(buckets: &[u64], n: u64, num: u64, den: u64) -> u64 {
    let prod = n.saturating_mul(num);
    let target = prod / den + u64::from(prod % den != 0);
    let mut acc: u64 = 0;
    for (idx, &c) in buckets.iter().enumerate() {
        acc += c;
        if acc >= target {
            return bucket_upper_bound(idx);
        }
    }
    // 不可达（sum ≥ n ≥ target）；保守回 u64::MAX——打印路径非执法点。
    u64::MAX
}

// ---- G1.5 WAKESRC 行字段序律（user.rs watchdog 散拼 → 结构化钉板；
// kernel 侧暂按段序消费（拼行仍 uart 直写——PRINT_LOCK 窗内逐段 puts 是
// G43 契约），本类型钉「段序 + 段形」的判定律，防散拼错序）----

/// WAKESRC 单行九段快照（user.rs G1.5 块的快照面——T/U/R/L/I/K/P/X 八源
/// + acct 总账）。
///
/// 段形律：U（UART_RX）与 P（POWER_KEY）为三段形 `w/i/nw`（no_waiter 计
/// 数面），其余六段两段形 `w/i`——**段形与段序是 smoke 收割正则的契约**，
/// 错序/漏段即整轮 CI 红。字段名与 telemetry `WakeSrcSnapshot` 对齐（此
/// 处独立声明保持本 crate 零依赖）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WakesrcRow {
    /// 独立总账（Σ 全槽 wakes——守恒断言右侧）。
    pub acct: u64,
    /// TIMER（wakes, irq）。
    pub t: (u64, u64),
    /// UART_RX（wakes, irq, no_waiter）——三段形。
    pub u: (u64, u64, u64),
    /// SGI_RESCHED（wakes, irq）。
    pub r: (u64, u64),
    /// SGI_TLB（wakes, irq）。
    pub l: (u64, u64),
    /// IPC（wakes, irq=0——无 HAL 臂，恒两段形）。
    pub i: (u64, u64),
    /// KERNEL_BOOT（wakes, irq=0）。
    pub k: (u64, u64),
    /// POWER_KEY（wakes, irq, no_waiter）——三段形（boot 期快照恒 0/0/0，
    /// 注入期数值面由 `PWRKEY unowned n=` 行承载）。
    pub p: (u64, u64, u64),
    /// UNKNOWN（wakes, irq）。
    pub x: (u64, u64),
}

/// WAKESRC 行段序（钉板常量——消费侧拼行按此序，smoke 正则对齐）。
pub const WAKESRC_FIELD_ORDER: [&str; 9] =
    ["acct", "T", "U", "R", "L", "I", "K", "P", "X"];

/// 行形状自检（host 钉板 + kernel 侧拼行前断言面）：九段全在、U/P 三段形、
/// U/P 的 no_waiter 段位不与其余段混淆。
///
/// 空实现护栏：本函数钉「段序常量与段形声明一致」的元律——`U`/`P` 在
/// [`WAKESRC_FIELD_ORDER`] 的下标（2/7）与 `WakesrcRow` 字段序对齐，防止
/// 后续加段时错位。
pub fn wakesrc_row_shape_ok() -> bool {
    WAKESRC_FIELD_ORDER.len() == 9
        && WAKESRC_FIELD_ORDER[0] == "acct"
        && WAKESRC_FIELD_ORDER[2] == "U"
        && WAKESRC_FIELD_ORDER[7] == "P"
        && WAKESRC_FIELD_ORDER[8] == "X"
}

// ---- 0x84 op 域单源（遥测 v3 首件 memstat：形状与 op 常量——内核派发
// （syscall.rs）与 berry-sys 包装同引此，消内核/用户双写）----

/// 0x84 telemetry_open 的 op 域常量（单源）。0 = klog 快照（内核日志
/// 字节环——bsh dmesg 消费面）。
pub const TELEMETRY_OP_KLOG: u64 = 0;

/// 1 = memstat 定长快照（[`MemstatRec`] 40B——遥测 v3 首件）。演进注：
/// SwitchRec/WakeRec 环读口已落地 op=2（[`TELEMETRY_OP_RINGS`]）、槽表
/// 纯镜像 op=3（[`TELEMETRY_OP_WSRC`]）、全体在役任务快照 op=4
///（[`TELEMETRY_OP_PROCSTAT`]）；后续波次自 op=5 起按落地序取号，不预留
///（add-only 纪律下预留号无执法值——域外恒 -ENOTSUP 与未定义同形）。
pub const TELEMETRY_OP_MEMSTAT: u64 = 1;

/// memstat 定长快照（0x84 op=1 出参——`#[repr(C)]` ABI 形状 day-one 定
/// 型；字段全定宽 u64 对齐 8、LE 直拷，无 usize/bool——40B 整）。
///
/// 字段序 = 阅读序（总量 → 不可动 → 已用 → 可用 → VMO 账）：`free_pages`
/// 是读点派生域（装配方在单一致窗三元组上按 total − reserved − alloc
/// 派生——恒等式按构造闭合，消费方可自验）；`committed_pages` 与
/// `alloc_pages` 分窗读，运行窗两者无恒等式（静止窗恒 committed ≤
/// alloc）。
///
/// add-only 扩路（对外层四十年合同的 op 域版）：加字段 = 尾追新版本域
/// 或取新 op 值，禁改旧结构——旧调用方 len=40 恒收 40B v1 前缀，返回
/// 值自证所得。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct MemstatRec {
    /// 物理页总量（boot 构造窗定容常量，不随负载漂）。
    pub total_pages: u64,
    /// 保留页数（buddy RESERVED 对称水位——内核镜像/dtb 等，永不可分配）。
    pub reserved_pages: u64,
    /// 已分配页数（buddy allocated 水位——RESERVED 恒不计入）。
    pub alloc_pages: u64,
    /// 空闲页数（派生域：total − reserved − alloc）。
    pub free_pages: u64,
    /// VMO 已提交页数（per-page ledger 项数的全局聚合投影）。
    pub committed_pages: u64,
}
const _: () = assert!(core::mem::size_of::<MemstatRec>() == 40);

// ---- 0x84 op 域第三件：双族环快照形状与常量（环读口刀——SwitchRec/
// WakeRec 形状自 kernel/src/telemetry.rs 迁此单源〔挂账 1 断言补齐落点〕；
// 头/段定形＋LE 编解码纯函数。内核装配（telemetry.rs/syscall.rs）与
// berry-sys/berryctl 消费同引此，消内核/用户双写）----

/// 2 = 双族环快照（[`SwitchRec`] 切换环 + [`WakeRec`] 唤醒环——per-CPU
/// 四环一体导出，32B 轻头＋每环 24B 段描述符＋变长载荷）。演进注：后续
/// 波次自 op=5 起按落地序取号，不预留（add-only 纪律下预留号无执法值
/// ——域外恒 -ENOTSUP 与未定义同形）。
pub const TELEMETRY_OP_RINGS: u64 = 2;

/// 段族常量：切换环（`RingSegV1.family` 取值）。
pub const RING_FAMILY_SWITCH: u32 = 0;
/// 段族常量：唤醒环。
pub const RING_FAMILY_WAKE: u32 = 1;

/// 单条切换记录（自 kernel/src/telemetry.rs 迁此单源——数据域偏移零漂
/// vct@0/prev@8/next@12/kind@16/idle_next@17；补显式 `_pad` 尾垫
/// （WakeRec 惯例——防未来加字段撞匿名垫无声漂移），24B 整）。
///
/// add-only 扩路（同 [`MemstatRec`] 注）：加字段 = 尾追新版本域或取新
/// op 值，禁改旧结构——`_pad` 恒 0，旧调用方恒收 v1 前缀，返回值自证
/// 所得。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SwitchRec {
    /// 切换时刻 CNTVCT（原始周期数——换算 ns 需快照头 cntfrq，归消费方）。
    pub vct: u64,
    /// 切出任务 id（名字 FNV-1a-32；0 = idle/boot 前）。
    pub prev: u32,
    /// 切入任务 id。
    pub next: u32,
    /// 切换原因（SwitchKind 的 u8 编码全域 **0..=3**：0=Yield 1=Preempt
    /// 2=Exit 3=Block——四值齐；解码归消费方）。
    pub kind: u8,
    /// 切入是否为 idle 任务（repr(C) bool 1B 0/1 稳定——布局零漂移与
    /// 构造点语义零触优先）。
    pub idle_next: bool,
    /// 定宽对齐垫（ABI 演进保留，恒 0）。
    pub _pad: [u8; 6],
}
const _: () = assert!(core::mem::size_of::<SwitchRec>() == 24);

/// 唤醒原因 u8 编码（`WakeReason` 消费面子集——`Pending` 是入队初值，
/// 永不进环；出现即写路径 bug，读侧拒）。自 kernel/src/telemetry.rs 迁此
/// （telemetry.rs re-export 保 crate 内路径稳定——ktest/user.rs 消费点
/// 零改）。
pub const REASON_SIGNALED: u8 = 1;
/// Timeout 编码（见 [`REASON_SIGNALED`]）。
pub const REASON_TIMEOUT: u8 = 2;

/// 单条唤醒记录（自 kernel/src/telemetry.rs 迁此单源——字面零改：
/// vct@0/since_vct@8/wait_obj@16/task_id@24/reason@28/source@29/_pad@30，
/// 32B 整）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct WakeRec {
    /// 唤醒时刻 CNTVCT（减 `since_vct` = block→wake 延迟，原始周期数——
    /// 换算 ns 需快照头 cntfrq，归消费方）。
    pub vct: u64,
    /// 入睡时刻 CNTVCT（`block_current` 戳，与 deadline 同屏蔽窗填）。
    pub since_vct: u64,
    /// 等待对象标识（0 = 纯 sleep；非 0 = 对象地址——展示端反查归消费方）。
    pub wait_obj: u64,
    /// 被唤醒任务 id（名字 FNV-1a-32）。
    pub task_id: u32,
    /// 唤醒原因（[`REASON_SIGNALED`]/[`REASON_TIMEOUT`]）。
    pub reason: u8,
    /// 唤醒归因源（`WAKE_SRC_*`——环内恒 ∈ 6 真源，wake_check ⑤ 执法）。
    pub source: u8,
    /// 定宽对齐垫（ABI 演进保留，恒 0）。
    pub _pad: [u8; 2],
}
const _: () = assert!(core::mem::size_of::<WakeRec>() == 32);

/// 双族环快照头版本（v1 轻头——[`RingsHdrV1`]）。
pub const RINGS_SNAP_VER: u32 = 1;

/// 双族环快照头（0x84 op=2 出参前 32B——v1 轻头：砍 magic〔op 派发＋
/// 单源形状已定身份〕、砍 slept_ns/suspend_count〔电源域字段挂起刀再立
/// ——冻结恒 0 = 伪 ABI 教训〕、砍 generation〔其语义挂烘焙一致像，逐环
/// 窗语义无执法值——随挂账 8 统一裁决另立〕）。
///
/// `hdr_bytes` 是头尾追扩形锚：未来加字段走头尾追，旧消费方按自述跳到
/// 段区；`cntfrq` 是消费方 vct→ns 换算唯一源（公约 5 归消费方但因子
/// 内核给，防硬编码伪 ABI）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct RingsHdrV1 {
    /// 版本（= [`RINGS_SNAP_VER`]）。
    pub version: u32,
    /// 头字节数（= 32——头尾追扩形锚，消费方按此跳到段区）。
    pub hdr_bytes: u32,
    /// CNTFRQ（vct→ns 换算因子——vct 域换算的唯一真源）。
    pub cntfrq: u64,
    /// 环容量（每环槽数——V1 几何 64）。
    pub ring_len: u64,
    /// CPU 数（V1 几何 2；消费方按此自适应段数 = 2×族数）。
    pub ring_cpus: u64,
}
const _: () = assert!(core::mem::size_of::<RingsHdrV1>() == 32);

/// 每环段描述符（24B——**紧随其窗口读落笔** ⇒ counts 恒真：count 是实拷
/// 条数非预探测值，两遍探测法的「头 counts 可撒谎」面结构性不存在）。
///
/// `count` 三态算术可区分：空（`total==0`）／降级（`total>0 ∧ count==0`
/// ∧ 余量足——64 次重试上界后读窗不稳的诚实弃段）／截尾（余量尽，返回
/// 值自证）。丢包可派生 `total − min(total, ring_len)`（轮转淘汰数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct RingSegV1 {
    /// 段族（[`RING_FAMILY_SWITCH`]/[`RING_FAMILY_WAKE`]）。
    pub family: u32,
    /// CPU 序号（0..ring_cpus）。
    pub cpu: u32,
    /// 该环累计写入数（单调不减——写方限本核）。
    pub total: u64,
    /// 段内实含条数（三态见类型注）。
    pub count: u32,
    /// 条目字节宽自述（24/32——消费方按此步进条目区）。
    pub rec_size: u32,
}
const _: () = assert!(core::mem::size_of::<RingSegV1>() == 24);

/// V1 几何：每环槽数（kernel `RING_LEN`/`WAKE_RING_LEN` cross-const
/// assert 同值钉死——拓扑真化/扩容 = 几何 MAJOR 走新 op 值纪律，双改由
/// 断言强制同批）。
pub const TELEMETRY_RINGS_V1_RING_LEN: usize = 64;

/// V1 几何：CPU 数（kernel `NCPUS` cross-const assert 同值钉死）。
pub const TELEMETRY_RINGS_V1_CPUS: usize = 2;

/// V2 几何：CPU 数（Wave 2BP 起 16 核全域；V1 op=2 保持 2 核 ABI 冻结，
/// V2 走新 op 值 [`TELEMETRY_OP_RINGS_V2`]——同布局、版本 2、头自述
/// `ring_cpus=16`）。
pub const TELEMETRY_RINGS_V2_CPUS: usize = 16;

/// V2 双族环快照头版本（布局与 V1 同形——32B 轻头；`version=2`、
/// `ring_cpus=16` 是唯一差异）。
pub const RINGS_SNAP_VER_V2: u32 = 2;

/// op=7 双族环快照 V2（16 核全域读口——Wave 2BP 起；add-only 取号，
/// 与 op=5/6 不撞）。
pub const TELEMETRY_OP_RINGS_V2: u64 = 7;

/// op=2 快照满载上界（**字面冻结**：32 头 + 4×24 段 + 2×64×24 切换 +
/// 2×64×32 唤醒——不随 size_of 动；变长填充下实写由返回值自证，本值是
/// 内核 stage 与调用方缓冲的容量下界参考）。
pub const TELEMETRY_RINGS_MAX: usize = 7296;

/// op=7 V2 快照满载上界（16 核全域：32 头 + 2×16×24 段 +
/// 16×64×24 切换 + 16×64×32 唤醒；变长填充返回值自证，本值是内核
/// stage 与调用方缓冲的容量下界参考）。
pub const TELEMETRY_RINGS_V2_MAX: usize = core::mem::size_of::<RingsHdrV1>()
    + 2 * TELEMETRY_RINGS_V2_CPUS * core::mem::size_of::<RingSegV1>()
    + TELEMETRY_RINGS_V2_CPUS * TELEMETRY_RINGS_V1_RING_LEN
        * (core::mem::size_of::<SwitchRec>() + core::mem::size_of::<WakeRec>());

// ---- 头/段 LE 编解码纯函数（host 钉板 round-trip；kernel 装配与
// berryctl 解析同引此单源。条目（SwitchRec/WakeRec）按域偏移 LE 手解/
// 手装——memstat 臂同款，不在本面）----

/// 头 32B LE 编码（[`RingsHdrV1`] → 字节流）。
pub fn rings_hdr_write(h: &RingsHdrV1, out: &mut [u8; 32]) {
    out[0..4].copy_from_slice(&h.version.to_le_bytes());
    out[4..8].copy_from_slice(&h.hdr_bytes.to_le_bytes());
    out[8..16].copy_from_slice(&h.cntfrq.to_le_bytes());
    out[16..24].copy_from_slice(&h.ring_len.to_le_bytes());
    out[24..32].copy_from_slice(&h.ring_cpus.to_le_bytes());
}

/// 头 32B LE 解码（字节流 → [`RingsHdrV1`]；字段合法性归调用方）。
pub fn rings_hdr_read(buf: &[u8; 32]) -> RingsHdrV1 {
    RingsHdrV1 {
        version: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        hdr_bytes: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
        cntfrq: u64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]),
        ring_len: u64::from_le_bytes([
            buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
        ]),
        ring_cpus: u64::from_le_bytes([
            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
        ]),
    }
}

/// 段描述符 24B LE 编码（[`RingSegV1`] → 字节流）。
pub fn ring_seg_write(s: &RingSegV1, out: &mut [u8; 24]) {
    out[0..4].copy_from_slice(&s.family.to_le_bytes());
    out[4..8].copy_from_slice(&s.cpu.to_le_bytes());
    out[8..16].copy_from_slice(&s.total.to_le_bytes());
    out[16..20].copy_from_slice(&s.count.to_le_bytes());
    out[20..24].copy_from_slice(&s.rec_size.to_le_bytes());
}

/// 段描述符 24B LE 解码（字节流 → [`RingSegV1`]；字段合法性归调用方）。
pub fn ring_seg_read(buf: &[u8; 24]) -> RingSegV1 {
    RingSegV1 {
        family: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        cpu: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
        total: u64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]),
        count: u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]),
        rec_size: u32::from_le_bytes([buf[20], buf[21], buf[22], buf[23]]),
    }
}

// ---- 0x84 op 域第四件：WakeSrc 槽表纯镜像形状与常量（槽表读口刀——
// 40B 轻头 WsrcHdrV1＋128×64B 定长平数据镜像 WakeSrcRecV1；行号即源值
// 零 src 域〔值直索引 0..=0x7F 槽域单源 berry-wsrcface〕。内核装配
//（telemetry.rs/syscall.rs）与 berry-sys/berryctl powertop 消费同引此，
// 消内核/用户双写）----

/// 3 = WakeSrc 槽表全表纯镜像（[`WsrcHdrV1`] 40B 轻头＋[`WakeSrcRecV1`]
/// 128 行——行号即源值）。演进注：后续波次自 op=5 起按落地序取号，不预留
///（add-only 纪律下预留号无执法值——域外恒 -ENOTSUP 与未定义同形）。
pub const TELEMETRY_OP_WSRC: u64 = 3;

/// 槽表快照头版本（v1 轻头——[`WsrcHdrV1`]）。
pub const WSRC_SNAP_VER: u32 = 1;

/// 单槽平数据镜像行（0x84 op=3 出参条目——`#[repr(C)]` 64B 定宽；与内核
/// 原子壳 `WakeSrcRec`〔kernel/src/telemetry.rs〕**同偏移镜像**：十字段
/// 逐偏移由 kernel 侧 cross-const assert 钉死（插字段/错序即编译红），
/// 本面 size/align const 断言＋host shape_pinned 再钉一层）。
///
/// 不含 `src` 域：**行号即源值**（值直索引 0..=0x7F——槽数与钳位单源
/// berry-wsrcface，头 slots/rec_size 自述几何）。`first_ts` 哨兵语义随形
///（`u64::MAX` = 未触——内核 fetch_min 写序的镜像）；`ts_domain`/`_pad`
/// 是 v1 冻结保留域（内核侧恒 0 **普通字节非原子**——如实标注：无写点、
/// 镜像照拷即尽，v2 SLEPT 双钟域挂账）。数据域 60B＋repr(C) 对齐垫＝64B
/// 整（显式 `_pad`@55..60＋隐式尾垫 60..64——编解码垫区写零）。
///
/// add-only 扩路（同 [`MemstatRec`] 注）：加字段 = 尾追新版本域或取新
/// op 值，禁改旧结构——旧调用方按头 `hdr_bytes`/`rec_size` 自述走读，
/// 返回值自证所得；**条目形变跨大改走新 op 值纪律**。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct WakeSrcRecV1 {
    /// 本源唤醒事件数（单调族——on_wake fetch_add）。
    pub wakes: u64,
    /// 本源 IRQ 到达数（单调族——TIMER/UART 到达点 fetch_add；SGI×2/
    /// UNKNOWN = G1.5 boot 尾单点并账 store）。
    pub irq_count: u64,
    /// 到达而无等待者（单调族——UART 良性竞态 / POWER_KEY 结构性无主）。
    pub no_waiter: u64,
    /// 首次唤醒时刻 CNTVCT（哨兵 `u64::MAX` = 未触——单调族 fetch_min）。
    pub first_ts: u64,
    /// 最近唤醒时刻（单调族 fetch_max）。
    pub last_ts: u64,
    /// 最近 IRQ 到达/ack 戳（非单调族——定宽 store，可旧可新不撕）。
    pub last_ack_ts: u64,
    /// 最近被唤醒任务 id（非单调族——名字 FNV-1a-32）。
    pub last_woken_id: u32,
    /// 分类/sticky 位（单调族 fetch_or——`WSRC_F_*` 位面单源 wsrcface）。
    pub flags: u16,
    /// 时戳域（v1 恒 0 = CNTVCT 单域；冻结保留）。
    pub ts_domain: u8,
    /// 定宽垫（ABI 演进保留，恒 0——编码垫区写零）。
    pub _pad: [u8; 5],
}
const _: () = assert!(core::mem::size_of::<WakeSrcRecV1>() == 64);
const _: () = assert!(core::mem::align_of::<WakeSrcRecV1>() == 8);

/// 槽表快照头（0x84 op=3 出参前 40B——v1 轻头；砍 magic〔memstat/rings
/// 双判例：op 派发＋单源形状已定身份〕）。
///
/// `hdr_bytes` 是头尾追扩形锚（同 [`RingsHdrV1`]）；`slots`/`rec_size`
/// 自述几何（消费方自适应行数与条目步进——跨版本走读锚，op=2 `RingSegV1`
/// rec_size 判例）；`cntfrq` 是 vct→ns 换算唯一源（rings 头同款）；
/// `now_vct` 是快照时刻 CNTVCT（差分区间时钟锚＋安静时长分母——装配序
/// 保证 ≥ 任一行内时戳：行读毕后取，CNTVCT 单调律）；`wake_acct_n` 是
/// 独立总账（守恒自验右侧——装配序保证瞬态 Σ行wakes ≥ 本值：N 先读
/// Acquire，写序「槽先 N 末位 Release」的读者侧对偶）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct WsrcHdrV1 {
    /// 版本（= [`WSRC_SNAP_VER`]）。
    pub version: u32,
    /// 头字节数（= 40——头尾追扩形锚，消费方按此跳到行区）。
    pub hdr_bytes: u32,
    /// 槽数（= 128——行号即源值，消费方自适应行数）。
    pub slots: u32,
    /// 条目字节宽自述（= 64——消费方按此步进行区）。
    pub rec_size: u32,
    /// CNTFRQ（vct→ns 换算因子——vct 域换算的唯一真源）。
    pub cntfrq: u64,
    /// 快照时刻 CNTVCT（行读毕后取 ⇒ ≥ 任一行内**真实**时戳——未触槽 first_ts 的 u64::MAX 哨兵域排除，审查 note 修）。
    pub now_vct: u64,
    /// 唤醒记账独立总账（N 先读 ⇒ 瞬态 Σ行wakes ≥ 本值）。
    pub wake_acct_n: u64,
}
const _: () = assert!(core::mem::size_of::<WsrcHdrV1>() == 40);

/// V1 几何：槽表槽数（kernel `WAKE_SRC_SLOTS` cross-const assert 同值钉死
///——槽域双改由断言强制同批；值域单源 berry-wsrcface `SLOTS`，本常量钉
/// 快照几何面）。
pub const WSRC_TABLE_V1_SLOTS: usize = 128;

/// V1 几何：单槽行宽（kernel `WakeSrcRec` size cross-const assert 同值
/// 钉死——条目形变跨大改走新 op 值纪律）。
pub const WSRC_TABLE_V1_REC: usize = 64;

/// op=3 快照满载上界（**字面冻结**：40 头 + 128×64 行——不随 size_of 动，
/// [`TELEMETRY_RINGS_MAX`] 判例；全表定长镜像恒整表导出，变长仅整行
/// 截尾、返回值 40+行数×64 自证）。
pub const TELEMETRY_WSRC_MAX: usize = 8232;

// ---- 头/行 LE 编解码纯函数（host 钉板 round-trip；kernel 装配与
// berryctl powertop 解析同引此单源。垫区写零〔规范化编码〕、读方垫区
// 不验——rings_hdr_write/read 判例）----

/// 行 64B LE 编码（[`WakeSrcRecV1`] → 字节流；垫区写零——显式 `_pad`
/// @55..60 与 repr(C) 隐式尾垫 @60..64 恒落零字节，字段域照值）。
pub fn wsrc_row_write(r: &WakeSrcRecV1, out: &mut [u8; 64]) {
    out[0..8].copy_from_slice(&r.wakes.to_le_bytes());
    out[8..16].copy_from_slice(&r.irq_count.to_le_bytes());
    out[16..24].copy_from_slice(&r.no_waiter.to_le_bytes());
    out[24..32].copy_from_slice(&r.first_ts.to_le_bytes());
    out[32..40].copy_from_slice(&r.last_ts.to_le_bytes());
    out[40..48].copy_from_slice(&r.last_ack_ts.to_le_bytes());
    out[48..52].copy_from_slice(&r.last_woken_id.to_le_bytes());
    out[52..54].copy_from_slice(&r.flags.to_le_bytes());
    out[54] = r.ts_domain;
    out[55..64].fill(0);
}

/// 行 64B LE 解码（字节流 → [`WakeSrcRecV1`]；垫区不验——照拷字段域，
/// 字段合法性归调用方）。
pub fn wsrc_row_read(buf: &[u8; 64]) -> WakeSrcRecV1 {
    WakeSrcRecV1 {
        wakes: u64::from_le_bytes([
            buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
        ]),
        irq_count: u64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]),
        no_waiter: u64::from_le_bytes([
            buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
        ]),
        first_ts: u64::from_le_bytes([
            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
        ]),
        last_ts: u64::from_le_bytes([
            buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
        ]),
        last_ack_ts: u64::from_le_bytes([
            buf[40], buf[41], buf[42], buf[43], buf[44], buf[45], buf[46], buf[47],
        ]),
        last_woken_id: u32::from_le_bytes([buf[48], buf[49], buf[50], buf[51]]),
        flags: u16::from_le_bytes([buf[52], buf[53]]),
        ts_domain: buf[54],
        _pad: [buf[55], buf[56], buf[57], buf[58], buf[59]],
    }
}

/// 头 40B LE 编码（[`WsrcHdrV1`] → 字节流；无垫区——数据域恰 40B 整）。
pub fn wsrc_hdr_write(h: &WsrcHdrV1, out: &mut [u8; 40]) {
    out[0..4].copy_from_slice(&h.version.to_le_bytes());
    out[4..8].copy_from_slice(&h.hdr_bytes.to_le_bytes());
    out[8..12].copy_from_slice(&h.slots.to_le_bytes());
    out[12..16].copy_from_slice(&h.rec_size.to_le_bytes());
    out[16..24].copy_from_slice(&h.cntfrq.to_le_bytes());
    out[24..32].copy_from_slice(&h.now_vct.to_le_bytes());
    out[32..40].copy_from_slice(&h.wake_acct_n.to_le_bytes());
}

/// 头 40B LE 解码（字节流 → [`WsrcHdrV1`]；字段合法性归调用方）。
pub fn wsrc_hdr_read(buf: &[u8; 40]) -> WsrcHdrV1 {
    WsrcHdrV1 {
        version: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        hdr_bytes: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
        slots: u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
        rec_size: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
        cntfrq: u64::from_le_bytes([
            buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
        ]),
        now_vct: u64::from_le_bytes([
            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
        ]),
        wake_acct_n: u64::from_le_bytes([
            buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
        ]),
    }
}

// ---- 0x84 op 域第五件：全体在役任务快照形状与常量（进程账读口 op4 刀
// ——40B 轻头 ProcStatHdrV1＋定宽 40B 行 ProcStatRecV1×行数动态、帽 128
// 行满载 5160B 字面冻结。行粒度 = per-TASK（任务集三并集 SLEEPQ+RQ0+RQ1
// 是 freeze/kill 在册枚举面；Process 无全局表可枚举）。运行账三核心量
//（cpu_ticks/switches/wakes）真源 = TCB 四原子字段（sched 侧切点/醒点
// 充账——「既有账本聚合」在零真源域=立第一源）。内核装配
//（telemetry.rs/syscall.rs）与 berry-sys/berryctl/bsh 消费同引此，消
// 内核/用户双写）----

/// 4 = 全体在役任务快照（[`ProcStatHdrV1`] 40B 轻头＋[`ProcStatRecV1`]
/// 40B 定宽行×行数动态——Blocked+Ready+Running 全体在役任务）。
/// 演进注：后续波次自 op=5 起按落地序取号，不预留（add-only 纪律下
/// 预留号无执法值——域外恒 -ENOTSUP 与未定义同形）。
pub const TELEMETRY_OP_PROCSTAT: u64 = 4;

/// 任务快照头版本（v1 轻头——[`ProcStatHdrV1`]）。
pub const PROCSTAT_SNAP_VER: u32 = 1;

/// 行帽（**字面冻结**：现实负载 ~20-40 任务的 3-6 倍余量；超帽 = seen>
/// rows 诚实截断〔「截断的表是谎言表」对冲——seen 恒真〕，升档走 PATCH
/// 级字面滚＋算术恒等测同批）。
pub const PROCSTAT_ROWS_CAP: usize = 128;

/// 单任务运行账行（0x84 op=4 出参条目——`#[repr(C)]` 40B 定宽，数据域
/// 恰 40B 整无垫）。
///
/// 字段面：`comm` 任务名零垫截 8（psproto NAME_MAX=8 同帽——**同名撞
/// 不可区分**：EL0 造进程任务名恒 user_child、行键只许 comm+name_id
/// 〔内核零任务号真源，拍脑袋发明 pid 进 ABI = 冻结假域——真 pid 面留
/// cli-suite/procfs 刀〕）；`name_id` 环对照契约常量（[`name_id`] 同源
/// ——同名录可撞）；`state` 序数 0=Ready/1=Running/2=Blocked/3=Exited
///（3 结构性不出现——Exited 瞬态在 REAPQ 不在三并集面，保留枚举完备）；
/// `kern` 1=内核任务（proc_tag==0 ∧ pinned==0）；`cpu_ticks` 累计在核
/// CNTVCT 周期（v1 诚实口径 = 墙钟在核时长含 IRQ 屏蔽窗；**在跑段未
/// 结算 = 落后至最近切点的诚实上界**——对核 EL0 在跑任务的本段时长未
/// 入账，差分消费单调自愈；ns 换算归消费方〔头 cntfrq 唯一源〕）；
/// `switches` 累计让出 CPU 次数（yield/抢占/睡眠/退出/park 五形——与
/// 全局 SWITCHES 13 位口径对齐非 SWITCHES_TT 窄口径）；`wakes` 累计
/// 唤醒次数（Signaled+Timeout 双因合计）。
///
/// add-only 扩路（同 [`MemstatRec`] 注）：加字段 = 尾追新版本域或取新
/// op 值，禁改旧结构——旧调用方按头 `hdr_bytes`/`rec_size` 自述走读，
/// 返回值自证所得。
/// `ProcStatRecV1.state` 低 4 位——状态序数掩码。
pub const PROC_STATE_MASK: u8 = 0x0F;
/// `ProcStatRecV1.state` 高 4 位——phase 偏移。
pub const PROC_PHASE_SHIFT: u8 = 4;
/// 状态序数（低 4 位）。
pub const fn proc_state_of(state_byte: u8) -> u8 {
    state_byte & PROC_STATE_MASK
}
/// AI 负载阶段类（高 4 位）——0 None。
pub const fn proc_phase_of(state_byte: u8) -> u8 {
    state_byte >> PROC_PHASE_SHIFT
}
/// 装配（内核 telemetry 用）：`state | phase << 4`。
pub const fn proc_state_pack(state_code: u8, phase: u8) -> u8 {
    (state_code & PROC_STATE_MASK) | ((phase & 0x0F) << PROC_PHASE_SHIFT)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ProcStatRecV1 {
    /// 任务名（零垫截 8——`Task.name` 前 8 字节）。
    pub comm: [u8; 8],
    /// 名字 FNV-1a-32（环对照契约常量——同 [`name_id`]）。
    pub name_id: u32,
    /// 低 4 位 = 状态序数（0=Ready/1=Running/2=Blocked/3=Exited——3 不在面）；
    /// **高 4 位 = AI 负载阶段类**（K4 刀 1 的 `Task.phase`——0 None / 1 Compute / 2 MemoryBound /
    /// 3 IoBound / 4 Display，低 3 位够用）。v1 时高 4 位恒 0——消费方读 `state & PROC_STATE_MASK`
    /// 与旧完全一致。解码用 [`proc_state_of`]/[`proc_phase_of`]。
    pub state: u8,
    /// 1 = 内核任务（proc_tag==0 ∧ pinned==0）。
    pub kern: u8,
    /// 归属核（home CPU）。
    pub home_cpu: u8,
    /// intent 有效档（intent_effective——u8 越小档越高，编码单源
    /// berry-intface）。
    pub intent: u8,
    /// 累计在核 CNTVCT 周期（在跑段未结算 = 诚实上界；ns 换算归消费方）。
    pub cpu_ticks: u64,
    /// 累计让出 CPU 次数（五形全计）。
    pub switches: u64,
    /// 累计唤醒次数（双因合计）。
    pub wakes: u64,
}
const _: () = assert!(core::mem::size_of::<ProcStatRecV1>() == 40);
const _: () = assert!(core::mem::align_of::<ProcStatRecV1>() == 8);

/// 任务快照头（0x84 op=4 出参前 40B——v1 轻头；砍 magic〔memstat/rings/
/// wsrc 三判例〕、砍 generation〔RingsHdrV1 判例直移——同窗一致快照下
/// 无执法值〕）。
///
/// `hdr_bytes` 是头尾追扩形锚（同 [`RingsHdrV1`]/[`WsrcHdrV1`]）；
/// `rec_size` 行步进自述（跨版本走读锚，[`RingSegV1`] 判例）；`rows`/
/// `seen` 双自证——seen=遍历命中数恒真，**seen>rows = 帽截断诚实对冲**
///（截尾契约 = 余量整 40B 行分、不足一行即止）；`cntfrq` 是 vct→ns 换算
/// 唯一源（rings/wsrc 头同款）；`now_vct` 是快照时刻 CNTVCT（差分区间
/// 时钟锚——行读毕后取 ⇒ 头锚时序）。@20..24 对齐垫编码写零。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ProcStatHdrV1 {
    /// 版本（= [`PROCSTAT_SNAP_VER`]）。
    pub version: u32,
    /// 头字节数（= 40——头尾追扩形锚，消费方按此跳到行区）。
    pub hdr_bytes: u32,
    /// 行步进自述（= 40——消费方按此步行区）。
    pub rec_size: u32,
    /// 实发行数（≤ seen——截断时 < seen）。
    pub rows: u32,
    /// 遍历命中数（恒真——seen>rows 即截断自证）。
    pub seen: u32,
    /// CNTFRQ（vct→ns 换算因子——cpu_ticks 周期原值换算的唯一真源）。
    pub cntfrq: u64,
    /// 快照时刻 CNTVCT（行读毕后取——差分区间时钟锚）。
    pub now_vct: u64,
}
const _: () = assert!(core::mem::size_of::<ProcStatHdrV1>() == 40);

/// op=4 快照满载上界（**字面冻结**：40 头 + 128×40 行——不随 size_of 动，
/// [`TELEMETRY_RINGS_MAX`]/[`TELEMETRY_WSRC_MAX`] 判例；变长填充下实写
/// 由返回值自证，本值是内核 stage 与调用方缓冲的容量下界参考）。
pub const TELEMETRY_PROCSTAT_MAX: usize = 5160;

// ---- 头/行 LE 编解码纯函数（host 钉板 round-trip；kernel 装配与
// berryctl/bsh 解析同引此单源。垫区写零〔规范化编码〕、读方垫区不验
//——wsrc_hdr/wsrc_row 判例）----

/// 行 40B LE 编码（[`ProcStatRecV1`] → 字节流；数据域恰 40B 整无垫）。
pub fn procstat_row_write(r: &ProcStatRecV1, out: &mut [u8; 40]) {
    out[0..8].copy_from_slice(&r.comm);
    out[8..12].copy_from_slice(&r.name_id.to_le_bytes());
    out[12] = r.state;
    out[13] = r.kern;
    out[14] = r.home_cpu;
    out[15] = r.intent;
    out[16..24].copy_from_slice(&r.cpu_ticks.to_le_bytes());
    out[24..32].copy_from_slice(&r.switches.to_le_bytes());
    out[32..40].copy_from_slice(&r.wakes.to_le_bytes());
}

/// 行 40B LE 解码（字节流 → [`ProcStatRecV1`]；字段合法性归调用方）。
pub fn procstat_row_read(buf: &[u8; 40]) -> ProcStatRecV1 {
    ProcStatRecV1 {
        comm: [
            buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
        ],
        name_id: u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
        state: buf[12],
        kern: buf[13],
        home_cpu: buf[14],
        intent: buf[15],
        cpu_ticks: u64::from_le_bytes([
            buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
        ]),
        switches: u64::from_le_bytes([
            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
        ]),
        wakes: u64::from_le_bytes([
            buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
        ]),
    }
}

/// 头 40B LE 编码（[`ProcStatHdrV1`] → 字节流；@20..24 对齐垫写零——
/// repr(C) u32×5 后 u64 对齐垫，编码侧规范化）。
pub fn procstat_hdr_write(h: &ProcStatHdrV1, out: &mut [u8; 40]) {
    out[0..4].copy_from_slice(&h.version.to_le_bytes());
    out[4..8].copy_from_slice(&h.hdr_bytes.to_le_bytes());
    out[8..12].copy_from_slice(&h.rec_size.to_le_bytes());
    out[12..16].copy_from_slice(&h.rows.to_le_bytes());
    out[16..20].copy_from_slice(&h.seen.to_le_bytes());
    out[20..24].fill(0);
    out[24..32].copy_from_slice(&h.cntfrq.to_le_bytes());
    out[32..40].copy_from_slice(&h.now_vct.to_le_bytes());
}

/// 头 40B LE 解码（字节流 → [`ProcStatHdrV1`]；垫区不验——字段合法性归
/// 调用方）。
pub fn procstat_hdr_read(buf: &[u8; 40]) -> ProcStatHdrV1 {
    ProcStatHdrV1 {
        version: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        hdr_bytes: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
        rec_size: u32::from_le_bytes([buf[8], buf[9], buf[10], buf[11]]),
        rows: u32::from_le_bytes([buf[12], buf[13], buf[14], buf[15]]),
        seen: u32::from_le_bytes([buf[16], buf[17], buf[18], buf[19]]),
        cntfrq: u64::from_le_bytes([
            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
        ]),
        now_vct: u64::from_le_bytes([
            buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
        ]),
    }
}

// ---- 0x64 process_stats（CP-14 stats 查询面 v1——按进程聚合的运行账快照；
// 56B 定宽单记录。CPU/切换/唤醒/能耗四域先落，内存域 v1 恒 0 留窗
//（per-process VMO 聚合面归后续刀）；`rsv` 全零。编码/解码与尺寸常量
// 单源在此，内核派发与 berry-sys 包装同引——add-only 扩路 = 尾追新版本
// 域或取新号，禁改旧结构）----

/// 0x64 `process_stats` 出参版本（v1）。
pub const PROCESS_STATS_VER: u32 = 1;

/// 0x64 `process_stats` 出参字节数（v1 = 56B——`repr(C)` 8B 对齐整）。
pub const PROCESS_STATS_BYTES: usize = 56;

/// 按进程聚合的运行账快照（0x64 `process_stats` 出参——`#[repr(C)]` 56B 定宽）。
///
/// 字段面：
/// - `version`：= [`PROCESS_STATS_VER`]（消费方按此走读，add-only 扩路锚）；
/// - `live_threads`：进程当前活线程数（Process.live_threads 原样透出）；
/// - `cpu_ticks`：该进程全体在役任务的累计在核 CNTVCT 周期（Task.cpu_ticks
///   Σ——「在跑段未结算 = 诚实上界」口径与 op=4 行级一致；ns 换算归消费方）；
/// - `switches`：累计让出 CPU 次数（Task.switches Σ——五形全计）；
/// - `wakes`：累计唤醒次数（Task.wakes Σ——Signaled+Timeout 双因合计）；
/// - `energy_uj`：累计物理能耗（Task.energy_uj Σ——Scheduler v2.1 能耗
///   归因账；QEMU 无 PMU 时恒 0，真机起有数）；
/// - `mem_bytes`：本表在册 VMO 的**去重后已提交字节和**（duplicate/别名
///   槽按 ObjRef 指针去重；MMIO 窗口恒全量已提交；匿名/连续账按
///   `slot_pfn != 0` 计——Wave 2CR 起有数）；
/// - `rsv`：保留零（add-only 扩路锚）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct ProcessStatsV1 {
    /// 版本（= [`PROCESS_STATS_VER`]）。
    pub version: u32,
    /// 进程当前活线程数。
    pub live_threads: u32,
    /// 累计在核 CNTVCT 周期（Σ Task.cpu_ticks）。
    pub cpu_ticks: u64,
    /// 累计让出 CPU 次数（Σ Task.switches）。
    pub switches: u64,
    /// 累计唤醒次数（Σ Task.wakes）。
    pub wakes: u64,
    /// 累计物理能耗（Σ Task.energy_uj；QEMU 恒 0）。
    pub energy_uj: u64,
    /// 本表在册 VMO 的去重后已提交字节和（Wave 2CR 起有数）。
    pub mem_bytes: u64,
    /// 保留零。
    pub rsv: u64,
}
const _: () = assert!(core::mem::size_of::<ProcessStatsV1>() == 56);
const _: () = assert!(core::mem::align_of::<ProcessStatsV1>() == 8);

/// 56B LE 编码（[`ProcessStatsV1`] → 字节流；数据域恰 56B 整无垫）。
pub fn process_stats_write(s: &ProcessStatsV1, out: &mut [u8; 56]) {
    out[0..4].copy_from_slice(&s.version.to_le_bytes());
    out[4..8].copy_from_slice(&s.live_threads.to_le_bytes());
    out[8..16].copy_from_slice(&s.cpu_ticks.to_le_bytes());
    out[16..24].copy_from_slice(&s.switches.to_le_bytes());
    out[24..32].copy_from_slice(&s.wakes.to_le_bytes());
    out[32..40].copy_from_slice(&s.energy_uj.to_le_bytes());
    out[40..48].copy_from_slice(&s.mem_bytes.to_le_bytes());
    out[48..56].copy_from_slice(&s.rsv.to_le_bytes());
}

/// 56B LE 解码（字节流 → [`ProcessStatsV1`]；字段合法性归调用方）。
pub fn process_stats_read(buf: &[u8; 56]) -> ProcessStatsV1 {
    ProcessStatsV1 {
        version: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        live_threads: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
        cpu_ticks: u64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]),
        switches: u64::from_le_bytes([
            buf[16], buf[17], buf[18], buf[19], buf[20], buf[21], buf[22], buf[23],
        ]),
        wakes: u64::from_le_bytes([
            buf[24], buf[25], buf[26], buf[27], buf[28], buf[29], buf[30], buf[31],
        ]),
        energy_uj: u64::from_le_bytes([
            buf[32], buf[33], buf[34], buf[35], buf[36], buf[37], buf[38], buf[39],
        ]),
        mem_bytes: u64::from_le_bytes([
            buf[40], buf[41], buf[42], buf[43], buf[44], buf[45], buf[46], buf[47],
        ]),
        rsv: u64::from_le_bytes([
            buf[48], buf[49], buf[50], buf[51], buf[52], buf[53], buf[54], buf[55],
        ]),
    }
}

// ---- W3-Q81：环读面（双流 vct 归并/帽律）分模块——见 ringmerge.rs ----
pub mod ringmerge;

// ---- 开机双模式（契约 2026-11-30 §6.2）：0x84 op=5 klog 跟随读、op=6 开机
// 事件环读——op 号、缓冲头形状、记录编解码与两段纯算法单源（内核派发与
// berry-sys 包装同引；HAL `klog_ring::read_since` 只留原子读壳，算法在此
// host 钉板）。add-only 取号：op=5 归滚日志模式（design-verbose-plumbing-v2
// §3.2）、op=6 归事件环读口（design-arch-v2 §2.2），两稿不撞号。----

/// 5 = klog 跟随读（游标在调用方缓冲头里进出；不丢热尾、只拷增量）。
pub const TELEMETRY_OP_KLOGFOLLOW: u64 = 5;
/// 6 = 开机事件环读（游标在 16B 头里进出，其后 `BootRec` 数组）。
pub const TELEMETRY_OP_BOOTEV: u64 = 6;

/// op=5 缓冲头字节数。契约文本写「40 字节」但同句字段表
/// `cur0 u64, cur1 u64, pos0 u64, pos1 u64, gap u32, n0 u32, n1 u32, rsv u32`
/// 之和是 48——**按字段表落 48**，本常量是唯一事实源（消费方一律引它，别手抄）。
pub const KLOG_FOLLOW_HDR: usize = 48;
/// op=5 的环数（每 CPU 一环——HAL `KLOG_NCPUS` 同值）。
pub const KLOG_FOLLOW_CPUS: usize = 2;

/// op=8 = klog 跟随读 V2（16 核全域——Wave 2BR 起；add-only 取号）。
pub const TELEMETRY_OP_KLOGFOLLOW_V2: u64 = 8;

/// op=8 的环数（V2 全域 16 核）。
pub const KLOG_FOLLOW_CPUS_V2: usize = 16;

// ---- 0x84 op 域第九件：CPU 生命周期 owner ACK 快照（热插拔状态机观测面
// ——写点 = 内核控制面每步 `telemetry::note_cpu_owner_ack`；本 op 只读快照。
// 内核装配（syscall.rs）与 berry-sys 包装同引此，消内核/用户双写）----

/// 9 = CPU owner ACK 定长快照（[`CpuAckRecV1`] 40B——add-only 取号）。
pub const TELEMETRY_OP_CPUACK: u64 = 9;

/// op=9 定长快照字节数（v1 形 40B = 5×u64；尾追追加律同 [`MemstatRec`]）。
pub const CPU_ACK_REC_V1: usize = 40;

/// CPU owner ACK 快照（`#[repr(C)]` ABI 形状 day-one 定型；字段全定宽 u64
/// 对齐 8、LE 直拷，无 usize/bool——40B 整）。`ok/blocked` 是累计计数
/// （控制面每次取 ACK 恰记一次）；`last_*` 是末次 ACK 的核号 / 阻塞码
/// （0 = 稳定 quiescent，1..9 见内核 `CpuDrainBlock::code`）/ 紧凑摘要
/// （位布局单源 berry-sched `cpu_owner_ack_summary`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CpuAckRecV1 {
    pub ok_total: u64,
    pub blocked_total: u64,
    pub last_cpu: u64,
    pub last_block: u64,
    pub last_summary: u64,
}
const _: () = assert!(core::mem::size_of::<CpuAckRecV1>() == 40);

/// op=9 快照 LE 编码（`out` 恰 40B）。
pub fn cpu_ack_rec_write(rec: &CpuAckRecV1, out: &mut [u8; CPU_ACK_REC_V1]) {
    let words = [rec.ok_total, rec.blocked_total, rec.last_cpu, rec.last_block, rec.last_summary];
    for (slot, w) in out.chunks_exact_mut(8).zip(words) {
        slot.copy_from_slice(&w.to_le_bytes());
    }
}

/// op=9 快照 LE 解码（`raw` 不足 40B → None）。
pub fn cpu_ack_rec_read(raw: &[u8]) -> Option<CpuAckRecV1> {
    if raw.len() < CPU_ACK_REC_V1 {
        return None;
    }
    let word = |i: usize| -> Option<u64> {
        Some(u64::from_le_bytes(raw[i * 8..i * 8 + 8].try_into().ok()?))
    };
    Some(CpuAckRecV1 {
        ok_total: word(0)?,
        blocked_total: word(1)?,
        last_cpu: word(2)?,
        last_block: word(3)?,
        last_summary: word(4)?,
    })
}

/// op=8 缓冲头字节数（V2——`cur/pos/n` 各 16 槽 + gap/rsv）。
pub const KLOG_FOLLOW_V2_HDR: usize = 328;

/// op=8 一次的数据上限（16 环 × 16 KiB）。
pub const KLOG_FOLLOW_V2_MAX: usize = KLOG_FOLLOW_CPUS_V2 * 16 * 1024;

/// op=5 缓冲头（`#[repr(C)]` 48B 定宽）。调用方填 `cur*`（首次填 0 = 从环尾
/// 最新处开始）；内核回填 `pos*`（Acquire 快照）、`n*`（实拷字节）、`gap`
/// （bit i = 第 i 环游标落后超过环长、从最旧一条起给）；数据紧随其后按 CPU 序
/// （先 CPU0 的 `n0` 字节、再 CPU1 的 `n1` 字节）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KlogFollowHdr {
    /// 调用方游标（进：上次返回的 `pos*`，首次 0；出：本次数据末尾 = 新游标）。
    pub cur: [u64; KLOG_FOLLOW_CPUS],
    /// 环写位快照（出）。
    pub pos: [u64; KLOG_FOLLOW_CPUS],
    /// gap 旗（出，bit i = 第 i 环）。
    pub gap: u32,
    /// 第 i 环实拷字节数（出）。
    pub n: [u32; KLOG_FOLLOW_CPUS],
    /// 保留零。
    pub rsv: u32,
}

const _: () = {
    assert!(core::mem::size_of::<KlogFollowHdr>() == KLOG_FOLLOW_HDR);
    assert!(core::mem::offset_of!(KlogFollowHdr, cur) == 0);
    assert!(core::mem::offset_of!(KlogFollowHdr, pos) == 16);
    assert!(core::mem::offset_of!(KlogFollowHdr, gap) == 32);
    assert!(core::mem::offset_of!(KlogFollowHdr, n) == 36);
    assert!(core::mem::offset_of!(KlogFollowHdr, rsv) == 44);
};

/// op=5 头写（LE）。
pub fn klog_follow_hdr_write(h: &KlogFollowHdr, out: &mut [u8; KLOG_FOLLOW_HDR]) {
    for i in 0..KLOG_FOLLOW_CPUS {
        out[i * 8..i * 8 + 8].copy_from_slice(&h.cur[i].to_le_bytes());
        out[16 + i * 8..16 + i * 8 + 8].copy_from_slice(&h.pos[i].to_le_bytes());
        out[36 + i * 4..36 + i * 4 + 4].copy_from_slice(&h.n[i].to_le_bytes());
    }
    out[32..36].copy_from_slice(&h.gap.to_le_bytes());
    out[44..48].copy_from_slice(&h.rsv.to_le_bytes());
}

/// op=5 头读（LE）。
pub fn klog_follow_hdr_read(buf: &[u8; KLOG_FOLLOW_HDR]) -> KlogFollowHdr {
    let rd64 = |o: usize| {
        u64::from_le_bytes([
            buf[o], buf[o + 1], buf[o + 2], buf[o + 3], buf[o + 4], buf[o + 5], buf[o + 6], buf[o + 7],
        ])
    };
    let rd32 = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
    KlogFollowHdr {
        cur: [rd64(0), rd64(8)],
        pos: [rd64(16), rd64(24)],
        gap: rd32(32),
        n: [rd32(36), rd32(40)],
        rsv: rd32(44),
    }
}

/// op=8 缓冲头（V2——16 核全域；`#[repr(C)]` 328B 定宽）。字段语义与
/// [`KlogFollowHdr`] 同构，只是 `cur/pos/n` 各 16 槽。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KlogFollowHdrV2 {
    /// 调用方游标（进：上次返回的 `pos*`，首次 0；出：本次数据末尾 = 新游标）。
    pub cur: [u64; KLOG_FOLLOW_CPUS_V2],
    /// 环写位快照（出）。
    pub pos: [u64; KLOG_FOLLOW_CPUS_V2],
    /// gap 旗（出，bit i = 第 i 环）。
    pub gap: u32,
    /// 第 i 环实拷字节数（出）。
    pub n: [u32; KLOG_FOLLOW_CPUS_V2],
    /// 保留零。
    pub rsv: u32,
}

const _: () = {
    assert!(core::mem::size_of::<KlogFollowHdrV2>() == KLOG_FOLLOW_V2_HDR);
    assert!(core::mem::offset_of!(KlogFollowHdrV2, cur) == 0);
    assert!(core::mem::offset_of!(KlogFollowHdrV2, pos) == 128);
    assert!(core::mem::offset_of!(KlogFollowHdrV2, gap) == 256);
    assert!(core::mem::offset_of!(KlogFollowHdrV2, n) == 260);
    assert!(core::mem::offset_of!(KlogFollowHdrV2, rsv) == 324);
};

/// op=8 头写（LE）。
pub fn klog_follow_hdr_v2_write(h: &KlogFollowHdrV2, out: &mut [u8; KLOG_FOLLOW_V2_HDR]) {
    for i in 0..KLOG_FOLLOW_CPUS_V2 {
        out[i * 8..i * 8 + 8].copy_from_slice(&h.cur[i].to_le_bytes());
        out[128 + i * 8..128 + i * 8 + 8].copy_from_slice(&h.pos[i].to_le_bytes());
        out[260 + i * 4..260 + i * 4 + 4].copy_from_slice(&h.n[i].to_le_bytes());
    }
    out[256..260].copy_from_slice(&h.gap.to_le_bytes());
    out[324..328].copy_from_slice(&h.rsv.to_le_bytes());
}

/// op=8 头读（LE）。
pub fn klog_follow_hdr_v2_read(buf: &[u8; KLOG_FOLLOW_V2_HDR]) -> KlogFollowHdrV2 {
    let rd64 = |o: usize| {
        u64::from_le_bytes([
            buf[o], buf[o + 1], buf[o + 2], buf[o + 3], buf[o + 4], buf[o + 5], buf[o + 6], buf[o + 7],
        ])
    };
    let rd32 = |o: usize| u32::from_le_bytes([buf[o], buf[o + 1], buf[o + 2], buf[o + 3]]);
    let mut cur = [0u64; KLOG_FOLLOW_CPUS_V2];
    let mut pos = [0u64; KLOG_FOLLOW_CPUS_V2];
    let mut n = [0u32; KLOG_FOLLOW_CPUS_V2];
    for i in 0..KLOG_FOLLOW_CPUS_V2 {
        cur[i] = rd64(i * 8);
        pos[i] = rd64(128 + i * 8);
        n[i] = rd32(260 + i * 4);
    }
    KlogFollowHdrV2 {
        cur,
        pos,
        gap: rd32(256),
        n,
        rsv: rd32(324),
    }
}

/// klog 跟随读单环纯算法（HAL `klog_ring::read_since` 的判定段）：
/// - `buf` = 环槽（`buf.len()` = 环长 SIZE），`pos` = Acquire 读到的写位快照，
///   `cur` = 调用方游标，`out` = 本次可写槽；
/// - `cur == 0` = 首读：从环尾最新处开始——不拷、新游标 = `pos`、无 gap；
/// - `cur > pos`（调用方乱填或写位回卷）：同首读对齐到 `pos`；
/// - `pos − cur > SIZE`（落后超过环长）：置 gap，从 `pos − SIZE` 起；
/// - 拷 `[cur, pos)`，装不下的尾部留下一轮（`new_cur` 随实拷前进）。
///
/// 返回 `(new_cur, n, gap)`。**不丢热尾**（与 op=0 的 128B 热尾丢弃相对）：
/// 读者与写者并发最坏读到半行，行切分归读者（`feed` 只认到最后一个 `\n`
/// 的完整行）。撕裂窗 = 写者 `fetch_add` 分槽到落字之间的几条指令。
pub mod klog_follow {
    use core::sync::atomic::{AtomicU8, Ordering};

    /// 纯区间规划单源：返回 `(start, take, gap)` 或早退 `(new_cur, 0, false)`。
    #[inline]
    fn plan(size: usize, pos: usize, cur: usize, out_len: usize) -> Result<(usize, usize, bool), (usize, usize, bool)> {
        if size == 0 {
            return Err((cur, 0, false));
        }
        if cur == 0 || cur > pos {
            return Err((pos, 0, false));
        }
        let mut start = cur;
        let mut gap = false;
        if pos - start > size {
            start = pos - size;
            gap = true;
        }
        let take = (pos - start).min(out_len);
        Ok((start, take, gap))
    }

    /// 单环跟读（普通字节切片形，host 测试与纯内存消费）。
    pub fn read_since(buf: &[u8], pos: usize, cur: usize, out: &mut [u8]) -> (usize, usize, bool) {
        let size = buf.len();
        let (start, take, gap) = match plan(size, pos, cur, out.len()) {
            Ok(v) => v,
            Err(early) => return early,
        };
        for i in 0..take {
            out[i] = buf[(start + i) % size];
        }
        (start + take, take, gap)
    }

    /// 单环跟读（Wave 0 原子字节切片形——供 HAL `klog_ring` 零 UB 消费，与
    /// [`read_since`] 共用同一区间规划单源 [`plan`]）。
    pub fn read_since_atomic(
        buf: &[AtomicU8],
        pos: usize,
        cur: usize,
        out: &mut [u8],
    ) -> (usize, usize, bool) {
        let size = buf.len();
        let (start, take, gap) = match plan(size, pos, cur, out.len()) {
            Ok(v) => v,
            Err(early) => return early,
        };
        for i in 0..take {
            out[i] = buf[(start + i) % size].load(Ordering::Relaxed);
        }
        (start + take, take, gap)
    }
}

/// op=6 缓冲头 16B（LE）：`cursor u64` + 8 字节保留零；其后 `BootRec` 数组。
pub const BOOT_EV_HDR: usize = 16;
/// 内核开机事件环长（契约 §6.2：一页内 256 条）。
pub const BOOT_EV_RING: usize = 256;
/// 单条记录 16B。
pub const BOOT_EV_REC: usize = 16;
/// op=6 满载上界：头 + 整环。
pub const BOOT_EV_CAP: usize = BOOT_EV_HDR + BOOT_EV_RING * BOOT_EV_REC;

/// 开机事件记录（`#[repr(C)]` 16B：`id u32, arg u32, t_ns u64`——`t_ns` =
/// `ticks_to_ns(cntvct())`，装载器转录记录按内核入口锚回推到同一钟）。
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootRec {
    pub id: u32,
    pub arg: u32,
    pub t_ns: u64,
}

const _: () = {
    assert!(core::mem::size_of::<BootRec>() == BOOT_EV_REC);
    assert!(core::mem::offset_of!(BootRec, id) == 0);
    assert!(core::mem::offset_of!(BootRec, arg) == 4);
    assert!(core::mem::offset_of!(BootRec, t_ns) == 8);
    assert!(BOOT_EV_CAP == 16 + 256 * 16);
};

/// 单条记录写（LE）。
pub fn boot_rec_write(r: &BootRec, out: &mut [u8; BOOT_EV_REC]) {
    out[0..4].copy_from_slice(&r.id.to_le_bytes());
    out[4..8].copy_from_slice(&r.arg.to_le_bytes());
    out[8..16].copy_from_slice(&r.t_ns.to_le_bytes());
}

/// 单条记录读（LE）。
pub fn boot_rec_read(buf: &[u8; BOOT_EV_REC]) -> BootRec {
    BootRec {
        id: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        arg: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
        t_ns: u64::from_le_bytes([
            buf[8], buf[9], buf[10], buf[11], buf[12], buf[13], buf[14], buf[15],
        ]),
    }
}

/// op=6 头写：游标 + 保留零。
pub fn boot_ev_hdr_write(cursor: u64, out: &mut [u8; BOOT_EV_HDR]) {
    out[0..8].copy_from_slice(&cursor.to_le_bytes());
    out[8..16].fill(0);
}

/// op=6 头读（游标）。
pub fn boot_ev_hdr_read(buf: &[u8; BOOT_EV_HDR]) -> u64 {
    u64::from_le_bytes([
        buf[0], buf[1], buf[2], buf[3], buf[4], buf[5], buf[6], buf[7],
    ])
}

/// 开机事件环读的区间判定（内核 op=6 臂的纯段）：`cur` = 调用方游标，
/// `pos` = 环写位快照（累计条数），`cap_recs` = 余量装得下的条数。
/// 返回 `(start, n, gap)`——从 `start` 起给 `n` 条；游标落后超过环长从最老
/// 一条起给并置 gap；`cur ≥ pos` 无新记录（n = 0，游标不动）。
pub mod boot_ring {
    /// 区间判定（见模块注）。
    pub fn read(cur: usize, pos: usize, cap_recs: usize) -> (usize, usize, bool) {
        if pos <= cur {
            return (cur, 0, false);
        }
        let mut start = cur;
        let mut gap = false;
        if pos - start > super::BOOT_EV_RING {
            start = pos - super::BOOT_EV_RING;
            gap = true;
        }
        let n = (pos - start).min(cap_recs);
        (start, n, gap)
    }
}

// ---- 阶段词表（契约 §6.1——**单源 `berry-bootprogress::BootStage`**；本 crate 放
// 号常量供内核打点与读口解码，值与词表同值、host 钉板；语义与剖面归
// bootprogress）----

/// 1 LOADER_DISPLAY：GOP 枚举完、几何定了（内核转录 `loader_ms[0]`）。
pub const STAGE_LOADER_DISPLAY: u32 = 1;
/// 2 LOADER_FRAME0：第 0 帧画好、ramfb 编程完。
pub const STAGE_LOADER_FRAME0: u32 = 2;
/// 3 LOADER_KERNEL：KERNEL.ELF 读完。
pub const STAGE_LOADER_KERNEL: u32 = 3;
/// 4 LOADER_INITRD：INITRD.BIN 读完。
pub const STAGE_LOADER_INITRD: u32 = 4;
/// 5 LOADER_LOAD：解析、装载、mmap、EBS。
pub const STAGE_LOADER_LOAD: u32 = 5;
/// 装载器五段（转录序 = `loader_ms[0..5]`）。
pub const STAGE_LOADER_ALL: [u32; 5] = [1, 2, 3, 4, 5];
/// 10 KERNEL_ENTRY：`rust_main` 入口。
pub const STAGE_KERNEL_ENTRY: u32 = 10;
/// 11 KERNEL_MM：`mm::init` 后。
pub const STAGE_KERNEL_MM: u32 = 11;
/// 12 KERNEL_FB：显示几何定局（`FB ok`）。
pub const STAGE_KERNEL_FB: u32 = 12;
/// 13 KERNEL_ROOTFS：`ROOTFS ok`。
pub const STAGE_KERNEL_ROOTFS: u32 = 13;
/// 14 KERNEL_SCHED：`sched::init` 后。
pub const STAGE_KERNEL_SCHED: u32 = 14;
/// 15 KERNEL_SVCMGR：svcmgr 起立后。
pub const STAGE_KERNEL_SVCMGR: u32 = 15;
/// 30 KTEST_SELFTEST：ktest 形才有（`ktest done`；生产形剖面里权重为零）。
pub const STAGE_KTEST_SELFTEST: u32 = 30;
/// 20 SYS_VBLK：vblk 就绪。
pub const STAGE_SYS_VBLK: u32 = 20;
/// 21 SYS_GUIFBD：扫描输出接通、开机面开始整形。
pub const STAGE_SYS_GUIFBD: u32 = 21;
/// 22 SYS_WMD：gui-wmd 就绪。
pub const STAGE_SYS_WMD: u32 = 22;
/// 23 SYS_INPUTD：gui-inputd 就绪。
pub const STAGE_SYS_INPUTD: u32 = 23;
/// 24 SYS_FS：fsmgr 拉起（spawned 非 ready）。
pub const STAGE_SYS_FS: u32 = 24;
/// 25 LAUNCH_SPAWN：启动器进程入口。
pub const STAGE_LAUNCH_SPAWN: u32 = 25;
/// 26 LAUNCH_READY：字库、图标、布局就绪。
pub const STAGE_LAUNCH_READY: u32 = 26;
/// 27 LAUNCH_ROUTE：路由与表订阅完成。
pub const STAGE_LAUNCH_ROUTE: u32 = 27;
/// 28 DESKTOP：桌面首帧已呈现（终态，1000 只由它置）。
pub const STAGE_DESKTOP: u32 = 28;

/// 词表内的号（内核 `bootface::post` 的丢弃判据——号不在词表里丢弃并计数）。
pub fn stage_known(id: u32) -> bool {
    matches!(id, 1..=5 | 10..=15 | 20..=28 | 30)
}

/// 用户态可投递的阶段（20..=28——契约 §6.2 投递门的 `-EINVAL` 面）。
pub fn stage_user_postable(id: u32) -> bool {
    (20..=28).contains(&id)
}

/// 缺省跨度表的**段末千分率**（design-arch-v2 §2.1——装载器加内核纪元
/// 0..390 / 390..440；用户态段的剖面归 `berry-bootprogress`）。内核建
/// fbinfo 页时按它把「内核纪元末真值」写进第 11 域；`None` = 非内核侧段。
pub fn stage_end_permille(id: u32) -> Option<u16> {
    Some(match id {
        1 => 10,
        2 => 60,
        3 => 200,
        4 => 370,
        5 => 390,
        10 => 400,
        11 => 405,
        12 => 410,
        13 => 425,
        14 => 432,
        15 => 440,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    // ── K4 刀 1 遥测：state 字节的 phase 复用 ─────────────────────────────────────
    #[test]
    fn proc_state_pack_unpack_roundtrip_and_v1_compat() {
        use super::{proc_state_of, proc_phase_of, proc_state_pack, PROC_STATE_MASK};
        // v1 形态：phase=0 → pack 后字节 == state_code（旧消费方零差异）
        for st in 0..=3u8 {
            assert_eq!(proc_state_pack(st, 0), st, "v1 兼容：phase 0 → 字节不变");
        }
        // 带 phase：低 4 位 state、高 4 位 phase
        assert_eq!(proc_state_pack(1, 2), 0x21, "Running + MemoryBound");
        assert_eq!(proc_state_of(0x21), 1);
        assert_eq!(proc_phase_of(0x21), 2);
        // 钳：state 5 → 5（不在面但掩码不炸）；phase 4 → 4；phase 0x14 → 4（高 4 位截）
        assert_eq!(proc_state_pack(5, 0x14), 0x45);
        assert_eq!(proc_phase_of(0x45), 4);
        assert_eq!(proc_state_of(0xFF), 0x0F, "掩码到 15");
        assert_eq!(PROC_STATE_MASK, 0x0F);
    }


    use super::*;

    // ---- name_id：FNV-1a-32 稳定哈希钉板 ----

    /// 已知向量（独立重算的对照值——算法参数 0x811c_9dc5/0x0100_0193 的
    /// 字面钉板；改参数/改序即红）。
    #[test]
    fn name_id_known_vectors() {
        fn ref_fnv(data: &[u8]) -> u32 {
            let mut h: u32 = 0x811c_9dc5;
            for &b in data {
                h ^= b as u32;
                h = h.wrapping_mul(0x0100_0193);
            }
            h
        }
        // 对照向量：空名 = basis；单字节；多字节任务名（内核任务名形）。
        let cases: &[&[u8]] = &[
            b"",
            b"A",
            b"idle",
            b"watchdog",
            b"console",
            b"task_simcon",
            b"abuser",
            b"rwake",
            b"\xff\x00\x80",
        ];
        for &c in cases {
            assert_eq!(name_id(c), ref_fnv(c), "name_id({:?}) 偏离 FNV-1a-32", c);
        }
        // 字面值钉板（防「对照函数与被测函数同源漂移」——两处独立写死）。
        assert_eq!(name_id(b""), 0x811c_9dc5);
        assert_eq!(name_id(b"a"), 0xe40c_292c);
    }

    /// 稳定性：同输入恒同输出（重复调用 + 切片形变不漂移）。
    #[test]
    fn name_id_stable() {
        let a = name_id(b"ktest:hdr_wake");
        for _ in 0..8 {
            assert_eq!(name_id(b"ktest:hdr_wake"), a);
        }
        // 前缀扩展不改前缀段行为（逐字节流性质——无整块混淆）。
        assert_ne!(name_id(b"ab"), name_id(b"abc"));
        assert_ne!(name_id(b"ab"), name_id(b"ba"));
        // 值域：u32 全域可现（非零段映射后截断仍满域）。
        assert_ne!(name_id(b"x"), name_id(b"y"));
    }

    /// 陷阱向量：xor-then-mul 序（mul-then-xor 伪实现即红——判别性向量）。
    #[test]
    fn name_id_order_discriminating() {
        // 伪实现（mul-then-xor）对照：两实现对 "ab" 必分歧。
        let mut wrong: u32 = 0x811c_9dc5;
        for &b in b"ab" {
            wrong = wrong.wrapping_mul(0x0100_0193);
            wrong ^= b as u32;
        }
        assert_ne!(
            name_id(b"ab"),
            wrong,
            "name_id 与 mul-then-xor 伪实现不可同值（xor-then-mul 序钉板）"
        );
    }

    // ---- log2 桶律 ----

    /// 边界律：lat=0 → 桶 0；2^i（i<63）→ 桶 i；2^(i+1)−1 → 桶 i；
    /// 2^63 → 桶 63；u64::MAX → 桶 63（无下溢无溢出全域钉板）。
    #[test]
    fn latency_bucket_boundaries() {
        assert_eq!(latency_bucket(0), 0, "lat=0（同刻醒）归桶 0");
        for i in 0..63u32 {
            let base = 1u64 << i;
            assert_eq!(latency_bucket(base), i as usize, "2^{i} 归桶 {i}");
            if i >= 1 {
                assert_eq!(latency_bucket(base + 1), i as usize, "2^{i}+1 仍桶 {i}");
            }
            assert_eq!(
                latency_bucket((base << 1) - 1),
                i as usize,
                "2^{}−1（桶内顶）归桶 {i}",
                i + 1
            );
        }
        assert_eq!(latency_bucket(1 << 63), 63, "2^63 恰归桶 63");
        assert_eq!(latency_bucket(u64::MAX), 63, "值域顶归桶 63（无溢出）");
    }

    /// 律式全域抽查：bucket(lat) == floor(log2(lat))（lat ≥ 1 时）。
    #[test]
    fn latency_bucket_matches_log2() {
        let mut lat = 1u64;
        while lat < 1 << 40 {
            assert_eq!(latency_bucket(lat) as u32, 63 - lat.leading_zeros());
            lat = lat.wrapping_mul(3).wrapping_add(7); // 伪随机游走
        }
        // 大值域远端抽查（2^60..2^63）。
        for i in 60..63 {
            assert_eq!(latency_bucket(1u64 << i), i as usize);
            assert_eq!(latency_bucket((1u64 << i) + (1u64 << (i - 1))), i as usize);
        }
    }

    /// 桶上界：bucket_upper_bound(i) = 2^(i+1)（i<63）；顶桶 = u64::MAX。
    #[test]
    fn bucket_upper_bound_law() {
        for i in 0..63 {
            assert_eq!(bucket_upper_bound(i), 1u64 << (i + 1));
        }
        assert_eq!(bucket_upper_bound(63), u64::MAX, "顶桶上界 = u64::MAX（2^64 溢出防）");
        // 越界防御（消费侧误传 63+）：同顶桶（保守收敛，不 panic）。
        assert_eq!(bucket_upper_bound(64), u64::MAX);
    }

    /// 覆盖律：bucket_upper_bound(latency_bucket(v)) ≥ v（全值域保守性
    /// ——分位是桶上界近似的前提）。
    #[test]
    fn bucket_covers_value() {
        let mut v = 0u64;
        for _ in 0..200 {
            assert!(bucket_upper_bound(latency_bucket(v)) >= v);
            v = v.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        }
        for i in 0..64 {
            let base = if i == 0 { 0 } else { 1u64 << (i - 1) };
            let top = if i == 63 { u64::MAX } else { (1u64 << i) - 1 };
            assert!(bucket_upper_bound(i) >= top, "桶 {i} 上界须覆盖桶内顶 {top}");
            let _ = base;
        }
    }

    // ---- hist_percentile：分位秩 ----

    /// 单点直方图：全样本同桶 → 任意分位 = 该桶上界。
    #[test]
    fn percentile_single_bucket() {
        let mut b = [0u64; HIST_BUCKETS];
        b[10] = 32;
        assert_eq!(hist_percentile(&b, 32, 1, 2), 1 << 11); // p50
        assert_eq!(hist_percentile(&b, 32, 9, 10), 1 << 11); // p90
        assert_eq!(hist_percentile(&b, 32, 99, 100), 1 << 11); // p99
    }

    /// 最近秩律：n=32 的 p50 = 第 16 样本（秩 ceil(32·1/2)=16）——恰分
    /// 两个桶时 p50 取**高**桶上界（≥ 半数样本所在桶）。
    #[test]
    fn percentile_rank_rounding() {
        let mut b = [0u64; HIST_BUCKETS];
        b[4] = 15; // 桶 4：15 样本（低）
        b[8] = 17; // 桶 8：17 样本（高）
        // target = ceil(32*1/2) = 16 > 15 → 落桶 8。
        assert_eq!(hist_percentile(&b, 32, 1, 2), 1 << 9);
        // 15 样本恰过 p50 半界（ceil(30/2)=15 ≤ 15）→ 桶 4。
        let mut c = [0u64; HIST_BUCKETS];
        c[4] = 15;
        c[8] = 15;
        assert_eq!(hist_percentile(&c, 30, 1, 2), 1 << 5);
    }

    /// 顶桶样本 → u64::MAX（2^64 溢出防——打印面上界诚实）。
    #[test]
    fn percentile_top_bucket_saturates() {
        let mut b = [0u64; HIST_BUCKETS];
        b[63] = 8;
        assert_eq!(hist_percentile(&b, 8, 99, 100), u64::MAX);
        assert_eq!(hist_percentile(&b, 8, 1, 2), u64::MAX);
    }

    /// n=0（零样本直方图）：target=0 → 首桶命中 = 桶 0 上界 2（消费侧
    /// `h.n > 0` 门控在前，此处钉防御路径确定性）。
    #[test]
    fn percentile_zero_n_deterministic() {
        let b = [0u64; HIST_BUCKETS];
        assert_eq!(hist_percentile(&b, 0, 1, 2), 2);
    }

    /// 单调律：分位参数 p 越大，返回值不减（同一分布）。
    #[test]
    fn percentile_monotone_in_p() {
        let mut b = [0u64; HIST_BUCKETS];
        b[3] = 10;
        b[7] = 10;
        b[20] = 10;
        b[40] = 4;
        let mut prev = 0;
        for k in 1..=100u64 {
            let v = hist_percentile(&b, 34, k, 100);
            assert!(v >= prev, "p={k} 分位 {v} < p={} 的 {prev}（分位单调破）", k - 1);
            prev = v;
        }
    }

    /// 与全排序对照（随机小样本 → 精确秩验证）：target 秩的样本落在桶 X
    /// ⟹ hist_percentile = 桶 X 上界（log2 桶是保守上界近似——恰是
    /// benchwake_percentile 的契约）。
    #[test]
    fn percentile_matches_sorted_rank() {
        // 合成 20 样本：15 个延迟 ~2^5 量级、5 个 ~2^9 量级。
        let samples: [u64; 20] = core::array::from_fn(|i| {
            if i < 15 { 32 + (i as u64) } else { 512 + (i as u64) * 7 }
        });
        let mut b = [0u64; HIST_BUCKETS];
        for &s in &samples {
            b[latency_bucket(s)] += 1;
        }
        // p50（秩 10）与 p90（秩 18）都落在高段（≥15 样本在低桶）：
        // p50 秩 10 ≤ 15 → 低桶 5；p90 秩 18 > 15 → 桶 9。
        assert_eq!(hist_percentile(&b, 20, 1, 2), 1 << 6);
        assert_eq!(hist_percentile(&b, 20, 9, 10), 1 << 10);
        assert_eq!(hist_percentile(&b, 20, 99, 100), 1 << 10);
    }

    /// 溢出面：n·num 饱和（saturating_mul）后仍确定性返回，不 panic。
    #[test]
    fn percentile_saturating_no_panic() {
        let mut b = [0u64; HIST_BUCKETS];
        b[0] = u64::MAX;
        assert_eq!(hist_percentile(&b, u64::MAX, u64::MAX, u64::MAX), 2);
    }

    // ---- WAKESRC 行段序律 ----

    #[test]
    fn wakesrc_field_order_shape() {
        assert!(wakesrc_row_shape_ok(), "段序常量与段形声明错位");
        assert_eq!(WAKESRC_FIELD_ORDER[0], "acct");
        assert_eq!(WAKESRC_FIELD_ORDER[1], "T");
        // U/P 三段形（段形声明在 WakesrcRow——元钉板防加段错位）。
        let row = WakesrcRow {
            acct: 102,
            t: (40, 500),
            u: (10, 30, 2),
            r: (5, 15),
            l: (1, 8),
            i: (44, 0),
            k: (2, 0),
            p: (0, 0, 0),
            x: (0, 3),
        };
        assert_eq!(row.acct, 102);
        assert_eq!(row.u.2, 2, "U 段第三位 = no_waiter");
        assert_eq!(row.p.2, 0, "P 段第三位 = no_waiter（boot 期恒 0）");
        // 守恒律（G1.5 ① 的行内自洽）：acct == Σ wakes。
        let sum = row.t.0 + row.u.0 + row.r.0 + row.l.0 + row.i.0 + row.k.0 + row.p.0 + row.x.0;
        assert_eq!(row.acct, sum, "WAKESRC 行内 acct ≠ Σ 槽 wakes（两路失联）");
    }

    // ---- 0x84 op 域：MemstatRec 形状与 op 常量钉板 ----

    /// 形状钉板：size == 40（5×u64）、align == 8——改字段数/改宽即红
    /// （定义处 const 断言钉编译期，此处 host 面再钉一层执法）。
    #[test]
    fn memstat_rec_shape_pinned() {
        assert_eq!(core::mem::size_of::<MemstatRec>(), 40, "五域 5×u64 = 40B 冻结面");
        assert_eq!(core::mem::align_of::<MemstatRec>(), 8, "字段全定宽对齐 8");
    }

    /// 字段偏移字面钉板（0/8/16/24/32——阅读序 total→reserved→alloc→free→
    /// committed；插字段/错序即红）。
    #[test]
    fn memstat_rec_field_offsets_pinned() {
        assert_eq!(core::mem::offset_of!(MemstatRec, total_pages), 0);
        assert_eq!(core::mem::offset_of!(MemstatRec, reserved_pages), 8);
        assert_eq!(core::mem::offset_of!(MemstatRec, alloc_pages), 16);
        assert_eq!(core::mem::offset_of!(MemstatRec, free_pages), 24);
        assert_eq!(core::mem::offset_of!(MemstatRec, committed_pages), 32);
    }

    /// op 常量值钉板（0/1——add-only 纪律下已发布值永不重排；改值 = 撕
    /// 既有调用方）。
    #[test]
    fn telemetry_op_values_pinned() {
        assert_eq!(TELEMETRY_OP_KLOG, 0);
        assert_eq!(TELEMETRY_OP_MEMSTAT, 1);
        assert_ne!(TELEMETRY_OP_KLOG, TELEMETRY_OP_MEMSTAT);
    }

    // ---- op=2 双族环快照：形状/常量/编解码钉板（环读口刀 F4）----

    /// op 常量五值互异（{0,1,2,3,4}——add-only 下五档在役值钉死；op=4
    /// 全体在役任务快照档〔进程账读口 op4 刀〕随本刀入役，quad 扩 quint）。
    #[test]
    fn telemetry_op_quint_distinct() {
        assert_eq!(TELEMETRY_OP_PROCSTAT, 4);
        assert_eq!(TELEMETRY_OP_KLOGFOLLOW, 5);
        assert_eq!(TELEMETRY_OP_BOOTEV, 6);
        assert_eq!(TELEMETRY_OP_RINGS_V2, 7);
        assert_eq!(TELEMETRY_OP_KLOGFOLLOW_V2, 8);
        assert_eq!(TELEMETRY_OP_CPUACK, 9, "op=9（add-only 取号）");
        let quint = [
            TELEMETRY_OP_KLOG,
            TELEMETRY_OP_MEMSTAT,
            TELEMETRY_OP_RINGS,
            TELEMETRY_OP_WSRC,
            TELEMETRY_OP_PROCSTAT,
            TELEMETRY_OP_KLOGFOLLOW,
            TELEMETRY_OP_BOOTEV,
            TELEMETRY_OP_RINGS_V2,
            TELEMETRY_OP_KLOGFOLLOW_V2,
            TELEMETRY_OP_CPUACK,
        ];
        for i in 0..quint.len() {
            for j in i + 1..quint.len() {
                assert_ne!(quint[i], quint[j], "op 值撞号（{i} vs {j}）");
            }
        }
    }

    /// op=9 CPU owner ACK 快照：形状 40B / LE 编解码往返 / 偏移钉板 /
    /// 短缓冲拒解。
    #[test]
    fn cpu_ack_rec_v1_shape_and_codec() {
        assert_eq!(CPU_ACK_REC_V1, 40);
        assert_eq!(core::mem::size_of::<CpuAckRecV1>(), 40);
        let rec = CpuAckRecV1 {
            ok_total: 0x0102_0304_0506_0708,
            blocked_total: 7,
            last_cpu: 31,
            last_block: 8,
            last_summary: 0x0003_0002,
        };
        let mut raw = [0u8; CPU_ACK_REC_V1];
        cpu_ack_rec_write(&rec, &mut raw);
        // 偏移钉板：ok_total@0 / blocked_total@8 / last_cpu@16 / last_block@24 / last_summary@32（全 LE）。
        assert_eq!(&raw[0..8], &0x0102_0304_0506_0708u64.to_le_bytes());
        assert_eq!(&raw[8..16], &7u64.to_le_bytes());
        assert_eq!(&raw[16..24], &31u64.to_le_bytes());
        assert_eq!(&raw[24..32], &8u64.to_le_bytes());
        assert_eq!(&raw[32..40], &0x0003_0002u64.to_le_bytes());
        assert_eq!(cpu_ack_rec_read(&raw), Some(rec));
        assert_eq!(cpu_ack_rec_read(&raw[..39]), None, "短缓冲须拒解");
    }

    /// Wave 2BP：op=7 双族环快照 V2 常量钉板（add-only 取号 + 16 核全域
    /// + V2 头版本 + 满载上界算术）。
    #[test]
    fn telemetry_rings_v2_constants_pinned() {
        assert_eq!(TELEMETRY_OP_RINGS_V2, 7, "op=7（add-only 取号）");
        assert_eq!(RINGS_SNAP_VER_V2, 2, "V2 头版本");
        assert_eq!(TELEMETRY_RINGS_V2_CPUS, 16, "V2 = 16 核全域");
        // 满载上界算术钉板：32 头 + 32 段 + 16×64×24 切换 + 16×64×32 唤醒。
        assert_eq!(
            TELEMETRY_RINGS_V2_MAX,
            32 + 32 * 24 + 16 * 64 * 24 + 16 * 64 * 32,
            "V2 满载上界 = 58144B"
        );
        // V1 ABI 冻结面不受 V2 影响（op=2 仍 2 核 / 7296B）。
        assert_eq!(TELEMETRY_RINGS_V1_CPUS, 2);
        assert_eq!(TELEMETRY_RINGS_MAX, 7296);
    }

    /// SwitchRec 形状钉板：size == 24、字段偏移字面 vct@0/prev@8/next@12/
    /// kind@16/idle_next@17/_pad@18（自 kernel 迁移零漂——数据域偏移与
    /// 迁移前隐式尾垫形态逐字节同位）。
    #[test]
    fn switch_rec_shape_pinned() {
        assert_eq!(core::mem::size_of::<SwitchRec>(), 24, "24B 冻结面（挂账 1 断言）");
        assert_eq!(core::mem::align_of::<SwitchRec>(), 8);
        assert_eq!(core::mem::offset_of!(SwitchRec, vct), 0);
        assert_eq!(core::mem::offset_of!(SwitchRec, prev), 8);
        assert_eq!(core::mem::offset_of!(SwitchRec, next), 12);
        assert_eq!(core::mem::offset_of!(SwitchRec, kind), 16);
        assert_eq!(core::mem::offset_of!(SwitchRec, idle_next), 17);
        assert_eq!(core::mem::offset_of!(SwitchRec, _pad), 18);
    }

    /// WakeRec 形状钉板：size == 32、七字段偏移字面（迁移字面零改）。
    #[test]
    fn wake_rec_shape_pinned() {
        assert_eq!(core::mem::size_of::<WakeRec>(), 32);
        assert_eq!(core::mem::align_of::<WakeRec>(), 8);
        assert_eq!(core::mem::offset_of!(WakeRec, vct), 0);
        assert_eq!(core::mem::offset_of!(WakeRec, since_vct), 8);
        assert_eq!(core::mem::offset_of!(WakeRec, wait_obj), 16);
        assert_eq!(core::mem::offset_of!(WakeRec, task_id), 24);
        assert_eq!(core::mem::offset_of!(WakeRec, reason), 28);
        assert_eq!(core::mem::offset_of!(WakeRec, source), 29);
        assert_eq!(core::mem::offset_of!(WakeRec, _pad), 30);
    }

    /// 头/段形状钉板：32B/24B、字段偏移字面（version@0/hdr_bytes@4/
    /// cntfrq@8/ring_len@16/ring_cpus@24；family@0/cpu@4/total@8/count@16/
    /// rec_size@20——插字段/错序即红）。
    #[test]
    fn rings_hdr_seg_shape_pinned() {
        assert_eq!(core::mem::size_of::<RingsHdrV1>(), 32);
        assert_eq!(core::mem::align_of::<RingsHdrV1>(), 8);
        assert_eq!(core::mem::offset_of!(RingsHdrV1, version), 0);
        assert_eq!(core::mem::offset_of!(RingsHdrV1, hdr_bytes), 4);
        assert_eq!(core::mem::offset_of!(RingsHdrV1, cntfrq), 8);
        assert_eq!(core::mem::offset_of!(RingsHdrV1, ring_len), 16);
        assert_eq!(core::mem::offset_of!(RingsHdrV1, ring_cpus), 24);

        assert_eq!(core::mem::size_of::<RingSegV1>(), 24);
        assert_eq!(core::mem::align_of::<RingSegV1>(), 8);
        assert_eq!(core::mem::offset_of!(RingSegV1, family), 0);
        assert_eq!(core::mem::offset_of!(RingSegV1, cpu), 4);
        assert_eq!(core::mem::offset_of!(RingSegV1, total), 8);
        assert_eq!(core::mem::offset_of!(RingSegV1, count), 16);
        assert_eq!(core::mem::offset_of!(RingSegV1, rec_size), 20);
    }

    /// family 常量互异（段序判族依据——撞号即族归属撕裂）。
    #[test]
    fn ring_family_constants_distinct() {
        assert_eq!(RING_FAMILY_SWITCH, 0);
        assert_eq!(RING_FAMILY_WAKE, 1);
        assert_ne!(RING_FAMILY_SWITCH, RING_FAMILY_WAKE);
    }

    /// rec_size 域恒等：24/32 == size_of::<SwitchRec>/::<WakeRec>（内核
    /// 装配写进段描述符的 rec_size 与条目形状恒等——漂移即消费方步进错
    /// 位）。
    #[test]
    fn ring_seg_rec_size_identity() {
        assert_eq!(core::mem::size_of::<SwitchRec>(), 24);
        assert_eq!(core::mem::size_of::<WakeRec>(), 32);
        // V1 几何常量钉板（kernel cross-const assert 同值）。
        assert_eq!(TELEMETRY_RINGS_V1_RING_LEN, 64);
        assert_eq!(TELEMETRY_RINGS_V1_CPUS, 2);
        // 满载上界字面：32 + 4×24 + 2×64×24 + 2×64×32。
        assert_eq!(
            TELEMETRY_RINGS_MAX,
            32 + 4 * 24 + 2 * 64 * core::mem::size_of::<SwitchRec>()
                + 2 * 64 * core::mem::size_of::<WakeRec>()
        );
        assert_eq!(TELEMETRY_RINGS_MAX, 7296);
    }

    /// 头/段 LE 编解码 round-trip（kernel 装配 ↔ berryctl 解析同一具
    /// ——中间字节流的字段序/字节序即 ABI 面）。
    #[test]
    fn rings_hdr_seg_codec_roundtrip() {
        let h = RingsHdrV1 {
            version: RINGS_SNAP_VER,
            hdr_bytes: 32,
            cntfrq: 0x0123_4567_89ab_cdef,
            ring_len: 64,
            ring_cpus: 2,
        };
        let mut buf = [0u8; 32];
        rings_hdr_write(&h, &mut buf);
        // 字节序抽查（LE：低字节在前）。
        assert_eq!(buf[0], 1, "version=1 的 LE 首字节");
        assert_eq!(buf[4], 32, "hdr_bytes=32 的 LE 首字节");
        assert_eq!(buf[8], 0xef, "cntfrq 低字节在前（LE）");
        assert_eq!(rings_hdr_read(&buf), h, "头 round-trip 恒等");

        let s = RingSegV1 {
            family: RING_FAMILY_WAKE,
            cpu: 1,
            total: 0xfeed_face_dead_beef,
            count: 64,
            rec_size: 32,
        };
        let mut b2 = [0u8; 24];
        ring_seg_write(&s, &mut b2);
        assert_eq!(b2[0], RING_FAMILY_WAKE as u8);
        assert_eq!(b2[8], 0xef, "total 低字节在前（LE）");
        assert_eq!(ring_seg_read(&b2), s, "段 round-trip 恒等");

        // 空段 round-trip（total=0/count=0 形态——trace_off 空段/降级段的
        // 编码面：rec_size 自述恒在场）。
        let z = RingSegV1 { family: 0, cpu: 0, total: 0, count: 0, rec_size: 24 };
        let mut b3 = [0u8; 24];
        ring_seg_write(&z, &mut b3);
        assert_eq!(b3[0..20], [0u8; 20], "空段的 family/cpu/total/count 全零");
        assert_eq!(&b3[20..24], &24u32.to_le_bytes(), "rec_size 自述恒在场");
        assert_eq!(ring_seg_read(&b3), z);
    }

    // ---- op=3 WakeSrc 槽表纯镜像：形状/常量/编解码钉板（槽表读口刀 F6）----

    /// 行形状钉板：size == 64、align == 8、十字段偏移字面（wakes@0/irq@8/
    /// nw@16/first@24/last@32/ack@40/id@48/flags@52/ts_domain@54/_pad@55——
    /// kernel 原子壳 cross-const assert 同位锁步；插字段/错序即红）。
    #[test]
    fn wsrc_row_shape_pinned() {
        assert_eq!(core::mem::size_of::<WakeSrcRecV1>(), 64, "64B 冻结面");
        assert_eq!(core::mem::align_of::<WakeSrcRecV1>(), 8);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, wakes), 0);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, irq_count), 8);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, no_waiter), 16);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, first_ts), 24);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, last_ts), 32);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, last_ack_ts), 40);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, last_woken_id), 48);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, flags), 52);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, ts_domain), 54);
        assert_eq!(core::mem::offset_of!(WakeSrcRecV1, _pad), 55);
    }

    /// 头形状钉板：size == 40、七域偏移字面（version@0/hdr_bytes@4/slots@8/
    /// rec_size@12/cntfrq@16/now_vct@24/wake_acct_n@32——插字段/错序即红）。
    #[test]
    fn wsrc_hdr_shape_pinned() {
        assert_eq!(core::mem::size_of::<WsrcHdrV1>(), 40, "40B 冻结面");
        assert_eq!(core::mem::align_of::<WsrcHdrV1>(), 8);
        assert_eq!(core::mem::offset_of!(WsrcHdrV1, version), 0);
        assert_eq!(core::mem::offset_of!(WsrcHdrV1, hdr_bytes), 4);
        assert_eq!(core::mem::offset_of!(WsrcHdrV1, slots), 8);
        assert_eq!(core::mem::offset_of!(WsrcHdrV1, rec_size), 12);
        assert_eq!(core::mem::offset_of!(WsrcHdrV1, cntfrq), 16);
        assert_eq!(core::mem::offset_of!(WsrcHdrV1, now_vct), 24);
        assert_eq!(core::mem::offset_of!(WsrcHdrV1, wake_acct_n), 32);
    }

    /// 头/行 LE 编解码 round-trip（kernel 装配 ↔ berryctl powertop 解析
    /// 同一具——中间字节流的字段序/字节序即 ABI 面）＋垫区写零规范化面。
    #[test]
    fn wsrc_hdr_row_codec_roundtrip() {
        let h = WsrcHdrV1 {
            version: WSRC_SNAP_VER,
            hdr_bytes: 40,
            slots: 128,
            rec_size: 64,
            cntfrq: 0x0123_4567_89ab_cdef,
            now_vct: 0xdead_beef_cafe_1234,
            wake_acct_n: 7,
        };
        let mut buf = [0u8; 40];
        wsrc_hdr_write(&h, &mut buf);
        // 字节序抽查（LE：低字节在前）。
        assert_eq!(buf[0], 1, "version=1 的 LE 首字节");
        assert_eq!(buf[4], 40, "hdr_bytes=40 的 LE 首字节");
        assert_eq!(buf[16], 0xef, "cntfrq 低字节在前（LE）");
        assert_eq!(buf[24], 0x34, "now_vct 低字节在前（LE）");
        assert_eq!(wsrc_hdr_read(&buf), h, "头 round-trip 恒等");

        let r = WakeSrcRecV1 {
            wakes: 0xfeed_face_dead_f00d,
            irq_count: 9,
            no_waiter: 3,
            first_ts: 1_000,
            last_ts: 2_000,
            last_ack_ts: 1_900,
            last_woken_id: 0xDEAD_BEEF,
            flags: 0xBEEF,
            ts_domain: 0,
            _pad: [0; 5],
        };
        let mut rbuf = [0u8; 64];
        wsrc_row_write(&r, &mut rbuf);
        assert_eq!(rbuf[0], 0x0d, "wakes 低字节在前（LE）");
        assert_eq!(&rbuf[55..64], &[0u8; 9], "垫区写零（_pad＋repr(C) 尾垫）");
        assert_eq!(wsrc_row_read(&rbuf), r, "行 round-trip 恒等（垫零保真）");

        // 垫区写零是编码侧规范化（非仅入参纪律）：非零垫入参也落全零垫，
        // 读方不验照拷——写方恒零、读方不警察的对称契约。
        let mut dirty = r;
        dirty._pad = [1, 2, 3, 4, 5];
        let mut dbuf = [0u8; 64];
        wsrc_row_write(&dirty, &mut dbuf);
        assert_eq!(&dbuf[55..64], &[0u8; 9], "编码规范化：垫区恒落零");
    }

    /// 哨兵保真：未触行（first_ts = u64::MAX）round-trip 后哨兵原样——
    /// 消费方「未触槽可判」判据与 irq-only 槽形（merge_hal 三槽语义钉板）
    /// 的编码面。
    #[test]
    fn wsrc_row_sentinel_fidelity() {
        let r = WakeSrcRecV1 {
            wakes: 0,
            irq_count: 4,
            no_waiter: 0,
            first_ts: u64::MAX,
            last_ts: 0,
            last_ack_ts: 0,
            last_woken_id: 0,
            flags: 0,
            ts_domain: 0,
            _pad: [0; 5],
        };
        let mut buf = [0u8; 64];
        wsrc_row_write(&r, &mut buf);
        // 哨兵字节面抽查（FF ×8 @24..32）＋ round-trip 保真。
        assert_eq!(&buf[24..32], &[0xffu8; 8], "哨兵 u64::MAX 的字节面");
        let back = wsrc_row_read(&buf);
        assert_eq!(back.first_ts, u64::MAX, "未触行 round-trip 后哨兵原样");
        assert_eq!(back, r);
    }

    /// 满载上界算术恒等＋几何常量钉板：40 头 + slots×rec == 8232 字面冻结
    ///（kernel cross-const assert 同值）；rec_size 域 == size_of::<行> 恒等
    ///（漂移即消费方步进错位）。
    #[test]
    fn wsrc_max_and_geometry_identities() {
        assert_eq!(WSRC_TABLE_V1_SLOTS, 128);
        assert_eq!(WSRC_TABLE_V1_REC, 64);
        assert_eq!(core::mem::size_of::<WakeSrcRecV1>(), WSRC_TABLE_V1_REC);
        assert_eq!(core::mem::size_of::<WsrcHdrV1>(), 40);
        assert_eq!(
            TELEMETRY_WSRC_MAX,
            core::mem::size_of::<WsrcHdrV1>() + WSRC_TABLE_V1_SLOTS * WSRC_TABLE_V1_REC
        );
        assert_eq!(TELEMETRY_WSRC_MAX, 8232);
        // 头 slots/rec_size 自述域与几何常量恒等（内核装配写进头的两域）。
        let h = WsrcHdrV1 {
            version: WSRC_SNAP_VER,
            hdr_bytes: 40,
            slots: WSRC_TABLE_V1_SLOTS as u32,
            rec_size: WSRC_TABLE_V1_REC as u32,
            cntfrq: 0,
            now_vct: 0,
            wake_acct_n: 0,
        };
        assert_eq!(h.slots as usize, WSRC_TABLE_V1_SLOTS);
        assert_eq!(h.rec_size as usize, WSRC_TABLE_V1_REC);
    }

    // ---- op=4 全体在役任务快照：形状/常量/编解码钉板（进程账读口 op4 刀
    // F6——wsrc 族同形第五件）----

    /// 行形状钉板：size == 40、align == 8、九字段偏移字面（comm@0/
    /// name_id@8/state@12/kern@13/home_cpu@14/intent@15/cpu_ticks@16/
    /// switches@24/wakes@32——数据域恰 40B 整无垫；插字段/错序即红）。
    #[test]
    fn procstat_row_shape_pinned() {
        assert_eq!(core::mem::size_of::<ProcStatRecV1>(), 40, "40B 冻结面");
        assert_eq!(core::mem::align_of::<ProcStatRecV1>(), 8);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, comm), 0);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, name_id), 8);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, state), 12);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, kern), 13);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, home_cpu), 14);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, intent), 15);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, cpu_ticks), 16);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, switches), 24);
        assert_eq!(core::mem::offset_of!(ProcStatRecV1, wakes), 32);
    }

    /// 头形状钉板：size == 40、七域偏移字面（version@0/hdr_bytes@4/
    /// rec_size@8/rows@12/seen@16/cntfrq@24/now_vct@32——@20..24 唯一
    /// 间隙即对齐垫，编码写零；插字段/错序即红）。
    #[test]
    fn procstat_hdr_shape_pinned() {
        assert_eq!(core::mem::size_of::<ProcStatHdrV1>(), 40, "40B 冻结面");
        assert_eq!(core::mem::align_of::<ProcStatHdrV1>(), 8);
        assert_eq!(core::mem::offset_of!(ProcStatHdrV1, version), 0);
        assert_eq!(core::mem::offset_of!(ProcStatHdrV1, hdr_bytes), 4);
        assert_eq!(core::mem::offset_of!(ProcStatHdrV1, rec_size), 8);
        assert_eq!(core::mem::offset_of!(ProcStatHdrV1, rows), 12);
        assert_eq!(core::mem::offset_of!(ProcStatHdrV1, seen), 16);
        assert_eq!(core::mem::offset_of!(ProcStatHdrV1, cntfrq), 24);
        assert_eq!(core::mem::offset_of!(ProcStatHdrV1, now_vct), 32);
        // @20..24 是七域间唯一字节间隙（u32×5 后 u64 对齐垫）。
        let ends = [
            core::mem::offset_of!(ProcStatHdrV1, seen) + 4,
            core::mem::offset_of!(ProcStatHdrV1, cntfrq),
        ];
        assert_eq!(ends[1] - ends[0], 4, "seen 尾到 cntfrq 头恰 4B 垫");
    }

    /// 头/行 LE 编解码 round-trip（kernel 装配 ↔ berryctl/bsh 解析同一具
    ///——中间字节流的字段序/字节序即 ABI 面）＋头垫区写零规范化面。
    #[test]
    fn procstat_hdr_row_codec_roundtrip() {
        let h = ProcStatHdrV1 {
            version: PROCSTAT_SNAP_VER,
            hdr_bytes: 40,
            rec_size: 40,
            rows: 3,
            seen: 5,
            cntfrq: 0x0123_4567_89ab_cdef,
            now_vct: 0xdead_beef_cafe_1234,
        };
        let mut buf = [0xffu8; 40];
        procstat_hdr_write(&h, &mut buf);
        // 字节序抽查（LE：低字节在前）＋垫区写零规范化（入参污垫也落零）。
        assert_eq!(buf[0], 1, "version=1 的 LE 首字节");
        assert_eq!(buf[4], 40, "hdr_bytes=40 的 LE 首字节");
        assert_eq!(buf[12], 3, "rows=3 的 LE 首字节");
        assert_eq!(buf[24], 0xef, "cntfrq 低字节在前（LE）");
        assert_eq!(buf[32], 0x34, "now_vct 低字节在前（LE）");
        assert_eq!(&buf[20..24], &[0u8; 4], "头 @20..24 对齐垫写零");
        assert_eq!(procstat_hdr_read(&buf), h, "头 round-trip 恒等");

        let r = ProcStatRecV1 {
            comm: *b"kt_ps_ab",
            name_id: 0xDEAD_BEEF,
            state: 2,
            kern: 1,
            home_cpu: 1,
            intent: 3,
            cpu_ticks: 0xfeed_face_dead_f00d,
            switches: 7,
            wakes: 9,
        };
        let mut rbuf = [0u8; 40];
        procstat_row_write(&r, &mut rbuf);
        assert_eq!(&rbuf[0..8], b"kt_ps_ab", "comm 零垫 8B 直拷");
        assert_eq!(rbuf[8], 0xef, "name_id 低字节在前（LE）");
        assert_eq!(rbuf[12], 2, "state 序数直拷");
        assert_eq!(rbuf[16], 0x0d, "cpu_ticks 低字节在前（LE）");
        assert_eq!(procstat_row_read(&rbuf), r, "行 round-trip 恒等");

        // 零垫截 8 的编码面：短名 comm 尾零（装配侧零初始化数组直拷——
        // 读方零垫裁尾归消费方）。
        let short = ProcStatRecV1 { comm: *b"ps\0\0\0\0\0\0", ..r };
        let mut sbuf = [0u8; 40];
        procstat_row_write(&short, &mut sbuf);
        assert_eq!(&sbuf[0..8], b"ps\0\0\0\0\0\0", "短名尾零保真");
        assert_eq!(procstat_row_read(&sbuf), short);
    }

    /// 满载上界算术恒等＋几何常量钉板：40 头 + ROWS_CAP×40 == 5160 字面
    /// 冻结；rec_size 域 == size_of::<行> 恒等（漂移即消费方步进错位）。
    #[test]
    fn procstat_max_and_geometry_identities() {
        assert_eq!(PROCSTAT_ROWS_CAP, 128);
        assert_eq!(PROCSTAT_SNAP_VER, 1);
        assert_eq!(core::mem::size_of::<ProcStatRecV1>(), 40);
        assert_eq!(
            TELEMETRY_PROCSTAT_MAX,
            core::mem::size_of::<ProcStatHdrV1>() + PROCSTAT_ROWS_CAP * core::mem::size_of::<ProcStatRecV1>()
        );
        assert_eq!(TELEMETRY_PROCSTAT_MAX, 5160);
        // 头 rec_size 自述域与行几何恒等（内核装配写进头的域）。
        let h = ProcStatHdrV1 {
            version: PROCSTAT_SNAP_VER,
            hdr_bytes: 40,
            rec_size: core::mem::size_of::<ProcStatRecV1>() as u32,
            rows: 0,
            seen: 0,
            cntfrq: 0,
            now_vct: 0,
        };
        assert_eq!(h.rec_size as usize, core::mem::size_of::<ProcStatRecV1>());
        assert_eq!(h.hdr_bytes as usize, core::mem::size_of::<ProcStatHdrV1>());
    }

    /// 0x64 `process_stats`：56B 定宽形状 + LE 编解码 round-trip
    ///（kernel 装配 ↔ berry-sys/berryctl 解析同一具——字段序/字节序即 ABI 面）。
    #[test]
    fn process_stats_shape_and_codec() {
        assert_eq!(PROCESS_STATS_VER, 1);
        assert_eq!(PROCESS_STATS_BYTES, 56);
        assert_eq!(core::mem::size_of::<ProcessStatsV1>(), 56);
        // 偏移钉板（repr(C) 无垫：u32×2 + u64×6 = 56B 整）。
        assert_eq!(core::mem::offset_of!(ProcessStatsV1, version), 0);
        assert_eq!(core::mem::offset_of!(ProcessStatsV1, live_threads), 4);
        assert_eq!(core::mem::offset_of!(ProcessStatsV1, cpu_ticks), 8);
        assert_eq!(core::mem::offset_of!(ProcessStatsV1, switches), 16);
        assert_eq!(core::mem::offset_of!(ProcessStatsV1, wakes), 24);
        assert_eq!(core::mem::offset_of!(ProcessStatsV1, energy_uj), 32);
        assert_eq!(core::mem::offset_of!(ProcessStatsV1, mem_bytes), 40);
        assert_eq!(core::mem::offset_of!(ProcessStatsV1, rsv), 48);

        let s = ProcessStatsV1 {
            version: PROCESS_STATS_VER,
            live_threads: 3,
            cpu_ticks: 0x0123_4567_89ab_cdef,
            switches: 7,
            wakes: 11,
            energy_uj: 0xfeed_face_dead_f00d,
            mem_bytes: 0,
            rsv: 0,
        };
        let mut raw = [0xffu8; 56];
        process_stats_write(&s, &mut raw);
        // LE 抽查（低字节在前）。
        assert_eq!(raw[0], 1, "version=1 的 LE 首字节");
        assert_eq!(raw[4], 3, "live_threads=3 的 LE 首字节");
        assert_eq!(raw[8], 0xef, "cpu_ticks 低字节在前（LE）");
        assert_eq!(raw[16], 7, "switches=7 的 LE 首字节");
        assert_eq!(raw[24], 11, "wakes=11 的 LE 首字节");
        assert_eq!(raw[32], 0x0d, "energy_uj 低字节在前（LE）");
        assert_eq!(&raw[40..48], &0u64.to_le_bytes(), "mem_bytes v1 恒 0");
        assert_eq!(&raw[48..56], &0u64.to_le_bytes(), "rsv 恒 0");
        assert_eq!(process_stats_read(&raw), s, "round-trip 恒等");
    }

    // ---- 开机双模式：op=5 头形状/编解码 + 跟读算法（撕裂行、gap、静默后读到
    // 末行）；op=6 记录编解码 + 环读区间；阶段词表与段末千分率 ----

    #[test]
    fn klog_follow_hdr_shape_and_codec() {
        assert_eq!(KLOG_FOLLOW_HDR, 48);
        assert_eq!(core::mem::size_of::<KlogFollowHdr>(), 48);
        assert_eq!(KLOG_FOLLOW_CPUS, 2);
        let h = KlogFollowHdr {
            cur: [0x1111_2222_3333_4444, 5],
            pos: [0x5555_6666_7777_8888, 9],
            gap: 0b10,
            n: [12, 345],
            rsv: 0,
        };
        let mut raw = [0u8; 48];
        klog_follow_hdr_write(&h, &mut raw);
        // 偏移钉板：cur@0/8、pos@16/24、gap@32、n@36/40、rsv@44（全 LE）。
        assert_eq!(&raw[0..8], &0x1111_2222_3333_4444u64.to_le_bytes());
        assert_eq!(&raw[24..32], &9u64.to_le_bytes());
        assert_eq!(&raw[32..36], &2u32.to_le_bytes());
        assert_eq!(&raw[36..40], &12u32.to_le_bytes());
        assert_eq!(&raw[40..44], &345u32.to_le_bytes());
        assert_eq!(klog_follow_hdr_read(&raw), h);
    }

    /// Wave 2BR：op=8 klog 跟随读 V2 头形状/编解码（16 核全域）。
    #[test]
    fn klog_follow_hdr_v2_shape_and_codec() {
        assert_eq!(TELEMETRY_OP_KLOGFOLLOW_V2, 8, "op=8（add-only 取号）");
        assert_eq!(KLOG_FOLLOW_CPUS_V2, 16, "V2 = 16 核全域");
        assert_eq!(KLOG_FOLLOW_V2_HDR, 328, "V2 头 328B");
        assert_eq!(KLOG_FOLLOW_V2_MAX, 16 * 16 * 1024, "V2 满载 256KiB");
        assert_eq!(core::mem::size_of::<KlogFollowHdrV2>(), 328);
        let mut cur = [0u64; 16];
        let mut pos = [0u64; 16];
        let mut n = [0u32; 16];
        for i in 0..16 {
            cur[i] = 0x1000_0000_0000_0000u64 + i as u64;
            pos[i] = 0x2000_0000_0000_0000u64 + i as u64;
            n[i] = 0x0300_0000u32 + i as u32;
        }
        let h = KlogFollowHdrV2 {
            cur,
            pos,
            gap: 0b1010_1010_1010_1010,
            n,
            rsv: 0,
        };
        let mut raw = [0u8; 328];
        klog_follow_hdr_v2_write(&h, &mut raw);
        // 抽查偏移钉板：cur[0]@0、cur[15]@120、pos[0]@128、pos[15]@248、
        // gap@256、n[0]@260、n[15]@320、rsv@324（全 LE）。
        assert_eq!(&raw[0..8], &cur[0].to_le_bytes());
        assert_eq!(&raw[120..128], &cur[15].to_le_bytes());
        assert_eq!(&raw[128..136], &pos[0].to_le_bytes());
        assert_eq!(&raw[248..256], &pos[15].to_le_bytes());
        assert_eq!(&raw[256..260], &0b1010_1010_1010_1010u32.to_le_bytes());
        assert_eq!(&raw[260..264], &n[0].to_le_bytes());
        assert_eq!(&raw[316..320], &n[14].to_le_bytes());
        assert_eq!(&raw[320..324], &n[15].to_le_bytes());
        assert_eq!(&raw[324..328], &0u32.to_le_bytes());
        assert_eq!(klog_follow_hdr_v2_read(&raw), h);
    }

    /// 跟读算法：按字节模拟一个 16 字节的环（写者 pos 推进 + 覆盖），
    /// 读者按 read_since 取段；三用例 + 撕裂行。
    #[test]
    fn klog_follow_read_since_cases() {
        const SZ: usize = 16;
        let mut ring = [0u8; SZ];
        let mut pos = 0usize;
        let put = |s: &[u8], ring: &mut [u8; SZ], pos: &mut usize| {
            for &b in s {
                ring[*pos % SZ] = b;
                *pos += 1;
            }
        };
        // 1) 首读（cur=0）：不拷、新游标对齐到 pos、无 gap。
        put(b"hello\n", &mut ring, &mut pos);
        let mut out = [0u8; 64];
        assert_eq!(klog_follow::read_since(&ring, pos, 0, &mut out), (6, 0, false));
        // 2) 正常增量：自 cur 起拷到 pos（含末行全部字节——「静默后读到末行」）。
        put(b"world\n", &mut ring, &mut pos);
        let (cur, n, gap) = klog_follow::read_since(&ring, pos, 6, &mut out);
        assert_eq!((cur, n, gap), (12, 6, false));
        assert_eq!(&out[..n], b"world\n");
        // 写者静默后再读：无新字节，游标不动。
        assert_eq!(klog_follow::read_since(&ring, pos, 12, &mut out), (12, 0, false));
        // 3) 回绕后增量：环内 [cur, pos) 跨过槽 0 边界也按旧→新拼出。
        put(b"abcdefgh", &mut ring, &mut pos); // pos=20，槽 12..15 + 0..3
        let (cur, n, gap) = klog_follow::read_since(&ring, pos, 12, &mut out);
        assert_eq!((cur, n, gap), (20, 8, false));
        assert_eq!(&out[..n], b"abcdefgh");
        // 4) gap：游标落后超过环长 → 从 pos−SIZE 起、置 gap、恰拷 SIZE 字节。
        put(b"0123456789abcdef0123", &mut ring, &mut pos); // pos=40
        let (cur, n, gap) = klog_follow::read_since(&ring, pos, 5, &mut out);
        assert_eq!((cur, n, gap), (40, SZ, true));
        assert_eq!(&out[..n], &ring[(40 - SZ) % SZ..].iter().chain(ring[..40 % SZ].iter()).copied().collect::<Vec<u8>>());
        // 5) 容量不足：只拷装得下的，新游标随实拷前进（尾部留下一轮）。
        let mut small = [0u8; 4];
        let (cur, n, gap) = klog_follow::read_since(&ring, pos, 20, &mut small);
        assert_eq!((cur, n, gap), (28, 4, true)); // 20 落后 20 字节 > 16 → gap，从 24 起拷 4 → 新游标 28
        let mut small = [0u8; 4];
        assert_eq!(klog_follow::read_since(&ring, pos, 36, &mut small), (40, 4, false));
        // 6) 乱填游标（cur > pos）：对齐到 pos，不拷不 gap。
        assert_eq!(klog_follow::read_since(&ring, pos, 100, &mut out), (pos, 0, false));
        // 7) 撕裂行：写者写到半行时读者读到的就是半行（尾部留给下一轮拼接）。
        let mut r2 = [0u8; SZ];
        let mut p2 = 0usize;
        put(b"line1\nlin", &mut r2, &mut p2);
        let (c, n, _) = klog_follow::read_since(&r2, p2, 0, &mut out);
        assert_eq!((c, n), (p2, 0));
        put(b"e2\n", &mut r2, &mut p2);
        let (_, n, _) = klog_follow::read_since(&r2, p2, c, &mut out);
        assert_eq!(&out[..n], b"e2\n");
        // 8) 零长环：不拷不 panic。
        assert_eq!(klog_follow::read_since(&[], 5, 1, &mut out), (1, 0, false));
    }

    #[test]
    fn klog_follow_read_since_atomic_matches_plain() {
        use core::sync::atomic::{AtomicU8, Ordering};
        const SZ: usize = 16;
        let ring = [const { AtomicU8::new(0) }; SZ];
        let mut plain = [0u8; SZ];
        let mut pos = 0usize;
        for &b in b"hello\nworld\nabcdefgh0123456789" {
            ring[pos % SZ].store(b, Ordering::Relaxed);
            plain[pos % SZ] = b;
            pos += 1;
        }
        for &(cur, out_len) in &[(0usize, 32usize), (16, 32), (20, 8), (5, 32), (50, 32)] {
            let mut out_a = vec![0u8; out_len];
            let mut out_p = vec![0u8; out_len];
            let ra = klog_follow::read_since_atomic(&ring, pos, cur, &mut out_a);
            let rp = klog_follow::read_since(&plain, pos, cur, &mut out_p);
            assert_eq!(ra, rp, "cur={} out_len={}", cur, out_len);
            assert_eq!(out_a[..ra.1], out_p[..rp.1]);
        }
        let mut out_empty = [0u8; 4];
        assert_eq!(klog_follow::read_since_atomic(&[], 5, 1, &mut out_empty), (1, 0, false));
    }

    #[test]
    fn boot_rec_shape_and_codec() {
        assert_eq!(BOOT_EV_HDR, 16);
        assert_eq!(BOOT_EV_REC, 16);
        assert_eq!(BOOT_EV_RING, 256);
        assert_eq!(BOOT_EV_CAP, 4112);
        assert_eq!(core::mem::size_of::<BootRec>(), 16);
        let r = BootRec { id: 28, arg: 0xDEAD_BEEF, t_ns: 0x0123_4567_89AB_CDEF };
        let mut raw = [0u8; 16];
        boot_rec_write(&r, &mut raw);
        assert_eq!(&raw[0..4], &28u32.to_le_bytes());
        assert_eq!(&raw[4..8], &0xDEAD_BEEFu32.to_le_bytes());
        assert_eq!(&raw[8..16], &0x0123_4567_89AB_CDEFu64.to_le_bytes());
        assert_eq!(boot_rec_read(&raw), r);
        let mut h = [0xAAu8; 16];
        boot_ev_hdr_write(0xFEDC_BA98_7654_3210, &mut h);
        assert_eq!(boot_ev_hdr_read(&h), 0xFEDC_BA98_7654_3210);
        assert_eq!(&h[8..16], &[0u8; 8], "保留域须写零");
    }

    #[test]
    fn boot_ring_read_cases() {
        // 无新记录：n=0、游标不动、无 gap。
        assert_eq!(boot_ring::read(7, 7, 16), (7, 0, false));
        assert_eq!(boot_ring::read(7, 3, 16), (7, 0, false));
        // 正常增量。
        assert_eq!(boot_ring::read(0, 5, 16), (0, 5, false));
        assert_eq!(boot_ring::read(2, 9, 3), (2, 3, false));
        // 落后超过环长且容量不足：从最老一条（pos−256=44）起给装得下的 10 条、置 gap。
        assert_eq!(boot_ring::read(0, 300, 10), (44, 10, true));
        // 落后超过环长：从最老一条（pos−256）起、置 gap。
        assert_eq!(boot_ring::read(0, 257, 256), (1, 256, true));
        assert_eq!(boot_ring::read(3, 300, 256), (44, 256, true));
        // 恰好一环：不算 gap。
        assert_eq!(boot_ring::read(4, 260, 256), (4, 256, false));
    }

    #[test]
    fn stage_table_pinned() {
        assert_eq!(STAGE_LOADER_ALL, [1, 2, 3, 4, 5]);
        assert_eq!((STAGE_KERNEL_ENTRY, STAGE_KERNEL_MM, STAGE_KERNEL_FB), (10, 11, 12));
        assert_eq!((STAGE_KERNEL_ROOTFS, STAGE_KERNEL_SCHED, STAGE_KERNEL_SVCMGR), (13, 14, 15));
        assert_eq!(STAGE_KTEST_SELFTEST, 30);
        assert_eq!((STAGE_SYS_VBLK, STAGE_SYS_GUIFBD, STAGE_SYS_WMD), (20, 21, 22));
        assert_eq!((STAGE_SYS_INPUTD, STAGE_SYS_FS), (23, 24));
        assert_eq!((STAGE_LAUNCH_SPAWN, STAGE_LAUNCH_READY, STAGE_LAUNCH_ROUTE, STAGE_DESKTOP), (25, 26, 27, 28));
        // 词表：号段钉板，域外拒。
        for id in 1..=5 {
            assert!(stage_known(id), "id={id}");
            assert!(!stage_user_postable(id));
        }
        for id in 10..=15 {
            assert!(stage_known(id), "id={id}");
            assert!(!stage_user_postable(id));
        }
        for id in 20..=28 {
            assert!(stage_known(id) && stage_user_postable(id), "id={id}");
        }
        assert!(stage_known(30));
        for id in [0u32, 6, 9, 16, 19, 29, 31, 100, u32::MAX] {
            assert!(!stage_known(id), "id={id} 须域外");
            assert!(!stage_user_postable(id), "id={id} 须不可投递");
        }
        // 段末千分率：单调递增，装载器纪元末 390、内核纪元末 440；用户态段无值。
        let ids: Vec<u32> = STAGE_LOADER_ALL.to_vec().into_iter().chain(10..=15).collect();
        let ends: Vec<u16> = ids.iter().filter_map(|&id| stage_end_permille(id)).collect();
        assert_eq!(ends, vec![10, 60, 200, 370, 390, 400, 405, 410, 425, 432, 440]);
        assert!(ends.windows(2).all(|w| w[0] < w[1]));
        assert_eq!(stage_end_permille(30), None);
        assert_eq!(stage_end_permille(20), None);
        assert_eq!(stage_end_permille(28), None);
    }
}
