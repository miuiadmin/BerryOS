//! BerryOS API Level 1 官方应用开发套件（`berry-sdk`）。
//!
//! 为应用提供零 `unsafe`、零 `berry-sys`、零 `FRAME_VA` 的安全开发抽象：
//! - `app`: `app_entry!` 入口宏、`AppContext` 与 `argv[0]` 契约自检；
//! - `metrics`: 跨形态 `WindowMetrics`、`ShellKind` 与统一四档断点 `SizeClass`；
//! - `storage`: 基于 `berry-fsclient` 单源门面的受控 `Storage` 读写；
//! - `window`: 基于 `berry-appwin` 的铺到边窗口与安全区封装；
//! - `gui`: GUI 运行时收编（ui-sdk 设计第七节）——窗内坐标帧视图、已解码输入、送帧相位；
//! - `ui`: 再导出 `berry_ui::sdk` 冻结组件接口。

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

/// 目录与元数据只读门面（文件浏览器等受控 fs 应用）：`berry-fsclient` 的列目录 /
/// `stat` / `statfs` 原语与礼物句柄访问器；文件读写仍走 [`storage::Storage`] 门面。
pub mod fsdir {
    pub use berry_fsclient::{
        readdir_each, resolve_path, stat, statfs, FsErr, Statfs, NAME_MAX, PATH_DEPTH_MAX,
        PATH_MAX, RPC_BUF, TYPE_DIR,
    };

    /// 本进程 fs 礼物句柄（`0` = 未授权）。
    #[cfg(target_env = "musl")]
    pub fn fs_handle() -> u32 {
        berry_libc::io::fs_h()
    }

    /// 本进程 fs 礼物句柄（host 占位 `0`）。
    #[cfg(not(target_env = "musl"))]
    pub fn fs_handle() -> u32 {
        0
    }
}

/// 子进程与通道原语收口（musl 设备侧）：spawn / 管道 / 句柄终止等原子积木。
#[cfg(target_env = "musl")]
pub mod process;

/// 常驻不退出（`fail` 收口用：设备侧 park，进程被 svcmgr 监督）。
#[cfg(target_env = "musl")]
pub fn park() -> ! {
    berry_libc::park()
}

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

pub use app::{AppContext, CRT0_ANCHOR};
#[cfg(feature = "ui")]
pub use gui::{
    classify_event, clip_area, AppConfig, Area, BandRect, FontPolicy, FramePass, FrameView,
    InputItem, Phase, PhaseError, PresentSeq, SharedPixels, WaitArm, WaitSource, wait_source_for,
};
#[cfg(all(feature = "ui", target_env = "musl"))]
pub use gui::session::{BeginPresent, FramePoll, FramePresent, Gui, GuiError, UiSession, VoteHint};
#[cfg(feature = "ui")]
pub use metrics::{SafeInsets, ShellKind, SizeClass, WindowMetrics};
pub use storage::{FsErr, Storage, StorageErr};
#[cfg(feature = "ui")]
pub use window::{
    checked_framebuffer_stride_bytes, clamp_rect_to_bounds, framebuffer_stride_bytes, AppWindow,
    FrameCycle, Rect, RenderConfig, WindowConfig, WindowError,
};
