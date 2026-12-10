//! 相机快门环位图：纯计算件，不依赖本应用的其余部分（宿主测试按路径把本文件编进来：
//! `user/berry-ui/tests/shutter_aa.rs`——本应用是 musl 目标的独立小工作区，自身没有
//! 宿主测试面）。
//!
//! 白环 = 外环（半径 sz·60/168 到 sz/2）加中心圆点（半径 sz·36/168），底色取底带的颜色，
//! 与底带无缝、呈经典快门白环的观感。每个像素按 [`SHUTTER_SS`]×[`SHUTTER_SS`] 子采样的
//! 覆盖率把白压在底带色上：环沿是过渡色。原先按整数距离二值判定（在环里是白、不在是
//! 底色），圆周一圈是台阶——桌面文字与图标改造把图标都换成八位透明度之后，这一枚是
//! 现役页面上最后一处运行期程序化画的硬边像素面（收尾后的遗漏审计）。
//!
//! 位图恒不透明：底色就是它压着的那一块（按压暗框与底带）的颜色，所以不必带透明度、
//! 不必换合成路。

/// 底带色。
pub type Rgb = [u8; 3];

/// 子采样密度（每边八份 → 六十四级覆盖率）。
pub const SHUTTER_SS: u32 = 8;

/// 生成快门环位图。边长 `sz`；偶数边长位图圆心在半像素——两倍坐标轴系（2x−(sz−1)）
/// 保证四向精确对称，半径随边长等比缩放。`out.len()` 必须 ≥ `sz * sz`。
pub fn gen_shutter(band: Rgb, sz: u32, out: &mut [u32]) {
    let sz = i64::from(sz);
    let m = sz - 1;
    // 两倍坐标轴系里的三个半径，先乘上子采样密度 n：采样点的位置也记在 n 倍刻度上。
    let n = i64::from(SHUTTER_SS);
    let (ro, ri, dot) = (sz, sz * 60 * 2 / 168, sz * 36 * 2 / 168);
    let (ro2, ri2, dot2) = (ro * ro * n * n, ri * ri * n * n, dot * dot * n * n);
    let total = SHUTTER_SS * SHUTTER_SS;
    for y in 0..sz {
        for x in 0..sz {
            let (x0, y0) = (n * (2 * x - m - 1), n * (2 * y - m - 1));
            let mut hits = 0u32;
            for j in 0..n {
                for i in 0..n {
                    // 像素方格在两倍坐标轴系里占 [2x−m−1, 2x−m+1)；子采样点取每一等份的中点。
                    let (sx, sy) = (x0 + 2 * i + 1, y0 + 2 * j + 1);
                    let d = sx * sx + sy * sy;
                    hits += u32::from(d <= dot2 || (d <= ro2 && d > ri2));
                }
            }
            out[(y * sz + x) as usize] = over_band(band, hits, total);
        }
    }
}

/// 白按覆盖率 `hits / total` 压在底带色上，打包成不透明的 0xAARRGGBB。
fn over_band(band: Rgb, hits: u32, total: u32) -> u32 {
    let ch = |k: usize| u32::from(band[k]) + (u32::from(255 - band[k]) * hits) / total;
    0xFF00_0000 | (ch(0) << 16) | (ch(1) << 8) | ch(2)
}
