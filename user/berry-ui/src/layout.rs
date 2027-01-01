//! berry-ui 布局引擎（GUI-3——`docs/GUI-3实施设计草案-v1.0.md` §3.3）。
//!
//! - **单遍自顶向下**：容器分配子界——Col/Row 累进游标 + gap；Pad 四
//!   向内缩；Root = viewport 持有者。叶子尺寸 = 定值（`Option<u32>`，
//!   None = 随父——主轴 None 的 Rect 折内在 0，十字轴 None = 吃满容
//!   器分配）或内在（Text = `len × cell`——`FontSize::cell_w/cell_h`
//!   单源，ch u8 字节推进）。
//! - **Measure/Render 保留**（缓存）：每节点存内在尺寸 `meas_w/h` +
//!   `layout_dirty`——改色/改 paint 位 → 0 重测（`LayoutStat.measured`
//!   == 0 可断言）；改文/改尺寸 → 仅脏子树 + 受影响祖先聚合链重测。
//! - **摆位粒度**：节点重摆 iff（祖先强制 ∨ 自身重测）——祖先强制 =
//!   该祖先几何变更 ∨ 自身重测（游标/内缩分配面变）。重摆节点新旧绝
//!   对界（含 ox/oy paint 偏移）均进 damage。
//! - **摆位坐标 = 父相对 x/y**（§6 Node 注）；绝对链含沿途 ox/oy（视
//!   觉足迹口径，与 hit/anim 同源）——i64 累计防 i32 链加法溢出。
//! - 零 panic / 零分配：环/死槽防御以 nodes.len() 为帽；`freed` 参数
//!   为 §6 冻结面（树走查自根，空闲槽不在链上天然跳过——签名保留）。

use crate::damage::{i64_to_i32_sat, u32_to_i32_sat, u64_to_u32_sat, DamageSet, RectI};
use crate::desc::{NodeId, Orientation, Props, ViewKind};
use crate::metrics::{IconSource, TextMetrics};
use crate::symbols::SymbolPack;
use crate::Node;

pub use crate::display_area::{DisplayArea, DisplayFeature, DisplayTreeSlot, PanePreference};

/// 布局产出统计（§6 冻结字段）：`measured` = 重测内在尺寸的节点数
/// （缓存有效性的断言面——0 = 全缓存命中）；`placed` = 重摆 x/y/w/h
/// 的节点数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutStat {
    pub measured: u32,
    pub placed: u32,
}

/// 十字轴对齐（GUI-6 §4.1/D9 面；wire 0/1/2）。v1 缺省恒 Stretch（=
/// 现状语义）。pub 因 Col/Row/Grid props 公有字段携载（desc wire 经
/// `desc::cross_to_u8/from_u8` 单源换算）；Center/Start 摆位消费 = 段C。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrossAlign {
    Start,
    Center,
    Stretch,
}

/// 容器约束（GUI-6 D9 立缝）：v1 只接 `Viewport`（= 现状根调用形态）；
/// 其余三档 debug_assert loud + 按 Viewport 处理（案 1 layout.rs v2
/// 接实现——独立刀，本刀零预埋）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Constraints {
    Viewport,
    Tight { w: u32, h: u32 },
    Loose { w: u32, h: u32 },
    Infinite,
}

/// 走查/位图容量：`2 * MAX_NODES` 常量表达式（D10 单源——MAX_NODES=512
/// 契约的两倍余量）；超帽（病态巨 arena）退化全量保守重排（见 relayout
/// 头注）。
pub(crate) const CAP: usize = 2 * crate::MAX_NODES;

/// damage 追加收口单源（GUI-6 D17：layout / lib::damage_rect / anim 三
/// 调用点同语义——先 clip viewport，负界/越界折界内残片；零面积丢弃）。
pub(crate) fn dmg_clip_add(damage: &mut DamageSet, r: &RectI, vp: &RectI) {
    let c = r.intersect(vp);
    if !c.is_empty() {
        damage.add(c.to_wire());
    }
}

/// 根的内容落位（2026-12-03 系统栏与安全区契约）：根的子默认落在安全区之内——原点挪到
/// `(left, top)`、可用域减去四边；`bleed` 里的子拿到整幅（栏的背景要铺到物理边的那一类）。
/// 四边全零且 `bleed` 为空时与旧摆位逐值相同。
pub(crate) struct RootGuide<'a> {
    pub insets: crate::Insets,
    pub bleed: &'a [NodeId],
}

/// 布局主入口（§6 冻结签名 + GUI-6 扩展三参）：脏子树重排、新界进
/// damage。
///
/// `freed` = 当前空闲槽清单（§6 签名面）——树走查自根、空闲槽已
/// `None` 天然跳过，此处不消费（removal 面的旧界 damage 在 Ui::remove
/// 侧先行入账）。`tm`/`icons` = D28 供给（Text 臂经 `tm.measure` 走缝
/// ——Monospace 逐位复刻现状；icons 段C Image/Icon 叶 dims 消费，本段
/// 占位）；`cs` = D9 约束档，v1 只接 Viewport（其余三档 debug_assert
/// loud 后按 Viewport 处理——案 1 v2 接实现）；`density` = 组件密度
/// （[`crate::Ui::set_density`]——组件 kind 的固定几何与标签字号档乘它；
/// 1 = 老行为逐值零漂移）。
#[allow(clippy::too_many_arguments)]
/// 文本换行登记表容量（L5 首刀：显式 opt-in 的 Text 节点，见 [`crate::Ui::set_text_wrap`]）。
pub(crate) const TEXT_WRAP_MAX: usize = 32;
/// 行起点表长：TEXT_INLINE 字节最多每字节一行 → rows ≤ 64 → starts ≤ 65。
pub(crate) const WRAP_STARTS_MAX: usize = crate::TEXT_INLINE + 1;

/// 一个换行 Text 的当前计划。Node 冻结在 144B 不能加字段，计划放 Ui 侧表、layout/paint 共用。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WrapEntry {
    pub node: NodeId,
    /// 计划所依据的可用宽（父容器内宽）；变化即重测。
    pub max_w: u32,
    /// 文本指纹（FNV-1a）；变化即重测。
    pub fp: u64,
    /// 每行起始字节：第 r 行 = `text[starts[r]..starts[r + 1])`，`starts[rows_n] = len`。
    pub starts: [u8; WRAP_STARTS_MAX],
    pub rows_n: u8,
    /// 最宽一行的像素宽（节点 w = min(max_row_w, avail_w)）。
    pub max_row_w: u32,
}

impl WrapEntry {
    pub(crate) fn empty(node: NodeId) -> Self {
        WrapEntry { node, max_w: u32::MAX, fp: 0, starts: [0; WRAP_STARTS_MAX], rows_n: 1, max_row_w: 0 }
    }
}

