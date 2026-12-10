//! bctsrun 二十二刀：CLI 收官·标准流非 dry 臂粘合面（现役单源 =
//! `tools/bcts-run.sh` :631-647（步③）/ :736-754（步④标准流）/ :757-853
//! （步④对账 + 步⑤）——彻底 Rust 化轨道 b 层 #7 刀序末档二十二刀）。
//!
//! 八刀（gates）/二十一刀（smokeexec）/十一刀（smokeload）/九刀（markers
//! reconcile）/十五刀（orchestr run_pack）已各自镜像纯面与进程面——本刀
//! 只做**粘合**：按真源段序把这些件串成标准流非 dry 全链，逐段 stdout /
//! stderr / 退码同形，零重算零新判定。
//!
//! 段序（真源逐字）：
//! 1. 步③ host 门禁（:631-647）→ `gates::host_gates`；任一拒 → 总退 1
//!    （stdout 门禁行 + stderr 拒面已发；步④⑤不跑）；
//! 2. 步④标准流（:736-744）→ `smokeexec::kernel_path`（None → stderr
//!    `kernel_fail_line` 退 1）→ stdout `replay_line` → `launch_smoke`
//!    （rc≠0 或发射失败 → stderr `smoke_fail_line` + `tail -40` 退 1）→
//!    stdout `smoke_ok_line`；
//! 3. 步④装载段（:745-753）→ `smokeload::serial_log_paths` / `n_logs` /
//!    `concat_corpus`（`N_LOGS < 1` → stderr「未取到保留串口日志」退 1）；
//! 4. 步④对账（:757-776）→ `markers::reconcile(image=false)`；
//! 5. 步⑤（:779-853）→ `orchestr::run_pack`（结果包 + 尾段两行 + 出口码）。
//!
//! 装载段尾行丢语义（十一刀钉序注记）：真源 while-read 读列表文件——
//! 尾行无换行的路径 `read` 退非零被静默丢，corpus 缺它而 N_LOGS 含它。
//! 镜像以 `smokeload` 序列化后的列表文本为源逐行走 read 语义（见
//! `corpus_from_serial_list`），与真源同形（尾行丢 → 对账 MISSING 兜底
//! 暴露）。
//!
//! 镜像腿（`--image`，:660-733 QEMU 轮询 + smoke-image.sh）进程面 = 二十四刀
//! `imgexec::run_image_exec`；本刀（二十五刀）补其 CLI 粘合 `run_image`：
//! 步③门禁 → `run_image_exec`（img_fail → 退 1，步④续/⑤不跑）→ 步④续
//! `markers::reconcile(image=true)`（:757-776）→ 步⑤ `orchestr::run_pack`
//! （image=Some——boot_image 三行 + `image_boot = PASS` + 单 boot copy +
//! `serial_logs = logs/boot-01.log（镜像腿单 boot）`，均已由十五刀镜像）。
//! `main.rs` 对该臂**不再让位 bash**——bcts-run.sh 五步全谱 CLI 镜像收官。
//!
//! 输出缓冲策略：真源 stdout 与 stderr 实时交错；镜像按流分别缓冲
//! （parity 对拍面 = 两流分别逐行全等 + 退码 + 结果包字节）。段内序在
//! 缓冲内保持（步③门禁行与 PASS 行交错、拒面 FAIL 行与日志尾交错均
//! 保持原序）。

use std::path::{Path, PathBuf};

use crate::gates::{gate_log_name, host_gates, GateOutcome};
use crate::imgexec::{run_image_exec, Clock, ImageExecInput};
use crate::load::LoadOutcome;
use crate::markers::reconcile;
use crate::orchestr::{io_strerror, run_pack, ImageInput, PackInput};
use crate::smokeexec::{
    kernel_fail_line, kernel_path, launch_smoke, replay_line, smoke_fail_line, smoke_ok_line,
    tail_lines,
};
use crate::smokeload::count_nonempty;

