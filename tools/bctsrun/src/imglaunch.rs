//! bctsrun 二十三刀：镜像腿启动面纯词面镜像（现役单源 = `tools/bcts-run.sh`
//! :674-677 环境探测 + :701-707 启动行 + :694-700 `img_fail` 文案面——
//! 彻底 Rust 化轨道 b 层 #7 刀序末档二十三刀）。
//!
//! 十刀（efiboot）已镜像轮询谓词与 banner 门——本刀补启动面的**纯词面**：
//! 环境探测三拒文案、QEMU 启动 argv 拼装序、holder 寿命、启动回显行、
//! `img_fail` 三段 stderr。QEMU 进程发射 / mkfifo / vars.fd 生成 / 轮询
//! 时钟面**不在本刀**（IO 面——与十刀同款切分纪律）。
//!
//! 行为面逐字镜像：
//! - `env_guard`：真源序 = `command -v "$QEMU_BIN"` 拒 → `[-f "$FW_CODE"]`
//!   拒；两拒文案逐字（含 `${FW_CODE}` 词面与「brew 缺省位；CI 经
//!   AAVMF_CODE 环境变量注入——justfile smoke-image 同源」尾注）。QEMU_BIN
//!   缺席文案里的 `$QEMU_BIN` = 环境变量 `QEMU` 值（缺省 `qemu-system-aarch64`，
//!   `QEMU_BIN=${QEMU:-qemu-system-aarch64}` 词面）——调用方传入解析后的
//!   串，本刀不读 env；
//! - `qemu_argv`：真源 :702-707 反斜杠续行的 argv 展开序——`-machine virt`
//!   → `-cpu cortex-a72` → `-m 128M` → `-nographic` → `-pflash CODE`
//!   → `-pflash VARS` → `-drive if=none,file=IMAGE,format=raw,id=bb`
//!   → `-device qemu-xhci` → `-device usb-storage,drive=bb`
//!   → `-device ramfb`；stdin/stdout 重定向（`< FIFO > LOG 2>&1`）不在
//!   argv 面（调用方以 Command 句柄接线，同 smokeexec `launch_smoke` 形）；
//! - `holder_seconds`：`( sleep $((IMG_DEADLINE * 3)) )` 寿命 = deadline×3
//!   （真源头注「帽 3×DEADLINE 盖全流程」）；
//! - `parse_img_deadline`：`${BCTS_IMG_DEADLINE:-360}` 取值面镜像 + 坏值 loud
//!   拒（真源对非整数 = holder 算术错静默早退 + `[: bad: integer expression
//!   expected]` 每轮 stderr、`&&` 短路永不拒 = **无帽死循环**；镜像不复制
//!   死循环，改 stderr FAIL 退 1——分歧注记见函数文档）；
//! - `launch_line`：真源 :701 回显行（stdout）逐字——含 `${IMAGE_FILE}`
//!   与 `${IMG_DEADLINE}` 两插值；
//! - `img_fail_lines`：`img_fail()` 的 stderr 三段 = `bcts: FAIL: $1` 行 →
//!   `---- 镜像腿串口日志尾部（${IMG_LOG}）----` 分隔行 → `tail -40 "$IMG_LOG"`
//!   （不足 40 全发、空日志零行——八刀 `tail_lines` 同律）。`img_stop`
//!   清理动作不在本刀（进程面）；
//! - `kernel_panic_check`：见行即红助手 `tools/markers.sh` `kernel_panic_check`
//!   的镜像（相名 + 无从判起拒 + 命中文案；判读串两形、命中行数、摘录管道三件
//!   分开成纯函数，便于逐件对拍）。真源镜像腿两处调用的是助手本身（判读串只此
//!   一份），镜像腿进程面 `imgexec::run_image_exec` 在同两处调本函数。
//!
//! 钉序发现：`IMG_DEADLINE` 读 `${BCTS_IMG_DEADLINE:-360}` 缺省 360——
//! 缺省值以常量 `DEFAULT_IMG_DEADLINE` 入册，env 读取归 CLI 臂。
//!
//! 行号注记：文中的 `:NNN` 是 2026-12-03 树里 `tools/bcts-run.sh` 的行号，只是
//! 指路；真源段体的定位锚是内容（`tests/parity_imgexec.rs::oracle_image_leg`
//! 的提取锚），行号漂了以内容为准。

