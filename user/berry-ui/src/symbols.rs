//! 系统符号包：全系统一份的界面符号（`tools/gensymbols.py` 产出的
//! [`symbols/BerrySymbols-Regular.bin`](../symbols/BerrySymbols-Regular.bin)，矢量源在
//! [`symbols/svg/`](../symbols/svg/)）。
//!
//! 服务管理器把包和系统字库装进同一枚只读 VMO、映进每个图形进程；应用启动时经
//! [`Ui::set_symbol_pack`](crate::Ui::set_symbol_pack) 把包的字节交给界面库。之后图标节点与悬浮
//! 按钮里写约定图标号（[`crate::pattern::icons`]）就画得出符号：按请求尺寸出的八位覆盖率蒙版，
//! 由节点的前景色着墨。应用二进制里不带符号表。
//!
//! 解析逐项设防——长度、魔数、版本、条目表、数据段（紧随条目表、按条目顺序首尾相接）、墨迹框
//! 不越出请求方框。装包时全量校验一次，不合格整包不装；之后查询只做查表。

use crate::metrics::Coverage;

/// 包的魔数。
const MAGIC: [u8; 4] = *b"BYMS";
/// 认的包版本。
const VERSION: u16 = 1;
/// 头长与每条的长度（字节）。
const HEAD: usize = 16;
const ENTRY: usize = 18;
/// 条目数的帽。查表是线性扫，条目多了每帧的代价跟着涨。
pub const MAX_ENTRIES: usize = 256;

/// 校验通过的符号包。字节归调用方——进程终身有效的映射，或宿主测试里的静态片。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SymbolPack<'p> {
    bytes: &'p [u8],
    count: usize,
}

/// 包不合格的原因（装包时返给调用方）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackError {
    /// 短于头长，或魔数、版本、头长、总长里有一项不对。
    Header,
    /// 条目数是零或超过 [`MAX_ENTRIES`]，或条目表越出文件。
    Table,
    /// 条目没有按（图标号、请求高、请求宽）严格升序排，或数据段没有紧随条目表按条目顺序首尾相接。
    Layout,
    /// 墨迹框零尺寸，或越出请求方框。
    Ink,
}

impl<'p> SymbolPack<'p> {
    /// 解析并全量校验一个包。
    pub fn parse(bytes: &'p [u8]) -> Result<Self, PackError> {
        let rd16 = |i: usize| -> Option<u16> {
            Some(u16::from_le_bytes([*bytes.get(i)?, *bytes.get(i + 1)?]))
        };
        let rd32 = |i: usize| -> Option<u32> {
            Some(u32::from_le_bytes([
                *bytes.get(i)?,
                *bytes.get(i + 1)?,
                *bytes.get(i + 2)?,
                *bytes.get(i + 3)?,
            ]))
        };
        if bytes.len() < HEAD
            || bytes[..4] != MAGIC
            || rd16(4) != Some(VERSION)
            || rd16(6) != Some(HEAD as u16)
            || rd32(12) != Some(bytes.len() as u32)
        {
            return Err(PackError::Header);
        }
        let count = rd16(8).ok_or(PackError::Table)? as usize;
        let table_end = HEAD + ENTRY * count;
        if count == 0 || count > MAX_ENTRIES || table_end > bytes.len() {
            return Err(PackError::Table);
        }
        let mut off = table_end;
        let mut last_key = (0u16, 0u16, 0u16);
        for i in 0..count {
            let e = HEAD + ENTRY * i;
            let (id, bw, bh) = (rd16(e), rd16(e + 2), rd16(e + 4));
            let (w, h, ox, oy) = (rd16(e + 6), rd16(e + 8), rd16(e + 10), rd16(e + 12));
            let (id, bw, bh, w, h, ox, oy, doff) =
                match (id, bw, bh, w, h, ox, oy, rd32(e + 14)) {
                    (Some(id), Some(bw), Some(bh), Some(w), Some(h), Some(ox), Some(oy), Some(doff)) => {
                        (id, bw, bh, w, h, ox, oy, doff)
                    }
                    _ => return Err(PackError::Layout),
                };
            let key = (id, bh, bw);
            if key <= last_key {
                return Err(PackError::Layout);
            }
            last_key = key;
            if w == 0
                || h == 0
                || u32::from(ox) + u32::from(w) > u32::from(bw)
                || u32::from(oy) + u32::from(h) > u32::from(bh)
            {
                return Err(PackError::Ink);
            }
            if doff as usize != off {
                return Err(PackError::Layout);
            }
            off += w as usize * h as usize;
            if off > bytes.len() {
                return Err(PackError::Layout);
            }
        }
        if off != bytes.len() {
            return Err(PackError::Layout);
        }
        Ok(SymbolPack { bytes, count })
    }

