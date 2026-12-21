//! 图形外壳窗口状态迁移：穿戴布局优先，手机、平板、桌面按逻辑宽度分档。
//!
//! The protocol inputs are logical viewport units (`vp`), never physical pixels.
//! Business identity is deliberately separate from layout identity: a configure
//! changes only the projection (size class, columns, visible rows and clamped
//! scroll), while selected/focus/filter/pager state remains stable. Node IDs are
//! never reused as migration keys.

use super::SizeClass;
use berry_guiproto as gp;

/// Stable application state carried across a viewport migration.
/// `filter_key` is an opaque application-owned token; its meaning is not tied
/// to a view node or pixel coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowState {
    pub selected_key: Option<u32>,
    pub focus_key: Option<u32>,
    pub filter_key: Option<u32>,
    pub scroll_anchor: u32,
    pub pager_page: u16,
}

/// Pure layout projection derived from the current logical viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutProjection {
    pub size_class: SizeClass,
    pub columns: u8,
    pub visible_rows: u16,
    pub scroll_anchor: u32,
    pub pager_page: u16,
    pub orientation_landscape: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MigrationError {
    InvalidConfigure,
    InvalidDisplayMetrics,
    WrongWindow,
    DuplicateSerial,
    OutOfOrderSerial,
}

/// Pure migration state. `content_rows` is an application data count, not a UI
/// node count; it lets the projection clamp scrolling without identifying or
/// reusing any old node ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowStateMigration {
    window_id: u16,
    last_serial: Option<u32>,
    state: WindowState,
    content_rows: u32,
}

impl WindowStateMigration {
    /// The window identity bound to this migration stream.
    pub const fn window_id(&self) -> u16 { self.window_id }
    /// The most recently accepted configure serial, if any.
    pub const fn last_serial(&self) -> Option<u32> { self.last_serial }
    /// A copy of the business state carried across projections.
    pub const fn state(&self) -> WindowState { self.state }
    /// The immutable row count used for scroll clamping.
    pub const fn content_rows(&self) -> u32 { self.content_rows }

    pub const fn new(window_id: u16, state: WindowState, content_rows: u32) -> Self {
        Self { window_id, last_serial: None, state, content_rows }
    }

    /// Apply one monotonic Configure + DisplayMetrics pair. The business state
    /// fields are copied verbatim; only the derived projection changes.
    pub fn apply(
        &mut self,
        serial: u32,
        configure: gp::WmConfigureMetrics,
        display: gp::WmDisplayMetrics,
    ) -> Result<LayoutProjection, MigrationError> {
        if configure.window_id != self.window_id {
            return Err(MigrationError::WrongWindow);
        }
        if configure.width_vp == 0 || configure.height_vp == 0
            || configure.width_vp > 16_384 || configure.height_vp > 16_384
        {
            return Err(MigrationError::InvalidConfigure);
        }
        // wire 上的 0 表示无头：即使附有非零视口，也没有窗口可投影。
        // 在提交序号之前拒绝，调用方可用同序号重试有效的图形帧。
        if !(1..=4).contains(&display.shell_kind) || !(128..=1536).contains(&display.density_q8)
            || display.input_caps & !gp::WM_INPUT_CAP_KNOWN != 0
        {
            return Err(MigrationError::InvalidDisplayMetrics);
        }
        if let Some(last) = self.last_serial {
            if serial == last {
                return Err(MigrationError::DuplicateSerial);
            }
            if serial < last {
                return Err(MigrationError::OutOfOrderSerial);
            }
        }
        self.last_serial = Some(serial);

        let size_class = if display.shell_kind == 1 {
            SizeClass::Watch
        } else {
            gp::size_class_for_dp(configure.width_vp)
                .into()
        };
        let columns = match size_class {
            SizeClass::Watch | SizeClass::Compact => 2,
            SizeClass::Medium => 4,
            SizeClass::Expanded => 6,
        };
        let visible_rows = (configure.height_vp / 120).clamp(1, 64) as u16;
        let max_scroll = self.content_rows.saturating_sub(u32::from(visible_rows));
        Ok(LayoutProjection {
            size_class,
            columns,
            visible_rows,
            scroll_anchor: self.state.scroll_anchor.min(max_scroll),
            pager_page: self.state.pager_page,
            orientation_landscape: configure.width_vp > configure.height_vp,
        })
    }
}

