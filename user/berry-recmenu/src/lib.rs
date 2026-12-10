//! berry-recmenu —— 多语言图形救援菜单的纯函数导航核（recovery 总体设计 §一
//! 条款 1 首刀；`.agents/plans/recovery/design.md` 建造清单第 1 条）。
//!
//! 救援微系统 `BerryRecovery` 的菜单面只裁「选哪一项、何时成立」，不出图、不碰
//! GUI 视觉面、不读钟：按键事件与时序参数全由调用方给，库是零依赖、零分配、
//! 零 unsafe 的 `no_std` 状态机；图形侧拿 [`Menu::view`] 与 [`text`] 去画。
//!
//! 律：
//! - **三项**照 recovery §一 流程图排序（[`Item`]）：签名重刷系统槽（保留用户
//!   数据）、销毁 FBE 主密钥恢复出厂、导出 cbox 诊断包 / 工厂 CIT 自检。
//! - **上下移动**：音量键上下移一格，两端回卷（三项循环——坏不了也卡不住）。
//! - **确认直达**：电源键在「重刷」与「导出」上立即交出 [`Action`]。
//! - **恢复出厂须独立确认**：电源键在「恢复出厂」上只进确认页，光标落在
//!   「取消」的安全缺省位；须把光标移到「确认抹掉所有内容」再按电源键才成立
//!   （契约「用户确认抹掉所有内容时」）。确认页两档不回卷。成立一次后上闩：
//!   再按不重复触发，直到调用方 [`Menu::reset`] 重新上膛。确认页在
//!   [`Timing::confirm_timeout_ms`] 内无按键自动退回菜单（安全侧）。
//! - **不读钟**：时间只经 [`Event::TickMs`] 前进。长按音量键的连发节奏
//!   （[`Timing::repeat_delay_ms`] 后首次、每 [`Timing::repeat_rate_ms`] 一次）
//!   由调用方给；进确认页与按电源键都会掐断在按的连发（确认页里的移动须重新
//!   按键）。
//! - **文案表**：[`text`] 按语言键取串（[`Lang`] × [`Text`] 全表非空）。

#![cfg_attr(not(test), no_std)]

/// 菜单项——顺序照 recovery §一 流程图 1 / 2 / 3。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// 签名重刷系统槽（保留 /data 用户数据）。
    Reflash,
    /// 销毁 FBE 主密钥恢复出厂设置（Crypto-Erase）。
    FactoryReset,
    /// 导出 cbox 崩溃黑匣子诊断包 / 工厂 CIT 自检。
    Export,
}

/// 菜单项数。
pub const ITEM_COUNT: usize = 3;
/// 菜单项全表（下标即序）。
pub const ITEMS: [Item; ITEM_COUNT] = [Item::Reflash, Item::FactoryReset, Item::Export];

impl Item {
    /// 菜单序（0..`ITEM_COUNT`）。
    pub const fn index(self) -> usize {
        self as usize
    }

    /// 菜单序取项；越界下标按 `ITEM_COUNT` 取模回卷。
    pub const fn at(index: usize) -> Self {
        match index % ITEM_COUNT {
            0 => Item::Reflash,
            1 => Item::FactoryReset,
            _ => Item::Export,
        }
    }
}

/// 物理按键（触控屏摔坏场景下的纯按键导航）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// 音量上：上移一格。
    VolUp,
    /// 音量下：下移一格。
    VolDown,
    /// 电源：确认。
    Power,
}

/// 确认成立后交调用方执行的动作（图形、擦除、导出都不在本库）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// 签名重刷系统槽。
    Reflash,
    /// 抹掉所有内容（已过独立确认）。
    FactoryReset,
    /// 导出诊断包 / 工厂自检。
    Export,
}

/// 确认页的两档：取消在上、确认抹掉在下。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// 取消（安全缺省位）。
    Cancel,
    /// 确认抹掉所有内容。
    Erase,
}

/// 画面读面（图形侧据此出图；本库不出图）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    /// 主菜单，光标在 `cursor`。
    Menu { cursor: Item },
    /// 恢复出厂的确认页，光标在 `cursor`。
    ConfirmReset { cursor: Choice },
    /// 已成立、上闩中（调用方 [`Menu::reset`] 前不再响应）。
    Erasing,
}

