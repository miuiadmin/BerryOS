# BerryUI Control Spec: TabBar

Type: standard
Status: current
Updated: 2026-12-03
Version: 1.0.0

一句话说明：页签栏——贴底的导航页签栏（3 到 5 个目的地，背景铺进底部安全区）与只有文字的顶部页签条，共用「选中项换底换色」的换态规则。实现与测试见 `user/berry-ui/src/shell.rs` 与 `user/berry-ui/tests/shell.rs`。

## 1 Background

iOS 的标签栏与 Material 3 的导航栏都把背景铺到屏幕底沿、把图标与文字落在导航区之上；顶部的页签条用来在同一页内切换视图。两者都是「若干项、恰好一项选中」。

## 2 Problem / non-goals

问题：

```text
图标与小字落进导航带
点击落在图标上与落在小字上归属不一致
换选中项要重建整条栏
```

非目标：

```text
悬浮形态（见 FloatingTabBar 规格）
带角标的页签、可滚动页签、可增删的页签
底部工具条（见 Scaffold 规格）
页签间的手势滑动切换
```

## 3 Is this the right control?

页面级目的地在三到五个之间用贴底导航页签栏；同一页内的视图切换用顶部页签条；只有动作没有目的地用贴底工具条。

## 4 Geometry / layout contract

贴底导航页签栏：

```text
frame  Col（高 = ins.bottom + 48vp）
└── Stack
    ├── bg     Rect（栏底色，铺满整条）
    └── inner  Col[内容行 Grid(高 48vp，列数 = 项数), 底部安全区留白?]
内容行每格        Stack[格底 Rect, Col[顶垫, 图标 24vp, 3vp 缝, 小字]]
```

顶部页签条：

```text
frame  Grid（高 48vp，列数 = 标签数）
每格   Stack[格底 Rect, Col(十字轴居中)[文字]]
```

几何（`d` = 密度）：

```text
栏内容行的高   48vp
图标           24vp；图标与小字之间 3vp；小字大档 16×32、紧凑档 8×16
格内顶垫       (48vp - 图标 - 缝 - 字格高) / 2
选中格底色     shell::tint（品牌色向页底色预混 12%）
```

落位：挂在纵向列里（[`shell::scaffold`] 的主列）由列按顺序摆在末尾；单独挂在叠层或根上时栏自己贴到父容器底沿（背景压着底部安全区），父容器的高或安全区之后变了再调一次 `anchor_bottom`。

## 5 State ownership

选中项归应用。句柄记当前选中下标，`set_active` 只换两格的底色与字色，不重建节点。

## 6 Focus contract

页签不参与焦点（引擎的焦点面现状未建）。

## 7 Keyboard contract

组件不处理任何按键（逐键现状同 [Scaffold 规格](BerryUIControl-Scaffold-v1.0.md) 第 7 节）。左右方向键在页签间移动、再点当前页签回到顶部，留给键盘焦点与滚动那两刀。

## 8 Pointer/touch contract

```text
格底、图标、小字      引擎命中目标，点击发 Msg::Click { node }
换页                  应用拿 Msg::Click 的 node 调 handle.hit(node)，得到下标后调 set_active
```

## 9 Text/IME contract

不适用。页签文字走 `TextBuf`，上限 64 字节。

## 10 Accessibility semantics

```text
贴底导航页签栏    小字节点 role = ROLE_BUTTON，label = 页签文字；图标与格底不登记
顶部页签条        文字节点 role = ROLE_BUTTON，label = 页签文字
```

## 11 Theming/token contract

```text
贴底栏底色     bg（缺省 bg_page）；顶部页签条的格底缺省 bg_page
选中格         底色 shell::tint，字与图标 brand
未选中格       底色为栏底色，字与图标 font_secondary
```

## 12 API Notes / API Details

```rust
TabItem { icon: u16, label: &[u8] }            // 与 pattern::NavItem 同一个类型
shell::navigation_bar(ui, parent, tokens, items, active, bg) -> Result<NavigationBar, UiError>
NavigationBar { frame, bg, bar, n, active, floating, height }
NavigationBar::set_active(ui, i) -> bool / hit(node) -> Option<usize> / cell_icon(i) / cell_label(i)
NavigationBar::anchor_bottom(ui) -> Result<bool, UiError>   // 挂在叠层或根上时贴到父容器底沿；建树时已做一次
shell::tabs(ui, parent, tokens, labels, active) -> Result<Tabs, UiError>
Tabs { frame, n, active }
Tabs::set_active(ui, i) -> bool / hit(node) -> Option<usize> / cell_label(i)
```

## 13 Examples

```rust
let items = [TabItem { icon: icons::HOME, label: b"Home" }, TabItem { icon: icons::GRID, label: b"Grid" }];
let mut bar = shell::navigation_bar(&mut ui, ui.root(), &tokens, &items, 0, None)?;
// 事件循环里：if let Some(i) = bar.hit(node) { bar.set_active(&mut ui, i); 换页 }
```

对应宿主测试：`navigation_bar_maps_clicks_to_destinations_and_switches_active`、`list_item_switch_tabs_and_small_widgets_carry_roles_and_geometry`、`rejects_bad_arity`。

## 14 Tests and evidence

- 宿主：`user/berry-ui/tests/shell.rs`（点图标与点小字归属同一格；换选中与同档、越界的返回值；紧凑档下栏高 48 像素；0 项、9 项、越界下标被拒）。
- 上机：迁移后的应用在真屏像素走查里底栏背景铺到屏幕底沿、导航键落在小字之下的读数，记在那一刀的证据快照。

## 15 Compatibility / @since

```text
since = S3
channel = in-tree
stability = experimental
capability = none
spec = docs/BerryUIControl-TabBar-v1.0.md
```

## 16 Open Questions

```text
带角标（未读数）的页签
页签多于五项时的可滚动形态
键盘方向键在页签间移动与激活
```
