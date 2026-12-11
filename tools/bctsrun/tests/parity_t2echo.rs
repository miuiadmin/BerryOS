//! bctsrun 十三刀·parity：T2 分流回显面 oracle 对拍。oracle = bash 真跑
//! ——`bcts-run.sh` :297-318 t2_dry/t2_run 段逐字提取（t2_check.py 真件
//! TSV 驱动；reconcile_t2 子进程面 = t2_run 头两行 + verdict 行拆解，
//! 对账本体九刀镜像已绿——本刀只拍回显文本）。对拍面：stdout 逐行全等。
//!
//! bash 缺席 = skip。段体单源 = 文件定位锚提取，锚漂移即测试红。

use bctsrun::t2echo::{t2_dry_echo, t2_load, t2_pass_line, t2_run_head};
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

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// oracle：t2_dry/t2_run 回显段逐字提取。
///
/// 提取域：两 awk 块 + echo 行（dry 完行/verdict PASS 行）——t2_load 与
/// reconcile_t2 调用面在镜像侧已由 t2_load/t2_run_head 组合承载，本
/// oracle 只驱动**文本发射面**：预置 `$WORK/entries-t2.tsv`（真件经
/// t2_check.py 产），然后跑提取出的 awk/echo 段。
fn oracle_script(work: &str, mode: &str) -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    // 锚 1：t2_dry 内首 echo 行。
    let d0 = lines
        .iter()
        .position(|l| l.contains("echo \"bcts: 模式 = frozen(t2)；清单 = $1\""))
        .expect("bcts-run.sh 缺 t2_dry 模式行锚");
    // 锚 2：t2_dry 内尾 echo（dry 完行）。
    let d1 = lines
        .iter()
        .position(|l| l.contains("echo \"bcts: dry 完（Tier 2 v0 = 静态对账 + 动态回放随槽位开放；去 --dry 跑对账）\""))
        .expect("bcts-run.sh 缺 dry 完行锚");
    // 锚 3：t2_run verdict PASS 行（锚在席即够——文案字面量由 _ 断言守）。
    assert!(
        lines.iter().any(|l| l.contains("echo \"bcts: verdict = PASS（T2 v0 = 静态对账；动态 wire 回放随槽位开放——Q8 四件套全绿才开）\"")),
        "bcts-run.sh 缺 verdict PASS 行锚"
    );
    // t2_run 的 META awk 行 = t2_dry META 行的超集（尾段多 abi_snapshot
    // 两域）——独立定位：含 abi_snapshot 的 awk 单引号块首行。
    let rm0 = lines
        .iter()
        .position(|l| l.contains("awk -F'\\t' '$1==\"META\"{print \"bcts: 合同 \"$4\" 例 / 用例行 \"$5\"（≥ tier2_floor \"$3\"）；platform_revision = \"$2\"；frozen_at = \"$6\"；abi_snapshot = \"$7\"（\"$8\"）\"}'"))
        .expect("bcts-run.sh 缺 t2_run META awk 锚");
    // awk 块行取原行（块首行含引号前缀，块体两行缩进——去缩进直跑）。
    let dry_awks = lines[d0 + 1..=d1 - 1]
        .iter()
        .map(|l| l.trim_start().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    // dry 段 = 尾 echo 前的三个 awk 块 + 头部 META awk（d0+1..=d1-1 内含
    // 首 awk〔print 形〕与次 awk〔多行块〕）。
    match mode {
        "dry" => format!(
            "set -u\nWORK={w}\nF1={f1}\necho \"bcts: 模式 = frozen(t2)；清单 = $F1\"\n{awks}\necho \"{tail}\"\n",
            w = shell_quote(work),
            f1 = "$WORK/entries-t2.tsv",
            awks = dry_awks,
            tail = "bcts: dry 完（Tier 2 v0 = 静态对账 + 动态回放随槽位开放；去 --dry 跑对账）",
        ),
        _ => format!(
            "set -u\nWORK={w}\nF1={f1}\necho \"bcts: 模式 = frozen(t2)；清单 = $F1\"\n{meta_awk}\necho \"{pass}\"\n",
            w = shell_quote(work),
            f1 = "$WORK/entries-t2.tsv",
            meta_awk = lines[rm0].to_string(),
            pass = "bcts: verdict = PASS（T2 v0 = 静态对账；动态 wire 回放随槽位开放——Q8 四件套全绿才开）",
        ),
    }
}

