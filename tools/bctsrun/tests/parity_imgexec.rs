//! bctsrun 二十四刀·parity：镜像腿进程面对拍（`imgexec::run_image_exec` vs
//! bash 真跑真源 `tools/bcts-run.sh` :674-746 段体逐字提取——不手抄，防
//! 转录漂移）。
//!
//! 零真 QEMU 口径：两侧均以 **stub QEMU 脚本**顶替 `"$QEMU_BIN"`——脚本把
//! 合成串口日志（EFI 十段 + 接续 + bare 相 MARK + banner）写到自己的
//! stdout（真源 `> "$IMG_LOG" 2>&1` / 镜像 `Stdio::from(log)` 均落
//! `img-serial.log`），然后按 stub 自身节奏 `sleep` 驻留或 `exit`。真源
//! `sleep 2` 轮询间隔以 **shell 函数替身** `sleep(){ :; }` 接管（镜像侧注入
//! 零间隔 `Clock`）——两侧轮询成本同为零，时钟面（`date +%s` / 整秒差
//! > deadline）**不对拍**：超时拒腿只对拍镜像侧文案形（真源超时须真等
//! deadline 秒，test-host 帽内不可对拍——与二十二刀「标准流非 dry 真 smoke
//! 九跑 QEMU 不可对拍」同族让位口径）。
//!
//! 对拍面五件：① 启动回显行 + 到齐行 stdout 逐字全等 ② img_fail 三段
//! stderr（QEMU 提前退出腿：FAIL 行文案含 `tail -5 | tr '\n' ' '` 尾——真源
//! `kill -0` 探死走同拒面）③ 退码 ④ `img-serial.log` 字节全等（stub 写
//! 同一内容）⑤ fifo/vars.fd 产物面（vars.fd 64MiB 0xFF 两侧同形；fifo 为
//! 真源 mktemp 随机名——形状断言）。
//!
//! 真源段体提取：`QEMU_BIN=` 赋值行起至 `echo "bcts: 镜像腿 boot 相到齐` 行
//! **之后首个 `img_stop` 行**止（含——段体自带真源收尾，到齐路径 oracle 侧
//! 零孤儿进程）；中间引用的 `IMG_EFI_FIXED`/`IMG_EFI_ERE`/`IMG_CONT_MARKERS`/
//! `assert_marker`/`img_stop`/`N_BARE`/`WORK`/`entries.tsv` 由前置注入提供
//! （真源函数体逐字提取 + 合成 entries.tsv），与十八刀 runner「Prelude 前置
//! 注入」同法；`img_fail` 为段内嵌套定义（:694-700 两格缩进）随段体自带，
//! 零注入。段体里两处 `kernel_panic_check` 调的是见行即红助手——生产里它随
//! 镜像腿块顶上的 `source "$SCRIPT_DIR/markers.sh"` 进来，oracle 的前置注入
//! 取 **`tools/markers.sh` 里助手本体逐字**（`markers_fn_body`），不手抄管道。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。

use bctsrun::efiboot::{IMG_CONT_MARKERS, IMG_EFI_ERE, IMG_EFI_FIXED};
use bctsrun::imgexec::{run_image_exec, Clock, ImageExecInput, IMG_SERIAL_LOG, IMG_VARS_FD, VARS_FD_BYTES};
use bctsrun::imglaunch::{kernel_panic_check, panic_line_count, PANIC_LABEL_AFTER_LOOP, PANIC_LABEL_IN_LOOP};
use bctsrun::load::LoadOutcome;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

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

fn src_lines() -> Vec<String> {
    std::fs::read_to_string(repo_root().join("tools/bcts-run.sh"))
        .expect("读 bcts-run.sh")
        .lines()
        .map(|l| l.to_string())
        .collect()
}

/// 从一组行里提取函数体（顶层函数零缩进 `}` 闭合——runner::fn_body 同律）。
fn fn_body_in(lines: &[String], name: &str) -> String {
    let start = lines
        .iter()
        .position(|l| l.starts_with(&format!("{name}() {{")))
        .unwrap_or_else(|| panic!("缺函数 {name}"));
    let mut out = Vec::new();
    for l in &lines[start..] {
        out.push(l.clone());
        if l == "}" {
            break;
        }
    }
    out.join("\n")
}

/// 真源函数体提取（`tools/bcts-run.sh`）。
fn fn_body(name: &str) -> String {
    fn_body_in(&src_lines(), name)
}

/// `tools/markers.sh` 的函数体逐字提取——见行即红助手的单源。镜像腿段体调
/// `kernel_panic_check`，oracle 前置注入的就是这份真身（管道、文案、无从判起
/// 分支全随真件走；助手改了，这里的对拍自动跟着变）。
fn markers_fn_body(name: &str) -> String {
    let lines: Vec<String> = std::fs::read_to_string(repo_root().join("tools/markers.sh"))
        .expect("读 markers.sh")
        .lines()
        .map(|l| l.to_string())
        .collect();
    fn_body_in(&lines, name)
}

/// `tools/markers.sh` 的变量赋值行逐字提取（单源）：镜像腿 banner 门消费的
/// `$BANNER_FORM_RE`（含 1.0 前 `-beta.N` 发行形）——oracle 与 Rust 主判定同源，
/// 不手抄正则字面量。
fn markers_var(name: &str) -> String {
    let text = std::fs::read_to_string(repo_root().join("tools/markers.sh")).expect("读 markers.sh");
    text.lines()
        .find(|l| l.starts_with(&format!("{name}='")))
        .unwrap_or_else(|| panic!("markers.sh 缺变量 {name}"))
        .to_string()
}

/// 真源 :674-746 镜像腿段体：`QEMU_BIN=` 赋值行起 → 到齐 echo 行**之后首个
/// `img_stop` 行**止（含）——终点必须含真源 :746 收尾：漏它则 oracle 到齐
/// 路径从不调 `img_stop`，stub QEMU `exec sleep` 的进程在 oracle bash `exit`
/// 后 ppid→1 孤儿化驻留 30s（每跑泄 1 条；W1-Q502 SIGPIPE 泄漏同族坑，
/// #778 复审实证）。拒面（`img_fail` 内嵌 `img_stop`）在段体内自带。
/// 剔除 `IMG_DEADLINE=` 行（测试入参化）与 `t0=`/`sleep 2`（时钟面）——
/// `sleep` 以函数替身接管故 `sleep 2` 原行保留无害；`t0=$(date +%s)` 与
/// `[ $(( $(date +%s) - t0 )) -gt … ]` 真跑但 deadline 取极大值恒不触发。
fn oracle_image_leg() -> String {
    let lines = src_lines();
    let start = lines
        .iter()
        .position(|l| l.trim() == "QEMU_BIN=${QEMU:-qemu-system-aarch64}")
        .expect("缺 QEMU_BIN 赋值行");
    let arrived = lines
        .iter()
        .position(|l| l.trim().starts_with("echo \"bcts: 镜像腿 boot 相到齐"))
        .expect("缺到齐行");
    // 终点 = 到齐行之后（不含）首个顶层 `img_stop` 行——段内拒面的 `img_stop`
    // 调用（`img_fail` 体内）在到齐行之前，不会误取；终点必须严格大于到齐行，
    // 否则段体退化为漏收尾旧形（#778 复审前旧形止于到齐行）。
    let end = lines[arrived + 1..]
        .iter()
        .position(|l| l.trim() == "img_stop")
        .map(|i| arrived + 1 + i)
        .expect("缺到齐行之后的 img_stop 收尾行");
    let mut body: Vec<String> = lines[start..=end]
        .iter()
        .map(|l| l.trim().to_string())
        .collect();
    // 剔除 `IMG_DEADLINE=${BCTS_IMG_DEADLINE:-360}`——oracle 以 env 注入
    // BCTS_IMG_DEADLINE 极大值替代（行保留即读 env，无需剔除）。
    body.insert(0, "IMG_DEADLINE=${BCTS_IMG_DEADLINE:-360}".to_string());
    body.join("\n")
}

/// 合成 entries.tsv：META + N 条 bare MARK + 1 条 rootfs MARK（镜像腿只回放
/// bare 相——rootfs 行不应进 missing）。
fn synth_entries() -> (Vec<String>, String) {
    let mut rows = vec!["META\t0\t1\t3\t1\tsha\ttools/abi.toml\tsha256:x".to_string()];
    // bare 相标记 = 接续串三件（poll_missing 固定查）+ 自定两条。
    for (i, m) in ["EFI-OK", "BOOT-DONE"].iter().enumerate() {
        rows.push(format!("MARK\tbare\tbare-0{i}\t{m}"));
    }
    rows.push("MARK\trootfs\trootfs-01\tDEMO ok".to_string());
    let tsv = rows.join("\n") + "\n";
    (rows, tsv)
}

/// 合成串口日志：EFI 固定串 + ERE 六形命中 + 接续 + 自定 bare 标记 + banner。
/// ERE 行 = `efiboot` 六模式各一真形命中（`gop: [0-9]+x[0-9]+` 等）。
fn synth_log() -> String {
    let mut s = String::new();
    for m in IMG_EFI_FIXED {
        s.push_str(m);
        s.push('\n');
    }
    s.push_str("gop: 1280x800\n");
    s.push_str("kfile: 4096B ok\n");
    s.push_str("init: 2048B ok\n");
    s.push_str("elf: segs=4 entry=0x40080000 ok\n");
    s.push_str("load: segs=4 pages=16 ok\n");
    s.push_str("mmap: n=7 ok\n");
    for m in IMG_CONT_MARKERS {
        s.push_str(m);
        s.push('\n');
    }
    s.push_str("EFI-OK\nBOOT-DONE\n");
    s.push_str("BerryOS boot 0.1.2 (abc1234 rustc1.80 dbg)\n");
    s
}

