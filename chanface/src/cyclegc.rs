//! 成环通道对的回收：无主端点标记清扫的 host 模型（先于移植）。
//!
//! 通道对靠引用计数回收，引用成环就没有「最后放手的人」。配方、规模与
//! 方案见 `.agents/notes/proposed/2026-12-10-channel令牌成环永生——…md`。
//! 这里把方案抄成可跑的单核模型，照 `kernel/src/channel.rs` 的终局
//! （互钉、`EndgameCoord` 三态、排空拆对、迭代级联）加四件机械：
//!
//! 1. **在途计数**：端点自己的令牌有几枚在队列里（进环处加、出环处减）；
//! 2. **钩子放宽**：通道端点每次释放都进钩子，按「refs − 对端的钉 − 在途
//!    数」算外部引用；外部引用为零而还有在途令牌的是**无主端点**；
//! 3. **DEAD 端点的队列即排**：没人收得到的消息当场放掉；
//! 4. **无主端点登记 + 标记清扫**：有根者沿「谁的队列里压着谁」传播，
//!    无根的一圈先放完令牌（只放引用、不仲裁），再走正常仲裁。
//!
//! 放令牌与仲裁分两步是栈深的关键：早排与清扫放令牌时**只记待办**
//! （赢到的对、降到 refs==1 的端点、要重扫的标记），由一个驱动器统一
//! 消化，同时活跃的拆对帧恒为一、驱动器不重入——「赢单即递归」在早排
//! 里会卷土重来（排 DEAD 端点的队列时赢到对端、对端的队列里又压着别对
//! 的端点，一层套一层）。
//!
//! 登记表的四条规矩（都是随机图对拍咬出来的，少一条就漏）：
//!
//! - **安静释放也登记**：早排与清扫放令牌不仲裁，但照样过登记判据——
//!   否则一枚在途令牌放掉之后，还剩几枚在途的无主端点留在表外；
//! - **登记顺着队列传**：令牌进的是有主端点的队列时不登记（够得着），
//!   等那个端点自己无主时补登记，再顺着它的队列传下去；
//! - **再无主要重扫**：登记项是懒摘的（端点收回句柄、又有主了，不即时
//!   摘，清扫复核时才摘）。它再无主时哪怕还在表上，也要重扫一遍队列——
//!   有主那阵进来的令牌没被登记过；
//! - **先放完一圈再断言**：无根的端点互相攥着对方的令牌，清扫先把它们
//!   的队列全放掉（只放引用），再断言各剩互钉、交正常仲裁。
//!
//! 钉的性质（`chanface` host 测试）：
//!
//! - **不死不漏**：随机对象图每一步之后，没有被拆的对里不存在「两端都
//!   够不着」的；关干净之后一个端点都不剩。拆对的那一刻两端都够不着。
//! - **账平**：每个对象的引用数等于持有者重数，在途数等于队列里压着的
//!   枚数，DEAD 端点恒 refs==1 且队列为空，没有重复释放。
//! - **现行路径不动**：不带通道令牌的随机图上，新旧引擎终态逐对象相同。
//!
//! 现行引擎（只在本端降到 refs==1 时进钩子）在同一批图上留残留，测试
//! 拿它当对照。

use std::vec::Vec;

use super::{CHAN_DEPTH, CHAN_HND_MAX};

const LIVE: u8 = 0;
const DEAD: u8 = 1;
const CLAIMED: u8 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Chan,
    Vmo,
}

#[derive(Clone, Copy)]
struct Obj {
    kind: Kind,
    refs: usize,
    peer: Option<usize>,
    state: u8,
    /// 本端令牌在队列里的枚数（只对 `Chan` 有意义）。
    inflight: usize,
    /// 在无主端点登记表上。
    in_z: bool,
    alive: bool,
    frees: usize,
    /// Vmo：有映射（释放最后一枚引用时转孤儿，不销毁）。
    mapped: bool,
}

#[derive(Default)]
struct World {
    objs: Vec<Obj>,
    /// 收件队列，按对象下标：`qs[e][0]` 是队首，每条消息是令牌数组。
    qs: Vec<Vec<Vec<usize>>>,
    table: Vec<Option<usize>>,
    /// 睡眠钉之类的非表引用（每项一枚）。
    pins: Vec<usize>,
    orphans: Vec<usize>,
    zreg: Vec<usize>,
    torn: usize,
    in_driver: bool,
    frames: usize,
    max_frames: usize,
    max_zreg: usize,
    sweeps: usize,
    visits: usize,
    max_visits: usize,
}

/// 赢到的一对：`(self, peer)`。
type Won = (usize, usize);

/// 驱动器的三本待办。
#[derive(Default)]
struct Ctx {
    /// 赢到、还没拆的对。
    pending: Vec<Won>,
    /// 刚降到 refs==1、还没仲裁的端点。
    todo: Vec<usize>,
    /// 登记表变过，要重扫。
    rescan: bool,
}

