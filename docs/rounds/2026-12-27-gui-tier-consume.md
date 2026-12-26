### 方向 2.3 GUI 服务消费 TierReceipt 分级投影（2026-12-27）

`berry-policy` 只读内核 `TierReceipt`，不回读硬件画像；按 GPU 和屏幕档位向下钳制特效，非法 S/G 或无屏均收敛至 E0。动画阈值为 E0/E1 即时、E2 150 ms、E3/E4 380 ms。`gui-wmd` 在接收 GUI 端点前读回执，严格冻结时拒收后台应用帧；`guifbd` 以刷新率和目标帧率上限约束软面板节拍，E0/E1 即时 latch；`gui-inputd` 读回执后才探测设备。三者各输出一次含 refresh、fps、freeze、deep_idle 的策略行，无屏则 park。`svcmgr` 在 GUI 预载前查帧缓冲，缺屏时保留 `eco: fb absent`，另记 `eco: gui preload skipped (no screen)`；不依赖显示通道的输入服务也走同一门。

`python3 -B tools/smoke-tier-consume.py --output out/logs/tier-consume`：同一 ARM64 内核走 5.4 的 EFI/pflash、GPT/USB、单核 TCG、128 MiB，原装 `server-headless` 与 `server-with-desktop` 均 PASS。无屏靴检查到预载跳过行一次、GUI 服务标记和策略行各零；桌面靴 `FBW ok`、`FBSERVE ok`、`gui-wmd: up`、`gui-inputd: up`、`WMSUB ok`、`LAUNCH ok` 齐全。三条 `eco: tier policy applied` 均为 `(cpu,mem,gpu,effects,refresh,fps,freeze,deep_idle)=(0,0,1,2,60,60,0,0)`，E2 对应 150 ms；双串口 `--expected` 回放一致。

`--diagnostics` 另用两份临时副本，仅在 ktest 的 `bin/stdhello` 槽加测试件，不混入原装两靴回执。第一份在无屏环境单独拉起桌面卷中原字节 `gui-wmd`，读到 G0/E0 后报 `gui-wmd: no-screen tier; park`，未进入服务；第二份由 `tools/fixtures/berry-tier-pressure.rs` 连续提交 op=8、逐次经 `berry-policy` 读 op=10：gen 17→18→19→20，thermal 0→4→5→0，内核与消费者特效均为 E2→E1→E0→E2，仅撤压恢复后回升，随后 `EXIT ok`。这证明新读回执降档，不代表运行中的 GUI 已热更新。

复测基线 `87eeb9a37`，先 `CARGO_TARGET_DIR=cargo-target just build build-boot build-user-server-headless`，另用 `CARGO_TARGET_DIR="$PWD/tools/mkimage/cargo-target" cargo build --locked --offline --release --manifest-path tools/mkimage/Cargo.toml --target "$(just --evaluate host)"` 准备打包工具。内核 SHA-256 前缀 `9ffd46145c82`，原装两靴（无屏、桌面）串口 SHA-256 前缀分别为 `0ba320edbf83`、`2bde348f4fce`，诊断两靴（park、压力）为 `dd72fe32e635`、`133837506741`。宿主测试 `berry-policy` 9、`gui-wmd` 82、`guifbd` 108+1、`gui-inputd` 73、`svcmgr --lib` 96 均通过。

合入并发变更后，`svcmgr` 正式构建距 pager 仅 232 B。U1 与 hexyl 启动自验顺序复用私有 stdout 缓冲，保留各自 2048 B、4096 B 容量以及既有溢出和 EOF 判据。`user/` 下 `CARGO_TARGET_DIR=../cargo-target RUSTFLAGS='' cargo build --release --locked --offline` 产物经 `elf2flat` 与内核实装字节一致；`python3 -B tools/check-svcmgr-budget.py` 测得 `.bss_end=0x33708`，距固定 `0x34000` 余 2296 B，平像 212992 B，门槛与链接布局不变。

补验完整 `rootfs.cpio`（含 GUI ELF）在无屏 EFI 拓扑下仍是零 GUI 服务、跳过行一次，先 `U1 ok` 后 `HEXYL ok` 各一次，未见 overflow 或 mismatch（串口 SHA-256 前缀 `fc5722f7daec`）。本片覆盖启动期回执投影。`guifbd` 的刷新率帽约束启动选档，并非持续仲裁上限：额外完整卷 `gfxdemo` 仍观察到 `PANELARB sw hz=120 src=boost`，仅取此观察，不作全套图形自验。持续仲裁上限、完整 `EffectivePolicies`、运行中跨代热更新、无障碍标志、真实 GPU/G3+/E3+、电池/热硬件与 VMware/VirtualBox 仍为 `NOT_PROVEN`。
