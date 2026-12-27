#![no_std]

/// Real target fixture for the Direction 9.5 scanner.  The host self-test
/// emits a relocatable ELF when the offline aarch64 musl target is installed;
/// the hand-built section ELF still exercises the full packaging gate.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn inline_svc_fixture() {
    core::arch::asm!("svc 0", options(nostack, preserves_flags));
}
