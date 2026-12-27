//! Packaging only: SHN_UNDEF is an import. A linked SDK implementation can
//! define the very same symbol, so scanning strings or all symbols is wrong.
use super::{u16_le, u32_le, u64_le, Reject, EHDR64_SIZE};
use crate::json::esc;
use std::collections::BTreeSet;

include!(concat!(env!("OUT_DIR"), "/syscalls.rs"));

const SHDR: usize = 64;
const SYM: usize = 24;
const SHT_SYMTAB: u32 = 2;
const SHT_STRTAB: u32 = 3;
const SHT_DYNSYM: u32 = 11;
const SHN_UNDEF: u16 = 0;

fn raw_import(name: &str) -> bool {
    // A Rust `use ... as ...`, Cargo alias or #[link_name] leaves the link
    // target intact. Match the leaf, not a caller-supplied crate prefix.
    let stem = name.split(['@', '.']).next().unwrap_or_default();
    let leaf = stem
        .rsplit("::")
        .find(|s| {
            !(s.len() == 17 && s.starts_with('h') && s[1..].bytes().all(|b| b.is_ascii_hexdigit()))
        })
        .unwrap_or_default()
        .trim_start_matches('_');
    if RAW_SYMBOLS.binary_search(&leaf).is_ok() {
        return true;
    }
    // Legacy Rust _ZN...<len><ident>17h<hash>E and v0 _R...<len><ident>.
    // Wrapper names are ASCII, non-generic identifiers in both encodings.
    let encoded = stem.trim_start_matches('_');
    if !encoded.starts_with("ZN") && !encoded.starts_with('R') {
        return false;
    }
    let path = if encoded.starts_with("ZN") {
        let path = encoded.strip_suffix('E').unwrap_or(encoded);
        path.rsplit_once("17h").map_or(path, |(p, _)| p)
    } else {
        encoded
    };
    RAW_SYMBOLS.iter().any(|symbol| {
        path.strip_suffix(symbol)
            .is_some_and(|prefix| prefix.ends_with(&symbol.len().to_string()))
    })
}

fn bytes(elf: &[u8], offset: u64, len: u64) -> Option<&[u8]> {
    let end = offset.checked_add(len)?;
    elf.get(usize::try_from(offset).ok()?..usize::try_from(end).ok()?)
}

fn section<'a>(elf: &'a [u8], header: &[u8]) -> Option<&'a [u8]> {
    bytes(elf, u64_le(header, 24), u64_le(header, 32))
}

// Called after check_elf_security has validated the ELF64 LE program headers.
// None means malformed or stripped; an empty *set* means a successful scan.
fn scan(elf: &[u8]) -> Option<BTreeSet<&str>> {
    if elf.len() < EHDR64_SIZE || usize::from(u16_le(elf, 58)) != SHDR {
        return None;
    }
    let count = u16_le(elf, 60) as usize;
    let off = u64_le(elf, 40);
    if off < EHDR64_SIZE as u64 || count == 0 {
        return None;
    }
    let headers = bytes(elf, off, (SHDR * count) as u64)?;
    let mut found_symtab = false;
    // Tables can overlap, and multiple st_name offsets can reference the same
    // suffix. Bound cumulative work before constructing the diagnostic list.
    let mut budget = crate::build::BAP_MAX;
    let mut bad = BTreeSet::new();
    for h in headers.chunks_exact(SHDR) {
        let kind = u32_le(h, 4);
        if !matches!(kind, SHT_SYMTAB | SHT_DYNSYM) {
            continue;
        }
        let syms = section(elf, h)?;
        budget = budget.checked_sub(syms.len())?;
        if u64_le(h, 56) != SYM as u64 || syms.len() % SYM != 0 || syms.get(..SYM)? != [0; SYM] {
            return None;
        }
        // Presence of a validated SHT_SYMTAB is sufficient even when all
        // entries are null/undefined; the inline ownership scanner handles
        // missing STT_FUNC ranges fail-closed for SDK payloads.
        found_symtab |= kind == SHT_SYMTAB;
        let link = u32_le(h, 40) as usize;
        let strhdr = headers.chunks_exact(SHDR).nth(link)?;
        if u32_le(strhdr, 4) != SHT_STRTAB {
            return None;
        }
        let strings = section(elf, strhdr)?;
        if strings.first() != Some(&0) || strings.last() != Some(&0) {
            return None;
        }
        for sym in syms.chunks_exact(SYM).skip(1) {
            let tail = strings.get(u32_le(sym, 0) as usize..)?;
            let shndx = u16_le(sym, 6);
            if shndx == 0xffff || (shndx < 0xff00 && usize::from(shndx) >= count) {
                return None; // unsupported extended or invalid section index
            }
            if *tail.first()? == 0 {
                continue; // anonymous section/file symbols are not imports
            }
            if shndx == SHN_UNDEF {
                let end = tail.iter().position(|&b| b == 0)?;
                budget = budget.checked_sub(end)?;
                let name = std::str::from_utf8(&tail[..end]).ok()?;
                if raw_import(name) {
                    bad.insert(name);
                }
            }
        }
    }
    found_symtab.then_some(bad)
}

pub(crate) fn check(elf: &[u8], entry: &str) -> Result<(), Reject> {
    let bad = scan(elf).ok_or_else(|| {
        let fix = "用未剥离 ELF 打包（strip = \"debuginfo\"，保留 .symtab）";
        Reject::jx(
            format!("{entry}: SDK ELF 符号表缺失或损坏；{fix}"),
            "bap.elf.symtab",
            "app.entry",
            None,
            None,
            Some(esc(fix)),
        )
    })?;
    if bad.is_empty() {
        return Ok(());
    }
    let list = bad.iter().map(|s| esc(s)).collect::<Vec<_>>().join(",");
    let fix = "使用 berry-sdk 门面，移除直接 syscall 导入";
    Err(Reject::jx(
        format!("{entry}: SDK 应用禁止原始 syscall 导入 [{list}]；{fix}"),
        "bap.elf.raw_syscall",
        "app.entry",
        None,
        Some(format!("[{list}]")),
        Some(esc(fix)),
    ))
}
