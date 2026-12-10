//! berry-chanface —— channel 队列资格判与容量门纯函数面（W3-Q9）。
//!
//! **动机**：channel 的资格判与容量门语义（IPC设计 §2 非阻塞有界队列：
//! send 满拒 -EBUSY / recv 空返 -EAGAIN / 参数超限 -EINVAL / recv 容量
//! 不足 -EINVAL 保消息原样）此前散在 `kernel/src/channel.rs`（queue_full/
//! has_message 谓词裸式 + CHAN_* 界常量）与 `kernel/src/syscall.rs`
//! （send 参数上限裸判 + 数组内重复值两两比 + recv 容量门裸判）里——
//! host 测不可达（kernel 依赖 HAL global_asm，只 aarch64-unknown-none
//! 可编），ktest 只覆盖 boot 相。判定律的回归面（边界值、单调性、派生位
//! 键律）需要一张 host 可测的**钉板**：本 crate 把界常量与判据抽成纯
//! 函数 + 表驱动测试，`kernel` 侧消费同一函数（零第二实现——抽离即唯一
//! 事实源，非镜像；hdlface encode/decode 同款纪律）。
//!
//! 抽离面（与 kernel 侧逐字对齐，改这里的语义 = 改 kernel 行为）：
//! - [`CHAN_MSG_MAX`]/[`CHAN_HND_MAX`]/[`CHAN_DEPTH`]：界常量单源
//!   （自 channel.rs 迁此，kernel `pub use` re-export——ABI §8.3
//!   send/recv 数组界 + IPC设计 §2 有界深度）。
//! - [`send_args_legal`]：send 参数上限律（nbytes ≤ MSG_MAX 且
//!   nhandles ≤ HND_MAX——超限 -EINVAL，no-panic 前置）。
//! - [`handles_distinct`]：随行 handle 数组内无重复判（重复值先 take 会
//!   作废后值、回滚也换值——原子序「任一步失败 = 调用者表零变化」的
//!   前置预检，违者 -EINVAL）。
//! - [`queue_admits`]/[`queue_full_of`]：容量门（len < DEPTH 可入队；
//!   满 = send -EBUSY 来源 + WRITABLE 派生位判）。
//! - [`queue_readable`]：READABLE 信号状态律（len > 0 = 有消息可收）。
//! - [`recv_capacity_legal`]：recv 容量门（msg 字节/handle 数 ≤ 调用方
//!   容量——不足 -EINVAL 且消息保原样，ABI §8.3 注记）。
//! - [`wait_signal_of`]：4-2 内核派生位映射（READABLE=本端队列非空 /
//!   WRITABLE=对端队列未满——判据单源，wait 面与 fastpath 检查链共用）。
//!
//! 与冻结面的关系：syscall ABI 零触碰（错误码与参数序不变——错误码映射
//! 留在 syscall 调用点，本面只供判据）；`ChannelEnd` 的队列机械
//! （Vec/push/pop/互钉/冻结属主 retain 配平）不在此 crate（有状态面留
//! kernel——本面只钉「值域判据」的判定律，不钉「队列怎么动」的机械）。
//!
//! 与 berry-wqmatch 的域界（W3-Q2 定谳）：wake 谓词与单等待者 fastpath
//! 资格判在 wqmatch（键门 + 信号相交）；本 crate 只钉**队列侧**判据
//! （界常量 + 容量门 + 派生位判）——两 crate 域不重叠。
//!
//! 对端关闭终局律（ipc-core 首刀，`peerwait` 模块）：通道等待面的
//! `PEER_CLOSED` 位掩码投影、终局满足判（只等 `READABLE` 的也醒）、
//! `wait_many` 最前命中与终局唤醒掩码住本 crate（队列侧派生位的判定律）；
//! 位的**值**单源在 berry-evface（本 crate 唯一依赖）。内核接线
//! （`signal_state` / 重验循环 / `endpoint_edge` 唤醒）留下一刀，见模块注。

#![cfg_attr(not(test), no_std)]

