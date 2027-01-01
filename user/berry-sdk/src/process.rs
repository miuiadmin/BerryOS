//! `process`——子进程与通道原语的 SDK 收口（只编 Linux/musl 目标）。
//!
//! 把 `berry-exec` 的 spawn / 管道能力与 `berry-sys` 的句柄、通道、终止原语收成应用可以
//! 自由组合的原子积木；应用不必直接依赖 `berry-exec` / `berry-sys` / `berry-libc`：
//! - [`channel_pair`] / [`spawn_rootfs_elf`] / [`cpio_find`] / [`ChildHandles`] / [`SpawnSpec`]
//! - [`probe_send`] / [`recv_once`] / [`send_blocking`]：通道非阻塞探测与阻塞收发
//! - [`poll_signal`] / [`terminate`] / [`close`] / [`dup_child_fs_gifts`]：句柄与生命周期
//!
//! 这些积木不绑定 `UiSession`：常规 GUI 应用用 [`crate::gui::session::UiSession::wait_with`]
//! 把它们接入主循环；无界面进程也可以独立组合。

use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_handle_duplicate, berry_object_wait_one, berry_process_terminate, BERRY_ERR_AGAIN,
    BERRY_ERR_BUSY, BERRY_ERR_TIMEDOUT, CLOCK_MONOTONIC, RIGHT_DUPLICATE, RIGHT_READ, RIGHT_RECV,
    RIGHT_SEND, RIGHT_TRANSFER,
};

pub use berry_exec::{channel_pair, cpio_find, spawn_rootfs_elf, ChildHandles, SpawnSpec};
pub use berry_sys::{Handle, SIGNAL_READABLE, SIGNAL_TERMINATED, SIGNAL_WRITABLE};

/// 通道非阻塞单发结果（满队是正常背压，不是断链）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendProbe {
    /// 已入队。
    Sent,
    /// 通道满（`-EBUSY`，背压）：调用方应转入本地保序缓冲或稍后重发。
    Full,
    /// 通道坏 / 对端失效：调用方进入死分诊。
    LinkErr,
}

/// 非阻塞单发一帧（不携带句柄）：`0` → [`SendProbe::Sent`]；`-EBUSY` → [`SendProbe::Full`]；
/// 其余 → [`SendProbe::LinkErr`]。
pub fn probe_send(h: Handle, bytes: &[u8]) -> SendProbe {
    let s = berry_channel_send(h, bytes.as_ptr(), bytes.len(), core::ptr::null(), 0);
    if s == 0 {
        SendProbe::Sent
    } else if s == BERRY_ERR_BUSY {
        SendProbe::Full
    } else {
        SendProbe::LinkErr
    }
}

/// 非阻塞收一帧结果。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecvOutcome {
    /// 收到一帧，长度 `len`；`len == 0` 表示对端已发零长 EOF（通道收口约定）。
    Message { len: usize },
    /// 队列空（`-EAGAIN`）。
    Again,
    /// 通道错（内核状态码）。
    Err(i32),
}

/// 非阻塞收一帧（不取随行句柄）。
pub fn recv_once(h: Handle, buf: &mut [u8]) -> RecvOutcome {
    let mut nb = buf.len();
    let mut nh = 0usize;
    let s = berry_channel_recv(h, buf.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh);
    if s == 0 {
        RecvOutcome::Message { len: nb }
    } else if s == BERRY_ERR_AGAIN {
        RecvOutcome::Again
    } else {
        RecvOutcome::Err(s)
    }
}

/// 阻塞发送一帧（不带句柄）：满队等 `WRITABLE` 到 `cap_ns`（重臂公平排队）。
pub fn send_blocking(h: Handle, bytes: &[u8], cap_ns: u64) -> Result<(), i32> {
    let mut deadline = 0u64;
    loop {
        let s = berry_channel_send(h, bytes.as_ptr(), bytes.len(), core::ptr::null(), 0);
        if s == 0 {
            return Ok(());
        }
        if s != BERRY_ERR_BUSY {
            return Err(s);
        }
        if deadline == 0 {
            deadline = mono_now() + cap_ns;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_WRITABLE, deadline, &mut obs) != 0 {
            return Err(BERRY_ERR_TIMEDOUT);
        }
        deadline = 0;
    }
}

/// 句柄上的信号是否已经置位（非阻塞 poll：`deadline = 0`）。
pub fn poll_signal(h: Handle, signal: u64) -> bool {
    let mut obs = 0u64;
    berry_object_wait_one(h, signal, 0, &mut obs) == 0
}

/// 终止进程（强杀；返回内核状态码：0 已杀、`-37` 已退等）。
pub fn terminate(h: Handle, code: i32) -> i32 {
    berry_process_terminate(h, code)
}

/// 关闭句柄；成功返 `true`。
pub fn close(h: Handle) -> bool {
    berry_handle_close(h) == 0
}

/// 本进程的 rootfs VMO 句柄（0 = 未交付；`cpio_find` / `spawn_rootfs_elf` 用）。
pub fn rootfs_handle() -> Handle {
    berry_libc::io::rootfs_h()
}

/// 本进程的 fs 服务通道句柄（0 = 未交付）。
pub fn fs_handle() -> Handle {
    berry_libc::io::fs_h()
}

fn dup_with(src: Handle, rights: u64) -> Option<Handle> {
    if src == 0 {
        return None;
    }
    let mut out: Handle = 0;
    if berry_handle_duplicate(src, rights, &mut out) != 0 || out == 0 {
        return None;
    }
    Some(out)
}

/// 复制本进程的 rootfs VMO 句柄给子进程（`READ | TRANSFER | DUPLICATE`——子可再转授）。
pub fn dup_rootfs_for_child() -> Option<Handle> {
    dup_with(berry_libc::io::rootfs_h(), RIGHT_READ | RIGHT_TRANSFER | RIGHT_DUPLICATE)
}

/// 复制本进程的 fs 通道句柄给子进程（`SEND | RECV | TRANSFER | DUPLICATE`）。
pub fn dup_fs_for_child() -> Option<Handle> {
    dup_with(
        berry_libc::io::fs_h(),
        RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE,
    )
}

/// 一次复制 rootfs + fs 两枚子进程礼物；任一失败清理已得句柄并返 `None`。
pub fn dup_child_fs_gifts() -> Option<(Handle, Handle)> {
    let rootfs = dup_rootfs_for_child();
    let fs = dup_fs_for_child();
    match (rootfs, fs) {
        (Some(r), Some(f)) => Some((r, f)),
        (r, f) => {
            if let Some(h) = r {
                let _ = close(h);
            }
            if let Some(h) = f {
                let _ = close(h);
            }
            None
        }
    }
}

fn mono_now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        return 0;
    }
    t
}
