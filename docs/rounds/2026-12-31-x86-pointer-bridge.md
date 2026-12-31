### 方向 12.9n x86 指针输入桥（PS/2 AUX）（2026-12-31）

本轮沿既有单一所有权链补齐 x86 PS/2 AUX 鼠标的最小桥：i8042 仍由
`efi_keyboard` 唯一读取，AUX 三字节原包复用 `KEYBOARD_OWNER` 的 stdin Links
端（1B 键盘字节 / 3B AUX 包按消息长度区分），`gui-inputd` 在同一
`INPUT_POLL` 服务中把包解码为既有 `EV_REL`、`EV_KEY`、`EV_SYN`，再经现有
`PointerPump`、`PointerEvent`、svcmgr relay、launcher/UI 路由。没有新增 syscall、
wire op、ABI、句柄、relay reader 或 UI 旁路；IRQ12 保持屏蔽，AUX 由轮询收割。

## 实现与自测

- `arch/x86_64/src/efi_aux.rs`：同步位、三字节 framing、失步恢复的纯函数测试。
- `arch/x86_64/src/efi_keyboard.rs`：AUX enable/disable、`PollEvent::Aux`，键盘
  `poll()` 兼容面保持不变；`tools/writable_globals.txt` 登记 `AUX_DECODER`。
- `arch/x86_64/src/bsh_supervisor.rs`：`KEYBOARD_OWNER` 单读者继续生效，1B/3B
  消息原样送 `gui-inputd`。
- `drivers/bins/gui-inputd/src/lib.rs`：PS/2 9-bit sign 位解码（Y 轴翻到屏幕向下），
  overflow/短帧 fail-closed；host 自测覆盖范围、按钮与完整 hover→DOWN→MOVE→UP。
- `drivers/bins/gui-inputd/src/main.rs`：x86 fallback poll 复用持久指针泵与现有
  `encode_input_events_rep`，不改 `berry-guiproto` wire。

已在本树观察到：

```text
cargo test --manifest-path drivers/bins/gui-inputd/Cargo.toml --lib \
  --target aarch64-apple-darwin --offline    77 passed
cargo check --manifest-path drivers/bins/gui-inputd/Cargo.toml \
  --target x86_64-unknown-linux-musl --offline    PASS
rustc --edition 2021 --test arch/x86_64/src/efi_aux.rs \
  -o cargo-target/efi_aux_test && cargo-target/efi_aux_test    3 passed
python3 -B tools/writable_globals.py --check    PASS (168 entries)
```

随后在同一 HEAD 以空 `cargo-target` 串行完成 clean product build：

```text
just image-product x86-desktop                 PASS
just verify-product-image x86-desktop          PASS
```

产物 `out/products/x86-desktop/berryos-x86-desktop.img` 为 118,489,088 B，盘内
三件与 manifest 对账通过；构建后已删除 `cargo-target`。OVMF/q35/TCG 的独立
`tools/smoke-x86-pointer.py` 运行也观察到真实客机回执：

```text
smoke-x86-pointer: pointer_bridge=PASS ui_action=NOT_PROVEN
gui-inputd: ps2 aux dx=-127 dy=-96 buttons=0
```

QMP `input-send-event` 的相对移动与左键批已送入 QEMU，`gui-inputd` 在串口打印
解码回执，证明 kernel→inputd 的 AUX 交付；本次 TCG boot probe 在 launcher 的
签名 TREE_QUERY 完成并回收后才把该包排出，因此 `ui_action=NOT_PROVEN`，不把
它扩大成 launcher 点击/SEMTREE 变化证明。

## 边界与待取证项

- `PASS` 仅覆盖上述 host 纯函数与 musl guest 类型检查；x86 freestanding clean
  kernel/product build、KERNEL.ELF 2,097,152B cap、OVMF/TCG AUX 回执与 QMP pointer
  注入在本轮记录为 `NOT_RUN`（需要 `just image-product x86-desktop` 生成本树
  `KERNEL.ELF` 后，单 QEMU、独立 vars/output 再跑）。
