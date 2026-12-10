//! bctsrun 十六刀·parity：`--selftest` 计分面 oracle 对拍。oracle = bash 真跑
//! ——`bcts-run.sh` 变异器/`leg()`/收口段逐字提取（:365-380 + :386-396 +
//! :406/:466 期望串 printf + :428-453 两腿 + :547-553 收口）以合成现场驱动，
//! 与 Rust 镜像逐行/逐字节对拍。腿族执行面（parse_frozen 子进程）归后续片。
//!
//! bash 缺席 = skip（parity 先例同款守卫）。

use bctsrun::{
    format_diff_head, format_tail2, leg, live_count_leg, snapshot_cmp_leg, t1_meta_expect,
    t2_meta_expect, t2_mut_drop_case, t2_mut_rename_op, final_lines,
};
use std::path::PathBuf;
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
/// `<pid>-<nanos%1e6>` + `remove_dir_all` 预清形同 tick 撞名互清现场）。
fn tmpdir(tag: &str) -> PathBuf {
    common::claim_dir(&format!("pst-{tag}"))
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// oracle：`leg()` 函数体 + 腿调用提取（:386-396——`legs=0` 声明后首函数
/// 闭括号段）。
fn leg_fn_body() -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.trim_start().starts_with("leg() {"))
        .expect("leg() 锚");
    let end = start
        + lines[start..]
            .iter()
            .position(|l| *l == "  }")
            .expect("leg 闭括号");
    // 函数体在 `if [ "$SELFTEST" = 1 ]` 内——提取后需在顶层可跑：剥一层缩进。
    let body: Vec<String> = lines[start..=end]
        .iter()
        .map(|l| l.strip_prefix("  ").unwrap_or(l).to_string())
        .collect();
    body.join("\n")
}

/// oracle：变异器双函数体提取（:366-380）。
fn mutator_bodies() -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let s1 = lines
        .iter()
        .position(|l| l.starts_with("t2_mut_drop_case() {"))
        .expect("drop_case 锚");
    let e1 = s1 + lines[s1..].iter().position(|l| *l == "}").expect("drop_case 闭");
    let s2 = lines
        .iter()
        .position(|l| l.starts_with("t2_mut_rename_op() {"))
        .expect("rename_op 锚");
    let e2 = s2 + lines[s2..].iter().position(|l| *l == "}").expect("rename_op 闭");
    // 两函数体拼一段（awk 变量 -v 注入）。
    format!("{}\n{}\n", lines[s1..=e1].join("\n"), lines[s2..=e2].join("\n"))
}

