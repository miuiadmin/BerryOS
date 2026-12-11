//! bctsrun 十五刀：步⑤结果包编排面镜像（现役单源 = `tools/bcts-run.sh`
//! :779-853——彻底 Rust 化轨道 b 层 #7 刀序末档十五刀，CLI 第二片落盘侧）。
//!
//! 十二刀已镜像 copy 段纯函数面（拷贝计划/read 计数律），本刀补编排面：
//! `mktemp -d` 结果目录 + `logs/` 拷贝执行 + KERNEL_SHA/ART_SHA/镜像 sha
//! 摘要（`sha256_of` 镜像——读失败 = 空串，bash 管道失败同形）+ VERDICT
//! 判定（MISSING 空 = PASS）+ `result_text` 落盘 `bcts-result.txt` + 串口
//! 原件清理（`BCTS_KEEP_LOG=1` 豁免；镜像腿不清）+ 尾段两行 stdout +
//! 出口码（PASS 0 / FAIL 1）。镜像腿/标准流双臂都在本刀（QEMU/串口语料
//! 采集面不在——SERIAL_LIST/IMG_LOG 以输入注入，归步④调用方）。
//!
//! 已知边界（诚实注记）：`cp` 失败的 stderr 形不逐字镜像（Rust 侧发
//! io::Error 原文，bash 侧为 cp 平台文案）；对拍面 = 退码/stdout/结果包
//! 件/logs 字节/清理位五面（cp ENOENT 的计数律与产物缺号律已由十二刀
//! parity 钉板）。
//!
//! SHA-256：`shasum -a 256 | cut` 子进程面 → `mkapp::cpio::sha256_hex`
//! 单解释器直连（berryassemble anchor 先例——path 依赖纯 std，零外部
//! 依赖纪律不破）。

use crate::copypack::{cleanup_paths, copy_plan_image, copy_plan_standard};
use crate::markers::{exit_code, result_text, tail_lines_verdict, ReconcileOutcome, ResultInput};

/// `sha256_of` 镜像（:260——shasum/sha256sum 输出首域；读失败 = 空串，
/// 结果包行落 `sha256:（…）` 形）。
pub fn sha256_of(path: &str) -> String {
    match std::fs::read(path) {
        Ok(data) => mkapp::cpio::sha256_hex(&data),
        Err(_) => String::new(),
    }
}

/// 镜像腿输入（`IMAGE_FILE` 非空态的五变量组）。
pub struct ImageInput {
    /// `IMAGE_FILE`（结果包 boot_image 行 + sha 源）。
    pub image_file: String,
    /// `IMG_LOG`（单 boot 串口日志原件）。
    pub img_log: String,
    /// `IMG_PR`（步④装载段已对账的版本声称位）。
    pub img_pr: String,
    /// `IMG_PR_ANCHOR`。
    pub img_pr_anchor: String,
    /// `N_BARE`（镜像腿判定面分母）。
    pub n_bare: usize,
}

/// 步⑤编排输入（全部已解析值；语料采集归步④调用方）。
pub struct PackInput {
    /// `live` | `frozen`。
    pub mode: &'static str,
    /// frozen 态冻结件路径（live = None）。
    pub frozen_file: Option<String>,
    /// 步①出口 TSV（frozen 四键自 META 行；live 态不消费）。
    pub entries: Vec<String>,
    /// 镜像腿组（标准流 = None，此时 kernel 须 Some）。
    pub image: Option<ImageInput>,
    /// 标准流内核路径（`KERNEL`）。
    pub kernel: Option<String>,
    /// `GATE_SUMMARY`（八刀出口）。
    pub gate_summary: String,
    /// 步④对账出口。
    pub rc: ReconcileOutcome,
    /// 标准流 SERIAL_LIST 全文（sed 输出形——read 语义见十二刀）。
    pub serial_list: String,
    /// `BCTS_KEEP_LOG` 豁免位（原件保留）。
    pub keep_log: bool,
}

