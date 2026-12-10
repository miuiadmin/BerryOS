//! fsmgr 宿主挂具的假内核：顶替 `berry-sys` 里 fsmgr `fat.rs` 用到的那一小面内核出口
//!（VMO、句柄、通道、对象等待、时钟、进程退出码）。**只给 `user/bins/fsmgr/host` 的
//! 宿主测试用**——包名是 `fsmgr-fake-sys`，只是库名借了 `berry_sys`，好让 `fat.rs` 的
//! `use berry_sys::{…}` 原样解析；别的 crate 一律依赖真件。
//!
//!
//! 顶替 `berry-sys` 里 fsmgr `fat.rs` 用到的那一小面内核出口：VMO、句柄、通道、
//! 对象等待、时钟、进程退出码。通道的另一端是一个**同步**的假 vblk：收到
//! OP_READ / OP_WRITE 请求就地照办，把应答排回发送方的收队列，随行的 VMO 别名
//! 用后即关（blkproto client 契约里 driver 的那半边）。
//!
//! 只求 fat.rs 跑得起来的最小语义，不是内核的模型。测试侧的控制面在文件后半
//! （`kernel_reset` / `disk` / `set_now_ns` / `spawn_process` / `set_write_fail_at` …）。

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use berry_blkproto::{encode_reply, parse_request, Req, SECTOR_SZ, ST_BAD, ST_OK, ST_RANGE};

pub type Handle = u32;
pub type Status = i32;
pub type Time = u64;
pub type Rights = u64;

pub const RIGHT_READ: Rights = 1 << 0;
pub const RIGHT_WRITE: Rights = 1 << 1;
pub const RIGHT_TRANSFER: Rights = 1 << 5;
pub const SIGNAL_READABLE: u64 = 1 << 0;
pub const SIGNAL_WRITABLE: u64 = 1 << 1;
pub const CLOCK_MONOTONIC: u32 = 0;
pub const BERRY_ERR_BAD_HANDLE: Status = -9;
pub const BERRY_ERR_INVALID_ARGS: Status = -22;
pub const BERRY_ERR_AGAIN: Status = -11;
pub const BERRY_ERR_BUSY: Status = -16;
pub const BERRY_ERR_TIMED_OUT: Status = -110;

struct Channel {
    queue: VecDeque<(Vec<u8>, Vec<Obj>)>,
}

struct Proc {
    exited: bool,
    code: i32,
}

enum Obj {
    Vmo(Rc<RefCell<Vec<u8>>>),
    Channel(Rc<RefCell<Channel>>),
    Proc(Rc<RefCell<Proc>>),
}

impl Obj {
    fn kind(&self) -> &'static str {
        match self {
            Obj::Vmo(_) => "vmo",
            Obj::Channel(_) => "channel",
            Obj::Proc(_) => "proc",
        }
    }
}

struct Kernel {
    table: BTreeMap<Handle, Obj>,
    next: Handle,
    disk: Vec<u8>,
    /// 第 n 次盘读（1 起）回 ST_BAD；None = 不注入。
    read_fail_at: Option<u64>,
    /// 第 n 次盘写（1 起）回 ST_BAD 且不落盘——None = 不注入。
    write_fail_at: Option<u64>,
    reads: u64,
    writes: u64,
}

thread_local! {
    /// 假内核的全局态。线程局部：cargo test 每条测试各占一线程——各测各的内核，互不串台。
    static K: RefCell<Option<Kernel>> = const { RefCell::new(None) };
}
thread_local! {
    /// 假时钟（纳秒）。线程局部：并行的测试各走各的钟。初值 1 秒——0 在 fat.rs 里是
    /// 「时钟读不出来」的哨兵值。
    static NOW_NS: Cell<u64> = const { Cell::new(1_000_000_000) };
    /// 下一条请求「在途」：假 vblk 照办了却不给应答（收侧超时 / 会话毒化的注入点）。
    static DROP_REPLY: Cell<bool> = const { Cell::new(false) };
}

fn with<R>(f: impl FnOnce(&mut Kernel) -> R) -> R {
    // 不重入：每个出口只在里面调一次 with（serve 之类纯函数拿 &mut Kernel，不再进 with）。
    K.with(|g| {
        let mut g = g.borrow_mut();
        let k = g.as_mut().expect("假内核没起：测试先调 kernel_reset()");
        f(k)
    })
}

