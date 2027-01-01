//! wakehints —— svcmgr 稳态并等集里「活子输出通道唤醒提示」的排布（活应用名额
//! 四提到六随刀的纯函数面，host 单测直盖；系统调用归 `main.rs`）。
//!
//! 并等集经内核 `wait_many`，n 的上限是 ABI 常量 [`WAIT_MANY_MAX`] = 16。必等的
//! 四类：app 服务通道可读、五个被监督服务（launcher/wmd/guifbd/inputd/fsmgr）的退出
//! 句柄、每个活子的退出句柄、有待发诊断行时的 console 可写——活子六个时至多
//! `1 + 5 + 6 + 1 = 13` 路。其余名额给「活子输出通道可读」的唤醒提示。
//!
//! 提示只决定有人写时醒得及不及时：每圈监督本来就是对每个活子做机会性非阻塞
//! drain（`app_supervise`，管堵防线在那里），不在并等集里的通道照样被排干，只是
//! 要等别的事件唤醒或等待帽到点（空闲帽 10 秒）。名额是四的时候开着的输出通道
//! 排得满、每条都在并等集里，行为同旧形；五个以上排不满时：
//! - 预算（并等集剩余路数）按**轮转**分给各开着的通道——每调一次，提示从上次的
//!   下一路起排，[`cursor`] 前进到本次排进的后一路；开着的通道数不超过
//!   ⌈路数 ÷ 预算⌉ 次调用之内每条都排到一次；
//! - 有通道这次排不进时返回 `overflow`，调用方把等待帽夹到 [`APP_OUT_POLL_NS`]：
//!   排不进的通道有人写，最迟两个帽周期之内被排干（轮转保证下一圈轮到它）。
//!
//! 名额帽与内核上限的算术在 `main.rs` 以编译期断言钉住：必等路数超上限即编不过，
//! 不会带到真机上变成 `wait_many` 报 -EINVAL、svcmgr 自陷。

use berry_sys::{Handle, SIGNAL_READABLE};

/// 内核 `wait_many` 的 n 上限（`kernel/src/syscall.rs` 的 `WAIT_MANY_MAX`，ABI §8.3）。
/// 内核里是私有常量，这里是它的手抄镜像，两侧字面量各钉（`drivers/bins/vnet`
/// 的 `WAIT_MANY_MAX` 同例）。
pub const WAIT_MANY_MAX: usize = 16;

/// 有开着的输出通道排不进并等集时的等待帽。取比常见输出间隔短、又不必太密的
/// 一档：只在开着的输出通道多于剩余槽时生效。
pub const APP_OUT_POLL_NS: u64 = 250_000_000;

/// 给 `open` 里每条开着的输出通道排唤醒提示。
///
/// - `open`：开着的输出通道句柄（未 EOF），下标即调用方给出的序；
/// - `budget`：并等集剩余路数；
/// - `cursor`：轮转起点，由调用方持有并跨调用保留（取值恒在 `0..open.len()`）；
/// - `hs` / `sigs`：写入窗，至少 `budget` 格（提示依次写在前 k 格，信号恒可读）。
///
/// 返回 `(k, overflow)`：k = 本次写进的提示数（= `min(open.len(), budget)`），
/// overflow = 是否有开着的通道这次没排进。`open` 为空时返回 `(0, false)` 且
/// `cursor` 归零。
#[inline(never)]
pub fn place(open: &[Handle], budget: usize, cursor: &mut usize, hs: &mut [Handle], sigs: &mut [u64]) -> (usize, bool) {
    if open.is_empty() {
        *cursor = 0;
        return (0, false);
    }
    let take = open.len().min(budget);
    for j in 0..take {
        let i = (*cursor + j) % open.len();
        hs[j] = open[i];
        sigs[j] = SIGNAL_READABLE;
    }
    *cursor = (*cursor + take) % open.len();
    (take, open.len() > take)
}

