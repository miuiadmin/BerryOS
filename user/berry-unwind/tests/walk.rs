//! 栈走查：叶子与非叶子、返回地址链、链尾与读失败的处置。夹具全是手构字节。
mod common;

use berry_unwind::{Error, Frame, Walker, AARCH64, X86_64};
use common::*;

fn frame(pc: u64, sp: u64) -> Option<Frame> {
    Some(Frame { pc, sp })
}

#[test]
fn walks_leaf_caller_outer_chain() {
    let mut o = scenario_a();
    let (eh, hd) = o.finish();
    let mut w = Walker::new(&hd, &eh, AARCH64, stack_a(), 0x1010).unwrap();
    assert!(w.is_top());
    assert_eq!(w.frame(), Frame { pc: 0x1010, sp: 0x1fe0 });
    // 叶子：不建帧，返回地址还在 x30 里。
    assert_eq!(w.step().unwrap(), frame(0x1070, 0x1fe0));
    assert!(!w.is_top());
    // 调用者：CFA = sp + 32，返回地址存在 CFA - 24。
    assert_eq!(w.step().unwrap(), frame(0x1170, 0x2000));
    // 外层叶子的那一行没有返回地址规则：非栈顶帧到此为止。
    assert_eq!(w.step().unwrap(), None);
}

#[test]
fn leaf_without_fde_is_inferred_only_at_top() {
    let mut o = scenario_a();
    let (eh, hd) = o.finish();
    // 栈顶落在本对象没有任何 FDE 的地址上：按叶子推断，返回地址取 x30，栈指针不动。
    let mem = stack_a();
    let mut w = Walker::new(&hd, &eh, AARCH64, mem, 0x1300).unwrap();
    assert_eq!(w.frame(), Frame { pc: 0x1300, sp: 0x1fe0 });
    assert_eq!(w.step().unwrap(), frame(0x1070, 0x1fe0));
    assert_eq!(w.step().unwrap(), frame(0x1170, 0x2000));
    // 推断出的那一帧若仍没有展开信息：它是非栈顶帧，不再推断，链尾。
    let mem = Mem::new(0x1fe0, 0x1400);
    let mut w = Walker::new(&hd, &eh, AARCH64, mem, 0x1300).unwrap();
    assert_eq!(w.step().unwrap(), frame(0x1400, 0x1fe0));
    assert_eq!(w.step().unwrap(), None);
}

#[test]
fn top_frame_probes_pc_and_callers_probe_pc_minus_one() {
    let mut o = Obj::new();
    let c = o.cie(ENC, -8, u64::from(RA), &[]);
    // A：不建帧，返回地址存在 CFA - 8。B：建 16 字节帧。
    o.fde(c, 0x1000, 0x40, &[0x0c, SP, 0, 0x80 | 30, 1]);
    o.fde(c, 0x1040, 0x40, &[0x0c, SP, 16, 0x80 | 30, 1]);
    let (eh, hd) = o.finish();
    // 栈顶帧的 pc 恰是 B 的第一条指令：按 pc 查行落到 B（按 pc - 1 会落到 A）。
    let mem = Mem::new(0x2000, 0).cell(0x2008, 0x1170);
    let mut w = Walker::new(&hd, &eh, AARCH64, mem, 0x1040).unwrap();
    assert_eq!(w.step().unwrap(), frame(0x1170, 0x2010));
    // 非栈顶帧的 pc 是返回地址、恰等于 B 的起点：按 pc - 1 查行落到 A。
    let mem = Mem::new(0x2000, 0x1040).cell(0x1ff8, 0x1170);
    let mut w = Walker::new(&hd, &eh, AARCH64, mem, 0x1300).unwrap();
    assert_eq!(w.step().unwrap(), frame(0x1040, 0x2000));
    assert_eq!(w.step().unwrap(), frame(0x1170, 0x2000));
}