/// 时序参数——由调用方给，库不读钟。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timing {
    /// 长按音量键多久后首次连发（ms）。
    pub repeat_delay_ms: u32,
    /// 连发间隔（ms）；0 按 1 计。
    pub repeat_rate_ms: u32,
    /// 确认页多久无按键自动退回菜单（ms）；0 = 时间一前进即退回。
    pub confirm_timeout_ms: u32,
}

impl Timing {
    /// 工程默认【推断标注】：连发 400ms 后起、每 120ms 一步；确认页 10 秒无操作退回。
    pub const DEFAULT: Timing = Timing {
        repeat_delay_ms: 400,
        repeat_rate_ms: 120,
        confirm_timeout_ms: 10_000,
    };
}

/// 输入事件——全部由调用方给。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// 按下（调用方已消抖）。
    Press(Key),
    /// 松开。
    Release(Key),
    /// 时间过去了多少毫秒（0 = 不动任何计时）。
    TickMs(u32),
}

/// 一拍里最多补发的连发步数（很长的一拍不把积压全吐出来）。
const MAX_CATCHUP: u32 = 8;

/// 在按的音量键（连发计时）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Held {
    key: Key,
    since_step_ms: u32,
    repeating: bool,
}

/// 内部页态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Screen {
    Main { cursor: u8 },
    Confirm { cursor: Choice, fired: bool },
}

/// 救援菜单导航核（定容、零分配）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Menu {
    timing: Timing,
    screen: Screen,
    held: Option<Held>,
    confirm_idle_ms: u32,
}

impl Menu {
    /// 新建（主菜单、光标在首项）。
    pub const fn new(timing: Timing) -> Self {
        Menu {
            timing,
            screen: Screen::Main { cursor: 0 },
            held: None,
            confirm_idle_ms: 0,
        }
    }

    /// 调用方重新上膛：回主菜单首项、解除「已成立」的闩。
    pub fn reset(&mut self) {
        self.screen = Screen::Main { cursor: 0 };
        self.held = None;
        self.confirm_idle_ms = 0;
    }

    /// 当时的时序参数。
    pub const fn timing(&self) -> Timing {
        self.timing
    }

    /// 画面读面。
    pub fn view(&self) -> View {
        match self.screen {
            Screen::Main { cursor } => View::Menu { cursor: Item::at(cursor as usize) },
            Screen::Confirm { cursor, fired: false } => View::ConfirmReset { cursor },
            Screen::Confirm { fired: true, .. } => View::Erasing,
        }
    }

    /// 主菜单光标（在确认页与上闩中仍是进页前的那一项——「恢复出厂」）。
    pub fn cursor(&self) -> Item {
        match self.screen {
            Screen::Main { cursor } => Item::at(cursor as usize),
            Screen::Confirm { .. } => Item::FactoryReset,
        }
    }

    /// 喂一个事件，返回本次成立的动作（多数事件不成立动作）。
    pub fn step(&mut self, ev: Event) -> Option<Action> {
        match ev {
            Event::Press(key) => self.press(key),
            Event::Release(key) => {
                self.release(key);
                None
            }
            Event::TickMs(delta_ms) => {
                self.tick(delta_ms);
                None
            }
        }
    }

    /// 按下一键：音量键移一格并起连发计时；电源键确认。上闩中音量键仍会动
    /// 确认页的光标，但画面与裁决都不看它（上闩只认 [`Menu::reset`]）。
    pub fn press(&mut self, key: Key) -> Option<Action> {
        // 任何按键都让确认页的超时重新计时。
        self.confirm_idle_ms = 0;
        match key {
            Key::VolUp | Key::VolDown => {
                self.step_cursor(dir_of(key));
                self.held = Some(Held { key, since_step_ms: 0, repeating: false });
                None
            }
            Key::Power => {
                // 按电源键掐断在按的连发：确认页里的移动须重新按键。
                self.held = None;
                self.confirm()
            }
        }
    }

    /// 松开一键：是正在连发的那根就停。
    pub fn release(&mut self, key: Key) {
        if self.held.map_or(false, |h| h.key == key) {
            self.held = None;
        }
    }

