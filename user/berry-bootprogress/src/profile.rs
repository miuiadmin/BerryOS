//! 剖面：每阶段的期望时长上界 `hi_ms` 与归一化权重（‰），按形态分桶三张编译期缺省表。
//!
//! 三张表都是实测值，取法同一条（样本与来路见各表头注）：每格时长取样本各靴的最大值乘
//! 1.5 加 5 毫秒；权重 = `hi_ms` 归一化到 1000‰（最大余数法、每格至少 1‰，`hi_ms == 0`
//! 的格权重 0，每格 1‰ 的地板撑爆总和时多出来的全从上界最大的那一格扣）。三张表都只有 [`Profile::stages`] 两列要按实测
//! 换，其余都是推导——换数只改这两列。
//!
//! 换数时末格 DESKTOP 只算到桌面首帧到达为止，不把揭幕动画算进去：条的扫程取「可见段
//! 上界 ÷ 2」而可见段含末格——动画越长、末格上界越大、扫程越长、动画又越长，照含动画的
//! 实测换一次数就慢一档。
//!
//! 桶键（契约 §7）：`noktest` 在席 = 生产形，`opt/berry/accel` 值 = 加速器；ktest-tcg 退
//! ktest-hvf（形态优先于速度）。本刀不做历史学习与持久化。
//!
//! 不变量（[`Profile::validate`]，三张表都在编译期钉住）：权重和恰为 1000、累计单调不减、
//! 末格累计 == 1000、末格之前累计 ≤ 999（design-algo-v2 §2 R5：非终态里程碑的累计值到不了
//! 1000）、生产形表里自检格权重为 0。

use crate::stage::{BootStage, STAGE_COUNT};

/// 千分率满值。
pub const PERMILLE_MAX: u16 = 1000;

/// 一格的剖面：期望时长上界与权重。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StageProfile {
    /// 该阶段的期望时长上界（毫秒）。0 = 没有资料（时间曲线退化，慢段旗按缺省阈值判）。
    pub hi_ms: u32,
    /// 归一化权重（‰）：该阶段在条上占的宽度。
    pub weight: u16,
}

/// 一张剖面表：按表序一格一行。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Profile {
    /// 形态名（小写 kebab）。
    pub name: &'static str,
    /// 自检形（ktest 格有权重）还是生产形。
    pub ktest: bool,
    /// 按表序的格（与 [`crate::stage::BOOT_STAGES`] 对齐）。
    pub stages: [StageProfile; STAGE_COUNT],
}

/// 缺省剖面：生产形、hvf（桶未知时的缺省）。2026-12-01 实测填入。
///
/// - 样本：整合镜像（剥自检、固件等待归零、启动器急装）在同一宿主上的 8 靴。
/// - 来路：guifbd 的事件环自证行 `bootev:`（每阶段号最近一条记录的时刻）加 `bootface:`
///   行的 `fin=`（桌面首帧到达）。首格的时长就是它自己的时刻——客钟零点是虚机复位，
///   这一格是固件加装载器起立。
/// - 末格 DESKTOP 算到桌面首帧到达为止（理由见模块头）。
pub static PROFILE_PROD_HVF: Profile = Profile {
    name: "prod-hvf",
    ktest: false,
    stages: [
        StageProfile { hi_ms: 551, weight: 540 }, // LOADER_DISPLAY
        StageProfile { hi_ms: 11, weight: 11 },   // LOADER_FRAME0
        StageProfile { hi_ms: 30, weight: 29 },   // LOADER_KERNEL
        StageProfile { hi_ms: 90, weight: 88 },   // LOADER_INITRD
        StageProfile { hi_ms: 21, weight: 20 },   // LOADER_LOAD
        StageProfile { hi_ms: 5, weight: 5 },     // KERNEL_ENTRY
        StageProfile { hi_ms: 11, weight: 11 },   // KERNEL_MM
        StageProfile { hi_ms: 6, weight: 6 },     // KERNEL_FB
        StageProfile { hi_ms: 32, weight: 31 },   // KERNEL_ROOTFS
        StageProfile { hi_ms: 0, weight: 0 },     // KTEST_SELFTEST
        StageProfile { hi_ms: 8, weight: 8 },     // KERNEL_SCHED
        StageProfile { hi_ms: 11, weight: 11 },   // KERNEL_SVCMGR
        StageProfile { hi_ms: 17, weight: 17 },   // SYS_VBLK
        StageProfile { hi_ms: 23, weight: 22 },   // SYS_GUIFBD
        StageProfile { hi_ms: 8, weight: 8 },     // SYS_WMD
        StageProfile { hi_ms: 6, weight: 6 },     // SYS_INPUTD
        StageProfile { hi_ms: 8, weight: 8 },     // SYS_FS
        StageProfile { hi_ms: 17, weight: 17 },   // LAUNCH_SPAWN
        StageProfile { hi_ms: 99, weight: 97 },   // LAUNCH_READY
        StageProfile { hi_ms: 6, weight: 6 },     // LAUNCH_ROUTE
        StageProfile { hi_ms: 60, weight: 59 },   // DESKTOP
    ],
};

