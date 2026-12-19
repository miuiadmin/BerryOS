# BerryOS 工具说明

### watch 壳静态契约

`just build-watch-bsh` 只构建手表版 `bsh`，`just build-user-watch` 打包时只把 `bin/bsh` 换成 `user/cargo-target/watch/aarch64-unknown-linux-musl/release/bsh`。普通版默认转发 `berry-libc/heap-4m`（4 MiB）；手表版须同时传 `--no-default-features --features watch-small`（1 MiB）。空 feature 本身不抵消默认特性。

`python3 -B tools/test-watch-shell.py --strict`（默认同样严格）从 TOML、分配器、构建参数与派生清单核对两档，回执 `berry.watch-shell-contract.v2` 要求 `heap_budget_gap=false`。`--self-test` 覆盖装配、壳入口、电源及堆档漂移。`smoke-forms.py` 另对拍两份 cpio 内壳与对应 ELF 摘要。穿戴档通过 `dynamic-heap-off` 关闭动态扩堆；`berry.forms.v1` 记录 watch bsh 自验探测 hexyl 后、停驻前的 `heap_peak_bytes`、`dynamic_heap_bytes` 和 `runtime_cap`。普通档不输出 WATCHHEAP；生产交互路径跳过自验，未测其峰值。OFF 0 Hz 只描述软件 vblank，不证明整机停轮询或续航。

### 桌面装卸证据边界（#202）

`python3 -B tools/test-desktop-boundary.py` 用合成日志调用冒烟判据，并对照 watch、服务器派生清单与总纲。无需镜像或 QEMU。`smoke-desktop-plug.py` 的 `berry.desktop-plug.v1` 仅验证 `gui=false` 下的客机协议模型：`assets=3` 表示三项模型资产，`mask=0x00`；`st=6` 是持引用拒收，不是失败回退。回执固定 `runtime_chain=false`、`assets_semantics=protocol-model-only`、`rollback=deferred`。清单往返与模型插拔均不证明 rootfs 在线变更、四个服务启停或资源回收。

轮 07 运行期首片：`python3 -B tools/smoke-desktop-rt.py --output out/desktop-rt`（先 `just build build-boot`，按脚本头注编译 `mkimage`）。`berry.desktop-rt.v1` 的 `runtime_chain=true` **仅限 `etc/desktop-rt` 非生产 EFI 自检窗**。TCG 实测：一次模型 install，初始四个 CHILD 在席且模型未置运行位时卸载被拒（`st=6`）；两轮停 launcher→wmd→inputd→guifbd、逆序重启，TERM 各 4 条。status 是模型与 CHILD 并集，停后 `assets=3` 保留；另验四进程未终止、服务启动输出、WM 订阅、FRAME_SOURCE 复用与监督帽未消耗。该相不代表稳态控制通道、首帧可用、在线换装或失败回退。
该相不代表稳态控制通道、首帧可用、在线换装或失败回退。

稳态真接线（2026-12-19）：`etc/desktop-steady` 哨兵门内 svcmgr 建持久 svcctl 通道（服务端入 static、稳态 wait_many 排 READABLE 位、每圈 `desktop_steady_serve` 消费一帧——复用 #230 自检窗四链启停动作体）；berryctl 新增 `desktop-steady` 驱动形态（收敛 3s 后 status→stop→start→status 四轮、轮间 2s）。`tools/smoke-desktop-steady.py`（`berry.desktop-steady.v2`，`steady_state: true` **仅限 etc/desktop-steady 哨兵门内**）——本机 TCG 环境阻断（fresh-vars 时序漂移致走查段不达 steady 面；rt 靴同形复现=既有环境面）以 CI 为判。常态（无哨兵）零新行零漂移（`test-desktop-steady-boundary.py` v2 六变异钉死：哨兵门摘除/wait 位摘除/每圈消费摘除/短路摘除/arm 调用摘除/对拍摘除全红）。

轮 08 受控重启（2026-12-19）：`python3 -B tools/smoke-svcctl-reload.py --output out/svcctl-reload`（EFI 靴同 desktop-steady 形；本机 TCG 阻断即回执记 env_blocked、CI 为判）。`etc/svcctl-reload` 哨兵门内 svcmgr 建持久 svcctl 通道 + 稳态 wait 位，每圈 `svcctl_reload_serve` 消费一帧 `Restart{slot:"gui-wmd"}`：受控停（不烧监督死亡帽、非死亡面行）→ `wmd_respawn`（监督装配体）→ RestartState 状态机接真值（观测构造 ReadyDiag）→ Healthy 回 ST_OK。`berry.svcctl-reload.v1` 记事务链（stop→respawn→stranded→ok 按序，TCG 实靴 PASS）与事务后缺陷（活 GUI app 于 stranded wm 通道 D-abort——自愈证伪，客户端迁移后续片）。诚实边界：既有镜像的重启，非 RustStaticElf 换码本体、非 BUI 视图换代。`#233 稳态双 recv 丢首帧缺陷本片修正`（desktop_steady_serve 直喂分派面）。

轮 08 BUI 装载换代首片（2026-12-19）：数据盘根 `BUI.HOT`（BUI1 严格 TLV，恰一个纯文本节点）经 berry-svcctl `parse_bui_clock_override` 单源解析，launcher 在 `desktop::build` 前覆盖状态栏时钟建树输入——恰一行 `launcher: BUISWAP gen=1 ok`；坏帧（截断/尾随/坏魔数/禁用标签/多文本/空文本）一律保旧树零输出。`tools/test-bui-load-swap.py` 六变异契约锁（键摘除/单源绕过/标记摘除/标记重复/标记移进帧循环/解析器隐藏）。诚实边界：装载换代非运行期热替换；仅覆盖状态栏时钟文本一个节点面。

