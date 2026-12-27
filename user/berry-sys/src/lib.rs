//! # berry-sys —— BerryOS raw syscall 绑定（v1 FFI 镜像）
//!
//! ## Overview (for crates.io users)
//!
//! Raw syscall bindings for the [BerryOS](https://github.com/miuiadmin/BerryOS) microkernel — an
//! experimental, aarch64-first research OS. This crate mirrors the frozen
//! v1 syscall ABI: `#[repr(C)]` base types, generated constants (single
//! source: `tools/abi.toml` in the repo), and thin `svc #0` wrappers.
//! The raw layer never panics and never allocates; higher-level runtime
//! lives in berry-libc.
//!
//! Production bindings are AArch64. The x86-guest-exit experiment is cross-link only;
//! not a Linux ABI. Useful only on BerryOS or its
//! QEMU image. Status: experimental (0.1.0) — the API moves with the
//! kernel ABI. Repo docs are mostly zh-CN.
//!
//! 合约源 = `docs/系统调用ABI设计-v1.0.md` §8.3（原型）+ §8.4（本镜像的规范文本）。
//! 调用约定：ARM64 `SVC #0`，`x0` = syscall 号，`x1..x6` ≤ 6 参，返回 `x0`
//! （`Status`：0 = Ok，负 = 错误码）。**用户程序不直接写编号**——编号是
//! `nr` 模块私有常量，只在本文件封 `svc` 时出现（§8.3 头注）。
//!
//! 镜像纪律（§8.4 约定）：改任何签名 = 同时改 ABI 文档与内核侧；两端
//! `#[repr(C)]`/C-ABI 保证布局一致。**常量层（号/位/码/宽度）已单源化**：
//! 本 crate 的 `abi_gen` 与内核 `kernel/src/abi_gen.rs` 同由 `tools/abi.toml`
//! 生成（`just abi-gen` 再生、`just abi-check` 守卫）；原型层（`berry_*`
//! 签名）仍手写双镜像——v2 挂账（见 ABI 文档 §8 引言）。
//!
//! 纯 raw 层：**绝不 panic、绝不分配**；上层 `berry` crate 负责
//! `Status → Result<(), Status>` 包装与运行时（console/argv 等随 G-eco-d）。
//!
//! 数值事实与内核侧对账（2026-10，T-1 起 31 号在册 31 号已实现——0x35
//! `thread_start` 随多线程首刀落地（entry/sp/arg 四参，Zircon zx_thread_start
//! 同形）；0x33/0x36 已真实现且 `-> !` 不返，「调用者存活」对它们不成立）。

#![no_std]
#![allow(clippy::missing_safety_doc)] // FFI 边界：指针语义在 ABI 文档成文

// Slice 2.1 ABI layouts are single-sourced by berry-tierface.  Re-exporting
// the POD types keeps the raw syscall wrapper and callers on identical 28B /
// 24B #[repr(C)] definitions without a second handwritten mirror.
pub use berry_tierface::{HardwareCaps, TierReceipt};

#[cfg(all(feature = "x86-guest-exit", target_arch = "x86_64", target_env = "musl"))]
mod x86_wire;
#[cfg(all(feature = "x86-guest-exit", target_arch = "x86_64", target_env = "musl"))]
mod x86_guest {
    use super::{nr, x86_wire};
    const _: () = assert!(x86_wire::PROCESS_EXIT == x86_wire::TAG | nr::PROCESS_EXIT as u32);
    const _: () = assert!(x86_wire::HANDLE_CLOSE == x86_wire::TAG | nr::HANDLE_CLOSE as u32);
    #[cfg(feature = "x86-guest-stdio")]
    const _: () = assert!(x86_wire::CHANNEL_SEND == x86_wire::TAG | nr::CHANNEL_SEND as u32);
    #[cfg(feature = "x86-guest-stdio")]
    const _: () = assert!(x86_wire::CHANNEL_RECV == x86_wire::TAG | nr::CHANNEL_RECV as u32);
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_exit,\"ax\",@progbits",
        include_str!("x86_exit.S"),
        ".popsection",
        exit_word = const x86_wire::PROCESS_EXIT,
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-trace")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_trace,\"ax\",@progbits",
        ".globl __berry_x86_trace_call",
        ".hidden __berry_x86_trace_call",
        ".type __berry_x86_trace_call,@function",
        "__berry_x86_trace_call:",
        "    movl $0x83, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_trace_call, .-__berry_x86_trace_call",
        ".popsection",
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-stdio")]
    core::arch::global_asm!(
        include_str!("x86_stdio.S"),
        send_word = const x86_wire::CHANNEL_SEND,
        recv_word = const x86_wire::CHANNEL_RECV,
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-spawn")]
    const _: () = assert!(x86_wire::PROCESS_SPAWN == x86_wire::TAG | 0x54);
    #[cfg(feature = "x86-guest-spawn")]
    const _: () = assert!(x86_wire::PROCESS_LIST == x86_wire::TAG | 0x55);
    #[cfg(feature = "x86-guest-clock")]
    const _: () = assert!(x86_wire::CLOCK_READ == x86_wire::TAG | nr::CLOCK_READ as u32);
    #[cfg(feature = "x86-guest-clock")]
    const _: () = assert!(x86_wire::THREAD_SLEEP == x86_wire::TAG | nr::THREAD_SLEEP as u32);
    #[cfg(feature = "x86-guest-clock")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_clock_date,\"ax\",@progbits",
        ".globl __berry_x86_clock_date",
        ".hidden __berry_x86_clock_date",
        ".type __berry_x86_clock_date,@function",
        "__berry_x86_clock_date:",
        "    movq %rcx, %r10",
        "    movl $0x21520060, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_clock_date, .-__berry_x86_clock_date",
        ".popsection",
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-blk")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_blk_info,\"ax\",@progbits",
        ".globl __berry_x86_blk_info",
        ".hidden __berry_x86_blk_info",
        ".type __berry_x86_blk_info,@function",
        "__berry_x86_blk_info:",
        "    movq %rcx, %r10",
        "    movl $0x21520062, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_blk_info, .-__berry_x86_blk_info",
        ".popsection",
        ".pushsection .text.berry_x86_blk_rw,\"ax\",@progbits",
        ".globl __berry_x86_blk_rw",
        ".hidden __berry_x86_blk_rw",
        ".type __berry_x86_blk_rw,@function",
        "__berry_x86_blk_rw:",
        "    movq %rcx, %r10",
        "    movl $0x21520063, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_blk_rw, .-__berry_x86_blk_rw",
        ".popsection",
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-env")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_env_load,\"ax\",@progbits",
        ".globl __berry_x86_env_load",
        ".hidden __berry_x86_env_load",
        ".type __berry_x86_env_load,@function",
        "__berry_x86_env_load:",
        "    movl $0x2152005f, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_env_load, .-__berry_x86_env_load",
        ".popsection",
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-ramfs")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_ramfs_list,\"ax\",@progbits",
        ".globl __berry_x86_ramfs_list",
        ".hidden __berry_x86_ramfs_list",
        ".type __berry_x86_ramfs_list,@function",
        "__berry_x86_ramfs_list:",
        "    movl $0x2152005b, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_ramfs_list, .-__berry_x86_ramfs_list",
        ".popsection",
        ".pushsection .text.berry_x86_ramfs_read,\"ax\",@progbits",
        ".globl __berry_x86_ramfs_read",
        ".hidden __berry_x86_ramfs_read",
        ".type __berry_x86_ramfs_read,@function",
        "__berry_x86_ramfs_read:",
        "    movq %rcx, %r10",
        "    movl $0x2152005c, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_ramfs_read, .-__berry_x86_ramfs_read",
        ".popsection",
        ".pushsection .text.berry_x86_ramfs_write,\"ax\",@progbits",
        ".globl __berry_x86_ramfs_write",
        ".hidden __berry_x86_ramfs_write",
        ".type __berry_x86_ramfs_write,@function",
        "__berry_x86_ramfs_write:",
        "    movq %rcx, %r10",
        "    movl $0x2152005d, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_ramfs_write, .-__berry_x86_ramfs_write",
        ".popsection",
        ".pushsection .text.berry_x86_ramfs_remove,\"ax\",@progbits",
        ".globl __berry_x86_ramfs_remove",
        ".hidden __berry_x86_ramfs_remove",
        ".type __berry_x86_ramfs_remove,@function",
        "__berry_x86_ramfs_remove:",
        "    movl $0x2152005e, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_ramfs_remove, .-__berry_x86_ramfs_remove",
        ".popsection",
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-pipe")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_spawn_capture,\"ax\",@progbits",
        ".globl __berry_x86_guest_spawn_capture",
        ".hidden __berry_x86_guest_spawn_capture",
        ".type __berry_x86_guest_spawn_capture,@function",
        "__berry_x86_guest_spawn_capture:",
        "    movl $0x21520058, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_guest_spawn_capture, .-__berry_x86_guest_spawn_capture",
        ".popsection",
        ".pushsection .text.berry_x86_capture_read,\"ax\",@progbits",
        ".globl __berry_x86_capture_read",
        ".hidden __berry_x86_capture_read",
        ".type __berry_x86_capture_read,@function",
        "__berry_x86_capture_read:",
        "    movq %rcx, %r10",
        "    movl $0x21520059, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_capture_read, .-__berry_x86_capture_read",
        ".popsection",
        ".pushsection .text.berry_x86_stdin_load,\"ax\",@progbits",
        ".globl __berry_x86_stdin_load",
        ".hidden __berry_x86_stdin_load",
        ".type __berry_x86_stdin_load,@function",
        "__berry_x86_stdin_load:",
        "    movl $0x2152005a, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_stdin_load, .-__berry_x86_stdin_load",
        ".popsection",
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-archive")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_archive_list,\"ax\",@progbits",
        ".globl __berry_x86_archive_list",
        ".hidden __berry_x86_archive_list",
        ".type __berry_x86_archive_list,@function",
        "__berry_x86_archive_list:",
        "    movl $0x21520056, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_archive_list, .-__berry_x86_archive_list",
        ".popsection",
        ".pushsection .text.berry_x86_archive_read,\"ax\",@progbits",
        ".globl __berry_x86_archive_read",
        ".hidden __berry_x86_archive_read",
        ".type __berry_x86_archive_read,@function",
        "__berry_x86_archive_read:",
        "    movq %rcx, %r10",
        "    movl $0x21520057, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_archive_read, .-__berry_x86_archive_read",
        ".popsection",
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-clock")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_clock,\"ax\",@progbits",
        ".globl __berry_x86_clock_read",
        ".hidden __berry_x86_clock_read",
        ".type __berry_x86_clock_read,@function",
        "__berry_x86_clock_read:",
        "    movq %rcx, %r10",
        "    movl $0x21520061, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_clock_read, .-__berry_x86_clock_read",
        ".popsection",
        ".pushsection .text.berry_x86_sleep,\"ax\",@progbits",
        ".globl __berry_x86_thread_sleep",
        ".hidden __berry_x86_thread_sleep",
        ".type __berry_x86_thread_sleep,@function",
        "__berry_x86_thread_sleep:",
        "    movq %rcx, %r10",
        "    movl $0x21520037, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_thread_sleep, .-__berry_x86_thread_sleep",
        ".popsection",
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-input")]
    const _: () = assert!(x86_wire::OBJECT_WAIT_ONE == x86_wire::TAG | nr::OBJECT_WAIT_ONE as u32);
    #[cfg(feature = "x86-guest-input")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_wait,\"ax\",@progbits",
        ".globl __berry_x86_object_wait_one",
        ".hidden __berry_x86_object_wait_one",
        ".type __berry_x86_object_wait_one,@function",
        "__berry_x86_object_wait_one:",
        "movq %rcx, %r10",
        "movl ${word}, %eax",
        "syscall",
        "ret",
        ".size __berry_x86_object_wait_one, .-__berry_x86_object_wait_one",
        ".popsection",
        word = const x86_wire::OBJECT_WAIT_ONE,
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-spawn")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_spawn,\"ax\",@progbits",
        ".globl __berry_x86_guest_spawn",
        ".hidden __berry_x86_guest_spawn",
        ".type __berry_x86_guest_spawn,@function",
        "__berry_x86_guest_spawn:",
        "    movl ${word}, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_guest_spawn, .-__berry_x86_guest_spawn",
        ".popsection",
        word = const x86_wire::PROCESS_SPAWN,
        options(att_syntax),
    );
    #[cfg(feature = "x86-guest-spawn")]
    core::arch::global_asm!(
        ".pushsection .text.berry_x86_programs,\"ax\",@progbits",
        ".globl __berry_x86_guest_programs",
        ".hidden __berry_x86_guest_programs",
        ".type __berry_x86_guest_programs,@function",
        "__berry_x86_guest_programs:",
        "    movl ${word}, %eax",
        "    syscall",
        "    ret",
        ".size __berry_x86_guest_programs, .-__berry_x86_guest_programs",
        ".popsection",
        word = const x86_wire::PROCESS_LIST,
        options(att_syntax),
    );
    extern "C" {
        #[cfg(feature = "x86-guest-spawn")]
        pub(super) fn __berry_x86_guest_spawn(name: *const u8, len: usize) -> i32;
        #[cfg(feature = "x86-guest-spawn")]
        pub(super) fn __berry_x86_guest_programs(buf: *mut u8, cap: usize) -> isize;
        #[cfg(feature = "x86-guest-clock")]
        pub(super) fn __berry_x86_clock_read(clock_id: u32, out: *mut super::Time) -> super::Status;
        #[cfg(feature = "x86-guest-clock")]
        pub(super) fn __berry_x86_thread_sleep(deadline: super::Time) -> super::Status;
        #[cfg(feature = "x86-guest-archive")]
        pub(super) fn __berry_x86_archive_list(buf: *mut u8, cap: usize) -> isize;
        #[cfg(feature = "x86-guest-clock")]
        pub(super) fn __berry_x86_clock_date(clk: usize, out: *mut u64) -> i32;
        #[cfg(feature = "x86-guest-env")]
        pub(super) fn __berry_x86_env_load(blob: *const u8, len: usize) -> i32;
        #[cfg(feature = "x86-guest-blk")]
        pub(super) fn __berry_x86_blk_info(out: *mut u64) -> i32;
        #[cfg(feature = "x86-guest-blk")]
        // Stub ABI shared by every berry x86 syscall: the kernel's `arg` is rdi,
        // the tail it sees is [rsi, rdx, r10, r8] (the 11-byte stub copies rcx
        // to r10 so a 4th argument can ride in rcx). So: buf → rdi, lba → rsi, op → rdx.
        pub(super) fn __berry_x86_blk_rw(buf: *mut u8, lba: u64, op: usize) -> i32;
        #[cfg(feature = "x86-guest-ramfs")]
        pub(super) fn __berry_x86_ramfs_list(buf: *mut u8, cap: usize) -> isize;
        #[cfg(feature = "x86-guest-ramfs")]
        pub(super) fn __berry_x86_ramfs_read(
            name: *const u8,
            name_len: usize,
            offset: usize,
            dst: *mut u8,
            cap: usize,
        ) -> isize;
        #[cfg(feature = "x86-guest-ramfs")]
        pub(super) fn __berry_x86_ramfs_write(
            name: *const u8,
            name_len: usize,
            src: *const u8,
            len: usize,
            append: usize,
        ) -> i32;
        #[cfg(feature = "x86-guest-ramfs")]
        pub(super) fn __berry_x86_ramfs_remove(name: *const u8, name_len: usize) -> i32;
        #[cfg(feature = "x86-guest-pipe")]
        pub(super) fn __berry_x86_guest_spawn_capture(argv: *const u8, len: usize) -> i32;
        #[cfg(feature = "x86-guest-pipe")]
        pub(super) fn __berry_x86_capture_read(dst: *mut u8, offset: usize, cap: usize) -> isize;
        #[cfg(feature = "x86-guest-pipe")]
        pub(super) fn __berry_x86_stdin_load(data: *const u8, len: usize) -> i32;
        #[cfg(feature = "x86-guest-archive")]
        pub(super) fn __berry_x86_archive_read(
            name: *const u8,
            name_len: usize,
            offset: usize,
            dst: *mut u8,
            cap: usize,
        ) -> isize;
        #[cfg(feature = "x86-guest-input")]
        pub(super) fn __berry_x86_object_wait_one(h: u32, signals: u64, deadline: u64, observed: *mut u64) -> i32;
        pub(super) fn __berry_x86_process_exit(code: i32) -> !;
        #[cfg(feature = "x86-guest-trace")]
        pub(super) fn __berry_x86_trace_call(request: *mut u8) -> i32;
        #[cfg(feature = "x86-guest-stdio")]
        pub(super) fn __berry_x86_channel_send(
            ch: u32,
            bytes: *const u8,
            nbytes: usize,
            handles: *const u32,
            nhandles: usize,
        ) -> i32;
        #[cfg(feature = "x86-guest-stdio")]
        pub(super) fn __berry_x86_channel_recv(
            ch: u32,
            bytes: *mut u8,
            nbytes: *mut usize,
            handles: *mut u32,
            nhandles: *mut usize,
        ) -> i32;
    }
}

