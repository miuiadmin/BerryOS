### 方向 4.17 x86 常驻桌面会话（门控变体首片）（2026-12-31）

#### 合批结论（以此节和活标准 §5.3 为准）

- 初版仅隔离对拍 4.17 单片。合批增加 AUX、公共撤销逻辑、VMO 回填宽度修正及可读的多行配置钩子，**不再宣称合批默认镜像字节不变**。默认桌面仍为有界探针。`ipc` 写回 64 位 VMO 名后再收窄为 `Handle`，避免覆盖 32 位栈槽相邻字节。
- marker 逐字节匹配；内核仅借出只读 8 B 窗口，不得复制、转交或提前关闭。每轮消费 COM1 至多 16 B，错误行一直丢弃至行尾；读页故障退出常驻。显式停止清除中继并先处理尚活的导出进程，再调用 4.13 共用 `stop_generation`；17/17 专指四件 GUI 的原名。提前停导出器和控制页权限按代码审查，不冒充已做故障注入。
- `ecbb7b6fd` 的 `212fed3a538e9f3c…` 盘、OVMF/TCG 串行正负启动及原盘 `--verify`：正例串口 `7b40af1b9a138cd3…`，第 58 行 READY，117 行焦点 `berry`，121 行回收 berryctl，123/124 行锁存/接受，133 行 `residue=0 stale=17/17`，136 行撤权，bsh 随机回显。负例串口 `917383e095eed5c9…`，同盘不带 UserDebug，活跃期 COM1 写入无效，`persistent_gate_negative`、`desktop_stop_ignored`、`bounded_teardown` 均 PASS；不把负例的整体 `NOT_PROVEN` 报为稳态成功。
- 同提交默认盘 `dca90801b8e719ec…`：默认、`--no-enter`、`--negative-debug` 均正常有界拆除；默认五键仍 `NOT_PROVEN`，根因未定。`--usb-keyboard` 输入 PASS，`--hotplug-debug` 热停热启、`--hotplug-negative` 关门、`--crash-debug` 崩溃回滚各自判据 PASS，七腿均原盘复核。常驻正例复核器对默认盘退出非零。
- `daefdb89f` 重建无头产品盘 `8555a3536959fb43…`，结构校验与产品冒烟 PASS；mini `--storage` 和 `--large` 均 PASS（窗口 token `a77792db2c` / `fe9f33fb55`）。bsh 输入及执行离线 12+4 项、`check-bsh-x86.sh --interactive` 与 `--exec` 实靴 PASS。AUX 的实际注入偏移与拆除截断见 [12.9n](2026-12-31-x86-pointer-bridge.md)。

#### 初版设计与证据（以下为合批前记录）

- 常驻桌面会话是产品行为，按产品设计（状态机、键盘/控制台所有权、显式停止语义、电源/空闲钩子、4.18 边界），不做 debug-only 产品路径；本片以**显式镜像变体**落最小真实步。生产授权与控制面归 4.18。
- 停止触发按 lead 裁决：复用 4.13 的门控控制路径与 hot_stop 账本，不在 relay 里识别键序列（`desktop-stop\n` 与 launcher 搜索框冲突，ESC 和弦与导航冲突）；键盘 live 期归 launcher；svcmgr 在 hold 中等待控制 → 执行 4.13 reverse-stop + residue 回执 → 退出到 bsh → `bsh> echo <token>` 证控制台收回。lead 批准 COM1 独立控制通道（不串进 launcher 键盘语义；控制页只向 init 授只读能力，受 persistent + UserDebug 双门），并要求关门负例：同一张变体盘不带 UserDebug 门启动必须走默认有界探针、无 READY、`desktop-stop` 无控制效力、无控制页授出，host 自测明确拒绝门外控制页句柄/伪造 env（见证据与 self-test）。
- QMP 没有 fw_cfg 运行期写入口（`-fw_cfg string=/file=` 只在启动期读入），宿主无法在运行期改 fw_cfg 选择子。本片取最接近裁决意图且可行的显式停止通道：COM1 socket chardev 承载 `desktop-stop\n`，内核在持久门内锁存后经一页借给 init 的控制页唤醒 svcmgr；COM1 不进键盘所有者对，与搜索框、ESC 翻页无交集。同一 UserDebug fw_cfg 双门 + 盘上 marker 三者缺一即走原有界探针。
- 默认 headless 与默认 bounded-probe x86-desktop 不编入持久控制面（只在 `X86_DESKTOP_SESSION=persistent` 的 cargo feature 下编译）；无新 syscall/wire op/tag/句柄种类；无生产 sentinel；复用 4.13 stop/ledger。

