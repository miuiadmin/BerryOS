//! `0x84 telemetry_open` op=8（klog 跟随读 V2——16 核全域）回包的消费侧：
//! 头之后是 16 段环字节（CPU 0..15 的 `n[i]` 字节，按 CPU 序），头里回填
//! `pos[i]`、`n[i]`、`gap`。本件只做字节形制与喂面；系统调用、锁类、
//! `read_since` 都在内核车道，单源的 op 号与头长常量在 berry-telface（内核车道）。
//!
//! 头的字段表：`cur[16] u64, pos[16] u64, gap u32, n[16] u32, rsv u32`
//! ——两个 128B 数组加一个 4B 位图、一个 64B 数组与一个 4B 保留，共 **328** 字节。
//! 本件以字段表为准（[`FOLLOW_V2_HDR_BYTES`] 编译期钉板），头长最终以
//! berry-telface 的单源为准，差一改常量。
//!
//! 读法与 op=5 同构：调用方首次 `cur[i]` 填 0（内核从环尾最新处起给），之后
//! 填上次实读末尾 `cur[i]`；回包 16 段各喂 [`Face::feed`]，半行由面留存续拼；
//! `gap` 置位表示对应 CPU 的游标落后超过环长、内核改从最老一条起给。
//!
//! 消费侧缓冲不必一次装满 16 环（256KiB）——内核按 `len` 逐 CPU 写到装不下
//! 为止，头里的 `n[i]` 与 `pos[i]` 如实回填；装不下的 CPU 本轮 `n=0`、游标
//! 不动，下一轮续读。guifbd 的 4MiB 静态堆给本面的保留额是 256KiB，实际
//! 缓冲取 128KiB（8 核一轮），多轮收敛。

use crate::face::{Delta, Face};

/// V2 环数（16 核全域）。
pub const FOLLOW_V2_CPUS: usize = 16;

/// V2 头字节数（字段表之和，编译期钉板）。
pub const FOLLOW_V2_HDR_BYTES: usize = 328;

/// V2 回包头（小端；`#[repr(C)]` 自然对齐恰 328 字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct FollowHdrV2 {
    /// 调用方填：CPU 0..15 环游标；回包为本轮实读末尾。
    pub cur: [u64; FOLLOW_V2_CPUS],
    /// 内核回填：CPU 0..15 环的写位快照，可能超过本轮实读末尾。
    pub pos: [u64; FOLLOW_V2_CPUS],
    /// 内核回填：游标落后超过环长的位图（bit i = 第 i 环）。
    pub gap: u32,
    /// 内核回填：CPU 0..15 段字节数。
    pub n: [u32; FOLLOW_V2_CPUS],
    /// 保留零。
    pub rsv: u32,
}

const _: () = assert!(core::mem::size_of::<FollowHdrV2>() == FOLLOW_V2_HDR_BYTES);
const _: () = assert!(core::mem::offset_of!(FollowHdrV2, cur) == 0);
const _: () = assert!(core::mem::offset_of!(FollowHdrV2, pos) == 128);
const _: () = assert!(core::mem::offset_of!(FollowHdrV2, gap) == 256);
const _: () = assert!(core::mem::offset_of!(FollowHdrV2, n) == 260);
const _: () = assert!(core::mem::offset_of!(FollowHdrV2, rsv) == 324);

impl FollowHdrV2 {
    /// 造一份请求头：`cur` 之外全零。
    pub fn request(cur: [u64; FOLLOW_V2_CPUS]) -> FollowHdrV2 {
        FollowHdrV2 { cur, ..FollowHdrV2::default() }
    }

    /// `cur` 才是实读末尾；使用 `pos` 会跳过缓冲装不下的后半段。
    pub fn next_cursors(&self) -> [u64; FOLLOW_V2_CPUS] {
        self.cur
    }

    /// 从回包前 328 字节解头；不够长返回 `None`（内核 `-EINVAL` 面之外的自保）。
    pub fn parse(buf: &[u8]) -> Option<FollowHdrV2> {
        if buf.len() < FOLLOW_V2_HDR_BYTES {
            return None;
        }
        let u64at = |o: usize| u64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
        let u32at = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
        let mut cur = [0u64; FOLLOW_V2_CPUS];
        let mut pos = [0u64; FOLLOW_V2_CPUS];
        let mut n = [0u32; FOLLOW_V2_CPUS];
        for i in 0..FOLLOW_V2_CPUS {
            cur[i] = u64at(i * 8);
            pos[i] = u64at(128 + i * 8);
            n[i] = u32at(260 + i * 4);
        }
        Some(FollowHdrV2 {
            cur,
            pos,
            gap: u32at(256),
            n,
            rsv: u32at(324),
        })
    }

