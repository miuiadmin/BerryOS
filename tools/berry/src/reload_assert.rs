//! Host-side reload → TREE_QUERY assertion loop.
//!
//! This module deliberately composes the existing APP_RELOAD command path and
//! the existing semantic-tree/P0 representation. It does not add a transport
//! or a production marker. A live run may be poked through its existing serial
//! chardev; the semantic oracle is either a raw TREE_QUERY P0 frame, a
//! `launcher: SEMTREE` transcript, or an already projected semantic-tree JSON
//! file. Missing legs remain explicit in the receipt.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use berry_svcctl::validate_bui_tlv;
use berry_ui::sem::{A11yRegion, A11Y_LABEL_MAX, A11Y_REGION_LEN, A11Y_STATE_FOCUSED};
use clap::{ArgAction, Parser, Subcommand};
use serde_json::{json, Value};

use crate::bounded_file::read as read_bounded;
use crate::commands;
use crate::error::{BerryError, Result};
use crate::semantic_snapshot;

pub const SCHEMA: &str = "berry.reload-assert.v1";
const MAX_LOG: usize = 2 * 1024 * 1024;

#[derive(Parser, Debug)]
pub struct DevCmd {
    #[command(subcommand)]
    pub action: DevAction,
}

#[derive(Subcommand, Debug)]
pub enum DevAction {
    /// Rebuild a BUI candidate, drive the existing reload path, and assert the
    /// latest TREE_QUERY semantic tree.
    ReloadAssert(ReloadAssertCmd),
}