pub(crate) fn text_fp(text: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in text {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

/// Text 的 (宽, 行高)，与 `intrinsic` 的分派同源（px_size / font_scale 三路）。
pub(crate) fn text_size(
    p: &crate::desc::TextProps,
    font_face: u8,
    tm: &dyn TextMetrics,
    font_scale: u16,
) -> (u32, u32) {
    let bytes = p.text.as_bytes();
    if p.style.px_size == 0 {
        if font_scale == crate::tokens::FONT_SCALE_DEFAULT {
            let tier = crate::desc::scale_to_u8(p.style.scale);
            if font_face != crate::metrics::FACE_INHERIT {
                tm.measure_face(bytes, tier, u16::from(font_face))
            } else {
                tm.measure(bytes, tier)
            }
        } else {
            let em = crate::metrics::TextEm::tier(p.style.scale, font_scale);
            if font_face != crate::metrics::FACE_INHERIT {
                tm.measure_em_face(bytes, em, u16::from(font_face))
            } else {
                tm.measure_em(bytes, em)
            }
        }
    } else {
        let em = crate::text_px_scaled(p.style.scale, p.style.px_size, font_scale);
        if font_face != crate::metrics::FACE_INHERIT {
            tm.measure_px_face(bytes, em, u16::from(font_face))
        } else {
            tm.measure_px(bytes, em)
        }
    }
}

/// 一段文本按 Text 的同一套度量量出来的宽。
pub(crate) fn text_width(
    p: &crate::desc::TextProps,
    font_face: u8,
    tm: &dyn TextMetrics,
    font_scale: u16,
    s: &[u8],
) -> u32 {
    let mut q = p.clone();
    let len = s.len().min(crate::TEXT_INLINE);
    q.text.bytes[..len].copy_from_slice(&s[..len]);
    q.text.len = len as u8;
    text_size(&q, font_face, tm, font_scale).0
}

/// 贪心断行：拉丁在空格后断、CJK 码点前可断、单个"词"超宽时紧急断（在当前码点前）；
/// 断点 = 下一行起点，空格落在两行之间（不进任何一行）。返回 (行起点表, 行数, 最宽行宽)。
pub(crate) fn wrap_rows(text: &[u8], max_w: u32, width: &dyn Fn(&[u8]) -> u32) -> ([u8; WRAP_STARTS_MAX], u8, u32) {
    let mut starts = [0u8; WRAP_STARTS_MAX];
    let len = text.len();
    let mut rows: u8 = 1;
    if len == 0 {
        starts[1] = 0;
        return (starts, 1, 0);
    }
    let mut row_start = 0usize;
    let mut i = 0usize;
    let mut last_brk: Option<usize> = None;
    while i < len {
        let cp = crate::text_edit::cp_step(text[i]).max(1);
        let nxt = (i + cp).min(len);
        if text[i] == b' ' {
            last_brk = Some(nxt);
        } else if cp == 3 && i > row_start {
            last_brk = Some(i);
        }
        let w = width(&text[row_start..nxt]);
        if w > max_w && nxt - row_start > cp {
            let brk = last_brk.filter(|b| *b > row_start).unwrap_or(i);
            if usize::from(rows) >= WRAP_STARTS_MAX - 1 {
                break; // 行数封顶：余下并入末行
            }
            starts[usize::from(rows)] = brk as u8;
            rows += 1;
            row_start = brk;
            i = brk;
            last_brk = None;
            continue;
        }
        i = nxt;
    }
    starts[usize::from(rows)] = len as u8;
    // 最宽行按**各行最终范围**量（断行前的超宽前缀不算）。
    let mut max_row_w = 0u32;
    let mut r = 0usize;
    while r < usize::from(rows) {
        let (a, z) = (usize::from(starts[r]), usize::from(starts[r + 1]));
        if z > a {
            max_row_w = max_row_w.max(width(&text[a..z]));
        }
        r += 1;
    }
    (starts, rows, max_row_w)
}

/// 布局一趟之后按**父容器内宽**重测换行计划（父是 Row/Grid 时跳过——横向/格子容器里 Text 取内在
/// 宽，换行无意义）。计划变了 → 标脏节点与祖先，返 true 让调用方再跑一趟布局收敛。
pub(crate) fn wrap_replan(
    nodes: &mut [Option<Node>],
    node_faces: &[u8],
    wrap: &mut [Option<WrapEntry>; TEXT_WRAP_MAX],
    tm: &dyn TextMetrics,
    font_scale: u16,
    damage: &mut DamageSet,
) -> bool {
    let mut changed = false;
    for e in wrap.iter_mut() {
        let Some(entry) = e.as_mut() else { continue };
        let slot = (entry.node.0 & 0xFFFF) as usize;
        let Some(Some(n)) = nodes.get(slot) else {
            *e = None; // 节点已删
            continue;
        };
        if !n.alive || crate::pack_id(slot, n.gen) != entry.node {
            *e = None;
            continue;
        }
        let parent = n.parent;
        let avail_w = if parent != u32::MAX {
            match nodes.get(parent as usize).and_then(|o| o.as_ref()) {
                Some(pn) if pn.alive && !matches!(pn.kind, ViewKind::Row | ViewKind::Grid) => pn.w.max(0) as u32,
                _ => entry.max_w,
            }
        } else {
            entry.max_w
        };
        let (fp, text) = match &n.props {
            Props::Text(p) => (text_fp(&p.text.bytes[..usize::from(p.text.len)]), p.text.len),
            _ => {
                *e = None;
                continue;
            }
        };
        if entry.fp == fp && entry.max_w == avail_w {
            continue;
        }
        let p = match &n.props {
            Props::Text(p) => p.clone(),
            _ => continue,
        };
        let face = node_faces.get(slot).copied().unwrap_or(crate::metrics::FACE_INHERIT);
        let (starts, rows_n, max_row_w) =
            wrap_rows(&p.text.bytes[..usize::from(text)], avail_w, &|s| text_width(&p, face, tm, font_scale, s));
        let old = *entry;
        entry.max_w = avail_w;
        entry.fp = fp;
        entry.starts = starts;
        entry.rows_n = rows_n;
        entry.max_row_w = max_row_w;
        if (starts, rows_n, max_row_w) != (old.starts, old.rows_n, old.max_row_w) || old.fp == 0 {
            if let Some(nn) = nodes.get_mut(slot).and_then(|o| o.as_mut()) {
                nn.layout_dirty = true;
            }
            // 旧外界进脏区（高度变化时旧位置要重画）。
            let r = crate::anim::abs_rect(nodes, slot).unwrap_or(RectI::new(0, 0, 0, 0));
            crate::layout::dmg_clip_add(damage, &r, &RectI::new(0, 0, i32::MAX / 2, i32::MAX / 2));
            changed = true;
        }
    }
    changed
}

pub(crate) fn relayout(
    nodes: &mut [Option<Node>],
    node_faces: &[u8],
    vp_w: u32,
    vp_h: u32,
    damage: &mut DamageSet,
    freed: &[u32],
    tm: &dyn TextMetrics,
    icons: &dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    cs: Constraints,
    density: crate::Density,
    font_scale: u16,
    flex: &[(NodeId, u32)],
    guide: &RootGuide,
    wrap: &mut [Option<WrapEntry>; TEXT_WRAP_MAX],
) -> LayoutStat {
    let _ = freed;
    if !matches!(cs, Constraints::Viewport) {
        // D9：v1 只接 Viewport——非 Viewport 档 = 调用面漂移（案 1 未
        // 落），loud 后按 Viewport 保守处理（不静默吞）。
        debug_assert!(false, "Constraints 非 Viewport 档未实现（案 1 v2）: {cs:?}");
    }
    // 根 = 唯一 parent==NONE 的存活 Root
    let mut root = u32::MAX;
    for (i, o) in nodes.iter().enumerate() {
        if let Some(n) = o {
            if n.alive && n.kind == ViewKind::Root && n.parent == u32::MAX {
                root = i as u32;
                break;
            }
        }
    }
    if root == u32::MAX {
        return LayoutStat { measured: 0, placed: 0 };
    }
    // 无脏位 → 全缓存命中（Measure/Render 保留——改色面 measured==0）
    if !nodes.iter().any(|o| matches!(o, Some(n) if n.alive && n.layout_dirty)) {
        return LayoutStat { measured: 0, placed: 0 };
    }
    let oversize = nodes.len() > CAP;

    // ① 测量（后序）：脏位/受影响链重测 + 清 layout_dirty + 位图落账
    let mut mctx = MeasCtx {
        recomputed: [false; CAP],
        changed: [false; CAP],
        measured: 0,
    };
    measure(nodes, node_faces, root, vp_w, vp_h, tm, icons, symbols, &mut mctx, oversize, 0, density, font_scale, flex);
    if oversize {
        // 病态巨 arena：位图覆盖不住的槽全部按「已重测」保守处理
        for b in mctx.recomputed.iter_mut() {
            *b = true;
        }
    }

    // ② 旧视觉界快照（摆放改写前——绝对链含 ox/oy）
    let mut old_abs: [Option<RectI>; CAP] = [None; CAP];
    if !oversize {
        snapshot(nodes, root, 0, 0, &mut old_abs, 0);
    }

    // ③ 摆放（前序）：force ∨ 自身重测 → 重摆 + 新旧界 damage
    let vp_rect = RectI::new(0, 0, u32_to_i32_sat(vp_w), u32_to_i32_sat(vp_h));
    let mut placed = 0u32;
    place(
        nodes,
        root,
        0,
        0,
        0,
        0,
        u32_to_i32_sat(vp_w),
        u32_to_i32_sat(vp_h),
        false,
        FlexAxis::None,
        &mctx.recomputed,
        &old_abs,
        &vp_rect,
        damage,
        &mut placed,
        0,
        density,
        font_scale,
        flex,
        guide,
        &*wrap,
    );
    // 换行重测（④）：按父容器内宽重测计划；变了则对脏节点再跑测量 + 摆放一趟收敛
    //（L5 首刀：一趟重测、一趟收敛；跨帧漂移由 max_w 变化触发）。
    if wrap_replan(nodes, node_faces, wrap, tm, font_scale, damage) {
        measure(nodes, node_faces, root, vp_w, vp_h, tm, icons, symbols, &mut mctx, oversize, 0, density, font_scale, flex);
        if !oversize {
            snapshot(nodes, root, 0, 0, &mut old_abs, 0);
        }
        place(
            nodes,
            root,
            0,
            0,
            0,
            0,
            u32_to_i32_sat(vp_w),
            u32_to_i32_sat(vp_h),
            true,
            FlexAxis::None,
            &mctx.recomputed,
            &old_abs,
            &vp_rect,
            damage,
            &mut placed,
            0,
            density,
            font_scale,
            flex,
            guide,
            &*wrap,
        );
    }
    LayoutStat { measured: mctx.measured, placed }
}

// ---------- 测量（后序 + 变更传播） ----------

struct MeasCtx {
    recomputed: [bool; CAP],
    changed: [bool; CAP],
    measured: u32,
}

/// 后序测量：节点重测 iff（layout_dirty ∨ 任一子受影响 ∨ oversize）。
/// 返回「本子树受影响」——祖先聚合链据此重测。layout_dirty 在重测时
/// 清位（消费语义——下次 relayout 不再重复计入）。
#[allow(clippy::too_many_arguments)]
fn measure(
    nodes: &mut [Option<Node>],
    node_faces: &[u8],
    slot: u32,
    vp_w: u32,
    vp_h: u32,
    tm: &dyn TextMetrics,
    icons: &dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    mctx: &mut MeasCtx,
    oversize: bool,
    hops: u32,
    density: crate::Density,
    font_scale: u16,
    flex: &[(NodeId, u32)],
) -> bool {
    if hops as usize > nodes.len() {
        return false; // 父/子链环防御
    }
    let idx = slot as usize;
    let Some(n) = nodes.get(idx).and_then(|o| o.as_ref()) else { return false };
    if !n.alive {
        return false;
    }
    // 子先（后序）——链走查带环防御
    let mut child_affected = false;
    let mut cur = n.first_child;
    let mut guard = 0usize;
    while cur != u32::MAX && guard <= nodes.len() {
        guard += 1;
        let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
        let next = c.next_sib;
        child_affected |=
            measure(nodes, node_faces, cur, vp_w, vp_h, tm, icons, symbols, mctx, oversize, hops + 1, density, font_scale, flex);
        cur = next;
    }
    let dirty = nodes[idx].as_ref().map(|n| n.layout_dirty).unwrap_or(false);
    if !dirty && !child_affected && !oversize {
        return false; // 全缓存命中
    }
    let (w, h) = intrinsic(nodes, node_faces, idx, vp_w, vp_h, tm, icons, symbols, density, font_scale, flex);
    let n = nodes[idx].as_mut().unwrap();
    let changed = n.meas_w != w || n.meas_h != h;
    n.meas_w = w;
    n.meas_h = h;
    n.layout_dirty = false;
    if idx < CAP {
        mctx.recomputed[idx] = true;
        mctx.changed[idx] = changed;
    }
    mctx.measured += 1;
    // D4 截断缝（S7 段E——B 面 cfg s7）：返 `changed`——内在不变的
    // 受影响祖先上行截断（不重测/不重摆）；A 面恒 true（现状逐字保持
    // ——受影响链全量聚合，诚实基线）。oversize 路恒 true（位图盖不
    // 住的槽保守视为受影响——文档化口径，两面同）。
    #[cfg(feature = "s7")]
    {
        oversize || changed
    }
    #[cfg(not(feature = "s7"))]
    {
        true
    }
}

/// 内在尺寸（读子 meas——后序保证已新鲜）。Text 臂经 `tm.measure` 走
/// 供给缝（D8：scale id 与 desc wire 域同序——Monospace 供件逐位复刻
/// `len × cell_w` 现状，换件面 = GUI-2 增件⑧）；Image/Icon 叶经
/// `icons.dims`（§4.3）。Col/Row/Grid 的 w/h Some 折入内在（§4.1 定尺寸
/// 覆盖一切——父游标推进/聚合/Start·Center 自身_extent 单源用 meas）。
///
/// `density` = 组件密度（[`crate::Ui::set_density`]）：组件 kind 的 v1 几何常量
/// 都是密度 1 的像素，这里经 [`crate::vp`] 乘上去；标签宽按
/// `label_tier(density)` 量（点阵供件下 = 字节数 × `label_font(density).cell_w()`，
/// 与 paint 落笔同源）。Text/Rect/容器 props 的 w/h/字号是应用给的，不乘。
#[allow(clippy::too_many_arguments)]
fn intrinsic(
    nodes: &[Option<Node>],
    node_faces: &[u8],
    idx: usize,
    vp_w: u32,
    vp_h: u32,
    tm: &dyn TextMetrics,
    icons: &dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    density: crate::Density,
    font_scale: u16,
    flex: &[(NodeId, u32)],
) -> (u32, u32) {
    use crate::vp;
    let tier = crate::label_tier(density);
    // 组件标签的有效字号与行框（默认比例下就是改前的 em 与行框取值）。
    let label_em = crate::label_text_em(density, font_scale);
    let label_w = |bytes: &[u8]| -> u32 {
        if label_em.em > 0 {
            tm.measure_px(bytes, label_em.em).0
        } else {
            tm.measure(bytes, tier).0
        }
    };
    let label_h = |bytes: &[u8]| -> u32 {
        if font_scale == crate::tokens::FONT_SCALE_DEFAULT {
            if label_em.em > 0 {
                tm.measure_px(bytes, label_em.em).1
            } else {
                tm.measure(bytes, tier).1
            }
        } else {
            // 比例不是 1000：行框由供件按有效字号定——引擎在位取字格高乘比例，点阵兜底取最近档的字格高。
            tm.measure_em(bytes, label_em).1
        }
    };
    // 容器随字号长：默认比例下就是设计高（逐值同改前，不受取整影响）；比例变大后随字号的
    // 内容更高时取内容高，文字不溢出（组件包 `shell::fit_h` 同律）。
    let fit_h = |base: u32, content: u32| -> u32 {
        if font_scale == crate::tokens::FONT_SCALE_DEFAULT {
            base
        } else {
            base.max(content)
        }
    };
    let n = match nodes[idx].as_ref() {
        Some(n) => n,
        None => return (0, 0),
    };
    match &n.props {
        Props::Root => (vp_w, vp_h),
        Props::Rect(p) => (p.w.unwrap_or(0), p.h.unwrap_or(0)),
        Props::Text(p) => {
            let face = node_faces.get(idx).copied().unwrap_or(crate::metrics::FACE_INHERIT);
            text_size(p, face, tm, font_scale)
        }
        Props::Col(p) => {
            let (w, mut h, k) = child_agg(nodes, n.first_child, true, flex);
            h = h.saturating_add(p.gap as u64 * k.saturating_sub(1).max(0) as u64);
            let w = p.w.map(|v| v as u64).unwrap_or(w);
            let h = p.h.map(|v| v as u64).unwrap_or(h);
            (u64_to_u32_sat(w), u64_to_u32_sat(h))
        }
        Props::Row(p) => {
            let (mut w, h, k) = child_agg(nodes, n.first_child, false, flex);
            w = w.saturating_add(p.gap as u64 * k.saturating_sub(1).max(0) as u64);
            let w = p.w.map(|v| v as u64).unwrap_or(w);
            let h = p.h.map(|v| v as u64).unwrap_or(h);
            (u64_to_u32_sat(w), u64_to_u32_sat(h))
        }
        Props::Pad(p) => {
            let (mut w, mut h, _) = child_agg(nodes, n.first_child, true, &[]);
            let both = 2u64.saturating_mul(p.all as u64);
            w = w.saturating_add(both);
            h = h.saturating_add(both);
            (u64_to_u32_sat(w), u64_to_u32_sat(h))
        }
        Props::Grid(p) => {
            // §4.2 measure：行主序子布格——行高/列宽各取格内 max；行数
            // 按子实占 rows_needed = ceil(k/cols)（声明 rows 是 add 面帽，
            // 空行不占内在）、列向取已占列；行间/列间 gap。w/h Some 覆盖
            //（容器通则）。0 维防御折 1（AST/add/set_props 三面已 loud 拒
            // ——release 保守不断轨）。
            let cols = (p.cols as usize).max(1);
            let rows_cap = (p.rows as usize).max(1);
            let mut col_w = [0u32; 256];
            let mut row_h = [0u32; 256];
            let mut k = 0usize;
            let mut cur = n.first_child;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                if !c.alive {
                    break;
                }
                let next = c.next_sib;
                if k < cols * rows_cap {
                    let col = k % cols;
                    let row = k / cols;
                    col_w[col] = col_w[col].max(c.meas_w);
                    row_h[row] = row_h[row].max(c.meas_h);
                }
                k += 1;
                cur = next;
            }
            debug_assert!(
                k <= cols * rows_cap,
                "Grid 子数超格（add/AST/set_props 三面已拒——arena 漂移）"
            );
            // 行数帽 256 = row_h 面（防御：超格子只算前 256 行——release
            // 保守不断轨，debug 上面断言已 loud）
            let rows_needed = ((k + cols - 1) / cols).min(row_h.len());
            let used_cols = cols.min(k);
            let g = p.gap as u64;
            let w: u64 = col_w[..used_cols].iter().map(|v| *v as u64).sum::<u64>()
                .saturating_add(g * used_cols.saturating_sub(1) as u64);
            let h: u64 = row_h[..rows_needed].iter().map(|v| *v as u64).sum::<u64>()
                .saturating_add(g * rows_needed.saturating_sub(1) as u64);
            let w = p.w.map(|v| v as u64).unwrap_or(w);
            let h = p.h.map(|v| v as u64).unwrap_or(h);
            (u64_to_u32_sat(w), u64_to_u32_sat(h))
        }
        Props::Image(p) => icon_dims(icons, symbols, p.res, p.w, p.h, false),
        Props::Icon(p) => icon_dims(icons, symbols, p.id, p.w, p.h, true),
        // 组件七件的 Phase 2 首批（Button/Toggle/Slider/Progress——本刀）：
        // 内在型叶（Text 同列），固定值起步（几何常量单源 crate::——
        // lib.rs「组件四件 v1 几何常量」块）。Button 宽 = 标签字节长 ×
        // 8（S8x16 档 cell_w——与 paint 渲染推进同值）+ 32 水平留白、下
        // 限 64、恒高 48（触摸最小可点区）；Toggle 52×32 标准开关；
        // Slider 200×44 最小可拖区；Progress 200×8 线性进度条。以上都是
        // 密度 1 的像素——这里乘 `density`。
        Props::Button(p) => {
            // 标签宽由度量供件量（点阵供件下 = 字节数 × 8，与 v1 逐值恒等；
            // 矢量文字引擎下 = 真实排面宽——与 paint 落笔同源）；档位随密度。
            let w = u64::from(label_w(p.label.as_bytes()))
                .saturating_add(vp(crate::BUTTON_PAD_X, density) as u64)
                .max(vp(crate::BUTTON_MIN_W, density) as u64);
            (u64_to_u32_sat(w), vp(crate::BUTTON_H, density))
        }
        Props::Toggle(_) => (vp(crate::TOGGLE_W, density), vp(crate::TOGGLE_H, density)),
        Props::Slider(_) => (vp(crate::SLIDER_W, density), vp(crate::SLIDER_H, density)),
        Props::Progress(_) => (vp(crate::PROGRESS_W, density), vp(crate::PROGRESS_H, density)),
        // 波2 批 A（Tabs/Sbar/Badge/Scroll/List）：Tabs 内在 = 页签条高
        // 48 + 子聚合 max（子 = 内容区面板）；Sbar/Badge = 固定内在叶
        //（Badge count=0 且无圆点 = 隐藏 → 0×0 空绘）；Scroll/List =
        // 容器（Scroll = 子聚合宽 × content_height；List = 子聚合宽 ×
        // item_count×item_h——等高项 v1）。Tabs 子高取 **max** 不取 Σ
        //（place 面 z 叠放——Stack 同形；Σ 是批 A 半成品错源，多面板
        // 各异高时会虚高内容区）。
        Props::Tabs(_) => {
            let (cw, _, _) = child_agg(nodes, n.first_child, true, &[]); // 宽取子 max
            let (_, ch, _) = child_agg(nodes, n.first_child, false, &[]); // 高取子 max（z 叠放）
            (
                u64_to_u32_sat(cw.max(vp(crate::TABS_MIN_W, density) as u64)),
                u64_to_u32_sat(ch.saturating_add(vp(crate::TABS_BAR_H as u32, density) as u64)),
            )
        }
        Props::Sbar(p) => match p.orientation {
            // 第三批定稿：内在随走向互转（竖 4×200 / 横 200×4——批 A 的
            // 横定臂是半成品遗留，paint 两态渲染已在位）。
            Orientation::Vertical => (vp(crate::SBAR_THICK, density), vp(crate::SBAR_LONG, density)),
            Orientation::Horizontal => (vp(crate::SBAR_LONG, density), vp(crate::SBAR_THICK, density)),
        },
        Props::Badge(p) => {
            let dot = vp(crate::BADGE_DOT_D, density);
            if p.show_dot {
                (dot, dot)
            } else if p.count == 0 {
                (0, 0) // count=0 隐藏（desc.rs 语义）
            } else {
                // 数字角标随文本（第三批定稿）：宽 = 位档×8 + 8 留白
                //（1/2/3 位——>99 封顶显 99+ 是 paint 侧文案，位档此处
                // 单源定宽；批 A 的固宽 32 是半成品遗留）。
                let chars: u64 = if p.count > 99 { 3 } else if p.count >= 10 { 2 } else { 1 };
                // 数字等宽（点阵恒 8；矢量字体下数字也是表宽），量一个 0 乘位数
                //（档位随密度——密度 3 即 S24x48 的 24）。
                (
                    u64_to_u32_sat(
                        (chars * u64::from(label_w(b"0")))
                            .saturating_add(vp(crate::BADGE_PAD_X, density) as u64),
                    ),
                    fit_h(dot, label_h(b"0")),
                )
            }
        }
        Props::Select(_) => (vp(crate::SELECT_W, density), vp(crate::BUTTON_H, density)),
        // 波2 批 D：Input 200×48 单行框；Edit 200×96 三行档；Canvas
        // 200×200 占位面（自绘协议挂后续刀——内在先定框）。
        Props::Input(_) => (vp(crate::INPUT_W, density), vp(crate::INPUT_H, density)),
        Props::Edit(_) => (vp(crate::EDIT_W, density), vp(crate::EDIT_H, density)),
        Props::Canvas(_) => (vp(crate::CANVAS_D, density), vp(crate::CANVAS_D, density)),
        // 波2 批 E：DatePick/TimePick 固定内在（日期 96×48 / 时间 64×48
        // ——数字定宽显示）；Refresh/SwipeItem = 容器（内在随子聚合）。
        Props::Refresh(_) => {
            let (cw, ch, _) = child_agg(nodes, n.first_child, true, &[]);
            (u64_to_u32_sat(cw), u64_to_u32_sat(ch))
        }
        Props::DatePick(_) => (vp(96, density), vp(48, density)),
        Props::TimePick(_) => (vp(64, density), vp(48, density)),
        Props::Scroll(p) => {
            let (cw, _, _) = child_agg(nodes, n.first_child, true, &[]);
            (u64_to_u32_sat(cw), p.content_height)
        }
        Props::List(p) => {
            let (cw, _, _) = child_agg(nodes, n.first_child, true, &[]);
            let h = (p.item_count as u64).saturating_mul(p.item_height as u64);
            (u64_to_u32_sat(cw), u64_to_u32_sat(h))
        }
        // 组件七件第二批之交互四件（Check/Radio/Step/Seg——本刀）：内
        // 在型叶（首批四件同列），固定值起步（几何常量单源 crate::——
        // lib.rs「组件七件 v1 几何常量」块）。Check/Radio 24×24 标准
        // 可点方框/圆、Step 120×36 三段（左减号+值+右加号）、Seg =
        // 段数×80 宽 36 高（u64 累计防段数×段宽溢出）。
        Props::Check(_) => (vp(crate::CHECK_W, density), vp(crate::CHECK_H, density)),
        Props::Radio(_) => (vp(crate::RADIO_W, density), vp(crate::RADIO_H, density)),
        Props::Step(_) => (vp(crate::STEP_W, density), vp(crate::STEP_H, density)),
        Props::Seg(p) => {
            let w = p.segment_count as u64 * vp(crate::SEG_SEG_W, density) as u64;
            (u64_to_u32_sat(w), vp(crate::SEG_H, density))
        }
        // 组件七件第二批之布局三件（Stack/Spacer/Divider——本刀）：
        // Stack = 子聚合 **max×max**（z 序叠层——与 Col/Row 的 Σ 聚合
        // 不同源：子全幅叠放时容器内在取最大子尺寸）；Spacer = 0×0 最
        // 小占位（内在不计弹性——余量分配在 place_children 的
        // [`FlexSplit`]）；Divider = 宽 0 高 thickness（宽随父——final_size 臂）；
        // 厚度随密度（inset 是应用给的像素，不乘）。
        Props::Stack(_) => {
            let (mut w, mut h) = (0u32, 0u32);
            let mut cur = n.first_child;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                if !c.alive {
                    break;
                }
                let next = c.next_sib;
                w = w.max(c.meas_w);
                h = h.max(c.meas_h);
                cur = next;
            }
            (w, h)
        }
        Props::Spacer(_) => (0, 0),
        Props::Divider(p) => (0, vp(p.thickness, density)),
        // 组件第三批七件（Badge/Sbar 已上批 A 块定稿；余五件——本刀）：
        // Tip = 内在型叶（文本同列——len×8 宽 ×16 高，S8x16 与
        // BUTTON_CHAR_W 单源）；Collapse = 容器（header 32 恒基 +
        // expanded 时加子 Σ 高——收起折叠，宽恒子 max）；Chip = 内在型
        // 叶（标签×8 + 16 留白 ×32 高）；Fab = 内在型叶（空标签 =
        // 56 圆形，扩展 = 56 + 8 间隙 + 标签×8）；Card = 容器（子聚合
        // max×max——Stack 同形，final 随父填充走 `_` 摆位）。固定值都
        // 是密度 1 的像素——乘 `density`，标签按 `tier` 量。
        // 提示条的设计高恰是一行标签字（上下零留白）；字号变大时高取行框高。
        Props::Tip(p) => (label_w(p.text.as_bytes()), fit_h(vp(crate::TIP_H, density), label_h(p.text.as_bytes()))),
        Props::Collapse(p) => {
            let (w, ch, _) = child_agg(nodes, n.first_child, true, &[]);
            let ch = if p.expanded { ch } else { 0 };
            (
                u64_to_u32_sat(w),
                u64_to_u32_sat(ch.saturating_add(vp(crate::COLLAPSE_HEADER_H, density) as u64)),
            )
        }
        // 标签片的设计高 32vp = 一行标签字 16vp + 上下各 8vp；字号变大时高取行框高加同一段留白。
        Props::Chip(p) => (
            u64_to_u32_sat(
                u64::from(label_w(p.label.as_bytes()))
                    .saturating_add(vp(crate::CHIP_PAD_X, density) as u64),
            ),
            fit_h(
                vp(crate::CHIP_H, density),
                label_h(p.label.as_bytes()).saturating_add(vp(crate::CHIP_PAD_X, density)),
            ),
        ),
        Props::Fab(p) => {
            let d = vp(crate::FAB_D, density);
            if p.extended_label.is_empty() {
                (d, d)
            } else {
                (
                    u64_to_u32_sat(
                        (d as u64)
                            .saturating_add(vp(crate::FAB_LABEL_GAP, density) as u64)
                            .saturating_add(u64::from(label_w(p.extended_label.as_bytes()))),
                    ),
                    d,
                )
            }
        }
        Props::Card(_) => {
            let (mut w, mut h) = (0u32, 0u32);
            let mut cur = n.first_child;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                if !c.alive {
                    break;
                }
                let next = c.next_sib;
                w = w.max(c.meas_w);
                h = h.max(c.meas_h);
                cur = next;
            }
            (w, h)
        }
        // P0 尾（批 C/D 已迁出单列——此组清空防 unreachable）
        // 批 F（末刀三件）：Gauge = 表盘方格 64×64（值条 + 值文本两带）；
        // Qr = module_count×4 点阵方阵（u64 累计防大版本溢出——21 模块
        // = 84×84、177 模块 = 708×708）；DragReorder = 手柄列 24×36。
        Props::Gauge(_) => (vp(crate::GAUGE_D, density), vp(crate::GAUGE_D, density)),
        Props::Qr(p) => {
            let s = (p.module_count as u64).saturating_mul(vp(crate::QR_MODULE_PX, density) as u64);
            (u64_to_u32_sat(s), u64_to_u32_sat(s))
        }
        Props::DragReorder(_) => (vp(crate::DRAG_W, density), vp(crate::DRAG_H, density)),
        // P1 尾（占位保持——末件）：SwipeItem 内在应为行高，挂后续布
        // 局刀，本层 0×0 占位（批 E 视觉已接线；随父填充由 final_size
        // 占位臂合义）。
        Props::SwipeItem(_) => (0, 0),
    }
}

