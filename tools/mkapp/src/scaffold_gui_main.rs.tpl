//! {app_id} —— BerryOS API v1 官方 GUI SDK 脚手架。
use std::process::ExitCode;

use berry_sdk::gui::session::{{FrameDone, Gui, InputPoll}};
use berry_sdk::{{InputItem, SafeInsets, ShellKind, WindowMetrics}};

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
    let mut ui = berry_sdk::ui::Ui::<8>::new(metrics.width_vp(), metrics.height_vp());
    let _root = ui.root();
    let safe = metrics.safe_insets;
    let _ = ui.set_insets(berry_sdk::ui::Insets {{
        top: u32::from(safe.top),
        right: u32::from(safe.right),
        bottom: u32::from(safe.bottom),
        left: u32::from(safe.left),
    }});
    let _ = ui.layout();

    loop {{
        let mut quit = false;
        match gui.poll_input(|item| match item {{
            InputItem::Key {{ code, .. }} if code == 0x1b => quit = true,
            InputItem::Pointer {{ .. }} | InputItem::Key {{ .. }} => {{}}
        }}) {{
            InputPoll::Dead | InputPoll::CloseFailed => {{
                eprintln!("{app_id}: input channel failed");
                return ExitCode::FAILURE;
            }}
            _ => {{}}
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