/// 步⑤出口（结果目录 + 尾段 stdout + stderr + 出口码）。
pub struct PackOutcome {
    pub result_dir: std::path::PathBuf,
    pub stdout: Vec<String>,
    /// cp 失败行（`cp: <src>: <io 原文>`——二十二刀起缓冲收集供 pipeline
    /// 聚合，不再直接 eprintln；文案平台形非对拍面，orchestr 头注延续）。
    pub stderr: Vec<String>,
    pub code: i32,
}

/// `mktemp -d "${TMPDIR:-/tmp}/berryos-bcts-result.XXXXXX"` 镜像（随机
/// 段 6 位 hex；在席重试）。随机字母表与 mktemp 的 [A-Za-z0-9] 不同
/// （[0-9a-f]）——目录名形非对拍面（stdout/结果包内的目录串两侧各自
/// 归一后比对）。
fn mktemp_result_dir() -> std::path::PathBuf {
    // 真源 `"${TMPDIR:-/tmp}/berryos-bcts-result.XXXXXX"` 词面拼接：TMPDIR
    // 带尾斜杠（macOS just/cargo 环境 `…/T/`）即得 `T//berryos-bcts-result.x`
    // 双斜杠形——不去尾斜杠（与 mktemp 同形；结果包内路径串是对拍面，
    // 二十二刀 test-host 全链首跑咬出 trim 善意修正致 stdout 不等）。
    let base = std::env::var("TMPDIR").unwrap_or_default();
    let base = if base.is_empty() { "/tmp".to_string() } else { base };
    let mut seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0)
        ^ ((std::process::id() as u64) << 32);
    for _ in 0..128 {
        // xorshift64 → 取低 24 bit 六 hex 位。
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        let hex = format!("{seed:016x}");
        let suffix = &hex[hex.len() - 6..];
        let dir = result_dir_path(&base, suffix);
        if std::fs::create_dir(&dir).is_ok() {
            return dir;
        }
    }
    panic!("mktemp 结果目录 128 次重试全败（{base}）");
}

/// META 行四域（frozen 结果包四键源——awk `$2/$6/$7/$8` → 剥 `META\t`
/// 前缀后 idx 0/4/5/6；缺域 = 空串，awk 同形）。
fn meta_fields(entries: &[String]) -> Option<(String, String, String, String)> {
    let m = entries.first()?.strip_prefix("META\t")?;
    let f: Vec<&str> = m.split('\t').collect();
    Some((
        f.first().copied().unwrap_or("").to_string(),
        f.get(4).copied().unwrap_or("").to_string(),
        f.get(5).copied().unwrap_or("").to_string(),
        f.get(6).copied().unwrap_or("").to_string(),
    ))
}

/// libc strerror 文案镜像（cp / cat 报错尾段——bash `cp: x: No such file
/// or directory` 同形；三常见码 macOS/Linux 同词面，其余退 io 原文）。
pub fn io_strerror(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(2) => "No such file or directory".to_string(),
        Some(13) => "Permission denied".to_string(),
        Some(21) => "Is a directory".to_string(),
        _ => e.to_string(),
    }
}

/// cp 失败行按宿主取形。macOS（BSD cp）是 `cp: <src>: <strerror>`；GNU coreutils
/// 按 errno 分形——ENOENT `cannot stat '<src>'`、EACCES `cannot open '<src>'`、
/// EISDIR `-r not specified; omitting directory '<src>'`，源名带单引号。对拍面是
/// stderr 逐行全等，写死 BSD 形在 Linux 宿主上必红（2026-12-11 Linux 宿主首跑
/// 实抓，parity_pipeline 的 cat ENOENT 继续腿）。
fn cp_err_line(src: &str, e: &std::io::Error) -> String {
    let why = io_strerror(e);
    #[cfg(target_os = "macos")]
    {
        let _ = e.raw_os_error();
        format!("cp: {src}: {why}")
    }
    #[cfg(not(target_os = "macos"))]
    {
        match e.raw_os_error() {
            Some(2) => format!("cp: cannot stat '{src}': {why}"),
            Some(13) => format!("cp: cannot open '{src}': {why}"),
            Some(21) => format!("cp: -r not specified; omitting directory '{src}'"),
            _ => format!("cp: '{src}': {why}"),
        }
    }
}

