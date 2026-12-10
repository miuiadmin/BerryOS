//! openanim —— 开应用放大动画（2026-12-04）与关应用收起动画（2026-12-05）：同一支弹簧的两段。
//!
//! 点桌面图标或坞图标开应用时，一张圆角卡从图标位放大到应用窗位（[`OpenZoom`]，与切换器收口
//! 同一支弹簧反着走），走到头留在屏上当占位，直到应用的第一帧盖上。两种卡面：
//! - 已活的应用（被主页键收起过）：卡面是它上一帧的缩略图（与开切换器同一条快照路）；
//! - 冷启动：底色取自应用图标底板的圆角卡 + 正中的应用图标——起步那一帧与桌面上的图标重合，
//!   看不出换过；图标先随卡略放大，放大走完前缩到 0 让位（界面库没有透明度）。
//!
//! spawn 不在点击那一拍发，等放大走到门槛再发（[`OPEN_ZOOM_SPAWN_COLD`] / [`OPEN_ZOOM_SPAWN_WARM`]）：
//! 冷启动等应用的第一帧多半落在放大走完之后，放大不被截断；已活应用的窗一露出来就是整幅，
//! 放大没走完就露会把它截断。叠层放大期间吞掉内容带的点击（导航键照旧可点）；任何一枚导航键
//! 一击、spawn 失败、应用窗进了表，或等第一帧过了帽，都整棵摘掉。起不来（建节点失败、拿不到
//! 视口）就返 `None`，调用方照旧直接入队 spawn——没有动画，行为同改前。
//!
//! 收起是放大的时间倒影（[`capture`] 加 [`start_close`]）：主页键、根页返回键之前先抓前台应用的最后一帧
//! 进同一个缩略图槽（窗一藏、一销就抓不到了），藏窗、离前台的那一拍把卡摆在应用窗位（进度 1——整帧
//! 重画的那一帧看不出换过画面），之后按 [`OpenZoom::reverse`] 收向桌面上的图标位，走完整棵摘掉。

use berry_appshell::recents::{
    zoom_icon_px, zoom_radius, zoom_rect, OpenZoom, OPEN_HOLD_CAP_NS, OPEN_ZOOM_SPAWN_COLD,
    OPEN_ZOOM_SPAWN_WARM,
};
use berry_appshell::rpc::close_h;
use berry_appshell::thumb::ShadowSpec;
use berry_gfx::cmd::Color;
use berry_guiproto as gp;
use berry_ui::desc::{ColProps, IconProps, ImageProps, Props, RectProps};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::stack;
use berry_ui::{NodeId, UiError, UiMain, ViewKind, ViewSpec};
use berry_sys::Handle;

use crate::frameloop::RecentsApp;
use crate::wallcache;

/// 取不到图标底板色时冷启动卡的底色（与切换器的纯暗底同一族）。
const COLD_BG: Color = Color { r: 24, g: 26, b: 34 };
/// 暖卡缩略图占的槽（切换器关着时才起放大，两处不同时用槽）。
const THUMB_SLOT: usize = 0;

type Rect4 = (i32, i32, u32, u32);

/// 暖卡目标与缩略图尺寸。
struct WarmCard {
    cw: u32,
    ch: u32,
    pad_x: u32,
    pad_top: u32,
    pad_bot: u32,
    /// 应用窗在屏上的真实矩形（非铺到边窗在 `[status_h, vp_h - nav_h)`，铺到边窗为整屏），
    /// 走到头与真实应用窗严丝合缝，不跳变。
    to: Rect4,
}

