//! `.eh_frame_hdr` 与 `.eh_frame` 的解析面：二分表定位、CIE 与 FDE 记录、
//! 截断与坏长度的拒绝。夹具全是手构字节。
mod common;

use berry_unwind::{pe, Cfa, EhFrame, EhFrameHdr, Error};
use common::*;

#[test]
fn single_cie_multiple_fdes() {
    let mut o = scenario_a();
    let (eh, hd) = o.finish();
    assert_eq!(hd.fde_count(), 3);
    assert_eq!(hd.eh_frame_ptr(), EH);
    let f = hd.find_fde(0x1010, &eh).unwrap().unwrap();
    assert_eq!((f.pc_begin, f.pc_range), (0x1000, 0x40));
    let g = hd.find_fde(0x113f, &eh).unwrap().unwrap();
    assert_eq!((g.pc_begin, g.pc_range), (0x1040, 0x100));
    assert_eq!(hd.find_fde(0x1140, &eh).unwrap().unwrap().pc_range, 0x40);
    // 三条 FDE 共用同一个 CIE：位置步长因子 1、偏移步长因子 -8、返回地址在 x30。
    assert_eq!(f.cie().addr, g.cie().addr);
    assert_eq!((f.cie().code_align, f.cie().data_align, f.cie().ra_reg), (1, -8, u64::from(RA)));
    assert_eq!(f.cie().fde_ptr_enc, ENC);
    // 函数之间的空隙、表首之前与末函数之后都找不到。
    for pc in [0xfff_u64, 0x1180, 0] {
        assert!(hd.find_fde(pc, &eh).unwrap().is_none(), "pc {pc:#x}");
    }
}

#[test]
fn binary_search_table_lookup() {
    let mut o = Obj::new();
    let c = o.cie(ENC, -8, u64::from(RA), &[]);
    let n = 64u64;
    for i in 0..n {
        o.fde(c, 0x2_0000 + i * 0x40, 0x20, &[]);
    }
    let (eh, hd) = o.finish();
    assert_eq!(hd.fde_count(), n as usize);
    for i in 0..n {
        let base = 0x2_0000 + i * 0x40;
        // 区间首、中、尾（最后一字节）都落到第 i 项。
        for off in [0_u64, 0x10, 0x1f] {
            let f = hd.find_fde(base + off, &eh).unwrap().unwrap_or_else(|| panic!("第 {i} 项偏移 {off:#x}"));
            assert_eq!((f.pc_begin, f.pc_range), (base, 0x20), "第 {i} 项偏移 {off:#x}");
        }
        // 空隙里的地址二分落到前一项，但不在其区间内。
        assert!(hd.find_fde(base + 0x20, &eh).unwrap().is_none(), "第 {i} 项之后的空隙");
    }
    assert!(hd.find_fde(0x2_0000 + n * 0x40, &eh).unwrap().is_none());
}

#[test]
fn hdr_encoding_matrix() {
    let mut o = scenario_a();
    let e = o.entries.clone();
    let (eh, _) = o.finish();
    let fixed = pe::DATAREL | pe::SDATA4;
    for tbl in [fixed, pe::SDATA4, pe::ABSPTR, pe::PCREL | pe::SDATA4, pe::UDATA2, pe::DATAREL | pe::SDATA2, pe::SDATA8, pe::UDATA8] {
        let h = hdr(&e, ENC, pe::UDATA4, tbl);
        let hd = EhFrameHdr::parse(&h, HD, &eh).unwrap_or_else(|x| panic!("表编码 {tbl:#04x}：{x:?}"));
        assert_eq!(hd.find_fde(0x1050, &eh).unwrap().unwrap().pc_begin, 0x1040, "表编码 {tbl:#04x}");
    }
    for eh_enc in [pe::ABSPTR, ENC, fixed, pe::PCREL] {
        let h = hdr(&e, eh_enc, pe::UDATA4, fixed);
        let parsed = EhFrameHdr::parse(&h, HD, &eh).unwrap_or_else(|x| panic!("eh_frame_ptr 编码 {eh_enc:#04x}：{x:?}"));
        assert_eq!(parsed.eh_frame_ptr(), EH);
    }
    for cnt in [pe::UDATA4, pe::ULEB128, pe::ABSPTR, pe::SDATA4, pe::UDATA2] {
        let h = hdr(&e, ENC, cnt, fixed);
        let parsed = EhFrameHdr::parse(&h, HD, &eh).unwrap_or_else(|x| panic!("计数字段编码 {cnt:#04x}：{x:?}"));
        assert_eq!(parsed.fde_count(), 3);
    }
    // 空表：条数为 0，任何地址都找不到，但头本身合法。
    let h = hdr(&[], ENC, pe::UDATA4, fixed);
    let hd = EhFrameHdr::parse(&h, HD, &eh).unwrap();
    assert_eq!(hd.fde_count(), 0);
    assert!(hd.find_fde(0x1010, &eh).unwrap().is_none());
}

