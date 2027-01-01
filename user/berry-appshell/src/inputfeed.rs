//! inputfeed —— 启动器代答输入路由（GUI 根修简报 S5）。
//!
//! 2026-12-08 起本模块从 berry-launcher 原样搬进 berry-appshell：launcher 只编得进 musl 目标，它的
//! 单元测试宿主上跑不了（这二十一条从没执行过）；搬过来 `cargo test -p berry-appshell` 每趟
//! test-host 都跑。launcher 的 inputfeed.rs 只留再导出，调用面不变。代码逐字搬，只有两处路径跟着
//! 搬家变：`VecDeque` 取自 alloc、`EXTRA_WAKE_MAX` 取自本 crate 的 pump。

//!
//! 输入域只有一条通道：inputd 的 INPUT_POLL 应答批（指针帧与键盘帧同批），启动器是它
//! 的唯一消费者。应用的输入不直连 inputd：svcmgr 给每个经 APP_SPAWN 拉起的 [ui] 应用
//! 建一条专属输入通道对——客户端那端随礼物进应用的输入槽（`input_h()`），服务端那端
//! 的一份 dup 随 APP_SPAWN 回执交给启动器（本模块的 feeder；ok=1 与 err=3 两种回执都
//! 带）。应用在自己的通道上发 INPUT_POLL，启动器按前台真值代答。
//!
//! - **路由判定**（[`Router::route`]）：前台真值（窗表里有没有可见的非桌面 APP 层窗）
//!   为空、或表里没有任何 feeder 时全部归启动器；前台有应用时，内容带（前台窗有效矩
//!   形内）的按下归最近登记的 feeder，手势从按下粘滞到抬起或取消（中途滑进状态栏或导
//!   航带也整段归它）；状态栏与导航带里的按下恒归启动器（导航三键是系统级保留面）。
//! - **坐标**（[`to_window`]）：投给应用之前把屏幕坐标换成窗内坐标——减去前台窗有效矩
//!   形的原点，负值取 0（wire 的 x、y 是无符号数；手势滑出窗口上沿时坐标贴 0，事件不丢）。
//! - **键盘帧**：前台有 feeder 时原帧投给最近登记的 feeder（[`Router::newest`]），不进启
//!   动器的键盘导航。
//! - **代答节拍**（[`poll_act`]）：应用发来 INPUT_POLL，缓冲里有事件就立刻答（一批至多
//!   请求里的 `max_events` 个，不超 `INPUT_EVENTS_MAX`）；没事件就让这个 poll 驻留，最多
//!   [`POLL_PARK_CAP_NS`]（与 inputd 的阻塞帽同值），到点答一字节 `ST_EAGAIN`——应用立刻
//!   重挂。**一问一答恒配平**：每个 feeder 至多一个在途 poll；上一个还驻留着、下一个又到了
//!   （应用侧泵的 60 秒 stale-reset 之后，或任何单在途模型下的重挂），说明应用已放弃上
//!   一个——旧的静默作废、新的驻留，启动器**不为被放弃的 poll 补发任何应答**。多发的那
//!   一枚没人等的 `ST_EAGAIN` 会被应用记到下一个 poll 头上，应用从此永远比启动器多一条
//!   应答，空转自己续命（GUI 根修第二轮驳斥实抓：重开同一应用后 0.99 核）。
//! - **缓冲**（[`Feeder::push`]）：poll 不在席时事件进缓冲，键盘与指针分两路——指针环深
//!   [`FEED_BUF`]、满丢最旧（手势采样的保新语义：连点风暴里留下的是手势尾）；键盘队列深
//!   [`FEED_KEYS`]（堆上）、先进先出、永不摘最老——人打出来的键丢一枚就是错字，应用一时
//!   没来拉（一帧链路的光栅、SUBMIT 与回调等待约二十多毫秒）只在队列里排着，队列里全是
//!   键且已满才丢最新的一枚并由调用方打诊断。应答批按事件时戳归并两路，投给应用的仍是
//!   inputd 出队的原序。
//! - **前台态带内帧让路**（[`band_may_draw`]）：前台应用正在收输入时启动器不出自己的带内帧
//!   （呼吸灯、时钟）——出帧链路期间回环顶的输入收发与代答要停 1 到 4 毫秒（诊断镜像实测），
//!   应用正在收输入时没必要付这一停。这是缩短前台态输入停顿的纵深，不是丢键的根因：净件上
//!   只靠键盘队列、拿掉让路也不丢键。
//! - **生命周期**：应用退出或通道报错就摘掉它的 feeder（调用方按 [`Router::remove`] 的
//!   返回值关句柄）；前台真值变空之后事件不再投给任何 feeder，feeder 留在表里等同一个应
//!   用再次登记；表满（[`FEEDERS_MAX`]）时最早登记的那个让位。再登记分两种（[`Router::register`]
//!   的 `fresh`）：ok=1 = 新实例、新通道，槽里的在途 poll 与缓冲一并清掉（留给旧实例的事件
//!   会成了新实例的幻影输入，旧实例死时留下的驻留 poll 会让新实例的首个 poll 立刻得
//!   `ST_EAGAIN`、一来一回空转）；err=3 = 同一活实例的 dup（同一条通道），在途 poll 留着。
//!
//! 本模块是纯状态面：路由判定、缓冲序、驻留期限、登记替换与让位、带内帧让路的判定全是纯函数
//! 或纯数据，host 单测直盖；通道收发在 frameloop 的 LoopHost 里。

use alloc::collections::VecDeque;

use berry_appproto as ap;
use berry_guiproto as gp;
use berry_sys::Handle;

/// feeder 表帽（= svcmgr `APP_SPAWN_LIVE_MAX` 同值——活应用上界即 feeder 上界；
/// 2026-12-04 随活应用名额四提到六）。应用壳泵的额外唤醒写窗
/// [`crate::pump::EXTRA_WAKE_MAX`] 不得小于本帽——表里的 feeder 通道靠它
/// 进泵的并等集（应用一发 INPUT_POLL 即醒），写窗小了多出的 feeder 静默进不去，
/// 那几个应用的输入要等泵的空闲帽才被代答。
pub const FEEDERS_MAX: usize = 6;
const _: () = assert!(FEEDERS_MAX <= crate::pump::EXTRA_WAKE_MAX);

/// 每个 feeder 的指针待投缓冲深（poll 不在席时的弹性；满丢最旧——只管连点风暴里的指针事件）。
pub const FEED_BUF: usize = 4;

/// 每个 feeder 的键盘待投队列深的上限（poll 不在席时的排队；永不摘最老，全是键且已满才丢
/// 最新的一枚）。应用一帧链路约二十多毫秒不来拉，最快节奏（场景台 `"gap": 0`，实测每毫秒
/// 一到一点四键）下要排二三十枚；应用被拖慢（宿主争用、整窗滚动帧连出）时要排几百枚——
/// 1024 是一秒最快节奏的量。堆上按需增长、不预分配，不占帧循环的栈。
pub const FEED_KEYS: usize = 1024;

/// 前台态下启动器自己的带内帧让路的静默窗：最近一次投给应用的事件起满这么久、且前台 feeder
/// 没有攒着的事件，才出帧。取应用一帧链路（光栅、SUBMIT、回调等待到下一拍面板节拍、
/// RELEASE）的两倍上下——链路走完之前 SUBMIT 可能撞上应用帧在途而进入步进重试。
pub const BAND_QUIET_NS: u64 = 60_000_000;

/// poll 驻留帽（= inputd `POLL_BLOCK_CAP_NS` 同值）：到点答一字节 `ST_EAGAIN`，应用立刻
/// 重挂；取两个帽周期（60 秒）以上就会撞上应用泵的 stale-reset。
pub const POLL_PARK_CAP_NS: u64 = 30_000_000_000;

/// 应用 id 宽（`berry-manifest::ID_MAX` 同值；与 frameloop 的 `RecentsApp` 同形）。
pub const APP_ID_MAX: usize = 24;

/// 在途 poll（应用发来的 INPUT_POLL，尚未应答）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ParkedPoll {
    /// 请求里的 `max_events`（应答批的上限）。
    pub max_events: u8,
    /// 驻留到期时刻（CLOCK_MONOTONIC ns）：到点答 `ST_EAGAIN`。
    pub deadline_ns: u64,
}

/// 驻留期限：现在 + [`POLL_PARK_CAP_NS`]。
pub fn park_deadline(t_now: u64) -> u64 {
    t_now.saturating_add(POLL_PARK_CAP_NS)
}

/// 驻留的 poll 是否到期。
pub fn park_expired(p: ParkedPoll, t_now: u64) -> bool {
    t_now >= p.deadline_ns
}

