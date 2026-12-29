//! Signed TS v1. The envelope authenticates even out-of-range motion, so a
//! client can distinguish a signed rejection from a lost message. Only a
//! checked `Motion` may enter the gesture recognizer. No P0 action bit.
use super::{Session, OP_SEM_SWIPE, REPLY_LEN};

const TAG: [u8; 4] = *b"TS\x01\x00";
const DOMAIN: &[u8] = b"BerrySwipe-v1:";
pub const FRAME_LEN: usize = 60;
pub const SIGNED_LEN: usize = FRAME_LEN + 64;
const _: () = assert!(SIGNED_LEN <= 256);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Direction {
    Left = 1,
    Right = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Motion {
    direction: Direction,
    distance: u16,
    duration_ms: u16,
}

impl Motion {
    pub fn new(direction: Direction, distance: u16, duration_ms: u16) -> Option<Self> {
        ((550..=750).contains(&distance) && (48..=180).contains(&duration_ms)).then_some(Self {
            direction,
            distance,
            duration_ms,
        })
    }

    pub fn direction(self) -> Direction {
        self.direction
    }
    pub fn permille(self) -> u16 {
        self.distance
    }
    pub fn duration_ms(self) -> u16 {
        self.duration_ms
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Swipe {
    pub seq: u32,
    pub node_id: u32,
    pub frame_id: u64,
    /// SHA-256(LE64(frame_id) || all P0 bytes), as in semantic-action.
    pub frame_sha256: [u8; 32],
    pub direction: Direction,
    pub distance_permille: u16,
    pub duration_ms: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Status {
    Ok = 0,
    NoSuchNode = 1,
    Unsupported = 5,
    SignatureRequired = 8,
    StaleFrame = 11,
    MotionOutOfRange = 12,
}

impl Swipe {
    pub fn motion(self) -> Option<Motion> {
        Motion::new(self.direction, self.distance_permille, self.duration_ms)
    }

    fn frame(self) -> [u8; FRAME_LEN] {
        let mut out = [0; FRAME_LEN];
        out[..4].copy_from_slice(&TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8..12].copy_from_slice(&self.node_id.to_le_bytes());
        out[12..20].copy_from_slice(&self.frame_id.to_le_bytes());
        out[20..52].copy_from_slice(&self.frame_sha256);
        out[52] = OP_SEM_SWIPE;
        out[53] = self.direction as u8;
        out[54..56].copy_from_slice(&self.distance_permille.to_le_bytes());
        out[56..58].copy_from_slice(&self.duration_ms.to_le_bytes());
        out
    }

    pub fn encode(self) -> Option<[u8; FRAME_LEN]> {
        self.motion()?;
        (self.seq != 0 && self.node_id != 0 && self.frame_id != 0).then(|| self.frame())
    }

    /// Structural decoder only. Check signature before interpreting `motion()`.
    pub fn parse(raw: &[u8]) -> Option<Self> {
        if raw.len() != FRAME_LEN
            || raw[..4] != TAG
            || raw[52] != OP_SEM_SWIPE
            || raw[58..] != [0; 2]
        {
            return None;
        }
        let req = Self {
            seq: u32::from_le_bytes(raw[4..8].try_into().ok()?),
            node_id: u32::from_le_bytes(raw[8..12].try_into().ok()?),
            frame_id: u64::from_le_bytes(raw[12..20].try_into().ok()?),
            frame_sha256: raw[20..52].try_into().ok()?,
            direction: match raw[53] {
                1 => Direction::Left,
                2 => Direction::Right,
                _ => return None,
            },
            distance_permille: u16::from_le_bytes(raw[54..56].try_into().ok()?),
            duration_ms: u16::from_le_bytes(raw[56..58].try_into().ok()?),
        };
        (req.seq != 0 && req.node_id != 0 && req.frame_id != 0).then_some(req)
    }

    pub fn message(self, page: u8) -> [u8; DOMAIN.len() + 1 + FRAME_LEN] {
        let mut msg = [0; DOMAIN.len() + 1 + FRAME_LEN];
        msg[..DOMAIN.len()].copy_from_slice(DOMAIN);
        msg[DOMAIN.len()] = page;
        msg[DOMAIN.len() + 1..].copy_from_slice(&self.frame());
        msg
    }

    pub fn reply(self, status: Status) -> [u8; REPLY_LEN] {
        let mut out = [0; REPLY_LEN];
        out[..4].copy_from_slice(&TAG);
        out[4..8].copy_from_slice(&self.seq.to_le_bytes());
        out[8] = status as u8;
        out
    }

    pub fn parse_reply(self, raw: &[u8]) -> Option<Status> {
        if raw.len() != REPLY_LEN
            || raw[..4] != TAG
            || raw[4..8] != self.seq.to_le_bytes()
            || raw[9..].iter().any(|&v| v != 0)
        {
            return None;
        }
        Some(match raw[8] {
            0 => Status::Ok,
            1 => Status::NoSuchNode,
            5 => Status::Unsupported,
            8 => Status::SignatureRequired,
            11 => Status::StaleFrame,
            12 => Status::MotionOutOfRange,
            _ => return None,
        })
    }
}

impl Session {
    /// Same monotonically increasing, single-use serial as reads, TE and TA2.
    pub fn take_swipe(&mut self, raw: &[u8]) -> Option<Swipe> {
        let req = Swipe::parse(raw)?;
        if req.seq <= self.last_request {
            return None;
        }
        self.last_request = req.seq;
        (self.tree_seq != 0).then_some(req)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree_query::{Adjust, Request};

    const REQ: Swipe = Swipe {
        seq: 4,
        node_id: 21,
        frame_id: 7,
        frame_sha256: [0xab; 32],
        direction: Direction::Left,
        distance_permille: 600,
        duration_ms: 120,
    };

    #[test]
    fn envelope_is_canonical_and_entirely_bound() {
        let wire = REQ.encode().unwrap();
        assert_eq!(Swipe::parse(&wire), Some(REQ));
        assert_eq!(&wire[52..], &[7, 1, 88, 2, 120, 0, 0, 0]);
        assert_eq!(&REQ.message(0)[..15], b"BerrySwipe-v1:\0");
        assert_ne!(REQ.message(0), REQ.message(1));
        for i in 0..FRAME_LEN {
            assert_eq!(Swipe::parse(&wire[..i]), None);
            let mut bad = wire;
            bad[i] ^= 0x80;
            if let Some(changed) = Swipe::parse(&bad) {
                assert_ne!(changed.message(0), REQ.message(0));
            } else {
                assert!(i < 4 || matches!(i, 52 | 53 | 58 | 59));
            }
        }
        assert_eq!(Swipe::parse(&[wire.as_slice(), &[0]].concat()), None);
        for i in [4, 8, 12, 52, 53] {
            let mut bad = wire;
            bad[i] = 0;
            assert_eq!(Swipe::parse(&bad), None);
        }
        for i in 0..REPLY_LEN {
            let mut bad = REQ.reply(Status::Ok);
            assert_eq!(REQ.parse_reply(&bad[..i]), None);
            bad[i] ^= 0x80;
            assert_eq!(REQ.parse_reply(&bad), None);
        }
        let adj = Adjust {
            seq: 4,
            node_id: 21,
            delta: 1,
        };
        assert!(adj.parse_reply(&REQ.reply(Status::Ok)).is_none());
        assert!(REQ
            .parse_reply(&adj.reply(super::super::ActionStatus::Ok))
            .is_none());
    }

    #[test]
    fn motion_limits_and_replay_are_fail_closed() {
        for d in [0, 549, 550, 750, 751, u16::MAX] {
            for ms in [0, 47, 48, 180, 181, u16::MAX] {
                let req = Swipe {
                    distance_permille: d,
                    duration_ms: ms,
                    direction: Direction::Right,
                    ..REQ
                };
                let ok = matches!(d, 550 | 750) && matches!(ms, 48 | 180);
                assert_eq!(req.encode().is_some(), ok);
                assert_eq!(Swipe::parse(&req.frame()).unwrap().motion().is_some(), ok);
            }
        }
        let mut s = Session::default();
        let raw = REQ.encode().unwrap();
        assert!(s.take_swipe(&raw).is_none());
        let read = |seq| Request { seq, capacity: 0 }.encode().unwrap();
        assert!(!s.accepts(&read(4)));
        s.answer(&read(5), &mut [], || Some((7, &[]))).unwrap();
        let next = Swipe { seq: 6, ..REQ };
        assert!(s.take_swipe(&next.frame()[..59]).is_none());
        assert_eq!(s.take_swipe(&next.frame()), Some(next));
        assert!(s.take_swipe(&next.frame()).is_none());
        assert!(s
            .take_adjust(
                &Adjust {
                    seq: 6,
                    node_id: 21,
                    delta: 1
                }
                .encode()
                .unwrap()
            )
            .is_none());
    }
}