/// stub QEMU：把合成日志写到 stdout（→ img-serial.log），随后 `exec sleep`
/// 驻留（`exec` = bash 自身替换为 sleep——被 kill 时无孤儿子进程；非 exec
/// 形下 `kill "$IMG_QEMU"` 只杀 bash、`sleep` 孙进程孤儿化并继承 oracle
/// stdout 管道致 `Command::output` 读端等到 sleep 自然到期才 EOF）。
/// `MODE=exit` 形：立即 `exit 7` 走「QEMU 提前退出」拒面。
fn write_stub_qemu(dir: &Path, log: &str, mode: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join("qemu-system-aarch64");
    let body = match mode {
        "exit" => format!("#!/bin/bash\ncat <<'EOF'\n{log}EOF\nexit 7\n"),
        _ => format!("#!/bin/bash\ncat <<'EOF'\n{log}EOF\nexec sleep 30\n"),
    };
    std::fs::write(&p, body).unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&p).status();
    p
}

/// stub QEMU（日志**原子发布**形）：`body` 是往 stdout 写日志的 bash 片段（heredoc /
/// printf 都行——heredoc 带不进 NUL，要 NUL 用 printf），本函数把它改成「先写进
/// 临时件，再 `mv` 盖到串口日志路径上」，随后 `exec sleep` 驻留。读者（真源的每条
/// grep、镜像的每次 read）都按路径重开，看到的要么是旧件（空）要么是整份新件，
/// 不会是半截。
///
/// 为什么要这一形（2026-12-03 并行负载下实抓）：直接往 stdout 写时，轮询那一眼
/// 可能落在一次 write 的中间——镜像读到「致命行 1 处」而预期 2（第二处命中还没
/// 落盘）、摘录只带出命中行的前半段。停机行助手见行即红，而日志停在命中行之后
/// 还有断言依赖的行（后两行、第二处命中）时，结果就成了时序的函数、两侧各看各的。
/// 日志路径写死在 stub 里，所以两侧各一份（macOS 上 `readlink /dev/fd/1` 对普通
/// 文件给不出路径，stub 自己探不到）。`log_path` 的父目录须先在席。
fn write_publishing_stub(bin_dir: &Path, log_path: &Path, body: &str) -> PathBuf {
    std::fs::create_dir_all(bin_dir).unwrap();
    let p = bin_dir.join("qemu-system-aarch64");
    std::fs::write(
        &p,
        format!(
            "#!/bin/bash\n_pub=$(mktemp \"${{TMPDIR:-/tmp}}/berryos-stub-pub.XXXXXX\")\n{{\n{body}\n}} > \"$_pub\"\nmv -f \"$_pub\" '{lp}'\nexec sleep 30\n",
            lp = log_path.display()
        ),
    )
    .unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&p).status();
    p
}

/// 确定性时钟：`now_secs` 恒 0（= oracle 侧 `date(){ echo 0; }` 替身同形——
/// 整秒差恒 0 ≤ deadline，超时拒面恒不触发）；`sleep_tick` 1ms 真睡让出 CPU
/// 给 stub QEMU 异步落盘（纯 no-op = 紧忙循环）。收尾：到齐路径两侧均显式
/// `img_stop`（QEMU / holder 各 kill+wait），stub QEMU 为 `exec sleep` 形故被杀
/// 即净——若 oracle 段体终点漏 `img_stop`（#778 复审前旧形），`sleep 30`
/// 孤儿化驻留且继承 oracle stdout 管道（W1-Q502 SIGPIPE 泄漏同族坑），
/// 故另以 `oracle_leg_ends_with_img_stop_tail` 钉板测试锁住段体终点。
struct FakeClock {
    t: AtomicU64,
}

impl Clock for FakeClock {
    fn now_secs(&self) -> u64 {
        self.t.load(Ordering::SeqCst)
    }

