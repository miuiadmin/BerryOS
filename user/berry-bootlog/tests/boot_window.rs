//! 开机窗回放（设计稿 §3.3 级别表的底数对拍、§8.4 宿主机测试）。夹具
//! `fixtures/boot-window.log` 是审计包 `ev/cloud-serial-20261129-2150.log` 的 boot 窗
//! 原字节：`BERRYBOOT ok` 行之后到 `LAUNCH ok` 行（含）加其换行，224 行 12367 字节、
//! 无回车，sha256 `52185cc54cc21c344b2eb285ca983c880d73643c6d9b2a1c6f3d30611c4f95fb`。
//!
//! 底数由独立的 Python 参考实现（同一张表）先算出来再钉在这里：
//! Milestone 49、Svc 42、Info 27、Warn 12、Debug 94（隐藏），上屏 130 行。
//! 设计稿表的 49/49/26/100 来自分类器脚本的「非 ASCII 一律 HEXYL」粗桶：那 24 行
//! 非 ASCII 行里 6 行其实是 Svc（vnet、vblk、gui-inputd×2、devmgr）与 Info（VGPU2）。
//!
//! 只用公开 API；几何取 1088×1920（guifbd 的生产几何 → 134 列 × 119 行）。

use berry_bootlog::{glyph, utf8, Delta, Face, Layout, Level};

const WIN: &[u8] = include_bytes!("fixtures/boot-window.log");
const COLS: u16 = 134;
const ROWS: u16 = 119;

fn idx(l: Level) -> usize {
    l as usize
}

/// 环内各行按级别计数，只数逻辑行的头行（续行不算）。
fn head_counts(face: &Face) -> [u32; 5] {
    let mut c = [0u32; 5];
    for i in 0..face.ring_len() {
        let r = face.ring_row(i);
        if !r.is_cont() {
            c[idx(r.level())] += 1;
        }
    }
    c
}

fn replay(bytes: &[u8]) -> (Face, Delta) {
    let mut face = Face::new(COLS, ROWS, 512).unwrap();
    let d = face.feed(bytes);
    (face, d)
}

fn assert_same_ring(a: &Face, b: &Face) {
    assert_eq!(a.ring_len(), b.ring_len());
    for i in 0..a.ring_len() {
        assert_eq!(a.ring_row(i), b.ring_row(i), "ring row {i}");
    }
}

/// 整份开机窗一次喂进：分级计数与底数一致，Debug 隐藏，行环与滚动不变量成立。
#[test]
fn boot_window_level_counts_match_baseline() {
    assert_eq!(WIN.len(), 12367);
    assert_eq!(WIN.iter().filter(|&&b| b == b'\n').count(), 224);
    let (face, d) = replay(WIN);
    assert_eq!(d.lines, 224);
    assert_eq!(face.total_lines(), 224);
    assert_eq!(face.pending(), 0, "末行带换行，无半行留存");
    let c = head_counts(&face);
    assert_eq!(c[idx(Level::Milestone)], 49, "Milestone 底数");
    assert_eq!(c[idx(Level::Svc)], 42, "Svc 底数");
    assert_eq!(c[idx(Level::Info)], 27, "Info 底数（含 3 条空行）");
    assert_eq!(c[idx(Level::Warn)], 12, "Warn 底数（vnet absent、vblk bad、gfx bad=0、app deferred×9）");
    assert_eq!(c[idx(Level::Debug)], 0, "Debug 不进环");
    assert_eq!(c.iter().sum::<u32>(), 130, "上屏逻辑行");
    assert_eq!(d.hidden, 94, "Debug 底数");
    assert_eq!(face.total_hidden(), 94);
    // 折行：berry-power 156 字节、devmgr 147 字节带 8 个宽字（139 格）各折一行。
    assert_eq!(d.new_rows, 132);
    assert_eq!(face.ring_len(), 132);
    // 硬切：HEXYL 的上下框线行各 240 字节（数据行只有 92 到 124 字节），各切一次（隐藏也切）。
    assert_eq!(face.total_cuts(), 2);
    // 可见窗口 = 环尾 119 行；本轮滚动 = 环长 − 窗口；整幅脏。
    assert_eq!(face.shown(), ROWS);
    assert_eq!(d.scrolled, 132 - ROWS as u32);
    assert_eq!(face.total_scrolled(), d.scrolled);
    assert_eq!(d.dirty(), Some((0, ROWS - 1)));
    // 每行不超列数；续行都带 CONT 位；空行恰 3 条。
    let mut blank = 0;
    let mut cont = 0;
    for i in 0..face.ring_len() {
        let r = face.ring_row(i);
        assert!(r.n() <= COLS, "row {i} n={}", r.n());
        if r.is_blank() {
            blank += 1;
        }
        if r.is_cont() {
            cont += 1;
        }
    }
    assert_eq!((blank, cont), (3, 2));
    // 屏幕行与环尾对齐。
    for y in 0..ROWS {
        assert_eq!(face.row(y), face.ring_row(132 - ROWS as usize + y as usize), "y={y}");
    }
    // 心跳的「最近服务」：LAUNCH ok 前最后一条 name: 行是 launcher:。
    assert_eq!(face.last_svc(), b"launcher");
    let mut buf = [0u8; 64];
    assert_eq!(face.heartbeat(&mut buf, 12), Some(20));
    assert_eq!(&buf[..20], b"waiting launcher 12s");
}

