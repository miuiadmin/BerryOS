//! 启动器进程现行的显示密度（2026-12-05 显示适配与设计令牌底座第 4 步）。
//!
//! 显示密度属于全局界面样式：面板给基准密度，用户在设置里调显示比例。启动器起机时从设置档取一次
//! （窗口管理器里那份样式也是它推进的），此后随窗口管理器下发的样式改。桌面建树、状态栏、导航带、
//! 放大动画取密度都经这里，不再各自按宽高取基准密度。没设过（宿主测试、没有 fs 的冻结相）就是面板
//! 基准密度，与 [`berry_guiproto::display_spec`] 逐值相同。
//!
//! 进程里只有启动器一个界面实例，所以用进程级的一格存放；读写在 ` Ordering::SeqCst` 上，帧循环与输入
//! 环不同拍读到的新旧值各自自洽（密度只在回桌面的那一拍换）。

use core::sync::atomic::{AtomicU32, Ordering};

use berry_guiproto::{Density, DisplaySpec};

/// 现行密度打包存放：低 16 位分子、高 16 位分母；分子为 0 即没设过。
static PACKED: AtomicU32 = AtomicU32::new(0);

/// 设现行显示密度。分子为 0 的密度按没设处理（[`Density::new`] 不产出这样的值）。
pub fn set_density(d: Density) {
    PACKED.store(u32::from(d.num) | (u32::from(d.den) << 16), Ordering::SeqCst);
}

/// 现行显示密度；没设过得 `None`。
pub fn density() -> Option<Density> {
    let v = PACKED.load(Ordering::SeqCst);
    let (num, den) = (v as u16, (v >> 16) as u16);
    if num == 0 || den == 0 {
        None
    } else {
        Some(Density { num, den })
    }
}

/// `(w, h)` 的显示规格：密度取现行的；没设过取面板基准密度（等于 `berry_guiproto::display_spec(w, h)`）。
/// 进程级形态（G5 3b-2 刀 b）：0 未声明 / 1 Watch / 2 Phone / 3 Tablet / 4 Desktop。壳启动时
/// `set_shell_kind` 一次（内核 `TierReceipt._rsv`），此后所有 [`spec_for`] 吃到——14 个调用点零改。
/// 两条路径（main.rs 的 `display_spec_at_shell` 与这里的 `spec_for`）必须同值——否则 Desktop 下
/// 主循环算 nav=0、桌面算 nav=162。
static SHELL: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);

pub fn set_shell_kind(shell: u8) {
    SHELL.store(shell, core::sync::atomic::Ordering::Relaxed);
}

pub fn shell_kind() -> u8 {
    SHELL.load(core::sync::atomic::Ordering::Relaxed)
}

/// Launcher 实际绘制的底栏。Desktop 的 `DisplaySpec::nav_h()` 仍为零，
/// 任务栏通过 SYSTEM 窗口向 WM 声明，应用读 nav_bottom，不再猜手机导航带。
pub const DESKTOP_TASKBAR_PORTRAIT_VP: u32 = 44;
pub const DESKTOP_TASKBAR_LANDSCAPE_VP: u32 = 40;

#[inline]
pub fn bottom_bar_h(spec: DisplaySpec) -> u32 {
    if spec.shell == 4 {
        spec.density.vp(if spec.landscape {
            DESKTOP_TASKBAR_LANDSCAPE_VP
        } else {
            DESKTOP_TASKBAR_PORTRAIT_VP
        })
    } else {
        spec.nav_h()
    }
}

