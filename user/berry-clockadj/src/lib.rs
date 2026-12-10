//! berry-clockadj —— `timed` 校准逻辑的纯函数核（i18n-a11y 总体设计契约一
//! 条款 1 首刀：`.agents/plans/i18n-a11y/design.md`「单调守恒与渐进斜率
//! 校准」）。本 crate 钉**决策与积分**两面：权威时间与本地壁钟的偏差是该
//! 对阶（Step）还是该斜率微调（Slew）；微调期间按调用方给的单调流逝量
//! 折算已追赶量、剩余偏差与壁钟读数。时间全由调用方给——不读时钟、不碰
//! 设备；内核原语 `0x64 berry_clock_adjust`、`TimeResourceCap` 门控与
//! NTS 授时归后续刀。
//!
//! 家族纪律（berry-aiproto 同款）：零 unsafe、零依赖、零分配、零 IO；
//! `cfg_attr(not(test), no_std)`（库本体 no_std，workspace none-target 全量
//! 构建可编），test 构建放开 std 仅为测试挂具。host 测试经 justfile
//! test-host 显式行跑。
//!
//! ## 语义律
//!
//! - **启动走一次对阶**：启动后的第一次校准恒为对阶——由 RTC 建立初始
//!   壁钟，偏差再小也不微调。
//! - **门限判**：此后偏差绝对值小于对阶门限走微调；不小于门限走对阶，
//!   恰等于门限也走对阶。对阶门限与斜率帽两个数值契约规范没写死，作
//!   调用方参数（[`Policy`]）。
//! - **斜率帽**：微调斜率的幅值不超过帽；帽以 Q16 定点的 ppm 给出
//!   （[`PPM_Q16`] = 65536 是 1 ppm）。斜率出参 `slew_ppm_q16` 是带符号
//!   的 i32：正号让壁钟走快，幅值至多 32767 ppm。
//! - **积分核**：追赶量 = 斜率 × 流逝量，向零取整到纳秒；只取决于流逝
//!   总量，与调用方怎么分批无关；追平即归零斜率，不过冲。
//! - **壁钟恒正**：i32 放得下的 Q16 斜率至多 32767 ppm，远不到让壁钟走停
//!   的 1 000 000 ppm。微调期间壁钟速率恒为正，绝不倒退跳变，负偏差
//!   （壁钟走慢）同样。整数纳秒投影的量化：相邻 1 纳秒的两次读数，在
//!   追赶量进位的那一步可以相等；单调钟每走 2 纳秒，读数必增。
//!
//! ```
//! use berry_clockadj::{Action, Adjuster, Policy, Slew, ppm_to_q16};
//!
//! // 对阶门限 500 毫秒、斜率帽 500 ppm——样本参数，真值归 `timed` 的配置面。
//! let policy = Policy::new(500_000_000, ppm_to_q16(500));
//! let mut timed = Adjuster::new(policy);
//! // 启动后的第一次校准恒为对阶：由 RTC 建立初始壁钟。
//! assert_eq!(timed.on_offset(3), Action::Step { offset_ns: 3 });
//! // 之后：偏差绝对值小于门限走微调，斜率满帽、号随偏差。
//! assert_eq!(timed.on_offset(499_999_000), Action::Slew { offset_ns: 499_999_000, rate_ppm_q16: ppm_to_q16(500) });
//! assert_eq!(timed.on_offset(500_000_000), Action::Step { offset_ns: 500_000_000 });
//! // 微调期间：单调钟每走一段，壁钟按「流逝量 + 追赶量」往前。
//! let mut slew = Slew::new(499_999_000, ppm_to_q16(500), 1_000_000_000_000);
//! assert_eq!(slew.advance(500_000_000_000), 500_000_000_000 + 250_000_000);
//! assert_eq!(slew.remaining_ns(), 249_999_000);
//! ```

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// 1 ppm 的 Q16 定点值。斜率 500 ppm 就是 `500 * PPM_Q16`。
pub const PPM_Q16: i32 = 1 << 16;

