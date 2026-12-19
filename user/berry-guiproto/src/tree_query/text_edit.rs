//! SEM-A2 TE v1：单次提交非空 UTF-8，长度按字节计；独立伴签不计入长度。
use super::{ActionStatus, Session, REPLY_LEN};

const TAG: [u8; 4] = *b"TE\x01\x00";
const HEADER: usize = 14;
pub const TEXT_EDIT_MAX: usize = 128;
pub const TEXT_EDIT_FRAME_MAX: usize = HEADER + TEXT_EDIT_MAX;
const DOMAIN: &[u8] = b"BerryTextEdit-v1:";

pub const TEXT_EDIT_MESSAGE_MAX: usize = DOMAIN.len() + 1 + TEXT_EDIT_FRAME_MAX;

/// 不派生 Debug，以免错误日志泄露文本。仅可由校验过的构造器生成。
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct TextEdit<'a> {
    seq: u32,
    node_id: u32,
    text: &'a str,
}

impl<'a> TextEdit<'a> {
    pub fn new(seq: u32, node_id: u32, text: &'a str) -> Result<Self, ActionStatus> {
        if text.len() > TEXT_EDIT_MAX {
            return Err(ActionStatus::TextTooLong);
        }
        if seq == 0 || node_id == 0 || text.is_empty() || text.contains('\0') {
            return Err(ActionStatus::Unsupported);
        }
        Ok(Self { seq, node_id, text })
    }

    pub fn seq(self) -> u32 {
        self.seq
    }
    pub fn node_id(self) -> u32 {
        self.node_id
    }
    pub fn text(self) -> &'a str {
        self.text
    }

    pub fn encode(self, out: &mut [u8; TEXT_EDIT_FRAME_MAX]) -> &[u8] {
        self.write_frame(out)
    }

    fn write_frame(self, out: &mut [u8]) -> &[u8] {
        out[..4].copy_from_slice(&TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8..12].copy_from_slice(&self.node_id.to_le_bytes());
        out[12..14].copy_from_slice(&(self.text.len() as u16).to_le_bytes());
        let end = HEADER + self.text.len();
        out[HEADER..end].copy_from_slice(self.text.as_bytes());
        &out[..end]
    }

    pub fn parse(raw: &'a [u8]) -> Option<Self> {
        if !(HEADER + 1..=TEXT_EDIT_FRAME_MAX).contains(&raw.len()) || raw[..4] != TAG {
            return None;
        }
        let len = u16::from_le_bytes(raw[12..14].try_into().ok()?);
        if usize::from(len) != raw.len() - HEADER {
            return None;
        }
        Self::new(
            u32::from_le_bytes(raw[4..8].try_into().ok()?),
            u32::from_le_bytes(raw[8..12].try_into().ok()?),
            core::str::from_utf8(&raw[HEADER..]).ok()?,
        )
        .ok()
    }

    /// 签名原文 = 域前缀 || 当前页 || 规范帧全文；不做 Unicode 归一化或截断。
    pub fn message(self, page: u8, out: &mut [u8; TEXT_EDIT_MESSAGE_MAX]) -> &[u8] {
        const START: usize = DOMAIN.len() + 1;
        out[..DOMAIN.len()].copy_from_slice(DOMAIN);
        out[DOMAIN.len()] = page;
        let frame = self.write_frame(&mut out[START..]);
        let end = START + frame.len();
        &out[..end]
    }

    pub fn reply(self, status: ActionStatus) -> Option<[u8; REPLY_LEN]> {
        decode_status(status as u8)?;
        let mut out = [0; REPLY_LEN];
        out[..4].copy_from_slice(&TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8] = status as u8;
        Some(out)
    }

    pub fn parse_reply(self, raw: &[u8]) -> Option<ActionStatus> {
        if raw.len() != REPLY_LEN
            || raw[..4] != TAG
            || raw[4..8] != self.seq.to_le_bytes()
            || raw[9..].iter().any(|&v| v != 0)
        {
            return None;
        }
        decode_status(raw[8])
    }
}

fn decode_status(code: u8) -> Option<ActionStatus> {
    use ActionStatus::*;
    Some(match code {
        0 => Ok,
        1 => NoSuchNode,
        3 => NotVisible,
        4 => Disabled,
        5 => Unsupported,
        8 => SignatureRequired,
        9 => NotEditable,
        10 => TextTooLong,
        _ => return None,
    })
}