// —— 基础类型（§8.4；宽度属 G2 冻结面：handle u32 / rights u64 / status i32 / time u64）——

/// Wall-clock date from the CMOS RTC (UTC) as
/// `year<<40 | month<<32 | day<<24 | hour<<16 | minute<<8 | second`; 0 on success.
#[cfg(all(feature = "x86-guest-clock", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_clock_date(out: &mut u64) -> i32 {
    // SAFETY: same shape as x86_guest_clock_read — clk 0, the kernel writes one
    // u64 into the validated parent page.
    unsafe { x86_guest::__berry_x86_clock_date(0, out) }
}

/// virtio-blk data disk capacity in 512-byte sectors (0 on success).
#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_blk_info(out: &mut u64) -> i32 {
    // SAFETY: the kernel writes one u64 into the validated parent page.
    unsafe { x86_guest::__berry_x86_blk_info(out) }
}

/// Read (`op == 0`) or write (`op == 1`) one 512-byte sector at `lba` from/into
/// `buf` (a parent-window page); 0 on success, a negative errno otherwise.
#[cfg(all(feature = "x86-guest-blk", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_blk_rw(lba: u64, buf: &mut [u8; 512], op: usize) -> i32 {
    // SAFETY: the kernel validates the whole sector range before any DMA.
    unsafe { x86_guest::__berry_x86_blk_rw(buf.as_mut_ptr(), lba, op) }
}

/// Preload the next spawn's environment (`K=V\0…`, ≤ 192 B): the child's libc
/// receives it as the bootstrap second message and installs `environ`.
#[cfg(all(feature = "x86-guest-env", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_env_load(blob: &[u8]) -> i32 {
    // SAFETY: the stub reads only the given contiguous bytes.
    unsafe { x86_guest::__berry_x86_env_load(blob.as_ptr(), blob.len()) }
}

/// RAM file names as a NUL-separated list (listxarg-style sizing).
#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_ramfs_list(buf: &mut [u8]) -> isize {
    // SAFETY: the kernel writes at most `buf.len()` bytes into validated pages.
    unsafe { x86_guest::__berry_x86_ramfs_list(buf.as_mut_ptr(), buf.len()) }
}

/// Read ≤ 256 bytes of RAM file `name` at `offset`; 0 = past the end, -2 = no such file.
#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_ramfs_read(name: &[u8], offset: usize, dst: &mut [u8]) -> isize {
    // SAFETY: the kernel reads the name range and writes at most `dst.len()` bytes.
    unsafe { x86_guest::__berry_x86_ramfs_read(name.as_ptr(), name.len(), offset, dst.as_mut_ptr(), dst.len()) }
}

/// Write `data` (≤ 64 KiB) to RAM file `name` (replacing it, or appending with
/// `append = true`). Negative errno: -17 shadows an archive entry, -22 bad
/// name/size, -28 pool full, -14 page fault.
#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_ramfs_write(name: &[u8], data: &[u8], append: bool) -> i32 {
    // SAFETY: the kernel reads only the given contiguous ranges.
    unsafe {
        x86_guest::__berry_x86_ramfs_write(name.as_ptr(), name.len(), data.as_ptr(), data.len(), append as usize)
    }
}

/// Remove RAM file `name`; -2 when it does not exist.
#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_ramfs_remove(name: &[u8]) -> i32 {
    // SAFETY: the stub reads only the given contiguous bytes.
    unsafe { x86_guest::__berry_x86_ramfs_remove(name.as_ptr(), name.len()) }
}

/// Blocking spawn whose child stdout is captured by the kernel instead of
/// the console (`PROCESS_SPAWN_CAPTURE`, same argv blob as `x86_guest_spawn`).
#[cfg(all(feature = "x86-guest-pipe", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_guest_spawn_capture(argv: &[u8]) -> i32 {
    // SAFETY: the stub reads only the given contiguous blob bytes.
    unsafe { x86_guest::__berry_x86_guest_spawn_capture(argv.as_ptr(), argv.len()) }
}

/// Read the last capture (≤ 256 B per call) at `offset`; 0 = past the end.
#[cfg(all(feature = "x86-guest-pipe", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_capture_read(offset: usize, dst: &mut [u8]) -> isize {
    // SAFETY: the kernel writes at most `dst.len()` bytes into validated pages.
    unsafe { x86_guest::__berry_x86_capture_read(dst.as_mut_ptr(), offset, dst.len()) }
}

/// Preload the next spawn's stdin (≤ 64 KiB); the child receives it as its
/// second bootstrap handle and reads it as a pipe (zero-length message = EOF).
#[cfg(all(feature = "x86-guest-pipe", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_stdin_load(data: &[u8]) -> i32 {
    // SAFETY: the stub reads only the given contiguous bytes.
    unsafe { x86_guest::__berry_x86_stdin_load(data.as_ptr(), data.len()) }
}

/// Archive entry names of the disk's ROOTFS.CPI (archive order) as a
/// NUL-separated list. Returns the required byte count; copies into `buf` only
/// when it fits (listxattr-style sizing). Negative = errno.
#[cfg(all(feature = "x86-guest-archive", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_archive_list(buf: &mut [u8]) -> isize {
    // SAFETY: the kernel writes at most `buf.len()` bytes into validated
    // writable parent pages.
    unsafe { x86_guest::__berry_x86_archive_list(buf.as_mut_ptr(), buf.len()) }
}

/// Read `dst.len()` (≤ 256) bytes of archive entry `name` starting at `offset`.
/// Returns the byte count (0 = past the end), negative = errno (unknown name
/// -2, offset/cap out of range -22, page errors -14).
#[cfg(all(feature = "x86-guest-archive", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_archive_read(name: &[u8], offset: usize, dst: &mut [u8]) -> isize {
    // SAFETY: the kernel reads the name range and writes at most `dst.len()`
    // bytes into validated parent pages.
    unsafe {
        x86_guest::__berry_x86_archive_read(
            name.as_ptr(),
            name.len(),
            offset,
            dst.as_mut_ptr(),
            dst.len(),
        )
    }
}

/// Blocking window-swap spawn on the x86 guest: the kernel verifies the name,
/// runs the pinned child ELF in a second isolated user window, and returns the
/// child's exit status directly to the caller.
#[cfg(all(feature = "x86-guest-spawn", target_arch = "x86_64", target_env = "musl"))]
/// Blocking window-swap spawn (kernel `bsh-exec`): `argv` is the processargs
/// v1.1 blob `argv0\0[arg\0]…\0` (≤ 192 B, ≤ 16 items; argv0 names the
/// archive-manifest program). Returns the child's exit code or a negative errno.
pub fn x86_guest_spawn(argv: &[u8]) -> i32 {
    // SAFETY: the stub reads only the given contiguous blob bytes.
    unsafe { x86_guest::__berry_x86_guest_spawn(argv.as_ptr(), argv.len()) }
}

/// Archive-manifest program names (kernel `bsh-exec` registry, manifest order)
/// as a NUL-separated list. Returns the required byte count; the list is copied
/// into `buf` only when it fits (call again with a larger buffer otherwise).
/// Negative = errno (wrong stub entry / parent page not writable).
#[cfg(all(feature = "x86-guest-spawn", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_guest_programs(buf: &mut [u8]) -> isize {
    // SAFETY: the kernel writes at most `buf.len()` bytes and only into
    // validated writable parent pages.
    unsafe { x86_guest::__berry_x86_guest_programs(buf.as_mut_ptr(), buf.len()) }
}

pub type Handle = u32;
pub type Rights = u64;
pub type Status = i32; // 0 = Ok，负 = 错误码
pub type Time = u64; // MONOTONIC 纳秒

/// `berry_sched_attr`（调度 1.1 ABI §7.2，56B 定长）。
///
/// `size` 由调用方填 `size_of::<SchedAttr>()`（内核接受更大且尾部全零的
/// 前向兼容形态）；`version` 目前恒 1；`flags` 决定字段生效，未置位 = 继承。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SchedAttr {
    pub size: u32,
    pub version: u16,
    pub flags: u16,
    pub weight: u32,
    pub policy: u8,
    pub intent: u8,
    pub freeze_clock: u8,
    pub reserved0: u8,
    pub min_ns: u64,
    pub max_ns: u64,
    pub deadline_ns: u64,
    pub budget_ns: u64,
    pub period_ns: u64,
}
const _: () = assert!(core::mem::size_of::<SchedAttr>() == 56);
const _: () = assert!(core::mem::align_of::<SchedAttr>() == 8);

/// `SchedAttr.flags`：字段生效位（未置位 = 继承；bit4 只对 Thread 有效）。
pub const SCHED_FLAG_WEIGHT: u16 = 1 << 0;
pub const SCHED_FLAG_INTENT: u16 = 1 << 1;
pub const SCHED_FLAG_POLICY: u16 = 1 << 2;
pub const SCHED_FLAG_FREEZE_CLOCK: u16 = 1 << 3;
pub const SCHED_FLAG_FREEZE_READY: u16 = 1 << 4;
pub const SCHED_FLAG_RESERVE: u16 = 1 << 5;
pub const SCHED_FLAG_DEADLINE: u16 = 1 << 6;
pub const SCHED_FLAG_BUDGET: u16 = 1 << 7;

/// `process_suspend(options)`：bit0 = 只冻结目标 Thread（需 FREEZE_READY）。
pub const SUSPEND_OPT_SINGLE_THREAD: u32 = 1 << 0;

// —— ABI 常量层（生成文件 `src/abi_gen.rs`，单源 = `tools/abi.toml`）——
// glob 转发维持既有路径（`berry_sys::RIGHT_*`/`BERRY_ERR_*` 等）；`nr` 模块
// 是 pub(crate)——glob 不带出，编号仍只在下方 wrapper 的 `svc` 里出现（§8.3）。
mod abi_gen;
pub use crate::abi_gen::*;
use crate::abi_gen::nr;

/// `Status` → 是否成功（raw 层不建 Result 类型，上层 `berry` crate 包）。
#[inline]
pub const fn is_ok(s: Status) -> bool {
    s == 0
}

// —— channel send 四态判别（2026-11-24 通道 DEAD 错误面清偿）——
//
// 通道令牌永生刀（391ba2c6）起，端点外部引用归零即 DEAD，向 DEAD 端点
// send 得 -EBADSTATE——旧政策下这一步「成功」（消息滞留死队列）。全仓
// 发送点自此都要分四态处置，分类只许出自本处：各服务应答 helper、
// berry-exec feeder、libc 不再各自比对错误码字面（「非 BUSY 即 trap」的
// 写法正是对端先死即服务自陷的病根）。

/// `berry_channel_send` 返回码的四态（[`classify_send`] 是唯一构造点）。
///
/// 判读序与内核 `sys_channel_send` 一致：对端 DEAD **先于**满检，再才是
/// 随行与载荷面——所以落入 [`SendOutcome::PeerGone`] 时消息必未入队、
/// 随行句柄必未被 take。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SendOutcome {
    /// 0：消息已入队，随行句柄已迁出调用方表。
    Queued,
    /// -EBUSY：对端队列满——等 WRITABLE 后重试（阻塞重发；自旋是雷 2）。
    Busy,
    /// -EBADSTATE：对端端点 DEAD（外部引用已归零，无人能再收）——停发。
    /// **被拒消息的随行句柄仍留在发送者自己的表里**：带随行的调用方须
    /// 逐个 close 再返回，否则泄漏表槽。
    PeerGone,
    /// 其余错码（-EBADF/-EACCES/-EINVAL/-EFAULT 等）：契约破缺或链断，
    /// 原码随行——调用方按各自纪律自陷或降级。
    Fatal(Status),
}

/// send 返回码四态分类（全仓 send 结果分类的唯一判定源）。
#[inline]
pub const fn classify_send(s: Status) -> SendOutcome {
    match s {
        0 => SendOutcome::Queued,
        BERRY_ERR_BUSY => SendOutcome::Busy,
        BERRY_ERR_BAD_STATE => SendOutcome::PeerGone,
        other => SendOutcome::Fatal(other),
    }
}

// EL0 唯一受信任的 `svc #0` 跳板桩（8 字节：`svc #0; ret`）。
//
// 将用户态所有 `berry-sys` 系统调用收敛到单处 `.text.berry_svc` 节，配合
// `berry_lock_svc_trampoline()`（`0x44 op=4`）在内核侧锁定 `ELR_EL1` 合法范围，
// 阻断应用内嵌汇编/第三方 libc 片段直接触发裸 `svc #0`。
#[cfg(all(target_arch = "aarch64", not(target_os = "macos")))]
core::arch::global_asm!(
    ".section .text.berry_svc,\"ax\",@progbits",
    ".balign 4",
    ".global berry_svc_trampoline_start",
    ".global __berry_svc_trampoline",
    ".global berry_svc_trampoline_end\n.type __berry_svc_trampoline,@function",
    "berry_svc_trampoline_start:",
    "__berry_svc_trampoline:",
    "    svc #0",
    "    ret",
    "berry_svc_trampoline_end:\n.size __berry_svc_trampoline, .-__berry_svc_trampoline",
);

#[cfg(all(target_arch = "aarch64", not(target_os = "macos")))]
extern "C" {
    fn __berry_svc_trampoline(
        n: usize,
        a1: usize,
        a2: usize,
        a3: usize,
        a4: usize,
        a5: usize,
        a6: usize,
    ) -> Status;
    static berry_svc_trampoline_start: u8;
    static berry_svc_trampoline_end: u8;
}

/// 返回用户态受信任 `svc #0` 跳板区间 `[start, end)`（非目标平台返回 `(0, 0)`）。
#[inline]
pub fn svc_trampoline_range() -> (usize, usize) {
    #[cfg(all(target_arch = "aarch64", not(target_os = "macos")))]
    {
        (
            core::ptr::addr_of!(berry_svc_trampoline_start) as usize,
            core::ptr::addr_of!(berry_svc_trampoline_end) as usize,
        )
    }
    #[cfg(not(all(target_arch = "aarch64", not(target_os = "macos"))))]
    {
        (0, 0)
    }
}

/// 不可逆锁定当前进程的 EL0 `svc #0` 合法入口至 [`svc_trampoline_range()`]。
#[inline]
pub fn berry_lock_svc_trampoline() -> Status {
    let (start, end) = svc_trampoline_range();
    if start == 0 || end <= start {
        return BERRY_ERR_NOT_SUPPORTED;
    }
    berry_process_pledge(0, PLEDGE_SVC_TRAMPOLINE, start as u64, end as u64)
}

