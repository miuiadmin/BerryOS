//! Polled USB HID boot keyboard for the x86 keyboard backend.
//!
//! This is deliberately a small UHCI-only host controller path.  The controller
//! is discovered through PCI configuration mechanism #1, control transfers are
//! used only during enumeration, and one interrupt endpoint transfer is polled
//! from the existing keyboard owner.  No USB IRQ, hub walk, alternate setting,
//! LED report, or non-boot HID protocol is part of this backend.

#[path = "../../../kernel/src/usb_console/hid.rs"]
mod hid;

use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicBool, AtomicU16, AtomicU32, Ordering};

use super::serial_puts;

fn note(text: &[u8]) {
    serial_puts(b"X86 USB HID UHCI ");
    serial_puts(text);
    serial_puts(b"\n");
}

const CLASS_UHCI: u32 = 0x0c03_00;
const USB_PID_SETUP: u8 = 0x2d;
const USB_PID_IN: u8 = 0x69;
const USB_PID_OUT: u8 = 0xe1;

const USBCMD: u16 = 0x00;
const USBSTS: u16 = 0x02;
const USBINTR: u16 = 0x04;
const FRNUM: u16 = 0x06;
const FLBASEADD: u16 = 0x08;
const SOFMOD: u16 = 0x0c;
const PORTSC1: u16 = 0x10;
const USBCMD_RUN: u16 = 1 << 0;
const USBCMD_RESET: u16 = 1 << 1;
const USBCMD_CF: u16 = 1 << 6;
const USBCMD_MAXP: u16 = 1 << 7;
const PORT_CONNECT: u16 = 1 << 0;
const PORT_ENABLE: u16 = 1 << 2;
const PORT_RESET: u16 = 1 << 9;

const TD_ACTIVE: u32 = 1 << 23;
const TD_IOC: u32 = 1 << 24;
const TD_FATAL: u32 = (1 << 22) | (1 << 21) | (1 << 20) | (1 << 18) | (1 << 17);
const TD_END: u32 = 1;
const TD_COUNT: usize = 8;
const FRAME_COUNT: usize = 1024;
const CONFIG_BYTES: usize = 256;
const REPORT_BYTES: usize = 8;
const QUEUE_BYTES: usize = 32;

const SETUP_OFF: usize = core::mem::offset_of!(Dma, setup);
const DEVICE_OFF: usize = core::mem::offset_of!(Dma, device);
const CONFIG_OFF: usize = core::mem::offset_of!(Dma, config);
const REPORT_OFF: usize = core::mem::offset_of!(Dma, report);

#[repr(C, align(4096))]
struct Dma {
    frames: [u32; FRAME_COUNT],
    td: [[u32; 4]; TD_COUNT],
    setup: [u8; 8],
    device: [u8; 16],
    config: [u8; CONFIG_BYTES],
    report: [u8; REPORT_BYTES],
}

static mut DMA: Dma = Dma {
    frames: [0; FRAME_COUNT],
    td: [[0; 4]; TD_COUNT],
    setup: [0; 8],
    device: [0; 16],
    config: [0; CONFIG_BYTES],
    report: [0; REPORT_BYTES],
};

static ACTIVE: AtomicBool = AtomicBool::new(false);
static REPORT_LOGS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static PENDING_LOGS: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
static PCI_ADDRESS: AtomicU32 = AtomicU32::new(0);
static BASE: AtomicU16 = AtomicU16::new(0);
static SAVED_COMMAND: AtomicU16 = AtomicU16::new(0);
static INTERRUPT_TD: AtomicU16 = AtomicU16::new(0);
static INTERRUPT_TOGGLE: AtomicBool = AtomicBool::new(false);
static mut KEY_QUEUE: [u8; QUEUE_BYTES] = [0; QUEUE_BYTES];
static mut KEY_HEAD: usize = 0;
static mut KEY_TAIL: usize = 0;

