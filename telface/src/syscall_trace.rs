//! Host/kernel independent syscall trace codec and bounded-ring receipt.
//!
//! This is deliberately a new telemetry family.  It does not share the
//! scheduling-ring op numbers or record layouts: the scheduling ring remains
//! the owner of `telemetry_open` op=2/7.  The kernel-side producer can consume
//! the record and receipt helpers below without pulling in an allocator; the
//! host parser uses the same byte-level decoder.

/// Receipt framing identifier.  It is a fixed-width value, not a C string.
pub const SYSCALL_TRACE_MAGIC: [u8; 8] = *b"BTRC1\0\0\0";
/// Versioned schema name written into every receipt.
pub const SYSCALL_TRACE_SCHEMA: &[u8; 22] = b"berry.syscall-trace.v1";
/// Receipt header width in bytes.
pub const SYSCALL_TRACE_RECEIPT_HDR: usize = 96;
/// Fixed v1 record width in bytes.
pub const SYSCALL_TRACE_RECORD_SIZE: usize = 96;
/// Default bounded ring capacity.  Generic test rings may use a smaller
/// capacity; the receipt still carries the capacity it was produced with.
pub const SYSCALL_TRACE_CAPACITY: usize = 64;
/// Independent 0x83 operations. A grant arms only its consumer's own thread.
pub const SYSCALL_TRACE_READ: u64 = 12;
pub const SYSCALL_TRACE_GIFT: u64 = 13;
pub const SYSCALL_TRACE_ENABLE: u64 = 14;
/// Bound the lifetime of a grant even if its owner never asks for a dump.
pub const SYSCALL_TRACE_MAX_CALLS: usize = 4096;
/// The only v1 predicate.  Future predicates must use a new schema version.
pub const SYSCALL_TRACE_PREDICATE_ALL: u64 = 0x4a6f_6e5f_616c_6c31;

/// Header flag: tracing was disabled while this receipt was captured.
pub const SYSCALL_TRACE_FLAG_OFF: u32 = 1 << 0;
const SYSCALL_TRACE_KNOWN_FLAGS: u32 = SYSCALL_TRACE_FLAG_OFF;

/// Syscall class values are intentionally a small closed set.  A producer
/// should map an unknown syscall to `Other`, rather than inventing a class.
pub const SYSCALL_CLASS_OTHER: u8 = 0;
pub const SYSCALL_CLASS_PROCESS: u8 = 1;
pub const SYSCALL_CLASS_MEMORY: u8 = 2;
pub const SYSCALL_CLASS_CHANNEL: u8 = 3;
pub const SYSCALL_CLASS_TIME: u8 = 4;
pub const SYSCALL_CLASS_IO: u8 = 5;
pub const SYSCALL_CLASS_SECURITY: u8 = 6;
pub const SYSCALL_CLASS_SCHED: u8 = 7;
const SYSCALL_CLASS_MAX: u8 = SYSCALL_CLASS_SCHED;

const ARG0_REDACTED: u16 = 1 << 0;
const ARG1_REDACTED: u16 = 1 << 1;
const ARG2_REDACTED: u16 = 1 << 2;
const ARG_REDACTED_MASK: u16 = ARG0_REDACTED | ARG1_REDACTED | ARG2_REDACTED;

/// A scalar argument or an already-redacted digest.  Raw pointers and user
/// buffers are never represented as scalar arguments by the producer API:
/// callers pass [`SyscallTraceArg::redacted_bytes`] for those values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyscallTraceArg {
    Scalar(u64),
    Redacted(u64),
}

impl SyscallTraceArg {
    #[inline]
    pub const fn scalar(value: u64) -> Self {
        Self::Scalar(value)
    }

    #[inline]
    pub const fn redacted(hash: u64) -> Self {
        Self::Redacted(hash)
    }

    /// Stable FNV-1a-64 redaction for a pointer/user-buffer byte view.  The
    /// bytes are consumed immediately and never copied into a trace record.
    #[inline]
    pub fn redacted_bytes(bytes: &[u8]) -> Self {
        Self::Redacted(fnv1a64(bytes))
    }
}

