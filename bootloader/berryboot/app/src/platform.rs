//! Identify supported register maps before the first MMIO transaction. No vendor
//! strings or hypervisor names: only ACPI devices or the virt device tree count.
use berry_efi::{EfiBootServices, EfiConfigurationTable, EfiSystemTable, EFI_ACPI20_TABLE_GUID};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Board {
    Virt,
    HighV3 { uart: bool },
    SerialV3 { ecam: bool },
}

pub const HIGH_NOTE: u32 = u32::from_le_bytes(*b"HIV3");
pub const HIGH_UART: u64 = 0xffdd_f000;
pub const KBD_NOTE: u32 = u32::from_le_bytes(*b"KBD1");
pub const ALT_UART: u64 = 0x0211_0000;

fn word(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn addr(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}
fn valid(b: &[u8]) -> bool {
    b.iter().fold(0u8, |sum, v| sum.wrapping_add(*v)) == 0
}

// Only follow ACPI pointers into a single range of firmware RAM. In particular,
// a corrupted address in an XSDT is not permission to read an MMIO register.
struct Memory<'a> {
    map: &'a [u8],
    stride: usize,
}
impl Memory<'_> {
    fn contains(&self, pa: u64, bytes: usize) -> bool {
        let Some(end) = pa.checked_add(bytes as u64) else {
            return false;
        };
        if pa == 0 || bytes == 0 || self.stride < 40 {
            return false;
        }
        self.map.chunks_exact(self.stride).any(|d| {
            // BootServicesData, RuntimeServicesData, ACPI reclaim and ACPI NVS.
            if !matches!(word(d, 0), Some(4 | 6 | 9 | 10)) {
                return false;
            }
            let lo = addr(d, 8).unwrap();
            let hi = addr(d, 24)
                .and_then(|pages| pages.checked_mul(4096))
                .and_then(|size| lo.checked_add(size));
            pa >= lo && hi.is_some_and(|p| end <= p)
        })
    }
    fn bytes(&self, pa: u64, bytes: usize) -> Option<&[u8]> {
        if !self.contains(pa, bytes) {
            return None;
        }
        // SAFETY: called synchronously under boot services using the memory map
        // just obtained from this firmware, before freeing any firmware pages.
        Some(unsafe { core::slice::from_raw_parts(pa as *const u8, bytes) })
    }
    fn table(&self, pa: u64) -> Option<&[u8]> {
        let n = word(self.bytes(pa, 36)?, 4)? as usize;
        if !(36..=1024 * 1024).contains(&n) {
            return None;
        }
        let b = self.bytes(pa, n)?;
        valid(b).then_some(b)
    }
    fn detect(&self, rsdp: u64) -> Option<Facts> {
        let r = self.bytes(rsdp, 36)?;
        if &r[..8] != b"RSD PTR "
            || r[15] < 2
            || word(r, 20)? != 36
            || !valid(&r[..20])
            || !valid(r)
        {
            return None;
        }
        let x = self.table(addr(r, 24)?)?;
        if &x[..4] != b"XSDT" || (x.len() - 36) % 8 != 0 || x.len() > 36 + 64 * 8 {
            return None;
        }
        let mut facts = Facts::default();
        let mut mcfg_seen = false;
        for off in (36..x.len()).step_by(8) {
            let pa = addr(x, off)?;
            let Some(sig) = self.bytes(pa, 4) else {
                continue;
            };
            match sig {
                b"MCFG" => {
                    facts.pci = if mcfg_seen {
                        0
                    } else {
                        self.table(pa)
                            .filter(|m| m.len() == 60 && m[52..55] == [0, 0, 0])
                            .and_then(|m| addr(m, 44))
                            .unwrap_or(0)
                    };
                    facts.ecam = !mcfg_seen && self.table(pa).is_some_and(matches_ecam);
                    mcfg_seen = true;
                }
                b"APIC" => facts.madt(self.table(pa)?)?,
                b"SPCR" => {
                    let t = self.table(pa)?;
                    if t.get(36) == Some(&3) && t.get(40) == Some(&0) {
                        facts.console = addr(t, 44)?;
                    }
                }
                b"DBG2" => facts.debug_port(self.table(pa)?)?,
                b"FACP" => {
                    let t = self.table(pa)?;
                    let p = addr(t, 140)
                        .filter(|p| *p != 0)
                        .unwrap_or(word(t, 40)? as u64);
                    if let Some(aml) = self.table(p) {
                        facts.fw_cfg = declares_fw_cfg(aml);
                        facts.pl011 = declares_high_uart(aml);
                        facts.dsdt = aml.starts_with(b"DSDT");
                    }
                }
                _ => {}
            }
        }
        Some(facts)
    }
}

