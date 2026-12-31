//! Declarative test runner. Live capture and offline replay share a single
//! ordered evaluator; neither the result labels nor a successful send are proof.
#[cfg(unix)]
mod console;
mod schema;
#[cfg(test)]
mod tests;

use crate::error::{BerryError, Result};
use crate::{bounded_file, semantic_loop2, semantic_snapshot, semantic_tap, semantic_tree};
use berry_ui::sem::{
    A11yRegion, A11Y_ACTION_TEXT_EDIT, A11Y_STATE_DISABLED, A11Y_STATE_FOCUSED, A11Y_STATE_VISIBLE,
};
use mkapp::cpio::sha256_hex;
use schema::{Kind, Plan, Step, TargetId};
use serde::{Deserialize, Serialize};
use std::path::Path;

const SCHEMA: &str = "berry.test-plan.v1";
const READY: &str = "launcher: click ready";
const CLICK: [&str; 3] = ["CLICK ok n=1", "app APPDEMO up", "appdemo: first frame"];
const MAX_LINES: usize = 512;
const MAX_OUTPUT: usize = 32 * 1024;

fn require(condition: bool, message: &str) -> Result<()> {
    if !condition {
        return Err(BerryError::protocol(message));
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Gate {
    nonce: String,
    line: String,
    screen: Option<(u32, u32)>,
}

impl Gate {
    fn check(&self) -> Result<()> {
        require(
            self.nonce.len() == 16
                && self.nonce.bytes().all(|b| b.is_ascii_hexdigit())
                && self.line == format!("bsh: {SCHEMA} debug {}", self.nonce),
            "missing live debug gift",
        )
    }

    fn screen(&self) -> Result<(u32, u32)> {
        self.screen
            .filter(|&(w, h)| (1..=4096).contains(&w) && (1..=4096).contains(&h))
            .ok_or_else(|| BerryError::protocol("missing or invalid display geometry"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Shot {
    sample: u32,
    sha256: String,
}

impl Shot {
    fn line(&self) -> String {
        format!("QMP screendump {} {}", self.sample, self.sha256)
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Evidence {
    lines: Vec<String>,
    frames: Vec<Shot>,
    target_id: Option<u32>,
    exit_code: Option<i32>,
    elapsed_ms: u64,
    error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    kind: Kind,
    status: String,
    evidence: Evidence,
    reason: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: String,
    plan: Plan,
    gate: Gate,
    steps: Vec<Entry>,
    status: String,
    failed_step: Option<String>,
    sha256: String,
}

#[derive(Clone)]
struct Export {
    records: Vec<A11yRegion>,
    appdemo: u32,
    labels: Vec<String>,
}

impl Export {
    // Keep the exact SEMTREE lines for replay. SEMTARGET is a cross-check,
    // never a replacement for the tree (and never a source of raw coordinates).
    fn decode(lines: &[String], screen: (u32, u32)) -> Result<Self> {
        let [entries @ .., end, target, ready] = lines else {
            return Err(BerryError::protocol("incomplete launcher export"));
        };
        require(
            !entries.is_empty() && ready == READY,
            "missing click-ready boundary",
        )?;
        let mut bytes = Vec::new();
        for (i, line) in entries.iter().enumerate() {
            let payload = line
                .strip_prefix(&format!("launcher: SEMTREE {i} "))
                .ok_or_else(|| BerryError::protocol("missing or unordered SEMTREE record"))?;
            bytes.extend(semantic_loop2::hex_to_record(payload, i)?);
        }
        let frame = end
            .strip_prefix(&format!("launcher: SEMTREE end n={} p=", entries.len()))
            .and_then(|s| s.parse::<u64>().ok())
            .filter(|&n| n > 0)
            .ok_or_else(|| BerryError::protocol("bad SEMTREE boundary"))?;
        let target = target
            .strip_prefix(&format!("launcher: SEMTARGET {frame} "))
            .ok_or_else(|| BerryError::protocol("missing same-frame SEMTARGET"))?;
        let target = semantic_loop2::hex_to_record(target, 0)?;
        let index = bytes
            .chunks_exact(target.len())
            .position(|r| r == target)
            .ok_or_else(|| BerryError::protocol("SEMTARGET absent from SEMTREE"))?;
        let tree = semantic_tree::decode(&bytes, false)?;
        let records = semantic_snapshot::decode_records(&bytes)?;
        let appdemo = records[index].node_id;
        require(
            records[index].role == berry_ui::ROLE_BUTTON && appdemo != 0,
            "invalid launcher button",
        )?;
        semantic_tap::plan(&records, appdemo, screen)?;
        let labels = tree["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["label"].as_str().unwrap().to_owned())
            .collect();
        Ok(Self {
            records,
            appdemo,
            labels,
        })
    }

    fn action(&self, step: &Step, screen: (u32, u32)) -> Result<&A11yRegion> {
        let id = match &step.target_id {
            Some(TargetId::Node(n)) => *n,
            Some(TargetId::Binding(_)) => self.appdemo,
            None => return Err(BerryError::protocol("missing semantic id")),
        };
        let node = self
            .records
            .iter()
            .find(|n| n.node_id == id)
            .ok_or_else(|| BerryError::protocol("target absent from prior tree"))?;
        require(
            node.state & (A11Y_STATE_VISIBLE | A11Y_STATE_DISABLED) == A11Y_STATE_VISIBLE,
            "target hidden or disabled",
        )?;
        match step.kind {
            Kind::Tap => {
                require(
                    node.node_id == self.appdemo,
                    "target differs from SEMTARGET",
                )?;
                semantic_loop2::authorize_action(node, "activate", true)?;
                semantic_tap::plan(&self.records, node.node_id, screen)?;
            }
            // A physical gesture on the launcher page, not semantic Adjust.
            Kind::Swipe => require(
                node.role == berry_ui::sem::A11Y_ROLE_DOCUMENT && node.w >= 8 && node.h >= 8,
                "not a launcher page",
            )?,
            Kind::Input => require(
                node.actions & A11Y_ACTION_TEXT_EDIT != 0 && node.state & A11Y_STATE_FOCUSED != 0,
                "not a focused editor",
            )?,
            _ => return Err(BerryError::protocol("not an input action")),
        }
        Ok(node)
    }
}

#[derive(Clone, Default)]
struct State {
    tree: Option<Export>,
    sample: u32,
    pinned_screen: Option<String>,
    before_action: Option<String>,
}

fn envelope(nonce: &str, id: &str) -> (String, String) {
    (format!("start-{nonce}-{id}"), format!("end-{nonce}-{id}-"))
}

fn shell_output<'a>(lines: &'a [String], nonce: &str, id: &str) -> Result<(&'a [String], i32)> {
    let (start, end) = envelope(nonce, id);
    let [first, output @ .., last] = lines else {
        return Err(BerryError::protocol("missing bsh receipt"));
    };
    require(
        first == &start && !output.iter().any(|s| s == &start || s.starts_with(&end)),
        "bad shell boundary",
    )?;
    let code = last
        .strip_prefix(&end)
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| BerryError::protocol("missing shell exit code"))?;
    Ok((output, code))
}

impl State {
    fn check_screen(&self, before: &Shot) -> Result<()> {
        require(
            self.pinned_screen
                .as_ref()
                .is_none_or(|s| *s == before.sha256),
            "screen drift since semantic snapshot",
        )
    }

    fn export(&self) -> Result<&Export> {
        self.tree
            .as_ref()
            .ok_or_else(|| BerryError::protocol("missing tree"))
    }

    fn judge(&mut self, gate: &Gate, step: &Step, e: &Evidence) -> Result<()> {
        use Kind::*;
        if let Some(error) = &e.error {
            return Err(BerryError::device(error));
        }
        require(e.elapsed_ms <= step.timeout_ms, "step timeout")?;
        require(
            !e.lines.is_empty()
                && e.lines.len() <= MAX_LINES
                && e.lines.iter().map(String::len).sum::<usize>() <= MAX_OUTPUT
                && e.lines.iter().all(|s| !s.contains(['\n', '\r', '\0'])),
            "missing or malformed evidence lines",
        )?;
        let count = match step.kind {
            Shell | Tree => 0,
            Snapshot if step.assert.stable.is_none() => 1,
            _ => 2,
        };
        require(
            e.frames.len() == count && (step.kind == Shell) == e.exit_code.is_some(),
            "invalid evidence shape",
        )?;
        for frame in &e.frames {
            gate.screen()?;
            self.sample += 1;
            require(
                frame.sample == self.sample
                    && frame.sha256.len() == 64
                    && frame
                        .sha256
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
                "missing or replayed screen sample",
            )?;
        }
        if step.kind != Tree && step.target_id.is_none() {
            require(e.target_id.is_none(), "unexpected target id")?;
        }
        match step.kind {
            Tree => {
                let export = Export::decode(&e.lines, gate.screen()?)?;
                require(e.target_id == Some(export.appdemo), "unbound SEMTARGET")?;
                step.assert
                    .check(&[&e.lines[..], &export.labels].concat())?;
                self.tree = Some(export);
            }
            Snapshot | Sleep => {
                require(
                    e.lines == e.frames.iter().map(Shot::line).collect::<Vec<_>>(),
                    "missing capture line",
                )?;
                if step.assert.stable.is_some() {
                    require(
                        step.stable_delay_ms().is_some_and(|ms| e.elapsed_ms >= ms),
                        "short sleep",
                    )?;
                    require(e.frames[0].sha256 == e.frames[1].sha256, "unstable screen")?;
                    require(
                        self.before_action.as_ref() != Some(&e.frames[0].sha256),
                        "screen reverted",
                    )?;
                } else {
                    step.assert.check(&self.export()?.labels)?;
                    self.pinned_screen = Some(e.frames[0].sha256.clone());
                }
            }
            Tap | Swipe | Input => {
                self.check_screen(&e.frames[0])?;
                let target = self.export()?.action(step, gate.screen()?)?;
                require(e.target_id == Some(target.node_id), "target id drift")?;
                if step.kind == Tap {
                    require(
                        CLICK.iter().all(|&s| {
                            e.lines.iter().filter(|line| line.as_str() == s).count() == 1
                        }),
                        "missing or duplicate guest click receipt",
                    )?;
                }
                step.assert.check(&e.lines)?;
                require(
                    e.frames[0].sha256 != e.frames[1].sha256,
                    "input did not change screen",
                )?;
                self.before_action = Some(e.frames[0].sha256.clone());
                self.tree = None;
                self.pinned_screen = None;
            }
            Shell => {
                let (output, code) = shell_output(&e.lines, &gate.nonce, &step.id)?;
                require(
                    e.exit_code == Some(code) && step.assert.exit_code.unwrap_or(0) == code,
                    "shell exit code mismatch",
                )?;
                step.assert.check(output)?;
            }
        }
        Ok(())
    }
}

fn evaluate(
    plan: Plan,
    gate: Gate,
    mut capture: impl FnMut(&Step, &State) -> Result<Evidence>,
) -> Result<Receipt> {
    gate.check()?;
    let mut state = State::default();
    let mut steps = Vec::new();
    let mut failed_step = None;
    for step in &plan.steps {
        let evidence = capture(step, &state)?;
        let reason = state.judge(&gate, step, &evidence).err().map(|e| e.message);
        let failed = reason.is_some();
        steps.push(Entry {
            id: step.id.clone(),
            kind: step.kind,
            evidence,
            reason,
            status: if failed { "FAIL" } else { "PASS" }.into(),
        });
        if failed {
            failed_step = Some(step.id.clone());
            break;
        }
    }
    let status = if failed_step.is_some() {
        "FAIL"
    } else {
        "PASS"
    }
    .into();
    let mut receipt = Receipt {
        schema: SCHEMA.into(),
        gate,
        plan,
        status,
        failed_step,
        steps,
        sha256: String::new(),
    };
    receipt.sha256 = sha256_hex(&serde_json::to_vec(&receipt)?);
    Ok(receipt)
}

fn verify(bytes: &[u8]) -> Result<Receipt> {
    let supplied: Receipt = serde_json::from_slice(bytes)?;
    supplied.plan.validate()?;
    let mut entries = supplied.steps.into_iter();
    let replay = evaluate(supplied.plan, supplied.gate, |_, _| {
        entries
            .next()
            .map(|entry| entry.evidence)
            .ok_or_else(|| BerryError::protocol("missing step receipt"))
    })?;
    require(
        serde_json::to_value(&replay)? == serde_json::from_slice::<serde_json::Value>(bytes)?,
        "receipt differs from replay",
    )?;
    Ok(replay)
}

pub fn command(file: Option<&Path>, console: Option<&Path>, receipt: Option<&Path>) -> Result<()> {
    let result = match (file, console, receipt) {
        (None, None, Some(path)) => verify(&bounded_file::read(path, 8 << 20, "plan receipt")?)?,
        (Some(path), Some(run), None) => {
            let plan = Plan::parse(&bounded_file::read(path, 64 * 1024, "test plan")?)?;
            #[cfg(unix)]
            {
                console::run(plan, run)?
            }
            #[cfg(not(unix))]
            {
                let _ = (plan, run);
                return Err(BerryError::env("test plan requires Unix serial.sock"));
            }
        }
        _ => {
            return Err(BerryError::new(
                2,
                "expected FILE --console RUN or --verify RECEIPT",
            ))
        }
    };
    println!("{}", serde_json::to_string(&result)?);
    if let Some(id) = result.failed_step {
        return Err(BerryError::new(8, format!("test plan failed at {id}")));
    }
    Ok(())
}
