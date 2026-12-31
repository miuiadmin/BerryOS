//! Fixed-window EFI preview. Only one user window is accessible at any instant.
use super::*;
#[cfg(all(feature = "bsh-ipc", feature = "bsh-archive"))]
#[path = "bsh_supervisor.rs"]
pub(super) mod supervisor;
use berry_loader::{
    x86_image::{Image, Permission},
    x86_tls,
};

pub(super) const SIZE: usize = 6 << 20;
const BASE: usize = 2 << 20;
const END: usize = BASE + SIZE;
const PAGE: usize = 4096;
const TLS: usize = END - 2 * PAGE;
const TOP: usize = TLS - PAGE;
const STACK: usize = TOP - 32 * PAGE;
const GUARD: usize = STACK - PAGE;
const NX: u64 = 1 << 63;
const NXE: u64 = 1 << 11;
const FS: u32 = 0xc000_0100;
const FILE: &[u8] = include_bytes!(env!("BERRY_X86_BSH_ELF"));
static EXIT_RIP: AtomicUsize = AtomicUsize::new(0);

// H_FB equivalent for the single-address-space preview: one boot-created device
// VMO, no caller-selected physical address, mapping size, rights or coordinates.
// IRQ-off boot is the sole writer. Once published the tables remain pinned;
// only the PML4 grant changes during a session.
#[cfg(feature = "bsh-exec")]
#[derive(Clone, Copy)]
struct FbVmo {
    window: efi_window::Window,
    info: x86_wire::X86FbInfo,
    entry: u64,
}
#[cfg(feature = "bsh-exec")]
static mut FB_VMO: Option<FbVmo> = None;
#[cfg(feature = "bsh-exec")]
static mut FB_TABLES: efi_window::FbTables = efi_window::FbTables::EMPTY;

#[cfg(feature = "bsh-exec")]
pub(super) unsafe fn init_fb(window: efi_window::Window, size: u64, format: u8) {
    let tables = &mut *core::ptr::addr_of_mut!(FB_TABLES);
    let Some(entry) = tables.prepare(window, size) else { return };
    let info = x86_wire::X86FbInfo {
        width: window.width as u32, height: window.height as u32,
        stride: window.stride as u32, format: format as u32,
        size, va: efi_window::FbTables::VA,
    };
    FB_VMO = Some(FbVmo { window, info, entry });
}

/// Drop the parent-only alias. Caller reloads CR3 before any CPL3 instruction.
#[cfg(feature = "bsh-exec")]
unsafe fn revoke_fb(l4: *mut u64) -> Option<u64> {
    let slot = l4.add(efi_window::FbTables::SLOT);
    let entry = slot.read_volatile();
    if entry & 4 == 0 { return None; } // absent, or unrelated supervisor BAR
    slot.write_volatile(0);
    Some(entry)
}

#[cfg(feature = "bsh-exec")]
pub(super) unsafe fn framebuffer(nr: u64, op: u64, rip: u64, out: usize) -> Option<i32> {
    if nr != u64::from(x86_wire::FB) { return None; }
    let stub = env!("BERRY_BSH_FB").parse::<u64>().ok()?;
    let exit = env!("BERRY_BSH_EXIT").parse::<usize>().ok()?;
    if rip != stub + 7 || EXIT_RIP.load(Ordering::Relaxed) != exit + 7 { return Some(-13); }
    if op > 1 { return Some(-22); }
    let Some(fb) = FB_VMO else { return Some(-6) };
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    if !bsh_channel::writable(out, core::mem::size_of_val(&fb.info), BASE, END, |i| pt.add(i).read_volatile()) {
        return Some(-14);
    }
    // Lazy grant after execute() has verified WP, NXE and the entire user tree.
    let l4 = core::ptr::addr_of_mut!(pml4).cast::<u64>();
    let slot = l4.add(efi_window::FbTables::SLOT);
    let current = slot.read_volatile();
    if current == 0 {
        slot.write_volatile(fb.entry);
        asm!("mov cr3, {}", in(reg) l4, options(nostack));
    } else if current & !(1 << 5) != fb.entry { // hardware may set Accessed
        return Some(-16);
    }
    if op == 1 {
        fb.window.test_corner();
    }
    (out as *mut x86_wire::X86FbInfo).write_unaligned(fb.info);
    Some(0)
}

// —— x86 12.9a runtime primitives -------------------------------------------------
//
// The EFI preview has no general VMAR/handle table.  The primitive layer keeps
// that constraint explicit: a small boot-pinned object table, one page per VMO,
// and one inline message per channel.  Handles are private, owner-tagged
// capabilities and can only be used by the window which created them.  This is
// enough for the GUI bootstrap/self-test while leaving the ARM64 ABI untouched.
#[cfg(feature = "bsh-ipc")]
const IPC_PAGE: usize = 4096;
#[cfg(feature = "bsh-ipc")]
const IPC_VMO_CAP: usize = 16;
#[cfg(feature = "bsh-ipc")]
const IPC_CHANNEL_CAP: usize = 8;
#[cfg(feature = "bsh-ipc")]
const IPC_VMO_BASE: u32 = 0x0001_1000;
#[cfg(feature = "bsh-ipc")]
const IPC_CHANNEL_BASE: u32 = 0x0001_2000;
#[cfg(feature = "bsh-ipc")]
const IPC_MSG_MAX: usize = 256;
#[cfg(feature = "bsh-ipc")]
const IPC_VMO_RIGHT_READ: u8 = 1;
#[cfg(feature = "bsh-ipc")]
const IPC_VMO_RIGHT_WRITE: u8 = 2;
#[cfg(feature = "bsh-ipc")]
const IPC_VMO_RIGHT_TRANSFER: u8 = 1 << 5;
#[cfg(feature = "bsh-ipc")]
const IPC_OWNER_IN_FLIGHT: u8 = u8::MAX;

#[cfg(feature = "bsh-ipc")]
#[repr(C, align(4096))]
#[derive(Clone, Copy)]
struct IpcVmoPage([u8; IPC_PAGE]);

#[cfg(feature = "bsh-ipc")]
#[derive(Clone, Copy)]
struct IpcVmoSlot {
    live: u8,
    owner: u8, // 0 = parent, child index + 1 otherwise
    size: u16,
    mapped: usize,
    backing: u8,
    rights: u8,
    _pad: u16,
}

#[cfg(feature = "bsh-ipc")]
impl IpcVmoSlot {
    const EMPTY: Self = Self { live: 0, owner: 0, size: 0, mapped: 0, backing: 0, rights: 0, _pad: 0 };
}

#[cfg(feature = "bsh-ipc")]
#[repr(C, align(8))]
#[derive(Clone, Copy)]
struct IpcChannelSlot {
    live: u8,
    owner: u8,
    pending: u8,
    len: u16,
    _pad: [u8; 3],
    bytes: [u8; IPC_MSG_MAX],
}

#[cfg(feature = "bsh-ipc")]
impl IpcChannelSlot {
    const EMPTY: Self = Self {
        live: 0, owner: 0, pending: 0, len: 0, _pad: [0; 3], bytes: [0; IPC_MSG_MAX],
    };
}

#[cfg(feature = "bsh-ipc")]
static mut IPC_VMO_BYTES: [IpcVmoPage; IPC_VMO_CAP] = [IpcVmoPage([0; IPC_PAGE]); IPC_VMO_CAP];
#[cfg(feature = "bsh-ipc")]
static mut IPC_VMOS: [IpcVmoSlot; IPC_VMO_CAP] = [IpcVmoSlot::EMPTY; IPC_VMO_CAP];
#[cfg(feature = "bsh-ipc")]
static mut IPC_CHANNELS: [IpcChannelSlot; IPC_CHANNEL_CAP] =
    [IpcChannelSlot::EMPTY; IPC_CHANNEL_CAP];

#[cfg(feature = "bsh-ipc")]
fn ipc_owner(_rip: u64) -> Option<(u8, usize, usize, *mut u64)> {
    let parent_exit = env!("BERRY_BSH_EXIT").parse::<usize>().ok()?.wrapping_add(7);
    // `rip` is the return address of the IPC stub, not the process exit stub.
    // EXIT_RIP is the kernel-owned current-window identity and remains stable
    // while the parent/child is running.
    let current = EXIT_RIP.load(Ordering::Relaxed);
    if current == parent_exit {
        return Some((0, BASE, END, core::ptr::addr_of_mut!(bsh_pt).cast::<u64>()));
    }
    for (index, spec) in specs().iter().enumerate() {
        if current == spec.exit + 7 {
            let table = core::ptr::addr_of_mut!(child_pt).cast::<u64>().wrapping_add(spec.pt_off);
            return Some(((index + 1) as u8, spec.base, spec.end, table));
        }
    }
    None
}

#[cfg(feature = "bsh-ipc")]
fn ipc_access(
    ptr: usize,
    len: usize,
    write: bool,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64 + Copy,
) -> bool {
    if len == 0 { return false; }
    let mut at = ptr;
    let mut left = len;
    while left != 0 {
        let n = left.min(256); // bsh_channel's audited per-call cap
        let ok = if write {
            bsh_channel::writable(at, n, base, end, leaf)
        } else {
            bsh_channel::readable(at, n, base, end, leaf)
        };
        if !ok { return false; }
        at = match at.checked_add(n) { Some(v) => v, None => return false };
        left -= n;
    }
    true
}

#[cfg(feature = "bsh-ipc")]
pub(super) unsafe fn ipc_req(
    nr: u64,
    ptr: usize,
    rip: u64,
) -> Option<i32> {
    if nr != u64::from(x86_wire::IPC) {
        return None;
    }
    let stub = env!("BERRY_BSH_IPC").parse::<u64>().ok()?;
    if rip != stub + 7 {
        return Some(-13);
    }
    ipc_checked(ptr, rip)
}

// Caller authenticated the IPC stub in the current window. Preserve the same
// owner, buffer and permission checks for init as for the foreground shell.
#[cfg(feature = "bsh-ipc")]
unsafe fn ipc_checked(ptr: usize, rip: u64) -> Option<i32> {
    let (owner, base, end, table) = ipc_owner(rip)?;
    let leaf = |i: usize| table.add(i).read_volatile();
    if !bsh_channel::writable(ptr, core::mem::size_of::<x86_wire::X86IpcRequest>(), base, end, leaf) {
        return Some(-14);
    }
    let req = core::ptr::read_unaligned(ptr as *const x86_wire::X86IpcRequest);
    let result = match req.op {
        x if x == x86_wire::IPC_VMO_CREATE => {
            if req.n == 0 || req.n > IPC_PAGE as u64 {
                -22
            } else {
                let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
                let Some(index) = slots.iter().position(|slot| slot.live == 0) else { return Some(-12) };
                slots[index] = IpcVmoSlot {
                    live: 1,
                    owner,
                    size: req.n as u16,
                    mapped: 0,
                    backing: index as u8,
                    rights: IPC_VMO_RIGHT_READ | IPC_VMO_RIGHT_WRITE | IPC_VMO_RIGHT_TRANSFER,
                    _pad: 0,
                };
                core::ptr::write_unaligned(
                    core::ptr::addr_of_mut!((*((ptr) as *mut x86_wire::X86IpcRequest)).out),
                    u64::from(IPC_VMO_BASE) + index as u64,
                );
                0
            }
        }
        x if x == x86_wire::IPC_VMO_MAP => {
            let handle = req.n as u32;
            let index = handle.checked_sub(IPC_VMO_BASE).map(|v| v as usize);
            let Some(index) = index.filter(|&i| i < IPC_VMO_CAP) else { return Some(-9) };
            let slots = &mut *core::ptr::addr_of_mut!(IPC_VMOS);
            let slot = &mut slots[index];
            if slot.live == 0 || slot.owner != owner || req.buf as usize & (IPC_PAGE - 1) != 0 {
                -13
            } else if req.aux & !3 != 0 || req.aux & 1 == 0 {
                -22
            } else {
                let va = req.buf as usize;
                let Some(va_end) = va.checked_add(IPC_PAGE) else { return Some(-14) };
                if va < base || va_end > end {
                    -14
                } else {
                    let pte = table.add((va - base) / IPC_PAGE);
                    if pte.read_volatile() != 0 {
                        -16
                    } else {
                        let mut bits = (1u64 << 63) | 5; // NX | user | present
                        if req.aux & 2 != 0 { bits |= 2; } // writable
                        let page = core::ptr::addr_of_mut!(IPC_VMO_BYTES[index].0) as u64;
                        pte.write_volatile(page | bits);
                        slot.mapped = va;
                        let cr3: u64;
                        asm!("mov {}, cr3", out(reg) cr3, options(nostack));
                        asm!("mov cr3, {}", in(reg) cr3, options(nostack));
                        0
                    }
                }
            }
        }
        x if x == x86_wire::IPC_VMO_READ || x == x86_wire::IPC_VMO_WRITE => {
            let handle = req.n as u32;
            let index = handle.checked_sub(IPC_VMO_BASE).map(|v| v as usize);
            let Some(index) = index.filter(|&i| i < IPC_VMO_CAP) else { return Some(-9) };
            let slots = &*core::ptr::addr_of!(IPC_VMOS);
            let slot = slots[index];
            let len = req.out as usize;
            let off = req.aux as usize;
            if slot.live == 0 || slot.owner != owner || len == 0
                || off.checked_add(len).is_none_or(|top| top > slot.size as usize)
            {
                -22
            } else if x == x86_wire::IPC_VMO_READ && slot.rights & IPC_VMO_RIGHT_READ != 0 {
                if !ipc_access(req.buf as usize, len, true, base, end, leaf) { -14 }
                else {
                    core::ptr::copy_nonoverlapping(
                        core::ptr::addr_of!(IPC_VMO_BYTES[slot.backing as usize].0).cast::<u8>().add(off),
                        req.buf as *mut u8,
                        len,
                    );
                    0
                }
            } else if x == x86_wire::IPC_VMO_WRITE && slot.rights & IPC_VMO_RIGHT_WRITE == 0 {
                -13
            } else if !ipc_access(req.buf as usize, len, false, base, end, leaf) { -14 }
            else {
                core::ptr::copy_nonoverlapping(
                    req.buf as *const u8,
                    core::ptr::addr_of_mut!(IPC_VMO_BYTES[slot.backing as usize].0).cast::<u8>().add(off),
                    len,
                );
                0
            }
        }
        x if x == x86_wire::IPC_CHANNEL_CREATE => {
            let chans = &mut *core::ptr::addr_of_mut!(IPC_CHANNELS);
            let Some(index) = chans.iter().position(|ch| ch.live == 0) else { return Some(-12) };
            chans[index] = IpcChannelSlot { live: 1, owner, ..IpcChannelSlot::EMPTY };
            core::ptr::write_unaligned(
                core::ptr::addr_of_mut!((*((ptr) as *mut x86_wire::X86IpcRequest)).out),
                u64::from(IPC_CHANNEL_BASE) + index as u64,
            );
            0
        }
        x if x == x86_wire::IPC_CHANNEL_SEND || x == x86_wire::IPC_CHANNEL_RECV
            || x == x86_wire::IPC_WAIT_ONE => {
            let handle = req.n as u32;
            let index = handle.checked_sub(IPC_CHANNEL_BASE).map(|v| v as usize);
            let Some(index) = index.filter(|&i| i < IPC_CHANNEL_CAP) else { return Some(-9) };
            let chans = &mut *core::ptr::addr_of_mut!(IPC_CHANNELS);
            let ch = &mut chans[index];
            if ch.live == 0 || ch.owner != owner { -13 }
            else if x == x86_wire::IPC_CHANNEL_SEND {
                let len = req.aux as usize;
                if ch.pending != 0 { -11 }
                else if len == 0 || len > IPC_MSG_MAX || !bsh_channel::readable(req.buf as usize, len, base, end, leaf) { -14 }
                else {
                    core::ptr::copy_nonoverlapping(req.buf as *const u8, ch.bytes.as_mut_ptr(), len);
                    ch.len = len as u16;
                    ch.pending = 1;
                    0
                }
            } else if x == x86_wire::IPC_CHANNEL_RECV {
                let cap = req.aux as usize;
                if ch.pending == 0 { -11 }
                else if cap < ch.len as usize || (ch.len != 0 && !bsh_channel::writable(req.buf as usize, ch.len as usize, base, end, leaf)) { -14 }
                else {
                    let len = ch.len as usize;
                    if len != 0 {
                        core::ptr::copy_nonoverlapping(ch.bytes.as_ptr(), req.buf as *mut u8, len);
                    }
                    ch.pending = 0;
                    len as i32
                }
            } else if ch.pending != 0 {
                // x86_gui_sys maps OBJECT_WAIT_ONE as
                // {n=handle, buf=signals, aux=deadline, out=observed}.
                // The old code treated `buf` as the output pointer and
                // silently skipped the write for the low signal mask (1), so
                // a successful wait never returned the observed state.
                let observed = bsh_channel::wait_observed_ptr(req.buf, req.out);
                if observed != 0 && bsh_channel::writable(observed as usize, 8, base, end, leaf) {
                    (observed as *mut u64).write_unaligned(1);
                }
                0
            } else { -11 }
        }
        _ => -95,
    };
    let out = ptr as *mut x86_wire::X86IpcRequest;
    core::ptr::addr_of_mut!((*out).status).write_unaligned(result as i64);
    Some(result)
}