// Lock Model #62 Wave 2A：无全局锁通道双端终局原子仲裁协议（Dekker SeqCst + 规范端 CAS）。
mod endgame;
// W3-Q49：冻结面配对判与队列序守卫（mark/clear 资格 + push/pop/push_front
// 不变量）——owner 以 id 代（NonNull 纯投影，物理 retain/release 留壳
// kernel），与既有容量门（W3-Q9）同 crate 分模块（hdlface lifecycle 同款）。
mod freeze;
// ipc-core 首刀：对端关闭终局律（PEER_CLOSED 位掩码投影 + 终局满足判 +
// wait_many 最前命中 + 终局唤醒掩码 + 对端存活性证书）。
mod peerwait;
// W3-Q97：批量 recv（channel_recv_n）纯函数面——批量窗资格与界判定律
// （机会五 02 号 IPC 审计：排空式批量 recv ABI，add-only 新号）。
mod recvn;
// W3-Q95：定容环形队列机械（02 号机会三刀 a——Vec remove(0)/insert(0)
// 的 O(n) memmove 换 O(1) 环形槽步进；序语义与 Vec FIFO 逐位等价）。
mod ring;
// 成环通道对的回收（在途计数 + 钩子放宽 + DEAD 队列即排 + 无主端点标记
// 清扫）的 host 模型：先于内核移植，钉「不死不漏、账平、栈深恒定」。
#[cfg(test)]
mod cyclegc;

pub use endgame::EndgameCoord;

pub use freeze::{
    clear_frozen_ok, frozen_pair_sound, mark_frozen_ok, pop_ok, push_front_ok, push_ok,
};
pub use peerwait::{
    chan_signals_of, chan_wait_satisfied, first_satisfied, peer_open_of, PEER_CLOSED_WAKE_ALL,
};
pub use recvn::{
    recv_n_k_legal, recv_n_slot_legal, recv_n_wake_needed, RECV_N_MAX, RECV_N_SLOT_STRIDE,
};

pub use ring::{ring_advance, ring_next_head, ring_ok, ring_slot_of, ring_tail_of};

// ---- 界常量（单源：自 kernel/src/channel.rs 迁此，kernel re-export；
// 改值 = ABI 事故，host test 字面值钉板先红）----

/// 单条消息 inline 字节上限（IPC设计 §2：内联载荷 ≤256B；更大走共享 VMO）。
pub const CHAN_MSG_MAX: usize = 256;
/// 单条消息随行 handle 上限（ABI §8.3 send/recv 数组界）。T-1：4→6——
/// berry-exec env 块 gift 扩至 6 位；A2-3：6→8——bsh arm 三 extras
/// （rootfs/fs/netd 端）+ base 2 + T-1 自描述对 2 = env 块 7 位（首跑实抓：
/// nhandles=7 > 6 → send -EINVAL → spawn 链 trap 自陷 svcmgr）；libc
/// `io.rs` 收窗与 ktest H3 超限样本同步 8/9 口径。
pub const CHAN_HND_MAX: usize = 8;
/// 每端收件队列深度（有界性 = send -EBUSY 的来源）。
pub const CHAN_DEPTH: usize = 8;

/// send 参数上限律（no-panic 前置：先于一切指针解引用——`sys_channel_send`
/// 首检，超限 -EINVAL）。
///
/// 判据：`nbytes ≤ CHAN_MSG_MAX` 且 `nhandles ≤ CHAN_HND_MAX`。
#[inline]
pub fn send_args_legal(nbytes: usize, nhandles: usize) -> bool {
    nbytes <= CHAN_MSG_MAX && nhandles <= CHAN_HND_MAX
}

/// 随行 handle 数组前缀无重复判（send 全量预检的一环——两两比对律）。
///
/// 语义依据（`sys_channel_send` 原子序注）：重复值先 `take` 会作废后值，
/// 回滚也换值——「任一步失败 = 调用者表零变化」的原子承诺要求预检拒绝
/// 数组内重复（-EINVAL）。
#[inline]
pub fn handles_distinct(hvals: &[u32]) -> bool {
    for i in 0..hvals.len() {
        for j in 0..i {
            if hvals[j] == hvals[i] {
                return false;
            }
        }
    }
    true
}