#[test]
fn hdr_rejects_bad_header_and_table() {
    let mut o = scenario_a();
    let e = o.entries.clone();
    o.finish();
    let hd = o.hd.clone();
    let eh = EhFrame::new(&o.eh, EH, 8).unwrap();
    let fixed = pe::DATAREL | pe::SDATA4;
    let table = |entries: &[(u64, u64)], cnt: u8, tbl: u8| hdr(entries, ENC, cnt, tbl);
    // 节地址给错：头里的 .eh_frame 地址对不上。
    assert_eq!(EhFrameHdr::parse(&hd, HD + 1, &eh).err(), Some(Error::BadFormat));
    // 版本域外。
    let mut v2 = hd.clone();
    v2[0] = 2;
    assert_eq!(EhFrameHdr::parse(&v2, HD, &eh).err(), Some(Error::BadFormat));
    // 表截断、头本身截断。
    assert_eq!(EhFrameHdr::parse(&hd[..hd.len() - 1], HD, &eh).err(), Some(Error::Truncated));
    assert_eq!(EhFrameHdr::parse(&hd[..3], HD, &eh).err(), Some(Error::Truncated));
    assert_eq!(EhFrameHdr::parse(&[], HD, &eh).err(), Some(Error::Truncated));
    // 无序与重键。
    let mut swapped = e.clone();
    swapped.swap(0, 1);
    assert_eq!(EhFrameHdr::parse(&table(&swapped, pe::UDATA4, fixed), HD, &eh).err(), Some(Error::BadFormat));
    let dup = vec![(e[0].0, e[0].1), (e[0].0, e[1].1), e[2]];
    assert_eq!(EhFrameHdr::parse(&table(&dup, pe::UDATA4, fixed), HD, &eh).err(), Some(Error::BadFormat));
    // FDE 指针落在 .eh_frame 之外。
    let out = vec![(e[0].0, EH - 8), e[1], e[2]];
    assert_eq!(EhFrameHdr::parse(&table(&out, pe::UDATA4, fixed), HD, &eh).err(), Some(Error::BadFormat));
    // 计数字段不许省略；表项不许缺席。
    let mut omit_count = table(&e, pe::UDATA4, fixed);
    omit_count[2] = pe::OMIT;
    assert_eq!(EhFrameHdr::parse(&omit_count, HD, &eh).err(), Some(Error::UnsupportedEncoding(pe::OMIT)));
    let mut omit = table(&[], pe::UDATA4, fixed);
    omit[3] = pe::OMIT;
    assert_eq!(EhFrameHdr::parse(&omit, HD, &eh).err(), Some(Error::UnsupportedEncoding(pe::OMIT)));
    // 表项变长编码做不成二分；不支持的应用部与 indirect 位同样拒。
    for tbl in [pe::ULEB128, pe::SLEB128, pe::TEXTREL | pe::SDATA4, pe::FUNCREL | pe::SDATA4, 0x70 | pe::SDATA4, 0x80 | fixed] {
        let err = EhFrameHdr::parse(&table(&[], pe::UDATA4, tbl), HD, &eh).err();
        assert_eq!(err, Some(Error::UnsupportedEncoding(tbl)), "表编码 {tbl:#04x}");
    }
    // .eh_frame 地址与计数字段的编码不在支持域。
    for (slot, enc) in [(1_u8, pe::TEXTREL), (2, 0x08)] {
        let mut h = table(&[], pe::UDATA4, fixed);
        h[usize::from(slot)] = enc;
        assert_eq!(EhFrameHdr::parse(&h, HD, &eh).err(), Some(Error::UnsupportedEncoding(enc)));
    }
}

