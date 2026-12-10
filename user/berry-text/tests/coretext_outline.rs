//! CoreText 参照对拍：字库每个字形的轮廓与推进量，和 macOS CoreText 导出的
//! 读数对。CoreText 自带一套字库解析器，和本库没有共用一行代码——这一关
//! 证明的是「读出来的轮廓和别人的实现一致」，不是自说自话。
//!
//! 参照由 `tests/coretext_oracle.py` 生成，路径从环境变量 `BERRY_CT_DUMP`
//! （兼容旧名 `BERRYOS_CT_DUMP`）读，字库从 `BERRY_CT_FONT`（兼容 `BERRYOS_CT_FONT`）
//! 读；没设就跳过（没有 macOS 的机器上没有这个参照）。对法：两条轮廓各自 flatten 成折线，本库折线的每个顶点到参照
//! 折线的最短距离、参照折线的每个顶点到本库折线的最短距离，取最大——轮廓
//! 一致时只剩 flatten 的误差，差一个设计单位就看得出来。

use std::collections::HashMap;

use berry_text::font::{Font, Path, PathVerb};

/// 仓里的桌面字库子集，相对本包目录。
const ZH_FONT: &str = "../berry-gfx/fonts/NotoSansCJKsc-Regular-Desktop-ZH.otf";
/// flatten 的平直容差（千分之一设计单位）。
const FLAT_TOL: i64 = 5;
/// 顶点偏差的上限（千分之一设计单位）：比一个设计单位小得多。
const MAX_DEVIATION: i64 = 50;
/// 推进量允许的差（千分之一设计单位）：CoreText 对可变字库按单精度算，末位有噪声。
const ADVANCE_TOL: i64 = 20;
/// 线段空间索引的格边长（千分之一设计单位）。
const CELL: i64 = 2000;

type Pt = (i64, i64);

/// 参照文件里的一个字形（千分之一设计单位）。
struct Ref {
    adv: i64,
    verbs: Vec<PathVerb>,
}

fn parse_dump(text: &str) -> (u16, HashMap<u16, Ref>) {
    let mut upem = 0u16;
    let mut refs = HashMap::new();
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        if w.is_empty() {
            continue;
        }
        if w[0] == "upem" {
            upem = w[1].parse().unwrap();
            continue;
        }
        assert_eq!(w[0], "g", "参照文件里没见过的行：{}", line);
        let gid: u16 = w[1].parse().unwrap();
        let adv: i64 = w[2].parse().unwrap();
        let n: usize = w[3].parse().unwrap();
        let mut verbs = Vec::with_capacity(n);
        let mut i = 4usize;
        while i < w.len() {
            let (kind, k) = match w[i] {
                "m" => (0, 2usize),
                "l" => (1, 2),
                "q" => (2, 4),
                "c" => (3, 6),
                "z" => (4, 0),
                other => panic!("参照文件里没见过的动词 {}", other),
            };
            let v: Vec<i64> = w[i + 1..i + 1 + k].iter().map(|s| s.parse().unwrap()).collect();
            verbs.push(match (kind, v.as_slice()) {
                (0, [a, b]) => PathVerb::Move(*a, *b),
                (1, [a, b]) => PathVerb::Line(*a, *b),
                (2, [a, b, c, d]) => PathVerb::Quad(*a, *b, *c, *d),
                (3, [a, b, c, d, e, f]) => PathVerb::Cubic(*a, *b, *c, *d, *e, *f),
                (4, []) => PathVerb::Close,
                _ => unreachable!(),
            });
            i += 1 + k;
        }
        assert_eq!(verbs.len(), n, "字形 {} 的动词数", gid);
        refs.insert(gid, Ref { adv, verbs });
    }
    (upem, refs)
}

