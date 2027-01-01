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
- **矢量字库与帧内缓冲**。`install` 将生命周期覆盖 UI 的字库字节安装为文本引擎；解析失败返回 `false`，不装入新引擎。[开发指南](应用开发指南.md)说明如何消费系统提供的只读字库。`records` 提供帧渲染的落笔列表；`scratch` 在文本引擎可用时为并图路径提供暂存区，不在位时返回空片。两者供进程初始化时取得并在帧间复用，不应逐帧申请；使用系统字形存储的路径走既有存储，不新增一套暂存。见[矢量实现](../user/berry-ui/src/vector.rs)。文字引擎在位且缺字形时 `paint` 走两阶段：先收集遍（`StorePhase::Collect`，遍历树让可见文字叶子把缺字形写进存储区），再落笔遍（冻结存储区前缀后正式编码）。收集遍的编码器是本地 sink——`emit_node` 的文字 `x` 计算、alpha 状态机、clip 栈照常运行，但录进的表整表丢弃；只有 `draw_text` → `collect_glyphs` 的副作用保留。落笔遍的命令序列与无收集遍时逐字节一致（`text_store` 测试 `mixed_scene_second_frame_matches_first_once_glyphs_cached` 钉板）。

**渲染热点实测**（host release，1080×1920，NotoSansCJK，字形预热 3 帧后计时；feature `timing` 开 `paint::timing` 三段计时器）。**前三次测量场景传了空 `records`，走的是整段并图路径（`shape_em` 每帧重新光栅化整行，40 行 11.8ms/帧）——Launcher 不走那条**。Launcher 传非空 `records`（`pump.rs:905`）走存储区路径，真实数字：**40 行 CJK 文字 1.0ms/帧**——`plan` 482µs（80 次调用 = 40 行 × 收集遍/落笔遍各一次）、`collect_glyphs` 24µs（40 次）、`emit_glyph_records` 44µs（40 次）、other（`cull_walk`+非文字+编码器）450µs。`plan` 占 48%，是真正的热点。**已做帧内复用**：`TextEngine` trait 加 `take_line`/`restore_line`（带默认实现，返回 `None`/`false` = 不支持，现有实现者零改动），`VectorText` 覆盖；`paint::Scratch` 加 `plan_cache: Vec<(text_ptr, n, Vec<Placed>)>`，收集遍 `collect_glyphs` 读完 `placed` 之后 `take_line` 存入，落笔遍按同一 text 切片地址 `restore_line` 后直接 `emit_glyph_records`，不再 `plan`。恢复失败（引擎不支持）照旧重排。key 用 text 切片地址——同一帧内 `nodes[slot].text` 地址不变，不需要传 slot。存储区 `wall` 重试时 `plan_cache` 随 `store.clear()` 一起清。效果（host release，40 行 CJK，`timing` feature）：`plan` 调用 80→40，整帧 1000µs→573µs。对照：`text_store` 的两帧命令序列/帧缓冲逐字节一致测试不变。

**`measure` 延迟到居中分支**：`emit_vector_text_px` 原来无条件调 `engine.measure(text, ...)` 量宽（一次完整 `one_line` 排版），但量宽结果**只在 `center` 为 `Some` 时用**（算居中偏移）；非居中文字的 `x` 由传入值决定、`y` 由字号常量推出，不需要排版。改成只在 `center` 分支内调 `measure`。效果：整帧 573µs→251µs。`timing` 分解（40 行 CJK，存储区路径）：`plan` 187µs/40 次、`emit_glyph_records` 33µs/40、`collect_glyphs` 19µs/40、`cull_walk` 两遍合计 1µs、非文字 `emit_node` ~5µs——文字路径每一步都在计时器里，`other` 归零。注意 `timing::snapshot_walk` 的 `node` 桶**嵌套包含** `plan`/`collect`/`emit`（`emit_node → draw_text → emit_text_stored_px`），算非文字开销用 `total − node − cull`，不要把五个桶简单相减。从最初的 1000µs 到 251µs，同一场景 4 倍。

