//! AArch64 的寄存器号位：GDB 目标描述的特性 `org.gnu.gdb.aarch64.core`，以及它在 `g` 包的
//! 寄存器块里的样子。号位的出处见 crate 头注「AArch64 号位」。

/// 目标描述里的一个寄存器：号位、名字、位宽。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reg {
    /// 号位：寄存器块里的次序，也是 `T` 包里寄存器对的键。
    pub num: u32,
    /// GDB 认的名字。
    pub name: &'static str,
    /// 位宽。
    pub bits: u32,
}

/// 特性 `org.gnu.gdb.aarch64.core` 的三十四个寄存器，按号位 0 到 33 排。
pub const CORE: [Reg; 34] = {
    let names = [
        "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7", "x8", "x9", "x10", "x11", "x12", "x13", "x14", "x15", "x16",
        "x17", "x18", "x19", "x20", "x21", "x22", "x23", "x24", "x25", "x26", "x27", "x28", "x29", "x30", "sp", "pc",
        "cpsr",
    ];
    let mut regs = [Reg { num: 0, name: "", bits: 0 }; 34];
    let mut i = 0;
    while i < 34 {
        // 前三十三个是 64 位，末尾的状态寄存器是 32 位
        regs[i] = Reg { num: i as u32, name: names[i], bits: if i == 33 { 32 } else { 64 } };
        i += 1;
    }
    regs
};

/// 栈指针 `sp` 的号位。
pub const SP: u32 = 31;

/// 程序计数器 `pc` 的号位。
pub const PC: u32 = 32;

/// 状态寄存器 `cpsr` 的号位。
pub const CPSR: u32 = 33;

/// `g` 包的寄存器块长度（字节）：三十三乘八加四。
pub const G_LEN: usize = 268;

/// 号位 `num` 的寄存器。
pub fn reg(num: u32) -> Option<&'static Reg> {
    CORE.get(num as usize)
}

/// 名字对应的号位。
pub fn reg_num(name: &str) -> Option<u32> {
    CORE.iter().find(|r| r.name == name).map(|r| r.num)
}

/// 号位 `num` 的寄存器在块里的字节偏移。
pub fn offset(num: u32) -> Option<usize> {
    reg(num)?;
    Some(8 * num as usize)
}

/// 从寄存器块里读出号位 `num` 的寄存器。AArch64 是小端目标，块里按目标字节序。
pub fn read(block: &[u8], num: u32) -> Option<u64> {
    let bytes = (reg(num)?.bits / 8) as usize;
    let part = block.get(offset(num)?..offset(num)? + bytes)?;
    let mut v = 0u64;
    for (i, &b) in part.iter().enumerate() {
        v |= (b as u64) << (8 * i);
    }
    Some(v)
}

/// 把一个寄存器写进寄存器块。位宽不够的高位丢掉；块太短或号位不认识返回 `false`。
pub fn write(block: &mut [u8], num: u32, value: u64) -> bool {
    let (Some(at), Some(r)) = (offset(num), reg(num)) else { return false };
    let bytes = (r.bits / 8) as usize;
    let Some(part) = block.get_mut(at..at + bytes) else { return false };
    for (i, b) in part.iter_mut().enumerate() {
        *b = (value >> (8 * i)) as u8;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::packet::{parse, put_hex, Hex, Parsed, Packet};
    use std::string::String;
    use std::vec::Vec;

    #[test]
    fn core_feature_table_matches_the_manual() {
        // 手册 AArch64 Features 一节列的次序，这里独立抄一遍，不拿被测的表自己算
        let mut want: Vec<String> = (0..=30).map(|i| format!("x{i}")).collect();
        want.extend(["sp", "pc", "cpsr"].map(String::from));
        assert_eq!(want.len(), 34);
        assert_eq!(want[30], "x30");
        for (num, name) in want.iter().enumerate() {
            let num = num as u32;
            let r = reg(num).expect("三十四个都在");
            assert_eq!((r.num, r.name, r.bits), (num, name.as_str(), if num == 33 { 32 } else { 64 }), "{name}");
            assert_eq!(reg_num(name), Some(num), "{name}");
        }
        // 条目点名的三个号位
        assert_eq!((reg(SP).unwrap().name, reg(PC).unwrap().name, reg(CPSR).unwrap().name), ("sp", "pc", "cpsr"));
        assert_eq!((SP, PC, CPSR), (31, 32, 33));
        // 特性里没有的名字、表外的号位
        for name in ["lr", "x31", "v0", "fpsr", "cpsr ", ""] {
            assert_eq!(reg_num(name), None, "{name:?}");
        }
        assert_eq!(reg(34), None);
        assert_eq!(offset(34), None);
        assert_eq!(G_LEN, 268);
        assert_eq!(CORE.iter().map(|r| (r.bits / 8) as usize).sum::<usize>(), G_LEN, "块长是各寄存器字节之和");
        assert_eq!(offset(CPSR), Some(264));
    }

    #[test]
    fn register_block_is_read_and_written_by_number() {
        let mut block = vec![0u8; G_LEN];
        // 每个寄存器写一个认得出来的值：最高字节是 01，次低字节是号位，最低字节取反
        for num in 0..34u32 {
            let v = 0x0100_0000_0000_0000 | (num as u64) << 8 | !(num as u8) as u64;
            assert!(write(&mut block, num, v), "号位 {num}");
            // cpsr 只有 32 位：最高字节丢掉
            let want = if num == 33 { (0x21u64 << 8) | 0xde } else { v };
            assert_eq!(read(&block, num), Some(want), "号位 {num}");
        }
        assert_eq!(&block[264..], &[0xde, 0x21, 0, 0], "cpsr 是块尾的四个字节");
        assert_eq!(&block[8..16], &[0xfe, 0x01, 0, 0, 0, 0, 0, 0x01], "x1：小端");
        assert_eq!(read(&block[..267], 33), None, "块短了读不到 cpsr");
        assert_eq!(read(&block[..8], 0), Some(read(&block, 0).unwrap()), "恰好够长的块读得到");
        assert_eq!(read(&block[..7], 0), None);
        assert_eq!(read(&[], 0), None);
        assert!(!write(&mut block[..267], 33, 0));
        assert!(!write(&mut block, 34, 0));
        assert_eq!(read(&block, 34), None);
        // 整块写成十六进制是 536 个字符；当成 `G` 包解回来，逐字节相同
        let mut g = vec![b'G'; 1 + 536];
        assert_eq!(put_hex(&block, &mut g[1..]), Ok(536));
        let Parsed::Packet(Packet::WriteRegs { data }) = parse(&g) else { panic!("G 包要解成写寄存器") };
        assert_eq!(data.len(), G_LEN);
        let back: Vec<u8> = data.iter().collect();
        assert_eq!(back, block);
        assert!(matches!(Hex::new(&g[1..534]), None), "533 位是奇数，不是十六进制数据");
    }
}
