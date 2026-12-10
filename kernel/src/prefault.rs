//! 系统调用入口的用户缓冲预缺页：内核替 EL0 调用方读写它地址空间里还没装进来的页之前，先把这次调用会用到的用户缓冲逐页过一遍——缺叶且落在调用方自己登记的按需供给区间里的页，走与 EL0 缺页探针同一条「武装、睡、被唤」的路供上，再进处理函数。
//!
//! 为什么要它在入口做：拷贝路径（`syscall::access_ok` 一族）对 EL0 调用方逐页走查当前 TTBR0，任一页缺叶即 -EFAULT，不替调用方缺页；拷贝路径的走查与拷贝必须在同一个页表锁窗里、发送与接收的拷贝段禁切换，所以那里不能睡。按需装载的进程里任何没被用户态自己碰过的页，第一次被内核读写都被拒——把一片 `.rodata` 里的字面量交给 `channel_send` 或 `write` 会以 -EFAULT 失败，调用方多半把它当成坏指针。终端打开要靠用户态先触页的绕法，根因就在这里。
//!
//! 边界：只对 EL0 调用方；只对调用方自己的地址空间（当前 TTBR0）；只对已登记的按需供给区间——区间外的地址是真没映射还是权限不符，照旧 -EFAULT，不替它凭空造页；急装进程没有按需区间，一次锁外快查即返，行为零变化；pager 供页三号（0x21/0x23/0x24）结构性排除——调用方若自己就是 pager，等自己供页是死等，它的缓冲缺叶照旧 -EFAULT（响，不挂）。拷贝路径本身的语义不变：到这里还缺叶或权限不符，处理函数照旧 -EFAULT。
//!
//! 锁形：入口预缺页在按类取锁之前跑，零 KL 持有；睡的是全谱锁窗内槽键（与 EL0 缺页探针同一把锁、同一池、同一个看门狗）。唯一的例外是 [`peek_u64`]：读长度字时在零 KL 持有态下短持本 AS 的 PT 锁（SVC 入口 DAIF 全屏蔽、窗内不等任何锁，与持 KL 等同 AS PT 的写者只是先后关系）。
//!
//! 短路：任一操作数供不上（区间外、权限不符、看门狗到时、重试帽尽）即停——处理函数必在同一操作数上按原语义拒，余下操作数不必再供；pager 不来时一次调用至多等一个看门狗时限，不是每个操作数各等一轮。
//!
//! 长度取自调用方的几号：`vmo_read`/`vmo_write` 的预缺页长度夹到目标 VMO 的剩余容量（钩子里只读查一次句柄；坏句柄不供页）——一次坏调用不能让内核按调用方声明的全长把整个按需区间经 pager 逐页供上；其余号的长度都有处理函数同源的常量上界。
//!
//! 睡死了看得见：pager 不来时任务睡到看门狗时限，`dpg::supply_or_wait` 打一行点名任务、地址与系统调用号，然后照常进处理函数、拷贝路径拒 -EFAULT。
//!
//! 开关 `opt/berry/noprefault`（只在 ktest 靴认，生产靴带了键打一行指路并照常预缺页）：给「同一份二进制、只去掉修复」的突变体对照用；值的长短选形——1 字节全关，2 字节只供读方向的缓冲，3 字节只供写方向的缓冲。

use berry_hal_aarch64 as hal;
use berry_safeck::{SCHED_ATTR_MAX, SCHED_ATTR_SIZE};
use core::sync::atomic::{AtomicU8, Ordering};

/// 预缺页开关：0 = 在位；1 = 全关；2 = 只供读方向的缓冲；3 = 只供写方向的缓冲。
static GATE: AtomicU8 = AtomicU8::new(0);

/// boot 期按 fw_cfg 键置开关（`main.rs`）。
pub(crate) fn set_gate(g: u8) {
    GATE.store(g, Ordering::Relaxed);
}

/// 一个用户缓冲操作数：起点、字节数、内核对它是写（`true`）还是读。
#[derive(Clone, Copy)]
struct Op {
    ptr: u64,
    len: u64,
    write: bool,
}

