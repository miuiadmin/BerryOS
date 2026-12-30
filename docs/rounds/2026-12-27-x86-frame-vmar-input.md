### 方向 12.9e x86 guifbd 双帧 VMAR 与 PS/2 输入桥（2026-12-27）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

基线 `4bba5c9eb`。复现 12.9d 的 `launcher: vmo create`、输入服务无设备停驻及回滚。以下更新 12.9d、虚拟机矩阵 x86 行、全栈总纲方向 4/12 与工具说明的时点结论：**新增的是显示服务的启动帧和回退交互，不是 launcher 桌面**。

#### 固定窗与权限

`FRAME_SOURCE=gop`。只给已核身份的 guifbd 在 processargs 槽 3 授帧 VMAR，复用 12.9a 已审计 `TAG|0x65` 下的 `IPC_VMO_CREATE`（整幅即时提交）和 `IPC_VMO_MAP`（当前根）。通用 `berry-sys`、公共 ABI、产品清单与 EFI 交接不变。长度取校验过的 GOP 字节跨距乘高、向上取整到页，单幅上限 4 MiB。每个对象只借已装载、整个窗口已清零且本代不再装载的其他进程栈守卫下方一段连续空洞，逐页要求原 PTE 为零，拒绝重叠，不借活映射。没有两段合适空洞就失败。只许固定地址、整幅 `READ|WRITE`、用户 NX 普通 RAM，禁止重复映射与转移；设备窗仍为 guifbd 独占的 NX、PCD/PWT 叶，bsh 只读别名不升级。换出即撤 PDPT 并刷 CR3；监督结束擦除借页和映射表，再回 bsh。

guifbd 用现有 `Splash::paint_frame0` 画第一幅。launcher 关闭输出后，svcmgr 经控制台通道送实际回退提示，guifbd 在另一幅保留背景并写入提示。两次均软件翻转、逐像素写 GOP 并读回 RGB，匹配后经同通道反向发送 `berry-guiproto::FrameDoneRep`。这是线性 GOP 上的复制呈现，不是硬件换页、垂直同步或 WM 客户端的 FRAME_CALLBACK。

仅 gui-inputd 的 stdin 可由内核接到 `efi_keyboard`；拒绝传入替代 stdin。等待期间在用户窗外用 PIT IRQ0 步进，沿用 Set 1 译码；gui-inputd 走现有 `INPUT_POLL`、`key_frame`、`DEV_KEYBOARD` 批应答，svcmgr 校验单个 Enter（按下、字节和时戳）。2 秒无键也按原事务回滚。之后按原路径重新配置 bsh 的 PS/2 IRQ 输入。未接指针、热插拔或 launcher 焦点路由。

#### 可复核证据

```sh
export CARGO_TARGET_DIR=cargo-target
just image-product x86-desktop
just verify-product-image x86-desktop
python3 -B tools/smoke-x86-desktop.py --self-test
python3 -B tools/smoke-x86-desktop.py --output out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --no-enter --output out/logs/no-key
python3 -B tools/smoke-x86-desktop.py --verify out/logs/no-key
```

`berry.x86-desktop.v4`，OVMF/q35/TCG 同一 GPT（SHA-256 前缀 `bde710726e4a3595`）。实靴样本 `tools/fixtures/x86-desktop/receipt.json` 不作验收输入。1280×800 BGRX、stride=5120 B、每幅 4,096,000 B（1000 页）；RW/NX 地址 `0x71400000` 和 `0x71800000`。`seq=1/2`、`slot=0/1`，可见 RGB 字指纹 `96b129b6` → `8a768fbe`，分别收到两条帧回执。回滚前独立 QMP `boot.ppm` 全幅指纹匹配第二幅，SHA-256 前缀 `02829f1f324a48fc`。QMP 发一次 Return 后收到 `svcmgr: INPUT_POLL DEV_KEYBOARD enter ns=180000000`。**`frame_present`、`input_bridge`、`tier_wm`、`supervisor_rollback` 均 PASS**；`--no-enter` 同帧但超时 `-110`，只有 `input_bridge=NOT_PROVEN`。两靴均见四子逆序回收、WM DETACH、bsh 两次 VMO 与一次 IPC 自测及随机 PS/2 回显。`frame.ppm` 是归还后的 shell。

**`status=NOT_PROVEN`**（12.9f 更新：launcher 改借两幅帧租约，`LAUNCH ok` 已证，见 `2026-12-27-x86-launcher-frame-semtree.md`）：仅 guifbd 有可写帧，launcher 仍报 `launcher: vmo create`，客户端帧、`LAUNCH ok`、SEMTREE 和完整桌面均 `NOT_PROVEN`。生产盘无测试哨兵。P1 `UNREADY reason=MISSING_REQUIRED_DEV target=vblk`。VMware、VirtualBox、真机 `NOT_RUN`。

同树基线 → 本片：x86 内核 ELF 2,069,248 → 2,089,728 B，2 MiB EFI 暂存余 7,424 B；PT_LOAD 跨度 2,084,912 B，4 MiB 窗余 2,109,392 B。ROOTFS.CPI 4,087,808 → 4,100,096 B，余 94,208 B；EFI 9,216 B、bsh 607,232 B、GPT 118,489,088 B。x86 svcmgr 357,256 B、guifbd 1,022,880 B、gui-inputd 354,264 B。ARM64 两次正式 `just build-user` 的 svcmgr ELF/flat 和四个 GUI ELF 六项 SHA-256 一致；`check-svcmgr-budget.py --check --margin 2048` 实测 `.bss_end=210264`、余 2,728 B、flat 212,992 B。产品特性 x86 cargo check、静态门 35 项变异、派发 13 测、GOP 8 测、通道 5+1 测、Set 1 六测、宿主 guifbd/gui-inputd/svcmgr 110/73/101 测和稳态、回滚、BUI 合同通过。