/// 对阶门限与斜率帽——两个数值契约，由调用方定。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Policy {
    /// 对阶门限（纳秒）：偏差绝对值不小于它就对阶，小于它就微调。
    pub step_threshold_ns: u64,
    /// 斜率帽（Q16 ppm）：微调斜率的幅值上限，须为正。它与斜率出参同一个类型，
    /// 至多 [`i32::MAX`]——32767 ppm 多一点，壁钟速率恒正靠的就是这个界。
    pub slew_cap_ppm_q16: i32,
}

impl Policy {
    /// 新策略。斜率帽须为正：零帽的微调永远追不平。
    ///
    /// # Panics
    ///
    /// `slew_cap_ppm_q16` 不为正。
    pub const fn new(step_threshold_ns: u64, slew_cap_ppm_q16: i32) -> Policy {
        assert!(slew_cap_ppm_q16 > 0, "斜率帽须为正：零帽的微调永远追不平");
        Policy { step_threshold_ns, slew_cap_ppm_q16 }
    }
}

/// 整数 ppm 转 Q16 定点。`ppm` 须在 −32768 到 32767 之间——再大 i32 放不下。
///
/// # Panics
///
/// `ppm` 超出 i32 放得下的 Q16 范围。
pub const fn ppm_to_q16(ppm: i32) -> i32 {
    assert!(ppm >= -(i32::MAX >> 16) - 1 && ppm <= i32::MAX >> 16, "ppm 的 Q16 放不进 i32");
    ppm << 16
}

/// Q16 定点转整数 ppm，向零取整（半个 ppm 是 0）。
pub const fn q16_to_ppm(ppm_q16: i32) -> i32 {
    ppm_q16 / PPM_Q16
}

/// 把微调斜率夹进帽内：幅值不超过帽，号不变。
///
/// # Panics
///
/// `cap_ppm_q16` 不为正。
pub fn clamp_slew_ppm_q16(requested_ppm_q16: i32, cap_ppm_q16: i32) -> i32 {
    assert!(cap_ppm_q16 > 0, "斜率帽须为正");
    let cap = cap_ppm_q16;
    if requested_ppm_q16 > cap {
        cap
    } else if requested_ppm_q16 < -cap {
        -cap
    } else {
        requested_ppm_q16
    }
}

/// 偏差对应的微调斜率：满帽追赶，号随偏差；偏差为零斜率为零。
///
/// # Panics
///
/// `cap_ppm_q16` 不为正。
pub fn slew_for_offset(offset_ns: i64, cap_ppm_q16: i32) -> i32 {
    let cap = clamp_slew_ppm_q16(i32::MAX, cap_ppm_q16);
    match offset_ns.signum() {
        1 => cap,
        -1 => -cap,
        _ => 0,
    }
}

/// 门限判的结果：对阶，还是微调。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// 对阶：壁钟一步加上偏差。
    Step,
    /// 微调：以不超过斜率帽的斜率逐渐追平偏差。
    Slew,
}

/// 门限判：偏差绝对值小于对阶门限走微调；不小于门限走对阶，恰等于门限也走对阶。
pub fn decide(offset_ns: i64, step_threshold_ns: u64) -> Decision {
    if offset_ns.unsigned_abs() < step_threshold_ns {
        Decision::Slew
    } else {
        Decision::Step
    }
}

/// 收到一个权威偏差后的动作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 对阶：壁钟一步加上 `offset_ns`。
    Step {
        /// 权威时间减本地壁钟（带符号）。
        offset_ns: i64,
    },
    /// 微调：以 `rate_ppm_q16` 追赶 `offset_ns`。
    Slew {
        /// 权威时间减本地壁钟（带符号）。
        offset_ns: i64,
        /// 微调斜率（Q16 ppm），号随偏差。
        rate_ppm_q16: i32,
    },
}

/// 校准器：记着「启动后对阶过没有」，把权威偏差翻成动作。
#[derive(Debug, Clone, Copy)]
pub struct Adjuster {
    policy: Policy,
    stepped: bool,
}

impl Adjuster {
    /// 新校准器。还没有对阶过——下一次校准恒为对阶。
    pub const fn new(policy: Policy) -> Adjuster {
        Adjuster { policy, stepped: false }
    }