    fn sleep_tick(&self) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

fn synth_outcome(rows: &[String]) -> LoadOutcome {
    let n_bare = rows.iter().filter(|r| r.starts_with("MARK\tbare\t")).count();
    LoadOutcome {
        entries: rows.to_vec(),
        n_markers: rows.iter().filter(|r| r.starts_with("MARK\t")).count(),
        n_gates: 1,
        floor: 1,
        n_bare,
        img_pr: Some(0),
        img_pr_anchor: Some("tools/abi.toml".into()),
        pre_stdout: vec![],
    }
}

#[test]
fn extracted_leg_has_expected_shape() {
    let leg = oracle_image_leg();
    for needle in [
        "command -v \"$QEMU_BIN\" >/dev/null 2>&1",
        "python3 -c \"import sys; sys.stdout.buffer.write(b'\\xff'*(64<<20))\"",
        "mkfifo \"$IMG_FIFO\"",
        "( sleep $((IMG_DEADLINE * 3)) ) > \"$IMG_FIFO\" &",
        "\"$QEMU_BIN\" -machine virt -cpu cortex-a72 -m 128M -nographic",
        "kill -0 \"$IMG_QEMU\" 2>/dev/null",
        "img_stop",
    ] {
        assert!(leg.contains(needle), "镜像腿段体缺 {needle:?}");
    }
    // 时钟面三件在位（oracle 真跑、deadline 极大恒不触发）。
    assert!(leg.contains("t0=$(date +%s)"));
    assert!(leg.contains("[ $(( $(date +%s) - t0 )) -gt \"$IMG_DEADLINE\" ]"));
    assert!(leg.contains("sleep 2"));
}

/// 镜像腿两处停机行助手调用的真源词面（相名取镜像常量——真源词面与镜像常量
/// 逐字互钉，任一侧单改即红）。
fn panic_call_line(indent: &str, label: &str) -> String {
    format!("{indent}kernel_panic_check \"{label}\" \"$IMG_LOG\" img_fail")
}

/// 形状钉：内核停机行助手在真源里**恰两处**——环内那处在 `while :;` 与其 `done`
/// 之间、排在 `kill -0` 探活之后；出环后那处在 `done` 之后、banner 门的首个
/// `grep -m1 'BerryOS boot'` 之前。两处实参逐字（相名各一条、日志 `$IMG_LOG`、
/// 失败函数 `img_fail`）。另钉三件让这两处调用真有牙：① 镜像腿块顶上 source 了
/// markers.sh 恰一次（不 source 时助手是 command not found，`set -u` 的轮询环把
/// 非零当普通失败吞掉——见行即红面全哑）；② 段体里没有停机行判读的硬拷贝
/// （判读单源 = markers.sh 助手；判据同 markers.sh 自检消费映射那一条）；③ 助手
/// 本体仍在 markers.sh 里、判读串两形在位；④ 日志先建后发（`: > "$IMG_LOG"`
/// 在 QEMU 发射行之前）。
/// 2026-12-03 突变实测：首版实现（段内硬拷贝）里出环后那处没有任何测试盖得住——
/// 拿掉后九条照样全绿。现有行为测试 `kernel_panic_post_loop_race_parity` 把它钉成
/// 确定性可达，这里再钉形状——删调用、改次序、把调用挪进/挪出循环、改实参任一都红。`tools/markers.sh` 自检的消费映射
/// 另从 bash 一侧钉同一组调用（下限两次、零硬拷贝、source 恰一次）。
#[test]
fn kernel_fatal_sentinels_pinned_in_leg_shape() {
    let all = src_lines();
    let leg = oracle_image_leg();
    let lines: Vec<&str> = leg.lines().collect();
    let find = |pred: &dyn Fn(&str) -> bool, what: &str| -> usize {
        lines.iter().position(|l| pred(l)).unwrap_or_else(|| panic!("段体缺 {what}：{leg:?}"))
    };
    let loop_start = find(&|l| l == "while :; do", "轮询环起点");
    // 段体里 `while :; do` 只有一个（镜像腿轮询环）；其配对的顶层 `done`。
    assert_eq!(lines.iter().filter(|l| **l == "while :; do").count(), 1, "段体应恰一个轮询环：{leg}");
    let loop_end = find(&|l| l == "done", "轮询环终点 done");
    let probe = find(&|l| l.starts_with("kill -0 \"$IMG_QEMU\" 2>/dev/null"), "kill -0 探活");
    let banner = find(&|l| l.starts_with("grep -m1 'BerryOS boot' \"$IMG_LOG\" | grep -Eq"), "banner 门首个 grep");
    assert!(loop_start < probe && probe < loop_end && loop_end < banner, "段体次序：环起点 < 探活 < done < banner 门");

    let in_loop_line = panic_call_line("    ", PANIC_LABEL_IN_LOOP);
    let after_loop_line = panic_call_line("  ", PANIC_LABEL_AFTER_LOOP);
    // 段体行是 trim 过的（`oracle_image_leg` 逐行 trim）——位置在段体里找；缩进回
    // 整份源文件里钉（环内那处四格 = 在 while 体内，出环后那处两格 = 在 while 外）。
    let find_exact = |want: &str, what: &str| -> usize {
        lines.iter().position(|l| *l == want.trim_start()).unwrap_or_else(|| panic!("段体缺{what}（应逐字 {want:?}）：{leg:?}"))
    };
    let in_loop = find_exact(&in_loop_line, "环内停机行助手调用");
    let after_loop = find_exact(&after_loop_line, "出环后停机行助手调用");
    assert_eq!(all.iter().filter(|l| **l == in_loop_line).count(), 1, "环内那处应恰一行、逐字（含四格缩进）：{in_loop_line:?}");
    assert_eq!(all.iter().filter(|l| **l == after_loop_line).count(), 1, "出环后那处应恰一行、逐字（含两格缩进）：{after_loop_line:?}");
    assert!(probe < in_loop && in_loop < loop_end, "环内那处应在探活之后、done 之前");
    assert!(loop_end < after_loop && after_loop < banner, "出环后那处应在 done 之后、banner 门之前");
    // 段体里 `kernel_panic_check` 的调用恰这两处——多出第三处（抄了第二份、挪位置
    // 后原件没删）或实参不同（多空格、换引号）都算。
    let calls: Vec<usize> =
        lines.iter().enumerate().filter(|(_, l)| l.starts_with("kernel_panic_check ")).map(|(i, _)| i).collect();
    assert_eq!(calls, vec![in_loop, after_loop], "段体里的 kernel_panic_check 调用应恰两处：{calls:?}");
    assert_eq!(leg.matches(format!("\"{PANIC_LABEL_IN_LOOP}\"").as_str()).count(), 1, "环内相名应恰一条：{leg}");
    assert_eq!(leg.matches(format!("\"{PANIC_LABEL_AFTER_LOOP}\"").as_str()).count(), 1, "出环后相名应恰一条：{leg}");

    // ② 段体里没有停机行判读的硬拷贝（tools/markers.sh 自检消费映射的同一条判据）。
    let hard: Vec<&str> = lines
        .iter()
        .filter(|l| l.contains("grep") && (l.contains("KERNEL PANIC") || l.contains("fatal, halt")))
        .copied()
        .collect();
    assert!(hard.is_empty(), "段体硬拷贝了停机行判读（判读单源 = markers.sh 的 kernel_panic_check）：{hard:?}");

    // ① 镜像腿块顶上 source markers.sh 恰一次——在块起点 `if [ -n "$IMAGE_FILE" ]; then`
    // 之后、段体起点 `QEMU_BIN=` 之前（段体提取从 QEMU_BIN= 起，source 行在段体外，
    // 所以要回到整份源文件里看）。
    let src_line = "source \"$SCRIPT_DIR/markers.sh\"";
    let leg_start = all.iter().position(|l| l.trim() == "QEMU_BIN=${QEMU:-qemu-system-aarch64}").expect("缺 QEMU_BIN 赋值行");
    let arm_start = all[..leg_start]
        .iter()
        .rposition(|l| l.trim() == "if [ -n \"$IMAGE_FILE\" ]; then")
        .expect("缺镜像腿块起点");
    let in_arm: Vec<usize> = (arm_start..leg_start).filter(|&i| all[i].trim() == src_line).collect();
    assert_eq!(
        in_arm.len(),
        1,
        "镜像腿块顶上应恰一次 {src_line}（行 {}..{}）：{:#?}",
        arm_start + 1,
        leg_start,
        &all[arm_start..leg_start]
    );
    assert_eq!(all.iter().filter(|l| l.trim() == src_line).count(), 1, "整份源文件应恰一次 {src_line}");

    // ④ 日志先建后发：段体里 `: > "$IMG_LOG"` 在 QEMU 发射行之前——日志若只靠
    // 后台子壳的重定向去建，重定向晚于轮询第一圈时助手数不到日志、误判「无从
    // 判起」（2026-12-03 并行负载下 oracle 六跑四红，全是这一形；镜像在发射前
    // 同步建文件）。
    let pre = find(&|l| l == ": > \"$IMG_LOG\"", "日志先建行");
    let launch = find(&|l| l.starts_with("\"$QEMU_BIN\" -machine virt"), "QEMU 发射行");
    assert!(pre < launch, "日志先建行应在 QEMU 发射行之前：{leg}");
    assert_eq!(lines.iter().filter(|l| **l == ": > \"$IMG_LOG\"").count(), 1, "日志先建行应恰一行：{leg}");

    // ③ 助手本体在 markers.sh 里，判读串两形在位（计数一次、摘录一次）。
    let helper = markers_fn_body("kernel_panic_check");
    assert!(helper.starts_with("kernel_panic_check() {") && helper.ends_with("\n}"), "{helper}");
    assert_eq!(helper.matches("'KERNEL PANIC|-> fatal, halt'").count(), 2, "{helper}");
}

/// 真助手 oracle：`bash -c` 里 `source` 真 `tools/markers.sh`，调
/// `kernel_panic_check '<相名>' '<日志>' _rec`——失败函数传自检桩，把文案落进捕获
/// 文件。返回捕获到的文案（`None` = 助手没调失败函数 = 干净）。oracle 没跑起来
/// （source 被守卫拒、助手缺席）时在这里就红，不会被当成「干净」。
fn helper_oracle(markers: &Path, cap: &Path, label: &str, log: &str) -> Option<String> {
    let q = |s: &str| s.replace('\'', "'\\''");
    let script = format!(
        "_rec() {{ printf '%s' \"$1\" > '{cap}'; }}\n\
         source '{m}'\n\
         : > '{cap}'\n\
         kernel_panic_check '{label}' '{log}' _rec\n",
        cap = q(&cap.to_string_lossy()),
        m = q(&markers.to_string_lossy()),
    );
    let o = Command::new("bash")
        .arg("-c")
        .arg(&script)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("spawn bash helper oracle");
    // 按字节读再 lossy——电池里有带非法 UTF-8 字节的日志，文案里原样带着那些字节。
    let text = String::from_utf8_lossy(&std::fs::read(cap).unwrap_or_default()).into_owned();
    assert!(o.stderr.is_empty(), "helper oracle 有 stderr：{}", String::from_utf8_lossy(&o.stderr));
    if text.is_empty() {
        assert!(o.status.success(), "helper oracle 干净路径 rc={:?}（应 0）", o.status.code());
        None
    } else {
        assert_eq!(o.status.code(), Some(1), "helper oracle 命中路径 rc（应 1）：{text}");
        Some(text)
    }
}

/// 停机行助手镜像 vs **真助手本体**的整句对拍：同相名、同日志路径、此刻读。三种
/// 结局逐字对——干净 / 命中（相名、致命行数、摘录）/ 无从判起（日志缺席、读
/// 失败）。电池盖：真形（panic 处理器的四行、异常停机行是寄存器转储之后的末
/// 行）、行粘在洪流串中段、两处命中的远近与相邻、同一行两形、多命中计数、`-a`
/// （NUL、转义序列、非法 UTF-8 字节）、`\r\n` 行尾、末行无换行（命中行 / 后随
/// 行）、命中后只有空行或只有 NUL、子串匹配（前后紧贴别的字符）、形近串（判读
/// 串本身断开的不算）、空文件、半行、日志缺席、日志是目录。grep 实现因机而异
/// （macOS BSD grep、CI GNU grep）：这条管道 2026-12-03 在 BSD 2.6.0 与 GNU 3.11
/// 上逐例同形，本对拍在哪种 grep 上跑就钉哪种。「日志是目录」原先两边不同归
/// （GNU grep 对目录照吐一行 0 再退 2，真助手只看 stdout、当零次放行）——真助手
/// 自那日起按计数 grep 的退码判读失败，这一例才进了电池。
#[test]
fn kernel_panic_check_matches_real_helper() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-panic-helper");
    let markers = repo_root().join("tools/markers.sh");
    let cap = dir.join("cap.txt");
    let label = "电池";
    // 判例原件的形（冒烟链致命行见行即红那刀端到端负例的失败行）。
    let real_panic = "\nKERNEL PANIC\n  at kernel/src/main.rs:4829:5\n  ai_demo: 注入后 bench RT 噪声底须同量级（min1=4812 min2=4062，rt1=5466 rt2=5564 观测）\nktest done\n";
    let battery: Vec<(&str, Vec<u8>)> = vec![
        ("干净", b"BerryOS boot 0.2.0 (x)\nktest done\nFEEDDEAD ok\n".to_vec()),
        ("真形·panic 处理器四行", real_panic.as_bytes().to_vec()),
        (
            "真形·异常停机行是转储后的末行",
            "=== EXCEPTION: sync ===\n  ESR=0x96000004 ELR=0x40080000 FAR=0x0\n  X0=0x0 X1=0x1\n  -> fatal, halt\n".as_bytes().to_vec(),
        ),
        (
            "行粘在洪流串中段",
            "qqKERNEL PANIC rr\n  at kernel/src/ktest.rs:1:2\n  some assert message\nktest done\n".as_bytes().to_vec(),
        ),
        ("两处命中相隔五行", b"KERNEL PANIC\n1\n2\n3\n4\n5\n-> fatal, halt\n7\n".to_vec()),
        ("相邻两处命中", b"KERNEL PANIC\n1\n-> fatal, halt\n3\n".to_vec()),
        ("同一行两形", b"KERNEL PANIC -> fatal, halt\nn\n".to_vec()),
        ("多命中计数", b"KERNEL PANIC\na\nb\nc\nKERNEL PANIC\nd\ne\nf\n-> fatal, halt\n".to_vec()),
        ("NUL 夹在命中行与后随行", b"a\0bKERNEL PANIC\0\n\0at\0\nmsg\n".to_vec()),
        ("后两行只有 NUL", b"KERNEL PANIC\n\0\0\n\0\0\n".to_vec()),
        ("转义序列", b"esc \x1b[2J\x1b[H;0;10mKERNEL PANIC\nsecond\nthird\n".to_vec()),
        ("非法 UTF-8 字节", b"xx\xff\xfeKERNEL PANIC\n  at \xff/x.rs:1:2\n  msg\xc3\n".to_vec()),
        ("CR LF 行尾", b"x\r\nKERNEL PANIC\r\n at\r\n".to_vec()),
        ("命中行是末行且无换行", b"a\nb\nKERNEL PANIC".to_vec()),
        ("后随行是末行且无换行", b"a\nKERNEL PANIC\n  at x:1:2".to_vec()),
        ("命中行是末行", b"a\n  -> fatal, halt\n".to_vec()),
        ("命中后只有空行", b"KERNEL PANIC\n\n\nmore\n".to_vec()),
        ("命中在首行且只有一行", b"KERNEL PANIC".to_vec()),
        ("子串匹配·前后紧贴别的字符", b"xKERNEL PANICX\nn\n".to_vec()),
        ("形近串·判读串本身断开的不算", b"KERNEL  PANIC\nkernel panic\n-> fatal,hal\n->  fatal, halt\nfatal, halt\n".to_vec()),
        ("空文件", b"".to_vec()),
        ("半行", b"KERNEL PAN".to_vec()),
    ];
    let mut mismatches: Vec<String> = Vec::new();
    let mut check = |name: &str, log: &Path| {
        let lp = log.to_string_lossy().into_owned();
        let o = helper_oracle(&markers, &cap, label, &lp);
        let m = kernel_panic_check(label, &lp, std::fs::read(log).map(|b| String::from_utf8_lossy(&b).into_owned()));
        if o != m {
            mismatches.push(format!("[{name}] oracle={o:?}\n         mirror={m:?}"));
        }
    };
    // 每例各用一个文件、落盘后读回对字节（喂一致自检）。2026-12-03 突变台的原样行里
    // 本测试红过一次「对拍不一致 1 例」，单跑六百多次没再现——例与例之间复用同一个
    // 路径是唯一想得到的「上一例的件被下一例看到」的口子，先堵上，再红就是别处。
    for (i, (name, bytes)) in battery.iter().enumerate() {
        let case_path = dir.join(format!("case-{i:02}.log"));
        std::fs::write(&case_path, bytes).unwrap();
        assert_eq!(std::fs::read(&case_path).unwrap(), *bytes, "[{name}] 电池例落盘后读回不一致");
        check(name, &case_path);
    }
    // 无从判起：日志缺席；日志是目录。
    check("日志缺席", &dir.join("missing.log"));
    std::fs::create_dir_all(dir.join("a-dir")).unwrap();
    check("日志是目录", &dir.join("a-dir"));

