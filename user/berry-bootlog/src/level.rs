//! 级别表（设计稿 design-verbose-plumbing-v2 §3.3 那张表）：五级、判据是行形、
//! 表驱动——表是数据，调表即调口径；host 测试拿串口开机窗回放钉死各级别计数
//! （见 `tests/boot_window.rs`）。
//!
//! 判序：Debug 前缀先于 Svc（`guifbd: F sid=`、`tele: ` 也是小写冒号形）；再
//! Milestone；再 Svc；其余 Info。Warn 不是独立判据，是「大写记号族」行（Milestone
//! 形，或虽没 `ok` 但行首是大写记号的 `DISP fail`、`KERNEL PANIC`）与 Svc 行的
//! 文本里撞到关键词后的升级（「Warn 由文本推出」；设计稿表里 `DISP fail` 是 Warn
//! 例，按它定族）。

/// 五级级别。判别值的序就是「最低显示级别」阈值的序：Debug 最详、Warn 最省，
/// `level >= filter` 的行上屏。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    /// 逐帧、逐表、逐采样的诊断行：`guifbd: F sid=`、`guifbd: tbl `、`PANELARB `、
    /// `SCHED picks`、`[band]`、`tele: `、含制表符（框线 U+2500..=U+257F）的
    /// HEXYL 行。缺省隐藏。
    Debug,
    /// 其余 ASCII 行：`1BerryOS boot`、`DISP defer`、`FB vmo=`、`LAUNCH v=1`、
    /// `STD err ok`、空行。
    Info,
    /// 行首小写服务名冒号（`vblk: …`、`launcher: …`）或 `app <id> `。
    Svc,
    /// 行首大写标记加空格加 ok：`^[A-Z][A-Z0-9]*( [A-Z0-9]+)* ok\b`。
    Milestone,
    /// 大写记号族（Milestone 形或行首大写记号）或 Svc 行文本含 [`WARN_KEYWORDS`]
    /// 之一。显示（本轮与 Info 同色）。
    Warn,
}

/// Debug 级的行首前缀（表驱动）。
pub const DEBUG_PREFIXES: [&[u8]; 6] = [
    b"guifbd: F sid=",
    b"guifbd: tbl ",
    b"PANELARB ",
    b"SCHED picks",
    b"[band]",
    b"tele: ",
];

/// Warn 关键词（表驱动）：在 Milestone 与 Svc 行的文本里找子串。
pub const WARN_KEYWORDS: [&[u8]; 6] = [b"fail", b"bad", b"error", b"panic", b"deferred", b"absent"];

/// 制表符（框线）码区 U+2500..=U+257F：含其一的行归 Debug（HEXYL 自检输出）。
pub const BOX_DRAWING: (u32, u32) = (0x2500, 0x257F);

/// 给一行已解码的码点判级。
pub fn classify(cps: &[u32]) -> Level {
    if is_debug(cps) {
        return Level::Debug;
    }
    if is_milestone(cps) {
        return warn_if(cps, Level::Milestone);
    }
    if is_svc(cps) {
        return warn_if(cps, Level::Svc);
    }
    if is_marker_start(cps) {
        // 大写记号开头但没 `ok`：撞到关键词才升 Warn，否则仍是 Info（`DISP defer`）。
        return warn_if(cps, Level::Info);
    }
    Level::Info
}

fn warn_if(cps: &[u32], base: Level) -> Level {
    if has_warn_word(cps) { Level::Warn } else { base }
}

/// 行首是大写记号族的开头（`^[A-Z]`；没 `ok` 的 `DISP fail`、`KERNEL PANIC` 也算）。
pub fn is_marker_start(cps: &[u32]) -> bool {
    !cps.is_empty() && is_upper(cps[0])
}

/// Debug 判据：行首前缀命中其一，或含框线码点。
pub fn is_debug(cps: &[u32]) -> bool {
    for p in DEBUG_PREFIXES.iter() {
        if starts_with(cps, p) {
            return true;
        }
    }
    cps.iter().any(|&c| (BOX_DRAWING.0..=BOX_DRAWING.1).contains(&c))
}

/// Milestone 判据：`^[A-Z][A-Z0-9]*( [A-Z0-9]+)* ok\b`——大写记号（单空格分
/// 隔的大写字母数字段）后接空格加 `ok`，`ok` 后是词边界（行尾或非字母数字下划线）。
pub fn is_milestone(cps: &[u32]) -> bool {
    let n = cps.len();
    if n == 0 || !is_upper(cps[0]) {
        return false;
    }
    let mut i = 1;
    while i < n && is_upper_digit(cps[i]) {
        i += 1;
    }
    loop {
        if i + 1 < n && cps[i] == b' ' as u32 && is_upper_digit(cps[i + 1]) {
            i += 1;
            while i < n && is_upper_digit(cps[i]) {
                i += 1;
            }
        } else {
            break;
        }
    }
    // " ok"
    if i + 2 < n && cps[i] == b' ' as u32 && cps[i + 1] == b'o' as u32 && cps[i + 2] == b'k' as u32 {
        let after = i + 3;
        after == n || !is_word(cps[after])
    } else {
        false
    }
}

