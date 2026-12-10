//! bctsrun 十三刀：Tier 2 分流回显面镜像（现役单源 = `tools/bcts-run.sh`
//! :294-318 t2_load/t2_dry/t2_run——彻底 Rust 化轨道 b 层 #7 刀序末档
//! 十三刀）。
//!
//! 纯面拆分原则（七刀同款）：reconcile_t2 子进程调用与退出码传递不在
//! 本刀（进程面归 CLI 收官刀）；本刀镜像 = **回显文本生成**：
//! - `t2_load`：parse_t2_frozen → TSV 行序列（文件写盘面归 CLI；此处
//!   以 `Vec<String>` 承载——t2_check TSV 发射已由二刀镜像，本函数纯
//!   组合）；
//! - `t2_dry_echo`：`--dry` 回显逐行（模式行 + META 行 + CONTRACT/OP/
//!   CASE/SEM 逐行 + dry 完行）；
//! - `t2_run_head`：t2_run 头两行（模式行 + META 行——reconcile 输出
//!   与 verdict 行归进程面）；
//! - `t2_pass_line`：reconcile 退 0 时的 verdict PASS 行。
//!
//! AWK printf 对齐律（onetrue awk 20200816 实测钉板）：
//! - `%-4s`/`%-12s`/`%-24s`/`%-3s`/`%-7s`/`%-18s`：左对齐定宽，短补
//!   空格、超宽原样（不截断）；**宽度按字节计**（多字节 UTF-8 每字符
//!   >1 字节——现役语料宽度域〔OP name/CASE id/kind/class/SEM clause〕
//!   全 ASCII，字节宽=字符宽；非 ASCII 域〔SEM value/note〕无宽度格式
//!   化，语义等价面注记）；
//! - `opn(n)`：`n<16` 十进制、`≥16` 十六进制 `0x%02x`（`%-4s` 消费——
//!   `0x10` 恰 4 字符零填充；十进制单字符补空格到 ≥4）；
//! - SEM 行 `$3" "`：clause 尾并一空格后参与 `%-18s`（拼串后定宽）；
//! - `$6==""` 三目：SEM cases 空串 → `（空）` 字面量。
//!
//! t2_load 拒面（`t2_load "$1" || return 2`）：拒 = 退 2（文案 =
//! t2_check TSV 发射前的 REJECT 行，stderr 由进程面打印；本函数返回
//! `Err(())` 退码面镜像）。

use crate::t2::check_t2;

/// `t2_load`：TSV 行序列装载（拒 = Err(())，退码 2 由 CLI 臂映射）。
///
/// 真 t2_load 写 `$WORK/entries-t2.tsv` 再被 awk 消费；镜像侧以
/// `Vec<String>` 承载同一行序列（行序 = t2_check 发射序：META 恰一
/// + CONTRACT/OP/CASE/SEM 逐行）。
pub fn t2_load(tsv_path: &str) -> Result<Vec<String>, ()> {
    let text = std::fs::read_to_string(tsv_path).map_err(|_| ())?;
    let doc = crate::t2::parse_frozen_toml_t2(&text).map_err(|_| ())?;
    check_t2(&doc, tsv_path).map_err(|_| ())
}

/// `opn(n)` 镜像：`<16` 十进制 / `≥16` `0x%02x`（`%-4s` 消费面）。
fn opn(n: i64) -> String {
    if n < 16 {
        format!("{n}")
    } else {
        format!("0x{n:02x}")
    }
}

/// `%-<w>s` 镜像：左对齐定宽（短补空格、超宽原样不截断；字节宽）。
fn pad(s: &str, w: usize) -> String {
    let len = s.len(); // 字节宽（onetrue awk 实测）
    if len >= w {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(w - len))
    }
}

/// t2_dry 回显行序列（模式行 + META 行 + 逐行 + dry 完行）。
///
/// `list` = t2_load 出的 TSV 行序；`frozen_file` = 模式行清单路径段。
pub fn t2_dry_echo(entries: &[String], frozen_file: &str) -> Vec<String> {
    let mut out = vec![format!("bcts: 模式 = frozen(t2)；清单 = {frozen_file}")];
    for line in entries {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "META" => out.push(format!(
                "bcts: 合同 {} 例 / 用例行 {}（≥ tier2_floor {}）；platform_revision = {}；frozen_at = {}",
                f[3], f[4], f[2], f[1], f[5]
            )),
            "CONTRACT" => out.push(format!(
                "bcts: [{}] {}（{}，{}）ver_min={} suite={}",
                f[1], f[2], f[3], f[4], f[5], f[6]
            )),
            "OP" => out.push(format!(
                "bcts:   op {} {} {}",
                pad(&opn(f[2].parse::<i64>().unwrap_or(0)), 4),
                pad(f[3], 12),
                f[4]
            )),
            "CASE" => {
                out.push(format!(
                    "bcts:   case {} op={} {} {} [{}]",
                    pad(f[2], 24),
                    pad(&opn(f[3].parse::<i64>().unwrap_or(0)), 4),
                    pad(f[4], 3),
                    pad(f[5], 7),
                    f[6]
                ));
                out.push(format!("            in : {}", f[7]));
                out.push(format!("            exp: {}", f[8]));
            }
            "SEM" => {
                out.push(format!(
                    "bcts:   sem {} [{}/{}] → {}",
                    pad(&format!("{} ", f[2]), 18),
                    f[3],
                    f[4],
                    if f[5].is_empty() { "（空）" } else { f[5] }
                ));
                out.push(format!("            {} = {}", f[2], f[6]));
            }
            _ => {}
        }
    }
    out.push("bcts: dry 完（Tier 2 v0 = 静态对账 + 动态回放随槽位开放；去 --dry 跑对账）".to_string());
    out
}

