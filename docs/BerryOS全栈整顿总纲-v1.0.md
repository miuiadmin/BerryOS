# BerryOS 全栈整顿总纲

- Type: standard
- Status: current
- Version: 1.0.0
- Date: 2026-12-15
- Scope: 十二方向对齐结论、五项硬裁决、实施轮次、文档治理（定稿基准保护 + 过时淘汰 + 索引修复）、命名与版本收口、交付纪律
- 上游基准: [路线图-v1.2.md](路线图-v1.2.md)（现行）、[版本管理标准v1.0.md](版本管理标准v1.0.md)（1.4.0）、[命名与前缀规范-v1.1.md](命名与前缀规范-v1.1.md)、[BerryOS命名体系-v1.1.md](BerryOS命名体系-v1.1.md)、[多形态产品与板级组合规范-v1.0.md](多形态产品与板级组合规范-v1.0.md)、[BSP与板级平台契约标准-v1.0.md](BSP与板级平台契约标准-v1.0.md)、[能力分级与弹性伸缩架构规范-v1.0.md](能力分级与弹性伸缩架构规范-v1.0.md)、[存储布局与沙箱设计-v1.0.md](存储布局与沙箱设计-v1.0.md)、[AI工程面设计-v1.0.md](AI工程面设计-v1.0.md)
- 结论方式: 七路只读调研（文档 206 件逐件 + 代码十二方向 + 门禁 + 六维 + 版本发布 + 测试基建 + 综合）对齐仓库现行标准与代码实况后一次裁决；已定稿规范不重复调研、不重投票

> **状态快照（截至 `origin/main` `a3cdbed2a`／#454）**：下表只更新代码、已观察证据、缺口和下一门。源码三处版本为 `0.2.1-beta.22`；公开发布状态须由 `tools/beta_status.py` 按提交动态查询，不能由源码版本推导。含 `x86-desktop` 的内部五束与公发五版不同，公发五版含 `diagnostics-x86_64`。真机、VMware/VirtualBox 前台和未实跑腿均保持 `NOT_PROVEN`/`NOT_RUN`。

## §1 对齐结论（十二方向实况）

