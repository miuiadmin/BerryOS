//! Host-side reload → TREE_QUERY assertion loop.
//!
//! This module deliberately composes the existing APP_RELOAD command path and
//! the existing semantic-tree/P0 representation. It does not add a transport
//! or a production marker. A live run may be poked through its existing serial
//! chardev; the semantic oracle is either a raw TREE_QUERY P0 frame, a
//! `launcher: SEMTREE` transcript, or an already projected semantic-tree JSON
//! file, never a substitute for a live transaction. With --source the guest
//! must also attest the exact active BUI bytes between ACK and steady state.

mod ack;
pub use ack::{parse_latest_ack, AckView};

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use berry_guiproto::app_reload::APP_RELOAD_PAYLOAD_MAX;
use berry_svcctl::validate_bui_tlv;
use berry_ui::sem::{A11yRegion, A11Y_LABEL_MAX, A11Y_REGION_LEN, A11Y_STATE_FOCUSED};
use clap::{ArgAction, Parser, Subcommand};
use serde_json::{json, Value};

use crate::bounded_file::read as read_bounded;
use crate::commands;
#[cfg(test)]
use crate::dev_loop::APP_RELOAD_FIXTURE_NAME;
use crate::dev_loop::{
    reload_fixture_member, reload_slot, APP_ID, APP_RELOAD_BINDING_SCHEMA,
    APP_RELOAD_GUEST_PATH, APP_RELOAD_INITRD_NAME, APP_RELOAD_TRANSPORT,
};
use crate::error::{BerryError, Result};
use crate::semantic_snapshot;

pub const SCHEMA: &str = "berry.reload-assert.v1";
const MAX_LOG: usize = 2 * 1024 * 1024;
const MAX_BINDING: usize = 64 * 1024 * 1024;

#[derive(Parser, Debug)]
pub struct DevCmd {
    #[command(subcommand)]
    pub action: DevAction,
}

#[derive(Subcommand, Debug)]
pub enum DevAction {
    /// Assert an APPDEMO reload receipt or explicit offline P0 evidence.
    ReloadAssert(ReloadAssertCmd),
}

