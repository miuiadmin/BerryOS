//! 开机画面字模单源。物理文件仍是 `kernel/src/splash_logo.rs` 与 `kernel/src/splash_pct.rs`
//! （`tools/gen_splash_logo.py`、`tools/gen_splash_pct.py` 产线维护、带漂移守卫），这里按路径
//! 引入同一份源码，BerryBoot、guifbd 与内核同吃——不复制、不双写。
#![no_std]

#[path = "../../../kernel/src/splash_logo.rs"]
pub mod logo;
#[path = "../../../kernel/src/splash_pct.rs"]
pub mod pct;
