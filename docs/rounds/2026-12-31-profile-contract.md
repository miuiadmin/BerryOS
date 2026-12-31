### 方向 1 P2 产品形态合同（2026-12-31）

`svcmgr::product_ready` 把首帧 ACK 绑定到实际 `form`：Watch 只接受 `watch-shell` 的 ACK，desktop/phone/tablet 只接受 launcher 端 ACK；共享的 framebuffer、WM、input 路由位不可由另一端代打，headless 也不会从 launcher ACK 推出 `appd`。三种 launcher 的单字节 ACK 本身不区分壳名，须另核串口和装配。P2 host 测试覆盖 desktop 全在场正例、每个可观测 required probe 的逐项缺失、Watch optional crown 降级，以及两种错形 ACK 的直接共享帧位负例。

装配器实查：`PROBE_KEYS` 允许不同来源别名在同一组内共享位（如 `berry-launcher`/`desktop-shell`/`phone-shell`/`tablet-shell`，`berry-power`/`power:arbiter`）；现有五个在册产品的 required/optional 掩码没有交叠。本片不把跨来源同位误判为坏合同，也不改共享 schema/assembler；Python smoke 继续对拍五个 P2 mask，并验证改 product name 会改变合同摘要、同位 shell 别名则由桌面/Watch 的精确回执形状拒绝。以上均为 host/静态冒烟证据，不宣称真机或客机 READY。

实测：`python3 -B tools/smoke-product-ready.py --self-test`；`cargo nextest run --manifest-path user/bins/svcmgr/Cargo.toml --lib --target aarch64-apple-darwin -E 'test(product_ready::)'`（9/9），另加 `--features watch-semantic-consumer`（8/8）。

#### 同一提交五形态实靴

`1a2d4823f`，系统 `0.2.1-beta.22`。手机和平板分别执行 `python3 -B tools/smoke-form-ready-matrix.py --forms <形态> --output <新目录>`，再检查 JSON 的 `ready_state`、`target` 和 `shell_receipt`，不以脚本退出码代替。其他三形态先 `just build-product-ready`，再逐个执行 `python3 -B tools/smoke-product-ready.py --product <产品> --accel auto --output <新目录>`。每靴串行，产物验后回收。

| 产品 | QEMU | READY_DIAG（均为 OPTIONAL_DEGRADED） | 额外证据 | 串口 SHA-256 前缀 |
|---|---|---|---|---|
| qemu-virt-watch | HVF | crown | watch-shell 首帧，appd/launcher 均缺席 | `735ea64b46d0ff4e` |
| qemu-virt-phone | TCG | keyboard | phone-shell 5 项，首帧 ACK，net/gpu=ok | `d48b86d956dd5ca4` |
| qemu-virt-tablet | TCG | keyboard | tablet-shell 3 项，分屏放置，首帧 ACK，net/gpu=ok | `17c1ac95a5531550` |
| qemu-virt-rich | TCG | touch | 键鼠与首帧、gpu=ok，net=pending | `093c5b1d2e495161` |
| qemu-virt-headless | HVF | mgmt-net | net=ok；screen/appd/launcher 均缺席，gpu=none | `2126a6b67a2bb050` |

这些结果证明可选能力缺席时的诊断路径，不把 `DEGRADED` 改记成 `READY`。真实硬件、整机时限与电池预算另外验收。
