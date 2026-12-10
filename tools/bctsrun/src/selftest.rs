//! bctsrun 十六刀：`--selftest` 驱动面纯函数镜像（现役单源 = `tools/bcts-run.sh`
//! :365-380 变异器 + :386-396 `leg()` 计分器 + :406/:466 META 期望串 + :428-453
//! 两态清单对拍腿 + :547-553 收口——彻底 Rust 化轨道 b 层 #7 刀序末档十六刀）。
//!
//! 纯面拆分原则（九～十五刀同款）：selftest 腿族的**执行**（`eval "$3"` 真跑
//! `parse_frozen`/`t2_run` 子进程、合成现场 `mktemp` 布置）不在本刀——本刀镜像
//! 的是「给定一腿的 (名, 期望 rc, 实得 rc, stderr 尾) → 发什么行、计什么数、
//! 最终怎么收口」的**计分面**，以及两台变异器的文本变换本体：
//! - `t2_mut_drop_case`：awk `hold` 状态机逐字镜像——`[[` 行先冲刷再判
//!   `[[contract.case]]` 起_hold，非 `[[` 行 hold 在则续接否则直放，END 冲刷
//!   （hold 含 drop_id 则丢）。`hold !~ drop_id` 为 awk 正则匹配，本镜像按
//!   子串匹配（现役 id 无正则元字符——`hdi-prepare-neg-slotcap`——语义等价；
//!   元字符 id 属合成面，parity 不构造）。
//! - `t2_mut_rename_op`：`sed s/^name = "OLD"$/name = "NEW"/` 行锚替换。
//! - `leg()`：`legs` 先自增；`rc == 期望` → stdout「腿绿」行，否则 stderr
//!   「腿红：名（期望 rc=E 实得 rc=R）：<tail -2 st.err | tr '\n' ' '>」且
//!   `fail_legs` 自增。tail -2 对末行无换行的 stderr 不补换行（tr 后无尾
//!   空格）——`format_tail2` 按字节保形。
//! - `live_count_leg` / `snapshot_cmp_leg`：两态清单对拍两腿的判定与行文
//!   （计数四门：n ≥ floor ∧ bare=32 ∧ rootfs=56 ∧ rx=3；expects 序列
//!   `cmp -s` 等价 = 逐行全等）。
//! - `final_lines`：`fail_legs > 0` → stderr「FAIL: selftest F/L 腿红」退 1；
//!   否则 stdout「selftest L/L 腿绿（…）」退 0。
//!
//! 让位臂（十四刀 main.rs）不随本刀切换——腿族执行面（合成现场 + 子进程）
//! 归后续片；本刀先把计分面与变异器钉死，parity 以 bash 真跑提取段体对拍。

/// `tail -2 "$WORK/st.err" | tr '\n' ' '` 镜像：末 2 行、换行转空格；末行
/// 无换行则输出亦无尾空格（tail 不补换行——BSD/GNU 同形）。
pub fn format_tail2(stderr: &str) -> String {
    if stderr.is_empty() {
        return String::new();
    }
    let has_nl = stderr.ends_with('\n');
    let all: Vec<&str> = stderr.lines().collect();
    let start = all.len().saturating_sub(2);
    let mut s = all[start..].join("\n");
    if has_nl {
        s.push('\n');
    }
    s.replace('\n', " ")
}

/// 单腿结果（`leg()` 一次调用的行发射面）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegOutcome {
    /// 绿腿 stdout 行（红腿 = 空）。
    pub stdout: Vec<String>,
    /// 红腿 stderr 行（绿腿 = 空）。
    pub stderr: Vec<String>,
    pub pass: bool,
}

/// `leg()` 计分面：`expected` = `$2`、`rc` = `eval` 实得、`stderr` = st.err 全文。
pub fn leg(name: &str, expected: i32, rc: i32, stderr: &str) -> LegOutcome {
    if rc == expected {
        LegOutcome {
            stdout: vec![format!("bcts: selftest 腿绿：{name}")],
            stderr: vec![],
            pass: true,
        }
    } else {
        LegOutcome {
            stdout: vec![],
            stderr: vec![format!(
                "bcts: selftest 腿红：{name}（期望 rc={expected} 实得 rc={rc}）：{}",
                format_tail2(stderr)
            )],
            pass: false,
        }
    }
}

