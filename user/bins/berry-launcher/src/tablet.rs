//! The tablet shell replaces the phone's paged grid at assembly time. The
//! application list and detail pane keep their nodes, focus and selection
//! when the user changes the pane width. Window management and routing are
//! still the normal launcher clients, not a second GUI stack.

use crate::icons;
use berry_guiproto::{size_class_for_dp, Density, SizeClass};
use berry_ui::desc::{ButtonProps, ButtonStyle, GridProps};
use berry_ui::layout::CrossAlign;
use berry_ui::{NodeId, Props, TextBuf, UiError, UiMain, ViewKind, ViewSpec, ROLE_BUTTON};

pub struct Panel {
    grid: NodeId,
    items: Vec<NodeId>,
    open: NodeId,
    resize: NodeId,
    selected: usize,
    height: u32,
    narrow: bool,
}

fn grid(cols: u8, rows: u8, w: Option<u32>, h: Option<u32>) -> Props {
    Props::Grid(GridProps { cols, rows, gap: 8, cross: CrossAlign::Stretch, w, h })
}

fn button(label: &[u8]) -> Result<Props, UiError> {
    Ok(Props::Button(ButtonProps {
        label: TextBuf::new(label)?, style: ButtonStyle::Filled, on_tap: 0,
    }))
}

fn add_button(ui: &mut UiMain, parent: NodeId, label: &[u8]) -> Result<NodeId, UiError> {
    let id = ui.add(parent, ViewSpec { kind: ViewKind::Button, key: 0, props: button(label)? })?;
    ui.set_a11y(id, ROLE_BUTTON, label)?;
    Ok(id)
}

impl Panel {
    pub fn mount(ui: &mut UiMain, parent: NodeId, height: u32) -> Result<Self, UiError> {
        let apps = icons::registry();
        let first = apps.first().ok_or(UiError::NodeBad)?;
        let host = ui.add(parent, ViewSpec { kind: ViewKind::Grid, key: 0, props: grid(2, 1, None, None) })?;
        let list = ui.add(host, ViewSpec { kind: ViewKind::Grid, key: 0,
            props: grid(1, apps.len() as u8, None, None) })?;
        let detail = ui.add(host, ViewSpec { kind: ViewKind::Grid, key: 0, props: grid(1, 2, None, None) })?;
        let items = apps.iter().map(|app| add_button(ui, list, app.id_bytes())).collect::<Result<_, _>>()?;
        let open = add_button(ui, detail, first.id_bytes())?;
        let resize = add_button(ui, detail, b"Change width")?;
        let mut panel = Self { grid: host, items, open, resize, selected: 0, height, narrow: false };
        panel.select(ui, 0)?;
        panel.reflow(ui)?;
        Ok(panel)
    }

    fn select(&mut self, ui: &mut UiMain, index: usize) -> Result<(), UiError> {
        let id = icons::registry()[index].id_bytes();
        let label = [b"Open ".as_slice(), id].concat();
        ui.set_props(self.open, button(&label)?)?;
        ui.set_a11y(self.open, ROLE_BUTTON, &label)?;
        self.selected = index;
        Ok(())
    }

    fn dimensions(&self, ui: &UiMain) -> (u32, Density, bool) {
        let (w, h) = ui.viewport();
        let d = berry_appshell::display::spec_for(w, h).density;
        let width = if self.narrow { w.min(d.vp(480)) } else { w };
        (width, d, size_class_for_dp(d.px_to_dp(width)) != SizeClass::Compact)
    }

    fn reflow(&self, ui: &mut UiMain) -> Result<(), UiError> {
        let (width, _, split) = self.dimensions(ui);
        let (cols, rows) = if split { (2, 1) } else { (1, 2) };
        ui.set_props(self.grid, grid(cols, rows, Some(width), Some(self.height)))
    }

    /// Validate actual laid-out controls, not just the intended size class.
    pub fn valid(&self, ui: &UiMain) -> bool {
        let (Ok(list), Ok(open)) = (ui.bounds(self.items[self.selected]), ui.bounds(self.open))
            else { return false };
        let (w, d, split) = self.dimensions(ui);
        let positioned = if split { list.x + list.w <= open.x } else { list.y + list.h <= open.y };
        let visible = self.items.iter().chain([&self.open, &self.resize]).all(|&node| {
            ui.bounds(node).is_ok_and(|r| r.w > 0 && r.h > 0 && r.x >= 0 && r.y >= 0
                && r.x + r.w <= ui.viewport().0 as i32 && r.y + r.h <= ui.viewport().1 as i32)
        });
        elog!("tablet-shell: width_vp={} split={split} selected={} placed={}",
            d.px_to_dp(w), self.selected, positioned && visible);
        positioned && visible
    }

    pub fn click(&mut self, ui: &mut UiMain, node: NodeId) -> Result<Option<&'static [u8]>, UiError> {
        if node == self.resize {
            self.narrow = !self.narrow;
            self.reflow(ui)?;
        } else if node == self.open {
            return Ok(Some(icons::registry()[self.selected].id_bytes()));
        } else if let Some(index) = self.items.iter().position(|&item| node == item) {
            self.select(ui, index)?;
        }
        Ok(None)
    }
}
