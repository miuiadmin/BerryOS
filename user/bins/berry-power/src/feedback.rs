//! Nonblocking frame feedback. Host tests substitute only I/O and the clock.
use berry_pwproto::frame::{Receiver, MAX_DRAIN};
use berry_sys::{Handle, Status};

#[derive(Default)]
pub struct Feedback {
    receiver: Receiver,
    accepted: u32,
    rejected: u32,
    applied: u32,
    #[cfg(feature = "frame-probe")]
    first_reject: Option<&'static str>,
    #[cfg(feature = "frame-probe")]
    expired_times: Option<(u64, u64)>,
    #[cfg(feature = "frame-probe")]
    received_at: u64,
    #[cfg(feature = "frame-probe")]
    expired_seen: bool,
    #[cfg(feature = "frame-probe")]
    sampling_retry: Option<(u32, u64, u64)>,
    #[cfg(feature = "frame-probe")]
    sampling_retry_count: u32,
}

impl Feedback {
    #[cfg(feature = "frame-probe")]
    pub fn last_stamp(&self) -> u64 {
        self.receiver.last_stamp()
    }

    /// Clock sample paired with the last accepted stamp, even on withdrawal.
    #[cfg(feature = "frame-probe")]
    pub fn received_at(&self) -> u64 {
        self.received_at
    }