#[derive(Parser, Debug)]
pub struct ReloadAssertCmd {
    /// Application identity used by the existing APP_RELOAD command.
    pub app: Option<String>,
    /// Run: status=applied, generation=N, frame=N. Offline: focused,
    /// label=TEXT, focused-label=TEXT, entries=N (alias count=N).
    #[arg(long = "assert", alias = "predicate", action = ArgAction::Append)]
    pub assertions: Vec<String>,
    /// BUI1 source (`.bui.toml`, `.toml`, `.bui`) or a directory containing
    /// `views/main.bui.toml`/`main.bui.toml`. With `--run`, the compiled bytes
    /// must equal that run's packed reload fixture; this flag never uploads a
    /// host-only source into the guest.
    #[arg(long)]
    pub source: Option<PathBuf>,
    /// Existing berry run directory or run id. Without `--source` this is a
    /// read-only APPDEMO ACK observation; with `--source` it requires a proven
    /// fixture/guest_path binding before sending `berryctl reload`.
    #[arg(long, conflicts_with_all = ["frame", "tree_log", "tree"])]
    pub run: Option<String>,
    /// Select a packed slot: /etc/APPDEMO.BUI (default) or /etc/APPNEXT.BUI.
    #[arg(long, requires_all = ["run", "source"])]
    pub from: Option<String>,
    /// Raw P0 bytes or a numbered semantic frame (8-byte LE frame prefix).
    #[arg(long, conflicts_with_all = ["tree_log", "tree"])]
    pub frame: Option<PathBuf>,
    /// Serial transcript containing `launcher: SEMTREE` records.
    #[arg(long, conflicts_with = "tree")]
    pub tree_log: Option<PathBuf>,
    /// Existing `berry.semantic-tree.v1` JSON projection.
    #[arg(long)]
    pub tree: Option<PathBuf>,
    /// Optional machine-readable receipt output path.
    #[arg(long)]
    pub output: Option<PathBuf>,
    /// Wait budget for a live reload/steady-state observation. Live writes require a nonzero budget.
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

pub fn evaluate_ack(ack: &AckView, predicates: &[Predicate]) -> Evaluation {
    let mut checks = Vec::with_capacity(predicates.len());
    let mut ok = ack.confirmed();
    if !ok {
        checks.push(json!({"ok": false, "error": "missing applied ACK / semantic-stable pair"}));
    }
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

pub(crate) fn build_candidate(source: &Path) -> Result<(Vec<u8>, String)> {
    // Resolve relative paths before invoking mkbui with the repository cwd.
    let source = std::path::absolute(source_file(source)?)?;
    let ext = source.extension().and_then(|s| s.to_str()).unwrap_or("");
    if ext.eq_ignore_ascii_case("bui") {
        let bytes = read_bounded(&source, APP_RELOAD_PAYLOAD_MAX, "prebuilt BUI1")?;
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
    let result = read_bounded(&out, APP_RELOAD_PAYLOAD_MAX, "compiled BUI1");
    let _ = std::fs::remove_file(&out);
    let bytes = result?;
    if !validate_bui_tlv(&bytes) {
        return Err(BerryError::protocol(
            "reload-assert: mkbui emitted invalid BUI1",
        ));
    }
    Ok((bytes, "mkbui".to_string()))
}

#[cfg(unix)]
fn send_guest_reload(run: &Path, command: &str) -> Result<()> {
    let mut stream = commands::connect_serial(&run.join("serial.sock"))?;
    stream
        .set_write_timeout(Some(Duration::from_secs(5)))
        .map_err(BerryError::from)?;
    writeln!(stream, "{command}")
        .map_err(|e| BerryError::device(format!("reload-assert: serial write: {e}")))
}

#[cfg(not(unix))]
fn send_guest_reload(_run: &Path, _command: &str) -> Result<()> {
    Err(BerryError::env(
        "reload-assert: live serial transport is Unix-only in this host tool",
    ))
}

fn run_history(run: &Path, app: &str) -> Result<(Vec<u8>, Option<AckView>)> {
    // The current bsh adapters accept exactly this identity. The ACK itself
    // has no app field, so it cannot be reassigned to an arbitrary CLI app.
    if app.as_bytes() != APP_ID {
        return Err(BerryError::protocol(
            "reload-assert: run app identity mismatch",
        ));
    }
    let bytes = read_bounded(&run.join("serial.log"), MAX_LOG, "reload-assert run serial")?;
    let ack = ack::scan(&bytes, ack::Window::History).map_err(BerryError::protocol)?;
    if ack
        .as_ref()
        .is_some_and(|a| a.status == "applied" && !a.steady)
    {
        return Err(BerryError::protocol(
            "reload-assert: incomplete previous ACK",
        ));
    }
    Ok((bytes, ack))
}

fn source_binding_error(reason: impl std::fmt::Display) -> BerryError {
    BerryError::protocol(format!(
        "reload-assert: source binding NOT_PROVEN: {reason}"
    ))
}

fn binding_field<'a>(binding: &'a Value, key: &str) -> Result<&'a str> {
    binding
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| source_binding_error(format!("missing binding field {key:?}")))
}