#[test]
fn fde_pointer_encoding_matrix() {
    for enc in [pe::ABSPTR, pe::ULEB128, pe::UDATA2, pe::UDATA4, pe::UDATA8, pe::SLEB128, pe::SDATA2, pe::SDATA4, pe::SDATA8, pe::PCREL, ENC, pe::PCREL | pe::SDATA8] {
        let mut o = Obj::new();
        let c = o.cie(enc, -8, u64::from(RA), &[]);
        let off = fde_full(&mut o.eh, c, 0x1000, 0x40, enc, &[0], &[0x0c, SP, 0], 8);
        o.index(0x1000, off);
        let (eh, hd) = o.finish();
        let found = hd.find_fde(0x1010, &eh).unwrap_or_else(|x| panic!("编码 {enc:#04x}：{x:?}"));
        let f = found.unwrap_or_else(|| panic!("编码 {enc:#04x} 没找到 FDE"));
        assert_eq!((f.pc_begin, f.pc_range), (0x1000, 0x40), "编码 {enc:#04x}");
        assert_eq!(f.cie().fde_ptr_enc, enc);
    }
}

#[test]
fn fde_pointer_encoding_outside_domain_is_rejected() {
    // datarel 在 FDE 里没有基。
    for enc in [pe::DATAREL | pe::SDATA4, pe::TEXTREL | pe::ABSPTR, pe::FUNCREL | pe::SDATA4, 0x50 | pe::SDATA4, 0x80 | pe::ABSPTR] {
        let mut o = Obj::new();
        let c = o.cie(enc, -8, u64::from(RA), &[]);
        let off = fde_full(&mut o.eh, c, 0x1000, 0x40, enc & 0x0f, &[0], &[], 8);
        let eh = EhFrame::new(&o.eh, EH, 8).unwrap();
        assert_eq!(eh.fde_at(off).err(), Some(Error::UnsupportedEncoding(enc)), "编码 {enc:#04x}");
    }
}

#[test]
fn bad_record_lengths_are_rejected() {
    // 长度越过节尾。
    let mut b = Vec::new();
    b.extend_from_slice(&0x20u32.to_le_bytes());
    b.extend_from_slice(&[0u8; 8]);
    assert_eq!(EhFrame::new(&b, EH, 8).unwrap().fde_at(0).err(), Some(Error::BadLength));
    // 装不下标识字段、64 位扩展长度、终止记录（长度 0）。
    for len in [3_u32, u32::MAX, 0] {
        let bytes = len.to_le_bytes();
        let eh = EhFrame::new(&bytes, EH, 8).unwrap();
        assert_eq!(eh.fde_at(0).err(), Some(Error::BadLength), "长度 {len:#x}");
    }
    // 长度字段本身读不全。
    assert_eq!(EhFrame::new(&[1, 2, 3], EH, 8).unwrap().fde_at(0).err(), Some(Error::BadLength));
    // 指针宽度只认 4 或 8。
    assert_eq!(EhFrame::new(&[], EH, 2).err(), Some(Error::BadFormat));
}

#[test]
fn truncated_records_are_rejected() {
    let mut eh = Vec::new();
    // CIE 的位置步长因子 LEB128 没写完。
    let mut body = B::new(0, 8);
    body.u32(0);
    body.u8(1);
    body.bytes(b"z\0");
    body.u8(0x80);
    let c8 = raw(&mut eh, &body.v);
    // CIE 的 augmentation 数据越过记录尾。
    let mut body = B::new(0, 8);
    body.u32(0);
    body.u8(1);
    body.bytes(b"zR\0");
    body.uleb(1);
    body.sleb(-8);
    body.u8(RA);
    body.uleb(9);
    body.u8(ENC);
    let c9 = raw(&mut eh, &body.v);
    // 合法 CIE，供下面两条 FDE 挂靠。
    let c = cie(&mut eh, ENC, -8, u64::from(RA), &[]);
    // FDE 只剩 CIE 指针：PC 区间在记录中途结束。
    let mut body = B::new(0, 8);
    body.u32((eh.len() + 4 - c) as u32);
    let f0 = raw(&mut eh, &body.v);
    // FDE 的 augmentation 数据长度越过记录尾。
    let mut body = B::new(0, 8);
    body.u32((eh.len() + 4 - c) as u32);
    body.u8(4);
    let f1 = raw(&mut eh, &body.v);
    let f = EhFrame::new(&eh, EH, 8).unwrap();
    for off in [c8, c9] {
        assert_eq!(f.cie_at(off).err(), Some(Error::Truncated), "CIE 偏移 {off:#x}");
    }
    for off in [f0, f1] {
        assert_eq!(f.fde_at(off).err(), Some(Error::Truncated), "FDE 偏移 {off:#x}");
    }
}