    /// 这套校准用的策略。
    pub const fn policy(&self) -> Policy {
        self.policy
    }

    /// 启动后的第一次对阶发生过没有。
    pub const fn has_stepped(&self) -> bool {
        self.stepped
    }

    /// 收到一个权威偏差（权威时间减本地壁钟，带符号）后的动作。
    /// 启动后的第一次恒为对阶——由 RTC 建立初始壁钟；之后按对阶门限判。
    pub fn on_offset(&mut self, offset_ns: i64) -> Action {
        if !self.stepped {
            self.stepped = true;
            return Action::Step { offset_ns };
        }
        match decide(offset_ns, self.policy.step_threshold_ns) {
            Decision::Step => Action::Step { offset_ns },
            Decision::Slew => Action::Slew { offset_ns, rate_ppm_q16: slew_for_offset(offset_ns, self.policy.slew_cap_ppm_q16) },
        }
    }
}

/// 积分核的纯函数形：斜率乘流逝量，向零取整到纳秒。
/// 整个 u64 流逝量域内都不溢出（乘积走 i128，商至多 2 的 60 次方）。
pub fn integrate(rate_ppm_q16: i32, elapsed_ns: u64) -> i64 {
    ((i128::from(rate_ppm_q16) * i128::from(elapsed_ns)) / (i128::from(PPM_Q16) * 1_000_000)) as i64
}

/// 进行中的一次微调：以固定的斜率追赶一个偏差。
///
/// 只认调用方给的流逝量；一切读数都从流逝总量折算，所以分批推进与一次推进同值。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slew {
    offset_ns: i64,
    rate_ppm_q16: i32,
    wall_start_ns: i64,
    elapsed_ns: u64,
    caught_up_ns: i64,
}

impl Slew {
    /// 开始微调：此刻壁钟是 `wall_ns`，权威时间比它多 `offset_ns`（带符号），
    /// 以 `rate_ppm_q16` 追赶。斜率为零或不与偏差反向（反向永远追不平）。
    ///
    /// # Panics
    ///
    /// 斜率与偏差反向。
    pub const fn new(offset_ns: i64, rate_ppm_q16: i32, wall_ns: i64) -> Slew {
        assert!(
            offset_ns == 0 || rate_ppm_q16 == 0 || (offset_ns > 0) == (rate_ppm_q16 > 0),
            "微调斜率与偏差反向：永远追不平"
        );
        Slew { offset_ns, rate_ppm_q16, wall_start_ns: wall_ns, elapsed_ns: 0, caught_up_ns: 0 }
    }

    /// 开始时的偏差（带符号）。
    pub const fn offset_ns(&self) -> i64 {
        self.offset_ns
    }

    /// 流逝总量到了 `elapsed_ns` 时的已追赶量（带符号，朝偏差方向），到偏差为止。
    fn caught_up_total(&self, elapsed_ns: u64) -> i64 {
        let progress = integrate(self.rate_ppm_q16, elapsed_ns);
        if progress.unsigned_abs() >= self.offset_ns.unsigned_abs() {
            self.offset_ns
        } else {
            progress
        }
    }

    /// 单调钟又走了 `elapsed_ns`：折算这一段的壁钟前进量并返回它。壁钟按
    /// 「流逝量 + 这一段的追赶量」往前：不为负；这一段至少 2 纳秒时至少 1 纳秒。
    ///
    /// # Panics
    ///
    /// 流逝总量溢出 u64、壁钟读数溢出 i64，或这一段的壁钟前进量溢出 i64。
    pub fn advance(&mut self, elapsed_ns: u64) -> i64 {
        let total = self.elapsed_ns.checked_add(elapsed_ns).expect("流过总量溢出 u64");
        let caught = self.caught_up_total(total);
        let wall = i64::try_from(
            i128::from(self.wall_start_ns) + i128::from(total) + i128::from(caught),
        )
        .expect("实时钟读数溢出 i64");
        let delta = i64::try_from(i128::from(wall) - i128::from(self.wall_ns())).expect("实时钟前进量溢出 i64");
        self.elapsed_ns = total;
        self.caught_up_ns = caught;
        delta
    }

