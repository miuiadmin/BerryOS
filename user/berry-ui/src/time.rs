//! 时钟换算（2026-11-29 时区刀）：epoch → 本地「时:分」、时区角标、偏移值域。
//!
//! 为什么单源在这里：状态栏（启动器经 berry-appshell）按时区偏移摆字与角标，设置应用
//! 要把同一个偏移显示成同一串角标——两处都依赖 berry-ui，别处不各写一份。偏移是
//! 「分钟、东正西负」的固定量：不做夏令时，也不读 IANA 时区名（产品配置层的时区项
//! 与 i18n 设计里的 `berry-tzdb` 都还没有接运行期，这一刀只立固定偏移）。

/// 时区角标最长字节数：`GMT` 三字节 + 正负号 + 至多两位小时（至多两位分钟另带
/// 一个冒号）——整点最长 `GMT+14` 六字节，非整点最长 `GMT+12:45`、`GMT+13:45`
/// 九字节（值域里有两位小时带分钟的真实时区：查塔姆、汤加一带）。
pub const TZ_TAG_MAX: usize = 9;

/// 时区偏移值域（分钟）：-12:00 到 +14:00，现役时区的两端。
pub const TZ_MIN: i32 = -12 * 60;
pub const TZ_MAX: i32 = 14 * 60;

/// 本地时分：epoch 纳秒加时区偏移（分钟，东正西负）之后取「时:分」（跨日回卷）。
pub fn hhmm_local(rt_ns: u64, tz_min: i32) -> [u8; 5] {
    let s = (rt_ns / 1_000_000_000) as i64 + tz_min as i64 * 60;
    let s = s.rem_euclid(86_400);
    let h = (s / 3600) % 24;
    let m = (s / 60) % 60;
    [
        b'0' + (h / 10) as u8,
        b'0' + (h % 10) as u8,
        b':',
        b'0' + (m / 10) as u8,
        b'0' + (m % 10) as u8,
    ]
}

/// 时区角标：偏移 0 → `UTC`；整点 → `GMT+8`、`GMT-5`、`GMT+14`；非整点 →
/// `GMT+5:30`、`GMT-5:45`（分钟恒两位）。写进 `out`，返回字节数（不超过
/// [`TZ_TAG_MAX`]）。值域外的偏移先按值域夹取（防御面，不出界）。
pub fn tz_tag(tz_min: i32, out: &mut [u8; TZ_TAG_MAX]) -> usize {
    let tz_min = tz_min.clamp(TZ_MIN, TZ_MAX);
    if tz_min == 0 {
        out[..3].copy_from_slice(b"UTC");
        return 3;
    }
    let (sign, abs) = if tz_min < 0 { (b'-', -(tz_min as i64) as u32) } else { (b'+', tz_min as u32) };
    out[..4].copy_from_slice(&[b'G', b'M', b'T', sign]);
    let (h, m) = (abs / 60, abs % 60);
    let mut n = 4;
    if h >= 10 {
        out[n] = b'0' + (h / 10) as u8;
        n += 1;
    }
    out[n] = b'0' + (h % 10) as u8;
    n += 1;
    if m != 0 {
        out[n] = b':';
        out[n + 1] = b'0' + (m / 10) as u8;
        out[n + 2] = b'0' + (m % 10) as u8;
        n += 3;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 本地时分：东八区、西五区、跨日两侧、非整点偏移。
    #[test]
    fn hhmm_local_known_times() {
        let h = |n: u64| n * 3600 * 1_000_000_000;
        assert_eq!(hhmm_local(0, 0), *b"00:00", "偏移 0 即 UTC");
        assert_eq!(hhmm_local(h(6), 8 * 60), *b"14:00", "UTC 06:00 在东八区是 14:00");
        assert_eq!(hhmm_local(h(17), -5 * 60), *b"12:00", "UTC 17:00 在西五区是 12:00");
        assert_eq!(hhmm_local(h(20), 8 * 60), *b"04:00", "向东跨日");
        assert_eq!(hhmm_local(h(2), -5 * 60), *b"21:00", "向西跨日");
        assert_eq!(hhmm_local(h(10), 5 * 60 + 30), *b"15:30", "非整点偏移");
        assert_eq!(hhmm_local(h(23) + 59 * 60 * 1_000_000_000, 14 * 60), *b"13:59", "最大偏移");
    }

    /// 角标取值是否恰为 `want`（顺带钉字节数不超上限——两个断言分开写，免得
    /// 借用打架）。
    fn tag_is(tz: i32, want: &[u8]) -> bool {
        let mut out = [0u8; TZ_TAG_MAX];
        let n = tz_tag(tz, &mut out);
        assert!(n <= TZ_TAG_MAX, "角标 {tz} 分钟写出 {n} 字节，超上限");
        out[..n] == *want
    }

    /// 时区角标：四种形与字节数。
    #[test]
    fn tz_tag_forms() {
        assert!(tag_is(0, b"UTC"), "偏移 0 是 UTC");
        assert!(tag_is(8 * 60, b"GMT+8"));
        assert!(tag_is(-5 * 60, b"GMT-5"));
        assert!(tag_is(14 * 60, b"GMT+14"));
        assert!(tag_is(5 * 60 + 30, b"GMT+5:30"));
        assert!(tag_is(-(3 * 60 + 30), b"GMT-3:30"));
        assert!(tag_is(12 * 60 + 45, b"GMT+12:45"));
        assert!(tag_is(13 * 60 + 45, b"GMT+13:45"), "最长形：九字节，恰是 TZ_TAG_MAX");
        {
            let mut out = [0u8; TZ_TAG_MAX];
            assert_eq!(tz_tag(13 * 60 + 45, &mut out), TZ_TAG_MAX, "最长形恰把缓冲写满");
            assert_eq!(tz_tag(-9 * 60 - 30, &mut out), 8, "GMT-9:30 八字节");
        }
        assert!(tag_is(TZ_MIN, b"GMT-12"));
        assert!(tag_is(TZ_MAX, b"GMT+14"));
        // 值域内每一个偏移：字节数在界内、只含 GMT 与数字冒号正负号。
        for m in TZ_MIN..=TZ_MAX {
            let mut out = [0u8; TZ_TAG_MAX];
            let n = tz_tag(m, &mut out);
            assert!(n <= TZ_TAG_MAX, "{m} 分钟超长");
            assert!(out[..n].starts_with(b"GMT") || &out[..n] == b"UTC", "{m} 分钟前缀");
            assert!(out[..n].iter().all(|&b| b.is_ascii_digit() || b":GMTUC+-".contains(&b)), "{m} 分钟字符");
        }
    }

    /// 偏移夹在值域内：越界的角标不出界、等于值域端点的角标。
    #[test]
    fn tz_tag_clamps_out_of_range() {
        assert!(tag_is(TZ_MAX + 60, b"GMT+14"));
        assert!(tag_is(TZ_MIN - 60, b"GMT-12"));
        assert!(tag_is(i32::MAX, b"GMT+14"));
        assert!(tag_is(i32::MIN, b"GMT-12"));
    }
}