/// 标准流全链出口（stdout/stderr 逐行 + 退码）。
#[derive(Debug, Clone, PartialEq)]
pub struct PipelineOutcome {
    /// stdout 逐行（门禁行 / PASS 行 / 复跑行 / smoke 行 / 尾段两行）。
    pub stdout: Vec<String>,
    /// stderr 逐行（拒面行 + 日志尾；全过 = 空）。
    pub stderr: Vec<String>,
    /// 退码（真源同形：门禁拒 / kernel 解析失败 / smoke 非零 / 零保留
    /// 日志 / verdict FAIL = 1；全过 = 0）。
    pub code: i32,
    /// 结果目录（步⑤产；步⑤未达 = None）。
    pub result_dir: Option<PathBuf>,
}

/// 步④装载段空集守卫文案（:747 词面，stderr）。
pub fn no_serial_logs_line() -> &'static str {
    "bcts: FAIL: 未取到保留串口日志（SMOKE_KEEP_LOG 未生效？）"
}

/// `sed -n 's/^smoke: 串口日志保留：//p'` 写文件形镜像（:746）：逐行
/// 剥前缀输出并各带换行；**输入末行无换行则输出末行同样无换行**（sed
/// 自身语义，smokeload 钉序注记）。此形直接喂 `corpus_from_serial_list`
/// / `run_pack`（read 语义消费——尾行无换行被丢）。
fn serial_list_sed(smoke_out: &str) -> String {
    let mut out = String::new();
    let body = smoke_out.strip_suffix('\n').unwrap_or(smoke_out);
    let trailing_nl = body.len() != smoke_out.len();
    let lines: Vec<&str> = body.split('\n').collect();
    for (i, line) in lines.iter().enumerate() {
        if let Some(rest) = line.strip_prefix("smoke: 串口日志保留：") {
            out.push_str(rest);
            let is_last = i + 1 == lines.len();
            if !(is_last && !trailing_nl) {
                out.push('\n');
            }
        }
    }
    out
}

/// 装载段读入语义（:750-753 `while IFS= read -r lg; do cat "$lg" >> …`）：
/// 列表文本逐行走 read——**尾行无换行的路径被静默丢**（read 退非零）；
/// 空行照走（`cat ""` ENOENT）；文件缺席 `cat` 报错到 stderr 并继续
/// （bash 无 set -e 同形，corpus 缺该件）。返回 (corpus, cat 失败
/// stderr 行)。
///
/// 与 `smokeload::concat_corpus`（已读文本序拼接）同核：本面补「读文件
/// + read 尾行语义 + cat ENOENT 文案」三件进程侧面。
fn corpus_from_serial_list(serial_list: &str) -> (String, Vec<String>) {
    let mut corpus = String::new();
    let mut errs = Vec::new();
    // read 语义：每条以 '\n' 终结才进循环；末尾无 '\n' 残片 = 尾行丢。
    let mut rest = serial_list;
    while let Some(i) = rest.find('\n') {
        let cur = &rest[..i];
        match std::fs::read(cur) {
            Ok(t) => corpus.push_str(&String::from_utf8_lossy(&t)),
            Err(e) => errs.push(format!("cat: {cur}: {}", io_strerror(&e))),
        }
        rest = &rest[i + 1..];
    }
    (corpus, errs)
}


