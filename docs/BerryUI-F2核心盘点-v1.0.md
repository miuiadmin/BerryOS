# BerryUI F2 核心盘点

> 【历史归档·2026-12-09 十维整顿标记】GUI F2 阶段盘点快照；组件与跨形态规范以 [跨形态GUI与窗口输入基座标准](跨形态GUI与窗口输入基座标准-v1.0.md) 与 [BerryUI-Shell组件包](BerryUI-Shell组件包-v1.0.md) 为准。

> 版本：**1.0**｜2026-11-08
>
> 定位：GUI F2 的现状盘点、补齐记录与 SDK 最小冻结面。执行序权威是 [GUI框架地基路线-v1.20.md](GUI框架地基路线-v1.20.md)；本文不改 F0..F9 顺序，只说明 F2 的核心事实与出口证据。F3 主题 token、F4 组件、F5 uitest 与 F6..F8 应用迁移不在本文扩面。

## §1 盘点结论

`berry-ui` 已有完整引擎内核雏形，F2 不重写。现役核心面如下。

| 模块 | 现状 | F2 判断 |
|---|---|---|
| `lib.rs` | 定容保留树 arena、代数 NodeId、树增删/props/text/offset/a11y/press-map、布局与渲染门面 | 保留；不新增第三套状态入口 |
| `desc.rs` | Plain Data ViewSpec/Props、TLV AST 双入口、Msg-only 事件、DescBuilder | 继续「声明即数据」；SDK 只 re-export 冻结子集 |
| `layout.rs` | 后序内在测量 + 前序摆放、Measure 缓存、Col/Row/Pad/Grid/Image/Icon/Text、CrossAlign | 已满足 F2 布局面；新增诊断读取，不改算法 |
| `damage.rs` | RectI、viewport 裁剪、K≤8 合并、Σ×1.25 退化、RectSet | 保留；dirty/damage 语义继续单源 |
| `paint.rs` | damage 驱动、遮挡剔除、DisplayList、overdraw 预算、Present 尾命令 | 离屏 golden 继续作为渲染真值 |
| `hit.rs` | topmost 命中、press/click/drag/cancel referee、速度环与锁轴 | 命中 dump 必须委托同一 `hit::node_at` |
| `metrics.rs` | TextMetrics 与 IconSource 供给槽、Monospace/Empty 默认件 | F2 冻结供给缝，不引入主题系统 |
| `frame.rs` | RUN/SETTLE/IDLE、vsync 协商倒数、credits 与提交/呈现簿记 | 保留；F5 已由 Berry Room `render_display_list` 接宿主 |
| `diagnostic.rs` | **F2 新增**：前序布局 dump 与逐点命中 dump | 补齐布局/命中反 mock 证据面 |
| `sdk.rs` | **F2 新增**：最小 SDK facade | 冻结 F4/F5 消费入口 |

## §2 F2 补齐面

### 布局 dump

`Ui::layout_dump(&mut [LayoutDumpEntry]) -> Result<usize, UiError>` 输出：

```text
前序树序
NodeId / parent / first_child / next_sibling
ViewKind / key / depth
父相对 x,y,w,h
视觉绝对 bounds
measured_w/h
layout_dirty / paint_dirty
```

不变量：

```text
输出顺序 = 前序树遍历；
bounds 与 Ui::bounds 同一保留树结论；
dirty 位是引擎内部状态原样投影；
输出容量不足 = UiError::NodeFull，绝不静默截断；
Root 也可 dump，但不参与命中。
```

### 命中测试 dump

`Ui::hit_test_dump(points, &mut [HitDumpEntry]) -> Result<usize, UiError>` 输出：

```text
x/y
Option<NodeId>
Option<ViewKind>
Option<RectI>
```

不变量：

```text
每个点结论与 Ui::node_at 完全一致；
后兄弟优先 = topmost；
Root 恒不命中；
points 数超过输出容量 = UiError::NodeFull。
```

### SDK 最小冻结面

F4 组件与 F5 uitest 统一从 `berry_ui::sdk` 引用：

```rust
Ui / UiMain / UiError / NodeId
ViewSpec / ViewKind / Props
RectProps / CircleProps / TextProps / TextStyle
ColProps / RowProps / PadProps / GridProps
ImageProps / IconProps
TextBuf / Msg / MsgBuf / Axis
CrossAlign / LayoutStat / RectI
TextMetrics / MonospaceTextMetrics
IconSource / EmptyIconSource
FontSource（F5 guest 字形 VMO 档）
LayoutDumpEntry / HitDumpEntry
```

进入或移出该 facade 的规则：

```text
先有值级 host 测试；
保持 Plain Data 或 &mut self 引擎门面；
no_std 零分配；
破坏名字/签名先更新本文接口表。
```

## §3 F2 出口证据

| 路线出口门 | 证据 |
|---|---|
| Host 单测 | `user/berry-ui/tests/diagnostic.rs` 钉布局前序、绝对界、dirty 传播、纯色零重测、topmost、Root 排除、容量满 loud |
| 离屏 golden | `tests/offscreen.rs::golden_cmd_stream_col_scene` 在既有 Col/Rect/Text golden 场景中同时验证 layout dump 与 hit dump，防第二几何真源 |
| 布局 dump | `LayoutDumpEntry` 值级断言；dump bounds 与 `Ui::bounds` 逐项对拍 |
| hit-test dump | `HitDumpEntry` 与 `Ui::node_at` 逐点对拍；重叠后兄弟 topmost |
| SDK 最小接口 | `sdk.rs` 冻结 re-export；diagnostic 测试仅经 facade 构造核心场景 |
| S7 dirty A/B | `--features s7` 全套通过；`set_text` 的 scale 从 `TextProps.style` 单源捕获，不再误读 `TextBuf` |
| 全量回归 | F2 收口命令见 §4 |

## §4 验收命令

```sh
cd user
CARGO_TARGET_DIR=<target> cargo test --manifest-path Cargo.toml \
  -p berry-ui --target aarch64-apple-darwin

# S7 属性级失效 A/B 面同套全测（dirty 语义不能只过默认面）。
CARGO_TARGET_DIR=<target> cargo test --manifest-path Cargo.toml \
  -p berry-ui --target aarch64-apple-darwin --features s7
```

非 Rust 回归仍按仓库主门执行：

```sh
just test-host
just abi-check
python3 tools/gui8-smoke.py --self-test
python3 tools/gui8-smoke.py --layout-selfheal
python3 tools/gui8-smoke.py --normal-boot
bash tools/smoke-image.sh out/berryos.img <AAVMF_CODE> <AAVMF_VARS>
```

## §5 边界

- F2 不引入 Berry Design token；颜色/字号/圆角/间距的收敛面见 [BerryDesign-F3主题与基元-v1.0.md](BerryDesign-F3主题与基元-v1.0.md)。
- F2 不新增 Button/Card/Switch 组件；组件面见 [BerryUI-F4组件第一版-v1.1.md](BerryUI-F4组件第一版-v1.1.md)。
- F2 不把 UITEST 扩成组件 showcase；归 F5。
- F2 不迁移 Settings/Files/Contacts/Photos/Browser；归 F6..F8。
- F2 不把 `berry-nshfont` 删除；该件仍只服务五个迁移前 Native Shell，F9 拆归 gfx/ui 后退役。

## §6 运行时健壮性审计（切片 UI-健壮性-1，2026-11）

只读审计（运行时 panic / 溢出 / 死循环面）后逐条代码核实，修复项均有回归测试；berry-ui 全套 703/703。

已修：
- **Tabs/Seg 数量无上限**：描述层只校验非零与 active 合法，`tab_count=u32::MAX` 让 paint 逐页发命令（段宽 0 也画分隔线）——单帧数十亿次迭代直接卡死。编码（DescBuilder）、解析（parse_node）、`widget_value_ok` 三侧同律拒收 `TAB_COUNT_MAX=64`/`SEGMENT_COUNT_MAX=32` 以上的计数，paint 侧 clamp 兜底。测试 `builder_and_parser_reject_absurd_tabs_and_segment_counts`。
- **LinearTween i64 溢出**：`d * t / dur` 在 dur≈u64::MAX、now=1<<63 时乘法溢出（debug panic、release 回绕）；dur ≥ 2^63 时 `as i64` 变负，`i64::MIN / -1` 两种构建都 panic。改 i128 中间量。测试 `linear_tween_survives_extreme_duration_and_timestamps`。
- **Sheet/Drawer/SwipeItem 极端尺寸**：`height as i32` 对 u32::MAX 成 -1，拖动的 `clamp(0, -1)` min>max 在所有构建 panic。改饱和转换 + i64 clamp。测试 `sheet_and_drawer_tolerate_absurd_panel_size`。
- 视口尺寸变化取消活动触点、NavHost `sync_viewport`、Tabs/Seg 上限（见 `异形屏铰链与多面板设计草案-v0.1.md` §5）。
- **三连点丢消息 → 按压色残留**：一次 pump 缓冲 6 事件，同节点三连点产 9 条 Msg，`MSG_MAX=8` 装不下第三组的 Release/Click；手势槽已释放但 `press_react` 没见到 Release，底色永久残留。现 pump 末尾按 `Gesture::lost_msgs` 增量触发对账：凡手势里已无按下指针的活动按压项一律还原（`reconcile_press_after_loss` + `Gesture::node_is_down`）。测试 `triple_click_in_one_pump_restores_the_pressed_face`（负向验证：去掉对账即失败）。

