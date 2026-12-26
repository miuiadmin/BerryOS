//! Bounded file adapter only. Use the existing berryctl parser and telface
//! verifier, including their all-or-nothing framing and redaction checks.
use crate::error::{BerryError, Result};
use berry_telface::syscall_trace::{SyscallTraceRing, SYSCALL_TRACE_CAPACITY};
use std::path::Path;

pub fn read(path: &Path) -> Result<String> {
    let limit = SyscallTraceRing::<SYSCALL_TRACE_CAPACITY>::receipt_len();
    let bytes = crate::bounded_file::read(path, limit, "syscall trace")?;
    parse(&bytes)
}

fn parse(bytes: &[u8]) -> Result<String> {
    berryctl::parse_syscall_trace_receipt(bytes)
        .map_err(|e| BerryError::protocol(format!("invalid syscall trace: {e:?}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use berry_telface::syscall_trace::*;

    #[test]
    fn streamed_wrap_is_byte_identical_to_the_host_codec() {
        let mut ring = SyscallTraceRing::<2>::new();
        ring.set_enabled(true);
        for i in 0..5 {
            let record = SyscallTraceRecordV1::new(
                20 + i,
                4,
                37,
                11,
                0x52,
                SYSCALL_CLASS_CHANNEL.into(),
                &[SyscallTraceArg::scalar(i), SyscallTraceArg::redacted(0)],
                -9,
                9,
            )
            .unwrap();
            assert_eq!(ring.push(record), Some(i));
        }
        let mut bytes = [0; SyscallTraceRing::<2>::receipt_len()];
        let mut wire = [0; SyscallTraceRing::<2>::receipt_len()];
        let n = ring.encode_receipt(&mut bytes).unwrap();
        let (head, body) = wire.split_at_mut(SYSCALL_TRACE_RECEIPT_HDR);
        assert_eq!(ring.encode_header(head), Ok(n));
        for (i, slot) in body.chunks_exact_mut(SYSCALL_TRACE_RECORD_SIZE).enumerate() {
            syscall_trace_record_write(&ring.at(i).unwrap(), slot);
        }
        assert_eq!(wire, bytes);
        let json: serde_json::Value = serde_json::from_str(&parse(&wire).unwrap()).unwrap();
        assert_eq!(json["dropped"], 3);
        assert_eq!(json["seq_gap"], 3);
        assert_eq!(json["records"][0]["seq"], 3);
        assert_eq!(json["records"][1]["args"][0], 4);
        assert!(json["records"][1]["args"][1]["redacted_hash"].is_string());
        assert_eq!(json["records"][1]["errno"], 9);
        // Reject a bad predicate, record sequence/class, unmasked pointer,
        // and both short and long frames. No partial JSON in any failure.
        for offset in [44, 96, 96 + 41, 96 + 56] {
            let mut bad = wire;
            bad[offset] ^= 1;
            assert!(parse(&bad).is_err());
        }
        assert!(parse(&wire[..n - 1]).is_err());
        assert!(parse(&[wire.as_slice(), &[0]].concat()).is_err());
    }

    #[test]
    fn disabled_frame_has_no_records() {
        let ring = SyscallTraceRing::<SYSCALL_TRACE_CAPACITY>::new();
        let mut header = [0; SYSCALL_TRACE_RECEIPT_HDR];
        assert_eq!(
            ring.encode_header(&mut header),
            Ok(SYSCALL_TRACE_RECEIPT_HDR)
        );
        let json: serde_json::Value = serde_json::from_str(&parse(&header).unwrap()).unwrap();
        assert_eq!(json["trace"], "off");
        assert_eq!(json["records"], serde_json::json!([]));
    }
}
