//! `false` — exit 1 without output (see `true.rs` for the empty write).
fn main() {
    berry_libc::io::console_write(b"");
    berry_libc::io::exit(1)
}
