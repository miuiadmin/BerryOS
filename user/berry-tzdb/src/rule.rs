//! POSIX TZ 规则串（TZif 脚部那一段）的解析与推算：末次跳变之后，一个时区的偏移由它定。
//!
//! 形（RFC 8536 §3.1 与 POSIX `tzset`）：
//!
//! - `std 偏移`——没有夏令时，整年一个偏移（`CST-8`、`<+0530>-5:30`、`UTC0`）。
//! - `std 偏移 dst [偏移],起[/时刻],止[/时刻]`——有夏令时（`EST5EDT,M3.2.0,M11.1.0`）。
//!
//! 名字要么是三个以上的字母，要么是尖括号包起来的串；名字只跳过，不保存。偏移按 POSIX 的
//! 口径「在西为正」：`EST5` 是 UTC-5，这里的偏移一律「在东为正」，所以解析时取负。日的写法
//! 三种：`J n`（1..=365，闰日不算）、`n`（0..=365，闰日算）、`M m. w. d`（m 月第 w 个星期 d，
//! w = 5 是当月最后一个）。时刻缺省 02:00:00，按跳变之前的偏移解释成墙上钟。
//!
//! 有夏令时名字却没写规则（`EST5EDT`）照 tzcode 的口径套用美国规则
//! `M3.2.0,M11.1.0`——zic 出的脚部从不这样写，这一条只为与别家的读法对齐。

use crate::civil;
use crate::Offset;

/// 规则串解析不了。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RuleError;

/// 一个跳变日的写法。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleDay {
    /// `J n`：一年里的第 n 天（1..=365），闰日不算。
    Julian1(u16),
    /// `n`：从 0 数起的第 n 天（0..=365），闰日算。
    ZeroBased(u16),
    /// `M m. w. d`：m 月第 w 个星期 d（0 = 星期日；w = 5 是最后一个）。
    MonthWeekDay { month: u8, week: u8, weekday: u8 },
}

/// 夏令时的起止与偏移。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DstRule {
    pub dst_utoff: i32,
    pub start: RuleDay,
    pub start_time: i32,
    pub end: RuleDay,
    pub end_time: i32,
}

/// 一条解析好的规则：标准偏移，加上可选的夏令时规则。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TzRule {
    pub std_utoff: i32,
    pub dst: Option<DstRule>,
}

struct Cur<'a> {
    s: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.p).copied()
    }

    fn take(&mut self) -> Option<u8> {
        let b = self.peek();
        if b.is_some() {
            self.p += 1;
        }
        b
    }

    fn done(&self) -> bool {
        self.p >= self.s.len()
    }

    /// 时区名：三个以上的字母，或尖括号包起来的一到多字节。
    fn name(&mut self) -> Result<(), RuleError> {
        if self.peek() == Some(b'<') {
            self.take();
            let start = self.p;
            while let Some(b) = self.peek() {
                self.take();
                if b == b'>' {
                    if self.p - start >= 2 {
                        return Ok(());
                    }
                    break;
                }
            }
            return Err(RuleError);
        }
        let start = self.p;
        while self.peek().map_or(false, |b| b.is_ascii_alphabetic()) {
            self.take();
        }
        if self.p - start < 3 {
            return Err(RuleError);
        }
        Ok(())
    }

    /// 至多 `max` 位的十进制非负整数，至少一位。
    fn number(&mut self, max: usize) -> Result<i32, RuleError> {
        let start = self.p;
        let mut v: i32 = 0;
        while let Some(b @ b'0'..=b'9') = self.peek() {
            if self.p - start >= max {
                break;
            }
            self.take();
            v = v * 10 + (b - b'0') as i32;
        }
        if self.p == start {
            return Err(RuleError);
        }
        Ok(v)
    }

    /// `[+-]hh[:mm[:ss]]` → 秒。`invert`：偏移取负（POSIX 在西为正 → 在东为正），规则时刻不取。
    fn hms(&mut self, invert: bool, max: i32) -> Result<i32, RuleError> {
        let neg = match self.peek() {
            Some(b'+') => {
                self.take();
                false
            }
            Some(b'-') => {
                self.take();
                true
            }
            _ => false,
        };
        let h = self.number(3)?;
        let mut total = h * 3600;
        if self.peek() == Some(b':') {
            self.take();
            let m = self.number(2)?;
            total += m * 60;
            if self.peek() == Some(b':') {
                self.take();
                let s = self.number(2)?;
                if s > 59 {
                    return Err(RuleError);
                }
                total += s;
            }
            if m > 59 {
                return Err(RuleError);
            }
        }
        if total > max {
            return Err(RuleError);
        }
        Ok(if neg != invert { -total } else { total })
    }

    fn day(&mut self) -> Result<RuleDay, RuleError> {
        match self.take() {
            Some(b'J') => {
                let n = self.number(3)?;
                if !(1..=365).contains(&n) {
                    return Err(RuleError);
                }
                Ok(RuleDay::Julian1(n as u16))
            }
            Some(b'M') => {
                let month = self.number(2)?;
                if self.take() != Some(b'.') {
                    return Err(RuleError);
                }
                let week = self.number(1)?;
                if self.take() != Some(b'.') {
                    return Err(RuleError);
                }
                let weekday = self.number(1)?;
                if !(1..=12).contains(&month) || !(1..=5).contains(&week) || weekday > 6 {
                    return Err(RuleError);
                }
                Ok(RuleDay::MonthWeekDay { month: month as u8, week: week as u8, weekday: weekday as u8 })
            }
            Some(_) => {
                self.p -= 1;
                let n = self.number(3)?;
                if n > 365 {
                    return Err(RuleError);
                }
                Ok(RuleDay::ZeroBased(n as u16))
            }
            None => Err(RuleError),
        }
    }
}