// bsh-exec: one additional pinned ELF runs in a second, isolated user window
// while the parent blocks in its spawn stub. The parent window loses CPL3
// access for the whole child run; nothing is shared but the console.
#[cfg(feature = "bsh-exec")]
mod child {
    pub(super) const PAGE: usize = 4096;
    // Structural pin: the three stub byte patterns are shared by every
    // manifest child (same berry-libc crt0); the entry address and baked
    // length are per-spec. The kernel ELF stays under its 1 MiB staging
    // window, so the child bytes are never embedded.
    pub(super) const EXIT_BYTES: [u8; 9] = [0xb8, 0x33, 0x00, 0x52, 0x21, 0x0f, 0x05, 0x0f, 0x0b];
    pub(super) const SEND_BYTES: [u8; 11] =
        [0x49, 0x89, 0xca, 0xb8, 0x52, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3];
    pub(super) const RECV_BYTES: [u8; 11] =
        [0x49, 0x89, 0xca, 0xb8, 0x53, 0x00, 0x52, 0x21, 0x0f, 0x05, 0xc3];
}
#[cfg(feature = "bsh-exec")]
use child as xchild;
#[cfg(feature = "bsh-exec")]
/// One archive child: identity and window geometry, filled by `pinned()` from
/// `etc/x86-exec.manifest`. The kernel embeds no child bytes and no child
/// metadata; the archive is the single manifest (closed set with `bin/*`).
pub(super) struct ChildSpec {
    pub(super) name_len: usize,
    pub(super) name: [u8; CHILD_NAME_MAX],
    pub(super) len: usize,
    pub(super) entry: usize,
    pub(super) exit: usize,
    pub(super) send: usize,
    pub(super) recv: usize,
    ipc: usize,
    // Window geometry: [base, end) with TLS/top/stack/guard derived.
    pub(super) base: usize,
    pub(super) end: usize,
    pub(super) tls: usize,
    pub(super) top: usize,
    pub(super) stack: usize,
    pub(super) guard: usize,
    // child_pt slot (entries) and the first l2 index of this window.
    pub(super) pt_off: usize,
    pub(super) l2_n: usize,
}
#[cfg(feature = "bsh-exec")]
impl ChildSpec {
    const EMPTY: ChildSpec = ChildSpec {
        name_len: 0, name: [0; CHILD_NAME_MAX], len: 0,
        entry: 0, exit: 0, send: 0, recv: 0, ipc: 0, base: 0, end: 0, tls: 0, top: 0, stack: 0,
        guard: 0, pt_off: 0, l2_n: 0,
    };
    /// Window i sits at 8 + 8*i MiB (6 MiB of user window plus a 2 MiB guard
    /// gap), so every child links at a distinct image base and the execution
    /// trace can attribute windows to programs.
    fn window(index: usize) -> ChildSpec {
        let base = (8 + 8 * index) << 20;
        let end = base + SIZE;
        let tls = end - 2 * PAGE;
        let top = tls - PAGE;
        ChildSpec {
            base, end, tls, top,
            stack: top - 64 * PAGE,
            guard: top - 65 * PAGE,
            pt_off: index * 3 * 512,
            l2_n: 4 + 4 * index,
            ..ChildSpec::EMPTY
        }
    }
    fn name(&self) -> &[u8] {
        &self.name[..self.name_len]
    }
}
#[cfg(feature = "bsh-exec")]
/// Manifest names include the production ``berry-launcher`` child (14 bytes),
/// so the shell preview's former 11-byte cap is widened without changing the
/// manifest ABI or child-window geometry.
pub(super) const CHILD_NAME_MAX: usize = 16;
/// child_pt carries three page-table pages per window (6 MiB window + 2 MiB
/// guard = four l2 slots per window, from l2 entry 4): the archive manifest may
/// list at most this many programs.
#[cfg(feature = "bsh-exec")]
pub(super) const CHILD_CAP: usize = if cfg!(feature = "bsh-verify-child") { 7 } else { 6 };
#[cfg(feature = "bsh-exec")]
const MANIFEST: &str = "etc/x86-exec.manifest";
#[cfg(feature = "bsh-exec")]
const MANIFEST_MAX: usize = 1024;
#[cfg(feature = "bsh-exec")]
static mut CHILD_SPECS: [ChildSpec; CHILD_CAP] = [ChildSpec::EMPTY; CHILD_CAP];
#[cfg(feature = "bsh-exec")]
static CHILD_COUNT: AtomicUsize = AtomicUsize::new(0);
#[cfg(all(feature = "bsh-exec", feature = "bsh-verify-child"))]
static CHILD_FILES: [core::sync::atomic::AtomicPtr<u8>; CHILD_CAP] = [
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
];
#[cfg(all(feature = "bsh-exec", not(feature = "bsh-verify-child")))]
static CHILD_FILES: [core::sync::atomic::AtomicPtr<u8>; CHILD_CAP] = [
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut()),
];
#[cfg(all(feature = "bsh-exec", feature = "bsh-verify-child"))]
static CHILD_LENS: [AtomicUsize; CHILD_CAP] = [
    AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0),
    AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0),
    AtomicUsize::new(0),
];
#[cfg(all(feature = "bsh-exec", not(feature = "bsh-verify-child")))]
static CHILD_LENS: [AtomicUsize; CHILD_CAP] = [
    AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0),
    AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0),
];
#[cfg(feature = "bsh-exec")]
/// Written once by `pinned()` before the first user instruction (IRQs masked,
/// single hart); read-only from then on, so the borrow carries no race.
fn specs() -> &'static [ChildSpec] {
    let all: &'static [ChildSpec; CHILD_CAP] = unsafe { &*core::ptr::addr_of!(CHILD_SPECS) };
    &all[..CHILD_COUNT.load(Ordering::Acquire)]
}
#[cfg(feature = "bsh-exec")]
/// The child the current spawn is running; only that window is mapped, so a
/// stub-address hit can only be the current child.
static CURRENT: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "bsh-exec")]
/// argv blob of the current spawn (`argv0\0arg\0…\0`, ≤ [`SPAWN_MAX`] bytes,
/// ≤ [`SPAWN_ARGS`] items — the ARM64 processargs v1.1 caps). Copied out of the
/// parent window before the swap: the parent window is unreachable while the
/// child runs, and the bootstrap channel replays exactly these bytes.
#[cfg(feature = "bsh-exec")]
pub(super) const SPAWN_MAX: usize = 192;
#[cfg(feature = "bsh-exec")]
pub(super) const SPAWN_ARGS: usize = 16;
#[cfg(feature = "bsh-exec")]
static mut SPAWN_BLOB: [u8; SPAWN_MAX] = [0; SPAWN_MAX];
#[cfg(feature = "bsh-exec")]
static SPAWN_LEN: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "bsh-exec")]
fn spawn_blob() -> &'static [u8] {
    let blob: &'static [u8; SPAWN_MAX] = unsafe { &*core::ptr::addr_of!(SPAWN_BLOB) };
    &blob[..SPAWN_LEN.load(Ordering::Acquire)]
}

/// Validate a spawn blob and resolve its program: `argv0\0[arg\0]…` with the
/// trailing NUL (processargs v1.1), ≤ [`SPAWN_ARGS`] items, argv0 = a manifest
/// name. Returns the window index; the parent window is still mapped here.
#[cfg(feature = "bsh-exec")]
fn resolve_spawn(blob: &[u8]) -> Option<usize> {
    if blob.len() < 2 || blob.len() > SPAWN_MAX || *blob.last()? != 0 {
        return None;
    }
    let items = blob[..blob.len() - 1].split(|&b| b == 0).count();
    if items == 0 || items > SPAWN_ARGS {
        return None;
    }
    let argv0 = &blob[..blob.iter().position(|&b| b == 0)?];
    specs().iter().position(|spec| spec.name() == argv0)
}

#[cfg(feature = "bsh-exec")]
#[cfg(feature = "bsh-verify-child")]
global_asm!(
    ".pushsection .bss",
    ".balign 4096",
    ".globl child_pt",
    "child_pt:",
    ".zero 86016",
    // Dedicated kernel stack for the second-window run: every child syscall
    // re-enters the dispatch chain from sys_kstack_top, so the whole run
    // (including the enter_user resume frame and its iret block) must stay
    // far below that region. 32 KiB leaves ample headroom; the run starts at
    // the high end and grows down.
    ".balign 4096",
    ".globl child_kstack_top",
    "child_kstack_top:",
    ".zero 32768",
    ".globl child_kstack_bottom",
    "child_kstack_bottom:",
    ".popsection"
);
#[cfg(all(feature = "bsh-exec", not(feature = "bsh-verify-child")))]
global_asm!(
    ".pushsection .bss",
    ".balign 4096",
    ".globl child_pt",
    "child_pt:",
    ".zero 73728",
    ".balign 4096",
    ".globl child_kstack_top",
    "child_kstack_top:",
    ".zero 32768",
    ".globl child_kstack_bottom",
    "child_kstack_bottom:",
    ".popsection"
);
#[cfg(feature = "bsh-exec")]
static CHILD_SESSION: bsh_channel::Session = bsh_channel::Session::new();

global_asm!(
    ".pushsection .bss",
    ".balign 4096",
    ".globl bsh_pt",
    "bsh_pt:",
    ".zero 12288",
    ".popsection"
);
extern "C" {
    static mut bsh_pt: [u64; 1536];
    static __kernel_end: u8;
    #[cfg(feature = "bsh-exec")]
    #[cfg(feature = "bsh-verify-child")]
    static mut child_pt: [u64; 10752];
    #[cfg(all(feature = "bsh-exec", not(feature = "bsh-verify-child")))]
    static mut child_pt: [u64; 9216];
    #[cfg(feature = "bsh-exec")]
    static sys_kstack_top: u8;
    #[cfg(feature = "bsh-exec")]
    static mut sys_user_rsp: u64;
    #[cfg(feature = "bsh-exec")]
    static mut sysret_main_rsp: u64;
}

pub(super) fn active() -> bool {
    EXIT_RIP.load(Ordering::Relaxed) != 0
}

pub(super) fn dispatch(nr: u64, arg: u64, rip: u64) -> Dispatch {
    if nr == u64::from(x86_wire::PROCESS_EXIT) && rip == EXIT_RIP.load(Ordering::Relaxed) as u64 {
        Dispatch::finish(arg as i32 as i64 as u64)
    } else {
        Dispatch::reply((-95i64) as u64)
    }
}

#[cfg(feature = "bsh-stdio")]
// The kernel continuation owns the session. No references escape the
// synchronous syscall path; IRQ handlers never access this slot.
static CHANNEL: core::sync::atomic::AtomicPtr<bsh_channel::Session> =
    core::sync::atomic::AtomicPtr::new(core::ptr::null_mut());

#[cfg(feature = "bsh-stdio")]
fn endpoints() -> Option<[(usize, u32); 2 + cfg!(feature = "bsh-input") as usize]> {
    Some([
        (env!("BERRY_BSH_SEND").parse().ok()?, x86_wire::CHANNEL_SEND),
        (env!("BERRY_BSH_RECV").parse().ok()?, x86_wire::CHANNEL_RECV),
        #[cfg(feature = "bsh-input")]
        (
            env!("BERRY_BSH_WAIT").parse().ok()?,
            x86_wire::OBJECT_WAIT_ONE,
        ),
    ])
}

