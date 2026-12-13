//! Real CLI, isolated run tree and loopback RFB only. No QEMU or guest receipts.
#[path = "support/rfb.rs"]
mod rfb;

use serde_json::{json, Value};
use std::fs;
use std::io::{ErrorKind, Read};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

const ARGS: [&str; 8] = [
    "--run",
    "selected",
    "--input",
    "ui.p0",
    "--expect",
    "gold.json",
    "--node-id",
    "2",
];
const GOLD: &str = include_str!("fixtures/semantic-loop/golden.json");

struct Fixture(PathBuf);

impl Fixture {
    fn new(tag: &str) -> Self {
        let root =
            std::env::temp_dir().join(format!("berry-semantic-tap-{}-{tag}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let f = Self(root);
        fs::create_dir_all(f.run()).unwrap();
        fs::write(
            f.run().join("meta.json"),
            r#"{"profile":"phone","display_mode":"128x96@60"}"#,
        )
        .unwrap();
        fs::write(f.0.join("gold.json"), GOLD).unwrap();
        f.compile(include_str!("fixtures/semantic-loop/author.json"));
        f
    }

    fn run(&self) -> PathBuf {
        self.0.join("run/selected")
    }

    fn cli(&self, verb: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_berry"));
        cmd.current_dir(&self.0)
            .env("BERRY_HOME", &self.0)
            .args([verb, "--json"]);
        cmd
    }

    fn compile(&self, src: &str) {
        fs::write(self.0.join("author.json"), src).unwrap();
        let out = self
            .cli("semantic-fixture")
            .args(["--input", "author.json", "--output", "ui.p0"])
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }

    // Give negative cases matching expectations, so they reach the selection checks.
    fn replace(&self, rows: Value) {
        fs::remove_file(self.0.join("ui.p0")).unwrap();
        self.compile(&json!({"schema":"berry.semantic-fixture.v1", "regions": rows}).to_string());
        let mut gold: Value = serde_json::from_str(GOLD).unwrap();
        gold["regions"] = rows;
        fs::write(self.0.join("gold.json"), gold.to_string()).unwrap();
    }

    fn tap(&self) -> Command {
        let mut cmd = self.cli("semantic-tap");
        cmd.args(ARGS);
        cmd
    }

    fn watch(&self) -> TcpListener {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        fs::write(
            self.run().join("vnc.port"),
            listener.local_addr().unwrap().port().to_string(),
        )
        .unwrap();
        listener
    }

    fn capture(&self, cmd: &mut Command, w: u16, h: u16, code: i32) -> (Value, Vec<u8>) {
        let (tx, rx) = mpsc::channel();
        let timeout = Duration::from_secs(5);
        let port = rfb::spawn_rfb(move |mut s| {
            s.set_read_timeout(Some(timeout)).unwrap();
            rfb::rfb_none(&mut s, w, h);
            let mut bytes = Vec::new();
            s.take(64).read_to_end(&mut bytes).unwrap();
            tx.send(bytes).unwrap();
        });
        fs::write(self.run().join("vnc.port"), port.to_string()).unwrap();
        let value = report(cmd, code);
        let bytes = rx.recv_timeout(timeout).unwrap();
        assert_eq!(&bytes[..8], &[2, 0, 0, 1, 0, 0, 0, 0]); // SetEncodings: RAW only
        (value, bytes[8..].to_vec())
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn report(cmd: &mut Command, code: i32) -> Value {
    let out = cmd.output().unwrap();
    assert_eq!(out.status.code(), Some(code), "{cmd:?}: {out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(std::str::from_utf8(&out.stdout).unwrap().lines().count(), 1);
    let value: Value = serde_json::from_slice(&out.stdout).unwrap();
    if code != 0 {
        assert_eq!(value["t"], "error");
        assert_eq!(value["code"], code);
        assert!(value.get("status").is_none() && value.get("x").is_none());
    }
    value
}

#[test]
fn explicit_arguments_even_for_dry_run_and_no_active_run_fallback() {
    let f = Fixture::new("args");
    let listener = f.watch();
    for i in (0..ARGS.len()).step_by(2) {
        let mut args = ARGS.to_vec();
        args.drain(i..i + 2);
        for extra in [&[][..], &["--dry-run"][..]] {
            let out = f
                .cli("semantic-tap")
                .args(&args)
                .args(extra)
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(2));
            assert!(String::from_utf8_lossy(&out.stderr).contains(ARGS[i]));
        }
    }
    for (index, bad) in [(1, ""), (7, "0"), (7, "4294967296")] {
        let mut args = ARGS;
        args[index] = bad;
        assert_eq!(
            f.cli("semantic-tap")
                .args(args)
                .output()
                .unwrap()
                .status
                .code(),
            Some(2)
        );
    }
    let mut args = ARGS;
    args[1] = "missing-run";
    report(f.cli("semantic-tap").args(args), 3);
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn independent_golden_plans_offline_then_sends_exactly_one_tap() {
    let f = Fixture::new("send");
    let listener = f.watch();
    let planned = report(f.tap().arg("--dry-run"), 0);
    assert_eq!(
        planned,
        json!({
            "v":1, "t":"semantic_tap", "schema":"berry.semantic-tap.v1", "source":"offline-file",
            "status":"planned", "run":f.run(), "node_id":2, "x":36, "y":50, "screen":[128,96],
            "guest_confirmed":false, "frame_confirmed":false,
        })
    );
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    let other = f.0.join("run/other");
    fs::create_dir(&other).unwrap();
    for name in ["meta.json", "vnc.port"] {
        fs::copy(f.run().join(name), other.join(name)).unwrap();
    }
    // The newer run retains the watched port. Only the selected run gets the peer.
    let (sent, events) = f.capture(&mut f.tap(), 128, 96, 0);
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
    let mut expected = planned;
    expected["status"] = "sent".into();
    assert_eq!(sent, expected);
    assert_eq!(events, [5, 1, 0, 36, 0, 50, 5, 0, 0, 36, 0, 50]);
}

#[test]
fn ordinary_input_tap_keeps_its_coordinate_policy() {
    let f = Fixture::new("input");
    let mut cmd = f.cli("input");
    cmd.args(["--run", "selected", "tap", "128", "200"]);
    let (value, events) = f.capture(&mut cmd, 128, 96, 0);
    assert_eq!(value["t"], "input");
    assert_eq!(events, [5, 1, 0, 127, 0, 95, 5, 0, 0, 127, 0, 95]);
}

#[test]
fn bounded_endpoint_and_handshake_failures_do_not_report_a_tap() {
    let f = Fixture::new("endpoint");
    let path = f.run().join("vnc.port");
    for bad in ["0", "65536", "127.0.0.1:5900", &" ".repeat(65)] {
        fs::write(&path, bad).unwrap();
        let error = report(&mut f.tap(), 7);
        assert!(error["message"].as_str().unwrap().contains("VNC port"));
    }
    let port = rfb::spawn_rfb(|mut s| {
        rfb::rfb_exchange_version(&mut s);
        rfb::server_write(&mut s, &[0, 0, 0, 16, 1]); // refusal, 4097 bytes
    });
    fs::write(path, port.to_string()).unwrap();
    let error = report(&mut f.tap(), 7);
    assert!(error["message"].as_str().unwrap().contains("reason length"));
}

#[test]
fn profile_render_edge_and_live_geometry_mismatch_never_clamps() {
    let f = Fixture::new("edge");
    fs::write(f.run().join("meta.json"), r#"{"profile":"phone"}"#).unwrap();
    f.replace(
        json!([{"node_id":2,"parent_id":0,"x":479,"y":999,"w":1,"h":1,
        "role":4,"actions":3,"state":9,"label":"toggle"}]),
    );
    assert_eq!(
        report(f.tap().arg("--dry-run"), 0)["screen"],
        json!([480, 1000])
    );
    let (_, events) = f.capture(&mut f.tap(), 480, 1000, 0);
    assert_eq!(events, [5, 1, 1, 223, 3, 231, 5, 0, 1, 223, 3, 231]);
    for (w, h) in [(479, 1000), (480, 999), (800, 1200)] {
        let (error, events) = f.capture(&mut f.tap(), w, h, 7);
        assert!(error["message"].as_str().unwrap().contains("RFB size"));
        assert!(events.is_empty(), "unexpected pointer bytes: {events:?}");
    }
}

#[test]
fn matched_but_ineligible_or_ambiguous_snapshot_never_connects() {
    let f = Fixture::new("bad-node");
    let listener = f.watch();
    let gold: Value = serde_json::from_str(GOLD).unwrap();
    let target = &gold["regions"][1];
    for (field, value, reason) in [
        ("node_id", 8, "not found"),
        ("actions", 0, "not activatable"),
        ("actions", 1, "not activatable"),
        ("state", 0, "not activatable"),
        ("state", 5, "not activatable"),
        ("x", 65535, "overflow"),
        ("y", 65535, "overflow"),
        ("x", 81, "outside"),
        ("y", 77, "outside"),
    ] {
        let mut row = target.clone();
        row[field] = value.into();
        f.replace(json!([row]));
        let err = report(&mut f.tap(), 7);
        assert!(err["message"].as_str().unwrap().contains(reason), "{err}");
    }
    let other = &gold["regions"][0];
    for duplicate in [json!([target, target]), json!([target, other, other])] {
        f.replace(duplicate);
        let err = report(&mut f.tap(), 7);
        assert!(err["message"].as_str().unwrap().contains("duplicate"));
    }
    f.replace(json!([]));
    report(f.tap().arg("--dry-run"), 7);
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn complete_snapshot_and_expectation_must_pass_before_connection() {
    let f = Fixture::new("bounds");
    let listener = f.watch();
    let path = f.0.join("ui.p0");
    let wire = fs::read(&path).unwrap();
    for bad in [
        [&wire[..], &[0]].concat(),     // valid target, then a partial record
        [&wire[..], &[0; 52]].concat(), // invalid last record
        wire[..52].to_vec(),            // whole record lost
        vec![0; 64 * 1024 + 1],
    ] {
        fs::write(&path, bad).unwrap();
        report(&mut f.tap(), 7);
    }
    fs::write(&path, wire).unwrap();
    let gold = f.0.join("gold.json");
    for bad in [
        GOLD.replace("表盘", "unrelated drift"),
        "{}".into(),
        "{".into(),
        " ".repeat(1024 * 1024 + 1),
    ] {
        fs::write(&gold, bad).unwrap();
        report(&mut f.tap(), 7);
    }
    fs::remove_file(&gold).unwrap();
    report(&mut f.tap(), 6);
    fs::write(gold, GOLD).unwrap();
    for meta in [
        r#"{}"#,
        r#"{"display_mode":"0x0"}"#,
        r#"{"display_mode":"65536x1"}"#,
        r#"{"display_mode":"bad","profile":"phone"}"#,
    ] {
        fs::write(f.run().join("meta.json"), meta).unwrap();
        report(&mut f.tap(), 7);
    }
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}