trait Engine {
    /// 通道端点 `ptr` 刚被放掉一枚引用，剩 `refs_after`。
    fn released(w: &mut World, ptr: usize, refs_after: usize, c: &mut Ctx);
    /// `tok` 的一枚令牌刚进 `holder` 的队列。
    fn queued(w: &mut World, tok: usize, holder: usize);
    /// `ptr` 刚标 DEAD 而没赢（对端还攥着别的引用）。
    fn not_won(w: &mut World, ptr: usize, c: &mut Ctx);
}

/// 现行引擎：只在本端降到 refs==1 时仲裁，迭代级联（`d14fa958d`）。
struct Cur;
/// 新引擎：在途计数 + 钩子放宽 + DEAD 队列即排 + 无主端点标记清扫。
struct New;

impl World {
    fn new_obj(&mut self, kind: Kind, mapped: bool) -> usize {
        let id = self.objs.len();
        self.objs.push(Obj {
            kind,
            refs: 1,
            peer: None,
            state: LIVE,
            inflight: 0,
            in_z: false,
            alive: true,
            frees: 0,
            mapped,
        });
        self.qs.push(Vec::new());
        id
    }

    fn retain(&mut self, o: usize) {
        let x = &mut self.objs[o];
        assert!(x.alive);
        x.refs += 1;
    }

    fn release(&mut self, o: usize) -> usize {
        let x = &mut self.objs[o];
        assert!(x.alive && x.refs > 0, "重复释放 / UAF：对象 {o}");
        x.refs -= 1;
        if x.refs == 0 {
            assert!(
                x.kind != Kind::Chan || x.peer.is_none(),
                "ChannelEnd 带着互钉被 drop：对象 {o}"
            );
            x.alive = false;
            x.frees += 1;
        }
        x.refs
    }

    fn insert(&mut self, o: usize) -> usize {
        self.table.push(Some(o));
        self.table.len() - 1
    }

    fn create_pair(&mut self) -> (usize, usize) {
        let a = self.new_obj(Kind::Chan, false);
        let b = self.new_obj(Kind::Chan, false);
        self.objs[a].peer = Some(b);
        self.objs[b].peer = Some(a);
        self.retain(b);
        self.retain(a);
        (a, b)
    }

    fn dup(&mut self, h: usize) -> usize {
        let o = self.table[h].expect("dup 已关的句柄");
        self.retain(o);
        self.insert(o)
    }

    fn can_send(&self, from: usize) -> bool {
        let Some(e) = self.table[from] else {
            return false;
        };
        let ob = self.objs[e];
        ob.kind == Kind::Chan
            && ob.state == LIVE
            && ob
                .peer
                .map_or(false, |p| self.objs[p].state == LIVE && self.qs[p].len() < CHAN_DEPTH)
    }
}

/// 外部引用数（表柄、睡眠钉之类）；不在 pair 里的端点按「有主」算。
fn ext(w: &World, e: usize) -> usize {
    let o = w.objs[e];
    if !o.alive || o.peer.is_none() {
        return usize::MAX;
    }
    o.refs - 1 - o.inflight
}

/// 登记一个无主端点，连带登记它队列里无主的通道令牌。
///
/// 进有主端点队列的令牌不登记（收得到，有根）；等它的主人自己也无主了，
/// 这一刻补上——不然清扫只看登记表，会把它当成「圈外」而误判有根。
fn register(w: &mut World, z: usize) {
    let mut work = vec![z];
    while let Some(x) = work.pop() {
        if !w.objs[x].alive || w.objs[x].in_z {
            continue;
        }
        w.objs[x].in_z = true;
        w.zreg.push(x);
        w.max_zreg = w.max_zreg.max(w.zreg.len());
        let cands = unheld_chan_tokens(w, x);
        work.extend(cands);
    }
}

/// `z` 队列里无主的通道令牌。
fn unheld_chan_tokens(w: &World, z: usize) -> Vec<usize> {
    w.qs[z]
        .iter()
        .flatten()
        .copied()
        .filter(|&t| {
            let o = w.objs[t];
            o.alive && o.kind == Kind::Chan && o.state == LIVE && ext(w, t) == 0
        })
        .collect()
}

/// `z` 此刻无主：登记它，再扫一遍它的队列——`z` 自己已在表上时也要扫。
/// 登记项是懒摘的：`z` 收回过句柄（又有主了）、令牌进了它的队列、再无主，
/// 这期间进来的令牌没被登记过。
fn register_zombie(w: &mut World, z: usize) {
    register(w, z);
    for t in unheld_chan_tokens(w, z) {
        register(w, t);
    }
}

fn pop_front(w: &mut World, e: usize) -> Option<Vec<usize>> {
    if w.qs[e].is_empty() {
        None
    } else {
        Some(w.qs[e].remove(0))
    }
}

/// `EndgameCoord::arrive_and_try_claim` 的模型形（下标即地址序）。
fn arrive_and_try_claim(w: &mut World, s: usize, p: usize, peer_refs: usize) -> bool {
    assert_ne!(w.objs[s].state, CLAIMED);
    w.objs[s].state = DEAD;
    if peer_refs != 1 && w.objs[p].state == LIVE {
        return false;
    }
    w.objs[p].state = DEAD;
    let arbiter = if s <= p { s } else { p };
    if w.objs[arbiter].state == DEAD {
        w.objs[arbiter].state = CLAIMED;
        true
    } else {
        false
    }
}

