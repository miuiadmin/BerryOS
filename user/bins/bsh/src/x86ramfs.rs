//! RAM files for the x86 shell (`>`, `>>`, `cat`, `rm`, `mkdir`, `cd`, `ls` merge)
//! when there is no fs handle: the kernel's `bsh-ramfs` table is the single
//! source. Paths of ≤ 32 bytes in `/`-separated segments (a trailing slash is a
//! data-less directory entry), ≤ 32 entries of ≤ 64 KiB, lost on reboot; names
//! that match or shadow archive entries are refused (the archive is read-only).
//! The shell's working directory lives here (`cwd`/`set_cwd`): libc has no fs
//! to chdir into on this guest. Every path face resolves once through
//! [`Target`] (absolute display path + kernel key) and reads one directory
//! view ([`dir_view`]) built from both kernel LISTs.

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
    NotEmpty,   // rmdir of a directory that still has entries
    IsDir,      // reading a directory entry as a file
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
            Error::NotEmpty => "directory not empty",
            Error::IsDir => "is a directory",
            Error::Fault => "ram file fault",
        }
    }

    pub fn from_status(status: i32) -> Error {
        match status {
            -2 => Error::NotFound,
            -17 => Error::ReadOnly,
            -21 => Error::IsDir,
            -22 => Error::BadName,
            -27 => Error::TooBig,
            -28 => Error::NoSpace,
            -39 => Error::NotEmpty,
            _ => Error::Fault,
        }
    }

    /// The kernel status this error came from (for callers that route codes
    /// through `ramfs_err_text`).
    pub fn status(self) -> i32 {
        match self {
            Error::NotFound => -2,
            Error::ReadOnly => -17,
            Error::IsDir => -21,
            Error::BadName => -22,
            Error::TooBig => -27,
            Error::NoSpace => -28,
            Error::NotEmpty => -39,
            Error::Fault => -5,
        }
    }
}

/// RAM entry name from an absolute shell path: `/`-separated segments (none
/// empty, `.` or `..`; bytes ≥ 0x20, not DEL), ≤ 32 bytes, no trailing slash.
pub fn path_name(path: &str) -> Option<&str> {
    // Callers resolve relative names against the cwd first; a bare name is
    // accepted as root-relative for the single-segment checks.
    let name = path.strip_prefix('/').unwrap_or(path);
    ((1..=NAME_MAX).contains(&name.len())
        && !name.ends_with('/')
        && name.split('/').all(|seg| {
            !seg.is_empty() && seg != "." && seg != ".." && seg.bytes().all(|b| b >= 0x20 && b != 0x7f)
        }))
        .then_some(name)
}

/// Flat RAM file name (a single segment) — kept for the single-segment checks.
pub fn flat_name(path: &str) -> Option<&str> {
    let name = path_name(path)?;
    (!name.contains('/')).then_some(name)
}

/// Absolute path for `path` relative to `cwd`, with `.` and `..` collapsed
/// (`..` at the root stays at the root); `None` for an empty path.
pub fn resolve(cwd: &str, path: &str) -> Option<String> {
    let joined = if path.starts_with('/') { path.to_owned() } else { format!("{}/{}", cwd.trim_end_matches('/'), path) };
    if joined.is_empty() {
        return None;
    }
    let mut out: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    Some(format!("/{}", out.join("/")))
}

/// One resolution for every x86 path face (`ls`/`cd`/`cat`/`>`/`rm`/`mkdir`/
/// `source`/Tab): the absolute display path and the kernel key — the same
/// path without its leading slash. Callers keep the original input for
/// diagnostics; the key is what the kernel table and the archive table
/// compare against.
pub struct Target {
    /// Absolute path (`/`, `/d/f`): display and the directory view.
    pub abs: String,
    /// Kernel/archive key (`d/f`; empty for the root), never a leading slash.
    pub key: String,
}

impl Target {
    /// Fold `input` against `cwd` (`.` skipped, `..` pops, the root stays the
    /// root); an empty input is the root.
    pub fn parse(cwd: &str, input: &str) -> Target {
        let abs = resolve(cwd, input).unwrap_or_else(|| "/".to_owned());
        Target { key: abs.trim_start_matches('/').to_owned(), abs }
    }
}

/// `mkdir`/`rm` guard (shell design §2.1), decided on the input before any
/// dot folding: the root itself, or a last segment that is `.` or `..`, is
/// `bad path` (code 1) and nothing is touched — after folding, `rm d/.`
/// would delete `d` itself.
pub fn dot_target(input: &str) -> bool {
    input == "/" || matches!(input.rsplit('/').next(), Some(".") | Some(".."))
}

/// The shell's working directory on this guest (process-wide, root at start).
static CWD: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn cwd() -> String {
    let guard = CWD.lock().unwrap();
    if guard.is_empty() { "/".to_owned() } else { guard.clone() }
}

pub fn set_cwd(path: &str) {
    *CWD.lock().unwrap() = path.trim_end_matches('/').to_owned();
}

/// The one directory view shared by `ls`, `cd` and Tab for the absolute
/// `dir`: the names directly under it from both kernel LISTs — archive
/// entries and RAM entries, an explicit (possibly empty) RAM directory
/// included once in its parent. `None` when `dir` is not a directory.
pub fn dir_view(dir: &str) -> Option<Vec<String>> {
    let target = Target::parse("", dir);
    crate::x86archive::dir_view(&crate::x86archive::list(), &list(), &target.key)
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
    let Some(flat) = path_name(name) else { return Err(Error::BadName) };
    if list().iter().any(|n| n == &format!("{flat}/")) {
        return Err(Error::IsDir);
    }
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

/// Raw write of an already-validated entry name (files and `dir/` entries).
#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
fn write_raw(entry: &str, data: &[u8], append: bool) -> Result<(), Error> {
    let status = berry_sys::x86_ramfs_write(entry.as_bytes(), data, append);
    if status == 0 { Ok(()) } else { Err(Error::from_status(status)) }
}

#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn write(name: &str, data: &[u8], append: bool) -> Result<(), Error> {
    write_raw(path_name(name).ok_or(Error::BadName)?, data, append)
}

