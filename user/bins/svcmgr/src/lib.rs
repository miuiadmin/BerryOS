//! svcmgr 的纯函数面（GUI 根修第二轮后半补刀 SX-3 起有——host 单测腿）。
//!
//! svcmgr 本体是 `no_std` 平像（`src/main.rs`：`#![no_main]`，全篇经 berry_sys
//! 直调内核），host 上编不出来、也就一直没有单测面。可测的纯逻辑放进本 lib：
//! bin 经 `use svcmgr::…` 消费（同包 lib 加 bin，devmgr 先例），host 上
//! `cargo test --lib --manifest-path user/bins/svcmgr/Cargo.toml --target <host>`
//! 只建 lib 跑单测（build.rs 的链接脚本旗只对 none target 发射——berry-verify
//! 先例）。平像体积：user 工作区 `lto = true`，lib 代码在 bin 里就地展开，不添
//! 跨 crate 调用（余量读数见车道报告）。

#![cfg_attr(not(test), no_std)]

pub mod admission;
pub mod app_reload;
pub mod apptail;
pub mod block_probe;
pub mod dpgyield;
pub mod desktop_control;
pub mod desktop_tx;
pub mod fontgift;
pub mod fs_gifts;
pub mod fs_watch;
pub mod product_ready;
pub mod sigproto;
pub mod version;
pub mod wakehints;
pub mod warm_slot;

/// Preload gate shared by the GUI arm.  The boot framebuffer probe is the
/// svcmgr-side source for the receipt's S0/no-screen bit before child process
/// self handles exist; any nonzero projected screen tier is eligible.
pub mod gui_policy {
    pub const fn gui_preload_allowed(screen_tier: u8) -> bool {
        screen_tier >= 1 && screen_tier <= 4
    }

    #[cfg(test)]
    mod tests {
        use super::gui_preload_allowed;

        #[test]
        fn no_screen_preload_gate_is_closed() {
            assert!(!gui_preload_allowed(0));
            assert!(gui_preload_allowed(1));
            assert!(gui_preload_allowed(4));
            assert!(!gui_preload_allowed(5));
        }
    }
}
