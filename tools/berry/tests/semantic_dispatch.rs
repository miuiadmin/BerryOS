//! `berry semdispatch` 的离线机检：真 CLI、隔离 run 树、假 control 服务器
//! （Unix NDJSON）与合成串口/像素。不启 QEMU、不碰真客机。
//!
//! 反例矩阵（轮 12 三片验收）：
//! - 派发 ok + 三面齐绿（新鲜回执行 + 客机标记 + 帧在 + 像素差）→ exit 0；
//! - 客机拒绝分型透传（node-absent / not-activate / disabled）→ exit 8；
//! - 客机回执 verdict 未知（坏行）→ guest-unknown-verdict 红；
//! - 仅发送成功（text 注入后客机无新行）→ sent-only 红；
//! - 重放（回执行在派发前已存在且无新行）→ replay 红；
//! - 缺帧（ok 行新鲜但控制端取不到帧）→ missing-frame 红；
//! - 像素无变化 → pixel-unchanged 红；
//! - 宿主标记面缺席（marker 不新鲜）→ replay 红。

use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

static SEQ: AtomicU32 = AtomicU32::new(0);

/// 假 control 服务器模式：
/// - `ok`：收到 text 注入即追加 `launcher: SEMDISPATCH 7 ok` + 客机标记行；
///   截图前/后字节不同。
/// - `reject:<verdict>`：text 后追加拒绝行。
/// - `unknown`：text 后追加坏 verdict 行。
/// - `silent`：text 后不追加任何行。
/// - `no-frame`：text 后追加 ok 行，但**第二次**截图（派发后）失败。
/// - `same-pixels`：前后截图字节相同。
/// - `no-marker`：追加 ok 行但不追加客机标记行（marker 面缺席）。
/// - `wrong-node`：追加另一个 node_id 的 ok 行，不能确认当前请求。
/// - `trailing`：回执带尾随字段，不能当作单一 verdict。
/// - `duplicate`：同一新鲜回执出现两次，整次判红。
fn serve(socket: PathBuf, serial: PathBuf, mode: &'static str, rx: mpsc::Receiver<()>) {
    let listener = UnixListener::bind(&socket).unwrap();
    let mut shots = 0usize;
    let mut injected = false;
    thread::spawn(move || {
        for conn in listener.incoming() {
            if rx.try_recv().is_ok() {
                return;
            }
            let Ok(mut stream) = conn else { continue };
            let Some(Ok(line)) = BufReader::new(&mut stream).lines().next() else { continue };
            let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
            let op = req.get("op").and_then(Value::as_str).unwrap_or("");
            let args = req.get("args").cloned().unwrap_or(Value::Null);
            let reply = match op {
                "text" => {
                    injected = true;
                    if !matches!(mode, "silent" | "pre-event") {
                        let (node, verdict) = match mode {
                            "ok" | "duplicate" | "late-reject" | "no-frame" | "same-pixels" | "no-marker"
                            | "no-write" | "malformed-png" | "wrong-geometry" | "cut-line" => ("7", "ok"),
                            "leading-zero" => ("07", "ok"),
                            "wrong-node" => ("8", "ok"),
                            "trailing" => ("7", "ok extra"),
                            "unknown" => ("7", "weird"),
                            m => ("7", m.strip_prefix("reject:").unwrap_or("node-absent")),
                        };
                        let mut f = fs::OpenOptions::new().append(true).create(true).open(&serial).unwrap();
                        writeln!(f, "launcher: SEMDISPATCH {node} {verdict}").unwrap();
                        if mode == "duplicate" {
                            writeln!(f, "launcher: SEMDISPATCH {node} {verdict}").unwrap();
                        }
                        if mode != "no-marker" && mode != "duplicate" && mode != "trailing" {
                            writeln!(f, "CLICK node=7 window-open").unwrap();
                        }
                    }
                    json!({"v":1,"id":1,"ok":true,"result":{"n":1}})
                }
                "screenshot" => {
                    shots += 1;
                    if mode == "no-frame" && injected && shots > 1 {
                        json!({"v":1,"id":1,"ok":false,"code":"E_DEVICE",
                               "message":"control screenshot: no VNC frame"})
                    } else {
                        let out = args.get("out").and_then(Value::as_str).unwrap_or("s.png");
                        if mode == "late-reject" && shots > 1 {
                            let mut log = fs::OpenOptions::new().append(true).open(&serial).unwrap();
                            writeln!(log, "launcher: SEMDISPATCH 7 disabled").unwrap();
                        }
                        if mode == "pre-event" && shots == 1 {
                            let mut log = fs::OpenOptions::new().append(true).open(&serial).unwrap();
                            writeln!(log, "launcher: SEMDISPATCH 7 ok\nCLICK node=7 window-open").unwrap();
                        }
                        if shots > 1 && mode == "malformed-png" {
                            fs::write(out, b"not pixels").unwrap();
                        } else if shots > 1 && mode == "no-write" {
                            // ACK without writing, with a real previous capture in the session.
                            let old = serial.with_file_name("semdispatch-post.png");
                            berry::png::write_png(&old, 128, 96, &vec![9; 128 * 96 * 3]).unwrap();
                        } else {
                            let width = if shots > 1 && mode == "wrong-geometry" { 127 } else { 128 };
                            let px = u8::from(shots > 1 && mode != "same-pixels");
                            berry::png::write_png(Path::new(out), width, 96, &vec![px; width as usize * 96 * 3]).unwrap();
                        }
                        json!({"v":1,"id":1,"ok":true,
                               "result":{"path": out, "width": 128, "height": 96, "source": "vnc"}})
                    }
                }
                "status" => json!({"v":1,"id":1,"ok":true,"result":{"state":"running"}}),
                _ => json!({"v":1,"id":1,"ok":false,"code":"E_PROTOCOL","message":"unknown op"}),
            };
            let _ = writeln!(stream, "{reply}");
            let _ = stream.flush();
        }
    });
}

