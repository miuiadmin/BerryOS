//! Private guifbd → power feedback, independent of the sim-device byte stream.
//! A message is a complete bounded snapshot, never a delta or a frame payload.

pub const LEN: usize = 16;
pub const MAX_DRAIN: usize = 8;
/// Maximum guest-clock age for a frame feedback snapshot.
///
/// The receiver and the probe receipt use this same exported value so a
/// sampling schedule can be derived from guest timestamps without duplicating
/// the policy as a host wall-clock tolerance.
pub const TTL_NS: u64 = 250_000_000;
const TTL: u64 = TTL_NS;
const REFRESH: u64 = 100_000_000;

/// Persistent display state on the private, ordered guifbd → PM channel.
/// Unlike a BFR1 boost this is a level, not a lease: an OFF panel must not
/// need a periodic refresh, and a delayed wake must not expire in the queue.
pub fn panel_report(off: bool, stamp: u64) -> [u8; LEN] {
    let mut msg = [0; LEN];
    msg[..4].copy_from_slice(b"BDS1");
    msg[4] = u8::from(off);
    msg[8..].copy_from_slice(&stamp.to_le_bytes());
    msg
}

#[derive(Default)]
pub struct PanelLevel {
    stamp: u64,
    off: bool,
}

impl PanelLevel {
    pub fn off(&self) -> bool { self.off }

    /// Retain the epoch boundary as the minimum timestamp for any new boost.
    pub fn reset_frame(&self) -> Receiver {
        Receiver { stamp: self.stamp, misses: 0 }
    }

    pub fn accept(&mut self, msg: &[u8], now: u64) -> bool {
        if msg.len() != LEN || &msg[..4] != b"BDS1" || msg[4] > 1 || msg[5..8] != [0; 3] {
            return false;
        }
        let mut raw = [0; 8];
        raw.copy_from_slice(&msg[8..]);
        let stamp = u64::from_le_bytes(raw);
        if stamp <= self.stamp || stamp > now { return false; }
        self.stamp = stamp;
        self.off = msg[4] == 1;
        true
    }
}

#[derive(Default)]
pub struct Producer {
    previous: u64,
    sent: u64,
    misses: u8,
    published: u8,
}

impl Producer {
    /// `target == 0` excludes unbudgeted work. No retry on the display path.
    pub fn observe(
        &mut self,
        target: u64,
        period: u64,
        done: u64,
        send: impl FnOnce(&[u8; LEN]) -> bool,
    ) {
        if target == 0 || period == 0 || done <= self.previous {
            return;
        }
        if done - self.previous > TTL {
            self.misses = 0;
        }
        self.previous = done;
        self.misses = if done.saturating_sub(target) > period / 2 {
            (self.misses + 1).min(4)
        } else {
            0
        };
        if self.published == self.misses && (self.misses == 0 || done - self.sent < REFRESH) {
            return;
        }
        let mut msg = [0; LEN];
        msg[..4].copy_from_slice(b"BFR1");
        msg[4] = self.misses;
        msg[8..].copy_from_slice(&done.to_le_bytes());
        if send(&msg) {
            self.sent = done;
            self.published = self.misses;
        }
    }
}

/// Why an observation did not update the receiver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    Malformed,
    Replay,
    Future,
    Expired,
}

#[derive(Default)]
pub struct Receiver {
    stamp: u64,
    misses: u8,
}

impl Receiver {
    /// Last accepted observation (not an indication of current freshness).
    pub fn last_stamp(&self) -> u64 {
        self.stamp
    }

    pub fn accept(&mut self, msg: &[u8], now: u64) -> bool {
        self.try_accept(msg, now).is_ok()
    }

