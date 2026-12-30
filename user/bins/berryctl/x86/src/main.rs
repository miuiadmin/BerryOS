#![no_std]
#![no_main]

//! Size-bounded x86 TREE_QUERY client.  It deliberately has no `std`, heap,
//! formatting machinery, or control-plane commands: the existing CRT0 still
//! decodes processargs gifts, while this binary only consumes gift2/gift3 and
//! the frozen TQ v1 wire.

use core::panic::PanicInfo;

use berry_libc::io::{console_write, gift2_h, gift3_h};
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_handle_duplicate, berry_object_wait_one, berry_process_exit, x86_ipc,
    Handle, X86IpcRequest as Request, IPC_VMO_CREATE, IPC_VMO_READ, IPC_VMO_WRITE,
    BERRY_ERR_AGAIN, CLOCK_MONOTONIC, RIGHT_READ, RIGHT_TRANSFER, RIGHT_WRITE, SIGNAL_READABLE,
};

#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

// The x86 fixed-window loader gives each exec child one compact PT_TLS page;
// keep a real TLS segment even though this no_std client has no thread-local
// Rust state.  CRT0 still requires FS:[0] to be initialized by that segment.
#[used]
#[link_section = ".tdata"]
static TLS_SEED: u64 = 0;

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! { berry_process_exit(70) }

const RECORD_LEN: usize = 52;
const MAX_BYTES: usize = 40 * RECORD_LEN;
const TAG: [u8; 4] = *b"TQ\x01\x00";

static mut DATA: [u8; 4096] = [0; 4096];
static mut MESSAGE: [u8; 256] = [0; 256];

fn now() -> u64 {
    let mut out = 0;
    if berry_clock_read(CLOCK_MONOTONIC, &mut out) == 0 { out } else { 0 }
}

/// Every failure site exits with its own step code so the supervisor's
/// `reap berryctl code=N` line identifies the broken link without any
/// formatting machinery in this bounded client.
fn fail(code: i32) -> ! { berry_process_exit(code) }

fn vmo_create() -> Option<Handle> {
    let mut out = 0;
    let mut req = Request {
        op: IPC_VMO_CREATE,
        n: 4096,
        out: (&mut out as *mut Handle) as u64,
        ..Request::default()
    };
    (x86_ipc(&mut req) == 0).then_some(out)
}

fn vmo_io(op: u32, vmo: Handle, ptr: *mut u8, offset: u64, len: usize) -> i32 {
    let mut req = Request {
        op,
        n: vmo as u64,
        buf: ptr as u64,
        aux: offset,
        out: len as u64,
        ..Request::default()
    };
    x86_ipc(&mut req)
}

fn put_u64(out: &mut [u8], mut value: u64) -> usize {
    let mut tmp = [0u8; 20];
    let mut n = 0;
    if value == 0 { out[0] = b'0'; return 1; }
    while value != 0 {
        tmp[n] = b'0' + (value % 10) as u8;
        value /= 10;
        n += 1;
    }
    for i in 0..n { out[i] = tmp[n - i - 1]; }
    n
}

fn marker(seq: u32, tree: u64, frame: u64, entries: usize) {
    let mut out = [0u8; 96];
    let mut n = 0;
    for part in [b"eco: tq seq=".as_slice(), &[]] { out[n..n + part.len()].copy_from_slice(part); n += part.len(); }
    n += put_u64(&mut out[n..], seq as u64);
    let part = b" tree="; out[n..n + part.len()].copy_from_slice(part); n += part.len();
    n += put_u64(&mut out[n..], tree);
    let part = b" frame="; out[n..n + part.len()].copy_from_slice(part); n += part.len();
    n += put_u64(&mut out[n..], frame);
    let part = b" entries="; out[n..n + part.len()].copy_from_slice(part); n += part.len();
    n += put_u64(&mut out[n..], entries as u64);
    out[n] = b'\n';
    console_write(&out[..n + 1]);
}

fn small_marker(required: usize) {
    let mut out = [0u8; 72];
    let prefix = b"eco: tq seq=2 small required=";
    out[..prefix.len()].copy_from_slice(prefix);
    let n = prefix.len() + put_u64(&mut out[prefix.len()..], required as u64);
    let tail = b" unchanged\n";
    out[n..n + tail.len()].copy_from_slice(tail);
    console_write(&out[..n + tail.len()]);
}

fn recv_query(ch: Handle) -> Option<usize> {
    let deadline = now().saturating_add(120_000_000_000);
    loop {
        let mut handles = [0u32; 8];
        unsafe { MESSAGE.fill(0); }
        let mut nb = unsafe { MESSAGE.len() };
        let mut nh = handles.len();
        let rc = berry_channel_recv(
            ch,
            unsafe { MESSAGE.as_mut_ptr() },
            &mut nb,
            handles.as_mut_ptr(),
            &mut nh,
        );
        if rc == 0 {
            // The launcher writes the shared page through the alias it
            // received, then replies on the channel with no accompanying
            // handle; the original page stays this client's read handle. The
            // stdio contract returns 0 and reports the byte count through
            // `*nbytes` (the status word is never a length).
            if nh != 0 { return None; }
            return Some(nb);
        }
        if rc != BERRY_ERR_AGAIN { return None; }
        let mut observed = 0;
        if berry_object_wait_one(ch, SIGNAL_READABLE, deadline, &mut observed) != 0 { return None; }
    }
}

