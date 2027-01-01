//! fg —— 前台真值的纯谓词面（契约 C3）。
//!
//! 「有没有应用在前台」只有一个真值：wmd 窗表里存在可见的非桌面 APP 层窗，判别单源是协议里的 [`gp::wm_foreground_app`]（参选位 = APP 层 ∧ 可见 ∧ 不带桌面旗标 [`gp::WM_WIN_F_DESKTOP`]——旗标由 wmd 按挂接角色打在桌面壳经 [`gp::WM_ROLE_SHELL`] 建的窗上，启动器不必记住自己的窗号）。本模块只做判定与状态机（零 RPC、零 syscall——host 测试面），消费侧（berry-launcher frameloop）负责查表、迁移与收口。
//!
//! 前台状态机 [`FgState`]：真值、表查拍点、快查窗与观察窗集中在一处，进前台、离前台、武装快查、查败重查都经它的方法——拍点只在 `enter`/`arm_*`/`retry_fast`/`step` 里写，等待帽（[`FgState::deadline`]）永不为 0（内核 `wait_many` 的 deadline 0 是 poll 语义，无事件即回 -EAGAIN，泵按致命错 park——这里从结构上关掉）。

use berry_guiproto as gp;

/// 前台态表查拍距：前台态与拉起后观察窗内 2 Hz 轮询（表变更事件的兜底——事件帧尽力而为、满即丢）——「应用退场 → 桌面整帧上屏」的时延上界 = 一个拍距加一帧。
pub const FG_POLL_NS: u64 = 500 * 1_000_000;
/// 快查拍距（导航键后与查败重查：100ms 一查，把回桌面的时延压到 wmd 返回兜底窗加两拍）。
pub const FG_POLL_FAST_NS: u64 = 100 * 1_000_000;
/// 快查窗长（导航键后、查败后至多查这么久，之后回 2 Hz）。
pub const FG_FAST_WAIT_NS: u64 = 2_000 * 1_000_000;
/// 拉起回执后的观察窗长：应用建窗可能慢于回执，窗内 2 Hz 查表等它的窗；窗满仍无窗 = 应用没建窗就死或卡住，桌面本就完整，停查不欠账。
pub const FG_WATCH_NS: u64 = 15 * 1_000_000_000;
/// 带内改文节点暂存帽（现役只有关机键格与状态栏左组两类——一拍内至多两笔；2026-12-02 起
/// 加载灯与呼吸灯的翻字、2026-12-03 起时钟换字都标左组整组，见启动器 frameloop 的 LAMP_OFF；
/// 帽留四格是余量）。
pub const BAND_DIRTY_MAX: usize = 4;

/// 应用窗判据（与 [`gp::wm_foreground_app`] 的参选位同口径）：APP 层 ∧ 不带桌面旗标。
pub fn is_app_win(e: &gp::WmEntry) -> bool {
    e.layer == gp::WM_LAYER_APP && e.flags & gp::WM_WIN_F_DESKTOP == 0
}

/// 前台应用窗（协议单源的薄包装；count 截断外的表项不读）：持焦者优先、否则表序首枚；None = 桌面态（空表、只有桌面壳窗、应用窗全被收起）。
pub fn foreground_win(snap: &gp::WmSnapshot) -> Option<u16> {
    gp::wm_foreground_app(&snap.entries[..snap.count])
}

/// 前台应用窗的表项（带有效几何——输入路由把屏幕坐标换成窗内坐标时减它的原点；[`foreground_win`]
/// 选出的那枚）；None = 桌面态。
pub fn foreground_entry(snap: &gp::WmSnapshot) -> Option<&gp::WmEntry> {
    let wid = foreground_win(snap)?;
    snap.entries[..snap.count].iter().find(|e| e.id == wid)
}

/// 在焦 ∧ 应用窗（wmd 单焦点槽下至多一枚）。
pub fn focused_app_win(snap: &gp::WmSnapshot) -> Option<u16> {
    snap.entries
        .iter()
        .take(snap.count)
        .find(|e| is_app_win(e) && e.flags & gp::WM_WIN_F_FOCUSED != 0)
        .map(|e| e.id)
}

/// 前台真值判别：窗表里存在可见的非桌面 APP 层窗。查表失败不经此函数（消费侧：查败不改态）。
pub fn foreground(snap: &gp::WmSnapshot) -> bool {
    foreground_win(snap).is_some()
}

