//! Wave 0 W0-8a：硬件 PAN（ARMv8.1+ `PSTATE.PAN` / `SCTLR_EL1.SPAN=0`）与 `extable` 容错 `uaccess`。
//!
//! 两道硬件级安全防线：
//! 1. **硬件 PAN（Privileged Access Never）**：在支持 `ID_AA64MMFR1_EL1.PAN >= 1` 的
//!    CPU（Apple Silicon HVF / ARMv8.1+ 真机）上，`enable_pan()` 清除 `SCTLR_EL1.SPAN`
//!    并立即置 `PSTATE.PAN = 1`。此后 EL1 任何意外解引用 EL0 页的行为将直接触发硬件权限
//!    异常；唯有显式经由 [`PanGuard`] / [`copy_from_user`] / [`copy_to_user`] 的受控窗口
//!    才短暂执行 `msr pan, #0` 并在退出时确定性恢复 `msr pan, #1`。ARMv8.0（QEMU TCG
//!    cortex-a72）自动探测降级为无操作。
//! 2. **异常修复表（`extable`）**：`uaccess_copy_raw` 的每次用户内存装载/存储指令均导出
//!    精确 PC 锚点（`__uaccess_load8_pc` / `__uaccess_store8_pc` / `__uaccess_load1_pc` /
//!    `__uaccess_store1_pc`）；`trap::exception_sync` 捕获 `EC_DABORT_CURRENT` 时经
//!    [`extable_lookup`] 命中即把 `tf.elr` 重定向至 `__uaccess_fixup_pc`，返回剩余字节数
//!    `> 0`，上层转成 `-EFAULT` 而不致整机 halt。

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicU8, Ordering};

/// 探测本 CPU 是否支持 ARMv8.5-RNG（`ID_AA64ISAR0_EL1.RNDR` bits[63:60] >= 1）；
/// 支持则读取真硬件随机数寄存器 `RNDR`（`s3_3_c2_c4_0`），有效（NZCV.Z == 0）时返回
/// `Some(u64)`；ARMv8.0/无硬件熵源 CPU 安全返回 `None`（零 UNDEFINED 陷阱）。
pub fn try_rndr() -> Option<u64> {
    let isar0: u64;
    // SAFETY: 只读 CPU 特性寄存器，EL1 无副作用。
    unsafe { asm!("mrs {}, id_aa64isar0_el1", out(reg) isar0, options(nostack, preserves_flags)) };
    if ((isar0 >> 60) & 0xF) == 0 {
        return None;
    }
    let val: u64;
    let ok: u64;
    // SAFETY: 经 CPUID 门控确认硬件实现 RNDR；mrs s3_3_c2_c4_0 在有效时清 Z 标志。
    unsafe {
        asm!(
            "mrs {val}, s3_3_c2_c4_0",
            "cset {ok}, ne",
            val = out(reg) val,
            ok = out(reg) ok,
            options(nostack),
        );
    }
    if ok != 0 { Some(val) } else { None }
}

/// PAN 硬件支持探测缓存：0=未探测、1=不支持（ARMv8.0）、2=支持（ARMv8.1+）。
static PAN_STATE: AtomicU8 = AtomicU8::new(0);

/// 探测本 CPU 是否实现 ARMv8.1-PAN（`ID_AA64MMFR1_EL1.PAN` bits[23:20] >= 1）。
#[inline]
pub fn pan_supported() -> bool {
    let s = PAN_STATE.load(Ordering::Relaxed);
    if s != 0 {
        return s == 2;
    }
    let mmfr1: u64;
    // SAFETY: 只读 CPU 特性寄存器，EL1 可无副作用访问。
    unsafe { asm!("mrs {}, id_aa64mmfr1_el1", out(reg) mmfr1, options(nostack, preserves_flags)) };
    let ok = ((mmfr1 >> 20) & 0xF) != 0;
    PAN_STATE.store(if ok { 2 } else { 1 }, Ordering::Relaxed);
    ok
}

/// 本核启用硬件 PAN：清除 `SCTLR_EL1.SPAN`（bit 23 = 0，使每次进入 EL1 异常自动置
/// `PSTATE.PAN=1`）并立即置位 `PSTATE.PAN=1`。ARMv8.0 CPU 上为安全 no-op。
///
/// 须在主核 `ktest` 完成后、`smp_bringup` 之前及副核 `secondary_main` 入口各调一次。
pub fn enable_pan() {
    if !pan_supported() {
        return;
    }
    // SAFETY: 仅在 `pan_supported()` 为真（`ID_AA64MMFR1_EL1.PAN >= 1`）时执行
    // `SCTLR_EL1.SPAN=0` 与 `msr pan, #1`；EL1 特权语境。
    unsafe {
        let mut sctlr: u64;
        asm!("mrs {}, sctlr_el1", out(reg) sctlr, options(nostack, preserves_flags));
        sctlr &= !(1u64 << 23); // SPAN = 0：入 EL1 异常硬件自动置 PAN=1
        asm!(
            "msr sctlr_el1, {0}",
            "isb",
            ".arch armv8.2-a+pan",
            "msr pan, #1",
            ".arch armv8-a",
            "isb",
            in(reg) sctlr,
            options(nostack, preserves_flags),
        );
    }
}

/// RAII 临时撤 PAN 守卫（仅允许 `uaccess` 内部使用）：构造时 `msr pan, #0`，析构时
/// 恢复进入前的 PAN 状态（嵌套安全；支持在 PAN 未启用期与已启用期对称调用）。
pub struct PanGuard {
    restore_pan: bool,
}