/// Image/Icon 叶内在尺寸（§4.3）：w/h Some 定值；None → `dims(id)` 内在；
/// 未注册 → (0,0)。供件没登记这个号、系统符号包里有（只给图标节点），
/// 内在尺寸取包里给它出的最大一档。loud 分档（§11-14 两面兼顾）：默认空
/// 供件（guest/host 未注册面——`is_empty`）静默 (0,0) 空绘不炸；真供件
/// 缺注册 = debug_assert loud（注册 bug 不容静默吞）。
fn icon_dims(
    icons: &dyn IconSource,
    symbols: Option<SymbolPack<'static>>,
    id: u16,
    w: Option<u32>,
    h: Option<u32>,
    is_icon: bool,
) -> (u32, u32) {
    let d = icons
        .dims(id)
        .or_else(|| if is_icon { symbols.and_then(|s| s.intrinsic(id)) } else { None });
    if d.is_none() && !icons.is_empty() {
        debug_assert!(false, "IconSource 真供件缺注册 id={id}（供件的 dims 与系统符号包里都没有）");
    }
    let (dw, dh) = d.unwrap_or((0, 0));
    (w.unwrap_or(dw), h.unwrap_or(dh))
}

/// 子聚合：`vertical` 真 = Col/Pad 视角（w 取 max、h 取 Σ）；假 = Row
/// 视角（w 取 Σ、h 取 max）。返回 (w, h, 子数)——u64 累计。弹性子
/// （[`flex_weight`] > 0——Spacer 自带或侧表登记）只跳过**主轴**内在累加
/// （其主轴随余量涨，祖先主轴内在不随它涨——[`FlexSplit`] 头注），
/// 十字轴仍计入 max，免得仅含弹性子或弹性子更高的自动尺寸容器塌成 0。
fn child_agg(
    nodes: &[Option<Node>],
    first: u32,
    vertical: bool,
    flex: &[(NodeId, u32)],
) -> (u64, u64, u64) {
    let mut w: u64 = 0;
    let mut h: u64 = 0;
    let mut k: u64 = 0;
    let mut cur = first;
    let mut guard = 0usize;
    while cur != u32::MAX && guard <= nodes.len() {
        guard += 1;
        let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
        if !c.alive {
            break;
        }
        let next = c.next_sib;
        let is_flex = flex_weight(c, cur, flex) > 0;
        if vertical {
            w = w.max(c.meas_w as u64);
            if !is_flex {
                h = h.saturating_add(c.meas_h as u64);
            }
        } else {
            if !is_flex {
                w = w.saturating_add(c.meas_w as u64);
            }
            h = h.max(c.meas_h as u64);
        }
        k += 1;
        cur = next;
    }
    (w, h, k)
}

