//! berry-term —— GUI 终端应用（TERMINAL；settings/files 后第三件真 GUI
//! app，GUI 终端首件）。骨架 = settings 镜像，四件终端面叠加。
//!
//! **使命**：黑底终端页 + 持久子 bsh 的**哑终端**宿主（2026-11-17 终端刀：
//! 显示单源 = 子 bsh 回显字节，本地第二编辑器退役）。用户键盘任意字节经
//! GUI 输入面抵达（inputd 键帧出向覆载：device_id = DEV_KEYBOARD、
//! x = 翻译后字节）后一视同仁透传子 stdin 通道（0x03 Ctrl-C/0x08 退格/
//! 0x0A Enter/0x09 Tab/0x1B Esc/可打印零本地语义——Ctrl-C 由子 feed 循环
//! Interrupt 臂〔交互态〕或 collect_fg 杀链〔前台态〕处理，两路径在子侧
//! 互斥立法；空行 Enter 照发 `\n`——子 bsh 空行仅重显 prompt）；子 stdout
//! 私有对端回流经 berry-termio `TermCore` 回显字节解释器（`\n` 切行、
//! `\b` 删尾、`\r` 丢弃、`ESC[2J` 清屏、`ESC[H` 等其它 finals 吞——覆盖集
//! = bsh 回显词汇表：纯文本＋`\n`＋BS-空格-BS 三连＋clear 7B＋`^C\n`＋
//! PROMPT 重显，逐臂核实封闭）进行环（容量按内容带的高算），滚动 = 行环
//! 推进 + 变化行 set_text 重排。编辑语义单源 = 子 bsh editor——Tab 补全后 Enter 提交
//! 本地旧值、clear 环显示错叠、prompt 不接续、历史显示缺失四族双编辑器
//! 失步降解面同根一次收口。每键一往返的通道延迟诚实文档化（本机异步
//! 消息，子输出即醒即收——显示变更的醒源全在子回显，键自身不 wake）。
//!
//! **链形态** = settings 镜像（musl std + berry-libc shim + CRT0 链接种子
//! + berry-ld 链）：wm 门控 → WM_GETINFO 几何 → UiMain Box::leak +
//! set_text_metrics → 建树 → 帧循环（渲染-SUBMIT-FRAME_CALLBACK-RELEASE
//! 严格内联串行 + vote 变化才发 + wait_many 稳态；FRAME_CALLBACK 的应答落在
//! 显示服务的下一拍面板节拍，等它期间键路与子输出照常收割、不出新帧——在途
//! ≤1 帧的背压不变，拍内到的键并进下一帧）→ **首帧呈现之后**才拉
//! 持久子 bsh：用户面应用的启动闸只有建窗——窗先上屏，子拉不起时错误行进
//! 终端、窗保留（模块头注件 3）。**wm 门控走 [`wm_present_h`]**（files 先例非
//! settings 的 wm_cli_h——本 app 与 files 同为 fs+ui 礼物布局
//! `[rootfs, fs, wm, input]`，wm 落 GIFT_H[4]；wm_cli_h 的 GIFT_H[0] 位
//! 对 wants_fs 程序承载 rootfs VMO，禁抄）。
//!
//! **键盘面**：appshell pump.rs 的 HostHooks::on_key 同签名消费面
//! `(&mut self, ui, code, ts_ns)`——本 crate 不依赖 berry-appshell（settings
//! 镜像自持帧循环，稳态 wait_many 需第三路子 stdout，pump 的 n≤2 等待面
//! 放不下），DEV_KEYBOARD 帧分流点内联（pump.rs :346 同形）；键帧消费 =
//! 单字节透传子 stdin（哑终端——无编辑分支）。
//!
//! **终端四件**：
//! 1. 渲染：app 掌整帧底色（黑底 CLEAR_BG——settings 同位先例）；页 =
//!    Pad（四向边距：大档 32、紧凑档 16）→ Col（顶起左起）→ 可见行数个
//!    Text 节点（每行 ≤ 64B = berry-ui TEXT_INLINE 现行值）。**行数按内容
//!    带的高算**：可见行数 = (视口高 − 上下边距) / 行高，行环容量 = 可见
//!    行数 − 1（满环恰占满视口）；视图行自视口顶起排——输入行（尾段末块 +
//!    自绘光标，INPUT_FG；a11y ROLE_TEXT 登记随行下标走）紧跟最后一行历史、
//!    随输出下移，满环后停在末行。节点预算 ≤ TERM_ROWS_MAX+1 + chrome ≪
//!    MAX_NODES=512。滚动 = 行环推进后对变化行 set_text 重排（本表 drawn
//!    副本去重——同文跳过零冗余脏帧）；**文字变了的行带先清底再重画**
//!    （berry-termio `FramePlan` 纯面定范围）——行是透明底 Text、页无底色
//!    节点，Load 不清底的增量帧会把被换掉的旧行形留在新行形下面；可见行
//!    全变的那一帧整帧清底。**软换行**：完成行超 64B 按 64B 切多物理行入环；
//!    尾段缓冲 TAIL_MAX=320（prompt 5B + bsh 行帽 256B 全容——两者即
//!    bsh editor.rs 的 `PROMPT` 与 `LINE_CAP`，改任一侧须对拍 TAIL_MAX；
//!    输入行不再截 64B）；可见历史随尾段块数 K 收缩（环满时顶掉最老行保
//!    尾段可见）。
//! 2. 尾段字节解释器（T2/T3 纯面 = berry-termio `TermCore`，T7）：行环/
//!    尾段/feed 解释器/软换行/视图计算全在纯 crate（host 单测护栏）；
//!    本文件只持 drawn 渲染副本与通道/进程 IO 胶水（ui.wake /
//!    child_probe / wait_many / terminate / reap 调用留本文件——分诊
//!    决策与键路背压状态机在 berry-termio `triage` 纯面，只产决策不触
//!    IO，两 crate 头注互指）。TEXT_INLINE/MAX_NODES 零触碰。
//! 3. 持久子 bsh + 自动 respawn：首帧呈现后 spawn 一次（`--no-selftest` 跳
//!    自验链直进交互循环——term_selftest 铁律：不带旗 = TCG 分钟级自验 +
//!    term 链无界递归）；boot 拉子失败 = `bsh spawn failed: <原因>` 行进
//!    终端 + Dead 态自动 respawn，**不退出**——持久子给出的第一个 prompt 就是
//!    管道端到端自证，启动期不再另跑一次性自检子；stdin = `stdin_handle`
//!    通道端直传（feeder 模型
//!    反面——本 app 长命持续发键，非一次性泵尽；端被 env send take，
//!    本表留对端 in_s 发送）；stdout = 私有对端；stack_pages=16（svcmgr
//!    拉起 bsh 现值先例）；extra_gifts = rootfs/fs 双 dup（fs_gifts——
//!    term_selftest 同参）。**键路满队非死信号**（2026-11-20 分诊刀——
//!    EBUSY 从死判面除名）：child_probe 单发非阻塞三态（Sent/Full/
//!    LinkErr），满队转本地保序 FIFO（triage `Backlog`——KEYPEND_CAP=
//!    256B，溢出丢新键计数；pending 非空时新键不探测直接入缓冲，键字节
//!    通道＋本地缓冲跨段全程 FIFO），帧循环顶排空步＋稳态 in_s WRITABLE
//!    背压臂（子腾位即醒续发——键路/排空路零同步阻塞零带帽等待）。子
//!    退出四入口（L1 stdout 零长 EOF〔配合性真死权威〕＞L2 hp
//!    TERMINATED 死讯臂〔非配合死唯一权威窗——稳态第 5 臂子活期恒挂，
//!    terminate 杀/G1.5 击杀的 EOF 缺口面全时覆盖〕＞L3 stdout 非
//!    EAGAIN 错与键路非 BUSY 错〔通道坏近不可达——死询打标后收口〕）全
//!    收敛收口漏斗单路（triage 收敛表）：排空 out_s 残留 → 行环加一行
//!    `berry-term: bsh exited` + pending 键陪葬计数行（`dropped N keys`）
//!    → 记死亡时点；**Dead 态 2s 冷却后自动
//!    respawn**（成功打 `berry-term: respawn`；失败打诊断行续 2s 退避
//!    不杀页面；respawn 到期点并入稳态 deadline）；**respawn 收口门**——
//!    自动路与熔断 Enter 手动路前置 `child.proc.is_none()`（同步漏斗下
//!    恒真的结构断言——双活 bsh 共享 fs 通道禁例结构性不可达）；漏斗
//!    **无条件 terminate(130) 先行**（0 已杀/-37
//!    已退皆死证幂等）→ reap 瞬回（Err = 有界泄漏＋熔断停自动 respawn，
//!    Enter 手动路保留）；子存活 <2s 即死记一
//!    击（自然寿命死亡清零陈账），**三击熔断**——停自动重启、打
//!    `berry-term: respawn circuit broken (enter to restart)` 常驻行，
//!    Enter 手动重启并清零计数（熔断恢复路径）。归属：bsh 是 berry-term
//!    的内部实现资源（try_spawn_child 内部建制、Child 句柄自洽），其生死
//!    管理归 berry-term 自身；svcmgr app_supervise 监督的是 app 进程
//!    本体的崩溃重启——两层监督对象不同，不翻「app 监督归 svcmgr」裁决。
//!
//! **稳态 wait_many 至多 5 路**（2026-11-20 分诊刀 3→5 扩展）：帧回调
//! hw + 输入 hi（条件）+ 子 stdout out_s（条件）+ in_s WRITABLE（条件
//! 背压臂——pending 非空时子腾位即醒续发）+ hp TERMINATED（条件死讯臂
//! ——子活期恒挂，非配合死即醒即收；bsh collect_fg 三臂先例同构）；
//! deadline = min(next_wakeup, IDLE 帽, respawn 到期点〔待重启死亡在席
//! 时〕, 忙段提示点〔hint 未出行时〕）。
//!
//! **输出面**：manifest console=false → stdout 走 svcmgr 私有对（drain 归
//! app_supervise）；诊断行一律经 [`diagln!`]（整行拼进栈缓冲再一次写出——
//! `eprintln!` 逐片段写，片段落在没装进来的页上时内核缺叶即拒、std 即
//! panic），不构成串口标记。
//! 首帧呈现回执打一行 `berry-term: first frame`。
//!
//! **v1 降解面**：每键一通道往返（哑终端固有——子回显即醒即收，无本地
//! 即时反馈）；**满队溢出丢新键**（本地 FIFO 帽 256B——丢新不丢旧保
//! FIFO 序，`dropped N keys` 行计数可见）与**子死弃 pending 键**（半行
//! 命令不重投新子——误执行面；同 dropped 行计数可见；已进通道 ≤8 键
//! berry-term 侧不可数——诚实边界）；忙段提示一次性（子忙不读持续 5s
//! 打 `child busy, N keys buffered`——哑终端无本地回显，忙期屏静默需
//! 解释；排空毕复位，再忙段再提示）；prompt 接续自然成立（子 prompt
//! 与回显输入同驻尾段，输入
//! 行 = 尾段末块 + 光标——「输入行独立成行＋Enter 回流自证」旧观感已随
//! 哑终端化退役）；`\r`/UTF-8 多字节序列不 special-case（域外字节渲染
//! 等宽缺省空格面）；ESC 序列词汇表外一律吞（通用 ANSI 屏模型已砍单）；
//! 尾段满 320B 丢后续字节（输入行回显上限 261B＝bsh editor.rs 的
//! `PROMPT` 5B + `LINE_CAP` 256B，但 Tab 多候选列示的单行平铺与超长
//! 输出行可超 320B——溢出可达，降级为该行尾段显示截断，下个换行恢复，
//! berry-termio 头注同口径）；无指针交互（纯键盘页——pointer 帧照 push
//! 进引擎，无命中目标零效果）。

