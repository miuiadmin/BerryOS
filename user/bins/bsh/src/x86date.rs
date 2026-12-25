//! `date` for the x86 shell: the kernel's CMOS RTC reading (UTC) formatted the
//! GNU way — `Thu Dec 25 16:00:00 UTC 2025` — or as ISO 8601 (`-I`, `-Iseconds`,
//! `-Idate`), or through a `+FORMAT` with the tokens `%Y %m %d %H %M %S %F %T %s
//! %%`. No time zones and no locale: the kernel only knows UTC.

/// Civil date and time as the kernel reports it (all fields validated there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub year: u32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// Decode the kernel's packed word: year<<40 | month<<32 | day<<24 | hour<<16 |
/// minute<<8 | second. `None` for a zero word (no clock) or an out-of-range field.
pub fn decode(packed: u64) -> Option<DateTime> {
    if packed == 0 {
        return None;
    }
    let dt = DateTime {
        year: (packed >> 40) as u32,
        month: ((packed >> 32) & 0xff) as u32,
        day: ((packed >> 24) & 0xff) as u32,
        hour: ((packed >> 16) & 0xff) as u32,
        minute: ((packed >> 8) & 0xff) as u32,
        second: (packed & 0xff) as u32,
    };
    (dt.year >= 1900 && dt.year <= 9999 && (1..=12).contains(&dt.month) && (1..=31).contains(&dt.day)
        && dt.hour <= 23 && dt.minute <= 59 && dt.second <= 59)
        .then_some(dt)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

/// Days since 1970-01-01 for a civil date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn weekday(dt: &DateTime) -> &'static str {
    let days = days_from_civil(i64::from(dt.year), dt.month, dt.day);
    WEEKDAYS[((days % 7 + 11) % 7) as usize] // 1970-01-01 was a Thursday (4)
}

pub fn epoch_seconds(dt: &DateTime) -> i64 {
    days_from_civil(i64::from(dt.year), dt.month, dt.day) * 86_400
        + i64::from(dt.hour) * 3_600 + i64::from(dt.minute) * 60 + i64::from(dt.second)
}

/// `Thu Dec 25 16:00:00 UTC 2025`
pub fn default_format(dt: &DateTime) -> String {
    format!("{} {} {:2} {:02}:{:02}:{:02} UTC {}", weekday(dt), MONTHS[(dt.month - 1) as usize], dt.day,
            dt.hour, dt.minute, dt.second, dt.year)
}

/// `2025-12-25T16:00:02Z`
pub fn iso_format(dt: &DateTime) -> String {
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second)
}

/// `+FORMAT` with `%Y %m %d %H %M %S %F %T %s %%`; an unknown token is kept verbatim.
pub fn strftime(fmt: &str, dt: &DateTime) -> String {
    let mut out = String::new();
    let mut chars = fmt.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('Y') => out.push_str(&dt.year.to_string()),
            Some('m') => out.push_str(&format!("{:02}", dt.month)),
            Some('d') => out.push_str(&format!("{:02}", dt.day)),
            Some('H') => out.push_str(&format!("{:02}", dt.hour)),
            Some('M') => out.push_str(&format!("{:02}", dt.minute)),
            Some('S') => out.push_str(&format!("{:02}", dt.second)),
            Some('F') => out.push_str(&format!("{:04}-{:02}-{:02}", dt.year, dt.month, dt.day)),
            Some('T') => out.push_str(&format!("{:02}:{:02}:{:02}", dt.hour, dt.minute, dt.second)),
            Some('s') => out.push_str(&epoch_seconds(dt).to_string()),
            Some('%') => out.push('%'),
            Some(other) => {
                out.push('%');
                out.push(other);
            }
            None => out.push('%'),
        }
    }
    out
}

/// `date` CLI: no operand = GNU default; `-u` = same (we only have UTC); `-I`,
/// `-Iseconds` = ISO 8601 with time; `-Idate` = date only; `+FORMAT` = strftime.
/// `Err(usage)` for anything else.
pub fn render(args: &[&str], dt: &DateTime) -> Result<String, &'static str> {
    match args {
        [] | ["-u"] => Ok(default_format(dt) + "\n"),
        ["-I"] | ["-Iseconds"] | ["-u", "-I"] | ["-I", "-u"] => Ok(iso_format(dt) + "\n"),
        ["-Idate"] | ["-u", "-Idate"] => Ok(format!("{:04}-{:02}-{:02}\n", dt.year, dt.month, dt.day)),
        [fmt] if fmt.starts_with('+') => Ok(strftime(&fmt[1..], dt) + "\n"),
        _ => Err("usage: date [-u] [-I | -Iseconds | -Idate | +FORMAT]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(y: u32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime {
        DateTime { year: y, month: mo, day: d, hour: h, minute: mi, second: s }
    }

    #[test]
    fn packed_word_round_trips_and_rejects_nonsense() {
        let packed = (2025u64 << 40) | (12 << 32) | (25 << 24) | (16 << 16) | (0 << 8) | 2;
        assert_eq!(decode(packed), Some(dt(2025, 12, 25, 16, 0, 2)));
        assert_eq!(decode(0), None);
        assert_eq!(decode(packed & !0xff | 60), None, "second 60 is out of range");
        assert_eq!(decode((2025u64 << 40) | (13u64 << 32) | (1 << 24)), None, "month 13");
    }

    #[test]
    fn formats_match_gnu_and_iso_for_known_instants() {
        let d = dt(2025, 12, 25, 16, 0, 2);
        assert_eq!(default_format(&d), "Thu Dec 25 16:00:02 UTC 2025");
        assert_eq!(iso_format(&d), "2025-12-25T16:00:02Z");
        assert_eq!(weekday(&dt(1970, 1, 1, 0, 0, 0)), "Thu");
        assert_eq!(weekday(&dt(2000, 2, 29, 12, 0, 0)), "Tue");
        assert_eq!(epoch_seconds(&dt(1970, 1, 1, 0, 0, 0)), 0);
        assert_eq!(epoch_seconds(&dt(2025, 12, 25, 16, 0, 2)), 1_766_678_402);
    }

    #[test]
    fn strftime_tokens_and_cli_shapes() {
        let d = dt(2025, 1, 5, 3, 4, 5);
        assert_eq!(strftime("%Y-%m-%d %H:%M:%S %%d %x", &d), "2025-01-05 03:04:05 %d %x");
        assert_eq!(strftime("%F %T %s", &d), "2025-01-05 03:04:05 1736046245"); // 2025-01-05T03:04:05Z = 1735689600 + 4*86400 + 11045
        assert_eq!(render(&[], &d).unwrap(), "Sun Jan  5 03:04:05 UTC 2025\n");
        assert_eq!(render(&["-u"], &d).unwrap().trim_end(), "Sun Jan  5 03:04:05 UTC 2025");
        assert_eq!(render(&["-I"], &d).unwrap(), "2025-01-05T03:04:05Z\n");
        assert_eq!(render(&["-Idate"], &d).unwrap(), "2025-01-05\n");
        assert_eq!(render(&["+%Y/%m"], &d).unwrap(), "2025/01\n");
        assert_eq!(render(&["-x"], &d), Err("usage: date [-u] [-I | -Iseconds | -Idate | +FORMAT]"));
    }
}
