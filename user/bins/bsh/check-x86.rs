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
    assert!(!asm
        .split_whitespace()
        .any(|s| matches!(s, "syscall" | "sysenter")));
    println!("bsh static ELF: {tls:?}");
}