// ---- 系统调用面（两台引擎共用） ----

fn send<E: Engine>(w: &mut World, from: usize, toks: &[usize]) -> bool {
    assert!(toks.len() <= CHAN_HND_MAX);
    if !w.can_send(from) {
        return false;
    }
    let e = w.table[from].expect("from 已关");
    let p = w.objs[e].peer.expect("LIVE 端点必在 pair 里");
    let msg: Vec<usize> = toks
        .iter()
        .map(|&h| w.table[h].take().expect("随行句柄已关"))
        .collect();
    for &t in &msg {
        if w.objs[t].kind == Kind::Chan {
            w.objs[t].inflight += 1;
        }
    }
    w.qs[p].push(msg);
    let chans: Vec<usize> = w.qs[p][w.qs[p].len() - 1]
        .iter()
        .copied()
        .filter(|&t| w.objs[t].kind == Kind::Chan)
        .collect();
    for t in chans {
        E::queued(w, t, p);
    }
    true
}

/// 收一条消息进表，返回新句柄。
fn recv(w: &mut World, h: usize) -> Vec<usize> {
    let e = w.table[h].expect("recv 已关");
    assert!(w.objs[e].kind == Kind::Chan);
    let msg = pop_front(w, e).expect("队列空");
    for &t in &msg {
        if w.objs[t].kind == Kind::Chan {
            w.objs[t].inflight -= 1;
        }
    }
    msg.iter().map(|&t| w.insert(t)).collect()
}

/// 收出来了、进不了表（表满之类）：令牌原地放掉。
fn recv_fail<E: Engine>(w: &mut World, h: usize) {
    let e = w.table[h].expect("recv 已关");
    let msg = pop_front(w, e).expect("队列空");
    let mut c = Ctx::default();
    for t in msg {
        release_tok::<E>(w, t, &mut c);
    }
    drive::<E>(w, &mut c);
}

fn close<E: Engine>(w: &mut World, h: usize) {
    let o = w.table[h].take().expect("close 已关的句柄");
    let after = w.release(o);
    if w.objs[o].kind == Kind::Chan {
        hook::<E>(w, o, after);
    }
}

/// 睡眠钉之类的非表引用放掉（`release_with_note`）。
fn release_with_note<E: Engine>(w: &mut World, o: usize) {
    let after = w.release(o);
    hook::<E>(w, o, after);
}

/// 钩子入口：驱动器之外才能进。
fn hook<E: Engine>(w: &mut World, ptr: usize, refs_after: usize) {
    assert!(!w.in_driver, "驱动器重入");
    if refs_after == 0 {
        return;
    }
    let mut c = Ctx::default();
    E::released(w, ptr, refs_after, &mut c);
    drive::<E>(w, &mut c);
}

// ---- 终局机械 ----

impl Engine for Cur {
    fn released(_w: &mut World, ptr: usize, refs_after: usize, c: &mut Ctx) {
        if refs_after == 1 {
            c.todo.push(ptr);
        }
    }
    fn queued(_w: &mut World, _tok: usize, _holder: usize) {}
    fn not_won(_w: &mut World, _ptr: usize, _c: &mut Ctx) {}
}

impl Engine for New {
    fn released(w: &mut World, ptr: usize, refs_after: usize, c: &mut Ctx) {
        if refs_after == 1 {
            c.todo.push(ptr);
        } else if refs_after >= 2 && w.objs[ptr].state == LIVE && ext(w, ptr) == 0 {
            register_zombie(w, ptr);
            c.rescan = true;
        }
    }
    fn queued(w: &mut World, tok: usize, holder: usize) {
        assert!(!w.in_driver, "push 不该发生在驱动器里");
        // 进的是有主端点的队列：收得到，有根，不登记。
        if ext(w, tok) == 0 && ext(w, holder) == 0 {
            register_zombie(w, tok);
            let mut c = Ctx {
                rescan: true,
                ..Default::default()
            };
            drive::<New>(w, &mut c);
        }
    }
    fn not_won(w: &mut World, ptr: usize, c: &mut Ctx) {
        early_drain(w, ptr, c);
    }
}

/// 驱动器：先拆赢到的对，再仲裁降到 refs==1 的端点，最后重扫登记表。
fn drive<E: Engine>(w: &mut World, c: &mut Ctx) {
    assert!(!w.in_driver, "驱动器重入");
    w.in_driver = true;
    loop {
        if let Some(won) = c.pending.pop() {
            let (s, p) = won;
            if !w.objs[s].alive || w.objs[s].peer.is_none() {
                continue;
            }
            pair::<E>(w, s, p, c);
            continue;
        }
        if let Some(e) = c.todo.pop() {
            let o = w.objs[e];
            if o.alive && o.refs == 1 && o.state == LIVE {
                claim_in::<E>(w, e, c);
            }
            continue;
        }
        if c.rescan {
            c.rescan = false;
            sweep::<E>(w, c);
            continue;
        }
        break;
    }
    w.in_driver = false;
}

