//! bsh 的纯函数面：不碰系统调用、不碰句柄，宿主上就能测的那一半。
//!
//! 壳本体（`main.rs`）跑在 musl 客机上（std 加 berry-libc 垫层），宿主上起不了
//! 测试。分词、补全、作业表这些纯面早已各归 `berry-lex`、`berry-complete`、
//! `berry-jobs`；还留在壳里的纯判定逐刀挪到这里——原文照搬，壳经 `bsh::` 取用，
//! 每挪一刀先给挪来的函数补上断言。本 crate 禁 `unsafe`：要 unsafe 的面不挪。

#![forbid(unsafe_code)]

use berry_fsproto::{NAME_MAX, PATH_DEPTH_MAX, PATH_MAX};
use berry_lex::{Item, Op};

/// 行编辑器（C-4）：按键状态机与回显字节拼装——不碰系统调用、不持 stdout、
/// 不持句柄，候选源经 [`editor::TabSource`] 注入。原是壳的私有模块，第六刀
/// 整模块原文照搬归 lib，宿主上立测试。
pub mod condition;
pub mod editor;
pub mod boot_events;
pub mod version;
pub mod x86programs;
pub mod x86archive;
pub mod x86ramfs;
pub mod x86env;
pub mod x86date;
pub mod x86blk;
pub mod x86fat16;

/// Item 组两端空白段剥离（`part.trim()` 的 Item 等价——Sep 集同冻结
/// `char::is_whitespace`，零漂；引号内空白是 Word 字面非 Sep 不受动）。
pub fn trim_sep(items: &[Item]) -> &[Item] {
    let mut a = 0usize;
    let mut b = items.len();
    while a < b && matches!(items[a], Item::Sep(_)) {
        a += 1;
    }
    while b > a && matches!(items[b - 1], Item::Sep(_)) {
        b -= 1;
    }
    &items[a..b]
}

/// shell 路径合法面（usage 预检）：绝对形（前导 `/`——`/` 单独为根）或相对形
/// （自 cwd 解析），段字符集白名单 `[A-Za-z0-9._-]` + 帽 NAME_MAX/段、
/// PATH_DEPTH_MAX 段数、PATH_MAX 总长；中段空段与尾斜杠照拒（`//` 开头
/// = 剥一枚前导斜杠后的首段为空，同拒）。与 libc（berry-fsclient
/// `resolve_path`）/ fsproto `path_valid` 双侧同步纪律第三镜：bsh 侧镜像
/// 只为保「坏路径 usage 2 vs 服务错误 1」的旧区分零漂移（EINVAL 双义——
/// 客户端坏路径 vs 服务 ST_BAD——在显示层解歧）。两侧口径不是包含关系，
/// 过本面的形仍可能在 libc 被拒、显示层归「bad path」族码 1（与预检拒形
/// 同文案，码差 2 对 1 仍在）：其一总长帽——本面计段字节和 ≤PATH_MAX，
/// libc 计含分隔符的 wire 长且相对形并入 cwd；其二段数帽——本面把 `.`/`..`
/// 计入且不计 cwd，libc 跳过点段但 cwd 段计入。libc 侧的拒因分类只看用户
/// 路径自身：段超 NAME_MAX 或含分隔符总长超帽落 ENAMETOOLONG，其余（含
/// 并入 cwd 才超帽的形）落 EINVAL——两者在 bsh 显示层同归「bad path」码 1。
pub fn valid_path(s: &str) -> bool {
    if s == "/" {
        return true; // 根：libc 侧的空 wire
    }
    let body = match s.strip_prefix('/') {
        Some(b) => b,
        None => s,
    };
    if body.is_empty() {
        return false; // 空路径
    }
    let mut segs = 0usize;
    let mut total = 0usize;
    for seg in body.split('/') {
        segs += 1;
        if segs > PATH_DEPTH_MAX {
            return false;
        }
        if seg.is_empty()
            || seg.len() > NAME_MAX
            || !seg
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        {
            return false;
        }
        total += seg.len();
    }
    total <= PATH_MAX
}

/// `A > f` / `A >> f` 切分（v2.5 引号刀起裸 `>` 文本计数三态退役——重定向
/// 族 Op 恰一＋目标恰一词规则接替，三态/混现/不相邻同观测）：组内
/// Op(Redirect)/Op(Append) **恰一个**（≥2 如 `>>>`、`>`/`>>` 混现、
/// `a > b > c` 不相邻 → None = usage 面——引号内 `>` 是数据不计数）；
/// op 后 [`berry_lex::fields`] **恰一词**为目标（零词/多词 → None——旧
/// `a > b c` valid_path 拒同观测；`> "a b.txt"` 引号保单词后过
/// [`valid_path`] 照拒 = 三镜墙如实）。返回 (cmd 侧 Item 组, 目标, append)。
pub fn redirect_of<'a>(
    items: &'a [Item],
    v: &berry_lex::Vars,
) -> Option<(&'a [Item], String, bool)> {
    let mut hit: Option<(usize, bool)> = None; // (idx, append)
    for (i, it) in items.iter().enumerate() {
        match it {
            Item::Op(Op::Redirect) => {
                if hit.is_some() {
                    return None;
                }
                hit = Some((i, false));
            }
            Item::Op(Op::Append) => {
                if hit.is_some() {
                    return None;
                }
                hit = Some((i, true));
            }
            _ => {}
        }
    }
    let (idx, append) = hit?;
    let target_fields = berry_lex::fields(&items[idx + 1..], v);
    if target_fields.len() != 1 {
        return None;
    }
    let file = target_fields.into_iter().next().unwrap();
    if !valid_path(&file) {
        return None;
    }
    Some((&items[..idx], file, append))
}

/// 后台作业环境里的 stdout 端 EOF 静默标记（F219）：键名与 berry-libc 的
/// `STDOUT_EOF_MUTE_KEY` 同文（libc 取值恰为 `1` 即不发零长 EOF）。只进后台
/// 作业的环境——[`bg_env_set`]；键是 bsh 与 libc 之间的保留名，变量表里同名
/// 的项不进任何子件的环境（[`build_export_set`]）；bsh 自身的变量播种
/// （`env_seed`）跳过它，后台子壳的 `env` 不列显、也不再往下传。
pub const BG_EOF_MUTE_ENV: &[u8] = b"BERRY_NO_STDOUT_EOF=1";
/// 标记的键名（不含 `=` 与取值）。
pub const BG_EOF_MUTE_NAME: &str = "BERRY_NO_STDOUT_EOF";

/// 变量表查询（后写覆盖：`rev` 找最新——线性表 + 覆盖写，shell 变量量级）。
pub fn get_var<'a>(vars: &'a [(String, String)], name: &str) -> Option<&'a str> {
    vars.iter().rev().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

