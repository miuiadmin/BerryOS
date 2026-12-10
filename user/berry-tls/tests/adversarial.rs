//! berry-tls 对抗边界 host 测试（放置算术的溢出面；2026-12-07 P0 急单）。
//!
//! **先正名**：本 crate 的 TLS 是线程局部存储（thread-local storage）的拷贝式
//! 放置数学，不是传输层安全——没有握手记录，也没有填充。它的对抗面是
//! [`tls_place`] 五个入参在 `usize` 边沿的算术：PT_TLS 头的四个字段来自 ELF，
//! 畸形值（`p_memsz = u64::MAX`、`p_align = 2^63`）会原样走进放置链。
//!
//! 三层：
//! 1. **独立 oracle**（u128 无界整数）对小域穷举与极值全叉积逐点对拍——期望值
//!    不从被测物推导；
//! 2. **收下的必合后置条件**：`data ≥ base + 16`、`data` 按 align 对齐、垫不足
//!    一个 align、`data + memsz ≤ base + cap`，且全程不溢出；
//! 3. **畸形 PT_TLS 头走完整条链**：`find_ptls` 只做抽取（字段原样交出），
//!    拒收是 [`tls_place`] 的事——两头合成一条链来钉。

use berry_tls::{find_ptls, tls_place, TLS_ARENA_CAP};

/// 独立 oracle：u128 无界整数。data = round_up(base+16, align)；filesz ≤ memsz、
/// align 是 2 幂、data + memsz ≤ base + cap 才 Some；任何一步出 usize 即 None
/// （python 镜像 `tools/tlsscan.py` 用无界整数，同此语义）。
fn oracle(base: usize, cap: usize, filesz: usize, memsz: usize, align: usize) -> Option<usize> {
    let w = |v: usize| v as u128;
    let umax = w(usize::MAX);
    if align == 0 || (w(align) & (w(align) - 1)) != 0 {
        return None;
    }
    if filesz > memsz {
        return None;
    }
    let b = w(base);
    let data = (b + 16 + w(align) - 1) / w(align) * w(align);
    let (end, limit) = (data + w(memsz), b + w(cap));
    if data > umax || end > umax || limit > umax || end > limit {
        return None;
    }
    Some(data as usize)
}

/// `Some(data)` 的后置条件（u128 复核，不借被测物的算术）。
fn postcondition(base: usize, cap: usize, memsz: usize, align: usize, data: usize) {
    let w = |v: usize| v as u128;
    let (b, d) = (w(base), w(data));
    assert!(d >= b + 16, "data 越过 TCB 洞下方");
    assert!(d % w(align) == 0, "data 未按 align 对齐");
    assert!(d - (b + 16) < w(align), "对齐垫不足一个 align");
    assert!(d + w(memsz) <= b + w(cap), "越出块沿");
}

fn check(base: usize, cap: usize, filesz: usize, memsz: usize, align: usize) {
    let got = tls_place(base, cap, filesz, memsz, align);
    assert_eq!(got, oracle(base, cap, filesz, memsz, align), "({base:#x}, {cap}, {filesz}, {memsz}, {align:#x})");
    if let Some(data) = got {
        postcondition(base, cap, memsz, align, data);
    }
}

#[test]
fn exhaustive_small_domain_matches_oracle() {
    let bases = [0usize, 1, 3, 7, 8, 15, 16, 17, 0x40, 0x5000];
    let aligns = [0usize, 1, 2, 3, 4, 5, 7, 8, 12, 16, 24, 31, 32, 33, 64, 65, 4096, 1 << 20];
    let mut n = 0usize;
    for base in bases {
        for cap in 0..=48usize {
            for filesz in (0..=48usize).step_by(3) {
                for memsz in 0..=48usize {
                    for align in aligns {
                        check(base, cap, filesz, memsz, align);
                        n += 1;
                    }
                }
            }
        }
    }
    assert_eq!(n, bases.len() * 49 * 17 * 49 * aligns.len());
}