轮 08 域收口（2026-12-19，#234 D-abort 缺陷修复路线 A）：受控 wmd 重启事务扩为 **wmd 域重启**——`reload: domain` 分界后先有序停 wm 客户端域（活 app 全 park + DETACH、launcher 停 + DETACH——wmd 存活时发），再 wmd 停启（`wmd_respawn(stranded=false)`——域内零孤儿端点）+ `launcher_respawn`（新端点重连）。稳定性窗（--stability 秒，默认 12s TCG）事务后零 `=== EXCEPTION`/零 `wmd died` = #234 缺陷关闭的验收面；`wmd stranded cli` 行必须缺席。TCG 实靴 PASS（事务链 domain→stop→respawn→ok、launcher 重装新端点、窗内零缺陷；本轮靴事务时 app 表空——park 腿结构性在位但未被活件行使，如实记回执 apps_note）。活 app 不自动恢复（桌面重装非无缝）；活客户端**迁移**（不杀换端点）= 路线 B 后续片。


稳态通道阻断证据（2026-12-19 裁定）：`python3 -B tools/test-desktop-steady-boundary.py` 机器钉死「desktop serve 仅 boot 自检窗可达、稳态 `supervise()` 的 wait_many 集零 desktop 端点」。接稳态需新增持久 svcctl gift + wait_many 预算 + 生命周期交接，裁定为后续片；`--self-test` 四变异（serve 泄漏/状态泄漏/端点注入/对拍摘除）全拒。`test-desktop-boundary.py` 的 `reject_claims` 同步拒收任何把稳态面写成已就绪/已完成/已验证的宣称（含 steady_state 字面真值与稳态 serve 措辞）。

### 文档审计三面（docs-audit）

`python3 -B tools/docs-audit.py --check` 只读核对定稿基准、索引覆盖、取代链，输出 `berry.docs-audit.v1`。定稿基准全量钉板 **73/73**：总纲 §4.1 摘要 49 项按 `CORE_SETTLED` 展开 62 件；核心以外，排除总纲自身和非现行件，按索引首标签「定稿」取 8 件，另取索引为现行且头块同时有 `Type: standard`、`Status: current` 的 3 件，与 `EXPLICIT_SETTLED` 的 11 个文件名逐一对账。仅标「现行」不算定稿。增删或取代基准时须同步总纲声明、脚本映射与显式枚举、索引和头块，更新自检的来源计数；等量替换也会核对成员。

索引首列按完整相对路径登记，漏录和幽灵登记均报错；头块已归档或被取代，索引须同步。索引归档但头块无标记时，仅放行 §4.2 淘汰账内文件（共 56 件）。`python3 -B tools/docs-audit.py --self-test` 在真实基线上运行 14 个内存变异，覆盖原有五项及显式表缺件、幽灵件、重复与等量替换、标签/头块变化、总纲件数和族声明漂移；不构建、不复制 `docs/`。

### SDK L4 门面对账（sdk_facade_ledger）

`python3 -B tools/sdk_facade_ledger.py --check` 把 `tools/sdk_api.toml` 的
`berry_sdk::*` 条目与 `user/berry-sdk/src/lib.rs` 根级再导出做双向 100%
对账（缺席=missing、多出=stale、模块漂移=红）：此前 L4 门面零台账（171
项全是 `berry_ui::sdk::*`），而应用真依赖面就是 berry-sdk（mkapp 脚手架
与 SDK 白名单所指）。L4 面全部 experimental、owner=berry-sdk、spec 钉
`user/berry-sdk/README.md`——与 berry-ui 面共用账本、各按各的词表执法
（`sdk_ledger.py --check` 同时校验双面防串面错账）。`--selftest` 3 腿
（提取形三形+pub mod 不计/恰等对账/拒面族：owner/稳定性/模块/kind/重复/
零条目）。

### api1 稳定性分布（api1_manifest）

`docs/api1-manifest.json` summary 新增 `sdk_stable/sdk_experimental/
sdk_frozen/sdk_deprecated` 四计数——「冻结面为空」「实验面 95 项（65
berry-ui shell + 30 berry-sdk L4）」从 grep 事实变成对账输出，任一条目
改档位即 `--check` 红。selftest 第 7 腿断言分布重算与真仓分布自洽
（四档之和 == sdk_items、frozen==0）。

### 工具退役词零残留（gui_guard 新腿）

`tools/` 在役面（.py/.sh/.toml，豁免 gui_guard.py 与 docs-audit.py 两个
治理件自身）不得出现 berrydemo/uitest/berry-room/berry-nshfont——
product-e2e.py / desktop-calib.py / make_desktop_disk.py 曾整族漏改
（等待已物理删除件的标记，永不绿）：make_desktop_disk 布局夹具 app 名
改 APPDEMO（对齐 layout_io canonical emit——真 bug 修复），两个 e2e 工具
的现行发射点照实改（`app APPDEMO up` / `appdemo: first frame`），富控件
导航族标记（page/switch/badge）现行客机无发射者，保测量点结构并头注声明
待后继件。自检注入退役词必红。
