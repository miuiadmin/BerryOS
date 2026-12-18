//! A small, freestanding x86_64 userspace shell. Synchronous foreground utilities, read-only root and writable /data.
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
        // Linux ls --color 风格：/bin 条目 = 可执行（粗体绿），其余默认。
        let mut name = [0u8; 256];
        let mut len = 0;
        for pos in 0..256 {
            let b = byte(index, pos, false);
            if b >= 256 {
                break;
            }
            name[pos] = b as u8;
            len = pos + 1;
        }
        if len >= 5 && &name[..4] == b"/bin" {
            print(b"\x1b[1;32m");
        }
        put(b'/');
        for pos in 0..len {
            put(name[pos]);
        }
        if len >= 5 && &name[..4] == b"/bin" {
            print(b"\x1b[0m");
        }
        put(b'\n');
    }
    if path.is_some() {
        println_bytes(b"cat: no such file");
    }
}
fn data(op: usize, path: &[u8]) -> usize {
    call(9, 0);
    if op < 5 {
        if !path.starts_with(b"/data/") {
            return 1;
        }
        let Some(name) = path.get(6..) else {
            return 1;
        };
        for &c in name {
            if call(9, c as usize) != 0 {
                return 1;
            }
        }
    }
    let status = call(10, op);
    if status == 0 && matches!(op, 3 | 5) {
        for i in 0..448 {
            let c = call(11, i);
            if c >= 256 {
                break;
            }
            put(c as u8);
        }
    }
    status
}
fn file_status(status: usize) -> usize {
    if status != 0 {
        println_bytes(b"data: operation failed");
    }
    status
}
fn launch(id: usize, arg: &[u8]) -> usize {
    let mut parts = arg.splitn(2, |&c| c == b'>');
    let arg = parts.next().unwrap_or_default().trim_ascii_end();
    let dest = parts.next();
    if call(7, 0) != 0 {
        return 126;
    }
    for &c in arg {
        if call(7, c as usize) != 0 {
            return 126;
        }
    }
    if let Some(target) = dest {
        let (op, path) = if let Some(p) = target.strip_prefix(b">") {
            (2, p)
        } else {
            (1, target)
        };
        if data(op, path.trim_ascii()) != 0 {
            return file_status(125);
        }
    }
    let status = call(8, id);
    if status == 125 {
        return file_status(status);
    }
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
        b"help" => println_bytes(b"help echo upper status uname pwd ls cat rm storage clear exit\necho TEXT > /data/file   upper TEXT >> /data/file"),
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
        b"ls" if matches!(arg, b"/data" | b"/data/") => *status = data(5, b""),
        b"ls" => println_bytes(b"ls: use / or /data"),
        b"storage" => println_bytes(match data(6, b"") {
            0 => b"/data: RAM only",
            1 => b"/data: persistent",
            _ => b"/data: I/O error",
        }),
        b"rm" => *status = file_status(data(4, arg)),
        b"cat" if arg.starts_with(b"/data/") => *status = file_status(data(3, arg)),
        b"cat" if arg.is_empty() => println_bytes(b"usage: cat PATH"),
        b"cat" => files(Some(arg)),
        b"clear" => print(b"\x1b[2J\x1b[H"),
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
    print(b"\x1b[1;36mBerryOS\x1b[0m x86_64 | mini shell | type help\n");
    let mut line = [0u8; 128];
    let mut cr = false;
    let mut status = 0;
    loop {
        print(b"\x1b[1;32mmini>\x1b[0m ");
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

#[no_mangle]
pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    for i in 0..n {
        let d = a.add(i).read_volatile() as i32 - b.add(i).read_volatile() as i32;
        if d != 0 {
            return d;
        }
    }
    0
}
