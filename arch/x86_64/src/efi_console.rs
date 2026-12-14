//! Fixed, single-execution EFI console. No slots are transferable or recycled.
//! The identifiers are not secrets: authority lives in the kernel, not the word.
use core::sync::atomic::{AtomicU8, Ordering::Relaxed};

const PENDING: u8 = 1;
const CLAIMED: u8 = 2;
const INPUT: u8 = 4;
const OUTPUT: u8 = 8;
const DEAD: u8 = 16;
const STDOUT: u64 = 1;
const STDIN: u64 = 2;
const BAD_HANDLE: u64 = (-9i64) as u64;
const ACCESS_DENIED: u64 = (-13i64) as u64;

pub struct Console(AtomicU8);

impl Console {
    pub const fn new() -> Self {
        Self(AtomicU8::new(0))
    }

    pub fn begin(&self) -> bool {
        self.0
            .compare_exchange(0, PENDING, Relaxed, Relaxed)
            .is_ok()
    }

    pub fn claim(&self) -> u64 {
        if self
            .0
            .compare_exchange(PENDING, CLAIMED | INPUT | OUTPUT, Relaxed, Relaxed)
            .is_ok()
        {
            STDOUT | (STDIN << 32)
        } else {
            ACCESS_DENIED
        }
    }

    fn slot(handle: u64) -> Result<u8, u64> {
        match handle {
            STDIN => Ok(INPUT),
            STDOUT => Ok(OUTPUT),
            _ => Err(BAD_HANDLE),
        }
    }

    fn require(&self, handle: u64, direction: u8) -> Result<(), u64> {
        let slot = Self::slot(handle)?;
        if self.0.load(Relaxed) & slot == 0 {
            return Err(BAD_HANDLE);
        }
        if direction != slot {
            return Err(ACCESS_DENIED);
        }
        Ok(())
    }

    // Device access follows immediately in the same IRQ-off execution context.
    pub fn read(&self, handle: u64) -> Result<(), u64> {
        self.require(handle, INPUT)
    }

    pub fn write(&self, packed: u64) -> Result<u64, u64> {
        self.require(packed >> 32, OUTPUT)?;
        // Keep the entire low word for the existing byte-domain guard.
        Ok(packed & 0xffff_ffff)
    }

    pub fn close(&self, handle: u64) -> u64 {
        let Ok(slot) = Self::slot(handle) else {
            return BAD_HANDLE;
        };
        if self.0.fetch_and(!slot, Relaxed) & slot != 0 {
            0
        } else {
            BAD_HANDLE
        }
    }

    /// Always revoke; success also requires explicit close of both claimed slots.
    pub fn finish(&self) -> bool {
        self.0.swap(DEAD, Relaxed) == CLAIMED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_ambient_access_or_reissue() {
        let c = Console::new();
        assert_eq!(c.claim(), ACCESS_DENIED);
        assert!(c.begin());
        assert!(!c.begin());
        assert_eq!(c.read(STDIN), Err(BAD_HANDLE));
        assert_eq!(c.write(STDOUT << 32 | 65), Err(BAD_HANDLE));
        assert_eq!(c.close(STDOUT), BAD_HANDLE);
        let pair = c.claim();
        assert_eq!(pair, STDOUT | STDIN << 32);
        assert_eq!(c.claim(), ACCESS_DENIED);
        assert_eq!(c.write(STDIN << 32 | 65), Err(ACCESS_DENIED));
        assert_eq!(c.read(STDOUT), Err(ACCESS_DENIED));
        assert_eq!(c.read(STDIN), Ok(()));
        assert_eq!(c.write(STDOUT << 32 | 0x141), Ok(0x141));
        for bad in [0, 3, 1 << 32 | STDIN, u64::MAX] {
            assert_eq!(c.close(bad), BAD_HANDLE);
            assert_eq!(c.read(bad), Err(BAD_HANDLE));
        }
        assert_eq!(c.close(STDIN), 0);
        assert_eq!(c.close(STDIN), BAD_HANDLE);
        assert_eq!(c.read(STDIN), Err(BAD_HANDLE));
        assert_eq!(c.write(STDOUT << 32 | 65), Ok(65));
        assert_eq!(c.close(STDOUT), 0);
        assert_eq!(c.write(STDOUT << 32 | 65), Err(BAD_HANDLE));
        assert_eq!(c.claim(), ACCESS_DENIED);
        assert!(c.finish());
        assert!(!c.begin());
        assert_eq!(c.claim(), ACCESS_DENIED);
    }

    #[test]
    fn premature_exit_revokes_without_certifying_cleanup() {
        for close in [None, Some(STDOUT), Some(STDIN)] {
            let c = Console::new();
            assert!(c.begin());
            c.claim();
            if let Some(h) = close {
                assert_eq!(c.close(h), 0);
            }
            assert!(!c.finish());
            assert_eq!(c.read(STDIN), Err(BAD_HANDLE));
            assert_eq!(c.write(STDOUT << 32 | 65), Err(BAD_HANDLE));
            assert_eq!(c.claim(), ACCESS_DENIED);
            assert!(!c.finish());
        }
        let c = Console::new();
        assert!(c.begin());
        assert!(!c.finish());
    }
}
