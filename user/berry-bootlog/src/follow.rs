//! `0x84 telemetry_open` op=5（klog 跟随读）回包的消费侧（契约 §6.2、设计稿 §3.2）：
//! 头之后是两段环字节（CPU 0 的 `n0` 字节、CPU 1 的 `n1` 字节，按 CPU 序），头里
//! 回填 `pos*`、`n*`、`gap`。本件只做字节形制与喂面；系统调用、锁类、`read_since`
//! 都在内核车道，单源的 op 号与头长常量在 berry-telface（内核车道）。
//!
//! 头的字段表：`cur0 u64, cur1 u64, pos0 u64, pos1 u64, gap u32, n0 u32, n1 u32, rsv u32`
//! ——四个 u64 加四个 u32 是 **48** 字节。契约 §6.2 与设计稿 §3.2 都写「头 40 字节
//! `KLOG_FOLLOW_HDR = 40`」，与自己的字段表对不上（算错）；本件以字段表为准
//! （[`FOLLOW_HDR_BYTES`] 编译期钉板），头长最终以 telface 的单源为准，差一改常量。
//!
//! 读法（设计稿 §3.2 尾窗与半行）：调用方首次 `cur*` 填 0（内核从环尾最新处起给），
//! 之后填上次回填的 `pos*`；回包两段各喂 [`Face::feed`]，半行由面留存续拼；
//! `gap` 置位表示游标落后超过环长、内核改从最老一条起给（契约没写 `gap` 是单旗
//! 还是按 CPU 的位图，本件只透传）。

use crate::face::{Delta, Face};

/// 头字节数（字段表之和，编译期钉板）。
pub const FOLLOW_HDR_BYTES: usize = 48;

/// 回包头（小端；`#[repr(C)]` 自然对齐恰 48 字节）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct FollowHdr {
    /// 调用方填：CPU 0 环游标（首次 0）。
    pub cur0: u64,
    /// 调用方填：CPU 1 环游标（首次 0）。
    pub cur1: u64,
    /// 内核回填：CPU 0 环的 `pos` 快照，下次当 `cur0`。
    pub pos0: u64,
    /// 内核回填：CPU 1 环的 `pos` 快照，下次当 `cur1`。
    pub pos1: u64,
    /// 内核回填：游标落后超过环长的标志（契约未定单旗或位图）。
    pub gap: u32,
    /// 内核回填：CPU 0 段字节数。
    pub n0: u32,
    /// 内核回填：CPU 1 段字节数。
    pub n1: u32,
    /// 保留零。
    pub rsv: u32,
}

const _: () = assert!(size_of::<FollowHdr>() == FOLLOW_HDR_BYTES);

impl FollowHdr {
    /// 造一份请求头：`cur*` 之外全零。
    pub fn request(cur0: u64, cur1: u64) -> FollowHdr {
        FollowHdr {
            cur0,
            cur1,
            ..FollowHdr::default()
        }
    }

    /// 下一次请求的游标：本次回填的 `pos*`。
    pub fn next_cursors(&self) -> (u64, u64) {
        (self.pos0, self.pos1)
    }

    /// 从回包前 48 字节解头；不够长返回 `None`（内核 `-EINVAL` 面之外的自保）。
    pub fn parse(buf: &[u8]) -> Option<FollowHdr> {
        if buf.len() < FOLLOW_HDR_BYTES {
            return None;
        }
        let u64at = |o: usize| u64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
        let u32at = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
        Some(FollowHdr {
            cur0: u64at(0),
            cur1: u64at(8),
            pos0: u64at(16),
            pos1: u64at(24),
            gap: u32at(32),
            n0: u32at(36),
            n1: u32at(40),
            rsv: u32at(44),
        })
    }

    /// 写成请求字节（小端 48 字节）。
    pub fn to_bytes(&self) -> [u8; FOLLOW_HDR_BYTES] {
        let mut b = [0u8; FOLLOW_HDR_BYTES];
        b[0..8].copy_from_slice(&self.cur0.to_le_bytes());
        b[8..16].copy_from_slice(&self.cur1.to_le_bytes());
        b[16..24].copy_from_slice(&self.pos0.to_le_bytes());
        b[24..32].copy_from_slice(&self.pos1.to_le_bytes());
        b[32..36].copy_from_slice(&self.gap.to_le_bytes());
        b[36..40].copy_from_slice(&self.n0.to_le_bytes());
        b[40..44].copy_from_slice(&self.n1.to_le_bytes());
        b[44..48].copy_from_slice(&self.rsv.to_le_bytes());
        b
    }
}

