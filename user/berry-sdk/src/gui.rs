//! `gui`——GUI 运行时收编（[ui-sdk 设计]第七节）的纯逻辑核。
//!
//! 九个现役图形应用各持一份同形 GUI 运行时（RPC 收发、句柄发现、present 清账、帧 VMO
//! 映射、输入解码、送帧信用环）。本模块是把它收编为 SDK 一份的落点，按硬裁决 R1/R2：
//! 句柄、RPC、协议编解码、帧 VMO 与信用环的**收发**只许存在于 SDK 内部；对应用公开的
//! 只有跨代不变量——窗内坐标、按行切片的帧视图、已解码的输入事件、送帧相位。
//!
//! S0（本刀）只放可在宿主机上验证的纯函数面：
//! - [`FrameView`]：整屏帧里的窗内子视图，应用只拿 `row_mut` / `put_xrgb8888`，行距与
//!   固定映射地址不出 SDK；
//! - [`Area`] / [`clip_area`]：窗内坐标的脏矩形裁剪；
//! - [`InputItem`] / [`classify_event`]：wire 事件到输入事件的映射（键盘帧与指针帧分注）；
//! - [`PresentSeq`]：`Submit → FrameCallback → ReleaseWait → Idle` 的相位机。
//!
//! 设备侧胶水（`Gui::open_edge_to_edge`、RPC、帧 VMO 三连、`INPUT_POLL` 批拉、信用环
//! 收发）住 [`session`]（只编 Linux/musl 目标），随首个消费者 `contacts` 的迁移刀验收。
//!
//! [ui-sdk 设计]: ../../../.agents/plans/ui-sdk/design.md

#[cfg(target_env = "musl")]
pub mod session;

/// 共享像素源：图标源在 `&self` 下读、帧与帧之间独占写——取景器、相机 HUD 这类
/// 「画面在变的图标」的唯一安全通道（应用零 `unsafe`；别名纪律收在库内）。
///
/// 不变量：[`SharedPixels::get`] 返回的切片只在界面库一次 `pixels()` 调用内被读取，
/// 不得跨 [`SharedPixels::regen`] 存活——界面库的 `IconSource` 契约正是如此
/// （`pixels(&self) -> Option<&[u32]>` 借在 `&self` 上，当次调用内消费）。
pub struct SharedPixels {
    ptr: core::sync::atomic::AtomicPtr<u32>,
    len: usize,
}

// SAFETY: 所有权唯一（`new` 吃进终身像素板）；跨线程读写受上述不变量约束，
// 与界面库 `IconSource: Send + Sync` 的要求配套。
unsafe impl Send for SharedPixels {}
unsafe impl Sync for SharedPixels {}

impl SharedPixels {
    /// 独占一份终身像素板（`Box::leak` 得来的 `&'static mut [u32]` 当场吃进，之后只经本类型读写）。
    pub fn new(slab: &'static mut [u32]) -> Self {
        Self {
            ptr: core::sync::atomic::AtomicPtr::new(slab.as_mut_ptr()),
            len: slab.len(),
        }
    }

    /// 像素数。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 只读视图（借在 `&self` 上；不得跨 `regen` 持有）。
    pub fn get(&self) -> &[u32] {
        // SAFETY: 指针终身有效、长度恰为建源时的板长；见类型级不变量。
        unsafe { core::slice::from_raw_parts(self.ptr.load(core::sync::atomic::Ordering::Acquire), self.len) }
    }

    /// 帧间独占改写。
    pub fn regen(&self, f: impl FnOnce(&mut [u32])) {
        // SAFETY: 同上；调用方保证此刻没有存活的 `get()` 切片。
        unsafe { f(core::slice::from_raw_parts_mut(self.ptr.load(core::sync::atomic::Ordering::Relaxed), self.len)) }
    }
}

use core::cmp::min;

use berry_ui::tokens::FontFamily;

/// 字体供给策略。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FontPolicy {
    /// 开箱即用：自动装配系统共享的 Sans / Mono / Serif 矢量字库与符号包，
    /// 单节点或整树按 [`FontFamily`] 自由切换并自动回落缺字（如终端 Mono 混排中文）。
    #[default]
    System,
    /// 显式关闭矢量文字引擎，全部文字走点阵回退（调试或极简场景）。
    BitmapOnly,
}