#[test]
fn extreme_values_full_cross_product_matches_oracle() {
    let ex = [
        0usize,
        1,
        2,
        15,
        16,
        17,
        TLS_ARENA_CAP - 1,
        TLS_ARENA_CAP,
        TLS_ARENA_CAP + 1,
        0x5000,
        1 << 32,
        1 << 47,
        1 << 48,
        1 << 62,
        1 << 63,
        usize::MAX / 2,
        usize::MAX - 20,
        usize::MAX - 16,
        usize::MAX - 1,
        usize::MAX,
    ];
    let mut ok_n = 0usize;
    for base in ex {
        for cap in ex {
            for filesz in ex {
                for memsz in ex {
                    for align in ex {
                        if tls_place(base, cap, filesz, memsz, align).is_some() {
                            ok_n += 1;
                        }
                        check(base, cap, filesz, memsz, align);
                    }
                }
            }
        }
    }
    // 不是空转：极值叉积里仍有放得下的组合。
    assert!(ok_n > 1000, "收下数 {ok_n}");
}

/// 旧形的缺陷定点：`data.wrapping_add(memsz)` 在 memsz 贴 usize::MAX 时回绕成
/// 小数，容量判定被骗过而返回 `Some(data)`——crt0 随后会按这个 memsz 清零。
#[test]
fn huge_memsz_cannot_wrap_past_cap_check() {
    let mut bad = Vec::new();
    for base in [0usize, 0x5000, usize::MAX - 0x5000] {
        for memsz in (0..=2 * TLS_ARENA_CAP as u64 + 64)
            .map(|k| usize::MAX - k as usize)
            .chain([usize::MAX / 2 + 1, 1 << 63, 1 << 62, 1 << 48])
        {
            if tls_place(base, TLS_ARENA_CAP, 0, memsz, 8).is_some() {
                bad.push((base, memsz));
            }
        }
    }
    assert!(bad.is_empty(), "贴顶 memsz 被放行：{bad:#x?}");
    // 巨大的 filesz 同理（filesz ≤ memsz 才过第一道门，故两个一起贴顶）。
    assert_eq!(tls_place(0x5000, TLS_ARENA_CAP, usize::MAX, usize::MAX, 8), None);
}

#[test]
fn pinned_family_vectors_unchanged() {
    // 与 `src/lib.rs` 内联测试、tools/tlsscan.py --selftest 同向量的三行。
    assert_eq!(tls_place(0x5000, TLS_ARENA_CAP, 0x258, 0x301, 8), Some(0x5010));
    assert_eq!(tls_place(0x5000, TLS_ARENA_CAP, 0, 4080, 8), Some(0x5010));
    assert_eq!(tls_place(0x5000, TLS_ARENA_CAP, 0, 4081, 8), None);
    assert_eq!(tls_place(0, TLS_ARENA_CAP, 0, 4064, 32), Some(0x20));
}

// ---- find_ptls：合成 mini-ehdr ----

/// 56B ELF64 phdr（LE）。
fn phdr(ptype: u32, vaddr: u64, filesz: u64, memsz: u64, align: u64) -> [u8; 56] {
    let mut p = [0u8; 56];
    p[0..4].copy_from_slice(&ptype.to_le_bytes());
    p[0x10..0x18].copy_from_slice(&vaddr.to_le_bytes());
    p[0x20..0x28].copy_from_slice(&filesz.to_le_bytes());
    p[0x28..0x30].copy_from_slice(&memsz.to_le_bytes());
    p[0x30..0x38].copy_from_slice(&align.to_le_bytes());
    p
}

/// 64B ehdr + phdr 串，尾后多留 256B 哨兵区（走查越界会读到 0xEE 图案）。
fn ehdr(phdrs: &[u8], entsize: u16, phnum: u16) -> Vec<u8> {
    let mut e = vec![0u8; 64];
    e[..4].copy_from_slice(b"\x7fELF");
    e[0x20..0x28].copy_from_slice(&64u64.to_le_bytes());
    e[0x36..0x38].copy_from_slice(&entsize.to_le_bytes());
    e[0x38..0x3a].copy_from_slice(&phnum.to_le_bytes());
    e.extend_from_slice(phdrs);
    e.extend(std::iter::repeat(0xEE).take(256));
    e
}

