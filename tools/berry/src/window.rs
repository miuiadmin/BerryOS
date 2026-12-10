//! Native device window: winit + softbuffer. The window owns presentation and
//! input mapping; it never knows whether frames came from VNC or shared memory.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use softbuffer::{Context, Surface};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, TouchPhase, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, ModifiersState, NamedKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::commands::{self, ScaleMode, ShellArgs};
use crate::control;
use crate::device::Device;
use crate::display::frame::{Frame, InputEvent, ScreenSource};
use crate::display::vnc::VncSource;
use crate::display::scale::{self, Fit};
use crate::error::{BerryError, Result};
use crate::input;
use crate::profile::Profile;
use crate::vnc_cfg;

const TOOLBAR_H: u32 = 48;
const TOOLBAR_LABELS: [&str; 6] = ["SHOT", "RES", "BOOT", "OFF", "FULL", "WEB"];
const TOOLBAR_TIPS: [&str; 6] =
    ["SCREENSHOT", "PROFILE", "REBOOT", "POWER", "FULLSCREEN", "BROWSER"];

fn toolbar_buttons(width: u32) -> [(u32, u32); 6] {
    let bw = 60u32;
    let gap = 6u32;
    let total = 6 * bw + 5 * gap;
    let mut x = width.saturating_sub(total + 8);
    let mut out = [(0, 0); 6];
    for i in 0..6 {
        out[i] = (x, bw);
        x += bw + gap;
    }
    out
}

fn toolbar_hit(width: u32, height: u32, x: f64, y: f64) -> Option<usize> {
    let bar_top = height.saturating_sub(TOOLBAR_H);
    if y < bar_top as f64 {
        return None;
    }
    let by = bar_top + 8;
    for (i, (bx, bw)) in toolbar_buttons(width).iter().enumerate() {
        if x >= *bx as f64
            && x < (*bx + *bw) as f64
            && y >= by as f64
            && y < (by + 32) as f64
        {
            return Some(i);
        }
    }
    None
}

fn glyph(ch: char, row: usize) -> u8 {
    let bits: [u8; 7] = match ch {
        'S' => [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110],
        'H' => [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001],
        'O' => [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'T' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100],
        'B' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110],
        'F' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000],
        'U' => [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110],
        'L' => [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111],
        'R' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001],
        'E' => [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111],
        'C' => [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110],
        'I' => [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111],
        'N' => [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001],
        'P' => [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000],
        'W' => [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001],
        _ => [0; 7],
    };
    bits[row]
}

fn draw_text(buf: &mut [u32], width: u32, height: u32, x: u32, y: u32, text: &str) {
    let fg = 0x00E8_ECF0;
    for (ci, ch) in text.chars().enumerate() {
        for row in 0..7 {
            let bits = glyph(ch, row);
            for col in 0..5 {
                if bits & (1 << (4 - col)) != 0 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let px = x + ci as u32 * 12 + col * 2 + dx;
                            let py = y + row as u32 * 2 + dy;
                            if px < width && py < height {
                                buf[(py * width + px) as usize] = fg;
                            }
                        }
                    }
                }
            }
        }
    }
}

fn menu_rect(width: u32, height: u32) -> (u32, u32, u32, u32) {
    let count = crate::profile::PROFILES.len() as u32;
    let w = 220u32;
    let h = count * 24 + 8;
    let x = width.saturating_sub(w + 8);
    let y = height.saturating_sub(TOOLBAR_H + h + 8);
    (x, y, w, h)
}

fn menu_hit(width: u32, height: u32, x: f64, y: f64) -> Option<usize> {
    let (mx, my, mw, mh) = menu_rect(width, height);
    if x < mx as f64 || x >= (mx + mw) as f64 || y < my as f64 || y >= (my + mh) as f64 {
        return None;
    }
    let row = ((y - my as f64) / 24.0) as usize;
    if row < crate::profile::PROFILES.len() {
        Some(row)
    } else {
        None
    }
}

fn draw_menu(buf: &mut [u32], width: u32, height: u32, current: &str) {
    let (mx, my, mw, mh) = menu_rect(width, height);
    for y in my..(my + mh).min(height) {
        for x in mx..(mx + mw).min(width) {
            buf[(y * width + x) as usize] = 0x0022_282E;
        }
    }
    for (i, p) in crate::profile::PROFILES.iter().enumerate() {
        let y = my + 4 + i as u32 * 24;
        if p.id == current {
            for yy in y..(y + 22).min(height) {
                for x in (mx + 2)..(mx + mw - 2).min(width) {
                    buf[(yy * width + x) as usize] = 0x0034_4A3A;
                }
            }
        }
        draw_text(buf, width, height, mx + 10, y + 5, &p.id.to_uppercase());
    }
}

fn draw_toolbar(buf: &mut [u32], width: u32, height: u32, armed: bool, hover: Option<usize>) {
    let bar_top = height.saturating_sub(TOOLBAR_H);
    let bar = 0x0018_1C20;
    for y in bar_top..height {
        let start = (y * width) as usize;
        let end = start + width as usize;
        if end <= buf.len() {
            buf[start..end].fill(bar);
        }
    }
    let by = bar_top + 8;
    for (i, (bx, bw)) in toolbar_buttons(width).iter().enumerate() {
        let btn = if i == 3 && armed {
            0x008B_2E2E
        } else if hover == Some(i) {
            0x003A_424A
        } else {
            0x002C_3238
        };
        for y in by..(by + 32).min(height) {
            for x in *bx..(*bx + *bw).min(width) {
                buf[(y * width + x) as usize] = btn;
            }
        }
        let label = TOOLBAR_LABELS[i];
        let tw = label.len() as u32 * 12;
        let tx = bx + (bw.saturating_sub(tw)) / 2;
        draw_text(buf, width, height, tx, by + 9, label);
    }
}

fn draw_tooltip(buf: &mut [u32], width: u32, height: u32, hover: usize) {
    let Some((bx, bw)) = toolbar_buttons(width).get(hover).copied() else {
        return;
    };
    let text = TOOLBAR_TIPS[hover];
    let tw = text.len() as u32 * 12;
    let bw_tip = tw + 10;
    let x = bx.saturating_add(bw / 2).saturating_sub(bw_tip / 2).min(width.saturating_sub(bw_tip));
    let y = height.saturating_sub(TOOLBAR_H + 26);
    for yy in y..(y + 20).min(height) {
        for xx in x..(x + bw_tip).min(width) {
            buf[(yy * width + xx) as usize] = 0x002A_3036;
        }
    }
    draw_text(buf, width, height, x + 5, y + 3, text);
}

/// Base window-open factor per panel class, in logical-point terms.
///
/// Tall panels (>1200) open smaller because they are clamped by screen height
/// anyway; everything else opens at 0.9 of the panel's logical size. The old
/// 0.8/0.55 constants were physical-pixel semantics (audit 01 §2.1): on a 2x
/// screen they halved the window, so 0.9 replaces 0.8 now that sizes below are
/// logical. Integer scale modes pass their factor through unchanged.
fn base_window_factor(scale: ScaleMode, panel_h: u32) -> f64 {
    match scale {
        ScaleMode::Integer(n) => n as f64,
        ScaleMode::Fit => {
            if panel_h > 1200 {
                0.55
            } else {
                0.9
            }
        }
    }
}

/// Default window size in LOGICAL points (audit 01 修法 a).
///
/// The panel size is scaled by `base_factor` and clamped so the window keeps
/// within 0.9 of the monitor, measured in logical points (`monitor` is
/// physical pixels + scale_factor; None = no monitor, base factor used raw).
/// Factor floor 0.2 and size floor 320x240 are unchanged, now in logical
/// points. Callers hand the result to `with_inner_size(LogicalSize)`, so the
/// OS multiplies by scale_factor: same numbers on 1x screens, double the
/// window area on 2x screens compared with the old physical-pixel math.
fn default_window_size(
    panel_w: u32,
    panel_h: u32,
    base_factor: f64,
    monitor: Option<(u32, u32, f64)>,
) -> (u32, u32) {
    let mut factor = base_factor;
    if let Some((mon_w, mon_h, scale_factor)) = monitor {
        let sf = if scale_factor > 0.0 { scale_factor } else { 1.0 };
        let screen_w = mon_w as f64 / sf;
        let screen_h = mon_h as f64 / sf;
        factor = factor
            .min(screen_w * 0.9 / panel_w.max(1) as f64)
            .min(screen_h * 0.9 / panel_h.max(1) as f64)
            .max(0.2);
    }
    let w = (panel_w as f64 * factor).round().max(320.0) as u32;
    let h = (panel_h as f64 * factor).round().max(240.0) as u32;
    (w, h)
}