/// 窗内坐标的局部矩形（行带清底、局部提交用）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BandRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl BandRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }
}

/// 一帧的提交策略（可插拔渲染提交）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FramePass {
    /// 默认：按引擎 damage 自动决定整帧清底或增量栅格化（常规应用无需关心）。
    #[default]
    Auto,
    /// 强制整帧清屏后全量重绘。
    Full,
    /// 局部行带清底重绘：先以窗内坐标 `band` 为写区清 `clear_color`，再重放命令表（终端行带等）。
    ClearBand(BandRect),
}

/// 外部等待臂：把子进程通道 / 管道 / 终止事件等句柄并入 SDK 的同一轮等待。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WaitArm {
    /// 内核对象句柄。
    pub handle: u32,
    /// 等待的信号位（如 `SIGNAL_READABLE` / `SIGNAL_WRITABLE` / `SIGNAL_TERMINATED`）。
    pub signal: u64,
}

impl WaitArm {
    pub const fn new(handle: u32, signal: u64) -> Self {
        Self { handle, signal }
    }

    pub const fn readable(handle: u32) -> Self {
        Self { handle, signal: berry_sys::SIGNAL_READABLE }
    }

    pub const fn writable(handle: u32) -> Self {
        Self { handle, signal: berry_sys::SIGNAL_WRITABLE }
    }

    pub const fn terminated(handle: u32) -> Self {
        Self { handle, signal: berry_sys::SIGNAL_TERMINATED }
    }
}

/// 一轮等待命中的来源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaitSource {
    /// WM 应答通道可读。
    Wm,
    /// 输入通道可读。
    Input,
    /// 窗属主事件通道可读。
    WindowEvent,
    /// 外部等待臂命中，下标对应传入的 `arms` 切片。
    External(usize),
    /// 截止时间到期（或零截止轮询无事发生）。
    Timeout,
}

/// 把 `wait_many` 的命中下标换算成 [`WaitSource`]（纯面）：内部通道槽位依次为
/// WM（0）、输入（`input_slot`）、窗事件（`evt_slot`），外部臂自 `base` 起顺序排。
pub fn wait_source_for(
    idx: usize,
    input_slot: Option<usize>,
    evt_slot: Option<usize>,
    base: usize,
) -> WaitSource {
    if idx == 0 {
        WaitSource::Wm
    } else if Some(idx) == input_slot {
        WaitSource::Input
    } else if Some(idx) == evt_slot {
        WaitSource::WindowEvent
    } else if idx >= base {
        WaitSource::External(idx - base)
    } else {
        WaitSource::Wm
    }
}

/// GUI 会话开箱配置：`UiSession::open(AppConfig::new("app"))` 一行拿到整套原子能力——
/// 建窗、矢量字体（Sans/Mono/Serif + 自动回落）、符号包、安全区与样式同步、字形存储区、
/// 帧渲染/局部清底/提交/投票。每一项都可用链式 `with_*` 覆写；不满足时仍可取底层
/// [`Gui`] / [`ui::UiMain`] 自己接管。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AppConfig {
    /// 诊断行前缀（小写字母，如 `"terminal"` 产出 `terminal: vector font ok bytes=...`）。
    pub tag: &'static str,
    /// 默认字体族（Sans / Mono / Serif）。终端应设 [`FontFamily::Mono`]。
    pub font_family: FontFamily,
    /// 字体供给策略（系统共享矢量字库 / 仅点阵）。
    pub font_policy: FontPolicy,
    /// 覆写 0 号主字库字节（`None` = 使用系统共享主字库 `BerrySansSC-Regular.otf`）。
    pub primary_font: Option<&'static [u8]>,
    /// 附加自定义字体脸（落 `FACE_CUSTOM_BASE..` 槽位，可与系统字体同树混排）。
    pub custom_fonts: &'static [&'static [u8]],
    /// 是否安装系统符号包（默认 true）。
    pub symbols: bool,
    /// 整帧清屏底色（默认纯黑）。
    pub clear_color: (u8, u8, u8),
    /// 系统栏浅墨（默认 true：深底浅字）。
    pub light_bar_ink: bool,
    /// vsync 周期（ns；默认 16_666_666 ≈ 60Hz）。
    pub vsync_ns: u64,
    /// 启动与运行期把系统安全区自动交给界面库（默认 true）。
    pub auto_insets: bool,
    /// 启动与运行期自动应用 WM 样式（密度 / 字号比例 / 圆角 / 主题档，默认 true）。
    pub auto_style: bool,
    /// `auto_style == false` 时仍随 WM 样式广播自动跟圆角系数（默认 true；自管全样式的应用可关）。
    pub follow_radius: bool,
    /// 手指闲散像素（`None` = 按显示档位自动取）。
    pub drag_slop_px: Option<i32>,
    /// 自动发送帧率投票（默认 true）。
    pub auto_vote: bool,
    /// 字形暂存区容量（`GlyphPos` 个数；默认 1024，终端按行环上界给）。
    pub glyph_scratch: usize,
}