/// 一次 INPUT_POLL 到达时该做什么（纯判定，见 [`poll_act`]）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PollAct {
    /// 缓冲里有事件：立刻答一批（调用方先把刚到的 poll 记成在途，再按它的 `max_events` 取
    /// 缓冲发出；在途的旧 poll 若有一并作废——它的主儿已放弃它）。
    ReplyBuffered,
    /// 没事件也没在途 poll：驻留，期限 [`park_deadline`]。
    Park,
    /// 没事件、但有在途 poll 未答：旧的静默作废，这个驻留；**不发任何应答**（一问一答
    /// 恒配平——多发的那枚 `ST_EAGAIN` 没人等）。
    Supersede,
}

/// INPUT_POLL 到达时的动作：缓冲非空即答（不论有无在途 poll）；否则没在途 poll 即驻留、
/// 有在途 poll 即顶替（旧的静默作废）。应用侧是单在途模型：上一个还驻留着、下一个又到
/// 了，只能是应用已放弃上一个（stale-reset 排空重挂），补答只会错记到新 poll 头上。
pub fn poll_act(parked: Option<ParkedPoll>, buffered: usize) -> PollAct {
    if buffered > 0 {
        PollAct::ReplyBuffered
    } else if parked.is_some() {
        PollAct::Supersede
    } else {
        PollAct::Park
    }
}

/// 收到一个 INPUT_POLL 之后调用方要不要立刻答（[`Router::take_poll`] 的返回）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PollTake {
    /// 现在就答一批（刚到的 poll 已记成在途，调用方按它的 `max_events` 取缓冲发出）。
    Reply,
    /// 什么都不发（驻留；或顶替了旧的——旧的静默作废，不补答）。
    Parked,
}

/// 压入结果（调用方据此打有帽的诊断）：指针环满丢了最旧的一条指针事件 / 键盘队列全是键
/// 且已满、丢了刚到的这一枚 / 没丢。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pushed {
    Ok,
    PointerEvicted,
    KeyDropped,
}

/// 单个应用的输入 feeder：通道端（svcmgr 交来的服务端 dup）+ 在途 poll + 两路待投缓冲
/// （指针环、键盘队列）。
#[derive(Clone)]
pub struct Feeder {
    /// 应用 id（NUL 补齐，前 `id_len` 字节有效）。
    pub id: [u8; APP_ID_MAX],
    pub id_len: u8,
    /// 通道端（应用持客户端那端发 INPUT_POLL——本端收请求、答应答）。
    pub h: Handle,
    /// 在途 poll（None = 不在席）。
    pub poll: Option<ParkedPoll>,
    /// 登记序（越大越新——「最近登记的 feeder」的判据）。
    seq: u32,
    /// 指针环（深 [`FEED_BUF`]，`ptr[..n_ptr]` 自老到新；满丢最旧）。
    ptr: [gp::PointerEvent; FEED_BUF],
    n_ptr: usize,
    /// 键盘队列（深 [`FEED_KEYS`]，先进先出；全是键且已满才丢最新）。
    keys: VecDeque<gp::PointerEvent>,
}

impl Feeder {
    pub fn new(id: &[u8], h: Handle, seq: u32) -> Self {
        let mut f = Feeder {
            id: [0; APP_ID_MAX],
            id_len: 0,
            h,
            poll: None,
            seq,
            ptr: [zero_event(); FEED_BUF],
            n_ptr: 0,
            keys: VecDeque::new(),
        };
        let n = id.len().min(APP_ID_MAX);
        f.id[..n].copy_from_slice(&id[..n]);
        f.id_len = n as u8;
        f
    }

    pub fn matches(&self, id: &[u8]) -> bool {
        let n = self.id_len as usize;
        self.id[..n] == *id
    }

    /// 待投事件数（指针与键盘两路合计）。
    pub fn buffered(&self) -> usize {
        self.n_ptr + self.keys.len()
    }

    /// 压入：键盘帧（`device_id == DEV_KEYBOARD`）进键盘队列，其余进指针环。指针环满丢最旧
    /// 的一条指针事件（[`Pushed::PointerEvicted`]）；键盘队列永不摘最老，队列里全是键且已满
    /// 才丢刚到的这一枚（[`Pushed::KeyDropped`]）。
    pub fn push(&mut self, ev: gp::PointerEvent) -> Pushed {
        if ev.device_id == gp::DEV_KEYBOARD {
            if self.keys.len() >= FEED_KEYS {
                return Pushed::KeyDropped;
            }
            self.keys.push_back(ev);
            return Pushed::Ok;
        }
        let evicted = self.n_ptr == FEED_BUF;
        if evicted {
            self.ptr.copy_within(1..FEED_BUF, 0);
            self.n_ptr -= 1;
        }
        self.ptr[self.n_ptr] = ev;
        self.n_ptr += 1;
        if evicted {
            Pushed::PointerEvicted
        } else {
            Pushed::Ok
        }
    }

    /// 在途 poll 与两路缓冲一并作废（新实例登记时：留给旧实例的 poll 与事件对新通道没有
    /// 意义）；返回被作废的在途 poll（调用方只为诊断）。
    pub fn abandon(&mut self) -> Option<ParkedPoll> {
        let p = self.poll.take();
        self.clear();
        p
    }

    /// 看一眼最老的至多 `max` 个（不弹出；两路按事件时戳归并——inputd 出队时刻是同一口钟，
    /// 同戳指针先出），返回条数。
    pub fn peek(&self, out: &mut [gp::PointerEvent; gp::INPUT_EVENTS_MAX], max: usize) -> usize {
        let k = self.buffered().min(max).min(gp::INPUT_EVENTS_MAX).min(out.len());
        let (mut pi, mut ki) = (0usize, 0usize);
        for o in out[..k].iter_mut() {
            if self.key_is_older(pi, ki) {
                *o = *self.keys.get(ki).expect("归并下标在界内");
                ki += 1;
            } else {
                *o = self.ptr[pi];
                pi += 1;
            }
        }
        k
    }

    /// 丢掉最老的 `k` 个（应答发出成功后调；归并序同 [`Self::peek`]）。
    pub fn pop_n(&mut self, k: usize) {
        let mut left = k.min(self.buffered());
        let mut evicted = 0usize;
        while left > 0 && evicted < self.n_ptr && self.keys.front().is_some() {
            if self.key_is_older(evicted, 0) {
                self.keys.pop_front();
            } else {
                evicted += 1;
            }
            left -= 1;
        }
        while left > 0 && evicted < self.n_ptr {
            evicted += 1;
            left -= 1;
        }
        if evicted > 0 {
            self.ptr.copy_within(evicted..FEED_BUF, 0);
            self.n_ptr -= evicted;
        }
        while left > 0 && self.keys.pop_front().is_some() {
            left -= 1;
        }
    }

    /// 清空两路缓冲。
    pub fn clear(&mut self) {
        self.n_ptr = 0;
        self.keys.clear();
    }

    /// 归并步：指针环里第 `pi` 条（须在 `n_ptr` 之内）与键盘队列里第 `ki` 条（自队头数）相比，
    /// 该先出键盘那一条吗（键盘那条更老；两边都空 = 否）。
    fn key_is_older(&self, pi: usize, ki: usize) -> bool {
        match (self.ptr.get(pi).filter(|_| pi < self.n_ptr), self.keys.get(ki)) {
            (Some(p), Some(key)) => key.timestamp_ns < p.timestamp_ns,
            (None, Some(_)) => true,
            _ => false,
        }
    }
}

/// 前台态下启动器自己的带内帧（呼吸灯、时钟）可不可以出（纯判定，frameloop 的 on_head
/// 消费）：`last_feed_ns` = 最近一次投给前台应用的事件时刻（None = 还没投过）；`backlog` =
/// 前台 feeder 攒着没投出去的事件数。攒着事件、或最近一次投递起还没静满 [`BAND_QUIET_NS`]，
/// 都让路——出帧链路期间回环顶的输入收发与代答要停。
pub fn band_may_draw(t_now: u64, last_feed_ns: Option<u64>, backlog: usize) -> bool {
    if backlog != 0 {
        return false;
    }
    match last_feed_ns {
        None => true,
        Some(t) => t_now.saturating_sub(t) >= BAND_QUIET_NS,
    }
}

/// 带内帧让路之后要不要定时再看（进泵的等待帽，准时醒）：只因还没静满 → 静满那一刻；
/// 前台 feeder 还攒着事件 → 不定时候（None）：应用来拉时回环顶自然会再评估，拿定时器续命
/// 只会让泵空转。
pub fn band_retry_at(t_now: u64, last_feed_ns: Option<u64>, backlog: usize) -> Option<u64> {
    if backlog != 0 {
        return None;
    }
    Some(last_feed_ns.map_or(t_now, |t| t.max(t_now)).saturating_add(BAND_QUIET_NS))
}