#[inline]
fn dma_ptr(off: usize) -> *mut u8 {
    debug_assert!(off < core::mem::size_of::<Dma>());
    // SAFETY: DMA is one static, identity-mapped below-4GiB arena owned by this
    // backend; callers only use offsets covered by the constants above.
    unsafe { core::ptr::addr_of_mut!(DMA).cast::<u8>().add(off) }
}

#[inline]
fn dma_phys(off: usize) -> u32 {
    let p = dma_ptr(off) as usize;
    debug_assert!(p <= u32::MAX as usize);
    p as u32
}

#[inline]
unsafe fn td_word(index: usize, word: usize) -> u32 {
    core::ptr::addr_of!(DMA.td)
        .cast::<u32>()
        .add(index * 4 + word)
        .read_volatile()
}

#[inline]
unsafe fn set_td_word(index: usize, word: usize, value: u32) {
    core::ptr::addr_of_mut!(DMA.td)
        .cast::<u32>()
        .add(index * 4 + word)
        .write_volatile(value)
}

unsafe fn cfg_once(address: u32, write: Option<u32>) -> u32 {
    let address = address & !3;
    core::arch::asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") address,
        options(nostack, preserves_flags));
    if let Some(value) = write {
        core::arch::asm!("out dx, eax", in("dx") 0xcfcu16, in("eax") value,
            options(nostack, preserves_flags));
    }
    let value: u32;
    core::arch::asm!("in eax, dx", in("dx") 0xcfcu16, out("eax") value,
        options(nostack, preserves_flags));
    value
}

/// q35's config data port can answer one transaction late; double every access
/// and restore the previous address, matching the x86 virtio-blk reader.
unsafe fn cfg(address: u32, write: Option<u32>) -> u32 {
    let prior: u32;
    core::arch::asm!("in eax, dx", in("dx") 0xcf8u16, out("eax") prior,
        options(nostack, preserves_flags));
    let _ = cfg_once(address, write);
    let value = cfg_once(address, write);
    core::arch::asm!("out dx, eax", in("dx") 0xcf8u16, in("eax") prior,
        options(nostack, preserves_flags));
    value
}

unsafe fn io_read16(base: u16, offset: u16) -> u16 {
    let value: u16;
    core::arch::asm!("in ax, dx", in("dx") base.wrapping_add(offset), out("ax") value,
        options(nostack, preserves_flags));
    value
}

unsafe fn io_write16(base: u16, offset: u16, value: u16) {
    core::arch::asm!("out dx, ax", in("dx") base.wrapping_add(offset), in("ax") value,
        options(nostack, preserves_flags));
}

unsafe fn io_write32(base: u16, offset: u16, value: u32) {
    core::arch::asm!("out dx, eax", in("dx") base.wrapping_add(offset), in("eax") value,
        options(nostack, preserves_flags));
}

unsafe fn io_write8(base: u16, offset: u16, value: u8) {
    core::arch::asm!("out dx, al", in("dx") base.wrapping_add(offset), in("al") value,
        options(nostack, preserves_flags));
}

/// A bounded delay is enough for UHCI's 10ms port reset in QEMU and avoids
/// relying on a timer/IRQ while this backend is being brought up.
fn delay() {
    for _ in 0..2_000_000 {
        core::hint::spin_loop();
    }
}

fn token(pid: u8, address: u8, endpoint: u8, toggle: bool, len: usize) -> u32 {
    let max = if len == 0 { 0x7ff } else { (len - 1).min(0x7ff) as u32 };
    u32::from(pid)
        | u32::from(address) << 8
        | u32::from(endpoint) << 15
        | u32::from(toggle) << 19
        | max << 21
}

