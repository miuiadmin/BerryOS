//! bctsrun 十五刀·parity：步⑤结果包编排面对拍。oracle = `tools/bcts-run.sh`
//! :779-853 段体逐字提取真跑（`RESULT_DIR=$(mktemp` 起至 `exit 0` 止）——
//! 前置注入步④出口变量（PASS_N/MISSING/FACE_N/GATE_SUMMARY/MODE/
//! KERNEL/FROZEN_FILE/IMAGE_FILE/IMG_LOG/IMG_PR/IMG_PR_ANCHOR/N_BARE/
//! SERIAL_LIST/WORK）+ `$WORK/entries.tsv` 合成现场。
//!
//! 五面对拍（cp 失败 stderr 平台文案不逐字比——orchestr 头注诚实注记）：
//! ① stdout 尾段两行（结果目录串归一）② 出口码 ③ `bcts-result.txt`
//! 逐字节 ④ `logs/` 产物名集 + 字节 ⑤ 串口原件清理位（BCTS_KEEP_LOG
//! 豁免 / 镜像腿不清）。
//!
//! 面域：live/frozen × 标准/镜像四态 + missing 判 FAIL 退 1 + 空行占号
//! cp ENOENT 继续 + keep_log 豁免 + 摘要读失败空串形（缺席内核）。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。

use bctsrun::{run_pack, ImageInput, PackInput, ReconcileOutcome};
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

/// `sha256_of` 函数体提取（:260-263——段体消费的上方函数，注入前置）。
fn sha256_fn_body() -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with("sha256_of() {"))
        .expect("sha256_of 锚");
    let end = start
        + lines[start..]
            .iter()
            .position(|l| *l == "}")
            .expect("sha256_of 闭括号");
    lines[start..=end].join("\n")
}

/// 段体逐字提取（:779-853——定位锚形状断言）。
fn pack_body() -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.starts_with("RESULT_DIR=$(mktemp -d "))
        .expect("RESULT_DIR mktemp 锚");
    let end = start
        + lines[start..]
            .iter()
            .position(|l| *l == "exit 0")
            .expect("exit 0 锚");
    lines[start..=end].join("\n")
}

/// 合成现场（bash/rust 各建一份独立目录——清理段会删原件，共享必互相残杀）。
struct Scene {
    root: PathBuf,
    mode: &'static str,
    frozen: Option<String>,
    entries: Vec<String>,
    image: Option<(String, String, String, String, usize)>,
    kernel: Option<String>,
    serial_list_paths: Vec<String>,
    keep_log: bool,
    rc: ReconcileOutcome,
    gate_summary: String,
}