pub fn spec_for(w: u32, h: u32) -> DisplaySpec {
    match density() {
        Some(d) => berry_guiproto::display_spec_at_shell(w, h, d, shell_kind()),
        None => {
            let mut s = berry_guiproto::display_spec(w, h);
            s.shell = shell_kind();
            s
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    static DISPLAY_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    // ── G5 3b-2 刀 b：进程级形态 → spec_for 同源 ───────────────────────────────────
    #[test]
    fn spec_for_reads_process_shell_kind() {
        let _guard = DISPLAY_TEST_LOCK.lock().unwrap();
        set_shell_kind(0);
        let base = spec_for(1080, 1920);
        let (s0, n0) = (base.status_h(), base.nav_h());
        assert!(n0 > 0, "未声明 = Phone 律");
        set_shell_kind(4);
        let dk = spec_for(1080, 1920);
        assert_eq!((dk.shell, dk.status_h(), dk.nav_h()), (4, 0, 0), "Desktop：14 个调用点经 spec_for 同吃到");
        set_shell_kind(1);
        let w = spec_for(454, 454);
        assert_eq!(w.nav_h(), 0);
        assert!(w.status_h() > 0 && w.status_h() < s0, "Watch 状态栏矮于 Phone：{} < {s0}", w.status_h());
        set_shell_kind(3);
        let t = spec_for(1600, 2560);
        assert!(t.nav_h() > 0, "Tablet 仍有手势导航");
        set_shell_kind(0); // 清——别的测试看缺省
        assert_eq!((spec_for(1080, 1920).status_h(), spec_for(1080, 1920).nav_h()), (s0, n0));
    }

    #[test]
    fn desktop_bottom_bar_is_launcher_owned() {
        let portrait = berry_guiproto::display_spec_at_shell(1080, 1920, Density::THREE, 4);
        let landscape = berry_guiproto::display_spec_at_shell(1920, 1080, Density::THREE, 4);
        assert_eq!(portrait.nav_h(), 0, "Desktop 没有额外的手机导航带");
        assert_eq!(bottom_bar_h(portrait), portrait.density.vp(DESKTOP_TASKBAR_PORTRAIT_VP));
        assert_eq!(bottom_bar_h(landscape), landscape.density.vp(DESKTOP_TASKBAR_LANDSCAPE_VP));
    }


    /// 一个测试函数走完三种状态（进程级的一格，拆成几个测试会互相串）。
    #[test]
    fn spec_follows_the_set_density_and_defaults_to_the_panel_base() {
        let _guard = DISPLAY_TEST_LOCK.lock().unwrap();
        // 先归零（分子为 0 = 没设过）：这一格是进程级的，别的测试先跑过也不许把下面
        // 「没设过」那一段跳成空测——此前那一段包在 `if density().is_none()` 里。
        set_density(Density { num: 0, den: 0 });
        assert_eq!(density(), None);
        // 没设过：面板基准密度，与 display_spec 逐值相同。
        for (w, h) in [(1080u32, 1920u32), (1920, 1080), (800, 600), (1440, 2560)] {
            let s = spec_for(w, h);
            let base = berry_guiproto::display_spec(w, h);
            assert_eq!((s.w, s.h, s.density, s.landscape), (base.w, base.h, base.density, base.landscape));
        }
        // 显示比例 140%：3 倍屏的密度 21/5，两条带随它长，朝向不变。
        set_density(Density::THREE.scale_permille(1400));
        assert_eq!(density(), Some(Density::new(21, 5)));
        let s = spec_for(1080, 1920);
        assert_eq!((s.w, s.h, s.density, s.landscape), (1080, 1920, Density::new(21, 5), false));
        assert_eq!((s.status_h(), s.nav_h()), (164, 189), "39vp and 45vp at 4.2");
        assert_eq!(spec_for(1920, 1080).landscape, true);
        // 换回基准值。
        set_density(Density::THREE);
        assert_eq!(spec_for(1080, 1920), berry_guiproto::display_spec(1080, 1920));
        assert_eq!((spec_for(1080, 1920).status_h(), spec_for(1080, 1920).nav_h()), (117, 135));
        // 零分子按没设处理。
        set_density(Density { num: 0, den: 3 });
        assert_eq!(density(), None);
        assert_eq!(spec_for(800, 600), berry_guiproto::display_spec(800, 600));
        // 收尾归零：这一格怎么来怎么走（留一个设过的值，后面读它的测试就不看设置了）。
        set_density(Density { num: 0, den: 0 });
        assert_eq!(density(), None);
    }
}
