//! Private experiment: match complete transport words, never just their low bytes.
pub const TAG: u32 = 0x2152_0000;
pub const PROCESS_EXIT: u32 = TAG | 0x33;
#[allow(dead_code)] // also included by the exit-only image
pub const CHANNEL_SEND: u32 = TAG | 0x52;
#[allow(dead_code)] // also included by the exit-only image
pub const CHANNEL_RECV: u32 = TAG | 0x53;
// The kernel probe exercises close; the exit-only cross-link does not expose it.
pub const HANDLE_CLOSE: u32 = TAG | 0x01;
#[allow(dead_code)] // also included in non-interactive profiles
pub const OBJECT_WAIT_ONE: u32 = TAG | 0x04;
// Window-swap spawn: the parent blocks in the stub while the kernel runs one
// additional pinned ELF in a second isolated user window.
#[allow(dead_code)] // only the exec experiment links the spawn stub
pub const PROCESS_SPAWN: u32 = TAG | 0x54;
// Archive-manifest program names for the parent shell (`type`, Tab completion):
// `programs(ptr, cap)` returns the required byte count of the NUL-separated
// list and copies it only when `cap` is large enough (listxattr-style).
#[allow(dead_code)] // only the exec experiment links the programs stub
pub const PROCESS_LIST: u32 = TAG | 0x55;
// Clock for the x86 guest: the same ABI numbers as the ARM64 kernel
// (CLOCK_READ 0x61, THREAD_SLEEP 0x37) inside the private x86 tag.
#[allow(dead_code)] // only the clock-enabled guest links these stubs
pub const CLOCK_READ: u32 = TAG | 0x61;
#[allow(dead_code)] // only the clock-enabled guest links these stubs
pub const THREAD_SLEEP: u32 = TAG | 0x37;
// Read-only archive view for the parent shell (`ls`, `cat`): entry names of
// ROOTFS.CPI and chunked reads of one entry (no directories, no writes).
#[allow(dead_code)] // only the archive-enabled guest links these stubs
pub const ARCHIVE_LIST: u32 = TAG | 0x56;
#[allow(dead_code)] // only the archive-enabled guest links these stubs
pub const ARCHIVE_READ: u32 = TAG | 0x57;
// Pipes for the parent shell: the same argv blob as PROCESS_SPAWN but the
// child's stdout lands in a kernel capture buffer; the parent drains it with
// CAPTURE_READ (≤ 256 B chunks) and preloads the next spawn's stdin with
// STDIN_LOAD (≤ 64 KiB).
#[allow(dead_code)] // only the pipe-enabled guest links these stubs
pub const PROCESS_SPAWN_CAPTURE: u32 = TAG | 0x58;
#[allow(dead_code)] // only the pipe-enabled guest links these stubs
pub const PROCESS_CAPTURE_READ: u32 = TAG | 0x59;
#[allow(dead_code)] // only the pipe-enabled guest links these stubs
pub const PROCESS_STDIN_LOAD: u32 = TAG | 0x5A;
// RAM files for the parent shell: a flat, reboot-volatile store beside the
// read-only archive (LIST names, READ chunks, WRITE whole ≤ 64 KiB with an
// append flag, REMOVE by exact name); names never shadow archive entries.
#[allow(dead_code)] // only the ramfs-enabled guest links these stubs
pub const RAMFS_LIST: u32 = TAG | 0x5B;
#[allow(dead_code)] // only the ramfs-enabled guest links these stubs
pub const RAMFS_READ: u32 = TAG | 0x5C;
#[allow(dead_code)] // only the ramfs-enabled guest links these stubs
pub const RAMFS_WRITE: u32 = TAG | 0x5D;
#[allow(dead_code)] // only the ramfs-enabled guest links these stubs
pub const RAMFS_REMOVE: u32 = TAG | 0x5E;
// Environment message for the next spawn: a NUL-separated `K=V` blob (≤ 192 B,
// ≤ 16 items) delivered to the child as its bootstrap second message.
#[allow(dead_code)] // only the env-enabled guest links this stub
pub const PROCESS_ENV_LOAD: u32 = TAG | 0x5F;
// Wall-clock date (CMOS RTC, UTC) for the parent shell: writes
// year<<40 | month<<32 | day<<24 | hour<<16 | minute<<8 | second (one u64).
#[allow(dead_code)] // only the clock-enabled guest links this stub
pub const CLOCK_DATE: u32 = TAG | 0x60;
// virtio-blk data disk (one 512-byte sector per call): BLK_INFO writes the sector
// count (u64); BLK_RW reads (op 0) or writes (op 1) one LBA into/from the parent window.
#[allow(dead_code)] // only the blk-enabled guest links these stubs
pub const BLK_INFO: u32 = TAG | 0x62;
#[allow(dead_code)]
pub const BLK_RW: u32 = TAG | 0x63;
// Only in the x86 preview transport. Op 0 returns a read-only MMIO alias;
// op 1 also asks the kernel to paint its fixed diagnostic corner. No draw API.
#[allow(dead_code)]
pub const FB: u32 = TAG | 0x64;

