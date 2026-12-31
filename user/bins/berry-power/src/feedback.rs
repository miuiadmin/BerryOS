//! Nonblocking frame feedback. Host tests substitute only I/O and the clock.
use berry_pwproto::frame::{PanelLevel, Receiver, MAX_DRAIN};
use berry_sys::{Handle, Status};

#[derive(Default)]
pub struct Feedback {
    receiver: Receiver,
    panel: Option<PanelLevel>,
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
    retry_pending: bool,
    #[cfg(feature = "frame-probe")]
    sampling_retry: Option<(u64, u64)>,
}

impl Feedback {
    /// An endpoint alone does not prove the producer actually received its
    /// writer. Boot requires a valid first level from the display service.
    pub fn for_watch(initial: &[u8], now: u64) -> Option<Self> {
        let mut panel = PanelLevel::default();
        if !panel.accept(initial, now) || panel.off() { return None; }
        Some(Self { receiver: panel.reset_frame(), panel: Some(panel), ..Self::default() })
    }

    pub fn screen_off(&self) -> bool {
        self.panel.as_ref().is_some_and(PanelLevel::off)
    }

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

    /// Only the next accepted packet after a single expiry can be a retry.
    /// Return its own completion and receive times, never the rejected packet's.
    #[cfg(feature = "frame-probe")]
    pub fn take_sampling_retry(&mut self) -> Option<(u64, u64)> {
        self.sampling_retry.take()
    }