    #[cfg(feature = "frame-probe")]
    pub fn take_first_reject(&mut self) -> Option<&'static str> {
        self.first_reject.take()
    }

    /// Original frame completion and receiver sample, only for an expired first packet.
    #[cfg(feature = "frame-probe")]
    pub fn take_expired_times(&mut self) -> Option<(u64, u64)> {
        self.expired_times.take()
    }

    /// A later valid packet is a sampling-only retry after an expired sample;
    /// no boot or guest process is restarted.  The tuple is (ordinal, stamp,
    /// guest sample) for a visible probe receipt.
    #[cfg(feature = "frame-probe")]
    pub fn take_sampling_retry(&mut self) -> Option<(u32, u64, u64)> {
        self.sampling_retry.take()
    }

    pub fn drain(
        &mut self,
        rx: Handle,
        receive: impl FnMut(Handle, &mut [u8], &mut [Handle]) -> Option<(usize, usize)>,
        close: impl FnMut(Handle),
        mut now: impl FnMut() -> u64,
    ) -> u32 {
        if rx == 0 {
            return 0;
        }
        // One guest-clock sample per drain makes the TTL decision a snapshot:
        // packet order and queue depth cannot race a second `now()` call.
        self.drain_at(rx, receive, close, now())
    }

    /// Drain with an explicit guest-clock sample shared by every packet.
    ///
    /// The production loop samples its clock once before entering the drain;
    /// host tests use this entry point to pin before/at/after-TTL boundaries.
    pub fn drain_at(
        &mut self,
        rx: Handle,
        mut receive: impl FnMut(Handle, &mut [u8], &mut [Handle]) -> Option<(usize, usize)>,
        mut close: impl FnMut(Handle),
        sample_ns: u64,
    ) -> u32 {
        if rx == 0 {
            return 0;
        }
        let mut bytes = [0u8; 256];
        let mut handles = [0; 8];
        for _ in 0..MAX_DRAIN {
            let Some((nb, nh)) = receive(rx, &mut bytes, &mut handles) else {
                break;
            };
            for &h in handles.iter().take(nh) {
                close(h);
            }
            #[cfg(not(feature = "frame-probe"))]
            let accepted = nh == 0 && bytes.get(..nb).is_some_and(|msg| self.receiver.accept(msg, sample_ns));
            #[cfg(feature = "frame-probe")]
            let accepted = {
                use berry_pwproto::frame::Reject;
                let result = if nh != 0 {
                    Err("handles")
                } else if let Some(msg) = bytes.get(..nb) {
                    let outcome = self.receiver.try_accept(msg, sample_ns);
                    if outcome.is_ok() {
                        self.received_at = sample_ns;
                        if self.expired_seen && self.sampling_retry_count == 0 {
                            self.sampling_retry_count = 1;
                            self.sampling_retry = Some((1, self.receiver.last_stamp(), sample_ns));
                        }
                    } else if self.rejected == 0 && outcome == Err(Reject::Expired) {
                        // Expired implies that the receiver validated the full BFR1 packet.
                        let mut bytes = [0; 8];
                        bytes.copy_from_slice(&msg[8..]);
                        self.expired_times = Some((u64::from_le_bytes(bytes), sample_ns));
                        self.expired_seen = true;
                    }
                    outcome.map_err(|why| match why {
                        Reject::Malformed => "malformed",
                        Reject::Replay => "replay",
                        Reject::Future => "future",
                        Reject::Expired => "expired",
                    })
                } else {
                    Err("oversize")
                };
                if self.rejected == 0 {
                    self.first_reject = result.err();
                }
                result.is_ok()
            };
            if accepted {
                self.accepted = self.accepted.saturating_add(1);
            } else {
                self.rejected = self.rejected.saturating_add(1);
            }
        }
        self.receiver.misses(sample_ns)
    }

    pub fn note_floor(&mut self, target: u32, status: Option<Status>) {
        if target != 0 && status == Some(0) {
            self.applied = self.applied.saturating_add(1);
        }
    }

    pub fn counts(&self) -> (u32, u32, u32) {
        (self.accepted, self.rejected, self.applied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_pwproto::frame::{Producer, LEN};

    fn packet(done: u64) -> [u8; LEN] {
        let mut result = [0; LEN];
        Producer::default().observe(done - 9, 16, done, |b| {
            result = *b;
            true
        });
        result
    }

    #[test]
    fn headless_is_io_free_and_backlog_is_bounded() {
        let mut f = Feedback::default();
        assert_eq!(f.drain(0, |_, _, _| panic!(), |_| panic!(), || panic!()), 0);
        let mut n = 0;
        let misses = f.drain(
            7,
            |h, b, _| {
                assert_eq!(h, 7);
                n += 1;
                b[..LEN].copy_from_slice(&packet(10 + n));
                Some((LEN, 0))
            },
            |_| panic!(),
            || 100,
        );
        assert_eq!((n, misses, f.counts()), (8, 1, (8, 0, 0)));
    }

    #[test]
    fn deny_attached_handles_truncation_and_replay_without_renewal() {
        let mut f = Feedback::default();
        let mut queue = [
            (20, LEN, 0),
            (22, LEN, 2),
            (23, LEN - 1, 0),
            (20, LEN, 0),
            (19, LEN, 0),
            (101, LEN, 0),
            (25, 257, 0),
        ]
        .into_iter();
        let mut closed = Vec::new();
        let value = f.drain(
            7,
            |_, b, h| {
                let (t, nb, nh) = queue.next()?;
                b[..LEN].copy_from_slice(&packet(t));
                h[..2].copy_from_slice(&[31, 32]);
                Some((nb, nh))
            },
            |h| closed.push(h),
            || 100,
        );
        assert_eq!(closed, [31, 32]);
        assert_eq!(value, 1);
        assert_eq!(f.drain(7, |_, _, _| None, |_| panic!(), || 250_000_021), 0);
        assert_eq!(f.counts(), (1, 6, 0));
    }

    #[test]
    fn count_only_confirmed_positive_writes() {
        let mut f = Feedback::default();
        for (value, status) in [(128, None), (128, Some(-1)), (0, Some(0)), (128, Some(0))] {
            f.note_floor(value, status);
        }
        assert_eq!(f.counts(), (0, 0, 1));
        f.applied = u32::MAX;
        f.note_floor(512, Some(0));
        assert_eq!(f.applied, u32::MAX);
    }

    #[cfg(feature = "frame-probe")]
    #[test]
    fn receive_time_tracks_the_accepted_packet_not_a_replay_or_withdrawal() {
        let mut f = Feedback::default();
        let mut queue = [packet(10), packet(20), packet(20)].into_iter();
        assert_eq!(f.drain_at(7, |_, buf, _| {
            buf[..LEN].copy_from_slice(&queue.next()?);
            Some((LEN, 0))
        }, |_| panic!(), 23), 1);
        assert_eq!((f.last_stamp(), f.received_at()), (20, 23));
        assert_eq!(f.drain_at(7, |_, _, _| None, |_| panic!(), 250_000_021), 0);
        assert_eq!((f.last_stamp(), f.received_at()), (20, 23));
        assert_eq!(f.counts(), (2, 1, 0));
    }

    #[cfg(feature = "frame-probe")]
    #[test]
    fn first_rejection_is_reported_once_without_extra_clock_reads() {
        let mut f = Feedback::default();
        let mut ticks = 0;
        for expected in [Some("expired"), None] {
            let mut queue = [packet(10), packet(20)].into_iter();
            f.drain(7, |_, buf, _| {
                buf[..LEN].copy_from_slice(&queue.next()?);
                Some((LEN, 0))
            }, |_| panic!(), || {
                ticks += 1;
                250_000_011
            });
            assert_eq!(f.take_first_reject(), expected);
            assert_eq!(f.take_expired_times(), expected.map(|_| (10, 250_000_011)));
            assert_eq!(f.take_expired_times(), None);
            assert_eq!(f.take_first_reject(), None);
        }
        assert_eq!(ticks, 2);
        assert_eq!(f.counts(), (1, 3, 0));
    }
}
