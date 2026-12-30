### 方向 12.9d x86 桌面 TierReceipt 与 WM 私有客户端协商（2026-12-27）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

基线 `d5ecc5569`：同一 OVMF/q35/TCG 环境复现四个 `gifts=1`，三项 `tier receipt unavailable; park`，以及 `LAUNCH wm absent (no wm client gift)`。本片仍运行原四个 musl 程序和 `berry-guiproto`，没有新增 syscall 号、替代服务或测试哨兵。运行 `CARGO_TARGET_DIR=cargo-target just image-product x86-desktop`、`just verify-product-image x86-desktop` 及 `python3 -B tools/smoke-x86-desktop.py` 的 `--self-test`、`--output out/logs/x86-desktop`、`--verify out/logs/x86-desktop`。当次回执样本见 `tools/fixtures/x86-desktop/receipt.json`，复核输入为实际 GPT 盘、串口及 PPM，不拿样本替代新靴。

五窗分别审计原 `TAG|0x65` 桩。子进程的 `self_proc_h()` 只可查自身 `0x83` op=10，不能作监督用进程柄。依据单在线 CPU、12.7 校验过的 GOP 与 60 Hz 软面板，经 `berry-tierface` 的 `classify` / `derive_policies` 计算 nominal 第 0 代 24 B 回执；内存图、硬件刷新率与加速器均未推断。`guifbd` 独占按原设备页派生的 4 KiB、NX、PCD/PWT 可写扫描窗，限 4 MiB，换出即撤；bsh 的独立只读别名保持原权限。`0x52/0x53` 传实消息；启动期双向端点各容一条 256 B 消息、至多一个随行柄，成功才移交，重复领取或跨窗使用失败。只允许 init 建子、停子和回收，等待按原协作调度重验，未实现通用 VMAR、抢占或常驻监督。

**实靴 `berry.x86-desktop.v3`：`tier_wm=PASS`、`supervisor_rollback=PASS`，整桌面 `status=NOT_PROVEN`。** 三条 `eco: tier policy applied` 同值 C0/M0/G1/E2、refresh/fps=60/60；`guifbd` 走软件 ramfb，`gui-wmd: up`。svcmgr 经控制端发 `WM_ATTACH_ROLE(WM_ROLE_SHELL)`，在新私有端验带身份的应答（sid=1）才交给 launcher。`LAUNCH v=1 wmax=15 1280x800 input=0`、三窗 id=1/2/3、`launcher: table subscribed` 和 `PANEL ok hz=60 ns=16666667` 均在回滚前。两路关闭，launcher 先回收、WM DETACH 确认后再回收 wmd/inputd/guifbd，四项监督终止码 -9。P1 仍 `UNREADY reason=MISSING_REQUIRED_DEV target=vblk`；撤权后 bsh 两次 VMO、一次 IPC 自测以及 PS/2 随机回显通过。

**首帧缺口**：`launcher: vmo create`。`berry-appshell` 需 1280×800×4 = 4,096,000 B；12.9a 单页 VMO 仅 4,096 B，桌面绑定尚未开放帧 VMO create/commit 与 frame VMAR，GOP 服务窗不等于客户端帧。未到 FRAME_CALLBACK，`LAUNCH ok`、flip、launcher 画面均 `NOT_PROVEN`。`gui-inputd` 读回执后发现无 virtio-mmio 授权，PS/2 仍仅控制台；无 GUI 输入桥。生产盘不注入 `GUI8.SMK`，未进入需输入和呈现的 SEMTREE 采样。非空 QMP 截屏是回滚后的 bsh。VMware、VirtualBox、真机 `NOT_RUN`（本次仅 QEMU OVMF）。

同目录重建：x86 内核 ELF 2,035,952 → 2,069,248 B，svcmgr 355,112 B，bsh 607,248 B，ROOTFS.CPI 3,207,168 → 4,087,808 B，GPT 118,489,088 B。桌面五件为静态 panic=abort 链接，剔除未消费的展开表；EFI 归档仍限 4 MiB，剩 106,496 B。ARM64 `just build-user` 的 svcmgr ELF/flat 和四个 GUI ELF 均与基线 SHA-256 相同；`check-svcmgr-budget.py --check --margin 2048` 实测 `.bss_end=209400`、余量 3,592 B、flat 212,992 B。
