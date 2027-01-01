//! Repeatable PVH data-parallel diagnostics, independent of scheduler online state.
//! The BSP is the sole submitter. A timed-out generation is never recycled.
use super::{put_dec, put_hex32, put_hex64, runq, serial_puts, smp};
use berry_sched::parallel::{plan, Mode};
use core::sync::atomic::{AtomicI32, AtomicU32, Ordering::*};

const N: usize = 257;
const CPUS: usize = smp::MAX_CPUS;
static OWNER: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];
static OUTPUT: [AtomicI32; N] = [const { AtomicI32::new(0) }; N];

// Capture generation, CPU and task, rejecting duplicate ownership before the
// first write. The dispatcher publishes all results on its DONE transition.
pub(super) fn compute(epoch: u32, slot: usize, row: u32) -> bool {
    let i = row as usize;
    let owner = epoch << 8 | slot as u32;
    if OWNER[i]
        .compare_exchange(0, owner, Relaxed, Relaxed)
        .is_err()
    {
        return false;
    }
    OUTPUT[i].store(dot(i, epoch), Relaxed);
    true
}

// Deterministic signed-byte matrix times signed-byte vector. Generate the
// operands in registers; |sum| <= 257 * 128^2, within i32 even in debug.
fn dot(row: usize, epoch: u32) -> i32 {
    let mut total = 0;
    for col in 0..N {
        let a = (17 * row + 31 * col + 7 * (row ^ col) + (row >> 4)) as i8;
        let x = (13 * col + 19 + 23 * (epoch as usize - 1)) as i8;
        total += i32::from(a) * i32::from(x);
    }
    total
}

// Independent signed expansion, reverse accumulation and wider reference.
fn reference(row: usize, epoch: u32) -> i64 {
    let signed = |v: usize| ((v + 128) % 256) as i64 - 128;
    (0..N)
        .rev()
        .map(|col| {
            let a = signed(31 * col + 17 * row + row / 16 + 7 * (col ^ row));
            a * signed(19 + 13 * col + (epoch as usize - 1) * 23)
        })
        .sum()
}

pub(super) fn run(n: usize, peers: &[u32; CPUS], leaders: u32) -> Result<(), &'static str> {
    if n == 0 || n > CPUS {
        return Err("PVH CPU count outside HAL capacity");
    }
    let all = smp::cpu_mask_for_count(n);
    let last = 1u32 << (n - 1);
    // AP-only offload (or CPU0 on UP), sparse pair, power-saving fallback,
    // then wake every previous worker again without repeating INIT/SIPI.
    let submit = |epoch, mask, mode, expected| batch(n, epoch, mask, mode, peers, expected);
    submit(1, all, Mode::Burst, all)?;
    submit(2, last, Mode::Burst, last)?;
    // On SMT machines exercise the full balanced candidate set, not just
    // endpoints that usually belong to two different physical cores.
    if leaders != all || n >= 17 {
        // Independently remove the highest slot while the slowest equal-speed
        // shard still fits in the same number of rounds.
        let rounds = N.div_ceil(leaders.count_ones() as usize);
        let mut expected = leaders;
        while (expected.count_ones() as usize - 1) * rounds >= N {
            expected &= !(1 << (31 - expected.leading_zeros()));
        }
        submit(3, all, Mode::Balanced, expected)?;
    } else {
        submit(3, 1 | last, Mode::Balanced, 1 | last)?;
    }
    submit(4, all, Mode::Saver, 1)?;
    submit(5, all, Mode::Burst, all)
}

fn field(label: &[u8], n: u32) {
    serial_puts(label);
    put_dec(n);
}
fn hex(label: &[u8], n: u32) {
    serial_puts(label);
    put_hex32(n);
}

fn batch(n: usize, epoch: u32, allowed: u32, mode: Mode, peers: &[u32; CPUS], expected: u32) -> Result<(), &'static str> {
    let p = plan(
        &berry_sched::parallel::CpuMask::from_u32(allowed),
        &[1024; CPUS],
        &[0; CPUS],
        peers,
        N as u32,
        1,
        n,
        mode,
    );
    if p.mask.to_u32() != Some(expected) {
        return Err("unexpected kernel worker selection");
    }
    let mask = p.mask.to_u32().ok_or("parallel mask exceeds x86 PVH width")?;
    let mut next = 0;
    for cpu in 0..n {
        let range = p.range(cpu);
        if mask & (1 << cpu) == 0 {
            if !range.is_empty() {
                return Err("unselected CPU has rows");
            }
            continue;
        }
        if range.start != next || range.is_empty() || range.end > N as u32 {
            return Err("invalid parallel range");
        }
        next = range.end;
    }
    if next != N as u32 {
        return Err("incomplete parallel plan");
    }
    let ticket = runq::submit(n, epoch, &p)?;
    let bells = ticket.join()?;
    let mut digest = 0u32;
    let (mut checked, mut turns, mut resumed, mut retired) = (0, 0, 0, 0);
    for cpu in 0..n {
        let range = p.range(cpu);
        if range.is_empty() {
            continue;
        }
        let rc = runq::receipt(cpu);
        let mut rows = [0; 2];
        for r in range.clone() {
            let i = r as usize;
            let value = OUTPUT[i].load(Relaxed);
            let lane = ((r - range.start) % 3 >= 1 + epoch % 2) as usize;
            let owner = epoch << 8 | (2 * cpu + lane) as u32;
            if OWNER[i].swap(0, Relaxed) != owner || i64::from(value) != reference(i, epoch) {
                return Err("kernel task owner or dot product mismatch");
            }
            digest = (digest.rotate_left(5) ^ value as u32).wrapping_add(r);
            rows[lane] += 1;
        }
        checked += rows[0] + rows[1];
        turns += rc.turns;
        resumed += rc.resumed;
        retired += rc.retired;
        if epoch == 1 {
            // Preserve the original PAR receipt byte-for-byte.
            field(b"PAR cpu=", cpu as u32);
            field(b" apic=", rc.apic);
            field(b" first=", range.start);
            field(b" end=", range.end);
            field(b" rows=", rows[0] + rows[1]);
            hex(b" prefix=0x", digest);
            serial_puts(b"\n");
        }
        field(b"RUNQ gen=", epoch);
        field(b" cpu=", cpu as u32);
        field(b" apic=", rc.apic);
        field(b" a=", rows[0]);
        field(b" b=", rows[1]);
        field(b" turns=", rc.turns);
        field(b" resumed=", rc.resumed);
        hex(b" trace=0x", rc.trace);
        hex(b" prefix=0x", digest);
        serial_puts(b" sp0=0x");
        put_hex64(rc.sp[0] as u64);
        serial_puts(b" sp1=0x");
        put_hex64(rc.sp[1] as u64);
        serial_puts(b"\n");
    }
    let reused = ticket.reused;
    let freed = ticket.reap()?;
    if epoch == 1 {
        field(b"PAR ok workers=", freed.count_ones());
        hex(b" mask=0x", freed);
        field(b" bells=", bells.count_ones());
        field(b" checked=", checked);
        hex(b" digest=0x", digest);
        serial_puts(b"\n");
    }
    field(b"RUNQ ok gen=", epoch);
    hex(b" freed=0x", freed);
    hex(b" reused=0x", reused);
    hex(b" bells=0x", bells);
    field(b" turns=", turns);
    field(b" resumed=", resumed);
    field(b" retired=", retired);
    field(b" checked=", checked);
    hex(b" digest=0x", digest);
    serial_puts(b"\n");
    Ok(())
}
