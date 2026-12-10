//! # berry-fsclient —— fs 服务客户端会话机 + libc 文件面纯函数（C-1 刀 1）
//!
//! ## Overview (for crates.io users)
//!
//! Client side of the [BerryOS](https://github.com/miuiadmin/BerryOS)
//! filesystem-service RPC, in two layers: pure faces (fd-table, cwd
//! joining, stat shaping, dirent decoding) plus the syscall-touching
//! session core (`cfg(not(test))` — host tests never link the syscall
//! surface). It feeds the berry-libc file layer. v1 honest gaps
//! (write-open truncation semantics) are documented in the zh-CN
//! sections below.
//!
//! Status: experimental (0.1.0) — the API moves with the BerryOS v1
//! wire format. Repo docs are mostly zh-CN.
//!
//! 合约源 = `docs/VM里程碑设计草案-v1.0.md` §C-1。两层：
//!
//! - **纯函数面**（本文件，host 测试）：fd 3+ 表项的客户端游标模型、cwd
//!   拼接、stat 整形、dirent 解码、ST_*→FsErr 映射——libc（刀 2）把这些
//!   组装成 open/close/read/write/lseek/stat/opendir/readdir/chdir/getcwd。
//!   socket/epoll/DNS 映射纯函数（A3/A4）与 netd 端点登记状态机
//!   （`AttachFsm`，私有应答通道 1b）同在本文件。
//! - **会话机**（`rpc` 模块，`cfg(not(test))`）：自 bsh 迁居的 fs_rpc 核心
//!   （严格串行 RPC + P1-1 请求号 txid——每请求自增取号、应答按号匹配，
//!   他者/迟到应答弃收不静默错配；任一收侧超时即毒化会话、90s commit /
//!   10s 常规双帽、EBUSY 阻塞重试形态）+ fd 面分片 op。协议面全按
//!   berry-fsproto 单源消费：v1 四 op（PUT/TRUNC/GET/LIST——GET/PUT 自带
//!   off，客户端游标 = 服务端无会话）+ v2 五 op（LOOKUP/MKDIR/UNLINK/
//!   READDIR/STAT）；READDIR 自 2026-11-29 分页刀起带 start、页内每名带
//!   类型字节（`readdir_page` 一页、`readdir_each` 整目录——循环本体
//!   [`dir_each`] 是纯函数，宿主可测）；C-2 刀 2 新增 STATFS（卷级几何/空闲真值，
//!   无路径参——df/statfs 桩的原料），协议 9→10 op。
//!
//! ## C-1 两裁决（随五刀拆解单批准）
//!
//! 1. **fd 表 = libc 侧客户端游标**：fd≥3 表项存 `{wire 路径, 偏移, 标志}`；
//!    read → `GET(path, off)`、write → `PUT(path, off)`。
//! 2. **写通道 commit 点 = close**：写 fd 走 PUT 累积 staging，`close()` 以
//!    最终游标发 `TRUNC(size)` 提交——与 bsh `>` 两段式同款，fsmgr 语义
//!    零改动（`take` 归还表项、调用方按 `writable` 决定 TRUNC 即此形状）。
//!
//! ## v1 诚实缺口（文档化，v2 再议）
//!
//! - 写打开一律截断语义（close 时 TRUNC(游标)——`O_APPEND`/不截断打开 v2）。
//! - lseek 越过 `FILE_SIZE_MAX` 拒绝（协议 off 域帽；POSIX 允许越界 seek、
//!   帽内才可达）。
//! - 目录两页之间被改动（RAM 树可写）时，整目录列举可能重复或漏掉一项
//!   （READDIR 按项序续页，无目录快照）——重新列目录即正；快照随 v2 裁决。
//!
//! 帽常量与状态码自 berry-fsproto 单源引；`berry-fstree`/`berry-fatfs` 同
//! 先例：「不长第二套」。

#![cfg_attr(not(test), no_std)]

// 会话机 + fd 面 op（host 测试只盖纯函数面——berry-sys 符号宿主不存在，
// 不链接；none/musl target 编译由 workspace cargo build 覆盖）。
#[cfg(not(test))]
mod rpc;
#[cfg(not(test))]
pub use rpc::*;

// 单源再出口：libc（刀 2）只 dep 本 crate 即得帽常量；Statfs（C-2 刀 2
// statfs() 的应答结构）同源再出口——消费方不直 dep berry-fsproto。
pub use berry_fsproto::{
    put_data_cap, sandbox_app_id_valid, CHUNK, FILE_SIZE_MAX, NAME_MAX, PATH_DEPTH_MAX, PATH_MAX,
    PUT_OVERHEAD, TYPE_DIR, TYPE_FILE, Statfs,
};

/// 十维整顿方向 10：`$appdata` 沙箱客户端路径拼装与逃逸防线（`/DATA/<APP_ID>[/<rel>]`）。
///
/// - 校验 `app_id` 合法性复用 `berry_fsproto::sandbox_app_id_valid` 单源；
/// - 拒绝对根路径、空段 `//`、`.`/`..` 回退、反斜杠 `\`、冒号 `:` 与 NUL 字节；
/// - 段规则与 [`resolve_path`] 同一口径：每段只含 `[A-Za-z0-9._-]`、不超过 [`NAME_MAX`]，
///   连 `DATA` 与应用号在内不超过 [`PATH_DEPTH_MAX`] 段——**回 `Some` 的路径下游一定解析
///   得动**（此前段字符集与段数不查，`a b` 这种拼得出、走到请求面才被拒，
///   2026-12-09 storage-fs 车道实抓）；
/// - 输出不超过 `PATH_MAX`（且适配 `out` 缓冲），越界或非法一律返回 `None`，`out` 一字不动。
pub fn appdata_scoped_path(app_id: &[u8], rel: &[u8], out: &mut [u8]) -> Option<usize> {
    if !sandbox_app_id_valid(app_id) {
        return None;
    }
    const PREFIX: &[u8] = b"/DATA/";
    let base_len = PREFIX.len() + app_id.len();
    if rel.is_empty() {
        if base_len > PATH_MAX || base_len > out.len() {
            return None;
        }
        out[..PREFIX.len()].copy_from_slice(PREFIX);
        out[PREFIX.len()..base_len].copy_from_slice(app_id);
        return Some(base_len);
    }
    if rel.first() == Some(&b'/')
        || rel.last() == Some(&b'/')
        || rel.iter().any(|&b| matches!(b, 0 | b'\\' | b':'))
    {
        return None;
    }
    let mut depth = 2usize; // DATA 与应用号
    for seg in rel.split(|&b| b == b'/') {
        depth += 1;
        if seg.is_empty()
            || seg == b"."
            || seg == b".."
            || seg.len() > NAME_MAX
            || !seg.iter().all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        {
            return None;
        }
    }
    if depth > PATH_DEPTH_MAX {
        return None;
    }
    let total = base_len.checked_add(1)?.checked_add(rel.len())?;
    if total > PATH_MAX || total > out.len() {
        return None;
    }
    out[..PREFIX.len()].copy_from_slice(PREFIX);
    out[PREFIX.len()..base_len].copy_from_slice(app_id);
    out[base_len] = b'/';
    out[base_len + 1..total].copy_from_slice(rel);
    Some(total)
}

/// RPC 请求/应答缓冲（通道单消息 inline 帽 = 256；长路径 PUT 由 [`put_frames`]
/// 按 [`put_data_cap`] 拆成 ≤本帽的帧发送）。
pub const RPC_BUF: usize = 256;

/// 常规收侧帽（只碰内存的 op：RAM 树、暂存槽里的分片、单片 GET）——10 秒。
pub const TIMEOUT_NS: u64 = 10 * 1_000_000_000;

/// commit 面收侧帽（服务端要走盘的 op）——90 秒。服务端落盘是一串**串行扇区
/// RPC**（16KiB 帽文件 worst ≈ 22 次），TCG 下每次往返 ~0.8s——10s 常规帽
/// **结构性误杀**；90s 覆盖帽文件 worst 仍有 4x 余量，真挂死由 smoke 侧标记帽
/// 兜底，交互面 v1 接受单命令阻塞（异步 commit/后台 flush 随 v2）。
///
/// MKDIR / UNLINK 自 2026-12-03 FAT 子目录写入刀起同样落盘，却一直留在常规帽上
/// （2026-12-09 storage-fs 车道实抓）。宿主挂具实测的服务端 worst 扇区 RPC 次数
/// （FAT16 基准盘，每簇 4 扇区）：MKDIR 在父目录恰需长簇时 25 次（≈20s）、UNLINK
/// 一个 16 簇到帽的空目录 76 次（≈61s）、UNLINK 1MiB 文件 8 次（≈6.4s）——都越过
/// 或贴着 10s。按「收侧帽按服务端 worst 路径成本定值」纪律（P6 A-6），走盘的 op
/// 一律取本帽；哪个 op 走盘由 [`Op`] / [`op_cap`] 单源钉住（宿主可测）。
pub const FS_COMMIT_CAP_NS: u64 = 90 * 1_000_000_000;

/// fs 请求的种类——收侧帽的单源表。`rpc` 模块的每个入口都经 [`op_cap`] 取帽，
/// 不在各入口各写一个常量（帽与服务端真实路径成本脱节就是从这里长出来的）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// 分片 PUT：落盘可能发生在换目标 / 回收旧事务时。
    Put,
    /// TRUNC：commit 触发点。
    Trunc,
    /// 单片 GET：命中 RAM 树或暂存槽则零 RPC；盘上文件的簇读是常数次扇区 RPC。
    Get,
    /// LIST（根名列）。
    List,
    /// LOOKUP：RAM 未命中回落 FAT，要走目录簇链。
    Lookup,
    /// MKDIR：8.3 路径真落盘（新目录簇、双 FAT、父目录项）。
    Mkdir,
    /// UNLINK：走目录簇链判空后落盘（目录项、双 FAT）。
    Unlink,
    /// READDIR：FAT 目录逐簇走链。
    Readdir,
    /// STAT：RAM 未命中回落 FAT 簇链走查。
    Stat,
    /// STATFS：空闲缓存置脏时整读盘面 FAT。
    Statfs,
}

/// 每个 op 的收侧帽（纳秒）：走盘的取 [`FS_COMMIT_CAP_NS`]，只碰内存的取 [`TIMEOUT_NS`]。
pub const fn op_cap(op: Op) -> u64 {
    match op {
        Op::Get | Op::List => TIMEOUT_NS,
        Op::Put
        | Op::Trunc
        | Op::Lookup
        | Op::Mkdir
        | Op::Unlink
        | Op::Readdir
        | Op::Stat
        | Op::Statfs => FS_COMMIT_CAP_NS,
    }
}

use berry_fsproto::{ST_BAD, ST_BUSY, ST_CONFLICT, ST_EXISTS, ST_FULL, ST_NOEMPTY, ST_NOENT};

/// fs RPC 错误面（自 bsh 迁居，text/code = shell 诊断/退出码面）。NoFs =
/// fs 服务未拉起（fs gift == 0——降级不死调用方）；Rpc = 通道/协议断链
/// （收侧超时（含毒化）/解析失败/发送失败——服务死或拓扑破缺）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsErr {
    NoFs,
    Noent,
    Full,
    Bad,
    Exists,
    NotEmpty,
    /// 写事务被别的活进程占着，客户端库退避重试到帽也没轮到（fs 私有
    /// 应答通道刀：一次只许一个写事务，服务端把关）。
    Busy,
    /// 续写撞车（闲置落盘刀，2026-12-01）：本进程攥着的写事务被服务端替它落过盘，
    /// 之后别的写者又重写了同一个文件——这一次写不续了（重试也没用），盘上留着
    /// 别人重写的完整版本。
    Conflict,
    Rpc,
}

impl FsErr {
    pub fn text(&self) -> &'static str {
        match self {
            FsErr::NoFs => "fs not available",
            FsErr::Noent => "not found",
            FsErr::Full => "no space",
            FsErr::Bad => "bad path",
            FsErr::Exists => "exists",
            FsErr::NotEmpty => "dir not empty",
            FsErr::Busy => "fs write busy",
            FsErr::Conflict => "fs write conflict",
            FsErr::Rpc => "fs unreachable",
        }
    }
    /// shell 退出码面（bsh 现值迁移：Noent=127 not found，其余 1）。
    pub fn code(&self) -> i32 {
        match self {
            FsErr::NoFs => 1,
            FsErr::Noent => 127,
            FsErr::Full => 1,
            FsErr::Bad => 1,
            FsErr::Exists => 1,
            FsErr::NotEmpty => 1,
            FsErr::Busy => 1,
            FsErr::Conflict => 1,
            FsErr::Rpc => 1,
        }
    }
}

/// 应答 st 码 → FsErr（未知码 = Rpc——协议面只认在册常量；bsh `st_err`
/// 迁居）。errno 整型映射归 libc（刀 2）——协议面错误与 errno 是两层。
pub fn st_to_err(st: u8) -> FsErr {
    match st {
        ST_NOENT => FsErr::Noent,
        ST_FULL => FsErr::Full,
        ST_BAD => FsErr::Bad,
        ST_EXISTS => FsErr::Exists,
        ST_NOEMPTY => FsErr::NotEmpty,
        ST_BUSY => FsErr::Busy,
        ST_CONFLICT => FsErr::Conflict,
        _ => FsErr::Rpc,
    }
}

/// 写应答的归类（fs 私有应答通道刀；零 I/O——rpc 模块的忙重试环按它走）：
/// 服务端回了「这次写之后攥着的事务号」→ [`WrNext::Hold`]（记进会话位）；
/// 回忙 → [`WrNext::Retry`]（攥着的不变，退避后再发）；别的失败 →
/// [`WrNext::Fail`]（原样上交，攥着的不变——续写撞车也一样：分片写被拒时攥着的
/// 不变，这个句柄关闭时的落盘请求带着旧事务号，服务端照旧拒，别人重写的文件不会被
/// 它的关闭截掉；落盘请求被拒之后事务才算完，见 [`rpc::commit`]）。应答解析不出来 =
/// 协议破缺，归 Rpc。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrNext {
    Hold(u32),
    Retry,
    Fail(FsErr),
}

/// 见 [`WrNext`]。入参 = `berry_fsproto::parse_reply_wr` 的结果；`None`（应答
/// 解析不出来 = 协议破缺）归 [`FsErr::Rpc`]。
pub fn wr_next(reply: Option<Result<u32, u8>>) -> WrNext {
    match reply {
        Some(Ok(now)) => WrNext::Hold(now),
        Some(Err(st)) => match st_to_err(st) {
            FsErr::Busy => WrNext::Retry,
            e => WrNext::Fail(e),
        },
        None => WrNext::Fail(FsErr::Rpc),
    }
}

// —— fd 表（客户端游标模型，裁决 1）——

/// fd 表基址：0/1/2 = console/stdin（libc io.rs 现路径一字不动——R6），
/// fs-backed fd 自 3 起。
pub const FD_BASE: i32 = 3;
/// fd 表容量（8 槽 fd 3..=10：RAM 树用户可用文件帽 8 同量级
/// （FILE_COUNT_MAX=9 含 mtab 预建保留槽，C-2 刀 2 起）；满 = EMFILE
/// 面）。表项 ≈136B，libc 侧静态实例 ≈1.1KiB。
pub const FD_MAX: usize = 8;

/// fd≥3 表项：wire 路径快照 + 客户端游标 + 打开标志。open 时快照路径
/// （cwd 解析的产物——open 后 chdir 不影响已开 fd，POSIX 语义），read/
/// write 各自按游标发 GET/PUT。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct FdEntry {
    path: [u8; PATH_MAX],
    path_len: usize,
    /// 客户端游标：read = 顺序读位、write = 已写总量（close 时 TRUNC 的
    /// size 即它）。
    pub offset: u32,
    pub readable: bool,
    pub writable: bool,
}

impl FdEntry {
    /// 新表项（游标 0 起）：wire 超长（>PATH_MAX）= None（调用方在 resolve
    /// 阶段已拦，此处防御性兜底）。
    pub fn new(wire: &[u8], readable: bool, writable: bool) -> Option<Self> {
        if wire.len() > PATH_MAX {
            return None;
        }
        let mut path = [0u8; PATH_MAX];
        path[..wire.len()].copy_from_slice(wire);
        Some(Self {
            path,
            path_len: wire.len(),
            offset: 0,
            readable,
            writable,
        })
    }
    /// wire 路径（NUL 分段，fsproto v2 形）。
    pub fn wire(&self) -> &[u8] {
        &self.path[..self.path_len]
    }
    /// 游标步进（read 返回量 / write 写入量；饱和加防回卷）。
    pub fn advance(&mut self, n: usize) {
        self.offset = self.offset.saturating_add(n as u32);
    }
}

/// fd 3+ 表：`None` 槽 = 空。libc 侧静态实例（单线程根基——berry-libc
/// `static mut` 直写合法，pthread 面永不出线程）。
pub struct FdTable {
    slots: [Option<FdEntry>; FD_MAX],
}

impl FdTable {
    pub const fn new() -> Self {
        Self {
            slots: [None; FD_MAX],
        }
    }

    /// POSIX 最低空位安装 → fd（3..=10）；满表 = None（EMFILE 面）。
    pub fn alloc(&mut self, e: FdEntry) -> Option<i32> {
        for (i, s) in self.slots.iter_mut().enumerate() {
            if s.is_none() {
                *s = Some(e);
                return Some(FD_BASE + i as i32);
            }
        }
        None
    }

    /// [`FdTable::alloc`] 的避位版（C-2c 挂账刀）：跳过 `occupied(fd)` 为
    /// 真的编号（libc open 面传 console 别名在册位——别名与 FDT 共段的
    /// 反向碰撞防线，正方向 = `AliasTable::alloc` 跳 FDT）。避位后满表 =
    /// None（EMFILE——被别名占号的空槽不给 fd，双语义同号静默错优先防）。
    pub fn alloc_skipping(
        &mut self,
        e: FdEntry,
        occupied: impl Fn(i32) -> bool,
    ) -> Option<i32> {
        for (i, s) in self.slots.iter_mut().enumerate() {
            let fd = FD_BASE + i as i32;
            if s.is_none() && !occupied(fd) {
                *s = Some(e);
                return Some(fd);
            }
        }
        None
    }

    pub fn get(&self, fd: i32) -> Option<&FdEntry> {
        self.index(fd).and_then(|i| self.slots[i].as_ref())
    }

    pub fn get_mut(&mut self, fd: i32) -> Option<&mut FdEntry> {
        match self.index(fd) {
            Some(i) => self.slots[i].as_mut(),
            None => None,
        }
    }

    /// 摘除并归还表项（close 面）：调用方按 `writable` 决定是否以最终
    /// `offset` 发 TRUNC 提交（裁决 2：close 即 commit）。不在册（含
    /// fd<3 / 越界 / 空槽）= None（EBADF 面）。
    pub fn take(&mut self, fd: i32) -> Option<FdEntry> {
        match self.index(fd) {
            Some(i) => self.slots[i].take(),
            None => None,
        }
    }

    fn index(&self, fd: i32) -> Option<usize> {
        if fd < FD_BASE {
            return None;
        }
        let i = (fd - FD_BASE) as usize;
        (i < FD_MAX).then_some(i)
    }
}

// —— console 别名面（C-2c 挂账刀：fcntl F_DUPFD/F_DUPFD_CLOEXEC 的 fd
//    0/1/2 克隆——uu_head stdin 路径 try_clone_to_owned 的真身）——

/// 别名容量（4 槽）：单程序面 uu_head owned stdin 双克隆 ≤2，4 = 两倍
/// 余量；满表/越段帽 = None（EMFILE 面）。
pub const ALIAS_MAX: usize = 4;

