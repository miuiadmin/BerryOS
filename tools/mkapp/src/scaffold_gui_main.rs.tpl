//! {app_id} —— BerryOS API v1 官方 GUI SDK 脚手架。
use std::process::ExitCode;

use berry_sdk::gui::session::{{FrameDone, Gui, InputPoll}};
use berry_sdk::{{InputItem, SafeInsets, ShellKind, WindowMetrics}};
use berry_sdk::ui::{{ButtonProps, ButtonStyle, Msg, Props, ROLE_BUTTON, TextBuf, ViewKind, ViewSpec}};

berry_sdk::app_entry!("bin/{slug}", run);

fn run(_ctx: &berry_sdk::AppContext) -> ExitCode {{
    let mut gui = match Gui::open_edge_to_edge(0) {{
        Ok(gui) => gui,
        Err(error) => {{
            eprintln!("{app_id}: GUI open failed: {{}}", error.as_str());
            return ExitCode::FAILURE;
        }}
    }};
    let (width_px, height_px) = gui.disp();
    let metrics = WindowMetrics::from_display(
        ShellKind::Mobile,
        u32::from(width_px),
        u32::from(height_px),
        SafeInsets::from(gui.insets()),
    );
    // Ui owns fixed-size gesture/a11y/paint tables; production GUI apps keep
    // this arena off the 64-page task stack and retain it for the process life.
    let ui: &'static mut berry_sdk::ui::UiMain = Box::leak(Box::new(
        berry_sdk::ui::UiMain::new(metrics.width_vp(), metrics.height_vp()),
    ));
    let root = ui.root();
    let safe = metrics.safe_insets;
    let _ = ui.set_insets(berry_sdk::ui::Insets {{
        top: u32::from(safe.top),
        right: u32::from(safe.right),
        bottom: u32::from(safe.bottom),
        left: u32::from(safe.left),
    }});
    let control = match ui.add(root, ViewSpec {{
        kind: ViewKind::Button,
        key: 1,
        props: Props::Button(ButtonProps {{
            label: TextBuf::new(b"{app_id} control").expect("scaffold label"),
            style: ButtonStyle::Filled,
            on_tap: 1,
        }}),
    }}) {{
        Ok(node) => node,
        Err(_) => {{
            eprintln!("{app_id}: UI control construction failed");
            return ExitCode::FAILURE;
        }}
    }};
    if ui.set_a11y(control, ROLE_BUTTON, b"{app_id} control").is_err() {{
        eprintln!("{app_id}: UI semantic registration failed");
        return ExitCode::FAILURE;
    }}
    let _ = ui.layout();
    let control_rect = match ui.bounds(control) {{
        Ok(rect) => rect,
        Err(_) => {{
            eprintln!("{app_id}: UI control bounds failed");
            return ExitCode::FAILURE;
        }}
    }};
    println!("SEMTREE window id={app_id} title={app_id} control={app_id} control_count=1 x={{}} y={{}} w={{}} h={{}}",
        control_rect.x, control_rect.y, control_rect.w, control_rect.h);

    loop {{
        let mut quit = false;
        let mut input_error = false;
        match gui.poll_input(|item| match item {{
            InputItem::Key {{ code, .. }} if code == 0x1b => quit = true,
            InputItem::Pointer {{ phase, pointer_id, x, y, ts_ns, buttons, pressure }} => {{
                if ui.push_pointer(berry_sdk::ui::PtrEvent::from_wire(
                    phase, pointer_id, x, y, ts_ns, buttons, pressure,
                )).is_err() {{
                    input_error = true;
                }}
            }}
            InputItem::Key {{ .. }} => {{}},
        }}) {{
            InputPoll::Dead | InputPoll::CloseFailed => {{
                eprintln!("{app_id}: input channel failed");
                return ExitCode::FAILURE;
            }}
            _ => {{}},
        }}
        if input_error {{
            eprintln!("{app_id}: input queue failed");
            return ExitCode::FAILURE;
        }}
        for message in ui.pump_input_at(0).iter() {{
            if matches!(message, Msg::Click {{ node }} if *node == control) {{
                println!("SCAFFOLD stable id={app_id} control={app_id}");
                quit = true;
            }}
        }}
        if quit {{
            gui.destroy();
            return ExitCode::SUCCESS;
        }}
        {{
            let (_desc, frame) = match gui.frame_texture() {{
                Ok(pair) => pair,
                Err(error) => {{
                    eprintln!("{app_id}: frame texture failed: {{}}", error.as_str());
                    return ExitCode::FAILURE;
                }}
            }};
            frame.fill(0);
        }}
        let token = match gui.submit(&[], 0, 60, 0) {{
            Ok(token) => token,
            Err(error) => {{
                eprintln!("{app_id}: submit failed: {{}}", error.as_str());
                return ExitCode::FAILURE;
            }}
        }};
        let _done: FrameDone = match gui.frame_callback(token) {{
            Ok(done) => done,
            Err(error) => {{
                eprintln!("{app_id}: frame callback failed: {{}}", error.as_str());
                return ExitCode::FAILURE;
            }}
        }};
        if let Err(error) = gui.release() {{
            eprintln!("{app_id}: release failed: {{}}", error.as_str());
            return ExitCode::FAILURE;
        }}
        if let Err(error) = gui.wait(0) {{
            eprintln!("{app_id}: event wait failed: {{}}", error.as_str());
            return ExitCode::FAILURE;
        }}
    }}
}}