// ---------- 旧界快照 ----------

/// 摆放改写前的视觉绝对界快照（链含 x/y 与 ox/oy——与 anim/hit 同口
/// 径）；仅记 slot < CAP 的槽（oversize 面由 place 侧退化跳过）。
fn snapshot(
    nodes: &[Option<Node>],
    slot: u32,
    ex: i64,
    ey: i64,
    old: &mut [Option<RectI>; CAP],
    hops: u32,
) {
    if hops as usize > nodes.len() {
        return;
    }
    let Some(n) = nodes.get(slot as usize).and_then(|o| o.as_ref()) else { return };
    if !n.alive {
        return;
    }
    let bx = ex + n.x as i64 + n.ox as i64;
    let by = ey + n.y as i64 + n.oy as i64;
    let idx = slot as usize;
    if idx < CAP {
        // 旧外界含投影（anim::visual_rect）：否则节点挪走后右下 5×9 的旧阴影不在脏区里。
        old[idx] = Some(crate::anim::visual_rect(RectI::new(i64_to_i32_sat(bx), i64_to_i32_sat(by), n.w, n.h), n.shadow_blur));
    }
    let mut cur = n.first_child;
    let mut guard = 0usize;
    while cur != u32::MAX && guard <= nodes.len() {
        guard += 1;
        let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
        let next = c.next_sib;
        snapshot(nodes, cur, bx, by, old, hops + 1);
        cur = next;
    }
}