/// console fd（0/1/2）别名表：槽 = `Some((alias_fd, base_fd))`。**别名与
/// FDT 共享同一段 fd 编号空间**（3 起）——alloc 跳过 FDT 在册位 + 已用
/// 别名位（双语义碰撞防线：同号既在 FDT 又是别名 = read/write 先撞别名
/// 翻译面，FDT 表项结构性不可达 = 静默错——两侧 alloc 互让，见
/// `FdTable::alloc_skipping` 反向防线）。FDT 满时别名越 10 上探至
/// `FD_BASE + FD_MAX + ALIAS_MAX`（排他）——克隆不被 FDT 挤死（POSIX
/// F_DUPFD 语义：新 fd ≥ start 的最低可用位，不限于某段）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AliasTable {
    slots: [Option<(i32, i32)>; ALIAS_MAX],
}

impl AliasTable {
    pub const fn new() -> Self {
        Self {
            slots: [None; ALIAS_MAX],
        }
    }

    /// console `base`（0/1/2）装一条 ≥`start` 的最低可用别名，返回新 fd。
    /// 占用判据 = FDT 在册 ∪ 已用别名位；None = 槽满或段帽尽（EMFILE）。
    /// 坏 base（非 0/1/2）= None（fcntl 分发层的 EINVAL/EBADF 前置已拦，
    /// 此处防御性兜底——纯函数不信任调用方）。
    pub fn alloc(&mut self, base: i32, start: i32, fdt: &FdTable) -> Option<i32> {
        if !(0..=2).contains(&base) {
            return None;
        }
        let lo = start.max(FD_BASE);
        let hi = FD_BASE + (FD_MAX + ALIAS_MAX) as i32;
        let mut fd = lo;
        while fd < hi {
            if fdt.get(fd).is_none() && self.base_of(fd).is_none() {
                let slot = self.slots.iter_mut().find(|s| s.is_none())?;
                *slot = Some((fd, base));
                return Some(fd);
            }
            fd += 1;
        }
        None
    }

    /// 别名 → 底 fd（0/1/2）；非别名 = None。
    pub fn base_of(&self, fd: i32) -> Option<i32> {
        self.slots.iter().find_map(|s| match *s {
            Some((a, b)) if a == fd => Some(b),
            _ => None,
        })
    }

    /// 摘除别名槽（close 面）：Some(base) / None（非别名 = EBADF 面）。
    pub fn take(&mut self, fd: i32) -> Option<i32> {
        for s in self.slots.iter_mut() {
            if matches!(*s, Some((a, _)) if a == fd) {
                let base = s.unwrap().1;
                *s = None;
                return Some(base);
            }
        }
        None
    }
}

// —— socket 表（A3-1：POSIX socket fd 面，docs/事件循环A3设计草案-v1.0.md
//    §3.1——fd↔netd 会话映射的宿主表）——

/// socket fd 段基址：15 起。别名/fs 段扫描上界 = `FD_BASE + (FD_MAX +
/// ALIAS_MAX)` = 15（排他——`AliasTable::alloc` 的 hi 与 fcntl F_DUPFD
/// 的 ceiling 同源），socket 段与之结构性无碰撞（下方 const 断言钉板：
/// 两表独立演化时编译期执法，草案 §5 号段膨胀防线）。
pub const SOCK_FD_BASE: i32 = 15;
/// socket 表容量（8 槽 fd 15..=22）：与 netdproto `TCP_SESSIONS_MAX=8`
/// 同源单一定值（A3-2 接 RPC 面时补 libc→netdproto 依赖 + const 断言钉
/// 同源关系——依赖随该刀加，本刀注释注记，FD_MAX↔FILE_COUNT_MAX 注释
/// 先例）；满表 = EMFILE 面。
pub const SOCK_FD_MAX: usize = 8;

/// 段免疫钉板：fs/别名段扫描上界 ≤ socket 段基址（草案 §5）。
const _: () = assert!(FD_BASE + (FD_MAX + ALIAS_MAX) as i32 <= SOCK_FD_BASE);

/// AF_INET（`sys/socket.h` 定值——socket() 域执法消费面）。
pub const AF_INET: i32 = 2;
/// SOCK_STREAM（同上）。
pub const SOCK_STREAM: i32 = 1;
/// IPPROTO_TCP（`netinet/in.h` 定值；协议 0 = 默认 = STREAM 上即 TCP）。
pub const IPPROTO_TCP: i32 = 6;

/// socket() 域执法错误面（errno 整型映射归 libc——协议面错误与 errno
/// 是两层，FsErr/st_to_err 同先例）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SockDomErr {
    /// af 非 AF_INET → EAFNOSUPPORT。
    Af,
    /// type 非 SOCK_STREAM → ESOCKTNOSUPPORT。
    Type,
    /// proto ∉ {0, IPPROTO_TCP} → EPROTONOSUPPORT。
    Proto,
}

/// socket(af, ty, proto) 域执法：v1 只收 AF_INET + SOCK_STREAM + proto
/// ∈ {0, IPPROTO_TCP}（AF_INET+DGRAM/UDP、raw、UNIX 面 v1 不做——草案
/// §5「不做什么」；POSIX 语义 proto=0 = 默认协议）。域外 → 对应错误档。
pub fn sock_domain_err(af: i32, ty: i32, proto: i32) -> Result<(), SockDomErr> {
    if af != AF_INET {
        return Err(SockDomErr::Af);
    }
    if ty != SOCK_STREAM {
        return Err(SockDomErr::Type);
    }
    if proto != 0 && proto != IPPROTO_TCP {
        return Err(SockDomErr::Proto);
    }
    Ok(())
}

/// socket 表项生命周期（草案 §3.1 四态）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SockKind {
    /// socket() 已建未连（connect 前，sid=0）。
    Unconnected,
    /// connect 完成（TCP 客户端会话）。
    Client,
    /// bind+listen 完成（sid = listen 会话）。
    Listen,
    /// accept 产出（服务端数据会话）。
    Server,
}

/// socket fd 表项（值语义 Copy）：fd↔sid 映射 + F_SETFL 非阻塞旗 +
/// 本地端口记账（bind/listen 面——netdproto LISTEN 自带 port，bind 与
/// listen 拆 POSIX 面、合 RPC 面，草案 §3.2）。sid = netd 会话 id
/// （槽号+1，0 = 「无会话」哨兵——netdproto 同源口径）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SockEntry {
    pub kind: SockKind,
    pub port: u16,
    pub sid: u32,
    /// O_NONBLOCK 旗（fcntl F_SETFL 面投影，libc net.rs 消费）。
    pub nonblock: bool,
}

/// socket fd 表（libc 侧静态实例，单线程根基同 FdTable）：`None` 槽 =
/// 空。fd = `SOCK_FD_BASE + 槽号`（15..=22）。
pub struct SocketTable {
    slots: [Option<SockEntry>; SOCK_FD_MAX],
}

impl SocketTable {
    pub const fn new() -> Self {
        Self {
            slots: [None; SOCK_FD_MAX],
        }
    }

    /// 最低空位安装 → fd（15..=22）；满表 = None（EMFILE 面）。表项由
    /// 调用方按生命周期阶段构造（get_mut 状态迁移面）。
    pub fn alloc(&mut self, e: SockEntry) -> Option<i32> {
        for (i, s) in self.slots.iter_mut().enumerate() {
            if s.is_none() {
                *s = Some(e);
                return Some(SOCK_FD_BASE + i as i32);
            }
        }
        None
    }

    pub fn get(&self, fd: i32) -> Option<&SockEntry> {
        self.index(fd).and_then(|i| self.slots[i].as_ref())
    }

    pub fn get_mut(&mut self, fd: i32) -> Option<&mut SockEntry> {
        match self.index(fd) {
            Some(i) => self.slots[i].as_mut(),
            None => None,
        }
    }

    /// 摘除并归还表项（close 面）：None = 不在册（fd 越段/空槽——EBADF
    /// 面）。
    pub fn take(&mut self, fd: i32) -> Option<SockEntry> {
        match self.index(fd) {
            Some(i) => self.slots[i].take(),
            None => None,
        }
    }

    fn index(&self, fd: i32) -> Option<usize> {
        if fd < SOCK_FD_BASE {
            return None;
        }
        let i = (fd - SOCK_FD_BASE) as usize;
        (i < SOCK_FD_MAX).then_some(i)
    }
}

// —— epoll 表（A4-1：POSIX epoll fd 面，docs/事件循环A4设计草案-v1.0.md
//    §3.1——interest 注册的宿主表；语义蓝本 = berry-poll LT/poll-first/
//    timeout 三档，对象面 = socket fd 快照）——

/// epoll fd 段基址：23 起（socket 段 15..=22 之上；段界 const 断言
/// 钉板——fd 四段（fs/console 别名/socket/epoll）独立演化结构性免疫）。
pub const EPOLL_FD_BASE: i32 = 23;
/// epoll 表容量（4 槽 fd 23..=26）：v1 消费面 = 单进程事件循环 1-2 实例
/// （容量自定值，非协议同源）；满表 = EMFILE 面。
pub const EPOLL_FD_MAX: usize = 4;
/// 单 epoll 实例 interest 容量：与 socket 段容量**同源**（下方 const
/// 断言——distinct-target ADD（Exists 守卫）最多注册 SOCK_FD_MAX 项，
/// 恰满帽：**ENOSPC 结构性不可达、Full 是独立演化守卫**（两常量解耦
/// 演化时先于越界炸响——A4-1 首查实录，见草案 §7 追记）。
pub const EPOLL_ITEMS_MAX: usize = 8;

/// 段免疫钉板：socket 段上界 ≤ epoll 段基址（SocketTable 同法）。
const _: () = assert!(SOCK_FD_BASE + SOCK_FD_MAX as i32 <= EPOLL_FD_BASE);

/// 容量同源钉板：interest 帽 == socket 段容量（SOCK_FD_MAX↔
/// TCP_SESSIONS_MAX 先例）——「distinct target 全注册」恰满帽，Exists
/// 恒先于 Full 到达；两常量独立演化时此断言先于静默越界炸响。
const _: () = assert!(EPOLL_ITEMS_MAX == SOCK_FD_MAX);

/// EPOLL 事件位（Linux UAPI 通用值——**与 poll 位数值同源**（Linux 把
/// poll 位直接复用为 epoll 位），下方 const 对拍钉板零换算执法；域差
/// u32 vs i16 由对拍吸收）。v1 白名单 = 这四位，其余位（EPOLLET/
/// EPOLLPRI/EPOLLRDHUP…）拒 EINVAL——收下不执法是谎报，诚实拒优先。
pub const EPOLLIN: u32 = 0x001;
pub const EPOLLOUT: u32 = 0x004;
pub const EPOLLERR: u32 = 0x008;
pub const EPOLLHUP: u32 = 0x010;
/// interest 掩码白名单（ctl ADD/MOD 执法面）。
pub const EPOLL_MASK_OK: u32 = EPOLLIN | EPOLLOUT | EPOLLERR | EPOLLHUP;

/// EPOLL↔POLL 数值同源钉板（Linux UAPI 事实——epoll 位复用 poll 位；
/// libc wait 快照把 `sock_poll_one` 的 i16 revents 直转 u32 events，
/// 漂移即编译期炸响）。
const _: () = assert!(EPOLLIN as i64 == POLLIN as i64);
const _: () = assert!(EPOLLOUT as i64 == POLLOUT as i64);
const _: () = assert!(EPOLLERR as i64 == POLLERR as i64);
const _: () = assert!(EPOLLHUP as i64 == POLLHUP as i64);

/// epoll_ctl op 域（Linux 定值）。
pub const EPOLL_CTL_ADD: i32 = 1;
pub const EPOLL_CTL_DEL: i32 = 2;
pub const EPOLL_CTL_MOD: i32 = 3;

/// epoll interest 注册项（值语义 Copy）：目标 socket fd + 订阅掩码
/// （白名单内）+ data 透传槽（epoll_event.data 的回拷源——wait 命中
/// 时原样归还，ptr/fd/u32 形态由消费方重释）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct EpollItem {
    pub fd: i32,
    pub events: u32,
    pub data: u64,
}

/// epoll ctl 错误面（errno 整型映射归 libc——SockDomErr 同先例：协议/
/// 表面错误与 errno 是两层）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EpollCtlErr {
    /// epfd 不在 epoll 段或空槽 → EBADF。
    BadFd,
    /// op 值非 ADD/DEL/MOD → EINVAL。
    OpBad,
    /// 目标 fd 非 socket 段（console/fs/epoll fd 不入 epoll——v1 白名
    /// 单 = socket 段；POSIX 近似：非法 fd 本应 EBADF/NFS 大同，统一
    /// EINVAL 诚实拒不静默收下）→ EINVAL。
    NotSock,
    /// ADD 撞已注册 fd → EEXIST。
    Exists,
    /// MOD/DEL 目标不在册 → ENOENT。
    Noent,
    /// interest 容量帽（EPOLL_ITEMS_MAX）→ ENOSPC。
    Full,
    /// 订阅掩码白名单外 → EINVAL。
    Mask,
}

/// epoll fd 表（libc 侧静态实例宿主）：`None` 槽 = 空；fd =
/// `EPOLL_FD_BASE + 槽号`；表项 = interest 数组（首空位安装、DEL 挖洞
/// 不压缩——快照方只做值拷贝，顺序稳定可测）。SocketTable 同形态。
pub struct EpollTable {
    slots: [Option<[Option<EpollItem>; EPOLL_ITEMS_MAX]>; EPOLL_FD_MAX],
}

impl EpollTable {
    pub const fn new() -> Self {
        EpollTable {
            slots: [None; EPOLL_FD_MAX],
        }
    }

    /// 最低空位安装 → fd；满表 None（EMFILE 面，libc 收口）。
    pub fn alloc(&mut self) -> Option<i32> {
        for i in 0..EPOLL_FD_MAX {
            if self.slots[i].is_none() {
                self.slots[i] = Some([None; EPOLL_ITEMS_MAX]);
                return Some(EPOLL_FD_BASE + i as i32);
            }
        }
        None
    }

    /// 释槽（close 面）：摘除整个实例。false = 不在册（EBADF 面）。
    pub fn free(&mut self, fd: i32) -> bool {
        match self.index(fd) {
            Some(i) => self.slots[i].take().is_some(),
            None => false,
        }
    }

    /// ctl 三 op（ADD/MOD/DEL）——epfd 域检 → op 域检 → 目标 fd 白名
    /// 单（socket 段 15..=22）→ 掩码白名单 → interest 面操作。检查序
    /// 即 POSIX errno 优先序（BadFd → OpBad → NotSock → Mask →
    /// Exists/Noent/Full）。
    pub fn ctl(
        &mut self,
        fd: i32,
        op: i32,
        target: i32,
        events: u32,
        data: u64,
    ) -> Result<(), EpollCtlErr> {
        let slot_idx = self.index(fd).ok_or(EpollCtlErr::BadFd)? as usize;
        let items = self
            .slots
            .get_mut(slot_idx)
            .ok_or(EpollCtlErr::BadFd)?
            .as_mut()
            .ok_or(EpollCtlErr::BadFd)?;
        if op != EPOLL_CTL_ADD && op != EPOLL_CTL_DEL && op != EPOLL_CTL_MOD {
            return Err(EpollCtlErr::OpBad);
        }
        // 目标 fd 白名单 = socket 段在册区间（表归属查 socket 表是 libc
        // 侧职责——本纯函数只执法号段；「段内但 socket 表空槽」由快照
        // 方的 sock_valid 前置收口，与此处不重叠）。
        if !(SOCK_FD_BASE..SOCK_FD_BASE + SOCK_FD_MAX as i32).contains(&target) {
            return Err(EpollCtlErr::NotSock);
        }
        match op {
            EPOLL_CTL_ADD => {
                if events & !EPOLL_MASK_OK != 0 {
                    return Err(EpollCtlErr::Mask);
                }
                // 撞槽判据 = 同一 target fd 已注册（两实例各注册同 fd 合
                // 法——epoll 语义 per-instance）。
                if items.iter().any(|s| s.is_some_and(|it| it.fd == target)) {
                    return Err(EpollCtlErr::Exists);
                }
                let slot = items
                    .iter_mut()
                    .find(|s| s.is_none())
                    .ok_or(EpollCtlErr::Full)?;
                *slot = Some(EpollItem { fd: target, events, data });
                Ok(())
            }
            EPOLL_CTL_MOD => {
                if events & !EPOLL_MASK_OK != 0 {
                    return Err(EpollCtlErr::Mask);
                }
                // 撞槽判据 = 同一 target fd 已注册（两实例各注册同 fd 合
                // 法——epoll 语义 per-instance）。
                let slot = items
                    .iter_mut()
                    .find(|s| s.is_some_and(|it| it.fd == target))
                    .ok_or(EpollCtlErr::Noent)?;
                let it = slot.as_mut().unwrap();
                it.events = events;
                it.data = data;
                Ok(())
            }
            _ => {
                // EPOLL_CTL_DEL：event 指针 POSIX 忽略（v1 同）。
                let slot = items
                    .iter_mut()
                    .find(|s| s.is_some_and(|it| it.fd == target))
                    .ok_or(EpollCtlErr::Noent)?;
                *slot = None;
                Ok(())
            }
        }
    }

    /// interest 值快照（wait 消费面）：拷贝整个数组——wait 循环持有
    /// 值副本，与表后续变更解耦（单线程下也无借冲突）。None = 不在册。
    pub fn snapshot(
        &self,
        fd: i32,
    ) -> Option<[Option<EpollItem>; EPOLL_ITEMS_MAX]> {
        self.index(fd)
            .and_then(|i| self.slots.get(i as usize))
            .and_then(|s| s.as_ref())
            .copied()
    }

    fn index(&self, fd: i32) -> Option<usize> {
        if fd < EPOLL_FD_BASE {
            return None;
        }
        let i = (fd - EPOLL_FD_BASE) as usize;
        (i < EPOLL_FD_MAX).then_some(i)
    }
}

/// 点分四段 IPv4 字面量解析（getaddrinfo IP 字面量档的地基，草案 §3.3
/// ——musl 语义：字面量自消化不走 DNS）。严格面 = inet_pton 口径：恰四
/// 段、每段 1-3 位 ASCII 十进制、值 0-255；前导零按十进制（"01"=1）。
/// 返回**主机序** u32（a.b.c.d → a<<24|b<<16|c<<8|d；网络序转换 =
/// htonl/htons 族，libc net.rs 消费面）。None = 非字面量（调用方
/// EAI_NONAME 面）。
pub fn parse_ipv4(s: &[u8]) -> Option<u32> {
    let mut octets = [0u8; 4];
    let mut seg = 0usize;
    let mut cur: u16 = 0;
    let mut cur_len = 0usize;
    for &c in s {
        if c == b'.' {
            if seg == 3 || cur_len == 0 || cur > 255 {
                return None;
            }
            octets[seg] = cur as u8;
            seg += 1;
            cur = 0;
            cur_len = 0;
        } else if c.is_ascii_digit() {
            cur_len += 1;
            if cur_len > 3 {
                return None;
            }
            cur = cur * 10 + u16::from(c - b'0');
        } else {
            return None;
        }
    }
    if seg != 3 || cur_len == 0 || cur > 255 {
        return None;
    }
    octets[3] = cur as u8;
    Some(
        (u32::from(octets[0]) << 24)
            | (u32::from(octets[1]) << 16)
            | (u32::from(octets[2]) << 8)
            | u32::from(octets[3]),
    )
}

// —— 游标数学（lseek 面）——

pub const SEEK_SET: i32 = 0;
pub const SEEK_CUR: i32 = 1;
pub const SEEK_END: i32 = 2;

/// 纯游标数学：whence+pos → 新 offset（0..=FILE_SIZE_MAX）。SEEK_END 需
/// 调用方先 STAT 取 size（`end=None` = 未取 → None/EINVAL 面）。越
/// FILE_SIZE_MAX 拒（协议 off 域帽，v1 文档化缺口）；未知 whence → None。
pub fn seek_offset(cur: u32, whence: i32, pos: i64, end: Option<u32>) -> Option<u32> {
    let base = match whence {
        SEEK_SET => 0i64,
        SEEK_CUR => cur as i64,
        SEEK_END => end? as i64,
        _ => return None,
    };
    let target = base.checked_add(pos)?;
    (0..=FILE_SIZE_MAX as i64)
        .contains(&target)
        .then_some(target as u32)
}

