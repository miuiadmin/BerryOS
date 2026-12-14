//! Polled, one-slot AHCI profile transport for the admitted EFI machine.
//! Only port 1, no controller reset, no global IRQ changes, no port scanning.
use super::*;
use crate::profile;

const CLB: u64 = 0;
const FIS: u64 = 1024;
const TABLE: u64 = 1280;
const BUF: u64 = 2048;
const CMD: usize = 0x18;
const TFD: usize = 0x20;
const IS: usize = 0x10;
const CI: usize = 0x38;
const ERR: u32 = 0x7d80_0000;

fn barrier() {
    // SAFETY: EL0 data barrier on the coherent virtual platform.
    unsafe { core::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
}
fn reg(offset: usize) -> *mut u32 {
    // Port 1: offset 0x100 + 1*0x80. All offsets are internal constants.
    (VIRTIO_MMIO_VA as usize + 0x180 + offset) as *mut u32
}
fn read(offset: usize) -> u32 {
    // SAFETY: svcmgr maps the validated AHCI page only for this driver.
    unsafe { reg(offset).read_volatile() }
}
fn write(offset: usize, value: u32) {
    // SAFETY: accesses stay in the second port's register bank.
    unsafe { reg(offset).write_volatile(value) };
    barrier();
}
fn wait(offset: usize, mask: u32, target: u32) -> bool {
    let deadline = now().saturating_add(1_000_000_000);
    loop {
        if read(offset) & mask == target {
            return true;
        }
        if now() >= deadline {
            return false;
        }
        core::hint::spin_loop();
    }
}

struct Disk {
    vmo: Handle,
    pa: u64,
    live: bool,
    layout: Option<profile::Layout>,
    admitted: bool,
}

impl Disk {
    fn open() -> Option<Self> {
        // Only use an already configured SATA disk. Do not reset the link.
        println!(
            "ahci: cmd={:x} tfd={:x} sig={:x} ssts={:x}",
            read(CMD),
            read(TFD),
            read(0x24),
            read(0x28)
        );
        if read(0x28) & 15 != 3 || read(0x24) != 0x101 || read(CI) != 0 || read(0x34) != 0 {
            return None;
        }
        let mut vmo = 0;
        let mut pa = 0;
        if berry_vmo_create(4096, berry_sys::VMO_OPT_PINNED, &mut vmo) != 0
            || berry_vmo_commit(vmo, 0, 4096) != 0
            || berry_vmo_get_phys(vmo, 0, &mut pa) != 0
            || pa & 4095 != 0
            || pa >= 1u64 << 32
        {
            return None;
        }
        // One committed, zero-filled page owns CLB, received FIS, command
        // table and bounce buffer. The handle lives for the service lifetime.
        write(CMD, read(CMD) & !1);
        if !wait(CMD, 1 << 15, 0) {
            return None;
        }
        write(CMD, read(CMD) & !16);
        if !wait(CMD, 1 << 14, 0) {
            return None;
        }
        write(0x14, 0);
        write(0x00, pa as u32);
        write(0x04, 0);
        write(0x08, (pa + FIS) as u32);
        write(0x0c, 0);
        write(0x30, read(0x30));
        write(IS, read(IS));
        write(CMD, read(CMD) | 16);
        if !wait(TFD, 0x88, 0) {
            return None;
        }
        write(CMD, read(CMD) | 1);
        Some(Self {
            vmo,
            pa,
            live: true,
            layout: None,
            admitted: false,
        })
    }

    fn issue(&mut self, opcode: u8, sector: u64, data: &mut [u8; 512]) -> bool {
        // Never truncate a large LBA into the three encoded bytes. Reject
        // unrecognized operations even if a future caller bypasses serve_with.
        match opcode {
            0x25 if self.layout.is_some_and(|g| sector < g.end) => (),
            0x35 if self.admitted && self.layout.is_some_and(|g| g.writable(sector)) => (),
            0xec | 0xea if sector == 0 => (),
            _ => return false,
        }
        if !self.live
            || read(0x28) & 15 != 3
            || read(0x30) != 0
            || read(IS) & ((1 << 6) | (1 << 22)) != 0
            || read(CI) != 0
            || !wait(TFD, 0x88, 0)
        {
            self.live = false;
            return false;
        }
        self.live = false;
        let writing = opcode == 0x35;
        let payload = opcode != 0xea;
        let mut header = [0u8; 32];
        let mut table = [0u8; 144];
        header[0] = 5 | if writing { 64 } else { 0 };
        header[2] = payload as u8;
        header[8..16].copy_from_slice(&(self.pa + TABLE).to_le_bytes());
        table[..3].copy_from_slice(&[0x27, 0x80, opcode]);
        if opcode == 0x25 || writing {
            table[4..7].copy_from_slice(&sector.to_le_bytes()[..3]);
            table[7] = 0x40;
            table[12] = 1;
        }
        if payload {
            table[128..136].copy_from_slice(&(self.pa + BUF).to_le_bytes());
            table[140..144].copy_from_slice(&511u32.to_le_bytes());
        }
        if berry_vmo_write(self.vmo, header.as_ptr(), CLB, header.len()) != 0
            || berry_vmo_write(self.vmo, table.as_ptr(), TABLE, table.len()) != 0
            || (writing && berry_vmo_write(self.vmo, data.as_ptr(), BUF, 512) != 0)
        {
            return false;
        }
        write(IS, read(IS));
        barrier();
        write(CI, 1);
        if !wait(CI, 1, 0) || read(IS) & ERR != 0 || read(TFD) & 0xa9 != 0 {
            println!(
                "ahci: failed op={:x} ci={:x} is={:x} tfd={:x}",
                opcode,
                read(CI),
                read(IS),
                read(TFD)
            );
            return false;
        }
        barrier();
        if payload {
            let mut len = [0u8; 4];
            if berry_vmo_read(self.vmo, len.as_mut_ptr(), 4, 4) != 0
                || u32::from_le_bytes(len) != 512
            {
                return false;
            }
            if !writing && berry_vmo_read(self.vmo, data.as_mut_ptr(), BUF, 512) != 0 {
                return false;
            }
        }
        self.live = true;
        true
    }

    fn admit(&mut self, desktop: bool) -> bool {
        let mut sector = [0u8; 512];
        if !self.issue(0xec, 0, &mut sector) {
            return false;
        }
        let Some(layout) = profile::Layout::identify(&sector) else {
            println!("ahci: identify rejected");
            return false;
        };
        self.layout = Some(layout);
        if !self.issue(0x25, 0, &mut sector) || !layout.mbr(&sector, desktop) {
            println!("ahci: profile mismatch");
            return false;
        }
        if !self.issue(0x25, profile::START, &mut sector) || !layout.bpb(&sector) {
            println!("ahci: BPB rejected");
            return false;
        }
        // fsmgr probes the historical superfloppy offset before MBR. Do not
        // admit a second volume hidden in the reserved area.
        if !self.issue(0x25, 16, &mut sector) || sector != [0; 512] {
            return false;
        }
        let mut other = [0u8; 512];
        for i in 0..layout.fat {
            if !self.issue(0x25, profile::START + 1 + i, &mut sector)
                || !self.issue(0x25, profile::START + 1 + layout.fat + i, &mut other)
                || sector != other
                || (i == 0 && sector[..4] != [0xf8, 0xff, 0xff, 0xff])
            {
                return false;
            }
        }
        self.issue(0x25, profile::START + 1 + 2 * layout.fat, &mut sector)
            && &sector[..11] == b"BERRYDATA  "
    }
}

pub fn start(desktop: bool) -> ! {
    let Some(mut disk) = Disk::open() else {
        serve_nodev();
    };
    if !disk.admit(desktop) {
        serve_nodev();
    }
    let Some(layout) = disk.layout else {
        serve_nodev()
    };
    disk.admitted = true;
    println!("VBLK ok cap={} ahci port=1", layout.end);
    let _ = berry_boot_event(0, STAGE_SYS_VBLK, 0);
    serve_with(layout.end, |sector, data, write| {
        if !write {
            return disk.issue(0x25, sector, data);
        }
        if !layout.writable(sector) {
            return false;
        }
        let mut verify = [0u8; 512];
        let ok = disk.issue(0x35, sector, data)
            && disk.issue(0xea, 0, &mut verify)
            && disk.issue(0x25, sector, &mut verify)
            && verify == *data;
        if !ok {
            disk.live = false;
        }
        ok
    })
}