impl AppConfig {
    /// 以诊断前缀建默认配置：系统矢量字体（Sans 默认）、符号包、黑底、60Hz。
    pub const fn new(tag: &'static str) -> Self {
        Self {
            tag,
            font_family: FontFamily::Sans,
            font_policy: FontPolicy::System,
            primary_font: None,
            custom_fonts: &[],
            symbols: true,
            clear_color: (0, 0, 0),
            light_bar_ink: true,
            vsync_ns: 16_666_666,
            auto_insets: true,
            auto_style: true,
            follow_radius: true,
            drag_slop_px: None,
            auto_vote: true,
            glyph_scratch: 1024,
        }
    }

    pub const fn with_font_family(mut self, family: FontFamily) -> Self {
        self.font_family = family;
        self
    }

    pub const fn with_font_policy(mut self, policy: FontPolicy) -> Self {
        self.font_policy = policy;
        self
    }

    pub const fn with_primary_font(mut self, bytes: &'static [u8]) -> Self {
        self.primary_font = Some(bytes);
        self
    }

    pub const fn with_custom_fonts(mut self, fonts: &'static [&'static [u8]]) -> Self {
        self.custom_fonts = fonts;
        self
    }

    pub const fn with_symbols(mut self, on: bool) -> Self {
        self.symbols = on;
        self
    }

    pub const fn with_clear_color(mut self, r: u8, g: u8, b: u8) -> Self {
        self.clear_color = (r, g, b);
        self
    }

    pub const fn with_light_bar_ink(mut self, on: bool) -> Self {
        self.light_bar_ink = on;
        self
    }

    pub const fn with_vsync_ns(mut self, ns: u64) -> Self {
        self.vsync_ns = ns;
        self
    }

    pub const fn with_auto_insets(mut self, on: bool) -> Self {
        self.auto_insets = on;
        self
    }

    pub const fn with_auto_style(mut self, on: bool) -> Self {
        self.auto_style = on;
        self
    }

    pub const fn with_follow_radius(mut self, on: bool) -> Self {
        self.follow_radius = on;
        self
    }

    pub const fn with_drag_slop_px(mut self, px: i32) -> Self {
        self.drag_slop_px = Some(px);
        self
    }

    pub const fn with_auto_vote(mut self, on: bool) -> Self {
        self.auto_vote = on;
        self
    }

    pub const fn with_glyph_scratch(mut self, n: usize) -> Self {
        self.glyph_scratch = n;
        self
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self::new("app")
    }
}

/// 窗内坐标的整数矩形（桥自有；与 wire 层矩形的互操作留在 SDK 内部胶水）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: u32,
    pub w: u32,
    pub y: u32,
    pub h: u32,
}

impl Area {
    pub const fn new(x: u32, y: u32, w: u32, h: u32) -> Self {
        Self { x, y, w, h }
    }

    /// 右开边界（溢出饱和到 `u32::MAX`）。
    pub fn right(&self) -> u32 {
        self.x.saturating_add(self.w)
    }

    pub fn bottom(&self) -> u32 {
        self.y.saturating_add(self.h)
    }
}

/// 把窗内坐标矩形裁到 `w × h` 的窗界；整块在窗外返回 `None`。
pub fn clip_area(a: Area, w: u32, h: u32) -> Option<Area> {
    let x1 = min(a.right(), w);
    let y1 = min(a.bottom(), h);
    if a.w == 0 || a.h == 0 || x1 <= a.x || y1 <= a.y {
        return None;
    }
    Some(Area::new(a.x, a.y, x1 - a.x, y1 - a.y))
}