// —— cwd 拼接（chdir/getcwd 面，libc 侧字符串状态）——

/// 用户空间路径（`/` 分段 C 字符串，调用方先按 NUL 截长）+ 当前 wire cwd
/// → 输出 wire 路径（NUL 分段，写入 `out`、返回长度）。绝对路径（首字节
/// `/`）替换 cwd；相对路径接在 cwd 后。点段就地词法归一：`.` 跳过、`..`
/// 弹一段、空堆即根（到根即止——`/..` 与根下 `..` 均为根）；仅整段恰为
/// `.`/`..` 才是点段（`...`、`.hid`、`a..b` 是普通名）。原始段先校验后归一
/// ——被点段消掉的坏段照拒（逐段走查语义）。段规则：字符集
/// `[A-Za-z0-9._-]` 与 ≤NAME_MAX 逐原始段校验、堆深 ≤PATH_DEPTH_MAX（cwd
/// 段计入——中段目录须可寻址）、总长 ≤PATH_MAX（按归一后的 wire 长计＝
/// 保留段字节＋段间 NUL 分隔符——被跳过的 `.` 与被弹出的段不占长度）；
/// 空段（`a//b`、尾随 `/`）拒——根目录 = 空 wire（`/` 合法、len 0）。None =
/// 坏段/超帽（EINVAL/ENAMETOOLONG 面由调用方映射）。不核中段存在性
/// （`nope/../x` 词法上等于 `x`——词法归一的固有边界，记面）。
pub fn resolve_path(cwd: &[u8], user: &[u8], out: &mut [u8; PATH_MAX]) -> Option<usize> {
    if user.is_empty() {
        return None;
    }
    let (absolute, rest) = if user[0] == b'/' {
        (true, &user[1..])
    } else {
        (false, &user[..])
    };
    // 段堆：n = 堆深，seg_len[i] = 第 i 段字节数（弹段回退 len 用）。
    let mut len = 0usize;
    let mut n = 0usize;
    let mut seg_len = [0usize; PATH_DEPTH_MAX];
    if !absolute {
        if cwd.len() > PATH_MAX {
            return None;
        }
        out[..cwd.len()].copy_from_slice(cwd);
        len = cwd.len();
        if !cwd.is_empty() {
            for seg in cwd.split(|&c| c == 0) {
                if n >= PATH_DEPTH_MAX {
                    return None;
                }
                seg_len[n] = seg.len();
                n += 1;
            }
        }
    }
    if rest.is_empty() {
        return Some(len); // 绝对 `/` → 根（空 wire）；相对空串已在入口拒
    }
    for seg in rest.split(|&c| c == b'/') {
        if seg.is_empty()
            || seg.len() > NAME_MAX
            || !seg
                .iter()
                .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
        {
            return None;
        }
        if seg == b"." {
            continue;
        }
        if seg == b".." {
            if n > 0 {
                n -= 1;
                len -= seg_len[n] + usize::from(n > 0);
            }
            continue;
        }
        if n >= PATH_DEPTH_MAX {
            return None;
        }
        // 分隔符显式写零：out 是调用方复用缓冲（libc 侧静态），残留字节
        // 不是分隔符——新鲜零缓冲掩盖过这个坑（脏缓冲回归测试钉死）。
        let need = seg.len() + usize::from(len > 0);
        if len + need > PATH_MAX {
            return None;
        }
        if len > 0 {
            out[len] = 0;
            len += 1;
        }
        out[len..len + seg.len()].copy_from_slice(seg);
        len += seg.len();
        seg_len[n] = seg.len();
        n += 1;
    }
    Some(len)
}

/// wire cwd → 用户空间渲染（getcwd 面）：根（空 wire）→ `"/"`；否则
/// `"/seg/seg"`（NUL 换 `/` + 前导 `/`，恰 wire.len()+1 字节——out 不足
/// = None/ERANGE 面）。
pub fn render_cwd(wire: &[u8], out: &mut [u8]) -> Option<usize> {
    if wire.is_empty() {
        if out.is_empty() {
            return None;
        }
        out[0] = b'/';
        return Some(1);
    }
    if out.len() < wire.len() + 1 {
        return None;
    }
    out[0] = b'/';
    for (i, &c) in wire.iter().enumerate() {
        out[i + 1] = if c == 0 { b'/' } else { c };
    }
    Some(wire.len() + 1)
}

// —— stat 整形 ——

pub const S_IFREG: u32 = 0o100000;
pub const S_IFDIR: u32 = 0o040000;

/// STAT 应答 ty → `st_mode`（v1 定死：文件 0644 / 目录 0755——fsmgr 无
/// 权限位，投影面）。未知 ty = None（协议破缺，EIO 面）。
pub fn st_mode_of(ty: u8) -> Option<u32> {
    match ty {
        TYPE_FILE => Some(S_IFREG | 0o644),
        TYPE_DIR => Some(S_IFDIR | 0o755),
        _ => None,
    }
}

// —— dirent 解码（readdir 面）——

/// READDIR 子名 blob（NUL 连接）→ 逐名迭代：`pos` 为游标（调用方 DIR 句柄
/// 持有），返回名切片或 None（尾）。容忍首/尾/连续 NUL（bsh split 同面）；
/// 名内容不校验（服务端已按 NAME_MAX 产名——解码是数据面不是协议面）。
pub fn dirent_next<'a>(blob: &'a [u8], pos: &mut usize) -> Option<&'a [u8]> {
    loop {
        if *pos >= blob.len() {
            return None;
        }
        let end = match blob[*pos..].iter().position(|&c| c == 0) {
            Some(i) => *pos + i,
            None => blob.len(),
        };
        let name = &blob[*pos..end];
        *pos = if end < blob.len() { end + 1 } else { end };
        if name.is_empty() {
            continue;
        }
        return Some(name);
    }
}

// —— READDIR 分页循环（纯核，host 可测）——

/// READDIR 整目录的循环驱动：自 start=0 起逐页取（`fetch(start, buf)` 把
/// 一页写进 buf——子名 blob 在前、类型数组紧随，即 berry-fsclient
/// `readdir_page` 的落位；返回 (子名 blob 长, 项数, more)），每一项按
/// 目录内项序交给
/// `sink(name, ty)`；sink 返回 false = 够了，不再取后续页，返回 Ok。坏
/// 应答（空页却报 more、类型字节缺席、start 溢出、名 blob 里的名与项数
/// 不齐）→ Err(Rpc)——不在空页上空转。`fetch` 的 Err 原样上交。
pub fn dir_each<F, S, const N: usize>(
    buf: &mut [u8; N],
    mut sink: S,
    mut fetch: F,
) -> Result<(), FsErr>
where
    F: FnMut(u32, &mut [u8; N]) -> Result<(usize, usize, bool), FsErr>,
    S: FnMut(&[u8], u8) -> bool,
{
    let mut start: u32 = 0;
    loop {
        let (nl, k, more) = fetch(start, buf)?;
        if more && k == 0 {
            return Err(FsErr::Rpc);
        }
        let mut pos = 0usize;
        for i in 0..k {
            if pos >= nl {
                return Err(FsErr::Rpc); // 项数多于名 blob 里的名
            }
            let end = buf[..nl][pos..].iter().position(|&b| b == 0).map_or(nl, |o| pos + o);
            let ty = *buf.get(nl + i).ok_or(FsErr::Rpc)?;
            if !sink(&buf[pos..end], ty) {
                return Ok(());
            }
            pos = (end + 1).min(nl);
        }
        if pos != nl {
            return Err(FsErr::Rpc); // 名 blob 里的名多于项数（有名字没交到）
        }
        if !more {
            return Ok(());
        }
        start = start.checked_add(k as u32).ok_or(FsErr::Rpc)?;
    }
}

// —— PUT 帧分片驱动（纯核，host 可测）——

/// 按通道消息帽把一次 PUT 的 `data` 拆成 1 或多帧交由 `send(off, slice)` 发送：
/// 每帧载荷不超过 [`put_data_cap`]`(buf_len, path_len)`，从而保证任意合法多段路径
/// （最长 [`PATH_MAX`] = 128 字节，每帧仍容 113 字节）都落得进 256 字节通道消息。
///
/// - 短路径（`path_len ≤ 49`）且 `data.len() ≤ CHUNK` 时严格只调用 `send` 一次，零额外开销；
/// - 空片（`data.is_empty()`）调用 `send(off, b"")` 一次（保留建空文件 / off 前伸语义）；
/// - 缓冲连 1 字节数据都装不下（路径越界或缓冲过短）或偏移溢出 → `Err(FsErr::Rpc)`；
/// - 任一帧 `send` 报错即止，原样上交错误。
pub fn put_frames<F>(
    buf_len: usize,
    path_len: usize,
    off: u32,
    data: &[u8],
    mut send: F,
) -> Result<(), FsErr>
where
    F: FnMut(u32, &[u8]) -> Result<(), FsErr>,
{
    let cap = put_data_cap(buf_len, path_len);
    if cap == 0 {
        return Err(FsErr::Rpc);
    }
    if data.is_empty() {
        return send(off, b"");
    }
    let mut done = 0usize;
    while done < data.len() {
        let step = u32::try_from(done).ok().and_then(|d| off.checked_add(d)).ok_or(FsErr::Rpc)?;
        let take = (data.len() - done).min(cap);
        send(step, &data[done..done + take])?;
        done += take;
    }
    Ok(())
}

/// —— A3-2：netd RPC 语义纯函数面（草案 §3.2 协议映射的 host 钉板件）——
// ST 码/会话容量/POLL 旗自 berry-netdproto 单源引（「不长第二套」）；
// POSIX 侧常量（errno/poll 位）在本 crate 立值、libc net.rs const assert
// 对拍（O_NONBLOCK 单源纪律的镜像面——两侧任一漂移编译期炸响）。

/// 容量同源钉板（草案 §3.1「socket 表容量与 TCP_SESSIONS_MAX 同源单一
/// 定值」的编译期执法）：socket 表槽数 ≠ netd 会话表容量 = fd 段与 sid
/// 段错位（alloc 满表先于 netd FULL 到达 = 结构性 EMFILE 谎报）。
const _: () = assert!(SOCK_FD_MAX == berry_netdproto::TCP_SESSIONS_MAX as usize);

/// POSIX poll 位（Linux 通用值；events/revents 都是 i16 位域）。
pub const POLLIN: i16 = 0x001;
pub const POLLPRI: i16 = 0x002;
pub const POLLOUT: i16 = 0x004;
pub const POLLERR: i16 = 0x008;
pub const POLLHUP: i16 = 0x010;
pub const POLLNVAL: i16 = 0x020;

/// netd POLL 快照（flags + rbytes）→ POSIX revents。掩码执法 POSIX 口径
/// 「revents ⊆ events ∪ {POLLERR, POLLHUP, POLLNVAL}」（恒报告位不受
/// 订阅约束）；CLOSED（对端收口）= POLLIN|POLLHUP——可读（余量收割/EOF）
/// 与挂断同报（Linux 对端关闭套接字的 poll 真值形态）。
pub fn poll_revents(netd_flags: u8, rbytes: u16, events: i16) -> i16 {
    let mut r: i16 = 0;
    if rbytes > 0 {
        r |= POLLIN;
    }
    if netd_flags & berry_netdproto::POLL_FLAG_WRITABLE != 0 {
        r |= POLLOUT;
    }
    if netd_flags & berry_netdproto::POLL_FLAG_CLOSED != 0 {
        r |= POLLIN | POLLHUP;
    }
    r & (events | POLLERR | POLLHUP | POLLNVAL)
}

/// netd ST 码 → errno 的 op 参数化域：ST_BAD/ST_NOSESSION 的 POSIX 语义
/// 随 op 分岔（listen 的 BAD = 端口已被 LISTEN → EADDRINUSE；send 的
/// BAD = 死会话/握手中 → EPIPE）——单一平表不成立（草案 §3.2 错码映射
/// 表逐行）。ST_OK → 0；ST_BUSY → EBUSY（全 op 一致的资源占用档）；
/// 未知码诚实 EIO（协议演化防御——新 ST 码不该被静默当成功）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SockOp {
    Connect,
    Listen,
    Accept,
    Send,
    Recv,
    Close,
}

// errno 数值面（Linux/musl 同值、ABI 冻结；libc lib.rs 同名常量的
// 对拍锚点——见 libc net.rs const assert）。
// EADDRINUSE：2026-11-08 仓主裁 98 → 112（对齐 Linux 通用值域
// asm-generic/musl aarch64——调研 25 号坑二回归锚），与 berry-libc 单源同步。
pub const EIO: i32 = 5;
pub const EAGAIN: i32 = 11;
pub const EINVAL: i32 = 22;
pub const EPIPE: i32 = 32;
pub const ENODEV: i32 = 19;
pub const EADDRINUSE: i32 = 98;
pub const ETIMEDOUT: i32 = 110;
/// 资源占用档（Linux/musl 同值，libc lib.rs `EBUSY` 对拍锚点）：netd
/// session-0 独占冲突（ST_BUSY）——会话位被他人占着，不是链断。
pub const EBUSY: i32 = 16;

pub fn sock_rpc_errno(op: SockOp, st: u8) -> i32 {
    use berry_netdproto as ndp;
    match st {
        ndp::ST_OK => 0,
        // accept 空队原生档（非阻塞快返语义）；他 op 不产此码
        ndp::ST_EAGAIN => EAGAIN,
        // 无 NIC 拓扑（vnet deviceless serve 的确定性信号）
        ndp::ST_NODEV => ENODEV,
        ndp::ST_TIMEOUT => ETIMEDOUT,
        // netd 会话表满：端口占用近似档（草案 §3.2）
        ndp::ST_FULL => EADDRINUSE,
        ndp::ST_NOSESSION => match op {
            // listen 会话已死 = 「非监听套接字」POSIX 档
            SockOp::Accept => EINVAL,
            _ => EPIPE,
        },
        ndp::ST_BAD => match op {
            // vnet ListenErr::Dup（端口已被 LISTEN）映射面
            SockOp::Listen => EADDRINUSE,
            // 死 sid / 握手中 / 已关（table.send_data None 三态）
            SockOp::Send => EPIPE,
            _ => EIO,
        },
        // session-0 独占冲突（connect 二连——他进程已持 legacy 客户端且
        // 会话仍活）：资源占用档，不再与链断同码 EIO
        ndp::ST_BUSY => EBUSY,
        _ => EIO,
    }
}

// —— DNS 名字预检 + 应答错码映射（A4-2；libc getaddrinfo DNS 档地基）——

/// EAI_* 数值面（getaddrinfo 直接返回码，非 errno；Linux/musl 同值——
/// libc lib.rs 同名常量的对拍锚点，errno 区同口径）。
pub const EAI_NONAME: i32 = -2;
/// DNS 查询超时档（ST_TIMEOUT 映射；musl 同值）。
pub const EAI_AGAIN: i32 = -3;

/// DNS 查询名合法性预检（libc 快路 miss 后、**发包前**的纯本地执法）：
/// 非空、len ≤ netdproto [`NAME_MAX`](berry_netdproto::NAME_MAX)（单源
/// 引用——协议帽即预检帽）、字符集 [A-Za-z0-9.-]（LDH 域减岗 + 点分
/// 分隔；v1 无下划线/IDN/尾部点特赦——诚实拒优于收名不执法）。非法/
/// 超长 → false（调用方 EAI_NONAME 本地拒，零 RPC）。
pub fn dns_name_ok(name: &[u8]) -> bool {
    use berry_netdproto as ndp;
    !name.is_empty()
        && name.len() <= ndp::NAME_MAX
        && name.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'.' || c == b'-')
}

/// netdproto DNS 应答 st → EAI 码（sock_rpc_errno 全表先例——「映射臂
/// 先宣后现」执法：netdproto 应答域 {ST_OK, ST_BAD, ST_TIMEOUT} 三值
/// 全接线，不按「预期跑不到」裁剪）。域外值经 parse_reply 烘焙线
/// （未知 st → None）结构性不可达——防御面同 EAI_NONAME。
pub fn dns_rpc_eai(st: u8) -> i32 {
    use berry_netdproto as ndp;
    match st {
        ndp::ST_OK => 0,
        // DNS 往返帽到（服务端 DnsRes::Timeout 真实在册可达——域内码，
        // 非结构性缺席）；「稍后重试可解」语义
        ndp::ST_TIMEOUT => EAI_AGAIN,
        // 名字不存在/坏请求（服务端 DnsRes::Bad / parse 拒）
        ndp::ST_BAD => EAI_NONAME,
        _ => EAI_NONAME,
    }
}

/// DNS 查询服务侧往返帽镜像（vnet `DNS_CAP_NS` 同值 20s——A-8c 纪律
/// 「服务帽 < client 帽」的服务端半边）：服务端在此帽内必给终局
/// （ST_OK/ST_BAD/ST_TIMEOUT 应答）。镜像面只做 const assert 执法与
/// 纯判入参，不参与服务侧行为。
pub const DNS_SVC_CAP_NS: u64 = 20_000_000_000;
/// DNS 查询 client 侧收侧帽（libc `dns_query`——[`dns_rpc_eai`] 的
/// ST_TIMEOUT → EAI_AGAIN 映射要能抵达，client 帽必须**严格大于**服务帽
/// + 应答入通道余量：服务端 10-20s 间完成的查询此前被 client 10s 帽先
/// 判死，走链断 EAI_NONAME（「此名不可解」误导面，而非「稍后重试」）。
/// 25s = 服务帽 20s + 5s 余量（CAP_SLOW 「服务帽 + 余量」同款纪律）。
pub const DNS_CLIENT_CAP_NS: u64 = 25_000_000_000;
const _: () = assert!(DNS_CLIENT_CAP_NS > DNS_SVC_CAP_NS);

/// DNS client 收侧帽合法性纯判：严格大于服务帽 [`DNS_SVC_CAP_NS`] 才算
/// 「服务帽 < client 帽」成立（恰等 = 服务端 ST_TIMEOUT 应答与 client 帽
/// 同刻赛跑，不可接受——ST_TIMEOUT 必先于 client 超时抵达）。
pub const fn dns_cap_covers_svc(client_cap_ns: u64) -> bool {
    client_cap_ns > DNS_SVC_CAP_NS
}