// ---------- 摆放（前序） ----------

// ---------- 主轴弹性分配（Spacer kind 的 flex 权重） ----------

/// 子的弹性权重：Spacer kind 的 `flex`，或**运行期弹性侧表**里登记
/// 在该节点名下的权重（[`crate::Ui::set_flex`]——任意 kind 都可弹性，
/// 骨架的内容区靠它吃余量；侧表按完整 `NodeId` 含代数比对，悬空句柄
/// 不中复用槽）。两处皆无 = 0。
fn flex_weight(c: &Node, slot: u32, flex: &[(NodeId, u32)]) -> u32 {
    if !flex.is_empty() {
        let id = NodeId(((c.gen as u32) << 16) | slot);
        for &(n, f) in flex {
            if n == id {
                return f;
            }
        }
    }
    match &c.props {
        Props::Spacer(p) => p.flex,
        _ => 0,
    }
}

/// 子链上有没有弹性子（[`flex_weight`] > 0）。
fn has_flex_child(nodes: &[Option<Node>], first: u32, flex: &[(NodeId, u32)]) -> bool {
    let mut cur = first;
    let mut guard = 0usize;
    while cur != u32::MAX && guard <= nodes.len() {
        guard += 1;
        let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
        if !c.alive {
            break;
        }
        if flex_weight(c, cur, flex) > 0 {
            return true;
        }
        cur = c.next_sib;
    }
    false
}

/// Row/Col 主轴的弹性分配器。
///
/// 规则：非弹性子的主轴内在与 gap 先占；余量（容器主轴尺寸 − 已占）为正时按
/// flex 权重分给弹性子——累计取整，第 i 个弹性子拿「⌊余量 × 累计权重 ÷ 总
/// 权重⌋ 之差」，各弹性子之和恰等于余量；余量不为正时弹性子主轴为 0。容器
/// 自己的主轴尺寸不定（`w`/`h` 为 None）而链上有弹性子时，[`final_size`] 让
/// 它吃满分配域——余量由此产生。内在尺寸（[`child_agg`]）的**主轴**不计弹性子：弹性
/// 只在主轴尺寸确定的容器里展开，祖先的主轴内在不随它涨；十字轴照常计入（自动高的
/// 行里全是弹性列时，行高取最高的列——否则行高塌成 0、子按居中摆到负坐标）。
struct FlexSplit {
    /// 分得到的余量（像素；不为正 = 没得分的）。
    free: i64,
    /// 弹性权重合计（0 = 链上没有弹性子）。
    total: u64,
    /// 已走过的弹性权重（按子序累计）。
    seen: u64,
    /// 上一个弹性子拿到的累计份额。
    last: i64,
    vertical: bool,
}

impl FlexSplit {
    /// 量一遍子链，算余量。`main` = 容器主轴终值，`gap` = 子间距。
    fn start(
        nodes: &[Option<Node>],
        first: u32,
        main: i64,
        gap: i64,
        vertical: bool,
        flex: &[(NodeId, u32)],
    ) -> FlexSplit {
        let (mut used, mut total, mut k) = (0i64, 0u64, 0i64);
        let mut cur = first;
        let mut guard = 0usize;
        while cur != u32::MAX && guard <= nodes.len() {
            guard += 1;
            let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
            if !c.alive {
                break;
            }
            match flex_weight(c, cur, flex) {
                0 => used += if vertical { c.meas_h as i64 } else { c.meas_w as i64 },
                f => total += f as u64,
            }
            k += 1;
            cur = c.next_sib;
        }
        let free = if total == 0 {
            0
        } else {
            (main - used - gap.saturating_mul((k - 1).max(0))).max(0)
        };
        FlexSplit { free, total, seen: 0, last: 0, vertical }
    }

    /// 子的主轴请求：弹性子 = 这一段余量，其余 = 内在（None 折 0）。须按子序
    /// 逐个调用（累计量在调用间推进）。
    fn main_of(&mut self, c: &Node, slot: u32, flex: &[(NodeId, u32)]) -> i32 {
        let f = flex_weight(c, slot, flex);
        if f == 0 || self.total == 0 {
            return u32_to_i32_sat(if self.vertical { c.meas_h } else { c.meas_w });
        }
        self.seen += f as u64;
        let share = ((self.free as i128) * (self.seen as i128) / (self.total as i128)) as i64;
        let got = share - self.last;
        self.last = share;
        i64_to_i32_sat(got)
    }
}

