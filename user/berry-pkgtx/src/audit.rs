//! 五方清单表与水位对账核（pkgmgr 契约四「五方两阶段零残留原子卸载」的验收面：
//! `.agents/plans/pkgmgr/design.md` 验收标准 3）。
//!
//! - **清单表** [`PARTIES`]：条款 1 到 5 的五方与各自要清掉的对象，落成机器可读的
//!   常量表；**表序即派发序**（与 [`Step::ALL`](crate::Step::ALL) 逐行对得上）。
//! - **对账核** [`reconcile`]：取资源水位快照（验收标准 3 点名的磁盘已用块数、
//!   `keystored` 槽数、`notifyd` 与 `workmgr` 表项数；余项由调用方补进
//!   [`Levels::extra`]）做**逐字相等**比对——差 1 也是泄漏。**日志未擦除时恒拒**：
//!   对账是清账之后的事，意图日志还在就说明事务没收尾。

use super::Step;

/// 一方：执行方与它这一步要清掉的对象。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Party {
    /// 这一步（判别值 = 零基步号，条款号 = 步号 + 1）。
    pub step: Step,
    /// 执行方。
    pub actor: &'static str,
    /// 这一步的清理对象。
    pub targets: &'static [&'static str],
}

/// 五方清单表（表序即派发序）。
pub const PARTIES: [Party; 5] = [
    Party {
        step: Step::KillJobs,
        actor: "appd",
        targets: &["Job 进程", "内存墓碑槽"],
    },
    Party {
        step: Step::RevokeRoutes,
        actor: "workmgr/notifyd/intentd",
        targets: &["定时唤醒", "屏幕通知", "快捷方式", "App Links 路由表"],
    },
    Party {
        step: Step::WipeKeys,
        actor: "keystored",
        targets: &["应用命名空间私钥", "硬件计数器槽"],
    },
    Party {
        step: Step::DestroyData,
        actor: "BerryFS",
        targets: &["/app/data/<id> Inode 子树", "/app/cache/<id> Inode 子树", "派生 FBE 目录密钥"],
    },
    Party {
        step: Step::DecrCasRefs,
        actor: "pkgmgr",
        targets: &["/data/pkg/cas/ 块引用计数"],
    },
];

/// 验收标准 3 点名的水位项数（其余由调用方补进 [`Levels::extra`]）。
pub const NAMED: usize = 4;

/// 四个点名项的名字，按 [`Levels`] 的字段序。
pub const NAMED_ITEMS: [&str; NAMED] = ["disk_used_blocks", "keystored_slots", "notifyd_entries", "workmgr_entries"];

/// 可插拔桌面环境的标准包标识（十维整顿方向 4 零残留卸载契约）。
pub const DESKTOP_ENV_PACKAGE_ID: &str = "desktop-env";

/// 可插拔桌面安装前后资源水位快照，用于校验卸载零残留。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopEnvWatermark {
    /// 活跃 GUI 守护进程数（`guifbd` / `gui-wmd` / `gui-inputd` / `berry-launcher`）。
    pub gui_proc_count: u32,
    /// 注册中的无障碍语义树槽位数。
    pub a11y_slots_active: u32,
    /// `desktop-env` 覆盖层挂载条目数。
    pub overlay_vfs_entries: u32,
    /// 字库/符号/合成器占用的缓存字节数。
    pub cache_bytes: u64,
}

/// 卸载后检测到的可插拔桌面残留项分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResidueViolation {
    /// 仍有残留 GUI 守护进程运行。
    LeakedGuiProcesses {
        /// 尚未退出的残留 GUI 进程计数。
        remaining: u32,
    },
    /// 仍有未释放的无障碍语义槽位。
    LeakedA11ySlots {
        /// 尚未回收的语义树槽位计数。
        remaining: u32,
    },
    /// 仍有未清理的覆盖层目录或文件条目。
    LeakedOverlayEntries {
        /// 尚未移除的覆盖层条目计数。
        remaining: u32,
    },
    /// 缓存字节数高于安装前基线。
    LeakedCacheBytes {
        /// 超出安装前基线的缓存字节增量。
        delta: u64,
    },
}

