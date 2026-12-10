//! bctsrun 二十一刀·parity：步④标准流进程面对拍。oracle = bash 真跑
//! 现役 `tools/bcts-run.sh` :736-744 段体逐字（不提取、不改写——`$WORK` 与
//! `$SCRIPT_DIR/smoke.sh` 入参化，后者以 **stub** 顶替做零 QEMU 对拍），
//! 与 Rust 镜像 `smokeexec::launch_smoke` 对拍：
//! ① stdout 复跑行 + 成功行逐字全等（KERNEL 路径两侧同走 `berryos_kernel
//!    debug`——真源经 paths.sh，镜像经 `kernel_path` 同款 cargo 管道，值
//!    同源）② smoke.out 字节全等（stdout+stderr 合并序）③ 退码全等
//! ④ 失败拒面 stderr = FAIL 行 + `tail -40 smoke.out` 逐行全等。
//!
//! 另钉：stub 退 7 / 退 0 / 脚本缺席（bash 127）三形；env 注入两键在
//! stub 内可见（`SMOKE_KEEP_LOG=1` / `SMOKE_PHASES=all`——外层环境带相反
//! 值也被覆写）；`kernel_path` 与真源 `berryos_kernel debug` 路径串逐字
//! 相等（paths.sh 同源对拍）。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。
//!
//! **bash 3.2 吞名面**（oracle 文本纪律）：`Command::new("bash")` 走 PATH 解析，
//! 宿主 PATH 首位是 `/usr/bin:/bin` 时命中 macOS 系统 bash 3.2——裸 `$VAR` 紧邻
//! 多字节字符会吞名（shvarcheck 门所守形），所以 oracle 段体必须与真源同为
//! `${KERNEL}` 花括号形；`oracle_body_matches_true_source` 腿把 `ORACLE_BODY`
//! 逐行对真源钉死，转录漂移在源级即红，不靶宿主 bash 版本。

use bctsrun::smokeexec::{
    kernel_path, launch_smoke, tail_lines, smoke_fail_line, smoke_ok_line,
};
use std::path::{Path, PathBuf};
use std::process::Command;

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

mod common;

use common::claim_dir;

/// oracle：bcts-run.sh :736-744 段体逐字（KERNEL 行 + 复跑行 + 发射 +
/// 成功/失败分支）。`work`/`smoke_sh` 入参化。返回 (stdout, stderr, rc)。
///
/// 段体以 const 承载：`oracle_body_matches_true_source` 腿拿同一份文本逐行对
/// 真源钉板——首版 oracle 手抄成裸 `$KERNEL`（真源 :737 是 `${KERNEL}`），
/// `/bin/bash` 3.2 吞名面（裸变量紧邻多字节「象」→ 值被吞成 U+FFFD）只在 PATH
/// 首位非 homebrew bash 的宿主上红，且三条 parity 腿同时假红；转录漂移须在
/// 源级被咬住而非靶到宿主 bash 版本才暴露。
const ORACLE_BODY: &str = r#"KERNEL=$(berryos_kernel debug) || { echo "bcts: FAIL: 内核路径解析失败（paths.sh）" >&2; exit 1; }
echo "bcts: 复跑全相（SMOKE_KEEP_LOG=1 tools/smoke.sh，九跑——回放对象 ${KERNEL}）"
SMOKE_OUT="{work}/smoke.out"
if ! SMOKE_KEEP_LOG=1 SMOKE_PHASES=all bash "{smoke}" > "$SMOKE_OUT" 2>&1; then
  echo "bcts: FAIL: smoke 全相复跑非零退（smoke.out 尾 40 行：）" >&2
  tail -40 "$SMOKE_OUT" >&2
  exit 1
fi
echo "bcts: smoke 九跑全相绿（回放日志采集中）"
exit 0
"#;

fn oracle_smoke_arm(work: &str, smoke_sh: &str) -> (String, String, i32) {
    // 两段替换：先落 `{work}`/`{smoke}` 两处入参占位（const 内保持 bash 原形
    // 便于对真源逐行钉板），再拼 paths.sh 前置行——不混用 format! 占位。
    let body = ORACLE_BODY.replace("{work}", work).replace("{smoke}", smoke_sh);
    let script = format!("source \"{}/tools/paths.sh\"\n{}", repo_root().display(), body);
    let o = Command::new("bash")
        .arg("-c")
        .arg(&script)
        .current_dir(repo_root())
        .output()
        .expect("spawn bash oracle");
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code().unwrap_or(-1),
    )
}

