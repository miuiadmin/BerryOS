### 方向 4.11 自愈耗尽→产品就绪态 UNREADY 裁决（2026-12-30）

本片把桌面自愈 retry exhaustion 的产品裁决接入既有 `READY_DIAG` snapshot：必需能力耗尽属于 `UNREADY`，不是 `DEGRADED`。`DEGRADED` 只表示可选能力不可用；本片不把必需能力的耗尽降级为可选能力语义。

#### 合同语义

耗尽态固定发射一条：

```text
READY_DIAG state=UNREADY reason=DESKTOP_SELFHEAL target=desktop cap=display:primary policy=required detail=retry-exhausted
```

产品身份、board、form 和其余诊断字段继续来自既有动态 contract/Observed 源；没有固定 `qemu-virt-rich` 身份常量。`berryctl ready` 仍是 boot snapshot，保持既有 `product_ready()`/`snapshot()` emission path，不新增动态刷新通道或新的 READY 查询协议。

runtime transition 复用现有一次性 `READY_DIAG` 发射路径：`DESKTOP_SELFHEAL_RETRIES` 的 `3 -> 4` CAS 是 sticky one-shot latch；CAS 成功后直接调用同一 `product_ready()` 发射函数（forced 参数），不依赖靴期 verdict 流程是否重新进入 settle。若该 late 调用因运行时 contract 缺席返回 0，则发送一条 fail-closed 回退行（`product=unknown board=unknown` + 上述固定 reason/cap/policy/detail）——`unknown` 是诚实的「合同缺席」标记，不是固定产品身份断言。本次 steady 冒烟镜像缺 late contract，所以实跑落在回退形态；真实产品靴（合同在席）应发动态身份行，后者在本冒烟里保持 `NOT_PROVEN`，不升格。

桌面 build 的 mask、forced target 和 reason arm 均由 `cfg(not(feature = "watch-semantic-consumer"))` 隔离，Watch 保持原 snapshot 形和调用路径。

#### 实现边界

- `Observed.selfheal_unready` 只存在桌面形；Watch 结构体和原 snapshot contract 保持不变。
- retry counter terminal value 复用为 sticky latch，不新增独立 BSS atomic。
- 耗尽仍要求四个 child 的真实 supervisor 事务；wire receipt grammar 不变：

```text
berry.desktop-selfheal.v1 child=<child> detected=1 reaped=1 rolled_back=1 restarted=<0|1> tree_ready=NOT_PROVEN
```

- verifier 修正两处行锚定：steady 冒烟形态本就不发靴期 READY_DIAG，单 child 腿只断言零条 UNREADY（不再要求 READY 行存在）；耗尽腿断言恰一条 UNREADY。wire receipt 与 READY/UNREADY 行以 schema/状态标签为行锚，容忍其它任务串口输出（如 `SSSSSSSS`）拼接在行首——与既有 tx 行 UART 前缀容忍同款，行内容仍逐字节严格匹配。
- `tree_ready`、`tree_ok`、semantic tree 和硬件形态继续是 `NOT_PROVEN`，不由恢复回执反推。

#### 本次 EFI/pflash 取证

同一树、同一 SIMD-free ARM64 EFI 构建件（kernel sha256 `192a3f2bc0ff…`）串行独占运行，每腿前等 1 分钟 load < 10：

- **exhaustion**：`runtime_receipt=PASS`，`stop_generations=[1,3,7,9]`、`restart_generations=[2,4,8]`、`stop_mask=0x00`，四条 wire receipts `restarted=1,1,1,0`；恰一条 `READY_DIAG state=UNREADY product=unknown board=unknown reason=DESKTOP_SELFHEAL target=desktop cap=display:primary policy=required detail=retry-exhausted …`（回退形态，如上）。log sha256 `2aaf12dc1892…`。
- **gui-inputd**：PASS，`child=inputd … restarted=1`，log sha256 `ffdd120e2233…`。
- **gui-wmd**：PASS，`child=wmd … restarted=1`，log sha256 `f94184a0a35a…`。
- **launcher**：PASS，`child=launcher … restarted=1`，log sha256 `a591a43c2c68…`。
- **guifbd**：实跑日志（sha256 `29c2316fa7c4…`）产生完整真实 receipt（`child=guifbd … restarted=1`、`eco: steady: done`），但串口噪声前缀 `SSSSSSSS` 拼在行首，旧 verifier 精确行匹配判失败；行锚定修正后对该实跑日志离线复验 `PASS`（`stop=[1]`、`restart=[2]`）。修正的是行锚定，不是日志或产品。

