//! 测试挂具：手构 `.eh_frame` 与 `.eh_frame_hdr` 字节，以及假机器（按地址
//! 索引的 8 字节内存格加寄存器快照）。夹具全是手拼字节，不依赖工具链产出
//! 的真实展开节。
#![allow(dead_code)]

use berry_unwind::{pe, Context, EhFrame, EhFrameHdr, NREGS};
use std::collections::HashMap;

/// `.eh_frame` 节首字节的虚地址。
pub const EH: u64 = 0x8000;
/// `.eh_frame_hdr` 节首字节的虚地址。
pub const HD: u64 = 0x9000;
/// AArch64 栈指针的 DWARF 号。
pub const SP: u8 = 31;
/// AArch64 返回地址寄存器的 DWARF 号。
pub const RA: u8 = 30;
/// 挂具默认的 FDE 指针编码：`pcrel | sdata4`。
pub const ENC: u8 = pe::PCREL | pe::SDATA4;

/// 小端字节拼装器。`origin` 是拼装体首字节的虚地址（`pcrel` 字段要拿字段
/// 自身地址），`ptr` 是目标指针宽度（`absptr` 用）。
pub struct B {
    pub v: Vec<u8>,
    origin: u64,
    ptr: u8,
}

impl B {
    pub fn new(origin: u64, ptr: u8) -> Self {
        Self { v: Vec::new(), origin, ptr }
    }
    /// 下一个字节的虚地址。
    pub fn field(&self) -> u64 {
        self.origin + self.v.len() as u64
    }
    pub fn u8(&mut self, v: u8) {
        self.v.push(v);
    }
    pub fn u16(&mut self, v: u16) {
        self.v.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.v.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.v.extend_from_slice(&v.to_le_bytes());
    }
    pub fn bytes(&mut self, s: &[u8]) {
        self.v.extend_from_slice(s);
    }
    /// 无符号 LEB128。
    pub fn uleb(&mut self, mut v: u64) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                self.u8(byte);
                return;
            }
            self.u8(byte | 0x80);
        }
    }
    /// 有符号 LEB128。
    pub fn sleb(&mut self, mut v: i64) {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            let done = (v == 0 && byte & 0x40 == 0) || (v == -1 && byte & 0x40 != 0);
            self.u8(if done { byte } else { byte | 0x80 });
            if done {
                return;
            }
        }
    }
    /// 按编码写一个指针：相对编码减去基（字段自身地址或 `datarel`）。
    pub fn enc(&mut self, enc: u8, v: u64, datarel: u64) {
        let base = match enc & 0x70 {
            pe::PCREL => self.field(),
            pe::DATAREL => datarel,
            _ => 0,
        };
        let rel = v.wrapping_sub(base) as i64;
        match enc & 0x0f {
            pe::ABSPTR => {
                if self.ptr == 8 {
                    self.u64(rel as u64)
                } else {
                    self.u32(rel as u32)
                }
            }
            pe::ULEB128 => self.uleb(rel as u64),
            pe::SLEB128 => self.sleb(rel),
            pe::UDATA2 => self.u16(rel as u16),
            pe::SDATA2 => self.u16(rel as i16 as u16),
            pe::UDATA4 => self.u32(rel as u32),
            pe::SDATA4 => self.u32(rel as i32 as u32),
            pe::UDATA8 | pe::SDATA8 => self.u64(rel as u64),
            _ => panic!("挂具不支持的编码 {enc:#04x}"),
        }
    }
}

/// 把一条记录体写进 `.eh_frame`：前置长度，尾部补 `nop` 到 4 字节对齐。
/// 返回记录在节内的偏移。
pub fn raw(out: &mut Vec<u8>, body: &[u8]) -> usize {
    let off = out.len();
    let pad = (4 - body.len() % 4) % 4;
    let mut len = B::new(0, 8);
    len.u32((body.len() + pad) as u32);
    out.extend_from_slice(&len.v);
    out.extend_from_slice(body);
    out.extend_from_slice(&vec![0u8; pad]);
    off
}

/// 写一条 CIE。`extra` 是版本号之后、augmentation 串之前的字节（版本 4 的
/// 地址大小与段选择器大小）；`aug_data` 是 augmentation 数据本体（长度由
/// 这里写）。返回它在节内的偏移。
pub fn cie_full(
    out: &mut Vec<u8>,
    ver: u8,
    extra: &[u8],
    aug: &[u8],
    caf: u64,
    daf: i64,
    ra: u64,
    aug_data: &[u8],
    init: &[u8],
) -> usize {
    let off = out.len();
    let mut b = B::new(EH + off as u64 + 4, 8);
    b.u32(0);
    b.u8(ver);
    b.bytes(extra);
    b.bytes(aug);
    b.u8(0);
    b.uleb(caf);
    b.sleb(daf);
    if ver == 1 {
        b.u8(ra as u8);
    } else {
        b.uleb(ra);
    }
    if aug.first() == Some(&b'z') {
        b.uleb(aug_data.len() as u64);
        b.bytes(aug_data);
    }
    b.bytes(init);
    raw(out, &b.v);
    off
}

/// 写一条版本 1、augmentation 为 `zR` 的 CIE（位置步长因子 1）。
pub fn cie(out: &mut Vec<u8>, fde_enc: u8, daf: i64, ra: u64, init: &[u8]) -> usize {
    let mut aug_data = B::new(0, 8);
    aug_data.u8(fde_enc);
    cie_full(out, 1, &[], b"zR", 1, daf, ra, &aug_data.v, init)
}