/// 镜像侧同段粘合（CLI 收官刀接线前的库级拼装——文案取 smokeexec 常量）。
fn mirror_smoke_arm(repo: &Path, smoke_sh: &Path, work: &Path) -> (String, String, i32) {
    let mut stdout = String::new();
    let mut stderr = String::new();
    let kernel = match kernel_path(repo) {
        Some(k) => k,
        None => {
            stderr.push_str("bcts: FAIL: 内核路径解析失败（paths.sh）\n");
            return (stdout, stderr, 1);
        }
    };
    stdout.push_str(&format!(
        "bcts: 复跑全相（SMOKE_KEEP_LOG=1 tools/smoke.sh，九跑——回放对象 {kernel}）\n"
    ));
    let r = launch_smoke(smoke_sh, work).unwrap_or(bctsrun::smokeexec::SmokeLaunch {
        rc: 127,
        log: String::new(),
    });
    if !r.ok() {
        stderr.push_str(smoke_fail_line());
        stderr.push('\n');
        for l in tail_lines(&r.log, 40) {
            stderr.push_str(&l);
            stderr.push('\n');
        }
        return (stdout, stderr, 1);
    }
    stdout.push_str(smoke_ok_line());
    stdout.push('\n');
    (stdout, stderr, 0)
}

/// 双跑对拍（stub 内容入参）：stdout/stderr/rc/smoke.out 四面全等。
fn parity(stub_body: &str, tag: &str) {
    let root = repo_root();
    let work_b = claim_dir(&format!("smk-o-{tag}"));
    let work_r = claim_dir(&format!("smk-r-{tag}"));
    let stub_b = work_b.join("smoke.sh");
    let stub_r = work_r.join("smoke.sh");
    std::fs::write(&stub_b, stub_body).unwrap();
    std::fs::write(&stub_r, stub_body).unwrap();

    let (bout, berr, brc) = oracle_smoke_arm(work_b.to_str().unwrap(), stub_b.to_str().unwrap());
    let (rout, rerr, rrc) = mirror_smoke_arm(&root, &stub_r, &work_r);

    // 复跑行 KERNEL 路径 = 同源 cargo 管道，逐字全等。
    assert_eq!(rout, bout, "stdout 不等（{tag}）\nbash={bout:?}\nrust={rout:?}");
    assert_eq!(rerr, berr, "stderr 不等（{tag}）\nbash={berr:?}\nrust={rerr:?}");
    assert_eq!(rrc, brc, "rc 不等（{tag}）：bash={brc} rust={rrc}");
    let blog = std::fs::read(work_b.join("smoke.out")).unwrap_or_default();
    let rlog = std::fs::read(work_r.join("smoke.out")).unwrap_or_default();
    assert_eq!(rlog, blog, "smoke.out 字节不等（{tag}）");
    let _ = std::fs::remove_dir_all(&work_b);
    let _ = std::fs::remove_dir_all(&work_r);
}

#[test]
fn parity_smoke_pass() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    parity("#!/bin/bash\necho boot-1\necho boot-2\n", "pass");
}

#[test]
fn parity_smoke_fail_tail40() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    // 45 行 + stderr 行 + 退 7：尾 40 行律 + 合并序 + 拒面 stderr 全等。
    parity(
        "#!/bin/bash\nfor i in $(seq 1 45); do echo line-$i; done\necho boom >&2\nexit 7\n",
        "fail7",
    );
}

#[test]
fn parity_smoke_env_override() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    // 外层环境带相反值：stub 可见的必须是 1/all（bash 前置赋值覆写语义）。
    parity("#!/bin/bash\necho \"K=$SMOKE_KEEP_LOG P=$SMOKE_PHASES\"\n", "env");
}

