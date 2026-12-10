//! boot 启动画面——ktest 形（`noktest` 缺席）的内核自画：`FB ok` 后到桌面
//! 首帧之间的进度可视。**生产形内核零像素**（开机双模式契约 §2：不进
//! [`init`]、不画条、不渲染文字；显示整形只活在用户态 guifbd）；生产形内核
//! 对显示面的唯一写入是第 0 帧不在位时的一次整屏清黑（[`clear`]）。
//!
//! ## 单模式（splash）
//! 黑底 + BERRYOS 大字 HD logo + 胶囊进度条 + 百分比数字。版式、字模、
//! 圆头几何与增量绘制全部走 `berry-bootprogress`（`Layout::for_screen` 与
//! `Renderer`）——与装载器的第 0 帧、guifbd 的开机面同一份代码，内核这里
//! 不再自带一套几何。进度 = ktest 的真实里程碑（[`step`]），一步画到真值；
//! 内核不做任何插值与定时泵（甲4、甲5 由结构保证）。
//!
//! verbose 形的滚日志面归用户态（guifbd 跟读 klog 环，`0x84` op=5）；内核
//! 不镜像串口字节上屏（`splash::mirror` 与 HAL `FB_MIRROR` 钩子 2026-11-30
//! 退役——verbose 形开不了机的根因就是那只钩子的类型错）。
//!
//! 零漂移纪律：零新增串口输出；无堆、无锁、无 IRQ 依赖（boot 单线程窗
//! 直写）；显示缺席（fb=0 或版式装不下）全部 no-op。
//! 生命周期：`init()`（FB ok 后）→ `step()` → 桌面首帧覆盖。
//!
//! 像素：ramfb XRGB8888（fmt=1），跨距按字节入参。

use berry_bootprogress::paint::{fill_rect, BLACK};
use berry_bootprogress::{Rect, Renderer};

/// splash 总里程碑数（进度分母）——ktest 形八步落在 24 格制上。
pub const TOTAL: u32 = 24;

struct State {
    fb_va: usize,
    /// 帧缓冲线性窗的字节数（跨距 × 高）。
    fb_len: usize,
    renderer: Option<Renderer>,
    /// 已到达的里程碑格（0..=TOTAL）。
    step: u32,
}

/// boot 单线程窗唯一写者。
static mut STATE: State = State {
    fb_va: 0,
    fb_len: 0,
    renderer: None,
    step: 0,
};

/// fbinfo 第 6 域编码（kernel → guifbd 传递）：0 = 非 GUI；1 = GUI+splash；
/// 2 = GUI+verbose。
pub const FBINFO_GUI_SPLASH: u64 = 1;
pub const FBINFO_GUI_VERBOSE: u64 = 2;

/// 借出整块帧缓冲（线性窗，按 WB 映射；boot 单线程窗内唯一写者）。
///
/// # Safety
/// 调用方须保证 `[fb_va, fb_va + fb_len)` 是已映射的可写线性帧缓冲。
unsafe fn fb_slice(fb_va: usize, fb_len: usize) -> &'static mut [u8] {
    // SAFETY: 由调用方保证窗已映射且可写；boot 单线程窗内无别名写者。
    unsafe { core::slice::from_raw_parts_mut(fb_va as *mut u8, fb_len) }
}

/// 初始化（`FB ok` 后一次）：建版式与绘制器，整幅首帧（黑底、wordmark、
/// 空胶囊、0%）。显示缺席或版式装不下 → 全程 no-op。
pub fn init(fb_va: usize, w: u32, h: u32, stride: u32) {
    // SAFETY: boot 单线程窗（sched::init 前唯一执行流）。
    let s = unsafe { &mut *core::ptr::addr_of_mut!(STATE) };
    s.renderer = None;
    s.step = 0;
    if fb_va == 0 || w == 0 || h == 0 || stride == 0 || stride / 4 < w {
        return;
    }
    let Some(mut r) = Renderer::new(w as usize, h as usize, (stride / 4) as usize) else {
        return;
    };
    let len = stride as usize * h as usize;
    // SAFETY: 调用方传入的是已映射的线性帧缓冲，长度覆盖整幅。
    let fb = unsafe { fb_slice(fb_va, len) };
    r.initialize(fb);
    s.fb_va = fb_va;
    s.fb_len = len;
    s.renderer = Some(r);
}

/// 里程碑推进——一步画到真值，只重画条的新增列区间与变了位的百分比。
pub fn step(n: u32) {
    // SAFETY: 同 init。
    let s = unsafe { &mut *core::ptr::addr_of_mut!(STATE) };
    if n <= s.step || n > TOTAL {
        return;
    }
    let Some(r) = s.renderer.as_mut() else {
        return;
    };
    s.step = n;
    let permille = (n * 1000 / TOTAL) as u16;
    // SAFETY: renderer 在位 ⇒ fb_va 与 fb_len 已由 init 钉成整幅线性窗。
    let fb = unsafe { fb_slice(s.fb_va, s.fb_len) };
    r.update(fb, permille);
}

/// 整屏清黑（不依赖 [`init`]——任何形态都可调）：生产形第 0 帧不在位
/// （交接帧 `fb_flags.logo_drawn == 0`：老 BerryBoot、写帧失败回退）时
/// 的唯一一次清屏——固件文字残影或 buddy 残值不得经 guifbd 首帧
/// `TRANSFER` 推上屏。不画 logo 不画条。
pub fn clear(fb_va: usize, w: u32, h: u32, stride: u32) {
    if fb_va == 0 || w == 0 || h == 0 || stride == 0 || stride / 4 < w {
        return;
    }
    let (w, h, stride_px) = (w as usize, h as usize, (stride / 4) as usize);
    // SAFETY: 调用方传入的是已映射的线性帧缓冲；只清前 h 行、每行 w 像素。
    let fb = unsafe { fb_slice(fb_va, stride_px * h) };
    fill_rect(fb, stride_px, w, h, Rect::new(0, 0, w, h), BLACK);
}