/// 一次表查的结局（纯谓词）：桌面态与查败分开——查败不当「表空」（查败即离前台会在中继瞬态上把还活着的应用画面盖掉）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    /// 表里有前台应用窗。
    Fg,
    /// 查成，表里没有前台应用窗。
    Desk,
    /// 查败：状态应答的 st（畸形应答时为首字节）。
    Bad(u8),
}

/// 表查结局分类。
pub fn look(snap: Result<&gp::WmSnapshot, u8>) -> Look {
    match snap {
        Ok(s) if foreground(s) => Look::Fg,
        Ok(_) => Look::Desk,
        Err(st) => Look::Bad(st),
    }
}

/// 前台真值迁移（纯谓词）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FgChange {
    Enter,
    Leave,
}

/// 假→真 = Enter，真→假 = Leave，不变 = None。
pub fn fg_change(old: bool, now: bool) -> Option<FgChange> {
    match (old, now) {
        (false, true) => Some(FgChange::Enter),
        (true, false) => Some(FgChange::Leave),
        _ => None,
    }
}

/// 下一次表查拍距：快查窗内 100ms，否则 500ms。
pub fn fg_poll_step_ns(t_now: u64, fast_until: u64) -> u64 {
    if t_now < fast_until {
        FG_POLL_FAST_NS
    } else {
        FG_POLL_NS
    }
}

/// 前台状态机（纯数据，host 测试面）：真值 + 表查拍点 + 快查窗 + 观察窗。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FgState {
    /// 前台真值（上一次查成时的「窗表里有前台应用窗」）。
    pub fg: bool,
    /// 下次表查拍（0 = 尚未定拍；等待帽取值时由 [`Self::deadline`] 兜成非零）。
    pub poll_next_ns: u64,
    /// 快查窗截止（导航键后、查败后 +[`FG_FAST_WAIT_NS`]：100ms 一查）。
    pub fast_until: u64,
    /// 观察窗截止（拉起回执后 +[`FG_WATCH_NS`]：窗内 2Hz 查表等应用建窗）。
    pub watch_until: u64,
}

impl FgState {
    pub const fn new() -> Self {
        FgState { fg: false, poll_next_ns: 0, fast_until: 0, watch_until: 0 }
    }

    /// 进前台（真值假→真）：置位、开观察窗、下一拍即查（拍点 = 现在，非零）。
    pub fn enter(&mut self, t_now: u64) {
        self.fg = true;
        self.watch_until = t_now.saturating_add(FG_WATCH_NS);
        self.poll_next_ns = t_now;
    }

    /// 离前台（真值真→假）：清态、关快查窗与观察窗（回桌面稳态零 RPC）。
    pub fn leave(&mut self) {
        self.fg = false;
        self.fast_until = 0;
        self.watch_until = 0;
    }

    /// 拉起回执到手：开观察窗、下一拍即查（真值不变）。
    pub fn arm_watch(&mut self, t_now: u64) {
        self.watch_until = t_now.saturating_add(FG_WATCH_NS);
        self.poll_next_ns = t_now;
    }

    /// 武装快查拍（导航键后）：下一拍即查（拍点 = 现在）、其后 100ms 一查，至快查窗满。
    pub fn arm_fast(&mut self, t_now: u64) {
        self.fast_until = t_now.saturating_add(FG_FAST_WAIT_NS);
        self.poll_next_ns = t_now;
    }

    /// 查败重查（不改态、不重画）：开快查窗（桌面稳态也得为这一拍醒来）、[`FG_POLL_FAST_NS`] 后再查——不写「现在」是防 wmd 持续给坏应答时零拍距自旋。
    pub fn retry_fast(&mut self, t_now: u64) {
        self.fast_until = t_now.saturating_add(FG_FAST_WAIT_NS);
        self.poll_next_ns = t_now.saturating_add(FG_POLL_FAST_NS);
    }

    /// 表查是否在册：前台态、观察窗内、快查窗内三者任一成立即要查；都不成立 = 桌面稳态零 RPC。
    pub fn active(&self, t_now: u64) -> bool {
        self.fg || t_now < self.watch_until || t_now < self.fast_until
    }

