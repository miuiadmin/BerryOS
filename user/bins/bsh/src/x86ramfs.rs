//! RAM files for the x86 shell (`>`, `>>`, `cat`, `rm`, `ls` merge) when there is
//! no fs handle: the kernel's `bsh-ramfs` table is the single source. Flat
//! namespace (no directories), ≤ 32 files of ≤ 64 KiB, lost on reboot; a name
//! that matches an archive entry is refused (the archive is read-only).

/// One kernel read (and the parent-page validation) is bounded to 256 bytes.
pub const CHUNK: usize = 256;
/// Largest RAM file (kernel `RAMFS_FILE_MAX`).
pub const FILE_MAX: usize = 64 * 1024;
/// Longest RAM file name (kernel `RAMFS_NAME_MAX`).
pub const NAME_MAX: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotFound,
    ReadOnly,   // name shadows an archive entry
    BadName,
    TooBig,
    NoSpace,
    Fault,
}

impl Error {
    pub fn text(self) -> &'static str {
        match self {
            Error::NotFound => "not found",
            Error::ReadOnly => "read-only archive",
            Error::BadName => "bad path",
            Error::TooBig => "too big",
            Error::NoSpace => "no space",
            Error::Fault => "ram file fault",
        }
    }

    pub fn from_status(status: i32) -> Error {
        match status {
            -2 => Error::NotFound,
            -17 => Error::ReadOnly,
            -22 => Error::BadName,
            -27 => Error::TooBig,
            -28 => Error::NoSpace,
            _ => Error::Fault,
        }
    }
}

/// Flat RAM file name from a shell path: a leading `/` is the root, anything
/// deeper (or `.`, `..`, control bytes, > 32 bytes) is not a RAM file name.
pub fn flat_name(path: &str) -> Option<&str> {
    let name = path.strip_prefix('/').unwrap_or(path);
    ((1..=NAME_MAX).contains(&name.len())
        && !name.contains('/')
        && name != "."
        && name != ".."
        && name.bytes().all(|b| b >= 0x20 && b != 0x7f))
        .then_some(name)
}

/// Merge archive and RAM names for `ls` (order kept; `ls_of` dedupes/sorts).
pub fn merged_names(archive: &[String], ram: &[String]) -> Vec<String> {
    let mut out = archive.to_vec();
    out.extend(ram.iter().filter(|n| !archive.contains(n)).cloned());
    out
}

#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn list() -> Vec<String> {
    let mut probe = [0u8; 0];
    let required = berry_sys::x86_ramfs_list(&mut probe);
    if required <= 0 || required as usize > 32 * (NAME_MAX + 1) {
        return Vec::new();
    }
    let mut buf = vec![0u8; required as usize];
    if berry_sys::x86_ramfs_list(&mut buf) != required {
        return Vec::new();
    }
    buf.split(|&b| b == 0)
        .filter(|item| !item.is_empty())
        .filter_map(|item| core::str::from_utf8(item).ok())
        .map(str::to_owned)
        .collect()
}

#[cfg(not(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl")))]
pub fn list() -> Vec<String> {
    Vec::new()
}

#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn read(name: &str) -> Result<Vec<u8>, Error> {
    let Some(flat) = flat_name(name) else { return Err(Error::BadName) };
    let mut data = Vec::new();
    let mut chunk = [0u8; CHUNK];
    loop {
        let n = berry_sys::x86_ramfs_read(flat.as_bytes(), data.len(), &mut chunk);
        match n {
            0 => return Ok(data),
            n if n > 0 => {
                if data.len() + n as usize > FILE_MAX {
                    return Err(Error::TooBig);
                }
                data.extend_from_slice(&chunk[..n as usize]);
            }
            n => return Err(Error::from_status(n as i32)),
        }
    }
}

#[cfg(not(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl")))]
pub fn read(_name: &str) -> Result<Vec<u8>, Error> {
    Err(Error::NotFound)
}

#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn write(name: &str, data: &[u8], append: bool) -> Result<(), Error> {
    let Some(flat) = flat_name(name) else { return Err(Error::BadName) };
    let status = berry_sys::x86_ramfs_write(flat.as_bytes(), data, append);
    if status == 0 { Ok(()) } else { Err(Error::from_status(status)) }
}

#[cfg(not(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl")))]
pub fn write(_name: &str, _data: &[u8], _append: bool) -> Result<(), Error> {
    Err(Error::NotFound)
}

#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn remove(name: &str) -> Result<(), Error> {
    let Some(flat) = flat_name(name) else { return Err(Error::BadName) };
    let status = berry_sys::x86_ramfs_remove(flat.as_bytes());
    if status == 0 { Ok(()) } else { Err(Error::from_status(status)) }
}

#[cfg(not(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl")))]
pub fn remove(_name: &str) -> Result<(), Error> {
    Err(Error::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_names_reject_directories_and_odd_shapes() {
        assert_eq!(flat_name("/n.txt"), Some("n.txt"));
        assert_eq!(flat_name("n.txt"), Some("n.txt"));
        let longest = "a".repeat(32);
        assert_eq!(flat_name(&format!("/{}", longest)), Some(longest.as_str()));
        assert_eq!(flat_name(&format!("/{}", "a".repeat(33))), None, "kernel name cap");
        assert_eq!(flat_name("/d/f"), None, "no directories");
        assert_eq!(flat_name("/"), None);
        assert_eq!(flat_name("/."), None);
        assert_eq!(flat_name("/.."), None);
        assert_eq!(flat_name("/a b\tc"), None, "control bytes");
        assert_eq!(flat_name("/a b"), Some("a b"));
    }

    #[test]
    fn merged_listing_keeps_archive_then_new_ram_names() {
        let archive = [".berryver".to_owned(), "bin".to_owned(), "etc".to_owned()];
        let ram = ["n.txt".to_owned(), "etc".to_owned()];
        assert_eq!(merged_names(&archive, &ram), [".berryver", "bin", "etc", "n.txt"]);
    }

    #[test]
    fn kernel_statuses_map_to_shell_texts() {
        for (status, text) in [(-2, "not found"), (-17, "read-only archive"), (-22, "bad path"),
                               (-27, "too big"), (-28, "no space"), (-14, "ram file fault")] {
            assert_eq!(Error::from_status(status).text(), text);
        }
    }
}