/// 解析一条规则串。
pub(crate) fn parse(s: &[u8]) -> Result<TzRule, RuleError> {
    if s.is_empty() || s.len() > 128 || s.contains(&0) {
        return Err(RuleError);
    }
    let mut c = Cur { s, p: 0 };
    c.name()?;
    let std_utoff = c.hms(true, 26 * 3600)?;
    if c.done() {
        return Ok(TzRule { std_utoff, dst: None });
    }
    c.name()?;
    // 夏令时偏移跟在名字后面；没写就是比标准偏移快一小时。
    let dst_utoff = if matches!(c.peek(), Some(b'+') | Some(b'-') | Some(b'0'..=b'9')) {
        c.hms(true, 26 * 3600)?
    } else {
        std_utoff + 3600
    };
    if c.done() {
        // 有夏令时名字却没写规则：套用美国规则。
        return Ok(TzRule {
            std_utoff,
            dst: Some(DstRule {
                dst_utoff,
                start: RuleDay::MonthWeekDay { month: 3, week: 2, weekday: 0 },
                start_time: 7200,
                end: RuleDay::MonthWeekDay { month: 11, week: 1, weekday: 0 },
                end_time: 7200,
            }),
        });
    }
    if c.take() != Some(b',') {
        return Err(RuleError);
    }
    let start = c.day()?;
    let start_time = rule_time(&mut c)?;
    if c.take() != Some(b',') {
        return Err(RuleError);
    }
    let end = c.day()?;
    let end_time = rule_time(&mut c)?;
    if !c.done() {
        return Err(RuleError);
    }
    Ok(TzRule { std_utoff, dst: Some(DstRule { dst_utoff, start, start_time, end, end_time }) })
}

/// `[/时刻]`：缺省 02:00:00。
fn rule_time(c: &mut Cur<'_>) -> Result<i32, RuleError> {
    if c.peek() != Some(b'/') {
        return Ok(7200);
    }
    c.take();
    c.hms(false, 167 * 3600 + 3599)
}

/// 跳变日在 `year` 年是哪一天（距 1970-01-01 的天数）。
fn day_epoch(d: RuleDay, year: i64) -> i64 {
    let jan1 = civil::days_from_civil(year, 1, 1);
    match d {
        RuleDay::Julian1(n) => jan1 + if civil::is_leap(year) && n >= 60 { n as i64 } else { n as i64 - 1 },
        RuleDay::ZeroBased(n) => jan1 + n as i64,
        RuleDay::MonthWeekDay { month, week, weekday } => {
            let first = civil::days_from_civil(year, month as u32, 1);
            let lead = (weekday as i64 - civil::weekday(first) as i64).rem_euclid(7);
            let mut day = 1 + lead + 7 * (week as i64 - 1);
            if day > civil::days_in_month(year, month as u32) as i64 {
                day -= 7;
            }
            first + day - 1
        }
    }
}