    let _ = std::fs::remove_dir_all(&dir);
    assert!(mismatches.is_empty(), "停机行助手对拍不一致 {} 例：\n{}", mismatches.len(), mismatches.join("\n"));
}

/// 「见行即红、不等标记帽」的时间读数（真时钟、真 `sleep`）：stub 一起手就写出
/// 带 panic 的残缺日志然后驻留——`IMG_DEADLINE=120` 下真源必须在远小于 120 秒内
/// 以**环内那处**的文案判红。拿掉环内那处调用则要等满 120 秒帽、报的是「标记未到齐」——
/// 本测试对退码（仍为 1）不敏感，对**耗时与文案**敏感。
#[test]
fn kernel_panic_red_is_immediate_not_deadline() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-panic-realtime");
    let (rows, tsv) = synth_entries();
    let mut log = String::new();
    for m in IMG_EFI_FIXED {
        log.push_str(m);
        log.push('\n');
    }
    log.push_str("KERNEL PANIC;  at kernel/src/main.rs:5496:9; ai_demo: injected\nloc rt\nmsg rt\n");
    let qemu = write_stub_qemu(&dir.join("bin"), &log, "sleep");
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");
    let work = dir.join("w-oracle");
    let tmp = dir.join("t-oracle");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&tmp).unwrap();
    std::fs::write(work.join("entries.tsv"), &tsv).unwrap();
    std::fs::write(work.join("image.img"), b"img").unwrap();
    // 真时钟形：不替身 sleep/date（holder 的 sleep 与轮询的 sleep 2 都真睡）。
    let script = format!(
        "set -u\n\
         {img_stop}\n\
         {assert_marker}\n\
         {banner_re}\n\
         {kpc}\n\
         IMG_EFI_FIXED=({efi_fixed})\n\
         IMG_EFI_ERE=({efi_ere})\n\
         IMG_CONT_MARKERS=({cont})\n\
         WORK=\"{work}\"\n\
         IMAGE_FILE=\"{image}\"\n\
         N_BARE={n_bare}\n\
         IMG_LOG=\"$WORK/img-serial.log\"\n\
         CORPUS=\"$IMG_LOG\"\n\
         TMPDIR=\"{tmp}\"\n\
         {leg}\n\
         exit 0\n",
        work = work.display(),
        image = image.display(),
        tmp = tmp.display(),
        img_stop = fn_body("img_stop"),
        assert_marker = fn_body("assert_marker"),
        kpc = markers_fn_body("kernel_panic_check"),
        banner_re = markers_var("BANNER_FORM_RE"),
        efi_fixed = IMG_EFI_FIXED.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        efi_ere = IMG_EFI_ERE.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        cont = IMG_CONT_MARKERS.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        n_bare = tsv.lines().filter(|l| l.starts_with("MARK\tbare\t")).count(),
        leg = oracle_image_leg(),
    );
    let _ = rows;
    std::fs::write(work.join("oracle.sh"), &script).unwrap();
    let t0 = std::time::Instant::now();
    let o = Command::new("bash")
        .arg(work.join("oracle.sh"))
        .stdin(std::process::Stdio::null())
        .env("PATH", format!("{}:/usr/bin:/bin", qemu.parent().unwrap().display()))
        .env("AAVMF_CODE", &fw)
        .env("BCTS_IMG_DEADLINE", "120")
        .output()
        .expect("spawn bash oracle");
    let elapsed = t0.elapsed();
    let err = String::from_utf8_lossy(&o.stderr).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(o.status.code(), Some(1), "oracle rc: {err}");
    let first = err.lines().next().unwrap_or("");
    assert!(
        first.starts_with(&format!("bcts: FAIL: 内核停机（{PANIC_LABEL_IN_LOOP}，致命行 1 处）：KERNEL PANIC;")),
        "应走环内那处的文案：{first}"
    );
    assert!(elapsed.as_secs() < 30, "panic 后应远小于 120 秒帽即红，实耗 {:?}", elapsed);
    eprintln!("kernel_panic_red_is_immediate_not_deadline: red after {elapsed:?} (deadline 120s)");
}

/// 钉板：oracle 段体**以到齐行 + `img_stop` 收尾**——终点漏 `img_stop`
/// （#778 复审前旧形：止于到齐行）则 oracle 到齐路径从不收 QEMU，stub
/// `exec sleep 30` 每跑泄 1 条 30s 孤儿。段体末两行逐字 = 真源 :745-746。
#[test]
fn oracle_leg_ends_with_img_stop_tail() {
    let leg = oracle_image_leg();
    let lines: Vec<&str> = leg.lines().collect();
    let n = lines.len();
    assert!(n >= 2, "段体过短：{leg:?}");
    assert!(
        lines[n - 2].starts_with("echo \"bcts: 镜像腿 boot 相到齐"),
        "倒数第二行应为到齐行：{:?}",
        &lines[n - 2..]
    );
    assert_eq!(lines[n - 1], "img_stop", "段体须以 img_stop 收尾");
    // 到齐行之前恰 1 处顶层 `img_stop` 行（img_fail 体内嵌套调用）——到齐行
    // 之后首个 `img_stop` 即真源 :746 收尾，终点不会越过它吞入标准流 else 臂。
    let before = lines[..n - 2].iter().filter(|l| l.trim() == "img_stop").count();
    assert_eq!(before, 1, "到齐行之前 img_stop 行数（img_fail 体内嵌套）：{leg}");
}

/// oracle：真源段体真跑。`work`/`qemu`/`fw`/`image_file` 入参化（真源段体
/// 零改写——`WORK`/`IMAGE_FILE`/`N_BARE` 以 shell 变量前置赋值、`TMPDIR` 以
/// env 注入；`img_stop`/`assert_marker` 函数体逐字前置注入，`img_fail` 随
/// 段体自带）；`sleep` 函数替身只接管轮询 `sleep 2`（holder 的 `sleep N`
/// 走 `command sleep` 真睡——holder 语义须在席，否则写端秒关致 QEMU 读端
/// `<` 永久阻塞）。返回 (stdout, stderr, rc, img-serial.log 文本, fifo 残留数)。
fn run_oracle(
    work: &Path,
    qemu: &str,
    fw: &str,
    entries_tsv: &str,
    image_file: &str,
    tmp: &Path,
) -> (String, String, Option<i32>, String, usize) {
    std::fs::create_dir_all(work).unwrap();
    std::fs::create_dir_all(tmp).unwrap();
    std::fs::write(work.join("entries.tsv"), entries_tsv).unwrap();
    std::fs::write(work.join("image.img"), b"img").unwrap();
    let script = format!(
        "set -u\n\
         sleep() {{ case \"${{1:-}}\" in 2) :;; *) command sleep \"$@\";; esac; }}\n\
         date() {{ echo 0; }}\n\
         {img_stop}\n\
         {assert_marker}\n\
         {banner_re}\n\
         {kpc}\n\
         IMG_EFI_FIXED=({efi_fixed})\n\
         IMG_EFI_ERE=({efi_ere})\n\
         IMG_CONT_MARKERS=({cont})\n\
         WORK=\"{work}\"\n\
         IMAGE_FILE=\"{image}\"\n\
         N_BARE={n_bare}\n\
         IMG_LOG=\"$WORK/img-serial.log\"\n\
         CORPUS=\"$IMG_LOG\"\n\
         TMPDIR=\"{tmp}\"\n\
         {leg}\n\
         exit 0\n",
        work = work.display(),
        image = image_file,
        tmp = tmp.display(),
        img_stop = fn_body("img_stop"),
        assert_marker = fn_body("assert_marker"),
        kpc = markers_fn_body("kernel_panic_check"),
        banner_re = markers_var("BANNER_FORM_RE"),
        efi_fixed = IMG_EFI_FIXED.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        efi_ere = IMG_EFI_ERE.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        cont = IMG_CONT_MARKERS.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        n_bare = entries_tsv.lines().filter(|l| l.starts_with("MARK\tbare\t")).count(),
        leg = oracle_image_leg(),
    );
    let _ = std::fs::write(work.join("oracle.sh"), &script);
    let o = Command::new("bash")
        .arg(&work.join("oracle.sh"))
        .stdin(std::process::Stdio::null())
        .env("PATH", format!("{}:/usr/bin:/bin", Path::new(qemu).parent().unwrap().display()))
        .env("AAVMF_CODE", fw)
        .env("BCTS_IMG_DEADLINE", "1")
        .output()
        .expect("spawn bash oracle");
    let log = std::fs::read_to_string(work.join("img-serial.log")).unwrap_or_default();
    let fifos = std::fs::read_dir(tmp)
        .map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("berryos-bcts-img-fifo")).count())
        .unwrap_or(0);
    (
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code(),
        log,
        fifos,
    )
}

/// 镜像侧：`run_image_exec` 同入参真跑（stub QEMU + 零间隔时钟）。
fn run_mirror(work: &Path, qemu: &str, fw: &str, o: &LoadOutcome, image_file: &str, tmp: &Path) -> (bctsrun::imgexec::ImageExecOutcome, usize) {
    std::fs::create_dir_all(work).unwrap();
    std::fs::create_dir_all(tmp).unwrap();
    std::fs::write(work.join("image.img"), b"img").unwrap();
    let clock = Arc::new(FakeClock { t: AtomicU64::new(0) });
    let inp = ImageExecInput {
        qemu_bin: qemu,
        fw_code: fw,
        image_file,
        img_deadline: 1,
        work,
        fifo_base: tmp,
        outcome: o,
    };
    let r = run_image_exec(&inp, &format!("{}:/usr/bin:/bin", Path::new(qemu).parent().unwrap().display()), clock.as_ref());
    let fifos = std::fs::read_dir(tmp)
        .map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("berryos-bcts-img-fifo")).count())
        .unwrap_or(0);
    (r, fifos)
}

