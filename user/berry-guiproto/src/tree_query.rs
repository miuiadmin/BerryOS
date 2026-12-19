//! 只读 TREE_QUERY v1：独立会话内串行请求，所有整数小端。
//! 仅定义元数据；不向 APP_SVC 注册反向请求，不授予任何权限。
//! 52B P0 流放在调用方独占的带外缓冲，不塞进 256B 消息。
//! 接线方须先核验会话能力和实际映射范围，再提供同一呈现帧的完整快照。

use super::{ST_BAD, ST_OK};

// 本地协议域标识，不占用 WM/present/input 的 op 空间。
const TAG: [u8; 4] = *b"TQ\x01\x00";
pub const REQUEST_LEN: usize = 12;
pub const REPLY_LEN: usize = 32;
pub const RECORD_LEN: usize = 52;
pub const MAX_BYTES: usize = 40 * RECORD_LEN;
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

    /// 畸形或重放请求无应答且不触发采样。输出区长度不可信，先验容量再采样。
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
