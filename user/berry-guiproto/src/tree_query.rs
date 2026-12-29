//! TREE_QUERY v1 与独立授权的 SEM-A2 Activate：独立会话内串行请求，所有整数小端。
//! 仅定义元数据；不向 APP_SVC 注册反向请求，不授予任何权限。
//! 52B P0 流放在调用方独占的带外缓冲，不塞进 256B 消息。
//! 接线方须先核验会话能力和实际映射范围，再提供同一呈现帧的完整快照。

pub mod swipe;
mod text_edit;
pub use text_edit::{TextEdit, TEXT_EDIT_FRAME_MAX, TEXT_EDIT_MAX, TEXT_EDIT_MESSAGE_MAX};

use super::{ST_BAD, ST_OK};

// 本地协议域标识，不占用 WM/present/input 的 op 空间。
const TAG: [u8; 4] = *b"TQ\x01\x00";
/// 独立动作域标签；与 TREE_QUERY 读树域严格分离。
const ACTIVATE_TAG: [u8; 4] = *b"TA\x01\x00";
const FOCUS_TAG: [u8; 4] = *b"TF\x01\x00";
const ADJUST_TAG: [u8; 4] = *b"TA2\x01";
pub const ADJUST_LEN: usize = 16;
pub const REQUEST_LEN: usize = 12;
pub const REPLY_LEN: usize = 32;
pub const RECORD_LEN: usize = 52;
pub const MAX_BYTES: usize = 40 * RECORD_LEN;
pub const OP_TREE_QUERY: u8 = 0x01;
pub const OP_SEM_ACTIVATE: u8 = 0x02;
pub const OP_SEM_FOCUS: u8 = 0x03;
pub const OP_SEM_ADJUST: u8 = 0x04;
pub const OP_SEM_TEXT_EDIT: u8 = 0x05;
pub const OP_SEM_SEARCH_FILTER: u8 = 0x06;
pub const OP_SEM_SWIPE: u8 = 0x07;
pub const ST_TOO_SMALL: u8 = super::ST_FULL;

/// 非 UI 客户端校验 P0 线形；不引入 UI 引擎或输出标签内容。
pub fn valid_record(record: &[u8]) -> bool {
    if record.len() != RECORD_LEN { return false; }
    let len = usize::from(record[19]);
    record[..4] != [0; 4] && record[..4] != record[4..8]
        && record[12..14] != [0; 2] && record[14..16] != [0; 2]
        && record[16] <= 7 && record[17] <= 15 && record[18] <= 31
        && len <= 32 && core::str::from_utf8(&record[20..20+len]).is_ok()
        && record[20+len..].iter().all(|&b| b == 0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub seq: u32,
    pub capacity: u32,
}

impl Request {
    fn valid(self) -> bool {
        self.seq != 0 && self.capacity <= MAX_BYTES as u32
    }

    pub fn encode(self) -> Option<[u8; REQUEST_LEN]> {
        if !self.valid() {
            return None;
        }
        let mut out = [0; REQUEST_LEN];
        out[..4].copy_from_slice(&TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8..].copy_from_slice(&self.capacity.to_le_bytes());
        Some(out)
    }

    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() != REQUEST_LEN || raw[..4] != TAG {
            return None;
        }
        let req = Self {
            seq: u32::from_le_bytes(raw[4..8].try_into().ok()?),
            capacity: u32::from_le_bytes(raw[8..].try_into().ok()?),
        };
        req.valid().then_some(req)
    }
}

/// Activate 动作请求：仅携带会话序号和节点身份。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Activate {
    pub seq: u32,
    pub node_id: u32,
}

impl Activate {
    fn valid(self) -> bool {
        self.seq != 0 && self.node_id != 0
    }

    /// 编码为独立 TA 域 12B 请求，所有整数均为小端。
    pub fn encode(self) -> Option<[u8; REQUEST_LEN]> {
        if !self.valid() {
            return None;
        }
        let mut out = [0; REQUEST_LEN];
        out[..4].copy_from_slice(&ACTIVATE_TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8..12].copy_from_slice(&self.node_id.to_le_bytes());
        Some(out)
    }

