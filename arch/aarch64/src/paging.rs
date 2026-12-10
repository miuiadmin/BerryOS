//! ARM64 stage-1 页表项定义与描述符构造（4KiB granule、39-bit VA）。
//!
//! 描述符格式见 ARMv8 ARM D8.2（VMSAv8-64 stage-1）。boot 页表用 **2MiB 块描述符**
//! （L2 叶子）做大区身份映射——这是启动期标准做法（rCore-aarch64 / Linux early boot
//! 同此），**不违反** ADR「无大页」：那条针对用户可见的大页特性 / 分配器，而非 boot
//! 期块映射。未来动态映射（Phase 2 每进程）用 4KiB 叶子（[`page_descriptor`] 已备）。
//!
//! 位布局与 zCore（MIT 参考）一致：table/page 描述符 bit[1]=1（0b11），块描述符 bit[1]=0
//! （0b01）；AF(bit10) 必须 1（QEMU 上否则 fault）。

/// 每张表项数（4KiB 表 / 8 字节）。
pub const PTES_PER_TABLE: usize = 512;

// ---- 描述符位（stage-1）----
const VALID: u64 = 1 << 0; // 有效
const TABLE_OR_PAGE: u64 = 1 << 1; // 表描述符 / L3 页描述符（块描述符此位=0）
const AF: u64 = 1 << 10; // Access Flag：QEMU 上必须为 1

/// MAIR attr 字段移位 + 取值。
const ATTRIDX_SHIFT: u64 = 2;
/// attr 索引 0 → MAIR attr0 = 0x00 = Device-nGnRnE。
pub const ATTR_DEVICE: u64 = 0 << ATTRIDX_SHIFT;
/// attr 索引 1 → MAIR attr1 = 0xFF = Normal WB RA+WA。
pub const ATTR_NORMAL: u64 = 1 << ATTRIDX_SHIFT;

/// 可共享性（stage-1 SH 字段，bits[9:8]）。
pub const SH_NONE: u64 = 0;
pub const SH_INNER: u64 = 0b11 << 8;

/// AP bits[7:6]=00：仅 EL1 读写（EL0 不可访问）。Phase 2 用户页放宽到 AP=01。
pub const AP_EL1_RW: u64 = 0 << 6;

/// AP bits[7:6]=10：EL1 只读——Vmar `protect` 降权用（2b-3）。2b-4 用户页另用
/// 01（EL0/EL1 读写）/ 11（EL0/EL1 只读），编码已预留此处对齐。
pub const AP_RO: u64 = 0b10 << 6;

/// AP bits[7:6]=01：EL0/EL1 均读写——用户页（2b-4 首个）。页描述符不设
/// UXN/PXN → 用户页可执行（代码页即数据属性；NX 随
/// `docs/安全与硬件隔离设计-v1.0.md` v2 批次开）。
pub const AP_USER_RW: u64 = 0b01 << 6;

/// AP bits[7:6]=11：EL0/EL1 均只读——vDSO 数据页（W3-Q106 首个消费者，
/// 原「留 v2 按需」兑现：clock_read MONOTONIC vDSO 化需要用户态只读数据
/// 页——可写 = 用户自改 freq 假钟，只读 = 换算参数只出自内核）。
pub const AP_USER_RO: u64 = 0b11 << 6;

/// Privileged Execute-Never（bit 53）：禁止 EL1 取指执行（SMEP + 内核直映数据防执行）。
pub const PXN: u64 = 1 << 53;
/// Unprivileged Execute-Never（bit 54）：禁止 EL0 取指执行。
pub const UXN: u64 = 1 << 54;


/// MAIR_EL1 取值：attr0=Device-nGnRnE、attr1=Normal WB RA+WA、attr2=Normal 非缓存。
pub const MAIR_EL1: u64 = 0x00 | (0xFF << 8) | (0x44 << 16);

/// 构造 L1/L2 **表描述符**（指向下一级表）。bits[1:0]=0b11。
#[inline(always)]
pub const fn table_descriptor(next_table_addr: usize) -> u64 {
    (next_table_addr as u64) | VALID | TABLE_OR_PAGE
}

/// 构造 2MiB **块描述符**（L2 叶子）。bits[1:0]=0b01。
///
/// `pa` 须 2MiB 对齐（低位归零，与 bits[11:0] 的属性字段不重叠）。
#[inline(always)]
pub const fn block_descriptor(pa: usize, attr: u64, shareability: u64) -> u64 {
    (pa as u64) | VALID | attr | AP_EL1_RW | shareability | AF
}

/// 构造带 `PXN | UXN` 禁执行的 2MiB **块描述符**（Wave 0 W0-6a：Device MMIO 与内核外直映 RAM）。
#[inline(always)]
pub const fn block_descriptor_xn(pa: usize, attr: u64, shareability: u64) -> u64 {
    block_descriptor(pa, attr, shareability) | PXN | UXN
}

/// nG（non-Global，bit[11]）：用户叶子必置 1——per-ASID 语义的地基。global（0）项
/// **不参与** `tlbi aside1*` 按号失效（§5.1 坑「TLB」），用户映射若 global 会跨 ASID
/// 泄漏（同 VA 两 ASID 互见旧映射）。
const NG: u64 = 1 << 11;

/// 构造 4KiB **页描述符**（L3 叶子，用户映射——nG=1、per-ASID）。
#[allow(dead_code)]
#[inline(always)]
pub const fn page_descriptor(pa: usize, attr: u64, shareability: u64) -> u64 {
    (pa as u64) | VALID | TABLE_OR_PAGE | attr | AP_EL1_RW | shareability | AF | NG
}

/// W3-Q104 / Wave 0 W0-6a：构造内核高半 4KiB **页描述符**（L3 叶子，块拆分用）——
/// 支持显式 `ap` 与 `xn`（`UXN` 用于 `.text` 只读可执行，`PXN | UXN` 用于
/// `.rodata` / `SYSCALLS` / `.data` / `.bss` / 栈禁执行）。
#[inline(always)]
pub const fn page_descriptor_kernel(pa: usize, ap: u64, xn: u64) -> u64 {
    (pa as u64) | VALID | TABLE_OR_PAGE | ATTR_NORMAL | SH_INNER | AF | ap | xn
}