#[test]
fn mirror_env_override_vs_outer() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let work = claim_dir("smk-env");
    let stub = work.join("smoke.sh");
    std::fs::write(&stub, "#!/bin/bash\necho \"K=$SMOKE_KEEP_LOG P=$SMOKE_PHASES\"\n").unwrap();
    // 外层污染：Command env 注入须覆写。
    std::env::set_var("SMOKE_KEEP_LOG", "0");
    std::env::set_var("SMOKE_PHASES", "boot");
    let r = launch_smoke(&stub, &work).unwrap();
    std::env::remove_var("SMOKE_KEEP_LOG");
    std::env::remove_var("SMOKE_PHASES");
    assert_eq!(r.log, "K=1 P=all\n");
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn mirror_script_absent_127() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let work = claim_dir("smk-127");
    let (out, err, rc) = mirror_smoke_arm(&repo_root(), &work.join("nope.sh"), &work);
    assert_eq!(rc, 1, "缺席脚本 → 拒面退 1");
    assert!(out.contains("复跑全相"), "{out}");
    assert!(err.starts_with(smoke_fail_line()), "{err}");
    assert!(err.contains("nope.sh: No such file"), "bash 127 文案须进尾段：{err}");
    let _ = std::fs::remove_dir_all(&work);
}

#[test]
fn kernel_path_matches_paths_sh() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let root = repo_root();
    let script = format!("source \"{}/tools/paths.sh\" && berryos_kernel debug", root.display());
    let o = Command::new("bash")
        .arg("-c")
        .arg(&script)
        .current_dir(&root)
        .output()
        .expect("spawn bash");
    assert!(o.status.success(), "paths.sh oracle 退非零：{}", String::from_utf8_lossy(&o.stderr));
    let bk = String::from_utf8_lossy(&o.stdout).trim_end().to_string();
    let rk = kernel_path(&root).expect("镜像 kernel_path 须 Some（仓内 cargo 可用）");
    assert_eq!(rk, bk, "kernel 路径与 paths.sh 不同源");
}

/// 钉板：`ORACLE_BODY` 前 9 行与真源 `tools/bcts-run.sh` :736-744 段体逐字全等
/// （真源每行剥去两格缩进后对比；`$WORK`/`$SCRIPT_DIR/smoke.sh` 两处入参化
/// 占位除外——这是 oracle 唯一允许的改写面；末行 `exit 0` 是 oracle 包装器的
/// 自身终止，非真源段体，不入对拍）。其余任何转录漂移即红。
/// 起因：首版 oracle 手抄成裸 `$KERNEL`（真源是 `${KERNEL}`），`/bin/bash`
/// 3.2 吞名面让三条 parity 腿在 PATH 首位非 homebrew bash 的宿主上同时假红。
#[test]
fn oracle_body_matches_true_source() {
    let root = repo_root();
    let src = std::fs::read_to_string(root.join("tools/bcts-run.sh")).expect("读真源 bcts-run.sh");
    let lines: Vec<&str> = src.lines().collect();
    // 真源段体锚：KERNEL= 行起（:736），到成功行止（:744）。
    let start = lines
        .iter()
        .position(|l| l.starts_with("  KERNEL=$(berryos_kernel debug) ||"))
        .expect("真源缺 KERNEL= 行锚");
    let end = start
        + lines[start..]
            .iter()
            .position(|l| l.contains("smoke 九跑全相绿（回放日志采集中）"))
            .expect("真源缺成功行锚")
        + 1;
    let truth: Vec<String> = lines[start..end]
        .iter()
        .map(|l| l.strip_prefix("  ").unwrap_or(l).to_string())
        .collect();
    // 入参化占位：真源 $WORK → {work}，$SCRIPT_DIR/smoke.sh → {smoke}。
    let truth: Vec<String> = truth
        .iter()
        .map(|l| {
            l.replace("$WORK/smoke.out", "{work}/smoke.out")
                .replace("$SCRIPT_DIR/smoke.sh", "{smoke}")
        })
        .collect();
    let truth = truth.join("\n");
    let oracle: Vec<&str> = ORACLE_BODY.trim_end().lines().collect();
    // 末行 `exit 0` 为 oracle 包装器终止，不入对拍。
    let oracle = oracle[..oracle.len() - 1].join("\n");
    assert_eq!(oracle, truth, "ORACLE_BODY 与真源段体漂移（逐行）\n--- oracle\n{oracle}\n--- 真源\n{truth}");
    // 裸 $KERNEL 紧邻多字节 = bash 3.2 吞名面（shvarcheck 同口径）：两侧都不得有。
    assert!(!oracle.contains("$KERNEL"), "oracle 出现裸 $KERNEL");
    assert!(!truth.contains("$KERNEL"), "真源出现裸 $KERNEL——shvarcheck 面退化");
}
