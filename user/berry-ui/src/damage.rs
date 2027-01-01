//! berry-ui 脏区引擎（GUI-3——`docs/GUI-3实施设计草案-v1.0.md` §3.4；gfx
//! 坑 5「负 w/h max(0,·) 收口」+ 坑 10「坐标三套显式换算」的执法面）。
//!
//! - [`RectI`]：内部几何 i32 面（**负 w/h 内部恒非法**——`new` 收口）；
//!   与 wire 面（`berry_guiproto::Rect` u32）互转一律显式饱和，无裸
//!   `as`（§0 铁律）。
//! - [`try_merge`]：Σ×1.25 浪费帽合并判定（包络×`MERGE_WASTE_DEN` ≤
//!   面积和×`MERGE_WASTE_NUM` 用 u128 中间量——u64 巨参不溢出不 panic）。
//!   相交对**非恒可并**（分形）：并集为矩形的相交形（包含/十字/边贴）
//!   包络 = 并集 ≤ 面积和——恒可并；L 形角交包络可超面积和
//!   （(0,0,100,1)+(0,0,1,100)：包络 10000 > Σ 200 → 拒并）。无相交
//!   特判，一律走浪费帽（design §3.4「相交恒可并」为过强断言——以
//!   §6 冻结判定式为准）。
//! - [`DamageSet`]：K≤`DAMAGE_MAX`=8 定容集——与既有矩形试并（优先
//!   相交者）；满 8 找最小包络可并对；无可并可并 → `full=true` 清矩
//!   形集（FULL 后 add no-op）。**零面积矩形入集即丢弃**（clip 后残
//!   片的常规归宿）。
//! - [`RectSet`]：不相交矩形集（遮挡剔除的几何底座）——入集自动与既
//!   有不相交化；容量溢出保守**少记覆盖**（is_covered 更常返 false →
//!   多画不少画——画家算法下多画是正确性冗余、少画是视觉洞）。
//!
//! 零 panic / 零分配：全定容栈缓冲；u64 巨参（w/h = u32::MAX 量级）
//! 的面积/比较走 u128 中间量饱和收口。

use berry_guiproto::Rect;

/// 合并浪费帽分子（Σ×1.25 = ×5/4——§6 冻结）。
pub const MERGE_WASTE_NUM: u64 = 5;
/// 合并浪费帽分母。
pub const MERGE_WASTE_DEN: u64 = 4;

// ---------- 内部几何（i32 面） ----------

/// 内部几何矩形：坐标三套之「内部 i32」（§0 铁律）。负 w/h 内部恒非
/// 法——[`RectI::new`] 收口（gfx 坑 5）；坐标可负（屏幕外/动画偏移），
/// 尺寸恒 ≥ 0。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// 零矩形常量（RectSet 定容数组的初值面）。
pub(crate) const RECTI_ZERO: RectI = RectI { x: 0, y: 0, w: 0, h: 0 };

impl RectI {
    /// 构造收口：w/h 取 `max(0, ·)`——负尺寸（敌意/溢出中间量）折零
    /// 而非带毒入集。
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w: if w < 0 { 0 } else { w }, h: if h < 0 { 0 } else { h } }
    }

    /// 零尺寸判空（w 或 h 为 0）。
    pub const fn is_empty(&self) -> bool {
        self.w == 0 || self.h == 0
    }

    /// 右/下开边界（饱和加——i32::MAX 侧不 panic）。
    pub fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    pub fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    /// 面积（u64——(2^32−1)² < u64::MAX 恰容纳）。
    pub fn area(&self) -> u64 {
        self.w as i64 as u64 * self.h as i64 as u64
    }

    /// 点包含（半开区间）。
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }

    /// 交集（无交 → 零尺寸；i64 中间量防 i32 减法溢出）。
    pub fn intersect(&self, other: &RectI) -> RectI {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let r = (self.right() as i64).min(other.right() as i64);
        let b = (self.bottom() as i64).min(other.bottom() as i64);
        RectI::new(x, y, i64_to_i32_sat(r - x as i64), i64_to_i32_sat(b - y as i64))
    }

    /// 包络（最小覆盖两者的矩形）。
    pub fn envelope(&self, other: &RectI) -> RectI {
        let x = self.x.min(other.x);
        let y = self.y.min(other.y);
        let r = (self.right() as i64).max(other.right() as i64);
        let b = (self.bottom() as i64).max(other.bottom() as i64);
        RectI::new(x, y, i64_to_i32_sat(r - x as i64), i64_to_i32_sat(b - y as i64))
    }

    /// i32 → wire u32：负侧饱和 0（前提 = 已 clip viewport——Ui::
    /// damage_rect 收口侧义务；正侧 i32::MAX < u32::MAX 直转）。
    pub fn to_wire(&self) -> Rect {
        Rect {
            x: neg_sat_u32(self.x),
            y: neg_sat_u32(self.y),
            w: self.w.max(0) as u32,
            h: self.h.max(0) as u32,
        }
    }

    /// wire u32 → i32：checked 饱和（> i32::MAX → i32::MAX）。
    pub fn from_wire(r: &Rect) -> RectI {
        RectI::new(
            u32_to_i32_sat(r.x),
            u32_to_i32_sat(r.y),
            u32_to_i32_sat(r.w),
            u32_to_i32_sat(r.h),
        )
    }
}