/// oracle：收口段提取（:547-553——`if [ "$fail_legs" -gt 0 ]` 至 `exit 0`）。
fn final_body() -> String {
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    let start = lines
        .iter()
        .position(|l| l.contains("if [ \"$fail_legs\" -gt 0 ]; then"))
        .expect("收口锚");
    let end = start
        + lines[start..]
            .iter()
            .position(|l| l.trim() == "exit 0")
            .expect("收口 exit 0");
    lines[start..=end]
        .iter()
        .map(|l| l.strip_prefix("  ").unwrap_or(l).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// bash 跑一段脚本：返回 (rc, stdout, stderr)。
fn bash(script: &str) -> (i32, String, String) {
    let o = Command::new("bash")
        .arg("-c")
        .arg(script)
        .output()
        .expect("spawn bash");
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into_owned(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

/// 腿绿/腿红行逐字对拍（绿红 × rc 组合 × stderr 尾形）。
#[test]
fn parity_leg_lines() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let d = tmpdir("leg");
    let cases: Vec<(&str, i32, i32, &str)> = vec![
        ("顶层未知键硬拒", 2, 2, "bcts: REJECT: 顶层未知键\n脚注行\n"),
        ("空集守卫（90 件拒跑）", 2, 0, "bcts: REJECT: x\nline2\n"),
        ("x 腿", 0, 1, ""),
        ("尾无换形腿", 1, 1, "e1\ne2\ne3"),
        ("单行腿", 0, 0, "only\n"),
    ];
    for (name, want, got, err) in &cases {
        // 语料写旁件 seed（leg 内 eval 重定向会先截断 st.err——猫必须读旁件）。
        let seed = d.join("st.err.seed");
        std::fs::write(&seed, err).unwrap();
        let seed_q = shell_quote(&seed.to_string_lossy());
        // $3 命令串：eval 内裸 exit 会杀当前壳——真源腿全为函数调用（return
        // 语义），合成面用子 shell 复现实得 rc；cat seed >&2 落 st.err。
        let cmdstr = format!("cat {f} >&2; ( exit {g} )", f = seed_q, g = got);
        let script = format!(
            "set -u\nlegs=0\nfail_legs=0\nWORK={w}\n{f}\nleg {n} {want} {c}\nprintf 'legs=%s fail=%s\\n' \"$legs\" \"$fail_legs\"\nexit 0\n",
            w = shell_quote(&d.to_string_lossy()),
            f = leg_fn_body(),
            n = shell_quote(name),
            want = want,
            c = shell_quote(&cmdstr),
        );
        let (rc, out, errout) = bash(&script);
        assert_eq!(rc, 0, "oracle 脚本须 0（leg 不改总退码）");
        let r = leg(name, *want, *got, err);
        // 行面：只取腿行（计数行另比）。
        let leg_line_out: Vec<String> = out.lines().filter(|l| l.starts_with("bcts: selftest")).map(|s| s.to_string()).collect();
        let leg_line_err: Vec<String> = errout.lines().filter(|l| l.starts_with("bcts: selftest")).map(|s| s.to_string()).collect();
        assert_eq!(leg_line_out, r.stdout, "腿 stdout 行不等：{name}");
        assert_eq!(leg_line_err, r.stderr, "腿 stderr 行不等：{name}");
        // 计数律（printf 行在 leg 之后）。
        let tail = out.lines().last().unwrap_or("");
        let expect_counts = if r.pass { "legs=1 fail=0" } else { "legs=1 fail=1" };
        assert_eq!(tail, expect_counts, "计数不等：{name}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// 变异器双面对拍：真件（最新 t2 冻结件）+ 合成语料（首/中/末块删、缺席、
/// rename 锚）。
#[test]
fn parity_mutators_on_real_and_synthetic() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let d = tmpdir("mut");
    // 真件。
    let frozen = repo_root().join("tools/bcts/frozen");
    let arts: Vec<_> = std::fs::read_dir(&frozen)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .map(|n| n.starts_with("bcts-t2@") && n.ends_with(".toml"))
                .unwrap_or(false)
        })
        .collect();
    assert!(!arts.is_empty(), "缺 bcts-t2 冻结件");
    let mut docs: Vec<String> = vec![];
    for a in &arts {
        docs.push(std::fs::read_to_string(a).unwrap());
    }
    // 合成语料。
    docs.push(
        "schema = 1\n[[contract]]\nname = \"A\"\n[[contract.case]]\nid = \"keep-1\"\nclass = \"seq\"\n[[contract.case]]\nid = \"drop-me\"\nclass = \"seq\"\n[[contract.case]]\nid = \"keep-2\"\n[[contract.op]]\nname = \"PUT\"\n"
            .to_string(),
    );
    docs.push("[[contract.case]]\nid = \"only\"\n".to_string());
    docs.push("no blocks at all\n".to_string());
    docs.push("a\n[[contract.case]]\nid = \"k\"".to_string()); // 末行无换形

    let mut n = 0usize;
    for (di, doc) in docs.iter().enumerate() {
        let f = d.join(format!("doc-{di}.toml"));
        std::fs::write(&f, doc).unwrap();
        for (tag, drop_id) in [("drop-me", "drop-me"), ("absent", "absent"), ("only", "only"), ("k", "k")] {
            let out_f = d.join(format!("out-drop-{di}-{tag}.toml"));
            let script = format!(
                "{b}t2_mut_drop_case {doc} {id} >{o}\n",
                b = mutator_bodies(),
                doc = shell_quote(&f.to_string_lossy()),
                id = shell_quote(drop_id),
                o = shell_quote(&out_f.to_string_lossy()),
            );
            let (rc, _, stderr) = bash(&script);
            assert_eq!(rc, 0, "oracle drop 失败：{stderr}");
            let oracle = std::fs::read_to_string(&out_f).unwrap();
            let mirror = t2_mut_drop_case(doc, drop_id);
            assert_eq!(mirror, oracle, "drop_case 不等：doc#{di} id={tag}");
            n += 1;
        }
        // rename。
        let out_f = d.join(format!("out-ren-{di}.toml"));
        let script = format!(
            "{b}t2_mut_rename_op {doc} PUT PUTX >{o}\n",
            b = mutator_bodies(),
            doc = shell_quote(&f.to_string_lossy()),
            o = shell_quote(&out_f.to_string_lossy()),
        );
        let (rc, _, stderr) = bash(&script);
        assert_eq!(rc, 0, "oracle rename 失败：{stderr}");
        let oracle = std::fs::read_to_string(&out_f).unwrap();
        assert_eq!(t2_mut_rename_op(doc, "PUT", "PUTX"), oracle, "rename 不等：doc#{di}");
        n += 1;
    }
    eprintln!("mutator parity cases: {n}");
    assert!(n >= 20, "对拍面须 ≥20");
    let _ = std::fs::remove_dir_all(&d);
}

/// META 期望串 printf 形对拍（T1/T2 两 printf 行逐字提取）。
#[test]
fn parity_meta_expect_printf() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    // T1: a_meta=$(printf 'META\t%s\t%s\t%s\t1\t' ...)；T2: t2a_meta=…四 %s。
    let t1 = src
        .lines()
        .find(|l| l.contains("a_meta=$(printf 'META\\t%s\\t%s\\t%s\\t1\\t'"))
        .expect("T1 printf 锚");
    let _ = t1;
    let t2 = src
        .lines()
        .find(|l| l.contains("t2a_meta=$(printf 'META\\t%s\\t%s\\t%s\\t%s\\t'"))
        .expect("T2 printf 锚");
    let _ = t2;
    // oracle：printf 真跑（形参集）。
    for (pr, floor, cnt) in [("6", "91", "91"), ("0", "90", "90"), ("10", "105", "104")] {
        let script = format!("printf 'META\\t%s\\t%s\\t%s\\t1\\t' {p} {f} {c}\n", p = shell_quote(pr), f = shell_quote(floor), c = shell_quote(cnt));
        let (rc, out, _) = bash(&script);
        assert_eq!(rc, 0);
        assert_eq!(t1_meta_expect(pr, floor, cnt), out, "T1 期望串不等");
    }
    for (pr, floor, ctr, cnt) in [("1", "31", "2", "31"), ("0", "30", "2", "30")] {
        let script = format!("printf 'META\\t%s\\t%s\\t%s\\t%s\\t' {p} {f} {c} {n}\n", p = shell_quote(pr), f = shell_quote(floor), c = shell_quote(ctr), n = shell_quote(cnt));
        let (rc, out, _) = bash(&script);
        assert_eq!(rc, 0);
        assert_eq!(t2_meta_expect(pr, floor, ctr, cnt), out, "T2 期望串不等");
    }
}

/// 两态清单对拍腿 + 收口段（真源提取段体以合成计数驱动）。
#[test]
fn parity_live_snapshot_and_final() {
    if !sh_ok() {
        eprintln!("skip: bash absent");
        return;
    }
    let d = tmpdir("fin");
    // 活树腿：真源 live.tsv 合成（build_live_tsv 提取真跑）→ 计数四门 →
    // 行文（:428-439）。
    let src = std::fs::read_to_string(repo_root().join("tools/bcts-run.sh")).unwrap();
    let lines: Vec<&str> = src.lines().collect();
    // 活树腿段 = 「build_live_tsv "$WORK/live.tsv"」行起、至「腿红：活树计数
    // 漂移」echo 行后的 fi 止（:428-439）。
    let l0 = lines
        .iter()
        .position(|l| l.trim() == "build_live_tsv \"$WORK/live.tsv\"")
        .expect("live 腿起锚");
    let l1r = l0 + lines[l0..]
        .iter()
        .position(|l| l.contains("echo \"bcts: selftest 腿红：活树计数漂移"))
        .expect("活树红行锚");
    // 其后两行 = fail_legs 自增 + fi（红分支收口）。
    assert!(lines[l1r + 1].contains("fail_legs=$((fail_legs+1))"), "红分支自增锚：{:?}", lines[l1r + 1]);
    assert!(lines[l1r + 2].trim() == "fi", "红分支 fi 锚：{:?}", lines[l1r + 2]);
    let l1 = l1r + 2;
    let seg: Vec<String> = lines[l0..=l1]
        .iter()
        .map(|l| l.strip_prefix("  ").unwrap_or(l).to_string())
        .collect();
    let live_tsv = d.join("live.tsv");
    // build_live_tsv 体提取（:243-263）。
    let b0 = lines
        .iter()
        .position(|l| l.starts_with("build_live_tsv() {"))
        .expect("build_live_tsv 锚");
    let b1 = b0 + lines[b0..].iter().position(|l| *l == "}").expect("blv 闭");
    let script = format!(
        "set -u\nWORK={w}\nSCRIPT_DIR={sd}\nTIER1_FLOOR_LIVE=91\nfail_legs=0\nlegs=0\n{blv}\n{seg}\nprintf '|legs=%s fail=%s\\n' \"$legs\" \"$fail_legs\"\n",
        w = shell_quote(&d.to_string_lossy()),
        sd = shell_quote(&repo_root().join("tools").to_string_lossy()),
        blv = lines[b0..=b1].join("\n"),
        seg = seg.join("\n"),
    );
    let _ = live_tsv;
    let (rc, out, stderr) = bash(&script);
    assert_eq!(rc, 0, "oracle live 腿失败：{stderr}");
    // 真源绿形：91/32/56/3。
    let ln = 91;
    let g = live_count_leg(ln, 32, 56, 3, 91);
    assert!(g.pass);
    assert_eq!(out.lines().next().unwrap_or(""), g.stdout[0], "活树绿行不等");
    // 计数漂移合成腿：以变异计数直接调 oracle 行（绕 build）——镜像侧同参。
    let script2 = format!(
        "set -u\nWORK={w}\nfail_legs=0\nlegs=0\nlive_n=90 live_bare=31 live_rootfs=56 live_rx=3; legs=$((legs+1)); if [ \"$live_n\" -ge 91 ] && [ \"$live_bare\" -eq 32 ] && [ \"$live_rootfs\" -eq 56 ] && [ \"$live_rx\" -eq 3 ]; then echo \"bcts: selftest 腿绿：活树清单合成（${{live_n}} 件 = 裸相 ${{live_bare}} + rootfs ${{live_rootfs}} + RX ${{live_rx}}，≥ 下限 91）\"; else echo \"bcts: selftest 腿红：活树计数漂移（bare=${{live_bare}} rootfs=${{live_rootfs}} rx=${{live_rx}}）\" >&2; fail_legs=$((fail_legs+1)); fi\nprintf 'legs=%s fail=%s\\n' \"$legs\" \"$fail_legs\"\n",
        w = shell_quote(&d.to_string_lossy()),
    );
    let (rc2, out2, err2) = bash(&script2);
    assert_eq!(rc2, 0);
    let r = live_count_leg(90, 31, 56, 3, 91);
    assert!(!r.pass);
    assert_eq!(err2.trim(), r.stderr[0], "活树红行不等");
    assert_eq!(out2.trim(), "legs=1 fail=1");
    // 快照对拍腿：真源段（:440-453）绿形（真件 = 活树同源）+ 红形（合成
    // 漂移 expects）。
    // 锚 = 快照对拍注释行后的 legs 自增行；段止 = 红分支 fi（含 fail_legs 自增）。
    let cmt = lines
        .iter()
        .position(|l| l.contains("冻结件 ↔ 活树单源快照对拍"))
        .expect("快照对拍注释锚");
    let s0 = cmt
        + lines[cmt..]
            .iter()
            .position(|l| l.trim() == "legs=$((legs+1))")
            .expect("快照腿 legs 锚");
    let s1r = s0 + lines[s0..]
        .iter()
        .position(|l| l.contains("echo \"bcts: selftest 腿红：冻结件与活树标记集漂移"))
        .expect("快照红行锚");
    assert!(lines[s1r + 1].contains("fail_legs=$((fail_legs+1))"), "快照红分支自增锚");
    assert!(lines[s1r + 2].trim() == "fi", "快照红分支 fi 锚");
    let s1 = s1r + 2;
    let frozen_home = repo_root().join("tools/bcts/frozen");
    let art = {
        let mut best: Option<(i64, std::path::PathBuf)> = None;
        for e in std::fs::read_dir(&frozen_home).unwrap().flatten() {
            let n = e.file_name().into_string().unwrap_or_default();
            if n.starts_with("bcts@") && n.ends_with(".toml") {
                let pr: i64 = n[5..n.len() - 5].parse().unwrap_or(0);
                if best.as_ref().map(|(bp, _)| pr >= *bp).unwrap_or(true) {
                    best = Some((pr, e.path()));
                }
            }
        }
        best.unwrap().1
    };
    let script3 = format!(
        "set -u\nWORK={w}\nSCRIPT_DIR={sd}\nfail_legs=0\nlegs=0\nTIER1_FLOOR_LIVE=91\n{blv}\n{blv2}\nART={art}\nbuild_live_tsv \"$WORK/live.tsv\"\nlive_n=$(grep -c $'^MARK\\t' \"$WORK/live.tsv\")\n{seg}\nprintf '|legs=%s fail=%s\\n' \"$legs\" \"$fail_legs\"\n",
        w = shell_quote(&d.to_string_lossy()),
        sd = shell_quote(&repo_root().join("tools").to_string_lossy()),
        blv = lines[b0..=b1].join("\n"),
        blv2 = format!("parse_frozen() {{ python3 \"$SCRIPT_DIR/bcts/t1_check.py\" \"$1\"; }}"),
        art = shell_quote(&art.to_string_lossy()),
        seg = lines[s0..=s1]
            .iter()
            .map(|l| l.strip_prefix("  ").unwrap_or(l).to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    );
    let (rc3, out3, stderr3) = bash(&script3);
    assert_eq!(rc3, 0, "oracle 快照腿失败：{stderr3}");
    // 活树 TSV = build_live_tsv（绿形——快照 = 91 件）。
    let live_tsv_text = std::fs::read_to_string(d.join("live.tsv")).unwrap();
    let live_expects: Vec<String> = live_tsv_text
        .lines()
        .filter(|l| l.starts_with("MARK\t"))
        .map(|l| l.split('\t').nth(3).unwrap_or("").to_string())
        .collect();
    let frozen_expects: Vec<String> = {
        let tsv = Command::new("python3")
            .arg(repo_root().join("tools/bcts/t1_check.py"))
            .arg(&art)
            .output()
            .expect("t1_check");
        String::from_utf8_lossy(&tsv.stdout)
            .lines()
            .filter(|l| l.starts_with("MARK\t"))
            .map(|l| l.split('\t').nth(3).unwrap_or("").to_string())
            .collect()
    };
    let n_live = live_expects.len();
    let g = snapshot_cmp_leg(&frozen_expects, &live_expects, n_live, "");
    assert!(g.pass, "真源绿形：冻结件与活树须全等");
    assert_eq!(out3.lines().next().unwrap_or(""), g.stdout[0], "快照绿行不等");
    // 红形：合成漂移（diff head 文本律）。
    let diff_text = "1a2\n> X ok\n3d3\n< Y ok\n4c4\n< Z\n---\n> W\n5d6\n< T\n";
    let oracle_head = bash(&format!("diff /dev/null /dev/null >/dev/null 2>&1; printf '%s\\n' {q} | head -4 | tr '\\n' ' '", q = shell_quote(diff_text)));
    let want = format_diff_head(diff_text);
    // oracle：printf 逐行重发射后 head -4 | tr。
    let (orc, oh, _) = oracle_head;
    assert_eq!(orc, 0);
    assert_eq!(want, oh, "diff head 文本律不等");
    let r = snapshot_cmp_leg(&["a".to_string()], &["a".to_string(), "b".to_string()], 2, &want);
    assert!(!r.pass);
    assert_eq!(r.stderr[0], format!("bcts: selftest 腿红：冻结件与活树标记集漂移（{want}）"));
    // 收口段。
    let (orc_f, of, ef) = bash(&format!("legs=38\nfail_legs=0\n{f}\n", f = final_body()));
    assert_eq!(orc_f, 0);
    let (mo, me, mrc) = final_lines(38, 0);
    assert_eq!(mrc, 0);
    assert_eq!(format!("{}\n", mo[0]), of, "收口绿行不等");
    assert!(me.is_empty());
    assert_eq!(ef, "");
    let (orc_f2, of2, ef2) = bash(&format!("legs=38\nfail_legs=2\n{f}\n", f = final_body()));
    assert_eq!(orc_f2, 1);
    let (mo2, me2, mrc2) = final_lines(38, 2);
    assert_eq!(mrc2, 1);
    assert!(mo2.is_empty());
    assert_eq!(format!("{}\n", me2[0]), ef2, "收口红行不等");
    assert_eq!(of2, "");
    // format_tail2 独立律（leg() 内嵌消费面已在 parity_leg_lines 覆盖）。
    assert_eq!(format_tail2("a\nb\nc\n"), "b c ");
    assert_eq!(format_tail2("a\nb\nc"), "b c");
    let _ = std::fs::remove_dir_all(&d);
}