/// SVC 封装：`x0` = 号（入）/返回值（出），`x1..x6` = 参（AAPCS64 直接透传至单一跳板）。
#[inline]
unsafe fn sys(
    n: usize,
    a1: usize, a2: usize,
    a3: usize, a4: usize,
    a5: usize, a6: usize,
) -> Status {
    #[cfg(all(feature = "x86-guest-exit", target_arch = "x86_64", target_env = "musl"))]
    if n == nr::PROCESS_EXIT {
        unsafe { x86_guest::__berry_x86_process_exit(a1 as i32) }
    }
    #[cfg(all(feature = "x86-guest-gui", target_arch = "x86_64", target_env = "musl"))]
    return x86_gui_sys(n, [a1, a2, a3, a4, a5, a6]);
    #[cfg(all(target_arch = "aarch64", not(target_os = "macos")))]
    unsafe {
        __berry_svc_trampoline(n, a1, a2, a3, a4, a5, a6)
    }
    #[cfg(not(any(all(target_arch = "aarch64", not(target_os = "macos")),
                  all(feature = "x86-guest-gui", target_arch = "x86_64", target_env = "musl"))))]
    {
        let _ = (n, a1, a2, a3, a4, a5, a6);
        BERRY_ERR_NOT_SUPPORTED
    }
}

// —— handle / 通用对象（§8.3「handle / 通用对象」段）——

#[no_mangle]
pub extern "C" fn berry_handle_close(h: Handle) -> Status {
    unsafe { sys(nr::HANDLE_CLOSE, h as usize, 0, 0, 0, 0, 0) }
}

/// rights ⊆ 原（dup 只紧不松；`RIGHTS_SAME` = 不裁剪）。
#[no_mangle]
pub extern "C" fn berry_handle_duplicate(h: Handle, rights: Rights, out: *mut Handle) -> Status {
    unsafe { sys(nr::HANDLE_DUPLICATE, h as usize, rights as usize, out as usize, 0, 0, 0) }
}

#[no_mangle]
pub extern "C" fn berry_handle_replace(h: Handle, replacement: Handle, out: *mut Handle) -> Status {
    unsafe { sys(nr::HANDLE_REPLACE, h as usize, replacement as usize, out as usize, 0, 0, 0) }
}

/// 4-1 阻塞化 wait：poll-first + 醒来重验；`*observed` = 全满足集（非请求子集）。
/// `deadline`：0 = poll（未命中 -EAGAIN）；非 0 = MONOTONIC 绝对时刻（到点
/// 未命中 -ETIMEDOUT）。等待不需权利位。
#[no_mangle]
pub extern "C" fn berry_object_wait_one(
    h: Handle,
    signals: u64,
    deadline: Time,
    observed: *mut u64,
) -> Status {
    #[cfg(all(feature = "x86-guest-input", target_arch = "x86_64", target_env = "musl"))]
    unsafe { x86_guest::__berry_x86_object_wait_one(h, signals, deadline, observed) }
    #[cfg(not(all(feature = "x86-guest-input", target_arch = "x86_64", target_env = "musl")))]
    unsafe {
        sys(
            nr::OBJECT_WAIT_ONE,
            h as usize,
            signals as usize,
            deadline as usize,
            observed as usize,
            0,
            0,
        )
    }
}

/// 4-2b 多对象等待：n ∈ [1,16]，任一命中出 `*idx`（入参序最前命中项）+
/// `*observed`（该对象全满足集）。数组先整段拷入内核再解析（无 TOCTOU）。
#[no_mangle]
pub extern "C" fn berry_object_wait_many(
    handles: *const Handle,
    signals: *const u64,
    n: usize,
    deadline: Time,
    idx: *mut usize,
    observed: *mut u64,
) -> Status {
    unsafe {
        sys(
            nr::OBJECT_WAIT_MANY,
            handles as usize,
            signals as usize,
            n,
            deadline as usize,
            idx as usize,
            observed as usize,
        )
    }
}

/// Event 信号面：`signals = (s & !clear) | set`；clear/set 须 ⊆ 用户半
/// （`SIGNAL_USER_MASK`），低 32 位内核派生 → -EINVAL。门控 RIGHT_SIGNAL。
#[no_mangle]
pub extern "C" fn berry_object_signal(h: Handle, clear: u64, set: u64) -> Status {
    unsafe { sys(nr::OBJECT_SIGNAL, h as usize, clear as usize, set as usize, 0, 0, 0) }
}

// —— VMO / Vmar ——
//
// 注：`vmar_map` 内核 6 参形态无 options 槽（§8.3 注：berry-sys stub 折叠），
// 本 wrapper 收 7 参后折叠——v1 options 须 0，非 0 在此拒 -ENOTSUP
// （语义 = 「v1 只支持 0」，与内核 rights 面缺档同口径）。

#[no_mangle]
pub extern "C" fn berry_vmo_create(size: u64, options: u32, out: *mut Handle) -> Status {
    unsafe { sys(nr::VMO_CREATE, size as usize, options as usize, out as usize, 0, 0, 0) }
}

#[no_mangle]
pub extern "C" fn berry_vmo_commit(vmo: Handle, offset: u64, len: u64) -> Status {
    unsafe { sys(nr::VMO_COMMIT, vmo as usize, offset as usize, len as usize, 0, 0, 0) }
}

/// 映射中页 -EBUSY（悬空 PTE 防线，先 unmap）。
#[no_mangle]
pub extern "C" fn berry_vmo_decommit(vmo: Handle, offset: u64, len: u64) -> Status {
    unsafe { sys(nr::VMO_DECOMMIT, vmo as usize, offset as usize, len as usize, 0, 0, 0) }
}

/// 内核中介读（rights 门控 READ；越界 -EINVAL/-FAULT 面）。
#[no_mangle]
pub extern "C" fn berry_vmo_read(vmo: Handle, buf: *mut u8, offset: u64, len: usize) -> Status {
    unsafe { sys(nr::VMO_READ, vmo as usize, buf as usize, offset as usize, len, 0, 0) }
}

#[no_mangle]
pub extern "C" fn berry_vmo_write(vmo: Handle, buf: *const u8, offset: u64, len: usize) -> Status {
    unsafe { sys(nr::VMO_WRITE, vmo as usize, buf as usize, offset as usize, len, 0, 0) }
}

/// VMO **页对齐容量**（add-only 0x1A，G-eco 入机侧第二刀）。注意非 blob
/// 实长——cpio 遍历以 newc 头自描述长度为准（尾零页 = 页垫）。
#[no_mangle]
pub extern "C" fn berry_vmo_get_size(vmo: Handle, out: *mut u64) -> Status {
    unsafe { sys(nr::VMO_GET_SIZE, vmo as usize, out as usize, 0, 0, 0, 0) }
}

/// 查字节物理地址（P6 A-3 用户态 DMA 面——virtqueue 描述符地址是 guest PA）：
/// `*pa = 所在页后备 PA + 页内偏移`（精确到字节，描述符 addr 直用）。匿名
/// VMO 该页须已 commit（-EBADSTATE）；MMIO 窗口 = pa_base+offset 恒可查。
/// 门控仅类型 need=0（get_size 同「几何非内容」惯例）；pa 是 u64 出参。
#[no_mangle]
pub extern "C" fn berry_vmo_get_phys(vmo: Handle, offset: u64, out: *mut u64) -> Status {
    unsafe { sys(nr::VMO_GET_PHYS, vmo as usize, offset as usize, out as usize, 0, 0, 0) }
}

/// F0-4 DMA PoC 数据缓存维护（`VMO_CACHE_OP_CLEAN` / `INVALIDATE` / `CLEAN_INVALIDATE`）。
#[no_mangle]
pub extern "C" fn berry_vmo_cache_op(vmo: Handle, op: u32, offset: u64, len: u64) -> Status {
    unsafe {
        sys(
            nr::VMO_CACHE_OP,
            vmo as usize,
            op as usize,
            offset as usize,
            len as usize,
            0,
            0,
        )
    }
}

/// rights 两档：`RIGHT_READ | RIGHT_WRITE` 是可写映射，`RIGHT_READ` 是只读映射
/// （共享的只读资产用——系统字库）；其余取值内核拒（缺 READ -ENOTSUP、外位
/// -EINVAL）。options 折叠（见段首注，须 0）。
#[no_mangle]
pub extern "C" fn berry_vmar_map(
    vmar: Handle,
    options: u32,
    vmo: Handle,
    vmo_offset: u64,
    vaddr: *mut usize,
    len: usize,
    rights: Rights,
) -> Status {
    if options != 0 {
        return BERRY_ERR_NOT_SUPPORTED;
    }
    unsafe {
        sys(
            nr::VMAR_MAP,
            vmar as usize,
            vmo as usize,
            vmo_offset as usize,
            vaddr as usize,
            len,
            rights as usize,
        )
    }
}

#[no_mangle]
pub extern "C" fn berry_vmar_unmap(vmar: Handle, vaddr: usize, len: usize) -> Status {
    unsafe { sys(nr::VMAR_UNMAP, vmar as usize, vaddr, len, 0, 0, 0) }
}

#[no_mangle]
pub extern "C" fn berry_vmar_protect(vmar: Handle, rights: Rights, vaddr: usize, len: usize) -> Status {
    unsafe { sys(nr::VMAR_PROTECT, vmar as usize, rights as usize, vaddr, len, 0, 0) }
}

#[no_mangle]
pub extern "C" fn berry_vmar_allocate(
    vmar: Handle,
    options: u32,
    vaddr: *mut usize,
    len: usize,
    child: *mut Handle,
) -> Status {
    unsafe {
        sys(
            nr::VMAR_ALLOCATE,
            vmar as usize,
            options as usize,
            vaddr as usize,
            len,
            child as usize,
            0,
        )
    }
}

/// `pager_supply_pages(vmo, src, src_off)`（0x21，G4-2 v2→v1 激活）：用户态
/// pager 给 demand VMO 供给一页——**阻塞收货**（无武装 EL0 缺页请求时睡
/// EL0 pager 键，fault 探针武装请求即递送）。门控：`vmo` 须 SET_POLICY
///（`VMO_OPT_DEMAND` 创建附加权——普通 dup 面不能冒充 pager）；`src` = 0
/// → 零页供给，否则须 Vmo+READ + `src_off` 页对齐界内 + 源页已提交
///（供给链零缺页）。出口恒唤 faulter：供给失败 = 其重试再 fault 再武装，
/// pager 重调本号自愈；不再调 = faulter 睡到 30 秒看门狗截止期后重验，仍缺页被 fault 杀。
/// 睡下等有一个前提：请求池全空。池里有**别人的**武装请求而还没有属于 `vmo`
/// 的，不睡、立刻返回 `-EINVAL` 让位（属主过滤取只取属本 VMO 的请求）——单窗
/// 供给者要小睡后重收（svcmgr 的 dpg 族经 `svcmgr::dpgyield`，boot pager 的
/// 恒扫环自带），把它当致命错放弃的话自己的子进程会被看门狗杀。
#[no_mangle]
pub extern "C" fn berry_pager_supply_pages(vmo: Handle, src: Handle, src_off: u64) -> Status {
    unsafe { sys(nr::PAGER_SUPPLY_PAGES, vmo as usize, src as usize, src_off as usize, 0, 0, 0) }
}

/// `pager_supply_mapped(vmo, src, delta)`（0x23，G4-4 X-3，门 C 裁 A add-only）：
/// 0x21 的恒等选源变体——门控/阻塞收货/供给/唤醒链全同（见
/// `berry_pager_supply_pages`），唯源页偏不由调用方钉死、按**请求页现算**：
/// `src_off = 目标页偏 + delta`（页对齐 i64，可负——congruent ELF 段装载的
/// vaddr 偏置典型为负）。exec 装载 demand 化供给面：pager 无法预知下一缺页
/// 页位（0x21 impasse 根因），本号以常量 delta 换「任意页请求一次供给」。
#[no_mangle]
pub extern "C" fn berry_pager_supply_mapped(vmo: Handle, src: Handle, delta: i64) -> Status {
    unsafe { sys(nr::PAGER_SUPPLY_MAPPED, vmo as usize, src as usize, delta as usize, 0, 0, 0) }
}

/// `PagerWindow`（0x24 表批窗，X-6 刀① 冻结面——`X6批供提速设计-v1.0.md`
/// §2.1：布局一次定全即冻）：`dv` = 目标 demand VMO 句柄（门控
/// Vmo+SET_POLICY，同 0x23）；`sv` = 源 VMO 句柄（0 = 零页臂）；`delta` =
/// 恒等选源常数（页对齐 i64 可负——同 0x23）。repr(C) 16B/项，内核侧逐项
/// 小端拼装（`kernel/src/syscall.rs` 手写双镜像——§8.3 原型层纪律）。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct PagerWindow {
    pub dv: Handle,
    pub sv: Handle,
    pub delta: i64,
}
const _: () = assert!(core::mem::size_of::<PagerWindow>() == 16);
const _: () = assert!(core::mem::align_of::<PagerWindow>() == 8);

/// `pager_supply_mapped_table(tbl, n)`（0x24，X-6 刀① 批供表批）：0x23 的
/// 多窗一次收货形——`tbl` = PagerWindow 数组、`n` ∈ [1,32]。rc =
/// **count-wins**：>0 = 供给成功页数（部分成功部分计、不回滚；失败槽
/// faulter 恒唤自愈）；**0 供才报 errno**（-EINVAL = n 越界 / delta 非页
/// 对齐 / 聚合 NoneForVd；-EBADF = 门败）。阻塞二分同 0x23：池空且已
/// 供>0 → 即返计数；池空且 0 供 → 泊键阻塞醒后重扫表。boot 探测形
/// `tbl=[{dv:0,sv:0,delta:0}], n=1` → 新核 -EBADF / 旧核 -ENOTSUP。
#[no_mangle]
pub extern "C" fn berry_pager_supply_mapped_table(tbl: *const PagerWindow, n: u32) -> Status {
    unsafe { sys(nr::PAGER_SUPPLY_MAPPED_TABLE, tbl as usize, n as usize, 0, 0, 0, 0) }
}

// —— 进程 / 线程 ——

/// 双出参（`*process, *vmar`——Zircon 同形：父须拿子地址空间根才能装代码）。
/// job v1 恒 0（Job 对象 v2）。
#[no_mangle]
pub extern "C" fn berry_process_create(
    job: Handle,
    options: u32,
    process: *mut Handle,
    vmar: *mut Handle,
) -> Status {
    unsafe {
        sys(
            nr::PROCESS_CREATE,
            job as usize,
            options as usize,
            process as usize,
            vmar as usize,
            0,
            0,
        )
    }
}

/// bootstrap 非 0 时从调用者表 take 迁入子表（原值立即 -EBADF），子入口
/// `x0` = 子表内新 handle 值。源句柄须持 `RIGHT_TRANSFER`：死值 -9、缺位
/// -13，拒时调用者表不变。
///
/// `tls_desc`（appspawn TLS 寄存器协议刀 2026-11-22）：指向四 u64 TLS
/// 描述符（vaddr/filesz/memsz/align——装载侧从 ELF 首 PT_TLS 解析）或
/// null（缺席）。内核界检拷入后经子入口 x2..x5 递 crt0 装配 TLS。
#[no_mangle]
pub extern "C" fn berry_process_start(
    process: Handle,
    thread: Handle,
    entry: usize,
    sp: usize,
    bootstrap: Handle,
    tls_desc: *const u64,
) -> Status {
    unsafe {
        sys(
            nr::PROCESS_START,
            process as usize,
            thread as usize,
            entry,
            sp,
            bootstrap as usize,
            tls_desc as usize,
        )
    }
}