/// i32 负值 → u32 饱和 0（坐标单侧饱和——尺寸侧由 `new` 收口恒 ≥0）。
fn neg_sat_u32(v: i32) -> u32 {
    if v < 0 {
        0
    } else {
        v as u32
    }
}

/// u32 → i32 饱和（> i32::MAX → i32::MAX）。
pub(crate) fn u32_to_i32_sat(v: u32) -> i32 {
    if v > i32::MAX as u32 {
        i32::MAX
    } else {
        v as i32
    }
}

/// i64 → i32 饱和（双侧）。
pub(crate) fn i64_to_i32_sat(v: i64) -> i32 {
    if v > i32::MAX as i64 {
        i32::MAX
    } else if v < i32::MIN as i64 {
        i32::MIN
    } else {
        v as i32
    }
}

// ---------- 合并判定 ----------

/// wire u32 两矩形交集判（u64 右/下界——x+w 可越 u32 域）。
fn wire_intersects(a: &Rect, b: &Rect) -> bool {
    let ar = a.x as u64 + a.w as u64;
    let ab = a.y as u64 + a.h as u64;
    let br = b.x as u64 + b.w as u64;
    let bb = b.y as u64 + b.h as u64;
    (a.x.max(b.x) as u64) < ar.min(br) && (a.y.max(b.y) as u64) < ab.min(bb)
}

/// 使用宽端点，避免右/下界超过 u32 时将部分覆盖误判为完全包含。
fn covers(outer: &Rect, inner: &Rect) -> bool {
    outer.x <= inner.x && outer.y <= inner.y
        && u64::from(outer.x) + u64::from(outer.w) >= u64::from(inner.x) + u64::from(inner.w)
        && u64::from(outer.y) + u64::from(outer.h) >= u64::from(inner.y) + u64::from(inner.h)
}

/// wire u32 两矩形包络（u64 几何 → u32 饱和收口）。
fn wire_envelope(a: &Rect, b: &Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let r = (a.x as u64 + a.w as u64).max(b.x as u64 + b.w as u64);
    let bo = (a.y as u64 + a.h as u64).max(b.y as u64 + b.h as u64);
    Rect {
        x,
        y,
        w: u64_to_u32_sat(r - x as u64),
        h: u64_to_u32_sat(bo - y as u64),
    }
}

/// u64 → u32 饱和（pub(crate) 单源：本面 wire_envelope + layout/metrics
/// 的 u64 宽累计收口共用——GUI-6 D28 metrics 抽出）。
pub(crate) fn u64_to_u32_sat(v: u64) -> u32 {
    if v > u32::MAX as u64 {
        u32::MAX
    } else {
        v as u32
    }
}

/// Σ×1.25 浪费帽合并判定（§6 冻结签名）：`envelope.area() ×
/// MERGE_WASTE_DEN ≤ (a.area + b.area) × MERGE_WASTE_NUM` 则可并、返
/// 包络；**严格大于即拒并**（返 None）。u128 中间量——u32::MAX 量级
/// 巨参的 ×5 乘积不溢出不 panic。相交对分形：并集为矩形（包含/十
/// 字/边贴）时包络 = 并集 ≤ 面积和——恒可并；L 形角交包络可超面积
/// 和（(0,0,100,1)+(0,0,1,100)：包络 10000 > Σ 200 → 拒并）。无相
/// 交特判，一律走浪费帽（design §3.4「相交恒可并」为过强断言——
/// §6 冻结判定式为准）。
pub fn try_merge(a: &Rect, b: &Rect) -> Option<Rect> {
    if a.w == 0 || a.h == 0 || b.w == 0 || b.h == 0 {
        return None; // 零面积不入合并代数（调用侧 add 已丢弃，防御双保险）
    }
    let env = wire_envelope(a, b);
    // 饱和包络仅能作摘要；宽高已经截断时不能拿它替代原矩形。
    if !covers(&env, a) || !covers(&env, b) { return None; }
    let env_area = env.w as u128 * env.h as u128;
    let sum = (a.w as u128 * a.h as u128) + (b.w as u128 * b.h as u128);
    if env_area * MERGE_WASTE_DEN as u128 <= sum * MERGE_WASTE_NUM as u128 {
        Some(env)
    } else {
        None
    }
}

