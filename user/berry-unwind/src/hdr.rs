//! `.eh_frame_hdr`：头与二分索引表。

use crate::frame::{EhFrame, Fde};
use crate::read::Reader;
use crate::{pe, Error};

/// `.eh_frame_hdr` 节：头四字节、`.eh_frame` 地址、`FDE` 条数与二分索引表。
#[derive(Clone, Copy)]
pub struct EhFrameHdr<'a> {
    bytes: &'a [u8],
    addr: u64,
    ptr: u8,
    eh_frame_ptr: u64,
    count: usize,
    table_off: usize,
    /// 表项里两个字段各自的宽度（字节）。
    half: usize,
    table_enc: u8,
}

impl<'a> EhFrameHdr<'a> {
    /// 解析整张表。`addr` 是本节首字节的虚地址（`datarel` 表项的基）；
    /// 头里的 `.eh_frame` 地址必须与 `eh_frame.addr()` 相符。截断、坏编码、
    /// 无序或重键的表项、落在 `.eh_frame` 之外的 `FDE` 指针都在这里拒。
    pub fn parse(bytes: &'a [u8], addr: u64, eh_frame: &EhFrame<'_>) -> Result<Self, Error> {
        let ptr = eh_frame.ptr_size();
        let mut r = Reader::new(bytes, addr);
        if r.u8()? != 1 {
            return Err(Error::BadFormat);
        }
        let eh_enc = r.u8()?;
        let cnt_enc = r.u8()?;
        let table_enc = r.u8()?;
        let eh_frame_ptr = r.encoded(eh_enc, addr, ptr)?;
        if eh_frame_ptr != eh_frame.addr() {
            return Err(Error::BadFormat);
        }
        if cnt_enc == pe::OMIT {
            return Err(Error::UnsupportedEncoding(cnt_enc));
        }
        let count = r.encoded(cnt_enc, addr, ptr)?;
        if count > u64::from(u32::MAX) {
            return Err(Error::BadFormat);
        }
        let half = match table_enc & 0x0f {
            pe::ABSPTR => usize::from(ptr),
            pe::UDATA2 | pe::SDATA2 => 2,
            pe::UDATA4 | pe::SDATA4 => 4,
            pe::UDATA8 | pe::SDATA8 => 8,
            // 二分要按下标取表项，变长编码做不成。
            _ => return Err(Error::UnsupportedEncoding(table_enc)),
        };
        if !Reader::encoding_supported(table_enc) {
            return Err(Error::UnsupportedEncoding(table_enc));
        }
        let table_off = r.pos();
        let table_len = count as usize * half * 2;
        if r.take(table_len).is_err() {
            return Err(Error::Truncated);
        }
        let hdr = Self {
            bytes,
            addr,
            ptr,
            eh_frame_ptr,
            count: count as usize,
            table_off,
            half,
            table_enc,
        };
        let mut last: Option<u64> = None;
        for i in 0..hdr.count {
            let (loc, fde_ptr) = hdr.entry(i)?;
            eh_frame.offset_of(fde_ptr)?;
            if last.map_or(false, |l| loc <= l) {
                return Err(Error::BadFormat);
            }
            last = Some(loc);
        }
        Ok(hdr)
    }
    /// 本节首字节的虚地址。
    pub fn addr(&self) -> u64 {
        self.addr
    }
    /// 头里记的 `.eh_frame` 地址。
    pub fn eh_frame_ptr(&self) -> u64 {
        self.eh_frame_ptr
    }
    /// 表里登记的 `FDE` 条数。
    pub fn fde_count(&self) -> usize {
        self.count
    }
    /// 二分查覆盖 `pc` 的 `FDE`：取起始地址不超过 `pc` 的最后一个表项，
    /// 再核 `pc` 确在其区间内（函数之间的空隙返回 `None`）。
    pub fn find_fde(&self, pc: u64, eh_frame: &EhFrame<'a>) -> Result<Option<Fde<'a>>, Error> {
        let (mut lo, mut hi) = (0usize, self.count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.entry(mid)?.0 <= pc {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        if lo == 0 {
            return Ok(None);
        }
        let fde_ptr = self.entry(lo - 1)?.1;
        let fde = eh_frame.fde_at(eh_frame.offset_of(fde_ptr)?)?;
        Ok(if fde.contains(pc) { Some(fde) } else { None })
    }
    fn entry(&self, i: usize) -> Result<(u64, u64), Error> {
        let mut r = Reader::new(self.bytes, self.addr);
        r.at(self.table_off + i * self.half * 2);
        let loc = r.encoded(self.table_enc, self.addr, self.ptr)?;
        let fde = r.encoded(self.table_enc, self.addr, self.ptr)?;
        Ok((loc, fde))
    }
}
