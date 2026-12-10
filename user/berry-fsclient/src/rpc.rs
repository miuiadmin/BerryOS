//! fs RPC 会话机 + fd 面分片 op（C-1 刀 1 自 bsh 迁居；2026-11-30 fs 私有
//! 应答通道刀重写收发面）。
//!
//! **应答私有（每个请求一条一次性通道）**：请求仍发到全系统共用的请求端
//! （只有 fsmgr 一个人读请求，本来就安全）；发之前新建一对通道，把其中
//! 一端随请求递给 fsmgr，它往这一端答、答完即关；本端在另一端收、收完
//! 即关。任何两个读者（别的进程，或本进程的另一个线程）都读不到对方的
//! 应答——共用队列时代「他者的应答被本端读走、真主按帽干等」的互劫，
//! 从机制上没有了。请求号（txid）仍在应答里回显核对：私有通道上对不上
//! 就是协议破缺。建不出应答通道 = 本次请求失败（不回落共用队列——那条
//! 路已经关死，服务端对不带应答通道的请求不应答）。
//!
//! **会话不再毒化**：收侧超时只让本次请求失败（[`FsErr::Rpc`]）。毒化位
//! 是共用队列时代的防线（迟到的应答会被下一条请求错读）；应答各走各的
//! 通道之后没有迟到应答可错读，超时之后的下一条请求照常。
//!
//! **写事务（一次只许一个）**：写请求（分片 PUT 与 TRUNC）在请求号之后
//! 多带 4 字节 `held`（本进程手里攥着的写事务号，0 = 没有），并随行多带
//! 一份本进程 Process 句柄的 TRANSFER 副本（服务端用它认主人死活）。没有
//! 自身句柄的进程（开机手搭的 svcmgr）不带——它的事务服务端按租期回收。
//! 服务端的成功
//! 应答回「这次写之后你攥着的事务号」，本模块记进进程全局的 [`HELD`]
//! （libc 单线程、一次一个在途请求，静态位即会话位）。写事务被别的**活着
//! 的**进程占着时服务端回 [`ST_BUSY`]，本模块退避一小段再发，到本次操作
//! 自己的帽才上交 [`FsErr::Busy`]。
//!
//! **闲置落盘之后的续写（2026-12-01）**：本进程的事务停了半秒没续写，服务端替它
//! 落盘、把槽让给了别人；下一次写照旧带着旧事务号发出去，服务端把文件读回接着写、
//! 在应答里换发新事务号（记进 [`HELD`]，调用方看不见）。落盘之后这个文件被别的写者
//! 重写过的，这一次写回 [`ST_CONFLICT`] → [`FsErr::Conflict`]（不重试）。
//!
//! 双帽不变：常规 [`TIMEOUT_NS`] 10 秒；commit 面 [`crate::FS_COMMIT_CAP_NS`]
//! 90 秒（分片 PUT 与 TRUNC 都走它——服务端落盘是一串串行扇区 RPC；走盘的
//! MKDIR / UNLINK 与走目录簇链的 LOOKUP / READDIR / STAT / STATFS 同帽）。
//! 两顶帽与「哪个 op 取哪顶」住在根模块（[`op_cap`]），宿主可测；本模块各
//! 入口一律经 `op_cap(Op::…)` 取帽。
//!
//! fd 面 op（libc 刀 2 的原料，全部零分配——berry-libc 是纯 core crate）：
//! - 读：`get_chunk(path, off)` 单片 GET（≤CHUNK 短读合法，POSIX 短读面；
//!   调用方循环至 more=0 / EOF）。
//! - 写：`put_chunk(path, off, data)` 单片 PUT（data ≤CHUNK）+ close 时
//!   `commit(path, size)` = TRUNC——**写通道 commit 点 = close**（C-1 裁决
//!   2，bsh `>` 两段式同款）。
//! - 状态五 op：lookup / mkdir / unlink / readdir（分页：`readdir_page`
//!   一页、`readdir_each` 整目录）/ stat。
//! - 卷级：`statfs()` → [`Statfs`]（C-2 刀 2——df/statfs 桩的原料，无路径
//!   参：v1 单 FAT 卷、卷级）。
//!
//! `cfg(not(test))` 整模块：berry-sys 的 syscall 符号在宿主不存在——host
//! 测试只盖 lib.rs 纯函数面（写应答的归类 [`crate::wr_next`]）；none target
//! 编译由 workspace `cargo build`（build-user pass2）覆盖、真执行由 QEMU
//! 面覆盖。

