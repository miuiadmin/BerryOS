//! SDK surface inline syscall/trap scanner.
//!
//! The pattern table below is the one source for both architectures.  A hit
//! is permitted only when it lands inside a non-zero-sized `STT_FUNC` range
//! owned by the system crate prefixes; executable bytes without such a range
//! are deliberately fail-closed for SDK payloads.

use super::{u16_le, u32_le, u64_le, EHDR64_SIZE, EM_AARCH64, EM_X86_64};
use crate::gate::Reject;
use crate::json::esc;

const SHDR64_SIZE: usize = 64;
const SYM64_SIZE: usize = 24;
const SHF_EXECINSTR: u64 = 0x4;
const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const STT_FUNC: u8 = 2;
const SHN_UNDEF: u16 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pattern {
    Aarch64 {
        name: &'static str,
        value: u32,
        mask: u32,
    },
    X86_64 {
        name: &'static str,
        bytes: &'static [u8],
    },
}

// Keep this table as the only pattern definition.  The unit test below pins
// every documented opcode family, including the Rt-independent ESR MRS mask.
const INLINE_PATTERNS: &[Pattern] = &[
    Pattern::Aarch64 {
        name: "svc",
        value: 0xD400_0001,
        mask: 0xFFE0_001F,
    },
    Pattern::Aarch64 {
        name: "hvc",
        value: 0xD400_0002,
        mask: 0xFFE0_001F,
    },
    Pattern::Aarch64 {
        name: "smc",
        value: 0xD400_0003,
        mask: 0xFFE0_001F,
    },
    Pattern::Aarch64 {
        name: "mrs esr_el1",
        value: 0xD538_5200,
        mask: 0xFFFF_FFE0,
    },
    Pattern::Aarch64 {
        name: "mrs esr_el2",
        value: 0xD53C_5200,
        mask: 0xFFFF_FFE0,
    },
    Pattern::Aarch64 {
        name: "mrs esr_el3",
        value: 0xD53E_5200,
        mask: 0xFFFF_FFE0,
    },
    Pattern::X86_64 {
        name: "syscall",
        bytes: &[0x0F, 0x05],
    },
    Pattern::X86_64 {
        name: "int 0x80",
        bytes: &[0xCD, 0x80],
    },
    Pattern::X86_64 {
        name: "sysenter",
        bytes: &[0x0F, 0x34],
    },
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owner {
    System,
    App,
}

#[derive(Debug, Clone)]
struct Section<'a> {
    index: usize,
    kind: u32,
    flags: u64,
    addr: u64,
    bytes: &'a [u8],
    link: usize,
    entsize: u64,
}

#[derive(Debug, Clone)]
struct Function<'a> {
    name: &'a str,
    start: u64,
    end: u64,
    owner: Owner,
}

fn malformed(where_: &str, detail: impl Into<String>) -> Reject {
    super::rej(
        format!("{where_}: SDK ELF .symtab {}", detail.into()),
        "bap.elf.symtab",
        where_,
    )
}

fn bytes(elf: &[u8], offset: u64, len: u64) -> Option<&[u8]> {
    let start = usize::try_from(offset).ok()?;
    let size = usize::try_from(len).ok()?;
    let end = start.checked_add(size)?;
    elf.get(start..end)
}

fn symbol_owner(name: &str) -> Owner {
    if name.starts_with("berry_sys_")
        || name.starts_with("berry_libc_")
        || name.starts_with("__berry_")
        || name.starts_with("berry_sys::")
        || name.starts_with("berry_libc::")
    {
        return Owner::System;
    }

    // Legacy `_ZN9berry_sys...` and v0 `_RN..._9berry_sys...` manglings keep
    // the crate component length-prefixed.  Do not treat an arbitrary app
    // symbol merely containing the word as a system owner.
    for crate_name in ["berry_sys", "berry_libc"] {
        let needle = format!("{}{}", crate_name.len(), crate_name);
        if (name.starts_with("_ZN") || name.starts_with("_R")) && name.contains(&needle) {
            return Owner::System;
        }
    }
    Owner::App
}

fn pattern_name(pattern: Pattern) -> &'static str {
    match pattern {
        Pattern::Aarch64 { name, .. } | Pattern::X86_64 { name, .. } => name,
    }
}

