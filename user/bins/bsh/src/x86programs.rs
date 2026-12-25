//! Archive-manifest program names for the x86 shell: the kernel `bsh-exec`
//! registry is the single source (`type` resolution and Tab completion both
//! read it through `PROCESS_LIST`), so a program added to the archive manifest
//! is discoverable without rebuilding the shell.

/// Parse the kernel's NUL-separated list: drop empty items and anything that is
/// not a manifest-shaped name (`[a-z0-9_-]{1,11}`); keep registry order.
pub fn parse(blob: &[u8]) -> Vec<String> {
    blob.split(|&b| b == 0)
        .filter(|item| !item.is_empty())
        .filter(|item| {
            item.len() <= 11
                && item.iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_' || *b == b'-')
        })
        .map(|item| String::from_utf8(item.to_vec()).expect("ascii name"))
        .collect()
}

/// The kernel registry in manifest order; empty off the x86 guest path.
#[cfg(all(feature = "x86-guest-exec", target_arch = "x86_64", target_env = "musl"))]
pub fn list() -> Vec<String> {
    let mut buf = [0u8; 256];
    let required = berry_sys::x86_guest_programs(&mut buf);
    if required <= 0 || required as usize > buf.len() {
        return Vec::new();
    }
    parse(&buf[..required as usize])
}

#[cfg(not(all(feature = "x86-guest-exec", target_arch = "x86_64", target_env = "musl")))]
pub fn list() -> Vec<String> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_order_is_kept_and_garbage_is_dropped() {
        let names = parse(b"true\0false\0\0Bad\0way_toolong1\0seq\0");
        assert_eq!(names, ["true", "false", "seq"]);
        assert!(parse(b"").is_empty());
        assert!(parse(b"\0\0").is_empty());
    }
}