struct Cmp {
    code: i32,
    stdout_tail: Vec<String>,
    result_text: String,
    logs: Vec<(String, Vec<u8>)>,
    src_kept: Vec<bool>,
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

fn bash_oracle(s: &Scene) -> Cmp {
    let root = repo_root();
    // 原子占位（common::claim_dir）——旧 `<pid>-<nanos>` 无 tag + create_dir_all
    // 形同 tick 并发复用同一目录、entries.tsv/serial-logs.txt 互相覆写（QUEUE
    // 续三十七同族面，压测 12 跑咬出 2 红）；占位即独占空目录。
    let work = common::claim_dir("pack-w");
    std::fs::write(work.join("entries.tsv"), s.entries.join("\n") + "\n").unwrap();
    let serial_list = work.join("serial-logs.txt");
    let list_text: String = s.serial_list_paths.iter().map(|p| format!("{p}\n")).collect();
    std::fs::write(&serial_list, &list_text).unwrap();
    let image_file = s
        .image
        .as_ref()
        .map(|(f, _, _, _, _)| f.clone())
        .unwrap_or_default();
    let img_log = s.image.as_ref().map(|(_, l, _, _, _)| l.clone()).unwrap_or_default();
    let img_pr = s.image.as_ref().map(|(_, _, p, _, _)| p.clone()).unwrap_or_default();
    let img_anchor = s
        .image
        .as_ref()
        .map(|(_, _, _, a, _)| a.clone())
        .unwrap_or_default();
    let n_bare = s.image.as_ref().map(|(_, _, _, _, n)| *n).unwrap_or(0);
    let frozen_file = s.frozen.clone().unwrap_or_default();
    let kernel = s.kernel.clone().unwrap_or_default();
    let n_markers = s.entries.iter().filter(|l| l.starts_with("MARK\t")).count();

    let script = format!(
        "set -u\n{sha}\nWORK={w}\nMODE={mode}\nFROZEN_FILE={ff}\nIMAGE_FILE={imgf}\nIMG_LOG={imgl}\nIMG_PR={imgpr}\nIMG_PR_ANCHOR={imga}\nN_BARE={nb}\nN_MARKERS={nm}\nKERNEL={k}\nSERIAL_LIST={sl}\nPASS_N={pn}\nFACE_N={fn_}\nMISSING={miss}\nGATE_SUMMARY={gs}\nBCTS_KEEP_LOG={keep}\n{body}\n",
        w = shq(&work.to_string_lossy()),
        mode = s.mode,
        ff = shq(&frozen_file),
        imgf = shq(&image_file),
        imgl = shq(&img_log),
        imgpr = shq(&img_pr),
        imga = shq(&img_anchor),
        nb = n_bare,
        nm = n_markers,
        k = shq(&kernel),
        sl = shq(&serial_list.to_string_lossy()),
        pn = s.rc.pass_n,
        fn_ = s.rc.face_n,
        miss = shq(&s.rc.missing),
        gs = shq(&s.gate_summary),
        keep = if s.keep_log { "1" } else { "" },
        sha = sha256_fn_body(),
        body = pack_body(),
    );
    let o = Command::new("bash")
        .arg("-c")
        .arg(&script)
        .current_dir(&root)
        .env_remove("BCTS_KEEP_LOG")
        .output()
        .expect("spawn bash");
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    // 结果目录 = stdout 第二行「bcts: 结果包：<dir>/bcts-result.txt（…）」。
    let rd = out
        .lines()
        .find_map(|l| l.strip_prefix("bcts: 结果包："))
        .map(|r| r.strip_suffix("/bcts-result.txt（per-boot 日志同目录 logs/）").unwrap_or(r).to_string())
        .unwrap_or_else(|| {
            panic!(
                "结果包行缺席\nstdout={:?}\nstderr={:?}\nscript 头={:?}",
                out,
                String::from_utf8_lossy(&o.stderr),
                &script[..script.len().min(600)]
            )
        });
    let rd = PathBuf::from(rd);
    let result_text = std::fs::read_to_string(rd.join("bcts-result.txt")).unwrap_or_default();
    let logs = ls_logs(&rd);
    let src_kept = s.serial_list_paths.iter().map(|p| Path::new(p).exists()).collect();
    let _ = std::fs::remove_dir_all(&rd);
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&s.root);
    Cmp {
        code: o.status.code().unwrap_or(-1),
        stdout_tail: out.lines().map(|l| l.to_string()).collect(),
        result_text,
        logs,
        src_kept,
    }
}

fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\\\''"))
}

/// scene 根目录归一（两侧目录不同；结果包内绝对路径段吸收）。
fn norm_scene(text: &str, scene: &str) -> String {
    text.replace(scene, "<SCENE>")
}

fn rust_mirror(s: &Scene) -> Cmp {
    let image = s.image.as_ref().map(|(f, l, p, a, n)| ImageInput {
        image_file: f.clone(),
        img_log: l.clone(),
        img_pr: p.clone(),
        img_pr_anchor: a.clone(),
        n_bare: *n,
    });
    let serial_list: String = s.serial_list_paths.iter().map(|p| format!("{p}\n")).collect();
    let o = run_pack(&PackInput {
        mode: s.mode,
        frozen_file: s.frozen.clone(),
        entries: s.entries.clone(),
        image,
        kernel: s.kernel.clone(),
        gate_summary: s.gate_summary.clone(),
        rc: s.rc.clone(),
        serial_list,
        keep_log: s.keep_log,
    });
    let result_text =
        std::fs::read_to_string(o.result_dir.join("bcts-result.txt")).unwrap_or_default();
    let logs = ls_logs(&o.result_dir);
    let src_kept = s.serial_list_paths.iter().map(|p| Path::new(p).exists()).collect();
    let _ = std::fs::remove_dir_all(&o.result_dir);
    let _ = std::fs::remove_dir_all(&s.root);
    Cmp {
        code: o.code,
        stdout_tail: o.stdout,
        result_text,
        logs,
        src_kept,
    }
}

/// 归一结果目录串（两侧 mktemp 随机段不同）。
/// 结果目录随机段归一：`berryos-bcts-result.<6 位>` 整段替换为标签（bash
/// mktemp 字母表含大写、rust 侧 hex 小写——目录名形非对拍面）。
fn norm_tail(t: &[String], tag: &str) -> Vec<String> {
    t.iter()
        .map(|l| {
            let marker = "berryos-bcts-result.";
            match l.find(marker) {
                Some(i) => {
                    let head = &l[..i];
                    let rest = &l[i + marker.len()..];
                    let n = rest.bytes().take_while(|c| c.is_ascii_alphanumeric()).count();
                    format!("{head}<RD{tag}>{}", &rest[n..])
                }
                None => l.clone(),
            }
            // 二十二刀起 orchestr 不再 trim TMPDIR 尾斜杠（真源同形）——
            // 两侧皆 …/T//name 双斜杠，此归一已成冗余保险（环境无尾斜杠时
            // 零命中）。
            .replace("//<RD", "/<RD")
        })
        .collect()
}

