//! Compare shell uname output with the system version stamped into the booted archive.

/// utsname.machine of the libc shim this shell links (twin of
/// `berry_libc::sys::UNAME_MACHINE_STR`; the host test build does not link the
/// shim, so both derive from the same `target_arch` fact). uname identity must
/// follow the guest, never a hard-coded architecture.
const UNAME_MACHINE: &str = if cfg!(target_arch = "x86_64") { "x86_64" } else { "aarch64" };

/// Archive stamp: `IDENT|level N|vVERSION`; shell output has one trailing LF.
pub fn uname_matches_archive(line: &[u8], stamp: &[u8]) -> bool {
    let machine = UNAME_MACHINE.as_bytes();
    let Some(release) = line
        .strip_prefix(b"BerryOS ")
        .and_then(|s| s.strip_prefix(machine))
        .and_then(|s| s.strip_prefix(b" "))
        .and_then(|s| s.strip_suffix(b"\n"))
    else {
        return false;
    };
    let mut fields = stamp.split(|&b| b == b'|');
    let (Some(ident), Some(level), Some(version), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return false;
    };
    let Some(level) = level.strip_prefix(b"level ") else {
        return false;
    };
    let Some(version) = version.strip_prefix(b"v") else {
        return false;
    };
    !ident.is_empty()
        && !level.is_empty()
        && level.iter().all(u8::is_ascii_digit)
        && !version.is_empty()
        && version
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(b))
        && release == version
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The expected uname line for this build's target machine.
    fn line(version: &str) -> Vec<u8> {
        format!("BerryOS {UNAME_MACHINE} {version}\n").into_bytes()
    }

    #[test]
    fn stable_and_beta_must_match_exactly() {
        let stable = b"abc123|level 1|v0.2.0";
        let beta = b"abc123|level 1|v0.2.1-beta.2";
        assert!(uname_matches_archive(&line("0.2.0"), stable));
        assert!(uname_matches_archive(&line("0.2.1-beta.2"), beta));
        assert!(!uname_matches_archive(&line("0.2.1-beta.1"), beta));
        assert!(!uname_matches_archive(&line("0.2.1"), beta));
    }

    #[test]
    fn the_other_architecture_is_not_this_guest() {
        let stable = b"abc123|level 1|v0.2.0";
        let other = if cfg!(target_arch = "x86_64") { "aarch64" } else { "x86_64" };
        assert!(!uname_matches_archive(
            format!("BerryOS {other} 0.2.0\n").as_bytes(),
            stable
        ));
    }

    #[test]
    fn malformed_records_are_not_equal() {
        let line = line("0.2.0");
        for stamp in [
            &b"abc123|v0.2.0"[..],
            b"abc123|level 1|v0.2.0\n",
            b"abc123|level x|v0.2.0",
            b"abc123|level 1|v0.2.0|extra",
        ] {
            assert!(!uname_matches_archive(&line, stamp));
        }
        assert!(!uname_matches_archive(
            &[line.as_slice(), b"\n"].concat(),
            b"abc123|level 1|v0.2.0"
        ));
    }
}
