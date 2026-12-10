//! fs —— fd 3+ 文件面真实现（C-1 刀 2，合约 `docs/VM里程碑设计草案-v1.0.md` §C-1）
//!
//! 原料 = 刀 1 berry-fsclient（会话机 + 纯函数面），本模块只做**组装**：
//! fd 表静态化、CStr→wire 解析、errno 映射、musl 结构布局。fd 0/1/2 =
//! console/stdin（`io.rs` 现路径一字不动——R6）；fd≥3 = fs-backed。
//! C-2 刀 2：+ `statfs`（卷级真值——OP_STATFS RPC 应答整形进 libc statfs
//! 布局，df/du 面；无路径参，v1 单 FAT 卷）。
//! 2026-11-29 分页刀：`opendir` 逐页取齐**整个目录**落堆（此前一页 200
//! 字节、第 18 项之后看不见），dirent 的 `d_type` 按 READDIR 页内的类型
//! 给 `DT_DIR` / `DT_REG`——bsh ls、tab 补全、find、uu ls/du 一并受益。
//!
//! 两裁决（随五刀拆解单批准）：
//! 1. **fd 表 = 客户端游标**：read→`GET(path,off)`、write→`PUT(path,off)`
//!    ——协议零新增、fsmgr 零改动（服务端无会话）。
//! 2. **写通道 commit 点 = close**：写 fd 走 PUT 累积 staging，`close()` 发
//!    `TRUNC(offset)` 提交（两层实证：fstree trunc = create-or-resize 且
//!    size=0 兼 create；FAT stage_trunc 未 staged 且盘上无此名 = 建空文件）
//!    ——bsh `>` 两段式同款。
//!
//! 无 fs gift（`fs_h()==0`，hexyl 类 spawn 不带 gift[3]）的进程：一切文件
//! op 优雅降级 **ENOENT**——与刀前 ENOENT 桩同 errno 同 strerror，行为
//! 零漂移（NoFs→ENOENT 专为这条选的值）。
//!
//! 读通道 read-ahead（RA）：`GET` 无长度域（服务端恒返 ≤CHUNK 一片），小
//! read（std `read_to_string` 的 16B 探针）若直丢尾段 = 偏移跳空。单 RA
//! 静态缓冲（`RA_FD` 持有者）+ 三个失效点（fd 切换 / lseek / 同 fd write）
//! ——单线程根基，`static mut` 直写合法（lib.rs ABI 口径）。
//!
//! ## v1 诚实缺口（文档化，v2 再议；与刀 1 crate 头注同源）
//!
//! - 写打开一律截断语义（close 时 TRUNC(游标)，无 O_APPEND/不截断打开）；
//!   lseek 越 `FILE_SIZE_MAX` 拒 EINVAL（协议 off 域帽）。
//! - O_CREAT 的存在性/父目录错误**推迟到 close-commit** 才暴露（open 先
//!   行成功）——创建延后是裁决 2 的代价，POSIX 语义（open 时报 ENOENT）
//!   随 v2。
//! - SEEK_END 基准：只读 fd 走 STAT size；**可写 fd 用自身游标**（对未
//!   commit 的 FAT staging，盘上 STAT 是旧值——游标才是本 fd 的真视景）。
//! - `openat`/`unlinkat`/`mkdirat`/`fstatat` 忽略 dirfd（恒按 AT_FDCWD
//!   语义——std 的 `*at` 调用面全走 AT_FDCWD，真 dirfd 语义随 v2）。
//! - 沙箱内无并发写者（单 client 串行 RPC 会话）：无 POSIX 级竞态面。

use core::ptr;

use berry_fsclient::{
    commit, dirent_next, get_chunk, put_chunk, resolve_path, render_cwd, seek_offset, st_mode_of,
    readdir_each as rpc_readdir_each, stat as rpc_stat, statfs as rpc_statfs, mkdir as rpc_mkdir,
    unlink as rpc_unlink, FdEntry, FdTable, CHUNK, NAME_MAX, PATH_DEPTH_MAX, PATH_MAX, RPC_BUF,
    SEEK_END, TYPE_DIR, FsErr,
};

use crate::{c_char, c_int, c_void, off_t, size_t, ssize_t};

// —— open flags（Linux/musl 通用值；v1 消费面 = 访问位 + O_CREAT/O_EXCL）——

pub const O_RDONLY: c_int = 0;
pub const O_WRONLY: c_int = 1;
pub const O_RDWR: c_int = 2;
pub const O_CREAT: c_int = 0o100;
pub const O_EXCL: c_int = 0o200;
pub const O_TRUNC: c_int = 0o1000;
/// fd 旗位（非 open-only）：fcntl F_GETFL/F_SETFL 面——A3-1 起 socket fd
/// 消费（net.rs 旗投影）；open 路径 v1 忽略此位（fs 无非阻塞面）。
pub const O_NONBLOCK: c_int = 0o4000;

/// `*at` 族的「相对 cwd」哨兵（std 的调用面恒传它）。
pub const AT_FDCWD: c_int = -100;

/// dirent d_type：未知。自 2026-11-29 分页刀起 READDIR 页内每名带类型，
/// 本 libc 的 readdir 不再产这个值（留作常量面——musl 值域）。
pub const DT_UNKNOWN: u8 = 0;
/// dirent d_type：目录（musl / Linux 通用值）。
pub const DT_DIR: u8 = 4;
/// dirent d_type：普通文件（musl / Linux 通用值）。
pub const DT_REG: u8 = 8;

/// opendir 的目录 blob 帽（子名 NUL 连接的字节数）：构造上界之内留大
/// 余量——FAT 目录 ≤ 16 簇 × 64 项、8.3 显示名 ≤ 12 字节（约 13.3 KiB），
/// RAM 目录 ≤ 26 项。到帽即停止续页，只交帽内已取到的项（v1 几何下到
/// 不了；堆的硬顶另有 malloc 失败面）。
pub const DIR_BLOB_MAX: usize = 16 * 1024;

// —— 静态态（单线程：static mut 直写，lib.rs ABI 口径）——

