//! bctsrun 十八刀：`--selftest` 38 腿序现场编排面镜像（现役单源 = `tools/bcts-run.sh`
//! :380-554 `if [ "$SELFTEST" = 1 ]` 段全体——彻底 Rust 化轨道 b 层 #7 刀序
//! 末档十八刀，CLI 收官刀之三）。
//!
//! 十六刀钉计分面、十七刀钉单腿执行面；本刀补**编排面**：工件清点（T1
//! `bcts@*.toml` / T2 `bcts-t2@*.toml` 全集 + pr 数值序取尾「最新件」）→
//! 合成现场 mktemp 布置（BAD/BAD2/BAD3/IMGBAD 四目录族 + 变异器产件 +
//! 合成 manifest v1 + 空镜像占位）→ 逐腿命令串拼装（真源现场引号形逐字）
//! → 腿族执行 + 计分（十七刀 `LegBook`）→ 收口退码。
//!
//! 现场注入法（十五刀 parity_orchestr `sha256_of` 前置注入同款先例）：
//! 真源腿命令串引用父壳函数（`parse_frozen`/`parse_t2_frozen`/`t2_run`/
//! `t2_dry`/`abi_level`/`build_live_tsv`）与壳变量（`SCRIPT_DIR`/`WORK`/
//! `FROZEN_HOME`/`TIER1_FLOOR_LIVE`/`REPO`）。镜像把**真源函数体逐字提取**
//! （从 bcts-run.sh 读）前置注入每腿 bash -c 脚本——命令串本身零改写，
//! 对拍面 = 同一命令串在真源 `leg()` 与镜像 `eval_leg` 下 rc/stdout/
//! stderr 三面全等。
//!
//! 让位臂（十四刀 main.rs `--selftest` → bash）已随十九刀换轨为
//! `runner::run_selftest` 真跑（bin 臂现场 = `mktemp_work` + 本进程 pid 名下
//! 合成目录族收口清理——`is_scene_dir_of`）。

use crate::legexec::{eval_leg, LegBook};
use crate::selftest::{t2_mut_drop_case, t2_mut_rename_op};
use std::path::{Path, PathBuf};

/// 现役工件清点（真源 :398-412 / :454-472）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inventory {
    /// T1 工件全路径（`ls` 词面序——bash 未排序 glob）。
    pub t1: Vec<PathBuf>,
    /// T2 工件全路径。
    pub t2: Vec<PathBuf>,
    /// 「最新」T1/T2 件（pr 数值序取尾）。
    pub art: PathBuf,
    pub art2: PathBuf,
}

/// 文件名 pr 段（`bcts@<pr>.toml` / `bcts-t2@<pr>.toml` → `<pr>`）。
fn pr_of(path: &Path, prefix: &str) -> Option<i64> {
    let name = path.file_name()?.to_str()?;
    let rest = name.strip_prefix(prefix)?;
    let digits = rest.strip_suffix(".toml")?;
    digits.parse::<i64>().ok()
}

/// `sort -t@ -k2 -n | tail -1` 镜像：按 `@` 后段数值序取尾（字符串序
/// `@10 < @9` 坑——数值比较；并列取 ls 序尾 = 稳定排序尾）。
pub fn latest_by_pr<'a>(arts: &'a [PathBuf], prefix: &str) -> Option<&'a PathBuf> {
    let mut best: Option<(&PathBuf, i64)> = None;
    for a in arts {
        if let Some(pr) = pr_of(a, prefix) {
            match best {
                Some((_, bpr)) if bpr > pr => {}
                _ => best = Some((a, pr)),
            }
        }
    }
    best.map(|(p, _)| p)
}

/// 工件清点（真源 `ls "$FROZEN_HOME"/bcts@*.toml`）：`ls` 对 glob 结果按
/// locale 词面序输出——本镜像按文件名字节序（C 序；现役件名全 ASCII，
/// 与 ls 同序）。T1/T2 任一空集 = 真源 `exit 1`（本函数返 None，调用方
/// 映射 FAIL 行 + 退 1）。
pub fn inventory(frozen_home: &Path) -> Option<Inventory> {
    let mut t1: Vec<PathBuf> = Vec::new();
    let mut t2: Vec<PathBuf> = Vec::new();
    for e in std::fs::read_dir(frozen_home).ok()? {
        let p = e.ok()?.path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.starts_with("bcts-t2@") && name.ends_with(".toml") {
            t2.push(p);
        } else if name.starts_with("bcts@") && name.ends_with(".toml") {
            t1.push(p);
        }
    }
    t1.sort();
    t2.sort();
    if t1.is_empty() || t2.is_empty() {
        return None;
    }
    let art = latest_by_pr(&t1, "bcts@")?.clone();
    let art2 = latest_by_pr(&t2, "bcts-t2@")?.clone();
    Some(Inventory { t1, t2, art, art2 })
}

/// 工件自声明读取（真源 `sed -n 's/^tier1_floor = //p'` / `grep -c '^expect = '`
/// / `grep -c '^\[\[contract\]\]'` / `grep -c '^\[\[contract\.case\]\]'`）。
/// sed 无命中 = 空串；grep -c 零命中 = `0`（真源 grep 退 1 但 `$()` 捕获
/// 仍得 `0`——`set -u` 不咬，赋值面非条件位）。
pub fn sed_line(text: &str, pat_prefix: &str) -> String {
    text.lines()
        .find(|l| l.starts_with(pat_prefix))
        .map(|l| l[pat_prefix.len()..].to_string())
        .unwrap_or_default()
}