impl PanGuard {
    #[inline]
    pub fn new() -> Self {
        if !pan_supported() {
            return Self { restore_pan: false };
        }
        let prev: u64;
        // SAFETY: `pan_supported()` 为真，读取当前 PAN 并在已置位时短暂清 0。
        unsafe {
            asm!(
                ".arch armv8.2-a+pan",
                "mrs {0}, pan",
                ".arch armv8-a",
                out(reg) prev,
                options(nostack, preserves_flags),
            );
        }
        let was_set = (prev & (1 << 22)) != 0;
        if was_set {
            // SAFETY: 同上；受控 uaccess 窗口。
            unsafe {
                asm!(
                    ".arch armv8.2-a+pan",
                    "msr pan, #0",
                    ".arch armv8-a",
                    "isb",
                    options(nostack, preserves_flags),
                );
            }
        }
        Self { restore_pan: was_set }
    }
}

impl Drop for PanGuard {
    #[inline]
    fn drop(&mut self) {
        if self.restore_pan {
            // SAFETY: 退出 uaccess 窗口，恢复 `PSTATE.PAN = 1`。
            unsafe {
                asm!(
                    ".arch armv8.2-a+pan",
                    "msr pan, #1",
                    ".arch armv8-a",
                    "isb",
                    options(nostack, preserves_flags),
                );
            }
        }
    }
}

global_asm!(
    ".section .text",
    ".balign 4",
    ".global uaccess_copy_raw",
    ".type uaccess_copy_raw, %function",
    // x0 = dst, x1 = src, x2 = len -> 返回 x0 = 未拷字节数（0 = 全成功，>0 = 缺页触发 fixup）
    "uaccess_copy_raw:",
    "    cbz x2, .Luaccess_done",
    // 8 字节对齐快路径（src | dst 低 3 位全 0 且 len >= 8）
    "    orr x3, x0, x1",
    "    tst x3, #7",
    "    b.ne .Luaccess_byte_loop",
    ".Luaccess_word_loop:",
    "    cmp x2, #8",
    "    b.lo .Luaccess_byte_loop",
    ".global __uaccess_load8_pc",
    "__uaccess_load8_pc:",
    "    ldr x3, [x1], #8",
    ".global __uaccess_store8_pc",
    "__uaccess_store8_pc:",
    "    str x3, [x0], #8",
    "    sub x2, x2, #8",
    "    cbnz x2, .Luaccess_word_loop",
    "    b .Luaccess_done",
    ".Luaccess_byte_loop:",
    "    cbz x2, .Luaccess_done",
    ".global __uaccess_load1_pc",
    "__uaccess_load1_pc:",
    "    ldrb w3, [x1], #1",
    ".global __uaccess_store1_pc",
    "__uaccess_store1_pc:",
    "    strb w3, [x0], #1",
    "    sub x2, x2, #1",
    "    cbnz x2, .Luaccess_byte_loop",
    ".Luaccess_done:",
    "    mov x0, #0",
    "    ret",
    ".global __uaccess_fixup_pc",
    "__uaccess_fixup_pc:",
    "    mov x0, x2",
    "    ret",
);

extern "C" {
    fn uaccess_copy_raw(dst: *mut u8, src: *const u8, len: usize) -> usize;
    static __uaccess_load8_pc: u8;
    static __uaccess_store8_pc: u8;
    static __uaccess_load1_pc: u8;
    static __uaccess_store1_pc: u8;
    static __uaccess_fixup_pc: u8;
}

/// 异常修复表查询（`trap::exception_sync` `EC_DABORT_CURRENT` 专用）：
/// 若 `elr` 恰好命中 `uaccess_copy_raw` 的四条受控内存指令之一，返回 fixup 落点 PC；
/// 否则返回 `None`（走正常致命内核异常处理）。零分配、零锁、常驻只读。
#[inline]
pub fn extable_lookup(elr: u64) -> Option<u64> {
    let l8 = (&raw const __uaccess_load8_pc) as u64;
    let s8 = (&raw const __uaccess_store8_pc) as u64;
    let l1 = (&raw const __uaccess_load1_pc) as u64;
    let s1 = (&raw const __uaccess_store1_pc) as u64;
    if elr == l8 || elr == s8 || elr == l1 || elr == s1 {
        Some((&raw const __uaccess_fixup_pc) as u64)
    } else {
        None
    }
}

/// 受 PAN 守卫与 `extable` 容错保护的用户态读拷贝。
///
/// 返回 `true` = 全部 `dst.len()` 字节成功拷入；`false` = 拷贝期间触发同步数据异常并由
/// `extable` 安全兜底恢复（不致 EL1 停机）。
///
/// # Safety
/// `src` 须已完成上层地址空间/权限检查（或明确用于测试 `extable` 容错恢复）。
#[inline]
pub unsafe fn copy_from_user(dst: &mut [u8], src: usize) -> bool {
    if dst.is_empty() {
        return true;
    }
    let _pan = PanGuard::new();
    // SAFETY: 汇编例程自带 extable 容错，任何同步 D-abort 均返回非零剩余长度。
    unsafe { uaccess_copy_raw(dst.as_mut_ptr(), src as *const u8, dst.len()) == 0 }
}

/// 受 PAN 守卫与 `extable` 容错保护的用户态写拷贝。
///
/// 返回 `true` = 全部 `src.len()` 字节成功写出；`false` = 触发同步数据异常并安全恢复。
///
/// # Safety
/// `dst` 须已完成上层地址空间/权限检查。
#[inline]
pub unsafe fn copy_to_user(dst: usize, src: &[u8]) -> bool {
    if src.is_empty() {
        return true;
    }
    let _pan = PanGuard::new();
    // SAFETY: 同 `copy_from_user`。
    unsafe { uaccess_copy_raw(dst as *mut u8, src.as_ptr(), src.len()) == 0 }
}