/// 登记结局（调用方据此关掉被换下的句柄）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Register {
    /// 入了空槽。
    New,
    /// 同 id 已在表：旧句柄被新句柄替换，返回旧句柄（调用方关掉它）。
    Replaced(Handle),
    /// 表满：最早登记的让位，返回它的句柄（调用方关掉它）。
    Evicted(Handle),
}

/// 再登记的两种形（APP_SPAWN 回执的 err 字段）：新实例（ok=1，svcmgr 新建的通道对）还是
/// 同一活实例的 dup（err=3，同一条通道的服务端再交一份）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reregister {
    /// ok=1：新实例、新通道——槽里的在途 poll 与缓冲属于旧实例，一并作废；手势锁定解除。
    NewInstance,
    /// err=3：同一活实例、同一条通道——在途 poll 与缓冲照旧（它仍是这个实例的）。
    SameInstance,
}

impl Reregister {
    /// 由回执的 `(ok, err)` 定形（随行句柄律下只会是 ok=1 或 err=3；其余按新实例从严）。
    pub fn from_ack(ok: bool, err: u32) -> Self {
        if !ok && err == 3 {
            Reregister::SameInstance
        } else {
            Reregister::NewInstance
        }
    }
}

/// 路由器（LoopHost 持有；通道收发在 frameloop）。
pub struct Router {
    /// 手势粘滞锁定（feeder 槽位；None = 无在途手势）。抬起或取消解锁。
    pub gesture: Option<usize>,
    /// feeder 表。
    pub feeders: [Option<Feeder>; FEEDERS_MAX],
    seq: u32,
}

impl Router {
    pub fn new() -> Self {
        Router { gesture: None, feeders: [const { None }; FEEDERS_MAX], seq: 0 }
    }

    pub fn has_feeders(&self) -> bool {
        self.feeders.iter().any(|f| f.is_some())
    }

    /// 前台 feeder（最近登记者）攒着没投出去的事件数（带内帧让路的判据之一：应用还没拉完就
    /// 不出帧）。只计前台那一个：feeder 不随应用退出摘除，死应用留下的 feeder 里攒着的旧事件
    /// 不该把下一个前台的时钟与呼吸灯卡住。
    pub fn fg_backlog(&self) -> usize {
        self.newest().and_then(|i| self.feeders[i].as_ref()).map_or(0, |f| f.buffered())
    }

    /// 清掉各 feeder 的两路缓冲（离前台时调：前台真值变空后事件不再投给任何 feeder，攒着的
    /// 都是给刚刚那个应用的，它再回来时送过去就是幻影输入；在途 poll 留着——一问一答要配平）。
    pub fn clear_buffers(&mut self) {
        for f in self.feeders.iter_mut().flatten() {
            f.clear();
        }
    }

    /// 最近登记的活 feeder 槽位（前台 feeder：v1 里只有启动器拉起应用、同一时刻至多一个
    /// 应用在前台，最近一次拉起成功或重开的那个应用就是前台应用）。None = 表空。
    pub fn newest(&self) -> Option<usize> {
        let mut best: Option<(usize, u32)> = None;
        for (i, f) in self.feeders.iter().enumerate() {
            if let Some(f) = f {
                if best.map_or(true, |(_, s)| f.seq > s) {
                    best = Some((i, f.seq));
                }
            }
        }
        best.map(|(i, _)| i)
    }

    /// 登记 feeder：同 id 已在表 = 原槽换新句柄（`how` 定在途 poll 与缓冲的去留，见
    /// [`Reregister`]）；否则入空槽；表满 = 最早登记者让位。返回被换下的句柄给调用方关。
    pub fn register(&mut self, id: &[u8], h: Handle, how: Reregister) -> Register {
        self.seq = self.seq.wrapping_add(1).max(1);
        let seq = self.seq;
        if let Some(k) = self.feeders.iter().position(|s| s.as_ref().is_some_and(|f| f.matches(id))) {
            let f = self.feeders[k].as_mut().unwrap();
            let old = f.h;
            f.h = h;
            f.seq = seq;
            if how == Reregister::NewInstance {
                // 旧实例死时留下的驻留 poll 若留着，新实例的首个 poll 一到就被顶成「在途」、
                // 到点多答一枚没人等的 EAGAIN——应用从此永远多一条应答、一来一回空转。
                f.abandon();
                if self.gesture == Some(k) {
                    self.gesture = None;
                }
            }
            return Register::Replaced(old);
        }
        if let Some(slot) = self.feeders.iter_mut().find(|s| s.is_none()) {
            *slot = Some(Feeder::new(id, h, seq));
            return Register::New;
        }
        let (victim, _) = (0..FEEDERS_MAX).fold((0usize, u32::MAX), |acc, i| {
            let s = self.feeders[i].as_ref().map_or(u32::MAX, |f| f.seq);
            if s < acc.1 {
                (i, s)
            } else {
                acc
            }
        });
        let old = self.feeders[victim].as_ref().map_or(0, |f| f.h);
        self.feeders[victim] = Some(Feeder::new(id, h, seq));
        if self.gesture == Some(victim) {
            self.gesture = None;
        }
        Register::Evicted(old)
    }

    /// 摘除槽位，返回它的句柄（调用方关掉；None = 槽本就空）。锁定者被摘 = 手势中断回落启动器。
    pub fn remove(&mut self, i: usize) -> Option<Handle> {
        let f = self.feeders.get_mut(i)?.take()?;
        if self.gesture == Some(i) {
            self.gesture = None;
        }
        Some(f.h)
    }

    /// 手势收口（前台真值变空时调）：清粘滞。feeder 留表。
    pub fn drop_gesture(&mut self) {
        self.gesture = None;
    }

    /// 路由判定：`fg` = 前台真值非空（调用方给）；`in_content` = 按下点落在前台窗有效矩形
    /// 内（调用方按最近一次表快照算）。返回承接事件的 feeder 槽位；None = 归启动器。
    /// 手势粘滞：锁定期间一切阶段都投锁定者，抬起或取消后解锁；未锁定时只有内容带里的
    /// 按下才开锁。
    pub fn route(&mut self, fg: bool, phase: u8, in_content: bool) -> Option<usize> {
        if !fg || !self.has_feeders() {
            return None;
        }
        if let Some(i) = self.gesture {
            if self.feeders[i].is_some() {
                if phase == gp::PHASE_UP || phase == gp::PHASE_CANCEL {
                    self.gesture = None;
                }
                return Some(i);
            }
            self.gesture = None;
        }
        if phase == gp::PHASE_DOWN && in_content {
            let k = self.newest()?;
            self.gesture = Some(k);
            return Some(k);
        }
        None
    }

    /// 收到一个 INPUT_POLL 的状态迁移（纯函数；通道收发在 frameloop）：按 [`poll_act`]——缓冲有货
    /// = 把刚到的 poll 记成在途并返回 [`PollTake::Reply`]（调用方随即 flush 发出，发成功即清）；否则
    /// = 驻留（顶替时旧的随之作废、不补答）并返回 [`PollTake::Parked`]。槽空 = None。
    pub fn take_poll(&mut self, i: usize, max_events: u8, t_now: u64) -> Option<PollTake> {
        let f = self.feeders.get_mut(i)?.as_mut()?;
        let reply = match poll_act(f.poll, f.buffered()) {
            PollAct::ReplyBuffered => PollTake::Reply,
            PollAct::Park | PollAct::Supersede => PollTake::Parked,
        };
        f.poll = Some(ParkedPoll { max_events, deadline_ns: park_deadline(t_now) });
        Some(reply)
    }

    /// 最早到期的驻留 poll 的期限（进泵的等待帽，准时醒才答得上）。
    pub fn earliest_deadline(&self) -> Option<u64> {
        self.feeders
            .iter()
            .flatten()
            .filter_map(|f| f.poll)
            .map(|p| p.deadline_ns)
            .min()
    }

    /// 各 feeder 的通道端（进泵的等待集：应用一发 INPUT_POLL 就醒）。
    pub fn wake_handles(&self, out: &mut [Handle; FEEDERS_MAX]) -> usize {
        let mut n = 0;
        for f in self.feeders.iter().flatten() {
            if n == out.len() {
                break;
            }
            out[n] = f.h;
            n += 1;
        }
        n
    }
}

impl Default for Router {
    fn default() -> Self {
        Self::new()
    }
}