#### 设计（现行口径见 [x86桌面运行链与可插拔桌面-v1.0.md §5.3](x86桌面运行链与可插拔桌面-v1.0.md)）

1. 状态机：`BOOTING`（与有界探针同一 start 事务：七对端点、`handoff "n"`、`StartTxn::begin(1)`、guifbd → inputd → wmd → launcher，签名 TREE_QUERY server 作 launcher stdin、专用输入中继、`WM_ROLE_SHELL` 挂接、两帧租约）→ `READY`（`LAUNCH ok` + 客户端帧后恰一行 `svcmgr: desktop READY keyboard=launcher`，无探针帽，内核 cohort 无轮次帽）→ `STOPPING`（`svcmgr: desktop stop accepted`，账本逆序 undo）→ `STOPPED`（`svcmgr: desktop stop residue=0 stale=17/17`，init 退出，`preload rolled back`）→ `X86 init grants revoked` → bsh。子进程 EOF/中继错误仍走有界探针自己的失败路径（`preload unready closed=N` → 回退面 → teardown），不出 stop 回执。
2. 所有权：READY 期间键盘（i8042 或 USB HID）唯一读者是内核键盘后端，字节只进 gui-inputd → init 专用中继 → launcher；bsh 不运行、不读键。COM1 输出共享；COM1 输入在变体内是内核的停止控制线。
3. 停止语义：显式、单次、幂等。内核每轮排空 16550 RX，只匹配整行 `desktop-stop`（其他可打印串/超长/控制字节复位匹配），命中后一次性锁存，写入另借给 init 的只读控制页（句柄经既有一次性 env 值 `BERRY_X86_DESKTOP_PERSISTENT=<handle>` 递送，cohort 结束收回），打 `X86 desktop stop requested`；init 每 ≤250 ms 客体时间以既有 `IPC_VMO_READ` 复读页首字（`DTOPSTOP`）。锁存后内核不再消费 COM1。
4. 账本复用：停止 = `note_live_failed(Launcher)` → `undo`（launcher reap + 内核租约撤销回执、`WM DETACH` 在 wmd 存活时确认、wmd/inputd/guifbd 逆序 reap、guifbd 停止时内核释放帧对）→ init 关闭七个控制端与 launcher 输入对 → init 表清零 → `residue` 与 17 名字的 `-EBADF` 证明；仅 residue=0 且 stale=17/17 出回执。差别只在回执标签。
5. 电源/空闲：空闲 = 整个 cohort 等待时 `sti; hlt; cli`，PIT 100 Hz 唤醒；无熄屏/DPMS/电源键路径；`max_idle_wakeups_per_min`、常驻内存未测。约束：4.18 生产控制面的熄屏/关机前停止必须复用同一停止事务。
6. 门：`X86_DESKTOP_SESSION=persistent just image-product x86-desktop` 只在该次构建启用内核特性 `bsh-desktop-session`（= `bsh-trace`+`bsh-env`+`bsh-ipc`）与 svcmgr 特性 `x86-desktop-session`，盘上追加 `etc/x86-desktop-persistent`（`BerryOS x86 desktop persistent session v1\n`，42 B）；内核只在 fw_cfg 双门成立且 crash/hotplug 均未武装时置位；三者缺一走原有界探针。justfile 拒绝与 crash/hotplug 夹具同盘。

#### 实现

