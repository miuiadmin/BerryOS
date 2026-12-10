//! berry-memface host 钉板（W3-Q80）——块尾算法语义 vs 逐字节参考模型
//! 全量对拍 + 切分几何/方向分治/首异定位独立锚。冻结锚与 kernel mem.rs
//! 注释互指（GUI-0 SIMD-free 合同 builtins 半边）。

use berry_memface::*;

// ---- 切分几何 ----

#[test]
fn block_model_table() {
    assert_eq!(block_model(0), Some((0, 0)));
    assert_eq!(block_model(1), Some((0, 1)));
    assert_eq!(block_model(7), Some((0, 7)));
    assert_eq!(block_model(8), Some((1, 0)));
    assert_eq!(block_model(9), Some((1, 1)));
    assert_eq!(block_model(4096), Some((512, 0)));
    assert_eq!(block_model(4097), Some((512, 1)));
    // 全域段和恰等不变量：blocks*8 + tail == n。
    for n in 0..200usize {
        let (b, t) = block_model(n).unwrap();
        assert_eq!(b * 8 + t, n);
    }
}

#[test]
fn fill_word_law() {
    assert_eq!(fill_word(0), 0);
    assert_eq!(fill_word(0xFF), u64::MAX);
    assert_eq!(fill_word(0x01), 0x0101_0101_0101_0101);
    // 256 值全域：每字节位组相等（广播律）。
    for c in 0..=255u8 {
        let w = fill_word(c);
        for i in 0..8 {
            assert_eq!(((w >> (i * 8)) & 0xFF) as u8, c);
        }
    }
}

// ---- 首异定位（LE 升序 = memcmp 符号语义）----

#[test]
fn cmp_first_diff_law() {
    assert_eq!(cmp_first_diff(0, 0), None);
    assert_eq!(cmp_first_diff(u64::MAX, u64::MAX), None);
    // 首异在最低字节：0x02 vs 0x01 → (0, 2, 1)。
    assert_eq!(cmp_first_diff(2, 1), Some((0, 2, 1)));
    // 高位相等低位异：块内升序定位。
    assert_eq!(cmp_first_diff(0x0000_0000_0000_0100, 0x0000_0000_0000_0000), Some((1, 1, 0)));
    // 低字节相等高字节异：首异在 index 7。
    assert_eq!(cmp_first_diff(0x0100_0000_0000_0000, 0x0000_0000_0000_0000), Some((7, 1, 0)));
    // 符号语义对拍：cmp_first_diff 差 = memcmp 返回差的符号面。
    let wa = 0xAB_CD_00_11_22_33_44_55u64;
    let wb = 0xAB_CD_00_11_22_33_44_99u64;
    let (i, xa, xb) = cmp_first_diff(wa, wb).unwrap();
    assert_eq!(i, 0); // LE：LSB（0x55 vs 0x99）即 index 0 首异。
    assert_eq!(xa as i32 - xb as i32, -0x44);
}

// ---- 方向分治 ----

#[test]
fn move_split_law() {
    assert_eq!(move_split(100, 100), (false, true)); // 同址恒等
    assert_eq!(move_split(50, 100), (false, false)); // 前向正拷
    assert_eq!(move_split(100, 50), (true, false)); // 后向逆拷
    // 边界：邻接（重叠 1 字节）两向。
    assert_eq!(move_split(9, 8), (true, false));
    assert_eq!(move_split(8, 9), (false, false));
}

// ---- 模型族对拍（mem.rs 块算法的语义等价证明）----

/// 块算法重建（与 kernel mem.rs 逐字同构——用安全切片原语替代 unsafe
/// unaligned 读写；对拍两模型逐字节一致）。
fn memset_blocks(dst: &mut [u8], c: u8, n: usize) {
    let n = n.min(dst.len());
    let word = fill_word(c).to_le_bytes();
    let (blocks, tail) = block_model(n).unwrap();
    let mut off = 0;
    for _ in 0..blocks {
        dst[off..off + 8].copy_from_slice(&word);
        off += 8;
    }
    for _ in 0..tail {
        dst[off] = c;
        off += 1;
    }
}

