//! Small, explicit host inputs: check and read the same open file, even if the
//! path changes. On Unix a substituted FIFO must not block the open itself.

use crate::error::{BerryError, Result};
use std::fs::OpenOptions;
use std::io::Read;
use std::path::Path;

pub(crate) fn read(path: &Path, bound: usize, kind: &str) -> Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(BerryError::device(format!(
            "{kind} input must be a regular file"
        )));
    }
    let too_large = || BerryError::protocol(format!("{kind} exceeds {bound} bytes"));
    if meta.len() > bound as u64 {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take((bound + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > bound {
        return Err(too_large());
    }
    Ok(bytes)
}