impl Session {
    /// 与查询和其他动作共用水位；接收不等于授权，验签仍须独立执行。
    pub fn take_text_edit<'a>(&mut self, raw: &'a [u8]) -> Option<TextEdit<'a>> {
        let req = TextEdit::parse(raw)?;
        if req.seq <= self.last_request {
            return None;
        }
        self.last_request = req.seq;
        (self.tree_seq != 0).then_some(req)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Adjust, Request};
    use super::*;

    #[test]
    fn wire_exact_utf8_and_mutations() {
        let req = TextEdit::new(0x12345678, 0xabcdef01, "文").unwrap();
        let mut buf = [0xaa; TEXT_EDIT_FRAME_MAX];
        let raw = req.encode(&mut buf);
        assert_eq!(
            raw,
            b"TE\x01\x00\x78\x56\x34\x12\x01\xef\xcd\xab\x03\0\xe6\x96\x87"
        );
        assert!(TextEdit::parse(raw) == Some(req));
        for n in 0..raw.len() {
            assert!(TextEdit::parse(&raw[..n]).is_none());
        }
        for i in [0, 1, 2, 3, 12, 13, 14] {
            let mut bad = raw.to_vec();
            bad[i] = 0xff;
            assert!(TextEdit::parse(&bad).is_none());
        }
        for field in [4..8, 8..12, 14..17] {
            let mut bad = raw.to_vec();
            bad[field].fill(0);
            assert!(TextEdit::parse(&bad).is_none());
        }
        let mut bad = raw.to_vec();
        bad.push(0);
        assert!(TextEdit::parse(&bad).is_none());
        for text in ["", "a\0b"] {
            assert!(TextEdit::new(1, 1, text).is_err());
        }
        let max = "é".repeat(64);
        let mut full = TextEdit::new(u32::MAX, 1, &max)
            .unwrap()
            .encode(&mut buf)
            .to_vec();
        assert_eq!(TextEdit::parse(&full).unwrap().text(), max);
        full[12] += 1;
        full.push(b'a');
        assert!(TextEdit::parse(&full).is_none());
        assert_eq!(
            TextEdit::new(1, 1, &(max + "a")).err(),
            Some(ActionStatus::TextTooLong)
        );
    }

    #[test]
    fn reply_domain_and_padding() {
        let req = TextEdit::new(1, 1, "a").unwrap();
        for status in [
            ActionStatus::Ok,
            ActionStatus::NotEditable,
            ActionStatus::TextTooLong,
            ActionStatus::SignatureRequired,
        ] {
            let mut raw = req.reply(status).unwrap();
            assert_eq!(req.parse_reply(&raw), Some(status));
            assert!(req.parse_reply(&raw[..31]).is_none());
            for i in [0, 4, 8, 9, 31] {
                let mut bad = raw;
                bad[i] = 255;
                assert!(req.parse_reply(&bad).is_none());
            }
            raw[8] = 7;
            assert!(req.parse_reply(&raw).is_none());
        }
        assert!(req.reply(ActionStatus::NotActivate).is_none());
    }

    #[test]
    fn session_watermark_shared() {
        let mut s = Session::default();
        let mut buf = [0; TEXT_EDIT_FRAME_MAX];
        let raw = TextEdit::new(1, 2, "x").unwrap().encode(&mut buf);
        assert!(s.take_text_edit(raw).is_none());
        let read = |seq| Request { seq, capacity: 0 }.encode().unwrap();
        assert!(!s.accepts(&read(1)));
        s.answer(&read(2), &mut [], || Some((1, &[]))).unwrap();
        let raw = TextEdit::new(3, 2, "x").unwrap().encode(&mut buf);
        assert!(s.take_text_edit(&raw[..14]).is_none());
        assert_eq!(s.take_text_edit(raw).unwrap().node_id(), 2);
        assert!(s.take_text_edit(raw).is_none());
        assert!(s
            .take_adjust(
                &Adjust {
                    seq: 3,
                    node_id: 2,
                    delta: 1
                }
                .encode()
                .unwrap()
            )
            .is_none());
    }
}
