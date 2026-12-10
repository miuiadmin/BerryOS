//! DWARF CFI 状态机的行语义：CFA 规则、寄存器规则、位置推进与状态栈。
mod common;

use berry_unwind::{pe, Cfa, EhFrame, Error, Rule};
use common::*;

/// 单函数对象：CIE 初始指令 `init`、偏移步长因子 `daf`、FDE 指令 `prog`。
fn obj(init: &[u8], daf: i64, prog: &[u8]) -> Obj {
    let mut o = Obj::new();
    let c = o.cie(ENC, daf, u64::from(RA), init);
    o.fde(c, 0x1000, 0x40, prog);
    o
}

fn row(o: &mut Obj, pc: u64) -> Result<berry_unwind::Row, Error> {
    let (eh, hd) = o.finish();
    hd.find_fde(pc, &eh).unwrap().unwrap().row_at(pc)
}

#[test]
fn negative_offsets_and_restore() {
    // CIE 初始指令把 r20 钉成同值；FDE 把 r19、r20、r30 存到 CFA - 16、- 24、- 8，8 字节后 restore 两个。
    let prog = [0x0c, SP, 16, 0x80 | 19, 2, 0x80 | 20, 3, 0x80 | 30, 1, 0x40 | 8, 0xc0 | 19, 0x06, 20];
    let mut o = obj(&[0x08, 20], -8, &prog);
    let (eh, hd) = o.finish();
    let f = hd.find_fde(0x1000, &eh).unwrap().unwrap();
    let r0 = f.row_at(0x1007).unwrap();
    assert_eq!(r0.cfa(), Some(Cfa { reg: u16::from(SP), off: 16 }));
    assert_eq!(r0.rule(19), Rule::Offset(-16));
    assert_eq!(r0.rule(20), Rule::Offset(-24));
    assert_eq!(r0.rule(30), Rule::Offset(-8));
    let r1 = f.row_at(0x1008).unwrap();
    // restore 回到 CIE 初始指令之后的状态：r19 没被钉过所以未定义，r20 被钉成同值。
    assert_eq!(r1.rule(19), Rule::Undefined);
    assert_eq!(r1.rule(20), Rule::SameValue);
    // 没被 restore 的照旧。
    assert_eq!(r1.rule(30), Rule::Offset(-8));
    assert_eq!(r1.cfa(), r0.cfa());
}

#[test]
fn def_cfa_negative_offset_follows_pointer_width() {
    let mut prog = vec![0x0c, SP];
    let mut u = B::new(0, 8);
    u.uleb((-16i64) as u64);
    let wide = u.v.clone();
    prog.extend(&wide);
    let mut o = obj(&[], -8, &prog);
    let (eh, hd) = o.finish();
    let cfa = hd.find_fde(0x1000, &eh).unwrap().unwrap().row_at(0x1000).unwrap().cfa();
    assert_eq!(cfa, Some(Cfa { reg: u16::from(SP), off: -16 }));
    // 32 位目标：同一个负数按 32 位写，读出来也是 -16。
    let mut eh = Vec::new();
    let c = cie(&mut eh, pe::ABSPTR, -8, u64::from(RA), &[]);
    let mut prog32 = vec![0x0c, SP];
    let mut u = B::new(0, 4);
    u.uleb(0xffff_fff0);
    prog32.extend(&u.v);
    let off = fde_full(&mut eh, c, 0x1000, 0x40, pe::ABSPTR, &[0], &prog32, 4);
    let cfa = EhFrame::new(&eh, EH, 4).unwrap().fde_at(off).unwrap().row_at(0x1000).unwrap().cfa();
    assert_eq!(cfa, Some(Cfa { reg: u16::from(SP), off: -16 }));
}

#[test]
fn remember_and_restore_state() {
    let mut o = obj(&[], -8, &[0x0c, SP, 16, 0x0a, 0x0c, SP, 32, 0x40 | 8, 0x0b, 0x40 | 8]);
    let (eh, hd) = o.finish();
    let f = hd.find_fde(0x1000, &eh).unwrap().unwrap();
    let off = |pc: u64| f.row_at(pc).unwrap().cfa().map(|c| c.off);
    // 记住 CFA = sp + 16，改成 sp + 32；8 字节后恢复。
    assert_eq!(off(0x1003), Some(32));
    assert_eq!(off(0x1007), Some(32));
    assert_eq!(off(0x1008), Some(16));
    assert_eq!(off(0x1010), Some(16));
}