    /// 时间前进 `delta_ms`：驱动长按连发与确认页超时。0 不动任何计时。
    pub fn tick(&mut self, delta_ms: u32) {
        if delta_ms == 0 {
            return;
        }
        let mut steps = 0u32;
        let mut dir = 0;
        if let Some(h) = self.held.as_mut() {
            h.since_step_ms = h.since_step_ms.saturating_add(delta_ms);
            let rate = self.timing.repeat_rate_ms.max(1);
            if !h.repeating && h.since_step_ms >= self.timing.repeat_delay_ms {
                h.since_step_ms -= self.timing.repeat_delay_ms;
                h.repeating = true;
                steps = 1;
            }
            while h.repeating && steps < MAX_CATCHUP && h.since_step_ms >= rate {
                h.since_step_ms -= rate;
                steps += 1;
            }
            if steps == MAX_CATCHUP {
                h.since_step_ms = 0; // 积压丢弃
            }
            dir = dir_of(h.key);
        }
        for _ in 0..steps {
            self.step_cursor(dir);
        }
        if matches!(self.screen, Screen::Confirm { fired: false, .. }) {
            self.confirm_idle_ms = self.confirm_idle_ms.saturating_add(delta_ms);
            if self.confirm_idle_ms >= self.timing.confirm_timeout_ms {
                // 确认页超时：安全侧退回菜单，光标仍停在「恢复出厂」。
                self.screen = Screen::Main { cursor: Item::FactoryReset.index() as u8 };
                self.held = None;
            }
        }
    }

    /// 光标走一格：主菜单两端回卷，确认页两档夹住不回卷。
    fn step_cursor(&mut self, dir: i32) {
        match &mut self.screen {
            Screen::Main { cursor } => {
                *cursor = (*cursor as i32 + dir).rem_euclid(ITEM_COUNT as i32) as u8;
            }
            Screen::Confirm { cursor, .. } => {
                let c = (*cursor as i32 + dir).clamp(0, 1) as u8;
                *cursor = if c == 0 { Choice::Cancel } else { Choice::Erase };
            }
        }
    }

    /// 电源键的裁决。
    fn confirm(&mut self) -> Option<Action> {
        enum Dec {
            Nothing,
            EnterConfirm,
            BackToMenu,
            Fire,
        }
        let dec = match self.screen {
            Screen::Main { cursor } => match Item::at(cursor as usize) {
                Item::Reflash => return Some(Action::Reflash),
                Item::Export => return Some(Action::Export),
                Item::FactoryReset => Dec::EnterConfirm,
            },
            Screen::Confirm { cursor: Choice::Cancel, fired: false } => Dec::BackToMenu,
            Screen::Confirm { cursor: Choice::Erase, fired: false } => Dec::Fire,
            Screen::Confirm { fired: true, .. } => Dec::Nothing,
        };
        match dec {
            Dec::Nothing => None,
            Dec::EnterConfirm => {
                self.screen = Screen::Confirm { cursor: Choice::Cancel, fired: false };
                None
            }
            Dec::BackToMenu => {
                self.screen = Screen::Main { cursor: Item::FactoryReset.index() as u8 };
                None
            }
            Dec::Fire => {
                self.screen = Screen::Confirm { cursor: Choice::Erase, fired: true };
                Some(Action::FactoryReset)
            }
        }
    }
}

const fn dir_of(key: Key) -> i32 {
    match key {
        Key::VolUp => -1,
        Key::VolDown => 1,
        Key::Power => 0,
    }
}

// ---- 文案表（按语言键取串）----

/// 语言键（add-only；表里每种语言须覆盖全部文案键）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    /// 简体中文。
    ZhHans,
    /// English。
    En,
}

/// 文案键（add-only）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    /// 菜单标题。
    Title,
    /// 菜单项：签名重刷系统槽。
    ItemReflash,
    /// 菜单项：恢复出厂设置。
    ItemFactoryReset,
    /// 菜单项：导出诊断包 / 工厂自检。
    ItemExport,
    /// 操作提示：音量键选择。
    HintNavigate,
    /// 操作提示：电源键确认。
    HintConfirm,
    /// 确认页标题。
    ConfirmTitle,
    /// 确认页：取消。
    ConfirmCancel,
    /// 确认页：确认抹掉。
    ConfirmErase,
    /// 确认页：不可撤销警示。
    ConfirmWarning,
    /// 上闩中：正在抹除。
    Erasing,
}

