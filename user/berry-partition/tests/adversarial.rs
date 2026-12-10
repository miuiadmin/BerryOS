//! berry-partition 对抗边界测试（2026-12-07 P0 急单 URG-20261207-040514-91d0ad）。
//!
//! 断电/畸形盘面下 GPT/MBR 解析的黑盒钉板：**不 panic、读盘面有界、病态域
//! loud 拒**。与 `src/lib.rs` 内联单测的分界——那边钉合法布局，这边只打
//! 非法域：槽位类型穷举、头字段极值扫描、条目区越表、随机镜像、读盘中途
//! 失败、块长扫描。只走公开 API；期望值按模块文档的契约手写。

use berry_partition::*;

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
}

fn blank(blocks: usize, bs: usize) -> Vec<u8> {
    vec![0u8; blocks * bs]
}

fn stamp(img: &mut [u8]) {
    img[510] = 0x55;
    img[511] = 0xAA;
}

fn mbr(img: &mut [u8], slot: usize, ptype: u8, lba: u32, sectors: u32) {
    let o = MBR_TABLE_OFF + slot * 16;
    img[o + 4] = ptype;
    img[o + 8..o + 12].copy_from_slice(&lba.to_le_bytes());
    img[o + 12..o + 16].copy_from_slice(&sectors.to_le_bytes());
}

/// 盖 protective MBR + GPT 头（条目区自 `entry_lba` 起；签名恒对）。
fn gpt(img: &mut [u8], bs: usize, entry_lba: u64, n: u32, esize: u32) {
    stamp(img);
    mbr(img, 0, MBR_TYPE_GPT_PROTECTIVE, 1, 33);
    let h = bs;
    img[h..h + 8].copy_from_slice(GPT_SIGNATURE);
    img[h + 24..h + 32].copy_from_slice(&1u64.to_le_bytes());
    img[h + 72..h + 80].copy_from_slice(&entry_lba.to_le_bytes());
    img[h + 80..h + 84].copy_from_slice(&n.to_le_bytes());
    img[h + 84..h + 88].copy_from_slice(&esize.to_le_bytes());
}

fn gpt_entry(img: &mut [u8], bs: usize, entry_lba: usize, i: usize, tag: u8, first: u64, last: u64) {
    let o = entry_lba * bs + i * GPT_ENTRY_SIZE;
    img[o..o + 16].copy_from_slice(&[tag; 16]);
    img[o + 32..o + 40].copy_from_slice(&first.to_le_bytes());
    img[o + 40..o + 48].copy_from_slice(&last.to_le_bytes());
}

fn part(index: u32, kind: PartitionKind, first: u64, last: u64, name: Option<&str>) -> Partition {
    Partition { index, kind, first_lba: first, last_lba: last, name: name.map(str::to_string) }
}

/// 解析并记录读盘序列；`fail_at` = 第几次读失败（数自 1 起）。reader 自己做
/// 乘加溢出防护与镜像界检查（vblk 消费侧同款：LBA 越盘容即 Reader）。
fn parse_tracked(img: &[u8], bs: u64, fail_at: Option<usize>) -> (Result<Vec<Partition>>, Vec<u64>) {
    let mut reads = Vec::new();
    let r = parse(
        |lba, buf| -> Result<()> {
            reads.push(lba);
            if fail_at == Some(reads.len()) {
                return Err(Error::Reader);
            }
            let off = lba.checked_mul(bs).and_then(|v| usize::try_from(v).ok()).ok_or(Error::Reader)?;
            let end = off.checked_add(buf.len()).filter(|&e| e <= img.len()).ok_or(Error::Reader)?;
            buf.copy_from_slice(&img[off..end]);
            Ok(())
        },
        bs,
    );
    (r, reads)
}

// ---- MBR 面 --------------------------------------------------------------

/// 4 槽 × 256 个类型字节穷举：0 = 空槽、0xEE = 转 GPT（头缺签名即拒）、其余
/// 一律是 MBR 分区（含扩展分区类型——教学面直式布局不跟链）。
#[test]
fn mbr_every_type_byte_in_every_slot() {
    for slot in 0..MBR_SLOTS {
        for t in 0..=255u8 {
            let mut img = blank(4, 512);
            stamp(&mut img);
            mbr(&mut img, slot, t, 2048, 4096);
            let got = parse_tracked(&img, 512, None).0;
            if t == 0 {
                assert_eq!(got.unwrap(), vec![], "slot={slot}");
            } else if t == MBR_TYPE_GPT_PROTECTIVE {
                assert_eq!(got, Err(Error::BadGptSignature), "slot={slot}");
            } else {
                assert_eq!(
                    got.unwrap(),
                    vec![part(slot as u32 + 1, PartitionKind::Mbr(t), 2048, 2048 + 4096 - 1, None)],
                    "slot={slot} type={t:#x}"
                );
            }
        }
    }
}

