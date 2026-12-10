//! keynav —— 键盘序列重组纯逻辑（键盘消费刀 2026-11-20）。
//!
//! inputd KeyPump 的箭头出向词汇 = ESC 序列三帧单字节连发
//!（`0x1b '[' 'A'/'B'`——xterm 同形，UP/DOWN 各一；LEFT/RIGHT 表外不
//! 出向，gui-inputd 负测钉板）。pump 把键帧逐字节直投
//! `HostHooks::on_key`（berry_appshell::pump）——消费侧（frameloop）须按帧
//! 重组序列才能恢复「一次箭头 = 一个动作」的语义；动作判定与桌面翻页执行
//! 分离（门面/边界/wmd 覆盖查询在 frameloop——I/O 面不进纯逻辑）。
//!
//! 吞面纪律（bsh editor「非 A/B finals 一律吞」同源）：序列失序（ESC 后非
//! `[`）、表外 final、基态非 ESC 字节一律静默吞——v1 桌面无文本输入面
//!（syspages Apps Search Input 件的键盘喂入是 v2 面），launcher 键盘词汇
//! 只有箭头翻页一族。
//!
//! 2026-12-08 起单步纯函数与它的测试住进 berry-appshell 的 `launchgate::keynav`：
//! launcher 只编得进 musl 目标，它的单元测试宿主上跑不了，挪过去才进得了
//! test-host（同 frameloop 的六个门控谓词）。这里只留再导出，调用面不变。

use berry_appshell as appshell;

// 只再导出启动器用得到的三项（重组态常量 KSEQ_ESC / KSEQ_ESC_BRACKET 此前只有测试用，随测试搬走）。
pub use appshell::launchgate::keynav::{seq_step, KeyNav, KSEQ_BASE};