fn request(seq: u32, capacity: u32) -> [u8; 12] {
    let mut out = [0; 12];
    out[..4].copy_from_slice(&TAG);
    out[4..8].copy_from_slice(&seq.to_le_bytes());
    out[8..].copy_from_slice(&capacity.to_le_bytes());
    out
}

fn valid_record(record: &[u8]) -> bool {
    if record.len() != RECORD_LEN { return false; }
    let len = record[19] as usize;
    record[..4] != [0; 4] && record[..4] != record[4..8]
        && record[12..14] != [0; 2] && record[14..16] != [0; 2]
        && record[16] <= 7 && record[17] <= 15 && record[18] <= 31
        && len <= 32 && core::str::from_utf8(&record[20..20 + len]).is_ok()
        && record[20 + len..].iter().all(|&b| b == 0)
}

enum Reply { Snapshot { frame: u64, tree: u64, bytes: usize }, Small { required: usize } }

/// `ST_FULL` on the wire: the snapshot exceeds the probed capacity and the
/// reply carries the required byte count instead of a frame/tree identity.
const ST_FULL: u8 = 5;
/// `ActionStatus::SignatureRequired` on the TE v1 reply.
const TE_SIGNATURE_REQUIRED: u8 = 8;
const TE_TAG: [u8; 4] = *b"TE\x01\x00";
const TE_HEADER: usize = 14;
const A11Y_ACTION_TEXT_EDIT: u8 = 1 << 3;
const A11Y_STATE_FOCUSED: u8 = 1 << 1;

fn parse_reply(seq: u32, capacity: u32, raw: &[u8]) -> Option<Reply> {
    if raw.len() != 32 || raw[..4] != TAG || raw[4..8] != seq.to_le_bytes()
        || raw[9..12] != [0; 3] { return None; }
    let bytes = u16::from_le_bytes(raw[12..14].try_into().ok()?) as usize;
    let required = u16::from_le_bytes(raw[14..16].try_into().ok()?) as usize;
    let frame = u64::from_le_bytes(raw[16..24].try_into().ok()?);
    let tree = u64::from_le_bytes(raw[24..32].try_into().ok()?);
    if raw[8] == 0 && required == 0 && bytes <= capacity as usize && bytes % RECORD_LEN == 0
        && frame != 0 && tree != 0 { return Some(Reply::Snapshot { frame, tree, bytes }); }
    if raw[8] == ST_FULL && bytes == 0 && frame == 0 && tree == 0
        && required > capacity as usize && required <= MAX_BYTES && required % RECORD_LEN == 0 {
        return Some(Reply::Small { required });
    }
    None
}

/// One signed-route round trip: fill the page with the canary, hand the
/// launcher a transferable alias, wait for the handle-less reply and read the
/// page back. Returns the decoded reply and leaves `DATA` populated.
fn exchange(ch: Handle, page: Handle, seq: u32, capacity: u32) -> Option<Reply> {
    let wire = request(seq, capacity);
    unsafe { DATA.fill(0xa5); }
    if vmo_io(IPC_VMO_WRITE, page, unsafe { DATA.as_mut_ptr() }, 0, 4096) != 0 { fail(13); }
    let mut writer = 0;
    if berry_handle_duplicate(page, RIGHT_READ | RIGHT_WRITE | RIGHT_TRANSFER, &mut writer) != 0 { fail(14); }
    if berry_channel_send(ch, wire.as_ptr(), wire.len(), &writer, 1) != 0 {
        let _ = berry_handle_close(writer);
        fail(15);
    }
    let n = recv_query(ch).unwrap_or_else(|| fail(16));
    if vmo_io(IPC_VMO_READ, page, unsafe { DATA.as_mut_ptr() }, 0, 4096) != 0 { fail(17); }
    parse_reply(seq, capacity, unsafe { &MESSAGE[..n] })
}

/// The single focused, text-editable node of a snapshot: the signed search
/// slot the launcher's `2s` session exposes. Its label is the P0 readback.
fn search_node(bytes: usize) -> Option<(u32, u8)> {
    let mut found = None;
    for record in unsafe { &DATA[..bytes] }.chunks_exact(RECORD_LEN) {
        if record[..4] == [0; 4] || record[17] & A11Y_ACTION_TEXT_EDIT == 0
            || record[18] & A11Y_STATE_FOCUSED == 0 { continue; }
        let node = u32::from_le_bytes(record[..4].try_into().ok()?);
        if found.is_some_and(|(prev, _)| prev != node) { return None; }
        found = Some((node, record[19]));
    }
    found
}