pub fn count_lines_starting(text: &str, pat: &str) -> usize {
    text.lines().filter(|l| l.starts_with(pat)).count()
}

/// 真源函数体逐字提取：`header` 行起，至**与 header 同缩进**的 `}` 行闭合
/// （含闭合行）。真源顶层函数（`parse_frozen`/`build_live_tsv`/…）闭合
/// 为零缩进 `}`；`leg()` 在 `if` 块内为两空格缩进——首版只认 `\n  }` 对
/// 顶层函数一路吞到下一个两缩进闭合 = 语法错（parity 咬出），改按 header
/// 缩进匹配。
pub fn fn_body(script: &str, header: &str) -> Option<String> {
    let start = script.find(header)?;
    let indent = script[..start]
        .rsplit('\n')
        .next()
        .map(|l| l.len() - l.trim_start().len())
        .unwrap_or(0);
    let close = format!("\n{}}}\n", " ".repeat(indent));
    let end = start + script[start..].find(&close)? + close.len();
    Some(script[start..end].to_string())
}

/// 前置注入块：真源六函数体 + 壳变量（真源现场值）。真源 `WORK` 为壳
/// 变量非 export——腿命令串经 eval 在同壳可见；镜像每腿独立 bash -c，
/// 故以 env 注入等价可见（十七刀 oracle 同法）。`REPO` 供 `reconcile_t2`。
pub struct Prelude<'a> {
    pub script_dir: &'a Path,
    pub repo: &'a Path,
    pub work: &'a Path,
    pub frozen_home: &'a Path,
    pub floor_live: u32,
}

impl Prelude<'_> {
    /// 注入脚本（函数体从真源读出——真源改形即随动，非硬拷贝）。
    pub fn render(&self, script: &str) -> String {
        let mut s = String::from("set -u\n");
        for h in [
            "parse_frozen() {",
            "build_live_tsv() {",
            "parse_t2_frozen() {",
            "reconcile_t2() {",
            "t2_load() {",
            "t2_dry() {",
            "t2_run() {",
            "abi_level() {",
        ] {
            if let Some(body) = fn_body(script, h) {
                s.push_str(&body);
                s.push('\n');
            }
        }
        s.push_str(&format!("SCRIPT_DIR={}\n", shq(&self.script_dir.to_string_lossy())));
        s.push_str(&format!("REPO={}\n", shq(&self.repo.to_string_lossy())));
        s.push_str(&format!("WORK={}\n", shq(&self.work.to_string_lossy())));
        s.push_str(&format!(
            "FROZEN_HOME={}\n",
            shq(&self.frozen_home.to_string_lossy())
        ));
        s.push_str(&format!("TIER1_FLOOR_LIVE={}\n", self.floor_live));
        s
    }
}

/// 单引号 shell 字面（真源腿命令串对临时件路径的引号形）。
pub fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// 一腿的编排产物（名 / 期望 rc / 命令串——与真源 `leg "$1" "$2" "$3"` 三参同形）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegSpec {
    pub name: String,
    pub expect: i32,
    pub cmd: String,
}

/// 合成现场（真源四个 mktemp 目录族 + 其派生件）。
#[derive(Debug, Clone)]
pub struct Scene {
    pub bad: PathBuf,
    pub bad2: PathBuf,
    pub bad3: PathBuf,
    pub imgbad: PathBuf,
    pub live_tsv: PathBuf,
}

/// 现场新建与信号清场互斥：`mktemp_like` 建目录期间持有本锁；清场线程
/// （`sigclean::register`）拿到本锁之后才扫 tmp 基，并持锁到 `_exit`。扫过之后
/// 主线程再进 `mktemp_like` 只阻塞到进程退出，建不出新的现场目录；正在建着的
/// 那一次，清场先等它建完。来历：2026-11-28 重放 sigclean 三版时仓外探针坐实
/// 的残留竞态——信号落在同一现场族的连建中间，handler 返回后主线程接着建下
/// 一个，清场线程已扫过 tmp 基，退码 143 而现场留一件（200 跑 3 次）。
/// 锁中毒（持锁线程 panic）照常取用：清场不等 unwind 收尾。
static SCENE_CREATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 取「现场新建」锁（`mktemp_like` 与清场线程共用）。
pub(crate) fn lock_scene_create() -> std::sync::MutexGuard<'static, ()> {
    SCENE_CREATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// 「现场新建」锁此刻是否被别处持着（只有库测试用）。
#[cfg(test)]
pub(crate) fn scene_create_is_locked() -> bool {
    SCENE_CREATE.try_lock().is_err()
}

/// 库测试串行锁：凡是长时间持有「现场新建」锁的测试（一次几百毫秒）都先取
/// 它，免得彼此把对方的「锁拿得到/拿不到」判据搅浑。只有库测试用。
#[cfg(test)]
pub(crate) fn test_scene_serial() -> std::sync::MutexGuard<'static, ()> {
    static M: std::sync::Mutex<()> = std::sync::Mutex::new(());
    M.lock().unwrap_or_else(|e| e.into_inner())
}

