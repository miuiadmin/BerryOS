//! 窗口生命周期、安全区协商与 `berry-appwin` 安全包装。
//!
//! 隐藏 `berry_sys` 通道收发、`FRAME_VA` 硬编码与 `gp::encode_*` 细节；
//! 宿主单测经 trait 注入模拟 RPC 验证铺到边建窗与安全区刷新逻辑。

use berry_appwin::{AppWin, WinErr};
use berry_guiproto as gp;

pub use gp::Rect;

use crate::metrics::{SafeInsets, ShellKind, WindowMetrics};

/// 窗口运行时配置。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowConfig {
    pub shell: ShellKind,
    pub light_status_ink: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            shell: ShellKind::Mobile,
            light_status_ink: false,
        }
    }
}

/// 窗口错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowError {
    /// 未授予图形展示句柄。
    NoDisplayHandle,
    /// `AppWin` 协议层建窗失败。
    CreateFailed(WinErr),
}

impl From<WinErr> for WindowError {
    fn from(e: WinErr) -> Self {
        WindowError::CreateFailed(e)
    }
}

/// 封装后的窗口会话（向应用提供安全区、表面编号与显示度量，不裸露系统 Handle）。
pub struct AppWindow {
    inner: AppWin,
    shell: ShellKind,
}

impl AppWindow {
    /// 以 `AppWin` 实例构造包装器（可由平台入口或测试夹具注入）。
    pub fn from_appwin(inner: AppWin, shell: ShellKind) -> Self {
        Self { inner, shell }
    }

    pub fn surface_id(&self) -> u32 {
        self.inner.surface_id()
    }

    pub fn viewport(&self) -> (u32, u32) {
        self.inner.viewport()
    }

    pub fn safe_insets(&self) -> SafeInsets {
        if self.shell == ShellKind::Desktop {
            SafeInsets::default()
        } else {
            SafeInsets::from(self.inner.insets())
        }
    }

    pub fn metrics(&self) -> WindowMetrics {
        let (w, h) = self.inner.viewport();
        WindowMetrics::from_effective_density(self.shell, w, h, self.inner.density(), self.safe_insets())
    }

    /// 供主循环消费的新建窗口，底层走 `AppWin::create_edge_to_edge`。
    pub fn open_edge_to_edge(
        hw: berry_sys::Handle,
        disp_w: u16,
        disp_h: u16,
        now_ns: u64,
        rpc: berry_appwin::RpcFn,
        cfg: WindowConfig,
    ) -> Result<Self, WindowError> {
        if hw == 0 {
            return Err(WindowError::NoDisplayHandle);
        }
        let ink = AppWin::bar_ink_bits(cfg.light_status_ink);
        let win = AppWin::create_edge_to_edge(hw, disp_w, disp_h, now_ns, rpc, ink)?;
        Ok(Self { inner: win, shell: cfg.shell })
    }

    pub fn set_bar_ink(&mut self, hw: berry_sys::Handle, rpc: berry_appwin::RpcFn, light_ink: bool) -> bool {
        let ink = AppWin::bar_ink_bits(light_ink);
        self.inner.set_bar_style(hw, rpc, ink).is_some()
    }
}

/// 辅助计算单行跨度（4 字节对齐，隐藏在 SDK 内防止应用手算 stride 越界）。
#[inline]
pub const fn framebuffer_stride_bytes(width_px: u32) -> usize {
    (width_px as usize).saturating_mul(4)
}

/// 零溢出校验计算单行跨度（4 字节对齐）；溢出 `usize` 时返回 `None`。
#[inline]
pub const fn checked_framebuffer_stride_bytes(width_px: u32) -> Option<usize> {
    (width_px as usize).checked_mul(4)
}

/// 渲染表面几何与帧步调配置（零溢出校验，禁止应用手算 stride / buffer 字节数）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RenderConfig {
    pub width: u32,
    pub height: u32,
    pub stride_bytes: usize,
    pub vsync_ns: u64,
}

impl RenderConfig {
    /// 默认 60Hz VSync 帧间隔（纳秒）。
    pub const DEFAULT_VSYNC_NS: u64 = 16_666_667;

