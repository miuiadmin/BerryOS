//! bctsrun 二十二刀·parity：CLI 收官·标准流非 dry 臂粘合面对拍。oracle =
//! `tools/bcts-run.sh` 三段体逐字提取拼装真跑——步③（`GATE_SUMMARY=""` 起至
//! `[ "$GATE_FAIL" = 0 ] || exit 1`）+ 步④标准流（`KERNEL=$(berryos_kernel
//! debug)` 起至 `done < "$SERIAL_LIST"`——剥 if/else 镜像腿壳与两格缩进）+
//! 步④对账与步⑤（`PASS_N=0` 起至 `exit 0`）。前置注入：`assert_marker` /
//! `sha256_of` 函数体（真源提取）、`berryos_kernel` 桩（返回 scene kernel
//! 路径——二十一刀 parity 已钉 kernel_path 对拍 paths.sh，本刀只钉粘合面
//! 消费）、`$WORK/entries.tsv` 合成现场、stub `smoke.sh`（`$SCRIPT_DIR/
//! smoke.sh`——写保留行指向合成串口日志 + rc 可控）。
//!
//! 四面对拍：① 退码 + stdout 逐行（结果目录随机段归一）② stderr 逐行
//! （cat/cp 文案 = ENOENT strerror 镜像）③ `bcts-result.txt` 逐字节（scene
//! 根 + kernel 两行归一——两侧 kernel 源结构性不同：bash 桩 = scene 件，
//! rust = 真 cargo metadata 路径；sha 面另以同字节 kernel 钉板）④ `logs/`
//! 产物名集与字节 + 串口原件清理位。
//!
//! 面域：全过 PASS 退 0 / 门禁拒退 1（步④⑤不跑）/ smoke 非零退 1（尾 40
//! 行）/ 零保留日志退 1 / 缺标记 FAIL 退 1 / 尾行无换行路径丢（MISSING
//! 兜底）/ cat ENOENT 继续不短路 / keep_log 豁免 / frozen 态结果包四键。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。

use bctsrun::{run_standard, LoadOutcome};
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

/// 两侧同源的 KERNEL：bash 桩与 rust `kernel_path` 取同一值（真仓 cargo
/// metadata 解析——二十一刀 parity 已钉对拍 paths.sh），结果包 kernel 两行
/// 逐字可比。
fn kernel_real() -> String {
    bctsrun::smokeexec::kernel_path(&repo_root()).expect("仓内 cargo metadata 须可解析")
}

fn src_lines() -> Vec<String> {
    std::fs::read_to_string(repo_root().join("tools/bcts-run.sh"))
        .unwrap()
        .lines()
        .map(|l| l.to_string())
        .collect()
}

/// 行号锚提取（起锚前缀 → 止锚 exact 行；止锚含）。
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

/// `fn() {` … `}` 函数体提取（真源上方函数，注入前置）。
fn fn_body(fn_sig: &str) -> String {
    let lines = src_lines();
    let start = lines
        .iter()
        .position(|l| l.starts_with(fn_sig))
        .unwrap_or_else(|| panic!("函数锚缺席：{fn_sig:?}"));
    let end = start
        + lines[start..]
            .iter()
            .position(|l| l == "}")
            .unwrap_or_else(|| panic!("闭括号缺席：{fn_sig:?}"));
    lines[start..=end].join("\n")
}