- 默认盘字节不变的落法：共享文件里的钩子全部是**不增行**的 cfg 单行（宏在默认构建下展开为原文：`session_or!($e)` → `$e`、`session_mask!(0xfd)` → `0xfd`；归档白名单保持 `matches!` 的同一 `match` 展开只多一条 cfg 臂），新代码只住在新文件里——内核 `arch/x86_64/src/bsh_session.rs`、svcmgr `user/bins/svcmgr/x86/src/persistent.rs`。这样默认内核与 svcmgr 不改变任何 panic 位置行号，`KERNEL.ELF` 与 `ROOTFS.CPI` 除 `.berryver` 外逐字节不变（见证据）。
- 内核（`arch/x86_64/Cargo.toml` 特性 `bsh-desktop-session` = `bsh-trace`+`bsh-env`+`bsh-ipc`）：`bsh_session.rs` 负责置位（fw_cfg 双门 + marker，且 crash/hotplug 未武装，`bsh_session.rs:85-115`）、借出只读控制页并把句柄写进一次性 env（`:40-84`）、COM1 整行匹配与锁存（`:128-180`）、cohort 结束收回控制页；钩子：`bsh_supervisor.rs` 第 5/231/253/989/1124/1141/1294/1297/1347 行（模块声明与回执门、init env、无轮次帽、每轮 `session::poll()`、置位、env 授权、收页）；`bsh_start.rs:1986-1987` marker 进归档白名单；`bsh_uart.rs` 第 6/99/100 行：USB 键盘活动时 bsh 的 HLT 等待放行 PIT 滴答（HID 没有进本端口的中断线；默认内核仍只放 IRQ1）；`usb_keyboard.rs:532` cohort 结束后 HID 表的 Return `\r` 译成 bsh 行编辑提交的 `\n`（PS/2 解码器本就映射为 `\n`）。
- svcmgr x86：`Cargo.toml` 特性；`src/persistent.rs`（装配、hold、READY、stop_session 账本路径）；`src/main.rs` 仅两处 cfg 单行（模块声明、分派）。
- `justfile`：`X86_DESKTOP_SESSION` 解析（含夹具互斥，`justfile:3775-3787`）、svcmgr/内核特性透传、marker 注入（`justfile:4036-4046`）。
- `tools/smoke-x86-desktop.py`：`berry.x86-desktop.v8`；`--persistent` 腿（pc + UHCI + usb-kbd + UserDebug 双门 + COM1 socket chardev），READY 后 HMP 五键、签名轮次 `input verified bytes=5`×4、`desktop-stop` 后 4.13 回执按序、bsh 经 usb-kbd 的 HMP 回显（逐键确认、漏键重发，Return 最多三次）；`--persistent-negative` 关门负例（同盘不带 fw_cfg 对；`LAUNCH ok` 后经同一 COM1 socket 写 `desktop-stop`，回执 `persistent_gate_negative`/`desktop_stop_ignored`）；`_persistent_state/_persistent_receipt`；self-test 4.17 段 45 条断言（缺 READY、READY 后 reap、stale 16/17、缺锁存行、DETACH 错序、缺帧释放、缺/错位 `input verified`、缺焦点记录、`stop_sent`/`shell_transport`/`shell_typed` 未记录、trace 行干扰、两旗标与其他夹具互斥；负例：无门正常探针 PASS、未写停止行 FAIL、伪造 `svcmgr: desktop`/READY/锁存/残留行各 FAIL、无 marker NOT_RUN）。
- 文档：标准 §1.1/§5.3/§8/§9 与索引 1.1；验收矩阵 x86-desktop 行；`tools/README.md`；superseded 设计稿 §4.17 一行边界指针。

#### 复验命令

