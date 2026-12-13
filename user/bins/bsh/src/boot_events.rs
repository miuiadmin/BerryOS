//! Stable text projection of one boot event ring snapshot. Not product readiness.

use berry_sys::{boot_ev_hdr_read, boot_rec_read, BOOT_EV_HDR, BOOT_EV_REC, BOOT_EV_RING};
use std::io::{self, Write};

pub fn write_snapshot(out: &mut impl Write, bytes: &[u8], count: usize) -> io::Result<()> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid boot event snapshot");
    if count > BOOT_EV_RING {
        return Err(invalid());
    }
    let header = bytes.get(..BOOT_EV_HDR).ok_or_else(invalid)?;
    let cursor = boot_ev_hdr_read(header.try_into().map_err(|_| invalid())?);
    let records = bytes
        .get(BOOT_EV_HDR..BOOT_EV_HDR + count * BOOT_EV_REC)
        .ok_or_else(invalid)?;
    writeln!(out, "boot-events.v1 count={count} cursor={cursor}")?;
    for record in records.chunks_exact(BOOT_EV_REC) {
        let bytes = record.try_into().map_err(|_| invalid())?;
        let r = boot_rec_read(bytes);
        writeln!(out, "id={} arg={} t_ns={}", r.id, r.arg, r.t_ns)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_sys::{boot_ev_hdr_write, boot_rec_write, BootRec};

    #[test]
    fn renders_records_in_ring_order_with_an_explicit_record_count() {
        let mut bytes = [0; BOOT_EV_HDR + BOOT_EV_REC * 2];
        boot_ev_hdr_write(42, (&mut bytes[..BOOT_EV_HDR]).try_into().unwrap());
        boot_rec_write(
            &BootRec {
                id: 7,
                arg: 12,
                t_ns: 200,
            },
            (&mut bytes[BOOT_EV_HDR..BOOT_EV_HDR + BOOT_EV_REC])
                .try_into()
                .unwrap(),
        );
        let mut out = Vec::new();
        write_snapshot(&mut out, &bytes, 1).unwrap();
        assert_eq!(
            out,
            b"boot-events.v1 count=1 cursor=42\nid=7 arg=12 t_ns=200\n"
        );
    }

    #[test]
    fn distinguishes_empty_snapshot_from_invalid_lengths() {
        let mut out = Vec::new();
        for (bytes, count) in [
            (&[0; BOOT_EV_HDR - 1][..], 0),
            (&[0; BOOT_EV_HDR][..], 1),
            (&[][..], BOOT_EV_RING + 1),
        ] {
            assert_eq!(
                write_snapshot(&mut out, bytes, count).unwrap_err().kind(),
                io::ErrorKind::InvalidData
            );
            assert!(out.is_empty());
        }
        write_snapshot(&mut out, &[0; BOOT_EV_HDR], 0).unwrap();
        assert_eq!(out, b"boot-events.v1 count=0 cursor=0\n");
    }
}