/// LBA 0 / 扇区数 0：哪个槽都拒（后面槽位合法也不救），错误带槽位号。
#[test]
fn mbr_zero_lba_or_sectors_rejected_whichever_slot() {
    for slot in 0..MBR_SLOTS {
        for &(lba, secs) in &[(0u32, 1u32), (100, 0), (0, 0)] {
            let mut img = blank(1, 512);
            stamp(&mut img);
            mbr(&mut img, slot, 0x0B, lba, secs);
            mbr(&mut img, (slot + 1) % 4, 0x83, 500, 500);
            assert_eq!(
                parse_tracked(&img, 512, None).0,
                Err(Error::BadEntrySpan { index: slot as u32 + 1, first_lba: lba as u64, last_lba: lba as u64 }),
                "slot={slot}"
            );
        }
    }
}

/// 32 位极值：尾 LBA = first + sectors − 1 在 u64 里不回绕。
#[test]
fn mbr_extreme_values_do_not_wrap() {
    let mut img = blank(1, 512);
    stamp(&mut img);
    mbr(&mut img, 0, 0x83, u32::MAX, u32::MAX);
    mbr(&mut img, 1, 0x06, 1, u32::MAX);
    assert_eq!(
        parse_tracked(&img, 512, None).0.unwrap(),
        vec![
            part(1, PartitionKind::Mbr(0x83), 0xFFFF_FFFF, 0x1_FFFF_FFFD, None),
            part(2, PartitionKind::Mbr(0x06), 1, 0xFFFF_FFFF, None),
        ]
    );
}

// ---- GPT 面 --------------------------------------------------------------

/// 头字段极值扫描（my_lba × entry_lba × num_entries × entry_size = 720 组）：
/// 不 panic；拒因按文档次序（my_lba → entry_size → num_entries → entry_lba）；
/// 头合法后读盘面只有条目区，镜像不够即 Reader。
#[test]
fn gpt_header_field_sweep_never_panics_and_rejects_in_documented_order() {
    let my = [0u64, 1, 2, u64::MAX];
    let el = [0u64, 1, 2, 33, u64::MAX - 1, u64::MAX];
    let n = [0u32, 1, 4, GPT_ENTRIES_MAX, GPT_ENTRIES_MAX + 1, u32::MAX];
    let esize = [0u32, 64, 127, 128, 129, u32::MAX];
    for &m in &my {
        for &e in &el {
            for &c in &n {
                for &s in &esize {
                    let mut img = blank(40, 512);
                    gpt(&mut img, 512, e, c, s);
                    img[512 + 24..512 + 32].copy_from_slice(&m.to_le_bytes());
                    let (got, reads) = parse_tracked(&img, 512, None);
                    let bytes = u64::from(c) * GPT_ENTRY_SIZE as u64;
                    let blocks = (bytes + 511) / 512; // 条目区块数（向上取整）
                    let want: Result<Vec<Partition>> = if m != 1 {
                        Err(Error::BadMyLba(m))
                    } else if s != GPT_ENTRY_SIZE as u32 {
                        Err(Error::BadEntrySize(s))
                    } else if c == 0 || c > GPT_ENTRIES_MAX {
                        Err(Error::TooManyEntries(c))
                    } else if e < 2 || e.checked_add(blocks).is_none() {
                        Err(Error::BadHeaderLba(e))
                    } else if 40 <= e + blocks {
                        Err(Error::Reader)
                    } else {
                        Ok(vec![])
                    };
                    assert_eq!(got, want, "my={m} entry_lba={e} n={c} esize={s}");
                    assert!(reads.len() <= 2 + 128, "读盘面有界：{reads:?}");
                }
            }
        }
    }
}

/// 读盘序列恰是 LBA0、LBA1 加条目区（向上取整到整块）——病态头撑不大读取面。
#[test]
fn gpt_reads_are_exactly_mbr_header_and_entry_area() {
    for &(bs, n, blocks) in &[
        (512u64, 1u32, 1u64),
        (512, 4, 1),
        (512, 5, 2),
        (512, 128, 32),
        (512, 129, 33),
        (512, 512, 128),
        (1024, 8, 1),
        (1024, 9, 2),
        (4096, 32, 1),
        (4096, 33, 2),
        (4096, 128, 4),
        (65536, 512, 1),
    ] {
        let mut img = blank(2 + blocks as usize, bs as usize);
        gpt(&mut img, bs as usize, 2, n, GPT_ENTRY_SIZE as u32);
        let (got, reads) = parse_tracked(&img, bs, None);
        assert_eq!(got.unwrap(), vec![]);
        let expect: Vec<u64> = [0, 1].into_iter().chain(2..2 + blocks).collect();
        assert_eq!(reads, expect, "bs={bs} n={n}");
    }
}