/// 在独立根目录重建一份同构现场（bash/rust 互不干扰）。
fn materialize(s: &Scene, tag: &str) -> Scene {
    let d = tmp_scene(tag);
    let mut s2 = Scene {
        root: d.clone(),
        mode: s.mode,
        frozen: None,
        entries: s.entries.clone(),
        image: None,
        kernel: None,
        serial_list_paths: vec![],
        keep_log: s.keep_log,
        rc: s.rc.clone(),
        gate_summary: s.gate_summary.clone(),
    };
    if let Some(f) = &s.frozen {
        let nf = d.join("bcts@7.toml");
        std::fs::copy(f, &nf).unwrap();
        s2.frozen = Some(nf.to_string_lossy().into_owned());
    }
    if let Some(k) = &s.kernel {
        let nk = d.join(Path::new(k).file_name().unwrap());
        if Path::new(k).is_file() {
            std::fs::copy(k, &nk).unwrap();
        }
        s2.kernel = Some(nk.to_string_lossy().into_owned());
    }
    if let Some((f, l, pr, a, n)) = &s.image {
        let nf = d.join("disk.img");
        std::fs::copy(f, &nf).unwrap();
        let nl = d.join("img-serial.log");
        std::fs::copy(l, &nl).unwrap();
        s2.image = Some((
            nf.to_string_lossy().into_owned(),
            nl.to_string_lossy().into_owned(),
            pr.clone(),
            a.clone(),
            *n,
        ));
    }
    for p in &s.serial_list_paths {
        if Path::new(p).is_file() {
            let np = d.join(Path::new(p).file_name().unwrap());
            std::fs::copy(p, &np).unwrap();
            s2.serial_list_paths.push(np.to_string_lossy().into_owned());
        } else {
            // 幽灵源缺席同形保留（cp ENOENT 面）。
            s2.serial_list_paths.push(p.clone());
        }
    }
    s2
}

fn tmp_scene(tag: &str) -> PathBuf {
    // 原子占位（common::claim_dir）——同 bash_oracle 注记；scene 目录带 tag 仍可能
    // 同 tick 撞名（同 tag 多测），旧 remove_dir_all 预清会互清现场。
    common::claim_dir(&format!("pack-scene-{tag}"))
}

fn scene_base(d: &Path, mode: &'static str) -> Scene {
    let k = d.join("kernel.elf");
    std::fs::write(&k, b"KERNEL-BYTES").unwrap();
    let mut entries = vec![
        "META\t7\t32\t90\t1\t51932bff775c5da0534a41dae50c5ace7b8e945d\ttools/abi.toml\tsha256:d47c0177b1f4667b68780c2b462f7066fa3f5a0c157da436be358c409246b5c8".to_string(),
        "MARK\tbare\tbare-01\tX ok".to_string(),
        "GATE\tabi-check\tjust abi-check".to_string(),
    ];
    if mode == "live" {
        entries.remove(0);
    }
    Scene {
        root: d.to_path_buf(),
        mode,
        frozen: if mode == "frozen" {
            let f = d.join("bcts@7.toml");
            std::fs::write(&f, b"schema = 1\n").unwrap();
            Some(f.to_string_lossy().into_owned())
        } else {
            None
        },
        entries,
        image: None,
        kernel: Some(k.to_string_lossy().into_owned()),
        serial_list_paths: vec![],
        keep_log: false,
        rc: ReconcileOutcome {
            pass_n: 1,
            missing: String::new(),
            face_n: 1,
            verdict: "PASS",
        },
        gate_summary: "abi-check: PASS".into(),
    }
}

fn assert_five_faces(label: &str, s: &Scene) {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let sb = materialize(s, "B");
    let sr = materialize(s, "R");
    let b = bash_oracle(&sb);
    let r = rust_mirror(&sr);
    assert_eq!(b.code, r.code, "{label}：退码不等");
    assert_eq!(
        norm_tail(&b.stdout_tail, "RD"),
        norm_tail(&r.stdout_tail, "RD"),
        "{label}：尾段 stdout 不等\nbash={:?}\nrust={:?}",
        b.stdout_tail,
        r.stdout_tail
    );
    // 结果包文本：scene 根（两侧不同）与摘要外的绝对路径段归一后比。
    assert_eq!(
        norm_scene(&b.result_text, &sb.root.to_string_lossy()),
        norm_scene(&r.result_text, &sr.root.to_string_lossy()),
        "{label}：结果包不等\nbash={:?}\nrust={:?}",
        b.result_text,
        r.result_text
    );
    assert_eq!(b.logs, r.logs, "{label}：logs 产物不等");
    assert_eq!(b.src_kept, r.src_kept, "{label}：原件清理位不等");
}