/// 屏幕坐标 → 窗内坐标：减去前台窗有效矩形的原点，负值取 0；历史采样同换。
pub fn to_window(ev: &gp::PointerEvent, ox: u32, oy: u32) -> gp::PointerEvent {
    let mut w = *ev;
    w.x = ev.x.saturating_sub(ox);
    w.y = ev.y.saturating_sub(oy);
    for s in w.history.iter_mut() {
        s.x = s.x.saturating_sub(ox);
        s.y = s.y.saturating_sub(oy);
    }
    w
}

/// 点 `(x, y)` 是否落在半开矩形 `[rx, rx+rw) × [ry, ry+rh)` 内。
pub fn in_rect(x: u32, y: u32, rect: (u16, u16, u16, u16)) -> bool {
    let (rx, ry, rw, rh) = (rect.0 as u32, rect.1 as u32, rect.2 as u32, rect.3 as u32);
    x >= rx && x < rx.saturating_add(rw) && y >= ry && y < ry.saturating_add(rh)
}

/// 输入路由用的两件几何（系统栏与安全区契约）：`(安全矩形, 窗内坐标原点)`。
/// 安全矩形 = 前台窗有效矩形减去系统下发的四边安全区——落在里面的按下才归应用，落在
/// 状态栏与导航带里的归启动器；窗内坐标原点恒取有效矩形原点（铺到边窗的矩形是整屏，
/// 原点 `(0, 0)`，坐标不用换）。安全区全零的避让窗：安全矩形就是有效矩形（与旧路逐值
/// 相同）。安全区比窗还大时宽高夹到 0（整窗都归系统）。
/// G3 刀 1：铰链带避让——把有效区分成铰链上、下两半（各自再减四边 inset）。
/// 无铰链（`hinge.h == 0`）= 上半是整个 `route_geom` 的结果、下半 `None`。
/// 铰链带与有效区不相交（带在区外）= 同无铰链。姿态（刀 2，统一约定 0 = 合上、180 = 展开）：
/// 只有**半开**才切两半——展平时铰链只是缝、合上时内屏不该收输入（上游换屏）。
pub fn route_panels(eff: (u16, u16, u16, u16), ins: gp::WmInsets) -> [Option<(u16, u16, u16, u16)>; 2] {
    let (x, y, w, h) = (eff.0 as u32, eff.1 as u32, eff.2 as u32, eff.3 as u32);
    let (hy, hh) = (u32::from(ins.hinge.y), u32::from(ins.hinge.h));
    if gp::fold_posture(&ins.hinge) != gp::FoldPosture::Half || hh == 0 || hy + hh <= y || hy >= y.saturating_add(h) {
        return [Some(route_geom(eff, ins).0), None];
    }
    let top_h = hy.saturating_sub(y);
    let bot_y = hy + hh;
    let bot_h = (y + h).saturating_sub(bot_y);
    // 上半不贴屏底——不减 nav/ime；下半不贴屏顶——不减 status_top。左右 cutout 两半都减。
    let top_ins = gp::WmInsets { nav_bottom: 0, ime_bottom: 0, hinge: gp::HINGE_NONE, ..ins };
    let bot_ins = gp::WmInsets { status_top: 0, hinge: gp::HINGE_NONE, ..ins };
    let mut out = [None, None];
    if top_h > 0 {
        out[0] = Some(route_geom((x as u16, y as u16, w as u16, top_h as u16), top_ins).0);
    }
    if bot_h > 0 {
        out[1] = Some(route_geom((x as u16, bot_y as u16, w as u16, bot_h as u16), bot_ins).0);
    }
    out
}

pub fn route_geom(eff: (u16, u16, u16, u16), ins: gp::WmInsets) -> ((u16, u16, u16, u16), (u32, u32)) {
    let (x, y, w, h) = (eff.0 as u32, eff.1 as u32, eff.2 as u32, eff.3 as u32);
    let insets = berry_ui::Insets::from(ins);
    let sx = x.saturating_add(insets.left).min(u16::MAX as u32);
    let sy = y.saturating_add(insets.top).min(u16::MAX as u32);
    let sw = w.saturating_sub(insets.left.saturating_add(insets.right));
    let sh = h.saturating_sub(insets.top.saturating_add(insets.bottom));
    ((sx as u16, sy as u16, sw as u16, sh as u16), (x, y))
}

/// APP_SPAWN 回执的随行句柄取舍（随行句柄律，`berry-appproto` 模块头）：回执合法且按律该带
/// （ok=1 或 err=3，[`ap::spawn_ack_carries_handle`]）且恰好随行一枚 → 留 `rhs[0]`（登记进路由
/// 表）；其余（失败回执、畸形回执、随行 0 枚或 2 枚以上——协议违例）一律不留，调用方把随行的
/// 全部关掉。
pub fn ack_feed_handle(ack: Option<(bool, u32)>, nh: usize) -> Option<usize> {
    match ack {
        Some((ok, err)) if ap::spawn_ack_carries_handle(ok, err) && nh == 1 => Some(0),
        _ => None,
    }
}

