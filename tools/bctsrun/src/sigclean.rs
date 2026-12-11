//! bctsrun bin 面 SIGTERM/SIGINT/SIGHUP 清场（真源 `tools/bcts-run.sh`
//! :226 `trap 'img_stop; rm -rf "$WORK"' EXIT` 的信号臂镜像）。
//!
//! 根因（2026-11-25 产链换轨实跑坐实）：bash 的 `EXIT` trap 在 SIGTERM /
//! SIGINT / SIGHUP 到达时也触发——`WORK` 清掉；Rust bin 缺省信号处置 = 直接
//! 终止，`std::process::exit` 不跑、`remove_dir_all` 不达 →
//! `berryos-bcts-work-<pid>-<nanos>/` 连同 `gate-*.log` / `smoke.out` 残留
//! TMPDIR。产链位（`just bcts` / CI bcts job 60min 帽超时杀 job）正是
//! 信号终止面——残留累积即 runner 盘债（bcts ci.yml 磁盘预清步只扫
//! `/tmp` 下 `-mtime +1` 件，不满一天的残留不被清）。
//!
//! 镜像口径（对真源逐项实证，非推断）：
//! - 覆盖信号 = SIGTERM / SIGINT / SIGHUP 三路（bash 对三者均跑 EXIT trap；
//!   终止形见下条）；SIGKILL 不可捕获，两面同形残留，不镜像。
//! - 清场范围 = `WORK` + 本进程 pid 名下 selftest 合成现场
//!   `berryos-bcts-<tag>-<pid>-<nanos>`（`runner::is_scene_dir_of` 命名律）。
//!   真源实证（2026-11-25，`--selftest` 臂吃 SIGTERM，bash 3.2 / 5.3 双壳）：
//!   `EXIT` trap **跑** → TMPDIR 0 件，但进程以**信号态**终止（`WIFSIGNALED`）
//!   ——shell 层 `wait` 报 143 是 bash 的 `128+N` 报告律，不是子进程 exit
//!   code。同形 SIGINT → trap 跑后退 **0**、SIGHUP → 信号态。真源终止形三路
//!   各异；bin 清场线程 `_exit(128 + sig)` = 统一真码 143/130/129——对真源是
//!   **收窄**，shell 层 TERM/HUP 同值、INT 面 bin 130 vs 真源 0——诚实注记。
//! - 标准流下真源 `img_stop` 两 PID 恒空 = no-op，**smoke.sh 子进程不杀**
//!   （实证：真源被 SIGTERM 后 `WORK` 0 件但 smoke.sh 子进程成孤儿继续跑，
//!   `berryos-smoke.*` 现场残留——两面同形，不扩面；QEMU 由 smoke.sh 自身帽收）。
//! - 镜像腿下 QEMU / holder 由 `imgexec::ImgProcs::stop` 在到齐/拒面显式
//!   收尾，信号到达于轮询中途则 QEMU 成孤儿——与真源 `img_stop` 在 trap
//!   里杀 QEMU 的形**有分歧**，诚实注记：信号面只镜像现场清理，QEMU
//!   收尾归进程组（`just` / CI runner 杀 job 时按进程组带走）。
//!
//! async-signal-safety（2026-11-25 三次取证重写——前两版口径都不成立）：
//! **handler 只做 `write(pipe)`，清场全部在专用线程跑。**
//! - 首版：handler 内自持递归删（`fdopendir`/`readdir` 直调）→ macOS
//!   `fdopendir → __opendir_common → mfm_alloc` 走 malloc，信号打断主线程
//!   `realloc` 中段即在 malloc zone 锁上递归 → `_os_unfair_lock_recursive_abort`
//!   → `killed: 9`。
//! - 二版：handler 内 `fork` + 子进程 `execve("/bin/sh")` + 系统 `rm -rf`——
//!   声称「与真源 bash 在 trap 里 fork+exec 同形」。**macOS crash report 逐帧
//!   反证**：`fork → libSystem_atfork_prepare → _malloc_fork_prepare →
//!   _xzm_foreach_lock → _xzm_allocation_slots_do_lock_action` 递归 →
//!   EXC_BREAKPOINT（SIGTRAP）或 `_os_unfair_lock_recursive_abort`（SIGKILL）。
//!   `fork` 在 macOS 上要遍历拿全部 malloc 锁——**不是 async-signal-safe**；
//!   bash 在 trap 里 fork 安全只因 bash 主循环几乎不分配，Rust 编排期
//!   `Command::spawn` 密集 malloc/free，重负载 12 进程压测 3/48 咬出。
//! - 本版：`register` 建 pipe + 起清场线程阻塞 `read`；handler 只 `write`
//!   一字节信号号（POSIX async-signal-safe 表内）后**返回**——被打断的
//!   malloc 中段照常完成、锁照常释放；清场线程醒来在**线程上下文**用
//!   `std::fs::remove_dir_all`（malloc 有锁保护，安全）清场后 `_exit(128+sig)`。
//! - 退出码竞争（诚实注记）：handler 返回后主线程继续编排，与清场线程
//!   `_exit` 赛跑——主线程若先跑到 `std::process::exit(0)`（收口路径本身也
//!   清场）则退 0 而非 128+sig，**零残留不变**。真源 trap 同步清场后退出、
//!   退出码确定；bin 退出码偶发分歧、清理确定——产链位关心的是残留（盘债）。
//!   `parity_cli` 腿以重试形吸收（`code==0 && 零残留` = 未测到 handler）。
//!
//! - 清场与主线程的竞态（2026-11-28 重放时坐实，见笔记坑十一）：handler 返回后
//!   主线程还在编排。新建现场（`runner::mktemp_like`）与清场互斥——清场线程持
//!   「现场新建」锁（`runner::lock_scene_create`）到 `_exit`；往现场里写文件不
//!   持锁，清场扫到干净为止（`cleanup_until_quiet`）。现场族里的非目录件
//!   （image 臂的 FIFO）走 `remove_file`。
//! 符号链接律（R278 REJECT 回修，2026-11-25）：`rm -rf` 对目录内符号链接
//! 只删链接本身、不跟入目标（GNU/BSD 同形）。首版自持递归删跟随链接删到
//! WORK 树外；回修版加 `O_NOFOLLOW`。本版 `std::fs::remove_dir_all` 标准库
//! 契约即「不跟随符号链接、只删链接本身」。钉板 =
//! [`tests::cleanup_symlink_outside_tree_not_followed`] 三形（树外目录链接 /
//! 树外文件链接 / `WORK` 自身为链接）对真源 bash 同形现场。
//!
//! 零 crate 依赖：pipe/write/read/_exit/sigaction 全部 libc 面 `extern "C"`
//! 直调（imgexec `mkfifo` / `fcntl` 同款先例）。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};

