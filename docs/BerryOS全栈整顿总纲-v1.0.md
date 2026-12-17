# BerryOS 全栈整顿总纲

- Type: standard
- Status: current
- Version: 1.0.0
- Date: 2026-12-15
- Scope: 十二方向对齐结论、五项硬裁决、实施轮次、文档治理（定稿基准保护 + 过时淘汰 + 索引修复）、命名与版本收口、交付纪律
- 上游基准: [路线图-v1.2.md](路线图-v1.2.md)（现行）、[版本管理标准v1.0.md](版本管理标准v1.0.md)（1.4.0）、[命名与前缀规范-v1.1.md](命名与前缀规范-v1.1.md)、[BerryOS命名体系-v1.1.md](BerryOS命名体系-v1.1.md)、[多形态产品与板级组合规范-v1.0.md](多形态产品与板级组合规范-v1.0.md)、[BSP与板级平台契约标准-v1.0.md](BSP与板级平台契约标准-v1.0.md)、[能力分级与弹性伸缩架构规范-v1.0.md](能力分级与弹性伸缩架构规范-v1.0.md)、[存储布局与沙箱设计-v1.0.md](存储布局与沙箱设计-v1.0.md)、[AI工程面设计-v1.0.md](AI工程面设计-v1.0.md)
- 结论方式: 七路只读调研（文档 206 件逐件 + 代码十二方向 + 门禁 + 六维 + 版本发布 + 测试基建 + 综合）对齐仓库现行标准与代码实况后一次裁决；已定稿规范不重复调研、不重投票

## §1 对齐结论（十二方向实况）

