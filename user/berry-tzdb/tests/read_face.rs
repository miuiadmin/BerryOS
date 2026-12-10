//! 读面在入库那张表（`tables/tzdb.bin`）上的钉板——不开 `bake`，只走客机那一侧编得出的面。
//!
//! 纪律：只用公共 API、断言值级、确定性。时刻一律是距 1970-01-01T00:00:00Z 的秒，由
//! [`at`] 从公历日期算出（同一条算法的独立手算值见各断言旁的注释）。

use berry_tzdb::{Error, Tzdb, PAGE};

/// 公历日期的 UTC 时刻。
fn at(y: i64, m: u32, d: u32, hh: i64, mm: i64, ss: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp as i64 + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146097 + doe - 719468) * 86400 + hh * 3600 + mm * 60 + ss
}

fn db() -> Tzdb<'static> {
    Tzdb::baked().unwrap()
}

fn off(name: &str, unix: i64) -> i32 {
    db().zone(name.as_bytes()).unwrap().offset_at(unix).utoff
}

fn dst(name: &str, unix: i64) -> bool {
    db().zone(name.as_bytes()).unwrap().offset_at(unix).isdst
}

/// 入库的表读得动：整页、时区齐全、名字严格升序、带着 tzdata 版本。
#[test]
fn baked_table_parses() {
    let db = db();
    assert_eq!(db.table_bytes() % PAGE, 0);
    assert!(db.used_bytes() <= db.table_bytes());
    assert_eq!(db.version(), Some(&b"2026f"[..]));
    // 快照里的 598 个 TZif 成员一一在表里；别名也在（America/Argentina/Buenos_Aires 是规范名，
    // US/Eastern 与 America/New_York 是同一条规则的两个名字）。
    assert_eq!(db.zone_count(), 598);
    let mut names: Vec<&[u8]> = db.zones().map(|z| z.name()).collect();
    assert!(names.windows(2).all(|w| w[0] < w[1]), "names strictly ascending");
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), 598, "no duplicate names");
    assert_eq!(db.zone_at(598), None);
    assert!(db.zone(b"UTC").is_some());
    assert!(db.zone(b"Etc/UTC").is_some());
    assert!(db.zone(b"US/Eastern").is_some());
    assert_eq!(db.zone(b"Asia/Shangha"), None);
    assert_eq!(db.zone(b"asia/shanghai"), None);
    assert_eq!(db.zone(b"Mars/Olympus_Mons"), None);
    assert_eq!(db.zone(b""), None);
}

/// 没有夏令时的时区：东八区、东九区、非整点的加德满都与马克萨斯群岛。
#[test]
fn fixed_offset_zones() {
    for t in [at(2000, 7, 1, 0, 0, 0), at(2026, 1, 15, 0, 0, 0), at(2099, 12, 31, 0, 0, 0), i64::MAX] {
        assert_eq!(off("Asia/Shanghai", t), 8 * 3600, "shanghai at {t}");
        assert_eq!(off("Asia/Tokyo", t), 9 * 3600, "tokyo at {t}");
        assert_eq!(off("Asia/Kathmandu", t), 5 * 3600 + 45 * 60, "kathmandu at {t}");
        assert_eq!(off("Pacific/Marquesas", t), -(9 * 3600 + 30 * 60), "marquesas at {t}");
        assert_eq!(off("UTC", t), 0);
        assert!(!dst("Asia/Shanghai", t));
    }
    // 1970 年的历史值：加德满都 1986 年才从 +5:30 改成 +5:45。莫斯科的夏令时 1981 年才开始、
    // 2011 年到 2014 年之间整年走 +4（Python zoneinfo 同值）。
    for t in [0, 86400 * 100] {
        assert_eq!(off("Asia/Shanghai", t), 8 * 3600, "shanghai at {t}");
        assert_eq!(off("Asia/Tokyo", t), 9 * 3600, "tokyo at {t}");
        assert_eq!(off("Pacific/Marquesas", t), -(9 * 3600 + 30 * 60), "marquesas at {t}");
        assert_eq!(off("Asia/Kathmandu", t), 5 * 3600 + 30 * 60, "kathmandu at {t}");
        assert_eq!(off("Europe/Moscow", t), 3 * 3600, "moscow at {t}");
    }
    assert_eq!(off("Europe/Moscow", at(2000, 7, 1, 0, 0, 0)), 4 * 3600);
    assert_eq!(off("Europe/Moscow", at(2014, 1, 15, 0, 0, 0)), 4 * 3600);
    assert_eq!(off("Europe/Moscow", at(2026, 7, 1, 0, 0, 0)), 3 * 3600);
    assert_eq!(off("Europe/Moscow", i64::MAX), 3 * 3600);
    assert_eq!(off("Asia/Kathmandu", at(2026, 1, 1, 0, 0, 0)), 5 * 3600 + 45 * 60);
    // 东京最后一条跳变在 1951 年：表里一条跳变都不留，时刻取首前类型，末次跳变之后按规则串。
    let tokyo = db().zone(b"Asia/Tokyo").unwrap();
    assert_eq!(tokyo.transitions(), 0);
    assert_eq!(tokyo.offset_before_first().utoff, 9 * 3600);
    assert_eq!(tokyo.rule(), b"JST-9");
    // 上海留了 1986 到 1991 年的夏令时跳变。
    assert!(db().zone(b"Asia/Shanghai").unwrap().transitions() > 0);
}

