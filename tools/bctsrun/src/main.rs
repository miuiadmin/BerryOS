//! bctsrun CLI（b 层 #7 刀序末档·十四刀 + 二十二刀收官）：
//! `tools/bcts-run.sh` 决策面镜像——参数段（args.rs）→ Tier 2 分流
//! （dry/run）→ Tier 1 装载/守卫（load.rs）→ `--dry` 回显（load.rs）→
//! **标准流非 dry 全链**（二十二刀 `pipeline::run_standard`：步③门禁 →
//! 步④ smoke 复跑 → 对账 → 步⑤结果包，真源 :631-853 镜像）。`--selftest`
//! 自十九刀起换轨为十八刀 `runner::run_selftest`（38 腿序现场编排面——
//! 真源 :380-554 镜像）；**镜像腿**（`--image`）自二十五刀起换轨为
//! `pipeline::run_image`（步③门禁 → 二十四刀 `imgexec::run_image_exec` → 步④续
//! 对账 → 步⑤结果包，真源 :631-647 / :661-729 / :757-853 镜像）。
//! bcts-run.sh 五步全谱 CLI 镜像至此收官——**零让位臂**（十九刀前
//! `--selftest` / 二十二刀前非 dry / 二十五刀前 `--image` 三臂曾让位 bash
//! 同参重跑退码透传）。
//!
//! 仓根发现：argv[0] 不可靠（PATH/相对形浮动）；lib 测试走
//! CARGO_MANIFEST_DIR 锚，bin 面 = tools/ 目录向上发现（gensourceindex
//! `repo_tools_dir` 同款先例）：bin 所在 = <repo>/tools/bctsrun/target/
//! <triple>/{debug,release}/bctsrun —— 向上 4 级 = bctsrun → tools →
//! repo；另备 cwd 回退链（cargo run 在仓根跑时 target/ 也在仓根）。

use std::path::PathBuf;

use bctsrun::load::{self, load_entries};
use bctsrun::runner::{self, Prelude};
use bctsrun::{pipeline, reconcile, resolve_args, t2echo};

/// 仓根发现（main.rs :26 repo_tools_dir 同款先例的 bin 面）。
/// 依次尝试：exe 路径向上 4 级（bctsrun→tools→repo）→ cwd 向上查
/// tools/bcts-run.sh 在席 → cwd 本身。
fn repo_root() -> PathBuf {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        // <repo>/tools/bctsrun/target/<triple>/<mode>/bctsrun
        let mut p = exe.clone();
        for _ in 0..4 {
            p = match p.parent() {
                Some(d) => d.to_path_buf(),
                None => break,
            };
        }
        candidates.push(p);
    }
    // cwd 向上链（cargo run 缺省 cwd = 仓根）。
    let mut cwd = std::env::current_dir().unwrap_or_default();
    loop {
        candidates.push(cwd.clone());
        match cwd.parent() {
            Some(p) if p != cwd => cwd = p.to_path_buf(),
            _ => break,
        }
    }
    for c in candidates {
        if c.join("tools/bcts-run.sh").is_file() {
            return c;
        }
    }
    std::env::current_dir().unwrap_or_default()
}

