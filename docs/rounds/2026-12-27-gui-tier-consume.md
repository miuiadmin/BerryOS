### 方向 2.3 GUI 服务消费 TierReceipt 分级投影（2026-12-27）

`berry-policy` 只读内核 `TierReceipt`，不回读硬件画像；按 GPU 和屏幕档位向下钳制特效，非法 S/G 或无屏均收敛至 E0。动画阈值为 E0/E1 即时、E2 150 ms、E3/E4 380 ms。`gui-wmd` 在接收 GUI 端点前读回执，严格冻结时拒收后台应用帧；`guifbd` 以刷新率和目标帧率上限约束软面板节拍，E0/E1 即时 latch；`gui-inputd` 读回执后才探测设备。三者各输出一次含 refresh、fps、freeze、deep_idle 的策略行，无屏则 park。`svcmgr` 在 GUI 预载前查帧缓冲，缺屏时保留 `eco: fb absent`，另记 `eco: gui preload skipped (no screen)`；不依赖显示通道的输入服务也走同一门。

`python3 -B tools/smoke-tier-consume.py --output out/logs/tier-consume`：同一 ARM64 内核走 5.4 的 EFI/pflash、GPT/USB、单核 TCG、128 MiB，原装 `server-headless` 与 `server-with-desktop` 均 PASS。无屏靴检查到预载跳过行一次、GUI 服务标记和策略行各零；桌面靴 `FBW ok`、`FBSERVE ok`、`gui-wmd: up`、`gui-inputd: up`、`WMSUB ok`、`LAUNCH ok` 齐全。三条 `eco: tier policy applied` 均为 `(cpu,mem,gpu,effects,refresh,fps,freeze,deep_idle)=(0,0,1,2,60,60,0,0)`，E2 对应 150 ms；双串口 `--expected` 回放一致。

`--diagnostics` 另用两份临时副本，仅在 ktest 的 `bin/stdhello` 槽加测试件，不混入原装两靴回执。第一份在无屏环境单独拉起桌面卷中原字节 `gui-wmd`，读到 G0/E0 后报 `gui-wmd: no-screen tier; park`，未进入服务；第二份由 `tools/fixtures/berry-tier-pressure.rs` 连续提交 op=8、逐次经 `berry-policy` 读 op=10：gen 17→18→19→20，thermal 0→4→5→0，内核与消费者特效均为 E2→E1→E0→E2，仅撤压恢复后回升，随后 `EXIT ok`。这证明新读回执降档，不代表运行中的 GUI 已热更新。

本片仅覆盖启动期回执投影；完整 `EffectivePolicies`、运行中跨代热更新、无障碍标志、真实 GPU/G3+/E3+、电池/热硬件与 VMware/VirtualBox 仍为 `NOT_PROVEN`。