    pub fn drain(
        &mut self,
        rx: Handle,
        mut receive: impl FnMut(Handle, &mut [u8], &mut [Handle]) -> Option<(usize, usize)>,
        mut close: impl FnMut(Handle),
        mut now: impl FnMut() -> u64,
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
            // The channel read can straddle either end of a packet's lease.
            // Never backdate a receive to the util sample or a previous packet.
            let sample_ns = now();
            for &h in handles.iter().take(nh) {
                close(h);
            }
            if let Some(panel) = &mut self.panel {
                if nh == 0 && bytes.get(..nb).is_some_and(|m| panel.accept(m, sample_ns)) {
                    // No boost may survive across a display epoch. The existing
                    // frame counters remain BFR1 counters, not power telemetry.
                    self.receiver = panel.reset_frame();
                    continue;
                }
                if panel.off() {
                    self.rejected = self.rejected.saturating_add(1);
                    continue;
                }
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
                        if self.retry_pending && self.rejected == 1 {
                            self.retry_pending = false;
                            self.sampling_retry = Some((self.receiver.last_stamp(), sample_ns));
                        }
                    } else if self.rejected == 0 && outcome == Err(Reject::Expired) {
                        // Expired implies that the receiver validated the full BFR1 packet.
                        let mut bytes = [0; 8];
                        bytes.copy_from_slice(&msg[8..]);
                        self.expired_times = Some((u64::from_le_bytes(bytes), sample_ns));
                        self.retry_pending = true;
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
                } else if result.is_err() {
                    self.retry_pending = false;
                    self.sampling_retry = None;
                }
                result.is_ok()
            };
            if accepted {
                self.accepted = self.accepted.saturating_add(1);
            } else {
                self.rejected = self.rejected.saturating_add(1);
            }
        }
        self.receiver.misses(now())
    }

    /// Cap writes can delay the floor write past expiry. None means no syscall,
    /// not a successful write and not a kernel error code.
    pub fn commit_floor(
        &mut self,
        target: u32,
        now: impl FnOnce() -> u64,
        write: impl FnOnce() -> Status,
    ) -> Option<Status> {
        if target != 0 && self.receiver.misses(now()) == 0 {
            return None;
        }
        let status = write();
        self.note_floor(target, Some(status));
        Some(status)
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
    use berry_pwproto::frame::{Producer, LEN, TTL_NS};
    use core::cell::Cell;

    fn packet(done: u64) -> [u8; LEN] {
        let mut result = [0; LEN];
        Producer::default().observe(done - 9, 16, done, |b| {
            result = *b;
            true
        });
        result
    }

    #[test]
    fn panel_requires_private_watch_role_and_no_handles_and_drops_old_boost() {
        use berry_pwproto::frame::panel_report;
        assert!(Feedback::for_watch(&[], 1).is_none());
        assert!(Feedback::for_watch(&panel_report(true, 1), 1).is_none());
        assert!(Feedback::for_watch(&packet(100), 100).is_none());
        let mut watch = Feedback::for_watch(&panel_report(false, 1), 1).unwrap();
        let mut other = Feedback::default();
        let mut closed = 0;
        let mut deliver = |target: &mut Feedback, msg: [u8; LEN], gifts: usize| {
            let mut one = Some(msg);
            target.drain(7, |_, b, h| {
                b[..LEN].copy_from_slice(&one.take()?);
                h[0] = 71;
                Some((LEN, gifts))
            }, |h| { assert_eq!(h, 71); closed += 1; }, || 1000)
        };
        deliver(&mut other, panel_report(true, 101), 0);
        assert!(!other.screen_off());
        assert_eq!(deliver(&mut watch, packet(100), 0), 1);
        assert_eq!(deliver(&mut watch, panel_report(true, 101), 0), 0);
        assert!(watch.screen_off());
        assert_eq!(deliver(&mut watch, packet(102), 0), 0);
        deliver(&mut watch, panel_report(false, 100), 0);
        deliver(&mut watch, panel_report(false, 103), 1);
        assert!(watch.screen_off());
        assert_eq!(deliver(&mut watch, panel_report(false, 103), 0), 0);
        assert!(!watch.screen_off());
        assert_eq!(deliver(&mut watch, packet(102), 0), 0);
        assert_eq!(deliver(&mut watch, packet(104), 0), 1);
        assert_eq!(closed, 1);
    }

    // The clock advances inside receive, including the final empty read.
    fn drain_queue(f: &mut Feedback, queue: &[(u64, u64)], end: u64) -> u32 {
        let clock = Cell::new(100);
        let mut queue = queue.iter();
        f.drain(
            7,
            |_, buf, _| {
                let Some(&(stamp, rx)) = queue.next() else {
                    clock.set(end);
                    return None;
                };
                clock.set(rx);
                buf[..LEN].copy_from_slice(&packet(stamp));
                Some((LEN, 0))
            },
            |_| panic!(),
            || clock.get(),
        )
    }

    #[test]
    fn each_packet_and_the_end_of_drain_use_their_own_clock() {
        let mut f = Feedback::default();
        let late = 100 + TTL_NS + 1;
        // Expired during recv; future at recv even though valid at drain end.
        assert_eq!(drain_queue(&mut f, &[(100, late), (late + 2, late + 1)], late + 3), 0);
        assert_eq!(f.counts(), (0, 2, 0));
        // A fresh packet can also arrive *after* the util snapshot.
        assert_eq!(drain_queue(&mut f, &[(late + 4, late + 5)], late + 6), 1);
        let stamp = late + 7;
        assert_eq!(drain_queue(&mut f, &[(stamp, stamp + TTL_NS)], stamp + TTL_NS + 1), 0);
        assert_eq!(f.counts(), (2, 2, 0));
    }

    #[test]
    fn recheck_before_positive_write_but_never_block_withdrawal() {
        for now in [99, 100 + TTL_NS, 101 + TTL_NS] {
            let mut f = Feedback::default();
            assert_eq!(drain_queue(&mut f, &[(100, 100)], 100), 1);
            let live = now == 100 + TTL_NS;
            let status = f.commit_floor(128, || now, || {
                assert!(live);
                0
            });
            assert_eq!(status, live.then_some(0));
            assert_eq!(f.commit_floor(0, || panic!(), || 0), Some(0));
            assert_eq!(f.counts(), (1, 0, u32::from(live)));
        }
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
        assert_eq!(drain_queue(&mut f, &[(10, 11), (20, 23), (20, 24)], 25), 1);
        assert_eq!((f.last_stamp(), f.received_at()), (20, 23));
        assert_eq!(drain_queue(&mut f, &[], 21 + TTL_NS), 0);
        assert_eq!((f.last_stamp(), f.received_at()), (20, 23));
        assert_eq!(f.counts(), (2, 1, 0));
        assert_eq!(f.take_sampling_retry(), None);
    }

    #[cfg(feature = "frame-probe")]
    #[test]
    fn only_one_expiry_followed_by_a_fresh_packet_can_report_a_retry() {
        let mut f = Feedback::default();
        let late = 101 + TTL_NS;
        assert_eq!(drain_queue(&mut f, &[(100, late)], late), 0);
        assert_eq!(f.take_expired_times(), Some((100, late)));
        assert_eq!(f.take_sampling_retry(), None);
        assert_eq!(drain_queue(&mut f, &[(late, late + 1)], late + 2), 1);
        assert_eq!(f.take_sampling_retry(), Some((late, late + 1)));
        assert_eq!(drain_queue(&mut f, &[(late + 3, late + 4)], late + 5), 1);
        assert_eq!(f.take_sampling_retry(), None);

        let mut f = Feedback::default();
        assert_eq!(drain_queue(&mut f, &[(100, late), (100, late), (late, late)], late), 1);
        assert_eq!(f.counts(), (1, 2, 0));
        assert_eq!(f.take_sampling_retry(), None);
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
        assert_eq!(ticks, 6);
        assert_eq!(f.counts(), (1, 3, 0));
    }
}