审计给出、已在第二轮修复（均有回归测试，负向验证过的不另注）：
- **radius_scale 二次缩放**：`radius_px_scaled` 在建 Rect 时预乘 radius_scale，paint 的 `scaled_r` 再乘一次——@1、500‰ 下 8vp 的 Snackbar 半径 8→4→2；初始系数 0 时基准被乘成 0 存进 props，改回 1000 也保持方角。改为只乘密度的 `radius_px`，系数统一由 paint 施加。测试 `radius_scale_is_applied_exactly_once`。
- **reduce_motion 下 sink 空转 / 死 sink 占槽**：动效整体关掉时在飞 sink 立刻交终态并出槽（`set_motion_policy` → `step_motion_sinks(u64::MAX)`），不再依赖宿主渲染；`register_motion` 拒绝已完成的 sink 占槽，`step_motion_sinks` 不再把死 sink 放回。测试 `disabling_motion_finishes_in_flight_sinks_at_once`、`finished_sink_never_occupies_a_slot`。
- **两指共用重采样滑窗**：MOVE 滑窗按指针分窗（`INPUT_PTRS=2`，指针 id 绑定槽，第三指抢槽 0），流断裂只清该指针的窗。审计员说的是"误发 DragStart"——实测 drag 判定走 `note_sample` 原始坐标，真正的后果是 **DragMove 坐标被跨指针插值污染**（B 拖动中夹 A 的静止 MOVE，B 的 x 被拉到 A 的位置：248 → 135）。测试 `two_pointers_keep_separate_resampling_windows`（负向验证：共享窗 x=135 失败）。
- **max_len 收紧按字节硬截 UTF-8**：截断退到码点边界，截断真改了内容按 `Changed` 交付（重存 + 标脏）。帽仍按字节计（与 TEXT_INLINE 同单位）。测试 `cap_truncation_lands_on_utf8_boundary_and_reports_change`。
- **dialog 不避 safe rect**：面板宽度上限与中心改取 `Ui::display_rect`（此前按整幅 frame_size/host 居中，刘海/状态栏/底部导航带下面板压进系统区）；遮罩仍铺满。既有测试从"整幅居中"改为"安全区内居中"。见 `异形屏铰链与多面板设计草案-v0.1.md` §5。

第三轮：
- **bottom_sheet 不避 safe rect / 不锚底**：改为宽 = 安全区宽、高 = 内容 + bottom inset（夹进安全区高）、`frame` 按**实际布局位置算差值**锚到安全区底沿——parent 是 root（RootGuide 已内缩）或 bleed 骨架 frame（未内缩）都落同一绝对位置；此前取整屏宽且要求调用方手工锚底。测试 `bottom_sheet_is_anchored_inside_the_safe_rect`（两种挂法）。
- **vector 缓存键碰撞**（`feature = "vector"`，非默认）：键只用 `text.as_ptr()`，编译器把内容相同的字面量（两处 `b"+"`）合并到同一地址，不同行不同 x 的节点撞键、第二行拿第一行的 x（`Placed.x` 存绝对 x）。键改为 (ptr, len, x, em<<8|tier)。vector_text 5/5。
- **阴影 damage 少报**：gfx 阴影按 damage 裁剪、裁不到就不画，而 UI 的 damage/剔除只按本体矩形——挪动、`set_opacity(0)`、增量提交在右下留旧阴影。gfx 导出单源 `SHADOW_OFFSETS_PX`（(5,9)/(3,5)），UI 新增 `anim::visual_rect/visual_abs_rect`，`subtree_abs_rect`（set_offset/set_opacity/动画偏移的 damage 源）、布局 `snapshot`/`place` 的旧新外界、`set_shadow`、`invalidate`、paint 剔除全部按视觉外界。测试 `shadow_extents_join_damage_and_survive_culling`（负向验证：`visual_rect` 失效即失败——第一版场景里旧新包络恰好盖住旧阴影条、不具判别力，改为向左上挪动后才钉住）。

第四轮：
- **多行 Edit 点击只传 x → 按 y 选行**：行模型（`plan_lines`/行高/滚动）依赖文本引擎测量，输入侧无法独立复现——改为 paint 在 Edit 多行分支每帧记录**命中几何**（`text_edit::EditGeo`：可视行 y 区间 + 字节范围 + 文本区 x/w，经 `Scratch` → `PaintSide` → `Ui::edit_geo`，4 槽按节点复用/轮转），`Msg::Release { x, y }` 据此选行、再在行内按 x 以 `label_text_width` 选最近字界；没有几何记录（尚未绘过）退回单行逻辑。测试 `multiline_edit_tap_selects_the_tapped_row`（负向验证：退回单行逻辑即失败——第一版几何拷回了 `paint_text` 而非 `render_frame_impl`，测试直接暴露）。

第五轮：
- **gfx 8 级 clip 深度**：超帽 PushClip 折 no-op 但不记账，对应的 PopClip 弹出真实的外层 clip（多 pop 提早放宽上层，内容画到外层 clip 之外）；debug 构建还直接 `debug_assert!` 炸。改为 `coalesced_clips` 记账吞 pop，去掉超帽断言。测试 `coalesced_push_clip_swallows_its_pop`（旧代码在 debug 下必撞断言）。
- **Drawer 安全区**：唯一调用方是 appdemo gallery 的 `lane` 子区域，`attach` 内自动锚到屏幕安全区会把 demo 挪出 lane——改为显式 `Drawer::anchor_safe`（按布局差值，root/bleed 两种挂法同位），`attach` 文档写明契约。测试 `drawer_anchor_safe_places_the_open_panel_inside_the_safe_rect`。
- **aarch64 mask 真 tickless 的睡眠迁移角落审计**：睡眠任务是全局链表 + 按 `home_cpu` 的 per-CPU 闹钟（`TIMED_SLEEPERS`，host 不变量钉住）；`home_cpu` 只在唤醒/偷取/入队（带 SGI）与下线排水（改归 CPU0 并清闹钟）时改变，阻塞态不会静默搬家到已 mask 的核——角落闭合（见 `调度彻底计划-v1.2.md` 切片 12 续）。
- **Text 换行**：L5 是有规格无实现的特性（`set_text_wrap` opt-in、box 投影、带 box 的测量、贪心断行、paint/measure 共享 WrapPlan、10 组 host 测试）——多刀工程，`text_wrap.rs` 存档件来自另一条孤儿地基线、不可当现役引用。

第六轮：
- **骨架留白只在构造时读 inset → inset 绑定留白**：键盘弹出（bottom inset 变大）底栏被盖住、旋转出侧 cutout 内容不收窄——根因是 scaffold 把当时的 `insets()` 烧进定尺寸 `spacer`。新增 `pattern::inset_spacer` + `Ui::bind_inset_spacer`（`InsetEdge` + `pad`，尺寸 = 当前有效 inset + pad，登记到 `INSET_SPACER_MAX=32` 的表；`refresh_display_insets` 四边变化时统一改尺寸并标脏，节点删除后登记自动失效，新 `UiError::InsetSpacerFull`）。scaffold 全部 9 处构造点改绑定：顶/底/左右留白、浮动栏四边、FAB 基线（FAB 的 pad = 栏高或浮动边距 + FAB 边距，inset 部分绑定）。测试 `scaffold_spacers_follow_inset_changes`（负向验证：去掉同步即失败）。

第七轮：
- **`reparent` 绕过 Grid/深度约束**：补与 `add` 同源的挂入校验——目标 Grid 已满拒 `BadParent`；深度按"新父链 + **子树高度**"（`subtree_height`，访问数 ≤ N+1 钳制）对 `TREE_DEPTH_MAX` 判 `NodeBad`。测试 `reparent_respects_grid_capacity_and_depth_cap`（旧代码对两种非法 reparent 都返回 Ok）。

第八轮：
- **Text 无换行 → L5 首刀落地**（显式 opt-in）：`Ui::set_text_wrap(node, true)` 登记（侧表 `TEXT_WRAP_MAX=32`，Node 冻结 144B 不能加字段）；`relayout` 摆放趟后 `wrap_replan` 按**父容器内宽**（父是 Row/Grid 时跳过）用与 `intrinsic` 同源的度量贪心断行（拉丁空格后断、CJK 码点前可断、超宽词紧急断、64 行封顶），计划变了标脏再跑一趟收敛；`place` 对已登记 Text 取 w = min(最宽行, 可用宽)、h = 行数 × 行高；paint 的 Text 分支拆成 `emit_text_line` 逐行切片发射（矢量/点阵两路共用，行距 = meas_h）；文本（指纹）或父宽变化自动重测；关掉回单行。测试 `tests/text_wrap.rs`（断行 + 每行一个 glyph run + 父宽跟随 + 文本变化重测 + 关闭复位 + 拒非 Text）与 `layout::wrap_tests`（拉丁/CJK/紧急/空）。与 L5 规格的差距见该文档修订注。

第九轮：
- **栏把 inset 烧进高度 → 栏的 inset 部分绑定**：顶栏/导航栏/底栏的 `total_h = bar_h + inset` 改为 frame/inner 高度随内容（`h: None`）+ `inset_spacer`，背景仍铺满整栏含 inset；键盘弹出底栏变高、状态栏归零顶栏收缩（测试 `app_bars_follow_inset_changes`：内容区净变化 = 底部增量 − 顶部增量）。`page` 旧配方的顶/侧/底留白同样改绑定；其浮动栏四边、FAB、`app_bar_with_inset`/`bottom_tabs_with_inset` 仍是构造期读 inset（旧配方，待退役或同刀改）。

第十轮：
- **`rotate_display_cw` 不旋转 topology**：此前只转 cutout 特征（`display_area.rotated_cw`），面板矩形/铰链带留在竖屏坐标——旋转后 `hinge_band()`/面板命中错位。新增 `DisplayTopology::rotated_cw(frame_h)`（rect (x,y,w,h) → (H−y−h, x, h, w)；面板 inset 随边转 上→右/右→下/下→左/左→上；密度、铰链角不变），`rotate_display_cw` 同步旋转 topology 并刷新 `panel_insets`。测试 `rotate_display_cw_rotates_the_topology_and_panel_insets`（上下双板+横铰链 → 左右双板+纵铰链，inset 随边）。有效 inset 的四边仍由 `DisplayArea::select` 的分区策略表达，不在本刀。

第十一轮：
- **Text 换行接入 dialog**：标题/正文登记换行（`Dialog` 新增 `title`/`body` 字段），长标题/正文按面板内宽断行，不再单行溢出被裁。测试 `dialog_long_title_and_body_wrap_inside_the_panel`。首个生产消费点；launcher 列表项/标题等仍单行。

