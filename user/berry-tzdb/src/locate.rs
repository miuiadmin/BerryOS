//! 跳变表上的二分定位：数出「发生时刻不晚于 `unix`」的跳变有几条。
//!
//! 跳变时刻是 8 字节小端的 i64，直接在字节上读，不借对齐——表映射进来落在什么地址都能读。

/// 「时刻不晚于 `unix`」的跳变条数（0..=跳变数）。跳变时刻恰好等于 `unix` 的那一条算在内
/// ——跳变时刻本身已经取新偏移。
pub(crate) fn slot(times: &[u8], unix: i64) -> usize {
    let (mut lo, mut hi) = (0usize, times.len() / 8);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let o = mid * 8;
        let at = i64::from_le_bytes([
            times[o],
            times[o + 1],
            times[o + 2],
            times[o + 3],
            times[o + 4],
            times[o + 5],
            times[o + 6],
            times[o + 7],
        ]);
        if at <= unix {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

#[cfg(test)]
mod tests {
    use super::slot;

    fn table(ats: &[i64]) -> Vec<u8> {
        ats.iter().flat_map(|a| a.to_le_bytes()).collect()
    }

    /// 空表恒 0；每条跳变的时刻本身取新槽；i64 的两端都安全。
    #[test]
    fn slot_counts_transitions_not_after_instant() {
        assert_eq!(slot(&[], 0), 0);
        assert_eq!(slot(&[], i64::MAX), 0);
        let t = table(&[10, 20, 30]);
        assert_eq!(slot(&t, 9), 0);
        assert_eq!(slot(&t, 10), 1);
        assert_eq!(slot(&t, 19), 1);
        assert_eq!(slot(&t, 20), 2);
        assert_eq!(slot(&t, 29), 2);
        assert_eq!(slot(&t, 30), 3);
        assert_eq!(slot(&t, i64::MAX), 3);
        assert_eq!(slot(&t, i64::MIN), 0);
        assert_eq!(slot(&table(&[0]), -1), 0);
        assert_eq!(slot(&table(&[0]), 0), 1);
        // 2038 年之后的跳变照常参与：i32 装不下的时刻也在表里。
        let far = table(&[2_147_483_647, 4_102_444_800, 4_102_444_801]);
        assert_eq!(slot(&far, 2_147_483_647), 1);
        assert_eq!(slot(&far, 4_102_444_800), 2);
        assert_eq!(slot(&far, 4_102_444_801), 3);
        assert_eq!(slot(&far, i64::MAX), 3);
    }
}