use berry_exec::{channel_pair, cpio_find, spawn_rootfs_elf, ChildHandles, SpawnSpec};
use berry_gfx::cmd::{Color, CommandEncoder, GlyphPos, Rect as GfxRect};
use berry_gfx::color::{TextureDesc, TextureFormat};
use berry_gfx::font::FontSize;
use berry_gfx::pass::{LoadOp, PassDescriptor, StoreOp};
use berry_gfx::queue::Queue;
use berry_appwin::{AppWin, Poll, WinErr};
use berry_guiproto as gp;
use berry_libc::io::{fs_h, input_h, rootfs_h, self_vmar_h, wm_present_h};
use berry_sys::{
    berry_channel_recv, berry_channel_send, berry_clock_read, berry_handle_close,
    berry_handle_duplicate, berry_object_wait_many, berry_object_wait_one, berry_thread_sleep,
    berry_process_terminate, berry_vmar_map, berry_vmo_commit, berry_vmo_create, Handle,
    BERRY_ERR_AGAIN, BERRY_ERR_BUSY, BERRY_ERR_TIMEDOUT, CLOCK_MONOTONIC, RIGHT_READ,
    RIGHT_DUPLICATE, RIGHT_RECV, RIGHT_SEND, RIGHT_TRANSFER, RIGHT_WRITE, SIGNAL_READABLE,
    SIGNAL_TERMINATED, SIGNAL_WRITABLE,
};
use berry_termio::triage::{Backlog, DeathEntry, DeathVerdict, Liveness, SendFeed};
use berry_termio::{FramePlan, TermCore, LINE_MAX, TERM_ROWS_MAX, TERM_ROWS_MIN};
use berry_ui::desc::{ColProps, PadProps, TextProps, TextStyle};
use berry_ui::hit::PtrEvent;
use berry_ui::layout::CrossAlign;
use berry_ui::{
    NodeId, ProportionalTextMetrics, Props, TextBuf, UiError, UiMain, ViewKind, ViewSpec,
    ROLE_TEXT,
};

// 链接种子（settings/berry-launcher 同款）：rlib/LTO 按需保留——无引用
// 则 berry-libc 的 crt0（含 `_start`）不进链接；`#[used]` 防死码消除。
#[used]
static CRT0_SEED: unsafe extern "C" fn() = berry_libc::berry_crt0_anchor;

/// RPC 收侧 READABLE 帽（settings 同值 300s：首 RPC 距 boot 稳态可远）。
const RPC_CAP_NS: u64 = 300 * 1_000_000_000;

/// 帧缓冲映射 VA（settings/berry-launcher frameloop 同位）。
const FRAME_VA: usize = 0x5100_0000;

/// 默认 vsync 周期（60Hz；S2 食谱默认，settings 同值）。
const VSYNC_NS: u64 = 16_666_666;

/// IDLE 稳态等待帽（S1 判词：Idle 相撤定时器 → 10s 周期兜底醒）。
const IDLE_CAP_NS: u64 = 10 * 1_000_000_000;

/// present 域 1B ST_BUSY 拒答重试总帽（settings / berry-appshell pump.rs 同值）：wmd presarb
/// 对他客户端事务在途的 SUBMIT/RELEASE 快答 ST_BUSY（属主租约 5 s 内让位），帽 8 s 大于
/// 租约——到帽前属主事务必已收口或被租约抢占；到帽才 fail（真死链面）。
const BUSY_RETRY_CAP_NS: u64 = 8 * 1_000_000_000;

/// ST_BUSY 步进重试步进（100 ms——步进睡让出 CPU，醒即重发）。
const BUSY_RETRY_STEP_NS: u64 = 100 * 1_000_000;

/// glyph scratch 容量（堆置——paint 对超容 run 截断尾字形、排不进 scratch 的
/// 行整行不出字）：按「每一可见行都写满 64 字」的上界开——(TERM_ROWS_MAX+1)
/// × LINE_MAX；可见行数按内容带的高算（竖屏 50 行、紧凑档横屏 30 行），不足
/// 此上界的 scratch 会让排不进的行整行空白、输入行（末行）不可见。
const SCRATCH_GLYPHS: usize = (TERM_ROWS_MAX + 1) * LINE_MAX;

/// 终端整帧清屏底色（黑底——settings CLEAR_BG 同位先例的终端档）。
const CLEAR_BG: (u8, u8, u8) = (0x00, 0x00, 0x00);

// 行环容量界/单行字节帽单源 = berry-termio（TERM_ROWS_MIN..=TERM_ROWS_MAX；
// LINE_MAX=64 = berry-ui `TEXT_INLINE` 现行值，TextBuf loud 拒面；另
// TAIL_MAX=320 尾段帽）——显示核纯面与本表消费同源，不两套。

/// input_arm 的 EBUSY 等待帽（输入面装配等待）：本帽属输入面既有豁免等待
///（G5 豁免清单），如再现冻结归输入面刀。
const INPUT_ARM_CAP_NS: u64 = 10 * 1_000_000_000;

/// 子 bsh 栈页数（term_selftest 先例值：svcmgr 拉起 bsh 现值 16 页——
/// musl std 大程序口径）。
const CHILD_STACK_PAGES: u64 = 16;

/// 子死自动 respawn 冷却（T5：Dead 态 2s 后自动重启；respawn 失败同值
/// 续退避——pending 重臂不杀页面）。
const RESPAWN_COOLDOWN_NS: u64 = 2 * 1_000_000_000;

/// 子「存活 <2s 即死」判定窗（T5：快速死亡记一击——三击熔断的击数口径）。
const CHILD_MIN_LIFE_NS: u64 = 2 * 1_000_000_000;

/// 熔断击数（T5：三击——停自动重启，Enter 手动恢复）。
const RESPAWN_BREAK_STRIKES: u32 = 3;

/// 行环文本前景（近白微绿；对 CLEAR_BG 高对比）。
const ROW_FG: Color = Color { r: 0xD8, g: 0xE6, b: 0xDA };
/// 输入行前景（终端绿；与行环文本视觉分档）。
const INPUT_FG: Color = Color { r: 0x5E, g: 0xE8, b: 0x7A };
/// 自绘光标字符（下划线——经典终端形；0x7f/块字符在字形域外）。
const CURSOR: u8 = b'_';

/// 诊断行内容帽（字节，不含换行）：svcmgr 在应用失败时把 stderr 末 4 行各加
/// `app TERMINAL: `（14 字节）前缀后**一次** `channel_send` 发出，通道上限
/// 256 字节——4 × (14 + 45 + 1) = 240。本进程每一行诊断（含 panic）都钉在
/// 此帽内（超长截尾），任一四行尾部转储都不会越过上限把 init 杀掉。
const DIAG_CONTENT_MAX: usize = 45;
/// 诊断行上限（内容帽 + 换行；整行拼进栈缓冲——诊断面不是数据面）。
const DIAG_LINE_MAX: usize = DIAG_CONTENT_MAX + 1;
/// 尾部转储字节预算（编译期钉）：svcmgr 对 `app TERMINAL: `（13 字节）前缀
/// 的四行尾部一次 channel_send，上限 256——四行各按内容帽满载也不越 240。
const _: () = assert!(4 * (b"app TERMINAL: ".len() + DIAG_CONTENT_MAX + 1) <= 240);

/// 诊断行的栈缓冲写入器（[`diagln!`] 的拼装面；写到内容帽即止）。
struct LineBuf {
    buf: [u8; DIAG_LINE_MAX],
    len: usize,
}

impl core::fmt::Write for LineBuf {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let b = s.as_bytes();
        let take = b.len().min(DIAG_CONTENT_MAX.saturating_sub(self.len));
        self.buf[self.len..self.len + take].copy_from_slice(&b[..take]);
        self.len += take;
        Ok(())
    }
}

/// 诊断行：整行先拼进栈缓冲，再**一次** `write_all` 到 stderr。不用
/// `eprintln!`：它按格式片段逐段 `write`，每段是一次内核 `copy_from_user`
/// 读调用方的缓冲；片段若是本进程还没碰过的 `.rodata` 页上的字面量
/// （demand 装载），内核缺叶即拒（`-EFAULT`），std 对 stderr 写失败直接
/// panic（本 crate `panic = "abort"`——进程以 134 退出）。格式片段由本进程
/// 自己拷进栈（用户态读自己缺页即供给），交给内核读的只有栈缓冲。
fn diag(args: core::fmt::Arguments<'_>) {
    let mut lb = LineBuf { buf: [0u8; DIAG_LINE_MAX], len: 0 };
    let _ = core::fmt::write(&mut lb, args);
    if lb.len < lb.buf.len() {
        lb.buf[lb.len] = b'\n';
        lb.len += 1;
    }
    let _ = std::io::Write::write_all(&mut std::io::stderr(), &lb.buf[..lb.len]);
}

/// 诊断行宏（[`diag`] 的 `format_args!` 入口——用法同 `eprintln!`）。
macro_rules! diagln {
    ($($arg:tt)*) => { diag(format_args!($($arg)*)) };
}

/// 诊断 + 非零退出收口（settings `fail` 同形——app 常驻不被 reap；崩溃监督
/// 归 svcmgr app_supervise 域，本进程不自救）。
fn fail(what: &str) -> ! {
    diagln!("berry-term: {what}");
    // 非零退出（不 park）：svcmgr 收到非零码才打 `eco: app <ID> exit code`——失败在
    // 生产串口上可见，槽位随 reap 释放，已建的窗随 DETACH 对账销掉（契约 C4/C7）。
    berry_appwin::exit(berry_appwin::EXIT_FAIL)
}

/// now = clock_read；失败按 0 → deadline 即刻到期 = fail-fast（settings
/// `now` 同口径）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        return 0;
    }
    t
}

/// 即关（RELEASE 归还别名——关失败 = handle 表泄漏，FAIL loud）。
fn close_h(h: Handle) {
    if berry_handle_close(h) != 0 {
        fail("handle close");
    }
}

/// 严格串行 RPC **发送半程**（settings `rpc_send` 同形）：-EBUSY → 阻塞等
/// WRITABLE（帽重臂，雷 2 纪律不自旋）；send 原子性——EBUSY/错码时随行
/// handle 零迁移。**send 即 take**。
fn rpc_send(ch: Handle, req: &[u8], attach: &[Handle]) {
    let (hptr, hn) = if attach.is_empty() {
        (core::ptr::null(), 0)
    } else {
        (attach.as_ptr(), attach.len())
    };
    let mut deadline = 0u64;
    loop {
        let s = berry_channel_send(ch, req.as_ptr(), req.len(), hptr, hn);
        if s == 0 {
            return;
        }
        if s != BERRY_ERR_BUSY {
            fail(&format!("rpc send err={s}"));
        }
        if deadline == 0 {
            deadline = now() + RPC_CAP_NS;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ch, SIGNAL_WRITABLE, deadline, &mut obs) != 0 {
            fail("rpc send wait timeout");
        }
        deadline = 0; // 重臂（命中后仍满则续等——公平排队）
    }
}

/// 严格串行 RPC **收侧半程**（settings `rpc_recv` 同形）。
fn rpc_recv(ch: Handle, rep: &mut [u8; 256], rhs: &mut [Handle; 8]) -> (usize, usize) {
    loop {
        let mut nb = rep.len();
        let mut nh = rhs.len();
        let s = berry_channel_recv(ch, rep.as_mut_ptr(), &mut nb, rhs.as_mut_ptr(), &mut nh);
        if s == 0 {
            if nb == 0 {
                fail("rpc empty reply");
            }
            return (nb, nh);
        }
        if s != BERRY_ERR_AGAIN {
            fail(&format!("rpc recv err={s}"));
        }
        let mut obs = 0u64;
        if berry_object_wait_one(ch, SIGNAL_READABLE, now() + RPC_CAP_NS, &mut obs) != 0 {
            fail("rpc reply timeout");
        }
    }
}

