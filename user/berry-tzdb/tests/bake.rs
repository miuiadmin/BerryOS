//! 时区表构建器与 IANA 向量门（开 `bake`）——i18n-a11y §一 建造清单的三条钉：
//!
//! 1. 最小的 TZif 夹具经构建器写出、读面读回，逐字段相等（读写单源互为镜像）；截断、坏魔数、
//!    只有 32 位数据块的 v1 形都拒。
//! 2. 漂移守卫：入库的快照重烘一遍，与入库的 `tables/tzdb.bin` 逐字节相同。
//! 3. 向量门：`fixtures/vectors.txt` 的 500 组（Python 标准库 zoneinfo 读同一份快照算出）逐组
//!    对拍，全中。

// 构建器只在特性 bake 后面：不开特性的那一遍这里是空的测试程序。
#![cfg(feature = "bake")]

use berry_tzdb::bake::{emit, parse_tzif, BakeError, RawZone, Tar};
use berry_tzdb::{Error, Tzdb, PAGE};

const SNAPSHOT: &[u8] = include_bytes!("../tzdata-2026f.tar");
const BAKED: &[u8] = include_bytes!("../tables/tzdb.bin");
const VECTORS: &str = include_str!("fixtures/vectors.txt");

/// 手拼一个 TZif v2 文件：第一个数据块是空的 32 位形（只为定位第二个），第二个数据块带 64 位
/// 时刻，脚部是规则串。
fn tzif_v2(trans: &[(i64, u8)], types: &[(i32, bool)], footer: &str) -> Vec<u8> {
    let header = |timecnt: usize, typecnt: usize| -> Vec<u8> {
        let mut h = b"TZif2".to_vec();
        h.extend_from_slice(&[0u8; 15]);
        for c in [0usize, 0, 0, timecnt, typecnt, 4] {
            h.extend_from_slice(&(c as u32).to_be_bytes());
        }
        h
    };
    let mut out = header(0, 1);
    out.extend_from_slice(&0i32.to_be_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(b"UTC\0");
    out.extend(header(trans.len(), types.len()));
    for (at, _) in trans {
        out.extend_from_slice(&at.to_be_bytes());
    }
    for (_, i) in trans {
        out.push(*i);
    }
    for (utoff, dst) in types {
        out.extend_from_slice(&utoff.to_be_bytes());
        out.push(*dst as u8);
        out.push(0);
    }
    out.extend_from_slice(b"UTC\0");
    out.push(b'\n');
    out.extend_from_slice(footer.as_bytes());
    out.push(b'\n');
    out
}

const STD: (i32, bool) = (-5 * 3600, false);
const DST: (i32, bool) = (-4 * 3600, true);

fn off_of(t: (i32, bool)) -> berry_tzdb::Offset {
    berry_tzdb::Offset { utoff: t.0, isdst: t.1 }
}

fn sample(name: &str, trans: &[(i64, u8)]) -> RawZone {
    parse_tzif(name.as_bytes(), &tzif_v2(trans, &[STD, DST], "EST5EDT,M3.2.0,M11.1.0")).unwrap()
}

/// 最小夹具往返：跳变、类型、首前类型、规则串、名字逐项相等；同表的别名只占一项目录；1970 年
/// 之前的跳变不留、首前类型取 epoch 那一刻的类型。
#[test]
fn minimal_tzif_round_trips_field_by_field() {
    let mut zones = vec![
        sample("Test/East", &[(50, 1), (100, 0), (150, 1)]),
        sample("Test/West", &[(50, 1), (100, 0), (150, 1)]),
        // 末次跳变之后没有规则可推（脚部无夏令时），停在最后一条上。
        parse_tzif(b"Test/Still", &tzif_v2(&[(-50, 0)], &[STD], "EST5")).unwrap(),
        // 跳变全在 1970 年之前：一条不留；epoch 那一刻走第二个类型。
        parse_tzif(b"Test/Early", &tzif_v2(&[(-5000, 0), (-1000, 1)], &[STD, DST], "EST5EDT4")).unwrap(),
        // 没有任何跳变：首前类型取第一个非夏令时类型。
        parse_tzif(b"Test/None", &tzif_v2(&[], &[DST, STD], "EST5")).unwrap(),
    ];
    let (table, stats) = emit(&mut zones, "2026f").unwrap();
    let db = Tzdb::parse(&table).unwrap();
    assert_eq!(table.len() % PAGE, 0);
    assert_eq!((stats.zones, stats.tables, stats.transitions), (5, 4, 3));
    assert_eq!((db.zone_count(), db.table_bytes(), db.used_bytes()), (5, table.len(), stats.used));
    assert_eq!(db.version(), Some(&b"2026f"[..]));
    let names: Vec<&[u8]> = db.zones().map(|z| z.name()).collect();
    assert_eq!(names, vec![&b"Test/Early"[..], b"Test/East", b"Test/None", b"Test/Still", b"Test/West"]);

    for name in [b"Test/East".as_slice(), b"Test/West"] {
        let z = db.zone(name).unwrap();
        assert_eq!(z.name(), name);
        assert_eq!(z.transitions(), 3);
        assert_eq!(z.transition(0), Some((50, berry_tzdb::Offset { utoff: DST.0, isdst: true })));
        assert_eq!(z.transition(1), Some((100, berry_tzdb::Offset { utoff: STD.0, isdst: false })));
        assert_eq!(z.transition(2), Some((150, berry_tzdb::Offset { utoff: DST.0, isdst: true })));
        assert_eq!(z.transition(3), None);
        assert_eq!(z.offset_before_first(), off_of(STD), "pre_type is the first non-dst type");
        assert_eq!(z.rule(), b"EST5EDT,M3.2.0,M11.1.0");
    }
    let still = db.zone(b"Test/Still").unwrap();
    assert_eq!(still.transitions(), 0);
    assert_eq!(still.offset_at(1_000_000_000), off_of(STD));
    // 跳变全在 1970 年之前：一条不留。首前类型取 epoch 那一刻的类型（第二个）；末次跳变之后
    // 照 TZif 的口径由规则串定——一月的时刻不在那套规则的夏令时里，所以是第一个。
    let early = db.zone(b"Test/Early").unwrap();
    assert_eq!(early.transitions(), 0);
    assert_eq!(early.offset_before_first(), off_of(DST), "the type in effect at the epoch");
    assert_eq!(early.offset_at(0), off_of(STD), "after the last (pre-epoch) transition the rule decides");
    assert_eq!(early.rule(), b"EST5EDT4");
    let none = db.zone(b"Test/None").unwrap();
    assert_eq!(none.offset_at(0), off_of(STD), "no transition at all: first non-dst type");
}


/// 入库的快照重烘一遍与入库的表逐字节相同——漂移守卫；快照里的三份文本出表件不读。
#[test]
fn snapshot_rebakes_to_the_committed_table() {
    let tar = Tar::new(SNAPSHOT).unwrap();
    let mut zones = Vec::new();
    let mut version = String::new();
    let mut texts = Vec::new();
    for entry in tar.entries() {
        let (name, body) = entry.unwrap();
        if name == b"+VERSION" {
            version = String::from_utf8(body.to_vec()).unwrap();
        } else if body.starts_with(b"TZif") {
            zones.push(parse_tzif(&name, body).unwrap());
        } else {
            texts.push(String::from_utf8(name).unwrap());
        }
    }
    assert_eq!(version.trim(), "2026f");
    assert_eq!(texts, vec!["iso3166.tab", "zone.tab"]);
    assert_eq!(zones.len(), 598);
    let (table, stats) = emit(&mut zones, &version).unwrap();
    assert_eq!(table, BAKED, "the committed table drifted from the committed snapshot");
    assert_eq!((stats.zones, stats.tables), (598, 343));
    // 出表两次字节相同。
    let again = emit(&mut zones, &version).unwrap().0;
    assert_eq!(again, table);
}

/// 截断、坏魔数、只有 32 位数据块的 v1 形、越界的类型下标、坏规则串、重名——都拒。
#[test]
fn builder_rejects_bad_inputs() {
    let good = tzif_v2(&[(50, 1)], &[STD, DST], "EST5EDT,M3.2.0,M11.1.0");
    assert!(parse_tzif(b"T", &good).is_ok());
    for cut in [0usize, 4, 43, 44, 45, good.len() - 1, good.len() - 2] {
        assert_eq!(parse_tzif(b"T", &good[..cut]), Err(BakeError::Tzif), "cut at {cut}");
    }
    let mut bad = good.clone();
    bad[..4].copy_from_slice(b"TZiG");
    assert_eq!(parse_tzif(b"T", &bad), Err(BakeError::Tzif));
    // v1 形：版本字节为 0，只有一个数据块。
    let mut v1 = b"TZif\0".to_vec();
    v1.extend_from_slice(&[0u8; 15]);
    for c in [0usize, 0, 0, 1, 2, 4] {
        v1.extend_from_slice(&(c as u32).to_be_bytes());
    }
    v1.extend_from_slice(&50i32.to_be_bytes());
    v1.push(1);
    for t in [STD, DST] {
        v1.extend_from_slice(&t.0.to_be_bytes());
        v1.push(t.1 as u8);
        v1.push(0);
    }
    v1.extend_from_slice(b"UTC\0");
    assert_eq!(parse_tzif(b"T", &v1), Err(BakeError::Tzif));
    // 类型下标越界、脚部坏规则。
    assert_eq!(parse_tzif(b"T", &tzif_v2(&[(50, 2)], &[STD, DST], "EST5")), Err(BakeError::Range));
    assert_eq!(parse_tzif(b"T", &tzif_v2(&[(50, 1)], &[STD, DST], "EST5EDT,M13.1.0,M11.1.0")), Err(BakeError::Rule));
    assert_eq!(parse_tzif(b"T", &tzif_v2(&[(50, 1)], &[], "EST5")), Err(BakeError::Tzif));
    // 出表：重名、空名、首前类型越界。
    let mut dup = vec![sample("A/B", &[(50, 1)]), sample("A/B", &[(50, 1)])];
    assert_eq!(emit(&mut dup, "2026f").err(), Some(BakeError::Name));
    let mut empty = vec![sample("", &[(50, 1)])];
    assert_eq!(emit(&mut empty, "2026f").err(), Some(BakeError::Name));
    let mut badpre = vec![sample("A/B", &[(50, 1)])];
    badpre[0].pre_type = 9;
    assert_eq!(emit(&mut badpre, "2026f").err(), Some(BakeError::Range));
    for v in ["", " ", "2026f-extra-long-version", "2026 f", "二〇二六"] {
        let mut z = vec![sample("A/B", &[(50, 1)])];
        assert_eq!(emit(&mut z, v).err(), Some(BakeError::Version), "version {v:?}");
    }
    // tar：非整块、没有收尾块。
    assert_eq!(Tar::new(&[0u8; 513]).err(), Some(BakeError::Tar));
    let mut notar = vec![0u8; PAGE];
    notar[0] = b'A';
    assert_eq!(Tar::new(&notar).unwrap().entries().next(), Some(Err(BakeError::Tar)));
}

/// 层、时区、UTC 秒、期望偏移；F 层另带期望夏令时标志。
type Vector = (char, &'static str, i64, i32, Option<bool>);

fn parse_vectors() -> (Vec<&'static str>, Vec<Vector>) {
    let mut header = Vec::new();
    let mut rows = Vec::new();
    for line in VECTORS.lines() {
        if let Some(rest) = line.strip_prefix("# ") {
            if !rest.starts_with("layer ") {
                header.push(rest);
            }
            continue;
        }
        let mut f = line.split('\t');
        let (layer, zone, at, off) = (f.next().unwrap(), f.next().unwrap(), f.next().unwrap(), f.next().unwrap());
        let isdst = match (layer, f.next()) {
            ("F", Some("0")) => Some(false),
            ("F", Some("1")) => Some(true),
            ("A" | "B" | "C" | "D" | "E", None) => None,
            _ => panic!("bad layer or DST field: {line}"),
        };
        assert!(f.next().is_none(), "{line}");
        rows.push((layer.chars().next().unwrap(), zone, at.parse().unwrap(), off.parse().unwrap(), isdst));
    }
    (header, rows)
}

/// IANA 向量门：500 组逐组对拍 Python zoneinfo 的读数；快照与夹具说的是同一个 tzdata 版本。
#[test]
fn five_hundred_vectors_match_python_zoneinfo() {
    let (header, rows) = parse_vectors();
    assert_eq!(rows.len(), 500, "exactly 500 vectors");
    assert_eq!(header[2], "tzdata 2026f; snapshot sha256 969ccaee40b5d220251408a1d9a4f89b1c8d2760f87428e655d4a50852f483a5");
    let db = Tzdb::parse(BAKED).unwrap();
    assert_eq!(db.version(), Some(&b"2026f"[..]));
    let mut per_layer: [usize; 6] = [0; 6];
    let mut bad = Vec::new();
    for (layer, zone, at, want, want_dst) in &rows {
        per_layer[(*layer as u8 - b'A' as u8) as usize] += 1;
        let Some(z) = db.zone(zone.as_bytes()) else {
            bad.push(format!("{zone}: not in table"));
            continue;
        };
        if want_dst.is_some() {
            let last = z.transitions().checked_sub(1).and_then(|i| z.transition(i));
            assert!(
                last.is_some_and(|(t, _)| t < *at) && !z.rule().is_empty(),
                "{zone} at {at}: not past explicit transitions with a footer"
            );
        }
        let got = z.offset_at(*at);
        if got.utoff != *want || want_dst.is_some_and(|dst| dst != got.isdst) {
            bad.push(format!("{layer} {zone} at {at}: got {got:?}, want offset {want}, DST {want_dst:?}"));
        }
    }
    assert_eq!(per_layer, [128, 50, 20, 10, 280, 12]);
    assert!(bad.is_empty(), "{} mismatches, first few:\n{}", bad.len(), bad.iter().take(12).map(String::as_str).collect::<Vec<_>>().join("\n"));
}

/// 全表自洽：每个时区的每一条跳变，前一秒读出的是上一条之后的偏移、发生的那一秒读出的是它
/// 之后的偏移；名字都与目录对得上。
#[test]
fn every_zone_is_self_consistent_at_its_own_transitions() {
    let db = Tzdb::baked().unwrap();
    let mut zones = 0usize;
    let mut transitions = 0usize;
    for i in 0..db.zone_count() {
        let z = db.zone_at(i).unwrap();
        zones += 1;
        let n = z.transitions();
        let mut prev = z.offset_before_first();
        for k in 0..n {
            let (at, after) = z.transition(k).unwrap();
            assert_eq!(z.offset_at(at - 1), prev, "{} before transition {k}", String::from_utf8_lossy(z.name()));
            assert_eq!(z.offset_at(at), after, "{} at transition {k}", String::from_utf8_lossy(z.name()));
            prev = after;
            transitions += 1;
        }
        assert_eq!(db.zone(z.name()).map(|q| q.name()), Some(z.name()));
    }
    // 逐时区数跳变时别名各算一遍；池里去重后的数见漂移守卫那一测。
    assert_eq!((zones, transitions), (598, 30682));
}

/// 规则写不成一行 POSIX 串的时区，数据把跳变一直排到 2086 年——照留。加沙 2038 年之后仍按
/// 数据走（脚部规则只是更往后的近似：它说的十月第四个星期四加五十小时，与数据里 Ramadan
/// 定下的日子并不年年相同）。
#[test]
fn far_future_explicit_transitions_are_kept() {
    let db = Tzdb::baked().unwrap();
    let gaza = db.zone(b"Asia/Gaza").unwrap();
    let last = gaza.transition(gaza.transitions() - 1).unwrap().0;
    assert_eq!(last, at(2086, 10, 25, 23, 0, 0), "the last explicit transition of Asia/Gaza");
    assert_eq!(gaza.rule(), b"EET-2EEST,M3.4.4/50,M10.4.4/50");
    let off = |y: i64, m: u32, d: u32, hh: i64| db.zone(b"Asia/Gaza").unwrap().offset_at(at(y, m, d, hh, 0, 0)).utoff;
    assert_eq!(off(2038, 9, 24, 22), 3 * 3600);
    assert_eq!(off(2038, 9, 24, 23), 2 * 3600);
    assert_eq!(off(2038, 10, 20, 0), 2 * 3600, "data says standard time; the footer rule alone would still say dst");
    assert_eq!(off(2039, 9, 16, 22), 3 * 3600);
    assert_eq!(off(2039, 9, 16, 23), 2 * 3600);
    // 规则串要用的地方：纽约的跳变排到 2037 年为止，之后靠它。
    let ny = db.zone(b"America/New_York").unwrap();
    assert_eq!(ny.transition(ny.transitions() - 1).unwrap().0, at(2037, 11, 1, 6, 0, 0));
    assert_eq!(ny.offset_at(at(2061, 7, 1, 0, 0, 0)).utoff, -4 * 3600);
}

/// 公历日期的 UTC 时刻（Howard Hinnant 的算法；`tests/read_face.rs` 里同一条）。
fn at(y: i64, m: u32, d: u32, hh: i64, mm: i64, ss: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp as i64 + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era * 146097 + doe - 719468) * 86400 + hh * 3600 + mm * 60 + ss
}

/// 读面把读不了的表逐一报出是哪一种错——拒得明白，不是笼统一句。
#[test]
fn read_face_names_the_error() {
    assert_eq!(Tzdb::parse(&[]).err(), Some(Error::BadLength));
    assert_eq!(Tzdb::parse(BAKED).err(), None);
}