// AAVMF on virt publishes this ACPI Device (FWCF) rather than an EFI FDT.
// Accept the known static _HID, enabled _STA, _CCA and _CRS Memory32Fixed
// descriptor (0x09020000, 24 bytes) as one package. Do not execute AML or
// treat the mere occurrence of the string QEMU0002 as a device declaration.
fn declares_fw_cfg(dsdt: &[u8]) -> bool {
    const FWCF: &[u8] = b"\x5b\x82\x38FWCF\x08_HID\x0dQEMU0002\0\x08_STA\x0a\x0b\x08_CCA\x01\x08_CRS\x11\x11\x0a\x0e\x86\x09\0\x01\0\0\x02\x09\x18\0\0\0\x79\0";
    dsdt.starts_with(b"DSDT")
        && dsdt
            .get(36..)
            .is_some_and(|b| b.windows(FWCF.len()).any(|v| v == FWCF))
}

// Require the static SRL0 device and its own Memory32Fixed resource as a
// single object. With no UART the same address is occupied by the RTC.
fn declares_high_uart(dsdt: &[u8]) -> bool {
    const SRL0:&[u8]=b"\x5b\x82\x3aSRL0\x08_HID\x0dARMH0011\0\x08_UID\0\x08_CRS\x11\x1a\x0a\x17\x86\x09\0\x01\0\xf0\xdd\xff\0\x10\0\0\x89\x06\0\x01\x01\x20\0\0\0\x79\0";
    dsdt.starts_with(b"DSDT")
        && dsdt
            .get(36..)
            .is_some_and(|b| b.windows(SRL0.len()).any(|w| w == SRL0))
}

#[derive(Default)]
struct Facts {
    pci: u64,
    pl011: bool,
    dsdt: bool,
    ecam: bool,
    dist: u64,
    version: u8,
    redist: u64,
    gicc: u64,
    console: u64,
    debug: u64,
    fw_cfg: bool,
}
impl Facts {
    fn board(&self) -> Option<Board> {
        match (self.dist, self.version, self.redist) {
            (0x0800_0000, 2, 0)
                if self.gicc == 0x0801_0000 && self.console == 0x0900_0000 && self.fw_cfg =>
            {
                Some(Board::Virt)
            }
            (0x0800_0000, 3, 0x080a_0000) if self.console == 0x0900_0000 && self.fw_cfg => {
                Some(Board::Virt)
            }
            (0xfcd3_0000, 3, 0xfcd4_0000)
                if self.dsdt
                    && self.console == 0
                    && self.debug == 0
                    && !self.fw_cfg
                    && self.pci == 0xfedd_d000
                    && self.pl011 =>
            {
                Some(Board::HighV3 { uart: true })
            }
            (0xfcd3_0000, 3, 0xfcd4_0000)
                if self.dsdt
                    && self.console == 0
                    && self.debug == 0
                    && !self.fw_cfg
                    && self.pci == 0xfedd_e000
                    && !self.pl011 =>
            {
                Some(Board::HighV3 { uart: false })
            }
            (0x0201_0000, 3, 0x0250_0000) if self.debug == ALT_UART && !self.fw_cfg => {
                Some(Board::SerialV3 { ecam: self.ecam })
            }
            _ => None,
        }
    }
    fn madt(&mut self, t: &[u8]) -> Option<()> {
        let mut b = t.get(44..)?;
        while !b.is_empty() {
            let n = *b.get(1)? as usize;
            if n < 2 {
                return None;
            }
            let record = b.get(..n)?;
            match b[0] {
                11 if self.gicc == 0 => self.gicc = addr(record, 32)?,
                12 => {
                    if self.dist != 0 {
                        return None;
                    }
                    self.dist = addr(record, 8)?;
                    self.version = *record.get(20)?;
                }
                14 if self.redist == 0 => self.redist = addr(record, 4)?,
                _ => {}
            }
            b = &b[n..];
        }
        Some(())
    }
    fn debug_port(&mut self, t: &[u8]) -> Option<()> {
        if word(t, 40)? == 0 {
            return Some(());
        }
        let info = t.get(word(t, 36)? as usize..)?;
        if info.get(12..16)? != [0, 0x80, 3, 0] {
            return Some(());
        }
        let offset = u16::from_le_bytes(info.get(18..20)?.try_into().ok()?) as usize;
        let gas = info.get(offset..)?;
        if gas.first() == Some(&0) {
            self.debug = addr(gas, 4)?;
        }
        Some(())
    }
}

