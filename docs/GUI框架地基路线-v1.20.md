# GUI 框架地基路线

> 【历史归档·2026-12-09 十维整顿标记】GUI 地基阶段执行序历史文档；现行全栈架构与实施路线以 [跨形态GUI与窗口输入基座标准](跨形态GUI与窗口输入基座标准-v1.0.md) 与 [能力分级与弹性伸缩架构规范](能力分级与弹性伸缩架构规范-v1.0.md) 为准。

> 版本：**1.22**｜2026-12-03
>
> **归档说明**：本页记录 2026-12-03 当时的执行顺序，不再规定现役导入或授权。下文 Berry Room、`berry-room` 和 Room 均为历史称谓，旧阶段的完成标记不作为现行 API 或服务可用性证据。现行执行清单见[路线图](路线图-v1.2.md)，命名迁移见[命名体系](BerryOS命名体系-v1.1.md)。
>
> 新应用使用 `berry-sdk`：GUI 开启 `ui`，在 musl 应用经 `Gui` 进入会话，布局与控件使用 `berry_sdk::ui`；无头应用禁用默认特性。`berry-appwin` 承接底层建窗，既有应用的兼容入口不向新应用开放额外能力。旧 `berry-room`、`berry-nshfont`、`guest-font-vmo` 不再是依赖选项。应用 Cargo 声明须同时校验依赖键和显式 `package` 真名；构建、开发和目标条件表也受约束，不能借改名恢复旧入口。验证用 `python3 tools/gui_guard.py --self-test` 和 `python3 tools/gui_guard.py`。静态表检查不代表运行时授权。

## §0 裁决与问题

2026-11-08 用户裁决：**GUI 必须从底层开始建设**。先把常用 UI 框架、运行宿主、主题、布局、组件和测试地基建好；不允许在少量普通系统样例上继续自上而下堆“每个 app 手写一套像素绘制”的皮毛。

已完成的真实系统底座继续保留：

```text
APP_SPAWN 与能力交付
WM session / 窗口所有权 / surface 所有权
owner-local 输入路由
composition VMO / frame lifecycle
进程死亡清理
```

需要停止的路线是：

```text
Browser / Settings / Files / Photos / Contacts 各自维护 WM client
各自映射 frame VMO 与字体 VMO
各自 fill/text/circle
各自计算布局、样式和控件状态
```

这五个 Native Shell 是迁移前的兼容基线，不是继续扩展的实现模板。

## §1 历史目标分层（非现行依赖指南）

目标依赖方向固定为自上而下依赖、自下而上建设：

```text
普通 App：业务状态、数据读取、页面语义
 ↓
berry-ui：描述式 UI / 状态失效 / 布局 / 主题 / 组件
 ↓
berry-room：Berry Room 应用运行室（WM、窗口、frame、输入、生命周期）
 ↓
berry-gfx：纯光栅与字形绘制
 ↓
gui-wmd / guifbd / gui-inputd：窗口、呈现、输入服务

专业 App shell：BerryUI 面板/命令/属性/主题
 ↓
CanvasSurface / app document renderer
 ↓
berry-room surface / berry-gfx

游戏或实时 App：自有 engine renderer 与游戏内 UI
 ↓
Berry Room immersive surface
 ↓
Berry Session composition
```

禁止反向依赖：

```text
berry-gfx 不认识 app、窗口、主题或业务
berry-ui 不收发 WM RPC，不映射 VMO
berry-room 不定义业务页面
App 不直接操作 channel、WM RPC、VMO、stride 或全局屏写；
普通 BerryUI app 不手写像素。专业/游戏 renderer 只能写 Berry Room 授权的
CanvasSurface / immersive surface。
```

### 分层职责

