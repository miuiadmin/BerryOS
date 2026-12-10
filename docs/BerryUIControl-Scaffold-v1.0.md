# BerryUI Control Spec: Scaffold

Type: standard
Status: current
Updated: 2026-12-03
Version: 1.0.0

一句话说明：页面骨架——整屏根叠层、顶栏、内容锚、底栏与悬浮按钮的几何合同，以及系统栏安全区在骨架里读一次的规则。实现与测试见 `user/berry-ui/src/shell.rs` 与 `user/berry-ui/tests/shell.rs`。

## 1 Background

应用铺到屏幕物理边之后，页面要自己把顶栏的背景铺进状态栏背后、把底栏的背景铺进导航带背后，并把栏里的按钮与标题落在安全区之内。[系统栏与安全区规范](系统栏与安全区规范-v1.0.md)把安全区交给了界面库（`Ui::insets`），每个应用各写一遍这段几何就会各错一遍。

## 2 Problem / non-goals

问题：

```text
每页重复「顶栏上铺、底栏下铺、内容夹在中间」的几何
栏里的按钮落进状态栏或导航带
悬浮页签栏四周的留白吞掉内容区的点击
```

非目标：

```text
滚动容器与滚动末尾留白
大标题折叠与栏背景渐显
逐边豁免安全区（ignoreSafeArea）
多窗口与分栏
```

## 3 Is this the right control?

整页只有一个骨架。页面内的分区用 `Col`、`Row`、`Stack`；顶栏与底栏单独用时才直接调 `top_app_bar`、`navigation_bar`、`bottom_app_bar`。

## 4 Geometry / layout contract

组合既有节点，不新增节点种类与线上帧：

```text
Scaffold.frame            Stack（占满父分配的整幅）
├── Scaffold.bg           Rect（页面底色，铺满整幅）
├── 主列 Col（吃满骨架的高）
│   ├── 顶栏 或 顶部安全区留白
│   ├── 内容带 Row[左安全区留白?, 内容锚 Col(弹性 1), 右安全区留白?]（弹性 1）
│   └── 底栏 或 底部安全区留白
├── 悬浮页签栏承载层（仅悬浮形态；全部命中透明）
└── 悬浮按钮承载层（仅有悬浮按钮时；全部命中透明）
```

几何（`ins` = `Ui::insets`，`d` = `Ui::density`）：

```text
Scaffold.bg              = 父分配的整幅
顶栏高                    = ins.top + 顶栏内容行的高
贴底底栏高                = ins.bottom + 48vp
内容锚                    = x: ins.left .. 视口宽 - ins.right
                           y: 顶栏底沿 .. 视口高 - 贴底底栏高（或 ins.bottom）
悬浮形态的内容锚底沿      = 视口高（内容从胶囊与导航带下面穿过）
悬浮页签栏                = 左右各离屏边 16vp，下沿离底部安全区顶沿 12vp，高 48vp
悬浮按钮                  = 右缘离右安全区 16vp，下沿离底栏顶沿（无底栏时离底部安全区顶沿）16vp
```

## 5 State ownership

组件不持业务状态，只持节点句柄。底栏的选中项归应用，经 `NavigationBar::set_active` 换态；内容区的滚动位置归应用或滚动容器。

## 6 Focus contract

骨架不参与焦点。栏里可交互节点的焦点归引擎的焦点面（现状未建，见第 7 节）。

## 7 Keyboard contract

组件不处理任何按键。逐键现状：

```text
Tab / Shift+Tab    不处理（引擎没有焦点遍历）
方向键             不处理（引擎没有焦点移动）
Enter / Space      不处理（引擎没有激活键）
Escape / 返回键    不处理；硬件返回键走窗口管理器的返回协议，应用在 Poll::Back 里接
```

## 8 Pointer/touch contract

```text
栏里的返回键、动作位、页签     引擎命中目标，点击发 Msg::Click { node }
悬浮页签栏承载层与四周留白     命中透明：留白里的点击穿到内容锚，胶囊里的点击归页签
悬浮按钮承载层与定位留白       命中透明：只有按钮本身可点
内容锚                         普通容器，空白处的点击命中内容锚自身
```

## 9 Text/IME contract

不适用。标题与标签走 `TextBuf`，上限 64 字节。

## 10 Accessibility semantics

```text
返回键、动作位、悬浮按钮       role = ROLE_BUTTON，label = "back" / 动作位标签 / 扩展标签（空则 "fab"）
页签小字                       role = ROLE_BUTTON，label = 页签文字
标题                           role = ROLE_TEXT，label = 标题文字
骨架、承载层、留白             不登记
```

## 11 Theming/token contract

```text
页面底色           bg_page（可经 ScaffoldSpec::bg 覆盖）
栏底色             顶栏取 TopAppBarSpec::bg，缺省 bg_page；贴底页签栏取 bg，缺省 bg_page
着墨建议           Scaffold::ink：顶栏底色与导航带背后的底色各算一次 shell::ink_style_for
悬浮形态           导航带背后露出的是页面底色
```

## 12 API Notes / API Details

```rust
ScaffoldSpec { top: Option<TopAppBarSpec>, bottom: BottomBarSpec, fab: Option<FabSpec>, bg: Option<Color> }
BottomBarSpec::None
BottomBarSpec::Tabs { items: &[TabItem], active: usize, floating: bool, bg: Option<Color> }
BottomBarSpec::Actions { actions: &[Action], bg: Option<Color> }
shell::scaffold(ui, parent, tokens, &spec) -> Result<Scaffold, UiError>
Scaffold { frame, bg, top, content, bottom, fab, floating, ink }
BottomBar::height() / BottomBar::bg_color()
BottomAppBar::anchor_bottom(ui) -> Result<bool, UiError>   // 单独挂在叠层或根上时贴到父容器底沿；建树时已做一次
```

单独调 `bottom_app_bar`：挂在纵向列里由列摆在末尾；挂在叠层或根上时自己贴到父容器底沿（背景压着底部安全区）。

## 13 Examples

```rust
let spec = ScaffoldSpec {
    top: Some(TopAppBarSpec::new(b"Title").back(EV_BACK)),
    bottom: BottomBarSpec::Tabs { items: &items, active: 1, floating: false, bg: None },
    fab: Some(FabSpec { icon: icons::ADD, label: b"", on_tap: EV_ADD }),
    bg: None,
};
let sc = shell::scaffold(&mut ui, ui.root(), &tokens, &spec)?;
// 向系统报墨色：sc.ink.status_light_ink 为真用浅墨，否则深墨。
```

对应宿主测试：`scaffold_matrix_reaches_physical_edges_and_keeps_controls_inside_safe_area`、`scaffold_without_top_bar_pads_the_safe_area_and_bottom_actions_sit_above_the_inset`。

## 14 Tests and evidence

- 宿主：`user/berry-ui/tests/shell.rs`（设备档矩阵：三键大档、三键紧凑档、无系统栏紧凑档、带左右安全区的大档，各建亮暗两档）。
- 节点种类与线上帧：零新增， AST 往返不变。
- 上机：迁移后的应用在生产形图形门与真屏像素走查里的读数，记在那一刀的证据快照。

## 15 Compatibility / @since

```text
since = S3
channel = in-tree
stability = experimental
capability = none
spec = docs/BerryUIControl-Scaffold-v1.0.md
```

## 16 Open Questions

```text
滚动内容在悬浮页签栏下方与导航带背后的末尾留白由谁给
逐边豁免安全区的参数形
键盘焦点遍历落地后骨架要不要登记焦点序
```
