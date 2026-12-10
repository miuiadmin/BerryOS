//! Lock Model #62 Wave 2C：Per-CPU Slab 弹匣几何与滞回策略单源纯面（零 `unsafe`）。
//!
//! **动机**：现役 `kernel/src/heap.rs` 每一次小对象 `alloc`/`dealloc`（8..=2048 B）均需争夺
//! 全局 `ALLOC_LOCK` 并修改全局 `freelists`，在多核 SMP 下造成严重的跨核锁争用与缓存行乒乓。
//! 本模块按 Bonwick `kmem` / Linux `SLUB` 思想定义零 `unsafe` 的每核弹匣参数单源：
//! - **反比尺寸上限**：小对象给大弹匣、大对象给小弹匣，使单核全部 9 档总滞留上限严格
//!   `<= 16 KiB`（实算 `14,336 B`，兼容 36 MiB 嵌入式极低内存机型）；
//! - **半满滞回批量（`cap / 2`）**：空弹匣一次进货 `cap / 2` 枚、满弹匣一次退货 `cap / 2` 枚，
//!   在临界水位附近彻底杜绝「1 alloc + 1 dealloc 反复撞全局锁」的边界震荡。

use crate::SLAB_CLASSES;

/// 每核弹匣支持的最大 CPU 数（对齐 `lkface` / `polface` 16 核规模）。
pub const MAG_CPUS_MAX: usize = 16;

/// 9 档 size-class（8, 16, 32, 64, 128, 256, 512, 1024, 2048 B）的每核弹匣槽容量。
/// 总最坏滞留 = 32*8 + 32*16 + 24*32 + 16*64 + 12*128 + 8*256 + 4*512 + 2*1024 + 2*2048
///            = 256 + 512 + 768 + 1024 + 1536 + 2048 + 2048 + 2048 + 4096 = 14,336 B (14 KiB < 16 KiB)。
pub const MAG_CAPS: [usize; SLAB_CLASSES.len()] = [32, 32, 24, 16, 12, 8, 4, 2, 2];

/// 单核全 9 档最坏滞留字节数（编译期求值）。
pub const fn per_cpu_mag_worst_bytes() -> usize {
    let mut sum = 0usize;
    let mut i = 0usize;
    while i < SLAB_CLASSES.len() {
        sum += SLAB_CLASSES[i] * MAG_CAPS[i];
        i += 1;
    }
    sum
}

/// 单核滞留硬红线：<= 16 KiB/CPU（16 核最坏总计 <= 224 KiB）。
pub const PER_CPU_MAG_BUDGET_BYTES: usize = 16 * 1024;
const _: () = assert!(per_cpu_mag_worst_bytes() <= PER_CPU_MAG_BUDGET_BYTES);

/// 取第 `ci` 档 size-class 的每核弹匣最大槽容量。
#[inline]
pub const fn mag_cap(ci: usize) -> usize {
    MAG_CAPS[ci]
}

/// 空弹匣向全局 `ALLOC_LOCK` 批量进货数（`cap / 2`，至少 1）。
#[inline]
pub const fn mag_refill_batch(ci: usize) -> usize {
    let h = MAG_CAPS[ci] / 2;
    if h == 0 { 1 } else { h }
}

/// 满弹匣向全局 `ALLOC_LOCK` 批量退货数（`cap / 2`，至少 1）。
#[inline]
pub const fn mag_drain_batch(ci: usize) -> usize {
    let h = MAG_CAPS[ci] / 2;
    if h == 0 { 1 } else { h }
}

/// 滞回判定模型：给定当前弹匣余量 `len` 与档位 `ci`，一次 `alloc` 需要向全局进货？
#[inline]
pub const fn needs_refill(len: usize) -> bool {
    len == 0
}

/// 滞回判定模型：给定当前弹匣余量 `len` 与档位 `ci`，一次 `dealloc` 需要向全局退货？
#[inline]
pub const fn needs_drain(len: usize, ci: usize) -> bool {
    len >= MAG_CAPS[ci]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn budget_and_hysteresis_laws() {
        assert_eq!(per_cpu_mag_worst_bytes(), 14_336);
        assert!(per_cpu_mag_worst_bytes() <= PER_CPU_MAG_BUDGET_BYTES);
        for ci in 0..SLAB_CLASSES.len() {
            let cap = mag_cap(ci);
            let refill = mag_refill_batch(ci);
            let drain = mag_drain_batch(ci);
            assert!(cap >= 2, "每档容量须 >= 2 以建立滞回带");
            assert!(refill >= 1 && refill <= cap);
            assert!(drain >= 1 && drain <= cap);
            // 进货后水位 = refill - 1（留 1 枚给调用方）< cap，不会立即触发退货
            assert!(!needs_drain(refill - 1, ci));
            // 退货后水位 = cap - drain + 1 > 0，不会立即触发进货
            assert!(!needs_refill(cap - drain));
        }
    }

    #[test]
    fn hysteresis_eliminates_boundary_oscillation() {
        // 对每个档位模拟 1000 次「1 alloc + 1 dealloc」边界交替：
        // 首次触发 1 次 refill 后，余下 999 次交替全部命中本地弹匣，全局锁触碰次数恒为 1！
        for ci in 0..SLAB_CLASSES.len() {
            let mut local = 0usize;
            let mut global_trips = 0usize;
            for _ in 0..1000 {
                // alloc
                if needs_refill(local) {
                    global_trips += 1;
                    local += mag_refill_batch(ci);
                }
                local -= 1;
                // dealloc
                if needs_drain(local, ci) {
                    global_trips += 1;
                    local -= mag_drain_batch(ci);
                }
                local += 1;
            }
            assert_eq!(
                global_trips, 1,
                "class {ci}: 半满滞回下 1000 次交替 alloc/dealloc 全局锁触碰须恒为 1"
            );
        }
    }
    // 容量与批量的字面钉板（半满滞回 = cap / 2）：改表即改每核滞留预算，先过这里。
    #[test]
    fn caps_and_half_batches_are_pinned_literals() {
        assert_eq!(MAG_CAPS, [32, 32, 24, 16, 12, 8, 4, 2, 2]);
        for ci in 0..SLAB_CLASSES.len() {
            assert_eq!(mag_refill_batch(ci), MAG_CAPS[ci] / 2, "class {ci} 进货批");
            assert_eq!(mag_drain_batch(ci), MAG_CAPS[ci] / 2, "class {ci} 退货批");
        }
        assert_eq!((mag_refill_batch(0), mag_drain_batch(8)), (16, 1));
        // 16 核最坏滞留 = 14,336 × 16 = 224 KiB
        assert_eq!(per_cpu_mag_worst_bytes() * MAG_CPUS_MAX, 224 * 1024);
    }
    // 退货判的边界：余量恰达容量就必须退——本地滞留以 cap 为硬顶，多留一枚就破每核预算；
    // 到顶之前不退（滞回带的下半段留给本地）。
    #[test]
    fn needs_drain_boundary_is_exactly_the_cap() {
        for ci in 0..SLAB_CLASSES.len() {
            let cap = mag_cap(ci);
            for len in 0..=cap + 3 {
                assert_eq!(needs_drain(len, ci), len >= cap, "class {ci} len={len}");
            }
            assert_eq!(needs_drain(usize::MAX, ci), true);
        }
    }
}