/// 北半球 2026：纽约 3 月 8 日 07:00Z 拨快、11 月 1 日 06:00Z 拨回；伦敦与柏林差五小时。
#[test]
fn northern_dst_edges_2026() {
    let (std, dst_) = (-5 * 3600, -4 * 3600);
    assert_eq!(off("America/New_York", at(2026, 3, 8, 6, 59, 59)), std);
    assert_eq!(off("America/New_York", at(2026, 3, 8, 7, 0, 0)), dst_);
    assert_eq!(off("America/New_York", at(2026, 11, 1, 5, 59, 59)), dst_);
    assert_eq!(off("America/New_York", at(2026, 11, 1, 6, 0, 0)), std);
    assert!(!dst("America/New_York", at(2026, 1, 1, 0, 0, 0)));
    assert!(dst("America/New_York", at(2026, 7, 1, 0, 0, 0)));
    // 伦敦 3 月 29 日 01:00Z 拨快，10 月 25 日 01:00Z 拨回；柏林同一刻，各差一小时。
    for (t, london, berlin) in [
        (at(2026, 3, 29, 0, 59, 59), 0, 3600),
        (at(2026, 3, 29, 1, 0, 0), 3600, 7200),
        (at(2026, 10, 25, 0, 59, 59), 3600, 7200),
        (at(2026, 10, 25, 1, 0, 0), 0, 3600),
    ] {
        assert_eq!(off("Europe/London", t), london, "london at {t}");
        assert_eq!(off("Europe/Berlin", t), berlin, "berlin at {t}");
    }
    // 别名与规范名同一套规则。
    assert_eq!(off("US/Eastern", at(2026, 7, 1, 0, 0, 0)), dst_);
    assert_eq!(off("America/Argentina/Buenos_Aires", at(2026, 7, 1, 0, 0, 0)), -3 * 3600);
}