/// Fixed-width syscall event.  All fields are encoded explicitly as little
/// endian by [`syscall_trace_record_write`]; no native padding is part of the
/// wire contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SyscallTraceRecordV1 {
    /// Sequence assigned by the bounded ring (starts at zero for each trace
    /// session and is strictly increasing in a receipt).
    pub seq: u64,
    /// Raw CNTVCT value at syscall entry.
    pub vct: u64,
    /// Duration in the same counter domain as `vct`.
    pub duration: u64,
    /// Stable task identity chosen by the producer (not a pointer).
    pub task_id: u64,
    /// Stable process id chosen by the producer.
    pub pid: u32,
    /// ABI syscall number.
    pub syscall_nr: u32,
    /// Closed syscall class value (see `SYSCALL_CLASS_*`).
    pub class: u16,
    /// Low three bits indicate which argument slots contain redacted hashes.
    pub flags: u16,
    /// Up to three scalar arguments.  Redacted slots are always zero.
    pub args: [u64; 3],
    /// FNV digest of all redacted argument values, including their slot index.
    pub redacted_hash: u64,
    /// Return value as observed by the caller.
    pub ret: i64,
    /// Errno value (zero on success).
    pub errno: i32,
    /// Number of argument slots present (0..=3).
    pub arg_count: u8,
    /// Explicit wire padding, required to remain zero.
    pub _pad: [u8; 3],
}

const _: () = assert!(core::mem::size_of::<SyscallTraceRecordV1>() == SYSCALL_TRACE_RECORD_SIZE);
const _: () = assert!(core::mem::align_of::<SyscallTraceRecordV1>() == 8);

impl SyscallTraceRecordV1 {
    /// Build a record from scalar/redacted arguments.  More than three
    /// arguments is rejected rather than silently truncating the trace.
    pub fn new(
        vct: u64,
        duration: u64,
        task_id: u64,
        pid: u32,
        syscall_nr: u32,
        class: u16,
        args: &[SyscallTraceArg],
        ret: i64,
        errno: i32,
    ) -> Option<Self> {
        if args.len() > 3 || class > SYSCALL_CLASS_MAX as u16 {
            return None;
        }
        let mut record = Self {
            seq: 0,
            vct,
            duration,
            task_id,
            pid,
            syscall_nr,
            class,
            flags: 0,
            args: [0; 3],
            redacted_hash: 0,
            ret,
            errno,
            arg_count: args.len() as u8,
            _pad: [0; 3],
        };
        let mut digest = 0xcbf2_9ce4_8422_2325u64;
        let mut saw_redacted = false;
        for (idx, arg) in args.iter().copied().enumerate() {
            match arg {
                SyscallTraceArg::Scalar(value) => record.args[idx] = value,
                SyscallTraceArg::Redacted(value) => {
                    saw_redacted = true;
                    record.flags |= 1u16 << idx;
                    // Include the slot index so swapping two redacted values
                    // cannot accidentally produce the same digest.
                    digest ^= (idx as u64).wrapping_add(0x52);
                    digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
                    for byte in value.to_le_bytes() {
                        digest ^= byte as u64;
                        digest = digest.wrapping_mul(0x0000_0100_0000_01b3);
                    }
                }
            }
        }
        if saw_redacted {
            record.redacted_hash = digest;
        }
        Some(record)
    }

    #[inline]
    pub fn validate(&self) -> bool {
        if self.class > SYSCALL_CLASS_MAX as u16
            || self.arg_count > 3
            || self.flags & !ARG_REDACTED_MASK != 0
            || self._pad != [0; 3]
        {
            return false;
        }
        let present = if self.arg_count == 0 {
            0
        } else {
            (1u16 << self.arg_count) - 1
        };
        if self.flags & !present != 0 {
            return false;
        }
        for i in 0..3 {
            if self.flags & (1u16 << i) != 0 {
                if self.args[i] != 0 || self.redacted_hash == 0 {
                    return false;
                }
            } else if i >= self.arg_count as usize && self.args[i] != 0 {
                return false;
            }
        }
        if self.flags == 0 && self.redacted_hash != 0 {
            return false;
        }
        true
    }
}

