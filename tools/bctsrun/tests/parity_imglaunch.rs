//! bctsrun 二十三刀·parity：镜像腿启动面纯词面 oracle 对拍。oracle = bash
//! 真跑——`bcts-run.sh` :668-672 环境探测三行 + :680-685 `img_fail` 函数体
//! + :686 启动回显行 + :690-694 QEMU 启动行（stub QEMU 替身落 argv）逐字
//! 提取驱动；QEMU/mkfifo/vars.fd 生成面不在此刀（替身接管）。
//!
//! 对拍面：
//! - 环境探测：QEMU 缺 / FW 缺 / 双缺三态 stderr + 退码；
//! - 启动 argv：真源反斜杠续行展开序 vs `qemu_argv`（stub 以 `printf '%s\n'`
//!   逐参落盘）；
//! - holder 寿命：`sleep` 替身落 `$1` vs `holder_seconds`；
//! - 回显行逐字；
//! - `img_fail` 三段 stderr（FAIL 行 + 分隔行 + `tail -40` 日志体）。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。段体单源 = 文件定位锚提取，锚
//! 漂移即测试红（八/九/十刀先例：`sed` 语义从真文件取段，防双写）。

mod common;
use bctsrun::imglaunch::{
    banner_shape_fail_line, deadline_fail_line, env_guard, holder_seconds, img_fail_lines, launch_line, nogit_fail_line,
    qemu_argv, qemu_exited_fail_line, DEFAULT_FW_CODE, DEFAULT_IMG_DEADLINE, DEFAULT_QEMU_BIN,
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

fn src_lines() -> Vec<String> {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    src.lines().map(|l| l.to_string()).collect()
}

/// 真源 :668-672 环境探测三行（QEMU_BIN 赋值 + command -v 拒 + FW_CODE 赋值
/// + -f 拒）。`command -v` 对 PATH 的探测在 bash 内真跑——stub 目录前置控制。
fn oracle_env_lines() -> Vec<String> {
    let lines = src_lines();
    let qb = lines.iter().position(|l| l.trim_start().starts_with("QEMU_BIN=${QEMU:-")).expect("缺 QEMU_BIN 行");
    let fw = lines.iter().position(|l| l.trim_start().starts_with("[ -f \"$FW_CODE\" ]")).expect("缺 FW_CODE 守卫行");
    assert!(qb < fw, "环境探测行序漂移");
    lines[qb..=fw].iter().map(|l| l.trim_start().to_string()).collect()
}

/// 真源 :680-685 `img_fail` 函数体（含 `img_stop` 调用行——替身 no-op）。
fn oracle_img_fail_fn() -> String {
    let lines = src_lines();
    let s = lines.iter().position(|l| l.trim() == "img_fail() {").expect("缺 img_fail 定义");
    let e = s + lines[s..].iter().position(|l| l == "  }").expect("img_fail 未闭合") + 1;
    lines[s..e].join("\n")
}

/// 真源 :686 回显行 + :690-694 QEMU 启动行（连续 10 行区间整取）。
fn oracle_launch_block() -> String {
    let lines = src_lines();
    let s = lines
        .iter()
        .position(|l| l.trim().starts_with("echo \"bcts: 镜像腿 QEMU 启动（"))
        .expect("缺启动回显行");
    let q = s + lines[s..].iter().position(|l| l.contains("\"$QEMU_BIN\" -machine virt")).expect("缺 QEMU 启动行");
    let e = q + lines[q..].iter().position(|l| l.trim().ends_with("> \"$IMG_LOG\" 2>&1 &")).expect("启动行未闭合") + 1;
    lines[s..e].join("\n")
}

fn run_bash(script: &str, env: &[(&str, &str)]) -> (String, String, Option<i32>) {
    let mut c = Command::new("bash");
    c.arg("-c").arg(script);
    for (k, v) in env {
        c.env(k, v);
    }
    let o = c.output().expect("spawn bash");
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
    )
}