/// 缺省剖面：生产形、tcg。2026-12-01 实测填入，取法同 `PROFILE_PROD_HVF`，样本 3 靴（启动器
/// 急装之后，加速键缺席——照 berry CLI 的 tcg 档，显示服务落进这一桶）。
///
/// 剥自检之后生产形的 tcg 靴只有两三秒（此前一百六十多秒，大头是用户态走查触发的整机
/// 冻结）；样本取在宿主载荷 6 到 7 的时候，三靴到 `LAUNCH ok` 2.33 到 2.48 秒。
pub static PROFILE_PROD_TCG: Profile = Profile {
    name: "prod-tcg",
    ktest: false,
    stages: [
        StageProfile { hi_ms: 1017, weight: 327 }, // LOADER_DISPLAY
        StageProfile { hi_ms: 23, weight: 7 },     // LOADER_FRAME0
        StageProfile { hi_ms: 33, weight: 11 },    // LOADER_KERNEL
        StageProfile { hi_ms: 104, weight: 33 },   // LOADER_INITRD
        StageProfile { hi_ms: 38, weight: 12 },    // LOADER_LOAD
        StageProfile { hi_ms: 5, weight: 2 },      // KERNEL_ENTRY
        StageProfile { hi_ms: 12, weight: 4 },     // KERNEL_MM
        StageProfile { hi_ms: 9, weight: 3 },      // KERNEL_FB
        StageProfile { hi_ms: 150, weight: 48 },   // KERNEL_ROOTFS
        StageProfile { hi_ms: 0, weight: 0 },      // KTEST_SELFTEST
        StageProfile { hi_ms: 8, weight: 2 },      // KERNEL_SCHED
        StageProfile { hi_ms: 15, weight: 5 },     // KERNEL_SVCMGR
        StageProfile { hi_ms: 99, weight: 32 },    // SYS_VBLK
        StageProfile { hi_ms: 21, weight: 7 },     // SYS_GUIFBD
        StageProfile { hi_ms: 17, weight: 5 },     // SYS_WMD
        StageProfile { hi_ms: 24, weight: 8 },     // SYS_INPUTD
        StageProfile { hi_ms: 36, weight: 12 },    // SYS_FS
        StageProfile { hi_ms: 102, weight: 33 },   // LAUNCH_SPAWN
        StageProfile { hi_ms: 561, weight: 180 },  // LAUNCH_READY
        StageProfile { hi_ms: 6, weight: 2 },      // LAUNCH_ROUTE
        StageProfile { hi_ms: 830, weight: 267 },  // DESKTOP
    ],
};

/// 缺省剖面：自检形、hvf（ktest-tcg 也退这张）。2026-12-01 实测填入，取法同
/// `PROFILE_PROD_HVF`，样本 3 靴。
///
/// 一分四十八秒一靴：图形自检一段 61 秒落在文件服务就绪那一格（563‰），图形起来之后的
/// 自检走查一段 40 秒落在启动器就绪那一格（373‰）。首格 3‰、自检格 44‰，其余十七格每格
/// 1‰——其中十四格的原始份额不足 1‰，是地板撑出来的，多出来的全从文件服务就绪那一格出。
pub static PROFILE_KTEST_HVF: Profile = Profile {
    name: "ktest-hvf",
    ktest: true,
    stages: [
        StageProfile { hi_ms: 488, weight: 3 },     // LOADER_DISPLAY
        StageProfile { hi_ms: 12, weight: 1 },      // LOADER_FRAME0
        StageProfile { hi_ms: 26, weight: 1 },      // LOADER_KERNEL
        StageProfile { hi_ms: 87, weight: 1 },      // LOADER_INITRD
        StageProfile { hi_ms: 21, weight: 1 },      // LOADER_LOAD
        StageProfile { hi_ms: 5, weight: 1 },       // KERNEL_ENTRY
        StageProfile { hi_ms: 9, weight: 1 },       // KERNEL_MM
        StageProfile { hi_ms: 5, weight: 1 },       // KERNEL_FB
        StageProfile { hi_ms: 32, weight: 1 },      // KERNEL_ROOTFS
        StageProfile { hi_ms: 7175, weight: 44 },   // KTEST_SELFTEST
        StageProfile { hi_ms: 42, weight: 1 },      // KERNEL_SCHED
        StageProfile { hi_ms: 11, weight: 1 },      // KERNEL_SVCMGR
        StageProfile { hi_ms: 309, weight: 1 },     // SYS_VBLK
        StageProfile { hi_ms: 21, weight: 1 },      // SYS_GUIFBD
        StageProfile { hi_ms: 9, weight: 1 },       // SYS_WMD
        StageProfile { hi_ms: 6, weight: 1 },       // SYS_INPUTD
        StageProfile { hi_ms: 92490, weight: 563 }, // SYS_FS
        StageProfile { hi_ms: 197, weight: 1 },     // LAUNCH_SPAWN
        StageProfile { hi_ms: 60404, weight: 373 }, // LAUNCH_READY
        StageProfile { hi_ms: 5, weight: 1 },       // LAUNCH_ROUTE
        StageProfile { hi_ms: 221, weight: 1 },     // DESKTOP
    ],
};

