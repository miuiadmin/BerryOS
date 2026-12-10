# BerryUI Control Spec: FloatingTabBar

Type: standard
Status: current
Updated: 2026-12-03
Version: 1.0.0

一句话说明：离底悬浮的胶囊页签栏——圆角胶囊浮在内容之上，内容从它下面与导航带下面穿过，胶囊四周的留白不吞点击。实现与测试见 `user/berry-ui/src/shell.rs` 与 `user/berry-ui/tests/shell.rs`。

## 1 Background

iOS 26 的悬浮标签栏与 Material 3 Expressive 的悬浮工具条把页签栏做成离底悬空的胶囊，内容从它下面滚过。它与贴底的导航页签栏吃同一份安全区，差别只在落位与命中。

## 2 Problem / non-goals

问题：

```text
胶囊四周的留白吞掉内容区的点击
胶囊落进导航带或离屏边太近
内容被胶囊截断（内容应当铺到屏幕底沿）
```

非目标：

```text
随滚动收起为紧凑态、轻拨展开
胶囊的投影、模糊与液态玻璃材质
拖动胶囊改位置
```

## 3 Is this the right control?

内容以浏览为主、希望内容铺到屏幕底沿时用悬浮页签栏；目的地需要稳定可见、内容不需要从栏下穿过时用贴底的导航页签栏。

## 4 Geometry / layout contract

由页面骨架摆位（`BottomBarSpec::Tabs { floating: true, .. }`）：

```text
承载层 Col（叠在主列之上，命中透明）
├── 弹性余量
├── 栏行 Row(高 48vp，命中透明)[左留白, 胶囊(弹性 1), 右留白]
└── 底垫
```

胶囊自身：

```text
frame  Col（高 48vp）
└── Stack
    ├── bg  Rect（圆角 = 24vp，栏底色）
    └── 内容行 Grid(高 48vp)：每格 Stack[格底 Rect(同圆角), Col[顶垫, 图标, 缝, 小字]]
```

几何（`d` = 密度，`ins` = `Ui::insets`）：

```text
胶囊左缘   = ins.left + 16vp；右缘 = 视口宽 - ins.right - 16vp
胶囊下沿   = 视口高 - ins.bottom - 12vp；高 48vp
胶囊圆角   24vp；格内布局同 TabBar 规格
内容锚     一直铺到视口高（主列底端不留空）
```

单独挂在叠层或根上（不经页面骨架）：胶囊自己落在同一条线上——左缘 `ins.left + 16vp`、宽 = 父容器宽减左右安全区再减两侧各 16vp、下沿离父容器底沿 `ins.bottom + 12vp`；父容器的高或安全区之后变了再调一次 `anchor_bottom`。挂在纵向列或行里时由那个容器按顺序摆，`anchor_bottom` 不挪。

## 5 State ownership

选中项归应用，`FloatingTabBar::set_active` 与贴底形态同一个方法。

## 6 Focus contract

不参与焦点（引擎的焦点面现状未建）。

## 7 Keyboard contract

组件不处理任何按键（逐键现状同 [Scaffold 规格](BerryUIControl-Scaffold-v1.0.md) 第 7 节）。

## 8 Pointer/touch contract

```text
胶囊里的格底、图标、小字    引擎命中目标，点击发 Msg::Click { node }
胶囊左右留白与底垫          命中透明：点击穿到下面的内容
承载层与栏行自身            命中透明
滚动                        胶囊下方的手势照常到达内容；胶囊上的拖动不产生滚动
```

## 9 Text/IME contract

不适用。

## 10 Accessibility semantics

同 [TabBar 规格](BerryUIControl-TabBar-v1.0.md) 第 10 节。

## 11 Theming/token contract

```text
胶囊底色     BottomBarSpec::Tabs 的 bg，缺省 bg_comp（与贴底形态的缺省不同）
导航带       背后露出的是页面底色，着墨建议按页面底色算
```

## 12 API Notes / API Details

```rust
BottomBarSpec::Tabs { items, active, floating: true, bg }
shell::floating_tab_bar(ui, parent, tokens, items, active, bg) -> Result<FloatingTabBar, UiError>
pub type FloatingTabBar = NavigationBar
Scaffold::floating（真 = 底栏是悬浮形态）
```

FloatingTabBar::anchor_bottom(ui) -> Result<bool, UiError>   // 挂在叠层或根上时贴到父容器底沿之上；建树时已做一次
```

单独调 `floating_tab_bar` 时：挂在叠层或根上它会自己落位；要让胶囊四周的留白把点击穿到下面的内容，照 [`shell::scaffold`] 的做法把它放进一层命中透明的承载层（`Ui::set_hit_transparent`）。

## 13 Examples

```rust
let spec = ScaffoldSpec {
    bottom: BottomBarSpec::Tabs { items: &items, active: 0, floating: true, bg: None },
    ..Default::default()
};
let sc = shell::scaffold(&mut ui, ui.root(), &tokens, &spec)?;
// 内容锚铺到屏幕底沿；滚动内容在末尾自己留出 48vp + 12vp + 安全区。
```

对应宿主测试：`floating_tab_bar_margins_pass_taps_through_and_bottom_app_bar_aligns_actions`。

## 14 Tests and evidence

- 宿主：`user/berry-ui/tests/shell.rs`（带左右安全区的大档下胶囊四缘的位置；内容锚铺到视口高；左留白里的命中落到内容锚；胶囊里的点击归页签；不带安全区单独建时高 48 像素）。
- 上机：用到悬浮形态的应用在真屏像素走查里的读数，记在那一刀的证据快照。

## 15 Compatibility / @since

```text
since = S3
channel = in-tree
stability = experimental
capability = none
spec = docs/BerryUIControl-FloatingTabBar-v1.0.md
```

## 16 Open Questions

```text
随滚动收起与展开的动效
胶囊的投影
滚动内容末尾留白的自动给法
```
