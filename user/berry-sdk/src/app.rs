//! 应用入口与上下文（消除 `CRT0_SEED` 样板、统一 `argv0` 校验与退出语义）。

/// 触发 `berry-libc` 的 `crt0` 锚点符号链接（由 `app_entry!` 宏自动引用，应用零手写）。
#[cfg(target_env = "musl")]
pub const CRT0_ANCHOR: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

#[cfg(not(target_env = "musl"))]
pub unsafe extern "C" fn host_crt0_stub() {}

#[cfg(not(target_env = "musl"))]
pub const CRT0_ANCHOR: unsafe extern "C" fn() = host_crt0_stub;

/// 运行期应用上下文。
pub struct AppContext {
    entry: &'static str,
}

impl AppContext {
    pub fn new(entry: &'static str) -> Self {
        Self { entry }
    }

    /// 获取本应用的 manifest `entry` 契约名（例如 `"bin/myapp"`）。
    pub fn entry(&self) -> &'static str {
        self.entry
    }

    /// 校验 spawn `argv[0]` 是否与 manifest `entry` 严格一致。
    pub fn verify_argv0(&self) -> bool {
        verify_argv0_against(std::env::args().next().as_deref(), self.entry)
    }

    /// 访问受控文件存储门面。
    pub fn storage(&self) -> crate::storage::Storage {
        crate::storage::Storage
    }
}

/// 纯函数 `argv[0]` 校验器（可宿主单测）。
pub fn verify_argv0_against(arg0: Option<&str>, expected_entry: &str) -> bool {
    arg0 == Some(expected_entry)
}

/// 锁定 EL0 `svc #0` 合法入口至 `berry-sys` 单源跳板（仅目标 Linux/musl 态生效）。
pub fn lock_svc_trampoline() -> i32 {
    #[cfg(target_env = "musl")]
    {
        berry_sys::berry_lock_svc_trampoline()
    }
    #[cfg(not(target_env = "musl"))]
    {
        0
    }
}

/// 声明 BerryOS 应用标准入口（自动嵌入 `CRT0_SEED`、锁定 `svc` 跳板、校验 `argv[0]` 并转为 `ExitCode`）。
/// 锁定失败时直接返回 `ExitCode::FAILURE`，不求值 `entry`，也不调用 `handler`。
#[macro_export]
macro_rules! app_entry {
    ($entry:expr, $handler:path) => {
        #[used]
        static _BERRY_SDK_CRT0_SEED: unsafe extern "C" fn() = $crate::app::CRT0_ANCHOR;

        fn __berry_sdk_after_lock(
            status: i32,
            run: impl ::core::ops::FnOnce() -> ::std::process::ExitCode,
        ) -> ::std::process::ExitCode {
            if status != 0 {
                return ::std::process::ExitCode::FAILURE;
            }
            run()
        }

        fn main() -> ::std::process::ExitCode {
            __berry_sdk_after_lock($crate::app::lock_svc_trampoline(), || {
                let ctx = $crate::app::AppContext::new($entry);
                assert!(
                    ctx.verify_argv0(),
                    "argv0 mismatch: expected manifest entry {}",
                    ctx.entry()
                );
                $handler(&ctx)
            })
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv0_contract_verification() {
        assert!(verify_argv0_against(Some("bin/demo"), "bin/demo"));
        assert!(!verify_argv0_against(Some("demo"), "bin/demo"));
        assert!(!verify_argv0_against(None, "bin/demo"));
    }

    #[test]
    fn app_context_exposes_entry() {
        let ctx = AppContext::new("bin/notes");
        assert_eq!(ctx.entry(), "bin/notes");
    }
}

#[cfg(all(test, not(target_env = "musl")))]
mod entry_tests {
    use super::AppContext;
    use std::process::ExitCode;
    use std::sync::LazyLock;

    static ARGV0: LazyLock<String> = LazyLock::new(|| std::env::args().next().unwrap());
    app_entry!(ARGV0.as_str(), handler);

    fn handler(ctx: &AppContext) -> ExitCode {
        assert_eq!(ctx.entry(), ARGV0.as_str());
        ExitCode::from(42)
    }

    #[test]
    fn nonzero_lock_status_skips_app() {
        // 只测宏展开的私有分支，不替换宿主或目标平台的锁定实现。
        for status in [berry_sys::BERRY_ERR_ACCESS_DENIED, 1] {
            let code = __berry_sdk_after_lock(status, || panic!("app ran after lock failure"));
            assert_eq!(code, ExitCode::FAILURE);
        }
    }

    #[test]
    fn successful_lock_preserves_handler_exit_code() {
        assert_eq!(main(), ExitCode::from(42));
    }

    #[test]
    #[should_panic(expected = "argv0 mismatch: expected manifest entry bin/other")]
    fn successful_lock_still_checks_argv0() {
        app_entry!("bin/other", handler);
        let _ = main();
    }
}