/// 仲裁核（`claim_edge`）：赢了进待办，没赢交给引擎收尾。
fn claim_in<E: Engine>(w: &mut World, ptr: usize, c: &mut Ctx) {
    let o = w.objs[ptr];
    assert!(o.alive && o.kind == Kind::Chan && o.state == LIVE && o.refs == 1);
    let p = o.peer.expect("refs==1 的活端点必在 pair 里");
    if arrive_and_try_claim(w, ptr, p, w.objs[p].refs) {
        c.pending.push((ptr, p));
    } else {
        E::not_won(w, ptr, c);
    }
}

/// 消息里的一枚令牌放掉：过引擎的钩子。
fn release_tok<E: Engine>(w: &mut World, t: usize, c: &mut Ctx) {
    if w.objs[t].kind == Kind::Chan {
        w.objs[t].inflight -= 1;
    }
    let before = w.objs[t].refs;
    if before == 1 && w.objs[t].kind == Kind::Vmo && w.objs[t].mapped {
        w.orphans.push(t);
        return;
    }
    let after = w.release(t);
    if w.objs[t].kind == Kind::Chan {
        E::released(w, t, after, c);
    }
}

/// 只放引用、不仲裁：别的通道端点降到 refs==1 的记待办；放完之后无主
/// 而还有在途令牌的照样登记（登记不是仲裁，只置一个重扫标记）。
fn release_plain(w: &mut World, t: usize, c: &mut Ctx) {
    let before = w.objs[t].refs;
    if before == 1 && w.objs[t].kind == Kind::Vmo && w.objs[t].mapped {
        w.orphans.push(t);
        return;
    }
    let after = w.release(t);
    if w.objs[t].kind == Kind::Chan {
        New::released(w, t, after, c);
    }
}

/// DEAD 端点的队列即排：没人收得到的消息当场放掉。
///
/// 本端还在被遍历，全程不拆任何一对。本端自己的令牌先放（本端已 DEAD，
/// 不仲裁）；对端的令牌攥到最后放，放到 refs==1 即赢单；别的对象只放
/// 不仲裁。
fn early_drain(w: &mut World, s: usize, c: &mut Ctx) {
    let st = w.objs[s];
    assert!(st.state == DEAD && st.refs == 1, "早排前置：本端 DEAD 且只剩互钉");
    let peer = st.peer.expect("DEAD 端点仍互钉");
    let mut peer_toks = 0usize;
    while let Some(msg) = pop_front(w, s) {
        for t in msg {
            if w.objs[t].kind == Kind::Chan {
                w.objs[t].inflight -= 1;
            }
            if t == s {
                w.release(s);
            } else if t == peer {
                peer_toks += 1;
            } else {
                release_plain(w, t, c);
            }
        }
    }
    for _ in 0..peer_toks {
        let before = w.objs[peer].refs;
        let after = w.release(peer);
        if before == 2 {
            assert!(arrive_and_try_claim(w, peer, s, 1));
            c.pending.push((peer, s));
            break;
        }
        New::released(w, peer, after, c);
    }
}

/// 标记清扫：只看登记表里无主端点的队列。
fn sweep<E: Engine>(w: &mut World, c: &mut Ctx) {
    w.sweeps += 1;
    // 1. 重验登记表：又有主了、已经 DEAD、已经拆了的，摘掉。
    let mut cands: Vec<usize> = Vec::new();
    let old = std::mem::take(&mut w.zreg);
    for z in old {
        let o = w.objs[z];
        let keep = o.alive && o.state == LIVE && ext(w, z) == 0;
        if keep {
            w.zreg.push(z);
            cands.push(z);
            if o.inflight == 0 && o.refs == 1 {
                c.todo.push(z);
            }
        } else if o.alive {
            w.objs[z].in_z = false;
        }
    }
    w.max_zreg = w.max_zreg.max(cands.len());
    if cands.is_empty() {
        return;
    }
    // 2. 候选队列里各压着谁的令牌。
    let mut idx = vec![usize::MAX; w.objs.len()];
    for (i, &z) in cands.iter().enumerate() {
        idx[z] = i;
    }
    let mut inside = vec![0usize; cands.len()];
    let mut visits = 0usize;
    for &z in &cands {
        for m in &w.qs[z] {
            for &t in m {
                visits += 1;
                if idx[t] != usize::MAX {
                    inside[idx[t]] += 1;
                }
            }
        }
    }
    w.visits += visits;
    w.max_visits = w.max_visits.max(visits);
    // 3. 有根：有一枚令牌在候选之外的队列里；沿「候选的队列里压着谁」传播。
    let mut rooted = vec![false; cands.len()];
    let mut work: Vec<usize> = Vec::new();
    for (i, &z) in cands.iter().enumerate() {
        if inside[i] < w.objs[z].inflight {
            rooted[i] = true;
            work.push(i);
        }
    }
    while let Some(i) = work.pop() {
        let z = cands[i];
        for m in &w.qs[z] {
            for &t in m {
                let j = idx[t];
                if j != usize::MAX && !rooted[j] {
                    rooted[j] = true;
                    work.push(j);
                }
            }
        }
    }
    // 4. 无根的一圈：先把整圈的队列都放完（圈里的令牌互相攥着，放完一个
    //    不够），各剩互钉，再记待办交给驱动器仲裁。
    let garbage: Vec<usize> = cands
        .iter()
        .zip(&rooted)
        .filter(|(_, &r)| !r)
        .map(|(&z, _)| z)
        .collect();
    for &z in &garbage {
        w.objs[z].in_z = false;
        while let Some(m) = pop_front(w, z) {
            for t in m {
                if w.objs[t].kind == Kind::Chan {
                    w.objs[t].inflight -= 1;
                }
                release_plain(w, t, c);
            }
        }
    }
    for &z in &garbage {
        assert_eq!(w.objs[z].refs, 1, "无根端点 {z} 放完令牌应只剩互钉");
        c.todo.push(z);
    }
    w.zreg.retain(|&z| w.objs[z].in_z);
}