/// 「现场新建」锁在 `within` 之内能不能拿到（只有库测试用）。
#[cfg(test)]
pub(crate) fn scene_create_free_within(within: std::time::Duration) -> bool {
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let _g = lock_scene_create();
        let _ = tx.send(());
    });
    rx.recv_timeout(within).is_ok()
}

pub(crate) fn mktemp_like(base: &Path, tag: &str, pid: u32) -> PathBuf {
    let _create = lock_scene_create();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() % 1_000_000)
        .unwrap_or(0);
    let d = base.join(format!("berryos-bcts-{tag}-{pid}-{nanos}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// 真源 `WORK=$(mktemp -d "${TMPDIR:-/tmp}/berryos-bcts-work.XXXXXX")`（:225）
/// 镜像——bin `--selftest` 臂现场用（十九刀）：同 `mktemp_like` 命名律，
/// tag=`work`；建目录失败 = 真源 mktemp 失败同形（命令替换空 → 后续全崩），
/// 本镜像 loud panic（编排期前置，零输出前）。
pub fn mktemp_work(base: &Path) -> PathBuf {
    mktemp_like(base, "work", std::process::id())
}

/// 目录名是否为本进程 pid 名下的合成现场件（`mktemp_like` 命名律
/// `berryos-bcts-<tag>-<pid>-<nanos>`）——bin 收口清理只认本进程名下，
/// 不触碰 tmp 基目录他进程件。
pub fn is_scene_dir_of(name: &str, pid: u32) -> bool {
    let Some(rest) = name.strip_prefix("berryos-bcts-") else {
        return false;
    };
    // 倒两段 = pid / nanos；中间 tag 可含连字符（t2-selftest 等）。
    let mut it = rest.rsplitn(3, '-');
    let nanos = it.next().unwrap_or("");
    let p = it.next().unwrap_or("");
    !nanos.is_empty()
        && nanos.bytes().all(|b| b.is_ascii_digit())
        && p == pid.to_string()
}

/// 真源 `img_manifest` 镜像（:502-504）：printf 两行——header + 单条目。
/// sha256 列 = 字面 `0` 零填 64（`%064d` 实参 0，与 pr 无关——首版误把
/// pr 同时喂两占位，parity 咬出）；PR 列 `%010d`。
pub fn img_manifest_text(pr: u64) -> String {
    format!(
        "berryos-manifest v1 format_frozen=2026-11-10 entries=01\nitem path=/KERNEL.ELF sha256={:064} size=000000000001 rollback_index=00000000000000000000 platform_revision={:010}\n",
        0u64, pr
    )
}

pub fn write_img_manifest(dir: &Path, pr: u64, name: &str) -> std::io::Result<()> {
    std::fs::write(dir.join(name), img_manifest_text(pr))
}

/// 活树 TSV 合成（`build_live_tsv` 真源 = source markers.sh 打印——镜像直
/// 调十七刀前置注入 bash 真跑，产物 = 真源字节；本刀不另写 Rust 镜像
/// 〔五刀 live.rs 已有，但 selftest 腿现场语义 = 真跑 build_live_tsv 函数，
/// 编排面对拍以真源函数体为准〕）。
pub fn build_live_tsv_via(pre: &Prelude, script: &str) -> std::io::Result<String> {
    let body = format!("{}\nbuild_live_tsv {}\n", pre.render(script), shq(&pre.work.join("live.tsv").to_string_lossy()));
    let out = std::process::Command::new("bash")
        .arg("-c")
        .arg(&body)
        .env("WORK", pre.work)
        .output()?;
    if !out.status.success() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::Other,
            format!(
                "build_live_tsv rc={} stderr={} live-src.err={}",
                out.status.code().unwrap_or(-1),
                String::from_utf8_lossy(&out.stderr),
                std::fs::read_to_string(pre.work.join("live-src.err")).unwrap_or_default()
            ),
        ));
    }
    std::fs::read_to_string(pre.work.join("live.tsv"))
}