/// 撕裂纹：任意切点分成两轮，行环、计数与一次喂逐字节相同。
#[test]
fn torn_feeds_match_single_feed() {
    let (once, _) = replay(WIN);
    let mut cuts: Vec<usize> = vec![0, 1, WIN.len() - 1, WIN.len(), WIN.len() / 2, WIN.len() / 3];
    // 每个 `\n` 的前一字节与后一字节、每行中点，都是最可能撕开的位置。
    for (i, &b) in WIN.iter().enumerate() {
        if b == b'\n' {
            cuts.push(i);
            cuts.push(i + 1);
        }
    }
    for &cut in &cuts {
        let mut torn = Face::new(COLS, ROWS, 512).unwrap();
        torn.feed(&WIN[..cut]);
        torn.feed(&WIN[cut..]);
        assert_eq!(torn.total_lines(), 224, "cut={cut}");
        assert_eq!(torn.total_hidden(), 94, "cut={cut}");
        assert_eq!(torn.total_cuts(), 2, "cut={cut}");
        assert_same_ring(&torn, &once);
    }
    // 逐字节喂（224 行 × 每字节一轮）：同样相同。
    let mut drip = Face::new(COLS, ROWS, 512).unwrap();
    for &b in WIN {
        drip.feed(core::slice::from_ref(&b));
    }
    assert_same_ring(&drip, &once);
    assert_eq!((drip.total_lines(), drip.total_hidden(), drip.total_cuts()), (224, 94, 2));
}

/// 回车：每个 `\n` 前补 `\r`、若干行里塞孤立 `\r`，结果不变。
#[test]
fn cr_is_dropped() {
    let (once, _) = replay(WIN);
    let mut crlf: Vec<u8> = Vec::with_capacity(WIN.len() + 224 + 50);
    for (i, &b) in WIN.iter().enumerate() {
        if b == b'\n' {
            crlf.push(b'\r');
        }
        crlf.push(b);
        if i % 97 == 0 {
            crlf.push(b'\r');
        }
    }
    let (f, d) = replay(&crlf);
    assert_eq!(d.lines, 224);
    assert_eq!(f.pending(), 0);
    assert_same_ring(&f, &once);
}

/// 开机窗里的全部非 ASCII 码点都有字形（生成器的开机窗律在 Rust 侧再执法一次）。
#[test]
fn every_non_ascii_codepoint_in_window_has_glyph() {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = [0u32; 512];
    for line in WIN.split(|&b| b == b'\n') {
        let n = utf8::decode(line, &mut out);
        assert!(!out[..n].contains(&utf8::REPLACEMENT), "夹具必须是合法 UTF-8");
        for &cp in &out[..n] {
            if cp > 0x7F {
                seen.insert(cp);
            }
        }
    }
    assert_eq!(seen.len(), 51, "开机窗非 ASCII 码点数");
    for cp in &seen {
        assert!(glyph::lookup(*cp).is_some(), "U+{cp:04X} 无字形");
    }
    // 上屏行里的宽字样例：分（vblk）、—（vnet）、‰（VGPU2）、→（devmgr）在字源里全宽；
    // ✓ 仓内子集缺形，由生成器合成 8×16 窄形，占一格。
    for cp in [0x5206u32, 0x2014, 0x2030, 0x2192] {
        assert_eq!(glyph::width_of(cp), 2, "U+{cp:04X} 在思源黑体里全宽");
    }
    for cp in [0x2713u32, 0x2022, 0x22C4] {
        assert!(matches!(glyph::lookup(cp), Some(glyph::Glyph::Narrow(_))), "U+{cp:04X} 合成窄形");
    }
}

/// 可见窗口里确实是开机窗的末尾：环尾最后一行是 LAUNCH ok、Milestone 级。
#[test]
fn window_tail_is_launch_ok() {
    let (face, _) = replay(WIN);
    let last = face.row(ROWS - 1);
    assert_eq!(last.level(), Level::Milestone);
    let text: String = last.glyphs().map(|(_, g, _)| match g {
        glyph::CellGlyph::Ascii(b) => b as char,
        _ => '?',
    }).collect();
    assert_eq!(text, "LAUNCH ok");
    // 首行（环最老）是 1BerryOS boot 的 Info 行。
    assert_eq!(face.ring_row(0).level(), Level::Info);
    assert_eq!(face.ring_row(0).n(), 66);
}

/// 版式：生产几何 1088×1920 → 134 列 × 119 行，原点 (8, 8)。
#[test]
fn layout_for_production_geometry() {
    let l = Layout::for_screen(1088, 1920);
    assert_eq!((l.cols, l.rows, l.x0, l.y0), (COLS, ROWS, 8, 8));
    let f = Face::for_layout(&l).unwrap();
    assert_eq!((f.cols(), f.rows(), f.cap()), (COLS, ROWS, 512));
}