**`plan_em` 空白判定的 UTF-8 重验证**：旧形对每个字形 `from_utf8(text[cluster..])` 重新验证到行尾（理论 O(n²)），改为整行 `from_utf8` 一次后用 `&str` 的 `is_char_boundary` + 切片取首字符。**正确性改进，无可测量收益**——每行 ~30 字形时旧形的验证开销约 36µs/40 行，不是 `plan` 187µs 的大头；三次测量 234–257µs 与改前持平。保留是因为它消除了理论上的二次增长，长文本（输入框粘贴、长标题）下仍有意义。`plan` 的 187µs 基本就是 `berry_text::layout::one_line` 本身——**已动 `berry-text`**：`layout` 171µs 里 77% 是 `FontSource::glyph`/`advance`/`kern` 三件套，而 `Font::glyph`/`advance` 旧形每次 `sfnt.table(b"cmap")`/`table(b"hmtx")` **线性扫表目录**（NotoSans 约 15 张表），`cmap::lookup` 每次再**扫子表目录选最佳编码**——都是字体级常量。两层缓存：①`Font` 存 `cmap`/`hmtx` 整表切片（`parse` 时 `need()` 一次）；②`cmap::lookup` 拆成 `select(t) -> (sub, fmt)`（`parse` 时一次）+ `lookup_in(sub, fmt, cp)`（热路径只做格式分派 + `format4` 二分）。效果（host release，40 行）：`layout` 171→~97µs（−43%），`lookup_only` 132→~88µs。第三层：`ScaledFont::scale`（`advance`/`kern` 每字符各一次）原走 `scale_half → scale_units` 的 **i128** 除法——i128 是 `outline` 路径（`Path` 坐标 i64 全范围，测试钉了 `i64::MAX` 输入）的防御，排位热路径的输入是 u16 推进量，`2·v·size26 ≤ 2³³` 走 i64 即可；ARM64 上 i128 除法是软件模拟。拆开后 `scale()` 走 i64，`scale_half()` 保持 i128。加有界等价测试（5 输入 × 4 字号 × 3 em）。效果：`layout` 97→~82µs（−15%）。剩余 ~70µs 是 `format4` 二分 + `hmtx` 读 + GPOS `kern`——真正的查找，再缓存要建码点→字形哈希表（内存换时间，当前场景不值得）。`berry-text` 65 项单元测试不变。

---

## §3.2 自适应动效和可用区域

- `Ui::set_motion_policy` 设置用户偏好。`MotionPolicy::adaptive()` 默认原速；倍率为千分比，范围 1–2000，`max_active` 是两张表的总准入上限（默认 32，每张表最多 16）。额度收紧不丢弃已受理的终态；超额提交返回 `UiError::AnimFull`。关闭或减少动效时，时间线、弹簧、导航在下次推进时应用目标值，拖动仍跟手。
- 宿主把当前窗口的 `TierRenderPlan` 传给 `Ui::set_render_plan`，经 `Ui::motion_budget()` 读取实际 `MotionBudget`。设备上限与用户偏好取交集。选择性启用 `Ui::set_motion_feedback(true)` 后，连续 3 个有效呈现帧迟到降级，连续 8 个准时帧恢复。只有在途序号、真实呈现且时间戳递增的回执能校准周期；反馈还要求非零预期时间。未知、重复、倒序和丢弃回执不推动降级计数。没有压力数据时不假设系统已提供热档。
- `Ui::motion_interval_ns()` 给切换器等独立动效提供采样间隔，考虑协商帧周期、动效上限及软渲染面积；以最近一次步进时刻为锚，动作结束立即撤销期限。引擎内动画通过 `Ui::next_wakeup()` 限制自动采样，并保留更早的时间线终点。触摸等事件不等待限帧定时器。关闭动效后设备并发上限不再挤占终态提交位置，用户自己指定的 `max_active` 仍生效。
- `Ui::frame_size()` 是物理绘制面积，`Ui::viewport()` 是安全区内可布局大小。系统 `WmInsets` 可用 `into()` 转换到 `Insets`，输入法和导航带取底边遮挡的最大值。可用区域的原点、宽或高变化时，`SwipePager::sync_viewport` 保留已选页与内容，取消旧坐标系下的拖动和吸附；等宽分区平移不重写页面宽度。重复通知相同几何不打断手势。重新抓住正在回弹的边缘时，按已显示位置反算未阻尼坐标，手指未移动时页面不跳变。`on_msg` 和 `tick` 也会同步。独立的吸附控制器需要把 `SwipePager::next_wakeup()` 和 UI 的下一拍期限取较早者，`None` 表示已停。