```sh
export CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=
export OVMF_CODE=/opt/homebrew/share/qemu/edk2-x86_64-code.fd
export OVMF_VARS=/opt/homebrew/share/qemu/edk2-i386-vars.fd
X86_DESKTOP_SESSION=persistent just image-product x86-desktop && just verify-product-image x86-desktop
python3 -B tools/smoke-x86-desktop.py --self-test
python3 -B tools/smoke-x86-desktop.py --persistent --output out/logs/x86-desktop-persistent
python3 -B tools/smoke-x86-desktop.py --persistent --verify out/logs/x86-desktop-persistent
# 关门负例：同一变体盘不带 fw_cfg 对
python3 -B tools/smoke-x86-desktop.py --persistent-negative --output out/logs/x86-desktop-persistent-negative
python3 -B tools/smoke-x86-desktop.py --persistent-negative --verify out/logs/x86-desktop-persistent-negative
just image-product x86-desktop && just verify-product-image x86-desktop   # 默认盘 + 字节对拍
python3 -B tools/smoke-x86-desktop.py --output out/logs/x86-desktop-default && python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop-default
python3 -B tools/smoke-x86-desktop.py --usb-keyboard --output out/logs/x86-desktop-usb && python3 -B tools/smoke-x86-desktop.py --usb-keyboard --verify out/logs/x86-desktop-usb
X86_DESKTOP_HOTPLUG_DEBUG=1 just image-product x86-desktop   # 4.13 两腿
python3 -B tools/smoke-x86-desktop.py --hotplug-debug --output out/logs/x86-desktop-hotplug && python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop-hotplug
python3 -B tools/smoke-x86-desktop.py --hotplug-negative --output out/logs/x86-desktop-hotplug-negative && python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop-hotplug-negative
python3 -B tools/test-bsh-input.py && python3 -B tools/test-bsh-exec.py
just image-product x86-headless && just verify-product-image x86-headless && just smoke-x86-headless-product "$OVMF_CODE" "$OVMF_VARS"
just image-x86-shell && python3 tools/smoke-x86-mini.py out/berryos-x86_64-shell-preview.img --code "$OVMF_CODE" --vars "$OVMF_VARS" --output out/logs/x86-mini --storage
BERRY_LARGE_CONSOLE=1 just image-x86-shell && python3 tools/smoke-x86-mini.py out/berryos-x86_64-shell-large.img --code "$OVMF_CODE" --vars "$OVMF_VARS" --output out/logs/x86-mini-large --large
```

#### 证据（OVMF / QEMU 11.x TCG，macOS 宿主，各腿串行）

