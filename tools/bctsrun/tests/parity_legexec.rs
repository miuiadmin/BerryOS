//! bctsrun 十七刀·parity：`--selftest` 腿族执行面 oracle 对拍。oracle =
//! bash 真跑——`bcts-run.sh` `leg()` 函数体（:386-396）逐字提取，以
//! `WORK` 注入合成现场驱动，与 Rust 镜像 `eval_leg`/`run_leg`/`LegBook`
//! 对拍：rc/stdout/stderr 三面 + 计分簿行为（绿红行/计数/收口退码）。
//!
//! 与十六刀 parity_selftest 的分界：那刀对拍「计分面纯函数」（leg 行文/
//! 变异器——无执行）；本刀对拍「执行面」（bash -c 真跑 + 旁件写读回路
//! + LegBook 组合）。十八刀 runner 现场编排面（34 腿序真值对拍）另刀。
//!
//! 语料边界（诚实注记）：腿命令族 = 子进程形/管道形（真源无 bare `exit`
//! 面——eval 内 exit 会杀外层脚本，真源腿命令从不如此写）；函数形腿
//! （`parse_frozen` 族）依赖父壳函数定义，归 runner（十八刀）以函数体
//! 前置注入驱动（十五刀 parity_orchestr sha256_of 前置注入同款先例）。
//! 本刀语料全部自包含子进程形。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。

use bctsrun::legexec::{eval_leg, run_leg, LegBook, ST_ERR, ST_OUT};
use std::path::PathBuf;
use std::process::Command;

mod common;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn sh_ok() -> bool {
    Command::new("bash")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// 合成现场目录：原子占位（`common::claim_dir`，QUEUE 续三十七根因——旧
/// `<pid>-<nanos%1e6>` + `remove_dir_all` 预清形同 tick 撞名互清现场；同
/// 测试内 ev-r/ev-o 连续两次分配在 macOS 1us 时钟粒度下极易同值）。
fn tmpdir(tag: &str) -> PathBuf {
    common::claim_dir(&format!("plex-{tag}"))
}

/// leg() 函数体逐字提取（真源 :386-396——`leg() { … }` 全体含闭合）。
fn leg_fn_body() -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let start = src.find("\n  leg() {  # $1=腿名 $2=期望 0过/2拒 $3=命令串").expect("leg() 锚");
    let end = src[start..].find("\n  }\n").expect("leg() 闭合锚") + start;
    src[start + 1..=end + 3].to_string()
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// bash 报错行的行号归一——oracle 侧脚本前置 leg() 体致 eval 行号必然不同，
/// 行号非对拍面（rc/文案面才是）。三形分歧一并归一到 `bash: line #:`：
///   ① `bash: line N: cmd: …`（bash ≥4 `bash -c` 形 / 脚本内 `$0: line N:` 形）
///   ② `bash: 行 N: cmd: …`（中文 locale 同形）
///   ③ `bash: cmd: …`（bash 3.2 `bash -c` 形——macOS 系统 bash 省略 line 段；
///      Linux bash 5.1 同命令带 line 段——十九刀首版只归一行号、未归一
///      「line 段整体缺席」形，owner Mac 单跑必红）
/// 前缀词（`bash` / `$0` 脚本路径——双侧必然不同：镜像 `bash -c` 报 `bash`、
/// oracle 报 oracle 脚本路径）同归一为 `bash`。行内任意位命中即归一
/// （`format_tail2` 尾两行 `tr '\n' ' '` 拼接后 bash 报错行可前有腿名文案）。
fn norm_lineno(s: &str) -> String {
    /// 一条 bash 报错前缀的候选起点：(偏移, 前缀词长)。前缀词 = `bash`
    /// 或 `/…/bash` 或 `$0` 绝对路径（`/` 开头、无空格、至下一个 `: `）。
    fn find_src(l: &str) -> Option<(usize, usize)> {
        let b = l.find("bash: ")?;
        // 向前回溯到词首（可能是 `/bin/bash` 路径）。
        let mut st = b;
        while st > 0 {
            let c = l[..st].chars().next_back().unwrap();
            if c == '/' || c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-' {
                st -= c.len_utf8();
            } else {
                break;
            }
        }
        let word = &l[st..b + 4];
        if word == "bash" || word.ends_with("/bash") {
            return Some((st, b + 4 - st));
        }
        None
    }
    /// `$0` 脚本路径形前缀（`/abs/path.sh: line N:`——直跑 .sh 件的 bash 报错
    /// 形；`format_tail2` 拼接后可前有腿名文案，故行内任意位命中）。返回
    /// (路径起点, 路径长)。路径 = `/` 开头、无空格、至下一个 `: `。
    fn find_script_src(l: &str) -> Option<(usize, usize)> {
        let mut from = 0;
        while let Some(i) = l[from..].find("/").map(|i| i + from) {
            let (path, after) = l[i..].split_once(": ")?;
            if !path.contains(' ') && after.strip_prefix("line ").or_else(|| after.strip_prefix("行 ")).is_some() {
                return Some((i, path.len()));
            }
            from = i + 1;
        }
        None
    }
    /// 剥 `line N: ` / `行 N: ` 段。
    fn strip_line(after: &str) -> Option<&str> {
        for m in ["line ", "行 "] {
            if let Some(t) = after.strip_prefix(m) {
                let d = t.chars().take_while(|c| c.is_ascii_digit()).count();
                if d > 0 && t[d..].starts_with(": ") {
                    return Some(&t[d + 2..]);
                }
            }
        }
        None
    }
    /// bash 本体报错文案有限集——形③（无 line 段）只对这些归一，防误吞。
    const BASH_ERR: [&str; 6] = [
        "command not found",
        "未找到命令",
        "No such file or directory",
        "syntax error",
        "unexpected EOF",
        "is a directory",
    ];

