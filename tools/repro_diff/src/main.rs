//! `repro-diff`——位对位比对核的命令行出口（releng §2.1 流程图里「SHA256(A) == SHA256(B) ?」的那个判点）：
//! 相等退 0 并印 PASS（「通过 G-REL-1 门禁」的出口），不等退 1 并印报告（「拦截发布」的出口）。
//! 读文件、印字、退出去只在这里；参数怎么读、怎么判、报告长什么样都在 lib。

#![forbid(unsafe_code)]

use std::process::ExitCode;
use std::string::String;
use std::vec::Vec;

use berry_repro_diff::{judge, parse_args, USAGE};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (a, b, opts) = match parse_args(&args) {
        Ok(parsed) => parsed,
        Err(why) => {
            eprintln!("repro-diff: {why}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let (x, y) = match (read(&a), read(&b)) {
        (Ok(x), Ok(y)) => (x, y),
        (Err(why), _) | (_, Err(why)) => {
            eprintln!("{why}");
            return ExitCode::from(2);
        }
    };
    let verdict = judge(&x, &y, opts);
    print!("{}", verdict.out);
    ExitCode::from(verdict.exit.code() as u8)
}

fn read(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("repro-diff: 读不了 {path}：{e}"))
}
