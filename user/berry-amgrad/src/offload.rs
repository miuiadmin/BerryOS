//! pkgmgr §三 条款 2「零数据丢失自动归档（Offload Unused Apps）」的瘦身执行
//! 计划核（`.agents/plans/pkgmgr/design.md`；与 am 总体设计的 L4 归档梯度闭环——
//! 上游判定是本 crate 的 [`choose`](crate::choose)，这里只把「L4 成立」折成一份
//! **只读的释放集与保留集**）。执行面（真去释放物理块、桌面图标变灰、点击后重拉）
//! 归 pkgmgr 与 GUI，不在本核。
//!
//! ## 判定（三件缺一不产计划；另加上游梯度须恰是 L4）
//!
//! - **超过** [`COLD_APP_DAYS`](crate::COLD_APP_DAYS) 天未打开——严格大于（原文
//!   「超过 90 天」，恰 90 天不产计划）。上游 `choose` 的 L4 在第 90 天就成立，这一
//!   天的差由本核补上：上游给的是「磁盘梯度候选」，本核给的是「可执行的瘦身」。
//! - 占盘较大——契约没给数，门限由调用方给；占盘（代码 + 缓存）**不小于**门限算大。
//! - 用户已开启自动省空间。
//! - 上游梯度恰是 L4：RAM 梯度在场（L0–L3，RAM 回收先于磁盘瘦身）或没有梯度时
//!   不产计划。
//!
//! ## 计划
//!
//! 只含两份集合：释放集 = `/app/pkg/<id>` 与 `/app/cache/<id>` 的全部物理块，保留集 =
//! 加密的 `/app/data/<id>`（用户文档与登录态，原封不动）。恢复 = 重拉签名包体而不动
//! 保留集（[`on_restore`]）。应用标识拼进路径之前先过 [`app_id_ok`]——不合规的标识
//! 不产计划（路径穿越面在拼装之前就关上）。
//!
//! 家族纪律同 crate：零 unsafe、零依赖、零分配。

use crate::{COLD_APP_DAYS, Tier};

/// 版本视图根：释放集之一（代码与只读资源块）。
pub const PKG_ROOT: &str = "/app/pkg/";
/// 缓存根：释放集之一。
pub const CACHE_ROOT: &str = "/app/cache/";
/// 用户数据根：保留集（加密，原封不动）。
pub const DATA_ROOT: &str = "/app/data/";
/// 应用标识最长几个字节。
pub const APP_ID_MAX: usize = 63;
/// 一条集合路径最长几个字节：最长的根（[`CACHE_ROOT`]）加最长的标识。
pub const PATH_MAX: usize = CACHE_ROOT.len() + APP_ID_MAX;

/// 一个应用的三个集合。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Set {
    /// `/app/pkg/<id>`：释放集。
    Pkg,
    /// `/app/cache/<id>`：释放集。
    Cache,
    /// `/app/data/<id>`：保留集（加密的用户文档与登录态）。
    Data,
}

/// 判定输入：三件事实加上游梯度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input<'a> {
    /// 应用标识。
    pub app_id: &'a str,
    /// 未打开天数。
    pub idle_days: u32,
    /// 占盘字节数（代码 + 缓存）。
    pub disk_bytes: u64,
    /// 「占盘较大」的门限（字节）——契约未给数，调用方定。
    pub large_bytes: u64,
    /// 用户已在存储设置开启自动省空间。
    pub auto_save_on: bool,
    /// 上游梯度判定（[`crate::choose`] 的产物）。
    pub tier: Option<Tier>,
}

/// 一份瘦身执行计划。只读：两份集合由类型给出，不带可变状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan<'a> {
    app_id: &'a str,
}

/// 拼路径放不下时的错。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoRoom;

/// 应用标识合规：一到 [`APP_ID_MAX`] 个字节，只含字母、数字、点、下划线与连字符，
/// 不是 `.` 也不是 `..`（没有 `/`，拼进路径拆得回来）。
pub fn app_id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= APP_ID_MAX
        && id != "."
        && id != ".."
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// 瘦身执行计划：三件事实齐、上游恰是 L4、标识合规才产；否则 `None`（决策面禁造
/// 默认动作）。
pub fn plan<'a>(i: &Input<'a>) -> Option<Plan<'a>> {
    if !app_id_ok(i.app_id)
        || !i.auto_save_on
        || i.idle_days <= COLD_APP_DAYS
        || i.disk_bytes < i.large_bytes
        || i.tier != Some(Tier::L4)
    {
        return None;
    }
    Some(Plan { app_id: i.app_id })
}