/// `IMG_DEADLINE=${BCTS_IMG_DEADLINE:-360}` 缺省值。
pub const DEFAULT_IMG_DEADLINE: u64 = 360;

/// `BCTS_IMG_DEADLINE` 坏值拒文案（stderr 单行；`bcts: FAIL:` 前缀 = 真源
/// `img_fail`/守卫拒同形）。
pub const IMG_DEADLINE_BAD_LINE: &str = "bcts: FAIL: BCTS_IMG_DEADLINE 须为非负整数（秒）";

/// `${BCTS_IMG_DEADLINE:-360}` 取值面：缺设 / 空串 → 缺省 360（bash `:-` 双
/// 态同义）；否则按 bash `[ N -gt "$IMG_DEADLINE" ]` 的整数接受面解析——
/// 十进制数字串、容许首尾空白与前导 `+`，须落 u64（溢出 = 坏值）。
///
/// 与真源的**有意分歧**：真源对非整数不拒——:687 holder 算术错在 bg 子
/// shell 内静默、holder 立即退 → fifo 失写端；:732 `[ … ]` 每轮对 stderr 报
/// `[: <v>: integer expression expected` 且 rc=2 令 `&& img_fail` 短路，轮询
/// **永无帽**（bash 3.2 / 5 实证同形）。镜像不复制死循环：坏值即 `Err`，由
/// CLI 臂 stderr 单行 + 退 1（loud 早拒，对齐 `env_guard` 拒面）。负数真源
/// 首轮即 `img_fail`，镜像同归坏值早拒（拒因更准：值非法而非「标记未到齐」）。
///
/// 入参取 `OsString`：缺设 → 缺省；非 UTF-8 值 → 坏值拒（bash 按字节透传给
/// `[`，必落 `integer expression expected`）。
pub fn parse_img_deadline(raw: Option<std::ffi::OsString>) -> Result<u64, String> {
    let Some(raw) = raw else { return Ok(DEFAULT_IMG_DEADLINE) };
    let Ok(raw) = raw.into_string() else { return Err(IMG_DEADLINE_BAD_LINE.to_string()) };
    if raw.is_empty() {
        return Ok(DEFAULT_IMG_DEADLINE);
    }
    let t = raw.trim();
    let s = t.strip_prefix('+').unwrap_or(t);
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(IMG_DEADLINE_BAD_LINE.to_string());
    }
    s.parse::<u64>().map_err(|_| IMG_DEADLINE_BAD_LINE.to_string())
}

/// `FW_CODE=${AAVMF_CODE:-…}` 缺省位（justfile smoke-image 同源词表）。
pub const DEFAULT_FW_CODE: &str = "/opt/homebrew/share/qemu/edk2-aarch64-code.fd";

/// `QEMU_BIN=${QEMU:-qemu-system-aarch64}` 缺省值。
pub const DEFAULT_QEMU_BIN: &str = "qemu-system-aarch64";

/// 真源 :682 `vars.fd` 生成失败文案（进程面失败由调用方映射）。
pub const VARS_FD_FAIL_LINE: &str = "bcts: FAIL: vars.fd 生成失败";

/// 真源 :685 `mkfifo` 失败文案。
pub const MKFIFO_FAIL_LINE: &str = "bcts: FAIL: mkfifo 失败";

/// 环境探测（:674-676）：QEMU 在 PATH / 固件在席。拒文案逐字，序 = QEMU → FW。
pub fn env_guard(qemu_in_path: bool, qemu_bin: &str, fw_code: &str, fw_exists: bool) -> Result<(), String> {
    if !qemu_in_path {
        return Err(format!("bcts: FAIL: 找不到 {qemu_bin}"));
    }
    if !fw_exists {
        return Err(format!(
            "bcts: FAIL: AAVMF CODE 固件不存在：{fw_code}（brew 缺省位；CI 经 AAVMF_CODE 环境变量注入——justfile smoke-image 同源）"
        ));
    }
    Ok(())
}