const OP0: Op = Op { ptr: 0, len: 0, write: false };

/// 注册入口钩子（`syscall::install` 调，先于首个用户任务）。
pub(crate) fn install() {
    hal::set_svc_entry_hook(entry);
}

/// 入口钩子本体：HAL 派发在按类取锁之前调，零 KL 持有。
fn entry(tf: &mut hal::trap::TrapFrame) {
    let r = &tf.regs;
    // 只对 EL0 调用方（SPSR[3:2] = 异常时 EL，EL0 = 0b00）；ktest 与常驻内核服务不变。
    if (tf.spsr >> 2) & 0x3 != 0 {
        return;
    }
    let nr = r[0];
    // pager 供页三号结构性排除：调用方自己可能是 pager，等自己供页是死等。
    if nr == 0x21 || nr == 0x23 || nr == 0x24 {
        return;
    }
    if GATE.load(Ordering::Relaxed) == 1 {
        return;
    }
    // 锁外快查：没有按需区间登记的地址空间（急装进程）一次原子读即返。
    if crate::vmar::demand_root(hal::current_asid()).is_none() {
        return;
    }
    let mut ops = [OP0; 6];
    let n = static_ops(nr as usize, r, tf, &mut ops);
    for op in &ops[..n] {
        // 任一操作数供不上即停：处理函数必在同一操作数上拒，余下操作数不必再供（也不必再等看门狗）。
        if !span(op.ptr, op.len, op.write, nr) {
            return;
        }
    }
    // 长度取自用户内存的几号：先把装长度字的页供上，读出来，再供余下的段。
    use crate::syscall::*;
    match nr as usize {
        NR_CHANNEL_RECV => recv_ops(r, nr),
        NR_SCHED_SETATTR => {
            if span(r[2], 4, false, nr) {
                if let Some(size) = peek_u64(r[2], 4) {
                    let size = size as u32 as u64;
                    if (SCHED_ATTR_SIZE as u64..=SCHED_ATTR_MAX as u64).contains(&size) {
                        span(r[2], size, false, nr);
                    }
                }
            }
        }
        NR_SCHED_GETATTR => {
            if span(r[2], 4, false, nr) {
                if let Some(size) = peek_u64(r[2], 4) {
                    let size = size as u32 as u64;
                    if (SCHED_ATTR_SIZE as u64..=SCHED_ATTR_MAX as u64).contains(&size) {
                        span(r[2], size, true, nr);
                    }
                }
            }
        }
        NR_CBOX_DRAIN => {
            // `out` 槽先写；`buf` 只在调用方容量装得下存量时才被写，写多少取黑匣子当前的存量字节数。
            if span(r[3], 4, true, nr) && r[2] <= u32::MAX as u64 && r[2] != 0 {
                let need = crate::cbox::drain_bytes_needed();
                if r[2] >= need as u64 {
                    span(r[1], need as u64, true, nr);
                }
            }
        }
        _ => {}
    }
}

/// `channel_recv(ch, bytes, *nbytes, handles, *nhandles)`：两个容量槽先读后写，载荷与句柄数组按内核可能写的上界供——载荷至多 `CHAN_MSG_MAX` 字节、句柄至多 `CHAN_HND_MAX` 个，都夹在调用方声明的容量之内。
fn recv_ops(r: &[u64; 31], nr: u64) {
    if !span(r[3], 8, false, nr) || !span(r[5], 8, false, nr) {
        return;
    }
    let (Some(cap_bytes), Some(cap_hnd)) = (peek_u64(r[3], 8), peek_u64(r[5], 8)) else {
        return;
    };
    let nb = cap_bytes.min(berry_chanface::CHAN_MSG_MAX as u64);
    let nh = cap_hnd.min(berry_chanface::CHAN_HND_MAX as u64) * 4;
    if span(r[2], nb, true, nr) {
        span(r[4], nh, true, nr);
    }
}