/// 桌面卸载后四项资源均不得高于安装前的无头基线。
/// 缓存可被回收至更低的水位；这不是通用事务 `reconcile` 的逐项等值门。
pub fn verify_desktop_env_zero_residue(
    baseline: DesktopEnvWatermark,
    after: DesktopEnvWatermark,
) -> Result<(), ResidueViolation> {
    if after.gui_proc_count > baseline.gui_proc_count {
        return Err(ResidueViolation::LeakedGuiProcesses {
            remaining: after.gui_proc_count - baseline.gui_proc_count,
        });
    }
    if after.a11y_slots_active > baseline.a11y_slots_active {
        return Err(ResidueViolation::LeakedA11ySlots {
            remaining: after.a11y_slots_active - baseline.a11y_slots_active,
        });
    }
    if after.overlay_vfs_entries > baseline.overlay_vfs_entries {
        return Err(ResidueViolation::LeakedOverlayEntries {
            remaining: after.overlay_vfs_entries - baseline.overlay_vfs_entries,
        });
    }
    if after.cache_bytes > baseline.cache_bytes {
        return Err(ResidueViolation::LeakedCacheBytes {
            delta: after.cache_bytes - baseline.cache_bytes,
        });
    }
    Ok(())
}

/// 一份资源水位快照：四个点名项加调用方补入的余项。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Levels<'a> {
    /// 磁盘已用块数。
    pub disk_used_blocks: u64,
    /// `keystored` 槽数。
    pub keystored_slots: u64,
    /// `notifyd` 表项数。
    pub notifyd_entries: u64,
    /// `workmgr` 表项数。
    pub workmgr_entries: u64,
    /// 余项（意图路由表项数、块池引用计数……由调用方定序补入；两份快照须同序同长）。
    pub extra: &'a [u64],
}

impl Levels<'_> {
    /// 项数（四个点名项加余项）。
    pub fn len(&self) -> usize {
        NAMED + self.extra.len()
    }

    /// 第 `i` 项的值；没有这一项回 `None`。
    pub fn at(&self, i: usize) -> Option<u64> {
        match i {
            0 => Some(self.disk_used_blocks),
            1 => Some(self.keystored_slots),
            2 => Some(self.notifyd_entries),
            3 => Some(self.workmgr_entries),
            _ => self.extra.get(i - NAMED).copied(),
        }
    }
}

/// 对账的错。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditErr {
    /// 意图日志还没擦除——恒拒，哪怕水位已经全等。
    LogPresent,
    /// 两份快照的项数不一样（余项不同序或不同长）。
    LengthMismatch {
        /// 基线的项数。
        baseline: usize,
        /// 现况的项数。
        now: usize,
    },
    /// 第 `item` 项不逐字相等（差 1 也是泄漏）。
    Mismatch {
        /// 项号（`< NAMED` 的是点名项，见 [`NAMED_ITEMS`]；否则是余项第 `item - NAMED` 个）。
        item: usize,
        /// 基线值。
        baseline: u64,
        /// 现况值。
        now: u64,
    },
}