pub fn acpi(st: &EfiSystemTable, bs: &EfiBootServices) -> Option<Board> {
    acpi_facts(st, bs)?.board()
}

// Unknown layouts stay unsupported. Report only addresses from checked ACPI
// tables, without touching the corresponding devices or following BAR values.
pub fn describe(st: &EfiSystemTable, bs: &EfiBootServices, out: &mut super::Out<'_>) {
    let Some(f) = acpi_facts(st, bs) else {
        out.line(|l| l.push_str("ACPI: no usable checked hardware tables"));
        return;
    };
    for (key, value) in [
        ("GIC version", u64::from(f.version)),
        ("GICD", f.dist),
        ("GICR", f.redist),
        ("GICC", f.gicc),
        ("SPCR PL011", f.console),
        ("DBG2 PL011", f.debug),
        ("MCFG", f.pci),
    ] {
        out.line(|l| {
            l.push_str(key);
            l.push_str(": ");
            l.push_u64_hex(value);
        });
    }
}

fn acpi_facts(st: &EfiSystemTable, bs: &EfiBootServices) -> Option<Facts> {
    if st.configuration_table.is_null() {
        return None;
    }
    let mut rsdp = 0;
    for i in 0..st.number_of_table_entries.min(64) {
        // SAFETY: system table and configuration array supplied by UEFI.
        let e = unsafe {
            &*st.configuration_table
                .cast::<EfiConfigurationTable>()
                .add(i)
        };
        if e.vendor_guid == EFI_ACPI20_TABLE_GUID {
            rsdp = e.vendor_table as u64;
            break;
        }
    }
    if rsdp == 0 {
        return None;
    }
    let mut buf = [0u64; 4096];
    let (mut len, mut key, mut stride, mut ver) = (core::mem::size_of_val(&buf), 0, 0, 0);
    // SAFETY: aligned buffer and all four out parameters live across GetMemoryMap.
    let rc = unsafe {
        (bs.get_memory_map)(
            &mut len,
            buf.as_mut_ptr().cast(),
            &mut key,
            &mut stride,
            &mut ver,
        )
    };
    if rc != 0 || stride < 40 || len > core::mem::size_of_val(&buf) || len % stride != 0 {
        return None;
    }
    let map = unsafe { core::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), len) };
    Memory { map, stride }.detect(rsdp)
}

