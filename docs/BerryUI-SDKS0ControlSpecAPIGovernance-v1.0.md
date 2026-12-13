# BerryUI SDK-S0 控件规格与 API 治理基线

> 版本：**1.2**｜2026-12-13（1.1：2026-12-03；1.0：2026-11-11）
>
> 1.1 改了什么：门面 `berry_ui::sdk` 从一份没进编译面的地基线清单改成现役编译面的再导出（`user/berry-ui/src/sdk.rs` 编进 crate），账本随之改指门面；新增 `tools/sdk_ledger.py --sync`。
>
> 定位：SDK-S0 的现行规格。执行序权威 = [GUI框架地基路线-v1.20.md](GUI框架地基路线-v1.20.md)。本文把 GUI-15 的官方源研究结论落成两件事：BerryUI 控件规格模板、BerryUI SDK API 账本与机器门禁。
>
> 范围：`berry_ui::sdk` facade 与 BerryUI 控件规格流程。门面只做再导出，不修改 berry-ui 运行时行为，不新增 guest payload。

---

## §1 出口门

SDK-S0 完成条件：

```text
控件规格模板冻结
TextField 首个控件规格落地
BerryUI SDK facade 100% 入账
since/channel/capability/owner/stability/breaking 字段冻结
tools/sdk_ledger.py --check 入 just test-host
API availability matrix 由机器生成
```

机器件：

```text
tools/sdk_api.toml
tools/sdk_ledger.py
```

运行：

```bash
python3 tools/sdk_ledger.py --sync    # 门面增删名字之后：账本对齐门面
python3 tools/sdk_ledger.py --write   # 重写本文的可用性矩阵
python3 tools/sdk_ledger.py --check   # CI / just test-host
```

---

## §2 控件规格模板

新交互控件进入 `berry_ui::sdk` 前，必须有 `docs/BerryUIControl-<Name>-v主.次.md`。模板骨架：

```text
1  Background
2  Problem / non-goals
3  Is this the right control?
4  Geometry / layout contract
5  State ownership
6  Focus contract
7  Keyboard contract
8  Pointer/touch contract
9  Text/IME contract（若适用）
10 Accessibility semantics
11 Theming/token contract
12 API Notes / API Details
13 Examples
14 Tests and evidence
15 Compatibility / @since
16 Open Questions
```

强制规则：

```text
交互控件必须给逐键 Keyboard contract
控件业务状态归 app，widget 只保存句柄与应用状态辅助
规格先列拒面与非目标
API Notes 是 rustdoc/用户文档单源
Examples 必须能对应 host test 或 GUI8 标记
```

地基线首件：`docs/BerryUIControl-TextField-v1.0.md`。现役组件包的四份：[Scaffold](BerryUIControl-Scaffold-v1.0.md)、[TopAppBar](BerryUIControl-TopAppBar-v1.0.md)、[TabBar](BerryUIControl-TabBar-v1.0.md)、[FloatingTabBar](BerryUIControl-FloatingTabBar-v1.0.md)，总纲见 [BerryUI 组件包 shell](BerryUI-Shell组件包-v1.0.md)。

---

## §3 API 账本 schema

单源文件：`tools/sdk_api.toml`。

字段：

```text
id          berry_ui::sdk::<Name>
kind        fn | type | const
module      desc/layout/metrics/theme/pattern/shell/swipe/step/text_edit/hit/frame/damage/crate/vector/sdk
since       刀片标签（F2/F4/C1/L1/...；S3 = 2026-12-03 账本改指现役编译面时入账）；crate semver 后续升档
channel     in-tree（crates-io 后续 add-only）
capability  none（当前 BerryUI facade 不直接授予系统能力）
owner       berry-ui
stability   experimental | stable | frozen | deprecated
spec        相对路径，必须存在
breaking    数组；每条破坏性变更必须有 successor
```

弃用铁律：

```text
无 successor 的弃用不得合入
稳定/冻结 API 签名变更必须同批提供迁移说明
experimental 可以调整，但必须保持规格与账本同批更新
```

门面与账本的对齐：

```text
门面是编进 crate 的模块：名字写错编译不过，账本与门面不会再各说各话
--sync 只动账本：门面有、账本没有的名字补一条（种类按源码定义推断，规格与稳定性按来源模块取）
             门面没有的名字摘掉；同名而来源模块变了的条目按新入账重写
已有条目的其余字段（since、spec、stability、breaking）--sync 不碰，手工维护
```

