//! Host-only node-id dispatch contract. A context is an independent test fixture,
//! not a device credential. GUI8's keyboard sentinel currently only activates;
//! never translate these actions to an Activate, Adjust or pointer gesture.

use crate::bounded_file::read;
use crate::error::{BerryError, Result};
use crate::{semantic_snapshot, semantic_tree};
use berry_guiproto::tree_query::{TextEdit, MAX_BYTES, TEXT_EDIT_FRAME_MAX};
use berry_ui::sem::{
    A11Y_ACTION_FOCUS, A11Y_ACTION_TEXT_EDIT, A11Y_LABEL_MAX, A11Y_ROLE_DOCUMENT, A11Y_ROLE_TEXT,
    A11Y_STATE_DISABLED, A11Y_STATE_FOCUSED, A11Y_STATE_VISIBLE,
};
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

fn document<T: serde::de::DeserializeOwned>(path: &Path, name: &'static str) -> Result<T> {
    let bytes = read(path, MAX_JSON, name)?;
    // Struct deserializers also accept ordered sequences. Only named fields
    // constitute a request. Decode directly so duplicate keys cannot collapse.
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err(BerryError::protocol(format!("expected {name} JSON object")));
    }
    serde_json::from_slice(&bytes).map_err(|_| BerryError::protocol(format!("invalid {name} JSON")))
}

impl Request {
    fn dispatch(
        &self,
        context: &Context,
        read_frame: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Dispatch<'_>> {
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
        let action = match &self.action {
            Action::Input { text } => {
                // The live search editor must fit one complete P0 label on readback.
                let edit = TextEdit::new(self.seq.get(), node_id, text)
                    .map_err(|_| BerryError::protocol("invalid TextEdit payload"))?;
                if text.len() > A11Y_LABEL_MAX
                    || text.chars().any(char::is_control)
                    || text.contains(['\u{2028}', '\u{2029}'])
                    || text.contains("SEMDISPATCH")
                    || text.contains("BUISWAP")
                {
                    return Err(BerryError::protocol("invalid single-line input"));
                }
                Dispatch::Input(edit)
            }
            Action::Swipe { direction } => Dispatch::Swipe {
                node_id,
                direction: *direction,
            },
        };

        let bytes = read_frame()?;
        let (header, payload) = bytes
            .split_first_chunk::<8>()
            .ok_or_else(|| BerryError::protocol("missing semantic frame number"))?;
        if u64::from_le_bytes(*header) != self.frame_id.get()
            || sha256_hex(&bytes) != context.frame_sha256
        {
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
        Ok(action)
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

#[cfg(test)]
mod tests;
