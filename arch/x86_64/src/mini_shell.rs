//! A small, freestanding x86_64 userspace shell. Synchronous foreground utilities, read-only FS.
#![no_std]
use core::arch::{asm, global_asm};

global_asm!(
    ".section .entry,\"ax\"",
    ".global _start",
    "_start:",
    "call shell",
    "ud2"
);

// The EFI kernel uses the SysV caller-saved register set on SYSCALL.
fn call(n: usize, arg: usize) -> usize {
    let result: usize;
    unsafe {
        asm!("syscall", inout("rax") n => result, in("rdi") arg, clobber_abi("C"));
    }
    result
}
fn put(c: u8) {
    while call(5, c as usize) == 256 {
        core::hint::spin_loop();
    }
}
fn print(s: &[u8]) {
    for &b in s {
        put(b);
    }
}
fn println_bytes(s: &[u8]) {
    print(s);
    put(b'\n');
}

// The packed index addresses one archive entry and a byte within that entry.
// The kernel never dereferences a pointer supplied by the shell.
fn byte(index: usize, pos: usize, data: bool) -> usize {
    call(6, (index << 17) | ((data as usize) << 16) | pos)
}
fn files(path: Option<&[u8]>) {
    for index in 0..64 {
        if byte(index, 0, false) == 256 {
            break;
        }
        if let Some(path) = path {
            let path = path.strip_prefix(b"/").unwrap_or(path);
            if path.is_empty() || byte(index, path.len(), false) != 256 {
                continue;
            }
            if !path
                .iter()
                .enumerate()
                .all(|(i, &b)| byte(index, i, false) == b as usize)
            {
                continue;
            }
            let mut last = b'\n';
            for pos in 0..65536 {
                match byte(index, pos, true) {
                    256 => break,
                    257.. => return println_bytes(b"cat: not a text file"),
                    b => {
                        last = b as u8;
                        put(last);
                    }
                }
            }
            if last != b'\n' {
                put(b'\n');
            }
            return;
        }
        put(b'/');
        for pos in 0..256 {
            let b = byte(index, pos, false);
            if b >= 256 {
                break;
            }
            put(b as u8);
        }
        put(b'\n');
    }
    if path.is_some() {
        println_bytes(b"cat: no such file");
    }
}
fn launch(id: usize, arg: &[u8]) -> usize {
    if call(7, 0) != 0 {
        return 126;
    }
    for &c in arg {
        if call(7, c as usize) != 0 {
            return 126;
        }
    }
    let status = call(8, id);
    if status == 127 {
        println_bytes(b"program missing or invalid");
    }
    status
}
fn execute(line: &[u8], status: &mut usize) -> bool {
    let line = line.trim_ascii();
    let mut parts = line.splitn(2, |&c| c == b' ');
    let cmd = parts.next().unwrap_or_default();
    let arg = parts.next().unwrap_or_default().trim_ascii_start();
    match cmd {
        b"" => (),
        b"help" => println_bytes(b"help  echo  upper  status  uname  pwd  ls  cat  clear  exit"),
        b"echo" | b"/bin/echo" => *status = launch(1, arg),
        b"upper" | b"/bin/upper" => *status = launch(2, arg),
        b"status" => {
            if *status >= 100 {
                put(b'0' + (*status / 100) as u8);
            }
            if *status >= 10 {
                put(b'0' + (*status / 10 % 10) as u8);
            }
            put(b'0' + (*status % 10) as u8);
            put(b'\n');
        }
        b"uname" => println_bytes(b"BerryOS x86_64"),
        b"pwd" => println_bytes(b"/"),
        b"ls" if matches!(arg, b"" | b"/" | b".") => files(None),
        b"ls" => println_bytes(b"ls: only the root is available"),
        b"cat" if arg.is_empty() => println_bytes(b"usage: cat PATH"),
        b"cat" => files(Some(arg)),
        b"clear" => put(12),
        b"exit" => return false,
        _ => {
            print(cmd);
            println_bytes(b": command not found");
        }
    }
    true
}
#[no_mangle]
pub extern "C" fn shell() -> ! {
    println_bytes(b"BerryOS x86_64 | mini shell | type help");
    let mut line = [0u8; 128];
    let mut cr = false;
    let mut status = 0;
    loop {
        print(b"mini> ");
        let mut n = 0;
        let mut excess = 0usize;
        loop {
            let value = call(4, 0);
            if value >= 256 {
                core::hint::spin_loop();
                continue;
            }
            let c = value as u8;
            let skip = cr && c == b'\n';
            cr = c == b'\r';
            if skip {
                continue;
            }
            match c {
                b'\n' | b'\r' => {
                    put(b'\n');
                    break;
                }
                3 => {
                    println_bytes(b"^C");
                    n = 0;
                    excess = 0;
                    break;
                }
                8 | 127 if excess != 0 => excess -= 1,
                8 | 127 if n != 0 => {
                    n -= 1;
                    print(b"\x08 \x08");
                }
                32..=126 if n < line.len() => {
                    line[n] = c;
                    n += 1;
                    put(c);
                }
                32..=126 => excess = excess.saturating_add(1),
                _ => (),
            }
        }
        if excess != 0 {
            println_bytes(b"line too long");
            continue;
        }
        if !execute(line.get(..n).unwrap_or_default(), &mut status) {
            println_bytes(b"Shell stopped.");
            call(2, 0);
            loop {
                core::hint::spin_loop();
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn bcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    for i in 0..n {
        if a.add(i).read_volatile() != b.add(i).read_volatile() {
            return 1;
        }
    }
    0
}
#[no_mangle]
pub unsafe extern "C" fn memset(p: *mut u8, b: i32, n: usize) -> *mut u8 {
    for i in 0..n {
        p.add(i).write_volatile(b as u8);
    }
    p
}
