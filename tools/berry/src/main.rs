#![cfg_attr(all(windows, feature = "gui"), windows_subsystem = "windows")]

//! `berry` — one binary, two faces: no args on a desktop opens the device
//! shell; subcommands are the headless developer/CI surface.

use std::io::IsTerminal;
use std::path::PathBuf;
use std::time::Duration;

use clap::{CommandFactory, Parser, Subcommand};

use berry::commands::{
    self, DeviceStartArgs, InputAction, InputArgs, RunArgs, RspArgs, ScaleMode,
    ScreenshotArgs, ShellArgs, ShotArgs,
};
use berry::error::{BerryError, Result};
use berry::{dev_loop, reload_assert, semantic_dispatch, semantic_forensics, semantic_loop2, semantic_snapshot, semantic_tap, semantic_tree};

mod fixture;
mod semantic_fixture;

#[cfg(all(windows, not(feature = "gui")))]
mod windows_console;

#[derive(Parser, Debug)]
#[command(
    name = "berry",
    version,
    about = "BerryOS developer device shell",
    disable_help_subcommand = true
)]
struct Cli {
    /// Emit JSONL events on stdout; human logs go to stderr.
    #[arg(long, global = true)]
    json: bool,
    /// Verbose diagnostics on stderr.
    #[arg(long, global = true)]
    verbose: bool,
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Check QEMU, firmware, image, kernel, accel.
    Doctor,
    /// Boot a kernel headlessly, optionally wait for a serial marker.
    Run(RunCmd),
    /// Boot the device image headlessly and capture one frame as PNG.
    Shot(ShotCmd),
    /// Capture one frame from a running device (does not boot a new one).
    Screenshot(ScreenshotCmd),
    /// Session management (start/list/status/restart/stop/cleanup).
    Device(DeviceCmd),
    /// Host-side GDB Remote Serial Protocol session.
    Rsp(RspCmd),
    /// Power actions on a running device.
    Power(PowerCmd),
    /// Read the session serial log.
    Logs(LogsCmd),
    /// Attach the host terminal to the guest serial console (bsh).
    Console(ConsoleCmd),
    /// Display/profile operations.
    Display(DisplayCmd),
    /// Trigger a window-style shortcut action.
    Shortcut(ShortcutCmd),
    /// Read session events.
    Events(EventsCmd),
    /// Run the deterministic host-side BUI development-loop transaction.
    DevLoop(DevLoopCmd),
    /// Developer inner-loop commands.
    Dev(reload_assert::DevCmd),
    /// Run or verify a declarative test (never selects a device implicitly).
    #[command(subcommand)]
    Test(TestCmd),
    /// Author deterministic synthetic data offline, without granting guest access.
    #[command(subcommand)]
    Fixture(fixture::Command),
    /// Show session state/profile/memory/QEMU pid.
    Stats(StatsCmd),
    /// Inspect session metadata, ready markers, events, wakeups, and serial tail.
    Inspect(InspectCmd),
    /// Validate one node-id input or swipe against a numbered P0 frame (offline only).
    SemanticAction {
        /// One strict berry.semantic-action.v1 JSON request.
        #[arg(long)]
        request: PathBuf,
        /// Independent host fixture for the form, screen and node-scoped capability.
        #[arg(long)]
        context: PathBuf,
        /// As for semantic-stable: LE u64 presentation number followed by P0 records.
        #[arg(long)]
        frame: PathBuf,
    },
    /// Check signed TREE_QUERY Swipe evidence offline, never dispatch an action.
    SemanticSwipeProof {
        #[arg(long)]
        log: PathBuf,
        /// Exactly one TS request plus its 64-byte signature.
        #[arg(long)]
        signed: PathBuf,
        /// 32-byte Ed25519 public key provisioned for this session.
        #[arg(long)]
        key: PathBuf,
    },
    /// Consume one semantic action in a deterministic host BerryUI fixture.
    /// This never contacts a guest and reports guest dispatch as NOT_RUN.
    SemanticActionConsume {
        /// Host fixture kind: input or swipe.
        #[arg(long, value_parser = ["input", "swipe"])]
        fixture: String,
        /// One strict berry.semantic-action.v1 JSON request.
        #[arg(long)]
        request: PathBuf,
        /// Independent host fixture for the form, screen and node-scoped capability.
        #[arg(long)]
        context: PathBuf,
        /// LE u64 presentation number followed by the complete P0 frame.
        #[arg(long)]
        frame: PathBuf,
    },
    /// Read an offline P0 semantic snapshot file, without contacting a device.
    SemanticSnapshot {
        /// File containing consecutive 52-byte P0 region records.
        #[arg(long)]
        input: PathBuf,
        /// Compare the complete result to an explicit offline JSON fixture.
        #[arg(long)]
        expect: Option<PathBuf>,
    },
    /// Project offline P0 records into a deterministic semantic forest report.
    SemanticTree {
        /// File containing consecutive 52-byte P0 region records.
        #[arg(long)]
        input: PathBuf,
        /// Require every nonzero parent_id to resolve to a node in this input.
        #[arg(long)]
        whole_tree: bool,
        /// Compare the complete result to an explicit offline JSON fixture.
        #[arg(long)]
        expect: Option<PathBuf>,
    },
    /// Assert that every numbered offline P0 frame matches one full expectation.
    SemanticStable {
        /// Repeat for 2..32 consecutive frames in capture order: positive LE u64 frame number + P0 records.
        #[arg(long, required = true)]
        frame: Vec<PathBuf>,
        /// Compare complete semantic trees instead of snapshots.
        #[arg(long)]
        tree: bool,
        /// Require every nonzero parent_id to resolve within its frame.
        #[arg(long, requires = "tree")]
        whole_tree: bool,
        /// Independent, complete berry.semantic-snapshot.v1 or (--tree) berry.semantic-tree.v1 JSON.
        #[arg(long)]
        expect: PathBuf,
    },
    /// Plan or send one RFB tap from a pinned, screen-aligned P0 snapshot.
    SemanticTap {
        /// Test session ID or run directory (never selected implicitly).
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        run: String,
        /// Offline P0 records in 1:1 screen coordinates.
        #[arg(long)]
        input: PathBuf,
        /// Independent, complete berry.semantic-snapshot.v1 JSON expectation.
        #[arg(long)]
        expect: PathBuf,
        /// Unique P0 node with visible, enabled Activate semantics.
        #[arg(long)]
        node_id: std::num::NonZeroU32,
        /// Check against run metadata only; do not connect or send input.
        #[arg(long)]
        dry_run: bool,
    },
    /// Send one RFB tap and require three faces of execution evidence
    /// (fresh serial marker, a new control frame, pixel change); replay,
    /// missing frame, and send-only all classify red.
    TapForensics {
        /// Test session ID or run directory.
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        run: String,
        /// Offline P0 records in 1:1 screen coordinates.
        #[arg(long)]
        input: PathBuf,
        /// Independent, complete berry.semantic-snapshot.v1 JSON expectation.
        #[arg(long)]
        expect: PathBuf,
        /// Unique P0 node with visible, enabled Activate semantics.
        #[arg(long)]
        node_id: std::num::NonZeroU32,
        /// Substring that must appear in a NEW serial.log line after the tap.
        #[arg(long)]
        marker: String,
        /// Fresh-marker wait budget in milliseconds.
        #[arg(long, default_value_t = 8000)]
        timeout_ms: u64,
        /// Screenshot settle in milliseconds (pre and post).
        #[arg(long, default_value_t = 200)]
        settle_ms: u64,
    },
    /// Compile explicitly authored JSON into an offline semantic test fixture.
    SemanticFixture {
        #[arg(long)]
        input: PathBuf,
        /// New P0 file; an existing path is never replaced.
        #[arg(long)]
        output: PathBuf,
    },
    /// Read the online SEMTREE receipt, anchor a node, tap it, and verify three
    /// faces of execution evidence (read -> select -> execute -> verify).
    Semloop {
        /// Test session ID or run directory.
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        run: String,
        /// Serial log carrying a complete SEMTREE receipt set.
        #[arg(long)]
        tree_from: PathBuf,
        /// Offline P0 records used as the pinned expectation anchor.
        #[arg(long)]
        input: PathBuf,
        /// Independent, complete berry.semantic-snapshot.v1 JSON expectation.
        #[arg(long)]
        expect: PathBuf,
        /// Node to anchor in the online tree (must match the offline anchor).
        #[arg(long)]
        node_id: std::num::NonZeroU32,
        /// Substring that must appear in a NEW serial.log line after the tap.
        #[arg(long)]
        marker: String,
        /// Fresh-marker wait budget in milliseconds.
        #[arg(long, default_value_t = 8000)]
        timeout_ms: u64,
        /// Screenshot settle in milliseconds (pre and post).
        #[arg(long, default_value_t = 200)]
        settle_ms: u64,
    },
    /// Dispatch one node by guest-side node_id semantics through the normal
    /// input chain (smoke-gated guest sentinel); three-face verified.
    Semdispatch {
        /// Test session ID or run directory.
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        run: String,
        /// P0 node to dispatch (the guest validates it against the live tree).
        #[arg(long)]
        node_id: std::num::NonZeroU32,
        /// Required independent effect marker in a NEW, complete serial line (not the ACK).
        #[arg(long, value_parser = clap::builder::NonEmptyStringValueParser::new())]
        marker: String,
        /// Fresh-marker wait budget in milliseconds.
        #[arg(long, default_value_t = 8000)]
        timeout_ms: u64,
        /// Screenshot settle in milliseconds (pre and post).
        #[arg(long, default_value_t = 200)]
        settle_ms: u64,
    },
    /// Capture a PNG sequence or APNG from a running device.
    Record(RecordCmd),
    /// Run a JSON action script against a running device.
    Play(PlayCmd),
    /// Internal headless session host (used by `device start`).
    #[command(hide = true)]
    Host(HostCmd),
    /// Open the phone-shaped device window (the double-click entry).
    Shell(ShellCmd),
    /// Inject input into a running device via VNC.
    Input(InputCmd),
    /// Top-level tap alias for `input tap`.
    Tap(TapCmd),
    /// Top-level key alias for `input key`.
    Key(KeyCmd),
    /// Top-level swipe alias for `input swipe`.
    Swipe(SwipeCmd),
    /// Top-level text alias for `input text`.
    Text(TextCmd),
    /// External VNC endpoint operations (status/passwd/check/open/web/certs).
    Vnc(VncCmd),
    /// Symbolize a PC against an ELF symtab (cbox knife 3).
    Symbolize(SymbolizeCmd),
    /// Aggregate the on-disk CBOX.LOG crash ledger (cbox knife 3).
    CrashLog(CrashLogCmd),
    /// Normalize offline UART/CBOX/DSTP data into crash-receipt v1 JSONL.
    CrashReceipt(CrashReceiptCmd),
    /// Verify a binary berryctl syscall dump and print its v1 JSON receipt.
    SyscallTrace { receipt: PathBuf },
    /// Decode an x86 FAT16 `berry.systrace.v1` sink into JSONL.
    TraceExport {
        /// Raw sink file read from the FAT16 data disk.
        #[arg(long, conflicts_with = "receipt")]
        input: Option<PathBuf>,
        /// Positional receipt path (compatibility shorthand for --input).
        #[arg(value_name = "RECEIPT", conflicts_with = "input")]
        receipt: Option<PathBuf>,
        /// Output format (v1 currently supports jsonl only).
        #[arg(long, default_value = "jsonl", value_parser = ["jsonl"])]
        format: String,
    },
    /// BSHRC.CFG host writer family: set/get/list/rm (export knife #3).
    Bshrc(BshrcCmd),
    /// BerryOS .bap 应用生命周期工具（new / check / pack，内置 ELF64 安全与规范门禁）。
    App(AppCmd),
    /// Print version.
    Version,
    /// 打印 home() 根路径（recipe/脚本消费——justfile 侧消除 home() 逻辑复制）。
    Home,
}