/// 把一条轮廓 flatten 成各条子路径的折线；坐标乘 `scale` 得到千分之一设计
/// 单位（本库的轮廓是半个设计单位，乘五百；参照已经是千分之一单位）。
fn polyline(verbs: &[PathVerb], scale: i64) -> Vec<Vec<Pt>> {
    let s = |v: i64| v * scale;
    let mut contours: Vec<Vec<Pt>> = Vec::new();
    let (mut start, mut cur) = ((0i64, 0i64), (0i64, 0i64));
    for v in verbs {
        match *v {
            PathVerb::Move(a, b) => {
                start = (s(a), s(b));
                cur = start;
                contours.push(vec![start]);
            }
            PathVerb::Line(a, b) => {
                cur = (s(a), s(b));
                append(&mut contours, start, cur);
            }
            PathVerb::Quad(a, b, c, d) => {
                let end = (s(c), s(d));
                flatten_quad(&mut contours, start, cur, (s(a), s(b)), end);
                cur = end;
            }
            PathVerb::Cubic(a, b, c, d, e, f) => {
                let end = (s(e), s(f));
                flatten_cubic(&mut contours, start, cur, (s(a), s(b)), (s(c), s(d)), end);
                cur = end;
            }
            PathVerb::Close => cur = start,
        }
    }
    contours
}

/// 往末条子路径追加一点；轮廓不以移动起头时先从起点开一条。
fn append(contours: &mut Vec<Vec<Pt>>, start: Pt, p: Pt) {
    if contours.is_empty() {
        contours.push(vec![start]);
    }
    contours.last_mut().unwrap().push(p);
}

fn mid(a: Pt, b: Pt) -> Pt {
    ((a.0 + b.0) / 2, (a.1 + b.1) / 2)
}

/// 二次贝塞尔：二阶差分小到曲线离弦不超过容差就收。
fn flatten_quad(contours: &mut Vec<Vec<Pt>>, start: Pt, p0: Pt, c: Pt, p2: Pt) {
    let mut stack = vec![(p0, c, p2, 0u8)];
    while let Some((p0, c, p2, depth)) = stack.pop() {
        let second = (2 * c.0 - p0.0 - p2.0, 2 * c.1 - p0.1 - p2.1);
        if depth >= 14 || second.0.abs().max(second.1.abs()) <= 8 * FLAT_TOL {
            append(contours, start, p2);
            continue;
        }
        let (c1, c2) = (mid(p0, c), mid(c, p2));
        let p1 = mid(c1, c2);
        stack.push((p1, c2, p2, depth + 1));
        stack.push((p0, c1, p1, depth + 1));
    }
}

/// 三次贝塞尔：两个二阶差分都小到曲线离弦不超过容差就收。
fn flatten_cubic(contours: &mut Vec<Vec<Pt>>, start: Pt, p0: Pt, c1: Pt, c2: Pt, p3: Pt) {
    let mut stack = vec![(p0, c1, c2, p3, 0u8)];
    while let Some((p0, c1, c2, p3, depth)) = stack.pop() {
        let d1 = (3 * c1.0 - 2 * p0.0 - p3.0, 3 * c1.1 - 2 * p0.1 - p3.1);
        let d2 = (3 * c2.0 - p0.0 - 2 * p3.0, 3 * c2.1 - p0.1 - 2 * p3.1);
        let flat = d1.0.abs().max(d1.1.abs()).max(d2.0.abs().max(d2.1.abs())) <= 8 * FLAT_TOL;
        if depth >= 14 || flat {
            append(contours, start, p3);
            continue;
        }
        let (a, b, c) = (mid(p0, c1), mid(c1, c2), mid(c2, p3));
        let (d, e) = (mid(a, b), mid(b, c));
        let m = mid(d, e);
        stack.push((m, e, c, p3, depth + 1));
        stack.push((p0, a, d, m, depth + 1));
    }
}

/// 点到线段距离的平方。
fn dist2(p: Pt, a: Pt, b: Pt) -> i128 {
    let (vx, vy) = (i128::from(b.0 - a.0), i128::from(b.1 - a.1));
    let (wx, wy) = (i128::from(p.0 - a.0), i128::from(p.1 - a.1));
    let len2 = vx * vx + vy * vy;
    if len2 == 0 {
        return wx * wx + wy * wy;
    }
    let t = (wx * vx + wy * vy).clamp(0, len2);
    let (dx, dy) = (len2 * wx - t * vx, len2 * wy - t * vy);
    (dx * dx + dy * dy) / (len2 * len2)
}