fn oracle_script() -> String {
    let step3 = body_between("GATE_SUMMARY=\"\"", "[ \"$GATE_FAIL\" = 0 ] || exit 1");
    let step4 = body_between(
        "  KERNEL=$(berryos_kernel debug) || {",
        "  while IFS= read -r lg; do cat \"$lg\" >> \"$CORPUS\"; done < \"$SERIAL_LIST\"",
    );
    // 步④段体在 else 分支内带两格缩进——剥缩进（段体逻辑行首恒两格）。
    let step4: String = step4
        .lines()
        .map(|l| l.strip_prefix("  ").unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n");
    let step5 = body_between("PASS_N=0", "exit 0");
    format!(
        "{assert_marker}\n{sha256_of}\nberryos_kernel() {{ printf '%s\\n' \"$KERNEL_STUB\"; }}\n\
         N_MARKERS=$(grep -c $'^MARK\\t' \"$WORK/entries.tsv\" || true)\n\
         MODE=\"$MODE_STUB\"\nIMAGE_FILE=\"\"\n\
         {step3}\n{step4}\n{step5}\n",
        assert_marker = fn_body("assert_marker() {"),
        sha256_of = fn_body("sha256_of() {"),
    )
}

/// 合成现场规格（bash/rust 各物化一份独立目录——清理段会删原件）。
#[derive(Clone)]
struct Scene {
    mode: &'static str,
    entries: Vec<String>,
    /// stub smoke.sh 的 smoke.out 体（`{S0}`..`{Sn}` 占位 → 物化时回填
    /// 串口原件路径）。
    smoke_out: String,
    smoke_rc: i32,
    /// 串口日志原件字节序。
    serial: Vec<Vec<u8>>,
    keep_log: bool,
    kernel: Option<Vec<u8>>,
}

/// 物化后的现场（路径已落位）。
struct Materialized {
    root: PathBuf,
    work: PathBuf,
    kernel: PathBuf,
    scene: Scene,
    serial_paths: Vec<String>,
}

struct Cmp {
    code: i32,
    stdout: Vec<String>,
    stderr: Vec<String>,
    result_text: String,
    logs: Vec<(String, Vec<u8>)>,
    src_kept: Vec<bool>,
}

fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

fn materialize(s: &Scene, tag: &str) -> Materialized {
    let root = common::claim_dir(&format!("pipe-scene-{tag}"));
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("entries.tsv"), s.entries.join("\n") + "\n").unwrap();
    let mut serial_paths = Vec::new();
    for (n, body) in s.serial.iter().enumerate() {
        let p = root.join(format!("serial-{n:02}.log"));
        std::fs::write(&p, body).unwrap();
        serial_paths.push(p.to_string_lossy().into_owned());
    }
    let mut out = s.smoke_out.clone();
    for (n, p) in serial_paths.iter().enumerate() {
        out = out.replace(&format!("{{S{n}}}"), p);
    }
    std::fs::write(
        root.join("smoke.sh"),
        format!(
            "#!/bin/bash\nprintf '%s' {}\nexit {}\n",
            shq(&out),
            s.smoke_rc
        ),
    )
    .unwrap();
    if s.mode == "frozen" {
        std::fs::write(root.join("bcts@7.toml"), b"schema = 1\n").unwrap();
    }
    let kernel = root.join("berry-kernel");
    if let Some(k) = &s.kernel {
        std::fs::write(&kernel, k).unwrap();
    }
    Materialized {
        root: root.clone(),
        work,
        kernel,
        scene: s.clone(),
        serial_paths,
    }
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

/// 结果目录随机段归一（`berryos-bcts-result.<6 位>` → `<RD>`）。
fn norm_rd(lines: Vec<String>) -> Vec<String> {
    lines
        .into_iter()
        .map(|l| match (l.find("berryos-bcts-result."), l.find("/bcts-result.txt")) {
            (Some(a), Some(b)) if b > a => format!("{}<RD>{}", &l[..a], &l[b..]),
            _ => l,
        })
        .collect()
}

fn collect(m: &Materialized, out: String, err: String, code: i32) -> Cmp {
    let rd = out
        .lines()
        .find_map(|l| l.strip_prefix("bcts: 结果包："))
        .map(|r| {
            r.strip_suffix("/bcts-result.txt（per-boot 日志同目录 logs/）")
                .unwrap_or(r)
                .to_string()
        });
    let (result_text, logs) = match &rd {
        Some(rd) => (
            std::fs::read_to_string(Path::new(rd).join("bcts-result.txt")).unwrap_or_default(),
            ls_logs(Path::new(rd)),
        ),
        None => (String::new(), Vec::new()),
    };
    if let Some(rd) = &rd {
        let _ = std::fs::remove_dir_all(rd);
    }
    let src_kept: Vec<bool> = m
        .serial_paths
        .iter()
        .map(|p| Path::new(p).exists())
        .collect();
    let _ = std::fs::remove_dir_all(&m.root);
    Cmp {
        code,
        stdout: norm_rd(out.lines().map(|l| l.to_string()).collect()),
        stderr: norm_rd(err.lines().map(|l| l.to_string()).collect()),
        result_text,
        logs,
        src_kept,
    }
}

fn bash_oracle(m: &Materialized) -> Cmp {
    let script = oracle_script();
    let script_path = m.root.join("oracle.sh");
    std::fs::write(&script_path, &script).unwrap();
    let o = Command::new("bash")
        .arg(&script_path)
        .env("WORK", &m.work)
        .env("SCRIPT_DIR", &m.root)
        .env("KERNEL_STUB", kernel_real())
        .env("MODE_STUB", m.scene.mode)
        .env(
            "FROZEN_FILE",
            if m.scene.mode == "frozen" {
                m.root.join("bcts@7.toml")
            } else {
                m.root.join("none")
            },
        )
        .env_remove("IMAGE_FILE")
        .env_remove("BCTS_KEEP_LOG")
        .current_dir(&m.root)
        .output()
        .expect("spawn bash");
    collect(
        m,
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code().unwrap_or(-1),
    )
}

fn rust_mirror(m: &Materialized) -> Cmp {
    let s = &m.scene;
    let o = LoadOutcome {
        entries: s.entries.clone(),
        n_markers: s.entries.iter().filter(|e| e.starts_with("MARK\t")).count(),
        n_gates: s.entries.iter().filter(|e| e.starts_with("GATE\t")).count(),
        floor: 0,
        n_bare: 0,
        img_pr: None,
        img_pr_anchor: None,
        pre_stdout: Vec::new(),
    };
    let repo = repo_root();
    let r = run_standard(
        &o,
        &repo,
        &m.work,
        s.mode,
        if s.mode == "frozen" {
            Some(m.root.join("bcts@7.toml").to_string_lossy().into_owned())
        } else {
            None
        },
        s.keep_log,
        Some(&m.root.join("smoke.sh")),
    );
    collect(
        m,
        r.stdout.join("\n") + "\n",
        r.stderr.join("\n") + if r.stderr.is_empty() { "" } else { "\n" },
        r.code,
    )
}

fn norm_scene(text: &str, scene: &str) -> String {
    text.replace(scene, "<SCENE>")
}

fn scene_base(mode: &'static str) -> Scene {
    let mut entries = vec![
        "MARK\tbare\tm-01\tDEMO ok".to_string(),
        "MARK\tbare\tm-02\tTAB ok".to_string(),
        "GATE\tg1\texit 0".to_string(),
    ];
    if mode == "frozen" {
        entries.insert(
            0,
            "META\t7\t32\t90\t1\t51932bff775c5da0534a41dae50c5ace7b8e945d\ttools/abi.toml\tsha256:d47c0177b1f4667b68780c2b462f7066fa3f5a0c157da436be358c409246b5c8".to_string(),
        );
    }
    Scene {
        mode,
        entries,
        smoke_out: "smoke: 串口日志保留：{S0}\nsmoke: 串口日志保留：{S1}\n".to_string(),
        smoke_rc: 0,
        serial: vec![
            b"boot one\nDEMO ok\n".to_vec(),
            b"boot two\nTAB ok\n".to_vec(),
        ],
        keep_log: false,
        kernel: Some(b"KERNEL-BYTES".to_vec()),
    }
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
    assert_eq!(
        norm_scene(&b.result_text, &mb.root.to_string_lossy()),
        norm_scene(&r.result_text, &mr.root.to_string_lossy()),
        "{label}：结果包不等\nbash={:?}\nrust={:?}",
        b.result_text,
        r.result_text
    );
    assert_eq!(b.logs, r.logs, "{label}：logs 产物不等");
    assert_eq!(b.src_kept, r.src_kept, "{label}：原件清理位不等");
}

#[test]
fn parity_pipeline_live_all_pass() {
    assert_faces("live 全过", &scene_base("live"));
}

#[test]
fn parity_pipeline_frozen_all_pass() {
    assert_faces("frozen 全过（结果包四键 + artifact 行）", &scene_base("frozen"));
}

#[test]
fn parity_pipeline_gate_reject_stops_before_smoke() {
    let mut s = scene_base("live");
    s.entries.push("GATE\tg2\techo bad-out; echo bad-err >&2; exit 3".to_string());
    assert_faces("门禁拒退 1（步④⑤不跑）", &s);
}

#[test]
fn parity_pipeline_smoke_nonzero_tail40() {
    let mut s = scene_base("live");
    s.smoke_rc = 9;
    let mut body = String::new();
    for i in 1..=45 {
        body.push_str(&format!("smoke line {i}\n"));
    }
    s.smoke_out = body;
    assert_faces("smoke 非零退 1（尾 40 行）", &s);
}

#[test]
fn parity_pipeline_zero_serial_logs() {
    let mut s = scene_base("live");
    s.smoke_out = "smoke: nothing kept\n".to_string();
    s.serial.clear();
    assert_faces("零保留日志退 1", &s);
}

#[test]
fn parity_pipeline_missing_marker_fails_verdict() {
    let mut s = scene_base("live");
    s.serial[1] = b"boot two\n(no TAB line)\n".to_vec();
    assert_faces("缺标记 FAIL 退 1", &s);
}

#[test]
fn parity_pipeline_tail_line_without_newline_dropped() {
    // SERIAL_LIST 末条无换行（smoke.out 末行无换行）→ read 丢 → corpus 缺
    // 该件 → m-02 MISSING 兜底；N_LOGS 计数仍 2（serial_logs 行「共 2 份」
    // 与 cp 照编号——read 语义同样丢尾行，故 logs/ 只有 boot-01）。
    let mut s = scene_base("live");
    s.smoke_out = "smoke: 串口日志保留：{S0}\nsmoke: 串口日志保留：{S1}".to_string();
    assert_faces("尾行无换行路径丢", &s);
}

#[test]
fn parity_pipeline_cat_enoent_continues() {
    // 保留行指向缺席件 + 在席件混排：cat ENOENT 到 stderr 后继续（bash 无
    // set -e），corpus 只含在席件——m-02 缺 → FAIL。
    let mut s = scene_base("live");
    s.smoke_out =
        "smoke: 串口日志保留：{S0}\nsmoke: 串口日志保留：/nonexistent-zz/serial-x.log\n".to_string();
    s.serial.truncate(1);
    assert_faces("cat ENOENT 继续不短路", &s);
}

#[test]
fn parity_pipeline_keep_log_exempts_cleanup() {
    let mut s = scene_base("live");
    s.keep_log = true;
    // bash 侧由 BCTS_KEEP_LOG 环境变量注入——materialize 不感知，oracle
    // 调用处补 env（见 bash_oracle_keep_log）。
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let mb = materialize(&s, "B");
    let mr = materialize(&s, "R");
    let script = oracle_script();
    let sp = mb.root.join("oracle.sh");
    std::fs::write(&sp, &script).unwrap();
    let o = Command::new("bash")
        .arg(&sp)
        .env("WORK", &mb.work)
        .env("SCRIPT_DIR", &mb.root)
        .env("KERNEL_STUB", kernel_real())
        .env("MODE_STUB", mb.scene.mode)
        .env("FROZEN_FILE", mb.root.join("none"))
        .env_remove("IMAGE_FILE")
        .env("BCTS_KEEP_LOG", "1")
        .current_dir(&mb.root)
        .output()
        .expect("spawn bash");
    let b = collect(
        &mb,
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code().unwrap_or(-1),
    );
    let r = rust_mirror(&mr);
    assert_eq!(b.code, r.code);
    assert_eq!(b.stdout, r.stdout, "\nbash={:?}\nrust={:?}", b.stdout, r.stdout);
    assert_eq!(b.stderr, r.stderr);
    assert!(b.src_kept.iter().all(|k| *k), "keep_log 下原件须保留：{:?}", b.src_kept);
    assert_eq!(b.src_kept, r.src_kept);
    assert_eq!(b.logs, r.logs);
}

#[test]
fn parity_kernel_sha_matches_bash_shasum_on_same_file() {
    // kernel sha 面钉板：`sha256_of` 与 bash `shasum -a 256 | cut -d' ' -f1`
    // 同文件逐字同（pipeline 两侧 KERNEL 同源——见 kernel_real）。
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let m = materialize(&scene_base("live"), "K");
    let p = m.kernel.to_string_lossy().into_owned();
    let sha_rust = bctsrun::sha256_of(&p);
    let out = Command::new("bash")
        .arg("-c")
        .arg(format!("shasum -a 256 {} | cut -d' ' -f1", shq(&p)))
        .output()
        .unwrap();
    let sha_bash = String::from_utf8_lossy(&out.stdout).trim().to_string();
    assert_eq!(sha_rust, sha_bash);
    let _ = std::fs::remove_dir_all(&m.root);
}