/// 零值指针事件（缓冲的定容初始化——非语义面）。
pub const fn zero_event() -> gp::PointerEvent {
    gp::PointerEvent {
        phase: 0,
        device_id: 0,
        buttons: 0,
        flags: 0,
        pointer_id: 0,
        timestamp_ns: 0,
        x: 0,
        y: 0,
        pressure: 0,
        contact_major: 0,
        contact_minor: 0,
        history: [gp::Sample { timestamp_ns: 0, x: 0, y: 0 }; gp::INPUT_SAMPLES_MAX - 1],
        history_len: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 竖屏 1080×1920 的前台窗有效矩形（`0,117+1088x1668`——窗表项）。
    const RECT: (u16, u16, u16, u16) = (0, 117, 1088, 1668);

    fn ev(phase: u8, x: u32, y: u32) -> gp::PointerEvent {
        let mut e = zero_event();
        e.phase = phase;
        e.device_id = gp::DEV_POINTER;
        e.pointer_id = 1;
        e.timestamp_ns = 1_000_000;
        e.x = x;
        e.y = y;
        e.buttons = if phase == gp::PHASE_DOWN || phase == gp::PHASE_MOVE { gp::BUTTON_L } else { 0 };
        e.pressure = 500;
        e
    }

    /// 表空：前台真值不论真假，一切归启动器。
    #[test]
    fn empty_table_routes_everything_to_launcher() {
        let mut r = Router::new();
        assert_eq!(r.route(false, gp::PHASE_DOWN, true), None);
        assert_eq!(r.route(true, gp::PHASE_DOWN, true), None);
        assert_eq!(r.route(true, gp::PHASE_MOVE, true), None);
        assert_eq!(r.gesture, None);
    }

    /// 路由真值表：前台空 → 启动器；前台有 feeder：内容带按下 → 最近登记者，带外按下 →
    /// 启动器；粘滞期带内的 MOVE/UP 仍投锁定者，UP 之后解锁；CANCEL 也解锁；未锁定时
    /// MOVE/UP（按下丢了）归启动器。
    #[test]
    fn route_truth_table() {
        let mut r = Router::new();
        assert_eq!(r.register(b"BROWSER", 90, Reregister::NewInstance), Register::New);
        // 前台空：内容带按下也归启动器。
        assert_eq!(r.route(false, gp::PHASE_DOWN, true), None);
        assert_eq!(r.gesture, None);
        // 前台有应用：内容带按下归最近登记者。
        assert_eq!(r.route(true, gp::PHASE_DOWN, true), Some(0));
        assert_eq!(r.gesture, Some(0));
        assert_eq!(r.route(true, gp::PHASE_MOVE, false), Some(0));
        assert_eq!(r.route(true, gp::PHASE_UP, true), Some(0));
        assert_eq!(r.gesture, None);
        // 导航带里的按下（带外）归启动器，不开锁；其后的 MOVE/UP 也归启动器。
        assert_eq!(r.route(true, gp::PHASE_DOWN, false), None);
        assert_eq!(r.gesture, None);
        assert_eq!(r.route(true, gp::PHASE_MOVE, true), None);
        assert_eq!(r.route(true, gp::PHASE_UP, true), None);
        // 粘滞到取消。
        assert_eq!(r.route(true, gp::PHASE_DOWN, true), Some(0));
        assert_eq!(r.route(true, gp::PHASE_CANCEL, false), Some(0));
        assert_eq!(r.gesture, None);
    }

    /// 内容带 = 前台窗有效矩形：竖屏矩形 `[0,1088) × [117,1785)`；状态栏与导航带里的点不在带内。
    #[test]
    fn content_rect_matches_foreground_window() {
        assert!(in_rect(540, 117, RECT)); // 内容带首行
        assert!(in_rect(540, 1784, RECT)); // 内容带末行
        assert!(in_rect(0, 1000, RECT) && in_rect(1087, 1000, RECT));
        assert!(!in_rect(540, 116, RECT)); // 状态栏末行
        assert!(!in_rect(540, 1785, RECT)); // 导航带首行
        assert!(!in_rect(540, 1852, RECT)); // 导航键
        assert!(!in_rect(1088, 1000, RECT)); // 右缘外
    }

    /// 最近登记者 = 登记序最大者（不是槽位最大者）：BROWSER 后登记 FILES，再重登记
    /// BROWSER（同 id 换句柄）之后前台 feeder 回到 BROWSER 的槽。
    #[test]
    fn newest_is_most_recently_registered() {
        let mut r = Router::new();
        assert_eq!(r.register(b"BROWSER", 90, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"FILES", 91, Reregister::NewInstance), Register::New);
        assert_eq!(r.newest(), Some(1));
        assert_eq!(r.register(b"BROWSER", 92, Reregister::NewInstance), Register::Replaced(90));
        assert_eq!(r.newest(), Some(0));
        assert_eq!(r.feeders[0].as_ref().unwrap().h, 92);
        assert_eq!(r.route(true, gp::PHASE_DOWN, true), Some(0));
    }

    /// 重复登记换新柄；同实例 dup（err=3）留着在途 poll；表满时最早登记者让位（句柄交回调用方关）。
    #[test]
    fn register_replaces_and_evicts_oldest() {
        let mut r = Router::new();
        assert_eq!(r.register(b"A", 10, Reregister::NewInstance), Register::New);
        r.feeders[0].as_mut().unwrap().poll = Some(ParkedPoll { max_events: 3, deadline_ns: 50 });
        assert_eq!(r.register(b"B", 11, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"C", 12, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"D", 13, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"E", 14, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"F", 15, Reregister::NewInstance), Register::New);
        // 同实例 dup（err=3，同一条通道）：旧柄 10 交回，在途 poll 仍在——它仍是这个实例的。
        assert_eq!(r.register(b"A", 16, Reregister::SameInstance), Register::Replaced(10));
        assert_eq!(r.feeders[0].as_ref().unwrap().poll, Some(ParkedPoll { max_events: 3, deadline_ns: 50 }));
        assert_eq!(r.feeders[0].as_ref().unwrap().h, 16);
        // 表满（6 槽）：最早登记者是 B（A 刚重登记过）。
        assert_eq!(r.register(b"G", 17, Reregister::NewInstance), Register::Evicted(11));
        assert!(r.feeders.iter().flatten().all(|f| !f.matches(b"B")));
        assert_eq!(r.feeders.iter().flatten().count(), FEEDERS_MAX);
        assert_eq!(r.newest(), Some(1)); // G 落在 B 让出的槽 1
        // 让位者的手势锁定随之解除。
        r.gesture = Some(2);
        assert_eq!(r.register(b"H", 18, Reregister::NewInstance), Register::Evicted(12));
        assert_eq!(r.gesture, None);
    }

    /// 新实例重登记（ok=1）：旧实例死时留下的在途 poll、缓冲与手势锁定一并作废——留着的话新实例
    /// 的首个 poll 立刻被顶成在途、到点多答一枚没人等的 EAGAIN（空转形），缓冲里留给旧实例的
    /// 事件会成了新实例的幻影输入。
    #[test]
    fn register_new_instance_abandons_stale_poll_buffer_and_gesture() {
        let mut r = Router::new();
        assert_eq!(r.register(b"A", 10, Reregister::NewInstance), Register::New);
        let f = r.feeders[0].as_mut().unwrap();
        f.poll = Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(1_000) });
        f.push(ev(gp::PHASE_DOWN, 5, 5));
        r.gesture = Some(0);
        assert_eq!(r.register(b"A", 11, Reregister::NewInstance), Register::Replaced(10));
        let f = r.feeders[0].as_ref().unwrap();
        assert_eq!(f.h, 11);
        assert_eq!(f.poll, None, "新实例：旧实例的驻留 poll 作废");
        assert_eq!(f.buffered(), 0, "新实例：留给旧实例的事件作废");
        assert_eq!(r.gesture, None, "新实例：手势锁定解除");
        assert_eq!(r.earliest_deadline(), None);
        // 新实例的首个 poll 落 Park（不是顶替、更不会得 EAGAIN）。
        assert_eq!(poll_act(f.poll, f.buffered()), PollAct::Park);
    }

    /// 再登记定形：ok=1 = 新实例；err=3 = 同实例；其余回执按新实例从严。
    #[test]
    fn reregister_from_ack() {
        assert_eq!(Reregister::from_ack(true, 0), Reregister::NewInstance);
        assert_eq!(Reregister::from_ack(false, 3), Reregister::SameInstance);
        assert_eq!(Reregister::from_ack(false, 1), Reregister::NewInstance);
        assert_eq!(Reregister::from_ack(false, 0), Reregister::NewInstance);
    }

    /// 摘除：返回句柄；锁定者被摘 = 手势回落。
    #[test]
    fn remove_returns_handle_and_drops_gesture() {
        let mut r = Router::new();
        assert_eq!(r.register(b"A", 10, Reregister::NewInstance), Register::New);
        r.gesture = Some(0);
        assert_eq!(r.remove(0), Some(10));
        assert_eq!(r.gesture, None);
        assert_eq!(r.remove(0), None);
        assert!(!r.has_feeders());
        assert_eq!(r.route(true, gp::PHASE_DOWN, true), None);
    }

    /// 指针环：先进先出；满丢最旧；peek 不弹出、pop_n 才弹。
    #[test]
    fn buffer_fifo_and_drop_oldest() {
        let mut f = Feeder::new(b"A", 7, 1);
        for i in 0..FEED_BUF {
            assert_eq!(f.push(ev(gp::PHASE_MOVE, 100 + i as u32, 200)), Pushed::Ok, "没满不丢");
        }
        // 满了再压：丢最旧的指针事件，push 报 PointerEvicted（调用方打有帽的诊断）。
        assert_eq!(f.push(ev(gp::PHASE_MOVE, 104, 200)), Pushed::PointerEvicted);
        assert_eq!(f.push(ev(gp::PHASE_MOVE, 105, 200)), Pushed::PointerEvicted);
        assert_eq!(f.buffered(), FEED_BUF);
        let mut out = [zero_event(); gp::INPUT_EVENTS_MAX];
        assert_eq!(f.peek(&mut out, 3), 3);
        assert_eq!((out[0].x, out[1].x, out[2].x), (102, 103, 104)); // 最旧两条已丢
        assert_eq!(f.buffered(), FEED_BUF); // peek 不弹
        f.pop_n(3);
        assert_eq!(f.buffered(), 1);
        assert_eq!(f.peek(&mut out, 3), 1);
        assert_eq!(out[0].x, 105);
        // 批帽 = INPUT_EVENTS_MAX 与请求 max_events 取小。
        f.push(ev(gp::PHASE_MOVE, 1, 1));
        f.push(ev(gp::PHASE_MOVE, 2, 2));
        f.push(ev(gp::PHASE_MOVE, 3, 3));
        assert_eq!(f.buffered(), 4);
        assert_eq!(f.peek(&mut out, 1), 1);
        assert_eq!(f.peek(&mut out, 3), 3);
        f.clear();
        assert_eq!(f.buffered(), 0);
    }

    fn key(ts_ns: u64, b: u8) -> gp::PointerEvent {
        let mut e = zero_event();
        e.phase = gp::PHASE_DOWN;
        e.device_id = gp::DEV_KEYBOARD;
        e.timestamp_ns = ts_ns;
        e.x = b as u32;
        e
    }

    /// 键盘队列：先进先出、深 FEED_KEYS；应用二十多毫秒不来拉、最快节奏每毫秒一键地灌四十枚，
    /// 一枚不丢、次序不变；只有队列里全是键且已满才丢刚到的那一枚（永不摘最老）。
    #[test]
    fn key_queue_is_deep_fifo_and_never_drops_oldest() {
        let mut f = Feeder::new(b"A", 7, 1);
        assert_eq!(FEED_KEYS, 1024);
        for b in 0u8..40 {
            assert_eq!(f.push(key(1_000_000 + b as u64 * 1_000_000, b'a' + b)), Pushed::Ok);
        }
        assert_eq!(f.buffered(), 40, "旧实现（4 深丢最老）在这里已经丢了 36 枚");
        let mut out = [zero_event(); gp::INPUT_EVENTS_MAX];
        // 分批取出（每批 max_events=3），逐枚按原序。
        let mut expect = b'a';
        while f.buffered() > 0 {
            let k = f.peek(&mut out, 3);
            assert!(k > 0 && k <= 3);
            for e in out[..k].iter() {
                assert_eq!(e.device_id, gp::DEV_KEYBOARD);
                assert_eq!(e.x as u8, expect, "键序不变");
                expect += 1;
            }
            f.pop_n(k);
        }
        assert_eq!(expect, b'a' + 40);
        // 灌满：前 FEED_KEYS 枚都在，第 FEED_KEYS+1 枚被拒（丢最新），最老的一枚仍在队头；按需增长，不预分配。
        let mut f = Feeder::new(b"A", 7, 1);
        assert_eq!(f.keys.capacity(), 0, "不预分配");
        for i in 0..FEED_KEYS {
            assert_eq!(f.push(key(1_000_000 + i as u64 * 1_000_000, (i % 26) as u8 + b'a')), Pushed::Ok);
        }
        assert_eq!(f.push(key(9_000_000_000, b'Z')), Pushed::KeyDropped);
        assert_eq!(f.buffered(), FEED_KEYS);
        assert_eq!(f.peek(&mut out, 1), 1);
        assert_eq!(out[0].x as u8, b'a', "满了也不摘最老");
        assert!(f.keys.capacity() <= 4 * FEED_KEYS, "增长有帽：{}", f.keys.capacity());
    }

    /// 两路归并：应答批按事件时戳把指针与键盘合成 inputd 出队的原序（同戳指针先出）；pop_n
    /// 弹出的恰是 peek 给出的那几枚；指针环满时丢的只是指针事件，键盘一枚不少。
    #[test]
    fn peek_and_pop_merge_pointer_and_keys_by_timestamp() {
        let mut f = Feeder::new(b"A", 7, 1);
        assert_eq!(f.push(key(300, b'k')), Pushed::Ok);
        let mut p1 = ev(gp::PHASE_DOWN, 10, 10);
        p1.timestamp_ns = 100;
        let mut p2 = ev(gp::PHASE_UP, 12, 12);
        p2.timestamp_ns = 200;
        let mut p3 = ev(gp::PHASE_MOVE, 11, 11);
        p3.timestamp_ns = 400;
        assert_eq!(f.push(p1), Pushed::Ok);
        assert_eq!(f.push(p2), Pushed::Ok);
        assert_eq!(f.push(p3), Pushed::Ok);
        let mut out = [zero_event(); gp::INPUT_EVENTS_MAX];
        assert_eq!(f.peek(&mut out, 3), 3);
        // 时戳序：p1(100) p2(200) k(300) p3(400)——首批 3 枚。
        assert_eq!((out[0].x, out[1].x, out[2].x), (10, 12, b'k' as u32));
        f.pop_n(3);
        assert_eq!(f.buffered(), 1);
        assert_eq!(f.peek(&mut out, 3), 1);
        assert_eq!(out[0].x, 11);
        f.pop_n(5); // 超量弹：只弹剩下的
        assert_eq!(f.buffered(), 0);
        // 指针环满：丢的是最旧的两条指针（时戳 100、110），键都在。归并序：120 130 'x' 140 'y' 150。
        let mut f = Feeder::new(b"A", 7, 1);
        for i in 0..FEED_BUF + 2 {
            let mut p = ev(gp::PHASE_MOVE, i as u32, 1);
            p.timestamp_ns = 100 + i as u64 * 10;
            f.push(p);
        }
        assert_eq!(f.push(key(135, b'x')), Pushed::Ok);
        assert_eq!(f.push(key(145, b'y')), Pushed::Ok);
        assert_eq!(f.buffered(), FEED_BUF + 2);
        assert_eq!(f.peek(&mut out, 3), 3);
        assert_eq!((out[0].x, out[1].x, out[2].x), (2, 3, b'x' as u32));
        f.pop_n(3);
        assert_eq!(f.buffered(), 3);
        assert_eq!(f.peek(&mut out, 3), 3);
        assert_eq!((out[0].x, out[1].x, out[2].x), (4, b'y' as u32, 5));
        f.pop_n(1); // 弹最老的一枚：是指针 140，键盘那枚还在
        assert_eq!((f.n_ptr, f.keys.len()), (1, 1));
        assert_eq!(f.peek(&mut out, 3), 2);
        assert_eq!((out[0].x, out[1].x), (b'y' as u32, 5));
        f.pop_n(5); // 超量：两路都弹空
        assert_eq!(f.buffered(), 0);
    }

    /// 前台态带内帧让路：攒着事件不让；最近一次投递起没静满 BAND_QUIET_NS 不让；静满了、
    /// 没攒着就让；还没投过事件（本次前台态）就让。让路后的再看时刻 = 投递与现在里较晚的那个
    /// 加静默窗。
    #[test]
    fn band_may_draw_only_when_input_is_quiet() {
        assert_eq!(BAND_QUIET_NS, 60_000_000);
        assert!(band_may_draw(0, None, 0));
        assert_eq!(band_retry_at(5, None, 0), Some(BAND_QUIET_NS + 5));
        assert!(!band_may_draw(10_000, Some(10_000), 0), "刚投过");
        assert!(!band_may_draw(BAND_QUIET_NS - 1, Some(0), 0), "静默窗差一纳秒");
        assert!(band_may_draw(BAND_QUIET_NS, Some(0), 0), "静满");
        assert!(!band_may_draw(10_000_000_000, Some(0), 1), "静了很久但 feeder 还攒着事件");
        assert!(!band_may_draw(50_000_000, Some(10_000_000), 3), "攒着且没静满");
        assert_eq!(band_retry_at(10_000, Some(10_000), 0), Some(10_000 + BAND_QUIET_NS));
        assert_eq!(band_retry_at(100_000_000, Some(10_000), 0), Some(160_000_000), "投递隔久了只因没静满才让路：从现在起算");
        assert_eq!(band_retry_at(100_000_000, Some(10_000), 3), None, "只因攒着事件让路：不定时，应用来拉时再评估");
        assert_eq!(band_retry_at(50_000_000, Some(10_000_000), 1), None, "攒着且没静满：也不定时（静满了若还攒着照样让路，定时只会空转）");
    }

    /// 路由器的前台攒积计数：只计最近登记的那个 feeder——旧应用（已退出、feeder 留表）攒着的
    /// 事件不计，否则下一个前台态的带内帧会被死应用的旧事件一直让路。
    #[test]
    fn router_fg_backlog_counts_only_the_newest_feeder() {
        let mut r = Router::new();
        assert_eq!(r.fg_backlog(), 0);
        assert_eq!(r.register(b"A", 10, Reregister::NewInstance), Register::New);
        r.feeders[0].as_mut().unwrap().push(key(1, b'a'));
        r.feeders[0].as_mut().unwrap().push(key(2, b'b'));
        assert_eq!(r.fg_backlog(), 2, "只有 A 时它就是前台");
        // B 后来居上成为前台；A 死了但 feeder 留表、还攒着两枚旧键——不计。
        assert_eq!(r.register(b"B", 11, Reregister::NewInstance), Register::New);
        assert_eq!(r.fg_backlog(), 0);
        r.feeders[1].as_mut().unwrap().push(key(3, b'c'));
        assert_eq!(r.fg_backlog(), 1);
        r.feeders[1].as_mut().unwrap().pop_n(1);
        assert_eq!(r.fg_backlog(), 0);
        // B 的通道硬错被摘：前台回到 A，这时才计 A 攒着的。
        assert_eq!(r.remove(1), Some(11));
        assert_eq!(r.fg_backlog(), 2);
        // 离前台清缓冲：两路都清，在途 poll 留着（一问一答配平）。
        assert_eq!(r.register(b"C", 12, Reregister::NewInstance), Register::New);
        r.feeders[1].as_mut().unwrap().poll = Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(1_000) });
        r.feeders[1].as_mut().unwrap().push(ev(gp::PHASE_DOWN, 1, 1));
        r.clear_buffers();
        assert_eq!(r.feeders.iter().flatten().map(|f| f.buffered()).sum::<usize>(), 0);
        assert_eq!(r.feeders[1].as_ref().unwrap().poll, Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(1_000) }));
    }

    /// 代答节拍：无在途 poll 时缓冲空即驻留（期限 = 现在 + 30 秒）、缓冲非空即答；在途
    /// poll 未答时——缓冲空即顶替（旧的静默作废、不发任何应答），缓冲非空仍立刻答；到期
    /// 的在途 poll 判到期。
    #[test]
    fn poll_park_deadline_and_extra_polls() {
        assert_eq!(POLL_PARK_CAP_NS, 30_000_000_000);
        assert_eq!(poll_act(None, 0), PollAct::Park);
        assert_eq!(poll_act(None, 2), PollAct::ReplyBuffered);
        let p = ParkedPoll { max_events: 3, deadline_ns: park_deadline(1_000) };
        assert_eq!(p.deadline_ns, 1_000 + 30_000_000_000);
        // 在途 poll 还在、又来一个：缓冲空 = 顶替（不是答空批）；缓冲有货 = 立刻答。
        assert_eq!(poll_act(Some(p), 0), PollAct::Supersede);
        assert_eq!(poll_act(Some(p), 2), PollAct::ReplyBuffered);
        assert!(!park_expired(p, p.deadline_ns - 1));
        assert!(park_expired(p, p.deadline_ns));
        assert!(park_expired(p, p.deadline_ns + 1));
    }

    /// 收到 poll 的状态迁移：缓冲有货 → Reply 且刚到的 poll 在席（flush 据它取 max_events）；缓冲空 →
    /// Parked，不论是否有旧 poll 在席（顶替不补答）；槽空 → None。
    #[test]
    fn take_poll_replies_only_when_buffered() {
        let mut r = Router::new();
        assert_eq!(r.register(b"A", 10, Reregister::NewInstance), Register::New);
        assert_eq!(r.take_poll(0, 3, 1_000), Some(PollTake::Parked));
        assert_eq!(r.feeders[0].as_ref().unwrap().poll, Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(1_000) }));
        // 旧 poll 在席、缓冲有货、新 poll（max_events=1）到 → Reply，且在席的是新 poll（max_events=1）。
        r.feeders[0].as_mut().unwrap().push(ev(gp::PHASE_DOWN, 1, 1));
        assert_eq!(r.take_poll(0, 1, 2_000), Some(PollTake::Reply));
        assert_eq!(r.feeders[0].as_ref().unwrap().poll, Some(ParkedPoll { max_events: 1, deadline_ns: park_deadline(2_000) }));
        // 调用方 flush 发出成功：在席 poll 清、已答的一条弹出（缓冲随之空）。
        {
            let f = r.feeders[0].as_mut().unwrap();
            f.poll = None;
            f.pop_n(1);
        }
        assert_eq!(r.feeders[0].as_ref().unwrap().buffered(), 0);
        // 旧 poll 不在席、缓冲空、新 poll 到 → Parked（驻留）。
        assert_eq!(r.take_poll(0, 3, 2_500), Some(PollTake::Parked));
        assert_eq!(r.feeders[0].as_ref().unwrap().poll, Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(2_500) }));
        // 旧 poll 在席（未到期）、缓冲空、新 poll 到 → Parked（顶替：旧的静默作废，不补答）；在席的换成新的。
        assert_eq!(r.take_poll(0, 2, 3_000), Some(PollTake::Parked));
        assert_eq!(r.feeders[0].as_ref().unwrap().poll, Some(ParkedPoll { max_events: 2, deadline_ns: park_deadline(3_000) }));
        assert_eq!(r.take_poll(1, 3, 3_000), None);
    }

    /// 一问一答配平（联合节拍，照 frameloop `feed_service` 的控制流）：应用单在途；启动器每拍先收
    /// poll（按 [`poll_act`] 处置）、再把到期的驻留 poll 答 EAGAIN。首实例一个 poll 驻留后 5 秒死
    /// 掉（驻留 poll 留在 feeder 里），新实例以 ok=1 重登记后活 200 秒。量新实例发的 poll 数与启动
    /// 器答给它的次数：两者相等且只是个位数（30 秒驻留节拍）——新实例登记作废旧 poll，顶替路不发
    /// 应答，哪一条都不再多答一枚没人等的 EAGAIN。
    #[test]
    fn relaunch_keeps_one_poll_one_reply_and_park_cadence() {
        const STEP: u64 = 1_000_000;
        let mut r = Router::new();
        assert_eq!(r.register(b"A", 10, Reregister::NewInstance), Register::New);
        // 首实例：一个 poll 驻留，5 秒后进程死（通道端随进程销毁；启动器的 feeder 留表）。
        r.feeders[0].as_mut().unwrap().poll = Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(0) });
        // 新实例（ok=1）：登记即作废旧的驻留 poll。
        assert_eq!(r.register(b"A", 11, Reregister::NewInstance), Register::Replaced(10));
        assert_eq!(r.feeders[0].as_ref().unwrap().poll, None);
        let mut polls = 0u32;
        let mut replies = 0u32;
        let mut waiting = false; // 应用有在途 poll 未答
        let mut queue = 0u32; // 通道里在途的 poll（下一拍到启动器）
        let base = 5_000 * STEP;
        for k in 0..200_000u64 {
            let t = base + k * STEP;
            if !waiting {
                polls += 1;
                queue += 1;
                waiting = true;
            }
            if queue > 0 {
                queue -= 1;
                match poll_act(r.feeders[0].as_ref().unwrap().poll, 0) {
                    PollAct::Park | PollAct::Supersede => {
                        r.feeders[0].as_mut().unwrap().poll = Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(t) });
                    }
                    PollAct::ReplyBuffered => unreachable!("缓冲为空"),
                }
            }
            if r.feeders[0].as_ref().unwrap().poll.is_some_and(|p| park_expired(p, t)) {
                r.feeders[0].as_mut().unwrap().poll = None;
                replies += 1;
                waiting = false;
            }
            assert!(replies <= polls, "应答多于 poll（第 {} 拍）", k);
        }
        assert_eq!(replies + 1, polls, "每个 poll 恰答一次（最后一个还在驻留）：polls={} replies={}", polls, replies);
        assert!(polls <= 8, "200 秒里新实例只该按 30 秒驻留节拍发个位数 poll，实得 {}", polls);
    }

    /// stale-reset 形：应用等不及（60 秒）排空重挂，新 poll 到达时旧的还驻留——旧的静默作废、新的
    /// 驻留，启动器不发任何应答；旧期限不再补答（它的期限已随作废消失，补答只会错记到新 poll 头上）。
    #[test]
    fn stale_reset_repoll_supersedes_without_reply() {
        const STEP: u64 = 1_000_000;
        let mut r = Router::new();
        assert_eq!(r.register(b"A", 10, Reregister::NewInstance), Register::New);
        let t0 = 1_000 * STEP;
        // 首个 poll 驻留 30 秒。
        assert_eq!(poll_act(None, 0), PollAct::Park);
        r.feeders[0].as_mut().unwrap().poll = Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(t0) });
        // 应用 60 秒后 stale-reset 重挂：旧 poll 仍驻留（期限已过但启动器那一拍还没轮到它）——顶替。
        let t1 = t0 + 60 * 1_000 * STEP;
        assert!(park_expired(r.feeders[0].as_ref().unwrap().poll.unwrap(), t1));
        assert_eq!(poll_act(r.feeders[0].as_ref().unwrap().poll, 0), PollAct::Supersede);
        r.feeders[0].as_mut().unwrap().poll = Some(ParkedPoll { max_events: 3, deadline_ns: park_deadline(t1) });
        // 旧期限不再补答：最早的到期期限是新 poll 的 t1 + 30 秒。
        assert_eq!(r.earliest_deadline(), Some(park_deadline(t1)));
        assert!(!park_expired(r.feeders[0].as_ref().unwrap().poll.unwrap(), park_deadline(t1) - 1));
    }

    /// 最早到期期限与唤醒句柄集。
    #[test]
    fn earliest_deadline_and_wake_handles() {
        let mut r = Router::new();
        assert_eq!(r.earliest_deadline(), None);
        let mut out = [0 as Handle; FEEDERS_MAX];
        assert_eq!(r.wake_handles(&mut out), 0);
        assert_eq!(r.register(b"A", 10, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"B", 11, Reregister::NewInstance), Register::New);
        assert_eq!(r.wake_handles(&mut out), 2);
        assert_eq!((out[0], out[1]), (10, 11));
        r.feeders[0].as_mut().unwrap().poll = Some(ParkedPoll { max_events: 3, deadline_ns: 900 });
        r.feeders[1].as_mut().unwrap().poll = Some(ParkedPoll { max_events: 3, deadline_ns: 500 });
        assert_eq!(r.earliest_deadline(), Some(500));
        r.feeders[1].as_mut().unwrap().poll = None;
        assert_eq!(r.earliest_deadline(), Some(900));
        // 满表 6 个 feeder 全部进唤醒集，不被旧帽 4 截断。
        assert_eq!(r.register(b"C", 12, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"D", 13, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"E", 14, Reregister::NewInstance), Register::New);
        assert_eq!(r.register(b"F", 15, Reregister::NewInstance), Register::New);
        assert_eq!(r.wake_handles(&mut out), FEEDERS_MAX);
        assert_eq!(out, [10, 11, 12, 13, 14, 15]);
    }

    /// 路由几何（系统栏与安全区契约）：铺到边窗的安全矩形 = 整屏减安全区，与旧避让窗的有效矩形
    /// 逐值相同（同一条按下在两种窗下归同一个主人）；原点铺到边窗是 (0,0)、避让窗是有效矩形原点。
    // —— G3 刀 1：铰链带避让——无铰链单面板；有铰链两半各自减 inset；带在区外不分 ——
    #[test]
    fn route_panels_splits_around_hinge() {
        let zero = gp::WM_INSETS_ZERO;
        let r = route_panels((0, 0, 1088, 1920), zero);
        assert_eq!(r, [Some((0, 0, 1088, 1920)), None], "无铰链 = 整块");
        // 展平（180）与合上（0）都不切——只有半开切两半。
        let zero_i = gp::WM_INSETS_ZERO;
        for a in [0u16, 180] {
            let r = route_panels((0, 0, 1088, 1920), gp::WmInsets { hinge: gp::Hinge { x: 0, y: 960, w: 1088, h: 4, angle_deg: a }, ..zero_i });
            assert_eq!(r, [Some((0, 0, 1088, 1920)), None], "angle {a}：不切");
        }
        // 铰链带 y∈[960, 964)——上下两半
        let hg = gp::Hinge { x: 0, y: 960, w: 1088, h: 4, angle_deg: 90 };
        let ins = gp::WmInsets { status_top: 100, nav_bottom: 50, hinge: hg, ..zero };
        let r = route_panels((0, 0, 1088, 1920), ins);
        // 上半：top=100 减、nav=50 不减（不贴底）→ y 100..960 = 860 高
        assert_eq!(r[0], Some((0, 100, 1088, 860)), "上半：减 status_top 不减 nav_bottom");
        // 下半：nav=50 减、top 不减 → 964..(1920−50) = 906 高
        assert_eq!(r[1], Some((0, 964, 1088, 906)), "下半：减 nav_bottom 不减 status_top");
        // 带在区外（y ≥ 1920）——不分
        let hg2 = gp::Hinge { x: 0, y: 2000, w: 1088, h: 4, angle_deg: 90 };
        let ins2 = gp::WmInsets { hinge: hg2, ..zero };
        assert_eq!(route_panels((0, 0, 1088, 1920), ins2), [Some((0, 0, 1088, 1920)), None]);
        // 铰链压住顶边（y=0..4）——上半空、下半从 4 起
        let hg3 = gp::Hinge { x: 0, y: 0, w: 1088, h: 4, angle_deg: 90 };
        let ins3 = gp::WmInsets { hinge: hg3, ..zero };
        let r = route_panels((0, 0, 1088, 1920), ins3);
        assert_eq!(r[0], None, "上半空");
        assert_eq!(r[1], Some((0, 4, 1088, 1916)));
        // 铰链覆盖整区——两半都空
        let hg4 = gp::Hinge { x: 0, y: 0, w: 1088, h: 1920, angle_deg: 90 };
        let ins4 = gp::WmInsets { hinge: hg4, ..zero };
        assert_eq!(route_panels((0, 0, 1088, 1920), ins4), [None, None]);
    }

    #[test]
    fn route_geom_shrinks_effective_rect_by_insets() {
        let bars = gp::WmInsets {
            status_top: 117,
            nav_bottom: 135,
            cutout_left: 0,
            cutout_right: 0,
            ime_bottom: 0,
            src: gp::INSETS_SRC_STATUS | gp::INSETS_SRC_NAV,
            hinge: gp::HINGE_NONE,
        };
        let (safe_e2e, org_e2e) = route_geom((0, 0, 1088, 1920), bars);
        let (safe_avoid, org_avoid) = route_geom(RECT, gp::WM_INSETS_ZERO);
        assert_eq!(safe_e2e, RECT, "same safe rect as the legacy effective rect");
        assert_eq!(safe_e2e, safe_avoid);
        assert_eq!(org_e2e, (0, 0));
        assert_eq!(org_avoid, (0, 117));
        // 安全区全零的窗：安全矩形就是有效矩形（旧路不变）。
        assert_eq!(route_geom(RECT, gp::WM_INSETS_ZERO).0, RECT);
        // 四边都扣：挖孔左右、输入法底边与导航带一起从底边扣。
        let all = gp::WmInsets { cutout_left: 8, cutout_right: 12, ime_bottom: 300, ..bars };
        assert_eq!(route_geom((0, 0, 1088, 1920), all).0, (8, 117, 1068, 1503));
        let overlap = gp::WmInsets { nav_bottom: 135, ime_bottom: 300, ..bars };
        assert_eq!(route_geom((0, 0, 1088, 1920), overlap).0, (0, 117, 1088, 1503));
        let nav_wins = gp::WmInsets { nav_bottom: 300, ime_bottom: 135, ..bars };
        assert_eq!(route_geom((0, 0, 1088, 1920), nav_wins).0, (0, 117, 1088, 1503));
        // 安全区比窗大：宽高夹到 0（整窗归系统）。
        let huge = gp::WmInsets { status_top: 2000, nav_bottom: 500, ..bars };
        assert_eq!(route_geom((0, 0, 1088, 1920), huge).0, (0, 2000, 1088, 0));
        assert_eq!(route_geom((10, 20, 100, 50), gp::WmInsets { cutout_left: 400, ..bars }).0, (410, 137, 0, 0));
        let max = u16::MAX;
        let corner = gp::WmInsets { cutout_left: max, status_top: max, ime_bottom: max, ..bars };
        assert_eq!(route_geom((65530, 65531, 32, 48), corner), ((max, max, 0, 0), (65530, 65531)));
    }

    /// 窗内坐标 = 屏幕坐标减窗原点；负值取 0（贴 0 不丢事件）；历史采样同换；其余字段不变。
    #[test]
    fn to_window_shifts_and_clamps() {
        let mut e = ev(gp::PHASE_MOVE, 540, 1000);
        e.history_len = 2;
        e.history[0] = gp::Sample { timestamp_ns: 1, x: 530, y: 990 };
        e.history[1] = gp::Sample { timestamp_ns: 2, x: 20, y: 118 };
        let w = to_window(&e, 0, 117);
        assert_eq!((w.x, w.y), (540, 883));
        assert_eq!((w.history[0].x, w.history[0].y), (530, 873));
        assert_eq!((w.history[1].x, w.history[1].y), (20, 1));
        assert_eq!(w.phase, e.phase);
        assert_eq!(w.device_id, e.device_id);
        assert_eq!(w.buttons, e.buttons);
        assert_eq!(w.timestamp_ns, e.timestamp_ns);
        assert_eq!(w.pressure, e.pressure);
        assert_eq!(w.history_len, 2);
        // 手势滑出窗口上沿：y 贴 0，事件不丢。
        let up = ev(gp::PHASE_UP, 540, 50);
        assert_eq!(to_window(&up, 0, 117).y, 0);
        // 窗原点非零（横屏带左缘偏移的窗）：两轴都减；原点之下的坐标贴 0。
        let p = ev(gp::PHASE_DOWN, 300, 200);
        assert_eq!((to_window(&p, 10, 44).x, to_window(&p, 10, 44).y), (290, 156));
        let q = ev(gp::PHASE_DOWN, 5, 20);
        assert_eq!((to_window(&q, 10, 44).x, to_window(&q, 10, 44).y), (0, 0));
    }

    /// 回执随行句柄取舍：ok=1 与 err=3 且恰随行一枚 → 留 `rhs[0]`；err=1、err=2、畸形回执、随行 0 枚
    /// 或多枚 → 不留（调用方全关）。
    #[test]
    fn ack_feed_handle_follows_ride_rule() {
        assert_eq!(ack_feed_handle(Some((true, 0)), 1), Some(0));
        assert_eq!(ack_feed_handle(Some((false, 3)), 1), Some(0));
        assert_eq!(ack_feed_handle(Some((true, 0)), 0), None);
        assert_eq!(ack_feed_handle(Some((false, 3)), 0), None);
        assert_eq!(ack_feed_handle(Some((true, 0)), 2), None);
        assert_eq!(ack_feed_handle(Some((false, 1)), 0), None);
        assert_eq!(ack_feed_handle(Some((false, 1)), 1), None);
        assert_eq!(ack_feed_handle(Some((false, 2)), 1), None);
        assert_eq!(ack_feed_handle(None, 1), None);
        assert_eq!(ack_feed_handle(None, 0), None);
    }
}