- 变体盘（干净 `cargo-target/x86-desktop` 构建，最终 justfile 与源）：`berryos-x86-desktop.img` SHA-256 `b93e4cfca2cef9f91b4b0395bcf689f64a6d108a9d5b8ab010e8e52237a27945`；`KERNEL.ELF` 887,760 B（`bcd335754c31481b…`，含 `desktop-stop`/`DTOPSTOP`/`X86 desktop stop requested`）；`ROOTFS.CPI` 4,157,440 B（`e5197cf7c58b1f8f…`，15 条目 + `.berryver`，marker 42 B `82d097fb…`）；`BOOTX64.EFI` 9,216 B；svcmgr 含 READY 行。`verify-product-image` PASS。同一 `KERNEL.ELF`/`ROOTFS.CPI` 的上一次干净构建（justfile 互斥检查尚在后段）镜像 `8d11c0c1…`，更早一次（内核停止回执门写法不同）镜像 `308437cb…`，三次持久腿均 `status=PASS`。
- 持久腿（最终源，串口 `22d4fbae9fcfc70e…`；前两次 `a1f0765068c06ddb…`/`320da8ffb8d79e11…` 同形）：第 52 行 `svcmgr: desktop READY keyboard=launcher`；READY 后 USB HID 五键 `decoded=1 first=62/65/72/72/79`；四次 `launcher: input verified node=214 bytes=5 focused=1`（90/94/97/104）；`launcher: SEMTREE 9 …6265727279…`（焦点 `berry`）；`eco: tte input=214 p0=unchanged bytes=5->5`；`berryctl: tree-query done rounds=5 probe=103 sig=refused` → `svcmgr: reap berryctl code=0`；宿主写 `desktop-stop` 后 `X86 desktop stop requested` → `svcmgr: desktop stop accepted` → `X86 launcher leases revoked gifts[5]=0 gifts[6]=0 backing=retained` → `reap berry-launcher code=-9` → `WMDEAD ok detach`/`svcmgr: WM shell detached` → `reap gui-wmd/gui-inputd code=-9` → `X86 guifbd frames released created=0` → `reap guifbd code=-9` → `svcmgr: desktop stop residue=0 stale=17/17` → `preload rolled back` → `READY_DIAG state=UNREADY … target=vblk` → `X86 init grants revoked` → `X86 bsh pages ready` → VMO×2/IPC×1 → `bsh> echo <token>` → token → `bsh> `。回执 `status=PASS`：`persistent_session`/`input_bridge`/`desktop_stop`/`stop_control`/`console_restored`/`semtree`/`signature_refused`/`tier_wm`/`frame_present`/`client_frame` 全 PASS，`not_proven=[]`，`stop.ordered=true lease_revocations=1 frame_releases=1 kernel_latch_first=true`；`--verify` 按原盘、串口与 `boot/launch/session/frame.ppm` 重算 PASS（三次干净构建各一次）。
- 关门负例 `--persistent-negative`（同一张 `b93e4cfc…` 变体盘，不带 fw_cfg 对，q35/PS/2，COM1 socket；串口 `1a9cc7ab4804266e…`）：`LAUNCH ok` 后宿主写入 `desktop-stop`（`stop_sent=true`），全程零 `svcmgr: desktop` 行、零 `X86 desktop stop requested`、零 DEBUG 行、零 `leases revoked`/`frames released`；普通有界探针 `tier_wm`/`frame_present`/`client_frame`/`bounded_teardown` PASS，`svcmgr: reap berryctl code=0`、`READY_DIAG … UNREADY target=vblk`、`bsh> echo ee451c8351f8` 回显；回执 `persistent_gate_negative=PASS desktop_stop_ignored=PASS session_persistent=true debug_selector=false`，`--verify` rc=0。门外控制：内核只在置位时才借出控制页，故关门启动没有任何页授出；host 侧 self-test 对无门伪造的 READY/锁存/残留行与无 DEBUG 的持久回执一律判 FAIL/NOT_PROVEN。
- 默认盘字节对拍（基线 = 本工作树 `git stash` 回到 origin/main `451215c8f` 的干净构建，同目录是为了消除用户态 ELF 里 panic 位置嵌入的绝对路径；跨目录 `git archive` 导出的基线在 `bin/*` 与内核上只因路径不同而不等，不作依据）：默认盘 `KERNEL.ELF` **887,752 B 逐字节相同**（`7de0eb4f45c00329…`），`ROOTFS.CPI` 14 条目（`bin/bsh`、`bin/svcmgr`、四件 GUI、`bin/berryctl`、`etc/*` 含 `etc/x86-exec.manifest`）逐字节相同，`.berryver` 仅差 `-dirty` 后缀（`451215c8f225-dirty|level 1|v0.2.1-beta.21` vs `451215c8f225|…`），`BOOTX64.EFI` 仅差 4 字节 PE `TimeDateStamp`（`0x6b35b4e4`→`0x6b35b904`，两次构建相隔 80 s），CodeView RSDS 同值。默认盘镜像 SHA-256 `c78415f3b3104d13595fa1039b78e7e9bfba921f73c6c0db6bcff0ce1820bc7c`（基线 `0e0bca33…`；上一次 `81b93c23…` 同样 `KERNEL.ELF`/条目全同），`verify-product-image` PASS。
- 默认腿（同一默认盘，最终 justfile）：生产形 `--output/--verify` 串口 `160cec93452f242e…`（上一次 `469b6c13713addf5…`），`tier_wm`/`frame_present`/`client_frame`/`bounded_teardown` PASS，`input_bridge=NOT_PROVEN`（q35/PS/2 既有 i8042 限制）、`status=NOT_PROVEN`（有界探针腿的既有口径），`--verify` rc=0；`--usb-keyboard` 串口 `590a92a99c10ce38…`（上一次 `d6e7631d9cf007f5…`），`input_bridge=PASS focused_search_text=berry`，`--verify` rc=0。两腿均带 v8 新键 `session_persistent=False`、`persistent_session/desktop_stop/stop_control/persistent_gate_negative/desktop_stop_ignored=NOT_RUN`。
- 4.13 两腿（marker 盘干净构建 `8f959516271b1e34…`，`verify-product-image` PASS）：`--hotplug-debug` 串口 `f1c441d9c810b992…`，`hot_stop=PASS hot_restart=PASS`、`tier_wm/frame_present/client_frame/bounded_teardown` PASS，`--verify` rc=0；`--hotplug-negative` 串口 `91c5d03551bd6741…`，`hot_gate_negative=PASS`，`--verify` rc=0。两腿回执同样带 v8 新键（`session_persistent=False`、三项 `NOT_RUN`）。
- CI x86 腿：`python3 -B tools/test-bsh-input.py`（12 tests OK）与 `tools/test-bsh-exec.py`（4 tests OK）离线夹具 PASS；`just image-product x86-headless`（`da5f02613ca05986…`）+ `verify-product-image` + `just smoke-x86-headless-product` PASS（回执 `berry.x86-headless-product.v16`）；`just image-x86-shell` + `smoke-x86-mini.py --storage` PASS（token `5b71e8c4492b`，raw 不变 `591886b1…`），`BERRY_LARGE_CONSOLE=1 just image-x86-shell` + `smoke-x86-mini.py --large` PASS（token `df572ac729`/`9e7461e51b`）。`check-bsh-x86.sh --interactive/--exec/--multiapp/--sessions` 四条 OVMF 腿本片 NOT_RUN（默认内核与 bsh 字节已证不变，这些腿检验的正是该字节；宿主时间用于持久腿复跑）。`justfile` 负例：`X86_DESKTOP_SESSION=persistent` 与 `X86_DESKTOP_HOTPLUG_DEBUG=1` 同盘、用于 `x86-headless`、取值 `bogus` 三种均在构建前以 rc=1 拒绝。