/// 覆盖信号集（真源 EXIT trap 在 bash 下响应的三路；`kill -l` 序号）。
pub const SIGNALS: &[i32] = &[15 /*TERM*/, 2 /*INT*/, 1 /*HUP*/];

/// 清场线程管道写端——handler 唯一触碰的全局态。`-1` = 未注册（handler
/// 直接按缺省处置重发信号）。
static PIPE_W: AtomicI32 = AtomicI32::new(-1);

#[cfg(unix)]
mod sys {
    /// `struct sigaction`——按平台钉布局（macOS `cc offsetof` 实测
    /// 2026-11-25：handler@0 / mask@8〔`sigset_t` = u32×1〕/ flags@12，
    /// sizeof 16；Linux x86_64：handler / mask〔u64×16〕/ flags / restorer）。
    /// `repr(C)` 对所有宿主生效：此前只挂在 macOS 上，Linux 走 Rust 缺省布局，
    /// 字段次序由编译器定——`sigaction` 装进去的是错位的 handler/flags，信号照
    /// 缺省处置终止、现场残留（2026-12-11 Linux 宿主首跑实抓，8/8 必现）。
    #[repr(C)]
    pub struct SigAction {
        pub sa_handler: usize,
        #[cfg(target_os = "macos")]
        pub sa_mask: [u32; 1],
        #[cfg(not(target_os = "macos"))]
        pub sa_mask: [u64; 16],
        pub sa_flags: i32,
        #[cfg(not(target_os = "macos"))]
        pub sa_restorer: usize,
    }

