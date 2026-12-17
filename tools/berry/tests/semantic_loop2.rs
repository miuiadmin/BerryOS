//! `berry semloop` 的离线机检：真 CLI、隔离 run 树、假 control 服务器与
//! 合成 SEMTREE 日志/串口/像素。不启 QEMU、不碰真客机。
//!
//! 矩阵（轮 12 续片验收——「读树→选节点→执行→验证」闭环 + 拒面）：
//! - 绿腿：在线树解析（序号连续/几何屏内/node 唯一）→ 锚对拍一致 → tap →
//!   串口新行 → 前后像素差 → confirmed；
//! - 树解析红：end 缺席/条目缺行/n 与行数不符/end 后晚到行/坏 hex/重复
//!   node/出屏几何 → 拒发（未发 tap）；
//! - 锚对拍红：期望节点不在在线树/几何面漂移 → 拒发；
//! - 执行红（分型沿用轮 05）：sent-only / replay / missing-frame /
//!   pixel-unchanged；
//! - 动作面纯函数：四动作位判定 + 测试身份只放行 activate。

use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;
use std::thread;

const GOLD: &str = include_str!("fixtures/semantic-loop/golden.json");
const AUTHOR: &str = include_str!("fixtures/semantic-loop/author.json");

static SEQ: AtomicU32 = AtomicU32::new(0);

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

/// P0 记录 hex（52B 小端：node,parent,x,y,w,h u16 + role/actions/state/label_len u8 + label[32]）。
fn record_hex(node: u32, parent: u32, x: u16, y: u16, w: u16, h: u16, role: u8, actions: u8,
              state: u8, label: &str) -> String {
    let mut record = Vec::with_capacity(52);
    record.extend_from_slice(&node.to_le_bytes());
    record.extend_from_slice(&parent.to_le_bytes());
    record.extend_from_slice(&x.to_le_bytes());
    record.extend_from_slice(&y.to_le_bytes());
    record.extend_from_slice(&w.to_le_bytes());
    record.extend_from_slice(&h.to_le_bytes());
    record.push(role);
    record.push(actions);
    record.push(state);
    record.push(label.len() as u8);
    let mut lbl = [0u8; 32];
    lbl[..label.len()].copy_from_slice(label.as_bytes());
    record.extend_from_slice(&lbl);
    record.iter().map(|b| format!("{b:02x}")).collect()
}

/// 合成在线树日志（固定两节点：node 9 表盘 + node 2 开始按钮——与离线锚同源）。
fn tree_log(entries: &[(u32, u32, u16, u16, u16, u16, u8, u8, u8, &str)], frame: u64) -> String {
    let mut text = String::new();
    for (i, e) in entries.iter().enumerate() {
        text.push_str(&format!("launcher: SEMTREE {i} {}\n", record_hex(e.0, e.1, e.2, e.3, e.4, e.5, e.6, e.7, e.8, e.9)));
    }
    text.push_str(&format!("launcher: SEMTREE end n={} p={frame}\n", entries.len()));
    text
}