    /// 表查是否到期：在册且拍点已到才查。
    pub fn due(&self, t_now: u64) -> bool {
        self.active(t_now) && t_now >= self.poll_next_ns
    }

    /// 查过一次：下一拍点 = 现在 + 拍距。
    pub fn step(&mut self, t_now: u64) {
        self.poll_next_ns = t_now.saturating_add(fg_poll_step_ns(t_now, self.fast_until));
    }

    /// 等待帽（泵的 extra_deadline）：在册才给；永不为 0——拍点未定或已过时给「现在」（等待即 TIMEDOUT 醒、下一拍即查），绝不把 0 交给内核的 poll 语义。
    pub fn deadline(&self, t_now: u64) -> Option<u64> {
        if self.active(t_now) {
            Some(self.poll_next_ns.max(t_now))
        } else {
            None
        }
    }
}

/// 返回键计划（契约 C5）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BackPlan {
    /// 无应用窗 = 桌面语义（不发 BACK——BACK 落到自窗，wmd 会把桌面窗兜底销掉）。
    Desktop,
    /// 焦点已在应用窗：直接发 BACK。
    SendBack,
    /// 有前台应用窗但焦点在自窗：先 FOCUS 该窗再发 BACK。
    FocusThenBack(u16),
}

/// 返回键计划判别：焦点已在应用窗 = 直接发 BACK（wmd 把 WM_EVT_BACK 投给该窗属主，不消费则 500ms 兜底收窗）；有前台应用窗但焦点在自窗（wmd refocus 回落桌面窗的常态）= 先 FOCUS 该窗再发 BACK——绝不让 BACK 落到自窗；无应用窗 = 桌面语义，不发 BACK。
pub fn back_plan(snap: &gp::WmSnapshot) -> BackPlan {
    if focused_app_win(snap).is_some() {
        return BackPlan::SendBack;
    }
    match foreground_win(snap) {
        Some(wid) => BackPlan::FocusThenBack(wid),
        None => BackPlan::Desktop,
    }
}

/// 主页键销窗批目标（契约 S2：主页键 = 关全部应用）：可见 ∧ 应用窗（已隐藏的应用窗不在批内——不可见即不在前台；桌面壳窗与状态栏窗带桌面旗标永不在批内）。快照表序出批。
pub fn home_destroy_ids<'a>(snap: &'a gp::WmSnapshot) -> impl Iterator<Item = u16> + 'a {
    snap.entries
        .iter()
        .take(snap.count)
        .filter(|e| is_app_win(e) && e.flags & gp::WM_WIN_F_VISIBLE != 0)
        .map(|e| e.id)
}

