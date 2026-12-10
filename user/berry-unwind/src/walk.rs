//! 栈走查：寄存器快照与内存访问经 [`Context`] 借入，逐帧推进。

use crate::cfa::{Cfa, Rule, NREGS};
use crate::frame::EhFrame;
use crate::hdr::EhFrameHdr;
use crate::Error;

/// 架构侧面：栈指针与返回地址寄存器的 DWARF 号。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Arch {
    /// 栈指针寄存器的 DWARF 号。
    pub sp_reg: u16,
    /// 返回地址寄存器的 DWARF 号；`None` 表示该架构没有持有返回地址的
    /// 寄存器（返回地址只经栈传递），叶子推断不做。
    pub ra_reg: Option<u16>,
}

/// AArch64：`sp` 是 31 号，返回地址在 `x30`（30 号）。
pub const AARCH64: Arch = Arch { sp_reg: 31, ra_reg: Some(30) };
/// x86_64：`rsp` 是 7 号，返回地址只经栈传递。
pub const X86_64: Arch = Arch { sp_reg: 7, ra_reg: None };

/// 目标内存与栈顶帧寄存器快照的访问面，由消费方实现（崩溃上下文、采样
/// 上下文各自带安全读取）。
pub trait Context {
    /// 读目标内存到 `buf`；读不了（缺页、越界、拒识地址）返回 `false`。
    fn read(&mut self, addr: u64, buf: &mut [u8]) -> bool;
    /// 取栈顶帧的寄存器值；快照里没有该寄存器返回 `None`。
    fn reg(&mut self, reg: u16) -> Option<u64>;
}

/// 一帧：程序计数器与栈指针。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    /// 程序计数器。非栈顶帧的是返回地址，落在调用指令之后。
    pub pc: u64,
    /// 栈指针。
    pub sp: u64,
}

/// 逐帧推进的走查器。
pub struct Walker<'a, C: Context> {
    hdr: &'a EhFrameHdr<'a>,
    eh: &'a EhFrame<'a>,
    arch: Arch,
    ctx: C,
    cur: Frame,
    top: bool,
    vals: [Option<u64>; NREGS],
}

impl<'a, C: Context> Walker<'a, C> {
    /// 从栈顶帧起走：`pc` 是停下处的程序计数器，寄存器快照取自 `ctx`。
    pub fn new(
        hdr: &'a EhFrameHdr<'a>,
        eh: &'a EhFrame<'a>,
        arch: Arch,
        mut ctx: C,
        pc: u64,
    ) -> Result<Self, Error> {
        let sp_reg = usize::from(arch.sp_reg);
        if sp_reg >= NREGS {
            return Err(Error::BadFormat);
        }
        let mut vals = [None; NREGS];
        for (i, slot) in vals.iter_mut().enumerate() {
            *slot = ctx.reg(u16::try_from(i).unwrap_or(u16::MAX));
        }
        let sp = vals[sp_reg].ok_or(Error::BadFrame)?;
        Ok(Self { hdr, eh, arch, ctx, cur: Frame { pc, sp }, top: true, vals })
    }
    /// 当前帧。
    pub fn frame(&self) -> Frame {
        self.cur
    }
    /// 当前帧是否栈顶帧。
    pub fn is_top(&self) -> bool {
        self.top
    }
    /// 推进到调用者帧并返回它；链尾返回 `None`。
    pub fn step(&mut self) -> Result<Option<Frame>, Error> {
        let ptr = self.eh.ptr_size();
        // 栈顶帧按 pc 本身查行；其后各帧的 pc 是返回地址，退一格落在调用指令上。
        let probe = if self.top {
            self.cur.pc
        } else {
            match self.cur.pc.checked_sub(1) {
                Some(p) => p,
                None => return Ok(None),
            }
        };
        let mut rules = [Rule::Undefined; NREGS];
        let cfa;
        let ra_reg;
        match self.hdr.find_fde(probe, self.eh)? {
            Some(fde) => {
                let row = fde.row_at(probe)?;
                cfa = row.cfa().ok_or(Error::BadFrame)?;
                ra_reg =
                    usize::try_from(fde.cie().ra_reg).ok().filter(|r| *r < NREGS).ok_or(Error::BadFormat)?;
                for (i, slot) in rules.iter_mut().enumerate() {
                    *slot = row.rule(i);
                }
            }
            // 栈顶帧落在没有 FDE 的代码上：按叶子函数推断——返回地址仍在
            // 返回地址寄存器里，栈指针不动。只做这一步，推断出的帧若仍无
            // 展开信息即链尾。
            None => {
                let ra = match (self.top, self.arch.ra_reg) {
                    (true, Some(ra)) => usize::from(ra),
                    _ => return Ok(None),
                };
                if ra >= NREGS {
                    return Err(Error::BadFormat);
                }
                cfa = Cfa { reg: self.arch.sp_reg, off: 0 };
                rules[ra] = Rule::SameValue;
                ra_reg = ra;
            }
        }
        let sp_reg = usize::from(self.arch.sp_reg);
        let base = self.vals[usize::from(cfa.reg)].ok_or(Error::BadFrame)?;
        let sp = base.checked_add_signed(cfa.off).ok_or(Error::BadFrame)?;
        let ra = match rules[ra_reg] {
            Rule::Offset(off) => {
                let addr = sp.checked_add_signed(i64::from(off)).ok_or(Error::BadFrame)?;
                Some(read_ptr(&mut self.ctx, addr, ptr)?)
            }
            Rule::SameValue => self.vals[ra_reg],
            // 叶子函数：栈顶帧的返回地址还在寄存器里；非栈顶帧遇 undefined 即链尾。
            Rule::Undefined => {
                if self.top && self.arch.ra_reg == Some(ra_reg as u16) {
                    self.vals[ra_reg]
                } else {
                    None
                }
            }
        };
        // 返回地址为 0 即链尾。
        let Some(ra) = ra.filter(|v| *v != 0) else {
            return Ok(None);
        };
        if ra == self.cur.pc && sp == self.cur.sp {
            return Err(Error::NoProgress);
        }
        // 调用者帧的寄存器值：读不到的按无值处理（返回地址那一格上面已单独拒）。
        let mut next = [None; NREGS];
        for i in 0..NREGS {
            next[i] = match rules[i] {
                Rule::Undefined => None,
                Rule::SameValue => self.vals[i],
                Rule::Offset(off) => sp
                    .checked_add_signed(i64::from(off))
                    .and_then(|a| read_ptr(&mut self.ctx, a, ptr).ok()),
            };
        }
        // CFA 就是调用者帧的栈指针。
        next[sp_reg] = Some(sp);
        self.vals = next;
        self.cur = Frame { pc: ra, sp };
        self.top = false;
        Ok(Some(self.cur))
    }
}

fn read_ptr<C: Context>(ctx: &mut C, addr: u64, ptr: u8) -> Result<u64, Error> {
    let mut buf = [0u8; 8];
    if !ctx.read(addr, &mut buf[..usize::from(ptr)]) {
        return Err(Error::ReadFault(addr));
    }
    Ok(if ptr == 8 {
        u64::from_le_bytes(buf)
    } else {
        u64::from(u32::from_le_bytes(buf[..4].try_into().unwrap()))
    })
}