// ---------- 脏区集（wire 面） ----------

/// 脏区定容集（K≤8 + FULL 哨兵）。`rects[..count]` 恒有效；`full` 真
/// 时 count 恒 0（FULL = 全屏重绘语义，矩形集已清）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageSet {
    pub rects: [Rect; berry_guiproto::DAMAGE_MAX],
    pub count: u8,
    pub full: bool,
    /// pre-merge 入集尝试计数（GUI-6 段E D19 S7 度量面）：`add` 入口
    /// 逐次 +1（饱和 u16；含 FULL/零面积早退者——「入集尝试」口径），
    /// 与合并后存活 `count` 对拍 = 合并率可观测。`add_full` 不计（非
    /// add 入口）；`new`/`clear` 归零（drain 换新即每帧重置）。
    pub adds: u16,
}

impl DamageSet {
    /// 增量软光栅：仅接收非 FULL 的脏区集，空集零写。整帧由宿主决定清底色。
    /// 先校验所有 wire 坐标，再由图形队列按命令依赖和裁剪成本决定是否分片。
    pub fn raster_incremental(
        &self, dl: &berry_gfx::cmd::DisplayList<'_>, fb: &mut [u8],
        desc: &berry_gfx::color::TextureDesc, transparent: bool,
    ) -> Result<(), berry_gfx::queue::SubmitError> {
        use berry_gfx::{cmd::Rect as Clip, queue::{Queue, SubmitError}};
        let n = self.count as usize;
        let mut clips = [Clip::new(0, 0, 0, 0); berry_guiproto::DAMAGE_MAX];
        if self.full || n > clips.len() { return Err(SubmitError::BadDirtyRect); }
        let cv = |v| i32::try_from(v).map_err(|_| SubmitError::BadDirtyRect);
        for (dst, r) in clips.iter_mut().zip(&self.rects[..n]) {
            *dst = Clip::new(cv(r.x)?, cv(r.y)?, cv(r.w)?, cv(r.h)?);
        }
        Queue::new().submit_damage(dl, fb, desc, &clips[..n], transparent)
    }

    pub const fn new() -> Self {
        Self {
            rects: [Rect { x: 0, y: 0, w: 0, h: 0 }; berry_guiproto::DAMAGE_MAX],
            count: 0,
            full: false,
            adds: 0,
        }
    }

    /// 空集判（full=false 且 count=0——FULL 语义 = 非空）。
    pub const fn is_empty(&self) -> bool {
        !self.full && self.count == 0
    }

