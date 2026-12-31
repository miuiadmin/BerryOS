//! Host-only node-id dispatch contract. A context is an independent test fixture,
//! not a device credential. GUI8's keyboard sentinel currently only activates;
//! never translate these actions to an Activate, Adjust or pointer gesture.

/// Independent verifier for signed TREE_QUERY captures. It does not upgrade
/// any planner or fixture result into a guest receipt.
pub mod swipe_proof;

use crate::bounded_file::read;
use crate::error::{BerryError, Result};
use crate::{semantic_snapshot, semantic_tree};
use berry_guiproto::tree_query::{TextEdit, MAX_BYTES, TEXT_EDIT_FRAME_MAX};
use berry_ui::desc::{InputKind, InputProps, Props, TextBuf, ViewSpec};
use berry_ui::sem::{
    A11yRegion, A11Y_ACTION_FOCUS, A11Y_ACTION_TEXT_EDIT, A11Y_LABEL_MAX, A11Y_REGION_LEN,
    A11Y_ROLE_DOCUMENT, A11Y_ROLE_TEXT, A11Y_STATE_DISABLED, A11Y_STATE_FOCUSED,
    A11Y_STATE_VISIBLE,
};
use berry_ui::swipe::SwipePager;
use berry_ui::{Ui, ViewKind};
use mkapp::cpio::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::num::{NonZeroU32, NonZeroU64};
use std::path::Path;

const MAX_JSON: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Context {
    schema: String,
    form: String,
    screen_on: bool,
    production: bool,
    gui8: bool,
    frame_sha256: String,
    node_id: NonZeroU32,
    capability: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema: String,
    seq: NonZeroU32,
    frame_id: NonZeroU64,
    node_id: NonZeroU32,
    action: Action,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Action {
    Input { text: String },
    Swipe { direction: Direction },
}

// Exactly one page in the desktop's horizontal pager. No duration, distance,
// points or optional fields. Require a JSON string, not an externally tagged map.
#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(try_from = "String", rename_all = "lowercase")]
enum Direction {
    Left,
    Right,
}

impl TryFrom<String> for Direction {
    type Error = &'static str;

    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        match value.as_str() {
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            _ => Err("expected left or right"),
        }
    }
}

// No Debug/Serialize for the request, the resolved action or the text itself.
enum Dispatch<'a> {
    Input(TextEdit<'a>),
    Swipe { node_id: u32, direction: Direction },
}

/// The validated action and the complete frame it was authorized against.
///
/// The frame records are retained so a host fixture can apply the action to
/// the same node table without reopening the input file.  No guest channel or
/// sentinel is involved in this consumer; it is deliberately a host-only
/// adapter for the existing `berry.semantic-action.v1` contract.
struct Validated<'a> {
    action: Dispatch<'a>,
    frame_id: u64,
    records: Vec<A11yRegion>,
}

fn document_bytes<T: serde::de::DeserializeOwned>(bytes: &[u8], name: &'static str) -> Result<T> {
    // Struct deserializers also accept ordered sequences. Only named fields
    // constitute a request. Decode directly so duplicate keys cannot collapse.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(BerryError::protocol(format!("expected {name} JSON object")));
    }
    serde_json::from_slice(&bytes).map_err(|_| BerryError::protocol(format!("invalid {name} JSON")))
}

fn document<T: serde::de::DeserializeOwned>(path: &Path, name: &'static str) -> Result<T> {
    let bytes = read(path, MAX_JSON, name)?;
    document_bytes(&bytes, name)
}

impl Request {
    /// Reject every request/context condition that can be decided without
    /// opening the frame. The reader-facing dispatch path runs this first so
    /// watch/no-screen and capability failures never turn into a filesystem
    /// error or observe a frame.
    fn preflight(&self, context: &Context) -> Result<()> {
        if self.schema != "berry.semantic-action.v1"
            || context.schema != "berry.semantic-action-context.v1"
        {
            return Err(BerryError::protocol("unsupported semantic action schema"));
        }
        // Reject before even opening a frame. No session discovery or polling.
        if context.form != "desktop" || !context.screen_on || context.production || !context.gui8 {
            return Err(BerryError::protocol(
                "requires a lit non-production GUI8 desktop",
            ));
        }
        let capability = match self.action {
            Action::Input { .. } => "text-edit",
            Action::Swipe { .. } => "swipe",
        };
        if context.node_id != self.node_id || context.capability != capability {
            return Err(BerryError::protocol("missing node-scoped capability"));
        }
        let node_id = self.node_id.get();
        if let Action::Input { text } = &self.action {
            // The live search editor must fit one complete P0 label on readback.
            TextEdit::new(self.seq.get(), node_id, text)
                .map_err(|_| BerryError::protocol("invalid TextEdit payload"))?;
            if text.len() > A11Y_LABEL_MAX
                || text.chars().any(char::is_control)
                || text.contains(['\u{2028}', '\u{2029}'])
                || text.contains("SEMDISPATCH")
                || text.contains("BUISWAP")
            {
                return Err(BerryError::protocol("invalid single-line input"));
            }
        }
        Ok(())
    }

