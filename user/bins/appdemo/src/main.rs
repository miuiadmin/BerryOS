//! appdemo —— 控件画廊常驻演示（`APPDEMO`，gui8 冒烟看屏幕 / 文字样张探针的活件）。
//!
//! **使命**：berry-ui pattern.rs 模式件 + 引擎核心 ViewKind 的活体验收场——`src/gallery.rs`
//! 建树，Scroll 拖滚翻览，交互件全走引擎内建面（widget_react / press_map+PressedVis），
//! app 侧只接四件：页滚动 / Seg·TabBar 换档 / Sheet·Drawer 开合 / Refresh·SwipeItem·
//! DragReorder 手势器件。
//!
//! **自证行**：`app APPDEMO up` 与 `app APPDEMO fs ok 23` 两行 console/fs 自证面原序保留
//! （gui8 点击 spawn 断言载体 + fs 词消费侧自证），随后进入常驻帧循环永不退出。
//!
//! **运行时**：`berry_sdk::gui::session::UiSession` 开箱会话——铺到边建窗、系统矢量字库
//! （Sans/Mono/Serif + 自动回落）、符号包、安全区、圆角、字形暂存区、整帧/增量呈现与
//! 帧率投票全部收编；本文件只留页面装配与画廊交互。首帧后打 `appdemo: first frame` 与
//! 文字样张探针（`appdemo: text probe …`）——`tools/gui8-smoke.py` 的看屏幕判据。

use berry_sdk::app_entry;
use berry_sdk::gui::session::{
    exit, now, AppConfig, FramePass, InputPoll, Poll, UiSession, CHECK_PERIOD_NS, EXIT_FAIL,
    EXIT_WINDOW_GONE,
};
use berry_ui::desc::{Axis, ScrollProps};
use berry_ui::pattern;
use berry_ui::theme::{Theme, Tokens};
use berry_ui::{Msg, Props, UiMain};

mod gallery;

use gallery::{Gallery, EV_DRAWER_CLOSE, EV_DRAWER_OPEN, EV_SHEET_CLOSE, EV_SHEET_OPEN};

/// 默认 vsync 周期（60Hz）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（10s 周期兜底醒）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// glyph scratch 容量（画廊满页 ~50 文本域，视口内可见字形估 ~250——2× 富余）。
const SCRATCH_GLYPHS: usize = 512;

/// 整帧清屏底色 = 页面底 token 单源（light 档 BG_PAGE）。
const CLEAR_BG: berry_gfx::cmd::Color = berry_ui::theme::BG_PAGE;

/// Refresh 演示驻留时长（越阈触发后指示器全露驻留——期满 settle 回弹）。
const REFRESH_SPIN_NS: u64 = 1_500_000_000;

/// 诊断 + park 收口（窗口建好前的失败面：打印 + park 常驻）。
fn fail(what: &str) -> ! {
    eprintln!("appdemo: {what}");
    berry_sdk::park()
}

/// 建窗之后的失败面：先销窗再 park（不留盖住桌面的黑内容带）。
fn fail_gui(session: &mut UiSession, what: &str) -> ! {
    eprintln!("appdemo: {what}");
    session.gui().destroy();
    berry_sdk::park()
}

/// 滚动偏移累进（clamp 非负 + 不越尾）。
fn scroll_by(ui: &mut UiMain, g: &mut Gallery, dy: i32) {
    let max_off = g.content_h.saturating_sub(g.vp_h);
    let next = (g.offset as i64 + dy as i64).clamp(0, max_off as i64) as u32;
    if next == g.offset {
        return;
    }
    g.offset = next;
    let props = Props::Scroll(ScrollProps { content_height: g.content_h, offset_y: g.offset });
    if let Err(e) = ui.set_props(g.scroll, props) {
        eprintln!("appdemo: scroll set err={e:?}");
    }
}

fn app(_ctx: &berry_sdk::AppContext) -> std::process::ExitCode {
    println!("app APPDEMO up");

    // —— fs 词自证（原序保留）：libc open/read 经 fsclient → fs_h gift → fsmgr RPC 真往返；
    //    mtab = fsmgr RAM 树预建定值（盘相无关）。失败全 loud。
    let mtab = std::fs::read("/etc/mtab").expect("appdemo: mtab read");
    assert_eq!(mtab, b"/dev/root / fat rw 0 0\n", "mtab content drift");
    println!("app APPDEMO fs ok 23");

    let t = Tokens::pick(Theme::Light);
    let cfg = AppConfig::new("appdemo")
        .with_clear_color(CLEAR_BG.r, CLEAR_BG.g, CLEAR_BG.b)
        .with_light_bar_ink(pattern::ink_style_for(t.bg_page))
        .with_auto_style(false)
        .with_glyph_scratch(SCRATCH_GLYPHS)
        .with_vsync_ns(VSYNC_NS);
    let mut session = match UiSession::open(cfg) {
        Ok(s) => s,
        // wm 礼物缺席：GuiError::WmAbsent 文案 = "wm absent (no gui gift)"（旧诊断行原样保留）。
        Err(e) => fail(e.as_str()),
    };
    eprintln!(
        "appdemo: wm v={} {}x{} input={}",
        session.gui_ref().wm_version(),
        session.gui_ref().disp().0,
        session.gui_ref().disp().1,
        session.gui_ref().input_alive() as u8
    );
    {
        let g = session.gui_ref();
        let (ex, ey, ew, eh) = g.eff();
        eprintln!("appdemo: window wid={} eff={}x{}+{}+{}", g.wid(), ew, eh, ex, ey);
    }
    let ui = session.ui();
    ui.set_icon_source(&gallery::ICONS);

    // —— 建树（Err = 容量/文本域违例 → 销窗 park）。
    let built = gallery::build_all(ui);
    let mut g = match built {
        Ok(g) => g,
        Err(e) => fail_gui(&mut session, &format!("gallery build err={e:?}")),
    };

    run(session, &mut g)
}