/// 条目不得覆盖表区（protective MBR、GPT 头、条目区）：首 LBA 落在条目区尾
/// 之前即拒——此前只拒 0，「自 LBA1 起」的分区把 GPT 头划进了数据域。
#[test]
fn gpt_entries_overlapping_the_table_area_rejected() {
    // 128 条 × 512B：条目区 LBA2..=33。LBA1（头）、2、33（条目区内）拒，34 收。
    let mut img = blank(40, 512);
    gpt(&mut img, 512, 2, 128, 128);
    for first in [1u64, 2, 33] {
        gpt_entry(&mut img, 512, 2, 0, 1, first, 100);
        assert_eq!(parse_tracked(&img, 512, None).0, Err(Error::BadEntrySpan { index: 1, first_lba: first, last_lba: 100 }));
    }
    gpt_entry(&mut img, 512, 2, 0, 1, 34, 100);
    assert_eq!(parse_tracked(&img, 512, None).0.unwrap(), vec![part(1, PartitionKind::Gpt([1; 16]), 34, 100, None)]);
    // 4KiB 块 128 条：条目区 LBA2..=5。
    let mut img = blank(8, 4096);
    gpt(&mut img, 4096, 2, 128, 128);
    gpt_entry(&mut img, 4096, 2, 3, 1, 5, 99);
    assert_eq!(parse_tracked(&img, 4096, None).0, Err(Error::BadEntrySpan { index: 4, first_lba: 5, last_lba: 99 }));
    gpt_entry(&mut img, 4096, 2, 3, 1, 6, 99);
    assert_eq!(parse_tracked(&img, 4096, None).0.unwrap(), vec![part(4, PartitionKind::Gpt([1; 16]), 6, 99, None)]);
    // 4KiB 块 4 条（512B，只占 LBA2 一角）：条目区按整块算，仍是 LBA2。
    let mut img = blank(4, 4096);
    gpt(&mut img, 4096, 2, 4, 128);
    gpt_entry(&mut img, 4096, 2, 0, 1, 2, 99);
    assert_eq!(parse_tracked(&img, 4096, None).0, Err(Error::BadEntrySpan { index: 1, first_lba: 2, last_lba: 99 }));
    gpt_entry(&mut img, 4096, 2, 0, 1, 3, 99);
    assert_eq!(parse_tracked(&img, 4096, None).0.unwrap(), vec![part(1, PartitionKind::Gpt([1; 16]), 3, 99, None)]);
    // 条目区挪到 LBA10（4 条 = 512B = 恰一块）：首 LBA 10 拒、11 收。
    let mut img = blank(14, 512);
    gpt(&mut img, 512, 10, 4, 128);
    gpt_entry(&mut img, 512, 10, 0, 1, 10, 50);
    assert_eq!(parse_tracked(&img, 512, None).0, Err(Error::BadEntrySpan { index: 1, first_lba: 10, last_lba: 50 }));
    gpt_entry(&mut img, 512, 10, 0, 1, 11, 50);
    assert_eq!(parse_tracked(&img, 512, None).0.unwrap(), vec![part(1, PartitionKind::Gpt([1; 16]), 11, 50, None)]);
}

/// 名域 72B 填满 36 个 UTF-16 单元无 NUL：36 字符全长；孤立代理折 U+FFFD；
/// 首 NUL = 空名。
#[test]
fn gpt_name_decoding_full_field_and_lone_surrogates() {
    let mut img = blank(4, 512);
    gpt(&mut img, 512, 2, 1, 128);
    gpt_entry(&mut img, 512, 2, 0, 1, 40, 80);
    let o = 2 * 512;
    for k in 0..36u16 {
        img[o + 56 + 2 * usize::from(k)..o + 58 + 2 * usize::from(k)].copy_from_slice(&(0x0041 + k).to_le_bytes());
    }
    let name = parse_tracked(&img, 512, None).0.unwrap().remove(0).name.unwrap();
    assert_eq!(name.chars().count(), 36);
    assert_eq!((name.chars().next(), name.chars().last()), (Some('A'), Some('d'))); // 0x41 + 35 = 'd'
    for (units, want) in [
        (&[0xD800u16][..], Some("\u{FFFD}")),
        (&[0xDC00][..], Some("\u{FFFD}")),
        (&[0xD83D, 0xDE00][..], Some("\u{1F600}")),
        (&[0][..], None),
        (&[0x0041, 0xD800][..], Some("A\u{FFFD}")),
    ] {
        img[o + 56..o + 128].fill(0);
        for (k, u) in units.iter().enumerate() {
            img[o + 56 + 2 * k..o + 58 + 2 * k].copy_from_slice(&u.to_le_bytes());
        }
        assert_eq!(parse_tracked(&img, 512, None).0.unwrap()[0].name.as_deref(), want, "units={units:?}");
    }
}

