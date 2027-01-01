//! Synchronous foreground execution for the single-CPU, IF=0 EFI mini shell.
//! Only two audited, pinned programs can run. The shell pages are absent while
//! a child runs. No scheduler, fork, kernel pointers from userspace or nesting.
use super::{USER_CODE_VA, USER_STACK_TOP};
use core::arch::asm;
use core::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering::Relaxed};

const PAGE: usize = 4096;
const CHILD_CODE: usize = USER_CODE_VA + PAGE;
const CHILD_STACK: usize = USER_STACK_TOP - 2 * PAGE;
const NX: u64 = 1 << 63;
static CHILD: AtomicBool = AtomicBool::new(false);
static ARG: [AtomicU8; 128] = [const { AtomicU8::new(0) }; 128];
static LEN: AtomicUsize = AtomicUsize::new(0);
// r15..r12, rbp, rbx, user RIP, RFLAGS and user RSP.
static PARENT: [AtomicU64; 9] = [const { AtomicU64::new(0) }; 9];

pub fn child() -> bool {
    CHILD.load(Relaxed)
}

pub fn append(c: u64) -> u64 {
    if child() {
        return 1;
    }
    if c == 0 {
        LEN.store(0, Relaxed);
        return 0;
    }
    let n = LEN.load(Relaxed);
    if n >= ARG.len() || !(32..=126).contains(&c) {
        return 1;
    }
    ARG[n].store(c as u8, Relaxed);
    LEN.store(n + 1, Relaxed);
    0
}

use super::efi_user_pt;

// [6 callee-saved, nr, arg, rip, flags, alignment, user_rsp]
const FRAME_USER_SP: usize = 11;

// The EFI loader reserves the entire 2 MiB user window. Temporarily expose
// child backing pages at their identity addresses, supervisor RW/NX only.
unsafe fn map(slot: usize, bits: u64) {
    core::ptr::addr_of_mut!(efi_user_pt)
        .cast::<u64>()
        .add(slot)
        .write_volatile(bits);
    asm!("invlpg [{}]",in(reg) USER_CODE_VA+slot*PAGE,options(nostack,preserves_flags));
}

fn executable(id: u64) -> Option<(&'static str, usize, &'static [u8])> {
    let (name, pinned) = match id {
        1 => (
            "bin/echo",
            include_bytes!(env!("BERRY_X86_ECHO_ELF")).as_slice(),
        ),
        2 => (
            "bin/upper",
            include_bytes!(env!("BERRY_X86_UPPER_ELF")).as_slice(),
        ),
        _ => return None,
    };
    let mut found = None;
    for item in berry_loader::cpio_walk(super::mini_fs::archive()?) {
        let item = item.ok()?;
        if item.name != name {
            continue;
        }
        if found.is_some()
            || item.mode & berry_loader::CPIO_MODE_TYPE_MASK != berry_loader::CPIO_MODE_REG
            || item.mode & 0o111 == 0
            || item.data != pinned
        {
            return None;
        }
        found = Some(item.data);
    }
    let elf = found?;
    let plan = berry_loader::elf_head_x86_user_strict(elf, elf.len() as u64).ok()?;
    let [seg] = plan.segments() else { return None };
    let entry = usize::try_from(plan.entry).ok()?;
    let size = usize::try_from(seg.filesz).ok()?;
    let off = usize::try_from(seg.file_off).ok()?;
    if plan.tls.is_some()
        || plan.entry != seg.vaddr
        || seg.flags != 5
        || size == 0
        || seg.filesz != seg.memsz
        || entry <= USER_CODE_VA
        || entry.checked_add(size)? > USER_CODE_VA + PAGE
    {
        return None;
    }
    Some((name, entry, elf.get(off..off.checked_add(size)?)?))
}

// Frame is on the kernel syscall stack. Saved words 6 and 7 contain nr,arg;
// the assembly discards both. Do not accept a frame address from user mode.
const SAVED: [usize; 8] = [0, 1, 2, 3, 4, 5, 8, 9];
pub unsafe fn run(id: u64, frame: *mut u64) -> u64 {
    if child() {
        return 126;
    }
    let n = LEN.swap(0, Relaxed);
    let Some((name, entry, body)) = executable(id) else {
        return 127;
    };
    let rsp = frame.add(FRAME_USER_SP).read();
    let rip = frame.add(8).read() as usize;
    if !(USER_CODE_VA..USER_CODE_VA + PAGE).contains(&rip)
        || !(USER_STACK_TOP - PAGE..USER_STACK_TOP).contains(&(rsp as usize))
    {
        return 126;
    }
    for (i, slot) in SAVED.iter().enumerate() {
        PARENT[i].store(frame.add(*slot).read(), Relaxed);
    }
    PARENT[8].store(rsp, Relaxed);
    map(1, CHILD_CODE as u64 | NX | 3);
    map(510, CHILD_STACK as u64 | NX | 3);
    core::ptr::write_bytes(CHILD_CODE as *mut u8, 0, PAGE);
    core::ptr::copy_nonoverlapping(
        body.as_ptr(),
        (CHILD_CODE + entry - USER_CODE_VA) as *mut u8,
        body.len(),
    );
    let stack = core::slice::from_raw_parts_mut(CHILD_STACK as *mut u8, PAGE);
    stack.fill(0);
    let base = USER_STACK_TOP - PAGE;
    let start = PAGE - 256;
    let program = start + 64;
    let text = start + 96;
    stack[program] = b'/';
    stack[program + 1..program + 1 + name.len()].copy_from_slice(name.as_bytes());
    for i in 0..n {
        stack[text + i] = ARG[i].load(Relaxed);
    }
    for (slot, word) in
        stack[start..]
            .chunks_exact_mut(8)
            .zip([2usize, base + program, base + text, 0, 0, 0, 0])
    {
        slot.copy_from_slice(&word.to_le_bytes());
    }
    map(1, 0);
    map(510, 0);
    map(0, CHILD_CODE as u64 | 5);
    map(511, CHILD_STACK as u64 | NX | 7);
    CHILD.store(true, Relaxed);
    for i in 0..6 {
        frame.add(i).write(0);
    }
    frame.add(8).write(entry as u64);
    frame.add(9).write(2);
    frame.add(FRAME_USER_SP).write((base + start) as u64);
    0
}

pub unsafe fn finish(status: u64, frame: *mut u64) -> u64 {
    map(0, USER_CODE_VA as u64 | 5);
    map(511, (USER_STACK_TOP - PAGE) as u64 | NX | 7);
    for (i, slot) in SAVED.iter().enumerate() {
        frame.add(*slot).write(PARENT[i].load(Relaxed));
    }
    frame.add(FRAME_USER_SP).write(PARENT[8].load(Relaxed));
    CHILD.store(false, Relaxed);
    status & 255
}