/// 严格串行 RPC 单趟（settings `rpc` 同形）。
fn rpc(
    ch: Handle,
    req: &[u8],
    attach: &[Handle],
    rep: &mut [u8; 256],
    rhs: &mut [Handle; 8],
) -> (usize, usize) {
    rpc_send(ch, req, attach);
    rpc_recv(ch, rep, rhs)
}

// —— 建树小件（settings 同形）——

/// Text 叶 spec 模板（超 `TEXT_INLINE`=64B loud Err——行环内容已按帽截）。
fn text_tp(text: &[u8], fg: Color, scale: FontSize) -> Result<ViewSpec, UiError> {
    let tp = TextProps {
        style: TextStyle { fg, bg: None, scale, px_size: 0 },
        text: TextBuf::new(text)?,
    };
    Ok(ViewSpec { kind: ViewKind::Text, key: 0, props: Props::Text(tp) })
}

/// 终端页几何（按档位与视口算）：边距、字号、可见行数（含输入行）。
#[derive(Clone, Copy)]
struct TermGeom {
    /// 四向边距（像素）。
    pad: u32,
    /// 字号档。
    scale: FontSize,
    /// 可见行数（含输入行；行环容量 = 本值 − 1）。
    rows: usize,
}

/// 页几何：字号按档位取（大档 S16x32、紧凑档 S8x16）；边距大档 32（64 字 ×
/// 16 = 1024 恰容于 1088 − 2×32 的内容宽）、紧凑档 16；**行数按内容带的高
/// 算**——可见行数 = (视口高 − 上下边距) / 行高，夹在 berry-termio 的行环容量
/// 界内（下界 +1、上界 +1）。视口极矮时行数取下界（页底溢出不画）。
fn term_geom(big: bool, vp_w: u32, vp_h: u32) -> TermGeom {
    // 宽不进档就降档：LINE_MAX 列 × 字宽 + 两侧边距必须 ≤ 视口宽（berry-ui v1
    // 的 Pad 不裁子节点，溢出可见——右边距全黑的性质随之失效）。大档 1024 + 64
    // = 1088 恰容于 1088 宽；放不下即取紧凑档（512 + 32 = 544）。
    let fits = |scale: FontSize, pad: u32| {
        LINE_MAX as u32 * scale.cell_w() as u32 + 2 * pad <= vp_w
    };
    let big = big && fits(FontSize::S16x32, 32);
    let scale = if big { FontSize::S16x32 } else { FontSize::S8x16 };
    let pad = if big { 32 } else { 16 };
    let fit = vp_h.saturating_sub(2 * pad) / scale.cell_h() as u32;
    TermGeom { pad, scale, rows: (fit as usize).clamp(TERM_ROWS_MIN + 1, TERM_ROWS_MAX + 1) }
}

/// 终端页运行期句柄（建树一次落定；帧循环只 set_text 换行 + 消费事件）。
struct Page {
    /// 可见行数的 Text 节点（row 0 = 视口顶行；输入行是其中随行环推进而下
    /// 移的那一行，见 [`Term::sync`]）。
    rows: Vec<NodeId>,
    /// a11y 登记在册的输入行下标（None = 尚未登记）。
    input_row: Option<usize>,
    /// 页几何（行带矩形的算料）。
    geom: TermGeom,
}

impl Page {
    /// 第 `first..=last` 行的行带（窗内坐标；整行宽 = LINE_MAX 列 × 字宽）——
    /// 变化行清底与重画的写区。左上角取自首行节点自己的界：应用铺到边之后界面库的根
    /// 让开安全区，首行的窗内纵坐标是顶部安全区加页边距，不再等于页边距；按边距算会把
    /// 写区整条抬高一个状态栏的高（2026-12-03 上机实抓：行带帧写不到真行，输出只剩零星几行）。
    /// 行节点取不到界（已摘）返 `None`，调用方退回引擎的增量帧。
    fn row_band(&self, ui: &UiMain, first: usize, last: usize) -> Option<GfxRect> {
        let (cw, ch) = (self.geom.scale.cell_w(), self.geom.scale.cell_h());
        let top = ui.bounds(self.rows[first]).ok()?;
        Some(GfxRect::new(
            top.x,
            top.y,
            (LINE_MAX * cw) as i32,
            ((last - first + 1) * ch) as i32,
        ))
    }
}

/// 建终端页树：Pad（四向边距）→ Col（顶起、左起、零行距——终端行贴行形态）
/// → 可见行数个空 Text（空 Text 内在 = 0×cell_h——行高恒 cell_h，空行不塌
/// 行）。档位由调用方按显示尺寸判（AppWin::big_tier，同 settings/files）。
/// Err = 文本域违例 → 调用方 fail 收口。
fn build(ui: &mut UiMain, big: bool) -> Result<(Page, TermGeom), UiError> {
    let (vp_w, vp_h) = ui.viewport();
    let g = term_geom(big, vp_w, vp_h);
    let root = ui.root();
    let pad = ui.add(
        root,
        ViewSpec { kind: ViewKind::Pad, key: 0, props: Props::Pad(PadProps { all: g.pad }) },
    )?;
    let col = ui.add(
        pad,
        ViewSpec {
            kind: ViewKind::Col,
            key: 0,
            props: Props::Col(ColProps { gap: 0, w: None, h: None, cross: CrossAlign::Start }),
        },
    )?;
    let mut rows = Vec::with_capacity(g.rows);
    for _ in 0..g.rows {
        rows.push(ui.add(col, text_tp(b"", ROW_FG, g.scale)?)?);
    }
    // a11y 只登输入行（行环内容高频换文——动态 churn 不占 A11Y_MAX=40 槽）；
    // 登记在 sync 里随输入行下标走。
    Ok((Page { rows, input_row: None, geom: g }, g))
}

/// 终端状态（显示核纯面 + 上帧渲染副本——core 归 berry-termio〔行环/
/// 尾段/回显字节解释器/软换行/视图计算，T7 host 单测护栏〕，drawn 归
/// 本表 UI 胶水）。
struct Term {
    /// 行环/尾段/feed 解释器/视图计算（哑终端显示核）。
    core: TermCore,
    /// 上帧渲染副本（可见行数——同文跳过 set_text，零冗余脏帧）。
    drawn: Vec<[u8; LINE_MAX]>,
    drawn_len: Vec<usize>,
}

impl Term {
    /// `vis_rows` = 页的可见行数（含输入行）；行环容量 = vis_rows − 1。
    fn with_rows(vis_rows: usize) -> Term {
        Term {
            core: TermCore::with_rows(vis_rows.saturating_sub(1)),
            drawn: vec![[0u8; LINE_MAX]; vis_rows],
            drawn_len: vec![0usize; vis_rows],
        }
    }

    /// 完成行入环（诊断行直入；软换行切块在纯面）。
    fn push_line(&mut self, bytes: &[u8]) {
        self.core.push_line(bytes);
    }

    /// 子输出喂流（回显字节解释器——`\n`/`\b`/`\r`/ESC 状态机全在纯面）。
    fn feed(&mut self, bytes: &[u8]) {
        self.core.feed(bytes);
    }

    /// 视图 → 树同步：第 vi 行（vi < 输入行下标）= [`TermCore::view_row`]（历史
    /// 行与尾段前块），输入行 = 尾段末块 + 自绘光标，其下各行清空；变化行
    /// set_text（drawn 副本去重），a11y 的输入行登记随下标走。返回这一帧的
    /// 重画范围 [`FramePlan`]（变了的首末行定；醒源在子回显路径，调用方据
    /// 此 wake）。行内容先拷本地再比对（view_row 借 self——与 drawn 写互斥，
    /// 借毕即放）。
    fn sync(&mut self, ui: &mut UiMain, page: &mut Page) -> FramePlan {
        let n_rows = page.rows.len();
        if n_rows == 0 {
            return FramePlan::None;
        }
        let mut first = None;
        let mut last = None;
        let input_idx = self.core.input_index().min(n_rows - 1);
        let mut tmp = [0u8; LINE_MAX];
        for vi in 0..n_rows {
            let n = if vi < input_idx {
                let b = self.core.view_row(vi);
                tmp[..b.len()].copy_from_slice(b);
                b.len()
            } else if vi == input_idx {
                // 输入行 = 尾段末块 + 自绘光标（哑终端：子 prompt 与回显输入
                // 同驻尾段——prompt 接续自然成立；末块 + 光标 ≤ 64B 恒成立
                // 〔K 构造律〕）。
                let blk = self.core.input_block();
                tmp[..blk.len()].copy_from_slice(blk);
                tmp[blk.len()] = CURSOR;
                blk.len() + 1
            } else {
                0
            };
            if tmp[..n] != self.drawn[vi][..self.drawn_len[vi]] {
                if let Err(e) = ui.set_text(page.rows[vi], &tmp[..n]) {
                    fail(&format!("row set_text err={e:?}"));
                }
                self.drawn[vi][..n].copy_from_slice(&tmp[..n]);
                self.drawn_len[vi] = n;
                first.get_or_insert(vi);
                last = Some(vi);
            }
        }
        if page.input_row != Some(input_idx) {
            // 输入行换位：旧输入行回到行环前景色、新输入行取输入行前景色（整行
            // 换色——set_props 连文字一起给，文字取刚同步完的副本）；a11y 登记
            // 随之下标走。
            let paint = |ui: &mut UiMain, row: usize, fg: Color| {
                let props = match text_tp(&self.drawn[row][..self.drawn_len[row]], fg, page.geom.scale) {
                    Ok(spec) => spec.props,
                    Err(e) => fail(&format!("input recolor err={e:?}")),
                };
                if let Err(e) = ui.set_props(page.rows[row], props) {
                    fail(&format!("input recolor err={e:?}"));
                }
            };
            if let Some(old) = page.input_row {
                ui.take_a11y(page.rows[old]);
                paint(ui, old, ROW_FG);
            }
            paint(ui, input_idx, INPUT_FG);
            if let Err(e) = ui.set_a11y(page.rows[input_idx], ROLE_TEXT, b"terminal input") {
                fail(&format!("input a11y err={e:?}"));
            }
            page.input_row = Some(input_idx);
        }
        FramePlan::from_dirty_rows(n_rows, first, last)
    }
}

/// fs 礼物双 dup（bsh `fs_gifts` 同参——term_selftest 装配形）：gift[2] =
/// rootfs VMO READ|TRANSFER|DUPLICATE dup、gift[3] = fs 通道 SEND|RECV|TRANSFER|
/// DUPLICATE dup。
/// spawn 成功则两 dup 随 env send 全被 take（零泄漏）；spawn Err 早退点全在
/// env send 前 = 未 take，调用方显式补关双 dup。None = fs 服务缺席或 dup
/// 失败。本 app 自身零 fs RPC 消费（rootfs VMO 直读 + 输入/wm 面）。
///
/// DUPLICATE 位（fs 私有应答通道刀，2026-11-30）：子 bsh 靠它把这两端再
/// 转授给它拉起的子程序（cp、wc 这类外部程序——bsh 的 `fs_gifts` 两枚都要
/// 再 dup）。此前这里不带这一位，终端里的外部程序一律没有文件端（libc 的
/// 文件操作全体回「没有这个文件」），只有 bsh 的内建命令读写得了文件。fs
/// 应答各走各的通道、写事务由 fsmgr 把关之后多个客户端并发是安全的，这
/// 一位补上（两枚都补——只补 fs 那一枚，rootfs 那一步照样 dup 不动）。
fn fs_gifts() -> Option<(Handle, Handle)> {
    let mut rootfs_dup = 0 as Handle;
    let mut fs_dup = 0 as Handle;
    // TRANSFER 保位：两 dup 随 env 块 channel_send 迁交子进程。
    if berry_handle_duplicate(
        rootfs_h(),
        RIGHT_READ | RIGHT_TRANSFER | RIGHT_DUPLICATE,
        &mut rootfs_dup,
    ) != 0
        || berry_handle_duplicate(
            fs_h(),
            RIGHT_SEND | RIGHT_RECV | RIGHT_TRANSFER | RIGHT_DUPLICATE,
            &mut fs_dup,
        ) != 0
    {
        let _ = berry_handle_close(rootfs_dup);
        let _ = berry_handle_close(fs_dup);
        return None;
    }
    Some((rootfs_dup, fs_dup))
}