/// QEMU 启动 argv（:702-707 展开序；不含 stdin/stdout 重定向）。
///
/// `vars_fd` = `$WORK/img-vars.fd`（调用方拼好传入——本刀不做路径拼接，
/// 真源词面就是 `"$WORK/img-vars.fd"` 两段拼接，拼法归 CLI 臂与 orchestr
/// 「结果目录路径 bash 词面拼接」同律）。
pub fn qemu_argv(
    qemu_bin: &str,
    fw_code: &str,
    vars_fd: &str,
    image_file: &str,
) -> Vec<String> {
    vec![
        qemu_bin.to_string(),
        "-machine".into(),
        "virt".into(),
        "-cpu".into(),
        "cortex-a72".into(),
        "-m".into(),
        "128M".into(),
        "-nographic".into(),
        "-pflash".into(),
        fw_code.to_string(),
        "-pflash".into(),
        vars_fd.to_string(),
        "-drive".into(),
        format!("if=none,file={image_file},format=raw,id=bb"),
        "-device".into(),
        "qemu-xhci".into(),
        "-device".into(),
        "usb-storage,drive=bb".into(),
        "-device".into(),
        "ramfb".into(),
        "-fw_cfg".into(),
        "name=opt/berry/ktest,string=1".into(),
    ]
}

/// `( sleep $((IMG_DEADLINE * 3)) )` holder 寿命秒。
pub fn holder_seconds(img_deadline: u64) -> u64 {
    img_deadline * 3
}

/// 真源 :701 启动回显行（stdout）。
pub fn launch_line(image_file: &str, img_deadline: u64) -> String {
    format!(
        "bcts: 镜像腿 QEMU 启动（AAVMF + {image_file}——零 -kernel；ktest 测试形态键；boot 相等待帽 {img_deadline}s〔TCG 实测全链 ~115s 起〕）"
    )
}

/// `img_fail()` stderr 三段（:694-700）：FAIL 行 → 分隔行 → `tail -40` 日志。
///
/// `tail -40` 语义 = 八刀 `tail_lines`（不足 40 全发、空日志零行）。
pub fn img_fail_lines(msg: &str, img_log: &str, log_body: &str) -> Vec<String> {
    let mut out = vec![
        format!("bcts: FAIL: {msg}"),
        format!("---- 镜像腿串口日志尾部（{img_log}）----"),
    ];
    out.extend(crate::smokeexec::tail_lines(log_body, 40));
    out
}

/// 轮询段两处 `img_fail` 文案（:714-715 QEMU 提前退出 / :732-733 超时未到齐）。
///
/// 调用方传已算好的 `tail -5 | tr '\n' ' '` 串与 `missing` 列表——本刀只
/// 钉文案形。
pub fn qemu_exited_fail_line(tail5_joined: &str) -> String {
    format!("QEMU 提前退出（固件/引导崩溃？）；日志尾部：{tail5_joined}")
}

pub fn deadline_fail_line(img_deadline: u64, missing: &str) -> String {
    format!("镜像腿标记 {img_deadline}s 未到齐，缺：{missing}")
}

/// 镜像腿两处停机行调用的相名（真源 `kernel_panic_check "<相名>" "$IMG_LOG" img_fail`
/// 的第一个实参——真源词面由 `tests/parity_imgexec.rs` 的形状钉逐字对本常量）。
/// 相名把「环内那处」与「出环后那处」分开报：前者 = 标记还没到齐就见停机行，
/// 后者 = 标记到齐与停机行落在同一圈。
pub const PANIC_LABEL_IN_LOOP: &str = "镜像腿轮询环";
pub const PANIC_LABEL_AFTER_LOOP: &str = "镜像腿到齐后";

/// 内核停机行两形——`tools/markers.sh` `kernel_panic_check` 的判读串。**单源在那
/// 边**（各冒烟脚本的停机行判读只此一份，硬拷贝即 markers.sh 自检红；镜像腿两处
/// 调用的是助手本身），这里是它的 Rust 镜像，改那边须同步这边——对拍电池见
/// `tests/parity_imgexec.rs::kernel_panic_check_matches_real_helper`（oracle =
/// 真助手本体逐字，不是手抄的管道）。两形：内核 panic 处理器自报行（`kernel/src/
/// main.rs` 的 `#[panic_handler]`：空行、`KERNEL PANIC`、`  at file:line:col`、
/// `  message` 逐字节直写串口），或 arch 的异常停机行（`arch/aarch64/src/trap.rs`
/// 寄存器转储之后的末行 `  -> fatal, halt`）。子串匹配（`grep -E` 同义）。
pub const PANIC_LINE_NEEDLES: [&str; 2] = ["KERNEL PANIC", "-> fatal, halt"];