/// 三张缺省表（下标即 [`BootForm`] 的值）。
pub static DEFAULT_PROFILES: [Profile; 3] = [PROFILE_PROD_HVF, PROFILE_PROD_TCG, PROFILE_KTEST_HVF];

/// 开机形态（桶键）。ktest-tcg 退 ktest-hvf，所以只有三桶。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(usize)]
pub enum BootForm {
    /// 生产形、hvf（桶未知时的缺省）。
    ProdHvf = 0,
    /// 生产形、tcg。
    ProdTcg = 1,
    /// 自检形、hvf（ktest-tcg 也退这张）。
    KtestHvf = 2,
}

impl BootForm {
    /// 桶键 → 形态：`noktest` 在席 = 生产形；`tcg` 真 = 纯软件模拟。加速键的事实源是内核的
    /// 「`opt/berry/accel` 在席」位（berry CLI 的硬件加速档注 `hvf`、tcg 档不注键），所以键缺席
    /// 落 tcg 桶。design-algo-v2 §1.4 写的是「两个键都缺席的真机按生产形 hvf 处理」，今天还
    /// 没有接：没有 fw_cfg 的机器两个键都读不到，判成自检形——真机接上判据时这里要一并改。
    #[inline]
    pub const fn detect(noktest: bool, tcg: bool) -> Self {
        if noktest {
            if tcg { Self::ProdTcg } else { Self::ProdHvf }
        } else {
            Self::KtestHvf
        }
    }

    /// 形态名（小写 kebab）。
    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ProdHvf => "prod-hvf",
            Self::ProdTcg => "prod-tcg",
            Self::KtestHvf => "ktest-hvf",
        }
    }

    /// 该形态的缺省剖面。
    #[inline]
    pub const fn profile(self) -> &'static Profile {
        match self {
            Self::ProdHvf => &PROFILE_PROD_HVF,
            Self::ProdTcg => &PROFILE_PROD_TCG,
            Self::KtestHvf => &PROFILE_KTEST_HVF,
        }
    }
}

impl Profile {
    /// 累计值：`cum[i]` = 完成第 i 格（表序）的真值（‰）。末格恒为 1000。
    pub const fn cumulative(&self) -> [u16; STAGE_COUNT] {
        let mut out = [0u16; STAGE_COUNT];
        let mut acc: u32 = 0;
        let mut i = 0;
        while i < STAGE_COUNT {
            acc += self.stages[i].weight as u32;
            out[i] = acc as u16;
            i += 1;
        }
        out
    }

    /// 完成某格的真值（‰）；末格 1000。
    #[inline]
    pub fn truth_at(&self, stage: BootStage) -> u16 {
        self.cumulative()[stage.index()]
    }

    /// 全部格的期望时长上界之和（毫秒）。
    pub const fn total_hi_ms(&self) -> u64 {
        let mut acc: u64 = 0;
        let mut i = 0;
        while i < STAGE_COUNT {
            acc += self.stages[i].hi_ms as u64;
            i += 1;
        }
        acc
    }

