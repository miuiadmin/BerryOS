//! channel 等待面的对端关闭终局律纯面（ipc-core 首刀——W1-3「完善对端死亡通知」）。
//!
//! **动机**：[`super::wait_signal_peer_state`] 早已钉了三元组
//! `(readable, writable, peer_closed)`，`berry-evface` 也钉了 `SIGNAL_PEER_CLOSED`
//! 的位值与 `wait_hit`——可两件事至今没人钉、内核也没消费：
//! - 三元组到**位掩码**的投影（内核 `signal_state` 的 Channel 臂要的是位）；
//! - 「`PEER_CLOSED` 是通道等待的**终局满足位**」这条律（ipc 总体设计第三节
//!   第 1 项；裁决见 `.agents/notes/implemented/2026-11-24-设计空白落笔时的先行取舍.md`
//!   第 1 条）：只等 `READABLE` 的等待者在置位瞬间被唤醒，醒来重验即以 `0`
//!   返回并回写完整 `observed`，不等请求位满足、不再睡。
//!
//! 内核现状（`kernel/src/syscall.rs` `signal_state`）：Channel 臂只派生
//! `READABLE | WRITABLE`——对端 DEAD 后 `WRITABLE` 仍报真（与 `sys_channel_send`
//! 对死端的 `-EBADSTATE` 自相矛盾），等待者靠 deadline 自赎（`channel.rs` 模块头
//! 原记「v1 诚实缺口」，本刀翻正为指路）。本面把这两条判定律抽成单源，kernel
//! 接线那一刀只消费、不重写（W3-Q9/Q7 同款纪律：抽离即唯一事实源）。
//!
//! **接线前置条件（对抗审查记档，接线那一刀不得单落等待面）**：`PEER_CLOSED`
//! 单调 + 等待 poll-first ⇒ 接线后，死通道上每一处既有的
//! `wait_one(h, SIGNAL_READABLE, deadline)` 都**立即且永远**返 `0`，而
//! `sys_channel_recv` 对空的死端仍返 `-EAGAIN`（无死端判）——
//! `loop { recv; 非 EAGAIN 即 break; wait(READABLE) }` 形（`user/` 下
//! `SIGNAL_READABLE` 等待点逾百处，如 `user/berry-fsclient/src/rpc.rs` 的
//! 应答循环，注释自述「对端死了应答不来 = 等到期限」）在死通道上变**忙等**，
//! deadline 永不可达。接线必须二选一同刀落：① `channel_recv` 环空且对端 DEAD
//! 返死通道错误码（规格第三节「环空后返回 DEAD」——码值随待裁提案）；② 对全部
//! `SIGNAL_READABLE` 等待点清偿 `observed & PEER_CLOSED`。缺一即活性回退。
//!
//! 抽离面：
//! - [`peer_open_of`]：对端存活性证书——互钉之外还有**外部引用**（表柄 / 睡眠钉 /
//!   在途令牌）才算开。**单源 = refcount**，不读 `dead` 位（与 `endpoint_edge`
//!   同口径：对端可能经未被钩的归零角落到 1，位没置但计数已说真话）。两种**滞后**
//!   形如实记档（与今日 `dead` 位语义一致，根治随 `ChannelShared`/`open_cnt`
//!   重写）：(a) 睡眠钉不是句柄——另一线程关掉末柄时，仍睡在该端上的等待者把它
//!   钉在 2，对端的 `PEER_CLOSED` 要等那枚等待超时才落；(b) 压在死端队列里的
//!   令牌只随那一对的 `endgame_pair` 释放，持令牌的第三方端点可被无限等。
//! - [`chan_signals_of`]：三元组 → 位掩码（组合 [`super::wait_signal_peer_state`]，
//!   不另立第二份判据）。对端关 ⇒ `WRITABLE` 恒假、`PEER_CLOSED` 置位；
//!   `READABLE` 仍按本端残余消息判（允许排空）。未配对端点（运行期不可达）
//!   的意图映射 = `peer_open(false)`（对端不存在按关报：旧式只报 `WRITABLE`
//!   假，新式另报 `PEER_CLOSED`）；调用方先判 `peer.is_some()` 再决定传什么。
//! - [`chan_wait_satisfied`]：终局满足律——`wanted != 0`（零掩码等待仍是纯睡）
//!   ∧（位相交 **或** `current` 含 `PEER_CLOSED`）。
//! - [`first_satisfied`]：`wait_many` 的「入参序最前」投影（同一律，零第二实现）。
//! - [`PEER_CLOSED_WAKE_ALL`]：终局唤醒掩码——置位与唤醒覆盖幸存端**全部**
//!   等待者，不区分请求掩码；`wake_eligible(w, ALL) ⟺ w != 0`（纯睡者除外——
//!   它本就不在任何唤醒集内）。代价如实记：全 1 掩码同样命中系统内每一枚
//!   `WAIT_ANY` 哨兵（键门对哨兵恒真）——每次对端死亡，每个 `wait_many` 睡眠者
//!   被多醒一次（一次性、非风暴；醒来重验即再睡）。
//!
//! 域界：只钉「怎么判」。`dead` 位何时落、谁调 `wake_matching`、`observed` 怎么
//! 回写、死通道错误码取值——全留 kernel 与待裁提案
//! （`.agents/notes/proposed/2026-11-24-死通道错误码与对端关闭目标语义.md`）。