- UI 点击/拖拽导航、SEMTREE 选中变化、USB boot mouse、xHCI、真机及 HVF 均为
  `NOT_PROVEN`/`NOT_RUN`，不以 ARM64 pointer 或现有 USB keyboard 回执替代。
- 既有 q35/PS2 键盘、USB keyboard、无头产品与 relay/Links 单槽负例保持原验收
  形态；fallback 的 DEV_KEYBOARD Enter 合同未改写。

## 2026-12-31 集成修正：`smoke-x86-pointer.py` 证据约束（批 #21 独立复核）

上文 QEMU 观察为历史证据，不重写；本节只收紧判据并补离线复核。首版脚本把
`serial.count("gui-inputd: ps2 aux ")` 当作 PASS 依据，复核以变异矩阵证实它在
以下 11 种输入上全部判 `pointer_bridge=PASS`：未注入（`injected=False` 不进终判）、
`LAUNCH ok` 之前的旧行、`dx=abc`/`buttons=8`/尾随垃圾等畸形行、btn-only
`dx=dy=0`、方向相反、仅单轴、QMP 报错、QEMU 提前退出、无 `LAUNCH ok`。现版
（`berry.x86-pointer.v2`）把这些全部收敛为 `NOT_PROVEN`：

- **注入边界**：唯一 `LAUNCH ok` 后、实际 QMP 写入前记录 `injection_offset`。只认偏移后、回滚前、
  `injected=True` 且无错误的完整 aux 行；边界前的行单独计 `aux_before_boundary`，
  任一存在即 NOT_PROVEN。
- **严格行形**：按有符号 9 位位移（Y 反号）和三键掩码 0–7 全行匹配，
  本次左键计划只接受 0/1；畸形行计 `malformed_aux`，与好行并存也
  判 NOT_PROVEN（污染批不取子集）。
- **有效方向运动**：按注入计划（x、y 均为负）要求客机回执在两轴各有同号位移；
  btn-only、反向、单轴均 NOT_PROVEN（`directional_motion=false`）。
- **UI 仍保守**：`ui_action=PASS` 需边界后依次出现双轴位移、左键按放、`launcher: open cut|zoom app=..`
  因果回执；`launcher: click ready`（smoke 专属标记）与非 launcher 行不算；
  `pointer_bridge=PASS` 而 UI 缺席时保留 `ui_action=NOT_PROVEN` 且
  `not_proven=["ui_action"]`，宿主不伪造 UI 动作。
- **绑定与离线复核**：回执记录 `image_sha256`/`image_size`、原始 `serial_sha256`、
  事件计划、运行期 `error`（原文）；`--verify OUT [--image IMG]` 以同一 `judge()`
  重算并逐字段比对，串口/镜像摘要或字段集合漂移即 rc=1；显式 `--image` 缺席为
  FAIL 而非静默降级；NOT_RUN 先清掉输出目录内旧 `serial.log`/`receipt.json`，
  不留可供误核的陈旧回执。

```text
python3 -B tools/smoke-x86-pointer.py --self-test
smoke-x86-pointer: self-test PASS (boundary × direction × malformed × binding × verify)
```

自测覆盖：正例（含 CRLF 串口、`open cut`/`open zoom`）、上述全部负例、回执
往返与字段篡改（schema/runtime/events/verdict/digest/size/offset 等）均被
`--verify` 拒绝；另以不启动客机的桩二进制走真实 `_run` 循环，确认 QEMU 提前
退出得到 `rc=1`、`error=qemu exited rc=3`、`injected=False` 且该回执可离线复核。
合批 `daefdb89f` 实靴：OVMF/q35/TCG、默认盘 `c9de4e11d7cca721…`，串口 `854598c43a3314f9…`，
`injection_offset=2836`、`aux_before_boundary=0`，第 58 行 `dx=-127 dy=-96 buttons=0`；
第 71 行开始回滚，第 74 行的 `dx=-65` 未计入。`pointer_bridge=PASS`、`ui_action=NOT_PROVEN`，
`--verify OUT --image IMG` 同盘重算通过。未实现 USB 鼠标。
