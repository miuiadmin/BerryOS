//! Read-only access to the EFI-retained newc volume. Only a byte is returned;
//! neither user addresses nor device addresses cross this ABI.
use core::sync::atomic::{AtomicUsize, Ordering};

static BASE: AtomicUsize = AtomicUsize::new(0);
static LEN: AtomicUsize = AtomicUsize::new(0);

pub fn publish(archive: &'static [u8]) {
    BASE.store(archive.as_ptr() as usize, Ordering::Relaxed);
    LEN.store(archive.len(), Ordering::Release);
}

pub fn byte(arg: u64) -> u64 {
    const EOF: u64 = 256;
    const BINARY: u64 = 257;
    if arg >> 23 != 0 {
        return EOF;
    }
    let Some(data) = archive() else { return EOF };
    let Some(Ok(file)) = berry_loader::cpio_walk(data).nth((arg >> 17) as usize) else {
        return EOF;
    };
    let pos = (arg & 0xffff) as usize;
    let bytes = if arg & 0x10000 == 0 {
        file.name.as_bytes()
    } else {
        if file.mode & berry_loader::CPIO_MODE_TYPE_MASK != berry_loader::CPIO_MODE_REG
            || file.data.len() > 4096
        {
            return BINARY;
        }
        if pos == 0 && !file.data.iter().all(|&b| matches!(b, b'\n' | 32..=126)) {
            return BINARY;
        }
        file.data
    };
    bytes.get(pos).map_or(EOF, |&v| u64::from(v))
}

pub fn archive() -> Option<&'static [u8]> {
    let len = LEN.load(Ordering::Acquire);
    if len == 0 {
        return None;
    }
    // publish is called once with a permanent, supervisor-only EFI allocation.
    Some(unsafe { core::slice::from_raw_parts(BASE.load(Ordering::Relaxed) as *const u8, len) })
}
