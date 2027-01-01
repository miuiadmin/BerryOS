//! Desktop 固定入口。建树只用注册表；仅在应用窗口集合变化时读取 APP_LIVE。
use berry_appproto::LiveEntry;
use berry_gfx::cmd::Color;
use berry_guiproto as gp;
use berry_ui::desc::{IconProps, RectProps};
use berry_ui::{NodeId, Props, UiError, UiMain, ViewKind, ViewSpec, ROLE_BUTTON};

use crate::desktop::{DOCK_IDS, DOCK_SLOTS, ICON_FG};
use crate::icons::{AppEntry, NO_ICON};

pub const BACKGROUND: Color = Color { r: 18, g: 20, b: 28 };

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
enum Presence {
    #[default]
    Absent,
    Background,
    Visible,
}

impl Presence {
    fn marker(self, unit: u32) -> Props {
        let bg = match self {
            Self::Absent => BACKGROUND,
            Self::Background => Color { r: 152, g: 161, b: 181 },
            Self::Visible => Color { r: 89, g: 220, b: 255 },
        };
        Props::Rect(RectProps { bg, w: Some(unit * 5), h: Some(unit), radius: unit.div_ceil(2) as u16 })
    }
}

#[derive(Clone, Copy)]
struct Pin {
    icon: NodeId,
    marker: NodeId,
    painted: Presence,
}

#[derive(Default)]
pub struct Pins {
    slots: [Option<Pin>; DOCK_SLOTS],
    unit: u32,
}

impl Pins {
    pub fn build(ui: &mut UiMain, host: NodeId, spec: gp::DisplaySpec, margin: u32,
                 reg: &[AppEntry], lang: berry_locale::Lang) -> Result<Self, UiError> {
        let height = berry_appshell::display::bottom_bar_h(spec);
        let key = spec.nav_key_px();
        let gap = spec.density.vp(8).max(1);
        let pitch = key + gap;
        let each_side = margin.saturating_sub(gap) / pitch;
        let unit = spec.density.vp(2).max(1);
        let mut pins = Self { unit, ..Self::default() };
        if each_side == 0 || key < unit * 5 || height < key + unit * 2 { return Ok(pins); }
        let mut placed = 0;
        for (slot, &id) in DOCK_IDS.iter().enumerate() {
            let Some(app) = reg.iter().find(|e| e.id_bytes() == id && e.icon != NO_ICON) else { continue };
            if placed == 2 * each_side { break; }
            // 居中三键优先。左右各占完整键位，不挤进三键的命中区，不放无主图标。
            let edge = gap + (placed / 2) * pitch;
            let x = if placed % 2 == 0 { edge } else { spec.w - edge - key };
            let icon = ui.add(host, ViewSpec { kind: ViewKind::Icon, key: 0,
                props: Props::Icon(IconProps { id: app.icon, fg: ICON_FG, w: Some(key), h: Some(key) }) })?;
            ui.set_offset(icon, x as i32, ((height - key - unit) / 2) as i32)?;
            let label = berry_locale::app_name(lang, id).unwrap_or_else(|| app.label_bytes());
            ui.set_a11y(icon, ROLE_BUTTON, label)?;
            let marker = ui.add(host, ViewSpec { kind: ViewKind::Rect, key: 0,
                props: Presence::Absent.marker(unit) })?;
            ui.set_offset(marker, (x + (key - 5 * unit) / 2) as i32, (height - 2 * unit) as i32)?;
            pins.slots[slot] = Some(Pin { icon, marker, painted: Presence::Absent });
            placed += 1;
        }
        Ok(pins)
    }

    pub fn relabel(&self, ui: &mut UiMain, reg: &[AppEntry], lang: berry_locale::Lang) {
        for (&id, pin) in DOCK_IDS.iter().zip(&self.slots) {
            let Some(pin) = pin else { continue };
            if let Some(app) = reg.iter().find(|e| e.id_bytes() == id) {
                let _ = ui.set_a11y(pin.icon, ROLE_BUTTON, berry_locale::app_name(lang, id).unwrap_or_else(|| app.label_bytes()));
            }
        }
    }