/// ABI 形状 `-> !`（§8.4：不返回）。内核 0x33 已随 Plan B v0.5 实现：置
/// Process Exited + 唤醒 TERMINATED 等待者 + drain 子表，任务不返。svc 后
/// 的自旋仅防御面（内核执法正确即不可达；raw 层不 panic）。
#[no_mangle]
pub extern "C" fn berry_process_exit(code: i32) -> ! {
    unsafe { sys(nr::PROCESS_EXIT, code as usize, 0, 0, 0, 0, 0) };
    loop {
        core::hint::spin_loop();
    }
}

/// 0x3A（P5 shell v0 收官）：查进程退出码。未退出 → -EAGAIN（poll 语义——
/// 调用方先 `berry_object_wait_one(SIGNAL_TERMINATED)` 再查）。`*code` 预清
/// 由内核出参路径保证；code 宽 = i32（4B，宽度跟 ABI 类型走）。
#[no_mangle]
pub extern "C" fn berry_process_get_exit_code(process: Handle, code: *mut i32) -> Status {
    unsafe { sys(nr::PROCESS_GET_EXIT_CODE, process as usize, code as usize, 0, 0, 0, 0) }
}

/// 0x64（CP-14 stats 查询面 v1）：按进程聚合的运行账快照——56B
/// [`ProcessStatsV1`]。门控 Process `RIGHT_MANAGE`；聚合面 = 三并集在役任务
/// 按 `proc_tag == &Process.ht` 过滤，Σ 四原子字段；内存域 v1 恒 0。
#[no_mangle]
pub extern "C" fn berry_process_stats(process: Handle, stats: *mut ProcessStatsV1) -> Status {
    unsafe { sys(nr::PROCESS_STATS, process as usize, stats as usize, 0, 0, 0, 0) }
}

/// UserDebug-only add-on carried by the existing `process_stats` number.  The
/// caller must hold an explicit debug gift channel and a reference VMO handle;
/// the kernel returns only slot/type/rights metadata and an opaque identity
/// match bit.  No kernel address or physical address enters this structure.
#[no_mangle]
pub extern "C" fn berry_process_debug_dump(
    process: Handle,
    reference_vmo: Handle,
    dump: *mut HandleDumpV1,
) -> Status {
    if dump.is_null() {
        return BERRY_ERR_FAULT;
    }
    unsafe {
        (*dump).magic = HANDLE_DUMP_MAGIC;
        (*dump).version = HANDLE_DUMP_VERSION;
        (*dump).reference_handle = reference_vmo;
    }
    unsafe { sys(nr::PROCESS_STATS, process as usize, dump as usize, 0, 0, 0, 0) }
}

/// Runtime-isolation UserDebug gift protocol.  The channel itself is the
/// authorization; production boots never mint this gift.  Handles travel as
/// normal channel gifts, so the payload carries only the operation tag.
pub const RUNTIME_DEBUG_MAGIC: [u8; 4] = *b"RDBG";
pub const RUNTIME_DEBUG_REGISTER_VMO: u8 = 1;
pub const RUNTIME_DEBUG_DUMP_PROCESS: u8 = 2;
pub const RUNTIME_DEBUG_ACK: u8 = 0x80;

pub fn runtime_debug_request(out: &mut [u8; 8], op: u8) -> usize {
    out[..4].copy_from_slice(&RUNTIME_DEBUG_MAGIC);
    out[4] = 1;
    out[5] = op;
    out[6] = 0;
    out[7] = 0;
    out.len()
}

pub fn runtime_debug_parse(payload: &[u8]) -> Option<u8> {
    if payload.len() == 8 && payload[..4] == RUNTIME_DEBUG_MAGIC && payload[4] == 1 {
        Some(payload[5])
    } else {
        None
    }
}

/// 0x65（CP-10 PM governor 写面首刀）：PM 服务把聚合后的最终频率帽写进
/// 内核 DVFS 聚合器的 `CAP_SRC_PM` 槽。门控 Process `RIGHT_MANAGE`；
/// `tier` = 0..=3（Little/Mid/Big/Prime）；`cap_khz` = 0 解除本来源限频、
/// >0 上限（内核聚合面取非零最小值）。
#[no_mangle]
pub extern "C" fn berry_power_cap_commit(
    process: Handle,
    tier: u8,
    cap_khz: u32,
) -> Status {
    unsafe { sys(nr::POWER_CAP_COMMIT, process as usize, tier as usize, cap_khz as usize, 0, 0, 0) }
}

/// 0x66（CP-10 PM governor 剩余件：uclamp 内核写通道）：PM 服务把全局
/// UClamp 下限写进内核调度器。门控 Process `RIGHT_MANAGE`；
/// `uclamp_min` = 0 解除本来源提频、1..=1024 全局下限（所有任务的
/// effective_uclamp_min 与它取 max，再受各自 uclamp_max 钳位——不破
/// 后台/维护档的上限钳位）。
#[no_mangle]
pub extern "C" fn berry_power_uclamp_commit(
    process: Handle,
    uclamp_min: u32,
) -> Status {
    unsafe { sys(nr::POWER_UCLAMP_COMMIT, process as usize, uclamp_min as usize, 0, 0, 0, 0) }
}

/// 0x42（cbox 刀 1，`plans/cbox/design.md`）：黑匣子崩溃记录排液——全量快照
/// copy-out（12B 头 {ver,total,stored} + 104B/条按 seq 升序）。cap==0 = 尺寸
/// 查询（`*out_len` = 所需字节）；快照非消费——记录永驻至槽位轮转，seq 去重
/// 归调用方自持。无 right 门（诊断几何面）。
#[no_mangle]
pub extern "C" fn berry_cbox_drain(buf: *mut u8, cap: u32, out_len: *mut u32) -> Status {
    unsafe { sys(nr::CBOX_DRAIN, buf as usize, cap as usize, out_len as usize, 0, 0, 0) }
}

/// 0x3B（C-4b）：外部终止进程（kill/Ctrl-C 内核原语）。`code` 落为该进程
/// 退出码（父侧收割同 process_exit 面：wait TERMINATED → get_exit_code）。
/// 门控 Process MANAGE；自杀 -EBADSTATE（退自己走 berry_process_exit）；
/// 已终止 -EBADSTATE。
#[no_mangle]
pub extern "C" fn berry_process_terminate(process: Handle, code: i32) -> Status {
    unsafe { sys(nr::PROCESS_TERMINATE, process as usize, code as usize, 0, 0, 0, 0) }
}

/// 调度 1.1（0x3E）：冻结 Process（options=0）或 Thread（bit0
/// `SINGLE_THREAD`，目标须先以 `SCHED_FLAG_FREEZE_READY` 自证）。出参为
/// SuspendToken；最后一个 token 经 `berry_handle_close` 关闭时解冻。
#[no_mangle]
pub extern "C" fn berry_process_suspend(
    target: Handle,
    options: u32,
    token: *mut Handle,
) -> Status {
    unsafe {
        sys(
            nr::PROCESS_SUSPEND,
            target as usize,
            options as usize,
            token as usize,
            0,
            0,
            0,
        )
    }
}

/// options 低 8 位 = berry_intent（ADR #42 占位；v1 内核只收 0）。
#[no_mangle]
pub extern "C" fn berry_thread_create(process: Handle, options: u32, out: *mut Handle) -> Status {
    unsafe { sys(nr::THREAD_CREATE, process as usize, options as usize, out as usize, 0, 0, 0) }
}

/// T-1 落地（多线程首刀）：投入运行**非首线程**（首线程随 `process_start`；
/// Zircon zx_thread_start 同形四参）。门控 Thread MANAGE；所属 Process 须已
/// start 且 Alive（否则 -EBADSTATE）；`arg` 落新线程 x0（与首线程 bootstrap
/// 迁移值对称——pthread 层递 (fn, arg) 的载体）；线程入口不得返回（返回 =
/// fault 杀兜底）。
#[no_mangle]
pub extern "C" fn berry_thread_start(thread: Handle, entry: usize, sp: usize, arg: usize) -> Status {
    unsafe { sys(nr::THREAD_START, thread as usize, entry, sp, arg, 0, 0) }
}

/// ABI 形状 `-> !`；内核 0x36 已随 Plan B v0.5 实现（v1 单线程 ⇒ 等价
/// process_exit(0)，Zircon last-thread 语义——任务不返）。自旋同上仅防御。
#[no_mangle]
pub extern "C" fn berry_thread_exit() -> ! {
    unsafe { sys(nr::THREAD_EXIT, 0, 0, 0, 0, 0, 0) };
    loop {
        core::hint::spin_loop();
    }
}

/// deadline = 绝对 MONOTONIC 纳秒（与 clock_read 对称；已过点立即返 0）。
#[no_mangle]
pub extern "C" fn berry_thread_sleep(deadline: Time) -> Status {
    #[cfg(all(feature = "x86-guest-clock", target_arch = "x86_64", target_env = "musl"))]
    {
        // x86 guest: the kernel sleeps on the same PIT tick source.
        return unsafe { x86_guest::__berry_x86_thread_sleep(deadline) };
    }
    #[cfg(not(all(feature = "x86-guest-clock", target_arch = "x86_64", target_env = "musl")))]
    unsafe { sys(nr::THREAD_SLEEP, deadline as usize, 0, 0, 0, 0, 0) }
}

/// 0x63 timer_set（Wave 2CJ——CP-11 剩余项「zx_timer_set 形三元组 syscall
/// ABI」的 v1 单形）。
///
/// - `deadline`：绝对 MONOTONIC 纳秒（已过点立即返 0——poll 语义）
/// - `slack_ns`：本任务**下一次睡眠**的显式 timer slack 帽（LATE-only；
///   0 = exact 逃生舱；上限 999,999,999 ns）
/// - `slack_policy`：v1 单形 LATE-only（恒 0；非 0 → -ENOTSUP）
///
/// 零 handle（当前线程自面）。
#[no_mangle]
pub extern "C" fn berry_timer_set(deadline: Time, slack_ns: u64, slack_policy: u8) -> Status {
    unsafe {
        sys(
            nr::TIMER_SET,
            deadline as usize,
            slack_ns as usize,
            slack_policy as usize,
            0,
            0,
            0,
        )
    }
}

/// 调度 1.1（0x3C）：声明/更新调度属性。目标可为 Thread（覆盖）或 Process
///（该进程线程默认）；需 `RIGHT_SET_POLICY`。S1 存储面，S2/S5 消费。
#[no_mangle]
pub extern "C" fn berry_sched_setattr(target: Handle, attr: *const SchedAttr) -> Status {
    unsafe { sys(nr::SCHED_SETATTR, target as usize, attr as usize, 0, 0, 0, 0) }
}

/// 调度 1.1（0x3D）：查询 effective 调度属性。目标可为 Thread/Process；
/// 需 `RIGHT_INSPECT`。`attr.size` 入参 = 调用方缓冲长度。目标已退出
///（进程已退；或线程已退，或线程的属主进程已退）→ -EBADSTATE，是合法
/// 返码不是链断；线程自退只会发生在 start 之后，但属主进程可以在本线程
/// start 之前被 terminate，此时同样得 -EBADSTATE。自查（目标 = 调用线程
/// 自身）且为 deadline 任务时，`deadline_ns` 与 `budget_ns` 覆写为绝对
/// MONOTONIC 截止时刻与剩余预算。
#[no_mangle]
pub extern "C" fn berry_sched_getattr(target: Handle, attr: *mut SchedAttr) -> Status {
    unsafe { sys(nr::SCHED_GETATTR, target as usize, attr as usize, 0, 0, 0, 0) }
}

/// 调度 1.1（0x3F）：主动让出当前时间片；无 handle/参数；无可跑任务时立即
/// 返回 0。
#[no_mangle]
pub extern "C" fn berry_thread_yield() -> Status {
    unsafe { sys(nr::THREAD_YIELD, 0, 0, 0, 0, 0, 0) }
}

/// CP-08 util 通道首环（0x40，OQ-8 通道形态首裁快照 pull 先行）：per-CPU
/// util EWMA 快照读。`util` = u32 LE 数组出参（0..=1024——与调度器
/// capacity/EM capacity 同尺度；生产侧 = 内核 `sched/src/util.rs` 唯一读出口
/// `cpu_util`），`count` = 槽位数。**返回 >0 = 实写槽位数**（恰 = 内核核数
/// `UTIL_NR_CPU`——调用方可以此探核数；count-wins 口径同
/// `pager_supply_mapped_table`），count < 核数 → -EINVAL，坏指针 →
/// -EFAULT。零 handle 零权利位（系统级遥测读面——统计信号非对象内容）。
///
/// 消费先例 = berry-power（快照→`UtilTrack::ingest_snapshot` 逐核折叠；
/// EWMA 折叠数学单源 berry-emface）。
#[no_mangle]
pub extern "C" fn berry_sched_util_snapshot(util: *mut u32, count: usize) -> Status {
    unsafe { sys(nr::SCHED_UTIL_SNAPSHOT, util as usize, count, 0, 0, 0, 0) }
}

// —— 遥测（0x84 telemetry_open op 域：klog 快照首域 + memstat 定长快照
// 第二档 + 双族环快照第三档〔环读口刀〕+ WakeSrc 槽表纯镜像第四档〔槽表
// 读口刀〕+ 全体在役任务快照第五档〔进程账读口刀〕在役；后续波次自 op=5
// 起按落地序取号，不预留）——

/// 0x84：v3 号提前实现（klog 快照首域翻真）。abi.toml 在册但 stage=v3——
/// 常量层只产 v1/1.1 行（gen_abi.py defined 集），`nr::TELEMETRY_OPEN` 不
/// 存在，故本文件私有字面量封 svc（POLICY_BIND_NR 同款先例；v3 常量层
/// 落地后换 `nr::` 常量名——同内核派发注）。
const TELEMETRY_OPEN_NR: usize = 0x84;

/// 0x84 op 域常量（klog=0 / memstat=1 / rings=2 / wsrc=3 / procstat=4）
/// 与五档出参形状——单源 [`berry_telface`] 转发，内核派发同引（消内核/
/// 用户双写；值与形状钉板在 telface host 测试）；头/段/行编解码纯函数
///（rings_hdr_read/ring_seg_read/wsrc_hdr_read/wsrc_row_read/
/// procstat_hdr_read/procstat_row_read）随同转发——消费方解析走同一具
///（U1 解析契约）。
pub use berry_telface::{
    HandleDumpEntryV1, HandleDumpV1, MemstatRec, ProcStatHdrV1, ProcStatRecV1, ProcessStatsV1,
    HANDLE_DUMP_MAGIC, HANDLE_DUMP_MAX, HANDLE_DUMP_VERSION, RingSegV1, RingsHdrV1,
    RING_FAMILY_SWITCH, RING_FAMILY_WAKE, REASON_SIGNALED, REASON_TIMEOUT, SwitchRec,
    TELEMETRY_OP_KLOG, TELEMETRY_OP_MEMSTAT, TELEMETRY_OP_PROCSTAT, TELEMETRY_OP_RINGS,
    TELEMETRY_OP_RINGS_V2, TELEMETRY_OP_WSRC, TELEMETRY_RINGS_MAX, TELEMETRY_RINGS_V2_MAX,
    TELEMETRY_WSRC_MAX, TELEMETRY_PROCSTAT_MAX, WakeRec, WakeSrcRecV1, WsrcHdrV1,
    process_stats_read, process_stats_write, procstat_hdr_read, procstat_row_read,
    ring_seg_read, rings_hdr_read, wsrc_hdr_read, wsrc_row_read,
};