/// 写一条 FDE。`target` 是 CIE 记录在节内的偏移，`aug` 是 augmentation
/// 数据本体（带长度前缀；`[0]` 即空数据）。返回它在节内的偏移。
pub fn fde_full(
    out: &mut Vec<u8>,
    target: usize,
    pc: u64,
    range: u64,
    enc: u8,
    aug: &[u8],
    prog: &[u8],
    ptr: u8,
) -> usize {
    let off = out.len();
    let mut b = B::new(EH + off as u64 + 4, ptr);
    // CIE 指针 = 标识字段地址倒退到 CIE 记录首的距离。
    b.u32((off as u64 + 4).wrapping_sub(target as u64) as u32);
    b.enc(enc, pc, 0);
    b.enc(enc & 0x0f, range, 0);
    b.bytes(aug);
    b.bytes(prog);
    raw(out, &b.v);
    off
}

/// 写一条 augmentation 数据为空的 FDE（指针宽度 8）。
pub fn fde(out: &mut Vec<u8>, cie_off: usize, pc: u64, range: u64, enc: u8, prog: &[u8]) -> usize {
    fde_full(out, cie_off, pc, range, enc, &[0], prog, 8)
}

/// 写 `.eh_frame_hdr`：版本 1。`entries` 是（函数起始地址，FDE 地址）的有序表。
pub fn hdr(entries: &[(u64, u64)], eh_enc: u8, cnt_enc: u8, tbl_enc: u8) -> Vec<u8> {
    let mut b = B::new(HD, 8);
    b.u8(1);
    b.u8(eh_enc);
    b.u8(cnt_enc);
    b.u8(tbl_enc);
    b.enc(eh_enc, EH, HD);
    b.enc(cnt_enc, entries.len() as u64, HD);
    for (loc, fde) in entries {
        b.enc(tbl_enc, *loc, HD);
        b.enc(tbl_enc, *fde, HD);
    }
    b.v
}

/// 一个手构目标文件：`.eh_frame` 字节、二分表项与 `.eh_frame_hdr` 字节。
pub struct Obj {
    pub eh: Vec<u8>,
    pub entries: Vec<(u64, u64)>,
    pub hd: Vec<u8>,
}

impl Obj {
    pub fn new() -> Self {
        Self { eh: Vec::new(), entries: Vec::new(), hd: Vec::new() }
    }
    /// 加一条版本 1、`zR` 的 CIE，返回它的节内偏移。
    pub fn cie(&mut self, fde_enc: u8, daf: i64, ra: u64, init: &[u8]) -> usize {
        cie(&mut self.eh, fde_enc, daf, ra, init)
    }
    /// 加一条 FDE 并登记进二分表。
    pub fn fde(&mut self, c: usize, pc: u64, range: u64, prog: &[u8]) {
        let off = fde(&mut self.eh, c, pc, range, ENC, prog);
        self.entries.push((pc, EH + off as u64));
    }
    /// 登记一条手写 FDE 的表项。
    pub fn index(&mut self, pc: u64, off: usize) {
        self.entries.push((pc, EH + off as u64));
    }
    /// 生成 `.eh_frame_hdr`（表编码 `datarel | sdata4`）并解析成视图。
    pub fn finish(&mut self) -> (EhFrame<'_>, EhFrameHdr<'_>) {
        self.hd = hdr(&self.entries, ENC, pe::UDATA4, pe::DATAREL | pe::SDATA4);
        let eh = EhFrame::new(&self.eh, EH, 8).unwrap();
        let hd = EhFrameHdr::parse(&self.hd, HD, &eh).unwrap();
        (eh, hd)
    }
}

/// 标准对象：一个 CIE、三个函数——叶子 `0x1000`、调用者 `0x1040`（x29 与
/// x30 存在 CFA - 32 与 CFA - 24）、外层叶子 `0x1140`（回到外层的返回地址
/// `0x1170` 落在它里面）。
pub fn scenario_a() -> Obj {
    let mut o = Obj::new();
    let c = o.cie(ENC, -8, u64::from(RA), &[]);
    o.fde(c, 0x1000, 0x40, &[0x0c, SP, 0x00]);
    o.fde(c, 0x1040, 0x100, &[0x0c, SP, 32, 0x80 | 29, 4, 0x80 | 30, 3]);
    o.fde(c, 0x1140, 0x40, &[0x0c, SP, 0x00]);
    o
}

/// 标准对象的机器：栈顶停在叶子里的 `0x1010`，x30 是回到调用者的返回地址。
pub fn stack_a() -> Mem {
    Mem::new(0x1fe0, 0x1070).reg(29, 0x1fe0).cell(0x1fe0, 0x1fe0).cell(0x1fe8, 0x1170)
}

/// 假机器：按地址索引的 8 字节内存格加寄存器快照。
pub struct Mem {
    pub mem: HashMap<u64, u64>,
    pub regs: [Option<u64>; NREGS],
}

impl Mem {
    /// 带栈指针与返回地址寄存器的快照。
    pub fn new(sp: u64, ra: u64) -> Self {
        let mut m = Self { mem: HashMap::new(), regs: [None; NREGS] };
        m.regs[usize::from(SP)] = Some(sp);
        m.regs[usize::from(RA)] = Some(ra);
        m
    }
    /// 置一个寄存器。
    pub fn reg(mut self, r: u16, v: u64) -> Self {
        self.regs[usize::from(r)] = Some(v);
        self
    }
    /// 置一个内存格。
    pub fn cell(mut self, addr: u64, v: u64) -> Self {
        self.mem.insert(addr, v);
        self
    }
}

impl Context for Mem {
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool {
        if buf.len() != 8 {
            return false;
        }
        match self.mem.get(&addr) {
            Some(v) => {
                buf.copy_from_slice(&v.to_le_bytes());
                true
            }
            None => false,
        }
    }
    fn reg(&mut self, reg: u16) -> Option<u64> {
        self.regs.get(usize::from(reg)).copied().flatten()
    }
}