    /// 不变量：权重和 == 1000、累计单调不减、末格 == 1000、末格之前 ≤ 999、生产形自检格权重 0、
    /// 自检形自检格有权重。
    pub const fn validate(&self) -> bool {
        let mut i = 0;
        let mut acc: u32 = 0;
        let mut ok = true;
        while i < STAGE_COUNT {
            let w = self.stages[i].weight as u32;
            if w > PERMILLE_MAX as u32 {
                ok = false;
            }
            acc += w;
            if acc > PERMILLE_MAX as u32 {
                ok = false;
            }
            if i == STAGE_COUNT - 1 {
                if acc != PERMILLE_MAX as u32 {
                    ok = false;
                }
            } else if acc >= PERMILLE_MAX as u32 {
                // 末格之前到不了 1000（R5）。
                ok = false;
            }
            i += 1;
        }
        // 自检格：生产形 0、自检形 ≥ 1。
        let ktest_idx = match BootStage::from_id(crate::stage::KTEST_SELFTEST) {
            Some(s) => s.index(),
            None => STAGE_COUNT,
        };
        if ktest_idx < STAGE_COUNT {
            let w = self.stages[ktest_idx].weight;
            if self.ktest == (w == 0) {
                ok = false;
            }
        } else {
            ok = false;
        }
        ok
    }
}