/// 一组线段，按格索引：查最近的线段时只看顶点附近的几格。
struct Segments {
    pts: Vec<(Pt, Pt)>,
    cells: HashMap<(i64, i64), Vec<u32>>,
}

impl Segments {
    fn new(contours: &[Vec<Pt>]) -> Segments {
        let mut s = Segments { pts: Vec::new(), cells: HashMap::new() };
        for c in contours {
            for k in 0..c.len() {
                let (a, b) = (c[k], c[(k + 1) % c.len()]);
                if a == b {
                    continue;
                }
                let idx = s.pts.len() as u32;
                s.pts.push((a, b));
                for x in a.0.min(b.0).div_euclid(CELL)..=a.0.max(b.0).div_euclid(CELL) {
                    for y in a.1.min(b.1).div_euclid(CELL)..=a.1.max(b.1).div_euclid(CELL) {
                        s.cells.entry((x, y)).or_default().push(idx);
                    }
                }
            }
        }
        s
    }

    /// 顶点到这组线段的最短距离的平方；一格一格向外找，找到的距离已经比
    /// 更外圈的任何线段可能有的距离小就停。`seen` 按 `stamp` 认线段有没有看过。
    fn nearest(&self, p: Pt, stamp: u32, seen: &mut [u32]) -> i128 {
        if self.pts.is_empty() {
            return i128::MAX;
        }
        let (cx, cy) = (p.0.div_euclid(CELL), p.1.div_euclid(CELL));
        let mut best = i128::MAX;
        let mut visit = |x: i64, y: i64, best: &mut i128| {
            if let Some(list) = self.cells.get(&(x, y)) {
                for &i in list {
                    if seen[i as usize] == stamp {
                        continue;
                    }
                    seen[i as usize] = stamp;
                    let (a, b) = self.pts[i as usize];
                    *best = (*best).min(dist2(p, a, b));
                }
            }
        };
        for r in 0..4096i64 {
            for d in -r..=r {
                visit(cx + d, cy - r, &mut best);
                visit(cx + d, cy + r, &mut best);
                visit(cx - r, cy + d, &mut best);
                visit(cx + r, cy + d, &mut best);
            }
            // 没看过的线段都在 r 加一圈之外，离顶点不少于 r 减一格的边长。
            if best == 0 || (r >= 1 && i128::from((r - 1) * CELL).pow(2) >= best) {
                break;
            }
        }
        best
    }
}

/// 两条折线的最大偏差（千分之一设计单位）：各自顶点到对方线段的最短距离，取最大。
fn deviation(a: &[Vec<Pt>], b: &[Vec<Pt>]) -> i128 {
    let (sa, sb) = (Segments::new(a), Segments::new(b));
    let mut worst = 0i128;
    for (contours, to) in [(a, &sb), (b, &sa)] {
        // 每个顶点一个戳：上一个顶点看过的线段，这个顶点还得看。
        let mut seen = vec![u32::MAX; to.pts.len()];
        for (stamp, p) in contours.iter().flatten().enumerate() {
            worst = worst.max(to.nearest(*p, stamp as u32, &mut seen));
        }
    }
    isqrt(worst)
}

fn isqrt(v: i128) -> i128 {
    let mut r = v;
    let mut g = (v + 1) / 2;
    while g < r {
        r = g;
        g = (g + v / g.max(1)) / 2;
    }
    r
}

