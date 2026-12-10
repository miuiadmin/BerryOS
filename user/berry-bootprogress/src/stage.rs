//! 开机阶段词表（契约 §6.1 单源，`BOOT_STAGES` 的顺序即表序）。
//!
//! 三个数各管一件事：
//! - **号**（[`BootStage::id`]）：开机事件环 `BootRec.id` 与系统调用 `boot_event` 的 `id` 原值
//!   （u32，与环记录同宽）。号不连续是刻意的：留号给后加的阶段。
//! - **表序**（[`BootStage::index`]）：剖面表与累计值的下标。号与表序不同——自检格 30 排在
//!   13 与 14 之间，因为它在时间上就发生在那里。
//! - **名**（[`BootStage::name`]）：大写蛇形词，与串口锚、契约表同形。
//!
//! 查表失败的号一律 [`BootStage::from_id`] 返回 `None`——投递方丢弃并计数，真值层（[`crate::truth`]）
//! 也拒收，两道门都开着。
//!
//! 用户态可投的范围是 20 到 28（系统调用 `boot_event` 的 `-EINVAL` 判据），见
//! [`BootStage::is_user_submittable`]；1 到 15 由内核自写（装载器五条由内核转录，见契约 §6.1）。

/// 词表长度（三张剖面表的格数）。
pub const STAGE_COUNT: usize = 21;

// 阶段号常量（投递方与内核查表用；与 `BOOT_STAGES` 逐行对表，测试钉住）。
pub const LOADER_DISPLAY: u32 = 1;
pub const LOADER_FRAME0: u32 = 2;
pub const LOADER_KERNEL: u32 = 3;
pub const LOADER_INITRD: u32 = 4;
pub const LOADER_LOAD: u32 = 5;
pub const KERNEL_ENTRY: u32 = 10;
pub const KERNEL_MM: u32 = 11;
pub const KERNEL_FB: u32 = 12;
pub const KERNEL_ROOTFS: u32 = 13;
/// 自检格阶段号：ktest 形才有，生产形剖面里权重为零（契约 §6.1 第 30 行）。
pub const KTEST_SELFTEST: u32 = 30;
pub const KERNEL_SCHED: u32 = 14;
pub const KERNEL_SVCMGR: u32 = 15;
pub const SYS_VBLK: u32 = 20;
pub const SYS_GUIFBD: u32 = 21;
pub const SYS_WMD: u32 = 22;
pub const SYS_INPUTD: u32 = 23;
pub const SYS_FS: u32 = 24;
pub const LAUNCH_SPAWN: u32 = 25;
pub const LAUNCH_READY: u32 = 26;
pub const LAUNCH_ROUTE: u32 = 27;
/// 终态阶段号：桌面首帧已呈现；1000‰ 只由它置（契约 §6.1 第 28 行、design-algo-v2 §2 R5）。
pub const DESKTOP: u32 = 28;

/// 词表的一行。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BootStage {
    /// 表序（在 [`BOOT_STAGES`] 里的下标）。
    index: u8,
    /// 阶段号（环记录 `id`）。
    id: u32,
    /// 名。
    name: &'static str,
    /// 谁写这条记录。
    writer: &'static str,
    /// 含义。
    meaning: &'static str,
}

