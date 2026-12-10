//! bctsrun 二十四刀：镜像腿**进程面**镜像（现役单源 = `tools/bcts-run.sh`
//! :674-703（环境探测 → vars.fd → mkfifo/holder → QEMU 发射）+ :709-746
//! （轮询时钟 → banner 门 → `img_stop`）——彻底 Rust 化轨道 b 层 #7 刀序
//! 末档二十四刀，`--image` 臂 CLI 收官）。
//!
//! 二十三刀（imglaunch）已钉启动面纯词面、十刀（efiboot）已钉轮询谓词与
//! banner 门——本刀补**进程面**，把三件串成真跑链：
//! 1. `img_guard`：真源 :674-677——`QEMU_BIN=${QEMU:-…}` / `FW_CODE=${AAVMF_CODE:-…}`
//!    / `IMG_DEADLINE=${BCTS_IMG_DEADLINE:-360}` 三赋值 + `command -v` / `[-f]`
//!    两守卫（二十三刀 `env_guard` 文案面直接复用，不再抄第二份）；`command -v`
//!    语义 = 在 `PATH` 各目录查可执行文件（不执行——真源同形，parity 以空脚本
//!    stub 即可命中）；
//! 2. `write_vars_fd`：真源 :681-682——`$WORK/img-vars.fd` 写 64MiB `0xFF`
//!    （BootOrder 陈旧项陷阱同防——不拷共享模板）；写失败 → `VARS_FD_FAIL_LINE`；
//! 3. `make_fifo`：真源 :683-685——`mktemp` 取名 → `rm -f` → `mkfifo`；失败 →
//!    `MKFIFO_FAIL_LINE`。fifo 以 `libc::mkfifo` 经 `extern "C"` 直调（std 无
//!    mkfifo——零新 crate 依赖纪律：`extern "C"` 声明即链接系统 libc，无 bindings）；
//! 4. holder：真源 :687 `( sleep $((IMG_DEADLINE * 3)) ) > "$IMG_FIFO" &`——持
//!    写端防 stdin EOF。镜像 = 后台线程**阻塞 open 写端**后 sleep
//!    `holder_seconds` 再 drop——与真源「子 shell 持 fd」同效（写端永不写
//!    故零字节进 QEMU stdin）。两端会合定序见 `launch_qemu` 文档；
//! 5. `launch_qemu`：真源 :702-707——`"$QEMU_BIN" … < "$IMG_FIFO" > "$IMG_LOG" 2>&1 &`
//!    后台发射：stdin = fifo 读端，stdout+stderr 合并落盘 `img-serial.log`
//!    （smokeexec `launch_smoke` 同形句柄）；PID 原样返回（`IMG_QEMU=$!`）。
//!    日志文件由本进程在 spawn **之前**建好——真源自 2026-12-03 起同形（发射前
//!    `: > "$IMG_LOG"`，在 :693）：日志若只靠后台子壳的重定向去建，重定向晚于
//!    轮询第一圈时停机行助手数不到日志、误判「无从判起」（并行负载下 oracle
//!    实抓）；
//! 6. `poll_until_complete`：真源 :712-734 轮询时钟——`while :` 每轮
//!    `kill -0` 探 QEMU 活性（死 → `qemu_exited_fail_line`，`tail -5 | tr '\n' ' '`
//!    喂尾）→ `efiboot::poll_missing` 构造 missing（空 = 到齐出口）→
//!    `[ $(( $(date +%s) - t0 )) -gt "$IMG_DEADLINE" ]` 超时拒 → `sleep 2`。
//!    时钟 = 真源同形整秒差 **严格大于** deadline 才拒（恰等不拒——下一轮再
//!    判）；`t0` 取发射后时刻（真源 `t0=$(date +%s)` 在 :712）；
//! 7. `banner_gate`：十刀 efiboot 既有（:741-744 两 grep）——本刀直接调用；
//! 8. `stop`（`img_stop` :215-224）：`kill -0` 活则 `kill` + `wait`——QEMU 先
//!    holder 后；两 PID 恒空 = no-op；
//! 9. `kernel_panic_check`：真源轮询环里 `kill -0` 探活之后、到齐出环之后 banner
//!    门之前，各调一次见行即红助手 `kernel_panic_check "<相名>" "$IMG_LOG"
//!    img_fail`（`tools/markers.sh`——判读串单源）。停机只停当核：panic 后标记
//!    多半到不齐，不查要等满帽才红、报的还是「未到齐」；他核续跑时标记照常到齐，
//!    故出环后再查一眼。镜像调 `imglaunch::kernel_panic_check`（助手本体的镜像），
//!    每次调用**自读一次**日志（真源每条 grep 各开一次文件）；出环那次读之前留
//!    `Clock::after_complete_snapshot` 时刻点（parity 往这一刻注入停机行——那个
//!    窄窗否则测不到）。
//!
//! 输出协议 = `pipeline::run_standard` 同形（两流逐行 + 退码），**让 parity
//! 可在零 QEMU 下以 stub 顶替**：`ImageExecInput` 把 QEMU 二进制 / fifo 基目录 /
//! 时钟 / 轮询间隔入参化——真源 `sleep 2` 与 `date +%s` 不可对拍（时钟面），
//! 镜像以 `Clock` trait 解耦：缺省 `SystemClock` 真时钟 + 2s 间隔；parity 注入
//! 确定性时钟 + 零间隔。对账（步④续 :773-793 image=true）与结果包（步⑤）归
//! `main.rs` 粘合（既有 `markers::reconcile` / `orchestr::run_pack`），本刀只
//! 到「boot 相到齐」行为止。
//!
//! 已知边界（诚实注记）：真源 `kill "$IMG_QEMU"` 后 `wait` 回收；镜像 QEMU
//! 为 `Command::spawn` 子进程，`Child::wait` 等价回收。holder 在真源是独立子
//! 进程、镜像是线程——真源 `trap … EXIT` 兜底 `img_stop`，镜像在 `Drop`/
//! 显式 `stop` 兜底，两形行为面等价（QEMU 必杀、fifo 必清）。停机行助手那条
//! 「日志读不出」的拒面上，真源 `img_fail` 里的 `tail -40` 会往 stderr 多打一行
//! tail 的报错，镜像的 tail 段为空——该面在真跑里到不了（日志文件由发射重定向
//! 先建、同一用户可读），不追。
//!
//! 行号注记：文中的 `:NNN` 是 2026-12-03 树里 `tools/bcts-run.sh` 的行号，只是
//! 指路；真源段体的定位锚是内容（`tests/parity_imgexec.rs::oracle_image_leg`
//! 的提取锚），行号漂了以内容为准。

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use crate::efiboot::{banner_gate, poll_missing};
use crate::imglaunch::{
    deadline_fail_line, env_guard, holder_seconds, img_fail_lines, kernel_panic_check, launch_line, qemu_argv,
    qemu_exited_fail_line, MKFIFO_FAIL_LINE, PANIC_LABEL_AFTER_LOOP, PANIC_LABEL_IN_LOOP, VARS_FD_FAIL_LINE,
};
use crate::load::LoadOutcome;
use crate::smokeexec::tail_lines;