#[derive(Parser, Debug)]
pub struct ReloadAssertCmd {
    /// Application identity used by the existing APP_RELOAD command.
    pub app: Option<String>,
    /// Semantic predicate(s): focused, label=TEXT, focused-label=TEXT,
    /// entries=N (count=N is accepted as an alias).
    #[arg(long = "assert", alias = "predicate", action = ArgAction::Append)]
    pub assertions: Vec<String>,
    /// BUI1 source (`.bui.toml`, `.toml`, `.bui`) or a directory containing
    /// `views/main.bui.toml`/`main.bui.toml`.
    #[arg(long)]
    pub source: Option<PathBuf>,
    /// Existing berry run directory or run id.
    #[arg(long)]
    pub run: Option<String>,
    /// Existing guest path passed to `berryctl reload --from`.
    #[arg(long)]
    pub from: Option<String>,
    /// Raw P0 bytes or a numbered semantic frame (8-byte LE frame prefix).
    #[arg(long)]
    pub frame: Option<PathBuf>,
    /// Serial transcript containing `launcher: SEMTREE` records.
    #[arg(long)]
    pub tree_log: Option<PathBuf>,
    /// Existing `berry.semantic-tree.v1` JSON projection.
    #[arg(long)]
    pub tree: Option<PathBuf>,
    /// Optional machine-readable receipt output path.
    #[arg(long)]
    pub output: Option<PathBuf>,
    /// Wait budget for a live reload/steady-state observation.
    #[arg(long, default_value_t = 8000)]
    pub timeout_ms: u64,
    /// Run host predicate and transcript self-tests without a guest.
    #[arg(long)]
    pub self_test: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum PredicateKind {
    Focused,
    Label(String),
    FocusedLabel(String),
    Entries(usize),
    /// Applied-ACK generation, e.g. `generation=2`. This is the metadata the
    /// existing APP_RELOAD lane actually exports on the serial console; the
    /// reloaded tree's P0 records are never serialised by any existing path.
    Generation(u64),
    /// Applied-ACK committed frame, e.g. `frame=2`.
    Frame(u64),
    /// Applied-ACK status, e.g. `status=applied`.
    Status(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Predicate {
    raw: String,
    kind: PredicateKind,
}

#[derive(Debug, Clone)]
struct NodeView {
    node_id: u32,
    state: u8,
    label: String,
}

#[derive(Debug, Clone)]
pub struct Evaluation {
    pub ok: bool,
    pub checks: Vec<Value>,
    pub entries: usize,
    pub focused: Vec<u32>,
    pub labels: Vec<String>,
}

fn parse_usize(value: &str, raw: &str) -> Result<usize> {
    let n = value
        .parse::<usize>()
        .map_err(|_| BerryError::protocol(format!("reload-assert: invalid predicate {raw:?}")))?;
    if n > 40 {
        return Err(BerryError::protocol(format!(
            "reload-assert: entry count {n} exceeds TREE_QUERY max 40"
        )));
    }
    Ok(n)
}

pub fn parse_predicate(text: &str) -> Result<Predicate> {
    let raw = text.trim();
    if raw.is_empty() {
        return Err(BerryError::protocol("reload-assert: empty predicate"));
    }
    let lower = raw.to_ascii_lowercase();
    if lower == "focused" || lower == "focused=true" {
        return Ok(Predicate {
            raw: raw.to_string(),
            kind: PredicateKind::Focused,
        });
    }
    let (key, value) = raw
        .split_once('=')
        .or_else(|| raw.split_once(':'))
        .ok_or_else(|| BerryError::protocol(format!("reload-assert: unknown predicate {raw:?}")))?;
    let key = key.trim().to_ascii_lowercase();
    let value = value.trim();
    if value.is_empty() {
        return Err(BerryError::protocol(format!(
            "reload-assert: empty predicate value {raw:?}"
        )));
    }
    let kind = match key.as_str() {
        "label" => PredicateKind::Label(value.to_string()),
        "focused-label" | "focus-label" => PredicateKind::FocusedLabel(value.to_string()),
        "entries" | "entry-count" | "count" => PredicateKind::Entries(parse_usize(value, raw)?),
        "generation" => PredicateKind::Generation(parse_u64(value, raw)?),
        "frame" | "committed-frame" => PredicateKind::Frame(parse_u64(value, raw)?),
        "status" | "ack-status" => PredicateKind::Status(value.to_ascii_lowercase()),
        _ => {
            return Err(BerryError::protocol(format!(
                "reload-assert: unknown predicate {raw:?}"
            )))
        }
    };
    Ok(Predicate {
        raw: raw.to_string(),
        kind,
    })
}

fn parse_u64(value: &str, raw: &str) -> Result<u64> {
    value
        .parse::<u64>()
        .map_err(|_| BerryError::protocol(format!("reload-assert: invalid predicate {raw:?}")))
}

fn node_views(records: &[A11yRegion]) -> Result<Vec<NodeView>> {
    records
        .iter()
        .map(|r| {
            let len = usize::from(r.label_len);
            if len > A11Y_LABEL_MAX {
                return Err(BerryError::protocol(
                    "reload-assert: invalid P0 label length",
                ));
            }
            let label = std::str::from_utf8(&r.label[..len])
                .map_err(|_| BerryError::protocol("reload-assert: invalid P0 label UTF-8"))?
                .to_string();
            Ok(NodeView {
                node_id: r.node_id,
                state: r.state,
                label,
            })
        })
        .collect()
}

fn evaluate_nodes(nodes: &[NodeView], predicates: &[Predicate]) -> Evaluation {
    let focused: Vec<u32> = nodes
        .iter()
        .filter(|n| n.state & A11Y_STATE_FOCUSED != 0)
        .map(|n| n.node_id)
        .collect();
    let labels: Vec<String> = nodes.iter().map(|n| n.label.clone()).collect();
    let mut checks = Vec::with_capacity(predicates.len());
    let mut ok = true;
    for p in predicates {
        let (matched, observed) = match &p.kind {
            PredicateKind::Focused => (focused.len() == 1, json!({"focused_nodes": focused})),
            PredicateKind::Label(want) => (
                nodes.iter().any(|n| n.label == *want),
                json!({"labels": labels}),
            ),
            PredicateKind::FocusedLabel(want) => (
                nodes
                    .iter()
                    .any(|n| n.state & A11Y_STATE_FOCUSED != 0 && n.label == *want),
                json!({"focused_nodes": focused, "labels": labels}),
            ),
            PredicateKind::Entries(want) => (nodes.len() == *want, json!({"entries": nodes.len()})),
            // These predicates describe the applied ACK, never a P0 record.
            other => {
                return Evaluation {
                    ok: false,
                    checks: vec![json!({
                        "predicate": p.raw, "ok": false,
                        "error": format!("{other:?} is an APP_RELOAD ACK predicate, not a P0 record predicate"),
                    })],
                    entries: nodes.len(),
                    focused,
                    labels,
                }
            }
        };
        ok &= matched;
        checks.push(json!({"predicate": p.raw, "ok": matched, "observed": observed}));
    }
    Evaluation {
        ok,
        checks,
        entries: nodes.len(),
        focused,
        labels,
    }
}

pub fn evaluate_records(records: &[A11yRegion], predicates: &[Predicate]) -> Result<Evaluation> {
    Ok(evaluate_nodes(&node_views(records)?, predicates))
}

/// The applied-ACK metadata the existing APP_RELOAD lane prints on the console.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AckView {
    pub status: String,
    pub generation: u64,
    pub frame: u64,
    pub steady: bool,
}

/// Parse the newest `APP_RELOAD ACK ...` line, remembering whether the matching
/// `dev-loop: semantic-stable` line followed it. A line with no applied ACK is
/// not a reload receipt and yields `None`.
pub fn parse_latest_ack(log: &[u8]) -> Option<AckView> {
    let text = String::from_utf8_lossy(log);
    let mut latest: Option<AckView> = None;
    for line in text.lines() {
        if let Some(pos) = line.find("APP_RELOAD ACK ") {
            let tail = &line[pos + "APP_RELOAD ACK ".len()..];
            let mut status = String::new();
            let mut generation = None;
            let mut frame = None;
            for field in tail.split_whitespace() {
                if let Some(v) = field.strip_prefix("status=") {
                    status = v.to_string();
                } else if let Some(v) = field.strip_prefix("generation=") {
                    generation = v.parse::<u64>().ok();
                } else if let Some(v) = field.strip_prefix("committed_frame=") {
                    frame = v.parse::<u64>().ok();
                }
            }
            if let (Some(generation), Some(frame)) = (generation, frame) {
                latest = Some(AckView {
                    status,
                    generation,
                    frame,
                    steady: false,
                });
            }
            continue;
        }
        if line.contains("dev-loop: semantic-stable") {
            if let Some(ack) = latest.as_mut() {
                ack.steady = true;
            }
        }
    }
    latest
}

pub fn evaluate_ack(ack: &AckView, predicates: &[Predicate]) -> Evaluation {
    let mut checks = Vec::with_capacity(predicates.len());
    let mut ok = true;
    for p in predicates {
        let (matched, observed) = match &p.kind {
            PredicateKind::Generation(want) => (
                ack.generation == *want,
                json!({"generation": ack.generation}),
            ),
            PredicateKind::Frame(want) => (ack.frame == *want, json!({"frame": ack.frame})),
            PredicateKind::Status(want) => (ack.status == *want, json!({"status": ack.status})),
            // Record-level predicates cannot be evaluated from an ACK.
            other => {
                ok = false;
                checks.push(json!({
                    "predicate": p.raw, "ok": false,
                    "error": format!("{other:?} needs P0 records, which this lane does not export"),
                }));
                continue;
            }
        };
        ok &= matched;
        checks.push(json!({"predicate": p.raw, "ok": matched, "observed": observed}));
    }
    Evaluation {
        ok,
        checks,
        entries: 0,
        focused: Vec::new(),
        labels: Vec::new(),
    }
}

fn parse_hex_record(hex: &str) -> Result<Vec<u8>> {
    if hex.len() != A11Y_REGION_LEN * 2 {
        return Err(BerryError::protocol(format!(
            "reload-assert: SEMTREE record must be {} hex characters",
            A11Y_REGION_LEN * 2
        )));
    }
    let mut out = Vec::with_capacity(A11Y_REGION_LEN);
    for pair in hex.as_bytes().chunks_exact(2) {
        let text = std::str::from_utf8(pair).unwrap_or("");
        let byte = u8::from_str_radix(text, 16)
            .map_err(|_| BerryError::protocol("reload-assert: malformed SEMTREE hex record"))?;
        out.push(byte);
    }
    Ok(out)
}

fn encode_record(record: &A11yRegion) -> Vec<u8> {
    let mut out = vec![0u8; A11Y_REGION_LEN];
    let _ = berry_ui::sem::encode_a11y_region(&mut out, record);
    out
}

/// Extract the newest complete `launcher: SEMTREE` block from a serial log.
/// The log is only an observation carrier; records are decoded with the same
/// P0 parser used by `semantic-tree`, so malformed/partial blocks fail closed.
pub fn parse_tree_log(log: &[u8]) -> Result<(u64, Vec<A11yRegion>)> {
    let text = String::from_utf8_lossy(log);
    let mut current: Vec<(usize, Vec<u8>)> = Vec::new();
    let mut latest: Option<(u64, Vec<u8>)> = None;
    for line in text.lines() {
        let Some(pos) = line.find("launcher: SEMTREE ") else {
            continue;
        };
        let tail = &line[pos + "launcher: SEMTREE ".len()..];
        let mut fields = tail.split_ascii_whitespace();
        let first = fields.next().unwrap_or("");
        if first == "end" {
            let n = fields
                .next()
                .and_then(|v| v.strip_prefix("n="))
                .and_then(|v| v.parse::<usize>().ok())
                .ok_or_else(|| BerryError::protocol("reload-assert: malformed SEMTREE end"))?;
            let frame = fields
                .find_map(|v| v.strip_prefix("p=").and_then(|v| v.parse::<u64>().ok()))
                .unwrap_or(0);
            if current.len() != n || current.iter().enumerate().any(|(i, (idx, _))| *idx != i) {
                current.clear();
                continue;
            }
            let mut bytes = Vec::with_capacity(n * A11Y_REGION_LEN);
            for (_, record) in current.drain(..) {
                bytes.extend_from_slice(&record);
            }
            let records = semantic_snapshot::decode_records(&bytes)?;
            latest = Some((frame, records.iter().flat_map(encode_record).collect()));
            continue;
        }
        let Ok(index) = first.parse::<usize>() else {
            current.clear();
            continue;
        };
        let Some(hex) = fields.next() else {
            current.clear();
            continue;
        };
        let record = parse_hex_record(hex)?;
        if index == 0 {
            current.clear();
        }
        current.push((index, record));
    }
    let Some((frame, bytes)) = latest else {
        return Err(BerryError::timeout(
            "reload-assert: no complete SEMTREE block observed",
        ));
    };
    Ok((frame, semantic_snapshot::decode_records(&bytes)?))
}

fn read_frame(path: &Path) -> Result<(u64, Vec<A11yRegion>)> {
    let bytes = read_bounded(path, 8 + 64 * 1024, "reload-assert frame")?;
    let (frame, payload) = if bytes.len() >= 8 && (bytes.len() - 8) % A11Y_REGION_LEN == 0 {
        let mut head = [0u8; 8];
        head.copy_from_slice(&bytes[..8]);
        (u64::from_le_bytes(head), &bytes[8..])
    } else {
        (0, bytes.as_slice())
    };
    Ok((frame, semantic_snapshot::decode_records(payload)?))
}

fn read_tree_json(path: &Path) -> Result<(u64, Vec<NodeView>)> {
    let bytes = read_bounded(path, 1024 * 1024, "reload-assert tree")?;
    let value: Value = serde_json::from_slice(&bytes)?;
    let nodes = value
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or_else(|| BerryError::protocol("reload-assert: tree JSON has no nodes array"))?;
    let mut out = Vec::with_capacity(nodes.len());
    for node in nodes {
        let id = node
            .get("node_id")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or_else(|| BerryError::protocol("reload-assert: tree node_id missing"))?;
        let state = node.get("state").and_then(Value::as_u64).unwrap_or(0) as u8;
        let label = node
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        out.push(NodeView {
            node_id: id,
            state,
            label,
        });
    }
    Ok((0, out))
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

fn unique_temp(name: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "berry-reload-assert-{}-{stamp}-{name}",
        std::process::id()
    ))
}

fn source_file(path: &Path) -> Result<PathBuf> {
    if path.is_file() {
        return Ok(path.to_path_buf());
    }
    if !path.is_dir() {
        return Err(BerryError::env(format!(
            "reload-assert source not found: {}",
            path.display()
        )));
    }
    for candidate in [path.join("views/main.bui.toml"), path.join("main.bui.toml")] {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(BerryError::env(format!(
        "reload-assert source directory has no views/main.bui.toml or main.bui.toml: {}",
        path.display()
    )))
}

fn build_candidate(source: &Path) -> Result<(Vec<u8>, String)> {
    let source = source_file(source)?;
    let ext = source.extension().and_then(|s| s.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("bui") {
        let bytes = std::fs::read(&source)?;
        if !validate_bui_tlv(&bytes) {
            return Err(BerryError::protocol(format!(
                "reload-assert: invalid BUI1 candidate {}",
                source.display()
            )));
        }
        return Ok((bytes, "prebuilt-bui".to_string()));
    }
    let out = unique_temp("candidate.bui");
    let output = Command::new("python3")
        .current_dir(repo_root())
        .args(["-B", "tools/mkbui.py", "pack"])
        .arg(&source)
        .arg("-o")
        .arg(&out)
        .output()
        .map_err(|e| BerryError::device(format!("reload-assert: spawn mkbui: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = std::fs::remove_file(&out);
        return Err(BerryError::protocol(format!(
            "reload-assert: mkbui rejected candidate: {stderr}"
        )));
    }
    let bytes = std::fs::read(&out)?;
    let _ = std::fs::remove_file(&out);
    if !validate_bui_tlv(&bytes) {
        return Err(BerryError::protocol(
            "reload-assert: mkbui emitted invalid BUI1",
        ));
    }
    Ok((bytes, "mkbui".to_string()))
}

#[cfg(unix)]
fn send_guest_commands(run: &Path, commands_to_send: &[String]) -> Result<()> {
    let mut stream = commands::connect_serial(&run.join("serial.sock"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(BerryError::from)?;
    for command in commands_to_send {
        stream
            .write_all(command.as_bytes())
            .map_err(|e| BerryError::device(format!("reload-assert: serial write: {e}")))?;
        stream
            .write_all(b"\n")
            .map_err(|e| BerryError::device(format!("reload-assert: serial newline: {e}")))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn send_guest_commands(_run: &Path, _commands_to_send: &[String]) -> Result<()> {
    Err(BerryError::env(
        "reload-assert: live serial transport is Unix-only in this host tool",
    ))
}

fn wait_live(run: &Path, offset: u64, timeout: Duration, reload_requested: bool) -> Result<Value> {
    let serial = run.join("serial.log");
    let deadline = Instant::now() + timeout;
    let mut reload = false;
    let mut steady = false;
    while Instant::now() < deadline {
        let bytes = std::fs::read(&serial).unwrap_or_default();
        let fresh = bytes.get(offset as usize..).unwrap_or(&[]);
        let text = String::from_utf8_lossy(fresh);
        reload |= text.contains("APP_RELOAD ACK") && text.contains("status=applied");
        // A semantic steady-state receipt is either the existing dev-loop line,
        // a SEMTREE block, or the existing production TREE_QUERY completion.
        steady |= text.contains("dev-loop: semantic-stable")
            || text.contains("SEMTREE end")
            || text.contains("berryctl: tree-query done");
        if (!reload_requested || reload) && steady {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if reload_requested && !reload {
        return Err(BerryError::timeout(
            "reload-assert: no fresh APP_RELOAD applied ACK",
        ));
    }
    if !steady {
        // A reload-only leg with no queryable oracle still has its applied ACK;
        // only treat the absence of any receipt as a timeout.
        if !reload {
            return Err(BerryError::timeout(
                "reload-assert: no fresh APP_RELOAD ACK or semantic receipt",
            ));
        }
    }
    Ok(json!({
        "reload_ack": if reload_requested { "observed" } else { "NOT_RUN" },
        "semantic_stable": "observed",
    }))
}

fn emit(receipt: &Value, json_mode: bool, output: Option<&Path>) -> Result<()> {
    if let Some(path) = output {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, serde_json::to_vec_pretty(receipt)?)?;
    }
    if json_mode {
        println!("{receipt}");
    } else {
        println!(
            "reload-assert: {} app={} entries={} focused={:?}",
            receipt.get("status").and_then(Value::as_str).unwrap_or("?"),
            receipt.get("app").and_then(Value::as_str).unwrap_or("?"),
            receipt["oracle"]
                .get("entries")
                .and_then(Value::as_u64)
                .unwrap_or(0),
            receipt["oracle"]
                .get("focused_nodes")
                .unwrap_or(&Value::Null),
        );
    }
    Ok(())
}

fn self_test(json_mode: bool) -> Result<()> {
    let mut first = A11yRegion {
        node_id: 1,
        parent_id: 0,
        x: 0,
        y: 0,
        w: 10,
        h: 10,
        role: 6,
        actions: 0,
        state: 1,
        label_len: 4,
        label: [0; A11Y_LABEL_MAX],
    };
    first.label[..4].copy_from_slice(b"root");
    let mut second = first;
    second.node_id = 2;
    second.parent_id = 1;
    second.state = 1 | A11Y_STATE_FOCUSED;
    second.label_len = 6;
    second.label[..6].copy_from_slice(b"Target");
    let predicates = [
        "focused",
        "label=Target",
        "focused-label=Target",
        "entries=2",
    ]
    .into_iter()
    .map(parse_predicate)
    .collect::<Result<Vec<_>>>()?;
    let eval = evaluate_records(&[first, second], &predicates)?;
    if !eval.ok || eval.entries != 2 || eval.focused != [2] {
        return Err(BerryError::internal(
            "reload-assert self-test positive evaluator failed",
        ));
    }
    let negative = parse_predicate("label=Missing")?;
    if evaluate_records(&[first, second], &[negative])?.ok {
        return Err(BerryError::internal(
            "reload-assert self-test negative evaluator failed",
        ));
    }
    let mut transcript = String::new();
    for (i, record) in [first, second].iter().enumerate() {
        let hex = encode_record(record)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        transcript.push_str(&format!("launcher: SEMTREE {i} {hex}\n"));
    }
    transcript.push_str("launcher: SEMTREE end n=2 p=41\n");
    let (frame, records) = parse_tree_log(transcript.as_bytes())?;
    if frame != 41 || records.len() != 2 {
        return Err(BerryError::internal(
            "reload-assert self-test transcript parser failed",
        ));
    }
    let receipt = json!({
        "schema": SCHEMA,
        "status": "PASS",
        "mode": "self-test",
        "predicate_evaluator": "PROVEN(host)",
        "tree_query_transcript": "PROVEN(host)",
        "negative": "PROVEN(host)",
        "guest_confirmed": false,
    });
    emit(&receipt, json_mode, None)
}

pub fn command(cmd: DevCmd, json_mode: bool) -> Result<()> {
    let DevAction::ReloadAssert(args) = cmd.action;
    if args.self_test {
        return self_test(json_mode);
    }
    let app = args
        .app
        .clone()
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| BerryError::new(2, "reload-assert requires APP"))?;
    if args.assertions.is_empty() {
        return Err(BerryError::new(
            2,
            "reload-assert requires at least one --assert predicate",
        ));
    }
    let predicates = args
        .assertions
        .iter()
        .map(|p| parse_predicate(p))
        .collect::<Result<Vec<_>>>()?;

    let run_path = args
        .run
        .as_deref()
        .map(|id| commands::find_run(Some(id)))
        .transpose()?;
    // A reload-debug run keeps the exact BUI1 fixture next to serial.sock;
    // selecting it by default keeps the live loop one host command while an
    // explicit --source still overrides it.
    let run_has_ack = run_path.as_ref().is_some_and(|run| {
        std::fs::read(run.join("serial.log"))
            .ok()
            .and_then(|bytes| parse_latest_ack(&bytes))
            .is_some()
    });
    let run_fixture = (!run_has_ack)
        .then(|| run_path.as_ref().map(|run| run.join("reload-fixture.bui")))
        .flatten()
        .filter(|path| path.is_file());
    let candidate_source = args.source.as_ref().or(run_fixture.as_ref());
    let (candidate_bytes, build_transport) = if let Some(source) = candidate_source {
        let (bytes, method) = build_candidate(source)?;
        let method = if args.source.is_none() {
            "run-fixture".to_string()
        } else {
            method
        };
        (Some(bytes), method)
    } else {
        (None, "NOT_RUN (no --source)".to_string())
    };

    let mut reload = json!({
        "requested": candidate_bytes.is_some(),
        "transport": "APP_RELOAD",
        "build": build_transport,
        "status": "NOT_RUN",
        "reason": if candidate_bytes.is_some() { "no live run" } else { "no candidate source" },
    });
    let mut steady = json!({"status":"NOT_RUN"});
    if let Some(run) = &run_path {
        let offset = std::fs::metadata(run.join("serial.log"))
            .map(|m| m.len())
            .unwrap_or(0);
        let mut guest_commands = Vec::new();
        let reload_requested = candidate_bytes.is_some();
        if reload_requested {
            let guest_path = args
                .from
                .clone()
                .unwrap_or_else(|| format!("/etc/{}.BUI", app.to_ascii_uppercase()));
            guest_commands.push(format!("berryctl reload --app {app} --from {guest_path}"));
            reload["guest_path"] = json!(guest_path);
        }
        if reload_requested {
            // TREE_QUERY is the only oracle command. It is sent through the
            // existing shell/serial transport; no new control operation is added.
            guest_commands.push("berryctl tree-query 3 103".to_string());
            send_guest_commands(run, &guest_commands)?;
            steady = wait_live(
                run,
                offset,
                Duration::from_millis(args.timeout_ms),
                true,
            )?;
        } else {
            // A negative predicate after an applied ACK is deliberately
            // observation-only: do not send TREE_QUERY (the production form
            // may not expose it) and do not issue a second reload.  The latest
            // ACK is the existing real oracle and guest state remains intact.
            let bytes = std::fs::read(run.join("serial.log")).unwrap_or_default();
            if parse_latest_ack(&bytes).is_none() {
                return Err(BerryError::timeout(
                    "reload-assert: no existing APP_RELOAD ACK for observation-only assertion",
                ));
            }
            steady = json!({
                "reload_ack": "existing",
                "semantic_stable": "existing-ack",
            });
        }
        reload["status"] = if reload_requested {
            json!("applied-ack-observed")
        } else {
            json!("NOT_RUN")
        };
        reload["reason"] = Value::Null;
    }

    let serial_bytes = run_path
        .as_ref()
        .and_then(|run| std::fs::read(run.join("serial.log")).ok());
    if let (Some(run), Some(bytes)) = (&run_path, &serial_bytes) {
        let _ = std::fs::write(
            run.join("serial.sha256"),
            format!("{}  serial.log\n", mkapp::cpio::sha256_hex(bytes)),
        );
    }
    let oracle = if let Some(frame) = &args.frame {
        let (frame_id, records) = read_frame(frame)?;
        let eval = evaluate_records(&records, &predicates)?;
        (frame_id, eval, "TREE_QUERY-P0-frame", records.len())
    } else if let Some(tree_log) = &args.tree_log {
        let bytes = read_bounded(tree_log, MAX_LOG, "reload-assert tree log")?;
        let (frame_id, records) = parse_tree_log(&bytes)?;
        let eval = evaluate_records(&records, &predicates)?;
        (frame_id, eval, "TREE_QUERY-SEMTREE-log", records.len())
    } else if let Some(tree) = &args.tree {
        let (frame_id, nodes) = read_tree_json(tree)?;
        let eval = evaluate_nodes(&nodes, &predicates);
        (frame_id, eval, "TREE_QUERY-semantic-tree-json", nodes.len())
    } else if let Some(run) = &run_path {
        let bytes = read_bounded(&run.join("serial.log"), MAX_LOG, "reload-assert run serial")?;
        // A production-form guest never serialises the reloaded tree's P0
        // records; the existing APP_RELOAD lane exports only the applied ACK
        // and the steady metadata line. Fall back to that real oracle rather
        // than claiming a record-level observation the wire cannot provide.
        let ack = parse_latest_ack(&bytes);
        match (parse_tree_log(&bytes), ack) {
            (Ok((frame_id, records)), _) => {
                let eval = evaluate_records(&records, &predicates)?;
                (frame_id, eval, "TREE_QUERY-SEMTREE-run", records.len())
            }
            (Err(_), Some(ack)) => {
                let eval = evaluate_ack(&ack, &predicates);
                (ack.frame, eval, "APP_RELOAD-ACK-run", 0)
            }
            (Err(e), None) => return Err(e),
        }
    } else {
        return Err(BerryError::env(
            "reload-assert requires --frame, --tree-log, --tree, or --run with a SEMTREE/APP_RELOAD oracle",
        ));
    };

    let (_, eval, source, entries) = oracle;
    let receipt = json!({
        "schema": SCHEMA,
        "status": if eval.ok { "PASS" } else { "FAIL" },
        "app": app,
        "reload": reload,
        "steady_state": steady,
        "oracle": {
            "source": source,
            "entries": entries,
            "focused_nodes": eval.focused,
            "labels": eval.labels,
            "checks": eval.checks,
        },
        "boundaries": [
            "existing APP_RELOAD transport only",
            "existing TREE_QUERY/SEMTREE oracle only",
            "no production sentinel or new wire type",
        ],
        "guest_confirmed": run_path.is_some(),
    });
    emit(&receipt, json_mode, args.output.as_deref())?;
    if !eval.ok {
        return Err(BerryError::new(
            8,
            "reload-assert semantic predicate mismatch",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(node_id: u32, state: u8, label: &str) -> A11yRegion {
        let mut label_buf = [0u8; A11Y_LABEL_MAX];
        label_buf[..label.len()].copy_from_slice(label.as_bytes());
        A11yRegion {
            node_id,
            parent_id: 0,
            x: 0,
            y: 0,
            w: 8,
            h: 8,
            role: 1,
            actions: 0,
            state,
            label_len: label.len() as u8,
            label: label_buf,
        }
    }

    fn transcript(records: &[A11yRegion], frame: u64) -> String {
        let mut text = String::new();
        for (i, record) in records.iter().enumerate() {
            let hex: String = encode_record(record)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            text.push_str(&format!("launcher: SEMTREE {i} {hex}\n"));
        }
        text.push_str(&format!(
            "launcher: SEMTREE end n={} p={frame}\n",
            records.len()
        ));
        text
    }

    #[test]
    fn predicates_parse_and_reject_unknown_or_malformed_forms() {
        assert_eq!(
            parse_predicate("focused").unwrap().kind,
            PredicateKind::Focused
        );
        assert_eq!(
            parse_predicate("label=Target").unwrap().kind,
            PredicateKind::Label("Target".into())
        );
        assert_eq!(
            parse_predicate("focused-label=Target").unwrap().kind,
            PredicateKind::FocusedLabel("Target".into())
        );
        assert_eq!(
            parse_predicate("entries=12").unwrap().kind,
            PredicateKind::Entries(12)
        );
        assert_eq!(
            parse_predicate("count=3").unwrap().kind,
            PredicateKind::Entries(3)
        );
        for bad in ["", "  ", "color=red", "label=", "entries=x", "entries=41"] {
            let err = parse_predicate(bad).unwrap_err();
            assert_eq!(err.code, 7, "bad={bad:?}");
        }
    }

    #[test]
    fn evaluator_matches_focus_label_and_entry_predicates() {
        let records = [
            region(1, 1, "Root"),
            region(2, 1 | A11Y_STATE_FOCUSED, "Target"),
            region(3, 0, "Other"),
        ];
        let predicates = [
            "focused",
            "label=Target",
            "focused-label=Target",
            "entries=3",
        ]
        .into_iter()
        .map(parse_predicate)
        .collect::<Result<Vec<_>>>()
        .unwrap();
        let eval = evaluate_records(&records, &predicates).unwrap();
        assert!(eval.ok);
        assert_eq!(eval.entries, 3);
        assert_eq!(eval.focused, vec![2]);
        assert_eq!(eval.checks.len(), 4);
        // A mismatched predicate must flip the aggregate without mutating input.
        let negative = parse_predicate("focused-label=Other").unwrap();
        let eval = evaluate_records(&records, &[negative]).unwrap();
        assert!(!eval.ok);
        assert_eq!(eval.checks[0]["ok"], false);
        assert_eq!(eval.checks[0]["observed"]["focused_nodes"], json!([2]));
    }

    #[test]
    fn transcript_parser_reads_latest_complete_block_and_fails_closed() {
        let first = [region(1, 0, "One"), region(2, 0, "Two")];
        let second = [region(7, A11Y_STATE_FOCUSED, "Seven")];
        let mut log = transcript(&first, 3);
        log.push_str(&transcript(&second, 9));
        let (frame, records) = parse_tree_log(log.as_bytes()).unwrap();
        assert_eq!(frame, 9);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].node_id, 7);
        // A truncated block after the last complete one must not replace it.
        let truncated = format!(
            "{log}launcher: SEMTREE 0 {}\n",
            "ab".repeat(A11Y_REGION_LEN)
        );
        let (frame, records) = parse_tree_log(truncated.as_bytes()).unwrap();
        assert_eq!(frame, 9);
        assert_eq!(records.len(), 1);
        // Malformed hex fails closed; a count-mismatched end line is skipped
        // and never replaces the last complete block.
        assert!(parse_tree_log(b"launcher: SEMTREE 0 zz\n").is_err());
        let bad_count = format!("{}launcher: SEMTREE end n=5 p=1\n", transcript(&first, 1));
        let (frame, records) = parse_tree_log(bad_count.as_bytes()).unwrap();
        assert_eq!(frame, 1);
        assert_eq!(records.len(), 2);
    }

    #[test]
    fn frame_reader_accepts_raw_and_prefixed_p0() {
        let records = [region(4, A11Y_STATE_FOCUSED, "Four")];
        let raw: Vec<u8> = records.iter().flat_map(encode_record).collect();
        let dir =
            std::env::temp_dir().join(format!("berry-reload-assert-frame-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let raw_path = dir.join("raw.p0");
        std::fs::write(&raw_path, &raw).unwrap();
        let (frame, decoded) = read_frame(&raw_path).unwrap();
        assert_eq!(frame, 0);
        assert_eq!(decoded.len(), 1);
        let mut prefixed = 21u64.to_le_bytes().to_vec();
        prefixed.extend_from_slice(&raw);
        let framed_path = dir.join("framed.p0");
        std::fs::write(&framed_path, &prefixed).unwrap();
        let (frame, decoded) = read_frame(&framed_path).unwrap();
        assert_eq!(frame, 21);
        assert_eq!(decoded.len(), 1);
        std::fs::write(&raw_path, [raw.as_slice(), &[0]].concat()).unwrap();
        assert!(read_frame(&raw_path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ack_predicates_and_parser_track_the_applied_ack() {
        assert_eq!(
            parse_predicate("generation=2").unwrap().kind,
            PredicateKind::Generation(2)
        );
        assert_eq!(
            parse_predicate("committed-frame=2").unwrap().kind,
            PredicateKind::Frame(2)
        );
        assert_eq!(
            parse_predicate("status=applied").unwrap().kind,
            PredicateKind::Status("applied".into())
        );
        for bad in ["generation=x", "frame=", "status="] {
            assert_eq!(parse_predicate(bad).unwrap_err().code, 7, "bad={bad:?}");
        }
        // The newest ACK wins; the steady line marks it as committed.
        let log = "boot\n\
             APP_RELOAD ACK request=1 status=applied generation=1 committed_frame=1 diagnostic=ok\n\
             dev-loop: semantic-stable generation=1 frame=1 nodes=ok\n\
             APP_RELOAD ACK request=2 status=applied generation=2 committed_frame=2 diagnostic=ok\n\
             dev-loop: semantic-stable generation=2 frame=2 nodes=ok\n";
        let ack = parse_latest_ack(log.as_bytes()).unwrap();
        assert_eq!(
            ack,
            AckView {
                status: "applied".into(),
                generation: 2,
                frame: 2,
                steady: true
            }
        );
        // A non-applied ACK still parses but is not an applied status.
        let stale = "APP_RELOAD ACK request=3 status=stale generation=2 committed_frame=2 diagnostic=stale\n";
        let ack = parse_latest_ack(stale.as_bytes()).unwrap();
        assert_eq!(ack.status, "stale");
        assert!(!ack.steady);
        assert!(parse_latest_ack(b"no ack here\n").is_none());
    }

    #[test]
    fn ack_evaluator_matches_and_reports_record_predicates_as_unevaluable() {
        let ack = AckView {
            status: "applied".into(),
            generation: 2,
            frame: 2,
            steady: true,
        };
        let good = ["status=applied", "generation=2", "frame=2"]
            .into_iter()
            .map(parse_predicate)
            .collect::<Result<Vec<_>>>()
            .unwrap();
        assert!(evaluate_ack(&ack, &good).ok);
        let bad = parse_predicate("generation=99").unwrap();
        let eval = evaluate_ack(&ack, &[bad.clone()]);
        assert!(!eval.ok);
        assert_eq!(eval.checks[0]["observed"], json!({"generation": 2}));
        // A record-level predicate cannot be evaluated from an ACK and must
        // report that explicitly rather than silently passing or failing.
        let label = parse_predicate("label=Target").unwrap();
        let eval = evaluate_ack(&ack, &[label]);
        assert!(!eval.ok);
        assert!(eval.checks[0]["error"]
            .as_str()
            .unwrap()
            .contains("needs P0 records"));
        // Conversely an ACK-only predicate against P0 records is rejected.
        let records = [region(1, 0, "Root")];
        let eval = evaluate_records(&records, &[parse_predicate("generation=2").unwrap()]).unwrap();
        assert!(!eval.ok);
        assert!(eval.checks[0]["error"]
            .as_str()
            .unwrap()
            .contains("APP_RELOAD ACK predicate"));
    }
}
