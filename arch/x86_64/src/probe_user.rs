//! Object source for the independently linked x86 EFI userspace diagnostic.
#![cfg_attr(not(test), no_std)]

#[cfg(not(test))]
#[path = "../../../user/berry-sys/src/x86_wire.rs"]
mod x86_wire;

#[cfg(not(test))]
core::arch::global_asm!(
    include_str!("probe_abi.S"),
    include_str!("user_roundtrip.S"),
    include_str!("../../../user/berry-sys/src/x86_exit.S"),
    ".balign 16, 0",
    exit_word = const x86_wire::PROCESS_EXIT,
    close_word = const x86_wire::HANDLE_CLOSE,
    check = sym probe_check,
    options(att_syntax),
);

/// Fixed probe only: no runtime, TLS, or kernel references. Check the vectors
/// and the pointed-to bytes independently of the assembly's initial frame walk.
///
/// # Safety
/// The bridge supplies a readable 4 KiB stack page with four pointer slots
/// starting at initial RSP + 8. Only follow pointers to the two known strings.
#[no_mangle]
#[inline(never)]
#[cfg_attr(not(test), link_section = ".usrprog.check")]
pub unsafe extern "C" fn probe_check(
    argc: usize,
    argv: *const *const u8,
    envp: *const *const u8,
) -> usize {
    const ARG: &[u8; 16] = b"berry-x86-probe\0";
    const ENV: &[u8; 18] = b"BERRY_CONSOLE=efi\0";
    if argc != 1 || argv as usize & 15 != 8 || envp != argv.wrapping_add(2) {
        return 0;
    }
    let page = argv as usize & !4095;
    let arg = argv.read();
    let env = envp.read();
    if !argv.add(1).read().is_null()
        || !envp.add(1).read().is_null()
        || arg as usize != page + (4096 - ARG.len())
        || env as usize != page + (4096 - ARG.len() - ENV.len())
    {
        return 0;
    }
    let arg = &*arg.cast::<[u8; ARG.len()]>();
    let env = &*env.cast::<[u8; ENV.len()]>();
    // Keep comparisons small enough for scalar loads, not a libc memcmp call.
    if arg == ARG && env[..16] == ENV[..16] && env[16..] == ENV[16..] {
        0x414249
    } else {
        0
    }
}

#[cfg(test)]
mod efi_user_stack;

#[cfg(test)]
mod tests {
    use super::*;

    #[repr(align(4096))]
    struct Stack([u8; 4096]);

    fn frame(stack: &mut Stack) -> *mut u8 {
        let base = stack.0.as_mut_ptr() as usize;
        let rsp = efi_user_stack::build(&mut stack.0, base, 0x200080).unwrap();
        stack.0.as_mut_ptr().wrapping_add(rsp - base)
    }

    fn argument_bytes() -> impl Iterator<Item = usize> {
        // Offsets from initial RSP: four pointer slots, then both C strings.
        (8..40).chain(94..128)
    }

    #[test]
    fn checker_requires_both_vectors_and_exact_nul_terminated_values() {
        let mut stack = Stack([0; 4096]);
        let rsp = frame(&mut stack);
        unsafe {
            let argv = rsp.add(8).cast::<*const u8>();
            let envp = argv.add(2);
            assert_eq!(probe_check(1, argv, envp), 0x414249);
            assert_eq!(probe_check(0, argv, envp), 0);
            assert_eq!(probe_check(1, envp, argv), 0);
            assert_eq!(probe_check(1, argv, envp.add(1)), 0);
            for offset in argument_bytes() {
                let byte = rsp.add(offset);
                *byte ^= 1;
                assert_eq!(probe_check(1, argv, envp), 0, "offset {offset}");
                *byte ^= 1;
            }
        }
    }

    // Use the same assembly with a real stack switch and a normal Rust C
    // callee. The host stack is kept in R13, outside the synthetic page.
    #[cfg(all(target_arch = "x86_64", not(target_os = "windows")))]
    #[unsafe(naked)]
    unsafe extern "C" fn on_stack(rsp: *mut u8, pings: usize) -> usize {
        core::arch::naked_asm!(
            include_str!("probe_abi.S"),
            "pushq %rbx",
            "pushq %r12",
            "pushq %r13",
            "movq %rsp, %r13",
            "movq %rdi, %rsp",
            "movq %rsi, %rbx",
            "probe_sysv_call 2f",
            "movl $1, %eax",
            "jmp 3f",
            "2: xorl %eax, %eax",
            "3: movq %r13, %rsp",
            "popq %r13",
            "popq %r12",
            "popq %rbx",
            "ret",
            check = sym probe_check,
            options(att_syntax),
        );
    }

    #[cfg(all(target_arch = "x86_64", not(target_os = "windows")))]
    #[test]
    fn sysv_bridge_calls_and_checks_the_return_on_the_initial_stack() {
        let mut stack = Stack([0; 4096]);
        let rsp = frame(&mut stack);
        unsafe {
            assert_eq!(on_stack(rsp, 128), 1);
            assert_eq!(on_stack(rsp.add(8), 128), 0);
            assert_eq!(on_stack(rsp, 127), 0);
            for offset in (0..8).chain(argument_bytes()) {
                let byte = rsp.add(offset);
                *byte ^= 1;
                assert_eq!(on_stack(rsp, 128), 0, "offset {offset}");
                *byte ^= 1;
            }
        }
    }
}