/// pub(crate)：io.rs console 别名面借只读视图（别名 alloc 跳 FDT 在册位
/// ——共段双侧互让防线的此侧入口；单线程 static mut 口径同全 crate）。
pub(crate) static mut FDT: FdTable = FdTable::new();
static mut CWD: [u8; PATH_MAX] = [0; PATH_MAX];
static mut CWD_LEN: usize = 0; // 根 = 空 wire
// 读 read-ahead：RA_BUF 兼 RPC 缓冲（get_chunk 把数据前移到 [0..len]，
// 恰是 RA 存区——零二次拷贝）。
static mut RA_FD: c_int = -1;
static mut RA_BUF: [u8; RPC_BUF] = [0; RPC_BUF];
static mut RA_LEN: usize = 0;
static mut RA_OFF: usize = 0;
/// stat 的假 inode 序号（从 1 起——0 在部分调用方语义里 = 已删项）。
static mut INO_SEQ: u64 = 0;

unsafe fn cwd_wire() -> &'static [u8] {
    // SAFETY: 只读；写点仅 chdir（本模块）。
    unsafe { &CWD[..CWD_LEN] }
}

unsafe fn ra_drop(fd: c_int) {
    if unsafe { RA_FD } == fd {
        unsafe { RA_FD = -1 };
    }
}

/// FsErr → errno（协议面错误与 errno 是两层——映射归 libc，刀 1 注）。
/// NoFs→ENOENT 是**行为零漂移**锚点：无 fs gift 的程序在刀前桩/刀后真
/// 实现下看到同 errno 同 strerror。
/// pub(crate)（A7-3 起）：mmap.rs 文件档 staging 的 RPC 错误映射复用
/// 本表（单一事实源，不另立映射）。
pub(crate) fn errno_of(e: FsErr) -> c_int {
    match e {
        FsErr::NoFs => crate::ENOENT,
        FsErr::Noent => crate::ENOENT,
        FsErr::Full => crate::ENOSPC,
        FsErr::Bad => crate::EINVAL,
        FsErr::Exists => crate::EEXIST,
        FsErr::NotEmpty => crate::ENOTEMPTY,
        FsErr::Busy => crate::EAGAIN, // 写事务到帽也没轮到（资源暂时不可用）
        FsErr::Conflict => crate::ESTALE, // 续写撞车：手里这份文件状态已过期（别人重写过）
        FsErr::Rpc => crate::EIO,
    }
}

/// mmap 文件档的 fd 预检探针（A7-3）：fd 表快照外带——`FdEntry` 是
/// `Copy`，整值带出（零借用生命周期面）；fd<3 console 段/表查无 →
/// `None`（调用方译 EBADF）。只读快照——mmap 不消费/不动 fd 游标
/// （staging 直 RPC `get_chunk`，不经 RA 缓冲，fd 状态零扰动）。
pub(crate) fn mmap_fd_probe(fd: crate::c_int) -> Option<FdEntry> {
    if fd < 3 {
        return None; // console/stdin 段（fd 0/1/2 非文件面）
    }
    // SAFETY: 只读快照（FDT 写点在 open/close 族——mmap 预检无写）。
    unsafe { FDT.get(fd).copied() }
}

/// resolve_path 拒因分类（只选 errno，不重复执法——resolve_path 仍是
/// 权威）：长度/深度面 ENAMETOOLONG、其余（字符集/空段）EINVAL。
fn resolve_errno(user: &[u8]) -> c_int {
    let rest = if user.first() == Some(&b'/') {
        &user[1..]
    } else {
        user
    };
    let (mut segs, mut total) = (0usize, 0usize);
    for seg in rest.split(|&c| c == b'/') {
        segs += 1;
        if seg.len() > NAME_MAX {
            return crate::ENAMETOOLONG;
        }
        total += seg.len() + 1; // +分隔符
    }
    if segs > PATH_DEPTH_MAX || total > PATH_MAX + 1 {
        return crate::ENAMETOOLONG;
    }
    crate::EINVAL
}

/// CStr 路径 → wire（NUL 分段）解析到 out；Err = errno 已分类。
unsafe fn resolve_to(path: *const c_char, out: &mut [u8; PATH_MAX]) -> Result<usize, c_int> {
    if path.is_null() {
        return Err(crate::EFAULT);
    }
    // SAFETY: CStr 契约——首 NUL 前是路径（内嵌 NUL 天然截断）。
    let user = unsafe { core::slice::from_raw_parts(path as *const u8, crate::strmem::strlen(path)) };
    match resolve_path(unsafe { cwd_wire() }, user, out) {
        Some(l) => Ok(l),
        None => Err(resolve_errno(user)),
    }
}

// —— musl aarch64 结构布局（消费面 = Rust std；字段偏移即 ABI）——

/// `struct stat`（musl aarch64 **asm-generic** 布局：128B，st_mode@16 /
/// st_nlink@20 / st_rdev@32 / st_size@48 / st_blocks@64——libc crate
/// aarch64_musl stat64 同源）。2026-10-25 C-2a 定案：旧定义误抄 x86_64-musl
/// 布局（st_nlink@16 u64 / st_mode@24）——std 在 +16 读 mode 读到的是我们
/// 写的 nlink=1，uu_ls 把真目录全判成非目录（ls 只打目录名本身）。两布局
/// 同为 128B 且 st_size 以降偏移恰好同位，故 size 类消费者一直绿灯、
/// mode 类首次消费者（uu_ls）才显形。
#[repr(C)]
pub struct Stat {
    pub st_dev: u64,        // @0
    pub st_ino: u64,        // @8
    pub st_mode: u32,       // @16
    pub st_nlink: u32,      // @20
    pub st_uid: u32,        // @24
    pub st_gid: u32,        // @28
    pub st_rdev: u64,       // @32
    pub __pad1: u64,        // @40
    pub st_size: i64,       // @48
    pub st_blksize: i32,    // @56（blksize_t=int；@60 __pad2 垫）
    pub __pad2: i32,        // @60
    pub st_blocks: i64,     // @64
    pub st_atime: i64,      // @72
    pub st_atime_nsec: i64, // @80
    pub st_mtime: i64,      // @88
    pub st_mtime_nsec: i64, // @96
    pub st_ctime: i64,      // @104
    pub st_ctime_nsec: i64, // @112
    pub __unused: [u32; 2], // @120
}