---

## §3.1 排印、逐行分页与矢量字库

本节收录原由内部实施计划承载的现役门面契约。下列接口的 `stable` 仍指账本中的 `in-tree` 通道；这不把它们升级为独立 crate 发行、冻结的二进制 ABI 或应用能力授权。

- **设计比例和排印**。`DesignScale::new` 通过 `Density` 归一显示密度，并分别约束字体和圆角的千分比缩放：`FONT_SCALE_*` 为默认 1000、最小 800、最大 2000；`RADIUS_SCALE_*` 为默认 1000、最小 0、最大 1500，0 表示直角。间距只随密度，圆角与排印各用自己的比例；三者不可用同一个缩放值替换。`FontFamily` 是 Sans/Serif/Mono 字体槽位，`TypeRole` 是 Display/Title/Headline/Body/Label/Caption 的角色，`TypeToken` 是字号、行高、字重和字体槽位组合，不是实际字体文件标识。令牌值源以 [`design_tokens.toml`](../tools/design_tokens.toml) 和其[生成实现](../user/berry-ui/src/tokens.rs)为准。
- **逐行装页**。`Pager` 基于实际布局行高装页，不假定固定字号，也不等价于横向 `SwipePager`。页号从零起，行是同容器的直接子节点，按显示顺序传入；可用高度、翻页行高、行间缝均使用像素。`place` 先布局、测量，再保留目标页的行并移除其他页的行；末页之外为翻页行留位，首行即便过高也保留，由页面裁剪。比例变化可能让页号失效，调用方以 `last_page` 重建有效页。见[逐行分页实现](../user/berry-ui/src/flow.rs)。
- **矢量字库与帧内缓冲**。`install` 将生命周期覆盖 UI 的字库字节安装为文本引擎；解析失败返回 `false`，不装入新引擎。[开发指南](应用开发指南.md)说明如何消费系统提供的只读字库。`records` 提供帧渲染的落笔列表；`scratch` 在文本引擎可用时为并图路径提供暂存区，不在位时返回空片。两者供进程初始化时取得并在帧间复用，不应逐帧申请；使用系统字形存储的路径走既有存储，不新增一套暂存。见[矢量实现](../user/berry-ui/src/vector.rs)。

---

## §4 生成矩阵

下表由 `tools/sdk_ledger.py --write` 生成，禁止手改：

<!-- BEGIN generated:sdk-availability -->