/// `berry_telemetry_klog_snapshot(buf, len)`（0x84 op=0，阶段五第 17 步
/// bsh dmesg 消费面）：读内核日志字节环到 `buf`，**返回 >0 = 实写字节数**
/// （CPU 序拼接、环内旧→新、每环贡献最新 min(环内有效字节扣除 128B 热尾容错窗, 余量) 字节；返回 0 = 两环皆空/读窗不稳的诚实空——dmesg 尾部
/// 语义）；op 域外 → -ENOTSUP、len=0/超 16KiB 单读帽 → -EINVAL、坏指针
/// → -EFAULT。零 handle 零权利位（系统级遥测读面——`berry_sched_util_
/// snapshot` 同族口径）。
#[no_mangle]
pub extern "C" fn berry_telemetry_klog_snapshot(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_KLOG as usize, buf as usize, len, 0, 0, 0) }
}

/// `berry_telemetry_memstat_snapshot(out)`（0x84 op=1，遥测 v3 首件——
/// bsh `free` 消费面）：RAM 五域定长快照写入 `*out`（[`MemstatRec`] 40B
/// ——total/reserved/alloc/free/committed 页数；`free_pages` 是内核读点
/// 派生域，消费方可以 total − reserved − alloc 自验）。**返回 40 = 实写
/// 字节数**（尾追追加律：未来扩形旧调用方恒收 40B v1 前缀，返回值自证
/// 所得）；len 由包装内部钉 `size_of::<MemstatRec>()`，调用方只供出参槽
/// （`berry_clock_read` 结构体出参同层先例）；坏指针 → -EFAULT，负
/// errno 透传。零 handle 零权利位（系统级遥测读面——klog 同族口径）。
#[no_mangle]
pub extern "C" fn berry_telemetry_memstat_snapshot(out: *mut MemstatRec) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_MEMSTAT as usize, out as usize, core::mem::size_of::<MemstatRec>(), 0, 0, 0) }
}

/// `berry_telemetry_rings_snapshot(buf, len)`（0x84 op=2，环读口刀——
/// berryctl trace 消费面）：per-CPU 切换环＋唤醒环四段一体快照写入
/// `buf`，**返回实写字节数（≥ 32 头自证）**或负 errno 透传；len < 32 →
/// -EINVAL（内核执法），无上帽（变长填充返回值自证——klog 裸缓冲透传
/// 同形第三件，buf/len 字节直传）。
///
/// 布局 = 32B 头 [`RingsHdrV1`]＋每环 24B 段描述符 [`RingSegV1`]＋变长
/// 载荷（CPU 序段序 switch c0→c1→wake c0→c1、段内旧→新、整条粒度截
/// 尾）。**尽力一致契约**：逐环一致（每环单 seqlock 版本窗整块拷）或整
/// 环诚实弃（count=0 而 total 照出——降级可判 total>0 ∧ count==0，空可
/// 判 total==0），四环间无一致保证（各环独立快照时刻——跨段非时序归并
/// 读方自知）；丢包可派生每环 total − min(total, ring_len)。
///
/// 头/段解析契约 = [`berry_telface`] 编解码纯函数（[`rings_hdr_read`]/
/// [`ring_seg_read`]——host 钉板即单源）；条目（[`SwitchRec`] 24B/
/// [`WakeRec`] 32B）按 telface 钉板偏移 LE 手解。尾追追加律：未来扩形
/// 走头尾追或新 op 值，旧调用方恒收 v1 前缀。零 handle 零权利位（系统级
/// 遥测读面——klog/memstat 同族口径）。
#[no_mangle]
pub extern "C" fn berry_telemetry_rings_snapshot(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_RINGS as usize, buf as usize, len, 0, 0, 0) }
}

/// `berry_telemetry_rings_snapshot_v2(buf, len)`（0x84 op=7，Wave 2BP——
/// 16 核全域双族环快照）：布局与 op=2 同形（32B 头 + 每环 24B 段 + 变长
/// 载荷），差异只在段数（32 段：2 族 × 16 CPU）与头（`version=2`、
/// `ring_cpus=16`）。**返回实写字节数（≥ 32 头自证）**或负 errno 透传；
/// len < 32 → -EINVAL（内核执法），无上帽（变长填充返回值自证）。
///
/// V1 op=2 ABI 冻结不动（旧消费方恒收 2 环 v1 前缀）；全域 16 核读口
/// 走本 op。头/段解析契约 = [`berry_telface`] 编解码纯函数
///（[`rings_hdr_read`]/[`ring_seg_read`]——host 钉板即单源）。零 handle
/// 零权利位（系统级遥测读面——klog/rings 同族口径）。
#[no_mangle]
pub extern "C" fn berry_telemetry_rings_snapshot_v2(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_RINGS_V2 as usize, buf as usize, len, 0, 0, 0) }
}

/// `berry_telemetry_wsrc_snapshot(buf, len)`（0x84 op=3，槽表读口刀——
/// berryctl powertop 消费面）：WakeSrc 源槽表全表纯镜像快照写入 `buf`，
/// **返回实写字节数（≥ 40 头自证）**或负 errno 透传；len < 40 → -EINVAL
/// （内核执法），无上帽（整行粒度截尾＋返回值自证——klog 裸缓冲透传同形
/// 第四件，buf/len 字节直传）。
///
/// 布局 = 40B 头 [`WsrcHdrV1`]＋128×64B 定长平数据镜像行 [`WakeSrcRecV1`]
///（满载 [`TELEMETRY_WSRC_MAX`]；行号即源值——值直索引 0..=0x7F 零 src
/// 域，头 `slots`/`rec_size` 自述几何，**条目步进按头 rec_size 自述走读**
/// ＝消费方跨版本走读锚）。尾追追加律：未来扩形走头尾追或新 op 值，旧
/// 调用方恒收 v1 前缀。零 handle 零权利位（系统级遥测读面——klog/rings
/// 同族口径）。
///
/// **一致性契约（G6——逐槽逐字段独立原子读、非一致快照，如实文档化）**：
/// 单调族（wakes/irq_count/no_waiter fetch_add、first_ts fetch_min、
/// last_ts fetch_max、flags fetch_or、merge_hal 单调 store）中途读恒得
/// 某个真实持过的值，无回退无撕裂；非单调族（last_woken_id/last_ack_ts
/// 定宽 store）可旧可新不撕；跨字段错位可能（wakes 新于 last_ts 等）。
/// 装配序双不变式：头 `wake_acct_n` 先读（Acquire）后扫槽 ⇒ 瞬态恒
/// Σ行wakes ≥ 头 wake_acct_n（一次广播可醒任意多任务，差值非固定帽——
/// `wake_acct_conserved` 读序的读者侧对偶）；头 `now_vct` 行读毕后取 ⇒
/// ≥ 任一行内时戳（CNTVCT 单调律——差分区间分母可安全夹上界）。
/// `first_ts == u64::MAX` 哨兵＝未触；**差分只许用单调族**（区间差精确
/// 自愈、不丢不双计）；戳字段单点语义（跨字段戳差是可旧可新单点代理非
/// 分布）；全记录一致窗不承诺（挂账维持）。trace_off 表照出（计数器族
/// 不随关——观测计数≠环记录面）；SGI×2/UNKNOWN 的 irq_count＝G1.5 boot
/// 尾单点并账快照非连续并账——差分对该三槽恒 0 是 v1 已知边界（连续并账
/// 挂 v2）。禁默示「全表烘焙一致像」。
#[no_mangle]
pub extern "C" fn berry_telemetry_wsrc_snapshot(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_WSRC as usize, buf as usize, len, 0, 0, 0) }
}

/// `berry_telemetry_procstat_snapshot(buf, len)`（0x84 op=4，进程账读口刀
/// ——berryctl ps --json 与 bsh ps 消费面）：全体在役任务快照写入 `buf`，
/// **返回实写字节数（≥ 40 头自证）**或负 errno 透传；len < 40 → -EINVAL
///（内核执法），无上帽（整行粒度截尾＋返回值自证——klog 裸缓冲透传同形
/// 第五件，buf/len 字节直传）。
///
/// 布局 = 40B 头 [`ProcStatHdrV1`]＋定宽 40B 行 [`ProcStatRecV1`]×行数
/// 动态（满载 [`TELEMETRY_PROCSTAT_MAX`] 5160B = 40+128×40；行粒度 =
/// per-TASK——任务集三并集 SLEEPQ+RQ0+RQ1；头 `rows`/`seen` 自述实发与
/// 遍历命中，**条目步进按头 rec_size 自述走读**＝消费方跨版本走读锚）。
/// 尾追追加律：未来扩形走头尾追或新 op 值，旧调用方恒收 v1 前缀。零
/// handle 零权利位（系统级遥测读面——klog/wsrc 同族口径）。
///
/// **一致性契约（G6——同窗一致快照，0x84 族首例，如实文档化）**：内核
/// SQ+RQ0+RQ1+KL 四锁窗（SVC 入口 SQ_RQ_TABLE 类终态正序预取）内行集与
/// 行内字段同窗定型——强于 op=2 逐环一致/op=3 逐字段非一致；**在跑段未
/// 结算 = cpu_ticks 诚实上界**（对核 EL0 在跑任务的本段时长未入账——
/// 差分消费单调自愈）；计数器族常开 trace_off 双态同值（无空头形无数值
/// 差）；Exited（REAPQ 瞬态）与 idle/park 语境（无 TCB）不在面；行键
/// comm+name_id 撞名不可区分（内核零任务号真源）——**差分只许用单调族**
///（cpu_ticks/switches/wakes 单调非减），禁默示「跨快照一致」；截尾契约
/// = 余量整 40B 行分、不足一行即止，seen>rows 即截断（seen 恒真）。
#[no_mangle]
pub extern "C" fn berry_telemetry_procstat_snapshot(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_PROCSTAT as usize, buf as usize, len, 0, 0, 0) }
}

// —— 开机双模式（契约 2026-11-30 §6.2）：0x84 op=5 klog 跟随读、op=6 开机事件
// 环读、0x43 boot_event 投递与授予——op 号/头形状/记录编解码单源 berry-telface
// 转发（消费方解析走同一具；内核派发同引）。——

/// 0x84 op=5/6/8 的形状与编解码（`KLOG_FOLLOW_HDR`=48、`KlogFollowHdr`、
/// `BOOT_EV_HDR`=16、`BootRec`、`BOOT_EV_CAP`、`KLOG_FOLLOW_V2_HDR`=328、
/// `KlogFollowHdrV2`）随同转发。
pub use berry_telface::{
    klog_follow_hdr_read, klog_follow_hdr_write, klog_follow_hdr_v2_read,
    klog_follow_hdr_v2_write, boot_ev_hdr_read, boot_ev_hdr_write, boot_rec_read,
    boot_rec_write, KlogFollowHdr, KlogFollowHdrV2, BootRec, KLOG_FOLLOW_CPUS,
    KLOG_FOLLOW_CPUS_V2, KLOG_FOLLOW_HDR, KLOG_FOLLOW_V2_HDR, KLOG_FOLLOW_V2_MAX, BOOT_EV_CAP,
    BOOT_EV_HDR, BOOT_EV_REC, BOOT_EV_RING, TELEMETRY_OP_KLOGFOLLOW, TELEMETRY_OP_BOOTEV,
    TELEMETRY_OP_KLOGFOLLOW_V2,
};

/// `berry_telemetry_klog_follow(buf, len)`（0x84 op=5，开机双模式滚日志面——
/// guifbd bootlog 面消费）：`buf[0..48]` 是 `KlogFollowHdr`（调用方填 `cur*`，
/// 首次填 0 = 从环尾最新处开始），其后是数据段。内核逐 CPU Acquire 读 pos
/// 快照、`cur` 落后超过环长置 `gap`（bit i = 第 i 环）并从最旧一条起给、否则
/// 拷 `[cur, pos)` 增量；回填 `pos*`、`n*`、`gap`，数据按 CPU 序（先 CPU0 的
/// `n0` 字节、再 CPU1 的 `n1` 字节）。**返回实写总字节（头 + 数据）**；不丢
/// 128B 热尾（静默后末行 `LAUNCH ok` 读得到）。拒绝面：len<48 → -EINVAL、坏
/// 指针 → -EFAULT（已写段诚实保留、头未回填——调用方游标不动重试即重取）。
/// 零 handle 零权利位（系统级遥测读面）。
#[no_mangle]
pub extern "C" fn berry_telemetry_klog_follow(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_KLOGFOLLOW as usize, buf as usize, len, 0, 0, 0) }
}

/// `berry_telemetry_klog_follow_v2(buf, len)`（0x84 op=8，Wave 2BR——
/// 16 核全域 klog 跟随读）：`buf[0..328]` 是 `KlogFollowHdrV2`
///（调用方填 `cur*`，首次填 0 = 从环尾最新处开始），其后是数据段。
/// 内核逐 CPU Acquire 读 pos 快照、`cur` 落后超过环长置 `gap`
///（bit i = 第 i 环）并从最旧一条起给、否则拷 `[cur, pos)` 增量；
/// 回填 `pos*`、`n*`、`gap`，数据按 CPU 序（CPU0..CPU15）。
/// **返回实写总字节（头 + 数据）**；不丢 128B 热尾。拒绝面：
/// len<328 → -EINVAL、坏指针 → -EFAULT（已写段诚实保留、头未回填）。
/// 零 handle 零权利位（系统级遥测读面）。
///
/// Wave 2BS 起 `guifbd` bootlog 文字面默认走本读口（16 核全域——
/// `berry-bootlog::follow_v2` 消费；V1 op=5 ABI 冻结仍只导前 2 环，
/// 旧消费方恒收 2 环前缀）。
#[no_mangle]
pub extern "C" fn berry_telemetry_klog_follow_v2(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_KLOGFOLLOW_V2 as usize, buf as usize, len, 0, 0, 0) }
}

/// `berry_telemetry_bootev_follow(buf, len)`（0x84 op=6，开机事件环读——
/// guifbd 开机面消费）：`buf[0..16]` 是 `{ cursor u64, 保留零 }`（调用方填上次
/// 返回的 cursor，首次 0），其后是 `BootRec` 数组（16B/条）。**返回自 cursor
/// 起的新记录条数**（非字节——契约 §6.2）并回填新 cursor；游标落后超过环长
/// （256）从最老一条起给（条数 = 缓冲装得下的，最多 256）。len<16 → -EINVAL。
/// 所有进程可读、只读、零 handle 零权利位。
#[no_mangle]
pub extern "C" fn berry_telemetry_bootev_follow(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(TELEMETRY_OPEN_NR, TELEMETRY_OP_BOOTEV as usize, buf as usize, len, 0, 0, 0) }
}

/// `berry_boot_event(hproc_or_0, id, arg)`（0x43，开机双模式契约 §6.2）：开机
/// 事件环投递与角色授予，按首参分两用——
/// - `hproc_or_0 == 0` 是**投递**：要求调用方进程的 `boot_role` 为真（否则
///   -EACCES），`id` 必须是用户态可投的阶段 20..=28（否则 -EINVAL），内核查
///   表、盖时戳入环、返回 0。真值由表算出，投递者不自带数值。
/// - `hproc_or_0 != 0` 且 `id == 0` 是**授予**：要求调用者持目标 Process 的
///   `RIGHT_SET_POLICY`（与 `berry_sched_setattr` 同口径），把该进程的
///   `boot_role` 置真并返回 0；`id != 0` → -EINVAL。
///
/// 角色是进程级旗标，不继承子进程；授予点在 berry-exec（`SpawnSpec.boot_role`，
/// process_create 到 process_start 之间替调用方打一次）。阶段号常量见
/// `berry_telface::STAGE_*`。
#[no_mangle]
pub extern "C" fn berry_boot_event(hproc_or_0: Handle, id: u32, arg: u32) -> Status {
    unsafe { sys(nr::BOOT_EVENT, hproc_or_0 as usize, id as usize, arg as usize, 0, 0, 0) }
}