#[test]
fn x86_64_walks_through_stack_slots() {
    let mut o = Obj::new();
    // 返回地址寄存器是 16 号（rip），偏移步长 -8。
    let c = o.cie(ENC, -8, 16, &[]);
    // 叶子：CFA = rsp + 8，返回地址在 CFA - 8。调用者：建 16 字节帧。
    o.fde(c, 0x1000, 0x40, &[0x0c, 7, 8, 0x80 | 16, 1]);
    o.fde(c, 0x1040, 0x40, &[0x0c, 7, 24, 0x80 | 16, 1]);
    let (eh, hd) = o.finish();
    let mem = Mem::new(0, 0).reg(7, 0x2000).cell(0x2000, 0x1070).cell(0x2018, 0x1170);
    let mut w = Walker::new(&hd, &eh, X86_64, mem, 0x1008).unwrap();
    assert_eq!(w.step().unwrap(), frame(0x1070, 0x2008));
    assert_eq!(w.step().unwrap(), frame(0x1170, 0x2020));
    assert_eq!(w.step().unwrap(), None);
    // x86_64 没有持有返回地址的寄存器：栈顶帧落在无 FDE 的代码上不做叶子推断。
    let mem = Mem::new(0, 0).reg(7, 0x2000);
    let mut w = Walker::new(&hd, &eh, X86_64, mem, 0x1300).unwrap();
    assert_eq!(w.step().unwrap(), None);
}

#[test]
fn restored_register_feeds_the_next_cfa() {
    // 外层函数以恢复出来的 x29 为 CFA 基址：调用者帧里 x29 的值得是调用者存进栈的那个值。
    let mut o = Obj::new();
    let c = o.cie(ENC, -8, u64::from(RA), &[]);
    o.fde(c, 0x1000, 0x40, &[0x0c, SP, 0x00]);
    o.fde(c, 0x1040, 0x100, &[0x0c, SP, 32, 0x80 | 29, 4, 0x80 | 30, 3]);
    o.fde(c, 0x1140, 0x40, &[0x0c, 29, 0, 0x80 | 30, 0]);
    let (eh, hd) = o.finish();
    let mut w = Walker::new(&hd, &eh, AARCH64, stack_a(), 0x1010).unwrap();
    assert_eq!(w.step().unwrap(), frame(0x1070, 0x1fe0));
    assert_eq!(w.step().unwrap(), frame(0x1170, 0x2000));
    // x29 @ 调用者帧 = [0x2000 - 32] = 0x1fe0；返回地址 = [0x1fe0]。
    assert_eq!(w.step().unwrap(), frame(0x1fe0, 0x1fe0));
}

#[test]
fn chain_ends_quietly_on_zero_return_address() {
    let mut o = scenario_a();
    let (eh, hd) = o.finish();
    // 叶子栈顶帧的 x30 为 0。
    let mut w = Walker::new(&hd, &eh, AARCH64, Mem::new(0x1fe0, 0), 0x1010).unwrap();
    assert_eq!(w.step().unwrap(), None);
    // 存进栈的返回地址为 0。
    let mem = Mem::new(0x1fe0, 0x1070).cell(0x1fe8, 0);
    let mut w = Walker::new(&hd, &eh, AARCH64, mem, 0x1070).unwrap();
    assert_eq!(w.step().unwrap(), None);
}

#[test]
fn unreadable_return_address_slot_is_a_loud_error() {
    let mut o = scenario_a();
    let (eh, hd) = o.finish();
    // 栈顶停在调用者函数里：返回地址槽 0x1fe8 读不到。
    let mut w = Walker::new(&hd, &eh, AARCH64, Mem::new(0x1fe0, 0x1070), 0x1070).unwrap();
    assert_eq!(w.step(), Err(Error::ReadFault(0x1fe8)));
}

#[test]
fn frames_that_cannot_advance_are_rejected() {
    let mut o = Obj::new();
    let c = o.cie(ENC, -8, u64::from(RA), &[]);
    o.fde(c, 0x1000, 0x40, &[0x40 | 8, 0x0c, SP, 0]);
    o.fde(c, 0x1040, 0x40, &[0x0c, SP, 0, 0x08, 30]);
    let (eh, hd) = o.finish();
    // 栈顶帧停在 CFA 尚未定义的那一行。
    let mut w = Walker::new(&hd, &eh, AARCH64, Mem::new(0x2000, 0x1070), 0x1004).unwrap();
    assert_eq!(w.step(), Err(Error::BadFrame));
    // 栈顶快照缺栈指针。
    let mut mem = Mem::new(0x2000, 0x1070);
    mem.regs[usize::from(SP)] = None;
    assert_eq!(Walker::new(&hd, &eh, AARCH64, mem, 0x1010).err(), Some(Error::BadFrame));
    // 返回地址寄存器同值：推一帧之后程序计数器与栈指针都不变。
    let mut w = Walker::new(&hd, &eh, AARCH64, Mem::new(0x2000, 0x1044), 0x1300).unwrap();
    assert_eq!(w.step().unwrap(), frame(0x1044, 0x2000));
    assert_eq!(w.step(), Err(Error::NoProgress));
}
