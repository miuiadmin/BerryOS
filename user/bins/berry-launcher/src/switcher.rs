//! switcher —— 启动器的 iOS 式卡片多任务切换器（2026-12-03 桌面三件步骤 10–13）。
//!
//! 职责：
//! - 打开时向 svcmgr 发 `OP_APP_LIVE_REQ` 拿此刻活着的 GUI 应用（最近使用降序），逐个向 wmd
//!   发 `OP_WM_SNAPSHOT(sid)` 拿最近一帧缓冲的只读 VMO 句柄，经 [`wallcache::thumb_capture`]
//!   流式缩成带抗锯齿圆角与投影的 1/3 预乘小图并立刻关句柄；
//! - 在 `ui.root()` 下挂一棵覆盖内容带 `[status_h, vp_h - nav_h)` 的叠层子树（保留顶栏与底部
//!   导航键可见可点）：底图是预模糊压暗壁纸（[`wallcache::WALLPAPER_BLUR`]），上层按
//!   [`berry_appshell::recents::SwitcherCtrl`] 算出的 z 序与几何画每张卡片（图标 + 本地化名称 +
//!   预乘缩略图；离焦点越远的卡面越暗、自己的标题越淡——2026-12-06）；
//! - 消费内容带内的指针事件（横拖跟手、橡皮筋、速度吸附、上滑甩出关应用、点卡弹簧放大回现场、
//!   中途触屏打断接管）并在每拍推弹簧重排卡片节点；关切换器时整棵摘除并清缩略图槽标记。

use berry_appproto as appp;
use berry_appshell::recents::{
    card_scale, compute_poses, dim_alpha, fit_card, header_alpha, header_metrics, stacked_clip_width,
    thumb_radius_px, zoom_full_rect, CardLayout, HeaderMetrics, SwitcherAction, SwitcherCtrl,
    SwitcherViewport, CARD_RADIUS_VP, RECENTS_MAX,
};
use berry_appshell::rpc::{close_h, rpc};
use berry_appshell::scene::{text_spec_px, TEXT_FG};
use berry_appshell::thumb::ShadowSpec;
use berry_gfx::cmd::Color;
use berry_gfx::font::FontSize;
use berry_guiproto as gp;
use berry_libc::io::app_cli_h;
use berry_locale::Lang;
use berry_sys::Handle;
use berry_ui::desc::{IconProps, ImageProps, Props, RectProps, RowProps, ScrollProps};
use berry_ui::layout::CrossAlign;
use berry_ui::pattern::stack;
use berry_ui::{NodeId, UiError, UiMain, ViewKind, ViewSpec};

use crate::icons::{self, AppEntry};
use crate::wallcache;

/// 单张卡片的运行期元数据。
#[derive(Clone, Copy)]
pub struct CardSlot {
    pub id: [u8; appp::ID_LEN],
    pub id_len: usize,
    pub sid: u16,
    pub wid: u16,
    /// 注册表里的下标（供点卡片时走 spawn 路唤醒已活应用）。
    pub app_idx: Option<usize>,
    /// 图标 id（卡片标题行与无帧占位卡用）。
    pub icon_id: Option<u16>,
    /// 对应 `wallcache::THUMB_RES_BASE + thumb_slot` 的槽位。
    pub thumb_slot: u8,
    pub has_frame: bool,
    pub card_w: u32,
    pub card_h: u32,
}

impl CardSlot {
    const EMPTY: Self = Self {
        id: [0; appp::ID_LEN],
        id_len: 0,
        sid: 0,
        wid: 0,
        app_idx: None,
        icon_id: None,
        thumb_slot: 0,
        has_frame: false,
        card_w: 1,
        card_h: 1,
    };

    pub fn id_bytes(&self) -> &[u8] {
        &self.id[..self.id_len]
    }
}

/// 缩略图是整屏的几分之一（360×640 的小图放大到卡位约两倍；每槽 2 MiB 装得下 1440 宽面板的缩略图带投影）。
const THUMB_SCALE_DIV: u32 = 3;

/// 卡片切换器活跃实例（存在 = 切换器开着）。
pub struct Switcher {
    /// 挂在 `ui.root()` 下的总容器（关切换器时 `ui.remove(root)` 整棵摘掉）。
    root: NodeId,
    /// 卡片层容器（每次拖动/弹簧推进重排只删重挂这一层，底图不动）。
    cards_host: NodeId,
    /// 带区底图容器（挂在桌面的带区底图槽里；关切换器时整棵摘掉）。
    bands: NodeId,
    pub ctrl: SwitcherCtrl,
    /// 是不是从应用进来的（前卡就是刚收起的那个应用）——退出时没滑过就回到它（`frameloop` 的
    /// `resume_switcher_card`）。
    pub from_app: bool,
    pub vp: SwitcherViewport,
    pub cards: [CardSlot; RECENTS_MAX],
    pub count: usize,
    /// 标题行度量（图标边长、缝、名称字号、内缩），随现行密度走。
    metrics: HeaderMetrics,
    /// 没装上矢量字库时名称退回的字号档。
    title_tier: FontSize,
    /// 烘进缩略图的卡角半径（缩略图像素）。
    thumb_radius: u32,
    /// 无帧占位卡在屏上的圆角半径。
    fallback_r: u16,
    /// 排布落定的那一帧打过串口没有（动起来就清掉，再落定再打）。
    settle_logged: bool,
    lang: Lang,
}

