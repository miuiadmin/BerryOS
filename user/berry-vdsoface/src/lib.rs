//! berry-vdsoface —— vDSO 数据页布局与换算纯函数面（W3-Q106，03 号审计机会三）。
//!
//! clock_read(0x61, CLOCK_MONOTONIC) 的 vDSO 化单源：内核把 CNTFRQ 快照进
//! 一个只读数据页（`Perm::UserRo` 映射进每个用户 AS 固定 VA），用户态
//! `mrs cntvct_el0`（EL0VCTEN 自 timer::init 已开）+ 页内参数换算，整号
//! 不陷 SVC。REALTIME（id=1）不走页——rtc 注入面语义仍归 syscall 回落。
//!
//! 页布局（v1，u64 域，小端 = 端序即宿主）：
//!
//! ```text
//! +0x00  magic    0x42525644_4f533130 ("BRVDSO10")
//! +0x08  freq     CNTFRQ_EL0 快照（Hz；0 = 页未就绪 → 回落 syscall）
//! +0x10  seq      版本序（v1 恒 0：boot 一次写定终生不变）
//! +0x18  ..       保留（0 填充；REALTIME epoch 随 v2 seqlock 扩展）
//! +0x40  motion   对齐原子 u32（小端）；0=旧页/未发布，非零编码归 tierface
//! +0x44  ..       保留，全部为 0
//! ```
//!
//! 纪律：布局常量与换算式是**冻结 ABI 面**——magic/version 域只可追加
//! （`docs/系统调用ABI设计-v1.0.md` add-only 同精神）；换算式与内核
//! `sys_clock_read` 逐位同式（先商后余防中间溢出——ticks×1e9 在 ~5 分钟
//! 处溢 u64，拆两项后 ~584 年），两处不得各自漂移（本 crate 即单源）。

#![cfg_attr(not(test), no_std)]

/// vDSO 数据页在用户 VA 的固定映射地址。
///
/// 选址论证（2026-11-19 全带扫描）：映像带 0x1000+（ELF 帽 16MiB → 顶
/// ≤0x1052_0000）/ mmap 窗 0x5000_0000 / pthread 栈 bump 0x6000_0000 /
/// MMIO 0x7000_0000、fb 0x7100_0000 / USER_TOP 2^39——0x4800_0000 落映像
/// 带顶与 mmap 窗之间的大空档，与所有带大幅隔离；页对齐。ktest
/// rogue_ptr 模板占用 0x4000_0000（读未映射 VA 杀进程判例），故避让。
pub const VDSO_VA: usize = 0x4800_0000;

/// 数据页 magic（"BRVDSO10" —— BerryOS vDSO 布局 v1.0）。
pub const VDSO_MAGIC: u64 = 0x4252_5644_4f53_3130;

/// 页内 `freq` 域偏移。
pub const VDSO_OFF_FREQ: usize = 0x08;

/// 页内 `seq` 域偏移（v1 恒 0；REALTIME epoch 扩展预留）。
pub const VDSO_OFF_SEQ: usize = 0x10;

/// 数据页大小（一页 = 4096B；映射粒度口径）。
pub const VDSO_PAGE: usize = 4096;

/// 系统动效上限：即便系统关闭所有动画，时钟页仍有效，两个信号互不相干。
pub const VDSO_OFF_MOTION: usize = 0x40;
const _: () = {
    assert!(VDSO_OFF_MOTION >= VDSO_OFF_SEQ + 8);
    assert!(VDSO_OFF_MOTION % 64 == 0 && VDSO_OFF_MOTION + 4 <= VDSO_PAGE);
};

/// ticks → 纳秒（与内核 `sys_clock_read` 同式：先商后余防中间溢出）。
///
/// `freq == 0` → `None`（页未就绪/异常频率——调用方回落 syscall）；
/// 纯函数无副作用，host 对拍内核两除式逐位一致。
pub const fn ticks_to_ns(ticks: u64, freq: u64) -> Option<u64> {
    if freq == 0 {
        return None;
    }
    Some((ticks / freq) * 1_000_000_000 + ((ticks % freq) * 1_000_000_000) / freq)
}