/// `t2_mut_drop_case`：删 `id = "<drop_id>"` 的 `[[contract.case]]` 块（awk
/// hold 状态机逐字镜像；awk 对每记录剥尾换行、ORS 回补——末行无换形的
/// 输出与 awk 同样带尾换行）。
pub fn t2_mut_drop_case(doc: &str, drop_id: &str) -> String {
    let needle = format!("id = \"{drop_id}\"");
    // awk 记录 = \n 分隔（尾换行是分隔符非记录——剥后再切，末记录才是真行）。
    let body = doc.strip_suffix('\n').unwrap_or(doc);
    let mut out = String::new();
    let mut hold = String::new();
    for raw in body.split('\n') {
        // awk 逐记录：行体参与匹配/拼接；每记录发射回补 ORS（换行）。
        let line = raw;
        if line.starts_with("[[") {
            if !hold.is_empty() {
                if !hold.contains(&needle) {
                    out.push_str(&hold);
                }
                hold.clear();
            }
            if line == "[[contract.case]]" {
                hold.push_str(line);
                hold.push('\n');
                continue;
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if !hold.is_empty() {
            hold.push_str(line);
            hold.push('\n');
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    if !hold.is_empty() && !hold.contains(&needle) {
        out.push_str(&hold);
    }
    out
}

/// `t2_mut_rename_op`：`sed "s/^name = \"OLD\"$/name = \"NEW\"/"` 行锚替换
/// （双锚下每行至多一处命中，sed 无 g 旗同形）。
pub fn t2_mut_rename_op(doc: &str, old: &str, new: &str) -> String {
    let from = format!("name = \"{old}\"");
    let to = format!("name = \"{new}\"");
    doc.split('\n')
        .map(|l| if l == from { to.as_str() } else { l })
        .collect::<Vec<_>>()
        .join("\n")
}

/// T1 工件 schema 腿期望串（:406 `printf 'META\t%s\t%s\t%s\t1\t'`——pr 取
/// 文件名、floor/n_markers 取工件自声明；grep -qF 前缀钉板形）。
pub fn t1_meta_expect(pr: &str, floor: &str, n_markers: &str) -> String {
    format!("META\t{pr}\t{floor}\t{n_markers}\t1\t")
}

/// T2 工件 schema 腿期望串（:466 `printf 'META\t%s\t%s\t%s\t%s\t'`——
/// pr / tier2_floor / 合同数 / 用例数）。
pub fn t2_meta_expect(pr: &str, floor: &str, n_contract: &str, n_case: &str) -> String {
    format!("META\t{pr}\t{floor}\t{n_contract}\t{n_case}\t")
}

/// 活树清单合成腿（:428-439）：计数四门 → 行文 + 判定。
pub fn live_count_leg(live_n: usize, bare: usize, rootfs: usize, rx: usize, floor: usize) -> LegOutcome {
    if live_n >= floor && bare == 32 && rootfs == 56 && rx == 3 {
        LegOutcome {
            stdout: vec![format!(
                "bcts: selftest 腿绿：活树清单合成（{live_n} 件 = 裸相 {bare} + rootfs {rootfs} + RX {rx}，≥ 下限 {floor}）"
            )],
            stderr: vec![],
            pass: true,
        }
    } else {
        LegOutcome {
            stdout: vec![],
            stderr: vec![format!(
                "bcts: selftest 腿红：活树计数漂移（bare={bare} rootfs={rootfs} rx={rx}）"
            )],
            pass: false,
        }
    }
}

/// 冻结件 ↔ 活树快照对拍腿（:440-453）：expects 序列逐行全等 = `cmp -s`
/// 同判；红腿的 `diff | head -4 | tr '\n' ' '` 尾段由调用方预算注入（diff
/// 为进程面，文本律 = 首 4 行换行转空格——`format_diff_head` 镜像）。
pub fn snapshot_cmp_leg(frozen: &[String], live: &[String], live_n: usize, diff_head: &str) -> LegOutcome {
    if frozen == live {
        LegOutcome {
            stdout: vec![format!(
                "bcts: selftest 腿绿：冻结件 ↔ markers.sh 单源快照全等（{live_n} 件）"
            )],
            stderr: vec![],
            pass: true,
        }
    } else {
        LegOutcome {
            stdout: vec![],
            stderr: vec![format!(
                "bcts: selftest 腿红：冻结件与活树标记集漂移（{diff_head}）"
            )],
            pass: false,
        }
    }
}

/// `diff a b | head -4 | tr '\n' ' '` 文本律（输入 = diff 全文）：首 4 行、
/// 换行转空格；diff 输出恒带尾换行 → 尾随一空格。
pub fn format_diff_head(diff_text: &str) -> String {
    let head: Vec<&str> = diff_text.lines().take(4).collect();
    if head.is_empty() {
        return String::new();
    }
    head.join("\n").replace('\n', " ") + " "
}

/// 收口（:547-553）：红腿计数 > 0 → stderr FAIL 行退 1；否则 stdout 绿行退 0。
pub fn final_lines(legs: usize, fail_legs: usize) -> (Vec<String>, Vec<String>, i32) {
    if fail_legs > 0 {
        (
            vec![],
            vec![format!("bcts: FAIL: selftest {fail_legs}/{legs} 腿红")],
            1,
        )
    } else {
        (
            vec![format!(
                "bcts: selftest {legs}/{legs} 腿绿（T1 工件 schema 自校验 + 拒面合成 + 两态清单对拍 + T2 对账真跑/咬合 + --image 参数/拒面/版本声称位/manifest 名联动对账；零 QEMU）"
            )],
            vec![],
            0,
        )
    }
}

/// 计分簿（`legs`/`fail_legs` 两计数器 + 行缓冲——`leg()` 调用方状态）。
#[derive(Debug, Default)]
pub struct LegBook {
    pub legs: usize,
    pub fail_legs: usize,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

impl LegBook {
    pub fn push(&mut self, o: LegOutcome) {
        self.legs += 1;
        if !o.pass {
            self.fail_legs += 1;
        }
        self.stdout.extend(o.stdout);
        self.stderr.extend(o.stderr);
    }

    /// 收口（`final_lines` 消费面）。
    pub fn finish(&self) -> (Vec<String>, Vec<String>, i32) {
        final_lines(self.legs, self.fail_legs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tail2_law() {
        // 空输入 = 空串。
        assert_eq!(format_tail2(""), "");
        // 尾换形：末 2 行换行转空格，尾随一空格。
        assert_eq!(format_tail2("e1\ne2\ne3\n"), "e2 e3 ");
        // 末行无换形：tail 不补换行 → 无尾空格。
        assert_eq!(format_tail2("e1\ne2\ne3"), "e2 e3");
        // 单行两形。
        assert_eq!(format_tail2("x\n"), "x ");
        assert_eq!(format_tail2("x"), "x");
        // 不足 2 行全发。
        assert_eq!(format_tail2("a\nb\n"), "a b ");
    }

    #[test]
    fn leg_green_red_lines() {
        let g = leg("顶层未知键硬拒", 2, 2, "whatever stderr");
        assert!(g.pass);
        assert_eq!(g.stdout, vec!["bcts: selftest 腿绿：顶层未知键硬拒"]);
        assert!(g.stderr.is_empty());
        let r = leg("空集守卫（90 件 < tier1_floor 91 拒跑）", 2, 0, "bcts: REJECT: x\nline2\n");
        assert!(!r.pass);
        assert!(r.stdout.is_empty());
        assert_eq!(
            r.stderr,
            vec!["bcts: selftest 腿红：空集守卫（90 件 < tier1_floor 91 拒跑）（期望 rc=2 实得 rc=0）：bcts: REJECT: x line2 "]
        );
        // 空 stderr 红腿：尾段空、冒号后无内容。
        let r = leg("x", 0, 1, "");
        assert_eq!(r.stderr, vec!["bcts: selftest 腿红：x（期望 rc=0 实得 rc=1）："]);
    }

    #[test]
    fn drop_case_middle_first_last_and_absent() {
        let doc = "schema = 1\n[[contract]]\nname = \"A\"\n[[contract.case]]\nid = \"keep-1\"\nclass = \"seq\"\n[[contract.case]]\nid = \"drop-me\"\nclass = \"seq\"\n[[contract.case]]\nid = \"keep-2\"\nclass = \"seq\"\n[[contract.op]]\nname = \"PUT\"\n";
        let want = "schema = 1\n[[contract]]\nname = \"A\"\n[[contract.case]]\nid = \"keep-1\"\nclass = \"seq\"\n[[contract.case]]\nid = \"keep-2\"\nclass = \"seq\"\n[[contract.op]]\nname = \"PUT\"\n";
        assert_eq!(t2_mut_drop_case(doc, "drop-me"), want);
        // 首块被删。
        let doc2 = "[[contract.case]]\nid = \"drop-me\"\n[[contract.case]]\nid = \"keep\"\n";
        assert_eq!(t2_mut_drop_case(doc2, "drop-me"), "[[contract.case]]\nid = \"keep\"\n");
        // 末块被删（END 冲刷路径）。
        let doc3 = "[[contract.case]]\nid = \"keep\"\n[[contract.case]]\nid = \"drop-me\"\n";
        assert_eq!(t2_mut_drop_case(doc3, "drop-me"), "[[contract.case]]\nid = \"keep\"\n");
        // 目标缺席 = 恒等（含非 case 的 [[ 行冲刷路径）。
        assert_eq!(t2_mut_drop_case(doc, "absent"), doc);
        // 末行无换形：awk 对末记录回补 ORS——输出带尾换行（与 awk 同形）。
        assert_eq!(t2_mut_drop_case("a\n[[contract.case]]\nid = \"k\"", "x"), "a\n[[contract.case]]\nid = \"k\"\n");
    }

    #[test]
    fn rename_op_line_anchored() {
        let doc = "name = \"PUT\"\n  name = \"PUT\"\nname = \"PUTX\"\nname = \"PUT\" # c\n";
        assert_eq!(
            t2_mut_rename_op(doc, "PUT", "PUTX"),
            "name = \"PUTX\"\n  name = \"PUT\"\nname = \"PUTX\"\nname = \"PUT\" # c\n"
        );
    }

    #[test]
    fn meta_expect_shapes() {
        assert_eq!(t1_meta_expect("6", "91", "91"), "META\t6\t91\t91\t1\t");
        assert_eq!(t2_meta_expect("1", "31", "2", "31"), "META\t1\t31\t2\t31\t");
    }

    #[test]
    fn live_count_and_snapshot_legs() {
        let g = live_count_leg(91, 32, 56, 3, 91);
        assert!(g.pass);
        assert_eq!(g.stdout[0], "bcts: selftest 腿绿：活树清单合成（91 件 = 裸相 32 + rootfs 56 + RX 3，≥ 下限 91）");
        let r = live_count_leg(90, 31, 56, 3, 91);
        assert!(!r.pass);
        assert_eq!(r.stderr[0], "bcts: selftest 腿红：活树计数漂移（bare=31 rootfs=56 rx=3）");
        let s = snapshot_cmp_leg(&["a".into(), "b".into()], &["a".into(), "b".into()], 2, "");
        assert!(s.pass);
        assert_eq!(s.stdout[0], "bcts: selftest 腿绿：冻结件 ↔ markers.sh 单源快照全等（2 件）");
        let dh = format_diff_head("1a2\n> b\n3d2\n< c\n4x\n5y\n6z\n");
        assert_eq!(dh, "1a2 > b 3d2 < c ");
        let s = snapshot_cmp_leg(&["a".into()], &["a".into(), "b".into()], 2, &dh);
        assert!(!s.pass);
        assert_eq!(s.stderr[0], "bcts: selftest 腿红：冻结件与活树标记集漂移（1a2 > b 3d2 < c ）");
        assert_eq!(format_diff_head(""), "");
    }

    #[test]
    fn final_lines_and_book() {
        assert_eq!(
            final_lines(38, 2),
            (vec![], vec!["bcts: FAIL: selftest 2/38 腿红".to_string()], 1)
        );
        let (o, e, rc) = final_lines(38, 0);
        assert_eq!(rc, 0);
        assert!(e.is_empty());
        assert!(o[0].starts_with("bcts: selftest 38/38 腿绿（T1 工件 schema 自校验"));
        assert!(o[0].ends_with("零 QEMU）"));
        let mut b = LegBook::default();
        b.push(leg("a", 0, 0, ""));
        b.push(leg("b", 2, 2, ""));
        b.push(leg("c", 0, 1, "boom\n"));
        assert_eq!((b.legs, b.fail_legs), (3, 1));
        assert_eq!(b.stdout.len(), 2);
        assert_eq!(b.stderr.len(), 1);
        let (_, e, rc) = b.finish();
        assert_eq!(rc, 1);
        assert_eq!(e, vec!["bcts: FAIL: selftest 1/3 腿红"]);
    }
}
