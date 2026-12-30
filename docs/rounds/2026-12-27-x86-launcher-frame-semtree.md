### 方向 12.9f x86 launcher 帧租约与真实呈现闭环（2026-12-27）

> 现行口径：以[统一标准](../x86桌面运行链与可插拔桌面-v1.0.md)为准；本轮仅保留历史证据，旧计划/缺口不再作为现状引用。

基线 `01baae685`（12.9e）。承接 12.9e 的 `launcher: vmo create`：x86 桌面上 launcher 不再自建帧 VMO，而是借用 guifbd 所有的两幅 ServiceFb 帧，首次在 OVMF/q35/TCG 上走通客户端 `SUBMIT → FRAME_CALLBACK → RELEASE` 与 `LAUNCH ok`。以下更新 12.9e round、虚拟机矩阵 x86 行、全栈总纲方向 12 与工具说明的时点结论：**闭合的是 launcher 帧的呈现链路，不是稳态桌面**（本端口 svcmgr 预拉仍是有界开机探针，探针结束即逆序拆除）。

#### 租约链路与权限

guifbd 仍是像素 VMO 的唯一创建者（`IPC_VMO_CREATE/MAP`，两幅 RAM 帧）。它把内核返回的两枚真实对象名经既有 hpipe 以二进制 `X86_FRAME_LEASE\0` 消息交 svcmgr；svcmgr 是唯一经纪人，在 spawn 的 grants 向量 `[stdin, wm client, lease0, lease1]` 转赠 launcher。内核校验两名都是在册 ServiceFb 帧后置 `frame_lease`，并把两名记入任务表 gifts[5]/[6] 作授权记录——**不进 processargs extras**：libc 会把 extras[1]/[2] 读成 fs/app 客户端槽，实靴探针抓到 launcher 拿租约名去发 APP RPC（`launcher: rpc send err=-9`）后改为此形，bootstrap 仍为 `gifts=5`；launcher 按 ServiceFb 编号律（帧 VMAR + 序号）从已持有的 self VMAR gift 推导 `vmar+1/+2`。

launcher 只得 MAP/READ/DUP：`IPC_VMO_MAP` 只在固定 VA（`0x71400000`/`0x71800000`）、恰 `READ|WRITE`、且 RW/NX 服务页表槽位已由 guifbd 建好时放行（纯校验，不重映射）；`IPC_VMO_READ` 由 supervisor 从 backing 拷贝——launcher 只能观察，guifbd 的既有 blit 路同样经它读回自有帧（`submit` 容量门对租约名直取，固定窗无通用 VMO_GET_SIZE）；`HANDLE_DUPLICATE` 对租约名只收窄为 READ|TRANSFER 子集并返回同名，随行 SUBMIT 别名经 Links 原样透传；`HANDLE_CLOSE` 与退出（`Task::stop`）只清本任务的租约名（`arch/x86_64/src/bsh_lease.rs`，host 3 测），backing 随 cohort 的 `SERVICE_FB.revoke` 擦除。无 COMMIT/RESIZE，无新 syscall/op/tag，仅既有 `TAG|0x65`。

共享面零漂移：12.9e 审过的 berry-sys/berry-libc 不动（中断 WIP 里的 `frame0_h/frame1_h` 公共访问器与通用 VMAR 包装已回退）；`pump.rs`/`guest.rs` 的非 x86 路径逐行原位不动，x86 分支以 `cfg!` 同行折叠、x86 专属件追加文件末尾。svcmgr 在拉起 inputd/wmd 之后、等待 gui-wmd 挂接之前收取租约消息与首幅 `FrameDoneRep`：guifbd 两幅帧要借其他 Running 窗口的栈尾空洞（spawn 时同步等待会让第二幅无洞可借），而控制台通道只有单槽（guifbd 的阻塞应答须先排空才会进 serve 环）。

#### 可复核证据