// —— netd 端点登记状态机（私有应答通道 1b）——
//
// netd 的共享端是全系统同一条请求队列、同一条应答队列：应答无关联号，
// 唤醒广播，多个读者时谁先 recv 谁拿走（netd 共享通道应答被劫定谳，
// 2026-11-24）。私有应答通道把每个进程的应答引到它自己登记的端点上：
// 客户端在首个 netd RPC 入口向共享端发 ATTACH（随行一条新通道的服务端
// 端与自身 Process 句柄），此后请求自私有端发、应答回它。本节是「本进程
// 该用哪个端点」的状态机纯逻辑——libc 结构性不可 host 测试（见其
// Cargo.toml），状态机落本 crate 由 host 测试钉全转移；句柄、建制、收发
// 与诊断归 libc net.rs。
//
// 四态：Unregistered（未登记，首个 RPC 入口触发建制）→ Pending（ATTACH
// 已发出、等应答）→ Private（登记成功，RPC 走私有端）或 Shared（回退，
// RPC 走共享端——即私有应答通道之前的行为）。Shared 是终态：不设「回退
// 后再晋升 Private」的路——回退期经共享端建出的会话属主是匿名端点，晋升
// 后登记端点访问它们会被属主执法拒收，fd 明明在而恒错。两条上限：
// - 建制失败（建对、dup、ATTACH 发送失败——这些失败下请求确未发出）
//   **累计** [`ATTACH_SETUP_FAIL_MAX`] 次入 Shared：此前每次留在
//   Unregistered，下个 RPC 入口重试；
// - Private 下 RPC **连续**放弃（收割相帽到、链断、弃置越界、入口闸拦下
//   ——没有收到状态应答）达 [`ATTACH_RPC_TIMEOUT_MAX`] 次入 Shared：端点
//   被服务端误回收后的恢复路；收到一次状态应答（RpcOk）即清零。
//
// 栅栏欠账（同机第四个字段，只在 Private 态有意义）：Private 下一次 RPC 放弃即
// 欠下一道 SYNC 栅栏——放弃的那条 RPC 的应答可能还在途，而应答无关联号，晚到
// 会被同端点的下一条 RPC 当成自己的。同端点 FIFO 保证陈应答都排在 SYNC 之前，
// 所以欠账清掉之前不得在私有端发新请求：libc 在放弃处先试着排干到栅栏应答
// （帽 [`ATTACH_SYNC_CAP_NS`]），排不到欠账留着，下一次 RPC 入口在该 RPC 自己
// 的帽内接着等，仍等不到这一次就不发（按放弃记账）。没有这道入口闸时，vnet
// 一次长停摆（legacy CLOSE 等对端 FIN 可到 60 秒）里的放弃之后，陈应答会被下
// 一条 RPC 捡到。见到栅栏应答（SyncSeen）或离开 Private 态即清欠。
//
// 状态机对每次入 Shared 恰返回一条诊断档（[`AttachDiag`]）：回退后本进程
// 重新与旧客户端共读共享应答队列，必须可见。诊断行由 libc 调用方打，例
// 外两处（都在 libc 侧，状态机的返回不变）：ATTACH 得 NODEV 入 Shared 不
// 打——设备缺席相是设计内的跳过信号；`self_proc_h` 为 0 的进程在 libc 侧
// 早退直接用共享端，不经状态机、无诊断（见 [`AttachFsm`] 注）。

/// 建制失败累计上限（裁决单 1b-2）：达此值入 Shared。
pub const ATTACH_SETUP_FAIL_MAX: u8 = 3;
/// Private 态 RPC 连续放弃上限（裁决单 1b-2）：达此值入 Shared。
pub const ATTACH_RPC_TIMEOUT_MAX: u8 = 3;
/// 登记帽：ATTACH 发出后在私有端等应答的上限（裁决单 1b-2 取 libc
/// `CAP_SLOW_NS` 同值 90s）。ATTACH 在服务端是即答 op，帽到不是「慢」而是
/// 「没有新服务端」——混版本镜像里旧 vnet 不识 ATTACH，应答落在共享队列
/// 上，私有端永远等不到。镜像关系由 libc 侧 const assert 执法。
pub const ATTACH_REG_CAP_NS: u64 = 90_000_000_000;
/// SYNC 栅栏帽（裁决单 2a-1 取 libc `CAP_FAST_NS` 同值 10s）：放弃处那一次
/// 「发 SYNC 并排干到栅栏应答」的上限——服务端 SYNC 臂受理即答；帽到要么是
/// vnet 还在处理排在前面的长 op，要么是端点已不可用。两种都把欠账留着，由
/// 下一次 RPC 入口在它自己的帽内接着等（见本节头注「栅栏欠账」）；端点真
/// 不可用时靠连续放弃的上限降回共享端。镜像关系由 libc 侧 const assert 执法。
pub const ATTACH_SYNC_CAP_NS: u64 = 10_000_000_000;

/// 登记态（四态；数值即 u32 压形的态字段——add-only，不改既有值）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AttachState {
    /// 未登记：下个 RPC 入口发起建制（无自身 Process 句柄的进程例外，见
    /// [`AttachFsm`] 注）。
    Unregistered,
    /// 登记在途（ATTACH 已发出、等应答）。登记在 RPC 入口同步完成，别的
    /// RPC 入口见到此态即上次登记没有收尾。
    Pending,
    /// 登记成功：RPC 走私有端点。
    Private,
    /// 回退（终态）：RPC 走共享端。
    Shared,
}

/// 登记事件。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AttachEvent {
    /// 首个 RPC 入口发起建制：Unregistered → Pending。
    Start,
    /// ATTACH 应答 OK：Pending → Private。
    ReplyOk,
    /// ATTACH 应答 BAD/FULL/NODEV：Pending → Shared。
    ReplyBad,
    /// 登记帽到（ATTACH 已发出而无应答）：Pending → Shared。
    RegTimeout,
    /// 建制失败（请求确未发出）：Pending → Unregistered 重试，累计达
    /// [`ATTACH_SETUP_FAIL_MAX`] → Shared。
    SetupFail,
    /// Private 下一个 RPC 放弃：连续计数加一，达
    /// [`ATTACH_RPC_TIMEOUT_MAX`] → Shared；仍留 Private 即欠下一道栅栏。
    RpcTimeout,
    /// Private 下一个 RPC 收到状态应答：连续放弃计数清零。
    RpcOk,
    /// Private 下见到栅栏应答：欠账清（没欠时无动作）。
    SyncSeen,
}

/// 入 Shared 的诊断档（状态机对每次入 Shared 恰返回一条，此外恒 None）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AttachDiag {
    /// ATTACH 被拒（BAD/FULL/NODEV——应答码由调用方随行打印；NODEV 一档
    /// libc 侧不打，见本节头注）。
    ReplyBad,
    /// 登记帽到：混版本镜像的信号。
    RegTimeout,
    /// 建制失败累计达上限。
    SetupGiveUp,
    /// Private 下 RPC 连续放弃达上限：端点被误回收的恢复路。
    RpcTimeoutGiveUp,
}

/// 登记状态机（Copy 值类型）：态 + 两条计数 + 栅栏欠账一位。整个状态压成一个
/// u32（[`AttachFsm::to_u32`]）——libc 把它放在进程级 AtomicU32 里，读出即
/// 触页、推进后写回（单线程 ABI，无并发写者）。字节分道：低字节态、次
/// 字节建制失败计数、第三字节 RPC 连续放弃计数、第四字节最低位栅栏欠账
/// ——各留 8 位给上限留余量。欠账只在 Private 态为真：入 Shared 即清，压形
/// 还原时非 Private 态的欠账位不认。
///
/// 例外：`self_proc_h` 为 0 的进程在 libc 侧早退直接用共享端，不经状态
/// 机、无诊断（libc `netd_attach`）——ATTACH 要随行送自身 Process 句柄，
/// 为 0 即无法登记；结构上「有 netd gift 必有自身 Process 句柄」，这是
/// 防御面。对这类进程 Unregistered 的「下个 RPC 入口发起建制」不成立。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct AttachFsm {
    state: AttachState,
    setup_fails: u8,
    rpc_timeouts: u8,
    sync_owed: bool,
}

impl AttachFsm {
    /// 初值：Unregistered、两计数为零、无欠账（压形 0——零初始化的静态量即此态）。
    pub const fn new() -> Self {
        Self {
            state: AttachState::Unregistered,
            setup_fails: 0,
            rpc_timeouts: 0,
            sync_owed: false,
        }
    }

    /// u32 压形还原。态字节越域（不可能出现的字）按 Unregistered 处理——
    /// 重走一遍建制是唯一安全的恢复；计数截低字节；欠账位只在 Private 态认。
    pub const fn from_u32(raw: u32) -> Self {
        let state = match raw & 0xFF {
            1 => AttachState::Pending,
            2 => AttachState::Private,
            3 => AttachState::Shared,
            _ => AttachState::Unregistered,
        };
        // 欠账位只在 Private 态（态字节 2）认：派生的 PartialEq 不是 const，
        // 这里按态字节原值判。
        let sync_owed = matches!(raw & 0xFF, 2) && (raw >> 24) & 1 == 1;
        Self {
            state,
            setup_fails: (raw >> 8) as u8,
            rpc_timeouts: (raw >> 16) as u8,
            sync_owed,
        }
    }

    pub const fn to_u32(self) -> u32 {
        (self.state as u32)
            | ((self.setup_fails as u32) << 8)
            | ((self.rpc_timeouts as u32) << 16)
            | ((self.sync_owed as u32) << 24)
    }

    pub const fn state(self) -> AttachState {
        self.state
    }

    /// 栅栏欠账：Private 态下为真即「私有端队列里可能还有陈应答」，RPC 入口
    /// 先在自身帽内等到栅栏应答才发请求。
    pub const fn sync_owed(self) -> bool {
        self.sync_owed
    }

    /// 推进一个事件，返回（新状态，入 Shared 的诊断）。总函数：当前态下无
    /// 意义的事件（如 Shared 态的一切——终态；Unregistered 态除 Start 外的
    /// 一切；Pending 态的 RPC 两事件——登记期间没有 RPC）原样返回自身、无
    /// 诊断。返回值等于入参即「字未变」——调用方据此免写回。
    pub fn step(self, ev: AttachEvent) -> (Self, Option<AttachDiag>) {
        let mut next = self;
        let diag = match (self.state, ev) {
            (AttachState::Unregistered, AttachEvent::Start) => {
                next.state = AttachState::Pending;
                None
            }
            (AttachState::Pending, AttachEvent::ReplyOk) => {
                next.state = AttachState::Private;
                // 建制失败计数是「登记成功前」的累计：成了即清。
                next.setup_fails = 0;
                None
            }
            (AttachState::Pending, AttachEvent::ReplyBad) => {
                next.state = AttachState::Shared;
                Some(AttachDiag::ReplyBad)
            }
            (AttachState::Pending, AttachEvent::RegTimeout) => {
                next.state = AttachState::Shared;
                Some(AttachDiag::RegTimeout)
            }
            (AttachState::Pending, AttachEvent::SetupFail) => {
                next.setup_fails = next.setup_fails.saturating_add(1);
                if next.setup_fails >= ATTACH_SETUP_FAIL_MAX {
                    next.state = AttachState::Shared;
                    Some(AttachDiag::SetupGiveUp)
                } else {
                    next.state = AttachState::Unregistered;
                    None
                }
            }
            (AttachState::Private, AttachEvent::RpcTimeout) => {
                next.rpc_timeouts = next.rpc_timeouts.saturating_add(1);
                // 留在 Private 即欠下一道栅栏；已经欠着时这一位不变（要不要再
                // 发一道 SYNC 由 libc 按推进前的欠账判）。
                next.sync_owed = true;
                if next.rpc_timeouts >= ATTACH_RPC_TIMEOUT_MAX {
                    next.state = AttachState::Shared;
                    next.sync_owed = false; // 离开 Private：欠账随之作废
                    Some(AttachDiag::RpcTimeoutGiveUp)
                } else {
                    None
                }
            }
            (AttachState::Private, AttachEvent::RpcOk) => {
                next.rpc_timeouts = 0;
                None
            }
            (AttachState::Private, AttachEvent::SyncSeen) => {
                next.sync_owed = false;
                None
            }
            _ => None,
        };
        (next, diag)
    }
}

// 两上限至少 2：「×1 即回退」会让计数失去「重试」语义（状态机不崩，但
// 与 1b-2 的重试契约不符——意外改值在此炸响）。
const _: () = assert!(ATTACH_SETUP_FAIL_MAX >= 2 && ATTACH_RPC_TIMEOUT_MAX >= 2);

#[cfg(test)]
mod tests {
    use super::*;

    // —— FdTable 状态机 ——
    fn entry(wire: &[u8], readable: bool, writable: bool) -> FdEntry {
        FdEntry::new(wire, readable, writable).unwrap()
    }

    #[test]
    fn fd_alloc_lowest_first() {
        let mut t = FdTable::new();
        assert_eq!(t.alloc(entry(b"A.TXT", true, false)), Some(3));
        assert_eq!(t.alloc(entry(b"B.TXT", true, false)), Some(4));
        assert_eq!(t.alloc(entry(b"C.TXT", false, true)), Some(5));
    }

    #[test]
    fn fd_close_reuses_lowest_free() {
        let mut t = FdTable::new();
        assert_eq!(t.alloc(entry(b"A", true, false)), Some(3));
        assert_eq!(t.alloc(entry(b"B", true, false)), Some(4));
        assert_eq!(t.alloc(entry(b"C", true, false)), Some(5));
        assert!(t.take(4).is_some());
        // POSIX 最低空位：4 先于 6 回填。
        assert_eq!(t.alloc(entry(b"D", true, false)), Some(4));
    }

    #[test]
    fn fd_alloc_full_is_emfile_face() {
        let mut t = FdTable::new();
        for i in 0..FD_MAX {
            assert_eq!(t.alloc(entry(b"x", true, false)), Some(FD_BASE + i as i32));
        }
        assert_eq!(t.alloc(entry(b"x", true, false)), None);
    }

    #[test]
    fn fd_take_bad_fd_is_none() {
        let mut t = FdTable::new();
        for fd in [-1, 0, 1, 2, 3, FD_BASE + FD_MAX as i32, 99] {
            assert_eq!(t.take(fd), None, "fd={}", fd);
        }
    }

    #[test]
    fn fd_entry_roundtrip_and_advance() {
        let mut t = FdTable::new();
        let fd = t.alloc(entry(b"d1\0Z.TXT", false, true)).unwrap();
        {
            let e = t.get_mut(fd).unwrap();
            assert_eq!(e.wire(), b"d1\0Z.TXT");
            assert!(!e.readable && e.writable);
            e.advance(192);
            e.advance(100);
        }
        assert_eq!(t.get(fd).unwrap().offset, 292);
        // close 即 commit 的依据：take 归还的表项保游标与写标志。
        let closed = t.take(fd).unwrap();
        assert_eq!(closed.offset, 292);
        assert!(closed.writable);
        assert!(t.take(fd).is_none()); // 二次 close = EBADF 面
    }

    #[test]
    fn fd_entry_new_caps_and_saturating_advance() {
        assert!(FdEntry::new(&[b'a'; PATH_MAX], true, false).is_some());
        assert!(FdEntry::new(&[b'a'; PATH_MAX + 1], true, false).is_none());
        let mut e = entry(b"f", true, false);
        e.offset = u32::MAX - 1;
        e.advance(10);
        assert_eq!(e.offset, u32::MAX); // 饱和不回卷
    }

    // —— AliasTable（console fd 克隆面，C-2c 挂账刀）——

    #[test]
    fn alias_alloc_lowest_first_and_start_floor() {
        let mut a = AliasTable::new();
        let t = FdTable::new();
        // 空 FDT：自 FD_BASE 最低位起（F_DUPFD 的 start ≤3 抬到 3）。
        assert_eq!(a.alloc(0, 0, &t), Some(3));
        assert_eq!(a.alloc(1, 0, &t), Some(4));
        // start 抬位：显式要 ≥5 → 跳过已用 3/4 落 5。
        assert_eq!(a.alloc(2, 5, &t), Some(5));
        assert_eq!(a.base_of(3), Some(0));
        assert_eq!(a.base_of(4), Some(1));
        assert_eq!(a.base_of(5), Some(2));
        // 坏 base（非 0/1/2）= None（防御面）。
        assert_eq!(a.alloc(3, 3, &t), None);
    }

    #[test]
    fn alias_alloc_skips_fdt_and_alias_occupied() {
        let mut a = AliasTable::new();
        let mut t = FdTable::new();
        assert_eq!(t.alloc(entry(b"A", true, false)), Some(3));
        assert_eq!(t.alloc(entry(b"B", true, false)), Some(4));
        // FDT 占 3/4：别名从 5 起（跳 FDT 在册位）。
        assert_eq!(a.alloc(0, 0, &t), Some(5));
        // 已用别名位 5 也跳：第二条落 6。
        assert_eq!(a.alloc(1, 0, &t), Some(6));
        // take 摘 5 后可回填（close 复用面）。
        assert_eq!(a.take(5), Some(0));
        assert_eq!(a.take(5), None); // 二次 close = 非别名
        assert_eq!(a.alloc(2, 0, &t), Some(5));
    }

    #[test]
    fn alias_alloc_full_is_emfile_face() {
        let mut a = AliasTable::new();
        let t = FdTable::new();
        for i in 0..ALIAS_MAX {
            assert_eq!(a.alloc(0, 0, &t), Some(FD_BASE + i as i32));
        }
        // 槽满（EMFILE）——空号仍在也不给。
        assert_eq!(a.alloc(0, 0, &t), None);
    }

    #[test]
    fn alias_alloc_crosses_above_ten_when_fdt_full() {
        let mut a = AliasTable::new();
        let mut t = FdTable::new();
        for i in 0..FD_MAX {
            assert_eq!(t.alloc(entry(b"x", true, false)), Some(FD_BASE + i as i32));
        }
        assert_eq!(t.alloc(entry(b"x", true, false)), None); // FDT 满
        // FDT 满（3..=10 全占）：别名越 10 上探——11/12/13/14 恰 ALIAS_MAX
        // 枚，段帽 15 排他。
        for i in 0..ALIAS_MAX {
            assert_eq!(a.alloc(1, 3, &t), Some(11 + i as i32));
        }
        assert_eq!(a.alloc(1, 3, &t), None); // 段帽尽 = EMFILE
        assert_eq!(a.base_of(14), Some(1));
    }

    // —— FdTable::alloc_skipping（共段反向碰撞防线）——

    #[test]
    fn fd_alloc_skipping_avoids_occupied_numbers() {
        // 别名占 3（FDT 槽 0 空着也不给同号）→ 落 4；占 3/4 → 落 5；
        // 全段占 → None（EMFILE——不给双语义同号）。
        let mut t2 = FdTable::new();
        assert_eq!(t2.alloc_skipping(entry(b"A", true, false), |fd| fd == 3), Some(4));
        let mut t3 = FdTable::new();
        assert_eq!(
            t3.alloc_skipping(entry(b"A", true, false), |fd| fd == 3 || fd == 4),
            Some(5)
        );
        let mut t4 = FdTable::new();
        assert_eq!(
            t4.alloc_skipping(entry(b"A", true, false), |fd| (3..=10).contains(&fd)),
            None
        );
        // 空占用谓词 = 与裸 alloc 同值（最低位 3）。
        let mut t5 = FdTable::new();
        assert_eq!(t5.alloc_skipping(entry(b"A", true, false), |_| false), Some(3));
    }

    // —— resolve_path（cwd 拼接）——
    fn r(cwd: &[u8], user: &[u8]) -> Option<Vec<u8>> {
        let mut out = [0u8; PATH_MAX];
        resolve_path(cwd, user, &mut out).map(|l| out[..l].to_vec())
    }

    #[test]
    fn resolve_root_cwd_relative() {
        assert_eq!(r(b"", b"A.TXT").unwrap(), b"A.TXT");
        assert_eq!(r(b"d1", b"Z.TXT").unwrap(), b"d1\0Z.TXT");
        assert_eq!(r(b"d1\0d2", b"Z.TXT").unwrap(), b"d1\0d2\0Z.TXT");
    }

    #[test]
    fn resolve_absolute_replaces_cwd() {
        assert_eq!(r(b"d1", b"/d2/X").unwrap(), b"d2\0X");
        assert_eq!(r(b"d1\0d2", b"/A").unwrap(), b"A");
    }

    #[test]
    fn resolve_root_is_empty_wire() {
        assert_eq!(r(b"", b"/").unwrap(), b"");
        assert_eq!(r(b"d1\0d2", b"/").unwrap(), b"");
        assert_eq!(r(b"", b"/a").unwrap(), b"a");
    }

    #[test]
    fn resolve_rejects_bad_paths() {
        assert_eq!(r(b"", b""), None); // 空路径
        assert_eq!(r(b"", b"a//b"), None); // 空段
        assert_eq!(r(b"", b"a/"), None); // 尾随 /
        assert_eq!(r(b"", b"/a/"), None);
        assert_eq!(r(b"", b"A B"), None); // 空白（未引号 token 面）
        assert_eq!(r(b"", b"A$B"), None); // 展开字符
        assert_eq!(r(b"", b"A\0B"), None); // 内嵌 NUL（charset 拒）
    }