// x86 runtime primitives (12.9a). Keep the frozen 0x52/0x53 stdio words
// intact and add one request-block entry point for VMO/channel operations.
#[allow(dead_code)]
pub const IPC: u32 = TAG | 0x65;

#[allow(dead_code)]
pub const IPC_VMO_CREATE: u32 = 1;
#[allow(dead_code)]
pub const IPC_VMO_MAP: u32 = 2;
#[allow(dead_code)]
pub const IPC_VMO_READ: u32 = 3;
#[allow(dead_code)]
pub const IPC_VMO_WRITE: u32 = 4;
#[allow(dead_code)]
pub const IPC_CHANNEL_CREATE: u32 = 5;
#[allow(dead_code)]
pub const IPC_CHANNEL_SEND: u32 = 6;
#[allow(dead_code)]
pub const IPC_CHANNEL_RECV: u32 = 7;
#[allow(dead_code)]
pub const IPC_WAIT_ONE: u32 = 8;

// Experimental, inside IPC only (no additional syscall stub). The init window
// can start a pinned argv blob with one borrowed output channel: op = the
// existing PROCESS_SPAWN word, buf/n = argv/len, aux = output, out = process.
// WAIT_ONE polls either the channel or the process. These two process operations
// mirror the public v1 numbers; HANDLE_CLOSE releases the reaped process/channel.
#[allow(dead_code)]
pub const PROCESS_GET_EXIT_CODE: u32 = TAG | 0x3A;
#[allow(dead_code)]
pub const PROCESS_TERMINATE: u32 = TAG | 0x3B;

// Existing v1 numbers inside IPC, never new syscall entry points. The caller
// pins these against abi_gen. Only POLICY_BIND's read-only op 10 is available.
#[allow(dead_code)]
pub const HANDLE_DUPLICATE: u32 = TAG | 0x02;
#[allow(dead_code)]
pub const OBJECT_WAIT_MANY: u32 = TAG | 0x05;
#[allow(dead_code)]
pub const CHANNEL_CREATE: u32 = TAG | 0x51;
#[allow(dead_code)]
pub const POLICY_BIND: u32 = TAG | 0x83;
#[allow(dead_code)]
pub const TIER_RECEIPT: u64 = 10;
#[allow(dead_code)]
pub const TRANSFER: u64 = 1 << 5;

/// Single-pointer x86 IPC request. `n` is the operation-specific handle or
/// size, `buf` is the caller buffer/VA, `aux` is an offset/rights/length, and
/// `out` is either a caller output pointer or a result value. The kernel
/// writes `status` last, after validating the whole block.
#[repr(C)]
#[derive(Clone, Copy, Default)]
#[allow(dead_code)]
pub struct X86IpcRequest {
    pub op: u32,
    pub flags: u32,
    pub n: u64,
    pub buf: u64,
    pub aux: u64,
    pub out: u64,
    pub status: i64,
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct X86FbInfo {
    pub width: u32,
    pub height: u32,
    pub stride: u32, // GOP pixels per scanline, not bytes
    pub format: u32, // GOP 0 = RGBX, 1 = BGRX
    pub size: u64,   // firmware aperture size, NOT the user mapping length
    pub va: u64,     // RO/NX alias of the stride * height * 4 scanout bytes
}
