//! bctsrun 十一刀·parity：步④标准流装载段 oracle 对拍。oracle = bash 真跑
//! ——`bcts-run.sh` :745-753 装载段逐字提取（合成 smoke.out 驱动；smoke.sh
//! 子进程面不在此刀——装载段的纯文本判定面：sed 前缀剥离/非空计数/corpus
//! 拼接三段）。对拍面：N_LOGS 计数全等 + observed.log 字节全等。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。段体单源 = 文件定位锚提取，
//! 锚漂移即测试红（八～十刀先例：语义从真文件取段，防双写）。

use bctsrun::smokeload::{concat_corpus, count_nonempty, n_logs, serial_log_paths};
use std::path::{Path, PathBuf};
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

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// oracle：装载段 :745-753 逐字（`$WORK` → 入参目录；smoke.out 由测试
/// 预置，SERIAL_LIST/observed.log 由段体自产）。
///
/// 定位锚：`# 保留串口日志行形如` 注释行起（**排锚行本身**——注释非
/// 段体）至 `done < "$SERIAL_LIST"` 行止（区间整取——sed/grep/守卫/
/// while-read 四段随之；`exit 1` 守卫分支在镜像侧为空集守卫纯函数核
/// `n_logs`，退出面归 CLI 不参与字节对拍）。
fn oracle_seg(work: &str) -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.trim_start().starts_with("SERIAL_LIST=\"$WORK/serial-logs.txt\""))
        .expect("bcts-run.sh 缺装载段起锚（SERIAL_LIST 赋值行）");
    let end = lines
        .iter()
        .skip(start + 1)
        .position(|l| l.contains("done < \"$SERIAL_LIST\""))
        .map(|i| i + start + 1)
        .expect("bcts-run.sh 缺装载段止锚");
    assert!(start < end, "装载段锚序倒置");
    // 段体行取原行（含缩进——bash 嵌套块体，顶层直跑须去缩进）。止锚行
    // = `while IFS= read -r lg; do cat …; done < "$SERIAL_LIST"` 单行循环
    //（装载段消费面本体——contains 锚：while 行的 done 在行尾）。
    let body = lines[start..=end]
        .iter()
        .map(|l| l.trim_start())
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "set -u\nWORK={work}\nSMOKE_OUT=\"$WORK/smoke.out\"\n{body}\nprintf '%s' \"$N_LOGS\"\necho\nprintf '==CORPUS==\\n'\ncat \"$WORK/observed.log\"\n",
        work = shell_quote(work),
    )
}

/// 合成现场 → oracle 真跑 → (重写后 smoke.out, stdout, stderr)。
///
/// 路径形处理：真源 smoke.sh 产绝对路径；合成现场把 logs 的 path 键视为
/// 逻辑路径，在 tmp 根下实体化，并把 smoke.out 中 `smoke: 串口日志保留：<path>`
/// 行的 `<path>` 重写为 tmp 下绝对路径（**仅替换前缀后的路径段**——行内
/// 其余原样）。镜像侧 `mirror` 消费同一份重写 smoke.out + 同一 path→内容
/// 表（按键 = 逻辑路径查），保证两侧读同一文件。
///
/// stdout 形态 = `<N_LOGS>\n==CORPUS==\n<observed.log 字节流>`。
fn run_oracle<'a>(
    smoke_out: &str,
    logs: &'a [(String, String)],
) -> (String, std::collections::HashMap<String, String>, String, String) {
    // 原子占位（common::claim_dir）——旧 `<pid>-<nanos>` + remove_dir_all 形同 tick
    // 并发撞名互清现场（QUEUE 续三十七）；占位即独占空目录，不清场。
    let tmp = common::claim_dir("smokeload");
    let work = tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();
    // 逻辑路径 → tmp 实体路径（绝对形去前导 / 挂 tmp 根下）。
    let mut real: std::collections::HashMap<String, String> = Default::default();
    for (path, content) in logs {
        let p = if Path::new(path).is_absolute() {
            tmp.join(path.strip_prefix('/').unwrap())
        } else {
            tmp.join(path)
        };
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&p, content).unwrap();
        real.insert(path.clone(), p.to_string_lossy().to_string());
    }
    // smoke.out 路径段重写（保留行剥前缀后 = 逻辑路径 → tmp 实体路径）。
    let mut rewritten = String::new();
    for line in smoke_out.split('\n') {
        if let Some(rest) = line.strip_prefix("smoke: 串口日志保留：") {
            if let Some(r) = real.get(rest) {
                rewritten.push_str("smoke: 串口日志保留：");
                rewritten.push_str(r);
                rewritten.push('\n');
                continue;
            }
        }
        rewritten.push_str(line);
        rewritten.push('\n');
    }
    // split 尾：末行无换行时 split 多出空尾段——pop 掉并去掉尾换行还原。
    if !smoke_out.ends_with('\n') {
        rewritten.pop();
    }
    std::fs::write(work.join("smoke.out"), &rewritten).unwrap();
    let out = Command::new("bash")
        .arg("-c")
        .arg(oracle_seg(&work.to_string_lossy()))
        .current_dir(&tmp)
        .output()
        .expect("bash 启动失败");
    let _ = std::fs::remove_dir_all(&tmp);
    (
        rewritten,
        real,
        String::from_utf8_lossy(&out.stdout).to_string(),
        String::from_utf8_lossy(&out.stderr).to_string(),
    )
}