/// Reconcile the bytes compiled from `--source` with the exact fixture packed
/// into the run's rootfs and the path consumed by the ARM64 bsh adapter.
///
/// A host source file is never copied to the guest by this command.  Equality
/// with the packed fixture is therefore a prerequisite for sending any
/// `berryctl reload` line; otherwise an ACK would only prove some other bytes
/// were accepted by the guest.
fn prove_source_binding(
    run: &Path,
    app: &str,
    guest_path: &str,
    candidate: &[u8],
) -> Result<Value> {
    if app.as_bytes() != APP_ID {
        return Err(source_binding_error("app identity mismatch"));
    }
    let slot = reload_slot(guest_path)
        .ok_or_else(|| source_binding_error(format!("unknown guest path {guest_path:?}")))?;
    let meta_path = run.join("run-desktop.json");
    let meta_bytes = read_bounded(&meta_path, 1024 * 1024, "reload-assert run metadata")
        .map_err(|e| source_binding_error(format!("run metadata unavailable: {e}")))?;
    let meta: Value = serde_json::from_slice(&meta_bytes)
        .map_err(|e| source_binding_error(format!("invalid run metadata: {e}")))?;
    if meta.get("reload_debug").and_then(Value::as_bool) != Some(true) {
        return Err(source_binding_error(
            "run is not an explicit reload-debug fixture",
        ));
    }
    let binding = meta
        .get(slot.binding)
        .ok_or_else(|| source_binding_error(format!("run has no {}", slot.binding)))?;
    if binding_field(binding, "schema")? != APP_RELOAD_BINDING_SCHEMA {
        return Err(source_binding_error("unsupported reload binding schema"));
    }
    if binding_field(binding, "app")? != app {
        return Err(source_binding_error("run fixture app identity mismatch"));
    }
    if binding_field(binding, "guest_path")? != guest_path {
        return Err(source_binding_error("guest_path differs from run binding"));
    }
    if binding_field(binding, "fixture_path")? != slot.fixture
        || binding_field(binding, "initrd_path")? != APP_RELOAD_INITRD_NAME
    {
        return Err(source_binding_error(
            "run binding points outside the known reload fixture",
        ));
    }
    if binding_field(binding, "transport")? != APP_RELOAD_TRANSPORT
        || binding_field(binding, "adapter")? != "arm64-bsh-rootfs-cpio"
    {
        return Err(source_binding_error(
            "run binding does not identify the ARM64 bsh rootfs adapter",
        ));
    }
    if binding.get("packed").and_then(Value::as_bool) != Some(true) {
        return Err(source_binding_error("run binding lacks packed fixture proof"));
    }

    let fixture_path = run.join(slot.fixture);
    let fixture = read_bounded(&fixture_path, APP_RELOAD_PAYLOAD_MAX, "reload-assert packed fixture")
        .map_err(|e| source_binding_error(format!("fixture unavailable: {e}")))?;
    let fixture_sha256 = mkapp::cpio::sha256_hex(&fixture);
    if binding_field(binding, "fixture_sha256")? != fixture_sha256 {
        return Err(source_binding_error("fixture bytes differ from recorded digest"));
    }
    if fixture != candidate {
        return Err(source_binding_error(
            "compiled --source bytes differ from the packed fixture",
        ));
    }

    let initrd_path = run.join(APP_RELOAD_INITRD_NAME);
    let initrd = read_bounded(&initrd_path, MAX_BINDING, "reload-assert packed initrd")
        .map_err(|e| source_binding_error(format!("packed initrd unavailable: {e}")))?;
    let packed = reload_fixture_member(&initrd, guest_path).ok_or_else(|| {
        source_binding_error(format!("packed initrd has no {guest_path:?} member"))
    })?;
    if packed != fixture.as_slice() {
        return Err(source_binding_error(
            "guest rootfs member differs from run fixture bytes",
        ));
    }
    let packed_sha256 = mkapp::cpio::sha256_hex(packed);
    if binding_field(binding, "packed_sha256")? != packed_sha256 {
        return Err(source_binding_error("guest rootfs member digest mismatch"));
    }
    Ok(json!({
        "status": "PROVEN",
        "schema": APP_RELOAD_BINDING_SCHEMA,
        "app": app,
        "guest_path": guest_path,
        "transport": APP_RELOAD_TRANSPORT,
        "fixture_path": slot.fixture,
        "fixture_sha256": fixture_sha256,
        "packed_sha256": packed_sha256,
        "adapter": "arm64-bsh-rootfs-cpio",
    }))
}