- `MotionCeiling` 直接再导出 `berry_gfx::tier` 的同名类型。`Ui::set_system_motion_ceiling(Some(ceiling))` 提供独立于宿主渲染计划的系统只读上限（`tier: EffectsTier`、`fps_cap: u16`、`blur: bool`）；`None` 只撤回该来源，保留宿主计划和用户偏好。

- AArch64 上 AppShell 帧泵在现有事件唤醒时读取 `berry_sys::vdso_motion_word()`（用户只读页 `+0x40`），只解码变化的 v1 单字。旧页全零或未知版本保持最近有效预算；有效 E0/0Hz 不是缺席。此通道没有温度、电量、PID 或策略代际，不增加专用轮询。应用投票仍是建议值；实际图形后端、窗口计划、用户设置和连续呈现反馈都能进一步收紧。宿主和未映射此页的架构走原有配置。

### 非矩形屏和折叠分区（SCREEN-1）

- `Insets::content_rect(w, h)` 和 `Ui::display_rect()` 返回与根布局、触摸相同的 `RectI`：物理帧左上为原点，右、下边界不含，尺寸截到引擎的 `i32` 范围。`Ui::set_insets(wm.into())` 输入并返回旧的**系统**边距，`Ui::insets()` 读取选区对应的**有效**边距；反复更新 IME 不累加旧选区。
- `DisplayArea::new(features, preference)` 无分配复制至多 8 个 `DisplayFeature`，超限整批返回 `UiError::NodeFull`。`FoldX` / `FoldY` 在给定坐标分区，不占像素；`Hinge`、`Cutout`、`Occlusion` 是遮挡矩形，可用保守包围盒表示圆角或挖孔。`select(w, h, wm.into())` 在系统边距内求最大空矩形；`PanePreference::At { x, y }` 优先包含锚点，无此选区按 `Largest` 处理。并列选靠上、靠左、较宽者；完全遮挡为空。
- `Ui::set_display_area(area)` 作用于普通根子；`Ui::add_display_root()` 用已有的 Scroll 视口把定宽内容和相邻页的绘制、命中同时裁在选区内。`set_bleed` 仍允许整帧背景。显式特征下，越界指针取消本次手势；普通 WM 只给四边时，同样取消越界手势，但保留原有显式铺边页面的交互。`Ui::rotate_display_cw(new_wm.into())` 同时转动帧、特征和锚点；键盘仍取新方向的底边。仅 `set_viewport` 时按原坐标重新裁剪，不推测旋转方向。Launcher 在帧头检测宿主已应用的视口、分区和系统边距，按需自动重建；物理帧 VMO、stride、纹理描述仍需宿主重绑。
- `Ui::display_constraints()` 返回原始 `(DisplayArea, Insets)`。`Ui::try_rebuild_display_tree(&mut slots, build)` 需要至少 N 个 `DisplayTreeSlot`；预先用可失败分配准备并复用。闭包只处理建树与显示约束，不能提交帧、改变引擎策略或产生外部副作用；错误时还原旧节点代数、交互、在飞动画与脏区。成功后旧句柄作废。Launcher 复用原布局，保留页号和前台路由，旧手势发 CANCEL；空间不足时保留旧树并退避重试。
- `Ui::display_updates()` 依次返回视口、分区、系统边距的写入戳，只比较相等性。显式写入与回滚后的同值仍是一次新观测；建树失败则恢复原戳。`Ui::cancel_display_contacts()` 撤销当前指针与按压视觉，独立的翻页或多任务手势仍由宿主取消。Launcher 分量合并新观测，收到原尺寸确认时保留旧树并撤销过期重试。
- `berry_ui::damage::DamageSet::raster_incremental` 用于非 FULL 软光栅提交。整帧清底仍由宿主负责；空集不写入。先校验数量和坐标转换，再委托图形队列按重叠、目标读回和命令成本选择分片或单次包络。Launcher 所用的 AppShell、设置、相册、文件、消息、联系人、相机、浏览器、示例应用与终端的普通增量帧共用此路径；透明模式下清除和写入都只覆盖脏区并集。不含自复制时重叠区从透明底重建，连续平铺无洞时一次回放。含 `Blit` 且包络有间隙或脏区重叠时，按命令顺序遍历不相交的水平带，依平移方向选择带和区间次序。复制源仍能读取完整目标表面；未损伤的间隙不参与写入。终端指定行带时仍按实际节点位置清底、重画并提交同一行带，以免残留旧字形。
- 整数属性值不变时，时间线和弹簧不制造额外脏区。对于线性、阶跃、恒值、二次及三次缓出时间线，若所有轨道未来两拍均无变化，可等到最近一次整数改变、起点或终点。弹簧、真实脏区和触摸手势优先，显式绘制与自动采样分开。宽、高、间距按布局实值 `max(0, value)` 判定变化，负值跨零时等到首个正像素，全程非正时仅约终点清槽；有符号偏移仍保留负向运动。自动尺寸与显式零尺寸不等价。
- 页面换树之后迟到的时间线与弹簧仍按原 API 接收；首次采样先验证节点代际，失效时立即清槽，不等延迟起点或积分收敛。有效节点因表满或总预算受限时先回收两表中的过期条目，仍满则返回 `AnimFull`。不会为了接纳新条目淘汰有效动效。
- 引擎表内弹簧与 `SwipePager` 使用同一套截止计算。首拍可从 0 ns 开始；倍率只缩放积分时间，不延长墙钟上限。`Ui::next_wakeup` 合并表内弹簧截止和时间线期限。表内条目在系统、用户或设备计划收紧时记住最紧上限，即使期间无渲染；新条目使用当前预算。手工 `SpringProp::retarget` 在运动中保留速度，静止后更换目标以首个新样本重建起点，同目标重复设置不再激活。
- `Ui::set_offset` 对同值写入只检验节点句柄，不再触发子树重绘；外部内容变化时显式调用 `invalidate`。`SwipePager` 默认仍为 QuadOut。其 `next_wakeup()` 在限帧约束下跳过整数偏移未变化的采样，但保留终点清槽；其他事件提前触发同值采样不会重启限帧窗口。`tick` 返回活动状态而非绘制请求，宿主应合并分页与 UI 的等待期限，按真实损伤提交，避免空损伤时调用 `Ui::wake` 强制全帧。Launcher 选择 `VelocitySpring` 偏好，松手时依预算和速度决定是否采用。临界阻尼的速度按目标方向和剩余距离限幅；吸附起拍后记住最紧的 `transition_cap_ns`，截止时即使处于限帧窗口也交付目标位置。
- 通用 `SpringProp` 的 Smooth、Bouncy 都以 16ms 固定物理步积分，步内插值只用于位置和速度预览，不提交到下一步。重定目标从当前预览状态续接；相同倍率保留不足一纳秒的缩放余数，变速不回算旧时间。单次最多推进 256ms 的物理时间；该限制和宿主转场的 250ms 追赶限制相互独立。
- Launcher 应用缩放按上次成功摆放的整数矩形、圆角和图标尺寸判重，暖卡矩形包含投影。相同像素继续推进弹簧和启动门，不重写属性、不单独 wake；先检查节点代际。卡面与图标偏移通过同一批次提交，首帧等待超时另计。 无切换器且无最近任务触点时，用同一几何函数预览开关动画，最多跳过七个同像素采样，预测跨拍窗口最多 100ms。进程启动、收口及系统截止优先；该预测只调整桌面装饰性闹钟，其他事件仍能提前驱动采样。
- Launcher 最近任务切换器在无触点、自动回弹期间，用控制器副本预览后续采样的卡片几何、层序、裁剪与透明度输入。最多跳过七个同画面采样、预测窗口 100ms。任何待提交动作（选中、甩出）、回到静止、拖动开始或系统截止立即到期；按压期间不走此路径。每次预览都从实际提交的锚点计算，与真实推进共用同一比较函数。预览循环内实际提交态不变，其卡片几何只算一次并复用；每拍仅重算预览副本的几何、层序、裁剪与透明度。`on_tick` 同帧判定与竖向平移判定共用同一份前后几何，`next.poses()` 每帧只算一次；`translate_lift` 接收调用方预计算的前后 poses 切片，不自行重算。
- Berry UI 内建弹簧在已采样且节点仍匹配时，可从固定步锚逐段预测下一次整数属性变化，最多前瞻八个 16ms 物理步，计入倍率余数与最紧截止。与普通时间线取最早期限；仅当所有轨道都允许且超过两拍才延后自动采样并撤高刷票。输入、拖动、待绘损伤和显式唤醒优先，显式渲染不受此门限制。
- `Ui::set_offsets(&[(NodeId, i32, i32)])` 一次提交至多 16 条绝对偏移。超长返回 `NodeFull`，任一句柄失效返回 `NodeBad`，均不修改节点和已有脏区。重复句柄以末条为准，返回实际变化的节点数；父子节点同批更新时按整批前后子树包络记录损伤，不触发布局。Launcher 在批量写入成功后才发布新命中区域和位移缓存。批次中若某节点的严格祖先也在变化集里，其子树包络已被祖先的包络覆盖，跳过重复遍历与单独损伤提交；偏移写入仍对所有变化节点执行。**覆盖判定只看 `changed`（偏移真正变化的节点），不看批次索引全集**：祖先在批次里但偏移未变时，后代必须单独提交损伤，否则祖先不动、包络不入集，后代区域会留残影。根节点变化时覆盖全部后代。最终损伤与逐节点 `set_offset` 的包络一致。
- 最近任务竖向拖动与回弹在同一张卡的非零偏移区间内复用卡面、图标、遮罩和标题直属节点。先检查节点代际，再按整数位移同步更新偏移与命中区域。首次进入、回到原位、跨标题可见边界、横向滚动、缩放和终态提交保留事务式重建。
- 最近任务 MOVE 在横向位置、移除卡片编号与纵向偏移都未变化时，只提交手势控制器状态（含时戳与速度衰减），不重建卡片树、不额外唤醒绘制。UP 和 CANCEL 仍走原事务路径。自动弹簧推进时，若仍在运动且没有终态动作，卡片几何、层序、遮挡裁剪、标题显示和透明度等绘制输入均未变化，则只提交新控制器状态，保留已绘制节点和命中区域。该优化不跳过物理采样，终态动作仍依赖原提交路径。
- 最近任务竖向回弹时重新按中原卡，保持可见偏移，先还原手指坐标再叠加拖动量。仅原位下方的部分按四分之一显示；改按其他卡片不继承偏移，取消后回到原位。若接管后直接抬手，先按当前可见卡面和标题区域命中，再从现有高度放大；选择事件只发送一次。已确认甩出的卡片继续原有处理。
- Launcher 最近任务卡在横向越界回弹时允许重新按住。浮动和堆叠布局都以按下时屏幕位置为锚，继续外拉时只对新增位移施加剩余阻尼；内拉直接收回越界量。超过橡皮筋渐近线的甩动可向内拉回，不对旧位移二次压缩。
- AppShell 的应用缩放和最近任务（开关、横滚、移除）按临界阻尼连续解同时更新位置与速度。单次最多推进 250ms 的缩放后时间；极长停顿、系统截止或终点吸附不承诺与逐帧播放等价。Launcher 宿主测试对照右侧分区 30/60/90/120Hz 的 100ms 间隔几何样本和单次启动事件。此实现不替换 Berry UI 的 Q16.16 通用弹簧。
- Launcher 最近任务使用一张只读预模糊背景，按视口高度映射状态栏、内容和导航栏的连续源行。几何重建期间先用暗底，下次打开时重新计算切线；系统撤销模糊时移除现有覆盖层，不打断卡片手势。预算恢复后等下次打开再启用。`berry_appshell::thumb::blur_wallpaper_in_place` 的额外工作缓冲为 `max(w, h)` 个 `u32`，不含调用者图像及渲染输出。
- AppShell 的 `OpenZoom` 和 `SwitcherCtrl` 使用 `tick_budgeted(now, budget)` 消费 `Ui::motion_budget()`。`duration_permille` 只缩放下一次积分增量；`motion_deadline(budget)` 按本段起点记录收紧后的截止，不因放宽上限而重新延长。宿主同时约束下一次唤醒和采样门；手势接管暂停自动收尾，放手时重新起算。已超时的重建失败不立即反复唤醒。应用启动后的首帧等待仍使用独立墙钟。