/// 镜像侧同现场对拍：路径提取 → 计数 → corpus 拼接（read 侧尾行丢弃
/// 语义：列表末行无换行时该路径不进 corpus——镜像 `read_dropped` 面）。
/// `content_of` = 逻辑路径 → 内容查表闭包（重写 smoke.out 中已是实体路径，
/// 经 `real` 反查回逻辑路径——镜像侧只关心内容序，路径形不参与对拍）。
fn mirror(
    rewritten: &str,
    real: &std::collections::HashMap<String, String>,
    logs: &[(String, String)],
) -> (usize, String) {
    let paths = serial_log_paths(rewritten);
    let count = count_nonempty(&join_lines(&paths));
    // read 侧消费：列表文件行序 = paths；尾行无换行 → 最后一条丢。
    let list_has_trailing_nl = !rewritten.is_empty() && rewritten.ends_with('\n');
    let consumed: Vec<String> = if list_has_trailing_nl {
        paths.clone()
    } else {
        paths[..paths.len().saturating_sub(1)].to_vec()
    };
    // 实体路径 → 内容（经逻辑路径反查）。
    let mut by_real: std::collections::HashMap<String, String> = Default::default();
    for (lp, rp) in real {
        if let Some((_, c)) = logs.iter().find(|(p, _)| p == lp) {
            by_real.insert(rp.clone(), c.clone());
        }
    }
    let contents: Vec<String> = consumed
        .iter()
        .filter_map(|p| by_real.get(p).cloned())
        .collect();
    (count, concat_corpus(&contents))
}

/// sed 输出序列化（行 + 换行；末行无换行则输出同样无换行）。
fn join_lines(paths: &[String]) -> String {
    let mut s = String::new();
    for (i, p) in paths.iter().enumerate() {
        if i > 0 {
            s.push('\n');
        }
        s.push_str(p);
    }
    s
}

#[test]
fn parity_smokeload_standard_flow() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 三份串口日志（末行各带换行——smoke.sh rotate_log 正常形）。
    let logs = vec![
        ("/tmp/w/serial-01.log".to_string(), "MARK a\nDEMO ok\n".to_string()),
        ("/tmp/w/serial-02.log".to_string(), "MARK b\n".to_string()),
        ("/tmp/w/serial-03.log".to_string(), "TAB ok\n".to_string()),
    ];
    let smoke_out = "smoke: boot ok\n\
        smoke: 串口日志保留：/tmp/w/serial-01.log\n\
        smoke: 串口日志保留：/tmp/w/serial-02.log\n\
        smoke: 串口日志保留：/tmp/w/serial-03.log\n";
    let (_rw, _real, stdout, stderr) = run_oracle(smoke_out, &logs);
    assert!(stderr.is_empty(), "oracle stderr 非空：{stderr}");
    let (n, corpus) = mirror(&_rw, &_real, &logs);
    let expected = format!("{n}\n==CORPUS==\n{corpus}");
    assert_eq!(stdout, expected);
    assert_eq!(n, 3);
    assert_eq!(
        corpus,
        "MARK a\nDEMO ok\nMARK b\nTAB ok\n"
    );
    assert_eq!(n_logs(smoke_out), 3);
}