/// 持久子 bsh 句柄（帧循环的通道面）。
struct Child {
    /// 子 stdin 通道本端（发送面：键字节透传；0 = 子死收口后——键走
    /// dead 分支静默丢弃/熔断 Enter 面）。
    in_s: Handle,
    /// 子 stdout 私有收端（帧循环第三等待路；0 = 子已死/面失效）。
    out_s: Handle,
    /// spawn 产物（子死收口漏斗 terminate 先行 → reap——Err = 有界泄漏
    /// ＋熔断；respawn 收口门 is_none() 结构断言的对面）。
    proc: Option<ChildHandles>,
    /// 子死标记（EOF/stdout 错/键路 LinkErr/死讯臂四入口收口漏斗置位
    /// ——幂等门面；置位即发送路静默丢弃）。
    dead: bool,
    /// 键路背压状态机（M2——本地保序 FIFO＋溢出丢新计数＋忙段追踪；
    /// respawn 整体替换自动清零——新会话不继承旧键，滞留键随旧子陪葬）。
    backlog: Backlog,
}

/// 持久子 bsh spawn（模块头注件 3；T5 抽 Result 变体——boot 首次 Err 仍
/// fail 收口〔main 调用方〕、respawn 路径 Err 打诊断行续退避不杀页面
///〔`try_respawn` 调用方〕）：stdin_handle 通道端直传（env send
/// take 迁交——子 STDIN_H recv 面；本表留对端 in_s）；stdout 私有对端
/// （spawn 内部 dup RIGHT_SEND 交付，原值 out_c 留本表即关——term_
/// selftest 收口同款）；`--no-selftest` + fs 双礼物 + stack 16 页。Err
/// 文案 = boot fail 面现行三态（bsh not found / fs gift dup failed /
/// bsh spawn failed）。
fn try_spawn_child() -> Result<Child, &'static str> {
    let full = b"bin/bsh";
    let Some((data_off, data_len)) = cpio_find(rootfs_h(), full) else {
        return Err("bsh not found");
    };
    let (rootfs_dup, fs_dup) = match fs_gifts() {
        Some(g) => g,
        None => return Err("fs gift dup failed"),
    };
    let (in_s, in_c) = channel_pair();
    let (out_s, out_c) = channel_pair();
    let args: [&[u8]; 1] = [b"--no-selftest"];
    let spec = SpawnSpec {
        name: full,
        data_off,
        data_len,
        stdout: out_c,
        stack_pages: CHILD_STACK_PAGES,
        stdin_feed: None,
        stdin_handle: Some(in_c), // 被 env send take（迁移语义——本表留 in_s）
        args: &args,
        extra_gifts: &[rootfs_dup, fs_dup],
        mmio_vmo: None,
        mmio_va: 0,
        intent: 0,
        force_eager: false,
        env: &[],
        boot_role: false,
    };
    let child = match spawn_rootfs_elf(rootfs_h(), &spec) {
        Ok(c) => c,
        Err(_) => {
            let _ = berry_handle_close(rootfs_dup);
            let _ = berry_handle_close(fs_dup);
            let _ = berry_handle_close(in_s);
            let _ = berry_handle_close(in_c); // Err 面 in_c 未被 take（显式补关）
            let _ = berry_handle_close(out_c);
            let _ = berry_handle_close(out_s);
            return Err("bsh spawn failed");
        }
    };
    // out_c 原值留本表（stdout 内部 dup 交付子表）——spawn 后即关；in_c
    // 已迁移（子表 STDIN_H），本表零副本。backlog 全零构造（const fn——
    // respawn 整体替换自动清零语义）。
    let _ = berry_handle_close(out_c);
    Ok(Child { in_s, out_s, proc: Some(child), dead: false, backlog: Backlog::new() })
}

/// 子监督态（T5：自动 respawn + 三击熔断——bsh 是 berry-term 的内部实现
/// 资源，生死管理归本 app；svcmgr app_supervise 监督 app 进程本体，两层
/// 监督对象不同）。
struct Super {
    /// 上次 spawn 时点（存活 <CHILD_MIN_LIFE_NS 即死记一击）。
    spawned_at: u64,
    /// 待重启死亡时点（None = 子活 / 熔断态；Some = 2s 冷却后自动
    /// respawn）。
    pending: Option<u64>,
    /// 快速死亡连击（≥RESPAWN_BREAK_STRIKES 熔断；自然寿命死亡清零）。
    strikes: u32,
    /// 熔断态（停自动重启；Enter 手动重启清零恢复）。
    broken: bool,
}

/// respawn 尝试（冷却到自动 / 熔断态 Enter 手动共用）：成功打
/// `berry-term: respawn` 诊断行、刷新 spawned_at、清 pending；失败打失败
/// 行、pending 重臂 now（2s 后再试——续退避不杀页面；手动路径熔断已先
/// 清，失败后回落自动退避节奏——pending 态 Enter 静默，键路只在熔断态
/// 响应 Enter，再试须待自动 respawn 或再熔断）。strikes/broken 不动——
/// 连击记账归 mark_child_dead（自动 respawn 成功不清零陈账，三击熔断
/// 语义才成立）；熔断恢复的清零归手动路径调用方。
fn try_respawn(term: &mut Term, sup: &mut Super) -> Option<Child> {
    match try_spawn_child() {
        Ok(c) => {
            term.push_line(b"berry-term: respawn");
            sup.spawned_at = now();
            sup.pending = None;
            Some(c)
        }
        Err(why) => {
            let msg = format!("berry-term: respawn failed: {why}");
            term.push_line(msg.as_bytes());
            sup.pending = Some(now());
            None
        }
    }
}

/// 子 stdin 单发非阻塞探测（M1——原 child_send 的非阻塞三态化，满队
/// 10s 帽死判环整体退役：单次 berry_channel_send，0 → [`SendFeed::Sent`]；
/// -EBUSY → [`SendFeed::Full`]（满队＝子忙不读的正常背压形态——转本地
/// FIFO，**非死信号**，EBUSY 从死判面彻底除名 G5）；其余非零 →
/// [`SendFeed::LinkErr`]（通道坏——L3 死分诊入口）。零等待零重臂——
/// 键路/排空路零带帽等待（帧循环零同步阻塞）；满队与链断分立成两变体
/// ＝编译期除掉「队列满视同链断」合流（病灶一的形态学除名）。
///
/// G5 自查豁免清单（本文件现存带帽 wait_one 全录——键路/排空路零带帽
/// 等待）：rpc_send / rpc_recv（RPC 面，帽重臂雷 2 纪律）、input_arm
///（输入面装配等待 INPUT_ARM_CAP_NS——既有面零行为改，如再现冻结归输
/// 入面刀）；FRAME_CALLBACK 应答等待环的 wait_many（帽 = RPC_CAP_NS，与 rpc_recv
/// 同面——期间照常收割键路与子输出）；child_link_dead 的 deadline=0 poll 非阻塞
/// 死询（打标面）。
fn child_probe(h: Handle, bytes: &[u8]) -> SendFeed {
    let s = berry_channel_send(h, bytes.as_ptr(), bytes.len(), core::ptr::null(), 0);
    if s == 0 {
        SendFeed::Sent
    } else if s == BERRY_ERR_BUSY {
        SendFeed::Full
    } else {
        SendFeed::LinkErr
    }
}

/// L3 键路死分诊（LinkErr——通道坏近不可达面，一旦出现＝监督契约破产
/// 且无恢复路）：deadline=0 poll hp TERMINATED 死询打标（非阻塞——仅
/// 诊断文本，Liveness 标不改变收敛）→ triage 纯面收敛表裁决 → 收口
/// 漏斗。终止重启是唯一有界恢复（裁决 5——四入口全 TerminateThenReap
/// 单路；「不杀健康子」令的边界是「不因满队/超时杀」，链破产面不在此
/// 列）。
fn child_link_dead(term: &mut Term, child: &mut Child, sup: &mut Super) {
    let mut obs = 0u64;
    let live = match child.proc.as_ref() {
        Some(proc) => {
            if berry_object_wait_one(proc.hp, SIGNAL_TERMINATED, 0, &mut obs) == 0 {
                Liveness::Terminated
            } else {
                Liveness::Alive
            }
        }
        // proc 不在席＝已收口（防御面——死证在先）。
        None => Liveness::Terminated,
    };
    let entry = DeathEntry::SendLinkErr(live);
    diagln!("berry-term: child stdin link err {entry:?}");
    match entry.converge() {
        DeathVerdict::TerminateThenReap => mark_child_dead(term, child, sup),
    }
}

/// 键路与子输出收割面（帧循环回环顶与在途帧的回调等待期两处共用）：输入通道端与
/// 在途 poll 态、子 stdout 收割窗。只做 IO 胶水——键路背压决策在 berry-termio
/// `triage` 纯面，显示解释在 `TermCore`，本结构不持显示状态。
struct Io {
    /// input 端（失效面置 0——纯键盘页续活降级）。
    hi: Handle,
    /// INPUT_POLL 在途。
    input_pending: bool,
    input_buf: [u8; gp::INPUT_REP_MAX],
    input_hs: [Handle; 8],
    /// 子 stdout 收割窗。
    out_msg: [u8; 256],
}

impl Io {
    /// 输入泵一步（settings 段④ 同形）：先收上一轮 INPUT_POLL 应答——键帧
    /// （DEV_KEYBOARD）分流透传子 stdin（appshell pump.rs 分流点同形——x = 翻译后
    /// 字节），指针帧 push 进引擎；再挂下一轮 poll。
    fn pump_input(
        &mut self,
        ui: &mut UiMain,
        term: &mut Term,
        child: &mut Child,
        sup: &mut Super,
        t_now: u64,
    ) {
        if self.hi != 0 && self.input_pending {
            let mut nb = self.input_buf.len();
            let mut nh = self.input_hs.len();
            let s = berry_channel_recv(
                self.hi,
                self.input_buf.as_mut_ptr(),
                &mut nb,
                self.input_hs.as_mut_ptr(),
                &mut nh,
            );
            if s == 0 {
                self.input_pending = false;
                for h in &self.input_hs[..nh] {
                    close_h(*h);
                }
                match gp::parse_input_events_rep(&self.input_buf[..nb]) {
                    Some(Ok(view)) => {
                        for i in 0..view.count() {
                            if let Some(ev) = view.event(i) {
                                if ev.device_id == gp::DEV_KEYBOARD {
                                    // 键帧：哑终端透传（T1）——任意字节一
                                    // 视同仁发子 stdin（0x03/0x08/0x0A/0x09/
                                    // 0x1B/可打印零本地语义；空行 Enter 照发
                                    // `\n`——子 bsh 空行仅重显 prompt；满队
                                    // 转本地 FIFO 异步背压——child_probe/
                                    // Backlog 契约，零同步等待）。显示变更
                                    // 的醒源全在子回显（out_s 即醒即收）——
                                    // 键自身不 wake。
                                    let b = ev.x as u8;
                                    if child.dead {
                                        // 熔断态 Enter = 手动重启（T5 恢复
                                        // 路径——清零计数后重试；失败回落
                                        // 自动退避节奏）；其余键静默丢弃。
                                        if sup.broken && b == b'\n' {
                                            sup.strikes = 0;
                                            sup.broken = false;
                                            // respawn 收口门（M5）：proc 在席
                                            // ＝收口漏斗未走完（同步漏斗下
                                            // 恒不可达防御面）——拒绝重生，
                                            // 双活 bsh 共享 fs 通道禁例结构
                                            // 性不可达。
                                            if child.proc.is_none() {
                                                if let Some(c) = try_respawn(term, sup) {
                                                    *child = c;
                                                }
                                            } else {
                                                diagln!(
                                                    "berry-term: respawn gate: proc present"
                                                );
                                            }
                                        }
                                    } else if child.backlog.pending_len() > 0 {
                                        // 保序不变式（G6）：pending 非空时新
                                        // 键不探测直接入缓冲——排空步为满队
                                        // 期唯一发送者，结构性无竞窗（on_key
                                        // 对非空 pending 忽略 feed 值不旁路）
                                        //；溢出丢新在此计数（dropped 行于
                                        // 忙段毕/子死时报账）。
                                        child.backlog.on_key(SendFeed::Full, b, t_now);
                                    } else {
                                        // 键路异步背压（M2）：Sent/Full 交
                                        // backlog.on_key 仲裁（首键入缓开忙
                                        // 段）；LinkErr 走 L3 死分诊（死询
                                        // 打标→收敛表→收口漏斗）。
                                        match child_probe(child.in_s, &[b]) {
                                            SendFeed::LinkErr => {
                                                child_link_dead(term, child, sup);
                                            }
                                            feed => {
                                                child.backlog.on_key(feed, b, t_now);
                                            }
                                        }
                                    }
                                    continue;
                                }
                                // 指针帧：无命中目标的预留面（settings 同形）。
                                let pe = PtrEvent::from_wire(
                                    ev.phase,
                                    ev.pointer_id,
                                    ev.x,
                                    ev.y,
                                    ev.timestamp_ns,
                                    ev.buttons,
                                    ev.pressure,
                                );
                                if let Err(e) = ui.push_pointer(pe) {
                                    diagln!("berry-term: input push err={e:?}");
                                }
                            }
                        }
                    }
                    Some(Err(gp::ST_EAGAIN)) => {} // 无事件常态
                    Some(Err(st)) => diagln!("berry-term: input poll st={st}"),
                    None => diagln!("berry-term: input poll rep bad len={nb}"),
                }
            } else if s != BERRY_ERR_AGAIN {
                diagln!("berry-term: input recv err={s}");
                self.hi = 0;
                self.input_pending = false;
            }
        }
        if self.hi != 0 && !self.input_pending {
            if input_arm(self.hi) {
                self.input_pending = true;
            } else {
                // 输入面失效（arm 失败）——置 0 永久降级（页面常驻义务不受
                // 输入面拖累；settings 同形）。
                self.hi = 0;
            }
        }
    }

