//! Read-only archive view for the x86 shell (`ls`, `cat`, Tab path completion)
//! when there is no fs handle: the kernel's `bsh-archive` table is the single
//! source (`ARCHIVE_LIST` / `ARCHIVE_READ`), the shell keeps no second copy.
//! Directories are derived from entry paths (no directory entries exist), the
//! cwd stays `/`, and there is no write face.

/// One kernel read (and the parent-page validation) is bounded to 256 bytes.
pub const CHUNK: usize = 256;
/// Largest entry `cat` materialises (the archive's own files are far smaller).
pub const READ_MAX: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadError {
    NotFound,
    TooBig,
    Fault,
}

impl ReadError {
    pub fn text(self) -> &'static str {
        match self {
            ReadError::NotFound => "not found",
            ReadError::TooBig => "too big",
            ReadError::Fault => "archive read failed",
        }
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && !name.starts_with('/')
        && name.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
        && name.bytes().all(|b| b >= 0x20 && b != 0x7f)
}

/// Parse the kernel's NUL-separated entry list: keep archive order, drop
/// anything that is not an archive-shaped relative path.
pub fn parse_list(blob: &[u8]) -> Vec<String> {
    blob.split(|&b| b == 0)
        .filter_map(|item| core::str::from_utf8(item).ok())
        .filter(|item| valid_name(item))
        .map(str::to_owned)
        .collect()
}

/// Normalise a user path for the archive view: `""`, `"."` and `"/"` are the
/// root; a trailing `/` is dropped; absolute and relative paths coincide (cwd
/// is the root). Returns `None` for anything but a plain path.
pub fn normalize_dir(dir: &str) -> Option<String> {
    if dir.is_empty() || dir == "." || dir == "/" {
        return Some(String::new());
    }
    let trimmed = dir.strip_prefix('/').unwrap_or(dir);
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    if trimmed.is_empty() || dir.starts_with("//") || dir.contains("//") {
        return None;
    }
    valid_name(trimmed).then(|| trimmed.to_owned())
}

/// Names directly under `dir` (one level, sorted, deduplicated): the immediate
/// path segment of every entry below it. `None` when no entry lives under
/// `dir` (unknown directory, or `dir` is a file).
pub fn ls_of(names: &[String], dir: &str) -> Option<Vec<String>> {
    let base = normalize_dir(dir)?;
    let mut out: Vec<String> = Vec::new();
    for name in names {
        let rest = if base.is_empty() {
            name.as_str()
        } else {
            let Some(rest) = name.strip_prefix(&base) else { continue };
            if rest.is_empty() {
                return None; // `dir` itself is a file
            }
            let Some(rest) = rest.strip_prefix('/') else { continue };
            rest
        };
        if rest.is_empty() {
            return None; // `dir` itself is a file
        }
        let child = rest.split('/').next().unwrap_or("");
        if !out.iter().any(|c| c == child) {
            out.push(child.to_owned());
        }
    }
    // A directory exists only because entries live under it; the root always does.
    if out.is_empty() && !base.is_empty() {
        return None;
    }
    out.sort();
    Some(out)
}

/// Entry names in archive order (empty off the x86 archive path).
#[cfg(all(feature = "x86-guest-archive", target_arch = "x86_64", target_env = "musl"))]
pub fn list() -> Vec<String> {
    let mut probe = [0u8; 0];
    let required = berry_sys::x86_archive_list(&mut probe);
    if required <= 0 || required as usize > 16 * 65 {
        return Vec::new();
    }
    let mut buf = vec![0u8; required as usize];
    let got = berry_sys::x86_archive_list(&mut buf);
    if got != required {
        return Vec::new();
    }
    parse_list(&buf)
}

#[cfg(not(all(feature = "x86-guest-archive", target_arch = "x86_64", target_env = "musl")))]
pub fn list() -> Vec<String> {
    Vec::new()
}

/// Read one whole entry in ≤ 256-byte chunks, bounded by [`READ_MAX`].
#[cfg(all(feature = "x86-guest-archive", target_arch = "x86_64", target_env = "musl"))]
pub fn read(name: &str) -> Result<Vec<u8>, ReadError> {
    if !valid_name(name) || name.len() > 32 {
        return Err(ReadError::NotFound);
    }
    let mut data = Vec::new();
    let mut chunk = [0u8; CHUNK];
    loop {
        let n = berry_sys::x86_archive_read(name.as_bytes(), data.len(), &mut chunk);
        match n {
            0 => return Ok(data),
            n if n > 0 => {
                if data.len() + n as usize > READ_MAX {
                    return Err(ReadError::TooBig);
                }
                data.extend_from_slice(&chunk[..n as usize]);
            }
            -2 => return Err(ReadError::NotFound),
            _ => return Err(ReadError::Fault),
        }
    }
}

#[cfg(not(all(feature = "x86-guest-archive", target_arch = "x86_64", target_env = "musl")))]
pub fn read(_name: &str) -> Result<Vec<u8>, ReadError> {
    Err(ReadError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        [".berryver", "bin/bsh", "bin/true", "bin/false", "bin/sysinfo", "bin/seq", "etc/x86-exec.manifest"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    #[test]
    fn directories_are_derived_from_entry_paths() {
        let n = names();
        assert_eq!(ls_of(&n, "/").unwrap(), [".berryver", "bin", "etc"]);
        assert_eq!(ls_of(&n, "").unwrap(), [".berryver", "bin", "etc"]);
        assert_eq!(ls_of(&n, "bin").unwrap(), ["bsh", "false", "seq", "sysinfo", "true"]);
        assert_eq!(ls_of(&n, "/bin/").unwrap(), ["bsh", "false", "seq", "sysinfo", "true"]);
        assert_eq!(ls_of(&n, "etc").unwrap(), ["x86-exec.manifest"]);
        assert_eq!(ls_of(&n, "etc/").unwrap(), ["x86-exec.manifest"]);
        assert_eq!(ls_of(&n, "bin/").unwrap(), ["bsh", "false", "seq", "sysinfo", "true"]);
        assert!(ls_of(&n, "nosuch").is_none());
        assert!(ls_of(&n, "bin/bsh").is_none(), "a file is not a directory");
        assert!(ls_of(&n, "bin//").is_none());
        assert!(ls_of(&n, "bin/true/").is_none());
        assert!(ls_of(&[], "/").is_some());
    }

    #[test]
    fn list_parsing_keeps_order_and_drops_garbage() {
        let parsed = parse_list(b".berryver\0bin/bsh\0\0../etc\0bad//x\0bin/./x\0etc/x86-exec.manifest\0");
        assert_eq!(parsed, [".berryver", "bin/bsh", "etc/x86-exec.manifest"]);
        assert!(parse_list(b"").is_empty());
        assert!(valid_name("bin/true") && !valid_name("/abs") && !valid_name("a//b") && !valid_name("a/.."));
    }

    #[test]
    fn read_errors_render_like_fs_errors() {
        assert_eq!(ReadError::NotFound.text(), "not found");
        assert_eq!(ReadError::TooBig.text(), "too big");
    }
}