/// 现场布置 + 38 腿命令串拼装（真源 :398-545 全段镜像——腿名/期望/命令串
/// 三参逐字；两态对拍两腿与收口由 `run_selftest` 以十六刀纯函数计分）。
///
/// 返回值 = (腿序, 活树计数四元组, frozen/live expects, 编排期 FAIL 行)。
/// 编排期 FAIL（工件空集 / abi_level 读失败）= 真源 `exit 1` 早退形——
/// 本函数以 Err(行) 上抛，调用方原样 stderr + 退 1。
pub fn plan(
    pre: &Prelude,
    script: &str,
    tmp_base: &Path,
    inv: &Inventory,
    live_tsv_text: &str,
) -> Result<(Vec<LegSpec>, Scene, LiveCounts), String> {
    let pid = std::process::id();
    let scene = Scene {
        bad: mktemp_like(tmp_base, "selftest", pid),
        bad2: mktemp_like(tmp_base, "t2-selftest", pid),
        bad3: mktemp_like(tmp_base, "t2-bite", pid),
        imgbad: mktemp_like(tmp_base, "img-selftest", pid),
        live_tsv: pre.work.join("live.tsv"),
    };
    let mut legs: Vec<LegSpec> = Vec::new();

    // ---- T1 schema 腿（逐件；期望串 = META 前缀真 TAB + grep -qF）----
    let art_s = |p: &Path| p.to_string_lossy().into_owned();
    for a in &inv.t1 {
        let base = a.file_name().unwrap().to_string_lossy().into_owned();
        let a_pr = base
            .strip_prefix("bcts@")
            .and_then(|s| s.strip_suffix(".toml"))
            .unwrap_or("");
        let text = std::fs::read_to_string(a).map_err(|e| format!("bcts: FAIL: 读 {a:?} 失败：{e}"))?;
        let floor = sed_line(&text, "tier1_floor = ");
        let cnt = count_lines_starting(&text, "expect = ").to_string();
        let meta = format!("META\t{a_pr}\t{floor}\t{cnt}\t1\t");
        legs.push(LegSpec {
            name: format!("工件 schema 自校验（{base}，含空集守卫+文件名自证）"),
            expect: 0,
            cmd: format!(
                "parse_frozen {} | grep -qF {}",
                shq(&art_s(a)),
                shq(&meta)
            ),
        });
    }

    // ---- T1 拒面合成腿（BAD 目录；变异器 = sed/awk/cp 真源形）----
    let art = &inv.art;
    let art_text = std::fs::read_to_string(art).map_err(|e| e.to_string())?;
    let bad0 = scene.bad.join("bcts@0.toml");
    mut_reject(&art_text, "schema = 1", "schema = 1\nextra_key = 1", &bad0)?;
    legs.push(LegSpec {
        name: "顶层未知键硬拒".into(),
        expect: 2,
        cmd: format!("parse_frozen {}", shq(&art_s(&bad0))),
    });
    drop_first_marker_block(&art_text, &bad0)?;
    legs.push(LegSpec {
        name: "空集守卫（90 件 < tier1_floor 91 拒跑）".into(),
        expect: 2,
        cmd: format!("parse_frozen {}", shq(&art_s(&bad0))),
    });
    sed_sub(&art_text, r#"^phase = "bare"$"#, "phase = \"efi\"", &bad0)?;
    legs.push(LegSpec {
        name: "phase 值域外拒（efi 非 v0 冻结相）".into(),
        expect: 2,
        cmd: format!("parse_frozen {}", shq(&art_s(&bad0))),
    });
    sed_delete(&art_text, "^tier1_floor = ", &bad0)?;
    legs.push(LegSpec {
        name: "必填键缺失拒（tier1_floor）".into(),
        expect: 2,
        cmd: format!("parse_frozen {}", shq(&art_s(&bad0))),
    });
    std::fs::copy(art, scene.bad.join("bcts@7.toml")).map_err(|e| e.to_string())?;
    legs.push(LegSpec {
        name: "文件名↔platform_revision 失配拒（冗余自证）".into(),
        expect: 2,
        cmd: format!("parse_frozen {}", shq(&art_s(&scene.bad.join("bcts@7.toml")))),
    });

    // ---- 两态清单对拍（十六刀纯函数；现场 = live.tsv + ART MARK expects）----
    let live = LiveCounts::from_tsv(live_tsv_text);
    parse_marks(pre, script, art)?;

    // ---- T2 schema 腿（逐件）----
    for a in &inv.t2 {
        let base = a.file_name().unwrap().to_string_lossy().into_owned();
        let a2_pr = base
            .strip_prefix("bcts-t2@")
            .and_then(|s| s.strip_suffix(".toml"))
            .unwrap_or("");
        let text = std::fs::read_to_string(a).map_err(|e| e.to_string())?;
        let floor = sed_line(&text, "tier2_floor = ");
        let ctr = count_lines_starting(&text, "[[contract]]").to_string();
        let cnt = count_lines_starting(&text, "[[contract.case]]").to_string();
        let meta = format!("META\t{a2_pr}\t{floor}\t{ctr}\t{cnt}\t");
        legs.push(LegSpec {
            name: format!("T2 工件 schema 自校验（{base}，含空集守卫+逐 op 覆盖+文件名自证）"),
            expect: 0,
            cmd: format!(
                "parse_t2_frozen {} | grep -qF {}",
                shq(&art_s(a)),
                shq(&meta)
            ),
        });
    }

    // ---- T2 拒面合成腿（BAD2；临时件名随最新件 pr）----
    let art2 = &inv.art2;
    let art2_text = std::fs::read_to_string(art2).map_err(|e| e.to_string())?;
    let a2_pr = pr_of(art2, "bcts-t2@").unwrap_or(0);
    let bad2_file = scene.bad2.join(format!("bcts-t2@{a2_pr}.toml"));
    mut_reject(&art2_text, "schema = 1", "schema = 1\nextra_key = 1", &bad2_file)?;
    legs.push(LegSpec {
        name: "T2 顶层未知键硬拒".into(),
        expect: 2,
        cmd: format!("parse_t2_frozen {}", shq(&art_s(&bad2_file))),
    });
    std::fs::write(&bad2_file, t2_mut_drop_case(&art2_text, "hdi-prepare-neg-slotcap"))
        .map_err(|e| e.to_string())?;
    legs.push(LegSpec {
        name: "T2 空集守卫（30 行 < tier2_floor 31 拒跑）".into(),
        expect: 2,
        cmd: format!("parse_t2_frozen {}", shq(&art_s(&bad2_file))),
    });
    sed_sub(&art2_text, r#"^class = "seq"$"#, "class = \"bogus\"", &bad2_file)?;
    legs.push(LegSpec {
        name: "T2 class 值域外拒（bogus 非五类）".into(),
        expect: 2,
        cmd: format!("parse_t2_frozen {}", shq(&art_s(&bad2_file))),
    });
    std::fs::copy(art2, scene.bad2.join("bcts-t2@7.toml")).map_err(|e| e.to_string())?;
    legs.push(LegSpec {
        name: "T2 文件名↔platform_revision 失配拒（冗余自证）".into(),
        expect: 2,
        cmd: format!("parse_t2_frozen {}", shq(&art_s(&scene.bad2.join("bcts-t2@7.toml")))),
    });

    // ---- T2 对账真跑 + 咬合 + dry 回显 ----
    legs.push(LegSpec {
        name: "T2 静态对账真跑（两实例：berry-fsproto/berry-guiproto op 全集 ⊇ 合同②件表）".into(),
        expect: 0,
        cmd: format!("t2_run {}", shq(&art_s(art2))),
    });
    let bad3_file = scene.bad3.join(format!("bcts-t2@{a2_pr}.toml"));
    std::fs::write(&bad3_file, t2_mut_rename_op(&art2_text, "PUT", "PUTX"))
        .map_err(|e| e.to_string())?;
    legs.push(LegSpec {
        name: "T2 对账咬合（合同 op 改名 PUT→PUTX → crate 差集必红）".into(),
        expect: 1,
        cmd: format!("t2_run {}", shq(&art_s(&bad3_file))),
    });
    legs.push(LegSpec {
        name: "T2 --dry 清单回显（含两合同 suite id）".into(),
        expect: 0,
        cmd: format!("t2_dry {} | grep -q 'bcts-l1-hdi-v1'", shq(&art_s(art2))),
    });

    // ---- --image / --manifest-name 腿（IMGBAD；CLI 子进程调真源脚本）----
    // LV = abi_level 真跑（真源 `LV=$(abi_level) || exit 1`）。
    let lv = run_capture(pre, script, "abi_level")
        .ok_or_else(|| "bcts: FAIL: abi_level 读失败（--image 腿前置）".to_string())?;
    let lv: u64 = lv.trim().parse().map_err(|_| "bcts: FAIL: abi_level 读失败（--image 腿前置）".to_string())?;
    let art_pr = pr_of(art, "bcts@").unwrap_or(0) as u64;
    for d in ["ok-live", "ok-frozen", "miss-live", "miss-frozen", "nomanifest", "ok-alt"] {
        std::fs::create_dir_all(scene.imgbad.join(d)).map_err(|e| e.to_string())?;
        std::fs::write(scene.imgbad.join(d).join("std.img"), b"").map_err(|e| e.to_string())?;
    }
    write_img_manifest(&scene.imgbad.join("ok-live"), lv, "manifest.txt").map_err(|e| e.to_string())?;
    write_img_manifest(&scene.imgbad.join("miss-live"), 9, "manifest.txt").map_err(|e| e.to_string())?;
    std::fs::copy(art, scene.imgbad.join(format!("bcts@{art_pr}.toml"))).map_err(|e| e.to_string())?;
    write_img_manifest(&scene.imgbad.join("ok-frozen"), art_pr, "manifest.txt").map_err(|e| e.to_string())?;
    write_img_manifest(&scene.imgbad.join("miss-frozen"), art_pr + 1, "manifest.txt").map_err(|e| e.to_string())?;
    write_img_manifest(&scene.imgbad.join("ok-alt"), lv, "acme-rich.manifest.txt").map_err(|e| e.to_string())?;

    let runner = "\"$SCRIPT_DIR/bcts-run.sh\"";
    let img = |d: &str| shq(&scene.imgbad.join(d).join("std.img").to_string_lossy());
    legs.push(LegSpec { name: "--image 缺值拒（参数面）".into(), expect: 2,
        cmd: format!("{runner} --image") });
    legs.push(LegSpec { name: "--image 镜像不存在拒".into(), expect: 1,
        cmd: format!("{runner} --image {} --dry", shq(&scene.imgbad.join("absent.img").to_string_lossy())) });
    legs.push(LegSpec { name: "--image × --tier 2 冲突拒（镜像腿只开通 Tier 1）".into(), expect: 2,
        cmd: format!("{runner} --image {} --tier 2 --dry", img("ok-live")) });
    legs.push(LegSpec { name: "--image × --selftest 互斥拒".into(), expect: 2,
        cmd: format!("{runner} --image {} --selftest", img("ok-live")) });
    legs.push(LegSpec { name: "--image 同目录 manifest 缺席拒（非 mkimage 产链镜像）".into(), expect: 1,
        cmd: format!("{runner} --image {} --dry", img("nomanifest")) });
    legs.push(LegSpec { name: "--image --dry 回显（live 态：EFI 镜像流行 + 对账锚行）".into(), expect: 0,
        cmd: format!("{runner} --image {} --dry; grep -q '镜像腿 = EFI 镜像流' \"$WORK/st.out\"", img("ok-live")) });
    legs.push(LegSpec { name: "版本声称位对账拒面（manifest PR=9 ≠ live 锚 loud 拒）".into(), expect: 1,
        cmd: format!("{runner} --image {} --dry", img("miss-live")) });
    legs.push(LegSpec {
        name: format!("版本声称位对账 frozen 态过面（最新 T1 件 bcts@{art_pr}.toml：manifest PR={art_pr} == 冻结件 pr）"),
        expect: 0,
        cmd: format!("BCTS_FROZEN={} {runner} --image {} --dry; grep -q '版本声称位对账 ok' \"$WORK/st.out\"",
            shq(&scene.imgbad.join(format!("bcts@{art_pr}.toml")).to_string_lossy()), img("ok-frozen")) });
    legs.push(LegSpec {
        name: format!("版本声称位对账 frozen 态拒面（manifest PR={} ≠ 冻结件 pr={art_pr}）", art_pr + 1),
        expect: 1,
        cmd: format!("BCTS_FROZEN={} {runner} --image {} --dry",
            shq(&scene.imgbad.join(format!("bcts@{art_pr}.toml")).to_string_lossy()), img("miss-frozen")) });
    legs.push(LegSpec { name: "--manifest-name 缺值拒（参数面）".into(), expect: 2,
        cmd: format!("{runner} --manifest-name") });
    legs.push(LegSpec { name: "--manifest-name 无 --image 拒（标准流零 manifest 消费面）".into(), expect: 2,
        cmd: format!("{runner} --manifest-name alt.manifest.txt --dry") });
    legs.push(LegSpec { name: "--manifest-name 跨目录名拒（mkimage G8 同款纯文件名守卫）".into(), expect: 2,
        cmd: format!("{runner} --image {} --manifest-name a/b.txt --dry", img("ok-alt")) });
    legs.push(LegSpec { name: "--manifest-name 名对上过（G8 联动：同目录无缺省 manifest.txt 不误拒）".into(), expect: 0,
        cmd: format!("{runner} --image {} --manifest-name acme-rich.manifest.txt --dry; grep -q '版本声称位对账 ok' \"$WORK/st.out\"", img("ok-alt")) });
    legs.push(LegSpec { name: "--manifest-name 名不对拒（无静默回落缺省名）".into(), expect: 1,
        cmd: format!("{runner} --image {} --manifest-name other.manifest.txt --dry", img("ok-alt")) });
    legs.push(LegSpec { name: "--image 缺省名缺席拒（向后兼容钉板：无 --manifest-name 仍取 manifest.txt）".into(), expect: 1,
        cmd: format!("{runner} --image {} --dry", img("ok-alt")) });

    Ok((legs, scene, live))
}

/// 活树计数四元组（真源 :431-434 四 grep -c）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveCounts {
    pub n: usize,
    pub bare: usize,
    pub rootfs: usize,
    pub rx: usize,
}

impl LiveCounts {
    pub fn from_tsv(tsv: &str) -> Self {
        let c = |p: &str| tsv.lines().filter(|l| l.starts_with(p)).count();
        LiveCounts {
            n: c("MARK\t"),
            bare: c("MARK\tbare\t"),
            rootfs: c("MARK\trootfs\t"),
            rx: c("MARK\trx\t"),
        }
    }
}

/// MARK 行 expect 列（`grep '^MARK' | cut -f4`）。
pub fn tsv_mark_expects(tsv: &str) -> Vec<String> {
    tsv.lines()
        .filter(|l| l.starts_with("MARK\t"))
        .filter_map(|l| l.split('\t').nth(3).map(|s| s.to_string()))
        .collect()
}

/// `parse_frozen <art>` 真跑（T1 MARK expects 源；拒 = None）。
fn parse_marks(pre: &Prelude, script: &str, art: &Path) -> Result<String, String> {
    run_capture(pre, script, &format!("parse_frozen {}", shq(&art.to_string_lossy())))
        .ok_or_else(|| "parse_frozen 拒".to_string())
}

/// 前置注入 + 命令真跑，stdout 捕获（rc≠0 = None）。
fn run_capture(pre: &Prelude, script: &str, cmd: &str) -> Option<String> {
    let body = format!("{}\n{}\n", pre.render(script), cmd);
    let out = std::process::Command::new("bash")
        .arg("-c")
        .arg(&body)
        .env("WORK", pre.work)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

// ---- 变异器（真源 sed/awk 形的 Rust 文本实现；产物字节与真源同形）----

/// `sed 's/^FROM$/TO/'`（首行锚整行替换——真源 `schema = 1` → `schema = 1\nextra_key = 1`
/// 为替换串含换行 = sed GNU/BSD 同形两行）。
fn mut_reject(text: &str, from: &str, to: &str, dst: &Path) -> Result<(), String> {
    let to_lines: Vec<&str> = to.split('\n').collect();
    let out: Vec<String> = text
        .lines()
        .map(|l| {
            if l == from {
                to_lines.join("\n")
            } else {
                l.to_string()
            }
        })
        .collect();
    std::fs::write(dst, join_lines_keep_nl(text, &out)).map_err(|e| e.to_string())
}

/// sed 删除匹配行（`sed '/^tier1_floor = /d'`）。
fn sed_delete(text: &str, pat_prefix: &str, dst: &Path) -> Result<(), String> {
    let out: Vec<String> = text.lines().filter(|l| !l.starts_with(pat_prefix)).map(|l| l.to_string()).collect();
    std::fs::write(dst, join_lines_keep_nl(text, &out)).map_err(|e| e.to_string())
}

/// sed 行锚替换（`s/^phase = "bare"$/phase = "efi"/`）。
fn sed_sub(text: &str, from_line: &str, to: &str, dst: &Path) -> Result<(), String> {
    // 真源 from 为 ERE 锚形 `^…$`；本镜像按整行等值比较（调用方传字面行）。
    let from = from_line.trim_start_matches('^').trim_end_matches('$');
    let out: Vec<String> = text
        .lines()
        .map(|l| if l == from { to.replace("\\\"", "\"") } else { l.to_string() })
        .collect();
    std::fs::write(dst, join_lines_keep_nl(text, &out)).map_err(|e| e.to_string())
}

/// awk 删首个 `[[marker]]` 块（真源 :418：`$0=="[[marker]]" && !d {d=1; drop=1; next} drop && /^\[\[/ {drop=0} !drop {print}`）。
pub fn drop_first_marker_block(text: &str, dst: &Path) -> Result<(), String> {
    let mut out = String::new();
    let mut d = false;
    let mut drop = false;
    for raw in text.split('\n') {
        if raw == "[[marker]]" && !d {
            d = true;
            drop = true;
            continue;
        }
        if drop && raw.starts_with("[[") {
            drop = false;
        }
        if !drop {
            out.push_str(raw);
            out.push('\n');
        }
    }
    // awk 逐记录输出：末记录无换行亦补 ORS（与 awk 同形）；text 尾换行时
    // split 末段为空串会多出一空行——awk 对尾换行不分出空记录，剥之。
    if text.ends_with('\n') {
        out.pop();
    }
    std::fs::write(dst, out).map_err(|e| e.to_string())
}

fn join_lines_keep_nl(orig: &str, lines: &[String]) -> String {
    let mut s = lines.join("\n");
    if orig.ends_with('\n') {
        s.push('\n');
    }
    s
}

/// 全程编排（真源 :380-554 镜像）：清点 → 现场布置 → 腿族执行计分（两态
/// 对拍两腿插入真源位序）→ 收口。返回 (stdout 行, stderr 行, 退码)。
pub fn run_selftest(
    pre: &Prelude,
    tmp_base: &Path,
) -> Result<(Vec<String>, Vec<String>, i32), String> {
    let script = std::fs::read_to_string(pre.script_dir.join("bcts-run.sh"))
        .map_err(|e| format!("bcts: FAIL: 读 bcts-run.sh 失败：{e}"))?;
    let inv = inventory(pre.frozen_home)
        .ok_or_else(|| format!("bcts: FAIL: {} 无 bcts@*.toml 冻结件", pre.frozen_home.display()))?;
    let live_tsv = build_live_tsv_via(pre, &script).map_err(|e| format!("bcts: FAIL: build_live_tsv：{e}"))?;
    let (legs, _scene, live) = plan(pre, &script, tmp_base, &inv, &live_tsv)?;

    // 两态对拍两腿的真源位序 = T1 拒面五腿之后、T2 schema 腿之前。
    let n_t1 = inv.t1.len() + 5;
    let mut book = LegBook::new();
    let mut out: Vec<String> = Vec::new();
    let mut err: Vec<String> = Vec::new();
    let mut fail_extra = 0usize;

    for (i, l) in legs.iter().enumerate() {
        if i == n_t1 {
            // 插入活树计数腿 + 快照对拍腿（十六刀纯函数计分；现场 = live.tsv / ART）。
            let lc = crate::selftest::live_count_leg(live.n, live.bare, live.rootfs, live.rx, pre.floor_live as usize);
            out.extend(lc.stdout.clone());
            err.extend(lc.stderr.clone());
            book.legs += 1;
            if !lc.pass {
                book.fail_legs += 1;
            }
            let art = &inv.art;
            let frozen = parse_marks(pre, &script, art).map(|t| tsv_mark_expects(&t)).unwrap_or_default();
            let live_e = tsv_mark_expects(&live_tsv);
            let diff = if frozen == live_e { String::new() } else { diff_text(&frozen, &live_e) };
            let sc = crate::selftest::snapshot_cmp_leg(&frozen, &live_e, live.n, &crate::selftest::format_diff_head(&diff));
            out.extend(sc.stdout.clone());
            err.extend(sc.stderr.clone());
            book.legs += 1;
            if !sc.pass {
                book.fail_legs += 1;
            }
        }
        // 腿执行：命令串前置注入（函数体 + 壳变量）后 bash -c 真跑。
        let body = format!("{}\n{}\n", pre.render(&script), l.cmd);
        match eval_leg(&body, pre.work) {
            Some(run) => {
                let o = crate::selftest::leg(&l.name, l.expect, run.rc, &run.stderr);
                out.extend(o.stdout.clone());
                err.extend(o.stderr.clone());
                book.legs += 1;
                if !o.pass {
                    book.fail_legs += 1;
                }
            }
            None => {
                fail_extra += 1;
                err.push(format!("bcts: FAIL: 腿执行失败（bash 缺席）：{}", l.name));
            }
        }
    }
    let (fo, fe, code) = book.finalize();
    out.extend(fo);
    err.extend(fe);
    if fail_extra > 0 {
        return Ok((out, err, 1));
    }
    Ok((out, err, code))
}

/// 朴素 diff 文本（红腿尾段 `diff | head -4` 语料——行级 LCS 简化：仅对
/// 真源会出现的「增/删/改」三类输出 `<`/`>` 形；本镜像按首差异定位法：
/// 逐行比对，差异行各出一对 `<`/`>`，至多取到 head -4 所需）。
pub fn diff_text(a: &[String], b: &[String]) -> String {
    let mut s = String::new();
    let mut i = 0;
    let mut j = 0;
    let mut n = 0;
    while (i < a.len() || j < b.len()) && n < 6 {
        if i < a.len() && j < b.len() && a[i] == b[j] {
            i += 1;
            j += 1;
            continue;
        }
        if i < a.len() {
            s.push_str(&format!("{i}d{j}\n< {}\n", a[i]));
            i += 1;
        } else if j < b.len() {
            s.push_str(&format!("{i}a{j}\n> {}\n", b[j]));
            j += 1;
        }
        n += 1;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::{
        is_scene_dir_of, lock_scene_create, mktemp_like, mktemp_work, scene_create_is_locked, test_scene_serial,
    };

    /// 命名律钉板：`berryos-bcts-<tag>-<pid>-<nanos>`——tag 可含连字符
    /// （t2-selftest/t2-bite/img-selftest），pid 段精确匹配本进程。
    #[test]
    fn scene_dir_name_law() {
        assert!(is_scene_dir_of("berryos-bcts-work-4242-80000", 4242));
        assert!(is_scene_dir_of("berryos-bcts-selftest-4242-618000", 4242));
        assert!(is_scene_dir_of("berryos-bcts-t2-selftest-4242-719000", 4242));
        assert!(is_scene_dir_of("berryos-bcts-t2-bite-4242-799000", 4242));
        assert!(is_scene_dir_of("berryos-bcts-img-selftest-4242-869000", 4242));
    }

    /// 收口清理安全面：他进程 pid 名下件 / 真源 mktemp 点形随机名（oracle
    /// 嵌套腿 SIGPIPE-trap 泄漏形 `berryos-bcts-work.XXXXXX`）/ 非本族前缀
    /// / 畸形段——一律不认（不得误删 tmp 基目录他件）。
    #[test]
    fn scene_dir_rejects_foreign_and_malformed() {
        assert!(!is_scene_dir_of("berryos-bcts-work-4243-80000", 4242), "他 pid");
        assert!(!is_scene_dir_of("berryos-bcts-work.FgxokS", 4242), "真源 mktemp 点形");
        assert!(!is_scene_dir_of("berryos-bcts-work", 4242), "无 pid/nanos 段");
        assert!(!is_scene_dir_of("berryos-bcts-work-abc-80000", 4242), "pid 非数字");
        assert!(!is_scene_dir_of("berryos-bcts-work-4242-8e4", 4242), "nanos 非数字");
        assert!(!is_scene_dir_of("berryos-bcts-work-4242-", 4242), "nanos 空");
        assert!(!is_scene_dir_of("bctsrun-prun-base-4242-80000", 4242), "非本族前缀");
        assert!(!is_scene_dir_of("berryos-bcts-selftest-14242-80000", 4242), "pid 段须整段等（非后缀匹配）");
    }

    /// `mktemp_work` 产物名落本进程 pid 名下（收口清理可达性前提）。
    #[test]
    fn mktemp_work_is_owned_by_current_pid() {
        let base = std::env::temp_dir().join(format!("bctsrun-mktemp-work-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let w = mktemp_work(&base);
        let name = w.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.starts_with("berryos-bcts-work-"), "{name}");
        assert!(is_scene_dir_of(&name, std::process::id()), "{name}");
        assert!(w.is_dir());
        let s = mktemp_like(&base, "t2-selftest", std::process::id());
        assert!(is_scene_dir_of(s.file_name().unwrap().to_str().unwrap(), std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// `mktemp_like` 建目录期间持有「现场新建」锁（清场与新建互斥的前提）：
    /// 别的线程持锁时它等着不建，锁一放才建出来。
    #[test]
    fn mktemp_like_waits_while_scene_create_lock_held() {
        let _serial = test_scene_serial();
        let base = std::env::temp_dir().join(format!("bctsrun-mktemp-lock-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let holder = lock_scene_create();
        assert!(scene_create_is_locked(), "持锁期间 try_lock 应失败");
        let (tx, rx) = std::sync::mpsc::channel();
        let b2 = base.clone();
        std::thread::spawn(move || {
            let d = mktemp_like(&b2, "lockprobe", std::process::id());
            tx.send(d).unwrap();
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(rx.try_recv().is_err(), "持锁期间不应建出目录");
        let seen: Vec<String> = std::fs::read_dir(&base)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert!(seen.is_empty(), "持锁期间 tmp 基下不该有现场：{seen:?}");
        drop(holder);
        let d = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("放锁之后应建出目录");
        assert!(d.is_dir(), "{d:?}");
        let _ = std::fs::remove_dir_all(&base);
    }
}
