//! berry-crypto 对抗边界 host 测试（2026-12-07 P0 急单：截断 / 畸形编码 /
//! 常量时间比较 / 密钥边界）。
//!
//! `src/` 内联测试 + RFC 8032 与 Wycheproof 两道向量门钉的是「按规范走的行为 +
//! 已知坏输入族」。本文件只走公开 API，补**穷举与属性**这一层，期望值独立写：
//!
//! - **截断**：`.sig` 信封每种形状的每一个前缀长度都必须被拒（拒因只随长度
//!   分两档）；尾随字节同理；最小信封的每一个单 bit 翻转只有单一解释——要么
//!   拒，要么收下后重发射逐字节等于翻转后的输入（canonical 形封闭）。
//! - **畸形编码**：lineage 每一位的 256 个字节值、`chain_len` 与 `flags` 的
//!   256 个值逐点对表；非规范公钥 / R 编码（y ≥ p、x = 0 带符号位）逐值拒。
//! - **常量时间比较**：`Fe::ct_eq` / `ct_select` / `is_zero` 在 mod p 等价表示
//!   （x、x + p、p 与 0）上给出同一答案；`sc_muladd` 的尾进位传播是否常时
//!   不是功能测试钉得住的面——证据在码面（循环上界是常量）加本文件的等价
//!   对拍（定长版与「约减 a·b+c」逐点相等）。
//! - **密钥边界**：256 个单 bit 种子各自出键、签名、验签，公钥两两不同；
//!   S 的 L 沿逐字节扰动；贴顶的标量入 `sc_muladd` 不丢位、结果恒规范。
//!
//! 大整数 oracle 用与被测物不同形的写法（u32 limb 学乘、u128 逐 limb 累加），
//! L 用独立字面量（RFC 8032 Table 1 的十进制值翻成小端字节）。

use berry_crypto::{
    envelope::{
        envelope_len, ChainNode, SigEnvelopeV1, SigErr, CHAIN_NODES_MAX, ENVELOPE_MAX,
        ENVELOPE_MIN, LINEAGE_MAX, PK_LEN, SIG_LEN,
    },
    fe::Fe,
    ge::Ge,
    public_key, sign, verify,
    sc::{sc_is_less_l, sc_muladd, sc_reduce, L_BYTES},
    sha512::{digest, digest256, Sha512, DIGEST_LEN},
};

// ---- 独立常量 ----

/// L = 2^252 + 27742317777372353535851937790883648493（RFC 8032 Table 1）。
const L_LE: [u8; 32] = [
    0xed, 0xd3, 0xf5, 0x5c, 0x1a, 0x63, 0x12, 0x58, 0xd6, 0x9c, 0xf7, 0xa2, 0xde, 0xf9, 0xde,
    0x14, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x10,
];
/// p = 2^255 − 19 的小端字节（非规范编码的下界）。
const P_LE: [u8; 32] = [
    0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0x7f,
];

// ---- 定种随机源（splitmix64）----

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 32 字节随机数，顶字节按需压到 < 2^k。
    fn bytes32(&mut self, top_mask: u8) -> [u8; 32] {
        let mut b = [0u8; 32];
        for x in b.iter_mut() {
            *x = self.next() as u8;
        }
        b[31] &= top_mask;
        b
    }

    /// 均匀落在 `[0, L)`：重采样到小于 L 为止（被测的 `sc_is_less_l` 不参与判据）。
    fn below_l(&mut self) -> [u8; 32] {
        loop {
            let b = self.bytes32(0x0f);
            if lt_l(&b) {
                return b;
            }
        }
    }
}

// ---- 独立小工具（256 bit 小端字节数组）----

fn le_bytes(x: u64) -> [u8; 32] {
    let mut b = [0u8; 32];
    b[..8].copy_from_slice(&x.to_le_bytes());
    b
}

fn add1(x: &[u8; 32]) -> [u8; 32] {
    let mut r = *x;
    let mut carry = 1u16;
    for b in r.iter_mut() {
        let t = *b as u16 + carry;
        *b = t as u8;
        carry = t >> 8;
    }
    r
}