    /// 以给定像素尺寸与 VSync 周期构造渲染配置；步距或总缓冲字节数溢出时返回 `None`。
    pub const fn new(width: u32, height: u32, vsync_ns: u64) -> Option<Self> {
        let Some(stride_bytes) = checked_framebuffer_stride_bytes(width) else {
            return None;
        };
        if stride_bytes.checked_mul(height as usize).is_none() {
            return None;
        }
        Some(Self {
            width,
            height,
            stride_bytes,
            vsync_ns,
        })
    }

    /// 从窗口当前视口与 VSync 周期构造渲染配置。
    pub fn from_window(win: &AppWindow, vsync_ns: u64) -> Option<Self> {
        let (w, h) = win.viewport();
        Self::new(w, h, vsync_ns)
    }

    /// 单帧像素缓冲总字节数（零溢出校验）。
    pub const fn buffer_bytes(&self) -> Option<usize> {
        self.stride_bytes.checked_mul(self.height as usize)
    }

    /// 计算下一拍目标呈现时间（饱和加法，永不溢出回绕）。
    pub const fn next_present_ns(&self, last_present_ns: u64) -> u64 {
        last_present_ns.saturating_add(self.vsync_ns)
    }

    /// 按基准时刻与帧序号计算确定性目标呈现时间；乘法或加法溢出时返回 `None`。
    pub const fn paced_present_ns(&self, base_ns: u64, frame_seq: u64) -> Option<u64> {
        let Some(delta) = frame_seq.checked_mul(self.vsync_ns) else {
            return None;
        };
        base_ns.checked_add(delta)
    }
}

const ZERO_RECT: Rect = Rect { x: 0, y: 0, w: 0, h: 0 };

/// 将脏矩形裁剪到 `[0, bounds_w) × [0, bounds_h)` 表面包络内；空矩形或完全越界返回 `None`。
pub const fn clamp_rect_to_bounds(rect: Rect, bounds_w: u32, bounds_h: u32) -> Option<Rect> {
    if rect.x >= bounds_w || rect.y >= bounds_h || rect.w == 0 || rect.h == 0 {
        return None;
    }
    let x1 = rect.x.saturating_add(rect.w);
    let y1 = rect.y.saturating_add(rect.h);
    let x1 = if x1 > bounds_w { bounds_w } else { x1 };
    let y1 = if y1 > bounds_h { bounds_h } else { y1 };
    let w = x1 - rect.x;
    let h = y1 - rect.y;
    if w == 0 || h == 0 {
        None
    } else {
        Some(Rect { x: rect.x, y: rect.y, w, h })
    }
}

const fn union_rect(a: Rect, b: Rect) -> Rect {
    let x0 = if a.x < b.x { a.x } else { b.x };
    let y0 = if a.y < b.y { a.y } else { b.y };
    let ax1 = a.x.saturating_add(a.w);
    let bx1 = b.x.saturating_add(b.w);
    let ay1 = a.y.saturating_add(a.h);
    let by1 = b.y.saturating_add(b.h);
    let x1 = if ax1 > bx1 { ax1 } else { bx1 };
    let y1 = if ay1 > by1 { ay1 } else { by1 };
    Rect {
        x: x0,
        y: y0,
        w: x1.saturating_sub(x0),
        h: y1.saturating_sub(y0),
    }
}

/// 帧周期状态跟踪器（跟踪 `surface_id`、`frame_seq` 与 `dirty_rects` 包络裁剪）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameCycle {
    surface_id: u32,
    width: u32,
    height: u32,
    frame_seq: u64,
    dirty_rects: [Rect; gp::DAMAGE_MAX],
    dirty_len: usize,
}

impl FrameCycle {
    /// 构造绑定指定表面与画布尺寸的帧周期跟踪器（初始 `frame_seq = 0`）。
    pub const fn new(surface_id: u32, width: u32, height: u32) -> Self {
        Self {
            surface_id,
            width,
            height,
            frame_seq: 0,
            dirty_rects: [ZERO_RECT; gp::DAMAGE_MAX],
            dirty_len: 0,
        }
    }

    /// 按渲染配置构造帧周期跟踪器。
    pub const fn from_config(surface_id: u32, cfg: &RenderConfig) -> Self {
        Self::new(surface_id, cfg.width, cfg.height)
    }

