//! SEM-A1：runtime-only semantic overlay 与 52B A11yRegion 投影（Wave 10 恢复编译并接入 AI 按需观测面）。
//!
//! 语义树是保留树/a11y/C1/文本侧表的导出面，不是第二焦点、命中或几何权威。
//! 为避免手表 M0 约束下栈/堆预算膨胀，本模块仅做零稳态额外堆分配的纯值/编解码投影：
//! - `SemEntry` 只存 a11y 薄面未含的 overlay 字段（actions/state/value/text_range）；
//! - `A11yRegion`（恰 52B）负责向宿主 CLI（`berry inspect --json`）按需拉取导出。

use crate::desc::{NodeId, TextBuf};

/// 语义 overlay 容量（每页交互控件 v1 帽 8）。
pub const SEM_MAX: usize = 8;
/// a11y 语义记录标签帽（UTF-8 字节数）。
pub const A11Y_LABEL_MAX: usize = 32;
pub const SEM_LABEL_MAX: usize = A11Y_LABEL_MAX;
/// a11y 语义记录帧长（恰 52B）。
pub const A11Y_REGION_LEN: usize = 20 + A11Y_LABEL_MAX;

/// 手表语义旁表的单次记录帽。桌面/手机的 `A11Y_MAX` 不能借用到穿戴路径。
pub const WATCH_SEMANTIC_MAX_RECORDS: usize = 4;
/// 手表语义旁表的线性 wire 帽（4 × 52B）。
pub const WATCH_SEMANTIC_MAX_WIRE_BYTES: usize = WATCH_SEMANTIC_MAX_RECORDS * A11Y_REGION_LEN;
/// 手表双 caller buffer（记录暂存 + wire 输出）的总预算。
/// `A11Y_REGION` 是 `#[repr(C)]` 的 52B，因此 4 条记录 = 416B，留有 96B
/// 余量；第 5 条需要 520B，必须整次失败。
pub const WATCH_SEMANTIC_BUDGET_BYTES: usize = 512;

pub const A11Y_ROLE_NONE: u8 = 0;
pub const A11Y_ROLE_BUTTON: u8 = 1;
pub const A11Y_ROLE_TEXT: u8 = 2;
pub const A11Y_ROLE_IMAGE: u8 = 3;
pub const A11Y_ROLE_TOGGLE: u8 = 4;
pub const A11Y_ROLE_LIST_ITEM: u8 = 5;
pub const A11Y_ROLE_DOCUMENT: u8 = 6;
pub const A11Y_ROLE_GAME_REGION: u8 = 7;

pub const A11Y_ACTION_FOCUS: u8 = 1 << 0;
pub const A11Y_ACTION_ACTIVATE: u8 = 1 << 1;
pub const A11Y_ACTION_ADJUST: u8 = 1 << 2;
pub const A11Y_ACTION_TEXT_EDIT: u8 = 1 << 3;
pub const A11Y_ACTION_KNOWN: u8 =
    A11Y_ACTION_FOCUS | A11Y_ACTION_ACTIVATE | A11Y_ACTION_ADJUST | A11Y_ACTION_TEXT_EDIT;

pub const A11Y_STATE_VISIBLE: u8 = 1 << 0;
pub const A11Y_STATE_FOCUSED: u8 = 1 << 1;
pub const A11Y_STATE_DISABLED: u8 = 1 << 2;
pub const A11Y_STATE_CHECKED: u8 = 1 << 3;
pub const A11Y_STATE_SELECTED: u8 = 1 << 4;
pub const A11Y_STATE_KNOWN: u8 = A11Y_STATE_VISIBLE
    | A11Y_STATE_FOCUSED
    | A11Y_STATE_DISABLED
    | A11Y_STATE_CHECKED
    | A11Y_STATE_SELECTED;

pub const SEM_ACTION_FOCUS: u8 = A11Y_ACTION_FOCUS;
pub const SEM_ACTION_ACTIVATE: u8 = A11Y_ACTION_ACTIVATE;
pub const SEM_ACTION_ADJUST: u8 = A11Y_ACTION_ADJUST;
pub const SEM_ACTION_TEXT_EDIT: u8 = A11Y_ACTION_TEXT_EDIT;
pub const SEM_STATE_DISABLED: u8 = A11Y_STATE_DISABLED;
pub const SEM_STATE_CHECKED: u8 = A11Y_STATE_CHECKED;
pub const SEM_STATE_SELECTED: u8 = A11Y_STATE_SELECTED;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TextSelection {
    pub anchor_cp: u16,
    pub caret_cp: u16,
}