use berry_evface::{SIGNAL_PEER_CLOSED, SIGNAL_READABLE, SIGNAL_WRITABLE, wait_hit};

use super::wait_signal_peer_state;

// ---- L1. 对端存活性证书 ----

/// 对端存活性证书（`ChannelEnd::peer_open` 单源判据）：`peer_refs > 1` ⇔ 开。
///
/// 已配对端点的 refcount 恒 ≥ 1——那 1 是对端的互钉（`pair` 各 +1）；互钉之外
/// 每一枚都是一枚**外部引用**（表柄 / 睡眠钉 / 在途令牌）。归 1 即外部引用清零
/// ——无人能再 recv 它，幸存端视角 `PEER_CLOSED`。两个方向的强度不同：refs == 1
/// ⇒ 无人能收（充分）；refs > 1 只说「还有引用」，不说「有人会来收」——睡眠钉
/// 与压在死端队列里的令牌都会让关位**滞后**（模块注两种滞后形）。这与今日
/// `dead` 位 / `endpoint_edge` 的语义逐字一致；按句柄计数的 `ChannelShared`
/// `open_cnt` 重写才是滞后形的根治。
///
/// **为什么不读 `dead` 位**：位只在被钩的递减面落定——四面：`HandleTable::close` /
/// `drain` phase-2 / 睡眠钉代放（`release_with_note`）/ 在途令牌释放
/// （`release_msg_tokens`）→ `endpoint_edge`；计数是单源事实，与它同口径。
/// `0` 是防御域（已销毁 / 未配对端点的对端不存在——调用方先判 `peer.is_some()`），
/// 按关闭报。
#[inline]
pub fn peer_open_of(peer_refs: usize) -> bool {
    peer_refs > 1
}

// ---- L2. 三元组 → 位掩码投影 ----

/// 通道等待面的位掩码派生（内核 `signal_state` Channel 臂的替代式）：
/// 组合 [`wait_signal_peer_state`] 三元组 → `READABLE | WRITABLE | PEER_CLOSED`。
///
/// 三律：`READABLE` = 本端队列非空（对端关后残余消息仍可排空）；`WRITABLE` =
/// 对端开 ∧ 对端队列未满（**对端关 ⇒ 恒假**——与 send 对死端拒 `-EBADSTATE`
/// 对齐，不再报「可写」）；`PEER_CLOSED` = ¬对端开（单调派生位：对端 refs
/// 归 1 后不可能再增——无人能 retain 一个无表柄无钉无在途的对象）。
#[inline]
pub fn chan_signals_of(len_self: usize, len_peer: usize, peer_open: bool) -> u64 {
    let (readable, writable, peer_closed) = wait_signal_peer_state(len_self, len_peer, peer_open);
    let mut s = 0;
    if readable {
        s |= SIGNAL_READABLE;
    }
    if writable {
        s |= SIGNAL_WRITABLE;
    }
    if peer_closed {
        s |= SIGNAL_PEER_CLOSED;
    }
    s
}