/// 假 control 服务器（semantic_forensics.rs 同款）：按 mode 决定三面证据。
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
                        let payload: &[u8] = if shots == 1 {
                            b"PNG-PRE-semloop"
                        } else if mode == "pixel-unchanged" {
                            b"PNG-PRE-semloop"
                        } else {
                            b"PNG-POST-semloop-new-window"
                        };
                        fs::write(out, payload).unwrap();
                        json!({"v":1,"id":1,"ok":true,
                               "result":{"path": out, "width": 128, "height": 96, "source": "vnc"}})
                    }
                }
                "tap" => {
                    tapped = true;
                    if mode == "confirmed" || mode == "missing-frame" || mode == "pixel-unchanged" {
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

/// 标准两节点树（与离线 author.json 同源几何——锚对拍五面一致）。
const TREE: [(u32, u32, u16, u16, u16, u16, u8, u8, u8, &str); 2] = [
    (9, 0, 4, 6, 64, 20, 2, 0, 1, "表盘"),
    (2, 9, 12, 40, 48, 20, 1, 2, 1, "开始"),
];

fn fixture(mode: &'static str) -> Fixture {
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("sl{}-{}", std::process::id(), n));
    fs::create_dir_all(run_dir(&root)).unwrap();
    let (tx, rx) = mpsc::channel();
    let f = Fixture { root: root.clone(), _tx: tx };
    fs::write(
        run_dir(&root).join("meta.json"),
        r#"{"profile":"phone","display_mode":"128x96@60"}"#,
    )
    .unwrap();
    let serial = run_dir(&root).join("serial.log");
    fs::write(&serial, "boot ok\n").unwrap();
    fs::write(root.join("gold.json"), GOLD).unwrap();
    fs::write(root.join("author.json"), AUTHOR).unwrap();
    serve(run_dir(&root).join("control.sock"), serial, mode, rx);
    let out = Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&root)
        .env("BERRY_HOME", &root)
        .args(["semantic-fixture", "--json", "--input", "author.json", "--output", "ui.p0"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    f
}

fn semlog(f: &Fixture, mode: &'static str, tree: Option<&str>) -> Output {
    let path = f.root.join("online.log");
    let text = match tree {
        Some(t) => t.to_string(),
        None => tree_log(&TREE, 8),
    };
    fs::write(&path, text).unwrap();
    let _ = mode;
    Command::new(env!("CARGO_BIN_EXE_berry"))
        .current_dir(&f.root)
        .env("BERRY_HOME", &f.root)
        .args([
            "semloop", "--json", "--run", "selected", "--tree-from", "online.log",
            "--input", "ui.p0", "--expect", "gold.json", "--node-id", "2",
            "--marker", "CLICK node=2", "--timeout-ms", "400", "--settle-ms", "0",
        ])
        .output()
        .unwrap()
}

fn report(out: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines().rev() {
        if line.contains("\"semloop\"") && line.starts_with('{') {
            if let Ok(v) = serde_json::from_str::<Value>(line) {
                return v;
            }
        }
    }
    Value::Null
}

fn case(mode: &'static str, tree: Option<&str>, want_code: i32, want_class: &str) {
    let f = fixture(mode);
    let out = semlog(&f, mode, tree);
    let r = report(&out);
    assert_eq!(
        out.status.code(),
        Some(want_code),
        "{}: exit {:?} stdout {} stderr {}",
        want_class,
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    if want_class != "parse-red" && want_class != "anchor-red" {
        assert_eq!(
            r.get("classification").and_then(Value::as_str),
            Some(want_class),
            "{want_class}: {r}"
        );
    }
}

#[test]
fn semloop_confirmed_when_tree_anchor_and_three_faces_align() {
    case("confirmed", None, 0, "confirmed");
}

#[test]
fn semloop_sent_only_when_no_fresh_marker() {
    case("sent-only", None, 8, "sent-only");
}

#[test]
fn semloop_replay_when_marker_preexists() {
    // 串口预置标记（点击前已写）+ 服务器不再追加 → 重放分型。
    let f = fixture("replay");
    fs::write(run_dir(&f.root).join("serial.log"), "boot ok\nCLICK node=2 window-open\n").unwrap();
    let out = semlog(&f, "replay", None);
    assert_eq!(out.status.code(), Some(8));
    assert_eq!(report(&out).get("classification").and_then(Value::as_str), Some("replay"));
}

#[test]
fn semloop_missing_frame_when_post_screenshot_fails() {
    case("missing-frame", None, 8, "missing-frame");
}

#[test]
fn semloop_pixel_unchanged_when_frame_bytes_identical() {
    case("pixel-unchanged", None, 8, "pixel-unchanged");
}

// —— 树解析红（拒发：未发 tap——control 服务器只见截图不见 tap）——

#[test]
fn semloop_rejects_missing_end_boundary() {
    let tree = tree_log(&TREE, 8);
    let bad = tree.replace("launcher: SEMTREE end n=2 p=8\n", "");
    case("confirmed", Some(&bad), 7, "parse-red");
}

#[test]
fn semloop_rejects_missing_entry_line() {
    let tree = tree_log(&TREE, 8);
    let bad = tree.replace("launcher: SEMTREE 0 ", "launcher: SEMTREE 9 ")
        .replace("launcher: SEMTREE 1 ", "launcher: SEMTREE 0 ");
    case("confirmed", Some(&bad), 7, "parse-red");
}

#[test]
fn semloop_rejects_n_mismatch() {
    let tree = tree_log(&TREE, 8).replace("n=2", "n=3");
    case("confirmed", Some(&tree), 7, "parse-red");
}

#[test]
fn semloop_rejects_late_line_after_end() {
    let tree = format!("{}launcher: SEMTREE 5 {}\n", tree_log(&TREE, 8), record_hex(5, 0, 1, 1, 8, 8, 1, 2, 1, "晚"));
    case("confirmed", Some(&tree), 7, "parse-red");
}

#[test]
fn semloop_rejects_bad_hex() {
    // 条目 1 的载荷首字符换成非 hex 字符（构造坏行，不动条目 0 的好行）。
    let good = tree_log(&TREE, 8);
    let start = good.find("launcher: SEMTREE 1 ").unwrap() + "launcher: SEMTREE 1 ".len();
    let mut bad = good.clone();
    bad.replace_range(start..start + 1, "z");
    case("confirmed", Some(&bad), 7, "parse-red");
}

#[test]
fn semloop_rejects_duplicate_node() {
    let entries = [
        (9, 0, 4, 6, 64, 20, 2, 0, 1, "表盘"),
        (2, 9, 12, 40, 48, 20, 1, 2, 1, "开始"),
        (2, 0, 20, 60, 8, 8, 1, 2, 1, "重复"),
    ];
    case("confirmed", Some(&tree_log(&entries, 8)), 7, "parse-red");
}

#[test]
fn semloop_rejects_out_of_screen_geometry() {
    let entries = [
        (9, 0, 4, 6, 64, 20, 2, 0, 1, "表盘"),
        (2, 9, 12, 40, 200, 20, 1, 2, 1, "出屏"),
    ];
    case("confirmed", Some(&tree_log(&entries, 8)), 7, "parse-red");
}

// —— 锚对拍红（在线树为准：漂移即拒发）——

#[test]
fn semloop_rejects_node_absent_from_online_tree() {
    let entries = [(9, 0, 4, 6, 64, 20, 2, 0, 1, "表盘")];
    case("confirmed", Some(&tree_log(&entries, 8)), 7, "anchor-red");
}

#[test]
fn semloop_rejects_geometry_drift_between_online_and_anchor() {
    let entries = [
        (9, 0, 4, 6, 64, 20, 2, 0, 1, "表盘"),
        (2, 9, 12, 44, 48, 20, 1, 2, 1, "漂移"),  // y 40→44
    ];
    case("confirmed", Some(&tree_log(&entries, 8)), 7, "anchor-red");
}

// —— 动作面纯函数（四动作位 + 测试身份授权）——

#[test]
fn action_bits_map_to_names() {
    use berry::semantic_loop2::{available_actions, authorize_action};
    use berry_ui::sem::{A11Y_ACTION_ACTIVATE, A11Y_ACTION_ADJUST, A11Y_ACTION_FOCUS, A11Y_ACTION_TEXT_EDIT};
    let region = |actions: u8| berry_ui::sem::A11yRegion {
        node_id: 2, parent_id: 0, x: 0, y: 0, w: 8, h: 8, role: 1, actions, state: 1,
        label_len: 0, label: [0; 32],
    };
    assert_eq!(available_actions(&region(A11Y_ACTION_FOCUS)), ["focus"]);
    assert_eq!(available_actions(&region(A11Y_ACTION_ACTIVATE)), ["activate"]);
    assert_eq!(available_actions(&region(A11Y_ACTION_ADJUST)), ["adjust"]);
    assert_eq!(available_actions(&region(A11Y_ACTION_TEXT_EDIT)), ["text-edit"]);
    assert_eq!(available_actions(&region(A11Y_ACTION_FOCUS | A11Y_ACTION_ADJUST)), ["focus", "adjust"]);
    assert!(available_actions(&region(0)).is_empty());
    // 测试身份：activate 放行、其余拒绝（AI工程面 :145-149）。
    assert!(authorize_action(&region(A11Y_ACTION_ACTIVATE), "activate", true).is_ok());
    for (bits, name) in [
        (A11Y_ACTION_FOCUS, "focus"),
        (A11Y_ACTION_ADJUST, "adjust"),
        (A11Y_ACTION_TEXT_EDIT, "text-edit"),
    ] {
        assert!(authorize_action(&region(bits), name, true).is_err(), "{name} must be denied");
    }
    // 位不在 → 拒（无论身份）。
    assert!(authorize_action(&region(0), "activate", true).is_err());
}