/// 打开卡片切换器：查活应用、抓缩略图、挂叠层子树并起进场弹簧。无活应用时直接返回 `Ok(None)`
///（不烘虚化底图、不挂树）；建树中途出错整棵回滚，不留孤儿叠层。
#[allow(clippy::too_many_arguments)]
pub fn open(
    ui: &mut UiMain,
    wm_h: Handle,
    reg: &[AppEntry],
    status_h: u32,
    nav_h: u32,
    big: bool,
    lang: Lang,
    layout: CardLayout,
    from_app: bool,
    t_now: u64,
    band_slot: NodeId,
) -> Result<Option<Switcher>, UiError> {
    let (vp_w, vp_h) = ui.viewport();
    // 标题行与卡角的度量照 iOS 实测换算、随现行密度走（含用户的显示比例），不再按屏幕档位取定值。
    let density = berry_appshell::display::spec_for(vp_w, vp_h).density;
    let metrics = header_metrics(density);
    let title_tier = if big { FontSize::S24x48 } else { FontSize::S16x32 };
    let content_bottom = vp_h.saturating_sub(nav_h).max(status_h + 1);
    let content_h = content_bottom.saturating_sub(status_h).max(1);
    // 标题行预留高 = 图标边长 + 图标底到卡顶的缝：标题行画在卡顶上方这一段里，不压卡、不进状态栏。
    let header_h = metrics.height;
    let slop = berry_ui::drag_slop_px_for(big);
    let vp = SwitcherViewport {
        vp_w,
        vp_h,
        content_top: status_h,
        content_bottom,
        header_h,
        slop,
    };
    // 卡角的屏上半径是 30vp；缩略图是整屏的 1/3，换算回缩略图坐标烘进去。
    let thumb_radius = thumb_radius_px(density, card_scale(&vp), THUMB_SCALE_DIV);
    let fallback_r = density.vp(CARD_RADIUS_VP) as u16;

    // 1. 查询此刻活着的应用（svcmgr 按最近使用降序答）。
    let mut cards = [CardSlot::EMPTY; RECENTS_MAX];
    let mut count = 0usize;
    wallcache::thumb_clear_all();
    let live = query_live_apps();
    let (mut stat_nosnap, mut stat_noframe) = (0usize, 0usize);
    for entry in &live {
        if count >= RECENTS_MAX {
            break;
        }
        // 已建窗但还没呈首帧的应用（`n_wins > 0 && !has_frame`）照常占一张占位卡；
        // `snap.is_none()`（`app_serve_live` 与 `query_snapshot` 之间的窄竞态）同样给占位卡兜底。
        let snap = query_snapshot(wm_h, entry.sid);
        if snap.is_none() {
            stat_nosnap += 1;
        }
        let mut slot = CardSlot::EMPTY;
        let il = entry.id_len.min(appp::ID_LEN);
        slot.id[..il].copy_from_slice(&entry.id[..il]);
        slot.id_len = il;
        slot.sid = entry.sid;
        slot.wid = snap.as_ref().map_or(0, |(s, _)| s.wid);
        slot.app_idx = reg.iter().position(|e| e.id_bytes() == slot.id_bytes());
        slot.icon_id = slot.app_idx.and_then(|i| icon_of(&reg[i]));
        slot.thumb_slot = count as u8;
        // 无快照时取整屏比例（与现役铺到边应用卡宽一致）。
        let (cw, ch) = snap.as_ref().map_or(
            ((vp_w / THUMB_SCALE_DIV).max(16), (vp_h / THUMB_SCALE_DIV).max(16)),
            |(s, _)| (((s.w as u32) / THUMB_SCALE_DIV).max(16), ((s.h as u32) / THUMB_SCALE_DIV).max(16)),
        );
        slot.card_w = cw;
        slot.card_h = ch;
        if let Some((snap, Some(vh))) = snap {
            let stride = (snap.disp_w as usize).saturating_mul(4);
            let crop = (snap.x as u32, snap.y as u32, snap.w as u32, snap.h as u32);
            slot.has_frame = wallcache::thumb_capture(count, vh, stride, crop, cw, ch, thumb_radius);
            close_h(vh);
        }
        if !slot.has_frame {
            stat_noframe += 1;
        }
        cards[count] = slot;
        count += 1;
    }

    elog!(
        "launcher: recents live={} cards={} nolive={} nosnap={} noframe={} ({} layout) open_us={}",
        live.len(),
        count,
        live.len().saturating_sub(count),
        stat_nosnap,
        stat_noframe,
        match layout { CardLayout::Floating => "floating", CardLayout::Stacked => "stacked" },
        berry_appshell::rpc::now().saturating_sub(t_now) / 1000
    );
    if count == 0 {
        return Ok(None);
    }
    let blur_ok = wallcache::ensure_blur_band(status_h, content_h);
    // 两条带（状态栏带、导航带）的底图烘没烘出来；没烘出来时两条带只铺纯暗底。
    let bands_blur = blur_ok && wallcache::blur_bands_ready();
    // 前卡的落位与标题行度量打进串口：上机验收对着 iOS 的比例表核，不必从截屏里量。
    let (probe, _) = compute_poses(layout, 1, 0.0, &vp);
    elog!(
        "launcher: recents blur={} bands_blur={} blur_us={} vp={}x{} content_top={} content_bottom={} header_h={} card={},{} {}x{} mid={} icon={} gap={} title_gap={} inset={}/1000 thumb_radius={} fallback_r={}",
        blur_ok as u8,
        bands_blur as u8,
        berry_appshell::rpc::now().saturating_sub(t_now) / 1000,
        vp_w,
        vp_h,
        status_h,
        content_bottom,
        header_h,
        probe[0].x,
        probe[0].y,
        probe[0].w,
        probe[0].h,
        probe[0].y + (probe[0].h / 2) as i32,
        metrics.icon_px,
        metrics.gap_above,
        metrics.title_gap,
        metrics.inset_permille,
        thumb_radius,
        fallback_r
    );
    if !blur_ok {
        elog!("launcher: recents blur background unavailable -- flat dark backdrop");
    }

    // 2. 挂切换器叠层根与带区底图：任何一步建树失败都成对回滚（不留孤儿暗底锁死桌面）。
    let ui_root = ui.root();
    let root = stack(ui, ui_root)?;
    let mut bands_opt: Option<NodeId> = None;
    let res: Result<Switcher, UiError> = (|| {
        ui.set_offset(root, 0, status_h as i32)?;
        // 根叠层自己不参与命中（命中透明）：挂在根下的 Stack 拿到的是整幅视口，按内容带偏移并不裁
        // 它的界——自己会命中就把底部导航键整条盖住（多任务键关不回桌面，主页键与返回键一起失灵；
        // 2026-12-03 上机实抓，同镜像单变量对照确认与铺到边无关）。带内的按下由里面的底色 Rect
        // 接住，照旧进不了它底下的桌面图标；关切换器时先摘登记再摘树（侧表不留死项）。
        ui.set_hit_transparent(root, true)?;
        // 预模糊压暗背景（烘失败时退纯暗底——仅 blur_ok 才挂 Image 叶，避免 debug_assert 缺资源）。
        let _bg = ui.add(
            root,
            ViewSpec {
                kind: ViewKind::Rect,
                key: 0,
                props: Props::Rect(RectProps {
                    bg: Color { r: 20, g: 22, b: 30 },
                    w: Some(vp_w),
                    h: Some(content_h),
                    radius: 0,
                }),
            },
        )?;
        if blur_ok {
            let _blur = ui.add(
                root,
                ViewSpec {
                    kind: ViewKind::Image,
                    key: 0,
                    props: Props::Image(ImageProps {
                        res: wallcache::WALLPAPER_BLUR,
                        w: Some(vp_w),
                        h: Some(content_h),
                    }),
                },
            )?;
        }
        let cards_host = stack(ui, root)?;
        ui.set_hit_transparent(cards_host, true)?;

        // 2b. 带区底图：状态栏带与导航带各铺「暗底 + 虚化壁纸」，挂在桌面的带区底图槽里（壁纸之上、
        //     内容列之下）——压的是两条带背后的壁纸，状态栏的字与三枚导航键在内容列里、画在它上面、
        //     照旧可点。此前叠层只铺内容带，上下两条带亮着（owner 2026-12-04：「没有覆盖状态栏跟
        //     底栏，架构上就不对」）。带内的空白处点下去，宿主按「点空白」关切换器（见帧循环的点击分发）。
        let bands = stack(ui, band_slot)?;
        bands_opt = Some(bands);
        ui.set_hit_transparent(bands, true)?;
        let nav_y = vp_h.saturating_sub(nav_h);
        fn put(ui: &mut UiMain, bands: NodeId, y: u32, h: u32, spec: ViewSpec) -> Result<(), UiError> {
            if h == 0 {
                return Ok(());
            }
            let n = ui.add(bands, spec)?;
            ui.set_offset(n, 0, y as i32)?;
            Ok(())
        }
        put(ui, bands, 0, status_h, ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { bg: Color { r: 20, g: 22, b: 30 }, w: Some(vp_w), h: Some(status_h), radius: 0 }) })?;
        if bands_blur {
            put(ui, bands, 0, status_h, ViewSpec { kind: ViewKind::Image, key: 0, props: Props::Image(ImageProps { res: wallcache::WALLPAPER_BLUR_TOP, w: Some(vp_w), h: Some(status_h) }) })?;
        }
        put(ui, bands, nav_y, nav_h, ViewSpec { kind: ViewKind::Rect, key: 0, props: Props::Rect(RectProps { bg: Color { r: 20, g: 22, b: 30 }, w: Some(vp_w), h: Some(nav_h), radius: 0 }) })?;
        if bands_blur {
            put(ui, bands, nav_y, nav_h, ViewSpec { kind: ViewKind::Image, key: 0, props: Props::Image(ImageProps { res: wallcache::WALLPAPER_BLUR_BOT, w: Some(vp_w), h: Some(nav_h) }) })?;
        }

        let mut ctrl = SwitcherCtrl::new(layout);
        ctrl.open(count, 0, from_app, t_now);
        let mut sw = Switcher {
            root,
            cards_host,
            bands,
            ctrl,
            vp,
            cards,
            count,
            metrics,
            title_tier,
            thumb_radius,
            fallback_r,
            settle_logged: false,
            lang,
            from_app,
        };
        rebuild_cards(ui, &mut sw, reg)?;
        ui.wake(t_now);
        Ok(sw)
    })();
    match res {
        Ok(sw) => Ok(Some(sw)),
        Err(e) => {
            let _ = ui.remove(root);
            if let Some(b) = bands_opt {
                let _ = ui.remove(b);
            }
            wallcache::thumb_clear_all();
            Err(e)
        }
    }
}

