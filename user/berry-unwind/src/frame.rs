//! `.eh_frame` 节：记录头、CIE 与 FDE。

use crate::cfa::{Machine, Row};
use crate::read::Reader;
use crate::{pe, Error};

/// `.eh_frame` 节：字节切片、首字节虚地址与目标指针宽度（4 或 8 字节）。
#[derive(Clone, Copy)]
pub struct EhFrame<'a> {
    bytes: &'a [u8],
    addr: u64,
    ptr: u8,
}

/// 节内一条记录的已校验视图：`r` 越过长度字段指向标识字段，且以记录尾为界。
#[derive(Clone, Copy)]
pub(crate) struct Rec<'a> {
    pub(crate) r: Reader<'a>,
    pub(crate) end: usize,
    /// 记录首字节（长度字段）的虚地址。
    pub(crate) addr: u64,
}

impl<'a> EhFrame<'a> {
    /// `ptr` 是目标指针宽度，只认 4 或 8。
    pub fn new(bytes: &'a [u8], addr: u64, ptr: u8) -> Result<Self, Error> {
        if ptr != 4 && ptr != 8 {
            return Err(Error::BadFormat);
        }
        Ok(Self { bytes, addr, ptr })
    }
    /// 节首字节的虚地址。
    pub fn addr(&self) -> u64 {
        self.addr
    }
    /// 目标指针宽度（字节）。
    pub fn ptr_size(&self) -> u8 {
        self.ptr
    }
    /// 读节内偏移 `off` 处的 CIE；那里不是 CIE 即拒。
    pub fn cie_at(&self, off: usize) -> Result<Cie<'a>, Error> {
        Cie::parse(self, self.record(off)?)
    }
    /// 读节内偏移 `off` 处的 FDE；那里不是 FDE 即拒。
    pub fn fde_at(&self, off: usize) -> Result<Fde<'a>, Error> {
        Fde::parse(self, self.record(off)?)
    }
    /// 虚地址换节内偏移；不在节内即拒。
    pub(crate) fn offset_of(&self, va: u64) -> Result<usize, Error> {
        let off = va.checked_sub(self.addr).ok_or(Error::BadFormat)?;
        usize::try_from(off).ok().filter(|o| *o < self.bytes.len()).ok_or(Error::BadFormat)
    }
    /// 读 `off` 处的记录头：长度合法、记录不越节、记录体装得下标识字段。
    fn record(&self, off: usize) -> Result<Rec<'a>, Error> {
        let mut r = Reader::new(self.bytes, self.addr);
        r.at(off);
        let len = r.u32().map_err(|_| Error::BadLength)?;
        if len == u32::MAX || len < 4 {
            return Err(Error::BadLength);
        }
        let start = r.pos();
        let end = start.checked_add(len as usize).ok_or(Error::BadLength)?;
        if end > self.bytes.len() {
            return Err(Error::BadLength);
        }
        let r = Reader { buf: &self.bytes[..end], base: self.addr, pos: start };
        Ok(Rec { r, end, addr: self.addr + off as u64 })
    }
}

/// 公共信息条目（CIE）：指令步长因子、返回地址寄存器号与 FDE 侧指针编码。
#[derive(Clone, Copy)]
pub struct Cie<'a> {
    /// CIE 记录首字节的虚地址。
    pub addr: u64,
    /// 位置步长因子（`advance_loc` 的乘数）。
    pub code_align: u64,
    /// 偏移步长因子（`offset` 与 `def_cfa_offset` 的乘数）。
    pub data_align: i64,
    /// 返回地址寄存器的 DWARF 号。
    pub ra_reg: u64,
    /// FDE 里 `pc_begin` 的指针编码。
    pub fde_ptr_enc: u8,
    /// 初始指令。
    pub prog: &'a [u8],
    /// LSDA 指针的指针编码（FDE 里只跳过，按格式算宽度）。
    lsda_enc: u8,
    /// augmentation 串里 `z` 之后的字母。
    aug: &'a [u8],
}

