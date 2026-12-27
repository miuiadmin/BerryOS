//! AMD64 RSP core registers available in the live x86 exception frame.
//! Stop at `ss`: no invented segment, floating-point or debug register values.

/// Little-endian `g`: 16 GPRs and RIP, followed by EFLAGS, CS and SS.
pub const G_LEN: usize = 17 * 8 + 3 * 4;
/// AMD64 register number of the stack pointer.
pub const SP: usize = 7;
/// AMD64 register number of the instruction pointer.
pub const PC: usize = 16;
/// GDB architecture name in the target description.
pub const ARCH: &str = "i386:x86-64";

macro_rules! core_regs {
    ($($name:literal),*) => {
        /// Names in GDB AMD64 register order, including the three 32-bit slots.
        pub const NAMES: [&str; 20] = [$($name,)* "eflags", "cs", "ss"];
        /// Minimal target description, served by the existing qXfer handler.
        pub const XML: &[u8] = concat!(
            "<target><architecture>i386:x86-64</architecture>",
            "<feature name=\"org.gnu.gdb.i386.core\">",
            $("<reg name=\"", $name, "\" bitsize=\"64\"/>",)*
            "<reg name=\"eflags\" bitsize=\"32\"/><reg name=\"cs\" bitsize=\"32\"/>",
            "<reg name=\"ss\" bitsize=\"32\"/></feature></target>"
        ).as_bytes();
    };
}

core_regs!(
    "rax", "rbx", "rcx", "rdx", "rsi", "rdi", "rbp", "rsp", "r8", "r9", "r10", "r11", "r12", "r13",
    "r14", "r15", "rip"
);

/// Encode exactly the low AMD64 core register set from the exception frame.
pub fn encode(values: &[u64; 20], out: &mut [u8]) -> Option<usize> {
    let out = out.get_mut(..G_LEN)?;
    let mut offset = 0;
    for (i, value) in values.iter().enumerate() {
        let size = if i <= PC { 8 } else { 4 };
        out[offset..offset + size].copy_from_slice(&value.to_le_bytes()[..size]);
        offset += size;
    }
    Some(offset)
}

/// Decode a complete core block only; never accept truncation or a foreign layout.
pub fn decode(block: &[u8]) -> Option<[u64; 20]> {
    if block.len() != G_LEN {
        return None;
    }
    let mut offset = 0;
    Some(core::array::from_fn(|i| {
        let size = if i <= PC { 8 } else { 4 };
        let mut bytes = [0; 8];
        bytes[..size].copy_from_slice(&block[offset..offset + size]);
        offset += size;
        u64::from_le_bytes(bytes)
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amd64_core_layout() {
        let mut values = core::array::from_fn(|i| i as u64);
        values[PC] = 0x1020_3040_5060_7080;
        let mut bytes = [0; G_LEN];
        assert_eq!(encode(&values, &mut bytes), Some(148));
        assert_eq!(&bytes[128..136], &values[PC].to_le_bytes());
        assert_eq!(&bytes[136..140], &17u32.to_le_bytes());
        assert_eq!(decode(&bytes), Some(values));
        assert_eq!(decode(&bytes[..147]), None);
        assert_eq!(encode(&values, &mut bytes[..147]), None);
        assert!(XML.len() < crate::frame::CAP);
        assert!(core::str::from_utf8(XML).unwrap().contains(ARCH));
        assert_eq!((NAMES[SP], NAMES[PC]), ("rsp", "rip"));
    }
}