pub fn run(args: ShellArgs, vnc: vnc_cfg::Launch) -> Result<()> {
    let profile = crate::profile::get(&args.profile)?;
    let image = args.image.clone();
    let accel = args.accel.clone();
    let memory = args.memory;
    let keep = args.keep;
    let session = if let Some(id) = &args.attach {
        let run = commands::find_run(Some(id))?;
        if !crate::control::is_up(&run) {
            return Err(BerryError::device(format!(
                "session {} has no control endpoint",
                run.display()
            ))
            .with_hint("run is stale; try `berry device cleanup`, then start a new session"));
        }
        let source = connect_vnc(&run)?;
        Session::Attach(Attached {
            run,
            source,
            last_poll: Instant::now(),
            last_reconnect: Instant::now(),
            down_since: None,
            dead: false,
        })
    } else {
        Session::Host(Device::start(
            args.image,
            profile.clone(),
            &args.accel,
            args.memory,
            args.display_mode,
            args.boot_mode.clone(),
            args.keep,
            "shell",
            vnc.clone(),
        )?)
    };
    let event_loop = EventLoop::new()
        .map_err(|e| BerryError::device(format!("event loop: {e}")))?;
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App::new(session, profile, args.scale, image, accel, memory, keep, args.boot_mode.clone(), vnc);
    if !args.timeout.is_zero() {
        app.deadline = Some(Instant::now() + args.timeout);
    }
    let rc = event_loop
        .run_app(&mut app)
        .map_err(|e| BerryError::device(format!("window: {e}")));
    // F51: an event-loop error must not leak the session or the WEB
    // child (`Device` has Drop, `Child` does not) — same teardown as
    // the clean exit, then propagate.
    app.session.stop();
    app.stop_web();
    rc?;
    Ok(())
}

fn connect_vnc(run: &std::path::Path) -> Result<VncSource> {
    let ep = crate::commands::vnc_endpoint(run)?;
    VncSource::connect(&ep).map_err(|e| {
        BerryError::device(format!("attach VNC {}: {e}", ep.display()))
            .with_hint("run may be stale; try `berry device cleanup` then start again")
    })
}

enum Session {
    Host(Device),
    Attach(Attached),
}

struct Attached {
    run: std::path::PathBuf,
    source: VncSource,
    last_poll: Instant,
    last_reconnect: Instant,
    down_since: Option<Instant>,
    dead: bool,
}

impl Attached {
    /// Same-run host restart: control/VNC disappear briefly. Retry the VNC
    /// source after control is back instead of treating it as a dead session.
    fn try_reconnect(&mut self) {
        if self.last_reconnect.elapsed() < Duration::from_millis(500) {
            return;
        }
        self.last_reconnect = Instant::now();
        if !control::is_up(&self.run) {
            return;
        }
        if let Ok(src) = connect_vnc(&self.run) {
            self.source = src;
            self.down_since = None;
        }
    }
}

impl Session {
    fn source_mut(&mut self) -> &mut dyn ScreenSource {
        match self {
            Self::Host(d) => d.source_mut(),
            Self::Attach(a) => &mut a.source,
        }
    }

    fn reset(&mut self) -> Result<()> {
        match self {
            Self::Host(d) => d.reset(),
            Self::Attach(a) => {
                control::request(&a.run, "power", serde_json::json!({"action":"reboot"}))?;
                Ok(())
            }
        }
    }

    fn stop_requested(&mut self) -> bool {
        match self {
            Self::Host(d) => d.stop_requested(),
            Self::Attach(a) => {
                if a.dead {
                    return true;
                }
                if a.last_poll.elapsed() < Duration::from_secs(1) {
                    return false;
                }
                a.last_poll = Instant::now();
                match control::request(&a.run, "status", serde_json::json!({})) {
                    Ok(v) => {
                        let state = v.get("state").and_then(|s| s.as_str()).unwrap_or("");
                        if state == "stopped" || state == "exited" {
                            a.dead = true;
                            true
                        } else if state == "rebooting" || state == "starting" {
                            a.down_since.get_or_insert_with(Instant::now);
                            a.try_reconnect();
                            false
                        } else {
                            if a.down_since.is_some() {
                                a.try_reconnect();
                            }
                            false
                        }
                    }
                    Err(_) => {
                        let saved = crate::run_dir::read_state(&a.run).unwrap_or_default();
                        if matches!(saved.as_str(), "stopped" | "stopping" | "failed") {
                            a.dead = true;
                            return true;
                        }
                        let since = *a.down_since.get_or_insert_with(Instant::now);
                        if since.elapsed() > Duration::from_secs(45) {
                            a.dead = true;
                            true
                        } else {
                            a.try_reconnect();
                            false
                        }
                    }
                }
            }
        }
    }

    fn stop(&mut self) {
        match self {
            Self::Host(d) => d.stop(),
            // Attach owns no QEMU: closing the window detaches, session stays.
            Self::Attach(_) => {}
        }
    }

    fn power_off(&mut self) {
        match self {
            Self::Host(d) => d.power_off(),
            Self::Attach(a) => {
                let _ = control::request(&a.run, "power", serde_json::json!({"action":"off"}));
                a.dead = true;
            }
        }
    }
}

struct App {
    session: Session,
    profile: Profile,
    scale: ScaleMode,
    window: Option<Arc<Window>>,
    /// B1-b 壳半：wgpu GPU 呈现主路（Metal）；缺席降级 softbuffer（下方字段）。
    wgpu: Option<crate::display::wgpu_pres::WgpuPresenter>,
    context: Option<Context<Arc<Window>>>,
    surface: Option<Surface<Arc<Window>, Arc<Window>>>,
    last_frame: Option<Frame>,
    last_fit: Option<Fit>,
    cursor: Option<(f64, f64)>,
    mouse_down: bool,
    mods: ModifiersState,
    show_info: bool,
    title: String,
    deadline: Option<Instant>,
    quit: bool,
    power_armed: Option<Instant>,
    hover: Option<usize>,
    menu_open: bool,
    image: Option<PathBuf>,
    accel: String,
    memory: Option<u32>,
    keep: bool,
    /// 首靴的显式开机模式（`--boot-mode`）：换分辨率与旋转两处窗内重启重传——
    /// 不传的话重启后的设备回到缺省模式（或落到环境变量 BERRY_BOOTMODE 那一档）。
    boot_mode: Option<String>,
    /// VNC 旗标（wave 11 直参化）：shell 入口经 `window::run` 传入，
    /// RES 菜单/ROTATE 的同进程重启显式重传（原 LAUNCH_STICKY 隐式
    /// 继承退役）。
    vnc: vnc_cfg::Launch,
    /// WEB 键起的 `berry vnc web --open` 后台子进程句柄（wave 11）：
    /// 存活期间二连点幂等拒；会话重启（run 目录更换）与应用退出时
    /// kill——新 run 需要重新点键取新端点。
    web_child: Option<std::process::Child>,
    /// 串口 tail（guest 旋转键 `ROTATE` 标记监听——restart_session 时重开）。
    serial: Option<crate::run_dir::Tail>,
    /// 旋转去抖：上一 ROTATE 已消费、重启后的新串口从零 tail。
    rotating: bool,
}

impl App {
    #[allow(clippy::too_many_arguments)]
    fn new(
        session: Session,
        profile: Profile,
        scale: ScaleMode,
        image: Option<PathBuf>,
        accel: String,
        memory: Option<u32>,
        keep: bool,
        boot_mode: Option<String>,
        vnc: vnc_cfg::Launch,
    ) -> Self {
        Self {
            session,
            profile,
            scale,
            window: None,
            wgpu: None,
            context: None,
            surface: None,
            last_frame: None,
            last_fit: None,
            cursor: None,
            mouse_down: false,
            mods: ModifiersState::empty(),
            show_info: false,
            title: format!("BerryOS — {}", profile.id),
            deadline: None,
            quit: false,
            power_armed: None,
            hover: None,
            menu_open: false,
            image,
            accel,
            memory,
            keep,
            boot_mode,
            vnc,
            web_child: None,
            serial: None,
            rotating: false,
        }
    }

    fn poll_frame(&mut self) -> bool {
        match self.session.source_mut().try_next_frame() {
            Some(frame) => {
                self.last_frame = Some(frame);
                true
            }
            None => false,
        }
    }