/// `berry_process_pledge` op：收紧第 `0..=3` 个 64-bit syscall 位图字。
pub const PLEDGE_MASK_W0: u32 = 0;
pub const PLEDGE_MASK_W1: u32 = 1;
pub const PLEDGE_MASK_W2: u32 = 2;
pub const PLEDGE_MASK_W3: u32 = 3;
/// `berry_process_pledge` op：单次不可逆锁定 EL0 `svc #0` 跳板 PC 区间 `[start, end)`。
pub const PLEDGE_SVC_TRAMPOLINE: u32 = 4;

/// 0x44：进程系统调用位图单调收紧与 EL0 `svc` 跳板区间不可逆锁定（API 1 防绕过底座）。
#[no_mangle]
pub extern "C" fn berry_process_pledge(hproc_or_0: Handle, op: u32, arg1: u64, arg2: u64) -> Status {
    unsafe {
        sys(
            nr::PROCESS_PLEDGE,
            hproc_or_0 as usize,
            op as usize,
            arg1 as usize,
            arg2 as usize,
            0,
            0,
        )
    }
}

// —— 策略注入（0x83：机制在内核、策略可插拔的带内接口——表形面（COMMIT/
// SHADOW_COMMIT）+ STATUS 面逐 op 包装）——

/// 用户态策略表条目（16B——与内核 `PolicyEntryABI`（`kernel/src/syscall.rs`）
/// 逐字段一致，`#[repr(C)]` 镜像；内核侧按 LE 字节流手工解码，偏移即 ABI）。
///
/// `weight` 内核侧夹紧 ±64（包络执法，不信任注入方自律）；0 键/重复/溢出由
/// `bind_gen` first-wins 语义丢弃；`_rsv`/未定义 `epp_flags` 位非 0 → -EINVAL
/// （options 纪律，调用方可清零修复）；单次收表 ≤ 128 条（`TBL_MAX` 限流 →
/// -E2BIG，诚实拒收不静默截断）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PolicyEntry {
    pub key: u64,
    pub weight: i32,
    pub placement: u8,
    /// bit0 = `POLICY_EPP_HAS`（带 EPP 覆盖），bit1 = `POLICY_EPP_VAL`
    /// （0 = Efficiency / 1 = Perf）；bit2.. 未定义（非 0 → -EINVAL）。
    pub epp_flags: u8,
    pub _rsv: u16,
}
const _: () = assert!(core::mem::size_of::<PolicyEntry>() == 16);
const _: () = assert!(core::mem::align_of::<PolicyEntry>() == 8);
// C-2a 钉板：偏移逐字段钉死（对内核 copy_from_user 后 from_le_bytes 的
// 手工解码位对位——key@0/weight@8/placement@12/epp_flags@13/_rsv@14）。
const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(PolicyEntry, key) == 0);
    assert!(offset_of!(PolicyEntry, weight) == 8);
    assert!(offset_of!(PolicyEntry, placement) == 12);
    assert!(offset_of!(PolicyEntry, epp_flags) == 13);
    assert!(offset_of!(PolicyEntry, _rsv) == 14);
};

/// `PolicyEntry.epp_flags` bit0：本条带 EPP 覆盖（bit1 才有意义）。
/// 镜像内核 `PE_EPP_HAS`（其又镜像 `sched/policy.rs` 私有 EPP_HAS）。
pub const POLICY_EPP_HAS: u8 = 1 << 0;
/// `PolicyEntry.epp_flags` bit1：EPP 取值（0 = Efficiency / 1 = Perf）。
/// 镜像内核 `PE_EPP_VAL`。
pub const POLICY_EPP_VAL: u8 = 1 << 1;

/// 用户态 band 位写路条目（16B——与内核 `PolicyBandEntryAbi`
/// （`kernel/src/syscall.rs`）逐字段一致，`#[repr(C)]` 镜像；
/// op=9 BAND_COMMIT 专用）。`band` 值域 0..=4（0 = 撤销覆盖，
/// 1..=4 = 显式带id）；`_pad` 非 0 → -EINVAL（options 纪律）。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct PolicyBandEntry {
    pub key: u64,
    pub band: u8,
    pub _pad: [u8; 7],
}
const _: () = assert!(core::mem::size_of::<PolicyBandEntry>() == 16);
const _: () = assert!(core::mem::align_of::<PolicyBandEntry>() == 8);
// C-2a 钉板：偏移逐字段钉死（key@0/band@8/_pad@9——对内核
// copy_from_user 后 from_le_bytes 的手工解码位对位）。
const _: () = {
    use core::mem::offset_of;
    assert!(offset_of!(PolicyBandEntry, key) == 0);
    assert!(offset_of!(PolicyBandEntry, band) == 8);
    assert!(offset_of!(PolicyBandEntry, _pad) == 9);
};

/// op 词汇表（内核 0x83 dispatch）：1 COMMIT / 2 STATUS / 3 PROMOTE /
/// 4 DEMOTE / 5 UNBIND / 6 SHADOW_COMMIT / 7 PROFILE_COMMIT /
/// 8 PRESSURE_COMMIT / 9 BAND_COMMIT / 10 TIER_RECEIPT。
///
/// `op = 1`：COMMIT——整表提交为活跃策略快照（表形参走
/// [`berry_policy_bind`]；op=6 SHADOW_COMMIT 同形，比照对象换 shadow 谱系）。
pub const POLICY_OP_COMMIT: u64 = 1;

/// `op = 9`：BAND_COMMIT——band 位写路（CP-13 v3 / Wave 2DC）：
/// `PolicyBandEntry` 合并式换装（活跃快照整份拷贝 + 逐键改 band——
/// 既有键保 weight/EPP/placement、缺席键 band-only 插入；
/// `band = 0` 撤销覆盖）。见 [`berry_policy_bind_band`]。
pub const POLICY_OP_BAND_COMMIT: u64 = 9;

/// `op = 2`：STATUS——双谱系世代 + 调用者自身策略键一次读全（见
/// [`berry_policy_status`]）。
pub const POLICY_OP_STATUS: u64 = 2;

/// `op = 8`：运行期压力整快照换装（只增 ABI 包装，不改既有 op）。
pub const POLICY_OP_PRESSURE_COMMIT: u64 = 8;

/// `op = 10`：同代六端执行回执只读。
pub const POLICY_OP_TIER_RECEIPT: u64 = 10;

/// op=8 用户态镜像（内核 `RuntimePressureAbi`，恰 16B）。
///
/// `RuntimePressure` 的语义字段来自 berry-tierface；这里保留 ABI 的 6B
/// 尾垫，避免把 Rust `bool` 布局直接暴露到 syscall。所有保留字节必须为 0。
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RuntimePressureAbi {
    pub thermal_level: u8,
    pub battery_pct: u8,
    pub on_ac_power: u8,
    pub power_reserve: u8,
    pub power_mode: u8,
    pub mem_pressure: u8,
    pub wake_flood_active: u8,
    pub gpu_fault_fallback: u8,
    pub reduce_motion: u8,
    pub reduce_transparency: u8,
    pub _pad: [u8; 6],
}
const _: () = assert!(core::mem::size_of::<RuntimePressureAbi>() == 16);
const _: () = assert!(core::mem::align_of::<RuntimePressureAbi>() == 1);

/// op=10 回执结构直接复用 tierface 单源（`#[repr(C)]`，24B）。
const _: () = assert!(core::mem::size_of::<TierReceipt>() == 24);

impl RuntimePressureAbi {
    /// 从 tierface 语义快照落 ABI 字节面；不做值域放宽或静默修正。
    pub const fn from_pressure(p: &berry_tierface::RuntimePressure) -> Self {
        Self {
            thermal_level: p.thermal_level,
            battery_pct: p.battery_pct,
            on_ac_power: p.on_ac_power as u8,
            power_reserve: p.power_reserve as u8,
            power_mode: p.power_mode,
            mem_pressure: p.mem_pressure,
            wake_flood_active: p.wake_flood_active as u8,
            gpu_fault_fallback: p.gpu_fault_fallback as u8,
            reduce_motion: p.reduce_motion as u8,
            reduce_transparency: p.reduce_transparency as u8,
            _pad: [0; 6],
        }
    }
}

impl From<berry_tierface::RuntimePressure> for RuntimePressureAbi {
    fn from(p: berry_tierface::RuntimePressure) -> Self {
        Self::from_pressure(&p)
    }
}

/// `op = 11`：只读原始 HardwareCaps（28B）快照；add-only，不改变旧 op。
pub const POLICY_OP_CAPS_READ: u64 = 11;

/// 0x83：v3 号提前实现（S6-b 最小 COMMIT 面）。abi.toml 在册但 stage=v3——
/// 常量层只产 v1/1.1 行（gen_abi.py defined 集），`nr::POLICY_BIND` 不存在，
/// 故本文件私有字面量封 svc（v3 常量层落地后换 `nr::` 常量名——同内核派发注）。
const POLICY_BIND_NR: usize = 0x83;

/// `berry_policy_bind(auth, op, tbl, count, gen, rsv)`（0x83 表形面：op=1
/// COMMIT / op=6 SHADOW_COMMIT）：用户态策略表注入（x1..x6 依次 = 六参）。
///
/// op=COMMIT：`tbl` = `&[PolicyEntry]` 首址、`count` = 条目数（0 = 空表提交
/// 合法——「接口在位、表空」）；内核 copy_from_user 整表拷入（无 TOCTOU）后
/// 逐条转换提交。`gen` = 世代数，**陈旧拒收**：gen ≤ 活跃世代 → -EAGAIN
/// （写者重放/乱序到达的旧表不得覆盖新表；活跃快照未动，调用方对账 gen 后
/// 携新 gen 重试；内核侧策略表满槽未受理同样 → -EAGAIN，三槽至多两核下不可达，
/// 此形活跃快照未动、同 gen 重试即成）。门控（arch-r2 起 2026-11-11，全 op 面）：`auth` = 持
/// `RIGHT_MANAGE` 权的 Process handle——内核三门控（在表 / 类型 Process /
/// 权利 MANAGE）在 op 分派之前，坏值/类型不符（含 auth=0 裸调）→ -EBADF、
/// 缺 MANAGE → -EACCES（对象不消费，纯资格面；持权者通常是 svcmgr/初始化
/// 服务）。`rsv` 须 0（非 0 → -EINVAL）。
#[no_mangle]
pub extern "C" fn berry_policy_bind(
    auth: Handle,
    op: u64,
    tbl: *const PolicyEntry,
    count: u64,
    gen: u64,
    rsv: u64,
) -> Status {
    unsafe {
        sys(
            POLICY_BIND_NR,
            auth as usize,
            op as usize,
            tbl as usize,
            count as usize,
            gen as usize,
            rsv as usize,
        )
    }
}

/// `berry_pressure_commit(auth, pressure)`（0x83 op=8）：提交完整运行期压力
/// 快照。内核按 op=8 原有语义做值域校验、整份换装与即时重投影；本 wrapper
/// 不写任何旧策略表/静态调度槽。
#[no_mangle]
pub extern "C" fn berry_pressure_commit(auth: Handle, pressure: *const RuntimePressureAbi) -> Status {
    unsafe {
        sys(
            POLICY_BIND_NR,
            auth as usize,
            POLICY_OP_PRESSURE_COMMIT as usize,
            pressure as usize,
            0,
            0,
            0,
        )
    }
}

/// `berry_tier_receipt_read(auth, out)`（0x83 op=10）：读回最近一次成功压力
/// 提交的同代 `TierReceipt`。只读回执；调用方必须核对 `out.gen` 与提交代号。
#[no_mangle]
pub extern "C" fn berry_tier_receipt_read(auth: Handle, out: *mut TierReceipt) -> Status {
    unsafe {
        sys(
            POLICY_BIND_NR,
            auth as usize,
            POLICY_OP_TIER_RECEIPT as usize,
            out as usize,
            0,
            0,
            0,
        )
    }
}

/// `berry_policy_bind_band(auth, tbl, count, gen)`（0x83 op=9 BAND_COMMIT，
/// CP-13 v3 / Wave 2DC——band 位写路）：用户态 band 覆盖条目注入。
///
/// `tbl` = `&[PolicyBandEntry]` 首址、`count` = 条目数（0 = 空合并合法）；
/// 内核 copy_from_user 整表拷入（无 TOCTOU）后逐条转换提交。合并语义：
/// 活跃快照整份拷贝 + 逐键改 band（既有键保 weight/EPP/placement、
/// 缺席键 band-only 插入）；`band = 0` 撤销覆盖（回 `intent_effective`
/// 派生）。`gen` 须严格大于当前活跃世代（陈旧 → -EAGAIN，活跃快照未动，
/// 重读 STATUS 携新 gen 重试）。门控同 [`berry_policy_bind`]（全 op 面：
/// `auth` = 持 `RIGHT_MANAGE` 权的 Process handle）。
#[no_mangle]
pub extern "C" fn berry_policy_bind_band(
    auth: Handle,
    tbl: *const PolicyBandEntry,
    count: u64,
    gen: u64,
) -> Status {
    unsafe {
        sys(
            POLICY_BIND_NR,
            auth as usize,
            POLICY_OP_BAND_COMMIT as usize,
            tbl as usize,
            count as usize,
            gen as usize,
            0,
        )
    }
}

/// `berry_policy_status(auth, packed, self_key)`（0x83 op=2，S6-e STATUS 面）：
/// 双谱系世代 + 调用者自身策略键一次读全（写者对账/遥测）。门控同
/// [`berry_policy_bind`]（arch-r2 起，全 op 面）：`auth` = 持 `RIGHT_MANAGE`
/// 权的 Process handle，auth=0 裸调 → -EBADF（读面也在门后，出参不被写）；
/// p4 保留恒 0（非 0 → -EINVAL，options 纪律）。
///
/// `packed`（u64 出参，**必填**——内核无条件写出，NULL → -EFAULT）：
/// bit 0-31 = active gen、bit 32-63 = shadow gen（各截低 32 位）——内核
/// 单读窗打包（双谱系无撕裂），位布局是 ABI 冻结面（内核 ktest SH-6 钉板）。
/// `self_key`（u64 出参，**可选**——NULL 跳过）= 调用者自身策略键：v1 key
/// 载体即 `Task::proc_tag`（内核态指针，用户态不可合成、只可经此查询），
/// 内核经 `current_tag` 与 apply/weight_of 消费点同源读取——表里给自己
/// 加权前先对账「我是几号键」；内核任务/boot 期 = 0（哨兵键——表侧本就
/// 丢弃，诚实透出不伪装）。
///
/// 内核 op=2 另有 **p3 出参**（divergence 对账遥测：bit 0-31 =
/// divergence_count、bit 32-63 = shadow_eval_count——A/B 评估面，内核
/// ktest DV-5 钉板、宿主 `tools/policy_ab_eval.py` 消费）；本 wrapper 尚
/// 未暴露（恒传 0 = NULL 跳过），用户态 A/B 评估器落地时扩参。
#[no_mangle]
pub extern "C" fn berry_policy_status(auth: Handle, packed: *mut u64, self_key: *mut u64) -> Status {
    unsafe {
        sys(
            POLICY_BIND_NR,
            auth as usize,
            POLICY_OP_STATUS as usize,
            packed as usize,
            self_key as usize,
            0, // p3 保留
            0, // p4 保留（rsv）
        )
    }
}

/// `berry_tier_receipt(auth, out)`（0x83 op=10）：读取当前同代 TierReceipt
/// 24B 回执。`out` 必须指向可写的 `TierReceipt`；失败返回原始 Status。
#[no_mangle]
pub extern "C" fn berry_tier_receipt(auth: Handle, out: *mut TierReceipt) -> Status {
    unsafe {
        sys(
            POLICY_BIND_NR,
            auth as usize,
            POLICY_OP_TIER_RECEIPT as usize,
            out as usize,
            0,
            0,
            0,
        )
    }
}