/// 拆一对：排空双队列（赢到的下一对只进待办），解互钉，双放。
fn pair<E: Engine>(w: &mut World, s: usize, p: usize, c: &mut Ctx) {
    {
        let (os, op) = (w.objs[s], w.objs[p]);
        assert!(os.alive && op.alive, "拆已释放的端点（UAF）");
        assert!(os.refs == 1 && op.refs == 1, "拆对前置：两端各剩互钉");
        assert!(os.peer == Some(p) && op.peer == Some(s));
        assert!(
            os.state != LIVE && op.state != LIVE && (os.state == CLAIMED || op.state == CLAIMED)
        );
        let r = reachable(w);
        assert!(
            !r[s] && !r[p],
            "拆了够得着的对：{s}{}/{} {p}{}/{}",
            if r[s] { "（够得着）" } else { "" },
            os.refs,
            if r[p] { "（够得着）" } else { "" },
            op.refs
        );
        w.frames += 1;
        w.max_frames = w.max_frames.max(w.frames);
        assert_eq!(w.frames, 1, "拆对帧嵌套");
    }
    for e in [s, p] {
        while let Some(msg) = pop_front(w, e) {
            for t in msg {
                release_tok::<E>(w, t, c);
            }
        }
    }
    w.objs[p].peer = None;
    w.objs[s].peer = None;
    for e in [p, s] {
        w.objs[e].in_z = false;
        w.release(e);
    }
    w.zreg.retain(|&z| w.objs[z].in_z);
    w.torn += 1;
    w.frames -= 1;
}

// ---- 判据 ----

/// 够得着：表槽、睡眠钉或孤儿表里有它，或者它的令牌压在一个够得着的端点的队列里。
fn reachable(w: &World) -> Vec<bool> {
    let mut r = vec![false; w.objs.len()];
    let mut work: Vec<usize> = Vec::new();
    for slot in &w.table {
        if let Some(o) = slot {
            let o = *o;
            if !r[o] {
                r[o] = true;
                work.push(o);
            }
        }
    }
    for &o in w.orphans.iter().chain(w.pins.iter()) {
        if !r[o] {
            r[o] = true;
            work.push(o);
        }
    }
    while let Some(e) = work.pop() {
        let o = w.objs[e];
        if !o.alive || o.kind != Kind::Chan {
            continue;
        }
        for m in &w.qs[e] {
            for &t in m {
                if !r[t] {
                    r[t] = true;
                    work.push(t);
                }
            }
        }
    }
    r
}

/// 没拆、且两端都够不着的对数。
fn leaked_pairs(w: &World) -> usize {
    let r = reachable(w);
    w.objs
        .iter()
        .enumerate()
        .filter(|&(i, o)| {
            o.alive
                && o.kind == Kind::Chan
                && o.peer.map_or(false, |p| p > i && !r[i] && !r[p])
        })
        .count()
}

/// 残留的形（诊断用）：每一对够不着的对，逐端列状态，逐枚令牌列它压在谁的队列里。
fn describe_leaks(w: &World) -> String {
    let r = reachable(w);
    let mut out = String::new();
    for (i, o) in w.objs.iter().enumerate() {
        let p = match o.peer {
            Some(p) if o.alive && p > i && !r[i] && !r[p] => p,
            _ => continue,
        };
        for e in [i, p] {
            let oe = w.objs[e];
            let st = match oe.state {
                LIVE => "LIVE",
                DEAD => "DEAD",
                _ => "CLAIMED",
            };
            out.push_str(&format!(
                "  端 {e}：{st} refs={} 在途={} 登记={} 队列={}\n",
                oe.refs,
                oe.inflight,
                oe.in_z,
                w.qs[e].len()
            ));
            for (h, q) in w.qs.iter().enumerate() {
                for m in q {
                    if m.contains(&e) {
                        let oh = w.objs[h];
                        let hs = match oh.state {
                            LIVE => "LIVE",
                            DEAD => "DEAD",
                            _ => "CLAIMED",
                        };
                        out.push_str(&format!(
                            "    令牌在 {h} 的队列：{hs} refs={} 在途={} 登记={} 外部={}\n",
                            oh.refs,
                            oh.inflight,
                            oh.in_z,
                            oh.refs - 1 - oh.inflight
                        ));
                    }
                }
            }
        }
    }
    out
}

