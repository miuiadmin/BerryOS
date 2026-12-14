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