    fn action(&self) -> Result<Dispatch<'_>> {
        let node_id = self.node_id.get();
        match &self.action {
            Action::Input { text } => TextEdit::new(self.seq.get(), node_id, text)
                .map(Dispatch::Input)
                .map_err(|_| BerryError::protocol("invalid TextEdit payload")),
            Action::Swipe { direction } => Ok(Dispatch::Swipe {
                node_id,
                direction: *direction,
            }),
        }
    }

    fn validate(&self, context: &Context, bytes: &[u8]) -> Result<Validated<'_>> {
        self.preflight(context)?;
        let action = self.action()?;
        let node_id = self.node_id.get();

        let (header, payload) = bytes
            .split_first_chunk::<8>()
            .ok_or_else(|| BerryError::protocol("missing semantic frame number"))?;
        let frame_id = u64::from_le_bytes(*header);
        if frame_id != self.frame_id.get() || sha256_hex(bytes) != context.frame_sha256 {
            return Err(BerryError::protocol("semantic frame drift"));
        }
        let records = semantic_snapshot::decode_records(payload)?;
        // Check the complete forest (including trailing records and parent cycles)
        // before exposing any action. External non-semantic parents remain valid.
        semantic_tree::project(&records, false)?;
        let node = records
            .iter()
            .find(|r| r.node_id == node_id)
            .ok_or_else(|| BerryError::protocol("semantic target absent"))?;
        if node.state & (A11Y_STATE_VISIBLE | A11Y_STATE_DISABLED) != A11Y_STATE_VISIBLE {
            return Err(BerryError::protocol("semantic target hidden or disabled"));
        }
        match action {
            Dispatch::Input(_) => {
                let required = A11Y_ACTION_FOCUS | A11Y_ACTION_TEXT_EDIT;
                if node.role != A11Y_ROLE_TEXT
                    || node.actions & required != required
                    || node.state & A11Y_STATE_FOCUSED == 0
                    || records
                        .iter()
                        .filter(|r| r.state & A11Y_STATE_FOCUSED != 0)
                        .count()
                        != 1
                {
                    return Err(BerryError::protocol("expected one focused text editor"));
                }
            }
            // P0 v1 has no Swipe bit: only a separate node-specific swipe
            // capability can authorize a page. Adjust alone never suffices.
            Dispatch::Swipe { .. } if node.role != A11Y_ROLE_DOCUMENT => {
                return Err(BerryError::protocol("expected a desktop page"));
            }
            _ => {}
        }
        Ok(Validated {
            action,
            frame_id,
            records,
        })
    }

    fn dispatch(
        &self,
        context: &Context,
        read_frame: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Dispatch<'_>> {
        self.preflight(context)?;
        let bytes = read_frame()?;
        Ok(self.validate(context, &bytes)?.action)
    }
}

pub fn run(request: &Path, context: &Path, frame: &Path, json_mode: bool) -> Result<()> {
    let request: Request = document(request, "semantic action")?;
    let context: Context = document(context, "action context")?;
    let frame = || read(frame, 8 + MAX_BYTES, "semantic action frame");
    let (node_id, action, reason) = match request.dispatch(&context, frame)? {
        Dispatch::Input(edit) => {
            let mut wire = [0; TEXT_EDIT_FRAME_MAX];
            (
                edit.node_id(),
                json!({
                    "kind": "input", "bytes": edit.text().len(),
                    "te_sha256": sha256_hex(edit.encode(&mut wire)),
                }),
                "GUI8 SEMDISPATCH is Activate-only; signed TextEdit requires a non-GUI8 session",
            )
        }
        Dispatch::Swipe { node_id, direction } => (
            node_id,
            json!({"kind": "swipe", "direction": direction}),
            "GUI8 SEMDISPATCH has no Swipe; Adjust and pointer gestures are distinct actions",
        ),
    };
    semantic_snapshot::print_report(
        json!({
            "v": 1, "t": "semantic_action", "schema": "berry.semantic-action-receipt.v1",
            "source": "offline-file", "status": "planned", "dispatch": "node-id",
            "seq": request.seq, "frame_id": request.frame_id, "frame_sha256": context.frame_sha256,
            "form": context.form, "capability": context.capability, "node_id": node_id, "action": action,
            "sent": false, "guest_confirmed": false, "guest": "NOT_PROVEN",
            "reason": reason,
        }),
        json_mode,
    )
}

