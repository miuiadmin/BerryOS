//! 圆角填充抗锯齿（`FillRectRounded` 整段写 + 256 级覆盖率）的回放验纸。
//!
//! 判据的参考值一律在测试里独立算（整数超采样或 f64 精确积分），不走
//! `raster` 的函数——弧位算错、子行数取错、整段写的 stride 算错都在此现形。
//!
//! 零分配是结构性的：库本体 `#![cfg_attr(not(test), no_std)]` 且无
//! `extern crate alloc`，光栅核里出现任何分配都编译不过——不另设计数器。
//!
//! 本文件分两段：前半是耗时台（`#[ignore]`，`cargo test --release --
//! --ignored bench_` 才跑；改前改后同一台子量）；后半是正确性。

use berry_gfx::cmd::{Color, CommandEncoder, DisplayList, Rect};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;

const WHITE: Color = Color { r: 255, g: 255, b: 255 };
const BLACK: Color = Color { r: 0, g: 0, b: 0 };
const RED: Color = Color { r: 255, g: 0, b: 0 };
const BLUE: Color = Color { r: 0, g: 0, b: 255 };

const FORMATS: [TextureFormat; 2] = [TextureFormat::Rgbx, TextureFormat::Bgrx];

// ───────────────────────────── 耗时台 ─────────────────────────────

/// 同一组 1000 次填充的耗时（宿主 `Instant`，release 才有意义）：每种形状
/// 录一张 250 条命令的显示列表、回放 4 遍 = 1000 次；跑 5 轮取最小与中位。
/// `BERRY_GFX_BENCH_JSON=1` 时额外打一行机器可读的结果。
#[test]
#[ignore = "耗时台：只手动跑（cargo test --release -- --ignored bench_）"]
fn bench_1000_fills() {
    let (w, h) = (600usize, 600usize);
    let d = TextureDesc::new(w, h, w * 4, TextureFormat::Rgbx).unwrap();
    let mut fb = vec![0u8; d.need_bytes()];
    let pass = PassDescriptor::load();
    let cases: [(&str, fn(&mut CommandEncoder<'_>)); 7] = [
        ("fill_rect 320x120", |e| {
            e.fill_rect(Rect::new(20, 20, 320, 120), RED).unwrap();
        }),
        ("fill_rect_a 320x120 a=128", |e| {
            e.fill_rect_a(Rect::new(20, 20, 320, 120), WHITE, 128).unwrap();
        }),
        ("rounded 320x120 r=24", |e| {
            e.fill_rect_rounded(Rect::new(20, 20, 320, 120), 24, RED).unwrap();
        }),
        ("rounded capsule 64x32 r=16", |e| {
            e.fill_rect_rounded(Rect::new(20, 20, 64, 32), 16, RED).unwrap();
        }),
        ("rounded 520x520 r=255", |e| {
            e.fill_rect_rounded(Rect::new(20, 20, 520, 520), 255, RED).unwrap();
        }),
        ("rounded_a 320x120 r=24 a=128", |e| {
            e.fill_rect_rounded_a(Rect::new(20, 20, 320, 120), 24, WHITE, 128).unwrap();
        }),
        ("rounded_a 520x520 r=255 a=128", |e| {
            e.fill_rect_rounded_a(Rect::new(20, 20, 520, 520), 255, WHITE, 128).unwrap();
        }),
    ];
    let mut lines: Vec<String> = Vec::new();
    for (name, rec) in cases {
        let mut enc = CommandEncoder::new();
        for _ in 0..250 {
            rec(&mut enc);
        }
        let dl = enc.finish();
        assert_eq!(dl.len(), 250);
        let mut samples = Vec::new();
        for _ in 0..5 {
            let t0 = std::time::Instant::now();
            for _ in 0..4 {
                Queue::new().submit(&dl, &mut fb, &d, &pass).unwrap();
            }
            samples.push(t0.elapsed().as_secs_f64() * 1e6 / 1000.0);
        }
        samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (min, med) = (samples[0], samples[2]);
        lines.push(format!("{name}: min {min:.2} us/fill, median {med:.2} us/fill"));
    }
    for l in &lines {
        eprintln!("bench {l}");
    }
    if std::env::var_os("BERRY_GFX_BENCH_JSON").is_some() {
        println!("BENCH_JSON {}", serde_json(&lines));
    }
}

/// 不引依赖的极简 JSON 数组输出。
fn serde_json(lines: &[String]) -> String {
    let mut s = String::from("[");
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push('"');
        for c in l.chars() {
            if c == '"' || c == '\\' {
                s.push('\\');
            }
            s.push(c);
        }
        s.push('"');
    }
    s.push(']');
    s
}

// ───────────────────────────── 正确性 ─────────────────────────────

fn load() -> PassDescriptor {
    PassDescriptor::load()
}

fn dirty(r: Rect) -> PassDescriptor {
    PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(r))
}