    /// 子 stdout 收割（wait_many 命中 READABLE 或兜底醒后）：排空队列，喂行环。
    /// EOF（零长消息）= 子退出。
    fn drain_out(&mut self, term: &mut Term, child: &mut Child, sup: &mut Super) {
        if child.out_s == 0 {
            return;
        }
        loop {
            let mut nb = self.out_msg.len();
            let mut nh = 0usize;
            let s = berry_channel_recv(
                child.out_s,
                self.out_msg.as_mut_ptr(),
                &mut nb,
                core::ptr::null_mut(),
                &mut nh,
            );
            if s == 0 {
                if nb == 0 {
                    // EOF：子退出（libc send_stdout_eof 收口约定）。
                    mark_child_dead(term, child, sup);
                    break;
                }
                term.feed(&self.out_msg[..nb]);
                continue; // 排空（队列深 8×256B——一次醒全收）
            }
            if s != BERRY_ERR_AGAIN {
                diagln!("berry-term: child stdout err={s}");
                mark_child_dead(term, child, sup);
                break;
            }
            break; // EAGAIN = 排空毕
        }
    }
}

fn main() {
    // —— panic 也只写一行：std 缺省钩子往 stderr 写三行长文案，任一行都超
    //    诊断行内容帽、三行合计越过 svcmgr 尾部转储的 256 字节通道上限；本
    //    crate panic=abort，钩子先于 abort 跑，经 diagln! 写一行有帽诊断。
    std::panic::set_hook(Box::new(|info| {
        let msg = match info.payload().downcast_ref::<&str>() {
            Some(s) => *s,
            None => match info.payload().downcast_ref::<String>() {
                Some(s) => s.as_str(),
                None => "?",
            },
        };
        let (file, line) = match info.location() {
            Some(l) => (l.file().rsplit('/').next().unwrap_or("?"), l.line()),
            None => ("?", 0),
        };
        diagln!("berry-term: panic {file}:{line} {msg}");
    }));

    // —— 降级门：wm 客户端端未交付 → 一行诊断 + 非零退出（files 同形
    //    ——wants_fs GUI app 的 wm 礼物落 extras[2]，wm_present_h 同槽
    //    访问器；窗口义务语义不折衷成 exit(0) 秒退）。
    let hw = wm_present_h();
    if hw == 0 {
        fail("wm absent (no gui gift)");
    }

    // —— WM_GETINFO 一次握手（几何真值源；parse 失败 = 诊断 + 非零退出）。
    let mut req = [0u8; 256];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let m = gp::encode_wm_getinfo_req(&mut req);
    let (n, _) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
    let info = match gp::parse_wm_getinfo_rep(&rep[..n]) {
        Some(i) => i,
        None => fail(&format!("wm getinfo rep bad st={}", rep[0])),
    };
    diagln!(
        "berry-term: wm v={} {}x{} input={} fs={}",
        info.version_wm,
        info.disp_w,
        info.disp_h,
        input_h(),
        if fs_h() == 0 { 0 } else { 1 }
    );

    // —— 建窗（契约 C1「窗即应用」，系统栏与安全区契约）：APP 层铺到边——有效矩形 = 整屏，
    //    页面底色铺到状态栏与导航带背后，内容按系统下发的安全区内缩（下方交给界面库）。
    //    本应用不硬编码带像素；帧缓冲保持整屏尺寸与整屏坐标系。之后每帧 SUBMIT 以 wid 作
    //    surface_id。失败 = 诊断行 + 非零退出（svcmgr 打 `eco: app <ID> exit code`）。
    // 整帧黑底：两条系统带下都用浅墨（位域映射单源在 AppWin::bar_ink_bits）。
    let ink = AppWin::bar_ink_bits(true);
    let win = match AppWin::create_edge_to_edge(hw, info.disp_w, info.disp_h, now(), rpc, ink) {
        Ok(w) => w,
        Err(e) => match e {
            WinErr::Create(st) => fail(&format!("{} st={st}", e.as_str())),
            _ => fail(e.as_str()),
        },
    };
    {
        let (ex, ey, ew, eh) = win.eff();
        diagln!("berry-term: window wid={} eff={}x{}+{}+{}", win.wid(), ew, eh, ex, ey);
    }

    // —— UI arena 堆置（settings 同形：UiMain 构造中间体 ~29KB 落栈——
    //    stack_pages=64 前提；Box::leak = 常驻面无回收语义）。
    // 视口 = 窗的有效矩形（裁决 S4：应用在有效矩形里排版与命中，指针坐标是窗内坐标）。
    let (vw, vh) = win.viewport();
    let ui: &'static mut UiMain =
        Box::leak(Box::new(UiMain::new(vw, vh)));
    // 系统栏与安全区契约（2026-12-03）：铺到边建窗，系统下发的四边安全区交给界面库——根的子
    // 默认让开安全区（页面排在状态栏之下、导航带之上），页面底色经整帧清屏铺到两条带背后。
    // 本应用不硬编码带像素；帧缓冲保持整屏尺寸与整屏坐标系。
    let ins = win.insets();
    ui.set_insets(berry_ui::Insets {
        top: ins.status_top as u32,
        right: ins.cutout_right as u32,
        bottom: ins.nav_bottom as u32,
        left: ins.cutout_left as u32,
    });
    static TEXT_METRICS: ProportionalTextMetrics = ProportionalTextMetrics;
    ui.set_text_metrics(&TEXT_METRICS);
    // 手指闲散按显示档位取（视口是内容带，不拿它判档）：大档 24 像素、紧凑档 8 像素。
    ui.set_drag_slop_px(berry_ui::drag_slop_px_for(win.big_tier()));
    // 圆角系数属于全局界面样式，取窗口管理器下发的那一份（主题圆角的唯一出口）。
    ui.set_radius_scale(win.style().radius_permille);

    // —— 建树（可见行数个空行占位；首帧黑底空屏）。行数按内容带的高算。
    let (page, g) = match build(ui, win.big_tier()) {
        Ok(p) => p,
        Err(e) => fail(&format!("page build err={e:?}")),
    };
    diagln!(
        "berry-term: page rows={} cell={}x{} pad={}",
        g.rows,
        g.scale.cell_w(),
        g.scale.cell_h(),
        g.pad
    );

    // —— 帧循环（常驻义务——永不返回）。持久子 bsh 在首帧呈现之后才拉
    //    （模块头注件 3）：窗先上屏，子拉不起时错误行进终端、窗保留。
    run(hw, input_h(), ui, win, page);
}