| 层 | 职责 | 禁止事项 |
|---|---|---|
| `berry-gfx` | 纯绘制：矩形、圆角、圆、字形、图像、混合、显示列表 | 不处理 WM、输入、布局、主题或业务状态 |
| `berry-ui` | 保留树、状态失效、布局、命中测试、主题 token、组件、页面模型 | 不直接调用 syscall，不持有 WM endpoint，不写 app 业务 |
| `berry-room` | APP env 解析、WM 连接、字体供给、窗口与 frame VMO、输入循环、frame callback、销毁生命周期 | 不绘制业务 UI，不定义控件样式 |
| Berry Session 服务（gui-wmd/guifbd/gui-inputd） | 窗口/呈现/输入所有权与仲裁 | 不为了某个 app 特判；控件与布局不是 OS 契约 |
| 普通 App | 状态、业务数据、页面描述、消息处理 | 不手写像素、不手写 WM RPC、不复制主题常量 |
| 专业/游戏 renderer | 文档画布、世界渲染、引擎内 UI | 只写 Berry Room 授权 surface；不私接 WM/VMO/stride/全局屏写，不绕过输入、IME、a11y、帧率契约 |

`berry-nshfont` 曾是五个迁移前 Native Shell 的临时客户端/基元集合。字形 VMO 映射已归 `berry-room`；绘制基元归 `berry-gfx`、文本与控件消费归 `berry-ui`。F9 已删除该 crate，并以 `tools/gui_guard.py` 禁止回潮，不得形成第三套 UI 框架。

### 多形态 UI 契约

BerryUI 是默认声明式工具包，不是特权或强制渲染器。三条合法路径：

```text
普通应用：BerryUI 组件集
专业应用：BerryUI 外壳 + CanvasSurface + 应用文档渲染器
游戏/实时应用：immersive surface + 应用/引擎自有 renderer
```

所有路径都必须经过 Berry Room 获得 surface/input 能力，并遵守 Berry Session 的窗口、焦点、输入、IME、无障碍、帧率、DPI/安全区、系统层序与进程清理契约。游戏和专业 canvas 可以绕过 BerryUI 控件，但不能直写屏、绕过焦点或私自持有系统资源。

## §2 地基优先里程碑

每个里程碑有出口门；上一门未过，不得开下一门。唯一例外是修复当前镜像的阻断性缺陷，且修复不得新增 app 私有 UI 框架。

