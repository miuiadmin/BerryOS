//! berry-intentd——G3 刀 14：意图路由与快捷指令自动化执行器。
//!
//! 架构：
//! - **Intent 模型**：action + category + data URI + extras。
//! - **应用清单**：app.manifest.json 中的 intent-filter 注册。
//! - **路由决策**：action+category 匹配 → 候选集 → 优先级/最近使用排序。
//! - **快捷指令**：意图链（Intent Chain）——多步自动化的原子单元。
//!
//! 纯面纪律：路由匹配/优先级排序/意图链求值 = 零 I/O 纯函数。
#![cfg_attr(not(test), no_std)]

#[cfg(not(test))]
extern crate alloc;
#[cfg(not(test))]
use alloc::vec::Vec;

/// Intent Action——标准化动词（Android Intent 同族语义）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    View,        // android.intent.action.VIEW
    Send,        // ACTION_SEND
    Edit,        // ACTION_EDIT
    Pick,        // ACTION_PICK
    Search,      // ACTION_SEARCH
    SetWallpaper,
    PlayMedia,
    OpenUrl,
    Custom(u16), // 应用自定义 action
}

impl Action {
    pub fn as_str(&self) -> &'static str {
        match self {
            Action::View => "VIEW",
            Action::Send => "SEND",
            Action::Edit => "EDIT",
            Action::Pick => "PICK",
            Action::Search => "SEARCH",
            Action::SetWallpaper => "SET_WALLPAPER",
            Action::PlayMedia => "PLAY_MEDIA",
            Action::OpenUrl => "OPEN_URL",
            Action::Custom(_) => "CUSTOM",
        }
    }
}

/// Intent Category——分类标签。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Default,
    Browsable,
    Launcher,
    Share,
}

/// Intent——应用间通信的原子单元。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Intent {
    pub action: Action,
    pub category: Category,
    /// URI 数据（hash 简化——真面为字符串）。
    pub data_hash: u64,
}

/// 应用注册的 intent-filter。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntentFilter {
    pub app_id: u32,
    pub action: Action,
    pub category: Category,
    /// 数据 URI 模式 hash（0 = 通配）。
    pub data_pattern: u64,
    /// 优先级（0-1000，高优先）。
    pub priority: u16,
}

/// 路由决策——从候选集中选出目标应用。
pub struct IntentRouter {
    filters: [IntentFilter; 32],
    count: usize,
}

impl IntentRouter {
    pub fn new() -> IntentRouter {
        IntentRouter { filters: [IntentFilter { app_id: 0, action: Action::View, category: Category::Default, data_pattern: 0, priority: 0 }; 32], count: 0 }
    }

    /// 注册 intent-filter——同 (app_id, action, category) 覆盖（原位更新，不占新位）；
    /// 表满且是新键 → false。一个应用可以为同一个 action 登记不同 category 的多条
    /// filter（此前只按 (app_id, action) 查重，第二条 category 的登记会把第一条覆盖
    /// 掉——应用从此接不到被覆盖那个 category 的 intent）。
    pub fn register(&mut self, filter: IntentFilter) -> bool {
        // 已有同 (app_id, action, category) 则原位更新。
        for f in self.filters[..self.count].iter_mut() {
            if f.app_id == filter.app_id && f.action == filter.action && f.category == filter.category {
                *f = filter;
                return true;
            }
        }
        if self.count < self.filters.len() {
            self.filters[self.count] = filter;
            self.count += 1;
            true
        } else {
            false
        }
    }

    /// filter 能不能接这条 intent：action 与 category 都相同，数据模式是通配（0）
    /// 或恰等于 intent 的数据 hash。`route` 与 `candidates` 共用这一条判据。
    fn handles(f: &IntentFilter, intent: &Intent) -> bool {
        f.action == intent.action
            && f.category == intent.category
            && (f.data_pattern == 0 || f.data_pattern == intent.data_hash)
    }

    /// 路由——返回匹配的 app_id（优先级最高者）；无匹配 → None。同优先级取后
    /// 注册的那个（`max_by_key` 取最后一个最大值——确定性）。
    pub fn route(&self, intent: &Intent) -> Option<u32> {
        self.filters[..self.count]
            .iter()
            .filter(|f| Self::handles(f, intent))
            .max_by_key(|f| f.priority)
            .map(|f| f.app_id)
    }

