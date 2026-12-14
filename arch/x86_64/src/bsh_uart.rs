//! One IRQ-off user, one UART reader. Only enable IRQ4 while waiting for RX.
//! The interrupt acknowledges the edge; ONLY authorized recv consumes a byte.
use super::*;

static WAKES: AtomicUsize = AtomicUsize::new(0);

// No call into Rust, no red-zone or SIMD use. Preserve both scratch registers.
// Disarming the UART before EOI lets the next wait arm a fresh edge.
global_asm!(
    ".pushsection .text,\"ax\"",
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
    pub(super) static bsh_rx_irq: u8;
}

/// Called with IF clear after the EFI IDT is installed. No periodic PIT.
pub(super) unsafe fn start() -> bool {
    if inb(COM1 + 5) == 0xff || inb(COM1 + 3) & 0x80 != 0 {
        return false;
    }
    pic_init();
    outb(PIC1_DATA, 0xef);
    outb(COM1 + 1, 0);
    outb(COM1 + 2, 0x07); // FIFO, clear both queues, 1-byte trigger
    outb(COM1 + 4, 0x0b);
    inb(PIC1_DATA) == 0xef && inb(PIC2_DATA) == 0xff
}

pub(super) unsafe fn stop() -> bool {
    outb(COM1 + 1, 0);
    outb(PIC1_DATA, 0xff);
    inb(COM1 + 1) == 0 && inb(PIC1_DATA) == 0xff && WAKES.load(Ordering::Relaxed) != 0
}

pub(super) fn read() -> Option<u8> {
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