/// `got=$(grep -acE 'KERNEL PANIC|-> fatal, halt' "$log")`：命中的**行数**（同一行
/// 两形都在只计一行；末行无换行结尾照计一行）。
pub fn panic_line_count(log: &str) -> usize {
    log.split('\n').filter(|l| PANIC_LINE_NEEDLES.iter().any(|n| l.contains(n))).count()
}

/// 摘录管道的镜像：`grep -a -A2 -E 'KERNEL PANIC|-> fatal, halt' "$log" | tr -d
/// '\000' | head -3 | tr '\n' ';'` = 自首个命中行起连取三行（命中行 + 后两行，到
/// 日志末尾止），逐行去 NUL、每个行尾换行换成分号——
/// `KERNEL PANIC;  at kernel/src/x.rs:1:2;  message;`。无命中 = 空串。
///
/// 为什么「首个命中行起三行」就是全部语义（`-A2` 的分组、相邻组合并、`--` 分隔行
/// 都到不了前三行）：`head -3` 只取管道前三行；分组分隔行 `--` 只在前一组的上下文
/// 行之后出现，而「命中行之后不足两行就到了下一处命中」时那一处本身就落在上一组
/// 的上下文行里——相邻组合并、不打分隔行。末行无换行时 grep 补一个换行再输出
/// （2026-12-03 实测 BSD grep 2.6.0 与 GNU grep 3.11 同形），所以末行也带分号。
/// `\r` 不是换行、照留。NUL 律同 `tail5_joined`。
pub fn panic_excerpt(log: &str) -> String {
    // 末尾换行之后的那一段不是文件里的行（`x\n` 切出空的末元素）。
    let body = log.strip_suffix('\n').unwrap_or(log);
    let lines: Vec<&str> = body.split('\n').collect();
    let Some(first) = lines.iter().position(|l| PANIC_LINE_NEEDLES.iter().any(|n| l.contains(n))) else {
        return String::new();
    };
    let mut out = String::new();
    for l in lines.iter().skip(first).take(3) {
        out.push_str(&l.replace('\0', ""));
        out.push(';');
    }
    out
}

/// 无从判起拒文案（日志缺席或读失败——不得当零次放行）。
pub fn panic_unreadable_line(label: &str, log: &str) -> String {
    let shown = if log.is_empty() { "未传" } else { log };
    format!("内核停机行无从判起（{label}——串口日志缺席或读失败：{shown}）")
}

/// 命中文案（相名 + 致命行数 + 摘录）。
pub fn panic_hit_line(label: &str, count: usize, excerpt: &str) -> String {
    format!("内核停机（{label}，致命行 {count} 处）：{excerpt}")
}

/// `kernel_panic_check` 整体镜像。`read` = 调用方**此刻**读日志的结果（真源每条
/// grep 各开一次文件——调用方须为本次调用单独读，不复用别处读到的旧快照）：
/// 读不出 → `Some(无从判起)`；零命中 → `None`；命中 → `Some(命中文案)`。返回
/// `Some` 即调用方经 `img_fail` 转交。
///
/// 读失败的判据两侧同归（2026-12-03 定）：真助手自那日起按计数 grep 的退码判
/// （退 ≥2 即数不出来，不看 stdout——GNU grep 对目录操作数照吐一行 0 再退 2，
/// 只看 stdout 会当零次放行），这里以 `read` 的 `Err` 为准。改之前 Linux 上真助手
/// 把「日志路径是目录」当零次放行、与镜像不等，是本镜像的对拍电池抓出来的。
pub fn kernel_panic_check(label: &str, log: &str, read: std::io::Result<String>) -> Option<String> {
    let log_body = match read {
        Ok(t) => t,
        Err(_) => return Some(panic_unreadable_line(label, log)),
    };
    let n = panic_line_count(&log_body);
    if n == 0 {
        None
    } else {
        Some(panic_hit_line(label, n, &panic_excerpt(&log_body)))
    }
}

