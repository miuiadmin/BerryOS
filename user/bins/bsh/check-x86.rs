//! Host-only artifact check. Build with rustc, outside the bsh Cargo graph.
use std::{env, fs, process::Command};

fn main() {
    let mut args = env::args_os().skip(1);
    let binary = args.next().expect("bsh ELF");
    let map = fs::read_to_string(args.next().expect("lld map")).unwrap();
    let bytes = fs::read(&binary).unwrap();
    let plan = berry_loader::elf_head_x86_user_strict(&bytes, bytes.len() as u64).unwrap();
    let tls = plan.tls.expect("missing static TLS");
    assert!(tls.align.is_power_of_two() && tls.memsz > 0 && tls.filesz <= tls.memsz);
    assert!(!map.contains("libc.a("), "unexpected musl archive member");
    assert!(bytes.windows(5).any(|s| s == b"bsh> "), "missing prompt");
    for symbol in [
        "_start",
        "BERRY_MAIN_TP",
        "berry_init_stdio",
        "main",
        "bsh::interactive",
        "bsh::run_line",
        "berry_lex::lex",
    ] {
        assert!(
            map.lines()
                .any(|l| l.split_whitespace().last() == Some(symbol)),
            "missing {symbol}"
        );
    }
    let output = Command::new(args.next().expect("llvm-objdump"))
        .arg("-d")
        .arg(binary)
        .output()
        .unwrap();
    assert!(output.status.success());
    let asm = String::from_utf8(output.stdout).unwrap();
    assert!(
        asm.contains("%fs:0x0") && asm.contains("%fs:-"),
        "expected Variant II TLS"
    );
    let guest_exit = match args.next() {
        None => false,
        Some(arg) => {
            assert_eq!(arg, "--guest-exit");
            assert!(args.next().is_none());
            true
        }
    };
    if let Some(addr) = check_traps(&asm, &map, guest_exit) {
        let seg = plan
            .segments()
            .iter()
            .find(|seg| {
                seg.flags == 5
                    && seg.vaddr <= addr
                    && addr + EXIT_STUB.len() as u64 <= seg.vaddr + seg.filesz
            })
            .expect("exit outside RX");
        let off = (seg.file_off + (addr - seg.vaddr)) as usize;
        check_bytes(&bytes[off..off + EXIT_STUB.len()]);
        println!("bsh tagged process_exit: sole syscall at {:#x}", addr + 5);
    }

    // Variant II TLS 单页装载（非实靴：宿主内存里的目标页——不装 FS、
    // 不建进程页表、不映射、不启动客机；真实安装 = 装载方后续义务）。
    // 消费端映射策略占位：页对齐且在映像跨度外的目标页。
    const TLS_PAGE: u64 = 0x400_0000;
    let tls_plan = berry_loader::x86_tls::plan(&bytes).expect("static TLS plan");
    let mut page = [0xa5u8; 4096]; // 填脏页：清零覆盖面 = 装载写面的证据
    let fs_base =
        berry_loader::x86_tls::init(&tls_plan, &mut page, TLS_PAGE).expect("TLS page init");

    // —— 独立核验：手走 phdr 重算，不复用 plan/解析器字段 ——
    let phoff = u64::from_le_bytes(bytes[32..40].try_into().unwrap()) as usize;
    let phentsize = u16::from_le_bytes(bytes[54..56].try_into().unwrap()) as usize;
    let phnum = u16::from_le_bytes(bytes[56..58].try_into().unwrap()) as usize;
    assert_eq!(phentsize, 56, "phdr stride");
    assert!(phoff + phnum * 56 <= bytes.len(), "phdr window in file");
    let be = |p: &[u8], o: usize| u64::from_le_bytes(p[o..o + 8].try_into().unwrap());
    // Independently recover expected permissions and bytes from raw phdrs.
    let mut expected = std::collections::BTreeMap::new();
    let mut relro = None;
    let mut tls_hdr = None;
    let mut tls_count = 0u32;
    let mut loads = Vec::new();
    for i in 0..phnum {
        let p = &bytes[phoff + i * 56..phoff + (i + 1) * 56];
        match u32::from_le_bytes(p[0..4].try_into().unwrap()) {
            1 => {
                let (off, va, file, mem) = (be(p, 8), be(p, 16), be(p, 32), be(p, 40));
                loads.push((off, va, file, mem));
                let flags = u32::from_le_bytes(p[4..8].try_into().unwrap());
                // Bound work before any per-page iteration, including BSS.
                assert!(va >= 4096 && va + mem <= TLS_PAGE && mem != 0);
                for n in (va / 4096)..(va + mem).div_ceil(4096) {
                    assert!(expected.insert(n * 4096, (off, va, file, flags)).is_none());
                }
            }
            0x6474_e552 => {
                let va = be(p, 16);
                assert!(relro
                    .replace((va / 4096)..(va + be(p, 40)).div_ceil(4096))
                    .is_none());
            }
            7 => {
                tls_count += 1;
                tls_hdr = Some((be(p, 8), be(p, 16), be(p, 32), be(p, 40), be(p, 48)));
            }
            2 | 3 => panic!("dynamic program header in static bsh"),
            _ => {}
        }
    }
    use berry_loader::x86_image::{Image, Permission};
    let relro = relro.expect("static bsh must retain RELRO");
    assert!(
        Image::plan(&bytes, 0x200000, 0x400000).is_err(),
        "never fit the probe window"
    );
    let base = *expected.first_key_value().unwrap().0;
    let top = *expected.last_key_value().unwrap().0 + 4096;
    let stack = top + 4096;
    assert!(stack + 32 * 4096 <= TLS_PAGE, "stack overlaps TLS");
    let image = Image::plan(&bytes, base, top).expect("bsh image");
    assert_eq!(image.entry(), be(&bytes, 24));
    assert!(!expected.is_empty());
    let mut counts = [0usize; 3];
    let mut zeros = 0;
    let mut leaf = [0u8; 4096];
    for va in (base..top).step_by(4096) {
        let Some(&(offset, start, filesz, flags)) = expected.get(&va) else {
            assert!(image.page(va).is_none(), "hole gained a mapping");
            continue;
        };
        let recipe = image.page(va).expect("missing page");
        let (perm, index) = match (flags, relro.contains(&(va / 4096))) {
            (4, false) | (6, true) => (Permission::Read, 0),
            (5, false) => (Permission::ReadExecute, 1),
            (6, false) => (Permission::ReadWrite, 2),
            other => panic!("unexpected page {other:?}"),
        };
        assert_eq!(recipe.permission(), perm, "wrong permission at {va:#x}");
        counts[index] += 1;
        if va >= start + filesz {
            zeros += 1;
        }
        leaf.fill(0xa5);
        recipe.fill(&mut leaf);
        for (i, &actual) in leaf.iter().enumerate() {
            let address = va + i as u64;
            let wanted = if (start..start + filesz).contains(&address) {
                bytes[(offset + address - start) as usize]
            } else {
                0
            };
            assert_eq!(actual, wanted, "byte at {address:#x}");
        }
    }
    for reserved in [base - 4096, top, stack, stack + 31 * 4096, TLS_PAGE] {
        assert!(image.page(reserved).is_none());
    }
    assert!(counts.iter().all(|n| *n > 0) && zeros > 0);
    assert_eq!(counts.iter().sum::<usize>(), expected.len());
    println!(
        "bsh LOADs={} R/RX/RW={counts:?} pure-zero={zeros} guard={top:#x} stack={stack:#x}",
        loads.len()
    );
    assert_eq!(tls_count, 1, "single static TLS module");
    let (p_off, vaddr, filesz, memsz, align) = tls_hdr.expect("PT_TLS");
    assert_eq!((filesz, memsz, align), (32, 80, 8), "bsh TLS shape 32/80/8");
    // 边界核验：单页容量、页对齐、模板文件区间、覆盖与绑定区间。
    assert_eq!(TLS_PAGE % 4096, 0, "aligned target page");
    assert!(memsz + 8 <= 4096, "TLS block + self slot fits one page");
    assert!(p_off + filesz <= bytes.len() as u64, "template in file");
    let (load_off, load_vaddr, load_filesz, load_memsz) = loads
        .iter()
        .copied()
        .find(|(_, lv, _, lm)| *lv <= vaddr && vaddr + memsz <= lv + lm)
        .expect("covering PT_LOAD");
    assert!(
        vaddr >= load_vaddr && vaddr + memsz <= load_vaddr + load_memsz,
        "TLS range inside covering LOAD memsz"
    );
    assert!(
        vaddr + filesz <= load_vaddr + load_filesz,
        "tdata within LOAD file-backed range"
    );
    assert_eq!(
        p_off,
        load_off + (vaddr - load_vaddr),
        "first byte offset bound"
    );
    // 字节核验：FS 基址、模板、tbss 清零、FS:0 自指针、页尾零。
    assert_eq!(fs_base, TLS_PAGE + memsz);
    assert_eq!(
        &page[..filesz as usize],
        &bytes[p_off as usize..(p_off + filesz) as usize]
    );
    assert!(
        page[filesz as usize..memsz as usize]
            .iter()
            .all(|&b| b == 0),
        "tbss zero"
    );
    assert_eq!(
        &page[memsz as usize..memsz as usize + 8],
        &fs_base.to_le_bytes(),
        "FS:0 self"
    );
    assert!(
        page[memsz as usize + 8..].iter().all(|&b| b == 0),
        "page tail zero"
    );
    // 边界核验：链接期 %fs:-N 负偏移区须完整落在预留块 [tp-memsz, tp) 内。
    let max_neg = asm
        .split_whitespace()
        .filter_map(|tok| tok.trim_end_matches(',').strip_prefix("%fs:-0x"))
        .filter_map(|hex| u64::from_str_radix(hex, 16).ok())
        .max()
        .expect("negative %fs offsets");
    assert!(max_neg <= memsz, "%fs:-0x{max_neg:x} beyond reserved block");
    // 失败不改目标：非页对齐 page_va 上的 init 必须原样退回脏页。
    let mut dirty = [0xa5u8; 4096];
    assert!(berry_loader::x86_tls::init(&tls_plan, &mut dirty, TLS_PAGE + 8).is_err());
    assert!(
        dirty.iter().all(|&b| b == 0xa5),
        "target page untouched on failure"
    );
    println!("bsh static ELF: {tls:?}");
    println!("bsh TLS page: fs_base={fs_base:#x} max_fs_neg=-0x{max_neg:x}");
}