/// 镜像腿非 dry（二十五刀换轨；真源 :661-729 + :757-853 镜像 =
/// `pipeline::run_image`）。壳变量现场镜像：
/// - `QEMU_BIN=${QEMU:-qemu-system-aarch64}` / `FW_CODE=${AAVMF_CODE:-…}` /
///   `IMG_DEADLINE=${BCTS_IMG_DEADLINE:-360}`（:669-673 三赋值——缺省取
///   imglaunch 常量，与 bash `${X:-…}` 右值逐字同源；坏值 = 真源无帽死循环
///   面，镜像 loud 拒 stderr 单行退 1——`imglaunch::parse_img_deadline`）；
/// - `IMG_FIFO=$(mktemp "${TMPDIR:-/tmp}/berryos-bcts-img-fifo.XXXXXX")`（:676）
///   → fifo 基目录 = `std::env::temp_dir()`（`${TMPDIR:-/tmp}` 同形）；
/// - `trap 'img_stop; rm -rf "$WORK"' EXIT`（:226）→ `run_image` 内 img_stop
///   已随到齐/拒面显式收尾，`WORK` 出口前 `remove_dir_all`（结果包在
///   RESULT_DIR 独立目录不受累——标准流臂同形）。
///
/// 出口协议 = 真源同形：两流逐行 + 退码（img_fail / verdict FAIL = 1）。
fn image_arm(o: &bctsrun::LoadOutcome, r: &bctsrun::Resolved, repo: &PathBuf, work: &std::path::Path) -> ! {
    let qemu_bin = std::env::var("QEMU").unwrap_or_else(|_| bctsrun::imglaunch::DEFAULT_QEMU_BIN.to_string());
    let fw_code = std::env::var("AAVMF_CODE").unwrap_or_else(|_| bctsrun::imglaunch::DEFAULT_FW_CODE.to_string());
    // 坏值 / 非 UTF-8 env 值 loud 拒（不回落缺省）；`WORK` 已在建点之后
    // → 早退前先清（trap EXIT 镜像），结果包尚未落盘不受累。
    let img_deadline: u64 = match bctsrun::imglaunch::parse_img_deadline(std::env::var_os("BCTS_IMG_DEADLINE")) {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_dir_all(work);
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let fifo_base = std::env::temp_dir();
    let path_env = std::env::var("PATH").unwrap_or_default();
    let mode = match r.mode {
        bctsrun::Mode::Live => "live",
        bctsrun::Mode::Frozen => "frozen",
    };
    let clock = bctsrun::imgexec::SystemClock::new();
    let out = pipeline::run_image(
        o,
        repo,
        work,
        mode,
        if mode == "frozen" { Some(r.frozen_file.clone()) } else { None },
        &pipeline::ImageArmInput {
            qemu_bin: &qemu_bin,
            fw_code: &fw_code,
            img_deadline,
            image_file: &r.image_file,
            fifo_base: &fifo_base,
            path_env: &path_env,
            clock: &clock,
        },
    );
    let _ = std::fs::remove_dir_all(work);
    for l in &out.stdout {
        println!("{l}");
    }
    for l in &out.stderr {
        eprintln!("{l}");
    }
    std::process::exit(out.code);
}

/// `--selftest`（十九刀换轨；真源 :380-554 镜像 = 十八刀 `runner::run_selftest`）。
///
/// 壳变量现场镜像：真源 `WORK=$(mktemp -d "${TMPDIR:-/tmp}/berryos-bcts-work.XXXXXX")`
/// + `trap 'rm -rf "$WORK"' EXIT`（:225-226，先于 selftest 段）；四个合成
/// 现场目录 `BAD/BAD2/BAD3/IMGBAD` 同走 `${TMPDIR:-/tmp}`，真源逐段 `rm -rf`
/// 而镜像在编排期只布置不清——本臂收口统一清本进程 pid 名下件（真源
/// IMGBAD :545 段尾清亦镜像缺失，归本处）。`REPO` = 仓根（真源 :93 `cd "$SCRIPT_DIR/.."`
/// 后 `REPO=$(pwd)`——与调用方 cwd 无关）；`FROZEN_HOME` = `<repo>/tools/bcts/frozen`；
/// `TIER1_FLOOR_LIVE` = 91（真源 :102 在册常量）。
///
/// 出口协议 = 真源同形：绿行 stdout / 红腿行 + FAIL 收口 stderr / 退码。
fn selftest_arm(repo: &PathBuf) -> ! {
    let tmp_base = std::env::temp_dir();
    let pid = std::process::id();
    let work = runner::mktemp_work(&tmp_base);
    // 信号清场（真源 :226 trap 的信号臂——见 sigclean 头注）：38 腿编排面
    // 秒级，信号窗口小但同一 trap 语义；注册失败不阻断。
    if let Err(sig) = bctsrun::sigclean::register(&work) {
        eprintln!("bcts: 信号清场注册失败（sig {sig}），按缺省处置");
    }
    let tools = repo.join("tools");
    let frozen_home = tools.join("bcts/frozen");
    let pre = Prelude {
        script_dir: &tools,
        repo,
        work: &work,
        frozen_home: &frozen_home,
        floor_live: 91,
    };
    let r = runner::run_selftest(&pre, &tmp_base);
    // 现场清理（trap 镜像——先于出口，输出已全量缓冲）：WORK + 本进程
    // pid 名下的合成现场目录族（`mktemp_like` 命名律 berryos-bcts-<tag>-<pid>-*；
    // 只清本进程名下件，不触碰 tmp 基目录他进程件）。
    let _ = std::fs::remove_dir_all(&work);
    if let Ok(entries) = std::fs::read_dir(&tmp_base) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if runner::is_scene_dir_of(&name, pid) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
    let (out, err, code) = match r {
        Ok(v) => v,
        Err(e) => (Vec::new(), vec![e], 1),
    };
    for l in &out {
        println!("{l}");
    }
    for l in &err {
        eprintln!("{l}");
    }
    std::process::exit(code);
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    let repo_path = repo_root();
    let repo = repo_path.to_string_lossy().into_owned();

    // 参数段（:117-221 镜像 = args.rs；拒面文案/退码逐字）。
    let r = match resolve_args(&argv, &repo, std::env::var("BCTS_FROZEN").ok().as_deref()) {
        Ok(r) => r,
        Err((msg, code)) => {
            eprintln!("{msg}");
            std::process::exit(code);
        }
    };

    // --selftest：十九刀换轨——十八刀编排面真跑（不再让位 bash）。
    if r.selftest {
        selftest_arm(&repo_path);
    }

    // Tier 2 分流（:556-565 镜像；零 QEMU——v0 无 wire 回放）。
    if r.tier == 2 {
        match t2echo::t2_load(&r.frozen_file) {
            Err(()) => std::process::exit(2),
            Ok(entries) => {
                if r.dry {
                    for l in t2echo::t2_dry_echo(&entries, &r.frozen_file) {
                        println!("{l}");
                    }
                    std::process::exit(0);
                }
                // t2_run：头两行 + reconcile 真跑 + PASS 行。
                for l in t2echo::t2_run_head(&entries, &r.frozen_file, &repo) {
                    println!("{l}");
                }
                match reconcile::reconcile_t2(
                    &entries.join("\n"),
                    &repo,
                ) {
                    Err(e) => {
                        eprintln!("{e}");
                        std::process::exit(1);
                    }
                    Ok(rep) => {
                        for l in &rep.lines {
                            println!("{l}");
                        }
                        if rep.exit_code() == 0 {
                            println!("{}", t2echo::t2_pass_line());
                        }
                        std::process::exit(rep.exit_code());
                    }
                }
            }
        }
    }

    // Tier 1 装载/守卫（步①②镜像 = load.rs）。
    let o = match load_entries(&r, &repo) {
        Ok(o) => o,
        Err((msg, code)) => {
            eprintln!("{msg}");
            std::process::exit(code);
        }
    };

    if r.dry {
        for l in load::dry_echo(&r, &o) {
            println!("{l}");
        }
        std::process::exit(0);
    }

    // 镜像腿（--image）非 dry（二十五刀换轨）：步③ → 二十四刀进程面 → 对账
    // → 步⑤——`pipeline::run_image`。`WORK` 建点与标准流同位（真源 :225 在
    // `if [ -n "$IMAGE_FILE" ]` 之前，两臂共用）。
    let tmp_base = std::env::temp_dir();
    let work = runner::mktemp_work(&tmp_base);
    // 信号清场（真源 :225-226 `mktemp` 与 `trap … EXIT` 相邻律）：两臂
    // （`--image` / 标准流）共用建点之后立即注册——SIGTERM/INT/HUP 到达
    // 即清 WORK 退 128+sig（真源同码），不再残留 gate-*.log / smoke.out。
    // 注册失败不阻断产链（退化为缺省处置），stderr 单行告知。
    if let Err(sig) = bctsrun::sigclean::register(&work) {
        eprintln!("bcts: 信号清场注册失败（sig {sig}），按缺省处置");
    }
    if !r.image_file.is_empty() {
        image_arm(&o, &r, &repo_path, &work);
    }

    // 标准流非 dry（二十二刀）：步③④⑤全链 = pipeline::run_standard。
    // `WORK` = 真源 :225 `mktemp -d "${TMPDIR:-/tmp}/berryos-bcts-work.XXXXXX"`
    // （runner::mktemp_work 同形命名）；trap EXIT 清 WORK 镜像 = 出口前
    // remove_dir_all（结果包在 RESULT_DIR 独立目录，不受累；串口原件
    // 清理/豁免归 run_pack 内）。
    let mode = match r.mode {
        bctsrun::Mode::Live => "live",
        bctsrun::Mode::Frozen => "frozen",
    };
    let keep_log = std::env::var("BCTS_KEEP_LOG").map(|v| !v.is_empty()).unwrap_or(false);
    let out = pipeline::run_standard(
        &o,
        &repo_path,
        &work,
        mode,
        if mode == "frozen" { Some(r.frozen_file.clone()) } else { None },
        keep_log,
        None,
    );
    let _ = std::fs::remove_dir_all(&work);
    for l in &out.stdout {
        println!("{l}");
    }
    for l in &out.stderr {
        eprintln!("{l}");
    }
    std::process::exit(out.code);
}