    /// 列出所有能处理此 intent 的应用（候选集）——判据与 [`Self::route`] 同一条
    /// （此前漏了 category，只按 action 与数据模式筛：接不了这条 intent 的应用也在
    /// 候选里）。按优先级从高到低，同优先级后注册的在前——首项就是 `route` 会选的
    /// 那个。（匹配的 filter 都与 intent 同 action、同 category，而 `register` 保证
    /// 同 (app_id, action, category) 只有一条，所以应用不会重复。）
    pub fn candidates(&self, intent: &Intent) -> Vec<u32> {
        let mut matched: Vec<(usize, &IntentFilter)> =
            self.filters[..self.count]
                .iter()
                .enumerate()
                .filter(|(_, f)| Self::handles(f, intent))
                .collect();
        matched.sort_by_key(|(i, f)| (core::cmp::Reverse(f.priority), core::cmp::Reverse(*i)));
        matched.into_iter().map(|(_, f)| f.app_id).collect()
    }
}

/// 意图链——快捷指令的多步自动化。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IntentStep {
    pub intent: Intent,
    /// 上一步成功后才执行（false = 无条件执行）。
    pub require_success: bool,
    /// 延迟（ms——执行间等待）。
    pub delay_ms: u32,
}

/// 意图链执行器——逐步求值。
pub struct IntentChain {
    pub name: &'static str,
    pub steps: [IntentStep; 8],
    pub count: usize,
    /// 当前执行到第几步。
    pub cursor: usize,
}

impl IntentChain {
    pub fn new(name: &'static str) -> IntentChain {
        IntentChain { name, steps: [IntentStep { intent: Intent { action: Action::View, category: Category::Default, data_hash: 0 }, require_success: false, delay_ms: 0 }; 8], count: 0, cursor: 0 }
    }

    /// 添加步骤——返 false 链满。
    pub fn push(&mut self, step: IntentStep) -> bool {
        if self.count >= self.steps.len() {
            return false;
        }
        self.steps[self.count] = step;
        self.count += 1;
        true
    }

    /// 下一步——返回 Some(step)；链尾/因 require_success 中断 → None。
    /// `last_ok`：上一步是否成功（首步忽略）。
    pub fn next(&mut self, last_ok: bool) -> Option<IntentStep> {
        if self.cursor >= self.count {
            return None;
        }
        let step = self.steps[self.cursor];
        if self.cursor > 0 && step.require_success && !last_ok {
            return None; // 依赖失败——链中断
        }
        self.cursor += 1;
        Some(step)
    }

