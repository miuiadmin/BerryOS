//! fsmgr 单代监督。仅接收父表仍持有的端点；已迁出的 gift 不在这里回收。
use crate::apptail::{DiagPort, DiagSend};
use berry_sys::Handle;
use core::sync::atomic::{AtomicU32, Ordering};

pub fn collect<T>(
    slot: &mut Option<T>,
    terminated: impl FnOnce(&T) -> bool,
    control: &AtomicU32,
    public: &AtomicU32,
    mut close: impl FnMut(Handle),
    reap: impl FnOnce(T) -> i32,
) -> Option<i32> {
    if !terminated(slot.as_ref()?) {
        return None;
    }
    let child = slot.take()?;
    let ctl = control.swap(0, Ordering::Relaxed);
    let src = public.swap(0, Ordering::Relaxed);
    if ctl != 0 {
        close(ctl);
    }
    if src != 0 && src != ctl {
        close(src);
    }
    Some(reap(child))
}

/// 固定单行只需一位待发，复用稳态诊断端口及 console 可写槽。
pub fn flush(pending: &mut bool, port: &mut impl DiagPort) {
    if *pending {
        *pending = matches!(port.try_send(b"eco: fsmgr exited\n"), DiagSend::Busy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_once_even_on_clean_exit() {
        for (ctl, src, expected) in [(1, 2, vec![1, 2]), (1, 0, vec![1]), (1, 1, vec![1])] {
            let control = AtomicU32::new(ctl);
            let public = AtomicU32::new(src);
            let mut slot = Some(42);
            let mut closed = Vec::new();
            for (dead, result) in [(false, None), (true, Some(0)), (true, None)] {
                assert_eq!(
                    collect(
                        &mut slot,
                        |_| dead,
                        &control,
                        &public,
                        |h| {
                            assert_eq!(control.load(Ordering::Relaxed), 0);
                            assert_eq!(public.load(Ordering::Relaxed), 0);
                            closed.push(h);
                        },
                        |child| {
                            assert_eq!(child, 42);
                            0
                        },
                    ),
                    result
                );
                assert_eq!(slot.is_none(), dead);
                if !dead {
                    assert!(closed.is_empty());
                }
            }
            assert_eq!(closed, expected);
        }
    }

    #[test]
    fn absent_never_probes_and_failed_exit_preserves_code() {
        let mut slot = None;
        for code in [None, Some(42)] {
            slot = slot.or(code);
            assert_eq!(
                collect(
                    &mut slot,
                    |_| code.is_some().then_some(true).unwrap(),
                    &AtomicU32::new(0),
                    &AtomicU32::new(0),
                    |_| unreachable!(),
                    |c| c,
                ),
                code
            );
        }
    }

    #[test]
    fn busy_retries_without_duplicate() {
        struct Port(usize);
        impl DiagPort for Port {
            fn try_send(&mut self, frame: &[u8]) -> DiagSend {
                assert_eq!(frame, b"eco: fsmgr exited\n");
                self.0 += 1;
                match self.0 {
                    1 => DiagSend::Busy,
                    2 => DiagSend::Sent,
                    _ => unreachable!(),
                }
            }
            fn now_ns(&mut self) -> u64 {
                unreachable!()
            }
            fn wait_writable(&mut self, _: u64) -> bool {
                unreachable!()
            }
        }
        let mut port = Port(0);
        let mut pending = true;
        for expected in [true, false, false] {
            flush(&mut pending, &mut port);
            assert_eq!(pending, expected);
        }
    }
}