#[cfg(feature = "bsh-stdio")]
pub(super) unsafe fn channel(nr: u64, handle: u64, rip: u64, tail: [usize; 4]) -> Option<i32> {
    // Child stubs live at their own addresses, disjoint from the parent's
    // window; route them before any parent session state is consulted.
    #[cfg(feature = "bsh-exec")]
    {
        // Only the current child's window is mapped, so a stub-address hit
        // is unambiguous even though every child links its own stubs.
        for spec in specs() {
            if rip == spec.recv as u64 + 10 {
                let stack = core::slice::from_raw_parts_mut(
                    spec.stack as *mut u8,
                    spec.top - spec.stack,
                );
                #[cfg(feature = "bsh-pipe")]
                if handle == bsh_channel::CHILD_IN as u64 {
                    // Preloaded stdin: chunk or EOF, never AGAIN.
                    let len = STDIN_LEN.load(Ordering::Acquire);
                    let buffer: &'static [u8; PIPE_BUF] = unsafe { &*core::ptr::addr_of!(STDIN_BUF) };
                    let data = &buffer[..len];
                    let pos = STDIN_POS.load(Ordering::Relaxed);
                    return match CHILD_SESSION.receive_chunk(handle, tail, data, pos, spec.stack, stack) {
                        Ok(n) => {
                            STDIN_POS.store(pos + n, Ordering::Relaxed);
                            Some(0)
                        }
                        Err(e) => Some(e),
                    };
                }
                // Bootstrap second message: the preloaded environment.
                #[cfg(feature = "bsh-env")]
                if handle == 1 && CHILD_SESSION.raw() == bsh_channel::DELIVERED_WITH_ENV {
                    let len = ENV_LEN.load(Ordering::Acquire);
                    let buffer: &'static [u8; ENV_MAX] = unsafe { &*core::ptr::addr_of!(ENV_BUF) };
                    return Some(CHILD_SESSION.receive_env(handle, tail, &buffer[..len], spec.stack, stack));
                }
                #[cfg(feature = "bsh-pipe")]
                {
                    let handles: &[u32] = if STDIN_LEN.load(Ordering::Acquire) > 0 {
                        &[bsh_channel::CHILD_OUT, bsh_channel::CHILD_IN]
                    } else {
                        &[bsh_channel::CHILD_OUT]
                    };
                    return Some(CHILD_SESSION.receive_named_with(
                        handle, tail, spawn_blob(), handles, spec.stack, stack,
                    ));
                }
                #[cfg(not(feature = "bsh-pipe"))]
                {
                    return Some(CHILD_SESSION.receive_named(
                        handle,
                        tail,
                        spawn_blob(),
                        spec.stack,
                        stack,
                    ));
                }
            }
            if rip == spec.send as u64 + 10 {
                // The leaf page index is window-relative, so the base has to
                // carry this child's child_pt slot offset.
                let pt = core::ptr::addr_of!(child_pt).cast::<u64>().add(spec.pt_off);
                let leaf = |i: usize| pt.add(i).read_volatile();
                #[cfg(feature = "bsh-pipe")]
                if CAPTURE_ON.load(Ordering::Relaxed) {
                    return Some(CHILD_SESSION.send(handle, tail, |ptr, len| {
                        capture_deliver(ptr, len, spec.base, spec.end, leaf)
                    }));
                }
                return Some(CHILD_SESSION.send(handle, tail, |ptr, len| {
                    console_deliver(ptr, len, spec.base, spec.end, leaf)
                }));
            }
        }
    }
    let Some(session) = CHANNEL.load(Ordering::Acquire).as_ref() else {
        return Some(-9);
    };
    // One immutable image and one task; no scheduling or mapping changes
    // between preflight and copy. No transfer of arbitrary handles or MMIO.
    let (address, word) = endpoints()?
        .into_iter()
        .find(|(_, word)| nr == u64::from(*word))?;
    if rip != address as u64 + 10 {
        return Some(-13);
    }
    #[cfg(feature = "bsh-input")]
    if word == x86_wire::OBJECT_WAIT_ONE {
        let stack = core::slice::from_raw_parts_mut(STACK as *mut u8, TOP - STACK);
        return Some(session.wait(handle, tail, STACK, stack, bsh_uart::wait));
    }
    if word == x86_wire::CHANNEL_RECV {
        // The complete stack was zeroed by EFI and checked RW-NX before entry.
        let stack = core::slice::from_raw_parts_mut(STACK as *mut u8, TOP - STACK);
        #[cfg(feature = "bsh-input")]
        if handle == 3 {
            return Some(session.input(handle, tail, STACK, stack, bsh_uart::read));
        }
        // Signed headless only. Project the boot-time UserDebug decision via
        // processargs v1.1; no production marker, trace gift, or new endpoint.
        #[cfg(all(feature = "bsh-verify-child", feature = "bsh-trace", feature = "bsh-env"))]
        if x86_trace::armed() {
            if let Some(rc) = session.parent_env(handle, tail, b"BERRY_X86_LAYER_TX=1\0", STACK, stack) {
                return Some(rc);
            }
        }
        return Some(session.receive(handle, tail, STACK, stack));
    }
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    let status = session.send(handle, tail, |ptr, len| {
        console_deliver(ptr, len, BASE, END, |i| pt.add(i).read_volatile())
    });
    if status == 0 && tail[1] == 0 {
        serial_puts(b"X86 bsh output EOF\n");
    }
    Some(status)
}

/// Console delivery shared by the parent and the child: validate the caller's
/// window, then mirror to the active display surfaces.
#[cfg(feature = "bsh-stdio")]
unsafe fn console_deliver(
    ptr: usize,
    len: usize,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64,
) -> Result<(), i32> {
    if !bsh_channel::readable(ptr, len, base, end, leaf) {
        return Err(-14);
    }
    let mut bytes = [0u8; 256];
    core::ptr::copy_nonoverlapping(ptr as *const u8, bytes.as_mut_ptr(), len);
    #[cfg(feature = "bsh-input")]
    if EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) {
        for &byte in &bytes[..len] {
            efi_window::put(byte);
        }
        serial_puts(&bytes[..len]); // optional output-only mirror
        return Ok(());
    }
    if bytes[..len].iter().copied().all(serial_putc) {
        Ok(())
    } else {
        Err(-5)
    }
}



#[cfg(feature = "bsh-exec")]
#[cfg(feature = "bsh-exec")]
/// Local Variant II TLS init for the second window: lld leaves a .tbss-only
/// TLS in the inter-LOAD padding, so the shared loader's covering check
/// rejects it. The child mapping pins the TLS page (NX|RW) explicitly; the
/// placement algorithm mirrors x86_tls::init exactly.
unsafe fn child_tls_init(file: &[u8], spec: &ChildSpec) -> Option<u64> {
    if file.len() < 64 {
        return None;
    }
    let phoff = u64::from_le_bytes(file[32..40].try_into().ok()?) as usize;
    let phnum = u16::from_le_bytes(file[56..58].try_into().ok()?) as usize;
    let mut seg: Option<(u64, u64, u64, u64)> = None; // vaddr, filesz, memsz, offset
    for i in 0..phnum {
        let p = file.get(phoff + i * 56..phoff + (i + 1) * 56)?;
        if u32::from_le_bytes(p[0..4].try_into().ok()?) == 7 {
            if seg.is_some() {
                return None;
            }
            let vaddr = u64::from_le_bytes(p[16..24].try_into().ok()?);
            let filesz = u64::from_le_bytes(p[32..40].try_into().ok()?);
            let memsz = u64::from_le_bytes(p[40..48].try_into().ok()?);
            let align = u64::from_le_bytes(p[48..56].try_into().ok()?);
            let offset = u64::from_le_bytes(p[8..16].try_into().ok()?);
            if filesz > memsz || memsz == 0 || memsz > PAGE as u64 - 8
                || align == 0 || !align.is_power_of_two() || align > PAGE as u64
                || vaddr % align != 0 || memsz % align.max(8) != 0
                || offset.checked_add(filesz).is_none_or(|e| e > file.len() as u64)
            {
                return None;
            }
            seg = Some((vaddr, filesz, memsz, offset));
        }
    }
    let (_, filesz, memsz, offset) = seg?;
    let slot = memsz + 8;
    if slot > PAGE as u64 {
        return None;
    }
    let page = &mut *(spec.tls as *mut [u8; PAGE]);
    page.fill(0);
    let start = offset as usize;
    page[..filesz as usize].copy_from_slice(&file[start..start + filesz as usize]);
    let tp = spec.tls as u64 + memsz;
    page[memsz as usize..slot as usize].copy_from_slice(&tp.to_le_bytes());
    Some(tp)
}


#[cfg(feature = "bsh-exec")]
fn child_stack(page: &mut [u8; PAGE], spec: &ChildSpec, blob: &[u8]) -> usize {
    // SysV-style initial stack over the spawn blob: argc, argv pointers into
    // the string block, NULL, empty envp, AT_PAGESZ, AT_ENTRY, AT_NULL. The
    // crt0 takes argv from the bootstrap channel, so this frame only has to be
    // self-consistent; it is built the same way for every item count.
    let items: [&[u8]; SPAWN_ARGS] = {
        let mut items: [&[u8]; SPAWN_ARGS] = [&[]; SPAWN_ARGS];
        for (slot, item) in items.iter_mut().zip(blob[..blob.len() - 1].split(|&b| b == 0)) {
            *slot = item;
        }
        items
    };
    let argc = blob[..blob.len() - 1].split(|&b| b == 0).count();
    let strings = spec.top - blob.len();
    let mut frame = [0usize; 1 + SPAWN_ARGS + 9];
    frame[0] = argc;
    let mut offset = strings;
    for (i, item) in items.iter().take(argc).enumerate() {
        frame[1 + i] = offset;
        offset += item.len() + 1;
    }
    frame[3 + argc..9 + argc].copy_from_slice(&[6, PAGE, 9, spec.entry, 0, 0]);
    let sp = (strings - frame.len() * 8) & !15;
    page.fill(0);
    page[strings - (spec.top - PAGE)..].copy_from_slice(blob);
    for (slot, value) in page[sp - (spec.top - PAGE)..]
        .chunks_exact_mut(8)
        .zip(frame)
    {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    sp
}

#[cfg(feature = "bsh-exec")]
fn child_flags(image: &Image<'_>, spec: &ChildSpec, va: usize) -> u64 {
    if (spec.stack..spec.top).contains(&va) || va == spec.tls {
        return NX | 7;
    }
    match image.page(va as u64).map(|p| p.permission()) {
        Some(Permission::Read) => NX | 5,
        Some(Permission::ReadExecute) => 5,
        Some(Permission::ReadWrite) => NX | 7,
        None => 0,
    }
}

/// Stage a pinned child, without granting CPL3 access. The caller must own an
/// inactive window with supervisor identity mappings. Shared by both runners.
#[cfg(feature = "bsh-exec")]
unsafe fn stage_child(index: usize, argv: &[u8]) -> Option<(u64, usize)> {
    let spec = &specs()[index];
    // Single source of truth: the bytes pinned from the staged archive. The
    // archive manifest stays a length/address oracle only (pinned()).
    let file = core::slice::from_raw_parts(
        CHILD_FILES[index].load(Ordering::Acquire),
        CHILD_LENS[index].load(Ordering::Acquire),
    );
    if file.is_empty() {
        return None;
    }
    let image = match Image::plan(file, spec.base as u64, spec.guard as u64) {
        Ok(v) => v, Err(_) => return None,
    };
    let _ = 0;
    if image.entry() != spec.entry as u64 {
        return None;
    }
    for (va, want) in [(spec.exit, xchild::EXIT_BYTES.as_slice()),
                       (spec.send, xchild::SEND_BYTES.as_slice()),
                       (spec.recv, xchild::RECV_BYTES.as_slice())] {
        let end = va + want.len();
        if child_flags(&image, spec, va & !(PAGE - 1)) != 5
            || child_flags(&image, spec, (end - 1) & !(PAGE - 1)) != 5
        {
            return None;
        }
    }
    let table = core::ptr::addr_of_mut!(child_pt).cast::<u64>().add(spec.pt_off);
    core::ptr::write_bytes(spec.base as *mut u8, 0, spec.end - spec.base);
    for (i, va) in (spec.base..spec.end).step_by(PAGE).enumerate() {
        if let Some(recipe) = image.page(va as u64) {
            recipe.fill(&mut *(va as *mut [u8; PAGE]));
        }
        let bits = child_flags(&image, spec, va);
        table.add(i).write_volatile(if bits == 0 { 0 } else { va as u64 | bits });
    }
    // Verify the mapped stub bytes only after staging the image pages.
    if spec.ipc != 0 {
        let ipc = spec.ipc;
        if child_flags(&image, spec, ipc & !(PAGE - 1)) != 5
            || child_flags(&image, spec, (ipc + 7) & !(PAGE - 1)) != 5
            || core::slice::from_raw_parts(ipc as *const u8, 8)
                != [0xb8, 0x65, 0, 0x52, 0x21, 0x0f, 5, 0xc3]
        { return None; }
    }
    for (va, want) in [(spec.exit, xchild::EXIT_BYTES.as_slice()),
                       (spec.send, xchild::SEND_BYTES.as_slice()),
                       (spec.recv, xchild::RECV_BYTES.as_slice())] {
        if core::slice::from_raw_parts(va as *const u8, want.len()) != want {
            return None;
        }
    }
    let tp = child_tls_init(file, spec)?;
    let sp = child_stack(&mut *((spec.top - PAGE) as *mut [u8; PAGE]), spec, argv);
    Some((tp, sp))
}

#[cfg(feature = "bsh-exec")]
unsafe fn execute_child() -> Option<i64> {
    let index = CURRENT.load(Ordering::Acquire);
    let spec = &specs()[index];
    let (tp, sp) = stage_child(index, spawn_blob())?;
    let l4 = core::ptr::addr_of_mut!(pml4).cast::<u64>();
    let l3 = core::ptr::addr_of_mut!(pdpt).cast::<u64>();
    let l2 = core::ptr::addr_of_mut!(pd).cast::<u64>();
    let table = core::ptr::addr_of_mut!(child_pt).cast::<u64>().add(spec.pt_off);
    // Install the child's FS base before the first user instruction: the
    // crt0 reads fs:[0] immediately. run_child restores the parent's FS.
    wrmsr(FS, tp);
    // A preloaded environment turns the bootstrap into a two-message grant.
    #[cfg(feature = "bsh-env")]
    if ENV_LEN.load(Ordering::Acquire) > 0 {
        CHILD_SESSION.grant_once_env();
    } else {
        CHILD_SESSION.grant_once();
    }
    #[cfg(not(feature = "bsh-env"))]
    CHILD_SESSION.grant_once();
    EXIT_RIP.store(spec.exit + 7, Ordering::Relaxed);
    for n in spec.l2_n..spec.l2_n + 3 {
        l2.add(n).write_volatile(table.add((n - spec.l2_n) * 512) as u64 | 7);
    }
    l4.write_volatile(l3 as u64 | 7);
    l3.write_volatile(l2 as u64 | 7);
    asm!("mov cr3, {}", in(reg) l4, options(nostack));
    // The run happens on the dedicated child kernel stack (child_kstack_*):
    // child syscalls re-enter the dispatch chain from sys_kstack_top, so this
    // frame must not share that region.
    let result = enter_user(spec.entry, sp, 2, 1);
    EXIT_RIP.store(0, Ordering::Relaxed);
    // Keep the shared tree user-walkable: the parent shell is still running
    // (this mirrors the running install, not the final boot teardown).
    l4.write_volatile(l3 as u64 | 7);
    l3.write_volatile(l2 as u64 | 7);
    for n in spec.l2_n..spec.l2_n + 3 {
        l2.add(n).write_volatile(((n as u64) << 21) | 0x83);
    }
    asm!("mov cr3, {}", in(reg) l4, options(nostack));
    let _ = CHILD_SESSION.finish(false);
    let _ = tp;
    (result != u64::MAX).then_some(result as i32 as i64)
}

/// Save the parent's syscall-entry state, run the child, restore everything,
/// and return the child's exit status as the spawn reply.
#[cfg(feature = "bsh-exec")]
static mut SAVED_RUN_RSP: u64 = 0;
// Written by syscall_entry while the user callee-saved registers are still
// pristine; the spawn path snapshots them into PARENT_* before the child's
// own syscalls overwrite these slots.
#[no_mangle]
pub static mut SAVED_RBX: u64 = 0;
#[no_mangle]
pub static mut SAVED_RBP: u64 = 0;
#[no_mangle]
pub static mut SAVED_R12: u64 = 0;
#[no_mangle]
pub static mut SAVED_R13: u64 = 0;
#[no_mangle]
pub static mut SAVED_R14: u64 = 0;
#[no_mangle]
pub static mut SAVED_R15: u64 = 0;
#[cfg(feature = "bsh-exec")]
static mut PARENT_RBX: u64 = 0;
#[cfg(feature = "bsh-exec")]
static mut PARENT_RBP: u64 = 0;
#[cfg(feature = "bsh-exec")]
static mut PARENT_R12: u64 = 0;
#[cfg(feature = "bsh-exec")]
static mut PARENT_R13: u64 = 0;
#[cfg(feature = "bsh-exec")]
static mut PARENT_R14: u64 = 0;
#[cfg(feature = "bsh-exec")]
static mut PARENT_R15: u64 = 0;

#[cfg(feature = "bsh-exec")]
unsafe fn reply_sysret(code: u64) -> ! {
    // Mirrors syscall_entry's reply epilogue from a fresh frame: the eight
    // syscall words at [sys_kstack_top-64, sys_kstack_top) were restored by
    // run_child, sys_user_rsp points at the parent's stack.
    unsafe {
        core::arch::asm!(
            "movabsq $sys_kstack_top, %rsp",
            "subq $64, %rsp",
            "addq $32, %rsp",
            // Capture the reply value from rdi BEFORE the hygiene xors.
            "movq %rdi, %rax",
            "xor %edi, %edi",
            "xor %esi, %esi",
            "xor %r8d, %r8d",
            "xor %r9d, %r9d",
            "addq $16, %rsp",
            "popq %rcx",
            "popq %r11",
            "movq {srbx}(%rip), %rbx",
            "movq {sbp}(%rip), %rbp",
            "movq {s12}(%rip), %r12",
            "movq {s13}(%rip), %r13",
            "movq {s14}(%rip), %r14",
            "movq {s15}(%rip), %r15",
            "movq sys_user_rsp(%rip), %rsp",
            "sysretq",
            in("rdi") code,
            srbx = sym PARENT_RBX,
            sbp = sym PARENT_RBP,
            s12 = sym PARENT_R12,
            s13 = sym PARENT_R13,
            s14 = sym PARENT_R14,
            s15 = sym PARENT_R15,
            options(noreturn, att_syntax),
        )
    }
}

#[cfg(feature = "bsh-exec")]
unsafe fn run_on_child_kstack() -> ! {
    // Switch to the dedicated 8 KiB child-run stack around the whole run.
    // Only the call and the result register cross the switch; this frame's
    // own locals stay register/rbp-resident, which the single-call shape
    // guarantees.
    extern "C" {
        // The high end: the stack grows down from here.
        static child_kstack_bottom: u8;
    }
    unsafe {
        core::arch::asm!(
            // The original rsp parks in a static (absolute addressing, no
            // register survives the call; a caller-saved scratch would turn
            // the restore into a wild rsp).
            "mov qword ptr [{save}], rsp",
            "mov rsp, {top}",
            "call {run}",
            "mov rdi, rax",
            "mov rsp, qword ptr [{save}]",
            "call {done}",
            "ud2",
            save = sym SAVED_RUN_RSP,
            top = in(reg) core::ptr::addr_of!(child_kstack_bottom) as usize,
            run = sym run_child,
            done = sym child_done,
            options(noreturn),
        );
    }
}

#[cfg(feature = "bsh-exec")]
unsafe fn child_done(code: i64) -> ! {
    // Reached on the original syscall stack after the run; every slot the
    // nested child syscalls rewrote is dead by construction (nothing returns
    // through them). Hand the exit code straight to the reply epilogue.
    reply_sysret(code as u32 as u64)
}

#[cfg(feature = "bsh-exec")]
unsafe fn run_child() -> i64 {
    extern "C" {
        fn enter_user(rip: usize, rsp: usize, rflags: u64, bootstrap: usize) -> u64;
    }
    let top = core::ptr::addr_of!(sys_kstack_top) as *mut u64;
    let mut frame = [0u64; 8];
    core::ptr::copy_nonoverlapping(top.sub(8), frame.as_mut_ptr(), 8);
    let saved_user_rsp = core::ptr::read_volatile(core::ptr::addr_of!(sys_user_rsp));
    let saved_main_rsp = core::ptr::read_volatile(core::ptr::addr_of!(sysret_main_rsp));
    let saved_exit_rip = EXIT_RIP.load(Ordering::Relaxed);
    let saved_fs = rdmsr(FS);
    let l2 = core::ptr::addr_of_mut!(pd).cast::<u64>();
    let saved_parent = [
        l2.add(1).read_volatile(),
        l2.add(2).read_volatile(),
        l2.add(3).read_volatile(),
    ];
    // Hide the parent window from CPL3 for the whole child run.
    let l4 = core::ptr::addr_of_mut!(pml4).cast::<u64>();
    let saved_fb = revoke_fb(l4);
    for n in 1..=3 {
        l2.add(n).write_volatile(((n as u64) << 21) | 0x83);
    }
    asm!("mov cr3, {}", in(reg) l4, options(nostack));
    let result = execute_child().unwrap_or(-6);
    #[cfg(feature = "bsh-pipe")]
    pipe_finish();
    #[cfg(all(feature = "bsh-env", not(feature = "bsh-pipe")))]
    env_finish();
    // The child window is already revoked; reinstate the parent verbatim.
    if let Some(entry) = saved_fb {
        l4.add(efi_window::FbTables::SLOT).write_volatile(entry);
    }
    for (n, word) in (1..=3).zip(saved_parent) {
        l2.add(n).write_volatile(word);
    }
    asm!("mov cr3, {}", in(reg) l4, options(nostack));
    wrmsr(FS, saved_fs);
    EXIT_RIP.store(saved_exit_rip, Ordering::Relaxed);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(sys_user_rsp), saved_user_rsp);
    core::ptr::write_volatile(core::ptr::addr_of_mut!(sysret_main_rsp), saved_main_rsp);
    core::ptr::copy_nonoverlapping(frame.as_ptr(), top.sub(8), 8);
    result
}

