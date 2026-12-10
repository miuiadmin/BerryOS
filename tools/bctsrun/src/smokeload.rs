//! bctsrun 十一刀：步④标准流装载段纯函数面镜像（现役单源 =
//! `tools/bcts-run.sh` :745-753——彻底 Rust 化轨道 b 层 #7 刀序末档十一刀）。
//!
//! 纯面拆分原则（九/十刀同款）：smoke.sh 子进程编排（SMOKE_KEEP_LOG=1
//! SMOKE_PHASES=all 九跑全相）不在本刀——装载段的判定面 =「smoke.out 里
//! 哪些行是保留行、每行剥前缀后剩什么、拼成什么 corpus」：行过滤/前缀
//! 剥离/非空计数/按序拼接是**读入 smoke.out 与串口日志后的纯函数**。
//! 进程面归 CLI 收官刀。
//!
//! 行为面逐字镜像：
//! - `sed -n 's/^smoke: 串口日志保留：//p'`：行首前缀命中 → 剥前缀整行
//!   输出（**行内其余部分原样保留，含内嵌空格/路径形**）；非命中行丢弃；
//!   输出换行语义 = sed 自身（**末行无换行则输出同样无换行**——bash 3.2
//!   实测钉板）；
//! - `grep -c .`：**只数非空行**（空串行不数；`\r` 行算非空——`.` 匹配
//!   任一字符；空输入 = 0 且 grep 退 1，`|| true` 收编后 N_LOGS=0）；
//! - while-read corpus 拼接：`IFS= read -r` 逐行读列表文件，`cat >>`
//!   按序拼接，**文件间零分隔符**（cat 原样字节流——上件末行无换行则
//!   下件首行与其粘连）；**尾行无换行的路径被静默丢**（read 退非零，
//!   循环体不执行——bash 3.2 实测：计数含它、corpus 缺它，结构性
//!   分歧面如实镜像）。
//!
//! 钉序发现（真源行为）：SERIAL_LIST 末条无换行 → N_LOGS 计数含该条、
//! corpus 却缺该文件——观测语料缺件与计数不符的静默形态，真源靠步④
//! 对账循环的 MISSING 报告兜底暴露。

/// `sed -n 's/^smoke: 串口日志保留：//p'` 镜像：保留行剥前缀提取。
///
/// 输入 = smoke.out 全文；输出 = 提取行集合（**不含换行**的行内容序）。
/// 末行无换行的保留行照样提取（sed 对末行无换行的处理 = 输出同样无
/// 换行，行内容本身不丢——与 read 的尾行丢弃语义不同源，钉序注记）。
pub fn serial_log_paths(smoke_out: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in smoke_out.split('\n') {
        if let Some(rest) = line.strip_prefix("smoke: 串口日志保留：") {
            out.push(rest.to_string());
        }
    }
    out
}

/// `grep -c .` 镜像：非空行计数（空输入/全空行 = 0）。
pub fn count_nonempty(list_text: &str) -> usize {
    list_text.split('\n').filter(|l| !l.is_empty()).count()
}

/// corpus 拼接镜像：按列表序 `cat >>` 拼接文件内容，文件间零分隔符。
///
/// `logs` = 已读入的串口日志文本序（与路径表一一对应）；返回拼接全文。
/// 上件末行无换行 → 下件首行粘连（cat 字节流原样）。
pub fn concat_corpus(logs: &[String]) -> String {
    let mut corpus = String::new();
    for lg in logs {
        corpus.push_str(lg);
    }
    corpus
}

/// 空集守卫判定面（`[ "${N_LOGS:-0}" -ge 1 ]` 的纯函数核）。
///
/// 走 `count_nonempty(serial_log_paths(...))` 序列化后的计数——真源
/// N_LOGS 数的是 SERIAL_LIST 文件内容（sed 输出），非路径条数本身。
pub fn n_logs(smoke_out: &str) -> usize {
    count_nonempty(&serialize(&serial_log_paths(smoke_out)))
}