impl Kernel {
    fn insert(&mut self, o: Obj) -> Handle {
        while self.table.contains_key(&self.next) {
            self.next = self.next.wrapping_add(1).max(1);
        }
        let h = self.next;
        self.table.insert(h, o);
        self.next = self.next.wrapping_add(1).max(1);
        h
    }
}

unsafe fn slice_at<'a>(p: *const u8, n: usize) -> &'a [u8] {
    // SAFETY: 调用方契约——p 起至少 n 字节可读；n == 0 时不碰指针（空指针也合法）。
    if n == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(p, n) }
    }
}

// —————— fat.rs 用到的内核出口（签名照 berry-sys） ——————

pub fn berry_handle_close(h: Handle) -> Status {
    with(|k| match k.table.remove(&h) {
        Some(_) => 0,
        None => BERRY_ERR_BAD_HANDLE,
    })
}

pub fn berry_handle_duplicate(h: Handle, _rights: Rights, out: *mut Handle) -> Status {
    with(|k| {
        let dup = match k.table.get(&h) {
            Some(Obj::Vmo(v)) => Obj::Vmo(v.clone()),
            Some(Obj::Channel(c)) => Obj::Channel(c.clone()),
            Some(Obj::Proc(p)) => Obj::Proc(p.clone()),
            None => return BERRY_ERR_BAD_HANDLE,
        };
        let n = k.insert(dup);
        // SAFETY: 调用方契约给出有效出参。
        unsafe { *out = n };
        0
    })
}

pub fn berry_object_wait_one(
    h: Handle,
    signals: u64,
    deadline: Time,
    observed: *mut u64,
) -> Status {
    with(|k| {
        let readable = match k.table.get(&h) {
            Some(Obj::Channel(c)) => !c.borrow().queue.is_empty(),
            Some(_) => false,
            None => return BERRY_ERR_BAD_HANDLE,
        };
        let obs = SIGNAL_WRITABLE | if readable { SIGNAL_READABLE } else { 0 };
        // SAFETY: 调用方契约给出有效出参。
        unsafe { *observed = obs };
        if signals & obs != 0 {
            0
        } else if deadline == 0 {
            BERRY_ERR_AGAIN
        } else {
            // 真内核会阻塞到期限再回超时；假内核没有「等一会儿」——直接给超时。
            BERRY_ERR_TIMED_OUT
        }
    })
}

pub fn berry_vmo_create(size: u64, _options: u32, out: *mut Handle) -> Status {
    let n = size as usize;
    let h = with(|k| k.insert(Obj::Vmo(Rc::new(RefCell::new(vec![0u8; n])))));
    // SAFETY: 调用方契约给出有效出参。
    unsafe { *out = h };
    0
}

pub fn berry_vmo_commit(vmo: Handle, _offset: u64, _len: u64) -> Status {
    with(|k| match k.table.get(&vmo) {
        Some(Obj::Vmo(_)) => 0,
        _ => BERRY_ERR_BAD_HANDLE,
    })
}

pub fn berry_vmo_read(vmo: Handle, buf: *mut u8, offset: u64, len: usize) -> Status {
    with(|k| {
        let v = match k.table.get(&vmo) {
            Some(Obj::Vmo(v)) => v.clone(),
            _ => return BERRY_ERR_BAD_HANDLE,
        };
        let d = v.borrow();
        let start = offset as usize;
        match start.checked_add(len).filter(|end| *end <= d.len()) {
            None => BERRY_ERR_INVALID_ARGS,
            Some(end) => {
                // SAFETY: 调用方契约——buf 起至少 len 字节可写；len == 0 不碰指针。
                unsafe { std::ptr::copy_nonoverlapping(d[start..end].as_ptr(), buf, len) };
                0
            }
        }
    })
}

pub fn berry_vmo_write(vmo: Handle, buf: *const u8, offset: u64, len: usize) -> Status {
    with(|k| {
        let v = match k.table.get(&vmo) {
            Some(Obj::Vmo(v)) => v.clone(),
            _ => return BERRY_ERR_BAD_HANDLE,
        };
        let start = offset as usize;
        let src = unsafe { slice_at(buf, len) };
        let mut d = v.borrow_mut();
        match start.checked_add(len).filter(|end| *end <= d.len()) {
            None => BERRY_ERR_INVALID_ARGS,
            Some(end) => {
                d[start..end].copy_from_slice(src);
                0
            }
        }
    })
}

pub fn berry_clock_read(_clock_id: u32, out: *mut Time) -> Status {
    // SAFETY: 调用方契约给出有效出参。
    unsafe { *out = NOW_NS.with(|t| t.get()) };
    0
}