fn snapshot_ok(reply: Reply, frame: u64, tree: u64) -> Option<(u64, u64, usize)> {
    let Reply::Snapshot { frame: next_frame, tree: next_tree, bytes } = reply else { return None };
    if next_frame <= frame || next_tree != tree + 1 || bytes == 0
        || unsafe { !DATA[bytes..].iter().all(|&b| b == 0xa5) }
        || unsafe { !DATA[..bytes].chunks_exact(RECORD_LEN).all(valid_record) }
    { return None; }
    Some((next_frame, next_tree, bytes))
}

fn te_marker(node: u32) {
    let mut out = [0u8; 72];
    let mut n = 0;
    for part in [b"eco: tte node=".as_slice(), &[]] { out[n..n + part.len()].copy_from_slice(part); n += part.len(); }
    n += put_u64(&mut out[n..], u64::from(node));
    let part = b" status=signature-required"; out[n..n + part.len()].copy_from_slice(part); n += part.len();
    out[n] = b'\n';
    console_write(&out[..n + 1]);
}

fn readback_marker(node: u32, before: u8, after: u8) {
    let mut out = [0u8; 96];
    let mut n = 0;
    for part in [b"eco: tte input=".as_slice(), &[]] { out[n..n + part.len()].copy_from_slice(part); n += part.len(); }
    n += put_u64(&mut out[n..], u64::from(node));
    let part = b" p0=unchanged bytes="; out[n..n + part.len()].copy_from_slice(part); n += part.len();
    n += put_u64(&mut out[n..], u64::from(before));
    out[n] = b'-'; out[n + 1] = b'>'; n += 2;
    n += put_u64(&mut out[n..], u64::from(after));
    out[n] = b'\n';
    console_write(&out[..n + 1]);
}

#[no_mangle]
pub extern "C" fn main(_: i32, _: *const *const i8) -> i32 {
    let ch = gift2_h();
    let sig = gift3_h();
    if ch == 0 || sig == 0 { fail(11); }
    // Presence is checked here; the launcher validates the companion
    // signature while consuming the signed session fixture.
    let page = vmo_create().unwrap_or_else(|| fail(12));
    let mut frame = 1u64;
    let mut tree = 0u64;
    let mut last_size = 0usize;
    for seq in 1..=3u32 {
        let capacity = if seq == 2 { 103 } else { MAX_BYTES as u32 };
        let reply = exchange(ch, page, seq, capacity).unwrap_or_else(|| fail(18));
        match reply {
            Reply::Snapshot { .. } => {
                let (next_frame, next_tree, bytes) = snapshot_ok(reply, frame, tree)
                    .unwrap_or_else(|| fail(19));
                frame = next_frame;
                tree = next_tree;
                last_size = bytes;
                marker(seq, tree, frame, bytes / RECORD_LEN);
            }
            Reply::Small { required } if seq == 2 && required == last_size
                && unsafe { DATA.iter().all(|&b| b == 0xa5) } => small_marker(required),
            _ => fail(20),
        }
    }
    // Negative leg: a TextEdit request whose 64B companion signature is all
    // zero (never a valid Ed25519 signature) must be refused before any P0
    // byte changes. The node comes from the seq=3 snapshot just read.
    let Some((node, before)) = search_node(last_size) else { fail(21); };
    let mut te = [0u8; TE_HEADER + 1 + 64];
    te[..4].copy_from_slice(&TE_TAG);
    te[4..8].copy_from_slice(&4u32.to_le_bytes());
    te[8..12].copy_from_slice(&node.to_le_bytes());
    te[12..14].copy_from_slice(&1u16.to_le_bytes());
    te[TE_HEADER] = b'x';
    if berry_channel_send(ch, te.as_ptr(), te.len(), core::ptr::null(), 0) != 0 { fail(22); }
    let n = recv_query(ch).unwrap_or_else(|| fail(23));
    let raw = unsafe { &MESSAGE[..n] };
    if raw.len() != 32 || raw[..4] != TE_TAG || raw[4..8] != 4u32.to_le_bytes()
        || raw[8] != TE_SIGNATURE_REQUIRED || raw[9..].iter().any(|&b| b != 0) { fail(24); }
    te_marker(node);
    // Readback: a fresh read after the refusal publishes the next tree (the
    // read itself succeeds) while the search slot's label is untouched.
    let reply = exchange(ch, page, 5, MAX_BYTES as u32).unwrap_or_else(|| fail(25));
    let (next_frame, next_tree, bytes) = snapshot_ok(reply, frame, tree).unwrap_or_else(|| fail(26));
    let Some((again, after)) = search_node(bytes) else { fail(27); };
    if again != node || after != before { fail(28); }
    marker(5, next_tree, next_frame, bytes / RECORD_LEN);
    readback_marker(node, before, after);
    let _ = berry_handle_close(page);
    console_write(b"berryctl: tree-query done rounds=5 probe=103 sig=refused\n");
    0
}
