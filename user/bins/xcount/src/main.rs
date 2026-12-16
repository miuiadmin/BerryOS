//! Minimal external ELF for the x86 window-swap spawn experiment.
//!
//! Prints one fixed line through the bootstrap console channel and exits with
//! a distinctive code so the guest transcript proves both output delivery and
//! exit-status propagation to `bsh`'s `$?`.
//!
//! Both calls go through berry-libc directly. A std-only binary never pulls
//! the shim's archive member, so musl's `libc.a(write.lo)` would define
//! `write` first and the crt0 entry plus the guest syscall stubs would never
//! reach the link. Referencing `console_write` pulls the single codegen unit
//! that carries the crt0 `_start` and the channel stub references.

fn main() {
    berry_libc::io::console_write(b"count: first line\ncount: second line\n");
    // Deliberately non-zero: the smoke asserts `$?` equals exactly this code.
    // Direct syscall stub: no stdio flush on this path yet.
    berry_libc::io::exit(44)
}