/// 标准流非 dry 全链（步③→④→⑤）。
///
/// - `o` = 步①②出口（`load_entries`）；
/// - `repo` = 仓根（门禁 cmd cwd / cargo metadata cwd / sha256 相对路径面）；
/// - `work` = `$WORK`（门禁日志 + smoke.out 落点）；
/// - `mode` / `frozen_file` = `MODE` / `FROZEN_FILE`；
/// - `keep_log` = `BCTS_KEEP_LOG` 豁免位；
/// - `smoke_sh` = `$SCRIPT_DIR/smoke.sh` 入参化（parity 以 stub 顶替做零
///   QEMU 对拍；None = `repo/tools/smoke.sh` 真路径）。
pub fn run_standard(
    o: &LoadOutcome,
    repo: &Path,
    work: &Path,
    mode: &'static str,
    frozen_file: Option<String>,
    keep_log: bool,
    smoke_sh: Option<&Path>,
) -> PipelineOutcome {
    let repo_s = repo.to_string_lossy().into_owned();
    let mut stdout: Vec<String> = Vec::new();
    let mut stderr: Vec<String> = Vec::new();

    // 步③：host 门禁前置同跑（:631-647）。
    let g: GateOutcome = host_gates(o, &repo_s, work);
    stdout.extend(g.stdout.iter().cloned());
    stderr.extend(g.stderr.iter().cloned());
    if !g.ok {
        return PipelineOutcome {
            stdout,
            stderr,
            code: 1,
            result_dir: None,
        };
    }

    // 步④标准流：内核路径解析（:736）。
    let kernel = match kernel_path(repo) {
        Some(k) => k,
        None => {
            stderr.push(kernel_fail_line().to_string());
            return PipelineOutcome {
                stdout,
                stderr,
                code: 1,
                result_dir: None,
            };
        }
    };
    stdout.push(replay_line(&kernel));

    // 步④标准流：smoke.sh 子进程（:739-743）。
    let smoke_path = smoke_sh.map(Path::to_path_buf).unwrap_or_else(|| repo.join("tools/smoke.sh"));
    let launch = launch_smoke(&smoke_path, work);
    let smoke_ok = launch.as_ref().map(|l| l.ok()).unwrap_or(false);
    let smoke_log = launch.map(|l| l.log).unwrap_or_default();
    if !smoke_ok {
        stderr.push(smoke_fail_line().to_string());
        stderr.extend(tail_lines(&smoke_log, 40));
        return PipelineOutcome {
            stdout,
            stderr,
            code: 1,
            result_dir: None,
        };
    }
    stdout.push(smoke_ok_line().to_string());

    // 步④装载段（:745-753）：保留行 → SERIAL_LIST → N_LOGS 守卫 → corpus。
    let serial_list_text = serial_list_sed(&smoke_log);
    let n_logs_v = count_nonempty(&serial_list_text);
    if n_logs_v < 1 {
        stderr.push(no_serial_logs_line().to_string());
        return PipelineOutcome {
            stdout,
            stderr,
            code: 1,
            result_dir: None,
        };
    }
    let (corpus, cat_errs) = corpus_from_serial_list(&serial_list_text);
    stderr.extend(cat_errs);

    // 步④对账（:757-776）。
    let rc = reconcile(o, &corpus, false);

    // 步⑤（:779-853）。
    let pack = run_pack(&PackInput {
        mode,
        frozen_file,
        entries: o.entries.clone(),
        image: None,
        kernel: Some(kernel),
        gate_summary: g.summary.clone(),
        rc: rc.clone(),
        serial_list: serial_list_text,
        keep_log,
    });
    stdout.extend(pack.stdout.iter().cloned());
    stderr.extend(pack.stderr.iter().cloned());
    PipelineOutcome {
        stdout,
        stderr,
        code: pack.code,
        result_dir: Some(pack.result_dir),
    }
}

/// 镜像腿非 dry 全链输入（二十五刀；`main.rs` `--image` 臂消费——全部已解析
/// 值，env 读取归调用方）。
pub struct ImageArmInput<'a> {
    /// `QEMU_BIN`（已解析 `${QEMU:-qemu-system-aarch64}`）。
    pub qemu_bin: &'a str,
    /// `FW_CODE`（已解析 `${AAVMF_CODE:-…}`）。
    pub fw_code: &'a str,
    /// `IMG_DEADLINE`（已解析 `${BCTS_IMG_DEADLINE:-360}`）。
    pub img_deadline: u64,
    /// `IMAGE_FILE`（`--image` 归一后绝对形）。
    pub image_file: &'a str,
    /// fifo 基目录（真源 `${TMPDIR:-/tmp}`；parity 入参化）。
    pub fifo_base: &'a Path,
    /// `PATH`（`command -v` 源；parity 入参化）。
    pub path_env: &'a str,
    /// 时钟（真跑 `SystemClock`；parity 注入确定性零间隔）。
    pub clock: &'a dyn Clock,
}

