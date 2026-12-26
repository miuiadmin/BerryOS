//! bctsrun 二十五刀·parity：CLI 收官·镜像腿非 dry 臂粘合面对拍（`pipeline::
//! run_image` vs bash 真跑真源 `tools/bcts-run.sh` 三段体逐字提取拼装——
//! 步③（`GATE_SUMMARY=""` 起至 `[ "$GATE_FAIL" = 0 ] || exit 1`）+ 镜像腿
//! （`QEMU_BIN=` 赋值行起至到齐行**之后首个 `img_stop` 行**止——#778 回修
//! 终点律）+ 步④对账与步⑤（`PASS_N=0` 起至 `exit 0`）。
//!
//! 零真 QEMU：两侧均以 stub QEMU 脚本顶替（写合成串口日志到 stdout → `exec
//! sleep 30` 驻留 / `exit 7`），oracle 侧 `sleep` 函数替身只接管轮询 `sleep 2`
//! + `date(){ echo 0; }` 替身，镜像侧注入零间隔 `Clock`——时钟面不对拍
//! （二十四刀 parity_imgexec 同口径）。前置注入 = `assert_marker` / `sha256_of`
//! / `img_stop` 函数体（真源提取）+ `tools/markers.sh` 的 `kernel_panic_check`
//! 本体（镜像腿段体里两处调的见行即红助手——生产里随镜像腿块顶上的
//! `source "$SCRIPT_DIR/markers.sh"` 进来）+ `IMG_EFI_*`/`IMG_CONT_MARKERS` 三数组 +
//! 合成 `entries.tsv` + `IMG_PR`/`IMG_PR_ANCHOR`（步①②装载段产物——四刀
//! abipr parity 已钉 img_pr_check 对拍，本刀只钉粘合面消费）。
//!
//! 五面对拍：① 退码 + stdout 逐行（结果目录随机段归一）② stderr 逐行 ③
//! `bcts-result.txt` 逐字节（scene 根 / work 路径归一）④ `logs/` 产物名集与
//! 字节（镜像腿单 boot `boot-01.log`）⑤ fifo 残留（真源 mktemp 随机名留在
//! TMPDIR，镜像顺手清——形状断言）。
//!
//! 面域：对拍四面——全过 PASS 退 0（live）/ frozen 态结果包四键（artifact
//! 路径两侧同指缺席件）/ 门禁拒退 1（镜像腿与步④⑤不跑）/ QEMU 提前退出
//! img_fail 退 1（步④⑤不跑——stderr 三段含 `tail -40`）；镜像侧单面钉板
//! ——超时 img_fail 退 1（bare 相缺标记：到齐门严于对账门，「verdict FAIL」
//! 在镜像腿真源结构上不可达；真源超时须真等 deadline 秒且 `missing` 快照取于
//! 触发轮之首——并行负载下快照陈旧 `缺：` 面漂，时钟面**不对拍**，只钉镜像
//! 侧文案形 + 真源模板逐字在位——二十四刀同口径）。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。

use bctsrun::efiboot::{IMG_CONT_MARKERS, IMG_EFI_ERE, IMG_EFI_FIXED};
use bctsrun::imgexec::{Clock, IMG_SERIAL_LOG};
use bctsrun::{run_image, ImageArmInput, LoadOutcome};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicU64;
use std::sync::Arc;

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

fn src_lines() -> Vec<String> {
    std::fs::read_to_string(repo_root().join("tools/bcts-run.sh"))
        .expect("读 bcts-run.sh")
        .lines()
        .map(|l| l.to_string())
        .collect()
}

/// 行号锚提取（起锚前缀 → 止锚 exact 行；止锚含）——parity_pipeline 同律。
fn body_between(start_prefix: &str, end_exact: &str) -> String {
    let lines = src_lines();
    let start = lines
        .iter()
        .position(|l| l.starts_with(start_prefix))
        .unwrap_or_else(|| panic!("起锚缺席：{start_prefix:?}"));
    let end = start
        + lines[start..]
            .iter()
            .position(|l| l == end_exact)
            .unwrap_or_else(|| panic!("止锚缺席：{end_exact:?}"));
    lines[start..=end].join("\n")
}

