### 方向 12.8 x86 桌面形产品与 OVMF/SEMTREE 证据（2026-12-27）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史产品形与 OVMF 证据，旧计划/缺口不再作为现状引用。

新增 `products/x86-desktop`（`form=desktop`、`layer_install=signed`）并接通 x86 GPT 产品镜像派发。x86 清单复用既有 child-window/PS/2 输入链，登记 `guifbd`、`gui-inputd`、`gui-wmd`、`berry-launcher` 四个 x86 musl GUI 子进程；帧源事实为 EFI GOP `FRAME_SOURCE`，不新增 ABI 号或 svcmgr 常驻代码。新增 `tools/smoke-x86-desktop.py`，提供 host `--self-test` 与 OVMF/q35/TCG + QMP screendump + 串口 SEMTREE 证据腿；缺少真实 launcher、窗口、SEMTREE 或非空帧时回执明确记 `NOT_PROVEN`。同步更新镜像验收矩阵、多形态产品规范、总纲方向 4/12 与 tools README，记录 PS/2 window-console 作为 x86 输入路径。runtime VMO/帧通知完整链与真机/VMware/VirtualBox 仍不在本片证据内。