/// t2_run 头两行（模式行 + META 行——reconcile/verdict 归进程面）。
pub fn t2_run_head(entries: &[String], frozen_file: &str, repo: &str) -> Vec<String> {
    let _ = repo;
    let mut out = vec![format!("bcts: 模式 = frozen(t2)；清单 = {frozen_file}")];
    for line in entries {
        let f: Vec<&str> = line.split('\t').collect();
        if f[0] == "META" {
            out.push(format!(
                "bcts: 合同 {} 例 / 用例行 {}（≥ tier2_floor {}）；platform_revision = {}；frozen_at = {}；abi_snapshot = {}（{}）",
                f[3], f[4], f[2], f[1], f[5], f[6], f[7]
            ));
            break;
        }
    }
    out
}

/// t2_run verdict PASS 行（reconcile 退 0 时打印）。
pub fn t2_pass_line() -> String {
    "bcts: verdict = PASS（T2 v0 = 静态对账；动态 wire 回放随槽位开放——Q8 四件套全绿才开）".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const META: &str = "META\t1\t31\t2\t31\ta2f9ff888fa365d8c5c62673d080fb15501a7d35\ttools/abi.toml\tsha256:d47c0177b1f4667b68780c2b462f7066fa3f5a0c157da436be358c409246b5c8";
    const CONTRACT: &str = "CONTRACT\tsvc-fs\t文件系统服务（fsmgr 位）\tberry-fsproto\tuser/berry-fsproto/src/lib.rs\t1\tbcts-l1-fsproto-v1\troundtrip-all-10-ops,illegal-op-reject,cap-enforcement,blk-absent-degrade,power-atomicity-level\tbsh,berry-fsclient,appd(v2),launcher";
    const OP10: &str = "OP\tsvc-fs\t10\tSTATFS\treq 恰 1B → rep [st=0][total u32][spc u32][cluster_count u32][free_clusters u32][sector_sz u32] 恰 21B";
    const OP16: &str = "OP\tsvc-fs\t16\tLONGOPNAME\twire";
    const CASE: &str = "CASE\tsvc-fs\tfs-put-pos\t1\tpos\tseq\troundtrip-all-10-ops\t合法路径（段 ≤NAME_MAX=48）+ off u32 + 片 ≤CHUNK=192\trep 1B st=ST_OK";
    const SEM_EMPTY: &str = "SEM\tsvc-fs\trpc_model\t串行模型\tfrozen\t\tstrict-serial\tnote";

    #[test]
    fn opn_law() {
        assert_eq!(opn(0), "0");
        assert_eq!(opn(9), "9");
        assert_eq!(opn(10), "10");
        assert_eq!(opn(15), "15");
        assert_eq!(opn(16), "0x10");
        assert_eq!(opn(22), "0x16");
        assert_eq!(opn(255), "0xff");
    }

    #[test]
    fn pad_law() {
        assert_eq!(pad("PUT", 4), "PUT ");
        assert_eq!(pad("TRUNC", 12), "TRUNC       ");
        assert_eq!(pad("over-width-string", 4), "over-width-string"); // 超宽原样
        assert_eq!(pad("", 3), "   ");
        // 字节宽：多字节 UTF-8（onetrue awk 实测——6 字节 ≥ 4 零填充）。
        assert_eq!(pad("中文", 4), "中文");
        assert_eq!(pad("中", 4), "中 "); // 3 字节 < 4 → 补 1 空格（字节宽）
    }

    #[test]
    fn dry_meta_and_contract_lines() {
        let entries = vec![META.to_string(), CONTRACT.to_string()];
        let out = t2_dry_echo(&entries, "/x/bcts-t2@1.toml");
        assert_eq!(out[0], "bcts: 模式 = frozen(t2)；清单 = /x/bcts-t2@1.toml");
        assert_eq!(
            out[1],
            "bcts: 合同 2 例 / 用例行 31（≥ tier2_floor 31）；platform_revision = 1；frozen_at = a2f9ff888fa365d8c5c62673d080fb15501a7d35"
        );
        assert_eq!(
            out[2],
            "bcts: [svc-fs] 文件系统服务（fsmgr 位）（berry-fsproto，user/berry-fsproto/src/lib.rs）ver_min=1 suite=bcts-l1-fsproto-v1"
        );
        assert_eq!(*out.last().unwrap(), "bcts: dry 完（Tier 2 v0 = 静态对账 + 动态回放随槽位开放；去 --dry 跑对账）");
    }

    #[test]
    fn dry_op_alignment() {
        let entries = vec![META.to_string(), OP10.to_string(), OP16.to_string()];
        let out = t2_dry_echo(&entries, "/x");
        // %-4s：十进制 10 → "10  "；0x10 恰 4 字符零填充。%-12s：STATFS 6 → 补 6 空格。
        assert_eq!(out[2], format!("bcts:   op 10   STATFS       {}", "req 恰 1B → rep [st=0][total u32][spc u32][cluster_count u32][free_clusters u32][sector_sz u32] 恰 21B"));
        assert_eq!(out[3], "bcts:   op 0x10 LONGOPNAME   wire");
    }

    #[test]
    fn dry_case_alignment() {
        let entries = vec![META.to_string(), CASE.to_string()];
        let out = t2_dry_echo(&entries, "/x");
        assert_eq!(
            out[2],
            "bcts:   case fs-put-pos               op=1    pos seq     [roundtrip-all-10-ops]"
        );
        assert_eq!(out[3], "            in : 合法路径（段 ≤NAME_MAX=48）+ off u32 + 片 ≤CHUNK=192");
        assert_eq!(out[4], "            exp: rep 1B st=ST_OK");
    }

    #[test]
    fn dry_sem_empty_cases() {
        let entries = vec![META.to_string(), SEM_EMPTY.to_string()];
        let out = t2_dry_echo(&entries, "/x");
        // clause+space 拼串后 %-18s；cases 空 → （空）；note 行 clause 无填充。
        assert_eq!(
            out[2],
            "bcts:   sem rpc_model          [串行模型/frozen] → （空）"
        );
        assert_eq!(out[3], "            rpc_model = strict-serial");
    }

    #[test]
    fn run_head_meta_with_abi() {
        let entries = vec![META.to_string()];
        let out = t2_run_head(&entries, "/x/bcts-t2@1.toml", "/repo");
        assert_eq!(out.len(), 2);
        assert_eq!(
            out[1],
            "bcts: 合同 2 例 / 用例行 31（≥ tier2_floor 31）；platform_revision = 1；frozen_at = a2f9ff888fa365d8c5c62673d080fb15501a7d35；abi_snapshot = tools/abi.toml（sha256:d47c0177b1f4667b68780c2b462f7066fa3f5a0c157da436be358c409246b5c8）"
        );
    }

    #[test]
    fn pass_line_literal() {
        assert_eq!(t2_pass_line(), "bcts: verdict = PASS（T2 v0 = 静态对账；动态 wire 回放随槽位开放——Q8 四件套全绿才开）");
    }

    #[test]
    fn t2_load_reject_and_read() {
        // 坏件拒（parse/检查任一拒 → Err）。
        let tmp = std::env::temp_dir().join(format!("bctsrun-t2echo-{}-bad", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let p = tmp.join("bcts-t2@1.toml");
        std::fs::write(&p, "schema = 1\n").unwrap();
        assert!(t2_load(p.to_str().unwrap()).is_err());
        // 真件装载 = t2_check 同 TSV（首行 META）。
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let real = format!("{root}/tools/bcts/frozen/bcts-t2@1.toml");
        let entries = t2_load(&real).unwrap();
        assert!(entries[0].starts_with("META\t1\t31\t2\t31\t"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn real_file_dry_tail() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let real = format!("{root}/tools/bcts/frozen/bcts-t2@1.toml");
        let entries = t2_load(&real).unwrap();
        let out = t2_dry_echo(&entries, &real);
        // 行数律：模式 1 + META 1 + CONTRACT 2 + OP 21 + CASE 31×3 + SEM 15×2 + dry 完 1。
        let n_contract = entries.iter().filter(|l| l.starts_with("CONTRACT\t")).count();
        let n_op = entries.iter().filter(|l| l.starts_with("OP\t")).count();
        let n_case = entries.iter().filter(|l| l.starts_with("CASE\t")).count();
        let n_sem = entries.iter().filter(|l| l.starts_with("SEM\t")).count();
        assert_eq!((n_contract, n_op, n_case, n_sem), (2, 14, 31, 15));
        assert_eq!(out.len(), 1 + 1 + n_contract + n_op + 3 * n_case + 2 * n_sem + 1);
        // 真件 OP 号全 <16（svc-fs 10 op + drv-display 4 op）——dec 形；
        // hex 支（≥16）由 parity 合成语料腿覆盖（awk 边界 15/16 实拍）。
        assert!(out.iter().any(|l| l.starts_with("bcts:   op 10   STATFS")));
    }
}