/// Only the freshly appended, already sequence-checked ACK window may prove
/// consumption. An older successful transaction with the same frame does not.
fn prove_active(fresh: &[u8], ack: &AckView, candidate: &[u8]) -> Result<Value> {
    if !ack.confirmed() || !validate_bui_tlv(candidate) {
        return Err(source_binding_error("invalid active receipt or BUI1"));
    }
    let nodes = u16::from_le_bytes([candidate[6], candidate[7]]);
    let sha256 = mkapp::cpio::sha256_hex(candidate);
    let expected = format!(
        "dev-loop: active request={} generation={} frame={} nodes={} bytes={} sha256={}",
        ack.request, ack.generation, ack.frame, nodes, candidate.len(), sha256
    );
    let text = String::from_utf8_lossy(fresh);
    let mut evidence = text.lines().map(str::trim_ascii).filter(|line| {
        line.starts_with("APP_RELOAD ACK") || line.starts_with("dev-loop: active")
            || line.starts_with("dev-loop: semantic-stable")
    });
    if !evidence.next().is_some_and(|l| l.starts_with("APP_RELOAD ACK "))
        || evidence.next() != Some(expected.as_str())
        || !evidence.next().is_some_and(|l| l.starts_with("dev-loop: semantic-stable "))
        || evidence.next().is_some()
    {
        return Err(source_binding_error("missing, out-of-order or mismatched guest active BUI1"));
    }
    Ok(json!({
        "status": "PROVEN", "request": ack.request, "generation": ack.generation,
        "frame": ack.frame, "bui_nodes": nodes, "bytes": candidate.len(), "sha256": sha256,
    }))
}