fn audit(w: &World) {
    let n = w.objs.len();
    let mut holders = vec![0usize; n];
    let mut queued = vec![0usize; n];
    for slot in &w.table {
        if let Some(o) = slot {
            let o = *o;
            holders[o] += 1;
        }
    }
    for &o in w.orphans.iter().chain(w.pins.iter()) {
        holders[o] += 1;
    }
    for i in 0..n {
        if !w.objs[i].alive {
            assert_eq!(w.objs[i].refs, 0);
            continue;
        }
        if let Some(p) = w.objs[i].peer {
            holders[p] += 1;
        }
        for m in &w.qs[i] {
            for &t in m {
                holders[t] += 1;
                queued[t] += 1;
            }
        }
    }
    for i in 0..n {
        let o = w.objs[i];
        if o.alive {
            assert_eq!(holders[i], o.refs, "对象 {i} 引用账不平");
            if o.kind == Kind::Chan {
                assert_eq!(queued[i], o.inflight, "对象 {i} 在途数不对");
            }
        }
    }
}

// ---- 配方 ----

fn close_all<E: Engine>(w: &mut World, hs: &[usize]) {
    for &h in hs {
        close::<E>(w, h);
    }
}

fn finish<E: Engine>(w: &mut World) -> (usize, usize, usize) {
    audit(w);
    let alive = w.objs.iter().filter(|o| o.alive).count();
    (alive, w.torn, leaked_pairs(w))
}

/// S1 自环：a 的复制件从 a 发出去（落进 b 的队列），两个表柄全关。
fn s1<E: Engine>(b_first: bool) -> (usize, usize, usize) {
    let mut w = World::default();
    let (a, b) = w.create_pair();
    let (ha, hb) = (w.insert(a), w.insert(b));
    let t = w.dup(ha);
    assert!(send::<E>(&mut w, ha, &[t]));
    if b_first {
        close_all::<E>(&mut w, &[hb, ha]);
    } else {
        close_all::<E>(&mut w, &[ha, hb]);
    }
    finish::<E>(&mut w)
}

/// S2 跨对互指 / S3 四端全活环（`four` 为真时在 S2 之上再发四枚，四个队列都有压）。
fn cross<E: Engine>(four: bool, order: &[usize]) -> (usize, usize, usize) {
    let mut w = World::default();
    let (a1, b1) = w.create_pair();
    let (a2, b2) = w.create_pair();
    let ha1 = w.insert(a1);
    let hb1 = w.insert(b1);
    let ha2 = w.insert(a2);
    let hb2 = w.insert(b2);
    let t2 = w.dup(ha2);
    let t1 = w.dup(ha1);
    assert!(send::<E>(&mut w, ha1, &[t2]));
    assert!(send::<E>(&mut w, ha2, &[t1]));
    if four {
        let u2 = w.dup(hb2);
        let u1 = w.dup(hb1);
        let v2 = w.dup(ha2);
        let v1 = w.dup(ha1);
        assert!(send::<E>(&mut w, ha1, &[u2]));
        assert!(send::<E>(&mut w, ha2, &[u1]));
        assert!(send::<E>(&mut w, hb1, &[v2]));
        assert!(send::<E>(&mut w, hb2, &[v1]));
    }
    let hs = [ha1, hb1, ha2, hb2];
    let ordered: Vec<usize> = order.iter().map(|&i| hs[i]).collect();
    close_all::<E>(&mut w, &ordered);
    finish::<E>(&mut w)
}

/// 0..n 的第 k 个排列（Lehmer 码）。
fn nth_perm(n: usize, k: usize) -> Vec<usize> {
    let mut pool: Vec<usize> = (0..n).collect();
    let mut out = Vec::new();
    let mut k = k;
    for _ in 0..n {
        let f: usize = (1..pool.len()).product();
        out.push(pool.remove(k / f));
        k %= f;
    }
    out
}

// ---- 随机对象图 ----

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

#[derive(Default)]
struct Summary {
    leak_steps: usize,
    final_leaks: usize,
    alive_chan: usize,
    torn: usize,
    sweeps: usize,
    max_zreg: usize,
    max_visits: usize,
    max_frames: usize,
    max_sweeps_per_op: usize,
}

fn handles_of(w: &World, kind: Kind) -> Vec<usize> {
    w.table
        .iter()
        .enumerate()
        .filter(|(_, s)| s.map_or(false, |o| w.objs[o].kind == kind))
        .map(|(h, _)| h)
        .collect()
}

fn held(w: &World) -> usize {
    w.table.iter().filter(|s| s.is_some()).count()
}

