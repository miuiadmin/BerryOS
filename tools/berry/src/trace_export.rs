//! Host-side `berry trace-export` for the x86 FAT16 syscall trace sink.
//!
//! The guest writes the exact `berry.syscall-trace.v1` receipt returned by
//! op=12.  This command verifies that frozen receipt in one pass and renders
//! deterministic JSONL (one header line followed by records in wire order).

use crate::bounded_file::read as read_bounded;
use crate::error::{BerryError, Result};
use berry_telface::syscall_trace::{decode_receipt, SyscallTraceRecordV1, SyscallTraceRing, SYSCALL_TRACE_CAPACITY};
use std::path::Path;

pub fn export(input: &Path, format: &str) -> Result<String> {
    if format != "jsonl" {
        return Err(BerryError::new(2, format!("unsupported trace export format '{format}'")));
    }
    let limit = SyscallTraceRing::<SYSCALL_TRACE_CAPACITY>::receipt_len();
    let bytes = read_bounded(input, limit, "syscall trace")?;
    let receipt = decode_receipt(&bytes)
        .map_err(|error| BerryError::protocol(format!("invalid berry.syscall-trace.v1: {error:?}")))?;
    let header = receipt.header;
    let mut out = String::with_capacity(256 + receipt.len() * 180);
    out.push_str("{\"schema\":\"berry.syscall-trace.v1\",\"type\":\"header\"");
    out.push_str(&format!(",\"version\":{},\"capacity\":{},\"events\":{},\"dropped\":{}",
        header.version, header.capacity, header.events, header.dropped));
    out.push_str(&format!(",\"first_seq\":{},\"next_seq\":{},\"seq_gap\":{},\"predicate\":{},\"flags\":{} }}\n",
        header.first_seq, header.next_seq, header.seq_gap, header.predicate, header.flags));
    for (index, record) in receipt.iter().enumerate() {
        out.push_str("{\"schema\":\"berry.syscall-trace.v1\",\"type\":\"record\",\"index\":");
        out.push_str(&index.to_string());
        append_record(&mut out, &record);
        out.push_str("}\n");
    }
    Ok(out)
}

fn append_record(out: &mut String, record: &SyscallTraceRecordV1) {
    out.push_str(",\"seq\":"); out.push_str(&record.seq.to_string());
    out.push_str(",\"vct\":"); out.push_str(&record.vct.to_string());
    out.push_str(",\"duration\":"); out.push_str(&record.duration.to_string());
    out.push_str(",\"task_id\":"); out.push_str(&record.task_id.to_string());
    out.push_str(",\"pid\":"); out.push_str(&record.pid.to_string());
    out.push_str(",\"syscall_nr\":"); out.push_str(&record.syscall_nr.to_string());
    out.push_str(",\"class\":"); out.push_str(&record.class.to_string());
    out.push_str(",\"args\":[");
    for index in 0..record.arg_count as usize {
        if index != 0 { out.push(','); }
        if record.flags & (1u16 << index) != 0 {
            out.push_str("{\"redacted_hash\":\"");
            out.push_str(&format!("{:016x}", record.redacted_hash));
            out.push_str("\"}");
        } else {
            out.push_str(&record.args[index].to_string());
        }
    }
    out.push_str("],\"ret\":"); out.push_str(&record.ret.to_string());
    out.push_str(",\"errno\":"); out.push_str(&record.errno.to_string());
}