/// 帧循环 + 输入 + 子 stdout 收割（settings `run` 的五路扩展形：wait
/// many 至多 5 路 [hw, hi, (out_s), (in_s 背压臂), (hp 死讯臂)]；渲染/
/// SUBMIT/回调/RELEASE/vote 全照 settings 食谱）。键帧（DEV_KEYBOARD）
/// 整帧字节经 child_probe/Backlog 异步背压透传子 bsh stdin（哑终端化
/// T1——本地编辑器已退役，pump.rs 分流点同形；满队转本地 FIFO 不判
/// 死）；指针帧照 push（无命中目标，零效果——预留面）。
fn run(
    hw: Handle,
    hi_in: Handle,
    ui: &'static mut UiMain,
    mut win: AppWin,
    mut page: Page,
) -> ! {
    // —— present GETINFO 轻断言（settings 同形）。
    let mut req = [0u8; 256];
    let mut rep = [0u8; 256];
    let mut rhs = [0 as Handle; 8];
    let m = match gp::encode_present_req(&mut req, &gp::PresentReq::Getinfo) {
        Some(m) => m,
        None => fail("present getinfo encode"),
    };
    let (n, _) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
    let pinfo = match gp::parse_getinfo_rep(&rep[..n]) {
        Some(i) => i,
        None => fail(&format!("present getinfo bad st={}", rep[0])),
    };
    if pinfo.version_present != gp::VER_PRESENT
        || pinfo.format_bits & gp::FMT_XRGB8888 == 0
        || pinfo.max_credits != gp::CREDITS_MAX
    {
        fail(&format!(
            "present getinfo vp={} fmt={:#x} credits={}",
            pinfo.version_present, pinfo.format_bits, pinfo.max_credits
        ));
    }
    let (dw, dh) = win.disp();
    if pinfo.display_w != dw as u32 || pinfo.display_h != dh as u32 {
        fail(&format!(
            "disp mismatch wm {}x{} present {}x{}",
            dw, dh, pinfo.display_w, pinfo.display_h
        ));
    }

    // —— 跨代清账（settings R2 修同款：前代实例孤儿别名全量排空）。
    let m = match gp::encode_present_req(&mut req, &gp::PresentReq::ReleaseWait) {
        Some(m) => m,
        None => fail("release encode"),
    };
    // ST_BUSY 步进重试环：本端拉起时 launcher 常有在途 present 事务（busy 灯帧
    // SUBMIT→FRAME_CALLBACK→RELEASE），wmd presarb 快答 ST_BUSY——步进重发，非 BUSY
    // 应答原样跳出交下方原判。
    let mut busy_dl = 0u64;
    let (n, nh) = loop {
        let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
        if gp::parse_release_rep(&rep[..n]).is_some() || !(n == 1 && rep[0] == gp::ST_BUSY) {
            break (n, nh);
        }
        busy_step("boot release busy（present 单飞让位重试）", &mut busy_dl);
    };
    if gp::parse_release_rep(&rep[..n]).is_none() {
        fail(&format!("boot release bad st={}", rep[0]));
    }
    for h in &rhs[..nh] {
        close_h(*h);
    }

    // —— 帧缓冲 VMO 三连（settings 同形：stride = w*4 tight；len 页取整）。
    let (w, h) = (pinfo.display_w as usize, pinfo.display_h as usize);
    let stride = w.checked_mul(4).unwrap_or_else(|| fail("stride overflow"));
    let frame_bytes = stride.checked_mul(h).unwrap_or_else(|| fail("frame overflow"));
    let len = frame_bytes
        .checked_add(0xFFF)
        .map(|v| v & !0xFFF)
        .unwrap_or_else(|| fail("page round overflow"));
    let mut vmo: Handle = 0;
    if berry_vmo_create(len as u64, 0, &mut vmo) != 0 || vmo == 0 {
        fail("vmo create");
    }
    if berry_vmo_commit(vmo, 0, len as u64) != 0 {
        fail("vmo commit");
    }
    let hv = self_vmar_h();
    if hv == 0 {
        fail("no self vmar gift");
    }
    let mut va = FRAME_VA;
    if berry_vmar_map(hv, 0, vmo, 0, &mut va, len, RIGHT_READ | RIGHT_WRITE) != 0 || va != FRAME_VA
    {
        fail("vmar map");
    }
    // 窗矩形是整屏纹理的子视图（裁决 S4）：宽高取有效矩形，行距仍是整屏行距——
    // 渲染落点由此偏到窗原点，帧 VMO 仍是整屏。
    let (vw, vh) = win.viewport();
    let desc = match TextureDesc::new(vw as usize, vh as usize, stride, TextureFormat::Rgbx) {
        Ok(d) => d,
        Err(e) => fail(&format!("texture desc {e:?}")),
    };
    // SAFETY: [FRAME_VA, FRAME_VA+len) 刚由 vmar_map 落位且整段已 commit
    //（settings 同形）；run 永不返回——fb 终身持有。
    let fb_off = win.fb_offset(stride);
    let fb: &mut [u8] =
        unsafe { core::slice::from_raw_parts_mut((va + fb_off) as *mut u8, len.saturating_sub(fb_off)) };

    // —— glyph scratch 堆置（DisplayList 'a 钉调用方 scratch——paint.rs
    //    头注契约；堆置免栈穿）。
    let scratch: &'static mut [GlyphPos] =
        Box::leak(vec![GlyphPos { ch: 0, x: 0, y: 0 }; SCRATCH_GLYPHS].into_boxed_slice());

    // —— vsync 协商 + 起振（Idle→Run + 条件 FULL——首帧整帧 damage）。
    ui.set_vsync(VSYNC_NS, 0);
    ui.wake(now());

    // 终端状态常驻（行环与 drawn 副本随可见行数开——放堆，不占帧循环栈）。
    let mut term = Box::new(Term::with_rows(page.rows.len()));
    // 启动态：子 bsh 在首帧呈现之后才拉（下方 presented == 1 处）——首帧先于一切
    // 可能失败的事；拉子失败 = 错误行进终端 + Dead 态（pending 重臂，2s 冷却后走
    // T5 自动 respawn），窗保留、应用不退。占位子 = 已收口的死子（句柄 0、proc 空）。
    let mut child = Child { in_s: 0, out_s: 0, proc: None, dead: true, backlog: Backlog::new() };
    // T5 监督态（spawned_at 记 run 入口——boot 子首拉即死按 <2s 记击）。
    let mut sup =
        Super { spawned_at: now(), pending: None, strikes: 0, broken: false };
    let mut last_vote: Option<berry_ui::frame::VoteBallot> = None; // 票面变化才发
    let mut presented: u64 = 0; // FRAME_CALLBACK 过链计数（首帧诊断门）
    let mut parked = false; // 窗被系统收起：不提交，子进程输出照收
    let mut force_full = false; // 露出后的第一帧要整帧
    let mut buf_id: u32 = 1; // SUBMIT buffer 代际
    let mut io = Io {
        hi: hi_in, // input 端（失效面置 0——纯键盘页续活降级）
        input_pending: false,
        input_buf: [0u8; gp::INPUT_REP_MAX],
        input_hs: [0 as Handle; 8],
        out_msg: [0u8; 256], // 子 stdout 收割窗
    };

    loop {
        let t_now = now();

        // —— 窗在场核对（契约 C4/C6）：窗被系统销掉（主页键、被新应用顶下、wmd 兜底）
        //    即停帧退出，不再往屏上提交；返回键一到自己关（裁决 S1）。
        match win.poll(hw, t_now, rpc) {
            // 安全区在运行期变了（换导航方式、系统栏增减）：交给界面库重排并整帧重画。
            Poll::Alive => {
                if let Some(ins) = win.take_insets() {
                    ui.set_insets(berry_ui::Insets {
                        top: ins.status_top as u32,
                        right: ins.cutout_right as u32,
                        bottom: ins.nav_bottom as u32,
                        left: ins.cutout_left as u32,
                    });
                    ui.wake(now());
                }
            }
            // 单页应用没有「应用内后退」：销自己的窗、以 0 退出；wmd 的 500 毫秒兜底
            // 不再被走到（裁决 S1）。
            Poll::Back => {
                diagln!("berry-term: back, closing");
                shutdown_child(&mut child, b"berry-term: back, closing");
                win.destroy(hw, rpc);
                berry_appwin::exit(berry_appwin::EXIT_WINDOW_GONE);
            }
            // 收起（主页键、被新应用顶下）：停帧驻留、不退出——子 bsh 照跑，输出照收（它的
            // 管道不能因为没人读而堵住），只是不提交帧；等露出。
            Poll::Hidden => {
                parked = true;
            }
            Poll::Shown => {
                parked = false;
                force_full = true;
                let _ = ui.drain_damage();
                ui.wake(now());
            }
            Poll::Gone => {
                diagln!("berry-term: window gone (destroyed by system), exiting");
                shutdown_child(&mut child, b"berry-term: window gone (destroyed by system), exiting");
                berry_appwin::exit(berry_appwin::EXIT_WINDOW_GONE);
            }
            // 有效矩形在运行期变了（系统层窗增减）：视口与渲染原点建窗后冻结，照旧提交
            // 就是错位的帧——打诊断行、销窗、以失败码退出（svcmgr 转 exit 行与尾部，失败看得见）。
            // 界面样式变更（窗口管理器广播）。圆角系数只影响落笔，当场跟。显示密度牵动版式——本应用的版式是
            // 手算坐标，就地重排不了：密度本应用的几何不读（按显示尺寸写死的像素），不跟。主题档与字号比例本应用还不认（建树时取的是自己的色板与四档
            // 字号），不设——界面 SDK 阶段三迁到布局容器之后改成就地重排。
            Poll::Style(style) => {
                ui.set_radius_scale(style.radius_permille);
            }
            // 状态栏轻点回顶：本应用没有可回顶的主滚动视图，无事可做。
            Poll::ScrollTop => {}
            Poll::Moved(g) => {
                diagln!(
                    "berry-term: geom moved {x},{y}+{w}x{h}",
                    x = g.0,
                    y = g.1,
                    w = g.2,
                    h = g.3
                );
                shutdown_child(&mut child, b"berry-term: geometry moved");
                win.destroy(hw, rpc);
                berry_appwin::exit(berry_appwin::EXIT_FAIL);
            }
        }

        // —— T5 自动 respawn：Dead 态 2s 冷却到（熔断态除外——Enter 手动
        //    恢复）；失败续退避（try_respawn 内 pending 重臂）。respawn
        //    收口门（M5）：前置 child.proc.is_none() 条件——同步收口漏斗
        //    （mark_child_dead 内 take）下恒真的结构断言；真不满足则拒绝
        //    重生，双活 bsh 共享 fs 通道禁例结构性不可达（立法点）。
        if child.dead && !sup.broken && child.proc.is_none() {
            if let Some(died_at) = sup.pending {
                if t_now >= died_at.saturating_add(RESPAWN_COOLDOWN_NS) {
                    if let Some(c) = try_respawn(&mut term, &mut sup) {
                        child = c;
                    }
                }
            }
        }

        // —— 键 FIFO 排空步（M2——满队期唯一发送者）：pending 非空时连发
        //    队头至 Full（子未腾位——留队头待下轮，稳态 WRITABLE 背压臂
        //    优化唤醒延迟）/空/LinkErr（L3 死分诊后 break）。排空正确性
        //    不依赖唤醒粒度——本步每轮无条件试（裁决 13）。排空毕的忙段
        //    溢出丢新总数经 on_sent 回报（N>0 才打行——损失面计数可见）。
        if !child.dead && child.in_s != 0 {
            while let Some(b) = child.backlog.next_pending() {
                match child_probe(child.in_s, &[b]) {
                    SendFeed::Sent => {
                        if let Some(dropped) = child.backlog.on_sent() {
                            if dropped > 0 {
                                let msg = format!("berry-term: dropped {dropped} keys");
                                term.push_line(msg.as_bytes());
                            }
                        }
                    }
                    SendFeed::Full => break, // 子忙未腾位——队头留待（下轮/背压臂醒）
                    SendFeed::LinkErr => {
                        child_link_dead(&mut term, &mut child, &mut sup);
                        break;
                    }
                }
            }
            // 忙段提示（M6——每忙段恰一次）：子忙不读持续 5s 后提示一次
            //（哑终端无本地回显，忙期屏静默需解释；排空毕复位，再忙段
            // 再提示；格式化走本文件——纯 crate 不触 fmt 依赖面）。
            if let Some(n) = child.backlog.hint_due(t_now) {
                let msg = format!("berry-term: child busy, {n} keys buffered");
                term.push_line(msg.as_bytes());
            }
        }

        // —— 真实输入（settings 段④ 同形）：收上一轮 INPUT_POLL 应答、键帧透传子 stdin、再挂下一轮（Io）。
        io.pump_input(ui, &mut term, &mut child, &mut sup, t_now);

        // —— 输入泵（referee——引擎单口；本页无 widget 事件消费者，组件
        //    事件排空即弃）。
        let _ = ui.pump_input_at(t_now);
        let _ = ui.take_events();

        // —— 子 stdout 收割（wait_many 命中 READABLE 或兜底醒后）：排空队列喂行环（Io）。
        io.drain_out(&mut term, &mut child, &mut sup);

        // —— 行环 + 输入行 → 树同步（变化行 set_text；去重零冗余脏帧）。
        let plan = term.sync(ui, &mut page);
        if !matches!(plan, FramePlan::None) {
            ui.wake(now());
        }

        // —— 渲染（damage 空集零提交——跳过帧零 RPC）。
        let mut enc = CommandEncoder::new();
        let out = ui.render_frame(t_now, scratch, &mut enc);
        if out.drew && !parked {
            let dmg = out.damage;
            // 这一帧的重画范围（berry-termio FramePlan 纯面）：行是透明底 Text、
            // 页无底色节点，Load 不清底的增量帧会把被换掉的旧行形留在新行形
            // 下面（行环滚动后首行两条叠印、末行半截）——文字变了的行带先清底
            // （整行宽）再重画；可见行全变（滚动连带输入行换字）或引擎自己要
            // 整帧 → 整帧清底。**行带帧的写区与 SUBMIT damage 都只取行带**：
            // 本页的视觉状态只有各行 Text 的文字与前景色，全部经 [`Term::sync`]
            // 改写、全在行带之内；引擎 A 面 set_text 另把父节点 Col 的整矩形记进
            // damage——它不知道行高恒定、兄弟行不移位，是保守的过报而不是真变化
            // （paint 按节点界发射，行带内未变的行照常重画）。把这份过报并进写区
            // 等于每键整列清底重画加整窗呈现（竖屏约 180 万像素、十几毫秒一帧），
            // 键路每拍只能收一批键，最快节奏下启动器 feeder 的浅缓冲被灌满丢键。
            // Clear 只铺写区、回放裁到写区——写区外是上一帧的好像素，不动。首帧
            // （presented == 0）强制整帧：页底色要一次铺满整窗，其后行带帧写区外
            // 靠的正是这一帧铺下的像素。K>0 xor FULL 立法兜底照旧（引擎自己报
            // FULL 或零矩形仍走整帧）。
            let full = force_full || presented == 0 || plan.is_full() || dmg.full || dmg.count == 0;
            force_full = false;
            let (pass, write_rect) = if full {
                (PassDescriptor::clear(CLEAR_BG.0, CLEAR_BG.1, CLEAR_BG.2), None)
            } else {
                match plan {
                    FramePlan::Rows { first, last } => match page.row_band(ui, first, last) {
                        Some(band) => {
                            let clear = LoadOp::Clear { r: CLEAR_BG.0, g: CLEAR_BG.1, b: CLEAR_BG.2 };
                            (PassDescriptor::new(clear, StoreOp::Store, Some(band)), Some(band))
                        }
                        None => (
                            PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(damage_envelope(&dmg))),
                            None,
                        ),
                    },
                    _ => {
                        // 增量帧：Load+Store + K 矩形并集包络（settings 同形）。
                        (PassDescriptor::new(LoadOp::Load, StoreOp::Store, Some(damage_envelope(&dmg))), None)
                    }
                }
            };
            let dl = enc.finish();
            if let Err(e) = Queue::new().submit(&dl, fb, &desc, &pass) {
                fail(&format!("raster submit {e:?}"));
            }

            // SUBMIT：fresh READ dup 别名随行（send 即 take；TRANSFER 保位）。
            let mut alias: Handle = 0;
            if berry_handle_duplicate(vmo, berry_appwin::FRAME_ALIAS_RIGHTS, &mut alias) != 0
                || alias == 0
            {
                fail("dup alias");
            }
            // SUBMIT 的 damage 用屏幕坐标（加上窗原点——裁决 S4；guifbd 不平移、按窗表裁到
            // 自窗）：整帧 = 窗矩形一条；行带帧 = 写区一条；增量帧 = 引擎的窗内 damage
            // 逐条平移并裁到窗。
            let mut rects = [gp::Rect { x: 0, y: 0, w: 0, h: 0 }; gp::DAMAGE_MAX];
            let k = if full {
                rects[0] = win.full_rect();
                1usize
            } else if let Some(r) = write_rect {
                let one = [gp::Rect { x: r.x.max(0) as u32, y: r.y.max(0) as u32, w: r.w.max(0) as u32, h: r.h.max(0) as u32 }];
                win.to_screen(&one, 1, &mut rects)
            } else {
                win.to_screen(&dmg.rects, dmg.count as usize, &mut rects)
            };
            let k = if k == 0 {
                rects[0] = win.full_rect();
                1
            } else {
                k
            };
            let flags = 0u8;
            let sreq = gp::PresentReq::Submit {
                surface_id: win.surface_id(),
                buffer_id: buf_id,
                flags,
                rate_hint: out.rate_hint_hz,
                target_present_ns: out.expected_present_ns,
                rects,
                rect_count: k,
            };
            let m = match gp::encode_present_req(&mut req, &sreq) {
                Some(m) => m,
                None => fail("submit encode"),
            };
            // ST_BUSY 步进重试环（settings 同形）：他客户端事务在途时 wmd presarb 快答
            // ST_BUSY 并关收随行别名——每轮重发前 fresh dup 一枚新别名。
            let mut busy_dl = 0u64;
            let token = loop {
                let (n, _) = rpc(hw, &req[..m], &[alias], &mut rep, &mut rhs);
                if let Some(t) = gp::parse_submit_ack(&rep[..n]) {
                    break t;
                }
                if n == 1 && rep[0] == gp::ST_BUSY {
                    busy_step("submit busy（present 单飞让位重试）", &mut busy_dl);
                    if berry_handle_duplicate(vmo, berry_appwin::FRAME_ALIAS_RIGHTS, &mut alias) != 0
                        || alias == 0
                    {
                        fail("dup alias");
                    }
                    continue;
                }
                fail(&format!("submit ack bad st={}", rep[0]));
            };
            ui.note_submitted();

            // FRAME_CALLBACK：断 PRESENTED。应答由显示服务在**下一拍面板节拍**的呈现
            // 路径才答（guifbd 的 answer_cb），一帧至少占一个刷新周期——等它的这段
            // 时间里键路与子输出照常收割（子在席时；在途 ≤1：不出新帧，收割到的字节
            // 留待下一帧一并同步）。原先这里阻塞等应答：每拍只收一批键（≤3），最快节奏下启动器
            // feeder 的浅缓冲被灌满丢键。ST_BUSY 步进重试同 SUBMIT（本端帧已在途，重试
            // 零副作用）；到 RPC 帽仍无应答即 fail（真死链面，与 rpc_recv 同口径）。
            let m = match gp::encode_present_req(&mut req, &gp::PresentReq::FrameCallback { frame_token: token }) {
                Some(m) => m,
                None => fail("frame callback encode"),
            };
            let mut cb_dl = 0u64;
            rpc_send(hw, &req[..m], &[]);
            // 应答帽从发出时起算（每次等待不重臂——键流不停也不许把到帽无限推后）；
            // ST_BUSY 重发是一次新请求，重发后重臂。
            let mut cb_wait_dl = now() + RPC_CAP_NS;
            let done = loop {
                let mut nb = rep.len();
                let mut nh = rhs.len();
                let s = berry_channel_recv(hw, rep.as_mut_ptr(), &mut nb, rhs.as_mut_ptr(), &mut nh);
                if s == 0 {
                    if let Some(d) = gp::parse_frame_done_rep(&rep[..nb]) {
                        break d;
                    }
                    if nb == 0 {
                        fail("rpc empty reply");
                    }
                    if nb == 1 && rep[0] == gp::ST_BUSY {
                        busy_step("frame callback busy（present 单飞让位重试）", &mut cb_dl);
                        rpc_send(hw, &req[..m], &[]);
                        cb_wait_dl = now() + RPC_CAP_NS;
                        continue;
                    }
                    fail(&format!("frame done bad st={}", rep[0]));
                }
                if s != BERRY_ERR_AGAIN {
                    fail(&format!("frame done recv err={s}"));
                }
                let mut whs = [0 as Handle; 3];
                let wsig = [SIGNAL_READABLE; 3];
                whs[0] = hw;
                let mut wn = 1usize;
                let mut hi_arm = None;
                let mut out_arm = None;
                // 输入臂只在子在席时装配：首帧的回调等待期子 bsh 还没拉起（presented
                // == 0 才拉），Dead 态的键经 pump_input 只会静默丢弃——留在通道里，等
                // 回环顶（先过 respawn 再泵）处理，与回调期不收键时同一去向。
                if !child.dead && io.hi != 0 && io.input_pending {
                    hi_arm = Some(wn);
                    whs[wn] = io.hi;
                    wn += 1;
                }
                if child.out_s != 0 {
                    out_arm = Some(wn);
                    whs[wn] = child.out_s;
                    wn += 1;
                }
                let mut widx = 0usize;
                let mut wobs = 0u64;
                let wst = berry_object_wait_many(
                    whs.as_ptr(),
                    wsig.as_ptr(),
                    wn,
                    cb_wait_dl,
                    &mut widx,
                    &mut wobs,
                );
                if wst == BERRY_ERR_TIMEDOUT {
                    fail("rpc reply timeout");
                }
                if wst != 0 {
                    fail(&format!("frame callback wait err={wst}"));
                }
                if Some(widx) == hi_arm {
                    io.pump_input(ui, &mut term, &mut child, &mut sup, now());
                } else if Some(widx) == out_arm {
                    io.drain_out(&mut term, &mut child, &mut sup);
                }
            };
            if done.status != gp::FRAME_PRESENTED {
                fail(&format!("frame status={}", done.status));
            }
            ui.note_presented((ui.telemetry().frames() - 1) as u32, now(), done.status, done.credits);

            // RELEASE（归还别名即关——在途 ≤1 结构性背压；RETURN-ALL 语义）。
            let m = match gp::encode_present_req(&mut req, &gp::PresentReq::ReleaseWait) {
                Some(m) => m,
                None => fail("release encode"),
            };
            // ST_BUSY 步进重试（presarb 宽容面）：他客户端事务在途时 RELEASE 边界 op 得
            // 快答 ST_BUSY——步进重发到放行。宽容 count==0：RELEASE_WAIT 是 RETURN-ALL，
            // 他客户端的清账可能已把本端在途别名排空关掉（本帧 PRESENTED 已先断言，
            // 早归还良性）；count≥1 时保持 nh==count 契约。
            let mut busy_dl = 0u64;
            let (n, nh) = loop {
                let (n, nh) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
                if gp::parse_release_rep(&rep[..n]).is_some() || !(n == 1 && rep[0] == gp::ST_BUSY) {
                    break (n, nh);
                }
                busy_step("release busy（present 单飞让位重试）", &mut busy_dl);
            };
            let rel = match gp::parse_release_rep(&rep[..n]) {
                Some(r) => r,
                None => fail(&format!("release rep bad st={}", rep[0])),
            };
            if rel.count != 0 && nh != rel.count {
                fail(&format!("release count={} nh={}", rel.count, nh));
            }
            for h in &rhs[..nh] {
                close_h(*h);
            }

            presented += 1;
            buf_id = buf_id.wrapping_add(1);
            if buf_id == 0 {
                buf_id = 1;
            }
            if presented == 1 {
                // 首帧呈现回执过链（诊断面——console=false 走私有对）。
                diagln!("berry-term: first frame");
                // 首帧已在屏上：拉持久子 bsh。失败不退——错误行进终端窗，Dead 态
                // 走自动 respawn（每 2s 重试、打 respawn failed 行）。
                match try_spawn_child() {
                    Ok(c) => {
                        child = c;
                        sup.spawned_at = now();
                    }
                    Err(why) => {
                        let msg = format!("berry-term: bsh spawn failed: {why}");
                        term.push_line(msg.as_bytes());
                        sup.pending = Some(now());
                    }
                }
            }
        }

        // —— vote（S2 食谱：票面变化才发——省流；幂等面在服务端）。
        let ballot = ui.vote_hint();
        if !parked && last_vote != Some(ballot) {
            let vreq = gp::PresentReq::Vote {
                sticky: ballot.sticky,
                scene: ballot.scene,
                min_hz: ballot.min_hz,
                max_hz: ballot.max_hz,
                preferred_hz: ballot.preferred_hz,
            };
            let m = match gp::encode_present_req(&mut req, &vreq) {
                Some(m) => m,
                None => fail("vote encode"),
            };
            let (n, _) = rpc(hw, &req[..m], &[], &mut rep, &mut rhs);
            match gp::parse_status_rep(&rep[..n]) {
                Some(gp::ST_OK) => last_vote = Some(ballot),
                Some(st) => fail(&format!("vote st={st}")),
                None => fail(&format!("vote rep bad len={n}")),
            }
        }

        // —— 稳态等待（settings n≤2 面的五路扩展——2026-11-20 分诊刀
        //    M3）：wait_many 至多 5 路 [hw READABLE, (hi READABLE), (out_s
        //    READABLE), (in_s WRITABLE 背压臂), (hp TERMINATED 死讯臂)] +
        //    deadline = min(next_wakeup, now+IDLE 帽, respawn 到期点, 忙段
        //    提示点)；子输出即醒即收不赌 IDLE 帽。条件路紧凑装填（n =
        //    有效前缀——0 句柄禁入等待集；WAIT_MANY_MAX=16 容量内）。
        let cap = now() + IDLE_CAP_NS;
        // 收起期间不拿引擎的下一拍当期限（引擎时钟不走，那一拍永远在过去——会空转）；兜底拍
        // 取一秒，到点回循环顶查表。
        let mut deadline = if parked { (now() + berry_appwin::CHECK_PERIOD_NS).min(cap) } else { ui.next_wakeup().map_or(cap, |t| t.min(cap)) };
        // respawn 到期点并入（T5）：待重启死亡在席时 min 加冷却到期点
        //（冷却到即醒走自动 respawn，不赌 IDLE 帽/next_wakeup）。
        if !sup.broken {
            if let Some(died_at) = sup.pending {
                deadline = deadline.min(died_at.saturating_add(RESPAWN_COOLDOWN_NS));
            }
        }
        // 忙段提示点并入（M6）：hint 未出行时 min 加提示到期点（不赌
        // IDLE 帽——到点即醒打提示行）。
        if let Some(hint_at) = child.backlog.hint_at() {
            deadline = deadline.min(hint_at);
        }
        let mut hs = [0 as Handle; 6];
        let mut ss = [SIGNAL_READABLE; 6];
        hs[0] = hw;
        let mut n = 1usize;
        if io.hi != 0 && io.input_pending {
            hs[n] = io.hi;
            n += 1;
        }
        // 窗表变更 / 返回键事件经属主事件通道即醒（查活在循环顶按表裁决）。
        if win.evt() != 0 {
            hs[n] = win.evt();
            n += 1;
        }
        if child.out_s != 0 {
            hs[n] = child.out_s;
            n += 1;
        }
        // 条件背压臂（M2/M3）：pending 非空且 in_s 在席——子 recv 腾位经
        // wake_matching(对端, WRITABLE) 即醒续发（匹配键 = ObjRef 地址跨
        // handle 别名互通）；排空步每轮无条件试，本臂仅优化唤醒延迟。
        if !child.dead && child.in_s != 0 && child.backlog.pending_len() > 0 {
            hs[n] = child.in_s;
            ss[n] = SIGNAL_WRITABLE;
            n += 1;
        }
        // 条件死讯臂（M3——L2 非配合死唯一权威窗）：子活期恒挂（bsh
        //    collect_fg 三臂先例同构；EOF 缺口面全时覆盖，零每帧常询
        //    ——裁决 14）；臂安装前 TERMINATED 已置的竞窗由 wait_many
        //    立即返回覆盖。命中 → 收口漏斗（L1 EOF 优先由臂序保证——
        //    out_s 在前）。
        let mut death_arm: Option<usize> = None;
        if !child.dead {
            if let Some(proc) = child.proc.as_ref() {
                death_arm = Some(n);
                hs[n] = proc.hp;
                ss[n] = SIGNAL_TERMINATED;
                n += 1;
            }
        }
        let mut idx = 0usize;
        let mut obs = 0u64;
        let wst = berry_object_wait_many(hs.as_ptr(), ss.as_ptr(), n, deadline, &mut idx, &mut obs);
        if wst != 0 && wst != BERRY_ERR_TIMEDOUT {
            fail(&format!("wait err={wst}"));
        }
        if wst == 0 && Some(idx) == death_arm {
            // L2 死讯臂命中：非配合死亡（内核 terminate 杀/G1.5 击杀——
            // 无 EOF 面）即醒即收；漏斗 ① 会先排空 out_s 残留保末段输出。
            diagln!("berry-term: child terminated (death arm)");
            mark_child_dead(&mut term, &mut child, &mut sup);
        }
    }
}