struct Fixture {
    root: PathBuf,
    _tx: mpsc::Sender<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self._tx.send(());
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn run_dir(root: &Path) -> PathBuf {
    root.join("run/selected")
}

fn fixture(mode: &'static str, seed_receipt: bool) -> Fixture {
    // Unix 域套接字路径受 SUN_LEN（104B）帽：根目录用短名（序号区分用例）。
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("sd{}-{}", std::process::id(), n));
    fs::create_dir_all(run_dir(&root)).unwrap();
    let (tx, rx) = mpsc::channel();
    let f = Fixture { root: root.clone(), _tx: tx };
    fs::write(
        run_dir(&root).join("meta.json"),
        r#"{"profile":"phone","display_mode":"128x96@60"}"#,
    )
    .unwrap();
    let serial = run_dir(&root).join("serial.log");
    if seed_receipt {
        // 重放腿：派发之前串口就已有该回执行（旧证据）。
        fs::write(&serial, "boot ok\nlauncher: SEMDISPATCH 7 ok\n").unwrap();
    } else if mode == "cut-line" {
        fs::write(&serial, "boot ok\npartial: ").unwrap();
    } else {
        fs::write(&serial, "boot ok\n").unwrap();
    }
    serve(run_dir(&root).join("control.sock"), serial, mode, rx);
    f
}

fn dispatch(f: &Fixture, marker: &str) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_berry"));
    cmd.current_dir(&f.root)
        .env("BERRY_HOME", &f.root)
        .args([
            "semdispatch", "--json", "--run", "selected",
            "--node-id", "7", "--marker", marker,
            "--timeout-ms", "400", "--settle-ms", "0",
        ]);
    cmd.output().unwrap()
}

fn report(out: &Output) -> Value {
    // 红腿上 CLI 先打回执（含 classification）再打错误行——取回执那条。
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines().rev() {
        if line.contains("\"semdispatch\"") && line.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                return v;
            }
        }
    }
    Value::Null
}

fn case(mode: &'static str, seed: bool, marker: &str, want_code: i32, want_class: &str) {
    let f = fixture(mode, seed);
    let out = dispatch(&f, marker);
    let r = report(&out);
    assert_eq!(
        out.status.code(),
        Some(want_code),
        "{mode}: exit {:?} stdout {} stderr {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        r.get("classification").and_then(Value::as_str),
        Some(want_class),
        "{mode}: {r}"
    );
}

#[test]
fn dispatch_confirmed_when_guest_ok_and_three_faces_green() {
    case("ok", false, "CLICK node=7", 0, "confirmed");
}

#[test]
fn dispatch_red_when_guest_rejects_node_absent() {
    case("reject:node-absent", false, "CLICK node=7", 8, "guest-node-absent");
}