#[derive(Parser, Debug)]
struct SymbolizeCmd {
    /// PC to resolve (hex, 0x-prefixed or bare).
    #[arg(long)]
    pc: String,
    /// Path to the ELF with a symtab.
    #[arg(long)]
    elf: PathBuf,
}

#[derive(Parser, Debug)]
struct CrashLogCmd {
    /// Disk image with a FAT12 volume (mkfat geometry or direct-BPB).
    #[arg(long)]
    disk: PathBuf,
    /// Repo root for ELF resolution (userbins → kernel fallback).
    #[arg(long)]
    elf_dir: Option<PathBuf>,
}

#[derive(Parser, Debug)]
struct CrashReceiptCmd {
    /// Raw UART/CBOX/DSTP input or a JSONL receipt with --verify.
    #[arg(long)]
    input: Option<PathBuf>,
    /// Positional alias for --input (convenient in offline scripts).
    receipt: Option<PathBuf>,
    /// Verify a JSONL receipt or re-parse and verify a raw source.
    #[arg(long)]
    verify: bool,
    /// Optional raw source used to bind a receipt's raw_sha256 during verify.
    #[arg(long)]
    raw: Option<PathBuf>,
    /// Expected architecture (x86_64 or aarch64).
    #[arg(long)]
    arch: Option<String>,
    /// Boot identifier for binary DSTP or text without metadata.
    #[arg(long)]
    boot_id: Option<String>,
    /// Task name when the source has no task field.
    #[arg(long)]
    task: Option<String>,
    /// Expected source commit; required when the source has no commit metadata.
    #[arg(long)]
    commit: Option<String>,
    /// Optional ELF directory for best-effort symbol resolution.
    #[arg(long)]
    elf_dir: Option<PathBuf>,
}

/// `berry bshrc`——BSHRC.CFG 宿主写者族（export 刀挂账 #3）。--disk 与
/// --profile 互斥（clap usage rc 2）；缺省盘三级解析见 bshrc::resolve_disk。
#[derive(Parser, Debug)]
struct BshrcCmd {
    #[command(subcommand)]
    action: BshrcAction,
    /// 显式数据盘路径（缺省三级解析：--disk > BERRY_DATA_DISK > home()/data/<profile>.img）。
    #[arg(long)]
    disk: Option<PathBuf>,
    /// 缺省解析用的 profile 名（与 --disk 互斥；取值校验沿 profile 单源）。
    #[arg(long, default_value = "desktop", conflicts_with = "disk")]
    profile: String,
}

#[derive(Subcommand, Debug)]
enum BshrcAction {
    /// 写 KEY=VALUE（一或多对同批，模型改毕一次落盘）。
    Set(BshrcSetCmd),
    /// 读单键（last-wins 末值；缺席 rc≠0＋诊断）。
    Get(BshrcKeyCmd),
    /// 列全部键值（last-wins 投影；缺席空输出 rc 0）。
    List,
    /// 删键（该键全部行；缺席 rc≠0）。
    Rm(BshrcKeyCmd),
}

#[derive(Parser, Debug)]
struct BshrcSetCmd {
    /// KEY=VALUE 对（可多对；键 1..=32B、键值禁 CR·LF·NUL、总量 ≤2048B 单簇）。
    pairs: Vec<String>,
}

#[derive(Parser, Debug)]
struct BshrcKeyCmd {
    key: String,
}

#[derive(Parser, Debug)]
struct AppCmd {
    #[command(subcommand)]
    action: AppAction,
}

#[derive(Subcommand, Debug)]
enum AppAction {
    /// 生成合规 BerryOS 应用工程脚手架。
    New {
        dir: PathBuf,
        #[arg(long)]
        id: String,
        /// Generate the official GUI SDK scaffold and views/main.bui resource.
        #[arg(long)]
        gui: bool,
    },
    /// 复验既有 .bap 包（manifest 规范形 + SHA256SUMS + ELF64 安全扫描）。
    Check {
        bap: PathBuf,
    },
    /// 从 staging 目录打包为 .bap 并过全量安全门禁。
    Pack {
        out: PathBuf,
        stage_dir: PathBuf,
    },
}

