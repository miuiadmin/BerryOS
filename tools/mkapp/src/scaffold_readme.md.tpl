# {app_id} —— BerryOS 应用

`berry app new` 与 `mkapp --new` 默认生成 API v1 的无头应用。`berry_sdk::app_entry!` 提供运行库入口、请求锁定系统调用跳板并校验 `argv[0]` 与 `bin/{slug}` 一致。处理函数返回 `ExitCode::SUCCESS`。默认仅声明 `console`，没有图形、文件和设备授权。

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