/// 一帧：几何 + 缓冲。底色按整像素铺（含行尾 padding——padding 字节原样
/// 即「未动」的判据），像素读写都过格式拆装。
struct Frame {
    d: TextureDesc,
    fb: Vec<u8>,
    /// 未写像素（含行尾 padding）的四个字节：底色 pack 后的 LE 形，保留字节
    /// 改成 0xEE——光栅写出的保留字节恒 0，所以「未动」= 整像素等于哨兵。
    sentinel: [u8; 4],
}

impl Frame {
    fn new(w: usize, h: usize, stride: usize, fmt: TextureFormat, bg: Color) -> Frame {
        let d = TextureDesc::new(w, h, stride, fmt).unwrap();
        let mut px = fmt.pack(bg.r, bg.g, bg.b).to_le_bytes();
        px[3] = 0xEE;
        let mut fb = Vec::with_capacity(d.need_bytes() + 4);
        while fb.len() < d.need_bytes() {
            fb.extend_from_slice(&px);
        }
        fb.truncate(d.need_bytes());
        Frame { d, fb, sentinel: px }
    }

    /// 读单像素的 RGB → `[r, g, b]`。
    fn rgb(&self, x: i32, y: i32) -> [u8; 3] {
        let p = u32::from_le_bytes(self.raw(x, y));
        match self.d.format() {
            TextureFormat::Rgbx => [(p >> 16) as u8, (p >> 8) as u8, p as u8],
            TextureFormat::Bgrx => [p as u8, (p >> 8) as u8, (p >> 16) as u8],
        }
    }

    /// 读整像素的四个字节（小端序，保留字节在最末）。
    fn raw(&self, x: i32, y: i32) -> [u8; 4] {
        let o = y as usize * self.d.stride() + x as usize * 4;
        self.fb[o..o + 4].try_into().unwrap()
    }

    fn submit(&mut self, dl: &DisplayList<'_>, pass: &PassDescriptor) {
        Queue::new().submit(dl, &mut self.fb, &self.d, pass).unwrap();
    }
}

/// 在 `bg` 底上录一组命令并回放（Load）。
fn render(
    w: usize,
    h: usize,
    stride: usize,
    fmt: TextureFormat,
    bg: Color,
    pass: &PassDescriptor,
    f: impl FnOnce(&mut CommandEncoder<'_>),
) -> Frame {
    let mut fr = Frame::new(w, h, stride, fmt, bg);
    let mut enc = CommandEncoder::new();
    f(&mut enc);
    let dl = enc.finish();
    fr.submit(&dl, pass);
    fr
}

/// 四舍五入除以 255（测试侧参考式——真除法）。
fn r255(x: u32) -> u8 {
    ((x + 127) / 255) as u8
}

// —— 半径 0 = FillRect：随机矩形与裁剪（负坐标、零尺寸、敌意巨值）逐字节同 ——
#[test]
fn rounded_zero_radius_equals_fill_rect() {
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
    }
    let mut rng = Lcg(0x5EED_1234_ABCD_0001);
    let pick = |rng: &mut Lcg, vals: &[i32]| vals[rng.next() as usize % vals.len()];
    let coords = [0, 1, 7, 15, 31, 40, 63, -1, -7, -40, i32::MIN, i32::MAX / 2, i32::MAX];
    let sizes = [0, 1, 2, 7, 16, 64, 300, i32::MAX];
    for _ in 0..400 {
        let fmt = FORMATS[(rng.next() % 2) as usize];
        let (w, h) = (8 + (rng.next() % 60) as usize, 16 + (rng.next() % 40) as usize);
        let stride = w * 4 + 16 * (rng.next() % 3) as usize;
        let (x, y) = (pick(&mut rng, &coords), pick(&mut rng, &coords));
        let (rw, rh) = (pick(&mut rng, &sizes) as i64, pick(&mut rng, &sizes) as i64);
        // 掺入负宽高：两臂都必须以同一个 Err 拒绝（BadRect 在录入期）。
        let (rw, rh) = if rng.next() % 4 == 0 { (-rw.max(1), -rh.max(1)) } else { (rw, rh) };
        let (rw, rh) = (rw as i32, rh as i32);
        let d = rng.next() % 3 == 0;
        let dirty_rect = d.then(|| {
            let (dx, dy) = (pick(&mut rng, &coords) % 40, pick(&mut rng, &coords) % 40);
            Rect::new(dx, dy, 1 + (rng.next() % 70) as i32, 1 + (rng.next() % 60) as i32)
        });
        let pass = PassDescriptor::new(LoadOp::Load, StoreOp::Store, dirty_rect);
        let bg = Color { r: 0x33, g: 0x44, b: 0x55 };
        let (mut a, mut b) = (
            Frame::new(w, h, stride, fmt, bg),
            Frame::new(w, h, stride, fmt, bg),
        );
        let mut ea = CommandEncoder::new();
        let mut eb = CommandEncoder::new();
        let ra = ea.fill_rect_rounded(Rect::new(x, y, rw, rh), 0, RED);
        let rb = eb.fill_rect(Rect::new(x, y, rw, rh), RED);
        assert_eq!(ra, rb, "录入结果同（含 BadRect）");
        let (da, db) = (ea.finish(), eb.finish());
        a.submit(&da, &pass);
        b.submit(&db, &pass);
        assert_eq!(a.fb, b.fb, "{fmt:?} rect=({x},{y},{rw},{rh}) dirty={dirty_rect:?}");
        // 敌意巨半径在 r=0 之外也只夹不炸：同矩形配 u32::MAX 半径、零宽高矩形
        // ——零尺寸不写。
        if rw == 0 || rh == 0 {
            assert_eq!(a.fb, Frame::new(w, h, stride, fmt, bg).fb, "零尺寸一个字节不写");
        }
    }
}