// Independent artifact expectation: mov $0x21520033,%eax; syscall; ud2.
const EXIT_STUB: [u8; 9] = [0xb8, 0x33, 0x00, 0x52, 0x21, 0x0f, 0x05, 0x0f, 0x0b];

fn check_bytes(code: &[u8]) {
    assert_eq!(code, &EXIT_STUB, "unexpected exit instructions");
}

fn check_traps(asm: &str, map: &str, guest_exit: bool) -> Option<u64> {
    let entries: Vec<_> = asm
        .lines()
        .filter(|line| {
            line.split_whitespace()
                .any(|token| matches!(token, "syscall" | "sysenter"))
        })
        .collect();
    assert_eq!(
        entries.len(),
        usize::from(guest_exit),
        "unexpected traps: {entries:?}"
    );
    if !guest_exit {
        return None;
    }
    // LLD map retains the symbol address and input section even when stripped.
    let mut symbols = map
        .lines()
        .filter(|l| l.split_whitespace().last() == Some("__berry_x86_process_exit"));
    let row = symbols.next().expect("missing exit trampoline");
    assert!(symbols.next().is_none());
    let addr = u64::from_str_radix(row.split_whitespace().next().unwrap(), 16).unwrap();
    assert!(
        map.lines().any(|line| {
            let mut fields = line.split_whitespace();
            fields.next().and_then(|s| u64::from_str_radix(s, 16).ok()) == Some(addr)
                && fields.nth(1) == Some("9")
                && line.ends_with(":(.text.berry_x86_exit)")
        }),
        "wrong input section or extent"
    );
    let ip = u64::from_str_radix(entries[0].split_once(':').unwrap().0.trim(), 16).unwrap();
    assert_eq!(ip, addr + 5, "trap outside the exit trampoline");
    // Reject a retained but unreferenced stub. Only accept a direct branch to
    // the instruction loading the wire word, never one to the syscall itself.
    let target = format!("0x{addr:x}");
    assert!(
        asm.lines().any(|line| {
            let mut fields = line.split_whitespace();
            fields.any(|v| matches!(v, "callq" | "jmpq" | "call" | "jmp"))
                && fields.next() == Some(target.as_str())
        }),
        "no direct branch to exit stub"
    );
    Some(addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAP: &str =
        "2000 2000 9 1 sys.o:(.text.berry_x86_exit)\n2000 2000 9 1 __berry_x86_process_exit";
    const ASM: &str = "1000: e8 fb 0f 00 00 callq 0x2000\n2005: 0f 05 syscall";

    #[test]
    fn only_opt_in_direct_entry_passes() {
        assert_eq!(check_traps("", "", false), None);
        assert_eq!(check_traps(ASM, MAP, true), Some(0x2000));
        assert!(std::panic::catch_unwind(|| check_traps(ASM, MAP, false)).is_err());
        for bad in [
            ASM.replace("0x2000", "0x2005"),
            ASM.replace("callq", "nop"),
            ASM.replace("2005:", "2006:"),
            format!("{ASM}\n2010: 0f 34 sysenter"),
        ] {
            assert!(std::panic::catch_unwind(|| check_traps(&bad, MAP, true)).is_err());
        }
        for bad in [
            MAP.replace("9 1 sys", "8 1 sys"),
            MAP.replace(".text.", ".data."),
        ] {
            assert!(std::panic::catch_unwind(|| check_traps(ASM, &bad, true)).is_err());
        }
    }

    #[test]
    fn every_stub_byte_matters() {
        check_bytes(&EXIT_STUB);
        for i in 0..EXIT_STUB.len() {
            let mut bad = EXIT_STUB;
            bad[i] ^= 1;
            assert!(std::panic::catch_unwind(|| check_bytes(&bad)).is_err());
        }
    }
}