impl<'a> Cie<'a> {
    fn parse(frame: &EhFrame<'a>, rec: Rec<'a>) -> Result<Self, Error> {
        let mut r = rec.r;
        if r.u32()? != 0 {
            return Err(Error::BadFormat);
        }
        let version = r.u8()?;
        match version {
            1 | 3 => {}
            4 => {
                if r.u8()? != frame.ptr || r.u8()? != 0 {
                    return Err(Error::BadFormat);
                }
            }
            _ => return Err(Error::BadFormat),
        }
        let aug = r.cstr()?;
        let code_align = r.uleb()?;
        if code_align == 0 {
            return Err(Error::BadFormat);
        }
        let data_align = r.sleb()?;
        let ra_reg = if version == 1 { u64::from(r.u8()?) } else { r.uleb()? };
        let mut fde_ptr_enc = pe::ABSPTR;
        let mut lsda_enc = pe::OMIT;
        if aug.first() == Some(&b'z') {
            let aug_len = usize::try_from(r.uleb()?).map_err(|_| Error::Truncated)?;
            let data_end = r.pos().checked_add(aug_len).ok_or(Error::Truncated)?;
            if data_end > rec.end {
                return Err(Error::Truncated);
            }
            let mut d = r.limited(data_end);
            for &c in &aug[1..] {
                match c {
                    b'R' => fde_ptr_enc = d.u8()?,
                    b'L' => lsda_enc = d.u8()?,
                    // 人格指针只按编码跳过，不解释。
                    b'P' => {
                        let enc = d.u8()?;
                        d.encoded(enc, 0, frame.ptr)?;
                    }
                    b'S' => {}
                    _ => return Err(Error::BadFormat),
                }
            }
            r.at(data_end);
        } else if !aug.is_empty() {
            return Err(Error::BadFormat);
        }
        let prog = &frame.bytes[r.pos()..rec.end];
        Ok(Self { addr: rec.addr, code_align, data_align, ra_reg, fde_ptr_enc, prog, lsda_enc, aug })
    }
}

/// 帧描述条目（FDE）：所属 CIE、覆盖的 PC 区间与指令。
#[derive(Clone, Copy)]
pub struct Fde<'a> {
    cie: Cie<'a>,
    /// 区间首地址（含）。
    pub pc_begin: u64,
    /// 区间长度（字节）。
    pub pc_range: u64,
    ptr: u8,
    prog: &'a [u8],
}

impl<'a> Fde<'a> {
    fn parse(frame: &EhFrame<'a>, rec: Rec<'a>) -> Result<Self, Error> {
        let mut r = rec.r;
        // `.eh_frame` 里 CIE 指针是从标识字段地址倒退到 CIE 记录首的距离；0 表示这是 CIE。
        let cie_ptr = r.u32()?;
        if cie_ptr == 0 {
            return Err(Error::BadFormat);
        }
        let cie_va = (rec.addr + 4).checked_sub(u64::from(cie_ptr)).ok_or(Error::BadFormat)?;
        let cie = Cie::parse(frame, frame.record(frame.offset_of(cie_va)?)?)?;
        // `datarel` 只在 `.eh_frame_hdr` 里有定义的基（本节地址）；FDE 里没有。
        if cie.fde_ptr_enc & 0x70 == pe::DATAREL {
            return Err(Error::UnsupportedEncoding(cie.fde_ptr_enc));
        }
        let pc_begin = r.encoded(cie.fde_ptr_enc, 0, frame.ptr)?;
        // 区间长度沿用 `pc_begin` 的格式，不带应用部（相对标志无效）。
        let pc_range = r.encoded(cie.fde_ptr_enc & 0x0f, 0, frame.ptr)?;
        if !cie.aug.is_empty() {
            let aug_len = usize::try_from(r.uleb()?).map_err(|_| Error::Truncated)?;
            let data_end = r.pos().checked_add(aug_len).ok_or(Error::Truncated)?;
            if data_end > rec.end {
                return Err(Error::Truncated);
            }
            let mut d = r.limited(data_end);
            for &c in cie.aug {
                // LSDA 指针只按格式跳过，不解释。
                if c == b'L' {
                    d.encoded(cie.lsda_enc & 0x0f, 0, frame.ptr)?;
                }
            }
            r.at(data_end);
        }
        let prog = &frame.bytes[r.pos()..rec.end];
        Ok(Self { cie, pc_begin, pc_range, ptr: frame.ptr, prog })
    }
    /// 所属 CIE。
    pub fn cie(&self) -> &Cie<'a> {
        &self.cie
    }
    /// 算覆盖 `pc` 的那一行（`pc` 须在区间内）；指令不认识即拒。
    pub fn row_at(&self, pc: u64) -> Result<Row, Error> {
        if !self.contains(pc) {
            return Err(Error::BadFormat);
        }
        let cie = &self.cie;
        let mut m = Machine::new(self.ptr);
        m.init(cie.prog, cie.code_align, cie.data_align)?;
        m.advance_to(self.prog, cie.code_align, cie.data_align, pc - self.pc_begin)?;
        Ok(m.into_row())
    }
    /// `pc` 是否落在本条覆盖的半开区间 `[pc_begin, pc_begin + pc_range)`。
    pub fn contains(&self, pc: u64) -> bool {
        pc.wrapping_sub(self.pc_begin) < self.pc_range
    }
}