fn memcmp_blocks(a: &[u8], b: &[u8], n: usize) -> i32 {
    let n = n.min(a.len()).min(b.len());
    let (blocks, tail) = block_model(n).unwrap();
    let mut off = 0;
    for _ in 0..blocks {
        let wa = u64::from_le_bytes(a[off..off + 8].try_into().unwrap());
        let wb = u64::from_le_bytes(b[off..off + 8].try_into().unwrap());
        if wa != wb {
            if let Some((_, xa, xb)) = cmp_first_diff(wa, wb) {
                return xa as i32 - xb as i32;
            }
        }
        off += 8;
    }
    for _ in 0..tail {
        if a[off] != b[off] {
            return a[off] as i32 - b[off] as i32;
        }
        off += 1;
    }
    0
}

#[test]
fn memset_model_equiv_blocks() {
    let mut a = [0u8; 64];
    let mut b = [0u8; 64];
    for n in 0..=64usize {
        for c in [0u8, 0xFF, 0x5A, 0x01] {
            a.fill(0xEE);
            b.fill(0xEE);
            memset_blocks(&mut a, c, n);
            memset_model(&mut b, c, n);
            assert_eq!(a, b, "n={n} c={c:#x}");
        }
    }
}

#[test]
fn memcmp_model_equiv_blocks() {
    // 全 0 vs 递增、随机形（LCG）、恰异在块界/尾界的扫描。
    let mut a = [0u8; 64];
    let mut b = [0u8; 64];
    let mut seed = 0x1234_5678u64;
    for i in 0..64 {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        a[i] = (seed >> 33) as u8;
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        b[i] = (seed >> 33) as u8;
    }
    for n in 0..=64usize {
        assert_eq!(memcmp_blocks(&a, &b, n), memcmp_model(&a, &b, n), "rand n={n}");
    }
    // 恰界差异：i 位异（其余同）。
    for i in 0..64 {
        let mut c = a;
        c[i] = c[i].wrapping_add(1);
        for n in 0..=64usize {
            assert_eq!(memcmp_blocks(&a, &c, n), memcmp_model(&a, &c, n), "diff@{i} n={n}");
        }
    }
    // 全等面：符号 0。
    assert_eq!(memcmp_blocks(&a, &a, 64), 0);
}

#[test]
fn memmove_model_overlap_all_windows() {
    // 同一缓冲内搬移（重叠全窗扫描）：模型（方向分治逐字节）vs Rust
    // 语义 copy_within（memmove 语义真值）。
    let base: Vec<u8> = (0..64u8).collect();
    for src in 0..48usize {
        for dst in 0..48usize {
            for n in 1..=(64 - src.max(dst)).min(16) {
                let mut m = base.clone();
                memmove_model(&mut m, src, dst, n.min(64 - src).min(64 - dst));
                let mut r = base.clone();
                let n = n.min(64 - src).min(64 - dst);
                r.copy_within(src..src + n, dst);
                assert_eq!(m, r, "src={src} dst={dst} n={n}");
            }
        }
    }
}

#[test]
fn memcpy_model_forward_only() {
    // 不重叠合同面：前向搬移与逐字节一致。
    let src: Vec<u8> = (0..32u8).collect();
    let mut a = [0u8; 32];
    let mut b = [0u8; 32];
    for n in 0..=32usize {
        memset_model(&mut a, 0, 32);
        memset_model(&mut b, 0, 32);
        memcpy_model(&mut a, &src, n);
        for i in 0..n {
            b[i] = src[i];
        }
        assert_eq!(a, b, "n={n}");
    }
}

// ---- 冻结锚（kernel mem.rs 注释/常量互指）----