- `DamageSet::add` 保留入集计数，忽略已覆盖区域，并在扩展命中包络后回收被完整覆盖的槽。`try_merge` 拒绝截断后会丢像素的包络。
- AppShell 增量帧经 `berry_gfx::queue::Queue::submit_damage` 一次校验最多 8 个区域。分离且间隔足够大的区域可独立回放，例如桌面顶栏和导航栏。重叠、自复制、逐点线段或收益不足时仍按外接矩形回放一次，透明面只清原脏区；调用者不能假设回退时外接矩形内部的间隙保持不变。整帧和显示服务提交协议不变。
- `Settle` 在静默恰好 2000 ms 时仍保留在途回执；若此刻已采样，下一次检查为 2001 ms，不重复预约当前时刻。每次渲染独立淘汰超过该期限的匹配槽，不影响仍新鲜的帧。超时不代表服务端释放了提交额度；迟到回执只可同步服务端剩余额度，不再改变过期帧的时钟和反馈。
- Launcher 以单调时间等待下一次墙钟分钟边界。显示约束重建或语言地区变化后重新取样；连续绘制时每隔 10 秒顺带检查墙钟跳变，该校准本身不添加独立周期闹钟。
- `Ui::can_defer_motion_frame(t)` 用于无新输入的自动采样，晚于两拍的延迟动画可暂停帧票，按起点唤醒。显式 `render_frame` 仍直接求值。`SpringProp::step` 支持显式换时基，`step_monotonic` 则忽略旧时间戳，适合来自多个异步队列的采样。
- 系统 `WmInsets` 不携带铰链、折痕和局部遮挡矩形，额外特征由宿主显式给出。无信号用 `DisplayArea::default()`，不从宽高比推测折叠状态。示例与宿主回归见 [display_area.rs](../user/berry-ui/tests/display_area.rs)。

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
| `berry_ui::sdk::BLEND_MODES` | const | G4-1c | in-tree | experimental | `docs/特效与合成层设计草案-v0.1.md` |
| `berry_ui::sdk::BOTTOM_BAR_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BlendMode` | type | G4-1c | in-tree | experimental | `docs/特效与合成层设计草案-v0.1.md` |
| `berry_ui::sdk::BottomAppBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BottomBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::BottomBarSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ButtonProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ButtonStyle` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::CardProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::CheckProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ChipProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::ColProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Color` | type | FONT-1 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::Coverage` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::CrossAlign` | type | L1 | in-tree | stable | `docs/BerryUI-L1LocalConstraintsAdaptiveSlot-v1.0.md` |
| `berry_ui::sdk::DIALOG_PAD_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::DIALOG_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::DamageSet` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Density` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::DesignScale` | type | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::Dialog` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::DialogSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::DisplayArea` | type | SCREEN-1 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::DisplayFeature` | type | SCREEN-1 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::DisplayTopology` | type | G3-2a | in-tree | experimental | `docs/异形屏铰链与多面板设计草案-v0.1.md` |
| `berry_ui::sdk::DisplayTreeSlot` | type | SCREEN-2 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::DividerProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::DragReorder` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::Drawer` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::FAB_MARGIN_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FACE_CUSTOM_BASE` | const | FONT-1 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FACE_INHERIT` | const | FONT-1 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FACE_MONO` | const | FONT-1 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FACE_SANS` | const | FONT-1 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FACE_SERIF` | const | FONT-1 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FLEX_MAP_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::FLOATING_BAR_MARGIN_BOT_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FLOATING_BAR_MARGIN_X_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FOLD_CLOSED_MAX_DEG` | const | G3-2a | in-tree | experimental | `docs/异形屏铰链与多面板设计草案-v0.1.md` |
| `berry_ui::sdk::FOLD_OPEN_MIN_DEG` | const | G3-2a | in-tree | experimental | `docs/异形屏铰链与多面板设计草案-v0.1.md` |
| `berry_ui::sdk::FONT_SCALE_DEFAULT` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FONT_SCALE_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FONT_SCALE_MIN` | const | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FabSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FixedStep` | type | S3 | in-tree | stable | `docs/GUI-6实施设计草案-v1.0.md` |
| `berry_ui::sdk::FloatingTabBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::FoldState` | type | G3-2a | in-tree | experimental | `docs/异形屏铰链与多面板设计草案-v0.1.md` |
| `berry_ui::sdk::FontFamily` | type | S3 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::FontSize` | type | FONT-1 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::GridProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::HINGE_NONE` | const | G6-1 | in-tree | experimental | `docs/SDK能力面扩展设计草案-v0.1.md` |
| `berry_ui::sdk::HIT_TRANSPARENT_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Hinge` | type | G6-1 | in-tree | experimental | `docs/SDK能力面扩展设计草案-v0.1.md` |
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
| `berry_ui::sdk::MAX_TEXT_PX` | const | FONT-1 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::MSG_MAX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::MotionBudget` | type | MOTION-1 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::MotionCeiling` | type | MOTION-1 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::MotionPolicy` | type | MOTION-1 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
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
| `berry_ui::sdk::PanePreference` | type | SCREEN-1 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::Panel` | type | G3-2a | in-tree | experimental | `docs/异形屏铰链与多面板设计草案-v0.1.md` |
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
| `berry_ui::sdk::RectI` | type | SCREEN-1 | in-tree | experimental | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
| `berry_ui::sdk::RectProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::Refresh` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::RowProps` | type | F2 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::SHADOW_BLUR_MAX` | const | G4-2a | in-tree | experimental | `docs/特效与合成层设计草案-v0.1.md` |
| `berry_ui::sdk::SNACKBAR_BG` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SNACKBAR_FG` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SNACKBAR_MARGIN_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SNACKBAR_TTL_NS` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SNAP_PAINT_MIN_NS` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::SOFT_RENDER_HEAVY_PX` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::SPLIT_EDGE_FRAC_DEN` | const | G5-2b | in-tree | experimental | `docs/桌面形态与窗口布局设计草案-v0.1.md` |
| `berry_ui::sdk::SPLIT_EDGE_FRAC_NUM` | const | G5-2b | in-tree | experimental | `docs/桌面形态与窗口布局设计草案-v0.1.md` |
| `berry_ui::sdk::SUBTITLE_EXTRA_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SUBTITLE_GAP_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::Scaffold` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ScaffoldSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::ScrollProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::SearchBar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::SearchBarSpec` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::Seg` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::Sheet` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::ShellKind` | type | G5-3 | in-tree | experimental | `docs/桌面形态与窗口布局设计草案-v0.1.md` |
| `berry_ui::sdk::Snackbar` | type | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::StackAlign` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::StackProps` | type | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::SwipeItem` | type | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::SwipePager` | type | TRI-CONTROLS-5 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.7.md` |
| `berry_ui::sdk::TABS_MAX` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TAB_GAP_VP` | const | S3 | in-tree | experimental | `docs/BerryUI-Shell组件包-v1.0.md` |
| `berry_ui::sdk::TEXT_INLINE` | const | S3 | in-tree | stable | `docs/BerryUI-F2核心盘点-v1.0.md` |
| `berry_ui::sdk::TOPBAR_H` | const | S3 | in-tree | stable | `docs/BerryUI-TriPlatformControls-v1.15.md` |
| `berry_ui::sdk::TOPOLOGY_FEATURES_MAX` | const | G3-2a | in-tree | experimental | `docs/异形屏铰链与多面板设计草案-v0.1.md` |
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
| `berry_ui::sdk::WM_SYS_F_TITLEBAR` | const | G5-3b | in-tree | experimental | `docs/桌面形态与窗口布局设计草案-v0.1.md` |
| `berry_ui::sdk::WM_TITLEBAR_H` | const | G5-3b | in-tree | experimental | `docs/桌面形态与窗口布局设计草案-v0.1.md` |
| `berry_ui::sdk::WmLayout` | type | G6-1 | in-tree | experimental | `docs/SDK能力面扩展设计草案-v0.1.md` |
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
| `berry_ui::sdk::install_system` | fn | FONT-1 | in-tree | stable | `docs/BerryUI-SDKS0ControlSpecAPIGovernance-v1.0.md` |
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
| `berry_ui::sdk::split_edge_hint` | fn | G5-2b | in-tree | experimental | `docs/桌面形态与窗口布局设计草案-v0.1.md` |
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