// ---- L3. 终局满足律 ----

/// 通道等待的满足判（`wait_one` / `wait_many` 重验循环的替代式）：
/// `wanted != 0 ∧ (current & wanted != 0 ∨ current & PEER_CLOSED != 0)`。
///
/// 终局律：`current` 含 `PEER_CLOSED` 即满足——**不等请求位**、不区分等待掩码
/// （只等 `WRITABLE` 的发送方、只等 `READABLE` 的接收方、等别的派生位的，一律
/// 醒来即返），调用方靠回写的完整 `observed` 区分「有消息」与「对端已关」。
/// **这不是对调用方的空想**：单调位 + poll-first 意味着既有 `recv → wait
/// (READABLE)` 循环在死通道上会忙等——接线那一刀必须同刀落 `recv` 侧死端
/// 错误码或清偿调用方（模块注「接线前置条件」）。
///
/// 零掩码守卫：`wanted == 0` 恒不满足——现役内核里 `wait_one(h, 0, deadline)`
/// 是「睡到点」（`wait_hit(current, 0)` 恒假 + `matches_wake` 位门恒假），终局律
/// 不改写这一形的语义；纯睡者也不在任何唤醒集内，两边自洽。
///
/// 类型无关性：`PEER_CLOSED` 只由 Channel 臂产出（Event 只收用户位、低 32 位
/// 用户写不到；Process/Thread 只报 TERMINATED；SuspendToken 只报 WAKE_PENDING）
/// ——对其他可等待对象本律退化为 [`wait_hit`]，内核可无类型判地统一调用。
#[inline]
pub fn chan_wait_satisfied(current: u64, wanted: u64) -> bool {
    wanted != 0 && (wait_hit(current, wanted) || current & SIGNAL_PEER_CLOSED != 0)
}

// ---- L4. wait_many 的入参序最前 ----

/// `wait_many` 的「入参序最前命中」投影：逐项套 [`chan_wait_satisfied`]，取首个
/// 满足项下标。两切片须等长（内核恒传 `..n`；`debug_assert` 钉形——不等长时
/// `zip` 静默截断会让尾部项等到 deadline）；空切片 → `None`。
pub fn first_satisfied(current: &[u64], wanted: &[u64]) -> Option<usize> {
    debug_assert_eq!(current.len(), wanted.len(), "wait_many 两数组须等长（..n）");
    current.iter().zip(wanted).position(|(&c, &w)| chan_wait_satisfied(c, w))
}

// ---- L5. 终局唤醒掩码 ----

/// `PEER_CLOSED` 置位时的唤醒掩码：全 1。
///
/// 契约（ipc 总体设计第三节第 1 项「唤醒范围」）：置位与唤醒覆盖幸存端**全部**
/// 等待者，不区分请求掩码。`wake_matching(peer_key, PEER_CLOSED_WAKE_ALL)` 下
/// 谓词位门 `wait_signals & !0 != 0` 对一切非零请求位放行——
/// `wake_eligible(w, ALL) ⟺ w != 0`（T11 钉板）；`wait_signals == 0` 的纯睡者
/// 不在任何唤醒集内，与 L3 的零掩码守卫是同一条线。
pub const PEER_CLOSED_WAKE_ALL: u64 = !0;

// ---- 表驱动测试（host 钉板——判据全域/模型对拍/零漂移/终局律逐条钉）----

#[cfg(test)]
mod tests {
    use super::*;
    use berry_evface::wake_eligible;
    use crate::CHAN_DEPTH;

    /// 低 5 位全集（在册派生位空间——exhaustive 扫描域）。
    const LOW5: u64 = 0x1F;

