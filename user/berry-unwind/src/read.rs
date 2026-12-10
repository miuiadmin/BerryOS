//! 字节读取：定长整数、LEB128 与 DW_EH_PE 指针编码。

use crate::{pe, Error};

/// 节内读取游标：字节切片、切片首字节的虚地址与当前位置（切片内偏移）。
#[derive(Clone, Copy)]
pub(crate) struct Reader<'a> {
    pub(crate) buf: &'a [u8],
    pub(crate) base: u64,
    pub(crate) pos: usize,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(buf: &'a [u8], base: u64) -> Self {
        Self { buf, base, pos: 0 }
    }
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }
    pub(crate) fn at(&mut self, pos: usize) {
        self.pos = pos;
    }
    pub(crate) fn left(&self) -> usize {
        self.buf.len().saturating_sub(self.pos)
    }
    /// 同一位置的有界游标：只许读到 `end`（切片内偏移）。
    pub(crate) fn limited(&self, end: usize) -> Reader<'a> {
        Reader { buf: &self.buf[..end.min(self.buf.len())], base: self.base, pos: self.pos }
    }
    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).ok_or(Error::Truncated)?;
        let s = self.buf.get(self.pos..end).ok_or(Error::Truncated)?;
        self.pos = end;
        Ok(s)
    }
    pub(crate) fn u8(&mut self) -> Result<u8, Error> {
        Ok(self.take(1)?[0])
    }
    pub(crate) fn u16(&mut self) -> Result<u16, Error> {
        Ok(u16::from_le_bytes(self.take(2)?.try_into().unwrap()))
    }
    pub(crate) fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    pub(crate) fn u64(&mut self) -> Result<u64, Error> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    /// 以 NUL 结尾的串（不含 NUL）。
    pub(crate) fn cstr(&mut self) -> Result<&'a [u8], Error> {
        let rest = self.buf.get(self.pos..).ok_or(Error::Truncated)?;
        let n = rest.iter().position(|&b| b == 0).ok_or(Error::Truncated)?;
        let s = self.take(n)?;
        self.take(1)?;
        Ok(s)
    }
    /// 无符号 LEB128；超 64 位即拒。
    pub(crate) fn uleb(&mut self) -> Result<u64, Error> {
        let mut val: u64 = 0;
        let mut shift = 0u32;
        loop {
            if shift >= 64 {
                return Err(Error::BadFormat);
            }
            let byte = self.u8()?;
            if shift == 63 && byte > 1 {
                return Err(Error::BadFormat);
            }
            val |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(val);
            }
            shift += 7;
        }
    }
    /// 有符号 LEB128；超 64 位即拒。
    pub(crate) fn sleb(&mut self) -> Result<i64, Error> {
        let mut val: i64 = 0;
        let mut shift = 0u32;
        loop {
            if shift >= 64 {
                return Err(Error::BadFormat);
            }
            let byte = self.u8()?;
            if shift == 63 && byte & 0x7f != 0 && byte & 0x7f != 0x7f {
                return Err(Error::BadFormat);
            }
            val |= i64::from(byte & 0x7f).wrapping_shl(shift);
            shift += 7;
            if byte & 0x80 == 0 {
                if shift < 64 && byte & 0x40 != 0 {
                    val |= (-1i64).wrapping_shl(shift);
                }
                return Ok(val);
            }
        }
    }
    /// 指针编码是否在支持域：格式、应用部与 `indirect` 位三项都认才算。
    pub(crate) fn encoding_supported(enc: u8) -> bool {
        matches!(enc & 0x0f, 0x00..=0x04 | 0x09..=0x0c)
            && matches!(enc & 0x70, 0x00 | pe::PCREL | pe::DATAREL)
            && enc & 0x80 == 0
    }
    /// 读一个按 `enc` 编码的指针。`pcrel` 的基是字段首字节地址，`datarel`
    /// 的基由 `datarel` 给出，相加按指针宽度回绕；`ptr` 是目标指针宽度
    /// （4 或 8，`absptr` 用）。有符号格式的值先符号扩展到指针宽度。
    pub(crate) fn encoded(&mut self, enc: u8, datarel: u64, ptr: u8) -> Result<u64, Error> {
        // 相对编码的基是字段首字节的地址：读值之前先取。
        let field = self.base.wrapping_add(self.pos as u64);
        let (val, signed): (u64, bool) = match enc & 0x0f {
            pe::ABSPTR => {
                if ptr == 8 {
                    (self.u64()?, false)
                } else {
                    (u64::from(self.u32()?), false)
                }
            }
            pe::ULEB128 => (self.uleb()?, false),
            pe::UDATA2 => (u64::from(self.u16()?), false),
            pe::UDATA4 => (u64::from(self.u32()?), false),
            pe::UDATA8 => (self.u64()?, false),
            pe::SLEB128 => (self.sleb()? as u64, true),
            pe::SDATA2 => (i64::from(self.u16()? as i16) as u64, true),
            pe::SDATA4 => (i64::from(self.u32()? as i32) as u64, true),
            pe::SDATA8 => (self.u64()?, true),
            _ => return Err(Error::UnsupportedEncoding(enc)),
        };
        let base = match enc & 0x70 {
            0x00 => 0,
            pe::PCREL => field,
            pe::DATAREL => datarel,
            _ => return Err(Error::UnsupportedEncoding(enc)),
        };
        if enc & 0x80 != 0 {
            return Err(Error::UnsupportedEncoding(enc));
        }
        Ok(if signed { base.wrapping_add_signed(val as i64) } else { base.wrapping_add(val) })
    }
}