/// `tools/markers.sh` 的函数体逐字提取——镜像腿段体调的见行即红助手
/// `kernel_panic_check` 的单源；oracle 前置注入这份真身（parity_imgexec 同法）。
fn markers_fn_body(name: &str) -> String {
    let lines: Vec<String> = std::fs::read_to_string(repo_root().join("tools/markers.sh"))
        .expect("读 markers.sh")
        .lines()
        .map(|l| l.to_string())
        .collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with(&format!("{name}() {{")))
        .unwrap_or_else(|| panic!("markers.sh 缺函数 {name}"));
    let mut out = Vec::new();
    for l in &lines[start..] {
        out.push(l.clone());
        if l == "}" {
            break;
        }
    }
    out.join("\n")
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

/// 顶层函数体提取（零缩进 `}` 闭合——runner::fn_body 同律）。
fn fn_body(name: &str) -> String {
    let lines = src_lines();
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

/// 镜像腿段体（二十四刀 parity_imgexec 同锚）：`QEMU_BIN=` 赋值行起 → 到齐
/// 行**之后首个 `img_stop` 行**止（含）——漏收尾则 oracle 到齐路径泄孤儿。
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
    let end = lines[arrived + 1..]
        .iter()
        .position(|l| l.trim() == "img_stop")
        .map(|i| arrived + 1 + i)
        .expect("缺到齐行之后的 img_stop 收尾行");
    lines[start..=end]
        .iter()
        .map(|l| l.trim().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn oracle_script() -> String {
    let step3 = body_between("GATE_SUMMARY=\"\"", "[ \"$GATE_FAIL\" = 0 ] || exit 1");
    let leg = oracle_image_leg();
    let step5 = body_between("PASS_N=0", "exit 0");
    format!(
        "{assert_marker}\n{sha256_of}\n{img_stop}\n{banner_re}\n{kpc}\n\
         IMG_EFI_FIXED=({efi_fixed})\n\
         IMG_EFI_ERE=({efi_ere})\n\
         IMG_CONT_MARKERS=({cont})\n\
         IMG_DEADLINE=${{BCTS_IMG_DEADLINE:-360}}\n\
         {step3}\n\
         IMAGE_FILE=\"$IMAGE_FILE_STUB\"\n\
         N_BARE=$N_BARE_STUB\n\
         {leg}\n\
         SERIAL_LIST=\"\"\n\
         {step5}\n",
        assert_marker = fn_body("assert_marker"),
        sha256_of = fn_body("sha256_of"),
        img_stop = fn_body("img_stop"),
        kpc = markers_fn_body("kernel_panic_check"),
        banner_re = markers_var("BANNER_FORM_RE"),
        efi_fixed = IMG_EFI_FIXED.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        efi_ere = IMG_EFI_ERE.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
        cont = IMG_CONT_MARKERS.iter().map(|s| format!("{s:?}")).collect::<Vec<_>>().join(" "),
    )
}

/// 合成 entries.tsv：META + N 条 bare MARK + 1 条 rootfs MARK + 1 GATE。
fn synth_entries(mode: &'static str, extra_gate: Option<&str>) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    if mode == "frozen" {
        rows.push(
            "META\t7\t32\t90\t1\t51932bff775c5da0534a41dae50c5ace7b8e945d\ttools/abi.toml\tsha256:d47c0177b1f4667b68780c2b462f7066fa3f5a0c157da436be358c409246b5c8"
                .to_string(),
        );
    }
    rows.push("GATE\tg1\texit 0".to_string());
    if let Some(g) = extra_gate {
        rows.push(format!("GATE\tg2\t{g}"));
    }
    rows.push("MARK\tbare\tbare-00\tEFI-OK".to_string());
    rows.push("MARK\tbare\tbare-01\tBOOT-DONE".to_string());
    rows.push("MARK\trootfs\trootfs-01\tDEMO ok".to_string());
    rows
}

/// 合成串口日志（二十四刀 parity_imgexec 同形——EFI 固定串 + ERE 六形 + 接续
/// + 自定 bare 标记 + banner）。
fn synth_log(drop_boot_done: bool) -> String {
    let mut s = String::new();
    for m in IMG_EFI_FIXED {
        s.push_str(m);
        s.push('\n');
    }
    s.push_str("gop: 1280x800\nkfile: 4096B ok\ninit: 2048B ok\nelf: segs=4 entry=0x40080000 ok\nload: segs=4 pages=16 ok\nmmap: n=7 ok\n");
    for m in IMG_CONT_MARKERS {
        s.push_str(m);
        s.push('\n');
    }
    s.push_str("EFI-OK\n");
    if !drop_boot_done {
        s.push_str("BOOT-DONE\n");
    }
    s.push_str("BerryOS boot 0.1.2 (abc1234 rustc1.80 dbg)\n");
    s
}

/// stub QEMU（二十四刀同形）：`exit` 态 `exit 7`；缺省 `exec sleep 30` 驻留。
/// **`exit` 态日志须不全**（二十四刀 qemu_exited 腿同律）：stub 写日志后即
/// 退，若日志已到齐则两侧首次轮询可能先于退出探活到齐——竞态；不全日志令
/// 到齐门恒不过，「QEMU 提前退出」拒面确定性可达。
fn write_stub_qemu(dir: &Path, log: &str, mode: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join("qemu-system-aarch64");
    let body = match mode {
        "exit" => {
            let partial: String =
                log.lines().take(IMG_EFI_FIXED.len()).map(|l| format!("{l}\n")).collect();
            format!(
                "#!/bin/bash\ncat <<'EOF'\n{partial}partial boot line 1\npartial boot line 2\nEOF\nexit 7\n"
            )
        }
        _ => format!("#!/bin/bash\ncat <<'EOF'\n{log}EOF\nexec sleep 30\n"),
    };
    std::fs::write(&p, body).unwrap();
    let _ = Command::new("chmod").arg("+x").arg(&p).status();
    p
}

/// 固件占位（`[-f FW_CODE]` 守卫只探在席——内容非对拍面）。
fn write_fw(dir: &Path) -> PathBuf {
    let p = dir.join("fw-code.fd");
    std::fs::write(&p, b"FW").unwrap();
    p
}

struct FakeClock {
    t: AtomicU64,
}

impl Clock for FakeClock {
    fn now_secs(&self) -> u64 {
        self.t.load(std::sync::atomic::Ordering::SeqCst)
    }

    fn sleep_tick(&self) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[derive(Clone)]
struct Scene {
    mode: &'static str,
    extra_gate: Option<String>,
    /// stub QEMU 形：`stay` = 写日志后驻留；`exit` = 写日志后 exit 7。
    qemu: &'static str,
    drop_boot_done: bool,
}

struct Cmp {
    code: i32,
    stdout: Vec<String>,
    stderr: Vec<String>,
    result_text: String,
    logs: Vec<(String, Vec<u8>)>,
    fifos: usize,
    #[allow(dead_code)]
    work_cleaned: bool,
}

struct Materialized {
    root: PathBuf,
    work: PathBuf,
    tmp: PathBuf,
    qemu: PathBuf,
    fw: PathBuf,
    image: PathBuf,
    entries: Vec<String>,
    scene: Scene,
}

fn materialize(s: &Scene, tag: &str) -> Materialized {
    let root = common::claim_dir(&format!("imgcli-scene-{tag}"));
    let work = root.join("work");
    let tmp = root.join("tmp");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::create_dir_all(&tmp).unwrap();
    let entries = synth_entries(s.mode, s.extra_gate.as_deref());
    std::fs::write(work.join("entries.tsv"), entries.join("\n") + "\n").unwrap();
    let image = root.join("disk.img");
    std::fs::write(&image, b"IMAGE-BYTES-IMG").unwrap();
    let qemu = write_stub_qemu(&root.join("bin"), &synth_log(s.drop_boot_done), s.qemu);
    let fw = write_fw(&root);
    Materialized { root: root.clone(), work, tmp, qemu, fw, image, entries, scene: s.clone() }
}

fn count_fifos(dir: &Path) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| rd.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("berryos-bcts-img-fifo")).count())
        .unwrap_or(0)
}