#[cfg(not(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl")))]
pub fn write(_name: &str, _data: &[u8], _append: bool) -> Result<(), Error> {
    Err(Error::NotFound)
}

/// Create a directory entry (`d/`, data-less); parents must exist.
#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn mkdir(path: &str) -> Result<(), Error> {
    write_raw(&format!("{}/", path_name(path).ok_or(Error::BadName)?), &[], false)
}

#[cfg(not(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl")))]
pub fn mkdir(_path: &str) -> Result<(), Error> {
    Err(Error::NotFound)
}

/// Remove a file, or the directory entry of that name (only when empty).
#[cfg(all(feature = "x86-guest-ramfs", target_arch = "x86_64", target_env = "musl"))]
pub fn remove(name: &str) -> Result<(), Error> {
    let entry = path_name(name).ok_or(Error::BadName)?;
    let status = berry_sys::x86_ramfs_remove(entry.as_bytes());
    if status == 0 {
        return Ok(());
    }
    Err(Error::from_status(status))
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
        assert_eq!(flat_name("/d/f"), None, "single segment only");
        assert_eq!(flat_name("/"), None);
        assert_eq!(flat_name("/."), None);
        assert_eq!(flat_name("/.."), None);
        assert_eq!(flat_name("/a b\tc"), None, "control bytes");
        assert_eq!(flat_name("/a b"), Some("a b"));
    }

    #[test]
    fn paths_keep_segments_and_reject_odd_shapes() {
        assert_eq!(path_name("/d/f"), Some("d/f"));
        assert_eq!(path_name("/a/b/c/"), None, "trailing slash = directory entry, never a file name");
        assert_eq!(path_name("/d//f"), None, "empty segment");
        assert_eq!(path_name("/d/./f"), None);
        assert_eq!(path_name(&format!("/d/{}", "a".repeat(30))), Some(&format!("d/{}", "a".repeat(30))[..]), "32 bytes fit");
        assert_eq!(path_name(&format!("/d/{}", "a".repeat(31))), None, "33 bytes exceed the cap");
        assert_eq!(path_name("/d/"), None);
        assert_eq!(path_name(""), None);
    }

    #[test]
    fn resolve_collapses_dots_against_the_cwd() {
        assert_eq!(resolve("/", "/d/f").as_deref(), Some("/d/f"));
        assert_eq!(resolve("/d", "f").as_deref(), Some("/d/f"));
        assert_eq!(resolve("/d", "../etc/x").as_deref(), Some("/etc/x"));
        assert_eq!(resolve("/", "../../x").as_deref(), Some("/x"), ".. at the root stays at the root");
        assert_eq!(resolve("/a/b", "./c/../d/./e").as_deref(), Some("/a/b/d/e"));
        assert_eq!(resolve("/d", "").as_deref(), Some("/d"));
    }

    #[test]
    fn status_round_trips_every_error() {
        for e in [Error::NotFound, Error::ReadOnly, Error::IsDir, Error::BadName, Error::TooBig, Error::NoSpace, Error::NotEmpty, Error::Fault] {
            assert_eq!(Error::from_status(e.status()), e);
        }
    }

    #[test]
    fn one_target_carries_the_display_path_and_the_kernel_key() {
        for (cwd, input, abs, key) in [
            ("/", "/etc/motd", "/etc/motd", "etc/motd"),
            ("/etc", "motd", "/etc/motd", "etc/motd"),
            ("/etc", "../etc/motd", "/etc/motd", "etc/motd"),
            ("/v", "./note", "/v/note", "v/note"),
            ("/v", "../etc/", "/etc", "etc"),
            ("/d", "", "/d", "d"),
            ("/", ".", "/", ""),
            ("/a/b", "../../..", "/", ""),
        ] {
            let t = Target::parse(cwd, input);
            assert_eq!((t.abs.as_str(), t.key.as_str()), (abs, key), "{input:?} from {cwd}");
            if !t.key.is_empty() {
                assert_eq!(path_name(&t.abs), Some(t.key.as_str()), "the RAM face compares the same key");
            }
        }
    }

    #[test]
    fn dot_targets_are_refused_before_folding() {
        for input in ["/", ".", "..", "/.", "/..", "d/.", "d/..", "./..", "/v/.", "d/../.."] {
            assert!(dot_target(input), "{input}");
        }
        for input in ["d", "/d", "a/../b", "...", ".hid", "a..b", "d/..."] {
            assert!(!dot_target(input), "{input}");
        }
    }

    #[test]
    fn the_directory_view_reads_both_kernel_lists() {
        // Off the x86 guest both kernel LISTs are empty: the root is a
        // directory and nothing below it exists.
        assert_eq!(dir_view("/"), Some(Vec::<String>::new()));
        assert_eq!(dir_view(""), Some(Vec::<String>::new()));
        assert!(dir_view("/d").is_none() && dir_view("/d/").is_none());
        assert!(dir_view("/bi").is_none(), "a partial segment is not a directory");
    }

    #[test]
    fn kernel_statuses_map_to_shell_texts() {
        for (status, text) in [(-2, "not found"), (-17, "read-only archive"), (-22, "bad path"),
                               (-27, "too big"), (-28, "no space"), (-14, "ram file fault")] {
            assert_eq!(Error::from_status(status).text(), text);
        }
    }
}