// 三张缺省表编译期钉板：改数改坏 here 就编不过。
const _: () = assert!(PROFILE_PROD_HVF.validate(), "prod-hvf 剖面不变量");
const _: () = assert!(PROFILE_PROD_TCG.validate(), "prod-tcg 剖面不变量");
const _: () = assert!(PROFILE_KTEST_HVF.validate(), "ktest-hvf 剖面不变量");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_sum_to_1000_and_cumulative_is_monotone() {
        for p in DEFAULT_PROFILES {
            let sum: u32 = p.stages.iter().map(|s| u32::from(s.weight)).sum();
            assert_eq!(sum, 1000, "{} 权重和", p.name);
            let cum = p.cumulative();
            assert!(cum.windows(2).all(|w| w[0] <= w[1]), "{} 累计单调", p.name);
            assert_eq!(cum[STAGE_COUNT - 1], 1000, "{} 末格", p.name);
            assert!(cum[..STAGE_COUNT - 1].iter().all(|&c| c <= 999), "{} 末格之前 ≤ 999", p.name);
            assert!(p.validate(), "{} validate", p.name);
            assert_eq!(p.stages.len(), crate::stage::BOOT_STAGES.len());
            // 名与形态一致。
            assert_eq!(BootForm::ProdHvf.profile().name, "prod-hvf");
            assert_eq!(BootForm::ProdTcg.profile().name, "prod-tcg");
            assert_eq!(BootForm::KtestHvf.profile().name, "ktest-hvf");
        }
    }

    #[test]
    fn ktest_stage_weight_follows_form() {
        let ktest = BootStage::from_id(crate::stage::KTEST_SELFTEST).unwrap();
        assert_eq!(PROFILE_PROD_HVF.stages[ktest.index()].weight, 0);
        assert_eq!(PROFILE_PROD_HVF.stages[ktest.index()].hi_ms, 0);
        assert!(PROFILE_KTEST_HVF.stages[ktest.index()].weight >= 1);
        // 自检格累计 == 前一格累计（空格不改真值）。
        let cum = PROFILE_PROD_HVF.cumulative();
        assert_eq!(cum[ktest.index()], cum[ktest.index() - 1]);
    }

    #[test]
    fn form_detection_and_tables_are_sane() {
        assert_eq!(BootForm::detect(true, false), BootForm::ProdHvf);
        assert_eq!(BootForm::detect(true, true), BootForm::ProdTcg);
        assert_eq!(BootForm::detect(false, false), BootForm::KtestHvf);
        assert_eq!(BootForm::detect(false, true), BootForm::KtestHvf);
        assert_eq!(BootForm::ProdHvf.name(), "prod-hvf");
        // 三张表：总时长有限且非零；每格 hi 装得进 u32；上界为零的格恰是生产形的自检格（自检形没有零上界的格）。
        for p in DEFAULT_PROFILES {
            assert!(p.total_hi_ms() > 0, "{}", p.name);
            assert!(p.stages.iter().all(|s| s.hi_ms < 3_600_000), "{} hi_ms 上限一小时", p.name);
            assert_eq!(p.truth_at(BootStage::from_index(STAGE_COUNT - 1).unwrap()), 1000);
            let ktest_idx = BootStage::from_id(crate::stage::KTEST_SELFTEST).unwrap().index();
            for (i, s) in p.stages.iter().enumerate() {
                assert!(s.hi_ms > 0 || s.weight == 0, "{}：零上界的格不该有权重", p.name);
                assert_eq!(s.hi_ms == 0, !p.ktest && i == ktest_idx, "{}：第 {} 格的上界是 {}，只有生产形的自检格才该是零", p.name, i, s.hi_ms);
            }
        }
    }

    /// 权重 = 上界归一化到 1000‰（最大余数法、每格至少 1‰、零上界零权重、地板撑爆总和时
    /// 多出来的全从上界最大的那一格扣）：拿表里的 `hi_ms` 按这条取法重算，三张表逐格
    /// 相同——换数时只改上界、权重抄错在这里红。
    #[test]
    fn weights_are_the_upper_bounds_normalised() {
        for p in DEFAULT_PROFILES {
            let hi: Vec<u64> = p.stages.iter().map(|s| u64::from(s.hi_ms)).collect();
            let total: u64 = hi.iter().sum();
            let scaled: Vec<u64> = hi.iter().map(|&h| h * 1000).collect();
            let mut w: Vec<u32> = hi.iter().zip(&scaled).map(|(&h, &r)| if h == 0 { 0 } else { ((r / total) as u32).max(1) }).collect();
            let mut order: Vec<usize> = (0..hi.len()).filter(|&i| hi[i] > 0).collect();
            let sum: u32 = w.iter().sum();
            if let Some(left) = 1000u32.checked_sub(sum) {
                // 余数给余项最大的格（同一个总和下等价于比小数部分），同余按表序。
                order.sort_by(|&a, &b| (scaled[b] % total).cmp(&(scaled[a] % total)));
                for &i in &order[..left as usize] {
                    w[i] += 1;
                }
            } else {
                // 每格 1‰ 的地板撑爆了总和：多出来的全从上界最大的那一格扣（那一格的份额远大于超出的量）。
                let big = order.iter().copied().max_by_key(|&i| hi[i]).expect("有上界非零的格");
                let over = sum - 1000;
                assert!(u32::from(p.stages[big].weight) > over, "{}", p.name);
                w[big as usize] -= over;
            }
            for (i, s) in p.stages.iter().enumerate() {
                assert_eq!(u32::from(s.weight), w[i], "{} 第 {} 格（上界 {}）", p.name, i, s.hi_ms);
            }
        }
    }

    /// 坏表必须被 validate 拒掉——每条不变量一个反例。
    #[test]
    fn validate_rejects_broken_tables() {
        const fn with_weight(mut p: Profile, idx: usize, w: u16) -> Profile {
            p.stages[idx].weight = w;
            p
        }
        let last = STAGE_COUNT - 1;
        let ktest_idx = BootStage::from_id(crate::stage::KTEST_SELFTEST).unwrap().index();
        let wl = PROFILE_PROD_HVF.stages[last].weight;
        // 权重和 999 与 1001：只动末格一格。
        assert!(!with_weight(PROFILE_PROD_HVF, last, wl - 1).validate(), "权重和 999");
        assert!(!with_weight(PROFILE_PROD_HVF, last, wl + 1).validate(), "权重和 1001");
        // 末格之前到 1000（R5）：总和仍 1000——末格的权重并给前一格、末格归零，只有 R5 被破。
        {
            let mut p = PROFILE_PROD_HVF;
            p.stages[last - 1].weight += p.stages[last].weight;
            p.stages[last].weight = 0;
            assert_eq!(p.stages.iter().map(|s| u32::from(s.weight)).sum::<u32>(), 1000, "总和不变");
            assert!(!p.validate(), "末格之前累计到 1000 应被拒");
        }
        // 生产形自检格有权重。
        assert!(!with_weight(PROFILE_PROD_HVF, ktest_idx, 1).validate());
        // 自检形自检格零权重。
        assert!(!with_weight(PROFILE_KTEST_HVF, ktest_idx, 0).validate());
    }

    /// 对拍存活分诊补钉：权重上界含等号——恰 1000 落在末格是合法表（全部权重压在末格）；
    /// 落在末格之前由「末格之前到不了 1000」那条拒，不由权重上界拒。
    #[test]
    fn validate_accepts_the_full_weight_on_the_last_stage_only() {
        let mut p = PROFILE_PROD_HVF;
        for s in &mut p.stages {
            s.weight = 0;
        }
        p.stages[STAGE_COUNT - 1].weight = PERMILLE_MAX;
        assert!(p.validate(), "全部权重压在末格");
        p.stages[STAGE_COUNT - 1].weight = 0;
        p.stages[0].weight = PERMILLE_MAX;
        assert!(!p.validate(), "权重 1000 在首格：末格之前到了 1000");
        p.stages[0].weight = PERMILLE_MAX + 1;
        assert!(!p.validate(), "权重 1001 越域");
    }
}