/// 镜像腿非 dry 全链（步③ → :669-729 → 步④续 → 步⑤；真源 :631-647 /
/// :661-729 / :757-853 镜像）。`o` = 步①②出口；`repo` = 仓根（门禁 cmd
/// cwd）；`work` = `$WORK`（门禁日志 + vars.fd + img-serial.log 落点）；
/// `mode` / `frozen_file` = `MODE` / `FROZEN_FILE`。
///
/// 段序（真源逐字）：
/// 0. 步② 的 stdout（`o.pre_stdout`——真源 :607 `img_pr_check` 由 python 直出的
///    「版本声称位对账 ok」行；真源在 `--dry` 块之前打出，dry 与非 dry 都在
///    stdout 首行。镜像原先只在 `--dry` 回显里带它，非 dry 镜像腿丢了这一行
///    ——2026-12-03 镜像腿真靴实抓：真源 stdout 首行有、bin 没有。对拍见
///    `tests/parity_cli.rs::parity_cli_image_arm_stdout_head_version_ok_line`）；
/// 1. 步③ host 门禁 → `gates::host_gates`；任一拒 → 总退 1（镜像腿与标准流
///    同走步③，真源 :631-647 在 `if [ -n "$IMAGE_FILE" ]` 之前）；
/// 2. 镜像腿 :669-729 → `imgexec::run_image_exec`；img_fail（守卫拒 / vars.fd
///    / mkfifo / QEMU 提前退出 / 超时 / banner 门）→ stderr 三段已发、退 1
///    （步④续/⑤不跑——真源 `img_fail` 内 `exit 1`）；
/// 3. 步④续 :757-776 → `markers::reconcile(image=true)`（语料 = img-serial.log
///    全文 = 真源 `CORPUS="$IMG_LOG"`）；
/// 4. 步⑤ :779-853 → `orchestr::run_pack(image=Some(ImageInput))`——`IMG_PR` /
///    `IMG_PR_ANCHOR` / `N_BARE` 取自 `o`（步①② `img_pr_check` 已对账）；
///    真源 `FACE_N=$N_BARE` 在 :773 赋值、`reconcile` 内同取 `o.n_bare`。
pub fn run_image(o: &LoadOutcome, repo: &Path, work: &Path, mode: &'static str, frozen_file: Option<String>, arm: &ImageArmInput) -> PipelineOutcome {
    let repo_s = repo.to_string_lossy().into_owned();
    // 步② 装载期 stdout（版本声称位对账 ok 行）排在步③回显之前——真源次序。
    let mut stdout: Vec<String> = o.pre_stdout.clone();
    let mut stderr: Vec<String> = Vec::new();

    // 步③：host 门禁前置同跑（:631-647）。
    let g: GateOutcome = host_gates(o, &repo_s, work);
    stdout.extend(g.stdout.iter().cloned());
    stderr.extend(g.stderr.iter().cloned());
    if !g.ok {
        return PipelineOutcome { stdout, stderr, code: 1, result_dir: None };
    }

    // 镜像腿 :669-729（二十四刀进程面；img_fail = stderr 三段 + 退 1）。
    let x = run_image_exec(
        &ImageExecInput {
            qemu_bin: arm.qemu_bin,
            fw_code: arm.fw_code,
            image_file: arm.image_file,
            img_deadline: arm.img_deadline,
            work,
            fifo_base: arm.fifo_base,
            outcome: o,
        },
        arm.path_env,
        arm.clock,
    );
    stdout.extend(x.stdout.iter().cloned());
    stderr.extend(x.stderr.iter().cloned());
    if x.code != 0 {
        return PipelineOutcome { stdout, stderr, code: 1, result_dir: None };
    }

    // 步④续（:757-776）：镜像腿只回放 bare 相；语料 = img-serial.log 全文。
    let rc = reconcile(o, &x.log, true);

    // 步⑤（:779-853）：image=Some 臂——boot_image 三行 + image_boot 行 + 单 boot copy。
    let pack = run_pack(&PackInput {
        mode,
        frozen_file,
        entries: o.entries.clone(),
        image: Some(ImageInput {
            image_file: arm.image_file.to_string(),
            img_log: work.join(crate::imgexec::IMG_SERIAL_LOG).to_string_lossy().into_owned(),
            img_pr: o.img_pr.map(|v| v.to_string()).unwrap_or_default(),
            img_pr_anchor: o.img_pr_anchor.clone().unwrap_or_default(),
            n_bare: o.n_bare,
        }),
        kernel: None,
        gate_summary: g.summary.clone(),
        rc: rc.clone(),
        serial_list: String::new(),
        keep_log: false,
    });
    stdout.extend(pack.stdout.iter().cloned());
    stderr.extend(pack.stderr.iter().cloned());
    PipelineOutcome { stdout, stderr, code: pack.code, result_dir: Some(pack.result_dir) }
}