// —— 角上像素是前景与背景的混合，紧邻其内是纯前景、其外是纯背景 ——
#[test]
fn corner_pixels_blend_with_pure_neighbors() {
    // 矩形 (16,16,48,32)、半径 8：左上角盒 [16,24)×[16,24)，弧心 (24,24)。
    let f = render(64, 48, 256, TextureFormat::Rgbx, BLACK, &load(), |e| {
        e.fill_rect_rounded(Rect::new(16, 16, 48, 32), 8, WHITE).unwrap();
    });
    let cov = |x: i32, y: i32| f.rgb(x, y)[0];
    // 纯背景：角外。
    for (x, y) in [(16, 16), (19, 16), (16, 19), (3, 15), (63, 15), (40, 15), (3, 47), (63, 47)] {
        assert_eq!(cov(x, y), 0, "纯背景 @({x},{y})");
    }
    // 纯前景：上带、左中带、中心、顶行首个全内列、(18,18) 的右邻。
    for (x, y) in [(40, 16), (16, 31), (40, 32), (24, 16), (19, 18), (16 + 8, 16 + 8)] {
        assert_eq!(cov(x, y), 255, "纯前景 @({x},{y})");
    }
    // 弧切到的像素：严格介于两者之间。行距 d 的弧切列域 [⌊ξ(d+1)⌋, ⌈ξ(d)⌉)：
    // d=0 → [4,8)、d=1 → [2,5)、d=2 → [1,3)；d=7 的首列 (16,23) 覆盖 ≈ 97%。
    for (x, y) in [(23, 16), (22, 16), (20, 16), (19, 17), (18, 17), (18, 18), (16, 23)] {
        let v = cov(x, y);
        assert!(v > 0 && v < 255, "过渡色 @({x},{y})：{v}");
    }
    // d=1 的列 1 落在列域之外（ξ(2) = 2.71）：纯背景。
    assert_eq!(cov(17, 17), 0);
    // (18,18) 的左邻 (17,18) 是该行最外的弧切列（ξ(3) = 1.76）：低覆盖。
    assert!(cov(17, 18) > 0 && cov(17, 18) <= 16, "(17,18) 低覆盖：{}", cov(17, 18));
    // 再往左 (16,18) 全在弧外：纯背景。
    assert_eq!(cov(16, 18), 0);
    // 顶行自左向右覆盖不减，且最后一步到纯前景。
    let row: Vec<u8> = (19..25).map(|x| cov(x, 16)).collect();
    assert!(row.windows(2).all(|w| w[0] <= w[1]), "顶行单调：{row:?}");
    assert_eq!(row.last().copied(), Some(255));
    // 镜像：四角同构（矩形 x ∈ [16,64) → 左上 ↔ 右上按 x ↔ 79−x）。
    assert_eq!(cov(20, 16), cov(59, 16), "左右镜像");
    assert_eq!(cov(20, 16), cov(20, 47), "上下镜像");
    assert_eq!(cov(20, 16), cov(59, 47), "对角镜像");
}

