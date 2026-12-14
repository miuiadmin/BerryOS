//! Bounded /data text store. Single console, one CPU, no IRQ, no reentrancy.
//! Each slot has two copies; only a validated generation becomes visible.
use super::mini_disk::Disk;
const N: usize = 8;
const MAX: usize = 448;
const NAME: usize = 24;
const EMPTY: Record = Record {
    generation: 0,
    name: [0; NAME],
    len: 0,
    text: [0; MAX],
};
#[derive(Clone, Copy)]
struct Record {
    generation: u64,
    name: [u8; NAME],
    len: usize,
    text: [u8; MAX],
}
fn valid(name: &[u8]) -> bool {
    !name.is_empty()
        && name.len() <= NAME
        && name[0] != b'.'
        && name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(b))
}
fn crc(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in bytes {
        c ^= b as u32;
        for _ in 0..8 {
            c = (c >> 1) ^ (0xedb88320 & 0u32.wrapping_sub(c & 1));
        }
    }
    !c
}
impl Record {
    fn name(&self) -> &[u8] {
        &self.name[..self.name.iter().position(|&b| b == 0).unwrap_or(NAME)]
    }
    fn encode(&self, slot: usize) -> [u8; 512] {
        let mut b = [0; 512];
        b[..4].copy_from_slice(b"BMF1");
        b[4] = slot as u8;
        b[6..8].copy_from_slice(&(self.len as u16).to_le_bytes());
        b[8..16].copy_from_slice(&self.generation.to_le_bytes());
        b[16..40].copy_from_slice(&self.name);
        b[40..40 + self.len].copy_from_slice(&self.text[..self.len]);
        let checksum = crc(&b[..508]);
        b[508..].copy_from_slice(&checksum.to_le_bytes());
        b
    }
    fn decode(b: &[u8; 512], slot: usize, side: usize) -> Option<Self> {
        if b.iter().all(|&x| x == 0) {
            return Some(EMPTY);
        }
        if &b[..4] != b"BMF1" || b[4] != slot as u8 || b[508..] != crc(&b[..508]).to_le_bytes() {
            return None;
        }
        let mut r = EMPTY;
        r.generation = u64::from_le_bytes(b[8..16].try_into().ok()?);
        r.len = u16::from_le_bytes([b[6], b[7]]) as usize;
        if r.generation == 0 || r.generation as usize & 1 != side || r.len > MAX {
            return None;
        }
        r.name.copy_from_slice(&b[16..40]);
        if r.name().is_empty() {
            if r.len != 0 {
                return None;
            }
        } else if !valid(r.name()) {
            return None;
        }
        if r.name[r.name().len()..].iter().any(|&x| x != 0) {
            return None;
        }
        r.text[..r.len].copy_from_slice(&b[40..40 + r.len]);
        if !r.text[..r.len].iter().all(|&b| matches!(b, 10 | 32..=126)) || r.encode(slot) != *b {
            return None;
        }
        Some(r)
    }
}
struct Store {
    files: [Record; N],
    disk: Option<Disk>,
    failed: bool,
    name: [u8; NAME],
    used: usize,
    slot: Option<usize>,
    next: Record,
    overflow: bool,
    read: [u8; MAX],
    size: usize,
}
static mut STORE: Store = Store {
    files: [EMPTY; N],
    disk: None,
    failed: false,
    name: [0; NAME],
    used: 0,
    slot: None,
    next: EMPTY,
    overflow: false,
    read: [0; MAX],
    size: 0,
};
impl Store {
    fn mount(&mut self, disk: Disk) -> Option<()> {
        for i in 0..N {
            let lba = 1 + 2 * i as u8;
            let a = Record::decode(&disk.read(lba)?, i, 0);
            let b = Record::decode(&disk.read(lba + 1)?, i, 1);
            let r = match (a, b) {
                (None, None) => return None,
                (Some(r), None) | (None, Some(r)) => r,
                (Some(a), Some(b)) => {
                    if a.generation > b.generation {
                        a
                    } else {
                        b
                    }
                }
            };
            if r.name[0] != 0 && self.files[..i].iter().any(|f| f.name == r.name) {
                return None;
            }
            self.files[i] = r;
        }
        self.disk = Some(disk);
        Some(())
    }
    fn commit(&mut self, i: usize) -> u64 {
        if self.failed || self.overflow {
            return 1;
        }
        let Some(g) = self.files[i].generation.checked_add(1) else {
            return 1;
        };
        self.next.generation = g;
        if let Some(d) = &self.disk {
            if d.write(1 + 2 * i as u8 + (g & 1) as u8, &self.next.encode(i))
                .is_none()
            {
                self.failed = true;
                return 1;
            }
        }
        self.files[i] = self.next;
        0
    }
    fn op(&mut self, op: u64) -> u64 {
        self.slot = None;
        self.size = 0;
        self.overflow = false;
        if op == 6 {
            return if self.failed {
                2
            } else {
                u64::from(self.disk.is_some())
            };
        }
        if op == 5 {
            for file in &self.files {
                let n = file.name();
                if n.is_empty() {
                    continue;
                }
                self.read[self.size..self.size + n.len()].copy_from_slice(n);
                self.size += n.len();
                self.read[self.size] = 10;
                self.size += 1;
            }
            return 0;
        }
        if self.used > NAME || !valid(&self.name[..self.used]) {
            return 1;
        }
        let old = self.files.iter().position(|r| r.name == self.name);
        match op {
            1 | 2 => {
                if self.failed {
                    return 1;
                }
                let Some(i) = old.or_else(|| self.files.iter().position(|f| f.name[0] == 0)) else {
                    return 1;
                };
                self.next = if op == 2 { self.files[i] } else { EMPTY };
                self.next.name = self.name;
                self.slot = Some(i);
                0
            }
            3 => {
                let Some(i) = old else { return 1 };
                let f = &self.files[i];
                self.size = f.len;
                self.read[..self.size].copy_from_slice(&f.text[..f.len]);
                0
            }
            4 => {
                let Some(i) = old else { return 1 };
                self.next = EMPTY;
                self.commit(i)
            }
            _ => 1,
        }
    }
}
// All entry points below execute synchronously in the IF=0 single-CPU EFI path.
pub fn init() {
    if let Some(d) = Disk::open() {
        let s = unsafe { &mut *core::ptr::addr_of_mut!(STORE) };
        if s.mount(d).is_none() {
            s.failed = true;
            s.files.fill(EMPTY);
        }
    }
}
pub fn syscall(nr: u64, arg: u64) -> u64 {
    let s = unsafe { &mut *core::ptr::addr_of_mut!(STORE) };
    match nr {
        9 if arg == 0 => {
            s.name.fill(0);
            s.used = 0;
            s.slot = None;
            0
        }
        9 if arg <= 127 && s.used < NAME => {
            s.name[s.used] = arg as u8;
            s.used += 1;
            0
        }
        10 => s.op(arg),
        11 if arg < s.size as u64 => s.read[arg as usize] as u64,
        11 => 256,
        _ => 1,
    }
}
pub fn capture(c: u64) -> bool {
    let s = unsafe { &mut *core::ptr::addr_of_mut!(STORE) };
    if s.slot.is_none() {
        return false;
    }
    if s.next.len == MAX || !matches!(c, 10 | 32..=126) {
        s.overflow = true;
    } else {
        s.next.text[s.next.len] = c as u8;
        s.next.len += 1;
    }
    true
}
pub fn finish(status: u64) -> u64 {
    let s = unsafe { &mut *core::ptr::addr_of_mut!(STORE) };
    if let Some(i) = s.slot.take() {
        if status == 0 && s.commit(i) != 0 {
            return 125;
        }
    }
    status
}
