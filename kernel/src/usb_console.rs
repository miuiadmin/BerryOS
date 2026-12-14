//! Poll a direct USB boot keyboard and optionally one verified absolute tablet.
//! One owner (task_console) and a fixed FIFO of interrupt transfers keep the
//! event-ring consumer bounded. No IRQ, hotplug, hubs, LEDs, autorepeat or persistence.
//! If anything fails the PL011 input remains live. Never probe unknown boards.
mod hid;
use berry_hal_aarch64 as hal;
use core::sync::atomic::{AtomicBool, Ordering};
use hal::KERNEL_VA_BASE as VA;
fn bar() -> usize {
    if hal::high_mmio() {
        0x8a80_0000
    } else {
        0x1400_f000
    }
}
fn pci_base() -> usize {
    if hal::high_mmio() {
        if hal::no_uart() {
            0xfee0_e000
        } else {
            0xfee0_d000
        }
    } else {
        0x0231_8000
    }
}
const OP: usize = 0x80;
fn db() -> usize {
    if hal::high_mmio() {
        0x3000
    } else {
        0x680
    }
}
fn ir() -> usize {
    if hal::high_mmio() {
        0x2020
    } else {
        0x580
    }
}
const CMD: usize = 4096;
const ERST: usize = 8192;
const ER: usize = 12288;
const INPUT: usize = 16384;
const OUTPUT: usize = 20480;
const CTRL: usize = 24576;
const INTR: usize = 28672;
const DESC: usize = 32768;
const REPORT: usize = 36864;
// Buffer complete press/release pairs even between scheduler wakeups. Every
// queued transfer owns a different cache line until its completion is consumed.
const REPORTS: usize = 16;
const REPORT_STRIDE: usize = 64;
const _: () = assert!(BANK + REPORT + REPORTS * REPORT_STRIDE <= ARENA_SIZE);
// Separate input/output contexts, control ring, interrupt ring and buffers.
const BANK: usize = 6 * 4096;
const ARENA_SIZE: usize = INPUT + 2 * BANK;
#[repr(C, align(4096))]
struct Arena([u8; ARENA_SIZE]);
// Coherent DMA on the admitted virtual controller only. The static arena is
// part of the kernel image, always resident and never passed to another driver.
// Aligned volatile accesses and dsb publish complete TRBs before the doorbell.
static mut DMA: Arena = Arena([0; ARENA_SIZE]);
static READY: AtomicBool = AtomicBool::new(false);
pub fn publish(addr: u64) {
    let note = if hal::high_mmio() { *b"HIV3" } else { *b"KBD1" };
    let hint = (u64::from(u32::from_le_bytes(note)) << 32) | bar() as u64;
    if addr == hint && hal::alt_board() {
        READY.store(true, Ordering::Release)
    }
}
fn log(name: &[u8], v: u64) {
    hal::uart_puts(b"xhci: ");
    hal::uart_puts(name);
    hal::uart_puts(b"=");
    hal::uart_put_hex64(v);
    hal::uart_puts(b"\n");
}
fn ptr(off: usize) -> *mut u8 {
    assert!(off < ARENA_SIZE);
    (core::ptr::addr_of_mut!(DMA) as *mut u8).wrapping_add(off)
}
fn pa(off: usize) -> u64 {
    (ptr(off) as usize - VA) as u64
}
fn rd(o: usize) -> u32 {
    assert!(o <= if hal::high_mmio() { 65532 } else { 4092 });
    unsafe { ((VA + (bar() & 0x3fff_ffff) + o) as *const u32).read_volatile() }
}
fn wr(o: usize, x: u32) {
    assert!(o <= if hal::high_mmio() { 65532 } else { 4092 });
    unsafe { ((VA + (bar() & 0x3fff_ffff) + o) as *mut u32).write_volatile(x) }
}
fn w64(o: usize, x: u64) {
    wr(o, x as u32);
    wr(o + 4, (x >> 32) as u32)
}
fn d32(o: usize) -> u32 {
    unsafe { ptr(o).cast::<u32>().read_volatile() }
}
fn set(o: usize, v: u32) {
    unsafe { ptr(o).cast::<u32>().write_volatile(v) }
}
fn set64(o: usize, v: u64) {
    set(o, v as u32);
    set(o + 4, (v >> 32) as u32)
}
fn sync() {
    unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) }
}
fn time() -> u64 {
    let n: u64;
    unsafe { core::arch::asm!("mrs {}, cntvct_el0", out(reg)n) };
    n
}
fn limit(ms: u64) -> u64 {
    let f: u64;
    unsafe { core::arch::asm!("mrs {}, cntfrq_el0", out(reg)f) };
    time() + f * ms / 1000
}
fn wait(o: usize, mask: u32, v: u32) -> Option<()> {
    let t = limit(300);
    while rd(o) & mask != v {
        if time() > t {
            log(b"timeout reg", o as u64);
            log(b"value", rd(o) as u64);
            return None;
        }
    }
    Some(())
}
struct Ring {
    off: usize,
    index: usize,
    cycle: u32,
}
impl Ring {
    fn new(off: usize) -> Self {
        Self {
            off,
            index: 0,
            cycle: 1,
        }
    }
    fn trb(&mut self, p: u64, s: u32, c: u32) -> u64 {
        let o = self.off + self.index * 16;
        set64(o, p);
        set(o + 8, s);
        sync();
        set(o + 12, c | self.cycle);
        self.index += 1;
        if self.index == 255 {
            let next = self.off + 255 * 16;
            set64(next, pa(self.off));
            set(next + 8, 0);
            sync();
            set(next + 12, (6 << 10) | 2 | self.cycle);
            self.index = 0;
            self.cycle ^= 1;
        }
        sync();
        pa(o)
    }
}
struct Event {
    p: u64,
    s: u32,
    c: u32,
}
impl Event {
    fn ty(&self) -> u32 {
        (self.c >> 10) & 63
    }
    fn code(&self) -> u32 {
        self.s >> 24
    }
}
struct Tablet {
    slot: u32,
    dci: u32,
    intr: Ring,
    pending: [u64; REPORTS],
    oldest: usize,
    // Retain a blocked transition until the desktop channel is writable.
    retry: Option<[u8; 6]>,
    down: bool,
}
pub struct Keyboard {
    tablet: Option<Tablet>,
    cmd: Ring,
    control: Ring,
    intr: Ring,
    event: usize,
    ec: u32,
    slot: u32,
    dci: u32,
    keys: hid::Keys,
    pending: [u64; REPORTS],
    oldest: usize,
    active: bool,
    saved_command: u16,
}
impl Keyboard {
    fn dequeue(&mut self) -> Option<Event> {
        let o = ER + self.event * 16;
        let c = d32(o + 12);
        if c & 1 != self.ec {
            return None;
        }
        sync();
        let e = Event {
            p: u64::from(d32(o)) | (u64::from(d32(o + 4)) << 32),
            s: d32(o + 8),
            c,
        };
        self.event += 1;
        if self.event == 256 {
            self.ec ^= 1;
            self.event = 0;
        }
        w64(ir() + 24, pa(ER + self.event * 16) | 8);
        sync();
        Some(e)
    }
    fn completion(&mut self, ty: u32, trb: u64) -> Option<Event> {
        let t = limit(350);
        while time() < t {
            if let Some(e) = self.dequeue() {
                if e.ty() == 34 {
                    continue;
                }
                if e.ty() != ty || e.p != trb {
                    log(b"EV", e.c as u64);
                    continue;
                }
                if !matches!(e.code(), 1 | 13) {
                    log(b"cc", e.code() as u64);
                    return None;
                }
                return Some(e);
            }
        }
        log(b"event timeout", ty as u64);
        log(b"status", rd(OP + 4) as u64);
        None
    }
    fn command(&mut self, ty: u32, ctx: u64, slot: u32) -> Option<u32> {
        let t = self.cmd.trb(ctx, 0, (ty << 10) | (slot << 24));
        wr(db(), 0);
        Some(self.completion(33, t)?.c >> 24)
    }
    fn setup(&mut self, bank: usize, req: u16, value: u16, index: u16, n: u16) -> Option<()> {
        let d = req as u64 | ((value as u64) << 16) | ((index as u64) << 32) | ((n as u64) << 48);
        self.control.trb(
            d,
            8,
            (2 << 10) | (1 << 6) | if n == 0 { 0 } else { 3 << 16 },
        );
        if n > 0 {
            if n > 1024 {
                return None;
            }
            for i in (0..n as usize).step_by(4) {
                set(bank + DESC + i, 0);
            }
            self.control
                .trb(pa(bank + DESC), n as u32, (3 << 10) | (1 << 16));
        }
        let t = self.control.trb(
            0,
            0,
            (4 << 10) | (1 << 5) | if n == 0 { 1 << 16 } else { 0 },
        );
        wr(db() + self.slot as usize * 4, 1);
        self.completion(32, t)?;
        Some(())
    }
    fn enqueue_report(&mut self, index: usize) {
        self.pending[index] = self.intr.trb(
            pa(REPORT + index * REPORT_STRIDE),
            8,
            (1 << 10) | (1 << 5) | (1 << 2),
        );
    }
    fn port(&mut self, id: u32, bank: usize) -> Option<()> {
        let tablet = bank != 0;
        let po = OP + 0x400 + ((id - 1) as usize) * 16;
        let st = rd(po);
        log(b"root port", id as u64);
        if st & 1 == 0 {
            return None;
        }
        if st & 2 == 0 || (hal::high_mmio() && (st >> 10) & 15 <= 3) {
            wr(po, (st & 0x0e00_0200) | 16);
            wait(po, 16 | 2, 2)?;
            if hal::high_mmio() {
                let end = limit(20);
                while time() < end {
                    core::hint::spin_loop();
                }
            }
        }
        let st = rd(po);
        let speed = (st >> 10) & 15;
        log(b"speed", speed as u64);
        let mps = match speed {
            1 | 2 => 8,
            3 => 64,
            4 | 5 => 512,
            _ => return None,
        };
        wr(po, (st & 0x0e00_0200) | 0x00fe_0000);
        self.slot = self.command(9, 0, 0)?;
        log(b"slot", self.slot as u64);
        if !(1..=32).contains(&self.slot) || (tablet && self.slot == 1) {
            return None;
        }
        set64(self.slot as usize * 8, pa(bank + OUTPUT));
        set(bank + INPUT + 4, 3);
        set(bank + INPUT + 32, (speed << 20) | (1 << 27));
        set(bank + INPUT + 36, id << 16);
        set(bank + INPUT + 68, (3 << 1) | (4 << 3) | (mps << 16));
        set64(bank + INPUT + 72, pa(bank + CTRL) | 1);
        set(bank + INPUT + 80, 8);
        self.command(11, pa(bank + INPUT), self.slot)?;
        self.setup(bank, 0x0680, 0x100, 0, 18)?;
        let device = d32(bank + DESC + 8);
        log(b"device", device as u64);
        self.setup(bank, 0x0680, 0x200, 0, 9)?;
        let total = (d32(bank + DESC) >> 16) as usize;
        if !(9..=1024).contains(&total) {
            return None;
        }
        self.setup(bank, 0x0680, 0x200, 0, total as u16)?;
        let mut buf = [0u8; 1024];
        sync();
        for (i, b) in buf[..total].iter_mut().enumerate() {
            *b = unsafe { ptr(bank + DESC + i).read_volatile() };
        }
        let endpoint = if tablet {
            if device != 0x0021_80ee || speed != 1 || buf[..total] != hid::TABLET_CONFIG {
                return None;
            }
            self.setup(bank, 0x0681, 0x2200, 0, hid::TABLET_REPORT.len() as u16)?;
            sync();
            for (i, &expected) in hid::TABLET_REPORT.iter().enumerate() {
                if unsafe { ptr(bank + DESC + i).read_volatile() } != expected {
                    return None;
                }
            }
            Some(hid::Endpoint {
                interface: 0,
                number: 1,
                max_packet: 8,
                interval: 10,
                config: 1,
            })
        } else {
            hid::endpoint(&buf[..total])
        };
        let Some(endpoint) = endpoint else {
            // A mouse or camera can enumerate first. Do not leave a slot or
            // context live while reusing its storage for the next device.
            self.command(10, 0, self.slot)?;
            set64(self.slot as usize * 8, 0);
            self.slot = 0;
            return None;
        };
        self.dci = u32::from(endpoint.number) * 2 + 1;
        let max = u32::from(endpoint.max_packet);
        let interval = if speed >= 3 {
            u32::from(endpoint.interval.min(16) - 1)
        } else {
            (endpoint.interval.ilog2() + 3).min(10)
        };
        let slot = d32(bank + OUTPUT);
        set(bank + INPUT + 4, 1 | (1 << self.dci));
        set(bank + INPUT + 32, (slot & 0x07ff_ffff) | (self.dci << 27));
        set(bank + INPUT + 36, d32(bank + OUTPUT + 4));
        set(bank + INPUT + 40, 0);
        set(bank + INPUT + 44, 0);
        let c = bank + INPUT + (1 + self.dci as usize) * 32;
        set(c, interval << 16);
        set(c + 4, (max << 16) | (7 << 3) | (3 << 1));
        set64(c + 8, pa(bank + INTR) | 1);
        set(c + 16, (max << 16) | 8);
        self.command(12, pa(bank + INPUT), self.slot)?;
        self.setup(bank, 0x0900, u16::from(endpoint.config), 0, 0)?;
        // This emulated boot keyboard stalls SET_PROTOCOL even though its
        // default reports have the 8-byte boot format. Restrict the quirk.
        if !tablet
            && !(hal::high_mmio() && device == 0x0010_80ee && endpoint.interface == 0 && max == 8)
        {
            self.setup(bank, 0x0b21, 0, u16::from(endpoint.interface), 0)?;
        }
        // Arm interrupt rings only after all control completions have drained.
        Some(())
    }

