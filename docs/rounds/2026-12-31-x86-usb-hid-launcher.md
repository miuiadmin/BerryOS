### 方向 12.9m x86 USB HID 到 launcher 焦点搜索框（2026-12-31）

#### 修复前：先区分回收竞速与键盘消费

基线 `49989aeb0`，本树 clean `x86-desktop` 盘 `dee2c875fa6a…`，OVMF / QEMU 11.2.0 TCG，`-machine pc -device piix3-usb-uhci -device usb-kbd`。宿主读到 `LAUNCH ok` 才用 HMP `sendkey`（按住 40 ms，键间约 125 ms）。时间为宿主观测值，非客机时钟。

- 原盘串口 `260d68be3df2…`：3.454 s 读到 `LAUNCH ok` 时已读完 seq 1/2/3，`input verified node=214 bytes=0 focused=1`。3.488 s `X86 USB HID UHCI decoded=1 first=62`，随后 seq 5 仍是 `eco: tte input=214 p0=unchanged bytes=0->0`。3.489 s `svcmgr: reap berryctl code=0`、`svcmgr: reap berry-launcher code=-9`；另四键尚未发。`svcmgr` 在查询客户端 EOF 时就结束 probe，12 s 是上限而非驻留时间。
- 只把 launcher 收首个查询推迟 2 s（客机钟，暂时从唤醒集中去掉查询句柄），在 `on_key_frame` 与 `keynav::seq_step` 无动作分支临时打点重建。串口 `5fa785cc74b9…`：`TRACE key=62 time=180000000 first=Some(150000000)`，`TRACE nav swallowed=62 page=1 focused=true bytes=Some(0)`；随后 `65/72/72/79` 同样抵达、同样被吞，四次 `input verified` 仍为零。故首帧时间戳门、inputd stdin、独占 relay 和重新请求已通；`desktop_key` 只解释 ESC 翻页，从未把字节交给焦点输入框。临时插桩全部撤销。

#### 产品行为与探针分离

1. x86 `desktop_key` 对应用列表页的真实焦点搜索框调用 `UiMain::key_input`。编辑发生后从同一槽读取内联文本，刷新搜索结果与按压/语义绑定；桌面页的 ESC 翻页仍走原解码器。此路径不看调试位。先单独建盘复测默认 q35（串口 `99fda2f03575…`），四次字节数 `0/0/1/1`，签名拒绝后 `1→1`；未取到五键。
2. 只有 USB active + 既有 UserDebug 门同时通过，且不在 crash/hotplug 夹具中，才经 launcher 原一次性环境消息带 `BERRY_X86_USB_PROBE=1`。从首帧回执起延后首次查询 2 s 客机时间，查询端暂不入唤醒集，截止点参与 `extra_deadline`。照常泵输入与绘制，原 12 s 监督帽不变。仅在 seq 5 向 VMO 成功写页后输出该页焦点节点的 52 B 记录；没有 GUI8 哨兵。USB 后端在 UserDebug 下只记录前十个报告的解码结果，普通上限仍为四个，计数饱和防止回绕重开。
3. 同盘对照暴露另一竞速：默认 q35（`6efb8d985c5e…`）`0/0/0/1`、pc 关调试 `0/1/1/2`，物理键刚好插在 seq 3 与 5 两次快照之间，`berryctl` 因 P0 长度不同返回 28。保留原判据，在 x86 签名搜索成功发布 seq 3 后，输入泵暂不读/排空原单槽回复，也不等其可读；seq 5 复查结束立即再泵。无第二读者、无额外队列，常态与 USB 共用。host 用真实输入框验证对前即时编辑、对中八轮不取走在途 `e`、对后首轮接收及 `rry` 顺序，另测发布失败不封住输入。

`efi_keyboard::poll` → `KEYBOARD_OWNER` → `gui-inputd` stdin → svcmgr 专属 relay → launcher 的所有权未变。无 syscall/op/tag、线格式、processargs 授能槽或产品清单变更。

#### 本树复验命令

```sh
export CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER= CARGO_BUILD_JOBS=1
export OVMF_CODE=/opt/homebrew/share/qemu/edk2-x86_64-code.fd
export OVMF_VARS=/opt/homebrew/share/qemu/edk2-i386-vars.fd
just image-product x86-desktop && just verify-product-image x86-desktop
python3 -B tools/smoke-x86-desktop.py --self-test
python3 -B tools/smoke-x86-desktop.py --usb-keyboard --output out/logs/x86-usb
python3 -B tools/smoke-x86-desktop.py --usb-keyboard --verify out/logs/x86-usb
python3 -B tools/smoke-x86-desktop.py --output out/logs/x86-default
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-default
```

#### 快照隔离后的同盘八靴

从空目标目录构建，`image-product` 和独立 `verify-product-image` 均 PASS。盘 SHA-256 `b9aebd049c1630d78fbeb3801abbbc48e6b8735cbf075fc87c2e04e953a27eb6`，EFI 9,216 B，`KERNEL.ELF` **887,752 / 2,097,152 B**（余 1,209,400 B），`ROOTFS.CPI` 4,145,152 / 4,194,304 B。下列 SHA-256 为串口摘要前缀；各腿串行，独立 vars 和证据目录。

