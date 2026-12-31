//! fsmgr FAT 层的宿主挂具：真 `fat.rs` + 假内核（fake-sys）+ 同步假 vblk。
//!
//! oracle 独立手写（本文件后半的 `Geo` / `root_entries` / `chain` / `read_file`）：
//! 只按 FAT 规范的字节偏移读盘，不经 berry-fatfs——盘面写得对不对由它说了算。

use berry_fsproto::{
    parse_reply_dir, parse_reply_get, parse_reply_list, parse_reply_stat, parse_reply_statfs,
    DirPage, Req, CHUNK, DIR_PAGE_MAX,
    DIR_PAGE_MAX_CNT, ST_BAD, ST_BUSY, ST_CONFLICT, ST_EXISTS, ST_FULL, ST_NOEMPTY, ST_NOENT,
    ST_OK, TYPE_DIR, TYPE_FILE,
};
use berry_fstree::Tree;
use fat_host::dispatch;
use fat_host::fat::{self, GetRes, StageRes};
use fat_host::fat::{FatList, FatStat, FatStatfs};

/// FAT16 共识基准（mkfat --fixture16；bps 512 / spc 4 / 根 16 项 / 4096 簇；卷自 LBA0 起）。
const FX16: &[u8] = include_bytes!("../../../../../berry-fatfs/tests/volume_fixture_fat16.bin");

// ————————————————————— oracle —————————————————————

#[derive(Clone, Copy)]
struct Geo {
    fat_off: usize,
    fat_sz: usize,
    root_off: usize,
    root_entries: usize,
    data_off: usize,
    clus_bytes: usize,
    /// 簇号域上界（开区间）：2 + 簇数。
    max: u32,
    /// FAT 位宽（12 / 16——按簇数分：< 4085 是 FAT12）。
    bits: u8,
}

fn u16le(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes([b[at], b[at + 1]]) as usize
}

fn u32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

// 卷的 BPB 扇区在盘上的字节偏移（FAT16 基准盘是超级软盘形：0；FAT12 传统盘：LBA16）。
thread_local! {
    static VOL_BASE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn vol_base() -> usize {
    VOL_BASE.with(|b| b.get())
}

fn set_vol_base(at: usize) {
    VOL_BASE.with(|b| b.set(at));
}

/// 手写 BPB 解析（FAT 规范偏移）——BPB 在盘上 `vol_base()` 处，各区的偏移都从盘头算。
fn geo(d: &[u8]) -> Geo {
    let base = vol_base();
    let bps = u16le(d, base + 11);
    let spc = d[base + 13] as usize;
    let rsvd = u16le(d, base + 14);
    let nfats = d[base + 16] as usize;
    let root_entries = u16le(d, base + 17);
    let tots = if u16le(d, base + 19) != 0 {
        u16le(d, base + 19)
    } else {
        u32le(d, base + 32) as usize
    };
    let fatsz = if u16le(d, base + 22) != 0 {
        u16le(d, base + 22)
    } else {
        u32le(d, base + 36) as usize
    };
    let root_secs = (root_entries * 32 + bps - 1) / bps;
    let root_off = base + (rsvd + nfats * fatsz) * bps;
    let data_off = root_off + root_secs * bps;
    let data_secs = tots - (rsvd + nfats * fatsz + root_secs);
    assert!(bps == 512 && spc >= 1);
    Geo {
        fat_off: base + rsvd * bps,
        fat_sz: fatsz * bps,
        root_off,
        root_entries,
        data_off,
        clus_bytes: spc * bps,
        max: 2 + (data_secs / spc) as u32,
        bits: if data_secs / spc < 4085 { 12 } else { 16 },
    }
}

fn is_eoc(v: u32, bits: u8) -> bool {
    if bits == 12 {
        (0xFF8..=0xFFF).contains(&v)
    } else {
        (0xFFF8..=0xFFFF).contains(&v)
    }
}

/// 坏簇标记（FAT 规范：Fat12 0xFF7 / Fat16 0xFFF7）——带坏区的盘格式化时就标好了，不属于
/// 任何文件，分配也不发它。
fn bad_marker(bits: u8) -> u32 {
    if bits == 12 {
        0xFF7
    } else {
        0xFFF7
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Entry {
    name11: [u8; 11],
    attr: u8,
    first: u32,
    size: u32,
}

/// 根目录的在册项（0x00 终结之前、跳过 0xE5 的已删项）。
fn root_entries(d: &[u8]) -> Vec<Entry> {
    let g = geo(d);
    let mut out = Vec::new();
    for i in 0..g.root_entries {
        let e = &d[g.root_off + 32 * i..g.root_off + 32 * i + 32];
        if e[0] == 0 {
            break;
        }
        if e[0] == 0xE5 {
            continue;
        }
        let mut name11 = [0u8; 11];
        name11.copy_from_slice(&e[..11]);
        out.push(Entry {
            name11,
            attr: e[11],
            first: u16le(e, 26) as u32,
            size: u32le(e, 28),
        });
    }
    out
}

fn find(es: &[Entry], name: &str) -> Option<Entry> {
    let (base, ext) = name.split_once('.').unwrap_or((name, ""));
    if base.len() > 8 || ext.len() > 3 {
        return None; // 折不成 8.3 的名字（带 NUL 的多段路径一类）不在根目录查找面
    }
    es.iter()
        .find(|e| e.name11 == name11_of(name) && e.attr & 0x08 == 0)
        .copied()
}

/// 某簇（一张子目录的簇）里名为 `name` 的在册项：(首簇, 尺寸)。
fn entry_in_cluster(d: &[u8], clus: u32, name: &str) -> Option<(u32, u32)> {
    let g = geo(d);
    let at = g.data_off + (clus as usize - 2) * g.clus_bytes;
    let n11 = name11_of(name);
    (0..g.clus_bytes / 32).find_map(|i| {
        let e = &d[at + 32 * i..at + 32 * i + 32];
        if e[0] == 0 {
            return None;
        }
        (e[0] != 0xE5 && e[..11] == n11).then(|| (u16le(e, 26) as u32, u32le(e, 28)))
    })
}

/// FAT 表项（FAT12 紧包 / FAT16 定宽，按盘的位宽读）。
fn fatent(d: &[u8], c: u32) -> u32 {
    let g = geo(d);
    if g.bits == 16 {
        return u16le(d, g.fat_off + 2 * c as usize) as u32;
    }
    let o = g.fat_off + c as usize + (c as usize >> 1);
    let v = d[o] as u32 | ((d[o + 1] as u32) << 8);
    if c & 1 == 1 {
        v >> 4
    } else {
        v & 0xFFF
    }
}

/// 沿链走到 EOC / Free / 越域为止（至多 4096 簇——畸形盘面的环也收得住）。
fn chain(d: &[u8], first: u32) -> Vec<u32> {
    let g = geo(d);
    let mut out = Vec::new();
    let mut c = first;
    while (2..g.max).contains(&c) && out.len() < 4096 {
        out.push(c);
        c = fatent(d, c);
    }
    out
}

/// 按目录项把文件读全（尺寸截断）。
fn read_file(d: &[u8], name: &str) -> Option<Vec<u8>> {
    let g = geo(d);
    let e = find(&root_entries(d), name)?;
    let mut out = Vec::new();
    for c in chain(d, e.first) {
        let s = g.data_off + (c as usize - 2) * g.clus_bytes;
        out.extend_from_slice(&d[s..s + g.clus_bytes]);
    }
    out.truncate(e.size as usize);
    Some(out)
}

/// 盘上已占的簇及其表项（查漏簇时看是谁没释放）。坏簇不属于任何文件，不算已占。
fn allocated_clusters(d: &[u8]) -> Vec<(u32, u32)> {
    let g = geo(d);
    let bad = bad_marker(g.bits);
    (2..g.max)
        .map(|c| (c, fatent(d, c)))
        .filter(|&(_, v)| v != 0 && v != bad)
        .collect()
}

/// 盘上 Free 的簇数（域 2..max）。
fn free_clusters(d: &[u8]) -> usize {
    let g = geo(d);
    (2..g.max).filter(|&c| fatent(d, c) == 0).count()
}

fn fat_mirrors_equal(d: &[u8]) -> bool {
    let g = geo(d);
    let a = &d[g.fat_off..g.fat_off + g.fat_sz];
    let b = &d[g.fat_off + g.fat_sz..g.fat_off + 2 * g.fat_sz];
    a == b
}

// ————————————————————— 挂具 —————————————————————

/// 装 fixture 进一张 64 扇区的盘，挂上。
fn mount16() -> (fat::Fat, usize) {
    mount16_shaped(|_| {})
}

/// [`mount16`]，只是盘面在挂之前先交给 `shape` 改一笔（造指定的布局）。
fn mount16_shaped(shape: impl FnOnce(&mut [u8])) -> (fat::Fat, usize) {
    // 盘按卷自称的尺寸给足（16384 扇区 = 8 MiB）——给小了，分配走到盘尾之后的扇区写会回
    // ST_RANGE、commit 报 ST_BAD（那是真服务对截断盘的真实行为，不是这里要测的东西）。
    let mut d = vec![0u8; 16384 * 512];
    d[..FX16.len()].copy_from_slice(FX16);
    set_vol_base(0);
    shape(&mut d);
    let blk = berry_sys::kernel_reset(d);
    let base = berry_sys::handles().len(); // 挂载前表里只有 blk 端
    let f = fat::init(blk).expect("FAT16 基准盘挂得上");
    (f, base)
}

/// 把 `cs` 里的簇在两份 FAT 里都标成坏簇（给 [`mount16_shaped`] 的 `shape`）。
fn mark_bad(d: &mut [u8], cs: std::ops::RangeInclusive<u32>) {
    let g = geo(d);
    let bad = (bad_marker(g.bits) as u16).to_le_bytes();
    for c in cs {
        for fat in 0..2 {
            let at = g.fat_off + fat * g.fat_sz + 2 * c as usize;
            d[at..at + 2].copy_from_slice(&bad);
        }
    }
}

/// FAT12 共识基准（mkfat --fixture；bps 512 / spc 4 / 根 16 项 / 508 簇；传统盘：卷自 LBA16 起，
/// BPB hidden=16——冒烟盘就是这个形）。
const FX12: &[u8] = include_bytes!("../../../../../berry-fatfs/tests/volume_fixture.bin");

/// 装进一张 16 + 2032 扇区的盘（卷自称 2032 扇区，前面留 16 扇区 vblk 保留区），挂上。
fn mount12() -> (fat::Fat, usize) {
    let mut d = vec![0u8; (16 + 2032) * 512];
    d[16 * 512..16 * 512 + FX12.len()].copy_from_slice(FX12);
    set_vol_base(16 * 512);
    let blk = berry_sys::kernel_reset(d);
    let base = berry_sys::handles().len();
    let f = fat::init(blk).expect("FAT12 基准盘挂得上");
    (f, base)
}

/// 整件 GET 回来（客户端的分片续读环）。
fn get_all(f: &mut fat::Fat, name: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let mut rep = [0u8; 256];
        let n = match f.handle_get(name, out.len() as u32, &mut rep, 7) {
            GetRes::Served(n) => n,
            _ => return None,
        };
        let g = parse_reply_get(&rep[..n])?.ok()?;
        let (more, len) = (g.more, g.data.len());
        out.extend_from_slice(g.data);
        if !more || len == 0 {
            return Some(out);
        }
    }
}

/// 客户端写一个文件：分片 PUT（每片 ≤ CHUNK）+ 尾随 TRUNC。回 (终状态码, 盘上内容)。
fn put_file(f: &mut fat::Fat, name: &[u8], data: &[u8]) -> (u8, u32) {
    let mut held = 0u32;
    let mut off = 0usize;
    while off < data.len() {
        let end = (off + CHUNK).min(data.len());
        let proc = berry_sys::spawn_process(false);
        match f.stage_put(name, off as u32, &data[off..end], held, proc) {
            Some((StageRes::Staged, now)) => held = now,
            Some((StageRes::Deny(st), now)) => return (st, now),
            None => return (0xEE, held),
        }
        off = end;
    }
    let proc = berry_sys::spawn_process(false);
    match f.stage_trunc(name, data.len() as u32, held, proc) {
        Some(x) => x,
        None => (0xEE, held),
    }
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| 0x07u8.wrapping_add(0x1Fu8.wrapping_mul(i as u8)))
        .collect()
}

// ————————————————————— 测试 —————————————————————

#[test]
fn fixture_mounts_and_serves_every_file_across_cluster_boundaries() {
    let (mut f, _) = mount16();
    // 单簇文件。
    assert_eq!(
        get_all(&mut f, b"HELLO.TXT").as_deref(),
        Some(&b"berryos fat read-only hello\n"[..])
    );
    // 三簇文件：192 字节一片，5000 字节 = 26 整片 + 8——跨两处簇界。
    let got = get_all(&mut f, b"PATTERN.BIN").expect("读得回来");
    assert_eq!(got, pattern(5000));
    // 子目录里的文件：多段 NUL 路径。
    assert_eq!(
        get_all(&mut f, b"DATA\0NOTE.TXT").as_deref(),
        Some(&b"berryos fat subdir note\n"[..])
    );
    // 目录不是读面；不存在的名字不在 FAT 面。
    assert!(matches!(
        f.handle_get(b"DATA", 0, &mut [0u8; 256], 1),
        GetRes::IsDir
    ));
    assert!(matches!(
        f.handle_get(b"NOPE.TXT", 0, &mut [0u8; 256], 1),
        GetRes::Miss
    ));
    // 只读一轮：盘面一个字节都没动。
    let d = berry_sys::disk();
    assert_eq!(&d[..FX16.len()], FX16);
    let (reads, writes) = berry_sys::io_counts();
    assert_eq!(writes, 0, "读面不写盘");
    assert!(reads > 0);
}

#[test]
fn creating_a_root_file_writes_a_spec_conformant_image() {
    let (mut f, base) = mount16();
    let free0 = free_clusters(&berry_sys::disk());
    let data = pattern(5000);
    assert_eq!(put_file(&mut f, b"NEW.TXT", &data), (ST_OK, 0));
    let d = berry_sys::disk();
    // 目录项：名、属性、尺寸；链 3 簇且升序相接；内容逐字节；双 FAT 一致；空闲数正好少 3。
    let e = find(&root_entries(&d), "NEW.TXT").expect("根目录里有 NEW.TXT");
    assert_eq!((e.attr, e.size), (0x20, 5000));
    let ch = chain(&d, e.first);
    assert_eq!(ch.len(), 3, "5000 字节 / 2048 = 3 簇：{ch:?}");
    assert_eq!(read_file(&d, "NEW.TXT").as_deref(), Some(&data[..]));
    assert_eq!(free_clusters(&d), free0 - 3);
    assert!(fat_mirrors_equal(&d), "双 FAT 必须一致");
    // 簇尾零填。
    let g = geo(&d);
    let tail = &d[g.data_off + (ch[2] as usize - 2) * g.clus_bytes + 904..][..8];
    assert_eq!(
        tail,
        &[0u8; 8][..],
        "末簇数据之后的字节须为零（不是别的文件的残留）"
    );
    // 既有文件原样。
    assert_eq!(
        read_file(&d, "HELLO.TXT").as_deref(),
        Some(&b"berryos fat read-only hello\n"[..])
    );
    // 读面立刻见新文件；句柄没漏（表里只有 blk 端与本服务的 bounce VMO）。
    assert_eq!(get_all(&mut f, b"NEW.TXT").as_deref(), Some(&data[..]));
    assert_eq!(
        berry_sys::handles().len(),
        base + 1,
        "blk 端之外只多 bounce VMO：{:?}",
        berry_sys::handles()
    );
}

#[test]
fn overwriting_a_file_frees_the_old_chain_and_keeps_everyone_else_intact() {
    let (mut f, base) = mount16();
    let before = berry_sys::disk();
    let free0 = free_clusters(&before);
    let data = pattern(100);
    assert_eq!(put_file(&mut f, b"HELLO.TXT", &data), (ST_OK, 0));
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "HELLO.TXT").unwrap();
    // 旧链在分配时还标着（不重用旧簇）：新链落在挂载时第一个空簇 8；旧簇 2 这才释放。
    assert_eq!((e.size, e.first), (100, 8));
    assert_eq!(chain(&d, e.first), vec![8]);
    assert!(
        is_eoc(fatent(&d, 8), geo(&d).bits),
        "新链尾 = EOC（库里写的是 0xFFFF）：{:04x}",
        fatent(&d, 8)
    );
    assert_eq!(fatent(&d, 2), 0, "旧簇 2 释放");
    assert_eq!(read_file(&d, "HELLO.TXT").as_deref(), Some(&data[..]));
    assert_eq!(free_clusters(&d), free0, "一簇换一簇：空闲数不变");
    // 别人一个字节没动（PATTERN.BIN 三簇、DATA 目录簇、NOTE.TXT）。
    let g = geo(&d);
    for c in [3u32, 4, 5, 6, 7] {
        let s = g.data_off + (c as usize - 2) * g.clus_bytes;
        assert_eq!(
            &d[s..s + g.clus_bytes],
            &before[s..s + g.clus_bytes],
            "簇 {c} 不该被动"
        );
    }
    // 句柄没漏：blk 端 + bounce VMO，写者的进程句柄都已关。
    assert_eq!(
        berry_sys::handles().len(),
        base + 1,
        "{:?}",
        berry_sys::handles()
    );
    assert!(fat_mirrors_equal(&d));
}

// ————————————————————— 畸形盘面与撕裂态 —————————————————————

/// 根目录第 `idx` 项的首簇字段在盘面上的偏移。
fn root_first_off(d: &[u8], idx: usize) -> usize {
    geo(d).root_off + 32 * idx + 26
}

/// 8.3 显示名（`A.TXT` / `DIR`）→ 11 字节名域。
fn name11_of(name: &str) -> [u8; 11] {
    let (base, ext) = name.split_once('.').unwrap_or((name, ""));
    let mut n = [b' '; 11];
    n[..base.len()].copy_from_slice(base.as_bytes());
    n[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
    n
}

/// 根目录里某名的目录项下标。
fn root_index(d: &[u8], name: &str) -> usize {
    let g = geo(d);
    let n11 = name11_of(name);
    (0..g.root_entries)
        .find(|&i| {
            let e = &d[g.root_off + 32 * i..g.root_off + 32 * i + 32];
            e[0] != 0 && e[0] != 0xE5 && e[..11] == n11
        })
        .unwrap_or_else(|| panic!("根目录里没有 {name}"))
}

// 把一张一致的盘改成「覆写在 ⑤ 之后、⑥ 之前断电」的撕裂态：X 的目录项还指着旧链，
// 盘面 FAT 里旧链已 Free、新链是没人指的孤儿。用写失败注入造，不手搓字节。
fn crash_overwrite_between_fat_and_dir(f: &mut fat::Fat, name: &[u8], data: &[u8]) {
    // 先在盘的**副本**上干跑一遍，量出这样的覆写要写几个扇区（正主那张盘不碰）。
    let disk0 = berry_sys::disk();
    let blk_probe = berry_sys::kernel_reset(disk0.clone());
    let mut pf = fat::init(blk_probe).unwrap();
    let w0 = berry_sys::io_counts().1;
    assert_eq!(put_file(&mut pf, name, data), (ST_OK, 0));
    let total = berry_sys::io_counts().1 - w0;
    drop(pf);
    // 正主那张盘：第 total 次盘写（目录项那一步）失败。
    let blk = berry_sys::kernel_reset(disk0);
    let mut f2 = fat::init(blk).unwrap();
    let w0 = berry_sys::io_counts().1;
    berry_sys::set_write_fail_at(Some(w0 + total));
    let r = put_file(&mut f2, name, data);
    berry_sys::set_write_fail_at(None);
    assert_eq!(
        r.0, ST_BAD,
        "目录项那一步写失败：commit 报 ST_BAD（now = {}）",
        r.1
    );
    assert_eq!(
        berry_sys::io_counts().1,
        w0 + total,
        "共发起 total 次盘写（计数含被拦的那次），只拦最后一次"
    );
    *f = f2;
}

#[test]
fn out_of_range_first_cluster_in_a_dir_entry_does_not_brick_overwrite() {
    // 2026-12-08 畸形盘面巡检修的那一刀（2eafaf5a5）：目录项首簇越域 = 没有可释放的旧链。
    let _ = mount16(); // 只为把盘装进假内核（畸形项改在盘上，随后重挂）
    let idx = root_index(&berry_sys::disk(), "HELLO.TXT");
    berry_sys::disk_poke(
        root_first_off(&berry_sys::disk(), idx),
        &0xFFFFu16.to_le_bytes(),
    );
    // 挂载时就读进来了：要重挂才看得到盘面上的畸形。
    let blk = berry_sys::kernel_reset(berry_sys::disk());
    let mut f = fat::init(blk).expect("畸形目录项不碍挂载");
    let data = pattern(100);
    assert_eq!(
        put_file(&mut f, b"HELLO.TXT", &data),
        (ST_OK, 0),
        "覆写须成功"
    );
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "HELLO.TXT").unwrap();
    assert!(
        (2..geo(&d).max).contains(&e.first),
        "目录项换成了合法的新链：first = {}",
        e.first
    );
    assert_eq!(read_file(&d, "HELLO.TXT").as_deref(), Some(&data[..]));
    assert_eq!(get_all(&mut f, b"HELLO.TXT").as_deref(), Some(&data[..]));
    assert!(fat_mirrors_equal(&d));
}

// ————————————————————— 挂载对账：撕裂态不外溢 —————————————————————

/// 服务端 STATFS 报的空闲簇数。
fn free_via_statfs(f: &mut fat::Fat) -> u32 {
    let mut rep = [0u8; 256];
    match f.statfs(&mut rep, 1) {
        FatStatfs::Served(n) => {
            parse_reply_statfs(&rep[..n])
                .unwrap()
                .unwrap()
                .free_clusters
        }
        _ => panic!("STATFS 没应答"),
    }
}

fn remount() -> fat::Fat {
    fat::init(berry_sys::kernel_reset(berry_sys::disk())).expect("重挂")
}

#[test]
fn on_a_clean_image_statfs_free_count_is_the_disk_truth_and_nothing_is_pinned() {
    let (mut f, _) = mount16();
    assert_eq!(
        free_via_statfs(&mut f),
        free_clusters(&berry_sys::disk()) as u32
    );
    let x = pattern(5000);
    assert_eq!(put_file(&mut f, b"STALE.BIN", &x), (ST_OK, 0));
    assert_eq!(
        free_via_statfs(&mut f),
        free_clusters(&berry_sys::disk()) as u32
    );
}

#[test]
fn torn_overwrite_does_not_leak_into_files_created_after_the_crash() {
    // 模块头原先写「单文件可坏……跨文件不传染」——挂载对账之前它不成立（新建文件首适配
    // 拿到撕裂文件还指着的簇，撕裂文件覆写「自愈」时把它释放，第三个文件拿走它）。
    let (mut f, _) = mount16();
    let x = pattern(5000);
    assert_eq!(put_file(&mut f, b"STALE.BIN", &x), (ST_OK, 0));
    let d = berry_sys::disk();
    let x0 = find(&root_entries(&d), "STALE.BIN").unwrap().first;
    assert_eq!(chain(&d, x0), vec![8, 9, 10]);
    // 掉电：覆写 STALE.BIN，FAT 落盘之后、目录项落盘之前断。
    crash_overwrite_between_fat_and_dir(&mut f, b"STALE.BIN", &pattern(5001));
    let d = berry_sys::disk();
    assert_eq!(
        find(&root_entries(&d), "STALE.BIN").unwrap().first,
        x0,
        "目录项还是旧的"
    );
    assert_eq!(
        (fatent(&d, 8), fatent(&d, 9), fatent(&d, 10)),
        (0, 0, 0),
        "旧链在盘面已 Free"
    );
    assert_eq!(chain(&d, 11), vec![11, 12, 13], "新链是没人指的孤儿");
    // 重启之后：盘面真值里簇 8 是 Free，可它还被目录项指着——不能再分出去。
    let mut f = remount();
    assert_eq!(
        free_via_statfs(&mut f),
        free_clusters(&berry_sys::disk()) as u32 - 1,
        "STATFS 不把钉住的簇算成空闲"
    );
    let n = vec![0x4Eu8; 100];
    assert_eq!(put_file(&mut f, b"NEWCOMER.TXT", &n), (ST_OK, 0));
    let d = berry_sys::disk();
    let n0 = find(&root_entries(&d), "NEWCOMER.TXT").unwrap().first;
    assert_ne!(n0, x0, "新文件不许落进撕裂文件还指着的簇");
    assert_eq!(n0, 9, "拿到的是旧链里没人指的下一簇");
    // 新建的目录也不许拿它。
    assert_eq!(f.mkdir(b"WORKDIR"), Some(ST_OK));
    let d = berry_sys::disk();
    assert_ne!(find(&root_entries(&d), "WORKDIR").unwrap().first, x0);
    assert_eq!(put_file(&mut f, b"WORKDIR\0INNER.TXT", &n), (ST_OK, 0));
    // 撕裂文件覆写「自愈」：那时簇 8 确实只属于它，释放无副作用。
    let x2 = pattern(5002);
    assert_eq!(put_file(&mut f, b"STALE.BIN", &x2), (ST_OK, 0));
    let d = berry_sys::disk();
    assert_eq!(read_file(&d, "STALE.BIN").as_deref(), Some(&x2[..]));
    assert_eq!(fatent(&d, x0), 0, "撕裂文件自愈后簇 8 才真正空出来");
    assert_eq!(
        free_via_statfs(&mut f),
        free_clusters(&d) as u32,
        "STATFS 回到盘面真值"
    );
    // 再有文件拿到簇 8：谁的内容都不许变。
    let m = vec![0x4Du8; 100];
    assert_eq!(put_file(&mut f, b"OTHER.TXT", &m), (ST_OK, 0));
    let d = berry_sys::disk();
    assert_eq!(
        find(&root_entries(&d), "OTHER.TXT").unwrap().first,
        x0,
        "簇 8 这时候才轮得到别人"
    );
    assert_eq!(read_file(&d, "NEWCOMER.TXT").as_deref(), Some(&n[..]));
    assert_eq!(get_all(&mut f, b"NEWCOMER.TXT").as_deref(), Some(&n[..]));
    assert_eq!(
        get_all(&mut f, b"WORKDIR\0INNER.TXT").as_deref(),
        Some(&n[..])
    );
    assert!(fat_mirrors_equal(&d));
}

#[test]
fn deleting_the_torn_file_releases_its_pinned_cluster() {
    let (mut f, _) = mount16();
    assert_eq!(put_file(&mut f, b"STALE.BIN", &pattern(5000)), (ST_OK, 0));
    let x0 = find(&root_entries(&berry_sys::disk()), "STALE.BIN")
        .unwrap()
        .first;
    crash_overwrite_between_fat_and_dir(&mut f, b"STALE.BIN", &pattern(5001));
    let mut f = remount();
    assert_eq!(f.unlink(b"STALE.BIN", 0), Some(ST_OK));
    let d = berry_sys::disk();
    assert!(find(&root_entries(&d), "STALE.BIN").is_none(), "目录项已删");
    assert_eq!(free_via_statfs(&mut f), free_clusters(&d) as u32);
    let n = vec![0x4Eu8; 100];
    assert_eq!(put_file(&mut f, b"NEWCOMER.TXT", &n), (ST_OK, 0));
    assert_eq!(
        find(&root_entries(&berry_sys::disk()), "NEWCOMER.TXT")
            .unwrap()
            .first,
        x0,
        "删掉之后簇 8 才可分配"
    );
    assert!(fat_mirrors_equal(&d));
}

#[test]
fn a_torn_file_inside_a_subdirectory_is_reconciled_too() {
    let (mut f, _) = mount16();
    // DATA/NOTE.TXT：首簇 7。把它覆写成 3 簇，在 FAT 与目录项之间断电。
    crash_overwrite_between_fat_and_dir(&mut f, b"DATA\0NOTE.TXT", &pattern(5001));
    let d = berry_sys::disk();
    assert_eq!(
        entry_in_cluster(&d, 6, "NOTE.TXT"),
        Some((7, 24)),
        "DATA 里的目录项还是旧的"
    );
    assert_eq!(fatent(&d, 7), 0, "旧簇在盘面已 Free");
    assert_eq!(chain(&d, 8), vec![8, 9, 10], "新链是孤儿");
    let mut f = remount();
    assert_eq!(free_via_statfs(&mut f), free_clusters(&d) as u32 - 1);
    let n = vec![0x46u8; 100];
    assert_eq!(put_file(&mut f, b"DATA\0FRESH.TXT", &n), (ST_OK, 0));
    let d = berry_sys::disk();
    let fresh = entry_in_cluster(&d, 6, "FRESH.TXT").expect("DATA 里有 FRESH.TXT");
    assert_ne!(fresh.0, 7, "子目录里的新文件不许落进撕裂文件还指着的簇");
    assert_eq!(get_all(&mut f, b"DATA\0FRESH.TXT").as_deref(), Some(&n[..]));
    assert_eq!(
        put_file(&mut f, b"DATA\0NOTE.TXT", &pattern(5002)),
        (ST_OK, 0)
    );
    assert_eq!(
        get_all(&mut f, b"DATA\0NOTE.TXT").as_deref(),
        Some(&pattern(5002)[..])
    );
    assert_eq!(
        get_all(&mut f, b"DATA\0FRESH.TXT").as_deref(),
        Some(&n[..]),
        "撕裂文件自愈不碰邻居"
    );
    assert_eq!(
        free_via_statfs(&mut f),
        free_clusters(&berry_sys::disk()) as u32
    );
}

#[test]
fn a_directory_graph_with_a_cycle_is_walked_to_completion() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"LOOPDIR"), Some(ST_OK));
    let d = berry_sys::disk();
    let w = find(&root_entries(&d), "LOOPDIR").unwrap().first;
    // 把 LOOPDIR 里的 `..` 改成指向它自己（畸形盘面：目录图成环）。
    let g = geo(&d);
    let dots = g.data_off + (w as usize - 2) * g.clus_bytes + 32 + 26;
    berry_sys::disk_poke(dots, &(w as u16).to_le_bytes());
    let mut f = remount(); // 对账走查必须收得住
    assert_eq!(get_all(&mut f, b"LOOPDIR\0NOPE.TXT"), None);
    let n = vec![0x41u8; 100];
    assert_eq!(put_file(&mut f, b"LOOPDIR\0A.TXT", &n), (ST_OK, 0));
    assert_eq!(get_all(&mut f, b"LOOPDIR\0A.TXT").as_deref(), Some(&n[..]));
}

// ————————————————————— 随机盘面：零 panic —————————————————————

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        let mut x = self.0.wrapping_mul(0x2545F4914F6CDD1D);
        x ^= x >> 31;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[test]
fn randomly_corrupted_images_never_panic_the_write_paths() {
    const NAMES: [&[u8]; 8] = [
        b"HELLO.TXT",
        b"PATTERN.BIN",
        b"DATA\0NOTE.TXT",
        b"FRESH.TXT",
        b"WORKDIR",
        b"DATA\0DEEP.BIN",
        b"NOPE.TXT",
        b"LOOPDIR\0X.TXT",
    ];
    let mut panics = Vec::new();
    let mut mounted = 0u32;
    let mut ok_ops = 0u32;
    for seed in 1..=400u64 {
        let mut d = vec![0u8; 16384 * 512];
        d[..FX16.len()].copy_from_slice(FX16);
        let mut rng = Rng(seed.wrapping_mul(0x9E3779B97F4A7C15) | 1);
        // 每张盘先正常建几个文件、目录（给写面一点真东西），再随机改 1..=12 个字节。
        set_vol_base(0);
        let blk = berry_sys::kernel_reset(d.clone());
        if let Some(mut f) = fat::init(blk) {
            let _ = put_file(&mut f, b"FRESH.TXT", &pattern(3000));
            let _ = f.mkdir(b"WORKDIR");
            let _ = put_file(&mut f, b"WORKDIR\0X.TXT", &pattern(100));
            let _ = put_file(&mut f, b"DATA\0DEEP.BIN", &pattern(700));
            d = berry_sys::disk();
        }
        let touched = if rng.below(4) == 0 {
            FX16.len()
        } else {
            16384 * 512
        };
        for _ in 0..1 + rng.below(12) {
            let at = rng.below(touched);
            d[at] = rng.next() as u8;
        }
        let blk = berry_sys::kernel_reset(d);
        let Some(mut f) = fat::init(blk) else {
            continue;
        };
        mounted += 1;
        let mirrors_equal_before = fat_mirrors_equal(&berry_sys::disk());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            for _ in 0..24 {
                let name = NAMES[rng.below(NAMES.len())];
                let len = rng.below(4500);
                let data = pattern(len);
                match rng.below(6) {
                    0 | 1 | 2 => {
                        if put_file(&mut f, name, &data) == (ST_OK, 0) {
                            ok_ops += 1;
                        }
                    }
                    3 => {
                        let _ = get_all(&mut f, name);
                    }
                    4 => {
                        let _ = f.unlink(name, 0);
                        let _ = f.mkdir(name);
                    }
                    _ => {
                        let mut rep = [0u8; 256];
                        let _ = f.statfs(&mut rep, 1);
                        let _ = f.idle_flush(berry_sys::now_ns());
                    }
                }
                if mirrors_equal_before {
                    // 任何成功的提交都把改动的扇区写到两份 FAT——起点一致，终点也得一致。
                    assert!(
                        fat_mirrors_equal(&berry_sys::disk()),
                        "seed {seed}：成功的写之后双 FAT 不一致"
                    );
                }
            }
        }));
        if result.is_err() {
            panics.push(seed);
        }
    }
    assert!(
        panics.is_empty(),
        "{}/{} 张随机盘面炸了：{panics:?}",
        panics.len(),
        mounted
    );
    assert!(
        mounted >= 100,
        "挂得上的盘面太少（{mounted}），这轮随机没测到写面"
    );
    assert!(ok_ops >= 200, "成功的写操作太少（{ok_ops}）");
}

// ————————————————————— FAT12（冒烟盘的形）—————————————————————

#[test]
fn fat12_image_mounts_creates_files_and_reconciles_a_torn_overwrite() {
    let (mut f, base) = mount12();
    assert_eq!(
        get_all(&mut f, b"HELLO.TXT").as_deref(),
        Some(&b"berryos fat read-only hello\n"[..])
    );
    assert_eq!(get_all(&mut f, b"PATTERN.BIN").unwrap(), pattern(5000));
    assert_eq!(
        get_all(&mut f, b"DATA\0NOTE.TXT").as_deref(),
        Some(&b"berryos fat subdir note\n"[..])
    );
    let d0 = berry_sys::disk();
    assert_eq!(geo(&d0).bits, 12);
    assert_eq!(free_via_statfs(&mut f), free_clusters(&d0) as u32);
    assert_eq!(
        &d0[16 * 512..16 * 512 + FX12.len()],
        FX12,
        "挂载（含对账走查）不写盘"
    );
    // 建文件 + 覆写：FAT12 的紧包表项写对没有，交给 oracle。
    let data = pattern(5000);
    assert_eq!(put_file(&mut f, b"STALE.BIN", &data), (ST_OK, 0));
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "STALE.BIN").unwrap();
    assert_eq!((e.attr, e.size, e.first), (0x20, 5000, 8));
    assert_eq!(chain(&d, e.first), vec![8, 9, 10], "奇偶簇号都要读得对");
    assert_eq!(read_file(&d, "STALE.BIN").as_deref(), Some(&data[..]));
    assert!(fat_mirrors_equal(&d));
    assert_eq!(get_all(&mut f, b"STALE.BIN").unwrap(), data);
    // 撕裂：覆写它，FAT 落盘之后、目录项之前断；重启对账；新文件不许拿簇 8。
    crash_overwrite_between_fat_and_dir(&mut f, b"STALE.BIN", &pattern(5001));
    let d = berry_sys::disk();
    assert_eq!(find(&root_entries(&d), "STALE.BIN").unwrap().first, 8);
    assert_eq!((fatent(&d, 8), fatent(&d, 9), fatent(&d, 10)), (0, 0, 0));
    assert_eq!(chain(&d, 11), vec![11, 12, 13]);
    let mut f = remount();
    assert_eq!(free_via_statfs(&mut f), free_clusters(&d) as u32 - 1);
    let n = vec![0x4Eu8; 100];
    assert_eq!(put_file(&mut f, b"NEWCOMER.TXT", &n), (ST_OK, 0));
    let d = berry_sys::disk();
    let n0 = find(&root_entries(&d), "NEWCOMER.TXT").unwrap().first;
    assert_eq!(n0, 9, "钉住的簇 8 不分配；拿到旧链里没人指的下一簇");
    assert_eq!(read_file(&d, "NEWCOMER.TXT").as_deref(), Some(&n[..]));
    let x2 = pattern(5002);
    assert_eq!(put_file(&mut f, b"STALE.BIN", &x2), (ST_OK, 0));
    let d = berry_sys::disk();
    assert_eq!(read_file(&d, "STALE.BIN").as_deref(), Some(&x2[..]));
    assert_eq!(
        free_via_statfs(&mut f),
        free_clusters(&d) as u32,
        "自愈后 STATFS 回到盘面真值"
    );
    let m = vec![0x4Du8; 100];
    assert_eq!(put_file(&mut f, b"OTHER.TXT", &m), (ST_OK, 0));
    let d = berry_sys::disk();
    assert_eq!(find(&root_entries(&d), "OTHER.TXT").unwrap().first, 8);
    assert_eq!(
        read_file(&d, "NEWCOMER.TXT").as_deref(),
        Some(&n[..]),
        "没卷入掉电的文件原样"
    );
    assert!(fat_mirrors_equal(&d));
    assert_eq!(
        berry_sys::handles().len(),
        base + 1,
        "{:?}",
        berry_sys::handles()
    );
}

// ————————————————————— 写事务面：闲置落盘 / 续写撞车 / 回忙与回收 —————————————————————

const IDLE_NS: u64 = 500_000_000;
const LEASE_NS: u64 = 10_000_000_000;

/// 一片 PUT（自带一个活着的写者进程句柄）。回 (结果, 这次写之后攥着的事务号)。
fn put_chunk(
    f: &mut fat::Fat,
    name: &[u8],
    off: u32,
    data: &[u8],
    held: u32,
) -> (Result<(), u8>, u32) {
    match f.stage_put(name, off, data, held, berry_sys::spawn_process(false)) {
        Some((StageRes::Staged, now)) => (Ok(()), now),
        Some((StageRes::Deny(st), now)) => (Err(st), now),
        None => (Err(0xEE), held),
    }
}

/// [`put_file`] 的带起始事务号版：续写一个已开的（或被替它落过盘的）事务用它。
fn put_file_from(f: &mut fat::Fat, name: &[u8], data: &[u8], held0: u32) -> (u8, u32) {
    let mut held = held0;
    let mut off = 0usize;
    while off < data.len() {
        let end = (off + CHUNK).min(data.len());
        match put_chunk(f, name, off as u32, &data[off..end], held) {
            (Ok(()), now) => held = now,
            (Err(st), now) => return (st, now),
        }
        off = end;
    }
    match f.stage_trunc(name, data.len() as u32, held, 0) {
        Some(x) => x,
        None => (0xEE, held),
    }
}

#[test]
fn an_idle_transaction_is_committed_for_its_owner_who_then_resumes_on_the_committed_copy() {
    let (mut f, base) = mount16();
    let t0 = berry_sys::now_ns();
    let a = pattern(300);
    let b: Vec<u8> = (0..400).map(|i| 0xA0u8 ^ i as u8).collect();
    let whole: Vec<u8> = [&a[..], &b[..]].concat();
    let (r, x1) = put_chunk(&mut f, b"LOG.TXT", 0, &a, 0);
    assert_eq!((r, x1), (Ok(()), 1));
    // 写到一半：读面给的是暂存里的内容；盘上还没有它。
    assert_eq!(get_all(&mut f, b"LOG.TXT").as_deref(), Some(&a[..]));
    assert_eq!(read_file(&berry_sys::disk(), "LOG.TXT"), None);
    assert_eq!(f.idle_deadline(), Some(t0 + IDLE_NS));
    // 差一纳秒不到点；到点落盘；落过就不再落。
    assert!(!f.idle_flush(t0 + IDLE_NS - 1));
    assert_eq!(read_file(&berry_sys::disk(), "LOG.TXT"), None);
    assert!(f.idle_flush(t0 + IDLE_NS));
    assert_eq!(
        read_file(&berry_sys::disk(), "LOG.TXT").as_deref(),
        Some(&a[..])
    );
    assert!(!f.idle_flush(t0 + IDLE_NS + 1));
    assert_eq!(f.idle_deadline(), None, "槽空了");
    // 主人带着原事务号回来：续写——底稿是盘上落过的那一版，换发新事务号。
    let (r, x2) = put_chunk(&mut f, b"LOG.TXT", 300, &b, x1);
    assert_eq!(r, Ok(()));
    assert_ne!(x2, 0);
    assert_ne!(x2, x1, "换发新事务号");
    // 若底稿是空白，前 300 字节此刻会是零——这里必须是 a 接 b。
    assert_eq!(get_all(&mut f, b"LOG.TXT").as_deref(), Some(&whole[..]));
    assert_eq!(f.stage_trunc(b"LOG.TXT", 700, x2, 0), Some((ST_OK, 0)));
    let d = berry_sys::disk();
    assert_eq!(read_file(&d, "LOG.TXT").as_deref(), Some(&whole[..]));
    assert!(fat_mirrors_equal(&d));
    // 事务结束后槽里不留任何人的句柄。
    assert_eq!(
        berry_sys::handles().len(),
        base + 1,
        "{:?}",
        berry_sys::handles()
    );
}

#[test]
fn resuming_a_transaction_whose_file_was_rewritten_by_another_writer_is_refused() {
    let (mut f, _) = mount16();
    let t0 = berry_sys::now_ns();
    let a = pattern(300);
    let (r, x1) = put_chunk(&mut f, b"LOG.TXT", 0, &a, 0);
    assert_eq!(r, Ok(()));
    assert!(f.idle_flush(t0 + IDLE_NS));
    // 另一个写者把这个文件整个重写了。
    let m = vec![0x5Au8; 900];
    assert_eq!(put_file(&mut f, b"LOG.TXT", &m), (ST_OK, 0));
    // 第一个写者带着旧事务号回来：续下去会是两家的半截拼成一个文件——拒。
    let (r, now) = put_chunk(&mut f, b"LOG.TXT", 300, &[0x11u8; 100], x1);
    assert_eq!((r, now), (Err(ST_CONFLICT), 0));
    assert_eq!(
        f.stage_trunc(b"LOG.TXT", 400, x1, 0),
        Some((ST_CONFLICT, 0))
    );
    // 别人重写的文件原样（没被截到第一个写者写到一半的长度）。
    assert_eq!(
        read_file(&berry_sys::disk(), "LOG.TXT").as_deref(),
        Some(&m[..])
    );
    assert_eq!(get_all(&mut f, b"LOG.TXT").as_deref(), Some(&m[..]));
}

#[test]
fn a_second_writer_is_told_busy_while_the_owner_lives_and_takes_over_after_it_exits() {
    let (mut f, base) = mount16();
    let owner = berry_sys::spawn_process(false);
    let a = pattern(300);
    let (r, x1) = f.stage_put(b"LOG.TXT", 0, &a, 0, owner).unwrap();
    assert!(matches!(r, StageRes::Staged));
    assert_eq!(x1, 1);
    let with_owner = base + 2; // blk 端之外：bounce VMO + 槽主人的进程句柄
    assert_eq!(berry_sys::handles().len(), with_owner);
    // 外人：没攥事务的、攥着自己（早先被落过盘的）事务号的、同目标要删的——都回忙。
    let (r, now) = put_chunk(&mut f, b"LOG.TXT", 0, &[0x5Au8; 10], 0);
    assert_eq!((r, now), (Err(ST_BUSY), 0));
    let (r, now) = put_chunk(&mut f, b"LOG.TXT", 0, &[0x5Au8; 10], 77);
    assert_eq!((r, now), (Err(ST_BUSY), 0));
    assert_eq!(f.unlink(b"LOG.TXT", 0), Some(ST_BUSY));
    assert_eq!(
        berry_sys::handles().len(),
        with_owner,
        "外人的句柄没漏在表里"
    );
    assert_eq!(
        read_file(&berry_sys::disk(), "LOG.TXT"),
        None,
        "主人还活着，槽里的东西没落盘"
    );
    // 主人退出了：外人的下一次写把残留替死者落盘、槽交出来。
    assert!(berry_sys::kill(owner));
    let b = vec![0x77u8; 200];
    let (r, x2) = put_chunk(&mut f, b"LOG.TXT", 0, &b, 0);
    assert_eq!(r, Ok(()));
    assert_ne!(x2, 0);
    assert_eq!(
        read_file(&berry_sys::disk(), "LOG.TXT").as_deref(),
        Some(&a[..]),
        "死主人的半截内容替它落了盘"
    );
    assert_eq!(f.stage_trunc(b"LOG.TXT", 200, x2, 0), Some((ST_OK, 0)));
    assert_eq!(
        read_file(&berry_sys::disk(), "LOG.TXT").as_deref(),
        Some(&b[..])
    );
    // 「死」主人其实活着、带着原事务号回来了：文件已被别人重写——撞车。
    let (r, now) = put_chunk(&mut f, b"LOG.TXT", 300, &[0x11u8; 5], x1);
    assert_eq!((r, now), (Err(ST_CONFLICT), 0));
    assert_eq!(
        berry_sys::handles().len(),
        base + 1,
        "{:?}",
        berry_sys::handles()
    );
}

#[test]
fn a_transaction_with_no_known_owner_holds_the_slot_for_ten_seconds_then_it_is_reclaimed() {
    let (mut f, _) = mount16();
    let t0 = berry_sys::now_ns();
    let a = pattern(300);
    // 写者没带自身句柄（开机手搭的 svcmgr 是这一种）：主人不明，按租期判活。
    let (r, x1) = f.stage_put(b"LOG.TXT", 0, &a, 0, 0).unwrap();
    assert!(matches!(r, StageRes::Staged));
    assert_eq!(x1, 1);
    for dt in [0u64, LEASE_NS - 1] {
        berry_sys::set_now_ns(t0 + dt);
        let (r, now) = put_chunk(&mut f, b"LOG.TXT", 0, &[0x5Au8; 10], 0);
        assert_eq!((r, now), (Err(ST_BUSY), 0), "dt = {dt}");
    }
    berry_sys::set_now_ns(t0 + LEASE_NS);
    let b = vec![0x66u8; 50];
    let (r, x2) = put_chunk(&mut f, b"LOG.TXT", 0, &b, 0);
    assert_eq!(r, Ok(()), "租期到了：下一个写者回收");
    assert_ne!(x2, 0);
    assert_eq!(
        read_file(&berry_sys::disk(), "LOG.TXT").as_deref(),
        Some(&a[..])
    );
    assert_eq!(f.stage_trunc(b"LOG.TXT", 50, x2, 0), Some((ST_OK, 0)));
    assert_eq!(
        read_file(&berry_sys::disk(), "LOG.TXT").as_deref(),
        Some(&b[..])
    );
}

// ————————————————————— 逐扇区写失败注入：原地重试与掉电重挂 —————————————————————

/// 盘上所有被目录项引用的簇：文件的首簇、目录的簇链、子目录里各项的首簇（去重防环）。
fn referenced_clusters(d: &[u8]) -> std::collections::BTreeSet<u32> {
    let mut out = std::collections::BTreeSet::new();
    let mut dirs: Vec<u32> = Vec::new();
    for e in root_entries(d) {
        if e.attr & 0x10 != 0 {
            if (2..geo(d).max).contains(&e.first) {
                dirs.push(e.first);
            }
        } else if e.attr & 0x08 == 0 && e.first >= 2 {
            out.insert(e.first);
        }
    }
    let mut seen = Vec::new();
    while let Some(first) = dirs.pop() {
        if seen.contains(&first) {
            continue;
        }
        seen.push(first);
        let g = geo(d);
        for c in chain(d, first) {
            out.insert(c);
            let at = g.data_off + (c as usize - 2) * g.clus_bytes;
            for i in 0..g.clus_bytes / 32 {
                let e = &d[at + 32 * i..at + 32 * i + 32];
                if e[0] == 0 {
                    break;
                }
                let first = u16le(e, 26) as u32;
                if e[0] == 0xE5
                    || e[11] & 0x08 != 0
                    || first < 2
                    || &e[..11] == b".          "
                    || &e[..11] == b"..         "
                {
                    continue;
                }
                if e[11] == 0x10 {
                    dirs.push(first);
                } else {
                    out.insert(first);
                }
            }
        }
    }
    out
}

#[test]
fn a_commit_interrupted_at_any_sector_write_retries_cleanly_and_leaves_a_mountable_image() {
    const HELLO: &[u8] = b"berryos fat read-only hello\n";
    // 先量一次「覆写一个三簇文件」的提交要写几个扇区。
    let total = {
        let (mut f, _) = mount16();
        assert_eq!(put_file(&mut f, b"STALE.BIN", &pattern(5000)), (ST_OK, 0));
        let w0 = berry_sys::io_counts().1;
        assert_eq!(put_file(&mut f, b"STALE.BIN", &pattern(5001)), (ST_OK, 0));
        (berry_sys::io_counts().1 - w0) as usize
    };
    assert_eq!(total, 15, "12 个数据扇区 + 双 FAT 各 1 + 根目录 1");
    let mut failures_at: Vec<(usize, String)> = Vec::new();
    for k in 1..=total {
        // ——— (a) 失败后原地重试 ———
        let (mut f, _) = mount16();
        assert_eq!(put_file(&mut f, b"STALE.BIN", &pattern(5000)), (ST_OK, 0));
        let before = berry_sys::disk();
        let w0 = berry_sys::io_counts().1;
        berry_sys::set_write_fail_at(Some(w0 + k as u64));
        let r = put_file(&mut f, b"STALE.BIN", &pattern(5001));
        berry_sys::set_write_fail_at(None);
        assert_eq!(r.0, ST_BAD, "k = {k}：写失败报 ST_BAD");
        assert_ne!(r.1, 0, "k = {k}：主人仍攥着事务号");
        // 内存态没被半截提交弄坏：别的文件照读。
        assert_eq!(
            get_all(&mut f, b"PATTERN.BIN").unwrap(),
            pattern(5000),
            "k = {k}"
        );
        // 客户端带着事务号重发（续写 + 尾随 TRUNC）。
        let (st, now) = put_file_from(&mut f, b"STALE.BIN", &pattern(5001), r.1);
        assert_eq!((st, now), (ST_OK, 0), "k = {k}：原地重试成功");
        let d = berry_sys::disk();
        if read_file(&d, "STALE.BIN").as_deref() != Some(&pattern(5001)[..]) {
            failures_at.push((k, "retry: content".to_string()));
        }
        if !fat_mirrors_equal(&d) {
            failures_at.push((k, "retry: FAT mirrors differ".to_string()));
        }
        if read_file(&d, "HELLO.TXT").as_deref() != Some(HELLO)
            || read_file(&d, "PATTERN.BIN").as_deref() != Some(&pattern(5000)[..])
        {
            failures_at.push((k, "retry: neighbours changed".to_string()));
        }
        // 没漏簇：重试成功后空闲数与失败前一样（文件还是三簇）。
        if free_clusters(&d) != free_clusters(&before) {
            failures_at.push((
                k,
                format!(
                    "retry: free {} vs {}",
                    free_clusters(&d),
                    free_clusters(&before)
                ),
            ));
        }
        drop(f);
        // ——— (b) 失败后直接掉电（不重试）：重挂 ———
        let (mut f, _) = mount16();
        assert_eq!(put_file(&mut f, b"STALE.BIN", &pattern(5000)), (ST_OK, 0));
        let w0 = berry_sys::io_counts().1;
        berry_sys::set_write_fail_at(Some(w0 + k as u64));
        let r = put_file(&mut f, b"STALE.BIN", &pattern(5001));
        berry_sys::set_write_fail_at(None);
        assert_eq!(r.0, ST_BAD);
        drop(f); // 掉电：内存态没了，盘面是失败的提交留下的样子
        let mut f = remount();
        let d = berry_sys::disk();
        let referenced = referenced_clusters(&d);
        let n = vec![0x4Eu8; 5000];
        assert_eq!(
            put_file(&mut f, b"NEWCOMER.TXT", &n),
            (ST_OK, 0),
            "k = {k}：重挂后建文件"
        );
        let d = berry_sys::disk();
        let nf = find(&root_entries(&d), "NEWCOMER.TXT").unwrap().first;
        for c in chain(&d, nf) {
            if referenced.contains(&c) {
                failures_at.push((
                    k,
                    format!("crash: NEWCOMER cluster {c} is referenced by a directory entry"),
                ));
            }
        }
        assert_eq!(
            put_file(&mut f, b"STALE.BIN", &pattern(5002)),
            (ST_OK, 0),
            "k = {k}：撕裂文件覆写自愈"
        );
        let d = berry_sys::disk();
        if read_file(&d, "NEWCOMER.TXT").as_deref() != Some(&n[..])
            || get_all(&mut f, b"NEWCOMER.TXT").as_deref() != Some(&n[..])
        {
            failures_at.push((k, "crash: NEWCOMER content".to_string()));
        }
        if read_file(&d, "STALE.BIN").as_deref() != Some(&pattern(5002)[..]) {
            failures_at.push((k, "crash: STALE content".to_string()));
        }
        if read_file(&d, "HELLO.TXT").as_deref() != Some(HELLO)
            || read_file(&d, "PATTERN.BIN").as_deref() != Some(&pattern(5000)[..])
        {
            failures_at.push((k, "crash: neighbours changed".to_string()));
        }
        if !fat_mirrors_equal(&d) {
            failures_at.push((
                k,
                "crash: FAT mirrors differ after later commits".to_string(),
            ));
        }
    }
    assert!(failures_at.is_empty(), "{failures_at:#?}");
}

// ————————————————————— 删除面 —————————————————————

/// 攒一个主人的三簇写事务（不落盘）。`on_disk` = 盘上原有同名旧版（要被改写）。
/// 回 (主人的进程句柄, 事务号)。
fn stage_writer(f: &mut fat::Fat, name: &[u8], on_disk: bool) -> (u32, u32) {
    if on_disk {
        assert_eq!(put_file(f, name, &pattern(5000)), (ST_OK, 0));
    }
    let owner = berry_sys::spawn_process(false);
    let data = pattern(5000 + if on_disk { 1 } else { 0 });
    let (r, held) = {
        let (r, x) = f.stage_put(name, 0, &data[..CHUNK], 0, owner).unwrap();
        (matches!(r, StageRes::Staged), x)
    };
    assert!(r);
    let mut off = CHUNK;
    while off < data.len() {
        let end = (off + CHUNK).min(data.len());
        assert_eq!(
            put_chunk(f, name, off as u32, &data[off..end], held),
            (Ok(()), held)
        );
        off = end;
    }
    (owner, held)
}

#[test]
fn unlink_of_a_file_with_a_staged_transaction_is_busy_while_the_owner_lives_and_clean_after_it_dies(
) {
    // 两个变体都跑完再断言：哪一个红了、红在哪一步，一次看全。
    let mut report: Vec<String> = Vec::new();
    for on_disk in [false, true] {
        let tag = format!("on_disk = {on_disk}");
        let (mut f, _) = mount16();
        let free0 = free_clusters(&berry_sys::disk());
        let (owner, xid) = stage_writer(&mut f, b"F.BIN", on_disk);
        let before = berry_sys::disk();
        if !on_disk {
            // 只在槽里的新建文件：读面与 STAT 都看得见它。
            if read_file(&before, "F.BIN").is_some() {
                report.push(format!("{tag}：还没落盘，盘上不该有它"));
            }
            if !matches!(f.stat(b"F.BIN"), FatStat::Ok(TYPE_FILE, 5000)) {
                report.push(format!("{tag}：STAT 看不见只在槽里的文件"));
            }
        }
        // 主人活着时外人来删：回忙（不是「没有」），盘面一字节不动。
        let st = f.unlink(b"F.BIN", 0);
        if st != Some(ST_BUSY) {
            report.push(format!(
                "{tag}：主人活着，外人来删该回 ST_BUSY，得到 {st:?}"
            ));
        }
        if berry_sys::disk() != before {
            report.push(format!("{tag}：回了忙却动了盘"));
        }
        // 主人退出后外人来删：替它落盘、留档，再删——文件占过的簇一个都不剩。
        assert!(berry_sys::kill(owner));
        let st = f.unlink(b"F.BIN", 0);
        let d = berry_sys::disk();
        if st != Some(ST_OK) {
            report.push(format!("{tag}：主人已死，外人来删该回 ST_OK，得到 {st:?}"));
        }
        if find(&root_entries(&d), "F.BIN").is_some() {
            report.push(format!("{tag}：目录项还在"));
        }
        let (free, via) = (free_clusters(&d), free_via_statfs(&mut f) as usize);
        if free != free0 || via != free0 {
            report.push(format!(
                "{tag}：文件占过的簇没删净——盘面空闲 {free}、STATFS {via}，该是 {free0}；盘上仍占用的簇 {:#?}",
                allocated_clusters(&d)
            ));
        }
        if !matches!(f.stat(b"F.BIN"), FatStat::Noent) {
            report.push(format!("{tag}：删后 STAT 还看得见"));
        }
        // 「死」主人带着原事务号回来：它的文件已被别人删掉——续写撞车，不许把盘面重写一遍。
        let (r, _) = put_chunk(&mut f, b"F.BIN", 0, &[0x11u8; 10], xid);
        if r != Err(ST_CONFLICT) {
            report.push(format!("{tag}：被删文件的原主人回来续写该撞车，得到 {r:?}"));
        }
        if !fat_mirrors_equal(&berry_sys::disk()) {
            report.push(format!("{tag}：双 FAT 不一致"));
        }
    }
    assert!(report.is_empty(), "{}", report.join("；"));
}

// ————————————————————— 目录面与边界 —————————————————————

/// 11 字节名域的显示名（主名去补位空格、补一个点接扩展名）。
fn display(n11: &[u8]) -> String {
    let base = String::from_utf8_lossy(&n11[..8]).trim_end().to_string();
    let ext = String::from_utf8_lossy(&n11[8..]).trim_end().to_string();
    if ext.is_empty() {
        base
    } else {
        format!("{base}.{ext}")
    }
}

/// 一张子目录（簇链）里的在册项，按盘面次序：(显示名, 属性, 首簇, 尺寸)。
fn dir_entries_in(d: &[u8], first: u32) -> Vec<(String, u8, u32, u32)> {
    let g = geo(d);
    let mut out = Vec::new();
    for c in chain(d, first) {
        let at = g.data_off + (c as usize - 2) * g.clus_bytes;
        for i in 0..g.clus_bytes / 32 {
            let e = &d[at + 32 * i..at + 32 * i + 32];
            if e[0] == 0 {
                return out;
            }
            if e[0] == 0xE5 {
                continue;
            }
            out.push((display(&e[..11]), e[11], u16le(e, 26) as u32, u32le(e, 28)));
        }
    }
    out
}

/// 客户端的 READDIR 分页环：自第 0 项起，`start += 本页项数` 续取到 more 为假。
fn readdir_all(f: &mut fat::Fat, path: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0usize;
    loop {
        let mut names = [0u8; DIR_PAGE_MAX];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut names, &mut ty);
        let more = match f.readdir_page(path, &mut page, start) {
            FatList::Names(m) => m,
            _ => panic!("READDIR 没给页"),
        };
        assert!(page.count() > 0 || !more, "空页却报 more（客户端会空转）");
        let blob = page.names().to_vec();
        out.extend(
            blob.split(|&b| b == 0)
                .map(|s| String::from_utf8_lossy(s).into_owned()),
        );
        if !more {
            return out;
        }
        start += page.count();
        assert!(start < 5000, "分页不收敛");
    }
}

/// 一片 GET（off 起至多 CHUNK 字节）。
fn get_at(f: &mut fat::Fat, name: &[u8], off: usize) -> Vec<u8> {
    let mut rep = [0u8; 256];
    match f.handle_get(name, off as u32, &mut rep, 7) {
        GetRes::Served(n) => parse_reply_get(&rep[..n]).unwrap().unwrap().data.to_vec(),
        _ => Vec::new(),
    }
}

#[test]
fn mkdir_creates_a_real_directory_with_dot_entries_and_rmdir_only_removes_it_when_empty() {
    let (mut f, _) = mount16();
    let free0 = free_clusters(&berry_sys::disk());
    assert_eq!(f.mkdir(b"WORK"), Some(ST_OK));
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "WORK").unwrap();
    assert_eq!(e.attr, 0x10);
    assert!(is_eoc(fatent(&d, e.first), 16), "目录自己的簇标链尾");
    let w = e.first;
    // `.` 指自己、`..` 指根（0），其余清零——在册项只有这两条。
    let es = dir_entries_in(&d, w);
    assert_eq!(es.len(), 2, "{es:?}");
    assert_eq!((es[0].0.as_str(), es[0].1, es[0].2), (".", 0x10, w));
    assert_eq!((es[1].0.as_str(), es[1].1, es[1].2), ("..", 0x10, 0));
    assert_eq!(free_clusters(&d), free0 - 1);
    assert!(matches!(f.stat(b"WORK"), FatStat::Ok(TYPE_DIR, 0)));
    // 同名已在（目录、文件）都回 ST_EXISTS；父路径是文件的子目录不归 FAT 层。
    assert_eq!(f.mkdir(b"WORK"), Some(ST_EXISTS));
    assert_eq!(f.mkdir(b"HELLO.TXT"), Some(ST_EXISTS));
    assert_eq!(f.mkdir(b"HELLO.TXT\0SUB"), None);
    // 把目录当文件写 / 读：类型冲突。
    assert_eq!(put_file(&mut f, b"WORK", &pattern(10)), (ST_BAD, 0));
    assert!(matches!(
        f.handle_get(b"WORK", 0, &mut [0u8; 256], 1),
        GetRes::IsDir
    ));
    // 子目录：`..` 指 WORK；空子目录删得掉，非空的父目录不删。
    assert_eq!(f.mkdir(b"WORK\0SUB"), Some(ST_OK));
    let d = berry_sys::disk();
    let sub = dir_entries_in(&d, w)
        .into_iter()
        .find(|x| x.0 == "SUB")
        .unwrap();
    assert_eq!(sub.1, 0x10);
    let es = dir_entries_in(&d, sub.2);
    assert_eq!((es[1].0.as_str(), es[1].2), ("..", w));
    assert_eq!(f.unlink(b"WORK", 0), Some(ST_NOEMPTY));
    assert_eq!(f.unlink(b"WORK\0SUB", 0), Some(ST_OK));
    assert!(matches!(f.stat(b"WORK\0SUB"), FatStat::Noent));
    assert_eq!(f.unlink(b"WORK", 0), Some(ST_OK));
    assert!(matches!(f.stat(b"WORK"), FatStat::Noent));
    let d = berry_sys::disk();
    assert!(find(&root_entries(&d), "WORK").is_none());
    assert_eq!(free_clusters(&d), free0, "两张目录的簇都放了");
    assert!(fat_mirrors_equal(&d));
}

#[test]
fn a_subdirectory_grows_across_clusters_and_every_entry_stays_listable_and_readable() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"BIGDIR"), Some(ST_OK));
    // 62 项占满首簇（`.`/`..` 之后），之后每簇 64 项：200 项 = 首簇 62 + 两整簇 128 + 10。
    const N: usize = 200;
    for i in 0..N {
        let name = format!("BIGDIR\0F{i:03}.BIN");
        assert_eq!(
            put_file(&mut f, name.as_bytes(), &pattern(100 + i)),
            (ST_OK, 0),
            "{name}"
        );
    }
    let d = berry_sys::disk();
    let big = find(&root_entries(&d), "BIGDIR").unwrap().first;
    let es = dir_entries_in(&d, big);
    let names: Vec<String> = es.iter().map(|e| e.0.clone()).collect();
    let mut want = vec![".".to_string(), "..".to_string()];
    want.extend((0..N).map(|i| format!("F{i:03}.BIN")));
    assert_eq!(names, want, "盘上次序 = 建立次序");
    assert_eq!(chain(&d, big).len(), 4);
    for (i, e) in es.iter().skip(2).enumerate() {
        assert_eq!(
            (e.1, e.3 as usize),
            (0x20, 100 + i),
            "第 {i} 项的属性与尺寸"
        );
    }
    // 每一件都读得回来（服务端走目录链，oracle 走簇链）。
    for i in 0..N {
        let name = format!("F{i:03}.BIN");
        let path = format!("BIGDIR\0{name}");
        assert_eq!(
            get_all(&mut f, path.as_bytes()).unwrap(),
            pattern(100 + i),
            "{path:?}"
        );
    }
    // READDIR 分页：列出来的恰是这 200 件，次序不变。
    let listed: Vec<String> = readdir_all(&mut f, b"BIGDIR")
        .into_iter()
        .filter(|n| n.starts_with('F'))
        .collect();
    assert_eq!(listed, want[2..]);
}

#[test]
fn a_subdirectory_stops_at_sixteen_clusters_without_losing_the_last_create() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"CAPDIR"), Some(ST_OK));
    let mut n = 0usize;
    let (full, mut stuck) = loop {
        let name = format!("CAPDIR\0C{n:04}.BIN");
        match put_file(&mut f, name.as_bytes(), &pattern(50)) {
            (ST_OK, 0) => n += 1,
            (st, now) => break (st, now),
        }
        assert!(n < 1100, "目录怎么也填不满");
    };
    assert_eq!(full, ST_FULL, "建了 {n} 个之后");
    assert_ne!(
        stuck, 0,
        "没建成的那一次：事务留在槽里，客户端攥着事务号好重试"
    );
    let d = berry_sys::disk();
    let cap = find(&root_entries(&d), "CAPDIR").unwrap().first;
    assert_eq!(chain(&d, cap).len(), 16, "目录链长帽");
    assert_eq!(dir_entries_in(&d, cap).len() - 2, n, "建成的每一项都在盘上");
    assert!(find(&root_entries(&d), "CAPDIR").is_some());
    // 满了之后那一次失败没在盘上留东西：删掉中间一项，同样的名字就建得进去（槽复用）。
    let before = free_clusters(&berry_sys::disk());
    assert_eq!(f.unlink(b"CAPDIR\0C0005.BIN", 0), Some(ST_OK));
    // 同一个名字、带着原事务号重发：槽里那份底稿还在，续写后关闭就成。
    let again = put_file_from(
        &mut f,
        format!("CAPDIR\0C{n:04}.BIN").as_bytes(),
        &pattern(50),
        stuck,
    );
    assert_eq!(again, (ST_OK, 0));
    stuck = 0;
    let _ = stuck;
    let d = berry_sys::disk();
    let names: Vec<String> = dir_entries_in(&d, cap).into_iter().map(|e| e.0).collect();
    assert_eq!(names.len() - 2, n, "删一个、建一个：项数不变");
    assert!(names.contains(&format!("C{n:04}.BIN")) && !names.contains(&"C0005.BIN".to_string()));
    assert_eq!(chain(&d, cap).len(), 16);
    assert_eq!(free_clusters(&d), before);
}

#[test]
fn the_root_directory_fills_up_cleanly_and_reuses_deleted_slots() {
    let (mut f, _) = mount16();
    let free0 = free_clusters(&berry_sys::disk());
    // 基准盘根目录 16 项：卷标 + HELLO + PATTERN + DATA，还剩 12 个槽。
    for i in 0..12 {
        let name = format!("R{i:02}.BIN");
        assert_eq!(
            put_file(&mut f, name.as_bytes(), &pattern(50)),
            (ST_OK, 0),
            "{name}"
        );
    }
    let full = put_file(&mut f, b"R99.BIN", &pattern(50));
    assert_eq!(full.0, ST_FULL);
    assert_ne!(full.1, 0, "没建成的那一次：事务留在槽里");
    assert_eq!(f.mkdir(b"NEWDIR"), Some(ST_FULL));
    let d = berry_sys::disk();
    assert_eq!(root_entries(&d).len(), 16);
    assert!(find(&root_entries(&d), "R99.BIN").is_none());
    assert_eq!(
        free_clusters(&d),
        free0 - 12,
        "满根目录上失败的那一次没白占簇"
    );
    // 删一个，空出的槽给下一个。
    let slot_of_r03 = root_index(&d, "R03.BIN");
    assert_eq!(f.unlink(b"R03.BIN", 0), Some(ST_OK));
    assert_eq!(
        put_file_from(&mut f, b"R99.BIN", &pattern(50), full.1),
        (ST_OK, 0)
    );
    let d = berry_sys::disk();
    assert_eq!(
        root_index(&d, "R99.BIN"),
        slot_of_r03,
        "复用的是刚删掉的那个槽"
    );
    assert_eq!(free_clusters(&d), free0 - 12);
    assert!(fat_mirrors_equal(&d));
}

#[test]
fn empty_files_extend_with_zeros_shrink_and_release_their_chain() {
    let (mut f, _) = mount16();
    let free0 = free_clusters(&berry_sys::disk());
    // 只发一个 TRUNC(0)：建空文件（首簇 0，不占簇）。
    assert_eq!(f.stage_trunc(b"EMPTY.TXT", 0, 0, 0), Some((ST_OK, 0)));
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "EMPTY.TXT").unwrap();
    assert_eq!((e.first, e.size), (0, 0));
    assert_eq!(get_all(&mut f, b"EMPTY.TXT").as_deref(), Some(&[][..]));
    assert_eq!(free_clusters(&d), free0);
    // 零扩到 3000：两簇，全是零。
    assert_eq!(f.stage_trunc(b"EMPTY.TXT", 3000, 0, 0), Some((ST_OK, 0)));
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "EMPTY.TXT").unwrap();
    assert_eq!((chain(&d, e.first).len(), e.size), (2, 3000));
    assert_eq!(read_file(&d, "EMPTY.TXT").unwrap(), vec![0u8; 3000]);
    // 中间写一片再按原长关闭。
    let (r, x) = put_chunk(&mut f, b"EMPTY.TXT", 1000, &pattern(200), 0);
    assert_eq!(r, Ok(()));
    assert_eq!(f.stage_trunc(b"EMPTY.TXT", 3000, x, 0), Some((ST_OK, 0)));
    let mut want = vec![0u8; 3000];
    want[1000..1200].copy_from_slice(&pattern(200));
    assert_eq!(get_all(&mut f, b"EMPTY.TXT").unwrap(), want);
    // 截到 1200：一簇，前段原样。
    assert_eq!(f.stage_trunc(b"EMPTY.TXT", 1200, 0, 0), Some((ST_OK, 0)));
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "EMPTY.TXT").unwrap();
    assert_eq!(chain(&d, e.first).len(), 1);
    assert_eq!(
        get_all(&mut f, b"EMPTY.TXT").unwrap(),
        want[..1200].to_vec()
    );
    // 截到 0：链释放，首簇回 0。
    assert_eq!(f.stage_trunc(b"EMPTY.TXT", 0, 0, 0), Some((ST_OK, 0)));
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "EMPTY.TXT").unwrap();
    assert_eq!((e.first, e.size), (0, 0));
    assert_eq!(free_clusters(&d), free0);
}

#[test]
fn the_one_mebibyte_file_cap_is_exact() {
    const MAX: usize = 1024 * 1024;
    let (mut f, _) = mount16();
    let tail = pattern(CHUNK);
    // 越帽一片：拒；不占槽、不动盘。
    let (r, now) = put_chunk(&mut f, b"BIG.BIN", (MAX - 10) as u32, &tail, 0);
    assert_eq!((r, now), (Err(ST_FULL), 0));
    assert_eq!(read_file(&berry_sys::disk(), "BIG.BIN"), None);
    // 恰到帽：末一片落在 [MAX-192, MAX)。
    let (r, x) = put_chunk(&mut f, b"BIG.BIN", (MAX - CHUNK) as u32, &tail, 0);
    assert_eq!(r, Ok(()));
    assert_eq!(
        f.stage_trunc(b"BIG.BIN", MAX as u32, x, 0),
        Some((ST_OK, 0))
    );
    let d = berry_sys::disk();
    let e = find(&root_entries(&d), "BIG.BIN").unwrap();
    assert_eq!(
        (e.size as usize, chain(&d, e.first).len()),
        (MAX, 512),
        "1 MiB / 2048 = 512 簇"
    );
    assert_eq!(get_at(&mut f, b"BIG.BIN", MAX - CHUNK), tail);
    assert_eq!(
        get_at(&mut f, b"BIG.BIN", MAX),
        Vec::<u8>::new(),
        "文件尾之后是空片"
    );
    assert_eq!(get_at(&mut f, b"BIG.BIN", 0), vec![0u8; CHUNK]);
    // TRUNC 超帽：拒，文件原样。
    assert_eq!(
        f.stage_trunc(b"BIG.BIN", (MAX + 1) as u32, 0, 0),
        Some((ST_FULL, 0))
    );
    assert_eq!(
        read_file(&berry_sys::disk(), "BIG.BIN").map(|v| v.len()),
        Some(MAX)
    );
}

#[test]
fn an_idle_flush_that_fails_keeps_the_slot_and_backs_off_until_it_succeeds() {
    let (mut f, _) = mount16();
    let t0 = berry_sys::now_ns();
    let a = pattern(300);
    let (r, x1) = put_chunk(&mut f, b"LOG.TXT", 0, &a, 0);
    assert_eq!(r, Ok(()));
    // 到点落盘，第一笔盘写就失败：槽原样留着。
    berry_sys::set_write_fail_at(Some(berry_sys::io_counts().1 + 1));
    assert!(!f.idle_flush(t0 + IDLE_NS));
    berry_sys::set_write_fail_at(None);
    assert_eq!(
        get_all(&mut f, b"LOG.TXT").as_deref(),
        Some(&a[..]),
        "槽里的内容还在"
    );
    assert_eq!(read_file(&berry_sys::disk(), "LOG.TXT"), None);
    // 重试间隔加倍：一秒、两秒、四秒封顶。
    let mut now = t0 + IDLE_NS;
    for (i, gap) in [
        1_000_000_000u64,
        2_000_000_000,
        4_000_000_000,
        4_000_000_000,
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(
            f.idle_deadline(),
            Some(now + gap),
            "第 {} 次重试的到点时刻",
            i + 1
        );
        berry_sys::set_write_fail_at(Some(berry_sys::io_counts().1 + 1));
        assert!(!f.idle_flush(now + gap - 1), "差一纳秒不到点");
        assert!(!f.idle_flush(now + gap), "第 {} 次重试", i + 1);
        berry_sys::set_write_fail_at(None);
        now += gap;
    }
    // 主人一续写，连败清零：到点回到半秒之后；这次盘好了，落盘。
    let b = pattern(100);
    let (r, x2) = put_chunk(&mut f, b"LOG.TXT", 300, &b, x1);
    assert_eq!(r, Ok(()));
    assert_eq!(f.idle_deadline(), Some(berry_sys::now_ns() + IDLE_NS));
    assert!(f.idle_flush(berry_sys::now_ns() + IDLE_NS));
    let mut whole = a.clone();
    whole.extend_from_slice(&b);
    assert_eq!(
        read_file(&berry_sys::disk(), "LOG.TXT").as_deref(),
        Some(&whole[..])
    );
    let _ = x2;
}

#[test]
fn the_entry_that_makes_a_directory_grow_is_listed_and_readable_right_away() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"GROW"), Some(ST_OK));
    let g = find(&root_entries(&berry_sys::disk()), "GROW")
        .unwrap()
        .first;
    // 首簇放得下 `.`、`..` 和 61 项（第 64 格是终结标记）；第 62 项让目录长出第二簇。
    for i in 0..61 {
        let path = format!("GROW\0G{i:03}.BIN");
        assert_eq!(
            put_file(&mut f, path.as_bytes(), &pattern(300)),
            (ST_OK, 0),
            "{path:?}"
        );
    }
    assert_eq!(chain(&berry_sys::disk(), g).len(), 1);
    assert_eq!(
        put_file(&mut f, b"GROW\0G061.BIN", &pattern(300)),
        (ST_OK, 0)
    );
    let d = berry_sys::disk();
    assert_eq!(chain(&d, g).len(), 2, "目录长了一簇");
    // 盘面合规范：终结标记之后没有活项——按规范读盘的 oracle（遇 0x00 即停）列得出全部 62 项。
    let listed: Vec<String> = dir_entries_in(&d, g).into_iter().map(|e| e.0).collect();
    let mut want = vec![".".to_string(), "..".to_string()];
    want.extend((0..62).map(|i| format!("G{i:03}.BIN")));
    let mut report = Vec::new();
    if listed != want {
        report.push(format!(
            "按 FAT 规范读盘（遇终结标记即停）只看得到 {} 项：{listed:?}",
            listed.len()
        ));
    }
    // 服务端的读面当场就认得它。
    if !matches!(f.stat(b"GROW\0G061.BIN"), FatStat::Ok(TYPE_FILE, 300)) {
        report.push("STAT 看不见刚建成的这一项".to_string());
    }
    if get_all(&mut f, b"GROW\0G061.BIN").as_deref() != Some(&pattern(300)[..]) {
        report.push("GET 读不到刚建成的这一项".to_string());
    }
    let names: Vec<String> = readdir_all(&mut f, b"GROW")
        .into_iter()
        .filter(|n| n.starts_with('G'))
        .collect();
    if names.len() != 62 || !names.contains(&"G061.BIN".to_string()) {
        report.push(format!("READDIR 只列出 {} 项", names.len()));
    }
    // 再建一项：次序仍是建立次序。
    assert_eq!(
        put_file(&mut f, b"GROW\0G062.BIN", &pattern(300)),
        (ST_OK, 0)
    );
    let names: Vec<String> = readdir_all(&mut f, b"GROW")
        .into_iter()
        .filter(|n| n.starts_with('G'))
        .collect();
    if names
        != want[2..]
            .iter()
            .cloned()
            .chain(["G062.BIN".to_string()])
            .collect::<Vec<_>>()
    {
        report.push(format!("再建一项后 READDIR 的次序不对：{:?}", &names[58..]));
    }
    assert!(report.is_empty(), "{}", report.join("；"));
}

#[test]
fn a_directory_left_in_the_older_layout_heals_when_the_next_entry_is_created() {
    // 更正之前的目录长簇把「让目录长簇的那一项」写在新簇第 0 格、终结标记留在旧簇末格。
    // 那样的盘面不改（挂载只报数不写盘）：读面到终结标记就停，看不见那一项；再建一项
    // 落进旧簇末格，它就回到可见面上。这里手工把一张新式盘面改成旧式布局来验这条。
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"OLD"), Some(ST_OK));
    let g = find(&root_entries(&berry_sys::disk()), "OLD")
        .unwrap()
        .first;
    for i in 0..62 {
        let path = format!("OLD\0H{i:03}.BIN");
        assert_eq!(
            put_file(&mut f, path.as_bytes(), &pattern(300)),
            (ST_OK, 0),
            "{path:?}"
        );
    }
    let d = berry_sys::disk();
    let ch = chain(&d, g);
    assert_eq!(ch.len(), 2);
    let geo = geo(&d);
    let last_of_first = geo.data_off + (ch[0] as usize - 2) * geo.clus_bytes + 63 * 32;
    let first_of_second = geo.data_off + (ch[1] as usize - 2) * geo.clus_bytes;
    // 旧式布局：H061 挪到第二簇首格，旧簇末格还原成终结标记。
    let moved = d[last_of_first..last_of_first + 32].to_vec();
    assert_eq!(&moved[..11], b"H061    BIN");
    berry_sys::disk_poke(first_of_second, &moved);
    berry_sys::disk_poke(last_of_first, &[0u8; 32]);
    let d = berry_sys::disk();
    assert_eq!(dir_entries_in(&d, g).len(), 63, "按规范读盘只看得到 63 项");
    // 重挂：读面照规范——看不见 H061；写面（查目录）看得见它，不许同名再建。
    let mut f = remount();
    assert!(matches!(f.stat(b"OLD\0H061.BIN"), FatStat::Noent));
    assert_eq!(get_all(&mut f, b"OLD\0H061.BIN"), None);
    assert_eq!(f.mkdir(b"OLD\0H061.BIN"), Some(ST_EXISTS));
    // 再建一项：落进旧簇末格，H061 回到可见面上；盘面从此规范。
    assert_eq!(
        put_file(&mut f, b"OLD\0H062.BIN", &pattern(300)),
        (ST_OK, 0)
    );
    assert!(matches!(
        f.stat(b"OLD\0H061.BIN"),
        FatStat::Ok(TYPE_FILE, 300)
    ));
    assert_eq!(get_all(&mut f, b"OLD\0H061.BIN").unwrap(), pattern(300));
    let d = berry_sys::disk();
    let names: Vec<String> = dir_entries_in(&d, g).into_iter().map(|e| e.0).collect();
    let mut want = vec![".".to_string(), "..".to_string()];
    want.extend((0..61).map(|i| format!("H{i:03}.BIN")));
    // 盘面次序是格子次序：新项 H062 落在旧簇末格，H061 还在第二簇首格——都在终结标记之前了。
    want.extend(["H062.BIN".to_string(), "H061.BIN".to_string()]);
    assert_eq!(names, want);
    let listed: Vec<String> = readdir_all(&mut f, b"OLD")
        .into_iter()
        .filter(|n| n.starts_with('H'))
        .collect();
    assert_eq!(listed, want[2..].to_vec(), "READDIR 与盘面同一个次序");
}

// ————————————————————— 满盘、会话毒化、建删目录的写失败 —————————————————————

/// 把盘写满：先放约 98 簇一档的大文件（一个目录离 16 簇的帽远得很），再用一簇的小文件
/// 填零头。没建成的最后一个由它的主人截到 0 收尾（空文件不要簇）。回 (大文件数, 小文件数)。
fn fill_disk(f: &mut fat::Fat, dir: &str) -> (usize, usize) {
    let (mut big, mut small) = (0usize, 0usize);
    let mut stuck;
    loop {
        let path = format!("{dir}\0B{big:03}.BIN");
        match put_file(f, path.as_bytes(), &pattern(200_000)) {
            (ST_OK, 0) => big += 1,
            (st, now) => {
                assert_eq!(st, ST_FULL, "大文件建了 {big} 个之后");
                stuck = now;
                break;
            }
        }
        assert!(big < 60);
    }
    assert_ne!(
        stuck, 0,
        "没建成的那一次事务留在槽里，客户端攥着事务号好收尾"
    );
    assert_eq!(
        f.stage_trunc(format!("{dir}\0B{big:03}.BIN").as_bytes(), 0, stuck, 0),
        Some((ST_OK, 0))
    );
    loop {
        let path = format!("{dir}\0S{small:03}.BIN");
        match put_file(f, path.as_bytes(), &pattern(100)) {
            (ST_OK, 0) => small += 1,
            (st, now) => {
                assert_eq!(st, ST_FULL, "小文件建了 {small} 个之后");
                stuck = now;
                break;
            }
        }
        assert!(small < 200);
    }
    assert_eq!(
        f.stage_trunc(format!("{dir}\0S{small:03}.BIN").as_bytes(), 0, stuck, 0),
        Some((ST_OK, 0))
    );
    assert_eq!(free_clusters(&berry_sys::disk()), 0, "盘满");
    (big, small)
}

#[test]
fn a_full_disk_refuses_new_data_without_touching_the_image_and_heals_when_space_is_freed() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"FULL"), Some(ST_OK));
    let free0 = free_clusters(&berry_sys::disk());
    let (big, small) = fill_disk(&mut f, "FULL");
    // 满盘上把一个大文件改小：新链得先有地方，旧链这时还占着——回满；盘面一字节不动。
    let before = berry_sys::disk();
    let (st, x) = put_file(&mut f, b"FULL\0B000.BIN", &pattern(100));
    assert_eq!(st, ST_FULL);
    assert_ne!(x, 0, "没写成的事务留在槽里");
    assert_eq!(berry_sys::disk(), before);
    // 主人截到 0 收尾：不要新簇，旧链就地释放。
    let big_clusters = free0 / big.max(1);
    let _ = big_clusters;
    assert_eq!(f.stage_trunc(b"FULL\0B000.BIN", 0, x, 0), Some((ST_OK, 0)));
    let freed = free_clusters(&berry_sys::disk());
    assert!(freed >= 98, "一个大文件的链放出来了（{freed} 簇）");
    // 删除也不需要新簇。
    assert_eq!(f.unlink(b"FULL\0B001.BIN", 0), Some(ST_OK));
    assert!(free_clusters(&berry_sys::disk()) >= 2 * freed);
    assert_eq!(
        put_file(&mut f, b"FULL\0NEW.BIN", &pattern(3000)),
        (ST_OK, 0)
    );
    assert_eq!(
        free_clusters(&berry_sys::disk()),
        2 * freed - 2,
        "新文件两簇"
    );
    let _ = small;
    assert!(fat_mirrors_equal(&berry_sys::disk()));
    assert_eq!(
        free_via_statfs(&mut f),
        free_clusters(&berry_sys::disk()) as u32
    );
}

#[test]
fn a_dead_owner_s_transaction_that_cannot_be_committed_releases_the_slot_once_space_is_freed() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"FULL"), Some(ST_OK));
    fill_disk(&mut f, "FULL");
    let full = find(&root_entries(&berry_sys::disk()), "FULL")
        .unwrap()
        .first;
    // 一个写者在满盘上开了事务就退出了：它的内容落不了盘。
    let owner = berry_sys::spawn_process(false);
    let (r, x) = f
        .stage_put(b"FULL\0GONE.BIN", 0, &pattern(5000)[..CHUNK], 0, owner)
        .unwrap();
    assert!(matches!(r, StageRes::Staged) && x != 0);
    assert!(berry_sys::kill(owner));
    // 别的写者来写：先替死者落盘——落不下，这一笔也成不了；如实回满。
    let (r, _) = put_chunk(&mut f, b"FULL\0OTHER.BIN", 0, &[0x4Fu8; 10], 0);
    assert_eq!(r, Err(ST_FULL));
    assert!(
        !dir_entries_in(&berry_sys::disk(), full)
            .iter()
            .any(|e| e.0 == "GONE.BIN"),
        "死者的内容还没落盘"
    );
    // 删掉一个大文件腾出地方：闲置落盘的下一回把死者的内容落了盘、槽让出来。
    assert_eq!(f.unlink(b"FULL\0B000.BIN", 0), Some(ST_OK));
    assert!(f.idle_flush(berry_sys::now_ns() + IDLE_NS));
    let names: Vec<String> = readdir_all(&mut f, b"FULL")
        .into_iter()
        .filter(|s| s.starts_with('G'))
        .collect();
    assert_eq!(names, ["GONE.BIN".to_string()]);
    let (r, x2) = put_chunk(&mut f, b"FULL\0OTHER.BIN", 0, &[0x4Fu8; 10], 0);
    assert_eq!(r, Ok(()));
    assert_eq!(
        f.stage_trunc(b"FULL\0OTHER.BIN", 10, x2, 0),
        Some((ST_OK, 0))
    );
}

#[test]
fn a_lost_reply_poisons_the_block_session_and_the_face_degrades_deterministically() {
    let (mut f, _) = mount16();
    assert_eq!(put_file(&mut f, b"A.BIN", &pattern(5000)), (ST_OK, 0));
    let free_clean = free_via_statfs(&mut f); // 空闲缓存此刻是净的
                                              // 块服务的一次应答丢了：收侧超时 = 会话毒化。
    berry_sys::set_drop_next_reply(true);
    assert_eq!(get_all(&mut f, b"PATTERN.BIN"), None);
    // 此后 FAT 面确定性回坏：读、删、建目录、提交；不再发一笔盘 IO。
    let (reads, writes) = berry_sys::io_counts();
    assert_eq!(get_all(&mut f, b"HELLO.TXT"), None);
    assert!(matches!(
        f.handle_get(b"DATA\0NOTE.TXT", 0, &mut [0u8; 256], 1),
        GetRes::Bad
    ));
    assert_eq!(f.unlink(b"HELLO.TXT", 0), Some(ST_BAD));
    assert_eq!(f.mkdir(b"NODIR"), Some(ST_BAD));
    let (r, x) = put_chunk(&mut f, b"B.BIN", 0, &pattern(100), 0);
    assert_eq!(r, Ok(()), "PUT 分片只进暂存槽，不碰盘");
    assert_eq!(
        f.stage_trunc(b"B.BIN", 100, x, 0),
        Some((ST_BAD, x)),
        "提交要写盘：拒，事务留在槽里"
    );
    assert_eq!(
        berry_sys::io_counts(),
        (reads, writes),
        "毒化后一笔盘 IO 都不发"
    );
    // 不碰盘的面照常：暂存内容读得到；根目录镜像里的 STAT；空闲缓存净着时的 STATFS（冻结真值）。
    assert_eq!(get_all(&mut f, b"B.BIN").unwrap(), pattern(100));
    assert!(matches!(f.stat(b"HELLO.TXT"), FatStat::Ok(TYPE_FILE, 28)));
    assert_eq!(free_via_statfs(&mut f), free_clean);
    // 盘面没被毒化后的任何尝试动过。
    assert!(matches!(f.stat(b"NODIR"), FatStat::Noent));
    assert_eq!(find(&root_entries(&berry_sys::disk()), "NODIR"), None);
    assert!(fat_mirrors_equal(&berry_sys::disk()));
}

#[test]
fn mkdir_and_rmdir_interrupted_at_any_sector_write_leave_a_mountable_image() {
    let mut report: Vec<String> = Vec::new();
    // 先量一次 mkdir / rmdir 各写几个扇区。
    let (w_mkdir, w_rmdir) = {
        let (mut f, _) = mount16();
        let a = berry_sys::io_counts().1;
        assert_eq!(f.mkdir(b"W"), Some(ST_OK));
        let b = berry_sys::io_counts().1;
        assert_eq!(f.unlink(b"W", 0), Some(ST_OK));
        (b - a, berry_sys::io_counts().1 - b)
    };
    assert_eq!(
        (w_mkdir, w_rmdir),
        (7, 3),
        "建目录：目录簇 4 + 双 FAT 2 + 父目录项 1；删空目录：目录项 1 + 双 FAT 2"
    );
    for k in 1..=w_mkdir {
        // (a) 失败后原地重试
        let (mut f, _) = mount16();
        let free0 = free_clusters(&berry_sys::disk());
        berry_sys::set_write_fail_at(Some(berry_sys::io_counts().1 + k));
        let st = f.mkdir(b"W");
        berry_sys::set_write_fail_at(None);
        if st != Some(ST_BAD) {
            report.push(format!("mkdir k = {k}：回 {st:?}（该 ST_BAD）"));
        }
        if !matches!(f.stat(b"W"), FatStat::Noent) {
            report.push(format!("mkdir k = {k}：失败的建目录之后内存里却有了它"));
        }
        if f.mkdir(b"W") != Some(ST_OK) {
            report.push(format!("mkdir k = {k}：原地重试没成"));
        }
        let d = berry_sys::disk();
        let es: Vec<_> = root_entries(&d)
            .into_iter()
            .filter(|e| e.name11 == *b"W          ")
            .collect();
        if es.len() != 1 || !matches!(f.stat(b"W"), FatStat::Ok(TYPE_DIR, 0)) {
            report.push(format!("mkdir k = {k}：重试后目录项数 = {}", es.len()));
        }
        if free_clusters(&d) != free0 - 1 {
            report.push(format!(
                "mkdir k = {k}：重试后漏簇——空闲 {}，该 {}",
                free_clusters(&d),
                free0 - 1
            ));
        }
        if !fat_mirrors_equal(&d) {
            report.push(format!("mkdir k = {k}：重试后双 FAT 不一致"));
        }
        // (b) 失败后直接掉电：重挂后目录从没露过面；再建一次就成。
        drop(f);
        let (mut f, _) = mount16();
        berry_sys::set_write_fail_at(Some(berry_sys::io_counts().1 + k));
        let _ = f.mkdir(b"W");
        berry_sys::set_write_fail_at(None);
        drop(f);
        let mut f = remount();
        if !matches!(f.stat(b"W"), FatStat::Noent) {
            report.push(format!("mkdir k = {k}：掉电重挂后半截目录露面了"));
        }
        if f.mkdir(b"W") != Some(ST_OK) || !matches!(f.stat(b"W"), FatStat::Ok(TYPE_DIR, 0)) {
            report.push(format!("mkdir k = {k}：掉电重挂后再建目录没成"));
        }
        let d = berry_sys::disk();
        if !fat_mirrors_equal(&d) || free_via_statfs(&mut f) != free_clusters(&d) as u32 {
            report.push(format!(
                "mkdir k = {k}：掉电重挂再建之后盘面 / STATFS 不一致"
            ));
        }
        if !matches!(f.unlink(b"W", 0), Some(ST_OK)) {
            report.push(format!("mkdir k = {k}：建出来的空目录删不掉"));
        }
    }
    for k in 1..=w_rmdir {
        // (a) 失败后原地重试
        let (mut f, _) = mount16();
        let free0 = free_clusters(&berry_sys::disk());
        assert_eq!(f.mkdir(b"W"), Some(ST_OK));
        berry_sys::set_write_fail_at(Some(berry_sys::io_counts().1 + k));
        let st = f.unlink(b"W", 0);
        berry_sys::set_write_fail_at(None);
        if st != Some(ST_BAD) {
            report.push(format!("rmdir k = {k}：回 {st:?}（该 ST_BAD）"));
        }
        let again = f.unlink(b"W", 0);
        if again != Some(ST_OK) && again != Some(ST_NOENT) {
            report.push(format!("rmdir k = {k}：原地重试回 {again:?}"));
        }
        // 目录项先落盘、簇链后释放：卡在中间，那张目录自己的簇可能漏掉（至多一簇——文档写的
        //「最坏是簇泄漏」）；双 FAT 只写了一份的那一半，要等下一次写到同一个 FAT 扇区才合拢。
        assert_eq!(put_file(&mut f, b"AFTER.BIN", &pattern(50)), (ST_OK, 0));
        let d = berry_sys::disk();
        if find(&root_entries(&d), "W").is_some() {
            report.push(format!("rmdir k = {k}：重试之后目录还在"));
        }
        let free = free_clusters(&d);
        if !(free0 - 2..=free0 - 1).contains(&free) {
            report.push(format!(
                "rmdir k = {k}：重试之后漏簇——空闲 {free}，该是 {free0} 少一〔收尾文件〕或少二〔再搭上目录自己那一簇〕"
            ));
        }
        if !fat_mirrors_equal(&d) {
            report.push(format!("rmdir k = {k}：其后的提交没把双 FAT 合拢"));
        }
        // (b) 失败后直接掉电：重挂后要么目录还在（删得掉），要么已没了；两种都不留坏面。
        drop(f);
        let (mut f, _) = mount16();
        assert_eq!(f.mkdir(b"W"), Some(ST_OK));
        berry_sys::set_write_fail_at(Some(berry_sys::io_counts().1 + k));
        let _ = f.unlink(b"W", 0);
        berry_sys::set_write_fail_at(None);
        drop(f);
        let mut f = remount();
        match f.unlink(b"W", 0) {
            Some(ST_OK) | Some(ST_NOENT) => {}
            other => report.push(format!("rmdir k = {k}：掉电重挂后再删回 {other:?}")),
        }
        assert_eq!(put_file(&mut f, b"AFTER.BIN", &pattern(50)), (ST_OK, 0));
        let d = berry_sys::disk();
        if find(&root_entries(&d), "W").is_some() {
            report.push(format!("rmdir k = {k}：掉电重挂再删之后目录还在"));
        }
        if !fat_mirrors_equal(&d) || free_via_statfs(&mut f) != free_clusters(&d) as u32 {
            report.push(format!(
                "rmdir k = {k}：掉电重挂再删之后盘面 / STATFS 不一致"
            ));
        }
    }
    assert!(report.is_empty(), "{}", report.join("；"));
}

// ————————————————————— 根面的 LIST 与分页 —————————————————————

#[test]
fn the_root_listing_shadows_ram_names_appends_the_staged_name_and_honours_the_separator() {
    let (mut f, _) = mount16();
    let mut buf = [0u8; 256];
    // RAM 根名表为空：卷标不列，文件与目录按盘面次序。
    let n = f.append_names(&[], &mut buf, 0, b' ');
    assert_eq!(&buf[..n], b"HELLO.TXT PATTERN.BIN DATA");
    // RAM 里有同名的（文件或目录都算）：盘上那一项被影子掉。
    let ram: Vec<&[u8]> = vec![b"PATTERN.BIN", b"DATA"];
    let n = f.append_names(&ram, &mut buf, 0, b' ');
    assert_eq!(&buf[..n], b"HELLO.TXT");
    assert_eq!(f.count_root_names(&ram), 1);
    assert_eq!(f.count_root_names(&[]), 3);
    // 槽里有一个还没落盘的根文件：尾接；RAM 同名影子它。
    let (r, x) = put_chunk(&mut f, b"NEW.TXT", 0, &pattern(50), 0);
    assert_eq!(r, Ok(()));
    let n = f.append_names(&[], &mut buf, 0, b' ');
    assert_eq!(&buf[..n], b"HELLO.TXT PATTERN.BIN DATA NEW.TXT");
    let n = f.append_names(&[b"NEW.TXT"], &mut buf, 0, b' ');
    assert_eq!(&buf[..n], b"HELLO.TXT PATTERN.BIN DATA");
    assert_eq!(f.count_root_names(&[]), 4);
    // 续列分隔符由调用方给：换 NUL 就全是 NUL——尾接的那一项之前也是。
    let n = f.append_names(&[], &mut buf, 0, 0);
    let names: Vec<&[u8]> = buf[..n].split(|&b| b == 0).collect();
    assert_eq!(
        names,
        vec![
            &b"HELLO.TXT"[..],
            &b"PATTERN.BIN"[..],
            &b"DATA"[..],
            &b"NEW.TXT"[..]
        ]
    );
    // 接在 RAM 名后面：首分隔符只在「前面已有名」时补。
    let ram = b"RAMNAME.BIN";
    buf[..ram.len()].copy_from_slice(ram);
    let n = f.append_names(&[], &mut buf, ram.len(), b' ');
    assert_eq!(&buf[..n], b"RAMNAME.BIN HELLO.TXT PATTERN.BIN DATA NEW.TXT");
    // 落盘之后它就是盘上的一项，不再靠尾接。
    assert_eq!(f.stage_trunc(b"NEW.TXT", 50, x, 0), Some((ST_OK, 0)));
    let n = f.append_names(&[], &mut buf, 0, b' ');
    assert_eq!(&buf[..n], b"HELLO.TXT PATTERN.BIN DATA NEW.TXT");
    assert_eq!(f.count_root_names(&[]), 4);
}

#[test]
fn the_root_listing_stops_at_the_list_cap_without_cutting_a_name() {
    const CAP: usize = 200; // LIST_MAX
    let (mut f, _) = mount16();
    let mut want: Vec<Vec<u8>> = vec![
        b"HELLO.TXT".to_vec(),
        b"PATTERN.BIN".to_vec(),
        b"DATA".to_vec(),
    ];
    for i in 0..12 {
        let name = format!("R{i:07}.BIN");
        assert_eq!(name.len(), 12);
        assert_eq!(put_file(&mut f, name.as_bytes(), &pattern(10)), (ST_OK, 0));
        want.push(name.into_bytes());
    }
    let (r, _) = put_chunk(&mut f, b"STAGED.BIN", 0, &pattern(10), 0);
    assert_eq!(r, Ok(()));
    // RAM 名先占一段：13 个 12 字符的名（168 字节），其后才轮到盘上的。
    let ram_list = b"AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA AAAAAAAAAAAA".to_vec();
    assert_eq!(ram_list.len(), 168);
    let mut buf = [0xEEu8; 256];
    buf[..ram_list.len()].copy_from_slice(&ram_list);
    let n = f.append_names(&[], &mut buf, ram_list.len(), b' ');
    // 期望按名单规则手写：前面已有名就先补一个分隔符；装不下的那一项起整段停手；尾接的
    // 暂存名另过一次同样的预算。RAM 段 168 字节：+10（HELLO.TXT）+12（PATTERN.BIN）
    // +5（DATA）= 195；再装 12 字符的 R0000000.BIN 要 13，超帽，停。
    let mut expect = ram_list.clone();
    for name in &want {
        if expect.len() + 1 + name.len() > CAP {
            break;
        }
        expect.push(b' ');
        expect.extend_from_slice(name);
    }
    let staged = b"STAGED.BIN";
    if expect.len() + 1 + staged.len() <= CAP {
        expect.push(b' ');
        expect.extend_from_slice(staged);
    }
    assert_eq!(expect.len(), 195);
    assert_eq!(&buf[..n], &expect[..], "名单与独立手写的预算逐字节一致");
    assert!(n <= CAP);
    assert!(n < CAP, "这一组本来就该撞帽（否则没测到截断）");
    assert_eq!(&buf[n..], &[0xEEu8; 256][n..], "帽之后的字节一字不动");
}

#[test]
fn the_root_readdir_page_follows_the_listing_and_pages_from_any_start() {
    let (mut f, _) = mount16();
    let mut want: Vec<String> = vec!["HELLO.TXT".into(), "PATTERN.BIN".into()];
    for i in 0..12 {
        let name = format!("R{i:07}.BIN");
        assert_eq!(put_file(&mut f, name.as_bytes(), &pattern(10)), (ST_OK, 0));
        want.push(name);
    }
    let (r, _) = put_chunk(&mut f, b"STAGED.BIN", 0, &pattern(10), 0);
    assert_eq!(r, Ok(()));
    let ram: Vec<&[u8]> = vec![b"DATA"];
    let mut got: Vec<(String, u8)> = Vec::new();
    let mut start = 0usize;
    loop {
        let mut names = [0u8; DIR_PAGE_MAX];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut names, &mut ty);
        let more = f.append_names_page(&ram, &mut page, start);
        let blob = page.names().to_vec();
        let types = page.types().to_vec();
        assert_eq!(
            blob.split(|&b| b == 0).count(),
            types.len(),
            "名数与类型数一一对应"
        );
        got.extend(
            blob.split(|&b| b == 0)
                .zip(types)
                .map(|(s, t)| (String::from_utf8_lossy(s).into_owned(), t)),
        );
        if !more {
            break;
        }
        start += page.count();
        assert!(start < 100);
    }
    let mut expect: Vec<(String, u8)> = want.into_iter().map(|s| (s, TYPE_FILE)).collect();
    expect.push(("STAGED.BIN".into(), TYPE_FILE));
    assert_eq!(got, expect, "RAM 影子掉的 DATA 不列；尾接的暂存名算文件");
    // 起点落在目录尾之后：空页、不报 more（两页之间目录缩了）。
    let mut names = [0u8; DIR_PAGE_MAX];
    let mut ty = [0u8; DIR_PAGE_MAX_CNT];
    let mut page = DirPage::new(&mut names, &mut ty);
    assert!(!f.append_names_page(&ram, &mut page, 100));
    assert_eq!(page.count(), 0);
}

#[test]
fn remount_walks_deep_and_wide_directories_without_touching_the_disk() {
    let (mut f, _) = mount16();
    // 深：七层子目录，每层一件文件。
    let mut nested = Vec::new();
    let mut dir = String::new();
    for k in 1..=7 {
        dir = if dir.is_empty() {
            format!("D{k}")
        } else {
            format!("{dir}\0D{k}")
        };
        assert_eq!(f.mkdir(dir.as_bytes()), Some(ST_OK), "{dir:?}");
        let file = format!("{dir}\0F.BIN");
        assert_eq!(
            put_file(&mut f, file.as_bytes(), &pattern(100 + k)),
            (ST_OK, 0),
            "{file:?}"
        );
        nested.push(file);
    }
    // 宽：一个 16 簇到帽的目录。
    assert_eq!(f.mkdir(b"WIDE"), Some(ST_OK));
    let mut wide = 0usize;
    loop {
        let path = format!("WIDE\0W{wide:04}.BIN");
        match put_file(&mut f, path.as_bytes(), &pattern(10)) {
            (ST_OK, 0) => wide += 1,
            (st, _) => {
                assert_eq!(st, ST_FULL);
                break;
            }
        }
        assert!(wide < 1100);
    }
    assert_eq!(
        wide, 1021,
        "16 簇 × 64 格 − `.`/`..` 两格 − 末簇一格终结标记"
    );
    let before = berry_sys::disk();
    // 重挂：走查读一遍全部目录簇，盘面一个字节都不写。
    let mut f = remount();
    assert_eq!(berry_sys::disk(), before, "挂载不写盘");
    let walked = berry_sys::io_counts().0; // 假内核重置后从 0 数起：这些都是这次挂载读的
    assert!(
        walked >= 16 * 4,
        "到帽的目录 16 簇 × 4 扇区都得读一遍（读了 {walked}）"
    );
    for (k, file) in nested.iter().enumerate() {
        let want = pattern(101 + k);
        let mut ok = false;
        if let FatStat::Ok(ty, size) = f.stat(file.as_bytes()) {
            ok = ty == TYPE_FILE && size as usize == want.len();
        }
        assert!(ok, "{file:?}：重挂后 STAT 认不出它");
        assert_eq!(get_all(&mut f, file.as_bytes()).unwrap(), want, "{file:?}");
    }
    let names: Vec<String> = readdir_all(&mut f, b"WIDE")
        .into_iter()
        .filter(|n| n.starts_with('W'))
        .collect();
    assert_eq!(names.len(), wide);
    assert_eq!(
        free_via_statfs(&mut f),
        free_clusters(&berry_sys::disk()) as u32
    );
    assert_eq!(berry_sys::disk(), before, "读面与 STATFS 也不写盘");
}

// ————————————————————— 分派层：根 overlay 全景（RAM + FAT + 暂存名）—————————————————————

fn root_view(fat: &mut Option<fat::Fat>, private: bool) -> dispatch::Root<'_> {
    if private {
        private_root_view(fat, b"DATA\0APP", b"SBX\0APP")
    } else {
        dispatch::Root::Public(fat.as_ref())
    }
}

fn private_root_view<'a>(
    fat: &'a mut Option<fat::Fat>,
    ram: &'a [u8],
    volume: &'a [u8],
) -> dispatch::Root<'a> {
    dispatch::Root::Private {
        ram,
        volume,
        fat: fat.as_mut(),
    }
}

fn root_reply(tree: &Tree, view: dispatch::Root<'_>, req: Req<'_>) -> Vec<u8> {
    let mut rep = [0u8; 256];
    let mut names = [0u8; DIR_PAGE_MAX];
    let mut ty = [0u8; 2];
    let n = view.reply(tree, &mut rep, 7, req, DirPage::new(&mut names, &mut ty));
    assert_eq!(berry_fsproto::hdr_txid(&rep[..n]), Some(7));
    rep[..n].to_vec()
}

fn root_count(tree: &Tree, view: dispatch::Root<'_>) -> u32 {
    let rep = root_reply(tree, view, Req::Stat { path: b"" });
    let (ty, n) = parse_reply_stat(&rep).unwrap().unwrap();
    assert_eq!(ty, TYPE_DIR);
    n
}

fn assert_root_view_for(
    tree: &Tree,
    fat: &mut Option<fat::Fat>,
    ram: &[u8],
    volume: &[u8],
    want: &[(&str, u8)],
) {
    assert_eq!(
        root_count(tree, private_root_view(fat, ram, volume)) as usize,
        want.len()
    );
    let rep = root_reply(tree, private_root_view(fat, ram, volume), Req::List);
    let mut expected = String::new();
    for &(name, _) in want {
        let sep = if expected.is_empty() { "" } else { " " };
        if expected.len() + sep.len() + name.len() > berry_fsproto::LIST_MAX {
            break;
        }
        expected.push_str(sep);
        expected.push_str(name);
    }
    assert_eq!(parse_reply_list(&rep), Some(Ok(expected.as_bytes())));
    for start in 0..=want.len() + 1 {
        let req = Req::Readdir {
            path: b"",
            start: start as u32,
        };
        let rep = root_reply(tree, private_root_view(fat, ram, volume), req);
        let page = parse_reply_dir(&rep).unwrap().unwrap();
        let got: Vec<_> = page
            .names
            .split(|&b| b == 0)
            .zip(page.ty)
            .map(|(name, &ty)| (std::str::from_utf8(name).unwrap(), ty))
            .collect();
        let expected = &want[start.min(want.len())..(start + 2).min(want.len())];
        assert_eq!(got, expected, "start={start}");
        assert_eq!(page.more, start + 2 < want.len(), "start={start}");
    }
}

/// 三个应答都走服务端代码。缩小类型缓冲，逐个检查所有起点（含跨层、页尾、越尾）。
fn assert_root_view(
    tree: &Tree,
    fat: &mut Option<fat::Fat>,
    private: bool,
    want: &[(&str, u8)],
) {
    assert_eq!(root_count(tree, root_view(fat, private)) as usize, want.len());
    let rep = root_reply(tree, root_view(fat, private), Req::List);
    let mut expected = String::new();
    for &(name, _) in want {
        let sep = if expected.is_empty() { "" } else { " " };
        if expected.len() + sep.len() + name.len() > berry_fsproto::LIST_MAX {
            break;
        }
        expected.push_str(sep);
        expected.push_str(name);
    }
    assert_eq!(parse_reply_list(&rep), Some(Ok(expected.as_bytes())));
    for start in 0..=want.len() + 1 {
        let req = Req::Readdir { path: b"", start: start as u32 };
        let rep = root_reply(tree, root_view(fat, private), req);
        let page = parse_reply_dir(&rep).unwrap().unwrap();
        let got: Vec<_> = page.names
            .split(|&b| b == 0)
            .zip(page.ty)
            .map(|(name, &ty)| (std::str::from_utf8(name).unwrap(), ty))
            .collect();
        let expected = &want[start.min(want.len())..(start + 2).min(want.len())];
        assert_eq!(got, expected, "start={start}");
        assert_eq!(page.more, start + 2 < want.len(), "start={start}");
    }
}

#[test]
fn private_root_lists_readable_fat_children_after_ram_and_before_staging() {
    let (mut f, _) = mount16();
    for dir in [b"SBX".as_slice(), b"SBX\0APP", b"SBX\0OTHER", b"SBX\0APP\0SUB", b"DATA\0APP"] {
        assert_eq!(f.mkdir(dir), Some(ST_OK));
    }
    for path in [
        b"SBX\0APP\0SAME".as_slice(),
        b"SBX\0APP\0NOTE.TXT",
        b"SBX\0OTHER\0OTHER",
        b"SBX\0APP\0SUB\0DEEP",
        b"DATA\0APP\0PUBLIC",
    ] {
        assert_eq!(put_file(&mut f, path, b"disk"), (ST_OK, 0));
    }
    let mut fat = Some(remount());
    let f = fat.as_mut().unwrap();
    let (status, held) = put_chunk(f, b"SBX\0APP\0NEW", 0, b"staged", 0);
    assert_eq!(status, Ok(()));
    assert_eq!(get_all(f, b"SBX\0APP\0NOTE.TXT").unwrap(), b"disk");
    assert_eq!(get_all(f, b"SBX\0APP\0NEW").unwrap(), b"staged");
    Tree::new().with_private(|tree| {
        for dir in [b"TMP".as_slice(), b"DATA", b"DATA\0APP", b"DATA\0APP\0SAME", b"DATA\0OTHER"] {
            assert_eq!(tree.mkdir(dir), ST_OK);
        }
        assert_eq!(tree.put(b"DATA\0APP\0ram", 0, b"ram"), ST_OK);
        assert!(matches!(tree.read(b"DATA\0APP\0NOTE.TXT", 0), berry_fstree::ReadRes::Miss));
        let want = [
            ("SAME", TYPE_DIR),
            ("ram", TYPE_FILE),
            ("SUB", TYPE_DIR),
            ("NOTE.TXT", TYPE_FILE),
            ("NEW", TYPE_FILE),
        ];
        assert_root_view(tree, &mut fat, true, &want);
        // RAM 还会遮住暂存项；覆写盘上已有文件时，暂存内容可读但名字不重复。
        assert_eq!(tree.mkdir(b"DATA\0APP\0NEW"), ST_OK);
        let shadowed = [want[0], want[1], ("NEW", TYPE_DIR), want[2], want[3]];
        assert_root_view(tree, &mut fat, true, &shadowed);
        let f = fat.as_mut().unwrap();
        assert_eq!(f.stage_trunc(b"SBX\0APP\0NEW", 6, held, 0), Some((ST_OK, 0)));
        assert_eq!(put_chunk(f, b"SBX\0APP\0NOTE.TXT", 0, b"draft", 0).0, Ok(()));
        assert_eq!(get_all(f, b"SBX\0APP\0NOTE.TXT").unwrap(), b"draft");
        assert_root_view(tree, &mut fat, true, &shadowed);
    });
}

#[test]
fn private_root_counts_beyond_list_cap_and_filters_shadows_before_paging() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"SBX"), Some(ST_OK));
    assert_eq!(f.mkdir(b"SBX\0APP"), Some(ST_OK));
    let names: Vec<_> = (0..32).map(|i| format!("F{i:07}.BIN")).collect();
    for name in &names {
        assert_eq!(put_file(&mut f, format!("SBX\0APP\0{name}").as_bytes(), b"x"), (ST_OK, 0));
    }
    assert_eq!(put_chunk(&mut f, b"SBX\0APP\0Z", 0, b"draft", 0).0, Ok(()));
    Tree::new().with_private(|tree| {
        assert_eq!(tree.mkdir(b"DATA"), ST_OK);
        assert_eq!(tree.mkdir(b"DATA\0APP"), ST_OK);
        let mut want = Vec::new();
        for i in [18, 1, 31] {
            assert_eq!(tree.mkdir(format!("DATA\0APP\0{}", names[i]).as_bytes()), ST_OK);
            want.push((names[i].as_str(), TYPE_DIR));
        }
        for (i, name) in names.iter().enumerate() {
            if ![18, 1, 31].contains(&i) {
                want.push((name.as_str(), TYPE_FILE));
            }
        }
        want.push(("Z", TYPE_FILE));
        assert_root_view(tree, &mut Some(f), true, &want);
    });
}

#[test]
fn private_root_without_a_volume_directory_never_falls_back_to_public_data() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"DATA\0APP"), Some(ST_OK));
    assert_eq!(put_file(&mut f, b"DATA\0APP\0LEAK", b"public"), (ST_OK, 0));
    Tree::new().with_private(|tree| {
        assert_eq!(tree.mkdir(b"DATA"), ST_OK);
        assert_eq!(tree.mkdir(b"DATA\0APP"), ST_OK);
        assert_root_view(tree, &mut None, true, &[]);
        assert_eq!(tree.put(b"DATA\0APP\0ram", 0, b"ram"), ST_OK);
        assert_root_view(tree, &mut None, true, &[("ram", TYPE_FILE)]);
        assert_root_view(tree, &mut Some(f), true, &[("ram", TYPE_FILE)]);
    });
}

#[test]
fn private_root_keeps_volume_view_when_ram_overlay_root_is_removed() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"SBX"), Some(ST_OK));
    assert_eq!(f.mkdir(b"SBX\0APP"), Some(ST_OK));
    assert_eq!(put_file(&mut f, b"SBX\0APP\0PRIVATE.BIN", b"private"), (ST_OK, 0));
    let mut fat = Some(remount());

    let mut tree = Tree::new();
    tree.with_private(|private| {
        assert_eq!(private.mkdir(b"DATA"), ST_OK);
        assert_eq!(private.mkdir(b"DATA\0APP"), ST_OK);
        assert_eq!(private.unlink(b"DATA\0APP"), ST_OK);
        assert_root_view(private, &mut fat, true, &[("PRIVATE.BIN", TYPE_FILE)]);

        // dir_items(None) also covers a file in place of the root. The
        // three operations must not reinterpret it as a missing directory.
        assert_eq!(private.put(b"DATA\0APP", 0, b"not a directory"), ST_OK);
        for req in [Req::List, Req::Readdir { path: b"", start: 0 }, Req::Stat { path: b"" }] {
            assert_eq!(root_reply(private, root_view(&mut fat, true), req), [ST_BAD, 7, 0, 0, 0]);
        }
    });

    // The public endpoint still has no authority over the reserved volume
    // tree after the private overlay has been removed.
    let public = root_readdir(&Tree::new(), &mut fat);
    assert!(!public.iter().any(|(name, _)| name == "PRIVATE.BIN"));
    assert!(!public.iter().any(|(name, _)| name == "SBX"));
}

#[test]
fn private_root_reports_unreadable_volume_instead_of_a_partial_ram_view() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"SBX"), Some(ST_OK));
    assert_eq!(f.mkdir(b"SBX\0APP"), Some(ST_OK));
    assert_eq!(put_file(&mut f, b"SBX\0APP\0FILE", b"disk"), (ST_OK, 0));
    let mut fat = Some(remount());
    Tree::new().with_private(|tree| {
        assert_eq!(tree.mkdir(b"DATA"), ST_OK);
        assert_eq!(tree.mkdir(b"DATA\0APP"), ST_OK);
        assert_eq!(tree.put(b"DATA\0APP\0ram", 0, b"ram"), ST_OK);
        for req in [Req::List, Req::Readdir { path: b"", start: 0 }, Req::Stat { path: b"" }] {
            berry_sys::set_read_fail_at(Some(berry_sys::io_counts().0 + 1));
            let rep = root_reply(tree, root_view(&mut fat, true), req);
            assert_eq!(rep, [ST_BAD, 7, 0, 0, 0]);
        }
        berry_sys::set_read_fail_at(None);
        assert_root_view(tree, &mut fat, true, &[("ram", TYPE_FILE), ("FILE", TYPE_FILE)]);
    });
}

#[test]
fn public_root_hides_reserved_names_in_all_layers_before_paging() {
    assert!(dispatch::public_reserved(b"SBX\0APP"));
    assert!(dispatch::public_reserved(b"SBX.\0APP"));
    assert!(!dispatch::public_reserved(b"SBX.TXT"));
    assert!(!dispatch::public_reserved(b"DATA\0APP"));
    assert!(dispatch::cross_domain_write(
        b"SBX.\0APPQUIET\0NOTE.TXT",
        b"CONTACTS",
    ));
    assert!(!dispatch::cross_domain_write(
        b"SBX\0APPQUIET\0NOTE.TXT",
        b"APPQUIET",
    ));
    assert!(!dispatch::cross_domain_write(
        b"DATA\0APPQUIET\0NOTE.TXT",
        b"CONTACTS",
    ));
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"SBX"), Some(ST_OK));
    assert_eq!(f.mkdir(b"SBX\0APP"), Some(ST_OK));
    assert_eq!(f.mkdir(b"AFTER"), Some(ST_OK));
    let mut tree = Tree::new();
    for dir in [b"SBX".as_slice(), b"SBX.", b"SBX.TXT"] {
        assert_eq!(tree.mkdir(dir), ST_OK);
    }
    let want = [
        ("SBX.TXT", TYPE_DIR),
        ("HELLO.TXT", TYPE_FILE),
        ("PATTERN.BIN", TYPE_FILE),
        ("DATA", TYPE_DIR),
        ("AFTER", TYPE_DIR),
    ];
    assert_root_view(&tree, &mut Some(f), false, &want);
    let (mut f, _) = mount16();
    assert_eq!(put_chunk(&mut f, b"SBX", 0, b"hidden", 0).0, Ok(()));
    assert_root_view(&Tree::new(), &mut Some(f), false, &want[1..4]);
}

#[test]
fn fat12_private_tree_boot_keeps_public_launcher_io_and_owners_separate() {
    let (mut f, _) = mount12();
    let contacts = b"SBX\0CONTACTS\0CONTACTS.JSN";
    let messages = b"SBX\0MMS\0MMS.JSN";
    let magic = b"BERRYOS-GUI8-SMOKE-V1\n";
    assert_eq!(put_file(&mut f, b"GUI8.SMK", magic), (ST_OK, 0));
    for path in [b"SBX".as_slice(), b"SBX\0CONTACTS", b"SBX\0MMS"] {
        assert_eq!(f.mkdir(path), Some(ST_OK));
    }
    assert_eq!(put_file(&mut f, contacts, b"contacts"), (ST_OK, 0));
    assert_eq!(put_file(&mut f, messages, b"messages"), (ST_OK, 0));

    let mut f = remount();
    assert_eq!(get_all(&mut f, b"GUI8.SMK").unwrap(), magic);
    assert!(matches!(f.stat(b"SETTINGS.CFG"), FatStat::Noent));
    assert_eq!(put_file(&mut f, b"LAYOUT.JSN", b"layout"), (ST_OK, 0));
    assert_eq!(put_file(&mut f, b"SETTINGS.CFG", b"prefs"), (ST_OK, 0));
    let mut fat = Some(remount());
    let root = root_readdir(&Tree::new(), &mut fat);
    assert!(!root.iter().any(|(name, _)| name == "SBX"));
    assert!(dispatch::public_reserved(contacts) && dispatch::public_reserved(messages));
    let f = fat.as_mut().unwrap();
    assert_eq!(get_all(f, b"LAYOUT.JSN").unwrap(), b"layout");
    assert_eq!(get_all(f, b"SETTINGS.CFG").unwrap(), b"prefs");
    assert_eq!(get_all(f, contacts).unwrap(), b"contacts");
    assert_eq!(get_all(f, messages).unwrap(), b"messages");
    assert!(matches!(f.stat(b"SBX\0CONTACTS\0MMS.JSN"), FatStat::Noent));
    assert!(matches!(f.stat(b"SBX\0MMS\0CONTACTS.JSN"), FatStat::Noent));
}

#[test]
fn fat11_reserved_aliases_resolve_to_the_same_private_owner_tree() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"SBX"), Some(ST_OK));
    assert_eq!(f.mkdir(b"SBX\0APPQUIET"), Some(ST_OK));
    assert_eq!(
        put_file(&mut f, b"SBX.\0APPQUIET\0NOTE.TXT", b"owner-a"),
        (ST_OK, 0)
    );
    assert_eq!(
        get_all(&mut f, b"SBX\0APPQUIET\0NOTE.TXT").unwrap(),
        b"owner-a"
    );
    assert!(matches!(
        f.stat(b"SBX.\0APPQUIET\0NOTE.TXT"),
        FatStat::Ok(TYPE_FILE, 7)
    ));
    // The owner gate rejects another domain before a FAT transaction can
    // touch the volume; the original bytes remain intact.
    assert!(dispatch::cross_domain_write(
        b"SBX.\0APPQUIET\0NOTE.TXT",
        b"CONTACTS"
    ));
    assert_eq!(
        get_all(&mut f, b"SBX\0APPQUIET\0NOTE.TXT").unwrap(),
        b"owner-a"
    );
}

#[test]
fn dual_private_roots_keep_same_named_files_isolated_after_overlay_removal() {
    let (mut f, _) = mount16();
    for dir in [b"SBX".as_slice(), b"SBX\0CONTACTS", b"SBX\0MMS"] {
        assert_eq!(f.mkdir(dir), Some(ST_OK));
    }
    assert_eq!(
        put_file(
            &mut f,
            b"SBX\0CONTACTS\0NOTE.TXT",
            b"contacts-private",
        ),
        (ST_OK, 0)
    );
    assert_eq!(
        put_file(&mut f, b"SBX\0MMS\0NOTE.TXT", b"messages-private"),
        (ST_OK, 0)
    );
    let mut fat = Some(remount());
    let mut tree = Tree::new();

    tree.with_private(|private| {
        assert_eq!(private.mkdir(b"DATA"), ST_OK);
        assert_eq!(private.mkdir(b"DATA\0CONTACTS"), ST_OK);
        assert_eq!(private.mkdir(b"DATA\0MMS"), ST_OK);
        assert_eq!(
            private.put(b"DATA\0CONTACTS\0NOTE.TXT", 0, b"ram-contacts"),
            ST_OK
        );
        assert_eq!(
            private.put(b"DATA\0MMS\0NOTE.TXT", 0, b"ram-messages"),
            ST_OK
        );

        let want = [("NOTE.TXT", TYPE_FILE)];
        assert_root_view_for(
            private,
            &mut fat,
            b"DATA\0CONTACTS",
            b"SBX\0CONTACTS",
            &want,
        );
        assert_root_view_for(private, &mut fat, b"DATA\0MMS", b"SBX\0MMS", &want);
        assert_eq!(
            get_all(fat.as_mut().unwrap(), b"SBX\0CONTACTS\0NOTE.TXT").unwrap(),
            b"contacts-private"
        );
        assert_eq!(
            get_all(fat.as_mut().unwrap(), b"SBX\0MMS\0NOTE.TXT").unwrap(),
            b"messages-private"
        );
        assert!(dispatch::cross_domain_write(
            b"SBX\0CONTACTS\0NOTE.TXT",
            b"MMS"
        ));
        assert!(dispatch::cross_domain_write(
            b"SBX\0MMS\0NOTE.TXT",
            b"CONTACTS"
        ));
        assert!(!dispatch::cross_domain_write(
            b"SBX\0CONTACTS\0NOTE.TXT",
            b"CONTACTS"
        ));
        assert!(!dispatch::cross_domain_write(
            b"SBX\0MMS\0NOTE.TXT",
            b"MMS"
        ));

        // Remove the RAM files and roots as an application teardown would.
        // The physical roots must remain independently visible with the same
        // child name and different bytes.
        assert_eq!(private.unlink(b"DATA\0CONTACTS\0NOTE.TXT"), ST_OK);
        assert_eq!(private.unlink(b"DATA\0MMS\0NOTE.TXT"), ST_OK);
        assert_eq!(private.unlink(b"DATA\0CONTACTS"), ST_OK);
        assert_eq!(private.unlink(b"DATA\0MMS"), ST_OK);
        assert_root_view_for(
            private,
            &mut fat,
            b"DATA\0CONTACTS",
            b"SBX\0CONTACTS",
            &want,
        );
        assert_root_view_for(private, &mut fat, b"DATA\0MMS", b"SBX\0MMS", &want);
        assert_eq!(
            get_all(fat.as_mut().unwrap(), b"SBX\0CONTACTS\0NOTE.TXT").unwrap(),
            b"contacts-private"
        );
        assert_eq!(
            get_all(fat.as_mut().unwrap(), b"SBX\0MMS\0NOTE.TXT").unwrap(),
            b"messages-private"
        );
    });

    // The public root keeps its own DATA view but cannot enumerate either
    // private physical root or either same-named private child.
    let public = root_readdir(&Tree::new(), &mut fat);
    assert!(public.iter().any(|(name, ty)| name == "DATA" && *ty == TYPE_DIR));
    assert!(!public.iter().any(|(name, _)| name == "SBX"));
    assert!(!public.iter().any(|(name, _)| name == "NOTE.TXT"));
}

/// 客户端的根 READDIR 分页环——走分派层的 `readdir_reply`（服务循环里的同一段代码）。
fn root_readdir(tree: &Tree, fat: &mut Option<fat::Fat>) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    loop {
        let mut rep = [0u8; 256];
        let mut names = [0u8; DIR_PAGE_MAX];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let n = dispatch::readdir_reply(tree, fat, &mut rep, 7, b"", b"", start, &mut names, &mut ty);
        let r = parse_reply_dir(&rep[..n]).unwrap().unwrap();
        assert!(!r.ty.is_empty() || !r.more, "空页却报 more（客户端会空转）");
        out.extend(
            r.names
                .split(|&b| b == 0)
                .zip(r.ty)
                .map(|(s, t)| (String::from_utf8_lossy(s).into_owned(), *t)),
        );
        if !r.more {
            return out;
        }
        start += r.ty.len();
        assert!(start < 500, "分页不收敛");
    }
}

/// 一次非根路径的 READDIR：回 Ok(项) 或 Err(状态码)。
fn readdir_of(
    tree: &Tree,
    fat: &mut Option<fat::Fat>,
    path: &[u8],
) -> Result<Vec<(String, u8)>, u8> {
    let mut rep = [0u8; 256];
    let mut names = [0u8; DIR_PAGE_MAX];
    let mut ty = [0u8; DIR_PAGE_MAX_CNT];
    let n = dispatch::readdir_reply(tree, fat, &mut rep, 7, path, path, 0, &mut names, &mut ty);
    let r = parse_reply_dir(&rep[..n]).unwrap();
    r.map(|r| {
        r.names
            .split(|&b| b == 0)
            .zip(r.ty)
            .map(|(s, t)| (String::from_utf8_lossy(s).into_owned(), *t))
            .collect()
    })
}

#[test]
fn the_root_overlay_lists_ram_then_fat_then_the_staged_name_and_all_three_faces_agree() {
    let (f, _) = mount16();
    let mut tree = Tree::new();
    assert_eq!(tree.put(b"README", 0, b"hi"), ST_OK);
    assert_eq!(tree.mkdir(b"tmp"), ST_OK);
    assert_eq!(tree.put(b"a.txt", 0, b"x"), ST_OK);
    let mut fat = Some(f);
    // 根目录只有 12 个空槽：留一个给尾接的暂存名落盘。
    for i in 0..11 {
        let name = format!("R{i:07}.BIN");
        assert_eq!(
            put_file(fat.as_mut().unwrap(), name.as_bytes(), &pattern(10)),
            (ST_OK, 0),
            "{name}"
        );
    }
    let (r, x) = put_chunk(fat.as_mut().unwrap(), b"NEW.TXT", 0, &pattern(10), 0);
    assert_eq!(r, Ok(()));
    let mut want: Vec<(String, u8)> = vec![
        ("README".into(), TYPE_FILE),
        ("tmp".into(), TYPE_DIR),
        ("a.txt".into(), TYPE_FILE),
        ("HELLO.TXT".into(), TYPE_FILE),
        ("PATTERN.BIN".into(), TYPE_FILE),
        ("DATA".into(), TYPE_DIR),
    ];
    want.extend((0..11).map(|i| (format!("R{i:07}.BIN"), TYPE_FILE)));
    want.push(("NEW.TXT".into(), TYPE_FILE));
    // READDIR 根分页：RAM 段、FAT 段、尾接的暂存名，次序就是上面的次序。
    let listed = root_readdir(&tree, &mut fat);
    assert_eq!(listed, want);
    // STAT 根 size 口径 = 同一份名单的项数。
    assert_eq!(
        root_count(&tree, dispatch::Root::Public(fat.as_ref())),
        want.len() as u32
    );
    // LIST 与它同源同序（这里没到 LIST_MAX）：RAM 段 16 + 盘上前三名 27 + 11 件 × 13 + 尾接 8
    // = 194。
    let rep = root_reply(&tree, dispatch::Root::Public(fat.as_ref()), Req::List);
    let names = parse_reply_list(&rep).unwrap().unwrap();
    assert_eq!(names.len(), 194);
    let listed_list: Vec<&str> = std::str::from_utf8(names)
        .unwrap()
        .split(' ')
        .collect();
    assert_eq!(
        listed_list,
        want.iter().map(|w| w.0.as_str()).collect::<Vec<_>>()
    );
    // 暂存的那一件落盘：它进了 FAT 段（同一格），三面都不变。
    assert_eq!(
        fat.as_mut().unwrap().stage_trunc(b"NEW.TXT", 10, x, 0),
        Some((ST_OK, 0))
    );
    assert_eq!(root_readdir(&tree, &mut fat), want);
    assert_eq!(
        root_count(&tree, dispatch::Root::Public(fat.as_ref())),
        want.len() as u32
    );
    // 上层遮下层：RAM 里建一个同名的目录，盘上那个文件被影子掉——列出来的是 RAM 的目录。
    assert_eq!(tree.mkdir(b"HELLO.TXT"), ST_OK);
    let mut shadowed = want.clone();
    shadowed[3].1 = TYPE_DIR;
    assert_eq!(root_readdir(&tree, &mut fat), shadowed);
    assert_eq!(
        root_count(&tree, dispatch::Root::Public(fat.as_ref())),
        shadowed.len() as u32
    );
}

#[test]
fn root_readdir_pages_across_the_ram_and_fat_boundary_and_survives_a_shrink_between_pages() {
    let (f, _) = mount16();
    let mut tree = Tree::new();
    // RAM 根放满：9 件文件（13 字符）+ 17 张目录（8 字符）——一段就装不下两页。
    for i in 0..9 {
        assert_eq!(
            tree.put(format!("ramfile{i:02}.txt").as_bytes(), 0, b"x"),
            ST_OK
        );
    }
    for i in 0..17 {
        assert_eq!(tree.mkdir(format!("ramdir{i:02}").as_bytes()), ST_OK);
    }
    let mut fat = Some(f);
    let mut want: Vec<(String, u8)> = (0..9)
        .map(|i| (format!("ramfile{i:02}.txt"), TYPE_FILE))
        .collect();
    want.extend((0..17).map(|i| (format!("ramdir{i:02}"), TYPE_DIR)));
    want.extend([
        ("HELLO.TXT".to_string(), TYPE_FILE),
        ("PATTERN.BIN".to_string(), TYPE_FILE),
        ("DATA".to_string(), TYPE_DIR),
    ]);
    let (r, _) = put_chunk(fat.as_mut().unwrap(), b"NEW.TXT", 0, &pattern(10), 0);
    assert_eq!(r, Ok(()));
    want.push(("NEW.TXT".to_string(), TYPE_FILE));
    // 一页一页取：第一页全是 RAM（RAM 段没列尽就不碰 FAT），之后的页跨过段界。
    let mut rep = [0u8; 256];
    let mut names = [0u8; DIR_PAGE_MAX];
    let mut ty = [0u8; DIR_PAGE_MAX_CNT];
    let n = dispatch::readdir_reply(&tree, &mut fat, &mut rep, 7, b"", b"", 0, &mut names, &mut ty);
    let first = parse_reply_dir(&rep[..n]).unwrap().unwrap();
    assert!(first.more);
    let first_names: Vec<&str> = std::str::from_utf8(first.names)
        .unwrap()
        .split('\0')
        .collect();
    assert!(
        first_names.iter().all(|s| s.starts_with("ram")),
        "第一页只有 RAM 段：{first_names:?}"
    );
    assert_eq!(first.ty.len(), first_names.len());
    // 全量走完等于期望次序。
    let listed = root_readdir(&tree, &mut fat);
    assert_eq!(listed, want);
    // 两页之间目录缩了：RAM 段短了一截，下一页的起点落到了目录尾之后——空页、不报 more。
    let start = first.ty.len();
    for i in 0..9 {
        assert_eq!(tree.unlink(format!("ramfile{i:02}.txt").as_bytes()), ST_OK);
    }
    for i in 0..17 {
        assert_eq!(tree.unlink(format!("ramdir{i:02}").as_bytes()), ST_OK);
    }
    let n = dispatch::readdir_reply(
        &tree, &mut fat, &mut rep, 7, b"", b"", start, &mut names, &mut ty,
    );
    let after = parse_reply_dir(&rep[..n]).unwrap().unwrap();
    assert!(!after.more, "目录缩了：起点之后没有项了");
    assert!(after.ty.is_empty() || after.names.len() + after.ty.len() <= DIR_PAGE_MAX);
}

#[test]
fn non_root_readdir_falls_back_to_the_fat_directory_and_reports_type_conflicts() {
    let (f, _) = mount16();
    let mut tree = Tree::new();
    assert_eq!(tree.mkdir(b"tmp"), ST_OK);
    assert_eq!(tree.put(b"tmp\0inside", 0, b"x"), ST_OK);
    let mut fat = Some(f);
    assert_eq!(
        readdir_of(&tree, &mut fat, b"DATA"),
        Ok(vec![("NOTE.TXT".to_string(), TYPE_FILE)])
    );
    // RAM 目录照 RAM 列，不去碰盘。
    assert_eq!(
        readdir_of(&tree, &mut fat, b"tmp"),
        Ok(vec![("inside".to_string(), TYPE_FILE)])
    );
    // 文件不是目录；两边都没有的路径。
    assert_eq!(readdir_of(&tree, &mut fat, b"HELLO.TXT"), Err(ST_BAD));
    assert_eq!(readdir_of(&tree, &mut fat, b"nope"), Err(ST_NOENT));
    // RAM 层与盘上同名的目录：上层遮下层，不并合。
    assert_eq!(tree.mkdir(b"DATA"), ST_OK);
    assert_eq!(tree.put(b"DATA\0ramnote", 0, b"x"), ST_OK);
    assert_eq!(
        readdir_of(&tree, &mut fat, b"DATA"),
        Ok(vec![("ramnote".to_string(), TYPE_FILE)])
    );
}

// ————————————————————— 随机操作序列对模型 —————————————————————

/// 文件系统模型：路径（各段显示名，根是空路径）→ 文件内容或目录。
#[derive(Clone, Debug, PartialEq, Eq)]
enum Node {
    File(Vec<u8>),
    Dir,
}
type Model = std::collections::BTreeMap<Vec<String>, Node>;

/// oracle 走查到的目录项。
#[derive(Clone, Copy, Debug)]
struct OEntry {
    first: u32,
    size: u32,
}

/// 沿簇链读出文件内容（按尺寸截断；链比尺寸短就照实给短的——由对账去报）。
fn read_chain(d: &[u8], first: u32, size: u32) -> Vec<u8> {
    let g = geo(d);
    let mut out = Vec::new();
    if first >= 2 {
        for c in chain(d, first) {
            let at = g.data_off + (c as usize - 2) * g.clus_bytes;
            out.extend_from_slice(&d[at..at + g.clus_bytes]);
            if out.len() >= size as usize {
                break;
            }
        }
    }
    out.truncate(size as usize);
    out
}

/// 某张目录（根 = `None`）的全部原始项字节：每簇到 0x00 为止。
fn oracle_raw_entries(d: &[u8], dir_first: Option<u32>) -> Vec<[u8; 32]> {
    let g = geo(d);
    let mut raw: Vec<[u8; 32]> = Vec::new();
    let mut take = |e: &[u8]| {
        let mut e32 = [0u8; 32];
        e32.copy_from_slice(e);
        raw.push(e32);
    };
    match dir_first {
        None => {
            for i in 0..g.root_entries {
                let e = &d[g.root_off + 32 * i..g.root_off + 32 * i + 32];
                if e[0] == 0 {
                    break;
                }
                take(e);
            }
        }
        Some(f) => {
            for c in chain(d, f) {
                let at = g.data_off + (c as usize - 2) * g.clus_bytes;
                for i in 0..g.clus_bytes / 32 {
                    let e = &d[at + 32 * i..at + 32 * i + 32];
                    if e[0] == 0 {
                        break;
                    }
                    take(e);
                }
            }
        }
    }
    raw
}

/// 盘面走查（按 FAT 规范：遇 0x00 终结标记即停、跳过删除项与卷标位、`.`/`..` 不算项）：
/// 路径 → 节点，以及每一条在册项的首簇 / 尺寸。完全独立于服务端代码。
fn oracle_walk(d: &[u8]) -> (Model, std::collections::BTreeMap<Vec<String>, OEntry>) {
    let mut m = Model::new();
    let mut ents = std::collections::BTreeMap::new();
    m.insert(Vec::new(), Node::Dir);
    let mut stack: Vec<(Vec<String>, Option<u32>)> = vec![(Vec::new(), None)];
    let mut seen = std::collections::BTreeSet::new();
    while let Some((dir, first)) = stack.pop() {
        if let Some(f) = first {
            if !seen.insert(f) {
                continue; // 目录图成环（畸形盘面）：不重走
            }
        }
        for e in oracle_raw_entries(d, first) {
            let is_dot = &e[..11] == b".          " || &e[..11] == b"..         ";
            if e[0] == 0xE5 || e[11] & 0x08 != 0 || is_dot {
                continue;
            }
            let mut path = dir.clone();
            path.push(display(&e[..11]));
            let is_dir = e[11] & 0x10 != 0;
            let (first, size) = (u16le(&e, 26) as u32, u32le(&e, 28));
            ents.insert(path.clone(), OEntry { first, size });
            if is_dir {
                m.insert(path.clone(), Node::Dir);
                stack.push((path, Some(first)));
            } else {
                m.insert(path, Node::File(read_chain(d, first, size)));
            }
        }
    }
    (m, ents)
}

/// 盘面结构对账：FAT 里已占的簇（坏簇不算），恰等于「所有在册文件的簇链 ∪ 所有目录的簇链」，且彼此
/// 不重叠；文件的簇链长度与尺寸相符；目录项的尺寸域是 0。
fn oracle_structure(
    d: &[u8],
    m: &Model,
    ents: &std::collections::BTreeMap<Vec<String>, OEntry>,
) -> Result<(), String> {
    let g = geo(d);
    let allocated: std::collections::BTreeSet<u32> =
        allocated_clusters(d).into_iter().map(|(c, _)| c).collect();
    let mut who: std::collections::BTreeMap<u32, String> = std::collections::BTreeMap::new();
    for (path, node) in m {
        if path.is_empty() {
            continue;
        }
        let e = ents.get(path).ok_or_else(|| format!("{path:?} 不在盘上"))?;
        let ch: Vec<u32> = if e.first >= 2 {
            chain(d, e.first)
        } else {
            Vec::new()
        };
        let name = path.join("/");
        for c in &ch {
            if let Some(other) = who.insert(*c, name.clone()) {
                return Err(format!("簇 {c} 被 {other} 与 {name} 同时引用"));
            }
        }
        match node {
            Node::File(data) => {
                let need = data.len().div_ceil(g.clus_bytes);
                if ch.len() != need {
                    return Err(format!("{name}：簇链 {} 个，尺寸却要 {need} 个", ch.len()));
                }
            }
            Node::Dir => {
                if e.size != 0 {
                    return Err(format!("{name}：目录项的尺寸域是 {}，不是 0", e.size));
                }
            }
        }
    }
    // 带点项的目录：`.` 指自己、`..` 指父目录的首簇（父是根则为 0）。
    for (path, node) in m {
        if path.is_empty() || !matches!(node, Node::Dir) {
            continue;
        }
        let raw = oracle_raw_entries(d, Some(ents[path].first));
        if raw.first().map(|e| e[..11] == *b".          ") != Some(true) {
            continue; // 这张目录不带点项（基准盘里 mkfat 造的那张就是）
        }
        let parent = if path.len() == 1 {
            0
        } else {
            ents[&path[..path.len() - 1]].first
        };
        let dots = (
            raw.len() >= 2,
            u16le(&raw[0], 26) as u32,
            u16le(&raw[1], 26) as u32,
            &raw[1][..11] == b"..         ",
        );
        if dots != (true, ents[path].first, parent, true) {
            return Err(format!(
                "{}：点项不对（有 .. {}，. 指 {}，.. 指 {}）",
                path.join("/"),
                dots.0,
                dots.1,
                dots.2
            ));
        }
    }
    let used: std::collections::BTreeSet<u32> = who.keys().copied().collect();
    if let Some(c) = used.difference(&allocated).next() {
        return Err(format!("簇 {c} 被引用，FAT 里却是 Free"));
    }
    let leaked = allocated.difference(&used).count();
    if leaked > 0 {
        return Err(format!(
            "{leaked} 个簇在 FAT 里已占却没有任何在册项引用（漏簇）"
        ));
    }
    Ok(())
}

/// 这张目录是不是再放不进一个新项了（只在确实放不下时才回 true）：根目录区没有删除项、
/// 连 0x00 都没有；子目录的簇链到了 16 簇的帽、没有删除项、末簇的终结标记只占着最后一格。
fn oracle_no_slot(d: &[u8], dir_first: Option<u32>) -> bool {
    let raw = oracle_raw_entries(d, dir_first);
    let no_deleted = raw.iter().all(|e| e[0] != 0xE5);
    match dir_first {
        None => no_deleted && raw.len() == geo(d).root_entries,
        Some(f) => {
            let ch = chain(d, f);
            no_deleted && ch.len() >= 16 && raw.len() >= ch.len() * (geo(d).clus_bytes / 32) - 1
        }
    }
}

/// 模型路径 → wire 路径（各段以 NUL 相接）。
fn wire_of(path: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, s) in path.iter().enumerate() {
        if i > 0 {
            out.push(0);
        }
        out.extend_from_slice(s.as_bytes());
    }
    out
}

/// 模型目录在盘上的首簇（根 = `None`）。
fn dir_first(d: &[u8], dir: &[String]) -> Option<u32> {
    if dir.is_empty() {
        None
    } else {
        Some(oracle_walk(d).1[dir].first)
    }
}

fn blob(rng: &mut Rng, len: usize) -> Vec<u8> {
    (0..len).map(|_| rng.next() as u8).collect()
}

fn dirs_of(m: &Model, max_depth: usize) -> Vec<Vec<String>> {
    m.iter()
        .filter(|(p, n)| **n == Node::Dir && p.len() < max_depth)
        .map(|(p, _)| p.clone())
        .collect()
}

fn files_of(m: &Model) -> Vec<Vec<String>> {
    m.iter()
        .filter(|(_, n)| matches!(n, Node::File(_)))
        .map(|(p, _)| p.clone())
        .collect()
}

fn children_of(m: &Model, dir: &[String]) -> Vec<(String, Node)> {
    m.iter()
        .filter(|(p, _)| p.len() == dir.len() + 1 && p[..dir.len()] == *dir)
        .map(|(p, n)| (p[dir.len()].clone(), n.clone()))
        .collect()
}

fn kind_of(node: &Node) -> u8 {
    if matches!(node, Node::Dir) {
        TYPE_DIR
    } else {
        TYPE_FILE
    }
}

/// READDIR 分页环，带类型（子目录面；根面走分派层）。
fn readdir_typed(f: &mut fat::Fat, path: &[u8]) -> Vec<(String, u8)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    loop {
        let mut names = [0u8; DIR_PAGE_MAX];
        let mut ty = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut names, &mut ty);
        let more = match f.readdir_page(path, &mut page, start) {
            FatList::Names(m) => m,
            _ => panic!("READDIR 没给页"),
        };
        assert!(page.count() > 0 || !more, "空页却报 more");
        out.extend(
            page.names()
                .split(|&b| b == 0)
                .zip(page.types())
                .map(|(s, t)| (String::from_utf8_lossy(s).into_owned(), *t)),
        );
        if !more {
            return out;
        }
        start += page.count();
        assert!(start < 5000);
    }
}

/// 服务端的读面（STAT / GET / READDIR）与模型逐项对账。
fn check_views(fat: &mut Option<fat::Fat>, m: &Model, report: &mut Vec<String>, tag: &str) {
    let mut want_root: Vec<(String, u8)> = children_of(m, &[])
        .into_iter()
        .map(|(n, node)| (n, kind_of(&node)))
        .collect();
    want_root.sort();
    let mut got_root = root_readdir(&Tree::new(), fat);
    got_root.sort();
    if got_root != want_root {
        report.push(format!(
            "{tag}：根 READDIR 与模型不符——多出 {got_root:?} 里不该有的、缺少 {want_root:?} 里的"
        ));
    }
    let f = fat.as_mut().unwrap();
    for (path, node) in m {
        if path.is_empty() {
            continue; // 根的 STAT 归分派层（main.rs），另有测试
        }
        let wire = wire_of(path);
        let name = path.join("/");
        match node {
            Node::File(c) => {
                let mut got = (0xFFu8, 0u32);
                if let FatStat::Ok(ty, sz) = f.stat(&wire) {
                    got = (ty, sz);
                }
                if got != (TYPE_FILE, c.len() as u32) {
                    report.push(format!(
                        "{tag}：STAT {name:?} 与模型不符——服务端 (ty={:#x}, size={})，模型 (file, {})",
                        got.0,
                        got.1,
                        c.len()
                    ));
                }
                match get_all(f, &wire) {
                    Some(g) if g == c[..] => {}
                    Some(g) => {
                        let at = g.iter().zip(c.iter()).position(|(a, b)| a != b).unwrap_or(g.len().min(c.len()));
                        report.push(format!(
                            "{tag}：GET {name:?} 的内容与模型不符——服务端 {} 字节、模型 {} 字节，首个不同在偏移 {at}（服务端 {:#04x}，模型 {:#04x}）",
                            g.len(),
                            c.len(),
                            g.get(at).copied().unwrap_or(0),
                            c.get(at).copied().unwrap_or(0)
                        ));
                    }
                    None => report.push(format!("{tag}：GET {name:?} 失败（None）")),
                }
            }
            Node::Dir => {
                let mut ok = false;
                if let FatStat::Ok(ty, sz) = f.stat(&wire) {
                    ok = ty == TYPE_DIR && sz == 0;
                }
                if !ok {
                    report.push(format!("{tag}：STAT 目录 {name:?} 与模型不符"));
                }
                let mut got = readdir_typed(f, &wire);
                let mut want: Vec<(String, u8)> = children_of(m, path)
                    .into_iter()
                    .map(|(n, node)| (n, kind_of(&node)))
                    .collect();
                got.sort();
                want.sort();
                if got != want {
                    report.push(format!(
                        "{tag}：READDIR {name:?} 与模型不符——盘面侧 {got:?}、模型 {want:?}"
                    ));
                }
            }
        }
    }
    // 模型里没有的路径，服务端必须说没有。
    for probe in [b"ZZZ.ZZ".to_vec(), b"NOPE\0X.TXT".to_vec()] {
        if !matches!(f.stat(&probe), FatStat::Noent) {
            report.push(format!("{tag}：不存在的 {probe:?} 服务端却认得"));
        }
    }
}

/// 盘面与模型的全面对账：走查结果 == 模型；结构对账；双 FAT 一致；STATFS 空闲数 == 盘面真值。
fn check_disk(fat: &mut Option<fat::Fat>, m: &Model, report: &mut Vec<String>, tag: &str) {
    let d = berry_sys::disk();
    let (walked, ents) = oracle_walk(&d);
    let mut bad = 0;
    for (path, node) in m {
        if walked.get(path) != Some(node) {
            if bad == 0 {
                report.push(format!(
                    "{tag}：盘面 {path:?} 与模型不符——盘上{}",
                    match walked.get(path) {
                        Some(Node::File(c)) => format!("是 {} 字节的文件", c.len()),
                        Some(Node::Dir) => "是目录".to_string(),
                        None => "没有这一项".to_string(),
                    }
                ));
            }
            bad += 1;
        }
    }
    for path in walked.keys() {
        if !m.contains_key(path) && bad == 0 {
            report.push(format!("{tag}：盘上多出模型里没有的 {path:?}"));
            bad += 1;
        }
    }
    if let Err(e) = oracle_structure(&d, m, &ents) {
        report.push(format!("{tag}：结构——{e}"));
    }
    if !fat_mirrors_equal(&d) {
        report.push(format!("{tag}：双 FAT 不一致"));
    }
    if free_via_statfs(fat.as_mut().unwrap()) != free_clusters(&d) as u32 {
        report.push(format!("{tag}：STATFS 空闲数与盘面不符"));
    }
}

/// 回满之后没写成的事务留在槽里：主人截到 0 收尾（不要新簇），旧链就地释放——文件从此
/// 是空的（新名字则落成一个空文件）。回 false = 收尾本身没成。
fn bail_out(fat: &mut Option<fat::Fat>, m: &mut Model, path: &[String], x: u32) -> bool {
    let ok =
        x != 0 && fat.as_mut().unwrap().stage_trunc(&wire_of(path), 0, x, 0) == Some((ST_OK, 0));
    ok && {
        m.insert(path.to_vec(), Node::File(Vec::new()));
        true
    }
}

/// 往大宗目录里补小文件，补到它有 `upto` 项为止（每件 10 来个字节、内容按序号定）。
fn fill_bulk(fat: &mut Option<fat::Fat>, m: &mut Model, bulk: &[String], upto: usize) {
    let mut k = 0usize;
    while children_of(m, bulk).len() < upto {
        let mut path = bulk.to_vec();
        path.push(format!("B{k:04}.BIN"));
        k += 1;
        if m.contains_key(&path) {
            continue;
        }
        let data = pattern(10 + k % 7);
        assert_eq!(
            put_file(fat.as_mut().unwrap(), &wire_of(&path), &data),
            (ST_OK, 0)
        );
        m.insert(path, Node::File(data));
    }
}

/// 随机文件名：1–4 个大写字母 + 四种扩展名之一。
fn file_name(rng: &mut Rng) -> String {
    let base: String = (0..1 + rng.below(4))
        .map(|_| (b"ABCDEF"[rng.below(6)]) as char)
        .collect();
    let ext = ["", ".TXT", ".BIN", ".LOG"][rng.below(4)];
    format!("{base}{ext}")
}

#[test]
fn random_operation_sequences_keep_the_model_the_service_views_and_the_disk_in_agreement() {
    // (标签, 是否 FAT12, 种子数, 每个种子的步数)
    for (tag, fat12, seeds, steps) in [("FAT16", false, 4, 130), ("FAT12", true, 3, 100)] {
        for seed in 1..=seeds {
            let tag = format!("{tag} 种子 {seed}");
            let (f0, _) = if fat12 { mount12() } else { mount16() };
            let mut fat = Some(f0);
            let mut rng = Rng(seed as u64 ^ if fat12 { 0x51ED_5EED } else { 0x1234_5678 });
            // 开局模型 = 按规范读盘读出来的东西。
            let mut m = oracle_walk(&berry_sys::disk()).0;
            let mut report: Vec<String> = Vec::new();
            let mut trace: Vec<String> = Vec::new();
            // 一张「大宗」目录：一半的新文件往它里面放，目录才会真的长过几簇（第 62 项起）。
            let bulk = vec!["BULK".to_string()];
            assert_eq!(
                fat.as_mut().unwrap().mkdir(&wire_of(&bulk)),
                Some(ST_OK),
                "{tag}：建大宗目录"
            );
            m.insert(bulk.clone(), Node::Dir);
            // 先铺到 58 项：随后的随机建立很快就把这张目录顶过第 62 项（长出第二簇的那一下）。
            fill_bulk(&mut fat, &mut m, &bulk, 58);
            macro_rules! tr {
                ($($a:tt)*) => {{
                    trace.push(format!($($a)*));
                }};
            }
            check_views(&mut fat, &m, &mut report, &format!("{tag} 开工"));
            check_disk(&mut fat, &m, &mut report, &format!("{tag} 开工"));
            for step in 0..steps {
                let here = format!("{tag} 第 {step} 步");
                // 走到三分之一处再铺到 122 项：把第 125 项那一道簇界也顶过去。
                if step == steps / 3 && free_clusters(&berry_sys::disk()) > 130 {
                    fill_bulk(&mut fat, &mut m, &bulk, 122);
                    trace.push(format!("大宗目录铺到 {} 项", children_of(&m, &bulk).len()));
                }
                let before = berry_sys::disk();
                let g = geo(&before);
                let free_before = free_clusters(&before);
                let dirs = dirs_of(&m, 4);
                let files = files_of(&m);
                macro_rules! step_done {
                    () => {
                        check_views(&mut fat, &m, &mut report, &here);
                        check_disk(&mut fat, &m, &mut report, &here);
                        if !report.is_empty() {
                            break;
                        }
                        // 偶尔掉电重启：盘上的东西一样都在。
                        if rng.below(10) == 0 {
                            drop(fat);
                            fat = Some(
                                fat::init(berry_sys::kernel_reset(berry_sys::disk()))
                                    .expect("重挂"),
                            );
                            let tag2 = format!("{here} 重挂");
                            check_views(&mut fat, &m, &mut report, &tag2);
                            check_disk(&mut fat, &m, &mut report, &tag2);
                            if !report.is_empty() {
                                break;
                            }
                        }
                    };
                }
                match rng.below(86) {
                    0..=29 => {
                        // 建 / 覆写一个文件。
                        let to_bulk = m.contains_key(&bulk) && rng.below(2) == 0;
                        let dir = if to_bulk {
                            bulk.clone()
                        } else {
                            dirs[rng.below(dirs.len())].clone()
                        };
                        let kids = children_of(&m, &dir);
                        let existing: Vec<String> = kids
                            .iter()
                            .filter(|(_, n)| matches!(n, Node::File(_)))
                            .map(|(n, _)| n.clone())
                            .collect();
                        let name = if !existing.is_empty() && rng.below(3) == 0 {
                            existing[rng.below(existing.len())].clone()
                        } else {
                            loop {
                                let n = file_name(&mut rng);
                                if !kids.iter().any(|(k, _)| *k == n) {
                                    break n;
                                }
                            }
                        };
                        let mut path = dir.clone();
                        path.push(name);
                        let is_new = !m.contains_key(&path);
                        let len = [
                            0usize, 1, 10, 100, 500, 1000, 2047, 2048, 2049, 3000, 5000, 9000,
                        ][rng.below(12)];
                        let data = blob(&mut rng, len);
                        let needed = len.div_ceil(g.clus_bytes);
                        if is_new && oracle_no_slot(&before, dir_first(&before, &dir)) {
                            step_done!();
                            continue; // 放新项的格子没了：这一步不试（失败的建文件会把事务留在槽里）
                        }
                        let r = put_file(fat.as_mut().unwrap(), &wire_of(&path), &data);
                        tr!(
                            "建/覆写 {path:?} {len} 字节（新 {is_new}，空闲 {free_before}）→ {r:?}"
                        );
                        let fits = free_before >= needed;
                        if fits && r != (ST_OK, 0) {
                            report.push(format!("{here}：建 / 覆写 {path:?}（{len} 字节，新 {is_new}，空闲 {free_before}）回 {r:?}，该成"));
                        } else if !fits && r.0 != ST_FULL {
                            report.push(format!("{here}：建 / 覆写 {path:?}（{len} 字节）空闲只有 {free_before} 却回 {r:?}，该回满"));
                        } else if r == (ST_OK, 0) {
                            m.insert(path, Node::File(data));
                        } else if berry_sys::disk() != before {
                            report.push(format!("{here}：建 / 覆写回满却动了盘"));
                        } else if !bail_out(&mut fat, &mut m, &path, r.1) {
                            report.push(format!("{here}：建 / 覆写回满之后截到 0 收尾没成"));
                        }
                    }
                    30..=39 => {
                        // 截短 / 零扩。
                        if files.is_empty() {
                            step_done!();
                            continue;
                        }
                        let path = files[rng.below(files.len())].clone();
                        let Node::File(old) = m[&path].clone() else {
                            continue;
                        };
                        let size = [0usize, 1, 50, 100, 2048, 3000, 6000, 12000][rng.below(8)];
                        let r =
                            fat.as_mut()
                                .unwrap()
                                .stage_trunc(&wire_of(&path), size as u32, 0, 0);
                        tr!(
                            "截短 {path:?}（原 {} 字节）到 {size}（空闲 {free_before}）→ {r:?}",
                            old.len()
                        );
                        let fits = free_before >= size.div_ceil(g.clus_bytes);
                        if fits && r != Some((ST_OK, 0)) {
                            report.push(format!("{here}：截短 {path:?}（原 {} 字节）到 {size}（空闲 {free_before}）回 {r:?}，该成", old.len()));
                        } else if !fits && r.map(|r| r.0) != Some(ST_FULL) {
                            report.push(format!("{here}：截短 {path:?} 到 {size} 空闲只有 {free_before} 却回 {r:?}，该回满"));
                        } else if fits {
                            let mut c = old;
                            c.resize(size, 0);
                            m.insert(path, Node::File(c));
                        } else if berry_sys::disk() != before {
                            report.push(format!("{here}：截短回满却动了盘"));
                        } else if !bail_out(&mut fat, &mut m, &path, r.unwrap().1) {
                            report.push(format!("{here}：截短回满之后截到 0 收尾没成"));
                        }
                    }
                    40..=54 => {
                        // 从偏移处写一片再按新长关闭（没攥事务号的 PUT = 整件重写）。
                        if files.is_empty() {
                            step_done!();
                            continue;
                        }
                        let path = files[rng.below(files.len())].clone();
                        let Node::File(old) = m[&path].clone() else {
                            continue;
                        };
                        let off = rng.below(old.len() + 3000);
                        let dlen = 1 + rng.below(600);
                        let new_len = (off + dlen).max(old.len());
                        let data = blob(&mut rng, dlen);
                        let wire = wire_of(&path);
                        let (r, x) = put_chunk(fat.as_mut().unwrap(), &wire, off as u32, &data, 0);
                        if r != Ok(()) {
                            report.push(format!("{here}：偏移写的分片（{path:?}）回 {r:?}"));
                        } else {
                            let t = fat
                                .as_mut()
                                .unwrap()
                                .stage_trunc(&wire, new_len as u32, x, 0);
                            tr!("偏移写 {path:?} off {off} +{dlen}（原 {} 字节 → {new_len}，空闲 {free_before}）→ 关闭 {t:?}", old.len());
                            let fits = free_before >= new_len.div_ceil(g.clus_bytes);
                            if fits && t != Some((ST_OK, 0)) {
                                report.push(format!("{here}：偏移写 {path:?} off {off} +{dlen}（原 {} 字节 → {new_len}，空闲 {free_before}）回 {t:?}，该成", old.len()));
                            } else if !fits && t.map(|t| t.0) != Some(ST_FULL) {
                                report.push(format!("{here}：偏移写 {path:?} 到 {new_len} 空闲只有 {free_before} 却回 {t:?}，该回满"));
                            } else if fits {
                                // 新事务的底稿是空白的（整件重写的旧语义）：只有这次 PUT 带到的
                                // 那些字节是写的，前后的地方都是零——旧内容不在了。
                                let mut c = vec![0u8; new_len];
                                c[off..off + dlen].copy_from_slice(&data);
                                m.insert(path, Node::File(c));
                            } else if berry_sys::disk() != before {
                                report.push(format!("{here}：偏移写回满却动了盘"));
                            } else if !bail_out(&mut fat, &mut m, &path, t.unwrap().1) {
                                report.push(format!("{here}：偏移写回满之后截到 0 收尾没成"));
                            }
                        }
                    }
                    55..=70 => {
                        // 删一个文件。
                        if files.is_empty() {
                            step_done!();
                            continue;
                        }
                        let path = files[rng.below(files.len())].clone();
                        let r = fat.as_mut().unwrap().unlink(&wire_of(&path), 0);
                        tr!("删文件 {path:?} → {r:?}");
                        if r != Some(ST_OK) {
                            report.push(format!("{here}：删 {path:?} 没成"));
                        } else {
                            m.remove(&path);
                        }
                    }
                    71..=78 => {
                        // 建一个目录（至多三层深）。
                        let dirs3 = dirs_of(&m, 3);
                        let dir = dirs3[rng.below(dirs3.len())].clone();
                        let kids = children_of(&m, &dir);
                        let name = loop {
                            let n: String = (0..1 + rng.below(5))
                                .map(|_| (b"GHIJKLM"[rng.below(7)]) as char)
                                .collect();
                            if !kids.iter().any(|(k, _)| *k == n) {
                                break n;
                            }
                        };
                        let mut path = dir.clone();
                        path.push(name);
                        if oracle_no_slot(&before, dir_first(&before, &dir)) || free_before == 0 {
                            step_done!();
                            continue;
                        }
                        let r = fat.as_mut().unwrap().mkdir(&wire_of(&path));
                        tr!("建目录 {path:?} → {r:?}");
                        if r != Some(ST_OK) {
                            report.push(format!(
                                "{here}：建目录 {path:?} 没成（空闲 {free_before}）——{r:?}"
                            ));
                        } else {
                            m.insert(path, Node::Dir);
                        }
                    }
                    79..=85 => {
                        // 删一个目录：非空回 ST_NOEMPTY 且不动盘，空的删掉。
                        let targets: Vec<Vec<String>> = m
                            .iter()
                            .filter(|(p, n)| !p.is_empty() && **n == Node::Dir)
                            .map(|(p, _)| p.clone())
                            .collect();
                        if targets.is_empty() {
                            step_done!();
                            continue;
                        }
                        let path = targets[rng.below(targets.len())].clone();
                        let empty = children_of(&m, &path).is_empty();
                        let r = fat.as_mut().unwrap().unlink(&wire_of(&path), 0);
                        tr!(
                            "删目录 {path:?}（{}）→ {r:?}",
                            if empty { "空" } else { "非空" }
                        );
                        if empty && r == Some(ST_OK) {
                            m.remove(&path);
                        } else if !empty && r == Some(ST_NOEMPTY) && berry_sys::disk() == before {
                            // 照拒
                        } else {
                            report.push(format!(
                                "{here}：删目录 {path:?}（{}）回 {r:?}",
                                if empty { "空" } else { "非空" }
                            ));
                        }
                    }
                    _ => {}
                }
                step_done!();
            }
            assert!(
                report.is_empty(),
                "{}\n最近几步：\n{}",
                report.join("；"),
                trace
                    .iter()
                    .rev()
                    .take(14)
                    .rev()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
    }
}

/// 暂存槽里有某个目录下的未落盘写事务时，该目录不是空目录——`unlink` 必须拒回
/// `ST_NOEMPTY`。否则目录被删掉后，槽里的事务提交永远找不到父目录（`ST_NOENT`）、
/// `flush_old` 与 `stage_trunc` 又把失败的槽原样放回，整套 FAT 写槽永久楔死。
#[test]
fn unlink_refuses_dir_with_staged_child_and_never_wedges_the_write_slot() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"WORK"), Some(ST_OK));
    assert_eq!(f.mkdir(b"W"), Some(ST_OK));

    // 1) 活写者正在 WORK 里写 NEW.TXT（盘上 WORK 尚空）：删 WORK 必回 ST_NOEMPTY；
    //    无关空目录 W（名字只是前缀字母、不是 11 字节段前缀）不受影响、照常删掉。
    let p1 = berry_sys::spawn_process(false);
    let xid = match f.stage_put(b"WORK\0NEW.TXT", 0, b"staged-body", 0, p1) {
        Some((StageRes::Staged, now)) => now,
        _ => panic!("预期 Staged"),
    };
    assert_ne!(xid, 0);
    let before = berry_sys::disk();
    assert_eq!(
        f.unlink(b"WORK", 0),
        Some(ST_NOEMPTY),
        "WORK 里有暂存写事务，不能当空目录删掉"
    );
    assert_eq!(berry_sys::disk(), before, "拒删不许动盘");
    assert_eq!(
        f.unlink(b"W", 0),
        Some(ST_OK),
        "无关空目录 W 不是 WORK\\0NEW.TXT 的祖先，须照常删掉"
    );
    assert_eq!(f.stage_trunc(b"WORK\0NEW.TXT", 11, xid, 0), Some((ST_OK, 0)));
    assert_eq!(
        get_all(&mut f, b"WORK\0NEW.TXT").as_deref(),
        Some(&b"staged-body"[..])
    );

    // 2) 两层子目录 A\0B 里有死写者残留的暂存事务：删 A\0B 同样必回 ST_NOEMPTY，
    //    否则后续外人写 OTHER.TXT 触发回收时 commit(A\0B\0LATE.TXT) 恒报 ST_NOENT、
    //    整个 FAT 写槽永久楔死。
    assert_eq!(f.mkdir(b"A"), Some(ST_OK));
    assert_eq!(f.mkdir(b"A\0B"), Some(ST_OK));
    let p2 = berry_sys::spawn_process(false);
    assert!(matches!(
        f.stage_put(b"A\0B\0LATE.TXT", 0, b"from-dead-writer", 0, p2),
        Some((StageRes::Staged, _))
    ));
    berry_sys::kill(p2);
    assert_eq!(
        f.unlink(b"A\0B", 0),
        Some(ST_NOEMPTY),
        "A\\0B 里有待回收写事务，不能删空目录"
    );
    // 第三者写根目录别的文件：正常回收落盘 A\0B\0LATE.TXT 并写入 OTHER.TXT，写槽不楔死。
    assert_eq!(put_file(&mut f, b"OTHER.TXT", b"alive"), (ST_OK, 0));
    assert_eq!(
        get_all(&mut f, b"A\0B\0LATE.TXT").as_deref(),
        Some(&b"from-dead-writer"[..])
    );
    assert_eq!(get_all(&mut f, b"OTHER.TXT").as_deref(), Some(&b"alive"[..]));
}

/// 子目录 `readdir_page` 在 `start` 落到目录尾之后（或两页之间目录缩了）时，
/// 不得把槽里未落盘的暂存文件反复吐出来——须与根目录 `append_names_page` 一样
/// 先判 `skip > 0` 即回空页 + `more = false`。
#[test]
fn subdir_readdir_past_end_does_not_repeat_the_staged_file() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"WORK"), Some(ST_OK));
    assert_eq!(put_file(&mut f, b"WORK\0A.TXT", b"a"), (ST_OK, 0));
    assert_eq!(put_file(&mut f, b"WORK\0B.TXT", b"b"), (ST_OK, 0));

    let p1 = berry_sys::spawn_process(false);
    let xid = match f.stage_put(b"WORK\0STAGED.TXT", 0, b"draft", 0, p1) {
        Some((StageRes::Staged, now)) => now,
        _ => panic!("预期 Staged"),
    };

    let page_at = |f: &mut fat::Fat, path: &[u8], start: usize| -> (Vec<(Vec<u8>, u8)>, bool) {
        let mut nb = [0u8; DIR_PAGE_MAX];
        let mut tb = [0u8; DIR_PAGE_MAX_CNT];
        let mut page = DirPage::new(&mut nb, &mut tb);
        let more = match f.readdir_page(path, &mut page, start) {
            FatList::Names(m) => m,
            _ => panic!("预期 Names"),
        };
        let items: Vec<(Vec<u8>, u8)> = if page.count() == 0 {
            Vec::new()
        } else {
            page.names()
                .split(|&b| b == 0)
                .zip(page.types().iter().copied())
                .map(|(n, t)| (n.to_vec(), t))
                .collect()
        };
        (items, more)
    };

    // 盘上 2 项 + 暂存 1 项 = 共 3 项（索引 0, 1, 2）。
    let (items, more) = page_at(&mut f, b"WORK", 0);
    assert!(!more);
    assert_eq!(
        items,
        vec![
            (b"A.TXT".to_vec(), TYPE_FILE),
            (b"B.TXT".to_vec(), TYPE_FILE),
            (b"STAGED.TXT".to_vec(), TYPE_FILE),
        ]
    );
    let (items, more) = page_at(&mut f, b"WORK", 2);
    assert!(!more);
    assert_eq!(items, vec![(b"STAGED.TXT".to_vec(), TYPE_FILE)]);

    // 越过末项（start = 3, 4, 99）：必须全是空页，绝不重复吐出 STAGED.TXT。
    for start in [3usize, 4, 99] {
        let (items, more) = page_at(&mut f, b"WORK", start);
        assert!(
            items.is_empty() && !more,
            "start={start} 越过目录尾后须为空页，却得到 {items:?} more={more}"
        );
    }

    // 落盘收尾，换测「两页之间目录缩了」：第 1 页取 k 项后删掉盘上文件使总数 < k，
    // 续取第 2 页（start = k）须为空页，不得把槽里的 TAIL.TXT 凭空吐进第 2 页。
    assert_eq!(f.stage_trunc(b"WORK\0STAGED.TXT", 5, xid, 0), Some((ST_OK, 0)));
    assert_eq!(f.mkdir(b"SHRINK"), Some(ST_OK));
    for i in 0..30u32 {
        let name = format!("SHRINK\0F{i:02}LONG.TXT");
        assert_eq!(put_file(&mut f, name.as_bytes(), b"x"), (ST_OK, 0));
    }
    let p2 = berry_sys::spawn_process(false);
    let xid2 = match f.stage_put(b"SHRINK\0TAIL.TXT", 0, b"t", 0, p2) {
        Some((StageRes::Staged, now)) => now,
        _ => panic!("预期 Staged"),
    };
    let (page1, more1) = page_at(&mut f, b"SHRINK", 0);
    assert!(more1 && !page1.is_empty(), "30 项加暂存必跨页");
    let k = page1.len();
    for i in 0..25u32 {
        let name = format!("SHRINK\0F{i:02}LONG.TXT");
        assert_eq!(f.unlink(name.as_bytes(), 0), Some(ST_OK));
    }
    // 现在盘上只剩 5 项 + 暂存 1 项 = 6 项，而 k > 6。
    assert!(k > 6, "页 1 应多于 6 项，实得 {k}");
    let (page2, more2) = page_at(&mut f, b"SHRINK", k);
    assert!(
        page2.is_empty() && !more2,
        "目录缩到 6 项后以 start={k} 续读须为空页，却得到 {page2:?} more={more2}"
    );
    assert_eq!(f.stage_trunc(b"SHRINK\0TAIL.TXT", 1, xid2, 0), Some((ST_OK, 0)));
}

/// 句柄所有权契约（`main.rs` 的 `proc_taken` 规则）：`stage_put` 与 `stage_trunc`
/// 只有在返回 `Some(..)` 时才接管调用方传入的 `proc` 句柄；返回 `None`（路径不归 FAT）
/// 时绝不得提前关闭 `proc`，否则 `main.rs` 在 `None` 路径统一关闭会触发 double-close。
#[test]
fn stage_trunc_and_stage_put_respect_proc_handle_ownership_contract() {
    let (mut f, _) = mount16();

    // 1) stage_trunc 对父目录不在 FAT 盘上的 8.3 路径（WAct::New 与 WAct::Resume 两路）返 None：
    //    句柄必须仍由调用方持有，调用方随后 close 须返回 0（非 BERRY_ERR_BAD_HANDLE）。
    for held in [0u32, 99] {
        let p = berry_sys::spawn_process(false);
        assert_eq!(f.stage_trunc(b"NOEXIST\0FILE.TXT", 0, held, p), None);
        assert_eq!(
            berry_sys::berry_handle_close(p),
            0,
            "stage_trunc(held={held}) 返回 None 时不得提前关闭 proc 句柄（否则 main.rs double-close）"
        );
    }

    // 2) stage_put 返 None 路径同样不得提前关闭 proc。
    for held in [0u32, 99] {
        let p = berry_sys::spawn_process(false);
        assert!(f.stage_put(b"NOEXIST\0FILE.TXT", 0, b"x", held, p).is_none());
        assert_eq!(
            berry_sys::berry_handle_close(p),
            0,
            "stage_put(held={held}) 返回 None 时不得提前关闭 proc 句柄"
        );
    }

    // 3) stage_trunc 返 Some 的各路径（正常提交、超帽、根目录同名目录、Busy）都已接管并关闭 proc。
    assert_eq!(f.mkdir(b"DIR1"), Some(ST_OK));
    for (path, size) in [
        (&b"EMPTY.TXT"[..], 0u32),
        (&b"TOOBIG.TXT"[..], berry_fsproto::FILE_SIZE_MAX as u32 + 1),
        (&b"DIR1"[..], 0u32),
    ] {
        let p = berry_sys::spawn_process(false);
        assert!(f.stage_trunc(path, size, 0, p).is_some());
        assert_eq!(
            berry_sys::berry_handle_close(p),
            berry_sys::BERRY_ERR_BAD_HANDLE,
            "stage_trunc({path:?}) 返回 Some 时须已关闭 proc，不得泄漏句柄"
        );
    }
    // 槽被活写者占着时，外人的 stage_trunc 返 Some(ST_BUSY) 也须关闭外人的 proc。
    let owner = berry_sys::spawn_process(false);
    let xid = match f.stage_put(b"HELD.TXT", 0, b"abc", 0, owner) {
        Some((StageRes::Staged, x)) => x,
        _ => panic!("预期 Staged"),
    };
    let other = berry_sys::spawn_process(false);
    assert_eq!(f.stage_trunc(b"OTHER.TXT", 0, 0, other), Some((ST_BUSY, 0)));
    assert_eq!(
        berry_sys::berry_handle_close(other),
        berry_sys::BERRY_ERR_BAD_HANDLE,
        "stage_trunc 返回 ST_BUSY 时须已关闭外人 proc"
    );
    let close_p = berry_sys::spawn_process(false);
    assert_eq!(f.stage_trunc(b"HELD.TXT", 3, xid, close_p), Some((ST_OK, 0)));
    assert_eq!(berry_sys::berry_handle_close(close_p), berry_sys::BERRY_ERR_BAD_HANDLE);
    assert_eq!(berry_sys::berry_handle_close(owner), berry_sys::BERRY_ERR_BAD_HANDLE);
}

/// `load_clus` 逐扇区把新簇载入单簇缓存 `self.cache`：若第 0 扇区已覆写进缓存而后续
/// 扇区读失败（瞬时 `ST_BAD`、会话未毒化），旧 `cache_clus` 必须已失效——否则下次读回
/// 旧簇直接命中被撕裂的缓存，前 512 字节被静默污染成另一个文件/目录的数据。
#[test]
fn partial_cluster_read_failure_does_not_corrupt_cached_cluster() {
    let (mut f, _) = mount16();
    // FAT16 基准卷每簇 4 扇区 = 2048 B：写两个各占 1 整簇、内容迥异的文件。
    let a_body = vec![0xAAu8; 2048];
    let b_body = vec![0xBBu8; 2048];
    assert_eq!(put_file(&mut f, b"FILEA.BIN", &a_body), (ST_OK, 0));
    assert_eq!(put_file(&mut f, b"FILEB.BIN", &b_body), (ST_OK, 0));

    // 先把 FILEA 载入单簇缓存（cache_clus == cA）。
    assert_eq!(get_all(&mut f, b"FILEA.BIN").as_deref(), Some(a_body.as_slice()));

    // 注入第 2 次扇区读失败：载入 FILEB 时第 0 扇区成功覆写 self.cache[0..512]，
    // 第 1 扇区回 ST_BAD（RpcRes::Fail，会话保持干净）。
    let (reads_before, _) = berry_sys::io_counts();
    berry_sys::set_read_fail_at(Some(reads_before + 2));
    assert_eq!(get_all(&mut f, b"FILEB.BIN"), None);
    berry_sys::set_read_fail_at(None);

    // 再读 FILEA：绝不能命中被 FILEB 第 0 扇区污染的缓存。
    assert_eq!(
        get_all(&mut f, b"FILEA.BIN").as_deref(),
        Some(a_body.as_slice()),
        "FILEB 半途读失败不得污染 FILEA 的单簇缓存"
    );
    // FILEB 在故障消除后也应正常可读。
    assert_eq!(get_all(&mut f, b"FILEB.BIN").as_deref(), Some(b_body.as_slice()));
}

/// 并发写事务 × 闲置落盘 × 进程退出回收 × 续写冲突 × 目录操作 × 瞬时读故障注入的随机交错对模型：
/// 覆盖第 38 测不碰的「在槽未落盘事务」交错面，每步同时对账有效视图（盘面 + 暂存槽）、
/// 独立 oracle 读盘器（仅已落盘）、子目录/根越尾分页、双 FAT、STATFS 与句柄表零泄漏。
#[test]
fn random_interleaved_transactions_idle_flushes_and_read_faults_match_model() {
    use berry_fsproto::write_txn::{FLUSH_LOG_CAP, IDLE_FLUSH_NS, UNKNOWN_OWNER_LEASE_NS};
    use std::collections::{BTreeMap, VecDeque};

    struct Writer {
        held: u32,
        /// 0 = 主人不明写者（如 svcmgr，按 10s 租期算活）；非 0 = 测试侧持有的进程句柄。
        proc: berry_sys::Handle,
    }

    struct Slot {
        path: Vec<String>,
        buf: Vec<u8>,
        xid: u32,
        /// None = 主人不明（按租期）；Some(true/false) = 进程句柄对应进程是否存活。
        owner_alive_flag: Option<std::rc::Rc<std::cell::Cell<bool>>>,
        touch_ns: u64,
    }

    impl Slot {
        fn alive(&self, now: u64) -> bool {
            match &self.owner_alive_flag {
                Some(f) => f.get(),
                None => now.saturating_sub(self.touch_ns) < UNKNOWN_OWNER_LEASE_NS,
            }
        }
    }

    fn dup_proc(p: berry_sys::Handle) -> berry_sys::Handle {
        if p == 0 {
            return 0;
        }
        let mut out = 0;
        assert_eq!(
            berry_sys::berry_handle_duplicate(p, berry_sys::RIGHT_TRANSFER, &mut out),
            0
        );
        out
    }

    fn is_strict_ancestor(dir: &[String], child: &[String]) -> bool {
        child.len() > dir.len() && child[..dir.len()] == *dir
    }

    fn check_past_end_readdir(
        fat: &mut Option<fat::Fat>,
        eff: &Model,
        report: &mut Vec<String>,
        tag: &str,
    ) {
        let cnt = children_of(eff, &[]).len();
        let empty_tree = Tree::new();
        for start in [cnt, cnt + 3] {
            let mut rep = [0u8; 256];
            let mut nb = [0u8; DIR_PAGE_MAX];
            let mut tb = [0u8; DIR_PAGE_MAX_CNT];
            let n = dispatch::readdir_reply(
                &empty_tree,
                fat,
                &mut rep,
                7,
                b"",
                b"",
                start,
                &mut nb,
                &mut tb,
            );
            let p = parse_reply_dir(&rep[..n]).unwrap().unwrap();
            if !p.ty.is_empty() || p.more {
                report.push(format!("{tag}：根越尾 start={start} 非空或 more=true"));
            }
        }
    }

    fn check_subdir_past_end(
        f: &mut fat::Fat,
        eff: &Model,
        report: &mut Vec<String>,
        tag: &str,
    ) {
        for (path, node) in eff {
            if path.is_empty() || *node != Node::Dir {
                continue;
            }
            let cnt = children_of(eff, path).len();
            let wire = wire_of(path);
            for start in [cnt, cnt + 3] {
                let mut nb = [0u8; DIR_PAGE_MAX];
                let mut tb = [0u8; DIR_PAGE_MAX_CNT];
                let mut page = DirPage::new(&mut nb, &mut tb);
                match f.readdir_page(&wire, &mut page, start) {
                    FatList::Names(more) => {
                        if page.count() != 0 || more {
                            report.push(format!(
                                "{tag}：子目录 {path:?} 越尾 start={start} 吐出 {} 项 more={more}",
                                page.count()
                            ));
                        }
                    }
                    _ => report.push(format!("{tag}：子目录 {path:?} 越尾 start={start} 非 Names")),
                }
            }
        }
    }

    for &(fmt, is12, seeds, steps) in &[("FAT16", false, 4u64, 150usize), ("FAT12", true, 2u64, 120usize)] {
        for seed in 1..=seeds {
            let mut rng = Rng(seed
                .wrapping_mul(0xD1B5_4A32_D192_ED03)
                .wrapping_add(if is12 { 0xCAFE_12 } else { 0xCAFE_16 }));
            let (f0, _) = if is12 { mount12() } else { mount16() };
            let mut fat = Some(f0);
            let mut now = 10_000_000_000u64;
            berry_sys::set_now_ns(now);

            let mut disk_m: Model = oracle_walk(&berry_sys::disk()).0;
            let mut slot: Option<Slot> = None;
            let mut ver_seq: u64 = 1;
            let mut disk_ver: BTreeMap<Vec<String>, u64> = BTreeMap::new();
            let mut flushed: VecDeque<(u32, Vec<String>, u64)> = VecDeque::new();

            // 三个写者：前两个带进程句柄，第三个是主人不明写者（proc=0）。
            let mut flags = [
                Some(std::rc::Rc::new(std::cell::Cell::new(true))),
                Some(std::rc::Rc::new(std::cell::Cell::new(true))),
                None,
            ];
            let mut writers = [
                Writer { held: 0, proc: berry_sys::spawn_process(false) },
                Writer { held: 0, proc: berry_sys::spawn_process(false) },
                Writer { held: 0, proc: 0 },
            ];

            let mut trace: Vec<String> = Vec::new();
            let mut report: Vec<String> = Vec::new();

            // 先建两个子目录，让多级目录与暂存槽交错从第 1 步就能发生。
            for d in [vec!["D1".to_string()], vec!["D1".to_string(), "D2".to_string()]] {
                assert_eq!(fat.as_mut().unwrap().mkdir(&wire_of(&d)), Some(ST_OK));
                disk_m.insert(d, Node::Dir);
            }

            let record_flush =
                |flushed: &mut VecDeque<(u32, Vec<String>, u64)>, xid: u32, path: Vec<String>, v: u64| {
                    if flushed.len() == FLUSH_LOG_CAP {
                        flushed.pop_front();
                    }
                    flushed.push_back((xid, path, v));
                };

            let commit_to_disk = |disk_m: &mut Model,
                                  disk_ver: &mut BTreeMap<Vec<String>, u64>,
                                  ver_seq: &mut u64,
                                  path: Vec<String>,
                                  buf: Vec<u8>|
             -> u64 {
                disk_m.insert(path.clone(), Node::File(buf));
                let v = *ver_seq;
                *ver_seq += 1;
                disk_ver.insert(path, v);
                v
            };

            let is_conflict = |flushed: &VecDeque<(u32, Vec<String>, u64)>,
                               disk_ver: &BTreeMap<Vec<String>, u64>,
                               held: u32,
                               path: &[String]|
             -> bool {
                if held == 0 {
                    return false;
                }
                match flushed.iter().find(|(x, p, _)| *x == held && p.as_slice() == path) {
                    Some((_, _, fver)) => disk_ver.get(path).copied().unwrap_or(0) != *fver,
                    None => false,
                }
            };

            for step in 0..steps {
                let here = format!("{fmt} 种子 {seed} 第 {step} 步");
                let roll = rng.below(100);
                // 保持盘上文件总数适中（根目录最多 16 槽，留足空间避免盘满分散焦点）。
                let pick_target = |rng: &mut Rng, disk_m: &Model, slot: &Option<Slot>| -> Option<Vec<String>> {
                    if rng.below(3) == 0 {
                        if let Some(s) = slot {
                            return Some(s.path.clone());
                        }
                    }
                    let files = files_of(disk_m);
                    if !files.is_empty() && rng.below(2) == 0 {
                        return Some(files[rng.below(files.len())].clone());
                    }
                    let dirs = dirs_of(disk_m, 3);
                    let dir = dirs[rng.below(dirs.len())].clone();
                    // 根目录若只剩 <= 4 个空槽，优先挑子目录；若无子目录则只覆写已有文件，防根目录满。
                    let dir = if dir.is_empty() && children_of(disk_m, &[]).len() >= 12 {
                        match dirs.iter().find(|d| !d.is_empty()).cloned() {
                            Some(sub) => sub,
                            None => return files.first().cloned(),
                        }
                    } else {
                        dir
                    };
                    if oracle_no_slot(&berry_sys::disk(), dir_first(&berry_sys::disk(), &dir)) {
                        return files.first().cloned();
                    }
                    let mut p = dir;
                    p.push(format!("T{}.BIN", rng.below(6)));
                    if matches!(disk_m.get(&p), Some(Node::Dir)) {
                        return files.first().cloned();
                    }
                    Some(p)
                };

                match roll {
                    0..=29 => {
                        // stage_put
                        let wi = rng.below(3);
                        let Some(path) = pick_target(&mut rng, &disk_m, &slot) else {
                            continue;
                        };
                        let off = (rng.below(6) * 128) as u32;
                        let len = rng.below(CHUNK + 1);
                        let data = blob(&mut rng, len);
                        let end = off as usize + len;
                        let held = writers[wi].held;
                        let dup = dup_proc(writers[wi].proc);
                        let res = fat
                            .as_mut()
                            .unwrap()
                            .stage_put(&wire_of(&path), off, &data, held, dup);
                        trace.push(format!("步{step}: W{wi}(held={held}) PUT {path:?} off={off} len={len}"));

                        // 模型预测
                        let act_kind = match &slot {
                            None => if held == 0 { "new" } else { "resume" },
                            Some(s) if s.xid == held => if s.path == path { "cont" } else { "switch" },
                            Some(s) => if s.alive(now) { "busy" } else { "reclaim" },
                        };
                        match act_kind {
                            "busy" => {
                                if !matches!(res, Some((StageRes::Deny(ST_BUSY), 0))) {
                                    report.push(format!("{here}：PUT 撞活槽应回 ST_BUSY"));
                                }
                            }
                            "cont" => {
                                let s = slot.as_mut().unwrap();
                                if end > s.buf.len() {
                                    s.buf.resize(end, 0);
                                }
                                s.buf[off as usize..end].copy_from_slice(&data);
                                s.touch_ns = now;
                                if !matches!(res, Some((StageRes::Staged, x)) if x == s.xid) {
                                    report.push(format!("{here}：PUT 续写应回 Staged 同 xid"));
                                }
                            }
                            "new" => match res {
                                Some((StageRes::Staged, x)) if x != 0 => {
                                    let mut buf = vec![0u8; end];
                                    buf[off as usize..end].copy_from_slice(&data);
                                    slot = Some(Slot {
                                        path,
                                        buf,
                                        xid: x,
                                        owner_alive_flag: flags[wi].clone(),
                                        touch_ns: now,
                                    });
                                    writers[wi].held = x;
                                }
                                _ => report.push(format!("{here}：PUT New 应回 Staged")),
                            },
                            "resume" => {
                                if is_conflict(&flushed, &disk_ver, held, &path) {
                                    if !matches!(res, Some((StageRes::Deny(ST_CONFLICT), 0))) {
                                        report.push(format!("{here}：PUT Resume 撞车应回 ST_CONFLICT"));
                                    }
                                } else {
                                    match res {
                                        Some((StageRes::Staged, x)) if x != 0 => {
                                            let mut buf = match disk_m.get(&path) {
                                                Some(Node::File(b)) => b.clone(),
                                                _ => Vec::new(),
                                            };
                                            if end > buf.len() {
                                                buf.resize(end, 0);
                                            }
                                            buf[off as usize..end].copy_from_slice(&data);
                                            slot = Some(Slot {
                                                path,
                                                buf,
                                                xid: x,
                                                owner_alive_flag: flags[wi].clone(),
                                                touch_ns: now,
                                            });
                                            writers[wi].held = x;
                                        }
                                        _ => report.push(format!("{here}：PUT Resume 应回 Staged")),
                                    }
                                }
                            }
                            "switch" | "reclaim" => {
                                let old = slot.take().unwrap();
                                let v = commit_to_disk(
                                    &mut disk_m,
                                    &mut disk_ver,
                                    &mut ver_seq,
                                    old.path.clone(),
                                    old.buf,
                                );
                                if act_kind == "reclaim" {
                                    record_flush(&mut flushed, old.xid, old.path, v);
                                }
                                if held != 0 && is_conflict(&flushed, &disk_ver, held, &path) {
                                    let want_keep = if act_kind == "switch" { held } else { 0 };
                                    if !matches!(res, Some((StageRes::Deny(ST_CONFLICT), k)) if k == want_keep) {
                                        report.push(format!("{here}：PUT {act_kind} 撞车应回 ST_CONFLICT"));
                                    }
                                } else {
                                    match res {
                                        Some((StageRes::Staged, x)) if x != 0 => {
                                            let mut buf = if held != 0 {
                                                match disk_m.get(&path) {
                                                    Some(Node::File(b)) => b.clone(),
                                                    _ => Vec::new(),
                                                }
                                            } else {
                                                Vec::new()
                                            };
                                            if end > buf.len() {
                                                buf.resize(end, 0);
                                            }
                                            buf[off as usize..end].copy_from_slice(&data);
                                            slot = Some(Slot {
                                                path,
                                                buf,
                                                xid: x,
                                                owner_alive_flag: flags[wi].clone(),
                                                touch_ns: now,
                                            });
                                            writers[wi].held = x;
                                        }
                                        _ => report.push(format!("{here}：PUT {act_kind} 应回 Staged")),
                                    }
                                }
                            }
                            _ => unreachable!(),
                        }
                    }
                    30..=47 => {
                        // stage_trunc
                        let wi = rng.below(3);
                        let Some(path) = pick_target(&mut rng, &disk_m, &slot) else {
                            continue;
                        };
                        let size = (rng.below(9) * 96) as u32;
                        let held = writers[wi].held;
                        let dup = dup_proc(writers[wi].proc);
                        let res = fat
                            .as_mut()
                            .unwrap()
                            .stage_trunc(&wire_of(&path), size, held, dup);
                        trace.push(format!("步{step}: W{wi}(held={held}) TRUNC {path:?} size={size} → {res:?}"));

                        let act_kind = match &slot {
                            None => if held == 0 { "new" } else { "resume" },
                            Some(s) if s.xid == held => if s.path == path { "cont" } else { "switch" },
                            Some(s) => if s.alive(now) { "busy" } else { "reclaim" },
                        };
                        match act_kind {
                            "busy" => {
                                if res != Some((ST_BUSY, 0)) {
                                    report.push(format!("{here}：TRUNC 撞活槽应回 ST_BUSY，实得 {res:?}"));
                                }
                            }
                            "cont" => {
                                let mut old = slot.take().unwrap();
                                old.buf.resize(size as usize, 0);
                                commit_to_disk(&mut disk_m, &mut disk_ver, &mut ver_seq, old.path, old.buf);
                                if res != Some((ST_OK, 0)) {
                                    report.push(format!("{here}：TRUNC Continue 应回 ST_OK，实得 {res:?}"));
                                }
                                writers[wi].held = 0;
                            }
                            "new" => {
                                let mut buf = match disk_m.get(&path) {
                                    Some(Node::File(b)) => b.clone(),
                                    _ => Vec::new(),
                                };
                                buf.resize(size as usize, 0);
                                commit_to_disk(&mut disk_m, &mut disk_ver, &mut ver_seq, path, buf);
                                if res != Some((ST_OK, 0)) {
                                    report.push(format!("{here}：TRUNC New 应回 ST_OK，实得 {res:?}"));
                                }
                                writers[wi].held = 0;
                            }
                            "resume" => {
                                if is_conflict(&flushed, &disk_ver, held, &path) {
                                    if res != Some((ST_CONFLICT, 0)) {
                                        report.push(format!("{here}：TRUNC Resume 应回 ST_CONFLICT，实得 {res:?}"));
                                    }
                                    // 客户端在 commit 回 Conflict 时把 held 清零（rpc::commit 契约）。
                                    writers[wi].held = 0;
                                } else {
                                    let mut buf = match disk_m.get(&path) {
                                        Some(Node::File(b)) => b.clone(),
                                        _ => Vec::new(),
                                    };
                                    buf.resize(size as usize, 0);
                                    commit_to_disk(&mut disk_m, &mut disk_ver, &mut ver_seq, path, buf);
                                    if res != Some((ST_OK, 0)) {
                                        report.push(format!("{here}：TRUNC Resume 应回 ST_OK，实得 {res:?}"));
                                    }
                                    writers[wi].held = 0;
                                }
                            }
                            "switch" | "reclaim" => {
                                let old = slot.take().unwrap();
                                let v = commit_to_disk(
                                    &mut disk_m,
                                    &mut disk_ver,
                                    &mut ver_seq,
                                    old.path.clone(),
                                    old.buf,
                                );
                                if act_kind == "reclaim" {
                                    record_flush(&mut flushed, old.xid, old.path, v);
                                }
                                if held != 0 && is_conflict(&flushed, &disk_ver, held, &path) {
                                    if res != Some((ST_CONFLICT, 0)) {
                                        report.push(format!("{here}：TRUNC {act_kind} 应回 ST_CONFLICT，实得 {res:?}"));
                                    }
                                    writers[wi].held = 0;
                                } else {
                                    let mut buf = match disk_m.get(&path) {
                                        Some(Node::File(b)) => b.clone(),
                                        _ => Vec::new(),
                                    };
                                    buf.resize(size as usize, 0);
                                    commit_to_disk(&mut disk_m, &mut disk_ver, &mut ver_seq, path, buf);
                                    if res != Some((ST_OK, 0)) {
                                        report.push(format!("{here}：TRUNC {act_kind} 应回 ST_OK，实得 {res:?}"));
                                    }
                                    writers[wi].held = 0;
                                }
                            }
                            _ => unreachable!(),
                        }
                    }
                    48..=55 => {
                        // 对不存在的 8.3 父目录发 TRUNC/PUT（仅槽空时测 None 句柄所有权，防触发 Switch/Reclaim）。
                        if slot.is_none() {
                            let wi = rng.below(2);
                            let held = writers[wi].held;
                            let dup = dup_proc(writers[wi].proc);
                            let is_trunc = rng.below(2) == 0;
                            let got_none = if is_trunc {
                                fat.as_mut()
                                    .unwrap()
                                    .stage_trunc(b"NOPE\0X.TXT", 0, held, dup)
                                    .is_none()
                            } else {
                                fat.as_mut()
                                    .unwrap()
                                    .stage_put(b"NOPE\0X.TXT", 0, b"x", held, dup)
                                    .is_none()
                            };
                            if !got_none {
                                report.push(format!("{here}：NOPE\\0X.TXT 应返 None"));
                            } else if berry_sys::berry_handle_close(dup) != 0 {
                                report.push(format!("{here}：返 None 时 proc 被提前关（double-close）"));
                            }
                        }
                    }
                    56..=65 => {
                        // 推进假时钟并调用 idle_flush
                        let dt = match rng.below(5) {
                            0..=1 => 200_000_000u64,        // 200ms：未到 500ms
                            2..=3 => IDLE_FLUSH_NS + 1_000, // 500ms+：必到闲置落盘
                            _ => UNKNOWN_OWNER_LEASE_NS + 1_000,
                        };
                        now += dt;
                        berry_sys::set_now_ns(now);
                        let did = fat.as_mut().unwrap().idle_flush(now);
                        let want = slot
                            .as_ref()
                            .is_some_and(|s| now.saturating_sub(s.touch_ns) >= IDLE_FLUSH_NS);
                        trace.push(format!("步{step}: 时钟+{dt}ns idle_flush → {did} (期望 {want})"));
                        if did != want {
                            report.push(format!("{here}：idle_flush={did} 与期望 {want} 不符"));
                        }
                        if want {
                            let old = slot.take().unwrap();
                            let v = commit_to_disk(
                                &mut disk_m,
                                &mut disk_ver,
                                &mut ver_seq,
                                old.path.clone(),
                                old.buf,
                            );
                            record_flush(&mut flushed, old.xid, old.path, v);
                        }
                    }
                    66..=72 => {
                        // 杀死一个有进程句柄的写者，并重生新写者
                        let wi = rng.below(2);
                        assert!(berry_sys::kill(writers[wi].proc));
                        flags[wi].as_ref().unwrap().set(false);
                        assert_eq!(berry_sys::berry_handle_close(writers[wi].proc), 0);
                        flags[wi] = Some(std::rc::Rc::new(std::cell::Cell::new(true)));
                        writers[wi] = Writer { held: 0, proc: berry_sys::spawn_process(false) };
                        trace.push(format!("步{step}: 杀并重生 W{wi}"));
                    }
                    73..=79 => {
                        // mkdir（可能故意撞暂存槽同名文件）
                        let path = if rng.below(2) == 0 && slot.is_some() {
                            slot.as_ref().unwrap().path.clone()
                        } else {
                            let dirs = dirs_of(&disk_m, 3);
                            let mut d = dirs[rng.below(dirs.len())].clone();
                            if d.is_empty() && children_of(&disk_m, &[]).len() >= 12 {
                                continue;
                            }
                            d.push(format!("M{}", rng.below(5)));
                            d
                        };
                        let r = fat.as_mut().unwrap().mkdir(&wire_of(&path));
                        let exists = disk_m.contains_key(&path)
                            || slot.as_ref().is_some_and(|s| s.path == path);
                        trace.push(format!("步{step}: MKDIR {path:?} → {r:?} (exists={exists})"));
                        if exists {
                            if r != Some(ST_EXISTS) {
                                report.push(format!("{here}：MKDIR 已占名 {path:?} 应回 ST_EXISTS，实得 {r:?}"));
                            }
                        } else if r == Some(ST_OK) {
                            disk_m.insert(path, Node::Dir);
                        } else {
                            report.push(format!("{here}：MKDIR {path:?} 失败 {r:?}"));
                        }
                    }
                    80..=91 => {
                        // unlink：删文件（含暂存中文件）或删目录（含带暂存子文件的空目录）
                        let mut cands: Vec<Vec<String>> = disk_m
                            .keys()
                            .filter(|p| !p.is_empty())
                            .cloned()
                            .collect();
                        if let Some(s) = &slot {
                            if !cands.contains(&s.path) {
                                cands.push(s.path.clone());
                            }
                        }
                        if cands.is_empty() {
                            continue;
                        }
                        let path = if rng.below(3) == 0 && slot.is_some() {
                            let s = slot.as_ref().unwrap();
                            if s.path.len() > 1 && rng.below(2) == 0 {
                                s.path[..s.path.len() - 1].to_vec() // 故意打暂存文件的父目录
                            } else {
                                s.path.clone() // 故意打暂存文件自身
                            }
                        } else {
                            cands[rng.below(cands.len())].clone()
                        };
                        let r = fat.as_mut().unwrap().unlink(&wire_of(&path), 0);
                        trace.push(format!("步{step}: UNLINK {path:?} → {r:?}"));

                        if slot.as_ref().is_some_and(|s| s.path == path) {
                            let alive = slot.as_ref().unwrap().alive(now);
                            if alive {
                                if r != Some(ST_BUSY) {
                                    report.push(format!("{here}：UNLINK 活暂存文件 {path:?} 应回 ST_BUSY，实得 {r:?}"));
                                }
                            } else {
                                // 死主人：先落盘留档，再删除（并推进 disk_ver）。
                                let old = slot.take().unwrap();
                                let v = commit_to_disk(
                                    &mut disk_m,
                                    &mut disk_ver,
                                    &mut ver_seq,
                                    old.path.clone(),
                                    old.buf,
                                );
                                record_flush(&mut flushed, old.xid, old.path, v);
                                disk_m.remove(&path);
                                let v2 = ver_seq;
                                ver_seq += 1;
                                disk_ver.insert(path, v2);
                                if r != Some(ST_OK) {
                                    report.push(format!("{here}：UNLINK 死暂存文件应回 ST_OK，实得 {r:?}"));
                                }
                            }
                        } else if slot.as_ref().is_some_and(|s| is_strict_ancestor(&path, &s.path)) {
                            if r != Some(ST_NOEMPTY) {
                                report.push(format!("{here}：UNLINK 含暂存子文件的目录 {path:?} 应回 ST_NOEMPTY，实得 {r:?}"));
                            }
                        } else {
                            match disk_m.get(&path) {
                                Some(Node::File(_)) => {
                                    if r != Some(ST_OK) {
                                        report.push(format!("{here}：UNLINK 文件 {path:?} 应回 ST_OK，实得 {r:?}"));
                                    } else {
                                        disk_m.remove(&path);
                                        let v = ver_seq;
                                        ver_seq += 1;
                                        disk_ver.insert(path, v);
                                    }
                                }
                                Some(Node::Dir) => {
                                    let empty = children_of(&disk_m, &path).is_empty();
                                    if empty {
                                        if r != Some(ST_OK) {
                                            report.push(format!("{here}：UNLINK 空目录 {path:?} 应回 ST_OK，实得 {r:?}"));
                                        } else {
                                            disk_m.remove(&path);
                                        }
                                    } else if r != Some(ST_NOEMPTY) {
                                        report.push(format!("{here}：UNLINK 非空目录 {path:?} 应回 ST_NOEMPTY，实得 {r:?}"));
                                    }
                                }
                                None => {
                                    if r != Some(ST_NOENT) {
                                        report.push(format!("{here}：UNLINK 不存在 {path:?} 应回 ST_NOENT，实得 {r:?}"));
                                    }
                                }
                            }
                        }
                    }
                    _ => {
                        // 瞬时单扇区读故障注入：读盘上非空文件失败，立即清故障，下面 check_views 验缓存零污染。
                        let non_empty: Vec<Vec<String>> = disk_m
                            .iter()
                            .filter(|(p, n)| {
                                matches!(n, Node::File(b) if !b.is_empty())
                                    && slot.as_ref().map(|s| &s.path) != Some(*p)
                            })
                            .map(|(p, _)| p.clone())
                            .collect();
                        if !non_empty.is_empty() {
                            let target = &non_empty[rng.below(non_empty.len())];
                            let (reads_before, _) = berry_sys::io_counts();
                            let fail_at = reads_before + 1 + rng.below(2) as u64;
                            berry_sys::set_read_fail_at(Some(fail_at));
                            let _ = get_all(fat.as_mut().unwrap(), &wire_of(target));
                            berry_sys::set_read_fail_at(None);
                            trace.push(format!("步{step}: 读故障注入 target={target:?} fail_at={fail_at}"));
                        }
                    }
                }

                // 每步全面对账：
                // 1) 有效视图 = disk_m + slot（暂存文件覆写/新增进读面）
                let mut eff = disk_m.clone();
                if let Some(s) = &slot {
                    eff.insert(s.path.clone(), Node::File(s.buf.clone()));
                }
                check_views(&mut fat, &eff, &mut report, &here);
                check_past_end_readdir(&mut fat, &eff, &mut report, &here);
                check_subdir_past_end(fat.as_mut().unwrap(), &eff, &mut report, &here);
                // 2) 盘面严格等于 disk_m（未落盘的槽不得出现在盘面）
                check_disk(&mut fat, &disk_m, &mut report, &here);
                // 3) 句柄表零泄漏：1 channel + 1 vmo + 2 个活测试写者 proc + 槽里若有带句柄的 proc 则 +1
                let want_procs = 2
                    + usize::from(slot.as_ref().is_some_and(|s| s.owner_alive_flag.is_some()));
                let got_procs = berry_sys::handles()
                    .iter()
                    .filter(|(_, k)| *k == "proc")
                    .count();
                if got_procs != want_procs {
                    report.push(format!("{here}：进程句柄泄漏——现有 {got_procs} 个，期望 {want_procs} 个"));
                }

                if !report.is_empty() {
                    break;
                }
            }

            // 清理测试侧进程句柄
            for w in &writers {
                if w.proc != 0 {
                    let _ = berry_sys::berry_handle_close(w.proc);
                }
            }
            assert!(
                report.is_empty(),
                "{}\n最近几步：\n{}",
                report.join("；"),
                trace
                    .iter()
                    .rev()
                    .take(18)
                    .rev()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
    }
}

/// `stage_trunc_fresh` 在目标尚不存在且 `size > 0` 时，必须按 TRUNC create-or-resize
/// 契约（与 RAM 树 `Tree::trunc` 同律）建出 `size` 字节的全零文件，不得忽略 `size`
/// 落成 0 字节空文件。
#[test]
fn trunc_creates_a_new_file_with_nonzero_zero_filled_size() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"WORK"), Some(ST_OK));

    for path in [&b"ZEROED.BIN"[..], &b"WORK\0ZEROED.BIN"[..]] {
        assert_eq!(f.stage_trunc(path, 384, 0, 0), Some((ST_OK, 0)));
        assert!(matches!(f.stat(path), FatStat::Ok(TYPE_FILE, 384)));
        assert_eq!(get_all(&mut f, path).as_deref(), Some(&vec![0u8; 384][..]));
    }
    // size == 0 仍落 0 字节空文件。
    assert_eq!(f.stage_trunc(b"EMPTY0.BIN", 0, 0, 0), Some((ST_OK, 0)));
    assert!(matches!(f.stat(b"EMPTY0.BIN"), FatStat::Ok(TYPE_FILE, 0)));
    assert_eq!(get_all(&mut f, b"EMPTY0.BIN").as_deref(), Some(&[][..]));
}

/// 闲置落盘后写者回到文件头部或中部覆写一段（`off + data.len() < 盘上现长`，走
/// `WAct::Resume` → `open_txn_on_disk`）：`grow_zero` 绝不得静默截断文件尾部。
#[test]
fn resuming_put_inside_existing_file_after_idle_flush_preserves_tail() {
    use berry_fsproto::write_txn::IDLE_FLUSH_NS;

    let (mut f, _) = mount16();
    let mut now = 5_000_000_000u64;
    berry_sys::set_now_ns(now);

    let orig = pattern(1000);
    let mut xid = 0u32;
    for chunk_off in (0..orig.len()).step_by(CHUNK) {
        let end = (chunk_off + CHUNK).min(orig.len());
        let (r, next_xid) = put_chunk(&mut f, b"RESUME.BIN", chunk_off as u32, &orig[chunk_off..end], xid);
        assert_eq!(r, Ok(()));
        xid = next_xid;
    }
    // 闲置 500ms+ 自动落盘：盘上此刻是 1000 字节完整内容，写者手里仍攥着原 xid。
    now += IDLE_FLUSH_NS + 1_000;
    berry_sys::set_now_ns(now);
    assert!(f.idle_flush(now));

    // 写者带着原 xid 回到偏移 0 覆写 16 字节（16 < 1000）：后 984 字节必须原封不动。
    let patch = *b"HEADER-PATCH-016";
    let (r, xid2) = put_chunk(&mut f, b"RESUME.BIN", 0, &patch, xid);
    assert_eq!(r, Ok(()));
    assert_ne!(xid2, 0);

    let mut want = orig.clone();
    want[..16].copy_from_slice(&patch);
    assert!(matches!(f.stat(b"RESUME.BIN"), FatStat::Ok(TYPE_FILE, 1000)));
    assert_eq!(get_all(&mut f, b"RESUME.BIN").as_deref(), Some(want.as_slice()));

    assert_eq!(f.stage_trunc(b"RESUME.BIN", 1000, xid2, 0), Some((ST_OK, 0)));
    assert_eq!(get_all(&mut f, b"RESUME.BIN").as_deref(), Some(want.as_slice()));
}

/// 随机扇区写故障注入 + 掉电重挂 + 重挂后续新建/覆写/删除/STATFS 恢复测试：
/// 连续多轮在随机写操作（覆写多簇文件、建新文件、删文件、建删目录）的任意扇区写入点
/// 注入 ST_BAD，随即掉电重挂（走 `fat::init` + `pin_orphaned_refs`），核对：
/// 1) 始终可重新挂载；
/// 2) 本次操作未触及的全部其他文件与目录内容零损坏；
/// 3) 即使本次覆写撕裂留下孤儿引用簇，重挂后新建的多簇文件绝不抢占被钉住的簇；
/// 4) 目标文件修复/删除后盘面回到完全一致态，可连续推进多轮崩溃恢复。
#[test]
fn random_crash_injection_remount_and_recovery_keep_disk_consistent() {
    for seed in 1..=3u64 {
        let mut rng = Rng(seed.wrapping_mul(0x94D0_49BB_1331_11EB) ^ 0xC4A5_0016);
        let (mut f, _) = mount16();
        let mut m: Model = oracle_walk(&berry_sys::disk()).0;
        assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
        m.insert(vec!["SUB".to_string()], Node::Dir);

        // 先铺几个跨簇文件，制造有旧链可覆写/删除的真实盘面。
        for (p, sz) in [
            (vec!["KEEP1.BIN".to_string()], 3000usize),
            (vec!["SUB".to_string(), "KEEP2.BIN".to_string()], 4500),
            (vec!["SUB".to_string(), "VICTIM.BIN".to_string()], 4200),
        ] {
            let body = blob(&mut rng, sz);
            assert_eq!(put_file(&mut f, &wire_of(&p), &body), (ST_OK, 0));
            m.insert(p, Node::File(body));
        }

        let mut crash_hits = 0usize;
        for round in 0..35usize {
            let tag = format!("种子 {seed} 第 {round} 轮");
            // 选定一个受测目标和动作：0=覆写跨簇文件, 1=在 SUB 建新多簇文件, 2=删 SUB 里一文件, 3=建目录
            let kind = rng.below(4);
            let sub_files: Vec<Vec<String>> = files_of(&m)
                .into_iter()
                .filter(|p| p.len() == 2 && p[0] == "SUB")
                .collect();
            let target = match kind {
                0 if !sub_files.is_empty() => sub_files[rng.below(sub_files.len())].clone(),
                1 => vec!["SUB".to_string(), format!("C{round:02}.BIN")],
                2 if sub_files.len() > 1 => sub_files[rng.below(sub_files.len())].clone(),
                _ => vec!["SUB".to_string(), format!("D{round:02}")],
            };
            let new_len = 2200 + rng.below(3500);
            let new_body = blob(&mut rng, new_len);

            let before_model = m.clone();
            let (_, writes_before) = berry_sys::io_counts();
            // 注入点落在 1..=10 次写之间（覆盖数据扇区、FAT0/FAT1、目录项等全部窗口）。
            let fail_at = writes_before + 1 + rng.below(10) as u64;
            berry_sys::set_write_fail_at(Some(fail_at));
            let res_st = match kind {
                0 | 1 => put_file(&mut f, &wire_of(&target), &new_body).0,
                2 => f.unlink(&wire_of(&target), 0).unwrap(),
                _ => f.mkdir(&wire_of(&target)).unwrap(),
            };
            berry_sys::set_write_fail_at(None);

            if res_st == ST_OK {
                // 故障点落在写总数之后：本次操作完整落盘。
                match kind {
                    0 | 1 => {
                        m.insert(target, Node::File(new_body));
                    }
                    2 => {
                        m.remove(&target);
                    }
                    _ => {
                        m.insert(target, Node::Dir);
                    }
                }
                let mut fat_opt = Some(f);
                let mut report = Vec::new();
                check_views(&mut fat_opt, &m, &mut report, &tag);
                // 无日志 FAT 此前崩溃窗口可能留下已占但无目录项指向的孤儿簇；这里核对：
                // 盘面走查严格等于模型、在册文件/目录簇链互不重叠且长度合规、STATFS 与盘面一致。
                let d = berry_sys::disk();
                let (walked, ents) = oracle_walk(&d);
                if walked != m {
                    report.push(format!("{tag}：正常落盘后盘面走查与模型不符"));
                }
                let mut seen_clus = std::collections::BTreeSet::new();
                let g = geo(&d);
                for (path, ent) in &ents {
                    if ent.first == 0 {
                        continue;
                    }
                    let ch = chain(&d, ent.first);
                    if matches!(walked.get(path), Some(Node::File(_))) {
                        let need = (ent.size as usize + g.clus_bytes - 1) / g.clus_bytes;
                        if ch.len() != need {
                            report.push(format!("{tag}：{path:?} 簇链长 {} != 期望 {need}", ch.len()));
                        }
                    }
                    for &c in &ch {
                        if !seen_clus.insert(c) {
                            report.push(format!("{tag}：交叉链接——簇 {c} 被多个在册项共享"));
                        }
                    }
                }
                assert!(report.is_empty(), "{tag} 正常落盘对账失败：{}", report.join("；"));
                f = fat_opt.unwrap();
                continue;
            }

            crash_hits += 1;
            // 故障命中：模拟立即掉电重挂（走完整 fat::init + pin_orphaned_refs）。
            let before_disk_snap = berry_sys::disk();
            // 若目标原本在盘上有旧内容，记录其旧首簇与首簇字节，验重挂后新文件绝不篡改之。
            let old_target_first = if matches!(before_model.get(&target), Some(Node::File(b)) if !b.is_empty()) {
                oracle_walk(&before_disk_snap).1.get(&target).map(|e| e.first)
            } else {
                None
            };
            let old_first_bytes = old_target_first.map(|c| {
                let g = geo(&before_disk_snap);
                let off = g.data_off + (c as usize - 2) * g.clus_bytes;
                before_disk_snap[off..off + g.clus_bytes].to_vec()
            });

            f = remount();

            // 1) 未触及的全部其他文件与目录必须 100% 完好。
            for (path, node) in &before_model {
                if path.is_empty() || *path == target {
                    continue;
                }
                let wire = wire_of(path);
                match node {
                    Node::File(body) => {
                        assert!(
                            matches!(f.stat(&wire), FatStat::Ok(TYPE_FILE, sz) if sz as usize == body.len()),
                            "{tag}：崩溃重挂后未触及文件 {path:?} STAT 坏了"
                        );
                        assert_eq!(
                            get_all(&mut f, &wire).as_deref(),
                            Some(body.as_slice()),
                            "{tag}：崩溃重挂后未触及文件 {path:?} 内容坏了"
                        );
                    }
                    Node::Dir => {
                        assert!(
                            matches!(f.stat(&wire), FatStat::Ok(TYPE_DIR, 0)),
                            "{tag}：崩溃重挂后未触及目录 {path:?} STAT 坏了"
                        );
                    }
                }
            }

            // 2) 重挂后立即新建多簇文件：若目标处于覆写撕裂态（目录项仍指旧首簇、FAT 已 Free），
            //    挂载对账必须把旧首簇钉住，新文件绝不得复写旧首簇字节！
            let probe_path = vec!["SUB".to_string(), format!("P{round:02}.BIN")];
            let probe_body = vec![0xA5u8; 4500];
            assert_eq!(
                put_file(&mut f, &wire_of(&probe_path), &probe_body),
                (ST_OK, 0),
                "{tag}：重挂后新建探针文件失败"
            );
            assert_eq!(
                get_all(&mut f, &wire_of(&probe_path)).as_deref(),
                Some(probe_body.as_slice())
            );
            if let (Some(c), Some(orig_clus)) = (old_target_first, old_first_bytes) {
                let now_disk = berry_sys::disk();
                let still_points_to_c = oracle_walk(&now_disk)
                    .1
                    .get(&target)
                    .is_some_and(|e| e.first == c);
                if still_points_to_c {
                    let g = geo(&now_disk);
                    let off = g.data_off + (c as usize - 2) * g.clus_bytes;
                    assert_eq!(
                        &now_disk[off..off + g.clus_bytes],
                        orig_clus.as_slice(),
                        "{tag}：新文件抢占并污染了撕裂文件 {target:?} 仍指着的旧首簇 {c}！"
                    );
                }
            }
            // 删掉探针文件以免占满目录，再把可能撕裂的目标重新覆写/清理回健康状态。
            assert_eq!(f.unlink(&wire_of(&probe_path), 0), Some(ST_OK));
            if matches!(kind, 0 | 1) {
                let healed = blob(&mut rng, 2500);
                assert_eq!(
                    put_file(&mut f, &wire_of(&target), &healed),
                    (ST_OK, 0),
                    "{tag}：重挂后重覆写受损目标 {target:?} 失败"
                );
                assert_eq!(get_all(&mut f, &wire_of(&target)).as_deref(), Some(healed.as_slice()));
                m.insert(target, Node::File(healed));
            } else {
                // 删文件或建目录中断：以盘面实况同步模型，再确认未触及项仍全绿。
                m = oracle_walk(&berry_sys::disk()).0;
            }
        }
        assert!(crash_hits >= 15, "种子 {seed} 注入命中的崩溃次数太少（{crash_hits}）");
    }
}

/// 三层根 overlay（RAM `Tree` + FAT 盘面 + FAT 暂存槽）随机交错对模型：
/// 反复增删 RAM 根文件/目录（含故意与 FAT 盘面和暂存槽同名的 8.3 大写影子项）、
/// 增删/暂存 FAT 根文件与目录，每步对账：
/// 1) 根 STAT == 模型合并项数；
/// 2) `dispatch::readdir_reply` 跨页与越尾 == 模型合并序列（名与类型逐项同序）；
/// 3) 未撞 `LIST_MAX` 时根 LIST 与模型名序逐项一致。
#[test]
fn root_overlay_random_interleaving_keeps_readdir_stat_and_list_in_agreement() {
    let mut rng = Rng(0x0EE7_1A2B_3C4D_5E6F);
    let (f0, _) = mount16();
    let mut fat = Some(f0);
    let mut tree = Tree::new();
    // 预建 /etc/mtab，与 fsmgr 真实启动态一致。
    assert_eq!(tree.mkdir(b"etc"), ST_OK);
    assert_eq!(tree.put(b"etc\0mtab", 0, b"/dev/root / fat rw 0 0\n"), ST_OK);

    // 独立模型：分别记 RAM 根插入序列表、FAT 盘面根项、FAT 暂存根名。
    let mut ram_root: Vec<(String, u8)> = vec![("etc".to_string(), TYPE_DIR)];
    let mut fat_disk: Vec<(String, u8)> = {
        let mut v = Vec::new();
        for e in root_entries(&berry_sys::disk()) {
            if e.attr & 0x08 != 0 {
                continue; // 卷标 / LFN 段不入目录列举
            }
            let mut tmp = [0u8; 12];
            let n = berry_fatfs::fat11_display(&e.name11, &mut tmp).unwrap();
            let name = String::from_utf8(tmp[..n].to_vec()).unwrap();
            let ty = if e.attr & 0x10 != 0 { TYPE_DIR } else { TYPE_FILE };
            v.push((name, ty));
        }
        v
    };
    let mut staged_name: Option<(String, u32)> = None;

    // 名字池：既有普通小写名，也有与 FAT 同名的 8.3 大写名（故意制造三层影子）。
    let ram_pool = ["app", "tmp", "HELLO.TXT", "OV0.TXT", "OV1.TXT", "OVD0", "STG.TXT", "cfg"];
    let fat_pool = ["OV0.TXT", "OV1.TXT", "OV2.TXT", "OVD0", "STG.TXT"];

    for step in 0..160usize {
        let roll = rng.below(100);
        match roll {
            0..=24 => {
                // RAM 树建根文件（如果未达文件数帽 9 且不存在）
                let name = ram_pool[rng.below(ram_pool.len())];
                let st = tree.put(name.as_bytes(), 0, b"ram");
                if st == ST_OK && !ram_root.iter().any(|(n, _)| n == name) {
                    ram_root.push((name.to_string(), TYPE_FILE));
                }
            }
            25..=39 => {
                // RAM 树建根目录
                let name = ram_pool[rng.below(ram_pool.len())];
                let st = tree.mkdir(name.as_bytes());
                if st == ST_OK {
                    ram_root.push((name.to_string(), TYPE_DIR));
                }
            }
            40..=54 => {
                // RAM 树删根项（保留 etc）
                let cands: Vec<String> = ram_root
                    .iter()
                    .filter(|(n, _)| n != "etc")
                    .map(|(n, _)| n.clone())
                    .collect();
                if !cands.is_empty() {
                    let name = &cands[rng.below(cands.len())];
                    assert_eq!(tree.unlink(name.as_bytes()), ST_OK);
                    ram_root.retain(|(n, _)| n != name);
                }
            }
            55..=69 => {
                // FAT 盘建/覆写根文件（先收尾暂存槽）
                if let Some((sn, xid)) = staged_name.take() {
                    assert_eq!(fat.as_mut().unwrap().stage_trunc(sn.as_bytes(), 3, xid, 0), Some((ST_OK, 0)));
                    if !fat_disk.iter().any(|(n, _)| n == &sn) {
                        fat_disk.push((sn, TYPE_FILE));
                    }
                }
                let name = fat_pool[rng.below(3)];
                if !fat_disk.iter().any(|(n, t)| n == name && *t == TYPE_DIR) && fat_disk.len() < 12 {
                    assert_eq!(put_file(fat.as_mut().unwrap(), name.as_bytes(), b"fat"), (ST_OK, 0));
                    if !fat_disk.iter().any(|(n, _)| n == name) {
                        fat_disk.push((name.to_string(), TYPE_FILE));
                    }
                }
            }
            70..=82 => {
                // FAT 暂存槽开一个未落盘根文件（或提交已有暂存）
                if let Some((sn, xid)) = staged_name.take() {
                    assert_eq!(fat.as_mut().unwrap().stage_trunc(sn.as_bytes(), 4, xid, 0), Some((ST_OK, 0)));
                    if !fat_disk.iter().any(|(n, _)| n == &sn) {
                        fat_disk.push((sn, TYPE_FILE));
                    }
                } else {
                    let name = fat_pool[rng.below(fat_pool.len())];
                    if !fat_disk.iter().any(|(n, t)| n == name && *t == TYPE_DIR) && fat_disk.len() < 12 {
                        let (r, xid) = put_chunk(fat.as_mut().unwrap(), name.as_bytes(), 0, b"stag", 0);
                        assert_eq!(r, Ok(()));
                        staged_name = Some((name.to_string(), xid));
                    }
                }
            }
            83..=91 => {
                // FAT 建根目录 OVD0
                let name = "OVD0";
                let occupied = fat_disk.iter().any(|(n, _)| n == name)
                    || staged_name.as_ref().is_some_and(|(n, _)| n == name);
                if !occupied && fat_disk.len() < 12 {
                    assert_eq!(fat.as_mut().unwrap().mkdir(name.as_bytes()), Some(ST_OK));
                    fat_disk.push((name.to_string(), TYPE_DIR));
                }
            }
            _ => {
                // FAT 删一个根文件/空目录（避开暂存中项与基准只读项以外的）
                let cands: Vec<String> = fat_disk
                    .iter()
                    .filter(|(n, _)| {
                        fat_pool.contains(&n.as_str())
                            && staged_name.as_ref().map(|(s, _)| s.as_str()) != Some(n.as_str())
                    })
                    .map(|(n, _)| n.clone())
                    .collect();
                if !cands.is_empty() {
                    let name = &cands[rng.below(cands.len())];
                    assert_eq!(fat.as_mut().unwrap().unlink(name.as_bytes(), 0), Some(ST_OK));
                    fat_disk.retain(|(n, _)| n != name);
                }
            }
        }

        // 重算 FAT 盘面真实目录项顺序（删除后槽复用顺序按盘上槽序，直接读盘面条目序最客观）。
        let mut disk_ordered: Vec<(String, u8)> = Vec::new();
        for e in root_entries(&berry_sys::disk()) {
            if e.attr & 0x08 != 0 {
                continue; // 卷标 / LFN 段不入目录列举
            }
            let mut tmp = [0u8; 12];
            let n = berry_fatfs::fat11_display(&e.name11, &mut tmp).unwrap();
            let name = String::from_utf8(tmp[..n].to_vec()).unwrap();
            let ty = if e.attr & 0x10 != 0 { TYPE_DIR } else { TYPE_FILE };
            disk_ordered.push((name, ty));
        }
        // 三层 overlay 合并：RAM 段 + FAT 盘未被 RAM 影子的 + 暂存名（不在盘且未被 RAM 影子）。
        let mut want: Vec<(String, u8)> = ram_root.clone();
        for (n, t) in &disk_ordered {
            if !ram_root.iter().any(|(rn, _)| rn == n) {
                want.push((n.clone(), *t));
            }
        }
        if let Some((sn, _)) = &staged_name {
            if !disk_ordered.iter().any(|(dn, _)| dn == sn) && !ram_root.iter().any(|(rn, _)| rn == sn) {
                want.push((sn.clone(), TYPE_FILE));
            }
        }

        // 对账 1：STAT 根项数 == 合并长度
        let cnt = root_count(&tree, dispatch::Root::Public(fat.as_ref()));
        assert_eq!(cnt as usize, want.len(), "步{step}：根 STAT 与模型不符");

        // 对账 2：READDIR 根分页全量 == 合并序列（逐项同序同类型），且越尾空页
        let got = root_readdir(&tree, &mut fat);
        assert_eq!(got, want, "步{step}：根 READDIR 与三层模型不符");
        for past in [want.len(), want.len() + 4] {
            let mut rep = [0u8; 256];
            let mut nb = [0u8; DIR_PAGE_MAX];
            let mut tb = [0u8; DIR_PAGE_MAX_CNT];
            let n = dispatch::readdir_reply(&tree, &mut fat, &mut rep, 7, b"", b"", past, &mut nb, &mut tb);
            let p = parse_reply_dir(&rep[..n]).unwrap().unwrap();
            assert!(p.ty.is_empty() && !p.more, "步{step}：根越尾 start={past} 非空");
        }

        // 对账 3：v1 LIST（空格连接）与合并名序完全一致（本例总长远小于 LIST_MAX=200）
        let rep = root_reply(&tree, dispatch::Root::Public(fat.as_ref()), Req::List);
        let names = parse_reply_list(&rep).unwrap().unwrap();
        let want_list = want.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(" ");
        assert_eq!(
            std::str::from_utf8(names).unwrap(),
            want_list,
            "步{step}：v1 LIST 与三层模型不符"
        );
    }
    if let Some((sn, xid)) = staged_name.take() {
        assert_eq!(fat.as_mut().unwrap().stage_trunc(sn.as_bytes(), 4, xid, 0), Some((ST_OK, 0)));
    }
}

/// 删除面 FAT 写失败（目录项已在盘面标删、放链的 FAT 没写成）不得永久漏簇：欠账在写路
/// 恢复后的下一次 FAT 落盘补上——删掉的空间回得来，双 FAT 一致，重挂后盘面无漏簇。
#[test]
fn unlink_whose_fat_write_fails_after_the_entry_is_deleted_does_not_leak_the_chain() {
    let (mut f, _) = mount16();
    let body = vec![0x3Cu8; 3 * 2048];
    assert_eq!(put_file(&mut f, b"VICTIM.BIN", &body), (ST_OK, 0));
    let free_before = free_via_statfs(&mut f);

    // unlink 的写次序：① 根目录扇区（目录项标删 + 回读）② 改动的 FAT 扇区 × 双份。
    // 让第 2 次写（第一份 FAT）失败：目录项已在盘面标删，放链没落盘。
    let (_, w0) = berry_sys::io_counts();
    berry_sys::set_write_fail_at(Some(w0 + 2));
    assert_eq!(f.unlink(b"VICTIM.BIN", 0), Some(ST_BAD));
    berry_sys::set_write_fail_at(None);
    assert!(matches!(f.stat(b"VICTIM.BIN"), FatStat::Noent), "目录项已删");

    // 写路恢复后的下一次 FAT 落盘（这里是别的文件的一次普通提交）须把欠的链补放：
    // VICTIM 的 3 簇回来、OTHER 占 1 簇。
    assert_eq!(put_file(&mut f, b"OTHER.TXT", b"alive"), (ST_OK, 0));
    assert_eq!(free_via_statfs(&mut f), free_before + 2, "放链欠账没补：删掉的空间没回来");
    assert!(fat_mirrors_equal(&berry_sys::disk()));
    let mut f = remount();
    assert_eq!(free_via_statfs(&mut f), free_before + 2, "重挂后空间账不变");
    assert!(matches!(f.stat(b"VICTIM.BIN"), FatStat::Noent));
    let d = berry_sys::disk();
    let (walked, ents) = oracle_walk(&d);
    assert!(oracle_structure(&d, &walked, &ents).is_ok(), "重挂后盘面不该有漏簇");
}

/// 建目录（给父目录接簇）在任意一次写上失败——新目录簇、父目录新簇清零、双 FAT 两个扇区、
/// 父目录项，逐个写点各试一遍：失败那次写到盘上的东西不得残留。FAT 已全写完、目录项那一次
/// 写失败的写点尤其要紧：盘面此刻父目录链多接了一截、两份 FAT 可能还不一致，只重写「下次
/// 改过的」扇区补不到。补账走两条路各验一遍——服务循环醒来补（`settle_owed`），或只动
/// 别的扇区的下一次落盘（删一个大文件）。
#[test]
fn a_failed_mkdir_leaves_nothing_behind_on_disk_after_settling() {
    for settle in [true, false] {
        for fail_at in 1..=14u64 {
            let (f0, _) = mount16();
            let mut fat = Some(f0);
            let mut m: Model = oracle_walk(&berry_sys::disk()).0;
            // 先占掉 500 簇（FAT 扇区 0、1），让后面的簇号落到扇区 1 的后段与扇区 2。
            let filler = vec![0x11u8; 500 * 2048];
            assert_eq!(put_file(fat.as_mut().unwrap(), b"FILLER.BIN", &filler), (ST_OK, 0));
            m.insert(vec!["FILLER.BIN".to_string()], Node::File(filler));
            assert_eq!(fat.as_mut().unwrap().mkdir(b"GROW"), Some(ST_OK));
            m.insert(vec!["GROW".to_string()], Node::Dir);
            // 铺到 61 项：首簇 64 格 = `.` + `..` + 61 项 + 终结标记——再建一项（第 62 项）就要
            // 给父目录接一个清零簇放终结标记（新项落旧簇末格）。
            fill_bulk(&mut fat, &mut m, &["GROW".to_string()], 61);
            let grow = ["GROW".to_string()];
            let grow_len_before = chain(&berry_sys::disk(), dir_first(&berry_sys::disk(), &grow).unwrap()).len();
            assert_eq!(grow_len_before, 1);
            let free_before = m.len();

            let mut f = fat.take().unwrap();
            let (_, w0) = berry_sys::io_counts();
            berry_sys::set_write_fail_at(Some(w0 + fail_at));
            let st = f.mkdir(b"GROW\0X");
            berry_sys::set_write_fail_at(None);
            let (_, w1) = berry_sys::io_counts();
            let tag = format!("补账={} 写点 {fail_at}", if settle { "醒来补" } else { "下次落盘" });
            if st == Some(ST_OK) {
                // 这个写点在整次建目录之后：没碰到失败，属性平凡成立。
                assert!(fail_at > w1 - w0, "{tag}：写点没碰到却回 {st:?}");
                continue;
            }
            assert_eq!(st, Some(ST_BAD), "{tag}");

            if settle {
                let _ = f.settle_owed();
                assert!(!f.settle_owed(), "{tag}：补完没有欠账");
            } else {
                // 只动别的扇区的一次 FAT 落盘：删 FILLER（扇区 0、1）。
                assert_eq!(f.unlink(b"FILLER.BIN", 0), Some(ST_OK));
            }
            let d = berry_sys::disk();
            assert!(fat_mirrors_equal(&d), "{tag}：失败后两份 FAT 永久分叉");
            let (walked, ents) = oracle_walk(&d);
            // GROW 目录在盘面仍是 1 簇 61 项；X 没建成。
            assert_eq!(chain(&d, ents[&grow.to_vec()].first).len(), grow_len_before, "{tag}：父目录链残留了失败那次接的簇");
            assert!(!walked.contains_key(&vec!["GROW".to_string(), "X".to_string()]), "{tag}");
            if settle {
                assert_eq!(walked.len(), free_before, "{tag}：盘上多了或少了项");
            }
            // 重挂后：盘面结构自洽（没有没人引用的已占簇）。
            let _ = remount();
            let d = berry_sys::disk();
            let (walked, ents) = oracle_walk(&d);
            assert!(oracle_structure(&d, &walked, &ents).is_ok(), "{tag}：重挂后盘面有漏簇");
        }
    }
}

/// `settle_owed`：写路恢复后不需要别的盘活动也能把欠账补上（服务循环每次醒来调一次）；
/// 盘仍写不动时补不成、欠账留着；补完再调没有欠账。删除的两个 FAT 写点各试一遍：
/// 第 2 次写（第一份 FAT）失败时盘上两份都还是旧的（空间还没回来）；第 3 次写（第二份
/// FAT）失败时第一份已放链、第二份没有——两份分叉，STATFS 按第一份报数但盘面并不一致。
#[test]
fn settle_owed_repairs_without_any_other_disk_activity() {
    for fail_at in [2u64, 3] {
        let (mut f, _) = mount16();
        let body = vec![0x3Cu8; 3 * 2048];
        assert_eq!(put_file(&mut f, b"VICTIM.BIN", &body), (ST_OK, 0));
        let free_before = free_via_statfs(&mut f);
        assert!(!f.settle_owed(), "没有欠账");
        // 第 3 次写失败：第一份 FAT 已放链，STATFS 随之多报 3 簇；第 2 次写失败：两份都没放。
        let freed_on_first_mirror = fail_at == 3;
        let free_mid = free_before + if freed_on_first_mirror { 3 } else { 0 };

        let (_, w0) = berry_sys::io_counts();
        berry_sys::set_write_fail_at(Some(w0 + fail_at));
        assert_eq!(f.unlink(b"VICTIM.BIN", 0), Some(ST_BAD));
        berry_sys::set_write_fail_at(None);
        assert!(matches!(f.stat(b"VICTIM.BIN"), FatStat::Noent), "目录项已删");
        assert_eq!(free_via_statfs(&mut f), free_mid, "写点 {fail_at}：欠账未补时的空闲数");
        assert_eq!(fat_mirrors_equal(&berry_sys::disk()), !freed_on_first_mirror, "写点 {fail_at}：第二份没写成，两份分叉");

        // 盘还写不动：补不成，欠账留着。
        let (_, w1) = berry_sys::io_counts();
        berry_sys::set_write_fail_at(Some(w1 + 1));
        assert!(!f.settle_owed(), "写点 {fail_at}：盘不可写时补不成");
        berry_sys::set_write_fail_at(None);
        assert_eq!(free_via_statfs(&mut f), free_mid, "写点 {fail_at}");
        assert_eq!(fat_mirrors_equal(&berry_sys::disk()), !freed_on_first_mirror, "写点 {fail_at}");

        // 写路好了：一次补齐（欠的链放掉、没写完整的扇区重写）；再调没有欠账。
        assert!(f.settle_owed(), "写点 {fail_at}");
        assert!(!f.settle_owed(), "写点 {fail_at}：补完没有欠账");
        assert_eq!(free_via_statfs(&mut f), free_before + 3, "写点 {fail_at}");
        assert!(fat_mirrors_equal(&berry_sys::disk()), "写点 {fail_at}");
        let d = berry_sys::disk();
        let (walked, ents) = oracle_walk(&d);
        assert!(oracle_structure(&d, &walked, &ents).is_ok(), "写点 {fail_at}");
        // 重挂后账不变。
        let mut f = remount();
        assert_eq!(free_via_statfs(&mut f), free_before + 3, "写点 {fail_at}：重挂后");
    }
}

/// 覆写提交在任意一次写上中断（数据扇区 → 双 FAT → 目录项，逐个写点各试一遍）：内存态不变，
/// 补一次欠账后盘面必须回到**旧的完整状态**。尤其是「FAT 已全写完、目录项那一次写失败」的
/// 写点：盘面此刻是撕裂的（旧链已放、新链已占、目录项还指旧首簇），不回写的话此刻重挂，
/// 旧文件被钉成只剩首簇（数据丢失）。之后重试提交须成功落到新内容。
#[test]
fn a_commit_interrupted_at_any_write_leaves_the_old_file_intact_after_settling() {
    for fail_at in 1..=30u64 {
        let (mut f, _) = mount16();
        let old = pattern(4 * 2048);
        let mut new = pattern(4 * 2048);
        for b in new.iter_mut() {
            *b = b.wrapping_add(0x5A);
        }
        assert_eq!(put_file(&mut f, b"TARGET.BIN", &old), (ST_OK, 0));
        let model_old: Model = oracle_walk(&berry_sys::disk()).0;
        let (_, w0) = berry_sys::io_counts();
        berry_sys::set_write_fail_at(Some(w0 + fail_at));
        let (st, _) = put_file(&mut f, b"TARGET.BIN", &new);
        berry_sys::set_write_fail_at(None);
        let tag = format!("写点 {fail_at}");
        if st == ST_OK {
            assert_eq!(get_all(&mut f, b"TARGET.BIN").as_deref(), Some(new.as_slice()), "{tag}");
            continue;
        }
        assert_eq!(st, ST_BAD, "{tag}");

        // 补欠账（服务循环下一次醒来就会做的事）。
        let _ = f.settle_owed();
        let d = berry_sys::disk();
        assert!(fat_mirrors_equal(&d), "{tag}：补欠账后两份 FAT 须一致");
        let (walked, ents) = oracle_walk(&d);
        assert!(walked == model_old, "{tag}：补欠账后盘面须回到旧的完整状态");
        assert!(oracle_structure(&d, &model_old, &ents).is_ok(), "{tag}：补欠账后盘面有漏簇");

        // 重挂：旧文件完好无损（没有被钉成只剩首簇）。
        let mut f = remount();
        assert_eq!(
            get_all(&mut f, b"TARGET.BIN").as_deref(),
            Some(old.as_slice()),
            "{tag}：重挂后旧文件被截短或损坏"
        );
        // 重试提交：成功，新内容落盘。
        assert_eq!(put_file(&mut f, b"TARGET.BIN", &new), (ST_OK, 0), "{tag}");
        assert_eq!(get_all(&mut f, b"TARGET.BIN").as_deref(), Some(new.as_slice()), "{tag}");
    }
}

/// 随机写故障 / 读故障 × 补欠账 × 客户端重试，对模型：每步随机挑一个写文件 / 建目录 /
/// 删除操作，随机放一次 `ST_BAD`（操作用不到那么多——没碰到就是正常落盘）：写故障落在前
/// 40 次扇区写里；读故障的读点一半在前 30 次读里均匀抽，一半抽在目录项落盘前后的那几次读
/// 上（读故障里要紧的正是「写出去之后回读」那一次，均匀抽太稀）；目标是根目录项时整个
/// 操作只有 1–6 次读，读点抽在前 6 次里。新建项三成落在根目录里（根目录区只有 16 格，
/// 剩不到 2 格就不往根里建），其余落在子目录 SUB 里——目录项欠账的两条补账路（根目录槽按
/// 镜像重写整扇区 / 子目录槽写回旧项）都进随机。
/// 一次失败之后盘面可能残留半截状态；补欠账（`settle_owed`——服务循环每次醒来做，动盘的
/// 操作自己做之前也做）必须把它补回与内存一致。逐步对账：
/// - 写文件被中断：补欠账后盘面 == 操作前的模型（旧内容完好）；写者带着原事务号重试落盘
///   须成功，盘面 == 新模型；
/// - 建目录被中断：零影响；
/// - 删除被中断：目标还在不在要等补过欠账再问服务端（子目录没有内存镜像，没补之前 STAT 读到
///   的是盘面上那次「写出去却没核上」的删除痕迹）——目录项被补回来了目标就还在，目录项在
///   内存里已删（放链的 FAT 写没写成）目标就是没了、空间回来；
/// - 建目录 / 删除被中断后有三成概率把补欠账拖到下一步操作之后：下一步落在盘面残留之上
///   （不注入故障；先读一个别的文件把单簇缓存顶走——缓存里留着的是中断之前的旧内容，会把
///   残留遮住）——写一个新文件 / 在 SUB 里建一个新目录，须由这一次操作自己先补欠账再落，
///   做完对账照样全等；若被拖后的是建目录，还可以删那个只在残留里的幻影名，服务端须回
///   「没有」（不许在残留上把一个从未建成的目录「删成功」）；若被拖后的是删除，客户端可以
///   照原样再删一次（回成功或「没有」，之后补欠账不得把已删的项「补」回盘上）；
/// - 每步盘面走查 == 模型、结构自洽、两份 FAT 一致、STATFS == 盘面真值；读面 == 模型；
///   每隔一段重挂一次再对账。
#[test]
fn random_interrupted_writes_settle_and_retry_keep_the_disk_equal_to_the_model() {
    use berry_sys::Handle;

    /// 一个写者：自带的进程句柄与手里攥着的事务号（失败后留着重试）。
    struct W {
        proc: Handle,
        held: u32,
    }

    fn dup(p: Handle) -> Handle {
        if p == 0 {
            return 0;
        }
        let mut out = 0;
        assert_eq!(berry_sys::berry_handle_duplicate(p, berry_sys::RIGHT_TRANSFER, &mut out), 0);
        out
    }

    /// 分片 PUT（每片 ≤CHUNK）+ 尾随 TRUNC：回终状态码；失败时 `held` 留着。
    fn w_commit(f: &mut fat::Fat, w: &mut W, path: &[u8], data: &[u8]) -> u8 {
        let mut off = 0usize;
        while off < data.len() {
            let end = (off + CHUNK).min(data.len());
            match f.stage_put(path, off as u32, &data[off..end], w.held, dup(w.proc)) {
                Some((StageRes::Staged, now)) => w.held = now,
                Some((StageRes::Deny(st), now)) => {
                    w.held = now;
                    return st;
                }
                None => return 0xEE,
            }
            off = end;
        }
        match f.stage_trunc(path, data.len() as u32, w.held, dup(w.proc)) {
            Some((st, now)) => {
                w.held = now;
                st
            }
            None => 0xEE,
        }
    }

    /// SUB 在盘面上的活动项（簇号/格号:名）——失败时随断言消息打出来。
    fn sub_raw_listing() -> String {
        let d = berry_sys::disk();
        let g = geo(&d);
        let mut out = Vec::new();
        if let Some(f) = dir_first(&d, &["SUB".to_string()]) {
            for (k, c) in chain(&d, f).iter().enumerate() {
                let at = g.data_off + (*c as usize - 2) * g.clus_bytes;
                for i in 0..g.clus_bytes / 32 {
                    let e = &d[at + 32 * i..at + 32 * i + 32];
                    if e[0] != 0 && e[0] != 0xE5 {
                        out.push(format!("c{k}s{i}:{}", String::from_utf8_lossy(&e[..11]).trim_end()));
                    }
                }
            }
        }
        out.join(" ")
    }

    /// 根目录区还剩几格（按规范读盘：删除标记算空，自终结标记起都是空的）——决定这一步敢
    /// 不敢往根里建新项（根满了建新项回 ST_FULL，不是这条浸泡要测的东西）。
    fn root_free_slots() -> usize {
        let d = berry_sys::disk();
        let g = geo(&d);
        let first = |c: u8| (0..g.root_entries).find(|&i| d[g.root_off + 32 * i] == c);
        let end = first(0).unwrap_or(g.root_entries); // 自终结标记起都是空的
        (0..end).filter(|&i| d[g.root_off + 32 * i] == 0xE5).count() + (g.root_entries - end)
    }

    /// 根目录区在盘面上的活动项（格号:名）——失败时随断言消息打出来。
    fn root_raw_listing() -> String {
        let d = berry_sys::disk();
        let g = geo(&d);
        (0..g.root_entries)
            .filter(|&i| d[g.root_off + 32 * i] != 0 && d[g.root_off + 32 * i] != 0xE5)
            .map(|i| format!("r{i}:{}", String::from_utf8_lossy(&d[g.root_off + 32 * i..g.root_off + 32 * i + 11]).trim_end()))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// 服务循环醒来补欠账；等到现在的删除在这之后按服务端的读面定（目标不在了才算删掉）。
    fn settle_and_resolve(
        fat: &mut Option<fat::Fat>,
        unsettled: &mut Vec<(Vec<String>, Vec<u8>)>,
        m: &mut Model,
        heals: &mut usize,
    ) {
        if fat.as_mut().unwrap().settle_owed() {
            *heals += 1;
        }
        for (p, w) in unsettled.drain(..) {
            if !matches!(fat.as_mut().unwrap().stat(&w), FatStat::Ok(..)) {
                m.remove(&p);
            }
        }
    }

    /// 把单簇缓存顶离 SUB 的目录簇：读一个既有文件（查找走完之后缓存里是它的数据簇），没有
    /// 就读一个子目录的目录簇。缓存里留着的是中断之前的旧内容，会把盘面残留遮住——落在残留
    /// 之上的一步要真的从盘上读到残留。被中断的删除的目标不挑（它们在盘上还在不在没定）。
    fn evict_dir_cache(
        fat: &mut Option<fat::Fat>,
        m: &Model,
        unsettled: &[(Vec<String>, Vec<u8>)],
    ) {
        let f = fat.as_mut().unwrap();
        let settled = |p: &Vec<String>| unsettled.iter().all(|(q, _)| q != p);
        let file = m
            .iter()
            .find(|(p, n)| matches!(n, Node::File(d) if !d.is_empty()) && settled(p))
            .map(|(p, _)| p.clone());
        if let Some(p) = file {
            if get_all(f, &wire_of(&p)).is_some() {
                return;
            }
        }
        let dir = m
            .iter()
            .find(|(p, n)| p.len() == 2 && **n == Node::Dir && settled(p))
            .map(|(p, _)| p.clone());
        if let Some(p) = dir {
            let mut names = [0u8; DIR_PAGE_MAX];
            let mut ty = [0u8; DIR_PAGE_MAX_CNT];
            let mut page = DirPage::new(&mut names, &mut ty);
            let _ = f.readdir_page(&wire_of(&p), &mut page, 0); // 结果不看：只求把缓存顶走
        }
    }

    let mut interrupted = 0usize;
    let mut heals = 0usize;

    for seed in 1..=6u64 {
        let mut rng = Rng(seed.wrapping_mul(0x94D0_49BB_1331_11EB) ^ 0xFA17_C0DE);
        let (f0, _) = mount16();
        let mut fat = Some(f0);
        let mut m: Model = oracle_walk(&berry_sys::disk()).0;
        assert_eq!(fat.as_mut().unwrap().mkdir(b"SUB"), Some(ST_OK));
        m.insert(vec!["SUB".to_string()], Node::Dir);
        let mut w = W { proc: berry_sys::spawn_process(false), held: 0u32 };
        let mut serial = 0u32;
        // 被中断的删除：目标还在不在要等补过欠账再问。
        let mut unsettled_unlinks: Vec<(Vec<String>, Vec<u8>)> = Vec::new();
        // 最近几步的轨迹（失败时随断言消息打出来）。
        let mut trace: Vec<String> = Vec::new();
        // 上一步被中断之后补欠账被拖后了：这一步落在盘面残留之上。Some((被拖后那一步的
        // 种类, 那一步的目标))。
        let mut deferred: Option<(usize, Vec<String>)> = None;

        for step in 0..220usize {
            let here = format!("种子 {seed} 第 {step} 步");
            let residue = deferred.take();
            let files = files_of(&m);
            // SUB 自己不删（它是子目录里新项的父目录）：可删的空目录是根目录里的（SUB 除外）
            // 与 SUB 的子目录。
            let empty_dirs: Vec<Vec<String>> = m
                .iter()
                .filter(|(p, n)| {
                    (p.len() == 2 || (p.len() == 1 && p[0] != "SUB"))
                        && **n == Node::Dir
                        && children_of(&m, p).is_empty()
                })
                .map(|(p, _)| p.clone())
                .collect();
            serial += 1;
            // 落在残留之上的一步（不注入故障，结果确定）：写一个新文件 / 在 SUB 里建一个新
            // 目录——不管被拖后的删除目标还在不在都合法；若被拖后的是建目录，还可以删那个
            // 只在残留里的幻影名——补欠账把它抹掉之后服务端须回「没有」。
            let (kind, path, is_put) = match &residue {
                // 被拖后的是删除：三成概率客户端照原样再删一次（它手里只有一次失败）。
                Some((2..=3, target)) if rng.below(3) == 0 => (4, target.clone(), false),
                Some((1, phantom)) if rng.below(3) == 0 => (2, phantom.clone(), false),
                Some(_) if rng.below(2) == 0 => {
                    (1, vec!["SUB".to_string(), format!("D{serial:03}")], false)
                }
                Some(_) => (0, vec!["SUB".to_string(), format!("F{serial:03}.BIN")], true),
                None => {
                    // 0 = 写文件（新名或覆写已有）, 1 = 建目录, 2 = 删除文件, 3 = 删空目录。
                    // 新建项三成落在根目录里；根目录区剩不到 2 格就不往根里建。
                    let kind = rng.below(4);
                    let at_root = rng.below(3) == 0 && root_free_slots() >= 2;
                    match kind {
                        0 => {
                            let overwrite = !files.is_empty() && rng.below(2) == 0;
                            let p = if overwrite {
                                files[rng.below(files.len())].clone()
                            } else if at_root {
                                vec![format!("F{serial:03}.BIN")]
                            } else {
                                vec!["SUB".to_string(), format!("F{serial:03}.BIN")]
                            };
                            (kind, p, true)
                        }
                        1 => {
                            let p = if at_root {
                                vec![format!("D{serial:03}")]
                            } else {
                                // SUB 会随项数长簇（接簇路径也进随机）。
                                vec!["SUB".to_string(), format!("D{serial:03}")]
                            };
                            (kind, p, false)
                        }
                        2 => {
                            if files.is_empty() {
                                continue;
                            }
                            (kind, files[rng.below(files.len())].clone(), false)
                        }
                        _ => {
                            if empty_dirs.is_empty() {
                                // 没有空目录可删：建一个（正常落盘），下一步再删。
                                let p = vec!["SUB".to_string(), format!("D{serial:03}")];
                                assert_eq!(fat.as_mut().unwrap().mkdir(&wire_of(&p)), Some(ST_OK), "{here}");
                                m.insert(p, Node::Dir);
                                continue;
                            }
                            (kind, empty_dirs[rng.below(empty_dirs.len())].clone(), false)
                        }
                    }
                }
            };
            let wire = wire_of(&path);
            if residue.is_some() {
                evict_dir_cache(&mut fat, &m, &unsettled_unlinks);
            }
            let data: Vec<u8> = {
                let clusters = 1 + rng.below(5) as usize;
                let mut v = pattern(clusters * 2048 - rng.below(600) as usize);
                for (i, b) in v.iter_mut().enumerate() {
                    *b = b.wrapping_add((i % 251) as u8);
                }
                v
            };

            // 一半写故障（前 40 次写里）；读故障的读点一半在前 30 次读里均匀抽（什么阶段都可能
            // 撞上），一半抽在「目录项落盘前后」那几次读上——改项前读 / 回读：删文件是第 6 次，
            // 建目录、删目录、写文件落盘是第 9–10 次（数来自各条定向测试的读点表）。落在残留
            // 之上的一步不注入。
            let (r0, w0) = berry_sys::io_counts();
            let read_fault = residue.is_none() && rng.below(2) == 0;
            let fault_kind = if residue.is_some() {
                2
            } else if read_fault {
                1
            } else {
                0
            };
            let fail_at = match fault_kind {
                1 => {
                    let k = if path.len() == 1 {
                        1 + rng.below(6) // 根目录项走内存镜像、不读目录簇：整个操作只有 1–6 次读
                    } else if rng.below(2) == 0 {
                        1 + rng.below(30)
                    } else {
                        [6usize, 9, 10][rng.below(3)]
                    };
                    let at = r0 + k as u64;
                    berry_sys::set_read_fail_at(Some(at));
                    at
                }
                2 => 0,
                _ => {
                    let at = w0 + 1 + rng.below(40) as u64;
                    berry_sys::set_write_fail_at(Some(at));
                    at
                }
            };
            let mut st = match (kind, is_put) {
                (_, true) => w_commit(fat.as_mut().unwrap(), &mut w, &wire, &data),
                (1, _) => fat.as_mut().unwrap().mkdir(&wire).unwrap_or(0xEE),
                _ => fat.as_mut().unwrap().unlink(&wire, 0).unwrap_or(0xEE),
            };
            berry_sys::set_write_fail_at(None);
            berry_sys::set_read_fail_at(None);

            let failed = st == ST_BAD;
            if failed {
                interrupted += 1;
            }
            trace.push(if fault_kind == 2 {
                format!(
                    "步{step}: kind={kind} 落在残留之上 {} → {st}",
                    String::from_utf8_lossy(&wire).replace('\0', "/")
                )
            } else {
                format!(
                    "步{step}: kind={kind} {} 故障点+{} {} → {st}",
                    if read_fault { "读" } else { "写" },
                    if read_fault { fail_at - r0 } else { fail_at - w0 },
                    String::from_utf8_lossy(&wire).replace('\0', "/")
                )
            });
            if trace.len() > 16 {
                trace.remove(0);
            }

            if is_put {
                if failed {
                    // 补欠账后盘面精确回到操作前：旧内容（或「还没有这个文件」）完好。
                    settle_and_resolve(&mut fat, &mut unsettled_unlinks, &mut m, &mut heals);
                    let mut report = Vec::new();
                    check_disk(&mut fat, &m, &mut report, &here);
                    assert!(
                        report.is_empty(),
                        "{here}：写文件被中断、补欠账后盘面须回到操作前——{}\n{}",
                        report.join("；"),
                        trace.join("\n")
                    );
                    // 写者带着原事务号重试落盘。
                    st = w_commit(fat.as_mut().unwrap(), &mut w, &wire, &data);
                    assert_eq!(st, ST_OK, "{here}：重试落盘须成功\n{}", trace.join("\n"));
                }
                assert!(st == ST_OK, "{here}：写文件回 {st}\n{}", trace.join("\n"));
                m.insert(path.clone(), Node::File(data));
            } else if kind == 1 {
                assert!(
                    st == ST_OK || (residue.is_none() && st == ST_BAD),
                    "{here}：建目录回 {st}\n{}",
                    trace.join("\n")
                );
                if st == ST_OK {
                    m.insert(path.clone(), Node::Dir);
                }
            } else if kind == 4 {
                // 被拖后的删除照原样重试：这一次操作先把欠账补上——目标被补回来了就删掉（成功），
                // 本就已删掉则回「没有」。两种都算目标没了。
                assert!(
                    st == ST_OK || st == ST_NOENT,
                    "{here}：重试删除回 {st}\n{}\nSUB 盘面活动项：{}",
                    trace.join("\n"),
                    sub_raw_listing()
                );
                m.remove(&path);
            } else if let Some((1, _)) = &residue {
                // 删只在残留里的幻影名：操作自己先补欠账之后，服务端看到的就是「没有」。
                assert_eq!(st, ST_NOENT, "{here}：删幻影名须回没有\n{}", trace.join("\n"));
            } else {
                // （每一次操作自己先补欠账——残留不会漏进操作里，回「没有」不算合法结果；
                // 判空的走查读不出来回 ST_BAD，不回「不空」。）
                assert!(
                    st == ST_OK || st == ST_BAD,
                    "{here}：删除回 {st}\n{}\nSUB 盘面活动项：{}\n根目录盘面活动项：{}",
                    trace.join("\n"),
                    sub_raw_listing(),
                    root_raw_listing()
                );
                if st == ST_OK {
                    m.remove(&path); // 成功 = 目标没了
                } else {
                    unsettled_unlinks.push((path.clone(), wire.clone()));
                }
            }

            // 建目录 / 删除被中断：三成概率把补欠账拖到下一步操作之后——那一步落在盘面残留
            // 之上，须由它自己先补欠账再落。拖后的这一步不对账（补欠账之前盘面与内存本就不一致）。
            if !is_put && failed && rng.below(10) < 3 {
                deferred = Some((kind, path.clone()));
                trace.push("  → 这一步不补欠账，拖到下一步".to_string());
                continue;
            }

            // 每步全面对账（服务循环下一次醒来就会补欠账）。
            settle_and_resolve(&mut fat, &mut unsettled_unlinks, &mut m, &mut heals);
            let mut report = Vec::new();
            check_views(&mut fat, &m, &mut report, &here);
            check_disk(&mut fat, &m, &mut report, &here);
            assert!(
                report.is_empty(),
                "{here}\n最近：kind={kind} is_put={is_put} path={path:?} st={st}\n{}\n{}\nSUB 盘面活动项：{}\n根目录盘面活动项：{}",
                report.join("；"),
                trace.join("\n"),
                sub_raw_listing(),
                root_raw_listing()
            );

            // 每隔一段重挂一次：重挂后读面与盘面照旧等于模型。
            if step % 23 == 22 {
                fat = Some(remount());
                // 重挂会重置假内核的句柄表：写者的进程句柄重新造，手里的事务号归零（槽已空）。
                w = W { proc: berry_sys::spawn_process(false), held: 0 };
                let mut report = Vec::new();
                check_views(&mut fat, &m, &mut report, &format!("{here}（重挂后）"));
                check_disk(&mut fat, &m, &mut report, &format!("{here}（重挂后）"));
                assert!(report.is_empty(), "{here}（重挂后）：{}", report.join("；"));
            }
        }
        let _ = berry_sys::berry_handle_close(w.proc);
    }
    // 样本量的下限：中断够多、补欠账够多（读写故障各半之后，读故障有相当一部分落在任何写
    // 之前、不留欠账——补欠账的样本比只注入写故障时少）。`--no-capture` 跑时打出实数。
    eprintln!("soak: interrupted={interrupted} heals={heals}");
    assert!(
        interrupted >= 80 && heals >= 40,
        "样本里要有足量被中断的操作（≥ 80）与补欠账（≥ 40）：中断 {interrupted}、补欠账 {heals}"
    );
}

/// 读故障版：覆写提交在任意一次**读**上中断（根目录文件与子目录文件各一遍，逐个读点试）。
/// 要紧的是最后一个读点——目录项已写出去、回读失败：盘面上是旧项还是新项不可知，而内存
/// 认旧项。补一次欠账后盘面必须同样回到旧的完整状态（目录项也回滚）；否则此刻重挂，旧文件
/// 的目录项指着一条已被回滚成空闲的新链，被钉成「新内容的首簇」。之后重试提交须成功。
#[test]
fn a_commit_interrupted_at_any_read_leaves_the_old_file_intact_after_settling() {
    for wire in [&b"TARGET.BIN"[..], &b"SUB\0TARGET.BIN"[..]] {
        for fail_at in 1..=30u64 {
            let (mut f, _) = mount16();
            if wire.len() > b"TARGET.BIN".len() {
                assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
            }
            let old = pattern(4 * 2048);
            let mut new = pattern(4 * 2048);
            for b in new.iter_mut() {
                *b = b.wrapping_add(0x5A);
            }
            assert_eq!(put_file(&mut f, wire, &old), (ST_OK, 0));
            let model_old: Model = oracle_walk(&berry_sys::disk()).0;

            let (r0, _) = berry_sys::io_counts();
            berry_sys::set_read_fail_at(Some(r0 + fail_at));
            let (st, _) = put_file(&mut f, wire, &new);
            berry_sys::set_read_fail_at(None);
            let tag = format!("{} 读点 {fail_at}", String::from_utf8_lossy(wire).replace('\0', "/"));
            if st == ST_OK {
                continue; // 这个读点在整次提交之后：没碰到失败
            }
            assert_eq!(st, ST_BAD, "{tag}");

            let _ = f.settle_owed();
            let d = berry_sys::disk();
            assert!(fat_mirrors_equal(&d), "{tag}：补欠账后两份 FAT 须一致");
            let (walked, ents) = oracle_walk(&d);
            assert!(walked == model_old, "{tag}：补欠账后盘面须回到旧的完整状态（目录项也在内）");
            assert!(oracle_structure(&d, &model_old, &ents).is_ok(), "{tag}：补欠账后盘面有漏簇");

            let mut f = remount();
            assert_eq!(get_all(&mut f, wire).as_deref(), Some(old.as_slice()), "{tag}：重挂后旧文件被截短或损坏");
            assert_eq!(put_file(&mut f, wire, &new), (ST_OK, 0), "{tag}：重试提交");
            assert_eq!(get_all(&mut f, wire).as_deref(), Some(new.as_slice()), "{tag}");
        }
    }
}

/// 删除在任意一次**读**上中断（逐个读点试）：目录项没写成或者「写出去但回读失败」时，
/// 内存仍认这个文件——客户端拿到的是失败，文件就该还在。补一次欠账后盘面须与内存一致
/// （文件在、内容完好、结构自洽），重挂后也一致。
#[test]
fn an_unlink_interrupted_at_any_read_keeps_the_file_after_settling() {
    for wire in [&b"TARGET.BIN"[..], &b"SUB\0TARGET.BIN"[..]] {
        for fail_at in 1..=30u64 {
            let (mut f, _) = mount16();
            if wire.len() > b"TARGET.BIN".len() {
                assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
            }
            let body = pattern(3 * 2048);
            assert_eq!(put_file(&mut f, wire, &body), (ST_OK, 0));
            let mut m: Model = oracle_walk(&berry_sys::disk()).0;
            let path: Vec<String> = String::from_utf8_lossy(wire).split('\0').map(|s| s.to_string()).collect();

            let (r0, _) = berry_sys::io_counts();
            berry_sys::set_read_fail_at(Some(r0 + fail_at));
            let st = f.unlink(wire, 0);
            berry_sys::set_read_fail_at(None);
            let tag = format!("{} 读点 {fail_at}", String::from_utf8_lossy(wire).replace('\0', "/"));
            let present = matches!(f.stat(wire), FatStat::Ok(TYPE_FILE, _));
            assert_eq!(st, Some(if present { ST_BAD } else { ST_OK }), "{tag}");
            if !present {
                m.remove(&path);
            }

            let _ = f.settle_owed();
            let mut fat = Some(f);
            let mut report = Vec::new();
            check_views(&mut fat, &m, &mut report, &tag);
            check_disk(&mut fat, &m, &mut report, &tag);
            assert!(report.is_empty(), "{tag}：补欠账后盘面须与内存一致——{}", report.join("；"));

            let mut fat = Some(remount());
            let mut report = Vec::new();
            check_views(&mut fat, &m, &mut report, &format!("{tag}（重挂后）"));
            check_disk(&mut fat, &m, &mut report, &format!("{tag}（重挂后）"));
            assert!(report.is_empty(), "{tag}（重挂后）：{}", report.join("；"));
        }
    }
}

/// 残留之上不许落新的写：一次删除在「目录项写出去、回读失败」上中断之后、欠账还没补上
/// （服务循环的补欠账也可能因盘仍不可写而失败），盘面上那一格已是删除标记、而那条簇链还占着。
/// 这时再来一个写——往同一个目录里建新文件——不得把那一格当成空槽占用：占用了，被删一半的
/// 目录就永远没人记得（目录簇泄漏），客户端拿到的「删除失败」也成了谎话。任何动盘的操作
/// 都要先补欠账；补不成（盘还写不动）就拒这一次，不动盘、不吞调用者的事务号。
#[test]
fn no_new_write_lands_on_unsettled_residue() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
    // D 是 SUB 的第一项（紧挨 `.` / `..`）：目录里第一个「空槽」就是它这一格。
    assert_eq!(f.mkdir(b"SUB\0D"), Some(ST_OK));
    let d = vec!["SUB".to_string(), "D".to_string()];
    let d_clus = dir_first(&berry_sys::disk(), &d).unwrap();
    let free_before = free_via_statfs(&mut f);

    // 让单簇缓存离开 SUB 的目录簇（走查别的目录），好让删除走盘读到目录。
    assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
    assert!(matches!(f.stat(b"ELSE"), FatStat::Ok(..)));
    // unlink 的读：SUB 目录簇 4 次 + D 自己的簇 4 次 + 改项前读 1 次 + 回读 1 次——回读那一次失败。
    let (r0, _) = berry_sys::io_counts();
    berry_sys::set_read_fail_at(Some(r0 + 10));
    assert_eq!(f.unlink(&wire_of(&d), 0), Some(ST_BAD));
    berry_sys::set_read_fail_at(None);
    assert_eq!(berry_sys::io_counts().0 - r0, 10, "读点对上了（回读那一次）");

    // 盘还写不动（每一次操作开头「先补欠账」的那次写都失败）：补不成。这时写者续写 / 落盘 /
    // 建目录 / 删除都得被拒，盘面一字节不动，写者手里的事务号原样保留。
    // 假内核的写故障是一次性的，所以每个操作之前重新武装「下一次写失败」。
    let before = berry_sys::disk();
    let mut fat_opt = Some(f);
    // (状态码, 这次写之后写者攥着的事务号)
    let mut got: Vec<(u8, u32)> = Vec::new();
    let mut still_failing = |op: &mut dyn FnMut(&mut fat::Fat)| {
        let (_, w) = berry_sys::io_counts();
        berry_sys::set_write_fail_at(Some(w + 1));
        op(fat_opt.as_mut().unwrap());
        berry_sys::set_write_fail_at(None);
    };
    still_failing(&mut |f| {
        let (r, now) = put_chunk(f, b"SUB\0NEW.BIN", 0, b"must not land", 77);
        got.push((r.err().unwrap_or(ST_OK), now));
    });
    still_failing(&mut |f| {
        let (r, now) = put_chunk(f, b"SUB\0NEW.BIN", 5, b"tail", 77);
        got.push((r.err().unwrap_or(ST_OK), now));
    });
    still_failing(&mut |f| {
        let (st, now) = f.stage_trunc(b"SUB\0NEW.BIN", 0, 77, 0).unwrap_or((0xEE, 77));
        got.push((st, now));
    });
    still_failing(&mut |f| got.push((f.mkdir(b"SUB\0E").unwrap_or(0xEE), 0)));
    still_failing(&mut |f| got.push((f.unlink(b"ELSE", 0).unwrap_or(0xEE), 0)));
    assert_eq!(
        got,
        vec![(ST_BAD, 77), (ST_BAD, 77), (ST_BAD, 77), (ST_BAD, 0), (ST_BAD, 0)],
        "补不成欠账：续写 / 落盘被拒且事务号不吞，建目录 / 删除回 ST_BAD"
    );
    assert_eq!(berry_sys::disk(), before, "被拒的写不动盘");
    let mut f = fat_opt.take().unwrap();

    // 盘恢复了：同一个写自己先把欠账补上，再落——D 回来、它的簇仍归它，新文件也在。
    assert_eq!(put_file(&mut f, b"SUB\0NEW.BIN", b"landed"), (ST_OK, 0));
    assert!(matches!(f.stat(&wire_of(&d)), FatStat::Ok(TYPE_DIR, 0)), "D 还在");
    let names = readdir_all(&mut f, b"SUB");
    assert!(names.iter().any(|n| n == "D") && names.iter().any(|n| n == "NEW.BIN"), "{names:?}");
    let disk = berry_sys::disk();
    assert_eq!(dir_first(&disk, &d), Some(d_clus), "D 的目录簇没被别人占走");
    // NEW.BIN 占的是 D 后面那一格，不是 D 的。
    let (walked, ents) = oracle_walk(&disk);
    assert!(oracle_structure(&disk, &walked, &ents).is_ok(), "没有漏簇");
    assert_eq!(free_via_statfs(&mut f), free_before - 2, "基准之后只多了 ELSE 与 NEW.BIN 各一簇；D 的簇还是 D 的");
    assert!(fat_mirrors_equal(&disk));
}

/// 闲置落盘也不落在残留之上。服务循环是「补欠账 → 到点就闲置落盘」背靠背调的：上一步删除
/// 在「目录项写出去、回读失败」上中断，紧接着这一次补欠账又撞上一次读失败（欠账还在），
/// 同一圈里的闲置落盘就带着残留进来。
/// - 盘还写不动（补欠账的那次写失败）：这一圈不落盘，盘面一字节不动，槽原样留着；
/// - 盘好了：落盘自己先把欠账补上再落——D 回来、新文件落在 D 后面那一格，盘面与读面等于
///   模型（模型按已知操作手写，不从盘面推）。
#[test]
fn an_idle_flush_settles_the_residue_before_landing() {
    let (mut f, _) = mount16();
    let t0 = berry_sys::now_ns();
    let mut m: Model = oracle_walk(&berry_sys::disk()).0; // 基准盘（还没动过）
    assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
    assert_eq!(f.mkdir(b"SUB\0D"), Some(ST_OK));
    m.insert(vec!["SUB".to_string()], Node::Dir);
    m.insert(vec!["SUB".to_string(), "D".to_string()], Node::Dir);
    let d = vec!["SUB".to_string(), "D".to_string()];
    let d_clus = dir_first(&berry_sys::disk(), &d).unwrap();
    // 写者把新文件攒进暂存槽（只 PUT 不 TRUNC）。
    let (r, held) = put_chunk(&mut f, b"SUB\0NEW.BIN", 0, b"staged", 0);
    assert_eq!((r, held), (Ok(()), 1));
    // 让单簇缓存离开 SUB 的目录簇（走查别的目录），好让删除走盘读到目录。
    assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
    m.insert(vec!["ELSE".to_string()], Node::Dir);
    assert!(matches!(f.stat(b"ELSE"), FatStat::Ok(..)));
    // 删除 D：回读那一次失败——盘上那一格已是删除标记，内存仍认 D。
    let (r0, _) = berry_sys::io_counts();
    berry_sys::set_read_fail_at(Some(r0 + 10));
    assert_eq!(f.unlink(&wire_of(&d), 0), Some(ST_BAD));
    berry_sys::set_read_fail_at(None);
    assert_eq!(berry_sys::io_counts().0 - r0, 10, "读点对上了（回读那一次）");

    // 同一圈：补欠账撞上一次读失败（欠账还在）；闲置到点，可盘还写不动——不落盘。
    let (r1, _) = berry_sys::io_counts();
    berry_sys::set_read_fail_at(Some(r1 + 1));
    assert!(!f.settle_owed());
    berry_sys::set_read_fail_at(None);
    let before = berry_sys::disk();
    let (_, w0) = berry_sys::io_counts();
    berry_sys::set_write_fail_at(Some(w0 + 1));
    assert!(!f.idle_flush(t0 + IDLE_NS), "补不成欠账：这一圈不落盘");
    berry_sys::set_write_fail_at(None);
    assert_eq!(berry_sys::disk(), before, "被拒的闲置落盘不动盘");
    let next = f.idle_deadline().expect("槽原样留着（下一次到点）");

    // 盘好了：同一个闲置落盘自己先把欠账补上，再落。
    m.insert(vec!["SUB".to_string(), "NEW.BIN".to_string()], Node::File(b"staged".to_vec()));
    assert!(f.idle_flush(next));
    assert_eq!(f.idle_deadline(), None, "槽空了");
    let mut fat = Some(f);
    let mut report = Vec::new();
    check_views(&mut fat, &m, &mut report, "闲置落盘之后");
    check_disk(&mut fat, &m, &mut report, "闲置落盘之后");
    assert!(report.is_empty(), "闲置落盘之后：{report:?}");
    let disk = berry_sys::disk();
    assert_eq!(dir_first(&disk, &d), Some(d_clus), "D 的目录簇没被别人占走");
    // NEW.BIN 占的是 D 后面那一格（第 4 项），不是 D 的（第 3 项）。
    let g = geo(&disk);
    let sub_clus = dir_first(&disk, &["SUB".to_string()]).unwrap();
    let at = g.data_off + (sub_clus as usize - 2) * g.clus_bytes;
    assert_eq!(&disk[at + 64..at + 64 + 11], &name11_of("D"), "D 回到它原来那一格");
    assert_eq!(&disk[at + 96..at + 96 + 11], &name11_of("NEW.BIN"), "NEW.BIN 占的是 D 后面那一格");
    assert!(fat_mirrors_equal(&disk));
}

/// 残留之上的截断：文件 X 的删除在「目录项写出去、回读失败」上中断——盘上 X 那一格已是
/// 删除标记、内存仍认 X。这时对 X 做 TRUNC（槽空、不带事务号 = 盘上现内容截断后落盘），
/// 须先把欠账补上再读盘：否则目录里查不到 X，按「无此名新建」落一个全零文件，X 的内容没了。
/// （落盘那一步自己有同样的守卫，但读盘在它之前——守卫得在入口上。）
#[test]
fn a_truncate_on_unsettled_residue_reads_the_file_after_settling() {
    let (mut f, _) = mount16();
    let mut m: Model = oracle_walk(&berry_sys::disk()).0; // 基准盘（还没动过）
    assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
    m.insert(vec!["SUB".to_string()], Node::Dir);
    let body = pattern(3 * 2048);
    assert_eq!(put_file(&mut f, b"SUB\0X.BIN", &body), (ST_OK, 0));
    // 让单簇缓存离开 SUB 的目录簇（走查别的目录），好让删除走盘读到目录。
    assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
    m.insert(vec!["ELSE".to_string()], Node::Dir);
    assert!(matches!(f.stat(b"ELSE"), FatStat::Ok(..)));
    // 删除 X：SUB 目录簇 4 次 + 改项前读 1 次 + 回读 1 次——回读那一次失败。
    let (r0, _) = berry_sys::io_counts();
    berry_sys::set_read_fail_at(Some(r0 + 6));
    assert_eq!(f.unlink(b"SUB\0X.BIN", 0), Some(ST_BAD));
    berry_sys::set_read_fail_at(None);
    assert_eq!(berry_sys::io_counts().0 - r0, 6, "读点对上了（回读那一次）");
    // 缓存里留着的是中断之前的旧内容（X 还在），会把盘面残留遮住：读一个别的文件把它顶走，
    // 这一次截断的目录查找就真的走盘——读到「X 那一格已是删除标记」。
    assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some());

    // 盘上现内容截到 1000 字节后落盘：读的是补过欠账的 X，不是「没有这个文件」。
    assert_eq!(f.stage_trunc(b"SUB\0X.BIN", 1000, 0, 0), Some((ST_OK, 0)));
    assert_eq!(get_all(&mut f, b"SUB\0X.BIN").as_deref(), Some(&body[..1000]), "X 的前 1000 字节须原样在");
    m.insert(vec!["SUB".to_string(), "X.BIN".to_string()], Node::File(body[..1000].to_vec()));
    let mut fat = Some(f);
    let mut report = Vec::new();
    check_views(&mut fat, &m, &mut report, "截断之后");
    check_disk(&mut fat, &m, &mut report, "截断之后");
    assert!(report.is_empty(), "截断之后：{report:?}");
}

/// 落在残留之上的删除：建目录 SUB\D 在「目录项写出去、回读失败」上中断——盘上 SUB 里已有
/// D 这一项、内存里没有这个目录（补欠账会把那一格抹回空槽）。此时删 D：这一次删除须先把
/// 欠账补上再查目录——回「没有」。不补的话它从盘上查到这个从未建成的目录，往下判空时那条
/// 簇链在内存里并不存在，于是回「不空」——对一个不存在的目录报「不空」。
#[test]
fn a_delete_on_unsettled_residue_settles_first_and_sees_no_phantom() {
    let (mut f, _) = mount16();
    let mut m: Model = oracle_walk(&berry_sys::disk()).0; // 基准盘（还没动过）
    assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
    m.insert(vec!["SUB".to_string()], Node::Dir);
    // 让单簇缓存离开 SUB 的目录簇（走查别的目录），好让建目录走盘读到目录。
    assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
    m.insert(vec!["ELSE".to_string()], Node::Dir);
    assert!(matches!(f.stat(b"ELSE"), FatStat::Ok(..)));
    // 建目录 SUB\D：查同名 4 次（读 SUB 目录簇）+ 找空槽重读 4 次（写新目录簇之后单簇缓存
    // 作废）+ 改项前读 1 次 + 回读 1 次——回读那一次失败。
    let (r0, _) = berry_sys::io_counts();
    berry_sys::set_read_fail_at(Some(r0 + 10));
    assert_eq!(f.mkdir(b"SUB\0D"), Some(ST_BAD));
    berry_sys::set_read_fail_at(None);
    assert_eq!(berry_sys::io_counts().0 - r0, 10, "读点对上了（回读那一次）");
    // 中断之后缓存里是 SUB 的目录簇（中断之前的旧内容）；顶走它，目录就只能走盘读。
    assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some());

    // 删 D：先补欠账（那一格抹回空槽）再查目录——没有这个目录。
    assert_eq!(f.unlink(b"SUB\0D", 0), Some(ST_NOENT));
    let _ = f.settle_owed();
    let mut fat = Some(f);
    let mut report = Vec::new();
    check_views(&mut fat, &m, &mut report, "删幻影名之后");
    check_disk(&mut fat, &m, &mut report, "删幻影名之后");
    assert!(report.is_empty(), "删幻影名之后：{report:?}");
}

/// 删除的重试落在残留之上：X 的删除在「目录项写出去、回读失败」上中断——盘上 X 那一格已是
/// 删除标记、内存仍认 X。客户端拿到失败，照原样再删一次。这一次删除须先把欠账补上（X 的
/// 目录项回来）再删；不补的话，它对着盘上的删除标记再标一次删、放掉 X 的簇链就回成功，随后
/// 服务循环补欠账时把 X 的目录项「补」回盘上——指着一串已经放掉的簇。
/// 两遍：单簇缓存还留着 SUB 的目录（中断之前的旧内容，X 在）/ 先读了别的文件把缓存顶走
/// （目录只能走盘读）。
#[test]
fn a_retried_delete_settles_the_residue_first_so_the_file_stays_deleted() {
    let x = vec!["SUB".to_string(), "X.BIN".to_string()];
    for evict in [false, true] {
        let tag = if evict { "缓存已顶走" } else { "缓存还在" };
        let (mut f, _) = mount16();
        let mut m: Model = oracle_walk(&berry_sys::disk()).0; // 基准盘（还没动过）
        assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
        m.insert(vec!["SUB".to_string()], Node::Dir);
        let body = pattern(3 * 2048);
        assert_eq!(put_file(&mut f, b"SUB\0X.BIN", &body), (ST_OK, 0));
        m.insert(x.clone(), Node::File(body));
        // 让单簇缓存离开 SUB 的目录簇（走查别的目录），好让删除走盘读到目录。
        assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
        m.insert(vec!["ELSE".to_string()], Node::Dir);
        assert!(matches!(f.stat(b"ELSE"), FatStat::Ok(..)));
        // 删除 X：SUB 目录簇 4 次 + 改项前读 1 次 + 回读 1 次——回读那一次失败。
        let (r0, _) = berry_sys::io_counts();
        berry_sys::set_read_fail_at(Some(r0 + 6));
        assert_eq!(f.unlink(b"SUB\0X.BIN", 0), Some(ST_BAD), "{tag}");
        berry_sys::set_read_fail_at(None);
        assert_eq!(berry_sys::io_counts().0 - r0, 6, "{tag}：读点对上了（回读那一次）");
        if evict {
            assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some());
        }

        // 客户端照原样再删一次：X 的目录项先被补回来，然后真的删掉。
        assert_eq!(f.unlink(&wire_of(&x), 0), Some(ST_OK), "{tag}：重试删除");
        m.remove(&x);
        // 服务循环补欠账：不得把已经删掉的 X「补」回盘上。
        let _ = f.settle_owed();
        let mut fat = Some(f);
        let mut report = Vec::new();
        check_views(&mut fat, &m, &mut report, tag);
        check_disk(&mut fat, &m, &mut report, tag);
        assert!(report.is_empty(), "{tag}：{report:?}");
    }
}

/// 落在残留之上的建目录：X 的删除在「目录项写出去、回读失败」上中断之后，往同一个目录里再
/// 建一项目录。须先把欠账补上（X 的目录项回来）再找空槽；不补的话 `dir_alloc_slot` 从盘上读
/// 目录，把 X 那一格（已是删除标记、簇链还占着）当空槽占用——X 从此没人记得（簇泄漏），而
/// 客户端先前拿到的「删除失败」成了谎话。
#[test]
fn a_mkdir_on_unsettled_residue_settles_first_and_does_not_steal_the_slot() {
    let (mut f, _) = mount16();
    let mut m: Model = oracle_walk(&berry_sys::disk()).0; // 基准盘（还没动过）
    assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
    m.insert(vec!["SUB".to_string()], Node::Dir);
    let body = pattern(3 * 2048);
    assert_eq!(put_file(&mut f, b"SUB\0X.BIN", &body), (ST_OK, 0));
    m.insert(vec!["SUB".to_string(), "X.BIN".to_string()], Node::File(body));
    // 让单簇缓存离开 SUB 的目录簇（走查别的目录），好让删除走盘读到目录。
    assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
    m.insert(vec!["ELSE".to_string()], Node::Dir);
    assert!(matches!(f.stat(b"ELSE"), FatStat::Ok(..)));
    // 删除 X：SUB 目录簇 4 次 + 改项前读 1 次 + 回读 1 次——回读那一次失败。
    let (r0, _) = berry_sys::io_counts();
    berry_sys::set_read_fail_at(Some(r0 + 6));
    assert_eq!(f.unlink(b"SUB\0X.BIN", 0), Some(ST_BAD));
    berry_sys::set_read_fail_at(None);
    assert_eq!(berry_sys::io_counts().0 - r0, 6, "读点对上了（回读那一次）");
    // 缓存里留着的是中断之前的旧内容（X 还在），会把盘面残留遮住：读一个别的文件把它顶走，
    // 找空槽就真的走盘——读到「X 那一格已是删除标记」。
    assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some());

    // 往同一个目录里再建一项目录：X 的目录项先被补回来，新目录占它后面那一格。
    assert_eq!(f.mkdir(b"SUB\0E"), Some(ST_OK));
    m.insert(vec!["SUB".to_string(), "E".to_string()], Node::Dir);
    let _ = f.settle_owed();
    let mut fat = Some(f);
    let mut report = Vec::new();
    check_views(&mut fat, &m, &mut report, "残留之上建目录之后");
    check_disk(&mut fat, &m, &mut report, "残留之上建目录之后");
    assert!(report.is_empty(), "残留之上建目录之后：{report:?}");
}

// ————————— 读不出来 ≠ 没有 / 不空 / 不归 FAT 层（父目录走查、判空走查）—————————

/// `stage_put` 的结果归成 (状态码, 事务号)；回 `None`（「这条路径不归 FAT 层」）记 (0xEE, 0xEE)。
fn stage_code(r: Option<(StageRes, u32)>) -> (u8, u32) {
    match r {
        None => (0xEE, 0xEE),
        Some((StageRes::Staged, now)) => (ST_OK, now),
        Some((StageRes::Deny(st), now)) => (st, now),
    }
}

fn show_wire(wire: &[u8]) -> String {
    String::from_utf8_lossy(wire).replace('\0', "/")
}

/// 盘上两层空目录 SUB\INNER；再建一个根目录里的目录 ELSE，把单簇缓存顶离它们。
fn mount_with_nested_dirs() -> fat::Fat {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
    assert_eq!(f.mkdir(b"SUB\0INNER"), Some(ST_OK));
    assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
    f
}

/// 写文件时目标目录的走查读不出来（RPC 读失败 / 链断 / 会话毒化）≠「这条路径不归 FAT 层」。
/// `stage_put` 回 `None` 时 `main.rs` 把这一次 PUT 交进 RAM 树并回成功——盘上目录里的文件
/// 被悄悄写进了 RAM（重启即失）。父目录解析的每一次读撞上失败，都须回 `Some(Deny(ST_BAD))`：
/// 槽零变化、事务号原样、写者的句柄关掉。
#[test]
fn a_put_whose_parent_walk_cannot_be_read_is_refused_not_rerouted_to_ram() {
    // (目标, 这一次 PUT 进暂存槽之前的读次数)：解析父目录每经过一个目录簇读 4 次，
    // 再在目标目录里查同名读 4 次。读点落在这些读上 = 拒；落在其后 = 没碰到失败，正常进暂存槽。
    for (wire, reads) in [
        (&b"SUB\0INNER\0NEW.BIN"[..], 8usize),
        (&b"SUB\0A\0B\0NEW.BIN"[..], 12usize),
    ] {
        let deep = wire == b"SUB\0A\0B\0NEW.BIN";
        for fail_at in 1..=(reads + 4) as u64 {
            let (mut f, base) = mount16();
            assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
            if deep {
                assert_eq!(f.mkdir(b"SUB\0A"), Some(ST_OK));
                assert_eq!(f.mkdir(b"SUB\0A\0B"), Some(ST_OK));
            } else {
                assert_eq!(f.mkdir(b"SUB\0INNER"), Some(ST_OK));
            }
            assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK)); // 把单簇缓存顶离上面这些目录簇
            let (r0, _) = berry_sys::io_counts();
            let proc = berry_sys::spawn_process(false);
            berry_sys::set_read_fail_at(Some(r0 + fail_at));
            let got = f.stage_put(wire, 0, b"data", 0, proc);
            berry_sys::set_read_fail_at(None);
            if got.is_none() {
                let _ = berry_sys::berry_handle_close(proc); // 回 None 时服务端不动 proc
            }
            let want = if fail_at as usize <= reads { (ST_BAD, 0) } else { (ST_OK, 1) };
            assert_eq!(stage_code(got), want, "{} 读点 {fail_at}", show_wire(wire));
            assert_eq!(
                f.idle_deadline().is_some(),
                want.0 == ST_OK,
                "{} 读点 {fail_at}：槽只在进暂存时才有东西",
                show_wire(wire)
            );
            // 进了暂存槽：写者的句柄留在槽里当主人（事务落盘或回收时才关）；被拒：服务端已关。
            assert_eq!(
                berry_sys::handles().len(),
                base + if want.0 == ST_OK { 2 } else { 1 },
                "{} 读点 {fail_at}：写者的句柄不漏",
                show_wire(wire)
            );
        }
        // 对照（不注入故障）：这一次 PUT 一共读这么多——上面的读点表对得上。
        let (mut f, _) = mount16();
        assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
        if deep {
            assert_eq!(f.mkdir(b"SUB\0A"), Some(ST_OK));
            assert_eq!(f.mkdir(b"SUB\0A\0B"), Some(ST_OK));
        } else {
            assert_eq!(f.mkdir(b"SUB\0INNER"), Some(ST_OK));
        }
        assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
        let (r0, _) = berry_sys::io_counts();
        assert_eq!(put_chunk(&mut f, wire, 0, b"data", 0), (Ok(()), 1));
        assert_eq!(berry_sys::io_counts().0 - r0, reads as u64, "{}", show_wire(wire));
    }

    // 会话毒化：父目录在不在盘上同样不可知——也不交回 RAM 树。
    let mut f = mount_with_nested_dirs();
    berry_sys::set_drop_next_reply(true);
    assert_eq!(get_all(&mut f, b"PATTERN.BIN"), None);
    let proc = berry_sys::spawn_process(false);
    let got = f.stage_put(b"SUB\0INNER\0NEW.BIN", 0, b"data", 0, proc);
    if got.is_none() {
        let _ = berry_sys::berry_handle_close(proc);
    }
    assert_eq!(stage_code(got), (ST_BAD, 0), "毒化之后");
    assert!(f.idle_deadline().is_none());
}

/// 同一族：TRUNC / MKDIR / UNLINK 的父目录解析读不出来时也须回 ST_BAD。TRUNC / MKDIR 回
/// `None` 会被 `main.rs` 交进 RAM 树（建出重启即失的目录、把盘上文件截进 RAM），UNLINK 回
/// `None` 会被报成「没有这个文件」。
#[test]
fn trunc_mkdir_and_unlink_whose_parent_walk_cannot_be_read_report_bad() {
    // 父目录 SUB\INNER 的解析 = 读 SUB 的目录簇 4 次；再 4 次是各操作自己在 INNER 里的查找。
    for fail_at in 1..=8u64 {
        let tag = format!("读点 {fail_at}");

        let mut f = mount_with_nested_dirs();
        let (r0, _) = berry_sys::io_counts();
        berry_sys::set_read_fail_at(Some(r0 + fail_at));
        let got = f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 4, 0, 0);
        berry_sys::set_read_fail_at(None);
        assert_eq!(got.unwrap_or((0xEE, 0xEE)), (ST_BAD, 0), "TRUNC {tag}：回 None 就是被交进了 RAM 树");
        assert!(f.idle_deadline().is_none(), "TRUNC {tag}：槽零变化");

        let mut f = mount_with_nested_dirs();
        let (r0, _) = berry_sys::io_counts();
        berry_sys::set_read_fail_at(Some(r0 + fail_at));
        let got = f.mkdir(b"SUB\0INNER\0D");
        berry_sys::set_read_fail_at(None);
        assert_eq!(got.unwrap_or(0xEE), ST_BAD, "MKDIR {tag}：回 None 就是被交进了 RAM 树");

        let mut f = mount_with_nested_dirs();
        assert_eq!(put_file(&mut f, b"SUB\0INNER\0X.BIN", &pattern(100)), (ST_OK, 0));
        assert_eq!(f.mkdir(b"ELSE2"), Some(ST_OK)); // 写文件把 INNER 读进了缓存：再顶走
        let (r0, _) = berry_sys::io_counts();
        berry_sys::set_read_fail_at(Some(r0 + fail_at));
        let got = f.unlink(b"SUB\0INNER\0X.BIN", 0);
        berry_sys::set_read_fail_at(None);
        assert_eq!(got.unwrap_or(0xEE), ST_BAD, "UNLINK {tag}：回 None 就是被报成「没有」");
        assert!(matches!(f.stat(b"SUB\0INNER\0X.BIN"), FatStat::Ok(TYPE_FILE, 100)), "UNLINK {tag}：文件还在");
    }
}

/// 槽里攒着的事务落盘时父目录走查读不出来：这是失败，不是「目录已不在」——回 ST_BAD、槽原样
/// 留着、事务号不吞，盘好了同一次落盘重试就成。报成 ST_NOENT 等于告诉客户端它的文件没了。
#[test]
fn a_commit_whose_parent_walk_cannot_be_read_keeps_the_slot_and_reports_bad() {
    let mut f = mount_with_nested_dirs();
    let (r, held) = put_chunk(&mut f, b"SUB\0INNER\0NEW.BIN", 0, b"staged", 0);
    assert_eq!((r, held), (Ok(()), 1));
    // 缓存里是 INNER 的目录簇：读一个别的文件把它顶走，落盘时的父目录走查就真的读盘。
    assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some());
    let (r0, _) = berry_sys::io_counts();
    berry_sys::set_read_fail_at(Some(r0 + 1));
    let got = f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 6, held, 0);
    berry_sys::set_read_fail_at(None);
    assert_eq!(got, Some((ST_BAD, held)), "读不出来 ≠ 目录已不在；槽留着、事务号不吞");
    assert!(f.idle_deadline().is_some(), "槽原样留着");
    assert_eq!(get_all(&mut f, b"SUB\0INNER\0NEW.BIN").as_deref(), Some(&b"staged"[..]), "暂存内容读得到");
    assert_eq!(f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 6, held, 0), Some((ST_OK, 0)), "盘好了重试落盘");
    assert_eq!(get_all(&mut f, b"SUB\0INNER\0NEW.BIN").as_deref(), Some(&b"staged"[..]));
}

/// 删空目录时判空的走查读不出来 ≠ 目录不空：回 ST_BAD，目录还在，盘好了再删就成。报成
/// ST_NOEMPTY 会让客户端去找根本不存在的隐藏项。
#[test]
fn an_rmdir_whose_emptiness_walk_cannot_be_read_reports_bad_not_noempty() {
    // 删 SUB\EMPTY：查它 4 次（读 SUB 目录簇）+ 判空读它自己的目录簇 4 次 + 改项前读 1 次
    // + 回读 1 次。
    for fail_at in 1..=10u64 {
        let (mut f, _) = mount16();
        let mut m: Model = oracle_walk(&berry_sys::disk()).0; // 基准盘（还没动过）
        assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
        m.insert(vec!["SUB".to_string()], Node::Dir);
        assert_eq!(f.mkdir(b"SUB\0EMPTY"), Some(ST_OK));
        m.insert(vec!["SUB".to_string(), "EMPTY".to_string()], Node::Dir);
        // 让单簇缓存离开这两个目录簇（走查别的目录）。
        assert_eq!(f.mkdir(b"ELSE"), Some(ST_OK));
        m.insert(vec!["ELSE".to_string()], Node::Dir);
        assert!(matches!(f.stat(b"ELSE"), FatStat::Ok(..)));
        let (r0, _) = berry_sys::io_counts();
        berry_sys::set_read_fail_at(Some(r0 + fail_at));
        let got = f.unlink(b"SUB\0EMPTY", 0);
        berry_sys::set_read_fail_at(None);
        assert_eq!(got, Some(ST_BAD), "读点 {fail_at}");
        // 回读那一次失败时内存仍认这个目录、盘上那一格已是删除标记：先补欠账再问。
        let _ = f.settle_owed();
        assert!(matches!(f.stat(b"SUB\0EMPTY"), FatStat::Ok(TYPE_DIR, 0)), "读点 {fail_at}：目录还在");
        // 盘好了再删就成。
        assert_eq!(f.unlink(b"SUB\0EMPTY", 0), Some(ST_OK), "读点 {fail_at}：重试");
        m.remove(&vec!["SUB".to_string(), "EMPTY".to_string()]);
        let _ = f.settle_owed();
        let mut fat = Some(f);
        let mut report = Vec::new();
        check_views(&mut fat, &m, &mut report, "重试删除之后");
        check_disk(&mut fat, &m, &mut report, "重试删除之后");
        assert!(report.is_empty(), "读点 {fail_at} 重试删除之后：{report:?}");
    }
}

/// 同一族、带着事务号的两条路：续写（事务被闲置落过盘，槽空、调用者攥着事务号）与主人换目标
/// （旧槽先落盘再开新事务）。父目录走查读不出来时同样拒，而且**调用者的事务号不吞**——
/// 回 0 等于替它清掉事务号，它回头再写同一个文件就成了从零重写（见 `held_now` 的文档）。
#[test]
fn resume_and_switch_refused_on_an_unreadable_parent_walk_keep_the_callers_txn() {
    // 旧槽落盘（根目录文件 OLD.BIN）要读几次：先在一张一次性的盘上量出来，读点打在它之后。
    let flush_reads = {
        let (mut g, _) = mount16();
        assert_eq!(put_chunk(&mut g, b"OLD.BIN", 0, b"old", 0), (Ok(()), 1));
        let (r0, _) = berry_sys::io_counts();
        assert!(g.idle_flush(berry_sys::now_ns() + IDLE_NS));
        berry_sys::io_counts().0 - r0
    };
    assert!(flush_reads > 0, "落盘至少回读一次");
    for k in 1..=4u64 {
        let tag = format!("父目录走查读点 {k}");

        // 续写 PUT：事务落过盘，槽空；写者带着事务号回来接着写——父目录走查读不出来。
        let mut f = mount_with_nested_dirs();
        let (r, held) = put_chunk(&mut f, b"SUB\0INNER\0NEW.BIN", 0, b"first", 0);
        assert_eq!((r, held), (Ok(()), 1));
        assert!(f.idle_flush(berry_sys::now_ns() + IDLE_NS));
        assert_eq!(f.idle_deadline(), None, "槽空了，写者仍攥着事务号");
        assert_eq!(f.mkdir(b"ELSE2"), Some(ST_OK)); // 顶走单簇缓存
        let (r0, _) = berry_sys::io_counts();
        let proc = berry_sys::spawn_process(false);
        berry_sys::set_read_fail_at(Some(r0 + k));
        let got = f.stage_put(b"SUB\0INNER\0NEW.BIN", 5, b"tail", held, proc);
        berry_sys::set_read_fail_at(None);
        if got.is_none() {
            let _ = berry_sys::berry_handle_close(proc);
        }
        assert_eq!(stage_code(got), (ST_BAD, held), "续写 PUT、{tag}");
        assert!(f.idle_deadline().is_none(), "续写 PUT、{tag}：没开槽");
        assert_eq!(berry_sys::handles().len(), 2, "续写 PUT、{tag}：写者的句柄已关");

        // 续写 TRUNC：同一把事务号来做截断落盘。
        let mut f = mount_with_nested_dirs();
        let (r, held) = put_chunk(&mut f, b"SUB\0INNER\0NEW.BIN", 0, b"first", 0);
        assert_eq!((r, held), (Ok(()), 1));
        assert!(f.idle_flush(berry_sys::now_ns() + IDLE_NS));
        assert_eq!(f.mkdir(b"ELSE2"), Some(ST_OK));
        let (r0, _) = berry_sys::io_counts();
        berry_sys::set_read_fail_at(Some(r0 + k));
        let got = f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 9, held, 0);
        berry_sys::set_read_fail_at(None);
        assert_eq!(got.unwrap_or((0xEE, 0xEE)), (ST_BAD, held), "续写 TRUNC、{tag}");
        assert!(f.idle_deadline().is_none(), "续写 TRUNC、{tag}：槽零变化");

        // 主人换目标 PUT：旧槽（根目录文件 OLD.BIN）先落盘，再解析新目标的父目录。
        let (mut f, base) = mount16();
        assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
        assert_eq!(f.mkdir(b"SUB\0INNER"), Some(ST_OK));
        assert_eq!(put_chunk(&mut f, b"OLD.BIN", 0, b"old", 0), (Ok(()), 1));
        assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some()); // 顶走单簇缓存
        let (r0, _) = berry_sys::io_counts();
        let proc = berry_sys::spawn_process(false);
        berry_sys::set_read_fail_at(Some(r0 + flush_reads + k));
        let got = f.stage_put(b"SUB\0INNER\0NEW.BIN", 0, b"data", 1, proc);
        berry_sys::set_read_fail_at(None);
        if got.is_none() {
            let _ = berry_sys::berry_handle_close(proc);
        }
        assert_eq!(stage_code(got), (ST_BAD, 1), "换目标 PUT、{tag}");
        assert_eq!(read_file(&berry_sys::disk(), "OLD.BIN").as_deref(), Some(&b"old"[..]), "换目标 PUT、{tag}：旧文件已落盘");
        assert_eq!(berry_sys::handles().len(), base + 1, "换目标 PUT、{tag}：旧主人的句柄已关、新写者的句柄已关");

        // 主人换目标 TRUNC：旧槽落盘之后对目标做 fresh 截断。
        let (mut f, _) = mount16();
        assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
        assert_eq!(f.mkdir(b"SUB\0INNER"), Some(ST_OK));
        assert_eq!(put_chunk(&mut f, b"OLD.BIN", 0, b"old", 0), (Ok(()), 1));
        assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some());
        let (r0, _) = berry_sys::io_counts();
        berry_sys::set_read_fail_at(Some(r0 + flush_reads + k));
        let got = f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 4, 1, 0);
        berry_sys::set_read_fail_at(None);
        assert_eq!(got.unwrap_or((0xEE, 0xEE)), (ST_BAD, 0), "换目标 TRUNC、{tag}");
        assert_eq!(read_file(&berry_sys::disk(), "OLD.BIN").as_deref(), Some(&b"old"[..]), "换目标 TRUNC、{tag}：旧文件已落盘");
    }
}

/// 主人换目标没换成（旧槽落盘成了、新目标的父目录走查读不出来）：应答把旧事务号原样回给
/// 主人，它日后带着这个号回头续写**旧目标**，走的也是续写路。那一次落盘要像闲置落盘那样
/// 记进 `flushed`：期间别的写者重写过旧目标，续写回 ST_CONFLICT、盘上不动，不拼出两家的
/// 半截；没人动过则接得上。
#[test]
fn a_switch_that_flushed_the_old_slot_without_opening_the_new_target_records_that_flush() {
    let flush_reads = {
        let (mut g, _) = mount16();
        assert_eq!(put_chunk(&mut g, b"OLD.BIN", 0, b"old", 0), (Ok(()), 1));
        let (r0, _) = berry_sys::io_counts();
        assert!(g.idle_flush(berry_sys::now_ns() + IDLE_NS));
        berry_sys::io_counts().0 - r0
    };
    assert!(flush_reads > 0, "落盘至少回读一次");
    for k in 1..=4u64 {
        for rewritten in [false, true] {
            let tag = format!(
                "父目录走查读点 {k}、旧目标{}",
                if rewritten { "被重写过" } else { "没被动过" }
            );

            let (mut f, _) = mount16();
            assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
            assert_eq!(f.mkdir(b"SUB\0INNER"), Some(ST_OK));
            let (r, held) = put_chunk(&mut f, b"OLD.BIN", 0, b"old", 0);
            assert_eq!((r, held), (Ok(()), 1));
            assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some()); // 顶走单簇缓存
            let (r0, _) = berry_sys::io_counts();
            let proc = berry_sys::spawn_process(false);
            berry_sys::set_read_fail_at(Some(r0 + flush_reads + k));
            let got = f.stage_put(b"SUB\0INNER\0NEW.BIN", 0, b"data", held, proc);
            berry_sys::set_read_fail_at(None);
            if got.is_none() {
                let _ = berry_sys::berry_handle_close(proc);
            }
            assert_eq!(stage_code(got), (ST_BAD, held), "换目标 PUT、{tag}");
            assert_eq!(
                read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                Some(&b"old"[..]),
                "换目标 PUT、{tag}：旧文件已落盘"
            );
            assert!(f.idle_deadline().is_none(), "换目标 PUT、{tag}：槽空，写者仍攥着旧事务号");

            if rewritten {
                // 盘好了：另一个写者（没带事务号）把 OLD.BIN 重写了一遍、提交。
                let (r, other) = put_chunk(&mut f, b"OLD.BIN", 0, b"other", 0);
                assert_eq!(r, Ok(()), "{tag}");
                assert_eq!(f.stage_trunc(b"OLD.BIN", 5, other, 0), Some((ST_OK, 0)), "{tag}");
                assert_eq!(
                    read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                    Some(&b"other"[..]),
                    "{tag}"
                );
                // 主人带着旧事务号回来续写：落盘之后有人重写过——撞车，不续。
                assert_eq!(
                    put_chunk(&mut f, b"OLD.BIN", 3, b"more", held),
                    (Err(ST_CONFLICT), 0),
                    "{tag}：续写被重写过的旧目标"
                );
                assert_eq!(
                    read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                    Some(&b"other"[..]),
                    "{tag}：盘上不动"
                );
                assert!(f.idle_deadline().is_none(), "{tag}：没开槽");
            } else {
                // 没人动过：主人带着旧事务号回来，接得上。
                let (r, now) = put_chunk(&mut f, b"OLD.BIN", 3, b"more", held);
                assert_eq!(r, Ok(()), "{tag}：续写");
                assert_eq!(f.stage_trunc(b"OLD.BIN", 7, now, 0), Some((ST_OK, 0)), "{tag}：收尾");
                assert_eq!(
                    read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                    Some(&b"oldmore"[..]),
                    "{tag}"
                );
            }
        }
    }
}

/// 换目标换到不归 FAT 层的路径（父目录不在盘上）：旧槽照样先落盘，这一条交回 RAM 通道——
/// `main.rs` 那边应答的事务号原样是主人带来的（槽已空，`txn_now(held)` 原样回）。那一笔落盘
/// 同样要记进 `flushed`：主人带着旧事务号回头续写旧目标，期间被别人重写过就撞车，没被动过
/// 就接得上。
#[test]
fn a_switch_onto_a_path_outside_the_fat_layer_flushes_and_records_the_old_slot() {
    for rewritten in [false, true] {
        let tag = if rewritten { "旧目标被重写过" } else { "旧目标没被动过" };

        let (mut f, _) = mount16();
        let h0 = berry_sys::handles().len();
        let (r, held) = put_chunk(&mut f, b"OLD.BIN", 0, b"old", 0);
        assert_eq!((r, held), (Ok(()), 1));
        // 父目录 RAM 不在盘上：这条路径不归 FAT 层。
        let proc = berry_sys::spawn_process(false);
        assert!(
            f.stage_put(b"RAM\0NEW.BIN", 0, b"data", held, proc).is_none(),
            "{tag}：交回 RAM 通道"
        );
        // 回 None 时服务端没接管写者的句柄（`main.rs` 统一关）。
        assert_eq!(berry_sys::berry_handle_close(proc), 0, "{tag}：写者的句柄没被提前关");
        assert_eq!(
            read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
            Some(&b"old"[..]),
            "{tag}：旧文件已落盘"
        );
        assert!(f.idle_deadline().is_none(), "{tag}：槽空");
        assert_eq!(f.txn_now(held), held, "{tag}：RAM 通道的应答原样回旧事务号");
        assert_eq!(berry_sys::handles().len(), h0, "{tag}：旧主人的句柄随落盘关掉");

        if rewritten {
            // 盘好了：另一个写者（没带事务号）把 OLD.BIN 重写了一遍、提交。
            let (r, other) = put_chunk(&mut f, b"OLD.BIN", 0, b"other", 0);
            assert_eq!(r, Ok(()), "{tag}");
            assert_eq!(f.stage_trunc(b"OLD.BIN", 5, other, 0), Some((ST_OK, 0)), "{tag}");
            // 主人带着旧事务号回来续写：落盘之后有人重写过——撞车，不续。
            assert_eq!(
                put_chunk(&mut f, b"OLD.BIN", 3, b"more", held),
                (Err(ST_CONFLICT), 0),
                "{tag}：续写被重写过的旧目标"
            );
            assert_eq!(
                read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                Some(&b"other"[..]),
                "{tag}：盘上不动"
            );
        } else {
            // 没人动过：主人带着旧事务号回来，接得上。
            let (r, now) = put_chunk(&mut f, b"OLD.BIN", 3, b"more", held);
            assert_eq!(r, Ok(()), "{tag}：续写");
            assert_eq!(f.stage_trunc(b"OLD.BIN", 7, now, 0), Some((ST_OK, 0)), "{tag}：收尾");
            assert_eq!(
                read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                Some(&b"oldmore"[..]),
                "{tag}"
            );
        }
    }
}

/// 槽里有别人的活事务，不归 FAT 层的路径照样不归 FAT 层：外人的 PUT / TRUNC 交回 RAM 通道，
/// 不看暂存槽的脸色（此前两条都回 `ST_BUSY`——槽里那个写者不停下来，外人写这类 RAM 路径
/// 就一直被拒，重试也过不去；槽空时同样两次调用都回 `None`）。
#[test]
fn an_outsiders_writes_onto_a_path_outside_the_fat_layer_do_not_wait_for_the_busy_slot() {
    let (mut f, _) = mount16();
    let (r, held) = put_chunk(&mut f, b"OLD.BIN", 0, b"old", 0);
    assert_eq!((r, held), (Ok(()), 1));
    // 对照：槽确实被占着——归 FAT 层的路径，外人照旧回忙。
    let other = berry_sys::spawn_process(false);
    assert_eq!(
        stage_code(f.stage_put(b"NEW.BIN", 0, b"x", 0, other)),
        (ST_BUSY, 0),
        "归 FAT 层的路径：外人回忙"
    );
    let other = berry_sys::spawn_process(false);
    assert_eq!(f.stage_trunc(b"NEW.BIN", 0, 0, other), Some((ST_BUSY, 0)), "归 FAT 层的路径：外人回忙");

    // 外人：带自己的写者句柄、没攥事务号。父目录 RAM 不在盘上：这条路径不归 FAT 层。
    let other = berry_sys::spawn_process(false);
    assert!(
        f.stage_put(b"RAM\0NEW.BIN", 0, b"data", 0, other).is_none(),
        "外人的 PUT 交回 RAM 通道"
    );
    // 回 None 时服务端没接管写者的句柄（`main.rs` 统一关）。
    assert_eq!(berry_sys::berry_handle_close(other), 0, "外人的句柄没被提前关");
    let other = berry_sys::spawn_process(false);
    assert!(
        f.stage_trunc(b"RAM\0NEW.BIN", 0, 0, other).is_none(),
        "外人的 TRUNC 交回 RAM 通道"
    );
    assert_eq!(berry_sys::berry_handle_close(other), 0, "外人的句柄没被提前关");

    // 槽没被动：主人的事务还在，带着原事务号接着写接得上。
    let (r, now) = put_chunk(&mut f, b"OLD.BIN", 3, b"more", held);
    assert_eq!((r, now), (Ok(()), held), "主人的事务没被落盘、没换号");
    assert_eq!(f.stage_trunc(b"OLD.BIN", 7, now, 0), Some((ST_OK, 0)));
    assert_eq!(
        read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
        Some(&b"oldmore"[..])
    );
}

/// 主人换目标 TRUNC 到不归 FAT 层的路径：旧槽照样先落盘，这一条交回 RAM 通道（此前回
/// `ST_NOENT`；槽空时同一条调用回 `None`）。应答里的事务号原样是主人带来的（`main.rs` 走
/// `txn_now(held)`），所以那一笔落盘要记进 `flushed`——主人带着旧事务号回头续写旧目标，
/// 期间被别人重写过就撞车，没被动过就接得上。
#[test]
fn a_trunc_switch_onto_a_path_outside_the_fat_layer_goes_to_the_ram_channel_and_records_the_old_slot() {
    for rewritten in [false, true] {
        let tag = if rewritten { "旧目标被重写过" } else { "旧目标没被动过" };

        let (mut f, _) = mount16();
        let h0 = berry_sys::handles().len();
        let (r, held) = put_chunk(&mut f, b"OLD.BIN", 0, b"old", 0);
        assert_eq!((r, held), (Ok(()), 1));
        // 父目录 RAM 不在盘上：这条路径不归 FAT 层。
        let proc = berry_sys::spawn_process(false);
        assert!(
            f.stage_trunc(b"RAM\0NEW.BIN", 0, held, proc).is_none(),
            "{tag}：交回 RAM 通道"
        );
        // 回 None 时服务端没接管写者的句柄（`main.rs` 统一关）。
        assert_eq!(berry_sys::berry_handle_close(proc), 0, "{tag}：写者的句柄没被提前关");
        assert_eq!(
            read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
            Some(&b"old"[..]),
            "{tag}：旧文件已落盘"
        );
        assert!(f.idle_deadline().is_none(), "{tag}：槽空");
        assert_eq!(f.txn_now(held), held, "{tag}：RAM 通道的应答原样回旧事务号");
        assert_eq!(berry_sys::handles().len(), h0, "{tag}：旧主人的句柄随落盘关掉");

        if rewritten {
            // 盘好了：另一个写者（没带事务号）把 OLD.BIN 重写了一遍、提交。
            let (r, other) = put_chunk(&mut f, b"OLD.BIN", 0, b"other", 0);
            assert_eq!(r, Ok(()), "{tag}");
            assert_eq!(f.stage_trunc(b"OLD.BIN", 5, other, 0), Some((ST_OK, 0)), "{tag}");
            // 主人带着旧事务号回来续写：落盘之后有人重写过——撞车，不续。
            assert_eq!(
                put_chunk(&mut f, b"OLD.BIN", 3, b"more", held),
                (Err(ST_CONFLICT), 0),
                "{tag}：续写被重写过的旧目标"
            );
            assert_eq!(
                read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                Some(&b"other"[..]),
                "{tag}：盘上不动"
            );
        } else {
            // 没人动过：主人带着旧事务号回来，接得上。
            let (r, now) = put_chunk(&mut f, b"OLD.BIN", 3, b"more", held);
            assert_eq!(r, Ok(()), "{tag}：续写");
            assert_eq!(f.stage_trunc(b"OLD.BIN", 7, now, 0), Some((ST_OK, 0)), "{tag}：收尾");
            assert_eq!(
                read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                Some(&b"oldmore"[..]),
                "{tag}"
            );
        }
    }
}

/// 死主人留在槽里的残留，被一条落到不归 FAT 层路径的外人 TRUNC 碰上：残留照样先替死者落盘
/// （死主人的句柄随落盘关掉），这一条交回 RAM 通道（此前回 `ST_NOENT`；槽空时同一条调用回
/// `None`）。死主人那一笔记进 `flushed`——被回收的「死主人」可能其实活着，它带着旧事务号回头
/// 续写旧目标：期间被别人重写过就撞车，没被动过就接得上。两种死法都走一遍：带句柄的主人
/// 退出了；主人不明、过了租期。
#[test]
fn a_truncate_onto_a_path_outside_the_fat_layer_after_a_reclaim_goes_to_the_ram_channel_and_records_the_dead_owner() {
    for (dead, rewritten) in [
        ("主人退出了", false),
        ("主人退出了", true),
        ("主人不明过了租期", false),
        ("主人不明过了租期", true),
    ] {
        let unknown = dead.starts_with("主人不明");
        let tag = format!("{dead}、{}", if rewritten { "旧目标被重写过" } else { "旧目标没被动过" });

        let (mut f, _) = mount16();
        let h0 = berry_sys::handles().len();
        let owner = if unknown { 0 } else { berry_sys::spawn_process(false) };
        let held = match f.stage_put(b"OLD.BIN", 0, b"old", 0, owner) {
            Some((StageRes::Staged, x)) => x,
            _ => panic!("{tag}：预期 Staged"),
        };
        // 主人活着时这一条交回 RAM 通道、不动槽——那是回忙分支的事，另有一条测试
        // （`an_outsiders_writes_onto_a_path_outside_the_fat_layer_…`）；这里只走回收。
        assert_eq!(read_file(&berry_sys::disk(), "OLD.BIN"), None, "{tag}：还没落盘");

        if unknown {
            berry_sys::set_now_ns(berry_sys::now_ns() + LEASE_NS);
        } else {
            assert!(berry_sys::kill(owner));
        }
        let proc = berry_sys::spawn_process(false);
        assert!(
            f.stage_trunc(b"RAM\0NEW.BIN", 0, 0, proc).is_none(),
            "{tag}：交回 RAM 通道"
        );
        assert_eq!(berry_sys::berry_handle_close(proc), 0, "{tag}：外人的句柄没被提前关");
        assert_eq!(
            read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
            Some(&b"old"[..]),
            "{tag}：死主人的半截内容替它落了盘"
        );
        assert!(f.idle_deadline().is_none(), "{tag}：槽空");
        assert_eq!(berry_sys::handles().len(), h0, "{tag}：旧主人的句柄随落盘关掉");

        if rewritten {
            // 另一个写者（没带事务号）把 OLD.BIN 重写了一遍、提交。
            let (r, other) = put_chunk(&mut f, b"OLD.BIN", 0, b"other", 0);
            assert_eq!(r, Ok(()), "{tag}");
            assert_eq!(f.stage_trunc(b"OLD.BIN", 5, other, 0), Some((ST_OK, 0)), "{tag}");
            // 「死」主人带着旧事务号回来续写：落盘之后有人重写过——撞车，不续。
            assert_eq!(
                put_chunk(&mut f, b"OLD.BIN", 3, b"more", held),
                (Err(ST_CONFLICT), 0),
                "{tag}：「死」主人回来，续写被重写过的旧目标"
            );
            assert_eq!(
                read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                Some(&b"other"[..]),
                "{tag}：盘上不动"
            );
        } else {
            // 没人动过：「死」主人带着旧事务号回来，接得上。
            let (r, now) = put_chunk(&mut f, b"OLD.BIN", 3, b"more", held);
            assert_eq!(r, Ok(()), "{tag}：「死」主人回来，接得上");
            assert_eq!(f.stage_trunc(b"OLD.BIN", 7, now, 0), Some((ST_OK, 0)), "{tag}：收尾");
            assert_eq!(
                read_file(&berry_sys::disk(), "OLD.BIN").as_deref(),
                Some(&b"oldmore"[..]),
                "{tag}"
            );
        }
    }
}

/// 回忙那一刀对归 FAT 层的多段路径多付一次父目录走查（「不归 FAT 层的写不看暂存槽的脸色」
/// 的代价）。读次数有上界：根段查内存里的根目录镜像不读盘，此后每个目录段至多载一簇
/// （单簇缓存；本基准盘 4 扇区 / 簇）。这里钉上界；量到的实数打在一行里（`--no-capture`），
/// 记在决策笔记里。
#[test]
fn a_busy_reply_on_a_nested_fat_path_reads_at_most_one_cluster_per_directory_segment_below_the_root() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"A"), Some(ST_OK));
    assert_eq!(f.mkdir(b"A\0B"), Some(ST_OK));
    assert_eq!(f.mkdir(b"A\0B\0C"), Some(ST_OK));
    let owner = berry_sys::spawn_process(false);
    assert!(matches!(
        f.stage_put(b"OLD.BIN", 0, b"old", 0, owner),
        Some((StageRes::Staged, _))
    ));
    let secs = (geo(&berry_sys::disk()).clus_bytes / 512) as u64;
    let mut lines: Vec<String> = Vec::new();
    for (path, dirs) in [
        (&b"NEW.TXT"[..], 0u64),
        (&b"A\0X.TXT"[..], 0),
        (&b"A\0B\0X.TXT"[..], 1),
        (&b"A\0B\0C\0X.TXT"[..], 2),
    ] {
        // 连着两刀：第二刀是客户端退避之后的重试。
        for attempt in ["首刀", "重试"] {
            let (r0, w0) = berry_sys::io_counts();
            let proc = berry_sys::spawn_process(false);
            assert_eq!(
                stage_code(f.stage_put(path, 0, b"x", 0, proc)),
                (ST_BUSY, 0),
                "{} {attempt}",
                show_wire(path)
            );
            let (r1, w1) = berry_sys::io_counts();
            let put_reads = r1 - r0;
            assert_eq!(w1, w0, "{} {attempt}：回忙不写盘", show_wire(path));
            let (r0, _) = berry_sys::io_counts();
            let proc = berry_sys::spawn_process(false);
            assert_eq!(
                f.stage_trunc(path, 0, 0, proc),
                Some((ST_BUSY, 0)),
                "{} {attempt}",
                show_wire(path)
            );
            let trunc_reads = berry_sys::io_counts().0 - r0;
            let cap = secs * dirs;
            lines.push(format!(
                "{} {attempt}：PUT {put_reads} 次、TRUNC {trunc_reads} 次",
                show_wire(path)
            ));
            assert!(
                put_reads <= cap && trunc_reads <= cap,
                "{} {attempt}：回忙的读次数 PUT {put_reads}、TRUNC {trunc_reads}，上界 {cap}",
                show_wire(path)
            );
        }
    }
    println!("回忙的读次数（基准盘 {} 扇区 / 簇）：{}", secs, lines.join("；"));
}

/// 目录的簇链断了（FAT 表项是坏簇标记——挂载对账只钉「判 Free」的孤儿引用，坏簇标记照旧是
/// 断链）也 ≠ 目录不空：子项表读不出来，回 ST_BAD；盘面一字节不动。
#[test]
fn an_rmdir_of_a_directory_whose_cluster_chain_is_broken_reports_bad_not_noempty() {
    let (mut f, _) = mount16();
    assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
    assert_eq!(f.mkdir(b"SUB\0EMPTY"), Some(ST_OK));
    let empty = vec!["SUB".to_string(), "EMPTY".to_string()];
    let c = dir_first(&berry_sys::disk(), &empty).unwrap();
    let g = geo(&berry_sys::disk());
    assert_eq!(g.bits, 16, "这条测试按 FAT16 的表项宽度改盘");
    for base in [g.fat_off, g.fat_off + g.fat_sz] {
        berry_sys::disk_poke(base + 2 * c as usize, &0xFFF7u16.to_le_bytes());
    }
    let mut f = remount();
    assert_eq!(fatent(&berry_sys::disk(), c), 0xFFF7, "坏簇标记没被挂载对账抹掉");
    let before = berry_sys::disk();
    assert_eq!(f.unlink(&wire_of(&empty), 0), Some(ST_BAD), "链断 ≠ 不空");
    assert_eq!(berry_sys::disk(), before, "盘面一字节不动");
}

/// 续写的底稿读不出来（在目标目录里查同名、读回盘上现内容）也是「开槽之前的拒面」：拒，应答
/// 里的事务号原样是写者带来的——回 0 等于替它清掉事务号，它回头再写就成了从零重写、落过盘的
/// 前半截被零盖掉（`held_now` 的文档）。盘好了写者带着原事务号重试，接得上。
#[test]
fn a_resume_whose_draft_cannot_be_read_is_refused_and_keeps_the_callers_txn() {
    // 续写的前 8 次读：解析父目录 4 次 + 在目标目录里查同名 4 次；第 9 次起读回盘上现内容。
    for fail_at in [5u64, 9] {
        let tag = format!("读点 {fail_at}");

        // 续写 PUT。
        let mut f = mount_with_nested_dirs();
        let (r, held) = put_chunk(&mut f, b"SUB\0INNER\0NEW.BIN", 0, b"first", 0);
        assert_eq!((r, held), (Ok(()), 1));
        assert!(f.idle_flush(berry_sys::now_ns() + IDLE_NS));
        assert_eq!(f.mkdir(b"ELSE2"), Some(ST_OK)); // 顶走单簇缓存
        let (r0, _) = berry_sys::io_counts();
        let proc = berry_sys::spawn_process(false);
        berry_sys::set_read_fail_at(Some(r0 + fail_at));
        let got = f.stage_put(b"SUB\0INNER\0NEW.BIN", 5, b"tail", held, proc);
        berry_sys::set_read_fail_at(None);
        if got.is_none() {
            let _ = berry_sys::berry_handle_close(proc);
        }
        assert_eq!(stage_code(got), (ST_BAD, held), "续写 PUT、{tag}");
        assert!(f.idle_deadline().is_none(), "续写 PUT、{tag}：没开槽");
        // 盘好了照原样重试：底稿是落过盘的前半截。
        let (r, held2) = put_chunk(&mut f, b"SUB\0INNER\0NEW.BIN", 5, b"tail", held);
        assert_eq!(r, Ok(()), "续写 PUT、{tag}：重试");
        assert_eq!(f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 9, held2, 0), Some((ST_OK, 0)));
        assert_eq!(get_all(&mut f, b"SUB\0INNER\0NEW.BIN").as_deref(), Some(&b"firsttail"[..]));

        // 续写 TRUNC（同一把事务号来做截断落盘）。
        let mut f = mount_with_nested_dirs();
        let (r, held) = put_chunk(&mut f, b"SUB\0INNER\0NEW.BIN", 0, b"first", 0);
        assert_eq!((r, held), (Ok(()), 1));
        assert!(f.idle_flush(berry_sys::now_ns() + IDLE_NS));
        assert_eq!(f.mkdir(b"ELSE2"), Some(ST_OK));
        let (r0, _) = berry_sys::io_counts();
        berry_sys::set_read_fail_at(Some(r0 + fail_at));
        let got = f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 9, held, 0);
        berry_sys::set_read_fail_at(None);
        assert_eq!(got.unwrap_or((0xEE, 0xEE)), (ST_BAD, held), "续写 TRUNC、{tag}");
        assert_eq!(f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 9, held, 0), Some((ST_OK, 0)), "续写 TRUNC、{tag}：重试");
        assert_eq!(get_all(&mut f, b"SUB\0INNER\0NEW.BIN").as_deref(), Some(&b"first\0\0\0\0"[..]));
    }

    // 换目标撞上同名目录（新目标是个目录）：旧槽先落盘，新事务开不成——拒，事务号原样回。
    {
        let (mut f, _) = mount16();
        assert_eq!(f.mkdir(b"SUB"), Some(ST_OK));
        assert_eq!(f.mkdir(b"SUB\0INNER"), Some(ST_OK));
        assert_eq!(f.mkdir(b"SUB\0INNER\0D"), Some(ST_OK));
        let (r, held) = put_chunk(&mut f, b"OLD.BIN", 0, b"old", 0);
        assert_eq!((r, held), (Ok(()), 1));
        assert!(get_all(&mut f, b"DATA\0NOTE.TXT").is_some()); // 顶走单簇缓存
        assert_eq!(
            put_chunk(&mut f, b"SUB\0INNER\0D", 0, b"x", held),
            (Err(ST_BAD), held),
            "换目标撞上同名目录"
        );
        assert_eq!(read_file(&berry_sys::disk(), "OLD.BIN").as_deref(), Some(&b"old"[..]), "旧文件已落盘");
        assert!(f.idle_deadline().is_none(), "换目标撞上同名目录：没开槽");
    }

    // 续写撞上同名目录，而那一笔的落盘记录已被盖掉（记录表是 16 条的环）：无从判撞车，按类型
    // 冲突拒——事务号同样原样回。
    {
        let mut f = mount_with_nested_dirs();
        let (r, held) = put_chunk(&mut f, b"SUB\0INNER\0NEW.BIN", 0, b"first", 0);
        assert_eq!((r, held), (Ok(()), 1));
        assert!(f.idle_flush(berry_sys::now_ns() + IDLE_NS));
        for _ in 0..16 {
            // 再落 16 笔别的事务：第 1 笔的记录被盖掉。
            assert_eq!(put_chunk(&mut f, b"TMP.BIN", 0, b"t", 0).0, Ok(()));
            assert!(f.idle_flush(berry_sys::now_ns() + IDLE_NS));
        }
        assert_eq!(f.unlink(b"SUB\0INNER\0NEW.BIN", 0), Some(ST_OK));
        assert_eq!(f.mkdir(b"SUB\0INNER\0NEW.BIN"), Some(ST_OK));
        assert_eq!(f.mkdir(b"ELSE2"), Some(ST_OK)); // 顶走单簇缓存
        assert_eq!(
            put_chunk(&mut f, b"SUB\0INNER\0NEW.BIN", 5, b"tail", held),
            (Err(ST_BAD), held),
            "续写 PUT、记录已盖掉、目标成了目录"
        );
        assert_eq!(
            f.stage_trunc(b"SUB\0INNER\0NEW.BIN", 9, held, 0),
            Some((ST_BAD, held)),
            "续写 TRUNC、记录已盖掉、目标成了目录"
        );
        assert!(f.idle_deadline().is_none(), "记录已盖掉、目标成了目录：没开槽");
    }
}

// ————————————————————— 逐点穷举：每个动盘入口 × 每一次盘访问 —————————————————————

/// 穷举的场景：一个动盘入口的一次调用（盘面布局与目标见 [`build_entry`]）。
#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    MkdirRoot,
    MkdirSub,
    /// 父目录首簇已满（61 项 + 点项 + 终结标记 = 64 格）：再建一项要给父目录接一个清零簇。
    MkdirGrow,
    UnlinkRoot,
    UnlinkSub,
    /// 删空目录。
    RmdirRoot,
    RmdirSub,
    /// 子目录里新开一个写事务（只 PUT 不 TRUNC）：目标目录在盘上，要走查。
    PutNewSub,
    /// TRUNC 建新文件：零填到 5000 字节。
    TruncFreshRoot,
    TruncFreshSub,
    /// TRUNC 既有文件：零扩到 5 簇多 7 字节。
    TruncGrowRoot,
    /// TRUNC 既有文件：首簇是 FAT 第 0 扇区的最后一项（簇 255——它之前的空簇在盘上都标成了
    /// 坏簇），零扩到 3 簇多 7 字节——FAT 增量横跨两个扇区，一次落盘欠两个扇区的账。
    TruncGrowAcross,
    /// TRUNC 既有文件：截到 2 簇多 100 字节。
    TruncShrinkSub,
    /// 攒在槽里的事务（只 PUT 不 TRUNC）被闲置落盘。
    IdleFlushRoot,
    IdleFlushSub,
    // ---- 第二批（2026-12-10，承接 R47 笔记的覆盖边界）----
    /// 删一个 3 簇文件，首簇是 FAT 第 0 扇区的最后一项（簇 255；它之前的空簇在盘上都标成了
    /// 坏簇）——放链的 FAT 增量横跨两个扇区：一次落盘欠两个扇区的账。
    UnlinkAcross,
    /// 续写（读回底稿，根目录）：写者的事务已被闲置落盘、槽是空的，它带着原事务号回头在
    /// 文件尾上续一片——底稿要从盘上读回（`WAct::Resume`）。
    PutResumeRoot,
    /// 续写（读回底稿，子目录）：同上，外加父目录走查。
    PutResumeSub,
    /// 主人换目标：槽里是主人（活着）在 `OLD.BIN` 上的事务，它带着自己的事务号去 PUT
    /// `SUB\0NEW.BIN`——旧槽先落盘（一次调用里带着一次提交），再给新目标开事务
    /// （`WAct::Switch`）。
    PutSwitchSub,
    // ---- 第三批（2026-12-10，R54：换目标 / 回收的 TRUNC 那一臂进穷举）----
    /// 主人换目标的 TRUNC：槽里是主人（活着）在 `OLD.BIN` 上的事务，它带着自己的事务号去
    /// TRUNC `SUB\0NEW.BIN`（新文件，零填到 5000 字节）——旧槽先落盘，再对目标做 fresh
    /// 截断（`WAct::Switch`）。一次调用里有两段落盘：旧槽、新目标；回失败的那一次可能停在
    /// 中间那一步（[`Built::mid`]）。
    TruncSwitchSub,
    /// 死主人的残留被外人的 TRUNC 回收：槽里是已退出的写者在 `OLD.BIN` 上的事务，一个没带
    /// 事务号的外人 TRUNC `SUB\0NEW.BIN`——残留先落盘回收，再做 fresh 截断（`WAct::Reclaim`）。
    /// 同样是两段落盘。
    TruncReclaimSub,
}

const ALL_OPS: [Op; 21] = [
    Op::MkdirRoot,
    Op::MkdirSub,
    Op::MkdirGrow,
    Op::UnlinkRoot,
    Op::UnlinkSub,
    Op::RmdirRoot,
    Op::RmdirSub,
    Op::PutNewSub,
    Op::TruncFreshRoot,
    Op::TruncFreshSub,
    Op::TruncGrowRoot,
    Op::TruncGrowAcross,
    Op::TruncShrinkSub,
    Op::IdleFlushRoot,
    Op::IdleFlushSub,
    Op::UnlinkAcross,
    Op::PutResumeRoot,
    Op::PutResumeSub,
    Op::PutSwitchSub,
    Op::TruncSwitchSub,
    Op::TruncReclaimSub,
];

/// 一次调用里有两段落盘（先落旧槽、再对目标做截断）：回失败的那一次可能停在中间那一步
/// （[`Built::mid`]）——旧槽已落盘、新目标没动。不在操作后。
fn two_step(e: Op) -> bool {
    matches!(e, Op::TruncSwitchSub | Op::TruncReclaimSub)
}

/// 回失败的应答里的事务号对不对：原样回调用者带来的；两段落盘的场景有一类例外——旧槽
/// 已经落了盘的那几次，那一笔事务交出去了，应答回 0（`Fat::stage_trunc` 的换目标 / 回收
/// 分支）。没带的不许凭空发一个。
fn reply_held_ok(e: Op, held: u32, x: u32) -> bool {
    x == held || (two_step(e) && x == 0)
}

/// 删除类：目录项先落盘、放链的 FAT 后落盘——回失败的那一次可能已经生效。
fn is_unlink(e: Op) -> bool {
    matches!(
        e,
        Op::UnlinkRoot | Op::UnlinkSub | Op::RmdirRoot | Op::RmdirSub | Op::UnlinkAcross
    )
}

/// 回失败的那一次可能已经生效（盘面落在操作后也算对）：删除类；主人换目标——旧槽先落盘
/// 是它的语义，旧槽落成了、新目标没开成，这一次调用回失败而 `OLD.BIN` 已在盘上。
fn two_way(e: Op) -> bool {
    is_unlink(e) || e == Op::PutSwitchSub
}

/// 这次调用成功之后事务留在槽里（盘面不变，收尾那一步 TRUNC 才落盘）。
fn stages(e: Op) -> bool {
    matches!(
        e,
        Op::PutNewSub | Op::PutResumeRoot | Op::PutResumeSub | Op::PutSwitchSub
    )
}

/// 这次调用的目标（模型路径）。
fn target(e: Op) -> Vec<String> {
    let p = |n: &str| n.to_string();
    match e {
        Op::MkdirRoot => vec![p("NEWDIR")],
        Op::MkdirSub => vec![p("SUB"), p("NEWDIR")],
        Op::MkdirGrow => vec![p("GROW"), p("X")],
        Op::UnlinkRoot => vec![p("VICTIM.BIN")],
        Op::UnlinkSub => vec![p("SUB"), p("VICTIM.BIN")],
        Op::RmdirRoot => vec![p("EMPTY")],
        Op::RmdirSub => vec![p("SUB"), p("EMPTY")],
        Op::PutNewSub | Op::IdleFlushSub => vec![p("SUB"), p("STAGED.BIN")],
        Op::IdleFlushRoot => vec![p("STAGED.BIN")],
        Op::TruncFreshRoot => vec![p("FRESH.BIN")],
        Op::TruncFreshSub => vec![p("SUB"), p("FRESH.BIN")],
        Op::TruncGrowRoot => vec![p("TARGET.BIN")],
        Op::TruncGrowAcross => vec![p("ACROSS.BIN")],
        Op::TruncShrinkSub => vec![p("SUB"), p("TARGET.BIN")],
        Op::UnlinkAcross => vec![p("ACROSS.BIN")],
        Op::PutResumeRoot => vec![p("STAGED.BIN")],
        Op::PutResumeSub => vec![p("SUB"), p("STAGED.BIN")],
        Op::PutSwitchSub | Op::TruncSwitchSub | Op::TruncReclaimSub => vec![p("SUB"), p("NEW.BIN")],
    }
}

thread_local! {
    /// 挂载之后、动任何东西之前的盘面模型：每个场景都从同一张基准盘起，走查一次之后照抄
    /// （`TruncGrowAcross` 的盘多一段坏簇，走查出来的一样）。
    static BASE_MODEL: std::cell::RefCell<Option<Model>> = const { std::cell::RefCell::new(None) };
    /// 闲置落盘取过几次时刻（见 [`flush_idle`]）。
    static IDLE_TAPS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

fn base_model() -> Model {
    BASE_MODEL.with(|c| {
        c.borrow_mut()
            .get_or_insert_with(|| oracle_walk(&berry_sys::disk()).0)
            .clone()
    })
}

/// 到点落盘槽里的事务，回 true = 落成了。时刻逐次往后取（一次 60 个闲置间隔）：落盘失败之后的
/// 退避是按「传进来的时刻」往后推的（至多再推 8 个间隔），同一个时刻取第二次就不到点了。
fn flush_idle(f: &mut fat::Fat) -> bool {
    let tap = IDLE_TAPS.with(|t| {
        let n = t.get() + 1;
        t.set(n);
        n
    });
    f.idle_flush(berry_sys::now_ns() + tap * 60 * IDLE_NS)
}

struct Built {
    fat: Option<fat::Fat>,
    /// 这次调用之前的盘面模型。
    before: Model,
    /// 两段落盘的场景（[`two_step`]）停在中间那一步的盘面模型：旧槽已落盘、新目标还没动。
    /// 回失败的那一次补欠账之后可能停在这里（[`check_state`] 认的第三个落点）；其余场景没有。
    mid: Option<Model>,
    /// 这次调用成功之后的盘面模型（`PutNewSub` 的事务还在槽里：盘面不变）。
    after: Model,
    /// 挂载之后表里的句柄数：收尾之后须回到这个数（一次失败也没漏掉谁的句柄）。
    base: usize,
    /// 这次调用之前调用者攥着的事务号（0 = 没带）。被拒时应答里原样回它。
    held: u32,
    /// 这个场景里被替主人落过盘、生产代码该记进 `flushed` 的那一笔事务号（0 = 没有）：闲置
    /// 落盘的那一次、续写之前的第一段、被回收的旧槽（TRUNC）。换成了目标的 PUT 不配——换成了
    /// 应答里是新的号，旧号不记（生产代码明文的决定）。收尾之后核那一笔记还在——见
    /// [`Built::owner_returns`]。
    stale: u32,
}

/// 搭场景。模型按已知操作手写，不从盘面推（起点是基准盘的走查）。`evict` = 搭完再读一个
/// 别的文件，把单簇缓存从目录簇上顶走——目录只能走盘读，与「缓存里还留着目录」各走一遍。
fn build_entry(e: Op, evict: bool) -> Built {
    let (f, _) = if matches!(e, Op::TruncGrowAcross | Op::UnlinkAcross) {
        // 基准盘已占簇 2..=7：把 8..=254 标成坏簇段，下一个空簇就是 255。拿垫文件垫出同一个
        // 布局也行（247 簇：根目录 16 格放得下），但每个点重搭要写上千次盘、每次对账要把垫文件
        // 整件分片读回——两条测试慢好几倍；坏簇段零 IO、零内容，布局前提照样钉着（见下）。
        mount16_shaped(|d| mark_bad(d, 8..=254))
    } else {
        mount16()
    };
    // 挂载之后表里的句柄数（blk 端与挂载留下的那一个）：收尾之后须回到这个数。
    let base = berry_sys::handles().len();
    let mut fat = Some(f);
    let mut before: Model = base_model();
    let p = |n: &str| n.to_string();
    let sub = |n: &str| vec![p("SUB"), p(n)];
    let in_sub = matches!(
        e,
        Op::MkdirSub
            | Op::UnlinkSub
            | Op::RmdirSub
            | Op::PutNewSub
            | Op::TruncFreshSub
            | Op::TruncShrinkSub
            | Op::IdleFlushSub
            | Op::PutResumeSub
            | Op::PutSwitchSub
            | Op::TruncSwitchSub
            | Op::TruncReclaimSub
    );
    if in_sub {
        assert_eq!(fat.as_mut().unwrap().mkdir(b"SUB"), Some(ST_OK));
        before.insert(vec![p("SUB")], Node::Dir);
    }
    let body1 = pattern(100);
    let body3 = pattern(3 * 2048);
    let body4 = pattern(4 * 2048);
    let mut held = 0u32;
    let mut stale = 0u32;
    match e {
        Op::MkdirRoot | Op::MkdirSub | Op::PutNewSub
        | Op::TruncFreshRoot | Op::TruncFreshSub => {}
        Op::MkdirGrow => {
            assert_eq!(fat.as_mut().unwrap().mkdir(b"GROW"), Some(ST_OK));
            before.insert(vec![p("GROW")], Node::Dir);
            fill_bulk(&mut fat, &mut before, &[p("GROW")], 61);
        }
        Op::UnlinkRoot => {
            assert_eq!(put_file(fat.as_mut().unwrap(), b"VICTIM.BIN", &body3), (ST_OK, 0));
            before.insert(vec![p("VICTIM.BIN")], Node::File(body3.clone()));
        }
        Op::UnlinkSub => {
            assert_eq!(put_file(fat.as_mut().unwrap(), b"SUB\0VICTIM.BIN", &body3), (ST_OK, 0));
            before.insert(sub("VICTIM.BIN"), Node::File(body3));
        }
        Op::RmdirRoot => {
            assert_eq!(fat.as_mut().unwrap().mkdir(b"EMPTY"), Some(ST_OK));
            before.insert(vec![p("EMPTY")], Node::Dir);
        }
        Op::RmdirSub => {
            assert_eq!(fat.as_mut().unwrap().mkdir(b"SUB\0EMPTY"), Some(ST_OK));
            before.insert(sub("EMPTY"), Node::Dir);
        }
        Op::TruncGrowRoot => {
            assert_eq!(put_file(fat.as_mut().unwrap(), b"TARGET.BIN", &body4), (ST_OK, 0));
            before.insert(vec![p("TARGET.BIN")], Node::File(body4.clone()));
        }
        Op::TruncGrowAcross | Op::UnlinkAcross => {
            // 零扩的从 1 簇起；放链的删一个 3 簇文件（255、256、257）。
            let body = if e == Op::TruncGrowAcross { &body1 } else { &body3 };
            assert_eq!(put_file(fat.as_mut().unwrap(), b"ACROSS.BIN", body), (ST_OK, 0));
            before.insert(vec![p("ACROSS.BIN")], Node::File(body.clone()));
            // 布局是前提：FAT16 一扇区 256 项，簇 255 是第 0 扇区的最后一项，256 起在第 1 扇区。
            // 不落在 255，这个场景测的就不是跨扇区。
            let (_, ents) = oracle_walk(&berry_sys::disk());
            assert_eq!(ents[&target(e)].first, 255, "ACROSS.BIN 须落在簇 255");
        }
        Op::TruncShrinkSub => {
            assert_eq!(put_file(fat.as_mut().unwrap(), b"SUB\0TARGET.BIN", &body4), (ST_OK, 0));
            before.insert(sub("TARGET.BIN"), Node::File(body4.clone()));
        }
        Op::IdleFlushRoot | Op::IdleFlushSub => {
            let (r, x) = put_chunk(fat.as_mut().unwrap(), &wire_of(&target(e)), 0, b"staged", 0);
            assert_eq!((r, x != 0), (Ok(()), true));
            stale = x;
        }
        Op::PutResumeRoot | Op::PutResumeSub => {
            // 第一段写完被闲置落盘：盘上有它、槽空了，写者手里还攥着那一次的事务号。
            let (r, x) = put_chunk(fat.as_mut().unwrap(), &wire_of(&target(e)), 0, b"first", 0);
            assert_eq!((r, x != 0), (Ok(()), true));
            assert!(flush_idle(fat.as_mut().unwrap()), "续写场景：第一段须落过盘");
            before.insert(target(e), Node::File(b"first".to_vec()));
            held = x;
            stale = x;
        }
        Op::PutSwitchSub => {
            // 槽里是主人（活着的写者进程）在 OLD.BIN 上的事务，还没落盘。
            let (r, x) = put_chunk(fat.as_mut().unwrap(), b"OLD.BIN", 0, b"old", 0);
            assert_eq!((r, x != 0), (Ok(()), true));
            held = x;
        }
        Op::TruncSwitchSub | Op::TruncReclaimSub => {
            // 槽里是写者在 OLD.BIN 上的事务，还没落盘。换目标是主人自己来（攥着自己的
            // 事务号）；回收是主人已经退出、一个没带事务号的外人来。
            let owner = berry_sys::spawn_process(false);
            let x = match fat.as_mut().unwrap().stage_put(b"OLD.BIN", 0, b"old", 0, owner) {
                Some((StageRes::Staged, x)) => x,
                _ => panic!("{e:?}：搭场景——旧事务没进槽"),
            };
            if e == Op::TruncSwitchSub {
                held = x;
            } else {
                assert!(berry_sys::kill(owner), "{e:?}：搭场景——主人须已退出");
                stale = x;
            }
        }
    }
    if evict {
        assert!(get_all(fat.as_mut().unwrap(), b"DATA\0NOTE.TXT").is_some());
    }
    let mut after = before.clone();
    match e {
        Op::MkdirRoot | Op::MkdirSub | Op::MkdirGrow => {
            after.insert(target(e), Node::Dir);
        }
        Op::UnlinkRoot | Op::UnlinkSub | Op::RmdirRoot | Op::RmdirSub => {
            after.remove(&target(e));
        }
        Op::PutNewSub => {}
        Op::TruncFreshRoot | Op::TruncFreshSub => {
            after.insert(target(e), Node::File(vec![0u8; 5000]));
        }
        Op::TruncGrowRoot => {
            let mut grown = body4.clone();
            grown.resize(5 * 2048 + 7, 0);
            after.insert(target(e), Node::File(grown));
        }
        Op::TruncGrowAcross => {
            let mut grown = body1.clone();
            grown.resize(3 * 2048 + 7, 0);
            after.insert(target(e), Node::File(grown));
        }
        Op::TruncShrinkSub => {
            after.insert(target(e), Node::File(body4[..2 * 2048 + 100].to_vec()));
        }
        Op::IdleFlushRoot | Op::IdleFlushSub => {
            after.insert(target(e), Node::File(b"staged".to_vec()));
        }
        Op::UnlinkAcross => {
            after.remove(&target(e));
        }
        // 续写只进槽、盘面不变。
        Op::PutResumeRoot | Op::PutResumeSub => {}
        // 换目标：旧槽落了盘，新目标只在槽里。
        Op::PutSwitchSub => {
            after.insert(vec![p("OLD.BIN")], Node::File(b"old".to_vec()));
        }
        // 换目标 / 回收的 TRUNC：旧槽落了盘，新目标零填到 5000 字节（直接落盘，不进槽）。
        Op::TruncSwitchSub | Op::TruncReclaimSub => {
            after.insert(vec![p("OLD.BIN")], Node::File(b"old".to_vec()));
            after.insert(target(e), Node::File(vec![0u8; 5000]));
        }
    }
    // 中间那一步：只做了第一段（旧槽落盘），新目标还没动。
    let mid = two_step(e).then(|| {
        let mut mid = before.clone();
        mid.insert(vec![p("OLD.BIN")], Node::File(b"old".to_vec()));
        mid
    });
    Built { fat, before, mid, after, base, held, stale }
}

/// 做那次调用（`held` = 调用者攥着的事务号）。回 (状态码, 这次写之后调用者攥着的事务号)。
/// 闲置落盘落成了记 `ST_OK`。
fn call_entry(e: Op, f: &mut fat::Fat, held: u32) -> (u8, u32) {
    let w = wire_of(&target(e));
    let writer = || berry_sys::spawn_process(false);
    match e {
        Op::MkdirRoot | Op::MkdirSub | Op::MkdirGrow => (f.mkdir(&w).unwrap_or(0xEE), 0),
        Op::UnlinkRoot | Op::UnlinkSub | Op::RmdirRoot | Op::RmdirSub | Op::UnlinkAcross => {
            (f.unlink(&w, 0).unwrap_or(0xEE), 0)
        }
        Op::PutNewSub => stage_code(f.stage_put(&w, 0, b"staged", 0, writer())),
        Op::PutResumeRoot | Op::PutResumeSub => {
            stage_code(f.stage_put(&w, 5, b"tail", held, writer()))
        }
        Op::PutSwitchSub => stage_code(f.stage_put(&w, 0, b"new", held, writer())),
        Op::TruncFreshRoot | Op::TruncFreshSub => {
            f.stage_trunc(&w, 5000, 0, writer()).unwrap_or((0xEE, 0xEE))
        }
        Op::TruncGrowRoot => f
            .stage_trunc(&w, (5 * 2048 + 7) as u32, 0, writer())
            .unwrap_or((0xEE, 0xEE)),
        Op::TruncGrowAcross => f
            .stage_trunc(&w, (3 * 2048 + 7) as u32, 0, writer())
            .unwrap_or((0xEE, 0xEE)),
        Op::TruncShrinkSub => f
            .stage_trunc(&w, (2 * 2048 + 100) as u32, 0, writer())
            .unwrap_or((0xEE, 0xEE)),
        Op::TruncSwitchSub | Op::TruncReclaimSub => {
            f.stage_trunc(&w, 5000, held, writer()).unwrap_or((0xEE, 0xEE))
        }
        Op::IdleFlushRoot | Op::IdleFlushSub => (if flush_idle(f) { ST_OK } else { ST_BAD }, 0),
    }
}

/// 进槽的写事务收尾之后，目标在盘上的内容（[`stages`] 的场景）。
fn staged_body(e: Op) -> &'static [u8] {
    match e {
        Op::PutNewSub => b"staged",
        Op::PutResumeRoot | Op::PutResumeSub => b"firsttail",
        Op::PutSwitchSub => b"new",
        _ => panic!("{e:?}：这个场景的事务不进槽"),
    }
}

/// 重做并收尾之后的盘面模型（进槽的事务收尾才落盘）。
fn done_model(e: Op, after: &Model) -> Model {
    let mut done = after.clone();
    if stages(e) {
        done.insert(target(e), Node::File(staged_body(e).to_vec()));
    }
    done
}

/// 进槽的写事务收尾（主人带事务号 TRUNC 到现长落盘）：这一步之后盘面 == [`done_model`]。
fn finish_put(f: &mut fat::Fat, e: Op, x: u32, tag: &str) {
    assert_ne!(x, 0, "{tag}：开成的事务必有事务号");
    let len = staged_body(e).len() as u32;
    assert_eq!(
        f.stage_trunc(&wire_of(&target(e)), len, x, 0),
        Some((ST_OK, 0)),
        "{tag}：收尾"
    );
}

/// 盘好了，照原样重做那一次调用（`took` = 上一次虽然回失败、其实已经生效）。
fn redo_entry(e: Op, f: &mut fat::Fat, held: u32, took: bool, tag: &str) {
    if stages(e) {
        // 调用者照失败那次应答里的事务号重试（原样回的那个）。
        let (st, x) = call_entry(e, f, held);
        assert_eq!((st, x != 0), (ST_OK, true), "{tag}：重做");
        finish_put(f, e, x, tag);
        return;
    }
    let want = match e {
        Op::MkdirRoot | Op::MkdirSub | Op::MkdirGrow if took => ST_EXISTS,
        Op::UnlinkRoot | Op::UnlinkSub | Op::RmdirRoot | Op::RmdirSub | Op::UnlinkAcross
            if took =>
        {
            ST_NOENT
        }
        _ => ST_OK,
    };
    assert_eq!(call_entry(e, f, held).0, want, "{tag}：重做");
}

/// 盘好了之后盘面落在哪一步：操作前 / 操作后；两段落盘的场景另有中间那一步（[`Built::mid`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Land {
    Before,
    Mid,
    After,
}

/// 盘面 `d` 此刻须是一个完整状态：操作前或操作后二者之一（没有第三种撕裂态；两段落盘的
/// 场景另认中间那一步 `mid`），结构自洽、双 FAT 一致；`views` 时读面（STAT / GET / READDIR）
/// 与盘面逐项一致、STATFS 空闲数等于盘面真值。回落在哪一步。
fn check_state(
    fat: &mut Option<fat::Fat>,
    d: &[u8],
    before: &Model,
    mid: Option<&Model>,
    after: &Model,
    tag: &str,
    views: bool,
) -> Land {
    assert!(fat_mirrors_equal(d), "{tag}：两份 FAT 不一致");
    let (walked, ents) = oracle_walk(d);
    let structure = oracle_structure(d, &walked, &ents);
    assert!(structure.is_ok(), "{tag}：盘面结构不自洽——{structure:?}");
    let land = if walked == *before {
        Land::Before
    } else if walked == *after {
        Land::After
    } else if mid == Some(&walked) {
        Land::Mid
    } else {
        panic!("{tag}：盘面既不是操作前、也不是操作后的状态——{walked:?}")
    };
    if views {
        let mut report = Vec::new();
        check_views(fat, &walked, &mut report, tag);
        // `walked` 就是从 `d` 走查出来的，盘面与走查结果不必再对；只差 STATFS 的空闲数。
        if free_via_statfs(fat.as_mut().unwrap()) != free_clusters(d) as u32 {
            report.push(format!("{tag}：STATFS 空闲数与盘面不符"));
        }
        assert!(report.is_empty(), "{tag}：读面与盘面不一致——{}", report.join("；"));
    }
    land
}

/// 盘好了：盘面此刻的快照交 [`check_state`]。
fn check_whole(
    fat: &mut Option<fat::Fat>,
    before: &Model,
    mid: Option<&Model>,
    after: &Model,
    tag: &str,
    views: bool,
) -> Land {
    check_state(fat, &berry_sys::disk(), before, mid, after, tag, views)
}

/// 清故障之后：补欠账（补完不许再有欠账），盘面是一个完整状态。回落在哪一步。
fn whole_state(
    fat: &mut Option<fat::Fat>,
    before: &Model,
    mid: Option<&Model>,
    after: &Model,
    tag: &str,
    views: bool,
) -> Land {
    let _ = fat.as_mut().unwrap().settle_owed();
    assert!(!fat.as_mut().unwrap().settle_owed(), "{tag}：补完还有欠账");
    check_whole(fat, before, mid, after, tag, views)
}

impl Built {
    /// 那次调用之后清故障：补欠账，盘面是操作前 / 中间那一步 / 操作后之一。回落在哪一步。
    fn settle(&mut self, tag: &str, views: bool) -> Land {
        whole_state(&mut self.fat, &self.before, self.mid.as_ref(), &self.after, tag, views)
    }

    /// 重做之后清故障：盘面须是操作后 [`done_model`]，读面与盘面逐项一致。
    fn settle_done(&mut self, done: &Model, tag: &str) -> Land {
        whole_state(&mut self.fat, &self.before, self.mid.as_ref(), done, tag, true)
    }

    /// 被替主人落过盘的场景（[`Built::stale`] 非 0）收尾之后核一次那一笔记还在；其余场景不做。
    fn owner_returns(&mut self, e: Op, tag: &str) {
        if self.stale != 0 {
            flushed_owner_returns(self.fat.as_mut().unwrap(), e, self.stale, tag);
        }
    }
}

/// 被替主人落过盘的那一类场景收尾之后：那一笔记还在。别的写者把旧目标重写、落盘之后，旧事务
/// 的持有者（闲置落盘的写者、换目标的主人——被回收的「死主人」也可能其实活着）带着旧事务号
/// 回头续写，须回 `ST_CONFLICT`、盘上不动、不开槽。不记这一笔就拦不住：续出来是两家的半截
/// 拼成的一个文件。这一步会改盘面（旧目标被重写），所以放在最后一次 [`Built::settle_done`]
/// 之后。
fn flushed_owner_returns(f: &mut fat::Fat, e: Op, stale: u32, tag: &str) {
    let w = wire_of(&target(e));
    let old: &[u8] = if two_step(e) { b"OLD.BIN" } else { &w };
    // 别的写者（没带事务号）把旧目标重写一遍、落盘。
    let (r, other) = put_chunk(f, old, 0, b"other", 0);
    assert_eq!(r, Ok(()), "{tag}：别的写者重写旧目标");
    assert_eq!(f.stage_trunc(old, 5, other, 0), Some((ST_OK, 0)), "{tag}：重写落盘");
    assert_eq!(get_all(f, old).as_deref(), Some(&b"other"[..]), "{tag}：旧目标已被重写");
    // 旧事务的持有者带着旧事务号回来：它那一笔落盘之后有人重写过——撞车，不续。
    assert_eq!(
        put_chunk(f, old, 3, b"more", stale),
        (Err(ST_CONFLICT), 0),
        "{tag}：旧事务的持有者回头续写被重写过的旧目标，须回 ST_CONFLICT"
    );
    assert_eq!(get_all(f, old).as_deref(), Some(&b"other"[..]), "{tag}：盘上不动");
    assert!(f.idle_deadline().is_none(), "{tag}：没开槽");
}

/// 应答与落点对得上：调用者带了事务号、应答却回了 0 = 那一笔事务交出去了，清完故障之后
/// 盘面必停在中间那一步（旧槽已落盘、新目标没动）。别的应答不管落点。
fn cleared_xid_lands_mid(held: u32, x: u32, land: Land, tag: &str) {
    if held != 0 && x == 0 {
        assert_eq!(land, Land::Mid, "{tag}：应答的事务号回了 0，旧槽却没落盘");
    }
}

struct Fired {
    b: Built,
    /// 那次调用的 (状态码, 事务号)。
    out: (u8, u32),
    /// 那次调用用掉的 (读次数, 写次数)。
    io: (u64, u64),
}

/// 让第 `k` 次读（`is_read`）或写失败，做那次调用，清故障。`k` 排在整次调用的后面 = 没碰到。
fn fire(e: Op, evict: bool, is_read: bool, k: u64) -> Fired {
    let mut b = build_entry(e, evict);
    let (r0, w0) = berry_sys::io_counts();
    if is_read {
        berry_sys::set_read_fail_at(Some(r0 + k));
    } else {
        berry_sys::set_write_fail_at(Some(w0 + k));
    }
    let out = call_entry(e, b.fat.as_mut().unwrap(), b.held);
    berry_sys::set_read_fail_at(None);
    berry_sys::set_write_fail_at(None);
    let (r1, w1) = berry_sys::io_counts();
    Fired { b, out, io: (r1 - r0, w1 - w0) }
}

/// 无故障地做一遍，回这次调用的读 / 写次数（穷举的上界；量出来的数不进任何期望）。
fn io_of_entry(e: Op, evict: bool) -> (u64, u64) {
    let f = fire(e, evict, true, 1 << 40);
    assert_eq!(f.out.0, ST_OK, "{e:?}：无故障");
    f.io
}

fn tag_of(e: Op, evict: bool) -> String {
    format!("{e:?}{}", if evict { "（缓存已顶走）" } else { "" })
}

fn code_of(r: Result<(), u8>) -> u8 {
    r.err().unwrap_or(ST_OK)
}

/// 每个动盘入口、每一次盘读 / 盘写各坏一次（21 个场景 × 单簇缓存在 / 不在）：回失败的调用
/// 只许回 `ST_BAD`、应答里的事务号原样回调用者带来的（没带的不许凭空发一个；换目标 / 回收
/// 的 TRUNC 旧槽已落盘的那几次回 0——那一笔事务交出去了）；补欠账之后盘面是操作前 / 操作后
/// 二者之一（没有第三种撕裂态），结构自洽、双 FAT 一致；建目录 / 截断 / 落盘 / 续写回失败的
/// 就是没生效（回到操作前；换目标 / 回收的 TRUNC 至多停在中间那一步——旧槽已落盘、新目标
/// 没动，应答的事务号回了 0 的必停在这一步），删除类与换目标的 PUT 两可；重做一次必到操作后；
/// 句柄还干净。读面（STAT / GET / READDIR）与盘面逐项一致——槽里还留着事务的那几次除外
/// （读面见得到它、盘面还没它）。被替主人落过盘的场景（闲置落盘、续写、回收的 TRUNC）收尾之后
/// 再走一步「旧事务的持有者回头」：别的写者重写旧目标之后，它带旧事务号来续写须回
/// `ST_CONFLICT`、盘上不动。
#[test]
fn every_mutating_entry_survives_a_fault_at_every_disk_access_and_settles_to_one_whole_state() {
    for e in ALL_OPS {
        for evict in [false, true] {
            let tag0 = tag_of(e, evict);
            // 量出来的数不进任何期望：两段落盘的场景回失败几次、其中停在中间那一步几次。
            let (mut fails, mut mids, mut cleared) = (0u32, 0u32, 0u32);
            // 无故障地走一遍：核手写的操作后模型；顺带量这次调用的读 / 写次数。
            let (reads, writes) = {
                let mut b = build_entry(e, evict);
                let (r0, w0) = berry_sys::io_counts();
                let (st, x) = call_entry(e, b.fat.as_mut().unwrap(), b.held);
                let (r1, w1) = berry_sys::io_counts();
                assert_eq!((st, x != 0), (ST_OK, stages(e)), "{tag0}：无故障");
                if stages(e) {
                    // 开成的是一个新事务号（续写换发），不与调用者带来的那个相同。
                    assert_ne!(x, b.held, "{tag0}：开成的事务号须是新的");
                    finish_put(b.fat.as_mut().unwrap(), e, x, &tag0);
                }
                let done = done_model(e, &b.after);
                assert_eq!(b.settle_done(&done, &tag0), Land::After, "{tag0}：无故障时须落在操作后");
                b.owner_returns(e, &tag0);
                assert_eq!(berry_sys::handles().len(), b.base, "{tag0}：句柄");
                (r1 - r0, w1 - w0)
            };
            for (is_read, n) in [(true, reads), (false, writes)] {
                let what = if is_read { "读点" } else { "写点" };
                for k in 1..=n + 1 {
                    let tag = format!("{tag0} {what} {k}");
                    let mut f = fire(e, evict, is_read, k);
                    let (st, x) = f.out;
                    if st == ST_OK {
                        // 这个点排在整次调用之后（没碰到）。故障点须真的没走到。
                        let used = if is_read { f.io.0 } else { f.io.1 };
                        assert!(used < k, "{tag}：一次失败的盘访问被吞了，调用照回成功");
                        continue;
                    }
                    assert_eq!(st, ST_BAD, "{tag}：盘访问失败只许回 ST_BAD");
                    assert!(
                        reply_held_ok(e, f.b.held, x),
                        "{tag}：被拒时应答里的事务号须原样回调用者带来的（没带的不许凭空发一个；换目标 / 回收的 TRUNC 旧槽已落盘的回 0）——回了 {x}"
                    );
                    // 事务还在槽里（闲置落盘失败、换目标没换成）：读面见得到它——这一步只对盘面。
                    let views = f.b.fat.as_mut().unwrap().idle_deadline().is_none();
                    let land = f.b.settle(&tag, views);
                    let took = land == Land::After;
                    if !two_way(e) {
                        assert_ne!(land, Land::After, "{tag}：回失败的调用补欠账之后不许落在操作后");
                    }
                    fails += 1;
                    if land == Land::Mid {
                        mids += 1;
                    }
                    if f.b.held != 0 && x == 0 {
                        cleared += 1;
                        // 应答把调用者带来的事务号清成了 0 = 旧事务交出去了：它就必定已经在盘上。
                        assert_eq!(land, Land::Mid, "{tag}：应答的事务号回了 0，旧槽却没落盘");
                    }
                    redo_entry(e, f.b.fat.as_mut().unwrap(), f.b.held, took, &tag);
                    let done = done_model(e, &f.b.after);
                    let tag2 = format!("{tag}（重做后）");
                    assert_eq!(f.b.settle_done(&done, &tag2), Land::After, "{tag2}：须落在操作后");
                    f.b.owner_returns(e, &tag);
                    assert_eq!(berry_sys::handles().len(), f.b.base, "{tag}：句柄没还干净");
                }
            }
            if two_step(e) {
                println!(
                    "{tag0}：读 {reads} / 写 {writes}，回失败 {fails} 次，停在中间那一步 {mids} 次（应答清了事务号的 {cleared} 次）"
                );
            }
        }
    }
}

/// 补欠账那一轮自己撞上故障（每一种「操作失败之后留有欠账」的残留 × 补的时候每一次读 / 写）：
/// 碰到了必回「没补成」且不丢账——清故障后一次补齐、盘面是一个完整状态、重做落到操作后。
/// 同一批残留没补上的时候，六个动盘入口一律被拒、盘面一个字节不动——不论欠的是哪一类账。
/// 排在调用里的故障点一个不漏：碰到了的调用必回 `ST_BAD`（不因它没留欠账就跳过）；调用者带了
/// 事务号、应答却回了 0 的，清完故障盘面必停在中间那一步——留没留欠账都一样。重做落在操作后
/// 之后同样走一步「旧事务的持有者回头」（同第一条）。
#[test]
fn a_fault_during_the_settle_loses_no_record_and_no_write_lands_on_any_kind_of_residue() {
    for e in ALL_OPS {
        for evict in [false, true] {
            let tag0 = tag_of(e, evict);
            let (reads, writes) = io_of_entry(e, evict);
            for (is_read, n) in [(true, reads), (false, writes)] {
                let what = if is_read { "读点" } else { "写点" };
                for k in 1..=n {
                    let tag = format!("{tag0} {what} {k}");
                    // 这个点排在这次调用里面，故障点一定碰到：碰到了必回 ST_BAD。回成功的 =
                    // 失败被吞了，不许在这里被当成「没有这个点位」溜过去。
                    // 然后看这次失败留下欠账没有；没故障时补欠账要走几次读 / 写。
                    let mut f = fire(e, evict, is_read, k);
                    assert_eq!(f.out.0, ST_BAD, "{tag}：碰到了故障点，调用却回了 {:?}", f.out);
                    let (r0, w0) = berry_sys::io_counts();
                    let owed = f.b.fat.as_mut().unwrap().settle_owed();
                    let (r1, w1) = berry_sys::io_counts();
                    let (rs, ws) = (r1 - r0, w1 - w0);
                    if !owed {
                        // 没留欠账的失败（事务还在槽里）：没有账可补，这里只核应答与落点对得上。
                        let views = f.b.fat.as_mut().unwrap().idle_deadline().is_none();
                        let land = f.b.settle(&tag, views);
                        cleared_xid_lands_mid(f.b.held, f.out.1, land, &tag);
                        continue;
                    }

                    // ① 欠账在、没补：六个动盘入口全拒，盘面不动。每个调用之前重新武装「下一次
                    //    写失败」——每一类欠账的补齐都要至少一次写，所以一定补不上。
                    {
                        let mut f = fire(e, evict, is_read, k);
                        assert!(
                            f.out.0 == ST_BAD && reply_held_ok(e, f.b.held, f.out.1),
                            "{tag}：回的是 {:?}（须 ST_BAD，事务号原样回）",
                            f.out
                        );
                        let residue = berry_sys::disk();
                        let handles_before = berry_sys::handles().len();
                        let mut got: Vec<(u8, u32)> = Vec::new();
                        let mut refusing = |op: &mut dyn FnMut(&mut fat::Fat)| {
                            let (_, w) = berry_sys::io_counts();
                            berry_sys::set_write_fail_at(Some(w + 1));
                            op(f.b.fat.as_mut().unwrap());
                            berry_sys::set_write_fail_at(None);
                        };
                        refusing(&mut |f| {
                            let (r, now) = put_chunk(f, b"DATA\0NEW.BIN", 0, b"x", 0);
                            got.push((code_of(r), now));
                        });
                        refusing(&mut |f| {
                            let (r, now) = put_chunk(f, b"DATA\0NEW.BIN", 5, b"tail", 0);
                            got.push((code_of(r), now));
                        });
                        refusing(&mut |f| {
                            got.push(f.stage_trunc(b"DATA\0NEW.BIN", 0, 77, 0).unwrap_or((0xEE, 77)));
                        });
                        refusing(&mut |f| got.push((f.mkdir(b"OTHERDIR").unwrap_or(0xEE), 0)));
                        refusing(&mut |f| got.push((f.unlink(b"HELLO.TXT", 0).unwrap_or(0xEE), 0)));
                        refusing(&mut |f| got.push((if flush_idle(f) { ST_OK } else { ST_BAD }, 0)));
                        drop(refusing);
                        assert_eq!(
                            got,
                            vec![(ST_BAD, 0), (ST_BAD, 0), (ST_BAD, 77), (ST_BAD, 0), (ST_BAD, 0), (ST_BAD, 0)],
                            "{tag}：欠账没补上时任何动盘的调用都得被拒（事务号原样回）"
                        );
                        assert_eq!(berry_sys::disk(), residue, "{tag}：被拒的调用动了盘");
                        assert_eq!(berry_sys::handles().len(), handles_before, "{tag}：被拒的调用漏了句柄");
                        let land = f.b.settle(&tag, false);
                        if !two_way(e) {
                            assert_ne!(land, Land::After, "{tag}：补欠账之后不许落在操作后");
                        }
                        cleared_xid_lands_mid(f.b.held, f.out.1, land, &tag);
                    }

                    // ② 补欠账的途中再坏一次：每一次读、每一次写各试一遍。
                    for (is_read2, m) in [(true, rs), (false, ws)] {
                        let what2 = if is_read2 { "读点" } else { "写点" };
                        for j in 1..=m + 1 {
                            let tag = format!("{tag}→补欠账 {what2} {j}");
                            let mut f = fire(e, evict, is_read, k);
                            assert_eq!(f.out.0, ST_BAD, "{tag}");
                            let (r0, w0) = berry_sys::io_counts();
                            if is_read2 {
                                berry_sys::set_read_fail_at(Some(r0 + j));
                            } else {
                                berry_sys::set_write_fail_at(Some(w0 + j));
                            }
                            let settled = f.b.fat.as_mut().unwrap().settle_owed();
                            berry_sys::set_read_fail_at(None);
                            berry_sys::set_write_fail_at(None);
                            assert_eq!(settled, j > m, "{tag}：碰到了故障点必回「没补成」，没碰到必补成");
                            // 槽里还留着事务（闲置落盘失败、换目标没换成）的那几次只对盘面。
                            let views = f.b.fat.as_mut().unwrap().idle_deadline().is_none();
                            let land = f.b.settle(&tag, views);
                            let took = land == Land::After;
                            if !two_way(e) {
                                assert_ne!(land, Land::After, "{tag}：补欠账之后不许落在操作后");
                            }
                            redo_entry(e, f.b.fat.as_mut().unwrap(), f.b.held, took, &tag);
                            let done = done_model(e, &f.b.after);
                            let tag2 = format!("{tag}（重做后）");
                            assert_eq!(f.b.settle_done(&done, &tag2), Land::After, "{tag2}：须落在操作后");
                            f.b.owner_returns(e, &tag);
                            assert_eq!(berry_sys::handles().len(), f.b.base, "{tag}：句柄没还干净");
                        }
                    }
                }
            }
        }
    }
}