#[test]
fn parity_smokeload_empty_and_guard() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 零保留行 → sed 产空列表 → N_LOGS=0（grep -c . 退 1 由 || true 收编）
    // → 空集守卫 exit 1（oracle 侧守卫真触发；镜像侧 n_logs=0 判面同值）。
    let logs: Vec<(String, String)> = vec![];
    let smoke_out = "smoke: boot ok\nno keep lines\n";
    let (_rw, _real, stdout, stderr) = run_oracle(smoke_out, &logs);
    assert_eq!(
        stdout, "",
        "零保留行：oracle 走守卫 exit 1，stdout 空"
    );
    assert!(
        stderr.contains("bcts: FAIL: 未取到保留串口日志"),
        "守卫文案未触发：{stderr}"
    );
    assert_eq!(n_logs(smoke_out), 0);
}

#[test]
fn parity_smokeload_interleaved_and_empty_path_line() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 保留行与普通行交错 + 前缀后零字符行（剥出空行 → grep -c . 不数）
    // + 路径内嵌空格形（sed 剥前缀后行内其余原样）。
    let logs = vec![
        ("/tmp/w d/serial 04.log".to_string(), "X\n".to_string()),
        ("/tmp/w/serial-05.log".to_string(), "Y".to_string()),
    ];
    let smoke_out = "head\n\
        smoke: 串口日志保留：\n\
        mid\n\
        smoke: 串口日志保留：/tmp/w d/serial 04.log\n\
        smoke: 串口日志保留：/tmp/w/serial-05.log\n";
    let (_rw, _real, stdout, stderr) = run_oracle(smoke_out, &logs);
    // 空路径行 → `cat ""` 真源行为：stderr 报 ENOENT 但**继续**（while 循环
    // 体尾命令非 set -e 面，循环照走）。断言该 stderr 形态而非空——真源
    // 行为如实镜像，镜像侧 count/corpus 面不受 stderr 影响。
    // cat 的 ENOENT 文案按宿主：macOS 是「cat: : No such file or directory」，GNU coreutils
    // 是「cat: '': No such file or directory」——断 cat 报 ENOENT，不断引号写法。
    assert!(
        stderr.contains("cat:") && stderr.contains("No such file or directory"),
        "空路径行 cat ENOENT 形未现：{stderr}"
    );
    let (n, corpus) = mirror(&_rw, &_real, &logs);
    let expected = format!("{n}\n==CORPUS==\n{corpus}");
    assert_eq!(stdout, expected);
    // 计数 = 2（空路径行不数）；corpus = 空路径行 cat 空文件零贡献 +
    assert_eq!(n, 2);
    assert_eq!(corpus, "X\nY");
    assert_eq!(n_logs(smoke_out), 2);
}

#[test]
fn parity_smokeload_tail_no_newline_drop() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 钉序分歧面：smoke.out 末保留行无换行 → sed 输出无尾换行 →
    // grep -c . 计数含末行 → read 丢末条 → corpus 缺末件。
    let logs = vec![
        ("/tmp/w/serial-01.log".to_string(), "A\n".to_string()),
        ("/tmp/w/serial-02.log".to_string(), "B\n".to_string()),
    ];
    let smoke_out = "smoke: 串口日志保留：/tmp/w/serial-01.log\n\
        smoke: 串口日志保留：/tmp/w/serial-02.log";
    let (_rw, _real, stdout, stderr) = run_oracle(smoke_out, &logs);
    assert!(stderr.is_empty(), "oracle stderr 非空：{stderr}");
    let (n, corpus) = mirror(&_rw, &_real, &logs);
    let expected = format!("{n}\n==CORPUS==\n{corpus}");
    assert_eq!(stdout, expected);
    assert_eq!(n, 2, "计数含末行（grep -c . 语义）");
    assert_eq!(corpus, "A\n", "corpus 缺末件（read 尾行丢弃）");
}

#[test]
fn parity_smokeload_no_newline_midfile_glue() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 上件末行无换行 → 下件首行粘连（cat 字节流零分隔符）。
    let logs = vec![
        ("/tmp/w/s1.log".to_string(), "A\nB".to_string()),
        ("/tmp/w/s2.log".to_string(), "C\n".to_string()),
    ];
    let smoke_out = "smoke: 串口日志保留：/tmp/w/s1.log\n\
        smoke: 串口日志保留：/tmp/w/s2.log\n";
    let (_rw, _real, stdout, stderr) = run_oracle(smoke_out, &logs);
    assert!(stderr.is_empty(), "oracle stderr 非空：{stderr}");
    let (n, corpus) = mirror(&_rw, &_real, &logs);
    let expected = format!("{n}\n==CORPUS==\n{corpus}");
    assert_eq!(stdout, expected);
    assert_eq!(corpus, "A\nBC\n");
}