    // T1. 存活证书表：0/1 关（互钉之外无外部引用），≥2 开；防御巨值开。
    // （「归 1 后不可回升」是内核不变量——无表柄的端点没有生产路径能 retain
    // 它——不在本面可测域，论证见 peer_open_of 注。）
    #[test]
    fn t1_peer_open_table() {
        assert!(!peer_open_of(0), "已销毁/不存在——按关报（防御域）");
        assert!(!peer_open_of(1), "仅剩互钉 = 对端终局");
        assert!(peer_open_of(2), "互钉 + 一枚外部引用（表柄/睡眠钉/在途令牌）");
        assert!(peer_open_of(3));
        assert!(peer_open_of(usize::MAX), "防御面：巨值不溢出、不 panic");
        // ≥2 恒开表（枚举一个窗口 + 巨值锚点）。
        for r in (2..64).chain(core::iter::once(usize::MAX - 1)) {
            assert!(peer_open_of(r), "refs={r} 须开");
        }
    }

    // T2. 投影逐位解码 = 三元组（len_self × len_peer × peer_open 全扫——
    // 组合而非重复：投影只做位装配，判据仍是 wait_signal_peer_state）。
    #[test]
    fn t2_projection_decodes_to_tuple() {
        for ls in 0..=CHAN_DEPTH {
            for lp in 0..=CHAN_DEPTH {
                for open in [false, true] {
                    let s = chan_signals_of(ls, lp, open);
                    let (r, w, c) = wait_signal_peer_state(ls, lp, open);
                    assert_eq!(s & SIGNAL_READABLE != 0, r, "READABLE ({ls},{lp},{open})");
                    assert_eq!(s & SIGNAL_WRITABLE != 0, w, "WRITABLE ({ls},{lp},{open})");
                    assert_eq!(s & SIGNAL_PEER_CLOSED != 0, c, "PEER_CLOSED ({ls},{lp},{open})");
                    // 只产这三位（无杂位）。
                    assert_eq!(s & !(SIGNAL_READABLE | SIGNAL_WRITABLE | SIGNAL_PEER_CLOSED), 0);
                }
            }
        }
    }

    // T3. 投影关键行（对端关的三律 + 对端开的旧式）。
    #[test]
    fn t3_projection_table() {
        let cases: &[(usize, usize, bool, u64)] = &[
            // 对端关：PEER_CLOSED 恒置、WRITABLE 恒假、READABLE 随残余。
            (0, 0, false, SIGNAL_PEER_CLOSED),
            (1, 0, false, SIGNAL_READABLE | SIGNAL_PEER_CLOSED), // 残余可排空
            (CHAN_DEPTH, 0, false, SIGNAL_READABLE | SIGNAL_PEER_CLOSED),
            (0, CHAN_DEPTH, false, SIGNAL_PEER_CLOSED), // 对端关 + 对端满：仍只报关
            (0, 3, false, SIGNAL_PEER_CLOSED), // 对端关 + 对端未满：**不**报可写
            // 对端开：旧式两位。
            (0, 0, true, SIGNAL_WRITABLE),
            (1, 0, true, SIGNAL_READABLE | SIGNAL_WRITABLE),
            (0, CHAN_DEPTH, true, 0), // 对端满：两位皆无
            (CHAN_DEPTH, CHAN_DEPTH, true, SIGNAL_READABLE),
            (0, CHAN_DEPTH - 1, true, SIGNAL_WRITABLE), // 恰未满
        ];
        for &(ls, lp, open, want) in cases {
            assert_eq!(chan_signals_of(ls, lp, open), want, "({ls},{lp},{open})");
        }
    }

    // T4. 「可写谎言」闭合：对端关 ⇒ 任意对端深度 WRITABLE 皆假（旧式
    // `!queue_full()` 对死端仍报真——与 send -EBADSTATE 自相矛盾）。
    #[test]
    fn t4_writable_never_when_peer_closed() {
        for lp in 0..=CHAN_DEPTH + 2 {
            for ls in 0..=CHAN_DEPTH {
                let s = chan_signals_of(ls, lp, false);
                assert_eq!(s & SIGNAL_WRITABLE, 0, "({ls},{lp}) 死端不得报可写");
                assert_eq!(s & SIGNAL_PEER_CLOSED, SIGNAL_PEER_CLOSED);
            }
        }
        // 防御巨值同律。
        assert_eq!(chan_signals_of(usize::MAX, usize::MAX, false) & SIGNAL_WRITABLE, 0);
    }