| 里程碑 | 交付 | 出口门 |
|---|---|---|
| **F0 路线冻结** | 本路线 + `规则/17-GUI与UI框架.md` | GUI 工作按本表排刀；Camera/MMS 等新 app 停止扩张 |
| **F1 Berry Room 宿主** | `berry-room`：抽取五个 Native Shell 重复的 WM、frame、字体、输入、销毁生命周期 | 一个不写像素的 host probe 完成窗口、帧、输入、销毁全链；现有五 app 仍可运行 |
| **F2 UI core 夯实** | 盘点并补齐 `berry-ui` 保留树、布局、状态失效、命中测试、文本测量与 dirty 语义 | host 单测 + 离屏 golden + 布局 dump + hit-test dump 全绿；冻结 SDK 侧最小接口 |
| **F3 主题与基元** | 主题 token、排版、间距、圆角、阴影、颜色、按压/禁用/选中态；`berry-gfx` 基件单源化 | 同一描述在 800×600 与 1080×1920 得到正确布局；禁止 app 硬编码视觉常量 |
| **F4 组件第一版** | Scaffold、AppBar、Card、Column、Row、Text、Icon、Button、ListItem、Switch、Divider、Scroll、EmptyState | 每组件有布局、状态、hit-test 与离屏视觉测试 |
| **F5 UI 系统验收 app** | `uitest` 覆盖组件、主题、滚动、状态与返回栈 | 新 GUI 冒烟关卡同时验证标记、帧、截图像素、布局 dump 与输入命中 |
| **P0 UI 形态与 Surface Mode 协议** | Surface role/mode、safe area、scale factor、input class、IME composition、a11y sidecar、canvas/immersive escape hatch 的协议词表与 host 编解码测试 | 一个系统契约承载普通/专业/游戏三路径；BerryUI 无特权；自绘路径仍不能直写屏或绕过焦点/输入/无障碍/帧率契约；P0 未过不得开 F6 |
| **F6 Settings 迁移** | Settings 改为 `berry-room + berry-ui` | 源码不再出现 WM RPC、VMO 映射或像素绘制；真实状态切换与重绘行为不回退 |
| **F7 Files/Contacts 迁移** | 列表/详情/收藏/文件读取迁到 UI SDK | READDIR/STAT/GET 真链保留；UI 与数据边界清晰 |
| **F8 Photos/Browser 迁移** | 图像网格、查看页、URL pill、诚实状态页迁移 | 5000B 图像与 owner-local 输入真链保留 |
| **F9 收口与守卫（已落地）** | 删除迁移期重复客户端，静态守卫入 CI | 已迁移普通 Native Shell app 无直接 syscall/WM/VMO/stride/像素绘制；专业或游戏 renderer 的像素算法只能出现在 P0 授权 CanvasSurface/immersive surface 之后；rootfs 在帽内；文档与 SDK 示例同步 |
| **C1 嵌套视口裁剪（已落地）** | BerryGFX `PushClip/PopClip` + BerryUI 结构性 `Clip` kind，ScrollView/Swipe 迁移 | 嵌套/兄弟溢出像素零泄漏；滚出视口子树不可命中；AST add-only 且旧流零漂；damage 只保持安全超集或收紧到 Clip 链；普通 app 不得直录 gfx Clip 命令 |
| **P1 Surface Mode 生产接线（已落地）** | manifest escape capability + svcmgr per-boot seed + Berry Room 0x67/buffer 借用 + gui-wmd 服务分发 | Canvas/Immersive 只能经 per-boot seed 授权与 Berry Room 获得；普通 APP escape 恒拒；P1 时点 Keyboard/Gamepad/IME Host 恒拒（P2 起 Keyboard 真链开放）；buffer/stride/VMO 不出 Room；六 BerryUI 真链零回退 |
| **P2 Keyboard Input 生产接线（已落地）** | virtio-keyboard + inputd KeyPump/0x23 路由 + gui-wmd focus/input_classes KeyQueue + Berry Room poll_keys | Keyboard 是真实生产链；默认无 Keyboard 合约 fail closed；Gamepad/IME Host 仍诚实拒绝；pointer/touch 与六 BerryUI 真链零回退 |
| **P3 Click-to-Focus（已落地）** | gui-wmd pointer DOWN 命中 APP 窗即更新权威 focus 并 bump 快照 + gfxdemo 双窗 Retained Keyboard 真链 | 左右半屏点击后 Keyboard 队列跟随新焦点；desktop miss 不清焦；已聚焦窗点击 no-op；无第二焦点权威；pointer/touch 与六 BerryUI 真链零回退 |
| **P4 Window Policy Matrix（已落地）** | gfxdemo 既有双窗 + 临时锁定窗驱动 HIDE/SHOW、desktop miss、z-order、锁定窗销毁 CANCEL 的真实 QMP 验收矩阵 | desktop miss 不 bump 且 Keyboard 仍投旧焦窗；HIDE/SHOW refocus 可证；z 平局/高 z 命中者获焦；锁定窗销毁后 UP 合成 CANCEL+SYNTHESIZED；无 wire 漂移与第二焦点权威 |
| **R1 Window/Surface Authority Hardening（已落地）** | per-boot SYSTEM seed、client-aware Surface policy、layer/parent/global-surface/damage 纯策略与 wmd 执法 | SYSTEM 身份不可自报；APP 不得造 SYSTEM layer / 全局涂刷 / 越窗绘制 / 跨 owner parent；SYSTEM overlay 不抢策略焦点；GUI8 正反例与 host authority 测试全绿 |
| **R2 Occlusion Contract（已落地）** | raw bounds = buffer/stride/layout 基准；visible bounds = AVOID_SYS 可呈现/可命中域；0x67 safe_* = host 推导 persistent occlusion；TABLE_GET create-time Room 快照 | SYSTEM 遮挡下 raw row 不位移/不丢底行/不水平 shear；partial damage 不入邻窗或遮挡区；输入坐标与 raw buffer 同源；隐藏/显示遮挡动态恢复；GUI8 像素锚与 host occlusion 测试全绿 |
| **R3 Config Event Architecture（已落地）** | 0x6A/0x6B add-only poll/ack；per-window pending full-state event；serial=WmTable version；last-one-wins；CREATED/GEOMETRY/VISIBILITY/OCCLUSION cause；未同步 config 禁 0x67/SUBMIT | Room CREATE→POLL→ACK 取初始 raw/visible；错/旧 serial 拒绝；SYSTEM HIDE+SHOW coalescing 只留最新状态；focus/no-op 不产事件；无新 handle/TABLE_WAIT 占用；GUI8 normal/full 真链全绿 |
| **C1 Component Focus & Navigation（已落地）** | BerryUI focusable 侧表 + `FocusIn/FocusOut` Msg + 树前序 1D 环绕导航 + sdk Tab/Shift+Tab/Enter/Space keymap + Focused 主题态 | component focus 与 wmd window focus 分层；Button/Switch/ListItem 可焦，Disabled 跳过；Enter 合成既有 Click；焦点 ring 走 set_props/damage；UITEST 真实 Tab×2/Enter×2 证明 Button→Switch 与激活 |
| **L1 Local Constraints & Adaptive Slot（已落地）** | 根播种 `Constraints::{Tight,Loose,Infinite}` 真实语义 + `Ui::layout_with(cs)` + SDK `slot_variant(basis,threshold)` | damage/paint 仍裁真实 viewport；hit 裁 Root 摆放界；Viewport 零漂移；AdaptiveSlot 只吃显式本地基准，不读全局屏幕/设备档；UITEST 1056 局部 basis + 600 阈值真链与像素锚 |
| **L2 Flex Ratio Allocation（已落地）** | 运行期 `FlexEntry` 侧表 + Row/Col 固定主轴剩余空间 cumulative-prefix 比例分配 | measure/AST/wire 零漂；1:2、gap、固定子、零空间、余数与生命周期 host 钉板；UITEST 1056−12=1044 按 1:2 分成 348/696，marker+接缝像素真链 |
| **L3 Transposed Container Flex & ListDetail（已落地）** | orientation-aware flex pane 面 + 无状态 `ListDetail::{Spec,new}` 双 Panel pane 原语 | Row 中 Col/Grid/Panel 宽 None、Col 中 Row 高 None 吃 slot；同向/内在叶 loud 拒；AST/wire 零漂；UITEST ListDetail 348/696 + marker/接缝真链 |
| **SDK-S0 Control Spec & API Governance Baseline（已落地）** | BerryUI 控件规格模板 + SDK API since/channel/capability 账本 + TextField 规格 | 每个 BerryUI 控件有 Background/Right control/State/Focus/Keyboard/Text/IME/A11y/Token/API Notes/Tests 骨架；SDK 公开项有 since、channel、capability、owner、stability、breaking history；账本与规格可机器检查 |
| **GUI-T1 TextField Foundation Before IME（已落地）** | `TextInputState`、UTF-8 selection/caret、硬件编辑命令、change/submit/selection 事件、text focus 与最小文本视觉 | 焦点在 TextField 时 Enter/Space 先由文本状态机消费，Tab/Shift+Tab 走 C1 导航；input type 只 add-only 映射 P0 purpose，避让消费 R2 `insets::Ime`；host + UITEST/GUI8 真键链、AST/预算全绿；软键盘/IME Host/FormMetrics/Route/Back/富文本/clipboard/autofill 全拒 |
| **SEM-A1 Semantic Tree Sidecar（已落地）** | runtime-only SemEntry overlay 与 P0 A11yRegion 投影：role/label/value/state/actions/text range/bounds/parent、clip 可见性过滤与 merge-descendants | 不改 ViewKind/Props/Msg/AST/wire；动作/状态/角色词表单源转发 P0 已知域，未知 loud 拒；TextField value/selection 与 Button/Switch/ListItem 语义由 widget 同步；host + UITEST/GUI8 快照真链全绿；screen reader 服务、语义事件外发、action dispatch、SEM-A2 全后置 |
| **DESIGN-D2 Design Token Pair Contract（已落地）** | Berry Design token 代数升级：paired bg/fg、light/dark/high-contrast scheme matrix、WCAG 对比度机器夹具、非线性格式塔 text-scale ladder、effective-pixel/quarter-vp grid 策略与主题切换 damage 语义 | 不改 ViewKind/Props/Msg/AST/wire；不复制 Material HCT，只借对比度思想；新增视觉面禁止孤立 background；三 scheme active text pair ≥4.5:1，Disabled 显式 inactive 豁免；text scale 只走离散 FontSize 档不线性乘布局；dark/high-contrast 不要求本刀迁移五 app golden；R3 config event 零新增通道 |
| **LAYOUT-L4 Box Constraints & Intrinsic Boundary（已落地）** | 四元组 `min_w/max_w/min_h/max_h` 布局约束代数、Root intrinsic clamp、约束交/收缩/fit 纯函数与 L1 四档兼容糖；把 L2 flex share 与 L3 pane slot 表达为 constraints 纯函数 | 不重写布局引擎、不把 constraints 下放到每个节点、不新增 ViewKind/Props/Msg/AST/wire；旧 L1 四档与 GUI8 布局字节零漂；净树约束调用仍 documented no-op；测量调用不得高于现有单遍缓存基线；damage 仍裁真实 viewport |
| **PLAN-G0 GUI 架构协议完善与 Rust 实施计划（已落地）** | 后置项总账、协议/实现分类、Rust 分刀 ladder、预算策略、风险停止条件与 SDK 文档收口计划 | 计划本身不引入代码/opcode/AST/facade；rootfs0 已到 32MiB 单卷帽，后续大资产必须走 rootfs1/独立卷；每个后置项必须有 owning phase 或明确拒绝/延后，不得无主漂移 |
| **RUN-K1 Keyed Re-Apply & Lifecycle Properties（已落地）** | stable key re-apply、key 冲突 loud reject、settle cap、apply/reset/remove/focus 状态机性质测试、UIContext seam 与 gui-wmd host harness 第一版 | index-only key 禁用；removed subtree 清 focus/anim/sem/side table；无合成 FocusOut/Click 或双重激活；keyed 结果与 full-rebuild oracle 一致；AST/wire 零漂；交互帧重推导 p99 <= 3 |
| **LAYOUT-L5 Per-node Box & Text Wrap（已落地）** | per-node incoming BoxConstraints、box-sensitive Text measure、Text wrap、TextField shrink-to-width 与 density/threshold 单源 | 保持一后序 measure + 一前序 place；CountingMetrics 不得高于基线 +10%；constraint equality 短路；L1..L4 golden 语义不变；damage 恒真实 viewport |
| **LAYOUT-L6a Flex Spec Algebra（已落地）** | runtime-only `FlexSpec { grow, shrink, basis }`、Px/Auto basis、capped proportional shrink freeze loop、`set_flex` L2 糖与 64 轮随机不变量 | L2 1:2 与 L3 transposed 语义不变；flex spec 不进 AST/wire；grow/shrink 分配不写 measured；本刀 host-only，首个 guest 消费者归 L6b |
| **Berry Demo D1（已落地）** | 独立 `BERRYDEMO` Berry Demo：六页同时展示 BerryUI 控件、真实 APP_SPAWN/Berry Room 生命周期、manifest/.bap/SDK/IconSource 应用开发标准、常量 IconSource 图形、桌面图标与输入销毁链 | 只用现有 SDK 与 app-side 组合；不新增 AST/wire/opcode 或 surface escape；UITEST 既有锚零漂；GUI8 以第七个真实 BerryUI app 验收 |
| **LAYOUT-L6b Flex/Grid/Intrinsic Completion（排队）** | 嵌套协商、wrap-to-flex-slot、Grid fr/auto、MainAlign/alignSelf、intrinsic query、constraint cache 与 UITESTL6 真实消费者 | flex 权重默认 runtime-only；需 Props 表达时另走 add-only 协议；cache stale 必须注测失败；L6a host 代数与 L2/L3 语义不变 |
| **WM-R4 Capability Record & Frame Feedback（排队）** | WindowCapabilityRecord 纯数据、requested/latched/presented/dropped 反馈、frame credit 泄漏检测与 input liveness watchdog | P4 决策由纯函数重放；无第二焦点权威；berry-guiproto add-only 且旧 opcode 零漂；迟到帧不破坏 damage；输入超时走 CANCEL/SYNTHESIZED 既有语义 |
| **DESIGN-D3 Theme Event & Production Schemes（排队）** | R3 add-only THEME cause、系统主题设置、per-window theme event、五 app dark/high-contrast golden 迁移与 legacy token 清理 | theme switch 走 set_props/damage；R3 serial/ACK 语义不变；contrast ledger 36/36；不引入 HCT/OEM/连续字号 |
| **SEM-A2 Semantic Transport & Action Dispatch（排队）** | batch semantic frame、poll/ack subscription、stable id/incremental diff、value/range wire v2、action dispatch 与 a11y 词表扩展 | SEM 不成为第二 focus/hit 权威；action 只回流 app Msg；未知词 loud reject；SEM-A1 overlay 零回退 |
| **IME-1 IME Host & Soft Keyboard（排队）** | IME Host、SYSTEM soft keyboard surface、insets::Ime producer、composition commit、KeyboardAvoider 与 FormMetrics 第一版 | text focus 仍先于 component activation；IME surface 不抢策略焦点；R2 occlusion/insets 不变量保持；真实软键盘链入 GUI8 |
| **NAV-1 Route/Back/Form State（排队）** | Route/Back stack API、stateful ListDetail controller、scroll-into-view、FormMetrics 消费面与 lifecycle/freeze hook | 路由是 app-side library，不进 berry-ui 布局引擎；Back 走 wmd -> Room -> app Msg；既有页面 golden 零回退 |
| **WM-R5 Multi-window & Display Geometry（排队）** | multi-window 容量/VA/buffer/popup/stride 设计、display metadata vocabulary、rotate 与多窗 API | 先设计后实现；容量/合成预算不过门不得开 API；display unknown/unsupported fail closed；R1/R2/R3 不变量重证 |
| **GFX-F1 Font/GPU/Frame Intent（排队）** | common-CJK A8 字形资产、多档字形供给、virtio-gpu 2D backend、HDI 激活与 per-surface frame-rate intent | rootfs 超帽即停；不得降低壁纸/图标质量；soft backend 永久 CI baseline；steady-state zero-wake 不回退 |
| **DOC-D3 Executable Docs & SDK Closure（排队）** | Tour/Guide/Reference 三层文档、可执行示例、sdk_api.toml 单源 reference/gallery 与文档构建入 check | 零手写 API 表；文档示例必须可编译/运行；channel/stability 治理与 SDK ledger 对拍 |