fn check<E: Engine>(w: &World, s: &mut Summary) {
    audit(w);
    assert!(!w.in_driver);
    assert_eq!(w.frames, 0);
    s.max_frames = s.max_frames.max(w.max_frames);
    let leaks = leaked_pairs(w);
    if leaks > 0 {
        s.leak_steps += 1;
        assert!(
            std::any::type_name::<E>().ends_with("Cur"),
            "留下 {leaks} 对够不着的通道对"
        );
    }
    if std::any::type_name::<E>().ends_with("New") {
        for (i, o) in w.objs.iter().enumerate() {
            if o.alive && o.kind == Kind::Chan && o.state != LIVE {
                assert_eq!(o.refs, 1, "DEAD 端点 {i} 不止互钉");
                assert!(w.qs[i].is_empty(), "DEAD 端点 {i} 的队列没排空");
            }
        }
    }
}

/// 一张随机图：建对、复制、发、收、关、钉与放钉；收尾全关。
/// `chan_tokens` 为假时消息里只放 Vmo 令牌（不成环），用来对拍新旧引擎。
fn random_graph<E: Engine>(seed: u64, steps: usize, chan_tokens: bool) -> (Summary, Vec<(bool, usize)>) {
    let mut w = World::default();
    let mut r = Rng(seed | 1);
    let mut pairs = 0usize;
    let mut vmos = 0usize;
    let mut s = Summary::default();
    for step in 0..steps {
        let sweeps_before = w.sweeps;
        match r.below(100) {
            0..=12 if pairs < 12 => {
                let (a, b) = w.create_pair();
                w.insert(a);
                w.insert(b);
                pairs += 1;
            }
            13..=19 if vmos < 8 => {
                let v = w.new_obj(Kind::Vmo, r.below(2) == 1);
                w.insert(v);
                vmos += 1;
            }
            20..=34 => {
                let ch = handles_of(&w, Kind::Chan);
                if !ch.is_empty() && held(&w) < 48 {
                    let h = ch[r.below(ch.len())];
                    w.dup(h);
                }
            }
            35..=66 => {
                let froms: Vec<usize> = handles_of(&w, Kind::Chan)
                    .into_iter()
                    .filter(|&h| w.can_send(h))
                    .collect();
                let pool = handles_of(&w, if chan_tokens { Kind::Chan } else { Kind::Vmo });
                if !froms.is_empty() && !pool.is_empty() {
                    let from = froms[r.below(froms.len())];
                    let mut toks: Vec<usize> = Vec::new();
                    for _ in 0..r.below(CHAN_HND_MAX + 1) {
                        let h = pool[r.below(pool.len())];
                        if !toks.contains(&h) {
                            toks.push(h);
                        }
                    }
                    send::<E>(&mut w, from, &toks);
                }
            }
            67..=78 => {
                let ch: Vec<usize> = handles_of(&w, Kind::Chan)
                    .into_iter()
                    .filter(|&h| !w.qs[w.table[h].unwrap()].is_empty())
                    .collect();
                if !ch.is_empty() {
                    let h = ch[r.below(ch.len())];
                    let n = w.qs[w.table[h].unwrap()][0].len();
                    if r.below(4) == 0 || held(&w) + n > 60 {
                        recv_fail::<E>(&mut w, h);
                    } else {
                        recv(&mut w, h);
                    }
                }
            }
            79..=92 => {
                let all: Vec<usize> = handles_of(&w, Kind::Chan)
                    .into_iter()
                    .chain(handles_of(&w, Kind::Vmo))
                    .collect();
                if !all.is_empty() {
                    let h = all[r.below(all.len())];
                    close::<E>(&mut w, h);
                }
            }
            _ => {
                if !w.pins.is_empty() && r.below(3) == 0 {
                    let o = w.pins.swap_remove(r.below(w.pins.len()));
                    release_with_note::<E>(&mut w, o);
                } else {
                    let ch = handles_of(&w, Kind::Chan);
                    if !ch.is_empty() {
                        let o = w.table[ch[r.below(ch.len())]].unwrap();
                        w.retain(o);
                        w.pins.push(o);
                    }
                }
            }
        }
        s.max_sweeps_per_op = s.max_sweeps_per_op.max(w.sweeps - sweeps_before);
        if std::any::type_name::<E>().ends_with("New") && leaked_pairs(&w) > 0 {
            panic!("新引擎 seed={seed} step={step} 留残留：\n{}", describe_leaks(&w));
        }
        check::<E>(&w, &mut s);
    }
    loop {
        let all: Vec<usize> = handles_of(&w, Kind::Chan)
            .into_iter()
            .chain(handles_of(&w, Kind::Vmo))
            .collect();
        match all.first() {
            Some(&h) => close::<E>(&mut w, h),
            None => break,
        }
    }
    while let Some(o) = w.pins.pop() {
        release_with_note::<E>(&mut w, o);
    }
    check::<E>(&w, &mut s);
    audit(&w);
    s.final_leaks = leaked_pairs(&w);
    s.alive_chan = w.objs.iter().filter(|o| o.alive && o.kind == Kind::Chan).count();
    s.torn = w.torn;
    s.sweeps = w.sweeps;
    s.max_zreg = w.max_zreg;
    s.max_visits = w.max_visits;
    let snap: Vec<(bool, usize)> = w.objs.iter().map(|o| (o.alive, o.frees)).collect();
    (s, snap)
}

