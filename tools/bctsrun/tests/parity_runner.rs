//! bctsrun 十八刀·parity：`--selftest` 38 腿序现场编排面 oracle 对拍。oracle =
//! bash 真跑现役 `tools/bcts-run.sh --selftest` 全程（真源 :380-554 段体
//! 原样——不提取、不改写），与 Rust 镜像 `runner::run_selftest` 对拍：
//! ① stdout 绿行序列逐字全等（行序 = 腿序；行文只含工件 basename / 计数 /
//! 固定文案——零路径段，可直接比对）② stderr 空 ③ 退码 0 ④ 腿数 = 清点
//! 推算（T1 件数 + 5 拒 + 2 对拍 + T2 件数 + 4 拒 + 3 对账 + 16 image）。
//!
//! 另钉：清点律（ls 序 / pr 数值序取尾 `@10 > @9`）/ 变异器产物字节与真源
//! sed·awk 同形（以 bash 真跑 sed/awk 为 oracle）/ 收口红形（合成一腿必红
//! → FAIL 行 + 退 1）/ 工件空集早退形。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。

use bctsrun::runner::{
    self, count_lines_starting, drop_first_marker_block, img_manifest_text, inventory, latest_by_pr,
    sed_line, tsv_mark_expects, LiveCounts, Prelude,
};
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

/// 合成现场目录：原子占位（`common::claim_dir`，QUEUE 续三十七根因——旧
/// `<pid>-<nanos%1e6>` + `remove_dir_all` 预清形同 tick 撞名互清现场；同
/// 测试内 red-w/red-b/red-f 连续三次分配在 macOS 1us 时钟粒度下极易同值）。
fn tmpdir(tag: &str) -> PathBuf {
    common::claim_dir(&format!("prun-{tag}"))
}

/// 真源 oracle：全程真跑（stdout 行 / stderr / rc）。
fn bash_oracle() -> (Vec<String>, String, i32) {
    let o = Command::new(repo_root().join("tools/bcts-run.sh"))
        .arg("--selftest")
        .current_dir(repo_root())
        .output()
        .expect("spawn oracle");
    let out = String::from_utf8_lossy(&o.stdout)
        .lines()
        .map(|s| s.to_string())
        .collect();
    (
        out,
        String::from_utf8_lossy(&o.stderr).into_owned(),
        o.status.code().unwrap_or(-1),
    )
}

fn prelude<'a>(work: &'a Path, frozen: &'a Path) -> Prelude<'a> {
    let repo = repo_root();
    // 借静态：Prelude 持引用——测试内以 Box 泄漏换 'static（单测进程寿命）。
    let tools: &'a Path = Box::leak(repo.join("tools").into_boxed_path());
    let repo_ref: &'a Path = Box::leak(repo.into_boxed_path());
    Prelude {
        script_dir: tools,
        repo: repo_ref,
        work,
        frozen_home: frozen,
        floor_live: 91,
    }
}

