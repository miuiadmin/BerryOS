### 方向 12.9j x86 键盘单一所有权 + launcher 专用输入通道（2026-12-30）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

基线 `ec769f177`（beta.20 `6243143a8` 之后一提交）。复现 12.9i 的 `input verified node=214 bytes=0`：签名 TREE_QUERY 全程焦点为真但零字节、teardown 后 bsh 自己读走 `berry` 并报 `bsh: run: berry: not found`。以下更新 12.9e/12.9i 与 `docs/x86可插拔桌面设计-v1.0.md` 输入节的时点结论：**新增的是键盘单一所有权与 launcher 专用输入通道，桌面级「键入 → 焦点文本」证据在 QEMU i8042 模型上定格 NOT_PROVEN。**

#### 固定窗与权限

**键盘单一所有权。** GUI 活跃期只有内核键盘后端读 PS/2：`gui-inputd` spawn 时 `efi_keyboard::start_irq()` 复用 bsh 已验证的 i8042 初始化序列（`0x64:AD,A7,20,60 → 0x60:75 → 0x64:AE → 0x60:F5,F0,02,F4`，逐字节与 teardown 时 `bsh_uart::start` 相同），PIC 放行 IRQ0+IRQ1（`PIC1_DATA=0xfc`）。IRQ1 仍是既有 EOI-only 桩，**不读数据口**；supervisor `Cohort::run` 每轮在 inputd stdin 收件箱可写时做且只做一次状态口读（`efi_keyboard::poll`，Set 1 译码），译出的字节只经 `KEYBOARD_OWNER` Links 对投递到 `gui-inputd` stdin——绝不喂 bsh。轮询不再依赖 `waiting`/全队列停泊分支（12.9i 去掉 `waiting &&` 门，本轮以空读 trace 实证每轮都读状态口）。teardown 后 supervisor `PIC1_DATA=0xff`，bsh `start_irq` 按现状重初始化接管。

**launcher 专用输入端。** svcmgr x86 为 launcher 建一对专用通道：launcher 持第一端作 `input_h()`，init 持服务端并在既有 `inputd input` 端之间中继（`input_relay.rs`：单 pending owner 状态机，Launcher/Fallback 互斥，孤儿 launcher 的迟到回执被吞而不交叉投递；host 5 测）。通道数 4→6（wait_many 同时等 WM/输入服务/launcher 输入对），GEN_ENDS 11→13；teardown 两端均关闭。

**租约屏蔽。** launcher 的 `count==5`（tree_server、client、frame_lease×2、launcher_input）成为第 5 个 grant，只经 `gift[7]`（processargs `hs[7]` → libc `input_h()`）暴露；两条 ServiceFb 帧租约名保留在 `task.gifts[5]/[6]` 供 close/revoke 记账，但 libc 可见槽 5/6 置 0——租约名不进 libc 的 fs/app 槽。不加 syscall/op/tag；ARM64 源零 diff；无生产哨兵；x86 内核 ELF 883,656 B（门 2,097,152）。

#### 可复核证据

```sh
export CARGO_TARGET_DIR=cargo-target
just image-product x86-desktop
python3 -B tools/smoke-x86-desktop.py --self-test
python3 -B tools/smoke-x86-desktop.py --image out/products/x86-desktop/berryos-x86-desktop.img \
  --ovmf-code /opt/homebrew/share/qemu/edk2-x86_64-code.fd \
  --ovmf-vars /opt/homebrew/share/qemu/edk2-i386-vars.fd --output out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --no-enter --output out/logs/no-key            # 同盘
python3 -B tools/smoke-x86-desktop.py --negative-debug --output out/logs/neg        # 同盘
X86_CRASH_ROLLBACK_DEBUG=1 just image-product x86-desktop  # → --crash-debug
X86_DESKTOP_HOTPLUG_DEBUG=1 just image-product x86-desktop # → --hotplug-debug / --hotplug-negative
rustc --edition 2021 --test user/bins/svcmgr/x86/src/input_relay.rs -o /tmp/relay && /tmp/relay
```

`berry.x86-desktop.v7`，OVMF/q35/TCG，生产盘 SHA-256 前缀 `1f823e8575c1698b`（EFI 9,216 B、KERNEL.ELF 883,656 B `c1ce9fe7fbbc…`、ROOTFS.CPI 4,141,056 B、GPT 118,489,088 B）。