/// 整屏帧里的窗内子视图：应用看到的是「窗内坐标、按行切片」的一块 XRGB8888 面。
///
/// 行距（整屏行宽 × 4）与窗原点偏移由 SDK 在建视图时算好并校验；应用拿不到行距，
/// 也拿不到固定映射地址（硬裁决 R2）。
pub struct FrameView<'a> {
    buf: &'a mut [u8],
    win_w: usize,
    win_h: usize,
    row_bytes: usize,
    origin_off: usize,
}

impl<'a> FrameView<'a> {
    /// `row_bytes` = 整屏行距；`origin_off` = 窗原点在整屏帧内的字节偏移。
    /// 几何不合法（零尺寸、窗宽越过行距、视图越出缓冲）返回 `None`。
    pub fn new(
        buf: &'a mut [u8],
        win_w: usize,
        win_h: usize,
        row_bytes: usize,
        origin_off: usize,
    ) -> Option<Self> {
        let win_bytes = win_w.checked_mul(4)?;
        if win_w == 0 || win_h == 0 || win_bytes > row_bytes {
            return None;
        }
        let end = origin_off
            .checked_add(win_h.checked_sub(1)?.checked_mul(row_bytes)?)?
            .checked_add(win_bytes)?;
        if end > buf.len() {
            return None;
        }
        Some(Self {
            buf,
            win_w,
            win_h,
            row_bytes,
            origin_off,
        })
    }

    /// 窗的有效尺寸（像素）。
    pub fn geometry(&self) -> (usize, usize) {
        (self.win_w, self.win_h)
    }

    /// 第 `y` 行的窗内段——恰 `win_w * 4` 字节；越界返回 `None`。
    pub fn row_mut(&mut self, y: usize) -> Option<&mut [u8]> {
        if y >= self.win_h {
            return None;
        }
        let start = self.origin_off + y * self.row_bytes;
        self.buf.get_mut(start..start + self.win_w * 4)
    }

    /// 写一枚 XRGB8888 像素（小端，与现役帧格式一致）；窗外返回 `false`。
    pub fn put_xrgb8888(&mut self, x: usize, y: usize, px: u32) -> bool {
        let w = self.win_w;
        match self.row_mut(y) {
            Some(row) if x < w => {
                row[x * 4..x * 4 + 4].copy_from_slice(&px.to_le_bytes());
                true
            }
            _ => false,
        }
    }

    /// 把窗内坐标矩形裁到窗界。
    pub fn clip(&self, a: Area) -> Option<Area> {
        clip_area(a, self.win_w as u32, self.win_h as u32)
    }
}

/// 已解码的输入事件（窗内坐标；硬裁决 R2）。
///
/// 键盘帧在 wire 层以 `device_id == DEV_KEYBOARD` 标识、`x` 载字节——读成指针按下是
/// 幻影点击并把引擎手势态卡在「按下」，所以两类事件在此分注，应用各取所需。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InputItem {
    Pointer {
        phase: u8,
        pointer_id: u16,
        x: u32,
        y: u32,
        ts_ns: u64,
        buttons: u8,
        pressure: u16,
    },
    /// 键盘帧：`code` = wire 层 `x` 载的键码/字节（不截断——> 255 的帧由应用按原逻辑跳过），`ts_ns` = 事件时刻。
    Key { code: u32, ts_ns: u64 },
}

/// wire 层的键盘设备号（`berry-guiproto::DEV_KEYBOARD`，此处镜像常量值以免宿主测试依赖协议面）。
pub const DEV_KEYBOARD: u8 = 1;

/// wire 事件字段 → [`InputItem`]。
pub fn classify_event(
    device_id: u8,
    phase: u8,
    pointer_id: u16,
    x: u32,
    y: u32,
    ts_ns: u64,
    buttons: u8,
    pressure: u16,
) -> InputItem {
    if device_id == DEV_KEYBOARD {
        InputItem::Key { code: x, ts_ns }
    } else {
        InputItem::Pointer {
            phase,
            pointer_id,
            x,
            y,
            ts_ns,
            buttons,
            pressure,
        }
    }
}

