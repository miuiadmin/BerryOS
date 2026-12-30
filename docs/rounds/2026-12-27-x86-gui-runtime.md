### 方向 12.9 x86 运行期原语：VMO/channel 与真靴自测（2026-12-27）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

本片按硬裁决拆为 12.9a：先补齐 x86 GUI 运行期可复用的最小内核原语，不把尚未完成的 svcmgr 迁移、多子并发或 GUI 画面证据写成已交付。x86 继续复用平台通用镜像、EFI GOP `FRAME_SOURCE` 与 PS/2 window-console 输入；ARM64 公共 ABI 不变。

#### 落码

- `user/berry-sys/src/x86_wire.rs` 增加唯一 x86 私有传输字 `TAG|0x65`（`IPC`），请求块 `X86IpcRequest { op, flags, n, buf, aux, out, status }` 由 `rdi` 单指针传入；`berry-sys` 的 `x86-guest-ipc` 特性只链接该 8B `mov eax,0x21520065; syscall; ret` 桩。
- 操作码为 add-only 私有请求块内的 1..8：`VMO_CREATE`、`VMO_MAP`、`VMO_READ`、`VMO_WRITE`、`CHANNEL_CREATE`、`CHANNEL_SEND`、`CHANNEL_RECV`、`WAIT_ONE`。既有 `0x52/0x53` stdio 字保持原样，公共 `abi.toml` 不改。
- `arch/x86_64/src/bsh_start.rs` 以现有固定换窗页表实现 16 槽、每槽 4 KiB 的 owner-tagged VMO 池和 8 槽、256B inline 的自连 channel。VMO map 明确要求页对齐、现有 PTE 为空、权限为 `READ` 或 `READ|WRITE`，映射叶带 user/NX，读写按既有 256B 访问审计规则分片；请求块、缓冲区和 owner 均在当前父/子窗内校验。IPC 入口要求 `rip == BERRY_BSH_IPC + 7`，避免 inline syscall 绕过桩审计。
- `bsh` 增加 `vmotest`/`ipctest` 内建；x86-desktop `profile.bsh` 自动运行二者。每条自测在独立空洞页（0x700000/0x710000）执行 VMO 创建、双向读写、用户映射读回与 channel send/recv/wait。
- `check-x86.rs` 增加 `--guest-ipc` 桩集并把 IPC 桩并入 `--guest-ramfs`/`--guest-trace` 审计；`writable_globals.txt` 登记 `IPC_VMO_BYTES`、`IPC_VMOS`、`IPC_CHANNELS`。x86 image 配方启用 `x86-guest-ipc`/`bsh-ipc` 并单独运行 `--guest-ipc`。

#### 证据

- `cargo check --manifest-path arch/x86_64/Cargo.toml -p berry-x86 --release --target x86_64-unknown-none`（产品 features + `bsh-ipc`）通过；bsh x86 ELF 由 `check-x86` 的 IPC 桩检查通过。
- `cargo test --manifest-path user/bins/bsh/Cargo.toml --lib --target x86_64-apple-darwin --locked --offline`：90/90 通过。
- `python3 -B tools/test-x86-static-gate.py --self-test`：35 mutations rejected；`python3 tools/writable_globals.py --check`：160 entries；`python3 -B tools/test-product-image-dispatch.py`：13/13 通过。
- `CARGO_TARGET_DIR=cargo-target just image-product x86-desktop` 产盘通过，最新镜像 SHA-256 前缀为 `66fe1e6f21ef2f8c`（后续修订仅改变 profile 自测空洞页，最终镜像以打包回执为准）。最终原语配方 artifact 体积：`berry-x86` ELF `2,006,464 B`，相对 12.7 记录的 `1,932,736 B` 为 `+73,728 B`，距 2 MiB 窗口余量 `90,688 B`；x86 `bsh` ELF `607,024 B`（本片记录绝对值，历史 bsh 差值未以旧 artifact 复建）。OVMF/q35/TCG `tools/smoke-x86-desktop.py` 串口实靴包含：
  - `VMO ok create/map/read/write`（两行，`vmotest` 与 `ipctest` 各一行）；
  - `IPC ok create/send/recv/wait`；
  - `FRAME_SOURCE=gop`、`INPUT_SOURCE=ps2-window-console`。
  当前桌面 smoke 回执诚实为 `NOT_PROVEN`：`launcher_start=false`、四 GUI child/SEMTREE 均 false、QMP frame 非空 false。

#### 缺口与边界

12.9b/c 另片处理：x86 svcmgr GUI 预载探测与四件实际拉起、多子非阻塞 spawn + wait/reap、FRAME_SOURCE 用户可写双缓冲/flip 通知接线、gui-inputd 事件注入、SEMTREE 与非空 QMP 截屏。上述运行期 GUI 链在本片均记 `NOT_PROVEN`，未以产品清单、静态 manifest 或 `GUI_SERVICES` inventory 行代替真靴证据。真实硬件、VMware/VirtualBox 前台与生产运行期在线装卸同样未宣称。
