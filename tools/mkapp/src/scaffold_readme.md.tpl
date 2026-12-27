# {app_id} —— BerryOS 应用

`berry app new` 与 `mkapp --new` 默认生成 API v1 的无头应用。`berry_sdk::app_entry!` 提供运行库入口、请求锁定系统调用跳板并校验 `argv[0]` 与 `bin/{slug}` 一致。处理函数返回 `ExitCode::SUCCESS`。默认仅声明 `console`，没有图形、文件和设备授权。无头 core 仅使用 API 台账中已标为 **stable** 的 `AppContext`/入口面；GUI runtime 与 lifecycle 不由此脚手架声明，也不声称 ABI 冻结或 crates.io 发布。

## 构建、打包和检查

在 `<ROOT>/user/bins/{slug}` 中执行。若将工程移到别处，先调整 `Cargo.toml` 中的 `../../berry-sdk` 路径。第一次构建生成本工程的 `Cargo.lock`，核对并保留该文件；后续构建加 `--locked`。

```bash
set -eu
ROOT=$(cd ../../.. && pwd)
APP="$PWD"
OUT=$(mktemp -d "${{TMPDIR:-/tmp}}/berry-app.XXXXXXXX")
CARGO_TARGET_DIR="$OUT/target" RUSTFLAGS="-C linker=$ROOT/tools/berry-ld -C linker-flavor=ld.lld -C link-arg=-zmax-page-size=4096" \
    cargo build --release --manifest-path "$ROOT/user/bins/{slug}/Cargo.toml" \
    --target aarch64-unknown-linux-musl
mkdir -p "$OUT/stage/bin"
cp "$APP/manifest.toml" "$OUT/stage/"
cp "$OUT/target/aarch64-unknown-linux-musl/release/{slug}" "$OUT/stage/bin/"
python3 "$ROOT/tools/mkapp.py" "$OUT/{app_id}.bap" "$OUT/stage"
python3 "$ROOT/tools/mkapp.py" --check "$OUT/{app_id}.bap"
printf 'package: %s\n' "$OUT/{app_id}.bap"
```

打包器生成 `SHA256SUMS`。完整性检查不等于签名准入，也不会自动安装应用。将包作为 `app/{app_id}.bap` 纳入系统构建清单后，才由 `svcmgr` 管理应用。图形应用另需启用 SDK 的 `ui` 特性、声明 `[ui]` 并接入窗口会话。见 `docs/应用开发指南.md`。

## 端到端证据

`python3 -B tools/smoke-app-scaffold.py --output out/logs/app-scaffold` 会在 disposable headless 卷重建 `berry app new <dir> --id {app_id}`，按本 README 的命令编译 aarch64 musl ELF，使用同一打包门并校验 manifest/ELF/SHA256SUMS。卷内由 `bsh` 执行 `run {slug}`，只接受唯一的 `app {app_id} up` 作为成功证据；不存在 GUI、坐标或手写协议旁路。证据回执为 `berry.app-scaffold.v1`。
