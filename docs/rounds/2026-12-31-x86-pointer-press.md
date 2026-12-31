### 方向 12.9o x86 常驻桌面真实鼠标左键按放（2026-12-31）

本片在 `tools/smoke-x86-pointer.py` 保留 `berry.x86-pointer.v2` 默认 q35 单批判据，新增明确的 `--persistent` 入口，绑定 4.17 `etc/x86-desktop-persistent` marker + UserDebug 双门盘和 OVMF/q35。常驻腿在 `svcmgr: desktop READY keyboard=launcher` 之后分别写三次 QMP：相对运动、左键按下、左键松开；每次以写入前的完整串口偏移为边界，要求实际 `gui-inputd: ps2 aux ...` 行和 launcher `on_pointer_frame phase=down/up` 回执按序出现。脚本不生成 app/list 或 UI 动作，`ui_action` 始终如实为 `NOT_PROVEN`。

## 实现与门控

- 默认 v2 的 `pointer_events()`、`judge()`、receipt 字段和有界 QMP 批保持不变；常驻腿使用独立 `berry.x86-pointer-persistent.v1` receipt、三阶段 `injection_offsets` 和严格 `--persistent --verify`。
- 常驻 QMP 使用 q35、TCG、OVMF pflash、只读 x86-desktop 镜像、COM1 duplex socket；停机只向 COM1 写完整 `desktop-stop\n`，不把控制串送入 launcher 输入。
- `arch/x86_64/src/bsh_supervisor.rs` 只在 `self.control.armed()`、launcher 身份、非 USB 后端且既有 UserDebug/crash/hotplug 门条件满足时授予 `BERRY_X86_POINTER_PROBE=1`。既有 `BERRY_X86_USB_PROBE` 分支和默认盘环境保持不变。
- `user/bins/berry-launcher/src/frameloop.rs` 仅在该 env 下的现有 `on_pointer_frame` 路径打印真实按/放帧；缺少该行时 pointer frame 判据保持 `NOT_PROVEN`。
- 停止回执复用 4.13：租约撤销、launcher reap、WM DETACH、wmd/inputd 退出、帧回收、guifbd 退出，最后 `residue=0 stale=17/17`。另核控制页已读与整页擦除、`X86 init grants revoked`、`X86 bsh pages ready` 及本次启动的随机回显。

## 轻量检查

```text
python3 -B tools/smoke-x86-pointer.py --self-test
smoke-x86-pointer: self-test PASS (v2 boundary × persistent split × frame × teardown × verify)
```

自测覆盖默认 v2 的边界、方向、畸形行、镜像/串口绑定与字段篡改；常驻腿覆盖偏移倒置、运动反向、畸形 AUX、缺失 up、坐标变化、帧早于包、擦除失败、挑战不符与事件计划篡改。首轮实靴在 READY 后撞上半行串口，尚未写 QMP 即报错。现于每次 QMP 握手完成后读取完整前缀、记录其原始字节数再发本次事件；不读旧行作本阶段证据。

#### OVMF/q35/TCG 两次独立实靴

`a5571aeb1` 的常驻盘 SHA-256 `3b67fdfcf2e7fd7080ad37b36ee3bb0606e954f14a677b9412519107fe3c15ae`，串口前缀 `828346097747f7a2` / `d50bf3e1fadc7b90`。两次均只收 `(-64,-32,0)`、`(0,0,1)`、`(0,0,0)` 三包；launcher 的 `down`、`up` 均在 `(336,268)`，按钮从 1 变 0。COM1 停止、GUI 17 名回收、控制页擦除、随机 bsh 回显及绑定原盘的 `--verify` 均通过。该数对是来宾指针坐标，不是宿主点击绝对坐标；不据此声称应用打开、窗口命中或画面改变。复跑用新目录，盘用毕清理：

```sh
export CARGO_TARGET_DIR="$PWD/cargo-target" CARGO_BUILD_JOBS=4 RUSTC_WRAPPER= PYTHONDONTWRITEBYTECODE=1
X86_DESKTOP_SESSION=persistent just image-product x86-desktop
just verify-product-image x86-desktop
python3 -B tools/smoke-x86-pointer.py --persistent \
  --image out/products/x86-desktop/berryos-x86-desktop.img \
  --ovmf-code /opt/homebrew/share/qemu/edk2-x86_64-code.fd \
  --ovmf-vars /opt/homebrew/share/qemu/edk2-i386-vars.fd \
  --output out/logs/x86-pointer-persistent
python3 -B tools/smoke-x86-pointer.py --persistent \
  --image out/products/x86-desktop/berryos-x86-desktop.img \
  --verify out/logs/x86-pointer-persistent
```

实靴回执应同时给出 `pointer_bridge=PASS`、`pointer_frame=PASS`、`stop_control=PASS`、`reverse_teardown=PASS`、`console_restored=PASS`；`ui_action=NOT_PROVEN` 不因 launcher 当前没有 `app_cli` 而升格。