    /// 流逝总量。
    pub const fn elapsed_ns(&self) -> u64 {
        self.elapsed_ns
    }

    /// 此刻的壁钟读数。
    pub const fn wall_ns(&self) -> i64 {
        // 读数 = 起点 + 流逝总量 + 已追赶量；两段加法在 advance 里已经验过放得进 i64。
        self.wall_start_ns.wrapping_add(self.elapsed_ns as i64).wrapping_add(self.caught_up_ns)
    }

    /// 已追赶量（带符号）。
    pub const fn caught_up_ns(&self) -> i64 {
        self.caught_up_ns
    }

    /// 剩余偏差（带符号）：追平为零。
    pub const fn remaining_ns(&self) -> i64 {
        self.offset_ns - self.caught_up_ns
    }

    /// 此刻的微调斜率（Q16 ppm）：追平即归零。
    pub const fn rate_ppm_q16(&self) -> i32 {
        if self.caught_up_ns == self.offset_ns {
            0
        } else {
            self.rate_ppm_q16
        }
    }

    /// 追平了没有。
    pub const fn done(&self) -> bool {
        self.caught_up_ns == self.offset_ns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i64 = 1_000_000;
    const S: u64 = 1_000_000_000;
    const HALF_SECOND: i64 = 500 * MS;
    const FIVE_HUNDRED_PPM: i32 = ppm_to_q16(500);

    /// 样本策略：对阶门限 500 毫秒、斜率帽 500 ppm。
    fn sample() -> Policy {
        Policy::new(HALF_SECOND as u64, FIVE_HUNDRED_PPM)
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
    }

    #[test]
    fn below_the_threshold_slews_and_at_or_above_it_steps() {
        let threshold = HALF_SECOND as u64;
        for offset in [499_999_000i64, -499_999_000, 1, -1, 0] {
            assert_eq!(decide(offset, threshold), Decision::Slew, "偏差 {offset}");
        }
        // 恰等于门限不走微调。
        for offset in [500_000_000i64, -500_000_000, 500_000_001, i64::MAX, i64::MIN] {
            assert_eq!(decide(offset, threshold), Decision::Step, "偏差 {offset}");
        }
        // 门限为零：零偏差也走对阶（对零对阶无害）。最小负数取幅值不溢出。
        assert_eq!(decide(0, 0), Decision::Step);
        assert_eq!(decide(0, 1), Decision::Slew);
        assert_eq!(decide(i64::MIN, 1), Decision::Step);
    }

    #[test]
    fn the_first_correction_after_boot_is_always_a_step() {
        let mut timed = Adjuster::new(sample());
        assert!(!timed.has_stepped());
        assert_eq!(timed.on_offset(1), Action::Step { offset_ns: 1 });
        assert!(timed.has_stepped());
        assert_eq!(timed.on_offset(-1), Action::Slew { offset_ns: -1, rate_ppm_q16: -FIVE_HUNDRED_PPM });
        assert_eq!(timed.on_offset(499_999_000), Action::Slew { offset_ns: 499_999_000, rate_ppm_q16: FIVE_HUNDRED_PPM });
        assert_eq!(timed.on_offset(-499_999_000), Action::Slew { offset_ns: -499_999_000, rate_ppm_q16: -FIVE_HUNDRED_PPM });
        assert_eq!(timed.on_offset(500_000_000), Action::Step { offset_ns: 500_000_000 });
        assert_eq!(timed.on_offset(-500_000_000), Action::Step { offset_ns: -500_000_000 });
        assert_eq!(timed.on_offset(0), Action::Slew { offset_ns: 0, rate_ppm_q16: 0 });
        assert_eq!(timed.policy(), sample());
    }

    #[test]
    fn the_slew_rate_never_exceeds_the_cap() {
        let cap = FIVE_HUNDRED_PPM;
        assert_eq!(clamp_slew_ppm_q16(ppm_to_q16(700), cap), FIVE_HUNDRED_PPM);
        assert_eq!(clamp_slew_ppm_q16(-ppm_to_q16(700), cap), -FIVE_HUNDRED_PPM);
        assert_eq!(clamp_slew_ppm_q16(ppm_to_q16(300), cap), ppm_to_q16(300));
        assert_eq!(clamp_slew_ppm_q16(FIVE_HUNDRED_PPM, cap), FIVE_HUNDRED_PPM);
        // 超帽 1/65536 ppm 也夹到帽上。
        assert_eq!(clamp_slew_ppm_q16(FIVE_HUNDRED_PPM + 1, cap), FIVE_HUNDRED_PPM);
        assert_eq!(clamp_slew_ppm_q16(-FIVE_HUNDRED_PPM - 1, cap), -FIVE_HUNDRED_PPM);
        assert_eq!(clamp_slew_ppm_q16(i32::MAX, cap), FIVE_HUNDRED_PPM);
        assert_eq!(clamp_slew_ppm_q16(i32::MIN, cap), -FIVE_HUNDRED_PPM);
        // 帽本身是 i32::MAX：夹出来的值取负不溢出。
        assert_eq!(clamp_slew_ppm_q16(-i32::MAX, i32::MAX), -i32::MAX);
        assert_eq!(clamp_slew_ppm_q16(i32::MIN, i32::MAX), -i32::MAX);
        // 满帽追赶：号随偏差，零偏差零斜率。
        assert_eq!(slew_for_offset(123, cap), FIVE_HUNDRED_PPM);
        assert_eq!(slew_for_offset(-123, cap), -FIVE_HUNDRED_PPM);
        assert_eq!(slew_for_offset(0, cap), 0);
        assert_eq!(slew_for_offset(i64::MIN, cap), -FIVE_HUNDRED_PPM);
    }

    #[test]
    fn q16_round_trips() {
        for ppm in [-32768i32, -500, -1, 0, 1, 499, 500, 32767] {
            assert_eq!(q16_to_ppm(ppm_to_q16(ppm)), ppm, "{ppm} ppm");
        }
        assert_eq!(FIVE_HUNDRED_PPM, 32_768_000);
        // 不到一个 ppm 的零头向零取整。
        assert_eq!(q16_to_ppm(PPM_Q16 / 2), 0);
        assert_eq!(q16_to_ppm(-PPM_Q16 / 2), 0);
        assert_eq!(q16_to_ppm(PPM_Q16 - 1), 0);
        assert_eq!(q16_to_ppm(PPM_Q16 + PPM_Q16 / 2), 1);
        assert_eq!(q16_to_ppm(-PPM_Q16 - PPM_Q16 / 2), -1);
    }

    #[test]
    #[should_panic(expected = "放不进 i32")]
    fn ppm_beyond_the_q16_range_is_refused() {
        let _ = ppm_to_q16(32768);
    }

    #[test]
    #[should_panic(expected = "斜率帽须为正")]
    fn a_zero_cap_is_refused() {
        let _ = Policy::new(1, 0);
    }

    #[test]
    #[should_panic(expected = "斜率帽须为正")]
    fn a_negative_cap_is_refused() {
        let _ = Policy::new(1, -ppm_to_q16(500));
    }

    #[test]
    #[should_panic(expected = "斜率帽须为正")]
    fn clamping_against_a_non_positive_cap_is_refused() {
        let _ = clamp_slew_ppm_q16(1, 0);
    }

    /// 500 毫秒的偏差、500 ppm：每 2000 纳秒追 1 纳秒，追平要 1000 秒。
    #[test]
    fn half_a_second_at_500_ppm_takes_exactly_a_thousand_seconds() {
        let start = 1_000 * S as i64;
        let mut slew = Slew::new(HALF_SECOND, FIVE_HUNDRED_PPM, start);
        assert_eq!((slew.wall_ns(), slew.offset_ns(), slew.remaining_ns(), slew.rate_ppm_q16()), (start, HALF_SECOND, HALF_SECOND, FIVE_HUNDRED_PPM));
        assert!(!slew.done());
        assert_eq!(slew.advance(0), 0, "没流过就没前进");
        // 500 秒：追了 250 毫秒。
        assert_eq!(slew.advance(500 * S), 500 * S as i64 + 250 * MS);
        assert_eq!((slew.caught_up_ns(), slew.remaining_ns(), slew.elapsed_ns()), (250 * MS, 250 * MS, 500 * S));
        // 到 1000 秒差 2 纳秒：追了 499_999_999 纳秒，还剩 1 纳秒。
        assert_eq!(slew.advance(1000 * S - 500 * S - 2), 500 * S as i64 - 2 + 249_999_999);
        assert_eq!((slew.remaining_ns(), slew.done(), slew.rate_ppm_q16()), (1, false, FIVE_HUNDRED_PPM));
        // 再走 1 纳秒（到 1000 秒差 1 纳秒）：还没追平，斜率不归零，这一纳秒照常走。
        assert_eq!(slew.advance(1), 1);
        assert_eq!((slew.remaining_ns(), slew.done(), slew.rate_ppm_q16()), (1, false, FIVE_HUNDRED_PPM));
        // 最后 1 纳秒：追平，这一纳秒壁钟走 2。
        assert_eq!(slew.advance(1), 2);
        assert!(slew.done());
        assert_eq!(slew.rate_ppm_q16(), 0);
        assert_eq!(slew.wall_ns(), start + 1000 * S as i64 + HALF_SECOND);
        // 追平之后壁钟按原速走，不过冲。
        assert_eq!(slew.advance(5 * S), 5 * S as i64);
        assert_eq!((slew.caught_up_ns(), slew.remaining_ns(), slew.rate_ppm_q16()), (HALF_SECOND, 0, 0));
    }

    #[test]
    fn chunking_the_elapsed_time_does_not_change_the_result() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for case in 0..3000 {
            let offset = rng.next() % 4_000_000_000; // 幅值至多 4 秒
            let rate = (1 + rng.next() % u64::from(ppm_to_q16(3000) as u32)) as i32; // 至多 3000 ppm
            let rate = if offset == 0 { 0 } else { rate };
            let wall = (rng.next() % 2_000_000_000_000) as i64 - 1_000_000_000_000;
            // 三分之一的案子是「小碎片」：总量至多 10 万纳秒、每片 1 到 9999 纳秒；其余总量至多 8000 秒、每片随机。
            let total = if case % 3 == 0 { rng.next() % 100_000 } else { rng.next() % 8_000_000_000_000 };
            let mut whole = Slew::new(offset as i64, rate, wall);
            whole.advance(total);
            let mut chunked = Slew::new(offset as i64, rate, wall);
            let mut left = total;
            let mut sum = 0i64;
            while left > 0 {
                let part = if case % 3 == 0 { 1 + rng.next() % 9_999 } else { 1 + rng.next() % left };
                let part = part.min(left);
                sum += chunked.advance(part);
                left -= part;
            }
            assert_eq!(chunked, whole, "一次推进与分批推进的读数不同");
            assert_eq!(sum, whole.wall_ns() - wall, "各段前进量之和就是实时钟总前进量");
        }
    }