#[test]
fn frozen_anchors() {
    // 8B 块宽（GUI-0「TCG 下数量级足够——4KiB 零填 ≈ 512 块迭代」）。
    assert_eq!(BLOCK, 8);
    // bcmp = memcmp 伴生（相等面 0/差异面非 0——符号语义不作承诺）；本
    // crate 不独立建 bcmp 模型，符号语义复用 memcmp_model（kernel 侧
    // bcmp 直接调 memset.rs 的 memcmp 同款）。
    let a = [1u8, 2, 3];
    let b = [1u8, 2, 4];
    assert_eq!(memcmp_model(&a, &a, 3), 0);
    assert_ne!(memcmp_model(&a, &b, 3), 0);
}

// ---- ARMv8 缓存与零化寄存器解码面（F0-1；2026-12-08 Wave 3 巡检补——此前零用例）----
// 期望值按 ARM DDI 0487 的位域手算（DCZID_EL0 D24.2.42、CTR_EL0 D24.2.41），
// 不取自被测函数。消费点：kernel/src/vmo.rs 的 DC ZVA 零化、arch mmu.rs 的
// 指令同步与 DMA 缓存维护循环——解码错一位就是步长错、缓存不一致。

#[test]
fn dczid_decode_table() {
    // BS = bits[3:0]，块 = 4 << BS；DZP = bit 4。
    assert_eq!(dczid_block_size(0, 4096), Some(4));
    assert_eq!(dczid_block_size(5, 4096), Some(128));
    assert_eq!(dczid_block_size(4, 96), None, "64 不整除 96");
    assert_eq!(dczid_block_size(4, 128), Some(64));
    assert_eq!(dczid_block_size(0xF, 1 << 16), None, "BS 顶格 128 KiB 装不进 64 KiB 页");
    assert_eq!(dczid_block_size(0xF, 1 << 17), Some(4 << 15), "BS 顶格 128 KiB，页要够大");
    // bit 5 及以上不看（DZP 是 bit 4，不在其内）
    assert_eq!(dczid_block_size(0xFFFF_FFE5, 4096), Some(128), "bit 5 及以上不看");
    assert_eq!(dczid_block_size(0xFFFF_FFF5, 4096), None, "bit 4 是 DZP——置位即禁");
    // DZP = 1：禁止 DC ZVA
    assert_eq!(dczid_block_size(1 << 4, 4096), None);
    assert_eq!(dczid_block_size((1 << 4) | 5, 4096), None);
    // 页为零、块大于页：都拒
    assert_eq!(dczid_block_size(5, 0), None);
    assert_eq!(dczid_block_size(0xF, 4096), None);
    assert_eq!(dczid_block_size(5, 64), None);
    // 全 BS × 三种页大小：零 panic，结果只有「4 << BS」与 None 两种
    for bs in 0..=0xFu64 {
        for page in [4096usize, 16384, 65536] {
            let got = dczid_block_size(bs, page);
            assert!(got == None || got == Some(4usize << bs), "bs={bs} page={page} got={got:?}");
        }
    }
}

#[test]
fn ctr_decode_table() {
    // CTR_EL0 位域：DIC = 29、IDC = 28、L1Ip = [15:14]、DminLine = [19:16]、IminLine = [3:0]。
    const DIC: u64 = 1 << 29;
    const IDC: u64 = 1 << 28;
    // 全零：两步都要做、步长 4（4 << 0）；L1Ip = 0 按 VIPT 保守处理
    let p = ctr_pou_plan(0);
    assert_eq!((p.d_clean_step, p.i_inval_step), (Some(4), Some(4)));
    assert_eq!(p.icache_policy, IcachePolicy::ViptOrAliasing);
    // DminLine = 4 → 64 字节；IminLine = 2 → 16 字节；L1Ip = 0b11 → PIPT
    let ctr = (4u64 << 16) | (0b11 << 14) | 2;
    let p = ctr_pou_plan(ctr);
    assert_eq!((p.d_clean_step, p.i_inval_step), (Some(64), Some(16)));
    assert_eq!(p.icache_policy, IcachePolicy::Pipt);
    assert_eq!(ctr_dmin_line(ctr), 64);
    // IDC = 1：免 dc cvau；DIC = 0 仍要失效 I-cache
    let p = ctr_pou_plan(ctr | IDC);
    assert_eq!((p.d_clean_step, p.i_inval_step), (None, Some(16)));
    // DIC = 1：免失效 I-cache；IDC = 0 仍要刷
    let p = ctr_pou_plan(ctr | DIC);
    assert_eq!((p.d_clean_step, p.i_inval_step), (Some(64), None));
    // 两位都置：两步都免
    let p = ctr_pou_plan(ctr | IDC | DIC);
    assert_eq!((p.d_clean_step, p.i_inval_step), (None, None));
    // L1Ip 的另外三种编码都按别名保守处理
    for l1ip in [0u64, 0b01, 0b10] {
        assert_eq!(ctr_pou_plan(l1ip << 14).icache_policy, IcachePolicy::ViptOrAliasing, "l1ip={l1ip:b}");
    }
    // 别的字段位不干扰步长
    assert_eq!(ctr_dmin_line(ctr | IDC | DIC | (0xF << 20)), 64);
    // 顶格：DminLine / IminLine = 15 → 4 << 15 = 128 KiB
    let top = ctr_pou_plan((0xFu64 << 16) | 0xF);
    assert_eq!((top.d_clean_step, top.i_inval_step), (Some(4 << 15), Some(4 << 15)));
}

