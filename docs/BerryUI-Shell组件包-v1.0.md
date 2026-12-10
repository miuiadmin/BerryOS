# BerryUI 组件包 shell（v1.0）

Type: standard
Status: current
Updated: 2026-12-03
Version: 1.0.0

一句话说明：本标准规定 `berry_ui::shell` 参数化组件包的调用面与四条纪律——开发者改参数结构就能用，尺寸随密度、取色随主题、可交互节点带读屏角色、系统栏安全区只在骨架与两条栏里读一次。

## 适用范围

- **适用对象**：`user/berry-ui/src/shell.rs`、`user/berry-ui/tests/shell.rs`，调用组件包的全部图形应用，以及 `tools/mkapp` 的应用模板。
- **依赖**：[系统栏与安全区规范](系统栏与安全区规范-v1.0.md)下发的安全区（`Ui::insets`、根的内容落位与 `Ui::set_bleed`）与着墨建议；`berry_ui::theme::Tokens` 的语义色；`berry_ui::pattern` 的 `stack`、`spacer`、`flex` 与图标号。
- **旧配方的位置**：`berry_ui::pattern` 的配方是三倍密度下的定像素，留给未迁的调用面；新代码不得再用 `app_bar`、`top_bar`、`bottom_tabs`、`scaffold`、`tab_bar` 搭顶栏、底栏与页面骨架。

## 调用形

每个组件三件：参数结构（名字以 `Spec` 结尾，实现 `Default`，带链式改参）、建树函数（`ui` 与 `parent` 两个参数在前，与界面库其余建树函数同序）、句柄（节点号加运行期换态方法）。组件只组参数：不新增节点种类，不新增线上帧，不持业务状态。

```rust
let acts = [Action { icon: icons::STAR, label: b"star", on_tap: EV_STAR }];
let items = [TabItem { icon: icons::HOME, label: b"Home" }];
let spec = ScaffoldSpec {
    top: Some(TopAppBarSpec::new(b"Title").back(EV_BACK).actions(&acts)),
    bottom: BottomBarSpec::Tabs { items: &items, active: 0, floating: false, bg: None },
    fab: Some(FabSpec { icon: icons::ADD, label: b"", on_tap: EV_ADD }),
    bg: None,
};
let sc = shell::scaffold(&mut ui, ui.root(), &tokens, &spec)?;
```

## 四条纪律

1. **尺寸一律 vp 乘密度**。组件里的每个长度都是 `berry_ui::vp(n, ui.density())`；紧凑档（密度 1）与大档（密度 3）走同一份代码。可验证：`user/berry-ui/tests/shell.rs` 的设备档矩阵在两档下量同一个几何关系。
2. **取色一律 `Tokens`**。组件里不出现颜色字面量；页面底色取 `bg_page`，栏底色缺省取页底色，文字取 `font_primary` 与 `font_secondary`，选中页签的底色是 `shell::tint`。仅有的两处恒色是提示条的底与字（`SNACKBAR_BG`、`SNACKBAR_FG`），两种主题同形。可验证：矩阵在亮暗两档下各建一遍，着墨建议随底色翻转。
3. **可交互节点一律登记读屏角色**。返回键、动作位、页签小字、悬浮按钮、筛选片登记 `ROLE_BUTTON`，标题与角标登记 `ROLE_TEXT`，开关登记 `ROLE_TOGGLE`，列表行登记 `ROLE_LIST_ITEM`。角色表满或标签超长时跳过登记，不阻断建树。
4. **安全区只在骨架与两条栏里读一次**。界面库的根让开安全区（根的直接子默认落在安全区之内，`Ui::viewport` 是内容视口）；骨架登记铺到边拿整幅，自己读一次 `Ui::insets`，两条栏经建树函数读一次；内容区的组件不读。栏的背景铺进安全区，栏里的按钮与标题落在安全区之内，内容锚夹在两条栏之间并让开左右安全区。可验证：矩阵逐项断言背景触到物理边、可交互节点全在安全区内。

## 组件一览