/// 从数据页 16 字节头判页有效性（magic + freq 非 0）。
///
/// `head` = 页首 16B（magic 域 + freq 域小端读）。旧内核/未映射页由调用方
/// fault 兜底，本谓词只判「已映射页是否就绪」。
pub const fn page_ready(head: [u8; 16]) -> bool {
    u64::from_le_bytes([head[0], head[1], head[2], head[3], head[4], head[5], head[6], head[7]])
        == VDSO_MAGIC
        && u64::from_le_bytes([
            head[8], head[9], head[10], head[11], head[12], head[13], head[14], head[15],
        ]) != 0
}

/// K6 vDSO 页防线谓词：请求区间 `[start, start+len)` 是否与 vDSO 数据页
/// `[VDSO_VA, VDSO_VA + VDSO_PAGE)` 相交。
///
/// 相交即真——不等精确命中：页内子段、含页的更大区间、自左右两侧探入均
/// 算；紧邻（`start+len == VDSO_VA` 或 `start == VDSO_VA + VDSO_PAGE`）不算。
/// `len == 0` 空段恒假；`start + len` 回绕恒真（保守拒绝——回绕请求本身即
/// 非法区间，一并按命中处理）。纯判定零副作用，`const fn`；消费点 = 内核
/// `sys_vmar_protect` / `sys_vmar_unmap` 入口（命中 → -EINVAL，任何 Vmar
/// 句柄同律——防线在 syscall 层，Vmar 方法不设）。
pub const fn range_hits_vdso(start: u64, len: u64) -> bool {
    if len == 0 {
        return false;
    }
    match start.checked_add(len) {
        Some(end) => start < (VDSO_VA + VDSO_PAGE) as u64 && (VDSO_VA as u64) < end,
        None => true,
    }
}

/// 编译期钉：谓词须 const 可用，且整页精确命中为真（no_std 构建同验）。
const _: () = assert!(range_hits_vdso(VDSO_VA as u64, VDSO_PAGE as u64));

#[cfg(test)]
mod tests {
    use super::*;

    /// 内核两除式逐位对拍（同式自证 + 溢出安全域抽查）。
    #[test]
    fn ticks_to_ns_matches_kernel_formula() {
        // QEMU virt 实测频率 62.5MHz。
        let f = 62_500_000u64;
        for t in [0u64, 1, 62_500, 62_500_000, 62_500_000_000, u64::MAX / 64] {
            let got = ticks_to_ns(t, f).unwrap();
            let want = (t / f) * 1_000_000_000 + ((t % f) * 1_000_000_000) / f;
            assert_eq!(got, want, "ticks={t}");
        }
        // 整秒域：1s/10s/584 年界内抽查。
        assert_eq!(ticks_to_ns(f, f).unwrap(), 1_000_000_000);
        assert_eq!(ticks_to_ns(10 * f, f).unwrap(), 10_000_000_000);
    }

    /// freq=0 → None（回落语义的谓词面）。
    #[test]
    fn ticks_to_ns_zero_freq_none() {
        assert!(ticks_to_ns(123, 0).is_none());
    }

    /// 非二次幂频率（真机形态）精度抽查：误差 ≤ 1ns（双除式本身精确，
    /// 此处钉「商余拆项不引入额外误差」）。
    #[test]
    fn ticks_to_ns_non_pow2_exact() {
        let f = 19_200_000u64; // 常见板级频率
        for t in [1u64, f - 1, f, f + 1, 123_456_789u64] {
            let want = (t / f) * 1_000_000_000 + ((t % f) * 1_000_000_000) / f;
            assert_eq!(ticks_to_ns(t, f).unwrap(), want);
        }
    }

    /// 页头谓词：magic+freq 组合四态。
    #[test]
    fn page_ready_gate() {
        let mut head = [0u8; 16];
        assert!(!page_ready(head)); // 全零页
        head[..8].copy_from_slice(&VDSO_MAGIC.to_le_bytes());
        assert!(!page_ready(head)); // magic 对 freq=0（未就绪）
        head[8..].copy_from_slice(&62_500_000u64.to_le_bytes());
        assert!(page_ready(head)); // 就绪
        head[0] ^= 0xff;
        assert!(!page_ready(head)); // magic 坏
    }

