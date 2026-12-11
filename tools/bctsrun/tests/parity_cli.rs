//! bctsrun 十四刀·parity：CLI 决策面对拍。oracle = `tools/bcts-run.sh`
//! 真跑子进程——Rust 侧走 `CARGO_BIN_EXE_bctsrun` 注入的 bin 真跑
//! （`resolve_args → load_entries → dry_echo` 全链 + T2 分流），
//! stdout 逐行全等 + stderr 全等 + 退码全等。
//!
//! 面域：T1 dry 两态（live/frozen）+ T2 dry/run（含 reconcile 真跑）+
//! 拒面族（参数面 6 形）+ T2 缺省工件自动识别 + `--selftest` 换轨对拍
//! （十九刀：bin 真跑十八刀编排面 vs bash 真源 38 腿——stdout 39 行逐字
//! + stderr 空 + 退码 + 现场清理零残留）。标准流非 dry 臂（二十二刀换轨
//! → `pipeline::run_standard`）归 parity_pipeline（见文件尾注记）。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。

use std::path::PathBuf;
use std::os::unix::process::ExitStatusExt;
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

/// 三方对拍基座：bash 真跑——(rc, stdout, stderr)。
fn run_bash(args: &[&str], frozen_env: Option<&str>) -> (i32, String, String) {
    let root = repo_root();
    let mut cmd = Command::new(root.join("tools/bcts-run.sh").as_os_str());
    cmd.args(args).current_dir(&root).env_remove("BCTS_FROZEN");
    if let Some(f) = frozen_env {
        cmd.env("BCTS_FROZEN", f);
    }
    let o = cmd.output().expect("spawn bcts-run.sh");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// Rust 侧：cargo test 注入的 bin 真跑（同 argv + BCTS_FROZEN 注入）。
fn run_rust(args: &[&str], frozen_env: Option<&str>) -> (i32, String, String) {
    let root = repo_root();
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_bctsrun"));
    let mut cmd = Command::new(bin.as_os_str());
    cmd.args(args).current_dir(&root).env_remove("BCTS_FROZEN");
    if let Some(f) = frozen_env {
        cmd.env("BCTS_FROZEN", f);
    }
    let o = cmd.output().expect("spawn bctsrun");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// 把输出里的绝对路径词元统一成 canonicalize 之后的写法。被测 bin 与 bash oracle
/// 各按自己的办法找仓根——克隆落在符号链接路径下（macOS 的 /tmp 即是）时一个吐
/// 别名、一个吐真实路径，词面上就「不等」。两边都先归一，再剥仓根段。
fn canon_paths(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'/' {
            let mut j = i + 1;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b"._/@+~-".contains(&b[j])) {
                j += 1;
            }
            let tok = &s[i..j];
            match std::fs::canonicalize(tok) {
                Ok(c) => out.push_str(&c.to_string_lossy()),
                Err(_) => out.push_str(tok),
            }
            i = j;
        } else {
            let ch = s[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// 剥仓根段（canonicalize 前缀浮动——对拍只比词面尾部）。
fn strip_repo(s: &str, repo: &str) -> String {
    s.replace(&format!("{repo}/"), "")
}

fn assert_parity(label: &str, args: &[&str], frozen_env: Option<&str>) {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let repo = repo_root().to_string_lossy().into_owned();
    let (brc, bout, berr) = run_bash(args, frozen_env);
    let (rrc, rout, rerr) = run_rust(args, frozen_env);
    assert_eq!(brc, rrc, "{label}：退码不等\nbash={brc} rust={rrc}");
    assert_eq!(
        strip_repo(&canon_paths(&bout), &repo),
        strip_repo(&canon_paths(&rout), &repo),
        "{label}：stdout 不等\nbash 专属段：{:?}\nrust 专属段：{:?}",
        strip_repo(&canon_paths(&bout), &repo),
        strip_repo(&canon_paths(&rout), &repo)
    );
    // 二十二刀起 dry/T2/selftest 臂均零让位——stderr 直接全等（让位行
    // 若再现即红：二十五刀起 `--image` 非 dry 臂亦已换轨，三让位臂清零）。
    assert_eq!(
        strip_repo(&canon_paths(&berr), &repo),
        strip_repo(&canon_paths(&rerr), &repo),
        "{label}：stderr 不等"
    );
}

fn latest_frozen(prefix: &str) -> String {
    let home = repo_root().join("tools/bcts/frozen");
    let mut best: Option<(i64, String)> = None;
    for ent in std::fs::read_dir(&home).unwrap().flatten() {
        let name = ent.file_name().into_string().unwrap();
        if !(name.starts_with(prefix) && name.ends_with(".toml")) {
            continue;
        }
        let pr: i64 = name[prefix.len()..name.len() - 5].parse().unwrap_or(0);
        if best.as_ref().map(|(bp, _)| pr >= *bp).unwrap_or(true) {
            best = Some((pr, ent.path().to_string_lossy().into_owned()));
        }
    }
    best.map(|(_, p)| p).unwrap()
}

#[test]
fn parity_cli_t1_live_dry() {
    assert_parity("T1 live dry", &["--dry"], None);
}

#[test]
fn parity_cli_t1_frozen_dry() {
    let f = latest_frozen("bcts@");
    assert_parity("T1 frozen dry", &["--dry"], Some(&f));
}

#[test]
fn parity_cli_t1_frozen_old_artifact_dry() {
    // 旧件（bcts@0）也过 dry——多件并存面。
    let f = repo_root()
        .join("tools/bcts/frozen/bcts@0.toml")
        .to_string_lossy()
        .into_owned();
    assert_parity("T1 frozen 旧件 dry", &["--dry"], Some(&f));
}

#[test]
fn parity_cli_t2_dry() {
    assert_parity("T2 dry", &["--tier", "2", "--dry"], None);
}

#[test]
fn parity_cli_t2_run() {
    // reconcile 真跑（op 全集对账）+ PASS 行 + 退码 0。
    assert_parity("T2 run", &["--tier", "2"], None);
}

#[test]
fn parity_cli_t2_explicit_artifact_run() {
    let f = latest_frozen("bcts-t2@");
    assert_parity("T2 显式工件 run", &["--tier", "2"], Some(&f));
}

#[test]
fn parity_cli_reject_family() {
    // 参数面拒族 6 形：stdout 空、stderr 文案逐字、退码 2。
    assert_parity("--image 缺值拒", &["--image"], None);
    assert_parity("--tier 值域外拒", &["--tier", "9"], None);
    assert_parity("未知旗标拒", &["--bogus"], None);
    assert_parity("--image × --tier 2 冲突拒", &["--image", "x.img", "--tier", "2", "--dry"], None);
    assert_parity("--manifest-name 缺值拒", &["--manifest-name"], None);
    assert_parity("--manifest-name 跨目录名拒", &["--manifest-name", "a/b.txt", "--dry"], None);
}

#[test]
fn parity_cli_t2_default_artifact_resolution() {
    // bash 无 BCTS_FROZEN（自动取最新 t2 件）vs rust 显式指最新件——同形。
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let f = latest_frozen("bcts-t2@");
    let (brc, bout, berr) = run_bash(&["--tier", "2", "--dry"], None);
    let (rrc, rout, rerr) = run_rust(&["--tier", "2", "--dry"], Some(&f));
    assert_eq!(brc, rrc);
    assert_eq!(bout, rout, "T2 缺省解析：stdout 不等");
    assert_eq!(berr, rerr, "T2 缺省解析：stderr 不等");
}

#[test]
fn parity_cli_selftest_arm_bin_vs_bash() {
    // 十九刀换轨：bin --selftest = 十八刀编排面真跑（不再让位）。对拍 =
    // bash 真源全程：stdout 39 行逐字（38 绿腿 + 收口）+ stderr 空 + 退码 0。
    // bin 跑在专用 TMPDIR（env 注入）：①bin 自身 WORK + 四合成现场目录须零
    // 残留（trap 镜像 + pid 名下收口清理）；②真源侧嵌套 `--image … --dry | grep -q`
    // 腿的 SIGPIPE-trap 泄漏（`berryos-bcts-work.XXXXXX` 每跑 3 件——grep -q 命中
    // 即退、嵌套脚本 echo 撞 EPIPE、bash 在 EXIT trap 中途被 re-raise 的 SIGPIPE
    // 杀死、rm -rf 未达）已清偿：三腿改 `--dry; grep -q … "$WORK/st.out"` 全量
    // 落盘再判（真源 bcts-run.sh 与 runner.rs 同刀）——TMPDIR 现须**全空**。
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let (brc, bout, berr) = run_bash(&["--selftest"], None);
    assert_eq!(brc, 0, "oracle 自身须绿：{berr}");
    assert!(berr.is_empty(), "oracle stderr 须空：{berr}");
    assert_eq!(bout.lines().count(), 39, "oracle = 38 腿绿行 + 1 收口行");

    let sandbox = std::env::temp_dir().join(format!("bctsrun-cli-selftest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&sandbox);
    std::fs::create_dir_all(&sandbox).unwrap();
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_bctsrun"));
    let o = Command::new(bin.as_os_str())
        .arg("--selftest")
        .current_dir(repo_root())
        .env("TMPDIR", &sandbox)
        .env_remove("BCTS_FROZEN")
        .output()
        .expect("spawn bctsrun --selftest");
    let rout = String::from_utf8_lossy(&o.stdout).into_owned();
    let rerr = String::from_utf8_lossy(&o.stderr).into_owned();
    let rrc = o.status.code().unwrap_or(-1);
    let residue: Vec<String> = std::fs::read_dir(&sandbox)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    let _ = std::fs::remove_dir_all(&sandbox);
    assert_eq!(rrc, brc, "退码不等：bash={brc} rust={rrc}");
    assert_eq!(rout, bout, "stdout 不等（行序/行文）\nbash={bout:?}\nrust={rout:?}");
    assert!(rerr.is_empty(), "rust stderr 须空（让位行已随换轨消失）：{rerr:?}");
    assert!(
        !rerr.contains("让位"),
        "让位行不得再现（--selftest 已换轨）：{rerr:?}"
    );
    // bin 现场零残留：TMPDIR 全空（真源侧嵌套腿泄漏 `berryos-bcts-work.XXXXXX`
    // 已随三腿改全量落盘清偿——任何件 = 清理失职或泄漏复发）。
    assert!(
        residue.is_empty(),
        "bin 合成现场残留（trap 镜像失职或嵌套腿 SIGPIPE 泄漏复发）：{residue:?}"
    );
}

// 二十二刀注记：标准流非 dry 臂（bin → pipeline::run_standard）**不在
// parity_cli 对拍**——真仓非 dry = 真 smoke.sh 九跑 QEMU（~10min，terminal
// 帽红；base svc_registry 债清后门禁全过即触）。粘合面对拍归
// parity_pipeline（stub smoke.sh 零 QEMU + oracle 段体逐字）；bin 侧
// 粘合 = main.rs 十余行直调 run_standard，编译 + --dry 全链对拍覆盖其
// 前置段。让位臂已清零（二十五刀 `--image` 非 dry 臂换轨 `pipeline::
// run_image`，粘合面对拍归 parity_imgcli——同本件口径：lib 面段体逐字 +
// bin 侧直调）。

/// W1-Q505：`BCTS_IMG_DEADLINE` 坏值 loud 拒——**镜像侧单面钉板**（真源对
/// 坏值 = holder 算术错静默早退 + `[: v: integer expression expected]` 每轮
/// stderr、`&&` 短路永不拒 = 无帽死循环，不可对拍；bash 3.2 / 5 实证见
/// `imglaunch::parse_img_deadline` 文档）。拒点在 `image_arm` 入口——早于
/// 步③门禁 / env_guard / QEMU 发射，故 bin 真跑零 QEMU、确定性：stderr 恰
/// 一行（单源常量）+ 退 1 + `WORK` 已清（trap EXIT 镜像）+ 零 fifo / 零
/// 门禁日志残留。旧形（`unwrap_or(360)` 静默回落）在本腿 = 走到 env_guard
/// 拒（PATH 无 QEMU）→ stderr 为「找不到 qemu-system-aarch64」而非本行 →
/// 红。
#[test]
fn bin_image_arm_rejects_bad_img_deadline_loud() {
    use bctsrun::imglaunch::IMG_DEADLINE_BAD_LINE;
    let sandbox = common::claim_dir("bctsrun-cli-baddeadline");
    // `--image` 在席守卫（args 段）先于 image_arm → 现场造在席镜像件于独立
    // 目录（内容无关：拒点早于 vars.fd / QEMU 消费），sandbox 只作 TMPDIR
    // 供残留断言全空。
    let hold = common::claim_dir("bctsrun-cli-baddeadline-img");
    let img = hold.join("x.img");
    std::fs::write(&img, b"not-a-real-image").unwrap();
    // 同目录 manifest.txt 在席（步② img_pr_check 装载守卫先于 image_arm）：
    // mkimage v1 形 `item … platform_revision=<10 位>`，声称位 = 回放清单 pr
    // （live 清单 pr = tools/abi.toml [platform].level，自适应读防 level 递增漂移）。
    let level = std::fs::read_to_string(repo_root().join("tools/abi.toml"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("level = ").map(|v| v.split_whitespace().next().unwrap_or("1").to_string()))
        .expect("abi.toml level");
    std::fs::write(
        hold.join("manifest.txt"),
        format!("item path=/EFI/BOOT/BOOTAA64.EFI   sha256=8387 platform_revision={level:0>10}\n"),
    )
    .unwrap();
    // 坏值族逐形真跑（每形独立子进程；首尾空白形经 env 直传不丢）。
    for bad in ["abc", "1.5", "0x10", "360abc", "-5", "18446744073709551616", " +7x"] {
        let o = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_bctsrun")).as_os_str())
            .args(["--image", img.to_string_lossy().as_ref()])
            .current_dir(repo_root())
            .env("TMPDIR", &sandbox)
            .env("BCTS_IMG_DEADLINE", bad)
            .env_remove("BCTS_FROZEN")
            .output()
            .expect("spawn bctsrun --image");
        let err = String::from_utf8_lossy(&o.stderr).into_owned();
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(o.status.code(), Some(1), "bad={bad:?} stderr={err:?}");
        assert_eq!(err, format!("{IMG_DEADLINE_BAD_LINE}\n"), "bad={bad:?} stderr 须恰一行单源文案");
        assert!(out.is_empty(), "bad={bad:?} 早拒前不得有 stdout：{out:?}");
    }
    // 合法形对照：` 7 `（bash `[ -gt ]` 接受面）不落本拒——越过 image_arm 入口
    // 进 `run_image` 步③ host 门禁（PATH 空 → 门禁拒退 1，零 QEMU 零 fifo），
    // 证解析面接受梯与拒面分界（非「任何 env 值皆拒」）。门禁拒文案本身归
    // parity_gates 钉，本腿只钉「已越过 deadline 拒点」。
    let o = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_bctsrun")).as_os_str())
        .args(["--image", img.to_string_lossy().as_ref()])
        .current_dir(repo_root())
        .env("TMPDIR", &sandbox)
        .env("BCTS_IMG_DEADLINE", " 7 ")
        .env("PATH", "")
        .env_remove("BCTS_FROZEN")
        .output()
        .expect("spawn bctsrun --image");
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(o.status.code(), Some(1));
    assert!(!err.contains(IMG_DEADLINE_BAD_LINE), "合法形不得落坏值拒：{err:?}");
    assert!(err.contains("bcts: FAIL: host 门禁 ["), "合法形须越过 deadline 拒点进步③门禁：{err:?}");
    // 现场零残留：WORK 早退前已清（trap 镜像）；无 fifo / 无门禁日志。
    let residue: Vec<String> = std::fs::read_dir(&sandbox)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    assert!(residue.is_empty(), "坏值早拒后现场残留（WORK 未清）：{residue:?}");
    let _ = std::fs::remove_dir_all(&sandbox);
    let _ = std::fs::remove_dir_all(&hold);
}

/// 镜像腿非 dry 的 stdout 头（2026-12-03 真靴实抓补）：真源步② `img_pr_check` 由
/// python 直出「bcts: 版本声称位对账 ok：…」——在 `--dry` 块之前打出，非 dry 也在
/// stdout 首行。bin 原先只在 `--dry` 回显里带装载期 `pre_stdout`，非 dry 镜像腿把
/// 这一行丢了（换轨背书对拍过 `--image --dry`，非 dry 只背书了 PATH 无 `just` 的
/// 标准流）。两侧各真跑 `--image <img>`，PATH 上不给 `just`：步③ host 门禁拒退 1
/// ——零 QEMU、确定性（两侧都到不了镜像腿）；stdout 恰两行且逐字同。
#[test]
fn parity_cli_image_arm_stdout_head_version_ok_line() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let root = repo_root();
    let repo = root.to_string_lossy().into_owned();
    let sandbox = common::claim_dir("bctsrun-cli-imghead");
    let imgdir = common::claim_dir("bctsrun-cli-imghead-img");
    let img = imgdir.join("x.img");
    std::fs::write(&img, b"not-a-real-image").unwrap();
    // 同目录 manifest.txt 在席（步②装载守卫）；声称位 = 活树 abi level。
    let level = std::fs::read_to_string(root.join("tools/abi.toml"))
        .unwrap()
        .lines()
        .find_map(|l| l.strip_prefix("level = ").map(|v| v.split_whitespace().next().unwrap_or("1").to_string()))
        .expect("abi.toml level");
    std::fs::write(
        imgdir.join("manifest.txt"),
        format!("item path=/EFI/BOOT/BOOTAA64.EFI   sha256=8387 platform_revision={level:0>10}\n"),
    )
    .unwrap();
    // PATH = 只放 python3 软链的目录 + 系统目录：真源步② 要 python3，两侧步③都找不到
    // `just`（门禁拒）。python3 取测试进程 PATH 上的那一个（须 ≥3.11，tomllib）。
    let pypath = Command::new("python3")
        .args(["-c", "import sys; print(sys.executable)"])
        .output()
        .expect("spawn python3");
    assert!(pypath.status.success(), "python3 不可用：{}", String::from_utf8_lossy(&pypath.stderr));
    let python = String::from_utf8_lossy(&pypath.stdout).trim().to_string();
    let pbindir = sandbox.join("bin");
    std::fs::create_dir_all(&pbindir).unwrap();
    std::os::unix::fs::symlink(&python, pbindir.join("python3")).unwrap();
    let path = format!("{}:/usr/bin:/bin", pbindir.display());

    let run = |prog: &std::ffi::OsStr| -> (i32, String, String) {
        let o = Command::new(prog)
            .args(["--image", img.to_string_lossy().as_ref()])
            .current_dir(&root)
            .env("PATH", &path)
            .env("TMPDIR", &sandbox)
            .env_remove("BCTS_FROZEN")
            .output()
            .expect("spawn --image arm");
        (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).into_owned(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    let (brc, bout, berr) = run(root.join("tools/bcts-run.sh").as_os_str());
    let (rrc, rout, rerr) = run(PathBuf::from(env!("CARGO_BIN_EXE_bctsrun")).as_os_str());

    let want_out = format!(
        "bcts: 版本声称位对账 ok：manifest platform_revision={level} == tools/abi.toml [platform].level（活树现值，mkimage 取值同源）\n\
         bcts: host 门禁 [abi-check]：just abi-check\n"
    );
    assert_eq!(brc, 1, "真源 rc：{berr}");
    assert_eq!(rrc, 1, "bin rc：{rerr}");
    assert_eq!(bout, want_out, "真源 stdout");
    assert_eq!(rout, want_out, "bin stdout（首行须是版本声称位对账 ok）");
    assert_eq!(strip_repo(&berr, &repo), strip_repo(&rerr, &repo), "stderr 不等\nbash: {berr:?}\nrust: {rerr:?}");
    assert!(berr.starts_with("bcts: FAIL: host 门禁 [abi-check] 拒（just abi-check）"), "{berr:?}");
    // 现场零残留（真源 trap EXIT 清 WORK；bin 出口前 remove_dir_all）。
    let residue: Vec<String> = std::fs::read_dir(&sandbox)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    assert!(residue == vec!["bin"], "门禁拒后现场残留：{residue:?}");
    let _ = std::fs::remove_dir_all(&sandbox);
    let _ = std::fs::remove_dir_all(&imgdir);
}

/// 产链换轨随刀（2026-11-25）：bin SIGTERM/SIGINT 清场——真源 :226
/// `trap 'img_stop; rm -rf "$WORK"' EXIT` 在信号到达时触发。
///
/// 真源终止形（2026-11-25 二次取证修正，bash 3.2 / 5.3 双壳逐形实跑）：
/// 仅 `EXIT` trap 的 bash 吃 SIGTERM → trap **跑**（WORK 清、TMPDIR 0 件），
/// 进程以**信号态**终止（`WIFSIGNALED`；shell 层 `wait` 报 143 = bash 的
/// `128+N` 报告律，不是子进程 exit code）。首版头注「真源退 143」即此
/// 测量假象。bin handler `_exit(128 + sig)` = 真码 143——shell 层两面同值。
///
/// 钉板形：`--selftest` 臂（38 腿编排 ~2s，确定性长跑窗口）专用 TMPDIR 起
/// bin → **等到 `WORK` 目录出现**（= `sigclean::register` 已过，确定性同步，
/// 消除 exec→register ~3-5ms 窗口）→ 发信号 → 等退出 → 断 ①退码 128+sig
/// ②TMPDIR 内本进程名下现场族零残留。
///
/// 竞态根因（reviewer ⑱「sig=15 退码 None≠143 间歇」，1/24 并发复现）：
/// 首版固定 sleep 300ms 后发信号，看似远大于窗口——但 cargo test 默认
/// 并发 + 全链 test-host 负载下，子进程被调度到首条指令前的 **Popen→kill
/// 之间的排队延迟不等于子进程已运行 300ms**；实测负载下 kill 常落在
/// 子进程 exec 前（code None = 缺省处置信号终止）。该形下 WORK 尚未建，
/// 真源同窗（trap :226 前）同形 = 信号终止 + 零残留——**生产行为两面同形**，
/// 红的是断言把「信号先于 register 到达」当失败。修 = 以 WORK 目录出现
/// 为发信号判据（同步到 register 之后），不再依赖壁钟。
///
/// 第二竞态（2026-11-25 三次取证，负载探针 8/500 + 12 进程压测 4/48 + bin 直测
/// 800 跑 12 红复现）：「WORK 出现」只保证 mktemp 建点已过，**不保证 ① `register`
/// 的 `sigaction` 已生效、② 进程仍在编排段**。重负载下两形都被咬出：
/// - ①退出码竞争（sigclean 三版 = handler `write(pipe)` 后返回，清场在线程）：
///   主线程继续编排，与清场线程 `_exit(128+sig)` 赛跑——先到 `exit(0)`（收口
///   自清）/ 编排撞上被删现场退 1 / 信号落 zombie 自然退。**零残留不变**；
/// - ②mktemp 建点 → sigaction 之间几条指令被调度拉长 → kill 落入 → handler
///   未注册按缺省重发终止（`signal()==sig`，WORK 残留）——真源 trap :226 前被杀
///   同形。
/// 两形都不是 handler 坏（handler 坏 = 不清场残留）。修 = 识别后**重试**（上限
/// 8 次，全部落此类即 loud 红，不静默绿）；handler 坏形靠频次与残留位区分
/// （见 `signal_attempt` 注）；其余形照旧红。
///
/// 三版根治（前两版 crash report 逐帧坐实）：一版 handler 内 `fdopendir` →
/// macOS malloc zone 递归锁 → SIGKILL；二版 handler 内 `fork` →
/// `libSystem_atfork_prepare → _malloc_fork_prepare` 同锁递归 → SIGTRAP/SIGKILL
/// ——`fork` 在 macOS 上**不是 async-signal-safe**。三版 handler 只 `write`，
/// 12 进程压测 48/48 零红、零新 crash report。
///
/// 突变红：main.rs 删 `sigclean::register` → 退码断言红（信号态）；handler
/// 跳过清场 → 残留断言红。
#[test]
fn bin_sigterm_and_sigint_clean_work_dir() {
    for (sig, expect_rc) in [(15 /*TERM*/, 143), (2 /*INT*/, 130)] {
        let mut attempts: Vec<String> = Vec::new();
        let mut verified = false;
        for attempt in 0..8 {
            match signal_attempt(sig, expect_rc, attempt) {
                SignalOutcome::Clean => {
                    verified = true;
                    break;
                }
                SignalOutcome::ExitedBeforeSignal(info) => attempts.push(info),
            }
        }
        assert!(
            verified,
            "sig={sig} 8 次尝试均落「进程先于信号自然退出」形，未测到 handler：{attempts:?}"
        );
    }
}

/// 单次「起 bin → 等 WORK → 发信号 → 等退出」的结果。
enum SignalOutcome {
    /// handler 路径实证：退码 128+sig 且现场族零残留。
    Clean,
    /// 进程在信号送达前自然 `exit(0)`（信号落 zombie 丢弃）——未测到 handler，
    /// 携带现场供断言消息。其余一切形（信号态 / 非零非 128+sig / 残留）直接 panic。
    ExitedBeforeSignal(String),
}

fn signal_attempt(sig: i32, expect_rc: i32, attempt: usize) -> SignalOutcome {
    let sandbox = common::claim_dir(&format!("bctsrun-cli-sig{sig}-{attempt}"));
    let mut child = Command::new(PathBuf::from(env!("CARGO_BIN_EXE_bctsrun")).as_os_str())
        .arg("--selftest")
        .current_dir(repo_root())
        .env("TMPDIR", &sandbox)
        .env_remove("BCTS_FROZEN")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("spawn bctsrun --selftest");
    // 确定性同步：等到 WORK 目录出现（`mktemp_work` 建点紧邻
    // `sigclean::register`，真源 :225-226 同序）再发信号——消除
    // 「信号先于 register 到达」的缺省处置窗口（生产行为两面同形，
    // 但该形退码 = 信号终止，非本腿要钉的 handler 清场面）。
    wait_for_work_dir(&sandbox, &mut child);
    let seen: Vec<String> = std::fs::read_dir(&sandbox)
        .map(|rd| rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect())
        .unwrap_or_default();
    let rc = unsafe {
        #[link(name = "c")]
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        kill(child.id() as i32, sig)
    };
    assert_eq!(rc, 0, "kill({sig}) 失败：{}", std::io::Error::last_os_error());
    let status = child.wait().expect("wait bctsrun");
    // 本进程名下现场族残留（handler 清场：WORK + selftest 合成现场族）。
    let left: Vec<String> = std::fs::read_dir(&sandbox)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("berryos-bcts-"))
                .collect()
        })
        .unwrap_or_default();
    let _ = std::fs::remove_dir_all(&sandbox);
    let retry = (left.is_empty() && status.code() != Some(expect_rc)) || status.signal() == Some(sig);
    if retry {
        // 未测到 handler 的合法形（真源同窗同形 / 本版退出码竞争），重试：
        // ① 零残留 + 非预期退码 = **退出码竞争**（sigclean 头注）：handler
        //   `write(pipe)` 后返回，主线程继续编排，与清场线程 `_exit(128+sig)`
        //   赛跑——主线程先到 `exit(0)`（收口自清）；或编排撞上被清场线程删掉
        //   的现场 → selftest 报红腿退 1；或信号落 zombie（进程先于送达自然
        //   退）。**零残留是硬判据**——清场确定、退码不定是本版设计权衡；
        // ② signal==sig = 信号先于 `register` 的 `sigaction` 生效到达（mktemp
        //   建点 → WORK 可见 → 本腿 kill，但 bin 尚未跑到 sigaction；空载微秒
        //   级、重负载下被调度拉长）→ handler 未注册按缺省重发终止，WORK 残留
        //   ——真源 trap :226 前被杀同形，两面同残留（非 handler 失职）。
        // handler 坏形区分：删 register → 每次都落 ② → 8/8 → 红；handler 不清
        // 场 → 退码对但 left 非空 → 不入 Clean 不入 Retry → 残留断言红。
        return SignalOutcome::ExitedBeforeSignal(format!(
            "status={status:?} kill 时现场={seen:?} left={left:?}"
        ));
    }
    // 退码 = 128+sig（真源 bash EXIT trap 后同码）。
    assert_eq!(
        status.code(),
        Some(expect_rc),
        "sig={sig} 退码不等 status={status:?} kill 时现场={seen:?}"
    );
    assert!(
        left.is_empty(),
        "sig={sig} 信号中途到达现场族未清（trap 镜像失职）：{left:?}"
    );
    SignalOutcome::Clean
}

/// 等到 `sandbox` 内出现本腿子进程建的 `WORK` 目录（`berryos-bcts-work-*`，
/// `runner::mktemp_work` 命名律）——= `sigclean::register` 已过的确定性判据
/// （`main.rs` 里 `mktemp_work` 与 `register` 相邻无其他 IO）。子进程先退
/// （异常形）或 10s 超时即返回——由调用方的 `wait` + 断言 loud 红，不在
/// 这里 panic 抢断言现场。
fn wait_for_work_dir(sandbox: &std::path::Path, child: &mut std::process::Child) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if let Ok(rd) = std::fs::read_dir(sandbox) {
            let hit = rd.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                n.starts_with("berryos-bcts-work-") && e.path().is_dir()
            });
            if hit {
                return;
            }
        }
        // 子进程已退 = 不再等（调用方 wait 立即返回并按退码断言）。
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        if std::time::Instant::now() > deadline {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