    /// ④ 任意单 token 前缀词形（`environment: line 4: cmd: command not found`——Linux
    /// bash 5.2 在 `-c` 脚本的函数体内 eval 缺席命令时的报错前缀，2026-12-11 Linux
    /// 宿主首跑实抓）。前缀词本就非对拍面：凡 `<token>: line N: ` / `<token>: 行 N: `
    /// 且后面是 bash 本体报错文案有限集之一的，一并归一。token 不含空白。
    fn find_word_src(l: &str) -> Option<(usize, usize)> {
        for key in [": line ", ": 行 "] {
            let mut from = 0;
            while let Some(i) = l[from..].find(key).map(|i| i + from) {
                let after = &l[i + key.len()..];
                let d = after.chars().take_while(|c| c.is_ascii_digit()).count();
                if d == 0 || !after[d..].starts_with(": ") {
                    from = i + key.len();
                    continue;
                }
                // 回溯到 token 词首：非空白、非冒号的连续串。
                let bytes = l.as_bytes();
                let mut st = i;
                while st > 0 {
                    let c = bytes[st - 1];
                    // 空白、冒号与任何非 ASCII 字节（中文文案）都算词界——shell 名与路径是 ASCII。
                    if c == b' ' || c == b'\t' || c == b':' || !c.is_ascii() {
                        break;
                    }
                    st -= 1;
                }
                if st < i && l[st..i].chars().count() <= 64 {
                    let rest = &after[d + 2..]; // 跳过行号与其后的 `: `
                    if BASH_ERR.iter().any(|e| rest.contains(e)) {
                        return Some((st, i - st));
                    }
                }
                from = i + key.len();
            }
        }
        None
    }

