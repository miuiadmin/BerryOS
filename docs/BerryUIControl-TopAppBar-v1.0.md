# BerryUI Control Spec: TopAppBar

Type: standard
Status: current
Updated: 2026-12-03
Version: 1.0.0

一句话说明：页面顶栏——标题居左或居中，可选副标题、返回键、至多三个动作位与分隔线，背景自屏幕最上沿铺到栏底。实现与测试见 `user/berry-ui/src/shell.rs` 与 `user/berry-ui/tests/shell.rs`。

## 1 Background

iOS 的导航栏与 Material 3 的顶部应用栏都把背景铺到状态栏背后，标题与按钮落在状态栏之下；应用铺到边之后顶栏必须自己吃掉顶部安全区。

## 2 Problem / non-goals

问题：

```text
标题与按钮落进状态栏
标题居中时被返回键或动作位挤偏
带副标题的栏放不下两行
```

非目标：

```text
大标题折叠与随滚动收起
栏背景渐显与模糊
搜索形态与下拉刷新位
多于三个动作位（溢出菜单）
```

## 3 Is this right control?

页面顶部的标题栏用它。只要一行标题加动作位、不要返回语义时也用它（`navigation` 留 `None`）。顶部的页签切换用 `shell::tabs`。底部的工具动作用贴底工具条。

## 4 Geometry / layout contract

```text
frame  Col（高 = ins.top + 栏内容行的高）
└── Stack
    ├── bg       Rect（栏底色，铺满整条）
    ├── inner    Col[顶部安全区留白?, 栏行 Row(高 = 栏内容行的高)]
    ├── 标题与副标题（仅居中形态；另起一层，按文本实宽落在栏的水平正中）
    └── 分隔线?  Divider（厚 1vp，压在栏底沿）
栏行   Row[16vp 留白, 返回键?, 8vp 缝, 标题列(居左形态)?, 弹性余量?, 动作位×n（之间 8vp）?, 16vp 留白]
```

几何（`d` = 密度）：

```text
栏内容行的高        = 56vp；有副标题时 76vp
返回键与动作位      24vp 的图标，垂直居中
末一个动作位的右缘  = 栏宽 - 16vp
标题（居左）        紧跟返回键（或 16vp 起始留白），字号大档 24×48、紧凑档 16×32
副标题              标题正下方 4vp，字号大档 16×32、紧凑档 8×16
标题（居中）        中心与栏的水平中线相差不超过 2 像素；有返回键与动作位时同样居中
```

## 5 State ownership

标题与副标题的文字归应用，经 `TopAppBar::set_title` 换字；返回键与动作位的事件号记在参数里，点击后应用自己对应。

## 6 Focus contract

顶栏不参与焦点。返回键与动作位的焦点归引擎的焦点面（现状未建）。

## 7 Keyboard contract

组件不处理任何按键（引擎没有焦点遍历与激活键，逐键现状同 [Scaffold 规格](BerryUIControl-Scaffold-v1.0.md) 第 7 节）。返回键的硬件键走窗口管理器的返回协议，与本组件的返回箭头是两件事。

## 8 Pointer/touch contract

```text
返回键、动作位    引擎命中目标（图标节点），点击发 Msg::Click { node }
标题与副标题      也是命中目标，点击发 Msg::Click { node }（应用一般忽略）
栏底、留白与栏容器    也是命中目标（矩形与空容器），点击发 Msg::Click { node }（应用一般忽略）
```

## 9 Text/IME contract

不适用。标题、副标题与动作位标签走 `TextBuf`，各上限 64 字节；换字后居中形态自动按新文字实宽重新居中。

## 10 Accessibility semantics

```text
返回键     role = ROLE_BUTTON，label = "back"
动作位     role = ROLE_BUTTON，label = Action::label
标题       role = ROLE_TEXT，label = 标题文字（换字时跟着换）
```

## 11 Theming/token contract

```text
栏底色     TopAppBarSpec::bg，缺省 bg_page
文字       标题 font_primary，副标题 font_secondary，图标 font_primary
分隔线     引擎 Divider 的既有色
```

## 12 API Notes / API Details

```rust
TitleAlign::{Leading, Center}
NavButton::{None, Back}
Action { icon: u16, label: &[u8], on_tap: u32 }
TopAppBarSpec { title, subtitle, navigation, on_back, actions, align, bg, divider }
TopAppBarSpec::new(title).back(on_back).subtitle(s).actions(&a).centered().bg(c).divided()
TopAppBarSpec::bar_height(density)
shell::top_app_bar(ui, parent, tokens, &spec) -> Result<TopAppBar, UiError>
TopAppBar { frame, bg, bar, title, subtitle, back, actions, bg_color, divider, height, bar_height, align }
TopAppBar::hit_back(node) / action_index(node) / set_title(ui, bytes) / center_title(ui)
```

## 13 Examples

```rust
let acts = [Action { icon: icons::STAR, label: b"star", on_tap: EV_STAR }];
let bar = shell::top_app_bar(&mut ui, ui.root(), &tokens, &TopAppBarSpec::new(b"Inbox").back(EV_BACK).actions(&acts))?;
// 事件循环里：
// TopAppBar::hit_back(node) 为真 -> 退回上一页；action_index(node) -> 第几个动作位
```

对应宿主测试：`top_app_bar_leading_and_centered_titles`、`rejects_bad_arity`。

## 14 Tests and evidence

- 宿主：`user/berry-ui/tests/shell.rs`（居左与居中两种落位的几何；换字后重新居中；四个动作位被拒）。
- 上机：迁移后的应用在真屏像素走查里顶栏背景铺到屏幕顶沿、时钟落在标题之上的读数，记在那一刀的证据快照。

## 15 Compatibility / @since

```text
since = S3
channel = in-tree
stability = experimental
capability = none
spec = docs/BerryUIControl-TopAppBar-v1.0.md
```

## 16 Open Questions

```text
标题过长时的截断与省略号
动作位多于三个时的溢出菜单
键盘焦点遍历落地后的激活键
```