#[test]
fn state_stack_caps_and_unmatched_restore() {
    let off = |prog: &[u8]| -> Result<Option<i64>, Error> {
        let mut o = obj(&[], -8, prog);
        let (eh, hd) = o.finish();
        hd.find_fde(0x1000, &eh).unwrap().unwrap().row_at(0x1000).map(|r| r.cfa().map(|c| c.off))
    };
    // 四层嵌套逐层退出，回到最初。
    let mut prog = vec![0x0c, SP, 0x00];
    for i in 1..=4_u8 {
        prog.extend_from_slice(&[0x0a, 0x0e, i]);
    }
    prog.extend_from_slice(&[0x0b, 0x0b, 0x0b, 0x0b]);
    assert_eq!(off(&prog), Ok(Some(0)));
    // 只退两层：停在第 2 层。
    let mut prog = vec![0x0c, SP, 0x00];
    for i in 1..=4_u8 {
        prog.extend_from_slice(&[0x0a, 0x0e, i]);
    }
    prog.extend_from_slice(&[0x0b, 0x0b]);
    assert_eq!(off(&prog), Ok(Some(2)));
    // 第五层 remember 即拒。
    let over = [0x0a; 5];
    assert_eq!(off(&over), Err(Error::StateOverflow));
    // 没有 remember 就 restore。
    let lone = [0x0b];
    assert_eq!(off(&lone), Err(Error::BadFormat));
}

#[test]
fn offset_forms_and_register_number_range() {
    // factored offset 为 0 按规范字面落成 Offset(0)（crate 头注「不执法面」）。
    let prog = [0x80 | 19, 0, 0x80 | 20, 5];
    assert_eq!(row(&mut obj(&[], -8, &prog), 0x1000).unwrap().rule(19), Rule::Offset(0));
    assert_eq!(row(&mut obj(&[], -8, &prog), 0x1000).unwrap().rule(20), Rule::Offset(-40));
    // 偏移步长为正。
    assert_eq!(row(&mut obj(&[], 4, &prog), 0x1000).unwrap().rule(20), Rule::Offset(20));
    // undefined、same_value 与扩展操作数形态；号数超出跟踪范围的寄存器规则被忽略，不报错。
    let mut hi = B::new(0, 8);
    hi.uleb(150);
    let mut prog = vec![0x07, 21, 0x08, 22, 0x08, 95, 0x07];
    prog.extend(&hi.v);
    prog.extend_from_slice(&[0x06]);
    prog.extend(&hi.v);
    let r = row(&mut obj(&[], -8, &prog), 0x1000).unwrap();
    assert_eq!(r.rule(21), Rule::Undefined);
    assert_eq!(r.rule(22), Rule::SameValue);
    assert_eq!(r.rule(95), Rule::SameValue);
}

#[test]
fn cfa_family_needs_a_defined_cfa() {
    // def_cfa_register 与 def_cfa_offset 在 def_cfa 之前：CFA 还没定义。
    for prog in [&[0x0d, SP][..], &[0x0e, 8][..]] {
        assert_eq!(row(&mut obj(&[], -8, prog), 0x1000).err(), Some(Error::BadFormat));
    }
    // 之后照常：先换成以 r29 为基，再改偏移。
    let r = row(&mut obj(&[], -8, &[0x0c, SP, 16, 0x0d, 29, 0x0e, 24]), 0x1000).unwrap();
    assert_eq!(r.cfa(), Some(Cfa { reg: 29, off: 24 }));
    // CFA 基址寄存器落在跟踪范围之外：算不出 CFA。
    let mut hi = B::new(0, 8);
    hi.uleb(150);
    let mut prog = vec![0x0c];
    prog.extend(&hi.v);
    prog.push(0);
    assert_eq!(row(&mut obj(&[], -8, &prog), 0x1000).err(), Some(Error::BadFormat));
}

#[test]
fn advance_loc_forms_move_rows() {
    // 短形、1 字节、2 字节、4 字节四种 advance_loc 依次把 CFA 偏移挪到 1、2、3、4。
    let prog = [0x0c, SP, 0, 0x40 | 4, 0x0e, 1, 0x02, 8, 0x0e, 2, 0x03, 8, 0, 0x0e, 3, 0x04, 8, 0, 0, 0, 0x0e, 4];
    let mut o = obj(&[], -8, &prog);
    let (eh, hd) = o.finish();
    let f = hd.find_fde(0x1000, &eh).unwrap().unwrap();
    let off = |pc: u64| f.row_at(pc).unwrap().cfa().map(|c| c.off);
    assert_eq!(off(0x1003), Some(0));
    assert_eq!((off(0x1004), off(0x100b)), (Some(1), Some(1)));
    assert_eq!((off(0x100c), off(0x1013)), (Some(2), Some(2)));
    assert_eq!((off(0x1014), off(0x101b)), (Some(3), Some(3)));
    assert_eq!(off(0x101c), Some(4));
}

