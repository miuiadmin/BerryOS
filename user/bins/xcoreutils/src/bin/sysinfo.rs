//! `sysinfo` — the guest's identity, baked at build time by the product recipe
//! from the same sources as the archive stamp: `BERRYOS_VERSION` (root
//! Cargo.toml `[workspace.package].version`, the `.berryver` semver), the board
//! and the product form. One fact per line so a serial transcript can be
//! asserted line by line; the machine comes from the target, never a literal.
const VERSION: &str = env!("BERRYOS_VERSION");
const BOARD: &str = env!("BERRYOS_BOARD");
const FORM: &str = env!("BERRYOS_FORM");
const MACHINE: &str = if cfg!(target_arch = "x86_64") { "x86_64" } else { "aarch64" };

fn line(label: &str, value: &str) {
    let mut text = String::with_capacity(label.len() + value.len() + 9);
    text.push_str(label);
    for _ in label.len()..8 {
        text.push(' ');
    }
    text.push_str(value);
    text.push('\n');
    berry_libc::io::console_write(text.as_bytes());
}

fn main() {
    line("os", &format!("BerryOS {VERSION}"));
    line("machine", MACHINE);
    line("board", BOARD);
    line("form", FORM);
    berry_libc::io::exit(0)
}