impl From<gp::SizeClass> for SizeClass {
    fn from(v: gp::SizeClass) -> Self {
        match v {
            gp::SizeClass::Compact => SizeClass::Compact,
            gp::SizeClass::Medium => SizeClass::Medium,
            gp::SizeClass::Expanded => SizeClass::Expanded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(window_id: u16, _serial: u32, w: u32, h: u32) -> gp::WmConfigureMetrics {
        gp::WmConfigureMetrics { window_id, width_vp: w, height_vp: h,
            safe_top: 0, safe_bottom: 0, safe_left: 0, safe_right: 0, safe_ime: 0,
            src_bits: 0 }
    }

    fn display() -> gp::WmDisplayMetrics {
        gp::WmDisplayMetrics { shell_kind: 3, density_q8: 256, input_caps: 0 }
    }

    fn state() -> WindowState {
        WindowState { selected_key: Some(7), focus_key: Some(9), filter_key: Some(11),
            scroll_anchor: 99, pager_page: 3 }
    }

    #[test]
    fn thresholds_and_orientation_preserve_business_state() {
        for (serial, w, class, cols) in [(1, 599, SizeClass::Compact, 2),
            (2, 600, SizeClass::Medium, 4), (3, 839, SizeClass::Medium, 4),
            (4, 840, SizeClass::Expanded, 6)] {
            let mut m = WindowStateMigration::new(5, state(), 200);
            let p = m.apply(serial, cfg(5, serial, w, 1200), display()).unwrap();
            assert_eq!((p.size_class, p.columns), (class, cols));
            assert_eq!((m.state().selected_key, m.state().focus_key, m.state().filter_key, m.state().pager_page),
                (Some(7), Some(9), Some(11), 3));
        }
    }

    #[test]
    fn portrait_landscape_portrait_is_projection_only() {
        let mut m = WindowStateMigration::new(1, state(), 20);
        let a = m.apply(1, cfg(1, 1, 599, 900), display()).unwrap();
        let b = m.apply(2, cfg(1, 2, 900, 599), display()).unwrap();
        let c = m.apply(3, cfg(1, 3, 599, 900), display()).unwrap();
        assert!(!a.orientation_landscape && b.orientation_landscape && !c.orientation_landscape);
        assert_eq!(m.state(), state());
    }

    #[test]
    fn duplicate_out_of_order_wrong_window_and_invalid_rejected() {
        let mut m = WindowStateMigration::new(2, state(), 10);
        m.apply(10, cfg(2, 10, 600, 800), display()).unwrap();
        assert_eq!(m.apply(10, cfg(2, 10, 840, 800), display()), Err(MigrationError::DuplicateSerial));
        assert_eq!(m.apply(9, cfg(2, 9, 840, 800), display()), Err(MigrationError::OutOfOrderSerial));
        assert_eq!(m.apply(11, cfg(3, 11, 840, 800), display()), Err(MigrationError::WrongWindow));
        assert_eq!(m.apply(11, cfg(2, 11, 0, 800), display()), Err(MigrationError::InvalidConfigure));
        assert_eq!(m.apply(11, cfg(2, 11, 840, 800), gp::WmDisplayMetrics { shell_kind: 3, density_q8: 0, input_caps: 0 }), Err(MigrationError::InvalidDisplayMetrics));
    }

    #[test]
    fn scroll_clamps_without_mutating_anchor_or_page() {
        let mut m = WindowStateMigration::new(1, state(), 5);
        let p = m.apply(1, cfg(1, 1, 840, 240), display()).unwrap();
        assert_eq!(p.scroll_anchor, 3); // 5 rows - 2 visible rows
        assert_eq!(m.state().scroll_anchor, 99);
        assert_eq!(p.pager_page, 3);
    }

    #[test]
    fn tablet_shell_only_changes_layout_not_identity() {
        let mut m = WindowStateMigration::new(1, state(), 20);
        let p = m.apply(1, cfg(1, 1, 600, 900), display()).unwrap();
        assert_eq!(p.size_class, SizeClass::Medium);
        assert_eq!(m.state().selected_key, Some(7));
    }
}