/// `vmo_read`/`vmo_write` 预缺页的字节数：夹到目标 VMO 自 `off` 起的剩余容量（处理函数越过 VMO 尾的块本就报错、一个字节不写）；句柄查不到（坏句柄、权利不符）返 `None`——处理函数会在碰缓冲之前拒，不供页。只读查一次调用方的表（EL0 调用方的表 = 任务标签所指的进程表）；表读与处理函数同锁（TABLE 类 = KL 全谱窗，短持即放）——SMP 下同进程的他核线程可能正在关槽，窗外读槽指针会撞上已释放的对象。
fn vmo_span_len(tf: &hal::trap::TrapFrame, nr: usize, h: u64, off: u64, len: u64) -> Option<u64> {
    use crate::handle::{ObjType, RIGHT_READ, RIGHT_WRITE};
    let t = crate::syscall::caller_table(tf).ok()?;
    let need = if nr == crate::syscall::NR_VMO_WRITE { RIGHT_WRITE } else { RIGHT_READ };
    let _kl = hal::kern_lock::klock_enter_irqsave();
    let vmo = t.get(h as u32, ObjType::Vmo, need).ok()?.0.as_vmo()?;
    let rest = (vmo.size() as u64).saturating_sub(off);
    Some(len.min(rest))
}

/// 只看寄存器就能定下的操作数表（方向、长度、所在寄存器与处理函数里的用法逐号对齐；长度为 0 的段自然跳过）。返回写入 `ops` 的条数。`vmo_read`/`vmo_write` 两号的长度另经 [`vmo_span_len`] 夹取（要查一次句柄）。
fn static_ops(nr: usize, r: &[u64; 31], tf: &hal::trap::TrapFrame, ops: &mut [Op; 6]) -> usize {
    use crate::syscall::*;
    let mut n = 0;
    let mut put = |ptr: u64, len: u64, write: bool| {
        if n < ops.len() {
            ops[n] = Op { ptr, len, write };
            n += 1;
        }
    };
    let (a1, a2, a3, a4, a5, a6) = (r[1], r[2], r[3], r[4], r[5], r[6]);
    match nr {
        // 出参句柄槽（4 字节——handle 出参宽度）。
        NR_HANDLE_DUPLICATE | NR_HANDLE_REPLACE => put(a3, 4, true),
        NR_OBJECT_WAIT_ONE => put(a4, 8, true),
        NR_OBJECT_WAIT_MANY => {
            let k = a3;
            if (1..=WAIT_MANY_MAX as u64).contains(&k) {
                put(a1, k * 4, false);
                put(a2, k * 8, false);
                put(a5, 8, true);
                put(a6, 8, true);
            }
        }
        NR_VMO_CREATE => put(a3, 4, true),
        NR_VMO_READ => {
            if let Some(len) = vmo_span_len(tf, nr, a1, a3, a4) {
                put(a2, len, true);
            }
        }
        NR_VMO_WRITE => {
            if let Some(len) = vmo_span_len(tf, nr, a1, a3, a4) {
                put(a2, len, false);
            }
        }
        NR_VMO_GET_SIZE => put(a2, 8, true),
        NR_VMO_GET_PHYS => put(a3, 8, true),
        // `*vaddr` 进出各一次（进 = 请求基址，出 = 实际基址）。
        NR_VMAR_MAP => put(a4, 8, true),
        NR_VMAR_ALLOCATE => {
            put(a3, 8, true);
            put(a5, 4, true);
        }
        NR_PROCESS_CREATE => {
            put(a3, 4, true);
            put(a4, 4, true);
        }
        NR_PROCESS_START => {
            if a6 != 0 {
                put(a6, 32, false);
            }
        }
        NR_THREAD_CREATE => put(a3, 4, true),
        NR_PROCESS_GET_EXIT_CODE => put(a2, 4, true),
        NR_PROCESS_SUSPEND => put(a3, 4, true),
        NR_SCHED_UTIL_SNAPSHOT => {
            if a2 >= berry_sched::UTIL_NR_CPU as u64 {
                put(a1, (berry_sched::UTIL_NR_CPU * 4) as u64, true);
            }
        }
        NR_CHANNEL_CREATE => {
            put(a2, 4, true);
            put(a3, 4, true);
        }
        NR_CHANNEL_SEND => {
            if berry_chanface::send_args_legal(a3 as usize, a5 as usize) {
                put(a4, a5 * 4, false);
                put(a2, a3, false);
            }
        }
        NR_EVENT_CREATE => put(a2, 4, true),
        NR_CHANNEL_RECV_N => {
            if berry_chanface::recv_n_k_legal(a3 as usize) {
                put(a2, a3 * berry_chanface::RECV_N_SLOT_STRIDE as u64, true);
                put(a4, 8, true);
            }
        }
        NR_CLOCK_READ => put(a2, 8, true),
        NR_SIGNAL_TAKE => put(a1, 8, true),
        // 0x83 policy_bind：COMMIT/SHADOW_COMMIT（p1 = 表指针、p2 = 条目数）读整表；STATUS 写一至三个 u64 出参（0 = 跳过）。
        0x83 => match a2 {
            1 | 6 => {
                if a4 <= POLICY_TBL_MAX as u64 {
                    put(a3, a4 * 16, false);
                }
            }
            2 => {
                put(a3, 8, true);
                if a4 != 0 {
                    put(a4, 8, true);
                }
                if a5 != 0 {
                    put(a5, 8, true);
                }
            }
            _ => {}
        },
        // 0x84 telemetry_open（op = x1、ptr = x2、len = x3）：处理函数可能写回的上界由 op 与调用方 len 共同定（单源在 syscall 侧）。
        0x84 => {
            if let Some(n) = telemetry_out_len(a1, a3) {
                put(a2, n as u64, true);
            }
        }
        _ => {}
    }
    n
}

