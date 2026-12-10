//! bctsrun 十二刀：步⑤结果包 copy 段纯函数面镜像（现役单源 =
//! `tools/bcts-run.sh` :779-791——彻底 Rust 化轨道 b 层 #7 刀序末档十二刀）。
//!
//! 纯面拆分原则（九～十一刀同款）：`cp`/`mkdir` 的 IO 面不在本刀——copy 段
//! 的判定面 =「SERIAL_LIST（或镜像腿 IMG_LOG）→ 逐条 (源路径, boot-NN.log
//! 目标名) 拷贝计划」：read 行语义、`i` 计数律、`printf '%02d'` 命名律。
//! 落盘面归 CLI 收官刀。
//!
//! 行为面逐字镜像：
//! - 标准流 while IFS= read -r 逐行：**i 先自增再 cp**（1 起序）；
//! - **read 尾行丢弃**（列表末行无换行 → read 退非零循环体不执行——十一刀
//!   corpus 拼接同款分歧面：N_LOGS 计数含它、拷贝计划缺它）；
//! - **空行照编号**（read 对空行退 0 → i 照增、`cp ""` ENOENT 报 stderr 后
//!   循环继续——计划如实含 (空源, boot-NN.log)，落盘失败面归 IO 侧；与
//!   `grep -c .` 只数非空行的计数律结构性不同源，结果包「共 $i 份」用的
//!   是本计数——钉序分歧面）；
//! - `\r` 保留（read -r 只剥尾 `\n`——CRLF 行的 `\r` 进源路径原样）；
//! - `printf '%02d'` = 最小宽度 2：1..9 补零、≥10 自然十进制不截断；
//! - 镜像腿：`i=1` + 单笔 `cp "$IMG_LOG" boot-01.log`（单 boot 恒一件）。
//!
//! 附带 `cleanup_paths`：步⑤尾段 rm 原件循环（:847）同一 read 语义的
//! 纯函数面（哪些路径会被 rm -f——尾行丢弃/空行照列同律）。

/// `printf '%02d'` 镜像：最小宽度 2，≥10 自然十进制（不截断）。
pub fn boot_name(i: usize) -> String {
    format!("boot-{i:02}.log")
}

/// 单笔拷贝计划（源路径 → 结果包 logs/ 下目标名）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyPlan {
    pub src: String,
    pub dest: String,
}

/// `IFS= read -r` 行语义镜像：**末段恒弃**——尾换形 split 尾空段 = EOF
/// 占位；末行无换行形 read 退非零循环体不执行（十一刀 corpus 拼接同款
/// 分歧面：计数面含它、read 消费面缺它）。空行/`\r` 行照收。
fn read_lines(text: &str) -> Vec<String> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut v: Vec<String> = text.split('\n').map(|s| s.to_string()).collect();
    v.pop(); // 末段恒弃（EOF 占位或 read 非零尾行）
    v
}

/// 标准流拷贝计划：SERIAL_LIST 全文（sed 输出形）→ 逐行 (src, boot-NN.log)。
///
/// 空行照编号（src = 空——cp ENOENT 面）；尾行无换行静默弃。
pub fn copy_plan_standard(serial_list: &str) -> Vec<CopyPlan> {
    read_lines(serial_list)
        .into_iter()
        .enumerate()
        .map(|(n, src)| CopyPlan { src, dest: boot_name(n + 1) })
        .collect()
}

/// 镜像腿拷贝计划：单 boot 恒 `boot-01.log`（i=1 单笔 cp）。
pub fn copy_plan_image(img_log: &str) -> Vec<CopyPlan> {
    vec![CopyPlan { src: img_log.to_string(), dest: boot_name(1) }]
}

/// 步⑤尾段 rm 原件循环的路径面（:847 `while IFS= read -r lg; do rm -f …`）。
///
/// 同一 read 语义：尾行无换行弃、空行照列（`rm -f ""` 静默无害）。
pub fn cleanup_paths(serial_list: &str) -> Vec<String> {
    read_lines(serial_list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boot_name_padding_law() {
        assert_eq!(boot_name(1), "boot-01.log");
        assert_eq!(boot_name(9), "boot-09.log");
        assert_eq!(boot_name(10), "boot-10.log");
        assert_eq!(boot_name(99), "boot-99.log");
        // 最小宽度非截断——≥100 自然十进制（与 markers.rs serial_logs 行同律）。
        assert_eq!(boot_name(100), "boot-100.log");
        assert_eq!(boot_name(1234), "boot-1234.log");
    }

    #[test]
    fn standard_plan_three_logs() {
        let p = copy_plan_standard("/w/s1.log\n/w/s2.log\n/w/s3.log\n");
        assert_eq!(
            p,
            vec![
                CopyPlan { src: "/w/s1.log".into(), dest: "boot-01.log".into() },
                CopyPlan { src: "/w/s2.log".into(), dest: "boot-02.log".into() },
                CopyPlan { src: "/w/s3.log".into(), dest: "boot-03.log".into() },
            ]
        );
    }

    #[test]
    fn tail_no_newline_dropped() {
        // read 退非零 → 循环体不执行：末条不进计划（计数面分歧钉板——
        // grep -c . 的 N_LOGS 含它）。
        let p = copy_plan_standard("/w/s1.log\n/w/s2.log");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].dest, "boot-01.log");
    }

    #[test]
    fn empty_line_numbered_but_empty_src() {
        // 空行 read 退 0 → i 照增：编号占位、源空（cp ENOENT 面）；
        // i = 3 ≠ grep -c . 的 2 ——「共 $i 份」计数律分歧面。
        let p = copy_plan_standard("/w/s1.log\n\n/w/s3.log\n");
        assert_eq!(p.len(), 3);
        assert_eq!(p[1].src, "");
        assert_eq!(p[1].dest, "boot-02.log");
        assert_eq!(p[2].dest, "boot-03.log");
    }

    #[test]
    fn cr_line_kept_verbatim() {
        let p = copy_plan_standard("/w/s1.log\r\n");
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].src, "/w/s1.log\r", "read -r 只剥尾换行，\\r 原样进源路径");
    }

    #[test]
    fn image_leg_single_boot() {
        let p = copy_plan_image("/w/img-serial.log");
        assert_eq!(p, vec![CopyPlan { src: "/w/img-serial.log".into(), dest: "boot-01.log".into() }]);
    }

    #[test]
    fn empty_list_zero_plans() {
        assert!(copy_plan_standard("").is_empty());
        assert!(cleanup_paths("").is_empty());
    }

    #[test]
    fn cleanup_same_read_semantics() {
        let v = cleanup_paths("a\n\nb\nc");
        assert_eq!(v, vec!["a".to_string(), String::new(), "b".to_string()]);
    }
}