/// 父容器给当前弹性子分配余量的主轴（`None` = 不是 Row/Col 的弹性子）。
/// 带运行期弹性权重的节点沿它吃满父分给的主轴份额，另一轴保持自身内在尺寸——
/// 容器（Grid）与内在型叶（`Input`/`Edit`/`Slider`/文字……）同律
/// （[`crate::Ui::set_flex`]「任意 kind 都可弹性」；`shell::search_bar` 的输入框靠它铺满栏宽）。
#[derive(Clone, Copy, PartialEq, Eq)]
enum FlexAxis {
    None,
    Horizontal,
    Vertical,
}

/// 节点终值尺寸（给定容器分配 avail）：十字轴随父、主轴内在——
/// Rect None 随父、Text 内在、Col/Row 主轴内在十字轴吃满、Pad/Root
/// 整体吃满分配。段C（§4.1/§4.3）：Col/Row/Grid 的 HAS_SIZE 定尺寸
/// 优先于 avail（定尺寸覆盖一切）；Grid = 随父型子（Col 同形——十字
/// 吃 avail、纵轴内在；带弹性权重时纵向吃满所分份额）；Image/Icon =
/// 内在型叶恒内在（Some 定值 / None = dims 折入 meas），**不吃 avail**
/// （§4.1 豁免行——十字轴拉伸只及随父型子；图与图标的尺寸来自位图，
/// 不参与弹性）。其余内在型叶（文字、输入框、组件）带弹性权重时沿
/// `flex_axis` 吃满所分主轴份额。`flex_main` = 子链上有弹性子：
/// Row/Col 的主轴尺寸不定时吃满分配域（[`FlexSplit`] 头注），定尺寸
/// 照旧优先。`fill_main` = 本节点自己带运行期弹性权重：尺寸不定时
/// 同样吃满分配域。
fn final_size(
    n: &Node,
    avail_w: i32,
    avail_h: i32,
    flex_main: bool,
    fill_main: bool,
    flex_axis: FlexAxis,
) -> (i32, i32) {
    let leaf = |mw: u32, mh: u32| -> (i32, i32) {
        match flex_axis {
            FlexAxis::Horizontal => (avail_w, u32_to_i32_sat(mh)),
            FlexAxis::Vertical => (u32_to_i32_sat(mw), avail_h),
            FlexAxis::None => (u32_to_i32_sat(mw), u32_to_i32_sat(mh)),
        }
    };
    match &n.props {
        Props::Root => (avail_w, avail_h),
        Props::Rect(p) => (
            p.w.map(u32_to_i32_sat).unwrap_or(avail_w),
            p.h.map(u32_to_i32_sat).unwrap_or(avail_h),
        ),
        // Text 盒 = min(文本固有宽, 可用宽)：BoxConstraints 向下投影的 Text 侧（L5 §2）——
        // 此前固有宽直通，窄 Col 里 320px 的文本盒会压过右邻；绘制侧对超宽文本尾省略 + 裁盒。
        Props::Text(_) => {
            let (mw, mh) = leaf(n.meas_w, n.meas_h);
            (if n.fill_w { avail_w.max(0) } else { mw.min(avail_w.max(0)) }, mh)
        }
        Props::Col(p) => (
            p.w.map(u32_to_i32_sat).unwrap_or(avail_w),
            p.h.map(u32_to_i32_sat)
                .unwrap_or(if flex_main || fill_main { avail_h } else { u32_to_i32_sat(n.meas_h) }),
        ),
        // `w: None` 的 Row 盒宽 = min(内容宽, 可用宽)（BoxConstraints 向下投影）；显式 `w` 的 Row
        // 盒保持声明宽（容器/轨道皆可——子项是否越出由"子项是否声明宽"决定，见 place_children）。
        Props::Row(p) => (
            p.w.map(u32_to_i32_sat)
                .unwrap_or(if flex_main || fill_main { avail_w } else { u32_to_i32_sat(n.meas_w).min(avail_w.max(0)) }),
            p.h.map(u32_to_i32_sat).unwrap_or(avail_h),
        ),
        Props::Pad(_) => (avail_w, avail_h),
        Props::Grid(p) => (
            p.w.map(u32_to_i32_sat).unwrap_or(avail_w),
            p.h.map(u32_to_i32_sat)
                .unwrap_or(if flex_axis == FlexAxis::Vertical { avail_h } else { u32_to_i32_sat(n.meas_h) }),
        ),
        Props::Image(p) => (
            p.w.map(u32_to_i32_sat).unwrap_or(u32_to_i32_sat(n.meas_w)),
            p.h.map(u32_to_i32_sat).unwrap_or(u32_to_i32_sat(n.meas_h)),
        ),
        Props::Icon(p) => (
            p.w.map(u32_to_i32_sat).unwrap_or(u32_to_i32_sat(n.meas_w)),
            p.h.map(u32_to_i32_sat).unwrap_or(u32_to_i32_sat(n.meas_h)),
        ),
        // 组件件（Phase 2 两批）：交互八件 = 内在型叶（Text 同列——默认恒
        // 内在 meas_w/h，**不吃十字轴 avail**，§4.1 豁免行同律；显式设
        // `set_flex` 时沿父容器主轴吃满所分余量）。内在值单源 = intrinsic 各臂。
        // Button 盒宽夹到可用宽（被挤窄时背景随盒收缩、标签尾省略——与 Text 同律），不拉伸：
        // Col/Stack 里的按钮是内在尺寸设计（9 个既有测试钉住），交叉轴 Stretch 只夹不涨。
        // 固定尺寸控件（Toggle/Slider/…）保持固有尺寸。
        Props::Button(_) => {
            let (mw, mh) = leaf(n.meas_w, n.meas_h);
            (if n.fill_w { avail_w.max(0) } else { mw.min(avail_w.max(0)) }, mh)
        }
        Props::Toggle(_)
        | Props::Slider(_)
        | Props::Progress(_)
        | Props::Check(_)
        | Props::Radio(_)
        | Props::Step(_)
        | Props::Seg(_) => leaf(n.meas_w, n.meas_h),
        // Divider = 横线半随父型：高恒内在（thickness），宽吃 avail
        //（随父——Col/Row/Stack 里随容器宽拉通，intrinsic 宽 0 不占聚
        // 合）。
        Props::Divider(_) => (avail_w, u32_to_i32_sat(n.meas_h)),
        // 波2 批 A：Tabs/Sbar/Badge = 内在型叶（Text 同列——默认恒内在，
        // 设 `set_flex` 时沿父容器主轴吃满所分余量）；Scroll/List = 容器随父填充。
        Props::Tabs(_)
        | Props::Sbar(_)
        | Props::Badge(_)
        // 组件第三批：Tip/Chip/Fab = 内在型叶同列（Badge/Sbar 批 A 已
        // 入；SIZE 块同拒）。
        | Props::Tip(_)
        | Props::Chip(_)
        | Props::Fab(_)
        | Props::Select(_)
        | Props::Input(_)
        | Props::Edit(_)
        | Props::Canvas(_)
        | Props::DatePick(_)
        | Props::TimePick(_) => leaf(n.meas_w, n.meas_h),
        // Collapse = 纵向容器（Col 同形）：十字轴吃 avail、主轴内在
        //（收起折叠至 header 高——expanded 几何位单源 intrinsic）。
        Props::Collapse(_) => (avail_w, u32_to_i32_sat(n.meas_h)),
        // 组件件占位余员（占位同前）：随父填充；Stack 的全幅叠放子分
        // 配由 `_` 臂天然合义（z 序叠层 = Root 型全幅）；Spacer 吃满
        // avail（Row/Col 里 = 分到的弹性余量；Stack 里 = 整幅）。SIZE 块同拒。
        Props::Scroll(_)
        | Props::List(_)
        | Props::Stack(_)
        | Props::Spacer(_)
        // P0 尾三件批 D 已迁内在型叶（Input/Edit/Canvas——上表单列）；
        // 余件占位随父填充。SIZE 块同拒（§8.2 表未随本批扩——无双源）。
        // P1 尾五件（占位同前三批）：随父填充；Refresh 的子分配由 `_`
        // 臂天然合义（包裹容器 = Root 型全幅给子）；SIZE 块同拒。
        | Props::Refresh(_)
        | Props::SwipeItem(_)
        // 批 E：DatePick/TimePick 迁内在型叶（上表）；P2 余件（占位同
        // 前四批）：随父填充；Card 的子分配由 `_` 臂天然合义（包裹容器
        // = Root 型全幅给子——intrinsic 已上表取子 max）；SIZE 块同拒
        //（§8.2 表未随本批扩——无双源）。
        | Props::Card(_) => (avail_w, avail_h),
        // 批 F（末刀）：Gauge/Qr/DragReorder 迁内在型叶（Text 同列——
        // 默认恒内在，设 `set_flex` 时沿父容器主轴吃满所分余量）。
        Props::Gauge(_)
        | Props::Qr(_)
        | Props::DragReorder(_) => leaf(n.meas_w, n.meas_h),
    }
}