use berry_fsproto::{
    encode_get, encode_lookup, encode_mkdir, encode_put, encode_readdir, encode_stat,
    encode_statfs, encode_trunc, encode_unlink, hdr_txid, parse_reply_dir, parse_reply_get,
    parse_reply_stat, parse_reply_statfs, parse_reply_wr, Statfs, DIR_HDR, HDR, ST_OK,
};
use berry_sys::{
    berry_channel_create, berry_channel_recv, berry_channel_send, berry_clock_read,
    berry_handle_close, berry_handle_duplicate, berry_object_wait_one, berry_thread_sleep,
    Handle, BERRY_ERR_AGAIN, BERRY_ERR_BUSY, CLOCK_MONOTONIC, RIGHT_TRANSFER, SIGNAL_READABLE,
    SIGNAL_WRITABLE,
};

use crate::{dir_each, op_cap, put_frames, st_to_err, wr_next, FsErr, Op, WrNext, RPC_BUF, TIMEOUT_NS};

/// 写事务回忙（别的活进程占着暂存槽）之后的退避：20 毫秒。写事务通常
/// 几毫秒到一秒内落盘；退避太密白耗请求端队列，太疏把交互面的写拖慢。
pub const BUSY_BACKOFF_NS: u64 = 20 * 1_000_000;

/// txid 发号器（P1-1）：0 保留——fsmgr 对取不出 txid 的截断帧回显 0，真
/// 请求永不取 0（错配即弃，诚实超时面）；fetch_add 回绕跳 0。libc 单进程
/// 长驻（单线程根基），静态位即会话位。
static NEXT_TXID: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(1);

/// 本进程的 Process 句柄（env 块 gift[3]，libc 启动时经 [`set_self_proc`]
/// 登记；0 = 未交付——写请求就不带主人句柄）。
static SELF_PROC: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 本进程手里攥着的写事务号（服务端在每次写的成功应答里告知；0 = 没有）。
static HELD: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

/// 取下一请求号（≥1；回绕跳 0）。
fn next_txid() -> u32 {
    let t = NEXT_TXID.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
    if t == 0 {
        NEXT_TXID.store(1, core::sync::atomic::Ordering::Relaxed);
        1
    } else {
        t
    }
}

/// 登记「自己的 Process 句柄」（libc 启动时调一次）。写请求随行带它的一份
/// TRANSFER 副本，服务端据此认写事务的主人死活——主人死了，它留在暂存
/// 槽里的半截内容由下一个写者触发落盘回收。
pub fn set_self_proc(h: Handle) {
    SELF_PROC.store(h, core::sync::atomic::Ordering::Relaxed);
}

/// 本进程此刻攥着的写事务号（诊断访问器；0 = 没有）。
pub fn held_txn() -> u32 {
    HELD.load(core::sync::atomic::Ordering::Relaxed)
}

/// now = clock_read；**失败按 0 处理**——调用方见 0 即按死路处理（时钟
/// 不可用时请求没有可等的期限，快速失败不静默自旋）。
fn now() -> u64 {
    let mut t = 0u64;
    if berry_clock_read(CLOCK_MONOTONIC, &mut t) != 0 {
        return 0;
    }
    t
}