impl<'a> Plan<'a> {
    /// 这份计划针对的应用标识。
    pub fn app_id(&self) -> &'a str {
        self.app_id
    }

    /// 释放集：`/app/pkg/<id>` 与 `/app/cache/<id>` 的全部物理块。
    pub fn released(&self) -> [Set; 2] {
        [Set::Pkg, Set::Cache]
    }

    /// 保留集：加密的 `/app/data/<id>`，原封不动。
    pub fn kept(&self) -> [Set; 1] {
        [Set::Data]
    }

    /// 某个集合的绝对路径，写进 `out`、回长度；放不下是 [`NoRoom`]，`out` 不动。
    pub fn path(&self, set: Set, out: &mut [u8]) -> Result<usize, NoRoom> {
        let root = match set {
            Set::Pkg => PKG_ROOT,
            Set::Cache => CACHE_ROOT,
            Set::Data => DATA_ROOT,
        };
        let need = root.len() + self.app_id.len();
        if out.len() < need {
            return Err(NoRoom);
        }
        out[..root.len()].copy_from_slice(root.as_bytes());
        out[root.len()..need].copy_from_slice(self.app_id.as_bytes());
        Ok(need)
    }
}

/// 恢复（用户点了图标）时对某个集合做什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restore {
    /// 重拉签名包体。
    Refetch,
    /// 不从任何地方恢复：缓存由应用自己重建。
    LeaveAbsent,
    /// 原封不动。
    Keep,
}