/// banner 门两拒文案（:741-744）——十刀 `banner_gate` 内部已钉同文案，
/// 此处公开供 CLI 臂 stderr 粘合（避免调用方再抄一份）。
pub fn banner_shape_fail_line(first_banner: &str) -> String {
    let shown = if first_banner.is_empty() {
        "（日志无 BerryOS boot 行）"
    } else {
        first_banner
    };
    format!("boot banner 形态缺（G-ver-2；正则 = smoke-image.sh 同款）：{shown}")
}

pub fn nogit_fail_line(first_banner: &str) -> String {
    format!("boot banner ident 为 nogit——nogit 标识产物不得进发布链/过认证门（版本管理标准 §6）：{first_banner}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_guard_order_and_wording() {
        // 双缺 → QEMU 拒先发（真源序）。
        let e = env_guard(false, DEFAULT_QEMU_BIN, DEFAULT_FW_CODE, false).unwrap_err();
        assert_eq!(e, "bcts: FAIL: 找不到 qemu-system-aarch64");
        // QEMU 在、固件缺 → FW 拒（含词面与尾注）。
        let e = env_guard(true, "q", "/x/y.fd", false).unwrap_err();
        assert_eq!(
            e,
            "bcts: FAIL: AAVMF CODE 固件不存在：/x/y.fd（brew 缺省位；CI 经 AAVMF_CODE 环境变量注入——justfile smoke-image 同源）"
        );
        assert_eq!(env_guard(true, "q", "/x/y.fd", true), Ok(()));
    }

    #[test]
    fn qemu_argv_order_is_literal() {
        let a = qemu_argv("QEMU", "FW", "VARS", "IMG");
        assert_eq!(
            a,
            vec![
                "QEMU", "-machine", "virt", "-cpu", "cortex-a72", "-m", "128M", "-nographic", "-pflash", "FW", "-pflash", "VARS",
                "-drive", "if=none,file=IMG,format=raw,id=bb", "-device", "qemu-xhci", "-device", "usb-storage,drive=bb",
                "-device", "ramfb", "-fw_cfg", "name=opt/berry/ktest,string=1",
            ]
        );
    }

    #[test]
    fn holder_and_deadline_law() {
        assert_eq!(holder_seconds(360), 1080);
        assert_eq!(holder_seconds(0), 0);
        assert_eq!(DEFAULT_IMG_DEADLINE, 360);
    }

    #[test]
    fn parse_img_deadline_accept_ladder() {
        use std::os::unix::ffi::OsStringExt;
        // 缺设 / 空串 = bash `:-` 双态同义 → 缺省。
        assert_eq!(parse_img_deadline(None), Ok(360));
        assert_eq!(parse_img_deadline(Some("".into())), Ok(360));
        // bash `[ -gt ]` 整数接受面：十进制 / 首尾空白 / 前导 + / 零 / u64 上界。
        for (raw, want) in [("360", 360), ("7", 7), (" 7 ", 7), ("+12", 12), ("007", 7), ("0", 0), ("18446744073709551615", u64::MAX)] {
            assert_eq!(parse_img_deadline(Some(raw.into())), Ok(want), "raw={raw:?}");
        }
        // 非 UTF-8 env 值（bash 按字节透传必落 integer expression expected）。
        let bad = std::ffi::OsString::from_vec(vec![b'3', b'6', 0xff]);
        assert_eq!(parse_img_deadline(Some(bad)), Err(IMG_DEADLINE_BAD_LINE.to_string()));
    }

    #[test]
    fn parse_img_deadline_reject_ladder() {
        // 真源坏值族（bash 3.2 / 5 实证 `[: v: integer expression expected`）：
        // 非数字 / 小数 / hex / 科学计数 / 数字尾缀 / 空白串 / 溢出 / 负数 /
        // 孤 + / 内嵌空白 / 全角数字。全部 loud 拒、文案单源常量、不回落缺省
        // （旧形静默 360 = 把真源的无帽死循环善意改写成有帽，非镜像）。
        for bad in ["abc", "1.5", "0x10", "1e3", "360abc", "   ", "+", "-5", "-0", "1 2", "18446744073709551616", "７"] {
            let e = parse_img_deadline(Some(bad.into())).unwrap_err();
            assert_eq!(e, IMG_DEADLINE_BAD_LINE, "bad={bad:?}");
            assert!(e.starts_with("bcts: FAIL: "), "bad={bad:?}");
        }
        // 突变防线：坏值绝不回落缺省值。
        assert_ne!(parse_img_deadline(Some("abc".into())), Ok(DEFAULT_IMG_DEADLINE));
    }

    #[test]
    fn launch_line_wording() {
        assert_eq!(
            launch_line("/w/x.img", 360),
            "bcts: 镜像腿 QEMU 启动（AAVMF + /w/x.img——零 -kernel；ktest 测试形态键；boot 相等待帽 360s〔TCG 实测全链 ~115s 起〕）"
        );
    }

    #[test]
    fn img_fail_lines_tail40_law() {
        let body: String = (1..=50).map(|i| format!("{i}\n")).collect();
        let l = img_fail_lines("boom", "/w/img-serial.log", &body);
        assert_eq!(l.len(), 2 + 40);
        assert_eq!(l[0], "bcts: FAIL: boom");
        assert_eq!(l[1], "---- 镜像腿串口日志尾部（/w/img-serial.log）----");
        assert_eq!(l[2], "11");
        assert_eq!(l[41], "50");
        // 空日志零行 / 不足 40 全发。
        assert_eq!(img_fail_lines("x", "L", ""), vec!["bcts: FAIL: x", "---- 镜像腿串口日志尾部（L）----"]);
        assert_eq!(img_fail_lines("x", "L", "a\nb").len(), 4);
    }

    #[test]
    fn poll_fail_wording() {
        assert_eq!(
            qemu_exited_fail_line("l1 l2 "),
            "QEMU 提前退出（固件/引导崩溃？）；日志尾部：l1 l2 "
        );
        assert_eq!(deadline_fail_line(360, "a b ERE:x"), "镜像腿标记 360s 未到齐，缺：a b ERE:x");
        assert_eq!(
            banner_shape_fail_line(""),
            "boot banner 形态缺（G-ver-2；正则 = smoke-image.sh 同款）：（日志无 BerryOS boot 行）"
        );
        assert_eq!(banner_shape_fail_line("BerryOS boot x"), "boot banner 形态缺（G-ver-2；正则 = smoke-image.sh 同款）：BerryOS boot x");
        assert!(nogit_fail_line("b").starts_with("boot banner ident 为 nogit——nogit 标识产物不得进发布链/过认证门（版本管理标准 §6）：b"));
    }

    /// 停机行助手镜像的三件纯函数（逐件字面钉；与真助手本体的整句对拍见
    /// `tests/parity_imgexec.rs::kernel_panic_check_matches_real_helper`）。
    #[test]
    fn kernel_panic_check_cases() {
        // 干净日志：零命中行、空摘录、None。
        let clean = "BerryOS boot 0.2.0 (x)\nktest done\n";
        assert_eq!(panic_line_count(clean), 0);
        assert_eq!(panic_excerpt(clean), "");
        assert_eq!(kernel_panic_check("电池", "L", Ok(clean.into())), None);
        // 真形（kernel/src/main.rs 的 panic 处理器）：空行、自报头、位置、消息。
        let real = "ktest done\n\nKERNEL PANIC\n  at kernel/src/main.rs:5496:9\n  assertion failed: x\n";
        assert_eq!(panic_line_count(real), 1);
        assert_eq!(panic_excerpt(real), "KERNEL PANIC;  at kernel/src/main.rs:5496:9;  assertion failed: x;");
        assert_eq!(
            kernel_panic_check(PANIC_LABEL_IN_LOOP, "/w/img-serial.log", Ok(real.into())),
            Some("内核停机（镜像腿轮询环，致命行 1 处）：KERNEL PANIC;  at kernel/src/main.rs:5496:9;  assertion failed: x;".into())
        );
        assert_eq!(
            kernel_panic_check(PANIC_LABEL_AFTER_LOOP, "/w/img-serial.log", Ok(real.into())),
            Some("内核停机（镜像腿到齐后，致命行 1 处）：KERNEL PANIC;  at kernel/src/main.rs:5496:9;  assertion failed: x;".into())
        );
        // 异常停机行是寄存器转储之后的末行（arch/aarch64/src/trap.rs）：只带出它自己。
        let halt = "=== EXCEPTION: sync ===\n  ESR=0x2000000\n  -> fatal, halt\n";
        assert_eq!(panic_line_count(halt), 1);
        assert_eq!(panic_excerpt(halt), "  -> fatal, halt;");
        // 只取前三行：命中行后第五行上的第二处命中进不了摘录，但计入致命行数。
        let two = "KERNEL PANIC\n1\n2\n3\n4\n5\n-> fatal, halt\n7\n";
        assert_eq!(panic_line_count(two), 2);
        assert_eq!(panic_excerpt(two), "KERNEL PANIC;1;2;");
        assert_eq!(kernel_panic_check("电池", "L", Ok(two.into())), Some("内核停机（电池，致命行 2 处）：KERNEL PANIC;1;2;".into()));
        // 无从判起与命中文案的词面各钉一条常量形（上面的都是拼出来的真形）。
        assert_eq!(panic_hit_line("相", 3, "a;b;"), "内核停机（相，致命行 3 处）：a;b;");
        // 相邻两处命中：第一处带出的第二行就是第二处命中。
        assert_eq!(panic_excerpt("KERNEL PANIC\n1\n-> fatal, halt\n3\n"), "KERNEL PANIC;1;-> fatal, halt;");
        // 同一行两形都在：计一行。
        assert_eq!(panic_line_count("KERNEL PANIC -> fatal, halt\n"), 1);
        // 命中行是末行（有无换行两种形同归——grep 给无换行的末行补一个）。
        assert_eq!(panic_excerpt("a\nKERNEL PANIC"), "KERNEL PANIC;");
        assert_eq!(panic_excerpt("a\nKERNEL PANIC\n"), "KERNEL PANIC;");
        // 末尾换行之后不是文件里的行：不得多出一个空行的分号。
        assert_eq!(panic_excerpt("a\n  -> fatal, halt\n"), "  -> fatal, halt;");
        // 命中后只有一行。
        assert_eq!(panic_excerpt("a\nKERNEL PANIC\n  at x:1:2"), "KERNEL PANIC;  at x:1:2;");
        // 中间的空行照留成一个分号位。
        assert_eq!(panic_excerpt("KERNEL PANIC\n\nloc\n"), "KERNEL PANIC;;loc;");
        // NUL 律（tr -d '\000'，命令替换再丢一次）：摘录里不留 NUL。
        assert_eq!(panic_excerpt("a\0bKERNEL PANIC\0\n\0at\0\nmsg\n"), "abKERNEL PANIC;at;msg;");
        // \r 不是换行、照留。
        assert_eq!(panic_excerpt("x\r\nKERNEL PANIC\r\n at\r\n"), "KERNEL PANIC\r; at\r;");
        // 子串匹配（`grep -E` 同义）：行中命中也算，前后紧贴别的字符也算。
        assert_eq!(panic_line_count("qqKERNEL PANIC rr\nxKERNEL PANICX\n"), 2);
        assert_eq!(panic_excerpt("qqKERNEL PANIC rr\n  at a.rs:1:1\n  m\n"), "qqKERNEL PANIC rr;  at a.rs:1:1;  m;");
        // 形近串（判读串本身断开的不算）：双空格、小写、逗号后无空格、少箭头。
        assert_eq!(panic_line_count("KERNEL  PANIC\nkernel panic\n-> fatal,hal\n->  fatal, halt\nfatal, halt\n"), 0);
        // 日志读不出：无从判起（不得当零次放行）；路径空时词面「未传」。
        assert_eq!(
            kernel_panic_check("电池", "/w/img-serial.log", Err(std::io::Error::new(std::io::ErrorKind::Other, "boom"))),
            Some("内核停机行无从判起（电池——串口日志缺席或读失败：/w/img-serial.log）".into())
        );
        assert_eq!(
            kernel_panic_check("电池", "", Err(std::io::Error::new(std::io::ErrorKind::Other, "boom"))),
            Some("内核停机行无从判起（电池——串口日志缺席或读失败：未传）".into())
        );
    }
}