    // T5. 开对端零漂移：peer_open=true 时投影 ≡ 现役内核 signal_state 手写式
    // （READABLE if has_message; WRITABLE if !peer.queue_full()）——接线后
    // 活通道的行为逐位不变，变化只落在对端关那一支。
    #[test]
    fn t5_open_peer_zero_drift() {
        for ls in 0..=CHAN_DEPTH {
            for lp in 0..=CHAN_DEPTH + 1 {
                let mut legacy = 0;
                if ls > 0 {
                    legacy |= SIGNAL_READABLE;
                }
                if lp < CHAN_DEPTH {
                    legacy |= SIGNAL_WRITABLE;
                }
                assert_eq!(chan_signals_of(ls, lp, true), legacy, "({ls},{lp}) 活通道零漂移");
            }
        }
        assert_eq!(chan_signals_of(0, usize::MAX, true), 0);
    }

    // T6. 终局律 exhaustive 对拍独立模型（if/else 链形——与被测的布尔式
    // 结构不同）：current ∈ 低 5 位全集 × wanted ∈ 低 5 位全集。
    #[test]
    fn t6_satisfied_exhaustive_vs_model() {
        fn model(cur: u64, want: u64) -> bool {
            if want == 0 {
                return false; // 零掩码 = 纯睡
            }
            if cur & SIGNAL_PEER_CLOSED != 0 {
                return true; // 终局：不等请求位
            }
            cur & want != 0 // 常规相交
        }
        for cur in 0..=LOW5 {
            for want in 0..=LOW5 {
                assert_eq!(
                    chan_wait_satisfied(cur, want),
                    model(cur, want),
                    "cur={cur:#b} want={want:#b}"
                );
            }
        }
    }

    // T7. 终局律关键行（只等 READABLE / 只等 WRITABLE / 等别的位 / 用户位）。
    #[test]
    fn t7_terminal_table() {
        const TERM: u64 = 1 << 2;
        const WAKE_P: u64 = 1 << 3;
        let cases: &[(u64, u64, bool)] = &[
            // 终局：任意非零请求位皆满足（不区分掩码）。
            (SIGNAL_PEER_CLOSED, SIGNAL_READABLE, true),
            (SIGNAL_PEER_CLOSED, SIGNAL_WRITABLE, true), // 发送方等空位——立即返
            (SIGNAL_PEER_CLOSED, TERM, true), // 等别的派生位也返（observed 区分）
            (SIGNAL_PEER_CLOSED, WAKE_P, true),
            (SIGNAL_PEER_CLOSED, 1 << 32, true), // 用户位同律
            (SIGNAL_PEER_CLOSED, u64::MAX, true),
            // 残余 + 关：想收消息的照常满足（observed 同时带两位）。
            (SIGNAL_READABLE | SIGNAL_PEER_CLOSED, SIGNAL_READABLE, true),
            (SIGNAL_READABLE | SIGNAL_PEER_CLOSED, SIGNAL_WRITABLE, true), // 等写也返（关）
            // 零掩码：恒不满足——即便终局已置（纯睡形不改写）。
            (SIGNAL_PEER_CLOSED, 0, false),
            (u64::MAX, 0, false),
            // 非终局：退化为 wait_hit。
            (SIGNAL_READABLE, SIGNAL_READABLE, true),
            (SIGNAL_READABLE, SIGNAL_WRITABLE, false),
            (0, SIGNAL_READABLE, false),
            (SIGNAL_WRITABLE, SIGNAL_WRITABLE | TERM, true),
        ];
        for &(cur, want, ok) in cases {
            assert_eq!(chan_wait_satisfied(cur, want), ok, "cur={cur:#b} want={want:#b}");
        }
    }