    fn draw(&mut self) {
        // B1-b 壳半：wgpu 主路——客帧 + 交互层（overlay alpha 合成）GPU 呈现。
        // 交互层绘制函数（draw_toolbar/menu/tooltip）沿用 CPU 实现，产物转
        // RGBA 写 overlay 纹理（alpha 0=透客帧/255=覆盖），shader 内合成。
        if let (Some(p), Some(w)) = (self.wgpu.as_mut(), self.window.as_ref()) {
            if let Some(frame) = self.last_frame.as_ref() {
                let size = w.inner_size();
                if size.width > 0 && size.height > 0 {
                    let (sw, sh) = (size.width, size.height);
                    // 交互层 CPU 面复用：先绘 softbuffer 形态的 u32 面，再转
                    // RGBA（alpha：交互层覆盖区 255——工具栏底/按钮/菜单面，
                    // 其余 0 透客帧）。
                    let mut ui = vec![0u32; (sw * sh) as usize];
                    let bar_top = sh.saturating_sub(TOOLBAR_H);
                    if self.menu_open {
                        draw_menu(&mut ui, sw, sh, self.profile.id);
                    } else {
                        // 工具栏底条（覆盖区 alpha 255）。
                        for y in bar_top..sh {
                            let s = (y * sw) as usize;
                            ui[s..s + sw as usize].fill(0xFF00_0000 | 0x181C20);
                        }
                        draw_toolbar(&mut ui, sw, sh, self.power_armed.is_some(), self.hover);
                        if let Some(h) = self.hover {
                            draw_tooltip(&mut ui, sw, sh, h);
                        }
                    }
                    // u32 面 → RGBA 字节面（alpha 位在 u32 高 8 位——UI 面
                    // 绘制函数只写 0x00RRGGBB，故 alpha 统一在此按覆盖区写）。
                    let mut rgba = Vec::with_capacity(ui.len() * 4);
                    for px in ui {
                        let a = (px >> 24) & 0xFF;
                        let r = px & 0xFF;
                        let g = (px >> 8) & 0xFF;
                        let b = (px >> 16) & 0xFF;
                        rgba.extend_from_slice(&[r as u8, g as u8, b as u8, a as u8]);
                    }
                    p.upload_full(frame);
                    p.upload_overlay(&rgba, sw, sh);
                    if p.present(w) {
                        return;
                    }
                }
            }
        }
        let (Some(window), Some(surface)) = (self.window.clone(), self.surface.as_mut()) else {
            return;
        };
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let Some(frame) = self.last_frame.as_ref() else {
            return;
        };
        let integer = matches!(self.scale, ScaleMode::Integer(_));
        let guest_h = size.height.saturating_sub(TOOLBAR_H).max(1);
        let fit = scale::fit(frame.width, frame.height, size.width, guest_h, integer);
        self.last_fit = Some(fit);
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return;
        };
        if surface.resize(w, h).is_err() {
            return;
        }
        let Ok(mut buffer) = surface.buffer_mut() else {
            return;
        };
        scale::render(frame, &fit, size.width, size.height, &mut buffer, 0x0010_1418);
        draw_toolbar(
            &mut buffer,
            size.width,
            size.height,
            self.power_armed.is_some(),
            self.hover,
        );
        if !self.menu_open {
            if let Some(h) = self.hover {
                draw_tooltip(&mut buffer, size.width, size.height, h);
            }
        }
        if self.menu_open {
            draw_menu(&mut buffer, size.width, size.height, self.profile.id);
        }
        if buffer.present().is_err() {
            return;
        }
        let title = format!(
            "BerryOS — {} ({}x{}){}",
            self.profile.id,
            frame.width,
            frame.height,
            if self.show_info { " · VNC" } else { "" }
        );
        if title != self.title {
            self.title = title;
            window.set_title(&self.title);
        }
    }

    fn pointer(&mut self, px: f64, py: f64, buttons: u8) {
        let (Some(frame), Some(fit)) = (self.last_frame.as_ref(), self.last_fit.as_ref()) else {
            return;
        };
        if px < 0.0 || py < 0.0 {
            return;
        }
        if let Some(w) = &self.window {
            let size = w.inner_size();
            if py >= size.height.saturating_sub(TOOLBAR_H) as f64 {
                return;
            }
        }
        if let Some((x, y)) =
            scale::window_to_guest(px as u32, py as u32, fit, frame.width, frame.height)
        {
            let _ = self
                .session
                .source_mut()
                .send_input(InputEvent::Pointer { x, y, buttons });
        }
    }

    fn select_profile(&mut self, i: usize) {
        let Some(p) = crate::profile::PROFILES.get(i).copied() else {
            return;
        };
        self.menu_open = false;
        if p.id == self.profile.id {
            self.request_redraw();
            return;
        }
        match &mut self.session {
            Session::Host(dev) => {
                dev.stop();
                // The web child serves the old run id; the new run gets a
                // fresh WEB click (idempotence guard dies with the child).
                self.stop_web();
                match Device::start(
                    self.image.clone(),
                    p,
                    &self.accel,
                    self.memory,
                    None,
                    self.boot_mode.clone(), // 重启的设备须回到启动时的开机模式
                    self.keep,
                    "shell",
                    self.vnc.clone(),
                ) {
                    Ok(dev) => self.session = Session::Host(dev),
                    Err(e) => {
                        eprintln!("resolution restart failed: {e}");
                        self.quit = true;
                        return;
                    }
                }
            }
            Session::Attach(a) => {
                let old_profile = self.profile.id;
                let mut applied = p;
                match crate::commands::restart_profile(&a.run, p.id) {
                    Ok(new_run) => {
                        // F43: restart_profile retired the old run id —
                        // kill the WEB child serving it (the Host-branch
                        // stop_web discipline: the stale child would 502
                        // into the dead run until a fresh WEB click).
                        // Field-level form: `a` stays borrowed for the
                        // swap below, so stop_web(&mut self) cannot be
                        // called here.
                        Self::stop_web_child(&mut self.web_child);
                        match connect_vnc(&new_run) {
                            Ok(src) => {
                                a.run = new_run;
                                a.source = src;
                                a.dead = false;
                                a.last_poll = Instant::now();
                                a.last_reconnect = Instant::now();
                                a.down_since = None;
                            }
                            Err(e) => {
                                eprintln!(
                                    "resolution reattach failed: {e}; rolling back to {old_profile}"
                                );
                                match crate::commands::restart_profile(&new_run, old_profile)
                                    .and_then(|r| connect_vnc(&r).map(|src| (r, src)))
                                {
                                    Ok((run, src)) => {
                                        a.run = run;
                                        a.source = src;
                                        a.dead = false;
                                        a.last_poll = Instant::now();
                                        applied = self.profile;
                                    }
                                    Err(e2) => {
                                        eprintln!("resolution rollback failed: {e2}");
                                        self.quit = true;
                                        return;
                                    }
                                }
                            }
                        }
                    }
                    Err(e) => {
                        // New-first: the old host is still alive on failure.
                        eprintln!("resolution restart failed: {e}; old host kept");
                        a.dead = false;
                        self.menu_open = false;
                        self.request_redraw();
                        return;
                    }
                }
                self.profile = applied;
            }
        }
        self.last_frame = None;
        self.last_fit = None;
        self.power_armed = None;
        self.title = format!("BerryOS — {}", self.profile.id);
        if let Some(w) = &self.window {
            w.set_title(&self.title);
            w.request_redraw();
        }
    }

    fn toolbar_click(&mut self, x: f64, y: f64) -> bool {
        let Some(w) = &self.window else {
            return false;
        };
        let size = w.inner_size();
        if self.menu_open {
            if let Some(i) = menu_hit(size.width, size.height, x, y) {
                self.select_profile(i);
                return true;
            }
            if y < size.height.saturating_sub(TOOLBAR_H) as f64 {
                self.menu_open = false;
                self.request_redraw();
                return true;
            }
        }
        let Some(i) = toolbar_hit(size.width, size.height, x, y) else {
            return y >= size.height.saturating_sub(TOOLBAR_H) as f64;
        };
        if i != 3 {
            self.power_armed = None;
        }
        match i {
            0 => self.screenshot(),
            1 => {
                self.menu_open = !self.menu_open;
            }
            2 => self.reset(),
            3 => {
                let armed = self
                    .power_armed
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
                if armed {
                    self.session.power_off();
                    self.quit = true;
                } else {
                    self.power_armed = Some(Instant::now());
                }
            }
            4 => {
                let full = w.fullscreen().is_some();
                w.set_fullscreen(if full {
                    None
                } else {
                    Some(Fullscreen::Borderless(None))
                });
            }
            5 => self.open_web(),
            _ => {}
        }
        self.request_redraw();
        true
    }

    /// WEB 键（wave 11）：后台子进程 `berry vnc web --open`——明文 run
    /// 打印环回 ws URL 并交平台浏览器，TLS run 自动落既有 https 双口
    /// 环回形态（`--open` 的 macOS `open` 剥 fragment 先例，口令不进
    /// 子进程 argv）。argv 显式带 `--run` 钉住本窗口会话的 run——多活
    /// run 时 find_run(None) 取最新 VNC run，未必是本会话（attach 态
    /// 尤甚，F62(d)）。存活期间二连点幂等拒；失败有声不致命。
    fn open_web(&mut self) {
        let alive = self
            .web_child
            .as_mut()
            .is_some_and(|c| c.try_wait().map(|s| s.is_none()).unwrap_or(false));
        if alive {
            println!("web: already serving (close the berry vnc web process to restart)");
            return;
        }
        let exe = match std::env::current_exe() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("web: cannot resolve berry executable ({e}); trying PATH");
                std::path::PathBuf::from("berry")
            }
        };
        let run = match &self.session {
            Session::Host(d) => d.run_path().to_path_buf(),
            Session::Attach(a) => a.run.clone(),
        };
        match std::process::Command::new(&exe)
            .args(["vnc", "web", "--run"])
            .arg(&run)
            .arg("--open")
            .spawn()
        {
            Ok(c) => self.web_child = Some(c),
            Err(e) => eprintln!("web: failed to start berry vnc web: {e}"),
        }
    }

    /// Kill a live WEB child, if any. Field-level form so the Attach
    /// restart path (F43) can retire the child while `self.session`
    /// stays mutably borrowed by the match around it.
    fn stop_web_child(child: &mut Option<std::process::Child>) {
        if let Some(mut c) = child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Kill the WEB child (session restart changes the run id — the old
    /// server points at a dead run; app exit must not leak it either).
    fn stop_web(&mut self) {
        Self::stop_web_child(&mut self.web_child);
    }

    fn key(&mut self, event: &winit::event::KeyEvent, pressed: bool) -> bool {
        // Host shortcuts are intercepted; everything else goes to the guest.
        if pressed {
            if let Key::Character(s) = &event.logical_key {
                let s = s.to_lowercase();
                if (self.mods.control_key() || self.mods.super_key()) && s == "s" {
                    self.screenshot();
                    return true;
                }
                if (self.mods.control_key() || self.mods.super_key()) && s == "r" {
                    self.reset();
                    return true;
                }
                if (self.mods.control_key() || self.mods.super_key()) && s == "q" {
                    self.quit = true;
                    return true;
                }
                if !self.mods.control_key() && !self.mods.super_key() && s == "i" {
                    self.show_info = !self.show_info;
                    self.request_redraw();
                    return true;
                }
                if !self.mods.control_key() && !self.mods.super_key() && s == "f" {
                    if let Some(w) = &self.window {
                        let full = w.fullscreen().is_some();
                        w.set_fullscreen(if full {
                            None
                        } else {
                            Some(Fullscreen::Borderless(None))
                        });
                    }
                    return true;
                }
            }
            if matches!(event.logical_key, Key::Named(NamedKey::Escape))
                && self.window.as_ref().is_some_and(|w| w.fullscreen().is_some())
            {
                if let Some(w) = &self.window {
                    w.set_fullscreen(None);
                }
                return true;
            }
        }
        if let Some(ks) = input::keysym(&event.logical_key) {
            let _ = self
                .session
                .source_mut()
                .send_input(InputEvent::Key { keysym: ks, down: pressed });
        }
        false
    }

    fn reset(&mut self) {
        if self.session.reset().is_ok() {
            self.last_frame = None;
            self.request_redraw();
            println!("reset: ok");
        }
    }

    fn screenshot(&mut self) {
        let Some(frame) = self.last_frame.as_ref() else {
            println!("screenshot: no frame yet");
            return;
        };
        let d = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        let name = format!("berry-shot-{}-{}.png", d.as_secs(), d.subsec_millis());
        match crate::png::write_png(std::path::Path::new(&name), frame.width, frame.height, &frame.to_rgb()) {
            Ok(()) => println!("screenshot: {name} ({}x{})", frame.width, frame.height),
            Err(e) => eprintln!("screenshot failed: {e}"),
        }
    }

    fn request_redraw(&self) {
        if let Some(w) = &self.window {
            w.request_redraw();
        }
    }

    /// guest 旋转键：tail 串口找 `ROTATE` 标记（poll 帧间隙调用）。命中
    /// → 翻转 profile 几何（1080x1920 ⇄ 1920x1080）重启会话——ramfb 几何
    /// 是宿主 fw_cfg 注入面，guest 无法自转，重启是唯一真旋转。新串口
    /// 从零 tail（防旧标记复读）。
    fn poll_rotate(&mut self) {
        if self.rotating {
            return;
        }
        let run_path = match &self.session {
            Session::Host(d) => d.run_path().to_path_buf(),
            Session::Attach(a) => a.run.clone(),
        };
        if self.serial.is_none() {
            self.serial = Some(crate::run_dir::Tail::open(&run_path.join("serial.log")));
        }
        let hit = self
            .serial
            .as_mut()
            .is_some_and(|t| {
                t.read_new();
                t.contains("ROTATE")
            });
        if hit {
            self.rotating = true;
            // 翻转几何：临时构造翻转 profile（同 id——panel/render 宽高
            // 对调），重启后窗口按新 panel 比例 letterbox。
            let p = self.profile;
            let flipped = crate::profile::Profile {
                panel_w: p.panel_h,
                panel_h: p.panel_w,
                render_w: p.render_h,
                render_h: p.render_w,
                ..p
            };
            eprintln!("berry: rotate → {}x{}", flipped.render_w, flipped.render_h);
            match &mut self.session {
                Session::Host(dev) => {
                    dev.stop();
                    self.stop_web();
                    let image = self.image.clone();
                    let accel = self.accel.clone();
                    let memory = self.memory;
                    let keep = self.keep;
                    let boot_mode = self.boot_mode.clone();
                    let vnc = self.vnc.clone();
                    match Device::start(image, flipped, &accel, memory, None, boot_mode.clone(), keep, "shell", vnc) {
                        Ok(dev) => {
                            self.profile = flipped;
                            self.session = Session::Host(dev);
                            self.title = format!("BerryOS — {} (rotated)", self.profile.id);
                            self.serial = None; // 新 run 从零 tail
                            self.rotating = false;
                            self.last_frame = None;
                            if let Some(w) = &self.window {
                                w.request_redraw();
                            }
                        }
                        Err(e) => {
                            eprintln!("berry: rotate restart failed: {e}");
                            self.rotating = false;
                        }
                    }
                }
                Session::Attach(_) => {
                    // attach 态旋转走 display set 面（restart_profile 通道）
                    // ——v1 简化：仅 Host 态支持（shell 主路径）。
                    self.rotating = false;
                }
            }
        }
    }

    fn send_touch(&mut self, x: f64, y: f64, pressed: bool) {
        self.pointer(x, y, if pressed { 1 } else { 0 });
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let factor = base_window_factor(self.scale, self.profile.panel_h);
        let monitor = event_loop.primary_monitor().map(|m| {
            let s = m.size();
            (s.width, s.height, m.scale_factor())
        });
        // Logical points, not physical pixels: `with_inner_size(LogicalSize)`
        // lets the OS apply the DPI factor, so HiDPI screens no longer halve
        // the window (audit 01 §2.1: 216x384 logical on a 2x MBP before).
        let (w, h) = default_window_size(
            self.profile.panel_w,
            self.profile.panel_h,
            factor,
            monitor,
        );
        let attrs = Window::default_attributes()
            .with_title(&self.title)
            .with_inner_size(winit::dpi::LogicalSize::new(w, h))
            .with_min_inner_size(winit::dpi::LogicalSize::new(320, 240))
            .with_resizable(true);
        let Ok(window) = event_loop.create_window(attrs) else {
            eprintln!("berry: failed to create window");
            event_loop.exit();
            return;
        };
        let window = Arc::new(window);
        // B1-b：wgpu 主路先试（Metal 合成）；失败降 softbuffer（零行为漂移）。
        let wgpu_pres = crate::display::wgpu_pres::WgpuPresenter::new(window.clone());
        if let Some(p) = wgpu_pres.as_ref() {
            eprintln!("berry: wgpu presenter on {} (Metal)", p.adapter);
        } else {
            eprintln!("berry: wgpu unavailable, fallback softbuffer");
        }
        let Ok(context) = Context::new(window.clone()) else {
            eprintln!("berry: softbuffer context failed");
            event_loop.exit();
            return;
        };
        let Ok(surface) = Surface::new(&context, window.clone()) else {
            eprintln!("berry: softbuffer surface failed");
            event_loop.exit();
            return;
        };
        self.window = Some(window);
        self.wgpu = wgpu_pres;
        self.context = Some(context);
        self.surface = Some(surface);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => {
                self.session.stop();
                event_loop.exit();
            }
            WindowEvent::Resized(_) => {
                self.request_redraw();
            }
            WindowEvent::RedrawRequested => self.draw(),
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = Some((position.x, position.y));
                let hover = self.window.as_ref().and_then(|w| {
                    let s = w.inner_size();
                    toolbar_hit(s.width, s.height, position.x, position.y)
                });
                if hover != self.hover {
                    self.hover = hover;
                    self.request_redraw();
                }
                if self.mouse_down {
                    self.pointer(position.x, position.y, 1);
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor = None;
                if self.hover.take().is_some() {
                    self.request_redraw();
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if button != MouseButton::Left {
                    return;
                }
                match state {
                    ElementState::Pressed => {
                        if let Some((x, y)) = self.cursor {
                            if self.toolbar_click(x, y) {
                                self.mouse_down = false;
                                return;
                            }
                        }
                        self.mouse_down = true;
                        if let Some((x, y)) = self.cursor {
                            self.pointer(x, y, 1);
                        }
                    }
                    ElementState::Released => {
                        self.mouse_down = false;
                        if let Some((x, y)) = self.cursor {
                            self.pointer(x, y, 0);
                        }
                    }
                }
            }
            WindowEvent::Touch(t) => {
                let (x, y) = (t.location.x, t.location.y);
                match t.phase {
                    TouchPhase::Started => {
                        if !self.toolbar_click(x, y) {
                            self.send_touch(x, y, true);
                        }
                    }
                    TouchPhase::Moved => self.send_touch(x, y, true),
                    TouchPhase::Ended | TouchPhase::Cancelled => self.send_touch(x, y, false),
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                let pressed = event.state.is_pressed();
                self.key(&event, pressed);
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                self.request_redraw();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.quit
            || self.session.stop_requested()
            || self.deadline.is_some_and(|d| Instant::now() >= d)
        {
            self.session.stop();
            event_loop.exit();
            return;
        }
        if self.poll_frame() {
            self.request_redraw();
        }
        // guest 旋转键监听（串口 ROTATE 标记 → 换几何重启）。
        self.poll_rotate();
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(16),
        ));
    }
}

#[cfg(test)]
mod toolbar_tests {
    use super::*;

    #[test]
    fn hit_test_four_buttons() {
        let (w, h) = (480u32, 1000u32);
        for (i, (bx, bw)) in toolbar_buttons(w).iter().enumerate() {
            let x = (*bx + *bw / 2) as f64;
            let y = (h - TOOLBAR_H + 24) as f64;
            assert_eq!(toolbar_hit(w, h, x, y), Some(i), "button {i}");
        }
        assert_eq!(toolbar_hit(w, h, 10.0, 500.0), None);
    }

    /// U56 (wave 11): six toolbar buttons — total width 6*bw+5*gap,
    /// right-anchored with the 8px margin, contiguous non-overlapping
    /// slots, and the label/tip arrays keep pace with the geometry.
    #[test]
    fn six_button_layout_and_arrays() {
        let (w, h) = (480u32, 1000u32);
        let (bw, gap) = (60u32, 6u32);
        let btns = toolbar_buttons(w);
        assert_eq!(btns.len(), TOOLBAR_LABELS.len());
        assert_eq!(btns.len(), TOOLBAR_TIPS.len());
        assert_eq!(btns[0].0, w - (6 * bw + 5 * gap) - 8, "right-anchored");
        for i in 0..btns.len() {
            assert_eq!(btns[i].1, bw);
            if i > 0 {
                assert_eq!(btns[i].0, btns[i - 1].0 + bw + gap, "contiguous slot {i}");
            }
        }
        for i in 0..6 {
            let x = (btns[i].0 + bw / 2) as f64;
            let y = (h - TOOLBAR_H + 24) as f64;
            assert_eq!(toolbar_hit(w, h, x, y), Some(i), "button {i}");
        }
        // The sixth key is the wave-11 WEB key.
        assert_eq!(TOOLBAR_LABELS[5], "WEB");
        assert_eq!(TOOLBAR_TIPS[5], "BROWSER");
        // A narrow window still yields six non-overlapping slots
        // (saturating anchor; geometry degenerates gracefully).
        let narrow = toolbar_buttons(300);
        assert_eq!(narrow.len(), 6);
        for pair in narrow.windows(2) {
            assert!(pair[1].0 + 60 > pair[0].0, "slots stay ordered");
        }
    }

    #[test]
    fn profile_menu_hit_and_draw() {
        let (w, h) = (480u32, 1000u32);
        let (mx, my, mw, mh) = menu_rect(w, h);
        assert!(mw >= 200 && mh >= 5 * 24);
        for i in 0..crate::profile::PROFILES.len() {
            let x = (mx + mw / 2) as f64;
            let y = (my + 4 + i as u32 * 24 + 10) as f64;
            assert_eq!(menu_hit(w, h, x, y), Some(i));
        }
        assert_eq!(menu_hit(w, h, 10.0, 500.0), None);
        let mut buf = vec![0u32; w as usize * h as usize];
        draw_menu(&mut buf, w, h, "phone");
        assert_eq!(buf[(my * w + mx) as usize], 0x0022_282E);
    }

    #[test]
    fn hover_highlight_and_tooltip() {
        let (w, h) = (480usize, 1000usize);
        let mut buf = vec![0u32; w * h];
        draw_toolbar(&mut buf, w as u32, h as u32, false, Some(0));
        let (bx, _) = toolbar_buttons(w as u32)[0];
        assert_eq!(buf[((h - TOOLBAR_H as usize) + 8) * w + bx as usize], 0x003A_424A);
        draw_tooltip(&mut buf, w as u32, h as u32, 0);
        let ty = h - TOOLBAR_H as usize - 26;
        assert!(buf[ty * w..(ty + 1) * w].iter().any(|p| *p == 0x002A_3036));
    }

    #[test]
    fn draw_bar_and_text() {
        let (w, h) = (480usize, 1000usize);
        let mut buf = vec![0u32; w * h];
        draw_toolbar(&mut buf, w as u32, h as u32, false, None);
        let bar_top = h - TOOLBAR_H as usize;
        assert_eq!(buf[bar_top * w + 2], 0x0018_1C20);
        let (bx, bw) = toolbar_buttons(w as u32)[0];
        assert_eq!(buf[(bar_top + 8) * w + bx as usize], 0x002C_3238);
        // At least one text pixel differs from the button fill.
        let text_px = (bar_top + 9..bar_top + 23)
            .flat_map(|y| (bx as usize..(bx + bw) as usize).map(move |x| (x, y)))
            .any(|(x, y)| buf[y * w + x] == 0x00E8_ECF0);
        assert!(text_px);
    }
}

#[cfg(test)]
mod default_size_tests {
    use super::*;

    // 16" MBP main screen, measured 2026-11-13 (audit 01 §2.1):
    // 3456x2234 physical @ 2.0 = 1728x1117 logical points.
    const MBP: (u32, u32, f64) = (3456, 2234, 2.0);

    #[test]
    fn hidpi_desktop_window_is_logical_not_physical() {
        // Old physical-pixel math: 540x960 x 0.8 = 432x768 *physical* =
        // 216x384 logical on this screen (audit 01 §2.1). Logical terms with
        // base 0.9: 486x864 logical, satisfying the audit acceptance of
        // ">= 480 logical points wide".
        let (w, h) = default_window_size(540, 960, 0.9, Some(MBP));
        assert_eq!((w, h), (486, 864));
        assert!(w >= 480, "desktop window {w} logical pt < 480");
        // winit semantics check: the OS turns this into 972x1728 device px.
        let phys = winit::dpi::LogicalSize::new(w as f64, h as f64).to_physical(2.0);
        assert_eq!((phys.width, phys.height), (972.0, 1728.0));
    }

    #[test]
    fn hidpi_phone_window_clamped_to_screen() {
        // phone panel 1080x2250, base 0.55: the 0.9-screen clamp binds via
        // height (0.9*1117/2250 = 0.4468) -> 483x1005 logical
        // (audit 01 §3a estimates "约 460x958").
        let (w, h) = default_window_size(1080, 2250, 0.55, Some(MBP));
        assert_eq!((w, h), (483, 1005));
        assert!(w >= 460 && h >= 950);
        assert!(h as f64 <= 0.9 * (2234.0 / 2.0) + 0.5);
    }

    #[test]
    fn one_x_screen_clamp_unchanged() {
        // On 1x screens logical == physical, so the clamp behaves exactly as
        // the old math; base 0.9 binds only when the screen is big enough.
        let (w, h) = default_window_size(540, 960, 0.9, Some((1920, 1080, 1.0)));
        assert_eq!((w, h), (486, 864)); // clamp 0.9*1080/960 = 1.0125 > 0.9
        let (w, h) = default_window_size(540, 960, 0.9, Some((1366, 768, 1.0)));
        assert_eq!((w, h), (389, 691)); // clamp 0.9*768/960 = 0.72 binds
    }

    #[test]
    fn integer_scale_passes_through_then_clamps() {
        assert_eq!(default_window_size(540, 960, 1.0, None), (540, 960));
        assert_eq!(default_window_size(540, 960, 2.0, None), (1080, 1920));
        // The 0.9-screen clamp also applies to integer bases (as before);
        // 0.9*1117/960 = 1.047 -> 565x1005 logical on the MBP.
        assert_eq!(default_window_size(540, 960, 2.0, Some(MBP)), (565, 1005));
    }

    #[test]
    fn size_and_factor_floors() {
        // Tiny panel: factor 0.9 -> 270x180, floored to 320x240 logical.
        assert_eq!(default_window_size(300, 200, 0.9, Some((800, 600, 1.0))), (320, 240));
        // Tiny screen: clamp 0.9*360/2250 = 0.144 -> factor floor 0.2
        // -> 216x450, width floored to 320.
        assert_eq!(default_window_size(1080, 2250, 0.55, Some((480, 360, 1.0))), (320, 450));
    }

    #[test]
    fn no_monitor_and_base_factors() {
        assert_eq!(default_window_size(540, 960, 0.9, None), (486, 864));
        assert_eq!(base_window_factor(ScaleMode::Fit, 960), 0.9);
        assert_eq!(base_window_factor(ScaleMode::Fit, 2250), 0.55);
        assert_eq!(base_window_factor(ScaleMode::Integer(2), 2250), 2.0);
    }
}

#[cfg(test)]
mod window_pure_tests {
    use super::*;

    /// 字母表契约（glyph 15 字母 = SHOTBFULRECINPW 的并集）：凡出现在
    /// 工具栏 label/tip 与 profile id 大写面里的字母，字形必须非全零；
    /// 表外字符（含数字与 A/D/K 等）字形恒全零 = 静默空白。新增按钮或
    /// profile 时若拼词用到表外字母，画面会静默缺字——本测就是这个
    /// 契约的防回归钉板（表外空白集显式列出，防止误当缺陷）。
    #[test]
    fn glyph_alphabet_contract() {
        let alphabet = "SHOTBFULRECINPW";
        for ch in alphabet.chars() {
            let any_set = (0..7).any(|r| glyph(ch, r) != 0);
            assert!(any_set, "alphabet letter {ch} renders blank");
        }
        // 已知空白集：数字与未收录字母——结构上就是空白（非缺陷，
        // 钉板防「数字怎么不显示」式回归误判）。
        for ch in "0123456789ADGJKMQVXYZ".chars() {
            for r in 0..7 {
                assert_eq!(glyph(ch, r), 0, "blank set {ch} row {r}");
            }
        }
    }

    /// 每行 5 bit（高 3 位恒零）——5 列字形网格的结构不变量。
    #[test]
    fn glyph_rows_are_5bit() {
        for ch in "SHOTBFULRECINPW".chars() {
            for r in 0..7 {
                assert_eq!(glyph(ch, r) >> 5, 0, "{ch} row {r} exceeds 5 bits");
            }
        }
    }

    /// draw_text 2x 像素放大落点：'S' 首行位图 0b01111 → col1..4 置色
    /// （每列横跨 2px），col0 不置；纵向同理 2px。手算锚点。
    #[test]
    fn draw_text_pixel_placements() {
        let (w, h) = (64u32, 32u32);
        let mut buf = vec![0u32; (w * h) as usize];
        draw_text(&mut buf, w, h, 10, 20, "S");
        let fg = 0x00E8_ECF0;
        // row0 = 0b01111: col 1..4 → px 12..=19, py 20..=21.
        for py in [20usize, 21] {
            for px in 12..20usize {
                assert_eq!(buf[py * w as usize + px], fg, "set px {px},{py}");
            }
            // col0 (px 10,11) stays blank.
            for px in [10usize, 11] {
                assert_eq!(buf[py * w as usize + px], 0, "blank px {px},{py}");
            }
        }
        // row1 = 0b10000: only col0 → px 10..11, py 22..23.
        for py in [22usize, 23] {
            for px in [10usize, 11] {
                assert_eq!(buf[py * w as usize + px], fg, "row1 col0");
            }
        }
        // char cell advance = 12px: second char 'H' starts at px 22.
        let mut buf2 = vec![0u32; (w * h) as usize];
        draw_text(&mut buf2, w, h, 10, 20, "SH");
        for py in [20usize, 21] {
            // 'H' row0 = 0b10001 → col0 (px 22,23) and col4 (px 30,31).
            assert_eq!(buf2[py * w as usize + 22], fg);
            assert_eq!(buf2[py * w as usize + 23], fg);
            assert_eq!(buf2[py * w as usize + 30], fg);
            assert_eq!(buf2[py * w as usize + 31], fg);
            // px 24..30 (cols 1..3 of 'H') blank in row0.
            for px in 24..30usize {
                assert_eq!(buf2[py * w as usize + px], 0);
            }
        }
    }

    /// 越界裁剪：右/下边缘处 draw_text 不 panic、越界像素零写入、
    /// 界内像素照常写入（buf 长度不受污染）。
    #[test]
    fn draw_text_clips_at_edges() {
        let (w, h) = (33u32, 31u32);
        let mut buf = vec![0u32; (w * h) as usize];
        // 'S' at x=26: cols reach px 26+8=34 (clip) and 26..33 (in-bounds
        // part of col1..2). Must not panic.
        draw_text(&mut buf, w, h, 26, 20, "S");
        assert_eq!(buf.len(), (w * h) as usize);
        let fg = 0x00E8_ECF0;
        // px 28..32 within row0 band (col1 spans px 28,29; col2 spans
        // 30,31; px 32 is col3's first half — 33 wide so still inside).
        assert_eq!(buf[20 * w as usize + 28], fg);
        assert_eq!(buf[20 * w as usize + 31], fg);
        assert_eq!(buf[20 * w as usize + 32], fg);
        // Bottom edge: y=30 → rows 0-2 (py 30..35) partial; py 30 in.
        let mut buf2 = vec![0u32; (w * h) as usize];
        draw_text(&mut buf2, w, h, 4, 30, "S");
        assert_eq!(buf2[30 * w as usize + 6], fg, "py=30 row0 visible");
    }

    /// 表外字符静默空白不 panic（字形 fallback = [0;7]）。
    #[test]
    fn draw_text_unknown_char_blank() {
        let (w, h) = (64u32, 32u32);
        let mut buf = vec![1u32; (w * h) as usize];
        draw_text(&mut buf, w, h, 0, 0, "AZ9");
        assert!(buf.iter().all(|p| *p == 1), "no pixel touched");
    }

    /// menu 几何：h = count*24+8（6 profiles → 152），右锚 8px 边距；
    /// 小窗 saturating 贴边（width < 228 → x 饱和到 0，不回绕）。
    #[test]
    fn menu_rect_geometry_and_saturation() {
        let count = crate::profile::PROFILES.len() as u32;
        let (mx, my, mw, mh) = menu_rect(480, 1000);
        assert_eq!(mw, 220);
        assert_eq!(mh, count * 24 + 8);
        assert_eq!(mx, 480 - 220 - 8);
        assert_eq!(my, 1000 - TOOLBAR_H - (count * 24 + 8) - 8);
        // Tall-window degenerate: menu top saturates at 0.
        let (sx, sy, _, sh_) = menu_rect(480, 100);
        assert_eq!((sx, sy, sh_), (252, 0, count * 24 + 8));
        // Narrow window: x saturates at 0 (no wraparound).
        let (nx, _, _, _) = menu_rect(100, 1000);
        assert_eq!(nx, 0);
    }

    /// menu_hit 行边界：每 24px 一行自菜单顶起算（顶部 4px padding 归
    /// row0）；底部 8px padding 带 None；越过行区 None。
    #[test]
    fn menu_hit_row_boundaries() {
        let (w, h) = (480u32, 1000u32);
        let count = crate::profile::PROFILES.len();
        let (_, my, _, _) = menu_rect(w, h);
        // Row i occupies [my+24i, my+24(i+1)); top padding folds into row0.
        for i in 0..count {
            let top = my + i as u32 * 24;
            assert_eq!(menu_hit(w, h, 300.0, (top + 1) as f64), Some(i));
        }
        // Bottom 8px padding band: row index would be count → None.
        let band_y = (my + (count as u32) * 24 + 4) as f64;
        assert_eq!(menu_hit(w, h, 300.0, band_y), None);
        // Above the menu and to the left: None.
        assert_eq!(menu_hit(w, h, 5.0, (my - 1) as f64), None);
    }

    /// 工具栏纵向带：按钮带 [by, by+32) 命中，其下到 bar 底的 8px 间隙
    /// 带 None；bar 顶边界线上方 None。
    #[test]
    fn toolbar_hit_vertical_band() {
        let (w, h) = (480u32, 200u32);
        let (bx, _) = toolbar_buttons(w)[0];
        let bar_top = h - TOOLBAR_H;
        let by = bar_top + 8;
        // Inside button vertical band.
        assert_eq!(toolbar_hit(w, h, (bx + 30) as f64, (by + 16) as f64), Some(0));
        // 8px gap below buttons (by+32 .. bar bottom).
        assert_eq!(
            toolbar_hit(w, h, (bx + 30) as f64, (by + 32) as f64),
            None,
            "gap below buttons"
        );
        // Just above the bar: guest area.
        assert_eq!(
            toolbar_hit(w, h, (bx + 30) as f64, (bar_top - 1) as f64),
            None
        );
        // Exactly at bar_top: still None — the 8px band above the buttons
        // (bar_top..by) is dead space inside the bar.
        assert_eq!(toolbar_hit(w, h, (bx + 30) as f64, bar_top as f64), None);
    }

    /// armed 态按钮 3 用确认红（现测只钉 hover 色，armed 色无钉板）；
    /// armed 优先级高于 hover。
    #[test]
    fn draw_toolbar_armed_color_priority() {
        let (w, h) = (480usize, 1000usize);
        let mut buf = vec![0u32; w * h];
        draw_toolbar(&mut buf, w as u32, h as u32, true, Some(3));
        let (bx, _) = toolbar_buttons(w as u32)[3];
        let by = h - TOOLBAR_H as usize + 8;
        // Armed red beats hover gray on button 3.
        assert_eq!(buf[by * w + (bx + 10) as usize], 0x008B_2E2E);
        // Hover targets button 3 only; button 0 keeps its default fill.
        assert_eq!(buf[by * w + (toolbar_buttons(w as u32)[0].0 + 10) as usize], 0x002C_3238);
    }

    /// tooltip 右缘钳位：WEB（最右按钮）BROWSER 泡在窄窗被
    /// min(width - bw_tip) 拉回界内，不越界不 panic。
    #[test]
    fn draw_tooltip_edge_clamp() {
        let (w, h) = (480u32, 200u32);
        let mut buf = vec![0u32; (w * h) as usize];
        draw_tooltip(&mut buf, w, h, 5);
        let tip = 0x002A_3036;
        let ty = h - TOOLBAR_H - 26;
        // Tip band fully within bounds and actually drawn.
        let row_hits = (ty..ty + 20)
            .filter(|y| (0..w).any(|x| buf[(*y * w + x) as usize] == tip))
            .count();
        assert!(row_hits >= 19, "tooltip drawn in {row_hits}/20 rows");
        // Out-of-range hover index: silent no-op.
        let mut buf2 = vec![0u32; (w * h) as usize];
        draw_tooltip(&mut buf2, w, h, 6);
        assert!(buf2.iter().all(|p| *p == 0));
    }
}

#[cfg(test)]
mod menu_draw_tests {
    use super::*;

    const BG: u32 = 0x0022_282E;
    const HILITE: u32 = 0x0034_4A3A;
    const FG: u32 = 0x00E8_ECF0;

    fn row_band(i: usize) -> std::ops::Range<u32> {
        let (_, my, _, _) = menu_rect(480, 1000);
        let y = my + 4 + i as u32 * 24;
        y..y + 22
    }

    /// 当前 profile 高亮带：命中行纵向 22px 全带高亮（取远离文本的右列
    /// 佐证纯填充），非当前行同列为菜单底色——高亮只落在命中行。
    #[test]
    fn draw_menu_current_highlight_band_geometry() {
        let (w, h) = (480u32, 1000u32);
        let (mx, my, mw, _) = menu_rect(w, h);
        let mut buf = vec![0u32; (w * h) as usize];
        draw_menu(&mut buf, w, h, "phone");
        let col = (mx + mw - 10) as usize; // beyond text extent, pure fill
        let idx = crate::profile::PROFILES.iter().position(|p| p.id == "phone").unwrap();
        for y in row_band(idx) {
            assert_eq!(buf[y as usize * w as usize + col], HILITE, "row {y}");
        }
        for (i, _) in crate::profile::PROFILES.iter().enumerate() {
            if i == idx {
                continue;
            }
            let mid = row_band(i).start + 11;
            assert_eq!(
                buf[mid as usize * w as usize + col],
                BG,
                "non-current row {i} must stay background"
            );
        }
        // Highlight band starts at my+4 (below the menu's top padding).
        assert_eq!(buf[(row_band(idx).start - 1) as usize * w as usize + col], BG);
        let _ = my;
    }

    /// 高亮带横向内缩 2px：[mx+2, mx+mw-2) 着色，mx+1 与 mx+mw-2 保持
    /// 底色；行间 2px 间隙带保持底色（高亮不外溢不连行）。
    #[test]
    fn draw_menu_highlight_inset_and_gap_rows() {
        let (w, h) = (480u32, 1000u32);
        let (mx, _, mw, _) = menu_rect(w, h);
        let mut buf = vec![0u32; (w * h) as usize];
        draw_menu(&mut buf, w, h, "tablet");
        let idx = crate::profile::PROFILES.iter().position(|p| p.id == "tablet").unwrap();
        let mid = row_band(idx).start + 11;
        let row = mid as usize * w as usize;
        //远离文本列与近缘列都在带内（TABLET 文本宽 6*12=72 < mw-4-10）。
        for x in [mx + 2, mx + 80, mx + mw - 3] {
            assert_eq!(buf[row + x as usize], HILITE, "inside band at {x}");
        }
        assert_eq!(buf[row + (mx + 1) as usize], BG, "left inset");
        assert_eq!(buf[row + (mx + mw - 2) as usize], BG, "right inset");
        // 行间 2px 间隙（band end .. next band start）保持底色。
        let gap_y = row_band(idx).end;
        assert_eq!(buf[gap_y as usize * w as usize + (mx + 10) as usize], BG);
    }

    /// 每个 profile 行的 id 大写文本至少落一个前景像素（PHONE 全字母
    /// 在字形表内；含表外字母的 id 如 DESKTOP 的 D/K 为空白但 E/S/T/O/P
    /// 仍渲染——每行可见性逐一钉板）。
    #[test]
    fn draw_menu_text_pixels_per_profile_row() {
        let (w, h) = (480u32, 1000u32);
        let (mx, _, _, _) = menu_rect(w, h);
        let mut buf = vec![0u32; (w * h) as usize];
        draw_menu(&mut buf, w, h, "none-of-them");
        for (i, p) in crate::profile::PROFILES.iter().enumerate() {
            let band = row_band(i);
            let has_fg = (band.start..band.end).any(|y| {
                (mx + 10..mx + 150).any(|x| buf[y as usize * w as usize + x as usize] == FG)
            });
            assert!(has_fg, "profile {} renders no text pixels", p.id);
        }
    }

    /// 退化几何裁剪：菜单矩形超出缓冲（宽 < 228、高 < 菜单高）时
    /// saturating 贴 0 后逐像素钳界——不 panic、缓冲长度不变、可见区
    /// 内照常填充（窄窗整行可见段全底色）。
    #[test]
    fn draw_menu_clips_when_menu_exceeds_buffer() {
        let (w, h) = (100u32, 60u32);
        assert_eq!(menu_rect(w, h).0, 0, "narrow saturates x to 0");
        let mut buf = vec![0u32; (w * h) as usize];
        draw_menu(&mut buf, w, h, "phone");
        assert_eq!(buf.len(), (w * h) as usize);
        for x in 0..w {
            assert_eq!(buf[x as usize], BG, "row 0 fully covered at {x}");
        }
        // 底行 y=59：menu 高 152 钳到 60 后全高都在菜单内；phone
        // （idx 2）高亮带 52..74 被钳到 60——底行落在带内应为高亮，
        // 远离文本的右列佐证（菜单内缩 2px：col < mx+mw-2=98）。
        let idx = crate::profile::PROFILES.iter().position(|p| p.id == "phone").unwrap();
        let band_top = 4 + idx as u32 * 24;
        assert!(h - 1 >= band_top && h - 1 < band_top + 22, "bottom row inside band");
        assert_eq!(buf[((h - 1) * w + w - 2) as usize], HILITE, "clipped band tail visible");
        // 带外行（y=3 顶部 padding）保持底色。
        assert_eq!(buf[3 * w as usize + 50], BG);
    }

    /// menu_hit 边界包容性：x=mx 含、x=mx+mw 排、y=my 归 row0（顶部
    /// padding 折入）、行界小数截断（23.99 → row0，24.0 → row1）、
    /// y=my-1 排除。
    #[test]
    fn menu_hit_edge_inclusivity_and_fractional_rows() {
        let (w, h) = (480u32, 1000u32);
        let (mx, my, mw, _) = menu_rect(w, h);
        assert_eq!(menu_hit(w, h, mx as f64, (my + 10) as f64), Some(0));
        assert_eq!(
            menu_hit(w, h, (mx + mw) as f64 - 0.01, (my + 10) as f64),
            Some(0),
            "just inside right edge"
        );
        assert_eq!(menu_hit(w, h, (mx + mw) as f64, (my + 10) as f64), None);
        assert_eq!(menu_hit(w, h, (mx + 5) as f64, my as f64), Some(0));
        assert_eq!(
            menu_hit(w, h, (mx + 5) as f64, my as f64 + 23.99),
            Some(0),
            "fractional stays row0"
        );
        assert_eq!(
            menu_hit(w, h, (mx + 5) as f64, (my + 24) as f64),
            Some(1),
            "exact boundary lands row1"
        );
        assert_eq!(menu_hit(w, h, (mx + 5) as f64, (my - 1) as f64), None);
    }

    /// current 无匹配 id：全菜单零高亮像素（HILITE 计数 = 0），底色与
    /// 文本照常——菜单对未知 id 静默降级不点亮任何行。
    #[test]
    fn draw_menu_without_match_no_highlight() {
        let (w, h) = (480u32, 1000u32);
        let mut buf = vec![0u32; (w * h) as usize];
        draw_menu(&mut buf, w, h, "no-such-profile");
        assert!(
            !buf.iter().any(|p| *p == HILITE),
            "unmatched current must not highlight"
        );
        assert!(buf.iter().any(|p| *p == BG));
    }

    /// base_window_factor 1200 阈值边界：panel_h=1200 不触发 0.55 档
    /// （严格大于才触发），1201 触发；Integer 模式不受 panel_h 影响。
    #[test]
    fn base_window_factor_threshold_boundary() {
        assert_eq!(base_window_factor(ScaleMode::Fit, 1200), 0.9);
        assert_eq!(base_window_factor(ScaleMode::Fit, 1201), 0.55);
        assert_eq!(base_window_factor(ScaleMode::Integer(1), 2250), 1.0);
        assert_eq!(base_window_factor(ScaleMode::Integer(3), 100), 3.0);
    }

    /// monitor scale_factor 退化守卫：0 与负值按 1.0 处理（物理像素即
    /// 逻辑点），与显式 1.0 结果逐字相同——除零面被守卫拦死。
    #[test]
    fn default_window_size_degenerate_scale_factor() {
        let expect = default_window_size(540, 960, 0.9, Some((1728, 1117, 1.0)));
        assert_eq!(expect, (486, 864));
        assert_eq!(
            default_window_size(540, 960, 0.9, Some((1728, 1117, 0.0))),
            expect,
            "zero scale factor falls back to 1.0"
        );
        assert_eq!(
            default_window_size(540, 960, 0.9, Some((1728, 1117, -2.0))),
            expect,
            "negative scale factor falls back to 1.0"
        );
    }
}

#[cfg(test)]
mod toolbar_clip_tests {
    use super::*;

    /// 窄窗按钮越界裁剪：width=300 时按钮列锚点饱和到 0，第 5/6 枚按钮
    /// 起点越过右缘 → 循环空区间零写入不 panic；部分可见按钮（第 4 枚
    /// 264..300 段）照常填充；越界右缘列保持 bar 底色。
    #[test]
    fn draw_toolbar_clips_offscreen_buttons() {
        let (w, h) = (300u32, 200u32);
        let btns = toolbar_buttons(w);
        assert_eq!(btns[0].0, 0, "saturating anchor");
        assert!(btns[5].0 >= w, "last button starts off right edge");
        let mut buf = vec![0u32; (w * h) as usize];
        draw_toolbar(&mut buf, w, h, false, None);
        assert_eq!(buf.len(), (w * h) as usize);
        let by = (h - TOOLBAR_H + 8) as usize;
        // Button 4 spans 264..324 — visible part 264..300 filled up to
        // the last column (no off-screen write, no gap).
        assert_eq!(buf[by * w as usize + 264], 0x002C_3238);
        assert_eq!(buf[by * w as usize + 299], 0x002C_3238, "partial button filled to edge");
        // Button 5 spans 330..390 — entirely off-screen; the button band
        // above (bar_top..by) keeps the bar fill where buttons exist.
        assert_eq!(buf[(by - 1) * w as usize + 290], 0x0018_1C20, "above band stays bar");
    }
}

#[cfg(test)]
mod window_deep_tests {
    use super::*;

    // —— 工具栏命中水平几何边界族 ——

    /// 按钮左右缘精确包容：x=bx 含、x=bx+bw 排（开区间右缘归下一
    /// 间隙/按钮）；相邻按钮间隙中点 None（间隙 6px 无死区误吞）。
    #[test]
    fn toolbar_hit_horizontal_edges_and_gaps() {
        let (w, h) = (480u32, 200u32);
        let btns = toolbar_buttons(w);
        let by = (h - TOOLBAR_H + 8) as f64;
        for (i, (bx, bw)) in btns.iter().enumerate() {
            assert_eq!(toolbar_hit(w, h, *bx as f64, by + 16.0), Some(i), "left edge btn {i}");
            assert_eq!(
                toolbar_hit(w, h, (*bx + *bw - 1) as f64, by + 16.0),
                Some(i),
                "last inside col btn {i}"
            );
            assert_eq!(
                toolbar_hit(w, h, (*bx + *bw) as f64, by + 16.0),
                None,
                "right edge exclusive btn {i}"
            );
        }
        // Gap midpoint between button 0 and 1 (6px gap): dead.
        let (b0, bw) = btns[0];
        let gap_mid = (b0 + bw + 3) as f64;
        assert_eq!(toolbar_hit(w, h, gap_mid, by + 16.0), None, "gap midpoint");
    }

    /// 纵向带精确边界：y=by 含（按钮顶含）、y=by+32 排（按钮底开）；
    /// y=by-0.01 仍按钮带（浮点锚在带内）。
    #[test]
    fn toolbar_hit_vertical_edges() {
        let (w, h) = (480u32, 200u32);
        let (bx, bw) = toolbar_buttons(w)[0];
        let bar_top = h - TOOLBAR_H;
        let by = bar_top + 8;
        assert_eq!(toolbar_hit(w, h, (bx + 1) as f64, by as f64), Some(0), "top edge in");
        assert_eq!(
            toolbar_hit(w, h, (bx + 1) as f64, (by + 31) as f64),
            Some(0),
            "bottom-1 in"
        );
        assert_eq!(toolbar_hit(w, h, (bx + 1) as f64, (by + 32) as f64), None, "bottom edge out");
        assert_eq!(
            toolbar_hit(w, h, (bx + bw / 2) as f64, (by - 1) as f64),
            None,
            "one above button band"
        );
    }

    /// 窄窗锚点饱和下的命中语义：width=300 时 6 槽仍生成，右缘越界
    /// 按钮起点 x 落在界内前缀段（左锚 0）照常命中——退化几何不误吞。
    #[test]
    fn toolbar_hit_narrow_window_partial_buttons() {
        let (w, h) = (300u32, 200u32);
        let btns = toolbar_buttons(w);
        assert_eq!(btns[0].0, 0, "saturated anchor at 0");
        // Buttons 0..=3 start in-bounds; each center still hit-testable.
        for i in 0..4usize {
            let (bx, bw) = btns[i];
            assert!(bx < w, "btn {i} in-bounds prefix");
            let by = (h - TOOLBAR_H + 8) as f64;
            let x = (bx + bw / 2) as f64;
            let hit = toolbar_hit(w, h, x, by + 16.0);
            if x < w as f64 {
                assert_eq!(hit, Some(i), "visible center btn {i}");
            }
        }
        // Off-screen button rect is still hit-testable in coordinate space:
        // toolbar_hit does NOT screen-clip button rects (the window simply
        // never delivers clicks past its edge). Pin the real contract —
        // button 5 starts at 330 on a 300-wide window, its center 360 hits.
        let (b5, bw5) = btns[5];
        assert!(b5 >= w, "btn 5 rect starts off right edge");
        let x5 = (b5 + bw5 / 2) as f64;
        assert_eq!(
            toolbar_hit(w, h, x5, (h - TOOLBAR_H + 24) as f64),
            Some(5),
            "off-screen rect stays hit-testable (no screen clip)"
        );
    }

    // —— tooltip 深面 ——

    /// tooltip 左钳位：SH0T 按钮（最左，bx=0 饱和锚时）泡宽 tw+10 恒
    /// <= 半宽锚，x 不下溢不 panic；右缘同理被 min 拉回——左右双缘全
    /// 界内（泡行不越界）。
    #[test]
    fn draw_tooltip_left_clamp_and_bounds() {
        // Narrow window forces anchor 0 for button 0; SCREENSHOT tip is the
        // widest (10 chars → tw=120, bw_tip=130).
        let (w, h) = (300u32, 200u32);
        let mut buf = vec![0u32; (w * h) as usize];
        draw_tooltip(&mut buf, w, h, 0);
        let tip = 0x002A_3036;
        let ty = (h - TOOLBAR_H - 26) as usize;
        // Full 20-row band must be drawn and every painted pixel in-bounds
        // by construction (no panic). Count per-row painted columns.
        let mut rows_painted = 0;
        for y in ty..(ty + 20).min(h as usize) {
            if (0..w as usize).any(|x| buf[y * w as usize + x] == tip) {
                rows_painted += 1;
            }
        }
        assert!(rows_painted >= 19, "left-clamped tip paints {rows_painted}/20 rows");
        // Right side: WEB/BROWSER on a window narrower than the anchor
        // push → clamp keeps x + bw_tip <= width.
        let (w2, h2) = (360u32, 200u32);
        let mut buf2 = vec![0u32; (w2 * h2) as usize];
        draw_tooltip(&mut buf2, w2, h2, 5);
        let mut painted2 = 0;
        let ty2 = (h2 - TOOLBAR_H - 26) as usize;
        for y in ty2..(ty2 + 20).min(h2 as usize) {
            if (0..w2 as usize).any(|x| buf2[y * w2 as usize + x] == tip) {
                painted2 += 1;
            }
        }
        assert!(painted2 >= 19, "right-clamped tip paints {painted2}/20 rows");
    }

    /// 泡内文本可见：hover 0（SCREENSHOT）泡带内至少一个前景像素
    /// （泡不只画底不画字）。
    #[test]
    fn draw_tooltip_renders_text_inside() {
        let (w, h) = (480u32, 200u32);
        let mut buf = vec![0u32; (w * h) as usize];
        draw_tooltip(&mut buf, w, h, 0);
        let fg = 0x00E8_ECF0;
        let ty = (h - TOOLBAR_H - 26) as usize;
        let has_text = (ty..(ty + 20).min(h as usize)).any(|y| {
            (0..w as usize).any(|x| buf[y * w as usize + x] == fg)
        });
        assert!(has_text, "tooltip band contains text pixels");
    }

    // —— 字形位图逐字母钉板 ——

    /// 字形表内容钉板：每字母全 7 行位图逐字节锁死（15 字母 × 7 行）。
    /// 表值漂移即红——比「非全零」更强的防回归：字形是视觉契约。
    #[test]
    fn glyph_bitmaps_exact() {
        let expect: &[(char, [u8; 7])] = &[
            ('S', [0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110]),
            ('H', [0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001]),
            ('O', [0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
            ('T', [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100]),
            ('B', [0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110]),
            ('F', [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000]),
            ('U', [0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110]),
            ('L', [0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111]),
            ('R', [0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001]),
            ('E', [0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111]),
            ('C', [0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110]),
            ('I', [0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111]),
            ('N', [0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001]),
            ('P', [0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000]),
            ('W', [0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001]),
        ];
        for (ch, rows) in expect {
            for r in 0..7 {
                assert_eq!(glyph(*ch, r), rows[r], "glyph {ch} row {r}");
            }
        }
    }

    // —— default_window_size 饱和/退化面 ——

    /// panel 维度 0：max(1) 守卫防除零，factor 钳 0.2 后 0*w 仍落
    /// 320x240 地板；不 panic。
    #[test]
    fn default_window_size_zero_panel() {
        let (w, h) = default_window_size(0, 0, 0.9, Some((800, 600, 1.0)));
        assert_eq!((w, h), (320, 240), "zero panel floors");
        // None-monitor path: raw factor on zero panel → floors too.
        assert_eq!(default_window_size(0, 960, 0.9, None), (320, 864));
    }

    /// monitor 物理面退化（0x0）：除后 clamp 极小 → factor 地板 0.2，
    /// 尺寸地板兜底；不除零不 panic。
    #[test]
    fn default_window_size_degenerate_monitor() {
        let (w, h) = default_window_size(540, 960, 0.9, Some((0, 0, 1.0)));
        assert_eq!((w, h), (320, 240));
        // Huge integer factor without monitor: no clamp, direct scale.
        assert_eq!(default_window_size(300, 200, 8.0, None), (2400, 1600));
    }
}
