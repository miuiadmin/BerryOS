use std::process::Command;

use berry_telface::syscall_trace::{SyscallTraceArg, SyscallTraceRecordV1, SyscallTraceRing, SYSCALL_CLASS_CHANNEL};

fn receipt() -> Vec<u8> {
    let mut ring = SyscallTraceRing::<2>::new();
    ring.set_enabled(true);
    for seq in 3..=4 {
        let record = SyscallTraceRecordV1::new(100 + seq, 4, 7, 3, 0x52,
            SYSCALL_CLASS_CHANNEL as u16,
            &[SyscallTraceArg::scalar(seq), SyscallTraceArg::redacted(seq + 1)], -1, 1).unwrap();
        ring.push(record);
    }
    let mut out = vec![0u8; SyscallTraceRing::<2>::receipt_len()];
    let n = ring.encode_receipt(&mut out).unwrap();
    out.truncate(n);
    out
}

#[test]
fn trace_export_emits_header_then_records_and_propagates_dropped() {
    let dir = std::env::temp_dir().join(format!("berry-trace-export-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("SYSTRACE.BIN");
    std::fs::write(&path, receipt()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_berry"))
        .args(["trace-export", "--input", path.to_str().unwrap(), "--format", "jsonl"])
        .output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let lines: Vec<serde_json::Value> = String::from_utf8(out.stdout).unwrap().lines()
        .map(|line| serde_json::from_str(line).unwrap()).collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["schema"], "berry.syscall-trace.v1");
    assert_eq!(lines[0]["type"], "header");
    assert_eq!(lines[0]["events"], 2);
    assert_eq!(lines[0]["dropped"], 0);
    assert_eq!(lines[1]["seq"], 0);
    assert_eq!(lines[2]["seq"], 1);
    assert!(lines[1]["args"][1]["redacted_hash"].is_string());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn trace_export_rejects_truncation_and_trailing_bytes() {
    let dir = std::env::temp_dir().join(format!("berry-trace-export-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bad.bin");
    let bytes = receipt();
    for suffix in [0usize, 1] {
        let mut sample = bytes.clone();
        if suffix == 0 { sample.truncate(sample.len() - 1); } else { sample.push(0); }
        std::fs::write(&path, sample).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_berry"))
            .args(["trace-export", "--input", path.to_str().unwrap()]).output().unwrap();
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains("berry.syscall-trace.v1"));
    }
    std::fs::remove_dir_all(&dir).ok();
}