    pub fn open(desktop: bool) -> Option<Self> {
        if !READY.swap(false, Ordering::AcqRel) || !hal::alt_board() {
            return None;
        }
        // EFI drops PCI memory decoding and bus mastering at ExitBootServices.
        // Re-check device/class/BAR in the admitted ECAM function before touching
        // MMIO. Write only PCI_COMMAND, not the adjacent W1C status bits.
        let pci = (VA + pci_base()) as *mut u32;
        // SAFETY: the EFI capability admits exactly this mapped ECAM function.
        let saved_command = unsafe {
            let id = pci.read_volatile();
            log(b"pcidev", id as u64);
            if id
                != (if hal::high_mmio() {
                    0x1e31_8086
                } else {
                    0x01941033
                })
                || pci.add(2).read_volatile() >> 8 != 0x0c0330
                || pci.add(4).read_volatile() & !15 != bar() as u32
            {
                return None;
            }
            let command = pci.add(1).cast::<u16>();
            let old = command.read_volatile();
            log(b"cmd", old as u64);
            command.write_volatile(old | 6);
            sync();
            if command.read_volatile() & 6 != 6 {
                command.write_volatile(old);
                sync();
                return None;
            }
            old
        };
        let mut k = Self {
            tablet: None,
            cmd: Ring::new(CMD),
            control: Ring::new(CTRL),
            intr: Ring::new(INTR),
            event: 0,
            ec: 1,
            slot: 0,
            dci: 0,
            keys: hid::Keys::default(),
            pending: [0; REPORTS],
            oldest: 0,
            active: false,
            saved_command,
        };
        log(b"cap", rd(0) as u64);

        if rd(0) & 255 != OP as u32
            || rd(0x14) != db() as u32
            || rd(0x18) != (ir() - 32) as u32
            || rd(0x10) & 4 != 0
            || rd(8) >> 21 != 0
        {
            return None;
        }
        k.active = true;
        wait(OP + 4, 1 << 11, 0)?;
        wr(OP, 0);
        wait(OP + 4, 1, 1)?;
        wr(OP, 2);
        wait(OP, 2, 0)?;
        wait(OP + 4, 1 << 11, 0)?;
        if rd(OP + 8) & 1 == 0 {
            return None;
        }
        wr(OP + 56, (rd(4) & 255).min(32));
        w64(OP + 48, pa(0));
        w64(OP + 24, pa(CMD) | 1);
        set64(ERST, pa(ER));
        set(ERST + 8, 256);
        sync();
        wr(ir() + 8, 1);
        w64(ir() + 24, pa(ER));
        w64(ir() + 16, pa(ERST));
        wr(OP, 1);
        wait(OP + 4, 1, 0)?;
        // Allow the virtual root hub to finish resetting its USB2 devices.
        if hal::high_mmio() {
            let end = limit(100);
            while time() < end {
                core::hint::spin_loop();
            }
        }
        // Scan at most the first 16 root ports. Stop on a controller error;
        // skip devices only after their slot was successfully disabled.
        let n = (rd(4) >> 24).min(16);
        for id in 1..=n {
            if rd(OP + 0x400 + (id as usize - 1) * 16) & 1 == 0 {
                continue;
            }
            for off in (INPUT..REPORT + 4096).step_by(4) {
                set(off, 0);
            }
            k.control = Ring::new(CTRL);
            if k.port(id, 0).is_some() {
                // The measured high-MMIO topology has a keyboard on port 1
                // and an absolute tablet on port 2. No hotplug or hub scans.
                if desktop
                    && hal::high_mmio()
                    && id == 1
                    && k.slot == 1
                    && n >= 2
                    && rd(OP + 0x410) & 1 != 0
                {
                    let (slot, dci) = (k.slot, k.dci);
                    k.slot = 0;
                    k.control = Ring::new(CTRL + BANK);
                    if k.port(2, BANK).is_some() {
                        let mut intr = Ring::new(INTR + BANK);
                        let mut pending = [0; REPORTS];
                        for (index, p) in pending.iter_mut().enumerate() {
                            *p = intr.trb(
                                pa(BANK + REPORT + index * REPORT_STRIDE),
                                8,
                                (1 << 10) | (1 << 5) | (1 << 2),
                            );
                        }
                        k.tablet = Some(Tablet {
                            slot: k.slot,
                            dci: k.dci,
                            intr,
                            pending,
                            oldest: 0,
                            retry: None,
                            down: false,
                        });
                        wr(db() + k.slot as usize * 4, k.dci);
                        hal::uart_puts(b"xhci: absolute tablet ready\n");
                    } else if k.slot != 0 && k.slot != slot {
                        k.command(10, 0, k.slot)?;
                        set64(k.slot as usize * 8, 0);
                    }
                    (k.slot, k.dci) = (slot, dci);
                }
                for index in 0..REPORTS {
                    k.enqueue_report(index);
                }
                wr(db() + k.slot as usize * 4, k.dci);
                hal::uart_puts(b"xhci: HID console ready\n");
                return Some(k);
            }
            if k.slot != 0 {
                break;
            }
        }
        None
    }
    // No early-return path may leave our DMA engine running without a consumer.
    fn quiesce(&mut self) {
        if self.active {
            wr(OP, 0);
            let _ = wait(OP + 4, 1, 1);
            self.active = false;
        }
        // SAFETY: same function, mapped until shutdown. Only restore PCI_COMMAND.
        unsafe { ((VA + pci_base() + 4) as *mut u16).write_volatile(self.saved_command) };
        sync();
    }
    pub fn poll(&mut self, dst: &mut [u8], mut send: impl FnMut(&[u8; 6]) -> bool) -> usize {
        if !self.active || dst.is_empty() {
            return 0;
        }
        let mut n = 0;
        if let Some(t) = &mut self.tablet {
            if let Some(packet) = t.retry {
                if !send(&packet) {
                    return 0;
                }
                t.retry = None;
            }
        }
        let mut rearmed = false;
        for _ in 0..REPORTS {
            if dst.len() - n < 18 {
                break;
            }
            let Some(e) = self.dequeue() else { break };
            if e.ty() != 32 {
                continue;
            }
            if let Some(t) = self.tablet.as_mut().filter(|t| t.slot == e.c >> 24) {
                if (e.c >> 16) & 31 != t.dci
                    || e.p != t.pending[t.oldest]
                    || e.code() != 1
                    || e.s & 0x00ff_ffff != 0
                {
                    self.quiesce();
                    log(b"tablet status", e.code() as u64);
                    break;
                }
                sync();
                let off = BANK + REPORT + t.oldest * REPORT_STRIDE;
                let report = core::array::from_fn(|i| unsafe { ptr(off + i).read_volatile() });
                t.pending[t.oldest] = t.intr.trb(pa(off), 8, (1 << 10) | (1 << 5) | (1 << 2));
                t.oldest = (t.oldest + 1) % REPORTS;
                wr(db() + t.slot as usize * 4, t.dci);
                if t.intr.index == REPORTS && t.intr.cycle == 0 {
                    hal::uart_puts(b"xhci: tablet ring wrapped\n");
                }
                if let Some(packet) = hid::tablet_packet(report) {
                    let pressed = packet[1] != 0;
                    if pressed || t.down {
                        if !send(&packet) {
                            t.retry = Some(packet);
                            t.down = pressed;
                            break;
                        }
                    }
                    t.down = pressed;
                }
                continue;
            }
            if e.c >> 24 != self.slot
                || (e.c >> 16) & 31 != self.dci
                || e.p != self.pending[self.oldest]
                || e.code() != 1
                || e.s & 0x00ff_ffff != 0
            {
                self.quiesce();
                log(b"poll status", e.code() as u64);
                break;
            }
            sync();
            let mut report = [0u8; 8];
            for (i, b) in report.iter_mut().enumerate() {
                *b = unsafe { ptr(REPORT + self.oldest * REPORT_STRIDE + i).read_volatile() };
            }
            n += self.keys.decode(report, &mut dst[n..]);
            self.enqueue_report(self.oldest);
            self.oldest = (self.oldest + 1) % REPORTS;
            rearmed = true;
        }
        if rearmed && self.active {
            wr(db() + self.slot as usize * 4, self.dci);
        }
        n
    }
}

impl Drop for Keyboard {
    fn drop(&mut self) {
        self.quiesce();
    }
}