/// 放大动画的在途实例（存在 = 正在放大，或正留着占位等应用第一帧）。
pub struct Opening {
    pub app: RecentsApp,
    /// 叠层根（根下、最上；自己与卡面均命中透明——只有接住面参与命中且只盖到导航带之上）。
    root: NodeId,
    /// 卡本体：冷 = 圆角 Rect；暖 = 上一帧缩略图。
    card: NodeId,
    /// 冷启动卡正中的应用图标（整块底板位图；底色与卡相同，只见符号；缩至 0 时从树摘掉）。
    icon: Option<NodeId>,
    icon_id: u16,
    icon_px: u32,
    from: Rect4,
    /// 暖卡几何与目标窗矩形；冷启动为 None。
    warm: Option<WarmCard>,
    from_r: u32,
    /// 冷启动卡的底色（取自图标底板；暖卡不用）。
    cold_bg: Color,
    pub zoom: OpenZoom,
    pub spawned: bool,
    /// 发 spawn 的时刻（等应用第一帧的帽从它起算）。
    pub spawn_ns: Option<u64>,
    /// 真 = 这一段是收起（关应用），假 = 放大（开应用）。
    closing: bool,
}

/// 收起之前抓到的前台应用：应用 id 与它最后一帧的暖卡几何（[`capture`] 的产物）。
pub struct Captured {
    pub app: RecentsApp,
    warm: WarmCard,
}

/// 一步动画之后宿主要做的事。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomStep {
    /// 没事。
    Idle,
    /// 收起走完了（宿主 `finish` 摘树）。
    Finished,
    /// 该发 spawn 了（只报一次；宿主走 `queue_spawn_app`，回执记账照旧）。
    Spawn,
}

impl Opening {
    /// 等应用第一帧的截止时刻（发了 spawn 之后才有）。
    pub fn hold_deadline(&self) -> Option<u64> {
        self.spawn_ns.map(|t| t.saturating_add(OPEN_HOLD_CAP_NS))
    }

    /// 这一段是不是收起（关应用）——收起期间宿主不吞内容带的点击，见帧循环的 `on_pointer_frame`。
    pub fn is_closing(&self) -> bool {
        self.closing
    }
}

/// 应用图标底板的颜色：取位图里离左上角八分之一处的一点（在圆角之内、在符号之外）；
/// 透明或半透明像素退 `None`（由调用方退暗灰底色，不误取黑底或偏暗预乘值）。
fn tile_color(id: u16) -> Option<Color> {
    let src = berry_appshell::icons::icon_source();
    let (w, h) = src.dims(id)?;
    let px = src.pixels(id)?;
    let c = *px.get((h / 8) as usize * w as usize + (w / 8) as usize)?;
    if (c >> 24) < 250 {
        return None;
    }
    Some(Color { r: ((c >> 16) & 0xFF) as u8, g: ((c >> 8) & 0xFF) as u8, b: (c & 0xFF) as u8 })
}

