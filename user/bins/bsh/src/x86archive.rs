//! Read-only archive view for the x86 shell (`ls`, `cat`, Tab path completion)
//! when there is no fs handle: the kernel's `bsh-archive` table is the single
//! source (`ARCHIVE_LIST` / `ARCHIVE_READ`), the shell keeps no second copy.
//! The table itself is root-relative and read-only (no archive directory
//! entries exist, no write face); the shell folds a user path against its own
//! cwd once (`x86ramfs::Target`) and hands the key without a leading slash to
//! the same table, so a directory reached through `cd` reads back identical
//! bytes. `ls`, `cd` and Tab share [`dir_view`], built from this table and the
//! RAM table together.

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

/// Normalise a user path for the archive table: `""`, `"."` and `"/"` are the
/// root and a trailing `/` is dropped. The table is root-relative only — a
/// relative path means the root here, never the shell's cwd (the shell folds
/// the cwd in first). Returns `None` for anything but a plain path.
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
    dir_view(names, &[], &base)
}

/// The one single-layer directory view shared by `ls`, `cd` and Tab: the names
/// directly under `key` (already folded, no leading slash), sorted and
/// deduplicated, taken from both kernel LISTs — archive entries and RAM
/// entries. A directory exists because entries live below it, because the RAM
/// table holds its explicit entry (`d/`, possibly empty) or, for the root,
/// always; an explicit empty directory is listed once in its parent. `None`
/// when `key` is not a directory (unknown, or a file).
pub fn dir_view(archive: &[String], ram: &[String], key: &str) -> Option<Vec<String>> {
    if !key.is_empty() && !valid_name(key) {
        return None;
    }
    let mut out: Vec<&str> = Vec::new();
    let mut exists = key.is_empty();
    for name in archive.iter().map(String::as_str).chain(ram.iter().map(String::as_str)) {
        // An explicit RAM directory entry (`d/`) names the directory itself.
        let dir_entry = name.ends_with('/');
        let name = name.strip_suffix('/').unwrap_or(name);
        if name == key {
            if !dir_entry {
                return None; // `key` itself is a file
            }
            exists = true;
            continue;
        }
        let rest = if key.is_empty() {
            name
        } else {
            let Some(rest) = name.strip_prefix(key) else { continue };
            let Some(rest) = rest.strip_prefix('/') else { continue };
            rest
        };
        exists = true;
        let child = rest.split('/').next().unwrap_or("");
        if !out.iter().any(|c| c == &child) {
            out.push(child);
        }
    }
    if !exists {
        return None;
    }
    out.sort_unstable();
    Some(out.into_iter().map(str::to_owned).collect())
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
    fn dir_view_merges_both_lists_and_lists_an_empty_directory_once() {
        let n = names();
        let ram = ["v/".to_owned(), "d/".to_owned(), "d/f".to_owned(), "n".to_owned()];
        // Root: archive names, the RAM file and one line per directory — the
        // empty `v` through its explicit entry, `d` once although it has both.
        assert_eq!(dir_view(&n, &ram, "").unwrap(), [".berryver", "bin", "d", "etc", "n", "v"]);
        assert_eq!(dir_view(&n, &ram, "v").unwrap(), Vec::<String>::new(), "empty in the child");
        assert_eq!(dir_view(&n, &ram, "d").unwrap(), ["f"]);
        assert_eq!(dir_view(&n, &ram, "bin").unwrap(), ["bsh", "false", "seq", "sysinfo", "true"]);
        assert_eq!(dir_view(&n, &ram, "etc").unwrap(), ["x86-exec.manifest"]);
        // The explicit directory is what makes `v` known to the archive-only table.
        assert!(dir_view(&n, &[], "v").is_none());
        assert_eq!(dir_view(&[], &ram, "").unwrap(), ["d", "n", "v"]);
    }

    #[test]
    fn dir_view_refuses_files_partials_and_non_keys() {
        let n = names();
        let ram = ["d/".to_owned(), "d/f".to_owned()];
        assert!(dir_view(&n, &ram, "bin/bsh").is_none(), "a file is not a directory");
        assert!(dir_view(&n, &ram, "d/f").is_none());
        assert!(dir_view(&n, &ram, "bi").is_none(), "a partial segment is not a descendant");
        assert!(dir_view(&n, &ram, "d/f/x").is_none());
        assert!(dir_view(&n, &ram, "nosuch").is_none());
        assert!(dir_view(&n, &ram, "/bin").is_none(), "keys never carry the leading slash");
        assert!(dir_view(&n, &ram, "..").is_none());
        assert!(dir_view(&n, &ram, &"a".repeat(33)).is_none(), "beyond the 32-byte key cap");
    }

    #[test]
    fn read_errors_render_like_fs_errors() {
        assert_eq!(ReadError::NotFound.text(), "not found");
        assert_eq!(ReadError::TooBig.text(), "too big");
    }
}
