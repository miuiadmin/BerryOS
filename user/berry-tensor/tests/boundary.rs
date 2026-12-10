//! 对抗边界：形状 × 步长的溢出与两头（零形状、恰好装下、差一字节、多出尾巴）、行步长、
//! 整数累加的域极值、f16 解码的全域。期望值由测试自己用 i64 与二次幂 scale 算，
//! 不从被测核里读。

use berry_tensor::{
    dequant_q4_0, dequant_q8_0, dot_bf16, dot_f16, dot_f32, dot_q4_q8, dot_q8_q8, f16_to_f32, matvec_q4_q8, rmsnorm,
    Q4_0_BLOCK_BYTES, Q4_BIAS, Q8_0_BLOCK_BYTES,
};

/// 手构 Q4_0 块：量化值域 [-8, 7]，scale 是二次幂 2^k。
fn q4_block(q: &[i32; 32], scale_exp: i32) -> Vec<u8> {
    let mut b = vec![0u8, ((scale_exp + 15) as u8) << 2];
    for j in 0..16 {
        b.push(((q[2 * j] + Q4_BIAS) | ((q[2 * j + 1] + Q4_BIAS) << 4)) as u8);
    }
    b
}

/// 手构 Q8_0 块：量化值域 [-128, 127]。
fn q8_block(q: &[i32; 32], scale_exp: i32) -> Vec<u8> {
    let mut b = vec![0u8, ((scale_exp + 15) as u8) << 2];
    b.extend(q.iter().map(|&v| v as i8 as u8));
    b
}

/// 参考答案：逐块整数内积（i64）乘两个 scale（二次幂）——f64 累加；量级都在 f32 的精确域内，
/// 最后转 f32 仍逐位精确。
fn reference(qa: &[[i32; 32]], sa: &[i32], qb: &[[i32; 32]], sb: &[i32]) -> f32 {
    let mut total = 0f64;
    for k in 0..qa.len() {
        let mut dot: i64 = 0;
        for i in 0..32 {
            dot += qa[k][i] as i64 * qb[k][i] as i64;
        }
        total += dot as f64 * 2f64.powi(sa[k] + sb[k]);
    }
    total as f32
}

/// 跑 `f`，看它 panic 时消息里有没有 `label`（被接住的 panic 不往 stderr 刷）。
fn panics_with<T>(label: &str, f: impl FnOnce() -> T) -> bool {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f));
    std::panic::set_hook(prev);
    match result {
        Ok(_) => false,
        Err(payload) => {
            let text = match payload.downcast_ref::<String>() {
                Some(s) => s.clone(),
                None => payload.downcast_ref::<&str>().map(|s| (*s).to_string()).unwrap_or_default(),
            };
            // `assert_eq!` 的消息是「assertion `left == right` failed: <自定义消息>」——按包含比，与 should_panic 同一口径。
            text.contains(label)
        }
    }
}

#[test]
#[should_panic(expected = "Q4_0 段截断")]
fn a_block_count_that_overflows_the_q4_byte_count_is_reported_as_truncation() {
    let a = [0u8; Q4_0_BLOCK_BYTES];
    let b = [0u8; Q8_0_BLOCK_BYTES];
    let _ = dot_q4_q8(&a, &b, usize::MAX);
}

#[test]
#[should_panic(expected = "Q8_0 段截断")]
fn a_block_count_that_overflows_the_q8_byte_count_is_reported_as_truncation() {
    let a = [0u8; Q8_0_BLOCK_BYTES];
    let b = [0u8; Q8_0_BLOCK_BYTES];
    let _ = dot_q8_q8(&a, &b, usize::MAX);
}

#[test]
#[should_panic(expected = "Q4_0 权重段截断")]
fn a_row_count_that_overflows_the_weight_byte_count_is_reported_as_truncation() {
    let _ = matvec_q4_q8(&[], &[], usize::MAX, 1, &mut []);
}

#[test]
#[should_panic(expected = "Q4_0 权重段截断")]
fn a_block_count_that_overflows_the_row_stride_is_reported_as_truncation() {
    let _ = matvec_q4_q8(&[], &[], 1, usize::MAX, &mut []);
}

#[test]
#[should_panic(expected = "Q8_0 激活段截断")]
fn a_block_count_that_overflows_the_activation_byte_count_is_reported_as_truncation() {
    // 行数为 0：权重段的字节数是 0、不溢出；块数取到「乘 18 放得下、乘 34 放不下」的那一档。
    let blocks = usize::MAX / Q8_0_BLOCK_BYTES + 1;
    assert!(blocks.checked_mul(Q4_0_BLOCK_BYTES).is_some());
    let _ = matvec_q4_q8(&[], &[], 0, blocks, &mut []);
}