/// 语言全表。
pub const LANGS: [Lang; 2] = [Lang::ZhHans, Lang::En];
/// 文案键全表。
pub const TEXTS: [Text; 11] = [
    Text::Title,
    Text::ItemReflash,
    Text::ItemFactoryReset,
    Text::ItemExport,
    Text::HintNavigate,
    Text::HintConfirm,
    Text::ConfirmTitle,
    Text::ConfirmCancel,
    Text::ConfirmErase,
    Text::ConfirmWarning,
    Text::Erasing,
];

/// 文案表：`[语言][文案键]`。
const TABLE: [[&str; 11]; 2] = [
    [
        "救援菜单",
        "签名重刷系统槽（保留用户数据）",
        "恢复出厂设置（抹掉所有内容）",
        "导出诊断包 / 工厂自检",
        "音量键：选择",
        "电源键：确认",
        "抹掉所有内容？",
        "取消",
        "确认抹掉所有内容",
        "此操作不可撤销",
        "正在抹掉所有内容…",
    ],
    [
        "Recovery",
        "Reflash signed system image (keep user data)",
        "Factory reset (erase everything)",
        "Export diagnostics / factory self-test",
        "Volume keys: navigate",
        "Power key: confirm",
        "Erase everything?",
        "Cancel",
        "Confirm erase",
        "This cannot be undone",
        "Erasing everything…",
    ],
];