/// 容量门（send 满检的过侧）：len < DEPTH → 可入队。
#[inline]
pub fn queue_admits(len: usize) -> bool {
    len < CHAN_DEPTH
}

/// 容量门满侧（send -EBUSY 来源 + WRITABLE 派生位判）：len ≥ DEPTH。
#[inline]
pub fn queue_full_of(len: usize) -> bool {
    len >= CHAN_DEPTH
}

/// READABLE 信号状态律（len > 0 = 有消息可收）。
#[inline]
pub fn queue_readable(len: usize) -> bool {
    len > 0
}

/// recv 容量门：消息载荷（nbytes/nhandles）≤ 调用方容量
/// （cap_bytes/cap_hnd）→ true；不足 → false（-EINVAL 且消息保原样——
/// `recv_rollback` 压回队首，FIFO 复原；ABI §8.3 注：v1 无「回写所需
/// 尺寸」面）。
#[inline]
pub fn recv_capacity_legal(nbytes: usize, nhandles: usize, cap_bytes: usize, cap_hnd: usize) -> bool {
    nbytes <= cap_bytes && nhandles <= cap_hnd
}

/// 4-2 内核派生位映射（wait 面 READABLE/WRITABLE 判据单源）：
/// 返回 `(readable, writable)`。
///
/// 键律（`sys_channel_send`/`sys_channel_recv` 唤醒点注）：A 的可读性
/// 由 A 自己的队列决定；A 的**可写性由对端 B 的队列决定**——send 压对端、
/// recv 腾对端，唤醒键 = 对端 ObjRef 地址。
///
/// 消费面实况（2026-12-07 巡检）：kernel 的 wait 面在 `sys_object_wait_one`
/// 的 `signal_state`（`kernel/src/syscall.rs`）里**内联同式**，不经本函数
/// ——本函数目前零 kernel 消费点，是这条键律的值域钉板；改语义要两处同改。
/// 另：满队 recv 腾位后的 WRITABLE 唤醒是按位群醒（`wake_matching`），没有
/// 单赢家语义——醒来者各自重验容量门，赢家数 = min(等待者数, 空位数)。
#[inline]
pub fn wait_signal_of(len_self: usize, len_peer: usize) -> (bool, bool) {
    (queue_readable(len_self), !queue_full_of(len_peer))
}

/// F1-3 内核派生位三元映射：`(readable, writable, peer_closed)`。
/// 对端已关闭时：`readable` 仍按本端残余消息判定（允许排空），`writable` 恒 `false`，
/// `peer_closed` 置 `true`。
///
/// 消费面实况（2026-12-07 巡检）：**预留位的值域律**——kernel 尚未派生
/// `PEER_CLOSED`（`signal_state` 的 Channel 臂只出 READABLE/WRITABLE，对端
/// 关闭也不唤醒任何等待者；幸存端等 READABLE 只能靠 deadline 自赎——
/// `kernel/src/channel.rs` 头注的 v1 缺口），`tools/abi.toml` 的 `[[signal]]`
/// 表也还没有这一项。接线归内核 wait 面；在那之前同步调用「对端关闭」这一
/// 到点路径在真机上不成立。
#[inline]
pub fn wait_signal_peer_state(
    len_self: usize,
    len_peer: usize,
    peer_open: bool,
) -> (bool, bool, bool) {
    (
        queue_readable(len_self),
        peer_open && !queue_full_of(len_peer),
        !peer_open,
    )
}

// ---- 表驱动测试（host 钉板——判据边界值/单调性/映射律逐条钉）----

#[cfg(test)]
mod tests {
    use super::*;

    // 界常量字面值钉死（ABI §8.3 冻结值——迁移后此即单源，漂移 = 编译红；
    // 字面值钉板保历史锚：MSG_MAX 256 / HND_MAX 8 / DEPTH 8）。
    #[test]
    fn frozen_constants() {
        assert_eq!(CHAN_MSG_MAX, 256);
        assert_eq!(CHAN_HND_MAX, 8);
        assert_eq!(CHAN_DEPTH, 8);
    }

