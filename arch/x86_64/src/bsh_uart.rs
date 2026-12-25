//! One IRQ-off user, one selected input device. No serial fallback on GOP.
//! The interrupt acknowledges the edge; ONLY authorized recv consumes a byte.
use super::*;

static WAKES: AtomicUsize = AtomicUsize::new(0);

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
    "pushq %rdx",
    "movw $0x3f9, %dx",
    "xorb %al, %al",
    "outb %al, %dx",
    "lock incq {counter}(%rip)",
    "movb $0x20, %al",
    "outb %al, $0x20",
    "popq %rdx",
    "popq %rax",
    "iretq",
    ".popsection",
    counter = sym WAKES,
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
    if EFI_KEYBOARD_PROBE.load(Ordering::Relaxed) {
        pic_init();
        outb(PIC1_DATA, 0xff);
        if !efi_keyboard::start_irq() {
            return false;
        }
        outb(PIC1_DATA, 0xfd);
        return inb(PIC1_DATA) == 0xfd && inb(PIC2_DATA) == 0xff;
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
        outb(PIC1_DATA, 0xff);
        return efi_keyboard::disable()
            && inb(PIC1_DATA) == 0xff
            && WAKES.load(Ordering::Relaxed) != 0;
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