/// Svc 判据：`^[a-z][a-z0-9-]*: ` 或 `^app <id> `（id 是非空的非空白串，后接空格）。
pub fn is_svc(cps: &[u32]) -> bool {
    service_name(cps).is_some() || is_app_line(cps)
}

/// 行首 `name:` 的 `name`（`^[a-z][a-z0-9-]*`），没有返回 `None`。心跳的「最近
/// 服务」取自这里。
pub fn service_name(cps: &[u32]) -> Option<&[u32]> {
    let n = cps.len();
    if n < 3 || !is_lower(cps[0]) {
        return None;
    }
    let mut i = 1;
    while i < n && (is_lower(cps[i]) || (b'0' as u32..=b'9' as u32).contains(&cps[i]) || cps[i] == b'-' as u32) {
        i += 1;
    }
    if i + 1 < n && cps[i] == b':' as u32 && cps[i + 1] == b' ' as u32 {
        Some(&cps[..i])
    } else {
        None
    }
}

/// `^app <id> `：id 非空、不含空白、后接空格。
pub fn is_app_line(cps: &[u32]) -> bool {
    if !starts_with(cps, b"app ") || cps.len() <= 4 || cps[4] == b' ' as u32 {
        return false;
    }
    let mut j = 4;
    while j < cps.len() && cps[j] != b' ' as u32 {
        j += 1;
    }
    j < cps.len()
}

/// Warn 关键词子串命中（ASCII 不分大小写——`KERNEL PANIC`、`DISP FAIL` 也要抓）。
pub fn has_warn_word(cps: &[u32]) -> bool {
    for kw in WARN_KEYWORDS.iter() {
        if contains_ci(cps, kw) {
            return true;
        }
    }
    false
}

#[inline]
fn is_upper(c: u32) -> bool {
    (b'A' as u32..=b'Z' as u32).contains(&c)
}

#[inline]
fn is_upper_digit(c: u32) -> bool {
    is_upper(c) || (b'0' as u32..=b'9' as u32).contains(&c)
}

#[inline]
fn is_lower(c: u32) -> bool {
    (b'a' as u32..=b'z' as u32).contains(&c)
}

#[inline]
fn is_word(c: u32) -> bool {
    is_upper_digit(c) || is_lower(c) || c == b'_' as u32
}

/// ASCII 字节前缀对码点串的前缀比较。
pub fn starts_with(cps: &[u32], prefix: &[u8]) -> bool {
    cps.len() >= prefix.len()
        && cps.iter().zip(prefix.iter()).all(|(&c, &p)| c == p as u32)
}