    // send 参数上限律：边界值钉板（0/界值/界值+1 三点 + 表驱动抽查）。
    #[test]
    fn send_args_boundary() {
        assert!(send_args_legal(0, 0)); // 空消息合法（零载荷零令牌）
        assert!(send_args_legal(CHAN_MSG_MAX, CHAN_HND_MAX)); // 恰满界
        assert!(!send_args_legal(CHAN_MSG_MAX + 1, 0)); // 字节超限
        assert!(!send_args_legal(0, CHAN_HND_MAX + 1)); // 令牌超限
        assert!(!send_args_legal(usize::MAX, 0));
        assert!(!send_args_legal(0, usize::MAX));
        for &(nb, nh) in &[(0, 1), (1, 0), (128, 4), (255, 7), (256, 8)] {
            assert!(send_args_legal(nb, nh), "({nb},{nh}) 应过");
        }
        for &(nb, nh) in &[(257, 0), (0, 9), (257, 9), (usize::MAX, usize::MAX)] {
            assert!(!send_args_legal(nb, nh), "({nb},{nh}) 应拒");
        }
    }

    // 数组内重复判：表驱动（空/单/重复在头/尾/中间/全同/任意位）。
    #[test]
    fn distinct_table() {
        assert!(handles_distinct(&[])); // 空数组（nhandles=0 send 合法）
        assert!(handles_distinct(&[1]));
        assert!(handles_distinct(&[1, 2, 3, 4, 5, 6, 7, 8])); // 满额全异
        assert!(!handles_distinct(&[1, 1])); // 相邻重复
        assert!(!handles_distinct(&[1, 2, 1])); // 首尾重复
        assert!(!handles_distinct(&[1, 2, 3, 2])); // 中间重复
        assert!(!handles_distinct(&[5; 8])); // 全同
        assert!(!handles_distinct(&[9, 1, 2, 3, 4, 5, 6, 9])); // 任意位重复
    }

    // 容量门：len 0..=DEPTH+1 全扫描（单调性——过界即恒满）+ admits/full
    // 互补律（同 len 恒相反）。
    #[test]
    fn queue_gate_scan() {
        for len in 0..CHAN_DEPTH {
            assert!(queue_admits(len), "len={len} 应可入");
            assert!(!queue_full_of(len), "len={len} 不应满");
        }
        assert!(!queue_admits(CHAN_DEPTH));
        assert!(queue_full_of(CHAN_DEPTH));
        // 防御面：超深同样满（永不 panic、单调不回退）。
        assert!(queue_full_of(CHAN_DEPTH + 1));
        assert!(queue_full_of(usize::MAX));
        assert!(!queue_admits(usize::MAX));
    }

    // READABLE 律：空=非可读、非空=可读（1..=DEPTH 全过）。
    #[test]
    fn readable_scan() {
        assert!(!queue_readable(0));
        for len in 1..=CHAN_DEPTH {
            assert!(queue_readable(len), "len={len} 应可读");
        }
    }

    // recv 容量门：两轴独立 + 恰等过（表驱动）。
    #[test]
    fn recv_capacity_table() {
        assert!(recv_capacity_legal(256, 8, 256, 8)); // 恰等过
        assert!(recv_capacity_legal(0, 0, 0, 0)); // 空消息零容量合法
        assert!(recv_capacity_legal(128, 4, 256, 8)); // 过盈
        assert!(!recv_capacity_legal(257, 0, 256, 8)); // 字节轴不足
        assert!(!recv_capacity_legal(0, 9, 256, 8)); // handle 轴不足
        assert!(!recv_capacity_legal(1, 0, 0, 0)); // 消息非空容量零
        assert!(!recv_capacity_legal(usize::MAX, usize::MAX, 0, 0)); // 防御面
    }