/// 阶段词表——顺序即表序（契约 §6.1 表逐行）。
pub static BOOT_STAGES: [BootStage; STAGE_COUNT] = [
    BootStage { index: 0, id: LOADER_DISPLAY, name: "LOADER_DISPLAY", writer: "内核转录（loader_ms[0]）", meaning: "GOP 枚举完、几何定了" },
    BootStage { index: 1, id: LOADER_FRAME0, name: "LOADER_FRAME0", writer: "转录（loader_ms[1]）", meaning: "第 0 帧画好、ramfb 编程完" },
    BootStage { index: 2, id: LOADER_KERNEL, name: "LOADER_KERNEL", writer: "转录（loader_ms[2]）", meaning: "KERNEL.ELF 读完" },
    BootStage { index: 3, id: LOADER_INITRD, name: "LOADER_INITRD", writer: "转录（loader_ms[3]）", meaning: "INITRD.BIN 读完" },
    BootStage { index: 4, id: LOADER_LOAD, name: "LOADER_LOAD", writer: "转录（loader_ms[4]）", meaning: "解析、装载、mmap、EBS" },
    BootStage { index: 5, id: KERNEL_ENTRY, name: "KERNEL_ENTRY", writer: "内核", meaning: "rust_main 入口（HANDOFF ok 前后）" },
    BootStage { index: 6, id: KERNEL_MM, name: "KERNEL_MM", writer: "内核", meaning: "mm::init 后" },
    BootStage { index: 7, id: KERNEL_FB, name: "KERNEL_FB", writer: "内核", meaning: "显示几何定局（FB ok 那一点）" },
    BootStage { index: 8, id: KERNEL_ROOTFS, name: "KERNEL_ROOTFS", writer: "内核", meaning: "ROOTFS ok" },
    BootStage { index: 9, id: KTEST_SELFTEST, name: "KTEST_SELFTEST", writer: "内核", meaning: "ktest 形才有：ktest done（生产形剖面里权重为零）" },
    BootStage { index: 10, id: KERNEL_SCHED, name: "KERNEL_SCHED", writer: "内核", meaning: "sched::init 后" },
    BootStage { index: 11, id: KERNEL_SVCMGR, name: "KERNEL_SVCMGR", writer: "内核", meaning: "svcmgr 起立后" },
    BootStage { index: 12, id: SYS_VBLK, name: "SYS_VBLK", writer: "vblk", meaning: "就绪" },
    BootStage { index: 13, id: SYS_GUIFBD, name: "SYS_GUIFBD", writer: "guifbd", meaning: "扫描输出接通、开机面开始整形" },
    BootStage { index: 14, id: SYS_WMD, name: "SYS_WMD", writer: "gui-wmd", meaning: "就绪" },
    BootStage { index: 15, id: SYS_INPUTD, name: "SYS_INPUTD", writer: "gui-inputd", meaning: "就绪" },
    BootStage { index: 16, id: SYS_FS, name: "SYS_FS", writer: "svcmgr", meaning: "fsmgr 拉起（spawned 非 ready）" },
    BootStage { index: 17, id: LAUNCH_SPAWN, name: "LAUNCH_SPAWN", writer: "berry-launcher", meaning: "进程入口" },
    BootStage { index: 18, id: LAUNCH_READY, name: "LAUNCH_READY", writer: "berry-launcher", meaning: "字库、图标、布局就绪" },
    BootStage { index: 19, id: LAUNCH_ROUTE, name: "LAUNCH_ROUTE", writer: "berry-launcher", meaning: "路由与表订阅完成" },
    BootStage { index: 20, id: DESKTOP, name: "DESKTOP", writer: "berry-launcher", meaning: "桌面首帧已呈现（LAUNCH ok 同一时刻）；终态，1000 只由它置" },
];

/// 词表长度钉板（数组长度与常量同值）。
const _: () = assert!(BOOT_STAGES.len() == STAGE_COUNT);

impl BootStage {
    /// 表序。
    #[inline]
    pub const fn index(self) -> usize {
        self.index as usize
    }

    /// 阶段号（环记录 `id`）。
    #[inline]
    pub const fn id(self) -> u32 {
        self.id
    }

