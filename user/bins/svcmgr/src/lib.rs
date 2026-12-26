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