#[test]
fn complete_leg_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-ok");
    let (rows, tsv) = synth_entries();
    let log = synth_log();
    let qemu = write_stub_qemu(&dir.join("bin"), &log, "sleep");
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");

    // oracle 的 TMPDIR 须先在席——mktemp 回落 /tmp 时 fifo 计数面失真。
    std::fs::create_dir_all(dir.join("t-oracle")).unwrap();
    let (o_out, o_err, o_rc, o_log, o_fifos) = run_oracle(
        &dir.join("w-oracle"),
        &qemu.to_string_lossy(),
        &fw.to_string_lossy(),
        &tsv,
        &image.to_string_lossy(),
        &dir.join("t-oracle"),
    );
    assert_eq!(o_rc, Some(0), "oracle rc: {o_err}");
    assert_eq!(o_err, "", "oracle stderr 应为空");
    let (m, m_fifos) = run_mirror(&dir.join("w-mirror"), &qemu.to_string_lossy(), &fw.to_string_lossy(), &synth_outcome(&rows), &image.to_string_lossy(), &dir.join("t-mirror"));

    // ① stdout：启动回显行 + 到齐行（IMAGE_FILE 路径入参化两侧同串）。
    let o_lines: Vec<&str> = o_out.lines().collect();
    let m_lines: Vec<&str> = m.stdout.iter().map(|s| s.as_str()).collect();
    assert_eq!(o_lines.len(), 2, "oracle stdout 行数：{o_out:?}");
    assert_eq!(m_lines.len(), 2, "mirror stdout 行数：{:?}", m.stdout);
    assert_eq!(o_lines[0], m_lines[0], "启动回显行");
    // 到齐行真源带 `${N_BARE}`——镜像取 outcome.n_bare，同值。
    assert_eq!(o_lines[1], m_lines[1], "到齐行");
    assert!(o_lines[1].contains("bare 相 2"), "N_BARE 插值：{}", o_lines[1]);
    // ② stderr / ③ rc。
    assert_eq!(m.stderr, Vec::<String>::new(), "mirror stderr 应为空");
    assert_eq!(m.code, 0);
    // ④ img-serial.log 字节全等。
    assert_eq!(o_log, m.log, "img-serial.log");
    // ⑤ vars.fd 64MiB 0xFF 两侧同形；fifo：镜像到齐后已清（stop）= 0 残留；
    // oracle 侧段体已含 :746 `img_stop`（QEMU/holder 均已杀净）但真源
    // `img_stop` 不删 fifo、残件留 TMPDIR ≥1——形状断言。
    let ov = std::fs::read(dir.join("w-oracle").join(IMG_VARS_FD)).unwrap();
    let mv = std::fs::read(dir.join("w-mirror").join(IMG_VARS_FD)).unwrap();
    assert_eq!(ov.len(), VARS_FD_BYTES);
    assert_eq!(mv, ov, "vars.fd 字节");
    assert!(ov.iter().all(|b| *b == 0xFF));
    assert!(o_fifos >= 1, "oracle fifo 应残留 TMPDIR（真源不清）");
    assert_eq!(m_fifos, 0, "镜像 fifo 到齐后应清");
    // 镜像日志文件名 = 真源词面。
    assert!(dir.join("w-mirror").join(IMG_SERIAL_LOG).is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn qemu_exited_leg_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-exit");
    let (rows, tsv) = synth_entries();
    // stub 写不全日志（缺 bare 自定标记 + banner）后 exit 7 → 两侧 kill -0
    // 探死走「QEMU 提前退出」拒面。
    let log = {
        let mut s = String::new();
        for m in IMG_EFI_FIXED {
            s.push_str(m);
            s.push('\n');
        }
        s.push_str("partial boot line 1\npartial boot line 2\n");
        s
    };
    let qemu = write_stub_qemu(&dir.join("bin"), &log, "exit");
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");

    let (o_out, o_err, o_rc, o_log, _) = run_oracle(
        &dir.join("w-oracle"),
        &qemu.to_string_lossy(),
        &fw.to_string_lossy(),
        &tsv,
        &image.to_string_lossy(),
        &dir.join("t-oracle"),
    );
    let (m, _) = run_mirror(&dir.join("w-mirror"), &qemu.to_string_lossy(), &fw.to_string_lossy(), &synth_outcome(&rows), &image.to_string_lossy(), &dir.join("t-mirror"));

    assert_eq!(o_rc, Some(1), "oracle rc: {o_err}");
    assert_eq!(m.code, 1);
    // stdout = 启动回显行单行（到齐行不发）。
    assert_eq!(o_out.lines().count(), 1);
    assert_eq!(m.stdout.len(), 1);
    assert_eq!(o_out.lines().next().unwrap(), m.stdout[0]);
    // stderr 三段：FAIL 行（含 tail -5 | tr 尾）→ 分隔行 → tail -40。
    let o_errl: Vec<&str> = o_err.lines().collect();
    assert_eq!(m.stderr.len(), o_errl.len(), "stderr 行数\noracle: {o_err:?}\nmirror: {:?}", m.stderr);
    assert_eq!(m.stderr[0], o_errl[0], "FAIL 行（tail -5 尾串）");
    // 分隔行含各自 `$WORK/img-serial.log` 路径（两侧现场目录必异——形钉：
    // 前缀 + `img-serial.log）----` 后缀；全角右括号 `）` 是真源词面）。
    for (l, tag) in [(o_errl[1].to_string(), "oracle"), (m.stderr[1].clone(), "mirror")] {
        assert!(l.starts_with("---- 镜像腿串口日志尾部（") && l.ends_with("img-serial.log）----"), "[{tag}] 分隔行形：{l}");
    }
    assert_eq!(m.stderr[2..], o_errl[2..], "tail -40 段");
    // FAIL 行尾 = `tail -5` 尾——stub 日志共 6 行（EFI 固定串 4 + partial 2），
    // tail -5 取后 5 = 固定串末三行 + partial 两行（两侧同 `tail -5` 算法
    // 全等，此钉后缀段足以证 partial 两行进尾）。
    assert!(o_errl[0].contains("日志尾部：") && o_errl[0].ends_with(" partial boot line 1 partial boot line 2 "), "{}", o_errl[0]);
    assert_eq!(o_log, m.log);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 同一条 bash 律的存量不忠实（2026-12-03 实抓）：真源「QEMU 提前退出」文案尾是
/// `$(tail -5 | tr '\n' ' ')`——命令替换丢 NUL；镜像 `tail5_joined` 原先把 NUL 留在
/// FAIL 行里。串口尾部夹 NUL 的日志上两侧 FAIL 行逐字同才算忠实（`tail -40` 段是真源
/// 直出 stderr，不经命令替换，NUL 两侧都留）。
#[test]
fn qemu_exited_leg_parity_nul_noise() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-exit-nul");
    let (rows, tsv) = synth_entries();
    let mut log = String::new();
    for m in IMG_EFI_FIXED {
        log.push_str(m);
        log.push('\n');
    }
    // NUL 不能走 `write_stub_qemu` 的 heredoc（脚本文件里嵌的 NUL 进不了日志——首版
    // 就是这样成了空测，被下面的字节自检抓红）：stub 以 `printf '\0'` 真写进串口日志。
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let qemu = dir.join("bin").join("qemu-system-aarch64");
    std::fs::write(
        &qemu,
        format!(
            "#!/bin/bash\ncat <<'EOF'\n{log}EOF\nprintf 'partial\\0\\0 line 1\\npartial\\0 line 2\\n'\nexit 7\n",
            log = log
        ),
    )
    .unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&qemu).status();
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");
    let (o_out, o_err, o_rc, o_log, _) = run_oracle(
        &dir.join("w-oracle"),
        &qemu.to_string_lossy(),
        &fw.to_string_lossy(),
        &tsv,
        &image.to_string_lossy(),
        &dir.join("t-oracle"),
    );
    let (m, _) = run_mirror(&dir.join("w-mirror"), &qemu.to_string_lossy(), &fw.to_string_lossy(), &synth_outcome(&rows), &image.to_string_lossy(), &dir.join("t-mirror"));
    assert_eq!(o_rc, Some(1));
    assert_eq!(m.code, 1);
    assert_eq!(o_out.lines().count(), 1);
    assert_eq!(m.stdout.len(), 1);
    // bash 5.x 的命令替换遇 NUL 会往 stderr 打一行本地化警告（解释器噪声，先于 FAIL 行；
    // 3.2 不打）——只比较 FAIL 行本体与 `tail -40` 段。
    let o_fail = o_err.lines().find(|l| l.starts_with("bcts: FAIL: ")).expect("oracle 应有 FAIL 行");
    assert_eq!(m.stderr[0], o_fail, "FAIL 行逐字同（NUL 已丢）");
    assert!(!o_fail.contains('\0') && !m.stderr[0].contains('\0'), "FAIL 行不应含 NUL");
    let o_tail: Vec<&str> = o_err
        .lines()
        .filter(|l| !l.starts_with("bcts: FAIL: ") && !l.starts_with("---- ") && !l.contains("command substitution"))
        .collect();
    assert_eq!(m.stderr[2..], o_tail[..], "tail -40 段（NUL 两侧都留）");
    // 字节自检：两侧串口日志里确实有 NUL（否则本测试是空测），且 `tail -40` 段里带着它。
    assert!(o_log.contains('\0') && m.log.contains('\0'), "串口日志应含 NUL：oracle={} mirror={}", o_log.contains('\0'), m.log.contains('\0'));
    assert!(o_tail.iter().any(|l| l.contains('\0')) && m.stderr[2..].iter().any(|l| l.contains('\0')), "tail -40 段两侧都应带 NUL");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn banner_gate_leg_mirror_only() {
    // 到齐但 banner 形态缺 → 十刀 banner_gate 拒 → img_fail 三段退 1
    // （oracle 须真等 deadline 才到 banner 门？否：到齐即到门——但合成
    // 「到齐 + 坏 banner」两侧同可构造；此处只钉镜像侧文案三段形，
    // oracle 侧对拍归 complete 腿已覆盖段序）。
    let dir = claim_dir("imgexec-banner");
    let (rows, _tsv) = synth_entries();
    let mut log = synth_log();
    log = log.replace("BerryOS boot 0.1.2 (abc1234 rustc1.80 dbg)", "BerryOS boot (garbled)");
    let qemu = write_stub_qemu(&dir.join("bin"), &log, "sleep");
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let (m, _) = run_mirror(&dir.join("w"), &qemu.to_string_lossy(), &fw.to_string_lossy(), &synth_outcome(&rows), &dir.join("image.img").to_string_lossy(), &dir.join("t"));
    assert_eq!(m.code, 1);
    assert_eq!(m.stdout.len(), 1);
    assert_eq!(m.stderr.len(), 2 + m.log.lines().count(), "FAIL + 分隔 + tail-40 全文");
    assert_eq!(m.stderr[0], "bcts: FAIL: boot banner 形态缺（G-ver-2；正则 = smoke-image.sh 同款）：BerryOS boot (garbled)");
    assert!(m.stderr[1].starts_with("---- 镜像腿串口日志尾部（"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// 内核停机行即时哨对拍：真源轮询环里 `kill -0` 探活之后调见行即红助手
/// `kernel_panic_check "镜像腿轮询环" "$IMG_LOG" img_fail`，镜像
/// `imgexec::run_image_exec` 在同一点调助手镜像。对拍三腿——panic 早发（标记
/// 永不到齐，原先要等满 `IMG_DEADLINE` 才红、报的还是「未到齐」）、`-> fatal,
/// halt` 异常停机行、标记全到齐但同一份日志里夹着 panic 行（环内那处先见到
/// 即红——两侧同一圈序）。stderr 三段逐行对：FAIL 行（相名、致命行数、摘录）、
/// 分隔行（含各自现场路径，形钉）、tail -40 段。
/// 停机行由哪一处调用判红。标记到不齐的形（panic 早发、异常停机行）只可能是环内
/// 那处；标记与停机行同在一份日志里的形两处都可能——轮询一圈里助手的计数 grep
/// 与标记 grep 各开各的文件，停机行恰在两者之间落盘时这一圈照样到齐出环，由出环
/// 后那处判红。真跑里这就是时序的函数（两处都红得即时），对拍时把相名模糊掉比。
#[derive(PartialEq, Clone, Copy)]
enum Where {
    InLoop,
    Either,
}

/// 把 FAIL 行里的相名换成占位（两处调用的文案只差相名）。
fn blur_label(line: &str) -> String {
    line.replacen(&format!("（{PANIC_LABEL_IN_LOOP}，致命行"), "（<相名>，致命行", 1)
        .replacen(&format!("（{PANIC_LABEL_AFTER_LOOP}，致命行"), "（<相名>，致命行", 1)
}

fn fatal_parity(dir: &std::path::Path, tag: &str, log: &str, expect: Where) {
    let (rows, tsv) = synth_entries();
    // 停机行后面还有断言依赖的行（摘录的后两行、tail -40 段）——日志原子发布。
    let body = format!("cat <<'EOF'\n{log}EOF\n");
    let qemu_o = write_publishing_stub(&dir.join("bin-o"), &dir.join("w-oracle").join(IMG_SERIAL_LOG), &body);
    let qemu_m = write_publishing_stub(&dir.join("bin-m"), &dir.join("w-mirror").join(IMG_SERIAL_LOG), &body);
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");
    let (o_out, o_err, o_rc, o_log, _) = run_oracle(
        &dir.join("w-oracle"),
        &qemu_o.to_string_lossy(),
        &fw.to_string_lossy(),
        &tsv,
        &image.to_string_lossy(),
        &dir.join("t-oracle"),
    );
    let (m, _) = run_mirror(
        &dir.join("w-mirror"),
        &qemu_m.to_string_lossy(),
        &fw.to_string_lossy(),
        &synth_outcome(&rows),
        &image.to_string_lossy(),
        &dir.join("t-mirror"),
    );
    let head = |label: &str| format!("bcts: FAIL: 内核停机（{label}，致命行 1 处）：");
    assert_eq!(o_rc, Some(1), "[{tag}] oracle rc: {o_err}");
    assert_eq!(m.code, 1, "[{tag}] mirror rc");
    assert_eq!(o_out.lines().count(), 1, "[{tag}] oracle 只发启动回显行");
    assert_eq!(m.stdout.len(), 1, "[{tag}] mirror 只发启动回显行");
    let o_errl: Vec<&str> = o_err.lines().collect();
    assert_eq!(m.stderr.len(), o_errl.len(), "[{tag}] stderr 行数\noracle: {o_err:?}\nmirror: {:?}", m.stderr);
    match expect {
        Where::InLoop => {
            assert_eq!(m.stderr[0], o_errl[0], "[{tag}] FAIL 行逐字同");
            assert!(o_errl[0].starts_with(&head(PANIC_LABEL_IN_LOOP)), "[{tag}] FAIL 行形（应环内那处）：{}", o_errl[0]);
        }
        Where::Either => {
            for (side, l) in [("oracle", o_errl[0]), ("mirror", &m.stderr[0])] {
                assert!(
                    l.starts_with(&head(PANIC_LABEL_IN_LOOP)) || l.starts_with(&head(PANIC_LABEL_AFTER_LOOP)),
                    "[{tag}] {side} FAIL 行形（相名应是两处之一）：{l}"
                );
            }
            assert_eq!(blur_label(&m.stderr[0]), blur_label(o_errl[0]), "[{tag}] FAIL 行除相名外逐字同");
        }
    }
    assert!(o_errl[0].contains("KERNEL PANIC") || o_errl[0].contains("-> fatal, halt"), "[{tag}] 带出停机行：{}", o_errl[0]);
    assert_eq!(m.stderr[2..], o_errl[2..], "[{tag}] tail -40 段");
    assert_eq!(o_log, m.log, "[{tag}] 串口日志字节全等");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn kernel_panic_early_leg_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-panic-early");
    // panic 落在 EFI 固定串之后、接续标记之前：标记永不到齐——旧写法等到
    // IMG_DEADLINE 才报「未到齐」，现在见行即红（两侧 BCTS_IMG_DEADLINE=1、
    // 镜像 img_deadline=1，但两侧轮询零间隔，红在第一圈）。
    let mut log = String::new();
    for m in IMG_EFI_FIXED {
        log.push_str(m);
        log.push('\n');
    }
    log.push_str("KERNEL PANIC;  at kernel/src/main.rs:5496:9; ai_demo: injected\n位置行 a\n消息行 b\n");
    fatal_parity(&dir, "early", &log, Where::InLoop);
}

#[test]
fn kernel_fatal_halt_leg_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-fatal-halt");
    let mut log = String::new();
    for m in IMG_EFI_FIXED {
        log.push_str(m);
        log.push('\n');
    }
    log.push_str("some intermediate line\n-> fatal, halt\n");
    fatal_parity(&dir, "halt", &log, Where::InLoop);
}

#[test]
fn kernel_panic_after_markers_leg_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-panic-after");
    // 标记全到齐、同一份日志尾部夹一条 panic 行（多核上他核续跑的形）：环内那处
    // 或出环后那处判红，看停机行落在那一圈的哪一步（见 `Where`）——两侧红得都
    // 即时，文案除相名外逐字同。
    let mut log = synth_log();
    log.push_str("KERNEL PANIC;  at kernel/src/sched.rs:99:1; TLDUEL\n位置行 c\n消息行 d\n");
    fatal_parity(&dir, "after", &log, Where::Either);
}

struct PostLoopInjectClock {
    log_path: PathBuf,
    payload: String,
    fired: std::sync::atomic::AtomicBool,
}

impl Clock for PostLoopInjectClock {
    fn now_secs(&self) -> u64 {
        0
    }
    fn sleep_tick(&self) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    fn after_complete_snapshot(&self) {
        if !self.fired.swap(true, Ordering::SeqCst) {
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&self.log_path) {
                let _ = f.write_all(self.payload.as_bytes());
            }
        }
    }
}