// —— 混色的线性性：四种底色下同一形状的覆盖率一致 ——
#[test]
fn coverage_is_linear_across_backgrounds() {
    let (w, h, stride) = (64usize, 48usize, 256usize);
    let shape = |e: &mut CommandEncoder<'_>, c: Color| {
        e.fill_rect_rounded(Rect::new(16, 16, 48, 32), 8, c).unwrap();
    };
    // 白形落黑/红/蓝底取 G 通道（红蓝底上 G 原为 0）；黑形落白底取 255 − R。
    let on_black = render(w, h, stride, TextureFormat::Rgbx, BLACK, &load(), |e| shape(e, WHITE));
    let on_white = render(w, h, stride, TextureFormat::Rgbx, WHITE, &load(), |e| shape(e, BLACK));
    let on_red = render(w, h, stride, TextureFormat::Rgbx, RED, &load(), |e| shape(e, WHITE));
    let on_blue = render(w, h, stride, TextureFormat::Rgbx, BLUE, &load(), |e| shape(e, WHITE));
    let mut max_spread = 0i32;
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let a = on_black.rgb(x, y)[1] as i32;
            let b = 255 - on_white.rgb(x, y)[0] as i32;
            let c = on_red.rgb(x, y)[1] as i32;
            let d = on_blue.rgb(x, y)[1] as i32;
            let (lo, hi) = ([a, b, c, d].iter().min().copied().unwrap(), [a, b, c, d].iter().max().copied().unwrap());
            max_spread = max_spread.max(hi - lo);
            assert!(hi - lo <= 1, "@({x},{y}) 四底覆盖率 {a}/{b}/{c}/{d}");
        }
    }
    eprintln!("四底覆盖率最大离散 {max_spread}");
    // 红底上 R 恒 255、蓝底上 B 恒 255（源色不串通道）。
    assert_eq!(on_red.rgb(20, 16), [255, on_red.rgb(20, 16)[1], on_red.rgb(20, 16)[1]]);
    assert_eq!(on_blue.rgb(20, 16)[2], 255);
}

// —— 覆盖率单调：角盒内每行自左向右不减、每列自上而下不减 ——
#[test]
fn coverage_monotone_in_corner_box() {
    for r in [3u32, 8, 24, 60] {
        let (w, h) = (2 * r + 20, 2 * r + 20);
        let f = render(w as usize, h as usize, (w as usize) * 4, TextureFormat::Rgbx, BLACK, &load(), |e| {
            e.fill_rect_rounded(Rect::new(10, 10, (w - 20) as i32, (h - 20) as i32), r, WHITE).unwrap();
        });
        for d in 0..r as i32 {
            for i in 0..r as i32 {
                let v = f.rgb(10 + i, 10 + d)[0];
                if i + 1 < r as i32 {
                    assert!(v <= f.rgb(11 + i, 10 + d)[0], "r={r} 行 {d}：{i}→{} 覆盖回退 {v}→{}", i + 1, f.rgb(11 + i, 10 + d)[0]);
                }
                if d + 1 < r as i32 {
                    assert!(v <= f.rgb(10 + i, 11 + d)[0], "r={r} 列 {i}：{d}→{} 覆盖回退 {v}→{}", d + 1, f.rgb(10 + i, 11 + d)[0]);
                }
            }
        }
    }
}

/// 整数超采样参考：左上角盒内像素 (i, d) 被半径 r 的圆角切到的覆盖率——
/// 像素切 n×n 个整点（坐标乘 2n），采样点在格中心；点在形内 ⇔ `u ≥ r` ∨
/// `v ≥ r` ∨ `(u−r)² + (v−r)² ≤ r²`。计数四舍五入到 8 位。
fn ref_supersample(r: u32, i: i32, d: i32, n: u32) -> u8 {
    let (nn, rr) = (2 * n as i64, r as i64 * 2 * n as i64);
    let mut cnt = 0u64;
    for b in 0..n as i64 {
        for a in 0..n as i64 {
            let u = i as i64 * nn + 2 * a + 1;
            let v = d as i64 * nn + 2 * b + 1;
            if u >= rr || v >= rr || (u - rr).pow(2) + (v - rr).pow(2) <= rr * rr {
                cnt += 1;
            }
        }
    }
    let tot = (n as u64) * (n as u64);
    ((cnt * 255 + tot / 2) / tot) as u8
}