未捕获的其它产品形态、语义树、ready 投影和硬件形态保留精确 `NOT_PROVEN`/`NOT_RUN`，不以 host synthetic replay 替代客机证据。

#### 预算与 host gates

相对 origin/main baseline `rw_end=210240`（desktop）/`bss_headroom=2752`：

- desktop（最终，含 forced emitter 与 228B 回退串；正式 `just build-user` fresh 重量）：`rw_end=210896`、`bss_headroom=2096`、`data_end=187904`、`margin=2048`、`flat_size=212992B/flat_max=212992B`，相对 baseline `+656B`，硬门通过。
- Watch：`rw_end=210896`、`bss_headroom=2096`，相对既有 Watch baseline 零增长，保持 `>=2048B`。

两形产物确认（sha256 + section 重量 + 内容探针，`cmp` 判 DIFFERENT）：

| 形 | sha256 | `.text` | `.rodata` | `.data` | `.bss` | selfheal 内容 |
| --- | --- | --- | --- | --- | --- | --- |
| desktop | `b4881cd2e1e6…` | `0x20e94` | `0x9408` | `0x2b50` | `0x59d0` | `DESKTOP_SELFHEAL`/`retry-exhausted`/回退串全在 |
| Watch | `c4765c9362e9…` | `0x20f18` | `0x9388` | `0x2b50` | `0x59d0` | 三者全无 |

两形 `rw_end` 相同是 `.bss` 同尺寸的结果（本片零新增 BSS——latch 复用既有 retry counter）；差异落在 `.text`/`.rodata`（desktop `0x20e94`/`0x9408` vs Watch `0x20f18`/`0x9388`）。budget 的 `bss_headroom=2096` 是 `.bss` 终点距 208KiB 平像帽的余量；而链接脚本把 `.pager_entry` 钉在 `0x34000`，`.bss` 终点 `0x3840F` 已越过该钉——这是 baseline 与 origin/main 上同样存在的既有链接几何形态（plain cargo link 在两基线均同样失败），非本片引入；正式 `just build-user`/`build-user-watch` 产链走 elf2flat 平像 + `--max 212992` 帽执法，两形均通过。**下一轮桌面 svcmgr 任何 `.bss` 增长须先对冲。**

`+656B` 的真实构成（map 对账）：`.data` 段尺寸本身零增长（baseline/current 同为 `0x2b50`）——本片未新增任何初始化 static。增长全部来自 `.text` `0x20cf0`→`0x20e94`（`+420B`：forced emitter + `product_ready` 的 `forced` 参数与 selfheal mask/reason 分支）与 `.rodata` `0x9330`→`0x9408`（`+216B`：回退串 + `DESKTOP_SELFHEAL`/`retry-exhausted` 常量），两段前移把 `.data`/`.bss` 窗口整体推后 656B。对冲顺序建议：先压 `.text`（forced 路径与 snapshot 分支的去重），其次 `.rodata`（`APP_CHILDREN` 名表与 probe 常量的复用）；`.data`/`.bss` 无本片增量，无需对冲。

已通过：desktop host svcmgr `103 passed`；Watch feature host svcmgr `102 passed`；`smoke-desktop-selfheal.py --self-test`（`59` mutations rejected）；desktop rollback（`38 source + 64 receipt` mutations rejected）；steady boundary（`15` mutations rejected）；budget checker self-test（`3` mutations rejected）；formal desktop/Watch build 与 rootfs/tlsscan。