    /// 布局常量钉板（冻结 ABI 面——漂移即编译期炸响）。
    #[test]
    fn layout_frozen() {
        assert_eq!(VDSO_VA % VDSO_PAGE, 0);
        assert_eq!(VDSO_OFF_FREQ, 8);
        assert_eq!(VDSO_OFF_SEQ, 16);
        assert_eq!(VDSO_OFF_MOTION, 64);
        assert!(range_hits_vdso((VDSO_VA + VDSO_OFF_MOTION) as u64, 4));
        assert_eq!(VDSO_MAGIC, 0x4252_5644_4f53_3130); // "BRVDSO10"
    }

    /// K6 vDSO 页防线谓词：相交矩阵（精确命中 / 左右侧探入 / 包含整页 /
    /// 紧邻不交 / 空段）。P = 页基，N = 页长。
    #[test]
    fn range_hits_vdso_matrix() {
        const P: u64 = VDSO_VA as u64;
        const N: u64 = VDSO_PAGE as u64;
        // 精确命中：整页、页首/页尾各 1 字节、页内后半子段。
        assert!(range_hits_vdso(P, N), "K6：精确命中整页须判相交");
        assert!(range_hits_vdso(P, 1), "K6：页首 1 字节须判相交");
        assert!(range_hits_vdso(P + N - 1, 1), "K6：页尾 1 字节须判相交");
        assert!(range_hits_vdso(P + 0x800, 0x800), "K6：页内后半子段须判相交");
        // 左侧相交：请求起于页前、尾段探入页首。
        assert!(range_hits_vdso(P - 0x800, 0x1000), "K6：左侧探入页首须判相交");
        assert!(range_hits_vdso(P - 3 * N, 4 * N), "K6：左侧跨三页后探入须判相交");
        // 右侧相交：请求起于页内、伸出页尾。
        assert!(range_hits_vdso(P + 0x800, 0x1000), "K6：自页内伸出页尾须判相交");
        // 包含整页。
        assert!(range_hits_vdso(P - N, 3 * N), "K6：包含整页的更大区间须判相交");
        assert!(range_hits_vdso(0x1000, P + N - 0x1000), "K6：自用户区底盖到页尾须判相交");
        // 相邻不交：下沿、上沿、页首前 1 字节；远离页的普通带。
        assert!(!range_hits_vdso(P - N, N), "K6：紧邻下沿不交");
        assert!(!range_hits_vdso(P + N, N), "K6：紧邻上沿不交");
        assert!(!range_hits_vdso(P - 1, 1), "K6：页首前 1 字节不交");
        assert!(!range_hits_vdso(0x1000, N), "K6：映像带普通页不交");
        assert!(!range_hits_vdso(0x5000_0000, 0x1000_0000), "K6：mmap 窗不交");
        // len 为 0：空段恒不交（起点在页内、页外皆然）。
        assert!(!range_hits_vdso(P, 0), "K6：len 为 0（起点在页首）不交");
        assert!(!range_hits_vdso(P + 0x800, 0), "K6：len 为 0（起点在页内）不交");
    }

    /// K6：`start + len` 回绕的请求按相交处理（保守拒绝）。
    #[test]
    fn range_hits_vdso_wraparound_is_hit() {
        const P: u64 = VDSO_VA as u64;
        const N: u64 = VDSO_PAGE as u64;
        assert!(range_hits_vdso(P, u64::MAX), "K6：起于页首、长 u64::MAX 回绕须判相交");
        assert!(range_hits_vdso(u64::MAX - 0xFFF, 0x2000), "K6：跨地址空间顶回绕须判相交");
        assert!(range_hits_vdso(u64::MAX, 1), "K6：末地址起 1 字节回绕须判相交");
        assert!(range_hits_vdso(0, u64::MAX), "K6：盖满 [0, 2^64-1) 不回绕亦相交");
        // 对照：恰不回绕的顶界区间 [页尾, 2^64-1) 不含页 → 不交。
        assert!(!range_hits_vdso(P + N, u64::MAX - (P + N)), "K6：[页尾, 2^64-1) 不回绕不交");
    }
}
