//! 从引导逻辑槽映射到硬件目标。DT 的文档顺序、PSCI 亲和号、GICR 帧号
//! 和 GICv2 的接口号是四种不同的名字，不允许用其中任意一种代替另一种。
use super::*;
use crate::smp::MAX_CPUS_V2 as N;
use core::sync::atomic::AtomicU64;

const AFF: u64 = 0xff_00ff_ffff;
const UNMAPPED: u64 = u64::MAX;
const TYPER: usize = 8;
static COUNT: AtomicU8 = AtomicU8::new(0);
// 低 40 位为 MPIDR 亲和域；高字节为以 GICR_STRIDE 为单位的帧偏移。
static ROUTES: [AtomicU64; N] = [const { AtomicU64::new(UNMAPPED) }; N];
static INTERFACE: [AtomicU8; 8] = [const { AtomicU8::new(0) }; 8];

fn default_affinity(cpu: usize) -> u64 {
    ((cpu as u64 / 16) << 8) | (cpu as u64 % 16)
}

/// 已安装的 DT 顺序优先。仅在无 DT 的默认 virt 上按中断控制器界定探测范围，
/// 避免单核或小机器仍向所有 8/32 个逻辑槽发起 CPU_ON。此值不是在线位图。
///
/// # Safety
/// 主核已初始化 GIC，默认 virt 的分发器及 GICR 整段已映射，尚未发起 CPU_ON。
pub(crate) unsafe fn cpu_count() -> usize {
    let count = usize::from(COUNT.load(Ordering::Acquire));
    if count != 0 { return count; }
    if crate::alt_board() || crate::high_mmio() { return 1; }
    if !is_v3() {
        let interfaces = ((mmio::read(dist_base() + GICD_TYPER) >> 5) & 7) + 1;
        return (interfaces as usize).min(N);
    }
    // 保留已知紧凑映射的快速 SGI 路径；没有 DT 时若硬件帧顺序或步长不同，
    // 则用实读的亲和号安装完整映射，绝不将帧序号直接当作物理目标。
    let mut targets = [0u64; N];
    let mut n = 0;
    let mut frame = 0;
    let mut compact = true;
    while n < N && frame < crate::GICR_SIZE / GICR_STRIDE {
        let typer = mmio::read_u64(KERNEL_VA_BASE + GICR_BASE + frame * GICR_STRIDE + TYPER);
        targets[n] = typer_affinity(typer);
        compact &= frame == n && targets[n] == default_affinity(n);
        n += 1;
        if typer & (1 << 4) != 0 { break; }
        frame += if typer & 2 != 0 { 2 } else { 1 };
    }
    if !compact && !install_cpu_targets(&targets[..n]) { return 1; }
    n.max(1)
}

pub(crate) fn target_mpidr(cpu: usize) -> Option<u64> {
    if COUNT.load(Ordering::Acquire) == 0 {
        return (cpu < N).then(|| default_affinity(cpu));
    }
    let word = ROUTES.get(cpu)?.load(Ordering::Relaxed);
    (word != UNMAPPED).then_some(word & AFF)
}

pub(super) fn redist_slot(cpu: usize) -> usize {
    if COUNT.load(Ordering::Acquire) == 0 {
        return cpu;
    }
    let word = ROUTES[cpu].load(Ordering::Relaxed);
    debug_assert_ne!(word, UNMAPPED);
    (word >> 56) as usize
}

// GICR_TYPER.Affinity_Value 用四个紧邻字节；MPIDR 的 Aff3 却在 [39:32]。
fn typer_affinity(typer: u64) -> u64 {
    ((typer >> 32) & 0xff_ffff) | ((typer >> 24) & 0xff_0000_0000)
}