/// 预置 work 现场（真件 → t2_check.py TSV）→ oracle 真跑 → stdout。
fn run_oracle(mode: &str, tsv: &str) -> (String, String) {
    // 原子占位（common::claim_dir）——旧 `<pid>-<nanos>` + remove_dir_all 形同 tick
    // 并发撞名互清现场（QUEUE 续三十七：dry_full/synthetic_alignment_edges 读到
    // 被并发测截断的 entries-t2.tsv）；占位即独占空目录，不清场。
    let tmp = common::claim_dir("t2echo");
    std::fs::write(tmp.join("entries-t2.tsv"), tsv).unwrap();
    let list_path = tmp.join("entries-t2.tsv").to_string_lossy().to_string();
    // 真源自带 `export LC_ALL=C`（bcts-run.sh:91 语区钉）；提取出来的 awk 段要在同一枚
    // 钉下跑：gawk/mawk 在 UTF-8 语区按字符补 `%-18s`，而镜像与 macOS onetrue awk 一样
    // 按字节补——2026-12-11 Linux 宿主首跑实抓（cjk_pad 腿）。
    let out = Command::new("bash")
        .arg("-c")
        .arg(oracle_script(tmp.to_str().unwrap(), mode))
        .current_dir(&tmp)
        .env("LC_ALL", "C")
        .output()
        .expect("bash 启动失败");
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(
        out.status.success(),
        "oracle bash 非零退：{}",
        String::from_utf8_lossy(&out.stderr)
    );
    (String::from_utf8_lossy(&out.stdout).to_string(), list_path)
}

fn real_tsv() -> String {
    let root = repo_root();
    let out = Command::new("python3")
        .arg(root.join("tools/bcts/t2_check.py"))
        .arg(root.join("tools/bcts/frozen/bcts-t2@1.toml"))
        .output()
        .expect("t2_check.py 启动失败");
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout).to_string()
}

#[test]
fn parity_t2echo_dry_full() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    let tsv = real_tsv();
    let (oracle, list_path) = run_oracle("dry", &tsv);
    let entries: Vec<String> = tsv.split('\n').filter(|l| !l.is_empty()).map(|l| l.to_string()).collect();
    let mirror = t2_dry_echo(&entries, &list_path);
    let mirror_text = format!("{}\n", mirror.join("\n"));
    assert_eq!(oracle, mirror_text);
}

#[test]
fn parity_t2echo_run_head_and_pass() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    let tsv = real_tsv();
    let (oracle, list_path) = run_oracle("run", &tsv);
    let entries: Vec<String> = tsv.split('\n').filter(|l| !l.is_empty()).map(|l| l.to_string()).collect();
    let head = t2_run_head(&entries, &list_path, "/repo");
    let mirror = format!("{}\n{}\n", head.join("\n"), t2_pass_line());
    assert_eq!(oracle, mirror);
}

#[test]
fn parity_t2echo_synthetic_alignment_edges() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 合成 TSV：op 号 15/16 边界（dec→hex 切换）、超宽 name（>12）、
    // 超宽 case id（>24）、SEM cases 空串（（空）三目）+ 多字节 note
    //（无宽度域——字节流原样）。
    let tsv = [
        "META\t1\t1\t1\t1\tdead\ttools/abi.toml\tsha256:x",
        "CONTRACT\tc1\t标题甲\tcrate-a\tsrc/a.rs\t1\tsuite-x\tg1,g2\tu1",
        "OP\tc1\t15\tABCDEFGHIJKLMNO\twire-a",
        "OP\tc1\t16\tPUT\twire-b",
        "OP\tc1\t170\tR\tw",
        "CASE\tc1\tid-over-24-chars-long!!\t16\tpos\tseq\tgrp\t入参\t期望",
        "SEM\tc1\tclause-x\tfacet-y\tfrozen\t\tval\t注",
    ]
    .join("\n");
    let (oracle, list_path) = run_oracle("dry", &tsv);
    let entries: Vec<String> = tsv.split('\n').map(|l| l.to_string()).collect();
    let mirror = t2_dry_echo(&entries, &list_path);
    let mirror_text = format!("{}\n", mirror.join("\n"));
    assert_eq!(oracle, mirror_text);
}

#[test]
fn parity_t2echo_sem_clause_cjk_pad() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 多字节 clause（$3" " 拼 4+1 字节 < 18 → awk 按字节补 13 空格——
    // 镜像 pad 同律；超宽 clause 原样）。
    let tsv = [
        "META\t1\t1\t1\t1\tdead\ttools/abi.toml\tsha256:x",
        "SEM\tc1\t条款中文\tfacet\tfrozen\tcs1\tvalue\t注记",
        "SEM\tc1\tvery-long-clause-name-over\tfacet\tfrozen\tcs2\tvalue\t注记",
    ]
    .join("\n");
    let (oracle, list_path) = run_oracle("dry", &tsv);
    let entries: Vec<String> = tsv.split('\n').map(|l| l.to_string()).collect();
    let mirror = t2_dry_echo(&entries, &list_path);
    let mirror_text = format!("{}\n", mirror.join("\n"));
    assert_eq!(oracle, mirror_text);
}

#[test]
fn parity_t2echo_real_load_matches_t2check() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // t2_load（镜像）= t2_check.py（oracle）同 TSV——装载组合面。
    let root = repo_root();
    let real = root.join("tools/bcts/frozen/bcts-t2@1.toml");
    let mirror = t2_load(real.to_str().unwrap()).unwrap();
    let oracle = real_tsv();
    let oracle_lines: Vec<&str> = oracle.split('\n').filter(|l| !l.is_empty()).collect();
    assert_eq!(mirror, oracle_lines);
}
