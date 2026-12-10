//! 旧接口兼容面：`Milestone` 11 点表与 `span` 一族——**已由 [`crate::stage::BootStage`] 词表、
//! [`crate::profile`] 剖面与 [`crate::truth`] 真值函数取代**（契约 §6.1、§7），只为
//! `drivers/bins/vgpud` 孤儿驱动（`main.rs` 仍引 `Milestone`、`span`、`slew`、`layout`）保留。
//!
//! 新代码一律走 [`crate::stage`]/[`crate::truth`]；vgpud 迁走后整模块删除。
//! 旧的文字面（`Face::VerboseText`、`initialize_verbose`/`update_verbose`、`VERBOSE_LOG_MAX`）与
//! 旧 `Renderer` 构造形（持缓冲、跨距按字节）已删——内核不再渲染文字，文字面归 `berry-bootlog`。

use crate::layout::Layout;
use core::cmp::min;

/// 千分率满值（单源在 [`crate::profile::PERMILLE_MAX`]，这里只是原名再导出）。
pub use crate::profile::PERMILLE_MAX;

/// 旧 11 点里程碑表（已被词表取代；vgpud 孤儿驱动仍引）。
pub const M_VGPU_READY: u16 = 450;
pub const M_PRESENT_BACKEND_READY: u16 = 500;
pub const M_WMD_SPAWNED: u16 = 520;
pub const M_INPUT_ARMED: u16 = 560;
pub const M_INPUTD_SPAWNED: u16 = 620;
pub const M_FSMGR_SPAWNED: u16 = 650;
pub const M_VNET_SPAWNED: u16 = 680;
pub const M_PROGRESS_CONTROL_HANDOFF: u16 = 700;
pub const M_SYSTEM_UI_CONNECTED: u16 = 800;
pub const M_FIRST_REAL_SUBMIT: u16 = 900;
pub const M_DESKTOP_HANDOFF: u16 = PERMILLE_MAX;

/// 旧里程碑线上判别号上界（vgpud 的 `boot_milestones` 数组长度）。
pub const BOOT_M_MAX: u8 = 11;

/// 旧 11 点里程碑（已被 `BootStage` 取代；vgpud 孤儿驱动仍引）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Milestone {
    VgpuReady,
    PresentBackendReady,
    WmdSpawned,
    InputArmed,
    InputdSpawned,
    FsmgrSpawned,
    VnetSpawned,
    ProgressControlHandoff,
    SystemUiConnected,
    FirstRealSubmit,
    DesktopHandoff,
}

impl Milestone {
    pub const ALL: [Self; 11] = [
        Self::VgpuReady,
        Self::PresentBackendReady,
        Self::WmdSpawned,
        Self::InputArmed,
        Self::InputdSpawned,
        Self::FsmgrSpawned,
        Self::VnetSpawned,
        Self::ProgressControlHandoff,
        Self::SystemUiConnected,
        Self::FirstRealSubmit,
        Self::DesktopHandoff,
    ];

    pub const fn id(self) -> u8 {
        match self {
            Self::VgpuReady => 1,
            Self::PresentBackendReady => 2,
            Self::WmdSpawned => 3,
            Self::InputArmed => 4,
            Self::InputdSpawned => 5,
            Self::FsmgrSpawned => 6,
            Self::VnetSpawned => 7,
            Self::ProgressControlHandoff => 8,
            Self::SystemUiConnected => 9,
            Self::FirstRealSubmit => 10,
            Self::DesktopHandoff => 11,
        }
    }

    pub const fn from_id(id: u8) -> Option<Self> {
        match id {
            1 => Some(Self::VgpuReady),
            2 => Some(Self::PresentBackendReady),
            3 => Some(Self::WmdSpawned),
            4 => Some(Self::InputArmed),
            5 => Some(Self::InputdSpawned),
            6 => Some(Self::FsmgrSpawned),
            7 => Some(Self::VnetSpawned),
            8 => Some(Self::ProgressControlHandoff),
            9 => Some(Self::SystemUiConnected),
            10 => Some(Self::FirstRealSubmit),
            11 => Some(Self::DesktopHandoff),
            _ => None,
        }
    }