/// 关闭切换器：整棵摘除子树、清缩略图标记并唤醒桌面整帧重画。
pub fn close(ui: &mut UiMain, sw: Switcher, t_now: u64) {
    let _ = ui.set_hit_transparent(sw.cards_host, false);
    let _ = ui.set_hit_transparent(sw.root, false);
    let _ = ui.set_hit_transparent(sw.bands, false);
    let _ = ui.remove(sw.root);
    let _ = ui.remove(sw.bands);
    wallcache::thumb_clear_all();
    let _ = ui.drain_damage();
    ui.wake(t_now);
}

/// 切换悬浮 / 堆叠排布（设置改了之后若切换器正好开着，当场重排）。
pub fn set_layout(ui: &mut UiMain, sw: &mut Switcher, reg: &[AppEntry], layout: CardLayout, t_now: u64) {
    if sw.ctrl.layout != layout {
        sw.ctrl.layout = layout;
        let _ = rebuild_cards(ui, sw, reg);
        ui.wake(t_now);
    }
}

/// 喂一枚内容带内的指针事件（屏幕坐标），必要时重排并返回到点动作。
pub fn on_pointer(
    ui: &mut UiMain,
    sw: &mut Switcher,
    reg: &[AppEntry],
    ev: &gp::PointerEvent,
    t_now: u64,
) -> Option<SwitcherAction> {
    let (x, y) = (ev.x as i32, ev.y as i32);
    let mut act = None;
    match ev.phase {
        gp::PHASE_DOWN => sw.ctrl.on_down(&sw.vp, x, y, t_now),
        gp::PHASE_MOVE => {
            sw.ctrl.on_move(&sw.vp, x, y, t_now);
            let _ = rebuild_cards(ui, sw, reg);
            ui.wake(t_now);
        }
        gp::PHASE_UP => {
            act = sw.ctrl.on_up(&sw.vp, x, y, t_now);
            let _ = rebuild_cards(ui, sw, reg);
            ui.wake(t_now);
        }
        gp::PHASE_CANCEL => {
            sw.ctrl.on_cancel(t_now);
            let _ = rebuild_cards(ui, sw, reg);
            ui.wake(t_now);
        }
        _ => {}
    }
    act
}