/// 真源 :709 `CORPUS="$IMG_LOG"`：镜像腿观测语料 = 单 boot 串口日志。
pub const IMG_SERIAL_LOG: &str = "img-serial.log";
/// 真源 :681 `img-vars.fd`（`$WORK` 内）。
pub const IMG_VARS_FD: &str = "img-vars.fd";
/// 真源 :681 `64<<20` = 64MiB。
pub const VARS_FD_BYTES: usize = 64 << 20;

/// 镜像腿进程面输入（全部已解析值——env 读取归调用方）。
pub struct ImageExecInput<'a> {
    /// `QEMU_BIN`（已解析 `${QEMU:-…}`）。
    pub qemu_bin: &'a str,
    /// `FW_CODE`（已解析 `${AAVMF_CODE:-…}`）。
    pub fw_code: &'a str,
    /// `IMAGE_FILE`。
    pub image_file: &'a str,
    /// `IMG_DEADLINE`（已解析 `${BCTS_IMG_DEADLINE:-360}`）。
    pub img_deadline: u64,
    /// `WORK`（vars.fd / img-serial.log 落点）。
    pub work: &'a Path,
    /// fifo 基目录（真源 `${TMPDIR:-/tmp}`；parity 入参化）。
    pub fifo_base: &'a Path,
    /// `o` = 步①②出口（entries.tsv 面——轮询谓词 bare 相 MARK 行源）。
    pub outcome: &'a LoadOutcome,
}