    impl SigAction {
        pub fn new_act(handler: usize) -> SigAction {
            #[cfg(target_os = "macos")]
            return SigAction { sa_handler: handler, sa_mask: [0; 1], sa_flags: 0 };
            #[cfg(not(target_os = "macos"))]
            return SigAction { sa_handler: handler, sa_mask: [0; 16], sa_flags: 0, sa_restorer: 0 };
        }
    }

    /// `FD_CLOEXEC`（macOS 0x1）；`F_SETFD` = 2。
    pub const FD_CLOEXEC: i32 = 1;
    pub const F_SETFD: i32 = 2;

    extern "C" {
        pub fn sigaction(sig: i32, act: *const SigAction, old: *mut SigAction) -> i32;
        pub fn _exit(code: i32) -> !;
        pub fn pipe(fds: *mut i32) -> i32;
        pub fn fcntl(fd: i32, cmd: i32, arg: i32) -> i32;
        pub fn write(fd: i32, buf: *const u8, n: usize) -> isize;
        pub fn read(fd: i32, buf: *mut u8, n: usize) -> isize;
        pub fn close(fd: i32) -> i32;
        pub fn raise(sig: i32) -> i32;
        pub fn signal(sig: i32, handler: usize) -> usize;
    }
}

/// 清场扫到干净为止的趟数上限。到上限仍有件删不掉（权限一类）也只能作罢——
/// 与 `rm -rf` 尽最大努力同形，不许清场线程挂住进程。
pub const CLEANUP_PASSES: usize = 64;

/// 清场本体（线程上下文；lib 测直接调用）：`work` + tmp 基下本进程 pid 名下
/// 合成现场族（`runner::is_scene_dir_of` 命名律）。只清本进程名下件，不触碰
/// tmp 基目录他进程件。失败静默（`rm -rf` 尽最大努力同形）。
///
/// 扫到干净为止（见 `cleanup_until_quiet`）：被信号打断的主线程还会往现场里
/// 写文件（那一步不持「现场新建」锁），走一遍树时刚落下的新件会让最后的
/// `rmdir` 落空（ENOTEMPTY）。目录一旦真的删掉，主线程再往里写就是 ENOENT，
/// 不会复活。2026-11-28 重放时仓外探针坐实：只扫一趟时 1000 跑留 4 次，
/// 留下的都是「现场目录里只剩最后写入的那一个文件」。
pub fn cleanup_scene(work: &Path, tmp_base: &Path, pid: u32) {
    cleanup_until_quiet(|| cleanup_scene_once(work, tmp_base, pid));
}

/// 清场的单趟：删 `work`，再删 tmp 基下本进程 pid 名下的现场族。返回这一趟
/// 有没有碰着东西——件在、动过手就算，删没删净交给下一趟核。现场族里有非
/// 目录件（image 臂的 FIFO `berryos-bcts-img-fifo-<pid>-<nanos>`，正常收尾由
/// `ImgProcs::stop` 删，信号落在中途就留在这里）：`remove_dir_all` 对它报
/// ENOTDIR，改走 `remove_file`。
pub(crate) fn cleanup_scene_once(work: &Path, tmp_base: &Path, pid: u32) -> bool {
    let mut touched = std::fs::symlink_metadata(work).is_ok();
    let _ = std::fs::remove_dir_all(work);
    if let Ok(entries) = std::fs::read_dir(tmp_base) {
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if crate::runner::is_scene_dir_of(&name, pid) {
                touched = true;
                let p = e.path();
                if p.is_dir() {
                    let _ = std::fs::remove_dir_all(&p);
                } else {
                    let _ = std::fs::remove_file(&p);
                }
            }
        }
    }
    touched
}