/// 南半球与规则各异的那几个：夏令时跨年、非整点偏移、负的钟点。
#[test]
fn southern_and_unusual_rules() {
    let (syd_std, syd_dst) = (10 * 3600, 11 * 3600);
    // 悉尼 2026-04-04 16:00Z 拨回（十月第一个星期日 2026-10-03 16:00Z 拨快）。
    assert_eq!(off("Australia/Sydney", at(2026, 4, 4, 15, 59, 59)), syd_dst);
    assert_eq!(off("Australia/Sydney", at(2026, 4, 4, 16, 0, 0)), syd_std);
    assert_eq!(off("Australia/Sydney", at(2026, 10, 3, 15, 59, 59)), syd_std);
    assert_eq!(off("Australia/Sydney", at(2026, 10, 3, 16, 0, 0)), syd_dst);
    assert_eq!(off("Australia/Sydney", at(2026, 1, 1, 0, 0, 0)), syd_dst, "january is inside dst");
    // 查塔姆 +12:45 / +13:45：2026-04-04 14:00Z 拨回，2026-09-26 14:00Z 拨快。
    let (ch_std, ch_dst) = (12 * 3600 + 45 * 60, 13 * 3600 + 45 * 60);
    assert_eq!(off("Pacific/Chatham", at(2026, 4, 4, 13, 59, 59)), ch_dst);
    assert_eq!(off("Pacific/Chatham", at(2026, 4, 4, 14, 0, 0)), ch_std);
    assert_eq!(off("Pacific/Chatham", at(2026, 9, 26, 13, 59, 59)), ch_std);
    assert_eq!(off("Pacific/Chatham", at(2026, 9, 26, 14, 0, 0)), ch_dst);
    // 努克的脚部规则带负的钟点（三月最后一个星期日 −1:00 拨快）。
    let nuuk = db().zone(b"America/Nuuk").unwrap().rule();
    assert_eq!(nuuk, b"<-02>2<-01>,M3.5.0/-1,M10.5.0/0");
    // 圣地亚哥 −4 / −3：一月是夏令时，六月不是。
    assert_eq!(off("America/Santiago", at(2026, 1, 10, 0, 0, 0)), -3 * 3600);
    assert_eq!(off("America/Santiago", at(2026, 6, 20, 0, 0, 0)), -4 * 3600);
}

/// 末次跳变之后按规则串推：2050 年纽约与 2061 年柏林照样拨快拨回。
#[test]
fn beyond_last_transition_the_rule_takes_over() {
    let ny = db().zone(b"America/New_York").unwrap();
    let last = ny.transition(ny.transitions() - 1).unwrap().0 as i64;
    assert!(last < at(2038, 1, 19, 0, 0, 0), "last stored transition is before 2038");
    // 2050 年三月第二个星期日是 13 日，十一月第一个星期日是 6 日（Python zoneinfo 同值）。
    assert_eq!(off("America/New_York", at(2050, 3, 13, 6, 59, 59)), -5 * 3600);
    assert_eq!(off("America/New_York", at(2050, 3, 13, 7, 0, 0)), -4 * 3600);
    assert_eq!(off("America/New_York", at(2050, 11, 6, 5, 59, 59)), -4 * 3600);
    assert_eq!(off("America/New_York", at(2050, 11, 6, 6, 0, 0)), -5 * 3600);
    // 2061 年三月最后一个星期日是 27 日。
    assert_eq!(off("Europe/Berlin", at(2061, 3, 27, 0, 59, 59)), 3600);
    assert_eq!(off("Europe/Berlin", at(2061, 3, 27, 1, 0, 0)), 7200);
    // 远到 i64 上界也不慌：取一个合法的偏移。
    assert_eq!(off("Europe/Berlin", i64::MAX), 3600);
}

/// 1970 年那一刻与更早：取首前类型（开罗当时是 +2，布宜诺斯艾利斯是 −3）。
#[test]
fn epoch_uses_the_type_before_the_first_transition() {
    assert_eq!(off("Africa/Cairo", 0), 2 * 3600);
    assert_eq!(off("America/Argentina/Buenos_Aires", 0), -3 * 3600);
    assert_eq!(off("Europe/Moscow", 0), 3 * 3600);
    assert_eq!(off("Asia/Shanghai", 0), 8 * 3600);
    assert_eq!(off("America/New_York", -1), -5 * 3600);
    assert_eq!(off("America/New_York", i64::MIN), -5 * 3600);
}

/// 夏令时位跟规则走：都柏林的脚部规则是 `GMT0IST,M3.5.0/1,M10.5.0`（快照用的是正夏令时的
/// 写法——冬天走标准名下的偏移、夏天走夏令时名下的），夏令时位与之相符。
#[test]
fn dst_flag_follows_the_rule() {
    assert!(!dst("Europe/Dublin", at(2026, 1, 15, 0, 0, 0)));
    assert!(dst("Europe/Dublin", at(2026, 7, 15, 0, 0, 0)));
    assert_eq!(off("Europe/Dublin", at(2026, 1, 15, 0, 0, 0)), 0);
    assert_eq!(off("Europe/Dublin", at(2026, 7, 15, 0, 0, 0)), 3600);
    assert!(!dst("Pacific/Marquesas", at(2026, 1, 15, 0, 0, 0)));
    // 跳变表里的类型带各自的夏令时位；末次跳变之后规则串给的那一对也带。
    let ny = db().zone(b"America/New_York").unwrap();
    let n = ny.transitions();
    assert!(!ny.transition(n - 1).unwrap().1.isdst, "the last stored transition lands on standard time");
}

