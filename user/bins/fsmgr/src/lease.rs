//! Private sandbox lease bookkeeping shared by the bare-metal service and its
//! host model.  The endpoint handle is opaque to this module; only the
//! supervisor-issued `fork_txid` identifies a lease generation.

pub const APP_ID_MAX: usize = 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SandboxLease {
    pub h: u32,
    pub fork_txid: u32,
    pub id: [u8; APP_ID_MAX],
    pub id_len: usize,
}

impl SandboxLease {
    pub const EMPTY: Self = Self {
        h: 0,
        fork_txid: 0,
        id: [0; APP_ID_MAX],
        id_len: 0,
    };
}

/// Reject invalid identities, exhausted slots and reused generations before
/// taking ownership of the endpoint. No existing slot is touched on failure.
pub fn insert<const N: usize>(
    slots: &mut [SandboxLease; N],
    len: &mut usize,
    endpoint: u32,
    fork_txid: u32,
    id: &[u8],
) -> bool {
    if *len >= N || endpoint == 0 || fork_txid == 0 || id.len() > APP_ID_MAX
        || !berry_fsproto::sandbox_app_id_valid(id)
    {
        return false;
    }
    if slots[..*len].iter().any(|slot| slot.fork_txid == fork_txid) {
        return false;
    }
    let mut entry = SandboxLease::EMPTY;
    entry.h = endpoint;
    entry.fork_txid = fork_txid;
    entry.id_len = id.len();
    entry.id[..id.len()].copy_from_slice(id);
    slots[*len] = entry;
    *len += 1;
    true
}

/// Remove one exact generation.  A stale/wrong-generation request is a
/// no-op and returns `None`; callers can acknowledge it with ST_NOENT.
pub fn take<const N: usize>(
    slots: &mut [SandboxLease; N],
    len: &mut usize,
    fork_txid: u32,
) -> Option<SandboxLease> {
    let index = slots[..*len]
        .iter()
        .position(|slot| slot.fork_txid == fork_txid)?;
    *len -= 1;
    let out = slots[index];
    slots[index] = slots[*len];
    slots[*len] = SandboxLease::EMPTY;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const N: usize = 12;

    fn table() -> ([SandboxLease; N], usize) {
        ([SandboxLease::EMPTY; N], 0)
    }

    #[test]
    fn invalid_id_does_not_consume_generation_or_slot() {
        let (mut slots, mut len) = table();
        assert!(insert(&mut slots, &mut len, 3, 1, b"APP"));
        let before = slots;
        for id in [b"APP.".as_slice(), b"A..", b".APP", b"APP\0X", b"APP/X", &[b'A'; 25]] {
            assert!(!insert(&mut slots, &mut len, 4, 2, id));
            assert_eq!(slots, before);
            assert_eq!(len, 1);
        }
        assert!(insert(&mut slots, &mut len, 4, 2, b"APP.X"));
        assert_eq!(take(&mut slots, &mut len, 2).unwrap().h, 4);
    }

    #[test]
    fn twelve_plus_two_wait_slots_and_thirteenth_refusal() {
        let (mut slots, mut len) = table();
        for txid in 1..=N as u32 {
            assert!(insert(&mut slots, &mut len, 100 + txid, txid, b"APP"));
        }
        assert_eq!(len + 2, 14);
        assert!(!insert(&mut slots, &mut len, 999, 13, b"APP"));
        assert_eq!(len, N);
        assert_eq!(slots[0].fork_txid, 1);
    }

    #[test]
    fn release_one_admits_one_and_wrong_generation_is_noop() {
        let (mut slots, mut len) = table();
        for txid in 1..=N as u32 {
            assert!(insert(&mut slots, &mut len, 100 + txid, txid, b"APP"));
        }
        assert!(take(&mut slots, &mut len, 4).is_some());
        assert_eq!(len, N - 1);
        assert!(insert(&mut slots, &mut len, 999, 13, b"APP"));
        assert_eq!(len, N);
        assert!(take(&mut slots, &mut len, 4).is_none());
        assert_eq!(len, N);
    }

    #[test]
    fn same_id_has_distinct_generations() {
        let (mut slots, mut len) = table();
        for txid in 1..=13 {
            if txid <= N as u32 {
                assert!(insert(&mut slots, &mut len, 200 + txid, txid, b"SAME"));
            } else {
                assert!(!insert(&mut slots, &mut len, 200 + txid, txid, b"SAME"));
                assert!(take(&mut slots, &mut len, 1).is_some());
                assert!(insert(&mut slots, &mut len, 200 + txid, txid, b"SAME"));
            }
        }
        assert_eq!(len, N);
        assert!(slots[..len].iter().all(|s| s.id[..s.id_len] == *b"SAME"));
    }

    #[test]
    fn take_returns_exact_endpoint_and_generation() {
        let (mut slots, mut len) = table();
        assert_eq!(core::mem::size_of::<SandboxLease>(), 40);
        assert_eq!(core::mem::align_of::<SandboxLease>(), 8);
        assert!(insert(&mut slots, &mut len, 0x55, 7, b"APPQUIET"));
        let lease = take(&mut slots, &mut len, 7).expect("generation is present");
        assert_eq!(lease.h, 0x55);
        assert_eq!(lease.fork_txid, 7);
        assert_eq!(&lease.id[..lease.id_len], b"APPQUIET");
        assert_eq!(len, 0);
        assert_eq!(slots[0], SandboxLease::EMPTY);
    }
}