/// 专门钉「出环后那处」的牙：标记在最后一圈判到齐后、出环后那次助手调用前恰巧
/// 落入一条 panic 行（标记到齐与停机行落盘在同一秒的窄窗）。oracle 侧用 `grep`
/// 函数替身在 `BOOT-DONE`（最后一条 bare 标记）首次命中时往 `$IMG_LOG` 追加停机
/// 行；镜像侧用 `Clock::after_complete_snapshot` 在同一点追加同一三行——拿掉任何
/// 一侧的出环后那处调用都会让本测试直接红。
///
/// 时序坑（首版实抓）：oracle 一圈要起二十多个 `grep` 进程（约 20 ms），stub 落盘
/// 的时刻会随机落在某一圈中间——那一圈里排在前面的固定标记还没看到日志、排在
/// 后面的 `BOOT-DONE` 却看到了，于是提前注入，下一圈被**环内**那处先咬到（文案走
/// 错臂、测试假红）。所以替身在每次助手的计数调用（`grep -acE`）之前先等日志末行
/// 落盘：保证同一圈里的标记 grep 看到的是同一份完整日志，注入必落在「环内那处
/// 已过、出环后那处未查」这一处，确定性可达。
#[test]
fn kernel_panic_post_loop_race_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-panic-postloop");
    let (rows, tsv) = synth_entries();
    let base_log = synth_log();
    let tail_panic = "KERNEL PANIC;  at kernel/src/sched.rs:99:1; post-loop-race\n位置行 e\n消息行 f\n";
    let qemu = write_stub_qemu(&dir.join("bin"), &base_log, "sleep");
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");

    // 1) bash oracle：在 `BOOT-DONE` 首次命中时往 `$IMG_LOG` 追加 tail_panic（恰在环内那处已过、出环后那处未查之间）。
    let o_work = dir.join("w-oracle");
    let o_tmp = dir.join("t-oracle");
    std::fs::create_dir_all(&o_work).unwrap();
    std::fs::create_dir_all(&o_tmp).unwrap();
    std::fs::write(o_work.join("entries.tsv"), &tsv).unwrap();
    std::fs::write(o_work.join("image.img"), b"img").unwrap();
    let script = format!(
        "set -u\n\
         _INJECTED=0\n\
         _LAST='BerryOS boot 0.1.2 (abc1234 rustc1.80 dbg)'\n\
         grep() {{\n\
           if [ \"${{1:-}}\" = \"-acE\" ]; then\n\
             while ! command grep -qF \"$_LAST\" \"$IMG_LOG\" 2>/dev/null; do command sleep 0.01; done\n\
           fi\n\
           command grep \"$@\"\n\
           local _rc=$?\n\
           if [ $_rc -eq 0 ] && [ $_INJECTED -eq 0 ] && [ \"${{2:-}}\" = \"BOOT-DONE\" ]; then\n\
             _INJECTED=1\n\
             printf '%s' {tail_q} >> \"$IMG_LOG\"\n\
           fi\n\
           return $_rc\n\
         }}\n\
         sleep() {{ case \"${{1:-}}\" in 2) :;; *) command sleep \"$@\";; esac; }}\n\
         date() {{ echo 0; }}\n\
         {img_stop}\n\
         {assert_marker}\n\
         {banner_re}\n\
         {kpc}\n\
         IMG_EFI_FIXED=({efi_fixed})\n\
         IMG_EFI_ERE=({efi_ere})\n\
         IMG_CONT_MARKERS=({cont})\n\
         WORK=\"{work}\"\n\
         IMAGE_FILE=\"{image}\"\n\
         N_BARE={n_bare}\n\
         IMG_LOG=\"$WORK/img-serial.log\"\n\
         CORPUS=\"$IMG_LOG\"\n\
         TMPDIR=\"{tmp}\"\n\
         {leg}\n\
         exit 0\n",
        tail_q = format!("'{}'", tail_panic.replace('\'', "'\\''")),
        work = o_work.display(),
        image = image.display(),
        tmp = o_tmp.display(),
        img_stop = fn_body("img_stop"),
        assert_marker = fn_body("assert_marker"),
        kpc = markers_fn_body("kernel_panic_check"),
        banner_re = markers_var("BANNER_FORM_RE"),
        efi_fixed = IMG_EFI_FIXED.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        efi_ere = IMG_EFI_ERE.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        cont = IMG_CONT_MARKERS.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        n_bare = tsv.lines().filter(|l| l.starts_with("MARK\tbare\t")).count(),
        leg = oracle_image_leg(),
    );
    std::fs::write(o_work.join("oracle.sh"), &script).unwrap();
    let o = Command::new("bash")
        .arg(o_work.join("oracle.sh"))
        .stdin(std::process::Stdio::null())
        .env("PATH", format!("{}:/usr/bin:/bin", qemu.parent().unwrap().display()))
        .env("AAVMF_CODE", &fw)
        .env("BCTS_IMG_DEADLINE", "1")
        .output()
        .expect("spawn bash oracle");
    let o_err = String::from_utf8_lossy(&o.stderr).into_owned();
    let o_log = std::fs::read_to_string(o_work.join("img-serial.log")).unwrap_or_default();

    // 2) Rust mirror：经 PostLoopInjectClock::after_complete_snapshot 注入同一三行。
    let m_work = dir.join("w-mirror");
    let m_tmp = dir.join("t-mirror");
    std::fs::create_dir_all(&m_work).unwrap();
    std::fs::create_dir_all(&m_tmp).unwrap();
    std::fs::write(m_work.join("image.img"), b"img").unwrap();
    let clock = PostLoopInjectClock {
        log_path: m_work.join(IMG_SERIAL_LOG),
        payload: tail_panic.to_string(),
        fired: std::sync::atomic::AtomicBool::new(false),
    };
    let o_load = synth_outcome(&rows);
    let m = run_image_exec(
        &ImageExecInput {
            qemu_bin: &qemu.to_string_lossy(),
            fw_code: &fw.to_string_lossy(),
            image_file: &image.to_string_lossy(),
            img_deadline: 1,
            work: &m_work,
            fifo_base: &m_tmp,
            outcome: &o_load,
        },
        &format!("{}:/usr/bin:/bin", qemu.parent().unwrap().display()),
        &clock,
    );

    assert_eq!(o.status.code(), Some(1), "oracle rc: {o_err}");
    assert_eq!(m.code, 1, "mirror rc: {:?}", m.stderr);
    let o_errl: Vec<&str> = o_err.lines().collect();
    assert_eq!(m.stderr.len(), o_errl.len(), "stderr 行数\noracle: {o_err:?}\nmirror: {:?}", m.stderr);
    assert_eq!(m.stderr[0], o_errl[0], "post-loop FAIL 行逐字同");
    assert!(
        o_errl[0].starts_with(&format!("bcts: FAIL: 内核停机（{PANIC_LABEL_AFTER_LOOP}，致命行 1 处）：KERNEL PANIC;")),
        "应走出环后那处的文案：{}",
        o_errl[0]
    );
    assert_eq!(m.stderr[2..], o_errl[2..], "tail -40 段");
    assert_eq!(o_log, m.log, "串口日志字节全等");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 判读串的两个标志在真跑的腿上各有一牙（stub QEMU 真把 NUL 写进串口日志——heredoc