/// 环境探测 oracle 用：stub 目录须含可执行 `qemu-system-aarch64`（`command -v`
/// 只探在席不执行——空脚本即可；argv 面用 shell 函数替身，不走此目录）。
fn make_stubs(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let f = dir.join("qemu-system-aarch64");
    std::fs::write(&f, "#!/bin/bash\nexit 0\n").unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&f).status();
}

#[test]
fn extracted_segments_have_expected_shape() {
    let env = oracle_env_lines();
    assert!(env.iter().any(|l| l.contains("command -v \"$QEMU_BIN\"")));
    assert!(env.iter().any(|l| l.contains("bcts: FAIL: 找不到 $QEMU_BIN")));
    assert!(env.iter().any(|l| l.contains("AAVMF CODE 固件不存在：${FW_CODE}")));
    assert_eq!(env.len(), 4, "环境探测段 = QEMU_BIN 赋值 + 守卫 + FW 赋值 + 守卫四行");
    let f = oracle_img_fail_fn();
    assert!(f.contains("tail -40 \"$IMG_LOG\" >&2") && f.contains("---- 镜像腿串口日志尾部（${IMG_LOG}）----"));
    let b = oracle_launch_block();
    assert!(b.contains("-pflash \"$FW_CODE\" -pflash \"$WORK/img-vars.fd\""));
    assert!(b.contains("-device qemu-xhci -device usb-storage,drive=bb"));
    assert!(b.contains("boot 相等待帽 ${IMG_DEADLINE}s"));
}

#[test]
fn env_guard_three_states_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = common::claim_dir("imglaunch-env");
    let stub_bin = dir.join("stub-bin");
    make_stubs(&stub_bin);
    let empty_bin = dir.join("empty-bin");
    std::fs::create_dir_all(&empty_bin).unwrap();
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let env_lines = oracle_env_lines().join("\n");
    // 三态：QEMU 缺（空 PATH）/ QEMU 在 FW 缺 / QEMU 在 FW 在。`command -v`
    // 对 PATH 真探——stub 目录前置即可见。
    let stub_path = format!("{}:/usr/bin:/bin", stub_bin.display());
    let empty_path = format!("{}:/usr/bin:/bin", empty_bin.display());
    let cases: [(&str, &str, bool, &str, bool); 3] = [
        ("qemu-missing", empty_path.as_str(), false, "/nonexistent/fw.fd", false),
        ("fw-missing", stub_path.as_str(), true, "/nonexistent/fw.fd", false),
        ("both-ok", stub_path.as_str(), true, &fw.to_string_lossy(), true),
    ];
    for (tag, path, q_in, fw_path, fw_ok) in cases {
        let script = format!(
            "set -u\nPATH=\"{path}\"\nQEMU={}\n{env_lines}\necho ENV_OK\nexit 0\n",
            DEFAULT_QEMU_BIN
        );
        let (out, err, rc) = run_bash(&script, &[("FW_OVERRIDE", "x"), ("AAVMF_CODE", fw_path)]);
        // 真源 FW 读 ${AAVMF_CODE:-缺省}，QEMU 读 ${QEMU:-缺省}。
        let expect = env_guard(q_in, DEFAULT_QEMU_BIN, fw_path, fw_ok);
        match &expect {
            Ok(()) => {
                assert_eq!(rc, Some(0), "[{tag}] rc");
                assert_eq!(out, "ENV_OK\n", "[{tag}] stdout");
                assert_eq!(err, "", "[{tag}] stderr");
            }
            Err(e) => {
                assert_eq!(rc, Some(1), "[{tag}] rc: {err}");
                assert_eq!(out, "", "[{tag}] stdout");
                assert_eq!(err, format!("{e}\n"), "[{tag}] stderr 文案");
            }
        }
    }
}