/// 一批输入应答的判读结果（设备侧胶水据此决定续挂、忽略还是降级）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchStatus {
    /// 携带 0..N 条事件。
    Events,
    /// 无事件常态（`ST_EAGAIN`）。
    Again,
    /// 其他状态字节。
    Status(u8),
    /// 应答长度不合法。
    BadLen,
}

/// 送帧信用环的相位：`Idle → Submitted → FrameDone → Idle`。
///
/// 对应 wire 步骤 `Submit{buffer_id}` → `FrameCallback{token}` → `ReleaseWait`（RETURN-ALL，
/// 归还别名即关）。`ST_BUSY` 的步进重试发生在相位之内，不改相位；乱序迁移是协议错，
/// 必须当场拒绝而不是带病续跑。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Submitted { buffer_id: u32, frame_token: u32 },
    FrameDone { credits: u8 },
}

/// 相位迁移被拒的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhaseError {
    /// 当前相位不允许该步。
    NotAllowed(Phase),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentSeq {
    phase: Phase,
    next_buf: u32,
}

impl Default for PresentSeq {
    fn default() -> Self {
        Self::new()
    }
}

impl PresentSeq {
    /// 首枚 buffer 代际（0 保留，永不使用）。
    pub const FIRST_BUFFER_ID: u32 = 1;

    pub const fn new() -> Self {
        Self {
            phase: Phase::Idle,
            next_buf: Self::FIRST_BUFFER_ID,
        }
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// `Idle → Submitted`：返回本帧的 buffer 代际。
    pub fn begin_submit(&mut self) -> Result<u32, PhaseError> {
        if self.phase != Phase::Idle {
            return Err(PhaseError::NotAllowed(self.phase));
        }
        let id = self.next_buf;
        self.phase = Phase::Submitted {
            buffer_id: id,
            frame_token: 0,
        };
        Ok(id)
    }

    /// `Submit` 应答已到：记下帧令牌（相位不变）。
    pub fn submit_acked(&mut self, frame_token: u32) -> Result<(), PhaseError> {
        match self.phase {
            Phase::Submitted { buffer_id, .. } => {
                self.phase = Phase::Submitted {
                    buffer_id,
                    frame_token,
                };
                Ok(())
            }
            other => Err(PhaseError::NotAllowed(other)),
        }
    }

    /// `FrameCallback` 应答已到：`Submitted → FrameDone`。
    pub fn frame_done(&mut self, credits: u8) -> Result<(), PhaseError> {
        match self.phase {
            Phase::Submitted { .. } => {
                self.phase = Phase::FrameDone { credits };
                Ok(())
            }
            other => Err(PhaseError::NotAllowed(other)),
        }
    }

    /// `ReleaseWait` 归还完毕：`FrameDone → Idle`，buffer 代际推进（跳 0）。
    pub fn released(&mut self) -> Result<(), PhaseError> {
        match self.phase {
            Phase::FrameDone { .. } => {
                self.next_buf = self.next_buf.wrapping_add(1);
                if self.next_buf == 0 {
                    self.next_buf = Self::FIRST_BUFFER_ID;
                }
                self.phase = Phase::Idle;
                Ok(())
            }
            other => Err(PhaseError::NotAllowed(other)),
        }
    }
}

#[cfg(test)]
mod shared_pixels_tests {
    use super::SharedPixels;

