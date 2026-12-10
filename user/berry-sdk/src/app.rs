//! 应用入口与上下文（消除 `CRT0_SEED` 样板、统一 `argv0` 校验与退出语义）。

/// 触发 `berry-libc` 的 `crt0` 锚点符号链接（由 `app_entry!` 宏自动引用，应用零手写）。
#[cfg(target_os = "linux")]
pub const CRT0_ANCHOR: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

#[cfg(not(target_os = "linux"))]
pub unsafe extern "C" fn host_crt0_stub() {}

#[cfg(not(target_os = "linux"))]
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
    #[cfg(target_os = "linux")]
    {
        berry_sys::berry_lock_svc_trampoline()
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

/// 声明 BerryOS 应用标准入口（自动嵌入 `CRT0_SEED`、锁定 `svc` 跳板、校验 `argv[0]` 并转为 `ExitCode`）。
#[macro_export]
macro_rules! app_entry {
    ($entry:expr, $handler:path) => {
        #[used]
        static _BERRY_SDK_CRT0_SEED: unsafe extern "C" fn() = $crate::app::CRT0_ANCHOR;

        fn main() -> ::std::process::ExitCode {
            let _ = $crate::app::lock_svc_trampoline();
            let ctx = $crate::app::AppContext::new($entry);
            assert!(
                ctx.verify_argv0(),
                "argv0 mismatch: expected manifest entry {}",
                $entry
            );
            $handler(&ctx)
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
