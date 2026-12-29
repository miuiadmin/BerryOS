### 方向 4.10 桌面自愈四 child receipt 与耗尽全腿（2026-12-27）

本片收口四子完整集合自愈（`guifbd`、`gui-inputd`、`gui-wmd`、`launcher`）与有界重试耗尽。监督器只在真实 `SIGNAL_TERMINATED` poll 命中后 reap，复用 `StartTxn` 逆序 undo/rc、`stop mask=0x00`，再按 `START_ORDER` 重装；每次重装成功发出一条受界回执，三次成功重启后第四次保留停止态并发 `restarted=0`。`tree_ready` 与进程恢复始终分离。

#### 4.9 耗尽 NOT_PROVEN 的两处根因

1. **选择器不可达**：旧 `desktop_steady_arm` 只给 16B 解析缓冲，而 `kill-guifbd-exhaust` 是 19B；精确匹配在进入 supervisor 前即被截断，耗尽 fixture 没有被真实 arm。
2. **取证批次未走完整腿**：4.9 的 bounded host runner 在第二腿期间收口，既没有完成四次 stop/三次 restart，也没有客机 `restarted=0` 回执；部分日志和 `LAUNCH` 不能升格为耗尽证据。首轮 420s 重跑仍只覆盖约两个周期，因当时主机并行运行 12.9f 的 ARM64 build-user/x86 构建、2.9 的 watch 镜像和 5.11 的 nextest，TCG 墙钟受负载影响。

#### 修复边界

- 选择器表改为同一组七个常量的只读 `.rodata` 精确查表，解析缓冲取最长选择器（19B）；没有前缀、截断、大小写或宽松匹配。
- 注入仍只在既有 `desktop_fault_diag()` steady 非生产哨兵内生效；生产路径不读 `etc/desktop-fault`，生产行为保持不变。
- 每轮 poll 读取当前代的 live handle，不缓存跨 stop 的旧柄；注入本身不是证据，只有 `SIGNAL_TERMINATED` poll、reap、undo/rc 和真实事务终态才计入回执。
- retry cap 固定为 3，不抬帽、不改注入节奏、不增加 ABI、窗口、READY_DIAG 或常驻 receipt 队列；耗尽只发 `restarted=0`。

#### 证据分层与严格 wire

客机证据由严格五字段 wire 回执与真实 supervisor observables 两层组成。wire grammar 固定为：

```text
berry.desktop-selfheal.v1 child=<child> detected=1 reaped=1 rolled_back=1 restarted=<0|1> tree_ready=NOT_PROVEN
```

其中五个字段是 `detected`、`reaped`、`rolled_back`、`restarted`、`tree_ready`；verifier 按逐字节顺序、单条/每腿计数和取值执行拒绝，禁止自由字段、截断、重复或伪造。`tx gen=N stop mask=0x00`、逐项 `undo`/`rc`、`tx gen=N ok mask=0x0f` 是独立的 supervisor 观察，不由 wire 行反推。

`process_recovered`、`DEGRADED` 属于 host-derived verdict，回执中显式标注 `verdict_source=host`，不能冒充客机字段。`DEGRADED=NOT_PROVEN(reason=4.9 emits no READY_DIAG on exhaustion)`；本片不增加 `READY_DIAG` emission（这是产品 readiness contract，超出本片，列为 follow-up）。`tree_ready`/`tree_ok`、GUI semantic tree、真机及非 QEMU 运行态均保持 `NOT_PROVEN`。

#### 本次 EFI/pflash 取证

本次在同一树、同一 ARM64 EFI 构建件上串行捕获五条独立腿：`guifbd`、`gui-inputd`、`gui-wmd`、`launcher`、`exhaustion`，五条均为 `runtime_receipt=PASS`。四条 child 腿各观察 `detected=1 reaped=1 rolled_back=1 restarted=1 tree_ready=NOT_PROVEN`、`stop mask=0x00` 与下一代 `ok mask=0x0f`；`gui-inputd`/`gui-wmd` 的 wire child 名分别为 `inputd`/`wmd`，不改外层 leg 身份。

耗尽腿使用 TCG、无并行构建的 timed run：观测总墙钟 195.969s（仅为 host runner 耐心参数，不是产品恢复时间性能）；四条 wire receipt 的 host 时间点为 118.946s、151.371s、172.559s、194.263s，三次 restart 间隔约 32.425s、21.188s、21.704s。机器不变量是 **4 次 stop、3 次 restart、末条 `restarted=0`、`stop_mask=0x00`**；事务 generation 号随其它事务推进，不作为合同字段。首次 420s 尝试因并行负载只得部分周期，明确记为 `NOT_PROVEN`，不与 timed run 拼接证据。

因此，本片只把上述五条在**本次 EFI run**中实际捕获的腿记为 PASS；未捕获的其它产品形态、语义树、ready 投影和硬件形态保留精确 `NOT_PROVEN`/`NOT_RUN`，不以 host synthetic replay 替代客机证据。

正式 svcmgr budget 复量：`rw_end=210152`、`bss_headroom=2840B`、`margin=2048B`、`flat_size=212992B/flat_max=212992B`，保持 pager margin >=2048B，flat 上限不变；构建与门禁产物在收口前清理，原 `4.9`、路线图和工具说明文档均未修改。