```sh
export CARGO_TARGET_DIR=cargo-target RUSTC_WRAPPER=
just image-product x86-desktop
python3 -B tools/smoke-x86-desktop.py --self-test
python3 -B tools/smoke-x86-desktop.py --output out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --verify out/logs/x86-desktop
python3 -B tools/smoke-x86-desktop.py --output out/logs/x86-desktop-2   # 第二靴同形
python3 -B tools/smoke-x86-desktop.py --no-enter --output out/logs/no-key
python3 -B tools/smoke-x86-desktop.py --verify out/logs/no-key
rustc --edition 2021 --test arch/x86_64/src/bsh_lease.rs -o /tmp/lease && /tmp/lease   # 3 测
```

`berry.x86-desktop.v5`（新增 `frame_lease`/`client_frame`/`bounded_teardown` 面；boot 面一副 flip 即证、QMP 启动截图在 `LAUNCH ok` 时另取 `launch.ppm`）。同一 GPT（SHA-256 前缀 `ca262d4b9de5c8f7`，ROOTFS.CPI `5595cd81b8841849`），三靴 `--verify` 全过：`tier_wm=PASS`（`gifts=5`、`LAUNCH v=1`、三窗、`table subscribed`、`PANEL ok hz=60`，无 `vmo create`）、`frame_present=PASS`（两幅 `X86 guifbd frame mapped rw-nx bytes=4096000`、`guifbd: GOP flip seq=1 slot=0 rgb=96b129b6`，QMP `boot.ppm` `3f6434cf5a6fc01e` 三靴同指纹）、`client_frame=PASS`（`guifbd: F sid=ffff … px=1024000` 先于 `LAUNCH ok`；`launch.ppm` 非空，`802c8be9d08e4396`×2、`e5e3f52ed8b66dd2`）、`bounded_teardown=PASS`（`preload unready closed=0`、四子逆序 `code=-9`、WM DETACH、`X86 init grants revoked`、bsh VMO×2/IPC×1 与 PS/2 随机回显）。`--no-enter` 与正式腿同形：launcher 存活即无回退提示可拒绝。

**`status=NOT_PROVEN`**：`input_bridge`、`supervisor_rollback`（回退路径只在 launcher 死亡时可达，生产盘无哨兵）、`semtree`（GUI8 哨兵缺席）、`launcher_frame`/稳态（有界探针必拆活体）均 NOT_PROVEN；撤销律（`Task::stop` + `HANDLE_CLOSE`）为结构性 host 证据，OVMF 腿未观测到单任务撤销行。VMware、VirtualBox、真机 NOT_RUN。

#### 尺寸、ARM64 与门禁

同树基线 → 本片：x86 内核 ELF 2,089,728 → 2,093,824 B（+4,096；2 MiB EFI 暂存余 7,424 → 3,328 B），PT_LOAD 跨度 2,084,912 → 2,089,008 B；ROOTFS.CPI 4,100,096 B 不变（余 94,208 B）；EFI 9,216 B、bsh 607,208 B、GPT 118,489,088 B 不变；x86 svcmgr 357,528 B、guifbd 1,023,760 B、gui-inputd 354,248 B、gui-wmd 374,216 B、berry-launcher 1,285,128 B。可复现性备注：跨工作树哈希对比无效——panic Location 嵌绝对路径，临时 `-baseline` 工作树七件各差 208–320 B；同树两次正式 `just build-user`（detached `origin/main` → 本片）七件 SHA-256 逐一相同：svcmgr.bin `1bff3f9b`、svcmgr ELF `35094146`、guifbd `c2403029`、gui-wmd `1772c455`、berry-launcher `85b9d2e7`、gfxdemo `a71f4bd8`、gui-inputd `7dfefd0c`；`check-svcmgr-budget.py --check --margin 2048` 实测 `.bss_end=210904`、余 2,088 B、flat 212,992 B。门禁：`gen_abi --check`（NR v1 49）、`wire_ledger --check`（86 ops/7 protos）、`libc_surface --check`（869 行）、`test-x86-static-gate` 35 项变异、`docs-audit --check`、`selftest_guard`（291 件，35 自测）、`gui_guard`（9 app，22 类负样本）、`testhost_wiring_guard --check`（138 接线/2 豁免）、naming 自测 56 变异、`writable_globals`（163 条）、产品派发、`check-workspace-locks.py --offline`（94 工作区）、`just --dry-run test-host`、`bash -n tools/*.sh`（27 件）均 PASS；x86 独立 host 件 lease 3、links 1、GOP 9 测通过。