app_entry!("bin/appdemo", app);

/// 帧循环 + 画廊交互（UiSession 收编窗/输入/呈现；app 只留 Msg 与事件消费）。
fn run(mut session: UiSession, g: &mut Gallery) -> ! {
    let mut scroll_drag: Option<i32> = None; // 页拖滚纵坐标
    let mut refresh_until: Option<u64> = None; // Refresh 演示驻留期限

    loop {
        let t_now = now();

        // —— 窗在场核对：安全区 / 样式 / 收起露出由 UiSession::poll_window 自动同步。
        let polled = match session.poll_window(t_now) {
            Ok(p) => p,
            Err(e) => fail_gui(&mut session, e.as_str()),
        };
        match polled {
            Poll::Alive | Poll::Shown | Poll::Style(_) | Poll::ScrollTop => {}
            // 画廊单页没有「应用内后退」：销自己的窗、以 0 退出。
            Poll::Back => {
                eprintln!("appdemo: back, closing");
                session.gui().destroy();
                exit(EXIT_WINDOW_GONE);
            }
            // 收起（主页键、被新应用顶下）：停帧驻留、等露出。
            Poll::Hidden => {
                if let Err(wst) = session.wait_hidden(now() + CHECK_PERIOD_NS) {
                    fail_gui(&mut session, &format!("wait hidden err={wst}"));
                }
                continue;
            }
            Poll::Gone => {
                eprintln!("appdemo: window gone (destroyed by system), exiting");
                exit(EXIT_WINDOW_GONE);
            }
            // 有效矩形在运行期变了（系统层窗增减）：视口与渲染原点建窗后冻结，照旧提交
            // 就是错位的帧——打诊断行、销窗、以失败码退出。
            Poll::Moved(geo) => {
                eprintln!("appdemo: window geometry moved to {geo:?} (viewport frozen), exiting");
                session.gui().destroy();
                exit(EXIT_FAIL);
            }
        }

        // —— 真实输入：指针自动入引擎，键盘帧本应用不收；收上一轮应答并挂下一轮。
        let input = session.pump_input(|_ui, _item| {});
        match input {
            InputPoll::Events => session.wake(now()),
            InputPoll::Again | InputPoll::Pending | InputPoll::NotArmed => {}
            InputPoll::Status(st) => eprintln!("appdemo: input poll st={st}"),
            InputPoll::BadLen(nb) => eprintln!("appdemo: input poll rep bad len={nb}"),
            InputPoll::Dead => eprintln!("appdemo: input face lost（静态页续活）"),
            InputPoll::CloseFailed => fail_gui(&mut session, "handle close"),
        }

        {
            let ui = session.ui();
        // —— 输入泵（referee + 重采样 + widget_react/press_react 同拍）
        //    + Msg 面：页拖滚（Y 轴未被器件认领的拖）；SwipeItem（X 轴
        //    自判行界）/Refresh（Y 轴自判帧界）/DragReorder（Y 轴自判
        //    容器界）三器件几何自判转发；Click = Seg/TabBar hit 换档。
        let msgs = ui.pump_input_at(t_now);
        for m in msgs.iter() {
            match *m {
                Msg::DragStart { axis, y, .. } => match axis {
                    Axis::X => {
                        if g.swipe.on_msg(ui, m) {
                            ui.wake(now());
                        }
                    }
                    Axis::Y => {
                        let mut claimed = g.refresh.on_msg(ui, m);
                        if !claimed {
                            claimed = g.dragr.on_msg(ui, m);
                        }
                        if !claimed && y >= pattern::TOPBAR_H {
                            scroll_drag = Some(y as i32); // 页拖滚占用
                            claimed = true;
                        }
                        if claimed {
                            ui.wake(now());
                        }
                    }
                },
                Msg::DragMove { y, .. } => {
                    let mut anim = g.swipe.on_msg(ui, m);
                    anim |= g.refresh.on_msg(ui, m);
                    anim |= g.dragr.on_msg(ui, m);
                    if let Some(ly) = scroll_drag {
                        let dy = ly - y as i32;
                        if dy != 0 {
                            scroll_by(ui, g, dy);
                            scroll_drag = Some(y as i32);
                            anim = true;
                        }
                    }
                    if anim {
                        ui.wake(now());
                    }
                }
                Msg::DragEnd { .. } => {
                    let mut anim = g.swipe.on_msg(ui, m);
                    anim |= g.dragr.on_msg(ui, m);
                    // Refresh 越阈回 true = 触发刷新（驻留节拍起拍）。
                    let fired = g.refresh.on_msg(ui, m);
                    if fired {
                        refresh_until = Some(now() + REFRESH_SPIN_NS);
                    }
                    anim |= fired;
                    scroll_drag = None;
                    if anim {
                        ui.wake(now());
                    }
                }
                Msg::Cancel { .. } => {
                    let mut anim = g.swipe.on_msg(ui, m);
                    anim |= g.refresh.on_msg(ui, m);
                    anim |= g.dragr.on_msg(ui, m);
                    scroll_drag = None;
                    if anim {
                        ui.wake(now());
                    }
                }
                Msg::Click { node } => {
                    // Seg/TabBar 换档（pattern Cell hit 面——bg/icon/label
                    // 任一锚命中即该席）。
                    if let Some(i) = g.seg_cell.hit(node) {
                        if g.seg_cell.set_active(ui, i) {
                            ui.wake(now());
                        }
                    }
                    if let Some(i) = g.tab_cell.hit(node) {
                        if g.tab_cell.set_active(ui, i) {
                            ui.wake(now());
                        }
                    }
                }
                Msg::Press { .. } | Msg::Release { .. } | Msg::DoubleClick { .. }
                | Msg::LongPress { .. } => {
                    // 按压视觉 = 引擎 press_map/PressedVis + widget_react
                    // 面——app 零接线（行级 ItemState 换底无画廊行，缺席）；
                    // 双击/长按（总攻批 2 引擎扩域 add-only）同无消费面
                    // ——Click 照产已覆盖既有行为。
                }
            }
        }

        // —— 吸附/推拉动画步进族（无在途 → false 零开销；在途 → 每帧
        //    推进 + 保活）。
        let mut anim = g.sheet.tick(ui, t_now);
        anim |= g.drawer.tick(ui, t_now);
        anim |= g.swipe.tick(ui, t_now);
        if anim {
            ui.wake(t_now);
        }

        // —— Refresh 驻留期满 settle（指示器回弹 + kind refreshing 归零）。
        if let Some(dl) = refresh_until {
            if t_now >= dl {
                refresh_until = None;
                g.refresh.settle(ui);
                ui.wake(t_now);
            }
        }

        // —— 组件事件消费（引擎 widget_react 已发——纯 app 面）：
        //    Sheet/Drawer 开合按钮 → set_open（起吸附动画）。
        let evs = ui.take_events();
        for ev in evs.iter() {
            match ev.event {
                EV_SHEET_OPEN => {
                    g.sheet.set_open(ui, true);
                    ui.wake(now());
                }
                EV_SHEET_CLOSE => {
                    g.sheet.set_open(ui, false);
                    ui.wake(now());
                }
                EV_DRAWER_OPEN => {
                    g.drawer.set_open(ui, true);
                    ui.wake(now());
                }
                EV_DRAWER_CLOSE => {
                    g.drawer.set_open(ui, false);
                    ui.wake(now());
                }
                _ => {} // EV_DEMO 族 = 按压/翻转视觉即演示面（含 SwipeItem
                        // on_action 与 DragReorder on_reorder——落位动画
                        // 在器件内，无 app 动作）
            }
        }

        }

        // —— 渲染 + 提交 + 回执 + RELEASE + 帧率投票（UiSession 一步闭环）。
        match session.render_and_present(t_now, FramePass::Auto) {
            Ok(p) => {
                if p.presented && session.presented_count() == 1 {
                    println!("appdemo: first frame");
                    // 文字样张探针：样张在屏上的位置与字形自检读数——界面冒烟照它在真屏上量。
                    let (ex, ey, _, _) = session.gui_ref().eff();
                    let ui = session.ui();
                    println!("{}", gallery::text_probe_line(ui, &g.samples, i32::from(ex), i32::from(ey)));
                }
            }
            Err(e) => fail_gui(&mut session, &format!("present {}", e.as_str())),
        }

        // —— 稳态等待（next_wakeup / Refresh 驻留期限 / IDLE 帽三源取早）。
        let mut deadline = session.next_deadline(IDLE_CAP_NS);
        if let Some(dl) = refresh_until {
            deadline = deadline.min(dl);
        }
        if let Err(e) = session.wait(deadline) {
            fail_gui(&mut session, &format!("wait {}", e.as_str()));
        }
    }
}
