//! berry-clfface —— intent 分类器纯函数面（CP-13 v3 首刀）。
//!
//! ## 定位
//!
//! - **只对 `INTENT_UNSPECIFIED (0x00)` 定档**——显式声明/消息借入
//!   已定档者不碰（错只错一档的保守入口）；
//! - **只用第一级特征**（`wakes` / `switches`——QEMU 可靠纪律，不依赖
//!   PMU/AMU 真机面）；
//! - **判定律单源在此**；`sched` 侧 `Fair::tick` 消费即唯一事实源。
//!
//! ## 词汇
//!
//! - `INTENT_INTERACTIVE (0x02)`：唤醒密度显著高于切换密度——外设/IPC
//!   事件驱动、短跑长睡的交互面；
//! - `INTENT_UTILITY (0x03)`：两密度同量级——常态计算面；
//! - `INTENT_BACKGROUND (0x04)`：切换密度显著高于唤醒密度——长跑少醒
//!   的批处理/后台面。
//!
//! ## 纪律
//!
//! - **样本下限**（`MIN_SAMPLES`）：`wakes`/`switches` 任一不足即返
//!   `INTENT_UNSPECIFIED`（不猜）；
//! - **比值阈值**（`RATIO`）：`wakes ≥ RATIO × switches` → INTERACTIVE，
//!   `switches ≥ RATIO × wakes` → BACKGROUND，其余 UTILITY；
//! - **零分配、零锁、零原子**——纯函数，host 可测钉板。

#![no_std]

use berry_intface::{
    INTENT_BACKGROUND, INTENT_INTERACTIVE, INTENT_UNSPECIFIED, INTENT_UTILITY,
};

/// 样本下限：`wakes`/`switches` 任一低于此值即不定档（`UNSPECIFIED`）。
pub const MIN_SAMPLES: u64 = 8;

/// 密度比阈值：一侧 ≥ 另一侧的此倍数才判该侧显著。
pub const RATIO: u64 = 2;

/// 按「唤醒密度 / 切换密度」给 `INTENT_UNSPECIFIED` 任务定档。
///
/// - `wakes < MIN_SAMPLES || switches < MIN_SAMPLES` → `INTENT_UNSPECIFIED`
///   （样本不足，不猜）；
/// - `wakes / RATIO ≥ switches` → `INTENT_INTERACTIVE`（唤醒密度显著高）；
/// - `switches / RATIO ≥ wakes` → `INTENT_BACKGROUND`（切换密度显著高）；
/// - 其余 → `INTENT_UTILITY`。
///
/// 调用方纪律：**只对 `intent_declared == INTENT_UNSPECIFIED` 的任务消费**
/// ——已显式声明或消息借入定档者不碰。
#[inline]
pub fn classify(wakes: u64, switches: u64) -> u8 {
    if wakes < MIN_SAMPLES || switches < MIN_SAMPLES {
        return INTENT_UNSPECIFIED;
    }
    if wakes / RATIO >= switches {
        INTENT_INTERACTIVE
    } else if switches / RATIO >= wakes {
        INTENT_BACKGROUND
    } else {
        INTENT_UTILITY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insufficient_samples_is_unspecified() {
        assert_eq!(classify(0, 0), INTENT_UNSPECIFIED);
        assert_eq!(classify(7, 100), INTENT_UNSPECIFIED);
        assert_eq!(classify(100, 7), INTENT_UNSPECIFIED);
    }

    #[test]
    fn wake_dense_is_interactive() {
        assert_eq!(classify(16, 8), INTENT_INTERACTIVE);
        assert_eq!(classify(100, 50), INTENT_INTERACTIVE);
        assert_eq!(classify(100, 49), INTENT_INTERACTIVE);
    }

    #[test]
    fn switch_dense_is_background() {
        assert_eq!(classify(8, 16), INTENT_BACKGROUND);
        assert_eq!(classify(50, 100), INTENT_BACKGROUND);
        assert_eq!(classify(49, 100), INTENT_BACKGROUND);
    }

    #[test]
    fn balanced_is_utility() {
        assert_eq!(classify(8, 8), INTENT_UTILITY);
        assert_eq!(classify(99, 50), INTENT_UTILITY);
        assert_eq!(classify(50, 99), INTENT_UTILITY);
        assert_eq!(classify(1000, 1000), INTENT_UTILITY);
    }
}