/// 水位对账：日志已擦除、两份快照逐项逐字相等才过。
pub fn reconcile(log_erased: bool, baseline: &Levels<'_>, now: &Levels<'_>) -> Result<(), AuditErr> {
    if !log_erased {
        return Err(AuditErr::LogPresent);
    }
    if baseline.len() != now.len() {
        return Err(AuditErr::LengthMismatch { baseline: baseline.len(), now: now.len() });
    }
    for i in 0..baseline.len() {
        let (b, n) = (baseline.at(i).unwrap_or(0), now.at(i).unwrap_or(0));
        if b != n {
            return Err(AuditErr::Mismatch { item: i, baseline: b, now: n });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn levels<'a>(extra: &'a [u64]) -> Levels<'a> {
        Levels { disk_used_blocks: 1_000, keystored_slots: 16, notifyd_entries: 40, workmgr_entries: 7, extra }
    }

    #[test]
    fn the_table_has_exactly_five_rows_in_contract_order() {
        assert_eq!(PARTIES.len(), 5);
        assert_eq!(Step::ALL.len(), 5);
        for (i, (party, step)) in PARTIES.iter().zip(Step::ALL).enumerate() {
            assert_eq!(party.step, step, "第 {} 行的步与派发序一致", i + 1);
            assert_eq!(party.step.n() as usize, i + 1);
            assert_eq!(party.step.index(), i);
            assert_eq!(party.actor, step.actor(), "第 {} 行的执行方与步的执行方同源", i + 1);
            assert!(!party.targets.is_empty(), "第 {} 行有清理对象", i + 1);
        }
        // 与五步的清理对象逐行对上条款原文点名的东西。
        assert_eq!(PARTIES[0].targets, &["Job 进程", "内存墓碑槽"]);
        assert_eq!(PARTIES[1].targets, &["定时唤醒", "屏幕通知", "快捷方式", "App Links 路由表"]);
        assert!(PARTIES[2].targets.contains(&"硬件计数器槽"));
        assert!(PARTIES[3].targets.iter().any(|t| t.contains("/app/data/<id>")));
        assert!(PARTIES[3].targets.iter().any(|t| t.contains("/app/cache/<id>")));
        assert!(PARTIES[4].targets.iter().any(|t| t.contains("/data/pkg/cas/")));
    }

    #[test]
    fn levels_must_be_exactly_equal_and_only_after_the_log_is_erased() {
        const EXTRA: [u64; 2] = [3, 900];
        assert_eq!(reconcile(true, &levels(&EXTRA), &levels(&EXTRA)), Ok(()));
        assert_eq!(reconcile(true, &levels(&[]), &levels(&[])), Ok(()), "没有余项也行");
        // 任一项差 1（多一个、少一个都算）即拒，拒因点名是哪一项。
        for i in 0..levels(&EXTRA).len() {
            for delta in [1u64, u64::MAX] {
                let mut e = EXTRA;
                if i >= NAMED {
                    e[i - NAMED] = e[i - NAMED].wrapping_add(delta);
                }
                let mut now = levels(&e);
                match i {
                    0 => now.disk_used_blocks = now.disk_used_blocks.wrapping_add(delta),
                    1 => now.keystored_slots = now.keystored_slots.wrapping_add(delta),
                    2 => now.notifyd_entries = now.notifyd_entries.wrapping_add(delta),
                    3 => now.workmgr_entries = now.workmgr_entries.wrapping_add(delta),
                    _ => {}
                }
                now.extra = &e;
                let base = levels(&EXTRA).at(i).unwrap();
                let name = if i < NAMED { NAMED_ITEMS[i] } else { "extra" };
                assert_eq!(
                    reconcile(true, &levels(&EXTRA), &now),
                    Err(AuditErr::Mismatch { item: i, baseline: base, now: base.wrapping_add(delta) }),
                    "第 {i} 项（{name}）差 {delta}"
                );
            }
        }
        // 日志没擦：恒拒——哪怕水位全等，也哪怕水位还不等。
        assert_eq!(reconcile(false, &levels(&EXTRA), &levels(&EXTRA)), Err(AuditErr::LogPresent));
        let mut leaky = levels(&EXTRA);
        leaky.keystored_slots += 1;
        assert_eq!(reconcile(false, &levels(&EXTRA), &leaky), Err(AuditErr::LogPresent));
        // 余项不同长：拒。
        assert_eq!(
            reconcile(true, &levels(&EXTRA), &levels(&EXTRA[..1])),
            Err(AuditErr::LengthMismatch { baseline: 6, now: 5 })
        );
        assert_eq!(
            reconcile(true, &levels(&[]), &levels(&EXTRA)),
            Err(AuditErr::LengthMismatch { baseline: 4, now: 6 })
        );
    }

    #[test]
    fn desktop_env_zero_residue_audit_rejects_any_leak() {
        assert_eq!(DESKTOP_ENV_PACKAGE_ID, "desktop-env");
        let base = DesktopEnvWatermark {
            gui_proc_count: 0,
            a11y_slots_active: 0,
            overlay_vfs_entries: 0,
            cache_bytes: 1024,
        };
        assert_eq!(verify_desktop_env_zero_residue(base, base), Ok(()));
        assert_eq!(verify_desktop_env_zero_residue(base, DesktopEnvWatermark { cache_bytes: 1023, ..base }), Ok(()));
        assert_eq!(
            verify_desktop_env_zero_residue(
                base,
                DesktopEnvWatermark { gui_proc_count: 1, ..base }
            ),
            Err(ResidueViolation::LeakedGuiProcesses { remaining: 1 })
        );
        assert_eq!(
            verify_desktop_env_zero_residue(
                base,
                DesktopEnvWatermark { a11y_slots_active: 2, ..base }
            ),
            Err(ResidueViolation::LeakedA11ySlots { remaining: 2 })
        );
        assert_eq!(
            verify_desktop_env_zero_residue(
                base,
                DesktopEnvWatermark { overlay_vfs_entries: 3, ..base }
            ),
            Err(ResidueViolation::LeakedOverlayEntries { remaining: 3 })
        );
        assert_eq!(
            verify_desktop_env_zero_residue(
                base,
                DesktopEnvWatermark { cache_bytes: 2048, ..base }
            ),
            Err(ResidueViolation::LeakedCacheBytes { delta: 1024 })
        );
    }
}