F2 不是重写 `berry-ui` 的许可状。先按 [GUI-3实施设计草案-v1.1.md](GUI-3实施设计草案-v1.1.md)、GUI-6 的既有契约与现有实现对齐；缺口先列清单，再小步补齐。

BUI 不进入 F4/F5 出口门：组件与 UI 系统验收 app 先使用 Rust typed API（`ViewSpec`/`DescBuilder`）与 BerryUI AST TLV；`.bui` 语法待组件面和测试面稳定后定形，且只能作为收敛到同一 AST 的可选声明式入口。现有 `views/main.bui` 仍是资源挂点占位，不解析、不执行、不构成 GUI app 必需文件。

本路线的 **P0** 只指 GUI 线在 F5 与 F6 之间的 Surface Mode 插入门，不改变 `路线图-v1.0.md`、调点调度或 Berry 设备壳中同名 P0 阶段号。

## §2.1 产品线界面 SDK 五阶段（2026-12-03 起现行执行序）

契约权威见[系统栏与安全区规范](系统栏与安全区规范-v1.0.md)，分步详情见[实施计划](../.agents/plans/2026-12-03-系统栏契约与界面骨架实施计划.md)：

| 阶段 | 交付 | 出口门 |
|---|---|---|
| **阶段一：立规矩** | 路线与规则 17 归一、系统栏与安全区规范 v1.0、状态栏高度单源（39vp = 117px）、决策笔记 | 文档四门（`check-docs --strict`、`stamp-gate`、`docs_guard`、`facts --check-snapshot`）全绿 |
| **阶段二：系统契约与铺到边** | `berry-guiproto` 铺到边旗/角色/墨色/`OP_WM_INSETS`、`gui-wmd` 安全区推导、`berry-gfx` 带透明度目标面、`guifbd` 带区两层合成（4 MiB 堆内、抽样先于叠墨）、启动器墨面与安全矩形输入路由、`berry-appwin` 铺到边接口、`berry-ui` `Insets` + `set_hit_transparent` + `scaffold` v2；设置与信息先行真屏闭环 | 每层宿主单测全绿；真屏设置顶栏铺至顶沿且时钟反色、信息底栏铺至底沿且时钟翻分钟零残影；未迁六应用与 `BANDC ok`/`BANDR ok n=` 零回退 |
| **阶段三：原生组件包与全迁移** | `berry-ui` 参数化组件包（顶栏、全宽与悬浮双形态底栏、表单/浮层件）、控件规格与 `sdk_api.toml` 改指现役编译面、`NavHost` 接返回、主题贯通、`berry-appwin` 应用环收样板、余六应用迁移、`mkapp --new` GUI 模板与 `gui_guard`/`gui-prod-smoke` 物理边断言 | 模板应用与八应用全过新门；应用侧 `AVOID_SYS` 路径撤除 |
| **阶段四：滚动手感与回顶** | 引擎内置滚动控制器（拖拽/惯性/橡皮筋/回弹）、顶栏随滚动（钉住/展开/收起/背景渐显）、下拉刷新与点状态栏回顶（`OP_WM_SCROLL_TOP` / `WM_EVT_SCROLL_TOP`）、组件画廊金样补全 | 滚动物理宿主测试、画廊金样零漂、真屏回顶与下拉刷新走查 |
| **阶段五：小白条与手势导航** | 导航带窗三键与小白条双形态、启动器纯状态面系统手势仲裁、设置页导航方式切换、沉浸全屏临时隐藏系统栏 | 手势状态机宿主测试；上机切双形态前台应用原地重排不退出 |

