//! bctsrun 二十一刀：步④标准流进程面镜像（现役单源 = `tools/bcts-run.sh`
//! :736-744——内核路径解析 + smoke.sh 子进程发射，彻底 Rust 化轨道 b 层 #7
//! 刀序末档二十一刀）。
//!
//! 十一刀已镜像步④装载段纯函数面（smoke.out → 保留行 → corpus）——本刀
//! 补**进程面**：真源 `KERNEL=$(berryos_kernel debug)` 路径解析（paths.sh
//! 单源 = `cargo metadata` target_directory + `aarch64-unknown-none/debug/
//! berry-kernel` 拼接）与 `SMOKE_KEEP_LOG=1 SMOKE_PHASES=all bash
//! "$SCRIPT_DIR/smoke.sh" > "$WORK/smoke.out" 2>&1` 子进程发射。
//!
//! 行为面逐字镜像：
//! - `kernel_path`：`cargo metadata --no-deps --format-version=1` 在 `repo`
//!   cwd 下真跑（paths.sh `berryos_target_dir` 同款管道：grep
//!   `"target_directory":"…"` 首命中 + cut 取第 4 域）——cargo 不可用 /
//!   域缺席 = None（调用方发「bcts: FAIL: 内核路径解析失败（paths.sh）」
//!   退 1，bash `|| { …; exit 1; }` 同形）。镜像只取**路径串**——不探
//!   在席性（真源亦不探：内核缺席由 smoke.sh 自行 loud「内核未构建」）；
//! - `launch_smoke`：stdout+stderr 双流合并重定向 `$WORK/smoke.out`
//!   （`> … 2>&1` 同形——stderr 跟随 stdout 句柄）；env 注入两键
//!   `SMOKE_KEEP_LOG=1` / `SMOKE_PHASES=all`（外层环境同键被覆写——bash
//!   前置赋值语义）；rc 原样（信号终止 = -1 占位——legexec 先例）；
//!   smoke.sh 自身 stdout 不透传（全进 smoke.out）。
//!
//! 文案出口归调用方（CLI 收官刀粘合面）：成功 → 「bcts: smoke 九跑全相绿
//! （回放日志采集中）」；失败 → stderr「bcts: FAIL: smoke 全相复跑非零退
//! （smoke.out 尾 40 行：）」+ `tail -40 smoke.out` + 退 1。本刀只返回
//! rc 与日志体，让 parity 可在零 QEMU 下以 stub smoke.sh 对拍进程面。
//!
//! 已知边界（诚实注记）：`cargo metadata` 的 target_directory 受
//! `CARGO_TARGET_DIR` 环境变量与 `.cargo/config.toml` 影响——镜像与真源
//! 同走 cargo 子进程，取值同源；不读 env 自算。

use std::path::{Path, PathBuf};

/// `KERNEL=$(berryos_kernel debug)` 镜像（paths.sh :139-156 同款管道）。
///
/// 返回 kernel 绝对路径串；cargo 不可用 / target_directory 域缺席 =
/// None。stderr 不透传（真源 `$(…)` 捕获 stdout；paths.sh 的 FAIL 文案
/// 走 stderr 会打到调用方终端——镜像 `Command::output` 吞 stderr，parity
/// 对拍面不含此段，如实注记）。
pub fn kernel_path(repo: &Path) -> Option<String> {
    let out = std::process::Command::new("cargo")
        .args(["metadata", "--no-deps", "--format-version=1"])
        .current_dir(repo)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let meta = String::from_utf8_lossy(&out.stdout);
    let td = target_directory_from(&meta)?.to_string();
    Some(format!("{td}/aarch64-unknown-none/debug/berry-kernel"))
}

/// `grep -o '"target_directory":"[^"]*"' | cut -d'"' -f4` 镜像：首命中
/// 第 4 个双引号域。
fn target_directory_from(meta: &str) -> Option<&str> {
    let key = "\"target_directory\":\"";
    let i = meta.find(key)? + key.len();
    let rest = &meta[i..];
    let j = rest.find('"')?;
    Some(&rest[..j])
}

/// smoke.sh 子进程发射出口：rc + smoke.out 全文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmokeLaunch {
    /// 退码（信号终止 = -1 占位）。
    pub rc: i32,
    /// `$WORK/smoke.out` 全文（stdout+stderr 合并）。
    pub log: String,
}

impl SmokeLaunch {
    /// 真源 `if ! … ; then` 判定位。
    pub fn ok(&self) -> bool {
        self.rc == 0
    }
}

/// smoke.out 文件名（真源词面）。
pub const SMOKE_OUT: &str = "smoke.out";

/// `SMOKE_KEEP_LOG=1 SMOKE_PHASES=all bash "$SCRIPT_DIR/smoke.sh" >
/// "$WORK/smoke.out" 2>&1` 镜像：双流合并落盘，rc 原样。
///
/// `smoke_sh` 入参化（真源 = `$SCRIPT_DIR/smoke.sh`；parity 以 stub 顶替
/// 做零 QEMU 对拍）；`work_dir` = `$WORK` 语义。bash 缺席 / 脚本不可
/// 执行 → None（调用方按「smoke 全相复跑非零退」拒面处理）。
pub fn launch_smoke(smoke_sh: &Path, work_dir: &Path) -> Option<SmokeLaunch> {
    let log_path = work_dir.join(SMOKE_OUT);
    let out = std::fs::File::create(&log_path).ok()?;
    let status = std::process::Command::new("bash")
        .arg(smoke_sh)
        .env("SMOKE_KEEP_LOG", "1")
        .env("SMOKE_PHASES", "all")
        .stdout(std::process::Stdio::from(out.try_clone().ok()?))
        .stderr(std::process::Stdio::from(out))
        .status()
        .ok()?;
    let log = std::fs::read_to_string(&log_path).unwrap_or_default();
    Some(SmokeLaunch {
        rc: status.code().unwrap_or(-1),
        log,
    })
}

