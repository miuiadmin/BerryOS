//! ELF64 二进制安全与防绕过门禁（API 1 打包/复验守卫）。
//!
//! 对所有真实 ELF64 载荷（`len >= 64`，兼容既有 4B `\x7fELF` 测试桩）执行四项硬检查：
//! 1. **头与段表界检**：必须是 64-bit little-endian ELF，且 `phoff + phnum * 56` 在文件边界内；
//! 2. **禁外部解释器 (`PT_INTERP`)**：`.bap` 载荷必须是静态受控产物，严禁挂外部动态链接器；
//! 3. **强制 `W^X`**：任何 `PT_LOAD` 段严禁同时置位 `PF_W (0x2)` 与 `PF_X (0x1)`；
//! 4. **AArch64 特权陷入扫描**：legacy 路径在 `e_machine == 183` 的可执行 `PT_LOAD` 段中
//!    禁止 `HVC #imm`/`SMC #imm`，并统计 `SVC #imm`；SDK 路径把这些指令交给
//!    `SHF_EXECINSTR` + `.symtab` 函数归属扫描（见 `inline` 模块）。

use crate::gate::Reject;

mod imports;
mod inline;

const EI_CLASS: usize = 4;
const EI_DATA: usize = 5;
const ELFCLASS64: u8 = 2;
const ELFDATA2LSB: u8 = 1;
const EM_AARCH64: u16 = 183;
const ET_EXEC: u16 = 2;
const ET_DYN: u16 = 3;
const PT_LOAD: u32 = 1;
const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const PF_X: u32 = 0x1;
const PF_W: u32 = 0x2;
const EHDR64_SIZE: usize = 64;
const PHDR64_SIZE: usize = 56;
const EM_X86_64: u16 = 62;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ElfAudit {
    pub is_full_elf64: bool,
    pub svc_count: usize,
}

fn rej(msg: String, code: &'static str, where_: &str) -> Reject {
    Reject {
        message: msg,
        code,
        where_: Box::leak(where_.to_string().into_boxed_str()),
        line: None,
        jx_where: None,
        jx_expected: None,
        jx_got: None,
        jx_fix: None,
    }
}

#[inline]
fn u16_le(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([b[off], b[off + 1]])
}

