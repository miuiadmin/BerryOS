//! 对抗边界：量化在 f32 全幅值域上的溢出与下溢、非有限分量的拒面、距离入口的形状两头。
//! 期望值按量化律的定义手算，或用 f64 拿 f32 输入的精确值另算，不从被测实现里读。

use berry_vqvec::{dot_asym, l2sq_asym, quantize_i8, VqError};

/// 2 的整数次幂，k 在 [-149, 127]——次正规域里也精确。
fn pow2(k: i32) -> f32 {
    if k >= -126 {
        f32::from_bits(((k + 127) as u32) << 23)
    } else {
        f32::from_bits(1u32 << (k + 149))
    }
}

/// f64 参照：round-half-away-from-zero((v / 最大分量) × 127)，比值拿 f32 输入的精确值算。
fn reference(v: &[f32], amax: f32) -> Vec<i32> {
    v.iter()
        .map(|x| {
            let t = (f64::from(*x) / f64::from(amax)) * 127.0;
            let r = (t.abs() + 0.5).floor();
            (if t < 0.0 { -r } else { r }) as i32
        })
        .collect()
}

#[test]
fn quantization_holds_across_the_whole_magnitude_range() {
    // 比值 [1, 1/4, -1/2, 0, -1, 3/4]：乘 127 是 [127, 31.75, -63.5, 0, -127, 95.25]，
    // 半点离零取整得 [127, 32, -64, 0, -127, 95]。
    let want = [127i8, 32, -64, 0, -127, 95];
    for k in -149..=127 {
        let amax = pow2(k);
        let v = [amax, amax * 0.25, -(amax * 0.5), 0.0, -amax, amax * 0.75];
        let mut q = [0i8; 6];
        let scale = quantize_i8(&v, &mut q);
        // 律：scale = 最大分量 / 127。它下溢成 0 的时候，这一份就是零向量。
        let defined = amax / 127.0;
        assert_eq!(scale, defined, "2^{k}");
        if defined == 0.0 {
            assert_eq!(q, [0i8; 6], "2^{k}：scale 为 0 就该量化全零");
        } else {
            assert_eq!(q, want, "2^{k}");
        }
    }
}

#[test]
fn quantization_matches_an_f64_reference_on_random_vectors_at_every_scale() {
    let mut state = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    for _ in 0..3000 {
        let k = (next() % 268) as i32 - 143; // 最大分量取 2^k，k 在 [-143, 124]：scale 不下溢的整段
        let amax = pow2(k);
        let mut v = [0f32; 8];
        for x in &mut v {
            *x = amax * ((next() % 2001) as f32 / 1000.0 - 1.0);
        }
        v[(next() % 8) as usize] = amax; // 最大分量恰是 amax
        let mut q = [0i8; 8];
        quantize_i8(&v, &mut q);
        let want = reference(&v, amax);
        for i in 0..8 {
            let t = (f64::from(v[i]) / f64::from(amax)) * 127.0;
            // 精确值离半点不到 1e-3 时，f32 的舍入落哪边都算对（误差上界约 1.5e-5）；其余必须逐个相同。
            let near_half = ((t - t.trunc()).abs() - 0.5).abs() < 1e-3;
            let diff = (i32::from(q[i]) - want[i]).abs();
            assert!(diff == 0 || (diff == 1 && near_half), "v={v:?} amax={amax} q={q:?} want={want:?}");
        }
    }
}

#[test]
fn the_extreme_components_map_to_plus_and_minus_127_at_every_scale() {
    for k in -149..=127 {
        let amax = pow2(k);
        let mut q = [0i8; 2];
        let scale = quantize_i8(&[amax, -amax], &mut q);
        if scale == 0.0 {
            assert_eq!(q, [0, 0], "2^{k}");
        } else {
            assert_eq!(q, [127, -127], "2^{k}：最大分量映射到 ±127，从不出现 -128");
        }
    }
}

#[test]
#[should_panic(expected = "非有限")]
fn a_nan_component_is_refused_loudly() {
    let _ = quantize_i8(&[1.0, f32::NAN], &mut [0i8; 2]);
}

#[test]
#[should_panic(expected = "非有限")]
fn an_infinite_component_is_refused_loudly() {
    let _ = quantize_i8(&[f32::NEG_INFINITY], &mut [0i8; 1]);
}

#[test]
fn zero_vectors_and_empty_vectors_are_well_behaved() {
    let mut q = [9i8; 3];
    assert_eq!(quantize_i8(&[0.0, -0.0, 0.0], &mut q), 0.0);
    assert_eq!(q, [0, 0, 0], "零向量把输出槽清干净，不留调用方的旧值");
    let mut none: [i8; 0] = [];
    assert_eq!(quantize_i8(&[], &mut none), 0.0);
    // 最大分量是负数时 scale 仍是正的；2/4 × 127 = 63.5 → 64。
    let mut q = [0i8; 2];
    let s = quantize_i8(&[-4.0, 2.0], &mut q);
    assert_eq!(q, [-127, 64]);
    assert_eq!(s, 4.0 / 127.0);
}

#[test]
fn distance_entry_points_check_their_shapes() {
    assert_eq!(dot_asym(&[], &[], 0.0), Ok(0.0));
    assert_eq!(l2sq_asym(&[], &[], 1.0), Ok(0.0));
    // 长度失配先于坏 scale。
    assert_eq!(dot_asym(&[1.0], &[], f32::NAN), Err(VqError::LenMismatch));
    assert_eq!(l2sq_asym(&[], &[1], -1.0), Err(VqError::LenMismatch));
    // scale 为 -0 当零；量化值 -128 照算。
    assert_eq!(dot_asym(&[3.0], &[-128], -0.0), Ok(0.0));
    assert_eq!(dot_asym(&[2.0], &[-128], 0.5), Ok(-128.0));
    assert_eq!(l2sq_asym(&[2.0], &[-128], 0.5), Ok(4356.0)); // 2 − (−64) = 66，平方 4356
    // 坏 scale：负、NaN、正负无穷。
    for bad in [-1.0f32, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(dot_asym(&[1.0], &[1], bad), Err(VqError::BadScale));
        assert_eq!(l2sq_asym(&[1.0], &[1], bad), Err(VqError::BadScale));
    }
}