/// Consume one already-planned semantic action in a host BerryUI fixture.
///
/// This is intentionally a library-level fixture/client, rather than a guest
/// transport.  It reuses the exact request/context/frame validator above,
/// checks that the frame still names the same retained-tree nodes, and only
/// then performs one whole-value text commit or one page snap.  All checks
/// happen before the mutation, so malformed, stale, oversize, watch, and
/// screen-off operations leave the fixture unchanged.
pub fn consume_fixture<const N: usize>(
    ui: &mut Ui<N>,
    pager: &mut SwipePager,
    request_bytes: &[u8],
    context_bytes: &[u8],
    frame_bytes: &[u8],
) -> Result<serde_json::Value> {
    if request_bytes.len() > MAX_JSON || context_bytes.len() > MAX_JSON {
        return Err(BerryError::protocol("semantic action JSON exceeds 1024 bytes"));
    }
    if frame_bytes.len() > 8 + MAX_BYTES {
        return Err(BerryError::protocol("semantic action frame exceeds P0 budget"));
    }
    let request: Request = document_bytes(request_bytes, "semantic action")?;
    let context: Context = document_bytes(context_bytes, "action context")?;
    let validated = request.validate(&context, frame_bytes)?;
    let target = validated
        .records
        .iter()
        .position(|record| record.node_id == request.node_id.get())
        .ok_or_else(|| BerryError::protocol("semantic target absent"))?;

    // Bind the planned P0 forest to the retained fixture tree by stable record
    // order and structural fields.  Action/state bits are deliberately omitted:
    // a capability projection may add Focus/TextEdit or the frame-local focus
    // bit without changing the retained node identity.
    let mut scratch = [A11yRegion {
        node_id: 0,
        parent_id: 0,
        x: 0,
        y: 0,
        w: 0,
        h: 0,
        role: 0,
        actions: 0,
        state: 0,
        label_len: 0,
        label: [0; A11Y_LABEL_MAX],
    }; berry_ui::A11Y_MAX];
    let mut wire = [0u8; berry_ui::A11Y_MAX * A11Y_REGION_LEN];
    let bytes = ui
        .dump_a11y_snapshot(&mut scratch, &mut wire)
        .map_err(|_| BerryError::protocol("fixture semantic snapshot unavailable"))?;
    let current = semantic_snapshot::decode_records(&wire[..bytes])?;
    if current.len() != validated.records.len()
        || current.iter().zip(&validated.records).any(|(actual, planned)| {
            actual.node_id != planned.node_id
                || actual.parent_id != planned.parent_id
                || actual.x != planned.x
                || actual.y != planned.y
                || actual.w != planned.w
                || actual.h != planned.h
                || actual.role != planned.role
                || actual.label_len != planned.label_len
                || actual.label != planned.label
        })
    {
        return Err(BerryError::protocol("semantic fixture frame no longer matches tree"));
    }
    let node = ui
        .a11y_iter()
        .nth(target)
        .map(|entry| entry.node)
        .ok_or_else(|| BerryError::protocol("semantic fixture node absent"))?;
    let frame_id = validated.frame_id;

    let (action, extra) = match validated.action {
        Dispatch::Input(edit) => {
            let (before_text, before_caret, before_focused) = {
                let before = ui
                    .text_input_state(node)
                    .ok_or_else(|| BerryError::protocol("semantic fixture text target unavailable"))?;
                (before.text.to_vec(), before.caret, before.focused)
            };
            if !matches!(ui.kind_of(node), Ok(ViewKind::Input | ViewKind::Edit)) || !before_focused {
                return Err(BerryError::protocol("semantic fixture text target is not focused"));
            }
            // A whole-value commit that is already present is not execution
            // evidence. Reject it before the setter can mark damage, so a
            // no-op request cannot return `consumed`.
            if before_text == edit.text().as_bytes() && before_caret == edit.text().len() {
                return Err(BerryError::protocol(
                    "semantic fixture text commit produced no state change",
                ));
            }
            // `set_input_text` constructs and validates the complete TextBuf
            // before replacing the slot; a failed call therefore keeps the old
            // text and damage state intact.
            ui.set_input_text(node, edit.text().as_bytes())
                .map_err(|_| BerryError::protocol("semantic fixture text commit rejected"))?;
            let after = ui
                .text_input_state(node)
                .ok_or_else(|| BerryError::protocol("semantic fixture text readback unavailable"))?;
            if after.text != edit.text().as_bytes()
                || (before_text == after.text && before_caret == after.caret)
            {
                return Err(BerryError::protocol(
                    "semantic fixture text commit readback mismatch",
                ));
            }
            (
                json!({"kind": "input", "bytes": edit.text().len()}),
                json!({}),
            )
        }
        Dispatch::Swipe { direction, .. } => {
            if pager.page_node(pager.page()) != Some(node) {
                return Err(BerryError::protocol("semantic fixture page target is not current"));
            }
            let from = pager.page();
            let to = match direction {
                Direction::Left => from.checked_add(1),
                Direction::Right => from.checked_sub(1),
            }
            .filter(|page| pager.page_node(*page).is_some())
            .ok_or_else(|| BerryError::protocol("semantic fixture swipe leaves page bounds"))?;
            // All bounds/capability/frame checks are complete before this
            // infallible state transition. No pointer coordinates are made.
            pager.snap_to(ui, to);
            if pager.page() != to || !pager.settled() {
                return Err(BerryError::protocol(
                    "semantic fixture swipe readback did not reach target page",
                ));
            }
            (
                json!({"kind": "swipe", "direction": direction}),
                json!({"page_from": from, "page_to": to}),
            )
        }
    };
    let mut report = json!({
        "v": 1,
        "t": "semantic_action_consumer",
        "schema": "berry.semantic-action-consumer.v1",
        "source": "host-fixture",
        "status": "consumed",
        "dispatch": "node-id",
        "seq": request.seq,
        "frame_id": frame_id,
        "frame_sha256": context.frame_sha256,
        "form": context.form,
        "capability": context.capability,
        "node_id": request.node_id,
        "action": action,
        "guest_confirmed": false,
        "guest": "NOT_PROVEN",
    });
    if let Some(object) = report.as_object_mut() {
        if let Some(extra) = extra.as_object() {
            object.extend(extra.iter().map(|(key, value)| (key.clone(), value.clone())));
        }
    }
    Ok(report)
}