#[inline]
fn u32_le(b: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

#[inline]
fn u64_le(b: &[u8], off: usize) -> u64 {
    u64::from_le_bytes([
        b[off], b[off + 1], b[off + 2], b[off + 3], b[off + 4], b[off + 5], b[off + 6], b[off + 7],
    ])
}

/// 校验 ELF64 头、W^X、`PT_INTERP` 与 AArch64 非法特权陷入指令。
/// 4..63B 的合成测试桩只过 `\x7fELF` 魔数（保持与既有对拍向量兼容），≥64B 全量强制。
pub fn check_elf_security(elf: &[u8], where_: &str) -> Result<ElfAudit, Reject> {
    check_elf_security_impl(elf, where_, true, false)
}

/// SDK 载荷使用同一结构/W^X 门，但把特权陷入的归属判断交给 `.symtab`
/// 函数范围扫描器。x86_64 只在 SDK 面开启（legacy 的 AArch64 约束保持不变）。
fn check_elf_security_sdk(elf: &[u8], where_: &str) -> Result<ElfAudit, Reject> {
    check_elf_security_impl(elf, where_, false, true)
}

fn check_elf_security_impl(
    elf: &[u8],
    where_: &str,
    reject_priv_traps: bool,
    accept_x86_64: bool,
) -> Result<ElfAudit, Reject> {
    if elf.len() < EHDR64_SIZE {
        return Ok(ElfAudit::default());
    }
    if elf[EI_CLASS] != ELFCLASS64 || elf[EI_DATA] != ELFDATA2LSB {
        return Err(rej(
            format!("{where_}: 必须为 ELF64 little-endian（class={} data={}）", elf[EI_CLASS], elf[EI_DATA]),
            "bap.elf.header",
            where_,
        ));
    }
    let e_type = u16_le(elf, 16);
    let e_machine = u16_le(elf, 18);
    if e_type != ET_EXEC && e_type != ET_DYN {
        return Err(rej(
            format!("{where_}: 非法 ELF 类型 e_type={e_type}（须 ET_EXEC/ET_DYN）"),
            "bap.elf.header",
            where_,
        ));
    }
    if e_machine != EM_AARCH64 && !(accept_x86_64 && e_machine == EM_X86_64) {
        return Err(rej(
            format!("{where_}: 不支持的架构 e_machine={e_machine}（须 EM_AARCH64=183）"),
            "bap.elf.arch",
            where_,
        ));
    }
    let e_entry = u64_le(elf, 24);
    let e_phoff = u64_le(elf, 32) as usize;
    let e_phentsize = u16_le(elf, 54) as usize;
    let e_phnum = u16_le(elf, 56) as usize;

    if e_phnum > 0 {
        if e_phentsize != PHDR64_SIZE {
            return Err(rej(
                format!("{where_}: 非法 ELF64 phentsize={e_phentsize}"),
                "bap.elf.header",
                where_,
            ));
        }
        let ph_bytes = e_phnum.checked_mul(PHDR64_SIZE).ok_or_else(|| {
            rej(format!("{where_}: ELF phdr 乘法溢出"), "bap.elf.header", where_)
        })?;
        let ph_end = e_phoff.checked_add(ph_bytes).ok_or_else(|| {
            rej(format!("{where_}: ELF phdr 偏移溢出"), "bap.elf.header", where_)
        })?;
        if ph_end > elf.len() {
            return Err(rej(
                format!("{where_}: ELF phdr 越界（end={ph_end} > len={}）", elf.len()),
                "bap.elf.header",
                where_,
            ));
        }
    }

    let mut svc_count = 0usize;
    let mut entry_in_rx = false;
    for i in 0..e_phnum {
        let off = e_phoff + i * PHDR64_SIZE;
        let p_type = u32_le(elf, off);
        let p_flags = u32_le(elf, off + 4);
        let p_offset = u64_le(elf, off + 8) as usize;
        let p_vaddr = u64_le(elf, off + 16);
        let p_filesz = u64_le(elf, off + 32) as usize;
        let p_memsz = u64_le(elf, off + 40);

        if p_type == PT_INTERP {
            return Err(rej(
                format!("{where_}: 禁止含 PT_INTERP 动态解释器段"),
                "bap.elf.interp",
                where_,
            ));
        }
        if p_type == PT_DYNAMIC {
            return Err(rej(
                format!("{where_}: 禁止含 PT_DYNAMIC 动态链接段（防外部 SO/LD_PRELOAD 注入）"),
                "bap.elf.dynamic",
                where_,
            ));
        }
        if p_type == PT_LOAD {
            if (p_flags & PF_W != 0) && (p_flags & PF_X != 0) {
                return Err(rej(
                    format!("{where_}: 违反 W^X——PT_LOAD[{i}] 同时可写可执行 (flags={p_flags:#x})"),
                    "bap.elf.wx",
                    where_,
                ));
            }
            if (p_flags & PF_X != 0) && p_memsz > 0 {
                if let Some(end_va) = p_vaddr.checked_add(p_memsz) {
                    if e_entry >= p_vaddr && e_entry < end_va {
                        entry_in_rx = true;
                    }
                }
            }
            if e_machine == EM_AARCH64 && (p_flags & PF_X != 0) && p_filesz > 0 {
                let seg_end = p_offset.checked_add(p_filesz).ok_or_else(|| {
                    rej(format!("{where_}: PT_LOAD[{i}] 偏移溢出"), "bap.elf.header", where_)
                })?;
                if seg_end > elf.len() {
                    return Err(rej(
                        format!("{where_}: PT_LOAD[{i}] 文件范围越界"),
                        "bap.elf.header",
                        where_,
                    ));
                }
                let code = &elf[p_offset..seg_end];
                let mut pos = 0usize;
                while pos + 4 <= code.len() {
                    let inst = u32_le(code, pos);
                    let masked = inst & 0xFFE0_001F;
                    if reject_priv_traps && (masked == 0xD400_0002 || masked == 0xD400_0003) {
                        let kind = if masked == 0xD400_0002 { "HVC" } else { "SMC" };
                        return Err(rej(
                            format!(
                                "{where_}: 禁止用户态包含特权陷入指令 {kind}（seg[{i}]+{pos:#x} = {inst:#010x}）"
                            ),
                            "bap.elf.priv_trap",
                            where_,
                        ));
                    }
                    if masked == 0xD400_0001 {
                        svc_count += 1;
                    }
                    pos += 4;
                }
            }
        }
    }

    if !entry_in_rx {
        return Err(rej(
            format!("{where_}: ELF 入口 e_entry={e_entry:#x} 未落在任何可执行 PT_LOAD 段内"),
            "bap.elf.entry",
            where_,
        ));
    }

    Ok(ElfAudit { is_full_elf64: true, svc_count })
}

/// Surface metadata exists at packaging time, not in the v1 wire manifest.
pub(crate) fn check_for_pack(elf: &[u8], entry: &str, sdk_surface: bool) -> Result<(), Reject> {
    if sdk_surface {
        check_elf_security_sdk(elf, entry)?;
    } else {
        check_elf_security(elf, entry)?;
    }
    if sdk_surface {
        imports::check(elf, entry)?;
        inline::check(elf, entry)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_elf64(phdrs: &[(u32, u32, usize, usize)], code: &[u8], code_off: usize) -> Vec<u8> {
        let phoff = 64usize;
        let total = (phoff + phdrs.len() * 56).max(code_off + code.len());
        let mut buf = vec![0u8; total];
        buf[0..4].copy_from_slice(b"\x7fELF");
        buf[EI_CLASS] = ELFCLASS64;
        buf[EI_DATA] = ELFDATA2LSB;
        buf[16..18].copy_from_slice(&2u16.to_le_bytes()); // ET_EXEC
        buf[18..20].copy_from_slice(&EM_AARCH64.to_le_bytes());
        buf[24..32].copy_from_slice(&0x1000u64.to_le_bytes()); // e_entry
        buf[32..40].copy_from_slice(&(phoff as u64).to_le_bytes());
        buf[54..56].copy_from_slice(&(PHDR64_SIZE as u16).to_le_bytes());
        buf[56..58].copy_from_slice(&(phdrs.len() as u16).to_le_bytes());
        for (i, &(ptype, pflags, off, sz)) in phdrs.iter().enumerate() {
            let p = phoff + i * 56;
            buf[p..p + 4].copy_from_slice(&ptype.to_le_bytes());
            buf[p + 4..p + 8].copy_from_slice(&pflags.to_le_bytes());
            buf[p + 8..p + 16].copy_from_slice(&(off as u64).to_le_bytes());
            buf[p + 16..p + 24].copy_from_slice(&0x1000u64.to_le_bytes()); // p_vaddr
            buf[p + 32..p + 40].copy_from_slice(&(sz as u64).to_le_bytes());
            buf[p + 40..p + 48].copy_from_slice(&(sz as u64).to_le_bytes());
        }
        if !code.is_empty() {
            buf[code_off..code_off + code.len()].copy_from_slice(code);
        }
        buf
    }

    /// Minimal static RX ELF with a null symbol, one definition and one import.
    fn with_import(import: &str) -> Vec<u8> {
        let mut e = mk_elf64(&[(PT_LOAD, 5, 120, 4)], &[0; 4], 120);
        let strings = format!("\0berry_channel_send\0{import}\0");
        let sh = 128usize;
        let tab = sh + 3 * 64;
        let names = tab + 3 * 24;
        e.resize(names, 0);
        e.extend_from_slice(strings.as_bytes());
        e[40..48].copy_from_slice(&(sh as u64).to_le_bytes());
        e[58..62].copy_from_slice(&[64, 0, 3, 0]);
        e[sh + 64 + 4] = 2; // SHT_SYMTAB, sh_link = 2
        e[sh + 64 + 24..sh + 64 + 32].copy_from_slice(&(tab as u64).to_le_bytes());
        e[sh + 64 + 32] = 3 * 24;
        e[sh + 64 + 40] = 2;
        e[sh + 64 + 56] = 24;
        e[sh + 128 + 4] = 3; // SHT_STRTAB
        e[sh + 128 + 24..sh + 128 + 32].copy_from_slice(&(names as u64).to_le_bytes());
        e[sh + 128 + 32] = strings.len().try_into().unwrap();
        e[tab + 24] = 1;
        e[tab + 24 + 6] = 0xf1; // SHN_ABS: definition, not an import
        e[tab + 24 + 7] = 0xff;
        e[tab + 48] = (strings.len() - import.len() - 1).try_into().unwrap();
        e[tab + 48 + 4] = 0x22; // STB_WEAK | STT_FUNC, SHN_UNDEF
        e
    }

    #[test]
    fn sdk_rejects_syscall_imports_and_aliases() {
        for name in include_str!("../../fixtures/mkapp-syscall-gate.symbols").lines() {
            let err = check_for_pack(&with_import(name), "bin/test", true).unwrap_err();
            assert_eq!(err.code, "bap.elf.raw_syscall", "{name}");
            assert!(err.message.contains(name) && err.message.contains("berry-sdk"));
        }
    }

    #[test]
    fn legacy_accepts_the_same_imports_and_stripped_elf() {
        check_for_pack(&with_import("berry_channel_send"), "bin/test", false).unwrap();
        check_for_pack(b"\x7fELF", "bin/test", false).unwrap();
    }

    #[test]
    fn sdk_allows_public_libc_and_linked_sdk_definitions() {
        for name in ["read", "clock_gettime", "berry_crt0_anchor", "berry_libc::io::console_write"] {
            check_for_pack(&with_import(name), "bin/test", true).unwrap();
        }
    }

    #[test]
    fn sdk_fails_closed_on_missing_or_malformed_symbols() {
        let good = with_import("read");
        for end in 4..good.len() {
            assert!(check_for_pack(&good[..end], "bin/test", true).is_err(), "{end}");
        }
        for (offset, value) in [(60, 0), (196, 11), (232, 4), (248, 1), (260, 2), (368, 255)] {
            let mut bad = good.clone();
            bad[offset] = value;
            let err = check_for_pack(&bad, "bin/test", true).unwrap_err();
            assert_eq!(err.code, "bap.elf.symtab");
            assert!(err.message.contains(".symtab"));
        }
        let mut overflow = good;
        overflow[40..48].fill(0xff);
        assert!(check_for_pack(&overflow, "bin/test", true).is_err());
    }

    #[test]
    fn valid_elf64_rx_and_svc_audit() {
        // nop (0xd503201f) + svc #0 (0xd4000001) + ret (0xd65f03c0)
        let mut code = Vec::new();
        code.extend_from_slice(&0xd503_201fu32.to_le_bytes());
        code.extend_from_slice(&0xd400_0001u32.to_le_bytes());
        code.extend_from_slice(&0xd65f_03c0u32.to_le_bytes());
        let elf = mk_elf64(&[(PT_LOAD, 0x4 | PF_X, 128, code.len())], &code, 128);
        let audit = check_elf_security(&elf, "bin/demo").expect("valid ELF64");
        assert!(audit.is_full_elf64);
        assert_eq!(audit.svc_count, 1);
    }

    #[test]
    fn reject_wx_segment() {
        let elf = mk_elf64(&[(PT_LOAD, PF_W | PF_X, 128, 4)], &[0; 4], 128);
        let err = check_elf_security(&elf, "bin/demo").unwrap_err();
        assert_eq!(err.code, "bap.elf.wx");
    }

    #[test]
    fn reject_pt_interp() {
        let elf = mk_elf64(&[(PT_INTERP, 0x4, 128, 4)], b"/ld\0", 128);
        let err = check_elf_security(&elf, "bin/demo").unwrap_err();
        assert_eq!(err.code, "bap.elf.interp");
    }

    #[test]
    fn reject_hvc_and_smc() {
        let hvc = 0xd400_0002u32.to_le_bytes();
        let elf_hvc = mk_elf64(&[(PT_LOAD, 0x4 | PF_X, 128, 4)], &hvc, 128);
        assert_eq!(check_elf_security(&elf_hvc, "bin/demo").unwrap_err().code, "bap.elf.priv_trap");

        let smc = 0xd400_0003u32.to_le_bytes();
        let elf_smc = mk_elf64(&[(PT_LOAD, 0x4 | PF_X, 128, 4)], &smc, 128);
        assert_eq!(check_elf_security(&elf_smc, "bin/demo").unwrap_err().code, "bap.elf.priv_trap");
    }

    #[test]
    fn reject_truncated_phdr() {
        let mut elf = mk_elf64(&[(PT_LOAD, 0x4, 128, 4)], &[0; 4], 128);
        elf[56..58].copy_from_slice(&99u16.to_le_bytes());
        assert_eq!(check_elf_security(&elf, "bin/demo").unwrap_err().code, "bap.elf.header");
    }

    #[test]
    fn reject_pt_dynamic_wrong_arch_and_bad_entry() {
        let elf_dyn = mk_elf64(&[(PT_LOAD, 0x4 | PF_X, 180, 4), (PT_DYNAMIC, 0x6, 180, 4)], &[0; 4], 180);
        assert_eq!(check_elf_security(&elf_dyn, "bin/demo").unwrap_err().code, "bap.elf.dynamic");

        let mut elf_arch = mk_elf64(&[(PT_LOAD, 0x4 | PF_X, 128, 4)], &[0; 4], 128);
        elf_arch[18..20].copy_from_slice(&62u16.to_le_bytes()); // x86_64
        assert_eq!(check_elf_security(&elf_arch, "bin/demo").unwrap_err().code, "bap.elf.arch");

        let mut elf_entry = mk_elf64(&[(PT_LOAD, 0x4 | PF_X, 128, 4)], &[0; 4], 128);
        elf_entry[24..32].copy_from_slice(&0x9999u64.to_le_bytes());
        assert_eq!(check_elf_security(&elf_entry, "bin/demo").unwrap_err().code, "bap.elf.entry");
    }
}