#[derive(Parser, Debug)]
struct RunCmd {
    /// ARM64 product id for a persistent serial-socket product session.
    #[arg(long)]
    product: Option<String>,
    /// Build the explicit non-production APP_RELOAD UserDebug fixture image.
    #[arg(long)]
    reload_debug: bool,
    /// Pack one or two distinct BUI1 sources in order (APPDEMO.BUI, APPNEXT.BUI).
    #[arg(long, requires = "reload_debug", conflicts_with = "self_test", value_name = "PATH")]
    reload_source: Vec<PathBuf>,
    /// Run the host-only desktop producer self-test without QEMU.
    #[arg(long)]
    self_test: bool,
    #[arg(long)]
    kernel: Option<PathBuf>,
    #[arg(long, default_value = "BerryOS boot")]
    marker: String,
    #[arg(long, default_value_t = 30)]
    timeout: u64,
    #[arg(long, default_value = "auto")]
    accel: String,
    #[arg(long)]
    memory: Option<u32>,
    #[arg(long)]
    follow: bool,
    #[arg(long)]
    keep: bool,
}

#[derive(Parser, Debug)]
struct ShotCmd {
    #[arg(long)]
    image: Option<PathBuf>,
    #[arg(long, default_value = "BERRYBOOT ok")]
    wait_marker: String,
    #[arg(long, default_value_t = 1000)]
    delay_ms: u64,
    #[arg(long)]
    out: Option<PathBuf>,
    #[arg(long, default_value = "desktop")]
    profile: String,
    #[arg(long, default_value = "auto")]
    accel: String,
    #[arg(long)]
    memory: Option<u32>,
    #[arg(long, default_value_t = 120)]
    timeout: u64,
    #[arg(long)]
    keep: bool,
    #[arg(long)]
    display_mode: Option<String>,
    /// Boot mode: splash (logo plus progress bar) or verbose (scrolling log); env BERRY_BOOTMODE works too.
    #[arg(long, value_parser = ["splash", "verbose"])]
    boot_mode: Option<String>,
}

#[derive(Parser, Debug)]
struct ScreenshotCmd {
    /// Run id/dir; default = newest running device.
    #[arg(long)]
    run: Option<String>,
    #[arg(long)]
    out: Option<PathBuf>,
    /// Wait before capturing (desktop/animation settle).
    #[arg(long, default_value_t = 0)]
    settle_ms: u64,
    #[arg(long, default_value_t = 10)]
    timeout: u64,
}

#[derive(Parser, Debug)]
struct DisplayCmd {
    #[command(subcommand)]
    action: DisplayAction,
}

#[derive(Subcommand, Debug)]
enum DisplayAction {
    /// List profiles.
    List,
    /// Select a profile for the next start (requires restart).
    Set(DisplaySetCmd),
}

#[derive(Parser, Debug)]
struct DisplaySetCmd {
    profile: String,
    #[arg(long)]
    run: Option<String>,
    /// Apply now: stop the current host and start a new one with this profile.
    #[arg(long)]
    restart: bool,
}

