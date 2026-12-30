//! launchgate —— 启动器的几个门控纯谓词（2026-12-08 自 berry-launcher 的
//! frameloop 抽取）。搬家的原因：launcher 只编得进 musl 目标，它的单元测试
//! 宿主上跑不了（执行要 qemu-user），这几条从此只编译、没人执行过。挪到这里，
//! `cargo test -p berry-appshell` 每趟 test-host 都跑。
//!
//! 谓词逐字搬来，行为零变化；只有 [`spawn_dedup_hit`] 的第一个参数从启动器的
//! `RecentsApp` 换成应用 id 的字节切片。三个依赖启动器节点句柄的导航判据
//! （is_nav_key / nav_msg_acts / nav_click_clears_dedup）仍留在 frameloop。
//!
//! 键盘箭头序列重组（[`keynav`]）也住在这里：同出 launcher 的 keynav，原样整模块
//! 搬来，那边只留再导出。

/// Application launch/return share a single veto. This never grants budget.
pub const fn app_zoom_allowed(smoke: bool, user_enabled: bool, renderer_allows: bool) -> bool {
    !smoke && user_enabled && renderer_allows
}

#[test]
fn zoom_needs_every_permission() {
    for mask in 0..8 {
        assert_eq!(app_zoom_allowed(mask & 1 != 0, mask & 2 != 0, mask & 4 != 0), mask == 6);
    }
}

/// 双击幂等窗帽（`LoopHost::spawn_dedup` 兜底面，总审计 input-chain P2
/// 「双击闪现」2026-11-22）：覆盖 referee 250ms 双击窗之外的人手慢二击
/// + 应用冷启动建窗竞速（第二击先到、应用窗未上 wm 表——此形二次
/// APP_SPAWN 撞 svcmgr 同 id 回收 = 开→关→重开闪现）。窗内同格第二击
/// 视为重复吞掉；窗外视为蓄意重开。
pub const SPAWN_DEDUP_WINDOW_NS: u64 = 2 * 1_000_000_000;

/// 翻页自测（`PAGE ok n=2`）的门（开机双模式 §9、任务书 V6；纯谓词，单元测试面）：
/// **生产形不跑**（`prod_form` = 拉起方导出的 `BERRY_PROD_FORM` 在场 = `noktest`
/// 在席）∧ 旧两臂之一成立（`smoke` 冒烟模式 ∨ `rtc_readable` 为假 = 壁钟注入缺席
/// ——gui8 靴 A/B、`--normal-boot`、smoke-image EFI 四形态照打，见启动器 frameloop `run` 的头注）。
/// 旧形是 `smoke || !rtc_readable`，生产形靴若恰好无 `opt/berry/rtc` 注入会误跑
/// 两轮合成 swipe——新门把它显式短路。ktest 形（旗缺席）逐值零漂。
pub fn selftest_gate(prod_form: bool, smoke: bool, rtc_readable: bool) -> bool {
    !prod_form && (smoke || !rtc_readable)
}

/// `launcher: click ready` 标记的纯谓词（单元测试面）：**冒烟模式** +
/// input gift 在场 + 本进程未打过 + `snap_to(0)` 的呈现基线存在且其后
/// 已再呈帧（presented > pc）+ 命中面在 page 0。任一不满足 = 不打。
pub fn click_ready_gate(
    smoke: bool,
    has_input: bool,
    already: bool,
    snap_frame: Option<u64>,
    presented: u64,
    page: u8,
) -> bool {
    smoke && has_input && !already && page == 0 && matches!(snap_frame, Some(pc) if presented > pc)
}

/// `CLICK ok n=1` 标记的纯谓词（单元测试面）：**冒烟模式** + 恰为第 1 个
/// 成功 APP_SPAWN 回执（count 0 = 尚无成功回执；count≥2 = 非首例）。
/// 调用方只在 `parse_spawn_ack == Some((true, _))` 分支递增——失败回执
/// 永不置 count，故永不产标记。
pub fn click_marker_gate(smoke: bool, spawn_ok: u32) -> bool {
    smoke && spawn_ok == 1
}