    /// 条目数（观测面）。
    pub fn entries(&self) -> usize {
        self.count
    }

    /// 包的字节。
    pub fn bytes(&self) -> &'p [u8] {
        self.bytes
    }

    fn entry(&self, i: usize) -> Option<(u16, u16, u16, u16, u16, u16, u16, u32)> {
        let b = self.bytes;
        let e = HEAD + ENTRY * i;
        let u16at = |k: usize| -> Option<u16> { Some(u16::from_le_bytes([*b.get(k)?, *b.get(k + 1)?])) };
        Some((
            u16at(e)?,
            u16at(e + 2)?,
            u16at(e + 4)?,
            u16at(e + 6)?,
            u16at(e + 8)?,
            u16at(e + 10)?,
            u16at(e + 12)?,
            u32::from_le_bytes([*b.get(e + 14)?, *b.get(e + 15)?, *b.get(e + 16)?, *b.get(e + 17)?]),
        ))
    }

    /// 这个图标号在 `w`×`h` 像素下的蒙版（只给墨迹框）。包里没有这个号、或没有这个尺寸，
    /// 返 `None`——蒙版不做运行期缩放。
    pub fn coverage(&self, id: u16, w: u32, h: u32) -> Option<Coverage<'p>> {
        for i in 0..self.count {
            let (eid, bw, bh, mw, mh, ox, oy, off) = self.entry(i)?;
            if (eid, u32::from(bw), u32::from(bh)) == (id, w, h) {
                let (mw, mh) = (mw as usize, mh as usize);
                return Some(Coverage {
                    ox: ox as u32,
                    oy: oy as u32,
                    w: mw as u32,
                    h: mh as u32,
                    rows: self.bytes.get(off as usize..off as usize + mw * mh)?,
                });
            }
        }
        None
    }

    /// 这个图标号最接近 `w×h` 的蒙版及该蒙版对应的源方框 `(src_bw, src_bh)`：
    /// 优先精确命中；无精确命中时优先取不小于请求尺寸的最小烘焙档（向下盒式采样最锐利），
    /// 若请求比包内最大档还大则取最大档（向上双线性采样）。没有这个号返 `None`。
    pub fn coverage_nearest(&self, id: u16, w: u32, h: u32) -> Option<(Coverage<'p>, u32, u32)> {
        if w == 0 || h == 0 {
            return None;
        }
        let mut best_up: Option<(u32, u32, Coverage<'p>)> = None;
        let mut best_down: Option<(u32, u32, Coverage<'p>)> = None;
        for i in 0..self.count {
            let (eid, bw, bh, mw, mh, ox, oy, off) = self.entry(i)?;
            if eid != id {
                continue;
            }
            let (bw32, bh32) = (bw as u32, bh as u32);
            let (mw_u, mh_u) = (mw as usize, mh as usize);
            let cov = Coverage {
                ox: ox as u32,
                oy: oy as u32,
                w: mw as u32,
                h: mh as u32,
                rows: self.bytes.get(off as usize..off as usize + mw_u * mh_u)?,
            };
            if bw32 == w && bh32 == h {
                return Some((cov, bw32, bh32));
            }
            if bw32 >= w && bh32 >= h {
                let replace = match best_down {
                    None => true,
                    Some((cbw, cbh, _)) => (bw32 as u64) * (bh32 as u64) < (cbw as u64) * (cbh as u64),
                };
                if replace {
                    best_down = Some((bw32, bh32, cov));
                }
            } else {
                let replace = match best_up {
                    None => true,
                    Some((cbw, cbh, _)) => (bw32 as u64) * (bh32 as u64) > (cbw as u64) * (cbh as u64),
                };
                if replace {
                    best_up = Some((bw32, bh32, cov));
                }
            }
        }
        best_down.or(best_up).map(|(bw, bh, cov)| (cov, bw, bh))
    }

    /// 这个图标号的内禀方框：包里给它出的最大尺寸（图标节点不写宽高时用它）。没有这个号返 `None`。
    pub fn intrinsic(&self, id: u16) -> Option<(u32, u32)> {
        let mut best = 0u16;
        for i in 0..self.count {
            let (eid, bw, bh, ..) = self.entry(i)?;
            if eid == id && bw == bh && bw > best {
                best = bw;
            }
        }
        (best != 0).then(|| (best as u32, best as u32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pattern::icons;

    /// 在册的系统符号包：生成器的产物。这里只读它，验界面库这一侧的解析与查询。
    const PACK: &[u8] = include_bytes!("../symbols/BerrySymbols-Regular.bin");
    const IDS: [u16; 13] = [
        icons::BACK, icons::CHECK, icons::ADD, icons::REFRESH, icons::HOME, icons::GRID, icons::SETTINGS,
        icons::STAR, icons::TRASH, icons::FLASH, icons::FLIP, icons::GLOBE, icons::STAR_OUTLINE,
    ];
    const SIZES: [u32; 3] = [24, 48, 72];
    /// 可改写的副本（栈上，不分配）：拒面测试在它上面做单点破坏。
    struct Mut {
        buf: [u8; 65536],
        len: usize,
    }

    impl Mut {
        fn new() -> Self {
            let mut m = Mut { buf: [0; 65536], len: PACK.len() };
            assert!(m.len <= m.buf.len());
            m.buf[..m.len].copy_from_slice(PACK);
            m
        }
        fn u16(&self, at: usize) -> u16 {
            u16::from_le_bytes([self.buf[at], self.buf[at + 1]])
        }
        fn set16(&mut self, at: usize, v: u16) {
            self.buf[at..at + 2].copy_from_slice(&v.to_le_bytes());
        }
        fn set32(&mut self, at: usize, v: u32) {
            self.buf[at..at + 4].copy_from_slice(&v.to_le_bytes());
        }
        fn swap_entries(&mut self, a: usize, b: usize) {
            let (ea, eb) = (HEAD + ENTRY * a, HEAD + ENTRY * b);
            let tmp: [u8; ENTRY] = self.buf[ea..ea + ENTRY].try_into().unwrap();
            self.buf.copy_within(eb..eb + ENTRY, ea);
            self.buf[eb..eb + ENTRY].copy_from_slice(&tmp);
        }
        fn parse(&self) -> Result<SymbolPack<'_>, PackError> {
            SymbolPack::parse(&self.buf[..self.len])
        }
    }

    fn pack() -> SymbolPack<'static> {
        SymbolPack::parse(PACK).expect("在册的包须合格")
    }

    #[test]
    fn registered_pack_covers_every_id_at_every_size() {
        let p = pack();
        assert_eq!(p.entries(), IDS.len() * SIZES.len());
        assert_eq!(p.bytes().len(), PACK.len());
        for id in IDS {
            assert_eq!(p.intrinsic(id), Some((72, 72)), "{id:#06x} 的内禀方框是最大一档");
            for px in SIZES {
                let cov = p.coverage(id, px, px).unwrap_or_else(|| panic!("{id:#06x}@{px} 缺"));
                assert!(cov.w > 0 && cov.h > 0, "{id:#06x}@{px} 墨迹框非空");
                assert!(cov.ox + cov.w <= px && cov.oy + cov.h <= px, "{id:#06x}@{px} 墨迹框在请求方框内");
                assert_eq!(cov.rows.len(), (cov.w * cov.h) as usize, "{id:#06x}@{px} 蒙版恰长");
                assert!(cov.rows.iter().any(|&v| v == 255), "{id:#06x}@{px} 有全墨像素");
                assert!(cov.rows.iter().any(|&v| v > 0 && v < 255), "{id:#06x}@{px} 有过渡像素");
            }
        }
        assert!(p.intrinsic(0x0100).is_none(), "不在包里的号没有内禀方框");
        assert!(p.coverage(0x0100, 72, 72).is_none());
        assert!(p.coverage(icons::BACK, 36, 36).is_none(), "没有的尺寸不做缩放");
        assert!(p.coverage(icons::BACK, 24, 72).is_none());
    }

    #[test]
    fn ink_box_is_centered_in_the_request_box() {
        let p = pack();
        for id in IDS {
            for px in SIZES {
                let c = p.coverage(id, px, px).unwrap();
                let (left, top) = (c.ox as i32, c.oy as i32);
                let (right, bottom) = (px as i32 - left - c.w as i32, px as i32 - top - c.h as i32);
                assert!((left - right).abs() <= 1 && (top - bottom).abs() <= 1,
                    "{id:#06x}@{px} 墨迹框不居中：左 {left} 右 {right} 上 {top} 下 {bottom}");
            }
        }
    }

    #[test]
    fn broken_packs_are_rejected_whole() {
        use PackError::*;
        assert_eq!(SymbolPack::parse(&PACK[..8]).unwrap_err(), Header, "短于头长");
        assert_eq!(SymbolPack::parse(&[]).unwrap_err(), Header);
        let mut m = Mut::new();
        m.buf[3] = b'X';
        assert_eq!(m.parse().unwrap_err(), Header, "魔数");
        let mut m = Mut::new();
        m.set16(4, 2);
        assert_eq!(m.parse().unwrap_err(), Header, "版本");
        let mut m = Mut::new();
        m.set16(6, 32);
        assert_eq!(m.parse().unwrap_err(), Header, "头长");
        let mut m = Mut::new();
        m.set32(12, PACK.len() as u32 + 1);
        assert_eq!(m.parse().unwrap_err(), Header, "总长");
        let mut m = Mut::new();
        m.set16(8, 0);
        assert_eq!(m.parse().unwrap_err(), Table, "条数为零");
        let mut m = Mut::new();
        m.set16(8, 0xffff);
        assert_eq!(m.parse().unwrap_err(), Table, "条数过帽");
        let mut m = Mut::new();
        m.swap_entries(0, 3);
        assert_eq!(m.parse().unwrap_err(), Layout, "未排序");
        let mut m = Mut::new();
        let e0: [u8; ENTRY] = m.buf[HEAD..HEAD + ENTRY].try_into().unwrap();
        m.buf[HEAD + ENTRY..HEAD + 2 * ENTRY].copy_from_slice(&e0);
        assert_eq!(m.parse().unwrap_err(), Layout, "重键");
        let mut m = Mut::new();
        m.set32(HEAD + 14, HEAD as u32 + 4);
        assert_eq!(m.parse().unwrap_err(), Layout, "数据段进了条目表");
        let mut m = Mut::new();
        m.set32(HEAD + ENTRY + 14, HEAD as u32);
        assert_eq!(m.parse().unwrap_err(), Layout, "数据段重叠");
        let mut m = Mut::new();
        m.set32(HEAD + 14, m.u16(14) as u32 + 4096 * 64);
        assert_eq!(m.parse().unwrap_err(), Layout, "数据段越出文件");
        let mut m = Mut::new();
        m.set16(HEAD + 6, 0);
        assert_eq!(m.parse().unwrap_err(), Ink, "墨迹框零尺寸");
        let mut m = Mut::new();
        m.set16(HEAD + 10, m.u16(HEAD + 2));
        assert_eq!(m.parse().unwrap_err(), Ink, "墨迹框越出请求方框");
        let mut m = Mut::new();
        m.set32(HEAD + 14, m.u16(14) as u32 + 1);
        assert_eq!(m.parse().unwrap_err(), Layout, "数据段没有紧接条目表");
        // ox + w 在 u16 上回绕（60000 + 10000 ≡ 4464）：绝不可溢出 panic 或绕过墨迹框越界检查。
        let mut m = Mut::new();
        m.set16(HEAD + 6, 10_000);
        m.set16(HEAD + 10, 60_000);
        assert_eq!(m.parse().unwrap_err(), Ink, "ox+w u16 wrap must be rejected as Ink");
        let mut m = Mut::new();
        m.set16(HEAD + 8, 10_000);
        m.set16(HEAD + 12, 60_000);
        assert_eq!(m.parse().unwrap_err(), Ink, "oy+h u16 wrap must be rejected as Ink");
        // coverage(id, w, h) 的 w/h 超 u16 不得因 `as u16` 截断误命中 24x24 档。
        let p = pack();
        assert!(p.coverage(icons::BACK, 65_536 + 24, 24).is_none(), "w above u16::MAX must miss");
        assert!(p.coverage(icons::BACK, 24, 65_536 + 24).is_none(), "h above u16::MAX must miss");
    }

    /// `coverage_nearest` 的择近律：无精确档时取「不小于请求的最小档」，请求大于最大档时取最大档；
    /// 非方形请求按两轴同时不小于判；零尺寸请求返 `None`。
    #[test]
    fn nearest_prefers_smallest_not_smaller_then_largest() {
        let p = pack();
        let id = icons::BACK;
        // 精确档直取。
        assert_eq!(p.coverage_nearest(id, 24, 24).map(|(_, bw, bh)| (bw, bh)), Some((24, 24)));
        assert_eq!(p.coverage_nearest(id, 72, 72).map(|(_, bw, bh)| (bw, bh)), Some((72, 72)));
        // 36 落在 24 与 48 之间：取不小于它的最小档 48（向下盒式采样最锐利）。
        assert_eq!(p.coverage_nearest(id, 36, 36).map(|(_, bw, bh)| (bw, bh)), Some((48, 48)), "36 -> 48");
        assert_eq!(p.coverage_nearest(id, 47, 47).map(|(_, bw, bh)| (bw, bh)), Some((48, 48)));
        // 恰等某档也算精确。
        assert_eq!(p.coverage_nearest(id, 48, 48).map(|(_, bw, bh)| (bw, bh)), Some((48, 48)));
        // 请求比最大档还大：取最大档 72（向上双线性）。
        assert_eq!(p.coverage_nearest(id, 200, 200).map(|(_, bw, bh)| (bw, bh)), Some((72, 72)), "200 -> 72");
        // 非方形：两轴须同时不小于请求——(36, 72) 取 72 档，(24, 100) 也只能取 72 档。
        assert_eq!(p.coverage_nearest(id, 36, 72).map(|(_, bw, bh)| (bw, bh)), Some((72, 72)));
        assert_eq!(p.coverage_nearest(id, 24, 100).map(|(_, bw, bh)| (bw, bh)), Some((72, 72)));
        // 零尺寸与不存在的号。
        assert!(p.coverage_nearest(id, 0, 48).is_none());
        assert!(p.coverage_nearest(id, 48, 0).is_none());
        assert!(p.coverage_nearest(0x0100, 48, 48).is_none());
        // 取回的蒙版自洽：恰长，且墨迹框在该档的请求方框内。
        for (w, h) in [(12u32, 12u32), (30, 60), (500, 1), (1, 500)] {
            let (cov, bw, bh) = p.coverage_nearest(id, w, h).unwrap();
            assert!(cov.w > 0 && cov.h > 0);
            assert_eq!(cov.rows.len(), (cov.w * cov.h) as usize);
            assert!(cov.ox + cov.w <= bw && cov.oy + cov.h <= bh, "{w}x{h}");
        }
    }
}