#[test]
fn short_advance_loc_takes_all_six_bits() {
    // 短形 advance_loc 的增量占操作码低 6 位：1 到 63 逐个钉行界——新行恰从增量 d 起生效，
    // d 之前仍是旧行。只用偶数增量时，掩码丢了最低位（0x3f 变 0x3e）测不出来。
    let mut o = Obj::new();
    let c = o.cie(ENC, -8, u64::from(RA), &[]);
    for d in 1..=63_u64 {
        o.fde(c, 0x1_0000 + d * 0x100, 0x100, &[0x0c, SP, 0, (0x40 | d) as u8, 0x0e, 8]);
    }
    let (eh, hd) = o.finish();
    for d in 1..=63_u64 {
        let base = 0x1_0000 + d * 0x100;
        let f = hd.find_fde(base, &eh).unwrap().unwrap();
        let off = |pc: u64| f.row_at(pc).unwrap().cfa().map(|c| c.off);
        assert_eq!((off(base), off(base + d - 1)), (Some(0), Some(0)), "增量 {d}");
        assert_eq!((off(base + d), off(base + 0xff)), (Some(8), Some(8)), "增量 {d}");
    }
    // 位置步长因子 4：奇数增量 3 推 12 字节。
    let mut o = Obj::new();
    let mut r = B::new(0, 8);
    r.u8(ENC);
    let c = cie_full(&mut o.eh, 1, &[], b"zR", 4, -8, u64::from(RA), &r.v, &[]);
    o.fde(c, 0x2_0000, 0x100, &[0x0c, SP, 0, 0x40 | 3, 0x0e, 8]);
    let (eh, hd) = o.finish();
    let f = hd.find_fde(0x2_0000, &eh).unwrap().unwrap();
    let off = |pc: u64| f.row_at(pc).unwrap().cfa().map(|c| c.off);
    assert_eq!((off(0x2_000b), off(0x2_000c)), (Some(0), Some(8)));
}

#[test]
fn factored_offset_and_location_overflow_are_rejected() {
    // factored offset 乘步长溢出 64 位。
    let mut prog = vec![0x80 | 19];
    let mut u = B::new(0, 8);
    u.uleb(u64::MAX);
    prog.extend(&u.v);
    assert_eq!(row(&mut obj(&[], 8, &prog), 0x1000).err(), Some(Error::BadFormat));
    // 位置步长因子过大：两次推进后位置溢出。
    let mut r = B::new(0, 8);
    r.u8(ENC);
    let mut o = Obj::new();
    let c = cie_full(&mut o.eh, 1, &[], b"zR", u64::MAX, -8, u64::from(RA), &r.v, &[]);
    o.fde(c, 0x1000, 0x40, &[0x02, 2, 0x02, 2]);
    let (eh, hd) = o.finish();
    assert_eq!(hd.find_fde(0x1000, &eh).unwrap().unwrap().row_at(0x1000).err(), Some(Error::BadFormat));
}

#[test]
fn undefined_cfa_row_is_visible() {
    let mut o = obj(&[], -8, &[0x40 | 8, 0x0c, SP, 0]);
    let (eh, hd) = o.finish();
    let f = hd.find_fde(0x1000, &eh).unwrap().unwrap();
    assert_eq!(f.row_at(0x1007).unwrap().cfa(), None);
    assert_eq!(f.row_at(0x1008).unwrap().cfa(), Some(Cfa { reg: u16::from(SP), off: 0 }));
    // 区间之外的地址不算行。
    assert_eq!(f.row_at(0x1040).err(), Some(Error::BadFormat));
}

#[test]
fn saved_offset_beyond_32_bits_is_rejected() {
    // factored 0x2000_0000 乘步长 8 装不进 32 位。
    let mut prog = vec![0x80 | 19];
    let mut u = B::new(0, 8);
    u.uleb(0x2000_0000);
    prog.extend(&u.v);
    assert_eq!(row(&mut obj(&[], 8, &prog), 0x1000).err(), Some(Error::BadFormat));
    // 32 位以内照常。
    let mut prog = vec![0x80 | 19];
    let mut u = B::new(0, 8);
    u.uleb(0x0800_0000);
    prog.extend(&u.v);
    assert_eq!(row(&mut obj(&[], 8, &prog), 0x1000).unwrap().rule(19), Rule::Offset(0x4000_0000));
}