#[test]
fn dispatch_red_when_guest_rejects_not_activate() {
    case("reject:not-activate", false, "CLICK node=7", 8, "guest-not-activate");
}

#[test]
fn dispatch_red_when_guest_rejects_disabled() {
    case("reject:disabled", false, "CLICK node=7", 8, "guest-disabled");
}

#[test]
fn dispatch_red_when_guest_verdict_unknown() {
    case("unknown", false, "CLICK node=7", 8, "guest-unknown-verdict");
}

#[test]
fn dispatch_red_sent_only_when_no_new_receipt() {
    case("silent", false, "CLICK node=7", 8, "sent-only");
}

#[test]
fn dispatch_red_replay_when_receipt_preexists() {
    // 派发前串口已回执行、注入后无新行：旧证据重放（silent = 不追新行）。
    case("silent", true, "CLICK node=7", 8, "replay");
}

#[test]
fn dispatch_red_missing_frame_when_post_screenshot_fails() {
    case("no-frame", false, "CLICK node=7", 8, "missing-frame");
}

#[test]
fn dispatch_red_pixel_unchanged_when_frame_bytes_identical() {
    case("same-pixels", false, "CLICK node=7", 8, "pixel-unchanged");
}

#[test]
fn dispatch_red_when_marker_face_not_fresh() {
    // 客机 ok + 帧在 + 像素差，但宿主 marker 面无新行 → replay 红。
    case("no-marker", false, "CLICK node=7", 8, "replay");
}

#[test]
fn dispatch_red_when_guest_receipt_targets_another_node() {
    // 新鲜的 ok 不是充分条件：回执必须指向请求的节点。
    case("wrong-node", false, "CLICK node=7", 8, "guest-node-mismatch");
}

#[test]
fn dispatch_receipt_cannot_double_as_the_custom_marker_face() {
    // 即便显式传入旧默认值也仍需独立事件。
    case("no-marker", false, "SEMDISPATCH", 8, "replay");
}

#[test]
fn dispatch_red_when_receipt_has_trailing_fields() {
    case("trailing", false, "CLICK node=7", 8, "guest-unknown-verdict");
}

#[test]
fn dispatch_red_when_receipt_is_duplicated() {
    case("duplicate", false, "CLICK node=7", 8, "guest-duplicate-receipt");
    case("late-reject", false, "CLICK node=7", 8, "guest-duplicate-receipt");
}

#[test]
fn dispatch_events_refer_to_the_published_frames() {
    let f = fixture("ok", false);
    assert!(dispatch(&f, "CLICK node=7").status.success());
    let run = run_dir(&f.root);
    let events = fs::read_to_string(run.join("events.jsonl")).unwrap();
    let frames: Vec<Value> = events.lines().map(|line| serde_json::from_str(line).unwrap())
        .filter(|v: &Value| v["t"] == "screenshot").collect();
    assert_eq!(frames.len(), 2);
    for (frame, suffix) in frames.iter().zip(["pre", "post"]) {
        let path = Path::new(frame["path"].as_str().unwrap());
        assert_eq!(path, run.join(format!("semdispatch-{suffix}.png")));
        assert!(path.is_file());
        assert_eq!(frame["decoded_sha256"].as_str().unwrap().len(), 64);
    }
    assert_ne!(frames[0]["decoded_sha256"], frames[1]["decoded_sha256"]);
}

#[test]
fn dispatch_requires_a_new_valid_frame_of_the_requested_geometry() {
    for mode in ["no-write", "malformed-png", "wrong-geometry"] {
        case(mode, false, "CLICK node=7", 8, "missing-frame");
    }
}

#[test]
fn dispatch_boundary_excludes_pre_capture_and_inflight_lines() {
    case("pre-event", false, "CLICK node=7", 8, "replay");
    case("cut-line", false, "CLICK node=7", 8, "sent-only");
    case("leading-zero", false, "CLICK node=7", 8, "guest-unknown-verdict");
}

#[test]
fn dispatch_without_independent_marker_fails_before_injection() {
    let f = fixture("ok", false);
    let out = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&f.root).env("BERRY_HOME", &f.root)
        .args(["semdispatch", "--run", "selected", "--node-id", "7"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(fs::read(run_dir(&f.root).join("serial.log")).unwrap(), b"boot ok\n");
}