/// 一次请求（返回应答长度入 buf；None = 断链）。`txid` = 本请求请求号
/// （调用方编码进请求的同一值）；`deadline` = 收侧 READABLE 的绝对期限
/// （调用方按帽算好）；`wr` = 写请求（随行多带一份自身 Process 句柄）。
///
/// 发送侧：EBUSY → 阻塞等 WRITABLE（10s 帽重臂——console_write 同款契约，
/// 雷 2 纪律：不自旋）；发送侧失败**不毒化**（请求未发出、无应答可迟
/// 到），随行句柄没被拿走、自己关掉。
///
/// 收侧：只在本请求的私有应答端上收；空队阻塞等 READABLE 到 `deadline`
/// 为止，超时 = None（只是这一次失败）。应答帧的 txid 与本请求不符 = 协
/// 议破缺（私有通道上不存在「他者的应答」）。
///
/// 用完的应答端必关：两端都关了内核才把这一对连同队列销毁（每次请求建
/// 拆一对，任何一条路径漏关都是按请求次数累积的泄漏）。
fn rpc(
    h: Handle,
    buf: &mut [u8; RPC_BUF],
    reqlen: usize,
    txid: u32,
    deadline: u64,
    wr: bool,
) -> Option<usize> {
    let mut cli: Handle = 0;
    let mut srv: Handle = 0;
    if berry_channel_create(0, &mut cli, &mut srv) != 0 {
        return None; // 建不出应答通道（每进程端点帽满等）= 本次请求失败
    }
    let mut hs = [0 as Handle; 2];
    let mut nh = 1usize;
    hs[0] = srv;
    if wr {
        let p = SELF_PROC.load(core::sync::atomic::Ordering::Relaxed);
        if p != 0 {
            let mut proc: Handle = 0;
            if berry_handle_duplicate(p, RIGHT_TRANSFER, &mut proc) == 0 {
                hs[1] = proc;
                nh = 2;
            }
        }
    }
    let mut wr_deadline = 0u64;
    let sent = loop {
        let s = berry_channel_send(h, buf.as_ptr(), reqlen, hs.as_ptr(), nh);
        if s == 0 {
            break true;
        }
        if s != BERRY_ERR_BUSY {
            break false;
        }
        if wr_deadline == 0 {
            wr_deadline = now() + TIMEOUT_NS;
        }
        let mut obs = 0u64;
        if berry_object_wait_one(h, SIGNAL_WRITABLE, wr_deadline, &mut obs) != 0 {
            break false;
        }
        wr_deadline = 0; // 重臂（命中后若仍满则续等——公平排队）
    };
    if !sent {
        // 请求没发出去：随行句柄原样在本进程表里（内核「任一步失败 = 调用
        // 者表零变化」），连同应答端一起自己收尾。
        for i in 0..nh {
            let _ = berry_handle_close(hs[i]);
        }
        let _ = berry_handle_close(cli);
        return None;
    }
    let out = loop {
        let mut nb = buf.len();
        let mut nh_rep = 0usize;
        let s = berry_channel_recv(cli, buf.as_mut_ptr(), &mut nb, core::ptr::null_mut(), &mut nh_rep);
        if s == 0 {
            break match hdr_txid(&buf[..nb]) {
                Some(t) if t == txid => Some(nb), // 本请求应答
                _ => None,                         // 私有通道上号不对 = 协议破缺
            };
        }
        if s != BERRY_ERR_AGAIN {
            break None; // 应答端坏了（对端死了应答不来 = 等到期限；别的错 = 断链）
        }
        let mut obs = 0u64;
        if berry_object_wait_one(cli, SIGNAL_READABLE, deadline, &mut obs) != 0 {
            break None; // 到期限：这一次失败，会话不作废
        }
    };
    let _ = berry_handle_close(cli);
    out
}

/// st 应答单趟（应答恰 [`HDR`] 字节 st+txid；读面与状态面）。长度破缺 =
/// 协议面 Rpc。帽 = `cap`（相对时长）。
fn rpc_status(h: Handle, buf: &mut [u8; RPC_BUF], reqlen: usize, txid: u32, cap: u64) -> Result<(), FsErr> {
    let t = now();
    if t == 0 {
        return Err(FsErr::Rpc);
    }
    let n = rpc(h, buf, reqlen, txid, t + cap, false).ok_or(FsErr::Rpc)?;
    if n == HDR {
        if buf[0] == ST_OK {
            return Ok(());
        }
        return Err(st_to_err(buf[0]));
    }
    Err(FsErr::Rpc)
}

