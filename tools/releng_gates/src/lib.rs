//! berry-releng-gates——商业化验收门禁的判定核（releng 总体设计 §5.2，`.agents/plans/releng/design.md`）：
//! 四条门禁的阈值落成机器可读的判断。
//!
//! - G-REL-1 确定性可重现率：异构双构建的重现率要 $100\%$——分子须等于分母。
//! - G-REL-2 物料清单覆盖率：依赖节点与开源协议的覆盖率要 $100\%$——分子须等于分母。
//! - G-REL-3 镜像体积达标率：达标率要 $100\%$——分子须等于分母。
//! - G-REL-4 许可证合规：GPL/AGPL 污染率要 $0\%$——分子须为零。
//!
//! 判法只用整数：不拿浮点去比百分之百。分母为零（这一项没有测到东西）或分子大于分母（数错了）当场拒，
//! 不静默判过。报告文本确定：同样的判定必得出同样的字节。
//!
//! 这里只管判，不管测：四组分子分母由别处量出来（异构双构建、SBOM、体积量尺），实测与放行接线归
//! §5.2 等 owner 的那一条。纯 std、零外部依赖、零 unsafe。

#![forbid(unsafe_code)]
#![deny(missing_docs)]

/// 一组已测得的分子分母。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Count {
    /// 分子。
    pub numerator: u64,
    /// 分母。
    pub denominator: u64,
}

impl Count {
    /// 一组分子分母。
    pub const fn new(numerator: u64, denominator: u64) -> Self {
        Self { numerator, denominator }
    }
}

/// 四条门禁各自的分子分母：G-REL-1 重现、G-REL-2 覆盖、G-REL-3 达标、G-REL-4 污染。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metrics {
    /// 异构双构建里重现的次数与构建的次数。
    pub reproducible: Count,
    /// 依赖节点里带 `purl` 又带协议的个数与节点总数。
    pub covered: Count,
    /// 镜像里体积达标的个数与镜像个数。
    pub within_budget: Count,
    /// 核心分发包里被 GPL/AGPL 污染的个数与查过的包数。
    pub polluted: Count,
}

/// 四条门禁。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Gate {
    /// G-REL-1 确定性可重现率。
    Reproducible,
    /// G-REL-2 物料清单覆盖率。
    Coverage,
    /// G-REL-3 镜像体积达标率。
    Size,
    /// G-REL-4 许可证合规。
    Pollution,
}

impl Gate {
    /// 四条，按契约的次序。
    pub const ALL: [Gate; 4] = [Gate::Reproducible, Gate::Coverage, Gate::Size, Gate::Pollution];

    /// 门禁号。
    pub const fn id(self) -> &'static str {
        match self {
            Gate::Reproducible => "G-REL-1",
            Gate::Coverage => "G-REL-2",
            Gate::Size => "G-REL-3",
            Gate::Pollution => "G-REL-4",
        }
    }

    /// 门禁名。
    pub const fn name(self) -> &'static str {
        match self {
            Gate::Reproducible => "确定性可重现率",
            Gate::Coverage => "物料清单覆盖率",
            Gate::Size => "镜像体积达标率",
            Gate::Pollution => "许可证合规（GPL/AGPL 污染率）",
        }
    }

    /// 阈值的写法。
    const fn wants(self) -> &'static str {
        match self {
            Gate::Pollution => "分子须为零",
            _ => "分子须等于分母",
        }
    }

    fn count(self, m: &Metrics) -> Count {
        match self {
            Gate::Reproducible => m.reproducible,
            Gate::Coverage => m.covered,
            Gate::Size => m.within_budget,
            Gate::Pollution => m.polluted,
        }
    }
}

/// 一条门禁的判定。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdict {
    /// 哪一条。
    pub gate: Gate,
    /// 过没过。
    pub passed: bool,
    /// 判它用的那一组分子分母。
    pub count: Count,
}

/// 没法判：这一组的数本身不对。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reject {
    /// 分母是零——这一项没有测到东西，不能当成全过。
    ZeroDenominator {
        /// 哪一条。
        gate: Gate,
    },
    /// 分子大于分母——数错了。
    OverDenominator {
        /// 哪一条。
        gate: Gate,
    },
}

impl Reject {
    /// 拒的原因，一句。
    pub fn text(self) -> String {
        match self {
            Reject::ZeroDenominator { gate } => format!("{} {}：分母是零，这一项没有测到东西", gate.id(), gate.name()),
            Reject::OverDenominator { gate } => format!("{} {}：分子大于分母，数错了", gate.id(), gate.name()),
        }
    }
}

impl std::fmt::Display for Reject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text())
    }
}