/// APP_SPAWN ack 记账（纯函数，测试面）：仅 `Some((true, _))` 递增计数；
/// 失败 ack（`Some((false, _))`）/ 坏 ack（`None`）不递增、不打标记。
/// 返回值 = 本次是否该打 `CLICK ok n=1`——冒烟模式且恰为第 1 个成功回执。
pub fn note_spawn_ack(smoke: bool, spawn_ok: &mut u32, ack: Option<(bool, u32)>) -> bool {
    match ack {
        Some((true, _)) => {
            *spawn_ok += 1;
            click_marker_gate(smoke, *spawn_ok)
        }
        _ => false,
    }
}

/// 双击幂等窗纯谓词（启动器 `LoopHost::spawn_dedup` 消费面）：窗内
/// （t_now 距 ok 回执 < [`SPAWN_DEDUP_WINDOW_NS`]）且命中格 id 与记账的应用
/// id 同一 → true（吞第二击）；无记账/窗外/异格/命中非格面 = false
/// （点击落原面——非格命中不受窗影响）。
pub fn spawn_dedup_hit(dedup: Option<(&[u8], u64)>, hit: Option<&[u8]>, t_now: u64) -> bool {
    let Some((app_id, ack_ns)) = dedup else {
        return false;
    };
    if t_now >= ack_ns.saturating_add(SPAWN_DEDUP_WINDOW_NS) {
        return false; // 窗外：第二击视为蓄意重开
    }
    match hit {
        Some(id) => id == app_id,
        None => false, // 命中非格面（壁纸/容器白区/导航余白）
    }
}

/// 开机首帧上屏之前产生的指针帧与键盘帧一律丢弃（不进引擎、不拉起应用、不翻页）：桌面还没画出来时
/// 点在图标位，桌面出现就在应用里（探索车道 D09，2 靴 2 中 2）。判据两段：首帧呈现回执之前
///（`t_first` = None）全丢；之后按事件自己的时戳丢——开机中途的点击在 inputd 的队列里排队，启动器
/// 一起来收才送到（实抓：点击在宿主 24 秒、`LAUNCH ok` 在 36 秒、拉起在 37 秒之后），只看「到达
/// 时刻」挡不住。指针帧的时戳是 inputd 的出队时刻（内核单调钟，与本侧 `now()` 同源）。
pub fn boot_input_dropped(launched: bool, ev_ts_ns: u64, t_first: Option<u64>) -> bool {
    match t_first {
        None => true,
        Some(t) => !launched || ev_ts_ns < t,
    }
}

/// Serialize physical edits with the signed search client's before/after
/// snapshots. The outstanding INPUT_POLL reply stays in its single inbox;
/// this gate owns neither a second reader nor a lossy staging queue.
#[derive(Default)]
pub struct SearchReadback {
    open: bool,
}

impl SearchReadback {
    pub fn snapshot(&mut self, seq: u32, published: bool) {
        match seq {
            3 => self.open = published,
            5.. => self.open = false,
            _ => {}
        }
    }

    pub fn defer_input(&self) -> bool { self.open }
}

#[test]
fn search_readback_preserves_inbox_and_key_order() {
    use berry_ui::desc::{InputKind, InputProps, Props, TextBuf, ViewKind, ViewSpec};
    use berry_ui::text_edit::KeyAct;
    use berry_ui::UiMain;

    let mut ui = UiMain::new(320, 200);
    let root = ui.root();
    let search = ui.add(root, ViewSpec {
        kind: ViewKind::Input, key: 0,
        props: Props::Input(InputProps {
            placeholder: TextBuf::new(b"search").unwrap(), max_len: 32, input_kind: InputKind::Text,
        }),
    }).unwrap();
    ui.set_focus(Some(search)).unwrap();
    let mut pair = SearchReadback::default();
    let mut source = b"berry".iter().copied();
    let mut inbox = None;
    let mut turn = |pair: &SearchReadback, ui: &mut UiMain| {
        if inbox.is_none() { inbox = source.next(); }
        if !pair.defer_input() {
            assert_eq!(ui.key_input(inbox.take().unwrap(), 0), KeyAct::Changed);
        }
    };
    turn(&pair, &mut ui); // before the pair
    assert_eq!(ui.input_text(search), Some(b"b".as_slice()));
    pair.snapshot(3, true);
    for _ in 0..8 { turn(&pair, &mut ui); } // the unread e backpressures both r's
    assert_eq!(ui.input_text(search), Some(b"b".as_slice()));
    pair.snapshot(5, true);
    turn(&pair, &mut ui); // first turn after readback, without another key
    assert_eq!(ui.input_text(search), Some(b"be".as_slice()));
    for _ in 0..3 { turn(&pair, &mut ui); }
    assert_eq!(ui.input_text(search), Some(b"berry".as_slice()));
}

