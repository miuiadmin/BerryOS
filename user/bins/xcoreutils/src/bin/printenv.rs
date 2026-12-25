//! `printenv` — print the environment exactly as the shell handed it over (the
//! bootstrap second message, processargs v1.1), one `K=V` per line in order
//! (GNU printenv without operands); `FOO=bar printenv` shows the shell's
//! temporary export after its standing set. bsh's own `env` builtin lists the
//! shell's variables; this is the child-side view.
fn main() {
    let mut text = String::new();
    for (key, value) in std::env::vars_os() {
        text.push_str(&key.to_string_lossy());
        text.push('=');
        text.push_str(&value.to_string_lossy());
        text.push('\n');
    }
    berry_libc::io::console_write(text.as_bytes());
    berry_libc::io::exit(0)
}