/// 判四条门禁。有一条的数不对就整份拒，返回头一条不对的（按契约的次序）。
pub fn judge(m: &Metrics) -> Result<Vec<Verdict>, Reject> {
    let mut out = Vec::with_capacity(Gate::ALL.len());
    for gate in Gate::ALL {
        let count = gate.count(m);
        if count.denominator == 0 {
            return Err(Reject::ZeroDenominator { gate });
        }
        if count.numerator > count.denominator {
            return Err(Reject::OverDenominator { gate });
        }
        let passed = if gate == Gate::Pollution { count.numerator == 0 } else { count.numerator == count.denominator };
        out.push(Verdict { gate, passed, count });
    }
    Ok(out)
}

/// 四条是不是都过了。
pub fn all_passed(verdicts: &[Verdict]) -> bool {
    verdicts.len() == Gate::ALL.len() && verdicts.iter().all(|v| v.passed)
}

/// 报告文本：一条门禁一行，末行是总结。同样的判定必得出同样的字节。
pub fn report(verdicts: &[Verdict]) -> String {
    let mut out = String::new();
    for v in verdicts {
        let mark = if v.passed { "PASS" } else { "FAIL" };
        out.push_str(&format!(
            "{} {}: {} {}/{}（{}）\n",
            v.gate.id(),
            v.gate.name(),
            mark,
            v.count.numerator,
            v.count.denominator,
            v.gate.wants()
        ));
    }
    out.push_str(if all_passed(verdicts) { "OVERALL: PASS\n" } else { "OVERALL: FAIL\n" });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    /// 四条都恰在阈值上：前三项分子等于分母，第四项分子为零。
    const fn at_threshold() -> Metrics {
        Metrics {
            reproducible: Count::new(2, 2),
            covered: Count::new(42, 42),
            within_budget: Count::new(3, 3),
            polluted: Count::new(0, 57),
        }
    }

    fn judge_with(f: impl FnOnce(&mut Metrics)) -> Result<Vec<Verdict>, Reject> {
        let mut m = at_threshold();
        f(&mut m);
        judge(&m)
    }

    #[test]
    fn four_gates_exactly_at_threshold_pass() {
        let v = judge(&at_threshold()).expect("数都合规");
        assert_eq!(v.len(), 4);
        assert_eq!(v.iter().map(|x| x.gate).collect::<Vec<_>>(), Gate::ALL.to_vec());
        assert!(v.iter().all(|x| x.passed), "{v:?}");
        assert!(all_passed(&v));
        assert_eq!(v[3].count, Count::new(0, 57), "合规那条：零乘以多大的分母都过");
    }

    #[test]
    fn one_below_the_denominator_fails_for_the_first_three() {
        for (i, name) in ["重现", "覆盖", "达标"].iter().enumerate() {
            let v = judge_with(|m| {
                let c = match i {
                    0 => &mut m.reproducible,
                    1 => &mut m.covered,
                    _ => &mut m.within_budget,
                };
                c.numerator -= 1;
            })
            .expect("数合规");
            assert!(!v[i].passed, "{name}差一个");
            assert_eq!(v[i].count.numerator, v[i].count.denominator - 1);
            assert!(v.iter().enumerate().all(|(j, x)| j == i || x.passed), "别的条不受牵连：{v:?}");
            assert!(!all_passed(&v));
        }
    }

    #[test]
    fn one_polluted_package_fails_the_fourth() {
        let v = judge_with(|m| m.polluted.numerator = 1).expect("数合规");
        assert!(!v[3].passed);
        assert_eq!((v[3].count.numerator, v[3].count.denominator), (1, 57));
        assert!(v[..3].iter().all(|x| x.passed));
        assert!(!all_passed(&v));
        // 分母只有一个且它没被污染：过
        let v = judge_with(|m| m.polluted = Count::new(0, 1)).expect("数合规");
        assert!(v[3].passed);
        // 分母只有一个且它被污染了：不过
        let v = judge_with(|m| m.polluted = Count::new(1, 1)).expect("数合规");
        assert!(!v[3].passed);
    }

    #[test]
    fn a_zero_denominator_is_rejected_for_every_gate() {
        for (i, gate) in Gate::ALL.iter().enumerate() {
            let r = judge_with(|m| {
                let c = match i {
                    0 => &mut m.reproducible,
                    1 => &mut m.covered,
                    2 => &mut m.within_budget,
                    _ => &mut m.polluted,
                };
                *c = Count::new(0, 0);
            });
            assert_eq!(r, Err(Reject::ZeroDenominator { gate: *gate }), "{gate:?}");
        }
        // 一条都没测到
        let m = Metrics {
            reproducible: Count::new(0, 0),
            covered: Count::new(0, 0),
            within_budget: Count::new(0, 0),
            polluted: Count::new(0, 0),
        };
        assert_eq!(judge(&m), Err(Reject::ZeroDenominator { gate: Gate::Reproducible }));
    }

    #[test]
    fn a_numerator_above_the_denominator_is_rejected_for_every_gate() {
        for (i, gate) in Gate::ALL.iter().enumerate() {
            let r = judge_with(|m| {
                let c = match i {
                    0 => &mut m.reproducible,
                    1 => &mut m.covered,
                    2 => &mut m.within_budget,
                    _ => &mut m.polluted,
                };
                c.numerator = c.denominator + 1;
            });
            assert_eq!(r, Err(Reject::OverDenominator { gate: *gate }), "{gate:?}");
        }
    }

    #[test]
    fn the_reject_names_the_first_bad_gate_in_contract_order() {
        // 覆盖那一条分母为零、达标那一条分子过大：头一条不对的是覆盖
        let r = judge_with(|m| {
            m.covered = Count::new(0, 0);
            m.within_budget = Count::new(9, 3);
        });
        assert_eq!(r, Err(Reject::ZeroDenominator { gate: Gate::Coverage }));
        // 同一条上两种不对：分母为零在先
        let r = judge_with(|m| m.polluted = Count::new(5, 0));
        assert_eq!(r, Err(Reject::ZeroDenominator { gate: Gate::Pollution }));
        // 前头的条不过、后头的条数不对：数不对先拒，不带着一条不过的判定出去
        let r = judge_with(|m| {
            m.reproducible.numerator = 1;
            m.polluted = Count::new(2, 1);
        });
        assert_eq!(r, Err(Reject::OverDenominator { gate: Gate::Pollution }));
    }

    #[test]
    fn the_report_is_the_same_bytes_every_time() {
        let pass = judge(&at_threshold()).unwrap();
        let a = report(&pass);
        let b = report(&judge(&at_threshold()).unwrap());
        assert_eq!(a, b, "两次发射逐字节相同");
        assert_eq!(
            a,
            "G-REL-1 确定性可重现率: PASS 2/2（分子须等于分母）\n\
             G-REL-2 物料清单覆盖率: PASS 42/42（分子须等于分母）\n\
             G-REL-3 镜像体积达标率: PASS 3/3（分子须等于分母）\n\
             G-REL-4 许可证合规（GPL/AGPL 污染率）: PASS 0/57（分子须为零）\n\
             OVERALL: PASS\n"
        );
        let fail = judge_with(|m| {
            m.covered.numerator = 41;
            m.polluted.numerator = 2;
        })
        .unwrap();
        let f = report(&fail);
        assert_eq!(
            f,
            "G-REL-1 确定性可重现率: PASS 2/2（分子须等于分母）\n\
             G-REL-2 物料清单覆盖率: FAIL 41/42（分子须等于分母）\n\
             G-REL-3 镜像体积达标率: PASS 3/3（分子须等于分母）\n\
             G-REL-4 许可证合规（GPL/AGPL 污染率）: FAIL 2/57（分子须为零）\n\
             OVERALL: FAIL\n"
        );
        assert!(!all_passed(&fail));
        // 拒的原因也是确定的文本
        let r = judge_with(|m| m.within_budget = Count::new(0, 0)).unwrap_err();
        assert_eq!(r.to_string(), "G-REL-3 镜像体积达标率：分母是零，这一项没有测到东西");
        let r = judge_with(|m| m.reproducible = Count::new(3, 2)).unwrap_err();
        assert_eq!(r.text(), "G-REL-1 确定性可重现率：分子大于分母，数错了");
        // 判定不全时总结不算过
        assert!(report(&pass[..3]).ends_with("OVERALL: FAIL\n"));
        assert!(!all_passed(&[]));
        assert_eq!(report(&[]), "OVERALL: FAIL\n");
    }

    #[test]
    fn the_gate_table_is_spelled_once() {
        assert_eq!(
            Gate::ALL.iter().map(|g| g.id()).collect::<Vec<&str>>(),
            vec!["G-REL-1", "G-REL-2", "G-REL-3", "G-REL-4"]
        );
        assert_eq!(Gate::Reproducible.name(), "确定性可重现率");
        assert_eq!(Gate::Coverage.name(), "物料清单覆盖率");
        assert_eq!(Gate::Size.name(), "镜像体积达标率");
        assert_eq!(Gate::Pollution.name(), "许可证合规（GPL/AGPL 污染率）");
    }

    #[test]
    fn big_numbers_and_ones_do_not_overflow() {
        let m = Metrics {
            reproducible: Count::new(u64::MAX, u64::MAX),
            covered: Count::new(1, 1),
            within_budget: Count::new(0, u64::MAX),
            polluted: Count::new(0, u64::MAX),
        };
        let v = judge(&m).unwrap();
        assert!(v[0].passed && v[1].passed);
        assert!(!v[2].passed, "分母那么大、一个都没达标");
        assert!(v[3].passed);
        // 分子正好是分母加一：不靠加法判，免得溢出
        let m = Metrics {
            reproducible: Count::new(u64::MAX, u64::MAX - 1),
            covered: Count::new(1, 1),
            within_budget: Count::new(1, 1),
            polluted: Count::new(0, 1),
        };
        assert_eq!(judge(&m), Err(Reject::OverDenominator { gate: Gate::Reproducible }));
        let _: String = report(&v);
    }
}