    /// 重置游标（可重跑）。
    pub fn reset(&mut self) {
        self.cursor = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn router_exact_match() {
        let mut r = IntentRouter::new();
        r.register(IntentFilter { app_id: 1, action: Action::View, category: Category::Default, data_pattern: 0, priority: 100 });
        let intent = Intent { action: Action::View, category: Category::Default, data_hash: 42 };
        assert_eq!(r.route(&intent), Some(1));
    }

    #[test]
    fn router_priority() {
        let mut r = IntentRouter::new();
        r.register(IntentFilter { app_id: 1, action: Action::View, category: Category::Default, data_pattern: 0, priority: 50 });
        r.register(IntentFilter { app_id: 2, action: Action::View, category: Category::Default, data_pattern: 0, priority: 100 });
        let intent = Intent { action: Action::View, category: Category::Default, data_hash: 0 };
        assert_eq!(r.route(&intent), Some(2)); // 优先级高者胜
    }

    #[test]
    fn router_data_pattern() {
        let mut r = IntentRouter::new();
        r.register(IntentFilter { app_id: 1, action: Action::View, category: Category::Default, data_pattern: 0xABC, priority: 100 });
        // 匹配——data_hash 同 pattern
        assert_eq!(r.route(&Intent { action: Action::View, category: Category::Default, data_hash: 0xABC }), Some(1));
        // 不匹配——data_hash 异
        assert_eq!(r.route(&Intent { action: Action::View, category: Category::Default, data_hash: 0x123 }), None);
    }

    #[test]
    fn router_no_match() {
        let r = IntentRouter::new();
        assert_eq!(r.route(&Intent { action: Action::Send, category: Category::Share, data_hash: 0 }), None);
    }

    #[test]
    fn chain_sequential() {
        let mut c = IntentChain::new("test");
        c.push(IntentStep { intent: Intent { action: Action::View, category: Category::Default, data_hash: 1 }, require_success: false, delay_ms: 0 });
        c.push(IntentStep { intent: Intent { action: Action::Send, category: Category::Share, data_hash: 2 }, require_success: true, delay_ms: 100 });
        let s1 = c.next(true).unwrap();
        assert_eq!(s1.intent.action, Action::View);
        let s2 = c.next(true).unwrap();
        assert_eq!(s2.intent.action, Action::Send);
        assert!(c.next(true).is_none()); // 链尾
    }

    #[test]
    fn chain_interrupt_on_failure() {
        let mut c = IntentChain::new("abort");
        c.push(IntentStep { intent: Intent { action: Action::View, category: Category::Default, data_hash: 0 }, require_success: false, delay_ms: 0 });
        c.push(IntentStep { intent: Intent { action: Action::Send, category: Category::Default, data_hash: 0 }, require_success: true, delay_ms: 0 });
        c.next(true); // 步 1
        // 步 2 依赖成功但 last_ok=false → 中断
        assert!(c.next(false).is_none());
    }

    #[test]
    fn chain_reset() {
        let mut c = IntentChain::new("reset");
        c.push(IntentStep { intent: Intent { action: Action::View, category: Category::Default, data_hash: 0 }, require_success: false, delay_ms: 0 });
        c.next(true);
        assert!(c.next(true).is_none());
        c.reset();
        assert!(c.next(true).is_some());
    }

    // ---- 路由登记键、候选集判据、平局律、表的帽、链的帽 ----

    fn filter(app_id: u32, action: Action, category: Category, data_pattern: u64, priority: u16) -> IntentFilter {
        IntentFilter { app_id, action, category, data_pattern, priority }
    }

    fn view(category: Category, data_hash: u64) -> Intent {
        Intent { action: Action::View, category, data_hash }
    }

    /// 回归：同一个应用为同一个 action 登记两个 category，两条 filter 都要在。此前
    /// 查重只看 (app_id, action)，第二条把第一条覆盖掉——应用从此接不到被覆盖那个
    /// category 的 intent。
    #[test]
    fn same_app_keeps_filters_for_different_categories() {
        let mut r = IntentRouter::new();
        assert!(r.register(filter(5, Action::View, Category::Browsable, 0, 100)));
        assert!(r.register(filter(5, Action::View, Category::Default, 0, 100)));
        assert_eq!(r.route(&view(Category::Browsable, 7)), Some(5), "第一条没被第二条覆盖");
        assert_eq!(r.route(&view(Category::Default, 7)), Some(5));
        assert_eq!(r.route(&Intent { action: Action::View, category: Category::Share, data_hash: 7 }), None);
        // 别的 action 各自独立登记。
        assert!(r.register(filter(5, Action::Send, Category::Share, 0, 100)));
        assert_eq!(r.route(&Intent { action: Action::Send, category: Category::Share, data_hash: 7 }), Some(5));
    }

    /// 同 (app_id, action, category) 再登记是原位更新：路由跟新值走，表不胀。
    #[test]
    fn same_key_overwrites_in_place() {
        let mut r = IntentRouter::new();
        assert!(r.register(filter(5, Action::View, Category::Default, 0, 10)));
        assert!(r.register(filter(6, Action::View, Category::Default, 0, 50)));
        assert_eq!(r.route(&view(Category::Default, 1)), Some(6));
        // 应用 5 把优先级抬到 900、模式收窄到 0xABC。
        assert!(r.register(filter(5, Action::View, Category::Default, 0xABC, 900)));
        assert_eq!(r.candidates(&view(Category::Default, 0xABC)), vec![5, 6], "新值生效、原位在前");
        assert_eq!(r.route(&view(Category::Default, 0xABC)), Some(5));
        assert_eq!(r.route(&view(Category::Default, 1)), Some(6), "模式收窄后别的 hash 不再匹配应用 5");
    }

    /// 候选集的判据与 route 同一条：category 不符的应用不在候选里；候选按优先级
    /// 从高到低，首项就是 route 选的那个；没候选时 route 报 None。
    #[test]
    fn candidates_share_the_route_predicate() {
        let mut r = IntentRouter::new();
        r.register(filter(1, Action::View, Category::Default, 0, 100));
        r.register(filter(2, Action::View, Category::Browsable, 0, 900));
        r.register(filter(3, Action::View, Category::Default, 0xABC, 500));
        assert_eq!(r.candidates(&view(Category::Default, 0xABC)), vec![3, 1], "应用 2 的 category 不符，不在候选里");
        assert_eq!(r.candidates(&view(Category::Default, 0x123)), vec![1]);
        assert_eq!(r.route(&view(Category::Default, 0xABC)), Some(3));
        assert_eq!(r.candidates(&view(Category::Browsable, 0xABC)), vec![2]);
        assert!(r.candidates(&view(Category::Share, 0)).is_empty());
        assert_eq!(r.route(&view(Category::Share, 0)), None);
        // 全表扫一遍：每个 intent 的 route 恒等于 candidates 的首项。
        for category in [Category::Default, Category::Browsable, Category::Launcher, Category::Share] {
            for hash in [0u64, 0xABC, 0x123] {
                let intent = view(category, hash);
                assert_eq!(r.route(&intent), r.candidates(&intent).first().copied(), "{category:?} {hash:#x}");
            }
        }
    }

    /// 平局律：同优先级取后注册的那个（确定性）。
    #[test]
    fn route_tie_goes_to_the_most_recently_registered() {
        let mut r = IntentRouter::new();
        r.register(filter(1, Action::View, Category::Default, 0, 100));
        r.register(filter(2, Action::View, Category::Default, 0, 100));
        r.register(filter(3, Action::View, Category::Default, 0, 100));
        assert_eq!(r.route(&view(Category::Default, 0)), Some(3));
        assert_eq!(r.candidates(&view(Category::Default, 0)), vec![3, 2, 1]);
        // 优先级差 1 就翻回去。
        r.register(filter(1, Action::View, Category::Default, 0, 101));
        assert_eq!(r.route(&view(Category::Default, 0)), Some(1));
    }

    /// 表的帽：第 33 个新键拒；表满后原位更新仍成。
    #[test]
    fn router_table_caps_at_32() {
        let mut r = IntentRouter::new();
        for app in 1..=32u32 {
            assert!(r.register(filter(app, Action::View, Category::Default, 0, 0)), "第 {app} 条须入表");
        }
        assert!(!r.register(filter(99, Action::View, Category::Default, 0, 0)), "第 33 条：表满拒");
        assert!(!r.register(filter(1, Action::View, Category::Browsable, 0, 0)), "老应用的新 category 也是新键：表满拒");
        assert!(r.register(filter(1, Action::View, Category::Default, 0, 5)), "原位更新不占新位");
        assert_eq!(r.route(&view(Category::Default, 0)), Some(1), "应用 1 的优先级抬到 5：胜出");
        assert_eq!(r.candidates(&view(Category::Default, 0)).len(), 32);
    }

    /// 链的帽：第 9 步拒；中断后游标不动，依赖步留着等下一次 last_ok 为真。
    #[test]
    fn chain_caps_at_eight_and_interrupt_keeps_the_cursor() {
        let mut c = IntentChain::new("cap");
        for i in 0..8u64 {
            assert!(c.push(IntentStep { intent: view(Category::Default, i), require_success: false, delay_ms: 0 }));
        }
        assert!(!c.push(IntentStep { intent: view(Category::Default, 99), require_success: false, delay_ms: 0 }), "第 9 步：链满拒");
        assert_eq!(c.count, 8);
        for i in 0..8u64 {
            assert_eq!(c.next(true).unwrap().intent.data_hash, i, "第 {i} 步");
        }
        assert!(c.next(true).is_none());
        let mut c = IntentChain::new("resume");
        c.push(IntentStep { intent: view(Category::Default, 1), require_success: false, delay_ms: 0 });
        c.push(IntentStep { intent: view(Category::Default, 2), require_success: true, delay_ms: 0 });
        c.next(true);
        assert!(c.next(false).is_none(), "上一步失败：依赖步不执行");
        assert_eq!(c.cursor, 1, "游标不动");
        assert_eq!(c.next(true).unwrap().intent.data_hash, 2, "下一次 last_ok 为真才走");
        // 首步的 require_success 不看 last_ok。
        let mut c = IntentChain::new("first");
        c.push(IntentStep { intent: view(Category::Default, 1), require_success: true, delay_ms: 0 });
        assert!(c.next(false).is_some());
    }
}
