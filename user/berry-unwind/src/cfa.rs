//! DWARF CFI 指令状态机：CFA 规则与寄存器规则。

use crate::read::Reader;
use crate::Error;

/// 展开链跟踪的寄存器规则数；号数达到它的寄存器规则不跟踪。
pub const NREGS: usize = 96;
/// `remember_state` 栈深帽。
pub const STATE_DEPTH: usize = 4;

/// 寄存器在调用者帧里的取值规则。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// 调用者帧里没有可恢复的值。
    Undefined,
    /// 调用者帧里的值与被调帧的当前值相同。
    SameValue,
    /// 保存于 CFA 加偏移处；偏移取 32 位，装不下即拒。
    Offset(i32),
}

/// CFA 规则：CFA = 寄存器值加偏移。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cfa {
    /// 基址寄存器的 DWARF 号。
    pub reg: u16,
    /// 偏移。
    pub off: i64,
}

#[derive(Clone, Copy)]
struct Snap {
    cfa: Option<Cfa>,
    regs: [Rule; NREGS],
}

const UNDEF: [Rule; NREGS] = [Rule::Undefined; NREGS];

/// 一行的展开结果：CFA 规则与各寄存器规则的只读视图。
#[derive(Clone, Copy)]
pub struct Row {
    cfa: Option<Cfa>,
    regs: [Rule; NREGS],
}

impl Row {
    /// 该行的 CFA 规则；`None` 表示到这一行尚未定义。
    pub fn cfa(&self) -> Option<Cfa> {
        self.cfa
    }
    /// 寄存器 `reg` 在该行的规则；号数超出跟踪范围的按 `Undefined`。
    pub fn rule(&self, reg: usize) -> Rule {
        self.regs.get(reg).copied().unwrap_or(Rule::Undefined)
    }
}

/// CFI 状态机：先吃 CIE 初始指令落定初始状态，再吃 FDE 指令走到目标行。
/// 定长数组承载全部状态，零堆分配。
#[derive(Clone)]
pub(crate) struct Machine {
    ptr: u8,
    cfa: Option<Cfa>,
    regs: [Rule; NREGS],
    initial: [Rule; NREGS],
    stack: [Snap; STATE_DEPTH],
    depth: usize,
}

impl Machine {
    pub(crate) fn new(ptr: u8) -> Self {
        Self {
            ptr,
            cfa: None,
            regs: UNDEF,
            initial: UNDEF,
            stack: [Snap { cfa: None, regs: UNDEF }; STATE_DEPTH],
            depth: 0,
        }
    }
    /// 吃 CIE 初始指令；此后的 `restore` 回到这一步落定的规则。
    pub(crate) fn init(&mut self, prog: &[u8], caf: u64, daf: i64) -> Result<(), Error> {
        self.exec(prog, caf, daf, None, true)?;
        self.initial = self.regs;
        self.depth = 0;
        Ok(())
    }
    /// 吃 FDE 指令，停在覆盖 `pc_off`（相对函数起点）的那一行。
    pub(crate) fn advance_to(&mut self, prog: &[u8], caf: u64, daf: i64, pc_off: u64) -> Result<(), Error> {
        self.exec(prog, caf, daf, Some(pc_off), false)
    }
    /// 取走过的那一行。
    pub(crate) fn into_row(self) -> Row {
        Row { cfa: self.cfa, regs: self.regs }
    }

    fn exec(&mut self, prog: &[u8], caf: u64, daf: i64, stop: Option<u64>, initial: bool) -> Result<(), Error> {
        let mut r = Reader::new(prog, 0);
        let mut loc: u64 = 0;
        while r.left() > 0 {
            let op = r.u8()?;
            let delta = match op {
                // DW_CFA_advance_loc1 / 2 / 4 与短形 DW_CFA_advance_loc。
                0x02 => Some(u64::from(r.u8()?)),
                0x03 => Some(u64::from(r.u16()?)),
                0x04 => Some(u64::from(r.u32()?)),
                0x40..=0x7f => Some(u64::from(op & 0x3f)),
                // DW_CFA_nop。
                0x00 => None,
                _ => {
                    self.apply(&mut r, op, daf, initial)?;
                    None
                }
            };
            if let Some(delta) = delta {
                let next = loc
                    .checked_add(delta.checked_mul(caf).ok_or(Error::BadFormat)?)
                    .ok_or(Error::BadFormat)?;
                // 目标行从 `next` 才开始：当前行就是覆盖目标位置的行。
                if stop.map_or(false, |s| next > s) {
                    break;
                }
                loc = next;
            }
        }
        Ok(())
    }

