//! parity 测试共享件：合成现场目录的**原子占位**分配器。
//!
//! 根因（QUEUE 续三十七，2026-11-24 实测坐实）：copypack/smokeload/t2echo 三件
//! `run_oracle` 原以 `<prefix>-<pid>-<nanos()>` 命名 tmp 目录，开头
//! `remove_dir_all(&tmp)` 再 `create_dir_all`。macOS `SystemTime` 时钟粒度 1us
//! （`as_nanos` 200000 连续对 186517 对同值），cargo 默认并发下两测同 tick 落
//! 同一目录：后到者的 `remove_dir_all` 清掉先到者刚写的 entries-t2.tsv /
//! serial-logs.txt，oracle 读到截断文件 → 假红（`--test-threads=16` 六跑 2 红，
//! 全工作区默认并发 3 跑 2 红）。
//!
//! 修法两件缺一不可：
//! - 命名加进程内 `AtomicU64` 单调计数段——同 tick 两次分配名必异（nanos 段
//!   保留只为跨进程/跨次运行的可读性与残件溯源，不参与唯一性）；
//! - `create_dir` 原子占位替代 `remove_dir_all + create_dir_all`——目录在席
//!   （他测残留或同 tick 撞名）即 `AlreadyExists`，计数续增重试而**不清场**：
//!   占位成功 = 独占一个空目录，别人的现场永不被触碰。
//!
//! 单一职责：只分配目录，不建子结构（work/result 子目录归各 run_oracle 自建）。
//! 钉板测试在 `tests/parity_common.rs`（`tests/common/` 下模块不构成测试二进制）。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// 进程内单调段——同 tick 两次 `claim_dir` 的唯一性来源。
static SEQ: AtomicU64 = AtomicU64::new(0);

/// 占位重试上限：计数段单调，理论一次命中；上限只是防病态文件系统（EEXIST
/// 恒返）下的死循环，超限 loud panic 优于静默复用他测现场。
const MAX_RETRY: u32 = 1024;

/// 在系统 tmp 下原子占位一个空目录：`bctsrun-parity-<tag>-<pid>-<nanos>-<seq>`。
///
/// 成功返回的目录**已存在且为空、归调用方独占**；调用方按需 `create_dir_all`
/// 子目录，收尾自行 `remove_dir_all`。`tag` 须为文件名安全串（调用方常量）。
pub fn claim_dir(tag: &str) -> PathBuf {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    for _ in 0..MAX_RETRY {
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let d = base.join(format!("bctsrun-parity-{tag}-{pid}-{nanos}-{seq}"));
        match std::fs::create_dir(&d) {
            Ok(()) => return d,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("claim_dir({tag}) 建目录失败 {d:?}: {e}"),
        }
    }
    panic!("claim_dir({tag}) 占位 {MAX_RETRY} 次仍撞名——tmp 基目录异常");
}