/// 日志尾 N 行（真源 `tail -40` 同形；不足 N 行全发，空文件零行）。
pub fn tail_lines(s: &str, n: usize) -> Vec<String> {
    let all: Vec<&str> = s.lines().collect();
    let start = all.len().saturating_sub(n);
    all[start..].iter().map(|l| l.to_string()).collect()
}

/// 成功行（真源 :744 词面）。
pub fn smoke_ok_line() -> &'static str {
    "bcts: smoke 九跑全相绿（回放日志采集中）"
}

/// 失败拒面首行（真源 :740 词面，stderr）。
pub fn smoke_fail_line() -> &'static str {
    "bcts: FAIL: smoke 全相复跑非零退（smoke.out 尾 40 行：）"
}

/// 内核路径解析失败拒面（真源 :736 词面，stderr）。
pub fn kernel_fail_line() -> &'static str {
    "bcts: FAIL: 内核路径解析失败（paths.sh）"
}

/// 复跑行（真源 :737 词面——`KERNEL` 路径内插）。
pub fn replay_line(kernel: &str) -> String {
    format!("bcts: 复跑全相（SMOKE_KEEP_LOG=1 tools/smoke.sh，九跑——回放对象 {kernel}）")
}

/// 便于调用方的仓内 smoke.sh 路径（`$SCRIPT_DIR/smoke.sh` = 仓根
/// `tools/smoke.sh`）。
pub fn repo_smoke_sh(repo: &Path) -> PathBuf {
    repo.join("tools/smoke.sh")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn has_bash() -> bool {
        std::process::Command::new("bash")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    #[test]
    fn target_directory_first_hit_fourth_field() {
        let meta = r#"{"packages":[{"name":"x"}],"target_directory":"/repo/target","version":1}"#;
        assert_eq!(target_directory_from(meta), Some("/repo/target"));
        // 转义斜线不处理（cargo 输出 POSIX 路径无转义——与 grep -o 同形截到首个 `"`）。
        let meta2 = r#"{"target_directory":"/a\"b","workspace_root":"/w"}"#;
        assert_eq!(target_directory_from(meta2), Some("/a\\"));
        assert_eq!(target_directory_from(r#"{"workspace_root":"/w"}"#), None);
        assert_eq!(target_directory_from(""), None);
    }

    #[test]
    fn tail_lines_bash_shape() {
        let s: String = (1..=50).map(|i| format!("{i}\n")).collect();
        let t = tail_lines(&s, 40);
        assert_eq!(t.len(), 40);
        assert_eq!(t[0], "11");
        assert_eq!(t[39], "50");
        assert_eq!(tail_lines("a\nb", 40), vec!["a", "b"]);
        assert!(tail_lines("", 40).is_empty());
    }

    #[test]
    fn launch_smoke_stub_rc_and_env_and_merged_streams() {
        if !has_bash() {
            eprintln!("skip: bash absent");
            return;
        }
        let work = std::env::temp_dir().join(format!("bctsrun-smokeexec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        std::fs::create_dir_all(&work).unwrap();
        // stub：回显 env 两键 + 写 stderr + 退 7。
        let stub = work.join("smoke.sh");
        std::fs::write(&stub, "#!/bin/bash\necho \"K=$SMOKE_KEEP_LOG P=$SMOKE_PHASES\"\necho boom >&2\nexit 7\n").unwrap();
        let r = launch_smoke(&stub, &work).expect("launch");
        assert_eq!(r.rc, 7);
        assert!(!r.ok());
        assert_eq!(r.log, "K=1 P=all\nboom\n");
        assert!(work.join(SMOKE_OUT).is_file());
        // 退 0 形 + 尾 40 行律。
        std::fs::write(&stub, "#!/bin/bash\nfor i in $(seq 1 45); do echo $i; done\n").unwrap();
        let r = launch_smoke(&stub, &work).unwrap();
        assert!(r.ok());
        assert_eq!(tail_lines(&r.log, 40)[0], "6");
        // 脚本缺席 → bash 退 127（非 None——进程面成功发射，rc 透传）。
        let r = launch_smoke(&work.join("nope.sh"), &work).unwrap();
        assert_eq!(r.rc, 127);
        assert!(r.log.contains("nope.sh"));
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn kernel_path_in_repo_or_none() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        match kernel_path(&repo) {
            Some(k) => {
                assert!(k.ends_with("/aarch64-unknown-none/debug/berry-kernel"), "{k}");
                assert!(Path::new(&k).is_absolute(), "{k}");
                // target 目录由调用方定（runner 宪法第 7 步只要求「工作区私有
                // target」，名字里不必有 "target"）：设了 `CARGO_TARGET_DIR` 就核
                // 「恰在其下」——相对路径按 cargo 的规矩从仓库根解。
                if let Some(td) = std::env::var_os("CARGO_TARGET_DIR").filter(|v| !v.is_empty()) {
                    let td = PathBuf::from(td);
                    let td = if td.is_absolute() { td } else { repo.join(td) };
                    assert_eq!(Path::new(&k), td.join("aarch64-unknown-none/debug/berry-kernel"), "{k}");
                }
            }
            None => {
                // cargo 不可用的环境 = None（与 paths.sh 退 1 同形）。
            }
        }
        // 非 cargo 目录（tmp）→ cargo 退非零 → None。
        let tmp = std::env::temp_dir();
        assert_eq!(kernel_path(&tmp), None);
    }
}