    pub const fn permille(self) -> u16 {
        match self {
            Self::VgpuReady => M_VGPU_READY,
            Self::PresentBackendReady => M_PRESENT_BACKEND_READY,
            Self::WmdSpawned => M_WMD_SPAWNED,
            Self::InputArmed => M_INPUT_ARMED,
            Self::InputdSpawned => M_INPUTD_SPAWNED,
            Self::FsmgrSpawned => M_FSMGR_SPAWNED,
            Self::VnetSpawned => M_VNET_SPAWNED,
            Self::ProgressControlHandoff => M_PROGRESS_CONTROL_HANDOFF,
            Self::SystemUiConnected => M_SYSTEM_UI_CONNECTED,
            Self::FirstRealSubmit => M_FIRST_REAL_SUBMIT,
            Self::DesktopHandoff => M_DESKTOP_HANDOFF,
        }
    }

    pub const fn stage(self) -> Stage {
        match self {
            Self::VgpuReady
            | Self::PresentBackendReady
            | Self::WmdSpawned
            | Self::InputArmed
            | Self::InputdSpawned
            | Self::FsmgrSpawned
            | Self::VnetSpawned => Stage::Prepare,
            Self::ProgressControlHandoff
            | Self::SystemUiConnected
            | Self::FirstRealSubmit
            | Self::DesktopHandoff => Stage::Handoff,
        }
    }

    pub const fn log_line(self) -> &'static [u8] {
        match self {
            Self::VgpuReady => b"vgpu: display ready",
            Self::PresentBackendReady => b"gpu: present backend ready",
            Self::WmdSpawned => b"wm: compositor spawned",
            Self::InputArmed => b"input: service armed",
            Self::InputdSpawned => b"input: virtio service spawned",
            Self::FsmgrSpawned => b"fs: service spawned",
            Self::VnetSpawned => b"net: service spawned",
            Self::ProgressControlHandoff => b"boot: progress handoff",
            Self::SystemUiConnected => b"shell: system ui connected",
            Self::FirstRealSubmit => b"shell: first frame submitted",
            Self::DesktopHandoff => b"desktop: ready",
        }
    }
}

/// 旧阶段枚举（已被 `BootStage` 取代；vgpud 孤儿驱动仍引）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Display,
    Verify,
    Kernel,
    Ramdisk,
    Prepare,
    Handoff,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Display => "Starting display",
            Self::Verify => "Verifying boot disk",
            Self::Kernel => "Loading kernel",
            Self::Ramdisk => "Loading system",
            Self::Prepare => "Preparing BerryOS",
            Self::Handoff => "Starting BerryOS",
        }
    }
}

/// 旧映射：把真实计数线性映到千分率区间（fail-closed：`total == 0`、`done > total`、区间不正
/// 返回 `None`）。新真值函数 [`crate::truth::Truth::push`] 的线性映射与拒收规则与此同义。
pub fn span(start: u16, end: u16, done: u64, total: u64) -> Option<u16> {
    if end > PERMILLE_MAX || start > end || total == 0 || done > total {
        return None;
    }
    let width = u32::from(end - start);
    let value = u32::from(start)
        .checked_add((width as u64 * done / total) as u32)?;
    Some(value as u16)
}

/// 旧映射的 smoothstep 形（design-algo-v2 §4.2 判定 smoothstep 是在真值上化妆，真值层改取线性；
/// 保留为可选项）。
pub fn span_smooth(start: u16, end: u16, done: u64, total: u64) -> Option<u16> {
    if end > PERMILLE_MAX || start > end || total == 0 || done > total {
        return None;
    }
    let x = (done.checked_mul(65_536)? / total).min(65_536) as u64;
    let x2 = (x * x) >> 16;
    let x3 = (x2 * x) >> 16;
    let numerator = 3 * x2 - 2 * x3;
    let width = u32::from(end - start);
    let value = u32::from(start).checked_add(
        (u64::from(width) * numerator / 65_536) as u32,
    )?;
    Some(value as u16)
}