// 布局钉板（防再次漂移；musl aarch64 bits/alltypes.h 口径）——改字段序
// 而非数值 = 编译期炸响而非运行期静默错读。**全字段钉**（对抗审查实抓：
// 首版漏钉 st_dev/st_ino 与 atime/ctime nsec 对——同型相邻字段互换仍
// 静默过）：20 字段 + size 共 21 断言，相邻同型对（st_dev↔st_ino、
// st_atime↔st_mtime↔st_ctime 三兄弟、三个 nsec）全在钉板覆盖内。
const _: () = {
    assert!(core::mem::size_of::<Stat>() == 128);
    assert!(core::mem::offset_of!(Stat, st_dev) == 0);
    assert!(core::mem::offset_of!(Stat, st_ino) == 8);
    assert!(core::mem::offset_of!(Stat, st_mode) == 16);
    assert!(core::mem::offset_of!(Stat, st_nlink) == 20);
    assert!(core::mem::offset_of!(Stat, st_uid) == 24);
    assert!(core::mem::offset_of!(Stat, st_gid) == 28);
    assert!(core::mem::offset_of!(Stat, st_rdev) == 32);
    assert!(core::mem::offset_of!(Stat, __pad1) == 40);
    assert!(core::mem::offset_of!(Stat, st_size) == 48);
    assert!(core::mem::offset_of!(Stat, st_blksize) == 56);
    assert!(core::mem::offset_of!(Stat, __pad2) == 60);
    assert!(core::mem::offset_of!(Stat, st_blocks) == 64);
    assert!(core::mem::offset_of!(Stat, st_atime) == 72);
    assert!(core::mem::offset_of!(Stat, st_atime_nsec) == 80);
    assert!(core::mem::offset_of!(Stat, st_mtime) == 88);
    assert!(core::mem::offset_of!(Stat, st_mtime_nsec) == 96);
    assert!(core::mem::offset_of!(Stat, st_ctime) == 104);
    assert!(core::mem::offset_of!(Stat, st_ctime_nsec) == 112);
    assert!(core::mem::offset_of!(Stat, __unused) == 120);
};

/// `struct statfs`（**libc crate** aarch64-musl 口径：120B——f_spare 取
/// `[u64;4]`（32B）比 musl C 真身（`int[4]`、总 104B）大 16B；无碍：唯一
/// 读写者 uucore::fsext 经 libc crate 同一布局 zeroed+解引用，不与真 musl
/// 互操作）。2026-10-26 刀 2 探针（rustc const asserts 对真实 libc rlib
/// 编译钉死，数字实证非目测）；消费链 = uu_df 的容量/空闲列。同型相邻对
/// （f_blocks/f_bfree/f_bavail、f_files/f_ffree、f_namelen/f_frsize/
/// f_flags）全在钉板覆盖内——C-2a Stat「首版漏钉相邻对」教训的照抄面。
#[repr(C)]
pub struct Statfs {
    pub f_type: u64,      // @0
    pub f_bsize: u64,     // @8
    pub f_blocks: u64,    // @16
    pub f_bfree: u64,     // @24
    pub f_bavail: u64,    // @32
    pub f_files: u64,     // @40
    pub f_ffree: u64,     // @48
    pub f_fsid: [i32; 2], // @56（fsid_t = [c_int; 2]，8B）
    pub f_namelen: u64,   // @64
    pub f_frsize: u64,    // @72
    pub f_flags: u64,     // @80
    pub f_spare: [u64; 4], // @88
}

// 布局钉板（Stat 同款纪律）：12 字段 + size 共 13 断言。
const _: () = {
    assert!(core::mem::size_of::<Statfs>() == 120);
    assert!(core::mem::offset_of!(Statfs, f_type) == 0);
    assert!(core::mem::offset_of!(Statfs, f_bsize) == 8);
    assert!(core::mem::offset_of!(Statfs, f_blocks) == 16);
    assert!(core::mem::offset_of!(Statfs, f_bfree) == 24);
    assert!(core::mem::offset_of!(Statfs, f_bavail) == 32);
    assert!(core::mem::offset_of!(Statfs, f_files) == 40);
    assert!(core::mem::offset_of!(Statfs, f_ffree) == 48);
    assert!(core::mem::offset_of!(Statfs, f_fsid) == 56);
    assert!(core::mem::size_of::<[i32; 2]>() == 8);
    assert!(core::mem::offset_of!(Statfs, f_namelen) == 64);
    assert!(core::mem::offset_of!(Statfs, f_frsize) == 72);
    assert!(core::mem::offset_of!(Statfs, f_flags) == 80);
    assert!(core::mem::offset_of!(Statfs, f_spare) == 88);
};

/// `struct dirent`（musl aarch64：d_ino@0/d_off@8/d_reclen@16/d_type@18/
/// d_name@19，总 280B 对齐尾垫）。
#[repr(C)]
pub struct Dirent {
    pub d_ino: u64,
    pub d_off: i64,
    pub d_reclen: u16,
    pub d_type: u8,
    pub d_name: [u8; 256],
}

/// `DIR`（shim 私有形状——FILE 同款先例：全部消费者都经本 crate 的
/// opendir/readdir/closedir，不与真 musl 互操作）。opendir 把整个目录逐页
/// 取齐（READDIR 分页）落堆：子名 blob（NUL 连接，每名后跟一个 NUL）与
/// 类型字节数组（每名一字节，同序）；readdir 顺着 blob 逐名出 dirent。
#[repr(C)]
pub struct DIR {
    /// 子名 blob（堆；空目录时不分配）与其已用长 / 容量（字节数）。
    names: *mut u8,
    names_len: usize,
    names_cap: usize,
    /// 类型字节数组（堆；下标 = 名序）与其已用长（= 名数）/ 容量。
    ty: *mut u8,
    ty_len: usize,
    ty_cap: usize,
    /// blob 内的读游标（d_off 面）。
    pos: usize,
    ent: Dirent,
    /// 已出名数（d_ino 自 1 起编——出第 n 名时它是 n；兼作类型数组下标 n−1）。
    ino: u64,
}