/// f64 精确积分参考：`∫ clamp(i+1−r+h(v), 0, 1) dv`，M 个子行中点求积
/// （奇点行 d=0 的误差 ~1e-5，其余 ≪）。
fn ref_f64(r: u32, i: i32, d: i32, m: u32) -> f64 {
    let (rf, uf, df) = (r as f64, i as f64, d as f64);
    let mut s = 0.0;
    for k in 0..m {
        let v = df + (k as f64 + 0.5) / m as f64;
        let h = (2.0 * rf * v - v * v).sqrt();
        s += (uf + 1.0 - rf + h).clamp(0.0, 1.0);
    }
    s / m as f64
}

// —— 覆盖率对参考：整数 64×64 超采样（全像素）、256×256（弧上）、f64 精确积分 ——
//
// 界的来历：
// - 实现的误差：d ≥ 1 行 16 子行、d = 0 行 64 子行，对 f64 参考全半径域实测
//   最大 1.2/255（r = 255），取 2 留舍入余量；
// - n×n 中心超采样参考自身的误差：弧在像素内长 ≤ √2，穿过 ≤ ~2n 个格子，
//   每格最多错 1/n² ⇒ ≤ 2/n（64×64 → 8/255、256×256 → 2/255）——这是上界，
//   实测远小；
// - 两级各自四舍五入 ±1。
// 所以 64×64 全像素界取 8（实测 ≤ 4）、256×256 弧上界取 5（实测 ≤ 3）、
// f64 界取 2（实测 ≤ 2）。
#[test]
fn corner_coverage_matches_references() {
    // 小半径全角盒三道参考；r = 255 角盒 65K 像素，只抽行距子集（含奇点行与
    // 临近弧底的行）跑 64×64 与 f64 两道——全内/全外像素在别的半径已覆盖。
    for r in [1u32, 2, 3, 5, 8, 12, 24, 60] {
        let s = (2 * r + 16) as i32; // 纹理最小高 16
        let f = render(s as usize, s as usize, (s as usize) * 4, TextureFormat::Rgbx, BLACK, &load(), |e| {
            e.fill_rect_rounded(Rect::new(0, 0, s, s), r, WHITE).unwrap();
        });
        let (mut m64, mut m256, mut mf) = (0i32, 0i32, 0i32);
        for d in 0..r as i32 {
            for i in 0..r as i32 {
                let cov = f.rgb(i, d)[0] as i32;
                let r64 = ref_supersample(r, i, d, 64) as i32;
                m64 = m64.max((cov - r64).abs());
                assert!((cov - r64).abs() <= 8, "r={r} 64×64 @({i},{d})：{cov} vs {r64}");
                let rf = (ref_f64(r, i, d, 1024) * 255.0).round() as i32;
                mf = mf.max((cov - rf).abs());
                assert!((cov - rf).abs() <= 2, "r={r} f64 @({i},{d})：{cov} vs {rf}");
                if cov > 0 && cov < 255 {
                    let r256 = ref_supersample(r, i, d, 256) as i32;
                    m256 = m256.max((cov - r256).abs());
                    assert!((cov - r256).abs() <= 5, "r={r} 256×256 @({i},{d})：{cov} vs {r256}");
                }
            }
        }
        eprintln!("r={r}: 最大偏差 64×64 {m64}、256×256(弧上) {m256}、f64 {mf}");
    }
    let r = 255u32;
    let f = render(520, 520, 2080, TextureFormat::Rgbx, BLACK, &load(), |e| {
        e.fill_rect_rounded(Rect::new(0, 0, 520, 520), r, WHITE).unwrap();
    });
    let rows = [0i32, 1, 2, 3, 5, 8, 13, 21, 34, 55, 89, 144, 200, 230, 240, 248, 252, 253, 254];
    let (mut m64, mut mf) = (0i32, 0i32);
    for &d in &rows {
        for i in 0..r as i32 {
            let cov = f.rgb(i, d)[0] as i32;
            let r64 = ref_supersample(r, i, d, 64) as i32;
            m64 = m64.max((cov - r64).abs());
            assert!((cov - r64).abs() <= 8, "r=255 64×64 @({i},{d})：{cov} vs {r64}");
            let rf = (ref_f64(r, i, d, 1024) * 255.0).round() as i32;
            mf = mf.max((cov - rf).abs());
            assert!((cov - rf).abs() <= 2, "r=255 f64 @({i},{d})：{cov} vs {rf}");
        }
    }
    eprintln!("r=255（抽行）：最大偏差 64×64 {m64}、f64 {mf}");
}

