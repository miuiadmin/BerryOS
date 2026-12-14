//! Standalone, freestanding ELF utilities for the x86 EFI mini-shell ABI.
#![no_std]
use core::arch::{asm, global_asm};

global_asm!(
    ".section .entry,\"ax\"",
    ".global _start",
    "_start:",
    "mov rdi, rsp",
    "call program",
    "ud2"
);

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

/// # Safety
/// `_start` passes the aligned initial user stack with argc and two NUL-terminated strings.
#[no_mangle]
pub unsafe extern "C" fn program(stack: *const usize) -> ! {
    let mut status = 2;
    if stack.read() == 2 && stack.add(3).read() == 0 {
        let arg = stack.add(2).read() as *const u8;
        for pos in 0..=128 {
            let c = arg.add(pos).read();
            if c == 0 {
                #[cfg(upper)]
                if pos == 0 {
                    for &b in b"usage: upper TEXT" {
                        put(b);
                    }
                    break;
                }
                status = 0;
                break;
            }
            #[cfg(upper)]
            let c = c.to_ascii_uppercase();
            put(c);
        }
    }
    put(b'\n');
    call(2, status);
    loop {
        core::hint::spin_loop()
    }
}
