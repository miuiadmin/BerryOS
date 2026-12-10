//! BerryOS 开机进度三件事的单源：阶段词表与真值、版式、增量绘制器。
//!
//! 依据：契约 `~/.berryos-audit/20261129-boot-modes/ev/CONTRACT.md` §6.1（词表）、§7（剖面与真值）、
//! §8（版式与增量绘制）；设计稿 `design-arch-v2.md` §2.1/§4.4、`design-algo-v2.md` §2（R1、R5）。
//!
//! 形制：`no_std`（宿主测试走 `cfg(test)`）、零分配、零全局状态、零 unsafe。三处同吃：
//! BerryBoot（无分配器的 EFI 应用，第 0 帧）、内核 ktest 形自画、guifbd 过渡宿主。
//!
//! 四个面：
//! 1. [`stage`]：[`BootStage`] 词表（号、名、表序）——[`stage::BOOT_STAGES`] 的顺序即表序，号与表序不同
//!    （自检格 30 排在 13 与 14 之间）。
//! 2. [`profile`]：三张按形态分桶的缺省剖面（每格 `hi_ms` 与归一化权重；**数值占位，主会话实测后填**）。
//! 3. [`truth`]：纯函数 [`truth`]——事件序列 → 千分率真值。真值只由事件改写（R1），1000 只由终态置（R5）。
//! 4. [`layout`] 与 [`paint`]：[`Layout::for_screen`] 版式单源；[`Renderer`] 在调用方给的 XRGB8888 切片上
//!    增量绘制——首帧整幅，之后只写条前进的列区间 `[x_prev − r, x_new)` 并重画右端盖，百分比变化才重画
//!    字模区；任何路径不整屏清屏。
//!
//! 字模来自 `berry-splashlogo`（wordmark 与百分比 HD 字模，物理文件在 `kernel/src`）。
//!
//! [`legacy`]：旧 `Milestone` 11 点表与 `Stage` 枚举、`span` 一族——已由 [`BootStage`] 取代，只为
//! `drivers/bins/vgpud` 孤儿驱动保留，在根上按原名再导出。

#![cfg_attr(not(test), no_std)]

pub mod stage;
pub use stage::{BootStage, BOOT_STAGES, DESKTOP, KTEST_SELFTEST, STAGE_COUNT};

pub mod profile;
pub use profile::{
    BootForm, Profile, StageProfile, DEFAULT_PROFILES, PERMILLE_MAX, PROFILE_KTEST_HVF, PROFILE_PROD_HVF, PROFILE_PROD_TCG,
};

pub mod truth;
pub use truth::{truth, BootEvent, EventKind, Reject, Truth, Verdict};

pub mod layout;
pub use layout::{Dirty, Layout, Rect};

pub mod paint;
pub use paint::{Renderer, BLACK, PCT_UNKNOWN, TRACK, WHITE};

pub mod legacy;
pub use legacy::{
    layout, span, span_smooth, slew, Milestone, Stage, BOOT_M_MAX, M_DESKTOP_HANDOFF, M_FIRST_REAL_SUBMIT, M_FSMGR_SPAWNED,
    M_INPUTD_SPAWNED, M_INPUT_ARMED, M_PRESENT_BACKEND_READY, M_PROGRESS_CONTROL_HANDOFF, M_SYSTEM_UI_CONNECTED,
    M_VGPU_READY, M_VNET_SPAWNED, M_WMD_SPAWNED,
};

#[cfg(test)]
mod tests {
    //! 跨模块的契约钉板。
    use super::*;

    #[test]
    fn crate_is_consistent_across_modules() {
        assert_eq!(BOOT_STAGES.len(), STAGE_COUNT);
        assert_eq!(DEFAULT_PROFILES.len(), 3);
        for p in DEFAULT_PROFILES {
            assert!(p.validate(), "{}", p.name);
            assert_eq!(p.stages.len(), BOOT_STAGES.len());
            assert_eq!(p.truth_at(BootStage::from_id(DESKTOP).unwrap()), PERMILLE_MAX);
        }
        // 根上的 `Stage` 仍是旧枚举（vgpud 兼容），新词表用 `BootStage`。
        assert_eq!(Stage::Kernel.label(), "Loading kernel");
        assert_eq!(BootStage::from_id(3).unwrap().name(), "LOADER_KERNEL");
        assert_eq!(Milestone::from_id(11).unwrap().permille(), PERMILLE_MAX);
    }

    #[test]
    fn state_types_are_small_enough_for_a_static_or_a_stack_slot() {
        // BerryBoot 与 guifbd（栈 32 KiB）都要把它们放在静态区或结构体里。
        assert!(core::mem::size_of::<Renderer>() <= 160, "{}", core::mem::size_of::<Renderer>());
        assert!(core::mem::size_of::<Layout>() <= 112, "{}", core::mem::size_of::<Layout>());
        assert!(core::mem::size_of::<Truth<'static>>() <= 96, "{}", core::mem::size_of::<Truth<'static>>());
        assert!(core::mem::size_of::<BootEvent>() <= 40, "{}", core::mem::size_of::<BootEvent>());
        assert!(core::mem::size_of::<Dirty>() <= 80, "{}", core::mem::size_of::<Dirty>());
    }
}