#[inline]
fn utf8_char_count(bytes: &[u8]) -> Option<usize> {
    core::str::from_utf8(bytes).ok().map(|s| s.chars().count())
}

/// runtime-only 语义 overlay。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SemEntry {
    pub node: NodeId,
    pub actions: u8,
    pub state: u8,
    pub value: TextBuf,
    pub text_range: TextSelection,
    pub merge_descendants: bool,
}

impl SemEntry {
    pub fn new(
        node: NodeId,
        actions: u8,
        state: u8,
        value: &[u8],
        anchor_cp: u16,
        caret_cp: u16,
        merge_descendants: bool,
    ) -> Result<Self, crate::UiError> {
        let Some(cp_len) = utf8_char_count(value) else {
            return Err(crate::UiError::NodeBad);
        };
        if actions & !A11Y_ACTION_KNOWN != 0
            || actions & SEM_ACTION_FOCUS != 0
            || state & !(SEM_STATE_DISABLED | SEM_STATE_CHECKED | SEM_STATE_SELECTED) != 0
            || anchor_cp > caret_cp
            || (caret_cp as usize) > cp_len
        {
            return Err(crate::UiError::NodeBad);
        }
        let value = TextBuf::new(value)?;
        let entry = Self {
            node,
            actions,
            state,
            value,
            text_range: TextSelection { anchor_cp, caret_cp },
            merge_descendants,
        };
        entry.validate()?;
        Ok(entry)
    }

    pub fn text_range(&self) -> TextSelection {
        self.text_range
    }

    pub(crate) fn validate(&self) -> Result<(), crate::UiError> {
        let value_len = self.value.len as usize;
        let Some(cp_len) = utf8_char_count(self.value.as_bytes()) else {
            return Err(crate::UiError::NodeBad);
        };
        if self.actions & !A11Y_ACTION_KNOWN != 0
            || self.actions & SEM_ACTION_FOCUS != 0
            || self.state & !(SEM_STATE_DISABLED | SEM_STATE_CHECKED | SEM_STATE_SELECTED) != 0
            || value_len > crate::TEXT_INLINE
            || self.value.bytes[value_len..].iter().any(|&byte| byte != 0)
            || self.text_range.anchor_cp > self.text_range.caret_cp
            || (self.text_range.caret_cp as usize) > cp_len
        {
            return Err(crate::UiError::NodeBad);
        }
        Ok(())
    }
}

/// 扁平语义记录（52B，供按需快照导出）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct A11yRegion {
    pub node_id: u32,
    pub parent_id: u32,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub role: u8,
    pub actions: u8,
    pub state: u8,
    pub label_len: u8,
    pub label: [u8; A11Y_LABEL_MAX],
}

fn a11y_region_valid(region: &A11yRegion) -> bool {
    let len = usize::from(region.label_len);
    !(region.node_id == 0
        || region.parent_id == region.node_id
        || region.w == 0
        || region.h == 0
        || region.role > A11Y_ROLE_GAME_REGION
        || region.actions & !A11Y_ACTION_KNOWN != 0
        || region.state & !A11Y_STATE_KNOWN != 0
        || len > A11Y_LABEL_MAX
        || utf8_char_count(&region.label[..len]).is_none()
        || !region.label[len..].iter().all(|&b| b == 0))
}