/// 只在默认 virt 平台、引导核已完成 GIC 初始化、未发 CPU_ON 的窗口内调用。
/// 一次性发布；不匹配的 GICR 只剔除该核，绝不把剩余核重新压成连续低位。
///
/// # Safety
/// 必须已映射 GIC 的整段 MMIO，且无并发初始化、SGI 或重配置。
pub unsafe fn install_cpu_targets(mpidrs: &[u64]) -> bool {
    if mpidrs.is_empty()
        || mpidrs.len() > N
        || crate::alt_board()
        || crate::high_mmio()
        || COUNT.load(Ordering::Acquire) != 0
    {
        return false;
    }
    let mut words = [UNMAPPED; N];
    let boot: u64;
    core::arch::asm!("mrs {}, mpidr_el1", out(reg) boot, options(nostack, nomem, preserves_flags));
    if boot & AFF != mpidrs[0] & AFF {
        return false;
    }
    for (cpu, &mpidr) in mpidrs.iter().enumerate() {
        if mpidrs[..cpu].iter().any(|&p| p & AFF == mpidr & AFF) {
            return false;
        }
    }
    if is_v3() {
        let mut frame = 0;
        while frame < crate::GICR_SIZE / GICR_STRIDE {
            let typer = mmio::read_u64(KERNEL_VA_BASE + GICR_BASE + frame * GICR_STRIDE + TYPER);
            let aff = typer_affinity(typer);
            // 无 RSS 时 SGI 对每簇仅有 16 个目的位，避免 Aff0 截断后错投。
            if aff & 0xff < 16 {
                if let Some(i) = mpidrs.iter().position(|&p| p & AFF == aff) {
                    if words[i] != UNMAPPED {
                        return false;
                    }
                    words[i] = aff | ((frame as u64) << 56);
                }
            }
            if typer & (1 << 4) != 0 {
                break;
            } // Last
            frame += if typer & 2 != 0 { 2 } else { 1 }; // VLPIS
        }
        // 启动核的 redistributor 已初始化，禁止把它换到另一帧。
        if words[0] != boot & AFF {
            return false;
        }
    } else {
        if mpidrs.len() > 8 {
            return false;
        }
        for (word, &mpidr) in words.iter_mut().zip(mpidrs) {
            *word = mpidr & AFF;
        }
        let own = mmio::read_u8(dist_base() + GICD_ITARGETSR);
        if !own.is_power_of_two() && mpidrs.len() > 1 {
            return false;
        }
        INTERFACE[0].store(own.max(1), Ordering::Relaxed);
    }
    for (slot, word) in ROUTES.iter().zip(words) {
        slot.store(word, Ordering::Relaxed);
    }
    COUNT.store(mpidrs.len() as u8, Ordering::Release);
    true
}

/// 在本核 bank 可见且 HB2 尚未发布时记录接口号；GICv2 的 ITARGETSR0 为只读本核掩码。
pub(super) unsafe fn note_local_interface() {
    if COUNT.load(Ordering::Acquire) != 0 && !is_v3() {
        let cpu = crate::smp::cpu_id();
        let own = mmio::read_u8(dist_base() + GICD_ITARGETSR);
        assert!(own.is_power_of_two(), "invalid local GICv2 target");
        INTERFACE[cpu].store(own, Ordering::Release);
    }
}

pub(super) fn v2_targets(mut mask: u8) -> u8 {
    if COUNT.load(Ordering::Acquire) == 0 {
        return mask;
    }
    let mut targets = 0;
    while mask != 0 {
        let i = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        targets |= INTERFACE[i].load(Ordering::Acquire);
    }
    targets
}

/// 单目标只读一条路由；广播按 Aff3:Aff2:Aff1 聚合，不按逻辑槽切 16 位块。
pub(super) unsafe fn send_v3(id: u8, mut list: u32) {
    if list == 0 {
        return;
    }
    let irq = u64::from(id & 0xf) << 24;
    core::arch::asm!("dsb ishst", options(nostack, preserves_flags));
    if COUNT.load(Ordering::Acquire) == 0 {
        for cluster in 0..2 {
            let targets = (list >> (cluster * 16)) & 0xffff;
            if targets != 0 {
                icc_sgi1r_write(irq | ((cluster as u64) << 16) | u64::from(targets));
            }
        }
    } else {
        while list != 0 {
            let first = list.trailing_zeros() as usize;
            list &= list - 1;
            let Some(aff) = target_mpidr(first) else {
                continue;
            };
            let mut targets = 1u64 << (aff & 15);
            let mut remaining = list;
            while remaining != 0 {
                let cpu = remaining.trailing_zeros() as usize;
                remaining &= remaining - 1;
                if let Some(other) = target_mpidr(cpu) {
                    if other >> 8 == aff >> 8 {
                        targets |= 1u64 << (other & 15);
                        list &= !(1 << cpu);
                    }
                }
            }
            let group =
                ((aff & 0xff00) << 8) | ((aff & 0xff0000) << 16) | ((aff & 0xff_0000_0000) << 16);
            icc_sgi1r_write(irq | group | targets);
        }
    }
    core::arch::asm!("isb", options(nostack, preserves_flags));
}