#[test]
fn zero_shapes_do_no_work() {
    assert_eq!(dot_q4_q8(&[], &[], 0), 0.0);
    assert_eq!(dot_q8_q8(&[], &[], 0), 0.0);
    let mut out = [7.0f32, 8.0, 9.0];
    matvec_q4_q8(&[], &[], 0, 0, &mut out);
    assert_eq!(out, [7.0, 8.0, 9.0], "零行：输出缓冲不动");
    let a = q4_block(&[3; 32], 0);
    let b = q8_block(&[2; 32], 0);
    matvec_q4_q8(&a, &b, 0, 1, &mut out);
    assert_eq!(out, [7.0, 8.0, 9.0], "零行、缓冲再长也不动");
    matvec_q4_q8(&[], &[], 2, 0, &mut out);
    assert_eq!(out, [0.0, 0.0, 9.0], "零块：每行是空点积 0");
}

#[test]
fn exact_fit_matches_the_reference_and_one_byte_short_is_loud_at_every_shape() {
    for blocks in 1..=5usize {
        let qa: Vec<[i32; 32]> = (0..blocks).map(|k| core::array::from_fn(|i| ((k * 7 + i * 3) % 16) as i32 - 8)).collect();
        let qb: Vec<[i32; 32]> = (0..blocks).map(|k| core::array::from_fn(|i| ((k * 5 + i) % 17) as i32 - 8)).collect();
        let sa: Vec<i32> = (0..blocks).map(|k| (k % 3) as i32 - 1).collect();
        let sb: Vec<i32> = (0..blocks).map(|k| (k % 2) as i32).collect();
        let a: Vec<u8> = (0..blocks).flat_map(|k| q4_block(&qa[k], sa[k])).collect();
        let b: Vec<u8> = (0..blocks).flat_map(|k| q8_block(&qb[k], sb[k])).collect();
        assert_eq!(a.len(), blocks * Q4_0_BLOCK_BYTES);
        assert_eq!(b.len(), blocks * Q8_0_BLOCK_BYTES);
        let want = reference(&qa, &sa, &qb, &sb);
        assert_eq!(dot_q4_q8(&a, &b, blocks), want, "{blocks} 块");
        // 多出来的尾巴不读：只认声明的形状。
        let mut a_long = a.clone();
        a_long.extend([0xffu8; 40]);
        let mut b_long = b.clone();
        b_long.extend([0xffu8; 40]);
        assert_eq!(dot_q4_q8(&a_long, &b_long, blocks), want, "{blocks} 块、带尾巴");
        let want_short = reference(&qa[..blocks - 1], &sa[..blocks - 1], &qb[..blocks - 1], &sb[..blocks - 1]);
        assert_eq!(dot_q4_q8(&a_long, &b_long, blocks - 1), want_short, "{blocks} 块、只认前 {} 块", blocks - 1);
        // 差一字节、多认一块：两头的截断都响，响的是被截的那一侧。
        assert!(panics_with("Q4_0 段截断", || dot_q4_q8(&a[..a.len() - 1], &b, blocks)), "{blocks} 块：a 差一字节");
        assert!(panics_with("Q8_0 段截断", || dot_q4_q8(&a, &b[..b.len() - 1], blocks)), "{blocks} 块：b 差一字节");
        assert!(panics_with("Q4_0 段截断", || dot_q4_q8(&a, &b, blocks + 1)), "{blocks} 块：多认一块");
        // Q8 × Q8 同一组形状。
        let a8: Vec<u8> = (0..blocks).flat_map(|k| q8_block(&qa[k], sa[k])).collect();
        assert_eq!(dot_q8_q8(&a8, &b, blocks), want, "{blocks} 块 Q8");
        assert!(panics_with("Q8_0 a 段截断", || dot_q8_q8(&a8[..a8.len() - 1], &b, blocks)), "{blocks} 块：Q8 a 差一字节");
        assert!(panics_with("Q8_0 b 段截断", || dot_q8_q8(&a8, &b[..b.len() - 1], blocks)), "{blocks} 块：Q8 b 差一字节");
    }
}