| 拓扑 | 串口 | 观察 |
|---|---|---|
| `--usb-keyboard` ×2 | `e7750a31555b`、`7c03c8f71ae1` | 实靴与 `--verify` 均 `input_bridge=PASS`，`tier_wm`、`frame_present`、`client_frame`、`semtree`、`signature_refused` PASS。两次均为键值 `62 65 72 72 79` 逐键有释放，四次 `node=214 bytes=5 focused=1`，`desktop_input_no_bsh=true`。 |
| 默认 q35 / PS/2 ×2 | `73394d596fd9`、`5977621e3f14` | `0/0/0/0`，`0→0`，签名拒绝、随机 echo、`bounded_teardown` PASS；五键 `input_bridge=NOT_PROVEN`。 |
| pc + UHCI，无 UserDebug ×2 | `c4e25ad69951`、`3b318d42b0fb` | 同复现脚本，`decoded=1 first=62`，快照 `0/0/0/0`、`0→0`；未输出焦点记录，未跑满五键。与默认对照共四靴均 `reap berryctl code=0`，未再见 28。 |
| q35 `--negative-debug` / `--no-enter` | `0b9fb573474f`、`8462c9d727cd` | 各自复核，前者 `debug_gate_negative=PASS`；两者签名读回、`bounded_teardown` PASS，无焦点记录。 |

USB 腿 `LAUNCH ok` 后才发 HMP `sendkey`，不发 `input-send-event`。末次回执摘录：

```text
launcher: input verified node=214 bytes=5 focused=1
launcher: SEMTREE 9 d6000000d50000000000d800c8003000020903056265727279000000000000000000000000000000000000000000000000000000
eco: tte input=214 p0=unchanged bytes=5->5
berryctl: tree-query done rounds=5 probe=103 sig=refused
svcmgr: reap berryctl code=0
```

记录 9 是呈现后的 P0 搜索节点，`02 09 03 05` 分别为 Text、Focus|TextEdit、Visible|Focused、长度 5，随后 `62 65 72 72 79` 是 `berry`。脚本还核对节点号、边界、零填充、请求顺序和回收。`status=NOT_PROVEN`：这是有界开机探针，结束仍为 `UNREADY target=vblk`。USB 腿实际逆序回收并回到 bsh，但不向 bsh 打字，需 PS/2 随机回显的 `bounded_teardown` 在此腿仍 `NOT_PROVEN`。GUI8 全树、常驻桌面、真机输入和热插拔 `NOT_PROVEN`；xHCI、crash/hotplug 专用盘、其他 hypervisor 和 ARM64 客机本轮 `NOT_RUN`，不以本次 UHCI 或 host 结果替代。

#### 宿主与 CI 对照

- rustc host 共 55/55：HID 4、Set-1 6、bsh_channel 13、Links 7、GOP 10、console 2、user_stack 2、probe_user 3、input_relay 5、TLS 3。`berry-launcher --lib` 4/4，`berry-appshell --lib` 166/166、`berry-ui --lib` 145/145；launcher 与 appshell `cargo check --lib --target x86_64-unknown-linux-gnu` 通过。
- CI 同款 `image-x86-shell` + `smoke-x86-mini.py --storage`（原盘 `560bb4534607…`，含存储冷启与无串口窗口读写）、`BERRY_LARGE_CONSOLE=1` + `--large`（`7ca95e54faf4…`）PASS。`x86-headless` 清洁构建、三面对账、OVMF 及原盘绑定 `--verify` PASS（`deee944c0119…`，92 run_line / 25 spawn_windows）；取出与 just 配方相同的 ELF、EFI 和 map 供复核后即删编译树，直接调用 `smoke-x86-headless-product.py`。
- `test-bsh-input.py` 12/12，`test-bsh-exec.py` 4/4；实际 `bash tools/check-bsh-x86.sh --interactive`（COM1 `72ac534ee88f…` / PS/2 + GOP `92fbebd1d6ef…`，各 3 run_line、3 wait）、`--exec`（`c65ad6904a46…`）PASS。`test-product-image-dispatch.py` 13/13。按腿清理目标；一次余量降至 2.3 GiB 时在下一构建前停下，恢复 4.3 GiB 后继续。
- `smoke-x86-desktop.py --self-test` PASS（含 USB 正例、14 个串口变异、5 个互斥组合及来源/分流负例）；`docs-audit` 73/73 + 19 变异、桌面引用检查 + 2 变异、selftest_guard 294、gui_guard 9、testhost_wiring_guard 138 接线 + 2 豁免、命名 247 包 / 21 bin + 56 变异、可写全局 167、`just --dry-run test-host`、libc 869 行、workspace locks 默认及离线各 95、ABI 49、wire 7 协议 87 op 零碰撞、x86 static gate + 35 变异全通过。仓内无 shell 脚本改动，临时驱动脚本 `bash -n` 通过。未改 svcmgr。