第十二轮：
- **guest 应用整批编不过（仓库级既有破损）**：`Insets` 加 `hinge` 字段时 7 个 guest 应用（messages/settings/camera/contacts/files/berry-term/browser，共 16 处 `berry_ui::Insets { … }` 初始化）漏改，在真实目标 `aarch64-unknown-linux-musl` 上全部 `E0063`——此前下游检查只跑 host 目标的 6 个 crate，guest 目标从不在清单里。补 `hinge: None` 后 7/7 可编译。随后把缺口做进门禁：`tools/check-guest-apps.sh`（`just check-guest-apps`）——user/bins 每个 crate 按**实际发布目标**过 `cargo check`：no_std 组（user 工作区 members 里的 bins/*）一次走 `aarch64-unknown-none`，musl-std 组逐 crate 走 `aarch64-unknown-linux-musl`；svcmgr 的 build script 依赖 `just build-user` 产出的 .bap，缺则跳过并打印原因；appstub 的 ELF 构建面已退役（Justfile GUI-8），显式豁免。首轮全量结果：no_std 组 9/9、musl 组 45/45、豁免 1。
- `page` 旧配方：`app_bar_with_inset`（messages 在用）与 `bottom_tabs_with_inset`（两种树形：有背景层 = stack+inner，无层 = 栏直挂 parent）改绑定留白；`page` 的浮动栏四边/FAB 仍构造期读 inset。

第十三轮：
- **长文本压过右邻（引擎级）**：探针坐实 Text 盒不被父宽夹（60 宽 Col 里 320px 文本盒）且字形发射无裁剪（40 glyph 全发、xmax=312）——桌面格子长应用名、gallery caption 都会越出内容盒。修：① `final_size` Text 盒 = min(固有宽, 可用宽)（BoxConstraints 向下投影的 Text 侧，L5 §2）；② paint 单行文本超盒时**尾省略**（预算 = 盒宽 − "..." 宽，最长前缀 + "..."；矢量/点阵同源测量 `text_line_w_px`）并整段 `PushClip` 裁到盒（只在溢出时发生，测量取整误差也不越界）。证据：`text_wrap.rs` 两个测试改为断言夹宽 + 省略 run（`(0,0,12),(96,0,3)` 带 clip/unclip；`"hi there"`@60 → `(0,4),(32,3)`）；gallery2 `pat_listitem_5state` 金样**有意重钉**——像素级对比证明旧图 caption 字形画到 x=441 越过 20px 内边距内容沿（440），新图尾省略在盒内。同刀推广到控件标签：`emit_widget_text`（Button/Tabs/Seg 等 15 处调用面）标签比区域宽时同套尾省略 + 裁到区域（`widget_label_w` 与发射同源测量），Button 盒宽也夹到可用宽（背景随盒收缩）；固定尺寸控件（Toggle/Slider/…）保持固有尺寸。测试 `button_label_ellipsizes_when_squeezed`（60 宽 Col 里 24 字符标签 → 盒 60×48、`A ve` + `...`、带 clip/unclip）。
- ktest 墙钟审计收尾：`test_smp_lazy` L3 **不依赖**主机速度/停顿——`ewma_fold_multi` 衰减按整窗量化（不足一窗按 1 步 7/8，ewma<8 强制 −1），每次 fold 必有进展；"时钟粒度异常？"是误导性措辞，未改。

第十四轮：
- **Row 溢出（引擎级）**：探针坐实 200 宽 Row 里第二个宽按钮落到 x=208/w=192——整个在 Row 外。修：`w: None`（内容自适应）的 Row 盒宽 = min(内容宽, 可用宽)，非弹性子项再夹到**剩余空间**（内宽 − 游标；Android LinearLayout 同律）；显式 `w` 的 Row 是**轨道语义**（SwipePager 横向轨道：页定宽越出 + `set_offset` 平移，源码注"v1 免 clip"），盒与子项允许越出——首版一刀切被 `swipe.rs` 的"页 2 横排步进 = 页宽"拦下，故收窄。测试 `row_without_explicit_width_keeps_children_inside`（两宽按钮不越沿 + 显式 w 轨道页 x=0/200 全宽）。剩余空间为负时子项宽 0（先到先得，不越界）——没有 flex-shrink，调用方要给权重或短标签。**续**（显式 w 的 Row 使用点逐一核对：widgets 进度条轨道 ×2 有界、launcher switcher 卡片标题行 `w: Some(cw)` ×4 是固定宽容器而非轨道）：规则再精细化——夹不夹看**子项是否声明宽**：声明了 `w: Some` 的子项（Rect/Col/Row/Grid/Image/Icon——pager 页、进度条 fill）保留声明宽（轨道语义），无声明宽的子项（Text/Button/内容自适应容器）在**任何** Row 里都夹到剩余——switcher 卡片长标题由此收口（无需改 launcher）。测试补"显式 w 轨道 + 轨道后无声明宽长 Text → 夹到耗尽的剩余 = 0"。
- x86 矩阵在 ktest 加固 + 唤醒 boost 后复跑：5/5 PASS（跨架构回归闭合）。

第十五轮：
- **dialog 按钮放不下时竖排**（Material 同律）：此前 `w: Some(inner_w)` 的按钮行里第二个按钮被夹到剩余近乎归零。新增 `Ui::button_width(label)`（与 `final_size` 的 Button 公式同源：标签宽 + 横向内边距，取最小宽），dialog 据此在构造期决定横排/竖排（两标签 + 缝 > 内宽 → 纵向列、保持构造序 cancel→confirm）。测试 `dialog_stacks_buttons_when_they_do_not_fit`。**被测试拦下的一次尝试**：让 Button "吃满可用宽"以使竖排按钮等宽——Col/Stack 里的按钮（设置页 Save、OK）本就是内在尺寸设计，9 个既有测试反对；回退为"只夹不拉"，竖排各按钮内在宽左对齐。
- 帧节奏 boost 挂点评估：sched `frame_token` 池只有 ktest 调用、无生产调用点（SDK 的 `frame_token` 是 GPU 协议回调令牌，另一物），内核也无干净的"帧提交"入口——不接，避免死代码。

第十六轮：
- **交叉轴拉伸 opt-in：`Ui::set_fill_width(node, true)` / `fill_width(node)`**——上轮"竖排按钮不等宽"的精确解法：默认叶子（Button/Text）只夹不拉（Col/Stack 里的按钮是内在尺寸设计），显式登记后在父给的交叉轴可用宽上吃满。存储落 Node 的 `gen(2)+alive(1)+kind(1)` 之后的 4 字节对齐填充位——**Node 仍 144B**（编译期断言钉住，字段数 19→20，§2.2 的尺寸冻结不变）。dialog 竖排时两按钮登记 → 等宽满内宽；横排不登记。测试 `dialog_stacks_buttons_when_they_do_not_fit` 补等宽与标志断言。**过程勘误**：正则批量给 `kind:` 行后插字段时误伤 13+7 处 `ViewSpec` 字面量，改为只跟 `alive:` 行（Node 字面量判据）重插；结构体字段本身一次脚本内未落盘（内存替换被后续重读覆盖），编译报错后补回——两次都是我的脚本纪律问题，实现无影响。

第十七轮：
- **补间改目标语义（对标 iOS UIView 动画 / Android Animator）**：审计发现 `anim_add` 只找空槽插入——同一 (node, prop) 上的两条补间每帧按槽序互相覆盖、旧的结束后还会跳回去、僵尸动画占满槽；弹簧路径有 `retarget`，补间路径没有。**契约不变**：`anim_add` 仍是"共存"（容量 16 槽、Reduce Motion 两表、子树回收三组既有测试以此为契约，改默认是破坏性变更，不顺手做）。新增两个显式面：`Ui::anim_replace(a)`——顶掉同键在跑补间后入场、`from` 按调用方（跳到 from 是契约）、同键不算并发不吃并发帽；`Ui::anim_add_from_current(a, now_ns) -> bool`——以旧补间在 `now_ns` 的呈现值为新 `from`（未起跑取 from、过期取 to、中间按缓动插值；多条同键取最后一条——上一帧的赢家），无跳变改目标，返回是否发生了从呈现值起跑。弹簧与补间分面不互删。测试：`anim_replace_drops_same_node_prop_tween_but_keeps_others`（另属性不被误删）、`anim_add_from_current_starts_at_present_value_without_jump`（起点帧 5 → 终点 30；无旧补间时等同 `anim_add`）；背压测试补"同键替换不吃并发帽"。默认 730/730、vector 785/785。
- **调用点审计（已闭合）**：berry-ui 生产路径没有构造补间的辅助（只有测试），下游 `berry-appshell`（启动器五模块）零 `anim_add/spring_add` 调用——今天的应用代码里不存在同键重入；新面留给未来的对话框/页面转场动画使用。`anim_add_from_current` 的呈现值取"最后一条同键"而非逐条合并，多条同键共存的应用代码仍应先清理。下游 `berry-appshell` 测试全过。

第十八轮：
- **弹簧侧运动 API 对称补齐**：`spring_add` 仍是"共存"契约（两条同键弹簧互相拉扯），新增 `Ui::spring_replace(sp)`（顶掉同键在跑弹簧后入场）与 **`Ui::spring_retarget(node, prop, target) -> bool`**（iOS 式：同键有在跑弹簧则就地 `retarget`——保留当前位置与速度，不占新槽、不吃并发帽；无此键返回 false 由调用方决定是否 `spring_add`）。读面 `Ui::motion_counts() -> (补间, 弹簧)`。测试：`spring_replace_drops_same_key_and_keeps_others`（终值 -10/30 ±1）、`spring_retarget_keeps_position_and_velocity_in_place`（30→90 ms 中途改目标 -40，位置连续、最终收敛 ±1）。默认 732/732、vector 787/787、appshell 200/200。**未修（留档）**：与补间侧一样，今天的应用代码没有弹簧直接调用点；弹簧静止阈值 ±1px 是既有行为（终值断言按 ±1 写）。

第十九轮：
- **惯性滑动（fling）审计——结论是"没有可挂的容器"，不是漏接**：`hit.rs` 在 `DragEnd{vx, vy}` 已算好释放速度，但 live 栈里没有任何消费者。**勘误（第二十轮）**：上轮说"没有纵向滚动容器"是按 `ScrollView` 名字搜漏了——live `ViewKind` 里有 **`Scroll`/`List`** 声明式原语（`ScrollProps{content_height, offset_y}`：布局把子上移 offset_y、paint 期 `clip_here` 裁剪、hit 期按视口裁剪；flex/gallery2/opacity/page_bg/scroll_hit 有测试）。真正缺的是**手势/惯性控制器**（Scroll 版的 SwipePager）：DragStart/Move 跟手、DragEnd 起弹簧、触摸停下惯性。`SwipePager` 横向翻页在 `DragEnd` 已消费 `vx` 做弹簧收尾；启动器 recents 是 0..1 的轮播参数。带 `ScrollView` 的 `widgets.rs` 是**归档孤儿件**（头注释：不参与编译、勿当现役代码审计）——本轮一度把 fling 写进了它、732/732 全绿却毫无意义，已 `git checkout` 恢复。要在 live 栈补 fling，先得在 `components.rs` 落一个真正的 ScrollView（Clip + 内容 + `set_offset`），且需要显示环境验证手感——留档。**顺带落的 live 面**：`Ui::paint_offset(node) -> (ox, oy)`（读动画/弹簧写到此刻的偏移）、`Ui::cancel_motion_of(node, prop) -> usize`（同键补间+弹簧一并撤，新触摸停下惯性用）；测试 `paint_offset_reads_anim_value_and_cancel_motion_of_stops_it`。默认 733/733、vector 788/788。

第二十轮：
- **滚动审计勘误 + 控制器设计留档**：live 栈有声明式 `Scroll`/`List`（见第十九轮勘误），缺的是手势/惯性控制器。设计取舍：① 跟手与惯性走**子节点 paint 偏移**（`set_offset`/弹簧 `OffsetY`——Transform 型不重排，每帧零重布局；Scroll 的 paint/hit 裁剪罩住子树）而非每帧改 `ScrollProps.offset_y`（布局偏移，每次重排）；`ScrollProps.content_height` 仍声明内容高供边界/可访问性用。② 边界 = `content_height − 视口高`，视口高来自父容器分配（Scroll/List "容器随父填充"）。③ 控制器形制对齐 `SwipePager`（`attach(ui, parent)` + `on_msg(ui, &Msg)` + 每帧 `tick(ui)`），fling 参数复用第十九轮草稿（`FLING_MIN_PX_S=120`、`FLING_TAU_MS=250`，弹簧保留释放速度）。**本轮已落地**（落在新模块 `scroll.rs`——`components.rs` 的纪律是"零新状态"，有状态的控制器与 `SwipePager` 一样独立成模块）：`ScrollController::attach(ui, parent, viewport_h)` 套一个**定高 Col 框架**再挂 Scroll（Scroll/List 是"随父填充"容器，`content_height` 只是测量回退值不是盒高——首跑盒高 = 根的 200 即证），`sync_bounds` 以 Scroll **实际盒高**为视口、内容实际高算边界；`on_msg` 接管内容子树内的 `Drag*`（`Ui::is_within` 判子树，新增）；跟手走 `set_offset(content, 0, -offset)`；释放 `fling_from(vy)` 起弹簧 `OffsetY`（初速 = 释放速度，目标 = offset − v×τ 夹边）；`tick` 每帧把弹簧值读回 offset、弹簧结束即停；新触摸/`scroll_by`/`scroll_to` 都 `stop_fling`（以弹簧此刻那格为准，`cancel_motion_of`）。测试 `tests/scroll_fling.rs` ×5：视口/边界/子树判定、跟手与两端夹边、释放惯性到投影目标（800px/s×250ms → 夹到 200）、惯性中触摸停在当前格 + 显式滚动停惯性、**真实手势 referee 端到端**（按下点须在视口内——Scroll 的 hit 裁剪；行须登记按压）。默认 738/738、vector 793/793、appshell 200/200。**边缘回弹（rubber-band）已补**：拖拽维护未夹的 `raw`，视觉偏移 = 阻尼后（`OVERSCROLL_RESISTANCE_PERMILLE=500`），逻辑 `offset()` 始终夹在边界内；松手在越界时走同一条弹簧路径 `spring_back`（初速减半）弹回边界，否则才 `fling_from`；回弹途中再按 → `stop_fling` 以当前格夹回边界。读面 `visual_offset()`/`raw_offset()`/`overscrolled()`。测试 `drag_past_edge_rubber_bands_and_springs_back`（顶边下拉 40 → 视觉 -20 → 弹回 0；回弹中再按夹回；底边到 max 后上拉 → 视觉 max+20 → 弹回 max）；夹边测试改为显式覆盖"越界 → 弹回 → 新触摸停"。默认 739/739、vector 794/794。**横向变体已补（第二十一轮）**：`ScrollController::attach_axis(ui, parent, viewport_len, ScrollAxis::Horizontal)`——框架定宽 + 内容 Row + 沿 `OffsetX` 滚动；`on_msg` 只接管与滚动轴一致的 `DragStart`（referee 已锁轴，另一轴留给父容器如 SwipePager）。踩出两条引擎事实并留档：① `ScrollProps.content_height` 是 Scroll 的测量高，横向给 0 会把子摆成 0 高（盒高 0、什么都看不见）——两轴都用 viewport_len 起步（横向视口 = 方形）；② 内容 Row 的**盒**被 Scroll 夹到视口宽，格却排到更远（盒 100、第三格 x=200）——真实延展用新增的 `Ui::content_extent(node)`（直接子项 max(x+w)，x/y 本就是父相对），控制器边界取盒与延展的较大者。测试：`horizontal_variant_follows_fling_and_locks_axis`（轴锁、跟手、惯性到夹边、越界回弹）、`horizontal_hit_clips_to_viewport_while_offset`（滚到 100 视口外不命中第三格；滚到底命中——命中面随偏移同步）。默认 741/741、vector 796/796、appshell 200/200。**勘误（同日）**：曾把盒高 0 归因于"Row 的 `cross: Stretch` 在无定长竖向时算 0"——复验（cross 改回 Stretch，8/8 仍过）证明因果是 ① 的 `content_height=0`，Stretch 无辜；Row 保持 Stretch（格拉满视口高，横向列表通常想要）。**滚动条指示器 `ScrollIndicator`（第二十二轮）**：Scroll 的第二个子节点（叠在内容之上），命中透明；拇指长 = 轨道²/内容长（夹 [24, 轨道]），位置 = offset/max × (轨道 − 拇指)，另一轴贴边内缩 1px；`update(ui, sc, visible, now)`：显示时立即不透明 + 跟手（`set_offset`），静止时一条 `anim_replace` 的 **`AnimProp::Opacity` 255→0 淡出**（240ms QuadOut；**第二十三轮把 Opacity 做成动画属性**——paint 型，不重排不偏移，每帧伤及子树；值写 Ui 的 opacity 侧表，与 `set_opacity` 同语义：255 = 无条目、侧表满丢本帧写入下一帧再试；`tick`/`spring_tick`/`apply` 增 `opacity`/`opacity_n` 出参，`visible_value` 夹 0..255，`AnimKind::Paint` 新增；测试 `opacity_tween_writes_side_table_with_damage_and_clears_at_255`）。首版是沿轴"滑出视口"（当时 Opacity 不可动画），现改真淡出；重复 `update(false)` 不重启；再显示 `cancel_motion_of` 回跟手位；内容不超视口时 no-op。这是 `anim_replace`/`cancel_motion_of` 的第一个生产消费者。测试 ×2（跟手三点、滑出途中、不重启、终点、再显示；内容不超视口 no-op）。**嵌套滚动轴分割（第二十四轮，启动器结构集成契约）**：横向 `SwipePager` 的一页里嵌纵向 `ScrollController`，经真实手势 referee 喂事件——纵拖（上滑）列表接管、pager 不接管（页不翻、offset 增）；横拖 pager 接管、列表不接管（offset 不动）。两侧契约本就各自成立（SwipePager 拒非 X 轴、ScrollController 只接与滚动轴一致的 DragStart），这条测试把它们钉成**互不抢**的集成契约：`nested_scroll_in_pager_splits_axes`（按下点须在 Scroll 盒内——嵌套后 Scroll 被页 Col 居中到 x=50..150，首版按 40 按下打空）。默认 745/745、vector 800/800、appshell 200/200。上轮留档的缺口（pager 接管横拖期间列表惯性继续滑）**已修**：落在列表子树内的**任何触摸**都先 `stop_fling`——另一轴的 `DragStart`（停完再让给父容器、不接管）与未成拖拽的 `Press`（不消费，行的点击照常）；列表外的触摸不碰列表。测试 `foreign_axis_drag_and_plain_press_stop_fling_without_consuming`；嵌套端到端测试的横拖段也改成**列表惯性中**横拖（真实 referee：快纵拖起惯性 → 横拖 → pager 接管、列表停惯性、offset 不动）。默认 746/746、vector 801/801（上轮）、appshell 200/200（上轮；本轮磁盘告急只跑了默认变体——新测试不含文字，vector 路径无差异）。**代码审阅（磁盘告急、无法构建的一轮，只读不改）**：核过 `set_offset` 同值短路（指示器每帧 `place` 静止时零代价）、异轴 DragStart 后 DragMove/DragEnd 因 `last=None` 正确让出、回弹途中触摸按 iOS 即停（瞬间贴边，不做动画）。留档一条边界：**内容在惯性中途变短**（如行被删）——`sync_bounds` 会夹住 `offset`，但弹簧目标仍按旧 max 算，到弹簧结束前可能短暂露出空白；未修（需要内容变更时主动 `stop_fling`，调用方契约）。**边界**：手感参数（τ=250ms、阈值 120px/s、阻力 500‰、指示器 240ms）未经显示环境调校；`ScrollProps.offset_y` 与控制器混用由调用方自负；横向视口高只能 = viewport_len（方形），要非方形需调用方自己套框架后用 `Scroll` 原语。

第二十五轮：
- **`PullToScroll`：可滚动列表 + 下拉刷新的 iOS 式仲裁**（live 组合件，`scroll.rs`）。审计：live 的 `pattern::Refresh`（appdemo 在用）在条带内**无条件认领**纵拖，与 `ScrollController` 同抢 Y 轴；iOS 规则是列表在顶时下拉才触发刷新、否则滚动、刷新进行中列表照常可滚。实现：`ScrollController::at_top()`（offset 0 且无向上惯性）；`PullToScroll::attach(ui, parent, viewport_h, &Tokens, on_refresh)` 在 `Refresh.content` 里挂 `ScrollController`；`on_msg` 在 `DragStart(Y)` 时按 `!(at_top && !refreshing)` 分流到列表或 Refresh，一旦分流本次拖拽内固定；列表里的 `Press` 先经过列表（停惯性）且不被消费。踩点：`Refresh::on_msg` 的 `DragEnd` 返回的是**是否触发刷新**而非是否处理——测试断言曾把它当"处理"误判。测试 `pull_to_scroll_arbitrates_by_top`：在顶下拉 30 → Refresh 认领、指示器露出、释放回弹；滚到 80 后下拉 → 列表回到 50、指示器不动；回顶再下拉 → Refresh 再认领。 berry-ui 默认 747/747、vector 802/802、s7 761/761、appshell 200/200；appdemo/launcher（musl）构建通过。**第二十六轮：appdemo 接线尝试——因节点预算撤回；仲裁改对**。先接了 appdemo（gallery 加 PullToScroll 格 + main.rs 分发/帧循环/指示器），musl 构建通过，但 berry-ui 的 `gallery_text` 首屏金样测试把它拦下：**`NodeFull`**——appdemo 的 gallery 是 `UiMain` 512 节点帽的满配消费者，基线只剩 **12** 个节点（测试要求加完后仍 ≥ 8），而一个 PullToScroll 格最少 13 个（Refresh 栈 4 + ScrollController 3 + 行…）。这意味着真机 appdemo 启动也会 NodeFull——只经编译验证果然不够。**撤回**（gallery/main 两处反向撤销，残留 diff 核对为其他会话的渲染路径改动）；要不要为它腾节点（合并 kind 节建树等）是 owner 的决定，留档。顺带把 `ScrollIndicator` 加了 `Copy`。**仲裁改成正确的 iOS 架构**：首版在 DragStart 按 `at_top()` 把整次拖拽交给 Refresh——库级测试复刻 appdemo 分发顺序时抓到"在顶手指上滑，列表不滚"（Refresh 吞上滑）。现在**列表独占拖拽**：Drag* 全由 ScrollController 处理（回弹让 raw 在顶越界为负），每次 DragMove 把 `pull = max(0, −视觉偏移)`（阻尼后的量，与内容同步）镜像成 Refresh 的合成 DragMove（指示器随拉出量露出），DragEnd 两者都收——Refresh 按自己的阈值/速度判定触发；任何落在列表里的按下先经列表（停惯性）不消费。测试 `pull_to_scroll_list_owns_drag_and_refresh_mirrors_pull`（在顶上滑也滚；在顶下拉 raw −30/视觉 −15 → 指示器露出 ≤15；未越阈回弹藏回；不在顶下拉不动指示器；从 50 一路下拉越界后露出；Press 不消费）与 `gallery_dispatch_order_pts_then_page_refresh_then_page_scroll`（库级复刻 appdemo main.rs 的分发顺序：pts 先 → 页级 Refresh → 页级拖滚兜底；拖列表不动页级指示器、拖页级格不动列表）。berry-ui 默认 748/748、vector 803/803（金样回钉值未变）、s7 762/762、appshell 200/200、appdemo/launcher musl 构建通过、launcher host 46/46。**边界**：PullToScroll 仍无生产消费者（appdemo 节点预算）；Refresh 的"越阈"与列表的越界回弹是两套手感参数（旧句"在顶手指上划被 Refresh 吞掉"已随列表独占拖拽的仲裁消失）。

第二十七轮：**launcher 的 Apps 页不会滚动——量化并先做零节点修复**。审计：`syspages::build_apps` 的 `rows_n = clamp((h − tab_bar − fixed)/pitch, 1, 8)`，`apply_filter` 只把注册表里**前 rows_n 个**匹配项放上_row；放不下的应用不可达且界面无提示（唯一缓解是四个首字母筛选词；"search apps" 是占位）。算术复刻（非运行；DENSITY 按 1）：800×512 大档只放 3 行——12 个应用到达 6/12，同首字母超 3 个的其余全不可达；720×1280 / 480×800 紧凑档 8 行到 12/12。正解是 ScrollController（+3 节点：框 Col/Scroll/内容 Col，List 现有）+ frameloop 给列表子树的 Y 锁轴拖拽路由 DragMove/DragEnd/Press（与 switcher/翻页的 X 轴由 referee 锁轴分割）——但 launcher 切系统页已会 NodeFull（desktop.rs 测试里有"卸 pad 腾位"循环），节点预算与输入路由是前置决策，留档给 owner。**本轮零节点修复**：`AppPage.note`（原静态 "fixed filters" 注记节点）在 `apply_filter` 里按"桶内匹配数 − 已上行数"改写为 `+N more - narrow with filters`（无截断保持原文），让用户知道有应用被藏以及下一步是筛选词；`note_bytes` 纯函数 + 单测（0/5/42）。顺带发现 launcher 目录下的 `src/icons.rs`/`status_icons.rs` 是**孤儿件**（launcher 用的是 `pub use appshell::icons`）——误改过一次后已 checkout 还原。launcher host 47/47、musl 构建通过。**边界**：注记只是诚实提示，不是可达性修复；注册表在主机测试里恒为空，溢出路径只有纯函数单测、没有端到端。

第二十八轮：**无弹簧档下的列表惯性/回弹——从"当帧瞬移"改为补间降级**。审计：`Spring::tighten` 在 `budget.springs == false` 时把 cap 压到 0 ns → 弹簧下一帧 snap 到终点；`ScrollController` 的 `fling_from`/`spring_back` 都走 `spring_replace`，于是在省电/减动效档（如 `POWER_MODE_DIM`）下一次几百像素的惯性是当帧跳变——比短补间更伤眼，也不是该档的本意（该档 `enabled` 仍为真、补间照跑、只是 `transition_cap` 150 ms）。修：两处按 `ui.motion_budget().springs` 分流——有弹簧走原路；无弹簧改 `anim_replace`（惯性 3τ=750 ms QuadOut、回弹 240 ms，`start_ns` 锚到新增的固有读面 `Ui::now_ns()`——引擎无钟，取最近帧时刻）；`tick` 的终止判据从"全局弹簧数为 0"改为新增的 `Ui::motion_active_on(node, prop)`（本节点本属性是否有在途运动——否则换成的补间会被当帧判终止）。测试 `no_springs_tier_fling_and_back_fall_back_to_tweens`：DIM 档下惯性是补间（`motion_counts()==(1,0)`）、≥3 个中间帧、到达投影目标 140、用时 ≤3τ（实测 ~145 ms：被该档 transition_cap 压短——仍非瞬移）；回弹 240 ms 补间多帧回 0。berry-ui 默认 749/749、vector 804/804、s7 763/763（一次 nextest "leaky" 提示，复跑 ×2 未再现）、appshell 200/200、launcher host 47/47、launcher musl 构建通过。**边界**：（已收）补间时长显式按该档 `transition_cap_ns` 夹（`FLING_TWEEN_NS.min(cap)`，读码一眼见帽；测试断言"帽 + 一帧"内到达）；观感无显示环境验证。

第二十九轮：**异形屏适配审计（零改动，留档）**。现状：词表、管线、消费三层齐备——`berry-ui` 有 `insets()`/`InsetEdge`/`inset_spacer`/`bind_inset_spacer`（host 测试 display_area/offscreen 等），`berry-guiproto` 有 `WmInsets { status_top, nav_bottom, cutout_left/right, ime_bottom, hinge, src }` 与 `WmConfigureMetrics.safe_*`，launcher `reflow.rs` 已消费 `cutout_left`（`left: desk.x.max(ins.cutout_left)`）。**缺的是真值源**：gui-wmd `table.rs` 的 insets 只从可见 SYSTEM 窗口的有效矩形推导 `status_top`/`nav_bottom`（`src=STATUS|NAV`），`cutout_*`/`ime_bottom` 恒 0——guiproto `insets.rs` 头注也如实写着"IME/cutout 只有词表，没有真值源时恒不授予"。接入路径评估：present `GETINFO` 应答是定长 24 B，只剩 `[21]` 与 `[22..24]` 三个保留字节，装不下四个 cutout 值 → 应走 **add-only 新 op**（`PresentReq::Insets`，24 B 应答 `top/bottom/left/right: u16 + src`，不抬 `VER_PRESENT`），由 guifbd 应答；真值来自平台配置：QEMU/真机都缺面板 cutout 描述（GOP/EDID 不带），现实源是 fw_cfg `opt/berry/cutout`（`T,B,L,R`）或 rootfs 配置——用户态目前**没有 fw_cfg 读面**（`berry-sys` 无、`kernel/src` 只有内核侧 `fwcfg::find_file`），需新增一个通用平台配置读 syscall（触及 syscall 号表/face 版本/"42 号全表 icount" ktest）。三层 + 系统调用面 + 无镜像级运行验证手段（不碰 `out/`）→ 本轮不做，留 owner 决定优先级。**续：用户态 fw_cfg 读面是 ABI 治理项**——syscall 号表单源 `tools/abi.toml`、生成 `kernel/src/abi_gen.rs`（勿手改，`just abi-gen`/`just abi-check` 守卫），预算四元组 nr_total=49 / nr_defined=53 / nr_registered=52 / **nr_ceiling=53**（ADR #11 帽，生成器执法）：新 syscall 必须抬帽 = owner 决定。若做：`abi.toml` 加 `platform_cfg_read(name_ptr, name_len, buf, buf_len) -> n`（按名读 `opt/berry/*`，`copy_to_user`，EL1/EL0 同权）→ `just abi-gen` → `syscall.rs` 派发（`fwcfg::find_file` + 顺序读）→ svcface 类注册（class_of 全表钉板）→ ktest（读 `opt/berry/demo-face` 自验：fw_cfg 注入 `off` 时回 4 字节 `off\n`…）→ guifbd `PresentReq::Insets` 应答 → wmd `cutout_*` → launcher reflow（已消费）。

第三十轮：**Apps 页"不可达应用"注记——端到端补齐 + 读屏标签随筛选同步**。此前只有 `note_bytes` 纯函数单测（主机测试里注册表恒空）。做：① appshell `icons` 加 doc-hidden 测试钩子 `install_registry_for_tests`（首装定局，同一测试二进制只装一次）；② 注记节点进无障碍表（`ROLE_TEXT`），`AppPage` 跟踪 `note_text/note_len`，launcher 的 a11y+press 联合表重建（`rehang_view` 的 sys 页分支）把注记一起回填——读屏也能听到"有 N 个应用被藏、去筛选"（add 数组 +1）；③ 端到端测试 `apps_note_reports_hidden_apps_end_to_end`：12 个合成应用、800×512 主机布局只放 1 行 → ALL/A-F 桶注记 `+11 more - narrow with filters`，G-M 桶 0 匹配 → 回原文，切回 ALL 再现。踩点：首字母桶按 **id 首字节**（不是 label），合成 id 小写 `app00` 全落 ALL 桶——测试里改成 `App00`；a11y 标签由 `rehang_view` 重建而非 `set_text` 同步，测试须与 `apps_filter_refreshes_a11y_and_press_rows` 同序调 `rehang_view`。launcher host 48/48、musl 构建通过、appshell 200/200。**边界**：仍只是诚实提示不是可达性修复。（已收）a11y 表帽 `A11Y_MAX=40`（桌面树实需 34）：测试加余量断言，并补 1080×1920 近满配（主机布局 7 行 + 4 筛选词 + 列表 + 注记）的装得下断言——注记本身占 0 新节点。另：安静镜像 120 s 内 `STUCK-W` 每个等待者只报一次（dpg_pager/dpg_flt/dpg_press 等无截止等待各 1 行），不是周期噪声。

第三十一轮：**ScrollController 手感边界——原地停住 / 抬手回弹 / 取消清追踪**。审计 `on_msg` 抓到两处：① `Msg::Cancel` 完全没处理——referee 判系统手势/多指等取消拖拽后 `last` 残留、越界内容**卡在橡皮筋位置不回弹**；② `stop_fling` 把 raw **夹回边界**——从越界回弹中途抓住/按下会可见跳变（raw −100 → 0 一帧跳 50 px），旧测试甚至把它钉成了"新触摸停下回弹并夹回边界"。修（iOS 手感）：新增 `unrubber`（rubber 的逆映射，越界段 ×2）；`stop_fling` 改为**原地停住**（画面位置不变、raw 取逆映射）；Press = 按住（停、不回弹），新增 `Msg::Release` 处理 = 无拖拽抬手时越界段回弹（iOS 的"按住暂停、抬手继续"）；新增 `Msg::Cancel` 处理 = 清追踪 + 越界段回弹（追踪中才消费，孤儿 DragMove/DragEnd 不消费；界内取消留在原位）；DragStart 中途抓惯性走同一原地停住——之后的拖拽从橡皮筋位置 1:1 经越界段回来（手指行程 2:1 消耗在越界段，也是 iOS 行为）。测试：两个旧测试改到新语义（`drag_follows_finger…` 回弹落定再开新拖；`drag_past_edge…` 改钉"原地停住不夹回、画面不跳变、raw = 逆映射、松手回弹"），新增 `press_pauses_rubber_spring_back_in_place_and_release_resumes`、`cancel_clears_tracking_and_springs_back_overscroll`。踩点：不变量是**画面位置**（弹簧当前值）不变，不是 raw 派生的 `visual_offset()`——回弹途中 raw 要到 tick 才更新，首版断言拿 raw 派生值比画面值差了半程。berry-ui 默认 751/751、vector 806/806、s7 765/765、appshell 200/200、launcher host 48/48、launcher musl 构建通过。**边界**（已收）：PullToScroll 的 Cancel 转发链补了专门用例 `pull_to_scroll_cancel_springs_list_and_cancels_refresh`（下拉越界中取消 → 列表回弹落定、Refresh 不触发、指示器回藏、孤儿 DragMove/End 不消费）；referee 序列由 `tests/input.rs` 钉着——未拖 UP = `Release + Click` 双发、拖后 UP 仅 `DragEnd`、非拖 CANCEL 仅 `Cancel`——所以"按住期间抬手"在库级成立；`Release` 分支加 `!flinging` 守卫（手动喂消息的消费者不会在 DragEnd 后再起一次回弹）。回归 752/752、vector 807/807、s7 766/766、appshell 200/200、launcher host 48/48。真机输入链仍未验。续：`at_top()` 定精确——此前 `offset == 0 && !(flinging && raw < 0)` 在"按住越界段"（原地停住后 raw<0、不 flinging）与下拉中都返回 true；改为 **`raw == 0 && !flinging`**（静止在顶：下拉中/按住越界段/起步惯性/回弹途中/滚离顶都不算，落定后重新为真）。它尚无生产消费者（pager/Refresh 的新手势路由将来用它），测试 `at_top_means_at_rest_exactly_at_top`。回归 753/753。续（包装层漏洞）：PullToScroll 转发 Press/Cancel/Drag\* 却**不转发 Release**——Press 把越界回弹按住在原地后，Release 到不了 ScrollController，点按一次内容就永远卡在橡皮筋位置（上轮在底层修掉的 bug 在包装层复活）。修：`Msg::Release { .. } => self.scroll.on_msg(ui, msg)`；测试 `pull_to_scroll_forwards_release_so_held_overscroll_springs_back`。另核：`expire_timeouts` 里登记 boost 用的 `ticks_to_ns(now)` 与 `dvfs::now_ns()` 同源（后者就是 `ticks_to_ns(cntvct())`），窗口判定无错位。回归 754/754、vector 809/809、s7 768/768、appshell 200/200。

第三十二轮：**ScrollController 手势流所有权**。审计发现 `ScrollController` 只记 `last` 坐标，不记 DragStart 的命中节点：嵌套列表/多指交错时，另一行的 DragMove/DragEnd/Cancel 只要 `last.is_some()` 就能串进当前列表；同时连续手指离开视口的坐标流没有明确的 owner 语义。修：新增 `gesture_node: Option<NodeId>`，接受 DragStart 后锁定 owner；DragMove/DragEnd/Cancel 必须回到同一节点，foreign 流不消费且零副作用；DragEnd/Cancel 清 owner；同一 owner 的后续坐标继续保留捕获，避免离开视口后滚动中断；Release 仍走无拖拽的按住/抬手回弹分支。测试 `drag_stream_is_owned_by_start_node` 覆盖：另一行 Move/End/Cancel 全被拒绝、同 owner 大幅离屏坐标仍消费、owner Cancel 后越界回弹落定。berry-ui 默认 **755/755**、vector **810/810**、s7 **769/769**；launcher **48/48**。**边界**：多指 referee 仍是单流投递（没有 pointer-id 字段），这里以命中 NodeId 作为当前协议的最细所有权；真正多指并行需要上层 Msg 增加 pointer id，属于协议治理项。

第三十三轮：**滚动指示器的动态收缩状态**。审计 `ScrollIndicator::update` 发现 `sc.max_offset()==0` 直接 return：列表从可滚动动态收缩到适配视口后，旧 thumb 的 opacity/淡出动画仍留在画面，滚动条残影与不可滚动状态不一致。修：不可滚动分支取消 `AnimProp::Opacity`，立即 `set_opacity(0)` 并清 `shown`；测试 `indicator_hides_when_content_shrinks_below_viewport`：先显示三行列表 thumb，再移除两行、`sync_bounds` 到 max=0，要求立即隐藏、opacity=0、无残余动画。回归 berry-ui 默认 **756/756**、vector **811/811**、s7 **770/770**、launcher **48/48**、appshell **200/200**。

第三十四轮：**动态几何重算必须撤掉 stale motion**。审计 `ScrollController::sync_bounds` 发现数据集/窗口尺寸变化时只重算 `max_offset` 并夹 `raw`，没有取消已有 fling/spring；下一帧 `tick` 仍会从旧动画读取偏移，把内容拉回已删除区域或旧窗口边界。修：`sync_bounds` 先 `cancel_motion_of(content, prop)` 并清 `flinging`，再 layout、重算视口/内容长度、夹紧 offset/raw、apply 新几何。测试 `sync_bounds_cancels_stale_motion_before_clamping_new_geometry`：先建立惯性，移除两行让 max=0，断言旧 motion 清空、offset/raw=0，下一帧不回到旧内容区。回归 berry-ui 默认 **757/757**、vector **812/812**、s7 **771/771**、launcher **48/48**。

第三十五轮：**PullToScroll 的 Refresh 镜像也要服从 Scroll owner**。前一轮给 `ScrollController` 加了 `gesture_node`，但包装层仍在 `DragStart` 前无条件调用 `Refresh::on_msg`，`DragMove` 无条件 `mirror_pull`，`DragEnd/Cancel` 也可能让 foreign 流污染 Refresh 状态——列表侧已拒绝，刷新指示器却被另一行/另一手势改写。修：`PullToScroll::on_msg` 先让 ScrollController 裁决；只有 `took=true` 才建立 `y0`/`Refresh` pulling、镜像 DragMove、提交 DragEnd/Cancel。foreign 流返回 false 且 Refresh 指示器位置/refreshing 状态保持不变。测试 `pull_to_scroll_foreign_stream_does_not_mutate_refresh_mirror`。回归 berry-ui 默认 **758/758**、vector **813/813**、s7 **772/772**、launcher **48/48**。

第三十六轮：**SwipePager 的拖拽流也按起始节点隔离**。ScrollController/PullToScroll 已有 `gesture_node`，但 pager 只看 `dragging` 布尔——`in_page_strip` 判定的只是起拖坐标，之后的 Move/End/Cancel 任意节点都能驱动翻页（嵌套 pager、多指交错、列表与页带重叠时 foreign 流可裁定翻页）。修：`gesture_node: Option<NodeId>`，DragStart 命中页带后锁定 owner；Move/End/Cancel 必须同节点，foreign 返回 false、不翻页不回弹；End/Cancel 清 owner。测试 `foreign_drag_stream_cannot_hijack_pager_gesture`：页 0 起拖后页 1 的 Move（位移本会翻页）/End（速度本会翻页）/Cancel 全被拒绝，页码不变，owner Cancel 照常回弹。回归 berry-ui 默认 **759/759**、vector **814/814**、s7 **773/773**、appshell **200/200**、launcher **48/48**。

第三十七轮：**手势 owner 律推广到 SwipeItem / Sheet / Drawer**。上一轮只修了 SwipePager；审计发现 `pattern.rs` 里三个现役拖拽组件（SwipeItem 滑动动作、Sheet 底部抽屉、Drawer 侧抽屉）同样只有 `dragging` 布尔——起拖坐标过 `in_strip` 后，任意节点的 Move/End/Cancel 都能推动面板、按速度/位移裁定开合（嵌套结构/多指/列表重叠时 foreign 流可开抽屉、关面板、露出动作层）。修（同一律）：各加 `gesture_node: Option<NodeId>`，DragStart 锁 owner（已有 owner 且节点不同则拒），Move/End/Cancel 必须同节点，foreign 返回 false 零副作用，End/Cancel 清 owner。测试 `sheet_drawer_swipe_item_reject_foreign_drag_stream`：三组件各验证 foreign Move/End/Cancel 全拒、状态不变、owner Cancel 照常。孤儿件 `pull_refresh.rs`（未编译）同形缺陷留档不动。回归 berry-ui 默认 **760/760**、vector **815/815**、s7 **774/774**、appshell **200/200**、launcher **48/48**。续：`DragReorder` 同形——`Drag` 簿记加 `node`，Move/End/Cancel 须同节点；foreign 流不换槽、不落位、槽序不变。测试 `drag_reorder_rejects_foreign_drag_stream`。owner 律至此覆盖全部七个现役手势消费者。回归 berry-ui 默认 **761/761**、vector **816/816**、s7 **775/775**、appshell **200/200**、launcher **48/48**。

第三十八轮：**横向滚动轴同律钉板（审计负结果 + 四律测试）**。前几轮的 owner 隔离 / Cancel 回弹 / `sync_bounds` 撤旧 motion / 指示器收缩隐藏全在纵向语义下验；审计横向（`ScrollAxis::Horizontal` → `OffsetX`）：`prop()`/`place`/`thumb_pos`/`viewport_len` 的 14 处轴分支齐全，`cancel_motion_of` 走 `self.prop()` 对 OffsetX 同样生效——**无缺口**。补 `horizontal_axis_gets_the_same_gesture_and_geometry_laws`：owner 隔离（foreign Move/End/Cancel 不串流）、左拖越界 → 高速惯性 → Cancel 回弹到右缘夹住、`sync_bounds` 撤旧 motion（两格收缩后 `max=100`、下一帧不回旧区）、横向指示器收缩立即隐藏。踩点：横向 `fling_from` 的 `travel = offset − v·τ`——在左缘用正速度起不了惯性（目标 clamp 回 0 = 当前），要用负速度。回归 berry-ui 默认 **762/762**、vector **817/817**、s7 **776/776**、launcher **48/48**。

第三十九轮：**横屏旋转与四边刘海——UI 核完备、生产未接线（留档级架构缺口）**。核 `Insets`（四边 + hinge）、`WmInsets → Insets`（`cutout_left/right` 直映 `left/right`，`bottom = max(nav, ime)`）、`DisplayArea::rotated_cw`（Cutout/Hinge/Fold 随转）、`rotate_display_cw`（host 传旋转后 Insets、UI 核转 area 与 topology、viewport 互换）——UI 核**对异形屏四边 + 铰链 + 旋转的处理完整**，`display_area.rs` 的旋转/铰链/障碍测试钉住。**真缺口**：`rotate_display_cw` 生产路径**零调用**（只有 launcher 测试模块 + `reflow.rs` 测试）——横屏在 BerryOS 当前是**未接线功能**，不是适配 bug：缺 UI 核 → appshell 的旋转接线 + wmd 的方向通知协议（`WmInsets` 已带 `cutout_left/right`，协议侧就位）。做它是架构工作（动 appshell/wmd 旋转协议），不在一刀范围；先记在这里。顺带核内核 `tier::init` 幂等（`project` 读保留的 `s.pressure`，`shared_smp_enable` 二次调用不重置压力）与 `begin_cpu_offline → topology_changed` 的分级跟随（big 全下线 → 剩 little 对称 4 核 → C2，合理）——无缺口。

第四十轮：**甩动被拒时的直切——低档设备"甩了没反应"**。核 `MotionBudget.max_active` 的收口语义：`admit_motion` 超限时 `prune_motion` 清已完成 → 仍超 → **拒新动画**（不砍老的）——策略本身对（在飞的该跑完）。但 `ScrollController::fling_from` 对 `spring_replace`/`anim_replace` 的 `Err` 用 `?` 传播，`offset` 不动、`flinging` 不置——**内容卡在起点**，用户看到的是"甩了没反应"。触发条件：热严重 / 内存压力 / 低电把 `max_active` 压到 2–8，快速滑动时其它动画占满名额。修：两条路径的 `Err` 都 fallback 到 `fling_cut_to`（offset 直接到 target、paint 跟上、`flinging=false`、返 `Ok(true)`——与 E1InstantCut 档直切同语义，调用方视作已接管）。测试 `fling_cut_to_target_when_motion_table_is_full`（max_active=1 + 一个在飞动画占位 → 甩动直切到 max、paint 跟上、无惯性；对照有空位 → 惯性起、offset 留起点）。回归 berry-ui 默认 **763/763**、vector **818/818**、s7 **777/777**、launcher **48/48**。内核侧顺核亲和落位的第二遍（按"home_cpu 写者"而非"迁移路径"枚举——两种独立方式）：10 处写者里 `rehome_timed_sleepers_locked`（下线核的定时睡眠者 home→0）是**定时器归属**语义不是"在哪跑"——醒来走 `eas_wake_pick` 按亲和放回；`revoke_current_aspace` home→0 是丢地址空间回退；其余是 kt/显式指定核面。四处落位（place / wake / steal / drain）完备。

第四十一轮：**动效表满传播点全枚举闭合**。上轮修了 `fling_from`，本轮按"调用点枚举"（不按"我想得到的路径"）列全 UI 核的 `spring_replace`/`anim_replace`/`anim_add` 生产调用：`scroll.rs` 四处（`fling_from` spring/anim 两臂、`spring_back` 两臂、`ScrollIndicator::update` 淡出）+ lib.rs 的测试代码；`anim_add_from_current` 零生产调用者；`Sheet`/`Drawer`/`SwipePager` 不直接起动效（转场由宿主驱动）；launcher 唯一一处在 `#[cfg(test)]`。漏的两处：① **`spring_back`**（越界回弹）——`?` 传播让内容**停在越界位置露白**，比甩动卡住更糟；修 `back_cut_to`（raw 回 offset、paint 跟上、flinging 不置）；② **指示器淡出**——`shown=false` 已置但 opacity 留 255，指示器**永久停在屏上**（后续 update 不再碰它）；修：淡出被拒 → `cancel_motion_of` + `set_opacity(0)` 立即隐藏。测试 `spring_back_cut_and_indicator_hide_when_motion_table_is_full`（max_active=1 + 占位 → 回弹直切不露白、指示器立即隐藏）。回归 berry-ui 默认 **764/764**、vector **819/819**、s7 **778/778**、launcher **48/48**。至此 UI 核的动效表满语义统一：**任何被拒的动效都退到直切到位**（与 E1InstantCut 档同律），不留"卡住/露白/残留"三态。

审计给出、本轮未修（按用户可见影响排序）：
第四十二轮：**横屏接线的 UI 核半边——指针反旋转纯函数**。核 `node_at(x, y)` 直接吃显示坐标、全仓零坐标转换面——旋转未接线时逻辑=物理，这是预期的；但它意味着做横屏接线时**指针输入反旋转是一个独立待做项**，而 UI 核没有可调的纯函数。补 `Ui::physical_to_logical(steps, pw, ph, px, py)`（`rotate_display_cw` 的点逆变换，四步环）+ `Ui::display_rotation()`（读步数，`display_updates[1] & 3`）。UI 核全程在逻辑坐标系工作，横屏接线时输入管线在喂 `node_at`/手势前调这一个函数即可。**几何律首版写错两次（自查抓到）**：① 顺时针的物理宽是逻辑高（`pw = H`），我写成 `ph`——测试①的首版闭包与实现同式地错，两边一致所以"过了"，是逆时针段把 `(159,0)` 映射出界才暴露；② 逆时针一次（步 3）同理 `ph`/`pw` 写反。重推：顺时针 = 原顶边变右边，逻辑左上 → 物理右上 `(pw−1, 0)`，`(lx,ly) → (pw−1−ly, lx)`；逆时针 = 顶边变左边，`(lx,ly) → (ly, ph−1−lx)`。矩形律 `(H−y−h, x, h, w)` 与点律一致（H=pw）。钉板 `physical_to_logical_is_the_point_inverse_of_rotate_display_cw`：四角点显式断言、四步环、180°、与矩形律往返（物理矩形内点反旋转必落逻辑矩形内、外点必在外）、`display_rotation` 随转递增四步回零。**纪律**：几何变换的实现与测试不能由同一人同一时推（同式地错时测试无牙）——角点显式断言（把"左上→右上"这种可目视的事实写死）是唯一的锚。回归 berry-ui 默认 **765/765**、vector **820/820**、s7 **779/779**、launcher **48/48**。内核侧负结果：`spread=false` 任务唤醒早退 `return home_cpu` 与 drain 的 `candidates & 1` 一致（它们只在 cpu0）。

审计给出、本轮未修（按用户可见影响排序）：
第四十三轮：**指针反旋转接进 `push_pointer`——横屏接线的输入半边闭合**。上轮 `physical_to_logical` 零消费者；本轮让它进生产路径：`push_pointer` 改吃**物理**坐标（旋转步数 ≠ 0 时自动反旋转，步数 0 恒等——与之前逐字节同义），加 `push_pointer_logical` 给已自己转过的宿主。15 个宿主调用者（settings/messages/camera/contacts…）全走 `PtrEvent::from_wire` 的 wmd 物理采样、零转换面——新契约下正确且零漂移。**三处自查纠正**：① **`display_updates[1]` 不是旋转步数**——它是"视口/分区/系统边距的写入戳"（`set_display_area` 也递增），我误读它当步数，`display_rotation()` 读错槽，既有测试 `pane_clips_overflow…` 立刻挂（`set_display_area` 后被判成"旋转 1 步"→ 输入被反旋转）；修：独立字段 `display_rotation: u32`，进建树事务快照元组（失败回滚时 vp 回竖屏、步数必须一起回）。② **物理→逻辑的方向写反**——首版把"逻辑→物理顺时针"当"物理→逻辑顺时针"。正确模型：`rotate_display_cw` 把**逻辑坐标系**顺时针转 90°（旧逻辑点 `(ox,oy)` 在新逻辑系 = `(H−1−oy, ox)`，与矩形律 `rotated_cw` 同源）；逻辑 100×160 的帧贴到物理 160×100 的屏上只能**逆时针**贴（唯一不出界），所以**物理 → 逻辑 = 顺时针** `(pw−1−py, px)`。端到端测试抓的：纯函数测试过了（它用同一套反的方向自洽），端到端 `push_pointer` 喂物理点命中失败——两者的"物理尺寸"定义不一致才暴露。③ 步 3 逆时针用了 `ph`——逆时针旋转前宽 = 物理宽 `pw`。钉板：纯函数四角点显式断言（物理左上→逻辑右上等）、四步环、与矩形律往返、`set_display_area` 不动步数；端到端 `push_pointer_unrotates_physical_samples_end_to_end`（步数 0 恒等命中、不旋转对照第二次点击、旋转后物理 (39,119) → 逻辑 (40,39) 命中、`push_pointer_logical` 直命中）。**纪律**：几何变换方向——写实现前先把"物理屏不动、逻辑画布转、合成器怎么贴"三件事说清，再推点律；"A→B 的逆"不等于"B→A 用同一条律"。回归 berry-ui 默认 **766/766**、vector **821/821**、s7 **780/780**、launcher **48/48**。
第四十四轮：**勘误前两轮——旋转模型是 B（物理屏转、内容重排），不是 A（画布转、整幅贴）**。核 `SwipePager` 旋转后的手势语义时抓出：它按逻辑 x 判翻页——若模型 A 成立，横屏时用户物理横扫 = 逻辑纵扫，翻页不响应，与 iOS/Android 相反。回核设计证据：① `DisplayArea::rotated_cw` 的注释"系统栏和键盘由**新方向**的 WM 单独给出，绝不把旧键盘转成侧边栏"——是模型 B 的措辞（物理屏转了，内容按新方向布局）；② `rotated_cw(frame_h)` 的 `(H−y−h, x, h, w)` 是**屏特征在新方向下的重定位**（挖孔从顶边变右边）——画布内转；③ launcher 测试 `reflow_keeps_cards_and_selection_on_rotated_pane`：`rotate_display_cw` 后 `default_layout` **重建横屏桌面**——内容重排。结论：模型 B。模型 B 下触摸 IC 随设备转向、报新方向坐标，输入**直通**——前两轮加进 `push_pointer` 的反旋转是**错的**（横屏时会把正确坐标转错），且它是在一个我误读出来的模型上"自洽"地通过了两轮测试（纯函数与端到端用同一套错模型）。修：`push_pointer` 回退直通、删 `push_pointer_logical`；`display_rotation` 字段保留（独立读面，宿主接线读）；`physical_to_logical` 重新定位为"合成器贴帧场景（取景器/游戏画面整幅转贴）"的纯几何工具，与 `rotate_display_cw` 解耦。测试重写：`physical_to_logical_point_laws_for_compositor_paste`（四角/四步环/180°/逆时针/自身矩形包络——**与 `rotated_cw` 的矩形律不同源**，首版硬凑"同源"被 `(80,20)` vs `(20,20)` 打脸：一个是物理宽 160、一个是画布高 100，两个场景）+ `push_pointer_is_straight_through_in_model_b_rotation`（旋转后按新方向坐标喂命中——若还做反旋转会落空）。回归 berry-ui 默认 **766/766**、vector **821/821**、s7 **780/780**、launcher **48/48**。**纪律**：加坐标变换前先从**消费者**（手势方向语义、既有测试用法、注释措辞）反推模型，不从函数名和公式正推——"A→B 的逆"与"B→A 同一律"两个错都是这么来的；两次"自洽地通过"的测试证明不了模型对，只证明实现和测试用了同一个模型。横屏接线现状：UI 核**已完备**（`rotate_display_cw` 转特征 + 重排，输入直通），缺的是 appshell 调 `rotate_display_cw` + wmd 方向通知——与前留档一致。
第四十五轮：**`MotionPolicy` 的 0 值契约钉板**。核极端配置时发现 `normalized` 对 `duration_permille=0`/`max_active=0` 都钳到 1——但 `MotionPolicy` 字段**无 doc**，意图不明（0 是"非法→钳最小"还是"零时长/全禁"？两读法都自洽）。现行为是前者：0‰ 不当直切、0 个不当全禁——"全禁"是 `enabled=false` 的职责。这个选择是对的（`max_active=0` 当全禁会让"全禁"有两个入口、语义重叠；`duration=0` 当直切会让 reduce_motion 与 permille=0 等价），但它此前只是实现细节。写字段 doc（四个字段各一句契约）+ 测试 `motion_policy_zero_values_clamp_to_one_not_disable`（0→1 两处、上限 2000‰/MOTION_MAX、合法值零漂、`enabled=false` 才是全禁且预算跟随）。内核侧负结果：① `clamp_demand` 的"下限高于上限时上限优先"——用户 `uclamp_max` 压过 boost 地板是显式设计（用户帽 > 调度器 boost）；② `dvfs_wake_boost` 的 `fetch_max(until)` 对过期旧值无影响（旧 until 恒 < 新 until）；③ `sync_viewport` 更新 `vp_w`（不重建宿主的 `flip_threshold` 跟随）。回归 berry-ui 默认 **767/767**、vector **822/822**、s7 **781/781**、launcher **48/48**。**纪律**：pub 结构体字段无 doc 时，`normalized` 的钳值就是唯一契约——把它写下来，不然下一次有人把 `max_active=0` 当"全禁"用就是静默的语义错。
第四十六轮：**动效策略消费面全枚举（负结果）**。按"谁写 paint offset"枚举 UI 核的四种动效载体，核各自对 `MotionBudget` 的遵守：① timeline（`anim_add/replace` → `budget.duration` 缩放 + `!enabled → start_ns=0` 完成态 + `max_active` 满表 → 四处直切）；② spring（`tighten(budget)`：`springs=false → cap_ns=0` 直切终态，"关闭弹簧时仍用独立槽提交终点"——注释明说）；③ **`SwipePager::Snap` 自持积分态**——不入定容表、每帧 `tick` 自算：`transition_ns` 缩放、`transition_cap_ns` 夹、`!enabled → 终态`、"降档/关闭动效时即使处于节流窗也要提交终帧"——**不受 `max_active` 管是设计**（分页翻动永远不被"表满"拒，这是自持态的优势）；④ scroll 直切（第四十一轮）。内核侧：显式亲和的进程根 `spread=true` 后首放走 `place()`（亲和收窄 + 终检）→ `enqueue_with_kick_mode`（`enqueue_target_cpu_aff`）双层；线程 `thread_start` 的 `eff` 继承进程亲和（进程级亲和继承正确），线程级覆盖可表达（`thrd.sched_attr.affinity = 全集`，safeck"有位须非零"过）。运行中 `setattr(Process, affinity)` 不改已运行进程根的 spread——"setattr 只存不 apply"模型，非新缺口。无改动。
第四十七轮：**六处负结果——三条线（亲和 / 动效 / 旋转）收口巡检**。① `select_pull_peer` 选了 peer 后 victim 全被亲和拒：每 slice 白扫一次 O(环长)，"每 slice 至多一拉天然限速"无累积退避——性能边界非正确性；② `set_offset` 直切的脏区 = `damage_rect(before.envelope(&after))` 旧/新包络并集；③ 亲和集单核时 `eas_wake_pick` 走 `is_power_of_two → return home` 短路（永不迁），两核时 F4 在收窄集内选——与 `wake_migrate_gate` 双门交互正确；④ `transition_ns`/`duration` 不看 `reduce_motion`——因为 `budget_for` 里 `enabled = policy.enabled && !policy.reduce_motion`，reduce 直接关 enabled → duration=0 → 直切，覆盖在上一层；⑤ `cancel_display_contacts` 不清焦点/输入内容（doc 明说，旋转中断手势不断键盘焦点）；⑥ `bleed`（铺到边）是 NodeId 侧表随树不随旋转。无改动。

审计给出、本轮未修（按用户可见影响排序）：
0. **横屏未接线**：`rotate_display_cw` 生产零调用（见第三十九轮）——需要 appshell 旋转接线 + wmd 方向通知协议；UI 核侧已完备。
1. **覆盖面**：WM 侧 cutout/IME/手势区 inset 无生产者（本轮只做了消费侧——骨架留白已能跟随，但没人改 inset 时看不出效果）；`page`/Pager 的 inset 消费未逐个核（它们不走 scaffold 的留白路径）。

覆盖面缺口（跨 crate）：WM 侧 cutout/IME/手势区 inset 无生产者；`ime_overlap_px` 仅定义未消费，`ime_wanted()` 只给布尔；Text 布局无换行；旧 pattern/components 绕过有理数 Density。