#[test]
fn parity_pack_live_standard_three_logs() {
    let d = tmp_scene("l3");
    let mut s = scene_base(&d, "live");
    for (n, body) in [(1, "boot one\n"), (2, "boot two\n"), (3, "boot three\n")] {
        let p = d.join(format!("serial-{n:02}.log"));
        std::fs::write(&p, body).unwrap();
        s.serial_list_paths.push(p.to_string_lossy().into_owned());
    }
    assert_five_faces("live 标准流三件", &s);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn parity_pack_frozen_standard_with_missing_fail() {
    let d = tmp_scene("fm");
    let mut s = scene_base(&d, "frozen");
    let p = d.join("serial-01.log");
    std::fs::write(&p, "boot\n").unwrap();
    s.serial_list_paths.push(p.to_string_lossy().into_owned());
    s.rc = ReconcileOutcome {
        pass_n: 0,
        missing: "bare-01".into(),
        face_n: 1,
        verdict: "FAIL",
    };
    assert_five_faces("frozen 缺件 FAIL", &s);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn parity_pack_image_leg_single_boot() {
    let d = tmp_scene("img");
    let mut s = scene_base(&d, "frozen");
    let img = d.join("disk.img");
    std::fs::write(&img, b"IMG".as_slice()).unwrap();
    let log = d.join("img-serial.log");
    std::fs::write(&log, "efi boot\n").unwrap();
    s.image = Some((
        img.to_string_lossy().into_owned(),
        log.to_string_lossy().into_owned(),
        "7".into(),
        "冻结件 platform_revision（x）".into(),
        1,
    ));
    s.rc = ReconcileOutcome {
        pass_n: 1,
        missing: String::new(),
        face_n: 1,
        verdict: "PASS",
    };
    // 镜像腿不清律钉板：SERIAL_LIST 内标准原件同时在席 + keep_log 关——
    // bash `[ -z "$IMAGE_FILE" ]` 守卫使 rm 循环整段不执行（注释「镜像腿
    // 日志随 $WORK 清」= 原件保留给调用方），镜像同形 → src_kept 全 true。
    // 无此件时 image 腿 src_kept 恒空向量，cleanup 守卫的 image 条删除
    // （M2 突变）零测红——首跑突变实证后补件。
    let stale = d.join("serial-stale.log");
    std::fs::write(&stale, "stale\n").unwrap();
    s.serial_list_paths = vec![stale.to_string_lossy().into_owned()];
    assert_five_faces("frozen 镜像腿", &s);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn parity_pack_live_image_leg() {
    let d = tmp_scene("limg");
    let mut s = scene_base(&d, "live");
    let img = d.join("disk.img");
    std::fs::write(&img, b"IMG".as_slice()).unwrap();
    let log = d.join("img-serial.log");
    std::fs::write(&log, "efi boot\n").unwrap();
    s.image = Some((
        img.to_string_lossy().into_owned(),
        log.to_string_lossy().into_owned(),
        "3".into(),
        "tools/abi.toml [platform].level（活树现值，mkimage 取值同源）".into(),
        1,
    ));
    s.kernel = None;
    // 镜像腿不清律 live 侧同钉（frozen 侧注记见上）。
    let stale = d.join("serial-stale.log");
    std::fs::write(&stale, "stale\n").unwrap();
    s.serial_list_paths = vec![stale.to_string_lossy().into_owned()];
    assert_five_faces("live 镜像腿", &s);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn parity_pack_ghost_row_occupies_slot_and_keeps_going() {
    let d = tmp_scene("ghost");
    let mut s = scene_base(&d, "live");
    let p1 = d.join("serial-01.log");
    std::fs::write(&p1, "one\n").unwrap();
    s.serial_list_paths = vec![
        p1.to_string_lossy().into_owned(),
        "".into(),
        d.join("ghost.log").to_string_lossy().into_owned(),
    ];
    assert_five_faces("幽灵行占号继续", &s);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn parity_pack_keep_log_exempts_cleanup() {
    let d = tmp_scene("keep");
    let mut s = scene_base(&d, "live");
    let p = d.join("serial-01.log");
    std::fs::write(&p, "kept\n").unwrap();
    s.serial_list_paths.push(p.to_string_lossy().into_owned());
    s.keep_log = true;
    assert_five_faces("BCTS_KEEP_LOG 豁免", &s);
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn parity_pack_missing_kernel_sha_empty() {
    let d = tmp_scene("nks");
    let mut s = scene_base(&d, "live");
    let p = d.join("serial-01.log");
    std::fs::write(&p, "x\n").unwrap();
    s.serial_list_paths.push(p.to_string_lossy().into_owned());
    s.kernel = Some(d.join("absent.elf").to_string_lossy().into_owned());
    assert_five_faces("内核缺席摘要空串", &s);
    let _ = std::fs::remove_dir_all(&d);
}