#[derive(Parser, Debug)]
struct ShortcutCmd {
    #[arg(value_parser = ["screenshot", "resolution", "reboot", "power"])]
    action: String,
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct PlayCmd {
    file: PathBuf,
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct RecordCmd {
    #[arg(long)]
    run: Option<String>,
    #[arg(long, default_value = "record")]
    out: PathBuf,
    #[arg(long, default_value_t = 10)]
    frames: u32,
    #[arg(long, default_value_t = 200)]
    interval_ms: u64,
    /// Write an animated PNG instead of a PNG sequence.
    #[arg(long)]
    apng: Option<PathBuf>,
}

#[derive(Parser, Debug)]
struct StatsCmd {
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct InspectCmd {
    #[arg(long)]
    run: Option<String>,
    #[arg(long, default_value_t = 50)]
    tail: usize,
    /// Only include events containing this substring (empty = no filter).
    #[arg(long)]
    filter: Option<String>,
}

#[derive(Parser, Debug)]
struct EventsCmd {
    #[arg(long)]
    run: Option<String>,
    #[arg(long, default_value_t = 100)]
    tail: usize,
    #[arg(long, short = 'f')]
    follow: bool,
    /// Only print lines containing this substring (empty = no filter).
    #[arg(long)]
    filter: Option<String>,
}

#[derive(Parser, Debug)]
struct DeviceCmd {
    #[command(subcommand)]
    action: DeviceAction,
}

#[derive(Subcommand, Debug)]
enum DeviceAction {
    /// Start a headless session (default background; --foreground blocks).
    Start(StartCmd),
    /// List known sessions.
    List,
    /// Query a running session.
    Status(StatusCmd),
    /// Restart the guest (same session).
    Restart(RestartCmd),
    /// Stop a running session.
    Stop(StopCmd),
    /// Remove a stale/stopped session and kill an orphan QEMU if needed.
    Cleanup(CleanupCmd),
}

#[derive(Parser, Debug)]
struct StatusCmd {
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct StopCmd {
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct CleanupCmd {
    #[arg(long)]
    run: Option<String>,
    /// Remove every stale/stopped session (skip running).
    #[arg(long)]
    all: bool,
}

#[derive(Parser, Debug)]
struct PowerCmd {
    #[arg(value_parser = ["off", "reboot"])]
    action: String,
    #[arg(long)]
    run: Option<String>,
    #[arg(long)]
    force: bool,
}

#[derive(Parser, Debug)]
struct LogsCmd {
    #[arg(long)]
    run: Option<String>,
    #[arg(long, default_value_t = 100)]
    tail: usize,
    #[arg(long, short = 'f')]
    follow: bool,
}

#[derive(Parser, Debug)]
struct ConsoleCmd {
    /// Run id/dir; default = newest running device.
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct StartCmd {
    #[arg(long)]
    image: Option<PathBuf>,
    #[arg(long, default_value = "desktop")]
    profile: String,
    #[arg(long, default_value = "auto")]
    accel: String,
    #[arg(long)]
    memory: Option<u32>,
    #[arg(long)]
    display_mode: Option<String>,
    /// Boot mode: splash (logo plus progress bar) or verbose (scrolling log); env BERRY_BOOTMODE works too.
    #[arg(long, value_parser = ["splash", "verbose"])]
    boot_mode: Option<String>,
    #[arg(long)]
    keep: bool,
    #[arg(long)]
    foreground: bool,
    /// Restart QEMU in the same run after an unexpected exit.
    #[arg(long)]
    restart_on_crash: bool,
    /// Expose an external VNC endpoint: off | on | <port> | <host>:<port>.
    #[arg(long)]
    vnc: Option<String>,
    /// WebSocket listener for noVNC: off | on | <port> (requires --vnc).
    #[arg(long)]
    vnc_ws: Option<String>,
    /// VNC password; loopback defaults to none, non-loopback auto-generates.
    /// Ignored when no endpoint is exposed (no --vnc and no BERRY_VNC).
    #[arg(long)]
    vnc_pass: Option<String>,
    /// TLS (VeNCrypt) cert dir for the endpoint (requires --vnc).
    #[arg(long)]
    vnc_tls: Option<String>,
}

#[derive(Parser, Debug)]
struct RestartCmd {
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct HostCmd {
    #[arg(long)]
    image: Option<PathBuf>,
    #[arg(long, default_value = "desktop")]
    profile: String,
    #[arg(long, default_value = "auto")]
    accel: String,
    #[arg(long)]
    memory: Option<u32>,
    #[arg(long)]
    display_mode: Option<String>,
    /// Boot mode: splash (logo plus progress bar) or verbose (scrolling log); env BERRY_BOOTMODE works too.
    #[arg(long, value_parser = ["splash", "verbose"])]
    boot_mode: Option<String>,
    #[arg(long)]
    keep: bool,
    /// Restart QEMU in the same run after an unexpected exit.
    #[arg(long)]
    restart_on_crash: bool,
    /// Expose an external VNC endpoint: off | on | <port> | <host>:<port>.
    #[arg(long)]
    vnc: Option<String>,
    /// WebSocket listener for noVNC: off | on | <port> (requires --vnc).
    #[arg(long)]
    vnc_ws: Option<String>,
    /// VNC password; loopback defaults to none, non-loopback auto-generates.
    /// Ignored when no endpoint is exposed (no --vnc and no BERRY_VNC).
    #[arg(long)]
    vnc_pass: Option<String>,
    /// TLS (VeNCrypt) cert dir for the endpoint (requires --vnc).
    #[arg(long)]
    vnc_tls: Option<String>,
    /// One-shot password file for cross-run inheritance (internal).
    #[arg(long, hide = true)]
    vnc_pass_file: Option<PathBuf>,
}

#[derive(Parser, Debug)]
struct ShellCmd {
    /// Attach the window to an existing headless session (run id/dir).
    #[arg(long)]
    attach: Option<String>,
    #[arg(long)]
    image: Option<PathBuf>,
    #[arg(long, default_value = "desktop")]
    profile: String,
    #[arg(long, default_value = "fit")]
    scale: String,
    #[arg(long, default_value = "auto")]
    accel: String,
    #[arg(long)]
    memory: Option<u32>,
    #[arg(long, default_value_t = 0)]
    timeout: u64,
    #[arg(long)]
    keep: bool,
    #[arg(long)]
    display_mode: Option<String>,
    /// Boot mode: splash (logo plus progress bar) or verbose (scrolling log); env BERRY_BOOTMODE works too.
    #[arg(long, value_parser = ["splash", "verbose"])]
    boot_mode: Option<String>,
    /// Expose an external VNC endpoint: off | on | <port> | <host>:<port>.
    #[arg(long)]
    vnc: Option<String>,
    /// WebSocket listener for noVNC: off | on | <port> (requires --vnc).
    #[arg(long)]
    vnc_ws: Option<String>,
    /// VNC password; loopback defaults to none, non-loopback auto-generates.
    /// Ignored when no endpoint is exposed (no --vnc and no BERRY_VNC).
    #[arg(long)]
    vnc_pass: Option<String>,
    /// TLS (VeNCrypt) cert dir for the endpoint (requires --vnc).
    #[arg(long)]
    vnc_tls: Option<String>,
}

#[derive(Parser, Debug)]
struct VncCmd {
    #[command(subcommand)]
    action: VncAction,
}

#[derive(Subcommand, Debug)]
enum VncAction {
    /// Show the external endpoint (listen/uri/auth/clients).
    Status(VncStatusCmd),
    /// Rotate or expire the VNC password (needs an auth-enabled endpoint).
    Passwd(VncPasswdCmd),
    /// Full RFB self-check through the endpoint (auth + one frame);
    /// --ws switches to the browser (websocket) path.
    Check(VncCheckCmd),
    /// Open the endpoint in the platform VNC viewer (macOS).
    Open(VncOpenCmd),
    /// Serve the BerryOS shell page for browser access (vendored noVNC
    /// kept at /novnc/ as the escape hatch; plaintext runs proxy
    /// nothing; --tls on a TLS run adds a local wss proxy).
    Web(VncWebCmd),
    /// Generate a self-signed x509 cert set for --vnc-tls (openssl).
    Certs(VncCertCmd),
}

#[derive(Parser, Debug)]
struct VncStatusCmd {
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct VncPasswdCmd {
    #[arg(long)]
    run: Option<String>,
    /// Set an explicit password (default: generate a random one).
    #[arg(long)]
    set: Option<String>,
    /// Generate a random password (default behavior, kept for clarity).
    #[arg(long)]
    generate: bool,
    /// Schedule expiry: never | <positive seconds>.
    #[arg(long)]
    expire: Option<String>,
}

#[derive(Parser, Debug)]
struct VncCheckCmd {
    #[arg(long)]
    run: Option<String>,
    /// Password for the check; default reads the run's vnc.pass.
    #[arg(long)]
    password: Option<String>,
    /// Check the websocket (browser) endpoint instead of TCP: ws/wss
    /// upgrade + RFB handshake to ServerInit, the exact path noVNC takes.
    #[arg(long)]
    ws: bool,
    /// Certificate dir for TLS (VeNCrypt) endpoints; default reads the
    /// run's --vnc-tls directory. Ignored on plaintext endpoints.
    #[arg(long)]
    ca: Option<PathBuf>,
    /// Skip TLS certificate verification (explicit escape hatch; prints
    /// a warning). Ignored on plaintext endpoints; excludes --ca.
    #[arg(long)]
    insecure: bool,
}

#[derive(Parser, Debug)]
struct VncOpenCmd {
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct VncWebCmd {
    #[arg(long)]
    run: Option<String>,
    /// Port for the local page server (default: pick a free one; 0 is
    /// refused — the URL/QR would advertise a dead :0 link).
    #[arg(long, value_parser = berry::web::parse_web_port)]
    port: Option<u16>,
    /// Max concurrent page connections (1..=1024, default 16).
    #[arg(
        long,
        value_parser = berry::web::parse_max_conns,
        default_value_t = berry::web::DEFAULT_MAX_CONNS
    )]
    max_conns: usize,
    /// Serve the page over https from this certificate dir (default on
    /// TLS runs: the run's --vnc-tls directory; then a local wss proxy
    /// carries the browser connection to QEMU).
    #[arg(long, value_name = "DIR")]
    tls: Option<PathBuf>,
    /// Single-port LAN mode: bind 0.0.0.0, serve pages and proxy `/ws`
    /// to QEMU's loopback websocket on the same port — phones on the
    /// same Wi-Fi open the BerryOS desktop directly (requires a
    /// password on the run; QR on by default).
    #[arg(long)]
    lan: bool,
    /// Override the LAN address printed into the URL/QR (requires
    /// --lan; bare IPv6 gets bracketed automatically).
    #[arg(long, value_name = "ADDR")]
    host: Option<String>,
    /// Render the pairing QR in the terminal (default with --lan).
    #[arg(long)]
    qr: bool,
    /// Skip the pairing QR even in --lan mode.
    #[arg(long)]
    no_qr: bool,
    /// Certificate dir overriding the upstream trust source when --lan
    /// serves a TLS run (default: the run's --vnc-tls directory; the
    /// page itself stays http — only the berry->QEMU upstream leg speaks
    /// wss). Requires --lan; excludes --insecure; silently ignored on
    /// plaintext runs.
    #[arg(long, value_name = "DIR")]
    ca: Option<PathBuf>,
    /// Skip the upstream wss certificate verification when --lan serves
    /// a TLS run (escape hatch; prints a warning). Requires --lan;
    /// excludes --ca.
    #[arg(long)]
    insecure: bool,
    /// Open the printed URL in the default browser before serving
    /// (macOS: `open` without the password fragment; other platforms
    /// print a manual hint instead — never an error).
    #[arg(long)]
    open: bool,
}

#[derive(Parser, Debug)]
struct VncCertCmd {
    /// Output directory for ca-cert/ca-key/server-cert/server-key pems.
    dir: PathBuf,
}

#[derive(Parser, Debug)]
struct TapCmd {
    x: u16,
    y: u16,
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct KeyCmd {
    code: String,
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct SwipeCmd {
    x1: u16,
    y1: u16,
    x2: u16,
    y2: u16,
    #[arg(long, default_value_t = 300)]
    ms: u64,
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct TextCmd {
    text: String,
    #[arg(long)]
    run: Option<String>,
}

#[derive(Parser, Debug)]
struct InputCmd {
    #[arg(long)]
    run: Option<String>,
    #[command(subcommand)]
    action: InputActionCmd,
}

#[derive(Subcommand, Debug)]
enum TestCmd {
    /// Run a berry.test-plan.v1 YAML file or verify a saved JSON receipt offline.
    Plan {
        #[arg(required_unless_present = "verify", requires = "console")]
        file: Option<PathBuf>,
        /// Explicit test run directory (serial.sock, serial.log; GUI also needs RFB/QMP).
        #[arg(long, requires = "file")]
        console: Option<PathBuf>,
        #[arg(long, conflicts_with_all = ["file", "console"])]
        verify: Option<PathBuf>,
    },
}

#[derive(Parser, Debug)]
struct DevLoopCmd {
    /// Guest architecture. Defaults to x86_64 for BUI, aarch64 for services.
    #[arg(long, value_parser = ["x86_64", "aarch64"])]
    arch: Option<String>,
    /// Source directory snapshot; each `*.toml` edit becomes one iteration.
    #[arg(long)]
    source: Option<PathBuf>,
    /// BUI iterations (default 2); in service mode must equal candidate count.
    #[arg(long)]
    iterations: Option<u32>,
    /// Run the local golden/rejection preflight instead of iterations.
    #[arg(long)]
    self_test: bool,
    /// Optional JSON report path.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Preflight a native child ELF; repeat once for a distinct second build.
    /// No service is restarted by this host-only command.
    #[arg(long, value_name = "CHILD_ELF", conflicts_with = "source")]
    service: Vec<PathBuf>,
}

#[derive(Parser, Debug)]
struct RspCmd {
    /// Run the deterministic in-memory protocol/transport self-test.
    #[arg(long)]
    self_test: bool,
    /// Endpoint URI: unix:/path, tcp:HOST:PORT, or serial:/path.
    #[arg(long, value_name = "URI")]
    endpoint: Option<String>,
    /// Unix-domain socket endpoint (equivalent to --endpoint unix:PATH).
    #[arg(long, value_name = "PATH")]
    unix: Option<PathBuf>,
    /// TCP endpoint (HOST:PORT; equivalent to --endpoint tcp:HOST:PORT).
    #[arg(long, value_name = "HOST:PORT")]
    tcp: Option<String>,
    /// Serial byte-stream placeholder (PATH; equivalent to --endpoint serial:PATH).
    #[arg(long, value_name = "PATH", visible_alias = "tty")]
    serial: Option<PathBuf>,
    /// Software breakpoint address (hex, with optional 0x prefix).
    #[arg(long, value_parser = parse_hex_u64)]
    breakpoint: Option<u64>,
    /// Number of single-step requests after the breakpoint hit.
    #[arg(long, default_value_t = 0)]
    steps: usize,
    /// Expected PC at the software-breakpoint stop (defaults to --breakpoint).
    #[arg(long, value_parser = parse_hex_u64)]
    expect_pc: Option<u64>,
    /// Per-request read/write timeout in milliseconds.
    #[arg(long, default_value_t = 5000)]
    timeout_ms: u64,
    /// Human stop-line substring required before the first RSP request.
    #[arg(long, default_value = "DEBUG stop")]
    stop_cue: String,
}

#[derive(Subcommand, Debug)]
enum InputActionCmd {
    /// QEMU qcode, e.g. ret, esc, a.
    Key { code: String },
    /// Type a UTF-8 string as keysyms.
    Text { text: String },
    /// Tap at guest pixel coordinates.
    Tap { x: u16, y: u16 },
    /// Drag from one guest pixel to another.
    Swipe {
        x1: u16,
        y1: u16,
        x2: u16,
        y2: u16,
        #[arg(long, default_value_t = 300)]
        ms: u64,
    },
}

fn main() {
    #[cfg(all(windows, not(feature = "gui")))]
    if std::env::args_os().len() == 1 {
        windows_console::hide_console();
    }
    let cli = Cli::parse();
    let json = cli.json;
    let plan = matches!(cli.cmd, Some(Cmd::Test(_)));
    let verbose = cli.verbose;
    let code = match dispatch(cli) {
        Ok(()) => 0,
        Err(e) => {
            if verbose && !json {
                eprintln!("debug: {e:?}");
            }
            // A failed test already wrote its single machine-readable receipt.
            // reload-assert and test plan emit their own machine receipt for
            // assertion failures (code 8); avoid appending a second JSON line.
            if !(json && e.code == 8) {
                e.print(json && !(plan && e.code == 8));
            }
            e.code
        }
    };
    if code != 0 {
        std::process::exit(code);
    }
}

fn dispatch(cli: Cli) -> Result<()> {
    match cli.cmd {
        Some(Cmd::Doctor) => berry::doctor::cmd(cli.json),
        Some(Cmd::Run(c)) => {
            if c.self_test {
                return berry::run_desktop::self_test(cli.json);
            }
            if let Some(product) = c.product {
                return berry::run_desktop::command(
                    product,
                    c.reload_debug,
                    &c.reload_source,
                    c.keep,
                    &c.accel,
                    c.memory,
                    Duration::from_secs(c.timeout),
                    cli.json,
                );
            }
            if c.reload_debug {
                return Err(BerryError::new(
                    2,
                    "run --reload-debug requires --product qemu-virt-rich",
                ));
            }
            commands::run(RunArgs {
                kernel: c.kernel,
                marker: c.marker,
                timeout: Duration::from_secs(c.timeout),
                accel: c.accel,
                memory: c.memory,
                follow: c.follow,
                keep: c.keep,
                json: cli.json,
            })
        }
        Some(Cmd::Shot(c)) => commands::shot(ShotArgs {
            image: c.image,
            marker: if c.wait_marker.is_empty() {
                None
            } else {
                Some(c.wait_marker)
            },
            delay: Duration::from_millis(c.delay_ms),
            out: c.out,
            profile: c.profile,
            accel: c.accel,
            memory: c.memory,
            timeout: Duration::from_secs(c.timeout),
            keep: c.keep,
            display_mode: c.display_mode,
            boot_mode: c.boot_mode,
            json: cli.json,
        }),
        Some(Cmd::Display(c)) => match c.action {
            DisplayAction::List => commands::display_list(cli.json),
            DisplayAction::Set(s) => {
                commands::display_set(s.run.as_deref(), &s.profile, s.restart, cli.json)
            }
        },
        Some(Cmd::Shortcut(c)) => {
            commands::shortcut(c.run.as_deref(), &c.action, cli.json)
        }
        Some(Cmd::Events(c)) => {
            commands::events(c.run.as_deref(), c.tail, c.follow, c.filter.as_deref(), cli.json)
        }
        Some(Cmd::DevLoop(c)) => dev_loop::command(
            c.arch.as_deref().unwrap_or(if c.service.is_empty() { "x86_64" } else { "aarch64" }),
            c.iterations.unwrap_or(if c.service.is_empty() { 2 } else { c.service.len() as u32 }),
            c.self_test,
            c.output.as_deref(),
            c.source.as_deref(),
            &c.service,
        ),
        Some(Cmd::Dev(c)) => reload_assert::command(c, cli.json),
        Some(Cmd::Test(TestCmd::Plan { file, console, verify })) => {
            berry::test_plan::command(file.as_deref(), console.as_deref(), verify.as_deref())
        }
        Some(Cmd::Stats(c)) => commands::stats(c.run.as_deref(), cli.json),
        Some(Cmd::Inspect(c)) => {
            commands::inspect(c.run.as_deref(), c.tail, c.filter.as_deref(), cli.json)
        }
        Some(Cmd::SemanticSnapshot { input, expect }) => {
            semantic_snapshot::run(&input, expect.as_deref(), cli.json)
        }
        Some(Cmd::SemanticTree {
            input,
            whole_tree,
            expect,
        }) => semantic_tree::run(&input, whole_tree, expect.as_deref(), cli.json),
        Some(Cmd::SemanticAction { request, context, frame }) => {
            berry::semantic_action::run(&request, &context, &frame, cli.json)
        }
        Some(Cmd::SemanticSwipeProof { log, signed, key }) => {
            berry::semantic_action::swipe_proof::run(&log, &signed, &key, cli.json)
        }
        Some(Cmd::SemanticActionConsume {
            fixture,
            request,
            context,
            frame,
        }) => berry::semantic_action::consume_fixture_paths(
            &fixture,
            &request,
            &context,
            &frame,
            cli.json,
        ),
        Some(Cmd::SemanticStable {
            frame,
            expect,
            tree,
            whole_tree,
        }) => {
            let projection = if tree {
                semantic_snapshot::Projection::Tree { whole_tree }
            } else {
                semantic_snapshot::Projection::Snapshot
            };
            semantic_snapshot::stable_with_projection(&frame, &expect, projection, cli.json)
        }
        Some(Cmd::SemanticTap {
            run,
            input,
            expect,
            node_id,
            dry_run,
        }) => semantic_tap::run(&run, &input, &expect, node_id.get(), dry_run, cli.json),
        Some(Cmd::TapForensics {
            run,
            input,
            expect,
            node_id,
            marker,
            timeout_ms,
            settle_ms,
        }) => semantic_forensics::run(
            Some(&run),
            &input,
            &expect,
            node_id.get(),
            &marker,
            timeout_ms,
            settle_ms,
            cli.json,
        ),
        Some(Cmd::Fixture(command)) => command.run(cli.json),
        Some(Cmd::SemanticFixture { input, output }) => {
            semantic_fixture::run(&input, &output, cli.json)
        }
        Some(Cmd::Semloop {
            run,
            tree_from,
            input,
            expect,
            node_id,
            marker,
            timeout_ms,
            settle_ms,
        }) => semantic_loop2::run(
            Some(&run),
            &tree_from,
            &input,
            &expect,
            node_id.get(),
            &marker,
            timeout_ms,
            settle_ms,
            cli.json,
        ),
        Some(Cmd::Semdispatch {
            run,
            node_id,
            marker,
            timeout_ms,
            settle_ms,
        }) => semantic_dispatch::run(
            Some(&run),
            node_id.get(),
            &marker,
            timeout_ms,
            settle_ms,
            cli.json,
        ),
        Some(Cmd::Record(c)) => {
            commands::record(
                c.run.as_deref(),
                &c.out,
                c.frames,
                c.interval_ms,
                c.apng.as_deref(),
                cli.json,
            )
        }
        Some(Cmd::Play(c)) => commands::play(&c.file, c.run.as_deref(), cli.json),
        Some(Cmd::Host(c)) => commands::host(commands::HostArgs {
            image: c.image,
            profile: c.profile,
            accel: c.accel,
            memory: c.memory,
            display_mode: c.display_mode,
            boot_mode: c.boot_mode,
            keep: c.keep,
            restart_on_crash: c.restart_on_crash,
            vnc_spec: c.vnc,
            vnc_ws: c.vnc_ws,
            vnc_pass: c.vnc_pass,
            vnc_pass_file: c.vnc_pass_file,
            vnc_tls: c.vnc_tls,
        }),
        Some(Cmd::Device(c)) => match c.action {
            DeviceAction::Start(s) => commands::device_start(DeviceStartArgs {
                image: s.image,
                profile: s.profile,
                accel: s.accel,
                memory: s.memory,
                display_mode: s.display_mode,
                boot_mode: s.boot_mode,
                keep: s.keep,
                foreground: s.foreground,
                restart_on_crash: s.restart_on_crash,
                json: cli.json,
                vnc_spec: s.vnc,
                vnc_ws: s.vnc_ws,
                vnc_pass: s.vnc_pass,
                vnc_pass_file: None,
                vnc_tls: s.vnc_tls,
            }),
            DeviceAction::List => commands::device_list(cli.json),
            DeviceAction::Status(s) => commands::device_status(s.run.as_deref(), cli.json),
            DeviceAction::Restart(s) => commands::device_restart(s.run.as_deref(), cli.json),
            DeviceAction::Stop(s) => commands::device_stop(s.run.as_deref(), cli.json),
            DeviceAction::Cleanup(s) => {
                commands::device_cleanup(s.run.as_deref(), s.all, cli.json)
            }
        },
        Some(Cmd::Rsp(c)) => commands::rsp(RspArgs {
            endpoint: c.endpoint,
            unix: c.unix,
            tcp: c.tcp,
            serial: c.serial,
            self_test: c.self_test,
            breakpoint: c.breakpoint,
            steps: c.steps,
            expect_pc: c.expect_pc,
            timeout: Duration::from_millis(c.timeout_ms),
            stop_cue: c.stop_cue,
            json: cli.json,
        }),
        Some(Cmd::Power(c)) => {
            commands::power(c.run.as_deref(), &c.action, c.force, cli.json)
        }
        Some(Cmd::Logs(c)) => {
            commands::logs(c.run.as_deref(), c.tail, c.follow, cli.json)
        }
        Some(Cmd::Console(c)) => commands::console(c.run.as_deref()),
        Some(Cmd::Screenshot(c)) => commands::screenshot(ScreenshotArgs {
            run: c.run,
            out: c.out,
            settle: Duration::from_millis(c.settle_ms),
            timeout: Duration::from_secs(c.timeout),
            json: cli.json,
        }),
        Some(Cmd::Shell(c)) => commands::shell(ShellArgs {
            attach: c.attach,
            image: c.image,
            profile: c.profile,
            scale: parse_scale(&c.scale)?,
            accel: c.accel,
            memory: c.memory,
            timeout: Duration::from_secs(c.timeout),
            keep: c.keep,
            display_mode: c.display_mode,
            boot_mode: c.boot_mode,
            json: cli.json,
            vnc_spec: c.vnc,
            vnc_ws: c.vnc_ws,
            vnc_pass: c.vnc_pass,
            vnc_tls: c.vnc_tls,
        }),
        Some(Cmd::Input(c)) => commands::input(InputArgs {
            run: c.run,
            action: match c.action {
                InputActionCmd::Key { code } => InputAction::Key(code),
                InputActionCmd::Text { text } => InputAction::Text(text),
                InputActionCmd::Tap { x, y } => InputAction::Tap(x, y),
                InputActionCmd::Swipe { x1, y1, x2, y2, ms } => {
                    InputAction::Swipe { x1, y1, x2, y2, ms }
                }
            },
            json: cli.json,
        }),
        Some(Cmd::Tap(c)) => commands::input(InputArgs {
            run: c.run,
            action: InputAction::Tap(c.x, c.y),
            json: cli.json,
        }),
        Some(Cmd::Key(c)) => commands::input(InputArgs {
            run: c.run,
            action: InputAction::Key(c.code),
            json: cli.json,
        }),
        Some(Cmd::Swipe(c)) => commands::input(InputArgs {
            run: c.run,
            action: InputAction::Swipe {
                x1: c.x1,
                y1: c.y1,
                x2: c.x2,
                y2: c.y2,
                ms: c.ms,
            },
            json: cli.json,
        }),
        Some(Cmd::Text(c)) => commands::input(InputArgs {
            run: c.run,
            action: InputAction::Text(c.text),
            json: cli.json,
        }),
        Some(Cmd::Vnc(c)) => match c.action {
            VncAction::Status(s) => commands::vnc_status(s.run.as_deref(), cli.json),
            VncAction::Passwd(s) => {
                // Plan contract: --set/--generate/--expire are mutually
                // exclusive (commands::vnc_passwd only sees --set vs --expire,
                // so the --generate pairs are rejected here).
                if s.generate && (s.set.is_some() || s.expire.is_some()) {
                    return Err(BerryError::new(
                        2,
                        "--generate is mutually exclusive with --set/--expire",
                    ));
                }
                commands::vnc_passwd(
                    s.run.as_deref(),
                    // None (default, or explicit --generate) generates.
                    s.set.as_deref(),
                    s.expire.as_deref(),
                    cli.json,
                )
            }
            VncAction::Check(s) => {
                commands::vnc_check(
                    s.run.as_deref(),
                    s.password.as_deref(),
                    s.ca.as_deref(),
                    s.insecure,
                    s.ws,
                    cli.json,
                )
            }
            VncAction::Open(s) => commands::vnc_open(s.run.as_deref(), cli.json),
            VncAction::Web(s) => {
                // Wave-10 flag-family validation (rc=2 usage semantics):
                // --host/--qr/--no-qr only mean something with --lan (a
                // loopback QR is a dead end for phones — wave 9 f4), and
                // --qr × --no-qr is a contradiction.
                if !s.lan && s.host.is_some() {
                    return Err(berry::error::BerryError::new(
                        2,
                        "--host requires --lan".to_string(),
                    )
                    .with_hint("QR 内容与 URL 是 LAN 地址，只在 --lan 模式有意义"));
                }
                if !s.lan && (s.qr || s.no_qr) {
                    return Err(berry::error::BerryError::new(
                        2,
                        "--qr/--no-qr require --lan".to_string(),
                    )
                    .with_hint("QR 内容是 LAN 地址，只在 --lan 模式有意义"));
                }
                if s.qr && s.no_qr {
                    return Err(berry::error::BerryError::new(
                        2,
                        "--qr and --no-qr are mutually exclusive".to_string(),
                    )
                    .with_hint("pass exactly one (default: on with --lan)"));
                }
                // Wave 11 TLS×LAN trust flags: --ca/--insecure shape the
                // /ws proxy's upstream rustls client on TLS runs; they
                // only mean something under --lan (loopback TLS runs
                // serve their own https form), and naming both trust
                // sources at once is a contradiction.
                if s.ca.is_some() && s.insecure {
                    return Err(berry::error::BerryError::new(
                        2,
                        "--ca and --insecure are mutually exclusive".to_string(),
                    ));
                }
                if !s.lan && (s.ca.is_some() || s.insecure) {
                    return Err(berry::error::BerryError::new(
                        2,
                        "--ca/--insecure require --lan".to_string(),
                    )
                    .with_hint("上游 wss 信任源只在 --lan 模式有意义（环回 TLS run 走自带 https 形态）"));
                }
                if let Some(h) = s.host.as_deref() {
                    berry::lan::validate_host_override(h)?;
                }
                commands::vnc_web(
                    s.run.as_deref(),
                    s.port,
                    s.max_conns,
                    s.tls.as_deref(),
                    s.lan,
                    s.host.as_deref(),
                    match (s.qr, s.no_qr) {
                        (true, false) => Some(true),
                        (false, true) => Some(false),
                        _ => None,
                    },
                    s.open,
                    s.ca.as_deref(),
                    s.insecure,
                    cli.json,
                )
            }
            VncAction::Certs(s) => commands::vnc_certs(&s.dir, cli.json),
        },
        Some(Cmd::Symbolize(c)) => {
            // 单次剥 0x/0X 前缀（trim_start_matches 会把 "0x0x10" 剥成 "10"）。
            let digits = c
                .pc
                .strip_prefix("0x")
                .or_else(|| c.pc.strip_prefix("0X"))
                .unwrap_or(&c.pc);
            let pc = u64::from_str_radix(digits, 16).map_err(|e| {
                BerryError::internal(format!("symbolize: --pc 非十六进制：{e}"))
            })?;
            let elf = std::fs::read(&c.elf).map_err(|e| {
                BerryError::internal(format!("symbolize: 读 {}: {e}", c.elf.display()))
            })?;
            let syms = berry::symbolize::load_symbols(&elf)?;
            match berry::symbolize::nearest(&syms, pc) {
                Some((s, off)) => {
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::json!({"v": 1, "t": "symbolize",
                                "pc": format!("0x{pc:x}"),
                                "symbol": s.name, "off": off,
                                "value": format!("0x{:x}", s.value)})
                        );
                    } else {
                        println!("0x{pc:x} = {}+0x{off:x}（st_value 0x{:x}）",
                                 s.name, s.value);
                    }
                    Ok(())
                }
                None => Err(BerryError::internal(format!(
                    "symbolize: 0x{pc:x} 早于首符号（表内最小 st_value 0x{:x}）",
                    syms[0].value
                ))),
            }
        }
        Some(Cmd::CrashLog(c)) => {
            let disk = std::fs::read(&c.disk).map_err(|e| {
                BerryError::internal(format!(
                    "crash-log: 读 {}: {e}", c.disk.display()
                ))
            })?;
            let buf = berry::crashlog::read_root_file(&disk, "CBOX.LOG").map_err(
                |e| BerryError::internal(format!("crash-log: {}", e.message())),
            )?;
            let (recs, rejected) = berry::crashlog::parse_ledger(&buf);
            // 全毁形态：账本非空而零行可解析——与「干净空账本/健康」不可
            // 同形（exit 0），非零退出如实报。
            if !buf.is_empty() && recs.is_empty() {
                return Err(BerryError::internal(
                    "crash-log: 账本非空但零行可解析（全毁形态——盘面/账本\
                     撕裂超出 FAT 链检范围）",
                ));
            }
            if cli.json {
                if rejected > 0 {
                    // JSON 面：human 诊断走 stderr（--json 契约）。
                    eprintln!("crash-log: 拒 {rejected} 坏行（如实注记）");
                }
                for (fp, st) in berry::crashlog::aggregate(&recs) {
                    let sym = match berry::crashlog::symbolize_fp(&fp, c.elf_dir.as_deref()) {
                        berry::crashlog::SymHit::Hit { name, off, src } => {
                            serde_json::json!({"name": name, "off": off, "src": src})
                        }
                        berry::crashlog::SymHit::None(why) => {
                            serde_json::json!({"none": why})
                        }
                    };
                    println!(
                        "{}",
                        serde_json::json!({"v": 1, "t": "crash-fp",
                            "count": st.count, "boot_first": st.boot_first,
                            "boot_last": st.boot_last, "kind": fp.kind,
                            "task": fp.task, "pc": format!("0x{:x}", fp.pc),
                            "lr": format!("0x{:x}", fp.lr), "sym": sym})
                    );
                }
            } else {
                println!(
                    "{}",
                    berry::crashlog::report_human(
                        &recs, rejected, &c.disk, c.elf_dir.as_deref()
                    )
                );
            }
            Ok(())
        }
        Some(Cmd::SyscallTrace { receipt }) => {
            println!("{}", berry::syscall_trace::read(&receipt)?);
            Ok(())
        }
        Some(Cmd::TraceExport { input, receipt, format }) => {
            let path = input.or(receipt).ok_or_else(|| BerryError::new(2, "trace-export requires RECEIPT or --input RECEIPT"))?;
            commands::trace_export(path, format)
        }
        Some(Cmd::CrashReceipt(c)) => berry::crash_receipt::command(
            c.input.as_deref(),
            c.receipt.as_deref(),
            c.raw.as_deref(),
            c.verify,
            c.arch.as_deref(),
            c.boot_id.as_deref(),
            c.task.as_deref(),
            c.commit.as_deref(),
            c.elf_dir.as_deref(),
            cli.json,
        ),
        Some(Cmd::Bshrc(c)) => {
            // 盘解析（C2 写语境三级薄函数）先行——错误面已带指路。
            let disk = berry::bshrc::resolve_disk(c.disk.as_deref(), &c.profile)?;
            let disk_arg = disk.display().to_string();
            match c.action {
                BshrcAction::Set(s) => {
                    if s.pairs.is_empty() {
                        return Err(BerryError::new(
                            2,
                            "bshrc set 须至少一对 KEY=VALUE".to_string(),
                        ));
                    }
                    let mut pairs: Vec<(Vec<u8>, Vec<u8>)> = Vec::with_capacity(s.pairs.len());
                    for p in &s.pairs {
                        let (k, v) = match p.split_once('=') {
                            Some((k, v)) => (k.as_bytes().to_vec(), v.as_bytes().to_vec()),
                            None => {
                                return Err(BerryError::new(
                                    2,
                                    format!("bshrc set 参数须 KEY=VALUE 形：{p:?}"),
                                ));
                            }
                        };
                        pairs.push((k, v));
                    }
                    let keys: Vec<String> = pairs
                        .iter()
                        .map(|(k, _)| String::from_utf8_lossy(k).into_owned())
                        .collect();
                    let out = berry::bshrc::set(&disk, &pairs)?;
                    // human 形成功零 stdout（脚本面以 rc 判）；软警已在
                    // 库内走 stderr。
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::json!({"v": 1, "t": "bshrc.set", "path": disk_arg,
                                "keys": keys, "bytes": out.bytes, "clusters": out.clusters})
                        );
                    }
                    Ok(())
                }
                BshrcAction::Get(g) => {
                    let key = g.key.as_bytes().to_vec();
                    match berry::bshrc::get(&disk, &key)? {
                        Some(v) => {
                            let value = String::from_utf8_lossy(&v).into_owned();
                            if cli.json {
                                println!(
                                    "{}",
                                    serde_json::json!({"v": 1, "t": "bshrc.get",
                                        "key": g.key, "value": value})
                                );
                            } else {
                                println!("{value}"); // 裸值（脚本友好）
                            }
                            Ok(())
                        }
                        None => Err(BerryError::env(format!(
                            "bshrc: 键 {} 缺席（BSHRC.CFG 无此键）",
                            g.key
                        ))
                        .with_hint("berry bshrc list 查看在库键")),
                    }
                }
                BshrcAction::List => {
                    let entries = berry::bshrc::list(&disk)?;
                    if cli.json {
                        println!(
                            "{}",
                            serde_json::json!({"v": 1, "t": "bshrc.list", "path": disk_arg,
                                "entries": entries.iter().map(|(k, v)| serde_json::json!({
                                    "key": String::from_utf8_lossy(k),
                                    "value": String::from_utf8_lossy(v),
                                })).collect::<Vec<_>>()})
                        );
                    } else {
                        // KEY=VALUE 行——与文件形一致（脚本友好）。
                        for (k, v) in &entries {
                            println!(
                                "{}={}",
                                String::from_utf8_lossy(k),
                                String::from_utf8_lossy(v)
                            );
                        }
                    }
                    Ok(())
                }
                BshrcAction::Rm(r) => {
                    let key = r.key.as_bytes().to_vec();
                    match berry::bshrc::rm(&disk, &key)? {
                        Some(out) => {
                            if cli.json {
                                println!(
                                    "{}",
                                    serde_json::json!({"v": 1, "t": "bshrc.rm",
                                        "path": disk_arg, "key": r.key,
                                        "bytes": out.bytes, "clusters": out.clusters})
                                );
                            }
                            Ok(())
                        }
                        None => Err(BerryError::env(format!(
                            "bshrc: 键 {} 缺席（BSHRC.CFG 无此键）",
                            r.key
                        ))
                        .with_hint("berry bshrc list 查看在库键")),
                    }
                }
            }
        }
        Some(Cmd::Version) => {
            commands::version(cli.json);
            Ok(())
        }
        Some(Cmd::App(a)) => {
            let argv: Vec<String> = match a.action {
                AppAction::New { dir, id, gui } => {
                    let mut argv = vec![
                        "--new".to_string(),
                        dir.to_string_lossy().into_owned(),
                        "--id".to_string(),
                        id,
                    ];
                    if gui {
                        argv.push("--gui".to_string());
                    }
                    argv
                }
                AppAction::Check { bap } => vec![
                    "--check".to_string(),
                    bap.to_string_lossy().into_owned(),
                ],
                AppAction::Pack { out, stage_dir } => vec![
                    out.to_string_lossy().into_owned(),
                    stage_dir.to_string_lossy().into_owned(),
                ],
            };
            if cli.json {
                match mkapp::json::json_main_dispatch(&argv) {
                    Some((text, 0)) => {
                        println!("{text}");
                        Ok(())
                    }
                    Some((text, code)) => {
                        println!("{text}");
                        Err(BerryError::new(code as i32, "mkapp rejected"))
                    }
                    None => Err(BerryError::new(2, "invalid berry app arguments")),
                }
            } else {
                match argv.as_slice() {
                    [flag, dir, id_flag, id, gui] if flag == "--new" && id_flag == "--id" && gui == "--gui" => {
                        let summary = mkapp::new::do_new(dir, id, true)
                            .map_err(|e| BerryError::new(1, e.message))?;
                        println!("{}", summary.line());
                        Ok(())
                    }
                    [flag, dir, id_flag, id] if flag == "--new" && id_flag == "--id" => {
                        let summary = mkapp::new::do_new(dir, id, false)
                            .map_err(|e| BerryError::new(1, e.message))?;
                        println!("{}", summary.line());
                        Ok(())
                    }
                    [flag, bap] if flag == "--check" => {
                        let summary = mkapp::check::check_bap(bap)
                            .map_err(|e| BerryError::new(1, e.message))?;
                        println!("{}", summary.line(bap));
                        Ok(())
                    }
                    [out, stage] => {
                        let summary = mkapp::build::build(out, stage)
                            .map_err(|e| BerryError::new(1, e.message))?;
                        println!("{}", summary.line());
                        Ok(())
                    }
                    _ => Err(BerryError::new(2, "invalid berry app arguments")),
                }
            }
        }
        Some(Cmd::Home) => {
            // 单源出口：run 目录/数据盘/vars 持久位的根（BERRY_HOME 覆写
            // 与 Windows LOCALAPPDATA 分支只活在这里——justfile 勿再复制）。
            println!("{}", berry::run_dir::home().display());
            Ok(())
        }
        None => {
            // Finder/double-click has no TTY; a terminal invocation without a
            // subcommand should teach instead of surprising.
            if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
                let mut cmd = Cli::command();
                let _ = cmd.print_help();
                println!();
                return Ok(());
            }
            let timeout = std::env::var("BERRY_SHELL_TIMEOUT")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0);
            commands::shell(ShellArgs {
                attach: None,
                image: None,
                // 与 `berry shell` 默认一致（2026-11-13 owner 裁定：双击/
                // 无参入口 = 横屏 1080P + 硬件加速，统一启动形态）。
                profile: "desktop".to_string(),
                scale: ScaleMode::Fit,
                accel: "auto".to_string(),
                memory: None,
                timeout: Duration::from_secs(timeout),
                keep: std::env::var_os("BERRY_SHELL_KEEP").is_some(),
                display_mode: None,
                boot_mode: None,
                json: false,
                vnc_spec: None,
                vnc_ws: None,
                vnc_pass: None,
                vnc_tls: None,
            })
        }
    }
}

fn parse_scale(s: &str) -> Result<ScaleMode> {
    match s {
        "fit" => Ok(ScaleMode::Fit),
        "1" => Ok(ScaleMode::Integer(1)),
        "2" => Ok(ScaleMode::Integer(2)),
        other => Err(BerryError::new(2, format!("unknown scale '{other}'"))
            .with_hint("fit | 1 | 2")),
    }
}

fn parse_hex_u64(s: &str) -> std::result::Result<u64, String> {
    let digits = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")).unwrap_or(s);
    u64::from_str_radix(digits, 16).map_err(|e| format!("expected hexadecimal address: {e}"))
}

/// 十三刀补：main.rs 1043 行零测试破冰——parse_scale 接受梯与拒面
/// （dispatch 面唯一可直测纯函数；bad 形态码位 2 + hint 词表钉板）。
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scale_accepts_fit_one_two() {
        assert!(matches!(parse_scale("fit").unwrap(), ScaleMode::Fit));
        assert!(matches!(parse_scale("1").unwrap(), ScaleMode::Integer(1)));
        assert!(matches!(parse_scale("2").unwrap(), ScaleMode::Integer(2)));
        // 大小写敏感：FIT 非词表内形态。
        let e = parse_scale("FIT").unwrap_err();
        assert_eq!(e.code, 2);
        assert!(e.hint.unwrap_or_default().contains("fit | 1 | 2"));
        for bad in ["3", "0", "", " 1", "1x", "-1", "integer"] {
            let e = parse_scale(bad).unwrap_err();
            assert_eq!(e.code, 2, "bad={bad:?}");
            assert!(e.hint.unwrap_or_default().contains("fit | 1 | 2"), "bad={bad:?}");
        }
    }

    #[test]
    fn cli_parses_berry_app_subcommands() {
        let cli = Cli::try_parse_from(["berry", "--json", "app", "new", "/tmp/demo", "--id", "DEMO"]).unwrap();
        assert!(cli.json);
        assert!(matches!(cli.cmd, Some(Cmd::App(AppCmd { action: AppAction::New { .. } }))));

        let cli2 = Cli::try_parse_from(["berry", "app", "check", "/tmp/DEMO.bap"]).unwrap();
        assert!(matches!(cli2.cmd, Some(Cmd::App(AppCmd { action: AppAction::Check { .. } }))));

        let cli3 = Cli::try_parse_from(["berry", "app", "pack", "/tmp/DEMO.bap", "/tmp/stage"]).unwrap();
        assert!(matches!(cli3.cmd, Some(Cmd::App(AppCmd { action: AppAction::Pack { .. } }))));
    }

    #[test]
    fn cli_parses_inspect_subcommand() {
        let cli = Cli::try_parse_from([
            "berry", "--json", "inspect", "--run", "demo-run", "--tail", "20", "--filter", "window",
        ])
        .unwrap();
        assert!(cli.json);
        match cli.cmd {
            Some(Cmd::Inspect(c)) => {
                assert_eq!(c.run.as_deref(), Some("demo-run"));
                assert_eq!(c.tail, 20);
                assert_eq!(c.filter.as_deref(), Some("window"));
            }
            other => panic!("unexpected cmd: {other:?}"),
        }

        let def = Cli::try_parse_from(["berry", "inspect"]).unwrap();
        match def.cmd {
            Some(Cmd::Inspect(c)) => {
                assert!(c.run.is_none());
                assert_eq!(c.tail, 50);
                assert!(c.filter.is_none());
            }
            other => panic!("unexpected cmd: {other:?}"),
        }
    }
}