/// 带不进 NUL，见 `qemu_exited_leg_parity_nul_noise`）：`-a` 让夹 NUL 的日志照按
/// 文本判（没有 `-a` 时 grep 报「Binary file matches」而不是行）；摘录只取首个命中
/// 行起的 三行，后面的第二处命中进不了摘录、但计入致命行数。日志形照真件：NUL
/// 夹在命中行里，panic 处理器三行之后是别的核续打的行。两侧 FAIL 行逐字同，另钉
/// 字面（防两侧同错）。
#[test]
fn kernel_panic_nul_noise_two_hits_leg_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-panic-nul-twohits");
    let (rows, tsv) = synth_entries();
    let mut head = String::new();
    for m in IMG_EFI_FIXED {
        head.push_str(m);
        head.push('\n');
    }
    // 第二处命中排在 panic 三行之后——断言依赖它已在席，日志原子发布（直接写 stdout
    // 时镜像读到过「致命行 1 处」：第二处命中还没落盘）。
    let body = format!(
        "cat <<'EOF'\n{head}EOF\nprintf 'partial\\0\\0 line 1\\n\\0\\0KERNEL PANIC\\0\\n  at kernel/src/main.rs:9:9\\n  noise hit\\nfiller 1\\nfiller 2\\nfiller 3\\nfiller 4\\n-> fatal, halt\\n'\n"
    );
    let qemu_o = write_publishing_stub(&dir.join("bin-o"), &dir.join("w-oracle").join(IMG_SERIAL_LOG), &body);
    let qemu_m = write_publishing_stub(&dir.join("bin-m"), &dir.join("w-mirror").join(IMG_SERIAL_LOG), &body);
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");

    let (o_out, o_err, o_rc, o_log, _) = run_oracle(
        &dir.join("w-oracle"),
        &qemu_o.to_string_lossy(),
        &fw.to_string_lossy(),
        &tsv,
        &image.to_string_lossy(),
        &dir.join("t-oracle"),
    );
    let (m, _) = run_mirror(&dir.join("w-mirror"), &qemu_m.to_string_lossy(), &fw.to_string_lossy(), &synth_outcome(&rows), &image.to_string_lossy(), &dir.join("t-mirror"));

    assert_eq!(o_rc, Some(1), "oracle rc: {o_err}");
    assert_eq!(m.code, 1);
    assert_eq!(o_out.lines().count(), 1);
    assert_eq!(m.stdout.len(), 1);
    // 字节自检：日志里确实有 NUL、确实两处命中（否则本测试是空测）。
    assert!(o_log.contains('\0') && m.log.contains('\0'), "串口日志应含 NUL");
    assert_eq!(panic_line_count(&o_log), 2, "{o_log:?}");
    let want = format!("bcts: FAIL: 内核停机（{PANIC_LABEL_IN_LOOP}，致命行 2 处）：KERNEL PANIC;  at kernel/src/main.rs:9:9;  noise hit;");
    let o_errl: Vec<&str> = o_err.lines().collect();
    assert_eq!(o_errl[0], want, "oracle FAIL 行字面");
    assert_eq!(m.stderr[0], want, "mirror FAIL 行字面");
    assert!(!m.stderr[0].contains('\0'), "FAIL 行不应含 NUL");
    // stderr 三段逐行对（分隔行含各自现场路径，形钉）。
    assert_eq!(m.stderr.len(), o_errl.len(), "stderr 行数\noracle: {o_err:?}\nmirror: {:?}", m.stderr);
    assert!(o_errl[1].starts_with("---- 镜像腿串口日志尾部（") && m.stderr[1].starts_with("---- 镜像腿串口日志尾部（"));
    assert_eq!(m.stderr[2..], o_errl[2..], "tail -40 段（NUL 两侧都留）");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 「日志读不出」那一面在真跑的腿上两侧同归：stub 写完残缺日志后把自己的串口日志