/// 镜像腿进程面出口（到「boot 相到齐」或 img_fail 为止）。
#[derive(Debug, Clone, PartialEq)]
pub struct ImageExecOutcome {
    /// stdout 逐行（启动回显行 → 到齐行）。
    pub stdout: Vec<String>,
    /// stderr 逐行（img_fail 三段 / 守卫拒面；全过 = 空）。
    pub stderr: Vec<String>,
    /// 退码（到齐 = 0；img_fail = 1）。
    pub code: i32,
    /// `img-serial.log` 全文（到齐后对账语料 / img_fail 时 tail 源）。
    pub log: String,
}

/// 时钟解耦（真源 `date +%s` 整秒差 + `sleep 2`）：缺省系统时钟；parity
/// 注入确定性推进。
pub trait Clock: Send + Sync {
    /// `date +%s`——单调秒计数（真源同形取整）。
    fn now_secs(&self) -> u64;
    /// `sleep 2`。
    fn sleep_tick(&self);
    /// 时钟面上的一个时刻：轮询环刚判「到齐」跳出、出环后那处内核停机行助手
    /// 调用**之前**（真源这里是紧挨着的几步——环内最后一眼的日志快照之后、
    /// `done` 之后那次 `kernel_panic_check` 之前）。缺省空操作（`SystemClock`
    /// 真跑形什么都不做）。parity 用它在恰这一刻往串口日志落一条停机行，把出环后
    /// 那处钉成确定性可达——否则那处只在「停机行恰在到齐那一眼之后落盘」的窄窗
    /// 里才走得到，测试永远盖不住。
    fn after_complete_snapshot(&self) {}
}