#[allow(clippy::too_many_arguments)]
fn place(
    nodes: &mut [Option<Node>],
    slot: u32,
    cx: i64,
    cy: i64,
    rel_x: i32,
    rel_y: i32,
    avail_w: i32,
    avail_h: i32,
    force: bool,
    flex_axis: FlexAxis,
    recomputed: &[bool; CAP],
    old_abs: &[Option<RectI>; CAP],
    vp: &RectI,
    damage: &mut DamageSet,
    placed: &mut u32,
    hops: u32,
    density: crate::Density,
    font_scale: u16,
    flex: &[(NodeId, u32)],
    guide: &RootGuide,
    wrap: &[Option<WrapEntry>],
) {
    if hops as usize > nodes.len() {
        return; // 环防御
    }
    let idx = slot as usize;
    let Some(n) = nodes.get(idx).and_then(|o| o.as_ref()) else { return };
    if !n.alive {
        return;
    }
    let rec = if idx < CAP { recomputed[idx] } else { true };
    if !(force || rec) {
        // 几何语境未变——子仍按各自 rec 自决（force=false 递归）；
        // 链累计原点取本节点**现行**位（未重摆）
        let Some(n0) = nodes.get(idx).and_then(|o| o.as_ref()) else { return };
        let ncx = cx + n0.x as i64 + n0.ox as i64;
        let ncy = cy + n0.y as i64 + n0.oy as i64;
        place_children(nodes, slot, ncx, ncy, false, recomputed, old_abs, vp, damage, placed, hops, density, font_scale, flex, guide, wrap);
        return;
    }
    *placed += 1;
    // 旧界 damage（快照；oversize 槽无快照——保守只记新界）
    if let Some(ob) = old_abs.get(idx).copied().flatten() {
        dmg_clip_add(damage, &ob, vp);
    }
    // 新几何（`fill_main` = 本节点自己带运行期弹性权重——父分给的主轴
    // 是余量而非它的内在，尺寸不定时吃满）
    let flex_main = has_flex_child(nodes, n.first_child, flex);
    let fill_main = flex_weight(n, slot, flex) > 0;
    let (w, h) = final_size(nodes[idx].as_ref().unwrap(), avail_w, avail_h, flex_main, fill_main, flex_axis);
    // 换行 Text（已重测的计划）：w = min(最宽行, avail_w)、h = 行数 × 行高。
    let (w, h) = {
        let nn = nodes[idx].as_ref().unwrap();
        match (&nn.props, wrap.iter().flatten().find(|e| e.fp != 0 && e.node == NodeId(((nn.gen as u32) << 16) | slot))) {
            (Props::Text(_), Some(e)) => (i32::try_from(e.max_row_w.min(avail_w.max(1) as u32)).unwrap_or(w), (u32::from(e.rows_n) * nn.meas_h) as i32),
            _ => (w, h),
        }
    };
    let n = nodes[idx].as_mut().unwrap();
    let geom_changed = n.x != rel_x || n.y != rel_y || n.w != w || n.h != h;
    n.x = rel_x;
    n.y = rel_y;
    n.w = w;
    n.h = h;
    // 新视觉界（含 ox/oy）damage + 子链累计原点
    let ncx = cx + rel_x as i64 + n.ox as i64;
    let ncy = cy + rel_y as i64 + n.oy as i64;
    let nb = RectI::new(i64_to_i32_sat(ncx), i64_to_i32_sat(ncy), w, h);
    dmg_clip_add(damage, &crate::anim::visual_rect(nb, n.shadow_blur), vp);
    // 子分配语境变 = 本节点几何变 ∨ 本节点重测（gap/all 等分配面属性）
    place_children(nodes, slot, ncx, ncy, geom_changed || rec, recomputed, old_abs, vp, damage, placed, hops, density, font_scale, flex, guide, wrap);
}

