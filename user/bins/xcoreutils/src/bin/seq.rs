//! `seq` — the first manifest command that takes arguments: `seq LAST` or
//! `seq FIRST LAST` prints the inclusive integer range one per line (bounded
//! so a serial transcript stays finite). Arguments arrive through the bootstrap
//! channel as the processargs v1.1 blob the kernel replays from the spawn call.
const LIMIT: u64 = 10_000;

fn usage() -> ! {
    berry_libc::io::console_write(b"seq: usage: seq [FIRST] LAST\n");
    berry_libc::io::exit(1)
}

fn parse(text: &str) -> u64 {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) || text.len() > 9 {
        usage();
    }
    text.parse().unwrap()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (first, last) = match args.as_slice() {
        [one] => (1, parse(one)),
        [first, last] => (parse(first), parse(last)),
        _ => usage(),
    };
    if last.saturating_sub(first) >= LIMIT {
        usage();
    }
    for value in first..=last {
        berry_libc::io::console_write(format!("{value}\n").as_bytes());
    }
    berry_libc::io::exit(0)
}