/// DIR 的子名 blob 切片（空目录时缓冲未分配 → 空切片）。切片的生命周期
/// 不挂在 `DIR` 的借用上——blob 缓冲 opendir 之后只读，到 closedir 才释放
/// （readdir 一边读 blob 一边推 DIR 的游标，两者不冲突）。
///
/// # Safety
/// `d` 须指向有效的 DIR，且调用方保证用切片期间它的 blob 缓冲不被释放
/// 或改动（opendir 返回之后、closedir 之前恒成立）。
unsafe fn dir_names<'a>(d: *const DIR) -> &'a [u8] {
    let d = &*d;
    if d.names.is_null() || d.names_len == 0 {
        &[]
    } else {
        core::slice::from_raw_parts(d.names, d.names_len)
    }
}

/// DIR 备足容量：blob 还要写 `need_names` 字节、类型数组还要写 `need_ty`
/// 字节；不够就翻倍续 realloc（起点各取 [`RPC_BUF`] 与其半）。失败返回
/// false，原缓冲不动。单线程根基——无并发面。
///
/// # Safety
/// `d` 须是调用方独占的 DIR，两块缓冲为 null 或本函数族所分配。
unsafe fn dir_reserve(d: &mut DIR, need_names: usize, need_ty: usize) -> bool {
    if d.names_cap - d.names_len < need_names {
        let want = (d.names_len + need_names).max(d.names_cap * 2).max(RPC_BUF);
        // SAFETY: names 为 null（realloc 即 malloc）或早先 malloc/realloc 所得。
        let p = crate::alloc::realloc(d.names as *mut c_void, want) as *mut u8;
        if p.is_null() {
            return false;
        }
        d.names = p;
        d.names_cap = want;
    }
    if d.ty_cap - d.ty_len < need_ty {
        let want = (d.ty_len + need_ty).max(d.ty_cap * 2).max(RPC_BUF / 2);
        // SAFETY: ty 为 null（realloc 即 malloc）或早先 malloc/realloc 所得。
        let p = crate::alloc::realloc(d.ty as *mut c_void, want) as *mut u8;
        if p.is_null() {
            return false;
        }
        d.ty = p;
        d.ty_cap = want;
    }
    true
}

/// DIR 的两块堆缓冲释放并归零（closedir / opendir 失败面）。
///
/// # Safety
/// `d` 须是调用方独占的 DIR，缓冲为 null 或本函数族所分配。
unsafe fn dir_release(d: &mut DIR) {
    if !d.names.is_null() {
        crate::alloc::free(d.names as *mut c_void);
    }
    if !d.ty.is_null() {
        crate::alloc::free(d.ty as *mut c_void);
    }
    d.names = ptr::null_mut();
    d.ty = ptr::null_mut();
    d.names_len = 0;
    d.names_cap = 0;
    d.ty_len = 0;
    d.ty_cap = 0;
}

/// stat 的 st_dev 定值：v1 单 FAT 卷主设备号——"FAT" ASCII（0x464154）非零
/// 定值（C-2 刀 2：uu_df `mount_dev_id` = stat("/").st_dev 作挂载行分组键，
/// 0 在其语义里与「stat 失败」的空串/无设备面难以区分；非零钉板）。
const STAT_DEV: u64 = 0x0046_4154;

unsafe fn fill_stat(out: *mut Stat, ty: u8, size: u32) -> c_int {
    let mode = match st_mode_of(ty) {
        Some(m) => m,
        None => return crate::EIO, // 未知 ty = 协议破缺
    };
    unsafe {
        INO_SEQ += 1;
        ptr::write(
            out,
            Stat {
                st_dev: STAT_DEV,
                st_ino: INO_SEQ,
                st_mode: mode,
                st_nlink: 1,
                st_uid: 0,
                st_gid: 0,
                st_rdev: 0,
                __pad1: 0,
                st_size: size as i64,
                st_blksize: 512,
                __pad2: 0,
                st_blocks: ((size as u64 + 511) / 512) as i64,
                st_atime: 0,
                st_atime_nsec: 0,
                st_mtime: 0,
                st_mtime_nsec: 0,
                st_ctime: 0,
                st_ctime_nsec: 0,
                __unused: [0; 2],
            },
        );
    }
    0
}

// —— open 族（核心；openat = dirfd 忽略的同体）——

unsafe fn open_core(path: *const c_char, flags: c_int) -> c_int {
    unsafe {
        let mut wire = [0u8; PATH_MAX];
        let len = match resolve_to(path, &mut wire) {
            Ok(l) => l,
            Err(e) => {
                crate::set_errno(e);
                return -1;
            }
        };
        let w = &wire[..len];
        let acc = flags & 0x3;
        if acc > O_RDWR {
            crate::set_errno(crate::EINVAL);
            return -1;
        }
        let (creat, excl) = (flags & O_CREAT != 0, flags & O_EXCL != 0);
        let readable = acc == O_RDONLY || acc == O_RDWR;
        let writable = acc == O_WRONLY || acc == O_RDWR;
        // 存在性/类型探针（STAT 一次拿全；fs_h()==0 由 rpc_stat 返 NoFs）。
        match rpc_stat(crate::io::fs_h(), w) {
            Err(FsErr::NoFs) => {
                // 无 fs gift：降级 ENOENT 零漂移（O_CREAT 也建不了——无服务）。
                crate::set_errno(crate::ENOENT);
                return -1;
            }
            // 缺失 + O_CREAT = 建新（O_EXCL 不拦缺失——POSIX 原子建锁面）；
            // 创建延迟到 close-commit（模块头诚实缺口）。
            Err(FsErr::Noent) if creat => {}
            Err(FsErr::Noent) => {
                crate::set_errno(crate::ENOENT);
                return -1;
            }
            Err(e) => {
                crate::set_errno(errno_of(e));
                return -1;
            }
            // 已存在：O_EXCL 拒；目录拒（目录只走 opendir 面）。
            Ok((TYPE_DIR, _)) => {
                crate::set_errno(crate::EISDIR);
                return -1;
            }
            Ok((_, _)) if excl => {
                crate::set_errno(crate::EEXIST);
                return -1;
            }
            Ok((_, _)) => {}
        }
        let entry = match FdEntry::new(w, readable, writable) {
            Some(e) => e,
            None => {
                crate::set_errno(crate::ENAMETOOLONG);
                return -1;
            }
        };
        // 别名避位（C-2c 挂账刀）：console 别名在册的编号不给 fs fd
        //（共段同号双语义静默错防线，AliasTable::alloc 的反向）。
        match FDT.alloc_skipping(entry, |fd| crate::io::alias_base(fd).is_some()) {
            Some(fd) => fd,
            None => {
                crate::set_errno(crate::EMFILE);
                -1
            }
        }
    }
}

