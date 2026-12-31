//! One IRQ-off user, one selected input device. No serial fallback on GOP.
//! The serial receive interrupt drains the 16550 FIFO into a kernel ring so a
//! whole command line (typed by a host harness in one write) survives while the
//! shell is still processing the previous byte; ONLY authorized recv consumes
//! a byte from the ring.
use super::*; #[cfg(not(feature = "bsh-desktop-session"))] macro_rules! session_mask { ($m:expr) => { $m } } #[cfg(feature = "bsh-desktop-session")] macro_rules! session_mask { ($m:expr) => { if efi_keyboard::usb_active() { 0xfc } else { $m } } }
use core::sync::atomic::AtomicU8;

static WAKES: AtomicUsize = AtomicUsize::new(0);

// Software receive ring (x86 serial input): the handler appends at HEAD (a
// wrapping byte index), the authorized receive consumes at TAIL; COUNT is the
// number of valid bytes (≤ RING_LEN; a full ring drops the byte, as the 16550
// did before). Ring bytes are only ever touched with interrupts masked.
const RING_LEN: usize = 256;
static mut RX_RING: [u8; RING_LEN] = [0; RING_LEN];
static RX_HEAD: AtomicU8 = AtomicU8::new(0);
static RX_TAIL: AtomicU8 = AtomicU8::new(0);
static RX_COUNT: AtomicUsize = AtomicUsize::new(0);

// No call into Rust, no red-zone or SIMD use. Preserve both scratch registers.
// Disarming the UART before EOI lets the next wait arm a fresh edge.
global_asm!(
    ".pushsection .text,\"ax\"",
    ".globl bsh_key_irq",
    "bsh_key_irq:",
    "pushq %rax",
    "lock incq {counter}(%rip)",
    "movb $0x20, %al",
    "outb %al, $0x20",
    "popq %rax",
    "iretq",
    ".globl bsh_rx_irq",
    "bsh_rx_irq:",
    "pushq %rax",
    "pushq %rcx",
    "pushq %rdx",
    "pushq %rsi",
    "movw $0x3f9, %dx",
    "xorb %al, %al",
    "outb %al, %dx",
    "leaq {ring}(%rip), %rsi",
    "1:",
    "movw $0x3fd, %dx",
    "inb %dx, %al",
    "testb $1, %al",
    "jz 2f",
    "cmpq $256, {count}(%rip)",
    "je 3f",
    "movzbl {head}(%rip), %ecx",
    "movw $0x3f8, %dx",
    "inb %dx, %al",
    "movb %al, (%rsi,%rcx)",
    "incb %cl",
    "movb %cl, {head}(%rip)",
    "lock incq {count}(%rip)",
    "jmp 1b",
    "3:",
    "movw $0x3f8, %dx",
    "inb %dx, %al",
    "jmp 1b",
    "2:",
    "movw $0x3f9, %dx",
    "movb $1, %al",
    "outb %al, %dx",
    "lock incq {counter}(%rip)",
    "movb $0x20, %al",
    "outb %al, $0x20",
    "popq %rsi",
    "popq %rdx",
    "popq %rcx",
    "popq %rax",
    "iretq",
    ".popsection",
    counter = sym WAKES,
    ring = sym RX_RING,
    head = sym RX_HEAD,
    count = sym RX_COUNT,
    options(att_syntax)
);
extern "C" {
    pub(super) static bsh_key_irq: u8;
    pub(super) static bsh_rx_irq: u8;
}