#[test]
fn the_row_stride_is_blocks_times_18_bytes() {
    // 3 行 × 2 块：每行 64 权重、各块自己的 scale；参考答案按 i64 算。
    let (rows, blocks) = (3usize, 2usize);
    let qb0 = core::array::from_fn::<i32, 32, _>(|i| ((i * 3 + 1) % 17) as i32 - 8);
    let qb1 = core::array::from_fn::<i32, 32, _>(|i| ((i * 7) % 13) as i32 - 6);
    let mut w = Vec::new();
    let mut want = [0f32; 3];
    for r in 0..rows {
        let q0 = core::array::from_fn::<i32, 32, _>(|i| ((r * 7 + i * 5) % 16) as i32 - 8);
        let q1 = core::array::from_fn::<i32, 32, _>(|i| ((r * 7 + 3 + i * 5) % 16) as i32 - 8);
        let sa = [r as i32 - 1, 1 - r as i32];
        w.extend(q4_block(&q0, sa[0]));
        w.extend(q4_block(&q1, sa[1]));
        want[r] = reference(&[q0, q1], &sa, &[qb0, qb1], &[1, 2]);
    }
    let x: Vec<u8> = [q8_block(&qb0, 1), q8_block(&qb1, 2)].concat();
    assert_eq!(w.len(), rows * blocks * Q4_0_BLOCK_BYTES);
    let mut out = [-1.0f32; 5];
    matvec_q4_q8(&w, &x, rows, blocks, &mut out);
    assert_eq!(&out[..rows], &want);
    assert_eq!(&out[rows..], &[-1.0, -1.0], "输出缓冲的后段不动");
    assert!(panics_with("输出缓冲不足", || matvec_q4_q8(&w, &x, rows, blocks, &mut [0f32; 2])));
    assert!(panics_with("Q4_0 权重段截断", || matvec_q4_q8(&w[..w.len() - 1], &x, rows, blocks, &mut out)));
    assert!(panics_with("Q8_0 激活段截断", || matvec_q4_q8(&w, &x[..x.len() - 1], rows, blocks, &mut out)));
    // 多认一行：权重段差一行，响。
    assert!(panics_with("Q4_0 权重段截断", || matvec_q4_q8(&w, &x, rows + 1, blocks, &mut out)));
}

#[test]
fn integer_accumulation_is_exact_at_the_extremes_of_both_domains() {
    // Q4 × Q8：每权至多 8 × 128，32 权 32768；四种极值组合都精确（scale 都是 1）。
    for qa in [-8i32, 7] {
        for qb in [-128i32, 127] {
            let a = q4_block(&[qa; 32], 0);
            let b = q8_block(&[qb; 32], 0);
            assert_eq!(dot_q4_q8(&a, &b, 1), (32 * qa * qb) as f32, "Q4 {qa} × Q8 {qb}");
        }
    }
    // Q8 × Q8：每权至多 128 × 128，32 权 524288。
    for qa in [-128i32, 127] {
        for qb in [-128i32, 127] {
            let a = q8_block(&[qa; 32], 0);
            let b = q8_block(&[qb; 32], 0);
            assert_eq!(dot_q8_q8(&a, &b, 1), (32 * qa * qb) as f32, "Q8 {qa} × Q8 {qb}");
        }
    }
    // 跨块：极值块连着 64 块（共 2048 权），f32 顺序累积在整数域内仍然精确。
    let blocks = 64;
    let a = q4_block(&[-8; 32], 0).repeat(blocks);
    let b = q8_block(&[-128; 32], 0).repeat(blocks);
    assert_eq!(dot_q4_q8(&a, &b, blocks), 32768.0 * blocks as f32, "2^15 × 64 = 2^21，f32 整数域内");
}

#[test]
fn dequant_writes_exactly_32_and_leaves_the_rest_alone() {
    let block = q4_block(&[7; 32], -1);
    let mut out = [-1.0f32; 40];
    dequant_q4_0(&block, &mut out);
    assert_eq!(&out[..32], &[3.5f32; 32]);
    assert_eq!(&out[32..], &[-1.0; 8], "输出缓冲的后段不动");
    let block8 = q8_block(&[-3; 32], 2);
    dequant_q8_0(&block8, &mut out);
    assert_eq!(&out[..32], &[-12.0f32; 32]);
    assert_eq!(&out[32..], &[-1.0; 8]);
    // 块比 18 字节长：只读头上一块。
    let mut long = block.clone();
    long.extend([0xffu8; 9]);
    let mut got = [0f32; 32];
    dequant_q4_0(&long, &mut got);
    assert_eq!(got, [3.5f32; 32]);
    // 块差一字节、输出缓冲差一格：都响。
    assert!(panics_with("Q4_0 块截断", || dequant_q4_0(&block[..Q4_0_BLOCK_BYTES - 1], &mut got)));
    assert!(panics_with("Q4_0 输出缓冲不足", || dequant_q4_0(&block, &mut got[..31])));
    assert!(panics_with("Q8_0 块截断", || dequant_q8_0(&block8[..Q8_0_BLOCK_BYTES - 1], &mut got)));
    assert!(panics_with("Q8_0 输出缓冲不足", || dequant_q8_0(&block8, &mut got[..31])));
}