fn wait_live(
    run: &Path,
    before: &[u8],
    previous: Option<&AckView>,
    timeout: Duration,
) -> Result<(Vec<u8>, AckView)> {
    let serial = run.join("serial.log");
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        let bytes = read_bounded(&serial, MAX_LOG, "reload-assert run serial")?;
        let fresh = bytes
            .strip_prefix(before)
            .ok_or_else(|| BerryError::protocol("reload-assert: serial log replaced"))?;
        if let Some(ack) =
            ack::scan(fresh, ack::Window::Fresh(previous)).map_err(BerryError::protocol)?
        {
            if ack.status != "applied" {
                return Err(BerryError::protocol(format!(
                    "reload-assert: ACK {}",
                    ack.status
                )));
            }
            if ack.confirmed() {
                return Ok((bytes, ack));
            }
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    Err(BerryError::timeout(
        "reload-assert: no fresh applied ACK / semantic-stable pair",
    ))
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

    // A live write commits in the guest before an ACK is observed. Reject
    // impossible checks for the entire request before compiling or sending.
    // Read-only observation keeps its existing failed-assertion receipt.
    if args.run.is_some() && args.source.is_some() {
        for predicate in &predicates {
            match &predicate.kind {
                PredicateKind::Generation(_) | PredicateKind::Frame(_) | PredicateKind::Status(_) => {}
                PredicateKind::Focused | PredicateKind::Label(_) | PredicateKind::FocusedLabel(_)
                | PredicateKind::Entries(_) => {
                    return Err(BerryError::protocol(format!(
                        "reload-assert: {:?} needs P0 records; live reload not sent",
                        predicate.raw
                    )));
                }
            }
        }
        if args.timeout_ms == 0 {
            return Err(BerryError::new(2, "reload-assert: live write requires --timeout-ms > 0"));
        }
    }

    let run_path = args
        .run
        .as_deref()
        .map(|id| commands::find_run(Some(id)))
        .transpose()?;
    let (initial, previous) = run_path
        .as_deref()
        .map(|run| run_history(run, &app))
        .transpose()?
        .unwrap_or_default();
    // `--run` without `--source` is intentionally read-only: an existing
    // applied ACK is observed, never replayed through the run fixture.
    let (candidate_bytes, build_transport) = if let Some(source) = args.source.as_ref() {
        let (bytes, method) = build_candidate(source)?;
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
        "source_binding": if candidate_bytes.is_some() {
            json!("NOT_PROVEN (no live run)")
        } else {
            Value::Null
        },
    });
    let mut steady = json!({"status":"NOT_RUN"});
    let mut run_ack = None;
    if let Some(run) = &run_path {
        let reload_requested = candidate_bytes.is_some();
        let (bytes, ack) = if let Some(candidate) = candidate_bytes.as_deref() {
            let guest_path = args.from.as_deref().unwrap_or(APP_RELOAD_GUEST_PATH);
            reload["guest_path"] = json!(guest_path);
            let binding = prove_source_binding(run, &app, guest_path, candidate)?;
            reload["source_binding"] = binding;
            // The candidate build may have taken time. Never consume a
            // concurrent reload or auto-send a second fixture in its place.
            let (before, current) = run_history(run, &app)?;
            if !before.starts_with(&initial) || current != previous {
                return Err(BerryError::protocol(
                    "reload-assert: run changed during build",
                ));
            }
            let expected = previous.as_ref().map_or(0, |ack| ack.generation);
            reload["expected_generation"] = json!(expected);
            send_guest_reload(run, &format!(
                "berryctl reload --app {app} --from {guest_path} --expected-generation {expected}"
            ))?;
            let (bytes, ack) = wait_live(
                run,
                &before,
                previous.as_ref(),
                Duration::from_millis(args.timeout_ms),
            )?;
            reload["active_snapshot"] = prove_active(&bytes[before.len()..], &ack, candidate)?;
            (bytes, ack)
        } else {
            let ack = previous.filter(AckView::confirmed).ok_or_else(|| {
                BerryError::timeout("reload-assert: no existing applied ACK / semantic-stable pair")
            })?;
            (initial, ack)
        };
        steady = json!({
            "reload_ack": if reload_requested { "observed" } else { "existing" },
            "semantic_stable": if reload_requested { "observed" } else { "existing-ack" },
            "request": ack.request, "generation": ack.generation, "frame": ack.frame,
        });
        run_ack = Some(ack);
        reload["status"] = if reload_requested {
            json!("applied-ack-observed")
        } else {
            json!("NOT_RUN")
        };
        reload["reason"] = Value::Null;
        if reload_requested {
            std::fs::write(
                run.join("serial.sha256"),
                format!("{}  serial.log\n", mkapp::cpio::sha256_hex(&bytes)),
            )?;
        }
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
    } else if let Some(ack) = run_ack {
        // An unrelated launcher SEMTREE is not the reloaded app's P0 tree.
        // Evaluate the pair we actually waited for, without reopening the log.
        let eval = evaluate_ack(&ack, &predicates);
        (ack.frame, eval, "APP_RELOAD-ACK-run", 0)
    } else {
        return Err(BerryError::env(
            "reload-assert requires --frame, --tree-log, --tree, or --run with an APP_RELOAD oracle",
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
            "run ACK metadata is not P0 evidence",
            "no production sentinel or new wire type",
        ],
        "guest_confirmed": source == "APP_RELOAD-ACK-run",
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

    fn newc_archive(path: &str, data: &[u8]) -> Vec<u8> {
        mkcpio::build_archive(&[(path.as_bytes().to_vec(), data.to_vec())])
    }

    fn binding_run(candidate: &[u8]) -> PathBuf {
        let dir = unique_temp("binding");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join(APP_RELOAD_FIXTURE_NAME), candidate).unwrap();
        std::fs::write(
            dir.join(APP_RELOAD_INITRD_NAME),
            newc_archive("etc/APPDEMO.BUI", candidate),
        )
        .unwrap();
        let digest = mkapp::cpio::sha256_hex(candidate);
        std::fs::write(
            dir.join("run-desktop.json"),
            serde_json::to_vec(&json!({
                "reload_debug": true,
                "reload_binding": {
                    "schema": APP_RELOAD_BINDING_SCHEMA,
                    "app": "APPDEMO",
                    "guest_path": APP_RELOAD_GUEST_PATH,
                    "fixture_path": APP_RELOAD_FIXTURE_NAME,
                    "initrd_path": APP_RELOAD_INITRD_NAME,
                    "transport": APP_RELOAD_TRANSPORT,
                    "adapter": "arm64-bsh-rootfs-cpio",
                    "fixture_sha256": digest,
                    "packed_sha256": digest,
                    "packed": true,
                }
            }))
            .unwrap(),
        )
        .unwrap();
        dir
    }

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
                request: 2,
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
    fn run_observation_is_app_bound_and_does_not_reuse_launcher_records() {
        let dir = unique_temp("run");
        std::fs::create_dir(&dir).unwrap();
        let tree = transcript(&[region(1, 0, "Launcher")], 1);
        let ack = "APP_RELOAD ACK request=1 status=applied generation=1 committed_frame=1 diagnostic=committed\n";
        let stable = "dev-loop: semantic-stable generation=1 frame=1 nodes=ok\n";
        let log = dir.join("serial.log");
        std::fs::write(&log, format!("{tree}{ack}{stable}")).unwrap();
        // No socket; the old ACK must suppress a second fixture build/send.
        std::fs::write(dir.join("reload-fixture.bui"), b"not a candidate").unwrap();
        let check = |app: &str, predicate: &str| {
            let cmd = DevCmd::try_parse_from([
                "dev",
                "reload-assert",
                app,
                "--run",
                dir.to_str().unwrap(),
                "--assert",
                predicate,
            ])
            .unwrap();
            command(cmd, true).map_err(|e| e.code)
        };
        let observed = [
            check("APPDEMO", "status=applied"),
            check("APPDEMO", "generation=999"),
            check("APPDEMO", "label=Launcher"),
            check("OTHER", "status=applied"),
        ];
        std::fs::write(&log, ack).unwrap();
        let missing = check("APPDEMO", "status=applied");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(observed, [Ok(()), Err(8), Err(8), Err(7)]);
        assert_eq!(missing, Err(7));
    }

    #[test]
    fn only_the_active_snapshot_inside_this_ack_can_confirm_the_source() {
        let bytes = crate::dev_loop::golden_bui(b"first");
        let hash = mkapp::cpio::sha256_hex(&bytes);
        let ack = "APP_RELOAD ACK request=1 status=applied generation=1 committed_frame=1 diagnostic=committed\r\n";
        let line = format!("dev-loop: active request=1 generation=1 frame=1 nodes=2 bytes=19 sha256={hash}\r\n");
        let steady = "dev-loop: semantic-stable generation=1 frame=1 nodes=ok\r\n";
        let good = format!("{ack}noise\n{line}{steady}");
        let parsed = ack::scan(good.as_bytes(), ack::Window::Fresh(None)).unwrap().unwrap();
        let check = |log: &str| prove_active(log.as_bytes(), &parsed, &bytes);
        assert_eq!(check(&good).unwrap()["sha256"], hash);
        for bad in [
            format!("{ack}{steady}"), format!("{ack}{line}{line}{steady}"),
            format!("{line}{ack}{steady}"), format!("{ack}{steady}{line}"),
            good.replace("active request=1", "active request=2"),
            good.replace("generation=1 frame=1 nodes=2", "generation=2 frame=1 nodes=2"),
            good.replace("frame=1 nodes=2", "frame=2 nodes=2"),
            good.replace("nodes=2", "nodes=3"), good.replace("bytes=19", "bytes=20"),
            good.replace(&hash, &"0".repeat(64)),
        ] {
            assert_eq!(check(&bad).unwrap_err().code, 7);
        }
        assert!(prove_active(good.as_bytes(), &parsed, &crate::dev_loop::golden_bui(b"other")).is_err());
    }

    #[test]
    fn live_and_offline_oracles_cannot_be_mixed() {
        for other in ["--tree-log", "--frame", "--tree"] {
            assert!(DevCmd::try_parse_from([
                "dev", "reload-assert", "APPDEMO", "--run", "here", "--source", "a.bui",
                "--assert", "label=Other", other, "unrelated",
            ]).is_err());
        }
    }

    #[test]
    fn source_binding_accepts_same_packed_candidate() {
        let candidate = crate::dev_loop::golden_bui(b"same-package");
        let dir = binding_run(&candidate);
        let proof = prove_source_binding(
            &dir,
            "APPDEMO",
            APP_RELOAD_GUEST_PATH,
            &candidate,
        )
        .unwrap();
        assert_eq!(proof["status"], "PROVEN");
        assert_eq!(proof["guest_path"], APP_RELOAD_GUEST_PATH);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn two_candidates_require_their_own_member_and_receipt() {
        use crate::dev_loop::{golden_bui, RELOAD_SLOTS};
        let first = golden_bui(b"before");
        let second = golden_bui(b"after");
        let dir = binding_run(&first);
        let [a, b] = RELOAD_SLOTS;
        let check = |path: &str, bytes: &[u8]| prove_source_binding(&dir, "APPDEMO", path, bytes);
        assert!(check(b.guest, &second).is_err());
        let archive = |left: &[u8], right: &[u8]| mkcpio::build_archive(&[
            (a.guest.as_bytes()[1..].to_vec(), left.to_vec()),
            (b.guest.as_bytes()[1..].to_vec(), right.to_vec()),
        ]);
        let initrd = dir.join(APP_RELOAD_INITRD_NAME);
        std::fs::write(dir.join(b.fixture), &second).unwrap();
        std::fs::write(&initrd, archive(&first, &second)).unwrap();
        let mut meta = crate::run_desktop::make_reload_bindings(&dir, &RELOAD_SLOTS).unwrap();
        meta["reload_debug"] = json!(true);
        let save = |metadata: &Value| std::fs::write(dir.join("run-desktop.json"), metadata.to_string()).unwrap();
        save(&meta);
        assert_eq!(check(a.guest, &first).unwrap()["fixture_path"], a.fixture);
        assert_eq!(check(b.guest, &second).unwrap()["fixture_path"], b.fixture);
        assert!(check(a.guest, &second).is_err() && check(b.guest, &first).is_err());
        let mut forged = meta.clone();
        forged[b.binding] = forged[a.binding].clone();
        save(&forged);
        assert!(check(b.guest, &second).is_err());
        save(&meta);
        std::fs::write(&initrd, archive(&second, &first)).unwrap();
        assert!(check(a.guest, &first).is_err() && check(b.guest, &second).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn source_binding_rejects_different_candidate_before_send() {
        let packed = crate::dev_loop::golden_bui(b"packed");
        let candidate = crate::dev_loop::golden_bui(b"different");
        let dir = binding_run(&packed);
        let err = prove_source_binding(
            &dir,
            "APPDEMO",
            APP_RELOAD_GUEST_PATH,
            &candidate,
        )
        .unwrap_err();
        assert!(err.to_string().contains("NOT_PROVEN"));
        assert!(err.to_string().contains("differ"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn source_binding_rejects_non_fixture_path_and_wrong_identity() {
        let candidate = crate::dev_loop::golden_bui(b"bound");
        let dir = binding_run(&candidate);
        let path_err = prove_source_binding(&dir, "APPDEMO", "/etc/OTHER.BUI", &candidate)
            .unwrap_err();
        assert!(path_err.to_string().contains("NOT_PROVEN"));
        assert!(path_err.to_string().contains("guest path"));
        let id_err = prove_source_binding(
            &dir,
            "OTHER",
            APP_RELOAD_GUEST_PATH,
            &candidate,
        )
        .unwrap_err();
        assert!(id_err.to_string().contains("NOT_PROVEN"));
        assert!(id_err.to_string().contains("identity"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn run_without_source_is_read_only_ack_observation() {
        let dir = unique_temp("readonly");
        std::fs::create_dir(&dir).unwrap();
        let log = dir.join("serial.log");
        let digest = dir.join("serial.sha256");
        std::fs::write(&digest, b"original boot digest").unwrap();
        std::fs::write(
            &log,
            "APP_RELOAD ACK request=1 status=applied generation=1 committed_frame=1 diagnostic=committed\n\
             dev-loop: semantic-stable generation=1 frame=1 nodes=ok\n",
        )
        .unwrap();
        let cmd = DevCmd::try_parse_from([
            "dev",
            "reload-assert",
            "APPDEMO",
            "--run",
            dir.to_str().unwrap(),
            "--assert",
            "status=applied",
        ])
        .unwrap();
        command(cmd, true).unwrap();
        assert_eq!(std::fs::read(&digest).unwrap(), b"original boot digest");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ack_evaluator_matches_and_reports_record_predicates_as_unevaluable() {
        let ack = AckView {
            request: 2,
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
        let unpaired = AckView {
            steady: false,
            ..ack.clone()
        };
        assert!(!evaluate_ack(&unpaired, &good).ok);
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
