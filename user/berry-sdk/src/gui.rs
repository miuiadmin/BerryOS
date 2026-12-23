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
    /// 0 是 present token 的空哨兵，不能作为有效应答。
    ZeroToken,
}

// 设备侧和宿主故障注入测试共用这份验收逻辑。无 UI 构建不带入帧协议。
#[cfg(any(target_env = "musl", test))]
mod present;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresentSeq {
    phase: Phase,
    // 从 begin_submit 到 released 成功前，该值就是当前 buffer_id。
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

    /// `Submit` 应答只接收一次。0 是占位符，拒绝时不覆盖已有令牌。
    pub fn submit_acked(&mut self, frame_token: u32) -> Result<(), PhaseError> {
        if frame_token == 0 {
            return Err(PhaseError::ZeroToken);
        }
        match self.phase {
            Phase::Submitted {
                buffer_id,
                frame_token: 0,
            } => {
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
            Phase::Submitted { frame_token, .. } if frame_token != 0 => {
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
    fn present_seq_rejects_zero_and_duplicate_ack() {
        let mut seq = PresentSeq::new();
        let id = seq.begin_submit().unwrap();
        let pending = seq.clone();
        assert_eq!(seq.submit_acked(0), Err(PhaseError::ZeroToken));
        assert_eq!(seq.frame_done(1), Err(PhaseError::NotAllowed(pending.phase())));
        assert_eq!(seq, pending);
        seq.submit_acked(7).unwrap();
        let acked = seq.clone();
        for token in [7, 8] {
            assert_eq!(seq.submit_acked(token), Err(PhaseError::NotAllowed(acked.phase())));
            assert_eq!(seq, acked);
        }
        seq.frame_done(1).unwrap();
        assert_eq!(seq.require_release(), Ok(()));
        seq.released().unwrap();
        assert_eq!(seq.begin_submit(), Ok(id + 1));
    }
}