#[test]
fn overlong_leb128_is_rejected_not_wrapped() {
    // 十字节 LEB128 的第 10 字节只落得到第 64 位：ULEB 载荷只许 0 或 1，SLEB 只许 0 或 0x7f。
    // 界外的值放不进 64 位，必须拒，不能把高位丢掉后照常收；第 10 字节带续位即十一字节以上，同样拒。
    fn leb10(out: &mut Vec<u8>, low63: u64, top: u8) {
        for i in 0..9 {
            out.push(((low63 >> (7 * i)) & 0x7f) as u8 | 0x80);
        }
        out.push(top);
    }
    fn leb10n(low63: u64, top: u8) -> Vec<u8> {
        let mut v = Vec::new();
        leb10(&mut v, low63, top);
        v
    }
    let row = |prog: &[u8]| -> Result<berry_unwind::Row, Error> {
        let mut eh = Vec::new();
        let c = cie(&mut eh, ENC, -8, u64::from(RA), &[]);
        let f = fde(&mut eh, c, 0x1000, 0x40, ENC, prog);
        EhFrame::new(&eh, EH, 8).unwrap().fde_at(f).unwrap().row_at(0x1000)
    };
    // 界内：十字节形照常收。
    let top63 = (1u64 << 63) - 1;
    for (low63, top, want) in [(16_u64, 0x00_u8, 16_i64), (16, 0x01, i64::MIN + 16), (top63, 0x01, -1)] {
        let mut prog = vec![0x0c, SP];
        leb10(&mut prog, low63, top);
        assert_eq!(row(&prog).unwrap().cfa().map(|c| c.off), Some(want), "def_cfa 载荷 {top:#04x}");
    }
    // 界外：指令操作数——def_cfa 的 CFA 偏移与 offset 的 factored 值。
    for top in [0x02_u8, 0x03, 0x40, 0x41, 0x7e] {
        let mut prog = vec![0x0c, SP];
        leb10(&mut prog, 16, top);
        assert_eq!(row(&prog).err(), Some(Error::BadFormat), "def_cfa 载荷 {top:#04x}");
        let mut prog = vec![0x80 | 19];
        leb10(&mut prog, 2, top);
        assert_eq!(row(&prog).err(), Some(Error::BadFormat), "offset 载荷 {top:#04x}");
    }
    // 十一字节以上：第 10 字节带续位。
    for tail in [&[0x80_u8, 0x00][..], &[0x81, 0x7f, 0x00][..]] {
        let mut prog = vec![0x0c, SP];
        prog.extend(leb10n(16, tail[0]));
        prog.extend_from_slice(&tail[1..]);
        assert_eq!(row(&prog).err(), Some(Error::BadFormat), "续位 {tail:02x?}");
    }
    // 界外：记录头字段——CIE 的位置步长因子（ULEB）与偏移步长因子（SLEB）。
    let cie_row = |caf: &[u8], daf: &[u8]| -> Result<berry_unwind::Row, Error> {
        let mut eh = Vec::new();
        let mut body = B::new(0, 8);
        body.u32(0);
        body.u8(1);
        body.bytes(b"zR\0");
        body.bytes(caf);
        body.bytes(daf);
        body.u8(RA);
        body.u8(1);
        body.u8(ENC);
        let c = raw(&mut eh, &body.v);
        let f = fde(&mut eh, c, 0x1000, 0x40, ENC, &[0x0c, SP, 0]);
        EhFrame::new(&eh, EH, 8).unwrap().fde_at(f)?.row_at(0x1000)
    };
    assert!(cie_row(&leb10n(1, 0x00), &leb10n(8, 0x00)).is_ok());
    assert!(cie_row(&[1], &leb10n((-8i64 as u64) & top63, 0x7f)).is_ok());
    for top in [0x02_u8, 0x03, 0x40, 0x7e] {
        assert_eq!(cie_row(&leb10n(1, top), &[0x78]).err(), Some(Error::BadFormat), "位置步长因子载荷 {top:#04x}");
    }
    for top in [0x01_u8, 0x02, 0x3f, 0x40, 0x7e] {
        assert_eq!(cie_row(&[1], &leb10n(8, top)).err(), Some(Error::BadFormat), "偏移步长因子载荷 {top:#04x}");
    }
    for tail in [&[0x80_u8, 0x00][..], &[0xff, 0x00][..]] {
        let mut daf = leb10n(8, tail[0]);
        daf.extend_from_slice(&tail[1..]);
        assert_eq!(cie_row(&[1], &daf).err(), Some(Error::BadFormat), "偏移步长因子续位 {tail:02x?}");
    }
    // 界外：指针编码 ULEB128 的 pc_begin——丢掉高位后恰好还是合法地址，更得拒。
    let mut eh = Vec::new();
    let c = cie(&mut eh, pe::ULEB128, -8, u64::from(RA), &[]);
    let mut body = B::new(0, 8);
    body.u32((eh.len() as u64 + 4 - c as u64) as u32);
    leb10(&mut body.v, 0x1000, 0x02);
    body.uleb(0x40);
    body.u8(0);
    let f = raw(&mut eh, &body.v);
    assert_eq!(EhFrame::new(&eh, EH, 8).unwrap().fde_at(f).err(), Some(Error::BadFormat));
}