/// x86 guest clock: the two bsh stubs (same 11-byte channel shape), baked
/// from the bsh map; verified byte-for-byte before the first user instruction.
#[cfg(feature = "bsh-clock")]
fn clock_endpoints() -> Option<[(usize, u32); 3]> {
    Some([
        (env!("BERRY_BSH_CLOCK").parse().ok()?, x86_wire::CLOCK_READ),
        (env!("BERRY_BSH_SLEEP").parse().ok()?, x86_wire::THREAD_SLEEP),
        (env!("BERRY_BSH_CLOCK_DATE").parse().ok()?, x86_wire::CLOCK_DATE),
    ])
}

/// CMOS RTC (MC146818, ports 0x70/0x71) as UTC civil time. Reads twice around
/// the update-in-progress flag; BCD vs binary and 24h vs 12h come from status
/// register B; the century register (0x32) is honoured when populated, else
/// 20xx. `None` when the clock never settles (no RTC / busy loop).
#[cfg(feature = "bsh-clock")]
fn rtc_utc() -> Option<(u32, u32, u32, u32, u32, u32)> {
    unsafe fn cmos(reg: u8) -> u8 {
        unsafe {
            outb(0x70, reg);
            inb(0x71)
        }
    }
    let convert = |raw: u8, bcd: bool| -> u32 {
        if bcd { u32::from(raw >> 4) * 10 + u32::from(raw & 0x0f) } else { u32::from(raw) }
    };
    for _ in 0..1000 {
        if unsafe { cmos(0x0a) } & 0x80 != 0 {
            continue; // update in progress
        }
        let (s, mi, h, d, mo, y, c) = unsafe { (cmos(0x00), cmos(0x02), cmos(0x04), cmos(0x07), cmos(0x08), cmos(0x09), cmos(0x32)) };
        if unsafe { cmos(0x0a) } & 0x80 != 0 || unsafe { cmos(0x00) } != s {
            continue; // torn read across a second boundary
        }
        let status_b = unsafe { cmos(0x0b) };
        let bcd = status_b & 0x04 == 0;
        let mut hour = convert(h & 0x7f, bcd);
        if status_b & 0x02 == 0 && h & 0x80 != 0 {
            hour = hour % 12 + 12; // 12-hour mode with the PM bit set
        }
        let year = convert(y, bcd) + if c == 0 || c == 0xff { 2000 } else { convert(c, bcd) * 100 };
        let (month, day, minute, second) = (convert(mo, bcd), convert(d, bcd), convert(mi, bcd), convert(s, bcd));
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        return Some((year, month, day, hour, minute, second));
    }
    None
}

/// PIT tick in nanoseconds (100 Hz): the clock's only quantum.
#[cfg(feature = "bsh-clock")]
const TICK_NS: u64 = 10_000_000;

/// CLOCK_READ / THREAD_SLEEP for the parent shell: MONOTONIC ns = ticks × 10 ms
/// (advances only while the kernel waits in HLT or sleeps; user mode runs with
/// IF=0), sleep parks on the same ticks until the absolute deadline.
#[cfg(feature = "bsh-clock")]
pub(super) unsafe fn clock(nr: u64, arg: usize, rip: u64, tail: [usize; 4]) -> Option<i32> {
    let [(read, _), (sleep, _), (date, _)] = clock_endpoints()?;
    if rip == date as u64 + 10 && nr == u64::from(x86_wire::CLOCK_DATE) {
        let Some((year, month, day, hour, minute, second)) = rtc_utc() else {
            return Some(-6); // ENXIO: no real-time clock
        };
        let out = tail[0];
        let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
        if !bsh_channel::writable(out, 8, BASE, END, |i| pt.add(i).read_volatile()) {
            return Some(-14);
        }
        let packed = (u64::from(year) << 40) | (u64::from(month) << 32) | (u64::from(day) << 24)
            | (u64::from(hour) << 16) | (u64::from(minute) << 8) | u64::from(second);
        unsafe { (out as *mut u64).write_volatile(packed) };
        return Some(0);
    }
    if rip == read as u64 + 10 && nr == u64::from(x86_wire::CLOCK_READ) {
        if arg != 0 {
            return Some(-22); // EINVAL：只有 CLOCK_MONOTONIC
        }
        let out = tail[0];
        let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
        if !bsh_channel::writable(out, 8, BASE, END, |i| pt.add(i).read_volatile()) {
            return Some(-14);
        }
        (out as *mut u64).write_volatile(TIMER_TICKS.load(Ordering::Relaxed) as u64 * TICK_NS);
        return Some(0);
    }
    if rip == sleep as u64 + 10 && nr == u64::from(x86_wire::THREAD_SLEEP) {
        let target = (arg as u64).div_ceil(TICK_NS);
        while (TIMER_TICKS.load(Ordering::Relaxed) as u64) < target {
            // IRQ0 is the only unmasked source here; HLT wakes on the next tick.
            core::arch::asm!("sti", "hlt", "cli", options(nomem, nostack));
        }
        return Some(0);
    }
    None
}

/// Archive-manifest program names for the parent shell (`type`, Tab completion):
/// the NUL-separated list in registry order. Returns the required byte count;
/// copies only when `cap` is large enough and every destination page is a
/// writable parent-window page (listxattr-style sizing).
#[cfg(feature = "bsh-exec")]
pub(super) unsafe fn programs(nr: u64, ptr: usize, rip: u64, cap: usize) -> Option<isize> {
    if nr != u64::from(x86_wire::PROCESS_LIST) {
        return None;
    }
    let stub = env!("BERRY_BSH_PROGRAMS").parse::<usize>().ok()?;
    if rip != stub as u64 + 7 {
        return Some(-13);
    }
    let required: usize = specs().iter().map(|spec| spec.name().len() + 1).sum();
    if required == 0 || cap < required {
        return Some(required as isize);
    }
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    if !bsh_channel::writable(ptr, required, BASE, END, |i| pt.add(i).read_volatile()) {
        return Some(-14);
    }
    let mut at = ptr as *mut u8;
    for spec in specs() {
        core::ptr::copy_nonoverlapping(spec.name().as_ptr(), at, spec.name().len());
        at = at.add(spec.name().len());
        at.write(0);
        at = at.add(1);
    }
    Some(required as isize)
}

/// Environment message (`bsh-env`): the parent preloads a NUL-separated
/// `K=V` blob for the next spawn; the child's libc receives it as the bootstrap
/// second message and installs `environ` (processargs v1.1 消息二).
#[cfg(feature = "bsh-env")]
const ENV_MAX: usize = 192;
#[cfg(feature = "bsh-env")]
static mut ENV_BUF: [u8; ENV_MAX] = [0; ENV_MAX];
#[cfg(feature = "bsh-env")]
static ENV_LEN: AtomicUsize = AtomicUsize::new(0);

#[cfg(feature = "bsh-env")]
fn env_endpoint() -> Option<(usize, u32)> {
    Some((env!("BERRY_BSH_ENV_LOAD").parse().ok()?, x86_wire::PROCESS_ENV_LOAD))
}

/// ENV_LOAD (blob ≤ 192 B, every source page validated in ≤ 256-byte chunks
/// before any copy) for the parent shell; consumed by the next spawn.
#[cfg(feature = "bsh-env")]
pub(super) unsafe fn env_load(nr: u64, arg: usize, rip: u64, tail: [usize; 4]) -> Option<isize> {
    let (stub, word) = env_endpoint()?;
    if nr != u64::from(word) || rip != stub as u64 + 7 {
        return None;
    }
    let len = tail[0];
    if len > ENV_MAX {
        return Some(-22);
    }
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    let mut at = arg;
    let mut left = len;
    while left > 0 {
        let n = left.min(256);
        if !bsh_channel::readable(at, n, BASE, END, |i| unsafe { pt.add(i).read_volatile() }) {
            return Some(-14);
        }
        at += n;
        left -= n;
    }
    unsafe { core::ptr::copy_nonoverlapping(arg as *const u8, core::ptr::addr_of_mut!(ENV_BUF) as *mut u8, len) };
    ENV_LEN.store(len, Ordering::Release);
    Some(0)
}