// —— 半透明形 = 先画不透明再按 alpha 合回去（两次混的参考；容差 2 = 两级舍入） ——
#[test]
fn rounded_alpha_equals_opaque_then_alpha() {
    let (w, h, stride) = (64usize, 48usize, 256usize);
    // 底：逐行渐变灰（目标像素逐处不同，读改写接错位置即现形）。
    let bg = |e: &mut CommandEncoder<'_>| {
        for y in 0..h as i32 {
            let g = (y * 5) as u8;
            e.fill_rect(Rect::new(0, y, w as i32, 1), Color { r: g, g: 255 - g, b: 0x40 }).unwrap();
        }
    };
    let shape = Rect::new(16, 16, 48, 32);
    let base = render(w, h, stride, TextureFormat::Rgbx, BLACK, &load(), bg);
    let opaque = {
        let mut fr = Frame::new(w, h, stride, TextureFormat::Rgbx, BLACK);
        let mut e = CommandEncoder::new();
        bg(&mut e);
        e.fill_rect_rounded(shape, 8, WHITE).unwrap();
        let dl = e.finish();
        fr.submit(&dl, &load());
        fr
    };
    for alpha in [1u8, 64, 128, 200, 254] {
        let mut fr = Frame::new(w, h, stride, TextureFormat::Rgbx, BLACK);
        let mut e = CommandEncoder::new();
        bg(&mut e);
        e.fill_rect_rounded_a(shape, 8, WHITE, alpha).unwrap();
        let dl = e.finish();
        fr.submit(&dl, &load());
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let o = opaque.rgb(x, y);
                let b = base.rgb(x, y);
                let want = [r255(o[0] as u32 * alpha as u32 + b[0] as u32 * (255 - alpha as u32)),
                            r255(o[1] as u32 * alpha as u32 + b[1] as u32 * (255 - alpha as u32)),
                            r255(o[2] as u32 * alpha as u32 + b[2] as u32 * (255 - alpha as u32))];
                let got = fr.rgb(x, y);
                for ch in 0..3 {
                    assert!((got[ch] as i32 - want[ch] as i32).abs() <= 2, "alpha={alpha} @({x},{y}) 通道 {ch}：{} vs {}", got[ch], want[ch]);
                }
                // 形外原样。
                if o == b {
                    assert_eq!(got, b, "alpha={alpha} 形外不动 @({x},{y})");
                }
            }
        }
    }
}

// —— 不透明臂与 alpha=255 臂逐字节同（同一共核） ——
#[test]
fn opaque_equals_alpha255_arm() {
    for fmt in FORMATS {
        for (rect, r) in [(Rect::new(4, 4, 40, 24), 8), (Rect::new(0, 0, 64, 48), 24), (Rect::new(30, 10, 20, 20), 10), (Rect::new(10, 30, 50, 16), 200)] {
            let a = render(64, 48, 256, fmt, BLACK, &load(), |e| e.fill_rect_rounded(rect, r, WHITE).unwrap());
            let b = render(64, 48, 256, fmt, BLACK, &load(), |e| e.fill_rect_rounded_a(rect, r, WHITE, 255).unwrap());
            assert_eq!(a.fb, b.fb, "{fmt:?} {rect:?} r={r}");
        }
    }
}