/// 退出前收子（2026-11-29 内核回收刀实测补）：应用退场的四个入口（返回键、被系统
/// 藏、窗被系统销、几何变）此前直接 `exit`，子 bsh 被留在身后——它睡在 stdin 的
/// 读上，通道 v1 没有对端死亡检测，永远等不到 EOF。私有台实测：每关一次终端留
/// 下一个不死的 bsh（约 1.7 MB 映像、任务槽、进程对象与页表），五十来次之后
/// 活进程数逼近帽 64、新应用再也拉不起来。退场前走子死收口漏斗：terminate 先行
/// （0 已杀、-37 已退都是死证）→ reap 瞬回（reap 关全部子句柄、从子的根 Vmar
/// 解除每一处映射）。reap 失败只是有界泄漏，应用照退。`why` 只进诊断行。
fn shutdown_child(child: &mut Child, why: &[u8]) {
    if child.dead && child.proc.is_none() {
        return; // 没有活着的子（首帧之前、或已收口）。
    }
    if let Some(proc) = child.proc.take() {
        let ts = berry_process_terminate(proc.hp, 130);
        diagln!("berry-term: exit: child terminate rc={ts} ({})", core::str::from_utf8(why).unwrap_or("?"));
        match proc.reap() {
            Ok(_) => {}
            Err(()) => diagln!("berry-term: exit: child reap failed (bounded leak)"),
        }
    }
    if child.out_s != 0 {
        let _ = berry_handle_close(child.out_s);
        child.out_s = 0;
    }
    if child.in_s != 0 {
        let _ = berry_handle_close(child.in_s);
        child.in_s = 0;
    }
    child.dead = true;
}