/// 畸形的表一律拒、绝不 panic：按确定的伪随机序列改字节，开头的头部与目录多改一些；
/// 读得动的那几张再查几个时区与时刻，也不得 panic。
#[test]
fn malformed_tables_are_rejected_without_panicking() {
    let good = Tzdb::baked().unwrap();
    let baked = include_bytes!("../tables/tzdb.bin");
    assert_eq!(baked.len(), good.table_bytes());
    let total = baked.len();
    // 各种截断与零头长度：非整页一律 BadLength；整页的前缀过不了（头部说的字节数越过了表尾）；
    // 整张表读得动，后面再垫一页零也照读（页填充本来就是零）。
    for len in [0usize, 1, 2, 3, 4, 5, 63, 64, 65, 100, PAGE - 1, PAGE, PAGE + 1, total - 1, total, total + PAGE] {
        let mut buf = baked.to_vec();
        buf.resize(len, 0);
        let got = Tzdb::parse(&buf);
        if len % PAGE != 0 {
            assert_eq!(got.err(), Some(Error::BadLength), "len {len}");
        } else if len >= total {
            assert!(got.is_ok(), "the whole table parses: len {len}");
        } else {
            assert!(got.is_err(), "a page-aligned prefix must not parse: len {len}");
        }
    }
    // 头部每一字节换成几个值。
    for i in 0..64 {
        for v in [0u8, 1, 2, 0x7F, 0xFF] {
            let mut buf = baked.to_vec();
            buf[i] = v;
            let _ = Tzdb::parse(&buf);
        }
    }
    // 伪随机改字节：前一半只改头部与前八项目录，后一半改全表。
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let next = |state: &mut u64| {
        *state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (*state >> 13) as u32
    };
    let mut accepted = 0usize;
    for round in 0..6000 {
        let mut buf = baked.to_vec();
        for _ in 0..(round % 3 + 1) {
            let span = if round % 2 == 0 { 64 + 8 * 24 } else { total };
            let pos = (next(&mut state) as usize) % span;
            buf[pos] = (next(&mut state) >> 8) as u8;
        }
        match Tzdb::parse(&buf) {
            Err(_) => {}
            Ok(db) => {
                accepted += 1;
                for name in [b"Asia/Shanghai".as_slice(), b"America/New_York", b"Europe/Berlin", b"nope"] {
                    if let Some(z) = db.zone(name) {
                        for t in [0i64, 1_000_000_000, 2_000_000_000, 3_000_000_000, i64::MAX, -1] {
                            core::hint::black_box(z.offset_at(t));
                        }
                    }
                }
                for i in 0..db.zone_count().min(64) {
                    if let Some(z) = db.zone_at(i) {
                        core::hint::black_box(z.offset_at(i as i64 * 7919 * 86400));
                    }
                }
            }
        }
    }
    // 改头部多半被拒；全表乱改也有被接受的（改在页填充或保留位上）——两种结局都走过了。
    assert!(accepted > 0, "some mutations land on padding and stay readable");
}

/// 别名共用一张跳变表：US/Eastern 与 America/New_York 逐条跳变、首前类型、规则串都相同。
#[test]
fn aliases_share_one_table() {
    let db = db();
    let (a, b) = (db.zone(b"US/Eastern").unwrap(), db.zone(b"America/New_York").unwrap());
    assert_eq!(a.transitions(), b.transitions());
    assert_eq!(a.rule(), b.rule());
    assert_eq!(a.offset_before_first(), b.offset_before_first());
    for i in 0..a.transitions() {
        assert_eq!(a.transition(i), b.transition(i));
    }
}