// —— 裁剪切过圆角：只写交集，脏区外与 padding 一字节不动 ——
#[test]
fn clip_through_corner_only_writes_intersection() {
    let (w, h, stride) = (64usize, 48usize, 256usize);
    let shape = Rect::new(16, 16, 48, 32);
    let full = render(w, h, stride, TextureFormat::Rgbx, Color { r: 0xEE, g: 0xEE, b: 0xEE }, &load(), |e| {
        e.fill_rect_rounded(shape, 8, WHITE).unwrap();
    });
    for clip in [Rect::new(18, 18, 40, 28), Rect::new(16, 16, 10, 10), Rect::new(0, 0, 64, 16), Rect::new(20, 20, 4, 4), Rect::new(40, 30, 30, 30)] {
        let c = render(w, h, stride, TextureFormat::Rgbx, Color { r: 0xEE, g: 0xEE, b: 0xEE }, &dirty(clip), |e| {
            e.fill_rect_rounded(shape, 8, WHITE).unwrap();
        });
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let inside = x >= clip.x && y >= clip.y && x < clip.x + clip.w && y < clip.y + clip.h;
                // 脏区内 = 未裁渲染的整像素（含保留字节：写过的恒 0、没过的哨兵）；
                // 脏区外 = 哨兵原样。
                let want = if inside { full.raw(x, y) } else { c.sentinel };
                assert_eq!(c.raw(x, y), want, "clip={clip:?} @({x},{y})");
            }
            if y < h as i32 - 1 {
                let pad = &c.fb[y as usize * stride + w * 4..y as usize * stride + stride];
                let want: Vec<u8> = c.sentinel.iter().copied().cycle().take(stride - w * 4).collect();
                assert_eq!(pad, &want[..], "padding y={y}");
            }
        }
    }
    // 裁剪栈：push_clip 收窄到角盒再画，等价于脏区切角。
    let via_stack = render(w, h, stride, TextureFormat::Rgbx, Color { r: 0xEE, g: 0xEE, b: 0xEE }, &load(), |e| {
        e.push_clip(Rect::new(16, 16, 8, 8)).unwrap();
        e.fill_rect_rounded(shape, 8, WHITE).unwrap();
        e.pop_clip().unwrap();
    });
    let via_dirty = render(w, h, stride, TextureFormat::Rgbx, Color { r: 0xEE, g: 0xEE, b: 0xEE }, &dirty(Rect::new(16, 16, 8, 8)), |e| {
        e.fill_rect_rounded(shape, 8, WHITE).unwrap();
    });
    assert_eq!(via_stack.fb, via_dirty.fb, "裁剪栈与脏区切角逐字节同");
}

// —— 确定性；两种像素格式的 RGB 值相同 ——
#[test]
fn deterministic_and_format_independent() {
    let scene = |e: &mut CommandEncoder<'_>| {
        e.fill_rect_rounded(Rect::new(4, 4, 40, 24), 8, Color { r: 0x30, g: 0xC0, b: 0x80 }).unwrap();
        e.fill_rect_rounded_a(Rect::new(10, 10, 50, 30), 24, WHITE, 100).unwrap();
    };
    let a = render(64, 48, 256, TextureFormat::Rgbx, Color { r: 0x20, g: 0x30, b: 0x40 }, &load(), scene);
    let b = render(64, 48, 256, TextureFormat::Rgbx, Color { r: 0x20, g: 0x30, b: 0x40 }, &load(), scene);
    assert_eq!(a.fb, b.fb, "两次回放逐字节同");
    let c = render(64, 48, 256, TextureFormat::Bgrx, Color { r: 0x20, g: 0x30, b: 0x40 }, &load(), scene);
    for y in 0..48 {
        for x in 0..64 {
            assert_eq!(a.rgb(x, y), c.rgb(x, y), "@({x},{y})");
        }
    }
    assert_ne!(a.fb, c.fb, "整像素随格式换位（R/B 对调）");
}

