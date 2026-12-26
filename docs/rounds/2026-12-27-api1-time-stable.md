### 方向 7.4 API v1 第二批 stable：time 无头门面（2026-12-27）

`berry-sdk` 新增始终可用的 `time` 模块与根级 `Instant`、`elapsed_ns`、`uptime_ns`、`monotonic` 四项只读源码 API。host 目标以 `std::time::Instant` 为时基，musl/客机目标复用 `berry-libc::sys::clock_gettime` 的既有 `CLOCK_MONOTONIC_LINUX` 定义；没有新增 syscall、wire、句柄或能力授予。`tools/sdk_api.toml` 为四项登记 spec、host test、aarch64 musl `--no-default-features` 目标编译和 QEMU 回执四件证据，`tools/sdk_modules.toml` 登记 `berry_sdk::time`，GUI runtime 与 lifecycle 继续按 `[retention]` 保持 experimental，`--sync` 不改变档位。

QEMU 证据引用仓内可复核既有工件 `tools/fixtures/x86-headless-product/receipt.json`（`schema=berry.x86-headless-product.v16`，字段 `clock.uptime=["up 0s","up 1s"]`、`clock.sleep_wall_s=0.99`）；对应冒烟步骤在 `tools/smoke-x86-headless-product.py` 的 `uptime → sleep 1 → uptime` 时钟段。该回执证明既有 berry-libc clock 族的客机行为，SDK time 仅为纯门面包装，不把 x86 产品时钟回执扩大为 ABI 冻结或网络/持久化能力证明。

稳定性分布：变更前 `docs/api1-manifest.json` 为 215 项（111 stable / 104 experimental / 0 frozen / 0 deprecated），新增四项并全部通过四件证据门后变更为 219 项（115 stable / 104 experimental / 0 frozen / 0 deprecated）。