/// Receipt header as decoded from the fixed 96-byte framing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyscallTraceReceiptHeader {
    pub version: u16,
    pub header_bytes: u16,
    pub record_size: u16,
    pub capacity: u16,
    pub events: u32,
    pub dropped: u64,
    pub first_seq: u64,
    pub next_seq: u64,
    /// Number of sequence values omitted before `first_seq` in this bounded
    /// receipt.  It is explicit rather than inferred from a snapshot cursor.
    pub seq_gap: u64,
    pub predicate: u64,
    pub flags: u32,
}

/// Decode/verification failures.  The decoder intentionally exposes a small
/// closed set so host tools can report one deterministic failure class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyscallTraceDecodeError {
    Short,
    BadMagic,
    BadVersion,
    BadHeader,
    BadRecordSize,
    BadCapacity,
    BadEvents,
    BadFlags,
    BadPredicate,
    BadSchema,
    BadReserved,
    BadLength,
    BadSequence,
    BadRecord,
}

/// A verified receipt borrowing its exact record body.  No allocation and no
/// best-effort prefix parsing are permitted: constructing this type proves the
/// complete frame, every record, and the exact EOF boundary were checked.
#[derive(Debug, Clone, Copy)]
pub struct SyscallTraceReceipt<'a> {
    pub header: SyscallTraceReceiptHeader,
    body: &'a [u8],
}

impl<'a> SyscallTraceReceipt<'a> {
    #[inline]
    pub fn len(&self) -> usize {
        self.header.events as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.header.events == 0
    }

    /// Explicit sequence gap recorded by the bounded ring.
    #[inline]
    pub fn seq_gap(&self) -> u64 {
        self.header.seq_gap
    }

    pub fn record_at(&self, index: usize) -> Option<SyscallTraceRecordV1> {
        if index >= self.len() {
            return None;
        }
        let start = index * SYSCALL_TRACE_RECORD_SIZE;
        let mut bytes = [0u8; SYSCALL_TRACE_RECORD_SIZE];
        bytes.copy_from_slice(&self.body[start..start + SYSCALL_TRACE_RECORD_SIZE]);
        Some(syscall_trace_record_read(&bytes))
    }

    pub fn iter(&self) -> SyscallTraceIter<'a> {
        SyscallTraceIter {
            receipt: *self,
            index: 0,
        }
    }
}

pub struct SyscallTraceIter<'a> {
    receipt: SyscallTraceReceipt<'a>,
    index: usize,
}

impl<'a> Iterator for SyscallTraceIter<'a> {
    type Item = SyscallTraceRecordV1;

    fn next(&mut self) -> Option<Self::Item> {
        let item = self.receipt.record_at(self.index)?;
        self.index += 1;
        Some(item)
    }
}

/// A bounded, single-writer ring.  The `off` state clears the ring so a
/// disabled receipt has exactly zero events and zero dropped records.
#[derive(Clone, Copy)]
pub struct SyscallTraceRing<const CAP: usize = SYSCALL_TRACE_CAPACITY> {
    slots: [Option<SyscallTraceRecordV1>; CAP],
    head: usize,
    len: usize,
    next_seq: u64,
    dropped: u64,
    enabled: bool,
}

impl<const CAP: usize> SyscallTraceRing<CAP> {
    pub const fn new() -> Self {
        Self {
            slots: [None; CAP],
            head: 0,
            len: 0,
            next_seq: 0,
            dropped: 0,
            enabled: false,
        }
    }

    #[inline]
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Toggle tracing.  Disabling is an explicit zero-event boundary and
    /// therefore drops any old in-memory records rather than leaking them into
    /// a later off receipt.
    pub fn set_enabled(&mut self, enabled: bool) {
        if self.enabled == enabled {
            return;
        }
        self.enabled = enabled;
        if !enabled {
            self.slots = [None; CAP];
            self.head = 0;
            self.len = 0;
            self.next_seq = 0;
            self.dropped = 0;
        }
    }

    #[inline]
    pub fn clear(&mut self) {
        self.slots = [None; CAP];
        self.head = 0;
        self.len = 0;
        self.next_seq = 0;
        self.dropped = 0;
    }