    /// 追加一条脏区矩形（**入集前应已 clip viewport**——Ui::
    /// damage_rect 侧义务；本面零面积/FULL 后 no-op）：
    /// 1. 与既有矩形试并（优先相交者，其次包络最小者）——并成即位替换；
    /// 2. 未并可且 count < 8 → 直挂；
    /// 3. count == 8 → 找既有两两最小包络可并对（并出一槽）再挂；
    /// 4. 无可并可并 → `full=true` 清矩形集。
    pub fn add(&mut self, r: Rect) {
        self.adds = self.adds.saturating_add(1); // 入集尝试计数（见字段注）
        if self.full || r.w == 0 || r.h == 0 {
            return;
        }
        // 父节点与子节点同帧失效时不重复提交被覆盖的像素。
        if self.iter().any(|old| covers(old, &r)) { return; }
        // ① 优先相交者中的可并（最小包络）
        let mut hit: Option<(usize, Rect)> = None;
        for pass in 0..2 {
            for i in 0..self.count as usize {
                let inter = wire_intersects(&self.rects[i], &r);
                if pass == 0 && !inter {
                    continue; // 第一轮只看相交者
                }
                if let Some(m) = try_merge(&self.rects[i], &r) {
                    let better = match &hit {
                        Some((_, hm)) => area_le(&m, hm),
                        None => true,
                    };
                    if better {
                        hit = Some((i, m));
                    }
                }
            }
            if hit.is_some() {
                break; // 有相交可并对即取（非相交者不让位）
            }
        }
        if let Some((i, m)) = hit {
            self.rects[i] = m;
            // 仅删除完整包含项，不连锁扩张包络；原有 1.25 浪费上限保持不变。
            let mut keep = 0;
            for j in 0..self.count as usize {
                if i == j || !covers(&m, &self.rects[j]) {
                    self.rects[keep] = self.rects[j];
                    keep += 1;
                }
            }
            self.count = keep as u8;
            return;
        }
        // ② 未并可并：未满直挂
        if (self.count as usize) < berry_guiproto::DAMAGE_MAX {
            self.rects[self.count as usize] = r;
            self.count += 1;
            return;
        }
        // ③ 满 8：既有两两找最小包络可并对并出一槽再挂
        let mut best: Option<(usize, usize, Rect)> = None;
        for i in 0..self.count as usize {
            for j in (i + 1)..self.count as usize {
                if let Some(m) = try_merge(&self.rects[i], &self.rects[j]) {
                    let better = match &best {
                        Some((_, _, bm)) => area_le(&m, bm),
                        None => true,
                    };
                    if better {
                        best = Some((i, j, m));
                    }
                }
            }
        }
        if let Some((i, j, m)) = best {
            // j 挪尾收缩、i 位放包络（槽序无语义——纯集）
            let last = self.count as usize - 1;
            self.rects[i] = m;
            self.rects[j] = self.rects[last];
            self.count -= 1;
            self.rects[self.count as usize] = r;
            self.count += 1;
            return;
        }
        // ④ 无可并可并 → FULL 清集
        self.full = true;
        self.count = 0;
    }

    /// FULL 直置（动画 Transform/大改面——全屏重绘语义）。
    pub fn add_full(&mut self) {
        self.full = true;
        self.count = 0;
    }

    /// 有效矩形迭代（FULL 时空——FULL 语义由 full 位承载）。
    pub fn iter(&self) -> impl Iterator<Item = &Rect> {
        self.rects[..self.count as usize].iter()
    }

    /// 全集包络（full → None = 「包络无意义，按全屏处理」；空集 →
    /// None）。u64 几何收口。
    pub fn envelope(&self) -> Option<Rect> {
        if self.full || self.count == 0 {
            return None;
        }
        let mut acc = self.rects[0];
        for r in self.rects[1..self.count as usize].iter() {
            acc = wire_envelope(&acc, r);
        }
        Some(acc)
    }

    /// Σ面积（FULL → u64::MAX 语义——「至少这么大」的上界陈述）。
    pub fn union_px(&self) -> u64 {
        if self.full {
            return u64::MAX;
        }
        let mut sum: u128 = 0;
        for r in self.rects[..self.count as usize].iter() {
            sum += r.w as u128 * r.h as u128;
        }
        if sum > u64::MAX as u128 {
            u64::MAX
        } else {
            sum as u64
        }
    }

    pub fn clear(&mut self) {
        self.full = false;
        self.count = 0;
        self.adds = 0; // 换新归零（drain 面每帧重置口径）
    }
}

fn area_le(a: &Rect, b: &Rect) -> bool {
    let aa = a.w as u128 * a.h as u128;
    let ab = b.w as u128 * b.h as u128;
    aa <= ab
}

// ---------- 不相交矩形集（遮挡剔除几何底座） ----------

/// 可见片族的固定缓冲帽（N≤16 时 4N+4=68 的上界 + 4 余量；更大 N 的
/// 病态几何走保守丢弃——见 [`RectSet::visible`]）。
const VISIBLE_PIECE_CAP: usize = 72;

/// 不相交矩形集（遮挡覆盖面）：入集自动与既有不相交化（`add` 先减后
/// 入）；容量 N 溢出保守**少记覆盖**——`is_covered` 更常 false → 剔除
/// 更保守（多画不少画）。paint 的遮挡源 = 实心 Rect 叶子（Text 蜂格
/// 有洞恒不遮挡——§3.5）。
#[derive(Debug, Clone, Copy)]
pub struct RectSet<const N: usize> {
    rects: [RectI; N],
    len: usize,
}