/// 系统时钟（真跑形）。
pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> Self {
        Self { start: Instant::now() }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for SystemClock {
    fn now_secs(&self) -> u64 {
        self.start.elapsed().as_secs()
    }

    fn sleep_tick(&self) {
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// `command -v` 镜像：`PATH` 各目录查同名**可执行**文件（不执行）。
/// 绝对/相对路径形直接探在席 + 可执行位（bash `command -v` 同判）。
pub fn command_in_path(name: &str, path_env: &str) -> bool {
    if name.contains('/') {
        return is_executable(Path::new(name));
    }
    path_env.split(':').any(|d| {
        if d.is_empty() {
            return is_executable(Path::new(name));
        }
        is_executable(&Path::new(d).join(name))
    })
}

fn is_executable(p: &Path) -> bool {
    // access(2) X_OK 语义：元数据在席 + 任一执行位。std 无 access——
    // 以 `metadata.permissions().mode() & 0o111 != 0` 镜像（Unix）。
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match std::fs::metadata(p) {
            Ok(m) => m.is_file() && m.permissions().mode() & 0o111 != 0,
            Err(_) => false,
        }
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

/// `extern "C"` mkfifo（POSIX；std 无封装——零 crate 依赖直声明）。
#[cfg(unix)]
fn mkfifo(path: &Path) -> std::io::Result<()> {
    extern "C" {
        fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
    }
    let p = std::ffi::CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "fifo 路径含 NUL"))?;
    // SAFETY: p 为合法 NUL 终止 C 串；mode 0o666 = mkfifo(1) 缺省 `rw-rw-rw-`
    // 过 umask 前值（真源 `mkfifo "$IMG_FIFO"` 不带 -m，最终权限非对拍面）。
    let rc = unsafe { mkfifo(p.as_ptr(), 0o666) };
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// 真源 :681-682 `vars.fd` 写 64MiB `0xFF`；失败 = None。
pub fn write_vars_fd(work: &Path) -> Option<PathBuf> {
    let p = work.join(IMG_VARS_FD);
    let buf = vec![0xFFu8; VARS_FD_BYTES];
    match std::fs::write(&p, buf) {
        Ok(()) => Some(p),
        Err(_) => None,
    }
}

/// 真源 :683-685 `IMG_FIFO=$(mktemp …)` → `rm -f` → `mkfifo`；失败 = None。
///
/// 命名律 = `mktemp_like` 同族 `berryos-bcts-img-fifo-<pid>-<nanos>`（真源
/// `berryos-bcts-img-fifo.XXXXXX` 随机段——路径形非对拍面）。
pub fn make_fifo(base: &Path) -> Option<PathBuf> {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() % 1_000_000)
        .unwrap_or(0);
    let p = base.join(format!("berryos-bcts-img-fifo-{}-{}", std::process::id(), nanos));
    let _ = std::fs::remove_file(&p);
    #[cfg(unix)]
    {
        mkfifo(&p).ok()?;
    }
    #[cfg(not(unix))]
    {
        return None;
    }
    Some(p)
}

/// 真源 :702-707 QEMU 后台发射：stdin = fifo 读端、stdout+stderr → `img-serial.log`。
///
/// fifo 两端会合次序（**确定性**，真源 holder `>` 先起靠的是「写端 open
/// 阻塞等读端、读端 open 阻塞等写端」双向会合——两后台进程谁先谁后都
/// 收敛；镜像若照抄「先起线程再主线程 open」则 holder 线程调度次序不定，
/// parity 压测可咬）。镜像定序 = ① 读端以 `O_NONBLOCK` open（无写端亦
/// 立即返——POSIX FIFO 只读非阻塞 open 不阻塞）② 再 spawn holder 线程
/// 以阻塞形 open 写端（读端已席 → 立即返）③ `fcntl(F_SETFL)` 清读端
/// `O_NONBLOCK` 恢复阻塞读（QEMU 侧 `<` 语义——真源读端阻塞形同效）。
/// 读端 open 须先于本函数 spawn QEMU——调用方在 holder 之前执行
/// `open_fifo_read_nonblock`。
///
/// 发射失败 = None（调用方按 img_fail 处理——真源 bash 后台 `&` 失败不检查，
/// QEMU 起不来即 `kill -0` 探死走「提前退出」拒面；镜像显式 None 同归）。
fn open_fifo_read_nonblock(fifo: &Path) -> Option<std::fs::File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc_o_nonblock())
            .open(fifo)
            .ok()
    }
    #[cfg(not(unix))]
    {
        let _ = fifo;
        None
    }
}

/// `O_NONBLOCK`（macOS = 0x4，Linux = 0x800；`libc` 常量未入 std——按目标
/// 字面取值，`extern "C" fcntl` 镜像清除）。
#[cfg(unix)]
fn libc_o_nonblock() -> i32 {
    #[cfg(target_os = "macos")]
    {
        0x4
    }
    #[cfg(not(target_os = "macos"))]
    {
        0x800
    }
}

/// 清 fd `O_NONBLOCK`（恢复阻塞读——真源 `<` 重定向阻塞形同效）。
#[cfg(unix)]
fn clear_nonblock(fd: &std::fs::File) {
    extern "C" {
        fn fcntl(fd: i32, cmd: i32, arg: i32) -> i32;
    }
    use std::os::unix::io::AsRawFd;
    // F_GETFL = 3 / F_SETFL = 4（macOS 与 Linux 同值）。
    // SAFETY: fd 为合法打开的只读 fifo；F_GETFL/F_SETFL 对整型标志位。
    unsafe {
        let fl = fcntl(fd.as_raw_fd(), 3, 0);
        if fl >= 0 {
            fcntl(fd.as_raw_fd(), 4, fl & !libc_o_nonblock());
        }
    }
}

fn launch_qemu(
    qemu_bin: &str,
    fw_code: &str,
    vars_fd: &str,
    image_file: &str,
    fifo_read: std::fs::File,
    work: &Path,
) -> Option<(Child, PathBuf)> {
    let log_path = work.join(IMG_SERIAL_LOG);
    let out = std::fs::File::create(&log_path).ok()?;
    let child = Command::new(qemu_bin)
        .args(&qemu_argv(qemu_bin, fw_code, vars_fd, image_file)[1..])
        .stdin(Stdio::from(fifo_read))
        .stdout(Stdio::from(out.try_clone().ok()?))
        .stderr(Stdio::from(out))
        .spawn()
        .ok()?;
    Some((child, log_path))
}