pub fn berry_process_get_exit_code(process: Handle, code: *mut i32) -> Status {
    with(|k| match k.table.get(&process) {
        Some(Obj::Proc(p)) => {
            let p = p.borrow();
            if p.exited {
                // SAFETY: 调用方契约给出有效出参。
                unsafe { *code = p.code };
                0
            } else {
                BERRY_ERR_AGAIN
            }
        }
        _ => BERRY_ERR_BAD_HANDLE,
    })
}

/// 假 vblk 的那半边：解析请求、照办、把随行的 VMO 别名关掉，回状态码。
fn serve(k: &mut Kernel, msg: &[u8], moved: &[Obj]) -> u8 {
    let vmo = moved.iter().find_map(|o| match o {
        Obj::Vmo(v) => Some(v.clone()),
        _ => None,
    });
    let st = match parse_request(msg) {
        None => ST_BAD,
        Some(Req::Read { sector }) => {
            k.reads += 1;
            if k.read_fail_at == Some(k.reads) {
                return ST_BAD; // 注入的瞬时读失败（不毒化会话）
            }
            let Some(v) = vmo else { return ST_BAD };
            let range = sector
                .usize_checked_mul(SECTOR_SZ)
                .and_then(|o| o.checked_add(SECTOR_SZ))
                .filter(|end| *end <= k.disk.len());
            match range {
                None => ST_RANGE,
                Some(end) => {
                    v.borrow_mut()[..SECTOR_SZ].copy_from_slice(&k.disk[end - SECTOR_SZ..end]);
                    ST_OK
                }
            }
        }
        Some(Req::Write { sector }) => {
            k.writes += 1;
            if k.write_fail_at == Some(k.writes) {
                return ST_BAD; // 注入的写失败：盘面不动
            }
            let Some(v) = vmo else { return ST_BAD };
            let range = sector
                .usize_checked_mul(SECTOR_SZ)
                .and_then(|o| o.checked_add(SECTOR_SZ))
                .filter(|end| *end <= k.disk.len());
            match range {
                None => ST_RANGE,
                Some(end) => {
                    k.disk[end - SECTOR_SZ..end].copy_from_slice(&v.borrow()[..SECTOR_SZ]);
                    ST_OK
                }
            }
        }
    };
    st
}

trait U64Ext {
    fn usize_checked_mul(self, n: usize) -> Option<usize>;
}

impl U64Ext for u64 {
    fn usize_checked_mul(self, n: usize) -> Option<usize> {
        usize::try_from(self).ok()?.checked_mul(n)
    }
}

pub fn berry_channel_send(
    ch: Handle,
    bytes: *const u8,
    nbytes: usize,
    handles: *const Handle,
    nhandles: usize,
) -> Status {
    let msg = unsafe { slice_at(bytes, nbytes) }.to_vec();
    let mut hs = Vec::new();
    for i in 0..nhandles {
        // SAFETY: 调用方契约——handles 起至少 nhandles 个 Handle 可读。
        hs.push(unsafe { *handles.add(i) });
    }
    with(|k| {
        let chan = match k.table.get(&ch) {
            Some(Obj::Channel(c)) => c.clone(),
            _ => return BERRY_ERR_BAD_HANDLE,
        };
        if nbytes > 256 || nhandles > 8 {
            return BERRY_ERR_INVALID_ARGS;
        }
        for (i, h) in hs.iter().enumerate() {
            if !k.table.contains_key(h) || hs[..i].contains(h) {
                return BERRY_ERR_INVALID_ARGS; // 坏句柄 / 重复值：表零变化
            }
        }
        // 随行句柄迁出调用者表（原值立即失效）。
        let moved: Vec<Obj> = hs.iter().map(|h| k.table.remove(h).unwrap()).collect();
        let st = serve(k, &msg, &moved); // driver 用后即关：moved 就此丢弃
        if DROP_REPLY.with(|d| d.replace(false)) {
            return 0; // 应答丢了：请求在途，会话状态从此不可知
        }
        let mut rep = [0u8; 1];
        let n = encode_reply(&mut rep, st).expect("在册状态码编得出去");
        chan.borrow_mut()
            .queue
            .push_back((rep[..n].to_vec(), Vec::new()));
        0
    })
}