// The first implementation only supports one known coherent PCI topology.
// Any mismatch preserves the serial console and leaves PCI completely alone.
fn matches_ecam(m: &[u8]) -> bool {
    m.len() >= 60
        && (m.len() - 44) % 16 == 0
        && addr(m, 44) == Some(0x0230_0000)
        && m.get(52..55) == Some(&[0, 0, 0])
}
fn matches_controller(d: [u32; 6]) -> bool {
    d[2] >> 8 == 0x0c0330 && d[0] == 0x0194_1033 && d[4] == 0x1400_f000 && d[1] & 6 == 6
}
pub fn keyboard_controller(bs: &berry_efi::EfiBootServices, high: bool) -> u64 {
    use berry_efi::{
        EfiPciIoProtocol, EFI_LOCATE_BY_PROTOCOL, EFI_PCI_IO_PROTOCOL_GUID, EFI_PCI_IO_WIDTH_UINT32,
    };
    // SAFETY: UEFI owns the handle array until FreePool. Protocol methods
    // access only the first six PCI configuration words, never a guessed BAR.
    let (mut count, mut handles) = (0usize, core::ptr::null_mut());
    let mut guid = EFI_PCI_IO_PROTOCOL_GUID;
    let rc = unsafe {
        (bs.locate_handle_buffer)(
            EFI_LOCATE_BY_PROTOCOL,
            &mut guid,
            core::ptr::null_mut(),
            &mut count,
            &mut handles,
        )
    };
    if rc != 0 || handles.is_null() {
        return 0;
    }
    let mut found = 0;
    for i in 0..count.min(96) {
        let mut raw = core::ptr::null_mut();
        if unsafe { (bs.handle_protocol)(*handles.add(i), &mut guid, &mut raw) } != 0
            || raw.is_null()
        {
            continue;
        }
        let pio = unsafe { &*raw.cast::<EfiPciIoProtocol>() };
        let mut d = [0u32; 6];
        if unsafe {
            (pio.pci_read)(
                raw.cast(),
                EFI_PCI_IO_WIDTH_UINT32,
                0,
                6,
                d.as_mut_ptr().cast(),
            )
        } != 0
        {
            continue;
        }
        let known = if high {
            d[0] == 0x1e31_8086
                && d[2] >> 8 == 0x0c0330
                && d[4] & !15 == 0x8a80_0000
                && d[4] & 1 == 0
                && d[5] == 0
                && d[1] & 6 == 6
        } else {
            matches_controller(d)
        };
        if known {
            let (mut seg, mut bus, mut dev, mut func) = (0, 0, 0, 0);
            if unsafe { (pio.get_location)(raw.cast(), &mut seg, &mut bus, &mut dev, &mut func) }
                == 0
                && (seg, bus, dev, func) == (0, 0, if high { 6 } else { 3 }, 0)
            {
                found = if high {
                    0x8a80_0000
                } else {
                    (u64::from(KBD_NOTE) << 32) | u64::from(d[4])
                };
                break;
            }
        }
    }
    unsafe {
        (bs.free_pool)(handles.cast());
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn high_mmio_serial_and_no_serial_cannot_be_mixed() {
        let mut f = Facts {
            dist: 0xfcd30000,
            redist: 0xfcd40000,
            version: 3,
            pci: 0xfeddd000,
            dsdt: true,
            ..Facts::default()
        };
        assert_eq!(f.board(), None);
        f.pl011 = true;
        assert_eq!(f.board(), Some(Board::HighV3 { uart: true }));
        f.pci += 4096;
        assert_eq!(f.board(), None);
        f.pl011 = false;
        assert_eq!(f.board(), Some(Board::HighV3 { uart: false }));
        f.dsdt = false;
        assert_eq!(f.board(), None);
        f.dsdt = true;
        f.fw_cfg = true;
        assert_eq!(f.board(), None);
    }

    #[test]
    fn keyboard_needs_matching_ecam_and_controller() {
        let mut m = [0u8; 60];
        m[44..52].copy_from_slice(&0x0230_0000u64.to_le_bytes());
        assert!(matches_ecam(&m));
        assert!(!matches_ecam(&m[..59]));
        for i in [44, 48, 52, 54] {
            m[i] ^= 1;
            assert!(!matches_ecam(&m));
            m[i] ^= 1;
        }
        let mut d = [0x0194_1033, 6, 0x0c033000, 0, 0x1400_f000, 0];
        assert!(matches_controller(d));
        for (i, mask) in [(0, 1), (1, 4), (2, 0x100), (4, 0x1000)] {
            d[i] ^= mask;
            assert!(!matches_controller(d));
            d[i] ^= mask;
        }
    }

    #[test]
    fn partial_or_mixed_facts_never_select_a_board() {
        let mut v = Facts {
            dist: 0x0800_0000,
            version: 2,
            gicc: 0x0801_0000,
            console: 0x0900_0000,
            ..Facts::default()
        };
        assert_eq!(v.board(), None);
        v.fw_cfg = true;
        assert_eq!(v.board(), Some(Board::Virt));
        v.console = ALT_UART;
        assert_eq!(v.board(), None);
        let mut alt = Facts {
            dist: 0x0201_0000,
            version: 3,
            debug: ALT_UART,
            ..Facts::default()
        };
        assert_eq!(alt.board(), None);
        alt.redist = 0x0250_0000;
        assert_eq!(alt.board(), Some(Board::SerialV3 { ecam: false }));
        alt.fw_cfg = true;
        assert_eq!(alt.board(), None);
    }

    #[test]
    fn virt_resource_is_a_single_enabled_device_with_the_exact_window() {
        // Independent bytes from the AAVMF/QEMU DSDT. A static _HID or a
        // Memory32Fixed sequence by itself never authorizes a register write.
        let mut buf = [0u8; 36 + 58];
        buf[..4].copy_from_slice(b"DSDT");
        let hex = concat!(
            "5b823846574346085f4849440d51454d5530303032",
            "00085f5354410a0b085f43434101085f43525311110a0e86",
            "09000100000209180000007900"
        );
        for (i, byte) in buf[36..].iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).unwrap();
        }
        assert!(declares_fw_cfg(&buf));
        for i in [0, 36, 55, 64, 87, 88, 92] {
            buf[i] ^= 1;
            assert!(!declares_fw_cfg(&buf));
            buf[i] ^= 1;
        }
    }

    #[test]
    fn madt_and_debug_port_report_the_measured_serial_board() {
        let mut apic = [0u8; 44 + 24 + 16];
        apic[44..46].copy_from_slice(&[12, 24]);
        apic[52..60].copy_from_slice(&0x0201_0000u64.to_le_bytes());
        apic[64] = 3;
        apic[68..70].copy_from_slice(&[14, 16]);
        apic[72..80].copy_from_slice(&0x0250_0000u64.to_le_bytes());
        let mut dbg = [0u8; 44 + 34];
        dbg[36] = 44;
        dbg[40] = 1;
        dbg[45] = 34;
        dbg[47] = 1;
        dbg[56..60].copy_from_slice(&[0, 0x80, 3, 0]);
        dbg[62] = 22;
        dbg[70..78].copy_from_slice(&0x0211_0000u64.to_le_bytes());
        let mut f = Facts::default();
        f.madt(&apic).unwrap();
        assert_eq!(f.board(), None);
        f.debug_port(&dbg).unwrap();
        assert_eq!(f.board(), Some(Board::SerialV3 { ecam: false }));
        assert!(Facts::default().madt(&apic[..apic.len() - 1]).is_none());
        assert!(Facts::default().debug_port(&dbg[..dbg.len() - 1]).is_none());
    }

    #[test]
    fn acpi_range_and_record_bounds() {
        let mut d = [0u8; 48];
        d[0] = 9;
        d[8..16].copy_from_slice(&0x4000u64.to_le_bytes());
        d[24] = 1;
        let map = Memory {
            map: &d,
            stride: 48,
        };
        assert!(map.contains(0x4000, 4096));
        assert!(!map.contains(0x4ff0, 17));
        assert!(!map.contains(u64::MAX, 2));
        d[0] = 11;
        assert!(!Memory {
            map: &d,
            stride: 48
        }
        .contains(0x4000, 8));
        assert!(Facts::default().madt(&[0; 46]).is_none());
        assert!(!declares_fw_cfg(b"DSDT QEMU0002"));
    }
}