#[test]
fn search_readback_failure_does_not_park_input() {
    let mut pair = SearchReadback::default();
    pair.snapshot(3, false);
    assert!(!pair.defer_input());
    pair.snapshot(3, true);
    assert!(pair.defer_input());
    pair.snapshot(5, false);
    assert!(!pair.defer_input());
}

/// 键盘箭头序列重组（抽自 berry-launcher 的 keynav——同上，launcher 的单元测试宿主上跑不了）。
pub mod keynav {
    //! 状态 = 单字节三态。inputd KeyPump 的箭头出向词汇是 ESC 序列三帧单字节连发
    //! （`0x1b '[' 'A'/'B'`），消费侧要按帧重组才恢复得出「一次箭头 = 一个动作」。
    //! 序列失序（ESC 后非 `[`）、表外 final、基态非 ESC 字节一律静默吞——桌面键盘
    //! 词汇只有箭头翻页一族，没有文本输入面。

    /// 序列重组动作（final 字节裁决后的语义面）。
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum KeyNav {
        /// 箭头 UP（final `A`）——桌面 pager 上一页。
        PagePrev,
        /// 箭头 DOWN（final `B`）——桌面 pager 下一页。
        PageNext,
    }

    /// 重组态三档：0 基态 / 1 已收 ESC / 2 已收 ESC `[`。
    pub const KSEQ_BASE: u8 = 0;

    pub const KSEQ_ESC: u8 = 1;

    pub const KSEQ_ESC_BRACKET: u8 = 2;

