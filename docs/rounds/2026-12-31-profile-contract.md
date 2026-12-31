### 方向 1 P2 产品形态合同（2026-12-31）

`svcmgr::product_ready` 现在把首帧 ACK 绑定到实际 `form`：Watch 只接受 `watch-shell` 的 ACK，desktop/phone/tablet 只接受各自 launcher 端 ACK；共享的 framebuffer、WM、input 路由位不会由另一形态的 ACK 代打，headless 也不会从 launcher ACK 推出 `appd`。P2 host 测试覆盖 desktop 全在场正例、每个可观测 required probe 的逐项缺失、Watch optional crown 降级，以及两种错形 ACK 的直接共享帧位负例。

装配器实查：`PROBE_KEYS` 允许不同来源别名在同一组内共享位（如 `berry-launcher`/`desktop-shell`/`phone-shell`/`tablet-shell`，`berry-power`/`power:arbiter`）；现有五个在册产品的 required/optional 掩码没有交叠。本片不把跨来源同位误判为坏合同，也不改共享 schema/assembler；Python smoke 继续对拍五个 P2 mask，并验证改 product name 会改变合同摘要、同位 shell 别名则由桌面/Watch 的精确回执形状拒绝。以上均为 host/静态冒烟证据，不宣称真机或客机 READY。

实测：`python3 -B tools/smoke-product-ready.py --self-test`；`cargo nextest run --manifest-path user/bins/svcmgr/Cargo.toml --lib --target aarch64-apple-darwin -E 'test(product_ready::)'`（9/9）。