## §2.2 地基线未编译孤儿模块处置表

| 盘上路径 | 处置 | 说明 |
|---|---|---|
| `user/berry-guiproto/src/insets.rs`、`authority.rs` | 接线参考 | 复用七类 inset 词表、`effective_padding` 代数与 `AVOID_SYS`/`EDGE_TO_EDGE` 互斥策略 |
| `user/berry-ui/src/pull_refresh.rs`、`nav_stack.rs` | 评审取用 | 阶段三、四评审后迁入现役组件层 |
| `user/berry-ui/src/{widgets,sdk,navigation,gesture,sem,diagnostic,text_area,text_input,text_wrap,utf8}.rs` | 退役候选 | 阶段三 `berry-ui` 参数化组件包落地并更新 `sdk_api.toml` 后集中退役 |
| `user/berry-guiproto/src/{surface,ltpo}.rs`、`user/bins/gui-wmd/src/guest.rs` | 保留存档 | 留作未来独立合成器与多形态 Surface Mode 参考，不混入现役编译面 |

## §3 App 层边界

F6 之后，新的普通 BerryUI app 合法形态只有：

```text
声明页面结构
绑定业务状态
处理消息并更新状态
调用获得授权的数据/系统能力
```

专业应用与游戏必须走 P0 冻结的 CanvasSurface / immersive surface 词表：
外壳或引擎可以自绘内容，但只能通过 Berry Room SDK 获得 surface/input/IME/
无障碍/帧率能力，不能直接接触 syscall、WM RPC、frame stride 或全局屏写。