    /// Append one event.  The ring owns sequence assignment; any input `seq`
    /// value is ignored so callers cannot create a sequence hole accidentally.
    pub fn push(&mut self, mut record: SyscallTraceRecordV1) -> Option<u64> {
        if !self.enabled || CAP == 0 || !record.validate() {
            return None;
        }
        if self.next_seq == u64::MAX {
            return None;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        record.seq = seq;
        if self.len < CAP {
            let pos = (self.head + self.len) % CAP;
            self.slots[pos] = Some(record);
            self.len += 1;
        } else {
            self.slots[self.head] = Some(record);
            self.head = (self.head + 1) % CAP;
            self.dropped = self.dropped.saturating_add(1);
        }
        Some(seq)
    }

    pub fn record(&mut self, record: SyscallTraceRecordV1) -> Option<u64> {
        self.push(record)
    }

    /// Oldest first, in the same order as the wire receipt.
    pub fn at(&self, index: usize) -> Option<SyscallTraceRecordV1> {
        if index >= self.len || CAP == 0 {
            return None;
        }
        self.slots[(self.head + index) % CAP]
    }

    pub fn events(&self) -> usize {
        self.len
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    pub const fn receipt_len() -> usize {
        SYSCALL_TRACE_RECEIPT_HDR + CAP * SYSCALL_TRACE_RECORD_SIZE
    }

    /// Encode only the header, returning the size of the complete receipt.
    /// Kernel copy-out can then stream `at(i)` without a second ring-sized buffer.
    pub fn encode_header(&self, out: &mut [u8]) -> Result<usize, SyscallTraceDecodeError> {
        let count = if self.enabled { self.len } else { 0 };
        let required = SYSCALL_TRACE_RECEIPT_HDR
            .checked_add(
                count
                    .checked_mul(SYSCALL_TRACE_RECORD_SIZE)
                    .ok_or(SyscallTraceDecodeError::BadLength)?,
            )
            .ok_or(SyscallTraceDecodeError::BadLength)?;
        if out.len() < SYSCALL_TRACE_RECEIPT_HDR || CAP == 0 || CAP > u16::MAX as usize {
            return Err(SyscallTraceDecodeError::BadLength);
        }
        let first_seq = if count == 0 {
            self.next_seq
        } else {
            self.at(0).unwrap().seq
        };
        let dropped = if self.enabled { self.dropped } else { 0 };
        let next_seq = if self.enabled { self.next_seq } else { 0 };
        let seq_gap = if self.enabled { self.dropped } else { 0 };
        let flags = if self.enabled {
            0
        } else {
            SYSCALL_TRACE_FLAG_OFF
        };
        let header = SyscallTraceReceiptHeader {
            version: 1,
            header_bytes: SYSCALL_TRACE_RECEIPT_HDR as u16,
            record_size: SYSCALL_TRACE_RECORD_SIZE as u16,
            capacity: CAP as u16,
            events: count as u32,
            dropped,
            first_seq,
            next_seq,
            seq_gap,
            predicate: SYSCALL_TRACE_PREDICATE_ALL,
            flags,
        };
        receipt_header_write(&header, out);
        Ok(required)
    }

    /// Encode the complete receipt into the caller's buffer.  The returned
    /// length is exact; bytes after it are never touched.
    pub fn encode_receipt(&self, out: &mut [u8]) -> Result<usize, SyscallTraceDecodeError> {
        let mut header = [0; SYSCALL_TRACE_RECEIPT_HDR];
        let required = self.encode_header(&mut header)?;
        if out.len() < required {
            return Err(SyscallTraceDecodeError::BadLength);
        }
        out[..SYSCALL_TRACE_RECEIPT_HDR].copy_from_slice(&header);
        let mut cur = SYSCALL_TRACE_RECEIPT_HDR;
        for i in 0..self.events() {
            let record = self.at(i).ok_or(SyscallTraceDecodeError::BadRecord)?;
            syscall_trace_record_write(&record, &mut out[cur..cur + SYSCALL_TRACE_RECORD_SIZE]);
            cur += SYSCALL_TRACE_RECORD_SIZE;
        }
        Ok(required)
    }
}

impl<const CAP: usize> Default for SyscallTraceRing<CAP> {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for &byte in bytes {
        h ^= byte as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// Encode one record using the fixed v1 offsets.
pub fn syscall_trace_record_write(record: &SyscallTraceRecordV1, out: &mut [u8]) {
    debug_assert!(out.len() >= SYSCALL_TRACE_RECORD_SIZE);
    out[..SYSCALL_TRACE_RECORD_SIZE].fill(0);
    out[0..8].copy_from_slice(&record.seq.to_le_bytes());
    out[8..16].copy_from_slice(&record.vct.to_le_bytes());
    out[16..24].copy_from_slice(&record.duration.to_le_bytes());
    out[24..32].copy_from_slice(&record.task_id.to_le_bytes());
    out[32..36].copy_from_slice(&record.pid.to_le_bytes());
    out[36..40].copy_from_slice(&record.syscall_nr.to_le_bytes());
    out[40..42].copy_from_slice(&record.class.to_le_bytes());
    out[42..44].copy_from_slice(&record.flags.to_le_bytes());
    out[48..56].copy_from_slice(&record.args[0].to_le_bytes());
    out[56..64].copy_from_slice(&record.args[1].to_le_bytes());
    out[64..72].copy_from_slice(&record.args[2].to_le_bytes());
    out[72..80].copy_from_slice(&record.redacted_hash.to_le_bytes());
    out[80..88].copy_from_slice(&record.ret.to_le_bytes());
    out[88..92].copy_from_slice(&record.errno.to_le_bytes());
    out[92] = record.arg_count;
    out[93..96].copy_from_slice(&record._pad);
}

/// Decode one fixed-width record.  Structural/semantic checks are performed
/// by [`decode_receipt`] after decoding the complete frame.
pub fn syscall_trace_record_read(buf: &[u8; SYSCALL_TRACE_RECORD_SIZE]) -> SyscallTraceRecordV1 {
    let rd64 = |o: usize| u64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
    SyscallTraceRecordV1 {
        seq: rd64(0),
        vct: rd64(8),
        duration: rd64(16),
        task_id: rd64(24),
        pid: u32::from_le_bytes(buf[32..36].try_into().unwrap()),
        syscall_nr: u32::from_le_bytes(buf[36..40].try_into().unwrap()),
        class: u16::from_le_bytes(buf[40..42].try_into().unwrap()),
        flags: u16::from_le_bytes(buf[42..44].try_into().unwrap()),
        args: [rd64(48), rd64(56), rd64(64)],
        redacted_hash: rd64(72),
        ret: i64::from_le_bytes(buf[80..88].try_into().unwrap()),
        errno: i32::from_le_bytes(buf[88..92].try_into().unwrap()),
        arg_count: buf[92],
        _pad: [buf[93], buf[94], buf[95]],
    }
}

fn receipt_header_write(header: &SyscallTraceReceiptHeader, out: &mut [u8]) {
    debug_assert!(out.len() >= SYSCALL_TRACE_RECEIPT_HDR);
    out[..SYSCALL_TRACE_RECEIPT_HDR].fill(0);
    out[0..8].copy_from_slice(&SYSCALL_TRACE_MAGIC);
    out[8..10].copy_from_slice(&header.version.to_le_bytes());
    out[10..12].copy_from_slice(&header.header_bytes.to_le_bytes());
    out[12..14].copy_from_slice(&header.record_size.to_le_bytes());
    out[14..16].copy_from_slice(&header.capacity.to_le_bytes());
    out[16..20].copy_from_slice(&header.events.to_le_bytes());
    out[20..28].copy_from_slice(&header.dropped.to_le_bytes());
    out[28..36].copy_from_slice(&header.first_seq.to_le_bytes());
    out[36..44].copy_from_slice(&header.next_seq.to_le_bytes());
    out[44..52].copy_from_slice(&header.predicate.to_le_bytes());
    out[52..56].copy_from_slice(&header.flags.to_le_bytes());
    out[56..64].copy_from_slice(&header.seq_gap.to_le_bytes());
    out[64..66].copy_from_slice(&(SYSCALL_TRACE_SCHEMA.len() as u16).to_le_bytes());
    out[72..72 + SYSCALL_TRACE_SCHEMA.len()].copy_from_slice(SYSCALL_TRACE_SCHEMA);
}

fn receipt_header_read(buf: &[u8]) -> SyscallTraceReceiptHeader {
    let rd16 = |o: usize| u16::from_le_bytes(buf[o..o + 2].try_into().unwrap());
    let rd32 = |o: usize| u32::from_le_bytes(buf[o..o + 4].try_into().unwrap());
    let rd64 = |o: usize| u64::from_le_bytes(buf[o..o + 8].try_into().unwrap());
    SyscallTraceReceiptHeader {
        version: rd16(8),
        header_bytes: rd16(10),
        record_size: rd16(12),
        capacity: rd16(14),
        events: rd32(16),
        dropped: rd64(20),
        first_seq: rd64(28),
        next_seq: rd64(36),
        seq_gap: rd64(56),
        predicate: rd64(44),
        flags: rd32(52),
    }
}

/// Decode and fully verify a receipt.  Any malformed header, record, sequence
/// gap, schema, predicate, or trailing byte rejects the entire receipt.
pub fn decode_receipt(buf: &[u8]) -> Result<SyscallTraceReceipt<'_>, SyscallTraceDecodeError> {
    if buf.len() < SYSCALL_TRACE_RECEIPT_HDR {
        return Err(SyscallTraceDecodeError::Short);
    }
    if buf[0..8] != SYSCALL_TRACE_MAGIC {
        return Err(SyscallTraceDecodeError::BadMagic);
    }
    let header = receipt_header_read(buf);
    if header.version != 1 {
        return Err(SyscallTraceDecodeError::BadVersion);
    }
    if header.header_bytes as usize != SYSCALL_TRACE_RECEIPT_HDR {
        return Err(SyscallTraceDecodeError::BadHeader);
    }
    if header.record_size as usize != SYSCALL_TRACE_RECORD_SIZE {
        return Err(SyscallTraceDecodeError::BadRecordSize);
    }
    if header.capacity == 0 || header.capacity as usize > SYSCALL_TRACE_CAPACITY {
        return Err(SyscallTraceDecodeError::BadCapacity);
    }
    if header.events > header.capacity as u32 {
        return Err(SyscallTraceDecodeError::BadEvents);
    }
    if header.flags & !SYSCALL_TRACE_KNOWN_FLAGS != 0 {
        return Err(SyscallTraceDecodeError::BadFlags);
    }
    if header.predicate != SYSCALL_TRACE_PREDICATE_ALL {
        return Err(SyscallTraceDecodeError::BadPredicate);
    }
    if u16::from_le_bytes(buf[64..66].try_into().unwrap()) as usize != SYSCALL_TRACE_SCHEMA.len()
        || buf[66..72].iter().any(|&b| b != 0)
        || buf[72..72 + SYSCALL_TRACE_SCHEMA.len()] != SYSCALL_TRACE_SCHEMA[..]
        || buf[72 + SYSCALL_TRACE_SCHEMA.len()..SYSCALL_TRACE_RECEIPT_HDR]
            .iter()
            .any(|&b| b != 0)
    {
        return Err(SyscallTraceDecodeError::BadSchema);
    }
    let body_len = (header.events as usize)
        .checked_mul(SYSCALL_TRACE_RECORD_SIZE)
        .ok_or(SyscallTraceDecodeError::BadLength)?;
    let total = SYSCALL_TRACE_RECEIPT_HDR
        .checked_add(body_len)
        .ok_or(SyscallTraceDecodeError::BadLength)?;
    if buf.len() != total {
        return Err(SyscallTraceDecodeError::BadLength);
    }
    if header.flags & SYSCALL_TRACE_FLAG_OFF != 0 {
        if header.events != 0
            || header.dropped != 0
            || header.seq_gap != 0
            || header.first_seq != header.next_seq
        {
            return Err(SyscallTraceDecodeError::BadSequence);
        }
        return Ok(SyscallTraceReceipt {
            header,
            body: &buf[SYSCALL_TRACE_RECEIPT_HDR..],
        });
    }
    if header.seq_gap != header.dropped
        || header
            .first_seq
            .checked_add(header.events as u64)
            .ok_or(SyscallTraceDecodeError::BadSequence)?
            != header.next_seq
    {
        return Err(SyscallTraceDecodeError::BadSequence);
    }
    let body = &buf[SYSCALL_TRACE_RECEIPT_HDR..];
    for index in 0..header.events as usize {
        let start = index * SYSCALL_TRACE_RECORD_SIZE;
        let mut bytes = [0u8; SYSCALL_TRACE_RECORD_SIZE];
        bytes.copy_from_slice(&body[start..start + SYSCALL_TRACE_RECORD_SIZE]);
        let record = syscall_trace_record_read(&bytes);
        if !record.validate() || record.seq != header.first_seq + index as u64 {
            return Err(SyscallTraceDecodeError::BadRecord);
        }
    }
    Ok(SyscallTraceReceipt { header, body })
}

/// Verification-only convenience wrapper for host callers.
#[inline]
pub fn verify_receipt(buf: &[u8]) -> Result<(), SyscallTraceDecodeError> {
    decode_receipt(buf).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(n: u64) -> SyscallTraceRecordV1 {
        SyscallTraceRecordV1::new(
            100 + n,
            3,
            0x1000 + n,
            7,
            0x40,
            SYSCALL_CLASS_CHANNEL as u16,
            &[
                SyscallTraceArg::scalar(n),
                SyscallTraceArg::redacted_bytes(b"secret"),
            ],
            0,
            0,
        )
        .unwrap()
    }

    #[test]
    fn record_width_and_redaction_are_pinned() {
        let record = event(1);
        assert_eq!(core::mem::size_of::<SyscallTraceRecordV1>(), 96);
        assert!(record.validate());
        let mut bytes = [0u8; SYSCALL_TRACE_RECORD_SIZE];
        syscall_trace_record_write(&record, &mut bytes);
        assert!(!bytes.windows(b"secret".len()).any(|w| w == b"secret"));
        assert_eq!(syscall_trace_record_read(&bytes), record);
    }

    #[test]
    fn off_receipt_has_zero_events() {
        let ring = SyscallTraceRing::<2>::new();
        let mut out = vec![0u8; SyscallTraceRing::<2>::receipt_len()];
        let n = ring.encode_receipt(&mut out).unwrap();
        let receipt = decode_receipt(&out[..n]).unwrap();
        assert!(receipt.is_empty());
        assert_eq!(receipt.header.flags, SYSCALL_TRACE_FLAG_OFF);
        assert_eq!(receipt.header.dropped, 0);
    }

    #[test]
    fn ordering_overflow_and_gap_are_explicit() {
        let mut ring = SyscallTraceRing::<2>::new();
        ring.set_enabled(true);
        ring.push(event(0));
        ring.push(event(1));
        ring.push(event(2));
        let mut out = vec![0u8; SyscallTraceRing::<2>::receipt_len()];
        let n = ring.encode_receipt(&mut out).unwrap();
        let receipt = decode_receipt(&out[..n]).unwrap();
        assert_eq!(receipt.header.events, 2);
        assert_eq!(receipt.header.dropped, 1);
        assert_eq!(receipt.seq_gap(), 1);
        assert_eq!(receipt.record_at(0).unwrap().seq, 1);
        assert_eq!(receipt.record_at(1).unwrap().seq, 2);
    }

    #[test]
    fn deterministic_receipts_and_fail_closed_mutations() {
        let mut a = SyscallTraceRing::<4>::new();
        let mut b = SyscallTraceRing::<4>::new();
        a.set_enabled(true);
        b.set_enabled(true);
        for i in 0..3 {
            a.push(event(i));
            b.push(event(i));
        }
        let mut one = vec![0u8; SyscallTraceRing::<4>::receipt_len()];
        let mut two = vec![0u8; SyscallTraceRing::<4>::receipt_len()];
        let n1 = a.encode_receipt(&mut one).unwrap();
        let n2 = b.encode_receipt(&mut two).unwrap();
        assert_eq!(&one[..n1], &two[..n2]);
        let mut predicate = one[..n1].to_vec();
        predicate[44] ^= 1;
        assert!(matches!(
            decode_receipt(&predicate),
            Err(SyscallTraceDecodeError::BadPredicate)
        ));
        let mut bad_record = one[..n1].to_vec();
        bad_record[SYSCALL_TRACE_RECEIPT_HDR + 40] = 0xff;
        assert!(decode_receipt(&bad_record).is_err());
        let mut trailing = one[..n1].to_vec();
        trailing.push(0);
        assert!(matches!(
            decode_receipt(&trailing),
            Err(SyscallTraceDecodeError::BadLength)
        ));
    }
}