/// 起放大。`from` = 被点图标的界，`icon_id` = 它的资源号。任何一步建不出来都整棵回滚并返 `None`
/// （调用方照旧直接入队 spawn，没有动画，不留孤儿节点）。
pub fn start(
    ui: &mut UiMain,
    wm_h: Handle,
    app: RecentsApp,
    icon_id: Option<u16>,
    from: Rect4,
    t_now: u64,
) -> Option<Opening> {
    let (vw, vh) = ui.viewport();
    if vw < 8 || vh < 16 || from.2 == 0 || from.3 == 0 {
        return None;
    }
    // 暖卡：应用活着、有窗、抓得到上一帧。
    let id = &app.id[..app.id_len as usize];
    let warm = capture_warm(wm_h, id, false);
    let name = core::str::from_utf8(id).unwrap_or("?");
    elog!(
        "launcher: open zoom app={} warm={} from={},{} {}x{}",
        name,
        warm.is_some() as u8,
        from.0,
        from.1,
        from.2,
        from.3
    );
    let ui_root = ui.root();
    let root = match stack(ui, ui_root) {
        Ok(r) => r,
        Err(_) => {
            if warm.is_some() {
                wallcache::thumb_clear_all();
            }
            return None;
        }
    };
    let build = |ui: &mut UiMain| -> Result<Opening, UiError> {
        ui.set_hit_transparent(root, true)?;
        // 接住面：从屏顶到导航带之上的一块空容器——不画东西，只吞点击；导航键在它下面照旧可点。
        let _catcher = ui.add(
            root,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps {
                    gap: 0,
                    w: Some(vw),
                    h: Some(vh.saturating_sub(crate::desktop::nav_bar_h(vw, vh))),
                    cross: CrossAlign::Center,
                }),
            },
        )?;
        let icon_px = from.2.min(from.3);
        // 圆角略大于图标位图自己的（底板位图压在上面，卡的角藏在不透明区里）。
        let from_r = icon_px / 4;
        let (card, icon, cold_bg) = match warm {
            Some(_) => {
                let card = ui.add(
                    root,
                    ViewSpec {
                        kind: ViewKind::Image,
                        key: 0,
                        props: Props::Image(ImageProps {
                            res: wallcache::THUMB_RES_BASE + THUMB_SLOT as u16,
                            w: Some(from.2),
                            h: Some(from.3),
                        }),
                    },
                )?;
                // 放大卡（及冷启动图标）必须命中透明：扩张盖过导航带后不遮死底部三枚导航键。
                ui.set_hit_transparent(card, true)?;
                (card, None, COLD_BG)
            }
            None => {
                let bg = icon_id.and_then(tile_color).unwrap_or(COLD_BG);
                let card = ui.add(
                    root,
                    ViewSpec {
                        kind: ViewKind::Rect,
                        key: 0,
                        props: Props::Rect(RectProps {
                            bg,
                            w: Some(from.2),
                            h: Some(from.3),
                            radius: from_r as u16,
                        }),
                    },
                )?;
                ui.set_hit_transparent(card, true)?;
                let icon = match icon_id {
                    Some(id) => {
                        let ic = ui.add(
                            root,
                            ViewSpec {
                                kind: ViewKind::Icon,
                                key: 0,
                                props: Props::Icon(IconProps {
                                    id,
                                    fg: Color { r: 255, g: 255, b: 255 },
                                    w: Some(icon_px),
                                    h: Some(icon_px),
                                }),
                            },
                        )?;
                        ui.set_hit_transparent(ic, true)?;
                        Some(ic)
                    }
                    None => None,
                };
                (card, icon, bg)
            }
        };
        let mut op = Opening {
            app,
            root,
            card,
            icon,
            icon_id: icon_id.unwrap_or(0),
            icon_px,
            from,
            warm,
            from_r,
            cold_bg,
            zoom: OpenZoom::new(t_now),
            spawned: false,
            spawn_ns: None,
            closing: false,
        };
        place(ui, &mut op)?;
        Ok(op)
    };
    match build(ui) {
        Ok(op) => {
            ui.wake(t_now);
            Some(op)
        }
        Err(_) => {
            let _ = ui.remove(root);
            wallcache::thumb_clear_all();
            None
        }
    }
}

/// 抓某个活应用的上一帧进缩略图槽 0：活表里找它、向 wmd 要快照、缩成带圆角与投影的三分之一小图。
/// `require_visible` = 窗必须是可见的（收起时抓的是前台那一个；放大时它已被收起、不可见）。
/// 不在活表、没有帧、缩不进槽都返 `None`。
fn capture_warm(wm_h: Handle, id: &[u8], require_visible: bool) -> Option<WarmCard> {
    let live = crate::switcher::query_live_apps();
    let e = live.iter().find(|e| e.id[..e.id_len] == *id)?;
    let Some((snap, Some(src_vmo))) = crate::switcher::query_snapshot(wm_h, e.sid) else { return None };
    let mut warm = None;
    if snap.has_frame && snap.w > 0 && snap.h > 0 && (!require_visible || snap.visible) {
        let big = gp::big_tier(snap.disp_w as u32, snap.disp_h as u32);
        let cw = ((snap.w as u32) / 3).max(16);
        let ch = ((snap.h as u32) / 3).max(16);
        let stride = (snap.disp_w as usize).saturating_mul(4);
        let crop = (snap.x as u32, snap.y as u32, snap.w as u32, snap.h as u32);
        let radius = if big { 22 } else { 12 };
        if wallcache::thumb_capture(THUMB_SLOT, src_vmo, stride, crop, cw, ch, radius) {
            let sh = ShadowSpec::CARD_DEFAULT;
            warm = Some(WarmCard {
                cw,
                ch,
                pad_x: sh.pad_x,
                pad_top: sh.pad_top,
                pad_bot: sh.pad_bottom,
                to: (snap.x as i32, snap.y as i32, snap.w as u32, snap.h as u32),
            });
        }
    }
    close_h(src_vmo);
    warm
}