/// 单矩形挖洞的余片（≤4 条带：上/下/左/右）。无交 → 原样一片。
pub(crate) fn subtract_one(target: RectI, hole: RectI) -> ([RectI; 4], usize) {
    let inter = target.intersect(&hole);
    if inter.is_empty() {
        return ([target, RECTI_ZERO, RECTI_ZERO, RECTI_ZERO], 1);
    }
    let mut n = 0usize;
    let mut out = [RECTI_ZERO; 4];
    // 上带（target 顶到 inter 顶）
    out[n] = RectI::new(target.x, target.y, target.w, inter.y - target.y);
    if !out[n].is_empty() {
        n += 1;
    }
    // 下带（inter 底到 target 底）
    out[n] = RectI::new(target.x, inter.bottom(), target.w, target.bottom() - inter.bottom());
    if !out[n].is_empty() {
        n += 1;
    }
    // 左带（inter 竖带左翼）
    out[n] = RectI::new(target.x, inter.y, inter.x - target.x, inter.h);
    if !out[n].is_empty() {
        n += 1;
    }
    // 右带（inter 竖带右翼）
    out[n] = RectI::new(inter.right(), inter.y, target.right() - inter.right(), inter.h);
    if !out[n].is_empty() {
        n += 1;
    }
    (out, n)
}

impl<const N: usize> RectSet<N> {
    pub const fn new() -> Self {
        Self { rects: [RECTI_ZERO; N], len: 0 }
    }

    /// 入集（返回 false = 满帽拒入）：先 `subtract` 自身于既有（保持
    /// 不相交不变量）再占槽。零面积 = 无覆盖贡献，恒 true。
    pub fn add(&mut self, r: RectI) -> bool {
        if r.is_empty() {
            return true;
        }
        self.subtract(r);
        if self.len >= N {
            return false; // 满帽：r 覆盖丢失（保守少记——多画不少画）
        }
        self.rects[self.len] = r;
        self.len += 1;
        true
    }

    /// 补集减：自集内每片挖去 r（挖后 ≤4 片；容量溢出的余片保守丢弃
    /// ——少记覆盖方向，见类型注）。
    pub fn subtract(&mut self, r: RectI) {
        if r.is_empty() {
            return;
        }
        // 单个输入最多拆成四片，输出可能追过读游标；必须读原集，不能重读刚写的余片。
        let original = self.rects;
        let mut write = 0usize;
        for &cur in &original[..self.len] {
            let (pieces, np) = subtract_one(cur, r);
            for &piece in &pieces[..np] {
                if write == N {
                    self.len = write;
                    return; // 满帽仅丢余片，不会凭空扩大遮挡。
                }
                self.rects[write] = piece;
                write += 1;
            }
        }
        self.len = write;
    }

    /// r ⊆ 集？（集内矩形两两不相交 → Σ 交面积 == r 面积 ⇔ 覆盖；
    /// 零面积 r 恒 true）。u128 累计防巨参溢出。
    pub fn is_covered(&self, r: &RectI) -> bool {
        if r.is_empty() {
            return true;
        }
        let mut covered: u128 = 0;
        for i in 0..self.len {
            covered += self.rects[i].intersect(r).area() as u128;
        }
        covered == r.area() as u128
    }

    /// r − 集 的最大可见片（空 → 零尺寸）。逐矩形挖洞保留余片族，取
    /// 面积最大者；余片族超 [`VISIBLE_PIECE_CAP`]（N≤16 的 4N+4 精确
    /// 上界外）的病态几何保守丢弃新片——报告偏小，剔除侧安全。
    pub fn visible(&self, r: &RectI) -> RectI {
        if r.is_empty() {
            return RECTI_ZERO;
        }
        let mut pieces = [RECTI_ZERO; VISIBLE_PIECE_CAP];
        pieces[0] = *r;
        let mut np = 1usize;
        for i in 0..self.len {
            let mut next = [RECTI_ZERO; VISIBLE_PIECE_CAP];
            let mut nn = 0usize;
            for k in 0..np {
                let (subs, ns) = subtract_one(pieces[k], self.rects[i]);
                for s in 0..ns {
                    if nn < VISIBLE_PIECE_CAP {
                        next[nn] = subs[s];
                        nn += 1;
                    } // else 病态几何余片丢弃（保守）
                }
            }
            pieces = next;
            np = nn;
            if np == 0 {
                return RECTI_ZERO; // 全盖
            }
        }
        let mut best = RECTI_ZERO;
        for k in 0..np {
            if pieces[k].area() > best.area() {
                best = pieces[k];
            }
        }
        best
    }

    /// 覆盖总面积（集内不相交 → 直和 无双计）。
    pub fn area(&self) -> u64 {
        let mut sum: u128 = 0;
        for i in 0..self.len {
            sum += self.rects[i].area() as u128;
        }
        if sum > u64::MAX as u128 {
            u64::MAX
        } else {
            sum as u64
        }
    }