/// Data disk (`bsh-blk`): BLK_INFO (sector count → u64) and BLK_RW (one sector,
/// op 0 read / 1 write) for the parent shell. The virtio-blk device is brought
/// up lazily on the first call; an absent disk answers ENXIO (-6) for every call.
#[cfg(feature = "bsh-blk")]
static BLK_STATE: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

#[cfg(feature = "bsh-blk")]
fn blk_endpoints() -> Option<[(usize, u32); 2]> {
    Some([
        (env!("BERRY_BSH_BLK_INFO").parse().ok()?, x86_wire::BLK_INFO),
        (env!("BERRY_BSH_BLK_RW").parse().ok()?, x86_wire::BLK_RW),
    ])
}

#[cfg(feature = "bsh-blk")]
pub(super) unsafe fn blk(nr: u64, arg: usize, rip: u64, tail: [usize; 4]) -> Option<i32> {
    let [(info, _), (rw, _)] = blk_endpoints()?;
    let is_info = rip == info as u64 + 10 && nr == u64::from(x86_wire::BLK_INFO);
    let is_rw = rip == rw as u64 + 10 && nr == u64::from(x86_wire::BLK_RW);
    if !is_info && !is_rw {
        return None; // some other syscall: never touched here
    }
    if BLK_STATE.load(Ordering::Relaxed) == 0 {
        BLK_STATE.store(if unsafe { crate::bsh_blk::init() } { 1 } else { 2 }, Ordering::Relaxed);
    }
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    let write_out = |value: u64| -> Option<i32> {
        if !unsafe { bsh_channel::writable(arg, 8, BASE, END, |i| pt.add(i).read_volatile()) } {
            return Some(-14);
        }
        unsafe { (arg as *mut u64).write_volatile(value) };
        None
    };
    let Some(sectors) = crate::bsh_blk::sectors() else {
        // Diagnostics ride on the error path: -60 - stage (stage = how far bring-up got);
        // BLK_INFO additionally receives the bring-up diagnostic word.
        let stage = i32::from(crate::bsh_blk::STAGE.load(Ordering::Relaxed));
        if is_info {
            if let Some(e) = write_out(crate::bsh_blk::diag()) {
                return Some(e);
            }
        }
        return Some(-60 - stage);
    };
    if is_info {
        return write_out(sectors).or(Some(0));
    }
    // `arg` (rdi) is the sector buffer; tail = [rsi, rdx, r10, r8]: lba in rsi, op in rdx.
    let [lba, op, _, _] = tail;
    if op > 1 || lba as u64 >= sectors {
        return Some(-22);
    }
    let allowed = match op {
        0 => unsafe { bsh_channel::writable_sector(arg, 512, BASE, END, |i| pt.add(i).read_volatile()) },
        _ => unsafe { bsh_channel::readable_sector(arg, 512, BASE, END, |i| pt.add(i).read_volatile()) },
    };
    if !allowed {
        return Some(-14);
    }
    let ok = unsafe {
        match op {
            0 => crate::bsh_blk::read(lba as u64, arg as *mut u8),
            _ => crate::bsh_blk::write(lba as u64, arg as *const u8),
        }
    };
    Some(if ok { 0 } else { -5 })
}

/// Pipes for the parent shell (`bsh-pipe`): the child's stdout is captured
/// into kernel memory instead of the console, drained by CAPTURE_READ; the
/// next spawn's stdin is preloaded by STDIN_LOAD and handed to the child as
/// its second bootstrap handle. One child runs at a time, so plain statics
/// with acquire/release publication are enough.
#[cfg(feature = "bsh-pipe")]
const PIPE_BUF: usize = 64 * 1024;
#[cfg(feature = "bsh-pipe")]
static mut CAPTURE_BUF: [u8; PIPE_BUF] = [0; PIPE_BUF];
#[cfg(feature = "bsh-pipe")]
static CAPTURE_LEN: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "bsh-pipe")]
static CAPTURE_DROP: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "bsh-pipe")]
static CAPTURE_ON: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "bsh-pipe")]
static mut STDIN_BUF: [u8; PIPE_BUF] = [0; PIPE_BUF];
#[cfg(feature = "bsh-pipe")]
static STDIN_LEN: AtomicUsize = AtomicUsize::new(0);
#[cfg(feature = "bsh-pipe")]
static STDIN_POS: AtomicUsize = AtomicUsize::new(0);

/// Start of a spawn: fresh capture, stdin cursor at the beginning.
#[cfg(feature = "bsh-pipe")]
fn pipe_begin(capture: bool) {
    CAPTURE_LEN.store(0, Ordering::Relaxed);
    CAPTURE_DROP.store(0, Ordering::Relaxed);
    CAPTURE_ON.store(capture, Ordering::Relaxed);
    STDIN_POS.store(0, Ordering::Relaxed);
}

/// End of a spawn: capture mode off, preloaded stdin consumed (the next
/// spawn runs without stdin unless the parent loads again).
#[cfg(feature = "bsh-pipe")]
fn pipe_finish() {
    CAPTURE_ON.store(false, Ordering::Relaxed);
    STDIN_LEN.store(0, Ordering::Release);
    #[cfg(feature = "bsh-env")]
    ENV_LEN.store(0, Ordering::Release); // preloaded environment is single-shot
}

/// End of a spawn without `bsh-pipe`: the preloaded environment is still
/// single-shot.
#[cfg(all(feature = "bsh-env", not(feature = "bsh-pipe")))]
fn env_finish() {
    ENV_LEN.store(0, Ordering::Release);
}

/// Child stdout while capturing: append to the kernel buffer, counting what
/// does not fit (the parent reports it as dropped, like the ARM64 pipe cap).
#[cfg(feature = "bsh-pipe")]
unsafe fn capture_deliver(
    ptr: usize,
    len: usize,
    base: usize,
    end: usize,
    leaf: impl Fn(usize) -> u64,
) -> Result<(), i32> {
    if !bsh_channel::readable(ptr, len, base, end, leaf) {
        return Err(-14);
    }
    let at = CAPTURE_LEN.load(Ordering::Relaxed);
    let room = PIPE_BUF - at;
    let n = len.min(room);
    core::ptr::copy_nonoverlapping(ptr as *const u8, (core::ptr::addr_of_mut!(CAPTURE_BUF) as *mut u8).add(at), n);
    CAPTURE_LEN.store(at + n, Ordering::Relaxed);
    if n < len {
        CAPTURE_DROP.fetch_add(len - n, Ordering::Relaxed);
    }
    Ok(())
}

/// The three pipe stubs of the parent shell, baked from the bsh map and
/// verified byte-for-byte before the first user instruction.
#[cfg(feature = "bsh-pipe")]
fn pipe_endpoints() -> Option<[(usize, u32); 3]> {
    Some([
        (env!("BERRY_BSH_SPAWN_CAPTURE").parse().ok()?, x86_wire::PROCESS_SPAWN_CAPTURE),
        (env!("BERRY_BSH_CAPTURE_READ").parse().ok()?, x86_wire::PROCESS_CAPTURE_READ),
        (env!("BERRY_BSH_STDIN_LOAD").parse().ok()?, x86_wire::PROCESS_STDIN_LOAD),
    ])
}

/// CAPTURE_READ (dst, offset, cap ≤ 256 → bytes, 0 past the end) and
/// STDIN_LOAD (data ≤ 64 KiB, every page validated in ≤ 256-byte chunks
/// before any copy) for the parent shell.
#[cfg(feature = "bsh-pipe")]
pub(super) unsafe fn pipe_transfer(nr: u64, arg: usize, rip: u64, tail: [usize; 4]) -> Option<isize> {
    let [(_, _), (read, read_word), (load, _)] = pipe_endpoints()?;
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    let leaf = |i: usize| unsafe { pt.add(i).read_volatile() };
    if nr == u64::from(read_word) && rip == read as u64 + 10 {
        let (offset, cap) = (tail[0], tail[1]);
        if cap > 256 {
            return Some(-22);
        }
        if cap == 0 {
            // Sizing/diagnostic call: bytes the capture had to drop.
            return Some(CAPTURE_DROP.load(Ordering::Acquire) as isize);
        }
        let len = CAPTURE_LEN.load(Ordering::Acquire);
        if offset >= len {
            return Some(0);
        }
        let n = cap.min(len - offset);
        if !bsh_channel::writable(arg, n, BASE, END, leaf) {
            return Some(-14);
        }
        core::ptr::copy_nonoverlapping((core::ptr::addr_of!(CAPTURE_BUF) as *const u8).add(offset), arg as *mut u8, n);
        return Some(n as isize);
    }
    if nr == u64::from(x86_wire::PROCESS_STDIN_LOAD) && rip == load as u64 + 7 {
        let len = tail[0];
        if len > PIPE_BUF {
            return Some(-22);
        }
        let mut at = arg;
        let mut left = len;
        while left > 0 {
            let n = left.min(256);
            if !bsh_channel::readable(at, n, BASE, END, leaf) {
                return Some(-14);
            }
            at += n;
            left -= n;
        }
        core::ptr::copy_nonoverlapping(arg as *const u8, core::ptr::addr_of_mut!(STDIN_BUF) as *mut u8, len);
        STDIN_POS.store(0, Ordering::Relaxed);
        STDIN_LEN.store(len, Ordering::Release);
        return Some(0);
    }
    None
}

/// RAM files for the parent shell (`bsh-ramfs`): a flat, reboot-volatile store
/// beside the read-only archive. Bump-allocated from one pool (no compaction:
/// removed entries leak their bytes until the table empties), at most
/// [`RAMFS_CAP`] entries of [`RAMFS_FILE_MAX`] bytes each, keys ≤ 32 bytes in
/// `/`-separated segments (one trailing slash marks a directory entry and
/// takes one of the 32 bytes), never shadowing an archive entry.
#[cfg(feature = "bsh-ramfs")]
const RAMFS_CAP: usize = 32;
#[cfg(feature = "bsh-ramfs")]
const RAMFS_NAME_MAX: usize = 32;
#[cfg(feature = "bsh-ramfs")]
const RAMFS_FILE_MAX: usize = 64 * 1024;
#[cfg(feature = "bsh-ramfs")]
const RAMFS_POOL: usize = 512 * 1024;
#[cfg(feature = "bsh-ramfs")]
struct RamEntry {
    name: [u8; RAMFS_NAME_MAX],
    name_len: usize,
    offset: usize,
    len: usize,
}
#[cfg(feature = "bsh-ramfs")]
impl RamEntry {
    const EMPTY: RamEntry = RamEntry { name: [0; RAMFS_NAME_MAX], name_len: 0, offset: 0, len: 0 };

    fn name(&self) -> &[u8] {
        &self.name[..self.name_len]
    }

    /// Comparison key: the name without its directory suffix (`d/` → `d`).
    fn key(&self) -> &[u8] {
        self.name().strip_suffix(b"/").unwrap_or(self.name())
    }
}
#[cfg(feature = "bsh-ramfs")]
static mut RAMFS_ENTRIES: [RamEntry; RAMFS_CAP] = [RamEntry::EMPTY; RAMFS_CAP];
#[cfg(feature = "bsh-ramfs")]
static mut RAMFS_BYTES: [u8; RAMFS_POOL] = [0; RAMFS_POOL];
#[cfg(feature = "bsh-ramfs")]
static RAMFS_USED: AtomicUsize = AtomicUsize::new(0);

/// The four ramfs stubs of the parent shell (baked from the bsh map) and their
/// ABI words; verified byte-for-byte before the first user instruction.
#[cfg(feature = "bsh-ramfs")]
fn ramfs_endpoints() -> Option<[(usize, u32); 4]> {
    Some([
        (env!("BERRY_BSH_RAMFS_LIST").parse().ok()?, x86_wire::RAMFS_LIST),
        (env!("BERRY_BSH_RAMFS_READ").parse().ok()?, x86_wire::RAMFS_READ),
        (env!("BERRY_BSH_RAMFS_WRITE").parse().ok()?, x86_wire::RAMFS_WRITE),
        (env!("BERRY_BSH_RAMFS_REMOVE").parse().ok()?, x86_wire::RAMFS_REMOVE),
    ])
}