/// 子死收口漏斗（EOF／stdout 错／键路 LinkErr／死讯臂四入口共用——
/// 2026-11-20 分诊刀 terminate 先行重构）：幂等门后序＝①排空 out_s
/// 残留（保退出末段输出——EOF 消息自然抵达；有界＝队列深 8）→ ②dead
/// 置位＋退出行（文案零滚）→ ③pending 键陪葬计数行 → ④关双端 →
/// ⑤无条件 terminate(130) 先行（0 已杀/-37 已退
/// 皆死证幂等；EOF 路子配合退出中 terminate 亦安全，mid-exit 两返码均
/// 死证）→ ⑥reap（TERMINATED 前置保证下瞬回，30s 帽降为防御兜底；Err
/// ＝有界泄漏＋熔断停自动 respawn——Enter 手动路保留，不冒第二消费
/// 者险）→ ⑦T5 记账（strikes/pending 逻辑零改）。死判收敛在 triage
/// 纯面（DeathEntry 四入口全 TerminateThenReap 单路）——本函数是 IO 序
/// 薄壳。
fn mark_child_dead(term: &mut Term, child: &mut Child, sup: &mut Super) {
    if child.dead {
        return; // 幂等（收割/键路/排空/死讯臂多路可能先后触发）
    }
    // ① 排空 out_s 残留队列：退出末段字节喂行环后才打退出行（EOF 消息
    //    在此自然抵达/消费——收割路重入时队列已空即 EAGAIN）。
    if child.out_s != 0 {
        let mut msg = [0u8; 256];
        loop {
            let mut nb = msg.len();
            let mut nh = 0usize;
            let s = berry_channel_recv(
                child.out_s,
                msg.as_mut_ptr(),
                &mut nb,
                core::ptr::null_mut(),
                &mut nh,
            );
            if s == 0 && nb > 0 {
                term.feed(&msg[..nb]);
                continue;
            }
            break; // EOF（零长）/EAGAIN/对端异常——排空毕
        }
    }
    // ② dead 置位＋退出行（文案零滚）。
    child.dead = true;
    let t = now();
    term.push_line(b"berry-term: bsh exited");
    // ③ pending 键陪葬：半行命令重投新子＝误执行面（裁决 11）——本地
    //    在缓键计数可见（dropped 行；已进通道 ≤8 键本侧不可数——诚实
    //    边界，挂账 4）；Backlog 全态清零＝respawn 整体替换自动清零的
    //    显式面（新会话不继承旧键）。
    let (pending, dropped) = child.backlog.on_child_dead();
    let total = pending + dropped;
    if total > 0 {
        let msg = format!("berry-term: dropped {total} keys");
        term.push_line(msg.as_bytes());
    }
    // ④ 通道收口：out_s 即关置 0（出等待集）；in_s 即关（后续透传字节
    //    走 dead 分支静默丢弃）。
    let _ = berry_handle_close(child.out_s);
    child.out_s = 0;
    let _ = berry_handle_close(child.in_s);
    child.in_s = 0;
    // ⑤⑥ terminate 先行收口 → reap（terminate 返码仅 diagln! 诊断——
    //    0 已杀/-37 已退皆死证；非 0 非 -37 理论不可达面 reap 仍走 30s
    //    帽防御兜底）。reap Err＝有界泄漏＋熔断（child reap failed 行
    //    保留＋broken 置位停自动 respawn）。
    if let Some(proc) = child.proc.take() {
        let ts = berry_process_terminate(proc.hp, 130);
        diagln!("berry-term: child terminate rc={ts}");
        match proc.reap() {
            Ok(_) => {}
            Err(()) => {
                diagln!("berry-term: child reap failed (bounded leak)");
                sup.broken = true;
                sup.pending = None;
                term.push_line(b"berry-term: respawn circuit broken (enter to restart)");
            }
        }
    }
    // ⑦ T5 监督记账（reap Err 路已熔断——pending 重臂面跳过；击数口径
    //    零改：<2s 记击/≥2s 清零/三击熔断——自然寿命死亡清零陈账，长命
    //    证明电路健康，防跨小时陈账误熔断）。
    if !sup.broken {
        if t.saturating_sub(sup.spawned_at) < CHILD_MIN_LIFE_NS {
            sup.strikes += 1;
        } else {
            sup.strikes = 0;
        }
        if sup.strikes >= RESPAWN_BREAK_STRIKES {
            sup.broken = true;
            sup.pending = None;
            term.push_line(b"berry-term: respawn circuit broken (enter to restart)");
        } else {
            sup.pending = Some(t);
        }
    }
}

/// present 域 1B ST_BUSY 拒答的步进重试（settings `busy_step` 同形）：100 ms 步进让出
/// CPU，总帽 [`BUSY_RETRY_CAP_NS`]（`cap_dl` = 调用点局部帽位，0 = 首次起算）；到帽
/// fail。快答未转发 + 随行已关收，重发安全（RELEASE_WAIT / FRAME_CALLBACK 零随行）。
fn busy_step(what: &str, cap_dl: &mut u64) {
    if *cap_dl == 0 {
        *cap_dl = now() + BUSY_RETRY_CAP_NS;
        diagln!("berry-term: {what}");
    }
    if now() >= *cap_dl {
        fail(&format!("{what}: 帽到点"));
    }
    if berry_thread_sleep(now() + BUSY_RETRY_STEP_NS) != 0 {
        fail("busy retry sleep");
    }
}

/// K 矩形并集包络（增量 pass 的 dirty 域；settings 同形）。
fn damage_envelope(dmg: &berry_ui::damage::DamageSet) -> GfxRect {
    let mut x0 = u32::MAX;
    let mut y0 = u32::MAX;
    let mut x1 = 0u32;
    let mut y1 = 0u32;
    for r in &dmg.rects[..dmg.count as usize] {
        x0 = x0.min(r.x);
        y0 = y0.min(r.y);
        x1 = x1.max(r.x.saturating_add(r.w));
        y1 = y1.max(r.y.saturating_add(r.h));
    }
    let (ew, eh) = (x1.saturating_sub(x0), y1.saturating_sub(y0));
    GfxRect::new(
        i32::try_from(x0).unwrap_or(0),
        i32::try_from(y0).unwrap_or(0),
        i32::try_from(ew).unwrap_or(0).max(0),
        i32::try_from(eh).unwrap_or(0).max(0),
    )
}

/// 挂一轮 INPUT_POLL（settings `input_arm` 同形）：inputd 阻塞批拉 ≤3
/// 事件；-EBUSY = 通道满等 WRITABLE 后重试；其余错 = 输入面失效。
fn input_arm(h: Handle) -> bool {
    let mut req = [0u8; 4];
    let n = gp::encode_input_poll_req(&mut req, gp::INPUT_EVENTS_MAX as u8);
    let mut deadline = 0u64;
    loop {
        let s = berry_channel_send(h, req.as_ptr(), n, core::ptr::null(), 0);
        if s == 0 {
            return true;
        }
        if s != BERRY_ERR_BUSY {
            diagln!("berry-term: input send err={s}");
            return false;
        }
        if deadline == 0 {
            deadline = now() + INPUT_ARM_CAP_NS;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_WRITABLE, deadline, &mut obs) != 0 {
            diagln!("berry-term: input send wait timeout");
            return false;
        }
        deadline = 0;
    }
}