#[test]
fn fde_cie_pointer_must_land_on_a_cie() {
    let mut eh = Vec::new();
    let c = cie(&mut eh, ENC, -8, u64::from(RA), &[]);
    let a = fde(&mut eh, c, 0x1000, 0x40, ENC, &[]);
    // 指到另一条 FDE。
    let to_fde = fde_full(&mut eh, a, 0x1040, 0x40, ENC, &[0], &[], 8);
    // 倒退过头，落到节外。
    let far = eh.len() + 8;
    let out = fde_full(&mut eh, far, 0x1080, 0x40, ENC, &[0], &[], 8);
    let f = EhFrame::new(&eh, EH, 8).unwrap();
    assert_eq!(f.fde_at(a).unwrap().pc_begin, 0x1000);
    assert_eq!(f.fde_at(to_fde).err(), Some(Error::BadFormat));
    assert_eq!(f.fde_at(out).err(), Some(Error::BadFormat));
    // 标识为 0 的是 CIE：CIE 处读不出 FDE，FDE 处读不出 CIE。
    assert_eq!(f.fde_at(c).err(), Some(Error::BadFormat));
    assert_eq!(f.cie_at(a).err(), Some(Error::BadFormat));
}

#[test]
fn cie_versions_and_augmentation_forms() {
    let mut eh = Vec::new();
    let mut r = B::new(0, 8);
    r.u8(ENC);
    // 版本 3：返回地址寄存器按 ULEB128 写。
    let v3 = cie_full(&mut eh, 3, &[], b"zR", 1, -8, u64::from(RA), &r.v, &[]);
    // 版本 4：版本号后带地址大小（须等于指针宽度）与段选择器大小（须为 0）。
    let v4 = cie_full(&mut eh, 4, &[8, 0], b"zR", 1, -8, u64::from(RA), &r.v, &[]);
    // zPLR：人格指针与 LSDA 指针编码只按编码跳过。
    let mut plr = B::new(0, 8);
    plr.u8(pe::PCREL | pe::SDATA4);
    plr.u32(0x1234);
    plr.u8(pe::UDATA4);
    plr.u8(ENC);
    let zplr = cie_full(&mut eh, 1, &[], b"zPLR", 1, -8, u64::from(RA), &plr.v, &[]);
    let mut lsda = B::new(0, 8);
    lsda.uleb(4);
    lsda.u32(0x5678);
    // zS：信号帧标记，不带数据。
    let zs = cie_full(&mut eh, 1, &[], b"zRS", 1, -8, u64::from(RA), &r.v, &[]);
    // 空 augmentation：FDE 不带 augmentation 数据长度，pc 按指针宽。
    let plain = cie_full(&mut eh, 1, &[], b"", 1, -8, u64::from(RA), &[], &[]);
    // 初始指令照常落进 CIE。
    let init = [0x08, 20, 0x00];
    let with_init = cie_full(&mut eh, 1, &[], b"zR", 1, -8, u64::from(RA), &r.v, &init);
    let f0 = fde(&mut eh, v3, 0x1000, 0x40, ENC, &[]);
    let f1 = fde(&mut eh, v4, 0x1040, 0x40, ENC, &[]);
    let f2 = fde_full(&mut eh, zplr, 0x1080, 0x40, ENC, &lsda.v, &[], 8);
    let f3 = fde(&mut eh, zs, 0x10c0, 0x40, ENC, &[]);
    let f4 = fde_full(&mut eh, plain, 0x1100, 0x40, pe::ABSPTR, &[], &[], 8);
    let f5 = fde(&mut eh, with_init, 0x1140, 0x40, ENC, &[]);
    // 坏版本、版本 4 的地址大小不符或段选择器大小非零、不认识的 augmentation 字母、不以 z 起头的 augmentation 串。
    let bad = [
        cie_full(&mut eh, 2, &[], b"zR", 1, -8, u64::from(RA), &r.v, &[]),
        cie_full(&mut eh, 4, &[4, 0], b"zR", 1, -8, u64::from(RA), &r.v, &[]),
        cie_full(&mut eh, 4, &[8, 4], b"zR", 1, -8, u64::from(RA), &r.v, &[]),
        cie_full(&mut eh, 1, &[], b"zQ", 1, -8, u64::from(RA), &r.v, &[]),
        cie_full(&mut eh, 1, &[], b"x", 1, -8, u64::from(RA), &[], &[]),
    ];
    let f = EhFrame::new(&eh, EH, 8).unwrap();
    for off in [v3, v4, zplr, zs, plain, with_init] {
        let c = f.cie_at(off).unwrap_or_else(|x| panic!("偏移 {off:#x}：{x:?}"));
        assert_eq!((c.code_align, c.data_align, c.ra_reg), (1, -8, u64::from(RA)));
    }
    assert_eq!(f.cie_at(plain).unwrap().fde_ptr_enc, pe::ABSPTR);
    // 记录尾的补齐字节（nop）随指令一起给出。
    assert_eq!(&f.cie_at(with_init).unwrap().prog[..init.len()], &init[..]);
    for (off, pc) in [(f0, 0x1000_u64), (f1, 0x1040), (f2, 0x1080), (f3, 0x10c0), (f4, 0x1100), (f5, 0x1140)] {
        let d = f.fde_at(off).unwrap_or_else(|x| panic!("FDE 偏移 {off:#x}：{x:?}"));
        assert_eq!((d.pc_begin, d.pc_range), (pc, 0x40));
    }
    for off in bad {
        assert_eq!(f.cie_at(off).err(), Some(Error::BadFormat), "偏移 {off:#x}");
    }
}

