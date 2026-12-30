//! Fixed-window boot channel pairs. No heap, one inline message each way,
//! at most one accompanying right (WM attach/ack, event subscription).
//! Unlike the shell's loopback channel, an end can only send to its peer.
//! No handle or window index is reused during a generation. A pair whose two
//! ends are both closed is dead; a later generation of the desktop cohort
//! (slice 4.13, non-production hotplug fixture only) may take its slot.

const BASE: u32 = 0x1_4000;
// ServiceFb::VMAR + 1/+2. These are supervisor-owned frame leases, not
// channel endpoints. They may accompany an existing channel message (a client
// SUBMIT alias) and are returned unchanged to the receiving task; the kernel
// alone validates them and revokes the names per task (bsh_lease.rs) and the
// backing with the cohort.
const FRAME_LEASE_BASE: u32 = 0x1_6001;
const FRAME_LEASE_LIMIT: u32 = 0x1_6003;
const VMO_BASE: u32 = 0x1_1000;
const VMO_LIMIT: u32 = 0x1_1010;
const RIGHT_TRANSFER: u8 = 1 << 5;
const ENDS: usize = 32;
const ALIASES: usize = 8;
const CLOSED: u8 = 0;
const IN_FLIGHT: u8 = u8::MAX;

/// Wait mask for init's private loopback output channels, which the existing
/// OBJECT_WAIT ops may name beside Links ends: readable while a message is
/// pending, writable while the slot is free. Only init may wait on them, and
/// only on a live slot it owns; anything else is -EBADF before any write.
pub(crate) fn loopback_signals(live: bool, slot_owner: u8, init: u8, owner: u8, pending: bool) -> Result<u64, i32> {
    if !live || owner != init || slot_owner != owner {
        return Err(-9);
    }
    Ok(pending as u64 | ((!pending as u64) << 1))
}

#[derive(Clone, Copy)]
struct Message {
    bytes: [u8; 256],
    len: usize,
    attached: Option<u32>,
}

pub(crate) struct Links {
    owners: [u8; ENDS + ALIASES],
    inbox: [Option<Message>; ENDS],
    ends: usize,
    // Transfer-only duplicates name their source, but never confer send/recv.
    sources: [u32; ALIASES],
    aliases: usize,
}

impl Links {
    pub(crate) const EMPTY: Self = Self {
        owners: [CLOSED; ENDS + ALIASES],
        inbox: [None; ENDS],
        ends: 0,
        sources: [0; ALIASES],
        aliases: 0,
    };

    pub(crate) fn pair(&mut self, owner: u8) -> Result<[u32; 2], i32> {
        // A fully closed pair is dead: its names may serve a later cohort
        // generation (4.13). Within one generation every pair is allocated
        // before any end closes, so names stay unique while they are live;
        // close() has already emptied both inboxes.
        let i = match (0..self.ends).step_by(2).find(|&i| {
            self.owners[i] == CLOSED && self.owners[i + 1] == CLOSED
        }) {
            Some(i) => i,
            None => {
                let i = self.ends;
                if i == ENDS {
                    return Err(-12);
                }
                self.ends += 2;
                i
            }
        };
        self.owners[i..i + 2].fill(owner);
        Ok([BASE + i as u32, BASE + i as u32 + 1])
    }

    fn owned(&self, owner: u8, h: u32) -> Result<usize, i32> {
        let i = h.wrapping_sub(BASE) as usize;
        if self.owners.get(i) != Some(&owner) {
            return Err(-9);
        }
        Ok(i)
    }

    pub(crate) fn endpoint(&self, owner: u8, h: u32) -> Result<usize, i32> {
        let i = self.owned(owner, h)?;
        if i >= ENDS {
            return Err(-13);
        }
        Ok(i)
    }

    pub(crate) fn duplicate_transfer(&mut self, owner: u8, h: u32) -> Result<u32, i32> {
        self.endpoint(owner, h)?;
        let i = self.aliases;
        if i == ALIASES {
            return Err(-12);
        }
        self.aliases += 1;
        self.sources[i] = h;
        self.owners[ENDS + i] = owner;
        Ok(BASE + (ENDS + i) as u32)
    }