    #[test]
    fn resolve_caps() {
        let name48 = [b'a'; NAME_MAX];
        assert_eq!(r(b"", &name48).unwrap(), &name48[..]); // 恰 NAME_MAX 过
        let name49 = [b'a'; NAME_MAX + 1];
        assert_eq!(r(b"", &name49), None);
        // 段数帽：8 段过、9 段拒。
        let d8 = b"a/b/c/d/e/f/g/h";
        assert!(r(b"", d8).is_some());
        let d9 = b"a/b/c/d/e/f/g/h/i";
        assert_eq!(r(b"", d9), None);
        // 总长帽：2×48+1 = 97 过、3×48+2 = 146 > PATH_MAX 拒。
        let two = [name48.as_slice(), b"/".as_slice(), name48.as_slice()].concat();
        assert!(r(b"", &two).is_some());
        let three = [
            name48.as_slice(),
            b"/".as_slice(),
            name48.as_slice(),
            b"/".as_slice(),
            name48.as_slice(),
        ]
        .concat();
        assert_eq!(r(b"", &three), None);
    }

    #[test]
    fn resolve_writes_separator_on_dirty_buffer() {
        // libc 侧 out 是复用静态缓冲：分隔符必须显式写零，不靠残留。
        let mut out = [0xAAu8; PATH_MAX];
        let l = resolve_path(b"d1", b"Z.TXT", &mut out).unwrap();
        assert_eq!(&out[..l], b"d1\0Z.TXT");
        let mut out = [0xAAu8; PATH_MAX];
        let l = resolve_path(b"d1\0d2", b"X", &mut out).unwrap();
        assert_eq!(&out[..l], b"d1\0d2\0X");
        // cwd 恰满 PATH_MAX 时相对拼接在长度帽拒绝（无越界写）。
        let full = [b'a'; PATH_MAX];
        let mut out = [0u8; PATH_MAX];
        assert_eq!(resolve_path(&full, b"b", &mut out), None);
    }

    // —— resolve_path 点段归一（F173 D3）——
    #[test]
    fn resolve_dot_segments() {
        assert_eq!(r(b"", b".").unwrap(), b""); // 根下 `.` = 根（空 wire）
        assert_eq!(r(b"d1", b".").unwrap(), b"d1");
        assert_eq!(r(b"d1\0d2", b".").unwrap(), b"d1\0d2");
        assert_eq!(r(b"d1\0d2", b"..").unwrap(), b"d1");
        assert_eq!(r(b"d1", b"..").unwrap(), b""); // 回根
        assert_eq!(r(b"", b"..").unwrap(), b""); // 根下 `..` 到根即止
        assert_eq!(r(b"", b"../x").unwrap(), b"x");
        assert_eq!(r(b"d1", b"../x").unwrap(), b"x");
        assert_eq!(r(b"d1", b"./x").unwrap(), b"d1\0x");
        assert_eq!(r(b"d1\0d2", b".././d3").unwrap(), b"d1\0d3");
        assert_eq!(r(b"d1", b"x/../y").unwrap(), b"d1\0y");
        assert_eq!(r(b"d1", b"/..").unwrap(), b""); // 绝对形同规则
        assert_eq!(r(b"d1", b"/./x").unwrap(), b"x");
        assert_eq!(r(b"d1\0d2", b"/../x").unwrap(), b"x");
        assert_eq!(r(b"d1", b"/x/../y/../z").unwrap(), b"z");
    }

    #[test]
    fn resolve_dot_near_names_are_literal() {
        // 仅整段恰为 `.`/`..` 才是点段。
        assert_eq!(r(b"", b"...").unwrap(), b"...");
        assert_eq!(r(b"", b".hid").unwrap(), b".hid");
        assert_eq!(r(b"d1", b"a..b").unwrap(), b"d1\0a..b");
        assert_eq!(r(b"", b"..a").unwrap(), b"..a");
        assert_eq!(r(b"", b"a..").unwrap(), b"a..");
    }

    #[test]
    fn resolve_dot_rejects_bad_segments_before_normalizing() {
        // 被点段消掉的坏段照拒（逐段走查语义）：坏字符、空段、尾斜杠、超长段。
        assert_eq!(r(b"", b"a b/../c"), None);
        assert_eq!(r(b"", b"a//b/../c"), None);
        assert_eq!(r(b"", b"a/./"), None);
        let mut p = vec![b'a'; NAME_MAX + 1];
        p.extend_from_slice(b"/../x");
        assert_eq!(r(b"", &p), None);
    }

    #[test]
    fn resolve_dot_depth_and_length_caps() {
        // 深度帽按堆深执法：`a/b/c/d/e/f/g/h/i/..` 的中段 i 是第 9 段即拒；
        // `a/b/c/d/e/f/g/h/../i` 归一后 8 段放行；cwd 段计入堆深。
        assert_eq!(r(b"", b"a/b/c/d/e/f/g/h/i/.."), None);
        assert_eq!(
            r(b"", b"a/b/c/d/e/f/g/h/../i").unwrap(),
            b"a\0b\0c\0d\0e\0f\0g\0i"
        );
        assert_eq!(
            r(b"a\0b\0c\0d\0e\0f\0g", b"h/../i").unwrap(),
            b"a\0b\0c\0d\0e\0f\0g\0i"
        );
        assert_eq!(
            r(b"a\0b\0c\0d\0e\0f\0g\0h", b"..").unwrap(),
            b"a\0b\0c\0d\0e\0f\0g"
        );
        assert_eq!(r(b"a\0b\0c\0d\0e\0f\0g\0h", b"x"), None);
        // 总长帽按归一后 wire 计：`n48/n48/../n48` 旧式 146B 拒 → 今 97B 过。
        let name48 = [b'a'; NAME_MAX];
        let three = [
            name48.as_slice(),
            b"/".as_slice(),
            name48.as_slice(),
            b"/../".as_slice(),
            name48.as_slice(),
        ]
        .concat();
        assert_eq!(r(b"", &three).unwrap().len(), NAME_MAX * 2 + 1);
    }

    // —— render_cwd（getcwd 面）——
    #[test]
    fn render_cwd_shapes() {
        let mut out = [0u8; PATH_MAX];
        assert_eq!(render_cwd(b"", &mut out).unwrap(), 1);
        assert_eq!(&out[..1], b"/");
        assert_eq!(render_cwd(b"d1", &mut out).unwrap(), 3);
        assert_eq!(&out[..3], b"/d1");
        assert_eq!(render_cwd(b"d1\0d2", &mut out).unwrap(), 6);
        assert_eq!(&out[..6], b"/d1/d2");
    }

    #[test]
    fn render_cwd_undersized_is_none() {
        let mut tiny = [0u8; 1];
        assert_eq!(render_cwd(b"d1", &mut tiny), None); // 需 wire.len()+1
        let mut zero = [0u8; 0];
        assert_eq!(render_cwd(b"", &mut zero), None);
    }

    // —— resolve_path 穷举对拍（2026-12-07 P0 巡检续：客户端路径走查的唯一闸）——

    /// 独立模型：状态只有「段栈」，wire 长度每次由栈重算——不抄被测物的
    /// `len`/`seg_len` 增量记账（那里错一位，`..` 弹过 cwd 段再压段就会串位）。
    /// 规则取自 `resolve_path` 的文档：绝对路径替换 cwd；空段 / 超长段 / 字符集
    /// 外拒（先校验后归一）；`.` 跳过、`..` 弹一段、空堆即根；堆深与总长按段
    /// 即时判。cwd 取规整形（本函数自己产得出的形）。
    fn resolve_model(cwd: &[u8], user: &[u8]) -> Option<Vec<u8>> {
        let ok = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-');
        if user.is_empty() {
            return None;
        }
        let (absolute, rest) = if user[0] == b'/' { (true, &user[1..]) } else { (false, &user[..]) };
        let mut stack: Vec<Vec<u8>> = Vec::new();
        if !absolute {
            if cwd.len() > PATH_MAX {
                return None;
            }
            if !cwd.is_empty() {
                for seg in cwd.split(|&c| c == 0) {
                    if stack.len() >= PATH_DEPTH_MAX {
                        return None;
                    }
                    stack.push(seg.to_vec());
                }
            }
        }
        for seg in rest.split(|&c| c == b'/') {
            if rest.is_empty() {
                break; // 绝对 `/`：根（空 wire）——空串切出来的是一个空段，不是「有空段」
            }
            if seg.is_empty() || seg.len() > NAME_MAX || !seg.iter().all(|&c| ok(c)) {
                return None;
            }
            if seg == b"." {
                continue;
            }
            if seg == b".." {
                stack.pop();
                continue;
            }
            if stack.len() >= PATH_DEPTH_MAX {
                return None;
            }
            stack.push(seg.to_vec());
            if stack.iter().map(|s| s.len() + 1).sum::<usize>() - 1 > PATH_MAX {
                return None;
            }
        }
        Some(stack.join(&0))
    }

    /// 规整 cwd 样本：根、单段、两段、七段、八段（深帽）、恰满 PATH_MAX 的三段
    /// （48 + 1 + 48 + 1 + 30 = 128）。
    fn canonical_cwds() -> Vec<Vec<u8>> {
        let n48 = vec![b'n'; NAME_MAX];
        let mut full = n48.clone();
        full.push(0);
        full.extend_from_slice(&n48);
        full.push(0);
        full.extend_from_slice(&[b'x'; 30]);
        assert_eq!(full.len(), PATH_MAX);
        vec![
            b"".to_vec(),
            b"a".to_vec(),
            b"d1\0d2".to_vec(),
            b"a\0b\0c\0d\0e\0f\0g".to_vec(),
            b"a\0b\0c\0d\0e\0f\0g\0h".to_vec(),
            full,
        ]
    }

    /// 长度 ≤ 5 的全部 `/ a . -` 串（1365 条）× 六个规整 cwd：逐条对独立模型。
    /// 收下的必是规整 wire，且渲染回用户空间再解一遍还是它（getcwd/chdir 回路）。
    /// 脏缓冲下跑——分隔符必须是被测物自己写的。
    #[test]
    fn resolve_path_exhaustive_small_alphabet_matches_the_stack_model() {
        let alphabet = [b'/', b'a', b'.', b'-'];
        let mut all = vec![Vec::new()];
        let mut level = vec![Vec::new()];
        for _ in 0..5 {
            level = level
                .iter()
                .flat_map(|u| alphabet.iter().map(move |&c| {
                    let mut v = u.clone();
                    v.push(c);
                    v
                }))
                .collect();
            all.extend(level.iter().cloned());
        }
        assert_eq!(all.len(), 1365);
        let mut accepted = 0usize;
        for cwd in canonical_cwds() {
            for user in &all {
                let mut out = [0xEEu8; PATH_MAX];
                let got = resolve_path(&cwd, user, &mut out).map(|l| out[..l].to_vec());
                let want = resolve_model(&cwd, user);
                assert_eq!(got, want, "cwd={cwd:?} user={user:?}");
                if let Some(w) = &want {
                    accepted += 1;
                    let segs: Vec<&[u8]> = w.split(|&c| c == 0).collect();
                    assert!(w.len() <= PATH_MAX && w.last() != Some(&0), "{w:?}");
                    if !w.is_empty() {
                        assert!(segs.len() <= PATH_DEPTH_MAX, "{w:?}");
                        assert!(
                            segs.iter().all(|&s| {
                                !s.is_empty() && s.len() <= NAME_MAX && s != b".".as_slice() && s != b"..".as_slice()
                            }),
                            "{w:?}"
                        );
                    }
                    let mut shown = [0u8; PATH_MAX + 1];
                    let n = render_cwd(w, &mut shown).unwrap();
                    assert_eq!(r(b"", &shown[..n]).as_deref(), Some(w.as_slice()), "{w:?}");
                }
            }
        }
        assert!(accepted > 3000, "样本里要有足量被收的路径（{accepted}），否则断言是空话");
    }

    /// 组合律：先解出 p、再以它的 wire 为 cwd 解 q ≡ 一次解「p/q」——深帽、长帽、
    /// 点段弹栈都随这个等式走（chdir 之后拼相对路径与一次写全，落的是同一个地方）。
    #[test]
    fn resolving_in_two_steps_equals_resolving_the_joined_path() {
        let n = "n".repeat(NAME_MAX);
        let (nn, nnn, back_n) = (format!("{n}/{n}"), format!("{n}/{n}/../{n}"), format!("../{n}"));
        let ps = [
            "/", ".", "..", "a", "a/b", "a/b/..", "/../a", "a/b/c/d/e/f/g", "a/b/c/d/e/f/g/h",
            "a/b/c/d/e/f/g/h/..", "a/b/c/d/e/f/g/../h/i/..", nn.as_str(), nnn.as_str(),
        ];
        let qs = [
            "x", ".", "..", "../x", "../../..", "h/../i", "i", "i/j/k/l/m/n/o/p", "x/.",
            "x/y/../../z", n.as_str(), back_n.as_str(), nn.as_str(), nnn.as_str(),
        ];
        let mut pairs = 0usize;
        for p in ps {
            let pw = r(b"", p.as_bytes()).unwrap_or_else(|| panic!("样本 p={p:?} 须合法"));
            for q in qs {
                let joined = if p == "/" { format!("/{q}") } else { format!("{p}/{q}") };
                assert_eq!(r(&pw, q.as_bytes()), r(b"", joined.as_bytes()), "p={p:?} q={q:?}");
                pairs += 1;
            }
        }
        assert_eq!(pairs, ps.len() * qs.len());
    }

    // —— seek_offset（lseek 面）——
    #[test]
    fn seek_set_faces() {
        assert_eq!(seek_offset(50, SEEK_SET, 0, None), Some(0));
        assert_eq!(seek_offset(50, SEEK_SET, -1, None), None);
        assert_eq!(
            seek_offset(0, SEEK_SET, FILE_SIZE_MAX as i64, None),
            Some(FILE_SIZE_MAX as u32)
        );
        assert_eq!(
            seek_offset(0, SEEK_SET, FILE_SIZE_MAX as i64 + 1, None),
            None
        );
    }

    #[test]
    fn seek_cur_faces() {
        assert_eq!(seek_offset(100, SEEK_CUR, 28, None), Some(128));
        assert_eq!(seek_offset(100, SEEK_CUR, -100, None), Some(0));
        assert_eq!(seek_offset(100, SEEK_CUR, -101, None), None); // 下溢
    }

    #[test]
    fn seek_end_faces() {
        assert_eq!(seek_offset(0, SEEK_END, -4, Some(10)), Some(6));
        assert_eq!(seek_offset(0, SEEK_END, 1, Some(10)), Some(11));
        assert_eq!(seek_offset(0, SEEK_END, 0, None), None); // 未取 size = EINVAL 面
        assert_eq!(seek_offset(0, 3, 0, Some(10)), None); // 未知 whence
    }

    // —— stat 整形 ——
    #[test]
    fn st_mode_shapes() {
        assert_eq!(st_mode_of(TYPE_FILE), Some(S_IFREG | 0o644));
        assert_eq!(st_mode_of(TYPE_DIR), Some(S_IFDIR | 0o755));
        assert_eq!(st_mode_of(2), None);
        assert_eq!(st_mode_of(0xff), None);
    }

    // —— dirent 解码 ——
    #[test]
    fn dirent_empty_blob() {
        let blob = b"";
        let mut pos = 0usize;
        assert!(dirent_next(blob, &mut pos).is_none());
    }

    #[test]
    fn dirent_iteration() {
        let blob = b"a\0b\0";
        let mut pos = 0usize;
        assert_eq!(dirent_next(blob, &mut pos), Some(&b"a"[..]));
        assert_eq!(dirent_next(blob, &mut pos), Some(&b"b"[..]));
        assert!(dirent_next(blob, &mut pos).is_none());
        // 无尾随 NUL（末名直抵 blob 尾）同形。
        let blob = b"a\0b";
        let mut pos = 0usize;
        assert_eq!(dirent_next(blob, &mut pos), Some(&b"a"[..]));
        assert_eq!(dirent_next(blob, &mut pos), Some(&b"b"[..]));
        assert!(dirent_next(blob, &mut pos).is_none());
    }

    #[test]
    fn dirent_skips_empty_names() {
        let blob = b"\0a\0\0b\0";
        let mut pos = 0usize;
        assert_eq!(dirent_next(blob, &mut pos), Some(&b"a"[..]));
        assert_eq!(dirent_next(blob, &mut pos), Some(&b"b"[..]));
        assert!(dirent_next(blob, &mut pos).is_none());
    }

    // —— READDIR 分页循环（2026-11-29 分页刀）——
    type Page = (Vec<u8>, Vec<u8>, bool); // (子名 blob, 类型数组, more)

    /// 假取页器：按 readdir_page 的落位（names 在 buf 头、类型紧随）交页，
    /// 并记下每次收到的 start。
    fn fake_fetch(pages: Vec<Page>) -> (impl FnMut(u32, &mut [u8; 256]) -> Result<(usize, usize, bool), FsErr>, std::rc::Rc<std::cell::RefCell<Vec<u32>>>) {
        let starts = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let starts2 = starts.clone();
        let mut pages = pages.into_iter();
        let fetch = move |start: u32, buf: &mut [u8; 256]| -> Result<(usize, usize, bool), FsErr> {
            starts2.borrow_mut().push(start);
            let (names, ty, more) = pages.next().expect("取页次数超出预期");
            buf[..names.len()].copy_from_slice(&names);
            buf[names.len()..names.len() + ty.len()].copy_from_slice(&ty);
            Ok((names.len(), ty.len(), more))
        };
        (fetch, starts)
    }

    #[test]
    fn dir_each_walks_pages_in_order_with_types() {
        let (fetch, starts) = fake_fetch(vec![
            (b"a\0b\0c".to_vec(), vec![TYPE_FILE, TYPE_DIR, TYPE_FILE], true),
            (b"d".to_vec(), vec![TYPE_DIR], true),
            (b"e\0f".to_vec(), vec![TYPE_FILE, TYPE_FILE], false),
        ]);
        let mut got = Vec::new();
        let mut buf = [0u8; 256];
        let sink = |n: &[u8], t: u8| {
            got.push((n.to_vec(), t));
            true
        };
        assert_eq!(dir_each(&mut buf, sink, fetch), Ok(()));
        assert_eq!(
            got,
            vec![
                (b"a".to_vec(), TYPE_FILE),
                (b"b".to_vec(), TYPE_DIR),
                (b"c".to_vec(), TYPE_FILE),
                (b"d".to_vec(), TYPE_DIR),
                (b"e".to_vec(), TYPE_FILE),
                (b"f".to_vec(), TYPE_FILE),
            ]
        );
        assert_eq!(*starts.borrow(), vec![0, 3, 4], "start = 此前各页项数之和");
    }

    #[test]
    fn dir_each_sink_can_stop_early() {
        // 第二项后喊停：第三项起不交、后续页不取。
        let (fetch, starts) = fake_fetch(vec![
            (b"a\0b\0c".to_vec(), vec![TYPE_FILE, TYPE_DIR, TYPE_FILE], true),
            (b"d".to_vec(), vec![TYPE_FILE], false),
        ]);
        let mut got = Vec::new();
        let mut buf = [0u8; 256];
        let sink = |n: &[u8], _: u8| {
            got.push(n.to_vec());
            got.len() < 2 // 交出第 2 项后喊停（返回 false）
        };
        assert_eq!(dir_each(&mut buf, sink, fetch), Ok(()));
        assert_eq!(got, vec![b"a".to_vec(), b"b".to_vec()]);
        assert_eq!(*starts.borrow(), vec![0], "喊停后不取第二页");
        // 首项就拒：零交付、不取第二页。
        let (fetch, starts) = fake_fetch(vec![(b"a\0b".to_vec(), vec![TYPE_FILE, TYPE_DIR], true)]);
        let mut got = 0usize;
        let sink = |_: &[u8], _: u8| {
            got += 1;
            false
        };
        assert_eq!(dir_each(&mut buf, sink, fetch), Ok(()));
        assert_eq!((got, starts.borrow().len()), (1, 1), "首项交到 sink 手上被拒");
    }