/// 按语言键取串（静态串，零分配）。
pub const fn text(lang: Lang, key: Text) -> &'static str {
    TABLE[lang as usize][key as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 轻点：按下即松开（真实按键的常见形；长按连发另测）。
    fn tap(m: &mut Menu, key: Key) -> Option<Action> {
        let a = m.press(key);
        m.release(key);
        a
    }

    fn move_to(m: &mut Menu, item: Item) {
        while m.cursor() != item {
            tap(m, Key::VolDown);
        }
    }

    /// 初态：主菜单首项、三项与菜单序互为逆映射；文案表每种语言覆盖全部键且非空。
    #[test]
    fn default_state_and_text_table_complete() {
        let mut m = Menu::new(Timing::DEFAULT);
        assert_eq!(m.view(), View::Menu { cursor: Item::Reflash });
        assert_eq!(m.cursor(), Item::Reflash);
        assert_eq!(m.timing(), Timing::DEFAULT);
        for (i, item) in ITEMS.iter().enumerate() {
            assert_eq!(item.index(), i);
            assert_eq!(Item::at(i), *item);
        }
        assert_eq!(Item::at(3), Item::Reflash, "越界下标回卷");
        assert_eq!((Item::Reflash, Item::FactoryReset, Item::Export), (Item::at(0), Item::at(1), Item::at(2)));
        for lang in LANGS {
            for key in TEXTS {
                assert!(!text(lang, key).is_empty(), "{lang:?} {key:?}");
            }
        }
        assert_eq!(text(Lang::ZhHans, Text::Title), "救援菜单");
        assert_eq!(text(Lang::En, Text::ConfirmErase), "Confirm erase");
        assert_ne!(text(Lang::ZhHans, Text::Title), text(Lang::En, Text::Title));
        m.reset();
        assert_eq!(m.view(), View::Menu { cursor: Item::Reflash });
    }

    /// 上下移动与两端边界：音量下到底回卷到首项，音量上到顶回卷到末项；移动不成立动作。
    #[test]
    fn volume_keys_move_and_wrap_at_both_ends() {
        let mut m = Menu::new(Timing::DEFAULT);
        assert_eq!(tap(&mut m, Key::VolUp), None);
        assert_eq!(m.cursor(), Item::Export, "顶上再往上：回卷到末项");
        assert_eq!(tap(&mut m, Key::VolUp), None);
        assert_eq!(m.cursor(), Item::FactoryReset);
        assert_eq!(tap(&mut m, Key::VolDown), None);
        assert_eq!(m.cursor(), Item::Export);
        assert_eq!(tap(&mut m, Key::VolDown), None);
        assert_eq!(m.cursor(), Item::Reflash, "底下再往下：回卷到首项");
        assert_eq!(tap(&mut m, Key::VolDown), None);
        assert_eq!(m.cursor(), Item::FactoryReset);
        assert_eq!(m.view(), View::Menu { cursor: Item::FactoryReset });
    }

    /// 确认直达两项无破坏动作：重刷与导出在电源键下立即成立；每按一次成立一次。
    #[test]
    fn power_confirms_the_two_safe_items_directly() {
        let mut m = Menu::new(Timing::DEFAULT);
        assert_eq!(tap(&mut m, Key::Power), Some(Action::Reflash));
        assert_eq!(tap(&mut m, Key::Power), Some(Action::Reflash));
        assert_eq!(m.view(), View::Menu { cursor: Item::Reflash });
        move_to(&mut m, Item::Export);
        assert_eq!(tap(&mut m, Key::Power), Some(Action::Export));
        assert_eq!(m.view(), View::Menu { cursor: Item::Export }, "直达动作不换页");
        // 移动本身从不成立动作（三项各走到一次）。
        for _ in 0..6 {
            assert_eq!(tap(&mut m, Key::VolDown), None);
            assert_eq!(tap(&mut m, Key::VolUp), None);
        }
    }

    /// 恢复出厂须独立确认：电源键只进确认页（光标在取消）；取消位再按不成立；确认页
    /// 两档不回卷；移到「确认抹掉」再按才成立；成立后上闩不重复触发，直到 reset。
    #[test]
    fn factory_reset_needs_independent_confirmation_and_fires_once() {
        let mut m = Menu::new(Timing::DEFAULT);
        move_to(&mut m, Item::FactoryReset);
        assert_eq!(tap(&mut m, Key::Power), None, "第一次电源键只进确认页");
        assert_eq!(m.view(), View::ConfirmReset { cursor: Choice::Cancel });
        assert_eq!(tap(&mut m, Key::Power), None, "取消位上按电源键：退回菜单，不成立");
        assert_eq!(m.view(), View::Menu { cursor: Item::FactoryReset });

        assert_eq!(tap(&mut m, Key::Power), None);
        assert_eq!(tap(&mut m, Key::VolUp), None);
        assert_eq!(m.view(), View::ConfirmReset { cursor: Choice::Cancel }, "确认页不往上回卷");
        assert_eq!(tap(&mut m, Key::Power), None);
        assert_eq!(m.view(), View::Menu { cursor: Item::FactoryReset }, "仍不成立");

        assert_eq!(tap(&mut m, Key::Power), None);
        assert_eq!(tap(&mut m, Key::VolDown), None);
        assert_eq!(m.view(), View::ConfirmReset { cursor: Choice::Erase });
        assert_eq!(tap(&mut m, Key::VolDown), None);
        assert_eq!(m.view(), View::ConfirmReset { cursor: Choice::Erase }, "确认页不往下回卷");
        assert_eq!(tap(&mut m, Key::Power), Some(Action::FactoryReset), "移到确认抹掉再按：成立");
        assert_eq!(m.view(), View::Erasing);

        assert_eq!(tap(&mut m, Key::Power), None, "上闩：再按不重复触发");
        assert_eq!(tap(&mut m, Key::VolUp), None);
        assert_eq!(tap(&mut m, Key::VolDown), None);
        assert_eq!(tap(&mut m, Key::Power), None);
        m.tick(100_000);
        assert_eq!(m.view(), View::Erasing, "上闩中不因超时换页");

        m.reset();
        assert_eq!(m.view(), View::Menu { cursor: Item::Reflash }, "重新上膛回首项");
    }

    /// 确认页超时：无按键满 confirm_timeout_ms 退回菜单（差 1ms 不退、恰到即退）；任一
    /// 按键重新计时；超时 0 = 时间一前进即退；零时长的一拍不动。
    #[test]
    fn confirm_screen_times_out_without_input() {
        let t = Timing { confirm_timeout_ms: 1000, ..Timing::DEFAULT };
        let mut m = Menu::new(t);
        move_to(&mut m, Item::FactoryReset);
        tap(&mut m, Key::Power);
        m.tick(999);
        assert_eq!(m.view(), View::ConfirmReset { cursor: Choice::Cancel });
        m.tick(1);
        assert_eq!(m.view(), View::Menu { cursor: Item::FactoryReset }, "1000ms 恰到即退");

        tap(&mut m, Key::Power);
        m.tick(900);
        tap(&mut m, Key::VolDown);
        m.tick(999);
        assert_eq!(
            m.view(),
            View::ConfirmReset { cursor: Choice::Erase },
            "按过键重新计时：900 + 999 仍未超时"
        );
        m.tick(1);
        assert_eq!(m.view(), View::Menu { cursor: Item::FactoryReset });

        let mut z = Menu::new(Timing { confirm_timeout_ms: 0, ..Timing::DEFAULT });
        move_to(&mut z, Item::FactoryReset);
        tap(&mut z, Key::Power);
        z.tick(0);
        assert_eq!(z.view(), View::ConfirmReset { cursor: Choice::Cancel }, "零时长的一拍不动");
        z.tick(1);
        assert_eq!(z.view(), View::Menu { cursor: Item::FactoryReset }, "超时 0：一拍即退");

        // 很长的一拍：饱和加不回绕，照常超时。
        let mut h = Menu::new(t);
        move_to(&mut h, Item::FactoryReset);
        tap(&mut h, Key::Power);
        h.tick(u32::MAX);
        assert_eq!(h.view(), View::Menu { cursor: Item::FactoryReset });
    }

    /// 长按连发按调用方给的节奏：400ms 后首步、每 120ms 一步；松开即停；一拍里最多
    /// 补 8 步（积压丢弃）。
    #[test]
    fn hold_repeat_follows_caller_timing() {
        let mut m = Menu::new(Timing::DEFAULT);
        assert_eq!(m.press(Key::VolDown), None);
        assert_eq!(m.cursor(), Item::FactoryReset, "按下即移一格");
        m.tick(399);
        assert_eq!(m.cursor(), Item::FactoryReset, "差 1ms 不连发");
        m.tick(1);
        assert_eq!(m.cursor(), Item::Export, "400ms：首次连发");
        m.tick(119);
        assert_eq!(m.cursor(), Item::Export);
        m.tick(1);
        assert_eq!(m.cursor(), Item::Reflash, "520ms：第二次连发（回卷）");
        m.tick(240);
        assert_eq!(m.cursor(), Item::Export, "760ms：一拍两步（0 → 1 → 2）");
        m.release(Key::VolDown);
        m.tick(10_000);
        assert_eq!(m.cursor(), Item::Export, "松开后不再连发");

        assert_eq!(m.press(Key::VolUp), None);
        assert_eq!(m.cursor(), Item::FactoryReset);
        m.tick(u32::MAX);
        assert_eq!(m.cursor(), Item::Export, "长拍补 8 步：(1 − 8) mod 3 = 2");
        m.tick(u32::MAX);
        assert_eq!(m.cursor(), Item::Reflash, "再补 8 步：(2 − 8) mod 3 = 0");
    }

    /// 退化时序与零时长拍：连发延时 0、间隔 0（按 1 计）；松开别的键不停连发；
    /// 按电源键掐断在按的连发（进确认页后不自动移到「确认抹掉」）。
    #[test]
    fn degenerate_timing_and_power_cuts_the_hold() {
        let t = Timing { repeat_delay_ms: 0, repeat_rate_ms: 0, confirm_timeout_ms: 10_000 };
        let mut m = Menu::new(t);
        m.tick(0);
        m.tick(1);
        assert_eq!(m.cursor(), Item::Reflash, "没按键时时间前进不动光标");
        assert_eq!(m.press(Key::VolDown), None);
        assert_eq!(m.cursor(), Item::FactoryReset);
        m.tick(0);
        assert_eq!(m.cursor(), Item::FactoryReset, "零时长的一拍不连发");
        m.tick(1);
        assert_eq!(m.cursor(), Item::Reflash, "延时 0：这一拍先补首步、再按间隔（0 按 1 计）走一步");
        m.tick(1);
        assert_eq!(m.cursor(), Item::FactoryReset, "此后每拍一步");
        m.release(Key::VolUp);
        m.tick(1);
        assert_eq!(m.cursor(), Item::Export, "松开的不是在按的那根：连发继续");
        m.release(Key::VolDown);
        m.tick(1);
        assert_eq!(m.cursor(), Item::Export, "松开在按的那根：停");

        // 按住音量下停在「恢复出厂」上按电源键：长按不把确认页的光标带到「确认抹掉」。
        let mut k = Menu::new(Timing::DEFAULT);
        assert_eq!(k.press(Key::VolDown), None,);
        assert_eq!(k.cursor(), Item::FactoryReset);
        assert_eq!(k.press(Key::Power), None);
        k.tick(5_000);
        assert_eq!(k.view(), View::ConfirmReset { cursor: Choice::Cancel }, "连发已掐断");
    }

    /// 伪随机事件流对拍独立模型（轻点与时间拍；种子写死）：每一步的画面与成立动作
    /// 逐一相同——恢复出厂只在「确认页 + 确认抹掉位 + 未上闩」时成立。
    #[test]
    fn random_event_stream_matches_model() {
        /// 模型：page 0 = 主菜单（cur 为菜单序）、1 = 确认页（cur 0 取消 / 1 确认抹掉）、2 = 上闩。
        struct Model {
            page: u8,
            cur: i32,
            idle: u32,
        }
        fn model(m: &mut Model, ev: Event, timeout: u32) -> Option<Action> {
            match ev {
                Event::Release(_) => None,
                Event::TickMs(dt) => {
                    if m.page == 1 && dt > 0 {
                        m.idle = m.idle.saturating_add(dt);
                        if m.idle >= timeout {
                            m.page = 0;
                            m.cur = 1;
                        }
                    }
                    None
                }
                Event::Press(key) => {
                    m.idle = 0;
                    let dir = match key {
                        Key::VolUp => -1,
                        Key::VolDown => 1,
                        Key::Power => 0,
                    };
                    if dir != 0 {
                        if m.page == 0 {
                            m.cur = (m.cur + dir).rem_euclid(3);
                        } else if m.page == 1 {
                            m.cur = (m.cur + dir).clamp(0, 1);
                        }
                        return None;
                    }
                    match (m.page, m.cur) {
                        (0, 0) => Some(Action::Reflash),
                        (0, 2) => Some(Action::Export),
                        (0, _) => {
                            m.page = 1;
                            m.cur = 0;
                            None
                        }
                        (1, 0) => {
                            m.page = 0;
                            m.cur = 1;
                            None
                        }
                        (1, _) => {
                            m.page = 2;
                            Some(Action::FactoryReset)
                        }
                        _ => None,
                    }
                }
            }
        }
        fn view_of(m: &Model) -> View {
            match m.page {
                0 => View::Menu { cursor: Item::at(m.cur as usize) },
                1 if m.cur == 0 => View::ConfirmReset { cursor: Choice::Cancel },
                1 => View::ConfirmReset { cursor: Choice::Erase },
                _ => View::Erasing,
            }
        }
        fn splitmix64(state: &mut u64) -> u64 {
            *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = *state;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }

        let mut state = 0x2026_1207_0EC0_0601u64;
        let timeouts = [0u32, 1, 50, 1000, u32::MAX];
        let mut fired = 0u32;
        let mut resets = 0u32;
        for round in 0..600 {
            let timeout = timeouts[(splitmix64(&mut state) % timeouts.len() as u64) as usize];
            let mut menu = Menu::new(Timing { repeat_delay_ms: 400, repeat_rate_ms: 120, confirm_timeout_ms: timeout });
            let mut md = Model { page: 0, cur: 0, idle: 0 };
            for step in 0..200 {
                let r = splitmix64(&mut state);
                let ev = match r % 5 {
                    0 | 1 | 2 => {
                        let key = match (r / 5) % 3 {
                            0 => Key::VolUp,
                            1 => Key::VolDown,
                            _ => Key::Power,
                        };
                        Event::Press(key) // 轻点：喂入后立刻松开（长按连发另测）
                    }
                    3 => {
                        let dt = [0u32, 1, 3, 49, 50, 51, 999, 1000, 1_000_000][((r / 5) % 9) as usize];
                        Event::TickMs(dt)
                    }
                    _ => {
                        let key = match (r / 5) % 4 {
                            0 => Key::VolUp,
                            1 => Key::VolDown,
                            2 => Key::Power,
                            _ => Key::VolUp,
                        };
                        Event::Release(key)
                    }
                };
                let got = menu.step(ev);
                if let Event::Press(key) = ev {
                    menu.release(key);
                }
                let want = model(&mut md, ev, timeout);
                assert_eq!(got, want, "动作：round {round} step {step} {ev:?}");
                assert_eq!(menu.view(), view_of(&md), "画面：round {round} step {step} {ev:?}");
                if got.is_some() {
                    fired += 1;
                }
            }
            // 重新上膛后与新建一致。
            menu.reset();
            resets += 1;
            assert_eq!(menu.view(), View::Menu { cursor: Item::Reflash });
        }
        assert_eq!(resets, 600);
        assert!(fired > 100, "随机流里确实走到过成立：{fired}");
    }
}
