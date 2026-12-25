//! `true` — exit 0 without output. The empty console write keeps the crt0
//! codegen unit (entry + the three channel stubs) in the link, exactly like
//! the other guest programs; the kernel's spawn-time stub checks need them.
fn main() {
    berry_libc::io::console_write(b"");
    berry_libc::io::exit(0)
}
