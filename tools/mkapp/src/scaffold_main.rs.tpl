//! {app_id} —— BerryOS API v1 无头应用（docs/应用开发指南.md）。
use std::process::ExitCode;

berry_sdk::app_entry!("bin/{slug}", run);

fn run(_ctx: &berry_sdk::AppContext) -> ExitCode {{
    println!("app {app_id} up");
    ExitCode::SUCCESS
}}