/// 写操作（分片 PUT 与 TRUNC 共用）：`enc(buf, txid)` 把请求编进缓冲、回
/// 长度；忙就退避重试，直到本次操作自己的帽（`cap`）才上交
/// [`FsErr::Busy`]；成功后把服务端告知的事务号记进 [`HELD`]。返回这次写
/// 之后攥着的事务号。
fn write_op(
    h: Handle,
    cap: u64,
    mut enc: impl FnMut(&mut [u8; RPC_BUF], u32) -> Option<usize>,
) -> Result<u32, FsErr> {
    let mut buf = [0u8; RPC_BUF];
    let t0 = now();
    if t0 == 0 {
        return Err(FsErr::Rpc); // 时钟不可用：没有可等的期限，快速失败
    }
    let deadline = t0 + cap;
    loop {
        let txid = next_txid();
        let l = enc(&mut buf, txid).ok_or(FsErr::Rpc)?;
        // 断链或应答解析不出来都是 None（归 Rpc）；应答里的状态码原样交给归类。
        let reply = rpc(h, &mut buf, l, txid, deadline, true).and_then(|n| parse_reply_wr(&buf[..n]));
        match wr_next(reply) {
            WrNext::Hold(now) => {
                HELD.store(now, core::sync::atomic::Ordering::Relaxed);
                return Ok(now);
            }
            WrNext::Retry => {
                let t = now();
                if t == 0 || t.saturating_add(BUSY_BACKOFF_NS) >= deadline {
                    return Err(FsErr::Busy); // 到帽：写事务一直被别人占着
                }
                let _ = berry_thread_sleep(t + BUSY_BACKOFF_NS);
            }
            WrNext::Fail(e) => return Err(e),
        }
    }
}

/// GET 单片（fd read 面）：`GET(path, off)` → 数据搬进 `buf[0..len]`（≤
/// CHUNK，短读合法）；`(len, more)` ——EOF = `(0, false)`。服务端不变量
/// more=true ⇒ dlen≥1，破缺 = Rpc。帽 = 常规 [`TIMEOUT_NS`]（bsh fs_get
/// 同值零漂移）。
pub fn get_chunk(
    h: Handle,
    path: &[u8],
    off: u32,
    buf: &mut [u8; RPC_BUF],
) -> Result<(usize, bool), FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    let t = now();
    if t == 0 {
        return Err(FsErr::Rpc);
    }
    let txid = next_txid();
    let l = encode_get(buf, txid, path, off).ok_or(FsErr::Rpc)?;
    let n = rpc(h, buf, l, txid, t + op_cap(Op::Get), false).ok_or(FsErr::Rpc)?;
    // 数据在应答帧中部——前移到 buf[0..]（copy_within：源/目的同缓冲重叠，
    // copy_from_slice 对自重叠是 memcpy 契约 UB——P6 A-7 实踩雷）。
    let (len, more, src) = match parse_reply_get(&buf[..n]).ok_or(FsErr::Rpc)? {
        Ok(g) => {
            if g.more && g.data.is_empty() {
                return Err(FsErr::Rpc);
            }
            let src = g.data.as_ptr() as usize - buf.as_ptr() as usize;
            (g.data.len(), g.more, src)
        }
        Err(st) => return Err(st_to_err(st)),
    };
    buf.copy_within(src..src + len, 0);
    Ok((len, more))
}

/// PUT 单片（fd write 面）：`PUT(path, off, data)`——off 超现长零填充扩容
/// （staging）；data ≤CHUNK 由调用方分片。帽 = [`crate::FS_COMMIT_CAP_NS`]（服务
/// 端落盘是一串扇区 RPC；写事务回忙时也在同一顶帽内退避重试）。
///
/// 路径长到一帧装不下整片时（wire 路径 ≥ 50 字节：`15 + 路径 + 192 > 256`）由
/// [`put_frames`] 按帧上限自动拆成多帧、每帧各发一次写请求（各带此刻攥着的事务号）——
/// 此前这种路径上整片 PUT 编不进请求缓冲，写恒回 `Rpc`（2026-12-08 storage-fs 车道实抓）。
pub fn put_chunk(h: Handle, path: &[u8], off: u32, data: &[u8]) -> Result<(), FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    put_frames(RPC_BUF, path.len(), off, data, |at, piece| {
        let held = HELD.load(core::sync::atomic::Ordering::Relaxed);
        write_op(h, op_cap(Op::Put), |buf, txid| encode_put(buf, txid, held, path, at, piece)).map(|_| ())
    })
}

