//! Non-shipping, single-exec EFI gate. No console or bootstrap capability.
use super::*;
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

fn pinned(archive: &[u8]) -> Option<&[u8]> {
    let mut image = None;
    let mut version = false;
    for entry in berry_loader::cpio_walk(archive) {
        let item = entry.ok()?;
        if item.mode & berry_loader::CPIO_MODE_TYPE_MASK != berry_loader::CPIO_MODE_REG {
            return None;
        }
        match item.name {
            ".berryver" if !version => version = true,
            "bin/bsh" if image.is_none() && item.data == FILE => image = Some(item.data),
            _ => return None,
        }
    }
    image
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

// SAFETY: called once, IRQs masked, with a cleared and exclusively reserved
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
    // x86_64 musl code uses SSE2. Only this single task executes before halt.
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
        wrmsr(FS, tp);
        let installed = rdmsr(FS) == tp;
        EXIT_RIP.store(exit + 7, Ordering::Relaxed);
        serial_puts(b"X86 bsh pages ready\n");
        let result = if installed {
            enter_user(entry, sp, 2)
        } else {
            u64::MAX
        };
        EXIT_RIP.store(0, Ordering::Relaxed);
        Some(result)
    })();
    wrmsr(FS, saved);
    l4.write_volatile(l3 as u64 | 3);
    l3.write_volatile(l2 as u64 | 3);
    for n in 1..=3 {
        l2.add(n).write_volatile(((n as u64) << 21) | 0x83);
    }
    asm!("mov cr3, {}",in(reg) l4,options(nostack));
    let result = attempt?;
    if rdmsr(FS) != saved
        || l4.read_volatile() & 4 != 0
        || l3.read_volatile() & 4 != 0
        || (1..=3).any(|n| l2.add(n).read_volatile() & 4 != 0)
        || (tp_slot as *const u64).read_volatile() != tp
        || (argv as *const usize).read_volatile() != sp + 8
    {
        return None;
    }
    serial_puts(b"X86 bsh CRT argv + TLS ok, user mappings revoked\nX86 bsh exit=");
    put_dec(result as u32);
    serial_puts(b"\n");
    (result == 1).then_some(())
}

pub(super) unsafe fn run(base: usize, pa: usize, len: usize) {
    if base != BASE
        || core::ptr::addr_of!(__kernel_end) as usize > BASE
        || pa < END
        || pa % PAGE != 0
        || len == 0
        || len > 1024 * 1024
        || pa.checked_add(len).is_none_or(|end| end > 0x10000000)
    {
        serial_puts(b"X86 bsh geometry failed\n");
        return;
    }
    let Some(file) = pinned(core::slice::from_raw_parts(pa as *const u8, len)) else {
        serial_puts(b"X86 bsh archive rejected\n");
        return;
    };
    serial_puts(b"X86 bsh ELF pinned\n");
    if execute(file).is_some() {
        serial_puts(b"X86 bsh missing stdin ok\n");
    } else {
        serial_puts(b"X86 bsh execution failed\n");
    }
}
