### 方向 12.9n x86 指针输入桥（PS/2 AUX / USB boot mouse）（2026-12-31）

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