#[test]
fn parity_runner_full_selftest_stdout_lines_and_rc() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    let (oracle_out, oracle_err, oracle_rc) = bash_oracle();
    assert_eq!(oracle_rc, 0, "oracle 自身须绿：{oracle_err}");
    assert!(oracle_err.is_empty(), "oracle stderr 须空：{oracle_err}");
    assert_eq!(oracle_out.len(), 39, "oracle = 38 腿绿行 + 1 收口行");

    let work = tmpdir("work");
    let base = tmpdir("base");
    let frozen = repo_root().join("tools/bcts/frozen");
    let pre = prelude(&work, &frozen);
    let (out, err, rc) = runner::run_selftest(&pre, &base).expect("run_selftest Err");
    assert_eq!(rc, 0, "镜像退码：err={err:?}");
    assert!(err.is_empty(), "镜像 stderr 须空：{err:?}");
    assert_eq!(out.len(), oracle_out.len(), "行数：\n镜像={out:#?}\noracle={oracle_out:#?}");
    for (i, (m, o)) in out.iter().zip(oracle_out.iter()).enumerate() {
        assert_eq!(m, o, "行 {i} 不等：\n 镜像={m}\n oracle={o}");
    }
    let _ = std::fs::remove_dir_all(&work);
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn parity_runner_inventory_ls_order_and_latest_by_pr() {
    let inv = inventory(&repo_root().join("tools/bcts/frozen")).expect("inventory");
    // ls 词面序：bcts@0..6 七件递增。
    let names: Vec<String> = inv
        .t1
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    assert!(names.iter().all(|n| n.starts_with("bcts@") && n.ends_with(".toml")));
    // 最新件 = pr 数值最大（现役 @6）。
    assert_eq!(inv.art.file_name().unwrap().to_str().unwrap(), "bcts@6.toml");
    assert_eq!(inv.art2.file_name().unwrap().to_str().unwrap(), "bcts-t2@1.toml");

    // `@10 > @9` 数值序钉板（合成）。
    let syn: Vec<PathBuf> = ["bcts@9.toml", "bcts@10.toml", "bcts@2.toml"]
        .iter()
        .map(|n| PathBuf::from(n))
        .collect();
    assert_eq!(latest_by_pr(&syn, "bcts@").unwrap().to_str().unwrap(), "bcts@10.toml");

    // 工件空集 = None（真源 exit 1 早退形）。
    let empty = tmpdir("empty");
    assert!(inventory(&empty).is_none());
    let _ = std::fs::remove_dir_all(&empty);
}

#[test]
fn parity_runner_sed_awk_mirrors_vs_bash() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    let art = repo_root().join("tools/bcts/frozen/bcts@6.toml");
    let text = std::fs::read_to_string(&art).unwrap();
    let tmp = tmpdir("mut");

    // sed -n 's/^tier1_floor = //p'
    let o = Command::new("bash")
        .arg("-c")
        .arg(format!("sed -n 's/^tier1_floor = //p' '{}'", art.display()))
        .output()
        .unwrap();
    assert_eq!(sed_line(&text, "tier1_floor = "), String::from_utf8_lossy(&o.stdout).trim_end_matches('\n'));

    // grep -c '^expect = '
    let o = Command::new("bash")
        .arg("-c")
        .arg(format!("grep -c '^expect = ' '{}'", art.display()))
        .output()
        .unwrap();
    assert_eq!(
        count_lines_starting(&text, "expect = ").to_string(),
        String::from_utf8_lossy(&o.stdout).trim()
    );

    // sed 's/^schema = 1$/schema = 1\nextra_key = 1/'
    let dst = tmp.join("m1.toml");
    let o = Command::new("bash")
        .arg("-c")
        .arg(format!(
            "sed 's/^schema = 1$/schema = 1\\nextra_key = 1/' '{}' > '{}'",
            art.display(),
            dst.display()
        ))
        .output()
        .unwrap();
    assert!(o.status.success());
    // 镜像侧同变换（经 plan 内部 mut_reject——此处以 drop_first/sed 路径外
    // 的 mut_reject 为私有，改以真源 sed 产物与「首行后插行」字节等价核对）。
    let oracle = std::fs::read_to_string(&dst).unwrap();
    let mut expect = String::new();
    let mut done = false;
    for l in text.lines() {
        expect.push_str(l);
        expect.push('\n');
        if l == "schema = 1" && !done {
            expect.push_str("extra_key = 1\n");
            done = true;
        }
    }
    assert_eq!(oracle, expect);

    // awk 删首 [[marker]] 块（真源 :418）。
    let dst2 = tmp.join("m2.toml");
    let o = Command::new("bash")
        .arg("-c")
        .arg(format!(
            "awk '$0==\"[[marker]]\" && !d {{d=1; drop=1; next}} drop && /^\\[\\[/ {{drop=0}} !drop {{print}}' '{}' > '{}'",
            art.display(),
            dst2.display()
        ))
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    drop_first_marker_block(&text, &tmp.join("m2r.toml")).unwrap();
    let oracle = std::fs::read_to_string(&dst2).unwrap();
    let mirror = std::fs::read_to_string(tmp.join("m2r.toml")).unwrap();
    assert_eq!(mirror, oracle, "awk 删首块镜像 ≠ 真源");
    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn parity_runner_img_manifest_printf_form() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 真源 :503 printf 形逐字节（macOS printf 对 %064d 零填同 GNU）。
    let o = Command::new("bash")
        .arg("-c")
        .arg("printf 'berryos-manifest v1 format_frozen=2026-11-10 entries=01\\nitem path=/KERNEL.ELF sha256=%064d size=000000000001 rollback_index=00000000000000000000 platform_revision=%010d\\n' 0 9")
        .output()
        .unwrap();
    assert_eq!(img_manifest_text(9), String::from_utf8_lossy(&o.stdout));
    assert!(img_manifest_text(9).contains("platform_revision=0000000009"));
    assert_eq!(img_manifest_text(9).lines().count(), 2);
}

