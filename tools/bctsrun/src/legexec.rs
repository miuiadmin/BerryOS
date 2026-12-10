//! bctsrun 十七刀：`--selftest` 腿族执行面镜像（现役单源 = `tools/bcts-run.sh`
//! :386-396 `leg()` 计分器 + :402-544 腿族现场——彻底 Rust 化轨道 b 层 #7
//! 刀序末档十七刀，CLI 收官刀之一）。
//!
//! 十六刀已钉「计分面」（绿红行文/变异器文本变换）；本刀补执行面：真源
//! `leg()` 的执行核 = `eval "$3" > "$WORK/st.out" 2> "$WORK/st.err"` + rc
//! 取 `$?`。镜像 = bash -c 真跑命令串 + 双流重定向**旁件**（st.out/st.err
//! 落 work 目录）+ rc 原样（127 找不到命令/130 中断等形透传）。
//!
//! 旁件写读回路（非内存管道）：腿文案的 stderr 尾段读的是**旁件终态**
//! （`tail -2 "$WORK/st.err"`）——eval 重定向先截断语义：旁件先建/先清，
//! 命令串自身不得再带重定向（真源腿命令族确不带——命令串由 runner 按
//! 真源现场拼装，已 shell_quote）。
//!
//! 与真源的分工：本刀 = 单腿执行 + 计分组合；34 腿序编排（工件清点/
//! 合成现场布置/收口退码）归十八刀 runner——现场布置含 mktemp 目录族
//! 与变异器产件，进程重，独立成刀。
//!
//! 钉序发现（真源 :388-391）：rc 取值恰在 eval 之后零语句间隔——腿命令
//! 串里的 `set -u` 类前缀不泄漏到外层（eval 子壳语义）；镜像 bash -c
//! 每腿独立进程同形。

use crate::selftest::{leg, LegOutcome};

/// 单腿执行出口：rc + stdout/stderr 全文（旁件读回）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegRun {
    pub rc: i32,
    pub stdout: String,
    pub stderr: String,
}

/// 旁件名（真源词面 `st.out` / `st.err`）。
pub const ST_OUT: &str = "st.out";
pub const ST_ERR: &str = "st.err";

/// `eval "$3" > "$WORK/st.out" 2> "$WORK/st.err"` 镜像：bash -c 真跑，
/// 双流重定向旁件，旁件读回全文。
///
/// bash 缺席 = None（parity skip 守卫同款先例——调用方如实 skip）。
/// rc 取 `status.code()`；信号终止（无 code）= -1 占位（真源 `$?` 在
/// 信号面得 128+N——合成腿族不构造信号面，parity 不对拍此形）。
pub fn eval_leg(cmd: &str, work: &std::path::Path) -> Option<LegRun> {
    let out_path = work.join(ST_OUT);
    let err_path = work.join(ST_ERR);
    let out = std::fs::File::create(&out_path).ok()?;
    let err = std::fs::File::create(&err_path).ok()?;
    let status = std::process::Command::new("bash")
        .arg("-c")
        .arg(cmd)
        .stdout(std::process::Stdio::from(out))
        .stderr(std::process::Stdio::from(err))
        .status()
        .ok()?;
    let stdout = std::fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = std::fs::read_to_string(&err_path).unwrap_or_default();
    Some(LegRun {
        rc: status.code().unwrap_or(-1),
        stdout,
        stderr,
    })
}

/// 腿族执行 + 计分面组合（真源 `leg()` 全行为一体的纯函数核）：
/// 真跑 → `(名, 期望 rc, 实得 rc, st.err 全文)` → 绿红行。
///
/// 返回 LegOutcome（十六刀计分面出口——stdout 绿行 / stderr 红行含
/// `format_tail2(stderr)` 尾段 / pass 位）。
pub fn run_leg(
    name: &str,
    expect: i32,
    cmd: &str,
    work: &std::path::Path,
) -> Option<LegOutcome> {
    let run = eval_leg(cmd, work)?;
    Some(leg(name, expect, run.rc, &run.stderr))
}

/// 计分簿（真源 `legs`/`fail_legs` 双计数器 + 行缓冲——`--selftest` 臂
/// 全程单实例，绿红行按序积攒供收口统一发射）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LegBook {
    pub legs: usize,
    pub fail_legs: usize,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

