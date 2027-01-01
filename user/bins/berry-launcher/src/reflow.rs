//! 桌面显示变化只在帧头提交；所有坐标仍以已映射的物理帧为准。
use super::*;
use berry_ui::{layout::{DisplayArea, DisplayTreeSlot}, Insets, UiError, MAX_NODES};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Geometry {
    frame: (u32, u32),
    area: DisplayArea,
    system: Insets,
}

impl Geometry {
    fn read(ui: &UiMain) -> Self {
        let (area, system) = ui.display_constraints();
        Self { frame: ui.frame_size(), area, system }
    }

    fn apply(self, ui: &mut UiMain) {
        if ui.frame_size() != self.frame { ui.set_viewport(self.frame.0, self.frame.1); }
        if ui.display_constraints().0 != self.area { ui.set_display_area(self.area); }
        ui.set_insets(self.system);
    }
}

pub(super) struct State {
    layout: crate::layout_io::OwnedLayout,
    shell_ids: [u16; 3],
    slots: Vec<DisplayTreeSlot>,
    applied: Geometry,
    pending: Option<(Geometry, [u32; 3])>,
    wm: Option<Insets>,
    version: Option<u32>,
    pub(super) retry: Option<u64>,
    pub(super) nav_dirty: bool,
    pub(super) contact: Option<gp::PointerEvent>,
    epoch: u64,
    await_down: bool,
}

impl State {
    pub(super) fn new(ui: &UiMain, layout: crate::layout_io::OwnedLayout, shell_ids: [u16; 3]) -> Self {
        Self { layout, shell_ids, slots: Vec::new(), applied: Geometry::read(ui), pending: None,
            wm: None, version: None, retry: None, nav_dirty: false, contact: None, epoch: 0, await_down: false }
    }

    pub(super) fn invalidate_wm(&mut self) {
        self.version = None;
    }

    pub(super) fn accepts(&mut self, event: &gp::PointerEvent) -> bool {
        if self.pending.is_some() || event.timestamp_ns < self.epoch { return false; }
        if event.phase == gp::PHASE_DOWN { self.await_down = false; }
        !self.await_down
    }
}

// 桌面自己画两条带，系统上报的有效桌面窗已避让它们；只扣额外遮挡。
// 只认本次启动持有的三枚窗号。应用自己的避让不在这里二次换算。
fn shell_insets(snap: &gp::WmSnapshot, ids: [u16; 3], ins: gp::WmInsets) -> Option<Insets> {
    let shell = |id, layer| snap.entries.iter().take(snap.count).find(|e|
        e.id == id && e.layer == layer && e.flags & gp::WM_WIN_F_DESKTOP != 0);
    let desk = shell(ids[1], gp::WM_LAYER_APP)?;
    let bar = |id, role| shell(id, gp::WM_LAYER_SYSTEM)
        .filter(|e| gp::wm_win_sys_role(e) == role && e.flags & gp::WM_WIN_F_VISIBLE != 0)
        .map_or(0, |e| e.h);
    let right = snap.disp_w.saturating_sub(desk.x).saturating_sub(desk.w);
    let bottom = snap.disp_h.saturating_sub(desk.y).saturating_sub(desk.h);
    Some(Insets {
        left: u32::from(desk.x.max(ins.cutout_left)),
        right: u32::from(right.max(ins.cutout_right)),
        top: u32::from(desk.y.max(ins.status_top).saturating_sub(bar(ids[0], gp::WM_SYS_ROLE_STATUS))),
        bottom: u32::from(bottom.max(ins.nav_bottom).max(ins.ime_bottom)
            .saturating_sub(bar(ids[2], gp::WM_SYS_ROLE_NAV))),
        hinge: (ins.hinge != gp::HINGE_NONE).then_some(ins.hinge),
    })
}