    #[test]
    fn dir_each_empty_dir_and_bad_pages() {
        let mut buf = [0u8; 256];
        // 空目录：一页（空、more=0），零交付。
        let (fetch, starts) = fake_fetch(vec![(b"".to_vec(), vec![], false)]);
        assert_eq!(dir_each(&mut buf, |_, _| panic!("空目录不该交付"), fetch), Ok(()));
        assert_eq!(*starts.borrow(), vec![0]);
        // 空页却报 more：坏应答 → Err(Rpc)，取一次即止（不空转）。
        let (fetch, starts) = fake_fetch(vec![(b"".to_vec(), vec![], true)]);
        assert_eq!(dir_each(&mut buf, |_, _| true, fetch), Err(FsErr::Rpc));
        assert_eq!(starts.borrow().len(), 1);
        // 项数多于名 blob 里的名。
        let (fetch, _) = fake_fetch(vec![(b"a".to_vec(), vec![TYPE_FILE, TYPE_DIR], false)]);
        assert_eq!(dir_each(&mut buf, |_, _| true, fetch), Err(FsErr::Rpc));
        // 名 blob 里的名多于类型字节（两名一型）：第二项的类型字节缺席。
        let (fetch, _) = fake_fetch(vec![(b"a\0b".to_vec(), vec![TYPE_FILE], false)]);
        let mut got = 0usize;
        assert_eq!(dir_each(&mut buf, |_, _| {
            got += 1;
            true
        }, fetch), Err(FsErr::Rpc));
        assert_eq!(got, 1, "首项交付后才撞上缺型");
        // start 溢出臂（checked_add）：取页次数以 u32 计、每页至少一项，溢出
        // 需要 2^32 项的目录——构造不出来，不设测试（协议帽下单页 ≤ 80 项）。
    }

    #[test]
    fn dir_each_fetch_error_propagates() {
        // 中途取页失败：Err 原样上交，此前交付过的项不收回（调用方整体作废）。
        let mut calls = 0usize;
        let mut fetch = |start: u32, buf: &mut [u8; 256]| -> Result<(usize, usize, bool), FsErr> {
            calls += 1;
            if calls == 2 {
                assert_eq!(start, 1);
                return Err(FsErr::Noent);
            }
            buf[0] = b'x';
            buf[1] = TYPE_FILE;
            Ok((1, 1, true))
        };
        let mut got = 0usize;
        let mut buf = [0u8; 256];
        assert_eq!(dir_each(&mut buf, |_, _| {
            got += 1;
            true
        }, &mut fetch), Err(FsErr::Noent));
        assert_eq!((got, calls), (1, 2));
    }

    // —— PUT 帧分片驱动（长多段路径落进 256 字节通道帽）——
    #[test]
    fn put_frames_encodes_every_legal_path_length_into_rpc_buf() {
        let mut long = Vec::new();
        while long.len() < PATH_MAX {
            if !long.is_empty() {
                long.push(0);
            }
            let seg = core::cmp::min(NAME_MAX, PATH_MAX - long.len());
            long.extend(core::iter::repeat(b'a').take(seg));
        }
        assert_eq!(long.len(), PATH_MAX);
        let payload: Vec<u8> = (0..CHUNK).map(|i| (i * 13 + 7) as u8).collect();
        for cut in 1..=PATH_MAX {
            let path = &long[..cut];
            if path.last() == Some(&0) {
                continue;
            }
            let mut frames = 0usize;
            let mut reassembled = vec![0u8; CHUNK];
            let base_off = 1000u32;
            put_frames(RPC_BUF, path.len(), base_off, &payload, |at, piece| {
                let mut wire = [0u8; RPC_BUF];
                let n = berry_fsproto::encode_put(&mut wire, 1, 9, path, at, piece)
                    .expect("每帧必装得进 RPC_BUF");
                assert!(n <= RPC_BUF);
                match berry_fsproto::parse_request(&wire[..n]) {
                    Some(berry_fsproto::Req::Put { path: p, off, data, held: 9 }) => {
                        assert_eq!(p, path);
                        let rel = (off - base_off) as usize;
                        reassembled[rel..rel + data.len()].copy_from_slice(data);
                    }
                    other => panic!("意外解帧：{other:?}"),
                }
                frames += 1;
                Ok(())
            })
            .expect("全路径长均须写通");
            assert_eq!(reassembled, payload, "路径长 {cut} 拼回内容须逐字节相等");
            let want_frames = if cut <= 49 { 1 } else { 2 };
            assert_eq!(frames, want_frames, "路径长 {cut} 帧数");
        }
    }

    #[test]
    fn put_frames_refreshes_held_txn_across_split_frames_and_keeps_empty_put() {
        // 模拟服务端单槽写事务：held==0 开新事务（底稿清空）并发号 42，held==42 续写。
        let mut held = 0u32;
        let mut staged = Vec::new();
        let data: Vec<u8> = (0..CHUNK).map(|i| (i ^ 0x55) as u8).collect();
        put_frames(RPC_BUF, PATH_MAX, 16, &data, |at, piece| {
            if held == 0 {
                staged.clear();
                held = 42;
            } else {
                assert_eq!(held, 42);
            }
            let end = at as usize + piece.len();
            if end > staged.len() {
                staged.resize(end, 0);
            }
            staged[at as usize..end].copy_from_slice(piece);
            Ok(())
        })
        .unwrap();
        assert_eq!(held, 42);
        assert_eq!(&staged[..16], &[0u8; 16]);
        assert_eq!(&staged[16..], &data[..]);

        // 空片仍恰发一帧（保留建空文件 / off 前伸语义）。
        let mut empty_calls = Vec::new();
        put_frames(RPC_BUF, PATH_MAX, 77, b"", |at, piece| {
            empty_calls.push((at, piece.len()));
            Ok(())
        })
        .unwrap();
        assert_eq!(empty_calls, vec![(77, 0)]);
    }

    // —— 收侧帽单源表（哪个 op 走盘就取 commit 面）——
    #[test]
    fn ops_that_touch_the_disk_take_the_commit_cap() {
        // 两顶帽的钉值（字面量，不从被测常量推导）。
        assert_eq!(TIMEOUT_NS, 10_000_000_000);
        assert_eq!(FS_COMMIT_CAP_NS, 90_000_000_000);
        assert_eq!(FS_COMMIT_CAP_NS / TIMEOUT_NS, 9);
        // 走盘的 op：PUT / TRUNC 的落盘、MKDIR / UNLINK 的扇区 RPC、
        // LOOKUP / READDIR / STAT 的目录簇链走查、STATFS 的整读 FAT。
        // （MKDIR / UNLINK 自 2026-12-03 起落盘，帽却到 2026-12-09 才跟上——
        // 宿主挂具实测 worst 25 / 76 次扇区 RPC，按 TCG 每次 ~0.8s 越过 10s。）
        for op in [Op::Put, Op::Trunc, Op::Lookup, Op::Mkdir, Op::Unlink, Op::Readdir, Op::Stat, Op::Statfs] {
            assert_eq!(op_cap(op), 90_000_000_000, "{op:?} 走盘，须取 commit 面帽");
        }
        // 只碰内存的 op 取常规帽。
        for op in [Op::Get, Op::List] {
            assert_eq!(op_cap(op), 10_000_000_000, "{op:?} 不走盘，取常规帽");
        }
    }

    #[test]
    fn put_frames_propagates_errors_and_rejects_overflow_or_unfit_buffer() {
        // 第 2 帧失败即止，错误原样上交。
        let mut calls = 0usize;
        let err = put_frames(RPC_BUF, PATH_MAX, 0, &[0xAB; 300], |_at, _piece| {
            calls += 1;
            if calls == 2 {
                Err(FsErr::Full)
            } else {
                Ok(())
            }
        });
        assert_eq!((err, calls), (Err(FsErr::Full), 2));

        // 偏移在第二帧回绕 u32::MAX：第 2 帧前即拒 Rpc，不传出回绕偏移。
        let mut seen = Vec::new();
        let err = put_frames(RPC_BUF, PATH_MAX, u32::MAX - 10, &[1u8; CHUNK], |at, piece| {
            seen.push((at, piece.len()));
            Ok(())
        });
        assert_eq!(err, Err(FsErr::Rpc));
        assert_eq!(seen, vec![(u32::MAX - 10, 113)]);

        // 缓冲放不下任何数据（路径越界或缓冲过短）：零调用、直回 Rpc。
        let mut ran = false;
        assert_eq!(
            put_frames(RPC_BUF, 241, 0, b"x", |_, _| {
                ran = true;
                Ok(())
            }),
            Err(FsErr::Rpc)
        );
        assert_eq!(
            put_frames(10, 1, 0, b"", |_, _| {
                ran = true;
                Ok(())
            }),
            Err(FsErr::Rpc)
        );
        assert!(!ran);
    }

    // —— ST→FsErr 映射 ——
    #[test]
    fn st_mapping_in_book() {
        assert_eq!(st_to_err(ST_NOENT), FsErr::Noent);
        assert_eq!(st_to_err(ST_FULL), FsErr::Full);
        assert_eq!(st_to_err(ST_BAD), FsErr::Bad);
        assert_eq!(st_to_err(ST_EXISTS), FsErr::Exists);
        assert_eq!(st_to_err(ST_NOEMPTY), FsErr::NotEmpty);
        assert_eq!(st_to_err(ST_BUSY), FsErr::Busy); // fs 私有应答通道刀入册
        assert_eq!(st_to_err(ST_CONFLICT), FsErr::Conflict); // 闲置落盘刀入册
    }

    #[test]
    fn wr_next_hold_retry_fail() {
        use super::wr_next;
        use super::WrNext;
        assert_eq!(wr_next(Some(Ok(7))), WrNext::Hold(7));
        assert_eq!(wr_next(Some(Ok(0))), WrNext::Hold(0)); // 落盘清槽之后攥着的是 0
        assert_eq!(wr_next(Some(Err(ST_BUSY))), WrNext::Retry);
        assert_eq!(wr_next(Some(Err(ST_NOENT))), WrNext::Fail(FsErr::Noent));
        assert_eq!(wr_next(Some(Err(ST_BAD))), WrNext::Fail(FsErr::Bad));
        assert_eq!(wr_next(None), WrNext::Fail(FsErr::Rpc)); // 协议破缺
        assert_eq!(wr_next(Some(Err(0xEE))), WrNext::Fail(FsErr::Rpc)); // 不在册的状态码
    }

    #[test]
    fn write_conflict_is_a_failure_not_a_retry() {
        // 闲置落盘刀：续写撞车重试也没用——必须原样上交，攥着的不变（会重试的只有忙一种）。
        assert_eq!(wr_next(Some(Err(ST_CONFLICT))), WrNext::Fail(FsErr::Conflict));
        assert_ne!(wr_next(Some(Err(ST_CONFLICT))), WrNext::Retry);
        assert_eq!(FsErr::Conflict.code(), 1);
        assert_eq!(FsErr::Conflict.text(), "fs write conflict");
    }

    #[test]
    fn st_mapping_unknown_is_rpc() {
        assert_eq!(st_to_err(0), FsErr::Rpc); // ST_OK 不走此面（调用方先检）
        assert_eq!(st_to_err(8), FsErr::Rpc); // 6 号是 ST_BUSY，7 号是 ST_CONFLICT（闲置落盘刀）
        assert_eq!(st_to_err(0xff), FsErr::Rpc);
    }

    // —— SocketTable + 域执法 + parse_ipv4（A3-1）——

    fn sock() -> SockEntry {
        SockEntry {
            kind: SockKind::Unconnected,
            port: 0,
            sid: 0,
            nonblock: false,
        }
    }

    #[test]
    fn sock_segment_immune_to_alias_span() {
        // 模块级 const 断言的运行期镜像（数值关系可读钉板）：socket 段
        // 基 ≥ fs/别名段扫描上界（AliasTable::alloc 的 hi / fcntl F_DUPFD
        // ceiling 同源）；段形 = 15..=22 排他上界 23。
        assert!(SOCK_FD_BASE >= FD_BASE + (FD_MAX + ALIAS_MAX) as i32);
        assert_eq!(SOCK_FD_BASE, 15);
        assert_eq!(SOCK_FD_BASE + SOCK_FD_MAX as i32, 23);
    }

    #[test]
    fn sock_domain_gate() {
        // proto 0（默认）与 IPPROTO_TCP 双过档。
        assert_eq!(sock_domain_err(AF_INET, SOCK_STREAM, 0), Ok(()));
        assert_eq!(sock_domain_err(AF_INET, SOCK_STREAM, IPPROTO_TCP), Ok(()));
        // AF_INET6(10)/AF_UNIX(1) → Af；SOCK_DGRAM(2) → Type；
        // IPPROTO_UDP(17) → Proto（执法序：af 先于 ty 先于 proto）。
        assert_eq!(sock_domain_err(10, SOCK_STREAM, 0), Err(SockDomErr::Af));
        assert_eq!(sock_domain_err(1, SOCK_STREAM, 0), Err(SockDomErr::Af));
        assert_eq!(sock_domain_err(AF_INET, 2, 0), Err(SockDomErr::Type));
        assert_eq!(
            sock_domain_err(AF_INET, SOCK_STREAM, 17),
            Err(SockDomErr::Proto)
        );
        // af+ty 双错：af 先报。
        assert_eq!(sock_domain_err(1, 2, 17), Err(SockDomErr::Af));
    }

    #[test]
    fn sock_alloc_lowest_first_and_reuse() {
        let mut t = SocketTable::new();
        assert_eq!(t.alloc(sock()), Some(15));
        assert_eq!(t.alloc(sock()), Some(16));
        assert!(t.take(15).is_some());
        // POSIX 最低空位：15 先于 17 回填。
        assert_eq!(t.alloc(sock()), Some(15));
    }

    #[test]
    fn sock_alloc_full_is_emfile_face() {
        let mut t = SocketTable::new();
        for i in 0..SOCK_FD_MAX {
            assert_eq!(t.alloc(sock()), Some(SOCK_FD_BASE + i as i32));
        }
        assert_eq!(t.alloc(sock()), None);
    }

    #[test]
    fn sock_index_segment_boundaries() {
        let mut t = SocketTable::new();
        assert_eq!(t.alloc(sock()), Some(15));
        // 14 = 别名段顶（socket 段前一）不在册；15 在册；22 空槽（在段
        // 但 None）；23 越段。
        for fd in [14, 0, 3, 10, 11, 22, 23, -1, 99] {
            assert_eq!(t.get(fd), None, "fd={}", fd);
        }
        assert!(t.get(15).is_some());
        assert_eq!(t.take(14), None);
        assert_eq!(t.take(23), None);
    }

    #[test]
    fn sock_lifecycle_state_transitions() {
        // 生命周期模拟：socket(Unconnected,sid=0) → connect → Client(sid=3)
        // → nonblock 翻转 → close take 归还。Listen 形态另验。
        let mut t = SocketTable::new();
        let fd = t.alloc(sock()).unwrap();
        {
            let e = t.get_mut(fd).unwrap();
            assert_eq!((e.kind, e.sid), (SockKind::Unconnected, 0));
            e.kind = SockKind::Client;
            e.sid = 3;
            e.nonblock = true;
        }
        let e = t.get(fd).unwrap();
        assert_eq!(
            (*e, e.port),
            (
                SockEntry {
                    kind: SockKind::Client,
                    port: 0,
                    sid: 3,
                    nonblock: true,
                },
                0
            )
        );
        let closed = t.take(fd).unwrap();
        assert_eq!((closed.kind, closed.sid), (SockKind::Client, 3));
        assert!(closed.nonblock);
    }

    #[test]
    fn sock_listen_entry_shape() {
        let mut t = SocketTable::new();
        let fd = t
            .alloc(SockEntry {
                kind: SockKind::Listen,
                port: 18082,
                sid: 1,
                nonblock: false,
            })
            .unwrap();
        assert_eq!(
            t.get(fd),
            Some(&SockEntry {
                kind: SockKind::Listen,
                port: 18082,
                sid: 1,
                nonblock: false,
            })
        );
    }

    #[test]
    fn sock_take_twice_is_none() {
        let mut t = SocketTable::new();
        let fd = t.alloc(sock()).unwrap();
        assert!(t.take(fd).is_some());
        assert_eq!(t.take(fd), None); // 二次 close = EBADF 面
    }

    #[test]
    fn parse_ipv4_canonical() {
        assert_eq!(parse_ipv4(b"127.0.0.1"), Some(0x7f00_0001));
        assert_eq!(parse_ipv4(b"0.0.0.0"), Some(0));
        assert_eq!(parse_ipv4(b"255.255.255.255"), Some(0xffff_ffff));
        assert_eq!(parse_ipv4(b"255.0.255.0"), Some(0xff00_ff00));
        assert_eq!(parse_ipv4(b"10.0.2.2"), Some(0x0a00_0202)); // SLIRP 网关
        assert_eq!(parse_ipv4(b"192.168.1.1"), Some(0xc0a8_0101));
    }

    #[test]
    fn parse_ipv4_leading_zeros_decimal() {
        // inet_pton/strtoul 十进制口径："01"=1 非八进制。
        assert_eq!(parse_ipv4(b"01.2.3.04"), Some(0x0102_0304));
        assert_eq!(parse_ipv4(b"00.0.0.0"), Some(0));
    }

    #[test]
    fn parse_ipv4_rejects_malformed() {
        for s in [
            &b""[..],
            b"1.2.3",
            b"1.2.3.4.5",
            b"1..2.3",
            b"1.2.3.",
            b".1.2.3",
            b".",
            b"256.1.1.1",
            b"1.2.3.999",
            b"1234.1.1.1",
            b"1.2.3.a",
            b"0x1.2.3.4",
            b"1.2.3.4\n",
            b" 1.2.3.4",
            b"1.2.3.4.",
        ] {
            assert_eq!(parse_ipv4(s), None, "s={:?}", core::str::from_utf8(s));
        }
    }

    // —— A3-2：poll_revents / sock_rpc_errno 钉板 ——

    use berry_netdproto as ndp;

    #[test]
    fn poll_revents_data_and_writable() {
        // rbytes>0 → POLLIN（订阅才报）；WRITABLE → POLLOUT。
        assert_eq!(poll_revents(0, 64, POLLIN), POLLIN);
        assert_eq!(poll_revents(ndp::POLL_FLAG_WRITABLE, 0, POLLIN), 0);
        assert_eq!(
            poll_revents(ndp::POLL_FLAG_WRITABLE, 0, POLLIN | POLLOUT),
            POLLOUT
        );
        assert_eq!(
            poll_revents(ndp::POLL_FLAG_WRITABLE, 64, POLLIN | POLLOUT),
            POLLIN | POLLOUT
        );
    }

    #[test]
    fn poll_revents_closed_and_mask() {
        // CLOSED = POLLIN|POLLHUP；HUP 恒报（未订阅 POLLIN 时只余 HUP）。
        assert_eq!(
            poll_revents(ndp::POLL_FLAG_CLOSED, 0, POLLIN),
            POLLIN | POLLHUP
        );
        assert_eq!(poll_revents(ndp::POLL_FLAG_CLOSED, 0, 0), POLLHUP);
        // 空订阅不掩 ERR/HUP/NVAL 恒报告位。
        assert_eq!(poll_revents(0, 64, 0), 0);
        // 空闲会话（零 flags 零 rbytes）= 无就绪。
        assert_eq!(poll_revents(0, 0, POLLIN | POLLOUT), 0);
    }

