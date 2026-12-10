//! 相机快门环的抗锯齿。收尾后的遗漏审计查出它是现役页面上最后一处运行期程序化画的
//! 硬边像素面：白环按整数距离二值判定，圆周一圈是台阶。相机应用是 musl 目标的独立小
//! 工作区、没有宿主测试面，这里把它的 `shutter.rs` 按路径编进来，钉五件事——环沿有
//! 过渡色、位图恒不透明、四向精确对称、过渡色只贴着三条圆周、覆盖率之和对得上解析面积；
//! 负样本是旧的二值画法（同一份断言下一枚过渡色也没有）。

#[path = "../../bins/camera/src/shutter.rs"]
mod shutter;

/// 大档与紧凑档的快门边长（相机应用的两个档位）。
const SIZES: [u32; 2] = [168, 72];
/// 相机 HUD 暗档的底带色。
const BAND: shutter::Rgb = [0x1C, 0x1C, 0x1E];

fn shutter_pixels(sz: u32) -> Vec<u32> {
    let mut v = vec![0u32; (sz * sz) as usize];
    shutter::gen_shutter(BAND, sz, &mut v);
    v
}

/// 旧的二值画法（整数距离判定：在环里是白、不在是底色）——负样本与面积的参照。
fn hard_pixels(sz: u32) -> Vec<bool> {
    let sz = sz as i64;
    let m = sz - 1;
    let (ro, ri, dot) = (sz, sz * 60 * 2 / 168, sz * 36 * 2 / 168);
    let mut v = Vec::with_capacity((sz * sz) as usize);
    for y in 0..sz {
        for x in 0..sz {
            let (dx, dy) = (2 * x - m, 2 * y - m);
            let d = dx * dx + dy * dy;
            v.push(d <= dot * dot || (d <= ro * ro && d > ri * ri));
        }
    }
    v
}

fn rgb(p: u32) -> (u32, u32, u32) {
    ((p >> 16) & 0xFF, (p >> 8) & 0xFF, p & 0xFF)
}

fn packed(c: (u32, u32, u32)) -> u32 {
    (c.0 << 16) | (c.1 << 8) | c.2
}

fn is_white(p: u32) -> bool {
    rgb(p) == (0xFF, 0xFF, 0xFF)
}

fn is_band(p: u32) -> bool {
    rgb(p) == (u32::from(BAND[0]), u32::from(BAND[1]), u32::from(BAND[2]))
}

/// 过渡色 = 既不是纯白也不是纯底带色的像素。
fn transitional(p: u32) -> bool {
    !is_white(p) && !is_band(p)
}

/// 一个像素里白的份额（0 到 64），取红通道折算。
fn whiteness(p: u32) -> f64 {
    (f64::from(rgb(p).0) - f64::from(BAND[0])) / f64::from(255 - BAND[0])
}

/// 解析面积：外环（sz/2² − (sz·60/168)²）加中心圆点 (sz·36/168)²，乘 π。
fn analytic_area(sz: u32) -> f64 {
    let f = f64::from(sz);
    let (ro, ri, dot) = (f / 2.0, f * 60.0 / 168.0, f * 36.0 / 168.0);
    std::f64::consts::PI * (ro * ro - ri * ri + dot * dot)
}

#[test]
fn ring_edges_carry_transitional_colors() {
    for sz in SIZES {
        let v = shutter_pixels(sz);
        let n = v.iter().filter(|&&p| transitional(p)).count();
        // 三条圆周的周长之和的两倍以内、一半以上：过渡色只可能出现在圆周两侧的一圈像素上。
        let perimeter = std::f64::consts::PI * (f64::from(sz) + 2.0 * f64::from(sz) * 60.0 / 168.0 + 2.0 * f64::from(sz) * 36.0 / 168.0);
        let n = n as f64;
        assert!(n >= perimeter * 0.6 && n <= perimeter * 2.0, "sz {sz}: {n} transitional pixels, perimeter {perimeter:.0}");
        // 过渡色不止深浅两三级：八位混合在圆周上要铺开成一串。
        let mut kinds: Vec<u32> = v.iter().copied().filter(|&p| transitional(p)).collect();
        kinds.sort_unstable();
        kinds.dedup();
        assert!(kinds.len() >= 32, "sz {sz}: only {} distinct transitional colors", kinds.len());
    }
}