/// 畸形 PT_TLS 头 → `find_ptls` 原样抽取 → `tls_place` 拒收（整条链）。
#[test]
fn malformed_ptls_header_is_rejected_by_the_whole_chain() {
    let bad = [
        (0x258, u64::MAX, 8),            // memsz 贴顶：旧形在此放行
        (u64::MAX, u64::MAX, 8),         // filesz / memsz 一起贴顶
        (0x301, 0x258, 8),               // filesz > memsz
        (0x258, 0x301, 0),               // align = 0
        (0x258, 0x301, 3),               // 非 2 幂
        (0x258, 0x301, 1 << 63),         // 2 幂但垫得比块还大
        (0x258, 0x301, u64::MAX),        // 非常量级的对齐
    ];
    for (filesz, memsz, align) in bad {
        let buf = ehdr(&phdr(7, 0x3000, filesz, memsz, align), 56, 1);
        let got = find_ptls(buf.as_ptr()).expect("PT_TLS 在表里就走得到");
        assert_eq!(got, (0x3000, filesz as usize, memsz as usize, align as usize), "抽取必须原样");
        assert_eq!(tls_place(0x5000, TLS_ARENA_CAP, got.1, got.2, got.3), None, "({filesz}, {memsz}, {align})");
    }
    // 对照臂：家族形状照常放得下（data = arena + 0x10）。
    let buf = ehdr(&phdr(7, 0x3000, 0x258, 0x301, 8), 56, 1);
    let got = find_ptls(buf.as_ptr()).unwrap();
    assert_eq!(tls_place(0x5000, TLS_ARENA_CAP, got.1, got.2, got.3), Some(0x5010));
}

#[test]
fn find_ptls_walk_is_bounded_and_first_wins() {
    // 零 phdr。
    assert_eq!(find_ptls(ehdr(&[], 56, 0).as_ptr()), None);
    // PT_TLS 在第 64 槽（走查到表尾才命中）与第 0 槽（命中即返，后面不再读）。
    let mut late = Vec::new();
    for _ in 0..63 {
        late.extend_from_slice(&phdr(1, 0x1000, 0x10, 0x10, 0x1000));
    }
    late.extend_from_slice(&phdr(7, 0x4000, 0x10, 0x18, 32));
    assert_eq!(find_ptls(ehdr(&late, 56, 64).as_ptr()), Some((0x4000, 0x10, 0x18, 32)));
    let early = [phdr(7, 0x5000, 1, 2, 8), phdr(7, 0x6000, 3, 4, 16)];
    let flat: Vec<u8> = early.iter().flat_map(|p| p.iter().copied()).collect();
    assert_eq!(find_ptls(ehdr(&flat, 56, 2).as_ptr()), Some((0x5000, 1, 2, 8)));
    // 两条都报了 PT_TLS 是畸形头：放置链按第一条算——这里第一条本身合法，
    // 第二条被忽略（head 注「无 PT_TLS → None」的抽取语义，不合并、不报错）。
    // entsize 64（带 8B 垫）步进正确。
    let mut padded = Vec::new();
    for p in early {
        padded.extend_from_slice(&p);
        padded.extend_from_slice(&[0xEE; 8]);
    }
    assert_eq!(find_ptls(ehdr(&padded, 64, 2).as_ptr()), Some((0x5000, 1, 2, 8)));
    // phnum 声称得比实际多：调用方保证缓冲覆盖——本层不设防（见决策笔记），
    // 夹具的哨兵区让第二槽的 p_type 读到 0xEEEEEEEE ≠ 7。
    let one = ehdr(&phdr(1, 0x1000, 0x10, 0x10, 0x1000), 56, 2);
    assert_eq!(find_ptls(one.as_ptr()), None);
}