    // 派生位映射律：A 读 A 队、A 写看对端（键律钉板）。
    #[test]
    fn wait_signal_mapping() {
        assert_eq!(wait_signal_of(0, 0), (false, true)); // 空对空
        assert_eq!(wait_signal_of(1, 0), (true, true)); // 本端有消息
        assert_eq!(wait_signal_of(0, CHAN_DEPTH), (false, false)); // 对端满
        assert_eq!(wait_signal_of(3, 3), (true, true)); // 双端中点
        assert_eq!(wait_signal_of(CHAN_DEPTH, CHAN_DEPTH), (true, false)); // 满读+对端满
        assert_eq!(wait_signal_of(CHAN_DEPTH, 0), (true, true)); // 满读+对端空
    }

    // WRITABLE 只看对端深度（与本端无关——键律独立轴钉板）。
    #[test]
    fn writable_only_peer() {
        assert!(wait_signal_of(0, 0).1); // 对端空 → 可写
        assert!(wait_signal_of(0, CHAN_DEPTH - 1).1); // 对端恰未满
        assert!(!wait_signal_of(0, CHAN_DEPTH).1); // 对端满 → 不可写
        assert!(!wait_signal_of(0, usize::MAX).1); // 防御面
        // 本端任意深度不改变 WRITABLE（只看对端）。
        for len in 0..=CHAN_DEPTH {
            assert!(wait_signal_of(len, 0).1, "len={len} 本端深度不影响 WRITABLE");
        }
    }

    // kernel 消费点对齐律：syscall.rs/channel.rs 的调用面与本 crate 判据
    // 逐字同式（改一侧不改另一侧 = 此测提醒对拍——hdlface/evface 同款）。
    // 注：wait 状态位一项 kernel 是内联同式、不经本 crate（见 wait_signal_of 注）。
    #[test]
    fn kernel_alignment_documented() {
        // sys_channel_send 首检 == send_args_legal；peer_end.queue_full()
        // == queue_full_of(len)；hvals 预检环 == handles_distinct；
        // recv 容量门 == recv_capacity_legal；wait 状态位 == wait_signal_of
        // （消费点清单见 lib.rs 模块注——此处钉互补/等价关系而非重复式）。
        assert_eq!(queue_admits(0), !queue_full_of(0));
        assert_eq!(send_args_legal(CHAN_MSG_MAX, CHAN_HND_MAX), true);
        assert_eq!(recv_capacity_legal(0, 0, 0, 0), true);
        assert_eq!(wait_signal_peer_state(2, 0, false), (true, false, true));
        assert_eq!(wait_signal_peer_state(0, 0, false), (false, false, true));
        assert_eq!(wait_signal_peer_state(1, 0, true), (true, true, false));
    }
    // ---- 对端关闭 × 满队列背压：对抗面（2026-12-07 巡检）----
    // 同步 RPC（channel_call）与内核 Port 在树里都还没落地（计划 W1-3），本 crate
    // 只有它们将来要吃的值域判据；下面钉的是这些判据在对端关闭与满队背压两处的边界。

    /// 与 berry-evface 的 SIGNAL_READABLE / SIGNAL_WRITABLE / SIGNAL_PEER_CLOSED 同值
    /// （ABI §8.2 冻结位：1<<0 / 1<<1；F1-3 预留位：1<<4）。
    const B_READABLE: u64 = 1 << 0;
    const B_WRITABLE: u64 = 1 << 1;
    const B_PEER_CLOSED: u64 = 1 << 4;

    /// 三元映射折成派生位掩码（kernel `signal_state` 的 Channel 臂同形）。
    fn bits_of(len_self: usize, len_peer: usize, peer_open: bool) -> u64 {
        let (r, w, c) = wait_signal_peer_state(len_self, len_peer, peer_open);
        (if r { B_READABLE } else { 0 }) | (if w { B_WRITABLE } else { 0 }) | (if c { B_PEER_CLOSED } else { 0 })
    }