/// 关闭动效之前抓前台应用的最后一帧（主页键、根页返回键：藏窗、发返回之前调）。活表按最近使用降序，
/// 第一个窗可见、抓得到帧的应用就是前台那一个。抓不到返 `None`，调用方照旧不起动画。
pub fn capture_fg(wm_h: Handle) -> Option<Captured> {
    for e in crate::switcher::query_live_apps() {
        let mut rid = [0u8; 24];
        let n = e.id_len.min(rid.len());
        rid[..n].copy_from_slice(&e.id[..n]);
        let app = RecentsApp { id: rid, id_len: n as u8 };
        let warm = capture_warm(wm_h, &app.id[..app.id_len as usize], true);
        if let Some(warm) = warm {
            let name = core::str::from_utf8(&app.id[..app.id_len as usize]).unwrap_or("?");
            elog!(
                "launcher: close zoom app={} from={},{} {}x{}",
                name,
                warm.to.0,
                warm.to.1,
                warm.to.2,
                warm.to.3
            );
            return Some(Captured { app, warm });
        }
    }
    None
}

/// 抓了帧却用不上（应用没退、又有应用进了前台、离前台晚过了帽）：放下缩略图槽。
pub fn drop_capture(cap: Captured) {
    drop(cap);
    wallcache::thumb_clear_all();
}

/// 起收起：卡面是应用最后一帧，先摆在应用窗位（进度 1），之后收向 `to`（桌面上的图标位）。叠层、接住面、
/// 命中透明与放大那一套相同（放大期间吞内容带点击，导航键照旧可点）。建不出来整棵回滚、返 `None`。
pub fn start_close(ui: &mut UiMain, cap: Captured, to: Rect4, t_now: u64) -> Option<Opening> {
    let (vw, vh) = ui.viewport();
    if vw < 8 || vh < 16 {
        wallcache::thumb_clear_all();
        return None;
    }
    let nav_h = crate::desktop::nav_bar_h(vw, vh);
    let ui_root = ui.root();
    let Ok(root) = stack(ui, ui_root) else {
        wallcache::thumb_clear_all();
        return None;
    };
    let build = |ui: &mut UiMain| -> Result<Opening, UiError> {
        ui.set_hit_transparent(root, true)?;
        // 接住面：从屏顶到导航带之上的一块空容器——不画东西，只吞点击；导航键在它下面照旧可点。
        let _catcher = ui.add(
            root,
            ViewSpec {
                kind: ViewKind::Col,
                key: 0,
                props: Props::Col(ColProps { gap: 0, w: Some(vw), h: Some(vh.saturating_sub(nav_h)), cross: CrossAlign::Center }),
            },
        )?;
        let card = ui.add(
            root,
            ViewSpec {
                kind: ViewKind::Image,
                key: 0,
                props: Props::Image(ImageProps { res: wallcache::THUMB_RES_BASE + THUMB_SLOT as u16, w: Some(1), h: Some(1) }),
            },
        )?;
        ui.set_hit_transparent(card, true)?;
        let mut op = Opening {
            app: cap.app,
            root,
            card,
            icon: None,
            icon_id: 0,
            icon_px: to.2.min(to.3),
            from: to,
            warm: Some(cap.warm),
            from_r: 0,
            cold_bg: COLD_BG,
            zoom: OpenZoom::reverse(t_now),
            spawned: false,
            spawn_ns: None,
            closing: true,
        };
        place(ui, &mut op)?;
        Ok(op)
    };
    match build(ui) {
        Ok(op) => {
            ui.wake(t_now);
            Some(op)
        }
        Err(_) => {
            let _ = ui.remove(root);
            wallcache::thumb_clear_all();
            None
        }
    }
}

