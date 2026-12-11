//! bctsrun 十二刀·parity：步⑤结果包 copy 段 oracle 对拍。oracle = bash 真跑
//! ——`bcts-run.sh` :779-791 copy 段逐字提取（合成 SERIAL_LIST / IMG_LOG
//! 驱动；cp/mkdir 的 IO 面由计划落盘侧等价暴露：oracle 真跑 cp 到结果目录
//! ——errno 形不参与对拍，对拍面 = 落盘成功的产物名序 + i 终值）。
//!
//! 对拍口径：两侧消费同一 SERIAL_LIST 文本 →
//! - oracle：段体真跑（mkdir logs + while-read cp boot-$(printf '%02d')），
//!   stdout = 落盘产物名序（成功笔）+ stderr（cp ENOENT 笔——空行/缺失源
//!   的真源行为）+ 尾行 `i=<终值>`；
//! - 镜像：`copy_plan_standard` 过滤出落盘成功的笔（src 在席者）与产物名
//!   序对拍；i 终值 = 计划长度（空行照编号律）。
//!
//! bash 缺席 = skip。段体单源 = 文件定位锚提取，锚漂移即测试红。
//! 尾段 rm 循环（:847）同 read 语义，`cleanup_paths` 面对拍并入。

use bctsrun::copypack::{cleanup_paths, copy_plan_image, copy_plan_standard};
use std::collections::HashMap;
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

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// oracle：copy 段 :779-791 逐字（`$RESULT_DIR`/`$SERIAL_LIST`/`$IMG_LOG`/
/// `$IMAGE_FILE` 由测试注入；段体真跑 cp——产物落 RESULT_DIR/logs/）。
///
/// 定位锚：`RESULT_DIR=$(mktemp -d` 行起（**排 mktemp 行本身**——测试注入
/// RESULT_DIR）至标准流 `done < "$SERIAL_LIST"` 止（第二处 done 行——首处
/// = corpus 拼接单行循环，镜像腿 cp 行后的 KERNEL_SHA 赋值行随段）。
fn oracle_seg(result_dir: &str, serial_list_path: &str) -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.contains("mkdir -p \"$RESULT_DIR/logs\""))
        .expect("bcts-run.sh 缺 copy 段 mkdir 锚");
    let end = lines
        .iter()
        .skip(start)
        .position(|l| l.trim_start().starts_with("done < \"$SERIAL_LIST\""))
        .map(|i| i + start)
        .expect("bcts-run.sh 缺 copy 段止锚（标准流 done 行）");
    assert!(start < end, "copy 段锚序倒置");
    let body = lines[start..=end]
        .iter()
        .map(|l| l.trim_start())
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "set -u\nRESULT_DIR={rd}\nSERIAL_LIST={sl}\nIMAGE_FILE=\n{body}\nfi\nls \"$RESULT_DIR/logs\"\nprintf 'i=%d\\n' \"$i\"\n",
        rd = shell_quote(result_dir),
        sl = shell_quote(serial_list_path),
    )
}

/// 镜像腿 oracle：段首至 `cp \"$IMG_LOG\" …` 行（含），IMAGE_FILE 注入。
fn oracle_seg_image(result_dir: &str, img_log: &str) -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.contains("mkdir -p \"$RESULT_DIR/logs\""))
        .expect("bcts-run.sh 缺 copy 段 mkdir 锚");
    let end = lines
        .iter()
        .skip(start)
        .position(|l| l.contains("cp \"$IMG_LOG\""))
        .map(|i| i + start)
        .expect("bcts-run.sh 缺镜像腿 cp 锚");
    let body = lines[start..=end]
        .iter()
        .map(|l| l.trim_start())
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "set -u\nRESULT_DIR={rd}\nIMG_LOG={il}\nIMAGE_FILE=img\n{body}\nfi\nls \"$RESULT_DIR/logs\"\nprintf 'i=%d\\n' \"$i\"\n",
        rd = shell_quote(result_dir),
        il = shell_quote(img_log),
    )
}