/// f16 解码的算术参照：按定义算，不走位形搬移。
fn reference_f16(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0f32 } else { 1.0 };
    let exp = ((bits >> 10) & 0x1f) as i32;
    let frac = (bits & 0x3ff) as f32;
    match exp {
        0 => sign * frac * 2f32.powi(-24),
        31 if frac == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + frac / 1024.0) * 2f32.powi(exp - 15),
    }
}

#[test]
fn f16_decoding_matches_an_arithmetic_reference_on_all_65536_inputs() {
    let mut checked = 0;
    for bits in 0u32..=0xffff {
        let want = reference_f16(bits as u16);
        let got = f16_to_f32(bits as u8, (bits >> 8) as u8);
        if want.is_nan() {
            assert!(got.is_nan(), "{bits:04x}");
        } else {
            assert_eq!(got.to_bits(), want.to_bits(), "{bits:04x}：{got} 对 {want}");
        }
        checked += 1;
    }
    assert_eq!(checked, 65536);
    // 几个定点的位形：负零留住符号位；最大有限 65504；2^15 = 32768（指数字段 30）。
    assert_eq!(f16_to_f32(0x00, 0x80).to_bits(), 0x8000_0000);
    assert_eq!(f16_to_f32(0xff, 0x7b).to_bits(), 0x477f_e000);
    assert_eq!(f16_to_f32(0x00, 0x78).to_bits(), 0x4700_0000);
}

#[test]
fn f16_and_bf16_dot_products_check_their_shapes() {
    assert_eq!(dot_f16(&[0x00, 0x3c, 0x00, 0x40], &[0x00, 0x42, 0x00, 0xbc]), 1.0);
    assert_eq!(dot_f16(&[], &[]), 0.0);
    assert!(panics_with("dot_f16 非偶字节流", || dot_f16(&[0x00, 0x3c, 0x00], &[0x00, 0x42, 0x00])));
    assert!(panics_with("dot_f16 长度失配", || dot_f16(&[0x00, 0x3c], &[0x00, 0x42, 0x00, 0xbc])));
    assert!(panics_with("dot_bf16 非偶字节流", || dot_bf16(&[0x00], &[0x00])));
    assert!(panics_with("dot_bf16 长度失配", || dot_bf16(&[0x80, 0x3f], &[])));
    assert_eq!(dot_bf16(&[], &[]), 0.0);
    assert_eq!(dot_f32(&[1.0, 2.0], &[3.0, 4.0]), 11.0);
    assert!(panics_with("dot_f32 长度失配", || dot_f32(&[1.0], &[1.0, 2.0])));
}

#[test]
fn rmsnorm_holds_its_boundaries() {
    // 空向量：不 panic、不写。
    let mut out: [f32; 0] = [];
    rmsnorm(&[], &[], &mut out, 0.0);
    // 单元素、eps 为 0：rms = |x|，out = w × sign(x)。
    let mut o = [0f32; 1];
    rmsnorm(&[4.0], &[3.0], &mut o, 0.0);
    assert!((o[0] - 3.0).abs() < 1e-6, "{}", o[0]);
    rmsnorm(&[-4.0], &[3.0], &mut o, 0.0);
    assert!((o[0] + 3.0).abs() < 1e-6, "{}", o[0]);
    // 全零行、eps 为 0：不出 NaN，输出全是零。
    let mut z = [1f32; 3];
    rmsnorm(&[0.0, 0.0, 0.0], &[5.0, -2.0, 0.5], &mut z, 0.0);
    assert!(z.iter().all(|v| *v == 0.0 && !v.is_nan()), "{z:?}");
    // 大向量：2048 个 1、w 全 1、eps 0 → out 全 1（容差 1e-6）。
    let x = vec![1f32; 2048];
    let mut big = vec![0f32; 2048];
    rmsnorm(&x, &x, &mut big, 0.0);
    assert!(big.iter().all(|v| (v - 1.0).abs() < 1e-6));
    assert!(panics_with("rmsnorm x/w 长度失配", || rmsnorm(&[1.0], &[1.0, 2.0], &mut [0f32; 2], 1.0)));
    assert!(panics_with("rmsnorm x/out 长度失配", || rmsnorm(&[1.0], &[1.0], &mut [0f32; 2], 1.0)));
}