/// 推进一拍弹簧；画面有变化则重排卡片并唤醒渲染。
pub fn on_tick(ui: &mut UiMain, sw: &mut Switcher, reg: &[AppEntry], t_now: u64) -> Option<SwitcherAction> {
    let (dirty, act) = sw.ctrl.tick(t_now);
    if dirty {
        let _ = rebuild_cards(ui, sw, reg);
        ui.wake(t_now);
    }
    act
}

/// 从卡片数组里摘掉已关掉的一张，并同步控制器与视图；若已经空了返回 `true`（宿主关切换器）。
pub fn remove_card(ui: &mut UiMain, sw: &mut Switcher, reg: &[AppEntry], idx: usize, t_now: u64) -> bool {
    if idx >= sw.count {
        return sw.count == 0;
    }
    for j in idx..sw.count - 1 {
        sw.cards[j] = sw.cards[j + 1];
    }
    sw.count -= 1;
    sw.cards[sw.count] = CardSlot::EMPTY;
    sw.ctrl.remove_card(idx);
    if sw.count == 0 {
        return true;
    }
    let _ = rebuild_cards(ui, sw, reg);
    ui.wake(t_now);
    false
}

/// 重建 `cards_host` 下的全部卡片节点（按控制器算出的从底到顶 z 序与当前弹簧几何）。
fn rebuild_cards(ui: &mut UiMain, sw: &mut Switcher, reg: &[AppEntry]) -> Result<(), UiError> {
    let _ = ui.set_hit_transparent(sw.cards_host, false);
    let _ = ui.remove(sw.cards_host);
    let host = stack(ui, sw.root)?;
    ui.set_hit_transparent(host, true)?;
    sw.cards_host = host;

    let top_y = sw.vp.content_top as i32;
    if sw.count == 0 {
        sw.ctrl.hit_rects = [None; RECENTS_MAX];
        return Ok(());
    }

    // 进出缩放的整屏起点跟着焦点卡的快照走：铺到边应用的快照与视口同形，起点是整幅视口——首帧与
    // 应用在现场铺满的那一屏对得上，收回时也回到那一屏（旧窗的快照只有内容带那么大，起点仍是内容带）。
    if let Some(i) = sw.ctrl.focus_index().filter(|&i| i < sw.count) {
        let card = &sw.cards[i];
        let (snap_w, snap_h) = if card.has_frame {
            (card.card_w, card.card_h)
        } else {
            (sw.vp.vp_w, sw.vp.vp_h)
        };
        sw.ctrl.zoom_full = Some(zoom_full_rect(&sw.vp, snap_w, snap_h));
    }

    let (poses, n) = sw.ctrl.poses(&sw.vp);
    // 每张卡实际画出来的矩形先算齐（既登记给控制器做命中，也供堆叠旧卡按紧邻前卡的真实左沿算裁剪宽）。
    let mut faces: [Option<(i32, i32, u32, u32)>; RECENTS_MAX] = [None; RECENTS_MAX];
    for p in &poses[..n] {
        if !p.visible || p.idx >= sw.count {
            continue;
        }
        let card = &sw.cards[p.idx];
        let (bw, bh) = if card.has_frame {
            fit_card(p.w, p.h, card.card_w, card.card_h)
        } else {
            fit_card(p.w, p.h, sw.vp.vp_w, sw.vp.vp_h)
        };
        let bx = p.x + (p.w.saturating_sub(bw) / 2) as i32;
        let by = p.y + (p.h.saturating_sub(bh) / 2) as i32;
        faces[p.idx] = Some((bx, by, bw.max(1), bh.max(1)));
    }
    sw.ctrl.hit_rects = faces;
    let metrics = sw.metrics;
    let icon_px = metrics.icon_px;
    let title_gap = metrics.title_gap;
    let shadow = ShadowSpec::CARD_DEFAULT;
    let thumb_radius = sw.thumb_radius;
    let fallback_r = sw.fallback_r;
    let (dismiss_idx, dismiss_y) = sw.ctrl.dismiss_state();

    // 这一段落定时每张卡建没建标题行（落定的串口行带上，上机验收分得清「没建」与「建了很淡」）。
    let mut hdr_built = [false; RECENTS_MAX];
    for p in &poses[..n] {
        if !p.visible || p.idx >= sw.count {
            continue;
        }
        let Some((bx, by, bw, bh)) = faces[p.idx] else { continue };
        let card = &sw.cards[p.idx];
        let d = p.idx as f32 - sw.ctrl.scroll;
        // 离焦点越远：卡面越暗（盖一层同圆角的黑）、自己的标题越淡——两条曲线在 `recents` 里。
        let (dim_a, hdr_a) = (dim_alpha(d), header_alpha(d));
        // 卡面在屏上的圆角半径：缩略图里烘进去的半径按放大倍数换算；占位卡是 fallback_r。
        let face_r: u32 = if card.has_frame {
            (thumb_radius * bw) / card.card_w.max(1)
        } else {
            u32::from(fallback_r)
        };

        // —— 卡片本体：预乘圆角投影缩略图（或无帧时的暗灰圆角卡面）——
        // 压暗遮罩挂在哪一层、卡面左上角在这一层里的偏移；卡面没被更新的卡盖住的宽（给标题行判用）。
        let (dim_at, face_w): ((NodeId, i32, i32), u32) = if card.has_frame {
            // 缩略图按自己的纵横比装进落位矩形（两轴取小的缩放比、居中）：旧窗的缩略图是内容带的
            // 纵横比、铺到边窗是整屏的，拉成落位矩形的形状会把圆画成椭圆。投影留边按同一个缩放比换算。
            let px = (shadow.pad_x * bw) / card.card_w.max(1);
            let pt = (shadow.pad_top * bh) / card.card_h.max(1);
            let pb = (shadow.pad_bottom * bh) / card.card_h.max(1);
            let (img_w, img_h) = (bw.saturating_add(px * 2), bh.saturating_add(pt).saturating_add(pb));
            let (img_x, img_y) = (bx - px as i32, by - pt as i32 - top_y);
            // 堆叠排布下仅在「紧邻前一张卡确实完整盖在右侧且双方都不在上滑/放大收口」时裁旧卡：
            // 窗宽按真实左沿差 + 左侧投影 + 前卡屏上圆角半径 + 2px 抗缝算，兼顾混排与圆角不留缺口。
            let front_moving = p.idx > 0 && dismiss_idx == Some(p.idx - 1) && dismiss_y != 0.0;
            // 裁窗的宽，连同前卡的左沿（卡面没被前卡盖住的那一段到它为止——标题行判「露不露得出」用）。
            let clip: Option<(u32, i32)> = if sw.ctrl.layout == CardLayout::Stacked
                && d >= 1.0
                && !sw.ctrl.is_focus_animating(p.idx)
                && dismiss_idx != Some(p.idx)
                && !front_moving
                && p.idx > 0
            {
                faces[p.idx - 1].and_then(|(fx, fy, fw, fh)| {
                    if fy <= by && fy + fh as i32 >= by + bh as i32 && fx > bx {
                        let fcard = &sw.cards[p.idx - 1];
                        let front_r = if fcard.has_frame {
                            (thumb_radius * fw) / fcard.card_w.max(1)
                        } else {
                            fallback_r as u32
                        };
                        Some((stacked_clip_width(bx, fx, px, front_r), fx))
                    } else {
                        None
                    }
                })
            } else {
                None
            };
            match clip {
                Some((cw, fx)) if cw < img_w => {
                    let win = ui.add(
                        host,
                        ViewSpec {
                            kind: ViewKind::Row,
                            key: 0,
                            props: Props::Row(RowProps { gap: 0, w: Some(cw), h: Some(img_h), cross: CrossAlign::Center }),
                        },
                    )?;
                    let sc = ui.add(
                        win,
                        ViewSpec {
                            kind: ViewKind::Scroll,
                            key: 0,
                            props: Props::Scroll(ScrollProps { content_height: img_h, offset_y: 0 }),
                        },
                    )?;
                    // Scroll 的宽取孩子的内在宽：里面再套一层定宽的行容器，裁剪窗才是 `cw` 宽（直接放
                    // 缩略图的话窗跟图一样宽，等于没裁）；缩略图在里层向右溢出，由 Scroll 裁掉。缩略图与
                    // 压暗遮罩放在更里层的一个叠层里（两张各带各的偏移、同一个原点），跟着一起被裁。
                    let inner = ui.add(
                        sc,
                        ViewSpec {
                            kind: ViewKind::Row,
                            key: 0,
                            props: Props::Row(RowProps { gap: 0, w: Some(cw), h: Some(img_h), cross: CrossAlign::Center }),
                        },
                    )?;
                    let face = stack(ui, inner)?;
                    ui.add(
                        face,
                        ViewSpec {
                            kind: ViewKind::Image,
                            key: 0,
                            props: Props::Image(ImageProps {
                                res: wallcache::THUMB_RES_BASE + card.thumb_slot as u16,
                                w: Some(img_w),
                                h: Some(img_h),
                            }),
                        },
                    )?;
                    ui.set_offset(win, img_x, img_y)?;
                    ((face, px as i32, pt as i32), fx.saturating_sub(bx).max(0) as u32)
                }
                _ => {
                    let img = ui.add(
                        host,
                        ViewSpec {
                            kind: ViewKind::Image,
                            key: 0,
                            props: Props::Image(ImageProps {
                                res: wallcache::THUMB_RES_BASE + card.thumb_slot as u16,
                                w: Some(img_w),
                                h: Some(img_h),
                            }),
                        },
                    )?;
                    ui.set_offset(img, img_x, img_y)?;
                    ((host, bx, by - top_y), bw)
                }
            }
        } else {
            let box_n = ui.add(
                host,
                ViewSpec {
                    kind: ViewKind::Rect,
                    key: 0,
                    props: Props::Rect(RectProps {
                        bg: Color { r: 46, g: 50, b: 62 },
                        w: Some(bw),
                        h: Some(bh),
                        radius: fallback_r,
                    }),
                },
            )?;
            ui.set_offset(box_n, bx, by - top_y)?;
            if let Some(ic) = card.icon_id {
                // 占位卡面正中放应用图标（两倍标题行图标）。
                let big = icon_px * 2;
                let icn = ui.add(
                    host,
                    ViewSpec {
                        kind: ViewKind::Icon,
                        key: 0,
                        props: Props::Icon(IconProps { id: ic, fg: Color { r: 255, g: 255, b: 255 }, w: Some(big), h: Some(big) }),
                    },
                )?;
                let ox = bx + (bw.saturating_sub(big) / 2) as i32;
                let oy = by - top_y + (bh.saturating_sub(big) / 2) as i32;
                ui.set_offset(icn, ox, oy)?;
            }
            ((host, bx, by - top_y), bw)
        };

        // —— 压暗：卡面上盖一层同圆角的黑，不透明度随离焦点的距离走（焦点卡不盖；裁旧卡的窗里
        // 遮罩跟缩略图在同一个叠层里，一起被裁）——
        if dim_a > 0 {
            let (parent, ox, oy) = dim_at;
            let ov = ui.add(
                parent,
                ViewSpec {
                    kind: ViewKind::Rect,
                    key: 0,
                    props: Props::Rect(RectProps {
                        bg: Color { r: 0, g: 0, b: 0 },
                        w: Some(bw),
                        h: Some(bh),
                        radius: face_r as u16,
                    }),
                },
            )?;
            ui.set_offset(ov, ox, oy)?;
            ui.set_opacity(ov, dim_a)?;
        }

        // —— 标题行：应用图标 + 本地化名称 ——
        // 1) 必须整行落在内容带内（p.header_y >= top_y），防点卡放大回现场时标题冲进状态栏压住时钟；
        // 2) 堆叠排布下露得出来的每张卡都出自己的标题（iOS：每张卡都有自己的标题行，邻卡的随离焦点渐淡），
        //    悬浮排布卡片压得密，仍只让贴近焦点的出标题（|d| <= 0.65）；
        // 3) 卡面在屏上露得比内缩还窄、或到右邻标题行起点之前不比一枚图标宽时，不建；
        // 4) 到右邻标题行起点为止裁掉（见下）。
        // 标题行的左上角；裁窗的宽——到更新的一张卡（右邻）的标题行起点为止：邻卡的名称是淡的，不该压到
        // 右邻实色的图标与名称上（长名称会；横拖中途两张卡的名称也不互相压叠）。
        let hx = bx + ((bw * metrics.inset_permille) / 1000) as i32;
        let hy = by - metrics.gap_above as i32 - icon_px as i32 - top_y;
        let hdr_clip_w = if p.idx > 0 {
            faces[p.idx - 1].map(|(fx, _, fw, _)| {
                (fx + ((fw * metrics.inset_permille) / 1000) as i32 - hx).max(0) as u32
            })
        } else {
            None
        };
        let show_hdr = p.header_y >= top_y
            && face_w > (bw * metrics.inset_permille) / 1000 + 8
            && hdr_clip_w.map_or(true, |cw| cw >= icon_px + 8)
            && if sw.ctrl.layout == CardLayout::Stacked {
                true
            } else {
                d.abs() <= 0.65
            };
        if show_hdr {
            hdr_built[p.idx] = true;
            // 有更新的一张卡压过来时标题行放进裁窗（与裁旧卡的窗同一个形：定宽的行容器里套 Scroll；
            // 标题行自己定宽成窗宽，名称向右溢出的部分由 Scroll 裁掉）；没有就直接挂在叠层里。
            let hdr = match hdr_clip_w {
                Some(cw) => {
                    let win = ui.add(
                        host,
                        ViewSpec {
                            kind: ViewKind::Row,
                            key: 0,
                            props: Props::Row(RowProps { gap: 0, w: Some(cw), h: Some(icon_px), cross: CrossAlign::Center }),
                        },
                    )?;
                    let sc = ui.add(
                        win,
                        ViewSpec {
                            kind: ViewKind::Scroll,
                            key: 0,
                            props: Props::Scroll(ScrollProps { content_height: icon_px, offset_y: 0 }),
                        },
                    )?;
                    let hdr = ui.add(
                        sc,
                        ViewSpec {
                            kind: ViewKind::Row,
                            key: 0,
                            props: Props::Row(RowProps { gap: title_gap, w: Some(cw), h: Some(icon_px), cross: CrossAlign::Center }),
                        },
                    )?;
                    ui.set_offset(win, hx, hy)?;
                    hdr
                }
                None => {
                    let hdr = ui.add(
                        host,
                        ViewSpec {
                            kind: ViewKind::Row,
                            key: 0,
                            // 必须定高：叠层的子拿父的整幅当可用域，Row 不定高会拉成整条内容带、内容竖向居中到卡片底下。
                            props: Props::Row(RowProps { gap: title_gap, w: None, h: Some(icon_px), cross: CrossAlign::Center }),
                        },
                    )?;
                    ui.set_offset(hdr, hx, hy)?;
                    hdr
                }
            };
            if let Some(ic) = card.icon_id {
                ui.add(
                    hdr,
                    ViewSpec {
                        kind: ViewKind::Icon,
                        key: 0,
                        props: Props::Icon(IconProps {
                            id: ic,
                            fg: Color { r: 255, g: 255, b: 255 },
                            w: Some(icon_px),
                            h: Some(icon_px),
                        }),
                    },
                )?;
            }
            let label = berry_locale::app_name(sw.lang, card.id_bytes()).unwrap_or_else(|| {
                card.app_idx.and_then(|i| reg.get(i)).map_or(card.id_bytes(), |e| e.label_bytes())
            });
            // 标题行靠卡片左缘对齐、内缩卡宽的 117/1000（iOS 不是居中于卡片）；图标底离卡顶 gap_above。
            ui.add(hdr, text_spec_px(label, TEXT_FG, sw.title_tier, metrics.title_em)?)?;
            // 标题行自己渐淡（图标与名称是它的子节点，一起淡）。
            if hdr_a < 255 {
                ui.set_opacity(hdr, hdr_a)?;
            }
        }
    }

    // 排布落定（`SwitcherCtrl::is_settled`：手指没按着、弹簧都停了、进出缩放停在卡位）时把每张露着的卡
    // 实际画出来的矩形打一行串口：上机验收拿它对几何，不从截屏里量卡沿（多卡时旧卡只露一截，截屏里量不准）。
    // 下一次动起来清掉，再落定再打。放大收回应用走完之后那一拍弹簧也停，但焦点卡是满屏的，不算落定——
    // 那一拍可以排在前台切换之前，落定行里会多出一段卡位全错的。
    let settled = sw.ctrl.is_settled();
    if settled && !sw.settle_logged {
        elog!(
            "launcher: recents settle layout={} scroll_pm={} count={}",
            if sw.ctrl.layout == CardLayout::Stacked { "stacked" } else { "floating" },
            (sw.ctrl.scroll * 1000.0 + 0.5) as i32,
            n
        );
        for p in &poses[..n] {
            if let (true, Some((bx, by, bw, bh))) = (p.visible, faces[p.idx]) {
                elog!(
                    "launcher: recents face idx={} d_pm={} x={} y={} w={} h={} header_y={} dim={} ha={} hdr={}",
                    p.idx,
                    ((p.idx as f32 - sw.ctrl.scroll) * 1000.0 + 0.5) as i32,
                    bx,
                    by,
                    bw,
                    bh,
                    by - metrics.height as i32,
                    dim_alpha(p.idx as f32 - sw.ctrl.scroll),
                    header_alpha(p.idx as f32 - sw.ctrl.scroll),
                    hdr_built[p.idx] as u8
                );
            }
        }
        sw.settle_logged = true;
    } else if !settled {
        sw.settle_logged = false;
    }
    Ok(())
}

