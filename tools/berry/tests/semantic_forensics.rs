//! `berry tap-forensics` 的离线机检：真 CLI、隔离 run 树、假 control 服务器
//! （Unix NDJSON）与合成串口/像素。不启 QEMU、不碰真客机。
//!
//! 反例矩阵（总纲轮 05 验收）：
//! - 三面齐绿 → exit 0、verdict=confirmed；
//! - 仅发送成功（tap 后串口无新行）→ exit 8、classification=sent-only；
//! - 重放（标记在点击前已存在且无新行）→ exit 8、classification=replay
//!   （与 sent-only 分型可辨）；
//! - 缺帧（点击后 control 取不到帧）→ exit 8、classification=missing-frame；
//! - 像素无变化（帧在但字节同前）→ exit 8、classification=pixel-unchanged。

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

const GOLD: &str = include_str!("fixtures/semantic-loop/golden.json");
const AUTHOR: &str = include_str!("fixtures/semantic-loop/author.json");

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

/// 假 control 服务器：按 `mode` 回放三面证据的合成材料。
fn serve(socket: PathBuf, serial: PathBuf, mode: &'static str, tx: mpsc::Receiver<()>) {
    let listener = UnixListener::bind(&socket).unwrap();
    let mut shots = 0usize;
    let mut tapped = false;
    thread::spawn(move || {
        for conn in listener.incoming() {
            if tx.try_recv().is_ok() {
                return;
            }
            let Ok(mut stream) = conn else { continue };
            let Some(Ok(line)) = BufReader::new(&mut stream).lines().next() else { continue };
            let Ok(req) = serde_json::from_str::<Value>(&line) else { continue };
            let op = req.get("op").and_then(Value::as_str).unwrap_or("");
            let args = req.get("args").cloned().unwrap_or(Value::Null);
            let reply = match op {
                "screenshot" => {
                    shots += 1;
                    if mode == "missing-frame" && tapped {
                        json!({"v":1,"id":1,"ok":false,"code":"E_DEVICE",
                               "message":"control screenshot: no VNC frame"})
                    } else {
                        let out = args.get("out").and_then(Value::as_str).unwrap_or("s.png");
                        // 像素面：前/后两帧字节差异由模式决定；点击前后的第
                        // 一/第二张截图分别写不同/相同载荷。
                        let payload: &[u8] = if shots == 1 {
                            b"PNG-PRE-forensics"
                        } else if mode == "pixel-unchanged" {
                            b"PNG-PRE-forensics"
                        } else {
                            b"PNG-POST-forensics-with-new-window"
                        };
                        fs::write(out, payload).unwrap();
                        json!({"v":1,"id":1,"ok":true,
                               "result":{"path": out, "width": 128, "height": 96, "source": "vnc"}})
                    }
                }
                "tap" => {
                    tapped = true;
                    if mode == "confirmed" || mode == "missing-frame" || mode == "pixel-unchanged" {
                        // 客机状态面：点击消费后串口出现新标记行。
                        let mut f = fs::OpenOptions::new().append(true).create(true).open(&serial).unwrap();
                        writeln!(f, "CLICK node=2 window-open").unwrap();
                    }
                    json!({"v":1,"id":1,"ok":true,"result":{"x":12,"y":50}})
                }
                "status" => json!({"v":1,"id":1,"ok":true,"result":{"state":"running"}}),
                _ => json!({"v":1,"id":1,"ok":false,"code":"E_PROTOCOL","message":"unknown op"}),
            };
            let _ = writeln!(stream, "{reply}");
            let _ = stream.flush();
        }
    });
}

