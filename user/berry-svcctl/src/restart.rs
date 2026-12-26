//! Opt-in static ELF restart. The old OP_SVC_RESTART and 1-byte reply are unchanged.
use super::{slot_name_valid, SLOT_NAME_MAX, ST_OK};

pub const OP_WARM_RESTART: u8 = 8;
pub const ST_COLD_RESET: u8 = 7;
pub const WARM_REQUEST_MAX: usize = 14 + SLOT_NAME_MAX;

/// A request has no authority to name a handle in another process. Only svcmgr
/// binds its private state VMO, after slot admission and generation validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartPlan<'a, V = ()> {
    pub slot: &'a [u8],
    pub generation: u32,
    pub abi_revision: u16,
    pub schema_epoch: u32,
    pub state_vmo: V,
}

impl<'a> RestartPlan<'a> {
    pub fn bind<V>(self, state_vmo: V) -> RestartPlan<'a, V> {
        RestartPlan {
            slot: self.slot,
            generation: self.generation,
            abi_revision: self.abi_revision,
            schema_epoch: self.schema_epoch,
            state_vmo,
        }
    }

    fn valid(&self) -> bool {
        slot_name_valid(self.slot)
            && self.generation != 0
            && self.abi_revision != 0
            && self.schema_epoch != 0
    }

    pub(super) fn encode(self, out: &mut [u8]) -> Option<usize> {
        if !self.valid() {
            return None;
        }
        let out = out.get_mut(..14 + self.slot.len())?;
        out[2] = OP_WARM_RESTART;
        out[3] = self.slot.len() as u8;
        out[4..8].copy_from_slice(&self.generation.to_le_bytes());
        out[8..10].copy_from_slice(&self.abi_revision.to_le_bytes());
        out[10..14].copy_from_slice(&self.schema_epoch.to_le_bytes());
        out[14..].copy_from_slice(self.slot);
        Some(out.len())
    }

    pub(super) fn parse(buf: &'a [u8]) -> Option<Self> {
        let slot = buf.get(14..)?;
        let plan = Self {
            slot,
            generation: u32::from_le_bytes(buf[4..8].try_into().ok()?),
            abi_revision: u16::from_le_bytes(buf[8..10].try_into().ok()?),
            schema_epoch: u32::from_le_bytes(buf[10..14].try_into().ok()?),
            state_vmo: (),
        };
        (usize::from(buf[3]) == slot.len() && plan.valid()).then_some(plan)
    }
}