/// 恢复 = 重拉签名包体而不动保留集：代码重拉，缓存留着不管，用户数据一个字节不碰。
pub const fn on_restore(set: Set) -> Restore {
    match set {
        Set::Pkg => Restore::Refetch,
        Set::Cache => Restore::LeaveAbsent,
        Set::Data => Restore::Keep,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{choose, Facts, Leases, Pressure};

    /// 三件事实都满足、上游 L4 的输入；各测试再逐件改坏。
    fn eligible() -> Input<'static> {
        Input {
            app_id: "com.acme.app",
            idle_days: COLD_APP_DAYS + 1,
            disk_bytes: 500 * 1024 * 1024,
            large_bytes: 100 * 1024 * 1024,
            auto_save_on: true,
            tier: Some(Tier::L4),
        }
    }

    /// 让上游 `choose` 给出想要的梯度的事实。
    fn facts(idle_days: u32) -> Facts {
        Facts {
            pressure: Pressure::Med,
            just_backgrounded: false,
            occluded: false,
            bg_ms: 0,
            leases: Leases::default(),
            frozen: false,
            psi_rising: false,
            reclaim_exhausted: false,
            resident_over_cap: false,
            idle_days,
            disk_tight: true,
        }
    }

    #[test]
    fn a_cold_large_app_with_auto_save_on_gets_a_plan() {
        let i = eligible();
        assert!(plan(&i).is_some());
        // 恰到门限的占盘算大。
        let mut i = eligible();
        i.disk_bytes = i.large_bytes;
        assert!(plan(&i).is_some());
        // 上游真给 L4（RAM 面全静默、冷、磁盘紧）时闭环成立。
        let mut i = eligible();
        i.tier = choose(&facts(COLD_APP_DAYS + 1));
        assert_eq!(i.tier, Some(Tier::L4));
        assert_eq!(plan(&i).map(|p| p.app_id()), Some("com.acme.app"));
    }

    #[test]
    fn switch_off_not_cold_enough_or_too_small_makes_no_plan() {
        // 开关关闭。
        let mut i = eligible();
        i.auto_save_on = false;
        assert!(plan(&i).is_none());
        // 未超过 90 天：恰 90 天也不产（原文「超过 90 天」）——哪怕上游已在第 90 天给了 L4。
        for days in [0, COLD_APP_DAYS - 1, COLD_APP_DAYS] {
            let mut i = eligible();
            i.idle_days = days;
            assert!(plan(&i).is_none(), "{days} 天");
        }
        let mut i = eligible();
        i.idle_days = COLD_APP_DAYS;
        i.tier = choose(&facts(COLD_APP_DAYS));
        assert_eq!(i.tier, Some(Tier::L4), "上游在第 90 天就给 L4");
        assert!(plan(&i).is_none(), "本核恰 90 天不产计划");
        // 占盘低于门限：差一字节也不产。
        let mut i = eligible();
        i.disk_bytes = i.large_bytes - 1;
        assert!(plan(&i).is_none());
    }

    #[test]
    fn a_ram_tier_in_the_way_or_no_tier_makes_no_plan() {
        for tier in [Tier::L0, Tier::L1, Tier::L2, Tier::L3] {
            let mut i = eligible();
            i.tier = Some(tier);
            assert!(plan(&i).is_none(), "{tier}");
        }
        let mut i = eligible();
        i.tier = None;
        assert!(plan(&i).is_none());
        // 端到端：RAM 面一有动作，上游就不给 L4，本核跟着不产。
        let mut f = facts(400);
        f.just_backgrounded = true;
        let mut i = eligible();
        i.tier = choose(&f);
        assert_eq!(i.tier, Some(Tier::L0));
        assert!(plan(&i).is_none());
        // 上游因磁盘不紧而不给梯度：不产。
        let mut f = facts(400);
        f.disk_tight = false;
        let mut i = eligible();
        i.tier = choose(&f);
        assert_eq!(i.tier, None);
        assert!(plan(&i).is_none());
    }

    #[test]
    fn release_and_keep_sets_are_disjoint_and_cover_exactly_three_roots() {
        let p = plan(&eligible()).unwrap();
        assert_eq!(p.released(), [Set::Pkg, Set::Cache]);
        assert_eq!(p.kept(), [Set::Data]);
        for r in p.released() {
            assert!(!p.kept().contains(&r), "释放集与保留集互斥：{r:?}");
        }
        let mut out = [0u8; PATH_MAX];
        assert_eq!(p.path(Set::Pkg, &mut out), Ok("/app/pkg/com.acme.app".len()));
        assert_eq!(&out[.."/app/pkg/com.acme.app".len()], b"/app/pkg/com.acme.app");
        let n = p.path(Set::Cache, &mut out).unwrap();
        assert_eq!(&out[..n], b"/app/cache/com.acme.app");
        let n = p.path(Set::Data, &mut out).unwrap();
        assert_eq!(&out[..n], b"/app/data/com.acme.app");
        // 放不下：报错且不动 out。
        let mut small = [0xEEu8; 11];
        assert_eq!(p.path(Set::Cache, &mut small), Err(NoRoom));
        assert_eq!(small, [0xEEu8; 11]);
        let mut exact = [0xEEu8; 23];
        assert_eq!(p.path(Set::Cache, &mut exact), Ok(23));
    }

    #[test]
    fn restore_refetches_the_package_and_never_touches_the_kept_set() {
        assert_eq!(on_restore(Set::Pkg), Restore::Refetch);
        assert_eq!(on_restore(Set::Cache), Restore::LeaveAbsent);
        assert_eq!(on_restore(Set::Data), Restore::Keep);
        let p = plan(&eligible()).unwrap();
        for k in p.kept() {
            assert_eq!(on_restore(k), Restore::Keep);
        }
        for r in p.released() {
            assert_ne!(on_restore(r), Restore::Keep, "释放过的集合恢复时不会是「原封不动」");
        }
    }

    #[test]
    fn a_bad_app_id_makes_no_plan() {
        let too_long = "n".repeat(APP_ID_MAX + 1);
        for bad in ["", ".", "..", "a/b", "a\\b", "a\0b", "a b", "应用", too_long.as_str()] {
            let mut i = eligible();
            i.app_id = bad;
            assert!(plan(&i).is_none(), "{bad:?}");
            assert!(!app_id_ok(bad), "{bad:?}");
        }
        let long = "n".repeat(APP_ID_MAX);
        let mut i = eligible();
        i.app_id = &long;
        let p = plan(&i).expect("恰 63 字节合规");
        let mut out = [0u8; PATH_MAX];
        // 三个集合（含最长的 /app/cache/）对最长应用标识都必须放得进 PATH_MAX。
        assert_eq!(p.path(Set::Pkg, &mut out), Ok(PKG_ROOT.len() + APP_ID_MAX));
        assert_eq!(p.path(Set::Data, &mut out), Ok(DATA_ROOT.len() + APP_ID_MAX));
        assert_eq!(p.path(Set::Cache, &mut out), Ok(CACHE_ROOT.len() + APP_ID_MAX));
        assert_eq!(CACHE_ROOT.len() + APP_ID_MAX, PATH_MAX, "PATH_MAX 恰是最长根 + 最长标识");
        // 少一字节时最长的 Cache 路径放不下，且不动缓冲。
        let mut short = [0xEEu8; PATH_MAX - 1];
        assert_eq!(p.path(Set::Cache, &mut short), Err(NoRoom));
        assert_eq!(short, [0xEEu8; PATH_MAX - 1]);
    }
}