fn function_for<'a>(
    functions: &'a [Function<'a>],
    address: u64,
    width: usize,
) -> Result<Option<&'a Function<'a>>, ()> {
    let end = address.checked_add(width as u64).ok_or(())?;
    let mut matches = functions
        .iter()
        .filter(|f| f.start <= address && end <= f.end)
        .collect::<Vec<_>>();
    if matches.is_empty() {
        return Ok(None);
    }
    if matches.iter().any(|f| f.owner != matches[0].owner) {
        return Err(());
    }
    matches.sort_by_key(|f| f.end - f.start);
    Ok(Some(matches[0]))
}

fn hit_at(bytes: &[u8], pos: usize, machine: u16) -> Option<(Pattern, usize)> {
    for &pattern in INLINE_PATTERNS {
        match pattern {
            Pattern::Aarch64 { value, mask, .. } if machine == EM_AARCH64 => {
                if pos % 4 == 0 && pos.checked_add(4).is_some_and(|end| end <= bytes.len()) {
                    let inst = u32_le(bytes, pos);
                    if inst & mask == value {
                        return Some((pattern, 4));
                    }
                }
            }
            Pattern::X86_64 { bytes: needle, .. } if machine == EM_X86_64 => {
                if pos
                    .checked_add(needle.len())
                    .is_some_and(|end| end <= bytes.len())
                    && &bytes[pos..pos + needle.len()] == needle
                {
                    return Some((pattern, needle.len()));
                }
            }
            _ => {}
        }
    }
    None
}

fn scan<'a>(
    elf: &'a [u8],
    entry: &str,
) -> Result<(Vec<Section<'a>>, Vec<Function<'a>>, u16), Reject> {
    if elf.len() < EHDR64_SIZE {
        return Err(malformed(entry, "缺少 ELF64 section header"));
    }
    let machine = u16_le(elf, 18);
    let shentsize = usize::from(u16_le(elf, 58));
    let shnum = usize::from(u16_le(elf, 60));
    let shoff = u64_le(elf, 40);
    if shentsize != SHDR64_SIZE || shnum == 0 {
        return Err(malformed(entry, "section header 形状无效"));
    }
    let shbytes = usize::try_from(shoff)
        .ok()
        .and_then(|off| {
            shnum
                .checked_mul(SHDR64_SIZE)
                .and_then(|len| off.checked_add(len))
        })
        .and_then(|end| elf.get(usize::try_from(shoff).ok()?..end))
        .ok_or_else(|| malformed(entry, "section header 越界"))?;

    let mut sections = Vec::with_capacity(shnum);
    for (index, header) in shbytes.chunks_exact(SHDR64_SIZE).enumerate() {
        let kind = u32_le(header, 4);
        let flags = u64_le(header, 8);
        let addr = u64_le(header, 16);
        let offset = u64_le(header, 24);
        let size = u64_le(header, 32);
        let link = usize::try_from(u64::from(u32_le(header, 40)))
            .map_err(|_| malformed(entry, "section link 溢出"))?;
        let entsize = u64_le(header, 56);
        let data = if kind == 8 {
            &[][..]
        } else {
            bytes(elf, offset, size)
                .ok_or_else(|| malformed(entry, format!("section {index} 越界")))?
        };
        sections.push(Section {
            index,
            kind,
            flags,
            addr,
            bytes: data,
            link,
            entsize,
        });
    }

    let symtabs: Vec<&Section<'_>> = sections.iter().filter(|s| s.kind == SHT_SYMTAB).collect();
    if symtabs.is_empty() {
        return Err(malformed(entry, "缺少 SHT_SYMTAB"));
    }
    let executable: Vec<&Section<'_>> = sections
        .iter()
        .filter(|s| s.flags & SHF_EXECINSTR != 0)
        .collect();
    let mut functions = Vec::new();
    for symtab in symtabs {
        if symtab.entsize != SYM64_SIZE as u64 || symtab.bytes.len() % SYM64_SIZE != 0 {
            return Err(malformed(
                entry,
                format!("SHT_SYMTAB[{}] entsize/长度无效", symtab.index),
            ));
        }
        if symtab.bytes.len() < SYM64_SIZE || symtab.bytes[..SYM64_SIZE] != [0; SYM64_SIZE] {
            return Err(malformed(
                entry,
                format!("SHT_SYMTAB[{}] 缺少空首项", symtab.index),
            ));
        }
        let strings = sections
            .get(symtab.link)
            .filter(|s| s.kind == SHT_STRTAB)
            .map(|s| s.bytes)
            .ok_or_else(|| {
                malformed(
                    entry,
                    format!("SHT_SYMTAB[{}] 字符串表链接无效", symtab.index),
                )
            })?;
        if strings.first() != Some(&0) || strings.last() != Some(&0) {
            return Err(malformed(entry, "字符串表未以 NUL 包围"));
        }
        for symbol in symtab.bytes.chunks_exact(SYM64_SIZE).skip(1) {
            let name_start = usize::try_from(u64::from(u32_le(symbol, 0)))
                .map_err(|_| malformed(entry, "st_name 溢出"))?;
            let tail = strings
                .get(name_start..)
                .ok_or_else(|| malformed(entry, "st_name 越界"))?;
            let name_end = tail
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| malformed(entry, "符号名无 NUL 结尾"))?;
            let name = std::str::from_utf8(&tail[..name_end])
                .map_err(|_| malformed(entry, "符号名不是 UTF-8"))?;
            let info = symbol[4];
            let raw_shndx = u16_le(symbol, 6);
            if info & 0x0f != STT_FUNC || raw_shndx == SHN_UNDEF || raw_shndx >= 0xff00 {
                continue;
            }
            let shndx = usize::from(raw_shndx);
            let size = u64_le(symbol, 16);
            if size == 0 {
                continue;
            }
            let section = sections
                .get(shndx)
                .ok_or_else(|| malformed(entry, "函数符号 section 越界"))?;
            if section.flags & SHF_EXECINSTR == 0 {
                continue;
            }
            let start = u64_le(symbol, 8);
            let end = start
                .checked_add(size)
                .ok_or_else(|| malformed(entry, "函数范围溢出"))?;
            let section_end = section
                .addr
                .checked_add(section.bytes.len() as u64)
                .ok_or_else(|| malformed(entry, "可执行 section 地址溢出"))?;
            if start < section.addr || end > section_end {
                return Err(malformed(
                    entry,
                    format!("函数 {name} 范围不在可执行 section 内"),
                ));
            }
            functions.push(Function {
                name,
                start,
                end,
                owner: symbol_owner(name),
            });
        }
    }
    Ok((
        executable.into_iter().map(|s| s.clone()).collect(),
        functions,
        machine,
    ))
}