#[test]
fn unknown_instructions_are_rejected_not_panicked() {
    // （指令字节，跟在后面的操作数字节）。
    let bad: &[(u8, &[u8])] = &[
        (0x01, &[0x10, 0x00, 0x00, 0x00]), // set_loc
        (0x05, &[]),                        // 保留
        (0x09, &[19, 20]),                  // register
        (0x0f, &[0x00, 0x00]),              // def_cfa_expression
        (0x10, &[19, 0x00]),                // expression
        (0x11, &[]),                        // 保留
        (0x12, &[0x08]),                    // GNU_args_size
        (0x2e, &[]),                        // GNU_window_save
        (0x30, &[]),                        // AARCH64_negate_ra_state
        (0x3f, &[]),                        // 保留
    ];
    for (op, ops) in bad {
        let mut prog = vec![0x0c, SP, 0x00, 0x40 | 8, *op];
        prog.extend_from_slice(ops);
        let mut o = Obj::new();
        let c = o.cie(ENC, -8, u64::from(RA), &[]);
        o.fde(c, 0x1000, 0x40, &prog);
        let (eh, hd) = o.finish();
        let f = hd.find_fde(0x1004, &eh).unwrap().unwrap();
        // 指令之前的行照常可算。
        assert_eq!(f.row_at(0x1004).unwrap().cfa(), Some(Cfa { reg: u16::from(SP), off: 0 }), "指令 {op:#04x}");
        assert_eq!(f.row_at(0x100c).err(), Some(Error::UnknownInstruction(*op)), "指令 {op:#04x}");
    }
}