/// 子分配（kind 分派）：Root/Pad 内缩整给、Col/Row 游标累进 + §4.1 十
/// 字档、Grid §4.2 等分轨格位、叶子无子。`ncx/ncy` = 本节点视觉链累计
/// 原点（子的 cx/cy）。`density` = 组件密度——Tabs 页签条高与 Collapse
/// header 高随它（intrinsic 同源），其余容器的分配面是应用给的像素。
/// `flex` = 运行期弹性侧表（Col/Row 臂的 [`FlexSplit`] 消费）。
#[allow(clippy::too_many_arguments)]
fn place_children(
    nodes: &mut [Option<Node>],
    slot: u32,
    ncx: i64,
    ncy: i64,
    force_kids: bool,
    recomputed: &[bool; CAP],
    old_abs: &[Option<RectI>; CAP],
    vp: &RectI,
    damage: &mut DamageSet,
    placed: &mut u32,
    hops: u32,
    density: crate::Density,
    font_scale: u16,
    flex: &[(NodeId, u32)],
    guide: &RootGuide,
    wrap: &[Option<WrapEntry>],
) {
    let Some(n) = nodes.get(slot as usize).and_then(|o| o.as_ref()) else { return };
    let (w, h, kind, first, props) = (n.w, n.h, n.kind, n.first_child, n.props);
    if matches!(kind, ViewKind::Rect | ViewKind::Text | ViewKind::Image | ViewKind::Icon)
        || first == u32::MAX
    {
        return; // 叶子无子（Image/Icon 入列——D24）/ 空容器
    }
    if kind == ViewKind::Root {
        // 根的子默认落在安全区之内（2026-12-03 系统栏与安全区契约）：原点挪到
        // (left, top)、可用域减去四边；登记了「铺到边」的子拿整幅。安全区全零时
        // 与原先的 (0, 0, w, h) 逐值相同。
        let full = RectI::new(0, 0, w, h);
        let size = full.to_wire();
        let content = guide.insets.content_rect(size.w, size.h);
        let mut cur = first;
        let mut guard = 0usize;
        while cur != u32::MAX && guard <= nodes.len() {
            guard += 1;
            let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
            let next = c.next_sib;
            let id = NodeId(((c.gen as u32) << 16) | cur);
            let r = if guide.bleed.contains(&id) { full } else { content };
            place(
                nodes, cur, ncx, ncy, r.x, r.y, r.w, r.h, force_kids, FlexAxis::None, recomputed, old_abs, vp, damage,
                placed, hops + 1, density, font_scale, flex, guide, wrap,
            );
            cur = next;
        }
        return;
    }
    match &props {
        Props::Pad(p) => {
            let inset = u32_to_i32_sat(p.all);
            let cw = (w as i64 - 2 * inset as i64).max(0);
            let ch = (h as i64 - 2 * inset as i64).max(0);
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                let next = c.next_sib;
                place(
                    nodes, cur, ncx, ncy, inset, inset, i64_to_i32_sat(cw), i64_to_i32_sat(ch),
                    force_kids, FlexAxis::None, recomputed, old_abs, vp, damage, placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                cur = next;
            }
        }
        Props::Col(p) => {
            let gap = p.gap as i64;
            let mut cursor: i64 = 0;
            let mut flex_split = FlexSplit::start(nodes, first, h as i64, gap, true, flex);
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                let next = c.next_sib;
                let fa = if flex_weight(c, cur, flex) > 0 { FlexAxis::Vertical } else { FlexAxis::None };
                // 主轴请求 = 子内在（None 折 0）；弹性子（Spacer flex 或侧表）= 分到的余量
                let ch_h = flex_split.main_of(c, cur, flex);
                // §4.1 十字档：Stretch = 现状拉满（零漂）；Start/Center =
                // 子内在宽为 avail（随父型子消费——内在型叶 Text/Image/
                // Icon 豁免不吃 avail），Center 摆位 (可用-内在)/2（可负
                // ——宽溢出钉负偏移，i64 截断前算）
                let m_w = u32_to_i32_sat(c.meas_w);
                let (x_off, aw) = match p.cross {
                    CrossAlign::Stretch => (0, w),
                    CrossAlign::Start => (0, m_w),
                    CrossAlign::Center => {
                        (i64_to_i32_sat((w as i64 - m_w as i64) / 2), m_w)
                    }
                };
                place(
                    nodes, cur, ncx, ncy, x_off, i64_to_i32_sat(cursor), aw, ch_h, force_kids, fa,
                    recomputed, old_abs, vp, damage, placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                cursor += ch_h as i64 + gap;
                cur = next;
            }
        }
        Props::Row(p) => {
            let gap = p.gap as i64;
            let mut cursor: i64 = 0;
            let mut flex_split = FlexSplit::start(nodes, first, w as i64, gap, false, flex);
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                let next = c.next_sib;
                let fa = if flex_weight(c, cur, flex) > 0 { FlexAxis::Horizontal } else { FlexAxis::None };
                // 主轴请求 = 子内在（None 折 0）；弹性子（Spacer flex 或侧表）= 分到的余量。
                // 非弹性子夹到**剩余空间**（内宽 − 游标；Android LinearLayout 同律）——此前第二个
                // 宽按钮直接落到 Row 外（x=208/w=192 在 200 宽 Row 里）。例外 = **声明了宽的子项**
                //（Rect/Col/Row/Grid/Image/Icon 的 `w: Some`）：轨道语义——SwipePager 横向轨道的
                // 页定宽越出 + set_offset 平移、进度条的 fill 条——保留声明宽；`w: None`（内容
                // 自适应）的 Row 盒宽也夹到可用宽，显式 `w` 的 Row 盒保持声明宽（容器）。
                let cw0 = flex_split.main_of(c, cur, flex);
                let declared_w = match &c.props {
                    Props::Rect(q) => q.w.is_some(),
                    Props::Col(q) => q.w.is_some(),
                    Props::Row(q) => q.w.is_some(),
                    Props::Grid(q) => q.w.is_some(),
                    Props::Image(q) => q.w.is_some(),
                    Props::Icon(q) => q.w.is_some(),
                    _ => false,
                };
                let cw = if !declared_w && flex_weight(c, cur, flex) == 0 {
                    let remaining = (w as i64 - cursor).max(0);
                    i64_to_i32_sat((cw0 as i64).min(remaining))
                } else {
                    cw0
                };
                // §4.1 十字档镜像（Row 十字 = 纵轴）：Start/Center 以子内
                // 在高为 avail、Center 纵向居中
                let m_h = u32_to_i32_sat(c.meas_h);
                let (y_off, ah) = match p.cross {
                    CrossAlign::Stretch => (0, h),
                    CrossAlign::Start => (0, m_h),
                    CrossAlign::Center => {
                        (i64_to_i32_sat((h as i64 - m_h as i64) / 2), m_h)
                    }
                };
                place(
                    nodes, cur, ncx, ncy, i64_to_i32_sat(cursor), y_off, cw, ah, force_kids, fa,
                    recomputed, old_abs, vp, damage, placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                cursor += cw as i64 + gap;
                cur = next;
            }
        }
        Props::Grid(p) => {
            // §4.2 place：等分轨 track = (avail - gap×(轨数-1)) / 轨数
            //（向下取整，auto/fr 禁入）；cell 原点 = 游标步进（行主序：
            // i → 行 i/cols、列 i%cols）；子按 cross 档以 cell 两轴为可
            // 用域（§4.1 矩阵同律——内在型叶豁免）。轨数：列 = 声明
            // cols、行 = 子实占 rows_needed = ceil(k/cols)（与 measure
            // 同口径——空行不占轨）。0 维防御折 1（三面已 loud 拒）。
            let cols = p.cols.max(1) as usize;
            let gap = p.gap as i64;
            let mut k = 0usize;
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                if !c.alive {
                    break;
                }
                k += 1;
                cur = c.next_sib;
            }
            let rows_needed = ((k + cols - 1) / cols).max(1);
            let track_w = i64_to_i32_sat(
                ((w as i64 - gap * (cols as i64 - 1)).max(0)) / cols as i64,
            );
            let track_h = i64_to_i32_sat(
                ((h as i64 - gap * (rows_needed as i64 - 1)).max(0)) / rows_needed as i64,
            );
            let mut i = 0usize;
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                if !c.alive {
                    break;
                }
                let next = c.next_sib;
                let cell_x = (i % cols) as i64 * (track_w as i64 + gap);
                let cell_y = (i / cols) as i64 * (track_h as i64 + gap);
                let m_w = u32_to_i32_sat(c.meas_w);
                let m_h = u32_to_i32_sat(c.meas_h);
                let (dx, dy, aw, ah) = match p.cross {
                    CrossAlign::Stretch => (0i64, 0i64, track_w, track_h),
                    CrossAlign::Start => (0i64, 0i64, m_w, m_h),
                    CrossAlign::Center => (
                        (track_w as i64 - m_w as i64) / 2,
                        (track_h as i64 - m_h as i64) / 2,
                        m_w,
                        m_h,
                    ),
                };
                place(
                    nodes, cur, ncx, ncy,
                    i64_to_i32_sat(cell_x + dx),
                    i64_to_i32_sat(cell_y + dy),
                    aw, ah, force_kids, FlexAxis::None,
                    recomputed, old_abs, vp, damage, placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                i += 1;
                cur = next;
            }
        }
        // Root/Stack（及其余不可达——Rect/Text/Image/Icon 已在叶卫拦
        // 下）：分配面整给——子各自 (0,0) 起满幅。对 Stack 即叠层语义
        // 本义：全子同位叠放（前序子在下、后序子盖上 = z 序），内在型
        // 子（Text/组件叶）保内在尺寸钉 (0,0)、随父型子（Rect w/h
        // None/Spacer）吃满——**下划线臂对叠层天然合义**（本刀确认）。
        Props::Tabs(_) => {
            // 波2 批 A：Tabs = 页签条（顶 48×密度）+ 内容区（余高全幅给子
            // ——Root 型全幅叠放的纵向偏移版；多面板 z 叠放，active 面
            // 由 app 摆子序控制（后插者盖上））。条高与 intrinsic 同源。
            let bar_h = u32_to_i32_sat(crate::vp(crate::TABS_BAR_H as u32, density));
            let content_h = i64_to_i32_sat((h as i64 - bar_h as i64).max(0));
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                let next = c.next_sib;
                place(
                    nodes, cur, ncx, ncy, 0, bar_h, w, content_h, force_kids, FlexAxis::None,
                    recomputed, old_abs, vp, damage, placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                cur = next;
            }
        }
        Props::Scroll(p) => {
            // 波2 批 A：Scroll = 视口容器：子按内在全幅摆放、纵向上移
            // offset_y（内容高于视口时滚动；paint 期 clip 由双面 clip
            // 横向原语挂账——v1 无 clip 面，子溢出视口可见（保守正确
            // ——launcher 消费面自管 offset 域））。
            let off = p.offset_y as i64;
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                let next = c.next_sib;
                place(
                    nodes, cur, ncx, ncy, 0, i64_to_i32_sat(-off), w, h, force_kids, FlexAxis::None,
                    recomputed, old_abs, vp, damage, placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                cur = next;
            }
        }
        Props::Collapse(p) => {
            // 组件第三批：Collapse = 折叠组容器——expanded 时子在 header
            //（32）下方 Col 型游标排列（宽吃满、高按内在累进）；收起 →
            // 子不摆位（paint 不发射 + hit 不命中三面同守卫——陈旧
            // bounds 一致跳过，收起瞬时旧界 damage 由本节点新旧界收）。
            if !p.expanded {
                return;
            }
            let mut cursor: i64 = u32_to_i32_sat(crate::vp(crate::COLLAPSE_HEADER_H, density)) as i64;
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                let next = c.next_sib;
                let ch_h = u32_to_i32_sat(c.meas_h);
                place(
                    nodes, cur, ncx, ncy, 0, i64_to_i32_sat(cursor), w, ch_h, force_kids, FlexAxis::None,
                    recomputed, old_abs, vp, damage, placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                cursor += ch_h as i64;
                cur = next;
            }
        }
        Props::List(p) => {
            // 波2 批 A 补账：List = 等高行容器——行序子 y = i×item_height
            //、x=0 宽吃满、行槽高 = item_height（批 A 半成品落 `_` 兜臂
            //全叠 (0,0)；内在 item_count×item_height 已单源，摆位同源）。
            let ih = u32_to_i32_sat(p.item_height) as i64;
            let mut i: i64 = 0;
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                let next = c.next_sib;
                place(
                    nodes, cur, ncx, ncy, 0, i64_to_i32_sat(i.saturating_mul(ih)), w,
                    i64_to_i32_sat(ih), force_kids, FlexAxis::None,
                    recomputed, old_abs, vp, damage, placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                i += 1;
                cur = next;
            }
        }
        _ => {
            let mut cur = first;
            let mut guard = 0usize;
            while cur != u32::MAX && guard <= nodes.len() {
                guard += 1;
                let Some(c) = nodes.get(cur as usize).and_then(|o| o.as_ref()) else { break };
                let next = c.next_sib;
                place(
                    nodes, cur, ncx, ncy, 0, 0, w, h, force_kids, FlexAxis::None, recomputed, old_abs, vp, damage,
                    placed, hops + 1, density, font_scale, flex, guide, wrap,
                );
                cur = next;
            }
        }
    }
}

#[cfg(test)]
mod wrap_tests {
    use super::wrap_rows;

    /// 每字节 2px 的合成宽度（CJK 码点 = 6px）。
    fn w(s: &[u8]) -> u32 {
        s.len() as u32 * 2
    }

    #[test]
    fn latin_breaks_after_spaces() {
        // "ab cd" 限宽 6："ab " = 6 可容；再加 'c' → 8 → 在空格后断。
        let (st, rows, mw) = wrap_rows(b"ab cd", 6, &w);
        assert_eq!((rows, mw, st[0], st[1], st[2]), (2, 6, 0, 3, 5));
    }

    #[test]
    fn cjk_breaks_before_a_codepoint() {
        // "中文"（各 3 字节 = 6px）限宽 6：第一字可容；第二字 → 12 → 在第二字前断。
        let (st, rows, mw) = wrap_rows("中文".as_bytes(), 6, &w);
        assert_eq!((rows, mw, st[1], st[2]), (2, 6, 3, 6));
    }

    #[test]
    fn cjk_multi_char_rows_pack_full_width_and_rewind() {
        // "中文测试"（每字 3 字节 = 6px）限宽 12：每行应完整放 2 个字（6 字节），
        // 不能退化为首字后就断行。
        let (st, rows, mw) = wrap_rows("中文测试".as_bytes(), 12, &w);
        assert_eq!((rows, mw, st[0], st[1], st[2]), (2, 12, 0, 6, 12));
    }

    #[test]
    fn emergency_break_inside_an_overlong_word() {
        // "abcdef" 限宽 6：没有空格 → "abc" = 6 可容，'d' → 8 → 在 'd' 前紧急断。
        let (st, rows, _) = wrap_rows(b"abcdef", 6, &w);
        assert_eq!((rows, st[1], st[2]), (2, 3, 6));
    }

    #[test]
    fn empty_text_is_one_empty_row() {
        let (st, rows, mw) = wrap_rows(b"", 100, &w);
        assert_eq!((rows, mw, st[0], st[1]), (1, 0, 0, 0));
    }
}