    #[test]
    fn sock_rpc_errno_table() {
        // 通用档：OK/EAGAIN/NODEV/TIMEOUT/FULL/BUSY 全 op 一致（BUSY =
        // 资源占用 EBUSY，不与未知码的诚实 EIO 同码）。
        for op in [SockOp::Connect, SockOp::Listen, SockOp::Accept, SockOp::Send, SockOp::Recv, SockOp::Close] {
            assert_eq!(sock_rpc_errno(op, ndp::ST_OK), 0);
            assert_eq!(sock_rpc_errno(op, ndp::ST_EAGAIN), EAGAIN);
            assert_eq!(sock_rpc_errno(op, ndp::ST_NODEV), ENODEV);
            assert_eq!(sock_rpc_errno(op, ndp::ST_TIMEOUT), ETIMEDOUT);
            assert_eq!(sock_rpc_errno(op, ndp::ST_FULL), EADDRINUSE);
            assert_eq!(sock_rpc_errno(op, ndp::ST_BUSY), EBUSY);
            assert_eq!(sock_rpc_errno(op, 0x7F), EIO, "未知码诚实 EIO");
        }
        // 分岔档：NOSESSION（accept=EINVAL 其余 EPIPE）与 BAD
        //（listen=EADDRINUSE、send=EPIPE、其余 EIO）。
        for (op, nosess, bad) in [
            (SockOp::Connect, EPIPE, EIO),
            (SockOp::Listen, EPIPE, EADDRINUSE),
            (SockOp::Accept, EINVAL, EIO),
            (SockOp::Send, EPIPE, EPIPE),
            (SockOp::Recv, EPIPE, EIO),
            (SockOp::Close, EPIPE, EIO),
        ] {
            assert_eq!(sock_rpc_errno(op, ndp::ST_NOSESSION), nosess, "{:?}", op);
            assert_eq!(sock_rpc_errno(op, ndp::ST_BAD), bad, "{:?}", op);
        }
    }

    #[test]
    fn sock_capacity_matches_netd() {
        // const 断言的运行时镜像（失败信息更可读）。
        assert_eq!(SOCK_FD_MAX, ndp::TCP_SESSIONS_MAX as usize);
    }

    // —— DNS 名字预检 + 错码映射（A4-2）——

    #[test]
    fn dns_name_ok_boundary() {
        // 合法形：LDH 域 + 点分（大小写均收——DNS 大小写不敏感）。
        assert!(dns_name_ok(b"localhost"));
        assert!(dns_name_ok(b"a.b.c.d.example.com"));
        assert!(dns_name_ok(b"LocalHost"));
        assert!(dns_name_ok(b"x-y.z-w"));
        assert!(dns_name_ok(b"a")); // 单字符——字符集面合法（语义留给服务端）
        // 空名 = 拒（encode_request 同面——预检先于 RPC 零发包）。
        assert!(!dns_name_ok(b""));
        // 越帽 = 恒拒（协议 NAME_MAX=64 单源——65B 全 'a' 恒拒）。
        assert!(!dns_name_ok(&[b'a'; ndp::NAME_MAX + 1]));
        assert!(dns_name_ok(&[b'a'; ndp::NAME_MAX])); // 恰帽收
        // 非法字符：下划线（v1 无 _ 特赦）、空格、斜杠、冒号、非 ASCII。
        assert!(!dns_name_ok(b"my_host"));
        assert!(!dns_name_ok(b"a b"));
        assert!(!dns_name_ok(b"a/b"));
        assert!(!dns_name_ok(b"a:b"));
        assert!(!dns_name_ok(b"a\x80b"));
        // 边界字符逐一切面：'-' 与 '.' 合法、'.' 首尾字符集面不拒
        //（「.」/「a..b」语义合法性归服务端/解析器——预检只管字符集与长度）。
        assert!(dns_name_ok(b"-"));
        assert!(dns_name_ok(b"."));
    }

    #[test]
    fn dns_rpc_eai_table() {
        // netdproto DNS 应答域全表（「映射臂先宣后现」——三值全接线）。
        assert_eq!(dns_rpc_eai(ndp::ST_OK), 0);
        assert_eq!(dns_rpc_eai(ndp::ST_TIMEOUT), EAI_AGAIN);
        assert_eq!(dns_rpc_eai(ndp::ST_BAD), EAI_NONAME);
        // 域外防御面（经 parse_reply 烘焙线结构性不可达——同值拒绝）。
        assert_eq!(dns_rpc_eai(0x7F), EAI_NONAME);
        assert_eq!(dns_rpc_eai(ndp::ST_BUSY), EAI_NONAME, "DNS 面无会话语义");
        // 数值面锚（musl 同值：EAI_NONAME=-2 / EAI_AGAIN=-3）。
        assert_eq!(EAI_NONAME, -2);
        assert_eq!(EAI_AGAIN, -3);
    }

    #[test]
    fn dns_cap_ordering() {
        // 服务帽镜像锚：vnet DNS_CAP_NS 同值 20s（镜像漂移即此处红）。
        assert_eq!(DNS_SVC_CAP_NS, 20_000_000_000);
        // client 帽锚：25s = 服务帽 + 5s 余量（CAP_SLOW 「服务帽 + 余量」同款）。
        assert_eq!(DNS_CLIENT_CAP_NS, DNS_SVC_CAP_NS + 5_000_000_000);
        // 「服务帽 < client 帽」纪律（A-8c）：ST_TIMEOUT 应答必先于 client 超时抵达。
        assert!(dns_cap_covers_svc(DNS_CLIENT_CAP_NS));
        // 旧债形钉死：10s client 帽（CAP_FAST 同值）< 20s 服务帽——此前
        // dns_query 用此帽把服务端 10-20s 间完成的查询判死为链断 EAI_NONAME。
        assert!(!dns_cap_covers_svc(10_000_000_000));
        // 恰等 = 拒（同刻赛跑面）；+1ns = 过（严格大于语义）。
        assert!(!dns_cap_covers_svc(DNS_SVC_CAP_NS));
        assert!(dns_cap_covers_svc(DNS_SVC_CAP_NS + 1));
        // 退化面：零帽/帽溢出回卷形（u64::MAX 不小于服务帽——纯判不 panic）。
        assert!(!dns_cap_covers_svc(0));
        assert!(dns_cap_covers_svc(u64::MAX));
    }

    // —— epoll 表（A4-1）——

    /// ctl 桩：ADD 合法面（EPOLLIN|EPOLLOUT，socket 段内 target）。
    fn ectl_add(
        t: &mut EpollTable,
        epfd: i32,
        target: i32,
        events: u32,
    ) -> Result<(), EpollCtlErr> {
        t.ctl(epfd, EPOLL_CTL_ADD, target, events, target as u64)
    }

    #[test]
    fn epoll_alloc_lowest_first_and_reuse() {
        let mut t = EpollTable::new();
        assert_eq!(t.alloc(), Some(23));
        assert_eq!(t.alloc(), Some(24));
        assert!(t.free(23));
        // POSIX 最低空位：23 先于 25 回填。
        assert_eq!(t.alloc(), Some(23));
        for fd in 25..=26 {
            assert_eq!(t.alloc(), Some(fd));
        }
        // 满表 = EMFILE 面（4 槽 23..=26）。
        assert_eq!(t.alloc(), None);
        assert!(t.free(26));
        assert_eq!(t.alloc(), Some(26));
    }

    #[test]
    fn epoll_ctl_add_mod_del_happy() {
        let mut t = EpollTable::new();
        let ep = t.alloc().unwrap();
        // ADD：interest 首空位安装，data 透传原样入表。
        assert!(ectl_add(&mut t, ep, 15, EPOLLIN).is_ok());
        assert!(ectl_add(&mut t, ep, 17, EPOLLOUT | EPOLLERR).is_ok());
        let snap = t.snapshot(ep).unwrap();
        assert_eq!(
            snap[0],
            Some(EpollItem { fd: 15, events: EPOLLIN, data: 15 })
        );
        assert_eq!(
            snap[1],
            Some(EpollItem {
                fd: 17,
                events: EPOLLOUT | EPOLLERR,
                data: 17
            })
        );
        assert_eq!(snap[2..], [None; EPOLL_ITEMS_MAX - 2]);
        // MOD：换掩码 + 换 data（槽位不动——顺序稳定）。
        assert!(t
            .ctl(ep, EPOLL_CTL_MOD, 15, EPOLLHUP, 0xdead_beef)
            .is_ok());
        let snap2 = t.snapshot(ep).unwrap();
        assert_eq!(
            snap2[0],
            Some(EpollItem { fd: 15, events: EPOLLHUP, data: 0xdead_beef })
        );
        // DEL：挖洞不压缩（后续项槽位不动——顺序稳定可测）。
        assert!(t.ctl(ep, EPOLL_CTL_DEL, 15, 0, 0).is_ok());
        let snap3 = t.snapshot(ep).unwrap();
        assert_eq!(snap3[0], None);
        assert_eq!(snap3[1], snap2[1]);
    }

    #[test]
    fn epoll_ctl_rejection_surface() {
        let mut t = EpollTable::new();
        let ep = t.alloc().unwrap();
        // BadFd：epfd 未安装（空槽）/段外/负值。
        assert_eq!(ectl_add(&mut t, 24, 15, EPOLLIN), Err(EpollCtlErr::BadFd));
        assert_eq!(ectl_add(&mut t, 22, 15, EPOLLIN), Err(EpollCtlErr::BadFd));
        assert_eq!(ectl_add(&mut t, 27, 15, EPOLLIN), Err(EpollCtlErr::BadFd));
        // OpBad：op 值域外。
        assert_eq!(
            t.ctl(ep, 0, 15, EPOLLIN, 0),
            Err(EpollCtlErr::OpBad)
        );
        assert_eq!(
            t.ctl(ep, 4, 15, EPOLLIN, 0),
            Err(EpollCtlErr::OpBad)
        );
        // NotSock：target 非 socket 段（console/fs/别名/epoll 段自身）。
        for bad in [0, 2, 3, 10, 14, 22 + 1, 26, 99, -1] {
            assert_eq!(
                ectl_add(&mut t, ep, bad, EPOLLIN),
                Err(EpollCtlErr::NotSock),
                "target={}",
                bad
            );
        }
        // Mask：白名单外（EPOLLET 高位/POLLPRI/POLLNVAL 位）。
        for bad_mask in [
            1u32 << 31,          // EPOLLET
            0x002,               // EPOLLPRI（= POLLPRI 位）
            0x020,               // EPOLLNVAL 位域（非白名单）
            EPOLLIN | 0x040,     // 白名单内混非法位
        ] {
            assert_eq!(
                ectl_add(&mut t, ep, 15, bad_mask),
                Err(EpollCtlErr::Mask),
                "mask={:#x}",
                bad_mask
            );
        }
        // Exists：重复 ADD 同一 target。
        assert!(ectl_add(&mut t, ep, 15, EPOLLIN).is_ok());
        assert_eq!(
            ectl_add(&mut t, ep, 15, EPOLLOUT),
            Err(EpollCtlErr::Exists)
        );
        // Noent：MOD/DEL 未注册 target。
        assert_eq!(
            t.ctl(ep, EPOLL_CTL_MOD, 16, EPOLLIN, 0),
            Err(EpollCtlErr::Noent)
        );
        assert_eq!(
            t.ctl(ep, EPOLL_CTL_DEL, 16, 0, 0),
            Err(EpollCtlErr::Noent)
        );
        // 两实例各注册同一 target 合法（epoll 语义 per-instance）。
        let ep2 = t.alloc().unwrap();
        assert!(ectl_add(&mut t, ep2, 15, EPOLLOUT).is_ok());
    }

    #[test]
    fn epoll_ctl_capacity_invariant() {
        // 容量同源不变量的运行时镜像：socket 段全部 distinct target 注
        // 册恰好填满——后续段内 ADD 恒 Exists（帽满的**可达**形态；
        // ENOSPC 结构性不可达——见 EPOLL_ITEMS_MAX 注）。
        let mut t = EpollTable::new();
        let ep = t.alloc().unwrap();
        for fd in SOCK_FD_BASE..SOCK_FD_BASE + SOCK_FD_MAX as i32 {
            assert!(ectl_add(&mut t, ep, fd, EPOLLIN).is_ok(), "fd={}", fd);
        }
        assert_eq!(
            ectl_add(&mut t, ep, 15, EPOLLIN),
            Err(EpollCtlErr::Exists)
        );
        // 挖洞回填：DEL 后新 ADD 复用空位。
        assert!(t.ctl(ep, EPOLL_CTL_DEL, 17, 0, 0).is_ok());
        assert!(ectl_add(&mut t, ep, 17, EPOLLOUT).is_ok());
        // errno 优先序镜像：BadFd 先于 OpBad/NotSock/Mask（全错参时）。
        assert_eq!(t.ctl(24, 0, 0, 0xdead, 0), Err(EpollCtlErr::BadFd));
    }

    #[test]
    fn epoll_snapshot_free_semantics() {
        let mut t = EpollTable::new();
        // 空槽/段外 snapshot → None。
        assert_eq!(t.snapshot(24), None);
        assert_eq!(t.snapshot(22), None);
        assert_eq!(t.snapshot(27), None);
        let ep = t.alloc().unwrap();
        assert!(ectl_add(&mut t, ep, 15, EPOLLIN | EPOLLOUT).is_ok());
        // 快照 = 值拷贝：取后改表，副本不动。
        let snap = t.snapshot(ep).unwrap();
        assert!(t.ctl(ep, EPOLL_CTL_DEL, 15, 0, 0).is_ok());
        assert_eq!(
            snap[0],
            Some(EpollItem {
                fd: 15,
                events: EPOLLIN | EPOLLOUT,
                data: 15
            })
        );
        // free：释槽后 snapshot → None；重复 free false；未安装槽 false。
        assert!(t.free(ep));
        assert_eq!(t.snapshot(ep), None);
        assert!(!t.free(ep));
        assert!(!t.free(26));
    }
}

// —— errno 值域镜像锚（host 执法锚；P1-d）——
//
// 对照 Linux 通用 errno 值域（musl 同）——swift-os 坑二回归锚，调研 25 号（原 13）
// （research/25-2026新OS四家轨迹与踩坑.md §2 坑二：内核返回 EADDRINUSE=98
// 而目标 newlib 头定义 112，nginx -t 拒掉合法配置）。abi-check 只对拍
// syscall 号位、不对拍 errno 值域——本锚补该盲区。
//
// 执法链：本 crate 上述 errno 立值 ←（berry-libc/src/net.rs「errno 单源
// 对拍」const assert 钉死）→ berry-libc lib.rs 值域单源——本锚跑绿即
// 对拍面内单源值域与 Linux 通用值域对齐的物理证明。EPERM/ENOENT/ENOTSUP
// 等超对拍面值的正牌探针在 berry-libc lib.rs `errno_probe`（该 crate
// 结构性不可 host test——crt0 ELF-only asm + libc 同名符号插入——仅
// `cargo check --tests` 编译验证）。
//
// 镜像面钉板（w7c）：镜像多少钉多少——errno 8 项全钉（EADDRINUSE 断差
// #[ignore] 报差另测）+ EAI 2 项；不扩镜像面（超集值归 berry-libc 探针）。
#[cfg(test)]
mod errno_probe {
    use super::*;

    /// 镜像七档：Linux 通用值域（asm-generic；musl 同）。
    #[test]
    fn errno_mirror_matches_linux_generic() {
        assert_eq!(EIO, 5);
        assert_eq!(ENODEV, 19);
        assert_eq!(EAGAIN, 11);
        assert_eq!(EINVAL, 22);
        assert_eq!(EPIPE, 32);
        assert_eq!(ETIMEDOUT, 110);
        assert_eq!(EBUSY, 16);
    }

    /// 断差报差（w7c，不改语义待裁）：本 crate 镜像立值 112（经 net.rs
    /// const assert 与 berry-libc 单源钉死、两侧同步），Linux 通用值域
    /// = 98——kernel uapi asm-generic/errno.h 实文 EADDRINUSE=98、
    /// EHOSTDOWN=112，musl arch/generic/bits/errno.h（aarch64 用）同。
    /// 三审翻案（2026-11-08，wave7 全量钉板三源核实）：asm-generic 与
    /// musl aarch64 的 EADDRINUSE = 98（112 是 EHOSTDOWN/newlib 值域）——
    /// 立值已随 berry-libc 决策链翻回 98，镜像锚转为活断言（决策链全文
    /// 见 berry-libc EADDRINUSE 裁注）。
    #[test]
    fn eaddrinuse_mirror_matches_linux_generic() {
        assert_eq!(EADDRINUSE, 98);
    }

    /// EAI 镜像两档（getaddrinfo 直接返回码，非 errno；musl netdb.h
    /// 同值）——本 crate 镜像面即两项（EAI_FAMILY 等 libc 侧断差归
    /// berry-libc 探针），镜像多少钉多少。
    #[test]
    fn eai_mirror_matches_musl() {
        assert_eq!(EAI_NONAME, -2);
        assert_eq!(EAI_AGAIN, -3);
    }
}

// —— netd 端点登记状态机钉板（私有应答通道 1b）：libc 把 AttachFsm 放在
// 进程级 AtomicU32 里、按事件推进——全转移表、两条上限的计数语义、压形
// 往返与「入 Shared 恰带一条诊断」不变量在此钉死；libc 侧零逻辑。——
#[cfg(test)]
mod attach_tests {
    use super::*;

    const ALL: [AttachEvent; 8] = [
        AttachEvent::Start,
        AttachEvent::ReplyOk,
        AttachEvent::ReplyBad,
        AttachEvent::RegTimeout,
        AttachEvent::SetupFail,
        AttachEvent::RpcTimeout,
        AttachEvent::RpcOk,
        AttachEvent::SyncSeen,
    ];

    fn unregistered() -> AttachFsm {
        AttachFsm::new()
    }

    fn pending() -> AttachFsm {
        unregistered().step(AttachEvent::Start).0
    }

    fn private() -> AttachFsm {
        pending().step(AttachEvent::ReplyOk).0
    }

    fn shared() -> AttachFsm {
        pending().step(AttachEvent::ReplyBad).0
    }

    /// 事件序列推进，返回（终态，全部诊断）。
    fn walk(mut f: AttachFsm, evs: &[AttachEvent]) -> (AttachFsm, Vec<AttachDiag>) {
        let mut diags = Vec::new();
        for &ev in evs {
            let (n, d) = f.step(ev);
            f = n;
            diags.extend(d);
        }
        (f, diags)
    }