const SEEDS: usize = 600;
const STEPS: usize = 160;

#[test]
fn s1_self_cycle_collected_both_close_orders() {
    for b_first in [false, true] {
        assert_eq!(s1::<Cur>(b_first), (2, 0, 1), "现行引擎：自环照漏");
        assert_eq!(s1::<New>(b_first), (0, 1, 0), "新引擎：自环收回");
    }
}

#[test]
fn s2_cross_pair_cycle_collected_all_24_close_orders() {
    for k in 0..24 {
        let order = nth_perm(4, k);
        assert_eq!(cross::<Cur>(false, &order), (4, 0, 2), "现行引擎 order={order:?}");
        assert_eq!(cross::<New>(false, &order), (0, 2, 0), "新引擎 order={order:?}");
    }
}

#[test]
fn s3_four_live_cycle_collected_all_24_close_orders() {
    for k in 0..24 {
        let order = nth_perm(4, k);
        assert_eq!(cross::<Cur>(true, &order), (4, 0, 2), "现行引擎 order={order:?}");
        assert_eq!(cross::<New>(true, &order), (0, 2, 0), "新引擎 order={order:?}");
    }
}

#[test]
fn in_transit_endpoint_with_a_holder_is_untouched() {
    for read_back in [false, true] {
        for same in [false, true] {
            let mut w = World::default();
            let (a, b) = w.create_pair();
            let (ha, hb) = (w.insert(a), w.insert(b));
            let (c, d) = if same { (a, b) } else { w.create_pair() };
            let (hc, hd) = if same { (w.dup(ha), w.dup(hb)) } else { (w.insert(c), w.insert(d)) };
            let t = w.dup(hc);
            assert!(send::<New>(&mut w, ha, &[t]));
            close::<New>(&mut w, hc);
            // c 无主、在途，但令牌在有主的队列里：有根，不标 DEAD、不被清扫，
            // 对端照发得进（登记项懒摘：下次重扫时才有主了，摘掉）。
            assert!(w.objs[c].alive && w.objs[c].state == LIVE);
            assert!(w.can_send(hd));
            if read_back {
                assert_eq!(recv(&mut w, hb).len(), 1);
                assert!(w.can_send(hd));
            }
            let hs = handles_of(&w, Kind::Chan);
            for h in &hs {
                if *h != ha {
                    close::<New>(&mut w, *h);
                }
            }
            close::<New>(&mut w, ha);
            assert_eq!(finish::<New>(&mut w), (0, if same { 1 } else { 2 }, 0));
            assert!(w.zreg.is_empty());
        }
    }
}

#[test]
fn random_graphs_leave_no_unreachable_pair() {
    let mut leaky_seeds = 0usize;
    let mut tot = Summary::default();
    for seed in 1..=SEEDS as u64 {
        let (s, _) = random_graph::<New>(seed, STEPS, true);
        assert_eq!(s.leak_steps, 0, "新引擎 seed={seed} 留残留");
        assert_eq!(s.alive_chan, 0, "新引擎 seed={seed} 关干净后还有端点");
        tot.torn += s.torn;
        tot.sweeps += s.sweeps;
        tot.max_zreg = tot.max_zreg.max(s.max_zreg);
        tot.max_visits = tot.max_visits.max(s.max_visits);
        tot.max_frames = tot.max_frames.max(s.max_frames);
        tot.max_sweeps_per_op = tot.max_sweeps_per_op.max(s.max_sweeps_per_op);
        let (c, _) = random_graph::<Cur>(seed, STEPS, true);
        leaky_seeds += usize::from(c.final_leaks > 0);
    }
    // 对照成立的前提：这批图里现行引擎确实留残留。
    assert!(leaky_seeds * 10 >= SEEDS * 9, "现行引擎只留下 {leaky_seeds} 个");
    eprintln!(
        "cyclegc: {SEEDS} 图 × {STEPS} 步：新引擎拆 {tot_torn} 对，清扫 {tot_sweeps} 次（单步最多 {per_op}），登记表峰 {zreg}，单次清扫最多看 {visits} 枚令牌，帧峰 {frames}；现行引擎 {leaky_seeds} 张图留残留",
        tot_torn = tot.torn,
        tot_sweeps = tot.sweeps,
        per_op = tot.max_sweeps_per_op,
        zreg = tot.max_zreg,
        visits = tot.max_visits,
        frames = tot.max_frames,
    );
}

#[test]
fn random_graphs_without_cycles_match_current_engine() {
    for seed in 1..=SEEDS as u64 {
        let (a, sa) = random_graph::<Cur>(seed, STEPS, false);
        let (b, sb) = random_graph::<New>(seed, STEPS, false);
        assert_eq!(a.leak_steps, 0, "seed={seed}");
        assert_eq!(sa, sb, "seed={seed}：不带通道令牌的图终态应与现行引擎一致");
        assert_eq!(b.final_leaks, 0, "seed={seed}");
    }
}
