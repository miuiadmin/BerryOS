### 方向 2.6 virtio-gpu 后端诚实分级与 3D 特性请求（2026-12-27）

qemu-virt 实际传输入口是 `guifbd` 内置的 `Vgpu`。`berry-gfx` 用 `Raster2d` 限制执行计划，`gui-wmd` 和 `guifbd` 仅从同代 `TierReceipt` 投影，G1 上限 E2，保留更低的压力档。`guifbd` 在接管后才报告传输类型。`OP_WM_GFX_FEATURE`（0x72，2B、零随行）仅请求特性，3D 明回 1B `ST_UNSUPPORTED`（6），无隐式降级。旧回执、协议版本和状态码不变。

`python3 -B tools/smoke-gfx-honesty.py --output out/logs/gfx-honesty` 在 ARM64 EFI/pflash 临时桌面卷通过。`guifbd`、`gui-wmd` 和专用 `gfxdemo` 的 op=10 同为 gen=16、G1/E2；应用请求 3D→2D→3D 收到 6→0→6，随后 2D 呈现成功，120 Hz 投票加输入脉冲后读回 60 Hz / 16666667 ns。QEMU trace 记录 155 次 2D 传输、112 次刷新，未见 3D 或上下文命令；串口与轨迹 SHA-256 前缀分别为 `684e3404e655`、`fc6ac5a724ce`。

`smoke-tier-consume.py` 原装双靴与 `--diagnostics` 均通过：无屏 park，面板负载持续 63.417 秒，压力代 17–20 的 E2→E1→E0→E2 与投影相符。`svcmgr` 正式配方距固定分页栈余 2296 B。`berry-virtio` 的 `--test vgpud` 覆盖两条队列共用的特性白名单；独立 `vgpud` 旧清单不在 drivers 工作区，客机进程 `NOT_RUN`。真机 GPU 与硬件 3D 为 `NOT_PROVEN`。