    pub fn has_entries(&self) -> bool { self.slots.iter().any(Option::is_some) }

    pub fn hit(&self, node: NodeId) -> Option<&'static [u8]> {
        self.slots.iter().position(|p| p.is_some_and(|p| node == p.icon || node == p.marker)).map(|i| DOCK_IDS[i])
    }
}

// 不把应用 id、窗口 id 和 sid 混用。仅用表项的身份与可见性触发查询，
// 窗口移动、显示比例、铰链逐帧更新及普通 2Hz 前台轮询不引起额外 RPC。
#[derive(Default, PartialEq, Eq)]
struct Windows {
    epoch: u8,
    ids: [u16; gp::WM_WINDOWS_MAX],
    visible: u32,
}

#[derive(Default)]
pub struct Activity {
    windows: Option<Windows>,
    states: [Presence; DOCK_SLOTS],
}

impl Activity {
    fn collect(entries: &[LiveEntry<'_>]) -> [Presence; DOCK_SLOTS] {
        let mut states = [Presence::Absent; DOCK_SLOTS];
        for e in entries {
            if let Some(i) = DOCK_IDS.iter().position(|&id| id == e.id) {
                states[i] = states[i].max(if e.visible { Presence::Visible } else { Presence::Background });
            }
        }
        states
    }

    fn observe(&mut self, snap: &gp::WmSnapshot, read: impl FnOnce() -> Option<[Presence; DOCK_SLOTS]>) {
        let mut next = Windows { epoch: (snap.version >> 24) as u8, ..Windows::default() };
        let mut count = 0;
        for e in snap.entries.iter().take(snap.count).filter(|e| berry_appshell::fg::is_app_win(e)) {
            next.ids[count] = e.id;
            if e.flags & gp::WM_WIN_F_VISIBLE != 0 { next.visible |= 1 << count; }
            count += 1;
        }
        if self.windows.as_ref() == Some(&next) { return; }
        if count == 0 {
            self.states.fill(Presence::Absent);
        } else if let Some(states) = read() {
            self.states = states;
        } else {
            // 失败不是空表，不缓存失败的签名。下一次既有表查再试，不单开闹钟。
            return;
        }
        self.windows = Some(next);
    }

    pub fn sync(&mut self, ui: &mut UiMain, pins: &mut Pins, snap: &gp::WmSnapshot) -> Result<bool, UiError> {
        if !pins.has_entries() {
            if self.windows.is_some() { *self = Self::default(); }
            return Ok(false);
        }
        self.observe(snap, || crate::switcher::with_live_apps(Self::collect));
        self.paint(ui, pins)
    }

    pub fn paint(&self, ui: &mut UiMain, pins: &mut Pins) -> Result<bool, UiError> {
        let mut changed = false;
        for (slot, &state) in pins.slots.iter_mut().zip(&self.states) {
            let Some(pin) = slot else { continue };
            if pin.painted == state { continue; }
            ui.set_props(pin.marker, state.marker(pins.unit))?;
            pin.painted = state;
            changed = true;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{desktop, icons, layout_io, settings_io};
    use berry_locale::Lang;

    fn tree(ui: &mut UiMain) -> desktop::Desktop {
        let reg = DOCK_IDS.map(|id| {
            let mut e = AppEntry { id: [0; 24], id_len: id.len() as u8, label: [0; 64], label_len: id.len() as u8,
                icon: icons::NAV_HOME };
            e.id[..id.len()].copy_from_slice(id);
            e.label[..id.len()].copy_from_slice(id);
            e
        });
        let (w, h) = ui.viewport();
        let spec = gp::display_spec_at_shell(w, h, gp::Density::THREE, 4);
        desktop::build_for_spec(ui, &layout_io::default_layout(&reg), &reg, b"12:00", Lang::En,
            settings_io::BootMode::Splash, settings_io::Settings::default(), spec).unwrap()
    }

    #[test]
    fn taskbar_targets_fit_compact_and_folded_desktops() {
        for (width, height, left, expected) in [(600, 400, 0, 0), (1080, 1920, 0, 2), (1920, 1080, 0, 4), (3824, 1080, 1904, 4)] {
            let mut ui = UiMain::new(width, height);
            if left != 0 {
                ui.set_insets(berry_ui::Insets { hinge: Some(gp::Hinge { x: 1880, y: 0, w: 24, h: 0, angle_deg: 90 }), ..berry_ui::Insets::ZERO });
            }
            let desktop = tree(&mut ui);
            let bar = ui.bounds(desktop.nav_bar).unwrap();
            assert_eq!((bar.x, bar.w, bar.bottom()), (left, width as i32 - left, height as i32));
            assert_eq!(desktop.pins.slots.iter().flatten().count(), expected);
            let mut zones = vec![];
            for n in [desktop.nav.back, desktop.nav.home, desktop.nav.recents].into_iter()
                .chain(desktop.pins.slots.iter().flatten().map(|p| p.icon)) {
                let r = ui.bounds(n).unwrap();
                assert!(!r.is_empty() && r.intersect(&bar) == r, "{bar:?} {r:?}");
                assert_eq!(ui.node_at((r.x + r.w / 2) as u32, (r.y + r.h / 2) as u32), Some(n));
                assert!(zones.iter().all(|other| r.intersect(other).is_empty()));
                zones.push(r);
            }
            for slot in desktop.dock {
                let r = ui.bounds(slot.cell).unwrap();
                assert!(!r.is_empty() && r.bottom() <= bar.y, "{r:?} {bar:?}");
            }
        }
    }

    #[test]
    fn live_changes_only_repaint_markers_and_failures_preserve_last_truth() {
        let mut ui = UiMain::new(1920, 1080);
        let mut desktop = tree(&mut ui);
        let mut activity = Activity::default();
        let app = gp::WmEntry { id: 42, parent: 0, group: 0, x: 0, y: 0, w: 300, h: 200,
            layer: gp::WM_LAYER_APP, z: 0, flags: gp::WM_WIN_F_VISIBLE };
        let mut snap = gp::WmSnapshot { layout: gp::WmLayout::Free, version: 1, disp_w: 1920, disp_h: 1080,
            count: 2, entries: [app; gp::WM_WINDOWS_MAX] };
        snap.entries[1].flags |= gp::WM_WIN_F_DESKTOP;
        let entries = [LiveEntry { id: b"PHOTOS", sid: 1, visible: true }, LiveEntry { id: b"CONTACTS", sid: 2, visible: false }];
        activity.observe(&snap, || Some(Activity::collect(&entries)));
        assert!(activity.paint(&mut ui, &mut desktop.pins).unwrap());
        assert_eq!(desktop.pins.slots[0].unwrap().painted, Presence::Background);
        assert_eq!(desktop.pins.slots[1].unwrap().painted, Presence::Visible);
        ui.layout();
        let _ = ui.drain_damage();
        snap.version += 1;
        snap.entries[0].x = 12;
        activity.observe(&snap, || panic!("geometry-only change should not query APP_LIVE"));
        snap.entries[0].flags = 0;
        activity.observe(&snap, || None);
        assert!(!activity.paint(&mut ui, &mut desktop.pins).unwrap());
        assert!(ui.drain_damage().is_empty());
        activity.observe(&snap, || Some(Activity::collect(&[LiveEntry { visible: false, ..entries[0] }])));
        assert!(activity.paint(&mut ui, &mut desktop.pins).unwrap());
        assert_eq!(desktop.pins.slots[1].unwrap().painted, Presence::Background);
        snap.entries[0].layer = gp::WM_LAYER_SYSTEM;
        activity.observe(&snap, || panic!("empty desktop should not query APP_LIVE"));
        assert!(activity.paint(&mut ui, &mut desktop.pins).unwrap());
        assert!(desktop.pins.slots.iter().flatten().all(|p| p.painted == Presence::Absent));
    }
}