    #[test]
    fn wall_readings_strictly_increase_over_a_long_run_in_both_directions() {
        for sign in [1i64, -1] {
            let start = 1_700_000_000 * S as i64;
            let mut slew = Slew::new(sign * HALF_SECOND, sign as i32 * FIVE_HUNDRED_PPM, start);
            let mut last = slew.wall_ns();
            let mut total = 0u64;
            let mut rng = Rng(0x243F_6A88);
            for _ in 0..200_000 {
                let step = 2 + rng.next() % 40_000_000; // 2 纳秒到 40 毫秒
                let delta = slew.advance(step);
                // 500 ppm：每 2000 纳秒至多追 1 纳秒，进位那一步再多 1——所以前进量在 1 到「流逝量 + 流逝量/2000 + 1」之间。
                let step = step as i64;
                assert!((1..=step + step / 2000 + 1).contains(&delta), "斜率 {}：走了 {step} 纳秒，实时钟走了 {delta}", sign * 500);
                total += step as u64;
                assert!(slew.wall_ns() > last, "斜率 {}：实时钟读数没有严格递增（已流过 {total} 纳秒）", sign * 500);
                let remaining = sign * slew.remaining_ns();
                assert!((0..=HALF_SECOND).contains(&remaining));
                last = slew.wall_ns();
            }
            // 流逝总量远超 1000 秒：早已追平，读数就是起点 + 流逝量 + 偏差。
            assert!(total > 2_000 * S);
            assert!(slew.done());
            assert_eq!(slew.wall_ns(), start + total as i64 + sign * HALF_SECOND);
        }
    }

