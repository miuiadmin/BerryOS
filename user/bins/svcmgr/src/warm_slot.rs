//! Decisions for the single opt-in slot. No syscall, allocation or caller-supplied image.
use berry_lifecycle::{self as lc, warm};
use berry_svcctl::{
    self as ctl, BuildType, ColdReset, ReloadPayloadKind, ReloadRoute, RestartVerdict,
};

pub const SLOT: &[u8] = b"warm-count";
pub const IMAGE: &[u8] = b"selftest/berry-warm-count";
// Immutable test-archive members, never paths chosen by the RPC client.
pub const EDITS: [&[u8]; 2] = [b"selftest/berry-warm-one", b"selftest/berry-warm-two"];
pub type Image = (u64, u64);

/// Both absent selects the original fault matrix. A partial pair must not
/// silently select the single-image route. Offsets identify archive members.
pub fn edit_pair(base: Image, edits: [Option<Image>; 2]) -> Result<Option<[Image; 2]>, ()> {
    match edits {
        [None, None] => Ok(None),
        [Some(a), Some(b)] if a.0 != b.0 && a.0 != base.0 && b.0 != base.0 => Ok(Some([a, b])),
        _ => Err(()),
    }
}

/// The expected transformation of the counter is independent of the
/// RESTORED/PROBED echo. No authority or data is read from a new channel.
pub fn observed_edit(generation: u32, value: u8) -> Option<&'static [u8]> {
    match (generation, value) {
        (1, 4) => Some(b"warm value=4"),
        (2, 9) => Some(b"warm value=9"),
        _ => None,
    }
}
pub const SNAPSHOT: usize = lc::HEAD_V1 + warm::WARM_HEAD_LEN + 4;

/// Production and test boots are distinguished by the kernel, not by BWRM.
pub fn admitted(production: bool, sentinel: &[u8]) -> bool {
    let build = if production {
        BuildType::User
    } else {
        BuildType::UserDebug
    };
    ctl::authorize_reload(
        build,
        sentinel == SLOT,
        ReloadPayloadKind::RustStaticElf,
        &[],
    ) == ReloadRoute::WarmRestartViaSvcmgr
}

pub fn saved_counter(
    saved: Option<lc::Frame>,
    bytes: &[u8; SNAPSHOT],
    abi: u16,
    epoch: u32,
) -> Result<u32, ColdReset> {
    use warm::WarmHandoffVerdict::*;
    match warm::verify_saved_handoff(saved, bytes, abi, epoch) {
        RestoreOk(payload) => {
            let count = saved.ok_or(ColdReset::InvalidAck)?.counter;
            if payload != count.to_le_bytes() {
                return Err(ColdReset::Corrupt);
            }
            Ok(count)
        }
        ColdResetAbiMismatch { .. } => Err(ColdReset::AbiMismatch),
        ColdResetSchemaDrift { .. } => Err(ColdReset::SchemaDrift),
        ColdResetCorrupt => Err(ColdReset::Corrupt),
        ColdResetTimeout => Err(ColdReset::SaveTimeout),
    }
}

/// A probe is only meaningful after a matching RESTORED on the fresh channel.
#[derive(Debug, PartialEq, Eq)]
pub struct Restored {
    saved: u32,
    restored: u32,
}

impl Restored {
    pub fn check(saved: u32, ack: Option<lc::Frame>) -> Result<Self, ColdReset> {
        let ack = ack.ok_or(ColdReset::RestoreTimeout)?;
        if ack.tag != lc::TAG_RESTORED || ack.counter != saved.wrapping_add(1) {
            return Err(ColdReset::InvalidAck);
        }
        Ok(Self {
            saved,
            restored: ack.counter,
        })
    }

    pub fn confirm(self, probe: Option<lc::Frame>) -> Result<RestartVerdict, ColdReset> {
        let probe = probe.ok_or(ColdReset::ProbeTimeout)?;
        if probe.tag != lc::TAG_PROBED || probe.counter != self.restored {
            return Err(ColdReset::InvalidAck);
        }
        Ok(RestartVerdict::Healthy {
            saved: self.saved,
            restored: self.restored,
            probed: probe.counter,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_archive_and_service_observation_are_fail_closed() {
        let (base, a, b) = ((1, 32), (2, 32), (3, 32));
        assert_eq!(edit_pair(base, [None, None]), Ok(None));
        assert_eq!(edit_pair(base, [Some(a), Some(b)]), Ok(Some([a, b])));
        for pair in [
            [Some(a), None],
            [None, Some(b)],
            [Some(a), Some(a)],
            [Some(base), Some(b)],
        ] {
            assert!(edit_pair(base, pair).is_err());
        }
        for gen in 0..=3 {
            for byte in 0..=u8::MAX {
                assert_eq!(
                    observed_edit(gen, byte).is_some(),
                    matches!((gen, byte), (1, 4) | (2, 9))
                );
            }
        }
    }

    #[test]
    fn only_test_counter_is_admitted() {
        assert!(admitted(false, SLOT));
        assert!(!admitted(true, SLOT));
        for other in [&b""[..], b"gui-wmd", b"warm-count\0", b"warm-count\n"] {
            assert!(!admitted(false, other));
        }
    }

    #[test]
    fn saved_must_match_application_and_outer_counter() {
        let mut bytes = [0; SNAPSHOT];
        let (head, blob) = bytes.split_at_mut(lc::HEAD_V1);
        let n = warm::encode_warm_handoff(blob, 1, 0, 1, &17u32.to_le_bytes()).unwrap();
        lc::encode_head_v1(head.try_into().unwrap(), 17, n as u32, lc::crc32(blob));
        let save = Some(lc::Frame {
            tag: lc::TAG_SAVED,
            counter: 17,
        });
        assert_eq!(saved_counter(save, &bytes, 1, 1), Ok(17));
        assert_eq!(
            saved_counter(save, &bytes, 1, 2),
            Err(ColdReset::SchemaDrift)
        );
        assert_eq!(
            saved_counter(save, &bytes, 2, 1),
            Err(ColdReset::AbiMismatch)
        );
        assert_eq!(
            saved_counter(None, &bytes, 1, 1),
            Err(ColdReset::SaveTimeout)
        );
        bytes[lc::COUNTER_OFF] = 18;
        let save = Some(lc::Frame {
            tag: lc::TAG_SAVED,
            counter: 18,
        });
        assert_eq!(saved_counter(save, &bytes, 1, 1), Err(ColdReset::Corrupt));
    }

    #[test]
    fn restore_and_health_are_independent_and_ordered() {
        let ack = Some(lc::Frame {
            tag: lc::TAG_RESTORED,
            counter: 42,
        });
        let probe = Some(lc::Frame {
            tag: lc::TAG_PROBED,
            counter: 42,
        });
        assert_eq!(Restored::check(41, None), Err(ColdReset::RestoreTimeout));
        assert_eq!(Restored::check(41, probe), Err(ColdReset::InvalidAck));
        assert_eq!(Restored::check(42, ack), Err(ColdReset::InvalidAck));
        let check = |p| Restored::check(41, ack).unwrap().confirm(p);
        assert_eq!(check(None), Err(ColdReset::ProbeTimeout));
        assert_eq!(check(ack), Err(ColdReset::InvalidAck));
        assert_eq!(
            check(Some(lc::Frame {
                tag: lc::TAG_PROBED,
                counter: 0
            })),
            Err(ColdReset::InvalidAck)
        );
        assert_eq!(
            check(probe),
            Ok(RestartVerdict::Healthy {
                saved: 41,
                restored: 42,
                probed: 42
            })
        );
    }
}