| API | kind | since | channel | stability | spec |
|---|---|---|---|---|---|
| `berry_ui::sdk::ACTIONS_MAX` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::APP_BAR_BACK` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::Action` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::Axis` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::BAR_GAP_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BAR_ICON_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BAR_PAD_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BLEED_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::BOTTOM_BAR_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BottomAppBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BottomBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BottomBarSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ButtonProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ButtonStyle` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::CardProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::CheckProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ChipProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ColProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Coverage` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::CrossAlign` | type | L1 | in-tree | stable | `docs/BerryUI-L1LocalConstraintsAdaptiveSlot-v1.0.md` |
| `berry_ui::sdk::DIALOG_PAD_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::DIALOG_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::DamageSet` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Density` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::DesignScale` | type | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::Dialog` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::DialogSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::DividerProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::DragReorder` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::Drawer` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::FAB_MARGIN_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FLEX_MAP_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::FLOATING_BAR_MARGIN_BOT_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FLOATING_BAR_MARGIN_X_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FONT_SCALE_DEFAULT` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FONT_SCALE_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FONT_SCALE_MIN` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FabSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FixedStep` | type | S3 | in-tree | stable | `docs/GUI-6实施设计草案-v1.0.md` |
| `berry_ui::sdk::FloatingTabBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FontFamily` | type | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::GridProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::HIT_TRANSPARENT_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ICON_SZ` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::IconProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::IconSource` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ImageProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::InputKind` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::InputProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Insets` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ItemState` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::KeyAct` | type | S3 | in-tree | stable | `docs/BerryUI-GUIT1TextFieldFoundationBeforeIME-v1.0.md` |
| `berry_ui::sdk::LISTITEM_H` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::LISTITEM_PAD_X` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::LISTITEM_RADIUS` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::LIST_ITEM_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ListItem` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ListItemSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::MAX_NODES` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::MSG_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Msg` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::MsgBuf` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::NavButton` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::NavHost` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::NavPage` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::NavStack` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::NavigationBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::NodeId` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Orientation` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::PANEL_RADIUS_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::PERMILLE_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::PRESS_MAP_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::PadProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Pager` | type | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::ProgressProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ProgressStyle` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ProportionalTextMetrics` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Props` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::PtrEvent` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::RADIUS_SCALE_DEFAULT` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::RADIUS_SCALE_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::RADIUS_SCALE_MIN` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::ROLE_BUTTON` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ROLE_IMAGE` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ROLE_LIST_ITEM` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ROLE_TEXT` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ROLE_TOGGLE` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::RectProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Refresh` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::RowProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::SNACKBAR_BG` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SNACKBAR_FG` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SNACKBAR_MARGIN_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SNACKBAR_TTL_NS` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SNAP_PAINT_MIN_NS` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::SOFT_RENDER_HEAVY_PX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::SUBTITLE_EXTRA_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SUBTITLE_GAP_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::Scaffold` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ScaffoldSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ScrollProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::SearchBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SearchBarSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::Seg` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::Sheet` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::Snackbar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::StackAlign` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::StackProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::SwipeItem` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::SwipePager` | type | TRI-CONTROLS-5 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.7.md` |
| `berry_ui::sdk::TABS_MAX` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TAB_GAP_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TEXT_INLINE` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::TOPBAR_H` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::TOP_APP_BAR_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TabBar` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::TabItem` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TabSlot` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::Tabs` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TextBuf` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::TextEm` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::TextMetrics` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::TextProbe` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::TextProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::TextScratch` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::TextStyle` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Theme` | type | F3 | in-tree | stable | `docs/BerryDesign-D2TokenPairContract-v1.0.md` |
| `berry_ui::sdk::TitleAlign` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ToggleProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Tokens` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::TopAppBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TopAppBarSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::Trailing` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::Type` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TypeRole` | type | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::TypeToken` | type | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::Ui` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::UiError` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::UiMain` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ViewKind` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ViewSpec` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::VoteBallot` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::badge` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::body_font` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::bottom_app_bar` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::bottom_sheet` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::density_for` | fn | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::dialog` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::divider` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::drag_slop_px_for` | fn | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::flex` | fn | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::floating_tab_bar` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::install` | fn | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::list_item` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::navigation_bar` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::progress` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::records` | fn | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::scaffold` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::scratch` | fn | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::scrim` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::search_bar` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::snackbar` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::snackbar_expired` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::spacer` | fn | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::stack` | fn | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::switch` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::tabs` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::tint` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::title_font` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::top_app_bar` | fn | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::vp` | fn | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |

<!-- END generated:sdk-availability -->

---

## §5 门禁接线

`just check` 顺序新增：

```text
python3 tools/sdk_ledger.py --check
```

新增独立 recipe：

```text
sdk-ledger-check
```

检查内容：

```text
schema/vocabulary
id 唯一
spec 文件存在
breaking successor 必填
facade 与账本双向 100% 对拍
生成矩阵与文档 byte 对拍
```

---

## §6 非目标

```text
不治理没经门面再导出的 berry-ui root 名字与 embedder 内部面
不发布 crates.io 新版本
不引入运行时反射/API 注册表
不自动解析 Rust doc
不为 F4 存量 13 控件一次性补规格
不把 CC-BY-SA/GPL 官方文本复制进公开文档
```

存量 F4 控件按后续接触顺序回填规格；当前只强制新控件与 TextField。

---

## §7 证据

- 依据：`research/GUI-15-官方SDK与UI架构一手源深研-2026-11.md`
- OpenHarmony `.d.ts` `@since/@syscap/@deprecated+@useinstead` 证据：`reference/sdk-ui/cache/openharmony-interface-sdk-js`
- WinUI spec→docs→Gallery 流程证据：`reference/sdk-ui/cache/microsoft-ui-xaml-specs`
- 地基线首件控件规格：`docs/BerryUIControl-TextField-v1.0.md`
- 门面改指现役编译面的决策：`.agents/notes/implemented/2026-12-03-界面SDK门面与账本改指现役编译面.md`
- GUI-T1 实施规格：`docs/BerryUI-GUIT1TextFieldFoundationBeforeIME-v1.0.md`