    // 保留尾随换行（`lines()` 剥之——非 bash 行须恒等透传，parity 钉板带 `\n`）。
    let trailing_nl = if s.ends_with('\n') { "\n" } else { "" };
    let body = s
        .lines()
        .map(|l| {
            let src = find_script_src(l).or_else(|| find_src(l)).or_else(|| find_word_src(l));
            let Some((st, wl)) = src else { return l.to_string() };
            let after = &l[st + wl + 2..]; // 跳过 `<src>: `
            let head = &l[..st];
            if let Some(rest) = strip_line(after) {
                return format!("{head}bash: line #: {rest}");
            }
            if BASH_ERR.iter().any(|e| after.contains(e)) {
                return format!("{head}bash: line #: {after}");
            }
            l.to_string()
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!("{body}{trailing_nl}")
}

/// 归一函数三形钉板（二十刀随刀：行号两 locale 形 + bash 3.2 无 line 段形
/// 都必须归一到同一形——十九刀修了 locale、漏了 line 段整体缺席，owner Mac
/// bash 3.2 单跑恒红）。
#[test]
fn norm_lineno_both_locales() {
    assert_eq!(norm_lineno("bash: 行 1: x: 未找到命令\n"), "bash: line #: x: 未找到命令\n");
    assert_eq!(norm_lineno("bash: line 14: x: command not found\n"), "bash: line #: x: command not found\n");
    // 多处 + 两形混排：各自归一，行号后的冒号保留一位。
    assert_eq!(norm_lineno("a bash: line 3: p\nb bash: 行 9: q\n"), "a bash: line #: p\nb bash: line #: q\n");
    // 形③：bash 3.2 `bash -c` 省略 line 段；`$0` 路径前缀同归一。
    assert_eq!(norm_lineno("bash: x: command not found\n"), "bash: line #: x: command not found\n");
    assert_eq!(norm_lineno("/bin/bash: x: command not found\n"), "bash: line #: x: command not found\n");
    assert_eq!(norm_lineno("/tmp/o.sh: line 14: x: command not found\n"), "bash: line #: x: command not found\n");
    // 腿红行内嵌脚本路径形（format_tail2 尾两行拼接——真源直跑 .sh 的实形）。
    assert_eq!(
        norm_lineno("bcts: selftest 腿红：缺席命令腿（期望 rc=0 实得 rc=127）：/home/r/w/tools/bcts-run.sh: line 14: x: command not found \n"),
        "bcts: selftest 腿红：缺席命令腿（期望 rc=0 实得 rc=127）：bash: line #: x: command not found \n"
    );
    // 三形同一命令归一后必须全等（parity 对拍的真正不变量）。
    let a = norm_lineno("bash: definitely_absent_cmd_xyz: command not found\n");
    let b = norm_lineno("bash: line 1: definitely_absent_cmd_xyz: command not found\n");
    let c = norm_lineno("/tmp/o.sh: line 14: definitely_absent_cmd_xyz: command not found\n");
    assert_eq!(a, b);
    assert_eq!(b, c);
    // 无数字 / 非冒号后缀 / 非目标形：原样不动（不误吞）。
    assert_eq!(norm_lineno("bash: line x: y"), "bash: line x: y");
    assert_eq!(norm_lineno("bash: line 12 no colon"), "bash: line 12 no colon");
    assert_eq!(norm_lineno("plain"), "plain");
    // 前缀非 bash 源（含空格的自由文案）不归一。
    assert_eq!(norm_lineno("some note: command not found in docs"), "some note: command not found in docs");
    // 形④：Linux bash 5.2 函数体内 eval 缺席命令的前缀词形；前有腿名文案也命中。
    assert_eq!(
        norm_lineno("bcts: selftest 腿红：缺席命令腿（期望 rc=0 实得 rc=127）：environment: line 4: x: command not found \n"),
        "bcts: selftest 腿红：缺席命令腿（期望 rc=0 实得 rc=127）：bash: line #: x: command not found \n"
    );
    // token 后面不是 bash 本体文案的不归一。
    assert_eq!(norm_lineno("qemu: line 3: started"), "qemu: line 3: started");
}

/// oracle 真跑：真源 leg() 体 + 单腿——(rc, stdout, stderr)。
/// `work` = oracle 侧独立旁件目录（WORK 注入；真源 WORK 为壳变量，env
/// 注入对 bash -c 等价可见）。
fn bash_leg_oracle(
    script_extra: &str,
    work: &PathBuf,
) -> (i32, String, String) {
    let script = format!(
        "set -u\n{}\nlegs=0; fail_legs=0\n{}\n",
        leg_fn_body(),
        script_extra
    );
    let o = Command::new("bash")
        .arg("-c")
        .arg(&script)
        .env("WORK", work)
        .output()
        .expect("spawn oracle");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn parity_eval_leg_rc_streams() {
    if !sh_ok() {
        return;
    }
    let rust_w = tmpdir("ev-r");
    let orc_w = tmpdir("ev-o");
    for cmd in [
        "bash -c 'echo hi; echo bad >&2; exit 3'",
        "true",
        "bash -c 'printf e1 >&2; printf e2 >&2; exit 0'",
        "definitely_absent_cmd_xyz",
        "bash -c 'exit 7'",
    ] {
        let r = eval_leg(cmd, &rust_w).unwrap();
        // oracle：真源 eval 语义（壳内 eval + 旁件重定向 + rc=$?）。
        let extra = format!(
            "eval {} > \"$WORK/st.out\" 2> \"$WORK/st.err\"\nrc=$?\nprintf 'RC=%d\\n' \"$rc\"\n",
            shell_quote(cmd)
        );
        let (code, out, _err) = bash_leg_oracle(&extra, &orc_w);
        assert_eq!(code, 0, "oracle 自身退码：{cmd}");
        let oracle_rc: i32 = out
            .trim()
            .strip_prefix("RC=")
            .and_then(|s| s.parse().ok())
            .unwrap_or(-1);
        assert_eq!(r.rc, oracle_rc, "rc face: {cmd}");
        // 旁件终态双侧逐字节全等（st.out/st.err——各写各自目录后比对）。
        assert_eq!(
            r.stdout,
            std::fs::read_to_string(orc_w.join(ST_OUT)).unwrap_or_default(),
            "st.out: {cmd}"
        );
        let orc_err = std::fs::read_to_string(orc_w.join(ST_ERR)).unwrap_or_default();
        assert_eq!(norm_lineno(&r.stderr), norm_lineno(&orc_err), "st.err: {cmd}");
        // Rust 侧旁件在席且与读回一致（写读回路实证）。
        assert_eq!(
            std::fs::read_to_string(rust_w.join(ST_OUT)).unwrap_or_default(),
            r.stdout
        );
        assert_eq!(
            std::fs::read_to_string(rust_w.join(ST_ERR)).unwrap_or_default(),
            r.stderr
        );
    }
    let _ = std::fs::remove_dir_all(&rust_w);
    let _ = std::fs::remove_dir_all(&orc_w);
}

#[test]
fn parity_run_leg_lines_vs_source_leg() {
    if !sh_ok() {
        return;
    }
    let rust_w = tmpdir("rl-r");
    let orc_w = tmpdir("rl-o");
    let cases: Vec<(&str, i32, &str)> = vec![
        ("绿腿", 0, "true"),
        ("绿腿·期望拒形", 2, "bash -c 'exit 2'"),
        ("红腿", 0, "bash -c 'echo one; echo two >&2; exit 2'"),
        ("拒面腿", 2, "bash -c 'exit 3'"),
        ("多行 stderr 腿", 0, "bash -c 'echo e1 >&2; echo e2 >&2; echo e3 >&2; exit 1'"),
        ("缺席命令腿", 0, "definitely_absent_cmd_xyz"),
    ];
    for (name, expect, cmd) in cases {
        let o = run_leg(name, expect, cmd, &rust_w).unwrap();
        let extra = format!("leg {} {} {}\n", shell_quote(name), expect, shell_quote(cmd));
        let (_code, out, err) = bash_leg_oracle(&extra, &orc_w);
        let out_lines: Vec<String> = out.lines().map(|l| l.to_string()).collect();
        let err_lines: Vec<String> = err.lines().map(|l| l.to_string()).collect();
        let oracle_err_lines: Vec<String> = norm_lineno(&err)
            .lines()
            .map(|l| l.to_string())
            .collect();
        let rust_err_lines: Vec<String> = norm_lineno(&o.stderr.join("\n"))
            .lines()
            .map(|l| l.to_string())
            .collect();
        assert_eq!(o.stdout, out_lines, "stdout face: {name}");
        assert_eq!(rust_err_lines, oracle_err_lines, "stderr face: {name}");
        // pass 位与 oracle 红行在场性互证。
        assert_eq!(o.pass, !err_lines.iter().any(|l| l.contains("腿红")), "pass face: {name}");
    }
    let _ = std::fs::remove_dir_all(&rust_w);
    let _ = std::fs::remove_dir_all(&orc_w);
}

#[test]
fn parity_leg_book_finalize_two_forms() {
    if !sh_ok() {
        return;
    }
    let rust_w = tmpdir("bk-r");
    let orc_w = tmpdir("bk-o");
    // 红簿：1/3 红——oracle = 真源 leg() 三连发 + :547-553 收口段体逐字。
    let extra_red = "leg a 0 'true'\nleg b 0 'bash -c \"exit 5\"'\nleg c 0 'true'\nif [ \"$fail_legs\" -gt 0 ]; then echo \"bcts: FAIL: selftest ${fail_legs}/${legs} 腿红\" >&2; exit 1; fi\n";
    let (code, _out, err) = bash_leg_oracle(extra_red, &orc_w);
    let mut b = LegBook::new();
    assert!(b.record("a", 0, "true", &rust_w).unwrap());
    assert!(!b.record("b", 0, "bash -c 'exit 5'", &rust_w).unwrap());
    assert!(b.record("c", 0, "true", &rust_w).unwrap());
    assert_eq!(b.legs, 3);
    assert_eq!(b.fail_legs, 1);
    let (out, err_lines, rc) = b.finalize();
    assert_eq!(rc, code);
    assert_eq!(rc, 1);
    // oracle stderr = 红腿行 + 收口 FAIL 行；finalize 出口 = 仅收口行
    //（红腿行在 LegBook.stderr 缓冲——簿两出口面分野）。
    let oracle_all: Vec<String> = norm_lineno(&err)
        .lines()
        .map(|l| l.to_string())
        .collect();
    let mut rust_all: Vec<String> = norm_lineno(&b.stderr.join("\n"))
        .lines()
        .map(|l| l.to_string())
        .collect();
    // oracle 侧收口 FAIL 行也进 stderr；簿的 finalize 出口补回同面。
    rust_all.extend(err_lines.iter().cloned());
    let oracle_final = oracle_all
        .iter()
        .filter(|l| l.starts_with("bcts: FAIL: selftest"))
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(err_lines, oracle_final);
    assert_eq!(rust_all, oracle_all);
    assert!(out.is_empty());
    // 全绿簿：收口退码 0——oracle 同构（绿行文案非收口段发射，只对码）。
    let extra_green = "leg x 0 'true'\nleg y 2 'bash -c \"exit 2\"'\nexit 0\n";
    let (code2, _out2, _err2) = bash_leg_oracle(extra_green, &orc_w);
    let mut b2 = LegBook::new();
    assert!(b2.record("x", 0, "true", &rust_w).unwrap());
    assert!(b2.record("y", 2, "bash -c 'exit 2'", &rust_w).unwrap());
    let (out2, err2, rc2) = b2.finalize();
    assert_eq!(rc2, code2);
    assert_eq!(rc2, 0);
    assert!(err2.is_empty());
    assert_eq!(out2.len(), 1);
    assert!(out2[0].starts_with("bcts: selftest 2/2 腿绿"));
    let _ = std::fs::remove_dir_all(&rust_w);
    let _ = std::fs::remove_dir_all(&orc_w);
}

#[test]
fn parity_sidecar_prior_content_truncated() {
    if !sh_ok() {
        return;
    }
    let rust_w = tmpdir("sc-r");
    let orc_w = tmpdir("sc-o");
    // 残留旁件不泄漏：双侧先写陈旧内容再跑真腿，旁件清空终态全等。
    for w in [&rust_w, &orc_w] {
        std::fs::write(w.join(ST_OUT), "stale-out\n").unwrap();
        std::fs::write(w.join(ST_ERR), "stale-err-very-long\n").unwrap();
    }
    let r = eval_leg("true", &rust_w).unwrap();
    let extra = "eval 'true' > \"$WORK/st.out\" 2> \"$WORK/st.err\"\n";
    let _ = bash_leg_oracle(extra, &orc_w);
    assert_eq!(r.stdout, "");
    assert_eq!(r.stderr, "");
    assert_eq!(r.stdout, std::fs::read_to_string(orc_w.join(ST_OUT)).unwrap_or_default());
    assert_eq!(r.stderr, std::fs::read_to_string(orc_w.join(ST_ERR)).unwrap_or_default());
    let _ = std::fs::remove_dir_all(&rust_w);
    let _ = std::fs::remove_dir_all(&orc_w);
}
