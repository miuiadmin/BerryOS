# {app_id} —— BerryOS 官方 GUI SDK 应用

`berry app new --gui` 生成 API v1 GUI 脚手架：manifest、Cargo.toml、`src/main.rs`、README、`icons/icon.png` 和 `views/main.bui` 六件。工程只直接依赖 `berry-sdk`；不要把 `berry-appwin`、`berry-guiproto` 或 `berry-sys` 加到应用 Cargo.toml。

脚手架使用 API 台账中当前标为 **experimental** 的 GUI/session、metrics 与 UI 门面；它不把这些条目升级为 stable，也不声称 L0/L1 ABI 冻结或 crates.io 发布。无头 core 的 stable 项不改变 GUI runtime/lifecycle 的 experimental 档位。

## `[ui].views` 与 typed `Ui` tree

manifest 的 `[ui]` 只声明资源位置：`views = "views/main.bui"` 让 mkapp 把 `.bui` 原样装进同一个 `.bap`。`.bui` 是资源声明，不是运行时解释器，也不会替代 Rust 的 typed UI tree。

`src/main.rs` 通过 `berry_sdk::ui::UiMain`（`Box::leak(Box::new(...))`，固定 UI/手势表不占任务栈）构造 typed tree，并通过 `berry_sdk::gui::session::Gui` 驱动窗口、输入和送帧相位（`Submit → FrameDone → release`）。按 SDK API 扩展树与事件分支；窗口和输入失败都以显式失败退出。

## 离线构建、打包和检查

在 `<ROOT>/user/bins/{slug}` 中执行。若将工程移到别处，先调整 `Cargo.toml` 中的 `../../berry-sdk` 路径。第一次构建生成本工程的 `Cargo.lock`，核对并保留该文件；后续构建加 `--locked`。

```bash
set -eu
ROOT=$(cd ../../.. && pwd)
APP="$PWD"
OUT=$(mktemp -d "${{TMPDIR:-/tmp}}/berry-gui-app.XXXXXXXX")
CARGO_TARGET_DIR="$OUT/target" RUSTFLAGS="-C linker=$ROOT/tools/berry-ld -C linker-flavor=ld.lld -C link-arg=-zmax-page-size=4096" \
    cargo build --release --manifest-path "$ROOT/user/bins/{slug}/Cargo.toml" \
    --target aarch64-unknown-linux-musl
mkdir -p "$OUT/stage/bin" "$OUT/stage/views"
cp "$APP/manifest.toml" "$OUT/stage/"
cp "$APP/views/main.bui" "$OUT/stage/views/"
cp "$OUT/target/aarch64-unknown-linux-musl/release/{slug}" "$OUT/stage/bin/"
HOST=$(rustc --print host-tuple)
CARGO_TARGET_DIR="$OUT/target" cargo build --offline --locked --target "$HOST" --manifest-path "$ROOT/tools/mkapp/Cargo.toml"
"$OUT/target/$HOST/debug/mkapp" --sdk-surface "$OUT/{app_id}.bap" "$OUT/stage"
"$OUT/target/$HOST/debug/mkapp" --check "$OUT/{app_id}.bap"
```

`mkapp --check` 与打包都可离线运行，并保证包内只有一个 `{app_id}.bap` 载荷。完整性检查不等于签名或安装；GUI 窗口、输入和文件等能力由 `svcmgr` 另行授予，脚手架本身只声明 `[ui]`，不会隐式增权。

## 端到端证据

构建后运行 `python3 -B tools/smoke-app-scaffold.py --output out/logs/app-scaffold`。脚本会在临时目录重新执行 `berry app new --gui`，用 aarch64 musl 产出 ELF，使用 `mkapp --sdk-surface` 打包并复验 9.1 准入、9.4 导入扫描、9.5 inline 扫描和 manifest 交叉检查，然后在 EFI/pflash disposable GUI 卷真靴。客机以 `SEMTREE window id={app_id} title={app_id} control={app_id} control_count=1` 声明窗口和唯一控件；宿主从这条语义回执取得控件，不使用坐标兜底，真实输入后必须得到 `SCAFFOLD stable id={app_id} control={app_id}`。无头脚手架另起 disposable headless 卷，经 `bsh` 执行 `run {slug}` 并核对 `app {app_id} up`。证据回执为 `berry.app-scaffold.v1`；GUI runtime/lifecycle 仍按台账保持 experimental。