/// 回包里第 `cpu`（0 或 1）段；长度与头里的 `n*` 对不上返回 `None`。
pub fn segment<'a>(buf: &'a [u8], hdr: &FollowHdr, cpu: usize) -> Option<&'a [u8]> {
    let (off, n) = match cpu {
        0 => (FOLLOW_HDR_BYTES, hdr.n0 as usize),
        1 => (FOLLOW_HDR_BYTES + hdr.n0 as usize, hdr.n1 as usize),
        _ => return None,
    };
    let end = off.checked_add(n)?;
    if end > buf.len() {
        return None;
    }
    Some(&buf[off..end])
}

/// 把回包按 CPU 序（0 段再 1 段）喂进面；头解不出或段长与头不符返回 `None`、
/// 一个字节都不喂（宁可不画也不把错位的字节当行）。
pub fn feed_follow(face: &mut Face, buf: &[u8]) -> Option<(Delta, FollowHdr)> {
    let hdr = FollowHdr::parse(buf)?;
    let seg0 = segment(buf, &hdr, 0)?;
    let seg1 = segment(buf, &hdr, 1)?;
    let d = face.feed(seg0);
    let d1 = face.feed(seg1);
    // 两段并成一轮：计数累加；脏区取并集（空区间用 1 > 0 表示，不能直接 min/max）。
    let (y0, y1) = match (d.dirty(), d1.dirty()) {
        (None, None) => (1, 0),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (Some(a), Some(b)) => (a.0.min(b.0), a.1.max(b.1)),
    };
    let merged = Delta {
        new_rows: d.new_rows + d1.new_rows,
        scrolled: d.scrolled + d1.scrolled,
        dirty_y0: y0,
        dirty_y1: y1,
        hidden: d.hidden + d1.hidden,
        lines: d.lines + d1.lines,
    };
    Some((merged, hdr))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 头形制：字段表 48 字节、小端、往返。
    #[test]
    fn hdr_layout_roundtrip() {
        let h = FollowHdr {
            cur0: 0x1111_2222_3333_4444,
            cur1: 0x5555_6666_7777_8888,
            pos0: 0x9999_aaaa_bbbb_cccc,
            pos1: 0xdddd_eeee_ffff_0001,
            gap: 1,
            n0: 0x1234,
            n1: 0x5678,
            rsv: 0,
        };
        let b = h.to_bytes();
        assert_eq!(b.len(), 48);
        assert_eq!(&b[0..8], &0x1111_2222_3333_4444u64.to_le_bytes());
        assert_eq!(&b[36..40], &0x1234u32.to_le_bytes());
        assert_eq!(FollowHdr::parse(&b), Some(h));
        assert_eq!(FollowHdr::parse(&b[..47]), None);
        assert_eq!(FollowHdr::request(7, 9), FollowHdr { cur0: 7, cur1: 9, ..FollowHdr::default() });
        assert_eq!(h.next_cursors(), (0x9999_aaaa_bbbb_cccc, 0xdddd_eeee_ffff_0001));
    }

    /// 段切分：按 CPU 序、长度按头、不符返 None。
    #[test]
    fn segments_follow_header() {
        let mut buf = FollowHdr::request(0, 0).to_bytes().to_vec();
        buf.extend_from_slice(b"abc\n");
        buf.extend_from_slice(b"de\nf");
        let mut h = FollowHdr::parse(&buf).unwrap();
        h.n0 = 4;
        h.n1 = 4;
        assert_eq!(segment(&buf, &h, 0), Some(&b"abc\n"[..]));
        assert_eq!(segment(&buf, &h, 1), Some(&b"de\nf"[..]));
        assert_eq!(segment(&buf, &h, 2), None);
        h.n1 = 5;
        assert_eq!(segment(&buf, &h, 1), None, "段长越过缓冲");
        h.n0 = u32::MAX;
        assert_eq!(segment(&buf, &h, 1), None, "加法溢出也只返 None");
    }

    /// 喂面：两段各喂、增量合并；首段半行由第二段续上（同一环跨段不会发生，但
    /// 合并语义要钉住）；坏包一个字节都不喂。
    #[test]
    fn feed_follow_merges_and_rejects() {
        let mut buf = FollowHdr::request(0, 0).to_bytes().to_vec();
        buf.extend_from_slice(b"KVA ok\nhalf");
        buf.extend_from_slice(b"\nplain\n");
        let mut h = FollowHdr::parse(&buf).unwrap();
        h.n0 = 11;
        h.n1 = 7;
        buf[..48].copy_from_slice(&h.to_bytes());
        let mut face = Face::new(20, 10, 16).unwrap();
        let (d, got) = feed_follow(&mut face, &buf).unwrap();
        assert_eq!(got, h);
        assert_eq!((d.new_rows, d.lines, d.scrolled), (3, 3, 0));
        assert_eq!(d.dirty(), Some((0, 2)));
        assert_eq!(face.pending(), 0);
        // 坏包：头长不够、段长不符——都 None 且面不动。
        let before = face.ring_len();
        assert!(feed_follow(&mut face, &buf[..40]).is_none());
        let mut bad = buf.clone();
        bad[36..40].copy_from_slice(&99u32.to_le_bytes());
        assert!(feed_follow(&mut face, &bad).is_none());
        assert_eq!(face.ring_len(), before);
        // 滚动合并：屏 3 行、来 4 行 → scrolled 1、整幅脏。
        let mut buf = FollowHdr::request(0, 0).to_bytes().to_vec();
        buf.extend_from_slice(b"a\nb\n");
        buf.extend_from_slice(b"c\nd\n");
        let mut h = FollowHdr::parse(&buf).unwrap();
        h.n0 = 4;
        h.n1 = 4;
        buf[..48].copy_from_slice(&h.to_bytes());
        let mut face = Face::new(8, 3, 16).unwrap();
        let (d, _) = feed_follow(&mut face, &buf).unwrap();
        assert_eq!((d.new_rows, d.scrolled, d.dirty()), (4, 1, Some((0, 2))));
        // 两段都无新行：脏区空。
        let buf = FollowHdr::request(0, 0).to_bytes().to_vec();
        let (d, _) = feed_follow(&mut face, &buf).unwrap();
        assert_eq!(d, Delta::default());
        // 首段空、次段有行：脏区只取次段（空区间的 1 > 0 不能参与 min/max）。
        let mut buf = FollowHdr::request(0, 0).to_bytes().to_vec();
        buf.extend_from_slice(b"x\n");
        let mut h = FollowHdr::parse(&buf).unwrap();
        h.n1 = 2;
        buf[..48].copy_from_slice(&h.to_bytes());
        let mut face = Face::new(8, 3, 16).unwrap();
        let (d, _) = feed_follow(&mut face, &buf).unwrap();
        assert_eq!((d.new_rows, d.dirty()), (1, Some((0, 0))));
    }

    /// 两段并成一轮：隐藏行数也累加——各段一条 Debug 行（缺省级别下隐藏）→ 2。
    #[test]
    fn feed_follow_sums_hidden_lines_of_both_segments() {
        let (s0, s1) = (&b"KVA ok\ntele: sw\n"[..], &b"guifbd: F sid=0\nplain\n"[..]);
        let mut buf = FollowHdr::request(0, 0).to_bytes().to_vec();
        buf.extend_from_slice(s0);
        buf.extend_from_slice(s1);
        let mut h = FollowHdr::parse(&buf).unwrap();
        h.n0 = s0.len() as u32;
        h.n1 = s1.len() as u32;
        buf[..48].copy_from_slice(&h.to_bytes());
        let mut face = Face::new(20, 10, 16).unwrap();
        let (d, _) = feed_follow(&mut face, &buf).unwrap();
        assert_eq!((d.new_rows, d.lines, d.hidden), (2, 4, 2));
        assert_eq!(face.total_hidden(), 2);
    }
}