/// pager 全槽空时的小睡起点（供给阻塞收货由内核 0x23 承担——本臂只防空转烧 CPU）。
pub const PAGER_IDLE_POLL_NS: u64 = 50 * 1_000_000;
/// 空闲小睡的几何退避上限：系统真闲（连续整圈零活槽）时 50→100→…→1000 ms，任何一圈见到活槽
/// 即回到 50 ms。此前固定 50 ms——aarch64 安静镜像（demo-face=off）里 BSP 的定时器唤醒
/// 几乎全是它（`A64 BSP-TICKLESS ... wsrc[timer]≈26/s`，末次唤醒者 `user_svcmgr_pager`）：
/// 轮询型守护让 tickless BSP 永远闲不下来。退避后空闲稳态 BSP 定时器唤醒 ≤ 1/s + 1。
pub const PAGER_IDLE_POLL_MAX_NS: u64 = 1_000 * 1_000_000;
/// 下一圈空闲小睡：翻倍到上限（`main.rs` 的 pager 主环在零活槽臂调用；活槽臂复位为起点）。
pub const fn pager_next_idle_ns(cur: u64) -> u64 {
    let doubled = cur.saturating_mul(2);
    if doubled > PAGER_IDLE_POLL_MAX_NS {
        PAGER_IDLE_POLL_MAX_NS
    } else {
        doubled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(open: &[Handle], budget: usize, cursor: &mut usize) -> (Vec<Handle>, bool) {
        let cap = open.len().max(1);
        let mut hs = vec![0 as Handle; cap];
        let mut sigs = vec![0u64; cap];
        let (k, of) = place(open, budget, cursor, &mut hs, &mut sigs);
        assert!(sigs[..k].iter().all(|&s| s == SIGNAL_READABLE), "提示的信号须恒为可读");
        assert!(k <= budget, "写进的提示数不得超预算");
        (hs[..k].to_vec(), of)
    }

    #[test]
    fn all_fit_when_budget_covers_every_open_channel() {
        let mut c = 0;
        // 四个活子、每条都排得进：全进，不报溢出；提示按 cursor 序。
        assert_eq!(run(&[11, 12, 13, 14], 4, &mut c), (vec![11, 12, 13, 14], false));
        assert_eq!(c, 0, "排满时 cursor 走一圈回到起点");
        // 预算比路数多：只写路数那么多。
        assert_eq!(run(&[21, 22], 9, &mut c), (vec![21, 22], false));
    }

    #[test]
    fn six_open_channels_on_a_budget_of_four_rotate_and_report_overflow() {
        let open = [10u32, 11, 12, 13, 14, 15];
        let mut c = 0usize;
        let (a, of) = run(&open, 4, &mut c);
        assert_eq!((a.clone(), of), (vec![10, 11, 12, 13], true));
        assert_eq!(c, 4);
        let (b, of) = run(&open, 4, &mut c);
        assert_eq!((b.clone(), of), (vec![14, 15, 10, 11], true));
        assert_eq!(c, 2);
        let (d, _) = run(&open, 4, &mut c);
        assert_eq!(d, vec![12, 13, 14, 15]);
        assert_eq!(c, 0);
        // 两次调用之内六条通道各排到至少一次（⌈6 ÷ 4⌉ = 2）。
        let mut seen = std::collections::BTreeSet::new();
        seen.extend(a.iter().chain(b.iter()).copied());
        assert_eq!(seen.into_iter().collect::<Vec<_>>(), open.to_vec());
        // 每次都不超预算：并等集总路数因此不超内核上限。
        assert!(a.len() <= 4 && b.len() <= 4 && d.len() <= 4);
    }

    #[test]
    fn full_load_rotates_three_hints_and_absent_services_cost_no_slots() {
        for live in 0..=6usize {
            for fixed in 0..=6usize {
                for console in 0..=1usize {
                    let mandatory = fixed + live + console;
                    let budget = WAIT_MANY_MAX - mandatory;
                    assert!(budget >= 3);
                    let open: Vec<Handle> = (0..live as u32).map(|i| 100 + i).collect();
                    let mut c = 0;
                    let (first, overflow) = run(&open, budget, &mut c);
                    assert_eq!(overflow, live > budget);
                    assert_eq!(first.len(), live.min(budget));
                    let (second, _) = run(&open, budget, &mut c);
                    if mandatory == 13 {
                        assert_eq!(first, [100, 101, 102]);
                        assert_eq!(second, [103, 104, 105]);
                        assert_eq!(c, 0);
                    }
                    for h in open {
                        assert!(first.contains(&h) || second.contains(&h));
                    }
                }
            }
        }
    }

    #[test]
    fn zero_budget_or_zero_open_is_well_formed() {
        let mut c = 3usize;
        assert_eq!(run(&[], 4, &mut c), (vec![], false));
        assert_eq!(c, 0, "没有开着的通道时 cursor 归零");
        let mut c = 1usize;
        assert_eq!(run(&[7, 8], 0, &mut c), (vec![], true));
        assert_eq!(c, 1, "一条都没排进时 cursor 不动");
    }

    #[test]
    fn kernel_cap_mirror_is_sixteen() {
        // 内核私有常量 `WAIT_MANY_MAX = 16`（kernel/src/syscall.rs）——镜像值改了
        // 须两边同改：这里钉住字面量。
        assert_eq!(WAIT_MANY_MAX, 16);
    }
    /// pager 空闲退避：50 ms 起翻倍到 1 s 封顶；命中后由主环复位（这里只钉纯函数）。
    #[test]
    fn pager_idle_poll_backs_off_geometrically_and_caps() {
        let mut cur = PAGER_IDLE_POLL_NS;
        let mut steps = 0;
        while cur < PAGER_IDLE_POLL_MAX_NS {
            cur = pager_next_idle_ns(cur);
            steps += 1;
        }
        assert_eq!(cur, PAGER_IDLE_POLL_MAX_NS);
        assert_eq!(steps, 5, "50→100→200→400→800→1000(ms)：恰 5 步到上限");
        assert_eq!(pager_next_idle_ns(PAGER_IDLE_POLL_MAX_NS), PAGER_IDLE_POLL_MAX_NS);
        assert_eq!(pager_next_idle_ns(0), 0, "零起点不放大（防御：0 翻倍仍 0，主环不会传 0）");
    }
}