/// 旧显示值追针（8‰/100 ms、跨度 ≥ 80‰ 立即贴齐）。design-algo-v2 §4.4 判它「一帧 61 px」是
/// 被点名的跳，整形归 `berry-progface`；vgpud 孤儿驱动仍引。
pub fn slew(prev: u16, truth: u16, dt_ms: u32) -> u16 {
    let prev = min(prev, PERMILLE_MAX);
    let truth = min(truth, PERMILLE_MAX);
    if truth <= prev {
        return prev;
    }
    let delta = u32::from(truth - prev);
    if truth == PERMILLE_MAX || delta >= 80 {
        return truth;
    }
    let ticks = (dt_ms / 100).max(1);
    let step = delta.min(ticks.saturating_mul(8)).max(1);
    prev.saturating_add(u16::try_from(step).unwrap_or(PERMILLE_MAX - prev))
}

/// 旧版式入口（vgpud 孤儿驱动仍引）：现在就是 [`Layout::for_screen`] 的别名。
pub fn layout(width: usize, height: usize) -> Option<Layout> {
    Layout::for_screen(width, height)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::BOOT_STAGES;

    #[test]
    fn legacy_milestone_table_is_kept_for_vgpud() {
        let milestones = [
            M_VGPU_READY,
            M_PRESENT_BACKEND_READY,
            M_WMD_SPAWNED,
            M_INPUT_ARMED,
            M_INPUTD_SPAWNED,
            M_FSMGR_SPAWNED,
            M_VNET_SPAWNED,
            M_PROGRESS_CONTROL_HANDOFF,
            M_SYSTEM_UI_CONNECTED,
            M_FIRST_REAL_SUBMIT,
            M_DESKTOP_HANDOFF,
        ];
        assert_eq!(milestones.len(), 11);
        assert!(milestones.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(*milestones.last().unwrap(), PERMILLE_MAX);
        assert_eq!(Milestone::ALL.len(), usize::from(BOOT_M_MAX));
        for (index, milestone) in Milestone::ALL.iter().enumerate() {
            let id = u8::try_from(index + 1).unwrap();
            assert_eq!(milestone.id(), id);
            assert_eq!(Milestone::from_id(id), Some(*milestone));
            assert_eq!(milestone.permille(), milestones[index]);
            let line = milestone.log_line();
            assert!(!line.is_empty() && line.len() <= 40 && line.iter().all(|b| b.is_ascii()));
        }
        assert_eq!(Milestone::from_id(0), None);
        assert_eq!(Milestone::from_id(BOOT_M_MAX + 1), None);
        // 旧表与新词表是两套号、各管各的：旧表 id 11（DesktopHandoff）与词表号 11（KERNEL_MM）撞号，
        // 消费者别把一个表的 id 喂给另一个表的查表。
        assert_eq!(crate::stage::BootStage::from_id(u32::from(Milestone::DesktopHandoff.id())).unwrap().name(), "KERNEL_MM");
        assert_eq!(crate::stage::BootStage::from_id(u32::from(Milestone::VgpuReady.id())).unwrap().name(), "LOADER_DISPLAY");
    }

    #[test]
    fn legacy_span_family_still_fail_closed() {
        assert_eq!(span(30, 80, 0, 10), Some(30));
        assert_eq!(span(30, 80, 5, 10), Some(55));
        assert_eq!(span(30, 80, 10, 10), Some(80));
        assert_eq!(span(30, 80, 11, 10), None);
        assert_eq!(span(30, 80, 1, 0), None);
        assert_eq!(span(80, 30, 0, 1), None);
        assert_eq!(span_smooth(30, 300, 0, 5), Some(30));
        assert_eq!(span_smooth(30, 300, 5, 5), Some(300));
        let mut prev = 0;
        for done in 0..=16 {
            let got = span_smooth(100, 200, done, 16).unwrap();
            assert!(got >= prev);
            prev = got;
        }
        assert_eq!(slew(100, 104, 100), 104);
        assert_eq!(slew(100, 190, 100), 190);
        assert_eq!(slew(500, 400, 100), 500);
        assert_eq!(slew(900, 1000, 0), 1000);
    }

    /// 两个映射同一组域门，逐条拒收：端点越千分率域、区间倒置、total 为零、done 超 total；
    /// 恰界的输入照收（端点 == 1000、start == end、done == total）。
    #[test]
    fn legacy_span_family_rejects_each_out_of_domain_input() {
        // span_smooth 的值手算：x = done × 65536 ÷ total；num = 3·(x² ≫ 16) − 2·(x³ ≫ 16)。
        // (500, 1000, 2, 4)：x = 32768 → x² ≫ 16 = 16384、x³ ≫ 16 = 8192 → num = 32768
        //   → 500 × 32768 ÷ 65536 = 250 → 750。(30, 80, 10, 10)：x = 65536 → num = 65536 → 50。
        for f in [span, span_smooth] {
            assert_eq!(f(0, PERMILLE_MAX, 0, 1), Some(0));
            assert_eq!(f(500, PERMILLE_MAX, 2, 4), Some(750));
            assert_eq!(f(PERMILLE_MAX, PERMILLE_MAX, 3, 3), Some(PERMILLE_MAX), "端点恰 1000");
            assert_eq!(f(40, 40, 7, 10), Some(40), "start == end");
            assert_eq!(f(30, 80, 10, 10), Some(80), "done == total");
            assert_eq!(f(PERMILLE_MAX + 1, PERMILLE_MAX + 1, 0, 1), None, "端点越千分率域");
            assert_eq!(f(0, PERMILLE_MAX + 1, 0, 1), None, "end 越千分率域");
            assert_eq!(f(80, 79, 0, 1), None, "区间倒置");
            assert_eq!(f(30, 80, 1, 0), None, "total 为零");
            assert_eq!(f(30, 80, 11, 10), None, "done 超 total");
        }
    }

    #[test]
    fn legacy_layout_alias_is_the_single_source() {
        for (w, h) in [(1088, 1920), (800, 600), (480, 480)] {
            let l = layout(w, h).unwrap();
            assert_eq!(Some(l), Layout::for_screen(w, h));
            assert_eq!((l.bar_y, l.bar_h), (h * 2 / 3, (h / 32).clamp(24, 40)));
        }
        assert!(layout(320, 240).is_none());
        assert_eq!(Stage::Kernel.label(), "Loading kernel");
        assert_eq!(BOOT_STAGES.len(), 21, "新词表 21 格，旧表 11 点——两套并存、各管各的");
    }

    /// 旧追针 `slew` 的四道边界（对拍五处存活后的补钉；期望值手算）：真值不领先（含相等）
    /// 原样返回；立即贴齐的两道门各自成立（跨度恰 80‰；真值到 1000，哪怕只差 1‰）；
    /// 每 100 ms 至多 8‰、不足 100 ms 也算一拍、一步不过真值。
    #[test]
    fn legacy_slew_boundaries() {
        assert_eq!(slew(40, 40, 7), 40, "真值 == 显示值不动");
        assert_eq!(slew(1000, 1000, 500), 1000);
        assert_eq!(slew(100, 180, 0), 180, "跨度恰 80‰ 立即贴齐");
        assert_eq!(slew(950, 1000, 100), 1000, "真值到 1000 立即贴齐");
        assert_eq!(slew(999, 1000, 0), 1000);
        assert_eq!(slew(0, 50, 99), 8, "不足 100 ms 算一拍");
        assert_eq!(slew(0, 50, 100), 8);
        assert_eq!(slew(0, 50, 299), 16, "两拍");
        assert_eq!(slew(0, 50, 300), 24, "三拍");
        assert_eq!(slew(0, 79, 100), 8, "跨度 79‰ 够不到贴齐门，照 8‰/拍走");
        assert_eq!(slew(0, 5, 99), 5, "一步不过真值");
        assert_eq!(slew(10, 12, 200), 12);
    }
}
