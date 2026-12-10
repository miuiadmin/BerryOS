//! 字节读取器：边界检查的大端定数读取，越界一律返 [`FontError::Truncated`]，
//! 字库文件再坏也不 panic。
//!
//! 字库文件的外部数据（系统盘上的字库、文档内嵌的字库）在敌意输入的
//! 范围里——读取器只有这一个口，所有表解析都经它取数。

use crate::font::FontError;

/// 游标式读取器：`d` 是整份数据，`p` 是当前位置。
#[derive(Debug, Clone, Copy)]
pub(crate) struct Rd<'a> {
    pub d: &'a [u8],
    pub p: usize,
}

impl<'a> Rd<'a> {
    pub fn new(d: &'a [u8]) -> Rd<'a> {
        Rd { d, p: 0 }
    }

    pub fn left(&self) -> usize {
        self.d.len().saturating_sub(self.p)
    }

    /// 从 `p` 起的子游标（`p` 越界即落在末尾，读什么都截断）。
    pub fn at(&self, p: usize) -> Rd<'a> {
        Rd { d: self.d, p: p.min(self.d.len()) }
    }

    pub fn seek(&mut self, p: usize) -> Result<(), FontError> {
        if p > self.d.len() {
            return Err(FontError::Truncated);
        }
        self.p = p;
        Ok(())
    }

    pub fn skip(&mut self, n: usize) -> Result<(), FontError> {
        self.seek(self.p.saturating_add(n))
    }

    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8], FontError> {
        let end = self.p.checked_add(n).ok_or(FontError::Truncated)?;
        let s = self.d.get(self.p..end).ok_or(FontError::Truncated)?;
        self.p = end;
        Ok(s)
    }

    pub fn u8(&mut self) -> Result<u8, FontError> {
        let b = self.d.get(self.p).copied().ok_or(FontError::Truncated)?;
        self.p += 1;
        Ok(b)
    }

    pub fn u16(&mut self) -> Result<u16, FontError> {
        let s = self.bytes(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }

    pub fn i16(&mut self) -> Result<i16, FontError> {
        Ok(self.u16()? as i16)
    }

    pub fn i32(&mut self) -> Result<i32, FontError> {
        Ok(self.u32()? as i32)
    }

    pub fn u32(&mut self) -> Result<u32, FontError> {
        let s = self.bytes(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // —— 越界即截断，不 panic；游标不前移过界 ——
    #[test]
    fn out_of_bounds_is_truncated() {
        let d = [0x01, 0x02, 0x03];
        let mut r = Rd::new(&d);
        assert_eq!(r.u16(), Ok(0x0102));
        assert_eq!(r.u8(), Ok(3));
        assert_eq!(r.u8(), Err(FontError::Truncated));
        assert_eq!(r.u16(), Err(FontError::Truncated));
        assert_eq!(r.u32(), Err(FontError::Truncated));
        assert_eq!(r.bytes(1), Err(FontError::Truncated));
        assert_eq!(r.skip(usize::MAX), Err(FontError::Truncated));
        assert_eq!(r.left(), 0);
        // 子游标越界落末尾。
        let mut s = r.at(100);
        assert_eq!(s.u8(), Err(FontError::Truncated));
        assert_eq!(s.left(), 0);
        // 空数据。
        let mut e = Rd::new(&[]);
        assert_eq!(e.u8(), Err(FontError::Truncated));
    }

    // —— 大端与有符号 ——
    #[test]
    fn big_endian_and_signed() {
        let d = [0x00, 0x01, 0x00, 0x00, 0xFF, 0xFE, 0xFF, 0xFF, 0xFF, 0xFF];
        let mut r = Rd::new(&d);
        assert_eq!(r.u32(), Ok(0x0001_0000));
        assert_eq!(r.i16(), Ok(-2));
        assert_eq!(r.i32(), Ok(-1));
        assert_eq!(r.left(), 0);
    }
}