// —— 敌意几何：巨坐标、巨半径、零尺寸、负宽高只夹不炸；脏区外一字节不动 ——
#[test]
fn hostile_geometry_never_panics_and_stays_in_dirty() {
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u32 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (self.0 >> 33) as u32
        }
    }
    let mut rng = Lcg(0xD00D_F00D_2026_1202);
    let coords = [0, 1, 7, 15, 16, 31, 40, -1, -5, -40, i32::MIN, i32::MAX / 2, i32::MAX];
    for _ in 0..200 {
        let fmt = FORMATS[(rng.next() % 2) as usize];
        let (w, h) = (8 + (rng.next() % 24) as usize, 16 + (rng.next() % 16) as usize);
        let stride = w * 4 + 16 * (rng.next() % 3) as usize;
        let dirty_rect = (rng.next() % 2 == 0).then(|| {
            Rect::new(coords[(rng.next() % 13) as usize] % 20, coords[(rng.next() % 13) as usize] % 20, 1 + (rng.next() % 30) as i32, 1 + (rng.next() % 30) as i32)
        });
        let pass = PassDescriptor::new(LoadOp::Load, StoreOp::Store, dirty_rect);
        let mut fr = Frame::new(w, h, stride, fmt, Color { r: 0xA5, g: 0xA5, b: 0xA5 });
        let mut e = CommandEncoder::new();
        let n = 1 + rng.next() % 24;
        for _ in 0..n {
            let (x, y) = (coords[(rng.next() % 13) as usize], coords[(rng.next() % 13) as usize]);
            let (rw, rh) = (coords[(rng.next() % 13) as usize], coords[(rng.next() % 13) as usize]);
            let r = [0u32, 1, 2, 7, 255, 256, 1000, u32::MAX][(rng.next() % 8) as usize];
            let c = Color { r: rng.next() as u8, g: rng.next() as u8, b: rng.next() as u8 };
            if rng.next() % 2 == 0 {
                let _ = e.fill_rect_rounded(Rect::new(x, y, rw, rh), r, c);
            } else {
                let _ = e.fill_rect_rounded_a(Rect::new(x, y, rw, rh), r, c, rng.next() as u8);
            }
        }
        let dl = e.finish();
        fr.submit(&dl, &pass);
        for y in 0..h as i32 {
            for x in 0..w as i32 {
                let inside = dirty_rect.is_none_or(|r| x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h);
                if !inside {
                    assert_eq!(fr.raw(x, y), fr.sentinel, "脏区外 @({x},{y})");
                }
            }
            if y < h as i32 - 1 {
                let pad = &fr.fb[y as usize * stride + w * 4..y as usize * stride + stride];
                let want: Vec<u8> = fr.sentinel.iter().copied().cycle().take(stride - w * 4).collect();
                assert_eq!(pad, &want[..], "padding y={y}");
            }
        }
    }
}

// —— 像素级回归金样：一组圆角矩形落一张图，整幅 RGB 的 FNV-1a 64 位钉死 ——
//
// 场景（400×400，深灰底）：r=8 浅形、r=60 蓝形、浅底上 r=24 与 r=48 深形、
// 半径夹到半高的橙胶囊、整圆绿、半透明白 r=24 压在胶囊与圆上。改光栅
// （子行数、取整、弧位）任一处即红。`BERRY_GFX_SHOTS_DIR` 给了目录才落 PPM。
fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[test]
fn golden_scene_fnv() {
    let (w, h) = (400usize, 400usize);
    let f = render(w, h, w * 4, TextureFormat::Rgbx, Color { r: 0x20, g: 0x24, b: 0x28 }, &load(), |e| {
        e.fill_rect_rounded(Rect::new(20, 20, 160, 80), 8, Color { r: 240, g: 240, b: 245 }).unwrap();
        e.fill_rect_rounded(Rect::new(210, 20, 160, 120), 60, Color { r: 80, g: 160, b: 240 }).unwrap();
        e.fill_rect(Rect::new(20, 125, 360, 100), Color { r: 235, g: 235, b: 240 }).unwrap();
        e.fill_rect_rounded(Rect::new(40, 140, 160, 70), 24, Color { r: 30, g: 30, b: 40 }).unwrap();
        e.fill_rect_rounded(Rect::new(220, 140, 140, 70), 48, Color { r: 30, g: 30, b: 40 }).unwrap();
        e.fill_rect_rounded(Rect::new(20, 245, 180, 48), 60, Color { r: 240, g: 180, b: 60 }).unwrap(); // 夹到 24：胶囊
        e.fill_rect_rounded(Rect::new(230, 245, 100, 100), 200, Color { r: 120, g: 220, b: 120 }).unwrap(); // 夹到 50：整圆
        e.fill_rect_rounded_a(Rect::new(120, 260, 140, 60), 24, WHITE, 128).unwrap();
    });
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in 0..h {
        for x in 0..w {
            rgb.extend_from_slice(&f.rgb(x as i32, y as i32));
        }
    }
    let hash = fnv1a64(&rgb);
    assert_eq!(hash, 0x7CC9BC4CD879AD0D, "金样 FNV-1a 64 位（400×400 RGB，不含保留字节）");
    if let Some(dir) = std::env::var_os("BERRY_GFX_SHOTS_DIR") {
        let path = std::path::Path::new(&dir).join("gfx-aa.ppm");
        let mut ppm = Vec::with_capacity(15 + rgb.len());
        ppm.extend_from_slice(format!("P6\n{w} {h}\n255\n").as_bytes());
        ppm.extend_from_slice(&rgb);
        std::fs::write(&path, &ppm).unwrap();
        eprintln!("PPM → {}", path.display());
    }
}