/// 变量名白名单整串校验（export 面刀 B1）：`[A-Za-z_][A-Za-z0-9_]*` 全串
/// 匹配——`export K` 幂等确认形的入参闸（与 berry-lex `assignment_of` 的名
/// 扫描段同口径；赋值形检测本体自全栈遗漏清偿刀起迁 berry-lex）。
pub fn is_var_name(s: &str) -> bool {
    let b = s.as_bytes();
    !b.is_empty() && (b[0].is_ascii_alphabetic() || b[0] == b'_')
        && b[1..].iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// 全导出集装配（export 面刀 B2，spawn 产点共用）：rev-unique 同名最新
/// 胜出（get_var rev 找最新语义同源）、序按最后赋值先后。产物 = 预拼
/// `KEY=VALUE` 字节串（String 无内嵌 NUL 面——env_blob 内嵌 NUL 断言按
/// 构造不触）。全导出语义：vars 单表即导出集、无局部/导出二分——env
/// 内建显示面（render_cmd 全表含覆盖史）与本函数（子件实收面 = 去重
/// 导出集）分属显示与装配两语义（POSIX 偏差三笔记面）。
/// `xenv` = 命令前赋值的临时导出集（F178——`X=1 cmd` 的赋值只进该命令
/// 环境）：先扫、vars 后扫，同名以 xenv 为准、xenv 内最新胜出；xenv 空片
/// 时产物与单表版逐字节同。
pub fn build_export_set(vars: &[(String, String)], xenv: &[(String, String)]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    // rev 扫描先见同名最新值——已收名（KEY= 尾界判等，前缀名 A/AB 不误撞）
    // 的旧值跳过；收集完翻回 = 按最后赋值先后的正序。
    for (k, v) in xenv.iter().rev().chain(vars.iter().rev()) {
        // F219：EOF 静默标记是保留名——变量表里同名的一律不进子件环境。前台、
        // 后台、管道与临时导出四处 spawn 同经本函数，单点封死：用户 export 或
        // rc 文件写进的 `=0` 会盖掉后台作业环境里置尾的真标记，`=1` 会让每个
        // 前台子进程都不发 EOF。
        if k == BG_EOF_MUTE_NAME {
            continue;
        }
        if out.iter().any(|e| e.starts_with(k.as_bytes()) && e[k.len()] == b'=') {
            continue;
        }
        let mut e = k.as_bytes().to_vec();
        e.push(b'=');
        e.extend_from_slice(v.as_bytes());
        out.push(e);
    }
    out.reverse();
    out
}

/// 后台作业的环境装不装得下 EOF 静默标记（F219）：产侧 berry-argv 的
/// `env_blob` 与收侧 berry-libc 的 env 解析同一副帽——项数至多 16、字节至多
/// 256，整项或零项、装不下即停。标记置尾，所以只看真变量之后还有没有一整
/// 项的余量；没有就先被截掉的是标记，不挤真变量。
pub fn bg_env_has_room(env_kv: &[Vec<u8>]) -> bool {
    let used: usize = env_kv.iter().map(|e| e.len() + 1).sum();
    env_kv.len() < 16 && used + BG_EOF_MUTE_ENV.len() + 1 <= 256
}

/// 后台作业的环境（F219）：导出集之后置尾 EOF 静默标记，装得下才置
/// （[`bg_env_has_room`]）。`exec_bg_items` 的唯一装配点；自验 ㉓i 断言
/// 实收面。
pub fn bg_env_set(vars: &[(String, String)]) -> Vec<Vec<u8>> {
    let mut env = build_export_set(vars, &[]);
    if bg_env_has_room(&env) {
        env.push(BG_EOF_MUTE_ENV.to_vec());
    }
    env
}

/// `env`、`export`、`export -p` 列显数据面：vars 表回显（插入序，覆盖写的
/// 旧值也列——面向人不做去重）接临时导出集（F178——命令的环境含之）。
pub fn env_list(vars: &[(String, String)], xenv: &[(String, String)]) -> Vec<u8> {
    let mut d = Vec::new();
    for (k, v) in vars.iter().chain(xenv.iter()) {
        d.extend_from_slice(k.as_bytes());
        d.push(b'=');
        d.extend_from_slice(v.as_bytes());
        d.push(b'\n');
    }
    d
}

/// BSHRC 行解析（纯函数——自验直调面）：`KEY=VALUE` 一行 → (键, 值)；无
/// `=`、空键、键长超 32、键不在 `is_var_name` 白名单（`[A-Za-z_]
/// [A-Za-z0-9_]*`——与宿主写端 `berry bshrc set` 的 fail-closed 同则）→
/// None（坏行静默跳过——与既有坏行纪律同形）。CR 剥除、注释行、行长帽归
/// `rc_load` 调用方。
pub fn rc_line_of(line: &[u8]) -> Option<(String, String)> {
    let eq = line.iter().position(|&b| b == b'=')?;
    if eq == 0 || eq > 32 {
        return None; // 空键/超长键：坏行跳过。
    }
    let name = String::from_utf8_lossy(&line[..eq]).into_owned();
    if !is_var_name(&name) {
        return None;
    }
    let value = String::from_utf8_lossy(&line[eq + 1..]).into_owned();
    Some((name, value))
}

/// 链操作符（v2 B2：`&&`/`||` 边界扫描产物；脚本执行与分号注释刀起 `;`
/// 入第三变体）。
pub enum ChainOp {
    /// `&&`：前段成功（status==0）才执行。
    And,
    /// `||`：前段失败（status!=0）才执行。
    Or,
    /// `;`：顺序执行（无条件闸——POSIX 2.9.3 顺序表：无条件顺序执行、
    /// 终态取最后一条命令；闸只读 $? 不改）。
    Seq,
}

/// 链切分（v2.5 引号刀起裸 `&&`/`||` 文本扫描退役——berry-lex Op(And)/
/// Op(Or) Item 分组接替；操作符只在未引号区成 token，引号内 `&&` 是数据）。
/// 脚本执行与分号注释刀起 Op(Semicolon) 入第三边界——产出 (组, 引导
/// 操作符) 三元序列：首组 None（无条件执行）、后续组携带引导它的操作符，
/// 与旧 split_chains 文本切片同构（`a&&&b` 余组 `&b`、`a|||b` 余组 `|b`
/// ——单 `&`/`|` 词内字面不构成边界；纯函数——⑦ 对拍臂消费）。扁平单趟
/// 与 POSIX 层级 list 顺序/短路等价（`;` 闸恒真只读 $?）；`;;`＝两枚、
/// 前导/尾随 `;` 产空组——run_line 空组静默跳过（宽容偏差家族记面，
/// case 语法挂 3.0）。
pub fn chain_groups(items: &[Item]) -> Vec<(&[Item], Option<ChainOp>)> {
    let mut out: Vec<(&[Item], Option<ChainOp>)> = Vec::new();
    let mut start = 0usize;
    let mut pending: Option<ChainOp> = None;
    for (i, it) in items.iter().enumerate() {
        let cop = match it {
            Item::Op(Op::And) => Some(ChainOp::And),
            Item::Op(Op::Or) => Some(ChainOp::Or),
            Item::Op(Op::Semicolon) => Some(ChainOp::Seq),
            _ => None,
        };
        if let Some(op) = cop {
            out.push((&items[start..i], pending.take()));
            pending = Some(op);
            start = i + 1;
        }
    }
    out.push((&items[start..], pending));
    out
}

/// 整段赋值取值（赋值前缀四分类的 Legacy 形、export 臂、后台拒形共用；
/// F178 起首词段经 [`berry_lex::assignment_of_word`] 单源）：首 Word 首
/// Piece 为 unquoted Lit 且词源文本起 `^[A-Za-z_][A-Za-z0-9_]*=`。值域＝名
/// 后全部 Item（首词余段＋词后整段含 Sep——`A=1 > f` 值 `"1 > f"` 保形）经
/// [`berry_lex::render`] **单次展开**（`RC=$?` 进时 status 保形、`A="a b"`
/// 值 a b、`"A"=x` 首段 quoted 非赋值 → 落裸名 not found POSIX 形）。返回
/// (名, 渲染值)。前缀形（赋值词后跟命令词）取值落表不经本函数——见
/// `exec_one_items` 的逐词 [`berry_lex::assignment_of_word`]；后台拒形
/// （`exec_bg_items`）对前缀形仍调本函数，只消费 Some/None（Some 即拒）。
pub fn assignment_of_items(items: &[Item], v: &berry_lex::Vars) -> Option<(String, String)> {
    // 首 Item 须 Word（Op/Sep 开头不是赋值形——`|B=1`/`>x=1` 不匹配、不跳
    // Op 找词）。
    let Item::Word(first) = items.first()? else {
        return None;
    };
    let (name, mut value) = berry_lex::assignment_of_word(first, v)?;
    // 词后全部 Item 的 render 续接即值（Sep 原字节保距）。
    value.push_str(&berry_lex::render(&items[1..], v));
    Some((name, value))
}

/// `sleep <s>` 参数纯判定（F180）：i64 解析加域判 0..=60——Some(n) 是可睡
/// n 秒，None 是 usage 2。i64 FromStr 接受前导 `+`（`sleep +5` 睡 5s）与前
/// 导零，非数字、负数、小数、超 60 帽均拒（记面不隐式）。判式自
/// `sleep_output` 内联判逐字节外提，行为零漂；cli_selftest ③ 的域判直调
/// 本函数，不再真睡 60 秒。
pub fn sleep_secs(spec: &str) -> Option<i64> {
    spec.parse::<i64>().ok().filter(|n| (0..=60).contains(n))
}

/// 路径 → NUL 结尾 C 串（`valid_path` 已过——无内嵌 NUL/超长；libc 面
/// 恒收 C 串）。
pub fn cpath(path: &str) -> Vec<u8> {
    let mut v = Vec::with_capacity(path.len() + 1);
    v.extend_from_slice(path.as_bytes());
    v.push(0);
    v
}

/// 子串在场判定（term_selftest 断言用——hay/needle 均非空）。
pub fn has_sub(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// 子串计数（term_selftest 提示符 ×2 断言用）。
pub fn count_sub(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}

/// 子串首现位置（None = 不在席——`^C` 后 prompt 重显判据用）。
pub fn find_sub(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `^C\n` 之后 prompt 已重显在流（审查轮补：`^C\n` 与其后的 `bsh> ` 可能
/// 分属两条通道消息——谓词只看 `^C\n` 会在重显消息抵达前早退收场，② 的
/// prompt 重显断言恒红。判据 = 首现 `^C\n` 之后再有一处 `bsh> `）。
pub fn prompt_after_ctrl_c(d: &[u8]) -> bool {
    match find_sub(d, b"^C\n") {
        None => false,
        Some(i) => has_sub(&d[i + 3..], b"bsh> "),
    }
}

/// 早退谓词：⓪/② 断言的物证全在席（提示符 ×2/回显行/两结果行——第二
/// 提示符在第一结果行之后，谓词必经两命令全链；B6 起 + `^C\n` 后 prompt
/// 重显在流——必经尾字节 \x03 的 Interrupt 回显链，且消 `^C\n` 与重显
/// 分属两条消息的早退竞速）。
pub fn term_ready(d: &[u8]) -> bool {
    count_sub(d, b"bsh> ") >= 2
        && has_sub(d, b"echo berryterm")
        && has_sub(d, b"\nberryterm\n")
        && has_sub(d, b"BerryOS aarch64")
        && prompt_after_ctrl_c(d)
}

/// hex 渲染（小写两位——诊断/串口双可读；仅失败路径走）。
pub fn u3_hex(d: &[u8]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(d.len() * 2);
    for b in d {
        let _ = write!(s, "{:02x}", b);
    }
    s
}

/// 段首名：`.` 内建（段为 `.` 或以 `. ` 起）→ `.`；命令名（允许内部连字符）→ 该
/// 前缀；其余是语法段，取到首个空格或全角左括号之前。
pub fn help_seg_head(seg: &str) -> &str {
    let b = seg.as_bytes();
    if b.first() == Some(&b'.') && (b.len() == 1 || b[1] == b' ') {
        return ".";
    }
    let mut j = 0usize;
    while j < b.len()
        && (b[j] == b'_' || b[j].is_ascii_alphanumeric() || (j > 0 && b[j] == b'-'))
        && !(j == 0 && b[j].is_ascii_digit())
    {
        j += 1;
    }
    if j > 0 {
        return &seg[..j];
    }
    let cut = seg.find([' ', '（']).unwrap_or(seg.len());
    &seg[..cut]
}

/// `exit [n]` 实参解析（纯函数——自验直调面）：`Ok(None)` = 无实参（裸
/// `exit`）；`Ok(Some(n))` = 合法退出码 0..=255；`Err(())` = 非法实参（非十
/// 进制整数、负数、越域、多词、溢出）。解析面同 `sleep_output`（i64 FromStr
/// ——前导 `+` 与前导零放行）；域判 0..=255——内核 `process_exit` 的码是不
/// 截断的 i32，越域在入口拒。入参是内建名之后的任意余文（首尾空白剥除）。
pub fn exit_code_of(spec: &str) -> Result<Option<i32>, ()> {
    let s = spec.trim();
    if s.is_empty() {
        return Ok(None);
    }
    match s.parse::<i64>() {
        Ok(n) if (0..=255).contains(&n) => Ok(Some(n as i32)),
        _ => Err(()),
    }
}

/// `history`（命令行体验刀，契约 1）：回显 editor 历史环——newest-first
/// 存储序即渲染序，逐行 `N  cmd`（N 从 1 = newest，编号随会话重排）。
/// editor 历史属本进程交互循环状态，经 `run_line` 只读透传（非交互
/// 调用方传 `&[]` = 空环）。
pub fn history_output(hist: &[Vec<u8>]) -> (Vec<u8>, i32) {
    let mut d = Vec::new();
    for (i, line) in hist.iter().enumerate() {
        d.extend_from_slice((i + 1).to_string().as_bytes());
        d.extend_from_slice(b"  ");
        d.extend_from_slice(line);
        d.push(b'\n');
    }
    (d, 0)
}

#[cfg(test)]
mod tests {
    use super::{
        assignment_of_items, bg_env_has_room, bg_env_set, build_export_set, chain_groups, count_sub, cpath,
        env_list, exit_code_of, find_sub, get_var, has_sub, help_seg_head, history_output, is_var_name,
        prompt_after_ctrl_c, rc_line_of, redirect_of, sleep_secs, term_ready, trim_sep, u3_hex, valid_path,
        BG_EOF_MUTE_ENV, BG_EOF_MUTE_NAME, ChainOp,
    };
    use berry_fsproto::{NAME_MAX, PATH_DEPTH_MAX, PATH_MAX};
    use berry_lex::{render, Item, Op, Vars};

    fn items(line: &str) -> Vec<Item> {
        berry_lex::lex(line).ok().map(|l| l.items).expect("test line must lex")
    }

    fn vars(table: &[(&str, &str)]) -> Vec<(String, String)> {
        table.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    /// 与 `do_redirect_items` 同序的两步：切分之后命令侧先剥两端空白再渲染。
    /// 返回 (命令侧渲染, 目标, 是否追加)。
    fn redirect(line: &str, table: &[(&str, &str)]) -> Option<(String, String, bool)> {
        let it = items(line);
        let owned = vars(table);
        let v = Vars { table: &owned, status: 0, bang: -1, arg0: "bsh" };
        let (cmd, file, append) = redirect_of(&it, &v)?;
        Some((render(trim_sep(cmd), &v), file, append))
    }

    /// 各段长 `a` 的路径，段间一个斜杠、带前导斜杠。
    fn path_of(seg_lens: &[usize]) -> String {
        seg_lens.iter().map(|n| "a".repeat(*n)).collect::<Vec<_>>().join("/")
    }

    /// 导出集 / 列显的期望值：每项 `KEY=VALUE` 的字节串，表里的顺序就是期望的顺序。
    fn kv<K: AsRef<str>, V: AsRef<str>>(table: &[(K, V)]) -> Vec<Vec<u8>> {
        table.iter().map(|(k, v)| format!("{}={}", k.as_ref(), v.as_ref()).into_bytes()).collect()
    }

    /// 导出集之后置尾的 EOF 静默标记。
    fn with_marker(table: &[(&str, &str)]) -> Vec<Vec<u8>> {
        let mut e = kv(table);
        e.push(BG_EOF_MUTE_ENV.to_vec());
        e
    }

    /// `n` 项、每项 `len` 字节的环境片（内容不计，只看项数帽与字节帽）。
    fn entries(n: usize, len: usize) -> Vec<Vec<u8>> {
        vec![vec![b'x'; len]; n]
    }

    /// 变量表 `K00` .. `K(n-1)`，值都是 `1`。
    fn names(n: usize) -> Vec<(String, String)> {
        (0..n).map(|i| (format!("K{i:02}"), "1".to_string())).collect()
    }

    #[test]
    fn get_var_finds_the_latest_value() {
        // 线性表 + 覆盖写：同名取最后写入的那一个。
        let t = vars(&[("A", "1"), ("B", "2"), ("A", "3")]);
        assert_eq!(get_var(&t, "A"), Some("3"));
        assert_eq!(get_var(&t, "B"), Some("2"));
        assert_eq!(get_var(&t, "C"), None);
        // 空串是值，不是「没设」。
        assert_eq!(get_var(&[("E".to_string(), String::new())], "E"), Some(""));
        assert_eq!(get_var(&[], "A"), None);
    }

    #[test]
    fn var_name_shapes() {
        for good in ["K", "_", "_x1", "a_b", "PATH", "a1B2_c"] {
            assert!(is_var_name(good), "{good}");
        }
        for bad in ["", "1a", "a-b", "a b", "a=b", "a.b", "K\u{e9}", "\u{e9}"] {
            assert!(!is_var_name(bad), "{bad}");
        }
    }

    #[test]
    fn export_set_keeps_the_latest_value_per_name() {
        // 同名只留最新值；序按最后赋值的先后，不是首见的先后。
        let t = vars(&[("A", "1"), ("B", "2"), ("A", "3")]);
        assert_eq!(build_export_set(&t, &[]), kv(&[("B", "2"), ("A", "3")]));
        // 值逐字节原样：值里带 `=` 与空白、空值，都不加引号、不改写。
        let t = vars(&[("K", "a=b c"), ("EMPTY", "")]);
        assert_eq!(build_export_set(&t, &[]), kv(&[("K", "a=b c"), ("EMPTY", "")]));
        assert!(build_export_set(&[], &[]).is_empty());
    }

    #[test]
    fn a_shorter_name_is_not_a_prefix_of_a_longer_one() {
        // 判「已收名」看的是 `KEY=` 的尾界：`A` 与 `AB` 是两个名字，两个都进集。
        let t = vars(&[("A", "1"), ("AB", "2")]);
        assert_eq!(build_export_set(&t, &[]), kv(&[("A", "1"), ("AB", "2")]));
        let t = vars(&[("AB", "2"), ("A", "1")]);
        assert_eq!(build_export_set(&t, &[]), kv(&[("AB", "2"), ("A", "1")]));
        // 值以别的名字开头也不算撞：`A` 的值是 `B=2`，`AB` 照收。
        let t = vars(&[("A", "B=2"), ("AB", "9")]);
        assert_eq!(build_export_set(&t, &[]), kv(&[("A", "B=2"), ("AB", "9")]));
    }

    #[test]
    fn temporary_exports_override_the_table() {
        // `X=1 cmd` 的临时导出集：同名以 xenv 为准。
        let t = vars(&[("A", "1"), ("B", "2")]);
        let x = vars(&[("A", "9")]);
        assert_eq!(build_export_set(&t, &x), kv(&[("B", "2"), ("A", "9")]));
        // xenv 内部同名也是最新胜出；表里没有的名字只在 xenv 里。
        let x = vars(&[("A", "7"), ("A", "8")]);
        assert_eq!(build_export_set(&[], &x), kv(&[("A", "8")]));
    }

    #[test]
    fn the_eof_mute_marker_name_is_never_exported() {
        // 变量表里写了保留名——`=0` 也好 `=1` 也好——都不进子件的环境。
        let t = vars(&[(BG_EOF_MUTE_NAME, "0"), ("A", "1")]);
        assert_eq!(build_export_set(&t, &[]), kv(&[("A", "1")]));
        let x = vars(&[(BG_EOF_MUTE_NAME, "1"), ("X", "2")]);
        assert_eq!(build_export_set(&[], &x), kv(&[("X", "2")]));
        // 判的是整名相等：像而不同的名字照常导出。
        let t = vars(&[("BERRY_NO_STDOUT_EOF_X", "1"), ("XERRY_NO_STDOUT_EOF", "1"), ("BERRY_NO_STDOUT_EO", "1")]);
        assert_eq!(
            build_export_set(&t, &[]),
            kv(&[("BERRY_NO_STDOUT_EOF_X", "1"), ("XERRY_NO_STDOUT_EOF", "1"), ("BERRY_NO_STDOUT_EO", "1")])
        );
    }

    #[test]
    fn the_marker_is_the_key_with_value_one() {
        // 标记整项 = 键名 + `=1`。键名与 berry-libc 的 `STDOUT_EOF_MUTE_KEY` 的逐字节
        // 绑定在 main.rs 的编译期自检里（那里取得到 libc）。
        assert_eq!(BG_EOF_MUTE_ENV, b"BERRY_NO_STDOUT_EOF=1".as_slice());
        assert_eq!(BG_EOF_MUTE_ENV, format!("{BG_EOF_MUTE_NAME}=1").as_bytes());
    }

    #[test]
    fn background_env_appends_the_marker_when_it_fits() {
        // 导出集之后置尾标记；表里的保留名不进集，置尾的仍是真标记。
        assert_eq!(bg_env_set(&vars(&[("__A", "1")])), with_marker(&[("__A", "1")]));
        assert_eq!(bg_env_set(&vars(&[(BG_EOF_MUTE_NAME, "0"), ("__A", "1")])), with_marker(&[("__A", "1")]));
        assert_eq!(bg_env_set(&[]), vec![BG_EOF_MUTE_ENV.to_vec()]);
        // 项数帽：至多 16 项，标记算一项——15 个变量之后还装得下，16 个就装不下。
        let mut want = kv(&names(15));
        want.push(BG_EOF_MUTE_ENV.to_vec());
        assert_eq!(bg_env_set(&names(15)), want);
        assert_eq!(bg_env_set(&names(16)), kv(&names(16)));
        // 字节帽：各项连同自己的 NUL 至多 256 字节。`K=` 加 231 个 x 是装得下标记的
        // 最后一档，再加一个 x 就装不下——那时被截掉的是标记，真变量一项不少。
        let value = "x".repeat(231);
        let t = vars(&[("K", value.as_str())]);
        assert_eq!(bg_env_set(&t), with_marker(&[("K", value.as_str())]));
        let value = "x".repeat(232);
        let t = vars(&[("K", value.as_str())]);
        assert_eq!(bg_env_set(&t), kv(&[("K", value.as_str())]));
        // 帽的两个边界各自卡在一项、一字节上。
        assert!(bg_env_has_room(&[]));
        assert!(bg_env_has_room(&entries(15, 1)));
        assert!(!bg_env_has_room(&entries(16, 1)));
        let fits = 256 - BG_EOF_MUTE_ENV.len() - 2;
        assert!(bg_env_has_room(&entries(1, fits)));
        assert!(!bg_env_has_room(&entries(1, fits + 1)));
    }

    #[test]
    fn env_list_shows_the_table_in_insertion_order_with_overwrites() {
        // 面向人不做去重：覆盖写的旧值也列，按写入先后；临时导出集接在后面。
        let t = vars(&[("A", "1"), ("A", "2")]);
        let x = vars(&[("X", "9")]);
        assert_eq!(env_list(&t, &x), b"A=1\nA=2\nX=9\n".to_vec());
        assert_eq!(env_list(&[], &[]), Vec::<u8>::new());
        // 值里的换行原样落，列显不加引号——照实钉住，没改。
        let t = vars(&[("K", "a\nb")]);
        assert_eq!(env_list(&t, &[]), b"K=a\nb\n".to_vec());
    }

    #[test]
    fn redirect_splits_command_target_and_mode() {
        // 覆写与追加：命令侧是操作符之前的项，目标是其后的那一个字段。
        assert_eq!(redirect("echo a > f", &[]), Some(("echo a".into(), "f".into(), false)));
        assert_eq!(redirect("echo a >> f", &[]), Some(("echo a".into(), "f".into(), true)));
        // 两端的空白与目标前后的空白不进命令侧；命令侧内部的空白保距。
        assert_eq!(redirect("  ls   >   /tmp/log.txt  ", &[]), Some(("ls".into(), "/tmp/log.txt".into(), false)));
        assert_eq!(redirect("echo  a   > f", &[]), Some(("echo  a".into(), "f".into(), false)));
        assert_eq!(redirect("echo a > out/log.txt", &[]), Some(("echo a".into(), "out/log.txt".into(), false)));
        // 命令侧照常展开；目标里的变量也展开。
        assert_eq!(
            redirect("echo $A > $B", &[("A", "x y"), ("B", "log")]),
            Some(("echo x y".into(), "log".into(), false))
        );
        // 没有命令：命令侧是空组，目标照切出来（写不写由调用方的空命令探针定）。
        assert_eq!(redirect("> f", &[]), Some((String::new(), "f".into(), false)));
    }

    #[test]
    fn a_quoted_operator_is_data() {
        // 引号里的 `>` 是词的字面，不是操作符：整行没有重定向。
        assert_eq!(redirect("echo \">\" f", &[]), None);
        assert_eq!(redirect("echo '>' f", &[]), None);
        assert_eq!(redirect("echo a \">>\" f", &[]), None);
        assert_eq!(redirect("echo a \"> f\"", &[]), None);
    }

    #[test]
    fn a_second_redirect_operator_is_refused() {
        // 重定向族的操作符恰一个：覆写与追加混着写、连写，都回 None（调用方打 usage）。
        for line in ["echo a > b > c", "echo a >> b > c", "echo a > b >> c", "echo a >> b >> c", "> > f"] {
            assert_eq!(redirect(line, &[]), None, "{line}");
        }
    }

    #[test]
    fn the_target_is_exactly_one_field_after_expansion() {
        // 零个字段：操作符后面什么都没有，或展开成了空。
        for (line, table) in [("echo a >", vec![]), ("echo a > $E", vec![]), ("echo a > \"$E\"", vec![])] {
            assert_eq!(redirect(line, &table), None, "{line}");
        }
        // 多个字段：目标后面还有词，或不加引号的展开分了词。
        assert_eq!(redirect("echo a > b c", &[]), None);
        assert_eq!(redirect("echo a > $F", &[("F", "x y")]), None);
        // 恰一个字段：展开成一个词，或与字面拼成一个词。
        assert_eq!(redirect("echo a > $F", &[("F", "x")]), Some(("echo a".into(), "x".into(), false)));
        assert_eq!(redirect("echo a > f$E", &[]), Some(("echo a".into(), "f".into(), false)));
        // 展开成空的词不占位：它后面的词就是目标。
        assert_eq!(redirect("echo a > $E g", &[]), Some(("echo a".into(), "g".into(), false)));
    }

    #[test]
    fn the_target_must_pass_the_path_precheck() {
        // 一个字段但不是合法路径：带空格的名字、中间空段、太深，都回 None。
        assert_eq!(redirect("echo a > \"b c\"", &[]), None);
        assert_eq!(redirect("echo a > \"$F\"", &[("F", "x y")]), None);
        assert_eq!(redirect("echo a > /etc//mtab", &[]), None);
        assert_eq!(redirect("echo a > /a/b/c/d/e/f/g/h/i", &[]), None);
        assert_eq!(redirect("echo a > ..", &[]), Some(("echo a".into(), "..".into(), false)));
        // 根过得了路径预检：写不写得进去是文件服务那头的回答，不是 usage。
        assert_eq!(redirect("echo a > /", &[]), Some(("echo a".into(), "/".into(), false)));
    }

    #[test]
    fn valid_path_shapes() {
        // 客机里 cli_selftest 的那组断言，在宿主上再钉一遍。
        let long = format!("/{}", "a".repeat(NAME_MAX + 1));
        for good in ["/", "/etc/mtab", "/a/b/c/d/e/f/g/h", "etc/mtab", ".", ".."] {
            assert!(valid_path(good), "{good}");
        }
        for bad in ["", "/etc/mtab/", "/etc//mtab", "//etc", "/a b", "/a/b/c/d/e/f/g/h/i", "/a+b", "/a,b"] {
            assert!(!valid_path(bad), "{bad}");
        }
        assert!(!valid_path(&long));
        // 非 ASCII 的字节不在白名单里（转义写法：源文件保持纯 ASCII）。
        assert!(!valid_path("/caf\u{e9}"));
        assert!(valid_path("a.b_c-d.txt"), "plain whitelist charset");
    }

    #[test]
    fn valid_path_length_is_the_sum_of_segment_bytes() {
        // 段帽：NAME_MAX 字节的那一段过，多一字节不过。
        assert!(valid_path(&format!("/{}", path_of(&[NAME_MAX]))));
        assert!(!valid_path(&format!("/{}", path_of(&[NAME_MAX + 1]))));
        // 总长帽数的是各段字节之和，斜杠不计：恰好 PATH_MAX 过，多一字节不过。
        let rest = PATH_MAX - 2 * NAME_MAX;
        assert!(rest > 0, "fixture premise: three segments hold exactly PATH_MAX");
        assert!(valid_path(&format!("/{}", path_of(&[NAME_MAX, NAME_MAX, rest]))));
        assert!(!valid_path(&format!("/{}", path_of(&[NAME_MAX, NAME_MAX, rest + 1]))));
        // 段数帽：PATH_DEPTH_MAX 段过，再多一段不过（`.` 与 `..` 也算段）。
        assert!(valid_path(&format!("/{}", path_of(&[1; PATH_DEPTH_MAX]))));
        assert!(!valid_path(&format!("/{}", path_of(&[1; PATH_DEPTH_MAX + 1]))));
        assert!(!valid_path(&format!("{}/..", path_of(&[1; PATH_DEPTH_MAX]))));
    }

    #[test]
    fn trim_sep_strips_unquoted_edges_only() {
        let empty = vars(&[]);
        let shape = |line: &str| -> String {
            let it = items(line);
            render(trim_sep(&it), &Vars { table: &empty, status: 0, bang: -1, arg0: "bsh" })
        };
        // 两端的空白剥掉；中间的空白原字节保留（tab 还是 tab）。
        assert_eq!(shape("  echo\ta  "), "echo\ta");
        assert_eq!(shape("\tpwd"), "pwd");
        assert_eq!(shape("pwd\n"), "pwd");
        // 引号里的空白是词的字面，不在两端空白之列。
        assert_eq!(shape("echo \"a b\""), "echo a b");
        assert_eq!(shape("  \"a\"  "), "a");
        // 操作符不是空白：行首的重定向符留着。
        assert!(matches!(trim_sep(&items("> f"))[0], Item::Op(Op::Redirect)));
        assert!(matches!(trim_sep(&items(";; x"))[0], Item::Op(_)));
        // 全是空白、或什么都没有：空组。
        assert!(trim_sep(&items("   ")).is_empty());
        assert!(trim_sep(&items("")).is_empty());
        assert_eq!(trim_sep(&[]).len(), 0);
    }

    /// 链切分的可比对形状：每段两端空白剥掉后渲染，引导操作符记成它的字面。
    fn chains(line: &str) -> Vec<(String, Option<&'static str>)> {
        let empty = vars(&[]);
        let v = Vars { table: &empty, status: 0, bang: -1, arg0: "bsh" };
        chain_groups(&items(line))
            .into_iter()
            .map(|(g, op)| {
                let tag = match op {
                    Some(ChainOp::And) => Some("&&"),
                    Some(ChainOp::Or) => Some("||"),
                    Some(ChainOp::Seq) => Some(";"),
                    None => None,
                };
                (render(trim_sep(g), &v), tag)
            })
            .collect()
    }

    /// 链切分的期望形状：(段文本, 引导它的操作符)。
    fn shape(groups: &[(&str, Option<&'static str>)]) -> Vec<(String, Option<&'static str>)> {
        groups.iter().map(|(g, op)| (g.to_string(), *op)).collect()
    }

    /// 整段赋值取值：整行当一段，按给定的变量表与 `$?` 渲染。
    fn whole(line: &str, table: &[(&str, &str)], status: i32) -> Option<(String, String)> {
        let owned = vars(table);
        let v = Vars { table: &owned, status, bang: -1, arg0: "bsh" };
        assignment_of_items(&items(line), &v)
    }

    /// (键, 值) 的期望值。
    fn pair(k: &str, v: &str) -> Option<(String, String)> {
        Some((k.to_string(), v.to_string()))
    }

    #[test]
    fn chain_groups_splits_on_and_or_and_semicolon() {
        // 三种操作符各切一刀：首段无条件，后面每段带着引导它的操作符。
        assert_eq!(
            chains("a && b || c; d"),
            shape(&[("a", None), ("b", Some("&&")), ("c", Some("||")), ("d", Some(";"))])
        );
        assert_eq!(chains("a&&b"), shape(&[("a", None), ("b", Some("&&"))]));
        assert_eq!(chains("a||b"), shape(&[("a", None), ("b", Some("||"))]));
        assert_eq!(chains("a;b"), shape(&[("a", None), ("b", Some(";"))]));
        // 段两端的空白剥掉，段中间的空白是数据。
        assert_eq!(chains("echo one two && pwd"), shape(&[("echo one two", None), ("pwd", Some("&&"))]));
    }

    #[test]
    fn chain_groups_leaves_single_ampersand_and_pipe_alone() {
        // 单个 `&`、`|` 是词里的字面，不是边界：`a&&&b` 的第二段是 `&b`。
        assert_eq!(chains("a|b"), shape(&[("a|b", None)]));
        assert_eq!(chains("a & b"), shape(&[("a & b", None)]));
        assert_eq!(chains("a&&&b"), shape(&[("a", None), ("&b", Some("&&"))]));
        assert_eq!(chains("a|||b"), shape(&[("a", None), ("|b", Some("||"))]));
        // 行尾单个 `&`（后台作业）也不是边界。
        assert_eq!(chains("sleep 1 &"), shape(&[("sleep 1 &", None)]));
    }

    #[test]
    fn chain_groups_keeps_quoted_operators_as_data() {
        // 操作符只在未引号区成 token：引号里的 `&&`、`||` 是词的字面。
        assert_eq!(chains("echo \"a && b\""), shape(&[("echo a && b", None)]));
        assert_eq!(chains("echo 'x||y'"), shape(&[("echo x||y", None)]));
    }

    #[test]
    fn chain_groups_emits_empty_groups_at_the_edges() {
        // 空行是一段空的；前导、尾随与连续的 `;` 各产一段空组（run_line 静默跳过）。
        assert_eq!(chains(""), shape(&[("", None)]));
        assert_eq!(chains("; x"), shape(&[("", None), ("x", Some(";"))]));
        assert_eq!(chains("x;"), shape(&[("x", None), ("", Some(";"))]));
        assert_eq!(chains("x;;y"), shape(&[("x", None), ("", Some(";")), ("y", Some(";"))]));
    }

    #[test]
    fn whole_line_assignment_takes_the_rest_of_the_segment_as_the_value() {
        assert_eq!(whole("A=1", &[], 0), pair("A", "1"));
        // 名后全部 Item 都是值：重定向、后面的赋值词原样跟在后面（Sep 保距）。
        assert_eq!(whole("A=1 > f", &[], 0), pair("A", "1 > f"));
        assert_eq!(whole("A=1 B=2", &[], 0), pair("A", "1 B=2"));
        assert_eq!(whole("A=", &[], 0), pair("A", ""));
        // 值单次展开：变量、`$?`（进函数时的状态）、引号剥除；没设的变量是空串。
        assert_eq!(whole("A=$B", &[("B", "2")], 0), pair("A", "2"));
        assert_eq!(whole("RC=$?", &[], 3), pair("RC", "3"));
        assert_eq!(whole("A=$E", &[], 0), pair("A", ""));
        assert_eq!(whole("A=\"a b\"", &[], 0), pair("A", "a b"));
    }

    #[test]
    fn whole_line_assignment_rejects_heads_that_are_not_an_assignment() {
        // 首 Item 须是赋值形的词：不跳 Op / Sep 去找词，引号起头的名字不算赋值。
        for line in ["|B=1", ">x=1", " B=1", "\"A\"=x", "echo hi", "A", ""] {
            assert_eq!(whole(line, &[], 0), None, "{line}");
        }
        let v = Vars { table: &[], status: 0, bang: -1, arg0: "bsh" };
        assert_eq!(assignment_of_items(&[], &v), None);
    }

    #[test]
    fn sleep_secs_accepts_zero_through_sixty_only() {
        // 两端都收：0 与 60；前导 `+`、`-0` 与前导零按 i64 解析照收。
        for (spec, secs) in [("0", 0), ("60", 60), ("+5", 5), ("+0", 0), ("-0", 0), ("007", 7), ("060", 60)] {
            assert_eq!(sleep_secs(spec), Some(secs), "{spec}");
        }
        // 越域、负数、小数、非数字、空白、多参、超出 i64 的字面都拒。
        for spec in ["61", "+61", "-1", "1.5", "x", "", " 5", "5 ", "1 2", "0x10", "99999999999999999999"] {
            assert_eq!(sleep_secs(spec), None, "{spec}");
        }
    }

    #[test]
    fn rc_line_splits_on_the_first_equals() {
        assert_eq!(rc_line_of(b"A=1"), pair("A", "1"));
        // 值可以是空串，也可以再带 `=`、空白与注释字符（注释行、CR、行长帽归调用方）。
        assert_eq!(rc_line_of(b"A="), pair("A", ""));
        assert_eq!(rc_line_of(b"A=B=C"), pair("A", "B=C"));
        assert_eq!(rc_line_of(b"_K=v w"), pair("_K", "v w"));
        assert_eq!(rc_line_of(b"A=1 # c"), pair("A", "1 # c"));
        // 键长帽含 32：32 字节的键照收。
        let mut k32 = vec![b'K'; 32];
        k32.extend_from_slice(b"=1");
        assert_eq!(rc_line_of(&k32), pair(&"K".repeat(32), "1"));
        // 键值按 UTF-8 有损解码：坏字节落成 U+FFFD，好的多字节序列原样保留。
        assert_eq!(rc_line_of(b"A=\xff"), pair("A", "\u{fffd}"));
        assert_eq!(rc_line_of(b"A=\xe4\xb8\xad"), pair("A", "\u{4e2d}"));
    }

    #[test]
    fn rc_line_rejects_lines_without_a_whitelisted_key() {
        // 无 `=`、空键、键超 32 字节、键不在白名单（数字起头、连字符、空白、前导空白、坏字节）。
        let mut k33 = vec![b'K'; 33];
        k33.extend_from_slice(b"=1");
        let bad: [&[u8]; 10] = [b"", b"# c", b"=1", b"9BAD=x", b"a-b=1", b"a b=1", b"noeq", b" A=1", b"\xff=1", &k33];
        for line in bad {
            assert_eq!(rc_line_of(line), None, "{line:?}");
        }
    }

    /// 交互自验早退谓词的物证流：命令行、结果行、横幅、`^C` 与其后的重显提示符。
    /// 提示符恰好两处（命令行前一处、`^C` 之后一处）——够数的最小形。
    fn term_stream() -> Vec<u8> {
        b"bsh> echo berryterm\nberryterm\nBerryOS aarch64\n^C\nbsh> ".to_vec()
    }

    #[test]
    fn cpath_appends_one_nul_after_the_path_bytes() {
        assert_eq!(cpath(""), b"\0");
        assert_eq!(cpath("a"), b"a\0");
        assert_eq!(cpath("/sbin/x"), b"/sbin/x\0");
        // 按字节计长：一个汉字三个字节，后接一个 NUL。
        assert_eq!(cpath("\u{4e2d}"), b"\xe4\xb8\xad\0");
    }

    #[test]
    fn has_sub_reports_whether_the_needle_occurs() {
        assert!(has_sub(b"abc", b"b"));
        assert!(has_sub(b"ab", b"ab"));
        assert!(has_sub(b"aaa", b"aa"));
        assert!(!has_sub(b"abc", b"ac"));
        assert!(!has_sub(b"abc", b"abcd"));
        assert!(!has_sub(b"", b"a"));
    }

    #[test]
    fn count_sub_counts_every_matching_window() {
        assert_eq!(count_sub(b"bsh> x\nbsh> y\n", b"bsh> "), 2);
        // 窗口逐字节滑动：重叠出现也各算一次。
        assert_eq!(count_sub(b"aaaa", b"aa"), 3);
        assert_eq!(count_sub(b"abc", b"abc"), 1);
        assert_eq!(count_sub(b"abc", b"z"), 0);
        assert_eq!(count_sub(b"", b"a"), 0);
    }

    #[test]
    fn find_sub_returns_the_first_occurrence() {
        assert_eq!(find_sub(b"abcbc", b"bc"), Some(1));
        assert_eq!(find_sub(b"bsh> ", b"bsh> "), Some(0));
        assert_eq!(find_sub(b"abc", b"z"), None);
        assert_eq!(find_sub(b"", b"a"), None);
        assert_eq!(find_sub(b"ab", b"abc"), None);
    }

    #[test]
    fn prompt_after_ctrl_c_requires_a_prompt_after_the_first_ctrl_c() {
        assert!(prompt_after_ctrl_c(b"bsh> ^C\nbsh> "));
        // 只看第一处 `^C\n`：它之后有提示符即算，后面再有 `^C\n` 不影响。
        assert!(prompt_after_ctrl_c(b"^C\nbsh> ^C\n"));
        // 以下依次是：没有 `^C\n`；提示符只在 `^C\n` 之前；`^C\n` 之后没有提示符；
        // `^C` 后面缺换行；提示符缺尾空格。
        assert!(!prompt_after_ctrl_c(b"bsh> echo hi\nbsh> "));
        assert!(!prompt_after_ctrl_c(b"bsh> ^C\n"));
        assert!(!prompt_after_ctrl_c(b"^C\n"));
        assert!(!prompt_after_ctrl_c(b"^Cbsh> "));
        assert!(!prompt_after_ctrl_c(b"^C\nbsh>"));
    }

    #[test]
    fn term_ready_needs_every_piece_of_evidence() {
        assert!(term_ready(&term_stream()));
        // 多一处提示符（横幅是前一条命令打出来的）也算齐。
        assert!(term_ready(b"bsh> uname -a\nBerryOS aarch64\nbsh> echo berryterm\nberryterm\n^C\nbsh> "));
        // 提示符只剩 `^C\n` 之后那一处：计数不够。
        assert!(!term_ready(b"echo berryterm\nberryterm\nBerryOS aarch64\n^C\nbsh> "));
        // 缺命令行。
        assert!(!term_ready(b"bsh> cat berryterm\nberryterm\nbsh> \nBerryOS aarch64\n^C\nbsh> "));
        // 缺结果行。
        assert!(!term_ready(b"bsh> echo berryterm\nbsh> \nBerryOS aarch64\n^C\nbsh> "));
        // 缺横幅。
        assert!(!term_ready(b"bsh> echo berryterm\nberryterm\nbsh> \n^C\nbsh> "));
        // `^C\n` 之后没有重显的提示符；整条流里没有 `^C\n`。
        assert!(!term_ready(b"bsh> echo berryterm\nberryterm\nbsh> \nBerryOS aarch64\n^C\n"));
        assert!(!term_ready(b"bsh> echo berryterm\nberryterm\nbsh> \nBerryOS aarch64\n"));
    }

    #[test]
    fn u3_hex_renders_two_lowercase_digits_per_byte() {
        assert_eq!(u3_hex(&[]), "");
        assert_eq!(u3_hex(&[0]), "00");
        assert_eq!(u3_hex(&[0x0a, 0xff, 0x10]), "0aff10");
        assert_eq!(u3_hex(&[0x41, 0x7f, 0x80, 0xbc]), "417f80bc");
    }

    /// 帮助表段首名的取法：`.` 内建、ASCII 标识符前缀、其余取到首个空格或全角左括号之前。
    #[test]
    fn help_seg_head_takes_the_leading_name_of_a_help_segment() {
        // `.` 内建：单独一个点，或点后跟空格。
        assert_eq!(help_seg_head("."), ".");
        assert_eq!(help_seg_head(". /etc/bshrc"), ".");
        // ASCII 标识符前缀：下划线、数字、大小写都算；后面直接跟别的字符也是到标识符为止。
        assert_eq!(help_seg_head("cd"), "cd");
        assert_eq!(help_seg_head("cd dir"), "cd");
        assert_eq!(help_seg_head("boot-events"), "boot-events");
        assert_eq!(help_seg_head("boot-events [args]"), "boot-events");
        assert_eq!(help_seg_head("boot-events（telemetry）"), "boot-events");
        assert_eq!(help_seg_head("BG_EOF_MUTE x"), "BG_EOF_MUTE");
        assert_eq!(help_seg_head("a1b_c d"), "a1b_c");
        assert_eq!(help_seg_head("a>b"), "a");
        // 其余是语法段：取到首个空格或全角左括号之前；都没有就取整段。非 ASCII 的字面用转义写。
        let paren = "\u{ff08}";
        let bare = "\u{88f8}\u{540d}";
        assert_eq!(help_seg_head(&format!("x{paren}y")), "x");
        assert_eq!(help_seg_head(&format!("{bare}{paren}abc")), bare);
        assert_eq!(help_seg_head(&format!("{bare} abc")), bare);
        assert_eq!(help_seg_head(".foo"), ".foo");
        assert_eq!(help_seg_head("2> file"), "2>");
        assert_eq!(help_seg_head("# c"), "#");
        assert_eq!(help_seg_head("$NAME x"), "$NAME");
        assert_eq!(help_seg_head("'x' y"), "'x'");
        assert_eq!(help_seg_head("7 xxx"), "7");
        assert_eq!(help_seg_head("123abc def"), "123abc");
        assert_eq!(help_seg_head(""), "");
    }

    /// `exit n` 的实参解析：无实参、合法退出码、非法实参三档。
    #[test]
    fn exit_code_of_parses_the_status_operand() {
        // 无实参：空串与纯空白。
        assert_eq!(exit_code_of(""), Ok(None));
        assert_eq!(exit_code_of("  "), Ok(None));
        assert_eq!(exit_code_of("\t\n"), Ok(None));
        // 合法退出码：首尾空白剥除，前导 `+` 与前导零放行。
        assert_eq!(exit_code_of("0"), Ok(Some(0)));
        assert_eq!(exit_code_of("255"), Ok(Some(255)));
        assert_eq!(exit_code_of("42"), Ok(Some(42)));
        assert_eq!(exit_code_of("007"), Ok(Some(7)));
        assert_eq!(exit_code_of("+3"), Ok(Some(3)));
        assert_eq!(exit_code_of(" 7 "), Ok(Some(7)));
        assert_eq!(exit_code_of("+255"), Ok(Some(255)));
        assert_eq!(exit_code_of("000"), Ok(Some(0)));
        // `-0` 解析成 0，落在域里，算合法（照实钉住）。
        assert_eq!(exit_code_of("-0"), Ok(Some(0)));
        // 非法实参：越域、负数、非十进制整数、多词、溢出。
        assert_eq!(exit_code_of("256"), Err(()));
        assert_eq!(exit_code_of("-1"), Err(()));
        assert_eq!(exit_code_of("x"), Err(()));
        assert_eq!(exit_code_of("1.5"), Err(()));
        assert_eq!(exit_code_of("1 2"), Err(()));
        assert_eq!(exit_code_of("0x10"), Err(()));
        assert_eq!(exit_code_of("1_0"), Err(()));
        assert_eq!(exit_code_of("+"), Err(()));
        assert_eq!(exit_code_of("99999999999999999999"), Err(()));
    }

    /// `history` 的渲染：存储序逐行 `N  cmd`，编号从 1 起。
    #[test]
    fn history_output_numbers_lines_from_one_in_storage_order() {
        // 空环：零字节、码 0。
        assert_eq!(history_output(&[]), (Vec::new(), 0));
        // 逐行：编号、两个空格、命令行、换行；存储序即渲染序。
        let hist: Vec<Vec<u8>> = vec![b"ls".to_vec(), b"echo hi".to_vec()];
        assert_eq!(history_output(&hist), (b"1  ls\n2  echo hi\n".to_vec(), 0));
        // 编号过 9 进两位数。
        let many: Vec<Vec<u8>> = (0..12).map(|i| format!("c{i}").into_bytes()).collect();
        let out = history_output(&many).0;
        assert!(out.starts_with(b"1  c0\n2  c1\n"));
        assert!(out.ends_with(b"9  c8\n10  c9\n11  c10\n12  c11\n"));
        assert_eq!(out.iter().filter(|b| **b == b'\n').count(), 12);
        // 空行也占一号；不是 UTF-8 的字节原样透传。
        assert_eq!(history_output(&[Vec::new()]), (b"1  \n".to_vec(), 0));
        assert_eq!(history_output(&[b"\xff\xfe".to_vec()]), (b"1  \xff\xfe\n".to_vec(), 0));
    }
}