    #[test]
    fn shared_pixels_roundtrip_and_len() {
        let slab: &'static mut [u32] = Box::leak(vec![0u32; 16].into_boxed_slice());
        let px = SharedPixels::new(slab);
        assert_eq!(px.len(), 16);
        assert_eq!(px.get(), &[0u32; 16]);
        px.regen(|out| out[3] = 0x00FF_0000);
        assert_eq!(px.get()[3], 0x00FF_0000);
        assert_eq!(px.get().len(), 16, "regen 不改长度");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(x: u32, y: u32, w: u32, h: u32) -> Area {
        Area::new(x, y, w, h)
    }

    #[test]
    fn clip_area_keeps_inside_trims_overhang_drops_outside() {
        assert_eq!(clip_area(area(1, 2, 3, 4), 10, 10), Some(area(1, 2, 3, 4)));
        assert_eq!(clip_area(area(8, 9, 5, 5), 10, 10), Some(area(8, 9, 2, 1)));
        assert_eq!(clip_area(area(10, 0, 4, 4), 10, 10), None);
        assert_eq!(clip_area(area(0, 0, 0, 4), 10, 10), None);
        assert_eq!(clip_area(area(0, 0, 4, 0), 10, 10), None);
    }

    #[test]
    fn frame_view_rows_are_window_sized_and_origin_offset() {
        // 整屏 4×2（行距 16），窗 2×2 起于 (1,0)。
        let mut fb = [0u8; 32];
        let (w, h, row, off) = (2usize, 2usize, 16usize, 4usize);
        {
            let mut v = FrameView::new(&mut fb, w, h, row, off).unwrap();
            assert_eq!(v.geometry(), (2, 2));
            assert!(v.put_xrgb8888(0, 0, 0x00FF_0000));
            assert!(v.put_xrgb8888(1, 1, 0x0000_00FF));
            assert!(!v.put_xrgb8888(2, 0, 1), "窗外 x 拒");
            assert!(!v.put_xrgb8888(0, 2, 1), "窗外 y 拒");
            assert_eq!(v.row_mut(2), None);
        }
        assert_eq!(&fb[4..8], &0x00FF_0000u32.to_le_bytes(), "(0,0) 落在 origin_off");
        assert_eq!(&fb[24..28], &0x0000_00FFu32.to_le_bytes(), "(1,1) = origin_off + 1 行 + 1 像素");
        assert_eq!(&fb[0..4], &[0, 0, 0, 0], "窗外像素不得被写");
    }

    #[test]
    fn frame_view_rejects_bad_geometry() {
        let mut fb = [0u8; 32];
        assert!(FrameView::new(&mut fb, 0, 1, 16, 0).is_none(), "零宽");
        assert!(FrameView::new(&mut fb, 1, 0, 16, 0).is_none(), "零高");
        assert!(FrameView::new(&mut fb, 5, 1, 16, 0).is_none(), "窗宽越过行距");
        assert!(FrameView::new(&mut fb, 4, 3, 16, 0).is_none(), "越出缓冲");
        assert!(FrameView::new(&mut fb, 4, 2, 16, 0).is_some());
        assert_eq!(FrameView::new(&mut fb, 1, 1, 16, usize::MAX).map(|v| v.geometry()), None);
    }

    #[test]
    fn classify_event_splits_keyboard_from_pointer() {
        assert_eq!(
            classify_event(DEV_KEYBOARD, 1, 0, 0x1B, 0, 7, 0, 0),
            InputItem::Key { code: 0x1B, ts_ns: 7 }
        );
        assert_eq!(
            classify_event(0, 2, 3, 11, 22, 99, 1, 500),
            InputItem::Pointer {
                phase: 2,
                pointer_id: 3,
                x: 11,
                y: 22,
                ts_ns: 99,
                buttons: 1,
                pressure: 500
            }
        );
    }

    #[test]
    fn present_seq_happy_path_and_buffer_generation() {
        let mut s = PresentSeq::new();
        assert_eq!(s.phase(), Phase::Idle);
        let id = s.begin_submit().unwrap();
        assert_eq!(id, PresentSeq::FIRST_BUFFER_ID);
        s.submit_acked(0xA).unwrap();
        assert_eq!(s.phase(), Phase::Submitted { buffer_id: 1, frame_token: 0xA });
        s.frame_done(3).unwrap();
        assert_eq!(s.phase(), Phase::FrameDone { credits: 3 });
        s.released().unwrap();
        assert_eq!(s.phase(), Phase::Idle);
        assert_eq!(s.begin_submit().unwrap(), 2, "代际逐帧加一");
    }

    #[test]
    fn present_seq_rejects_out_of_order_steps() {
        let mut s = PresentSeq::new();
        assert_eq!(s.submit_acked(1), Err(PhaseError::NotAllowed(Phase::Idle)));
        assert_eq!(s.frame_done(1), Err(PhaseError::NotAllowed(Phase::Idle)));
        assert_eq!(s.released(), Err(PhaseError::NotAllowed(Phase::Idle)));
        s.begin_submit().unwrap();
        assert_eq!(
            s.begin_submit(),
            Err(PhaseError::NotAllowed(Phase::Submitted { buffer_id: 1, frame_token: 0 })),
            "在途帧未归还不得再 Submit"
        );
        assert_eq!(
            s.released(),
            Err(PhaseError::NotAllowed(Phase::Submitted { buffer_id: 1, frame_token: 0 })),
            "没过 FRAME_CALLBACK 不得 RELEASE"
        );
    }

    #[test]
    fn present_seq_buffer_generation_skips_zero() {
        let mut s = PresentSeq {
            phase: Phase::Idle,
            next_buf: u32::MAX,
        };
        assert_eq!(s.begin_submit().unwrap(), u32::MAX);
        s.submit_acked(1).unwrap();
        s.frame_done(0).unwrap();
        s.released().unwrap();
        assert_eq!(s.begin_submit().unwrap(), PresentSeq::FIRST_BUFFER_ID, "回绕跳过 0");
    }

    #[test]
    fn app_config_defaults_and_builders_are_out_of_the_box() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.tag, "app");
        assert_eq!(cfg.font_family, FontFamily::Sans);
        assert_eq!(cfg.font_policy, FontPolicy::System);
        assert!(cfg.symbols);
        assert_eq!(cfg.clear_color, (0, 0, 0));
        assert!(cfg.auto_insets && cfg.auto_style && cfg.follow_radius && cfg.auto_vote);
        assert!(!cfg.with_follow_radius(false).follow_radius);
        assert_eq!(cfg.glyph_scratch, 1024);