    /// 单步重组：`kseq` = 重组态（就地推进），`code` = 本帧字节；返回
    /// `Some(动作)` = 序列完成（态已复位），`None` = 吞/续态（无动作）。
    ///
    /// 连发 ESC（态 1 再收 `0x1b`）= 前帧裸 ESC 已吞、本帧新序列头——保持
    /// 态 1（两帧语义折算，不产动作）。
    pub fn seq_step(kseq: &mut u8, code: u8) -> Option<KeyNav> {
        match (*kseq, code) {
            (KSEQ_BASE, 0x1b) => {
                *kseq = KSEQ_ESC;
                None
            }
            (KSEQ_ESC, b'[') => {
                *kseq = KSEQ_ESC_BRACKET;
                None
            }
            (KSEQ_ESC, 0x1b) => None, // 连发 ESC：保持态 1（新序列头）
            (KSEQ_ESC, _) => {
                *kseq = KSEQ_BASE; // 裸 ESC 后随字节——吞复位
                None
            }
            (KSEQ_ESC_BRACKET, b'A') => {
                *kseq = KSEQ_BASE;
                Some(KeyNav::PagePrev)
            }
            (KSEQ_ESC_BRACKET, b'B') => {
                *kseq = KSEQ_BASE;
                Some(KeyNav::PageNext)
            }
            (KSEQ_ESC_BRACKET, _) => {
                *kseq = KSEQ_BASE; // 非 A/B finals 吞（bsh editor 同纪律）
                None
            }
            _ => None, // 基态非 ESC 字节吞（无文本面）
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// 逐帧喂序列，收动作流。
        fn run(kseq: &mut u8, bytes: &[u8]) -> Vec<KeyNav> {
            let mut out = Vec::new();
            for &b in bytes {
                if let Some(a) = seq_step(kseq, b) {
                    out.push(a);
                }
            }
            out
        }

        /// UP/DOWN 完整序列恰一动作、第三帧才出（前两帧续态）。
        #[test]
        fn arrow_up_down_complete_sequences() {
            let mut k = KSEQ_BASE;
            assert_eq!(seq_step(&mut k, 0x1b), None);
            assert_eq!(k, KSEQ_ESC);
            assert_eq!(seq_step(&mut k, b'['), None);
            assert_eq!(k, KSEQ_ESC_BRACKET);
            assert_eq!(seq_step(&mut k, b'A'), Some(KeyNav::PagePrev));
            assert_eq!(k, KSEQ_BASE);
            assert_eq!(seq_step(&mut k, 0x1b), None);
            assert_eq!(seq_step(&mut k, b'['), None);
            assert_eq!(seq_step(&mut k, b'B'), Some(KeyNav::PageNext));
            assert_eq!(k, KSEQ_BASE);
        }

        /// 连按两次 UP：两轮序列各自成立（复位正确性）。
        #[test]
        fn consecutive_arrows_two_actions() {
            let mut k = KSEQ_BASE;
            assert_eq!(
                run(&mut k, b"\x1b[A\x1b[B\x1b[A"),
                vec![KeyNav::PagePrev, KeyNav::PageNext, KeyNav::PagePrev,]
            );
        }

        /// 基态非 ESC 字节全吞（字母/数字/控制字节——无文本面）。
        #[test]
        fn base_bytes_swallowed() {
            let mut k = KSEQ_BASE;
            assert_eq!(run(&mut k, b"aZ5 \t\n\x08"), vec![]);
            assert_eq!(k, KSEQ_BASE);
        }

        /// 裸 ESC（ESC 后随非 `[` 字节）：吞复位，后续序列仍可成立。
        #[test]
        fn bare_esc_resets_and_recovers() {
            let mut k = KSEQ_BASE;
            // ESC 'x'：复位吞；随后完整 DOWN 序列照常出动作。
            assert_eq!(run(&mut k, b"\x1bx\x1b[B"), vec![KeyNav::PageNext]);
            assert_eq!(k, KSEQ_BASE);
        }

        /// 连发 ESC：前帧裸吞、后帧新序列头——`ESC ESC [ A` 仍成 UP。
        #[test]
        fn double_esc_keeps_sequence_head() {
            let mut k = KSEQ_BASE;
            assert_eq!(run(&mut k, b"\x1b\x1b[A"), vec![KeyNav::PagePrev]);
            assert_eq!(k, KSEQ_BASE);
        }

        /// 表外 final（C/D/HOME/END 族与字母）吞复位——bsh editor 同纪律。
        #[test]
        fn off_table_final_swallowed() {
            let mut k = KSEQ_BASE;
            assert_eq!(run(&mut k, b"\x1b[C\x1b[D\x1b[H"), vec![]);
            assert_eq!(k, KSEQ_BASE);
            // 复位后新序列不受污染。
            assert_eq!(run(&mut k, b"\x1b[A"), vec![KeyNav::PagePrev]);
        }

        // —— 对拍六景（输入测试补强：一景一测，逐帧态钉板，与上方六测
        // 互补——上方盖双 ESC/表外 final 族，本段盖指定序列逐字形态）——

        /// 景 1：ESC → `[` → A（UP）完整序列——三帧逐帧态推进，终帧恰出
        /// PagePrev 并复位基态。
        #[test]
        fn scene_up_complete_sequence() {
            let mut k = KSEQ_BASE;
            assert_eq!(seq_step(&mut k, 0x1b), None);
            assert_eq!(k, KSEQ_ESC);
            assert_eq!(seq_step(&mut k, b'['), None);
            assert_eq!(k, KSEQ_ESC_BRACKET);
            assert_eq!(seq_step(&mut k, b'A'), Some(KeyNav::PagePrev));
            assert_eq!(k, KSEQ_BASE);
        }

        /// 景 2：ESC → `[` → B（DOWN）完整序列——终帧恰出 PageNext 并复位。
        #[test]
        fn scene_down_complete_sequence() {
            let mut k = KSEQ_BASE;
            assert_eq!(seq_step(&mut k, 0x1b), None);
            assert_eq!(k, KSEQ_ESC);
            assert_eq!(seq_step(&mut k, b'['), None);
            assert_eq!(k, KSEQ_ESC_BRACKET);
            assert_eq!(seq_step(&mut k, b'B'), Some(KeyNav::PageNext));
            assert_eq!(k, KSEQ_BASE);
        }

        /// 景 3：连续两次 ESC → `[` → B（DOWN×2）恰出两个 PageNext——第一
        /// 序列终帧复位正确性（第二序列不被残态污染）。
        #[test]
        fn scene_down_twice_two_actions() {
            let mut k = KSEQ_BASE;
            assert_eq!(
                run(&mut k, b"\x1b[B\x1b[B"),
                vec![KeyNav::PageNext, KeyNav::PageNext,]
            );
            assert_eq!(k, KSEQ_BASE);
        }

        /// 景 4：失序 ESC → X → A——X 表外字节吞掉并复位，随后 A 落基态
        /// 重组失败（非 ESC 开头一律吞），全程零动作。
        #[test]
        fn scene_misordered_esc_x_then_a() {
            let mut k = KSEQ_BASE;
            assert_eq!(seq_step(&mut k, 0x1b), None);
            assert_eq!(k, KSEQ_ESC);
            assert_eq!(seq_step(&mut k, b'X'), None); // 表外字节：吞 + 复位
            assert_eq!(k, KSEQ_BASE);
            assert_eq!(seq_step(&mut k, b'A'), None); // 基态 A：重组失败吞
            assert_eq!(k, KSEQ_BASE);
        }

        /// 景 5：基态直接收 A（非 ESC 开头）——吞，态不动。
        #[test]
        fn scene_base_a_swallowed() {
            let mut k = KSEQ_BASE;
            assert_eq!(seq_step(&mut k, b'A'), None);
            assert_eq!(k, KSEQ_BASE);
        }

        /// 景 6：基态收 ESC 后跟随机字节再收 `[` → A——随机字节吞复位后，
        /// `[` 与 A 均落基态吞，整流零动作（字节取样含字母/数字/零字节/
        /// 高位字节，均非 `[` 非 ESC）。
        #[test]
        fn scene_esc_random_then_bracket_a() {
            for &rnd in b"Qz7A\x00\xff\x7f" {
                let mut k = KSEQ_BASE;
                assert_eq!(run(&mut k, &[0x1b, rnd, b'[', b'A']), vec![]);
                assert_eq!(k, KSEQ_BASE, "rnd byte {rnd:#04x} 须吞后复位");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// click ready 必须同满足冒烟 + input + 未打 + 吸附后已再呈帧 + page 0；
    /// 任一不满足即 false（正常 boot 的 smoke=false 是首要负例）。
    #[test]
    fn click_ready_gate_truth_table() {
        // 正例：冒烟、input 在场、未打、基线 pc=7、presented=8、page 0。
        assert!(click_ready_gate(true, true, false, Some(7), 8, 0));
        // smoke=false（正常交互 boot）：其余全真也不打。
        assert!(!click_ready_gate(false, true, false, Some(7), 8, 0));
        // 无 input gift（冻结相）。
        assert!(!click_ready_gate(true, false, false, Some(7), 8, 0));
        // 已打过（恰一次）。
        assert!(!click_ready_gate(true, true, true, Some(7), 8, 0));
        // 吸附基线未建立。
        assert!(!click_ready_gate(true, true, false, None, 8, 0));
        // 基线后尚未再呈帧（presented == pc）。
        assert!(!click_ready_gate(true, true, false, Some(8), 8, 0));
        // 命中面不在 page 0。
        assert!(!click_ready_gate(true, true, false, Some(7), 8, 1));
    }

    /// CLICK 标记只在冒烟模式且恰为第 1 个成功 ack 时打；0（失败回执未
    /// 递增）与 ≥2（非首例）皆 false。
    #[test]
    fn click_marker_gate_truth_table() {
        assert!(click_marker_gate(true, 1));
        assert!(!click_marker_gate(false, 1)); // 正常 boot 零 CLICK
        assert!(!click_marker_gate(true, 0)); // 失败 ack 不产标记
        assert!(!click_marker_gate(true, 2)); // 后续成功静默
        assert!(!click_marker_gate(false, 0));
    }

    /// 守住的性质（开机双模式 §9、任务书 V6）：生产形（旗在场）无论壁钟在不在、
    /// 冒烟旗真假都不自测——`PAGE ok` 在生产形结构性不打；旗缺席（ktest 形）时
    /// 与旧门 `smoke ∨ !rtc` 逐值相同（四形态零漂）。破坏方式 = 去掉 `!prod_form`
    /// 臂或把它并进旧两臂之或，本断言先红。
    #[test]
    fn selftest_gate_is_closed_in_prod_form_and_unchanged_in_ktest() {
        // 生产形：三臂八组全关。
        for smoke in [false, true] {
            for rtc in [false, true] {
                assert!(
                    !selftest_gate(true, smoke, rtc),
                    "prod smoke={smoke} rtc={rtc}"
                );
            }
        }
        // ktest 形：恰等于旧门 smoke || !rtc。
        for smoke in [false, true] {
            for rtc in [false, true] {
                assert_eq!(
                    selftest_gate(false, smoke, rtc),
                    smoke || !rtc,
                    "ktest smoke={smoke} rtc={rtc}"
                );
            }
        }
        // 四形态点名：gui8 靴 A（SMK 在、无壁钟）照打；靴 B/--normal-boot（无 SMK、
        // 无壁钟）照打；smoke-image EFI（无壁钟）照打；真实桌面（壁钟在）短路。
        assert!(selftest_gate(false, true, false));
        assert!(selftest_gate(false, false, false));
        assert!(!selftest_gate(false, false, true));
    }

    /// ack 记账：失败/坏 ack 不递增即不产标记；首个成功 ack 恰打一次；
    /// 后续成功静默；正常 boot（smoke=false）即使成功也零标记。
    #[test]
    fn spawn_ack_marker_only_after_first_success() {
        let mut n = 0u32;
        assert!(!note_spawn_ack(true, &mut n, Some((false, 7))));
        assert_eq!(n, 0);
        assert!(!note_spawn_ack(true, &mut n, None));
        assert_eq!(n, 0);
        assert!(note_spawn_ack(true, &mut n, Some((true, 0))));
        assert_eq!(n, 1);
        assert!(!note_spawn_ack(true, &mut n, Some((true, 0))));
        assert_eq!(n, 2);
        // 正常 boot：成功 spawn 仍记账，但永不产 CLICK。
        let mut quiet = 0u32;
        assert!(!note_spawn_ack(false, &mut quiet, Some((true, 0))));
        assert_eq!(quiet, 1);
        assert!(!note_spawn_ack(false, &mut quiet, Some((true, 0))));
        assert_eq!(quiet, 2);
    }

    /// 双击幂等窗真值表（总审计 input-chain P2 兜底面）：窗内同 id 吞
    /// 第二击；无记账/窗外（帽边界即过期）/异 id/命中非格面 = 不吞
    /// （点击落原面）。
    #[test]
    fn spawn_dedup_hit_truth_table() {
        let a: &[u8] = b"APPDEMO";
        let b: &[u8] = b"FILES";
        let ack = 1_000_000_000u64;
        // 窗内同 id（referee 250ms 窗外的慢二击形）：吞。
        assert!(spawn_dedup_hit(
            Some((&a, ack)),
            Some(b"APPDEMO"),
            ack + 500_000_000
        ));
        // 帽边界即过期（t_now >= ack + 帽 → 不吞——窗外蓄意重开）。
        assert!(!spawn_dedup_hit(
            Some((&a, ack)),
            Some(b"APPDEMO"),
            ack + SPAWN_DEDUP_WINDOW_NS
        ));
        // 窗外更远：不吞。
        assert!(!spawn_dedup_hit(
            Some((&a, ack)),
            Some(b"APPDEMO"),
            ack + SPAWN_DEDUP_WINDOW_NS + 1
        ));
        // 异 id（另一应用格）：不吞——正常 spawn 面。
        assert!(!spawn_dedup_hit(Some((&a, ack)), Some(b), ack + 1));
        // 记账 id 是命中 id 的前缀（APPDEMO 对 APPDEMO2）：不是同一个应用，不吞。
        let longer: &[u8] = b"APPDEMO2";
        assert!(!spawn_dedup_hit(Some((&a, ack)), Some(longer), ack + 1));
        // 命中非格面（壁纸/容器白区）：不吞，落原面。
        assert!(!spawn_dedup_hit(Some((&a, ack)), None, ack + 1));
        // 无记账（首击 spawn 失败/boot 未点击）：不吞。
        assert!(!spawn_dedup_hit(None, Some(b"APPDEMO"), ack));
    }

    /// 开机首帧之前的输入门：首帧呈现回执之前（t_first=None）全丢；之后按事件时戳丢——开机中途点下、启动器
    /// 起来后才送到的帧（时戳早于首帧时刻）丢，首帧之后的帧放行。
    #[test]
    fn boot_input_dropped_until_first_frame() {
        let t_first = 10_000_000_000u64;
        assert!(boot_input_dropped(false, 0, None));
        assert!(boot_input_dropped(false, t_first + 5, None));
        assert!(
            boot_input_dropped(true, t_first - 1, Some(t_first)),
            "开机中途点下、首帧后才送到的帧丢"
        );
        assert!(!boot_input_dropped(true, t_first, Some(t_first)));
        assert!(
            !boot_input_dropped(true, t_first + 1, Some(t_first)),
            "首帧之后的帧放行"
        );
        assert!(
            boot_input_dropped(false, t_first + 1, Some(t_first)),
            "回执未到（launched 仍假）一律丢"
        );
    }
}