/// 合成现场：src 文件实体化 + SERIAL_LIST 写盘 → oracle 真跑 →
/// (产物名序, stderr, i 终值)。路径重写 = 实体路径映射（对拍面 = 产物名
/// 序与 i，src 路径形不参与对拍）。
fn run_oracle(
    serial_list: &str,
    srcs: &[(String, String)],
) -> (Vec<String>, String, usize) {
    // 原子占位（common::claim_dir）——旧 `<pid>-<nanos>` + remove_dir_all 形同 tick
    // 并发撞名互清现场（QUEUE 续三十七）；占位即独占空目录，不清场。
    let tmp = common::claim_dir("copypack");
    let work = tmp.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let result_dir = tmp.join("result");
    // 逻辑路径 → 实体路径；SERIAL_LIST 行同步重写。
    let mut real: HashMap<String, String> = Default::default();
    for (path, content) in srcs {
        let p = if Path::new(path).is_absolute() {
            tmp.join(path.strip_prefix('/').unwrap())
        } else {
            tmp.join(path)
        };
        if let Some(parent) = p.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        std::fs::write(&p, content).unwrap();
        real.insert(path.clone(), p.to_string_lossy().to_string());
    }
    // 行级重写：逐行映射实体路径后以 '\n' 连接——尾换行有无原样保留
    //（末行无换行 = read 尾行丢弃面的载体，不能凭空补换行；尾换形
    // split 的空尾段不产空行）。
    let mut list_text = String::new();
    let segs: Vec<&str> = serial_list.split('\n').collect();
    for (k, line) in segs.iter().enumerate() {
        if k > 0 {
            list_text.push('\n');
        }
        if let Some(r) = real.get(*line) {
            list_text.push_str(r);
        } else {
            list_text.push_str(line);
        }
    }
    let list_path = work.join("serial-logs.txt");
    std::fs::write(&list_path, &list_text).unwrap();
    let out = Command::new("bash")
        .arg("-c")
        .arg(oracle_seg(&result_dir.to_string_lossy(), &list_path.to_string_lossy()))
        .current_dir(&tmp)
        .output()
        .expect("bash 启动失败");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    // stdout 形态：`ls` 产物名行序 + `i=<n>` 尾行。
    let mut names: Vec<String> = Vec::new();
    let mut i_val = 0usize;
    for line in stdout.lines() {
        if let Some(v) = line.strip_prefix("i=") {
            i_val = v.parse().unwrap_or(0);
        } else if !line.is_empty() {
            names.push(line.to_string());
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    (names, stderr, i_val)
}

/// 镜像腿 oracle 真跑。
fn run_oracle_image(_img_log: &str) -> Vec<String> {
    let tmp = common::claim_dir("copypack-img");
    let result_dir = tmp.join("result");
    let img_path = tmp.join("img-serial.log");
    std::fs::write(&img_path, "EFI boot\n").unwrap();
    let out = Command::new("bash")
        .arg("-c")
        .arg(oracle_seg_image(&result_dir.to_string_lossy(), &img_path.to_string_lossy()))
        .current_dir(&tmp)
        .output()
        .expect("bash 启动失败");
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(String::from_utf8_lossy(&out.stderr).trim().is_empty(), "镜像腿 oracle stderr 非空");
    let mut names: Vec<String> = Vec::new();
    for line in stdout.lines() {
        if !line.is_empty() && !line.starts_with("i=") {
            names.push(line.to_string());
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    names
}

/// 镜像侧：计划过滤落盘成功笔（src 在席）→ 产物名序。
fn mirror_names(serial_list: &str, srcs: &[(String, String)]) -> Vec<String> {
    copy_plan_standard(serial_list)
        .into_iter()
        .filter(|p| srcs.iter().any(|(path, _)| *path == p.src))
        .map(|p| p.dest)
        .collect()
}

#[test]
fn parity_copypack_standard_three_logs() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    let srcs = vec![
        ("/w/s1.log".to_string(), "A\n".to_string()),
        ("/w/s2.log".to_string(), "B\n".to_string()),
        ("/w/s3.log".to_string(), "C\n".to_string()),
    ];
    let list = "/w/s1.log\n/w/s2.log\n/w/s3.log\n";
    let (names, stderr, i_val) = run_oracle(list, &srcs);
    assert!(stderr.is_empty(), "oracle stderr 非空：{stderr}");
    assert_eq!(names, vec!["boot-01.log", "boot-02.log", "boot-03.log"]);
    assert_eq!(i_val, 3);
    assert_eq!(mirror_names(list, &srcs), names);
}

#[test]
fn parity_copypack_empty_line_numbered_but_cp_fails() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 空行 → i 照增（boot-02.log 缺席产物面）+ cp "" ENOENT stderr 真源
    // 行为；i 终值 3 ≠ N_LOGS 口径 2 ——「共 $i 份」计数律钉板。
    let srcs = vec![
        ("/w/s1.log".to_string(), "A\n".to_string()),
        ("/w/s3.log".to_string(), "C\n".to_string()),
    ];
    let list = "/w/s1.log\n\n/w/s3.log\n";
    let (names, stderr, i_val) = run_oracle(list, &srcs);
    assert_eq!(names, vec!["boot-01.log", "boot-03.log"], "空行笔 cp 失败不落产物");
    // cp 的 ENOENT 文案按宿主：macOS 是「cp: : No such file or directory」，GNU coreutils
    // 是「cp: cannot stat '': No such file or directory」。断的是 cp 对空源报 ENOENT 这件事。
    assert!(
        stderr.contains("cp: : No such file or directory") || stderr.contains("cp: cannot stat ''"),
        "cp ENOENT 未现：{stderr}"
    );
    assert_eq!(i_val, 3, "i 照增（空行占编号）");
    assert_eq!(mirror_names(list, &srcs), names);
    // cleanup 面：空行照列（rm -f "" 静默）。
    assert_eq!(cleanup_paths(list).len(), 3);
}

#[test]
fn parity_copypack_missing_src_numbered_but_fails() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // 列表含未实体化路径（smoke.out 声称而文件缺失形）→ 编号占位、产物
    // 缺该号、stderr 报真源 ENOENT。
    let srcs = vec![("/w/s1.log".to_string(), "A\n".to_string())];
    let list = "/w/s1.log\n/w/ghost.log\n";
    let (names, stderr, i_val) = run_oracle(list, &srcs);
    assert_eq!(names, vec!["boot-01.log"]);
    assert!(stderr.contains("No such file or directory"), "ghost 笔 ENOENT 未现：{stderr}");
    assert_eq!(i_val, 2);
    assert_eq!(mirror_names(list, &srcs), names);
}

#[test]
fn parity_copypack_tail_no_newline_dropped() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // read 尾行丢弃：末条不进拷贝计划（N_LOGS 计数含它——corpus 拼接段
    // 同款分歧面）。
    let srcs = vec![
        ("/w/s1.log".to_string(), "A\n".to_string()),
        ("/w/s2.log".to_string(), "B\n".to_string()),
    ];
    let list = "/w/s1.log\n/w/s2.log";
    let (names, stderr, i_val) = run_oracle(list, &srcs);
    assert!(stderr.is_empty(), "oracle stderr 非空：{stderr}");
    assert_eq!(names, vec!["boot-01.log"]);
    assert_eq!(i_val, 1, "末条不进循环体——i 只数到 1");
    assert_eq!(mirror_names(list, &srcs), names);
    assert_eq!(copy_plan_standard(list).len(), 1);
}

