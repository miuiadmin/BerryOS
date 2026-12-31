### 方向 12.9l x86 USB HID 键盘（2026-12-31）

> 后续边界：[12.9m](2026-12-31-x86-usb-hid-launcher.md) 单独取证 UserDebug / UHCI 下的焦点搜索文本；本条保留 12.9l 原始结果。

本片把 x86 的 USB boot-protocol 键盘接入现有内核键盘 backend，保持单一 reader：`efi_keyboard::poll()` 仍是唯一向 `bsh_uart` / `gui-inputd` 提供字节的入口，PS/2 Set-1 与 USB HID 只是两个来源。USB 路限定为 x86、PCI UHCI、单根口、boot keyboard descriptor、控制传输枚举和无 USB IRQ 的轮询 interrupt TD；没有 hubs、alternate setting、LED、报告描述符解析或新 syscall/ABI/wire。

#### 实现

- `arch/x86_64/src/usb_keyboard.rs` 通过 PCI config mechanism #1 扫描 class `0c0300`，开启 I/O + bus-master，复位 UHCI、root port 1，执行 `GET_DESCRIPTOR` / `SET_ADDRESS` / `GET_CONFIGURATION` / `SET_CONFIGURATION` / `SET_PROTOCOL(boot)` / `SET_IDLE`，再轮询一个 boot HID IN endpoint。
- 复用 `kernel/src/usb_console/hid.rs` 的 boot keyboard descriptor 选择与 Set-1/ASCII 解码；USB 报告产生的字节先进入有界本地 FIFO，再由 `efi_keyboard::poll()` 逐字节交付。USB-only 关闭路径也满足现有 `bsh_uart::stop()` 的回执要求。
- `tools/writable_globals.txt` 新登记 DMA arena、HID decoder 与输入 FIFO 的五个 arch 全局；没有新用户 ABI、syscall、tag 或产品清单项。

#### 观察到的门与证据

```text
rustc --edition 2021 --test kernel/host/hid_test.rs -o /tmp/berryos-usbkbd-hid-test
/tmp/berryos-usbkbd-hid-test                         PASS 4/4
python3 -B tools/writable_globals.py --check          PASS (167 entries)
python3 -B tools/check-berry-naming.py --self-test    PASS
python3 -B tools/check-berry-naming.py                PASS
python3 -B tools/docs-audit.py --self-test            PASS (19 mutations)
python3 -B tools/docs-audit.py --check                PASS (73/73)
python3 -B tools/test-x86-static-gate.py --self-test   PASS (35 mutations)
python3 -B tools/smoke-x86-desktop.py --self-test     PASS
```

Clean product build（本树、`CARGO_TARGET_DIR=cargo-target`、`CARGO_BUILD_JOBS=1`）观察到：

```text
just image-product x86-desktop                         PASS
image sha256=c9c3271d7c94b7b2377b956b9115c0b6f34316f6a377b8b0b678cef54582ed92
verify-product-image (image-product 内置源件/几何门)      PASS
KERNEL.ELF packed source                               PASS (build log)
```

最终产物位于 `out/products/x86-desktop/berryos-x86-desktop.img`。构建结束后按磁盘纪律删除了本树 `cargo-target`，只保留 `out/` 产物。

#### QEMU / OVMF 边界

QEMU 11.2.0 的设备审计观察到 `usb-kbd`、`piix3-usb-uhci`、`piix4-usb-uhci`、ICH9 UHCI/EHCI 与 `qemu-xhci`。定向 OVMF `pc` + `piix3-usb-uhci` + `usb-kbd` leg 在主机 load 降到 `7.91` 后运行；QMP `input-send-event` 的 `device=` 形式会触发 QEMU 11.2 的 fixed-text-console property abort，因此 USB 设备输入使用 HMP `human-monitor-command sendkey` 作为同一 QEMU 设备的注入面。串口观察到：

```text
X86 USB HID UHCI probe
X86 USB HID UHCI controller found
X86 USB HID UHCI ready
X86 USB HID UHCI report status=19000007 bytes=0 0 5 0 0 0 0 0
X86 USB HID UHCI decoded=1 first=62
X86 USB HID UHCI report status=19000007 bytes=0 0 8 0 0 0 0 0
X86 USB HID UHCI decoded=1 first=65
```

这证明 UHCI root-port 枚举、interrupt TD 完成、boot report 解码和首个 `b` 字节（`0x62`）均已在客机串口闭合；GUI launcher 的语义树 relay 仍未闭合，因此没有扩大为 launcher PASS：

```text
OVMF USB UHCI QEMU leg      PASS(controller+enumeration+interrupt report)
usb controller init receipt PASS(serial `X86 USB HID UHCI ready`)
first USB key read          PASS(serial `decoded=1 first=62`)
launcher bytes=5            NOT_PROVEN
focused SEMTREE berry       NOT_PROVEN
q35/XHCI                    NOT_RUN(reason=this slice implements UHCI only)
real hardware / hotplug     NOT_PROVEN
```

因此本片是机器检查、clean image 和 host HID 解析已观察，OVMF USB 运行期输入仍保留 `NOT_RUN` / `NOT_PROVEN`，不把静态接线扩大成运行期证明。