impl LoopHost {
    pub(super) fn publish_nav_geometry(&self, ui: &UiMain) {
        let (vw, vh) = ui.frame_size();
        let centre = |n: NodeId| ui.bounds(n).map(|r| (r.x + r.w / 2, r.y + r.h / 2)).unwrap_or((-1, -1));
        let (bx, by) = centre(self.desktop.nav.back);
        let (hx, hy) = centre(self.desktop.nav.home);
        let (rx, ry) = centre(self.desktop.nav.recents);
        elog!("launcher: navgeom w={vw} h={vh} back={bx},{by} home={hx},{hy} recents={rx},{ry} end");
    }

    pub(super) fn display_head(&mut self, ui: &mut UiMain, now: u64) {
        let event = self.drain_table_events();
        if let Some(style) = self.style_evt.take() {
            if style.radius_permille != ui.radius_scale() {
                ui.set_radius_scale(style.radius_permille);
                ui.wake(now);
            }
            self.pending_density = (Some(style.density()) != appshell::display::density()).then(|| style.density());
        }
        if event || self.fgst.due(now) || (self.hw != 0 && self.reflow.version.is_none() && !self.launched) {
            self.fgst.step(now);
            self.poll_fg(ui, now, if event { "evt" } else { "poll" });
        }
        self.sync_display(ui, now);
    }

    pub(super) fn observe_shell(&mut self, ui: &mut UiMain, snap: &gp::WmSnapshot, now: u64) {
        if self.reflow.version == Some(snap.version) { return; }
        // VMO/stride 由 pump 持有。异尺寸快照不能用来直接改写映射尺寸或猜旋转方向。
        if ui.frame_size() != (u32::from(snap.disp_w), u32::from(snap.disp_h)) { return; }
        if let Some(ins) = self.insets_get() {
            self.reflow.version = Some(snap.version);
            if self.hinge.external_change(snap.version, &ins.hinge) {
                let _ = ui.retarget_hinge(ins.hinge.angle_deg, now);
            }
            self.reflow.wm = shell_insets(snap, self.reflow.shell_ids, ins);
            if let Some(e) = foreground_entry(snap).filter(|e| gp::wm_win_edge_to_edge(e)) {
                self.fg_insets = Some((snap.version, *e, ins));
            }
        } else {
            self.fgst.retry_fast(now);
        }
    }

    /// 终止旧窗内指针，保留同一 feeder、键盘队列和在途 poll。绝不把原手势的 UP 发给新窗。
    pub(super) fn cancel_app_contact(&mut self, now: u64) {
        if let (Some(i), Some(mut ev)) = (self.router.gesture.take(), self.reflow.contact.take()) {
            ev.phase = gp::PHASE_CANCEL;
            ev.timestamp_ns = now.max(ev.timestamp_ns);
            ev.history_len = 0;
            ev.buttons = 0;
            ev.pressure = 0;
            if let Some(f) = self.router.feeders[i].as_mut() {
                f.push(ev);
                self.feed_last_ns = Some(now);
            }
        }
    }