/// 改成不可读——助手数不出来即红（无从判起不得当零次放行），相名 = 环内那处。
/// 已知的唯一差异：真源 `img_fail` 里的 `tail -40` 读不了那个文件，会往 stderr 多
/// 打一行 tail 的报错；镜像的 tail 段为空——本测试只钉「FAIL 行 + 分隔行」两行同、
/// 镜像恰两行。根用户下 `chmod 000` 挡不住读，夹具不成立：stub 自查后以 9 退，
/// 两侧走「QEMU 提前退出」拒面，下面的 FAIL 行断言即红（不挂死、不假绿）。
#[test]
fn kernel_panic_log_unreadable_leg_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-panic-unreadable");
    let (rows, tsv) = synth_entries();
    let mut head = String::new();
    for m in IMG_EFI_FIXED {
        head.push_str(m);
        head.push('\n');
    }
    let stub = |side: &str| -> PathBuf {
        let log_path = dir.join(format!("w-{side}")).join("img-serial.log");
        let bin = dir.join(format!("bin-{side}")).join("qemu-system-aarch64");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(
            &bin,
            format!(
                "#!/bin/bash\ncat <<'EOF'\n{head}EOF\n\
                 chmod 000 '{lp}'\n\
                 if [ -r '{lp}' ]; then exit 9; fi\n\
                 exec sleep 30\n",
                lp = log_path.display()
            ),
        )
        .unwrap();
        let _ = Command::new("chmod").arg("+x").arg(&bin).status();
        bin
    };
    let qemu_o = stub("oracle");
    let qemu_m = stub("mirror");
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");

    let o_work = dir.join("w-oracle");
    let (o_out, o_err, o_rc, _, _) = run_oracle(&o_work, &qemu_o.to_string_lossy(), &fw.to_string_lossy(), &tsv, &image.to_string_lossy(), &dir.join("t-oracle"));
    let m_work = dir.join("w-mirror");
    let (m, _) = run_mirror(&m_work, &qemu_m.to_string_lossy(), &fw.to_string_lossy(), &synth_outcome(&rows), &image.to_string_lossy(), &dir.join("t-mirror"));
    // 收尾：恢复可读，现场才好清。
    for side in ["oracle", "mirror"] {
        let _ = Command::new("chmod").arg("644").arg(dir.join(format!("w-{side}")).join("img-serial.log")).status();
    }

    assert_eq!(o_rc, Some(1), "oracle rc: {o_err}");
    assert_eq!(m.code, 1, "mirror rc: {:?}", m.stderr);
    assert_eq!(o_out.lines().count(), 1);
    assert_eq!(m.stdout.len(), 1);
    let want = |work: &Path| format!("bcts: FAIL: 内核停机行无从判起（{PANIC_LABEL_IN_LOOP}——串口日志缺席或读失败：{}/img-serial.log）", work.display());
    let o_errl: Vec<&str> = o_err.lines().collect();
    let o_fail = o_errl.iter().position(|l| l.starts_with("bcts: FAIL: ")).expect("oracle 应有 FAIL 行");
    assert_eq!(o_errl[o_fail], want(&o_work), "oracle FAIL 行");
    assert_eq!(m.stderr[0], want(&m_work), "mirror FAIL 行");
    // oracle 的 FAIL 行之前至多几行标记 grep 的读失败（stub 的 chmod 恰落在某一圈的
    // 标记 grep 中间时才有——那一圈里排在后面的标记 grep 读不了日志；下一圈助手先
    // 判红）。除这一种行之外不许有别的：助手的计数 grep 自己的报错被 `2>/dev/null`
    // 吞了，出现即说明拒面走的不是「无从判起」。
    for l in &o_errl[..o_fail] {
        assert!(l.contains("img-serial.log") && l.contains("denied"), "oracle FAIL 行前有意外的 stderr 行：{o_err:?}");
    }
    assert!(o_errl[o_fail + 1].starts_with("---- 镜像腿串口日志尾部（"), "oracle FAIL 行之后应为分隔行：{o_err:?}");
    assert!(m.stderr[1].starts_with("---- 镜像腿串口日志尾部（"), "{:?}", m.stderr);
    assert_eq!(m.stderr.len(), 2, "镜像 tail 段应为空：{:?}", m.stderr);
    // oracle 分隔行之后 = tail 的报错（真源 `tail -40` 读不了那个文件）。
    assert!(o_errl.len() >= o_fail + 3 && o_errl[o_fail + 2].contains("img-serial.log"), "oracle 应带 tail 报错行：{o_err:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// 判红后的次序与停法（2026-12-03 镜像腿真靴实抓补）：真源 `img_fail` 先 `img_stop`
/// ——`kill "$IMG_QEMU"` 是 bash 内建，发的是 SIGTERM——QEMU 接了 TERM 走体面收场，
/// 把自己的终止行写进串口日志，然后才 `tail -40`。镜像原先用 `Child::kill`
/// （SIGKILL）且先摘尾后停，`tail -40` 段末少 QEMU 的终止行。stub 收到 TERM 往串口
/// 日志**按路径**追加一行再退（原子发布之后它的 stdout 已是旧的被换掉的件）：两侧
/// tail 段的末行都必须是这一行——换回 SIGKILL、或把停 QEMU 挪到摘尾之后，都红。
#[test]
fn kernel_panic_stop_before_tail_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-panic-stoptail");
    let (rows, tsv) = synth_entries();
    let mut log = String::new();
    for m in IMG_EFI_FIXED {
        log.push_str(m);
        log.push('\n');
    }
    log.push_str("KERNEL PANIC\n  at kernel/src/main.rs:9:9\n  injected\n");
    let stub = |side: &str| -> PathBuf {
        let lp = dir.join(format!("w-{side}")).join(IMG_SERIAL_LOG);
        let bin = dir.join(format!("bin-{side}")).join("qemu-system-aarch64");
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(
            &bin,
            format!(
                "#!/bin/bash\ntrap 'printf \"stub-qemu: SIGTERM\\n\" >> \"{lp}\"; exit 0' TERM\n\
                 _pub=$(mktemp \"${{TMPDIR:-/tmp}}/berryos-stub-pub.XXXXXX\")\n\
                 {{\ncat <<'EOF'\n{log}EOF\n}} > \"$_pub\"\nmv -f \"$_pub\" \"{lp}\"\n\
                 while :; do sleep 0.2; done\n",
                lp = lp.display()
            ),
        )
        .unwrap();
        let _ = Command::new("chmod").arg("+x").arg(&bin).status();
        bin
    };
    let qemu_o = stub("oracle");
    let qemu_m = stub("mirror");
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    let image = dir.join("image.img");
    let (o_out, o_err, o_rc, o_log, _) = run_oracle(
        &dir.join("w-oracle"),
        &qemu_o.to_string_lossy(),
        &fw.to_string_lossy(),
        &tsv,
        &image.to_string_lossy(),
        &dir.join("t-oracle"),
    );
    let (m, _) = run_mirror(&dir.join("w-mirror"), &qemu_m.to_string_lossy(), &fw.to_string_lossy(), &synth_outcome(&rows), &image.to_string_lossy(), &dir.join("t-mirror"));

    assert_eq!(o_rc, Some(1), "oracle rc: {o_err}");
    assert_eq!(m.code, 1, "mirror rc: {:?}", m.stderr);
    assert_eq!(o_out.lines().count(), 1);
    assert_eq!(m.stdout.len(), 1);
    let o_errl: Vec<&str> = o_err.lines().collect();
    assert_eq!(m.stderr.len(), o_errl.len(), "stderr 行数\noracle: {o_err:?}\nmirror: {:?}", m.stderr);
    assert_eq!(m.stderr[0], o_errl[0], "FAIL 行逐字同");
    assert!(o_errl[0].starts_with(&format!("bcts: FAIL: 内核停机（{PANIC_LABEL_IN_LOOP}，致命行 1 处）：KERNEL PANIC;")), "{}", o_errl[0]);
    assert_eq!(m.stderr[2..], o_errl[2..], "tail -40 段");
    // 牙：两侧 tail 段末行都是 stub 收到 TERM 后写的那一行。
    let last_o = *o_errl.last().expect("oracle stderr 空");
    let last_m = m.stderr.last().expect("mirror stderr 空");
    assert_eq!(last_o, "stub-qemu: SIGTERM", "oracle tail 段末行：{o_err:?}");
    assert_eq!(last_m, "stub-qemu: SIGTERM", "mirror tail 段末行：{:?}", m.stderr);
    // 串口日志原件两侧同、且带那一行。
    assert!(o_log.ends_with("stub-qemu: SIGTERM\n") && m.log.ends_with("stub-qemu: SIGTERM\n"), "o_log={o_log:?} m.log={:?}", m.log);
    assert_eq!(o_log, m.log, "串口日志字节全等");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn env_guards_parity() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let dir = claim_dir("imgexec-env");
    let (_rows, tsv) = synth_entries();
    let fw = dir.join("code.fd");
    std::fs::write(&fw, b"fw").unwrap();
    // QEMU 缺：PATH 指空目录。
    let empty = dir.join("empty-bin");
    std::fs::create_dir_all(&empty).unwrap();
    let missing_qemu = empty.join("qemu-system-aarch64");
    let o = synth_outcome(&synth_entries().0);
    let clock = FakeClock { t: AtomicU64::new(0) };
    let m = run_image_exec(
        &ImageExecInput {
            qemu_bin: &missing_qemu.to_string_lossy(),
            fw_code: &fw.to_string_lossy(),
            image_file: "/x/img",
            img_deadline: 1,
            work: &dir.join("w1"),
            fifo_base: &dir,
            outcome: &o,
        },
        &format!("{}:/usr/bin:/bin", empty.display()),
        &clock,
    );
    std::fs::create_dir_all(dir.join("w1")).unwrap();
    assert_eq!(m.code, 1);
    assert!(m.stdout.is_empty());
    assert_eq!(m.stderr, vec!["bcts: FAIL: 找不到 ".to_string() + &missing_qemu.to_string_lossy()]);
    // FW 缺：QEMU 在、固件路径不存在。
    let qemu = write_stub_qemu(&dir.join("bin"), "", "sleep");
    let m2 = run_image_exec(
        &ImageExecInput {
            qemu_bin: &qemu.to_string_lossy(),
            fw_code: "/nonexistent/fw.fd",
            image_file: "/x/img",
            img_deadline: 1,
            work: &dir.join("w2"),
            fifo_base: &dir,
            outcome: &o,
        },
        &format!("{}:/usr/bin:/bin", dir.join("bin").display()),
        &clock,
    );
    std::fs::create_dir_all(dir.join("w2")).unwrap();
    assert_eq!(m2.code, 1);
    assert_eq!(
        m2.stderr,
        vec!["bcts: FAIL: AAVMF CODE 固件不存在：/nonexistent/fw.fd（brew 缺省位；CI 经 AAVMF_CODE 环境变量注入——justfile smoke-image 同源）".to_string()]
    );
    let _ = tsv;
    let _ = std::fs::remove_dir_all(&dir);
}