    // T8. 非终局 ≡ wait_hit（无 PEER_CLOSED 位的 current 全集 × wanted 全集）。
    #[test]
    fn t8_non_terminal_equals_wait_hit() {
        for cur in 0..=LOW5 {
            if cur & SIGNAL_PEER_CLOSED != 0 {
                continue;
            }
            for want in 0..=LOW5 {
                assert_eq!(chan_wait_satisfied(cur, want), wait_hit(cur, want), "cur={cur:#b}");
            }
            // 用户位请求同退化。
            assert_eq!(chan_wait_satisfied(cur, 1 << 40), wait_hit(cur, 1 << 40));
        }
    }

    // T9. 零掩码恒睡：任意 current（含终局、含全集）× wanted=0 → false。
    #[test]
    fn t9_zero_mask_stays_sleep() {
        for cur in 0..=LOW5 {
            assert!(!chan_wait_satisfied(cur, 0), "cur={cur:#b}");
        }
        assert!(!chan_wait_satisfied(u64::MAX, 0));
    }

    // T10. wait_many 最前命中：入参序最前胜（即便后项「更强」）；仅终局项也
    // 命中；空/全不满足 → None。
    #[test]
    fn t10_first_satisfied_order() {
        const TERM: u64 = 1 << 2;
        // 终局在 idx2，前面两项都不满足。
        let cur = [0, SIGNAL_WRITABLE, SIGNAL_PEER_CLOSED, SIGNAL_READABLE];
        let want = [SIGNAL_READABLE, SIGNAL_READABLE, SIGNAL_WRITABLE, TERM];
        assert_eq!(first_satisfied(&cur, &want), Some(2));
        // 最前胜：idx0 READABLE 命中、idx1 终局（「更强」）在后——仍取 0。
        let cur = [SIGNAL_READABLE, SIGNAL_PEER_CLOSED];
        let want = [SIGNAL_READABLE, SIGNAL_WRITABLE];
        assert_eq!(first_satisfied(&cur, &want), Some(0));
        // 全不满足 → None。
        assert_eq!(first_satisfied(&[0, SIGNAL_WRITABLE], &[SIGNAL_READABLE, SIGNAL_READABLE]), None);
        // 零掩码项被跳过（不算命中），后项命中。
        assert_eq!(first_satisfied(&[SIGNAL_PEER_CLOSED, 0], &[0, 0]), None);
        assert_eq!(first_satisfied(&[SIGNAL_PEER_CLOSED, SIGNAL_READABLE], &[0, SIGNAL_READABLE]), Some(1));
        // 空 → None。
        assert_eq!(first_satisfied(&[], &[]), None);
    }