#[test]
fn cache_line_span_table() {
    // 64 字节行：起点向下、终点向上对齐，半开区间
    assert_eq!(cache_line_span(0x1000, 1, 64), Some((0x1000, 0x1040)));
    assert_eq!(cache_line_span(0x103F, 1, 64), Some((0x1000, 0x1040)), "行内末字节");
    assert_eq!(cache_line_span(0x1000, 64, 64), Some((0x1000, 0x1040)), "恰一行");
    assert_eq!(cache_line_span(0x1000, 65, 64), Some((0x1000, 0x1080)), "多一字节多一行");
    assert_eq!(cache_line_span(0x103F, 2, 64), Some((0x1000, 0x1080)), "跨行");
    assert_eq!(cache_line_span(0x1030, 0x100, 64), Some((0x1000, 0x1140)), "非对齐起点");
    // 零长：空区间，起点原样
    assert_eq!(cache_line_span(0x103F, 0, 64), Some((0x103F, 0x103F)));
    // 行宽 1：逐字节
    assert_eq!(cache_line_span(5, 3, 1), Some((5, 8)));
    // 非法行宽：零、非 2 的幂
    assert_eq!(cache_line_span(0x1000, 64, 0), None);
    assert_eq!(cache_line_span(0x1000, 64, 48), None);
    assert_eq!(cache_line_span(0x1000, 64, 3), None);
    // 溢出：尾字节越过 usize 上界，或末行自己顶出上界（半开终点表示不了）——都拒
    assert_eq!(cache_line_span(usize::MAX - 3, 8, 64), None);
    assert_eq!(cache_line_span(usize::MAX - 63, 64, 64), None);
    assert_eq!(cache_line_span(usize::MAX - 63, 1, 64), None);
    // 顶着上界不越界：末行完整落在上界内
    let top = usize::MAX - 63;
    assert_eq!(cache_line_span(top - 0xFC0, 0xFC0, 64), Some((top - 0xFC0, top)));
    // 覆盖律：区间盖住 [va, va + len)，两端按行对齐，长度是行的整倍数
    let (mut x, mut y) = (0x5EED_0001u64, 0x1234_5678u64);
    let mut rng = move || {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        y = y.wrapping_mul(6364136223846793005).wrapping_add(1);
        x ^ y
    };
    for line in [1usize, 2, 4, 8, 16, 32, 64, 128, 4096] {
        for _ in 0..2000 {
            let va = (rng() >> 8) as usize;
            let len = ((rng() >> 40) & 0x7FFF) as usize;
            let (start, end) = cache_line_span(va, len, line).unwrap();
            assert_eq!(start % line, 0);
            assert_eq!(end % line, 0);
            if len == 0 {
                assert_eq!((start, end), (va, va));
            } else {
                assert!(start <= va && va + len <= end && start < end, "va={va:#x} len={len} line={line}");
            }
        }
    }
}