    #[inline(never)]
    fn sync_display(&mut self, ui: &mut UiMain, now: u64) {
        let live = Geometry::read(ui);
        let old = self.reflow.applied;
        let mut next = live;
        if let Some((pending, stamp)) = self.reflow.pending {
            // 回滚后读取到的是旧几何。只让宿主明确重发的分量替换待处理值。
            let observed = ui.display_updates();
            if stamp[0] == observed[0] { next.frame = pending.frame; }
            if stamp[1] == observed[1] { next.area = pending.area; }
            if stamp[2] == observed[2] { next.system = pending.system; }
        }
        if let Some(insets) = self.reflow.wm.take() { next.system = insets; }
        // 密度滑杆只在桌面态改自有窗口，前台应用的输入和绘制作用域保持原样。
        let density = self.pending_density.filter(|_| !self.fgst.fg);
        // 传感器同一分区逐度更新：保留正在拖动的指针、分页弹簧、节点代际。
        // 只在确实改变可用矩形时才走换树事务；显式切换宿主分区不走捷径。
        if density.is_none() && self.reflow.pending.is_none() && next != old
            && next.frame == old.frame && next.area == old.area
            && next.area.select(next.frame.0, next.frame.1, next.system) == self.pane
        {
            if live != next { next.apply(ui); }
            self.reflow.applied = next;
            return;
        }
        if next == old && density.is_none() {
            if self.reflow.pending.take().is_some() {
                self.reflow.retry = None;
                self.reflow.epoch = now;
                self.reflow.await_down = true;
                ui.cancel_display_contacts();
                self.wake_unless_fg(ui, now);
            }
            return;
        }
        // 相同的失败请求重复上报也要遵守退避；更新的有效尺寸可提前恢复。
        if self.reflow.pending.is_some_and(|(pending, _)| pending == next)
            && self.reflow.retry.is_none_or(|dl| now < dl) {
            if live != old { old.apply(ui); }
            self.reflow.pending = Some((next, ui.display_updates()));
            return;
        }
        // 若嵌入方已更新 Ui，事务原像仍必须指向当前桌面树的坐标系。
        if live != old { old.apply(ui); }
        let prev_density = appshell::display::density();
        if let Some(d) = density { appshell::display::set_density(d); }
        self.cancel_app_contact(now);
        // 建树失败也可能继续使用当前树，不能指望换树来清除旧手势。
        if self.reflow.pending.is_none() {
            ui.cancel_display_contacts();
            let root = ui.root();
            self.desktop.pager.on_msg(ui, &berry_ui::sdk::Msg::Cancel { node: root });
            if let Some(sw) = &mut self.switcher { sw.ctrl.on_cancel(now); }
            self.sw_ptr_n = 0;
            self.sw_ptrs.fill(None);
            self.sw_engine_stream = false;
            self.close_tap = None;
            self.close_tap_due = None;
        }
        let result = self.rebuild_tree(ui, next, now);
        let (desktop, switcher) = match result {
            Ok(tree) => tree,
            Err(err) => {
                if density.is_some() {
                    appshell::display::set_density(prev_density.unwrap_or(gp::Density { num: 0, den: 0 }));
                }
                if self.reflow.pending.is_none() { elog!("launcher: display rebuild deferred: {err:?}"); }
                self.reflow.pending = Some((next, ui.display_updates()));
                // 合盖没有可重试的内屏，每秒四次重建只会耗电。等新姿态/外屏事件。
                let closed = next.system.hinge.is_some_and(|h| gp::fold_posture(&h) == gp::FoldPosture::Closed);
                self.reflow.retry = (!closed).then(|| now.saturating_add(250_000_000));
                return;
            }
        };
        let bars = (desktop.status_h, desktop.nav_h);
        let restyle = old.frame != next.frame || bars != (self.desktop.status_h, self.desktop.nav_h);
        let pins_appeared = desktop.pins.has_entries() && !self.desktop.pins.has_entries();
        self.desktop = desktop;
        self.switcher = switcher;
        self.pane = ui.display_rect();
        self.reflow.applied = next;
        self.reflow.retry = None;
        self.reflow.pending = None;
        self.reflow.epoch = now;
        self.reflow.await_down = true;
        self.reflow.nav_dirty = true;
        // tablet_down 保留物理按下态，下一笔持续接触只能生成 MOVE，不会伪造新 DOWN。
        self.sw_ptr_n = 0;
        self.sw_ptrs.fill(None);
        self.sw_engine_stream = false;
        self.close_tap = None;
        self.close_tap_due = None;
        self.close_band_h = 0;
        self.sem_disp_len = 0;
        self.kseq = keynav::KSEQ_BASE;
        self.motion_clock = MotionClock::default();
        self.band_dirty.fill(None);
        self.ink_seeded = false;
        self.band_full_repaint = self.fgst.fg && !self.fg_e2e;
        self.last_clock = None;
        self.wall_clock = WallClock::default();
        self.discard_pending_close();
        if let Some(op) = self.opening.take() {
            if let Some(app) = crate::openanim::retire_for_display(op) {
                if self.pending_spawn.is_none() { self.queue_spawn_app(ui, app, false, now); }
            }
        }
        if density.is_some() { self.pending_density = None; }
        if self.hw != 0 && restyle {
            crate::restyle_windows(self.hw, &mut [0; 256], &mut [0; 256], &mut [0; 8], self.reflow.shell_ids, next.frame, bars);
        }
        if self.hw != 0 && pins_appeared {
            // 变宽后首次有固定入口，哪怕应用集合没变也补取一次在场状态。
            self.poll_fg(ui, now, "pins");
        }
        self.wake_unless_fg(ui, now);
    }