| 组件 | 参数 | 句柄 | 说明 | 详规 |
|---|---|---|---|---|
| 页面骨架 | `ScaffoldSpec` | `Scaffold` | 整屏根叠层、顶栏、内容锚、底栏、悬浮按钮、着墨建议 | [Scaffold](BerryUIControl-Scaffold-v1.0.md) |
| 顶栏 | `TopAppBarSpec` | `TopAppBar` | 标题居左或居中，可选副标题、返回键、至多三个动作位、分隔线 | [TopAppBar](BerryUIControl-TopAppBar-v1.0.md) |
| 页签栏 | `&[TabItem]`、`active`、`bg` | `NavigationBar` | 贴底满宽，背景铺进底部安全区；`shell::tabs` 是只有文字的顶部页签条，句柄 `Tabs` | [TabBar](BerryUIControl-TabBar-v1.0.md) |
| 悬浮页签栏 | 同上，经骨架的 `floating: true` | `FloatingTabBar` | 离底悬浮的圆角胶囊，内容从它下面穿过 | [FloatingTabBar](BerryUIControl-FloatingTabBar-v1.0.md) |
| 贴底工具条 | `&[Action]`、`bg` | `BottomAppBar` | 一排动作位靠左，背景铺进底部安全区 | [Scaffold](BerryUIControl-Scaffold-v1.0.md) |
| 列表行 | `ListItemSpec` | `ListItem` | 一行或两行字，可选前导图标与行尾件（图标、开关、角标） | 本表下文 |
| 开关、筛选片、角标、进度、分隔线 | 值参数 | `NodeId` | 引擎既有节点的薄封装，带读屏角色 | 本表下文 |
| 对话框 | `DialogSpec` | `Dialog` | 遮罩盖满所在叠层，面板按内容实尺寸居中 | 本表下文 |
| 底部抽屉 | 面板高 | `BottomSheet` | 与 `pattern::Sheet` 同一个句柄，面板高含底部安全区 | 本表下文 |
| 提示条 | 文字、时刻、离底高 | `Snackbar` | 中性深底白字，水平居中，常驻两秒 | 本表下文 |
| 搜索框 | `SearchBarSpec` | `SearchBar` | 圆角输入面，不读安全区 | 本表下文 |

底栏的落位：挂在纵向列或行里时由那个容器按顺序摆（`scaffold` 就是这样用）；直接挂在叠层或根上时自己贴到父容器的底沿——贴底形态背景压着底部安全区，悬浮胶囊离左右与底边各留边距。父容器的高或安全区之后变了再调一次句柄的 `anchor_bottom`。

小件与浮层的条款：

- **列表行**：行高 48vp；文字列吃余量；行本身不是按钮，整行的点击用 `ListItem::contains` 判归属；读屏标签缺省用标题。
- **对话框**：挂在页面骨架的根叠层上时遮罩盖住整页并铺到物理四边；面板宽 300vp 且不超过视口减去两侧各 32vp；点遮罩不关，关闭走取消钮、确认钮或返回键；面板没有投影。
- **提示条**：宽高按文字实宽与字格高算出，下沿离调用方给的离底高再留 8vp；到期判定 `shell::snackbar_expired`。
- **搜索框**：高 48vp，圆角为高的一半，底色取 `input_bg`；文字在引擎的输入框里，读用 `Ui::input_text`，键盘走 `Ui::key_input`。

## 拒面

建树函数遇下列入参返回 `UiError::NodeBad`：动作位多于 3 个；页签 0 项或多于 8 项；选中下标不在域内。标题与标签超过 64 字节返回 `UiError::TextTooLong`。换态方法不返回错误：下标越界或与当前同档时返回假。

## 版本与兼容

- 本版为第一版，账本里全部条目 `since = S3`、`stability = experimental`、`channel = in-tree`。
- 只增不改：新增组件或给参数结构加字段时，字段必须带缺省值（经 `Default` 与链式改参），并在本表登记。
- 改变既有组件的节点结构或几何关系须升次版本并同步四份控件规格与设备档矩阵。

## 开放问题

- 焦点遍历与激活键：界面库现在只把按键路由给持焦的文本输入，没有 Tab、方向键在可交互节点间移动焦点、也没有激活键；组件包的键盘合同在它落地前是空的。
- 对话框与卡片的投影：绘图核的阴影留给后续刀。
- 滚动内容的末尾留白：悬浮页签栏下方与导航带背后的内容要由滚动容器自己留出安全区，组件包现在不代劳。
- 叠层的对齐字段 `StackProps::align` 只在线上帧里编解码，布局不读它；居中现在靠量实尺寸后挪位。
