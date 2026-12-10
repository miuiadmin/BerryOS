//! uubox —— uutils coreutils 多入口盒（BusyBox 式，2026-12-03）：一份 ELF 顶
//! 23 个 GNU coreutils 命令（=0.12.0 锁步，MIT，上游逐字不动）。
//!
//! 入口选择看 **argv[0] 的末段**：rootfs 里 `bin/ls`、`bin/cp`……是指向
//! `bin/uubox` 的 POSIX 符号链接条目，壳按链接名拉起、argv[0] 就是那个名。
//! 以 `uubox` 本名被拉起时首个参数选入口（`uubox ls -l`），此时交给上游的
//! argv[0] 换成入口名——上游各 app 把 argv[0] 当程序名印 usage。
//!
//! 判定纯核与入口名表单源在 `uubox-dispatch`（零依赖、宿主 0.3 秒可测）；
//! 本文件编译期 `const assert` 钉死 match 分派臂与 `uubox_dispatch::APPLETS`
//! 逐项同源，杜绝漏接。

use uubox_dispatch::{format_list_json, resolve_action, Action, APPLETS, SELF_NAME};

/// crt0 锚（hexyl 先例）：berry_crt0_anchor 进根集合，crt0 路径不被
/// 链接器扫掉；`#[used]` 防死码消除。仅 BerryOS 目标（musl）链接。
#[cfg(target_os = "linux")]
#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

/// 展开分派函数并在编译期断言名表与 `uubox_dispatch::APPLETS` 逐项同源。
macro_rules! wire_applets {
    ($($name:literal => $util:ident),* $(,)?) => {
        const WIRED_NAMES: &[&str] = &[$($name),*];
        const _: () = assert!(
            uubox_dispatch::table_matches(WIRED_NAMES),
            "uubox wire_applets! 与 uubox_dispatch::APPLETS 不一致"
        );

        fn dispatch(applet: &str, args: impl uucore::Args) -> Option<i32> {
            Some(match applet {
                $($name => $util::uumain(args),)*
                _ => return None,
            })
        }
    };
}

wire_applets! {
    "cat" => uu_cat,
    "cp" => uu_cp,
    "cut" => uu_cut,
    "date" => uu_date,
    "df" => uu_df,
    "du" => uu_du,
    "echo" => uu_echo,
    "env" => uu_env,
    "false" => uu_false,
    "head" => uu_head,
    "ls" => uu_ls,
    "mkdir" => uu_mkdir,
    "mv" => uu_mv,
    "pwd" => uu_pwd,
    "rm" => uu_rm,
    "rmdir" => uu_rmdir,
    "sort" => uu_sort,
    "tail" => uu_tail,
    "touch" => uu_touch,
    "tr" => uu_tr,
    "true" => uu_true,
    "uniq" => uu_uniq,
    "wc" => uu_wc,
}

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let argv0 = args.first().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let argv1 = args.get(1).map(|s| s.to_string_lossy().into_owned());
    match resolve_action(&argv0, argv1.as_deref()) {
        Action::AppletDirect(name) => run_applet(name, args.into_iter()),
        Action::AppletSub(name) => run_applet(name, args.into_iter().skip(1)),
        Action::List => {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            for name in APPLETS {
                let _ = writeln!(out, "{name}");
            }
            let _ = out.flush();
            std::process::exit(0);
        }
        Action::ListJson => {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{}", format_list_json(env!("CARGO_PKG_VERSION")));
            let _ = out.flush();
            std::process::exit(0);
        }
        Action::Version => {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = writeln!(
                out,
                "{SELF_NAME} {} (uutils 0.12.0, {} applets)",
                env!("CARGO_PKG_VERSION"),
                APPLETS.len()
            );
            let _ = out.flush();
            std::process::exit(0);
        }
        Action::Help => {
            use std::io::Write;
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{SELF_NAME}: usage: {SELF_NAME} <applet> [args...]");
            let _ = writeln!(out, "  options: --list | --list-json | --version | --help");
            let _ = writeln!(out, "{}", usage_line());
            let _ = out.flush();
            std::process::exit(0);
        }
        Action::Usage => usage_exit(),
        Action::Unknown(name) => unknown_applet(name),
    }
}

/// 分派并退出：未知入口回 127；调用上游前初始化该入口的嵌入式英文文本束。
fn run_applet(applet: &str, args: impl uucore::Args) -> ! {
    // 直调 uumain 绕过了 `#[uucore::main]` 里的 setup_localization——未初始化时
    // df 表头及各命令 help/error 的 translate! 会原样返回消息 ID。
    let _ = uucore::locale::setup_localization(applet);
    match dispatch(applet, args) {
        Some(code) => std::process::exit(code),
        None => unknown_applet(applet),
    }
}

fn usage_line() -> String {
    format!("{SELF_NAME}: applets: {}", APPLETS.join(" "))
}

/// 不带入口：usage，退出码 2。
fn usage_exit() -> ! {
    use std::io::Write;
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{SELF_NAME}: usage: {SELF_NAME} <applet> [args...]");
    let _ = writeln!(err, "{}", usage_line());
    let _ = err.flush();
    std::process::exit(2);
}

/// 未知入口：127（与壳的 not found 同码）。
fn unknown_applet(applet: &str) -> ! {
    use std::io::Write;
    let mut err = std::io::stderr().lock();
    let _ = writeln!(err, "{SELF_NAME}: {applet}: unknown applet");
    let _ = writeln!(err, "{}", usage_line());
    let _ = err.flush();
    std::process::exit(127);
}