#[test]
fn bitmap_is_opaque_and_four_fold_symmetric() {
    for sz in SIZES {
        let v = shutter_pixels(sz);
        for (k, &p) in v.iter().enumerate() {
            assert_eq!(p >> 24, 0xFF, "sz {sz}: pixel {k} is not opaque");
        }
        for y in 0..sz {
            for x in 0..sz {
                let p = v[(y * sz + x) as usize];
                assert_eq!(p, v[(x * sz + y) as usize], "sz {sz}: not symmetric across the diagonal at ({x},{y})");
                assert_eq!(p, v[(y * sz + (sz - 1 - x)) as usize], "sz {sz}: not symmetric across the vertical axis at ({x},{y})");
                assert_eq!(p, v[((sz - 1 - y) * sz + x) as usize], "sz {sz}: not symmetric across the horizontal axis at ({x},{y})");
            }
        }
        // 中心圆点、环带、四角：纯白、纯白、纯底带色。
        let at = |x: u32, y: u32| v[(y * sz + x) as usize];
        let c = sz / 2;
        assert!(is_white(at(c, c)) && is_white(at(c - 1, c - 1)), "sz {sz}: the centre dot must be white");
        assert!(is_white(at(c + sz * 72 / 168, c)), "sz {sz}: the ring band must be white");
        assert!(is_band(at(0, 0)) && is_band(at(sz - 1, sz - 1)), "sz {sz}: the corners must be the band color");
        assert!(is_band(at(c, c + sz * 48 / 168)), "sz {sz}: between the dot and the ring must be the band color");
    }
}

#[test]
fn transitional_pixels_hug_the_three_circles() {
    for sz in SIZES {
        let v = shutter_pixels(sz);
        let (m, ro, ri, dot) = (f64::from(sz - 1), f64::from(sz), f64::from(sz) * 60.0 * 2.0 / 168.0, f64::from(sz) * 36.0 * 2.0 / 168.0);
        for (k, &p) in v.iter().enumerate() {
            if !transitional(p) {
                continue;
            }
            let (x, y) = ((k % sz as usize) as f64, (k / sz as usize) as f64);
            // 像素中心的半径（两倍坐标轴系里）；一个像素的方格在这套轴系里边长是 2。
            let d = ((2.0 * x - m).powi(2) + (2.0 * y - m).powi(2)).sqrt();
            let nearest = [dot, ri, ro].iter().map(|b| (d - b).abs()).fold(f64::MAX, f64::min);
            assert!(nearest <= 2.0, "sz {sz}: a transitional pixel at ({x},{y}) is {nearest:.2} away from every circle (pixel size is 2)");
        }
    }
}

#[test]
fn coverage_sum_matches_the_analytic_area() {
    for sz in SIZES {
        let v = shutter_pixels(sz);
        let sum: f64 = v.iter().map(|&p| whiteness(p)).sum();
        let want = analytic_area(sz);
        let rel = (sum - want).abs() / want;
        assert!(rel < 0.01, "sz {sz}: coverage sums to {sum:.1}, analytic area {want:.1} (相对差 {rel:.4})");
        // 与旧的二值画法比：形状没变——白像素数与覆盖率之和只差圆周量级。
        let hard: f64 = hard_pixels(sz).iter().map(|&w| f64::from(u32::from(w))).sum();
        assert!((hard - sum).abs() < f64::from(sz) * 8.0, "sz {sz}: hard edge {hard:.0} vs antialiased {sum:.0}");
    }
}

#[test]
fn old_hard_edge_painting_has_no_transitional_pixels() {
    for sz in SIZES {
        let v: Vec<u32> = hard_pixels(sz)
            .iter()
            .map(|&w| if w { 0xFF00_0000 | 0xFF_FFFF } else { 0xFF00_0000 | packed((u32::from(BAND[0]), u32::from(BAND[1]), u32::from(BAND[2]))) })
            .collect();
        assert_eq!(v.iter().filter(|&&p| transitional(p)).count(), 0, "the reference must be the hard-edged painting");
        // 同一份「环沿有过渡色」的断言，拿旧画法来量就不成立——这条测试量得见差别。
        let perimeter = std::f64::consts::PI * (f64::from(sz) + 2.0 * f64::from(sz) * 60.0 / 168.0 + 2.0 * f64::from(sz) * 36.0 / 168.0);
        assert!((v.iter().filter(|&&p| transitional(p)).count() as f64) < perimeter * 0.6);
    }
}