/// `berry_caps_read(auth, out)`（0x83 op=11）：读取启动期冻结的完整
/// HardwareCaps 28B 原始快照。只读、add-only；策略分支仍由 tierface 输出。
#[no_mangle]
pub extern "C" fn berry_caps_read(auth: Handle, out: *mut HardwareCaps) -> Status {
    unsafe {
        sys(
            POLICY_BIND_NR,
            auth as usize,
            POLICY_OP_CAPS_READ as usize,
            out as usize,
            0,
            0,
            0,
        )
    }
}

// —— IPC / event ——

/// 一次建一对端点（两端均授 SEND|RECV|DUPLICATE）；出参先置 0 再写新值
/// （create 种子约定）。options：bit0 = `CHAN_OPT_NO_INTENT`，其余位 -EINVAL。
#[no_mangle]
pub extern "C" fn berry_channel_create(options: u32, out0: *mut Handle, out1: *mut Handle) -> Status {
    unsafe { sys(nr::CHANNEL_CREATE, options as usize, out0 as usize, out1 as usize, 0, 0, 0) }
}

/// v1 非阻塞：满 -EBUSY；nbytes ≤ 256 / nhandles ≤ 8（超 -EINVAL；A2-3
/// 6→8——kernel `CHAN_HND_MAX` 同源）；随行
/// handle 逐个迁出调用者表（原值立即 -EBADF）；数组内重复值 -EINVAL；
/// 任一步失败 = 调用者表零变化。
#[no_mangle]
pub extern "C" fn berry_channel_send(
    ch: Handle,
    bytes: *const u8,
    nbytes: usize,
    handles: *const Handle,
    nhandles: usize,
) -> Status {
    #[cfg(all(feature = "x86-guest-stdio", target_arch = "x86_64", target_env = "musl"))]
    {
        return unsafe { x86_guest::__berry_x86_channel_send(ch, bytes, nbytes, handles, nhandles) };
    }
    #[cfg(not(all(feature = "x86-guest-stdio", target_arch = "x86_64", target_env = "musl")))]
    unsafe {
        sys(
            nr::CHANNEL_SEND,
            ch as usize,
            bytes as usize,
            nbytes,
            handles as usize,
            nhandles,
            0,
        )
    }
}

/// v1 非阻塞：空 -EAGAIN；`*nbytes`/`*nhandles` in-out（进 = 容量、出 =
/// 实际值；容量不足 -EINVAL 且消息保原样）；随行令牌入调用者表。
#[no_mangle]
pub extern "C" fn berry_channel_recv(
    ch: Handle,
    bytes: *mut u8,
    nbytes: *mut usize,
    handles: *mut Handle,
    nhandles: *mut usize,
) -> Status {
    #[cfg(all(feature = "x86-guest-stdio", target_arch = "x86_64", target_env = "musl"))]
    {
        return unsafe { x86_guest::__berry_x86_channel_recv(ch, bytes, nbytes, handles, nhandles) };
    }
    #[cfg(not(all(feature = "x86-guest-stdio", target_arch = "x86_64", target_env = "musl")))]
    unsafe {
        sys(
            nr::CHANNEL_RECV,
            ch as usize,
            bytes as usize,
            nbytes as usize,
            handles as usize,
            nhandles as usize,
            0,
        )
    }
}

/// `channel_recv_n` 槽布局镜像。真源 = kernel chanface `recvn.rs` 的
/// `RECV_N_MAX` / `RECV_N_SLOT_STRIDE` 与 `CHAN_MSG_MAX` / `CHAN_HND_MAX`
/// ——改值 = ABI 事故，真源同批改。这里是手抄而非依赖：berry-sys 属发布族
/// （CI 硬门 2b 对它的 path 依赖线计数钉死、path-only 零容忍），为四个冻结
/// 常量加一条跨工作区依赖不值当，沿用 netdproto 镜像 `CHAN_MSG_MAX` 的
/// 先例。两侧各用字面量钉冻结值（chanface 的 `stride_layout` 与本文件
/// `layout_mirrors_chanface` 都钉 304）——改真源必红一侧的测试。
pub const RECV_N_MAX: usize = 16;
/// 槽头长：`nbytes:u64` + `nhandles:u64` 出参（小端）。
pub const RECV_N_HDR_LEN: usize = 16;
/// 槽载荷区长（通道 inline 帽满形预储——任何合法消息恒容得下）。
pub const RECV_N_PAYLOAD_LEN: usize = 256;
/// 槽 handle 值区长（字节）。
pub const RECV_N_HANDLES_LEN: usize = 32;
/// 每槽 handle 值容量。
pub const RECV_N_HANDLES_MAX: usize = RECV_N_HANDLES_LEN / 4;
/// 槽距（镜像 kernel chanface `RECV_N_SLOT_STRIDE`）。
pub const RECV_N_SLOT_STRIDE: usize = RECV_N_HDR_LEN + RECV_N_PAYLOAD_LEN + RECV_N_HANDLES_LEN;

/// `channel_recv_n` 槽（8 字节对齐——槽距为 8 的倍数，槽数组逐槽对齐）。
#[repr(C, align(8))]
#[derive(Clone, Copy)]
pub struct RecvNSlot(pub [u8; RECV_N_SLOT_STRIDE]);

impl RecvNSlot {
    pub const ZERO: RecvNSlot = RecvNSlot([0; RECV_N_SLOT_STRIDE]);

    /// 槽头解码：`(nbytes, nhandles)`。任一越出本区容量 → `None`（腐坏槽，
    /// 调用方按病面弃置）。
    pub fn head(&self) -> Option<(usize, usize)> {
        let nbytes = u64::from_le_bytes(self.0[0..8].try_into().ok()?) as usize;
        let nhandles = u64::from_le_bytes(self.0[8..16].try_into().ok()?) as usize;
        if nbytes > RECV_N_PAYLOAD_LEN || nhandles > RECV_N_HANDLES_MAX {
            return None;
        }
        Some((nbytes, nhandles))
    }

    /// 载荷实长切片（头须先经 [`Self::head`] 判合法）。
    pub fn payload(&self) -> &[u8] {
        let (nbytes, _) = match self.head() {
            Some(h) => h,
            None => return &self.0[RECV_N_HDR_LEN..RECV_N_HDR_LEN],
        };
        &self.0[RECV_N_HDR_LEN..RECV_N_HDR_LEN + nbytes]
    }

    /// 第 `i` 个 handle 值（已入调用者句柄表的新值，小端）。
    pub fn handle(&self, i: usize) -> Option<Handle> {
        // 全程 checked：i 是 pub 入参，巨值不得回绕进载荷区读出伪句柄。
        let base = RECV_N_HDR_LEN
            .checked_add(RECV_N_PAYLOAD_LEN)?
            .checked_add(i.checked_mul(4)?)?;
        let raw = self.0.get(base..base.checked_add(4)?)?.try_into().ok()?;
        Some(u32::from_le_bytes(raw))
    }
}

/// 批量收（W3-Q97 排空式 0x57）：`ch` 的队列一次最多 `k_max`（1..=
/// [`RECV_N_MAX`]）条到 `msgs` 槽位数组（槽型 [`RecvNSlot`]，槽距
/// [`RECV_N_SLOT_STRIDE`]）。
///
/// 返回 0 = 成功，`*n_recv` = 实收条数：`0` = 队空（**不返 `-EAGAIN`**，
/// 与单发 recv 的队空语义不同），`1..=k_max` = 实收数，每槽头回写该条的
/// `nbytes`/`nhandles`。消息携句柄时句柄已入调用者句柄表，新值在槽的
/// handle 值区——调用方不接管须逐个关闭。中途失败（第 i 条消费出错）=
/// 返回错误码且 `*n_recv` = i-1（前 i-1 条已消费不回滚，败条原样留队）。
#[no_mangle]
pub extern "C" fn berry_channel_recv_n(
    ch: Handle,
    msgs: *mut u8,
    k_max: usize,
    n_recv: *mut usize,
) -> Status {
    unsafe {
        sys(
            nr::CHANNEL_RECV_N,
            ch as usize,
            msgs as usize,
            k_max,
            n_recv as usize,
            0,
            0,
        )
    }
}

#[cfg(test)]
mod recv_n_tests {
    use super::*;

    /// 造一个槽：头 + 载荷前缀 + 句柄值区。
    fn slot_with(nbytes: u64, nhandles: u64, payload: &[u8], handles: &[u32]) -> RecvNSlot {
        let mut s = RecvNSlot::ZERO;
        s.0[0..8].copy_from_slice(&nbytes.to_le_bytes());
        s.0[8..16].copy_from_slice(&nhandles.to_le_bytes());
        s.0[RECV_N_HDR_LEN..RECV_N_HDR_LEN + payload.len()].copy_from_slice(payload);
        for (i, h) in handles.iter().enumerate() {
            let base = RECV_N_HDR_LEN + RECV_N_PAYLOAD_LEN + i * 4;
            s.0[base..base + 4].copy_from_slice(&h.to_le_bytes());
        }
        s
    }

    #[test]
    fn layout_mirrors_chanface() {
        // kernel chanface recvn.rs：16 + CHAN_MSG_MAX(256) + CHAN_HND_MAX(8)*4。
        assert_eq!(RECV_N_SLOT_STRIDE, 304);
        assert_eq!(RECV_N_HDR_LEN + RECV_N_PAYLOAD_LEN + RECV_N_HANDLES_LEN, 304);
        assert_eq!(RECV_N_HANDLES_MAX, 8);
        assert_eq!(RECV_N_MAX, 16);
        // 三段各自钉字面量（不只钉和）。
        assert_eq!(RECV_N_HDR_LEN, 16);
        assert_eq!(RECV_N_PAYLOAD_LEN, 256);
        assert_eq!(RECV_N_HANDLES_LEN, 32);
        assert_eq!(core::mem::size_of::<RecvNSlot>(), RECV_N_SLOT_STRIDE);
        assert!(core::mem::align_of::<RecvNSlot>() >= 8);
        assert!(RecvNSlot::ZERO.0.iter().all(|&b| b == 0));
    }

    #[test]
    fn head_decodes_and_bounds() {
        let ok = slot_with(253, 0, &[0xAB; 253], &[]);
        assert_eq!(ok.head(), Some((253, 0)));
        assert_eq!(ok.payload().len(), 253);
        // 满幅合法。
        assert_eq!(slot_with(256, 8, &[0; 256], &[7; 8]).head(), Some((256, 8)));
        // 越界拒；头腐坏时 payload() 返空切片（不读载荷区）。
        assert_eq!(slot_with(257, 0, &[], &[]).head(), None);
        assert!(slot_with(257, 0, &[0xCD; 8], &[]).payload().is_empty());
        assert_eq!(slot_with(0, 9, &[], &[]).head(), None);
        // 零长消息：头合法（调用方按非应答弃置）。
        assert_eq!(RecvNSlot::ZERO.head(), Some((0, 0)));
        assert!(RecvNSlot::ZERO.payload().is_empty());
    }

    #[test]
    fn handle_values_little_endian() {
        let s = slot_with(4, 3, &[1, 2, 3, 4], &[0x11, 0x22, 0x33]);
        assert_eq!(s.handle(0), Some(0x11));
        assert_eq!(s.handle(2), Some(0x33));
        // 界 = 值区容量（8），不是本条 nhandles——实取几个由调用方按头循环。
        assert_eq!(s.handle(3), Some(0));
        assert_eq!(s.handle(RECV_N_HANDLES_MAX), None); // 越过值区
        // 巨 i 乘法加法全程 checked：回绕进载荷区的伪句柄值不得出现。
        assert_eq!(s.handle(usize::MAX), None);
        assert_eq!(s.handle(usize::MAX / 4), None);
        assert_eq!(s.handle(usize::MAX / 4 - 64), None);
        assert_eq!(s.payload(), &[1, 2, 3, 4]);
    }
}

/// v1：options 须 0（非 0 -EINVAL）；授 SIGNAL|DUPLICATE；出生信号全零。
#[no_mangle]
pub extern "C" fn berry_event_create(options: u32, out: *mut Handle) -> Status {
    unsafe { sys(nr::EVENT_CREATE, options as usize, out as usize, 0, 0, 0, 0) }
}

// —— 时间 ——

/// 单调钟纳秒（`clock_id` 须 `CLOCK_MONOTONIC`）。
///
/// **W3-Q106 vDSO fast path**：MONOTONIC 读内核映射的只读 vDSO 数据页
/// （固定 [`berry_vdsoface::VDSO_VA`]）+ EL0 直读 `cntvct_el0`
/// （`CNTKCTL_EL1.EL0VCTEN` 自 B-1 已开）+ 页内 freq 换算（与内核
/// `sys_clock_read` 逐位同式，单源 `berry-vdsoface`），**整号不陷 SVC**。
/// 页未就绪（magic/freq 域异常——结构性不可达，防御面）或 `clock_id`
/// 非 MONOTONIC（REALTIME 走 rtc 注入语义）→ 回落原 syscall 路径。
/// 一体构建契约：本 crate 与内核同 image 组装（vDSO 页由同仓内核 boot 期
/// 映入每个 AS）——「新用户态跑旧内核」不在支持面（crate 状态即
/// "the API moves with the kernel ABI"）。
#[no_mangle]
#[cfg(all(feature = "x86-guest-clock", target_arch = "x86_64", target_env = "musl"))]
pub extern "C" fn berry_clock_read(clock_id: u32, out: *mut Time) -> Status {
    // x86 guest: the kernel's PIT-quantised MONOTONIC clock (10 ms ticks).
    if clock_id != CLOCK_MONOTONIC {
        return -22; // EINVAL：x86 客机只有 MONOTONIC
    }
    unsafe { x86_guest::__berry_x86_clock_read(clock_id, out) }
}

#[cfg(not(all(feature = "x86-guest-clock", target_arch = "x86_64", target_env = "musl")))]
pub extern "C" fn berry_clock_read(clock_id: u32, out: *mut Time) -> Status {
    if clock_id == CLOCK_MONOTONIC {
        if let Some(ns) = vdso_monotonic_ns() {
            // SAFETY: out 契约同 syscall 路径（调用方供可写 Time 槽）。
            unsafe { *out = ns };
            return 0;
        }
    }
    unsafe { sys(nr::CLOCK_READ, clock_id as usize, out as usize, 0, 0, 0, 0) }
}

/// vDSO fast path 本体：读页头（magic+freq）→ `mrs cntvct_el0` → 同式换算。
/// 页无效（旧页/未就绪）→ `None`（调用方回落 syscall）。
#[inline]
#[cfg_attr(all(feature = "x86-guest-clock", target_arch = "x86_64", target_env = "musl"),
           allow(dead_code))] // x86 客机走内核 PIT 时钟，vDSO 快路径整条不在
fn vdso_monotonic_ns() -> Option<Time> {
    // 非 aarch64（x86_64 host 测试面）：没有 CNTVCT_EL0 可读、页也不在——快路径
    // 整体不在，走「页未就绪」同一出口回落 syscall。`mrs` 不按架构裁掉的话，
    // host 测试面在 x86_64 宿主上编译即红（invalid instruction mnemonic）。
    #[cfg(not(target_arch = "aarch64"))]
    {
        return None;
    }
    #[cfg(target_arch = "aarch64")]
    {
        // SAFETY: 页由内核 boot 期映射（一体构建契约，见 berry_clock_read 注），
        // 只读 16B 头 + 非对齐宽容（volatile 防 LLVM 假定重读合并）。
        let head: [u8; 16] = unsafe { core::ptr::read_volatile(berry_vdsoface::VDSO_VA as *const [u8; 16]) };
        if !berry_vdsoface::page_ready(head) {
            return None;
        }
        let freq = u64::from_le_bytes([
            head[8], head[9], head[10], head[11], head[12], head[13], head[14], head[15],
        ]);
        let ticks: u64;
        // SAFETY: 只读计数器（EL0VCTEN 门自 kernel timer::init 已开）。
        unsafe { core::arch::asm!("mrs {}, cntvct_el0", out(reg) ticks, options(nostack, preserves_flags)) };
        berry_vdsoface::ticks_to_ns(ticks, freq)
    }
}