所有 GUI app 禁止直接出现：

```text
berry_channel_send / berry_channel_recv
berry_vmar_map / berry_vmo_create / berry_vmo_commit
WM RPC 编解码
全局 framebuffer / display MMIO 直写
frame stride 计算
绕过 Berry Room 的输入、IME、无障碍、帧率通道
```

普通 BerryUI app 另外禁止：

```text
put_px / fill / round_rect / circle / glyph 循环
主题颜色、圆角、间距的散装字面量
```

P0 之后的专业/游戏 renderer 可以在文档画布、世界渲染或引擎 UI 内实现像素算法，
但写入目标只能是 Berry Room SDK 授权的 CanvasSurface / immersive surface，且必须
保留 input class、IME composition、a11y sidecar、safe area/scale factor 与帧率意图。

迁移前五个 Native Shell 只允许：

```text
修复阻断性缺陷
保持既有冒烟与真链行为
为抽取 berry-room 提供对照样本
```

不得继续新增手写控件、手写页面或新的视觉体系。

## §4 测试与反 mock 门

F4/F5 的“夯实”由四层基础证据定义；P0 另加协议证据，缺一层不得宣称完成。

| 层 | 必测面 |
|---|---|
| Host 单元 | 树重建、布局盒、状态失效、命中测试、主题 token、组件状态机 |
| 离屏渲染 | 每基础组件与组合页 golden；抗锯齿文本必须有连续 alpha 层级 |
| P0 协议 | Surface role/mode、input class、IME composition、a11y sidecar、safe area/scale factor 的 host 编解码、round-trip、拒面与不变量测试 |
| Guest 系统 | `uitest` 走真实 APP_SPAWN、WM session、frame、input、destroy 链 |
| 迁移回归 | 每迁移一个 app，原有真实数据链、状态重绘、窗口销毁与截图像素门不回退 |