fn contains_ci(cps: &[u32], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    if cps.len() < needle.len() {
        return false;
    }
    let lower = |c: u32| if is_upper(c) { c + 32 } else { c };
    (0..=cps.len() - needle.len())
        .any(|i| cps[i..i + needle.len()].iter().zip(needle.iter()).all(|(&c, &p)| lower(c) == lower(p as u32)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cps(s: &str) -> alloc::vec::Vec<u32> {
        s.chars().map(|c| c as u32).collect()
    }

    fn lv(s: &str) -> Level {
        classify(&cps(s))
    }

    fn assert_level(s: &str, l: Level) {
        assert_eq!(lv(s), l, "{s:?}");
    }

    /// Milestone 正面：单记号、双记号、`ok` 后接冒号与字段。
    #[test]
    fn milestone_shapes() {
        for s in ["KVA ok", "ROOTFS ok src=handoff bytes=1", "F FAST ok", "K BLOCK ok", "LAUNCH ok"] {
            assert_level(s, Level::Milestone);
        }
        // `ok:` 与 `ok=` 是词边界。
        assert_level("STD ok: sum=5050", Level::Milestone);
        assert_level("J AIDEMO ok: rt1=131", Level::Milestone);
        // 词边界否定：`okay` 不是 ok。
        assert_level("KVA okay", Level::Info);
        // 小写开头不是 Milestone。
        assert_level("kva ok", Level::Info);
        // 记号里不许点、下划线、双空格（设计稿正则的严格形）。
        assert_level("A.B ok", Level::Info);
        assert_level("A  B ok", Level::Info);
        // 空 `ok` 与数字开头都不是 Milestone（正则首字 `^[A-Z]`）。
        assert_level(" ok", Level::Info);
        assert_level("0 ok", Level::Info);
        assert_level("123 ok", Level::Info);
        assert_level("1A ok", Level::Info);
        assert_level("1 ok fail", Level::Info);
        assert_level("A1 ok", Level::Milestone);
    }

    /// Svc 正面与反面。
    #[test]
    fn svc_shapes() {
        for s in ["vblk: up", "gui-wmd: win +id=1", "launcher: route on", "eco: app X it 04", "app apptomb up c=0"] {
            assert_level(s, Level::Svc);
        }
        for s in ["APP X gui", "app", "app  two", "VBLK ok", "1BerryOS boot"] {
            assert_ne!(lv(s), Level::Svc, "{s:?}");
        }
        // 冒号后无空格不是服务行。
        assert_level("vblk:up", Level::Info);
    }

    /// Debug 前缀先于 Svc（小写冒号形）。
    #[test]
    fn debug_prefixes_beat_svc() {
        assert_level("guifbd: F sid=0 cls=AppCompat", Level::Debug);
        assert_level("guifbd: tbl v=a1000001 n=0", Level::Debug);
        assert_level("tele: sw total=288", Level::Debug);
        assert_level("PANELARB stop", Level::Debug);
        assert_level("SCHED picks i:UNSPEC=271", Level::Debug);
        assert_level("[band] it_driver intent=2", Level::Debug);
        // 同服务名的非逐帧行仍是 Svc。
        assert_level("guifbd: p2 squash token=22", Level::Svc);
    }

    /// 框线码点整行归 Debug；`→`、`✓` 不是框线。
    #[test]
    fn box_drawing_is_debug() {
        let mut v = cps("a");
        v.push(0x2500);
        assert_eq!(classify(&v), Level::Debug);
        let mut v = cps("devmgr: gpu ");
        v.push(0x2192);
        v.push(0x2713);
        assert_eq!(classify(&v), Level::Svc);
    }

    /// Warn 升级：Milestone、Svc、大写记号族（含没 ok 的 DISP fail / KERNEL PANIC）；
    /// Info 与 Debug 不升。
    #[test]
    fn warn_upgrade() {
        assert_level("DISP fail 1088x1920", Level::Warn);
        assert_level("KERNEL PANIC at cpu0", Level::Warn);
        assert_level("vnet: net absent deviceless", Level::Warn);
        assert_level("app APPDEMO gui deferred", Level::Warn);
        assert_level("STD ok: sum=5050", Level::Milestone);
        // 设计稿正则的严格形：记号与 ok 之间只许大写记号段，`STD err ok` 落 Info
        // （分类器脚本用的是宽形 `[A-Z0-9 ._-]*`，底数 49 含它；见报告）。
        assert_level("STD err ok", Level::Info);
        assert_level("DISP defer 1088x1920@60", Level::Info);
        assert_level("PSCI susp=0 (EFI handoff)", Level::Info);
        assert_level("error line without prefix", Level::Info);
        assert_level("1BerryOS boot error", Level::Info);
        assert_level("tele: error x", Level::Debug);
    }

    /// 服务名提取（心跳「最近服务」）。
    #[test]
    fn service_name_extract() {
        let v = cps("gui-inputd: wm snapshot");
        let name: alloc::vec::Vec<u8> = service_name(&v).unwrap().iter().map(|&c| c as u8).collect();
        assert_eq!(name, b"gui-inputd");
        assert!(service_name(&cps("app APPDEMO gui deferred")).is_none());
        assert!(service_name(&cps("LAUNCH ok")).is_none());
        assert!(service_name(&cps("")).is_none());
    }

    /// 行尾截断、行尾空白不得越界；整行恰是关键词（与关键词等长）也要升 Warn。
    /// （对拍存活分诊补钉：这些边界的下标判据此前一条没测。）
    #[test]
    fn line_end_boundaries_and_bare_keywords() {
        // 记号扫描停在行尾（"KVA"）、行尾空白（"KVA "、`A 1 `）、关键词只到了一半
        //（"KVA o"）、服务名后的冒号就是行尾（"vblk:"）、app 行的 id 后面没有空格
        //（"app X"）——都是 Info。
        for s in ["KVA", "KVA ", "A 1 ", "KVA o", "vblk:", "app X"] {
            assert_level(s, Level::Info);
        }
        let name_of = |s: &str| service_name(&cps(s)).map(|n| n.to_vec());
        assert_eq!(name_of("vblk:"), None, "冒号后没有空格");
        assert_eq!(name_of("vblk: "), Some(cps("vblk")), "冒号后恰一个空格也是服务行");
        assert_eq!(name_of("a: "), Some(cps("a")), "最短的服务行恰 3 个码点");
        // app 行：id 之后必须还有空格；"app "、行尾没有空格的 "app X" 都不是。
        assert!(!is_app_line(&cps("app ")));
        assert!(!is_app_line(&cps("app X")));
        assert!(is_app_line(&cps("app X ")));
        assert_level("app X ", Level::Svc);
        // 整行恰是关键词：大写记号族照样升 Warn。
        for s in ["FAIL", "BAD", "ERROR", "PANIC", "DEFERRED", "ABSENT"] {
            assert_level(s, Level::Warn);
        }
    }
}