    fn apply(&mut self, r: &mut Reader, op: u8, daf: i64, initial: bool) -> Result<(), Error> {
        match op {
            // DW_CFA_def_cfa。
            0x0c => {
                let reg = Self::cfa_reg(r.uleb()?)?;
                let off = self.wide(r.uleb()?);
                self.cfa = Some(Cfa { reg, off });
            }
            // DW_CFA_def_cfa_register。
            0x0d => {
                let reg = Self::cfa_reg(r.uleb()?)?;
                let off = self.cfa.ok_or(Error::BadFormat)?.off;
                self.cfa = Some(Cfa { reg, off });
            }
            // DW_CFA_def_cfa_offset。
            0x0e => {
                let off = self.wide(r.uleb()?);
                let reg = self.cfa.ok_or(Error::BadFormat)?.reg;
                self.cfa = Some(Cfa { reg, off });
            }
            // DW_CFA_undefined 与 DW_CFA_same_value。
            0x07 | 0x08 => {
                let reg = r.uleb()?;
                let rule = if op == 0x07 { Rule::Undefined } else { Rule::SameValue };
                self.set_opt(reg, rule);
            }
            // DW_CFA_offset。
            0x80..=0xbf => {
                let off = Self::factored(r.uleb()?, daf)?;
                self.regs[usize::from(op & 0x3f)] = Rule::Offset(off);
            }
            // DW_CFA_restore 与 DW_CFA_restore_extended。
            0xc0..=0xff | 0x06 => {
                let reg = if op == 0x06 { r.uleb()? } else { u64::from(op & 0x3f) };
                if reg < NREGS as u64 {
                    self.regs[reg as usize] =
                        if initial { Rule::Undefined } else { self.initial[reg as usize] };
                }
            }
            // DW_CFA_remember_state。
            0x0a => {
                let snap = Snap { cfa: self.cfa, regs: self.regs };
                let top = self.stack.get_mut(self.depth).ok_or(Error::StateOverflow)?;
                *top = snap;
                self.depth += 1;
            }
            // DW_CFA_restore_state。
            0x0b => {
                if self.depth == 0 {
                    return Err(Error::BadFormat);
                }
                self.depth -= 1;
                let snap = self.stack[self.depth];
                self.cfa = snap.cfa;
                self.regs = snap.regs;
            }
            other => return Err(Error::UnknownInstruction(other)),
        }
        Ok(())
    }

    /// CFA 基址寄存器必须在跟踪范围内，否则算不出 CFA。
    fn cfa_reg(v: u64) -> Result<u16, Error> {
        u16::try_from(v).ok().filter(|r| usize::from(*r) < NREGS).ok_or(Error::BadFormat)
    }
    /// `def_cfa` 的偏移是目标指针宽度的无符号值：按指针宽度符号扩展。
    fn wide(&self, v: u64) -> i64 {
        if self.ptr == 8 {
            v as i64
        } else {
            v as u32 as i32 as i64
        }
    }
    /// factored offset 乘偏移步长因子；装不进 32 位即拒。
    fn factored(v: u64, daf: i64) -> Result<i32, Error> {
        i32::try_from(i128::from(v) * i128::from(daf)).map_err(|_| Error::BadFormat)
    }
    fn set_opt(&mut self, reg: u64, rule: Rule) {
        if let Ok(i) = usize::try_from(reg) {
            if let Some(slot) = self.regs.get_mut(i) {
                *slot = rule;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Machine, Rule, NREGS, STATE_DEPTH};

    /// 「紧凑」的机判：规则表一份不超过 1 KB，状态机连同四层状态栈不超过 8 KB。
    #[test]
    fn state_machines_stay_compact() {
        assert_eq!(core::mem::size_of::<[Rule; NREGS]>(), NREGS * 8);
        let machine = core::mem::size_of::<Machine>();
        assert!(machine <= 8 * 1024, "状态机 {machine} 字节");
        assert!(machine >= (STATE_DEPTH + 2) * NREGS * 8, "状态机 {machine} 字节");
    }
}