/// 推进一拍：更新卡的几何；到门槛时报一次 [`ZoomStep::Spawn`]。
pub fn step(ui: &mut UiMain, op: &mut Opening, t_now: u64) -> ZoomStep {
    if op.zoom.tick(t_now) {
        let _ = place(ui, op);
        ui.wake(t_now);
    }
    if op.closing {
        // 收起没有 spawn 那一步：弹簧走到图标位就完。
        return if op.zoom.done() { ZoomStep::Finished } else { ZoomStep::Idle };
    }
    let gate = if op.warm.is_some() { OPEN_ZOOM_SPAWN_WARM } else { OPEN_ZOOM_SPAWN_COLD };
    if !op.spawned && op.zoom.progress() >= gate {
        op.spawned = true;
        return ZoomStep::Spawn;
    }
    ZoomStep::Idle
}

/// 记下发 spawn 的时刻（等应用第一帧的帽从这里起算）。
pub fn note_spawned(op: &mut Opening, t_now: u64) {
    op.spawn_ns = Some(t_now);
}

/// 整棵摘掉并唤醒整帧重画（前台态下这次唤醒只出带内帧——占位卡的像素留到应用第一帧盖上）。
pub fn finish(ui: &mut UiMain, op: Opening) {
    let _ = ui.remove(op.root);
    if op.warm.is_some() {
        wallcache::thumb_clear_all();
    }
    let _ = ui.drain_damage();
    ui.wake(berry_appshell::rpc::now());
}

/// 按当前进度摆卡（冷启动连正中的图标）。
fn place(ui: &mut UiMain, op: &mut Opening) -> Result<(), UiError> {
    let t = op.zoom.progress();
    let (vw, vh) = ui.viewport();
    match op.warm.as_ref() {
        Some(wm) => {
            // 暖卡直追应用窗在屏上的真实矩形（铺到边窗为整屏，非铺到边窗在安全区内），
            // 位图连投影留边一起按卡面缩放比放大、摆在外圈。
            let (x, y, w, h) = zoom_rect(op.from, wm.to, t);
            let s = w as f32 / (wm.cw as f32);
            let px = (wm.pad_x as f32 * s + 0.5) as i32;
            let pt = (wm.pad_top as f32 * s + 0.5) as i32;
            let pb = (wm.pad_bot as f32 * s + 0.5) as i32;
            ui.set_props(
                op.card,
                Props::Image(ImageProps {
                    res: wallcache::THUMB_RES_BASE + THUMB_SLOT as u16,
                    w: Some((w as i32 + px * 2).max(1) as u32),
                    h: Some((h as i32 + pt + pb).max(1) as u32),
                }),
            )?;
            ui.set_offset(op.card, x - px, y - pt)?;
        }
        None => {
            let (x, y, w, h) = zoom_rect(op.from, (0, 0, vw, vh), t);
            let radius = zoom_radius(op.from_r, t) as u16;
            ui.set_props(op.card, Props::Rect(RectProps { bg: op.cold_bg, w: Some(w), h: Some(h), radius }))?;
            ui.set_offset(op.card, x, y)?;
            if let Some(ic) = op.icon {
                let px = zoom_icon_px(op.icon_px, t);
                if px == 0 {
                    let _ = ui.remove(ic);
                    op.icon = None;
                } else {
                    ui.set_props(
                        ic,
                        Props::Icon(IconProps {
                            id: op.icon_id,
                            fg: Color { r: 255, g: 255, b: 255 },
                            w: Some(px),
                            h: Some(px),
                        }),
                    )?;
                    ui.set_offset(
                        ic,
                        x + ((w.saturating_sub(px)) / 2) as i32,
                        y + ((h.saturating_sub(px)) / 2) as i32,
                    )?;
                }
            }
        }
    }
    Ok(())
}