    // 三元映射全域（本端 0..=DEPTH+2 × 对端 0..=DEPTH+2 × 开/关）：可读只看本端残余；
    // 开着时与二元映射逐位一致；关了恒不可写且与对端队列长度无关。
    #[test]
    fn peer_closed_triple_holds_over_full_domain() {
        for len_self in 0..=CHAN_DEPTH + 2 {
            for len_peer in 0..=CHAN_DEPTH + 2 {
                for peer_open in [true, false] {
                    let (r, w, c) = wait_signal_peer_state(len_self, len_peer, peer_open);
                    let (r2, w2) = wait_signal_of(len_self, len_peer);
                    assert_eq!(r, len_self > 0, "可读只看本端残余：len_self={len_self}");
                    assert_eq!(c, !peer_open);
                    assert_eq!(r, r2);
                    if peer_open {
                        assert_eq!((r, w, c), (r2, w2, false), "对端开着应与二元映射逐位一致");
                    } else {
                        assert!(!w, "对端关了不可写：len_peer={len_peer}");
                        assert_eq!(
                            wait_signal_peer_state(len_self, len_peer, false),
                            wait_signal_peer_state(len_self, CHAN_DEPTH, false),
                            "对端关了之后结论不得依赖对端队列长度"
                        );
                    }
                }
            }
        }
    }

    // 关闭是终态跃迁：可读不变（残余排得干）、可写翻灭、关闭位置起；之后排空残余，
    // 终态只剩关闭位。
    #[test]
    fn peer_close_is_terminal_and_keeps_residual_readable() {
        for len_self in 0..=CHAN_DEPTH {
            for len_peer in 0..=CHAN_DEPTH {
                let before = wait_signal_peer_state(len_self, len_peer, true);
                let after = wait_signal_peer_state(len_self, len_peer, false);
                assert_eq!((after.0, after.2), (before.0, true));
                assert!(!after.1);
            }
        }
        assert_eq!(bits_of(1, 0, true), B_READABLE | B_WRITABLE);
        assert_eq!(bits_of(1, 0, false), B_READABLE | B_PEER_CLOSED);
        assert_eq!(bits_of(0, 0, false), B_PEER_CLOSED);
        assert_eq!(bits_of(CHAN_DEPTH, 0, false), B_READABLE | B_PEER_CLOSED);
    }

    // 同步调用的等待收敛表（纯值域）：调用方阻塞在 READABLE|PEER_CLOSED 上——
    // 应答入队、对端关闭各自到点；两者同在时两位都在（先排干应答再认关闭）；
    // 对端满只翻灭 WRITABLE，不惊动等应答的调用方。
    #[test]
    fn sync_wait_converges_on_reply_or_peer_closed() {
        const WANT: u64 = B_READABLE | B_PEER_CLOSED;
        // 空队、对端在：不到点。
        assert_eq!(bits_of(0, 0, true) & WANT, 0);
        // 对端满 / 对端空：WRITABLE 翻来翻去，请求位集纹丝不动。
        assert_eq!(bits_of(0, CHAN_DEPTH, true), 0);
        assert_eq!(bits_of(0, CHAN_DEPTH - 1, true), B_WRITABLE);
        // 应答到：恰 READABLE。
        assert_eq!(bits_of(1, 0, true) & WANT, B_READABLE);
        // 对端关（没应答）：恰 PEER_CLOSED。
        assert_eq!(bits_of(0, 0, false) & WANT, B_PEER_CLOSED);
        // 应答在队列里时对端关：两位同在；排空后只剩关闭位。
        assert_eq!(bits_of(3, CHAN_DEPTH, false) & WANT, WANT);
        assert_eq!(bits_of(3, CHAN_DEPTH, false) & B_WRITABLE, 0);
        assert_eq!(bits_of(0, CHAN_DEPTH, false) & WANT, B_PEER_CLOSED);
        // 每个到点终态都让请求位命中（位与非零）——没有「到了点却醒不来」的终态。
        for len_self in 0..=CHAN_DEPTH {
            for closed in [false, true] {
                let s = bits_of(len_self, 0, !closed) & WANT;
                assert_eq!(s != 0, len_self > 0 || closed);
            }
        }
    }

