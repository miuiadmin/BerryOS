### 方向 12.9j-b QEMU i8042 机型/设备对照与输入腿补证（2026-12-31）

本片只做证据实验，不改内核、产品清单、ABI 或现有 smoke 逻辑。基线为 `7361f9ddbd4a8c782a7e96a415995d98aa98789c`，QEMU `11.2.0`；本机可用 `q35/pc-i440fx-* / pc-q35-*`，`qemu-system-x86_64 -device help` 没有 `ps2` 设备模型，只有 `usb-kbd` 等 USB 设备。

#### 构建与基线

在干净 `cargo-target` 上执行：

```sh
export CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=
just image-product x86-desktop
just verify-product-image x86-desktop
python3 -B tools/smoke-x86-desktop.py --self-test
python3 -B tools/smoke-x86-desktop.py \
  --image out/products/x86-desktop/berryos-x86-desktop.img \
  --ovmf-code /opt/homebrew/share/qemu/edk2-x86_64-code.fd \
  --ovmf-vars /opt/homebrew/share/qemu/edk2-i386-vars.fd \
  --output out/logs/x86-desktop-q35-normal
```

观察到镜像 `sha256=1c85ec4277f2ec55a485de8b25811e731ba819ed3c9e0fe80abf1ca7fe5e13cd`，`ROOTFS.CPI` `c8cb5fca5c8fa5915145caba58f44a83c98e06a10ef9ba6d9eebb3243090f900`，`verify-product-image` 与 smoke self-test PASS。q35 正常腿串口摘要 `6c463933ebb7d6e0f50ad0564a7ca58a9040f1373d86219d9eda8776e4106a91`：`tier_wm/frame_present/client_frame/bounded_teardown/semtree/signature_refused=PASS`，`input_poll=[]`、`input_verified=[]`、`focused_search_text=null`，故 `input_bridge=NOT_PROVEN`。

#### 机型/传输矩阵

所有腿均使用显式 OVMF：`/opt/homebrew/share/qemu/edk2-x86_64-code.fd` 与 `/opt/homebrew/share/qemu/edk2-i386-vars.fd`，`-accel tcg -m 256M -display none -device VGA,vgamem_mb=16`；同一时间只运行本片一个 QEMU。`q35-qmp` 使用既有逐键 QMP `input-send-event`；其余可运行行使用 QMP `human-monitor-command` 的 `sendkey <key>` 逐键注入。

| 机型/设备 | 传输 | serial SHA-256 | 关键观察 |
|---|---|---|---|
| `q35`（默认 PS/2） | QMP `input-send-event` | `9f26ffa355521ba7c2c5e26957f50b1c810945406cfeff0c2e507316fdd3cbcf` | `tier_wm/frame_present/client_frame/semtree/signature_refused=PASS`；`input_verified=[]`、`focused_search_text=null`、`input_bridge=NOT_PROVEN` |
| `q35`（默认 PS/2） | HMP `sendkey` | `23d098e2df156c2a642492492a7afb2d8c15d8f539f27d55978dd364519f76d7` | 同上；四次 `launcher: input verified node=214 bytes=0 focused=1`，后续字节在 teardown 后出现在 `bsh> becho …` |
| `pc` = `pc-i440fx-11.2`（默认 PS/2） | HMP `sendkey` | `76a89b3afd956c60c4eea677b1af555e3f3b7556a10257dfab0ae80a154b92b7` | `tier_wm/frame_present/client_frame/bounded_teardown/semtree/signature_refused=PASS`；`input_verified=[]`，`input_bridge=NOT_PROVEN` |
| `pc-i440fx-9.2`（默认 PS/2） | HMP `sendkey` | `2dda99abff146cf5aafe5f4aa6e343624af4880fe19a8954d64fce6e1547bd8c` | `tier_wm/frame_present/client_frame/semtree/signature_refused=PASS`；四次 `bytes=0`，`input_bridge=NOT_PROVEN` |
| `pc-q35-9.2`（默认 PS/2） | HMP `sendkey` | `a3ea2634e579b98efcdf6e796cbea4deb2d5ac496145b3a3b49631ca70862850` | `tier_wm/frame_present/client_frame/semtree/signature_refused=PASS`；四次 `bytes=0`，`input_bridge=NOT_PROVEN` |
| `q35 -device ps2` | 未启动 | 空串口 SHA `e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855` | QEMU 11.2.0 原样拒绝：`qemu-system-x86_64: -device ps2: 'ps2' is not a valid device model name` |

矩阵没有任何一行达到 `input verified bytes=5` 或 SEMTREE focused text=`berry`。机型切换和 HMP 注入均未改变 QEMU i8042 live 窗行为；因此没有配置可作为 smoke 的输入腿，产品配置保持不变，`input_bridge` 继续诚实记 `NOT_PROVEN`。q35 HMP 的实时串口还明确保留 `desktop_input_no_bsh=True`；迟到字符只在 teardown 后由 bsh 接管，未观察到桌面期 bsh 泄漏。

#### USB HID 结论与设计注记（未实现）

本片未运行 `-device usb-kbd`：x86 GUI 输入服务的实际入口是 `bsh_supervisor` 中 `efi_keyboard::start/start_irq` 的 i8042 所有权，`gui-inputd::ps2_serve/ps2_poll` 只从其 stdin 读取已译码字节；`kernel/src/usb_console.rs` 的 HID 实现依赖 `berry_hal_aarch64`，由 `usb_console::publish` 作为 AArch64 直接启动键盘通道，未接到 x86 supervisor 或 `gui-inputd`。在当前树上挂 `usb-kbd` 不能形成 GUI 输入路径，按验收规则记 `NOT_RUN(reason=x86 kernel/inputd has no USB HID GUI path)`，不把它当作输入证据。

后续若立 USB HID 键盘路径，估算为四块、仍可保持无 ABI 新增：

1. x86 xHCI 控制器枚举、USB boot-keyboard descriptor/report 接收（可复用 `kernel/src/usb_console/hid.rs` 的纯解析器，但需 x86 后端）；
2. supervisor 的 USB 键盘单一 owner、事件队列和 launcher/inputd 私有端转发，替换或并列 i8042 owner，确保 bsh 不读到桌面字节；
3. `gui-inputd` USB 事件适配为现有 `KeyPump`/KeyEvent 与既有 launcher relay，补 capability/关闭回收；
4. `usb-kbd` QEMU smoke、host HID/路由测试、热拔插与 teardown 证据，判据仍为 `bytes=5` + focused SEMTREE text=`berry`。

本片边界：QEMU/TCG 机型与注入传输仿真实验已完成；真机 i8042、VMware/VirtualBox、USB HID GUI 路径、桌面稳态和任何产品输入能力均为 `NOT_PROVEN`/`NOT_RUN`。