/// 结果目录随机段归一 + scene/work 路径归一。结果目录**全路径**归一（oracle
/// 侧 `TMPDIR=<scene>/tmp` 经真源 `mktemp -d "${TMPDIR:-/tmp}/…"` 取 scene
/// 基目录；镜像侧 `orchestr::mktemp_result_dir` 读进程 env `TMPDIR`——测试
/// 不可改全局 env，两侧基目录结构性不同，非对拍面）。
fn norm(l: &str, m: &Materialized) -> String {
    let l = match (l.find("berryos-bcts-result."), l.find("/bcts-result.txt")) {
        (Some(a), Some(b)) if b > a => format!("{}<RD>{}", &l[..a], &l[b..]),
        _ => l.to_string(),
    };
    let l = match (l.find("bcts: 结果包："), l.find("<RD>")) {
        (Some(a), Some(b)) if b > a => format!("{}bcts: 结果包：<RD>{}", &l[..a], &l[b + 4..]),
        _ => l,
    };
    l.replace(m.root.to_string_lossy().as_ref(), "<SCENE>")
}

fn ls_logs(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut v: Vec<(String, Vec<u8>)> = std::fs::read_dir(dir.join("logs"))
        .map(|rd| {
            rd.flatten()
                .map(|e| {
                    let n = e.file_name().into_string().unwrap();
                    let b = std::fs::read(e.path()).unwrap_or_default();
                    (n, b)
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

fn collect(m: &Materialized, out: String, err: String, code: i32, work_cleaned: bool) -> Cmp {
    let rd = out
        .lines()
        .find_map(|l| l.strip_prefix("bcts: 结果包："))
        .map(|r| r.strip_suffix("/bcts-result.txt（per-boot 日志同目录 logs/）").unwrap_or(r).to_string());
    let (result_text, logs) = match &rd {
        Some(rd) => (
            std::fs::read_to_string(Path::new(rd).join("bcts-result.txt"))
                .unwrap_or_default()
                .lines()
                .map(|l| norm(l, m))
                .collect::<Vec<_>>()
                .join("\n"),
            ls_logs(Path::new(rd)),
        ),
        None => (String::new(), Vec::new()),
    };
    if let Some(rd) = &rd {
        let _ = std::fs::remove_dir_all(rd);
    }
    let fifos = count_fifos(&m.tmp);
    Cmp {
        code,
        stdout: out.lines().map(|l| norm(l, m)).collect(),
        stderr: err.lines().map(|l| norm(l, m)).collect(),
        result_text,
        logs,
        fifos,
        work_cleaned,
    }
}

fn bash_oracle(m: &Materialized) -> Cmp {
    let script = oracle_script();
    let sp = m.root.join("oracle.sh");
    std::fs::write(&sp, &script).unwrap();
    // `sleep` 替身只接管轮询 `sleep 2`（holder 的 `sleep N` 走 `command sleep`）。
    let pre = "sleep() { case \"${1:-}\" in 2) :;; *) command sleep \"$@\";; esac; }\ndate() { echo 0; }\n";
    let full = format!("{pre}\nset -u\n{script}");
    std::fs::write(&sp, &full).unwrap();
    let n_bare = m.entries.iter().filter(|e| e.starts_with("MARK\tbare\t")).count();
    let o = Command::new("bash")
        .arg(&sp)
        .env("WORK", &m.work)
        .env("TMPDIR", &m.tmp)
        .env("PATH", format!("{}:/usr/bin:/bin", m.qemu.parent().unwrap().display()))
        .env("AAVMF_CODE", &m.fw)
        .env("BCTS_IMG_DEADLINE", "1")
        .env("IMAGE_FILE_STUB", &m.image)
        .env("N_BARE_STUB", n_bare.to_string())
        .env("MODE", m.scene.mode)
        .env("FROZEN_FILE", if m.scene.mode == "frozen" { m.root.join("bcts@7.toml") } else { m.root.join("none") })
        .env("IMG_PR", "7")
        .env("IMG_PR_ANCHOR", "tools/abi.toml")
        .env_remove("BCTS_KEEP_LOG")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("spawn bash oracle");
    collect(
        m,
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code().unwrap_or(-1),
        false,
    )
}

fn synth_outcome(m: &Materialized) -> LoadOutcome {
    LoadOutcome {
        entries: m.entries.clone(),
        n_markers: m.entries.iter().filter(|e| e.starts_with("MARK\t")).count(),
        n_gates: m.entries.iter().filter(|e| e.starts_with("GATE\t")).count(),
        floor: 0,
        n_bare: m.entries.iter().filter(|e| e.starts_with("MARK\tbare\t")).count(),
        img_pr: Some(7),
        img_pr_anchor: Some("tools/abi.toml".to_string()),
        pre_stdout: Vec::new(),
    }
}

fn rust_mirror(m: &Materialized) -> Cmp {
    let s = &m.scene;
    let o = synth_outcome(m);
    let work = m.root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("entries.tsv"), m.entries.join("\n") + "\n").unwrap();
    // 镜像侧 img_log = `<SCENE>/work/img-serial.log` 与真源同形（两侧各一份独立
    // scene 目录——stderr 分隔行路径经 <SCENE> 归一后逐字可比）。
    let clock = Arc::new(FakeClock { t: AtomicU64::new(0) });
    let r = run_image(
        &o,
        &repo_root(),
        &work,
        s.mode,
        // frozen 态 FROZEN_FILE 两侧同指 `<SCENE>/bcts@7.toml`（缺席件 → 真源
        // `sha256_of` 空串 + `artifact = <路径>` 原样；四键自 META 行，与件无关）。
        if s.mode == "frozen" {
            Some(m.root.join("bcts@7.toml").to_string_lossy().into_owned())
        } else {
            None
        },
        &ImageArmInput {
            qemu_bin: m.qemu.to_string_lossy().as_ref(),
            fw_code: m.fw.to_string_lossy().as_ref(),
            img_deadline: 1,
            image_file: m.image.to_string_lossy().as_ref(),
            fifo_base: &m.tmp,
            path_env: &format!("{}:/usr/bin:/bin", m.qemu.parent().unwrap().display()),
            clock: clock.as_ref(),
        },
    );
    // bin 面 WORK 收尾清理（main.rs image_arm 出口前 remove_dir_all）。
    let work_cleaned = {
        let before = work.exists();
        let _ = std::fs::remove_dir_all(&work);
        before
    };
    collect(
        m,
        r.stdout.join("\n") + "\n",
        r.stderr.join("\n") + if r.stderr.is_empty() { "" } else { "\n" },
        r.code,
        work_cleaned,
    )
}

fn assert_faces(label: &str, s: &Scene) {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let mb = materialize(s, "B");
    let mr = materialize(s, "R");
    let b = bash_oracle(&mb);
    let r = rust_mirror(&mr);
    assert_eq!(b.code, r.code, "{label}：退码不等\nbash={:?}\nrust={:?}", b.stdout, r.stdout);
    assert_eq!(b.stdout, r.stdout, "{label}：stdout 不等\nbash={:?}\nrust={:?}", b.stdout, r.stdout);
    assert_eq!(b.stderr, r.stderr, "{label}：stderr 不等\nbash={:?}\nrust={:?}", b.stderr, r.stderr);
    assert_eq!(b.result_text, r.result_text, "{label}：结果包不等\nbash={:?}\nrust={:?}", b.result_text, r.result_text);
    assert_eq!(b.logs, r.logs, "{label}：logs 产物不等");
    // fifo 形状：到镜像腿的面——真源 mktemp 随机名留在 TMPDIR ≥1；镜像 img_stop
    // 显式清 = 0。门禁拒面在镜像腿之前止步，两侧均零 fifo（只钉相等）。
    if s.extra_gate.is_none() {
        assert!(b.fifos >= 1, "{label}：oracle 侧 fifo 须残留（真源不清）：{}", b.fifos);
    }
    assert_eq!(r.fifos, 0, "{label}：镜像侧 fifo 须清零：{}", r.fifos);
    let _ = std::fs::remove_dir_all(&mb.root);
    let _ = std::fs::remove_dir_all(&mr.root);
}

#[test]
fn parity_imgcli_live_all_pass() {
    assert_faces(
        "live 全过",
        &Scene { mode: "live", extra_gate: None, qemu: "stay", drop_boot_done: false },
    );
}

#[test]
fn parity_imgcli_frozen_all_pass() {
    assert_faces(
        "frozen 全过（结果包四键 + artifact 行）",
        &Scene { mode: "frozen", extra_gate: None, qemu: "stay", drop_boot_done: false },
    );
}

#[test]
fn parity_imgcli_gate_reject_stops_before_image_leg() {
    assert_faces(
        "门禁拒退 1（镜像腿与步④⑤不跑）",
        &Scene {
            mode: "live",
            extra_gate: Some("echo bad-out; echo bad-err >&2; exit 3".to_string()),
            qemu: "stay",
            drop_boot_done: false,
        },
    );
}

#[test]
fn parity_imgcli_qemu_exited_img_fail_stops_before_reconcile() {
    assert_faces(
        "QEMU 提前退出 img_fail 退 1（步④⑤不跑）",
        &Scene { mode: "live", extra_gate: None, qemu: "exit", drop_boot_done: false },
    );
}

#[test]
fn mirror_deadline_timeout_only() {
    // bare-01 BOOT-DONE 缺 → 轮询永不齐 → 超时拒退 1（步④⑤不跑）。**只钉
    // 镜像侧**：真源超时须真等 deadline 秒且 `missing` 快照取于触发迭代之
    // 首（并行负载下 grep 慢 → 快照陈旧，`缺：` 面随负载漂）——时钟面不对拍
    // （二十四刀 parity_imgexec 同口径）。FAIL 行模板与真源逐字的绑定由
    // `oracle_script_has_expected_shape` 钉（`镜像腿标记 ${IMG_DEADLINE}s 未到
    // 齐，缺：$missing` 在提取段内），`缺：` 连接律由 efiboot 钉板。
    let s = Scene { mode: "live", extra_gate: None, qemu: "stay", drop_boot_done: true };
    let m = materialize(&s, "D");
    // 时钟在 stub 日志落全之后才起算（首 tick 等到 banner 行——镜像侧快照恒
    // 新鲜，`缺：` 面稳定为裸 bare-01）；之后每读 +1，第 3 读差 2 > 1 触发。
    struct LogReadyClock {
        log: PathBuf,
        ready: AtomicU64,
        t: AtomicU64,
    }
    impl Clock for LogReadyClock {
        fn now_secs(&self) -> u64 {
            if self.ready.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                self.t.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            } else {
                1 + self.t.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            }
        }
        fn sleep_tick(&self) {
            if self.ready.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                for _ in 0..2000 {
                    let log = std::fs::read_to_string(&self.log).unwrap_or_default();
                    if log.contains("BerryOS boot") {
                        self.ready.store(1, std::sync::atomic::Ordering::SeqCst);
                        self.t.store(0, std::sync::atomic::Ordering::SeqCst);
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(2));
                }
                panic!("stub 日志 4s 未落全");
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }
    let o = synth_outcome(&m);
    let clock = Arc::new(LogReadyClock {
        log: m.work.join(IMG_SERIAL_LOG),
        ready: AtomicU64::new(0),
        t: AtomicU64::new(0),
    });
    let r = run_image(
        &o,
        &repo_root(),
        &m.work,
        "live",
        None,
        &ImageArmInput {
            qemu_bin: m.qemu.to_string_lossy().as_ref(),
            fw_code: m.fw.to_string_lossy().as_ref(),
            img_deadline: 1,
            image_file: m.image.to_string_lossy().as_ref(),
            fifo_base: &m.tmp,
            path_env: &format!("{}:/usr/bin:/bin", m.qemu.parent().unwrap().display()),
            clock: clock.as_ref(),
        },
    );
    let c = collect(
        &m,
        r.stdout.join("\n") + "\n",
        r.stderr.join("\n") + if r.stderr.is_empty() { "" } else { "\n" },
        r.code,
        true,
    );
    assert_eq!(c.code, 1);
    assert_eq!(
        c.stderr[0],
        "bcts: FAIL: 镜像腿标记 1s 未到齐，缺：bare-01",
        "超时 FAIL 行文案形（真源模板同款；缺面 = 触发轮快照）"
    );
    // 分隔行经 <SCENE> 归一后比对（collect 已归一）。
    assert_eq!(c.stderr[1], "---- 镜像腿串口日志尾部（<SCENE>/work/img-serial.log）----");
    // img_fail 三段：第三段 = tail -40 日志全文（合成日志 < 40 行 → 全量）。
    assert_eq!(c.stderr[2..], synth_log(true).lines().collect::<Vec<_>>(), "tail -40 段须为日志全量");
    // 步④⑤未跑：stdout 仅门禁面（无到齐行、无结果包行）；fifo 已清。
    assert!(c.stdout.iter().all(|l| !l.contains("到齐") && !l.starts_with("bcts: 结果包：")), "{:?}", c.stdout);
    assert_eq!(c.fifos, 0, "超时拒亦须 img_stop 清 fifo");
    let _ = std::fs::remove_dir_all(&m.root);
}


/// 钉板：oracle 三段体形状——步③止于门禁总判行、镜像腿以 `img_stop` 收尾
/// （#778 回修终点律）、步⑤止于 `exit 0`；镜像腿段内含 `img_stop` 收尾行
/// 恰 2 处（img_fail 体内 1 + 到齐后 1）。
#[test]
fn oracle_script_has_expected_shape() {
    let s = oracle_script();
    let lines: Vec<&str> = s.lines().collect();
    let g = lines.iter().position(|l| *l == "GATE_SUMMARY=\"\"").expect("步③起锚");
    let ge = lines.iter().position(|l| *l == "[ \"$GATE_FAIL\" = 0 ] || exit 1").expect("步③止锚");
    assert!(ge > g);
    let q = lines.iter().position(|l| *l == "QEMU_BIN=${QEMU:-qemu-system-aarch64}").expect("镜像腿起锚");
    assert!(q > ge, "镜像腿须在步③之后");
    let arrived = lines
        .iter()
        .position(|l| l.starts_with("echo \"bcts: 镜像腿 boot 相到齐"))
        .expect("到齐行");
    assert_eq!(lines[arrived + 1], "img_stop", "到齐行之后须紧接 img_stop 收尾");
    let p = lines.iter().position(|l| *l == "PASS_N=0").expect("步⑤起锚");
    assert!(p > arrived);
    assert_eq!(*lines.last().unwrap(), "exit 0", "脚本须以 exit 0 收尾");
    // 镜像腿段体内 img_stop 顶层行恰 2（img_fail 体内 1 + 到齐后 1）。
    let leg_stops = lines[q..=arrived + 1].iter().filter(|l| **l == "img_stop").count();
    assert_eq!(leg_stops, 2, "镜像腿段体 img_stop 行数：\n{}", &s[q..]);
    // IMAGE_FILE/N_BARE/SERIAL_LIST 三注入在位（步⑤镜像臂消费）。
    assert!(s.contains("IMAGE_FILE=\"$IMAGE_FILE_STUB\""));
    assert!(s.contains("N_BARE=$N_BARE_STUB"));
    assert!(s.contains("SERIAL_LIST=\"\""));
    // 超时拒 FAIL 行模板逐字在位（`mirror_deadline_timeout_only` 文案形的真源
    // 绑定——时钟面不对拍，模板对拍）。
    assert!(
        s.contains("img_fail \"镜像腿标记 ${IMG_DEADLINE}s 未到齐，缺：$missing\""),
        "超时拒行模板缺席"
    );
}

/// 钉板：`run_image` 全过路径的 fifo/vars.fd/日志三产物形状（独立于 oracle）。
#[test]
fn run_image_products_shape() {
    let s = Scene { mode: "live", extra_gate: None, qemu: "stay", drop_boot_done: false };
    let m = materialize(&s, "P");
    let o = synth_outcome(&m);
    let clock = Arc::new(FakeClock { t: AtomicU64::new(0) });
    let r = run_image(
        &o,
        &repo_root(),
        &m.work,
        "live",
        None,
        &ImageArmInput {
            qemu_bin: m.qemu.to_string_lossy().as_ref(),
            fw_code: m.fw.to_string_lossy().as_ref(),
            img_deadline: 1,
            image_file: m.image.to_string_lossy().as_ref(),
            fifo_base: &m.tmp,
            path_env: &format!("{}:/usr/bin:/bin", m.qemu.parent().unwrap().display()),
            clock: clock.as_ref(),
        },
    );
    assert_eq!(r.code, 0, "stdout={:?} stderr={:?}", r.stdout, r.stderr);
    assert!(m.work.join(IMG_SERIAL_LOG).is_file());
    assert_eq!(
        std::fs::metadata(m.work.join(bctsrun::imgexec::IMG_VARS_FD)).unwrap().len(),
        bctsrun::imgexec::VARS_FD_BYTES as u64
    );
    assert_eq!(count_fifos(&m.tmp), 0, "到齐后 fifo 须清");
    let rd = r.result_dir.expect("全过须产结果包");
    let text = std::fs::read_to_string(rd.join("bcts-result.txt")).unwrap();
    assert!(text.contains(&format!("boot_image          = {}", m.image.display())));
    assert!(text.contains("boot_image_sha256   = sha256:"));
    assert!(text.contains("manifest_platform_revision = 7（== tools/abi.toml；版本声称位对账 ok——G3 镜像腿）"));
    assert!(text.contains("image_boot          = PASS（EFI 镜像流 boot 相到齐 + banner/ident 门过）"));
    assert!(text.contains("serial_logs         = logs/boot-01.log（镜像腿单 boot）"));
    assert!(!text.contains("kernel_image"), "镜像腿结果包不得含 kernel 两行");
    let logs = ls_logs(&rd);
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].0, "boot-01.log");
    assert_eq!(logs[0].1, std::fs::read(m.work.join(IMG_SERIAL_LOG)).unwrap());
    let _ = std::fs::remove_dir_all(&rd);
    let _ = std::fs::remove_dir_all(&m.root);
}