/// 写通道 commit（close 面，C-1 裁决 2）：`TRUNC(path, size)`——staging 落
/// 定；空数据文件 = size 0（`echo > f` 建空文件面）。帽同 [`put_chunk`]。
///
/// 落盘请求因续写撞车被拒（[`FsErr::Conflict`]）时，事务到此为止：把 [`HELD`] 清零
/// ——之后本进程再写，从新事务起（不然带着旧事务号再去写同一个文件，服务端还会
/// 把它当成那个已被别人重写的事务的续写，照拒）。分片写被拒时不清：这个句柄关闭时的
/// 落盘请求还要带着旧事务号去被拒，别人重写的文件才不会被它的关闭截掉。
pub fn commit(h: Handle, path: &[u8], size: u32) -> Result<(), FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    let held = HELD.load(core::sync::atomic::Ordering::Relaxed);
    let r = write_op(h, op_cap(Op::Trunc), |buf, txid| encode_trunc(buf, txid, held, path, size)).map(|_| ());
    if matches!(r, Err(FsErr::Conflict)) {
        HELD.store(0, core::sync::atomic::Ordering::Relaxed);
    }
    r
}

/// LOOKUP `<path>`（存在性探针 = open 快速失败面；RAM 树 → FAT 回落，
/// 帽按链走查 worst = [`crate::FS_COMMIT_CAP_NS`]）。
pub fn lookup(h: Handle, path: &[u8]) -> Result<(), FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    let mut buf = [0u8; RPC_BUF];
    let txid = next_txid();
    let l = encode_lookup(&mut buf, txid, path).ok_or(FsErr::Rpc)?;
    rpc_status(h, &mut buf, l, txid, op_cap(Op::Lookup))
}

/// MKDIR `<path>`（已存在 → Exists）。全大写 8.3 路径且父目录在 FAT 盘上时
/// 服务端真落盘（写新目录簇、双 FAT、父目录项；父目录恰需长簇时更多），
/// 帽同 [`crate::FS_COMMIT_CAP_NS`]（2026-12-09 起——此前沿用 10s 常规帽，是
/// 2026-12-03 落盘化时漏改的）；小写名进 RAM 树，快路径不受影响。
pub fn mkdir(h: Handle, path: &[u8]) -> Result<(), FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    let mut buf = [0u8; RPC_BUF];
    let txid = next_txid();
    let l = encode_mkdir(&mut buf, txid, path).ok_or(FsErr::Rpc)?;
    rpc_status(h, &mut buf, l, txid, op_cap(Op::Mkdir))
}

/// UNLINK `<path>`：文件或**空目录**（非空目录 → NotEmpty）。FAT 面的删除
/// 要走目录簇链判空（至多 16 簇）再落盘（目录项、双 FAT），帽同
/// [`crate::FS_COMMIT_CAP_NS`]（2026-12-09 起，缘由同 [`mkdir`]）。
pub fn unlink(h: Handle, path: &[u8]) -> Result<(), FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    let mut buf = [0u8; RPC_BUF];
    let txid = next_txid();
    let l = encode_unlink(&mut buf, txid, path).ok_or(FsErr::Rpc)?;
    rpc_status(h, &mut buf, l, txid, op_cap(Op::Unlink))
}