pub(crate) fn check(elf: &[u8], entry: &str) -> Result<(), Reject> {
    let where_static: &'static str = Box::leak(entry.to_string().into_boxed_str());
    let (sections, functions, machine) = scan(elf, entry)?;
    for section in sections {
        if machine == EM_AARCH64 && (section.addr % 4 != 0 || section.bytes.len() % 4 != 0) {
            return Err(malformed(
                entry,
                format!("可执行 section[{}] 未按 4B 对齐", section.index),
            ));
        }
        let mut pos = 0usize;
        while pos < section.bytes.len() {
            let Some((pattern, width)) = hit_at(section.bytes, pos, machine) else {
                pos += if machine == EM_AARCH64 { 4 } else { 1 };
                continue;
            };
            let address = section
                .addr
                .checked_add(pos as u64)
                .ok_or_else(|| malformed(entry, "可执行 section 地址溢出"))?;
            let function = match function_for(&functions, address, width) {
                Ok(Some(function)) => function,
                Ok(None) | Err(()) => {
                    let fix = "保留包含该指令的 STT_FUNC .symtab 函数符号";
                    return Err(Reject::jx(
                        format!(
                            "{entry}: SDK ELF 内联 {} 位于未知函数归属（section[{}]+{:#x}）",
                            pattern_name(pattern),
                            section.index,
                            pos
                        ),
                        "bap.elf.inline_owner",
                        where_static,
                        None,
                        Some(format!("{}", esc(pattern_name(pattern)))),
                        Some(esc(fix)),
                    ));
                }
            };
            if function.owner == Owner::App {
                let offset = address - function.start;
                let fix = "使用 berry-sdk 门面，移除应用函数内联 syscall/trap 指令";
                return Err(Reject::jx(
                    format!(
                        "{entry}: SDK 应用函数 {} 含内联 {}（符号偏移 {offset:#x}，section[{}]+{:#x}）",
                        function.name,
                        pattern_name(pattern),
                        section.index,
                        pos
                    ),
                    "bap.elf.inline_syscall",
                    where_static,
                    None,
                    Some(format!("{}", esc(function.name))),
                    Some(esc(fix)),
                ));
            }
            pos += width.max(if machine == EM_AARCH64 { 4 } else { 1 });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section_elf(machine: u16, code: &[u8], function: Option<(&str, u64, u64)>) -> Vec<u8> {
        let phoff = 64usize;
        let code_off = 120usize;
        let shoff = 0x200usize;
        let symoff = shoff + 4 * SHDR64_SIZE;
        let strings = function
            .map(|(name, _, _)| format!("\0{name}\0").into_bytes())
            .unwrap_or_else(|| vec![0]);
        let stroff = symoff + 2 * SYM64_SIZE;
        let total = stroff + strings.len();
        let mut elf = vec![0u8; total];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2;
        elf[5] = 1;
        elf[16..18].copy_from_slice(&2u16.to_le_bytes());
        elf[18..20].copy_from_slice(&machine.to_le_bytes());
        elf[24..32].copy_from_slice(&0x1000u64.to_le_bytes());
        elf[32..40].copy_from_slice(&(phoff as u64).to_le_bytes());
        elf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes());
        elf[54..56].copy_from_slice(&(56u16).to_le_bytes());
        elf[56..58].copy_from_slice(&1u16.to_le_bytes());
        elf[58..60].copy_from_slice(&(SHDR64_SIZE as u16).to_le_bytes());
        elf[60..62].copy_from_slice(&4u16.to_le_bytes());
        elf[64..68].copy_from_slice(&1u32.to_le_bytes());
        elf[68..72].copy_from_slice(&5u32.to_le_bytes());
        elf[72..80].copy_from_slice(&(code_off as u64).to_le_bytes());
        elf[80..88].copy_from_slice(&0x1000u64.to_le_bytes());
        elf[96..104].copy_from_slice(&(code.len() as u64).to_le_bytes());
        elf[104..112].copy_from_slice(&(code.len() as u64).to_le_bytes());
        elf[code_off..code_off + code.len()].copy_from_slice(code);

        let sh = |elf: &mut [u8],
                  index: usize,
                  kind: u32,
                  flags: u64,
                  addr: u64,
                  off: u64,
                  size: u64,
                  link: u32,
                  entsize: u64| {
            let base = shoff + index * SHDR64_SIZE;
            elf[base + 4..base + 8].copy_from_slice(&kind.to_le_bytes());
            elf[base + 8..base + 16].copy_from_slice(&flags.to_le_bytes());
            elf[base + 16..base + 24].copy_from_slice(&addr.to_le_bytes());
            elf[base + 24..base + 32].copy_from_slice(&off.to_le_bytes());
            elf[base + 32..base + 40].copy_from_slice(&size.to_le_bytes());
            elf[base + 40..base + 44].copy_from_slice(&link.to_le_bytes());
            elf[base + 56..base + 64].copy_from_slice(&entsize.to_le_bytes());
        };
        sh(
            &mut elf,
            1,
            1,
            0x6,
            0x1000,
            code_off as u64,
            code.len() as u64,
            0,
            0,
        );
        sh(
            &mut elf,
            2,
            SHT_SYMTAB,
            0,
            0,
            symoff as u64,
            (2 * SYM64_SIZE) as u64,
            3,
            SYM64_SIZE as u64,
        );
        sh(
            &mut elf,
            3,
            SHT_STRTAB,
            0,
            0,
            stroff as u64,
            strings.len() as u64,
            0,
            1,
        );
        if let Some((name, value, size)) = function {
            let sym = symoff + SYM64_SIZE;
            elf[sym..sym + 4].copy_from_slice(&1u32.to_le_bytes());
            elf[sym + 4] = 0x12;
            elf[sym + 6..sym + 8].copy_from_slice(&1u16.to_le_bytes());
            elf[sym + 8..sym + 16].copy_from_slice(&value.to_le_bytes());
            elf[sym + 16..sym + 24].copy_from_slice(&size.to_le_bytes());
            debug_assert_eq!(&strings[1..1 + name.len()], name.as_bytes());
        }
        elf[stroff..stroff + strings.len()].copy_from_slice(&strings);
        elf
    }

    #[test]
    fn pattern_table_is_single_source_for_both_targets() {
        assert_eq!(INLINE_PATTERNS.len(), 9);
        assert!(INLINE_PATTERNS.iter().any(|p| matches!(
            p,
            Pattern::Aarch64 {
                name: "svc",
                value: 0xD400_0001,
                mask: 0xFFE0_001F
            }
        )));
        assert!(INLINE_PATTERNS.iter().any(|p| matches!(
            p,
            Pattern::Aarch64 {
                name: "hvc",
                value: 0xD400_0002,
                mask: 0xFFE0_001F
            }
        )));
        assert!(INLINE_PATTERNS.iter().any(|p| matches!(
            p,
            Pattern::Aarch64 {
                name: "smc",
                value: 0xD400_0003,
                mask: 0xFFE0_001F
            }
        )));
        for (name, value) in [
            ("mrs esr_el1", 0xD538_5200),
            ("mrs esr_el2", 0xD53C_5200),
            ("mrs esr_el3", 0xD53E_5200),
        ] {
            assert!(INLINE_PATTERNS.iter().any(|p| matches!(p, Pattern::Aarch64 { name: n, value: v, mask: 0xFFFF_FFE0 } if *n == name && *v == value)));
        }
        for (name, bytes) in [
            ("syscall", &[0x0F, 0x05][..]),
            ("int 0x80", &[0xCD, 0x80][..]),
            ("sysenter", &[0x0F, 0x34][..]),
        ] {
            assert!(INLINE_PATTERNS.iter().any(
                |p| matches!(p, Pattern::X86_64 { name: n, bytes: b } if *n == name && *b == bytes)
            ));
        }
    }

    #[test]
    fn owner_prefixes_cover_system_and_default_app() {
        assert_eq!(symbol_owner("berry_sys_clock"), Owner::System);
        assert_eq!(symbol_owner("berry_libc_syscall"), Owner::System);
        assert_eq!(symbol_owner("__berry_svc_trampoline"), Owner::System);
        assert_eq!(
            symbol_owner("_ZN9berry_sys16berry_clock_read17h0123456789abcdefE"),
            Owner::System
        );
        assert_eq!(
            symbol_owner("_RNvCs1234_10berry_libc18syscall"),
            Owner::System
        );
        assert_eq!(symbol_owner("app_main"), Owner::App);
    }

    #[test]
    fn x86_patterns_match_unaligned_bytes() {
        let bytes = [0x90, 0x0f, 0x05, 0x90, 0xcd, 0x80, 0x0f, 0x34];
        assert!(matches!(
            hit_at(&bytes, 1, EM_X86_64),
            Some((
                Pattern::X86_64 {
                    name: "syscall",
                    ..
                },
                2
            ))
        ));
        assert!(matches!(
            hit_at(&bytes, 4, EM_X86_64),
            Some((
                Pattern::X86_64 {
                    name: "int 0x80",
                    ..
                },
                2
            ))
        ));
        assert!(matches!(
            hit_at(&bytes, 6, EM_X86_64),
            Some((
                Pattern::X86_64 {
                    name: "sysenter",
                    ..
                },
                2
            ))
        ));
    }

    #[test]
    fn section_scanner_allows_system_and_rejects_app_or_unknown() {
        let svc = 0xD400_0001u32.to_le_bytes();
        let system = section_elf(
            EM_AARCH64,
            &svc,
            Some(("__berry_svc_trampoline", 0x1000, 4)),
        );
        assert!(check(&system, "bin/system").is_ok());
        let app = section_elf(EM_AARCH64, &svc, Some(("app_main", 0x1000, 4)));
        assert_eq!(
            check(&app, "bin/app").unwrap_err().code,
            "bap.elf.inline_syscall"
        );
        let unknown = section_elf(EM_AARCH64, &svc, None);
        assert_eq!(
            check(&unknown, "bin/unknown").unwrap_err().code,
            "bap.elf.inline_owner"
        );
    }

    #[test]
    fn x86_section_scanner_covers_all_traps() {
        for (name, bytes) in [
            ("syscall", &[0x0F, 0x05][..]),
            ("int 0x80", &[0xCD, 0x80][..]),
            ("sysenter", &[0x0F, 0x34][..]),
        ] {
            let system = section_elf(EM_X86_64, bytes, Some(("berry_sys_trampoline", 0x1000, 2)));
            assert!(check(&system, "bin/x86-system").is_ok(), "{name}");
            let app = section_elf(EM_X86_64, bytes, Some(("app_main", 0x1000, 2)));
            assert_eq!(
                check(&app, "bin/x86-app").unwrap_err().code,
                "bap.elf.inline_syscall",
                "{name}"
            );
        }
    }
}