/// 结果目录路径词面拼接（bash `"${TMPDIR:-/tmp}/berryos-bcts-result.X"`）：
/// 字符串拼接而非 `Path::join`——join 吃 base 尾斜杠，TMPDIR 带尾 `/`
/// （macOS just/cargo 环境 `…/T/`）时与 bash 双斜杠形不同源（结果包内
/// 路径串是对拍面；二十二刀 test-host 全链首跑咬出 trim + join 两层善意
/// 修正）。
fn result_dir_path(base: &str, suffix: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{base}/berryos-bcts-result.{suffix}"))
}

/// 步⑤编排主面（:779-853 逐字镜像——段内序：结果目录 → copy 段 → 摘要
/// → VERDICT → 结果包落盘 → 原件清理 → 尾段两行 → 出口码）。
pub fn run_pack(inp: &PackInput) -> PackOutcome {
    // RESULT_DIR + logs/。
    let result_dir = mktemp_result_dir();
    let logs_dir = result_dir.join("logs");
    let _ = std::fs::create_dir_all(&logs_dir);

    // copy 段（i 计数律 = 计划长——空行照编号；cp 失败 stderr 诚实发
    // io 原文后继续，bash 无 set -e 同形不短路）。
    let plans = match &inp.image {
        Some(im) => copy_plan_image(&im.img_log),
        None => copy_plan_standard(&inp.serial_list),
    };
    let mut cp_errs: Vec<String> = Vec::new();
    for p in &plans {
        if let Err(e) = std::fs::copy(&p.src, logs_dir.join(&p.dest)) {
            cp_errs.push(cp_err_line(&p.src, &e));
        }
    }

    // 摘要（KERNEL_SHA 标准流；ART_SHA frozen；boot_image_sha 镜像腿）。
    let kernel_sha = inp.kernel.as_deref().map(sha256_of);
    let frozen_sha = inp.frozen_file.as_deref().map(sha256_of);
    let kernel = inp.kernel.as_deref().zip(kernel_sha.as_deref());
    let frozen = inp.frozen_file.as_deref().zip(frozen_sha.as_deref());
    let image_sha = inp.image.as_ref().map(|im| sha256_of(&im.image_file));
    let image = inp.image.as_ref().map(|im| {
        (
            im.image_file.as_str(),
            image_sha.as_deref().unwrap_or(""),
            im.img_pr.as_str(),
            im.img_pr_anchor.as_str(),
            im.n_bare,
        )
    });
    let meta = if inp.mode == "frozen" {
        meta_fields(&inp.entries)
    } else {
        None
    };

    // VERDICT（MISSING 空 = PASS——reconcile 已定 verdict，此处零重算）。
    let input = ResultInput {
        mode: inp.mode,
        frozen,
        meta: meta.as_ref().map(|(a, b, c, d)| (a.as_str(), b.as_str(), c.as_str(), d.as_str())),
        image,
        kernel: kernel.as_ref().copied(),
        gate_summary: &inp.gate_summary,
        rc: &inp.rc,
        n_logs: plans.len(),
    };
    let text = result_text(&input);
    let _ = std::fs::write(result_dir.join("bcts-result.txt"), text);

    // 原件清理（标准流 + 未豁免；rm -f 缺席静默——read 语义同十二刀）。
    if inp.image.is_none() && !inp.keep_log {
        for p in cleanup_paths(&inp.serial_list) {
            let _ = std::fs::remove_file(p);
        }
    }

    let rd = result_dir.to_string_lossy().into_owned();
    PackOutcome {
        result_dir,
        stdout: tail_lines_verdict(&inp.rc, &rd),
        stderr: cp_errs,
        code: exit_code(&inp.rc),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_dir_path_bash_literal_join() {
        // 尾斜杠 base → 双斜杠（bash 词面同形）；无尾斜杠 → 单斜杠。
        assert_eq!(
            result_dir_path("/tmp/T/", "ab12cd").to_string_lossy(),
            "/tmp/T//berryos-bcts-result.ab12cd"
        );
        assert_eq!(
            result_dir_path("/tmp/T", "ab12cd").to_string_lossy(),
            "/tmp/T/berryos-bcts-result.ab12cd"
        );
    }

    #[test]
    fn sha256_of_known_vector_and_missing() {
        let d = std::env::temp_dir().join(format!("bctsrun-orch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("abc.bin");
        std::fs::write(&f, b"abc").unwrap();
        assert_eq!(
            sha256_of(&f.to_string_lossy()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 读失败 = 空串（bash 管道失败后变量空同形）。
        assert_eq!(sha256_of(&d.join("absent.bin").to_string_lossy()), "");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn meta_fields_four_domains() {
        let e = vec!["META\t3\t32\t90\t1\t51932bff\ttools/abi.toml\tsha256:d47".to_string()];
        assert_eq!(
            meta_fields(&e).unwrap(),
            (
                "3".into(),
                "51932bff".into(),
                "tools/abi.toml".into(),
                "sha256:d47".into()
            )
        );
        // live：首行 MARK → None。
        assert!(meta_fields(&vec!["MARK\tbare\ta\tX".into()]).is_none());
        // 短 META：缺域空串（awk 同形）。
        let e = vec!["META\t3".to_string()];
        assert_eq!(
            meta_fields(&e).unwrap(),
            ("3".into(), "".into(), "".into(), "".into())
        );
    }

    #[test]
    fn mktemp_shape_and_unique() {
        let a = mktemp_result_dir();
        let b = mktemp_result_dir();
        let name = a.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with("berryos-bcts-result."), "{name}");
        let suffix = &name["berryos-bcts-result.".len()..];
        assert_eq!(suffix.len(), 6, "{name}");
        assert!(suffix.bytes().all(|c| c.is_ascii_hexdigit()), "{name}");
        assert_ne!(a, b);
        let _ = std::fs::remove_dir_all(a);
        let _ = std::fs::remove_dir_all(b);
    }

    #[test]
    fn run_pack_live_standard_smoke() {
        let d = std::env::temp_dir().join(format!("bctsrun-orch-smoke-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let lg = d.join("serial-01.log");
        std::fs::write(&lg, "boot one\n").unwrap();
        let k = d.join("kernel.elf");
        std::fs::write(&k, b"ke").unwrap();
        let list = format!("{}\n", lg.to_string_lossy());
        let o = run_pack(&PackInput {
            mode: "live",
            frozen_file: None,
            entries: vec![
                "MARK\tbare\tbare-01\tX ok".into(),
                "GATE\tabi-check\tjust abi-check".into(),
            ],
            image: None,
            kernel: Some(k.to_string_lossy().into_owned()),
            gate_summary: "abi-check: PASS".into(),
            rc: ReconcileOutcome {
                pass_n: 1,
                missing: String::new(),
                face_n: 1,
                verdict: "PASS",
            },
            serial_list: list,
            keep_log: false,
        });
        assert_eq!(o.code, 0);
        assert!(o.result_dir.join("bcts-result.txt").is_file());
        assert!(o.result_dir.join("logs/boot-01.log").is_file());
        assert!(o.stdout[0].contains("verdict = PASS（1/1"));
        // 原件已清 + 结果包 kernel 双行在席。
        assert!(!lg.exists());
        let text = std::fs::read_to_string(o.result_dir.join("bcts-result.txt")).unwrap();
        assert!(text.contains("kernel_image"));
        let _ = std::fs::remove_dir_all(&o.result_dir);
        let _ = std::fs::remove_dir_all(&d);
    }
}