/// READDIR 一页（2026-11-29 分页刀）：请求带 `start`（目录内项序，0 = 首页）。
/// 成功 = (子名 blob 长, 本页项数, more)：子名 blob（NUL 连接）落在
/// `buf[0..len]`，类型字节数组（每名一字节 TYPE_FILE/TYPE_DIR，与名同序）
/// 紧随其后 `buf[len..len+cnt]`。文件目标 → Bad；FAT 目录回落 = 链走查
/// → [`crate::FS_COMMIT_CAP_NS`]。整目录的循环取用 [`readdir_each`]。
pub fn readdir_page(
    h: Handle,
    path: &[u8],
    start: u32,
    buf: &mut [u8; RPC_BUF],
) -> Result<(usize, usize, bool), FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    let t = now();
    if t == 0 {
        return Err(FsErr::Rpc);
    }
    let txid = next_txid();
    let l = encode_readdir(buf, txid, path, start).ok_or(FsErr::Rpc)?;
    let n = rpc(h, buf, l, txid, t + op_cap(Op::Readdir), false).ok_or(FsErr::Rpc)?;
    let (nl, k, more) = match parse_reply_dir(&buf[..n]).ok_or(FsErr::Rpc)? {
        Ok(p) => (p.names.len(), p.ty.len(), p.more),
        Err(st) => return Err(st_to_err(st)),
    };
    // 搬到缓冲头（调用方按 buf[0..nl] / buf[nl..nl+k] 取）：names 左移
    // DIR_HDR 字节——目的区右端 nl 不超过 ty 源区左端 DIR_HDR + nl，不碰
    // ty；再搬 ty。
    buf.copy_within(DIR_HDR..DIR_HDR + nl, 0);
    buf.copy_within(DIR_HDR + nl..DIR_HDR + nl + k, nl);
    Ok((nl, k, more))
}

/// READDIR 全目录（严格串行会话内逐页取到 more=0）：每一项按目录内项序
/// 交给 `sink(name, ty)`（ty = TYPE_FILE/TYPE_DIR）；sink 返回 false = 够
/// 了，不再取后续页。任一页失败 → Err（此前已交给 sink 的项不收回——
/// 调用方整体作废：libc opendir 失败、files 应用清空后报错）。循环本体
/// 是纯函数 [`dir_each`]（宿主可测）。
pub fn readdir_each<F>(h: Handle, path: &[u8], sink: F) -> Result<(), FsErr>
where
    F: FnMut(&[u8], u8) -> bool,
{
    let mut buf = [0u8; RPC_BUF];
    dir_each(&mut buf, sink, |start, buf| readdir_page(h, path, start, buf))
}

/// STAT `<path>`：`(TYPE_FILE, 字节数)` / `(TYPE_DIR, 子项数)`——libc 的
/// fstat/stat 整形（`st_mode_of`）与 SEEK_END 的 size 都从这里取。帽同
/// READDIR（FAT 回落 = 同一链走查）。
pub fn stat(h: Handle, path: &[u8]) -> Result<(u8, u32), FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    let t = now();
    if t == 0 {
        return Err(FsErr::Rpc);
    }
    let mut buf = [0u8; RPC_BUF];
    let txid = next_txid();
    let l = encode_stat(&mut buf, txid, path).ok_or(FsErr::Rpc)?;
    let n = rpc(h, &mut buf, l, txid, t + op_cap(Op::Stat), false).ok_or(FsErr::Rpc)?;
    match parse_reply_stat(&buf[..n]).ok_or(FsErr::Rpc)? {
        Ok(r) => Ok(r),
        Err(st) => Err(st_to_err(st)),
    }
}

/// 卷级几何/空闲真值（STATFS——C-2 刀 2，df/statfs 桩的原料；请求无路径
/// 参：v1 单 FAT 卷、卷级）。帽 = [`crate::FS_COMMIT_CAP_NS`]：服务端一次性走全
/// FAT 扇区 RPC（比单链走查更重的 worst 路径——「收侧帽按服务端 worst
/// 路径成本定值」纪律，P6 A-6）。
pub fn statfs(h: Handle) -> Result<Statfs, FsErr> {
    if h == 0 {
        return Err(FsErr::NoFs);
    }
    let t = now();
    if t == 0 {
        return Err(FsErr::Rpc);
    }
    let mut buf = [0u8; RPC_BUF];
    let txid = next_txid();
    let l = encode_statfs(&mut buf, txid).ok_or(FsErr::Rpc)?;
    let n = rpc(h, &mut buf, l, txid, t + op_cap(Op::Statfs), false).ok_or(FsErr::Rpc)?;
    match parse_reply_statfs(&buf[..n]).ok_or(FsErr::Rpc)? {
        Ok(s) => Ok(s),
        Err(st) => Err(st_to_err(st)),
    }
}
