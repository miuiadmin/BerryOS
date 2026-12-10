//! bctsrun parity 共享件钉板：`common::claim_dir` 原子占位分配器（QUEUE 续三十七
//! ——三件 run_oracle 同 tick 撞 tmp 目录假红根治）。
//!
//! 钉三律：① 同 instant 并发占位互异（计数段是唯一性来源，与 nanos 同值无关）；
//! ② 占位即独占——我落的件返回时仍在（旧 `remove_dir_all` 形下后到者清先到者）；
//! ③ 在席目录永不被复用或清场（第二次分配换名，第一目录哨兵原样）。
//! 突变红实证（口传）：回退为 `remove_dir_all + create_dir_all` 形 → ②③ 必红。

mod common;

use std::collections::HashSet;

/// 同 instant 并发占位互异 + 独占性：barrier 对齐起跑，逼同 tick 命名面。
#[test]
fn concurrent_claims_are_distinct_and_exclusive() {
    const N: usize = 32;
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(N));
    let handles: Vec<_> = (0..N)
        .map(|i| {
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                let d = common::claim_dir("common-conc");
                std::fs::write(d.join("mine"), i.to_string()).unwrap();
                (d.clone(), std::fs::read_to_string(d.join("mine")).unwrap())
            })
        })
        .collect();
    let mut seen = HashSet::new();
    for (i, h) in handles.into_iter().enumerate() {
        let (d, content) = h.join().unwrap();
        assert!(seen.insert(d.clone()), "并发占位撞目录 {d:?}");
        assert_eq!(content, i.to_string(), "占位后读回的件被他人现场覆盖/清场 {d:?}");
        let _ = std::fs::remove_dir_all(&d);
    }
    assert_eq!(seen.len(), N);
}

/// 在席目录永不被复用或清场：同名两次分配必得两目录，第一目录哨兵原样。
#[test]
fn existing_dir_is_never_reused_or_cleared() {
    let first = common::claim_dir("common-existing");
    std::fs::write(first.join("sentinel"), "keep").unwrap();
    let second = common::claim_dir("common-existing");
    assert_ne!(first, second);
    assert_eq!(std::fs::read_to_string(first.join("sentinel")).unwrap(), "keep");
    assert!(second.is_dir());
    let _ = std::fs::remove_dir_all(&first);
    let _ = std::fs::remove_dir_all(&second);
}

/// 命名律：`bctsrun-parity-<tag>-<pid>-<nanos>-<seq>`，pid 段 = 本进程，seq 单调
/// 递增（两次分配 seq 后者大于前者——计数段不是随机段，重试才有意义）。tag 自身
/// 可含连字符（本测即用 `common-naming`），故首两段 split、尾三段 rsplit 钉板。
#[test]
fn naming_law_pid_and_monotonic_seq() {
    let a = common::claim_dir("common-naming");
    let b = common::claim_dir("common-naming");
    let name = |p: &std::path::Path| p.file_name().unwrap().to_string_lossy().to_string();
    for p in [&a, &b] {
        let n = name(p);
        let head: Vec<&str> = n.splitn(3, '-').collect();
        assert_eq!(&head[..2], &["bctsrun", "parity"], "前缀两段 {n}");
        assert!(head[2].starts_with("common-"), "tag 段 {n}");
        let tail: Vec<&str> = n.rsplit('-').take(3).collect();
        let (seq, nanos, pid) = (tail[0], tail[1], tail[2]);
        assert_eq!(pid, std::process::id().to_string(), "pid 段 {n}");
        assert!(nanos.parse::<u128>().is_ok() && seq.parse::<u64>().is_ok(), "nanos/seq 非数值 {n}");
    }
    let seq_of = |p: &std::path::Path| name(p).rsplit('-').next().unwrap().parse::<u64>().unwrap();
    assert!(seq_of(&b) > seq_of(&a), "seq 非单调 {} {}", name(&a), name(&b));
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}
