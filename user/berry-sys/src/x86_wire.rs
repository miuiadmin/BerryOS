//! Private experiment: match complete transport words, never just their low bytes.
pub const TAG: u32 = 0x2152_0000;
pub const PROCESS_EXIT: u32 = TAG | 0x33;
// The kernel probe exercises close; the exit-only cross-link does not expose it.
pub const HANDLE_CLOSE: u32 = TAG | 0x01;