#[inline]
fn put16(out: &mut [u8], off: usize, v: u16) {
    out[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

#[inline]
fn put32(out: &mut [u8], off: usize, v: u32) {
    out[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn encode_a11y_region(out: &mut [u8], region: &A11yRegion) -> Option<usize> {
    if !a11y_region_valid(region) {
        return None;
    }
    let m = out.get_mut(..A11Y_REGION_LEN)?;
    write_a11y_region(m, region);
    Some(A11Y_REGION_LEN)
}

fn write_a11y_region(m: &mut [u8], region: &A11yRegion) {
    put32(m, 0, region.node_id);
    put32(m, 4, region.parent_id);
    put16(m, 8, region.x);
    put16(m, 10, region.y);
    put16(m, 12, region.w);
    put16(m, 14, region.h);
    m[16] = region.role;
    m[17] = region.actions;
    m[18] = region.state;
    m[19] = region.label_len;
    let len = usize::from(region.label_len);
    m[20..20 + len].copy_from_slice(&region.label[..len]);
    m[20 + len..].fill(0);
}

/// Error from building a complete, on-demand P0 snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotError {
    Capacity { records: usize, bytes: usize },
    Projection(crate::UiError),
    InvalidRecord,
}

/// 手表按需语义请求的 host 侧授权/电源闸。
///
/// 这不是 wire 或 syscall 扩展：调用方在现有能力会话内构造它，再把自己的
/// scratch/output 切片交给 `Ui::dump_watch_a11y_snapshot`。`screen_off` 为真时
/// 请求在投影前拒绝，避免任何熄屏采样或隐式轮询。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WatchSemanticRequest {
    pub capability_granted: bool,
    pub screen_off: bool,
}

impl WatchSemanticRequest {
    pub const fn new(capability_granted: bool, screen_off: bool) -> Self {
        Self {
            capability_granted,
            screen_off,
        }
    }
}

/// 手表受限投影的失败面。所有失败都发生在写 output 之前。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchSnapshotError {
    CapabilityDenied,
    ScreenOff,
    /// 活语义记录本身超过手表帽；不返回前缀。
    Budget {
        records: usize,
        bytes: usize,
    },
    /// 调用方提供了手机/桌面级切片，拒绝借用更大的缓冲。
    BufferTooLarge {
        scratch_bytes: usize,
        wire_bytes: usize,
    },
    Capacity {
        records: usize,
        bytes: usize,
    },
    Projection(crate::UiError),
    InvalidRecord,
}

pub(crate) fn encode_snapshot(out: &mut [u8], records: &[A11yRegion]) -> Option<usize> {
    let bytes = records.len().checked_mul(A11Y_REGION_LEN)?;
    if out.len() < bytes || !records.iter().all(a11y_region_valid) {
        return None;
    }
    for (dst, record) in out[..bytes].chunks_exact_mut(A11Y_REGION_LEN).zip(records) {
        write_a11y_region(dst, record);
    }
    Some(bytes)
}

pub fn parse_a11y_region(buf: &[u8]) -> Option<A11yRegion> {
    if buf.len() != A11Y_REGION_LEN {
        return None;
    }
    let len = usize::from(buf[19]);
    if len > A11Y_LABEL_MAX || buf[20 + len..].iter().any(|&b| b != 0) {
        return None;
    }
    let mut region = A11yRegion {
        node_id: u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]),
        parent_id: u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]),
        x: u16::from_le_bytes([buf[8], buf[9]]),
        y: u16::from_le_bytes([buf[10], buf[11]]),
        w: u16::from_le_bytes([buf[12], buf[13]]),
        h: u16::from_le_bytes([buf[14], buf[15]]),
        role: buf[16],
        actions: buf[17],
        state: buf[18],
        label_len: buf[19],
        label: [0; A11Y_LABEL_MAX],
    };
    region.label[..len].copy_from_slice(&buf[20..20 + len]);
    a11y_region_valid(&region).then_some(region)
}

pub fn a11y_region_roundtrip(region: &A11yRegion) -> bool {
    let mut wire = [0u8; A11Y_REGION_LEN];
    match encode_a11y_region(&mut wire, region) {
        Some(len) if len == A11Y_REGION_LEN => parse_a11y_region(&wire).as_ref() == Some(region),
        _ => false,
    }
}

const _: () = assert!(SEM_LABEL_MAX == 32);
const _: () = assert!(A11Y_REGION_LEN == 52);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sem_entry_and_a11y_region_roundtrip() {
        let e = SemEntry::new(
            NodeId(7),
            SEM_ACTION_ACTIVATE,
            SEM_STATE_CHECKED,
            b"OK",
            0,
            2,
            false,
        )
        .expect("valid SemEntry");
        assert_eq!(e.text_range(), TextSelection { anchor_cp: 0, caret_cp: 2 });

        let mut label = [0u8; A11Y_LABEL_MAX];
        label[..4].copy_from_slice(b"Save");
        let reg = A11yRegion {
            node_id: 7,
            parent_id: 1,
            x: 10,
            y: 20,
            w: 120,
            h: 44,
            role: A11Y_ROLE_BUTTON,
            actions: A11Y_ACTION_ACTIVATE,
            state: A11Y_STATE_VISIBLE,
            label_len: 4,
            label,
        };
        assert!(a11y_region_roundtrip(&reg));
    }
}