#[test]
fn coretext_outline() {
    let Ok(dump_path) = std::env::var("BERRY_CT_DUMP").or_else(|_| std::env::var("BERRYOS_CT_DUMP")) else {
        eprintln!("跳过：没设 BERRY_CT_DUMP（参照由 tests/coretext_oracle.py 生成）");
        return;
    };
    let default = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(ZH_FONT);
    let font_path = std::env::var("BERRY_CT_FONT")
        .or_else(|_| std::env::var("BERRYOS_CT_FONT"))
        .unwrap_or_else(|_| default.to_string_lossy().into_owned());
    let font_bytes = std::fs::read(&font_path).unwrap();
    let dump = std::fs::read_to_string(&dump_path).unwrap();
    let (upem, refs) = parse_dump(&dump);
    let font = Font::parse(&font_bytes).unwrap();
    assert_eq!(font.units_per_em(), upem);
    // 整份字库的每个字形都要读得出来：把读不出来的都数出来再报。
    let mut unreadable = Vec::new();
    for gid in 0..font.num_glyphs() {
        let mut p = Path::new();
        if let Err(e) = font.outline(gid, &mut p) {
            unreadable.push(format!("{}:{:?}", gid, e));
        }
    }
    assert!(unreadable.is_empty(), "{} 个字形读不出来，头几个：{}", unreadable.len(), unreadable.iter().take(12).cloned().collect::<Vec<_>>().join(" "));
    let mut devs: Vec<(i128, u16)> = Vec::new();
    for (gid, r) in &refs {
        let adv = i64::from(font.advance(*gid)) * 1000;
        assert!((adv - r.adv).abs() <= ADVANCE_TOL, "字形 {} 的推进量：本库 {}，参照 {}", gid, adv, r.adv);
        let mut p = Path::new();
        font.outline(*gid, &mut p).unwrap();
        let mine = polyline(&p.verbs, 500);
        let theirs = polyline(&r.verbs, 1);
        let mine_ink = mine.iter().any(|c| c.len() >= 2);
        let theirs_ink = theirs.iter().any(|c| c.len() >= 2);
        assert_eq!(mine_ink, theirs_ink, "字形 {} 一边有墨一边没有", gid);
        if mine_ink {
            let d = deviation(&mine, &theirs);
            devs.push((d, *gid));
            if std::env::var("BERRY_CT_DEBUG_GID")
                .or_else(|_| std::env::var("BERRYOS_CT_DEBUG_GID"))
                .is_ok_and(|g| g == gid.to_string())
            {
                eprintln!("本库：{:?}\n参照：{:?}", &p.verbs, &r.verbs);
            }
        }
    }
    devs.sort();
    let (worst, checked) = (devs.last().copied().unwrap_or_default(), devs.len());
    eprintln!(
        "对拍 {} 个有墨字形；最大偏差 {} 千分之一单位（字形 {}）；超出上限的 {} 个",
        checked,
        worst.0,
        worst.1,
        devs.iter().filter(|d| d.0 > i128::from(MAX_DEVIATION)).count()
    );
    for (d, gid) in devs.iter().rev().take(6) {
        eprintln!("  字形 {} 偏差 {}", gid, d);
    }
    assert!(checked > 0);
    assert!(worst.0 <= i128::from(MAX_DEVIATION), "字形 {} 的偏差 {}", worst.1, worst.0);
}

#[test]
fn helpers() {
    let square = |x: i64| -> Vec<Vec<Pt>> { vec![vec![(x, 0), (x + 1000, 0), (x + 1000, 1000), (x, 1000)]] };
    assert_eq!(deviation(&square(0), &square(0)), 0);
    assert_eq!(deviation(&square(0), &square(1000)), 1000);
    assert_eq!(deviation(&square(0), &square(500)), 500);
    assert_eq!(dist2((5, 5), (0, 0), (10, 0)), 25);
    assert_eq!(dist2((15, 0), (0, 0), (10, 0)), 25);
    assert_eq!(isqrt(1_000_000), 1000);
    // 曲线：flatten 之后落在曲线附近。
    let verbs = [PathVerb::Move(0, 0), PathVerb::Quad(500, 1000, 1000, 0), PathVerb::Close];
    let poly = polyline(&verbs, 1);
    assert!(poly[0].len() > 8);
    assert_eq!(poly[0].first(), Some(&(0, 0)));
    assert_eq!(poly[0].last(), Some(&(1000, 0)));
    let top = poly[0].iter().map(|p| p.1).max().unwrap();
    assert!((490..=510).contains(&top), "二次曲线的最高点在 500 附近：{}", top);
}
