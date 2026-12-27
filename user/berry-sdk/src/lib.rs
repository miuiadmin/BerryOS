//! BerryOS API Level 1 官方应用开发套件（`berry-sdk`）。
//!
//! 为应用提供零 `unsafe`、零 `berry-sys`、零 `FRAME_VA` 的安全开发抽象：
//! - `app`: `app_entry!` 入口宏、`AppContext` 与 `argv[0]` 契约自检；
//! - `metrics`: 跨形态 `WindowMetrics`、`ShellKind` 与统一四档断点 `SizeClass`；
//! - `storage`: 基于 `berry-fsclient` 单源门面的受控 `Storage` 读写；
//! - `window`: 基于 `berry-appwin` 的铺到边窗口与安全区封装；
//! - `gui`: GUI 运行时收编（ui-sdk 设计第七节）——窗内坐标帧视图、已解码输入、送帧相位；
//! - `ui`: 再导出 `berry_ui::sdk` 冻结组件接口。

extern crate alloc;

pub mod app;
#[cfg(feature = "ui")]
pub mod gui;
#[cfg(feature = "ui")]
pub mod metrics;
#[cfg(feature = "ui")]
pub mod window_migration;
pub mod storage;
#[cfg(feature = "ui")]
pub mod window;
#[cfg(feature = "ui")]
pub mod reload;

/// 应用生命周期与状态保存门面（`lifecycle_poll` / `state_restore` / `state_save`）。
#[cfg(target_env = "musl")]
pub mod lifecycle {
    pub use berry_libc::lifecycle::*;
}

/// 冻结的 BerryUI SDK 公开门面。
#[cfg(feature = "ui")]
pub mod ui {
    pub use berry_ui::sdk::*;
}
pub mod time;

pub use app::{AppContext, CRT0_ANCHOR};
#[cfg(feature = "ui")]
pub use gui::{classify_event, clip_area, Area, FrameView, InputItem, Phase, PhaseError, PresentSeq, SharedPixels};
#[cfg(all(feature = "ui", target_env = "musl"))]
pub use gui::session::{Gui, GuiError, VoteHint};
#[cfg(feature = "ui")]
pub use metrics::{SafeInsets, ShellKind, SizeClass, WindowMetrics};
pub use storage::{FsErr, Storage, StorageErr};
pub use time::{elapsed_ns, monotonic, uptime_ns, Instant};
#[cfg(feature = "ui")]
pub use window::{
    checked_framebuffer_stride_bytes, clamp_rect_to_bounds, framebuffer_stride_bytes, AppWindow,
    FrameCycle, Rect, RenderConfig, WindowConfig, WindowError,
};
#[cfg(feature = "ui")]
pub use reload::{AppReloadSession, ReloadError, TreeError, TypedKind, TypedNode, TypedTree};