    /// 严格解析 TA 请求；跨域标签、截断和尾随字节一律拒绝。
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() != REQUEST_LEN || raw[..4] != ACTIVATE_TAG {
            return None;
        }
        let req = Self {
            seq: u32::from_le_bytes(raw[4..8].try_into().ok()?),
            node_id: u32::from_le_bytes(raw[8..12].try_into().ok()?),
        };
        req.valid().then_some(req)
    }

    /// 生成与本请求序号绑定的 32B 动作应答。
    pub fn reply(self, status: ActionStatus) -> [u8; REPLY_LEN] {
        let mut out = [0; REPLY_LEN];
        out[..4].copy_from_slice(&ACTIVATE_TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8] = status as u8;
        out
    }

    /// 严格解析与本请求匹配的动作应答。
    pub fn parse_reply(self, raw: &[u8]) -> Option<ActionStatus> {
        if !self.valid()
            || raw.len() != REPLY_LEN
            || raw[..4] != ACTIVATE_TAG
            || raw[4..8] != self.seq.to_le_bytes()
            || raw[9..].iter().any(|&b| b != 0)
        {
            return None;
        }
        ActionStatus::from_wire(raw[8])
    }
}

/// TA2 调整请求。外层负责拆分并验证帧后的 64B 签名。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Adjust {
    pub seq: u32,
    pub node_id: u32,
    pub delta: i32,
}

impl Adjust {
    fn valid(self) -> bool {
        self.seq != 0 && self.node_id != 0 && self.delta != 0
    }

    fn frame(self) -> [u8; ADJUST_LEN] {
        let mut out = [0; ADJUST_LEN];
        out[..4].copy_from_slice(&ADJUST_TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8..12].copy_from_slice(&self.node_id.to_le_bytes());
        out[12..].copy_from_slice(&self.delta.to_le_bytes());
        out
    }

    pub fn encode(self) -> Option<[u8; ADJUST_LEN]> {
        self.valid().then(|| self.frame())
    }

    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() != ADJUST_LEN || raw[..4] != ADJUST_TAG {
            return None;
        }
        let req = Self {
            seq: u32::from_le_bytes(raw[4..8].try_into().ok()?),
            node_id: u32::from_le_bytes(raw[8..12].try_into().ok()?),
            delta: i32::from_le_bytes(raw[12..].try_into().ok()?),
        };
        req.valid().then_some(req)
    }

    /// 签名消息绑定页面和完整请求；请求有效性由 encode/parse 检查。
    pub fn message(self, page: u8) -> [u8; 32] {
        let mut out = [0; 32];
        out[..15].copy_from_slice(b"BerryAdjust-v1:");
        out[15] = page;
        out[16..].copy_from_slice(&self.frame());
        out
    }

    pub fn reply(self, status: ActionStatus) -> [u8; REPLY_LEN] {
        let mut out = [0; REPLY_LEN];
        out[..4].copy_from_slice(&ADJUST_TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8] = status as u8;
        out
    }

    pub fn parse_reply(self, raw: &[u8]) -> Option<ActionStatus> {
        if !self.valid()
            || raw.len() != REPLY_LEN
            || raw[..4] != ADJUST_TAG
            || raw[4..8] != self.seq.to_le_bytes()
            || raw[9..].iter().any(|&b| b != 0)
        {
            return None;
        }
        match raw[8] {
            7 => Some(ActionStatus::NotAdjustable),
            8 => Some(ActionStatus::SignatureRequired),
            value => ActionStatus::from_wire(value),
        }
    }
}

/// 动作派发结果；各域分别校验允许的状态码。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ActionStatus {
    Ok,
    NoSuchNode,
    NotActivate,
    NotVisible,
    Disabled,
    Unsupported,
    NotFocusable,
    NotAdjustable = 7,
    SignatureRequired = 8,
    NotEditable = 9,
    TextTooLong = 10,
}