视觉反 mock 不接受“看起来像”：

```text
marker 必须对应真实状态变化
frame 必须对应真实 SUBMIT
截图必须含像素锚与文本色数锚
输入必须经过 owner-local 路由
布局必须有可 dump 的几何结果
```

## §5 预算与演化纪律

- 昂贵字表、图标解码与大尺寸图像缓存只能有一份系统供给，不允许每个 app 静态复制。
- 系统字形 VMO 全系统一份，拉起方按**只读映射**（`vmar_map` 的 `READ` 档，2026-11-29 起）映进每个图形进程，物理页一份；跨 app 写穿由内核挡（叶只读、`vmar_protect` 只降不升），不再按 app 私有拷贝。口径见[能力模型设计](能力模型设计-v1.0.md)的 rights 矩阵。
- UI SDK 组件必须可裁剪，LTO 后未用组件不得显著膨胀每个 `.bap`。
- 每个里程碑输出 rootfs 总量、单卷尺寸/帽和五个 Native Shell `.bap` 尺寸；容量口径遵循 A1 两帽模型（单卷 ≤32MiB、多卷总量 ≤128MiB）。超帽即停，不允许降低壁纸或图标质量换空间。
- 动画、模糊、复杂阴影、自定义绘制效果在 F4 组件集与 F5 验收 app 稳定前排刀；不得用 app 私有像素代码提前实现。

## §6 路线变更规则

改变分层、里程碑顺序或 App 禁止清单时，必须先修改本文与 `规则/17-GUI与UI框架.md`，再写代码。实现中发现设计缺口时，补进对应里程碑出口门；不得以“先做一个样例”绕开地基顺序。