    // T10c. 等长守卫：不等长切片在调试构建被 debug_assert 拦下（接线滑手——
    // zip 静默截断会让尾部项等到 deadline——要响，不要静默）。
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "wait_many 两数组须等长")]
    fn t10c_unequal_length_guard() {
        let _ = first_satisfied(&[0, SIGNAL_PEER_CLOSED], &[SIGNAL_READABLE]);
    }

    // T10b. first_satisfied 对拍独立模型（LCG 随机——字母表取自真实位形）。
    #[test]
    fn t10b_first_satisfied_random_vs_model() {
        let alpha: [u64; 8] = [
            0,
            SIGNAL_READABLE,
            SIGNAL_WRITABLE,
            SIGNAL_PEER_CLOSED,
            SIGNAL_READABLE | SIGNAL_PEER_CLOSED,
            1 << 32,
            SIGNAL_READABLE | SIGNAL_WRITABLE | SIGNAL_PEER_CLOSED,
            u64::MAX,
        ];
        fn model(cur: &[u64], want: &[u64]) -> Option<usize> {
            let n = cur.len().min(want.len());
            for i in 0..n {
                if want[i] == 0 {
                    continue;
                }
                if cur[i] & SIGNAL_PEER_CLOSED != 0 || cur[i] & want[i] != 0 {
                    return Some(i);
                }
            }
            None
        }
        let mut state: u64 = 0x2545F4914F6CDD1D;
        let mut rng = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut hits = 0usize;
        for _ in 0..400 {
            let n = (rng() % 16) as usize + 1;
            let mut cur = [0u64; 16];
            let mut want = [0u64; 16];
            for i in 0..n {
                cur[i] = alpha[(rng() % 8) as usize];
                want[i] = alpha[(rng() % 8) as usize];
            }
            let got = first_satisfied(&cur[..n], &want[..n]);
            assert_eq!(got, model(&cur[..n], &want[..n]), "n={n}");
            if got.is_some() {
                hits += 1;
            }
        }
        assert!(hits > 100 && hits < 400, "随机对拍须两头都走到：hits={hits}");
    }

    // T11. 唤醒掩码：全 1 掩码下任意非零请求位都该醒、零请求位不醒——
    // 与 L3 零掩码守卫同一条线（醒得来的都满足；满足不了的都醒不来）。
    #[test]
    fn t11_wake_all_reaches_every_waiter() {
        assert_eq!(PEER_CLOSED_WAKE_ALL, !0);
        for w in 0..=LOW5 {
            assert_eq!(wake_eligible(w, PEER_CLOSED_WAKE_ALL), w != 0, "w={w:#b}");
        }
        for w in [1u64 << 32, 1 << 63, u64::MAX, SIGNAL_READABLE | (1 << 40)] {
            assert!(wake_eligible(w, PEER_CLOSED_WAKE_ALL));
        }
        assert!(!wake_eligible(0, PEER_CLOSED_WAKE_ALL), "纯睡者不在唤醒集");
        // 闭环：能被 ALL 唤醒 (w != 0) ⟺ 终局置位时重验满足
        // （chan_wait_satisfied(PEER_CLOSED, w)）；w == 0 两边皆否。
        for w in 0..=LOW5 {
            assert_eq!(
                wake_eligible(w, PEER_CLOSED_WAKE_ALL),
                chan_wait_satisfied(SIGNAL_PEER_CLOSED, w),
                "唤醒集 == 满足集 w={w:#b}"
            );
        }
    }

    // T12. 与 kernel 接线点对齐律（文档性钉板——接线那一刀照此对拍，改一侧
    // 不改另一侧 = 此测提醒）：signal_state Channel 臂 == chan_signals_of(
    // c.qlen(), pe.qlen(), c.peer_open())；wait_one 重验 == chan_wait_satisfied(
    // current, signals)；wait_many 重验 == first_satisfied(&cur[..n], &want[..n])
    // （等长切片；signal_state 逐项先取、None 臂 -EBADF 在调用前处理）；
    // endpoint_edge 置位后唤醒 == wake_matching(peer_key, PEER_CLOSED_WAKE_ALL)；
    // 幸存端读面 ChannelEnd::peer_open() == peer_open_of(peer.refcount())。
    // 现役 kernel 三处均未接线（见模块注「内核现状」）。
    #[test]
    fn t12_kernel_alignment_documented() {
        // 活通道：新式 ≡ 旧式手写（T5 已全扫，此处钉互补关系的锚点）。
        assert_eq!(chan_signals_of(2, 0, true), SIGNAL_READABLE | SIGNAL_WRITABLE);
        assert_eq!(chan_signals_of(0, CHAN_DEPTH, true), 0);
        // 死通道：旧式会报 WRITABLE（len_peer < DEPTH）——新式不报、改报 PEER_CLOSED。
        assert_eq!(chan_signals_of(0, 0, false), SIGNAL_PEER_CLOSED);
        assert_eq!(chan_signals_of(0, 0, false) & SIGNAL_WRITABLE, 0, "死端不报可写");
        // 终局满足位对 wait_one 旧判的扩张只在 PEER_CLOSED 位上。
        assert!(chan_wait_satisfied(SIGNAL_PEER_CLOSED, SIGNAL_READABLE));
        assert!(!wait_hit(SIGNAL_PEER_CLOSED, SIGNAL_READABLE));
        assert_eq!(chan_wait_satisfied(SIGNAL_READABLE, SIGNAL_READABLE), wait_hit(SIGNAL_READABLE, SIGNAL_READABLE));
        // 证书：互钉 1 关、互钉 + 表柄 2 开。
        assert!(!peer_open_of(1));
        assert!(peer_open_of(2));
    }
}