/// RAMFS_LIST (listxarg-style names), RAMFS_READ (exact name, offset, ≤ 256 B
/// chunks), RAMFS_WRITE (whole file ≤ 64 KiB, replace or append; every source
/// page validated before any copy; refuses archive names with -17), RAMFS_REMOVE
/// (exact name; the pool resets once the table is empty).
#[cfg(feature = "bsh-ramfs")]
pub(super) unsafe fn ramfs(nr: u64, arg: usize, rip: u64, tail: [usize; 4]) -> Option<isize> {
    let [(list, list_word), (read, read_word), (write, write_word), (remove, remove_word)] =
        ramfs_endpoints()?;
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    let leaf = |i: usize| unsafe { pt.add(i).read_volatile() };
    let entries: &[RamEntry; RAMFS_CAP] = unsafe { &*core::ptr::addr_of!(RAMFS_ENTRIES) };
    if nr == u64::from(list_word) && rip == list as u64 + 7 {
        let required: usize = entries.iter().filter(|e| e.name_len != 0).map(|e| e.name_len + 1).sum();
        let cap = tail[0];
        if required == 0 || cap < required {
            return Some(required as isize);
        }
        let mut at = arg;
        let mut left = required;
        while left > 0 {
            let n = left.min(256);
            if !bsh_channel::writable(at, n, BASE, END, leaf) {
                return Some(-14);
            }
            at += n;
            left -= n;
        }
        let mut at = arg as *mut u8;
        for entry in entries.iter().filter(|e| e.name_len != 0) {
            core::ptr::copy_nonoverlapping(entry.name.as_ptr(), at, entry.name_len);
            at = at.add(entry.name_len);
            at.write(0);
            at = at.add(1);
        }
        return Some(required as isize);
    }
    // Shared name lookup for READ/WRITE/REMOVE: a validated ≤ 32-byte flat name.
    // Path grammar: 1..=32 bytes of `/`-separated segments (each non-empty, not
    // `.`/`..`, bytes ≥ 0x20 and not DEL), no leading slash; a single trailing
    // slash marks a directory entry (data-less). `Some(is_dir)` or `None`.
    let name_ok = |len: usize, ptr: usize, want: &mut [u8; RAMFS_NAME_MAX]| -> Option<bool> {
        if len == 0 || len > RAMFS_NAME_MAX || !bsh_channel::readable(ptr, len, BASE, END, leaf) {
            return None;
        }
        unsafe { core::ptr::copy_nonoverlapping(ptr as *const u8, want.as_mut_ptr(), len) };
        let name = &want[..len];
        let is_dir = name.ends_with(b"/");
        let body = name.strip_suffix(b"/").unwrap_or(name);
        if body.is_empty() || body.ends_with(b"/") {
            return None;
        }
        body.split(|&b| b == b'/').all(|seg| {
            !seg.is_empty() && seg != b"." && seg != b".." && seg.iter().all(|&b| b >= 0x20 && b != 0x7f)
        })
        .then_some(is_dir)
    };
    // Every directory prefix of `name` (`a/`, `a/b/` for `a/b/c`) must exist as
    // a directory entry; single-segment names need nothing.
    let parents_exist = |entries: &[RamEntry], name: &[u8]| -> bool {
        let mut at = 0usize;
        while let Some(slash) = name[at..].iter().position(|&b| b == b'/') {
            at += slash + 1;
            let prefix = &name[..at];
            if prefix.len() == name.len() {
                break; // the trailing slash of a directory entry is not a parent
            }
            if !entries.iter().any(|e| e.name_len != 0 && e.name() == prefix) {
                return false;
            }
        }
        true
    };
    if nr == u64::from(read_word) && rip == read as u64 + 10 {
        let [name_len, offset, dst, cap] = tail;
        let mut want = [0u8; RAMFS_NAME_MAX];
        if cap > 256 {
            return Some(-22);
        }
        match name_ok(name_len, arg, &mut want) {
            None => return Some(-14),
            Some(true) => return Some(-22), // EISDIR
            Some(false) => {}
        }
        let Some(entry) = entries.iter().find(|e| e.name_len != 0 && e.name() == &want[..name_len]) else {
            return Some(-2); // ENOENT
        };
        if offset > entry.len {
            return Some(-22);
        }
        let n = cap.min(entry.len - offset);
        if n == 0 {
            return Some(0);
        }
        if !bsh_channel::writable(dst, n, BASE, END, leaf) {
            return Some(-14);
        }
        let pool: &[u8; RAMFS_POOL] = unsafe { &*core::ptr::addr_of!(RAMFS_BYTES) };
        core::ptr::copy_nonoverlapping(pool[entry.offset + offset..].as_ptr(), dst as *mut u8, n);
        return Some(n as isize);
    }
    if nr == u64::from(write_word) && rip == write as u64 + 10 {
        let [name_len, src, len, append] = tail;
        let mut want = [0u8; RAMFS_NAME_MAX];
        let is_dir = match name_ok(name_len, arg, &mut want) {
            None => return Some(-22),
            Some(is_dir) => is_dir,
        };
        let name = &want[..name_len];
        if len > RAMFS_FILE_MAX || (is_dir && (len != 0 || append != 0)) {
            return Some(-22);
        }
        let archive_count = ARCHIVE_COUNT.load(Ordering::Acquire);
        let table: &'static [ArchiveEntry; ARCHIVE_CAP] = unsafe { &*core::ptr::addr_of!(ARCHIVE_ENTRIES) };
        let archive: &[ArchiveEntry] = &table[..archive_count.min(ARCHIVE_CAP)];
        // One comparison key for every conflict below: the name without its
        // directory suffix (`d/` → `d`). Nothing is ever appended to the
        // caller's fixed-size buffer — a full-length 32-byte file name has no
        // room for a `/`, and no directory key could carry that name anyway.
        let body = name.strip_suffix(b"/").unwrap_or(name);
        // Archive entries are read-only: neither a file nor a directory may
        // take their name: a directory name shadows every entry below it, and
        // a directory entry may not shadow an archive file of the same name.
        let shadows_archive = archive.iter().any(|e| {
            let a = e.name();
            a == body || (a.len() > body.len() && a.starts_with(body) && a[body.len()] == b'/')
        });
        if shadows_archive {
            return Some(-17); // EEXIST
        }
        if !parents_exist(entries, name) {
            return Some(-2); // ENOENT: a parent directory does not exist
        }
        let existing = entries.iter().position(|e| e.name_len != 0 && e.name() == name);
        if is_dir && existing.is_some() {
            return Some(-17); // EEXIST: mkdir over an existing directory
        }
        // A file and a directory of the same name cannot coexist.
        if existing.is_none() {
            if entries.iter().any(|e| e.name_len != 0 && e.key() == body) {
                return Some(-17);
            }
        }
        let old_len = match existing {
            Some(i) if append != 0 => entries[i].len,
            Some(_) => 0,
            None => 0,
        };
        let Some(total) = old_len.checked_add(len) else {
            return Some(-22);
        };
        if total > RAMFS_FILE_MAX {
            return Some(-27); // EFBIG
        }
        let used = RAMFS_USED.load(Ordering::Acquire);
        let Some(end) = used.checked_add(total) else {
            return Some(-28);
        };
        if end > RAMFS_POOL {
            return Some(-28); // ENOSPC
        }
        // The table slot is part of the conflict checks: a full table refuses
        // before a single pool byte moves.
        let slot = existing.unwrap_or_else(|| entries.iter().position(|e| e.name_len == 0).unwrap_or(RAMFS_CAP));
        if slot == RAMFS_CAP {
            return Some(-28);
        }
        // Validate every source page (≤ 256-byte chunks) before touching the pool.
        let mut at = src;
        let mut left = len;
        while left > 0 {
            let n = left.min(256);
            if !bsh_channel::readable(at, n, BASE, END, leaf) {
                return Some(-14);
            }
            at += n;
            left -= n;
        }
        let pool: &mut [u8; RAMFS_POOL] = unsafe { &mut *core::ptr::addr_of_mut!(RAMFS_BYTES) };
        if let Some(i) = existing {
            if append != 0 && entries[i].len > 0 {
                let (from, count) = (entries[i].offset, entries[i].len);
                core::ptr::copy(pool[from..from + count].as_ptr(), pool[used..].as_mut_ptr(), count);
            }
        }
        unsafe { core::ptr::copy_nonoverlapping(src as *const u8, pool[used..].as_mut_ptr().add(old_len), len) };
        let table: &mut [RamEntry; RAMFS_CAP] = unsafe { &mut *core::ptr::addr_of_mut!(RAMFS_ENTRIES) };
        let entry = &mut table[slot];
        entry.name[..name_len].copy_from_slice(name);
        entry.name_len = name_len;
        entry.offset = used;
        entry.len = total;
        RAMFS_USED.store(used + total, Ordering::Release);
        return Some(0);
    }
    if nr == u64::from(remove_word) && rip == remove as u64 + 7 {
        let mut want = [0u8; RAMFS_NAME_MAX];
        let is_dir = match name_ok(tail[0], arg, &mut want) {
            None => return Some(-14),
            Some(is_dir) => is_dir,
        };
        let mut name = &want[..tail[0]];
        // A file name that is not a file may name a directory entry (`d` →
        // `d/`): match on the entry key with its suffix stripped — the
        // caller's name may already be the full 32 bytes, so nothing is
        // appended to it.
        if !is_dir {
            let found = entries.iter().any(|e| e.name_len != 0 && e.name() == name);
            if !found {
                let entry = entries.iter().find(|e| e.name_len != 0 && e.name().ends_with(b"/") && e.key() == name);
                if let Some(entry) = entry {
                    let len = entry.name_len;
                    want[..len].copy_from_slice(entry.name());
                    name = &want[..len];
                }
            }
        }
        let Some(i) = entries.iter().position(|e| e.name_len != 0 && e.name() == name) else {
            return Some(-2); // ENOENT
        };
        if name.ends_with(b"/") && entries.iter().any(|e| {
            let n = e.name();
            e.name_len != 0 && n != name && n.starts_with(name)
        }) {
            return Some(-39); // ENOTEMPTY
        }
        let table: &mut [RamEntry; RAMFS_CAP] = unsafe { &mut *core::ptr::addr_of_mut!(RAMFS_ENTRIES) };
        table[i] = RamEntry::EMPTY;
        if table.iter().all(|e| e.name_len == 0) {
            RAMFS_USED.store(0, Ordering::Release); // empty table: the pool starts over
        }
        return Some(0);
    }
    None
}

/// ROOTFS.CPI cap shared with the EFI loader (x86_handoff.rs LIMIT, bsh-start).
pub(super) const ARCHIVE_MAX: usize = 4 * 1024 * 1024;

/// Blocking window-swap spawn entry from the parent's stub.
#[cfg(feature = "bsh-exec")]
pub(super) unsafe fn spawn(nr: u64, name: usize, rip: u64, len: usize) -> Option<i64> {
    // Never snapshot here for other syscalls: the child's own exit call
    // would overwrite the parent snapshot with child values. With `bsh-pipe`
    // the product shell spawns only through the capturing stub (its stdout
    // lands in the kernel buffer and the parent prints or redirects it); the
    // direct stub stays with the experimental shells.
    #[cfg(feature = "bsh-pipe")]
    if nr != u64::from(x86_wire::PROCESS_SPAWN_CAPTURE) {
        return None;
    }
    #[cfg(not(feature = "bsh-pipe"))]
    if nr != u64::from(x86_wire::PROCESS_SPAWN) {
        return None;
    }
    #[cfg(feature = "bsh-pipe")]
    let capture = true;
    #[cfg(not(feature = "bsh-pipe"))]
    let capture = false;
    #[cfg(feature = "bsh-pipe")]
    pipe_begin(capture);
    let _ = capture;
    // Snapshot the parent's user callee-saved registers (captured pristine
    // by syscall_entry): the reply epilogue bypasses every Rust epilogue that
    // would otherwise restore them, and the child's syscalls overwrite the
    // SAVED_* slots.
    unsafe {
        PARENT_RBX = core::ptr::read_volatile(core::ptr::addr_of!(SAVED_RBX));
        PARENT_RBP = core::ptr::read_volatile(core::ptr::addr_of!(SAVED_RBP));
        PARENT_R12 = core::ptr::read_volatile(core::ptr::addr_of!(SAVED_R12));
        PARENT_R13 = core::ptr::read_volatile(core::ptr::addr_of!(SAVED_R13));
        PARENT_R14 = core::ptr::read_volatile(core::ptr::addr_of!(SAVED_R14));
        PARENT_R15 = core::ptr::read_volatile(core::ptr::addr_of!(SAVED_R15));
    }
    // Only the stub matching the syscall number is accepted.
    #[cfg(feature = "bsh-pipe")]
    let stub = pipe_endpoints()?[0].0;
    #[cfg(not(feature = "bsh-pipe"))]
    let stub = env!("BERRY_BSH_SPAWN").parse::<usize>().ok()?;
    let _ = capture;
    if rip != stub as u64 + 7 {
        return Some(-13);
    }
    #[cfg(all(feature = "bsh-ipc", feature = "bsh-archive"))]
    if supervisor::init_index().is_some() {
        // These service windows aren't shell commands. A synchronous respawn
        // without processargs would strand the foreground shell in park().
        return Some(-13);
    }
    // argv blob (argv0\0arg\0…\0): same caps as the ARM64 processargs path.
    if len < 2 || len > SPAWN_MAX {
        return Some(-2);
    }
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    if !bsh_channel::readable(name, len, BASE, END, |i| pt.add(i).read_volatile()) {
        return Some(-14);
    }
    let mut want = [0u8; SPAWN_MAX];
    core::ptr::copy_nonoverlapping(name as *const u8, want.as_mut_ptr(), len);
    let Some(index) = resolve_spawn(&want[..len]) else {
        // Unknown program or malformed argv: reject without ever entering a
        // child window.
        return Some(-2);
    };
    // The parent window goes away during the run: keep the blob in kernel
    // memory, then hand exactly these bytes to the child's bootstrap receive.
    unsafe {
        core::ptr::copy_nonoverlapping(want.as_ptr(), core::ptr::addr_of_mut!(SPAWN_BLOB) as *mut u8, len);
    }
    SPAWN_LEN.store(len, Ordering::Relaxed);
    CURRENT.store(index, Ordering::Relaxed);
    // The child ran; run_child restored the parent's window, frame, and user
    // rsp. Every nested syscall re-entered the dispatch chain on the same
    // stack region, so returning through the (rewritten) Rust frames is not
    // sound; hand the code straight to the syscall epilogue instead.
    run_on_child_kstack()
}

/// Read-only archive view (`bsh-archive`): every regular entry of the disk's
/// ROOTFS.CPI as the boot walk saw it — name, slice pointer, length. Published
/// only after the closed-set manifest checks pass, so the shell can only ever
/// see an archive the kernel accepted.
#[cfg(feature = "bsh-archive")]
const ARCHIVE_CAP: usize = 16;
// The kernel lives in [1, 2) MiB of physical memory (the EFI loader reserves
// the user window right above it), so the table stays compact: archive entry
// names are ≤ 32 bytes (the manifest's own `etc/x86-exec.manifest` is the
// longest at 22).
#[cfg(feature = "bsh-archive")]
const ARCHIVE_NAME_MAX: usize = 32;
#[cfg(feature = "bsh-archive")]
struct ArchiveEntry {
    name: [u8; ARCHIVE_NAME_MAX],
    name_len: usize,
    data: *const u8,
    len: usize,
}
#[cfg(feature = "bsh-archive")]
impl ArchiveEntry {
    const EMPTY: ArchiveEntry = ArchiveEntry {
        name: [0; ARCHIVE_NAME_MAX],
        name_len: 0,
        data: core::ptr::null(),
        len: 0,
    };

    fn name(&self) -> &[u8] {
        &self.name[..self.name_len]
    }
}
#[cfg(feature = "bsh-archive")]
static mut ARCHIVE_ENTRIES: [ArchiveEntry; ARCHIVE_CAP] = [ArchiveEntry::EMPTY; ARCHIVE_CAP];
#[cfg(feature = "bsh-archive")]
static ARCHIVE_COUNT: AtomicUsize = AtomicUsize::new(0);