unsafe fn make_td(index: usize, next: Option<usize>, pid: u8, address: u8, endpoint: u8,
                 toggle: bool, len: usize, buffer: u32, ioc: bool) {
    let link = next.map(|n| dma_phys(core::mem::offset_of!(Dma, td) + n * 16)).unwrap_or(TD_END);
    set_td_word(index, 0, link);
    set_td_word(index, 1, TD_ACTIVE | (3 << 27) | if ioc { TD_IOC } else { 0 });
    set_td_word(index, 2, token(pid, address, endpoint, toggle, len));
    set_td_word(index, 3, buffer);
}

unsafe fn start_schedule(first: Option<usize>) {
    let frame = core::ptr::addr_of_mut!(DMA.frames).cast::<u32>();
    for i in 0..FRAME_COUNT {
        frame.add(i).write_volatile(first.map(|n| dma_phys(core::mem::offset_of!(Dma, td) + n * 16)).unwrap_or(TD_END));
    }
    io_write32(BASE.load(Ordering::Relaxed), FLBASEADD, dma_phys(0));
    io_write16(BASE.load(Ordering::Relaxed), FRNUM, 0);
    io_write16(BASE.load(Ordering::Relaxed), USBCMD, USBCMD_RUN | USBCMD_CF | USBCMD_MAXP);
}

unsafe fn stop_schedule() {
    let base = BASE.load(Ordering::Relaxed);
    if base != 0 {
        io_write16(base, USBCMD, 0);
        io_write16(base, USBINTR, 0);
        for i in 0..FRAME_COUNT {
            core::ptr::addr_of_mut!(DMA.frames).cast::<u32>().add(i).write_volatile(TD_END);
        }
    }
}