#[test]
fn parity_runner_live_counts_and_expects_from_real_tsv() {
    let tsv = "MARK\tbare\tbare-01\tA\nMARK\tbare\tbare-02\tB\nMARK\trootfs\trootfs-01\tC\nMARK\trx\trx-01\tD\nGATE\tabi-check\tjust abi-check\n";
    let c = LiveCounts::from_tsv(tsv);
    assert_eq!(c, LiveCounts { n: 4, bare: 2, rootfs: 1, rx: 1 });
    assert_eq!(tsv_mark_expects(tsv), vec!["A", "B", "C", "D"]);
    // 空行/非 MARK 不数。
    assert_eq!(LiveCounts::from_tsv("").n, 0);
    assert_eq!(LiveCounts::from_tsv("\n\n").n, 0);
}

#[test]
fn runner_red_leg_propagates_to_fail_exit() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 合成现场：frozen 目录只放一份「合法但 pr=0」的 T1/T2 件（拷真件
    // 改名守自证形）——image 腿族 LV/manifest 照常；再令 live.tsv 计数
    // 四门必红（floor_live 抬到 10_000 → 活树计数腿红）→ 收口 FAIL 退 1。
    let work = tmpdir("red-w");
    let base = tmpdir("red-b");
    let frozen = tmpdir("red-f");
    let src = repo_root().join("tools/bcts/frozen");
    std::fs::copy(src.join("bcts@6.toml"), frozen.join("bcts@0.toml")).unwrap();
    // 文件名↔pr 自证：bcts@6 内容 pr=6 与名 @0 不符 → 改 pr 行。
    let t = std::fs::read_to_string(frozen.join("bcts@0.toml")).unwrap();
    std::fs::write(frozen.join("bcts@0.toml"), t.replace("platform_revision = 6", "platform_revision = 0")).unwrap();
    std::fs::copy(src.join("bcts-t2@1.toml"), frozen.join("bcts-t2@0.toml")).unwrap();
    let t2 = std::fs::read_to_string(frozen.join("bcts-t2@0.toml")).unwrap();
    std::fs::write(frozen.join("bcts-t2@0.toml"), t2.replace("platform_revision = 1", "platform_revision = 0")).unwrap();

    let repo = repo_root();
    let tools: &Path = Box::leak(repo.join("tools").into_boxed_path());
    let repo_ref: &Path = Box::leak(repo.clone().into_boxed_path());
    let pre = Prelude {
        script_dir: tools,
        repo: repo_ref,
        work: &work,
        frozen_home: &frozen,
        floor_live: 10_000,
    };
    let (out, err, rc) = runner::run_selftest(&pre, &base).expect("Err");
    assert_eq!(rc, 1, "红腿须退 1：out={out:#?} err={err:#?}");
    assert!(
        err.iter().any(|l| l.contains("活树计数漂移")),
        "活树计数腿须红：err={err:#?}"
    );
    assert!(
        err.iter().any(|l| l.starts_with("bcts: FAIL: selftest") && l.ends_with("腿红")),
        "收口 FAIL 行：err={err:#?}"
    );
    for d in [&work, &base, &frozen] {
        let _ = std::fs::remove_dir_all(d);
    }
}