/// 找出不晚于 `t` 的最近一次同类跳变，返回 UTC 秒与规则所属年份。
fn latest_transition(t: i64, day: RuleDay, time: i32, offset_before: i32) -> (i64, i64) {
    const DAY: i64 = 86_400;
    // 先反推到规则日的午夜坐标，再取年份。这样负钟点、超 24 小时的钟点以及墙钟偏移
    // 即使把 UTC 跳变挪到邻年，也不会漏掉。规则日最早是元旦，最晚可到次年元旦（平年的 365）。
    let shift = i64::from(time) - i64::from(offset_before);
    let day_at = (t - shift).div_euclid(DAY);
    let (year, _, _) = civil::civil_from_days(day_at);
    let date = day_epoch(day, year);
    if date <= day_at {
        (date * DAY + shift, year)
    } else {
        (day_epoch(day, year - 1) * DAY + shift, year - 1)
    }
}

/// 按最近一次已发生的 UTC 跳变决定偏移，含跳变那一秒。
pub(crate) fn offset_at(r: &TzRule, unix: i64) -> Offset {
    let std = Offset { utoff: r.std_utoff, isdst: false };
    let Some(d) = r.dst else { return std };
    // 格里高利历的闰年和星期每 400 年重复。先取模，极端 i64 时刻也能安全地计算墙钟与跳变。
    const CYCLE_SECONDS: i64 = 146_097 * 86_400;
    let t = unix.rem_euclid(CYCLE_SECONDS);
    let start = latest_transition(t, d.start, d.start_time, r.std_utoff);
    let end = latest_transition(t, d.end, d.end_time, d.dst_utoff);
    // 同刻先按规则所属年份排序：全年夏令时中上一年的止和下一年的起同刻，新的起赢
    // （RFC 9636 §3.3.1）。同年同刻仍视为没有夏令时区间。
    if start > end {
        Offset { utoff: d.dst_utoff, isdst: true }
    } else {
        std
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn us() -> TzRule {
        TzRule {
            std_utoff: -5 * 3600,
            dst: Some(DstRule {
                dst_utoff: -4 * 3600,
                start: RuleDay::MonthWeekDay { month: 3, week: 2, weekday: 0 },
                start_time: 7200,
                end: RuleDay::MonthWeekDay { month: 11, week: 1, weekday: 0 },
                end_time: 7200,
            }),
        }
    }

    /// 没有夏令时的三种写法；偏移取负；尖括号名。
    #[test]
    fn parses_rules_without_dst() {
        for (s, want) in [
            (&b"CST-8"[..], 8 * 3600),
            (&b"JST-9"[..], 9 * 3600),
            (&b"UTC0"[..], 0),
            (&b"EST5"[..], -5 * 3600),
            (&b"<+0530>-5:30"[..], 5 * 3600 + 30 * 60),
            (&b"<-0330>3:30"[..], -(3 * 3600 + 30 * 60)),
            (&b"<+1245>-12:45:00"[..], 12 * 3600 + 45 * 60),
            (&b"GMT0"[..], 0),
        ] {
            let r = parse(s).unwrap_or_else(|e| panic!("parse {:?}: {:?}", String::from_utf8_lossy(s), e));
            assert_eq!(r, TzRule { std_utoff: want, dst: None }, "{:?}", String::from_utf8_lossy(s));
            assert_eq!(offset_at(&r, 1_700_000_000).utoff, want);
        }
    }

    /// 有夏令时的写法：缺省的夏令时偏移、缺省的 02:00、带时刻的、负的小时、三种日写法。
    #[test]
    fn parses_rules_with_dst() {
        assert_eq!(parse(b"EST5EDT,M3.2.0,M11.1.0"), Ok(us()));
        assert_eq!(parse(b"EST5EDT4,M3.2.0,M11.1.0"), Ok(us()));
        assert_eq!(
            parse(b"CET-1CEST,M3.5.0,M10.5.0/3"),
            Ok(TzRule {
                std_utoff: 3600,
                dst: Some(DstRule {
                    dst_utoff: 7200,
                    start: RuleDay::MonthWeekDay { month: 3, week: 5, weekday: 0 },
                    start_time: 7200,
                    end: RuleDay::MonthWeekDay { month: 10, week: 5, weekday: 0 },
                    end_time: 3 * 3600,
                }),
            })
        );
        // 格陵兰努克：起止时刻都写了负的钟点。
        assert_eq!(
            parse(b"<-02>2<-01>,M3.5.0/-2,M10.5.0/0"),
            Ok(TzRule {
                std_utoff: -2 * 3600,
                dst: Some(DstRule {
                    dst_utoff: -3600,
                    start: RuleDay::MonthWeekDay { month: 3, week: 5, weekday: 0 },
                    start_time: -2 * 3600,
                    end: RuleDay::MonthWeekDay { month: 10, week: 5, weekday: 0 },
                    end_time: 0,
                }),
            })
        );
        // 查塔姆：非整点的偏移与非整点的钟点。
        assert_eq!(
            parse(b"<+1245>-12:45<+1345>,M9.5.0/2:45,M4.1.0/3:45"),
            Ok(TzRule {
                std_utoff: 12 * 3600 + 45 * 60,
                dst: Some(DstRule {
                    dst_utoff: 13 * 3600 + 45 * 60,
                    start: RuleDay::MonthWeekDay { month: 9, week: 5, weekday: 0 },
                    start_time: 2 * 3600 + 45 * 60,
                    end: RuleDay::MonthWeekDay { month: 4, week: 1, weekday: 0 },
                    end_time: 3 * 3600 + 45 * 60,
                }),
            })
        );
        // 摩洛哥用过的写法：带符号的钟点。
        assert_eq!(
            parse(b"<+01>-1<+00>0,M10.5.0/3,M4.2.0/2").unwrap().dst.map(|d| (d.dst_utoff, d.start_time)),
            Some((0, 3 * 3600))
        );
        assert_eq!(
            parse(b"WET0WEST,M3.5.0/1,M10.5.0").unwrap().dst.map(|d| d.start_time),
            Some(3600)
        );
        assert_eq!(parse(b"EST5EDT,J60,J300").unwrap().dst.map(|d| d.start), Some(RuleDay::Julian1(60)));
        assert_eq!(parse(b"EST5EDT,59,300").unwrap().dst.map(|d| d.start), Some(RuleDay::ZeroBased(59)));
        assert!(parse(b"<+0330>-3:30<+0430>,M3.3.3/24,M9.3.3/24").is_ok());
        // 有夏令时名字却没写规则：套用美国规则。
        assert_eq!(parse(b"EST5EDT"), Ok(us()));
        // 爱尔兰：标准的那个名字是夏令时，冬天走「夏令时」名下的偏移。
        let ie = parse(b"IST-1GMT0,M10.5.0,M3.5.0/1").unwrap();
        assert_eq!(ie.std_utoff, 3600);
        assert_eq!(ie.dst.map(|d| d.dst_utoff), Some(0));
    }

    /// 畸形规则一律拒：空的、太长、坏名字、越界的日与月、缺逗号、拖尾。
    #[test]
    fn rejects_malformed_rules() {
        for s in [
            &b""[..],
            &b" "[..],
            &b"C"[..],
            &b"CS-8"[..],
            &b"<>-8"[..],
            &b"<CS-8"[..],
            &b"CST"[..],
            &b"CST-"[..],
            &b"CST-8:"[..],
            &b"CST-99"[..],
            &b"CST-8:60"[..],
            &b"CST-8:00:60"[..],
            &b"CST-8\0"[..],
            &b"EST5EDT,M13.1.0,M11.1.0"[..],
            &b"EST5EDT,M3.6.0,M11.1.0"[..],
            &b"EST5EDT,M3.2.7,M11.1.0"[..],
            &b"EST5EDT,M32.0,M11.1.0"[..],
            &b"EST5EDT,J0,M11.1.0"[..],
            &b"EST5EDT,J366,M11.1.0"[..],
            &b"EST5EDT,366,M11.1.0"[..],
            &b"EST5EDT,M3.2.0"[..],
            &b"EST5EDT M3.2.0,M11.1.0"[..],
            &b"EST5EDT,M3.2.0,M11.1.0,"[..],
            &b"EST5EDT,M3.2.0/,M11.1.0"[..],
            &b"EST5EDT,M3.2.0/168,M11.1.0"[..],
            &b"EST5EDT,M3.2.0/2:60,M11.1.0"[..],
        ] {
            assert_eq!(parse(s), Err(RuleError), "must reject {:?}", String::from_utf8_lossy(s));
        }
        assert_eq!(parse(&[b'A'; 129]), Err(RuleError));
    }

    fn at(y: i64, m: u32, d: u32, hh: i64, mm: i64, ss: i64) -> i64 {
        civil::days_from_civil(y, m, d) * 86400 + hh * 3600 + mm * 60 + ss
    }

    /// 美国规则 2026：三月第二个星期日 02:00 东部墙钟（07:00Z）拨快，十一月第一个星期日 02:00
    /// 夏令时墙钟（06:00Z）拨回；边界那一秒已经是新偏移。
    #[test]
    fn us_rule_edges_2026() {
        let r = us();
        let (std, dst) = (-5 * 3600, -4 * 3600);
        assert_eq!(offset_at(&r, at(2026, 3, 8, 6, 59, 59)), Offset { utoff: std, isdst: false });
        assert_eq!(offset_at(&r, at(2026, 3, 8, 7, 0, 0)), Offset { utoff: dst, isdst: true });
        assert_eq!(offset_at(&r, at(2026, 11, 1, 5, 59, 59)), Offset { utoff: dst, isdst: true });
        assert_eq!(offset_at(&r, at(2026, 11, 1, 6, 0, 0)), Offset { utoff: std, isdst: false });
        // 2067 年也照同一套规则：三月第二个星期日是 13 日。
        assert_eq!(offset_at(&r, at(2067, 3, 13, 6, 59, 59)).isdst, false);
        assert_eq!(offset_at(&r, at(2067, 3, 13, 7, 0, 0)).isdst, true);
        assert_eq!(offset_at(&r, at(2067, 11, 7, 6, 0, 0)).isdst, false);
    }

    /// 欧洲中部 2026：三月最后一个星期日 01:00Z 拨快，十月最后一个星期日 03:00 墙钟（01:00Z）拨回。
    #[test]
    fn eu_rule_edges_2026() {
        let r = parse(b"CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(offset_at(&r, at(2026, 3, 29, 0, 59, 59)).utoff, 3600);
        assert_eq!(offset_at(&r, at(2026, 3, 29, 1, 0, 0)).utoff, 7200);
        assert_eq!(offset_at(&r, at(2026, 10, 25, 0, 59, 59)).utoff, 7200);
        assert_eq!(offset_at(&r, at(2026, 10, 25, 1, 0, 0)).utoff, 3600);
    }

    /// 南半球（查塔姆）：夏令时跨年——一月的时刻落在上一年的「起」之后；四月的止在同一个
    /// 日历年里早于九月的起。
    #[test]
    fn southern_hemisphere_spans_new_year() {
        let r = parse(b"<+1245>-12:45<+1345>,M9.5.0/2:45,M4.1.0/3:45").unwrap();
        let (std, dst) = (12 * 3600 + 45 * 60, 13 * 3600 + 45 * 60);
        // 2026-09-27 02:45 标准墙钟 → 2026-09-26 14:00Z 拨快。
        assert_eq!(offset_at(&r, at(2026, 9, 26, 13, 59, 59)).utoff, std);
        assert_eq!(offset_at(&r, at(2026, 9, 26, 14, 0, 0)).utoff, dst);
        // 2026-04-05 03:45 夏令时墙钟 → 2026-04-04 14:00Z 拨回。
        assert_eq!(offset_at(&r, at(2026, 4, 4, 13, 59, 59)).utoff, dst);
        assert_eq!(offset_at(&r, at(2026, 4, 4, 14, 0, 0)).utoff, std);
        // 一月与十二月初都在夏令时里。
        assert_eq!(offset_at(&r, at(2026, 1, 15, 0, 0, 0)).utoff, dst);
        assert_eq!(offset_at(&r, at(2025, 12, 25, 0, 0, 0)).utoff, dst);
        assert_eq!(offset_at(&r, at(2026, 12, 31, 23, 0, 0)).utoff, dst);
    }

    /// 爱尔兰的负夏令时：冬天走「夏令时」名下的偏移并带夏令时位，边界与欧洲其余部分同一刻。
    #[test]
    fn negative_dst_ireland() {
        let r = parse(b"IST-1GMT0,M10.5.0,M3.5.0/1").unwrap();
        // 2026-03-29 01:00 爱尔兰标准墙钟 → 01:00Z 进入夏令时名下的标准偏移。
        assert_eq!(offset_at(&r, at(2026, 3, 29, 0, 59, 59)), Offset { utoff: 0, isdst: true });
        assert_eq!(offset_at(&r, at(2026, 3, 29, 1, 0, 0)), Offset { utoff: 3600, isdst: false });
        // 2026-10-25 02:00 标准墙钟 → 01:00Z 拨回。
        assert_eq!(offset_at(&r, at(2026, 10, 25, 0, 59, 59)), Offset { utoff: 3600, isdst: false });
        assert_eq!(offset_at(&r, at(2026, 10, 25, 1, 0, 0)), Offset { utoff: 0, isdst: true });
    }

    #[test]
    fn footer_transitions_can_cross_either_side_of_new_year() {
        let dst = Offset { utoff: 3600, isdst: true };
        let std = Offset { utoff: 0, isdst: false };
        // 名义为 2026 年的开始，实际在 2025 年最后一天。
        let early = parse(b"UTC0DST,J1/-2,J60/0").unwrap();
        let start = at(2025, 12, 31, 22, 0, 0);
        assert_eq!(offset_at(&early, start - 1), std);
        assert_eq!(offset_at(&early, start), dst);
        assert_eq!(offset_at(&early, at(2026, 1, 1, 0, 0, 0)), dst);

        // 非闰年的第 365 日（从 0 数）是次年元旦，再加 /26，减跳变前的 UTC+1。
        let late = parse(b"UTC0DST,J300/0,365/26").unwrap();
        let end = at(2026, 1, 2, 1, 0, 0);
        assert_eq!(offset_at(&late, at(2026, 1, 1, 0, 0, 0)), dst);
        assert_eq!(offset_at(&late, end - 1), dst);
        assert_eq!(offset_at(&late, end), std);
    }

    #[test]
    fn all_year_dst_has_no_gap_at_new_year() {
        // RFC 9636 §3.3.1：上一年的止和下一年的起恰好同刻。
        let r = parse(b"XXX3EDT4,0/0,J365/23").unwrap();
        for year in [2024, 2025, 2026] {
            let jan1 = at(year, 1, 1, 3, 0, 0);
            for t in [jan1 - 1, jan1, jan1 + 1] {
                assert_eq!(offset_at(&r, t), Offset { utoff: -4 * 3600, isdst: true });
            }
        }
    }

    /// 极端时刻按格里高利历的 400 年周期换算，不夹成与日期无关的固定相位。
    #[test]
    fn extreme_instants_do_not_overflow() {
        let r = us();
        for t in [i64::MAX, i64::MIN] {
            assert_eq!(offset_at(&r, t), offset_at(&r, t.rem_euclid(146_097 * 86_400)), "{t}");
        }
    }

    /// 三种日写法落在同一刻：`M3.2.0`、闰年与非闰年的 `J`/`n`。
    #[test]
    fn day_forms() {
        assert_eq!(day_epoch(RuleDay::Julian1(60), 2024), civil::days_from_civil(2024, 3, 1));
        assert_eq!(day_epoch(RuleDay::Julian1(60), 2023), civil::days_from_civil(2023, 3, 1));
        assert_eq!(day_epoch(RuleDay::Julian1(59), 2024), civil::days_from_civil(2024, 2, 28));
        assert_eq!(day_epoch(RuleDay::ZeroBased(59), 2024), civil::days_from_civil(2024, 2, 29));
        assert_eq!(day_epoch(RuleDay::ZeroBased(59), 2023), civil::days_from_civil(2023, 3, 1));
        // 五月的最后一个星期一是 25 日（2026）。
        assert_eq!(
            day_epoch(RuleDay::MonthWeekDay { month: 5, week: 5, weekday: 1 }, 2026),
            civil::days_from_civil(2026, 5, 25)
        );
        // 某月第一天恰好是那个星期几：第一个星期日就是 1 日。
        assert_eq!(
            day_epoch(RuleDay::MonthWeekDay { month: 11, week: 1, weekday: 0 }, 2026),
            civil::days_from_civil(2026, 11, 1)
        );
    }
}