    /// 写成请求字节（小端 328 字节）。
    pub fn to_bytes(&self) -> [u8; FOLLOW_V2_HDR_BYTES] {
        let mut b = [0u8; FOLLOW_V2_HDR_BYTES];
        for i in 0..FOLLOW_V2_CPUS {
            b[i * 8..i * 8 + 8].copy_from_slice(&self.cur[i].to_le_bytes());
            b[128 + i * 8..128 + i * 8 + 8].copy_from_slice(&self.pos[i].to_le_bytes());
            b[260 + i * 4..260 + i * 4 + 4].copy_from_slice(&self.n[i].to_le_bytes());
        }
        b[256..260].copy_from_slice(&self.gap.to_le_bytes());
        b[324..328].copy_from_slice(&self.rsv.to_le_bytes());
        b
    }
}

/// 回包里第 `cpu`（0..=15）段；长度与头里的 `n[i]` 对不上返回 `None`。
///
/// 段按 CPU 序紧排在头后：`off = 328 + Σ_{j<cpu} n[j]`。
pub fn segment_v2<'a>(buf: &'a [u8], hdr: &FollowHdrV2, cpu: usize) -> Option<&'a [u8]> {
    if cpu >= FOLLOW_V2_CPUS {
        return None;
    }
    let mut off = FOLLOW_V2_HDR_BYTES;
    for j in 0..cpu {
        off = off.checked_add(hdr.n[j] as usize)?;
    }
    let n = hdr.n[cpu] as usize;
    let end = off.checked_add(n)?;
    if end > buf.len() {
        return None;
    }
    Some(&buf[off..end])
}

/// 合并两份 [`Delta`]（16 段逐段累加用；计数饱和、脏区取并集）。
fn merge_delta(a: Delta, b: Delta) -> Delta {
    let (y0, y1) = match (a.dirty(), b.dirty()) {
        (None, None) => (1, 0),
        (Some(x), None) => x,
        (None, Some(y)) => y,
        (Some(x), Some(y)) => (x.0.min(y.0), x.1.max(y.1)),
    };
    Delta {
        new_rows: a.new_rows.saturating_add(b.new_rows),
        scrolled: a.scrolled.saturating_add(b.scrolled),
        dirty_y0: y0,
        dirty_y1: y1,
        hidden: a.hidden.saturating_add(b.hidden),
        lines: a.lines.saturating_add(b.lines),
    }
}

/// 把回包按 CPU 序（0..15 段）喂进面；头解不出或任一段长与头不符返回
/// `None`、一个字节都不喂（宁可不画也不把错位的字节当行）。
///
/// 16 段的增量逐段合并；任一段坏即整包拒收（与 op=5 消费侧同律）。
pub fn feed_follow_v2(face: &mut Face, buf: &[u8]) -> Option<(Delta, FollowHdrV2)> {
    feed_with_prefix(face, buf, None)
}

/// 首字节和 32 字节重合区。
pub const PREFIX_BYTES: usize = 33;