/// 带内改文记账（纯函数）：同节点去重，帽满丢弃后到者；返回是否新记入。
pub fn band_add<T: PartialEq + Copy>(dirty: &mut [Option<T>; BAND_DIRTY_MAX], node: T) -> bool {
    if dirty.iter().any(|s| *s == Some(node)) {
        return false;
    }
    if let Some(s) = dirty.iter_mut().find(|s| s.is_none()) {
        *s = Some(node);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: u8 = gp::WM_WIN_F_VISIBLE;
    const F: u8 = gp::WM_WIN_F_FOCUSED;
    const D: u8 = gp::WM_WIN_F_DESKTOP;

    /// 夹具：桌面壳窗 id 故意不取 1/2——判别不许靠记住窗号。BAR = 状态栏（SYSTEM 层带桌面旗标），DESK = 桌面（APP 层带桌面旗标），二者皆 wmd 按挂接角色打旗。
    fn snap_of(entries: &[(u16, u8, u8)]) -> gp::WmSnapshot {
        let mut e = [gp::WmEntry {
            id: 0,
            parent: 0,
            group: 0,
            x: 0,
            y: 0,
            w: 10,
            h: 10,
            layer: gp::WM_LAYER_APP,
            z: 0,
            flags: 0,
        }; gp::WM_WINDOWS_MAX];
        for (i, &(id, layer, flags)) in entries.iter().enumerate() {
            e[i] = gp::WmEntry { id, layer, flags, ..e[i] };
        }
        gp::WmSnapshot {
            layout: gp::WmLayout::Fullscreen,
            version: 7,
            disp_w: 800,
            disp_h: 600,
            entries: e,
            count: entries.len(),
        }
    }

    const BAR: (u16, u8, u8) = (40, gp::WM_LAYER_SYSTEM, V | D);
    const DESK: (u16, u8, u8) = (41, gp::WM_LAYER_APP, V | D);
    const APP: (u16, u8, u8) = (42, gp::WM_LAYER_APP, V | F);

    /// 前台真值判别真值表：只有桌面壳窗 = 假；可见应用窗 = 真（在焦或不在焦皆真）；隐藏的应用窗 = 假；带桌面旗标的 APP 层窗即使持焦也不算前台（判别看旗标不看层）；非桌面的 SYSTEM 层窗 = 假；空表 = 假；count 截断外的可见应用窗不读。
    #[test]
    fn foreground_truth_table() {
        assert!(!foreground(&snap_of(&[BAR, DESK])));
        assert!(foreground(&snap_of(&[BAR, DESK, APP])));
        assert!(foreground(&snap_of(&[DESK, (42, gp::WM_LAYER_APP, V)])));
        assert!(!foreground(&snap_of(&[DESK, (42, gp::WM_LAYER_APP, 0)])));
        assert!(!foreground(&snap_of(&[(42, gp::WM_LAYER_APP, V | F | D)])));
        assert!(!foreground(&snap_of(&[DESK, (42, gp::WM_LAYER_SYSTEM, V)])));
        assert!(!foreground(&snap_of(&[])));
        let mut s = snap_of(&[DESK]);
        s.entries[1] = gp::WmEntry { id: 42, flags: V, ..s.entries[1] };
        assert!(!foreground(&s));
    }

    /// 前台应用窗选窗：持焦者优先、无焦点回退表序首窗；与协议单源函数逐值相同。
    #[test]
    fn foreground_win_is_protocol_single_source() {
        let s = snap_of(&[DESK, (4, gp::WM_LAYER_APP, V), (3, gp::WM_LAYER_APP, V | F)]);
        assert_eq!(foreground_win(&s), Some(3));
        assert_eq!(foreground_win(&s), gp::wm_foreground_app(&s.entries[..s.count]));
        let s = snap_of(&[DESK, (4, gp::WM_LAYER_APP, V), (3, gp::WM_LAYER_APP, V)]);
        assert_eq!(foreground_win(&s), Some(4));
        assert_eq!(foreground_win(&snap_of(&[DESK, (4, gp::WM_LAYER_APP, 0)])), None);
        assert_eq!(foreground_win(&snap_of(&[BAR, DESK])), None);
    }

    /// 前台应用窗的表项：选窗与 [`foreground_win`] 同一枚，几何随表项带回（竖屏形 `0,117+1088x1668`）；桌面态 None。
    #[test]
    fn foreground_entry_carries_geometry() {
        let mut s = snap_of(&[BAR, DESK, (42, gp::WM_LAYER_APP, V | F)]);
        s.entries[2] = gp::WmEntry { id: 42, layer: gp::WM_LAYER_APP, flags: V | F, x: 0, y: 117, w: 1088, h: 1668, ..s.entries[2] };
        let e = foreground_entry(&s).unwrap();
        assert_eq!((e.id, e.x, e.y, e.w, e.h), (42, 0, 117, 1088, 1668));
        assert_eq!(Some(e.id), foreground_win(&s));
        assert!(foreground_entry(&snap_of(&[BAR, DESK])).is_none());
        assert!(foreground_entry(&snap_of(&[])).is_none());
    }

    /// 在焦应用窗判据：FOCUSED ∧ APP ∧ 不带桌面旗标三条件缺一不可；count 截断外不读。
    #[test]
    fn focused_app_win_excludes_desktop_flagged() {
        assert_eq!(focused_app_win(&snap_of(&[DESK, (3, gp::WM_LAYER_APP, V | F)])), Some(3));
        assert_eq!(focused_app_win(&snap_of(&[DESK, (3, gp::WM_LAYER_APP, V)])), None);
        assert_eq!(focused_app_win(&snap_of(&[(41, gp::WM_LAYER_APP, V | F | D), (3, gp::WM_LAYER_APP, V)])), None);
        assert_eq!(focused_app_win(&snap_of(&[DESK])), None);
        let mut s = snap_of(&[DESK]);
        s.entries[1] = gp::WmEntry { id: 3, flags: V | F, ..s.entries[1] };
        assert_eq!(focused_app_win(&s), None);
    }

    /// 表查结局三态：有前台应用窗 = Fg；查成无窗 = Desk；查败 = Bad(st)——桌面态与查败是两个结局。
    #[test]
    fn look_separates_desktop_from_failure() {
        assert_eq!(look(Ok(&snap_of(&[BAR, DESK, APP]))), Look::Fg);
        assert_eq!(look(Ok(&snap_of(&[BAR, DESK]))), Look::Desk);
        assert_eq!(look(Err(3)), Look::Bad(3));
        assert_eq!(look(Err(0)), Look::Bad(0));
    }

    /// 前台真值迁移：假→真 Enter、真→假 Leave、不变 None。
    #[test]
    fn fg_change_truth_table() {
        assert_eq!(fg_change(false, true), Some(FgChange::Enter));
        assert_eq!(fg_change(true, false), Some(FgChange::Leave));
        assert_eq!(fg_change(false, false), None);
        assert_eq!(fg_change(true, true), None);
    }

    /// 状态机：桌面稳态（三窗皆闭）不在册、等待帽 None（零 RPC 零额外醒）；进前台后拍点 = 进入时刻（下一拍即查）且等待帽非零——首次激活不论经哪条路进来都不会把 deadline 0 交给内核；观察窗/快查窗任一在册即查；拍距快查窗内 100ms、窗外 500ms。
    #[test]
    fn fg_state_poll_and_deadline_truth_table() {
        const T: u64 = 10_000_000_000;
        let mut s = FgState::new();
        assert!(!s.active(T));
        assert!(!s.due(T + 9_000_000_000));
        assert_eq!(s.deadline(T), None);
        // 经点击门首次激活：拍点非零、等待帽非零、下一拍即查；观察窗同时打开（拉起慢的应用建窗前真值
        // 若先翻假，观察窗仍接着查）。
        s.enter(T);
        assert_eq!(s.watch_until, T + FG_WATCH_NS);
        assert!(s.active(T));
        assert!(s.due(T));
        assert_eq!(s.poll_next_ns, T);
        assert_ne!(s.deadline(T), Some(0));
        assert_eq!(s.deadline(T), Some(T));
        s.step(T);
        assert!(!s.due(T));
        assert!(s.due(T + FG_POLL_NS));
        assert_eq!(s.deadline(T), Some(T + FG_POLL_NS));
        // 拍点未定（0）而仍在册：等待帽兜成「现在」，仍是零以外的值。
        let mut raw = FgState { fg: true, poll_next_ns: 0, fast_until: 0, watch_until: 0 };
        assert_eq!(raw.deadline(T), Some(T));
        // 拍点已过：等待帽不早于现在（立即 TIMEDOUT 醒，不是 poll 语义的 0）。
        raw.poll_next_ns = T - 1;
        assert_eq!(raw.deadline(T), Some(T));
        // 离前台：三窗皆闭——快查窗开着时离前台也一并关（不留 100ms 快查拍在桌面稳态空转）。
        s.arm_fast(T);
        assert!(s.active(T));
        s.leave();
        assert!(!s.active(T));
        assert_eq!(s.fast_until, 0);
        assert_eq!(s.watch_until, 0);
        assert_eq!(s.deadline(T), None);
        // 观察窗：窗内查、窗外不查；武装即到期（拍点 = 武装时刻，不沿用之前的拍点）。
        let tw = T + FG_POLL_FAST_NS;
        s.arm_watch(tw);
        assert_eq!(s.poll_next_ns, tw);
        assert!(!s.due(tw - 1));
        assert!(s.due(tw));
        assert!(s.active(tw + FG_WATCH_NS - 1));
        assert!(!s.active(tw + FG_WATCH_NS));
        // 快查窗：窗内拍距 100ms、窗外 500ms。
        s = FgState::new();
        s.arm_fast(T);
        // 武装即到期（导航键后下一拍就查，不等一个拍距），拍点 = 现在。
        assert_eq!(s.poll_next_ns, T);
        assert!(s.due(T));
        assert_eq!(s.deadline(T), Some(T));
        // 快查窗内 step 推进一个快查拍距（100ms），不是 500ms。
        s.step(T);
        assert_eq!(s.poll_next_ns, T + FG_POLL_FAST_NS);
        assert!(!s.due(T + FG_POLL_FAST_NS - 1));
        assert!(s.due(T + FG_POLL_FAST_NS));
        assert!(s.active(T + FG_FAST_WAIT_NS - 1));
        assert!(!s.active(T + FG_FAST_WAIT_NS));
        assert_eq!(fg_poll_step_ns(T, T + FG_FAST_WAIT_NS), FG_POLL_FAST_NS);
        assert_eq!(fg_poll_step_ns(T + FG_FAST_WAIT_NS, T + FG_FAST_WAIT_NS), FG_POLL_NS);
        assert_eq!(FG_POLL_FAST_NS, 100 * 1_000_000);
        assert_eq!(FG_POLL_NS, 500 * 1_000_000);
        // 时延上界契约：前台态拍距 + wmd 返回兜底窗 500ms 仍远在 1s 内。
        assert!(FG_POLL_NS + 500_000_000 <= 1_000_000_000);
    }

    /// 查败重查：真值不变（在前台仍在前台）、不开离前台的整帧、100ms 后再查且桌面稳态也会为这一拍醒来（快查窗被打开）。
    #[test]
    fn retry_fast_keeps_state_and_wakes_soon() {
        const T: u64 = 10_000_000_000;
        let mut s = FgState::new();
        s.retry_fast(T);
        assert!(!s.fg);
        assert!(s.active(T));
        assert!(!s.due(T));
        assert!(s.due(T + FG_POLL_FAST_NS));
        assert_eq!(s.deadline(T), Some(T + FG_POLL_FAST_NS));
        s.enter(T);
        s.retry_fast(T);
        assert!(s.fg);
        assert_eq!(s.deadline(T), Some(T + FG_POLL_FAST_NS));
    }

    /// 返回键计划真值表（契约 C5）：无应用窗 = 桌面语义不发 BACK；焦点在应用窗 = 直接发；应用窗可见但焦点在桌面壳窗 = 先聚焦再发；只有隐藏应用窗 = 桌面语义。
    #[test]
    fn back_plan_truth_table() {
        assert_eq!(back_plan(&snap_of(&[BAR, DESK])), BackPlan::Desktop);
        assert_eq!(back_plan(&snap_of(&[DESK, APP])), BackPlan::SendBack);
        assert_eq!(back_plan(&snap_of(&[(41, gp::WM_LAYER_APP, V | F | D), (3, gp::WM_LAYER_APP, V)])), BackPlan::FocusThenBack(3));
        assert_eq!(back_plan(&snap_of(&[DESK, (3, gp::WM_LAYER_APP, 0)])), BackPlan::Desktop);
        assert_eq!(back_plan(&snap_of(&[])), BackPlan::Desktop);
    }

    /// 主页销窗批目标筛真值表：只收可见 ∧ 应用窗——桌面/状态栏（带桌面旗标）、隐藏应用窗、非桌面的 SYSTEM 层窗皆不在批内；快照表序保序出批；空表批空。
    #[test]
    fn home_destroy_batch_targets_visible_apps_only() {
        let s = snap_of(&[
            DESK,                                // 桌面壳窗——排除
            (3, gp::WM_LAYER_APP, V),            // 可见应用窗——收
            (4, gp::WM_LAYER_APP, 0),            // 隐藏应用窗——不收
            BAR,                                 // 状态栏窗——排除
            (5, gp::WM_LAYER_APP, V | F),        // 焦点应用窗——收
            (6, gp::WM_LAYER_SYSTEM, V),         // 别的 SYSTEM 层窗——排除
        ]);
        assert_eq!(home_destroy_ids(&s).collect::<Vec<u16>>(), vec![3, 5]);
        assert_eq!(home_destroy_ids(&snap_of(&[])).count(), 0);
    }

    /// 带内记账真值表：同节点去重、帽满丢弃后到者。
    #[test]
    fn band_add_truth_table() {
        let mut d: [Option<u32>; BAND_DIRTY_MAX] = [None; BAND_DIRTY_MAX];
        assert!(band_add(&mut d, 11));
        assert!(!band_add(&mut d, 11));
        assert!(band_add(&mut d, 12));
        assert!(band_add(&mut d, 13));
        assert!(band_add(&mut d, 14));
        assert!(!band_add(&mut d, 15)); // 帽满
        assert_eq!(d, [Some(11), Some(12), Some(13), Some(14)]);
    }
}