| 方向 | 实况 | 关键证据 |
|---|---|---|
| 1 五形态正交 | 有码：form 词表（server-headless/watch/phone/tablet/desktop）与 tier 档位在产品配置层正交派生 | products/*/product.toml、tools/rootfs_variant.py、justfile `image-product` |
| 2 六维能力 | 有码但未贯通：电源频率帽已跨侧接通；CPU×GPU 两侧独立计算无实测画像交换；调度/内存偏内核、屏幕/特效偏用户态；tier 阈值占位 | tierface、kernel/src/syscall.rs、user/bins/berry-power、berry-gfx/caps.rs |
| 3 骁龙真机与 Vendor HAL | 契约建模层齐备，自评 L1_ASSEMBLABLE：无实机刷写证据，Vendor HAL（Adreno/Audio/Camera/Modem/PIL）零实施 | soc/qcom-sdm660、tools/boards/qcom-sdm660-r11s.toml、boards/*/RECOVERY.md |
| 4 无头 Shell + 可插拔桌面 | 无头 bsh 成熟（x86 换窗执行已合入 #195）；DesktopEnvOverlay 协议在 svcctl 但无客机消费者 | user/bins/bsh、user/berry-svcctl/src/lib.rs:270 |
| 5 AI 测试调试 | host 侧语义五命令闭环（tree/snapshot/stable/tap/fixture）；客机语义采集仅 GUI8 哨兵；断点只有解码件无 kgdb-stub | tools/berry/src/semantic_*.rs、trapface/src/debug.rs |
| 6 热重载 | 协议+门控先行：authorize_reload/W^X 禁令、mkbui 三档门；运行时换码本体与推送通道未实装 | user/berry-svcctl、tools/mkbui.py:91 |
| 7 SDK/API v1 | 脚手架+台账+治理齐备；多数 API 条目仍 experimental，冻结成 v1 的面有限 | tools/sdk_api.toml、tools/api1_manifest.py、user/berry-sdk |
| 8 berry- 命名统一 | 基本完成：53 workspace 成员全 berry-*；例外全在规范白名单；berry-room/berry-nshfont 已退役并被守卫拦截 | Cargo.toml、tools/gui_guard.py:50 |
| 9 应用拦截防旁路 | 三层有码（mkapp 白名单+gui_guard 裸 syscall 拒、svcmgr 验签装载、内核句柄只收紧）；默认未签名构建装载期不设防为 dev 取舍 | tools/mkapp/src/gate.rs、user/bins/svcmgr admission.rs、kernel/src/handle.rs |
| 10 应用沙箱 | 能力沙箱有码（FsGrant::Sandbox 独立只读零页）；四棵树/零分区仅文档 | kernel/src/handle.rs、docs/存储布局与沙箱设计-v1.0.md |
| 11 版本号管理 | 单源+对拍链成熟（root 0.2.1-beta.12/level 1）；公开闭环见 §3 轮 11（草稿核验与人工公开分离） | Cargo.toml:59、tools/ver_inventory.py、release.yml |
| 12 多平台镜像 | aarch64 四族 raw .img + 多 VM 格式导出齐；x86_64 仅实验/诊断盘；下载中心本地脚本无公网发布实证 | tools/export_vm_images.sh、tools/release_assets.py |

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
| 01 文档与门禁先行 | P0 | 本总纲落库 + 索引双向修复（断链/漏录/十维标记回写）；后续建 `tools/docs-audit.py` 接入 host-tests 校验基准指纹、索引覆盖与取代链，变异样本必须失败 | docs/、tools/ |
| 02 x86 从单例到清单装载 | P0 | 换窗执行由钉死单子升级为按清单装载与退出回收；`tools/test-x86-multiapp.py` 验三种程序乱序重启与越界失败；旧单例降为夹具记录 | arch/x86_64/、user/、tools/ |
| 03 四棵树与能力沙箱 | P0 | 按归属实现 /sys /apps /user /tmp；`tools/smoke-tree-layout.py` 验跨应用拒写、掉电恢复、重启清 tmp、user 字节不变 | fs/、user/bins/svcmgr/、tools/ |
| 04 六维实测闭环 | P0 | 同代 HardwareCaps 与 RuntimePressure 分发六端并收执行回执；`tools/smoke-tier-loop.py` 验降档与滞回恢复 | tierface/、kernel/、drivers/、user/ |
| 05 在线语义与执行取证 | P1 | play 固定等待换事件断言；点击后新帧+客机状态+像素三面取证；重放/缺帧/仅发送成功均判红 | tools/berry/、user/bins/berry-launcher/ |
| 06 手表与平板成品化 | P1 | 独立 watch-shell（预算内）与 tablet 装配（宽窄切换保状态）；`tools/smoke-forms.py` 验堆峰值与熄屏唤醒 | products/、profiles/、user/（首片：形态预算/装配门；GUI 事件协议与 guifbd 可观测度量已落；本片新增 `berry-sdk::WindowStateMigration` 纯函数，按 Configure vp + DisplayMetrics 仅重投影布局，稳定业务键/焦点/筛选/分页保持，拒重复/乱序/错窗/非法输入；未接 launcher 运行期重排或真实 tablet 产品） |
| 07 桌面可逆装卸 | P1 | DesktopEnvOverlay 接入客机；`tools/product-e2e.py` 验无头启动、插拔两轮、引用归零、失败回退 | user/berry-svcctl/、user/bins/svcmgr/（首片已落：OP_DESKTOP_PLUG 客机 serve + berryctl desktop 客户端 + 状态机真值面；两轮插拔/引用归零负例的靴级机检=smoke-desktop-plug.py 驱动件〔宿主慢靴环境待定〕；运行期四链拉起与失败整组回退=后续片） |
| 08 数据热更与服务重启 | P1 | 客机视图换代 + 服务受控重启两条独立验收链；`tools/smoke-reload.py` 验新帧、旧状态恢复、权限不增、生产拒入 | user/berry-svcctl/、user/bins/svcmgr/、tools/berry/（首片：`tools/smoke-reload-selftest.py` 双靴验 `reload-selftest` 缺席静默、在位只读自检 BUI 校验、授权路由、桌面局部状态机及 Stop/Restart 编解码；不触发服务操作，不代表已实现生产文件监听、运行时 BUI 双树或 `.bap` 原地换载） |
| 09 断点到客机调试 | P2 | kgdb-stub/debugserver 接 trapface 停止帧与 berry-rspproto；`tools/smoke-debug.py` 验断点/单步/继续/断连恢复/生产入口缺席 | trapface/、kernel/、user/berry-rspproto/（首片：`tools/smoke-debug.py` 同核验缺键静默、UART0 断点/单步/继续、半包断连恢复、生产 `noktest` 即使带键也无入口。仅 ktest + `debug-stub` 文件值 `1`；行协议为 hex(从 0 递增的 u8 序号 ‖ RSP 请求帧或应答载荷 ‖ 大端 CRC16/CCITT-FALSE)。请求 `Z0,1004,4`、`z0,1004,4`、`?`、`s`、`c`、`D`；回 `DEBUG reply ` 前缀及封装的 OK、104B DSTP 或 W03，坏帧回 `DEBUG rejected` 且不推进。仅两步内建解释目标，停止帧为模型值，非通用 GDB 服务、真实 CPU 单步或寄存器/内存读写） |
| 12 语义闭环（续片） | P1 | `berry semloop` 单命令闭环：SEMTREE 在线树解析→锚对拍（在线树为准、离线期望五面核、漂移拒发）→ control tap（如实记 coordinate-rfb）→ 三面取证验证；动作面纯函数（四动作位判定+测试身份只放行 activate）。离线 14 腿矩阵（绿/树解析红/锚漂移红/四分型红）；执行仍是坐标层非客机 node_id 派发 | tools/berry/、user/berry-ui/ |
| 12 语义闭环（三片） | P1 | 客机 node_id 语义派发首片：宿主 `berry semdispatch` 经**正常输入链**（control text → RFB 键 → on_key 收敛点）注入哨兵 `SEMDISPATCH <node_id>\n`；客机在 smoke 门内重组哨兵、在**当前活树**校验 Activate/可见/未禁用/几何命中（侧表同序取 NodeId——smoke_semantic_target 同款纪律）、走与真实点击同一 dispatch_desktop_click 路径，打 `launcher: SEMDISPATCH <node> ok` 或分型拒绝行（node-absent/not-activate/not-visible/disabled/geometry-mismatch）。宿主三面取证（新鲜回执行+marker+取帧+像素差）+ 客机拒绝透传红。离线 10 腿矩阵全绿（确认/客机拒绝×3/坏 verdict/sent-only/重放/缺帧/像素不变/marker 缺席）；客机可达谓词已加固为 `smoke && !prod_form`：生产形误带 GUI8.SMK 也不重组、不输出、不吞哨兵，普通输入保持原路；离线 GUI8 self-test 覆盖 smoke 正例与生产组合注入。生产按需查询 API 与非 Activate 动作派发为后续片 | user/bins/berry-launcher/、tools/berry/ |
| 10 骁龙实机逐级取证 | P2 | 首个 Vendor HAL 先过 release_lock+board_check；`tools/check-board-evidence.py` 核实机串口、恢复与外设记录；L1→L2 按证据晋级 | soc/、boards/、drivers/、products/ |
| 11 发布与下载闭环 | P1 | 同 SHA 主线四作业通过设为打标前置；attach 仅写草稿、四族摘要一致后公开；发布事件刷新 Pages 并回读版本 | .github/workflows/、tools/（`ver_inventory.py --expect-beta-tag TAG --require-mainline-jobs` 打标前查主线，attach 复查并按草稿 ID 补缺、回验 16 件；维护者公开预发布后由主线刷新 Pages，回读 release.json 与首页摘要。旧标签不回写，流程见 CONTRIBUTING.md） |
| 12 语义闭环（AI 全自动） | P1 | 客机全树在线 API + 动作面扩列 + 帧级验证；AI 代理可「读树→选节点→执行→验证」 | tools/berry/、user/berry-ui/、gui 链（首片：launcher 在哨兵门内 Done 态样本与 SEMFRAME/SEMTARGET 同一次 dump、同一呈现帧追加**全树**回执——`launcher: SEMTREE <i> <hex104>` 逐条 + `SEMTREE end n=<条目> p=<帧号>` 帧界；gui8-smoke `--semantic-frames` 腿增 SEMTREE 面：end 恰一、n 与行数一致且 ∈[30,40]、逐条 P0 解码（node 唯一/几何在屏/label UTF-8）、至少一条 Activate+可见、SEMTARGET 记录恰在集合中（同帧同树一致性）；自检 10 腿反例（缺席/n 漂移/end 重复/帧号/出帽/无 Activate/重复 node/目标不在集合/晚到/截断）全红在点上；常态（无哨兵）零打印零漂移。动作面扩列与帧级执行验证闭环为后续片） |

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
- 版本：以根 Cargo.toml 为系统版本单源（现 0.2.1-beta.12、API level 1）；里程碑升 minor、修复集升 patch、同线候选递增 beta.N、ABI 破坏独升 abi.toml level；扩 ver_inventory 对拍锁、uname、完整 banner 与生成 .berryver；正式发版走 §3 轮 11 闭环；发版前不得声称 1.0。



> 轮06协议/状态机首片（2026-12-18）：`berry-guiproto` 新增严格小端 `WM_EVT_CONFIGURE=0x97`（22B）与 `WM_EVT_DISPLAY_METRICS=0x98`（11B）codec，并统一 `WmEvt` 解析入口；`Arbiter::on_physical_wake` 将 POWER_OFF→NORMAL 与物理唤醒分离，软件 NORMAL 不自动 Resume。仅纯库与测试，尚未接 guifbd 实际事件、watch-shell、tablet 运行期重排或真实硬件唤醒。

- 每轮：本地 `just check`（含 writable-globals/abi-check）→ PR → public-ci 三 job（ARM64/x86_64/supply-chain）+ host-tests 全绿 → 串行 squash 合入 main → 主线复核。
- 磁盘纪律：任何产物（构建/日志/临时盘）完成或中断即清理；调试目录不留宿主。
- 诚实边界：不声称未经证据的能力（实机功耗、厂商 VM 前台、公网发布、通用装载器）；实验盘/预览盘/产品盘三档身份不混。
