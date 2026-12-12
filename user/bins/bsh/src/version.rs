//! Compare shell uname output with the system version stamped into the booted archive.

/// Archive stamp: `IDENT|level N|vVERSION`; shell output has one trailing LF.
pub fn uname_matches_archive(line: &[u8], stamp: &[u8]) -> bool {
    let Some(release) = line
        .strip_prefix(b"BerryOS aarch64 ")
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

    #[test]
    fn stable_and_beta_must_match_exactly() {
        let stable = b"abc123|level 1|v0.2.0";
        let beta = b"abc123|level 1|v0.2.1-beta.2";
        assert!(uname_matches_archive(b"BerryOS aarch64 0.2.0\n", stable));
        assert!(uname_matches_archive(
            b"BerryOS aarch64 0.2.1-beta.2\n",
            beta
        ));
        assert!(!uname_matches_archive(
            b"BerryOS aarch64 0.2.1-beta.1\n",
            beta
        ));
        assert!(!uname_matches_archive(b"BerryOS aarch64 0.2.1\n", beta));
    }

    #[test]
    fn malformed_records_are_not_equal() {
        let line = b"BerryOS aarch64 0.2.0\n";
        for stamp in [
            &b"abc123|v0.2.0"[..],
            b"abc123|level 1|v0.2.0\n",
            b"abc123|level x|v0.2.0",
            b"abc123|level 1|v0.2.0|extra",
        ] {
            assert!(!uname_matches_archive(line, stamp));
        }
        assert!(!uname_matches_archive(
            b"BerryOS aarch64 0.2.0\n\n",
            b"abc123|level 1|v0.2.0"
        ));
    }
}