/// 随机镜像（随机 MBR / 保护条 + 随机头 / 合法头 + 随机条目区）不 panic：
/// 拒因必在文档枚举内；收下的分区首 ≤ 尾、槽位号严格升序。
#[test]
fn random_images_never_panic_and_partitions_stay_ordered() {
    let mut rng = Rng(0x6A7B);
    for i in 0..6_000 {
        let mut img = vec![0u8; 40 * 512];
        for b in img.iter_mut() {
            *b = rng.byte();
        }
        img[510] = 0x55;
        img[511] = 0xAA;
        match i % 3 {
            0 => {}
            1 => img[MBR_TABLE_OFF + 4] = MBR_TYPE_GPT_PROTECTIVE,
            _ => gpt(&mut img, 512, 2, 8, 128),
        }
        match parse_tracked(&img, 512, None).0 {
            Ok(ps) => {
                let mut last = 0u32;
                for p in &ps {
                    assert!(p.first_lba > 0 && p.first_lba <= p.last_lba, "{p:?}");
                    assert!(p.index > last, "{p:?}");
                    last = p.index;
                }
            }
            Err(e) => assert!(
                matches!(
                    e,
                    Error::BadEntrySpan { .. }
                        | Error::BadGptSignature
                        | Error::BadMyLba(_)
                        | Error::BadEntrySize(_)
                        | Error::TooManyEntries(_)
                        | Error::BadHeaderLba(_)
                        | Error::Reader
                ),
                "{e}"
            ),
        }
    }
}

/// 任一次读失败都透传成 Reader，不被吞成「空表」；块长越带一次读都不发生。
#[test]
fn reader_failure_on_any_read_is_propagated() {
    let mut img = blank(4, 512);
    gpt(&mut img, 512, 2, 8, 128);
    gpt_entry(&mut img, 512, 2, 0, 1, 40, 80);
    assert_eq!(parse_tracked(&img, 512, None).0.map(|p| p.len()), Ok(1));
    for fail_at in 1..=3 {
        assert_eq!(parse_tracked(&img, 512, Some(fail_at)).0, Err(Error::Reader), "fail_at={fail_at}");
    }
    let mut m = blank(1, 512);
    stamp(&mut m);
    mbr(&mut m, 0, 0x83, 100, 10);
    assert_eq!(parse_tracked(&m, 512, Some(1)).0, Err(Error::Reader));
    for bs in [511u64, 65_537, 0, u64::MAX] {
        assert_eq!(parse_tracked(&img, bs, None), (Err(Error::BadBlockSize(bs)), vec![]));
    }
}

/// 块长扫描（带外沿与 128 的整除性）：越带 → 读盘前拒；带内不整除 128 →
/// 读完 LBA0 即拒（不碰 LBA1）；合法 → 走到头签名。
#[test]
fn block_size_sweep_checks_range_then_multiple_of_128_before_header_read() {
    for bs in (500u64..=700).chain(65_530..=65_540) {
        let mut img = vec![0u8; 3 * bs as usize];
        stamp(&mut img);
        mbr(&mut img, 0, MBR_TYPE_GPT_PROTECTIVE, 1, 33);
        let (got, reads) = parse_tracked(&img, bs, None);
        if !(BLOCK_SIZE_MIN..=BLOCK_SIZE_MAX).contains(&bs) {
            assert_eq!((got, reads.len()), (Err(Error::BadBlockSize(bs)), 0), "bs={bs}");
        } else if bs % GPT_ENTRY_SIZE as u64 != 0 {
            assert_eq!((got, reads.len()), (Err(Error::BadBlockSize(bs)), 1), "bs={bs}");
        } else {
            assert_eq!((got, reads), (Err(Error::BadGptSignature), vec![0, 1]), "bs={bs}");
        }
    }
}