// —— 信号（A7-4 段②，协同式用户态投递——libc `signal.rs` 消费）——

/// 向进程 pending 集位置位（幂等 = POSIX 标准信号合并）。`h=0` → 当前进程
/// （raise 面，零 handle 需求）；`h≠0` 门控 Process **MANAGE**。sig ∈ 1..=64
/// （else -EINVAL）；目标非 Alive -EBADSTATE。**不唤醒目标**——投递执行在
/// 用户态 libc（延迟档，A7-4 §2 方案 B）。
#[no_mangle]
pub extern "C" fn berry_signal_send(process: Handle, sig: u32) -> Status {
    unsafe { sys(nr::SIGNAL_SEND, process as usize, sig as usize, 0, 0, 0, 0) }
}

/// 原子取走当前进程 pending 集（swap(0) 语义——取后内核位清零）。`out`
/// = u64 位图（信号 n = 位 n-1）；出参写失败不消费。零 handle 面。
#[no_mangle]
pub extern "C" fn berry_signal_take(pending: *mut u64) -> Status {
    unsafe { sys(nr::SIGNAL_TAKE, pending as usize, 0, 0, 0, 0, 0) }
}

// —— 电源（桌面UX刀D——guest 内关机最小闭环，审计 02 号 M3）——

/// 整机下电（PSCI SYSTEM_OFF 0x84000008 经 HVC）。成功 = **不归**（整机
/// 退出——QEMU 走 `qemu_system_shutdown_request`）；返回 0 结构性不可达；
/// 非 0（-ENOTSUP）= conduit 死（EFI handoff / 非 EL1 / 无 PSCI——内核
/// probe 缓存门）或固件拒收——调用方诚实降级（launcher 提示 / berryctl
/// 退 1）。零参数零出参；v1 无门控（单用户仿真系统，门控随 I3 刀）。
#[no_mangle]
pub extern "C" fn berry_power_off() -> Status {
    unsafe { sys(nr::POWER_OFF, 0, 0, 0, 0, 0, 0) }
}

/// Wave 0 W0-8c：从内核 ChaCha20 CSPRNG 抽取密码学级随机字节（单次上限 4096 字节）。
#[no_mangle]
pub extern "C" fn berry_cprng_draw(buf: *mut u8, len: usize) -> Status {
    unsafe { sys(nr::CPRNG_DRAW, buf as usize, len, 0, 0, 0, 0) }
}

pub use berry_telface::syscall_trace::SYSCALL_TRACE_MAX_CALLS;
use berry_telface::syscall_trace::{SYSCALL_TRACE_ENABLE, SYSCALL_TRACE_GIFT, SYSCALL_TRACE_READ};

#[cfg(all(feature = "x86-guest-trace", target_arch = "x86_64", target_env = "musl"))]
#[repr(C)]
#[derive(Clone, Copy)]
struct X86TraceRequest {
    version: u64,
    auth: u64,
    op: u64,
    gift: u64,
    calls: u64,
    buffer: u64,
    length: u64,
    out: u64,
}

#[cfg(all(feature = "x86-guest-trace", target_arch = "x86_64", target_env = "musl"))]
unsafe fn x86_trace_call(req: &mut X86TraceRequest) -> Status {
    x86_guest::__berry_x86_trace_call(req as *mut X86TraceRequest as *mut u8)
}

/// 0x83 op=12: NULL/0 queries the retained event count. Otherwise copy a
/// complete v1 receipt, oldest first, returning bytes written (non-consuming).
#[no_mangle]
pub extern "C" fn berry_syscall_trace_read(auth: Handle, out: *mut u8, len: usize) -> Status {
    #[cfg(all(feature = "x86-guest-trace", target_arch = "x86_64", target_env = "musl"))]
    {
        let mut req = X86TraceRequest { version: 1, auth: auth as u64, op: SYSCALL_TRACE_READ, gift: 0,
            calls: 0, buffer: out as u64, length: len as u64, out: 0 };
        return unsafe { x86_trace_call(&mut req) };
    }
    #[cfg(not(all(feature = "x86-guest-trace", target_arch = "x86_64", target_env = "musl")))]
    unsafe { sys(POLICY_BIND_NR, auth as usize, SYSCALL_TRACE_READ as usize, out as usize, len, 0, 0) }
}

/// 0x83 op=13: a privileged launcher can issue one transfer-only debug Event per armed boot.
#[no_mangle]
pub extern "C" fn berry_syscall_trace_gift(auth: Handle, out: *mut Handle) -> Status {
    #[cfg(all(feature = "x86-guest-trace", target_arch = "x86_64", target_env = "musl"))]
    {
        let mut req = X86TraceRequest { version: 1, auth: auth as u64, op: SYSCALL_TRACE_GIFT, gift: 0,
            calls: 0, buffer: 0, length: 0, out: out as u64 };
        return unsafe { x86_trace_call(&mut req) };
    }
    #[cfg(not(all(feature = "x86-guest-trace", target_arch = "x86_64", target_env = "musl")))]
    unsafe { sys(POLICY_BIND_NR, auth as usize, SYSCALL_TRACE_GIFT as usize, out as usize, 0, 0, 0) }
}

/// 0x83 op=14: consume the Event, tracing only this thread for `calls` returning SVCs.
#[no_mangle]
pub extern "C" fn berry_syscall_trace_enable(auth: Handle, gift: Handle, calls: usize) -> Status {
    #[cfg(all(feature = "x86-guest-trace", target_arch = "x86_64", target_env = "musl"))]
    {
        let mut req = X86TraceRequest { version: 1, auth: auth as u64, op: SYSCALL_TRACE_ENABLE, gift: gift as u64,
            calls: calls as u64, buffer: 0, length: 0, out: 0 };
        return unsafe { x86_trace_call(&mut req) };
    }
    #[cfg(not(all(feature = "x86-guest-trace", target_arch = "x86_64", target_env = "musl")))]
    unsafe { sys(POLICY_BIND_NR, auth as usize, SYSCALL_TRACE_ENABLE as usize, gift as usize, calls, 0, 0) }
}

// x86 12.9a private runtime primitive entry point. Unlike the legacy stdio
// stubs this takes exactly one pointer (rdi) to a validated request block;
// keeping the transport in its own section lets check-x86 audit it as one
// add-only tag without changing any public syscall number.
#[cfg(all(feature = "x86-guest-ipc", target_arch = "x86_64", target_env = "musl"))]
core::arch::global_asm!(
    ".pushsection .text.berry_x86_ipc,\"ax\",@progbits",
    ".globl __berry_x86_ipc",
    ".hidden __berry_x86_ipc",
    ".type __berry_x86_ipc,@function",
    "__berry_x86_ipc:",
    "    movl ${word}, %eax",
    "    syscall",
    "    ret",
    ".size __berry_x86_ipc, .-__berry_x86_ipc",
    ".popsection",
    word = const x86_wire::IPC,
    options(att_syntax),
);

#[cfg(all(feature = "x86-guest-ipc", target_arch = "x86_64", target_env = "musl"))]
pub use x86_wire::{X86IpcRequest, IPC_CHANNEL_CREATE, IPC_CHANNEL_RECV, IPC_CHANNEL_SEND, IPC_VMO_CREATE, IPC_VMO_MAP, IPC_VMO_READ, IPC_VMO_WRITE, IPC_WAIT_ONE};

#[cfg(all(feature = "x86-guest-ipc", target_arch = "x86_64", target_env = "musl"))]
/// Submit one x86 runtime primitive request and return the kernel status.
#[inline]
pub fn x86_ipc(req: &mut X86IpcRequest) -> Status {
    extern "C" {
        fn __berry_x86_ipc(req: *mut X86IpcRequest) -> Status;
    }
    // SAFETY: the caller owns the request and the kernel validates its complete
    // range before touching any operation-specific pointer.
    unsafe { __berry_x86_ipc(req) }
}

// Private to the pinned x86 exec variant, separate from the public C ABI.
#[cfg(all(feature = "x86-guest-spawn", target_arch = "x86_64", target_env = "musl"))]
pub use x86_wire::X86FbInfo;

#[cfg(all(feature = "x86-guest-spawn", target_arch = "x86_64", target_env = "musl"))]
core::arch::global_asm!(
    ".pushsection .text.berry_x86_fb,\"ax\",@progbits",
    ".globl __berry_x86_guest_fb",
    ".hidden __berry_x86_guest_fb",
    ".type __berry_x86_guest_fb,@function",
    "__berry_x86_guest_fb:",
    "    movl ${word}, %eax",
    "    syscall",
    "    ret",
    ".size __berry_x86_guest_fb, .-__berry_x86_guest_fb",
    ".popsection",
    word = const x86_wire::FB,
    options(att_syntax),
);

/// The diagnostic, if requested, is a kernel store; the alias remains read-only
/// and is revoked across child runs and at exit.
#[cfg(all(feature = "x86-guest-spawn", target_arch = "x86_64", target_env = "musl"))]
pub fn x86_guest_fb(test: bool) -> Result<X86FbInfo, i32> {
    extern "C" {
        fn __berry_x86_guest_fb(test: usize, info: *mut X86FbInfo) -> i32;
    }
    let mut info = X86FbInfo::default();
    // SAFETY: the synchronous stub writes exactly one validated output record.
    let status = unsafe { __berry_x86_guest_fb(test as usize, &mut info) };
    if status == 0 { Ok(info) } else { Err(status) }
}

#[cfg(all(feature = "x86-guest-ipc", target_arch = "x86_64", target_env = "musl"))]
pub use x86_wire::{HANDLE_CLOSE as IPC_CLOSE, PROCESS_GET_EXIT_CODE as IPC_EXIT_CODE,
    PROCESS_SPAWN as IPC_SPAWN, PROCESS_TERMINATE as IPC_TERMINATE};

#[cfg(all(feature = "x86-guest-ipc", target_arch = "x86_64", target_env = "musl"))]
const _: () = {
    assert!(IPC_EXIT_CODE == x86_wire::TAG | nr::PROCESS_GET_EXIT_CODE as u32);
    assert!(IPC_TERMINATE == x86_wire::TAG | nr::PROCESS_TERMINATE as u32);
};

// —— 四态判别的宿主单元测试（berry-winplan 同款：`#![no_std]` 不变，测试
//    只用 core）。跑法 `cargo test --manifest-path user/berry-sys/Cargo.toml
//    --target <宿主三元组>`——须显式 host target（仓内 `.cargo/config.toml`
//    默认 target 是 aarch64-unknown-none）；aarch64 专属 asm 在 arm64 宿主
//    可编译、x86 宿主不可（berry-fsclient 经传递依赖跑 host 测试同前提）——

#[cfg(test)]
mod tests {
    use super::*;

    /// 守住的性质：0 且仅 0 是成功。破坏方式 = 把 0 臂并进通配臂（或改成
    /// `s >= 0` 之类的宽判）——全仓调用方把每次成功当链断自陷，本断言先红。
    #[test]
    fn zero_is_queued() {
        assert_eq!(classify_send(0), SendOutcome::Queued);
    }

    /// 守住的性质：-EBUSY 是背压不是故障。破坏方式 = BUSY 臂并入通配臂——
    /// 调用方在满队时自陷（雷 2 的反面：阻塞重发整族退化成 trap），本断言
    /// 先红。
    #[test]
    fn busy_is_busy() {
        assert_eq!(classify_send(BERRY_ERR_BUSY), SendOutcome::Busy);
    }

    /// 守住的性质：对端 DEAD 的 -EBADSTATE 必须单列成 PeerGone。破坏方式
    /// = 删掉 BAD_STATE 臂（退回「非 BUSY 即致命」）——对端先死即发送方
    /// 自陷的病根原样复活，本断言先红。顺带钉死该码就是内核 send 对 DEAD
    /// 端点返的 -37（ktest F7 钉内核侧，此处钉用户侧镜像——两端同值才对得上）。
    #[test]
    fn bad_state_is_peer_gone() {
        assert_eq!(BERRY_ERR_BAD_STATE, -37);
        assert_eq!(classify_send(BERRY_ERR_BAD_STATE), SendOutcome::PeerGone);
    }

    /// 守住的性质：三个具名码两两不同——同值会让 match 的后一臂不可达，
    /// 而「不可达模式」只是警告不是错误，PeerGone 会静默退化成别的态。
    /// 破坏方式 = 再生 abi.toml 时错把两个错误码写成同值，本断言先红。
    #[test]
    fn named_codes_pairwise_distinct() {
        assert_ne!(0, BERRY_ERR_BUSY);
        assert_ne!(0, BERRY_ERR_BAD_STATE);
        assert_ne!(BERRY_ERR_BUSY, BERRY_ERR_BAD_STATE);
    }

    /// 守住的性质：三个具名码之外的一切（含正数——`Status` 约定负为错，
    /// 正数不该被当成成功）都是 Fatal 且**原码随行不失真**。破坏方式 =
    /// 通配臂改成丢码（`Fatal(0)`/固定码）或把某个区间误并入 Queued/
    /// PeerGone——调用方的诊断行与降级分诊失去真值，本断言先红。
    #[test]
    fn other_codes_are_fatal_with_code_intact() {
        let others = [
            BERRY_ERR_BAD_HANDLE,
            BERRY_ERR_INVALID_ARG,
            BERRY_ERR_E2BIG,
            BERRY_ERR_NO_MEMORY,
            BERRY_ERR_ACCESS_DENIED,
            BERRY_ERR_NOT_FOUND,
            BERRY_ERR_TIMEDOUT,
            BERRY_ERR_AGAIN,
            BERRY_ERR_NOT_SUPPORTED,
            BERRY_ERR_OUT_OF_RANGE,
            BERRY_ERR_FAULT,
            -1,
            1,
            7,
            i32::MAX,
            i32::MIN,
        ];
        for s in others {
            assert_eq!(classify_send(s), SendOutcome::Fatal(s), "s={}", s);
        }
    }
}

/// Fixed-window subset only. VMO_READ uses n/buf/aux/out in argument order;
/// WAIT_MANY needs the full argument vector kept live across the stub call.
#[cfg(all(feature = "x86-guest-gui", target_arch = "x86_64", target_env = "musl"))]
#[inline]
fn x86_gui_sys(n: usize, args: [usize; 6]) -> Status {
    use x86_wire as w;
    const _: () = {
        assert!(w::HANDLE_DUPLICATE == w::TAG | nr::HANDLE_DUPLICATE as u32);
        assert!(w::OBJECT_WAIT_MANY == w::TAG | nr::OBJECT_WAIT_MANY as u32);
        assert!(w::CHANNEL_CREATE == w::TAG | nr::CHANNEL_CREATE as u32);
        assert!(w::POLICY_BIND == w::TAG | POLICY_BIND_NR as u32);
        assert!(w::TIER_RECEIPT == POLICY_OP_TIER_RECEIPT && w::TRANSFER == RIGHT_TRANSFER);
    };
    let mut req = X86IpcRequest {
        op: w::TAG | n as u32,
        n: args[0] as u64,
        buf: args[1] as u64,
        aux: args[2] as u64,
        out: args[3] as u64,
        ..X86IpcRequest::default()
    };
    match n {
        nr::VMO_READ => req.op = w::IPC_VMO_READ,
        nr::OBJECT_WAIT_MANY => req.buf = args.as_ptr() as u64,
        nr::CHANNEL_CREATE | nr::HANDLE_DUPLICATE | nr::HANDLE_CLOSE
        | nr::OBJECT_WAIT_ONE | nr::CLOCK_READ => (),
        POLICY_BIND_NR if args[1] as u64 == w::TIER_RECEIPT => (),
        _ => return BERRY_ERR_NOT_SUPPORTED,
    }
    x86_ipc(&mut req)
}