    /// 名。
    #[inline]
    pub const fn name(self) -> &'static str {
        self.name
    }

    /// 谁写这条记录。
    #[inline]
    pub const fn writer(self) -> &'static str {
        self.writer
    }

    /// 含义。
    #[inline]
    pub const fn meaning(self) -> &'static str {
        self.meaning
    }

    /// 号查词表；越界（含 0）返回 `None`。
    pub const fn from_id(id: u32) -> Option<Self> {
        let mut i = 0;
        while i < BOOT_STAGES.len() {
            if BOOT_STAGES[i].id == id {
                return Some(BOOT_STAGES[i]);
            }
            i += 1;
        }
        None
    }

    /// 表序查词表；越界返回 `None`。
    pub const fn from_index(index: usize) -> Option<Self> {
        if index < BOOT_STAGES.len() {
            Some(BOOT_STAGES[index])
        } else {
            None
        }
    }

    /// 终态格（词表最后一行）。
    #[inline]
    pub const fn is_terminal(self) -> bool {
        self.index as usize == STAGE_COUNT - 1
    }

    /// 用户态可投（系统调用 `boot_event` 投递面的合法 `id`：20 到 28）。
    #[inline]
    pub const fn is_user_submittable(self) -> bool {
        self.id >= 20 && self.id <= DESKTOP
    }

    /// 自检格。
    #[inline]
    pub const fn is_ktest(self) -> bool {
        self.id == KTEST_SELFTEST
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_ids_are_unique_and_table_order_is_pinned() {
        // 表序 == 数组下标，号两两不同，名两两不同。
        for (i, s) in BOOT_STAGES.iter().enumerate() {
            assert_eq!(s.index(), i);
            assert_eq!(BootStage::from_index(i), Some(*s));
            assert_eq!(BootStage::from_id(s.id()), Some(*s));
            for (j, t) in BOOT_STAGES.iter().enumerate() {
                if i != j {
                    assert_ne!(s.id(), t.id(), "号重复 {i}/{j}");
                    assert_ne!(s.name(), t.name(), "名重复 {i}/{j}");
                }
            }
        }
        // 号与表序刻意不同：自检格 30 排在 13 与 14 之间。
        assert_eq!(BOOT_STAGES[8].id(), 13);
        assert_eq!(BOOT_STAGES[9].id(), KTEST_SELFTEST);
        assert_eq!(BOOT_STAGES[10].id(), 14);
        assert_eq!(BOOT_STAGES[9].index(), 9);
        // 契约 §6.1 逐行对表（号序）。
        let ids: [u32; STAGE_COUNT] = BOOT_STAGES.map(|s| s.id());
        assert_eq!(
            ids,
            [1, 2, 3, 4, 5, 10, 11, 12, 13, 30, 14, 15, 20, 21, 22, 23, 24, 25, 26, 27, 28]
        );
        assert_eq!(STAGE_COUNT, 21);
        // 号常量与词表逐行同名（常量是投递方的入口，名是诊断面）。
        let const_name = |id: u32| match id {
            LOADER_DISPLAY => "LOADER_DISPLAY",
            LOADER_FRAME0 => "LOADER_FRAME0",
            LOADER_KERNEL => "LOADER_KERNEL",
            LOADER_INITRD => "LOADER_INITRD",
            LOADER_LOAD => "LOADER_LOAD",
            KERNEL_ENTRY => "KERNEL_ENTRY",
            KERNEL_MM => "KERNEL_MM",
            KERNEL_FB => "KERNEL_FB",
            KERNEL_ROOTFS => "KERNEL_ROOTFS",
            KTEST_SELFTEST => "KTEST_SELFTEST",
            KERNEL_SCHED => "KERNEL_SCHED",
            KERNEL_SVCMGR => "KERNEL_SVCMGR",
            SYS_VBLK => "SYS_VBLK",
            SYS_GUIFBD => "SYS_GUIFBD",
            SYS_WMD => "SYS_WMD",
            SYS_INPUTD => "SYS_INPUTD",
            SYS_FS => "SYS_FS",
            LAUNCH_SPAWN => "LAUNCH_SPAWN",
            LAUNCH_READY => "LAUNCH_READY",
            LAUNCH_ROUTE => "LAUNCH_ROUTE",
            DESKTOP => "DESKTOP",
            _ => "?",
        };
        for s in BOOT_STAGES {
            assert_eq!(s.name(), const_name(s.id()), "号 {} 的常量名与词表名不一致", s.id());
            assert_eq!(BootStage::from_id(s.id()).unwrap().name(), s.name());
        }
    }

    #[test]
    fn out_of_vocabulary_ids_are_none() {
        for bad in [0u32, 6, 9, 16, 19, 29, 31, 100, u32::MAX] {
            assert_eq!(BootStage::from_id(bad), None, "号 {bad} 不该在词表里");
        }
        assert_eq!(BootStage::from_index(STAGE_COUNT), None);
        assert_eq!(BootStage::from_index(usize::MAX), None);
    }

    #[test]
    fn only_desktop_is_terminal_and_user_range_is_20_to_28() {
        let terminal: Vec<BootStage> = BOOT_STAGES.iter().copied().filter(|s| s.is_terminal()).collect();
        assert_eq!(terminal, [BootStage::from_id(DESKTOP).unwrap()]);
        assert_eq!(terminal[0].name(), "DESKTOP");
        for s in BOOT_STAGES {
            assert_eq!(s.is_user_submittable(), (20..=28).contains(&s.id()), "{}", s.name());
            assert_eq!(s.is_ktest(), s.id() == 30);
            assert!(!s.name().is_empty() && !s.writer().is_empty() && !s.meaning().is_empty());
            assert!(s.name().bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'), "{}", s.name());
        }
    }
}