/// The two timeouts following a valid save are distinguishable from no save.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ColdReset {
    AbiMismatch = 1,
    SchemaDrift = 2,
    Corrupt = 3,
    SaveTimeout = 4,
    RestoreTimeout = 5,
    ProbeTimeout = 6,
    InvalidAck = 7,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestartVerdict {
    Healthy {
        saved: u32,
        restored: u32,
        probed: u32,
    },
    ColdReset(ColdReset),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RestartReceipt {
    pub generation: u32,
    pub verdict: RestartVerdict,
}

impl RestartReceipt {
    // status, reason, generation, saved, restored, probed (LE). No handles.
    pub const LEN: usize = 18;

    pub fn encode(self) -> Option<[u8; Self::LEN]> {
        if self.generation == 0 {
            return None;
        }
        let mut out = [0; Self::LEN];
        out[2..6].copy_from_slice(&self.generation.to_le_bytes());
        match self.verdict {
            RestartVerdict::Healthy {
                saved,
                restored,
                probed,
            } => {
                if saved.wrapping_add(1) != restored || probed != restored {
                    return None;
                }
                out[0] = ST_OK;
                out[6..10].copy_from_slice(&saved.to_le_bytes());
                out[10..14].copy_from_slice(&restored.to_le_bytes());
                out[14..].copy_from_slice(&probed.to_le_bytes());
            }
            RestartVerdict::ColdReset(reason) => {
                out[0] = ST_COLD_RESET;
                out[1] = reason as u8;
            }
        }
        Some(out)
    }

    pub fn parse(buf: &[u8], generation: u32) -> Option<Self> {
        let b: &[u8; Self::LEN] = buf.try_into().ok()?;
        let verdict = match (b[0], b[1]) {
            (ST_OK, 0) => RestartVerdict::Healthy {
                saved: u32::from_le_bytes(b[6..10].try_into().ok()?),
                restored: u32::from_le_bytes(b[10..14].try_into().ok()?),
                probed: u32::from_le_bytes(b[14..].try_into().ok()?),
            },
            (ST_COLD_RESET, reason) => RestartVerdict::ColdReset(match reason {
                1 => ColdReset::AbiMismatch,
                2 => ColdReset::SchemaDrift,
                3 => ColdReset::Corrupt,
                4 => ColdReset::SaveTimeout,
                5 => ColdReset::RestoreTimeout,
                6 => ColdReset::ProbeTimeout,
                7 => ColdReset::InvalidAck,
                _ => return None,
            }),
            _ => return None,
        };
        let receipt = Self {
            generation,
            verdict,
        };
        // Re-encode to reject stale generations, nonzero cold counters and
        // healthy receipts whose two independent observations disagree.
        (receipt.encode()? == *b).then_some(receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{encode_req, parse_req, SvcCtlReq};

    #[test]
    fn warm_is_a_separate_strict_request_without_wire_handles() {
        let mut buf = [0; WARM_REQUEST_MAX + 1];
        let legacy = SvcCtlReq::Restart { slot: b"gui-wmd" };
        let n = encode_req(&mut buf, legacy).unwrap();
        assert_eq!(&buf[..n], b"S\x01\x04\x07gui-wmd");
        assert_eq!(parse_req(&buf[..n]), Some(legacy));
        let plan = RestartPlan {
            slot: b"warm-count",
            generation: 42,
            abi_revision: 2,
            schema_epoch: 7,
            state_vmo: (),
        };
        let req = SvcCtlReq::WarmRestart(plan);
        let n = encode_req(&mut buf, req).unwrap();
        assert_eq!(parse_req(&buf[..n]), Some(req));
        assert_eq!(plan.bind(17u32).state_vmo, 17);
        for end in 0..=n + 1 {
            assert_eq!(parse_req(&buf[..end]).is_some(), end == n);
        }
        for at in [3, 4, 8, 10, 14] {
            let mut bad = buf;
            bad[at] = 0;
            assert_eq!(parse_req(&bad[..n]), None);
        }
        assert_eq!(encode_req(&mut buf[..n - 1], req), None);
    }

    #[test]
    fn strict_generation_and_dual_ack_receipts() {
        use ColdReset::*;
        for reason in [
            AbiMismatch,
            SchemaDrift,
            Corrupt,
            SaveTimeout,
            RestoreTimeout,
            ProbeTimeout,
            InvalidAck,
        ] {
            let r = RestartReceipt {
                generation: 3,
                verdict: RestartVerdict::ColdReset(reason),
            };
            let mut b = r.encode().unwrap();
            assert_eq!(b[0], ST_COLD_RESET);
            assert_eq!(RestartReceipt::parse(&b, 3), Some(r));
            for i in [0, 1, 6] {
                b[i] ^= 0xff;
                assert_eq!(RestartReceipt::parse(&b, 3), None);
                b[i] ^= 0xff;
            }
        }
        let r = RestartReceipt {
            generation: 3,
            verdict: RestartVerdict::Healthy {
                saved: 7,
                restored: 8,
                probed: 8,
            },
        };
        let b = r.encode().unwrap();
        assert_eq!(RestartReceipt::parse(&b, 3), Some(r));
        assert_eq!(RestartReceipt::parse(&b, 2), None);
        assert_eq!(RestartReceipt::parse(&b[..17], 3), None);
        for i in 0..b.len() {
            let mut bad = b;
            bad[i] ^= 1;
            assert_eq!(RestartReceipt::parse(&bad, 3), None);
        }
    }
}