#### 门禁

- `docs-audit.py --check` PASS；`selftest_guard.py` PASS（294 件，0 漏接线）；`gui_guard.py` 与 `--edge` PASS；`testhost_wiring_guard.py --check` PASS（138 接线/2 豁免）；`check-berry-naming.py --self-test`（56 变异）与实时扫描 PASS；`writable_globals.py --check` ok（167，无新增 `static mut`，新代码全用原子量）；`test-product-image-dispatch.py` OK；`libc_surface.py --check` 869 行；`check-workspace-locks.py` 95 工作区；`gen_abi.py --check` PASS（NR v1 49 号）；`wire_ledger.py --check` PASS（87 ops）；`test-x86-static-gate.py --self-test`（35 变异）与实时 PASS；`check-x86-desktop-doc-citations.py --check` PASS；`smoke-x86-desktop.py --self-test` ok（含 4.17 的 45 条断言）；`just --dry-run test-host` rc=0（2049 行配方）。未触及任何带 host 测试的 crate，故未新增 `cargo check --target x86_64-unknown-linux-gnu` 面。

#### 边界（NOT_PROVEN / NOT_RUN）

- 非生产门：marker + UserDebug fw_cfg 双门 + 显式构建旗标；没有生产授权、按需 start（`bsh desktop status|start`）、运行期卸载、产品级 `READY`（P1 快照仍 `UNREADY target=vblk`）、熄屏/电源键、`max_idle_wakeups_per_min`、常驻内存。
- VMware、VirtualBox、真机、USB 外设热插拔、默认 q35/PS/2 拓扑下的五键（i8042 模型限制，`input_bridge` 仍 NOT_PROVEN）。
- 变体内核下 bsh 的 USB 控制台输入依赖 PIT 滴答轮询与 1 s 级按键保持；默认内核仍 IRQ1-only（QMP `input-send-event` 在 usb-kbd 在位时不进 i8042），通用修法归后续主线（默认盘字节不变是本片硬线）。
- 本片宿主负载较高（其他会话构建），TCG 下 USB 报告偶发丢失，冒烟以逐键确认重发处理；未以重发冒充产品输入可靠性。

#### 4.18 计划

生产签名请求 + `product-locked` 策略替换 marker；`bsh desktop status|start` 与控制代再入 cohort；同一停止事务上挂熄屏/关机前停止；bsh USB 控制台输入的 PIT 轮询/Return 译法并入默认内核；产品级 `READY_DIAG`。