    // 整数纳秒投影的量化：壁钟走慢时，追赶量每进一位就有 1 纳秒读数不动——不倒退；
    // 任意 2 纳秒的窗口内读数必增。
    #[test]
    fn one_nanosecond_steps_never_go_backward_and_any_two_take_the_wall_forward() {
        let window = 4_000_000u64;
        for rate in [FIVE_HUNDRED_PPM, -FIVE_HUNDRED_PPM, ppm_to_q16(32767), -ppm_to_q16(32767), 1, -1] {
            let mut slew = Slew::new(rate.signum() as i64 * 4_000_000_000, rate, 0);
            let mut two_ago = slew.wall_ns();
            let mut one_ago = slew.wall_ns();
            let mut stalled = 0u64;
            for elapsed in 1..=window {
                let delta = slew.advance(1);
                assert!((0..=2).contains(&delta), "斜率 {rate}：第 {elapsed} 纳秒实时钟走了 {delta}");
                assert!(slew.wall_ns() >= one_ago, "斜率 {rate}：第 {elapsed} 纳秒倒退了");
                if elapsed >= 2 {
                    assert!(slew.wall_ns() > two_ago, "斜率 {rate}：第 {elapsed} 纳秒，两纳秒窗口内读数没增");
                }
                if delta == 0 {
                    stalled += 1;
                }
                two_ago = one_ago;
                one_ago = slew.wall_ns();
            }
            // 走慢时每一位追赶量恰好吃掉 1 纳秒的前进；走快时一位也不吃。
            let expected_stalled = u64::try_from(-integrate(rate, window)).unwrap_or(0);
            assert_eq!(stalled, expected_stalled, "斜率 {rate}");
            assert_eq!(slew.caught_up_ns(), integrate(rate, window));
        }
    }