/// sed 输出的序列化（行序 + 换行；末行无换行则输出同样无换行）。
///
/// 真源中 sed 直接写文件；镜像侧以字符串承载（parity 对拍消费同一形）。
fn serialize(paths: &[String]) -> String {
    paths.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serial_log_paths_basic_extraction() {
        let smoke = "smoke: boot1 ok\n\
                     smoke: 串口日志保留：/tmp/w/serial-01.log\n\
                     other line\n\
                     smoke: 串口日志保留：/tmp/w/serial-02.log\n";
        assert_eq!(
            serial_log_paths(smoke),
            vec!["/tmp/w/serial-01.log", "/tmp/w/serial-02.log"]
        );
    }

    #[test]
    fn serial_log_paths_no_match_and_empty() {
        assert!(serial_log_paths("").is_empty());
        assert!(serial_log_paths("no markers here\nat all\n").is_empty());
    }

    #[test]
    fn serial_log_paths_prefix_strictness() {
        // 行首锚（sed s/^…）：前缀不在行首不剥不提取。
        let smoke = "  smoke: 串口日志保留：/a\nxsmoke: 串口日志保留：/b\n";
        assert!(serial_log_paths(smoke).is_empty());
        // 前缀命中后行内其余原样保留（内嵌空格/多段路径形）。
        let smoke = "smoke: 串口日志保留：/tmp/w d/serial 03.log\n";
        assert_eq!(
            serial_log_paths(smoke),
            vec!["/tmp/w d/serial 03.log"]
        );
        // 空路径（前缀后零字符）也提取——sed 同形（剥出空行，grep -c .
        // 不数它）。
        let smoke = "smoke: 串口日志保留：\n";
        assert_eq!(serial_log_paths(smoke), vec![""]);
    }

    #[test]
    fn serial_log_paths_last_line_no_newline() {
        // 末行无换行：sed 输出该行（无换行）；read 侧不丢（split 同取）。
        let smoke = "smoke: 串口日志保留：/a\nsmoke: 串口日志保留：/b";
        assert_eq!(serial_log_paths(smoke), vec!["/a", "/b"]);
    }

    #[test]
    fn count_nonempty_law() {
        assert_eq!(count_nonempty(""), 0);
        assert_eq!(count_nonempty("\n\n\n"), 0);
        assert_eq!(count_nonempty("/a\n/b\n"), 2);
        assert_eq!(count_nonempty("/a\n\n/b"), 2);
        // \r 行算非空（grep . 匹配任一字符）；/a\r\n = 单行非空。
        assert_eq!(count_nonempty("\r\n"), 1);
        assert_eq!(count_nonempty("/a\r\n"), 1);
    }

    #[test]
    fn concat_corpus_zero_separator() {
        let logs = vec!["A\nB\n".to_string(), "C\n".to_string()];
        assert_eq!(concat_corpus(&logs), "A\nB\nC\n");
        // 上件末行无换行 → 下件首行粘连（cat 字节流）。
        let logs = vec!["A\nB".to_string(), "C\n".to_string()];
        assert_eq!(concat_corpus(&logs), "A\nBC\n");
        let logs: Vec<String> = vec![];
        assert_eq!(concat_corpus(&logs), "");
    }

    #[test]
    fn n_logs_composition() {
        let smoke = "smoke: 串口日志保留：/a\nsmoke: 串口日志保留：/b\n";
        assert_eq!(n_logs(smoke), 2);
        // 空路径行剥出空行 → grep -c . 不数。
        let smoke = "smoke: 串口日志保留：\nsmoke: 串口日志保留：/b\n";
        assert_eq!(n_logs(smoke), 1);
        assert_eq!(n_logs("nothing\n"), 0);
    }

    #[test]
    fn tail_no_newline_read_dropped_composition() {
        // 钉序形态：末条无换行 → sed 输出无尾换行 → grep -c . 计数含它
        //（末行无换行也是一行）→ read 侧丢该条（corpus 缺件）。计数与
        // corpus 的分歧面 = 真源行为，镜像如实（parity 钉板同咬）。
        let smoke = "smoke: 串口日志保留：/a\nsmoke: 串口日志保留：/b";
        let paths = serial_log_paths(smoke);
        assert_eq!(paths, vec!["/a", "/b"]);
        assert_eq!(count_nonempty(&serialize(&paths)), 2);
        // read 侧只消费到 /a（尾行无换行丢）——corpus 拼接面只含首件内容
        //（lib 测试无文件系统：contents 序直接以内容承载）。
        let logs: Vec<String> = vec!["A\n".to_string()];
        assert_eq!(concat_corpus(&logs), "A\n");
    }
}