    /// 集内矩形数。
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: i32, y: i32, w: i32, h: i32) -> RectI {
        RectI::new(x, y, w, h)
    }

    fn splitmix64(state: &mut u64) -> u64 {
        *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 回归：既有片被挖成多条带时，后写的余片盖掉了还没读到的下一片——覆盖面丢一片、
    /// 另一片重复入集。A(0,0,100,100)、B(0,0,100,10) 先入集，C(40,40,20,20) 把首片
    /// 挖成四条带时曾盖掉 B：面积虚高到 13_000、B 失记、x∈[100,110) 这条无覆盖带被
    /// 误判全盖（误判全盖 = 遮挡剔除丢画面）。
    #[test]
    fn rectset_subtract_must_not_overwrite_unread_entries() {
        let mut rs: RectSet<16> = RectSet::new();
        assert!(rs.add(r(0, 0, 100, 100)));
        assert!(rs.add(r(0, 0, 100, 10)));
        assert!(rs.add(r(40, 40, 20, 20)));
        assert_eq!(rs.len(), 6);
        assert_eq!(rs.area(), 10_000, "A 并 B 并 C = A");
        let pieces = [
            r(0, 10, 100, 30),
            r(0, 60, 100, 40),
            r(0, 40, 40, 20),
            r(60, 40, 40, 20),
            r(0, 0, 100, 10),
            r(40, 40, 20, 20),
        ];
        for i in 0..rs.len() {
            assert_eq!(rs.rects[i], pieces[i], "余片 {i}");
        }
        assert!(rs.is_covered(&r(0, 0, 100, 10)), "B 仍在集里");
        assert!(rs.is_covered(&r(40, 30, 20, 40)));
        assert!(!rs.is_covered(&r(90, 60, 20, 20)), "x∈[100,110) 无覆盖——误判全盖即视觉洞");
    }

    /// 位图模型对拍（种子写死）：12×12 格上随机加格对齐矩形。容量不溢出时集的面积
    /// 必须等于模型的覆盖格数；`is_covered` 当且仅当模型里 r 的格子全覆盖；集内两两
    /// 不相交；`visible` 的余片不碰任何已盖格——「只剔真被盖住的」是遮挡剔除的安全线。
    #[test]
    fn rectset_matches_bitmap_model_under_random_overlap() {
        const G: usize = 12;
        let mut state = 0x2026_1207_D00D_FEEDu64;
        let mut adds = 0u32;
        for round in 0..40 {
            let mut rs: RectSet<512> = RectSet::new();
            let mut model = [[false; G]; G];
            for step in 0..14 {
                let x = (splitmix64(&mut state) % G as u64) as usize;
                let y = (splitmix64(&mut state) % G as u64) as usize;
                let w = ((splitmix64(&mut state) % G as u64) as usize + 1).min(G - x);
                let h = ((splitmix64(&mut state) % G as u64) as usize + 1).min(G - y);
                assert!(rs.add(r(x as i32, y as i32, w as i32, h as i32)), "余片至多 13×13 格，容量 512 不溢出");
                adds += 1;
                for row in &mut model[y..y + h] {
                    for cell in &mut row[x..x + w] {
                        *cell = true;
                    }
                }
                let covered: u64 = model.iter().flat_map(|row| row.iter()).filter(|&&c| c).count() as u64;
                assert_eq!(rs.area(), covered, "round {round} step {step}：面积须等于覆盖格数");
                for i in 0..rs.len() {
                    for j in (i + 1)..rs.len() {
                        assert!(rs.rects[i].intersect(&rs.rects[j]).is_empty(), "集内须两两不相交");
                    }
                }
                for yy in 0..G {
                    for xx in 0..G {
                        assert_eq!(rs.is_covered(&r(xx as i32, yy as i32, 1, 1)), model[yy][xx], "格 ({xx},{yy})");
                    }
                }
                // 整宽横带与整高竖带：全覆盖才判盖住。
                for yy in 0..G {
                    for h in 1..=(G - yy) {
                        let whole = model[yy..yy + h].iter().all(|row| row.iter().all(|&c| c));
                        assert_eq!(rs.is_covered(&r(0, yy as i32, G as i32, h as i32)), whole, "横带 y={yy} h={h}");
                        let vis = rs.visible(&r(0, yy as i32, G as i32, h as i32));
                        assert_eq!(vis.is_empty(), whole, "全盖才无可见片");
                        for i in 0..rs.len() {
                            assert!(rs.rects[i].intersect(&vis).is_empty(), "可见片不许碰遮挡片");
                        }
                        for cy in vis.y..vis.bottom() {
                            for cx in vis.x..vis.right() {
                                assert!(!model[cy as usize][cx as usize], "可见片落在已盖格上");
                            }
                        }
                    }
                }
                for xx in 0..G {
                    for w in 1..=(G - xx) {
                        let whole = (0..G).all(|yy| model[yy][xx..xx + w].iter().all(|&c| c));
                        assert_eq!(rs.is_covered(&r(xx as i32, 0, w as i32, G as i32)), whole, "竖带 x={xx} w={w}");
                    }
                }
            }
        }
        assert_eq!(adds, 40 * 14);
    }

    /// 挖洞余片的几何边界：边贴边与零面积不算相交（原样一片）；角交两条带；贴边交三条带；
    /// 内部交四条带；全盖零片。每种情形面积守恒（target − 交）。
    #[test]
    fn subtract_one_band_boundaries() {
        let t = r(10, 10, 20, 20);
        for hole in [r(30, 10, 5, 5), r(10, 30, 5, 5), r(0, 0, 5, 5), r(29, 29, 0, 5), r(0, 0, 0, 0)] {
            let (p, n) = subtract_one(t, hole);
            assert_eq!((n, p[0]), (1, t), "边贴边/零面积：{hole:?}");
        }
        // 角交（右下角 2×2）：上带 + 左带。
        let (p, n) = subtract_one(t, r(28, 28, 4, 4));
        assert_eq!(n, 2);
        assert_eq!((p[0], p[1]), (r(10, 10, 20, 18), r(10, 28, 18, 2)));
        // 贴下边交（x∈[15,25)、y∈[26,30)）：上带 + 左翼 + 右翼。
        let (p, n) = subtract_one(t, r(15, 26, 10, 4));
        assert_eq!(n, 3);
        assert_eq!((p[0], p[1], p[2]), (r(10, 10, 20, 16), r(10, 26, 5, 4), r(25, 26, 5, 4)));
        // 内部交（4×4 居中）：四条带。
        let (p, n) = subtract_one(t, r(18, 18, 4, 4));
        assert_eq!(n, 4);
        assert_eq!((p[0], p[1], p[2], p[3]), (r(10, 10, 20, 8), r(10, 22, 20, 8), r(10, 18, 8, 4), r(22, 18, 8, 4)));
        // 全盖 → 零片。
        assert_eq!(subtract_one(t, r(0, 0, 100, 100)).1, 0);
        assert_eq!(subtract_one(t, t).1, 0);

        // 面积守恒：遍历 target 附近的所有格对齐洞。
        for hy in 0..=30 {
            for hx in 0..=30 {
                for (hw, hh) in [(0, 1), (1, 0), (1, 1), (5, 5), (20, 20), (31, 31), (5, 31)] {
                    let hole = r(hx, hy, hw, hh);
                    let (p, n) = subtract_one(t, hole);
                    let mut sum: u64 = 0;
                    for k in 0..n {
                        assert!(!p[k].is_empty(), "空片不入族");
                        assert!(p[k].intersect(&hole).is_empty(), "余片不许碰洞");
                        for m in (k + 1)..n {
                            assert!(p[k].intersect(&p[m]).is_empty(), "余片须两两不相交");
                        }
                        sum += p[k].area();
                    }
                    assert_eq!(sum + t.intersect(&hole).area(), t.area(), "面积守恒 {hole:?}");
                }
            }
        }
    }

    /// 极端坐标零 panic：i32 边值与巨尺寸的笛卡儿积上挖洞——不 panic、余片不碰洞、两两
    /// 不相交、非空片才入族；右/下界不饱和的 target 上面积守恒。
    #[test]
    fn subtract_one_extreme_coordinates_do_not_panic() {
        const V: [i32; 6] = [i32::MIN, i32::MIN + 1, -1, 0, i32::MAX - 1, i32::MAX];
        const S: [i32; 4] = [0, 1, 2, i32::MAX];
        let mut cases = 0u32;
        for &tx in &V {
            for &ty in &V {
                for &tw in &S {
                    for &th in &S {
                        let t = r(tx, ty, tw, th);
                        let exact = tx.checked_add(tw).is_some() && ty.checked_add(th).is_some();
                        if t.is_empty() {
                            // 零面积 target：与谁都不相交，原样一片（空）。
                            assert_eq!((subtract_one(t, r(0, 0, 5, 5)).1, subtract_one(t, r(0, 0, 5, 5)).0[0]), (1, t));
                            continue;
                        }
                        for &hx in &V {
                            for &hy in &V {
                                for &hw in &S {
                                    for &hh in &S {
                                        let hole = r(hx, hy, hw, hh);
                                        let (p, n) = subtract_one(t, hole);
                                        cases += 1;
                                        let mut sum: u128 = 0;
                                        for k in 0..n {
                                            assert!(!p[k].is_empty());
                                            assert!(p[k].intersect(&hole).is_empty(), "余片不许碰洞：t={t:?} hole={hole:?}");
                                            sum += p[k].area() as u128;
                                        }
                                        if exact {
                                            assert_eq!(
                                                sum + t.intersect(&hole).area() as u128,
                                                t.area() as u128,
                                                "面积守恒：t={t:?} hole={hole:?}"
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        // 非空 target：36 个位置 × 9 种尺寸（宽高各取 1 / 2 / i32::MAX）；洞：36 × 16 种。
        assert_eq!(cases, 36 * 9 * 36 * 16);
    }

    /// 容量溢出保守少记：余片超帽时后写的丢弃、装不下的新片拒入——只会少记覆盖
    /// （`is_covered` 更常 false → 多画不少画），永不把没盖住的判成盖住。
    #[test]
    fn rectset_capacity_overflow_only_under_reports() {
        let mut rs: RectSet<4> = RectSet::new();
        assert!(rs.add(r(0, 0, 1, 8)));
        assert!(rs.add(r(2, 0, 1, 8)));
        assert!(rs.add(r(4, 0, 1, 8)));
        // 横带 (0,3,8,1) 把三根竖条各切成两段：六片超帽 4——竖条 x=4 的两段被丢，
        // 集已满，横带自己也进不来。
        assert!(!rs.add(r(0, 3, 8, 1)), "满帽拒入");
        assert_eq!(rs.len(), 4);
        assert_eq!(
            (rs.rects[0], rs.rects[1], rs.rects[2], rs.rects[3]),
            (r(0, 0, 1, 3), r(0, 4, 1, 4), r(2, 0, 1, 3), r(2, 4, 1, 4))
        );
        assert_eq!(rs.area(), 14, "真覆盖 29，少记不多记");
        assert!(rs.is_covered(&r(0, 0, 1, 3)));
        assert!(!rs.is_covered(&r(4, 0, 1, 3)), "丢掉的竖条：少记 → 不剔");
        assert!(!rs.is_covered(&r(0, 3, 8, 1)), "拒入的横带：少记 → 不剔");
        assert_eq!(rs.visible(&r(4, 0, 1, 8)), r(4, 0, 1, 8), "整条竖条仍可见");
    }

    /// `visible` 边界：全盖 → 零尺寸；居中挖洞 → 面积最大的那条带（上下等面积取先到的
    /// 上带）；多片遮挡后取剩余最大片。
    #[test]
    fn visible_returns_largest_remaining_piece() {
        let mut rs: RectSet<8> = RectSet::new();
        assert_eq!(rs.visible(&r(10, 10, 20, 20)), r(10, 10, 20, 20), "空集全可见");
        assert!(rs.add(r(10, 10, 20, 20)));
        assert_eq!(rs.visible(&r(10, 10, 20, 20)), RECTI_ZERO, "全盖");
        assert_eq!(rs.visible(&r(12, 12, 4, 4)), RECTI_ZERO, "子块全盖");

        let mut rs: RectSet<8> = RectSet::new();
        assert!(rs.add(r(18, 18, 4, 4)));
        assert_eq!(rs.visible(&r(10, 10, 20, 20)), r(10, 10, 20, 8), "上带 160 与下带 160 等面积，取先到的");
        assert_eq!(rs.visible(&r(0, 0, 0, 5)), RECTI_ZERO, "零面积查询");

        let mut rs: RectSet<8> = RectSet::new();
        assert!(rs.add(r(10, 10, 20, 8)));
        assert!(rs.add(r(10, 26, 20, 4)));
        assert_eq!(rs.visible(&r(10, 10, 20, 20)), r(10, 18, 20, 8), "只剩中段 160");
    }
}

impl RectI {
    /// 第 `row` 行的行顶（行距 `step`），饱和加法——换行 Text 的逐行发射用。
    pub(crate) fn saturating_add_row(&self, row: usize, step: u32) -> i32 {
        self.y.saturating_add(i32::try_from(row).unwrap_or(i32::MAX).saturating_mul(i32::try_from(step).unwrap_or(i32::MAX)))
    }
}