#[test]
fn qemu_argv_launch_line_holder_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = common::claim_dir("imglaunch-argv");
    let argv_out = dir.join("argv.txt");
    let sleep_out = dir.join("sleep.txt");
    let work = dir.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let img = dir.join("x.img");
    std::fs::write(&img, b"img").unwrap();

    // oracle：holder 行 + 启动块逐字；`"$QEMU_BIN"` 与 `sleep` 均以 shell 函数
    // 替身接管（子 shell 可见、零外部进程——holder 子 shell 继承函数定义）。
    let lines = src_lines();
    let holder = lines
        .iter()
        .position(|l| l.trim().starts_with("( sleep $((IMG_DEADLINE * 3)) ) > \"$IMG_FIFO\" &"))
        .expect("缺 holder 行");
    let holder_line = lines[holder].trim().to_string();
    // 真源序 = `mktemp` → `rm -f` → `mkfifo` 预建 fifo 路径（:674-676），
    // holder/QEMU 的 `>`/`<` 重定向只 open 不创建。oracle 原只取 holder 行
    // + 启动块、漏了 mkfifo 预建——`$IMG_FIFO` 改由 holder 子进程 `>`
    // 异步创建，启动命令 `<` 子进程先到即 ENOENT（stderr 多一行、断言
    // 红；E lane R48 实证 40 跑 17 红、仓外探针 300 跑 39 红）。照真源
    // 位置在 holder 行前预建（fifo 非 mktemp 随机段——路径形非对拍面）。
    let mkfifo_line = lines
        .iter()
        .position(|l| l.trim().starts_with("mkfifo \"$IMG_FIFO\" || {"))
        .expect("缺 mkfifo 行");
    assert!(mkfifo_line < holder, "mkfifo 须先于 holder（真源序）");
    assert!(
        lines[mkfifo_line - 2].trim().starts_with("IMG_FIFO=$(mktemp "),
        "mkfifo 前二行须为 IMG_FIFO mktemp 赋值（真源 :674-676 三行形）：{:?}",
        lines[mkfifo_line - 2]
    );
    assert!(lines[mkfifo_line - 1].trim() == "rm -f \"$IMG_FIFO\"", "mkfifo 前一行须为 rm -f");
    let mkfifo_seg = lines[mkfifo_line - 2..=mkfifo_line]
        .iter()
        .map(|l| l.trim().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let script = format!(
        "set -u\nPATH=\"/usr/bin:/bin\"\n{qemu}() {{ printf '%s\\n' \"$@\" > \"{argv}\"; }}\nsleep() {{ printf '%s' \"$1\" > \"{sleep}\"; }}\nQEMU_BIN=\"{qemu}\"\nFW_CODE=\"{fw}\"\nWORK=\"{work}\"\nIMG_DEADLINE=360\nIMAGE_FILE=\"{img}\"\nIMG_LOG=\"{log}\"\nimg_stop() {{ :; }}\nIMG_QEMU=\"\"\nIMG_HOLDER=\"\"\n{mkfifo_seg}\n{holder}\nIMG_HOLDER=$!\n{launch}\nIMG_QEMU=$!\nwait\n",
        argv = argv_out.display(),
        sleep = sleep_out.display(),
        qemu = DEFAULT_QEMU_BIN,
        fw = DEFAULT_FW_CODE,
        work = work.display(),
        img = img.display(),
        log = dir.join("img-serial.log").display(),
        mkfifo_seg = mkfifo_seg,
        holder = holder_line,
        launch = oracle_launch_block(),
    );
    let (out, err, rc) = run_bash(&script, &[("TMPDIR", &dir.to_string_lossy())]);
    assert_eq!(rc, Some(0), "oracle rc: {err}");
    assert_eq!(err, "", "oracle stderr");
    // stdout = 回显行逐字。
    assert_eq!(out, format!("{}\n", launch_line(&img.to_string_lossy(), 360)));
    // argv 落盘 = 展开序逐参。shell 函数的 `$@` 不含 argv[0]（真进程
    // argv[0] = 程序名）——期望 = QEMU_BIN 名 + 替身落盘参数。
    let got = std::fs::read_to_string(&argv_out).unwrap();
    let expect: String = qemu_argv(DEFAULT_QEMU_BIN, DEFAULT_FW_CODE, &work.join("img-vars.fd").to_string_lossy(), &img.to_string_lossy())
        .iter()
        .map(|a| format!("{a}\n"))
        .collect();
    assert_eq!(format!("{DEFAULT_QEMU_BIN}\n{got}"), expect);
    // holder 寿命 = deadline×3（sleep 替身落 $1）。
    let sleep_got = std::fs::read_to_string(&sleep_out).unwrap();
    assert_eq!(sleep_got, format!("{}", holder_seconds(360)));
    assert_eq!(holder_seconds(360), 1080);
    // 启动块落日志路径 = $IMG_LOG（stub 退出 0，2>&1 合并零输出）。
    assert!(dir.join("img-serial.log").exists(), "IMG_LOG 应被重定向创建");
}

