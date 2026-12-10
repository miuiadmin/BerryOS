//! 公历日期与 epoch 天数的换算——规则串按「某年某月第几个星期几」定跳变日时要用的几样。
//!
//! 全是整数算术，年取 proleptic Gregorian（外推格列高利历，往前往后都按四年一闰、百年不闰、
//! 四百年又闰）。算法是 Howard Hinnant 的 `days_from_civil` / `civil_from_days`。

/// 某年某月某日（午夜）距 1970-01-01 的天数。`m` 取 1..=12，`d` 取 1..=当月天数。
pub(crate) fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400; // [0, 399]
    let mp = if m > 2 { m - 3 } else { m + 9 }; // 三月算第一月：把闰日挪到年尾
    let doy = (153 * mp as i64 + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// 距 1970-01-01 的天数 → (年, 月, 日)。
pub(crate) fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m as u32, d)
}

/// 是否闰年。
pub(crate) fn is_leap(y: i64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// 当月天数。
pub(crate) fn days_in_month(y: i64, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap(y) => 29,
        2 => 28,
        _ => 0,
    }
}

/// 某个距 epoch 的天数是星期几（0 = 星期日；1970-01-01 是星期四）。
pub(crate) fn weekday(days: i64) -> u32 {
    (days + 4).rem_euclid(7) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 往返：一段年份里每天都与原日期往返相等（含闰日与世纪边界）。
    #[test]
    fn civil_round_trips() {
        let mut days = days_from_civil(1899, 1, 1);
        for y in 1899..2201 {
            for m in 1..=12 {
                for d in 1..=days_in_month(y, m) {
                    assert_eq!(civil_from_days(days), (y, m, d), "{y}-{m}-{d}");
                    days += 1;
                }
            }
        }
    }

    /// 几个已知点：epoch 当天是星期四；2000-03-01 距 epoch 11017 天。
    #[test]
    fn known_days() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(weekday(0), 4);
        assert_eq!(days_from_civil(2000, 3, 1), 11017);
        assert_eq!(days_from_civil(1969, 12, 31), -1);
        assert_eq!(weekday(-1), 3);
        assert_eq!(civil_from_days(11017), (2000, 3, 1));
        assert!(is_leap(2000) && is_leap(2024) && is_leap(1600));
        assert!(!is_leap(1900) && !is_leap(2026) && !is_leap(2100));
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
    }
}