/// Called with IF clear after the EFI IDT is installed. No periodic PIT.
pub(super) unsafe fn start() -> bool {
    WAKES.store(0, Ordering::Relaxed);
    BYTE.store(256, Ordering::Relaxed);
    RX_HEAD.store(0, Ordering::Relaxed);
    RX_TAIL.store(0, Ordering::Relaxed);
    RX_COUNT.store(0, Ordering::Relaxed);
    if EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) {
        pic_init();
        outb(PIC1_DATA, 0xff);
        if !efi_keyboard::start_irq() {
            return false;
        }
        outb(PIC1_DATA, session_mask!(0xfd));
        return inb(PIC1_DATA) == session_mask!(0xfd) && inb(PIC2_DATA) == 0xff;
    }
    if inb(COM1 + 5) == 0xff || inb(COM1 + 3) & 0x80 != 0 {
        return false;
    }
    pic_init();
    #[cfg(feature = "bsh-clock")]
    // Clock-enabled products: let IRQ0 (PIT 100 Hz, programmed below) through
    // beside COM1 so the HLT waits of the shell accumulate MONOTONIC ticks.
    // Experimental kernels keep the historical 0xef mask byte for byte.
    {
        pit_init();
        outb(PIC1_DATA, 0xee);
        outb(COM1 + 1, 0);
        outb(COM1 + 2, 0x07); // FIFO, clear both queues, 1-byte trigger
        outb(COM1 + 4, 0x0b);
        return inb(PIC1_DATA) == 0xee && inb(PIC2_DATA) == 0xff;
    }
    #[cfg(not(feature = "bsh-clock"))]
    {
        outb(PIC1_DATA, 0xef);
        outb(COM1 + 1, 0);
        outb(COM1 + 2, 0x07); // FIFO, clear both queues, 1-byte trigger
        outb(COM1 + 4, 0x0b);
        inb(PIC1_DATA) == 0xef && inb(PIC2_DATA) == 0xff
    }
}

pub(super) unsafe fn stop() -> bool {
    if EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) {
        let usb = efi_keyboard::usb_active();
        outb(PIC1_DATA, 0xff);
        return efi_keyboard::disable()
            && inb(PIC1_DATA) == 0xff
            && (WAKES.load(Ordering::Relaxed) != 0 || usb);
    }
    outb(COM1 + 1, 0);
    outb(PIC1_DATA, 0xff);
    inb(COM1 + 1) == 0 && inb(PIC1_DATA) == 0xff && WAKES.load(Ordering::Relaxed) != 0
}

// Keep the translated byte until a validated receive consumes it. Breaks,
// modifiers and prefixes must never masquerade as READABLE data.
static BYTE: AtomicUsize = AtomicUsize::new(256);

pub(super) fn read() -> Option<u8> {
    if EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) {
        return u8::try_from(BYTE.swap(256, Ordering::Relaxed))
            .ok()
            .or_else(efi_keyboard::poll);
    }
    // Ring first (bytes the handler already took off the 16550), then a byte
    // that reached the FIFO without an interrupt taken yet.
    if RX_COUNT.load(Ordering::Relaxed) != 0 {
        let tail = RX_TAIL.load(Ordering::Relaxed);
        let byte = unsafe { core::ptr::addr_of!(RX_RING).cast::<u8>().add(usize::from(tail)).read_volatile() };
        RX_TAIL.store(tail.wrapping_add(1), Ordering::Relaxed);
        RX_COUNT.fetch_sub(1, Ordering::Relaxed);
        return Some(byte);
    }
    unsafe {
        let state = inb(COM1 + 5);
        if state & 0x1f != 1 {
            return None;
        }
        Some(inb(COM1))
    }
}

pub(super) fn wait() -> bool {
    unsafe {
        loop {
            if EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) {
                if BYTE.load(Ordering::Relaxed) < 256 {
                    return true;
                }
                if efi_keyboard::pending() {
                    if let Some(byte) = efi_keyboard::poll() {
                        BYTE.store(usize::from(byte), Ordering::Relaxed);
                        return true;
                    }
                    continue;
                }
                asm!("sti", "hlt", "cli", options(nostack));
                continue;
            }
            outb(COM1 + 1, 1);
            if RX_COUNT.load(Ordering::Relaxed) != 0 {
                outb(COM1 + 1, 0);
                return true;
            }
            let status = inb(COM1 + 5);
            if status & 0x1f != 0 {
                outb(COM1 + 1, 0);
                return status & 0x1f == 1;
            }
            // IRQ pending between the check and HLT is taken after HLT, not
            // before it. Interrupts stay masked on return to the dispatcher.
            asm!("sti", "hlt", "cli", options(nostack));
        }
    }
}