#[test]
fn img_fail_three_segments_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = common::claim_dir("imglaunch-fail");
    let log = dir.join("img-serial.log");
    let body50: String = (1..=50).map(|i| format!("{i}\n")).collect();
    for (tag, body) in [("50", body50.as_str()), ("empty", ""), ("short", "a\nb\n")] {
        std::fs::write(&log, body).unwrap();
        let script = format!(
            "set -u\nIMG_LOG=\"{log}\"\nIMG_QEMU=\"\"\nIMG_HOLDER=\"\"\nimg_stop() {{ :; }}\n{img_fail}\nimg_fail \"boom\"\n",
            log = log.display(),
            img_fail = oracle_img_fail_fn(),
        );
        let (out, err, rc) = run_bash(&script, &[]);
        assert_eq!(rc, Some(1), "[{tag}] rc");
        assert_eq!(out, "", "[{tag}] stdout");
        let expect = img_fail_lines("boom", &log.to_string_lossy(), body);
        assert_eq!(err, format!("{}\n", expect.join("\n")), "[{tag}] stderr 三段");
    }
}

#[test]
fn poll_fail_wording_pinned() {
    // 轮询段两拒文案 + banner 门两拒（十刀 efiboot::banner_gate 内已钉判定；
    // 此处只钉 CLI 粘合面的文案形，防调用方再抄一份漂移）。
    assert_eq!(
        qemu_exited_fail_line("l1 l2 "),
        "QEMU 提前退出（固件/引导崩溃？）；日志尾部：l1 l2 "
    );
    assert_eq!(deadline_fail_line(360, "a b ERE:x"), "镜像腿标记 360s 未到齐，缺：a b ERE:x");
    assert_eq!(
        banner_shape_fail_line(""),
        "boot banner 形态缺（G-ver-2；正则 = smoke-image.sh 同款）：（日志无 BerryOS boot 行）"
    );
    assert_eq!(
        nogit_fail_line("BerryOS boot 1.2.3 (nogit)"),
        "boot banner ident 为 nogit——nogit 标识产物不得进发布链/过认证门（版本管理标准 §6）：BerryOS boot 1.2.3 (nogit)"
    );
    // 真源钉板：四文案在 bcts-run.sh 原文出现（防 lib 与真源双写漂移）。
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    for needle in [
        "QEMU 提前退出（固件/引导崩溃？）；日志尾部：",
        "s 未到齐，缺：$missing",
        "boot banner 形态缺（G-ver-2；正则 = smoke-image.sh 同款）：",
        "boot banner ident 为 nogit——nogit 标识产物不得进发布链/过认证门（版本管理标准 §6）：",
    ] {
        assert!(src.contains(needle), "真源缺文案片段：{needle}");
    }
    // 缺省值钉板：三常量与真源赋值行逐字。
    assert!(src.contains(&format!("IMG_DEADLINE=${{BCTS_IMG_DEADLINE:-{DEFAULT_IMG_DEADLINE}}}")));
    assert!(src.contains(&format!("FW_CODE=${{AAVMF_CODE:-{DEFAULT_FW_CODE}}}")));
    assert!(src.contains(&format!("QEMU_BIN=${{QEMU:-{DEFAULT_QEMU_BIN}}}")));
}