/// holder 写端：阻塞 open fifo 写端（读端已席 → 立即返）后持句柄 sleep
/// `secs` 再 drop。返回 join 句柄；`stop` 不 join（线程自然退出）。
fn spawn_holder(fifo: &Path, secs: u64) -> std::thread::JoinHandle<()> {
    let fifo = fifo.to_path_buf();
    std::thread::spawn(move || {
        if let Ok(_h) = std::fs::OpenOptions::new().write(true).open(&fifo) {
            std::thread::sleep(Duration::from_secs(secs));
        }
        // _h drop = 写端关闭 → QEMU stdin EOF（真源 holder 退出同效）。
    })
}

/// 给子进程发 SIGTERM（`extern "C"` 直调——零 crate 依赖纪律，`mkfifo` /
/// `fcntl` 同款先例；不借外部 `kill` 命令，镜像腿零外部命令依赖不变）。
#[cfg(unix)]
fn sigterm(pid: u32) {
    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // SAFETY: kill(2) 只按 pid 发信号、不解引用内存；pid 是本进程刚探过活的子进程。
    // 退码不看：进程在探活与本行之间自己退了时这里是 ESRCH，下面的 wait 照收。
    unsafe {
        kill(pid as i32, 15);
    }
}

/// `img_stop`（:215-224）：QEMU 先 holder 后，活则 kill + wait。
pub struct ImgProcs {
    /// `IMG_QEMU`（已发射 = Some）。
    pub qemu: Option<Child>,
    /// `IMG_HOLDER`（holder 线程 join 句柄——线程在 sleep 中，kill 语义 =
    /// 关闭其 fifo 写端令 QEMU 侧 EOF；线程本体在 sleep 到期后自然退出）。
    pub holder: Option<std::thread::JoinHandle<()>>,
    /// fifo 路径（trap `rm -rf "$WORK"` 之外——fifo 在 TMPDIR，须显式清）。
    pub fifo: Option<PathBuf>,
}

impl ImgProcs {
    pub fn none() -> Self {
        Self { qemu: None, holder: None, fifo: None }
    }

    /// `kill -0` 探活（真源同形——已回收 = false）。
    pub fn qemu_alive(&mut self) -> bool {
        match self.qemu.as_mut() {
            Some(c) => matches!(c.try_wait(), Ok(None)),
            None => false,
        }
    }

    /// `img_stop`：QEMU 活则 **SIGTERM** + wait（已退未回收亦 wait 收尸防僵尸——
    /// bash 由 trap/作业表收尾，镜像显式回收）；holder 线程不 kill（sleep
    /// 中、不持外部资源——QEMU 死后其 fifo 写端 open 若仍阻塞则因读端消失
    /// 得 ENXIO 返、sleep 到期自退；只 detach 不 join）；fifo 显式清（真源
    /// fifo 在 TMPDIR 非 `$WORK`，`trap rm -rf "$WORK"` 不覆盖——真源残件
    /// 留 TMPDIR，镜像顺手清，行为面只多清一件、零对拍面）。
    ///
    /// 发的是 TERM 不是 KILL：真源 `kill "$IMG_QEMU"` 是 bash 内建，发 SIGTERM；
    /// `Child::kill` 是 SIGKILL。QEMU 接了 TERM 走体面收场，把自己的终止行
    /// （`…: terminating on signal 15 from pid N`）写进串口日志再退——2026-12-03
    /// 镜像腿真靴实抓：真源的 `tail -40` 段末有这一行、镜像没有。对拍见
    /// `tests/parity_imgexec.rs::kernel_panic_stop_before_tail_parity`（stub 收
    /// TERM 时往日志写一行）。
    pub fn stop(&mut self) {
        if let Some(mut c) = self.qemu.take() {
            let alive = matches!(c.try_wait(), Ok(None));
            if alive {
                sigterm(c.id());
            }
            let _ = c.wait();
        }
        if let Some(h) = self.holder.take() {
            drop(h);
        }
        if let Some(f) = self.fifo.take() {
            let _ = std::fs::remove_file(f);
        }
    }
}