/// Thin CLI adapter for the host fixture consumer. The fixture kind selects a
/// deterministic BerryUI tree; request/context/frame remain ordinary offline
/// files and no device, launcher, sentinel, IPC, or guest transport is opened.
pub fn consume_fixture_paths(
    fixture: &str,
    request: &Path,
    context: &Path,
    frame: &Path,
    json_mode: bool,
) -> Result<()> {
    let request_bytes = read(request, MAX_JSON, "semantic action")?;
    let context_bytes = read(context, MAX_JSON, "action context")?;
    let frame_bytes = read(frame, 8 + MAX_BYTES, "semantic action frame")?;
    let mut ui = Ui::<16>::new(320, 140);
    let mut pager = match fixture {
        "input" => SwipePager::new(1),
        "swipe" => SwipePager::new(2),
        _ => return Err(BerryError::protocol("unknown host semantic fixture")),
    };
    let root = ui.root();
    match fixture {
        "input" => {
            let editor = ui
                .add(
                    root,
                    ViewSpec {
                        key: 0,
                        kind: ViewKind::Input,
                        props: Props::Input(InputProps {
                            placeholder: TextBuf::new(b"Search")
                                .map_err(|_| BerryError::protocol("host input fixture invalid"))?,
                            max_len: 32,
                            input_kind: InputKind::Text,
                        }),
                    },
                )
                .map_err(|_| BerryError::protocol("host input fixture unavailable"))?;
            ui.set_a11y(editor, A11Y_ROLE_TEXT, b"Search")
                .map_err(|_| BerryError::protocol("host input fixture unavailable"))?;
            ui.set_input_text(editor, b"old")
                .map_err(|_| BerryError::protocol("host input fixture unavailable"))?;
            ui.set_focus(Some(editor))
                .map_err(|_| BerryError::protocol("host input fixture unavailable"))?;
        }
        "swipe" => {
            let _track = pager
                .attach(&mut ui, root)
                .map_err(|_| BerryError::protocol("host pager fixture unavailable"))?;
            let page = pager
                .page_node(0)
                .ok_or_else(|| BerryError::protocol("host pager fixture unavailable"))?;
            ui.set_a11y(page, A11Y_ROLE_DOCUMENT, b"page")
                .map_err(|_| BerryError::protocol("host pager fixture unavailable"))?;
        }
        _ => unreachable!(),
    }
    ui.layout();
    let mut report = consume_fixture(
        &mut ui,
        &mut pager,
        &request_bytes,
        &context_bytes,
        &frame_bytes,
    )?;
    if let Some(object) = report.as_object_mut() {
        object.insert("target".into(), json!("host_fixture"));
        object.insert("guest_dispatch".into(), json!("NOT_RUN"));
        object.insert(
            "guest_dispatch_reason".into(),
            json!("GUI8 has no semantic action consumer"),
        );
    }
    semantic_snapshot::print_report(report, json_mode)
}

#[cfg(test)]
mod tests;