/// 单趟清场（`once` 返回这一趟有没有碰着东西）扫到干净为止：某一趟什么都没
/// 碰着才算完，每趟之间让出时间片。返回跑过的趟数。
pub(crate) fn cleanup_until_quiet(mut once: impl FnMut() -> bool) -> usize {
    for pass in 1..=CLEANUP_PASSES {
        if !once() {
            return pass;
        }
        std::thread::yield_now();
    }
    CLEANUP_PASSES
}

/// 信号清场的清场步：先取「现场新建」锁（正在建着的那一次，等它建完），再
/// 清场；锁一直持到收尾动作跑完——清场线程的收尾就是 `_exit`。handler 返回后
/// 主线程还在编排，不持锁的话它会在清场扫过 tmp 基之后建出新现场，退码对而
/// 现场留一件。持锁期间主线程再进 `mktemp_like` 只阻塞在锁上。handler 不碰
/// 这把锁（保持只 `write`）。
pub(crate) fn cleanup_under_create_lock<R>(
    work: &Path,
    tmp_base: &Path,
    pid: u32,
    then: impl FnOnce() -> R,
) -> R {
    let _create = crate::runner::lock_scene_create();
    cleanup_scene(work, tmp_base, pid);
    then()
}

#[cfg(unix)]
extern "C" fn on_signal(sig: i32) {
    let fd = PIPE_W.load(Ordering::SeqCst);
    if fd >= 0 {
        // SAFETY: 一字节写——POSIX async-signal-safe 表内；pipe 非 `O_NONBLOCK`
        // 且此刻缓冲必空（只写一次），不阻塞。写失败（EPIPE = 清场线程已退）
        // 静默——清场线程退出前已 `_exit`，到不了这里。
        let b = sig as u8;
        unsafe {
            let _ = sys::write(fd, &b, 1);
        }
        return;
    }
    // 未注册（信号先于 register 到达）：按缺省处置重发——真源 trap :226 前
    // 被杀同形（信号态终止）。
    unsafe {
        sys::signal(sig, 0);
        sys::raise(sig);
    }
}

/// 注册 `WORK` 的信号清场。须在 `mktemp_work` 之后、任何长耗时步之前调用
/// （真源 :225-226：mktemp 与 trap 相邻）。返回 `Err(code)`：22 = 路径含
/// NUL，否则 = 失败信号号 / pipe errno——调用方照常继续（清场退化为缺省
/// 处置，不阻断产链），stderr 单行告知。
#[cfg(unix)]
pub fn register(work: &Path) -> Result<(), i32> {
    let tmp_base = work.parent().map(Path::to_path_buf).unwrap_or_else(std::env::temp_dir);
    let w = work.to_string_lossy().into_owned();
    let t = tmp_base.to_string_lossy().into_owned();
    if w.contains('\0') || t.contains('\0') {
        return Err(22 /*EINVAL*/);
    }
    // pipe 先于处置表：handler 以 PIPE_W 非负为「清场线程就位」判据。
    let mut fds = [0i32; 2];
    if unsafe { sys::pipe(fds.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(5));
    }
    // 两端 CLOEXEC：bin 自身 `Command::spawn` 的子进程不得继承任一端（读端
    // 继承只是 fd 泄漏无功能影响——线程只等一字节不依赖 EOF；仍设，卫生）。
    unsafe {
        sys::fcntl(fds[0], sys::F_SETFD, sys::FD_CLOEXEC);
        sys::fcntl(fds[1], sys::F_SETFD, sys::FD_CLOEXEC);
    }
    let work_buf = work.to_path_buf();
    let pid = std::process::id();
    let r = fds[0];
    // 清场线程：阻塞 read → 清场 → _exit(128+sig)。线程上下文 malloc 安全
    // （见头注）；detach——进程生命周期常驻。
    std::thread::spawn(move || {
        let mut b = [0u8; 1];
        loop {
            let n = unsafe { sys::read(r, b.as_mut_ptr(), 1) };
            if n == 1 {
                break;
            }
            if n < 0 {
                // EINTR 重试；其他错误（EBADF）放弃。
                let e = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
                if e != 4 /*EINTR*/ {
                    return;
                }
            }
        }
        let sig = b[0] as i32;
        let tmp_base = PathBuf::from(&t);
        // 持「现场新建」锁清场，并持锁到 `_exit`（见 `cleanup_under_create_lock`）。
        cleanup_under_create_lock(&work_buf, &tmp_base, pid, || {
            // SAFETY: `_exit` 不跑 atexit / 不刷 stdio——正是信号面想要的。
            unsafe { sys::_exit(128 + sig) }
        });
    });
    PIPE_W.store(fds[1], Ordering::SeqCst);
    for &sig in SIGNALS {
        // SAFETY: act 为合法结构体引用；old 传 null 不回读。
        let rc = unsafe { sys::sigaction(sig, &sys::SigAction::new_act(on_signal as *const () as usize), std::ptr::null_mut()) };
        if rc != 0 {
            return Err(sig);
        }
    }
    Ok(())
}

