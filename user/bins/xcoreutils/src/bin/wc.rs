//! `wc` — the first manifest command that reads stdin (a pipe stage): with no
//! file operands it counts lines, words and bytes of fd 0 until EOF and prints
//! them Linux-style (right-aligned to the widest count); `-l`/`-w`/`-c` print
//! one count. stdin arrives as the preloaded second bootstrap handle.
fn main() {
    let mut args = std::env::args().skip(1);
    let mode = match (args.next().as_deref(), args.next()) {
        (None, None) => "all",
        (Some("-l"), None) => "lines",
        (Some("-w"), None) => "words",
        (Some("-c"), None) => "bytes",
        _ => usage(),
    };
    let mut data = Vec::new();
    let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut data);
    let lines = data.iter().filter(|&&b| b == b'\n').count();
    let words = data.split(|&b| b.is_ascii_whitespace()).filter(|w| !w.is_empty()).count();
    let bytes = data.len();
    let text = match mode {
        "lines" => format!("{lines}\n"),
        "words" => format!("{words}\n"),
        "bytes" => format!("{bytes}\n"),
        _ => {
            let width = [lines, words, bytes]
                .iter()
                .map(|n: &usize| n.to_string().len())
                .max()
                .unwrap_or(1);
            format!("{lines:>width$} {words:>width$} {bytes:>width$}\n")
        }
    };
    berry_libc::io::console_write(text.as_bytes());
    berry_libc::io::exit(0)
}

fn usage() -> ! {
    berry_libc::io::console_write(b"wc: usage: wc [-l | -w | -c]\n");
    berry_libc::io::exit(1)
}