/// x < L（把两串翻成大端后按字典序比——与被测的「自顶向下」同义、异形）。
fn lt_l(x: &[u8; 32]) -> bool {
    let big = |b: &[u8; 32]| -> Vec<u8> { b.iter().rev().copied().collect() };
    big(x) < big(&L_LE)
}

fn limb(b: &[u8], i: usize) -> u64 {
    u32::from_le_bytes(b[4 * i..4 * i + 4].try_into().unwrap()) as u64
}

/// 独立大整数乘加：256×256 → 512 bit（u32 limb 学乘，逐行进位）再加 256 bit。
fn mul_add_512(a: &[u8; 32], b: &[u8; 32], c: &[u8; 32]) -> [u8; 64] {
    let mut p = [0u32; 16];
    for i in 0..8 {
        let mut carry = 0u64;
        for j in 0..8 {
            let t = limb(a, i) * limb(b, j) + p[i + j] as u64 + carry;
            p[i + j] = t as u32;
            carry = t >> 32;
        }
        p[i + 8] = carry as u32;
    }
    let mut carry = 0u64;
    for i in 0..8 {
        let t = p[i] as u64 + limb(c, i) + carry;
        p[i] = t as u32;
        carry = t >> 32;
    }
    for i in 8..16 {
        let t = p[i] as u64 + carry;
        p[i] = t as u32;
        carry = t >> 32;
    }
    assert_eq!(carry, 0, "a·b+c < 2^512");
    let mut out = [0u8; 64];
    for (i, w) in p.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

/// k·L + r 的 64 字节小端（u128 逐 u64 limb 累加；L 与 r 各 4 个 u64 limb）。
fn k_times_l_plus_r(k: u64, r: &[u8; 32]) -> [u8; 64] {
    let w64 = |b: &[u8], i: usize| u64::from_le_bytes(b[8 * i..8 * i + 8].try_into().unwrap());
    let mut acc = [0u64; 9];
    let mut carry = 0u128;
    for i in 0..4 {
        let t = k as u128 * w64(&L_LE, i) as u128 + carry;
        acc[i] = t as u64;
        carry = t >> 64;
    }
    acc[4] = carry as u64;
    let mut carry = 0u128;
    for i in 0..5 {
        let t = acc[i] as u128 + if i < 4 { w64(r, i) as u128 } else { 0 } + carry;
        acc[i] = t as u64;
        carry = t >> 64;
    }
    assert_eq!(carry, 0);
    let mut out = [0u8; 64];
    for i in 0..8 {
        out[8 * i..8 * i + 8].copy_from_slice(&acc[i].to_le_bytes());
    }
    out
}

// ─── 1. 标量域：S < L 的逐字节扰动、约减、乘加 ───

#[test]
fn scalar_order_constant_pinned_independently() {
    assert_eq!(L_BYTES, L_LE, "crate 的 L 与 RFC 8032 Table 1 字面量不符");
}

#[test]
fn less_than_l_byte_perturbation_table() {
    // 低 16 个非零字节（0x14 在第 15 字节）：各加 1 即大于 L、各减 1 即小于 L（无进借位）。
    for i in 0..16 {
        let mut up = L_LE;
        up[i] += 1;
        assert!(!sc_is_less_l(&up), "byte {i} + 1");
        let mut down = L_LE;
        down[i] -= 1;
        assert!(sc_is_less_l(&down), "byte {i} − 1");
    }
    // 顶字节 0x10：减 1 后无论低字节多大都小于 L；加 1 后无论多小都不小于。
    let mut top_down = [0xffu8; 32];
    top_down[31] = 0x0f;
    assert!(sc_is_less_l(&top_down));
    let mut top_up = [0u8; 32];
    top_up[31] = 0x11;
    assert!(!sc_is_less_l(&top_up));
    // 中段 15 个零字节（第 16 到 30 字节）：置 1 即大于 L（顶字节不动）。
    for i in 16..31 {
        let mut mid = L_LE;
        mid[i] = 1;
        assert!(!sc_is_less_l(&mid), "byte {i} = 1");
    }
    assert!(!sc_is_less_l(&L_LE), "L 不小于自身");
    assert!(sc_is_less_l(&[0u8; 32]));
    // L−1 与 L 各翻一个 bit 的全部 64 种：与独立判据一致。
    let l_minus_1 = {
        let mut x = L_LE;
        x[0] -= 1;
        x
    };
    for base in [l_minus_1, L_LE] {
        for bit in 0..256 {
            let mut x = base;
            x[bit / 8] ^= 1 << (bit % 8);
            assert_eq!(sc_is_less_l(&x), lt_l(&x), "base {base:?} bit {bit}");
        }
    }
}

#[test]
fn reduce_of_k_l_plus_r_is_r() {
    // k·L + r ≡ r：约减器把整段 L 的倍数吃干净——k 跨 1 到 u64::MAX。
    let ks = [1u64, 2, 3, 7, 255, 256, 65_535, 1 << 32, (1 << 32) + 1, 1 << 48, u64::MAX];
    let mut r = Rng(0xC0FFEE);
    let mut rs: Vec<[u8; 32]> = vec![
        [0u8; 32],
        le_bytes(1),
        {
            let mut x = L_LE;
            x[0] -= 1;
            x
        },
    ];
    for _ in 0..24 {
        rs.push(r.below_l());
    }
    for k in ks {
        for x in &rs {
            let got = sc_reduce(&k_times_l_plus_r(k, x));
            assert_eq!(got, *x, "k = {k}");
            assert!(lt_l(&got), "结果必须规范");
        }
    }
    // x < L 的 512 bit 输入约减后是自身；x + L 与 x 同余。
    for _ in 0..256 {
        let x = r.below_l();
        let mut wide = [0u8; 64];
        wide[..32].copy_from_slice(&x);
        assert_eq!(sc_reduce(&wide), x);
        assert_eq!(sc_reduce(&k_times_l_plus_r(1, &x)), sc_reduce(&wide));
    }
    assert_eq!(sc_reduce(&[0u8; 64]), [0u8; 32]);
}

#[test]
fn muladd_equals_reduce_of_product_on_extreme_operands() {
    // 13 个边沿操作数全叉积 + 随机：sc_muladd(a,b,c) ≡ sc_reduce(a·b+c)，
    // 其中 a·b+c 由本文件的 u32 limb 乘法独立算出。
    let mut l_minus_1 = L_LE;
    l_minus_1[0] -= 1;
    let mut clamped_max = [0xffu8; 32];
    clamped_max[0] = 0xf8;
    clamped_max[31] = 0x7f;
    let ops: [[u8; 32]; 13] = [
        [0u8; 32],
        le_bytes(1),
        le_bytes(2),
        le_bytes(1 << 63),
        le_bytes(1) /* 占位，下面覆盖为 2^254 */,
        l_minus_1,
        L_LE,
        add1(&L_LE),
        clamped_max,          // clamp 后的最大秘密标量 2^255 − 8
        [0xffu8; 32],         // clamp 前的全 1
        [0x00, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x40], // clamp 后的最小 2^254
        {
            let mut b = [0u8; 32];
            b[15] = 1; // 2^120
            b
        },
        [0xeeu8; 32],
    ];
    let mut ops = ops;
    ops[4][31] = 0x40; // 2^254
    let mut r = Rng(0x5EED);
    let mut n = 0usize;
    for a in ops {
        for b in ops {
            for c in ops {
                let want = sc_reduce(&mul_add_512(&a, &b, &c));
                let got = sc_muladd(&a, &b, &c);
                assert_eq!(got, want, "a {a:?} b {b:?} c {c:?}");
                assert!(lt_l(&got), "结果必须规范");
                n += 1;
            }
        }
    }
    for _ in 0..512 {
        let (a, b, c) = (r.bytes32(0xff), r.bytes32(0x7f), r.bytes32(0x1f));
        let want = sc_reduce(&mul_add_512(&a, &b, &c));
        let got = sc_muladd(&a, &b, &c);
        assert_eq!(got, want);
        assert!(lt_l(&got));
        n += 1;
    }
    // 手算钉：L ≡ 0，故 (L−1)·2 + 2 ≡ 0、L·1 ≡ 0、2·(L−1) + 1 ≡ L−1。
    assert_eq!(sc_muladd(&l_minus_1, &le_bytes(2), &le_bytes(2)), [0u8; 32]);
    assert_eq!(sc_muladd(&L_LE, &le_bytes(1), &[0u8; 32]), [0u8; 32]);
    assert_eq!(sc_muladd(&le_bytes(2), &l_minus_1, &le_bytes(1)), l_minus_1);
    assert!(n > 2_000, "对拍数 {n}");
}

// ─── 2. 常量时间比较助手：mod p 等价表示上同一答案 ───

#[test]
fn fe_constant_time_helpers_agree_across_equivalent_representations() {
    let mut r = Rng(0xFEED);
    // p ≡ 0：p 的字节表示判零、与 ZERO 相等。
    let p = Fe::from_bytes(&P_LE);
    assert_eq!(p.ct_eq(&Fe::ZERO), 1);
    assert_eq!(p.is_zero(), 1);
    // x + p ≡ x（加法折 2^255 ≡ 19）；x·1 ≡ x；x − x ≡ 0。
    for _ in 0..512 {
        let xb = r.bytes32(0x7f);
        let x = Fe::from_bytes(&xb);
        assert_eq!(x.add(&p).ct_eq(&x), 1, "x + p");
        let canon = x.to_bytes();
        assert_eq!(x.mul(&Fe::ONE).to_bytes(), canon, "x·1 规范形不变");
        assert_eq!(x.sub(&x).is_zero(), 1, "x − x");
        assert_eq!(x.neg().neg().ct_eq(&x), 1, "双重取负");
        // ct_eq 只出 0 / 1；不同的 x 几乎必不等（这里任取两个）。
        let y = Fe::from_bytes(&r.bytes32(0x7f));
        let e = x.ct_eq(&y);
        assert!(e <= 1);
        assert_eq!(e == 1, x.to_bytes() == y.to_bytes());
        // ct_select：位 0 取 b、位 1 取 a；位的其他取值只看最低位。
        let s0 = Fe::ct_select(0, &x, &y);
        let s1 = Fe::ct_select(1, &y, &x);
        assert_eq!(s0.ct_eq(&y), 1);
        assert_eq!(s1.ct_eq(&y), 1);
        assert_eq!(Fe::ct_select(2, &x, &y).ct_eq(&y), 1, "bit = 2 当 0");
        assert_eq!(Fe::ct_select(3, &x, &y).ct_eq(&x), 1, "bit = 3 当 1");
    }
}

// ─── 3. 点解压缩的边界编码 ───

#[test]
fn decompress_rejects_non_canonical_and_signed_zero_encodings() {
    // y ∈ [p, 2^255 − 1] 共 19 个非规范编码：逐值拒。
    for k in 0..19u32 {
        let mut e = P_LE;
        let mut carry = k as u16;
        for b in e.iter_mut() {
            let t = *b as u16 + carry;
            *b = t as u8;
            carry = t >> 8;
        }
        assert_eq!(carry, 0, "p + 18 仍在 2^255 内");
        assert!(Ge::decompress(&e).is_none(), "y = p + {k}");
    }
    // y = 0：x² = u/v = −1 是平方（p ≡ 1 mod 4）——(i, 0) 与 (−i, 0) 是 4 阶
    // 曲线点，解压缩照收（低阶拒收同样在 verify 的子群检查）；符号位定 x 的负性。
    let i_pos = Ge::decompress(&[0u8; 32]).expect("y = 0 是曲线点");
    let mut y0_neg = [0u8; 32];
    y0_neg[31] = 0x80;
    let i_neg = Ge::decompress(&y0_neg).expect("y = 0、sign = 1");
    let (pos, neg) = (i_pos.compress(), i_neg.compress());
    assert_eq!(pos[31] & 0x80, 0);
    assert_eq!(neg[31] & 0x80, 0x80);
    for p4 in [i_pos, i_neg] {
        assert!(p4.double().double().eq_point(&Ge::IDENTITY), "4 阶");
        assert!(!p4.double().eq_point(&Ge::IDENTITY), "不是 2 阶");
    }
    // y = 1：x = 0 只有 sign = 0 一解（单位元）；sign = 1 是「−0」，拒。
    let mut one = [0u8; 32];
    one[0] = 1;
    let ident = Ge::decompress(&one).expect("单位元编码合法（低阶拒收在 verify 的子群检查）");
    assert!(ident.eq_point(&Ge::IDENTITY));
    let mut neg_zero = one;
    neg_zero[31] = 0x80;
    assert!(Ge::decompress(&neg_zero).is_none(), "x = 0 ∧ sign = 1");
    // y = p − 1：x = 0、sign = 0 是 2 阶点 (0, −1)；sign = 1 拒。
    let mut m1 = P_LE;
    m1[0] -= 1;
    let two_torsion = Ge::decompress(&m1).expect("(0, −1) 是曲线点");
    assert!(two_torsion.add(&two_torsion).eq_point(&Ge::IDENTITY));
    let mut m1s = m1;
    m1s[31] = 0x80;
    assert!(Ge::decompress(&m1s).is_none());
}

// ─── 4. 密钥边界 ───

#[test]
fn every_single_bit_seed_gives_a_distinct_working_key() {
    let msg = b"berry-crypto adversarial key boundary probe";
    let mut keys: Vec<[u8; 32]> = Vec::new();
    let mut seeds: Vec<[u8; 32]> = vec![[0u8; 32], [0xffu8; 32]];
    for bit in 0..256 {
        let mut s = [0u8; 32];
        s[bit / 8] = 1 << (bit % 8);
        seeds.push(s);
    }
    for sk in &seeds {
        let pk = public_key(sk);
        let sig = sign(sk, msg);
        assert!(lt_l(&sig[32..].try_into().unwrap()), "S < L");
        assert!(verify(&pk, &sig, msg), "seed {sk:?}");
        assert!(!verify(&pk, &sig, b""), "换消息必拒");
        for k in &keys {
            assert_ne!(pk, *k, "两个种子撞了同一个公钥");
        }
        keys.push(pk);
    }
    assert_eq!(keys.len(), 258);
}

#[test]
fn verify_rejects_boundary_public_keys_and_signature_scalars() {
    let sk = [0x42u8; 32];
    let pk = public_key(&sk);
    let msg = b"boundary";
    let sig = sign(&sk, msg);
    assert!(verify(&pk, &sig, msg));
    // 公钥边界：单位元、2 阶点、非规范 y（p 与 2^255 − 1）、x = 0 带符号位、y = 0。
    let mut one = [0u8; 32];
    one[0] = 1;
    let mut m1 = P_LE;
    m1[0] -= 1;
    let all_ones = [0xffu8; 32];
    let mut neg_zero = one;
    neg_zero[31] = 0x80;
    for (name, bad) in [
        ("单位元", one),
        ("2 阶点", m1),
        ("y = p", P_LE),
        ("y = 2^255 − 1", all_ones),
        ("x = 0 ∧ sign", neg_zero),
        ("4 阶点 (i, 0)", [0u8; 32]),
    ] {
        assert!(!verify(&bad, &sig, msg), "{name} 公钥");
    }
    // S 段边界：0、L、L + 真值、2^256 − 1；R 段换成单位元编码。
    let mut l_minus_1 = L_LE;
    l_minus_1[0] -= 1;
    for (name, s) in [
        ("S = 0", [0u8; 32]),
        ("S = L", L_LE),
        ("S = 2^256 − 1", [0xffu8; 32]),
        ("S = L − 1", l_minus_1),
    ] {
        let mut bad = sig;
        bad[32..].copy_from_slice(&s);
        assert!(!verify(&pk, &bad, msg), "{name}");
    }
    let mut shifted = sig;
    shifted[32..].copy_from_slice(&sig[32..]);
    // S + L（S < L，不进位）：非规范可延展形，拒。
    let mut carry = 0u16;
    for i in 32..64 {
        let t = sig[i] as u16 + L_LE[i - 32] as u16 + carry;
        shifted[i] = t as u8;
        carry = t >> 8;
    }
    assert_eq!(carry, 0);
    assert!(!verify(&pk, &shifted, msg), "S + L");
    let mut ident_r = sig;
    ident_r[..32].copy_from_slice(&one);
    assert!(!verify(&pk, &ident_r, msg), "R = 单位元");
}

// ─── 5. SHA-512 分片吸收与块边界的填充 ───

#[test]
fn sha512_streaming_is_split_independent_across_block_boundaries() {
    let lens = [0usize, 1, 55, 56, 111, 112, 113, 119, 120, 127, 128, 129, 191, 192, 255, 256, 257, 384];
    for len in lens {
        let msg: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
        let whole = digest(&msg);
        let whole256 = digest256(&msg);
        assert_ne!(whole[..32], whole256, "SHA-512/256 不是前 32B 截断");
        for i in 0..=len {
            // 二分。
            let mut h = Sha512::new();
            h.update(&msg[..i]);
            h.update(&msg[i..]);
            let mut out = [0u8; DIGEST_LEN];
            h.finalize(&mut out);
            assert_eq!(out, whole, "len {len} split {i}");
            // 二分夹空片。
            let mut h = Sha512::new();
            h.update(&[]);
            h.update(&msg[..i]);
            h.update(&[]);
            h.update(&msg[i..]);
            h.update(&[]);
            let mut out = [0u8; DIGEST_LEN];
            h.finalize(&mut out);
            assert_eq!(out, whole, "len {len} split {i} 空片");
            // 256 变体同片。
            let mut h = Sha512::new_256();
            h.update(&msg[..i]);
            h.update(&msg[i..]);
            let mut full = [0u8; DIGEST_LEN];
            h.finalize(&mut full);
            assert_eq!(full[..32], whole256, "len {len} split {i} (256)");
        }
        // 三分与逐字节。
        let mut h = Sha512::new();
        for chunk in msg.chunks(if len % 5 == 0 { 7 } else { 13 }) {
            h.update(chunk);
        }
        let mut out = [0u8; DIGEST_LEN];
        h.finalize(&mut out);
        assert_eq!(out, whole, "len {len} 碎片");
    }
    // 同一长度、同一内容、不同分片给同一摘要；差一字节给不同摘要。
    let a = digest(&vec![7u8; 112]);
    let b = digest(&vec![7u8; 113]);
    assert_ne!(a, b);
}

// ─── 6. .sig 信封：截断、尾随、单 bit 翻转、逐字节值域 ───

fn env(lineage_len: usize, pending: bool, chain_len: usize) -> SigEnvelopeV1 {
    let mut lineage = [0u8; LINEAGE_MAX];
    for b in lineage.iter_mut().take(lineage_len) {
        *b = b'a';
    }
    let mut e = SigEnvelopeV1 {
        alg_id: 1,
        lineage,
        lineage_len,
        gen: 0x0102_0304,
        pk: [0xA0; PK_LEN],
        pending: if pending { Some([0xB0; PK_LEN]) } else { None },
        chain: [ChainNode { new_pk: [0; PK_LEN], rot_sig: [0; SIG_LEN] }; CHAIN_NODES_MAX],
        chain_len,
        top_sig: [0xE0; SIG_LEN],
    };
    for (i, node) in e.chain.iter_mut().take(chain_len).enumerate() {
        node.new_pk = [0xC0u8.wrapping_add(i as u8); PK_LEN];
        node.rot_sig = [0xD0u8.wrapping_add(i as u8); SIG_LEN];
    }
    if chain_len > 0 {
        e.chain[chain_len - 1].new_pk = e.pk;
    }
    e
}

fn bytes_of(e: &SigEnvelopeV1) -> Vec<u8> {
    let mut b = vec![0xEE; ENVELOPE_MAX];
    let n = e.encode(&mut b).expect("夹具必须可发射");
    b.truncate(n);
    b
}

#[test]
fn every_truncation_and_trailer_is_rejected() {
    assert_eq!((ENVELOPE_MIN, ENVELOPE_MAX), (110, 1693)); // 字面钉：8+1+4+32+1+64 / 满链帽
    for (lin, pend, chain) in [(1usize, false, 0usize), (16, true, 16), (8, true, 2), (3, false, 5)] {
        let buf = bytes_of(&env(lin, pend, chain));
        let n = buf.len();
        assert_eq!(n, envelope_len(lin, pend, chain));
        assert_eq!(SigEnvelopeV1::parse(&buf), Ok(env(lin, pend, chain)));
        for cut in 0..n {
            let want = if cut < ENVELOPE_MIN { SigErr::TooShort } else { SigErr::BadLen };
            assert_eq!(SigEnvelopeV1::parse(&buf[..cut]), Err(want), "cut {cut}/{n}");
        }
        for extra in [1usize, 32, 96, 1000] {
            let mut t = buf.clone();
            t.extend(std::iter::repeat(0).take(extra));
            assert_eq!(SigEnvelopeV1::parse(&t), Err(SigErr::BadLen), "trailer {extra}");
        }
    }
}

#[test]
fn every_single_bit_flip_has_a_single_interpretation() {
    // 最小信封：110B × 8 bit 全翻一遍——要么拒（拒因落在词表内），要么收下后
    // 重发射逐字节等于翻转后的输入。
    let buf = bytes_of(&env(1, false, 0));
    let mut ok_n = 0usize;
    let mut err_n = 0usize;
    for p in 0..buf.len() {
        for bit in 0..8 {
            let mut m = buf.clone();
            m[p] ^= 1 << bit;
            match SigEnvelopeV1::parse(&m) {
                Err(e) => {
                    err_n += 1;
                    let w = e.word();
                    assert!(
                        ["too-short", "bad-magic", "bad-ver", "bad-alg", "bad-flags", "bad-lineage", "bad-len", "bad-chain-len"]
                            .contains(&w),
                        "偏移 {p} bit {bit}：词表外拒因 {w}"
                    );
                }
                Ok(parsed) => {
                    ok_n += 1;
                    assert_eq!(bytes_of(&parsed), m, "偏移 {p} bit {bit}：收下即须 canonical");
                }
            }
        }
    }
    assert!(ok_n > 600 && err_n > 50, "收 {ok_n} 拒 {err_n}——两侧都成规模");
}

#[test]
fn header_bytes_all_256_values_map_to_one_reason() {
    // lineage 每一位：只有 [a-z0-9-] 共 37 个值收，其余 219 个值拒 BadLineage。
    let base = bytes_of(&env(16, false, 0));
    for pos in 0..16 {
        for v in 0..=255u8 {
            let mut m = base.clone();
            m[8 + pos] = v;
            let in_set = v.is_ascii_lowercase() || v.is_ascii_digit() || v == b'-';
            match SigEnvelopeV1::parse(&m) {
                Ok(e) => {
                    assert!(in_set, "lineage[{pos}] = {v:#x} 不该收");
                    assert_eq!(e.lineage()[pos], v);
                    assert_eq!(bytes_of(&e), m);
                }
                Err(e) => {
                    assert!(!in_set, "lineage[{pos}] = {v:#x} 该收");
                    assert_eq!(e, SigErr::BadLineage);
                }
            }
        }
    }
    // chain_len 字节：0 收，1..=16 长度不符，17..=255 越帽。
    let base = bytes_of(&env(8, false, 0));
    let at = 8 + 8 + 4 + PK_LEN;
    for v in 0..=255u8 {
        let mut m = base.clone();
        m[at] = v;
        let want = match v {
            0 => Ok(env(8, false, 0)),
            1..=16 => Err(SigErr::BadLen),
            _ => Err(SigErr::BadChainLen),
        };
        assert_eq!(SigEnvelopeV1::parse(&m), want, "chain_len = {v}");
    }
    // flags 字节：0 收，1 = 声明了 pending 而长度不足，其余保留位拒。
    for v in 0..=255u8 {
        let mut m = base.clone();
        m[6] = v;
        let want = match v {
            0 => Ok(env(8, false, 0)),
            1 => Err(SigErr::BadLen),
            _ => Err(SigErr::BadFlags),
        };
        assert_eq!(SigEnvelopeV1::parse(&m), want, "flags = {v}");
    }
    // ver / alg：只有 1 收（未知值保守拒——add-only 轨）。
    for v in 0..=255u8 {
        let mut m = base.clone();
        m[4] = v;
        assert_eq!(SigEnvelopeV1::parse(&m), if v == 1 { Ok(env(8, false, 0)) } else { Err(SigErr::BadVer) });
        let mut m = base.clone();
        m[5] = v;
        assert_eq!(SigEnvelopeV1::parse(&m), if v == 1 { Ok(env(8, false, 0)) } else { Err(SigErr::BadAlg) });
    }
}

#[test]
fn shape_grid_round_trips_in_an_exact_fit_buffer() {
    let mut n = 0usize;
    for lin in 1..=LINEAGE_MAX {
        for pend in [false, true] {
            for chain in 0..=CHAIN_NODES_MAX {
                let e = env(lin, pend, chain);
                let need = envelope_len(lin, pend, chain);
                let mut tight = vec![0xEE; need];
                assert_eq!(e.encode(&mut tight), Ok(need));
                let mut short = vec![0xEE; need - 1];
                assert_eq!(e.encode(&mut short), Err(SigErr::BadOutLen), "lin {lin} pend {pend} chain {chain}");
                assert!(short.iter().all(|&b| b == 0xEE), "拒发射不得动缓冲");
                let back = SigEnvelopeV1::parse(&tight).expect("round-trip");
                assert_eq!(bytes_of(&back), tight);
                n += 1;
            }
        }
    }
    assert_eq!(n, 16 * 2 * 17);
}

#[test]
fn encode_rechecks_every_structural_invariant() {
    // 发射前复检：alg 未在册、lineage 越帽 / 空 / 字符集外、链越帽、链断——
    // 每一条都在动缓冲之前拒（parse∘encode 恒等对它们同样成立）。
    let cases: Vec<(&str, SigErr, Box<dyn Fn(&mut SigEnvelopeV1)>)> = vec![
        ("alg 0", SigErr::BadAlg, Box::new(|e| e.alg_id = 0)),
        ("alg 2", SigErr::BadAlg, Box::new(|e| e.alg_id = 2)),
        ("alg 255", SigErr::BadAlg, Box::new(|e| e.alg_id = 255)),
        ("lineage 0", SigErr::BadLineage, Box::new(|e| e.lineage_len = 0)),
        ("lineage 17", SigErr::BadLineage, Box::new(|e| e.lineage_len = 17)),
        ("lineage 大写", SigErr::BadLineage, Box::new(|e| {
            e.lineage_len = 4;
            e.lineage[0] = b'A';
        })),
        ("chain 17", SigErr::BadChainLen, Box::new(|e| e.chain_len = 17)),
        ("链断", SigErr::ChainBroken, Box::new(|e| {
            e.chain_len = 1;
            e.chain[0].new_pk = [0x11; PK_LEN];
        })),
    ];
    for (name, want, f) in cases {
        let mut e = env(8, false, 0);
        f(&mut e);
        let mut out = vec![0xEE; ENVELOPE_MAX];
        assert_eq!(e.encode(&mut out), Err(want), "{name}");
        assert!(out.iter().all(|&b| b == 0xEE), "{name}：拒发射不得动缓冲");
    }
}