fn fixture(tag: &str, mode: &'static str, seed_marker: bool) -> Fixture {
    // Unix 域套接字路径受 SUN_LEN（104B）帽：根目录用短名（序号区分用例）。
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("bf{}-{}", std::process::id(), n));
    let _ = tag;
    fs::create_dir_all(run_dir(&root)).unwrap();
    let (tx, rx) = mpsc::channel();
    let f = Fixture { root: root.clone(), _tx: tx };
    fs::write(
        run_dir(&root).join("meta.json"),
        r#"{"profile":"phone","display_mode":"128x96@60"}"#,
    )
    .unwrap();
    let serial = run_dir(&root).join("serial.log");
    if seed_marker {
        // 重放腿：点击之前串口就已有该标记（旧证据）。
        fs::write(&serial, "CLICK node=2 window-open\n").unwrap();
    } else {
        fs::write(&serial, "boot ok\n").unwrap();
    }
    serve(run_dir(&root).join("control.sock"), serial, mode, rx);
    fs::write(root.join("gold.json"), GOLD).unwrap();
    fs::write(root.join("author.json"), AUTHOR).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&root)
        .env("BERRY_HOME", &root)
        .args(["semantic-fixture", "--json", "--input", "author.json", "--output", "ui.p0"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    f
}

fn forensics(f: &Fixture) -> Output {
    Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&f.root)
        .env("BERRY_HOME", &f.root)
        .args([
            "tap-forensics",
            "--json",
            "--run",
            "selected",
            "--input",
            "ui.p0",
            "--expect",
            "gold.json",
            "--node-id",
            "2",
            "--marker",
            "CLICK node=2",
            "--timeout-ms",
            "400",
            "--settle-ms",
            "0",
        ])
        .output()
        .unwrap()
}

fn report(out: &Output) -> Value {
    // 红腿上 CLI 先打回执（含 classification）再打错误行——取回执那条。
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines().rev() {
        if line.contains("\"tap_forensics\"") && line.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                return v;
            }
        }
    }
    Value::Null
}

fn case(tag: &str, mode: &'static str, seed_marker: bool, want_code: i32, want_class: &str) {
    let f = fixture(tag, mode, seed_marker);
    let out = forensics(&f);
    let r = report(&out);
    assert_eq!(
        out.status.code(),
        Some(want_code),
        "{tag}: exit {:?} stdout {} stderr {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        r.get("classification").and_then(Value::as_str),
        Some(want_class),
        "{tag}: {r}"
    );
}

/// play 的 marker 事件断言（轮 05 另一半：固定等待换事件断言）。
/// 三腿：等到了 → 步进成功；重放（偏移前已有、无新行）→ 红。
#[test]
fn play_marker_expect_waits_for_new_serial_line() {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("bf{}-{}", std::process::id(), n));
    fs::create_dir_all(run_dir(&root)).unwrap();
    let serial = run_dir(&root).join("serial.log");
    fs::write(&serial, "boot ok\nCLICK stale\n").unwrap();
    fs::write(
        root.join("play.json"),
        r#"{"steps":[{"op":"expect","args":{"marker":"CLICK fresh","timeout_ms":10000}}]}"#,
    )
    .unwrap();
    // 断言步进入后 2.5s 才追加新行——既证明等的是「新行」（历史行不含
    // 该标记），又稳压 CLI 进程启动与脚本装载的竞速窗。
    let s2 = serial.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(2500));
        let mut f = fs::OpenOptions::new().append(true).create(true).open(&s2).unwrap();
        writeln!(f, "CLICK fresh window=open").unwrap();
    });
    let out = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&root)
        .env("BERRY_HOME", &root)
        .args(["play", "--json", "--run", "selected", "play.json"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "play fresh-marker: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    // 重放腿：同脚本重跑——标记已在上一轮写过（偏移前），且无人再追加。
    let out2 = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&root)
        .env("BERRY_HOME", &root)
        .args(["play", "--json", "--run", "selected", "play.json"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out2.stderr);
    let out2s = String::from_utf8_lossy(&out2.stdout);
    assert!(!out2.status.success(), "replay must be red: {out2s}{err}");
    assert!(
        (out2s.to_string() + &err).contains("replay"),
        "replay must be classified: {out2s}{err}"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn forensics_confirmed_when_all_three_faces_present() {
    case("confirmed", "confirmed", false, 0, "confirmed");
}

#[test]
fn forensics_sent_only_when_no_fresh_marker() {
    // 点击写出发送成功，但串口无新行：仅发送成功判红。
    case("sent-only", "sent-only", false, 8, "sent-only");
}

#[test]
fn forensics_replay_when_marker_preexists_and_no_new_line() {
    // 标记在点击前已写进串口、点击后无新行：重放分型（区别于 sent-only）。
    case("replay", "sent-only", true, 8, "replay");
}

#[test]
fn forensics_missing_frame_when_post_screenshot_fails() {
    case("missing-frame", "missing-frame", false, 8, "missing-frame");
}

#[test]
fn forensics_pixel_unchanged_when_frame_bytes_identical() {
    case("pixel-unchanged", "pixel-unchanged", false, 8, "pixel-unchanged");
}