/// 门禁日志名（八刀 `gate_log_name` 透传——parity 消费面）。
pub fn gate_log(gid: &str) -> String {
    gate_log_name(gid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_list_sed_bash_shape() {
        // 常规：保留行各带换行；非保留行丢。
        let s = "a\nsmoke: 串口日志保留：/p/1.log\nb\nsmoke: 串口日志保留：/p/2.log\n";
        assert_eq!(serial_list_sed(s), "/p/1.log\n/p/2.log\n");
        // 末行无换行且为保留行 → 输出末行同样无换行（sed 自身语义）。
        let s2 = "x\nsmoke: 串口日志保留：/p/1.log";
        assert_eq!(serial_list_sed(s2), "/p/1.log");
        // 末行无换行但非保留行 → 最后保留行照带换行。
        let s3 = "smoke: 串口日志保留：/p/1.log\ntrailer";
        assert_eq!(serial_list_sed(s3), "/p/1.log\n");
        assert_eq!(serial_list_sed(""), "");
        // 行内前缀不在行首不剥。
        assert_eq!(serial_list_sed("x smoke: 串口日志保留：/p\n"), "");
    }

    #[test]
    fn corpus_read_tail_drop_and_cat_enoent() {
        let d = std::env::temp_dir().join(format!("bctsrun-pipe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let a = d.join("a.log");
        std::fs::write(&a, b"A1\nA2\n").unwrap();
        // 尾行无换行 → 丢（corpus 缺 a）；在席件缺席 → cat ENOENT 行 + 继续。
        let (c1, e1) = corpus_from_serial_list(&format!("{}/nope.log\n", d.display()));
        assert_eq!(c1, "");
        assert_eq!(e1.len(), 1);
        assert_eq!(
            e1[0],
            format!("cat: {}/nope.log: No such file or directory", d.display())
        );
        let (c2, e2) = corpus_from_serial_list(&format!("{}\n", a.display()));
        assert_eq!(c2, "A1\nA2\n");
        assert!(e2.is_empty());
        let (c3, _) = corpus_from_serial_list(&format!("{}", a.display()));
        assert_eq!(c3, "", "尾行无换行须丢");
        // 空行照走：cat "" ENOENT。
        let (c4, e4) = corpus_from_serial_list("\n");
        assert_eq!(c4, "");
        assert_eq!(e4, vec!["cat: : No such file or directory".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn gate_log_delegates() {
        assert_eq!(gate_log("abi"), "gate-abi.log");
    }
}
