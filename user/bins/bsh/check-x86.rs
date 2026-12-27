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
    fn owned(stubs: &[Stub]) -> Vec<&Stub> {
        stubs.iter().collect()
    }
    let stubs: Vec<&Stub> = match args.next() {
        None => owned(&STUBS[..0]),
        Some(arg) if arg == "--guest-exit" => owned(&STUBS[..1]),
        Some(arg) if arg == "--guest-stdio" => owned(&STUBS[..3]),
        Some(arg) if arg == "--guest-input" => owned(&STUBS[..4]),
        Some(arg) if arg == "--guest-exec" => owned(&STUBS[..7]),
        // CLOCK_DATE (19) is linked by every clock variant. Pipe uses
        // SPAWN_CAPTURE instead of direct spawn (4), just like the product.
        Some(arg) if arg == "--guest-clock" => STUBS[..9].iter().chain([&STUBS[19]]).collect(),
        Some(arg) if arg == "--guest-archive" => STUBS[..11].iter().chain([&STUBS[19]]).collect(),
        Some(arg) if arg == "--guest-pipe" => STUBS[..4].iter()
            .chain(&STUBS[5..14]).chain([&STUBS[19]]).collect(),
        Some(arg) if arg == "--guest-ramfs" => RAMFS_STUBS.to_vec(),
        Some(arg) if arg == "--guest-trace" => TRACE_STUBS.to_vec(),
        // Product bsh uses the capturing spawn path (direct spawn is absent)
        // and keeps the trace sink enabled; TRACE_STUBS is the complete
        // no-direct-spawn set plus the 12.9a IPC request block.
        Some(arg) if arg == "--guest-ipc" => TRACE_STUBS.to_vec(),
        _ => panic!("expected --guest-exit, --guest-stdio, --guest-input, --guest-exec, --guest-clock, --guest-archive, --guest-pipe, --guest-ramfs, --guest-trace or --guest-ipc"),
    };
    for (stub, addr) in stubs.iter().zip(check_traps(&asm, &map, &stubs)) {
        let end = addr.checked_add(stub.code.len() as u64).unwrap();
        let seg = plan
            .segments()
            .iter()
            .find(|seg| seg.flags == 5 && seg.vaddr <= addr && end <= seg.vaddr + seg.filesz)
            .unwrap_or_else(|| panic!("{} outside file-backed RX", stub.symbol));
        let off = (seg.file_off + (addr - seg.vaddr)) as usize;
        stub.check_bytes(&bytes[off..off + stub.code.len()]);
        if stubs.len() == 1 {
            println!("bsh tagged process_exit: sole syscall at {:#x}", addr + 5);
        } else {
            println!("bsh {} syscall at {:#x}", stub.symbol, addr + stub.trap);
        }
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

// Independent expectations, in mode order: none, exit only, all three.
struct Stub {
    symbol: &'static str,
    section: &'static str,
    code: &'static [u8],
    trap: u64,
}

const STUBS: [Stub; 24] = [
    Stub {
        symbol: "__berry_x86_process_exit",
        section: ":(.text.berry_x86_exit)",
        code: &[0xb8, 0x33, 0x00, 0x52, 0x21, 0x0f, 0x05, 0x0f, 0x0b],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_channel_send",
        section: ":(.text.berry_x86_send)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x52, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_channel_recv",
        section: ":(.text.berry_x86_recv)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x53, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_object_wait_one",
        section: ":(.text.berry_x86_wait)",
        code: &[0x49, 0x89, 0xca, 0xb8, 4, 0, 0x52, 0x21, 0x0f, 5, 0xc3],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_guest_spawn",
        section: ":(.text.berry_x86_spawn)",
        code: &[0xb8, 0x54, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_guest_programs",
        section: ":(.text.berry_x86_programs)",
        code: &[0xb8, 0x55, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_guest_fb",
        section: ":(.text.berry_x86_fb)",
        code: &[0xb8, 0x64, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_clock_read",
        section: ":(.text.berry_x86_clock)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x61, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_thread_sleep",
        section: ":(.text.berry_x86_sleep)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x37, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_archive_list",
        section: ":(.text.berry_x86_archive_list)",
        code: &[0xb8, 0x56, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_archive_read",
        section: ":(.text.berry_x86_archive_read)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x57, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_guest_spawn_capture",
        section: ":(.text.berry_x86_spawn_capture)",
        code: &[0xb8, 0x58, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_capture_read",
        section: ":(.text.berry_x86_capture_read)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x59, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_stdin_load",
        section: ":(.text.berry_x86_stdin_load)",
        code: &[0xb8, 0x5a, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_ramfs_list",
        section: ":(.text.berry_x86_ramfs_list)",
        code: &[0xb8, 0x5b, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_ramfs_read",
        section: ":(.text.berry_x86_ramfs_read)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x5c, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_ramfs_write",
        section: ":(.text.berry_x86_ramfs_write)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x5d, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_ramfs_remove",
        section: ":(.text.berry_x86_ramfs_remove)",
        code: &[0xb8, 0x5e, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_env_load",
        section: ":(.text.berry_x86_env_load)",
        code: &[0xb8, 0x5f, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_clock_date",
        section: ":(.text.berry_x86_clock_date)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x60, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_blk_info",
        section: ":(.text.berry_x86_blk_info)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x62, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_blk_rw",
        section: ":(.text.berry_x86_blk_rw)",
        code: &[
            0x49, 0x89, 0xca, 0xb8, 0x63, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3,
        ],
        trap: 8,
    },
    Stub {
        symbol: "__berry_x86_trace_call",
        section: ":(.text.berry_x86_trace)",
        code: &[0xb8, 0x83, 0, 0, 0, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
    Stub {
        symbol: "__berry_x86_ipc",
        section: ":(.text.berry_x86_ipc)",
        code: &[0xb8, 0x65, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3],
        trap: 5,
    },
];
/// `--guest-ramfs`: the product shell spawns only through the capturing stub
/// (its link carries no direct spawn stub); everything else is pinned.
const RAMFS_STUBS: [&Stub; 23] = [
    &STUBS[0], &STUBS[1], &STUBS[2], &STUBS[3], &STUBS[5], &STUBS[6], &STUBS[7], &STUBS[8],
    &STUBS[9], &STUBS[10], &STUBS[11], &STUBS[12], &STUBS[13], &STUBS[14], &STUBS[15], &STUBS[16],
    &STUBS[17], &STUBS[18], &STUBS[19], &STUBS[20], &STUBS[21], &STUBS[22], &STUBS[23],
];
const TRACE_STUBS: [&Stub; 23] = [
    &STUBS[0], &STUBS[1], &STUBS[2], &STUBS[3], &STUBS[5], &STUBS[6], &STUBS[7],
    &STUBS[8], &STUBS[9], &STUBS[10], &STUBS[11], &STUBS[12], &STUBS[13], &STUBS[14], &STUBS[15],
    &STUBS[16], &STUBS[17], &STUBS[18], &STUBS[19], &STUBS[20], &STUBS[21], &STUBS[22], &STUBS[23],
];

impl Stub {
    fn check_bytes(&self, code: &[u8]) {
        assert_eq!(code, self.code, "unexpected instructions: {}", self.symbol);
    }

    fn address(&self, map: &str) -> u64 {
        // LLD map VMAs and section sizes are hexadecimal, including 'b' for 11.
        let mut symbols = map
            .lines()
            .filter(|l| l.split_whitespace().last() == Some(self.symbol));
        let row = symbols
            .next()
            .unwrap_or_else(|| panic!("missing {}", self.symbol));
        assert!(symbols.next().is_none(), "duplicate {}", self.symbol);
        let addr = hex(row.split_whitespace().next().unwrap());
        let mut sections = map.lines().filter(|l| l.trim_end().ends_with(self.section));
        let section = sections
            .next()
            .unwrap_or_else(|| panic!("missing {}", self.section));
        assert!(sections.next().is_none(), "duplicate {}", self.section);
        let mut fields = section.split_whitespace();
        assert_eq!(
            hex(fields.next().unwrap()),
            addr,
            "wrong VMA: {}",
            self.section
        );
        assert_eq!(
            hex(fields.nth(1).unwrap()),
            self.code.len() as u64,
            "wrong extent: {}",
            self.section
        );
        addr
    }
}

fn hex(s: &str) -> u64 {
    u64::from_str_radix(s, 16).unwrap()
}

fn check_traps(asm: &str, map: &str, stubs: &[&Stub]) -> Vec<u64> {
    let addrs: Vec<_> = stubs.iter().map(|stub| stub.address(map)).collect();
    let mut expected = Vec::new();
    for (stub, &addr) in stubs.iter().zip(&addrs) {
        expected.push(addr.checked_add(stub.trap).unwrap());
    }
    expected.sort_unstable();
    assert!(expected.windows(2).all(|w| w[0] != w[1]), "aliased traps");
    let mut actual = Vec::new();
    let mut referenced = vec![false; stubs.len()];
    for line in asm.lines() {
        let Some((ip, insn)) = line.split_once(':') else {
            continue;
        };
        let mut fields = insn.split_whitespace();
        while let Some(token) = fields.next() {
            match token {
                "syscall" => actual.push(hex(ip.trim())),
                "sysenter" | "int" | "intq" => panic!("unexpected trap: {line}"),
                op if op.starts_with('j') || matches!(op, "callq" | "call") => {
                    // Direct references only, to the first instruction, not the syscall.
                    if let Some(target) = fields.next().and_then(|s| s.strip_prefix("0x")) {
                        let target = hex(target);
                        for (i, &addr) in addrs.iter().enumerate() {
                            assert!(!target.checked_sub(addr).is_some_and(|off| off != 0 && off < stubs[i].code.len() as u64), "branch into stub: {line}");
                            if addr == target && matches!(op, "callq" | "call" | "jmpq" | "jmp") {
                                referenced[i] = true;
                            }
                        }
                    }
                    break;
                }
                "#" => break,
                _ => (),
            }
        }
    }
    actual.sort_unstable();
    assert_eq!(actual, expected, "unexpected syscall addresses");
    for (stub, found) in stubs.iter().zip(referenced) {
        assert!(found, "no direct branch to {}", stub.symbol);
    }
    addrs
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAP: &str = "2000 2000 9 1 sys.o:(.text.berry_x86_exit)
2000 2000 9 1 __berry_x86_process_exit";
    const ASM: &str = "1000: e8 fb 0f 00 00 callq 0x2000\n2005: 0f 05 syscall";
    const CHANNEL_MAP: &str = "4000 4000 b 1 sys.o:(.text.berry_x86_recv)
4000 4000 b 1 __berry_x86_channel_recv
3000 3000 b 1 sys.o:(.text.berry_x86_send)
3000 3000 b 1 __berry_x86_channel_send";
    const CHANNEL_ASM: &str = "1010: e8 eb 1f 00 00 callq 0x3000
1020: e9 db 2f 00 00 jmp 0x4000
3008: 0f 05 syscall
4008: 0f 05 syscall";

    fn reject(asm: &str, map: &str, n: usize) {
        let refs: Vec<&Stub> = STUBS[..n].iter().collect();
        assert!(std::panic::catch_unwind(|| check_traps(asm, map, &refs)).is_err());
    }

    #[test]
    fn only_opt_in_direct_entry_passes() {
        assert!(check_traps("", "", &[]).is_empty());
        assert_eq!(check_traps(ASM, MAP, &STUBS[..1].iter().collect::<Vec<_>>()), [0x2000]);
        reject(ASM, MAP, 0);
        reject(ASM, MAP, 3);
        for bad in [
            ASM.replace("0x2000", "0x2005"),
            ASM.replace("callq", "nop"),
            ASM.replace("2005:", "2006:"),
            format!("{ASM}\n2010: 0f 34 sysenter"),
        ] {
            reject(&bad, MAP, 1);
        }
        for bad in [
            MAP.replace("9 1 sys", "8 1 sys"),
            MAP.replace(".text.", ".data."),
        ] {
            reject(ASM, &bad, 1);
        }
    }

    #[test]
    fn stdio_requires_each_exact_entry() {
        let map = format!("{MAP}\n{CHANNEL_MAP}");
        let asm = format!("{ASM}\n{CHANNEL_ASM}");
        assert_eq!(
            check_traps(&asm, &map, &STUBS[..3].iter().collect::<Vec<_>>()),
            [0x2000, 0x3000, 0x4000]
        );
        reject(&asm, &map, 1);
        for row in map.lines() {
            reject(&asm, &format!("{map}\n{row}"), 3);
            reject(&asm, &map.replace(row, ""), 3);
        }
        for row in asm.lines() {
            reject(&asm.replace(row, ""), &map, 3);
        }
        for bad in [
            map.replace("b 1 sys", "a 1 sys"),
            map.replace("4000 4000 b 1 sys", "4001 4001 b 1 sys"),
        ] {
            reject(&asm, &bad, 3);
        }
        for bad in [
            asm.replace("0x3000", "0x3008"),
            asm.replace("0x4000", "*0x4000"),
            asm.replace("4008:", "3008:"),
            asm.replace("syscall", "sysenter"),
            format!("{asm}\n5000: 0f 05 syscall"),
            format!("{asm}\n5000: cd 80 int $0x80"),
            format!("{asm}\n5000: callq 0x3008"),
            format!("{asm}\n5000: jne 0x4008"),
        ] {
            reject(&bad, &map, 3);
        }
    }

    #[test]
    fn every_stub_byte_matters() {
        for stub in &STUBS {
            stub.check_bytes(stub.code);
            for i in 0..stub.code.len() {
                let mut bad = stub.code.to_vec();
                bad[i] ^= 1;
                assert!(std::panic::catch_unwind(|| stub.check_bytes(&bad)).is_err());
            }
        }
    }
}