/// 变参安全（mode 落 x2 被忽略——lib.rs ABI 口径零参面同源）。
#[no_mangle]
pub unsafe extern "C" fn open(path: *const c_char, flags: c_int) -> c_int {
    unsafe { open_core(path, flags) }
}

#[no_mangle]
pub unsafe extern "C" fn openat(_dirfd: c_int, path: *const c_char, flags: c_int) -> c_int {
    // std 的调用面恒 AT_FDCWD（模块头注）；dirfd 面 v2。
    unsafe { open_core(path, flags) }
}

// —— io.rs 的 fd≥3 分支原料 ——

pub(crate) fn read_fd(fd: c_int, buf: *mut c_void, n: size_t) -> ssize_t {
    unsafe {
        // fd<3（含 -1）先拒：io.rs 的 fd 1/2 读面旧桩即 EBADF（零漂移）；
        // 且 RA_FD 失效哨兵 = -1——不先拒，read(-1) 会撞「RA_FD==fd」把
        // 陈旧预读窗当数据返出（哨兵值与非法 fd 重合的坑）。
        if fd < 3 {
            crate::set_errno(crate::EBADF);
            return -1;
        }
        if n == 0 {
            // POSIX：0 字节读在坏 fd 上仍 EBADF（旧桩同面——零漂移）。
            return if FDT.get(fd).is_some_and(|e| e.readable) {
                0
            } else {
                crate::set_errno(crate::EBADF);
                -1
            };
        }
        if RA_FD != fd {
            RA_FD = -1; // 换 fd：旧 RA 作废（游标已越过，重取才对）
        }
        if RA_FD == fd && RA_OFF < RA_LEN {
            let c = core::cmp::min(n, RA_LEN - RA_OFF);
            ptr::copy_nonoverlapping(RA_BUF.as_ptr().add(RA_OFF), buf as *mut u8, c);
            RA_OFF += c;
            return c as ssize_t;
        }
        let entry = match FDT.get_mut(fd) {
            Some(e) if e.readable => e,
            _ => {
                crate::set_errno(crate::EBADF); // 不在册 / 只写 fd
                return -1;
            }
        };
        match get_chunk(crate::io::fs_h(), entry.wire(), entry.offset, &mut RA_BUF) {
            Ok((0, _)) => 0, // EOF（短读合法：单片即返，std 循环面消化）
            Ok((len, _)) => {
                entry.advance(len); // 游标进过 RA 窗（RA 是预读缓存非位置）
                RA_FD = fd;
                RA_LEN = len;
                let c = core::cmp::min(n, len);
                ptr::copy_nonoverlapping(RA_BUF.as_ptr(), buf as *mut u8, c);
                RA_OFF = c;
                c as ssize_t
            }
            Err(e) => {
                crate::set_errno(errno_of(e));
                -1
            }
        }
    }
}

pub(crate) fn write_fd(fd: c_int, buf: *const c_void, n: size_t) -> ssize_t {
    unsafe {
        if n == 0 {
            // POSIX：0 字节写在坏 fd 上仍 EBADF（write 桩旧面——零漂移）。
            return if FDT.get(fd).is_some_and(|e| e.writable) {
                0
            } else {
                crate::set_errno(crate::EBADF);
                -1
            };
        }
        ra_drop(fd); // O_RDWR 交错：write 后旧 RA 窗 = 陈旧数据
        let bytes = core::slice::from_raw_parts(buf as *const u8, n);
        let mut done: size_t = 0;
        while done < bytes.len() {
            let entry = match FDT.get_mut(fd) {
                Some(e) if e.writable => e,
                _ => {
                    crate::set_errno(crate::EBADF);
                    return -1;
                }
            };
            let take = core::cmp::min(CHUNK as usize, bytes.len() - done);
            match put_chunk(crate::io::fs_h(), entry.wire(), entry.offset, &bytes[done..done + take])
            {
                Ok(()) => {
                    entry.advance(take);
                    done += take;
                }
                Err(e) => {
                    crate::set_errno(errno_of(e));
                    // POSIX：部分写返回已写量（仅零写才 -1）。
                    return if done > 0 { done as ssize_t } else { -1 };
                }
            }
        }
        n as ssize_t
    }
}

/// close 即 commit（裁决 2）：fd 恒消费（POSIX——close 出错 fd 也已关）。
pub(crate) fn close_fd(fd: c_int) -> c_int {
    unsafe {
        ra_drop(fd);
        let entry = match FDT.take(fd) {
            Some(e) => e,
            None => {
                crate::set_errno(crate::EBADF);
                return -1;
            }
        };
        if entry.writable {
            if let Err(e) = commit(crate::io::fs_h(), entry.wire(), entry.offset) {
                crate::set_errno(errno_of(e));
                return -1;
            }
        }
        0
    }
}

/// isatty 的 fd≥3 面（io.rs 调）：在册 fs fd → ENOTTY，否则 EBADF。
pub(crate) fn fd_valid(fd: c_int) -> bool {
    // SAFETY: 只读 FDT。
    unsafe { FDT.get(fd).is_some() }
}

// —— lseek ——

#[no_mangle]
pub unsafe extern "C" fn lseek(fd: c_int, off: off_t, whence: c_int) -> off_t {
    unsafe {
        // fd 0/1/2 管道面（旧桩同值零漂移）；C-2c 挂账刀起 console 别名
        // 同闸——uu_head 的 stream_position 对 stdin 克隆必须拿到失败
        //（ESPIPE）才走缓冲回退路，译成功 = 静默错位读（别名无游标）。
        if fd < 3 || crate::io::alias_base(fd).is_some() {
            crate::set_errno(crate::ESPIPE);
            return -1;
        }
        let entry = match FDT.get_mut(fd) {
            Some(e) => e,
            None => {
                crate::set_errno(crate::EBADF);
                return -1;
            }
        };
        // SEEK_END 基准：可写 fd 用自身游标（FAT staging 未 commit 时盘上
        // STAT 是旧值）；只读 fd 走 STAT。
        let end = if whence == SEEK_END && !entry.writable {
            match rpc_stat(crate::io::fs_h(), entry.wire()) {
                Ok((_, size)) => Some(size),
                Err(e) => {
                    crate::set_errno(errno_of(e));
                    return -1;
                }
            }
        } else if whence == SEEK_END {
            Some(entry.offset)
        } else {
            None
        };
        match seek_offset(entry.offset, whence, off, end) {
            Some(o) => {
                entry.offset = o;
                ra_drop(fd);
                o as off_t
            }
            None => {
                crate::set_errno(crate::EINVAL); // 越帽/未知 whence/END 无基准
                -1
            }
        }
    }
}