    pub(crate) fn transfer(&mut self, owner: u8, target: u8, h: u32) -> Result<(), i32> {
        let i = self.owned(owner, h)?;
        self.owners[i] = target;
        Ok(())
    }

    pub(crate) fn close(&mut self, owner: u8, h: u32) -> Result<(), i32> {
        let i = self.owned(owner, h)?;
        self.owners[i] = CLOSED;
        if i < ENDS {
            if let Some(msg) = self.inbox[i].take() {
                if let Some(a) = msg.attached {
                    self.transfer(IN_FLIGHT, CLOSED, a)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn revoke(&mut self, owner: u8) {
        for i in 0..self.owners.len() {
            if self.owners[i] == owner {
                let _ = self.close(owner, BASE + i as u32);
            }
        }
    }

    pub(crate) fn signals(&self, owner: u8, h: u32) -> Result<u64, i32> {
        let i = self.endpoint(owner, h)?;
        let readable = self.inbox[i].is_some();
        let writable = self.inbox[i ^ 1].is_none() && self.owners[i ^ 1] != CLOSED;
        Ok(readable as u64 | ((writable as u64) << 1))
    }

    pub(crate) fn send(
        &mut self,
        owner: u8,
        h: u32,
        bytes: &[u8],
        attached: Option<u32>,
    ) -> Result<(), i32> {
        let peer = self.endpoint(owner, h)? ^ 1;
        if self.owners[peer] == CLOSED {
            return Err(-37);
        }
        if self.inbox[peer].is_some() {
            return Err(-16);
        }
        if bytes.is_empty() || bytes.len() > 256 {
            return Err(-22);
        }
        if let Some(a) = attached {
            if a == h || a == BASE + peer as u32 {
                return Err(-22);
            }
            if !(FRAME_LEASE_BASE..FRAME_LEASE_LIMIT).contains(&a)
                && !(VMO_BASE..VMO_LIMIT).contains(&a)
            {
                self.transfer(owner, IN_FLIGHT, a)?;
            }
        }
        let mut msg = Message {
            bytes: [0; 256],
            len: bytes.len(),
            attached,
        };
        msg.bytes[..bytes.len()].copy_from_slice(bytes);
        self.inbox[peer] = Some(msg);
        Ok(())
    }

    pub(crate) fn receive(
        &mut self,
        owner: u8,
        h: u32,
        copy: impl FnOnce(&[u8], &[u32]) -> i32,
    ) -> i32 {
        let i = match self.endpoint(owner, h) {
            Ok(i) => i,
            Err(e) => return e,
        };
        let Some(m) = &self.inbox[i] else { return -11 };
        let rc = copy(&m.bytes[..m.len], m.attached.as_slice());
        if rc == 0 {
            if let Some(a) = m.attached {
                if !(FRAME_LEASE_BASE..FRAME_LEASE_LIMIT).contains(&a)
                    && !(VMO_BASE..VMO_LIMIT).contains(&a)
                {
                    self.owners[(a - BASE) as usize] = owner;
                }
            }
            self.inbox[i] = None;
        }
        rc
    }
}

#[cfg(test)]
fn attached_transfer_ok(owned: bool, rights: u8) -> bool {
    owned && rights & RIGHT_TRANSFER != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_handoff_and_transfer_only_ack() {
        let mut l = Links::EMPTY;
        let [ctl, wm] = l.pair(1).unwrap();
        let [cli, srv] = l.pair(1).unwrap();
        l.transfer(1, 2, wm).unwrap();
        l.send(1, ctl, b"attach", Some(srv)).unwrap();
        assert_eq!(l.signals(1, ctl), Ok(0));
        assert_eq!(l.signals(1, srv), Err(-9));
        assert_eq!(l.signals(2, srv), Err(-9));
        assert_eq!(l.receive(2, wm, |_, _| -14), -14);
        assert_eq!(l.send(1, ctl, b"full", Some(cli)), Err(-16));
        assert_eq!(
            l.receive(2, wm, |b, h| {
                assert_eq!((b, h), (&b"attach"[..], &[srv][..]));
                0
            }),
            0
        );
        let alias = l.duplicate_transfer(2, srv).unwrap();
        l.send(2, srv, b"ack", Some(alias)).unwrap();
        assert_eq!(
            l.receive(1, cli, |_, h| {
                assert_eq!(h, [alias]);
                0
            }),
            0
        );
        assert_eq!(l.send(1, alias, b"forged", None), Err(-13));
        l.close(1, alias).unwrap();
        l.transfer(1, 3, cli).unwrap();
        assert_eq!(l.signals(1, cli), Err(-9));
        assert_eq!(l.signals(3, ctl), Err(-9));
        l.send(3, cli, b"getinfo", None).unwrap();
        assert_eq!(l.signals(2, srv), Ok(3));
        l.revoke(3);
        assert_eq!(l.send(2, srv, b"reply", None), Err(-37));
    }

    #[test]
    fn vmo_without_transfer_right_is_rejected_before_delivery() {
        assert!(!attached_transfer_ok(true, 1 | 2));
        assert!(attached_transfer_ok(true, 1 | 2 | RIGHT_TRANSFER));
    }

    #[test]
    fn invalid_attached_handle_leaves_queue_empty() {
        let mut l = Links::EMPTY;
        let [a, b] = l.pair(1).unwrap();
        assert_eq!(l.send(1, a, b"payload", Some(BASE + 31)), Err(-9));
        assert_eq!(l.signals(1, b), Ok(2));
    }

    #[test]
    fn cross_cohort_endpoint_is_rejected_without_partial_message() {
        let mut l = Links::EMPTY;
        let [a, _b] = l.pair(1).unwrap();
        let [_c, d] = l.pair(1).unwrap();
        assert_eq!(l.transfer(1, 2, d), Ok(()));
        assert_eq!(l.send(1, a, b"payload", Some(d)), Err(-9));
        assert_eq!(l.signals(2, d), Ok(2));
    }

    #[test]
    fn loopback_wait_is_init_only_and_pending_driven() {
        assert_eq!(loopback_signals(true, 1, 1, 1, true), Ok(1));
        assert_eq!(loopback_signals(true, 1, 1, 1, false), Ok(2));
        assert_eq!(loopback_signals(true, 2, 1, 2, true), Err(-9)); // a child names the loopback
        assert_eq!(loopback_signals(true, 2, 1, 1, true), Err(-9)); // init names a child's slot
        assert_eq!(loopback_signals(false, 1, 1, 1, true), Err(-9)); // dead slot
    }

    #[test]
    fn dead_pair_slot_is_reused_only_once_both_ends_closed() {
        let mut l = Links::EMPTY;
        let [a, b] = l.pair(1).unwrap();
        let [c, d] = l.pair(1).unwrap();
        assert_ne!((a, b), (c, d));
        // One closed end keeps the slot: the live peer still owns its name.
        l.close(1, a).unwrap();
        assert_eq!(l.pair(1).unwrap(), [c + 2, d + 2]);
        l.close(1, b).unwrap();
        // Fully closed: the next generation takes the slot, fresh and empty.
        assert_eq!(l.pair(1).unwrap(), [a, b]);
        assert_eq!(l.signals(1, a), Ok(2));
        assert_eq!(l.receive(1, b, |_, _| 0), -11);
        // A child's end dies with the child (revoke); init's end with init.
        l.transfer(1, 2, b).unwrap();
        l.revoke(2);
        assert_eq!(l.pair(1).unwrap(), [c + 4, d + 4]);
        l.close(1, a).unwrap();
        assert_eq!(l.pair(1).unwrap(), [a, b]);
        // A pending message with a borrowed lease name dies with the closed end
        // (the lease cannot transfer to CLOSED; the end is still retired).
        l.send(1, a, b"submit", Some(FRAME_LEASE_BASE)).unwrap();
        assert_eq!(l.close(1, b), Err(-9));
        assert_eq!(l.signals(1, b), Err(-9));
        l.close(1, a).unwrap();
        assert_eq!(l.pair(1).unwrap(), [a, b]);
        assert_eq!(l.receive(1, b, |_, _| 0), -11);
    }

    #[test]
    fn pair_capacity_is_still_enforced_without_closed_slots() {
        let mut l = Links::EMPTY;
        for _ in 0..ENDS / 2 {
            l.pair(1).unwrap();
        }
        assert_eq!(l.pair(1), Err(-12));
    }
}