| 方向 | 实况 | 关键证据 |
|---|---|---|
| 1 五形态正交 | 代码/证据：产品装配与 `READY_DIAG` 快照已接，qemu-virt phone/tablet/watch/headless 矩阵有实靴回执，R11s 仍 `L1_ASSEMBLABLE/NOT_RUN`。缺口：真实板、整机时限、GUI/功耗。下一片：产品契约复核；门为 `smoke-form-ready-matrix.py --self-test` + 各形态回执，不把真机认证写成已过 | products/*/product.toml、tools/berry_assemble.py、tools/smoke-form-ready-matrix.py、rounds/2026-12-27-form-ready-matrix.md |
| 2 六维能力 | 代码/证据：collector、`TierReceipt`、`berry-policy` 与 GUI 消费已接，E0–E4/refresh/FPS/freeze 有 host/QEMU 门；缺口：CPU×GPU 真机画像与完整 EffectivePolicies 热更新。下一片：profile/热更新；门为 `test-tierface-receipt.py` + `smoke-tier-loop.py`，不把 2D 档升作 3D 证据 | tierface、user/berry-policy、user/bins/{svcmgr,gui-wmd,guifbd}、drivers/bins/gui-inputd、tools/smoke-tier-loop.py |
| 3 骁龙真机与 Vendor HAL | 代码/证据：R11s 仍 `L1_ASSEMBLABLE`；桥、PIL、来源拓扑均有离线静态门，无真实厂商包。缺口：Stage 0–5、来源独立性、运行隔离与 PIL 装载。下一片：真板 bring-up；门为 `check-board-evidence.py` + `vendor_bringup.py`，实机缺证据继续 `NOT_PROVEN` | tools/check-vendor-bridge.py、tools/check-pil-firmware.py、tools/check-board-evidence.py、tools/vendor_bringup.py |
| 4 无头 Shell + 可插拔桌面 | 无头 bsh、x86 四子 `StartTxn`、帧租约、`client_frame` 和签名 TREE_QUERY 焦点读回已在 #454 的门控夹具验收；不等于 GUI8 全树。下一片 4.18 需另验生产启动、撤权、失败卸载和 product-locked 负例；`smoke-x86-desktop.py --persistent` 及原盘复核只证明 UserDebug 行为。 | user/bins/{bsh,svcmgr/x86,berry-launcher,gui-wmd,guifbd}、drivers/bins/gui-inputd、tools/smoke-x86-desktop.py、[x86 运行链](x86桌面运行链与可插拔桌面-v1.0.md) |
| 5 AI 测试调试 | 代码/证据：tree/snapshot/crash/fixture、声明式计划、私树实读及 syscall trace FAT16 sink 已落；Activate 有 GUI8 证据，TextEdit/Swipe/跨硬件仍分账。缺口：通用输入/滑动与结构化现场的客机等价性。下一片：动作/trace 取证；门为 `test-semantic-actions.py --self-test` + `test-syscall-trace.py --self-test`，坐标不作回退 | tools/berry/src/semantic_*.rs、tools/berry/src/crash_receipt.rs、tools/berry/src/fixture.rs、tools/smoke-test-plan.py、tools/smoke-syscall-trace.py、tools/smoke-treeq-wire.py |
| 6 热重载 | x86 OVMF 和 ARM64 `rootfs-reemit` 均已观察 BUI1 两代换代。`berry dev reload-assert --run` 只认 APPDEMO 的下一请求和同代同帧稳态回执；其证明的是元数据而非整树。原生服务受控重启。下一片验失败回滚、客户端迁移与第三方边界；门为 `smoke-dev-loop.py --arch aarch64` + `smoke-svcctl-reload.py`。 | user/berry-svcctl、tools/mkbui.py、tools/smoke-dev-loop.py、[ACK 规则](rounds/2026-12-31-sdk-reload-ack.md) |
| 7 SDK/API v1 | 代码/证据：无头 core 五项源码 API 已 `stable`，GUI/headless scaffold e2e 有 `SEMTREE`/`SCAFFOLD` 回执；GUI runtime/lifecycle 仍 `experimental`。缺口：L0/L1 ABI 冻结、crates.io、第三方依赖。下一片：按证据晋级；门为 `sdk_facade_ledger.py --promotion-check`、`api1_manifest.py --promotion-check`、`smoke-app-scaffold.py --self-test` | tools/sdk_api.toml、tools/sdk_facade_ledger.py、tools/api1_manifest.py、tools/smoke-app-scaffold.py、user/berry-sdk |
| 8 berry- 命名统一 | 代码/证据：`check-berry-naming.py` v2 实扫 247 packages/21 bins，legacy package/bin=18/13，规范白名单=56/1，membership drift=2，stale=0；历史工具包不作 mass rename。缺口：仅剩经审议的历史 rename。下一片：新面守门/逐项收口；门为 `check-berry-naming.py --self-test` + 实扫，例外按精确路径绑定 | Cargo.toml、tools/check-berry-naming.py、tools/gui_guard.py:50 |
| 9 应用拦截防旁路 | 代码/证据：验签 wire、`product-locked` policy、boot/APP_SPAWN 顺序和非特权负例均有 host 门；缺口：真实 APP_SPAWN 靴级与 capability→gift wiring 台账。下一片：客机 admission 取证；门为 `test-admission-path.py`、`test-locked-policy.py`、`smoke-signed-app.py --policy product-locked`，合成腿不升 EFI | tools/mkapp/src/gate.rs、user/bins/svcmgr/{admission.rs,sigproto.rs,tree_probe.rs}、tools/test-admission-path.py、tools/test-locked-policy.py |
| 10 应用沙箱 | 代码/证据：`FsGrant::Sandbox`、rights contract、`$appdata` FAT 私树双靴实读与跨域负例已落，私树 `LIST/READDIR/STAT/GET` 对账已接。缺口：handle-table enumeration、真实硬件、侧信道/推测执行；不宣称四棵树完整验收。下一片：租约与枚举补证；门为 `test-handle-rights-contract.py`、`smoke-runtime-isolation.py`、`smoke-app-private-data.py` | kernel/src/handle.rs、user/bins/fsmgr、tools/test-handle-rights-contract.py、tools/smoke-runtime-isolation.py、tools/smoke-app-private-data.py |
| 11 版本号管理 | 代码/证据：根 workspace、user workspace、uname 三源均为 `0.2.1-beta.22`；`beta_release` 闭环与 `beta_status` 只读查询在位，最新主线已验证提交为 #454 `a3cdbed2a`。缺口：公开标签/附件状态不能由源码推导，需按提交动态查询。下一片：发布状态复核；门为 `check-version-sources.py`、`beta_release.py --verify`、`beta_status.py --revision a3cdbed2a` | Cargo.toml:59-60、user/Cargo.toml:275-277、user/berry-libc/uname-release.txt、tools/check-version-sources.py、tools/beta_release.py、tools/beta_status.py、release.yml |
| 12 多平台镜像 | 内部五束为 ARM64 desktop/shell 与 x86 shell-preview/headless/desktop；公发五版将 x86 desktop 换为 `diagnostics-x86_64`。按平台、产品分发 raw IMG，同一张原盘分别核 VMware、VirtualBox。下一片：两家外部 VM 实测；`test-x86-static-gate.py`、`test-core-window.py` 与 `release_assets.py --self-test` 仅验静态件或宿主判据。 | tools/release_assets.py、tools/beta_release.py、tools/core-window.py、[原盘验收](虚拟机镜像与验收矩阵.md) |

总体画像：0.2.x beta「内核与验收体系厚、形态与真机面薄」。

## §2 五项硬裁决

| # | 冲突 | 裁决 | 理由与边界 |
|---|---|---|---|
| 1 | 真机分仓锁版 vs 单仓便利 | **先锁版、按隔离证据再分仓**：锁 Core×SoC×Board×Product 四元组合、固件摘要与实测证据；仅独立维护、许可隔离或独立发版才拆仓；变更重验 | 一机一描述不等于一机一仓；离线锁校验不证明来源独立或上板成功（多形态规范 :18、BSP 契约 :252） |
| 2 | 手表低预算 vs AI 语义树 | **预算优先，语义按需**：watch-shell 静态堆 ≤1 MiB、熄屏零轮询；语义树按需写入调用方缓冲，超限整次报错 | 常驻采集破坏穿戴功耗目标；不截断、不复用手机堆（能力分级规范 :434、AI工程面 :107） |
| 3 | 服务热替换 | **原生服务走受控重启，禁原地换 Rust 代码**：svcmgr 主持状态校验、重授最小句柄、健康确认与失败回滚；温状态交接列为待实现 | 同进程 BUI 数据换代不证明代码可热换（应用开发指南 :291-295） |
| 4 | 防旁路硬边界 | **测试入口不构成生产授权**：注入限显式测试环境；生产仍验签+验能力；语义操作只走正常输入并独立核对客机与画面；缺回执判失败，禁止坐标兜底 | 自动化身份与发送成功均非执行凭证（AI工程面 :145-149） |
| 5 | 沙箱 vs 热重载 | **沙箱约束先于热重载**：只放行调试构建且 debuggable 的纯数据 BUI；复核原授权、撤权或坏包整批回滚；禁止追加句柄、跨应用写入或夹带可执行内容 | 视图更新没有增权理由（admission.rs:64、应用开发指南 :293） |

## §3 实施轮次（每轮：目标 → 落码 → 验收全绿 → 合入 → 下一轮）

| 轮 | 级 | 目标与验收 | 涉及面 |
|---|---|---|---|
| 01 文档与门禁先行 | P0 | 本总纲落库 + 索引双向修复（断链/漏录/十维标记回写）；`tools/docs-audit.py` 已接入 host-tests 校验基准指纹、索引覆盖与取代链（2026-12-18 修复 BerryDesign-F3/BerrySession-P1 标签与 MIRROR/轮次实施记录漏录；淘汰账 56 件、非现行 57 件；回执 `berry.docs-audit.v1`）。**全量钉板 73/73**：§4.1 核心展开 62 件，另显式枚举 11 件（索引定稿 8 + 现行标准头块 3），复核声明、成员和来源，14 个内存变异均须检出。 | docs/、tools/ |
| 02 x86 从单例到清单装载 | P0 | 换窗执行由钉死单子升级为按清单装载与退出回收；`tools/test-x86-multiapp.py` 验三种程序乱序重启与越界失败；旧单例降为夹具记录 | arch/x86_64/、user/、tools/ |
| 03 四棵树与能力沙箱 | P0 | 按归属实现 /sys /apps /user /tmp；`tools/smoke-tree-layout.py` 验跨应用拒写、掉电恢复、重启清 tmp、user 字节不变 | fs/、user/bins/svcmgr/、tools/ |
| 04 六维实测闭环 | P0 | 同代 HardwareCaps 与 RuntimePressure 分发六端并收执行回执；`tools/smoke-tier-loop.py` 验降档与滞回恢复 | tierface/、kernel/、drivers/、user/ |
| 05 在线语义与执行取证 | P1 | play 固定等待换事件断言；点击后新帧+客机状态+像素三面取证；重放/缺帧/仅发送成功均判红 | tools/berry/、user/bins/berry-launcher/ |
| 06 手表与平板成品化 | P1 | Watch 壳与 bsh 分别按 1 MiB 硬预算验收；`tools/test-watch-shell.py`、`tools/test-watch-cpio-package.py` 核真实依赖与包体，`tools/test-watch-semantic-budget.py` 核熄屏拒采、按需调用和超预算整次失败。平板按宽度迁移状态，`tools/test-sdk-projection.py --self-test` 限宿主。首帧、交互、熄屏 60 s 唤醒计数与真机续航各自举证。 | products/、user/berry-policy、user/bins/watch-shell、tools/smoke-form-ready-matrix.py |
| 07 桌面可逆装卸 | P1 | `desktop-plug` 是协议模型，`assets=3` 不是实际装包数。`etc/desktop-rt` 非生产自检窗有四链运行期装卸的真实位图与 TCG 实测；稳态哨兵和 `desktop-online` 夹具分别验启停与层事务，活客户端拒卸。生产在线装卸的失败回退待实现。x86 常驻会话不代表生产控制面。 | `tools/test-desktop-boundary.py`、`tools/smoke-desktop-rt.py`、`tools/smoke-desktop-steady.py`、`tools/smoke-desktop-online.py`、[x86 运行链](x86桌面运行链与可插拔桌面-v1.0.md) |
| 08 数据热更与服务重启 | P1 | 纯 BUI：从 `BUI.HOT` 装载和 `BUI.HOT2` 单节点夹具演进到 `APP_RELOAD` 的调试专用请求/ACK。仅持调试能力的 debuggable 应用可用；校验后原子发布，错包、撤权不增权不换代。原生服务：先停客户端域再受控重启 `gui-wmd`、重授最小句柄并验健康；既有镜像重启不是原地换 Rust 代码。活客户端迁移与失败整组回滚另验。 | `tools/smoke-dev-loop.py`、`tools/smoke-svcctl-reload.py`、`tools/berry/src/reload_assert.rs`、user/berry-svcctl |
| 09 断点到客机调试 | P2 | **host half landed**：berry-rspproto 以抽象字节传输实现真实 RSP 状态机，复用 trapface 104B 停止帧；`tools/test-rsp-session.py` 验 framing/checksum、qSupported/qXfer、Z0/z0、线程+代数校验、继续/单步/断连恢复。**kernel/QEMU leg landed（2026-12-26）**：AArch64 EL0 trap 钩子 + fw_cfg `opt/berry/debug-gift` 与 `opt/berry/build-type`∈{eng,userdebug} 双门 server（`kernel/src/debug_target.rs`）——v1 软件断点（`BRK #0xF000`，经调试靶自己的 code VMO 直映射落字）+ 单步（PSTATE.SS），停点/继续/单步走 UART0 既有调试通道（ktest 的 debug-stub 服务器不变）；停止现场取活 TrapFrame，104B 帧不变并以 `g` 给全 x0..x30/sp/pc/cpsr，不伪造。唯一客户端 `berry rsp` host 会话（回执 `berry.rsp-host-session.v1`）；`tools/smoke-rsp-target.py` TCG 四腿：gift+userdebug 命中/单步 pc 单调/移除后继续启动，gift+user 拒、gift 无 build-type 拒、无 gift 零 `DEBUG` 标记且 BRK 请求被拒。硬件 BP/观察点仅 decode、真板、VMware/VirtualBox 均 `NOT_PROVEN`；host-only crash receipt 已能离线辨别 `debug-stop`，不把 DSTP 当 crash | trapface/、kernel/、user/berry-rspproto、tools/berry/ |
| 10 骁龙实机逐级取证 | P2 | 首个 Vendor HAL 先过 release_lock+board_check；`tools/check-board-evidence.py` 已接六阶连续、制品摘要、四输入与逐槽记录门（见 `tools/README.md`）；锁等级按 0/1、2、3/4、5 分档；模拟不抵实机，静态检查 L3/L4 真机仍 NOT_PROVEN，R11s 保持 L1；`vendor_bridge=true` 按 `vendor_contract` 对拍同槽 blob 五字段与路径、EL0 cage、冻结 L1 wire、独立 SMMU/D7、缺席及崩溃降级、BCTS 同槽正负例 ID；R11s 的 Adreno 仅预留，QEMU 无桥，均 `vendor_contract=NOT_RUN`。合成宿主正例不证明厂商库运行或实机隔离 | soc/、boards/、drivers/、products/ |
| 11 发布与下载闭环 | P1 | 同 SHA 主线四作业通过设为打标前置；attach 仅写草稿、四族摘要一致后公开；发布事件刷新 Pages 并回读版本 | .github/workflows/、tools/ |
| 12 语义闭环（AI 全自动） | P1 | 客机全树在线 API + 动作面扩列 + 帧级验证；AI 代理可「读树→选节点→执行→验证」 | tools/berry/、user/berry-ui/、gui 链；轮 05/12 只读查询设计见下 |

**方向 6 · 轮 09：APP_RELOAD guest wire + BUI1 整树原子换代（先 APPDEMO/debug）**。`user/berry-svcctl` 保留 `AppReloadHost` host ACK adapter，并新增 `GuestAppReloadSession`：专用 svcctl debug channel 的版本化 request/ACK 只接受 UserDebug/Eng + debuggable + 显式 debug gift；guest 事务严格递增 request_id/generation/frame，先做渲染与语义校验，再原子替换 BUI1 typed tree。duplicate/busy/stale/坏帧/失权均保留旧树与能力集，生产形无 debug channel/marker；不改 berry-psproto、不新 syscall、不替换 Rust ELF。`tools/smoke-bui-reload.py --debug` 记录 ACK→generation→P0/frame/pixel 与负例矩阵；跨硬件、任意第三方 app、原生代码替换仍 NOT_PROVEN。

**轮 05/12：TREE_QUERY v1（协议定稿，生产形显式诊断）**。现有 APP_SVC 由 launcher 发请求、svcmgr 应答，不反向复用；launcher 四个 extra gift 槽已满。svcmgr 仅在生产形、GUI 开启、无原生键盘占槽、rootfs `etc/tree-query` 恰一字节 `1` 时，以原空 stdin 槽授予独立双向通道；launcher 另验环境旗、生产形和非 GUI8 冒烟。每请求附一枚专用 4 KiB VMO 写柄，实查容量，回执前关闭；不借输入哨兵授权，不常驻采样。`berry_guiproto::tree_query` 定义 TQ v1 小端请求 12 B、应答 32 B；P0 带外最多 40×52 B。请求号严格递增，呈现帧号可重复但不倒退，树号仅随完整快照提交递增；容量不足回所需字节且不写前缀。`berry-ui/tests/a11y_contract.rs` 在宿主对拍真实 UI 快照与 P0 解析（帧号为夹具输入）。`tools/smoke-treeq-wire.py` 用 noktest EFI 生产形执行 `berry.treeq-arm.v1`：svcmgr 在启动检查后进入监督循环时通过 `tree_steady_arm` 将唯一查询端以 extra gift 交给 `berryctl tree-query 3 103`，移除内置驱动，缺件或失败不回退。客户端按 2080/103/2080 B 串行请求，每次仅转移写副本；首帧后两次完整快照各 14 条，第二次所需 728 B，拒绝时核对整页未变。监督者并等 stdout 可读与子进程终止，排干后回收，串口只记元数据。限显式授予的诊断会话，普通 shell 无此授权；原生键盘占槽时不启用。动作派发归 SEM-A2。SEM-A2 续片（#266 后）：guiproto 增 Focus 帧（TF 标签、`Focus{seq,node_id}` 12B 严格 LE、`ActionStatus::NotFocusable`，129 测全绿）；launcher `focus_live` 于 TREE_QUERY 会话同循环消费（Focus 位+visible+enabled 校验后走 `ui.set_focus` 焦点权威路径，`eco: tf` 行/分型应答）；berryctl `--focus` 扩参（快照筛首个可聚焦节点派发）；组合诊断在点击后不向旧树发焦点动作（#276 的 seq=8 抢在复查 seq=7 前会破坏序号）；独立 Focus 不代表桌面已有可聚焦输入框。

**轮 05/12：SEM-A2 Activate 诊断首片**。只读授权不含点击权；在上述生产形条件外，另须只读 rootfs `etc/tree-activate` 恰为单字节 `1`，才由 svcmgr 给同一通道两端配置动作模式。`berryctl tree-query 3 103 --activate` 在三轮查询后，从最新 P0 快照选可用桌面按钮。TA v1（`TA` + 版本 1 + 保留 0，seq、node_id 各 u32 LE；无附柄）与 TQ 共用递增序号；32 B 应答回显域、序号、状态，余字节清零。launcher 先消费序号，再检活树、按钮角色、动作、可见性、禁用态与中心命中，复用桌面点击去重和前台门。`python3 -B tools/smoke-treeq-wire.py --activate --output out/sema2` 验缺席节点、文本拒绝、有效按钮触发 CONTACTS 与第 7 轮呈现帧前进；默认仍是只读三轮。仅为固定诊断流程，不给普通应用授权，诊断时钟与搜索输入格见下；通用持续控制后续实施。

**轮 05/12：签名 Adjust**。沿用只读会话前提，模式 `etc/tree-activate=2` 的 Adjust 分支仅授权桌面页容器，不继承模式 1 的点击权。只读 rootfs 提供 `etc/trust-pk`（32 B Ed25519 公钥）和 `etc/tree-adjust.sig`（64 B 原始伴签），缺件降为只读。svcmgr 只向 berryctl 交付只读伴签副本；`berryctl tree-query 3 103 --adjust auto 1` 取当前页，发送 16 B 小端 TA2 v1（seq、node_id、非零 i32 delta）加伴签。签名消息为 ASCII `BerryAdjust-v1:`、当前页 u8、完整 16 B 帧。launcher 先检查会话水位、验签，再核活树页容器、前台、可见及禁用状态，沿键盘翻页路径重挂；模式 1 或签名失败返回 SignatureRequired。会话内防重放，离线伴签是可跨启动复用的固定诊断授权，不提供跨启动一次性票据。`python3 -B tools/smoke-treeq-wire.py --adjust --output out/adjust` 用临时密钥实靴两次，错节点签名保页，签名正确再由下一帧 P0 复查翻页。未授权普通 shell、任意控件或文本编辑。

**轮 05/12：SEM-A2 TextEdit v1（宿主合同 + 客机诊断时钟与输入格）**。`TE` + 版本 1 + 保留 0 + 非零 seq、node_id（各 u32 LE）+ 字节长 u16 LE + 1..128 B 无 NUL 的 UTF-8 全文，恰长，无隐式截断。复用查询会话水位，完整读树后才接受动作；32 B 应答回显域、序号，状态沿用 SignatureRequired=8，新增 NotEditable=9、TextTooLong=10，其余保留字节清零。Ed25519 64 B 伴签覆盖 ASCII `BerryTextEdit-v1:` + 当前页 u8 + 完整 TE 帧。`berry-guiproto/tests/sema2_te.rs` 以金向量对拍 `berry.sema2-te.v1`，不记录文本。仅会话内防重放，离线伴签可跨启动复用。

- **授权**：沿用上述生产诊断会话，`etc/tree-activate=2`、`etc/trust-pk`（32 B）、`etc/tree-text-edit.txt` 与 `etc/tree-text-edit.sig`（64 B）齐备且无搜索选择器才给时钟锚。每会话只选一个签名域，和 `etc/tree-adjust.sig` 冲突则退回只读。svcmgr 从只读 rootfs 选路，向 berryctl 传只读伴签 VMO；`BERRY_TREE_QUERY` 值 `2t` + 公钥十六进制仅授权时钟，原 `2` + 公钥仅授权翻页。模式 1 携完整文本夹具时专测拒绝，不给时钟锚。
- **执行与复查**：`berryctl tree-query 3 103 --text-edit auto <文本>` 在 seq=3 从完整 P0 选择唯一可见、未禁用、具 TE 位的时钟（显式 ID 也须一致）。seq=4 发送 TE + 伴签，launcher 验签后复核当前页、前台、真实时钟句柄与角色。仅限状态栏 `Text`，限 `STATUS_CLOCK_MAX`（16 B）、不含控制字符；经 `set_text` 更新并同步读屏标签，不改系统时间，正常时钟刷新可覆盖。seq=5 复查下一呈现帧同一节点，签名时钟会话从保留树 `Props::Text` 投影 P0，而非回显请求或复用读屏标签；成功须逐字节匹配目标且确有变化，拒绝须保持原值。串口只报元数据。
- **机检**：`python3 -B tools/smoke-treeq-wire.py --text-edit --output out/sema2-te` 每场使用独立临时盘，核验默认三轮零动作、模式 2 错节点签名拒绝、同一正确伴签在模式 1 拒绝及模式 2 成功。`berry.sema2-te.v2` 记录帧、节点、P0 比对和各日志 SHA-256；`python3 -B tools/test-treeq-wire.py` 检查伴签、回执顺序、身份与变异。此证据不是像素截图、通用文本输入或真实 `TextInputState` 控件的焦点/选区/输入法验收。

**轮 05/12：SEM-A2 应用列表搜索输入格**。沿用模式 2 的 TE 文件，另须 `etc/tree-search` 精确为单字节 `1`，正文 1..32 B，禁控制字符。缺锚、选择器错误、动作文件冲突均不回退到其他写权限。`2s` + 公钥十六进制只选搜索；伴签消息在上述 TE 消息前加 ASCII `berry.search.v1` 与一个 NUL，时钟签名不可代用。会话从应用列表页起步，复用 `search apps` 的 `ViewKind::Input`，不增加常驻桌面节点。

- `berryctl tree-query 3 103 --text-input auto <文本>` 在第 3 次查询选择唯一 `ROLE_TEXT` + Focus/TextEdit、可见且已聚焦的记录（P0 v1 无独立 Input 角色）。第 4 次请求复核签名、前台、当前页、句柄与输入焦点后经 `Ui::set_input_text` 写现役侧表；第 5 次查询从呈现后的 `Ui::text_input_state` 借用同一输入槽的值、光标与焦点，P0 逐字节复核，不读静态 `Props::Text`。退出应用列表后旧句柄失效。
- `python3 -B tools/smoke-treeq-wire.py --text-edit --search-node 0 --output out/sema2-input`：错节点伴签探号并验证空值保持，再签真实节点，验帧前进和输入值精确变化。仅验证真实单行输入与焦点保持；不改变固定过滤词表，不证明实时搜索、选区、输入法、像素或跨启动防重放。


## §4 文档治理

### 4.1 定稿基准保护（禁止重复调研或重投票）

73 件定稿基准以 [索引.md](索引.md) 在册标签与文档头块为准（核心：版本管理标准、命名与前缀规范、BerryOS命名体系、内核定名、多形态规范、BSP 契约、能力分级规范、能力模型、IPC、内存管理 v1.1、系统调用 ABI v1.0（v1 冻结 + abi.toml 单源）、调度器设计 v1.2、调度器白皮书、AI 调度、可观测性 v1.3、内核唤醒记账、安全与硬件隔离、文件系统 §3.1、FAT 原子性、存储布局与沙箱、更新与 OTA、驱动模型、shell 设计 v1.3、应用模型、AI 工程面、AI 同意面、跨形态 GUI 基座、GUI 合成与 SDK 终态 v2.0、液态玻璃 v2.0、刷新率体系、BerryDisplay-LTPO、BerryUIControl×5、BerryUI-Shell 组件包、显示与加速 v1.1、SDK-2 四件、API 治理章程、产品配置层、BCTS、SMP-S3/S4 冻结稿、X6 裁决书、策略服务用户指南 v1.2、调度彻底计划 v1.2、测试策略、基准与压力测试、验证/环境分歧账本、sim 设备通道 v1.1、PM 仿真 S2/S3、手表低功耗规范、TCP 栈/P6-A8/G-eco/4-6 出口/app-0 冻结五件）。实施轮只补实现记录与证据；改规范走独立版本与取代链。

### 4.2 过时文档淘汰（56 件，原地标记不删除）

| 淘汰链 | 件数 | 判据（头块 Status/Superseded-by 或十维整顿标记） |
|---|---|---|
| 液态玻璃 v2.0 取代链 | 25 | TriPlatformControls v1.0–v1.15 整链 16 + OpenHarmonyShell v1.0–v1.2 + AndroidImmersiveShell v1.3 + TransparentFloatingShell v1.4 + AppBarD3 + 桌面沉浸式 + iOS 视觉 v1.0 + BerryDesign-F3 |
| 模拟器链 | 6 | BerryMacEmulator GPU1 + GPU2 v1.0–v1.4（现行 GPU2-v1.5） |
| BerryBoot 旧版 | 3 | v1.0/v1.1/v1.2（现行 v1.3） |
| 观测/语义/API 参考链 | 3 | 可观测性 v1.2、SEMA1 v1.0、调度器 API 参考 v1.27 |
| 调点调度整链 | 3 | v1.1/v1.2/v1.3 十维整顿归档（吸收进调度器设计 v1.2/白皮书/能力分级规范） |
| 演示链 | 2 | BerryControls-D1、BerryDemo-D1（berrydemo/uitest 已删） |
| 十维整顿阶段快照 | 10 | GUI 框架地基路线 v1.20、GUI-3、GUI-8、BerrySession-P1、BerryUI-F2/F4/F5、berry 设备壳、设备平台验收清单、平台剩余缺口 |
| historical 三件 | 3 | 战略路线总规划、GUI 里程碑规划、兼容子系统设计 |
| 已裁冲突件 | 1 | 全局版本号治理方案 v1.0（superseded→版本管理标准） |

执行纪律：淘汰=原地保留文件与头块标记（历史可考），索引行改为「已被取代/历史归档」并指向继任；不批量删除、不重复计数；先改取代链入点，再退出现行区。

### 4.3 索引双向修复（本轮执行）

1. 断链：16 份被引用但未随仓迁移的文件（架构决策.md、阶段沿革.md、规则/14-版本管理.md、开发体验.md、unsafe台账.md、雷册-判例库.md、战役复盘-2026-10.md、战略裁决-2026-10-15.md、审查报告×2、Phase4/P6 收官盘点×2、挂账-C2c深坑件.md、并行开发轨道-v1.0.md、索引双源核对清单-v0.2.md）——链接降为纯文本并标注「未随仓迁移」，不造空文档。
2. 漏录：补录 虚拟机镜像与验收矩阵.md（验收矩阵·现行）与 x86-shell-data.md（数据档·现行）。
3. 十维标记回写：索引标签与文档头块 Status 冲突处以头块与十维整顿标记为准（如 GUI 框架地基路线 v1.20、BerryUI-F2/F4/F5、GUI-3/GUI-8、BerrySession-P1、berry 设备壳、设备平台验收清单、平台剩余缺口、调点调度三件、BerryDemo/BerryControls-D1 由现行改历史归档）。

## §5 命名与版本收口

- 命名：Berry Room 落点收至 berry-appwin/berry-sdk、BERRYDEMO 收至 APPDEMO、uitest 验收收至 gui8-smoke.py；历史引文留白名单；存量 ABI 不改名；新增面按命名规范审查。残留修一处：susface/Cargo.toml 字面 version 加例外注释或改 workspace 继承。
- 版本：以根 Cargo.toml 为系统版本单源（现 `0.2.1-beta.22`、API level 1）；里程碑升 minor、修复集升 patch、同线候选递增 beta.N、ABI 破坏独升 abi.toml level；扩 ver_inventory 对拍锁、uname、完整 banner 与生成 .berryver；正式发版走 §3 轮 11 闭环；发版前不得声称 1.0。公开状态另由 `tools/beta_status.py` 按提交查询。

### 实施记录：方向 6/7/10 共享像素帧租约（纯宿主）

按 [SharedPixels 帧租约](../user/berry-sdk/README.md#sharedpixels-帧租约)，帧线程在 `render/record` 期间取得的切片可由命令表持有。软件 `Queue::submit` 同步返回且 `DisplayList` 离开作用域（`drop`）后，才可在帧间重新生成像素；热替换也不得缩短此时界。`tools/sdk_gui_lease_contract.py --check` 核对实际签名、借用链和相机写入、录制、回放、送帧及释放顺序；`--selftest` 检验单线程模型与定向变异。回执 `berry.sdk-gui-lease.v1` 仅覆盖源码顺序和租约模型，不代表类型排他、别名问题已修复或已实测客机并发：`runtime_race=NOT_MEASURED`、`guest_confirmed=false`、`async_backend=NOT_PROVEN`。

### 实施记录：方向 7/8 台账与退役词治理（host-only）

- **L4 门面与生命周期台账**：berry-sdk（应用真依赖面——mkapp 脚手架与 SDK
  白名单所指）与 berry-ui 面共用 `tools/sdk_api.toml`，各按各的词表/属主执法。
  `tools/sdk_facade_ledger.py` 对 `berry_sdk::*` 根级再导出双向对账，并以
  `target_env = "musl"` 为门控显式盘点现有 `berry_sdk::lifecycle::*` 五口、
  `Lc*` 返回域/回调类型与状态容量/事件常量；GUI runtime 与 lifecycle L4 条目保持
  experimental，app/storage/time 无头 core 条目按 7.3/7.4 四件证据门分批升 stable，
  spec 钉 `user/berry-sdk/README.md`。lifecycle wildcard 不摊平成根级符号，
  `app_entry!` 只归 `tools/sdk_modules.toml` 的 macro compartment，不重复入
  root-item；主机目标不伪造 lifecycle syscalls，缺 gift/state VMO 时按库层
  `Absent`/`Fresh`/`0` 零义务语义记录。
- **同步工具非破坏性与 kind 合同**：`sdk_ledger.py --sync` 只重对齐
  `berry_ui::sdk::*` 门面，保留全部 48 个 `berry_sdk::*` L4 条目（含 14 个
  musl lifecycle 条目）；随后串行
  `--check`、`sdk_facade_ledger.py --check`、`api1_manifest.py --check`。
  UI 与 L4 条目均和源声明 kind 对拍，struct/enum/trait/fn/const 漂移拒绝，
  不能通过更新账本绕过；宿主自检分别覆盖 L4 retention、UI kind drift 与 L4
  kind drift。全程不升 stable、不改 API 行为。
- **Wire 元数据同源门**：`tools/wire_api.toml` 的 `[meta].protos` 与 `wire_ledger.py` 的 `PROTO_SOURCES` 现在按顺序、集合严格相等，`berry-semproto` 明确登记为 `user/berry-guiproto/src/tree_query.rs` 的逻辑协议源（不新增 Cargo crate）。`wire_ledger --selftest` 新增缺失/空/重复/额外/错类型/乱序等 metadata 负例，当前 13 腿全绿；不改变 84 个 op 或稳定性档，不把台账一致扩大为运行期协议行为证明。
- **api1 稳定性分布机检化**：api1-manifest.json summary 增

  「冻结面为空」从 grep 事实变成对账输出；selftest 第 7 腿钉分布重算。
- **SDK public module inventory 第三面**：`tools/sdk_modules.toml` 与 `tools/sdk_modules_ledger.py` 独立盘点 `berry-sdk` 源码的 10 个公开模块节点（含 `gui::session` 与无头 `time`）及宏。ledger 不 hardcode 文件清单：从 `lib.rs` 沿 `mod` 声明图遍历，先剥除 `//`、`/* */` 注释并屏蔽字符串（保留行号），从真实 `pub mod`、inline `pub use` body、紧邻 `cfg`、`#[path]` 外部目标（`name.rs`/`name/mod.rs` 二选一，缺失/歧义/循环/越界即红）和 `#[macro_export] macro_rules!` 推导 source inventory，计算嵌套 effective cfg，再与台账的 `public_path/kind/source/cfg/wiring` 顺序逐字对拍。可见性只约束模块行：私有/`pub(crate)` 模块不产生公开路径，但其可达源里的导出宏仍按根级宏入账（#325 复审复现的私有外置宏漏检自此关闭）；未被声明引用的文件不参与清单。source extra/missing、可见性、cfg/path/wiring/comment/macro drift、`cfg_attr` 修饰的模块或宏、外部文件缺失和 spec README 缺失均拒绝。`--selftest` 真实运行 37 个内存 fixture mutation（含私有/受限/嵌套/原始标识符模块导出宏、缺失/歧义/循环/越界目标、`cfg_attr` 导出，及原有 ledger/source 变异与不误报正例）。该面不写入 `sdk_api.toml`、不调用 `sdk_ledger --sync`、不重复根级 `berry_sdk::*` 符号台账；仅证明源码 public-module 清单一致，不证明目标 cfg 编译可达或运行时行为。
- **SDK 送帧与归还**（方向 7/10）：guifbd 和 vgpud 共用跳零令牌；SDK 只接受一次非零确认，回调和归还前先验相位。发送失败收回本地别名；发送后结果未知时禁止覆盖或再次提交。开窗和运行中共用 F8 `RETURN-ALL`：0..=2、随行数恰等、异常也逐柄关收；不把 buffer 编号当属主认证。宿主 Rust 测试执行生产解码与相位逻辑，`tools/test-sdk-present-release.py`（`berry.sdk-present-release.v1`）另检 musl 接线。仅此两种证据，不覆盖旧应用直连、客机故障注入或硬件。
- **WMD DrainForward 清场对账**（方向 7/10）：代发 `RELEASE_WAIT` 只在 `parse_release_rep` 成功且 `count == 随行句柄数` 时清闸；空表合法，坏帧、`ST_BUSY`、短帧、尾长错、计数失配和出参越界均逐柄关收并保留 `stale_release` 降级，不把任意回执冒充跨 owner 孤儿清空。`presarb` host 81/81，`guest_confirmed=false`；不改变 `RelayState::drain` 对真实陈旧应答的任意丢弃语义。
- **SharedPixels 类型级租约**（方向 7/10 接续 #327）：owner 改为独占 `&'static mut [u32]`＋`PhantomData<*mut ()>`（非 `Send/Sync`），删 `AtomicPtr` 与 unsafe `Send/Sync`/读写；`regen(&mut self)` 由借用检查阻止读租约存活期改写与重入。新增 `Ui::render_text_frame_with_icons` 帧级供件入口，camera 移除 `OnceLock` 全局供件、每帧借用 `CamSource`，命令表与 encoder 同寿命。`berry.sdk-gui-lease.v1` 源合同同步（59 变异全拒）；SDK 54/54、berry-ui 635/635 host。仅类型与 host 证据，`runtime_race=NOT_MEASURED`、`guest_confirmed=false`。
- **工具退役词零残留**：gui_guard 新腿扫 tools/ 在役面（豁免两个治理件
  自身）；修复 product-e2e.py / desktop-calib.py / make_desktop_disk.py
  整族漏改——布局夹具 app 名 BERRYDEMO→APPDEMO（对齐 layout_io canonical
  emit，真 bug）；现行发射点照实改（app APPDEMO up / appdemo: first
  frame）；富控件导航族标记（page/switch/badge）现行客机无发射者，保
  测量点结构、头注声明待后继件——工具未接 CI/justfile，不虚报可绿。

## §6 交付纪律（既有门禁不动）

- 每轮：本地 `just check`（含 writable-globals/abi-check）→ PR → public-ci 三 job（ARM64/x86_64/supply-chain）+ host-tests 全绿 → 串行 squash 合入 main → 主线复核。
- 磁盘纪律：任何产物（构建/日志/临时盘）完成或中断即清理；调试目录不留宿主。
- 诚实边界：不声称未经证据的能力（实机功耗、厂商 VM 前台、公网发布、通用装载器）；实验盘/预览盘/产品盘三档身份不混。


### WindowStateMigration public API 不变量封装（host contract）
SDK 公开迁移状态的 `window_id`、`last_serial`、`state`、`content_rows` 已封装为私有字段，仅提供只读 accessor；`apply` 的窗口/序号单调合同保持不变。`tools/test-window-migration-invariants.py` 以 `berry.sdk-window-invariants.v1` 机检字段私有、accessor 完整和 8 个变异拒绝。范围是 SDK host/source contract；客机运行时隔离仍 NOT_PROVEN。