unsafe fn wait_td(first: usize, count: usize) -> bool {
    for _ in 0..10_000_000 {
        let mut complete = true;
        for i in first..first + count {
            let status = td_word(i, 1);
            if status & TD_ACTIVE != 0 {
                complete = false;
                break;
            }
            if status & TD_FATAL != 0 {
                return false;
            }
        }
        if complete {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

unsafe fn control(address: u8, request_type: u8, request: u8, value: u16, index: u16,
                  data_off: usize, len: usize, input: bool) -> bool {
    if len > CONFIG_BYTES || data_off.checked_add(len).is_none() {
        return false;
    }
    let setup = core::ptr::addr_of_mut!(DMA.setup).cast::<u8>();
    setup.write_bytes(0, 1);
    let bytes = [request_type, request, value as u8, (value >> 8) as u8,
        index as u8, (index >> 8) as u8, len as u8, (len >> 8) as u8];
    for (i, byte) in bytes.iter().enumerate() {
        setup.add(i).write_volatile(*byte);
    }
    make_td(0, Some(1), USB_PID_SETUP, address, 0, false, 8,
        dma_phys(SETUP_OFF), false);
    let status_index = if len == 0 { 1 } else { 2 };
    if len != 0 {
        make_td(1, Some(2), if input { USB_PID_IN } else { USB_PID_OUT }, address, 0,
            true, len, dma_phys(data_off), false);
    }
    make_td(status_index, None, if len == 0 || !input { USB_PID_IN } else { USB_PID_OUT },
        address, 0, true, 0, 0, true);
    start_schedule(Some(0));
    let mut ok = wait_td(0, status_index + 1);
    stop_schedule();
    if !ok {
        // A TCG frame can retire on the same host turn that observes the
        // bounded polling cap.  Re-read after quiescing; only a fully inactive,
        // non-error chain is accepted.
        ok = (0..status_index + 1).all(|i| unsafe {
            let status = td_word(i, 1);
            status & (TD_ACTIVE | TD_FATAL) == 0
        });
    }
    if !ok {
        serial_puts(b"X86 USB HID UHCI control status=");
        super::put_hex32(td_word(0, 1));
        serial_puts(b"/");
        super::put_hex32(td_word(status_index, 1));
        serial_puts(b" token=");
        super::put_hex32(td_word(status_index, 2));
        serial_puts(b" mask=");
        super::put_hex32(td_word(0, 1) & (TD_ACTIVE | TD_FATAL));
        serial_puts(b"/");
        super::put_hex32(td_word(status_index, 1) & (TD_ACTIVE | TD_FATAL));
        serial_puts(b"\n");
    }
    ok
}

unsafe fn reset_controller(base: u16) -> bool {
    io_write16(base, USBINTR, 0);
    io_write16(base, USBCMD, USBCMD_RESET);
    for _ in 0..100_000 {
        if io_read16(base, USBCMD) & USBCMD_RESET == 0 {
            break;
        }
        core::hint::spin_loop();
    }
    if io_read16(base, USBCMD) & USBCMD_RESET != 0 {
        return false;
    }
    io_write16(base, USBSTS, 0xffff);
    io_write8(base, SOFMOD, 64);
    core::ptr::addr_of_mut!(DMA.frames)
        .cast::<u8>()
        .write_bytes(0, FRAME_COUNT * core::mem::size_of::<u32>());
    for i in 0..FRAME_COUNT {
        core::ptr::addr_of_mut!(DMA.frames).cast::<u32>().add(i).write_volatile(TD_END);
    }
    io_write32(base, FLBASEADD, dma_phys(0));
    io_write16(base, FRNUM, 0);
    io_write16(base, USBCMD, USBCMD_CF | USBCMD_MAXP);
    true
}

unsafe fn reset_port(base: u16) -> bool {
    let port = io_read16(base, PORTSC1);
    if port & PORT_CONNECT == 0 {
        return false;
    }
    io_write16(base, PORTSC1, port | PORT_RESET);
    delay();
    io_write16(base, PORTSC1, (port | PORT_ENABLE) & !PORT_RESET);
    for _ in 0..32 {
        let now = io_read16(base, PORTSC1);
        if now & PORT_ENABLE != 0 {
            return true;
        }
        delay();
    }
    false
}

unsafe fn find_controller() -> Option<(u32, u16, u16)> {
    for device in 0..32u32 {
        for function in 0..8u32 {
            let address = 0x8000_0000 | device << 11 | function << 8;
            let id = cfg(address, None);
            if id == 0xffff_ffff || id & 0xffff == 0xffff {
                continue;
            }
            let class = (cfg(address + 8, None) >> 8) & 0x00ff_ffff;
            if class != CLASS_UHCI {
                continue;
            }
            let bar = cfg(address + 0x20, None);
            if bar & 1 == 0 {
                continue;
            }
            let base = (bar & 0xfffc) as u16;
            if base == 0 {
                continue;
            }
            let command = cfg(address + 4, None) as u16;
            cfg(address + 4, Some(u32::from(command | 0x0005)));
            return Some((address, base, command));
        }
    }
    None
}

unsafe fn enumerate(base: u16) -> Option<(u8, hid::Endpoint)> {
    if !reset_controller(base) {
        note(b"controller reset failed");
        return None;
    }
    if !reset_port(base) {
        note(b"root port reset failed");
        return None;
    }
    if !control(0, 0x80, 6, 0x0100, 0, DEVICE_OFF, 8, true) {
        note(b"device descriptor failed");
        return None;
    }
    let max_packet = core::ptr::addr_of!(DMA.device).cast::<u8>().add(7).read_volatile();
    if !(8..=64).contains(&max_packet) {
        note(b"device max packet invalid");
        return None;
    }
    if !control(0, 0, 5, 1, 0, 0, 0, false) {
        note(b"set address failed");
        return None;
    }
    delay();
    if !control(1, 0x80, 6, 0x0200, 0, CONFIG_OFF, 9, true) {
        note(b"config header failed");
        return None;
    }
    let total = u16::from_le_bytes([
        core::ptr::addr_of!(DMA.config).cast::<u8>().add(2).read_volatile(),
        core::ptr::addr_of!(DMA.config).cast::<u8>().add(3).read_volatile(),
    ]) as usize;
    if !(9..=CONFIG_BYTES).contains(&total) {
        note(b"config length invalid");
        return None;
    }
    if !control(1, 0x80, 6, 0x0200, 0, CONFIG_OFF, total, true) {
        note(b"config body failed");
        return None;
    }
    let config = core::slice::from_raw_parts(core::ptr::addr_of!(DMA.config).cast::<u8>(), total);
    let Some(endpoint) = hid::endpoint(config) else {
        note(b"boot keyboard endpoint absent");
        return None;
    };
    if !control(1, 0, 9, u16::from(endpoint.config), 0, 0, 0, false)
        || !control(1, 0x21, 0x0b, 0, u16::from(endpoint.interface), 0, 0, false)
        || !control(1, 0x21, 0x0a, 0, u16::from(endpoint.interface), 0, 0, false)
    {
        note(b"boot protocol setup failed");
        return None;
    }
    Some((1, endpoint))
}

/// Start the controller and enumerate one root-port boot keyboard.
pub(super) unsafe fn start() -> bool {
    // Boot-transcript discipline: the no-controller path stays silent so that
    // PS/2-only products (the bsh-input CI leg) keep their exact COM1 transcript;
    // only a found controller or a real enumeration failure speaks.
    if ACTIVE.load(Ordering::Acquire) {
        return true;
    }
    let Some((pci, base, command)) = find_controller() else {
        return false;
    };
    note(b"controller found");
    PCI_ADDRESS.store(pci, Ordering::Release);
    BASE.store(base, Ordering::Release);
    SAVED_COMMAND.store(command, Ordering::Release);
    core::ptr::addr_of_mut!(DMA).write_bytes(0, 1);
    KEY_HEAD = 0;
    KEY_TAIL = 0;
    let Some((address, endpoint)) = enumerate(base) else {
        note(b"enumeration failed");
        let _ = cfg(pci + 4, Some(u32::from(command)));
        PCI_ADDRESS.store(0, Ordering::Release);
        BASE.store(0, Ordering::Release);
        return false;
    };
    if endpoint.max_packet < REPORT_BYTES as u16 {
        note(b"interrupt packet invalid");
        let _ = cfg(pci + 4, Some(u32::from(command)));
        PCI_ADDRESS.store(0, Ordering::Release);
        BASE.store(0, Ordering::Release);
        return false;
    }
    HID_ENDPOINT.store(u16::from(endpoint.number), Ordering::Release);
    core::ptr::write(HID_KEYS.as_mut_ptr(), hid::Keys::default());
    let td = 3;
    make_td(td, None, USB_PID_IN, address, endpoint.number, false, REPORT_BYTES,
        dma_phys(REPORT_OFF), true);
    INTERRUPT_TD.store(td as u16, Ordering::Release);
    INTERRUPT_TOGGLE.store(false, Ordering::Release);
    start_schedule(Some(td));
    ACTIVE.store(true, Ordering::Release);
    note(b"ready");
    true
}

pub(super) fn active() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

pub(super) fn pending() -> bool {
    unsafe {
        if KEY_HEAD != KEY_TAIL {
            return true;
        }
        if !ACTIVE.load(Ordering::Acquire) {
            return false;
        }
        let status = td_word(INTERRUPT_TD.load(Ordering::Acquire) as usize, 1);
        let pending_log = PENDING_LOGS.fetch_add(1, Ordering::Relaxed);
        if pending_log < 4 {
            serial_puts(b"X86 USB HID UHCI pending status=");
            super::put_hex32(status);
            serial_puts(b"\n");
        }
        status & TD_ACTIVE == 0
    }
}

pub(super) fn poll() -> Option<u8> {
    unsafe {
        if KEY_HEAD != KEY_TAIL {
            let byte = KEY_QUEUE[KEY_TAIL];
            KEY_TAIL = (KEY_TAIL + 1) % QUEUE_BYTES;
            return Some(byte);
        }
        if !ACTIVE.load(Ordering::Acquire) {
            return None;
        }
        let td = INTERRUPT_TD.load(Ordering::Acquire) as usize;
        let status = td_word(td, 1);
        if status & TD_ACTIVE != 0 {
            return None;
        }
        if status & TD_FATAL != 0 {
            set_td_word(td, 1, TD_ACTIVE | (3 << 27) | TD_IOC);
            return None;
        }
        let mut report = [0u8; REPORT_BYTES];
        for (i, byte) in report.iter_mut().enumerate() {
            *byte = core::ptr::addr_of!(DMA.report).cast::<u8>().add(i).read_volatile();
        }
        // Never reopen the boot trace after the 8-bit counter wraps. In
        // UserDebug only, retain five press/release pairs for the HID probe.
        let report_log = REPORT_LOGS.fetch_update(Ordering::Relaxed, Ordering::Relaxed,
            |n| n.checked_add(1)).unwrap_or(u8::MAX);
        if report_log < 4 {
            serial_puts(b"X86 USB HID UHCI report status=");
            super::put_hex32(status);
            serial_puts(b" bytes=");
            for byte in report.iter().copied() {
                super::put_hex32(u32::from(byte));
                super::serial_putc(b' ');
            }
            serial_puts(b"\n");
        }
        let mut decoded = [0u8; 16];
        let n = hid::Keys::decode(&mut *HID_KEYS.as_mut_ptr(), report, &mut decoded);
        let log_decoded = report_log < 4;
        #[cfg(feature = "bsh-trace")]
        let log_decoded = log_decoded || (report_log < 10 && crate::x86_trace::armed());
        if log_decoded {
            serial_puts(b"X86 USB HID UHCI decoded=");
            super::put_hex32(n as u32);
            if n != 0 {
                serial_puts(b" first=");
                super::put_hex32(u32::from(decoded[0]));
            }
            serial_puts(b"\n");
        }
        for byte in decoded[..n].iter().copied() {
            #[cfg(feature = "bsh-desktop-session")]
            let byte = if byte == b'\r' && !crate::bsh_start::supervisor::active() {
                b'\n'
            } else { byte };
            let next = (KEY_HEAD + 1) % QUEUE_BYTES;
            if next == KEY_TAIL {
                break;
            }
            KEY_QUEUE[KEY_HEAD] = byte;
            KEY_HEAD = next;
        }
        let toggle = !INTERRUPT_TOGGLE.load(Ordering::Relaxed);
        INTERRUPT_TOGGLE.store(toggle, Ordering::Relaxed);
        set_td_word(td, 2, token(USB_PID_IN, 1, hid_endpoint_number(), toggle, REPORT_BYTES));
        set_td_word(td, 1, TD_ACTIVE | (3 << 27) | TD_IOC);
        if KEY_HEAD != KEY_TAIL {
            let byte = KEY_QUEUE[KEY_TAIL];
            KEY_TAIL = (KEY_TAIL + 1) % QUEUE_BYTES;
            return Some(byte);
        }
        None
    }
}

static mut HID_KEYS: MaybeUninit<hid::Keys> = MaybeUninit::uninit();
static HID_ENDPOINT: AtomicU16 = AtomicU16::new(1);

fn hid_endpoint_number() -> u8 {
    HID_ENDPOINT.load(Ordering::Relaxed) as u8
}

pub(super) unsafe fn stop() -> bool {
    let was_active = ACTIVE.swap(false, Ordering::AcqRel);
    if !was_active {
        return true;
    }
    let base = BASE.load(Ordering::Acquire);
    stop_schedule();
    let pci = PCI_ADDRESS.load(Ordering::Acquire);
    if base != 0 && pci != 0 {
        let _ = cfg(pci + 4, Some(u32::from(SAVED_COMMAND.load(Ordering::Acquire))));
    }
    PCI_ADDRESS.store(0, Ordering::Release);
    BASE.store(0, Ordering::Release);
    KEY_HEAD = 0;
    KEY_TAIL = 0;
    true
}