| 腿 | serial sha256 前缀 | 结果 |
|---|---|---|
| normal（LAUNCH ok 后 QMP `berry`，逐键节拍） | `c11ff2e2f2001266` | `input verified … bytes=0`×4，`tier_wm`/`frame_present`/`client_frame`/`semtree`/`signature_refused`/`bounded_teardown` PASS；teardown 后 `echo 57d4d710567e` 回环、桌面期零 bsh 回显 |
| --no-enter | `b988314caacc9f86` | 同上，超时回滚 PASS，无哨兵 |
| --negative-debug | `362122e0b36a6030` | `debug_gate_negative=PASS`（`DEBUG gate on build=userdebug`，触发器惰性） |
| --crash-debug | `1fdc9ea7cb43284b` | `supervisor_rollback=PASS`、`input_bridge=PASS`（Enter 回执链）、租约撤销/后端保留/WM DETACH PASS |
| --hotplug-debug | `9efcb4cb0b93c5ff` | `hot_stop=PASS`、`hot_restart=PASS`、两代面板 |
| --hotplug-negative | `bbcb6d79192129eb` | `hot_gate_negative=PASS`，普通探针 |

通用门全绿：`check-sdk-current`/`check-version-sources`（含 self-test）、`test-x86-static-gate`（self-test + real）、`test-bsh-receipts`、x86 host 测试（bsh_channel/efi_gop/efi_console/efi_set1/efi_user_stack/probe_user/efi_user_tls）、`smoke-x86-desktop --self-test`、`test-smoke-berrydump-x86`、`test-x86-headless-receipt`、docs/writable-globals/abi/alloc 四门、`input_relay` 5/5。CI 对齐腿：`image-x86-shell` + `smoke-x86-mini --storage`（冷靴 SHA `c871c715de8f981d`）/`--large`（`85d9de5d990ffc8d`）PASS；`x86-headless` 产品盘 + `smoke-x86-headless-product` PASS（92 run_line、25 窗、image `ac9c049a3461…`，离线 `--verify` rc=0）。

#### 根因定格：QEMU i8042 在 live 窗最多暴露一个排队字节

`input_bridge=NOT_PROVEN(reason=QEMU i8042 exposes at most one queued byte during the live window; later bytes only flush on bsh start_irq; paced/burst/early injections all tried)`。

串口链路实证（早期注入腿）：`X86 kb poll st=0x1d code=0x30 out=62` → `keyboard bridge send byte=0x62` → `gui-inputd: ps2 poll recv=0 nb=1 byte=0x62` → `svcmgr: input relay reply bytes=36` → launcher `x86 input recv nb=36` + 同拍 `rearm polls=1` + relay 第二次 request。**内核 → inputd → relay → launcher 全链通，launcher 收到回执后立即 re-arm**（早先「re-arm 停摆」假设被证伪）。此后状态口持续 `0x1c`（无 OBF），`e/r/r/y` 直到 teardown 后 bsh `start_irq` 完整重初始化才一口气冲出。

四种注入形态全部对照：burst @LAUNCH ok（`b` live 到达，其余 teardown 后到 bsh）；逐键节拍 @LAUNCH ok（每键独立 QMP 会话、≤3 s/键，零 OBF，首键 `b` 留在控制器直到 bsh 接管，把 echo 打成 `becho`）；burst @`input poll armed`（首 `b` live 全链到达）；逐键节拍 @`input poll armed`（零 OBF，echo 回环正常）。

内核侧已排除项：(1) 轮询未被 idle/waiting 分支门住——空读 trace 显示 live 每轮 `st=0x1c`；(2) KCC/0xF4/扫描使能初始化与 bsh 逐字节一致，inputd spawn 后无任何二次禁用；(3) PIC IRQ1 放行后仍无 OBF；(4) 内核 IRQ 读路径（IDT 0x21 → 自建 ISR 读 0x60 → FIFO → supervisor take）让 live 期零 IRQ 触发且 teardown 后 bsh 键盘也失效（echo 回合失败）——已撤销；(5) 每字节 0xAE / AD+AE+F4 kick 均不能推进队列（后者连首字节也复位掉）。

#### 边界与后续

结构性成果保留且已被独立证据覆盖：专用端 + svcmgr relay（host 5/5、串口 request/reply 各一次 + launcher rearm）、租约名屏蔽（libc 槽零泄漏）、键盘单一所有权（poll 唯一读者；桌面期 `desktop_input_no_bsh=True`，teardown 后 bsh 键盘正常）。建议后续对照真机 i8042 或 QEMU 另一机型/设备模型的键盘输出节拍，并评估 `-device usb-kbd` 路径；在那之前 normal 腿 `status=NOT_PROVEN` 仅由 `input verified bytes=5`/焦点文本两项决定，其余门全部 PASS。
