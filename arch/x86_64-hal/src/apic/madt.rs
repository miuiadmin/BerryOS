//! QEMU PC MADT → dense CPU slots, BSP first. Never infer APIC IDs from CPUID's
//! logical-processor count or silently truncate an enabled x2APIC entry.
use super::{ApicMap, Mode, MAX_CPUS};

pub const LAPIC_BASE: u64 = 0xfee0_0000;

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

/// Validate the complete SDT, not just the entries we happen to use. Only the
/// default MMIO base and physical xAPIC destinations are supported by this arm.
pub fn xapic_map(table: &[u8], bsp: u32) -> Result<ApicMap, &'static str> {
    if table.len() < 44 || &table[..4] != b"APIC" {
        return Err("invalid MADT header");
    }
    if word(&table[4..]) as usize != table.len() {
        return Err("invalid MADT size");
    }
    if table.iter().copied().fold(0u8, u8::wrapping_add) != 0 {
        return Err("invalid MADT checksum");
    }
    let mut base = u64::from(word(&table[36..]));
    let mut overridden = false;
    let mut entries = [(0, 0); MAX_CPUS];
    let mut count = 0;
    let mut rest = &table[44..];
    while !rest.is_empty() {
        let len = *rest.get(1).ok_or("short MADT entry")? as usize;
        if len < 2 || len > rest.len() {
            return Err("invalid MADT entry length");
        }
        let (entry, tail) = rest.split_at(len);
        rest = tail;
        let (id, flags) = match entry[0] {
            0 if len == 8 => (u32::from(entry[3]), word(&entry[4..])),
            9 if len == 16 => (word(&entry[4..]), word(&entry[8..])),
            5 if len == 12 && !overridden => {
                base = u64::from_le_bytes(entry[4..].try_into().unwrap());
                overridden = true;
                continue;
            }
            0 | 5 | 9 => return Err("invalid MADT LAPIC entry"),
            _ => continue,
        };
        if flags & 1 == 0 {
            continue; // hot-pluggable but not currently enabled is not an AP
        }
        if count == MAX_CPUS {
            return Err("too many enabled CPUs");
        }
        entries[count] = (count, id);
        count += 1;
    }
    if base != LAPIC_BASE {
        return Err("nonstandard MADT LAPIC base");
    }
    let cpus = &mut entries[..count];
    let i = cpus
        .iter()
        .position(|&(_, id)| id == bsp)
        .ok_or("BSP absent from MADT")?;
    cpus[..=i].rotate_right(1);
    for (cpu, entry) in cpus.iter_mut().enumerate() {
        entry.0 = cpu;
    }
    ApicMap::new(Mode::XApic, cpus).map_err(|_| "duplicate or non-xAPIC destination")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn madt(records: &[u8]) -> Vec<u8> {
        let mut table = vec![0u8; 44];
        table[..4].copy_from_slice(b"APIC");
        table[36..40].copy_from_slice(&(LAPIC_BASE as u32).to_le_bytes());
        table.extend(records);
        let size = table.len() as u32;
        table[4..8].copy_from_slice(&size.to_le_bytes());
        let sum: u32 = table.iter().map(|b| u32::from(*b)).sum();
        table[9] = (sum as u8).wrapping_neg();
        assert_eq!(table.iter().copied().fold(0u8, u8::wrapping_add), 0);
        table
    }

    #[test]
    fn nonzero_bsp_and_sparse_ids_ignore_disabled_entries() {
        let table = madt(&[
            0, 8, 7, 0, 1, 0, 0, 0, // not the BSP
            0, 8, 0, 5, 2, 0, 0, 0, // disabled
            0, 8, 3, 9, 1, 0, 0, 0, // BSP
            0, 8, 1, 240, 1, 0, 0, 0,
        ]);
        let map = xapic_map(&table, 9).unwrap();
        assert_eq!(map.physical_id(0), Some(9));
        assert_eq!(map.physical_id(1), Some(0));
        assert_eq!(map.physical_id(2), Some(240));
        assert_eq!(map.physical_id(3), None);
        assert!(xapic_map(&table, 5).is_err());
    }

    #[test]
    fn reject_malformed_or_unroutable_tables() {
        let bsp = [0, 8, 0, 0, 1, 0, 0, 0];
        let mut corrupt = madt(&bsp);
        corrupt[9] ^= 1;
        assert!(xapic_map(&corrupt, 0).is_err());
        for tail in [
            &bsp[..],
            &[1][..],
            &[1, 0],
            &[0, 3, 0],
            &[0, 8, 0, 255, 1, 0, 0, 0],
            &[5, 12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            &[9, 16, 0, 0, 1, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0],
        ] {
            assert!(xapic_map(&madt(&[&bsp[..], tail].concat()), 0).is_err());
        }
    }
}