impl LegBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记一腿（执行 + 计分一体；bash 缺席 = None 如实上抛——真源无此面，
    /// 镜像侧 parity 守卫消费）。
    pub fn record(&mut self, name: &str, expect: i32, cmd: &str, work: &std::path::Path) -> Option<bool> {
        let o = run_leg(name, expect, cmd, work)?;
        self.legs += 1;
        self.stdout.extend(o.stdout);
        self.stderr.extend(o.stderr);
        if !o.pass {
            self.fail_legs += 1;
        }
        Some(o.pass)
    }

    /// 收口（真源 :547-553）：红腿 > 0 → stderr FAIL 行退 1；否则 stdout
    /// 绿行退 0——十六刀 `final_lines` 的簿面组合。
    pub fn finalize(&self) -> (Vec<String>, Vec<String>, i32) {
        crate::selftest::final_lines(self.legs, self.fail_legs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "bctsrun-legexec-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
                % 1_000_000
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn eval_leg_streams_and_rc() {
        let tmp = tmpdir("ev");
        let r = eval_leg("echo hi; echo bad >&2; exit 3", &tmp).unwrap();
        assert_eq!(r.rc, 3);
        assert_eq!(r.stdout, "hi\n");
        assert_eq!(r.stderr, "bad\n");
        // 旁件在席且内容 = 双流终态（写读回路实证）。
        assert_eq!(std::fs::read_to_string(tmp.join(ST_OUT)).unwrap(), "hi\n");
        assert_eq!(std::fs::read_to_string(tmp.join(ST_ERR)).unwrap(), "bad\n");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn eval_leg_sidecar_truncated_per_leg() {
        // 旁件先清后写：上一腿残留不泄漏（> 旁件截断语义）。
        let tmp = tmpdir("tr");
        std::fs::write(tmp.join(ST_ERR), "stale long content\n").unwrap();
        let r = eval_leg("true", &tmp).unwrap();
        assert_eq!(r.rc, 0);
        assert_eq!(r.stderr, "");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn eval_leg_rc_127_missing_command() {
        let tmp = tmpdir("127");
        let r = eval_leg("definitely_absent_cmd_xyz", &tmp).unwrap();
        assert_eq!(r.rc, 127);
        // 旁件有 bash 报错行（tail2 非空）。
        assert!(!r.stderr.is_empty());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn run_leg_green_and_red_lines() {
        let tmp = tmpdir("rl");
        let g = run_leg("绿腿", 0, "true", &tmp).unwrap();
        assert_eq!(g.stdout, vec!["bcts: selftest 腿绿：绿腿".to_string()]);
        assert!(g.stderr.is_empty());
        assert!(g.pass);
        let r = run_leg("红腿", 0, "echo one; echo two >&2; exit 2", &tmp).unwrap();
        assert!(r.stdout.is_empty());
        assert_eq!(
            r.stderr,
            vec!["bcts: selftest 腿红：红腿（期望 rc=0 实得 rc=2）：two ".to_string()]
        );
        assert!(!r.pass);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn leg_book_scoring_and_finalize() {
        let tmp = tmpdir("bk");
        let mut b = LegBook::new();
        assert!(b.record("a", 0, "true", &tmp).unwrap());
        assert!(!b.record("b", 2, "exit 5", &tmp).unwrap());
        assert!(b.record("c", 0, "true", &tmp).unwrap());
        assert_eq!(b.legs, 3);
        assert_eq!(b.fail_legs, 1);
        let (out, err, code) = b.finalize();
        assert!(out.is_empty());
        assert_eq!(err, vec!["bcts: FAIL: selftest 1/3 腿红".to_string()]);
        assert_eq!(code, 1);
        // 全绿收口。
        let mut b2 = LegBook::new();
        assert!(b2.record("x", 0, "true", &tmp).unwrap());
        let (out, err, code) = b2.finalize();
        assert_eq!(code, 0);
        assert!(err.is_empty());
        assert_eq!(out.len(), 1);
        assert!(out[0].starts_with("bcts: selftest 1/1 腿绿"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn leg_book_red_line_uses_sidecar_stderr() {
        // 红腿尾段读旁件终态（tail2 面）：多行 stderr 只取尾 2 行。
        let tmp = tmpdir("sc");
        let mut b = LegBook::new();
        assert!(!b
            .record("多行", 0, "echo e1 >&2; echo e2 >&2; echo e3 >&2; exit 1", &tmp)
            .unwrap());
        assert_eq!(
            b.stderr,
            vec!["bcts: selftest 腿红：多行（期望 rc=0 实得 rc=1）：e2 e3 ".to_string()]
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