    #[test]
    fn wall_plus_remaining_is_always_the_authoritative_time() {
        let start = 7 * MS;
        let mut slew = Slew::new(HALF_SECOND, FIVE_HUNDRED_PPM, start);
        let mut elapsed = 0u64;
        for step in [1u64, 2, 3, 1999, 2000, 2001, 1_000_000, 499_999_999_000, 1, 1_000_000_000_000] {
            slew.advance(step);
            elapsed += step;
            assert_eq!(slew.wall_ns() + slew.remaining_ns(), start + HALF_SECOND + elapsed as i64, "已流过 {elapsed} 纳秒");
        }
        assert!(slew.done());
    }

    #[test]
    fn a_negative_offset_slows_the_clock_without_ever_sending_it_back() {
        let start = 10 * S as i64;
        let mut slew = Slew::new(-HALF_SECOND, -FIVE_HUNDRED_PPM, start);
        assert_eq!(slew.advance(1_000 * S), 1_000 * S as i64 - HALF_SECOND);
        assert!(slew.done());
        assert_eq!(slew.wall_ns(), start + 1_000 * S as i64 - HALF_SECOND);
        // 没追平的那一段里逐步看：读数严格递增。
        let mut slew = Slew::new(-HALF_SECOND, -FIVE_HUNDRED_PPM, start);
        let mut last = slew.wall_ns();
        let mut rng = Rng(0xB7E1_5164);
        for _ in 0..50_000 {
            let step = 2 + rng.next() % 1_000_000;
            slew.advance(step);
            assert!(slew.wall_ns() > last);
            assert!(slew.remaining_ns() <= 0);
            last = slew.wall_ns();
        }
        assert!(!slew.done(), "50000 步、每步至多一毫秒：流过的不到追平所需的 1000 秒");
        assert!(slew.elapsed_ns() < 1_000 * S);
    }

    #[test]
    #[should_panic(expected = "反向")]
    fn a_rate_opposite_to_the_offset_is_refused() {
        let _ = Slew::new(1, -1, 0);
    }