    #[inline(never)]
    fn rebuild_tree(&mut self, ui: &mut UiMain, next: Geometry, now: u64)
        -> Result<(Desktop, Option<crate::switcher::Switcher>), UiError> {
        let slots = &mut self.reflow.slots;
        if slots.len() < MAX_NODES {
            slots.try_reserve_exact(MAX_NODES - slots.len()).map_err(|_| UiError::NodeFull)?;
            slots.resize_with(MAX_NODES, DisplayTreeSlot::default);
        }
        let clock = self.last_clock.as_ref().map_or(appshell::scene::STATUS_CLOCK as &[u8], |c| c.text());
        ui.try_rebuild_display_tree(slots, |ui| {
            next.apply(ui);
            let (w, h) = ui.viewport();
            // 极小/全遮挡时先不提交不可交互的树，后续变化可立即重试。
            let spec = appshell::display::spec_for(w, h);
            if w == 0 || h <= spec.status_h().saturating_add(berry_appshell::display::bottom_bar_h(spec)) { return Err(UiError::NodeBad); }
            let mut d = desktop::rebuild(ui, &self.reflow.layout, &self.desktop, clock, self.locale.lang)?;
            self.activity.paint(ui, &mut d.pins)?;
            if self.breath_lit { ui.set_text(d.breath, BREATH_ON)?; }
            if self.pending_spawn.is_some() { ui.set_text(d.busy, BUSY_ON)?; }
            if self.power_armed.is_some() { set_power_face(ui, &d.nav, true); }
            let sw = self.switcher.as_ref().map(|old|
                crate::switcher::reflow(ui, old, &d, self.locale.lang, now)).transpose()?;
            if self.fg_e2e { ui.set_paint_scope(&[d.status.left, d.status.right, d.nav_bar])?; }
            ui.layout();
            Ok((d, sw))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use appshell::pump::HostHooks;
    use berry_ui::sdk::{DisplayFeature, PanePreference, RectI};

    fn host(ui: &mut UiMain) -> LoopHost {
        let layout = crate::layout_io::default_layout(&[]);
        let locale = appshell::locale::Locale::default_locale();
        let desktop = desktop::build(ui, &layout, &[], b"12:00", locale.lang,
            settings_io::BootMode::Splash, settings_io::Settings::default()).unwrap();
        ui.layout();
        let mut host = initial_host(ui, desktop, layout, [1, 2, 3], locale, 0, 0, 0, 0, false, true, false);
        host.launched = true;
        host.first_frame_ns = Some(1);
        host
    }

    #[test]
    fn late_animation_does_not_steal_the_only_slot_after_hinge_rebuild() {
        use berry_ui::anim::{Anim, AnimProp, Easing, SpringPreset, SpringProp};
        let mut ui = UiMain::new(2184, 1920);
        let mut host = host(&mut ui);
        let old = host.desktop.nav.home;
        let hinge = DisplayFeature::Hinge(RectI::new(1080, 0, 24, 1920));
        ui.set_display_area(DisplayArea::new(&[hinge], PanePreference::At { x: 1200, y: 400 }).unwrap());
        host.on_head(&mut ui, 20);
        let current = host.desktop.nav.home;
        assert_eq!(ui.kind_of(old), Err(UiError::NodeBad));
        desktop::apply_motion_setting(&mut ui, true);
        ui.set_motion_policy(berry_ui::MotionPolicy { max_active: 1, ..ui.motion_policy() });
        ui.anim_add(Anim { node: old, prop: AnimProp::OffsetX, from: 0, to: 40,
            start_ns: u64::MAX, dur_ns: 100_000_000, easing: Easing::Linear }).unwrap();
        let motion = SpringProp::new(current, AnimProp::OffsetY, 0, -4, 0, SpringPreset::Smooth);
        assert_eq!(ui.spring_add(motion), Ok(()));
        assert_eq!(ui.spring_add(motion), Err(UiError::AnimFull));
    }

    #[test]
    fn equal_panes_drop_old_swipe_and_accept_a_fresh_edge_grab() {
        use berry_ui::{Axis, Msg};
        let mut ui = UiMain::new(2184, 1920);
        let pane = |x| DisplayArea::new(&[DisplayFeature::Hinge(RectI::new(1080, 0, 24, 1920))],
            PanePreference::At { x, y: 480 }).unwrap();
        ui.set_display_area(pane(600));
        let mut host = host(&mut ui);
        let old = host.desktop.pager.page_node(0).unwrap();
        let y = ui.bounds(old).unwrap().y as u32 + 10;
        assert!(host.desktop.pager.on_msg(&mut ui, &Msg::DragStart { node: old, axis: Axis::X, x: 800, y }));
        assert!(host.desktop.pager.on_msg(&mut ui, &Msg::DragMove { node: old, x: 200, y, resampled: false }));
        ui.set_display_area(pane(1600));
        host.on_head(&mut ui, 20);
        assert_eq!(host.pane, RectI::new(1104, 0, 1080, 1920));
        assert!(!host.desktop.pager.on_msg(&mut ui, &Msg::DragEnd { node: old, vx: -900, vy: 0 }));
        assert_eq!(host.desktop.pager.page(), 0);
        let node = host.desktop.pager.page_node(0).unwrap();
        assert_eq!(ui.bounds(node).unwrap().x, 1104);
        desktop::apply_motion_setting(&mut ui, true);
        let pager = &mut host.desktop.pager;
        let start = |x| Msg::DragStart { node, axis: Axis::X, x, y };
        let moved = |x| Msg::DragMove { node, x, y, resampled: false };
        assert!(pager.on_msg(&mut ui, &start(1400)));
        assert!(pager.on_msg(&mut ui, &moved(1500)));
        assert!(pager.on_msg(&mut ui, &Msg::DragEnd { node, vx: 700, vy: 0 }));
        assert!(pager.tick(&mut ui, 30));
        assert_eq!(ui.bounds(node).unwrap().x, 1154);
        assert!(pager.on_msg(&mut ui, &start(1480)));
        assert!(pager.on_msg(&mut ui, &moved(1480)));
        assert_eq!(ui.bounds(node).unwrap().x, 1154);
        assert_eq!(pager.next_wakeup(), None);
    }

    #[test]
    fn frame_head_transfers_page_filter_and_navigation_without_reusing_pointer() {
        let mut ui = UiMain::new(2184, 1920);
        let mut host = host(&mut ui);
        host.desktop.pager.snap_to(&mut ui, 2);
        host.desktop.sys.filter = 1;
        desktop::switch_sys_page(&mut ui, &mut host.desktop, 1).unwrap();
        ui.layout();
        let old = host.desktop.nav.home;
        let r = ui.bounds(old).unwrap();
        let x = (r.x + r.w / 2) as u32;
        let y = (r.y + r.h / 2) as u32;
        ui.push_pointer(PtrEvent::from_wire(gp::PHASE_DOWN, 1, x, y, 10, 1, 500)).unwrap();
        assert!(!ui.pump_input(0).is_empty());
        host.tablet_down = true;
        let hinge = DisplayFeature::Hinge(RectI::new(1080, 0, 24, 1920));
        ui.set_display_area(DisplayArea::new(&[hinge], PanePreference::At { x: 1200, y: 400 }).unwrap());
        host.on_head(&mut ui, 20);
        assert_eq!(host.pane, RectI::new(1104, 0, 1080, 1920));
        assert_eq!((host.desktop.pager.page(), host.desktop.tabs.cur, host.desktop.sys.filter), (2, 1, 1));
        assert!(host.desktop.sys.apps.is_some());
        assert_eq!(ui.kind_of(old), Err(UiError::NodeBad));
        host.native_pointer(&mut ui, &[255, 1, 0, 99, 0, 64], 21);
        host.native_pointer(&mut ui, &[255, 0, 0, 99, 0, 64], 22);
        assert!(ui.pump_input(0).is_empty());
        let home = host.desktop.nav.home;
        host.on_head(&mut ui, 23);
        assert_eq!(host.desktop.nav.home, home);
        let r = ui.bounds(home).unwrap();
        assert_eq!(ui.node_at((r.x + r.w/2) as u32, (r.y + r.h/2) as u32), Some(home));
        ui.rotate_display_cw(Insets::ZERO);
        host.on_head(&mut ui, 24);
        assert_eq!(host.pane, RectI::new(0, 1104, 1920, 1080));
        assert_eq!(host.desktop.sys.w, 1920);
        assert_eq!(host.desktop.pager.page(), 2);
        assert_eq!(host.desktop.tabs.cur, 1);
        desktop::switch_sys_page(&mut ui, &mut host.desktop, 2).unwrap();
        ui.set_insets(Insets { right: 16, ..Insets::ZERO });
        host.on_head(&mut ui, 25);
        assert_eq!(host.desktop.tabs.cur, 2);
        let slider = host.desktop.sys.setpg.as_ref().unwrap().vol_slider;
        assert!(ui.bounds(slider).unwrap().bottom() <= ui.bounds(host.desktop.tabs.bar_inst).unwrap().y);
    }

    #[test]
    fn failed_reflow_reverts_then_new_metrics_recover_with_foreground_session() {
        let mut ui = UiMain::new(1080, 1920);
        let mut host = host(&mut ui);
        let old = host.desktop.nav.home;
        host.fgst.fg = true;
        host.fg_e2e = true;
        ui.set_paint_scope(&[old]).unwrap();
        host.fg_rect = Some((0, 117, 1080, 1668));
        host.router.register(b"app", 13, inputfeed::Reregister::NewInstance);
        let ev = gp::PointerEvent { timestamp_ns: 2, phase: gp::PHASE_DOWN, pointer_id: 7,
            device_id: gp::DEV_POINTER, x: 700, y: 400, ..inputfeed::zero_event() };
        assert!(host.on_pointer_frame(&ev));
        ui.set_insets(Insets { bottom: 1920, ..Insets::ZERO });
        host.sync_display(&mut ui, 3);
        assert!(host.reflow.retry.is_some());
        assert_eq!(host.desktop.nav.home, old);
        assert_eq!(ui.display_rect(), RectI::new(0, 0, 1080, 1920));
        assert!(ui.paint_scoped());
        assert!(host.on_pointer_frame(&gp::PointerEvent {phase: gp::PHASE_UP, timestamp_ns: 4, ..ev}));
        ui.set_insets(Insets { left: 20, ..Insets::ZERO });
        host.sync_display(&mut ui, 5);
        assert_eq!(host.reflow.retry, None);
        assert!(host.fgst.fg && host.fg_e2e && ui.paint_scoped());
        assert_eq!(host.fg_rect, Some((0, 117, 1080, 1668)));
        assert_eq!(host.router.gesture, None);
        let mut batch = [inputfeed::zero_event(); gp::INPUT_EVENTS_MAX];
        let f = host.router.feeders[0].as_ref().unwrap();
        assert_eq!(f.h, 13);
        assert_eq!(f.peek(&mut batch, 4), 2);
        assert_eq!((batch[1].phase, batch[1].pointer_id), (gp::PHASE_CANCEL, 7));
        assert!(host.on_pointer_frame(&gp::PointerEvent {phase: gp::PHASE_UP, timestamp_ns: 6, ..ev}));
        assert_eq!(host.router.fg_backlog(), 2);
        assert_eq!(ui.kind_of(old), Err(UiError::NodeBad));
        ui.set_display_area(DisplayArea::new(&[DisplayFeature::FoldY(960)], PanePreference::Largest).unwrap());
        host.sync_display(&mut ui, 7);
        let r = ui.bounds(host.desktop.nav.home).unwrap();
        let nav = gp::PointerEvent { timestamp_ns: 8, x: (r.x + r.w/2) as u32, y: (r.y + r.h/2) as u32, ..ev };
        assert!(inputfeed::in_rect(nav.x, nav.y, host.fg_rect.unwrap()));
        assert!(!host.on_pointer_frame(&nav));
        assert_eq!(ui.node_at(nav.x, nav.y), Some(host.desktop.nav.home));
        assert_eq!(host.router.fg_backlog(), 2);
    }

    #[test]
    fn restored_original_insets_cancel_obsolete_retry_and_accept_new_down() {
        let mut ui = UiMain::new(1080, 1920);
        let mut host = host(&mut ui);
        let home = host.desktop.nav.home;
        ui.set_insets(Insets { bottom: 1920, ..Insets::ZERO });
        host.sync_display(&mut ui, 3);
        assert_eq!(host.reflow.retry, Some(250_000_003));
        ui.set_display_area(DisplayArea::default());
        host.sync_display(&mut ui, 4);
        assert_eq!(host.reflow.retry, Some(250_000_003));
        ui.set_insets(Insets { bottom: 1920, ..Insets::ZERO });
        host.sync_display(&mut ui, 4);
        assert_eq!(host.reflow.retry, Some(250_000_003));
        // 本地回滚已把 Insets 写回零；宿主这次显式写零仍是更新的观测。
        ui.set_insets(Insets::ZERO);
        host.sync_display(&mut ui, 4);
        assert_eq!(host.reflow.retry, None);
        assert_eq!(host.reflow.pending, None);
        assert_eq!(host.desktop.nav.home, home);
        let mut ev = inputfeed::zero_event();
        ev.timestamp_ns = 5;
        ev.phase = gp::PHASE_UP;
        assert!(!host.reflow.accepts(&ev));
        ev.phase = gp::PHASE_DOWN;
        assert!(host.reflow.accepts(&ev));
        host.sync_display(&mut ui, 500_000_000);
        assert_eq!(host.reflow.retry, None);
    }

    #[test]
    fn angle_only_update_keeps_node_and_closed_waits_without_retry_timer() {
        let mut ui = UiMain::new(2184, 1920);
        let mut host = host(&mut ui);
        let fold = |angle_deg| Insets { left: 20, right: 4,
            hinge: Some(gp::Hinge { x: 1080, y: 0, w: 24, h: 0, angle_deg }), ..Insets::ZERO };
        host.reflow.wm = Some(fold(80));
        host.sync_display(&mut ui, 30);
        let key = host.desktop.nav.home;
        assert_eq!(host.pane, RectI::new(1104, 0, 1076, 1920));
        let _ = ui.drain_damage();
        host.reflow.wm = Some(fold(85));
        host.sync_display(&mut ui, 40);
        assert_eq!(host.desktop.nav.home, key);
        assert_eq!(ui.insets().hinge, fold(85).hinge);
        assert!(ui.drain_damage().is_empty());
        host.reflow.wm = Some(fold(5));
        host.sync_display(&mut ui, 50);
        assert!(host.reflow.pending.is_some() && host.reflow.retry.is_none());
        assert!(!host.reflow.accepts(&gp::PointerEvent { timestamp_ns: 60, phase: gp::PHASE_DOWN, ..inputfeed::zero_event() }));
        host.sync_display(&mut ui, 9_000_000_000);
        assert_eq!(host.desktop.nav.home, key);
        host.reflow.wm = Some(fold(180));
        host.sync_display(&mut ui, 9_000_000_001);
        assert!(host.reflow.pending.is_none());
        assert_ne!(host.desktop.nav.home, key);
        assert_eq!(host.pane, RectI::new(20, 0, 2160, 1920));
    }

    #[test]
    fn taskbar_hit_routes_to_existing_spawn_and_dedup_paths() {
        let mut ui = UiMain::new(1920, 1080);
        let mut entry = icons::AppEntry { id: [0; 24], id_len: 8, label: [0; 64], label_len: 8, icon: icons::NAV_HOME };
        entry.id[..8].copy_from_slice(b"SETTINGS");
        entry.label[..8].copy_from_slice(b"Settings");
        let layout = crate::layout_io::default_layout(&[entry]);
        let locale = appshell::locale::Locale::default_locale();
        let spec = gp::display_spec_at_shell(1920, 1080, gp::Density::THREE, 4);
        let desktop = desktop::build_for_spec(&mut ui, &layout, &[entry], b"12:00", locale.lang,
            settings_io::BootMode::Splash, settings_io::Settings::default(), spec).unwrap();
        let key = ui.a11y_iter().find(|e| desktop.pins.hit(e.node).is_some()).unwrap().node;
        let r = ui.bounds(key).unwrap();
        let hit = ui.node_at((r.x + r.w / 2) as u32, (r.y + r.h / 2) as u32).unwrap();
        assert_eq!(hit, key);
        let mut host = initial_host(&ui, desktop, layout, [1, 2, 3], locale, 0, 0, 0, 0, false, true, false);
        host.fgst.fg = true;
        assert!(host.nav_key_fire(&mut ui, hit, 123));
        let app = host.pending_spawn.take().unwrap().app;
        assert_eq!(&app.id[..app.id_len as usize], b"SETTINGS");
        host.spawn_dedup = Some((app, 123));
        assert!(host.nav_key_fire(&mut ui, hit, 124));
        assert!(host.pending_spawn.is_none());
    }

    #[test]
    fn wm_content_excludes_own_bands_exactly_once() {
        assert_eq!(crate::shell_rects((2184, 1920), (0, 132)),
            [(0, 0, 2184, 0), (0, 0, 2184, 1920), (0, 1788, 2184, 132)],
            "物理横屏、竖向分区：WM 底窗必须使用 44vp 而不是 40vp");
        let base = gp::WmEntry { id: 2, parent: 0, group: 0, x: 0, y: 117, w: 1080, h: 1668,
            layer: gp::WM_LAYER_APP, z: 0, flags: gp::WM_WIN_F_DESKTOP | gp::WM_WIN_F_VISIBLE };
        let mut snap = gp::WmSnapshot { layout: gp::WmLayout::Fullscreen, version: 1, disp_w: 1080, disp_h: 1920, count: 3,
            entries: [base; gp::WM_WINDOWS_MAX] };
        snap.entries[0] = gp::WmEntry { id: 1, layer: gp::WM_LAYER_SYSTEM, group: gp::WM_SYS_ROLE_STATUS, y: 0, h: 117, ..base };
        snap.entries[2] = gp::WmEntry { id: 3, layer: gp::WM_LAYER_SYSTEM, group: gp::WM_SYS_ROLE_NAV, y: 1785, h: 135, ..base };
        let wm = gp::WmInsets { status_top: 117, nav_bottom: 135, ..gp::WM_INSETS_ZERO };
        assert_eq!(shell_insets(&snap, [1,2,3], wm), Some(Insets::ZERO));
        let wm = gp::WmInsets { ime_bottom: 400, cutout_left: 10, ..wm };
        assert_eq!(shell_insets(&snap, [1,2,3], wm), Some(Insets { left: 10, bottom: 265, ..Insets::ZERO }));
        assert_eq!(shell_insets(&snap, [1,9,3], wm), None);
    }
}