impl ActionStatus {
    fn from_wire(value: u8) -> Option<Self> {
        Some(match value {
            0 => Self::Ok,
            1 => Self::NoSuchNode,
            2 => Self::NotActivate,
            3 => Self::NotVisible,
            4 => Self::Disabled,
            5 => Self::Unsupported,
            _ => return None,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    Snapshot {
        frame_seq: u64,
        tree_seq: u64,
        bytes: usize,
    },
    TooSmall {
        required: usize,
    },
    Bad,
}

/// 仅成功帧发布可读字节。错误帧不含帧号或树号；所需大小独立于有效长度。
pub fn parse_reply(req: Request, raw: &[u8]) -> Option<Reply> {
    if !req.valid()
        || raw.len() != REPLY_LEN
        || raw[..4] != TAG
        || raw[4..8] != req.seq.to_le_bytes()
        || raw[9..12] != [0; 3]
    {
        return None;
    }
    let bytes = u16::from_le_bytes(raw[12..14].try_into().ok()?) as usize;
    let required = u16::from_le_bytes(raw[14..16].try_into().ok()?) as usize;
    let frame_seq = u64::from_le_bytes(raw[16..24].try_into().ok()?);
    let tree_seq = u64::from_le_bytes(raw[24..].try_into().ok()?);
    let empty = bytes == 0 && frame_seq == 0 && tree_seq == 0;
    match raw[8] {
        ST_OK
            if required == 0
                && bytes <= req.capacity as usize
                && bytes % RECORD_LEN == 0
                && frame_seq != 0
                && tree_seq != 0 =>
        {
            Some(Reply::Snapshot {
                frame_seq,
                tree_seq,
                bytes,
            })
        }
        ST_TOO_SMALL
            if empty
                && required > req.capacity as usize
                && required <= MAX_BYTES
                && required % RECORD_LEN == 0 =>
        {
            Some(Reply::TooSmall { required })
        }
        ST_BAD if empty && required == 0 => Some(Reply::Bad),
        _ => None,
    }
}

/// 每条已授权会话各持一份。请求号严格递增（含失败请求）；仅成功提交才递增树号。
#[derive(Clone, Default)]
pub struct Session {
    last_request: u32,
    last_frame: u64,
    tree_seq: u64,
}

impl Session {
    /// 请求呈现前先做无副作用的准入检查；answer 仍会复验。
    pub fn accepts(&self, raw: &[u8]) -> bool {
        Request::parse(raw).is_some_and(|req| req.seq > self.last_request)
    }

    /// 消费一次 TA Activate 请求。序号先登记再返回动作，防止派发期间重放；
    /// 尚未成功读树时也消费新序号，但不返回动作。
    pub fn take_activate(&mut self, raw: &[u8]) -> Option<Activate> {
        let req = Activate::parse(raw)?;
        if req.seq <= self.last_request {
            return None;
        }
        self.last_request = req.seq;
        (self.tree_seq != 0).then_some(req)
    }

    pub fn take_focus(&mut self, raw: &[u8]) -> Option<Focus> {
        let req = Focus::parse(raw)?;
        if req.seq <= self.last_request { return None; }
        self.last_request = req.seq;
        (self.tree_seq != 0).then_some(req)
    }

    /// 仅消费格式正确的新序号；成功查询之前不派发调整。
    pub fn take_adjust(&mut self, raw: &[u8]) -> Option<Adjust> {
        let req = Adjust::parse(raw)?;
        if req.seq <= self.last_request {
            return None;
        }
        self.last_request = req.seq;
        (self.tree_seq != 0).then_some(req)
    }

    /// 回调须返回完整、已编码 P0 流；记录语义校验由 berry-ui::sem 单源负责。
    pub fn answer<'a>(
        &mut self,
        raw: &[u8],
        out: &mut [u8],
        sample: impl FnOnce() -> Option<(u64, &'a [u8])>,
    ) -> Option<[u8; REPLY_LEN]> {
        let req = Request::parse(raw)?;
        if req.seq <= self.last_request {
            return None;
        }
        self.last_request = req.seq;
        let mut rep = [0; REPLY_LEN];
        rep[..8].copy_from_slice(&raw[..8]);
        rep[8] = ST_BAD;
        if out.len() < req.capacity as usize {
            return Some(rep);
        }
        let Some((frame, data)) = sample() else {
            return Some(rep);
        };
        if frame == 0
            || frame < self.last_frame
            || data.len() > MAX_BYTES
            || data.len() % RECORD_LEN != 0
        {
            return Some(rep);
        }
        let size = (data.len() as u16).to_le_bytes();
        if data.len() > req.capacity as usize {
            rep[8] = ST_TOO_SMALL;
            rep[14..16].copy_from_slice(&size);
            return Some(rep);
        }
        let Some(next) = self.tree_seq.checked_add(1) else {
            return Some(rep);
        };
        out[..data.len()].copy_from_slice(data);
        self.last_frame = frame;
        self.tree_seq = next;
        rep[8] = ST_OK;
        rep[12..14].copy_from_slice(&size);
        rep[16..24].copy_from_slice(&frame.to_le_bytes());
        rep[24..].copy_from_slice(&next.to_le_bytes());
        Some(rep)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjust_frame_and_message_binding() {
        let req = Adjust { seq: 1, node_id: 2, delta: -2 };
        let raw = req.encode().unwrap();
        assert_eq!(raw, [84, 65, 50, 1, 1, 0, 0, 0, 2, 0, 0, 0, 254, 255, 255, 255]);
        assert_eq!(Adjust::parse(&raw), Some(req));
        let msg = req.message(3);
        assert_eq!(&msg[..16], b"BerryAdjust-v1:\x03");
        assert_eq!(&msg[16..], &raw);
        assert_ne!(msg, req.message(4));
        for n in 0..ADJUST_LEN {
            assert_eq!(Adjust::parse(&raw[..n]), None);
            let mut bad = raw;
            bad[n] ^= 0x80;
            if n < 4 {
                assert_eq!(Adjust::parse(&bad), None);
            } else {
                assert_ne!(Adjust::parse(&bad).unwrap().message(3), msg);
            }
        }
        assert_eq!(Adjust::parse(&[raw.as_slice(), &[0; 64]].concat()), None);
        for bad in [Adjust { seq: 0, ..req }, Adjust { node_id: 0, ..req }, Adjust { delta: 0, ..req }] {
            assert_eq!(bad.encode(), None);
            assert_eq!(Adjust::parse(&bad.frame()), None);
        }
        for delta in [i32::MIN, 1, i32::MAX] {
            let next = Adjust { delta, ..req };
            assert_eq!(Adjust::parse(&next.encode().unwrap()), Some(next));
        }
    }

    #[test]
    fn adjust_reply_domain_and_mutations() {
        let req = Adjust { seq: 1, node_id: 2, delta: 1 };
        let ta = Activate { seq: 1, node_id: 2 };
        let tf = Focus { seq: 1, node_id: 2 };
        for (code, status) in [(7, ActionStatus::NotAdjustable), (8, ActionStatus::SignatureRequired)] {
            let rep = req.reply(status);
            assert_eq!(rep[..9], [84, 65, 50, 1, 1, 0, 0, 0, code]);
            assert_eq!(req.parse_reply(&rep), Some(status));
            assert_eq!(ta.parse_reply(&ta.reply(status)), None);
            assert_eq!(tf.parse_reply(&tf.reply(status)), None);
            for i in 0..REPLY_LEN {
                assert_eq!(req.parse_reply(&rep[..i]), None);
                let mut bad = rep;
                bad[i] ^= 0x80;
                assert_eq!(req.parse_reply(&bad), None);
            }
            assert_eq!(req.parse_reply(&[rep.as_slice(), &[0]].concat()), None);
        }
        assert_eq!(req.parse_reply(&req.reply(ActionStatus::Ok)), Some(ActionStatus::Ok));
        assert_eq!(req.parse_reply(&ta.reply(ActionStatus::Ok)), None);
        assert_eq!(req.parse_reply(&tf.reply(ActionStatus::Ok)), None);
    }

    #[test]
    fn adjust_requires_snapshot_and_shares_replay_guard() {
        let mut s = Session::default();
        let query = |seq| Request { seq, capacity: 0 }.encode().unwrap();
        let req = Adjust { seq: 2, node_id: 7, delta: -1 };
        s.answer(&query(1), &mut [], || None).unwrap();
        assert_eq!(s.take_adjust(&req.encode().unwrap()), None);
        assert!(!s.accepts(&query(2)));
        s.answer(&query(3), &mut [], || Some((1, &[]))).unwrap();
        assert_eq!(s.take_adjust(&req.encode().unwrap()), None);
        let next = Adjust { seq: 4, ..req };
        let raw = next.encode().unwrap();
        assert_eq!(s.take_adjust(&Adjust { delta: 0, ..next }.frame()), None);
        assert_eq!(s.take_adjust(&raw), Some(next));
        assert_eq!(s.take_adjust(&raw), None);
        assert!(!s.accepts(&query(4)));
        assert_eq!(s.take_activate(&Activate { seq: 4, node_id: 7 }.encode().unwrap()), None);
        let focus = Focus { seq: 5, node_id: 7 };
        assert_eq!(s.take_focus(&focus.encode().unwrap()), Some(focus));
        assert_eq!(s.take_adjust(&Adjust { seq: 5, ..req }.encode().unwrap()), None);
    }

    #[test]
    fn activate_wire_strict_and_statuses() {
        let req = Activate { seq: 0x0102_0304, node_id: 0xa0b0_c0d0 };
        let raw = req.encode().unwrap();
        assert_eq!(raw, [b'T', b'A', 1, 0, 4, 3, 2, 1, 0xd0, 0xc0, 0xb0, 0xa0]);
        assert_eq!(Activate::parse(&raw), Some(req));
        for n in 0..REQUEST_LEN {
            assert_eq!(Activate::parse(&raw[..n]), None);
        }
        assert_eq!(Activate::parse(&[raw.as_slice(), &[0]].concat()), None);
        let mut cross = raw;
        cross[..4].copy_from_slice(&TAG);
        assert_eq!(Activate::parse(&cross), None);
        assert_eq!(Activate { seq: 0, ..req }.encode(), None);
        assert_eq!(Activate { node_id: 0, ..req }.encode(), None);

        let rep = req.reply(ActionStatus::NotActivate);
        assert_eq!(rep[..9], [b'T', b'A', 1, 0, 4, 3, 2, 1, 2]);
        assert_eq!(req.parse_reply(&rep), Some(ActionStatus::NotActivate));
        for n in 0..REPLY_LEN {
            assert_eq!(req.parse_reply(&rep[..n]), None);
        }
        let mut bad = rep;
        bad[0] = b'Q';
        assert_eq!(req.parse_reply(&bad), None);
        let mut bad = rep;
        bad[9] = 1;
        assert_eq!(req.parse_reply(&bad), None);
        let mut bad = rep;
        bad[8] = 0xff;
        assert_eq!(req.parse_reply(&bad), None);
        let mut bad = rep;
        bad[4] ^= 1;
        assert_eq!(req.parse_reply(&bad), None);
    }

    #[test]
    fn activate_consumes_seq_only_after_tree_read_and_rejects_replay() {
        let activate = Activate { seq: 1, node_id: 7 };
        let mut session = Session::default();
        assert_eq!(session.take_activate(&activate.encode().unwrap()), None);
        // 未读树时序号已消费，原请求重放不能再次派发。
        assert_eq!(session.take_activate(&activate.encode().unwrap()), None);

        let tree = Request { seq: 2, capacity: RECORD_LEN as u32 };
        let mut out = [0; RECORD_LEN];
        let rep = session
            .answer(&tree.encode().unwrap(), &mut out, || Some((1, &[9; RECORD_LEN])))
            .unwrap();
        assert_eq!(parse_reply(tree, &rep), Some(Reply::Snapshot { frame_seq: 1, tree_seq: 1, bytes: RECORD_LEN }));

        let activate = Activate { seq: 3, node_id: 7 };
        assert_eq!(session.take_activate(&activate.encode().unwrap()), Some(activate));
        assert_eq!(session.take_activate(&activate.encode().unwrap()), None);

        // TREE_QUERY 请求不能冒充 TA；非 Activate 标签也不会消费序号。
        let other = Request { seq: 4, capacity: 0 }.encode().unwrap();
        assert_eq!(session.take_activate(&other), None);
        let next = Activate { seq: 4, node_id: 7 };
        assert_eq!(session.take_activate(&next.encode().unwrap()), Some(next));
    }

    #[test]
    fn wire_golden_and_no_sample_on_invalid_input() {
        let req = Request {
            seq: 0x01020304,
            capacity: 52,
        };
        let raw = req.encode().unwrap();
        assert_eq!(raw, [84, 81, 1, 0, 4, 3, 2, 1, 52, 0, 0, 0]);
        let mut session = Session::default();
        let mut dst = [0xa5; 52];
        for n in 0..REQUEST_LEN {
            assert_eq!(Request::parse(&raw[..n]), None);
        }
        assert_eq!(Request::parse(&[raw.as_slice(), &[0]].concat()), None);
        for (idx, value) in [(0, 0), (1, 0), (2, 2), (3, 1), (11, 1)] {
            let mut bad = raw;
            bad[idx] = value;
            assert_eq!(session.answer(&bad, &mut dst, || panic!()), None);
        }
        assert_eq!(Request { seq: 0, ..req }.encode(), None);
        assert_eq!(
            Request {
                capacity: MAX_BYTES as u32 + 1,
                ..req
            }
            .encode(),
            None
        );
        let rep = session
            .answer(&raw, &mut dst, || Some((2, &[7; 52])))
            .unwrap();
        assert_eq!(
            rep,
            [
                84, 81, 1, 0, 4, 3, 2, 1, 0, 0, 0, 0, 52, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0,
                0, 0, 0, 0, 0
            ]
        );
        for n in 0..REPLY_LEN {
            assert_eq!(parse_reply(req, &rep[..n]), None);
        }
        assert_eq!(parse_reply(req, &[rep.as_slice(), &[0]].concat()), None);
        for i in [0, 1, 2, 3, 4, 8, 9, 10, 11, 12, 13, 14, 15, 16, 24] {
            let mut bad = rep;
            bad[i] = if i == 12 {
                51
            } else if i == 8 {
                255
            } else if i == 16 || i == 24 {
                0
            } else {
                rep[i] ^ 1
            };
            assert_eq!(parse_reply(req, &bad), None, "byte {i}");
        }
        for seq in [req.seq, 1] {
            let stale = Request { seq, ..req }.encode().unwrap();
            assert_eq!(session.answer(&stale, &mut dst, || panic!()), None);
        }
    }

    #[test]
    fn no_partial_output_on_buffer_mismatch_projection_error_or_exhaustion() {
        let mut s = Session {
            last_frame: 5,
            ..Session::default()
        };
        let mut dst = [0xa5; MAX_BYTES];
        for seq in 1..=6 {
            let req = Request {
                seq,
                capacity: MAX_BYTES as u32,
            };
            let raw = req.encode().unwrap();
            let rep = match seq {
                1 => s.answer(&raw, &mut dst[..1], || panic!()),
                2 => s.answer(&raw, &mut dst, || None),
                3 => s.answer(&raw, &mut dst, || Some((4, &[1; 52]))),
                4 => s.answer(&raw, &mut dst, || Some((6, &[1; 51]))),
                5 => s.answer(&raw, &mut dst, || Some((6, &[1; MAX_BYTES + 52]))),
                _ => {
                    s.tree_seq = u64::MAX;
                    s.answer(&raw, &mut dst, || Some((6, &[1; 52])))
                }
            }
            .unwrap();
            assert_eq!(parse_reply(req, &rep), Some(Reply::Bad));
            assert_eq!(dst, [0xa5; MAX_BYTES]);
            assert_eq!(s.last_frame, 5);
        }
    }

    #[test]
    fn focus_not_focusable_round_trips_only_on_a_matching_focus_reply() {
        let req = Focus { seq: 8, node_id: 42 };
        let reply = req.reply(ActionStatus::NotFocusable);
        assert_eq!(reply[8], 6);
        assert_eq!(req.parse_reply(&reply), Some(ActionStatus::NotFocusable));
        assert_eq!(req.parse_reply(&req.reply(ActionStatus::Ok)), Some(ActionStatus::Ok));

        let activate = Activate { seq: req.seq, node_id: req.node_id };
        assert_eq!(activate.parse_reply(&reply), None);
        let other = activate.reply(ActionStatus::NotFocusable);
        assert_eq!(activate.parse_reply(&other), None);
        assert_eq!(req.parse_reply(&other), None);
        assert_eq!(Focus { seq: 9, ..req }.parse_reply(&reply), None);
        for n in 0..REPLY_LEN {
            assert_eq!(req.parse_reply(&reply[..n]), None);
        }
        for i in 9..REPLY_LEN {
            let mut bad = reply;
            bad[i] = 1;
            assert_eq!(req.parse_reply(&bad), None);
        }
        for code in 7..=u8::MAX {
            let mut bad = reply;
            bad[8] = code;
            assert_eq!(req.parse_reply(&bad), None);
        }
    }

    #[test]
    fn zero_capacity_probe_and_maximum_snapshot() {
        let mut s = Session::default();
        let mut dst = [0xa5; MAX_BYTES];
        let probe = Request {
            seq: 1,
            capacity: 0,
        };
        let rep = s
            .answer(&probe.encode().unwrap(), &mut dst, || {
                Some((1, &[1; MAX_BYTES]))
            })
            .unwrap();
        assert_eq!(
            parse_reply(probe, &rep),
            Some(Reply::TooSmall {
                required: MAX_BYTES
            })
        );
        for i in [12, 14, 16, 24] {
            let mut bad = rep;
            bad[i] ^= 1;
            assert_eq!(parse_reply(probe, &bad), None);
        }
        assert_eq!(dst, [0xa5; MAX_BYTES]);
        let req = Request {
            seq: u32::MAX,
            capacity: MAX_BYTES as u32,
        };
        let rep = s
            .answer(&req.encode().unwrap(), &mut dst, || {
                Some((1, &[1; MAX_BYTES]))
            })
            .unwrap();
        assert_eq!(
            parse_reply(req, &rep),
            Some(Reply::Snapshot {
                frame_seq: 1,
                tree_seq: 1,
                bytes: MAX_BYTES
            })
        );
        assert_eq!(dst, [1; MAX_BYTES]);
        assert_eq!(
            s.answer(&probe.encode().unwrap(), &mut dst, || panic!()),
            None
        );
    }
}

/// SEM-A2 Focus 请求，与 Activate 共享严格串行会话但使用独立标签。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Focus { pub seq: u32, pub node_id: u32 }
impl Focus {
    fn valid(self) -> bool { self.seq != 0 && self.node_id != 0 }
    pub fn encode(self) -> Option<[u8; REQUEST_LEN]> { if !self.valid(){return None} let mut o=[0;REQUEST_LEN];o[..4].copy_from_slice(&FOCUS_TAG);o[4..8].copy_from_slice(&self.seq.to_le_bytes());o[8..12].copy_from_slice(&self.node_id.to_le_bytes());Some(o) }
    pub fn parse(raw:&[u8])->Option<Self>{if raw.len()!=REQUEST_LEN||raw[..4]!=FOCUS_TAG{return None} let r=Self{seq:u32::from_le_bytes(raw[4..8].try_into().ok()?),node_id:u32::from_le_bytes(raw[8..12].try_into().ok()?)};r.valid().then_some(r)}
    pub fn reply(self,status:ActionStatus)->[u8;REPLY_LEN]{let mut o=[0;REPLY_LEN];o[..4].copy_from_slice(&FOCUS_TAG);o[4..8].copy_from_slice(&self.seq.to_le_bytes());o[8]=status as u8;o}

    pub fn parse_reply(self, raw: &[u8]) -> Option<ActionStatus> {
        if !self.valid()
            || raw.len() != REPLY_LEN
            || raw[..4] != FOCUS_TAG
            || raw[4..8] != self.seq.to_le_bytes()
            || raw[9..].iter().any(|&b| b != 0)
        {
            return None;
        }
        // NotFocusable is specific to TF. Do not extend Activate's status set.
        match raw[8] {
            6 => Some(ActionStatus::NotFocusable),
            value => ActionStatus::from_wire(value),
        }
    }
}