    /// Check the same packet against the same clock sample as `accept`.
    /// Failure leaves the previous observation untouched.
    pub fn try_accept(&mut self, msg: &[u8], now: u64) -> Result<(), Reject> {
        if msg.len() != LEN || &msg[..4] != b"BFR1" || msg[4] > 4 || msg[5..8] != [0; 3] {
            return Err(Reject::Malformed);
        }
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&msg[8..]);
        let stamp = u64::from_le_bytes(bytes);
        if stamp <= self.stamp {
            return Err(Reject::Replay);
        }
        if stamp > now {
            return Err(Reject::Future);
        }
        if now - stamp > TTL {
            return Err(Reject::Expired);
        }
        self.stamp = stamp;
        self.misses = msg[4];
        Ok(())
    }

    pub fn misses(&mut self, now: u64) -> u32 {
        if now < self.stamp || now - self.stamp > TTL {
            self.misses = 0;
        }
        u32::from(self.misses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_state_is_ordered_not_refreshed_or_confused_with_jank() {
        let mut panel = PanelLevel::default();
        let off = panel_report(true, 100);
        assert!(!Receiver::default().accept(&off, 100));
        assert!(!panel.accept(&off, 99));
        assert!(panel.accept(&off, 100));
        let on = panel_report(false, 101);
        for i in [0, 3, 4, 5, 6, 7] {
            let mut bad = on;
            bad[i] = 9;
            assert!(!panel.accept(&bad, 120));
        }
        assert!(!panel.accept(&on[..15], 120));
        assert!(!panel.accept(&panel_report(false, 100), 120));
        assert!(panel.off());
        assert!(panel.accept(&on, 101 + 60_000_000_000));
        assert!(!panel.accept(&off, 102 + 60_000_000_000));
        assert!(!panel.off());
    }

    #[test]
    fn target_threshold_saturation_and_recovery() {
        let mut p = Producer::default();
        let mut r = Receiver::default();
        p.observe(0, 10, 90, |_| panic!());
        p.observe(100, 10, 105, |_| panic!());
        for i in 1..=4 {
            let t = 100 + 10 * i;
            p.observe(t, 10, t + 6, |b| r.accept(b, t + 6));
            assert_eq!(r.misses(t + 6), i as u32);
        }
        p.observe(150, 10, 156, |_| panic!());
        p.observe(160, 10, 165, |b| r.accept(b, 165));
        assert_eq!(r.misses(165), 0);
    }

    #[test]
    fn no_stale_or_replayed_boost() {
        let mut r = Receiver::default();
        let mut msg = [0; LEN];
        Producer::default().observe(10, 10, 20, |b| {
            msg = *b;
            true
        });
        for i in 0..LEN {
            assert!(!r.accept(&msg[..i], 21));
        }
        for i in 0..8 {
            let mut bad = msg;
            bad[i] = 255;
            assert!(!r.accept(&bad, 21));
        }
        assert!(!r.accept(&msg, 19));
        assert!(!r.accept(&msg, 21 + TTL));
        assert!(r.accept(&msg, 20));
        assert!(!r.accept(&msg, 21));
        assert_eq!(r.misses(20 + TTL), 1);
        assert_eq!(r.misses(21 + TTL), 0);
        assert_eq!(r.misses(21), 0);
    }

    #[test]
    fn full_queue_does_not_ack_and_idle_breaks_streak() {
        let mut p = Producer::default();
        let mut seen = 0;
        for i in 1..=5 {
            p.observe(1, 2, i + 10, |_| {
                seen += 1;
                false
            });
        }
        assert_eq!(seen, 5);
        p.observe(1, 2, 16, |b| {
            assert_eq!(b[4], 4);
            true
        });
        p.observe(1, 2, 15 + REFRESH, |_| panic!());
        p.observe(1, 2, 16 + REFRESH, |b| {
            assert_eq!(b[4], 4);
            true
        });
        p.observe(1, 2, 17 + REFRESH + TTL, |b| {
            assert_eq!(b[4], 1);
            true
        });
        assert_eq!(p.published, 1);
    }

    #[test]
    fn rejection_reasons_preserve_the_last_observation() {
        let mut receiver = Receiver::default();
        let mut msg = [0u8; LEN];
        msg[..4].copy_from_slice(b"BFR1");
        msg[4] = 2;
        msg[8..].copy_from_slice(&10u64.to_le_bytes());
        assert_eq!(receiver.try_accept(&msg, 10 + TTL), Ok(()));
        assert_eq!(receiver.try_accept(&msg[..15], 10), Err(Reject::Malformed));
        assert_eq!(receiver.try_accept(&msg, 10), Err(Reject::Replay));
        msg[8..].copy_from_slice(&11u64.to_le_bytes());
        assert_eq!(receiver.try_accept(&msg, 10), Err(Reject::Future));
        assert_eq!(receiver.try_accept(&msg, 12 + TTL), Err(Reject::Expired));
        assert_eq!(receiver.last_stamp(), 10);
        assert_eq!(receiver.misses(10 + TTL), 2);
    }
}