#[test]
fn parity_copypack_ten_logs_natural_two_digit() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // ≥10 自然十进制（%02d 最小宽度不截断）。
    let srcs: Vec<(String, String)> = (1..=11)
        .map(|n| (format!("/w/s{n}.log"), format!("L{n}\n")))
        .collect();
    let list = srcs.iter().map(|(p, _)| format!("{p}\n")).collect::<String>();
    let (names, stderr, i_val) = run_oracle(&list, &srcs);
    assert!(stderr.is_empty(), "oracle stderr 非空：{stderr}");
    let expect: Vec<String> = (1..=11).map(|n| format!("boot-{n:02}.log")).collect();
    assert_eq!(names, expect);
    assert_eq!(i_val, 11);
    assert_eq!(mirror_names(&list, &srcs), names);
}

#[test]
fn parity_copypack_image_leg_single_boot() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    let names = run_oracle_image("/w/img-serial.log");
    assert_eq!(names, vec!["boot-01.log"]);
    assert_eq!(copy_plan_image("/w/img-serial.log").len(), 1);
}

#[test]
fn parity_copypack_cleanup_paths_read_semantics() {
    if !sh_ok() {
        eprintln!("skip: bash 缺席");
        return;
    }
    // rm 循环（:847）与 copy 段同一 read 语义：尾行无换行弃、空行照列。
    // oracle = 该行真跑于合成 SERIAL_LIST，stderr 空（rm -f 静默面不产生
    // 输出）——本腿镜像侧钉语义即可（stderr 非断言面）。
    assert_eq!(
        cleanup_paths("/a\n/b\n/c\n"),
        vec!["/a".to_string(), "/b".to_string(), "/c".to_string()]
    );
    assert_eq!(cleanup_paths("/a\n/b"), vec!["/a".to_string()]);
    assert_eq!(cleanup_paths("").len(), 0);
}