    #[test]
    fn attach_new_is_unregistered_zero_word() {
        let f = AttachFsm::new();
        assert_eq!(f.state(), AttachState::Unregistered);
        assert_eq!((f.setup_fails, f.rpc_timeouts), (0, 0));
        // 零初始化的静态量即初值（libc 侧 AtomicU32::new(0) 的依据）。
        assert_eq!(f.to_u32(), 0);
        assert_eq!(AttachFsm::from_u32(0), f);
        // 四个可达态两两不同、压形互异。
        let all = [unregistered(), pending(), private(), shared()];
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate() {
                assert_eq!(a == b, i == j, "states {i} vs {j}");
                assert_eq!(a.to_u32() == b.to_u32(), i == j);
            }
        }
    }

    /// 四态 × 八事件全表：有意义的转移逐格钉，其余组合原样返回、无诊断。
    #[test]
    fn attach_full_transition_table() {
        // Unregistered：仅 Start 有效。
        for ev in ALL {
            let (n, d) = unregistered().step(ev);
            let is_start = ev == AttachEvent::Start;
            assert_eq!(n.state(), if is_start { AttachState::Pending } else { AttachState::Unregistered }, "{ev:?}");
            assert_eq!(d, None, "{ev:?}");
            if !is_start {
                assert_eq!(n, unregistered(), "{ev:?}：无意义事件字不变");
            }
        }
        // Pending：四个登记事件有效；Start（重入）与 RPC 两事件（登记期间
        // 没有 RPC）无意义。
        for ev in ALL {
            let (n, d) = pending().step(ev);
            let want = match ev {
                AttachEvent::ReplyOk => (AttachState::Private, None),
                AttachEvent::ReplyBad => (AttachState::Shared, Some(AttachDiag::ReplyBad)),
                AttachEvent::RegTimeout => (AttachState::Shared, Some(AttachDiag::RegTimeout)),
                AttachEvent::SetupFail => (AttachState::Unregistered, None),
                _ => (AttachState::Pending, None),
            };
            assert_eq!(n.state(), want.0, "{ev:?}");
            assert_eq!(d, want.1, "{ev:?}");
            if matches!(
                ev,
                AttachEvent::Start | AttachEvent::RpcTimeout | AttachEvent::RpcOk | AttachEvent::SyncSeen
            ) {
                assert_eq!(n, pending(), "{ev:?}：无意义事件字不变");
            }
        }
        // Private：RpcTimeout 累计（首次不成回退）并欠下栅栏、RpcOk 清零；登记
        // 四事件、Start 与没欠时的 SyncSeen 无意义（已登记）。
        for ev in ALL {
            let (n, d) = private().step(ev);
            match ev {
                AttachEvent::RpcTimeout => {
                    assert_eq!(n.state(), AttachState::Private);
                    assert_eq!(n.rpc_timeouts, 1);
                    assert!(n.sync_owed(), "放弃即欠下一道栅栏");
                    assert_eq!(d, None);
                }
                AttachEvent::RpcOk => assert_eq!(n, private(), "零计数上的 RpcOk 字不变"),
                AttachEvent::SyncSeen => assert_eq!(n, private(), "没欠时清欠是空操作"),
                _ => assert_eq!(n, private(), "{ev:?}：无意义事件字不变"),
            }
            assert_eq!(d, None, "{ev:?}");
        }
        // Shared：终态——八个事件一律原样返回、无诊断（不重复打印）。
        for ev in ALL {
            let (n, d) = shared().step(ev);
            assert_eq!(n, shared(), "{ev:?}");
            assert_eq!(d, None, "{ev:?}");
        }
    }

    /// 建制失败累计：前两次留在 Unregistered 重试，第三次入 Shared 带诊断。
    #[test]
    fn attach_setup_fail_accumulates_to_shared() {
        let (f1, d1) = walk(unregistered(), &[AttachEvent::Start, AttachEvent::SetupFail]);
        assert_eq!(f1.state(), AttachState::Unregistered);
        assert_eq!(f1.setup_fails, 1);
        assert_eq!(d1, Vec::<AttachDiag>::new());
        let (f2, d2) = walk(f1, &[AttachEvent::Start, AttachEvent::SetupFail]);
        assert_eq!(f2.state(), AttachState::Unregistered);
        assert_eq!(f2.setup_fails, 2);
        assert_eq!(d2, Vec::<AttachDiag>::new());
        let (f3, d3) = walk(f2, &[AttachEvent::Start, AttachEvent::SetupFail]);
        assert_eq!(f3.state(), AttachState::Shared);
        assert_eq!(f3.setup_fails, ATTACH_SETUP_FAIL_MAX);
        assert_eq!(d3, [AttachDiag::SetupGiveUp]);
        assert_eq!(ATTACH_SETUP_FAIL_MAX, 3);
        // 入 Shared 后再怎么失败也不变（终态、不重复诊断）。
        let (f4, d4) = walk(f3, &[AttachEvent::Start, AttachEvent::SetupFail].repeat(4).as_slice());
        assert_eq!(f4, f3);
        assert_eq!(d4, Vec::<AttachDiag>::new());
    }

    /// 「累计」语义：建制失败计数跨重试（Start）保留，只有登记成功才清。
    #[test]
    fn attach_setup_fail_count_is_cumulative_across_retries() {
        // 两次失败 → 重试成功 → 计数清零；此后再失败从 1 起数。
        let (f, d) = walk(
            unregistered(),
            &[AttachEvent::Start, AttachEvent::SetupFail, AttachEvent::Start, AttachEvent::SetupFail],
        );
        assert_eq!(f.setup_fails, 2, "Start 不清建制失败计数");
        let (f, d2) = walk(f, &[AttachEvent::Start, AttachEvent::ReplyOk]);
        assert_eq!((f.state(), f.setup_fails, f.rpc_timeouts), (AttachState::Private, 0, 0));
        assert!(d.is_empty() && d2.is_empty());
        // 回退路径（帽到/被拒）入 Shared 不清计数也无可达影响（终态）。
        let (f, _) = walk(unregistered(), &[AttachEvent::Start, AttachEvent::SetupFail, AttachEvent::Start, AttachEvent::RegTimeout]);
        assert_eq!((f.state(), f.setup_fails), (AttachState::Shared, 1));
    }

    /// Private 下 RPC 连续放弃：两次仍 Private，第三次入 Shared 带诊断；
    /// 中途一次 RpcOk 即清零（「连续」而非「累计」）。
    #[test]
    fn attach_rpc_timeout_consecutive_and_rpc_ok_resets() {
        let (f1, d1) = walk(private(), &[AttachEvent::RpcTimeout]);
        assert_eq!((f1.state(), f1.rpc_timeouts), (AttachState::Private, 1));
        assert_eq!(d1, Vec::<AttachDiag>::new());
        let (f2, d2) = walk(f1, &[AttachEvent::RpcTimeout]);
        assert_eq!((f2.state(), f2.rpc_timeouts), (AttachState::Private, 2));
        assert_eq!(d2, Vec::<AttachDiag>::new());
        let (f3, d3) = walk(f2, &[AttachEvent::RpcTimeout]);
        assert_eq!(f3.state(), AttachState::Shared);
        assert_eq!(f3.rpc_timeouts, ATTACH_RPC_TIMEOUT_MAX);
        assert_eq!(d3, [AttachDiag::RpcTimeoutGiveUp]);
        assert_eq!(ATTACH_RPC_TIMEOUT_MAX, 3);
        // 连续语义：放弃、放弃、了结、放弃、放弃——仍在 Private（计数 2）。
        let (f, d) = walk(
            private(),
            &[
                AttachEvent::RpcTimeout,
                AttachEvent::RpcTimeout,
                AttachEvent::RpcOk,
                AttachEvent::RpcTimeout,
                AttachEvent::RpcTimeout,
            ],
        );
        assert_eq!((f.state(), f.rpc_timeouts), (AttachState::Private, 2));
        assert_eq!(d, Vec::<AttachDiag>::new());
        // 了结之后再放弃一次即第三次——入 Shared。
        let (f, d) = walk(f, &[AttachEvent::RpcTimeout]);
        assert_eq!(f.state(), AttachState::Shared);
        assert_eq!(d, [AttachDiag::RpcTimeoutGiveUp]);
    }

    /// Shared 是终态：任何事件序列都不出 Shared；Unregistered 只能经 Start
    /// 离开；Private 不回 Unregistered/Pending（态只向前）。
    #[test]
    fn attach_state_progression_is_forward_only() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64;
        let mut evs = Vec::new();
        for _ in 0..4096 {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            evs.push(ALL[((seed >> 33) % ALL.len() as u64) as usize]);
        }
        for start in [unregistered(), pending(), private(), shared()] {
            let mut f = start;
            for &ev in &evs {
                let (n, d) = f.step(ev);
                let legal = match f.state() {
                    AttachState::Shared => n.state() == AttachState::Shared && n == f && d.is_none(),
                    AttachState::Unregistered => {
                        matches!(n.state(), AttachState::Unregistered | AttachState::Pending)
                            && d.is_none()
                    }
                    AttachState::Pending => {
                        matches!(n.state(), AttachState::Pending | AttachState::Private | AttachState::Shared | AttachState::Unregistered)
                    }
                    AttachState::Private => {
                        matches!(n.state(), AttachState::Private | AttachState::Shared)
                    }
                };
                assert!(legal, "{:?} + {ev:?} → {:?}", f, n);
                // 入 Shared 恰带一条诊断，此外恒无（libc 据此打印回退行）。
                let entered_shared = f.state() != AttachState::Shared && n.state() == AttachState::Shared;
                assert_eq!(d.is_some(), entered_shared, "{:?} + {ev:?}", f);
                // 计数钉在各自上限内、欠账只在 Private 态为真、压形往返无损。
                assert!(n.setup_fails <= ATTACH_SETUP_FAIL_MAX, "{n:?}");
                assert!(n.rpc_timeouts <= ATTACH_RPC_TIMEOUT_MAX, "{n:?}");
                assert!(!n.sync_owed() || n.state() == AttachState::Private, "{n:?}");
                assert!(n.sync_owed() || !f.sync_owed() || n.state() != AttachState::Private || ev == AttachEvent::SyncSeen, "欠账只认栅栏应答与离开 Private：{f:?} + {ev:?} → {n:?}");
                assert_eq!(AttachFsm::from_u32(n.to_u32()), n);
                f = n;
            }
        }
    }

    /// 栅栏欠账：Private 下放弃即欠；欠着时再放弃位保持（要不要再发一道 SYNC
    /// 由 libc 按推进前的欠账判）；欠着时了结只清连续计数、不清欠账；见到栅栏
    /// 应答即清且其余不动；连续放弃入 Shared 时欠账随之作废。
    #[test]
    fn attach_sync_owed_lifecycle() {
        // 没欠时：清欠是空操作（字不变、无诊断）。
        let (n, d) = private().step(AttachEvent::SyncSeen);
        assert_eq!((n, d), (private(), None));
        // 放弃即欠。
        let (f1, _) = private().step(AttachEvent::RpcTimeout);
        assert!(f1.sync_owed());
        // 欠着时了结：连续计数清零，欠账不清——陈应答还在队里，与了结无关。
        let (f2, _) = f1.step(AttachEvent::RpcOk);
        assert_eq!((f2.rpc_timeouts, f2.sync_owed()), (0, true));
        // 再放弃：仍欠，计数回到 1。
        let (f3, _) = f2.step(AttachEvent::RpcTimeout);
        assert_eq!((f3.state(), f3.rpc_timeouts, f3.sync_owed()), (AttachState::Private, 1, true));
        // 见到栅栏应答：清欠，其余不动、无诊断。
        let (f4, d4) = f3.step(AttachEvent::SyncSeen);
        assert_eq!((f4.rpc_timeouts, f4.sync_owed(), d4), (1, false, None));
        // 连续三次放弃入 Shared：欠账随之作废。
        let (g, _) = walk(private(), &[AttachEvent::RpcTimeout, AttachEvent::RpcTimeout]);
        assert!(g.sync_owed());
        let (g, d) = walk(g, &[AttachEvent::RpcTimeout]);
        assert_eq!(
            (g.state(), g.sync_owed(), d),
            (AttachState::Shared, false, vec![AttachDiag::RpcTimeoutGiveUp])
        );
        assert_eq!(walk(g, &[AttachEvent::SyncSeen]).0, g);
    }

    /// 压形往返与坏字：任意 32 位字还原出一个合法状态机且推进不 panic；
    /// 态字节越域按 Unregistered（重走建制是唯一安全的恢复）。
    #[test]
    fn attach_u32_roundtrip_and_corrupt_word() {
        // 往返：全态 × 计数网格 × 欠账两位。非 Private 态的欠账位在压形里不认
        // （还原为无欠账）——Private 态才是无损往返。
        for s in 0u32..4 {
            for a in [0u8, 1, 2, 3, 255] {
                for b in [0u8, 1, 2, 3, 255] {
                    for o in [false, true] {
                        let state = AttachFsm::from_u32(s).state();
                        let f = AttachFsm { state, setup_fails: a, rpc_timeouts: b, sync_owed: o };
                        let back = AttachFsm::from_u32(f.to_u32());
                        if state == AttachState::Private {
                            assert_eq!(back, f);
                        } else {
                            assert_eq!(back, AttachFsm { state, setup_fails: a, rpc_timeouts: b, sync_owed: false });
                        }
                    }
                }
            }
        }
        // 分道布局钉死（libc 只经 to_u32/from_u32 读写，不解释位——但字的
        // 形状在此可见，免得日后无声改道）：欠账位是第四字节最低位。
        let f = AttachFsm { state: AttachState::Private, setup_fails: 2, rpc_timeouts: 1, sync_owed: false };
        assert_eq!(f.to_u32(), 0x00_01_02_02);
        let f = AttachFsm { sync_owed: true, ..f };
        assert_eq!(f.to_u32(), 0x01_01_02_02);
        // 坏字：态字节 4..=255 全按 Unregistered、计数截低字节、欠账位只在
        // Private 态认、推进不 panic。
        for raw in [0xFFFF_FFFFu32, 0xDEAD_BE04, 0x00FF_0303, 0x1234_0501, 0x0123_0502] {
            let f = AttachFsm::from_u32(raw);
            let want_state = if (raw & 0xFF) < 4 { AttachFsm::from_u32(raw & 0xFF).state() } else { AttachState::Unregistered };
            assert_eq!(f.state(), want_state, "{raw:#x}");
            assert_eq!(f.setup_fails, (raw >> 8) as u8);
            assert_eq!(f.rpc_timeouts, (raw >> 16) as u8);
            assert_eq!(f.sync_owed(), want_state == AttachState::Private && (raw >> 24) & 1 == 1, "{raw:#x}");
            for ev in ALL {
                let _ = f.step(ev);
            }
        }
        // 越域态字按 Unregistered 起步：Start 可把它带回正常轨道。
        let (f, d) = walk(AttachFsm::from_u32(0xFFFF_FFFF), &[AttachEvent::Start, AttachEvent::ReplyOk]);
        assert_eq!(f.state(), AttachState::Private);
        assert_eq!(d, Vec::<AttachDiag>::new());
        // 已在上限的残留计数：Private 态下一次放弃即回退（不溢出、不回绕）。
        let hot = AttachFsm { state: AttachState::Private, setup_fails: 255, rpc_timeouts: 255, sync_owed: false };
        let (n, d) = hot.step(AttachEvent::RpcTimeout);
        assert_eq!((n.state(), n.rpc_timeouts), (AttachState::Shared, 255));
        assert_eq!(d, Some(AttachDiag::RpcTimeoutGiveUp));
    }

    /// 帽值锚：登记帽 = libc CAP_SLOW_NS 同值、SYNC 栅栏帽 = libc
    /// CAP_FAST_NS 同值（镜像漂移即此处红——libc 侧另有 const assert）。
    #[test]
    fn attach_caps_pinned() {
        assert_eq!(ATTACH_REG_CAP_NS, 90_000_000_000);
        assert_eq!(ATTACH_SYNC_CAP_NS, 10_000_000_000);
        assert_eq!(ATTACH_SETUP_FAIL_MAX, 3);
        assert_eq!(ATTACH_RPC_TIMEOUT_MAX, 3);
    }

    #[test]
    fn appdata_scoped_path_enforces_sandbox_boundary() {
        let mut buf = [0u8; PATH_MAX];
        let n = appdata_scoped_path(b"APPDEMO", b"", &mut buf).unwrap();
        assert_eq!(&buf[..n], b"/DATA/APPDEMO");

        let n2 = appdata_scoped_path(b"APPDEMO", b"prefs/state.toml", &mut buf).unwrap();
        assert_eq!(&buf[..n2], b"/DATA/APPDEMO/prefs/state.toml");

        for bad_id in [&b""[..], b"../ETC", b".hidden", b"a/b"] {
            assert_eq!(appdata_scoped_path(bad_id, b"ok", &mut buf), None);
        }
        for bad_rel in [
            &b"/etc/passwd"[..],
            b"../other",
            b"a/../b",
            b"./x",
            b"a//b",
            b"a/",
            b"a\\b",
            b"C:foo",
            b"a\0b",
        ] {
            assert_eq!(appdata_scoped_path(b"APPDEMO", bad_rel, &mut buf), None);
        }
    }
    /// 拼出来的路径下游一定解析得动、且落在沙箱根之内：`appdata_scoped_path` 回 `Some` 的每一条，
    /// 交给本 crate 的 `resolve_path`（绝对路径、cwd 无关）都须成功，wire 形恰是
    /// `DATA\0<APP_ID>[\0<rel>]`。段字符集不对（空格、星号、控制字节）或段数超帽的 `rel` 须在
    /// 拼装器这里就拒——不能先回 `Some`，让调用方带着它走到 PUT 才吃 EINVAL。
    #[test]
    fn every_scoped_path_the_builder_accepts_resolves_inside_the_sandbox_root() {
        /// 走一遍：拼装 → 用户空间路径形 → resolve_path → wire 形。回拼出来的长度。
        fn check(app: &[u8], rel: &[u8], buf: &mut [u8; PATH_MAX], wire: &mut [u8; PATH_MAX]) -> Option<usize> {
            let n = appdata_scoped_path(app, rel, buf)?;
            let want = if rel.is_empty() {
                format!("/DATA/{}", String::from_utf8_lossy(app))
            } else {
                format!("/DATA/{}/{}", String::from_utf8_lossy(app), String::from_utf8_lossy(rel))
            };
            assert_eq!(String::from_utf8_lossy(&buf[..n]), want, "用户空间路径形");
            let m = resolve_path(b"", &buf[..n], wire).expect("拼装器放行的路径下游解析不了");
            // wire 形：`DATA\0<APP_ID>` 再接 rel 的各段（NUL 分隔——rel 里的 `/` 换成 NUL）。
            let mut want_wire = vec![b'D', b'A', b'T', b'A', 0];
            want_wire.extend_from_slice(app);
            if !rel.is_empty() {
                for seg in rel.split(|&c| c == b'/') {
                    want_wire.push(0);
                    want_wire.extend_from_slice(seg);
                }
            }
            assert_eq!(&wire[..m], &want_wire[..], "wire 形：逃不出沙箱根");
            Some(n)
        }
        let mut buf = [0u8; PATH_MAX];
        let mut wire = [0u8; PATH_MAX];
        // 放行的：空 rel（沙箱根）、各段形态、六段（连 DATA 与应用号恰到深度帽 8）。
        for rel in [&b""[..], b"a", b"prefs/state.toml", b"A.B-C_D/e.f", b"a/b/c/d/e/f", b"_h/.dot/x", b"2026.rec"] {
            assert!(check(b"APPDEMO", rel, &mut buf, &mut wire).is_some(), "{rel:?}");
        }
        // 当场拒的：段字符集（空格 / 星号 / 控制字节）、段数超帽（七段 = 连前缀九段）。
        for rel in [&b"a b"[..], b"a*b", b"a\x01b", b"\x7f", b"a/b/c/d/e/f/g"] {
            assert_eq!(appdata_scoped_path(b"APPDEMO", rel, &mut buf), None, "{rel:?}");
        }
        // 随机 rel：放行的一律解析得动、落在沙箱根之内（拒的不问理由——文档列的那几种）。
        // 生成器：64 位 LCG；每个字节八成取自合规字符集（含分隔符 `/`）、两成取自违规字符
        // （空格、星号、反斜杠、冒号、NUL、控制字节）。
        let mut rng = 0x9E37_79B9_7F4A_7C15u64;
        let good: &[u8] = b"abAB01._-/";
        let bad: &[u8] = b" *\\:\0\x01\x7f";
        let (mut accepted, mut rejected) = (0usize, 0usize);
        let mut next = move || {
            rng = rng.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            rng >> 33
        };
        for _ in 0..40_000 {
            let len = (next() % 15) as usize;
            let mut rel = Vec::with_capacity(len);
            for _ in 0..len {
                let pick = next() as usize;
                rel.push(if pick % 5 == 4 { bad[pick % bad.len()] } else { good[pick % good.len()] });
            }
            if check(b"APP.x", &rel, &mut buf, &mut wire).is_some() {
                accepted += 1;
            } else {
                rejected += 1;
            }
        }
        assert!(accepted > 2_000 && rejected > 2_000, "样本分布：{accepted} 放行 / {rejected} 拒");
    }
}