    // 两份投影逐位一致（并基后补）：基线上新落的 `chan_signals_of` 组合同一个三元映射投成
    // 位掩码；上面的 `bits_of` 是 R2 手写的同一投影（位值按 ABI 冻结值字面钉）。两者在全定义域
    // 上必须相等，字面位值也必须与 berry-evface 的常量逐位相同——两处投影漂开即是「第二份判据」。
    #[test]
    fn two_signal_projections_agree_over_full_domain() {
        use berry_evface::{SIGNAL_PEER_CLOSED, SIGNAL_READABLE, SIGNAL_WRITABLE};
        assert_eq!((B_READABLE, B_WRITABLE, B_PEER_CLOSED), (SIGNAL_READABLE, SIGNAL_WRITABLE, SIGNAL_PEER_CLOSED));
        for len_self in 0..=CHAN_DEPTH + 2 {
            for len_peer in 0..=CHAN_DEPTH + 2 {
                for peer_open in [true, false] {
                    assert_eq!(
                        chan_signals_of(len_self, len_peer, peer_open),
                        bits_of(len_self, len_peer, peer_open),
                        "len_self={len_self} len_peer={len_peer} peer_open={peer_open}"
                    );
                }
            }
        }
    }

    // 满队列背压的单赢家边界：K 个发送者阻塞在 WRITABLE 上，接收者弹出 j 条后内核
    // 按位群醒全部 K 个（没有单赢家原语），醒来者各自重验容量门。钉三条律：
    // ① 赢家数 = min(K, j)——恰一空位恰一赢家，与 K 无关；
    // ② 空位取尽 ⟺ 队列重新满 ⟺ WRITABLE 已翻灭；有输家必然取尽（否则会有第二个
    //    赢家越界）——注意 K = j 时没有输家、队列照样重新满；
    // ③ 不丢不重：队列长度 = 满 − j + 赢家数，恒 ≤ DEPTH。
    #[test]
    fn backpressure_winners_equal_freed_slots() {
        for waiters in 1..=3 * CHAN_DEPTH {
            for freed in 1..=CHAN_DEPTH {
                let mut q: Vec<u8> = (0..CHAN_DEPTH as u8).collect();
                assert!(queue_full_of(q.len()) && !wait_signal_of(0, q.len()).1);
                for _ in 0..freed {
                    assert!(pop_ok(q.len()));
                    q.remove(0);
                }
                assert!(wait_signal_of(0, q.len()).1, "弹出 {freed} 条后必须可写——等待者才醒得回来");
                let mut winners = 0;
                for w in 0..waiters {
                    if push_ok(q.len()) {
                        q.push(200 + w as u8);
                        winners += 1;
                    }
                }
                assert_eq!(winners, waiters.min(freed), "K={waiters} j={freed}");
                assert_eq!(q.len(), CHAN_DEPTH - freed + winners);
                assert!(q.len() <= CHAN_DEPTH);
                assert_eq!(queue_full_of(q.len()), winners == freed, "K={waiters} j={freed}");
                assert!(waiters <= winners || queue_full_of(q.len()), "有输家却没满：K={waiters} j={freed}");
                assert_eq!(wait_signal_of(0, q.len()).1, winners < freed, "K={waiters} j={freed}");
            }
        }
        // recv 失败回滚（弹出再压回）不改 WRITABLE、不唤醒：醒来重验的发送者看到的仍是满队。
        let mut q: Vec<u8> = (0..CHAN_DEPTH as u8).collect();
        let head = q.remove(0);
        assert!(push_front_ok(q.len()));
        q.insert(0, head);
        assert_eq!((q.len(), queue_full_of(q.len()), wait_signal_of(0, q.len()).1), (CHAN_DEPTH, true, false));
        assert!(!recv_n_wake_needed(0));
        // 回到满队之后，第二条失败的 recv 也压不回（压回不越界）——满队里没有给它留的空位。
        assert!(!push_front_ok(q.len()) && !push_ok(q.len()));
    }
}