/// 活应用条目（owned，脱离 recv 缓冲）。
pub(crate) struct LiveRow {
    pub(crate) id: [u8; appp::ID_LEN],
    pub(crate) id_len: usize,
    pub(crate) sid: u16,
}

pub(crate) fn query_live_apps() -> Vec<LiveRow> {
    let app_h = app_cli_h();
    if app_h == 0 {
        return Vec::new();
    }
    let mut req = [0u8; 4];
    let m = appp::encode_live_request(&mut req);
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let (n, nh) = rpc(app_h, &req[..m], &[], &mut rep, &mut rhs);
    for &h in &rhs[..nh] {
        close_h(h);
    }
    let mut parsed = [appp::LiveEntry { id: b"", sid: 0, visible: false }; appp::LIVE_MAX];
    let Some(cnt) = appp::parse_live_reply(&rep, n, &mut parsed) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(cnt);
    for e in &parsed[..cnt] {
        let mut id = [0u8; appp::ID_LEN];
        let il = e.id.len().min(appp::ID_LEN);
        id[..il].copy_from_slice(&e.id[..il]);
        out.push(LiveRow { id, id_len: il, sid: e.sid });
    }
    out
}

pub(crate) fn query_snapshot(wm_h: Handle, sid: u16) -> Option<(gp::WmSnapRep, Option<Handle>)> {
    let mut req = [0u8; gp::WM_SNAP_REQ_LEN];
    let m = gp::encode_wm_snap_req(&mut req, sid)?;
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let (n, nh) = rpc(wm_h, &req[..m], &[], &mut rep, &mut rhs);
    let snap = match gp::parse_wm_snap_rep(&rep[..n]) {
        Some(Ok(s)) => s,
        _ => {
            for &h in &rhs[..nh] {
                close_h(h);
            }
            return None;
        }
    };
    let mut vmo = None;
    for (i, &h) in rhs[..nh].iter().enumerate() {
        if i == 0 && snap.has_frame && h != 0 {
            vmo = Some(h);
        } else {
            close_h(h);
        }
    }
    Some((snap, vmo))
}

fn icon_of(e: &AppEntry) -> Option<u16> {
    (e.icon != icons::NO_ICON).then_some(e.icon)
}
