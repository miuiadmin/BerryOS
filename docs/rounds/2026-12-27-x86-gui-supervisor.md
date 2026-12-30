### 方向 12.9b/c x86 CPL3 桌面预拉、监督与失败回收（2026-12-27）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

`just image-product x86-desktop` 用公共 `product_files` / `--inject-product` 把 P1、形态及 signed 策略写进实盘。第五个固定窗 `bin/svcmgr` 是独立 musl 工作区 `user/bins/svcmgr/x86`，不是 ARM64 平像的副本。P1 摘要和 required 位、`gui_preload_allowed`、`StartTxn`、`snapshot` 共用原 svcmgr 实现。冷启动的 ARM64 预拉臂先接 wmd 再接 inputd；本片用已有桌面事务序 guifbd → inputd → wmd → launcher，未改四个 GUI 程序源码或产品 TOML。

仅首进程清单行多一个 IPC 桩地址。复用 12.9a 的 `TAG|0x65` 请求块与已有编号：`PROCESS_SPAWN` 用 `buf/n` 传 argv、`aux` 借输出通道，`out` 返回进程柄；`IPC_WAIT_ONE` 轮询通道或进程，`PROCESS_TERMINATE`、`PROCESS_GET_EXIT_CODE`、`HANDLE_CLOSE` 收尾。此映射仅 x86 init 实验传输，未增加公共 syscall 或 L1 op。子窗按 syscall 协作切换，保存 FS/SSE 与非易失寄存器，CPL3 一次只见一窗；一次性 stdout 向父通道发送，EOF 不冒充进程退出。父进程失败按账本逆序 terminate/wait/reap/close，init 结束再兜底撤销剩余所有权。仅启动期有界轮询，不是抢占、持续监督或热重启。

`just verify-product-image x86-desktop`、`python3 -B tools/smoke-x86-desktop.py --self-test`、`--output out/logs/x86-desktop` 和 `--verify out/logs/x86-desktop` 通过。实跑 `berry.x86-desktop.v2` 见 `tools/fixtures/x86-desktop/receipt.json`（时点样本，非验收输入；复跑按当次盘、串口和 PPM 重算）。OVMF/q35/TCG：**supervisor_rollback=PASS，status=NOT_PROVEN**。svcmgr 读 GOP 几何 VMO 1280×800、stride=5120 字节、fmt=1；四个真实 crt0 收件，hp=77824..77827，四路 EOF，逆序 reap 均为监督终止码 -9，`READY_DIAG state=UNREADY ... reason=MISSING_REQUIRED_DEV target=vblk` 后撤权。回 bsh 后 12.9a VMO/channel 自测、QMP 注入 PS/2 随机回显及非空控制台帧实测。

**首个未满足条件**：四件当前只获 stdout；`guifbd`、`gui-inputd`、`gui-wmd` 的 `self_proc_h()==0`，实际输出 `tier receipt unavailable; park`，未到硬件探测；`berry-launcher` 输出 `LAUNCH wm absent (no wm client gift)`。未伪造 TierReceipt、WM 应答或输入。可写帧/flip、GUI 键鼠、`LAUNCH ok`、SEMTREE 和 launcher 画面仍 `NOT_PROVEN`。VMware、VirtualBox 和真机 `NOT_RUN`（仅 OVMF 环境）。

实产 ELF：berry-x86 2,019,568 B（基线 2,006,464 B；4 MiB LOAD 窗未动）、x86 svcmgr 366,800 B、bsh 607,424 B；ROOTFS.CPI 3,207,168 B，GPT 118,489,088 B。host svcmgr 99、bsh 90、bsh_channel 5 测试通过。

**ARM64 正式预算 PASS**：`ff0f3045f` 与首版 `e92553fe` 同目录同预装包 ELF/flat 字节相同，余量均只有 2,024 B。后续仅把启动期 P1 目标名/能力名双切片表改为只读连续字节串，宿主逐位对拍全部 16 对；x86 入口仍独立，`desktop_required` 只在 x86_64 musl 或测试编译，未增 ARM64 依赖/feature，未改 main、窗或预算。`just build-user` 正式 NEON + `python3 -B tools/check-svcmgr-budget.py --check --elf user/cargo-target/aarch64-unknown-none/release/svcmgr --flat kernel/src/userbins/svcmgr.bin --margin 2048` 实测 `.bss_end=0x336e8`、余量 **2,328 B**（+304 B），flat 212,992 B。复跑 x86 产品盘和 OVMF `--verify`，监督回滚与完整 GUI 边界不变。