        // 终端式配置：一行切 Mono，所有字段可覆写。
        let term = AppConfig::new("terminal")
            .with_font_family(FontFamily::Mono)
            .with_clear_color(1, 2, 3)
            .with_light_bar_ink(false)
            .with_glyph_scratch(8256)
            .with_auto_vote(false);
        assert_eq!(term.tag, "terminal");
        assert_eq!(term.font_family, FontFamily::Mono);
        assert_eq!(term.clear_color, (1, 2, 3));
        assert!(!term.light_bar_ink);
        assert_eq!(term.glyph_scratch, 8256);
        assert!(!term.auto_vote);

        let bitmap = AppConfig::new("dbg").with_font_policy(FontPolicy::BitmapOnly).with_symbols(false);
        assert_eq!(bitmap.font_policy, FontPolicy::BitmapOnly);
        assert!(!bitmap.symbols);
    }

    #[test]
    fn wait_arm_and_frame_pass_pure_contracts() {
        let a = WaitArm::readable(7);
        let b = WaitArm::writable(9);
        let c = WaitArm::terminated(11);
        assert_eq!(a, WaitArm::new(7, berry_sys::SIGNAL_READABLE));
        assert_eq!(b.signal, berry_sys::SIGNAL_WRITABLE);
        assert_eq!(c.signal, berry_sys::SIGNAL_TERMINATED);
        assert_eq!(WaitSource::External(2), WaitSource::External(2));
        assert_ne!(WaitSource::Wm, WaitSource::Timeout);

        let band = BandRect::new(12, 40, 64, 32);
        assert!(!band.is_empty());
        assert!(BandRect::new(0, 0, 0, 10).is_empty());
        assert_eq!(FramePass::default(), FramePass::Auto);
        assert_eq!(FramePass::ClearBand(band), FramePass::ClearBand(band));

        // wait_many 命中下标 → WaitSource：内部 3 槽（WM/输入/窗事件）+ 外部臂 2 路。
        assert_eq!(wait_source_for(0, Some(1), Some(2), 3), WaitSource::Wm);
        assert_eq!(wait_source_for(1, Some(1), Some(2), 3), WaitSource::Input);
        assert_eq!(wait_source_for(2, Some(1), Some(2), 3), WaitSource::WindowEvent);
        assert_eq!(wait_source_for(3, Some(1), Some(2), 3), WaitSource::External(0));
        assert_eq!(wait_source_for(4, Some(1), Some(2), 3), WaitSource::External(1));
        // 输入在途未挂（None）时槽位只余 WM + 窗事件 + 外部臂。
        assert_eq!(wait_source_for(2, None, None, 2), WaitSource::External(0));
    }
}