// —— stat 族 ——

unsafe fn stat_core(path: *const c_char, out: *mut Stat) -> c_int {
    unsafe {
        if out.is_null() {
            crate::set_errno(crate::EFAULT);
            return -1;
        }
        let mut wire = [0u8; PATH_MAX];
        let len = match resolve_to(path, &mut wire) {
            Ok(l) => l,
            Err(e) => {
                crate::set_errno(e);
                return -1;
            }
        };
        match rpc_stat(crate::io::fs_h(), &wire[..len]) {
            Ok((ty, size)) => {
                let e = fill_stat(out, ty, size);
                if e != 0 {
                    crate::set_errno(e);
                    return -1;
                }
                0
            }
            Err(err) => {
                crate::set_errno(errno_of(err));
                -1
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn stat(path: *const c_char, out: *mut Stat) -> c_int {
    unsafe { stat_core(path, out) }
}

/// 无符号链接：lstat ≡ stat。
#[no_mangle]
pub unsafe extern "C" fn lstat(path: *const c_char, out: *mut Stat) -> c_int {
    unsafe { stat_core(path, out) }
}

#[no_mangle]
pub unsafe extern "C" fn fstatat(
    _dirfd: c_int,
    path: *const c_char,
    out: *mut Stat,
    _flags: c_int,
) -> c_int {
    unsafe { stat_core(path, out) }
}

#[no_mangle]
pub unsafe extern "C" fn fstat(fd: c_int, out: *mut Stat) -> c_int {
    unsafe {
        if out.is_null() {
            crate::set_errno(crate::EFAULT);
            return -1;
        }
        // fd 0/1/2 = console/stdin：ENOSYS 旧桩面零漂移。
        let entry = match FDT.get(fd) {
            Some(e) => e,
            None => {
                crate::set_errno(if fd >= 3 { crate::EBADF } else { crate::ENOSYS });
                return -1;
            }
        };
        match rpc_stat(crate::io::fs_h(), entry.wire()) {
            Ok((ty, size)) => {
                let e = fill_stat(out, ty, size);
                if e != 0 {
                    crate::set_errno(e);
                    return -1;
                }
                0
            }
            Err(err) => {
                crate::set_errno(errno_of(err));
                -1
            }
        }
    }
}

// —— statfs（C-2 刀 2：卷级真值——df 面）——

/// statfs 的 f_files/f_ffree 定值：RAM 树目录帽（berry-fsproto
/// `DIR_COUNT_MAX`=17——含启动预建 etc 保留槽，用户可用 16）域——FAT 卷
/// 无 inode 配额真值可报，给域内非零定值保持「已探测文件系统」语义
/// （uucore 只在 `df -i` 才消费这对）。
const STATFS_FILES: u64 = 17;

/// `statfs`（libc crate 真原型：`(path, buf) -> c_int`）。**v1 单卷语义**：
/// 忽略 path 内容（不按路径分卷——系统唯一 FAT 卷，fsproto STATFS 无路径
/// 参；空指针仍拒 EFAULT，stat 族同面）；真值 = OP_STATFS RPC（fsmgr 从
/// BPB 几何 + FAT 扫描填充）。值映射：f_bsize=f_frsize=簇字节（spc×512
/// ——mkfat 卷扇区恒 512B）、f_blocks=cluster_count、f_bfree=f_bavail=
/// free_clusters（FAT 无 root reserve）、f_type=0（`df -T` 才消费，v1 不
/// 给；fstype 字串走 fsmgr 预建的静态 /etc/mtab，段④面）、f_namelen=
/// NAME_MAX、f_flags=0。失败 = -1 + errno（NoFs→ENOENT 同降级锚）。
#[no_mangle]
pub unsafe extern "C" fn statfs(path: *const c_char, buf: *mut Statfs) -> c_int {
    unsafe {
        if path.is_null() || buf.is_null() {
            crate::set_errno(crate::EFAULT);
            return -1;
        }
        statfs_fill(buf)
    }
}

/// `fstatfs`（libc crate 真原型：`(fd, buf) -> c_int`）。**v1 单卷语义**
/// 与 [`statfs`] 同体：fd 不分卷（console 0-2 与 fs-backed 3+ 同属唯一
/// FAT 卷的打开面），仅校验非负（负 fd → EBADF）与 buf 非空（EFAULT）
/// ——path 内容忽略的同族对称面；真值/值映射/降级锚全同 [`statfs`]。
/// （对抗审查实抓：入册断言宣称 statfs/fstatfs 真实现而 fstatfs 零符号
/// ——补实现让文档变真；uu_df 0.12.0 现役仅消费 statfs，此面为经 fd
/// 消费方预留。）
#[no_mangle]
pub unsafe extern "C" fn fstatfs(fd: c_int, buf: *mut Statfs) -> c_int {
    unsafe {
        if buf.is_null() {
            crate::set_errno(crate::EFAULT);
            return -1;
        }
        if fd < 0 {
            crate::set_errno(crate::EBADF);
            return -1;
        }
        statfs_fill(buf)
    }
}

/// 卷级真值共用体（`statfs`/`fstatfs` 同源——v1 单卷，path/fd 都不分
/// 卷）：OP_STATFS RPC → `Statfs` 整形写入。值映射见 [`statfs`] 头注。
unsafe fn statfs_fill(buf: *mut Statfs) -> c_int {
    unsafe {
        match rpc_statfs(crate::io::fs_h()) {
            Ok(s) => {
                let cluster = s.spc as u64 * 512;
                ptr::write(
                    buf,
                    Statfs {
                        f_type: 0,
                        f_bsize: cluster,
                        f_blocks: s.cluster_count as u64,
                        f_bfree: s.free_clusters as u64,
                        f_bavail: s.free_clusters as u64,
                        f_files: STATFS_FILES,
                        f_ffree: STATFS_FILES,
                        f_fsid: [0, 0],
                        f_namelen: NAME_MAX as u64,
                        f_frsize: cluster,
                        f_flags: 0,
                        f_spare: [0; 4],
                    },
                );
                0
            }
            Err(e) => {
                crate::set_errno(errno_of(e));
                -1
            }
        }
    }
}

// —— 目录族（std::fs::read_dir 的三件套）——

#[no_mangle]
pub unsafe extern "C" fn opendir(path: *const c_char) -> *mut DIR {
    unsafe {
        let mut wire = [0u8; PATH_MAX];
        let len = match resolve_to(path, &mut wire) {
            Ok(l) => l,
            Err(e) => {
                crate::set_errno(e);
                return ptr::null_mut();
            }
        };
        let p = crate::alloc::malloc(core::mem::size_of::<DIR>()) as *mut DIR;
        if p.is_null() {
            crate::set_errno(crate::ENOMEM);
            return ptr::null_mut();
        }
        // SAFETY: p 刚 malloc 得到，本次 opendir 独占；缓冲位先归零（失败面
        // 统一经 dir_release 收口）。
        let d = &mut *p;
        d.names = ptr::null_mut();
        d.ty = ptr::null_mut();
        d.names_len = 0;
        d.names_cap = 0;
        d.ty_len = 0;
        d.ty_cap = 0;
        // 逐页取齐整个目录：每项 = 名 + NUL 追进 blob、类型字节追进类型数组。
        // 到 blob 帽即停（不再续页）；堆不够记 oom 后停——两者都让 opendir
        // 整体失败或按帽截断，见下。
        let mut oom = false;
        let r = rpc_readdir_each(crate::io::fs_h(), &wire[..len], |name, ty| {
            if d.names_len + name.len() + 1 > DIR_BLOB_MAX {
                return false;
            }
            // SAFETY: d 独占；缓冲位已归零或本函数族所分配。
            if !dir_reserve(d, name.len() + 1, 1) {
                oom = true;
                return false;
            }
            // SAFETY: 容量刚备足（names 余量 ≥ 名长 + 1、ty 余量 ≥ 1）。
            ptr::copy_nonoverlapping(name.as_ptr(), d.names.add(d.names_len), name.len());
            *d.names.add(d.names_len + name.len()) = 0;
            *d.ty.add(d.ty_len) = ty;
            d.names_len += name.len() + 1;
            d.ty_len += 1;
            true
        });
        if r.is_err() || oom {
            // SAFETY: d 独占，缓冲位已归零或 opendir 内所分配。
            dir_release(d);
            crate::alloc::free(p as *mut c_void);
            // 语义分类：Noent→ENOENT；Bad（目标是文件）→ENOTDIR；
            // NoFs→ENOENT（降级零漂移）；堆不够→ENOMEM。
            let errno = match r {
                Err(FsErr::Bad) => crate::ENOTDIR,
                Err(other) => errno_of(other),
                Ok(()) => crate::ENOMEM,
            };
            crate::set_errno(errno);
            return ptr::null_mut();
        }
        d.pos = 0;
        d.ino = 0;
        d.ent = Dirent {
            d_ino: 0,
            d_off: 0,
            d_reclen: 0,
            d_type: DT_UNKNOWN,
            d_name: [0; 256],
        };
        p
    }
}

#[no_mangle]
pub unsafe extern "C" fn readdir(d: *mut DIR) -> *mut Dirent {
    unsafe {
        if d.is_null() {
            return ptr::null_mut();
        }
        // SAFETY: d 非空（上判）、opendir 交出的有效 DIR；blob 在 closedir 前只读。
        let names = dir_names(d);
        let d = &mut *d;
        match dirent_next(names, &mut d.pos) {
            None => ptr::null_mut(), // 目录尾（无 errno 语义）
            Some(name) => {
                // 类型数组与 blob 的名一一对应（opendir 逐项同写）——下标 = 已出名数。
                // SAFETY: 有名可出 ⇒ ty 已分配且 ty_len > d.ino。
                let ty = *d.ty.add(d.ino as usize);
                d.ino += 1;
                let nl = core::cmp::min(name.len(), 255);
                d.ent.d_ino = d.ino;
                d.ent.d_off = d.pos as i64;
                // 本项实长（尾按 8 对齐——musl getdents 惯例同形）。
                d.ent.d_reclen = ((19 + nl + 1 + 7) & !7) as u16;
                d.ent.d_type = if ty == TYPE_DIR { DT_DIR } else { DT_REG };
                d.ent.d_name = [0; 256];
                d.ent.d_name[..nl].copy_from_slice(&name[..nl]);
                &mut d.ent
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn closedir(d: *mut DIR) -> c_int {
    if d.is_null() {
        crate::set_errno(crate::EBADF);
        return -1;
    }
    // SAFETY: d 非空、调用方独占（DIR 由 opendir 交出、closedir 只许一次）；
    // 缓冲位为 null 或 opendir 内所分配。
    unsafe {
        dir_release(&mut *d);
    }
    crate::alloc::free(d as *mut c_void);
    0
}

/// opendir 不占 fd（目录内容 opendir 时取齐在堆里，不经 fd）——诚实 EBADF 面。
#[no_mangle]
pub unsafe extern "C" fn dirfd(_d: *mut DIR) -> c_int {
    crate::set_errno(crate::EBADF);
    -1
}

// —— cwd 族（libc 侧字符串状态）——

#[no_mangle]
pub unsafe extern "C" fn getcwd(buf: *mut c_char, size: size_t) -> *mut c_char {
    unsafe {
        if buf.is_null() || size == 0 {
            crate::set_errno(crate::EINVAL);
            return ptr::null_mut();
        }
        // POSIX：size 需 ≥ 渲染串长 + NUL——render 帽传 size-1（串长），
        // 成功后补 NUL；size-1 < wire.len()+1 = ERANGE。
        let out = core::slice::from_raw_parts_mut(buf as *mut u8, size);
        match render_cwd(cwd_wire(), &mut out[..size - 1]) {
            Some(l) => {
                out[l] = 0;
                buf
            }
            None => {
                crate::set_errno(crate::ERANGE);
                ptr::null_mut()
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn chdir(path: *const c_char) -> c_int {
    unsafe {
        let mut wire = [0u8; PATH_MAX];
        let len = match resolve_to(path, &mut wire) {
            Ok(l) => l,
            Err(e) => {
                crate::set_errno(e);
                return -1;
            }
        };
        match rpc_stat(crate::io::fs_h(), &wire[..len]) {
            Ok((TYPE_DIR, _)) => {
                CWD[..len].copy_from_slice(&wire[..len]);
                CWD_LEN = len;
                0
            }
            Ok((_, _)) => {
                crate::set_errno(crate::ENOTDIR);
                -1
            }
            Err(e) => {
                crate::set_errno(errno_of(e));
                -1
            }
        }
    }
}

// —— 建删族 ——

unsafe fn mkdir_core(path: *const c_char) -> c_int {
    unsafe {
        let mut wire = [0u8; PATH_MAX];
        let len = match resolve_to(path, &mut wire) {
            Ok(l) => l,
            Err(e) => {
                crate::set_errno(e);
                return -1;
            }
        };
        match rpc_mkdir(crate::io::fs_h(), &wire[..len]) {
            Ok(()) => 0,
            Err(e) => {
                crate::set_errno(errno_of(e));
                -1
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn mkdir(path: *const c_char, _mode: u32) -> c_int {
    unsafe { mkdir_core(path) }
}

#[no_mangle]
pub unsafe extern "C" fn mkdirat(_dirfd: c_int, path: *const c_char, _mode: u32) -> c_int {
    unsafe { mkdir_core(path) }
}

unsafe fn unlink_core(path: *const c_char) -> c_int {
    unsafe {
        let mut wire = [0u8; PATH_MAX];
        let len = match resolve_to(path, &mut wire) {
            Ok(l) => l,
            Err(e) => {
                crate::set_errno(e);
                return -1;
            }
        };
        match rpc_unlink(crate::io::fs_h(), &wire[..len]) {
            Ok(()) => 0,
            Err(e) => {
                crate::set_errno(errno_of(e));
                -1
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn unlink(path: *const c_char) -> c_int {
    unsafe { unlink_core(path) }
}

#[no_mangle]
pub unsafe extern "C" fn unlinkat(_dirfd: c_int, path: *const c_char, _flags: c_int) -> c_int {
    unsafe { unlink_core(path) }
}

/// rmdir ≡ unlink（服务端 UNLINK 收文件与空目录——fstree 语义）。
#[no_mangle]
pub unsafe extern "C" fn rmdir(path: *const c_char) -> c_int {
    unsafe { unlink_core(path) }
}

/// rename（C-2a：组合降级真实现）——fsproto v1 无 RENAME op，libc 侧以
/// 「读全 src → 写建 dst → unlink src」兑现 POSIX 面：uu_mv 拿到成功即不
/// 走 EXDEV copy 回退（其判据只认 EXDEV，组合实现的诚实 errno 恰好不触
/// 发），语义闭环。**非原子**（v1 单会话串行 RPC、沙箱无并发观察者——
/// 原子性无从谈起，同模块头诚实缺口档）；old==new 恒等自移先针后走
/// （POSIX 规定 no-op，裸组合会把文件删没）。失败清理抢救首个 errno
/// （close 系失败码不覆盖成因）。
#[no_mangle]
pub unsafe extern "C" fn rename(old: *const c_char, new: *const c_char) -> c_int {
    unsafe {
        let mut wsrc = [0u8; PATH_MAX];
        let mut wdst = [0u8; PATH_MAX];
        let sl = match resolve_to(old, &mut wsrc) {
            Ok(l) => l,
            Err(e) => {
                crate::set_errno(e);
                return -1;
            }
        };
        let dl = match resolve_to(new, &mut wdst) {
            Ok(l) => l,
            Err(e) => {
                crate::set_errno(e);
                return -1;
            }
        };
        if sl == dl && wsrc[..sl] == wdst[..dl] {
            return 0; // 恒等自移（POSIX no-op）
        }
        let in_fd = open(old, O_RDONLY);
        if in_fd < 0 {
            return -1;
        }
        let out_fd = open(new, O_WRONLY | O_CREAT | O_TRUNC);
        if out_fd < 0 {
            let e = *crate::sys::__errno_location();
            close_fd(in_fd);
            crate::set_errno(e);
            return -1;
        }
        let mut buf = [0u8; 1024];
        let mut fail = false;
        loop {
            let n = crate::io::read(in_fd, buf.as_mut_ptr() as *mut c_void, buf.len());
            if n <= 0 {
                if n < 0 {
                    fail = true;
                }
                break;
            }
            let mut off = 0usize;
            while off < n as usize {
                let w = crate::io::write(
                    out_fd,
                    buf.as_ptr().add(off) as *const c_void,
                    n as usize - off,
                );
                if w < 0 {
                    fail = true;
                    break;
                }
                off += w as usize;
            }
            if fail {
                break;
            }
        }
        // close(out_fd) = 写通道 commit 点（TRUNC 游标，模块头裁决 2）——
        // commit 失败码优先于读端问题：两码都真时保写失败（dst 不可信）。
        let e_wr = if fail { Some(*crate::sys::__errno_location()) } else { None };
        let e_co = if close_fd(out_fd) != 0 {
            Some(*crate::sys::__errno_location())
        } else {
            None
        };
        close_fd(in_fd);
        if let Some(e) = e_wr {
            crate::set_errno(e);
            return -1;
        }
        if let Some(e) = e_co {
            crate::set_errno(e);
            return -1;
        }
        unlink_core(old)
    }
}

/// `renameat`：dirfd 忽略（恒按 `AT_FDCWD`）——`openat`/`unlinkat` 同款口径。
/// C-2a rustix use-libc 后引入（uu_mv/uu_cp 经 rustix::fs::rename 走本名）。
#[no_mangle]
pub unsafe extern "C" fn renameat(
    _olddirfd: c_int,
    old: *const c_char,
    _newdirfd: c_int,
    new: *const c_char,
) -> c_int {
    unsafe { rename(old, new) }
}