    #[test]
    fn zero_offset_is_done_at_once_and_a_zero_rate_never_catches_up() {
        let mut slew = Slew::new(0, FIVE_HUNDRED_PPM, 5);
        assert!(slew.done());
        assert_eq!(slew.rate_ppm_q16(), 0);
        assert_eq!(slew.advance(1_000), 1_000);
        assert_eq!((slew.wall_ns(), slew.caught_up_ns(), slew.remaining_ns()), (1_005, 0, 0));
        let mut stalled = Slew::new(HALF_SECOND, 0, 0);
        assert_eq!(stalled.advance(1_000 * S), 1_000 * S as i64);
        assert!(!stalled.done());
        assert_eq!((stalled.remaining_ns(), stalled.rate_ppm_q16()), (HALF_SECOND, 0));
    }

    #[test]
    fn integrate_rounds_toward_zero_and_holds_the_whole_range() {
        assert_eq!(integrate(FIVE_HUNDRED_PPM, 2000), 1);
        assert_eq!(integrate(FIVE_HUNDRED_PPM, 1999), 0);
        assert_eq!(integrate(-FIVE_HUNDRED_PPM, 1999), 0);
        assert_eq!(integrate(-FIVE_HUNDRED_PPM, 2000), -1);
        assert_eq!(integrate(ppm_to_q16(1), 1_000_000), 1);
        assert_eq!(integrate(ppm_to_q16(1), 999_999), 0);
        assert_eq!(integrate(0, u64::MAX), 0);
        let denominator = i128::from(PPM_Q16) * 1_000_000;
        let widest = (i128::from(i32::MAX) * i128::from(u64::MAX)) / denominator;
        let widest_negative = (i128::from(i32::MIN) * i128::from(u64::MAX)) / denominator;
        assert_eq!(integrate(i32::MAX, u64::MAX), widest as i64);
        assert_eq!(integrate(i32::MIN, u64::MAX), widest_negative as i64);
        // 手算（Python 大整数按同一式子另算）：(2^31 − 1)(2^64 − 1) / 65536e6 与 −2^31(2^64 − 1) / 65536e6，向零取整。
        assert_eq!((widest, widest_negative), (604_462_909_525_839_610, -604_462_909_807_314_587));
    }

    // 整个时间轴：起点是最小 i64，流逝总量走到最大 u64——读数恰是 i64::MAX。两段各 i64::MAX 纳秒
    // 再 1 纳秒，每段的前进量也放得进 i64。
    #[test]
    fn the_widest_readings_that_fit_are_accepted() {
        let mut slew = Slew::new(0, 0, i64::MIN);
        assert_eq!(slew.advance(i64::MAX as u64), i64::MAX);
        assert_eq!(slew.wall_ns(), -1);
        assert_eq!(slew.advance(i64::MAX as u64), i64::MAX);
        assert_eq!((slew.wall_ns(), slew.elapsed_ns()), (i64::MAX - 1, u64::MAX - 1));
        assert_eq!(slew.advance(1), 1);
        assert_eq!((slew.wall_ns(), slew.elapsed_ns()), (i64::MAX, u64::MAX));
    }

    #[test]
    #[should_panic(expected = "流过总量溢出")]
    fn an_elapsed_total_beyond_u64_is_refused() {
        let mut slew = Slew::new(0, 0, i64::MIN);
        slew.advance(i64::MAX as u64);
        slew.advance(i64::MAX as u64);
        slew.advance(1); // 到这里流逝总量是 u64::MAX、读数是 i64::MAX，都还放得下
        slew.advance(1);
    }

    #[test]
    #[should_panic(expected = "实时钟前进量溢出")]
    fn a_single_chunk_whose_wall_travel_beyond_i64_is_refused() {
        // 读数本身放得下（i64::MAX），但一段就走完整个 i64 轴：前进量放不进 i64。
        Slew::new(0, 0, i64::MIN).advance(u64::MAX);
    }

    #[test]
    #[should_panic(expected = "实时钟读数溢出")]
    fn a_wall_reading_beyond_i64_is_refused() {
        Slew::new(0, 0, i64::MAX).advance(1);
    }
}