/// op=8 的 0 游标直接跳到环尾。初始游标 1 时，从已核对的 op=0 前缀补首字节。
/// 先验证全部段；有缺口、已回绕或未匹配时，沿用原跟读内容。
pub fn feed_with_prefix(
    face: &mut Face, buf: &[u8], first: Option<&[u8; PREFIX_BYTES]>,
) -> Option<(Delta, FollowHdrV2)> {
    let hdr = FollowHdrV2::parse(buf)?;
    // 先校验全 16 段总长都在缓冲界内且不溢出：任一段越界则一个字节都不喂（与 op=5 同律）。
    let mut total = FOLLOW_V2_HDR_BYTES;
    for &len in &hdr.n {
        total = total.checked_add(len as usize)?;
    }
    if total > buf.len() {
        return None;
    }
    let mut merged = Delta::default();
    if let Some(snapshot) = first {
        let cpu0 = segment_v2(buf, &hdr, 0)?;
        if hdr.gap & 1 == 0 && hdr.pos[0] <= 16 * 1024 && hdr.cur[0] == cpu0.len() as u64 + 1
            && hdr.cur[0] <= hdr.pos[0] && cpu0.starts_with(&snapshot[1..])
        {
            merged = face.feed(&snapshot[..1]);
        }
    }
    let mut off = FOLLOW_V2_HDR_BYTES;
    for &len in &hdr.n {
        let end = off + len as usize;
        let d = face.feed(&buf[off..end]);
        merged = merge_delta(merged, d);
        off = end;
    }
    Some((merged, hdr))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 头形制：字段表 328 字节、小端、往返；偏移钉板。
    #[test]
    fn hdr_v2_layout_roundtrip() {
        let mut cur = [0u64; FOLLOW_V2_CPUS];
        let mut pos = [0u64; FOLLOW_V2_CPUS];
        let mut n = [0u32; FOLLOW_V2_CPUS];
        for i in 0..FOLLOW_V2_CPUS {
            cur[i] = 0x1111_0000_0000_0000u64 + i as u64;
            pos[i] = 0x2222_0000_0000_0000u64 + i as u64;
            n[i] = 0x0300_0000u32 + i as u32;
        }
        let h = FollowHdrV2 { cur, pos, gap: 0b1010_1010_1010_1010, n, rsv: 0 };
        let b = h.to_bytes();
        assert_eq!(b.len(), 328);
        assert_eq!(&b[0..8], &cur[0].to_le_bytes());
        assert_eq!(&b[120..128], &cur[15].to_le_bytes());
        assert_eq!(&b[128..136], &pos[0].to_le_bytes());
        assert_eq!(&b[248..256], &pos[15].to_le_bytes());
        assert_eq!(&b[256..260], &0b1010_1010_1010_1010u32.to_le_bytes());
        assert_eq!(&b[260..264], &n[0].to_le_bytes());
        assert_eq!(&b[316..320], &n[14].to_le_bytes());
        assert_eq!(&b[320..324], &n[15].to_le_bytes());
        assert_eq!(&b[324..328], &0u32.to_le_bytes());
        assert_eq!(FollowHdrV2::parse(&b), Some(h));
        assert_eq!(FollowHdrV2::parse(&b[..327]), None);
        let want = FollowHdrV2 { cur, ..FollowHdrV2::default() };
        assert_eq!(FollowHdrV2::request(cur), want);
        assert_eq!(h.next_cursors(), cur);
    }

    #[test]
    fn first_byte_requires_matching_snapshot_and_valid_segments() {
        let text = b"Boot log line with a stable prefix for matching\n";
        let snapshot: &[u8; PREFIX_BYTES] = text[..PREFIX_BYTES].try_into().unwrap();
        let mut h = FollowHdrV2::default();
        h.n[0] = (text.len() - 1) as u32;
        h.cur[0] = text.len() as u64;
        h.pos[0] = h.cur[0];
        h.cur[1] = 7;
        h.pos[1] = 100;
        for case in 0..6 {
            let mut hdr = h;
            let mut prefix = *snapshot;
            match case {
                1 => prefix[8] ^= 1,
                2 => hdr.gap = 1,
                3 => hdr.pos[0] = 16385,
                4 => hdr.cur[0] -= 1,
                5 => hdr.n[15] = 1,
                _ => {}
            }
            let mut bytes = hdr.to_bytes().to_vec();
            bytes.extend_from_slice(&text[1..]);
            let mut face = Face::new(80, 1, 4).unwrap();
            let result = feed_with_prefix(&mut face, &bytes, Some(&prefix));
            if case == 5 {
                assert!(result.is_none());
                assert_eq!((face.ring_len(), face.pending()), (0, 0));
            } else {
                let (d, got) = result.unwrap();
                assert_eq!((d.new_rows, got.next_cursors()[1]), (1, 7));
                assert_eq!(face.row(0).cells(), &text[usize::from(case != 0)..text.len()-1]);
            }
        }
    }

    /// 段切分：按 CPU 序、长度按头、不符返 None；加法溢出也只返 None。
    #[test]
    fn segments_v2_follow_header() {
        let mut buf = FollowHdrV2::request([0; FOLLOW_V2_CPUS]).to_bytes().to_vec();
        buf.extend_from_slice(b"abc\n");
        buf.extend_from_slice(b"de\nf");
        let mut h = FollowHdrV2::parse(&buf).unwrap();
        h.n[0] = 4;
        h.n[1] = 4;
        assert_eq!(segment_v2(&buf, &h, 0), Some(&b"abc\n"[..]));
        assert_eq!(segment_v2(&buf, &h, 1), Some(&b"de\nf"[..]));
        assert_eq!(segment_v2(&buf, &h, 2), Some(&b""[..]));
        assert_eq!(segment_v2(&buf, &h, 15), Some(&b""[..]));
        assert_eq!(segment_v2(&buf, &h, 16), None);
        h.n[1] = 5;
        assert_eq!(segment_v2(&buf, &h, 1), None, "段长越过缓冲");
        h.n[0] = u32::MAX;
        assert_eq!(segment_v2(&buf, &h, 1), None, "加法溢出也只返 None");
    }

    /// 喂面：16 段各喂、增量合并；首段半行由第二段续上；坏包一个字节都不喂。
    #[test]
    fn feed_follow_v2_merges_and_rejects() {
        let mut buf = FollowHdrV2::request([0; FOLLOW_V2_CPUS]).to_bytes().to_vec();
        buf.extend_from_slice(b"KVA ok\nhalf");
        buf.extend_from_slice(b"\nplain\n");
        let mut h = FollowHdrV2::parse(&buf).unwrap();
        h.n[0] = 11;
        h.n[1] = 7;
        buf[..328].copy_from_slice(&h.to_bytes());
        let mut face = Face::new(20, 10, 16).unwrap();
        let (d, got) = feed_follow_v2(&mut face, &buf).unwrap();
        assert_eq!(got, h);
        assert_eq!((d.new_rows, d.lines, d.scrolled), (3, 3, 0));
        assert_eq!(d.dirty(), Some((0, 2)));
        assert_eq!(face.pending(), 0);
        // 坏包：头长不够、段长不符——都 None 且面不动。
        let before = face.ring_len();
        assert!(feed_follow_v2(&mut face, &buf[..300]).is_none());
        let mut bad = buf.clone();
        bad[260..264].copy_from_slice(&99u32.to_le_bytes());
        assert!(feed_follow_v2(&mut face, &bad).is_none());
        assert_eq!(face.ring_len(), before);
        // 滚动合并：屏 3 行、来 4 行 → scrolled 1、整幅脏。
        let mut buf = FollowHdrV2::request([0; FOLLOW_V2_CPUS]).to_bytes().to_vec();
        buf.extend_from_slice(b"a\nb\n");
        buf.extend_from_slice(b"c\nd\n");
        let mut h = FollowHdrV2::parse(&buf).unwrap();
        h.n[0] = 4;
        h.n[1] = 4;
        buf[..328].copy_from_slice(&h.to_bytes());
        let mut face = Face::new(8, 3, 16).unwrap();
        let (d, _) = feed_follow_v2(&mut face, &buf).unwrap();
        assert_eq!((d.new_rows, d.scrolled, d.dirty()), (4, 1, Some((0, 2))));
        // 16 段都无新行：脏区空。
        let buf = FollowHdrV2::request([0; FOLLOW_V2_CPUS]).to_bytes().to_vec();
        let (d, _) = feed_follow_v2(&mut face, &buf).unwrap();
        assert_eq!(d, Delta::default());
        // 首段空、次段有行：脏区只取次段（空区间的 1 > 0 不能参与 min/max）。
        let mut buf = FollowHdrV2::request([0; FOLLOW_V2_CPUS]).to_bytes().to_vec();
        buf.extend_from_slice(b"x\n");
        let mut h = FollowHdrV2::parse(&buf).unwrap();
        h.n[1] = 2;
        buf[..328].copy_from_slice(&h.to_bytes());
        let mut face = Face::new(8, 3, 16).unwrap();
        let (d, _) = feed_follow_v2(&mut face, &buf).unwrap();
        assert_eq!((d.new_rows, d.dirty()), (1, Some((0, 0))));
    }

    /// 原子拒收：前面 CPU 段合法、后面 CPU 段越界或加法溢出时，一个字节都不喂进面。
    #[test]
    fn feed_follow_v2_bad_later_cpu_mutates_nothing() {
        let mut face = Face::new(20, 10, 16).unwrap();
        let mut buf = FollowHdrV2::request([0; FOLLOW_V2_CPUS]).to_bytes().to_vec();
        buf.extend_from_slice(b"vblk: ok\nhalf");
        // cpu 0 合法（13B，含一条完整行和 4B 半行），cpu 1 声称 5B 但缓冲已到尾。
        let mut h = FollowHdrV2::parse(&buf).unwrap();
        h.n[0] = 13;
        h.n[1] = 5;
        buf[..328].copy_from_slice(&h.to_bytes());
        assert!(feed_follow_v2(&mut face, &buf).is_none());
        assert_eq!(
            (face.ring_len(), face.total_lines(), face.pending(), face.last_svc()),
            (0, 0, 0, &b""[..]),
            "cpu 1 越界时 cpu 0 的字节不得已落面"
        );
        // cpu 15 溢出（u32::MAX）：同样一个字节都不喂。
        h.n[1] = 0;
        h.n[15] = u32::MAX;
        buf[..328].copy_from_slice(&h.to_bytes());
        assert!(feed_follow_v2(&mut face, &buf).is_none());
        assert_eq!(
            (face.ring_len(), face.total_lines(), face.pending(), face.last_svc()),
            (0, 0, 0, &b""[..]),
            "cpu 15 溢出时前 15 个 CPU 的字节不得已落面"
        );
    }
}