/// 注销（测试/复用面）：恢复缺省处置 + 关管道写端 + 释放注册态。非 unix = no-op。
#[cfg(unix)]
pub fn unregister() {
    let fd = PIPE_W.swap(-1, Ordering::SeqCst);
    for &sig in SIGNALS {
        // SIG_DFL = 0。先摘 PIPE_W 再恢复处置——此后到达的信号按缺省。
        let _ = unsafe { sys::sigaction(sig, &sys::SigAction::new_act(0), std::ptr::null_mut()) };
    }
    if fd >= 0 {
        unsafe {
            sys::close(fd);
        }
    }
}

#[cfg(not(unix))]
pub fn register(_work: &Path) -> Result<(), i32> {
    Ok(())
}
#[cfg(not(unix))]
pub fn unregister() {}

/// 解除注册态但**不**恢复信号处置（正常出口已显式清 `WORK`，之后到达的
/// 信号不应再碰已删目录——缺席路径 `remove_dir_all` 静默无害，但保留管道
/// 只多一次无效 syscall）。保留给显式「注销」语义。
#[cfg(unix)]
pub fn clear_work_ptr() {
    unregister();
}

#[cfg(not(unix))]
pub fn clear_work_ptr() {}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// 进程级信号处置 + `static PIPE_W` 是全局态——lib 测试默认并发下两测
    /// 互踩（A 的 `unregister` 清 B 刚注册的管道）。全组持同一 Mutex 串行。
    fn lock() -> std::sync::MutexGuard<'static, ()> {
        static M: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
        M.get_or_init(|| std::sync::Mutex::new(()))
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// 注册后 `PIPE_W` 非负（清场线程就位）；`unregister` 后回 -1。
    #[test]
    fn register_then_unregister_roundtrip() {
        let _g = lock();
        let d = crate::runner::mktemp_work(&std::env::temp_dir());
        assert!(register(&d).is_ok());
        assert!(PIPE_W.load(Ordering::SeqCst) >= 0);
        unregister();
        assert_eq!(PIPE_W.load(Ordering::SeqCst), -1);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// `clear_work_ptr` = `unregister` 同义（注销态 + 恢复处置）；再注册可覆盖。
    #[test]
    fn clear_work_ptr_keeps_handler_but_drops_path() {
        let _g = lock();
        let d = crate::runner::mktemp_work(&std::env::temp_dir());
        assert!(register(&d).is_ok());
        clear_work_ptr();
        assert_eq!(PIPE_W.load(Ordering::SeqCst), -1);
        let d2 = crate::runner::mktemp_work(&std::env::temp_dir());
        assert!(register(&d2).is_ok());
        assert!(PIPE_W.load(Ordering::SeqCst) >= 0);
        unregister();
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&d2);
    }

    /// 信号集常量钉板（真源 bash EXIT trap 响应面：TERM/INT/HUP）。
    #[test]
    fn signal_set_is_term_int_hup() {
        assert_eq!(SIGNALS, &[15, 2, 1]);
    }

    /// [`cleanup_scene`] 现场族选择律 = `runner::is_scene_dir_of`（15 形表）：
    /// 倒两段 pid/nanos、pid 整段等、nanos 非空全数字；他 pid / 真源 mktemp
    /// 点形 / 非数字 nanos / 空名一律不删。
    #[test]
    fn cleanup_scene_selects_scene_dirs_per_law() {
        let tmp = std::env::temp_dir();
        let base = crate::runner::mktemp_like(&tmp, "clsel", std::process::id());
        let keep = [
            "berryos-bcts-work-4243-80000",
            "berryos-bcts-work.FgxokS",
            "berryos-bcts-work-4242-",
            "berryos-bcts-work-4242-8e4",
            "berryos-bcts-selftest-14242-80000",
            "bctsrun-prun-base-4242-80000",
            "berryos-bcts-work-abc-80000",
            "berryos-bcts-",
        ];
        let drop = [
            "berryos-bcts-work-4242-80000",
            "berryos-bcts-selftest-4242-618000",
            "berryos-bcts-t2-selftest-4242-719000",
            "berryos-bcts-t2-bite-4242-799000",
            "berryos-bcts-img-selftest-4242-869000",
            "berryos-bcts-work-4242-0",
        ];
        for n in keep.iter().chain(drop.iter()) {
            std::fs::create_dir_all(base.join(n)).unwrap();
            std::fs::write(base.join(n).join("f"), b"x").unwrap();
        }
        // `work` 入参可以是名下件也可以不是——第一句无条件删。
        let work = base.join("victim-not-mine");
        std::fs::create_dir_all(&work).unwrap();
        cleanup_scene(&work, &base, 4242);
        for n in keep {
            assert!(base.join(n).join("f").exists(), "不该删的被删：{n}");
        }
        for n in drop {
            assert!(!base.join(n).exists(), "该删的残留：{n}");
        }
        assert!(!work.exists(), "work 入参未删");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// 符号链接律（R278 三形并一测）：①WORK 内 `link_out -> <树外目录>` 只摘
    /// 链接不跟入；②树内 `link_file -> <树外文件>` 只摘链接；③`work` 入参本身
    /// 是符号链接 → 只删链接、目标内容不动。真源 bash `rm -rf "$WORK"` 同形
    /// 现场对照。
    #[test]
    fn cleanup_symlink_outside_tree_not_followed() {
        let tmp = std::env::temp_dir();
        let root = crate::runner::mktemp_like(&tmp, "clsym", std::process::id());
        let work = root.join("berryos-bcts-work-4242-80000");
        let victim = root.join("victim-not-mine");
        std::fs::create_dir_all(work.join("sub")).unwrap();
        std::fs::write(work.join("sub").join("mine.txt"), b"mine").unwrap();
        std::fs::create_dir_all(victim.join("sub")).unwrap();
        std::fs::write(victim.join("sub").join("data.bin"), b"not mine").unwrap();
        std::fs::write(victim.join("top.bin"), b"top").unwrap();
        std::os::unix::fs::symlink(&victim, work.join("link_out")).unwrap();
        std::os::unix::fs::symlink(victim.join("top.bin"), work.join("sub").join("link_file")).unwrap();
        // 真源侧同形现场：bash `rm -rf "$WORK"`。
        let work2 = root.join("work-oracle");
        std::fs::create_dir_all(work2.join("sub")).unwrap();
        std::os::unix::fs::symlink(&victim, work2.join("link_out")).unwrap();
        std::os::unix::fs::symlink(victim.join("top.bin"), work2.join("sub").join("link_file")).unwrap();
        let st = std::process::Command::new("/bin/bash")
            .args(["-c", "rm -rf \"$1\"", "oracle", &work2.to_string_lossy()])
            .status()
            .unwrap();
        assert!(st.success());
        assert!(!work2.exists(), "oracle WORK 未删净");
        assert!(victim.join("sub").join("data.bin").exists(), "oracle 前提不成立");
        assert!(victim.join("top.bin").exists(), "oracle 前提不成立（树外文件）");
        // 镜像侧 ①②（victim 不在 pid 名下，族扫描不碰它）。
        cleanup_scene(&work, &root, 4242);
        assert!(!work.exists(), "WORK 未删净");
        assert!(victim.join("sub").join("data.bin").exists(), "树外被删——跟随了链接");
        assert!(victim.join("top.bin").exists(), "树外文件被删——跟随了链接");
        assert_eq!(std::fs::read(victim.join("sub").join("data.bin")).unwrap(), b"not mine");
        // 镜像侧 ③：`work` 入参本身是链接。
        let target = root.join("link-target");
        std::fs::create_dir_all(target.join("inner")).unwrap();
        std::fs::write(target.join("inner").join("keep.bin"), b"keep").unwrap();
        let link = root.join("berryos-bcts-work-4242-80001");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        cleanup_scene(&link, &root, 4242);
        assert!(std::fs::symlink_metadata(&link).is_err(), "链接本身应已删");
        assert!(target.join("inner").join("keep.bin").exists(), "链接目标内容被删——顶层跟随了链接");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 清场持「现场新建」锁：从扫描起到收尾动作跑完，锁都不放——这段时间里
    /// 主线程建不出新的现场（`mktemp_like` 被挡在锁上，直到清场线程 `_exit`）。
    /// 「仍持着」的判据是「收尾动作里另起线程五十毫秒内拿不到锁」：本线程
    /// 持着锁时它必拿不到，别的测试此刻拿没拿锁都搅不了结果。
    #[test]
    fn cleanup_holds_scene_create_lock_through_the_end() {
        let _serial = crate::runner::test_scene_serial();
        let tmp = std::env::temp_dir().join(format!("bctsrun-clhold-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let work = tmp.join("berryos-bcts-work-4242-80000");
        std::fs::create_dir_all(&work).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let (tmp2, work2) = (tmp.clone(), work.clone());
        std::thread::spawn(move || {
            let mut cleaned_before_end = false;
            let mut locked_at_end = false;
            cleanup_under_create_lock(&work2, &tmp2, 4242, || {
                cleaned_before_end = !work2.exists();
                locked_at_end = !crate::runner::scene_create_free_within(std::time::Duration::from_millis(50));
            });
            tx.send((cleaned_before_end, locked_at_end)).unwrap();
        });
        let (cleaned_before_end, locked_at_end) =
            rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(cleaned_before_end, "收尾动作之前现场应已清");
        assert!(locked_at_end, "收尾动作运行时「现场新建」锁必须仍被清场持着");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 正在建着的那一次现场：清场先等它建完再扫——建在「清场醒来之后」的现场
    /// 也清掉，不会扫过之后才冒出来一件。
    #[test]
    fn cleanup_waits_for_inflight_scene_creation() {
        let _serial = crate::runner::test_scene_serial();
        let tmp = std::env::temp_dir().join(format!("bctsrun-clwait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let work = tmp.join("berryos-bcts-work-4242-80000");
        std::fs::create_dir_all(&work).unwrap();
        // 主线程正建着现场（持「现场新建」锁）时信号到了。
        let creating = crate::runner::lock_scene_create();
        let (tx, rx) = std::sync::mpsc::channel();
        let (tmp2, work2) = (tmp.clone(), work.clone());
        let cleaner = std::thread::spawn(move || {
            cleanup_under_create_lock(&work2, &tmp2, 4242, || {});
            tx.send(()).unwrap();
        });
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(!cleaner.is_finished(), "持锁期间清场不应扫完");
        assert!(work.exists(), "持锁期间清场不应动手");
        // 在建的那一次这时才建完（清场线程已在等锁）。
        let late = tmp.join("berryos-bcts-selftest-4242-80001");
        std::fs::create_dir_all(&late).unwrap();
        std::fs::write(late.join("bcts@0.toml"), b"late").unwrap();
        drop(creating);
        cleaner.join().unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert!(!work.exists(), "WORK 未清");
        assert!(!late.exists(), "在建的那一次建完之后，现场应被清掉");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 扫到干净为止：前几趟都碰着东西就接着扫，某一趟什么都没碰着才停；
    /// 件一直删不掉时到上限就停，不许清场线程挂住进程。
    #[test]
    fn cleanup_until_quiet_stops_on_a_quiet_pass_or_at_the_cap() {
        let mut busy_left = 3;
        let passes = cleanup_until_quiet(|| {
            busy_left -= 1;
            busy_left >= 0
        });
        assert_eq!(passes, 4, "三趟有东西、第四趟干净：正好四趟");
        let passes = cleanup_until_quiet(|| true);
        assert_eq!(passes, CLEANUP_PASSES, "一直有东西删不掉：到上限即停");
    }

    /// 单趟清场：有件在手就报「碰着了」并清掉本进程 pid 名下的件，他 pid 名下
    /// 的不碰；干净的时候报「没碰着」——上一条循环就是靠它决定停不停。
    #[test]
    fn cleanup_scene_once_reports_whether_it_touched_anything() {
        let tmp = std::env::temp_dir().join(format!("bctsrun-clonce-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let scene = tmp.join("berryos-bcts-selftest-4242-80000");
        std::fs::create_dir_all(&scene).unwrap();
        std::fs::write(scene.join("first.toml"), b"first").unwrap();
        let work = tmp.join("berryos-bcts-work-4242-1");
        std::fs::create_dir_all(work.join("sub")).unwrap();
        let foreign = tmp.join("berryos-bcts-work-4243-1");
        std::fs::create_dir_all(&foreign).unwrap();
        // 现场族里的非目录件（image 臂的 FIFO 同名律；这里用普通文件占位）。
        let fifo = tmp.join("berryos-bcts-img-fifo-4242-7");
        std::fs::write(&fifo, b"").unwrap();
        assert!(cleanup_scene_once(&work, &tmp, 4242), "有件在手：应报碰着了");
        assert!(!work.exists(), "WORK 未清");
        assert!(!scene.exists(), "现场未清");
        assert!(!fifo.exists(), "现场族里的非目录件（FIFO 同名律）应已删");
        assert!(foreign.is_dir(), "他 pid 名下的件不该碰");
        assert!(!cleanup_scene_once(&work, &tmp, 4242), "已干净：应报没碰着");
        // `work` 入参是悬空链接：链接在就算碰着，删的只是链接。
        let dangling = tmp.join("berryos-bcts-work-4242-2");
        std::os::unix::fs::symlink(tmp.join("nowhere"), &dangling).unwrap();
        assert!(cleanup_scene_once(&dangling, &tmp, 4242), "悬空链接在：应报碰着了");
        assert!(std::fs::symlink_metadata(&dangling).is_err(), "链接本身应已删");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// 走一遍树时新落下的文件让 `rmdir` 落空——下一趟接着扫，把它带走：
    /// 现场里先有一个文件、清场途中又写进一个，最终现场目录不在。
    #[test]
    fn cleanup_scene_removes_files_landing_mid_walk() {
        let tmp = std::env::temp_dir().join(format!("bctsrun-clmid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let scene = tmp.join("berryos-bcts-selftest-4242-80000");
        std::fs::create_dir_all(&scene).unwrap();
        std::fs::write(scene.join("first.toml"), b"first").unwrap();
        let scene2 = scene.clone();
        std::thread::spawn(move || {
            // 主线程的形：清场走树的同时往同一个现场里再写一个文件。
            for i in 0..200 {
                let _ = std::fs::write(scene2.join(format!("late-{i}.toml")), b"late");
                std::thread::yield_now();
            }
        });
        cleanup_scene(&tmp.join("berryos-bcts-work-4242-1"), &tmp, 4242);
        assert!(!scene.exists(), "现场目录应已清掉");
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