fn pinned(archive: &[u8]) -> Option<&[u8]> {
    let mut image = None;
    let mut version = false;
    #[cfg(feature = "bsh-archive")]
    let mut entries: [ArchiveEntry; ARCHIVE_CAP] = [ArchiveEntry::EMPTY; ARCHIVE_CAP];
    #[cfg(feature = "bsh-archive")]
    let mut entry_count = 0usize;
    #[cfg(feature = "bsh-exec")]
    let mut bins: [Option<(&str, &[u8])>; CHILD_CAP] = [None; CHILD_CAP];
    #[cfg(feature = "bsh-exec")]
    let mut manifest: Option<&[u8]> = None;
    #[cfg(feature = "bsh-exec")]
    let mut extra = false;
    for entry in berry_loader::cpio_walk(archive) {
        let item = entry.ok()?;
        if item.mode & berry_loader::CPIO_MODE_TYPE_MASK != berry_loader::CPIO_MODE_REG {
            return None;
        }
        #[cfg(feature = "bsh-archive")]
        {
            let slot = entries.get_mut(entry_count)?;
            entry_count += 1;
            if item.name.len() > ARCHIVE_NAME_MAX {
                return None;
            }
            slot.name[..item.name.len()].copy_from_slice(item.name.as_bytes());
            slot.name_len = item.name.len();
            slot.data = item.data.as_ptr();
            slot.len = item.data.len();
        }
        let known = if item.name == ".berryver" && !version {
            version = true;
            true
        } else if item.name == "bin/bsh" && image.is_none() && item.data == FILE {
            image = Some(item.data);
            true
        } else {
            false
        };
        if !known {
            #[cfg(not(feature = "bsh-exec"))]
            {
                return None;
            }
            // The shell's startup banner and profile are the two read-only
            // `etc/` entries beside the manifest (each ≤ 4 KiB; the archive
            // view serves them to bsh, which runs the profile once per boot).
            #[cfg(feature = "bsh-archive")]
            if (matches!(item.name, "etc/motd" | "etc/profile.bsh" | "etc/dev-loop-debug"
                | "etc/x86-crash-rollback-debug" | "etc/x86-desktop-hotplug-debug")
                || (cfg!(feature = "bsh-desktop-session") && item.name == "etc/x86-desktop-persistent"))
                && item.data.len() <= 4096
            {
                continue;
            }
            // Production TREE_QUERY is enabled by the same one-byte fixture
            // carried by the ARM64 product; it is metadata, not an executable
            // archive member.
            if item.name == "etc/tree-query" && item.data == b"1" {
                continue;
            }
            #[cfg(all(feature = "bsh-ipc", feature = "bsh-archive"))]
            if matches!(item.name, "etc/product-form" | "etc/product-contract" | "etc/desktop-layer-install") {
                if item.data.len() > 128 || entries[..entry_count - 1].iter().any(|e| e.name() == item.name.as_bytes()) {
                    return None;
                }
                continue;
            }
            #[cfg(feature = "bsh-exec")]
            if item.name == MANIFEST && manifest.is_none() && item.data.len() <= MANIFEST_MAX {
                manifest = Some(item.data);
            } else {
                // Closed set: every other regular file must be a `bin/<name>`
                // program (bounded by the window table); names outside `bin/`
                // never ride along.
                let name = item.name.strip_prefix("bin/")?;
                match bins.iter_mut().find(|slot| slot.is_none()) {
                    Some(slot) => *slot = Some((name, item.data)),
                    None => extra = true,
                }
            }
        }
    }
    #[cfg(feature = "bsh-exec")]
    {
        let manifest = manifest?;
        let (rows, count) = parse_manifest(manifest)?;
        if count != bins.iter().filter(|s| s.is_some()).count() || extra {
            return None;
        }
        for (index, row) in rows[..count].iter().enumerate() {
            let (_, data) = *bins
                .iter()
                .flatten()
                .find(|(name, _)| name.as_bytes() == row.name())?;
            if data.len() != row.len {
                return None;
            }
            let mut spec = ChildSpec::window(index);
            // Match the regular launcher's 96-page startup stack (UiMain).
            // Keep the original 6 MiB window and recheck the ELF below.
            if row.name() == b"berry-launcher" {
                spec.stack = spec.top - 96 * PAGE;
                spec.guard = spec.stack - PAGE;
            }
            let plan = Image::plan(data, spec.base as u64, spec.guard as u64).ok()?;
            if plan.entry() != row.entry as u64
                || ![row.exit, row.send, row.recv]
                    .iter()
                    .all(|&va| (spec.base..spec.base + row.len).contains(&va))
            {
                return None;
            }
            spec.name_len = row.name_len;
            spec.name[..row.name_len].copy_from_slice(row.name());
            spec.len = row.len;
            spec.entry = row.entry;
            spec.exit = row.exit;
            spec.send = row.send;
            spec.recv = row.recv;
            if cohort_program(row.name()) && !(spec.base..spec.base + row.len).contains(&row.ipc) {
                return None;
            }
            spec.ipc = row.ipc;
            unsafe { (*core::ptr::addr_of_mut!(CHILD_SPECS))[index] = spec };
            CHILD_FILES[index].store(data.as_ptr() as *mut u8, Ordering::Release);
            CHILD_LENS[index].store(data.len(), Ordering::Release);
        }
        CHILD_COUNT.store(count, Ordering::Release);
    }
    #[cfg(feature = "bsh-archive")]
    {
        // Every check above passed: publish the archive table for the shell.
        unsafe {
            core::ptr::copy_nonoverlapping(
                entries.as_ptr(),
                core::ptr::addr_of_mut!(ARCHIVE_ENTRIES) as *mut ArchiveEntry,
                entry_count,
            );
        }
        ARCHIVE_COUNT.store(entry_count, Ordering::Release);
    }
    image
}

/// The two archive-view stubs of the parent shell (baked from the bsh map) and
/// their ABI words: LIST is the 8-byte spawn shape, READ the 11-byte channel
/// shape. Both are verified byte-for-byte before the first user instruction.
#[cfg(feature = "bsh-archive")]
fn archive_endpoints() -> Option<[(usize, u32); 2]> {
    Some([
        (env!("BERRY_BSH_ARCHIVE_LIST").parse().ok()?, x86_wire::ARCHIVE_LIST),
        (env!("BERRY_BSH_ARCHIVE_READ").parse().ok()?, x86_wire::ARCHIVE_READ),
    ])
}

/// ARCHIVE_LIST / ARCHIVE_READ for the parent shell. LIST is listxarg-style:
/// the NUL-separated entry names in archive order, required byte count when
/// `cap` is short, every destination page validated (in ≤ 256-byte chunks,
/// all before any copy) otherwise. READ finds an entry by exact name, bounds
/// `offset`/`cap` (cap ≤ 256), and copies `min(cap, len - offset)` bytes into
/// validated writable pages; 0 means past the end.
#[cfg(feature = "bsh-archive")]
pub(super) unsafe fn archive(nr: u64, arg: usize, rip: u64, tail: [usize; 4]) -> Option<isize> {
    let [(list, _), (read, _)] = archive_endpoints()?;
    let count = ARCHIVE_COUNT.load(Ordering::Acquire);
    let entries: &[ArchiveEntry] =
        &unsafe { &*core::ptr::addr_of!(ARCHIVE_ENTRIES) }[..count.min(ARCHIVE_CAP)];
    let pt = core::ptr::addr_of!(bsh_pt).cast::<u64>();
    let leaf = |i: usize| unsafe { pt.add(i).read_volatile() };
    if rip == list as u64 + 7 && nr == u64::from(x86_wire::ARCHIVE_LIST) {
        let required: usize = entries.iter().map(|e| e.name_len + 1).sum();
        let cap = tail[0];
        if required == 0 || cap < required {
            return Some(required as isize);
        }
        let mut at = arg;
        let mut left = required;
        while left > 0 {
            let n = left.min(256);
            if !bsh_channel::writable(at, n, BASE, END, leaf) {
                return Some(-14);
            }
            at += n;
            left -= n;
        }
        let mut at = arg as *mut u8;
        for entry in entries {
            core::ptr::copy_nonoverlapping(entry.name.as_ptr(), at, entry.name_len);
            at = at.add(entry.name_len);
            at.write(0);
            at = at.add(1);
        }
        return Some(required as isize);
    }
    if rip == read as u64 + 10 && nr == u64::from(x86_wire::ARCHIVE_READ) {
        let [name_len, offset, dst, cap] = tail;
        if cap > 256 {
            return Some(-22);
        }
        if name_len == 0 || name_len > ARCHIVE_NAME_MAX
            || !bsh_channel::readable(arg, name_len, BASE, END, leaf)
        {
            return Some(-14);
        }
        let mut want = [0u8; ARCHIVE_NAME_MAX];
        core::ptr::copy_nonoverlapping(arg as *const u8, want.as_mut_ptr(), name_len);
        let Some(entry) = entries.iter().find(|e| e.name() == &want[..name_len]) else {
            return Some(-2); // ENOENT
        };
        if offset > entry.len {
            return Some(-22);
        }
        let n = cap.min(entry.len - offset);
        if n == 0 {
            return Some(0);
        }
        if !bsh_channel::writable(dst, n, BASE, END, leaf) {
            return Some(-14);
        }
        core::ptr::copy_nonoverlapping(entry.data.add(offset), dst as *mut u8, n);
        return Some(n as isize);
    }
    None
}

/// One `etc/x86-exec.manifest` row: `<name> <len> <entry> <exit> <send> <recv>`
/// (decimal length, hex addresses without prefix). Addresses are per-child
/// link results; the kernel only trusts them after the structural checks.
#[cfg(feature = "bsh-exec")]
struct ManifestRow {
    /// NUL-terminated argv0 right after the name bytes.
    id: [u8; CHILD_NAME_MAX + 1],
    name_len: usize,
    len: usize,
    entry: usize,
    exit: usize,
    send: usize,
    recv: usize,
    ipc: usize,
}

#[cfg(feature = "bsh-exec")]
impl ManifestRow {
    fn name(&self) -> &[u8] {
        &self.id[..self.name_len]
    }
}

#[cfg(feature = "bsh-exec")]
fn cohort_program(name: &[u8]) -> bool {
    matches!(name, b"svcmgr" | b"guifbd" | b"gui-inputd" | b"gui-wmd" | b"berry-launcher" | b"berryctl")
}

/// No allocator: the rows come back in a window-table-sized array with a count.
#[cfg(feature = "bsh-exec")]
fn parse_manifest(text: &[u8]) -> Option<([ManifestRow; CHILD_CAP], usize)> {
    const EMPTY: ManifestRow = ManifestRow {
        id: [0; CHILD_NAME_MAX + 1], name_len: 0, len: 0, entry: 0, exit: 0, send: 0, recv: 0, ipc: 0,
    };
    let mut rows = [EMPTY; CHILD_CAP];
    let mut count = 0;
    for line in core::str::from_utf8(text).ok()?.lines() {
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split(' ');
        let name = fields.next()?;
        let name_len = name.len();
        if count == CHILD_CAP
            || name_len == 0
            || name_len > CHILD_NAME_MAX
            || name == "bsh"
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            return None;
        }
        let tokens = [fields.next(), fields.next(), fields.next(), fields.next(), fields.next(), fields.next()];
        let ipc = cohort_program(name.as_bytes());
        if fields.next().is_some() || tokens[5].is_some() != ipc
            || rows[..count].iter().any(|row| row.name() == name.as_bytes()) {
            return None;
        }
        let hex = |t: Option<&str>| usize::from_str_radix(t?, 16).ok();
        let (len, entry, exit, send, recv) =
            (tokens[0]?.parse().ok()?, hex(tokens[1])?, hex(tokens[2])?, hex(tokens[3])?, hex(tokens[4])?);
        let row = &mut rows[count];
        row.name_len = name_len;
        row.id[..name_len].copy_from_slice(name.as_bytes());
        row.len = len;
        row.entry = entry;
        row.exit = exit;
        row.send = send;
        row.recv = recv;
        row.ipc = if ipc { hex(tokens[5])? } else { 0 };
        count += 1;
    }
    (count != 0).then_some((rows, count))
}

fn stack(page: &mut [u8; PAGE], entry: usize) -> usize {
    let name = b"bsh\0--no-selftest\0";
    let arg = TOP - name.len();
    let frame = [2, arg, arg + 4, 0, 0, 6, PAGE, 9, entry, 0, 0];
    let sp = (arg - frame.len() * 8) & !15;
    page.fill(0);
    page[PAGE - name.len()..].copy_from_slice(name);
    for (slot, value) in page[sp - (TOP - PAGE)..].chunks_exact_mut(8).zip(frame) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
    sp
}

fn flags(image: &Image<'_>, va: usize) -> u64 {
    if (STACK..TOP).contains(&va) || va == TLS {
        return NX | 7;
    }
    match image.page(va as u64).map(|p| p.permission()) {
        Some(Permission::Read) => NX | 5,
        Some(Permission::ReadExecute) => 5,
        Some(Permission::ReadWrite) => NX | 7,
        None => 0,
    }
}

