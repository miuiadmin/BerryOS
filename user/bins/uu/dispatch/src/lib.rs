//! uubox-dispatch —— uubox 多入口盒的纯分派核（零依赖、宿主可测）。
//!
//! 单源维护 23 个 GNU coreutils 入口名表（字典序）与调用意图解析：
//! - 经符号链接名拉起（`bin/ls` / `/bin/ls` / `ls`）→ [`Action::AppletDirect`]；
//! - 经盒本名拉起（`uubox <applet> ...`）→ [`Action::AppletSub`]；
//! - 盒级元命令：`--list` / `--list-json` / `--version` / `-V` / `--help` / `-h`；
//! - 裸 `uubox` → [`Action::Usage`]（exit 2）；未知入口 → [`Action::Unknown`]（exit 127）。

/// 盒本名：rootfs 条目名 `bin/uubox` 的末段。
pub const SELF_NAME: &str = "uubox";

/// 23 个在册入口（严格字典序——`binary_search` 与 `--list` 依赖此序；与
/// `tools/rootfs-manifest.toml` 的 `[symlinks]` 及 `uubox/src/main.rs` 逐项同源）。
pub const APPLETS: &[&str] = &[
    "cat",
    "cp",
    "cut",
    "date",
    "df",
    "du",
    "echo",
    "env",
    "false",
    "head",
    "ls",
    "mkdir",
    "mv",
    "pwd",
    "rm",
    "rmdir",
    "sort",
    "tail",
    "touch",
    "tr",
    "true",
    "uniq",
    "wc",
];

/// 调用解析结果（纯数据）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action<'a> {
    /// 经符号链接名直接调入（保留原始 argv[0]）。
    AppletDirect(&'a str),
    /// 经 `uubox <applet> [args...]` 调入（跳过 argv[0]，以 `<applet>` 作新 argv[0]）。
    AppletSub(&'a str),
    /// `uubox --list`
    List,
    /// `uubox --list-json`
    ListJson,
    /// `uubox --version` / `-V`
    Version,
    /// `uubox --help` / `-h`
    Help,
    /// 裸 `uubox`（缺参数，exit 2）
    Usage,
    /// 未知入口名（exit 127）
    Unknown(&'a str),
}

/// 剥离路径前缀取末段（`bin/ls` / `/bin/ls` → `ls`）。
#[inline]
pub fn basename(raw: &str) -> &str {
    raw.rsplit('/').next().unwrap_or("")
}

/// 是否为在册入口（字典序二分查找）。
#[inline]
pub fn is_applet(name: &str) -> bool {
    APPLETS.binary_search(&name).is_ok()
}

/// 纯函数解析调用意图：`argv0` + 可选 `argv1` → [`Action`]。
pub fn resolve_action<'a>(argv0: &'a str, argv1: Option<&'a str>) -> Action<'a> {
    let invoked = basename(argv0);
    if invoked != SELF_NAME {
        if is_applet(invoked) {
            return Action::AppletDirect(invoked);
        }
        return Action::Unknown(invoked);
    }
    match argv1 {
        None | Some("") => Action::Usage,
        Some("--list") => Action::List,
        Some("--list-json") => Action::ListJson,
        Some("--version" | "-V") => Action::Version,
        Some("--help" | "-h") => Action::Help,
        Some(sub) if is_applet(sub) => Action::AppletSub(sub),
        Some(sub) => Action::Unknown(sub),
    }
}

/// 机器可读 JSON 清单（零外部依赖、确定性输出——AI 友好化）。
pub fn format_list_json(version: &str) -> String {
    let mut s = format!(
        "{{\"name\":\"{SELF_NAME}\",\"version\":\"{version}\",\"upstream\":\"uutils 0.12.0\",\"count\":{},\"applets\":[",
        APPLETS.len()
    );
    for (i, name) in APPLETS.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        s.push('"');
        s.push_str(name);
        s.push('"');
    }
    s.push_str("]}");
    s
}

/// 编译期常值字节串相等（供盒本体 `const assert` 钉死两处入口名表零漂移）。
pub const fn eq_bytes(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// 编译期校验调用方展开的入口名数组与 [`APPLETS`] 逐项恒等。
pub const fn table_matches(other: &[&str]) -> bool {
    if other.len() != APPLETS.len() {
        return false;
    }
    let mut i = 0;
    while i < APPLETS.len() {
        if !eq_bytes(other[i].as_bytes(), APPLETS[i].as_bytes()) {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applets_sorted_unique_and_exact_count() {
        assert_eq!(APPLETS.len(), 23, "uutils 家族 23 入口");
        for w in APPLETS.windows(2) {
            assert!(w[0] < w[1], "APPLETS 须严格字典序（binary_search 依赖）：{:?}", w);
        }
        assert!(table_matches(APPLETS));
        assert!(!table_matches(&["cat"]));
    }

    #[test]
    fn resolve_direct_sub_and_meta_actions() {
        for &a in APPLETS {
            let p1 = format!("bin/{a}");
            let p2 = format!("/bin/{a}");
            assert_eq!(resolve_action(&p1, Some("-h")), Action::AppletDirect(a));
            assert_eq!(resolve_action(&p2, None), Action::AppletDirect(a));
            assert_eq!(resolve_action(a, None), Action::AppletDirect(a));
            assert_eq!(resolve_action("bin/uubox", Some(a)), Action::AppletSub(a));
        }
        assert_eq!(resolve_action("bin/uubox", None), Action::Usage);
        assert_eq!(resolve_action("bin/uubox", Some("")), Action::Usage);
        assert_eq!(resolve_action("bin/uubox", Some("--list")), Action::List);
        assert_eq!(resolve_action("bin/uubox", Some("--list-json")), Action::ListJson);
        assert_eq!(resolve_action("bin/uubox", Some("--version")), Action::Version);
        assert_eq!(resolve_action("bin/uubox", Some("-V")), Action::Version);
        assert_eq!(resolve_action("bin/uubox", Some("--help")), Action::Help);
        assert_eq!(resolve_action("bin/uubox", Some("-h")), Action::Help);
        assert_eq!(resolve_action("bin/uubox", Some("nope")), Action::Unknown("nope"));
        assert_eq!(resolve_action("bin/nope", None), Action::Unknown("nope"));
        assert_eq!(resolve_action("", None), Action::Unknown(""));
    }

    #[test]
    fn list_json_well_formed_and_complete() {
        let j = format_list_json("0.1.0");
        assert!(j.starts_with("{\"name\":\"uubox\",\"version\":\"0.1.0\",\"upstream\":\"uutils 0.12.0\",\"count\":23,\"applets\":["));
        assert!(j.ends_with("]}"));
        for &a in APPLETS {
            assert!(j.contains(&format!("\"{a}\"")), "JSON 缺入口 {a}");
        }
    }
}
