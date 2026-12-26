//! Typed BUI1 adapter and guest APP_RELOAD session.
//!
//! This is deliberately a data-only facade: it decodes the eight BUI1
//! component tags emitted by `tools/mkbui.py`, stages a typed tree, and only
//! publishes that tree after a matching APP_RELOAD ACK.  No executable bytes,
//! handles, or capability fields are represented here.

use berry_guiproto::app_reload::{
    encode_app_reload_request, parse_app_reload_ack, AppReloadAck as WireAck,
    AppReloadRequest as WireRequest, AppReloadStatus,
};

pub const BUI_TREE_MAX_NODES: usize = 256;
pub const BUI_LABEL_MAX: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TypedKind {
    Root = 1,
    Column = 2,
    Row = 3,
    Text = 4,
    Button = 5,
    Card = 6,
    Spacer = 7,
    Badge = 8,
}

impl TypedKind {
    fn from_tag(tag: u8) -> Option<Self> {
        Some(match tag {
            1 => Self::Root,
            2 => Self::Column,
            3 => Self::Row,
            4 => Self::Text,
            5 => Self::Button,
            6 => Self::Card,
            7 => Self::Spacer,
            8 => Self::Badge,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedNode {
    pub kind: TypedKind,
    pub label: [u8; BUI_LABEL_MAX],
    pub label_len: u8,
}

impl TypedNode {
    const EMPTY: Self = Self {
        kind: TypedKind::Root,
        label: [0; BUI_LABEL_MAX],
        label_len: 0,
    };
    pub fn label_bytes(&self) -> &[u8] {
        &self.label[..usize::from(self.label_len)]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypedTree {
    pub nodes: [TypedNode; BUI_TREE_MAX_NODES],
    pub len: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeError {
    BadMagic,
    BadVersion,
    BadCount,
    Truncated,
    Trailing,
    UnknownKind,
    LabelTooLong,
    InvalidUtf8,
}

impl TypedTree {
    pub fn decode_bui(blob: &[u8]) -> Result<Self, TreeError> {
        if blob.len() < 8 || &blob[..4] != b"BUI1" {
            return Err(TreeError::BadMagic);
        }
        if u16::from_le_bytes([blob[4], blob[5]]) != 1 {
            return Err(TreeError::BadVersion);
        }
        let count = usize::from(u16::from_le_bytes([blob[6], blob[7]]));
        if count == 0 || count > BUI_TREE_MAX_NODES {
            return Err(TreeError::BadCount);
        }
        let mut nodes = [TypedNode::EMPTY; BUI_TREE_MAX_NODES];
        let mut off = 8usize;
        for node in nodes.iter_mut().take(count) {
            if off.checked_add(3).filter(|n| *n <= blob.len()).is_none() {
                return Err(TreeError::Truncated);
            }
            let kind = TypedKind::from_tag(blob[off]).ok_or(TreeError::UnknownKind)?;
            let len = usize::from(u16::from_le_bytes([blob[off + 1], blob[off + 2]]));
            let end = off
                .checked_add(3)
                .and_then(|n| n.checked_add(len))
                .ok_or(TreeError::Truncated)?;
            if end > blob.len() {
                return Err(TreeError::Truncated);
            }
            if len > BUI_LABEL_MAX {
                return Err(TreeError::LabelTooLong);
            }
            let label = &blob[off + 3..end];
            core::str::from_utf8(label).map_err(|_| TreeError::InvalidUtf8)?;
            node.kind = kind;
            node.label[..len].copy_from_slice(label);
            node.label_len = len as u8;
            off = end;
        }
        if off != blob.len() {
            return Err(TreeError::Trailing);
        }
        Ok(Self { nodes, len: count })
    }

    pub fn node(&self, index: usize) -> Option<&TypedNode> {
        self.nodes.get(index).filter(|_| index < self.len)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReloadError {
    NotDebugRoute,
    Busy,
    Tree(TreeError),
    Encode,
    MalformedAck,
    Rejected(AppReloadStatus),
    AckRequestMismatch,
    StaleGeneration,
}

/// SDK-owned transaction. `prepare` stages a typed tree and wire request;
/// `commit_ack` atomically swaps the typed tree only for an Applied ACK.
pub struct AppReloadSession {
    app_id: [u8; 32],
    app_id_len: u8,
    request_id: u64,
    generation: u64,
    committed_frame: u64,
    active: TypedTree,
    pending: Option<(u64, u64, TypedTree)>,
}

impl AppReloadSession {
    pub fn new(app_id: &[u8]) -> Option<Self> {
        if app_id.is_empty() || app_id.len() > 32 || app_id.iter().any(|b| *b == 0) {
            return None;
        }
        let mut id = [0; 32];
        id[..app_id.len()].copy_from_slice(app_id);
        Some(Self {
            app_id: id,
            app_id_len: app_id.len() as u8,
            request_id: 0,
            generation: 0,
            committed_frame: 0,
            active: TypedTree {
                nodes: [TypedNode::EMPTY; BUI_TREE_MAX_NODES],
                len: 0,
            },
            pending: None,
        })
    }

    pub fn tree(&self) -> &TypedTree {
        &self.active
    }
    pub const fn generation(&self) -> u64 {
        self.generation
    }
    pub const fn committed_frame(&self) -> u64 {
        self.committed_frame
    }
    pub const fn request_id(&self) -> u64 {
        self.request_id
    }

    pub fn prepare(
        &mut self,
        payload: &[u8],
        debuggable: bool,
        debug_gift: bool,
        out: &mut [u8],
    ) -> Result<usize, ReloadError> {
        if !debuggable || !debug_gift {
            return Err(ReloadError::NotDebugRoute);
        }
        if self.pending.is_some() {
            return Err(ReloadError::Busy);
        }
        let tree = TypedTree::decode_bui(payload).map_err(ReloadError::Tree)?;
        let request_id = self.request_id.checked_add(1).ok_or(ReloadError::Encode)?;
        let frame = self
            .committed_frame
            .checked_add(1)
            .ok_or(ReloadError::Encode)?;
        let req = WireRequest {
            request_id,
            expected_generation: self.generation,
            app_id: &self.app_id[..usize::from(self.app_id_len)],
            payload,
        };
        let n = encode_app_reload_request(out, &req).ok_or(ReloadError::Encode)?;
        self.request_id = request_id;
        self.pending = Some((request_id, frame, tree));
        Ok(n)
    }

    pub fn commit_ack(&mut self, wire: &[u8]) -> Result<bool, ReloadError> {
        let ack: WireAck<'_> = parse_app_reload_ack(wire).ok_or(ReloadError::MalformedAck)?;
        let (request_id, frame, tree) = self.pending.take().ok_or(ReloadError::Busy)?;
        if ack.request_id != request_id {
            return Err(ReloadError::AckRequestMismatch);
        }
        if ack.status != AppReloadStatus::Applied {
            return Err(ReloadError::Rejected(ack.status));
        }
        if ack.generation != self.generation.saturating_add(1) {
            return Err(ReloadError::StaleGeneration);
        }
        self.active = tree;
        self.generation = ack.generation;
        self.committed_frame = ack.committed_frame.max(frame);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_guiproto::app_reload::{encode_app_reload_ack, AppReloadAck, AppReloadStatus};

    const BUI: &[u8] = b"BUI1\x01\0\x02\0\x01\0\0\x04\x02\0Hi";

    #[test]
    fn typed_tree_decodes_and_rejects_code_tags() {
        let tree = TypedTree::decode_bui(BUI).unwrap();
        assert_eq!(tree.len, 2);
        assert_eq!(tree.node(1).unwrap().kind, TypedKind::Text);
        assert_eq!(tree.node(1).unwrap().label_bytes(), b"Hi");
        let mut bad = BUI.to_vec();
        bad[8] = 0x80;
        assert_eq!(TypedTree::decode_bui(&bad), Err(TreeError::UnknownKind));
    }

    #[test]
    fn session_keeps_old_tree_on_rejection_and_commits_ack() {
        let mut s = AppReloadSession::new(b"APPDEMO").unwrap();
        let mut req = [0u8; 256];
        let _n = s.prepare(BUI, true, true, &mut req).unwrap();
        let mut ack = [0u8; 64];
        let an = encode_app_reload_ack(
            &mut ack,
            &AppReloadAck {
                request_id: 1,
                status: AppReloadStatus::Rejected,
                generation: 0,
                committed_frame: 0,
                diagnostic: b"bad",
            },
        )
        .unwrap();
        assert_eq!(
            s.commit_ack(&ack[..an]),
            Err(ReloadError::Rejected(AppReloadStatus::Rejected))
        );
        assert_eq!(s.tree().len, 0);
        let n = s.prepare(BUI, true, true, &mut req).unwrap();
        assert!(n > 0 && n <= req.len());
        let an = encode_app_reload_ack(
            &mut ack,
            &AppReloadAck {
                request_id: 2,
                status: AppReloadStatus::Applied,
                generation: 1,
                committed_frame: 1,
                diagnostic: b"ok",
            },
        )
        .unwrap();
        assert_eq!(s.commit_ack(&ack[..an]), Ok(true));
        assert_eq!(s.tree().len, 2);
        assert_eq!(s.generation(), 1);
    }
}