// SAFETY: called serially, IRQs masked, with a cleared and exclusively reserved
// window. Identity mappings are supervisor-only before staging and after exit.
unsafe fn execute(file: &[u8]) -> Option<()> {
    let entry = env!("BERRY_BSH_ENTRY").parse::<usize>().ok()?;
    let exit = env!("BERRY_BSH_EXIT").parse::<usize>().ok()?;
    let argv = env!("BERRY_BSH_ARGV").parse::<usize>().ok()?;
    let tp_slot = env!("BERRY_BSH_TP").parse::<usize>().ok()?;
    let image = Image::plan(file, BASE as u64, GUARD as u64).ok()?;
    let tls = x86_tls::plan(file).ok()?;
    if image.entry() != entry as u64 || flags(&image, exit & !4095) != 5 || exit & 4095 > PAGE - 9 {
        return None;
    }
    for va in [argv, tp_slot] {
        if va & 7 != 0 || va >= GUARD || flags(&image, va & !4095) != (NX | 7) {
            return None;
        }
    }
    if core::arch::x86_64::__cpuid(0x8000_0000).eax < 0x8000_0001
        || core::arch::x86_64::__cpuid(0x8000_0001).edx & (1 << 20) == 0
    {
        return None;
    }
    let l4 = core::ptr::addr_of_mut!(pml4).cast::<u64>();
    let l3 = core::ptr::addr_of_mut!(pdpt).cast::<u64>();
    let l2 = core::ptr::addr_of_mut!(pd).cast::<u64>();
    let table = core::ptr::addr_of_mut!(bsh_pt).cast::<u64>();
    for (i, va) in (BASE..END).step_by(PAGE).enumerate() {
        if let Some(recipe) = image.page(va as u64) {
            recipe.fill(&mut *(va as *mut [u8; PAGE]));
        }
        let bits = flags(&image, va);
        table
            .add(i)
            .write_volatile(if bits == 0 { 0 } else { va as u64 | bits });
    }
    if core::slice::from_raw_parts(exit as *const u8, 9)
        != [0xb8, 0x33, 0, 0x52, 0x21, 0x0f, 5, 0x0f, 0x0b]
    {
        return None;
    }
    #[cfg(feature = "bsh-exec")]
    {
        let stub = env!("BERRY_BSH_FB").parse::<usize>().ok()?;
        if flags(&image, stub & !4095) != 5 || flags(&image, stub.checked_add(7)? & !4095) != 5
            || core::slice::from_raw_parts(stub as *const u8, 8)
                != [0xb8, 0x64, 0, 0x52, 0x21, 0x0f, 5, 0xc3]
        {
            return None;
        }
    }
    #[cfg(feature = "bsh-stdio")]
    for (addr, word) in endpoints()? {
        let last = addr.checked_add(10)?;
        if flags(&image, addr & !4095) != 5 || flags(&image, last & !4095) != 5 {
            return None;
        }
        let code = core::slice::from_raw_parts(addr as *const u8, 11);
        if code[..4] != [0x49, 0x89, 0xca, 0xb8]
            || code[4..8] != word.to_le_bytes()
            || code[8..] != [0x0f, 5, 0xc3]
        {
            return None;
        }
    }
    #[cfg(feature = "bsh-blk")]
    for (addr, word) in blk_endpoints()? {
        let last = addr.checked_add(10)?;
        if flags(&image, addr & !4095) != 5 || flags(&image, last & !4095) != 5 {
            return None;
        }
        let code = core::slice::from_raw_parts(addr as *const u8, 11);
        if code[..4] != [0x49, 0x89, 0xca, 0xb8]
            || code[4..8] != word.to_le_bytes()
            || code[8..] != [0x0f, 5, 0xc3]
        {
            return None;
        }
    }
    #[cfg(feature = "bsh-env")]
    {
        let (stub, _) = env_endpoint()?;
        if flags(&image, stub & !4095) != 5 || flags(&image, (stub + 7) & !4095) != 5
            || core::slice::from_raw_parts(stub as *const u8, 8)
                != [0xb8u8, 0x5f, 0, 0x52, 0x21, 0x0f, 5, 0xc3]
        {
            return None;
        }
    }
    #[cfg(feature = "bsh-ramfs")]
    {
        let [(list, _), (read, read_word), (write, write_word), (remove, _)] = ramfs_endpoints()?;
        for (addr, code) in [
            (list, [0xb8u8, 0x5b, 0, 0x52, 0x21, 0x0f, 5, 0xc3]),
            (remove, [0xb8u8, 0x5e, 0, 0x52, 0x21, 0x0f, 5, 0xc3]),
        ] {
            if flags(&image, addr & !4095) != 5 || flags(&image, (addr + 7) & !4095) != 5
                || core::slice::from_raw_parts(addr as *const u8, 8) != code
            {
                return None;
            }
        }
        for (addr, word) in [(read, read_word), (write, write_word)] {
            let last = addr.checked_add(10)?;
            if flags(&image, addr & !4095) != 5 || flags(&image, last & !4095) != 5 {
                return None;
            }
            let code = core::slice::from_raw_parts(addr as *const u8, 11);
            if code[..4] != [0x49, 0x89, 0xca, 0xb8]
                || code[4..8] != word.to_le_bytes()
                || code[8..] != [0x0f, 5, 0xc3]
            {
                return None;
            }
        }
    }
    #[cfg(feature = "bsh-pipe")]
    {
        let [(spawn_capture, _), (read, word), (load, _)] = pipe_endpoints()?;
        for (addr, code) in [
            (spawn_capture, [0xb8u8, 0x58, 0, 0x52, 0x21, 0x0f, 5, 0xc3]),
            (load, [0xb8u8, 0x5a, 0, 0x52, 0x21, 0x0f, 5, 0xc3]),
        ] {
            if flags(&image, addr & !4095) != 5 || flags(&image, (addr + 7) & !4095) != 5
                || core::slice::from_raw_parts(addr as *const u8, 8) != code
            {
                return None;
            }
        }
        let last = read.checked_add(10)?;
        if flags(&image, read & !4095) != 5 || flags(&image, last & !4095) != 5 {
            return None;
        }
        let code = core::slice::from_raw_parts(read as *const u8, 11);
        if code[..4] != [0x49, 0x89, 0xca, 0xb8]
            || code[4..8] != word.to_le_bytes()
            || code[8..] != [0x0f, 5, 0xc3]
        {
            return None;
        }
    }
    #[cfg(feature = "bsh-archive")]
    {
        let [(list, _), (read, word)] = archive_endpoints()?;
        let code = core::slice::from_raw_parts(list as *const u8, 8);
        if flags(&image, list & !4095) != 5 || flags(&image, (list + 7) & !4095) != 5
            || code != [0xb8, 0x56, 0, 0x52, 0x21, 0x0f, 5, 0xc3]
        {
            return None;
        }
        let last = read.checked_add(10)?;
        if flags(&image, read & !4095) != 5 || flags(&image, last & !4095) != 5 {
            return None;
        }
        let code = core::slice::from_raw_parts(read as *const u8, 11);
        if code[..4] != [0x49, 0x89, 0xca, 0xb8]
            || code[4..8] != word.to_le_bytes()
            || code[8..] != [0x0f, 5, 0xc3]
        {
            return None;
        }
    }
    #[cfg(feature = "bsh-clock")]
    for (addr, word) in clock_endpoints()? {
        let last = addr.checked_add(10)?;
        if flags(&image, addr & !4095) != 5 || flags(&image, last & !4095) != 5 {
            return None;
        }
        let code = core::slice::from_raw_parts(addr as *const u8, 11);
        if code[..4] != [0x49, 0x89, 0xca, 0xb8]
            || code[4..8] != word.to_le_bytes()
            || code[8..] != [0x0f, 5, 0xc3]
        {
            return None;
        }
    }
    let tp = x86_tls::init(&tls, &mut *(TLS as *mut [u8; PAGE]), TLS as u64).ok()?;
    let sp = stack(&mut *((TOP - PAGE) as *mut [u8; PAGE]), entry);
    if (argv as *const usize).read_volatile() != 0 || (tp_slot as *const usize).read_volatile() != 0
    {
        return None;
    }
    sysret_init(false);
    wrmsr(MSR_EFER, rdmsr(MSR_EFER) | NXE);
    let mut cr0: u64;
    let mut cr4: u64;
    asm!("mov {}, cr0",out(reg) cr0,options(nostack));
    asm!("mov {}, cr4",out(reg) cr4,options(nostack));
    #[cfg(feature = "bsh-stdio")]
    // Never turn off supervisor access prevention to service a user buffer.
    // This fixed boot profile needs a separate copy window if SMAP is active.
    if cr4 & (1 << 21) != 0 {
        return None;
    }
    // x86_64 musl uses SSE2; only one user context at a time.
    asm!("mov cr0, {}", in(reg) (cr0 | (1<<16) | 2) & !12u64, options(nostack));
    asm!("mov cr4, {}", in(reg) cr4 | 0x600, options(nostack));
    for n in 0..3 {
        l2.add(1 + n).write_volatile(table.add(n * 512) as u64 | 7);
    }
    l4.write_volatile(l3 as u64 | 7);
    l3.write_volatile(l2 as u64 | 7);
    asm!("mov cr3, {}",in(reg) l4,options(nostack));
    // Revoke the complete domain on every return, including readback failure.
    let saved = rdmsr(FS);
    let attempt = (|| -> Option<u64> {
        const AD: u64 = (1 << 5) | (1 << 6);
        let cr3: u64;
        asm!("mov {}, cr3",out(reg) cr3,options(nostack));
        asm!("mov {}, cr0",out(reg) cr0,options(nostack));
        if cr3 != l4 as u64
            || cr0 & (1 << 16) == 0
            || rdmsr(MSR_EFER) & NXE == 0
            || l4.read_volatile() & !AD != (l3 as u64 | 7)
            || l3.read_volatile() & !AD != (l2 as u64 | 7)
            || (1..512).any(|i| (l4.add(i).read_volatile() | l3.add(i).read_volatile()) & 4 != 0)
            || (0..512).any(|i| {
                if (1..=3).contains(&i) {
                    l2.add(i).read_volatile() & !AD != (table.add((i - 1) * 512) as u64 | 7)
                } else {
                    l2.add(i).read_volatile() & 4 != 0
                }
            })
        {
            return None;
        }
        for (i, va) in (BASE..END).step_by(PAGE).enumerate() {
            let bits = flags(&image, va);
            let expected = if bits == 0 { 0 } else { va as u64 | bits };
            if table.add(i).read_volatile() != expected {
                return None;
            }
        }
        #[cfg(all(feature = "bsh-ipc", feature = "bsh-archive"))]
        supervisor::boot();
        #[cfg(feature = "bsh-stdio")]
        let session = bsh_channel::Session::new();
        #[cfg(feature = "bsh-stdio")]
        if !CHANNEL.load(Ordering::Acquire).is_null() {
            return None;
        }
        #[cfg(feature = "bsh-input")]
        if !bsh_uart::start() || !session.grant_input() {
            let _ = bsh_uart::stop();
            return None;
        }
        #[cfg(all(feature = "bsh-output", not(feature = "bsh-input")))]
        if !session.grant() {
            return None;
        }
        wrmsr(FS, tp);
        let installed = rdmsr(FS) == tp;
        #[cfg(feature = "bsh-stdio")]
        CHANNEL.store(core::ptr::from_ref(&session).cast_mut(), Ordering::Release);
        EXIT_RIP.store(exit + 7, Ordering::Relaxed);
        serial_puts(b"X86 bsh pages ready\n");
        let result = if installed {
            enter_user(entry, sp, 2, cfg!(feature = "bsh-output") as usize)
        } else {
            u64::MAX
        };
        EXIT_RIP.store(0, Ordering::Relaxed);
        #[cfg(feature = "bsh-stdio")]
        CHANNEL.store(core::ptr::null_mut(), Ordering::Release);
        #[cfg(feature = "bsh-input")]
        let woke_and_masked = bsh_uart::stop();
        #[cfg(feature = "bsh-stdio")]
        if !session.finish(cfg!(feature = "bsh-output")) {
            return None;
        }
        #[cfg(feature = "bsh-input")]
        if !woke_and_masked {
            return None;
        }
        Some(result)
    })();
    wrmsr(FS, saved);
    #[cfg(feature = "bsh-exec")]
    revoke_fb(l4);
    l4.write_volatile(l3 as u64 | 3);
    l3.write_volatile(l2 as u64 | 3);
    for n in 1..=3 {
        l2.add(n).write_volatile(((n as u64) << 21) | 0x83);
    }
    asm!("mov cr3, {}",in(reg) l4,options(nostack));
    if rdmsr(FS) != saved
        || l4.read_volatile() & 4 != 0
        || l3.read_volatile() & 4 != 0
        || (1..=3).any(|n| l2.add(n).read_volatile() & 4 != 0)
        || (tp_slot as *const u64).read_volatile() != tp
    {
        return None;
    }
    let result = attempt?;
    let vec = (argv as *const usize).read_volatile();
    if cfg!(feature = "bsh-output") {
        // berry_libc_boot placed argv in its private writable static storage.
        if vec & 7 != 0
            || vec < BASE
            || vec.checked_add(24)? > GUARD
            || flags(&image, vec & !4095) != (NX | 7)
            || flags(&image, (vec + 23) & !4095) != (NX | 7)
        {
            return None;
        }
        let strings = core::slice::from_raw_parts(vec as *const usize, 3);
        if strings[2] != 0 {
            return None;
        }
        for (ptr, text) in [
            (strings[0], &b"bsh\0"[..]),
            (strings[1], &b"--no-selftest\0"[..]),
        ] {
            let end = ptr.checked_add(text.len())?;
            if ptr < BASE
                || end > GUARD
                || flags(&image, ptr & !4095) != (NX | 7)
                || flags(&image, (end - 1) & !4095) != (NX | 7)
                || core::slice::from_raw_parts(ptr as *const u8, text.len()) != text
            {
                return None;
            }
        }
    } else if vec != sp + 8 {
        return None;
    }
    serial_puts(b"X86 bsh CRT argv + TLS ok, user mappings revoked\nX86 bsh exit=");
    put_dec(result as u32);
    serial_puts(b"\n");
    #[cfg(feature = "bsh-session")]
    return Some(());
    #[cfg(not(feature = "bsh-session"))]
    (result == if cfg!(feature = "bsh-input") { 7 } else { 1 }).then_some(())
}

pub(super) unsafe fn run(base: usize, pa: usize, len: usize) {
    // The kernel image must not intersect the user windows: the parent shell
    // window [BASE, END) and, with `bsh-exec`, the manifest windows 8+8i MiB.
    // It links at 64 MiB (link-x86.ld), i.e. entirely above them.
    extern "C" {
        static _start: u8;
    }
    let (kernel_lo, kernel_hi) = (
        core::ptr::addr_of!(_start) as usize,
        core::ptr::addr_of!(__kernel_end) as usize,
    );
    #[cfg(feature = "bsh-exec")]
    let windows_top = (8 + 8 * CHILD_CAP) << 20;
    #[cfg(not(feature = "bsh-exec"))]
    let windows_top = END;
    if base != BASE
        || !(kernel_hi <= BASE || kernel_lo >= windows_top)
        || pa < windows_top
        || pa % PAGE != 0
        || len == 0
        || len > ARCHIVE_MAX
        // The loader reserves the full archive plus the EOF probe page; the
        // 4 MiB cap carries the multi-child manifest (bsh + up to five ELFs).
        || pa.checked_add(ARCHIVE_MAX + PAGE).is_none_or(|end| end > 1 << 30)
    {
        serial_puts(b"X86 bsh geometry failed\n");
        return;
    }
    let Some(file) = pinned(core::slice::from_raw_parts(pa as *const u8, len)) else {
        serial_puts(b"X86 bsh archive rejected\n");
        return;
    };
    serial_puts(b"X86 bsh ELF pinned\n");
    // Boot-only, before any shell/child mapping: use the validated, reserved
    // window as scratch, then revoke and scrub it before launching the shell.
    #[cfg(feature = "bsh-trace")]
    let debug_gate = x86_trace::install();
    #[cfg(all(feature = "bsh-trace", feature = "x86-rsp"))]
    debug_target::boot(debug_gate, BASE);
    #[cfg(all(feature = "bsh-trace", not(feature = "x86-rsp")))]
    x86_trace::boot_receipt(debug_gate, BASE);
    #[cfg(feature = "bsh-session")]
    loop {
        // EFI reserved the entire range; the supervisor alone can address it
        // on entry and after a successful execute. Include all 32 stack pages.
        if active() || !CHANNEL.load(Ordering::Acquire).is_null() {
            serial_puts(b"X86 bsh stale execution context\n");
            return;
        }
        core::ptr::write_bytes(BASE as *mut u8, 0, SIZE);
        if execute(file).is_none() {
            serial_puts(b"X86 bsh execution failed\n");
            return;
        }
        if EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) {
            efi_window::put(12);
        }
        serial_puts(b"X86 bsh session closed\n");
    }
    #[cfg(not(feature = "bsh-session"))]
    if execute(file).is_some() {
        #[cfg(feature = "bsh-input")]
        serial_puts(b"X86 bsh interactive ok\n");
        #[cfg(not(feature = "bsh-input"))]
        serial_puts(b"X86 bsh missing stdin ok\n");
    } else {
        serial_puts(b"X86 bsh execution failed\n");
    }
}