/// `$(tail -5 "$IMG_LOG" | tr '\n' ' ')`（真源 QEMU 提前退出文案尾）。命令替换
/// 持不了 NUL——串口日志尾部夹 NUL 时真源的 FAIL 行里没有它们（2026-12-03 对拍
/// 实抓：镜像原先把 NUL 留在文案里，与真源差这几个字节；`imglaunch::panic_excerpt`
/// 同一条 bash 律）。
pub fn tail5_joined(log: &str) -> String {
    let t = tail_lines(log, 5);
    let mut s = String::new();
    for l in t {
        s.push_str(&l.replace('\0', ""));
        s.push(' ');
    }
    s
}

/// 镜像腿进程面全链（:674-746）。`path_env` = 调用方 `PATH`（`command -v`
/// 源）；`clock` 入参化（真源 `date +%s` / `sleep 2`）。
pub fn run_image_exec(inp: &ImageExecInput, path_env: &str, clock: &dyn Clock) -> ImageExecOutcome {
    let mut stdout: Vec<String> = Vec::new();
    let mut stderr: Vec<String> = Vec::new();
    let img_log_path = inp.work.join(IMG_SERIAL_LOG);
    let img_log_s = img_log_path.to_string_lossy().into_owned();
    let img_fail = |stderr: &mut Vec<String>, msg: &str, log_body: &str| {
        stderr.extend(img_fail_lines(msg, &img_log_s, log_body));
    };
    let mut procs = ImgProcs::none();

    // :674-677 环境探测（二十三刀 env_guard 文案面）。
    let qemu_in_path = command_in_path(inp.qemu_bin, path_env);
    if let Err(e) = env_guard(qemu_in_path, inp.qemu_bin, inp.fw_code, Path::new(inp.fw_code).is_file()) {
        stderr.push(e);
        return ImageExecOutcome { stdout, stderr, code: 1, log: String::new() };
    }

    // :681-682 vars.fd。
    let Some(vars_fd) = write_vars_fd(inp.work) else {
        stderr.push(VARS_FD_FAIL_LINE.to_string());
        return ImageExecOutcome { stdout, stderr, code: 1, log: String::new() };
    };

    // :683-685 fifo。
    let Some(fifo) = make_fifo(inp.fifo_base) else {
        stderr.push(MKFIFO_FAIL_LINE.to_string());
        return ImageExecOutcome { stdout, stderr, code: 1, log: String::new() };
    };
    procs.fifo = Some(fifo.clone());

    // :687 holder（写端）——定序：读端 O_NONBLOCK 先占位（无写端亦不阻塞），
    // 再起 holder 写端（读端已席 → 立即返），两端确定性会合。
    let Some(fifo_read) = open_fifo_read_nonblock(&fifo) else {
        stderr.push(MKFIFO_FAIL_LINE.to_string());
        procs.stop();
        return ImageExecOutcome { stdout, stderr, code: 1, log: String::new() };
    };
    let holder = spawn_holder(&fifo, holder_seconds(inp.img_deadline));
    procs.holder = Some(holder);


    // :701 启动回显行。
    stdout.push(launch_line(inp.image_file, inp.img_deadline));

    // :702-707 QEMU 发射（读端阻塞形恢复后交 QEMU `<` 同义）。
    clear_nonblock(&fifo_read);
    let launched = launch_qemu(
        inp.qemu_bin,
        inp.fw_code,
        &vars_fd.to_string_lossy(),
        inp.image_file,
        fifo_read,
        inp.work,
    );
    let (child, _log_path) = match launched {
        Some(v) => v,
        None => {
            img_fail(&mut stderr, "QEMU 发射失败", "");
            procs.stop();
            return ImageExecOutcome { stdout, stderr, code: 1, log: String::new() };
        }
    };
    procs.qemu = Some(child);

    // :712-735 轮询时钟。每处读日志各读一次（真源每条 grep 各开一次文件——停机行
    // 助手那一眼必须是**此刻**的日志，不能复用别处读到的旧快照）。
    let read_log = || -> std::io::Result<String> {
        std::fs::read(&img_log_path).map(|b| String::from_utf8_lossy(&b).into_owned())
    };
    // 活性探测与标记面沿用「读不出当空日志」（到帽报未到齐——原口径不动）；停机行
    // 助手那一面读不出必须响亮（markers.sh 助手：无从判起不得当零次放行）。
    let read_log_or_empty = || read_log().unwrap_or_default();
    // 真源 `img_fail` 的次序（各拒面共用一处）：先 `img_stop`——`kill` 内建发的是
    // SIGTERM，QEMU 接了走体面收场、把自己的终止行写进串口日志——再读日志摘
    // `tail -40`。返回停妥之后读到的整份日志（到齐门与出口的 `log` 同取它）。
    // 2026-12-03 镜像腿真靴实抓：镜像原先用 `Child::kill`（SIGKILL）且先摘尾后停，
    // `tail -40` 段末少 QEMU 的终止行；对拍见 `kernel_panic_stop_before_tail_parity`。
    let img_fail_after_stop = |stderr: &mut Vec<String>, procs: &mut ImgProcs, msg: &str| -> String {
        procs.stop();
        let log = read_log_or_empty();
        stderr.extend(img_fail_lines(msg, &img_log_s, &log));
        log
    };
    let t0 = clock.now_secs();
    loop {
        let log = read_log_or_empty();
        if !procs.qemu_alive() {
            let msg = qemu_exited_fail_line(&tail5_joined(&log));
            img_fail(&mut stderr, &msg, &log);
            procs.stop();
            return ImageExecOutcome { stdout, stderr, code: 1, log };
        }
        // 内核停机行即时哨（环内那处）——tools/markers.sh kernel_panic_check 的镜像：
        // 停机只停当核，panic 后标记多半到不齐，不查要等满帽才红、报的还是「未到齐」。
        if let Some(msg) = kernel_panic_check(PANIC_LABEL_IN_LOOP, &img_log_s, read_log()) {
            let log = img_fail_after_stop(&mut stderr, &mut procs, &msg);
            return ImageExecOutcome { stdout, stderr, code: 1, log };
        }
        let missing = poll_missing(inp.outcome, &log);
        if missing.is_empty() {
            break;
        }
        if clock.now_secs().saturating_sub(t0) > inp.img_deadline {
            let msg = deadline_fail_line(inp.img_deadline, &missing);
            let log = img_fail_after_stop(&mut stderr, &mut procs, &msg);
            return ImageExecOutcome { stdout, stderr, code: 1, log };
        }
        clock.sleep_tick();
    }

    // 出环后再查一次（标记到齐与停机行落盘在同一秒的形，环里那一眼可能没看见）。
    clock.after_complete_snapshot();
    let panic_check = kernel_panic_check(PANIC_LABEL_AFTER_LOOP, &img_log_s, read_log());
    let log = read_log_or_empty();
    if let Some(msg) = panic_check {
        let log = img_fail_after_stop(&mut stderr, &mut procs, &msg);
        return ImageExecOutcome { stdout, stderr, code: 1, log };
    }

    // :741-744 banner 门（十刀 efiboot）。
    if let Err(e) = banner_gate(&log) {
        // efiboot banner_gate 文案自带 `bcts: FAIL: ` 前缀——img_fail 的
        // FAIL 行取其去掉前缀后的正文，保三段形。
        let msg = e.strip_prefix("bcts: FAIL: ").unwrap_or(&e).to_string();
        let log = img_fail_after_stop(&mut stderr, &mut procs, &msg);
        return ImageExecOutcome { stdout, stderr, code: 1, log };
    }

    // :745 到齐行 + :746 img_stop。
    let n_bare = inp.outcome.n_bare;
    stdout.push(format!(
        "bcts: 镜像腿 boot 相到齐（EFI 十段 + 接续 src=handoff + bare 相 {n_bare} + banner 形态/ident 非 nogit）"
    ));
    procs.stop();
    ImageExecOutcome { stdout, stderr, code: 0, log }
}
