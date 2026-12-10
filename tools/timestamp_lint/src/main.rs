//! `timestamp-lint <目录>…`：只读地扫目录树里的 Rust、C、汇编源与 `Cargo.toml`，找编进产物的构建时刻。
//! 零命中退 0；有命中逐条印到标准输出并退 1；没给目录或目录读不了退 2。判法都在 lib。

#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;
use std::string::String;
use std::vec::Vec;

use berry_timestamp_lint::{Hit, Report, scan_tree};

const USAGE: &str = "用法：timestamp-lint <目录>…\n  \
只读扫描：认得的源文件（Rust、C、汇编、Cargo.toml）的活代码里出现 __DATE__、__TIME__ 或 built 依赖即命中；\n  \
注释与字符串字面量里的提及不算。版本库、reference/、各 target 目录与本件自己不进。\n  \
退出码：0 零命中；1 有命中；2 用法错或目录读不了。";

fn main() -> ExitCode {
    let dirs: Vec<String> = std::env::args().skip(1).collect();
    if dirs.is_empty() || dirs.iter().any(|d| d.starts_with('-')) {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let mut files = 0usize;
    let mut hits: Vec<Hit> = Vec::new();
    for d in &dirs {
        let shown = |r: Report| -> Report {
            Report {
                hits: r.hits.into_iter().map(|mut h| {
                    h.path = format!("{d}/{}", h.path);
                    h
                }).collect(),
                files: r.files,
            }
        };
        match scan_tree(Path::new(d)).map(shown) {
            Ok(report) => {
                files += report.files;
                hits.extend(report.hits);
            }
            Err(e) => {
                eprintln!("timestamp-lint: 读不了 {d}：{e}");
                return ExitCode::from(2);
            }
        }
    }
    hits.sort_by(|a, b| (&a.path, a.line, a.col).cmp(&(&b.path, b.line, b.col)));
    for h in &hits {
        println!("{h}");
    }
    let n = hits.len();
    if n == 0 {
        eprintln!("timestamp-lint: 扫了 {files} 个源文件，零命中");
        ExitCode::from(0)
    } else {
        eprintln!("timestamp-lint: 扫了 {files} 个源文件，{n} 处命中");
        ExitCode::from(1)
    }
}
