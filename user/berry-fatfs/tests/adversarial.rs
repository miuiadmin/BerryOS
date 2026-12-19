//! berry-fatfs 对抗边界测试（2026-12-07 P0 急单 URG-20261207-040514-91d0ad）。
//!
//! 断电/畸形盘面下各解析基元的黑盒钉板：**不 panic、不把畸形带出边界**。
//! 与 `src/lib.rs` 内联单测的分界——那边钉合法域的跨实现共识（fixture 对拍），
//! 这边只打非法域：撕裂/截短/全零/随机字节/极值字段。只走公开 API；期望值按
//! 模块文档的契约手写（oracle 写在测试里、不从被测物推导），所以契约一变这里
//! 先红。

use berry_fatfs::*;
use berry_fsproto::{DirPage, DIR_PAGE_MAX, DIR_PAGE_MAX_CNT, TYPE_DIR, TYPE_FILE};

/// mkfat `--fixture` 产物（合法基线——字段级变异 fuzz 从它出发）。
const FX: &[u8] = include_bytes!("volume_fixture.bin");

/// 确定性伪随机（splitmix64：零依赖，逐位可复现）。
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn byte(&mut self) -> u8 {
        self.next() as u8
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

// ---- 独立 oracle 与样本（按模块文档契约手写）--------------------------

/// FAT12 表项四态：0 = Free、1 = 保留值落文件簇位（畸形 → None）、
/// 2..=0xFF6 = 链指针、0xFF7 = Bad、0xFF8..=0xFFF = EOC。
fn oracle12(v: u32) -> Option<FatEntry> {
    match v {
        0 => Some(FatEntry::Free),
        2..=0xFF6 => Some(FatEntry::Next(v)),
        0xFF7 => Some(FatEntry::Bad),
        0xFF8..=0xFFF => Some(FatEntry::Eoc),
        _ => None,
    }
}

/// FAT16 表项四态（FAT12 的宽域对偶）。
fn oracle16(v: u32) -> Option<FatEntry> {
    match v {
        0 => Some(FatEntry::Free),
        2..=0xFFF6 => Some(FatEntry::Next(v)),
        0xFFF7 => Some(FatEntry::Bad),
        0xFFF8..=0xFFFF => Some(FatEntry::Eoc),
        _ => None,
    }
}

/// 目录项分类 oracle：0x00 = End、0xE5 = Skip；attr 带卷标位（0x08，含 LFN 段
/// 0x0F）= Skip；目录项 size 须 0；簇 1 保留、簇 0 仅配 size 0。
fn oracle_dir(e: &[u8]) -> Option<DirKind> {
    match e[0] {
        0x00 => return Some(DirKind::End),
        0xE5 => return Some(DirKind::Skip),
        _ => {}
    }
    if e[11] & 0x08 != 0 {
        return Some(DirKind::Skip);
    }
    let first = u16::from_le_bytes([e[26], e[27]]) as u32;
    let size = u32::from_le_bytes([e[28], e[29], e[30], e[31]]);
    // The two class bits select regular (00), volume (01/11) or directory (10).
    let is_directory = e[11] & 0x18 == 0x10;
    if (is_directory && size != 0) || first == 1 || (first == 0 && size > 0) {
        return None;
    }
    let mut name = [0u8; 11];
    name.copy_from_slice(&e[..11]);
    let f = DirFile { name, first_clus: first, size };
    Some(if is_directory { DirKind::Dir(f) } else { DirKind::File(f) })
}

/// ≤11 字节字面量补空格成 8.3 名域。
fn fat11(s: &[u8]) -> [u8; 11] {
    let mut n = [b' '; 11];
    n[..s.len()].copy_from_slice(s);
    n
}

/// 坏名样本：各带一种「分隔符入名 / 空名」病——NUL（READDIR 面分隔符）、
/// 域内空格（LIST 面分隔符）、基名全空格、NUL 补位。
fn bad_names() -> Vec<[u8; 11]> {
    let mut blank_base = [b' '; 11];
    blank_base[8..11].copy_from_slice(b"TXT");
    let mut ext_nul = fat11(b"NAME");
    ext_nul[8..10].copy_from_slice(b"\0X");
    let mut ext_leading_space = fat11(b"NAME");
    ext_leading_space[8..11].copy_from_slice(b" X ");
    let mut ext_interior_space = fat11(b"NAME");
    ext_interior_space[8..11].copy_from_slice(b"T X");
    vec![
        [b' '; 11],
        blank_base,
        fat11(b"AB\0\0\0\0\0\0TXT"),
        fat11(b"A\0CDEFGHTXT"),
        ext_nul,
        fat11(b"A B"),
        fat11(b"AB CDEFG"),
        ext_leading_space,
        ext_interior_space,
    ]
}

/// 目录段的第 `i` 槽（32B）。
fn slot(seg: &mut [u8], i: usize) -> &mut [u8; 32] {
    <&mut [u8; 32]>::try_from(&mut seg[i * 32..i * 32 + 32]).unwrap()
}

fn entry(name: &[u8], attr: u8, first: u16, size: u32) -> [u8; 32] {
    let mut e = [0u8; 32];
    e[..name.len()].copy_from_slice(name);
    e[11] = attr;
    e[26..28].copy_from_slice(&first.to_le_bytes());
    e[28..32].copy_from_slice(&size.to_le_bytes());
    e
}

// ---- FAT 表项 -----------------------------------------------------------

/// 穷举共享字节三元组的 65536 种取值（字节 3/4/5；字节 5 取字节 3 的值）：偶项
/// 12 位 = b0 | (b1 & 0x0F) << 8，奇项 12 位 = b1 >> 4 | b2 << 4——每种奇偶下
/// 4096 个值各走满一遍，读侧分类逐个对 oracle（解码算式写在测试里、不借被测物的）。
#[test]
fn fat12_decode_exhaustive_shared_byte_pair_matches_oracle() {
    for b0 in 0..=255u32 {
        for b1 in 0..=255u32 {
            let s = [0u8, 0, 0, b0 as u8, b1 as u8, b0 as u8];
            let even = b0 | ((b1 & 0x0F) << 8);
            let odd = (b1 >> 4) | (b0 << 4);
            assert_eq!(fat12_entry(&s, 2), oracle12(even), "b0={b0:#x} b1={b1:#x}");
            assert_eq!(fat12_entry(&s, 3), oracle12(odd), "b0={b0:#x} b1={b1:#x}");
        }
    }
}

/// 写侧全值域 × 两种奇偶：写成功 ⇒ 读侧认回同值；保留值 1 写不进（写了就是
/// 读不回的畸形项——写读镜像面）；共享字节的邻居项不受扰。
#[test]
fn fat12_set_full_value_domain_round_trips_and_rejects_reserved_one() {
    for c in [2u32, 3, 100, 101, 0x7FE, 0x7FF] {
        let mut fat = vec![0u8; 0x800 * 2];
        fat12_set(&mut fat, c ^ 1, 0xABC).unwrap(); // 共享字节的邻居
        for v in 0..=0xFFFu32 {
            let mut probe = fat.clone();
            if v == 1 {
                assert_eq!(fat12_set(&mut probe, c, v), None, "clus={c}");
                assert_eq!(probe, fat, "拒写不动表");
                continue;
            }
            fat12_set(&mut probe, c, v).unwrap();
            assert_eq!(fat12_entry(&probe, c), oracle12(v), "clus={c} v={v:#x}");
            assert_eq!(fat12_entry(&probe, c ^ 1), Some(FatEntry::Next(0xABC)), "邻居被扰");
        }
    }
}

/// FAT16 全值域（65536 个值）写读往返 + 保留值 1 拒写。
#[test]
fn fat16_set_full_value_domain_round_trips_and_rejects_reserved_one() {
    for c in [2u32, 3, 0xFFF6] {
        let mut fat = vec![0u8; 0x10000 * 2];
        for v in 0..=0xFFFFu32 {
            if v == 1 {
                assert_eq!(fat16_set(&mut fat, c, v), None, "clus={c}");
                assert_eq!(fat16_entry(&fat, c), Some(FatEntry::Free), "拒写不动表");
                continue;
            }
            fat16_set(&mut fat, c, v).unwrap();
            assert_eq!(fat16_entry(&fat, c), oracle16(v), "clus={c} v={v:#x}");
        }
    }
}

/// 撕裂盘上的极端簇号（半写目录项的 16 位首簇可到 0xFFFF，调用方算出的越域值
/// 可到 u32::MAX）：切片不够长 → None，不 panic、不动表；保留簇 0/1 写不进。
#[test]
fn fat_entry_and_set_on_extreme_cluster_numbers_reject_without_touching_table() {
    for &c in &[0u32, 1, 0xFFFF, 0x1_0000, 0x8000_0000, u32::MAX - 1, u32::MAX] {
        for bits in [FatBits::Fat12, FatBits::Fat16, FatBits::Fat32] {
            let mut fat = [0x5Au8; 64];
            assert_eq!(fat_entry(&fat, c, bits), None, "clus={c}");
            for &v in &[0u32, 1, 2, 0xFFFF] {
                assert_eq!(fat_set(&mut fat, c, v, bits), None, "clus={c} v={v}");
            }
            assert_eq!(fat, [0x5Au8; 64]);
        }
    }
    // 合法簇号上的拒写三面（保留值 1 / 越宽 / 切片短）不动表；恰合照写。
    let mut fat = [0x5Au8; 6];
    assert_eq!(fat_set(&mut fat, 2, 1, FatBits::Fat12), None);
    assert_eq!(fat_set(&mut fat, 2, 0x1000, FatBits::Fat12), None);
    assert_eq!(fat_set(&mut fat, 2, 0x1_0000, FatBits::Fat16), None);
    assert_eq!(fat, [0x5Au8; 6]);
    assert_eq!(fat_set(&mut fat, 2, 3, FatBits::Fat16), Some(())); // 16 位项需 [4,6)：恰合
    assert_eq!(&fat[4..6], &3u16.to_le_bytes());
    let mut fat = [0x5Au8; 5];
    assert_eq!(fat_set(&mut fat, 2, 3, FatBits::Fat16), None); // 半项
    assert_eq!(fat, [0x5Au8; 5]);
}

// ---- BPB ----------------------------------------------------------------

/// FAT 表覆盖判定与表项解码逐字节对齐：判定自己的字节界（少一字节拒、恰合收），
/// 且在恰合的表长里域内每个簇号（含末簇）的表项都解得出——判定若比解码乐观，
/// 末簇的表项就会在「覆盖已过」的卷上读成切片界外（fsmgr 挂载只信这一道）。
#[test]
fn fat_table_covers_clusters_is_byte_exact_against_entry_decoding() {
    for cc in 1..=2000u32 {
        let entries = u64::from(cc) + 2;
        for (bits, need) in [
            (FatBits::Fat12, (entries * 3 + 1) / 2),
            (FatBits::Fat16, entries * 2),
            (FatBits::Fat32, entries * 4),
        ] {
            let bpb = |fat_sz: u32| Bpb {
                bps: 1,
                spc: 1,
                reserved: 1,
                nfats: 1,
                root_entries: 16,
                total: 0,
                fat_sz,
                hidden: 0,
                fat_sector: 1,
                root_sector: 2,
                root_secs: 1,
                data_sector: 3,
                cluster_count: cc,
                fat_bits: bits,
                root_cluster: 0,
            };
            assert!(!fat_table_covers_clusters(&bpb((need - 1) as u32)), "cc={cc} {bits:?} 少一字节须拒");
            assert!(fat_table_covers_clusters(&bpb(need as u32)), "cc={cc} {bits:?} 恰合须收");
            let fat = vec![0u8; need as usize];
            for c in 2..2 + cc {
                assert_eq!(fat_entry(&fat, c, bits), Some(FatEntry::Free), "cc={cc} {bits:?} clus={c}");
            }
        }
    }
}

#[test]
fn bpb_truncated_or_torn_totals_never_mount_a_zero_cluster_volume() {
    let mut b = FX[..512].to_vec();
    b[32..36].copy_from_slice(&0u32.to_le_bytes());
    // 合法基线：2032 扇区、数据区自扇区 6 起、每簇 4 扇区。
    let g = parse_bpb(&b).unwrap();
    assert_eq!((g.data_sector, g.spc, g.cluster_count), (6, 4, 506));
    // 总扇区被截到「有数据区、不足一簇」（7/8/9）：不是卷——此前按 0 簇 FAT12 放行。
    for t in [7u32, 8, 9] {
        b[19..21].copy_from_slice(&(t as u16).to_le_bytes());
        assert_eq!(parse_bpb(&b), None, "total={t}");
        b[19..21].copy_from_slice(&0u16.to_le_bytes());
        b[32..36].copy_from_slice(&t.to_le_bytes());
        assert_eq!(parse_bpb(&b), None, "total32={t}");
        b[32..36].copy_from_slice(&0u32.to_le_bytes());
    }
    // total == 6（零数据区）照旧拒；恰一簇（10）收。
    b[19..21].copy_from_slice(&6u16.to_le_bytes());
    assert_eq!(parse_bpb(&b), None);
    b[19..21].copy_from_slice(&10u16.to_le_bytes());
    let g = parse_bpb(&b).unwrap();
    assert_eq!((g.cluster_count, g.fat_bits), (1, FatBits::Fat12));
    // 根目录项数 0 是 FAT32 卷的形（FAT12/16 规范不许）：此前当成「没有根目录的
    // 空卷」放行。
    b[19..21].copy_from_slice(&2032u16.to_le_bytes());
    b[17..19].copy_from_slice(&0u16.to_le_bytes());
    assert_eq!(parse_bpb(&b), None);
    b[17..19].copy_from_slice(&16u16.to_le_bytes());
    assert!(parse_bpb(&b).is_some());
}

/// 极值但自洽的 BPB：保留区/FAT 份数/FAT 长/根目录项全取近上限——扇区算术
/// 不溢出（debug 构建溢出即 panic），簇数贴 FAT16 上界 65524 收、65525 拒。
#[test]
fn bpb_extreme_fields_do_not_overflow_and_stop_at_fat16_ceiling() {
    let mut b = [0u8; 512];
    b[510] = 0x55;
    b[511] = 0xAA;
    b[11..13].copy_from_slice(&512u16.to_le_bytes());
    b[13] = 128;
    b[14..16].copy_from_slice(&0xFFFFu16.to_le_bytes());
    b[16] = 0xFF;
    b[17..19].copy_from_slice(&0xFFF0u16.to_le_bytes()); // 65520 × 32B = 4095 扇区
    b[22..24].copy_from_slice(&0xFFFFu16.to_le_bytes());
    // 手算：FAT 区 65535 起；根目录 = 65535 + 255×65535 = 16_776_960；
    // 数据区 = 16_776_960 + 4095 = 16_781_055；65524 簇 × 128 扇区 = 8_387_072。
    let total = 16_781_055u32 + 128 * 65_524;
    b[32..36].copy_from_slice(&total.to_le_bytes());
    let g = parse_bpb(&b).unwrap();
    assert_eq!(
        (g.fat_sector, g.root_sector, g.root_secs, g.data_sector, g.cluster_count, g.fat_bits),
        (65_535, 16_776_960, 4_095, 16_781_055, 65_524, FatBits::Fat16)
    );
    assert_eq!(g.total, 25_168_127);
    b[32..36].copy_from_slice(&(total + 128).to_le_bytes());
    assert_eq!(parse_bpb(&b), None, "65525 簇 = FAT32 地界");
    b[32..36].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(parse_bpb(&b), None);
    // 16 位总扇区在场时优先（32 位字段随意）。
    b[19..21].copy_from_slice(&20u16.to_le_bytes());
    assert_eq!(parse_bpb(&b), None, "total=20 < 数据区起点");
}

/// 字段级变异 fuzz：从合法卷出发逐字段打成 0/1/上限/随机——凡被接受的几何
/// 必须自洽（段序、至少一根目录扇区与一簇、簇数落进判宽域、数据区在卷内）。
#[test]
fn bpb_field_mutation_fuzz_accepted_geometry_stays_well_formed() {
    let mut rng = Rng(0x2026_1207);
    let mut accepted = 0usize;
    for _ in 0..60_000 {
        let mut b = FX[..512].to_vec();
        for (off, len, max) in [
            (11usize, 2usize, 0xFFFFu64),
            (13, 1, 0xFF),
            (14, 2, 0xFFFF),
            (16, 1, 0xFF),
            (17, 2, 0xFFFF),
            (19, 2, 0xFFFF),
            (22, 2, 0xFFFF),
            (28, 4, 0xFFFF_FFFF),
            (32, 4, 0xFFFF_FFFF),
        ] {
            if rng.below(100) < 30 {
                let v = match rng.below(6) {
                    0 => 0,
                    1 => 1,
                    2 => max,
                    3 => rng.below(max + 1),
                    _ => rng.below(70_000), // 小值密集：簇数/数据区的边界都在小数
                };
                for k in 0..len {
                    b[off + k] = (v >> (8 * k)) as u8;
                }
            }
        }
        if rng.below(4) == 0 {
            b[510..512].copy_from_slice(&[rng.byte(), rng.byte()]); // 签名也撕
        }
        let Some(g) = parse_bpb(&b) else { continue };
        accepted += 1;
        assert!(g.reserved >= 1 && g.nfats >= 1 && g.fat_sz >= 1, "{g:?}");
        // 根区非空断言只对 12/16 位（FAT32 根在数据区链——形域断言在下方
        // match 的 Fat32 臂里）。
        if !matches!(g.fat_bits, FatBits::Fat32) {
            assert!(g.root_entries >= 1 && g.root_secs >= 1, "{g:?}");
        }
        assert_eq!(g.fat_sector, g.reserved as u32);
        if matches!(g.fat_bits, FatBits::Fat32) {
            assert!(g.fat_sector < g.data_sector, "{g:?}"); // 根区不在 FAT 后
        } else {
            assert!(g.fat_sector < g.root_sector && g.root_sector < g.data_sector, "{g:?}");
        }
        assert!(g.data_sector < g.total, "{g:?}");
        assert!(g.cluster_count >= 1, "{g:?}");
        let spc = g.spc as u32;
        assert!(g.data_sector + g.cluster_count * spc <= g.total, "{g:?}");
        assert!(g.data_sector + (g.cluster_count + 1) * spc > g.total, "{g:?}");
        match g.fat_bits {
            FatBits::Fat12 => assert!((1..4085).contains(&g.cluster_count), "{g:?}"),
            FatBits::Fat16 => assert!((4085..=65524).contains(&g.cluster_count), "{g:?}"),
            FatBits::Fat32 => {
                assert!(g.cluster_count >= 65525, "{g:?}");
                // FAT32 形：根项 0、根区 0、根簇链头在数据簇域内。
                assert_eq!(g.root_entries, 0, "{g:?}");
                assert_eq!(g.root_secs, 0, "{g:?}");
                assert!(g.root_cluster >= 2 && g.root_cluster < 2 + g.cluster_count, "{g:?}");
                assert!(g.fat_sector < g.data_sector, "{g:?}");
            }
        }
    }
    assert!(accepted > 1000, "样本里要有足量合法 BPB，否则上面的断言是空话（{accepted}）");
}

/// `parse_bpb` 不读的字节（引导代码、媒体描述符、驱动器数、fstype 串……）怎么
/// 撕都不改判定。
#[test]
fn bpb_bytes_outside_the_read_set_do_not_affect_the_verdict() {
    let mut rng = Rng(0xB0B);
    let want = parse_bpb(&FX[..512]);
    assert!(want.is_some());
    let read = |i: usize| (11..=20).contains(&i) || (22..=23).contains(&i) || (28..=35).contains(&i) || i >= 510;
    for _ in 0..3_000 {
        let mut b = FX[..512].to_vec();
        for i in 0..512 {
            if !read(i) && rng.below(4) == 0 {
                b[i] = rng.byte();
            }
        }
        assert_eq!(parse_bpb(&b), want);
    }
}

/// 整扇区随机字节（半数强盖签名，走到字段判定）与全零/全 0xFF/截短输入：
/// 不 panic，凡被接受者必是良形。
#[test]
fn bpb_random_sectors_never_panic() {
    let mut rng = Rng(0x5EED);
    for i in 0..30_000 {
        let mut b = [0u8; 512];
        for x in b.iter_mut() {
            *x = rng.byte();
        }
        if i % 2 == 0 {
            b[510] = 0x55;
            b[511] = 0xAA;
        }
        if let Some(g) = parse_bpb(&b) {
            assert!(g.cluster_count >= 1 && g.root_entries >= 1 && g.data_sector < g.total);
        }
    }
    assert_eq!(parse_bpb(&[0u8; 512]), None);
    assert_eq!(parse_bpb(&[0xFFu8; 512]), None);
    assert_eq!(parse_bpb(&FX[..511]), None);
    assert_eq!(parse_bpb(&[]), None);
}

// ---- 目录项 --------------------------------------------------------------

/// 穷举首字节 256 × attr 256 × 六种（首簇, size）组合：分类逐个对 oracle。
#[test]
fn dir_entry_exhaustive_first_attr_cluster_size_matches_contract() {
    for first in 0..=255u8 {
        for attr in 0..=255u8 {
            for &(c, s) in &[(0u16, 0u32), (0, 1), (1, 0), (2, 0), (2, 1), (0xFFFF, 0)] {
                let mut e = [0u8; 32];
                e[0] = first;
                e[11] = attr;
                e[26..28].copy_from_slice(&c.to_le_bytes());
                e[28..32].copy_from_slice(&s.to_le_bytes());
                assert_eq!(dir_entry(&e), oracle_dir(&e), "first={first:#x} attr={attr:#x} c={c} s={s}");
            }
        }
    }
    // 卷标位与别的位混置的畸形项：不是文件——此前除 0x08/0x0F 外全按文件解。
    for attr in [0x09u8, 0x18, 0x28, 0x38, 0x0C] {
        assert_eq!(dir_entry(&entry(b"VOLUMELABEL", attr, 2, 0)), Some(DirKind::Skip), "attr={attr:#x}");
    }
    for len in [0usize, 1, 31, 33, 64] {
        assert_eq!(dir_entry(&vec![0x41u8; len]), None, "len={len}");
    }
}

/// rmdir 的「空目录」判据与 readdir 的「可列项」判据必须同口径：一条目录项
/// （除 `.`/`..` 外）要么两边都算活动项，要么两边都不算——否则列得出来的
/// 目录删得掉。
#[test]
fn dir_cluster_is_empty_agrees_with_dir_entry_on_every_attribute_byte() {
    for attr in 0..=255u8 {
        for first in [b'A', b'.', 0x05] {
            let mut buf = vec![0u8; 128];
            buf[..32].copy_from_slice(&entry(b"X          ", attr, 2, 0));
            buf[0] = first;
            let dot = &buf[..11] == &fat11(b".")[..]; // `.` 自身项：列目录时另按名跳过
            let listed = !dot && matches!(dir_entry(&buf[..32]), Some(DirKind::File(_)) | Some(DirKind::Dir(_)));
            assert_eq!(dir_cluster_is_empty(&buf), !listed, "attr={attr:#x} first={first:#x}");
        }
    }
    // `.` / `..` 与删除项不算活动项；终结项之后不看；空表/残尾也空。
    let mut buf = vec![0u8; 128];
    init_dir_cluster(&mut buf, 7, 0, FatBits::Fat12).unwrap();
    assert!(dir_cluster_is_empty(&buf));
    buf[64] = 0xE5;
    assert!(dir_cluster_is_empty(&buf));
    assert!(dir_cluster_is_empty(&[]));
    assert!(dir_cluster_is_empty(&[0xE5; 40]));
}

// ---- 8.3 显示名与目录扫描 -----------------------------------------------

/// 编不出「能进分隔符协议」的显示名的项：名域带 NUL（READDIR 面的分隔符）、
/// 域内空格（LIST 面的分隔符）、基名全空格——此前原样透传：空名/带 NUL 的名
/// 进不了页（`DirPage::push` 拒收 → 扫描当成页满、永远卡在同一项），带空格的
/// 名把 LIST 行撕成两项。全部 None（编不出就拒绝）。
#[test]
fn fat11_display_refuses_names_that_carry_or_empty_a_separator() {
    let mut out = [0u8; 12];
    for bad in bad_names() {
        assert_eq!(fat11_display(&bad, &mut out), None, "{bad:?}");
    }
    // 首字节就是 NUL：在目录表里它是终结项，作名同样编不出。
    assert_eq!(fat11_display(&fat11(b"\0BCDEFGH"), &mut out), None);
    // 规整名照旧：含规范许可而写侧不产的字符（`~` `+`、OEM 高位字节）。
    for (n11, disp) in [
        (b"HELLO   TXT", &b"HELLO.TXT"[..]),
        (b"README     ", &b"README"[..]),
        (b".          ", &b"."[..]),
        (b"..         ", &b".."[..]),
        (b"A       1  ", &b"A.1"[..]),
        (b"12345678ABC", &b"12345678.ABC"[..]),
        (b"FOO~1   TXT", &b"FOO~1.TXT"[..]),
        (b"A+B     C  ", &b"A+B.C"[..]),
        (b"\x80NAME   TXT", &b"\x80NAME.TXT"[..]),
    ] {
        let n = fat11_display(n11, &mut out).unwrap_or_else(|| panic!("{n11:?} 应编得出"));
        assert_eq!(&out[..n], disp);
    }
}

/// 一个目录段里混着坏名项：坏项跳过且不占项序，好项照常进页、扫描走到终结项
/// ——不再把坏名项当成「页满」卡住。
#[test]
fn dir_scan_skips_malformed_names_instead_of_stalling_the_page() {
    let mut seg = vec![0u8; 1024];
    let bads = bad_names();
    for (i, n) in bads.iter().enumerate() {
        encode_file_entry(n, 2, 5, slot(&mut seg, i), FatBits::Fat12).unwrap();
    }
    let (one, two) = (bads.len(), bads.len() + 1); // 紧接在坏名项之后
    encode_file_entry(b"ONE        ", 2, 1, slot(&mut seg, one), FatBits::Fat12).unwrap();
    encode_dir_entry(b"TWO        ", 3, slot(&mut seg, two), FatBits::Fat12).unwrap();
    let mut names = [0u8; DIR_PAGE_MAX];
    let mut ty = [0u8; DIR_PAGE_MAX_CNT];
    let mut page = DirPage::new(&mut names, &mut ty);
    let mut skip = 0usize;
    let r = dir_scan(&seg, &mut skip, None, &mut |n, d| page.push(n, if d { TYPE_DIR } else { TYPE_FILE }));
    assert_eq!((r, skip, page.count()), (DirScan::End, 0, 2));
    assert_eq!(page.names(), &b"ONE\0TWO"[..]);
    assert_eq!(page.types(), &[TYPE_FILE, TYPE_DIR]);
    let mut reply = [0u8; 256];
    assert!(berry_fsproto::encode_reply_dir(&mut reply, 7, page.names(), page.types(), false).is_some());
    // 坏名项不占项序：从第 1 个可见项起 = 只列 TWO。
    let mut got = Vec::new();
    let mut skip = 1usize;
    let r = dir_scan(&seg, &mut skip, None, &mut |n, d| {
        got.push((n.to_vec(), d));
        true
    });
    assert_eq!((r, skip), (DirScan::End, 0));
    assert_eq!(got, vec![(b"TWO".to_vec(), true)]);
    // 坏名项排在终结项之后：照旧不看（终结项先于它们出现）。
    seg[5 * 32] = 0;
    let mut got = 0usize;
    assert_eq!(dir_scan(&seg, &mut 0, None, &mut |_, _| {
        got += 1;
        true
    }), DirScan::End);
    assert_eq!(got, 0);
}

/// 传输安全性质：任意字节进、`dir_scan` 出的每个名都非空、不含 NUL、不含空格
/// （两张列目录面的分隔符）、不过 12 字节。
#[test]
fn dir_scan_never_emits_a_name_carrying_a_separator() {
    let mut rng = Rng(0xD15C);
    let mut emitted = 0usize;
    for i in 0..20_000 {
        let mut seg = vec![0u8; if i % 3 == 0 { 2048 } else { 512 + 37 * (i % 5) as usize }];
        for x in seg.iter_mut() {
            *x = rng.byte();
        }
        let mut skip = rng.below(4) as usize;
        let r = dir_scan(&seg, &mut skip, None, &mut |n, _| {
            emitted += 1;
            assert!(!n.is_empty() && n.len() <= 12, "{n:?}");
            assert!(!n.contains(&0) && !n.contains(&b' '), "{n:?}");
            true
        });
        assert!(matches!(r, DirScan::Continue | DirScan::End));
    }
    assert!(emitted > 500, "样本里要有足量出项（{emitted}），否则断言是空话");
}

// ---- 目录表基元与 MBR ---------------------------------------------------

/// 任意长度（含非整项残尾）× 越界/极大项序：不 panic，越界拒且不动表。
#[test]
fn dir_table_primitives_never_panic_on_odd_lengths_and_huge_indices() {
    let e = [0x41u8; 32];
    for len in 0..=130usize {
        let mut buf = vec![0xA5u8; len];
        let n = len / 32;
        match dir_free_slot(&buf) {
            DirSlot::Reuse(i) | DirSlot::Fresh(i) => assert!(i < n, "len={len}"),
            DirSlot::Full => {}
        }
        assert_eq!(dir_find(&buf, b"A          "), None);
        assert_eq!(dir_find(&buf, &[0xA5u8; 11]).is_some(), n > 0, "len={len}");
        assert_eq!(dir_entries(len), n);
        for idx in [0usize, 1, n, n + 1, usize::MAX - 1, usize::MAX] {
            let before = buf.clone();
            assert_eq!(dir_put_entry(&mut buf, idx, &e), idx < n, "len={len} idx={idx}");
            assert_eq!(dir_mark_deleted(&mut buf, idx), idx < n, "len={len} idx={idx}");
            if idx >= n {
                assert_eq!(buf, before, "越界不动表");
            }
        }
    }
    // 残尾恰是 0xE5 / 0x00 也不算槽。
    assert_eq!(dir_free_slot(&[0xE5; 31]), DirSlot::Full);
    assert_eq!(dir_free_slot(&[0u8; 31]), DirSlot::Full);
}

/// 4 槽 × 256 个类型字节穷举：只有 0x01/0x04/0x06/0x0E 且 LBA 与扇区数非零才命中。
#[test]
fn mbr_fat_lba_exhaustive_type_sweep() {
    for slot in 0..4 {
        let o = 446 + slot * 16;
        for t in 0..=255u8 {
            for &(lba, secs) in &[(16u32, 100u32), (0, 100), (16, 0), (0, 0), (u32::MAX, u32::MAX)] {
                let mut mbr = [0u8; 512];
                mbr[510] = 0x55;
                mbr[511] = 0xAA;
                mbr[o + 4] = t;
                mbr[o + 8..o + 12].copy_from_slice(&lba.to_le_bytes());
                mbr[o + 12..o + 16].copy_from_slice(&secs.to_le_bytes());
                let want = matches!(t, 0x01 | 0x04 | 0x06 | 0x0E).then_some(lba).filter(|_| lba > 0 && secs > 0);
                assert_eq!(mbr_fat_lba(&mbr), want, "slot={slot} type={t:#x} lba={lba} secs={secs}");
            }
        }
    }
    for sig in [(0x55u8, 0x00u8), (0x00, 0xAA), (0xAA, 0x55), (0x00, 0x00)] {
        let mut mbr = [0u8; 512];
        mbr[446 + 4] = 0x06;
        mbr[446 + 8..446 + 12].copy_from_slice(&16u32.to_le_bytes());
        mbr[446 + 12..446 + 16].copy_from_slice(&100u32.to_le_bytes());
        mbr[510] = sig.0;
        mbr[511] = sig.1;
        assert_eq!(mbr_fat_lba(&mbr), None, "签名 {sig:?} 下有 FAT 槽也不认");
    }
}

/// 新建子目录首簇：`..` 的父簇须是 0（父是根）或本宽域内的簇——此前不验，
/// 越域值被静默截成 16 位写盘、保留簇 1 照写（读侧 `dir_entry` 认不回）。
#[test]
fn init_dir_cluster_validates_parent_cluster_before_touching_buffer() {
    let mut buf = vec![0xEEu8; 64];
    assert_eq!(init_dir_cluster(&mut buf, 2, 1, FatBits::Fat12), None);
    assert_eq!(init_dir_cluster(&mut buf, 2, 0xFF7, FatBits::Fat12), None);
    assert_eq!(init_dir_cluster(&mut buf, 2, 0x1_0000, FatBits::Fat16), None);
    assert_eq!(init_dir_cluster(&mut buf, 2, 0xFFF7, FatBits::Fat16), None);
    assert_eq!(buf, vec![0xEEu8; 64], "拒了就不动缓冲");
    for &(parent, bits, want) in &[(0u32, FatBits::Fat12, 0u16), (2, FatBits::Fat12, 2), (0xFF6, FatBits::Fat12, 0xFF6), (0xFFF6, FatBits::Fat16, 0xFFF6)] {
        init_dir_cluster(&mut buf, 2, parent, bits).unwrap();
        assert_eq!(&buf[58..60], &want.to_le_bytes(), "parent={parent}");
    }
}

/// 路径键 fuzz：凡被接受必 1..=8 段、每段可折回 11 字节名（与写侧同域）。
#[test]
fn parse_fat_path_random_inputs_keep_round_trip_property() {
    let mut rng = Rng(0xBA7A);
    let alphabet = [b'A', b'0', b'.', b'9', 0u8, b'B', b'C', 0u8];
    let mut ok = 0usize;
    for _ in 0..30_000 {
        let len = rng.below(14) as usize;
        let path: Vec<u8> = (0..len).map(|_| alphabet[rng.below(alphabet.len() as u64) as usize]).collect();
        let mut segs = [[0u8; 11]; FAT_PATH_SEGS_MAX];
        if let Some(n) = parse_fat_path(&path, &mut segs) {
            ok += 1;
            assert!((1..=FAT_PATH_SEGS_MAX).contains(&n));
            for (seg, got) in path.split(|&b| b == 0).zip(&segs[..n]) {
                assert_eq!(name_to_fat11(seg).as_ref(), Some(got));
            }
        }
    }
    assert!(ok > 2000, "样本里要有足量被接受的路径（{ok}）");
}

/// 极值 `cluster_count` 与短 FAT 切片：`count_free_clusters` / `find_free_cluster`
/// 不得因 `2 + cluster_count` 溢出 panic（debug）或静默回绕成 `Some(0)`（release），
/// 也不得在短切片上拿极大 `cluster_count` 空转数十亿次。
#[test]
fn cluster_count_extremes_never_panic_wrap_or_spin() {
    let fat_full = [0xFFu8; 32];
    for bits in [FatBits::Fat12, FatBits::Fat16] {
        // 溢出边界（u32::MAX - 1、u32::MAX）：绝不 panic，也不静默回绕成 Some(0)。
        for cc in [u32::MAX - 1, u32::MAX] {
            assert_eq!(count_free_clusters(&fat_full, cc, bits), None, "{bits:?} cc={cc}");
            assert_eq!(find_free_cluster(&fat_full, 2, cc, bits), None, "{bits:?} cc={cc}");
            // 全零 FAT 的首簇（2 号）就是空的——域再大也该立刻找到它，而不是回绕成空区间回 None。
            assert_eq!(find_free_cluster(&[0u8; 32], 2, cc, bits), Some(2), "{bits:?} 零表 cc={cc}");
        }
        // 非溢出极大值（u32::MAX - 2）配短切片：须瞬间返回，不空转 40 亿次。
        assert_eq!(find_free_cluster(&fat_full, 2, u32::MAX - 2, bits), None);
        assert_eq!(count_free_clusters(&fat_full, u32::MAX - 2, bits), None);
        // from = u32::MAX 也不溢出。
        assert_eq!(find_free_cluster(&[0u8; 32], u32::MAX, 10, bits), None);
    }

    // 对切片长度 0..=40 逐档对拍：把切片里「最后一个能被 fat_entry 合法读出的簇」置 Free，
    // 其余全占满，find_free_cluster(from=2, cc=100) 必须精确找到它（验证上界钳位零误裁）。
    for bits in [FatBits::Fat12, FatBits::Fat16] {
        for len in 0..=40usize {
            let mut buf = vec![0xFFu8; len];
            // 找出切片里最后一个 fat_entry 认得出的簇号。
            let mut last_valid: Option<u32> = None;
            for c in 2..100u32 {
                if fat_entry(&buf, c, bits).is_some() {
                    last_valid = Some(c);
                }
            }
            assert_eq!(find_free_cluster(&buf, 2, 100, bits), None, "全占满 len={len} {bits:?}");
            if let Some(c) = last_valid {
                fat_set(&mut buf, c, 0, bits).unwrap();
                assert_eq!(
                    find_free_cluster(&buf, 2, 100, bits),
                    Some(c),
                    "len={len} {bits:?} 须找到末合法簇 {c}"
                );
                assert_eq!(
                    find_free_cluster(&buf, 2, u32::MAX - 2, bits),
                    Some(c),
                    "len={len} {bits:?} 极大 cc 同样须找到末合法簇 {c}"
                );
            }
        }
    }
}