/// 一段缓冲逐页过一遍。返回 `false` = 这段里有页不归预缺页管（区间外、权限不符、看门狗到时、重试帽尽），处理函数会按原语义拒——调用方据此停住，不再供余下操作数。
fn span(ptr: u64, len: u64, write: bool, nr: u64) -> bool {
    if len == 0 {
        return true;
    }
    let g = GATE.load(Ordering::Relaxed);
    if (g == 2 && write) || (g == 3 && !write) {
        return true;
    }
    // 值域（空页下界、用户 VA 上界、回卷）与拷贝路径同一把尺；不合的留给处理函数拒。
    if !berry_aokface::el0_span_ok(ptr, len) {
        return false;
    }
    let l1 = hal::current_ttbr0_pa();
    for va in berry_aokface::span_pages(ptr, len) {
        // 锁外快查只当提示：叶在且准入就跳过；叶在而权限不符不替它造页。
        if let Some(desc) = crate::vmar::walk_leaf(l1, va as usize) {
            if berry_aokface::leaf_admits(desc, write) {
                continue;
            }
            return false;
        }
        // 缺叶：供给链（区间外即返，不造页；供上后处理函数的走查与拷贝照旧在同一页表锁窗里）。
        if !crate::dpg::supply_or_wait(va as usize, nr) {
            return false;
        }
    }
    true
}

/// 读调用方的一个小端整数（宽度 1、2、4、8 字节）——调用方须先把这一段供上（[`span`] 返回真）。走查与读同在一个页表锁窗里（判例 §A113 同窗铁律）；走查不过返回 `None`。
fn peek_u64(ptr: u64, width: u64) -> Option<u64> {
    // 读者例外（vmar.rs `PT_LOCKS` 注）：SVC 入口 DAIF 全屏蔽、零 KL 持有，短持本 AS PT 锁做同窗界检与读；持有者不等锁，无反转面。
    let _pt = crate::vmar::pt_lock_current();
    if !crate::syscall::user_span_readable(ptr, width) {
        return None;
    }
    let mut buf = [0u8; 8];
    let w = width as usize;
    // SAFETY: 经 PAN + extable 容错读用户故障指令/槽，容忍非对齐与竞态撤页。
    if !unsafe { berry_hal_aarch64::uaccess::copy_from_user(&mut buf[..w], ptr as usize) } {
        return None;
    }
    let mut v = 0u64;
    for i in 0..w {
        v |= (buf[i] as u64) << (8 * i);
    }
    Some(v)
}
