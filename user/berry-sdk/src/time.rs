//! 单调时间门面。
//!
//! Host builds use [`std::time::Instant`].  BerryOS musl builds use the
//! existing `berry-libc` monotonic clock family; this module adds no syscall
//! or wire surface.  All values are nanoseconds and are monotonic within a
//! process.

#[cfg(not(target_env = "musl"))]
use std::sync::OnceLock;

/// A captured point on the BerryOS monotonic clock.
pub struct Instant {
    #[cfg(not(target_env = "musl"))]
    inner: std::time::Instant,
    #[cfg(target_env = "musl")]
    start_ns: u64,
}

#[cfg(target_env = "musl")]
fn clock_now_ns() -> u64 {
    let mut ts = berry_libc::sys::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if berry_libc::sys::clock_gettime(berry_libc::sys::CLOCK_MONOTONIC_LINUX, &mut ts) != 0
        || ts.tv_sec < 0
        || ts.tv_nsec < 0
    {
        return 0;
    }
    (ts.tv_sec as u64)
        .saturating_mul(1_000_000_000)
        .saturating_add(ts.tv_nsec as u64)
}

#[cfg(not(target_env = "musl"))]
fn host_epoch() -> &'static OnceLock<std::time::Instant> {
    static EPOCH: OnceLock<std::time::Instant> = OnceLock::new();
    &EPOCH
}

#[cfg(not(target_env = "musl"))]
fn clock_now_ns() -> u64 {
    host_epoch()
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_nanos()
        .min(u128::from(u64::MAX)) as u64
}

impl Instant {
    /// Capture the current monotonic time.
    pub fn now() -> Self {
        #[cfg(not(target_env = "musl"))]
        {
            return Self {
                inner: std::time::Instant::now(),
            };
        }
        #[cfg(target_env = "musl")]
        {
            Self {
                start_ns: clock_now_ns(),
            }
        }
    }

    /// Return nanoseconds elapsed since this instant was captured.
    pub fn elapsed_ns(&self) -> u64 {
        #[cfg(not(target_env = "musl"))]
        {
            return self.inner.elapsed().as_nanos().min(u128::from(u64::MAX)) as u64;
        }
        #[cfg(target_env = "musl")]
        {
            clock_now_ns().saturating_sub(self.start_ns)
        }
    }

    /// Return the current monotonic uptime in nanoseconds.
    pub fn uptime_ns() -> u64 {
        clock_now_ns()
    }

    /// Alias for [`Instant::uptime_ns`].
    pub fn monotonic() -> u64 {
        Self::uptime_ns()
    }
}

/// Return elapsed nanoseconds for a captured instant.
pub fn elapsed_ns(since: &Instant) -> u64 {
    since.elapsed_ns()
}

/// Return current monotonic uptime in nanoseconds.
pub fn uptime_ns() -> u64 {
    Instant::uptime_ns()
}

/// Return current monotonic time in nanoseconds.
pub fn monotonic() -> u64 {
    Instant::monotonic()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instant_elapsed_is_monotonic() {
        let start = Instant::now();
        let first = start.elapsed_ns();
        let second = elapsed_ns(&start);
        assert!(second >= first);
    }

    #[test]
    fn clock_functions_are_monotonic() {
        let first = uptime_ns();
        let second = monotonic();
        assert!(second >= first);
        let first_method = Instant::monotonic();
        let second_method = Instant::uptime_ns();
        assert!(second_method >= first_method);
    }
}