    /// 从活动窗口句柄构造帧周期跟踪器。
    pub fn from_window(win: &AppWindow) -> Self {
        let (w, h) = win.viewport();
        Self::new(win.surface_id(), w, h)
    }

    pub const fn surface_id(&self) -> u32 {
        self.surface_id
    }

    pub const fn bounds(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub const fn frame_seq(&self) -> u64 {
        self.frame_seq
    }

    /// 单调递增帧序号（饱和加 1）并返回推进后的新序号。
    pub fn next_frame_seq(&mut self) -> u64 {
        self.frame_seq = self.frame_seq.saturating_add(1);
        self.frame_seq
    }

    /// 返回当前周期内已裁剪的脏矩形切片。
    pub fn dirty_rects(&self) -> &[Rect] {
        &self.dirty_rects[..self.dirty_len]
    }

    /// 清空当前累积的脏矩形。
    pub fn clear_dirty(&mut self) {
        self.dirty_len = 0;
    }

    /// 记录一块脏矩形并自动裁剪到表面边界内；超出 `DAMAGE_MAX` 时收口为联合包络矩形。
    /// 返回 `true` 表示该矩形经裁剪后非空并已入账。
    pub fn push_dirty(&mut self, rect: Rect) -> bool {
        let Some(clamped) = clamp_rect_to_bounds(rect, self.width, self.height) else {
            return false;
        };
        if self.dirty_len < gp::DAMAGE_MAX {
            self.dirty_rects[self.dirty_len] = clamped;
            self.dirty_len += 1;
            return true;
        }
        let mut env = clamped;
        let mut i = 0;
        while i < self.dirty_len {
            env = union_rect(env, self.dirty_rects[i]);
            i += 1;
        }
        self.dirty_rects[0] = env;
        self.dirty_len = 1;
        true
    }

    /// 计算当前所有脏矩形的联合包络（均已裁剪在表面边界内）。
    pub fn dirty_envelope(&self) -> Option<Rect> {
        if self.dirty_len == 0 {
            return None;
        }
        let mut env = self.dirty_rects[0];
        let mut i = 1;
        while i < self.dirty_len {
            env = union_rect(env, self.dirty_rects[i]);
            i += 1;
        }
        Some(env)
    }

    /// 更新表面尺寸并重新裁剪已累积的脏矩形，越界或变空者自动剔除。
    pub fn set_bounds(&mut self, width: u32, height: u32) {
        self.width = width;
        self.height = height;
        let mut write = 0;
        let mut read = 0;
        while read < self.dirty_len {
            if let Some(c) = clamp_rect_to_bounds(self.dirty_rects[read], width, height) {
                self.dirty_rects[write] = c;
                write += 1;
            }
            read += 1;
        }
        self.dirty_len = write;
    }

    /// 推进帧序号、取出本帧全部脏矩形快照并清空内部队列，便于提交给合成器。
    pub fn finish_frame(&mut self) -> (u64, [Rect; gp::DAMAGE_MAX], usize) {
        let seq = self.next_frame_seq();
        let rects = self.dirty_rects;
        let count = self.dirty_len;
        self.dirty_len = 0;
        (seq, rects, count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_display_handle_fails_loudly() {
        fn unused_rpc(
            _: berry_sys::Handle,
            _: &[u8],
            _: &[berry_sys::Handle],
            _: &mut [u8; 256],
            _: &mut [berry_sys::Handle; 8],
        ) -> (usize, usize) {
            (0, 0)
        }
        let res = AppWindow::open_edge_to_edge(0, 1080, 1920, 1, unused_rpc, WindowConfig::default());
        assert!(matches!(res, Err(WindowError::NoDisplayHandle)));
    }

    #[test]
    fn bar_ink_bits_mapping_matches_appwin() {
        assert_eq!(AppWin::bar_ink_bits(true), 0);
        assert_ne!(AppWin::bar_ink_bits(false), 0);
        assert_eq!(framebuffer_stride_bytes(360), 1440);
    }

    #[test]
    fn render_config_zero_overflow_stride_and_pacing() {
        let cfg = RenderConfig::new(1080, 1920, RenderConfig::DEFAULT_VSYNC_NS).unwrap();
        assert_eq!(cfg.stride_bytes, 4320);
        assert_eq!(cfg.buffer_bytes(), Some(4320 * 1920));
        assert_eq!(checked_framebuffer_stride_bytes(1080), Some(4320));

        // 确定性帧步调：不漂移、无溢出回绕
        assert_eq!(cfg.next_present_ns(1_000_000), 1_000_000 + RenderConfig::DEFAULT_VSYNC_NS);
        assert_eq!(cfg.next_present_ns(u64::MAX - 5), u64::MAX);
        assert_eq!(cfg.paced_present_ns(1_000, 0), Some(1_000));
        assert_eq!(cfg.paced_present_ns(1_000, 3), Some(1_000 + 3 * RenderConfig::DEFAULT_VSYNC_NS));
        assert_eq!(cfg.paced_present_ns(u64::MAX, 1), None);
        assert_eq!(cfg.paced_present_ns(0, u64::MAX), None);

        // 大宽度/高度零溢出守卫
        let max_stride = checked_framebuffer_stride_bytes(u32::MAX);
        assert_eq!(max_stride, (u32::MAX as usize).checked_mul(4));
        assert_eq!(RenderConfig::new(u32::MAX, u32::MAX, 16_666_667), None);
    }

    #[test]
    fn frame_cycle_pacing_and_dirty_envelope_clamping() {
        let cfg = RenderConfig::new(800, 600, 16_666_667).unwrap();
        let mut fc = FrameCycle::from_config(42, &cfg);
        assert_eq!(fc.surface_id(), 42);
        assert_eq!(fc.frame_seq(), 0);
        assert_eq!(fc.bounds(), (800, 600));
        assert_eq!(fc.dirty_envelope(), None);

        // 越界与零尺寸被丢弃，部分越界被裁剪到画布包络
        assert!(!fc.push_dirty(Rect { x: 800, y: 0, w: 10, h: 10 }));
        assert!(!fc.push_dirty(Rect { x: 10, y: 10, w: 0, h: 20 }));
        assert!(fc.push_dirty(Rect { x: 750, y: 550, w: 200, h: 200 }));
        assert!(fc.push_dirty(Rect { x: 10, y: 20, w: 30, h: 40 }));
        assert_eq!(fc.dirty_rects(), &[
            Rect { x: 750, y: 550, w: 50, h: 50 },
            Rect { x: 10, y: 20, w: 30, h: 40 },
        ]);
        assert_eq!(fc.dirty_envelope(), Some(Rect { x: 10, y: 20, w: 790, h: 580 }));

        // finish_frame 单调推进 frame_seq 并清空脏区队列
        let (seq1, rects1, count1) = fc.finish_frame();
        assert_eq!(seq1, 1);
        assert_eq!(count1, 2);
        assert_eq!(rects1[0], Rect { x: 750, y: 550, w: 50, h: 50 });
        assert_eq!(fc.dirty_rects().len(), 0);
        assert_eq!(fc.next_frame_seq(), 2);

        // 超过 DAMAGE_MAX (8) 时收口为单个联合包络矩形，且不溢出 u32::MAX
        for i in 0..gp::DAMAGE_MAX {
            let ok = fc.push_dirty(Rect { x: (i as u32) * 10, y: 0, w: 5, h: 5 });
            assert!(ok);
        }
        assert_eq!(fc.dirty_rects().len(), gp::DAMAGE_MAX);
        assert!(fc.push_dirty(Rect { x: 700, y: 500, w: u32::MAX, h: u32::MAX }));
        assert_eq!(fc.dirty_rects(), &[Rect { x: 0, y: 0, w: 800, h: 600 }]);

        // 缩窗后重新裁剪，落出新边界的脏区被剔除
        fc.clear_dirty();
        assert!(fc.push_dirty(Rect { x: 100, y: 100, w: 100, h: 100 }));
        assert!(fc.push_dirty(Rect { x: 500, y: 500, w: 50, h: 50 }));
        fc.set_bounds(150, 180);
        assert_eq!(fc.dirty_rects(), &[Rect { x: 100, y: 100, w: 50, h: 80 }]);
    }
}