pub fn berry_channel_recv(
    ch: Handle,
    bytes: *mut u8,
    nbytes: *mut usize,
    handles: *mut Handle,
    nhandles: *mut usize,
) -> Status {
    with(|k| {
        let chan = match k.table.get(&ch) {
            Some(Obj::Channel(c)) => c.clone(),
            _ => return BERRY_ERR_BAD_HANDLE,
        };
        // SAFETY: 调用方契约给出有效出入参。
        let (cap_b, cap_h) = unsafe { (*nbytes, *nhandles) };
        let mut c = chan.borrow_mut();
        let Some(front) = c.queue.front() else {
            return BERRY_ERR_AGAIN;
        };
        if cap_b < front.0.len() || cap_h < front.1.len() {
            return BERRY_ERR_INVALID_ARGS; // 容量不足：消息保原样
        }
        let (m, mh) = c.queue.pop_front().expect("front 刚看过");
        drop(c);
        // SAFETY: 上面核过容量——buf 起至少 m.len() 字节可写。
        unsafe {
            std::ptr::copy_nonoverlapping(m.as_ptr(), bytes, m.len());
            *nbytes = m.len();
        }
        let nh = mh.len();
        for (i, o) in mh.into_iter().enumerate() {
            let h = k.insert(o);
            // SAFETY: 上面核过容量——handles 起至少 nh 个 Handle 可写。
            unsafe { *handles.add(i) = h };
        }
        // SAFETY: 同上。
        unsafe { *nhandles = nh };
        0
    })
}

// —————— 测试侧控制面 ——————

/// 重置假内核：装进一张盘，建好 fsmgr 的 blk 端，回它的句柄。
pub fn kernel_reset(disk: Vec<u8>) -> Handle {
    K.with(|g| {
        *g.borrow_mut() = Some(Kernel {
            table: BTreeMap::new(),
            next: 1,
            disk,
            read_fail_at: None,
            write_fail_at: None,
            reads: 0,
            writes: 0,
        })
    });
    with(|k| {
        k.insert(Obj::Channel(Rc::new(RefCell::new(Channel {
            queue: VecDeque::new(),
        }))))
    })
}

/// 盘面快照。
pub fn disk() -> Vec<u8> {
    with(|k| k.disk.clone())
}

/// 盘长（字节）。
pub fn disk_len() -> usize {
    with(|k| k.disk.len())
}

/// 就地改盘面（造畸形：目录项首簇越域一类）。
pub fn disk_poke(off: usize, b: &[u8]) {
    with(|k| k.disk[off..off + b.len()].copy_from_slice(b));
}

/// 第 n 次盘读（1 起）回 ST_BAD；None = 不注入。
pub fn set_read_fail_at(n: Option<u64>) {
    with(|k| k.read_fail_at = n);
}

/// 第 n 次盘写（1 起）回 ST_BAD 且不落盘；None = 不注入。
pub fn set_write_fail_at(n: Option<u64>) {
    with(|k| k.write_fail_at = n);
}

/// 下一条请求不给应答（收侧超时 / 会话毒化的注入点）；用后自清。
pub fn set_drop_next_reply(on: bool) {
    DROP_REPLY.with(|d| d.set(on));
}

/// （读次数，写次数）——自 reset 起假 vblk 照办的扇区读 / 写。
pub fn io_counts() -> (u64, u64) {
    with(|k| (k.reads, k.writes))
}

/// 假时钟（纳秒）。初值 1 秒——0 在 fat.rs 里是「时钟读不出来」的哨兵值。
pub fn set_now_ns(ns: u64) {
    NOW_NS.with(|t| t.set(ns));
}

pub fn now_ns() -> u64 {
    NOW_NS.with(|t| t.get())
}

/// 造一个进程句柄（写者的自身句柄，`stage_put` 的 `proc`）：`exited` = 一上来就已退出。
pub fn spawn_process(exited: bool) -> Handle {
    with(|k| {
        k.insert(Obj::Proc(Rc::new(RefCell::new(Proc {
            exited,
            code: if exited { 42 } else { 0 },
        }))))
    })
}

/// 让一个活着的进程退出。
pub fn kill(p: Handle) -> bool {
    with(|k| match k.table.get(&p) {
        Some(Obj::Proc(pr)) => {
            pr.borrow_mut().exited = true;
            true
        }
        _ => false,
    })
}

/// 句柄表里现在有什么（查泄漏）：(句柄, 种类)。
pub fn handles() -> Vec<(Handle, &'static str)> {
    with(|k| k.table.iter().map(|(h, o)| (*h, o.kind())).collect())
}
